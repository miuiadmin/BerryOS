//! vblk —— P6 A-4 常驻块设备驱动服务（A-3 真设备 IO 链的服务化收口）。
//!
//! vprobe 同链（musl target + berry-libc shim；MMIO 窗口经
//! `SpawnSpec::mmio_vmo` 映到 [`VIRTIO_MMIO_VA`]，berry-exec 单源）。寄存器
//! 读写经 berry-hal（[`Mmio`] trait + [`VirtioMmio`]——每槽 `VirtioMmio::new`
//! 授 0x200 窗，volatile 与窗界检收敛在 HAL 实现内部，本文件零 MMIO
//! unsafe；偏移引 `berry_virtio::mmio` 单源常量）。启动
//! 序（自 A-3 自验演进而来）：modern v2 特性协商（收 `VIRTIO_F_VERSION_1`）→
//! split virtqueue 建立（qsize=16 整环落一页）→ 分区表探测（只读，先于
//! 一切写）→ LBA0 读魔数验 → LBA1 写/读回对拍（仅 LBA0 无分区槽时）→
//! 自打 `VBLK ok cap=… slot=…`（rootfs 相第 13 标记）。
//! **此后不再退出**（A-3 的 main 返回 = exit(0) + svcmgr reap 退役）：进
//! 服务循环常驻——svcmgr 消费自验打 `BLKD ok`（rootfs 相第 14 标记）。
//!
//! **服务拓扑**（svcmgr P6 A-4 段搭）：channel_pair 得 (blk_a, blk_b)——
//! blk_b 随 env 块 gift[2] 迁入本服务（libc `gift2_h()`，fsmgr 同槽惯例；
//! 每进程 env 块独立，与 fsmgr 的 gift[2] 无冲突），svcmgr 持 blk_a 为
//! client。协议 = `berry-blkproto`（**严格串行 RPC**——一请求一应答，
//! 队列深 1 用量，无乱序死锁面；请求 9B + 随行 1 枚 VMO，应答 1B）。
//!
//! **数据面 = VMO 随行迁移**（channel inline 帽 256B < 单扇区 512B——数据
//! 不走消息走能力）：client `vmo_create`+commit+预填 → dup READ|WRITE 别
//! 名随请求 send（别名随消息迁入本表）；本服务 bounce-buffer——写方向
//! `vmo_read` 别名入 [`CLI`] 暂存页再 `blk_op` 落盘、读方向 `blk_op` 收数
//! 据回 `vmo_write` 别名——用完 close 别名（fresh dup per 请求，引用归零
//! 即 Drop；client 本体留自己表，不受 driver 生命周期牵连）。
//!
//! **单设备单主人（v1 文档化）**：`negotiate()` 的 STATUS=0 复位会掀翻既
//! 有 virtqueue——第二个**持窗**实例启动即杀本服务。v1 唯一持窗路径是
//! svcmgr 走查拉起（单遍、恰一次）；bsh `run vblk` 的 SpawnSpec 恒
//! `mmio_vmo: None`（窗口能力不出 svcmgr 表），无窗实例死在 find_device
//! 首次 MMIO 读（HAL 内 volatile）的 D-abort、只死自己，到不了 negotiate()。真威胁 =
//! svcmgr 重复拉起或未来获窗服务；设备命名/独占执法随 v2。
//!
//! **无块设备的拓扑**（EFI 镜像靴的冒烟主靴不挂 virtio——MMIO 窗在、设备
//! 缺席）：[`find_device`] 数到零个 block 槽即转入 [`serve_nodev`]——收请求、
//! 回收随行句柄、每条请求答 1B `ST_RANGE`（无设备 = 容量零，任何扇区都越
//! 界），常驻不退出。vnet 的 A2-3 同款：blk 端已随 env gift[2] 迁入本表、
//! svcmgr 侧已把 `vblk` 登记为在役——自陷只死自己，却让开机自测的看门狗
//! 多记一杀（G1.5 判停机）、`ps` 自验的 `vblk alive` 缺席。块槽多于一、魔
//! 数不符、版本或容量不符照旧自陷（那是真错）。
//!
//! **服务纪律**（fsmgr 同款）：静默常驻（启动自验行外无输出）；空队
//! wait READABLE 10s 帽**超时重臂**（client 长空闲合法——超时非死亡面，
//! 真断链 = recv 非 -EAGAIN 错码 trap 只死自己）；应答 send 满队 EBUSY →
//! wait WRITABLE 重臂（严格串行下 client 恒在等应答，EBUSY 实战不可达）。
//! client 错误（坏请求/缺 VMO/扇区越界/VMO 访问失败）一律 ST_BAD/ST_RANGE
//! 应答——**服务不死**；设备面失败走 blk_op 内 trap（loud，标记缺失 =
//! smoke FAIL 兜底）。**死亡面**：认领槽后任一 trap 先 STATUS=0 复位设备
//! 再自陷（进程死后内核回收 DMA 帧，设备不得仍在途写这些帧——见
//! [`trap`] 文档；认领前 trap 行为不变）。
//!
//! **DMA 面 = 纯 VMO 机制**（微内核纪律的完整演示）：`vmo_create/commit`
//! 自建 2 页缓冲 VMO——页 0 = virtqueue（desc/avail/used），页 1 = 请求
//! 缓冲（hdr@0 data@16 status@528）；ring 构造与收割走 `vmo_write/vmo_read`
//! （**该 VMO 从不进任何地址空间**——无需 vmar 能力、无映射即无清理面），
//! 描述符地址用 0x1B `vmo_get_phys` 查页后备 PA（qsize=16 时环与缓冲各
//! 自单页 → 无跨页连续性需求，帧分配器无连续保证也无碍——逐 desc 各持
//! 自己的 PA）。
//!
//! 一致性口径（诚实缺口）：发布排序已执法——门铃（Q_NOTIFY）前 `dmb ish`
//! （berry-virtio publish() 调用方契约：此前 Normal 后备帧写 → Device 门
//! 铃写排序；TCG 无内存模型恒绿，真机缺此 = 设备可取陈旧 avail.idx 假超
//! 时）。仍留 v2 的缺口：cache 维护（`dc cvac` 清写/`dc ivac` 失效读——
//! TCG 无 cache 模型天然一致，随 v2 DMA API 收口）。中断面：poll used
//! ring（10s 帽 + 1ms 睡步进），GIC 从不使能 virtio SPI → 无派发污染；
//! InterruptStatus 读 + ACK 只是整洁面。v1 无 IOMMU 板上 PA 披露 = 已授
//! MMIO 窗口的设备本可 DMA 全内存（ABI 注记），v1 接受并文档化。

// The high-MMIO production profile has a separate port-1 AHCI transport.
mod ahci;
mod profile;
use berry_exec::{VIRTIO_MMIO_SLOTS, VIRTIO_MMIO_STRIDE, VIRTIO_MMIO_VA};
use berry_sys::{
    berry_boot_event, berry_channel_recv, berry_channel_send, berry_clock_read, berry_handle_close,
    berry_object_wait_one, berry_thread_sleep, berry_vmo_commit, berry_vmo_create,
    berry_vmo_get_phys, berry_vmo_read, berry_vmo_write, classify_send, Handle, BERRY_ERR_AGAIN,
    BERRY_ERR_BUSY, CLOCK_MONOTONIC, SIGNAL_READABLE, SIGNAL_WRITABLE, SendOutcome,
};
use berry_virtio as vio;
// 开机双模式（契约 §6.1 第 20 行）：就绪点投 `SYS_VBLK`——阶段号取 berry-telface
// 的号镜像（内核车道 `berry_boot_event` 文档所指，与 berry-bootprogress::stage 同值互钉）。
use berry_telface::STAGE_SYS_VBLK;
// A-4：服务协议 + env 块 gift[2] 服务端端（fsmgr 同槽惯例）。
use berry_blkproto::{encode_reply, parse_request, Req, SECTOR_SZ, ST_BAD, ST_OK, ST_RANGE};
use berry_libc::io::gift2_h;
// P0-2 刀 2：分区表探测（GPT/MBR 解析纯函数——读盘经闭包注入 blk_op；
// 日志格式化走同 crate 的 `display`，非空表单源）。
// HAL 接线（vprobe 同款）：MMIO 读写经 Mmio trait + VirtioMmio 实现——
// volatile/窗界检收敛在 HAL 内部，本 bin 零 MMIO unsafe。
use berry_hal::{Mmio, VirtioMmio};

// 弹道不变量：协议扇区长度 == DMA 描述符长度（serve() 读向切片取 proto 侧
// `SECTOR_SZ`、blk_op 的 desc 长度取 virtio 侧 `BLK_SECTOR_SZ`——两 crate 零
// 依赖各自定值，单侧漂移 = 写向多 DMA 陈旧尾字节落盘 + BLKD 自验只比
// SECTOR_SZ 字节的静默盲区；绑定落唯一双消费者本处，TPIDR 偏移同款惯例）。
const _: () = assert!(SECTOR_SZ == vio::BLK_SECTOR_SZ);

// 链接种子（stdhello/vprobe 同款）：无引用则 berry-libc 的 crt0 不进链接。
#[used]
static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

/// smoke/justfile 落盘印章（LBA0 首 12B，`printf | dd conv=notrunc`）。
const LBA0_MAGIC: &[u8; 12] = b"BERRYOSVBLK!";
/// LBA1 写入 pattern（写后读回对拍——16B 即可证字节落盘往返）。
const LBA1_PATTERN: &[u8; 16] = b"berryos-vblk-w1!";
/// 盘容下限：至少 32 扇区（16KiB，容得下 16 扇区保留区与最小卷）；2026-12-03 起
/// 不再钉死 2048（1MiB 冒烟盘），放行 16MiB–2GiB 的 FAT16 数据盘与标准 MBR 盘。
const MIN_SECTORS: u64 = 32;
/// 队列深（QEMU virtio-blk QueueNumMax 远大于此；2 的幂、整环落一页）。
const QSIZE: u16 = 16;
/// DMA VMO 几何：页 0 = virtqueue，页 1 = 请求缓冲（hdr 16 + data 512 +
/// status 1 ≤ 529B，全在页内——desc 地址域不跨页）。
const DMA_LEN: u64 = 8192;
const RING_PAGE: u64 = 0;
const BUF_PAGE: u64 = 4096;
const HDR_OFF: u64 = BUF_PAGE + 0;
const DATA_OFF: u64 = BUF_PAGE + vio::BLK_HDR_SZ as u64;
const STATUS_OFF: u64 = BUF_PAGE + 528;
/// poll 帽：10s（设备完成在 ms 级——超帽 = 传输层/几何断了，loud）。
const POLL_CAP_NS: u64 = 10_000_000_000;
/// 请求等应答的自旋窗：门铃之后这么久之内不睡，紧凑轮询（判步 `vio::wait_step`）。
///
/// QEMU 的块请求自门铃到答完 15 到 133 微秒（三靴 90 个请求，中位 30 微秒上下）。旧形首查不中就睡
/// 1 毫秒，请求与下一个请求隔 1.1 到 2.8 毫秒；开机那一会儿处理器被别的任务整片
/// 占着时，这一睡还要等占着的任务时间片走完才排得回来。窗取一毫秒：罩得住常态
/// 并留余量，设备真慢（真机盘毫秒级）时每个请求最多多烧这一毫秒，之后照旧一步
/// 一睡。2026-11-30 迹点实测：改之后驱动起立的四个请求 0.12 毫秒内走完（改前这一段
/// 跨 199.8 毫秒）。
const POLL_SPIN_NS: u64 = 1_000_000;
/// poll 步进：自旋窗满之后 1ms 绝对 deadline 睡（让出 CPU，不空转烧 slice）。
const POLL_STEP_NS: u64 = 1_000_000;
/// STATUS 复位回读帽：1s（真机复位 ms 级；QEMU 同步即 0）。
const RESET_CAP_NS: u64 = 1_000_000_000;
/// trap 整洁面的复位回读帽：定次自旋（gui-inputd 同款 1e6）——不用
/// clock/sleep（两者可能正是 trap 成因）。QEMU 同步即 0（1 次即确认）；
/// 真机异步复位 ms 级，超帽只打「未确认」不拦死路（STATUS=0 写已发出，
/// 回读仅诊断）。
const TRAP_RESET_SPINS: u32 = 1_000_000;
/// 服务空闲重臂帽：wait READABLE / WRITABLE 超时 = 重臂续睡（fsmgr 同款
/// ——client 长空闲合法；真断链面 = recv/send 非 EAGAIN/BUSY 错码）。
const SVC_IDLE_NS: u64 = 10_000_000_000;

// SAFETY: 调用方单线程（main 顺序流），两窗独占；static 免 4KiB 栈帧。
/// virtqueue 暂存页（整页 vmo_write——avail.idx 状态留在这，跨请求续用）。
static mut RING: [u8; 4096] = [0; 4096];
/// 请求缓冲暂存（hdr + data + status，529B 用量）。
static mut IOB: [u8; 544] = [0; 544];
/// client 数据暂存（A-4 写方向 bounce-buffer：vmo_read 随行别名入此，
/// `blk_op` 再拷进 IOB——独立缓冲，免同体别名拷贝）。
static mut CLI: [u8; SECTOR_SZ] = [0; SECTOR_SZ];

/// 已认领槽号（trap 整洁面用——gui-inputd `CLAIMED_REGS` 同款）：None =
/// 尚未认领（find_device 面自陷时设备尚未到手，无队列可撤，trap 行为与
/// 认领前逐字相同）；Some = main 在 find_device 返回后、negotiate 前落值，
/// 此后任一 trap 点先复位设备再自陷（见 [`trap`] 文档）。
///
/// SAFETY: vblk 单线程（main 顺序流 + serve 循环，无第二线程、无信号/中断
/// 上下文）；落值只在 main 发生一次，trap 只经 `ptr::read` 取值（Option<
/// usize> 是 Copy，不取引用）——无并发读写面、无引用别名面。
static mut CLAIMED_SLOT: Option<usize> = None;

/// 扫 32 槽定位唯一 block 设备（vprobe 同款判据——**按设备类计数**：只认
/// did==block 恰一，其它占用槽不算；A-7 起同窗的 net 槽合法同席，未知 did
/// 的 loud 面由 vprobe 全窗扫描兜）。零个 block 槽返回 `None`（无块设备的
/// 拓扑——调用方转 [`serve_nodev`]）；多于一或鉴定不过照旧自陷。细节见
/// vprobe 头注。
fn find_device() -> Option<usize> {
    // 每槽授窗（vprobe 同款）：窗基 = VA + slot×STRIDE、窗长 = STRIDE（0x200）
    // ——逐字 volatile 与窗界检（4 对齐 + off+4 ≤ 窗长）收敛在 berry-hal 的
    // VirtioMmio 内部，经 Mmio trait 契约面调用，纯安全。本函数只读
    // MAGIC / DEVICE_ID / VERSION 三个鉴定寄存器、不写任何寄存器（特性
    // 与队列寄存器的读写面在 main 的协商序内）。
    let mut occupied: Option<usize> = None;
    let mut n = 0usize;
    let mut n_occupied = 0usize;
    for slot in 0..VIRTIO_MMIO_SLOTS {
        let regs = mmio(slot);
        if rd(&regs, vio::mmio::MAGIC) != vio::mmio::MAGIC_VAL {
            println!("vblk: slot {} bad magic", slot);
            trap();
        }
        let did = rd(&regs, vio::mmio::DEVICE_ID);
        if did != 0 {
            n_occupied += 1;
            if did == vio::mmio::DEVICE_ID_BLOCK {
                n += 1;
                occupied = Some(slot);
            }
        }
    }
    let slot = match (n, occupied) {
        (1, Some(s)) => s,
        (0, None) => {
            // 无块设备（MMIO 窗在、设备缺席）：不是驱动的错——转入无设备
            // 应答环（模块头「无块设备的拓扑」）。
            println!("vblk: block absent — deviceless serve (ST_RANGE)");
            return None;
        }
        _ => {
            println!(
                "vblk: block slots = {}（占用共 {}，block 须恰 1）",
                n, n_occupied
            );
            trap();
        }
    };
    let regs = mmio(slot);
    let (ver, did) = (
        rd(&regs, vio::mmio::VERSION),
        rd(&regs, vio::mmio::DEVICE_ID),
    );
    if ver != vio::mmio::VERSION_MODERN || did != vio::mmio::DEVICE_ID_BLOCK {
        println!("vblk: slot {} ver={} did={}", slot, ver, did);
        trap(); // legacy 模式（缺 force-legacy=false）或非 block
    }
    Some(slot)
}

/// 占用槽的寄存器窗（berry-hal `VirtioMmio`——基址 = VA + slot×STRIDE，
/// 窗长 = STRIDE；vblk 用到的全部偏移 ≤ CONFIG+4 = 0x104，全在 0x200 窗内）。
fn mmio(slot: usize) -> VirtioMmio {
    let Ok(regs) = VirtioMmio::new(
        (VIRTIO_MMIO_VA as usize + slot * VIRTIO_MMIO_STRIDE) as *mut u8,
        VIRTIO_MMIO_STRIDE,
    ) else {
        // null/零长窗拒（VA 非 0、stride=0x200 常量——现几何下不可达；
        // 防窗几何面未来漂移的 loud 兜底，vprobe 同款）。
        println!("vblk: slot {} 授窗拒（窗基/窗长非法）", slot);
        trap();
    };
    regs
}

/// 读薄层：字节偏移直通 HAL `read32`。保留本层（而非像 vprobe 直接
/// `regs.read32(..)`）是为让 negotiate / setup_queue / blk_op / serve
/// 的函数体与接 HAL 前逐字相同——只改签名。
fn rd(regs: &VirtioMmio, off: usize) -> u32 {
    regs.read32(off)
}

/// 写薄层：同 [`rd`]——字节偏移直通 HAL `write32`。
fn wr(regs: &mut VirtioMmio, off: usize, v: u32) {
    regs.write32(off, v)
}

/// modern 协商：复位 → ACK|DRIVER → 特性页读 → 只收 VERSION_1（页 1
/// bit0 = 全局 bit32）→ FEATURES_OK 回读验。blk 特性页 0 一概不收
/// （RO/EVENT_IDX/INDIRECT/MULTIQUEUE 全不需要——v1 最小面）。
fn negotiate(regs: &mut VirtioMmio) {
    // 规范复位序：写 0 后轮询读回 STATUS==0 再置 ACK|DRIVER（真机复位异
    // 步、未完成即置位可致状态机错乱——Linux virtio_mmio 同款回读等）。
    wr(regs, vio::mmio::STATUS, 0);
    let mut now = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
        trap();
    }
    let reset_deadline = now + RESET_CAP_NS;
    while rd(regs, vio::mmio::STATUS) != 0 {
        if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 || now >= reset_deadline {
            println!("vblk: STATUS 复位回读超时");
            trap();
        }
        if berry_thread_sleep(now + POLL_STEP_NS) != 0 {
            trap();
        }
    }
    wr(
        regs,
        vio::mmio::STATUS,
        vio::ST_ACKNOWLEDGE | vio::ST_DRIVER,
    );
    wr(regs, vio::mmio::DEV_FEAT_SEL, 0);
    let _f0 = rd(regs, vio::mmio::DEV_FEAT); // 读面完整走（收下哪些在写侧表达）
    wr(regs, vio::mmio::DEV_FEAT_SEL, 1);
    let f1 = rd(regs, vio::mmio::DEV_FEAT);
    if f1 & vio::FEAT_VERSION_1 == 0 {
        println!("vblk: 无 VERSION_1（f1={:#x}）", f1);
        trap(); // modern 传输层必供（规范 MUST）；缺席 = 传输层异常
    }
    wr(regs, vio::mmio::DRV_FEAT_SEL, 0);
    wr(regs, vio::mmio::DRV_FEAT, 0);
    wr(regs, vio::mmio::DRV_FEAT_SEL, 1);
    wr(regs, vio::mmio::DRV_FEAT, vio::FEAT_VERSION_1);
    wr(
        regs,
        vio::mmio::STATUS,
        vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK,
    );
    let st = rd(regs, vio::mmio::STATUS);
    if st != vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK {
        println!("vblk: FEATURES_OK 回读 {:#x}", st);
        trap(); // 设备撤 FEATURES_OK/置 FAILED = 协商拒绝
    }
}

/// DMA VMO + 队列几何（desc/avail/used 三址 + 缓冲三址的后备 PA）。
struct Dma {
    vmo: Handle,
    lay: vio::RingLayout,
    hdr_pa: u64,
    data_pa: u64,
    status_pa: u64,
}

/// 建队列：VMO 自建两页 → get_phys 查后备 → Q_SEL/Q_NUM/三址 LOW+HIGH/
/// Q_READY=1（modern 序；v2 专属拆址寄存器，legacy PFN 不在册）。
fn setup_queue(regs: &mut VirtioMmio) -> Dma {
    let lay = match vio::RingLayout::new(QSIZE as usize) {
        Some(l) => l,
        None => trap(), // qsize=16 恒成立；防御面（布局几何是编译期已知）
    };
    let mut vmo = 0 as Handle;
    if berry_vmo_create(DMA_LEN, 0, &mut vmo) != 0 || vmo == 0 {
        println!("vblk: vmo_create 失败");
        trap();
    }
    if berry_vmo_commit(vmo, 0, DMA_LEN) != 0 {
        println!("vblk: commit 失败");
        trap();
    }
    // 页后备 PA（已 commit——NotCommitted 面不可达，防御行）。
    let mut ring_pa = 0u64;
    let mut buf_pa = 0u64;
    if berry_vmo_get_phys(vmo, RING_PAGE, &mut ring_pa) != 0
        || berry_vmo_get_phys(vmo, BUF_PAGE, &mut buf_pa) != 0
    {
        println!("vblk: get_phys 失败");
        trap();
    }
    let d = Dma {
        vmo,
        lay,
        hdr_pa: buf_pa + (HDR_OFF - BUF_PAGE),
        data_pa: buf_pa + (DATA_OFF - BUF_PAGE),
        status_pa: buf_pa + (STATUS_OFF - BUF_PAGE),
    };
    // 队列 0 建制（Q_READY=0 复位起手——重跑幂等面）。
    wr(regs, vio::mmio::Q_SEL, 0);
    let qmax = rd(regs, vio::mmio::Q_NUM_MAX);
    if qmax < QSIZE as u32 {
        println!("vblk: QueueNumMax={} < {}", qmax, QSIZE);
        trap();
    }
    wr(regs, vio::mmio::Q_NUM, QSIZE as u32);
    wr(regs, vio::mmio::Q_READY, 0);
    wr(regs, vio::mmio::Q_DESC_LOW, ring_pa as u32);
    wr(regs, vio::mmio::Q_DESC_HIGH, (ring_pa >> 32) as u32);
    wr(regs, vio::mmio::Q_AVAIL_LOW, (ring_pa + lay.avail_off as u64) as u32);
    wr(regs, vio::mmio::Q_AVAIL_HIGH, ((ring_pa + lay.avail_off as u64) >> 32) as u32);
    wr(regs, vio::mmio::Q_USED_LOW, (ring_pa + lay.used_off as u64) as u32);
    wr(regs, vio::mmio::Q_USED_HIGH, ((ring_pa + lay.used_off as u64) >> 32) as u32);
    wr(regs, vio::mmio::Q_READY, 1);
    if rd(regs, vio::mmio::Q_READY) != 1 {
        println!("vblk: Q_READY 回读 != 1");
        trap();
    }
    d
}

/// 单请求执行：暂存面组帧（hdr/data/status=0xff）→ ring 页重排（desc 三
/// 链 + publish）→ 整页 vmo_write → QueueNotify → poll used.idx 前进 +
/// status==0 → 读回数据面（`iob[16..528]`）。`out` 返数据切片视图由调用
/// 方对拍（None = 写方向不回读）。同步单在途（v1 纪律：不记账在途数，
/// publish 的 idx 单调即对账）。
fn blk_op(d: &Dma, regs: &mut VirtioMmio, typ: u32, sector: u64, wr_data: Option<&[u8]>) {
    // SAFETY: 单线程独占窗（同 fsmgr 惯例）。
    let ring: &mut [u8; 4096] = unsafe { &mut *core::ptr::addr_of_mut!(RING) };
    let iob: &mut [u8; 544] = unsafe { &mut *core::ptr::addr_of_mut!(IOB) };
    // —— 请求缓冲：hdr + （写方向）数据 + status 置 0xff（完成后设备写 0）。
    if vio::put_blk_hdr(iob, 0, typ, sector).is_none() {
        trap(); // 544B 放 16B 恒成立；防御面
    }
    if let Some(w) = wr_data {
        iob[vio::BLK_HDR_SZ..vio::BLK_HDR_SZ + w.len()].copy_from_slice(w);
    }
    iob[(STATUS_OFF - BUF_PAGE) as usize] = 0xff;
    if berry_vmo_write(d.vmo, iob.as_ptr(), BUF_PAGE, iob.len() as usize) != 0 {
        trap();
    }
    // —— ring 页：三描述符链（hdr→data→status；读方向 data 置 WRITE）。
    // 三处 None 一律 loud（与下方 publish 分支同款执法——此前 `let _` 静
    // 默吞掉 = 描述符未落环仍 publish，设备读到陈旧 desc 行；几何恒在页
    // 内，防御面）。
    let data_f = vio::DESC_F_NEXT
        | if typ == vio::BLK_T_IN {
            vio::DESC_F_WRITE
        } else {
            0
        };
    if vio::put_desc(ring, &d.lay, 0, d.hdr_pa, vio::BLK_HDR_SZ as u32, vio::DESC_F_NEXT, 1)
        .is_none()
    {
        println!("vblk: put_desc 拒 desc 0（hdr）");
        trap();
    }
    if vio::put_desc(ring, &d.lay, 1, d.data_pa, vio::BLK_SECTOR_SZ as u32, data_f, 2).is_none() {
        println!("vblk: put_desc 拒 desc 1（data）");
        trap();
    }
    if vio::put_desc(ring, &d.lay, 2, d.status_pa, 1, vio::DESC_F_WRITE, 0).is_none() {
        println!("vblk: put_desc 拒 desc 2（status）");
        trap();
    }
    let expect = {
        let old = vio::get_u16(ring, d.lay.avail_off + 2).unwrap_or(0);
        if vio::publish(ring, &d.lay, 0).is_none() {
            trap(); // 布局几何恒在页内；防御面
        }
        old.wrapping_add(1)
    };
    // 仅写驱动独占的前半（desc + avail = `[0..used_off)`），绝不覆写设备独占的
    // used 环（`[used_off..4096)`）——旧 4096B 整页写每次都把 `used.idx` 抹回 0，
    // 第 65,536 次 I/O（`expect = 0xFFFF.wrapping_add(1) == 0`）会当场误判完成、
    // 读到未落盘的 `status=0xff` 并 `trap()` 杀掉整个块设备驱动。
    if berry_vmo_write(d.vmo, ring.as_ptr(), RING_PAGE, d.lay.used_off) != 0 {
        trap();
    }
    // 发布屏障（publish() 调用方契约）：此前一切 Normal 写（缓冲页 + ring
    // 页经 SVC 落后备帧）→ Device 门铃写排序——dmb ish 后再敲 QueueNotify。
    // TCG 无内存模型恒绿；真机缺此 = 门铃先达总线、设备读陈旧 avail.idx
    // → poll 10s 假超时（Linux virtio_wmb/__iowmb 同位）。
    // SAFETY: 纯屏障指令，无内存操作数。
    unsafe { core::arch::asm!("dmb ish") };
    wr(regs, vio::mmio::Q_NOTIFY, 0);
    // —— poll：used.idx 前进 + status 归零（10s 帽；先紧凑轮询 `POLL_SPIN_NS`，
    // 再 1ms 步进让出 CPU——判步 `vio::wait_step`）。
    // idx 短读 2 字节、偏移 used_off+2——used_off 本身是 flags 位（无
    // EVENT_IDX 时恒 0），读错位 = 恒不前进的假超时（排障实踩）。
    let mut now = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
        trap();
    }
    let start = now;
    loop {
        let mut u = [0u8; 2];
        if berry_vmo_read(d.vmo, u.as_mut_ptr(), RING_PAGE + d.lay.used_off as u64 + 2, 2) != 0 {
            trap();
        }
        if u[0] as u16 | (u[1] as u16) << 8 == expect {
            break;
        }
        if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
            trap();
        }
        match vio::wait_step(now.saturating_sub(start), POLL_CAP_NS, POLL_SPIN_NS) {
            vio::WaitStep::Poll => continue,
            vio::WaitStep::Sleep => {
                if berry_thread_sleep(now + POLL_STEP_NS) != 0 {
                    trap();
                }
            }
            vio::WaitStep::GiveUp => {
                println!("vblk: sector {} used ring 超时（期 idx={}）", sector, expect);
                trap();
            }
        }
    }
    let mut st = [0u8; 1];
    if berry_vmo_read(d.vmo, st.as_mut_ptr(), STATUS_OFF, 1) != 0 || st[0] != 0 {
        println!("vblk: sector {} status={:#x}", sector, st[0]);
        trap();
    }
    // 整洁面：中断状态确认（poll 模型下设备侧 INT_SOURCE 已置——ACK 清之，
    // 防 config change 位滞留误导后续驱动）。
    let isr = rd(regs, vio::mmio::INT_STATUS);
    if isr != 0 {
        wr(regs, vio::mmio::INT_ACK, isr);
    }
    // —— 读方向：收回数据面。
    if typ == vio::BLK_T_IN && berry_vmo_read(d.vmo, iob.as_mut_ptr(), BUF_PAGE, iob.len() as usize) != 0
    {
        trap();
    }
}

/// LBA0 是否带分区表——只看 LBA0 自身事实，不看 [`berry_partition::parse`]
/// 的结论：尾签名 0x55AA 在且 4 个 MBR 槽任一 type 非零（含 0xEE 保护条）
/// 即有表，返回首个非零槽的 type；否则 [`None`]（裸盘 / 整盘 FAT / 4 槽
/// 全空的 MBR）。决定启动自验是否写 LBA1——解析失败 ≠ 无表（BLKD 自验
/// 写 LBA5 落在 GPT 条目区，重启后解析报错但主头仍在 LBA1）。
fn lba0_table_type(sector: &[u8]) -> Option<u8> {
    if sector.len() < SECTOR_SZ || sector[510] != 0x55 || sector[511] != 0xAA {
        return None;
    }
    (0..berry_partition::MBR_SLOTS)
        .map(|s| sector[berry_partition::MBR_TABLE_OFF + s * 16 + 4])
        .find(|&t| t != 0)
}

fn main() {
    if let Ok(profile) = std::env::var("BERRY_DATA_PORT") {
        match profile.as_str() {
            "desktop" => ahci::start(true),
            "core" => ahci::start(false),
            _ => serve_nodev(),
        }
    }
    let Some(slot) = find_device() else {
        serve_nodev();
    };
    // 认领落值（find_device 之后、negotiate 之前）：negotiate 的 STATUS=0 起
    // 设备进入驱动掌控、setup_queue 后持 DMA 帧——此后任一 trap 点先复位
    // 再自陷（见 trap 文档）。认领之前的 trap 行为不变。
    // SAFETY: 单线程独写（CLAIMED_SLOT 的 SAFETY 注释）。
    unsafe { core::ptr::addr_of_mut!(CLAIMED_SLOT).write(Some(slot)) };
    let mut regs = mmio(slot);
    negotiate(&mut regs);
    let d = setup_queue(&mut regs);
    // 盘容（config capacity u64 = 两寄存器拼）：放行 ≥ MIN_SECTORS 的任意盘容
    // （1MiB 冒烟盘 2048 扇区照旧通过；FAT16 大数据盘 32768..4194304 扇区同路服务）。
    let cap = (rd(&regs, vio::mmio::CONFIG) as u64)
        | ((rd(&regs, vio::mmio::CONFIG + 4) as u64) << 32);
    if cap < MIN_SECTORS {
        println!("vblk: capacity={} < 最小 {}", cap, MIN_SECTORS);
        trap();
    }
    // 队制就绪——此后设备可消费 avail（规范序：DRIVER_OK 最后置）。
    wr(
        &mut regs,
        vio::mmio::STATUS,
        vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK | vio::ST_DRIVER_OK,
    );
    // 存储栈 P0-2 刀 2：分区表探测（berry-partition::parse——读盘经闭包
    // 注入：blk_op 单扇区 IN + IOB bounce 拷出；LBA↔盘容对账归消费侧，
    // 表声称越盘容即 Reader 拒）。结果只打日志（教学可见性：vblk 从此
    // 看得见盘上的分区布局）；解析失败/空表**不杀服务**（印章盘 =
    // superfloppy 形合法面，按整盘服务继续；多分区按 RPC 暴露归 v2）。
    //
    // **探测必须先于一切写**（启动序顺序缺陷勘正）：GPT 主头在 LBA1、
    // MBR 首分区可能自 LBA1 起——原序「写自验 LBA1 → 再探测」会把带分区
    // 表的盘主头/首分区引导扇区整体覆盖（真机实测：GPT 盘打出「bad GPT
    // signature at LBA1」、MBR 盘分区行虽对但首分区引导扇区已毁）。探测
    // 只读、先行无害；有表即跳过下方 LBA1 自验写（双向活证让位给盘上
    // 既有数据——之后读写由正常 IO 走）。
    //
    // **跳写判定只看 LBA0 自身事实，不看解析结论**：尾签名 0x55AA 在且
    // MBR 槽任一 type 非零（含 0xEE 保护条）即视为有表。解析失败 ≠ 无表
    // ——BLKD 自验恒写 LBA5（落在标准 GPT 条目区 LBA2..33），同一块盘
    // 重启后解析报 BadEntrySpan 但 LBA1 主头仍在，若按解析项数判会把
    // 主头盖掉；空 GPT（合法头 + 条目全零）解析为 Ok(空) 同理。只有无
    // 0x55AA（smoke/mkfat 整盘 FAT 盘）或 0x55AA 且 4 槽全 0 才照旧写
    // 自验。
    let parts = berry_partition::parse(
        |lba, buf| -> berry_partition::Result<()> {
            if lba >= cap {
                return Err(berry_partition::Error::Reader);
            }
            blk_op(&d, &mut regs, vio::BLK_T_IN, lba, None);
            // SAFETY: 单线程独占窗；blk_op 已把数据读回 IOB[16..528]。
            let iob: &[u8; 544] = unsafe { &*core::ptr::addr_of!(IOB) };
            buf.copy_from_slice(&iob[vio::BLK_HDR_SZ..vio::BLK_HDR_SZ + buf.len()]);
            Ok(())
        },
        SECTOR_SZ as u64,
    );
    // ①读 LBA0：先判是否带 MBR 分区表（跳写与免印章判据只看 LBA0 自身事实）。
    // 标准 MBR 盘（如外部造的 FAT16 数据盘 / 整盘镜像）LBA0 是引导代码而非 BerryOS
    // 印章——跳过印章断言与 LBA1 自验写，只读放行；无分区表的盘（1MiB 冒烟盘与
    // mkfat --data 盘）照旧验 `BERRYOSVBLK!` 印章 + LBA1 写读回对拍。
    blk_op(&d, &mut regs, vio::BLK_T_IN, 0, None);
    // SAFETY: 单线程；上一步 blk_op 已把 LBA0 读回 IOB[16..528]。
    let table_type = unsafe {
        let iob: &[u8; 544] = &*core::ptr::addr_of!(IOB);
        lba0_table_type(&iob[vio::BLK_HDR_SZ..vio::BLK_HDR_SZ + SECTOR_SZ])
    };
    let prod_form = std::env::var_os("BERRY_PROD_FORM").is_some();
    if let Some(t) = table_type {
        // 有表：不要求 LBA0 印章，LBA1（或任何扇区）都不写——保护分区表与首分区引导扇区。
        println!(
            "vblk: LBA0 带 MBR 分区表（槽 type={:#04x}），跳过 LBA1 自验写",
            t
        );
    } else if prod_form {
        // 生产态挂入未格式化或损坏的外部数据盘时，绝不能 self-trap 炸掉 vblk 导致
        // svcmgr 级联丢输入设备——照常进入常驻服务，由 fsmgr 拒挂并体面回落 RAM-only。
        println!("vblk: LBA0 无 MBR（prod 态跳过冒烟印章与 LBA1 写自验，按原盘常驻服务）");
    } else {
        // SAFETY: 单线程，读回数据在 IOB[16..]。
        let got: &[u8] = unsafe {
            let iob: &[u8; 544] = &*core::ptr::addr_of!(IOB);
            &iob[vio::BLK_HDR_SZ..vio::BLK_HDR_SZ + LBA0_MAGIC.len()]
        };
        if got != &LBA0_MAGIC[..] {
            println!("vblk: LBA0 魔数不符（got={:?}）", &got[..4]);
            trap();
        }
        // ②写 LBA1 pattern → ③读回逐字节对拍（写读往返 = 块设备双向活证）。
        blk_op(&d, &mut regs, vio::BLK_T_OUT, 1, Some(&LBA1_PATTERN[..]));
        blk_op(&d, &mut regs, vio::BLK_T_IN, 1, None);
        // SAFETY: 同上。
        let got: &[u8] = unsafe {
            let iob: &[u8; 544] = &*core::ptr::addr_of!(IOB);
            &iob[vio::BLK_HDR_SZ..vio::BLK_HDR_SZ + LBA1_PATTERN.len()]
        };
        if got != &LBA1_PATTERN[..] {
            println!("vblk: LBA1 读回不符");
            trap();
        }
    }
    match parts {
        // 非空表：格式化收口到 berry-partition `display`（单源——此前的
        // 手拼循环退役，单分区由「1 partitions」勘正为「1 partition」）；
        // 前缀「vblk: 」与行终止归本处。
        Ok(ps) if !ps.is_empty() => println!("vblk: {}", berry_partition::display(&ps)),
        Ok(_) => println!("vblk: no partitions（空表，按整盘服务）"),
        Err(e) => println!("vblk: 分区表解析 {}（按整盘服务）", e),
    }
    println!("VBLK ok cap={} slot={}", cap, slot);
    // 开机事件环（契约 §6.1 第 20 行「SYS_VBLK | vblk | 就绪」）：与 `VBLK ok` 同一
    // 时刻投一条——本进程由 svcmgr 经 SpawnSpec.boot_role 授予角色；返回非零一律
    // 忽略（无角色 -EACCES / 老内核无 0x43 号），零新增串口行。
    let _ = berry_boot_event(0, STAGE_SYS_VBLK, 0);
    // A-4：自验毕即转常驻服务（A-3 的 main 返回 = exit(0) + svcmgr reap
    // 退役）——DMA VMO 不再 close（服务存续期间恒用；无映射零 unmap 面，
    // 表槽随服务生命周期常驻 = 有界）。
    serve(&d, &mut regs, cap);
}

/// 无块设备拓扑的常驻应答环（模块头「无块设备的拓扑」；vnet `serve_nodev`
/// 的 A2-3 同款）：[`find_device`] 数到零个 block 槽时 main 转入此处。
/// 严格串行 RPC 的收、回收随行别名、应答三步与 [`serve`] 逐字同形，只是
/// 没有设备面——请求解析得过且随行恰 1 个句柄答 `ST_RANGE`（无设备 =
/// 容量零，任何扇区都越界：客户端的既有分诊面零改动——svcmgr 的 BLKD
/// 自验落 `eco: blkd write` 降级行、fsmgr 拿不到已过门的端点走 RAM-only），
/// 随行句柄数不符或解析不过答 `ST_BAD`（协议面拒）。常驻纪律同 [`serve`]：
/// 不退出、client 错误一律应答服务不死、空队 wait 超时重臂。
fn serve_nodev() -> ! {
    let h = gift2_h();
    if h == 0 {
        // 同 serve()：env 块无 gift[2] = 没走 A-4 拓扑——无端可听，park。
        berry_libc::park();
    }
    // 开机事件环：无设备拓扑也「就绪」（应答环已在位——ST_RANGE 语义），照投
    // `SYS_VBLK` 一次，进度条不因拓扑缺块设备而卡在这一站（契约 §6.1「就绪」）。
    let _ = berry_boot_event(0, STAGE_SYS_VBLK, 0);
    let mut msg = [0u8; 256];
    let mut rep = [0u8; 1];
    let mut hs = [0 as Handle; 8];
    loop {
        let mut nb = msg.len();
        let mut nh = hs.len();
        let s = berry_channel_recv(h, msg.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh);
        if s != 0 {
            if s == BERRY_ERR_AGAIN {
                // 空队：wait READABLE（10s 帽**重臂**——空闲合法面）。
                let mut obs = 0u64;
                let _ = berry_object_wait_one(h, SIGNAL_READABLE, now() + SVC_IDLE_NS, &mut obs);
                continue;
            }
            trap(); // 非 -EAGAIN 错码 = 通道链断（真死亡面，不重臂）
        }
        let mut st = if nh != 1 {
            ST_BAD // 随行 VMO 缺（0）或多带（2+）——协议面拒
        } else if parse_request(&msg[..nb]).is_some() {
            ST_RANGE // 合法请求、无设备：任何扇区都越界
        } else {
            ST_BAD
        };
        // 随行别名一律回收（serve() 同款：fresh dup per 请求；EBUSY = client
        // 送出已映射进其地址空间的唯一 handle——降级 ST_BAD，令牌留本表
        // 有界泄漏，服务不死）。
        for i in 0..nh {
            if hs[i] != 0 {
                let s = berry_handle_close(hs[i]);
                if s == BERRY_ERR_BUSY {
                    st = ST_BAD;
                } else if s != 0 {
                    trap();
                }
            }
        }
        if encode_reply(&mut rep, st).is_none() {
            trap(); // 1B + 在册 st 恒成立；防御面
        }
        send_reply(h, &rep);
    }
}

/// 服务循环（常驻不归）：严格串行 RPC——recv（空队重臂）→ 解析 → VMO
/// 数据面往返 → close 随行别名 → 应答。client 错误一律 ST_BAD/ST_RANGE
/// 应答（服务不死）；设备面失败走 blk_op 内 trap（loud）。
fn serve(d: &Dma, regs: &mut VirtioMmio, cap: u64) -> ! {
    serve_with(cap, |sector, data, writing| {
        if writing {
            blk_op(d, regs, vio::BLK_T_OUT, sector, Some(data));
        } else {
            blk_op(d, regs, vio::BLK_T_IN, sector, None);
            // SAFETY: single outstanding request in the virtio transport.
            let iob = unsafe { &*core::ptr::addr_of!(IOB) };
            data.copy_from_slice(&iob[vio::BLK_HDR_SZ..vio::BLK_HDR_SZ + SECTOR_SZ]);
        }
        true
    })
}

fn serve_with(cap: u64, mut op: impl FnMut(u64, &mut [u8; SECTOR_SZ], bool) -> bool) -> ! {
    let h = gift2_h();
    if h == 0 {
        // env 块无 gift[2] = svcmgr 没走 A-4 拓扑（旧归档）——服务无端可
        // 听，park 挂起（标记缺失 loud 兜底，不 trap 污染 dump）。
        berry_libc::park();
    }
    let mut msg = [0u8; 256];
    let mut rep = [0u8; 1];
    // 随行 handle 收口容量 6（协议定值 1；= CHAN_HND_MAX 上限——T-1 起
    // 4→6；富余 = 多带面走 nh!=1 → ST_BAD 拒——若按 1 收，多带消息
    // -EINVAL 会误入链断 trap 杀服务）。
    let mut hs = [0 as Handle; 8];
    loop {
        let mut nb = msg.len();
        let mut nh = hs.len();
        let s = berry_channel_recv(h, msg.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh);
        if s != 0 {
            if s == BERRY_ERR_AGAIN {
                // 空队：wait READABLE（10s 帽**重臂**——空闲合法面）。
                let mut obs = 0u64;
                let _ = berry_object_wait_one(h, SIGNAL_READABLE, now() + SVC_IDLE_NS, &mut obs);
                continue;
            }
            trap(); // 非 -EAGAIN 错码 = 通道链断（真死亡面，不重臂）
        }
        let mut st = if nh != 1 {
            ST_BAD // 随行 VMO 缺（0）或多带（2+）——协议面拒
        } else {
            match parse_request(&msg[..nb]) {
                Some(Req::Read { sector }) if sector < cap => {
                    // SAFETY: single-threaded request loop; no reference escapes.
                    let data = unsafe { &mut *core::ptr::addr_of_mut!(CLI) };
                    if !op(sector, data, false) || berry_vmo_write(hs[0], data.as_ptr(), 0, SECTOR_SZ) != 0 {
                        ST_BAD // client VMO 访问失败（未 commit/尺寸不足）——服务不死
                    } else {
                        ST_OK
                    }
                }
                Some(Req::Write { sector }) if sector < cap => {
                    // SAFETY: 单线程独占窗。
                    let cli: &mut [u8; SECTOR_SZ] = unsafe { &mut *core::ptr::addr_of_mut!(CLI) };
                    if berry_vmo_read(hs[0], cli.as_mut_ptr(), 0, SECTOR_SZ) != 0 {
                        ST_BAD
                    } else if op(sector, cli, true) {
                        ST_OK
                    } else {
                        ST_BAD
                    }
                }
                Some(_) => ST_RANGE, // 解析过且恰 1 VMO → 只剩扇区越界一途
                None => ST_BAD,
            }
        };
        // 随行别名一律回收（fresh dup per 请求——合法路径用毕即归零 Drop
        // 还帧；坏路径未用同收）。client 送出「已映射进其地址空间的唯一
        // handle」时内核对映射中 VMO 的销毁性 close 拒 -EBUSY——降级
        // ST_BAD 应答（令牌留本表有界泄漏，服务不死，nh!=1 同族协议面），
        // 不进 trap（对抗审查实抓：trap = 常驻服务被单个坏 client 杀死）。
        for i in 0..nh {
            if hs[i] != 0 {
                let s = berry_handle_close(hs[i]);
                if s == BERRY_ERR_BUSY {
                    st = ST_BAD;
                } else if s != 0 {
                    trap();
                }
            }
        }
        // 应答：fsmgr send_reply 同款（满 → wait WRITABLE 重臂）。
        if encode_reply(&mut rep, st).is_none() {
            trap(); // 1B + 在册 st 恒成立；防御面
        }
        send_reply(h, &rep);
    }
}

/// 应答发送（满 -EBUSY → wait WRITABLE 重臂；对端 DEAD 丢掉这条应答即返
/// ——client 先死不杀常驻服务，分类单源 `classify_send`；其余错码 trap）。
/// 严格串行 RPC 下 client 恒阻塞等应答、队列深 1 用量——EBUSY 实战不可达，
/// 重臂只是防御形态（fsmgr 同款）。
fn send_reply(h: Handle, rep: &[u8; 1]) {
    let mut obs = 0u64;
    loop {
        let s = berry_channel_send(h, rep.as_ptr(), 1, core::ptr::null(), 0);
        match classify_send(s) {
            SendOutcome::Queued => return,
            // 对端 DEAD：无人能再收，状态字节无处可投——丢弃即返（无随行句柄）。
            SendOutcome::PeerGone => return,
            SendOutcome::Fatal(_) => trap(),
            SendOutcome::Busy => {}
        }
        let _ = berry_object_wait_one(h, SIGNAL_WRITABLE, now() + SVC_IDLE_NS, &mut obs);
    }
}

/// now = clock_read（失败 trap——时钟是启动关键原语）。
fn now() -> u64 {
    let mut t = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
        trap();
    }
    t
}

/// 自陷：读未映射地址 → D-abort(lower) → `user_fault_exit` 只死自己
/// （vprobe 同款——链断 loud，`VBLK ok` 缺失 = smoke FAIL 兜底）。
///
/// **整洁面先行**（gui-inputd `CLAIMED_REGS` 同款）：已认领槽（
/// [`CLAIMED_SLOT`]）则先 STATUS=0 复位设备、有界回读，再自陷——trap 只死
/// 自己，但 DRIVER_OK 下 avail 环仍指向 DMA VMO 帧时，设备仍可完成在途
/// 请求、往这些帧里写（poll 超时 trap 即此场景：请求尚可能在飞）；进程
/// 死后内核回收帧 = 设备写已回收帧、静默腐化无关进程。复位窗经
/// `VirtioMmio::new` 原参重建（**不走 [`mmio`]**——其 Err 分支会再次 trap
/// 成递归），授窗失败只打印原因并跳过复位；回读帽 = [`TRAP_RESET_SPINS`]
/// 定次自旋（不依赖 clock/sleep——两者可能正是 trap 成因），未确认不拦
/// 死路。认领前触发的 trap 行为不变（设备尚未到手，无队列可撤）。
#[cold]
fn trap() -> ! {
    // SAFETY: 单线程进程；CLAIMED_SLOT 认领后恒定——取值（Option<usize>
    // 是 Copy）不取引用。
    let claimed = unsafe { core::ptr::read(core::ptr::addr_of!(CLAIMED_SLOT)) };
    if let Some(slot) = claimed {
        match VirtioMmio::new(
            (VIRTIO_MMIO_VA as usize + slot * VIRTIO_MMIO_STRIDE) as *mut u8,
            VIRTIO_MMIO_STRIDE,
        ) {
            Ok(mut regs) => {
                wr(&mut regs, vio::mmio::STATUS, 0);
                let mut confirmed = false;
                for _ in 0..TRAP_RESET_SPINS {
                    if rd(&regs, vio::mmio::STATUS) == 0 {
                        confirmed = true;
                        break;
                    }
                    core::hint::spin_loop();
                }
                println!(
                    "vblk: trap 前 slot {} 复位 STATUS 回读{}",
                    slot,
                    if confirmed { "确认" } else { "未确认" }
                );
            }
            Err(e) => println!(
                "vblk: trap 前 slot {} 复位授窗拒 {:?}（跳过复位）",
                slot, e
            ),
        }
    }
    // SAFETY: 故意触发的未映射读（0x4000_0000 家族惯例值）。
    unsafe { core::ptr::read_volatile(0x4000_0000usize as *const u64) };
    loop {
        core::hint::spin_loop();
    }
}
