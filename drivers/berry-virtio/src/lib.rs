//! virtio 1.x split virtqueue 布局/编解码（P6 A-3，virtio 规范 §2.6/§5.2）。
//!
//! 纯函数纪律（`berry-loader`/`berry-fsproto` 同款）：零分配、零 unsafe、
//! 零依赖；输入只借用，输出写调用方切片——**编不出就拒绝（None），不截断**。
//! host 单测全盖（`tests/layout.rs`）；消费者 vblk（用户态块设备驱动）经
//! path 依赖双端共用。
//!
//! 范围：split queue（packed ring 留 v2）+ virtio-mmio v2 寄存器偏移表
//! （规范冻结值，表驱动单源）+ virtio-blk 请求头 + virtio-input 事件/config
//! 编解码（`input` 模块，GUI-4 段①）。volatile MMIO 读写留在
//! 驱动本体（副作用面不进纯函数 crate）——本 crate 只管「内存里的字节
//! 长什么样」。
//!
//! 几何前提（vblk 的消费决策，写在这防后来者踩）：qsize=16 时 desc(256B)
//! + avail(38B) + used(134B) 共 428B——**整 virtqueue 落一页**，描述符
//! 地址域只指向本页与缓冲页 ⇒ 单页天然物理连续，无需多页连续分配
//! （帧分配器无连续性保证，跨页 DMA 结构 = 逐 desc 指各自页基 + 偏移）。

#![cfg_attr(not(test), no_std)]

pub mod gpu;
pub mod input;

/// split 描述符表项：addr u64 + len u32 + flags u16 + next u16 = 16B（规范 §2.6.1）。
pub const DESC_SZ: usize = 16;
/// avail ring 头（flags u16 + idx u16）+ ring[qsize] u16 + used_event u16（无
/// EVENT_IDX 协商时设备不读 used_event——占位保偏移算术显式）。
pub const AVAIL_HDR: usize = 4;
/// used ring 头（flags u16 + idx u16）+ ring[qsize]（id u32 + len u32）+
/// avail_event u16。
pub const USED_HDR: usize = 4;
pub const USED_ENT: usize = 8;

/// 描述符 flags：NEXT(1) = 链有下家；WRITE(2) = device-write（读方向缓冲/
/// 状态字节）；INDIRECT(4) = 本描述符指向一张间接描述符表（表项即 DESC
/// 布局连续排布，链在表内续——规范 §2.6.5.1）。B1-c（显示与加速体系 02 号
/// §3.2 坑①）首启用：ATTACH_BACKING 的 mem_entry 表随行可达 8KB 级，超单页
/// virtqueue 的 desc 槽预算，间接表把链挪出 ring 页（首消费者 guifbd vgpu
/// 后端；vblk/vnet 直链面零漂移）。
pub const DESC_F_NEXT: u16 = 1;
pub const DESC_F_WRITE: u16 = 2;
pub const DESC_F_INDIRECT: u16 = 4;

/// 传输层特性位（规范 §6）：页 1（bit 32 起）——VERSION_1 必收（现代 v2
/// 传输层的协商下限；驱动不收 = 设备可不置 FEATURES_OK）。
pub const FEAT_VERSION_1: u32 = 1 << 0; // 页 1 的 bit0 = 全局 bit 32

/// VIRTIO_F_INDIRECT_DESC（规范 §6 页 0 bit28 = 全局 bit 28）：协商后描述
/// 笔可置 [`DESC_F_INDIRECT`]。QEMU virtio 设备侧 `indirect_desc` 默认 on
/// （05 号 S1 实录 §2.1 读数）；B1-c 起协商消费（guifbd vgpu 后端控制队列）。
pub const FEAT_INDIRECT_DESC: u32 = 1 << 28;

/// 设备状态位（规范 §2.1）：复位恒 0 起，ACK → DRIVER → FEATURES_OK（回读
/// 验设备未撤）→ 建队列 → DRIVER_OK（此后设备可用）。
pub const ST_ACKNOWLEDGE: u32 = 1;
pub const ST_DRIVER: u32 = 2;
pub const ST_DRIVER_OK: u32 = 4;
pub const ST_FEATURES_OK: u32 = 8;
/// 设备「活着交接」的判据：四个状态位全置——装载器把显示设备驱动到
/// DRIVER_OK 之后离开、没复位。恰等于这个值的设备才许续用（见
/// [`LIVE_CTRL_PUBLISHED`]）；多一位少一位都按「不是装载器留下的」走复位初始化。
pub const ST_LIVE: u32 = ST_ACKNOWLEDGE | ST_DRIVER | ST_FEATURES_OK | ST_DRIVER_OK;

/// 显示设备活着交接时，控制队列上已发布的命令数（装载器 → 显示服务）。
///
/// 装载器退出 Boot Services 之后自己驱动 virtio-gpu 把第 0 帧挂成扫描源，离开时
/// 不复位设备——复位会把扫描输出拆掉，屏上立刻换成 QEMU 的
/// `Display output is not active.` 占位图。显示服务接管时读设备状态：恰为
/// [`ST_LIVE`] 就不复位，把控制队列换到自己的环上，新环的 `avail.idx` 与
/// `used.idx` 从这个数续起（[`seed_live`]）。设备侧的消费游标停在装载器发布完
/// 的位置，新环的序号必须与之衔接：对不上，设备把首个缓冲当成六万多条积压而
/// 自断。
///
/// 两头各有测试钉着：装载器侧断言收尾序恰好发布这么多条
/// （`bootloader/berryboot/app/src/scanout.rs`），显示服务侧断言续用序按它
/// 播种（`user/bins/guifbd/src/guest.rs` 的宿主测试）。
pub const LIVE_CTRL_PUBLISHED: u16 = 5;

/// virtio-blk 请求头（规范 §5.2.6）：type u32（0 IN 读 / 1 OUT 写 / …）+
/// reserved u32 + sector u64 = 16B。响应 = 单字节状态（0 OK，其余错）。
pub const BLK_HDR_SZ: usize = 16;
pub const BLK_T_IN: u32 = 0;
pub const BLK_T_OUT: u32 = 1;
pub const BLK_SECTOR_SZ: usize = 512;

/// virtio-net 特性位（规范 §6.5）：页 0 bit5 = VIRTIO_NET_F_MAC（config
/// 区的 MAC 地址有效）——vnet 协商收它 + MRG_RXBUF + VERSION_1（页 1）。
pub const NET_F_MAC: u32 = 1 << 5;
/// VIRTIO_NET_F_MRG_RXBUF（规范 §6.5 页 0 bit15）：协商后 net 头恒为 mrg
/// 变体 12B（num_buffers 字段在场——TX 侧驱动置 0、RX 侧设备写实际合并
/// 缓冲数，小帧恒 1）。**必须协商**：QEMU virtio-net 在 VERSION_1 路径下
/// `vnet_hdr_len` 即按 12 剥头——只按 10B 组 TX 包 = 帧被斩头 2B、SLIRP
/// 静默丢弃、rx 永假超时（A-7 filter-dump 实证：捕获帧恰为发帧 [2..]）。
/// 协商它把 12B 从「QEMU 实现行为」升为规范保证，跨版本稳。
pub const NET_F_MRG_RXBUF: u32 = 1 << 15;
/// virtio-net 请求头（规范 §5.1.6 mrg 变体，协商 MRG_RXBUF 后收发同形）：
/// flags/gso_type/hdr_len/gso_size/csum_start/csum_offset 六 u16 + num_buffers
/// u16 = 12B——非 checksum/gso 驱动（v1 vnet）恒写全零，帧本体紧随其后同
/// 缓冲（rx 同形：设备写 12B 头再写帧，num_buffers = 实际合并缓冲数）。
pub const NET_HDR_SZ: usize = 12;

/// split ring 布局（单页内偏移）：desc @0，avail @256（desc[16] 恰 256B，
/// 天然分界），used @512（对 avail 尾取整到 512——纯为算术显式，规范对
/// modern 环无对齐要求）。全链 = 512 + 6 + 8*16 + 2 = 646B ≤ 4KiB。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RingLayout {
    /// qsize（2 的幂，≤ QueueNumMax——16 为 vblk 档）。
    pub qsize: usize,
    /// desc 表偏移（恒 0，字段化保调用方不硬编）。
    pub desc_off: usize,
    /// avail ring 偏移。
    pub avail_off: usize,
    /// used ring 偏移。
    pub used_off: usize,
}

impl RingLayout {
    /// qsize 建布局。拒绝：0 / 非 2 的幂 / 超单页（页内布局是本 crate 的
    /// 承诺面——超页布局留 v2 连续分配刀）。
    pub fn new(qsize: usize) -> Option<Self> {
        // qsize > 256 先拒：256 起本就装不下一页（下面的 end 门同样会拒），而旧形对 2 的幂
        // 只判到「是 2 的幂」就做乘加——qsize ≥ 2^60 时 `DESC_SZ * qsize` 越过 usize
        // （debug panic）；2^63 时各项回卷成 0，一份 {desc@0, avail@0, used@0} 的假布局
        // 被放行（P0 巡检 URG-20261207-083605-21c1a9）。先拒，后面的乘加不再碰 usize 顶。
        if qsize == 0 || !qsize.is_power_of_two() || qsize > 256 {
            return None;
        }
        let avail_off = DESC_SZ * qsize;
        let used_off = avail_off + AVAIL_HDR + 2 * qsize + 2;
        // used 尾对齐到 256 的倍数（desc/avail 段本就 ≤256 对齐界——单 qsize
        // 档下等价于「used @512」，写通用式防 qsize 变档时漂移）。
        let used_off = (used_off + 0xff) & !0xff;
        let end = used_off + USED_HDR + USED_ENT * qsize + 2;
        if end > 4096 {
            return None; // 单页承诺（见模块头几何前提）
        }
        Some(Self { qsize, desc_off: 0, avail_off, used_off })
    }

    /// 布局总幅（字节，页内）。字段是 pub 的——调用方自己拼的布局可能越出算术域，
    /// 这里饱和不 panic（合法布局下与裸算逐位相同）。
    pub fn span(&self) -> usize {
        self.used_off
            .saturating_add(USED_HDR)
            .saturating_add(USED_ENT.saturating_mul(self.qsize))
            .saturating_add(2)
    }
}

/// LE 定宽读写（virtio 全域 LE，规范 §2.6.1；本 crate 不用 usize 拼字节——
/// 宽度即语义）。越界拒绝 None（「编不出就拒绝」）。`off + n` 走 checked：
/// `off` 贴 usize 顶时旧形裸加在 debug 面 panic（release 面倒序区间碰巧
/// 返 None）；pub 面对任意偏移都得是全函数（P0 巡检 URG-20261207-083605-21c1a9）。
fn put_u16(buf: &mut [u8], off: usize, v: u16) -> Option<()> {
    let b = buf.get_mut(off..off.checked_add(2)?)?;
    b.copy_from_slice(&v.to_le_bytes());
    Some(())
}

fn put_u32(buf: &mut [u8], off: usize, v: u32) -> Option<()> {
    let b = buf.get_mut(off..off.checked_add(4)?)?;
    b.copy_from_slice(&v.to_le_bytes());
    Some(())
}

fn put_u64(buf: &mut [u8], off: usize, v: u64) -> Option<()> {
    let b = buf.get_mut(off..off.checked_add(8)?)?;
    b.copy_from_slice(&v.to_le_bytes());
    Some(())
}

/// avail/used idx 等半字读：`buf[off..off+2]` LE u16。
pub fn get_u16(buf: &[u8], off: usize) -> Option<u16> {
    let b = buf.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

pub fn get_u32(buf: &[u8], off: usize) -> Option<u32> {
    let b = buf.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// 读 LE u64（blk config 的 capacity 字段等）。
pub fn get_u64(buf: &[u8], off: usize) -> Option<u64> {
    let b = buf.get(off..off.checked_add(8)?)?;
    let mut v = [0u8; 8];
    v.copy_from_slice(b);
    Some(u64::from_le_bytes(v))
}

/// 写 split 描述符 `idx`（addr/len/flags/next；next 仅 NEXT 位置时有效——
/// 调用方纪律，此处不解释字段）。
///
/// On failure, the buffer is unchanged. The full 16-byte extent of entry `idx` is checked against
/// `ring.len()` before the first byte is stored. A ring too short for the whole
/// entry yields `None` with `ring` untouched; once the
/// check passes, the four field stores cannot fail.
pub fn put_desc(
    ring: &mut [u8],
    lay: &RingLayout,
    idx: usize,
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
) -> Option<()> {
    if idx >= lay.qsize {
        return None;
    }
    let off = lay.desc_off.checked_add(idx.checked_mul(DESC_SZ)?)?;
    if off.checked_add(DESC_SZ)? > ring.len() {
        return None; // extent check precedes every store: no partial descriptor
    }
    put_u64(ring, off, addr)?;
    put_u32(ring, off + 8, len)?;
    put_u16(ring, off + 12, flags)?;
    put_u16(ring, off + 14, next)
}

/// 发布请求：avail.ring[idx % qsize] = head 描述符号 + avail.idx 前进一
/// （单请求发布面——批量发布留 v2）。**idx 是自由运行 u16**（规范 §2.6.7：
/// 环绕在 65536，不在 qsize——环下标恒 `% qsize`；「单在途同步等」纪律由
/// 调用方保证，本函数不记账在途数）。调用方随后 `dmb ish` 再 QueueNotify。
///
/// `lay` 的字段是 pub 的：qsize = 0（取余的除零）或段偏移贴 usize 顶的自拼布局
/// 拒 None，不 panic（合法布局下逐位同旧形；P0 巡检 URG-20261207-083605-21c1a9）。
pub fn publish(ring: &mut [u8], lay: &RingLayout, head: u16) -> Option<()> {
    if lay.qsize == 0 {
        return None;
    }
    let old = get_u16(ring, lay.avail_off.checked_add(2)?)? as usize;
    let slot = old % lay.qsize;
    put_u16(ring, lay.avail_off.checked_add(4)?.checked_add(2 * slot)?, head)?;
    put_u16(ring, lay.avail_off.checked_add(2)?, (old.wrapping_add(1)) as u16)
}

/// 收割面：used.idx（已完成的环下标——驱动侧与 avail.idx 对齐数比）。
pub fn used_idx(ring: &[u8], lay: &RingLayout) -> Option<u16> {
    get_u16(ring, lay.used_off.checked_add(2)?)
}

/// 把一页新环的序号播到「设备已消费 `published` 条」的续点：`avail.idx` 与
/// `used.idx` 都写成 `published`，其余字节不动（调用方给的是清过零的页）。
/// 之后第一条 [`publish`] 得到 `published + 1`，与设备写回的 `used.idx` 对齐。
/// `published` 为零是空操作的等价形（复位初始化的路也走它，不分叉）。
///
/// On failure, the buffer is unchanged. The extents of both `avail.idx` and `used.idx` are checked
/// against `ring.len()` before the first byte is stored. A ring too short for
/// either field (or an offset that overflows) yields `None` with `ring`
/// untouched; once the checks pass, neither store can fail.
pub fn seed_live(ring: &mut [u8], lay: &RingLayout, published: u16) -> Option<()> {
    let avail_idx = lay.avail_off.checked_add(2)?;
    let used_idx = lay.used_off.checked_add(2)?;
    if avail_idx.checked_add(2)? > ring.len() || used_idx.checked_add(2)? > ring.len() {
        return None; // extent checks precede every store: no partial seed
    }
    put_u16(ring, avail_idx, published)?;
    put_u16(ring, used_idx, published)
}

/// used ring 第 `i` 项（id u32 + len u32）——id = 完成请求的头描述符号。
pub fn used_ent(ring: &[u8], lay: &RingLayout, i: usize) -> Option<(u32, u32)> {
    if i >= lay.qsize {
        return None;
    }
    let off = lay
        .used_off
        .checked_add(USED_HDR)?
        .checked_add(i.checked_mul(USED_ENT)?)?;
    Some((get_u32(ring, off)?, get_u32(ring, off + 4)?))
}

/// 等设备应答的下一步（[`wait_step`] 的结论）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitStep {
    /// 不睡，再读一次。
    Poll,
    /// 睡一步再读（步长由调用方定）。
    Sleep,
    /// 到帽，放弃。
    GiveUp,
}

/// 已经等了 `waited_ns`、帽是 `cap_ns`、自旋窗是 `spin_ns`：到帽放弃；自旋窗内
/// 继续紧凑轮询；其后一步一睡。帽比自旋窗短时帽说了算。
///
/// 发完请求「首查不中就睡」在开机那一会儿最亏：设备几十微秒就答完了，可这一睡把
/// 处理器让了出去，醒来排到同优先级其它任务后面——开机时它们多半正整片占着处理器，
/// 一次让出就是一个时间片。自旋窗取「设备答完的正常时长再加余量」：窗内等到就一刻
/// 没让；设备真慢，窗满之后照旧一步一睡。窗与步长由消费者各定：vblk 的 `blk_op`、
/// guifbd 的 `Vgpu::wait_used`。
pub fn wait_step(waited_ns: u64, cap_ns: u64, spin_ns: u64) -> WaitStep {
    if waited_ns >= cap_ns {
        WaitStep::GiveUp
    } else if waited_ns < spin_ns {
        WaitStep::Poll
    } else {
        WaitStep::Sleep
    }
}

/// virtio-mmio 传输层寄存器偏移（规范 §4.2.2，冻结值；LE 32 位访问，
/// 队列三址各拆 LOW/HIGH 两寄存器——v2 专属，legacy 走 PFN@0x40 不在册）。
/// volatile 读写不在本 crate——在驱动本体，或经 berry-hal 的 `VirtioMmio`
/// （vprobe、vblk 接法）；这里只单源偏移与鉴定值（magic/version/deviceID）。
pub mod mmio {
    pub const MAGIC: usize = 0x00;
    pub const VERSION: usize = 0x04;
    pub const DEVICE_ID: usize = 0x08;
    pub const VENDOR_ID: usize = 0x0c;
    pub const DEV_FEAT: usize = 0x10;
    pub const DEV_FEAT_SEL: usize = 0x14;
    pub const DRV_FEAT: usize = 0x20;
    pub const DRV_FEAT_SEL: usize = 0x24;
    pub const Q_SEL: usize = 0x30;
    pub const Q_NUM_MAX: usize = 0x34;
    pub const Q_NUM: usize = 0x38;
    pub const Q_READY: usize = 0x44;
    pub const Q_NOTIFY: usize = 0x50;
    pub const INT_STATUS: usize = 0x60;
    pub const INT_ACK: usize = 0x64;
    pub const STATUS: usize = 0x70;
    pub const Q_DESC_LOW: usize = 0x80;
    pub const Q_DESC_HIGH: usize = 0x84;
    pub const Q_AVAIL_LOW: usize = 0x90;
    pub const Q_AVAIL_HIGH: usize = 0x94;
    pub const Q_USED_LOW: usize = 0xa0;
    pub const Q_USED_HIGH: usize = 0xa4;
    pub const CONFIG_GEN: usize = 0xfc;
    pub const CONFIG: usize = 0x100;

    /// MAGIC 值 = `"virt"` LE（0x74726976）——探测判据（vprobe 扫描面）。
    pub const MAGIC_VAL: u32 = 0x7472_6976;
    /// 传输层版本：2 = modern（v1 legacy 已弃；0 = 非virtio设备）。
    pub const VERSION_MODERN: u32 = 2;
    /// virtio-blk 设备 ID（规范 §5.2）。
    pub const DEVICE_ID_BLOCK: u32 = 2;
    /// virtio-net 设备 ID（规范 §5.1；A-7 起同窗挂 virtio-net-device——
    /// 占用槽按设备类判读，见 vprobe/vnet/vblk 扫描面）。
    pub const DEVICE_ID_NETWORK: u32 = 1;
    /// virtio-input 设备 ID（规范 §5.8；GUI-4 段①起 gui-inputd 扫窗按
    /// 设备类匹配——同窗多设备类各占一槽，勿假设槽号）。
    pub const DEVICE_ID_INPUT: u32 = 18;
    /// virtio-console 设备 ID（规范 §5.3 Console Device；uapi `virtio_ids.h`
    /// VIRTIO_ID_CONSOLE=3 同值）。消费面：devmgr 驱动匹配表
    /// `DRIVER_TABLE`（先行绑定——console 服务本体未落）。
    pub const DEVICE_ID_CONSOLE: u32 = 3;
    /// virtio-rng 设备 ID（规范 §5.4 Entropy Device；uapi `virtio_ids.h`
    /// VIRTIO_ID_RNG=4 同值）。消费面：devmgr 驱动匹配表 `DRIVER_TABLE`
    /// 先行绑定 berry-rng（服务本体未落）。
    pub const DEVICE_ID_RNG: u32 = 4;
    /// virtio-gpu 设备 ID（uapi `virtio_ids.h` VIRTIO_ID_GPU=16；02 号 §3.1
    /// 指定落点。数值单源 = berry-gpuproto `DEVICE_ID_GPU`（uapi 两源断言
    /// 冻结）——本行跨 crate 引常量不复制，消费面：guifbd vgpu 后端扫窗
    /// （B1-b）/ vprobe 白名单认领。
    pub const DEVICE_ID_GPU: u32 = berry_gpuproto::DEVICE_ID_GPU;
}

/// 编 virtio-blk 请求头（type/reserved/sector → 16B）。
pub fn put_blk_hdr(buf: &mut [u8], off: usize, typ: u32, sector: u64) -> Option<()> {
    let b = buf.get_mut(off..off.checked_add(BLK_HDR_SZ)?)?;
    b.copy_from_slice(&[0u8; BLK_HDR_SZ]); // reserved 恒 0（显式清，不赌调用方）
    let mut o = off;
    put_u32(buf, o, typ)?;
    o += 8;
    put_u64(buf, o, sector)
}
