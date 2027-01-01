//! vnet —— P6 A-7 virtio-net 用户态驱动（ARP/ICMP ping 通）+ P6 A-8b 起
//! **常驻网络服务**（DNS 查询 RPC）+ T-c 起 TCP 自验会话（主动 connect
//! SLIRP 宿主回显服务，握手/双向/挥手全链——[`tcp`]，`TCP ok echo=`）。
//!
//! vprobe/vblk 同链（musl target + berry-libc shim；MMIO 窗口经
//! `SpawnSpec::mmio_vmo` 映到 [`VIRTIO_MMIO_VA`]，berry-exec 单源）。扫 32
//! 槽认领**唯一 net 设备**（did=1 按类计数——block 槽合法同席不扰，vprobe/
//! vblk 对称面）→ modern v2 协商（只收 NET_F_MAC + VERSION_1）→ config 读
//! MAC → 双队列建制（rx q0 + tx q1，qsize=16）→ 挂 16 个 rx 单描述符缓冲 →
//! DRIVER_OK → **ARP 解网关 MAC**（SLIRP user 网的 10.0.2.2 应答 broadcast
//! 请求）→ **ICMP echo 往返对拍**（32B payload 逐字节全等）→ 自打
//! `NET ok ping=32 slot=N`（rootfs 相第 17 标记，单消息原子）后**转常驻**
//! （A-8b，vblk A-4 同款纪律）：serve() 经 berry-netdproto 应答 DNS_QUERY
//! RPC（name → UDP:53 → SLIRP 虚拟 DNS 10.0.2.3 代答 → addr），空队 wait
//! READABLE 10s 帽超时重臂、client 侧一切错误 ST_BAD/ST_TIMEOUT 应答**服务
//! 不死**；无退出路径（A-7 瞬态探针的 STATUS=0 退出复位义务随之消失——
//! 复位只在 negotiate 起点用）。
//!
//! **virtio-net 请求头**（12B mrg 变体，[`vio::NET_HDR_SZ`]——协商
//! MRG_RXBUF 后收发同形，见 negotiate 注）：非 checksum/gso 驱动恒写全零，
//! 帧本体紧随同缓冲——rx 单描述符即整收（设备写 12B 头再写帧进
//! rx 单 desc：12+满 MTU 段 1530 ≤ RX_BUF_SZ=1600（tcp.rs const 钉把守）；拆
//! hdr→frame 链式两 desc 需 32 个 > qsize 16 放不下，
//! 单 desc 是几何结论）。
//!
//! **SLIRP user 网事实**（`-netdev user` + `-device virtio-net-device`）：
//! 网关 10.0.2.2 应答对自身的 ARP、回 ICMP echo（保 id/seq/payload）；
//! guest 规范地址 10.0.2.15；**短帧补零到以太网最小线宽**（42B ARP 应答
//! 实测以 64B 帧/50B eth payload 到达——pcap 实证；解析按报文自身长度
//! 权威、容忍尾随 padding，见 berry-netproto parse_arp/parse_ipv4——**勿
//! 收紧回恰长执法**）。net 也吃 force-legacy=false（ver==2）。
//!
//! **DMA 面**（vblk 同款纯 VMO 机制——4 页从不进任何地址空间）：页 0 rx
//! ring / 页 1 tx ring / 页 2..3 rx 缓冲带 5×1600（F0-4 五页布局）/ 页 3 tx
//! 缓冲。[`TXRING`]
//! 暂存是 tx ring 的驱动侧权威副本（avail.idx 跨帧续用——vblk RING 同款；
//! 整页写在门铃前、上一帧已 poll 完成后——同步单在途纪律下设备对 tx ring
//! 空闲，无并发写面）；rx ring 的 used 环设备拥有，驱动只读（2B 短读 idx +
//! 整页读入 [`RXSTAGE`] 取 used 项）。**rx 缓冲收割即回填**（A-8b——v1
//! 探针不回填、16 缓冲耗尽即假死；常驻面靠 [`refill_rx`] 字节粒度续挂同
//! id 重发布，见 refill 注）。
//!
//! 一致性口径（vblk 同款诚实缺口）：门铃前 `dmb ish`（publish() 调用方
//! 契约）；cache 维护（dc cvac/ivac）留 v2 DMA API；中断面 = poll used
//! ring（10s 帽 + 1ms 睡步进），GIC 不使能 virtio SPI；INT_STATUS 读 +
//! ACK 整洁面。链断 → 诊断行 + trap 只死自己（`NET ok` 缺失 = smoke FAIL
//! 兜底）；认领后任一 trap 先 `STATUS=0` 复位设备、撤 rx 队列断 DMA 面
//! （vblk / gui-inputd 同款整洁面，见 [`trap`]）。

use berry_exec::{VIRTIO_MMIO_SLOTS, VIRTIO_MMIO_STRIDE, VIRTIO_MMIO_VA};
use berry_sys::{
    berry_channel_recv, berry_channel_send, berry_clock_read, berry_handle_close,
    berry_object_wait_many, berry_object_wait_one, berry_process_get_exit_code,
    berry_thread_sleep, berry_vmo_cache_op, berry_vmo_create, berry_vmo_get_phys,
    berry_vmo_read, berry_vmo_write, classify_send, Handle, BERRY_ERR_AGAIN, BERRY_ERR_BUSY,
    BERRY_ERR_TIMEDOUT, CLOCK_MONOTONIC, SIGNAL_READABLE, SIGNAL_TERMINATED, SIGNAL_WRITABLE,
    SendOutcome,
    VMO_CACHE_OP_CLEAN, VMO_CACHE_OP_INVALIDATE, VMO_OPT_CONTIGUOUS, VMO_OPT_PINNED,
};
use berry_virtio as vio;
// A-7：最小以太网/ARP/IPv4/ICMP-echo 编解码（「解析器即产品」第 5 例）。
use berry_netproto as np;
// A-8：网络服务 RPC 协议（DNS_QUERY 单 op 严格串行——服务端侧）。
use berry_netdproto as ndp;
use berry_libc::io::gift2_h;
use core::sync::atomic::{AtomicU16, AtomicU64, AtomicUsize, Ordering};
// netd 私有应答通道 1a：收循环核、端点表、等待集与属主判定在 lib 面
// （同包 lib，bin 自动可 `use vnet::`）；本文件只做 guest 面集成——
// `VnetPort` 实现 `vnet::Port`，分派逐臂保留原逻辑。
use vnet::{
    owner_allows, EpId, EpTable, Port, RecvErr, WaitErr, WaitSet, CHAN_HND_MAX, CHAN_MSG_MAX,
    EP_MAX, EP_NONE, EP_SHARED, EP_SLOTS,
};

// T-c：TCP 自验会话模块（berry-tcp 状态机 × 本 crate IO 驱动——插入点在
// main 的 `NET ok` 之后、serve 之前）。
mod tcp;

// 链接种子（vprobe/vblk 同款）：无引用则 berry-libc 的 crt0 不进链接。
#[used]
static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

/// 队列深（vblk 同档：2 的幂、整环落一页；QEMU virtio-net QueueNumMax
/// 远大于此）。
const QSIZE: u16 = 16;
/// rx 缓冲数（= 每趟可挂收帧数；1ms 轮询泵每趟清空 used + 发送面单在途
/// 批 ≤3×1070B（P4），5×1600B/泵并发收帧容量非瓶颈）。
const RX_BUFS: usize = 5;
/// rx 缓冲幅：12B net 头 + ≤1514B 满以太帧（首刀入站大段容忍抬升
/// 256→1600：SLIRP 不读我方 MSS/WINDOW 通告、按 MTU 拼段，对端单写
/// >128B 即拼出 ~1500B 帧——旧 256B 在 DMA 收帧 len 检查即丢 = 入站
/// 黑洞第一道闸，NET-01 §3.3 三例实证）。5×1600=8000 ≤ RX_BUF_PAGE
/// 8192——「rx 缓冲带单页内、单描述符整收一帧」几何结论保持（旧
/// 16×256=4096 排布退役）。消费侧 tcp.rs const assert 机器钉住。
pub(crate) const RX_BUF_SZ: usize = 1600;
/// F0-4 安全物理连续 DMA VMO 几何（5 页 = 20KiB，`VMO_OPT_CONTIGUOUS | VMO_OPT_PINNED`）：
/// - 页 0 `[0, 4096)`：rx ring；
/// - 页 1 `[4096, 8192)`：tx ring；
/// - 页 2..3 `[8192, 16384)`：rx 缓冲带（两整页连续物理帧 = 8192B ≥ `5 × 1600B = 8000B`，彻底根除
///   旧 16KiB 布局把偏移 8192 误当容量导致缓冲 2..4 越界写穿相邻物理页并踩踏 `TX_BUF_PAGE` 的致命破坏）；
/// - 页 4 `[16384, 20480)`：tx 缓冲页（4096B ≥ P4 批几何 3×1070=3210B
///   ——tcp.rs「批 ≤ TX 页区」const assert 机器钉，DMA_LEN/TX_BUF_PAGE
///   标 pub(crate) 即该钉消费面）。
pub(crate) const DMA_LEN: u64 = 20480;
const RX_RING_PAGE: u64 = 0;
const TX_RING_PAGE: u64 = 4096;
const RX_BUF_PAGE: u64 = 8192;
pub(crate) const TX_BUF_PAGE: u64 = 16384;
const _: () = assert!(RX_BUF_PAGE as usize + RX_BUFS * RX_BUF_SZ <= TX_BUF_PAGE as usize);
const _: () = assert!(TX_BUF_PAGE + 4096 <= DMA_LEN);
/// poll 帽：10s（SLIRP 应答在 ms 级——超帽 = 传输层/几何断了，loud）。
const POLL_CAP_NS: u64 = 10_000_000_000;
/// poll 步进：1ms 绝对 deadline 睡（让出 CPU，不空转烧 slice）。tcp.rs 段③
/// 泵（drive_until 步进 / serve EAGAIN 空闲窗）共用——pub(crate)。
pub(crate) const POLL_STEP_NS: u64 = 1_000_000;
/// STATUS 复位回读帽：1s（真机复位 ms 级；QEMU 同步即 0）。
const RESET_CAP_NS: u64 = 1_000_000_000;
/// SLIRP user 网：guest 规范地址 / 网关。
const OUR_IP: [u8; 4] = [10, 0, 2, 15];
const GW_IP: [u8; 4] = [10, 0, 2, 2];
const BROADCAST_MAC: [u8; 6] = [0xff; 6];
/// echo 载荷（32B——标记 ping 计数与往返对拍基准；id 0x6265 = "be"）。
const ICMP_PAYLOAD: &[u8; 32] = b"berryos-vnet-ping-0123456789abcd";
const ICMP_ID: u16 = 0x6265;
const _: () = assert!(ICMP_PAYLOAD.len() == 32);
/// SLIRP user 网：虚拟 DNS = **10.0.2.3**（非网关——guest 发往它的 UDP:53
/// 由宿主网栈代答；A-8 标记的地基："localhost" → 宿主 /etc/hosts →
/// 127.0.0.1 离线确定，无外部网络依赖）。
const DNS_IP: [u8; 4] = [10, 0, 2, 3];
const DNS_PORT: u16 = 53;
/// DNS 查询源端口（固定——过滤链按四元组 + sport/dport 精确匹配，SLIRP
/// 原路回发）。
const DNS_SPORT: u16 = 5353;
/// DNS 查询整体帽（服务侧 20s < client 侧 60s 应答帽（A-8c svcmgr
/// `DNS_REPLY_CAP` 实定——worst 路径含本服务自验尾巴 + 本帽 + 余量）——
/// ST_TIMEOUT 应答先于 client 超时到达，vblk BLKD「服务帽 < client 帽」
/// 同款纪律）。
const DNS_CAP_NS: u64 = 20_000_000_000;
/// serve() 空闲/wait 重臂帽：10s（常驻服务空闲合法面——vblk SVC_IDLE
/// 同款，超时重臂非链断）。
const SVC_IDLE_NS: u64 = 10_000_000_000;
/// serve() 挂起 op 在席的短等待节拍（四刀 P9，量级 10ms ≤ 唤醒量子）：
/// session-0 挂起 op / RTO-TW 臂在席时替换 SVC_IDLE——完成延迟从秒级
/// 塌到节拍级（K 窗重叠的泵活性面）；全闲保持 10s 心跳零漂移。
const SVC_TICK_NS: u64 = 10_000_000;
/// 应答发送满队等待总帽：共享应答队列深 8，读者留 8 条不取即满；满队
/// （-EBUSY）时等 WRITABLE 并重试至多这么久，到帽仍满则弃置该条应答。
/// 取 250ms——活着的读者一取走一条队列就不再满，先等再弃使「合法应答
/// 不丢」对活读者成立；又远小于任何 client 收侧帽（快 op 10s），被弃
/// 应答的发起方照常按自己的帽超时。原形每轮等 10s 无界重试，读者长期
/// 不在席时把 vnet 永久钉死在发送上（此后一切 netd RPC 超时）。
const REPLY_WAIT_NS: u64 = 250_000_000;
/// 应答弃置诊断节流间隔：至多每 5 秒一行（读者不在席时每条应答各等满
/// 一个 [`REPLY_WAIT_NS`] 才弃，不节流会刷屏）。
const REPLY_DROP_LOG_NS: u64 = 5_000_000_000;
/// CLOSE 收口环睡步上限：无帧步长自 [`POLL_STEP_NS`] 起每步翻倍，到此
/// 值为帽（10ms 量级与泵节拍 [`SVC_TICK_NS`] 同档——收口发现延迟上界）。
const COLLECT_NAP_CAP_NS: u64 = 10_000_000;
/// 登记端点应答发送满队等待总帽（裁决单 1a-10）：1 秒。比共享端的 250
/// 毫秒宽——私有队列里只有本端点自己的应答，活着的读者一取就走；又远
/// 小于任何 client 收侧帽。满队时先探属主：已死即弃，不空等（否则死属
/// 主残留的每条请求各让 vnet 等满一帽，审稿 Q9）。
const EP_REPLY_WAIT_NS: u64 = 1_000_000_000;
/// 回收一个端点时非阻塞排干其来料队列的上限（队列深 8；翻倍余量防对端
/// 并发续填——排干只为弃置滞留请求，不是排空保证）。排干是回收的必经
/// 步：关端不释放队列内消息携带的句柄令牌，不排干即泄漏。
const EP_DRAIN_MAX: usize = 16;
/// 到点巡检的最小间隔：[`Port::reap_dead`] 的到点形（[`vnet::run`] 只在
/// `wait_many` 到点时调它）距上次巡检不足这么久即直接返回、不探。忙拍
/// （[`SVC_TICK_NS`] 10 毫秒）下每个节拍都到点：挂起 op 在席而迟迟没有
/// 新完成时（对端不回显），每个节拍都对全部在册端点各做一次
/// `berry_process_get_exit_code`，一轮多出与登记端点数相同的 syscall；
/// 限速后至多每 2 秒探一轮。空闲拍（[`SVC_IDLE_NS`] 10 秒）长于间隔，
/// 每次到点照探，上界仍是节拍。分派里答 `ST_BUSY`、`ST_FULL` 之前与
/// ATTACH 表满时的巡检走强制形 [`VnetPort::reap_dead_forced`]，不受限。
const REAP_MIN_INTERVAL_NS: u64 = 2_000_000_000;
/// 离场收口帽（属主不在了或不要了的会话收口——RELEASE 臂、属主回收、死
/// 会话接管三条路径共用；vnet 自验 roundtrip 超时后的重试之前也拿它做
/// `shutdown_tw` 的帽，那里自起截止、不走 [`VnetPort::release_deadline`]——
/// 自验期在服务循环之前，没有旁站者）：FIN 握手推进到本端 FIN 被对端确认（FinWait2 或
/// TimeWait）或 Closed 即返，帽到即内存态弃置。它是全系统的停摆预算——一个帽窗之内的一切离场收口
/// （一次回收的 session-0 与表槽、一轮巡检里的多个死属主、等待集里相继命
/// 中的属主项）共用一个截止，见 [`VnetPort::release_deadline`]。取 5 秒：
/// 正常握手是一个往返（TCG 客机实测 60 到 180 毫秒，不含 TIME_WAIT）；对
/// 端不应答时 FIN 已在线上（RTO 3 秒在帽内再发一次），此后每多等一秒都是
/// 全系统网络面的停摆——离场的属主没人等这条收口，帽只管旁站者的停摆上
/// 界。快 op 的收侧帽是 10 秒，留一倍余量。legacy CLOSE 不用它：那是属主
/// 自己发的 CLOSE，帽归 [`TCPS_CLOSE_CAP_NS`]。
const RELEASE_CLOSE_CAP_NS: u64 = 5_000_000_000;

// lib 面镜像常量对拍（约定：lib 只放手抄镜像，bin 侧以
// const 断言对拍自己用的那一份）。任一侧改值而另一侧漏改即编译期炸响。
const _: () = assert!(vnet::SIGNAL_READABLE == SIGNAL_READABLE);
const _: () = assert!(vnet::SIGNAL_TERMINATED == SIGNAL_TERMINATED);
const _: () = assert!(CHAN_MSG_MAX == ndp::CHAN_MSG_MAX);
// WAIT_MANY_MAX：berry-sys 没有同名常量可对拍——内核 `kernel/src/
// syscall.rs` 的 `WAIT_MANY_MAX` 是私有 const（`sys_object_wait_many` 的 n
// 上限，越界 -EINVAL），不经 ABI 导出；lib 的值是它的手抄镜像，这里只钉
// 字面量。CHAN_HND_MAX 同理（chanface 的随行句柄帽）。
const _: () = assert!(vnet::WAIT_MANY_MAX == 16);
const _: () = assert!(CHAN_HND_MAX == 8);

/// 端点登记与回收的诊断行（裁决单 1a-11）：cargo 特性 `ep-trace` 开时才
/// 打，默认关（`cfg!` 编译期常量——关时分支被优化掉，行文不进镜像）。
/// 行文与 `tools/markers.sh` 的全部正牌标记串互不为子串：不含任何
/// 「XX ok」形，也没有标记串是它的子串。
macro_rules! ep_trace {
    ($($arg:tt)*) => {
        if cfg!(feature = "ep-trace") {
            println!($($arg)*);
        }
    };
}
/// DNS 查询 id 计数器（每查询 fetch_add——应答按 id 精确匹配，杂散/迟到
/// 应答天然滤除；u16 回卷 = id 空间复用，与「id 匹配」过滤共存）。Relaxed
/// 单消费者足够。
static DNS_ID: AtomicU16 = AtomicU16::new(0);
/// TCP 服务三 op 相位帽（T-d，均 < client 侧 svcmgr 三档帽 TCPS_OPEN_CAP、
/// TCPS_RT_CAP、TCPS_CLOSE_CAP 各 150s——vblk BLKD「服务帽 < client 帽」
/// 同款纪律；svcmgr 的 const 是二进制 crate 私有项，只能散文点名、不能
/// 链接；CLOSE 档 client 帽按收口 60s 加 shutdown 60s 共 120s 定，再留
/// 余量）。OPEN 20s（握手 ~3 帧往返）/ ROUNDTRIP 60s（数据+回显+ACK ~3 帧）/
/// CLOSE 60s（挥手四帧 + TIME_WAIT 2s——TCG 单帧 poll ~1s 级，§6 RPC 成本
/// 模型；RT/CLOSE ×2 = S-2b §5.4 MTTCG 双核 0.61x 一切帽 ×2 铁律，OPEN
/// 余量足不随族）。
const TCPS_OPEN_CAP_NS: u64 = 20_000_000_000;
const TCPS_RT_CAP_NS: u64 = 60_000_000_000;
const TCPS_CLOSE_CAP_NS: u64 = 60_000_000_000;
/// TCP 服务会话源端口发号器（自验固定 48080 之外从 48081 起——两会话源口
/// 错开；u16 回卷 = 端口空间复用，会话内四元组按现值匹配）。Relaxed 单
/// 消费者（serve 串行）足够。
static TCP_SPORT_NEXT: AtomicU16 = AtomicU16::new(48081);
/// 弃置应答累计数（诊断面：单调递增不清零，`vnet: reply dropped total=`
/// 行的取值源）。单写者（serve 串行），Relaxed 足够。
static REPLY_DROPPED: AtomicUsize = AtomicUsize::new(0);
/// 上次打弃置诊断行的单调时刻（0 = 尚未打过——单调钟启动后恒非 0；
/// 节流判据见 [`note_reply_dropped`]）。
static REPLY_DROP_LOG_AT: AtomicU64 = AtomicU64::new(0);

/// trap 前复位回读的自旋上限（vblk / gui-inputd 同款值）。
const TRAP_RESET_SPINS: u32 = 1_000_000;

/// 已认领槽号（trap 整洁面用——vblk `CLAIMED_SLOT` 同款）：None = 尚未认领
/// （find_device 面自陷时设备尚未到手，无队列可撤，trap 行为与认领前逐字
/// 相同）；Some = main 在 find_device 返回后、negotiate 前落值，此后任一
/// trap 点先复位设备再自陷（见 [`trap`] 文档）。
///
/// SAFETY: vnet 单线程（main 顺序流 + serve 循环，无第二线程、无信号/中断
/// 上下文）；落值只在 main 发生一次，trap 只经 `ptr::read` 取值
/// （Option<usize> 是 Copy，不取引用）。
static mut CLAIMED_SLOT: Option<usize> = None;

// SAFETY: 调用方单线程（main 顺序流），三窗各自独占；static 免大栈帧。
/// tx ring 驱动侧权威暂存（desc 0 + avail 跨帧续用——vblk RING 同款）。
static mut TXRING: [u8; 4096] = [0; 4096];
/// rx ring 暂存（初始挂缓冲时组页；收割时整页读入取 used 项——只读面，
/// used 环设备拥有）。
static mut RXSTAGE: [u8; 4096] = [0; 4096];
/// 帧暂存尺寸常量（静态数组与 tcp.rs 消费侧 const assert 同源——T-c ③）。
/// 首刀 512→1600（rx 收帧整帧读入：recv_frame 的 vmo_read len ≤ RX_BUF_SZ
/// 必须装下，tcp.rs const assert 钉住）；P4 1600→3210：tx 批几何
/// 3×1070B 恰满（与 RX_BUF_SZ=1600 不再同值——双面各自钉，tcp.rs const
/// assert）。收发共用一张 IOB（单线程独占窗纪律）。
pub(crate) const IOB_SZ: usize = 3210;
/// 帧暂存（tx 组 12B 头 + 帧 / rx 收帧——rx 整帧读入须 ≥ RX_BUF_SZ）。
static mut IOB: [u8; IOB_SZ] = [0; IOB_SZ];

/// DMA VMO + 双环几何（vblk Dma 同形扩双队列）。
struct Dma {
    vmo: Handle,
    lay: vio::RingLayout,
    rx_ring_pa: u64,
    tx_ring_pa: u64,
    rx_buf_pa: u64,
    tx_buf_pa: u64,
    /// rx 已收割数（与设备 used.idx 对账的自由运行 u16）。
    rx_harvested: u16,
    /// rx 已发布数（avail.idx 的驱动侧权威——refill 续挂对账用）。
    rx_posted: u16,
}

fn main() {
    let slot = match find_device() {
        Some(s) => s,
        None => {
            // A2-3：无 NIC 拓扑（MMIO 窗在、netdev 缺席——B4 掉电相）不再
            // trap 死：netd 端已随 gift 迁入本表、svcmgr 侧 NET_A 已 store，
            // trap = 消费者空等帽（bsh EVS LISTEN 10s 超时 bail 断 fat 链
            // → `FAT ok n=5000` 240s 门 FAIL——首跑实踩）。转 deviceless
            // serve：一切 op 快答、NET 族标记结构性缺席（拓扑真值）。
            println!("vnet: net absent — deviceless serve (ST_NODEV)");
            serve_nodev();
        }
    };
    // SAFETY: 单线程独写（CLAIMED_SLOT 的 SAFETY 注释）。
    unsafe { core::ptr::addr_of_mut!(CLAIMED_SLOT).write(Some(slot)) };
    let regs = mmio(slot);
    negotiate(regs);
    let mac = read_mac(regs);
    if mac == [0u8; 6] || mac[0] & 1 != 0 {
        // 全零 = config 未生效（F_MAC 未收成？）；组播位 = 非单播地址——
        // QEMU 默认 52:54:00:12:34:56 确定性单播，两异象都 loud。
        println!("vnet: bad mac {:?}", mac);
        trap();
    }
    let mut d = setup_dma();
    // 队列 0 = rx（DRIVER_OK 前先挂缓冲——设备从此有缓冲可写）；1 = tx。
    setup_queue(regs, 0, d.rx_ring_pa, &d.lay);
    setup_queue(regs, 1, d.tx_ring_pa, &d.lay);
    post_rx(&mut d);
    wr(
        regs,
        vio::mmio::STATUS,
        vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK | vio::ST_DRIVER_OK,
    );
    // rx 初始填充后的 kick（规范整洁面——QEMU 在 DRIVER_OK 后自会消费
    // avail，门铃对 rx 非必需）；dmb 先行：post_rx 的整页写在门铃前排序。
    // SAFETY: 纯屏障指令，无内存操作数。
    unsafe { core::arch::asm!("dmb ish") };
    wr(regs, vio::mmio::Q_NOTIFY, 0);
    let gw_mac = arp_roundtrip(&mut d, regs, &mac);
    // 生产态（`BERRY_PROD_FORM=1`，由 svcmgr 随 `noktest` 注入）不跑写死宿主端口
    // 18080（echod.py）/ 18081（evsclient.py）或强依赖网关回应 ICMP 的开发冒烟自验，
    // 避免无对端开发脚本或网关禁 ping 时 self-trap 把整个网络驱动打死；ktest 冒烟态照旧逐项自验。
    let prod_form = std::env::var_os("BERRY_PROD_FORM").is_some();
    if !prod_form {
        icmp_roundtrip(&mut d, regs, &mac, &gw_mac);
        println!("NET ok ping={} slot={}", ICMP_PAYLOAD.len(), slot);
        // T-c：TCP 自验会话（主动 connect 10.0.2.2:18080——QEMU user 网 10.0.2.2
        // = host 本机，SLIRP 转发宿主 127.0.0.1 同端口，`tools/echod.py` 回显；
        // 打 `TCP ok echo=64` = rootfs 相第 19 标记；失败 println 诊断 + trap
        // loud）。
        tcp::selftest(&mut d, regs, &mac, &gw_mac);
        // A2-2 段③：入站自验（hostfwd 环回自连——LISTEN/ACCEPT/POLL 服务面 +
        // 会话表全链，打 `LSN ok n=7`；失败 println 诊断 + trap loud）。
        tcp::listen_selftest(&mut d, regs, &mac, &gw_mac);
    }
    // A-8b：自验毕**转常驻**（不再退出——A-7 瞬态探针的 STATUS=0 退出复位
    // 随退出路径消失，复位只在 negotiate 起点用；DMA VMO 服务存续恒用不
    // 回收）。svcmgr 预拉后不 reap（vblk A-4 同款取舍：wait TERMINATED 30s
    // 帽对不退出的服务必超时空烧，表槽有界 = 服务生命周期）。
    serve(&mut d, regs, &mac, &gw_mac);
}

/// 扫 32 槽认领唯一 net 设备（vblk find_device 对称面——**按设备类计数**：
/// 只认 did==net 恰一，block 槽合法同席不算；未知 did 的 loud 面由 vprobe
/// 全窗扫描兜）。细节见 vprobe 头注。A2-3 起返回 Option：`None` = 无 net
/// 槽（合法拓扑形态非错误——B4 掉电相：仅 vblk 无 netdev），main 转
/// [`serve_nodev`]；恰一 = `Some(slot)`；≥2 仍 trap loud（真配置错）。
fn find_device() -> Option<usize> {
    // SAFETY: 窗口经 spawn 映射（Device-nGnRnE）；逐字 volatile；只读
    // ID 头四字 + 特性/队列寄存器（写面在协商序内，见 main）。
    let base = VIRTIO_MMIO_VA as *const u32;
    let mut occupied: Option<usize> = None;
    let mut n = 0usize;
    let mut n_occupied = 0usize;
    for slot in 0..VIRTIO_MMIO_SLOTS {
        let regs = unsafe { base.add(slot * (VIRTIO_MMIO_STRIDE / 4)) };
        if unsafe { core::ptr::read_volatile(regs) } != vio::mmio::MAGIC_VAL {
            println!("vnet: slot {} bad magic", slot);
            trap();
        }
        let did = unsafe { core::ptr::read_volatile(regs.add(vio::mmio::DEVICE_ID / 4)) };
        if did != 0 {
            n_occupied += 1;
            if did == vio::mmio::DEVICE_ID_NETWORK {
                n += 1;
                occupied = Some(slot);
            }
        }
    }
    let slot = match (n, occupied) {
        // 0 = 无 NIC 拓扑（MMIO 窗在、netdev 缺席）——合法形态非错误。
        (0, _) => return None,
        (1, Some(s)) => s,
        _ => {
            println!(
                "vnet: net slots = {}（占用共 {}，net 须恰 1）",
                n, n_occupied
            );
            trap();
        }
    };
    let regs = mmio(slot);
    let (ver, did) = (
        unsafe { core::ptr::read_volatile(regs.add(vio::mmio::VERSION / 4)) },
        unsafe { core::ptr::read_volatile(regs.add(vio::mmio::DEVICE_ID / 4)) },
    );
    if ver != vio::mmio::VERSION_MODERN || did != vio::mmio::DEVICE_ID_NETWORK {
        println!("vnet: slot {} ver={} did={}", slot, ver, did);
        trap(); // legacy 模式（缺 force-legacy=false）或非 net
    }
    Some(slot)
}

/// 占用槽的寄存器基（u32 字指针——偏移一律 `/4` 进字单位）。
fn mmio(slot: usize) -> *mut u32 {
    (VIRTIO_MMIO_VA + (slot * VIRTIO_MMIO_STRIDE) as u64) as *mut u32
}

fn rd(regs: *mut u32, off: usize) -> u32 {
    // SAFETY: 窗口已映射；对齐 u32 volatile 读。
    unsafe { core::ptr::read_volatile((regs as *const u32).add(off / 4)) }
}

fn wr(regs: *mut u32, off: usize, v: u32) {
    // SAFETY: 同上；volatile 写（Device-nGnRnE，写不合并）。
    unsafe { core::ptr::write_volatile(regs.add(off / 4), v) }
}

/// 单调钟现值（失败 = clock 面断链，loud）。
fn now() -> u64 {
    let mut t = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
        trap();
    }
    t
}

/// STATUS=0 复位 + 回读确认（1s 帽）。A-8b 起**唯一调用点 = negotiate()
/// 协商序起点**（真机复位异步、未完成即置位可致状态机错乱——Linux
/// virtio_mmio 同款回读等）；A-7 的「退出序终点复位」已随退出路径删除
/// （serve() 常驻 `-> !` 不退出，见模块头注）。**未来若加退出/重启路径
/// （v2 服务监督方向），退出前必须复用本函数撤队列断 DMA 面**——rx
/// avail 挂着指向 DMA VMO 页的缓冲，SLIRP 周期性 IPv6 RA 会不请自来，
/// 不复位 = 设备 DMA 写已还帧（A-7 对抗审查 medium 实抓形态）。trap 路径
/// 自 2026-12-08 起在 [`trap`] 里做同款复位——那里用定次自旋回读、不走本
/// 函数（本函数依赖 clock/sleep，两者可能正是 trap 成因）。
fn reset_device(regs: *mut u32) {
    wr(regs, vio::mmio::STATUS, 0);
    let mut t = now();
    let reset_deadline = t + RESET_CAP_NS;
    while rd(regs, vio::mmio::STATUS) != 0 {
        t = now();
        if t >= reset_deadline {
            println!("vnet: STATUS 复位回读超时");
            trap();
        }
        if berry_thread_sleep(t + POLL_STEP_NS) != 0 {
            trap();
        }
    }
}

/// modern 协商（vblk 同形）：复位 → ACK|DRIVER → 特性页读 → 收
/// NET_F_MAC + NET_F_MRG_RXBUF（页 0）+ VERSION_1（页 1）→ FEATURES_OK
/// 回读验。MAC 是 config 读取前提——不收 F_MAC 则 config.mac 无承诺
/// （规范 §6.5）；MRG_RXBUF 把 net 头钉成 12B 规范值（见 berry-virtio
/// NET_F_MRG_RXBUF 注——QEMU VERSION_1 路径本就按 12 剥头，不协商 =
/// 10B 排包被斩头、SLIRP 静默丢包 rx 假超时）。
fn negotiate(regs: *mut u32) {
    // 规范复位序起点（真机复位异步、未完成即置位可致状态机错乱——
    // Linux virtio_mmio 同款回读等）。
    reset_device(regs);
    wr(regs, vio::mmio::STATUS, vio::ST_ACKNOWLEDGE | vio::ST_DRIVER);
    wr(regs, vio::mmio::DEV_FEAT_SEL, 0);
    let f0 = rd(regs, vio::mmio::DEV_FEAT);
    if f0 & vio::NET_F_MAC == 0 {
        println!("vnet: 无 NET_F_MAC（f0={:#x}）", f0);
        trap(); // QEMU virtio-net 恒供；缺席 = 传输层异常
    }
    if f0 & vio::NET_F_MRG_RXBUF == 0 {
        println!("vnet: 无 NET_F_MRG_RXBUF（f0={:#x}）", f0);
        trap(); // QEMU virtio-net 恒供；缺席 = 传输层异常
    }
    wr(regs, vio::mmio::DEV_FEAT_SEL, 1);
    let f1 = rd(regs, vio::mmio::DEV_FEAT);
    if f1 & vio::FEAT_VERSION_1 == 0 {
        println!("vnet: 无 VERSION_1（f1={:#x}）", f1);
        trap(); // modern 传输层必供（规范 MUST）
    }
    wr(regs, vio::mmio::DRV_FEAT_SEL, 0);
    wr(regs, vio::mmio::DRV_FEAT, vio::NET_F_MAC | vio::NET_F_MRG_RXBUF);
    wr(regs, vio::mmio::DRV_FEAT_SEL, 1);
    wr(regs, vio::mmio::DRV_FEAT, vio::FEAT_VERSION_1);
    wr(
        regs,
        vio::mmio::STATUS,
        vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK,
    );
    let st = rd(regs, vio::mmio::STATUS);
    if st != vio::ST_ACKNOWLEDGE | vio::ST_DRIVER | vio::ST_FEATURES_OK {
        println!("vnet: FEATURES_OK 回读 {:#x}", st);
        trap(); // 设备撤 FEATURES_OK/置 FAILED = 协商拒绝
    }
}

/// 读 MAC（设备类 config 区 @0x100 起前 6 字，规范 §5.1.4）：两次 u32
/// volatile 读拼低 6 字节。收了 NET_F_MAC 后 config.mac 有效。
fn read_mac(regs: *mut u32) -> [u8; 6] {
    let lo = rd(regs, vio::mmio::CONFIG);
    let hi = rd(regs, vio::mmio::CONFIG + 4);
    [
        lo as u8,
        (lo >> 8) as u8,
        (lo >> 16) as u8,
        (lo >> 24) as u8,
        hi as u8,
        (hi >> 8) as u8,
    ]
}

/// DMA VMO + 几何（vblk 同款纯 VMO 机制——从不进任何地址空间）：环构造
/// 与收割全走 vmo_write/vmo_read 暂存，描述符地址 0x1B get_phys 查后备。
fn setup_dma() -> Dma {
    let lay = match vio::RingLayout::new(QSIZE as usize) {
        Some(l) => l,
        None => trap(), // qsize=16 恒成立；防御面（布局几何是编译期已知）
    };
    let mut vmo = 0 as Handle;
    if berry_vmo_create(
        DMA_LEN,
        (VMO_OPT_CONTIGUOUS | VMO_OPT_PINNED) as u32,
        &mut vmo,
    ) != 0
        || vmo == 0
    {
        println!("vnet: vmo_create(CONTIGUOUS|PINNED) 失败");
        trap();
    }
    // 校验 5 页物理连续后备 PA（跨页描述符缓冲 `rx_buf_pa + i * 1600` 的硬件前提）。
    let mut rx_ring_pa = 0u64;
    let mut tx_ring_pa = 0u64;
    let mut rx_buf_pa = 0u64;
    let mut rx_buf_p2_pa = 0u64;
    let mut tx_buf_pa = 0u64;
    if berry_vmo_get_phys(vmo, RX_RING_PAGE, &mut rx_ring_pa) != 0
        || berry_vmo_get_phys(vmo, TX_RING_PAGE, &mut tx_ring_pa) != 0
        || berry_vmo_get_phys(vmo, RX_BUF_PAGE, &mut rx_buf_pa) != 0
        || berry_vmo_get_phys(vmo, RX_BUF_PAGE + 4096, &mut rx_buf_p2_pa) != 0
        || berry_vmo_get_phys(vmo, TX_BUF_PAGE, &mut tx_buf_pa) != 0
        || rx_buf_p2_pa != rx_buf_pa + 4096
    {
        println!("vnet: get_phys / 连续性校验失败");
        trap();
    }
    // 刷净双环整页（含 `used` 环）至 PoC，避免 `dc zva` 脏零缓存行在非一致性真机
    // `dc civac` 时冲掉设备 DMA 写回的 `used.idx`。
    if berry_vmo_cache_op(vmo, VMO_CACHE_OP_CLEAN, RX_RING_PAGE, 4096) != 0
        || berry_vmo_cache_op(vmo, VMO_CACHE_OP_CLEAN, TX_RING_PAGE, 4096) != 0
    {
        println!("vnet: ring cache_op clean 失败");
        trap();
    }
    Dma {
        vmo,
        lay,
        rx_ring_pa,
        tx_ring_pa,
        rx_buf_pa,
        tx_buf_pa,
        rx_harvested: 0,
        rx_posted: 0,
    }
}

/// 建队列 qsel（vblk setup_queue 同形，队列号参数化——net 双队列 rx=0/
/// tx=1）：Q_SEL → QueueNumMax 检 → Q_NUM → Q_READY=0 → 三址 LOW+HIGH →
/// Q_READY=1 回读（modern 序）。
fn setup_queue(regs: *mut u32, qsel: u32, ring_pa: u64, lay: &vio::RingLayout) {
    wr(regs, vio::mmio::Q_SEL, qsel);
    let qmax = rd(regs, vio::mmio::Q_NUM_MAX);
    if qmax < QSIZE as u32 {
        println!("vnet: q{} QueueNumMax={} < {}", qsel, qmax, QSIZE);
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
        println!("vnet: q{} Q_READY 回读 != 1", qsel);
        trap();
    }
}

/// 挂 16 个 rx 单描述符缓冲（页 2 逐 256B 一格，DESC_F_WRITE——设备写）：
/// RXSTAGE 零基（fresh commit 页内核保证清零——.bss 同款依赖；整页写与
/// 设备侧零页一致）组 desc 表 + avail 环（avail.ring[i] = i——第 i 次
/// publish 落 head=i）→ 整页落盘。
fn post_rx(d: &mut Dma) {
    // SAFETY: 单线程独占窗；RXSTAGE 首次使用即零基。
    let ring: &mut [u8; 4096] = unsafe { &mut *core::ptr::addr_of_mut!(RXSTAGE) };
    for i in 0..RX_BUFS {
        let addr = d.rx_buf_pa + (i * RX_BUF_SZ) as u64;
        // 拒绝 loud（vblk / gui-inputd 同款执法）：`let _` 吞掉 None 时描述符
        // 未落环仍 publish，设备读到陈旧 desc 行。
        if vio::put_desc(
            ring,
            &d.lay,
            i,
            addr,
            RX_BUF_SZ as u32,
            vio::DESC_F_WRITE,
            0,
        )
        .is_none()
        {
            println!("vnet: put_desc 拒 desc {}（rx 缓冲）", i);
            trap(); // i < RX_BUFS ≤ qsize，环页恒在页内；防御面
        }
    }
    for i in 0..RX_BUFS {
        if vio::publish(ring, &d.lay, i as u16).is_none() {
            println!("vnet: publish 拒 head {}（rx 缓冲；qsize=0 或环页越界）", i);
            trap(); // 布局几何恒在页内；防御面
        }
    }
    if berry_vmo_write(d.vmo, ring.as_ptr(), RX_RING_PAGE, d.lay.used_off) != 0
        || berry_vmo_cache_op(d.vmo, VMO_CACHE_OP_CLEAN, RX_RING_PAGE, d.lay.used_off as u64) != 0
        || berry_vmo_cache_op(
            d.vmo,
            VMO_CACHE_OP_INVALIDATE,
            RX_BUF_PAGE,
            (RX_BUFS * RX_BUF_SZ) as u64,
        ) != 0
    {
        trap();
    }
    d.rx_posted = RX_BUFS as u16;
}

/// 收割后回填 rx 缓冲（A-8b 常驻面的关键——v1 探针不回填、16 缓冲耗尽
/// 即 rx 永久假死）：**同 id 重发布**（desc 表 addr/len/WRITE 恒有效不重
/// 写），只动 avail 区两处 2B——`avail.ring[posted % qsize] = id` 槽 +
/// `avail.idx = posted+1`（**次序 = 正确性**：槽先落、idx 后进——设备按
/// idx 变化消费新项）→ `dmb ish` → 门铃 q0。**不可整页写回**：RXSTAGE
/// 快照含设备拥有的 used 环，读写窗之间设备新写的完成项会被陈旧快照砸掉
/// （丢完成 → 假死）——字节粒度 vmo_write 只碰 avail 区是唯一安全窗
/// （avail 环驱动拥有，desc/used 各归其主，virtio split ring 所有权分界）。
fn refill_rx(d: &mut Dma, regs: *mut u32, id: u16) {
    let buf_off = RX_BUF_PAGE + (id as u64) * (RX_BUF_SZ as u64);
    if berry_vmo_cache_op(d.vmo, VMO_CACHE_OP_INVALIDATE, buf_off, RX_BUF_SZ as u64) != 0 {
        trap();
    }
    let slot = (d.rx_posted % d.lay.qsize as u16) as usize;
    let b = [id as u8, (id >> 8) as u8];
    let slot_off = RX_RING_PAGE + d.lay.avail_off as u64 + 4 + (slot as u64) * 2;
    if berry_vmo_write(d.vmo, b.as_ptr(), slot_off, 2) != 0
        || berry_vmo_cache_op(d.vmo, VMO_CACHE_OP_CLEAN, slot_off, 2) != 0
    {
        trap();
    }
    d.rx_posted = d.rx_posted.wrapping_add(1);
    let b = [d.rx_posted as u8, (d.rx_posted >> 8) as u8];
    let idx_off = RX_RING_PAGE + d.lay.avail_off as u64 + 2;
    if berry_vmo_write(d.vmo, b.as_ptr(), idx_off, 2) != 0
        || berry_vmo_cache_op(d.vmo, VMO_CACHE_OP_CLEAN, idx_off, 2) != 0
    {
        trap();
    }
    // SAFETY: 纯屏障指令，无内存操作数。
    unsafe { core::arch::asm!("dmb ish") };
    wr(regs, vio::mmio::Q_NOTIFY, 0);
}

/// 发一帧（同步单在途，vblk blk_op 同纪律；四刀 P10 起 = TCP 批量的
/// batch-of-1 兄弟——ARP/ICMP/DNS 单帧路径原样）：**帧字节由调用方预先
/// 组在 IOB[NET_HDR_SZ..] 连续区间**（arp/icmp_roundtrip 就地编码——同缓冲组
/// 帧再整段搬移是 copy_from_slice 自重叠 = memcpy 契约 UB，对抗审查实抓
/// 后撤掉搬移步；tx 只补 12B 零头）→ 缓冲页落盘 → TXRING 暂存重排
/// （desc 0 + publish——**avail.idx 留在暂存跨帧续用**）→ 整页 vmo_write
/// → `dmb ish` → 门铃 q1 → poll used.idx 前进。整页写在门铃前、上一帧
/// 已 poll 完成后——单在途纪律下设备对 tx ring 空闲，无并发写面（vblk
/// 全页写同款安全性论证）。
fn tx_send(d: &Dma, regs: *mut u32, frame_len: usize) {
    // SAFETY: 单线程独占窗（同 vblk 惯例）。
    let ring: &mut [u8; 4096] = unsafe { &mut *core::ptr::addr_of_mut!(TXRING) };
    let iob: &mut [u8; crate::IOB_SZ] = unsafe { &mut *core::ptr::addr_of_mut!(IOB) };
    let total = vio::NET_HDR_SZ + frame_len;
    if total > iob.len() {
        println!("vnet: tx 帧超幅 {}B", total);
        trap(); // 调用方帧幅由常量约束（TCP 段最大 total ≤1070B）；防御面
    }
    iob[..vio::NET_HDR_SZ].fill(0); // 非 checksum/gso 驱动恒零头（规范 §5.1.6）
    if berry_vmo_write(d.vmo, iob.as_ptr(), TX_BUF_PAGE, total) != 0
        || berry_vmo_cache_op(d.vmo, VMO_CACHE_OP_CLEAN, TX_BUF_PAGE, total as u64) != 0
    {
        trap();
    }
    if vio::put_desc(ring, &d.lay, 0, d.tx_buf_pa, total as u32, 0, 0).is_none() {
        println!("vnet: put_desc 拒 desc 0（tx 帧）");
        trap(); // idx 0 < qsize，环页恒在页内；防御面
    }
    let expect = {
        let old = vio::get_u16(ring, d.lay.avail_off + 2).unwrap_or(0);
        if vio::publish(ring, &d.lay, 0).is_none() {
            println!("vnet: publish 拒 head 0（tx 帧；qsize=0 或环页越界）");
            trap(); // 布局几何恒在页内；防御面
        }
        old.wrapping_add(1)
    };
    // 仅写驱动独占区 `[0..used_off)`（desc + avail），绝不抹零设备独占的 used 环
    // （避免第 65,536 帧 `expect == 0` 时与被抹成 0 的 `used.idx` 假命中）。
    if berry_vmo_write(d.vmo, ring.as_ptr(), TX_RING_PAGE, d.lay.used_off) != 0
        || berry_vmo_cache_op(d.vmo, VMO_CACHE_OP_CLEAN, TX_RING_PAGE, d.lay.used_off as u64) != 0
    {
        trap();
    }
    tx_kick_poll(d, regs, expect);
}

/// tx 批暂态（四刀 P10）：帧已由 tcp.rs `stage_seg` 组进 IOB 批槽（slot ×
/// TX_FRAME_STEP），本结构只记帧数与各帧实长（desc len 用）。
pub(crate) struct TxBatch {
    pub(crate) n: usize,
    pub(crate) lens: [usize; tcp::TX_BATCH_MAX],
}

impl TxBatch {
    pub(crate) const fn new() -> Self {
        TxBatch { n: 0, lens: [0; tcp::TX_BATCH_MAX] }
    }
}

/// 批量发送（四刀 P10 核心件）：整批帧一次缓冲页写 + desc 0..n-1 各指
/// TX_BUF_PAGE 内偏移 + 一次 avail 页写 + 单门铃 + 单 poll used.idx 前进
/// n——「每帧一次唤醒量子」塌成「每批一次」。n=0 无操作；批为原子（单
/// 在途纪律保持——poll 完成才返回，下一批复用 desc 0..n-1 无并发写面）。
pub(crate) fn tx_flush_batch(d: &Dma, regs: *mut u32, q: &mut TxBatch) {
    if q.n == 0 {
        return;
    }
    // SAFETY: 单线程独占窗（tx_send 同款）。
    let ring: &mut [u8; 4096] = unsafe { &mut *core::ptr::addr_of_mut!(TXRING) };
    let iob: &mut [u8; crate::IOB_SZ] = unsafe { &mut *core::ptr::addr_of_mut!(IOB) };
    let n = q.n;
    let total = n * tcp::TX_FRAME_STEP;
    if total > iob.len() {
        println!("vnet: tx 批超幅 {}B", total);
        trap(); // 批布局几何由 tcp.rs const assert 钉；防御面
    }
    for i in 0..n {
        // 每槽 12B virtio-net 头补零（stage_seg 只组帧本体）。
        iob[i * tcp::TX_FRAME_STEP..i * tcp::TX_FRAME_STEP + vio::NET_HDR_SZ].fill(0);
    }
    if berry_vmo_write(d.vmo, iob.as_ptr(), TX_BUF_PAGE, total) != 0
        || berry_vmo_cache_op(d.vmo, VMO_CACHE_OP_CLEAN, TX_BUF_PAGE, total as u64) != 0
    {
        trap();
    }
    for i in 0..n {
        // 拒绝 loud（tx_send 同款）：批内第 i 条描述符未落环就不 publish。
        if vio::put_desc(
            ring,
            &d.lay,
            i,
            d.tx_buf_pa + (i * tcp::TX_FRAME_STEP) as u64,
            (vio::NET_HDR_SZ + q.lens[i]) as u32,
            0,
            0,
        )
        .is_none()
        {
            println!("vnet: put_desc 拒 desc {}（tx 批）", i);
            trap(); // n ≤ TX_BATCH_MAX=3 ≤ qsize（tcp.rs 批帽），环页恒在页内；防御面
        }
    }
    let expect = {
        let old = vio::get_u16(ring, d.lay.avail_off + 2).unwrap_or(0);
        for i in 0..n {
            if vio::publish(ring, &d.lay, i as u16).is_none() {
                println!("vnet: publish 拒 head {}（tx 批；qsize=0 或环页越界）", i);
                trap(); // 布局几何恒在页内；防御面
            }
        }
        old.wrapping_add(n as u16)
    };
    // 仅写驱动独占区 `[0..used_off)`（desc + avail），绝不抹零设备独占的 used 环
    // （避免第 65,536 帧 `expect == 0` 时与被抹成 0 的 `used.idx` 假命中）。
    if berry_vmo_write(d.vmo, ring.as_ptr(), TX_RING_PAGE, d.lay.used_off) != 0
        || berry_vmo_cache_op(d.vmo, VMO_CACHE_OP_CLEAN, TX_RING_PAGE, d.lay.used_off as u64) != 0
    {
        trap();
    }
    tx_kick_poll(d, regs, expect);
    q.n = 0;
}

/// 门铃 + poll used.idx 前进至 expect + 中断整洁面（tx_send/
/// tx_flush_batch 共尾）。
fn tx_kick_poll(d: &Dma, regs: *mut u32, expect: u16) {
    // 发布屏障（publish() 调用方契约，vblk 同位）：此前一切 Normal 写
    // （缓冲页 + ring 页经 SVC 落后备帧）→ Device 门铃写排序。TCG 无内存
    // 模型恒绿；真机缺此 = 设备取陈旧 avail.idx → poll 假超时。
    // SAFETY: 纯屏障指令，无内存操作数。
    unsafe { core::arch::asm!("dmb ish") };
    wr(regs, vio::mmio::Q_NOTIFY, 1);
    // poll：used.idx 前进（2B 短读、偏移 used_off+2——used_off 本身是
    // flags 位恒 0，读错位 = 恒不前进的假超时，vblk 排障实踩）。
    let mut now = now();
    let deadline = now + POLL_CAP_NS;
    loop {
        let mut u = [0u8; 2];
        let used_idx_off = TX_RING_PAGE + d.lay.used_off as u64 + 2;
        if berry_vmo_cache_op(d.vmo, VMO_CACHE_OP_INVALIDATE, used_idx_off, 2) != 0
            || berry_vmo_read(d.vmo, u.as_mut_ptr(), used_idx_off, 2) != 0
        {
            trap();
        }
        if u[0] as u16 | (u[1] as u16) << 8 == expect {
            break;
        }
        if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 || now >= deadline {
            println!("vnet: tx used ring 超时（期 idx={}）", expect);
            trap();
        }
        if berry_thread_sleep(now + POLL_STEP_NS) != 0 {
            trap();
        }
    }
    // 整洁面：中断状态确认（vblk 同款——poll 模型下 ACK 清之）。
    let isr = rd(regs, vio::mmio::INT_STATUS);
    if isr != 0 {
        wr(regs, vio::mmio::INT_ACK, isr);
    }
}

/// 收一帧（阻塞至有新完成项或 deadline 到点）：poll rx used.idx 前进（2B
/// 短读）→ 整页读 rx ring 入暂存（只读——used 环设备拥有）→ used_ent 取
/// (id,len) → 短读对应缓冲 → **refill 回填**（A-8b 常驻面——见
/// [`refill_rx`]）→ 返 [`IOB`] 的帧视图（跳过 12B net 头；调用方即用即
/// 弃——下一次收帧覆盖，单线程独占窗纪律）。到点返 None——超时语义由
/// 调用方定夺（自验路径带上下文 trap / DNS 路径映射 ST_TIMEOUT）；clock
/// 面失败仍 trap（时钟 = 启动关键原语，真断链）。
fn recv_frame(d: &mut Dma, regs: *mut u32, deadline: u64) -> Option<&'static [u8]> {
    loop {
        let mut u = [0u8; 2];
        let used_idx_off = RX_RING_PAGE + d.lay.used_off as u64 + 2;
        if berry_vmo_cache_op(d.vmo, VMO_CACHE_OP_INVALIDATE, used_idx_off, 2) != 0
            || berry_vmo_read(d.vmo, u.as_mut_ptr(), used_idx_off, 2) != 0
        {
            trap();
        }
        if u[0] as u16 | (u[1] as u16) << 8 != d.rx_harvested {
            let i = (d.rx_harvested % d.lay.qsize as u16) as usize;
            let mut ent = [0u8; vio::USED_ENT];
            let ent_off = RX_RING_PAGE + d.lay.used_off as u64 + vio::USED_HDR as u64 + (i as u64) * vio::USED_ENT as u64;
            if berry_vmo_cache_op(d.vmo, VMO_CACHE_OP_INVALIDATE, ent_off, ent.len() as u64) != 0
                || berry_vmo_read(d.vmo, ent.as_mut_ptr(), ent_off, ent.len()) != 0
            {
                trap();
            }
            let id = u32::from_le_bytes([ent[0], ent[1], ent[2], ent[3]]);
            let len = u32::from_le_bytes([ent[4], ent[5], ent[6], ent[7]]);
            if id as usize >= RX_BUFS
                || len < vio::NET_HDR_SZ as u32
                || len as usize > RX_BUF_SZ
            {
                println!("vnet: rx 坏完成项 id={} len={}", id, len);
                trap();
            }
            // SAFETY: 帧读入静态 IOB 后经 'static 视图返出（即用即弃）。
            let iob: &mut [u8; crate::IOB_SZ] = unsafe { &mut *core::ptr::addr_of_mut!(IOB) };
            let rx_off = RX_BUF_PAGE + id as u64 * RX_BUF_SZ as u64;
            if berry_vmo_cache_op(d.vmo, VMO_CACHE_OP_INVALIDATE, rx_off, len as u64) != 0
                || berry_vmo_read(d.vmo, iob.as_mut_ptr(), rx_off, len as usize) != 0
            {
                trap();
            }
            d.rx_harvested = d.rx_harvested.wrapping_add(1);
            // id 已过 < RX_BUFS 界检——u32→u16 收窄安全。
            refill_rx(d, regs, id as u16);
            let iob: &[u8; crate::IOB_SZ] = unsafe { &*core::ptr::addr_of!(IOB) };
            return Some(&iob[vio::NET_HDR_SZ..len as usize]);
        }
        let mut now = now();
        if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
            trap();
        }
        if now >= deadline {
            return None;
        }
        if berry_thread_sleep(now + POLL_STEP_NS) != 0 {
            trap();
        }
    }
}

/// ARP 往返：broadcast 请求 who-has 10.0.2.2 → 收 SLIRP 网关应答
/// （oper=REPLY 且 spa==GW_IP 且 tpa==OUR_IP）取其 MAC。非目标帧（杂散
/// ARP 请求等）跳过重收；整体 10s 帽兜底。
fn arp_roundtrip(d: &mut Dma, regs: *mut u32, mac: &[u8; 6]) -> [u8; 6] {
    {
        // SAFETY: 单线程独占窗。
        let iob: &mut [u8; crate::IOB_SZ] = unsafe { &mut *core::ptr::addr_of_mut!(IOB) };
        if np::encode_eth(&mut iob[vio::NET_HDR_SZ..], &BROADCAST_MAC, mac, np::ET_ARP).is_none() {
            trap(); // 42B 帧恒在 IOB_SZ 内；防御面
        }
        if np::encode_arp(
            &mut iob[vio::NET_HDR_SZ + np::ETH_HDR_SZ..],
            np::ARP_OPER_REQ,
            mac,
            OUR_IP,
            &[0; 6],
            GW_IP,
        )
        .is_none()
        {
            trap();
        }
    }
    let frame_len = np::ETH_HDR_SZ + np::ARP_LEN;
    // 帧字节已在 IOB[NET_HDR_SZ..] 连续（上段就地编码）——tx_send 只补
    // 零头 + 暂存/门铃，不再搬移（自重叠拷贝 = UB，对抗审查实抓后撤）。
    tx_send(d, regs, frame_len);
    let deadline = now() + POLL_CAP_NS;
    loop {
        let f = match recv_frame(d, regs, deadline) {
            Some(f) => f,
            None => {
                println!("vnet: ARP 应答超时");
                trap();
            }
        };
        if let Some(e) = np::parse_eth(f) {
            if e.ethertype == np::ET_ARP {
                if let Some(a) = np::parse_arp(e.payload) {
                    if a.oper == np::ARP_OPER_REPLY && a.spa == GW_IP && a.tpa == OUR_IP {
                        return a.sha; // 网关 MAC（应答源硬件地址）
                    }
                }
            }
        }
    }
}

/// ICMP echo 往返：对网关发 echo req（ttl=64，32B payload）→ 收 reply 且
/// src/dst/proto 对号 + id/seq/payload 逐字节全等才过。非目标帧跳过重收；
/// 整体 10s 帽兜底。
fn icmp_roundtrip(d: &mut Dma, regs: *mut u32, mac: &[u8; 6], gw_mac: &[u8; 6]) {
    let mut icmp = [0u8; np::ICMP_HDR_SZ + ICMP_PAYLOAD.len()];
    if np::encode_icmp_echo(&mut icmp, np::ICMP_TY_ECHO_REQ, ICMP_ID, 1, &ICMP_PAYLOAD[..])
        .is_none()
    {
        trap(); // 40B 恒成立；防御面
    }
    {
        // SAFETY: 单线程独占窗。
        let iob: &mut [u8; crate::IOB_SZ] = unsafe { &mut *core::ptr::addr_of_mut!(IOB) };
        if np::encode_eth(&mut iob[vio::NET_HDR_SZ..], gw_mac, mac, np::ET_IPV4).is_none() {
            trap();
        }
        if np::encode_ipv4(
            &mut iob[vio::NET_HDR_SZ + np::ETH_HDR_SZ..],
            64,
            np::IP_PROTO_ICMP,
            OUR_IP,
            GW_IP,
            &icmp,
        )
        .is_none()
        {
            trap();
        }
    }
    // icmp 切片已含 8B ICMP 头（ICMP_HDR_SZ + payload）——勿再显式加头长
    // （首版 +8 = 发送切片多带 IOB 尾零，逃过是因 IP total_len 权威、
    // 接收方按 total 截；线上形态该是恰好 74B）。
    let frame_len = np::ETH_HDR_SZ + np::IPV4_HDR_SZ + icmp.len();
    // 帧字节已在 IOB[NET_HDR_SZ..] 连续（同 ARP 段）。
    tx_send(d, regs, frame_len);
    let deadline = now() + POLL_CAP_NS;
    loop {
        let f = match recv_frame(d, regs, deadline) {
            Some(f) => f,
            None => {
                println!("vnet: ICMP 应答超时");
                trap();
            }
        };
        if let Some(e) = np::parse_eth(f) {
            if e.ethertype == np::ET_IPV4 {
                if let Some(ip) = np::parse_ipv4(e.payload) {
                    if ip.src == GW_IP && ip.dst == OUR_IP && ip.proto == np::IP_PROTO_ICMP {
                        if let Some(r) = np::parse_icmp_echo(ip.payload) {
                            if r.ty == np::ICMP_TY_ECHO_REPLY
                                && r.id == ICMP_ID
                                && r.seq == 1
                                && r.payload == &ICMP_PAYLOAD[..]
                            {
                                return; // echo 往返逐字节对拍通过
                            }
                        }
                    }
                }
            }
        }
    }
}

/// DNS 查询结果三态（服务应答映射：Ok → ST_OK+addr / Bad → ST_BAD /
/// Timeout → ST_TIMEOUT）。
enum DnsRes {
    Ok([u8; 4]),
    Bad,
    Timeout,
}

/// DNS A 查询往返（A-8b 服务路径）：`encode_dns_query_a`（DNS_ID 计数器
/// 发号——应答按 id 精确匹配滤杂散）→ UDP（src 10.0.2.15:5353 → dst
/// 10.0.2.3:53，SLIRP 虚拟 DNS）→ IPv4 → eth（网关 MAC——10.0.2.3 非
/// 链路内直连，帧仍走网关转发）→ tx_send；等应答整体帽 [`DNS_CAP_NS`]
/// （< client 侧 60s 收侧帽 svcmgr `DNS_REPLY_CAP`——见上方 [`DNS_CAP_NS`]
/// 注；服务慢 ≠ 服务死由 client 帽兜底），按
/// src==10.0.2.3 + sport==53 + dport==5353 + id 匹配收
/// `parse_dns_a_reply`；非目标帧（杂散 ARP/ICMP、IPv6 RA 等）跳过重收。
/// 超幅应答（>rx 256B 缓冲）在 recv_frame 完成项检查处已拒——DNS 应答
/// localhost 实测 ~70B 安全；诚实缺口文档化：巨型应答 = Timeout 非 Bad。
fn dns_roundtrip(
    d: &mut Dma,
    regs: *mut u32,
    mac: &[u8; 6],
    gw_mac: &[u8; 6],
    name: &str,
) -> DnsRes {
    let id = DNS_ID.fetch_add(1, Ordering::Relaxed);
    let mut q = [0u8; 128];
    let qlen = match np::encode_dns_query_a(&mut q, id, name) {
        Some(n) => n,
        None => return DnsRes::Bad, // 名越 wire 帽（NAME_MAX=64 已拦大头）；防御面
    };
    let mut u = [0u8; 128];
    let udp_len = np::UDP_HDR_SZ + qlen;
    if np::encode_udp(&mut u, OUR_IP, DNS_IP, DNS_SPORT, DNS_PORT, &q[..qlen]).is_none() {
        return DnsRes::Bad;
    }
    {
        // SAFETY: 单线程独占窗。
        let iob: &mut [u8; crate::IOB_SZ] = unsafe { &mut *core::ptr::addr_of_mut!(IOB) };
        if np::encode_eth(&mut iob[vio::NET_HDR_SZ..], gw_mac, mac, np::ET_IPV4).is_none() {
            return DnsRes::Bad;
        }
        if np::encode_ipv4(
            &mut iob[vio::NET_HDR_SZ + np::ETH_HDR_SZ..],
            64,
            np::IP_PROTO_UDP,
            OUR_IP,
            DNS_IP,
            &u[..udp_len],
        )
        .is_none()
        {
            return DnsRes::Bad;
        }
    }
    // 帧字节已在 IOB[NET_HDR_SZ..] 连续（同 ARP/ICMP 段——不再搬移）。
    tx_send(d, regs, np::ETH_HDR_SZ + np::IPV4_HDR_SZ + udp_len);
    let deadline = now() + DNS_CAP_NS;
    loop {
        let f = match recv_frame(d, regs, deadline) {
            Some(f) => f,
            None => return DnsRes::Timeout,
        };
        if let Some(e) = np::parse_eth(f) {
            if e.ethertype == np::ET_IPV4 {
                if let Some(ip) = np::parse_ipv4(e.payload) {
                    if ip.src == DNS_IP && ip.dst == OUR_IP && ip.proto == np::IP_PROTO_UDP {
                        if let Some(ud) = np::parse_udp(ip.payload, ip.src, ip.dst) {
                            if ud.sport == DNS_PORT && ud.dport == DNS_SPORT {
                                if let Some(addr) = np::parse_dns_a_reply(ud.payload, id) {
                                    return DnsRes::Ok(addr);
                                }
                                if np::is_dns_negative_reply(ud.payload, id) {
                                    return DnsRes::Bad;
                                }
                            }
                        }
                    }
                }
            }
        }
        // 非目标帧/解析失败 = 杂散（SLIRP IPv6 RA 等）——跳过重收
    }
}

/// serve() 应答形（A2-2 段③）：Dns / Tcp（legacy 三 op + tcp 形域内拒）/
/// Sid（LISTEN·ACCEPT 共用 `[st][sid u32]` 5B——accept_form 分域编码器）/
/// Poll（`[st][flags][rbytes u16]` 4B）/ DrainVmo·RtVmo（VMO 数据面两臂
/// ——ndp 定长契约编码器 3B/4B，服务面几何见 tcp.rs VMO 块）。
#[derive(Clone, Copy, PartialEq)]
enum Form {
    Dns,
    Tcp,
    Sid,
    Poll,
    DrainVmo,
    RtVmo,
}

/// 常驻服务入口（A-8b DNS + T-d TCP 三 op + A2-2 段③ LISTEN/ACCEPT/POLL +
/// A2-3 DRAIN/命名 RT·CLOSE + VMO 数据面 drain_vmo/rt_vmo + netd 私有应答
/// 通道 1a 的端点登记、属主校验与回收，vblk A-4 同款纪律）：建端点表与
/// [`VnetPort`] 后转 [`vnet::run`]——常驻收循环、粘性端点、等待集与回收
/// 调度在 lib 面（host 测试钉 syscall 账）；请求分派逐臂在
/// [`VnetPort::dispatch`]。
///
/// 来料与应答：共享匿名端点（env 块 gift[2] 端，句柄 `h`）是全部 legacy
/// 客户端（含 svcmgr 自验）的来料端与应答端；新客户端经 ATTACH 在此登记
/// 一个私有端点，此后请求自它的来料端入、应答回它（恒等式「应答发来料
/// 端点」，ATTACH 是唯一例外——应答发在随行送来的私有端上）。空队 = 合法
/// 空闲（非阻塞泵一步 + 等待帽超时重臂——链断判定交发问方 roundtrip 超
/// 时，「常驻服务 wait 超时是心跳不是死线」；hostfwd 入站不等 client
/// RPC——POLL 拉模型的服务端活性面）；client 错误一律 ST_* 应答**服务不
/// 死**；多带 handle 逐个 close（EBUSY → ST 降级五清不死、其余非 0 →
/// trap）；随行面仅 VMO 两臂与 ATTACH（别名一律经 close 环回收）；
/// nh>1 / nb == 0 / 长度不符 / 未知 op = 坏请求，DNS 形 5B ST_BAD——旧垃
/// 圾消息行为零改动（发回来料端点）。无登记端点（L 等于 0）时收循环与
/// 登记端点接入之前的 `serve()` 逐调用相同（lib 面 host 测试钉住）。
fn serve(d: &mut Dma, regs: *mut u32, mac: &[u8; 6], gw_mac: &[u8; 6]) -> ! {
    let h = gift2_h();
    if h == 0 {
        // gift 缺席 = boot 预拉链断——park 挂起（fsmgr/vblk 同款：不 spin
        // 烧 CPU，标记缺失 = smoke FAIL 兜底）。
        berry_libc::park();
    }
    // ROUNDTRIP/DRAIN 回显暂存（服务端真实收到的字节——应答随行回传，对
    // 拍归 client）。四刀 P9：session-0 泵的回显收流幅（拼段准入几何）。
    let mut rt = [0u8; tcp::RT_ECHO_MAX];
    // 段③：会话表（LISTEN/ACCEPT/POLL + hostfwd 入站路由）——与 legacy
    // session-0 并存；listen_selftest 阶段的表内容清场重来。
    let table = tcp::mux();
    table.reset();
    let mut port = VnetPort {
        d,
        regs,
        mac,
        gw_mac,
        table,
        sess: None,
        sess0_owner: EP_SHARED,
        rt: &mut rt,
        shared: h,
        rep: [0u8; ndp::RT_SEQ_REP_MAX],
        probe: [0u8; CHAN_MSG_MAX],
        cli: [0; EP_SLOTS],
        proc: [0; EP_SLOTS],
        backlog: [false; EP_SLOTS],
        last_reap: None,
        release_dl: 0,
    };
    let mut eps = EpTable::new();
    vnet::run(&mut port, &mut eps, h)
}

/// guest 面的 [`Port`] 实现：lib 面收循环核的全部 I/O 缝。持有设备面
/// （DMA、寄存器、MAC）、会话表、session-0 与其属主、回显暂存、共享端句
/// 柄、应答缓冲，以及端点句柄镜像（见 [`VnetPort::cli`]）。
struct VnetPort<'a> {
    d: &'a mut Dma,
    regs: *mut u32,
    mac: &'a [u8; 6],
    gw_mac: &'a [u8; 6],
    table: &'a mut tcp::TcpMux,
    /// TCP 单会话独占（草案 §8）：None = 无会话；OPEN 建 / CLOSE 弃——
    /// selftest 与本服务同一 Sess 驱动（「不长第二套」）。
    sess: Option<tcp::Sess>,
    /// session-0 的属主端点：OPEN 成功时记来料端点，接管与回收时随之变；
    /// 初值共享端（legacy 对 legacy 即现状）。session-0 的 RT、POLL 快照、
    /// CLOSE 逐臂以它执法（`owner_allows`，裁决单 1a-4）；RELEASE 与回收以
    /// 它判该端点的 session-0 在不在席。
    sess0_owner: EpId,
    /// ROUNDTRIP/DRAIN 回显暂存。
    rt: &'a mut [u8],
    /// 共享匿名端点句柄（legacy 请求与应答同端）。
    shared: Handle,
    /// 应答缓冲：一只缓冲按 op 出长度——DNS 应答 5B 前缀 / TCP
    /// ROUNDTRIP 应答 [st][dlen][data≤TCP_DATA_MAX][seq] = RT_SEQ_REP_MAX
    /// 253B（四刀 seq 形抬升；msg 256 = CHAN_MSG_MAX 通道帽恰容会话形
    /// 256）/ 控制应答 2B。
    rep: [u8; ndp::RT_SEQ_REP_MAX],
    /// ATTACH 验形与回收排干用的零超时收窗（字节面，恒满幅——窗小则一
    /// 条带句柄的消息 -EINVAL 滞队）。
    probe: [u8; CHAN_MSG_MAX],
    /// 端点句柄镜像（下标即端点号；0 = 该槽不在册）：`cli` 来料端、`proc`
    /// 属主 Process、`backlog` 应答积压旗。
    ///
    /// 存在的理由：[`Port::drain_done`] 与私有端的有界发送拿不到端点表
    /// （契约签名无表入参），却要按完成项的来源端点取应答句柄、在满队时
    /// 探属主活性、置积压旗。镜像与 `vnet::run` 持有的表逐槽同步——表只
    /// 在两处变：登记（[`VnetPort::op_attach`]）与回收
    /// （[`VnetPort::ep_reclaim`]），两处同时改表与镜像；lib 面自己不写
    /// 表。积压旗的家只在镜像：置旗的发送路拿不到表，lib 面的表项不带它。
    cli: [Handle; EP_SLOTS],
    proc: [Handle; EP_SLOTS],
    backlog: [bool; EP_SLOTS],
    /// 上次活性巡检的单调时刻（None = 尚未巡检过）：[`Port::reap_dead`]
    /// 到点形的限速基准，见 [`REAP_MIN_INTERVAL_NS`]。
    last_reap: Option<u64>,
    /// 离场收口的当前截止（单调纳秒；0 = 无）：停摆预算的窗口沿，见
    /// [`VnetPort::release_deadline`]。
    release_dl: u64,
}

impl Port for VnetPort<'_> {
    /// 自端点收一条：共享端用共享句柄，登记端点用表里的 `cli`（纯表读，
    /// 零 syscall）。每次收前把 in-out 容量复位成满窗——漏复位即恒 -EINVAL。
    /// 收到的请求原样留在窗里，紧接着的 [`Port::dispatch`] 经同两个窗看
    /// 到它。
    fn recv(
        &mut self,
        t: &EpTable,
        ep: EpId,
        msg: &mut [u8; CHAN_MSG_MAX],
        hs: &mut [Handle; CHAN_HND_MAX],
    ) -> Result<(usize, usize), RecvErr> {
        let h = if ep == EP_SHARED {
            self.shared
        } else {
            t.get(ep).map_or(0, |e| e.cli)
        };
        let mut nb = msg.len();
        let mut nh = hs.len();
        let s = berry_channel_recv(h, msg.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh);
        if s == 0 {
            return Ok((nb, nh));
        }
        if s == BERRY_ERR_AGAIN {
            return Err(RecvErr::Again);
        }
        Err(RecvErr::Dead) // 非空队错码 = 链断（run 走 trap，只死自己）
    }

    /// 一步泵：`tcp::pump_serve` 原样（hostfwd 入站 + session-0 挂起 op 驱
    /// 动——突发收帧 + ACK 暂存 + 完成收割）。
    fn pump(&mut self) {
        self.pump_step();
    }

    /// 完成队列 → 逐条应答（循环头与泵后各一处，`retire_dead_sess` 内另有
    /// 一处——完成即答不经等待窗）。按完成项的来源端点路由：共享端取共
    /// 享句柄，登记端点取镜像里的 `cli`；来源既不是共享端也不是活端点
    /// （入环后被回收）则弃置。返回是否弹出过完成项（弃置也算弹出——
    /// 「泵后有完成」的快路照走）。
    fn drain_done(&mut self) -> bool {
        let mut had = false;
        while let Some(done) = tcp::rtpipe().pop_done() {
            had = true;
            let rl = match ndp::encode_tcp_reply(&mut self.rep, done.st, &done.echo[..done.len], done.seq) {
                Some(n) => n,
                None => trap(), // OK 恒 data ≤ TCP_DATA_MAX / 非 OK 恒空恒过；防御面
            };
            self.send_reply(done.src, rl);
        }
        had
    }

    /// 节拍判定的「忙」位——与原 serve 循环同源：挂起 op / 完成项 /
    /// RTO-TW 臂在席，或表会话有定时在席。
    fn busy(&self) -> bool {
        tcp::RtPipe::busy(&self.sess) || self.table.earliest_timer().is_some()
    }

    fn now(&self) -> u64 {
        now()
    }

    /// 节拍：忙取 SVC_TICK_NS，闲取 SVC_IDLE_NS（四刀 P9 的量子面不变）。
    fn tick_ns(&self, busy: bool) -> u64 {
        if busy {
            SVC_TICK_NS
        } else {
            SVC_IDLE_NS
        }
    }

    /// L 等于 0 的等待：wait_one(共享端, READABLE, dl)。返回值不读——重验
    /// 循环兜底（原 serve 循环同款）。
    fn wait_shared(&mut self, dl: u64) {
        let mut obs = 0u64;
        let _ = berry_object_wait_one(self.shared, SIGNAL_READABLE, dl, &mut obs);
    }

    /// L 不少于 1 的等待：wait_many(集, dl)——vnet 内
    /// `berry_object_wait_many` 的唯一调用点。0 映命中下标（内核 `*idx`
    /// 恒为数组下标）、超时错码映 TimedOut、其余映 Dead（句柄坏等——链
    /// 断）。
    fn wait_many(&mut self, set: &WaitSet, dl: u64) -> Result<usize, WaitErr> {
        let mut idx = 0usize;
        let mut obs = 0u64;
        let s = berry_object_wait_many(
            set.handles().as_ptr(),
            set.signals().as_ptr(),
            set.len(),
            dl,
            &mut idx,
            &mut obs,
        );
        if s == 0 {
            Ok(idx)
        } else if s == BERRY_ERR_TIMEDOUT {
            Err(WaitErr::TimedOut)
        } else {
            Err(WaitErr::Dead)
        }
    }

    /// 分派一条请求：`src` 是来料端点，请求是 `msg[..nb]` 加随行句柄
    /// `hs[..nh]`（上一步 [`Port::recv`] 收进窗里的原样内容）；应答发回
    /// `src`，ATTACH 是唯一例外。逐臂保留原 serve 循环的分派逻辑，另加
    /// 三件事：端点控制面三 op（ATTACH/RELEASE/SYNC）、引用会话的 op 的属
    /// 主校验、OPEN 的在席裁定与回收。
    fn dispatch(
        &mut self,
        t: &mut EpTable,
        src: EpId,
        msg: &[u8; CHAN_MSG_MAX],
        hs: &[Handle; CHAN_HND_MAX],
        nb: usize,
        nh: usize,
    ) {
        // ⓪ 登记端点积压在席：分派前零超时探属主活性（裁决单 1a-10 / 审稿
        // Q9）。属主已死即回收该端点——当前这条的随行句柄在此关闭，队列
        // 余量由回收里的排干一并弃置（[`Self::ep_reclaim`]）：滞留请求都
        // 不再逐条分派、逐条等满一个发送帽。
        if src != EP_SHARED
            && self.backlog.get(src as usize) == Some(&true)
            && !self.owner_alive(src)
        {
            close_trailing(hs, nh, &[false; CHAN_HND_MAX]);
            self.ep_reclaim(t, src, "backlog");
            return;
        }
        let msg = &msg[..nb];
        // ATTACH 的两个随行句柄被采纳（已入表）——不走尾部关闭环（置 0
        // 的等价物：dispatch 拿到的收窗是只读的）。
        let mut adopted = [false; CHAN_HND_MAX];
        // 本条请求不发尾部应答：ATTACH 自带应答面、RELEASE 无应答、SYNC
        // 的应答在臂内发、共享端上的 RELEASE/SYNC 一律静默。
        let mut silent = false;
        let (mut st, mut addr) = (ndp::ST_BAD, [0u8; 4]);
        let mut dl = 0usize; // TCP 应答回传长度（rt 前缀；非 TCP 恒 0）
        // 段③：应答形四态 + 会话族出参（LISTEN/ACCEPT/POLL 各自的编码面）。
        let mut form = Form::Dns;
        let mut sid_rep: u32 = 0; // LISTEN/ACCEPT 应答 sid（encode_*_reply 收）
        let mut accept_form = false; // Form::Sid 细分：ACCEPT（true）/ LISTEN（false）
        let (mut poll_flags, mut poll_rbytes) = (0u8, 0u16); // POLL 应答面
        // 四刀 P8：session-0 RT 挂起 op 应答延迟至完成——dispatch 只入环注
        // 册，本循环尾不立即应答；即答面（BUSY/BAD）必携原 seq（客户端同
        // seq 退避重发的配对面）。
        let mut defer = false;
        let mut rep_seq: Option<u8> = None;
        // VMO 数据面两臂（三轨统一契约——wire 面/编解码名义家 = netdproto，
        // 几何帽见 tcp.rs VMO 块；blk_rpc/vblk 随行 VMO 先例）：恰形匹配才
        // 入臂（nh==1 + 恰长 + op 对号——sid 域/dlen 域执法归 ndp 解析器）；
        // nh>1 / 长度不符 / 未知 op 落既有垃圾面（以下各分支皆不中 →
        // Form::Dns 5B ST_BAD，旧消息行为零改动）；随行 handle 恒由尾部
        // close 环回收（EBUSY 五清不死）。
        //
        // 端点登记 ATTACH 排在最前（裁决单 1a-2：只在共享端受理，先于两个
        // nh == 1 臂）——它随行恰 2 句柄，不这样排会被「带随行的未知 op」垃
        // 圾面吃成 5B BAD 落进共享应答队列。紧随其后的是共享端上的
        // RELEASE 与 SYNC：一律静默（见该臂注）。
        if nb == ndp::EP_REQ_LEN && nh == ndp::EP_ATTACH_HANDLES
            && ndp::parse_ep_attach_request(msg).is_some()
        {
            silent = true;
            if self.op_attach(t, src, hs) {
                adopted[0] = true;
                adopted[1] = true;
            }
        } else if src == EP_SHARED && nb >= 1
            && (msg[0] == ndp::OP_EP_RELEASE || msg[0] == ndp::OP_EP_SYNC)
        {
            // 共享端上的 RELEASE 与 SYNC 一律静默（裁决单 1a-6 / 2a-2，审稿
            // Q15）：两个 op 只在登记端点受理，出现在共享端即不合规帧——
            // 不论带不带随行句柄、长度是否恰形，都不答。只靠下面两个 op 臂
            // 堵不全：它们只接恰形无随行的，带随行或非恰形的会落垃圾面答
            // 5B BAD 进共享应答队列。不 return：随行句柄照常由尾部关闭环回
            // 收。
            silent = true;
        } else if nh == 1 && nb == ndp::DRAIN_VMO_REQ_LEN && msg[0] == ndp::OP_TCP_DRAIN_VMO {
            // drain_vmo：收割字节直写客户端 VMO（免 inline 应答载荷中转）；
            // 应答 [st][dlen u16 LE] 3B 定长——OK 携收割字节（可为 0 = 诚实
            // 零收成），死 sid / 非属主 / VMO 访问失败 → BAD（非 OK 恒零值 =
            // dl 初值 0 即面，五清同保）。
            form = Form::DrainVmo;
            match ndp::parse_drain_vmo_request(msg) {
                // 属主校验（裁决单 1a-4，审稿 Q12）：Tcp 域拒收码 ST_BAD。
                Some(sid) if !self.slot_allowed(src, sid) => st = ndp::ST_BAD,
                Some(sid) => match self.table.rx_drain_vmo(sid, hs[0]) {
                    Some(n) => {
                        st = ndp::ST_OK;
                        dl = n;
                    }
                    None => st = ndp::ST_BAD,
                },
                None => st = ndp::ST_BAD, // sid 域外（臂门已钉 op/恰长——防御面）
            }
        } else if nh == 1 && nb == ndp::RT_VMO_REQ_LEN && msg[0] == ndp::OP_TCP_RT_VMO {
            // rt_vmo：载荷从客户端 VMO 抽取（服务面几何 1..=2048，0/越幅 =
            // 协议面拒）→ 既有 send_data 面（暂存闸/环准入零改）；应答 4B
            // [st][dlen u16 LE][seq]——dlen = 受纳载荷长（非 OK 恒零），seq
            // 恒回携（客户端同 seq 退避重发的配对令牌——rep_seq 纪律同源，
            // BAD 亦携，属主拒收亦携）。
            form = Form::RtVmo;
            rep_seq = Some(msg[3]); // 原始字节先携——解析拒（dlen 0/sid 域外）时 BAD 也配对
            match ndp::parse_rt_vmo_request(msg) {
                Some((dlen, seq, sid)) => {
                    rep_seq = Some(seq);
                    if !self.slot_allowed(src, sid) {
                        st = ndp::ST_BAD; // 属主校验（裁决单 1a-4，审稿 Q12）
                    } else if self.table.rt_vmo_send(
                        self.d, self.regs, self.mac, self.gw_mac, sid, hs[0], dlen as usize,
                    ) {
                        st = ndp::ST_OK;
                        dl = dlen as usize;
                    } else {
                        st = ndp::ST_BAD;
                    }
                }
                None => st = ndp::ST_BAD, // dlen 0 / sid 域外（ndp 域执法）
            }
        } else if nh == 0 && nb >= 1 {
            match msg[0] {
                ndp::OP_DNS_QUERY => match ndp::parse_request(msg) {
                    Some(ndp::Req::DnsQuery { name }) => match core::str::from_utf8(name) {
                        // encode_dns_query_a 收 &str——字节面桥接；DNS 名是
                        // ASCII 域，非 UTF-8 即坏请求（ST_BAD 不发包）。
                        Ok(nm) => match dns_roundtrip(self.d, self.regs, self.mac, self.gw_mac, nm) {
                            DnsRes::Ok(a) => {
                                st = ndp::ST_OK;
                                addr = a;
                            }
                            DnsRes::Bad => st = ndp::ST_BAD,
                            DnsRes::Timeout => st = ndp::ST_TIMEOUT,
                        },
                        Err(_) => st = ndp::ST_BAD,
                    },
                    None => st = ndp::ST_BAD,
                },
                ndp::OP_TCP_OPEN | ndp::OP_TCP_ROUNDTRIP | ndp::OP_TCP_CLOSE
                | ndp::OP_TCP_LISTEN | ndp::OP_TCP_ACCEPT | ndp::OP_TCP_POLL
                | ndp::OP_TCP_DRAIN => {
                    // 段③+A2-3 七 op 统一入口：parse_tcp_s_request 按 op 分形
                    // ——Open/Rt/Close v1 恰长 → sid 0（legacy 零漂移）；
                    // +4B 尾随 sid ∈ 1..=8 才是会话族（Listen/Accept/Poll/
                    // Drain/命名 Rt·Close）。
                    form = Form::Tcp; // 默认 TCP 形；会话族各臂自改
                    match ndp::parse_tcp_s_request(msg) {
                        Some((ndp::TcpSReq::Listen { port }, 0, _)) => {
                            // 新监听槽的属主取来料端点（listen 的入参，裁决单 1a-4）。
                            match self.table.listen(port, src) {
                                Ok(sid) => {
                                    st = ndp::ST_OK;
                                    sid_rep = sid;
                                    form = Form::Sid;
                                }
                                Err(tcp::ListenErr::Dup) => st = ndp::ST_BAD,
                                Err(tcp::ListenErr::Full) => {
                                    // 答 FULL 之前巡检回收（裁决单 1a-7，强制
                                    // 形——不受到点形的限速）；回收若腾出槽，
                                    // 以腾空后的表再答一次——仍满才是 FULL。
                                    self.reap_dead_forced(t);
                                    if src != EP_SHARED && !t.live(src) {
                                        // 同 OPEN 臂：来料端点自己刚被回收，
                                        // 不再以它的名义占槽。
                                        close_trailing(hs, nh, &adopted);
                                        return;
                                    }
                                    match self.table.listen(port, src) {
                                        Ok(sid) => {
                                            st = ndp::ST_OK;
                                            sid_rep = sid;
                                            form = Form::Sid;
                                        }
                                        // 同口重听已在首判排除，这里只会是仍满。
                                        Err(_) => st = ndp::ST_FULL,
                                    }
                                }
                            }
                        }
                        Some((ndp::TcpSReq::Accept, lsid, _)) => {
                            accept_form = true;
                            form = Form::Sid;
                            // 按监听槽属主执法（裁决单 1a-4）：Sid 域拒收码
                            // ST_NOSESSION——与「lsid 非监听槽」同码。
                            if !self.slot_allowed(src, lsid) {
                                st = ndp::ST_NOSESSION;
                            } else {
                                match self.table.accept(lsid) {
                                    Ok(sid) => {
                                        st = ndp::ST_OK;
                                        sid_rep = sid;
                                    }
                                    Err(tcp::AcceptErr::Again) => st = ndp::ST_EAGAIN,
                                    Err(tcp::AcceptErr::NoSession) => st = ndp::ST_NOSESSION,
                                }
                            }
                        }
                        Some((ndp::TcpSReq::Poll, 0, _)) => {
                            // legacy (Poll, 0) 快照：会话在席且来料方是属主即
                            // OK——flags/rbytes 恒 0（v1 客户端无人发；文档化兼
                            // 容面）。非属主答 NOSESSION（Poll 域拒收码）。
                            form = Form::Poll;
                            if self.sess.is_some() && owner_allows(src, self.sess0_owner) {
                                st = ndp::ST_OK;
                            } else {
                                st = ndp::ST_NOSESSION;
                            }
                        }
                        Some((ndp::TcpSReq::Poll, sid, _)) => {
                            form = Form::Poll;
                            if !self.slot_allowed(src, sid) {
                                st = ndp::ST_NOSESSION; // 属主校验：Poll 域拒收码
                            } else {
                                match self.table.poll_of(sid) {
                                    Some((flags, rbytes)) => {
                                        st = ndp::ST_OK;
                                        poll_flags = flags;
                                        poll_rbytes = rbytes;
                                    }
                                    None => st = ndp::ST_NOSESSION,
                                }
                            }
                        }
                        Some((ndp::TcpSReq::Roundtrip { data }, 0, seq)) => {
                            // 四刀 P8：session-0 RT = 入环即注册挂起 op，应答
                            // 延迟至完成（完成队列 + seq 戳）——libc K 窗重叠面；
                            // v1 串行消费者（seq=None）应答字节面零漂移（同为
                            // 完成即答，仅时序经泵）。BUSY = 环/op 容量背压
                            // （客户端同 seq 退避重发）；BAD = 会话态不可用。
                            if self.sess.is_none() {
                                st = ndp::ST_BAD; // 无会话先发 ROUNDTRIP = 协议面错
                            } else if !owner_allows(src, self.sess0_owner) {
                                // 属主校验（裁决单 1a-4）：非属主与死会话同码
                                // BAD，携 seq（客户端同 seq 退避重发的配对面）。
                                st = ndp::ST_BAD;
                                rep_seq = seq;
                            } else {
                                let dl = now() + TCPS_RT_CAP_NS;
                                match tcp::rtpipe().enqueue(
                                    self.sess.as_mut().unwrap(),
                                    self.d, self.regs, self.mac, self.gw_mac, data, seq, dl,
                                ) {
                                    Ok(()) => defer = true,
                                    Err(e) => {
                                        st = e;
                                        rep_seq = seq;
                                    }
                                }
                            }
                        }
                        Some((req, 0, _)) => {
                            // legacy Open/Close（Roundtrip 已被上臂挂起路径消费）。
                            if matches!(req, ndp::TcpSReq::Open { .. }) {
                                // OPEN 的在席裁定（裁决单 1a-5）：在席且不可接管
                                // （Closed / CloseWait 之外）答 ST_BUSY，不论来料
                                // 端点；可接管则任何来料端点都能接管——先
                                // retire 旧会话（挂起 op 的应答送出 → 清
                                // RtPipe → 腾空会话位），再按无会话路径建新会
                                // 话。来料端点是登记端点、就是属主且会话可
                                // 接管时，这一序等于隐式 RELEASE；隐式 RELEASE
                                // 只在这个接管序里成立——来料方（含属主）对自
                                // 己活会话的再 OPEN 仍答 ST_BUSY。在席尚不可接
                                // 管的先泵一步再判；泵后仍不可接管的活会话在
                                // 答 ST_BUSY 之前巡检回收（强制形，不受到点形
                                // 的限速）——回收若腾掉了 session-0（属主已
                                // 死），以腾空后的状态续走 OPEN。
                                if self.sess.is_some() {
                                    self.retire_dead_sess();
                                    if self.sess.is_some() {
                                        self.reap_dead_forced(t);
                                    }
                                }
                                // 来料端点自己刚被强制巡检回收（属主已死而积
                                // 拖旗未置位，分派头没探到）：不再以它的名义
                                // 建会话——回收后的端点号再无人能回收，建出
                                // 来的 session-0 会占死系统单例。它的应答也
                                // 无处可发，静默返回。
                                if src != EP_SHARED && !t.live(src) {
                                    close_trailing(hs, nh, &adopted);
                                    return;
                                }
                                if self.sess.is_some() {
                                    st = ndp::ST_BUSY;
                                } else {
                                    let (s2, n2) = self.tcp_op(req, src);
                                    st = s2;
                                    dl = n2;
                                    if st == ndp::ST_OK {
                                        self.sess0_owner = src; // 接管与新建同款：属主记来料端点
                                    }
                                }
                            } else if self.sess.is_some() && !owner_allows(src, self.sess0_owner) {
                                // legacy CLOSE 的属主校验（Tcp 域拒收码）。
                                st = ndp::ST_BAD;
                            } else {
                                let (s2, n2) = self.tcp_op(req, src);
                                st = s2;
                                dl = n2;
                            }
                        }
                        // A2-3 命名数据面（echo server 三 op）：插在 legacy 臂后
                        // ——sid=0 已被上臂消费，这里的 sid ∈ 1..=8 由协议层保证。
                        Some((ndp::TcpSReq::Roundtrip { data }, sid, _seq)) => {
                            // 命名 RT = echo 回发（四刀语义细化）：入环即应答
                            // ST_OK「入环受纳，ACK 归泵收口」——去 drive_until
                            // arm_idle（应答字节形状/成功判据零漂移，仅时序
                            // 提前；重传臂由 serve 空闲泵收口）。
                            st = if !self.slot_allowed(src, sid) {
                                ndp::ST_BAD // 属主校验（Tcp 域拒收码）
                            } else if self.table.send_data(self.d, self.regs, self.mac, self.gw_mac, sid, data) {
                                ndp::ST_OK
                            } else {
                                // 死 sid / 握手中 / 已关 = 用法错（Form::Tcp 域
                                // 内无 NOSESSION 位——诊断位留 Form::Poll）。
                                ndp::ST_BAD
                            };
                        }
                        Some((ndp::TcpSReq::Drain, sid, _)) => {
                            if !self.slot_allowed(src, sid) {
                                st = ndp::ST_BAD; // 属主校验（Tcp 域拒收码）
                            } else {
                                // 收割 rx：应答复用 v1 两形（OK 携收割字节；零收成
                                // = 1B OK 形——POLL 报过 rbytes 后串行收割必非零，
                                // 0 是调用方节奏面诚实值非协议错）。verify 波实抓:
                                // 割幅必须帽 TCP_DATA_MAX——rt 缓冲幅 RT_ECHO_MAX=K×TCP_DATA_MAX（五刀③=750）
                                // 是 session-0 K 窗回显收流面,表会话 DRAIN 若割 >250B
                                // 入应答,encode_tcp_reply 越帽返 None → serve 防御
                                // trap 即崩(echo 相 16KB 突发攒 >250B 后首割即中,4/4
                                // 确定性复现);帽后多次 250B 割循环收清,v1 契约保持。
                                match self.table.rx_drain(sid, &mut self.rt[..ndp::TCP_DATA_MAX]) {
                                    Some(n) => {
                                        st = ndp::ST_OK;
                                        dl = n;
                                    }
                                    None => st = ndp::ST_BAD,
                                }
                            }
                        }
                        Some((ndp::TcpSReq::Close, sid, _)) => {
                            if !self.slot_allowed(src, sid) {
                                st = ndp::ST_BAD; // 属主校验（Tcp 域拒收码）
                            } else {
                                // 命名 CLOSE：close_sid 驱动到 Closed 后释槽（帽到
                                // 释槽亦然——槽容量优先，Some(false) 报 TIMEOUT 但
                                // 槽已不在，下次同 sid POLL = ST_NOSESSION 收口）。
                                match self.table.close_sid(
                                    self.d, self.regs, self.mac, self.gw_mac, sid,
                                    now() + TCPS_CLOSE_CAP_NS,
                                ) {
                                    Some(true) => st = ndp::ST_OK,
                                    Some(false) => st = ndp::ST_TIMEOUT,
                                    None => st = ndp::ST_BAD,
                                }
                            }
                        }
                        Some((_, _, _)) => st = ndp::ST_BAD, // Open 携 sid = 形域外
                        None => st = ndp::ST_BAD, // 尾随/越界 = 野值拒（协议面）
                    }
                }
                ndp::OP_EP_RELEASE => {
                    // 端点释放（裁决单 1a-6）：只在登记端点受理——来料端点即
                    // 属主，丢它的 session-0（含挂起 op 与完成项），端点本身
                    // 保持登记，不发应答。session-0 先做线上收口（发 FIN 再
                    // 弃置——[`Self::ep_release_sess0`]）。只动 session-0、不动
                    // 会话表里属于它的槽（监听与已接受的连接照常，只随属主回
                    // 收丢）：RELEASE 的来由是「放弃一次 OPEN」，被放弃的 OPEN
                    // 只可能建出 session-0、建不出表槽，连带丢槽会静默毁掉与
                    // 它无关的活连接。共享端上的 RELEASE 不到本臂（首部静默
                    // 臂）；登记端点上的坏形（非恰 1B——本臂 nh 恒 0）落未知
                    // op 的 BAD 口径。
                    if ndp::parse_ep_release_request(msg).is_some() {
                        self.ep_release_sess0(src);
                        silent = true;
                    } else {
                        st = ndp::ST_BAD;
                    }
                }
                ndp::OP_EP_SYNC => {
                    // 端点栅栏（裁决单 2a-2）：登记端点受理即在同端点答 2B
                    // 的 OK 控制应答，不碰会话；共享端上的 SYNC 不到本臂（首
                    // 部静默臂）；登记端点上的坏形落 BAD 口径。
                    if ndp::parse_ep_sync_request(msg).is_some() {
                        match ndp::encode_ep_reply(&mut self.rep, ndp::ST_OK) {
                            Some(rl) => {
                                self.send_reply(src, rl);
                            }
                            None => trap(), // ST_OK 在 encode_ep_reply 的 st 域内；防御面
                        }
                        silent = true;
                    } else {
                        st = ndp::ST_BAD;
                    }
                }
                _ => {
                    st = ndp::ST_BAD; // 未知 op：DNS 形 BAD（旧垃圾消息行为——发回来料端点）
                    form = Form::Dns;
                }
            }
        }
        // 随行 handle 一律回收（VMO 两臂用毕的别名 + 多带垃圾面 + 验形不过
        // 的 ATTACH——请求随行 handle 经 recv 迁入本表，close 环即别名回收
        // 点；被采纳的 ATTACH 句柄跳过）；EBUSY = client 送了映射中唯一
        // handle——降级 ST_BAD 服务不死；其余错 = 链断 trap。降级
        // **五清** st/addr/dl/sid_rep/poll 面：编码器烘焙线「非 OK 恒全零
        // addr / 非 OK 恒不携 data / 非 OK 恒 sid=0」三侧都不许残留成功值
        // （DNS 成功后撞 EBUSY 时 addr 不清 → encode_reply None → trap 服务
        // 死——防御面顺带修复；段③ 扩 sid/poll 两清同因）。
        if close_trailing(hs, nh, &adopted) {
            st = ndp::ST_BAD;
            addr = [0u8; 4];
            dl = 0;
            sid_rep = 0;
            (poll_flags, poll_rbytes) = (0, 0);
        }
        // 无尾部应答的两条路：① 四刀 P8——挂起 op 无立即应答（完成队列在
        // 循环头 drain），收口随行 handle 后直入下一轮（RT 请求面 nh 恒 0，
        // 五清不触发）；② silent——ATTACH 与 SYNC 的应答面在臂内已了、
        // RELEASE 无应答、共享端上的 RELEASE 与 SYNC 一律静默。
        if silent || defer {
            return;
        }
        // 段③：应答形分派——TCP/Poll/Sid/Dns 各归各的编码器；五清保
        // 「非 OK 恒零值」烘焙线，None = 编码面违约 trap（防御）。
        let rl = match form {
            Form::Tcp => match ndp::encode_tcp_reply(&mut self.rep, st, &self.rt[..dl], rep_seq) {
                Some(n) => n,
                None => trap(), // st ∈ {OK,BAD,TIMEOUT,BUSY} + 非 OK 恒空 data 恒过；防御面
            },
            Form::Sid => {
                if accept_form {
                    match ndp::encode_accept_reply(&mut self.rep, st, sid_rep) {
                        Some(n) => n,
                        None => trap(), // 非 OK 恒 sid=0（五清）恒过；防御面
                    }
                } else {
                    match ndp::encode_listen_reply(&mut self.rep, st, sid_rep) {
                        Some(n) => n,
                        None => trap(), // OK 恒 sid∈1..=MAX / 非 OK 恒 sid=0 恒过；防御面
                    }
                }
            }
            Form::Poll => match ndp::encode_poll_reply(&mut self.rep, st, poll_flags, poll_rbytes) {
                Some(n) => n,
                None => trap(), // 非 OK 恒 flags/rbytes=0（五清）恒过；防御面
            },
            // VMO 两臂应答 = ndp 定长契约编码器（非 OK 恒零 dlen 烘焙线在
            // 编码器内执法——None = 编码面违约 trap（防御）；dl ≤ VMO_CHUNK
            // 2048 恒入 u16）。
            Form::DrainVmo => match ndp::encode_tcp_reply_vmo(&mut self.rep, st, dl as u16) {
                Some(n) => n,
                None => trap(), // st ∈ {OK,BAD} + 非 OK 恒零 dl（五清）恒过；防御面
            },
            Form::RtVmo => match ndp::encode_rt_vmo_reply(
                &mut self.rep,
                st,
                dl as u16,
                rep_seq.unwrap_or(0),
            ) {
                Some(n) => n,
                None => trap(), // OK 恒 dl=dlen≥1 / 非 OK 恒零 dl（五清）恒过；防御面
            },
            Form::Dns => match ndp::encode_reply(&mut self.rep, st, addr) {
                Some(n) => n,
                None => trap(), // st ∈ {OK,BAD,TIMEOUT} + 非 OK 恒零 addr 恒过；防御面
            },
        };
        self.send_reply(src, rl);
    }

    /// 回收端点 `id` 及其会话（[`Self::ep_reclaim`]）——属主项命中、分派内
    /// 的回收都走它；表置 Free 由它做。
    fn reclaim(&mut self, t: &mut EpTable, id: EpId) {
        self.ep_reclaim(t, id, "wait");
    }

    /// 活性巡检的到点形（裁决单 1a-7；[`vnet::run`] 只在等待到点时调它）：
    /// 限速——距上次巡检不足 [`REAP_MIN_INTERVAL_NS`] 即返回不探；否则做
    /// 一轮强制形。L 等于 0 时 `vnet::run` 不走到点形，零 syscall。
    fn reap_dead(&mut self, t: &mut EpTable) {
        let n = now();
        if self.last_reap.is_some_and(|t0| n.saturating_sub(t0) < REAP_MIN_INTERVAL_NS) {
            return;
        }
        self.reap_dead_at(t, n);
    }

    fn trap(&mut self) -> ! {
        trap()
    }
}

/// 属主 Process 是否仍活：`berry_process_get_exit_code` 得 -EAGAIN（未退）
/// 才算；返 0（已退）与其余错码（-EBADF：句柄坏或不是 Process）都按已死
/// 处置——回收判据宁可多收，不留死属主占位。
fn proc_alive(proc: Handle) -> bool {
    let mut code = 0i32;
    berry_process_get_exit_code(proc, &mut code) == BERRY_ERR_AGAIN
}

/// 回收一批随行句柄 `hs[..nh]`（跳过 `skip[i]` 为真的——被采纳的句柄）。
/// 返 true = 有句柄关得 -EBUSY（client 送了映射中唯一 handle——调用方降
/// 级应答）；其余非 0 错 = 链断 trap。
fn close_trailing(hs: &[Handle], nh: usize, skip: &[bool]) -> bool {
    let mut busy = false;
    for i in 0..nh {
        if hs[i] != 0 && !skip[i] {
            let s = berry_handle_close(hs[i]);
            if s == BERRY_ERR_BUSY {
                busy = true;
            } else if s != 0 {
                trap();
            }
        }
    }
    busy
}

impl VnetPort<'_> {
    /// 端点 `src` 的应答句柄：共享端取共享句柄，登记端点取镜像里的来料端
    /// （0 = 不在册）。
    fn chan_of(&self, src: EpId) -> Handle {
        if src == EP_SHARED {
            self.shared
        } else {
            self.cli.get(src as usize).copied().unwrap_or(0)
        }
    }

    /// 登记端点 `src` 的属主是否仍活（零超时退出码探测；端点不在册视为已
    /// 死）。
    fn owner_alive(&self, src: EpId) -> bool {
        match self.proc.get(src as usize) {
            Some(&p) if p != 0 => proc_alive(p),
            _ => false,
        }
    }

    /// 槽属主校验（裁决单 1a-4）：`sid` 槽在册且来料端点是它的属主才真。
    /// 空槽与越界 sid 假——引用不存在会话与引用他人会话同样拒收。
    fn slot_allowed(&self, src: EpId, sid: u32) -> bool {
        match self.table.owner_of(sid) {
            Some(o) => owner_allows(src, o),
            None => false,
        }
    }

    /// 把应答缓冲 `rep[..len]` 发往 `h`：`peer` 定帽与出错处置。目标句柄
    /// 为 0（端点已回收）即弃置——完成项的来源端点在入环与完成之间被回收
    /// 是常态路径，不是链断。
    fn send_to(&mut self, peer: Peer, h: Handle, len: usize) -> SendRes {
        if h == 0 {
            note_reply_dropped(now());
            return SendRes::Dropped;
        }
        let (wait_ns, proc, ep) = match peer {
            Peer::Shared => (REPLY_WAIT_NS, 0, None),
            Peer::Ep(e) => (EP_REPLY_WAIT_NS, self.proc.get(e as usize).copied().unwrap_or(0), Some(e)),
            Peer::Adopt { proc } => (EP_REPLY_WAIT_NS, proc, None),
        };
        let r = send_bounded(h, &self.rep[..len], wait_ns, || proc != 0 && !proc_alive(proc));
        if let Some(e) = ep {
            // 发送成功清积压旗；到帽或属主已死即弃则置位——在席期间该端点
            // 的请求分派前先探属主活性（裁决单 1a-10）。
            if let Some(b) = self.backlog.get_mut(e as usize) {
                *b = r != SendRes::Sent;
            }
        }
        match r {
            // 到帽、属主已死与对端已死三种弃置都已在 send_bounded 里计数；私有端的
            // 积压旗已在上面置位（下一次分派前先探属主活性）。
            SendRes::Sent | SendRes::Dropped | SendRes::PeerGone => {}
            SendRes::Dead => {
                if matches!(peer, Peer::Shared) {
                    trap(); // 共享端非 EBUSY 错 = 链断（登记端点接入之前就有的口径）
                }
                // 私有端：属主刚被回收时句柄已关——降为弃置并计数。
                note_reply_dropped(now());
            }
        }
        r
    }

    /// 按来料端点发应答缓冲 `rep[..len]`（应答恒发来料端点）。
    fn send_reply(&mut self, src: EpId, len: usize) -> SendRes {
        let peer = if src == EP_SHARED { Peer::Shared } else { Peer::Ep(src) };
        self.send_to(peer, self.chan_of(src), len)
    }

    /// 编码 2B 控制应答（[`ndp::encode_ep_reply`] 只收 OK/BAD/FULL/NODEV）
    /// 并发往 `h`。
    fn ep_reply(&mut self, st: u8, peer: Peer, h: Handle) -> SendRes {
        let rl = match ndp::encode_ep_reply(&mut self.rep, st) {
            Some(n) => n,
            None => trap(), // st 恒取自四值域；防御面
        };
        self.send_to(peer, h, rl)
    }

    /// 非阻塞排干来料端 `h` 的队列并弃置（随行句柄逐个回收）：至多
    /// [`EP_DRAIN_MAX`] 条；recv 返非 0（队空或任何错码）即停。回收的必经
    /// 步（[`Self::ep_reclaim`]，全部回收入口同一序）：关端不释放队列内
    /// 消息携带的句柄令牌——滞留请求里的随行 VMO 不排干即随关端永久泄
    /// 漏；弃掉滞留请求也让 vnet 不必对着已死的属主逐条分派、逐条等满一
    /// 个发送帽。登记端点的来料队列只有属主一个发送方，属主已死即无并
    /// 发续填；ATTACH 应答发送失败的收槽路经验形队列为空，这里只多一次
    /// 零超时 recv（队空或句柄坏皆即返）。
    fn discard_queue(&mut self, h: Handle) {
        let mut h2 = [0 as Handle; CHAN_HND_MAX];
        for _ in 0..EP_DRAIN_MAX {
            let mut nb = self.probe.len();
            let mut nh = h2.len();
            let s = berry_channel_recv(h, self.probe.as_mut_ptr(), &mut nb, h2.as_mut_ptr(), &mut nh);
            if s != 0 {
                return;
            }
            for i in 0..nh {
                if h2[i] != 0 {
                    let s = berry_handle_close(h2[i]);
                    if s != 0 && s != BERRY_ERR_BUSY {
                        trap();
                    }
                }
            }
        }
    }

    /// 丢端点 `e` 的 session-0（RELEASE 臂，也作回收的会话面前半）：`e` 就
    /// 是 session-0 的属主时清 RtPipe（挂起 op 与完成项一并弃置——属主已
    /// 放弃或已死，应答无处可去）并做线上收口
    /// （[`Self::close_sess0_wire`]，截止取停摆预算）。只动 session-0：会
    /// 话表里属于 `e` 的槽不在这里动。
    fn ep_release_sess0(&mut self, e: EpId) {
        if self.sess0_owner != e {
            return;
        }
        let dl = self.release_deadline();
        tcp::rtpipe().reset(EP_NONE);
        let t0 = now();
        let ok = self.close_sess0_wire(dl);
        ep_trace!("vnet: ep sess0-close id={} ok={} ms={}", e, ok, (now() - t0) / 1_000_000);
    }

    /// session-0 的线上收口（属主离场路径共用：RELEASE、属主回收、死会话
    /// 接管）：取走会话，FIN 握手推进到本端 FIN 被对端确认（FinWait2 或
    /// TimeWait）或 Closed（帽 `dl`），帽到即内存态弃置。不发 FIN 的静默弃置会把对端留在一条对端自己关不掉
    /// 的连接上——宿主侧串行服务（`tools/echod.py` 一回连接一 accept）从
    /// 此不再 accept 下一条连接，其后全系统的 connect 线上成功、回显不
    /// 到（客机实靴：孤儿退出后 echod 停在死连接的 recv 上，下一条连接的
    /// 回显对拍失败；补上 FIN 之后同一序列转过）。收帧缓冲取
    /// 回显暂存 [`RT_ECHO_MAX`] 幅，理由见 [`tcp::Sess::shutdown_tw`]。返回
    /// 是否达成线上收口（[`tcp::Sess::wire_settled`]）。
    fn close_sess0_wire(&mut self, dl: u64) -> bool {
        let Some(mut s) = self.sess.take() else {
            return true;
        };
        s.shutdown_tw(self.d, self.regs, self.mac, self.gw_mac, self.table, dl, self.rt)
    }

    /// 回收的会话面（裁决单 1a-7）：[`Self::ep_release_sess0`] 加会话表里
    /// 属主为 `e` 的全部槽收口撤表。只有回收走它——RELEASE 臂只丢
    /// session-0：被放弃的 OPEN 只可能建出 session-0，建不出表槽。
    ///
    /// 槽收口分三步（`tcp.rs` 的 `drop_owner_inert`、`fin_owner_slots`、
    /// `drop_owner_rest`），中间的驱动环用 [`Self::pump_step`]——它同时喂
    /// session-0 与会话表（`tcp::pump_once` 只喂表：驱动窗内别的活端点的
    /// session-0 入站段会被收走再丢）。全部 FIN 先发、握手并行推进：属主
    /// 带 N 条已建成连接死亡时停摆仍是一个往返，不是 N 个。阻塞上界即停
    /// 摆预算 [`RELEASE_CLOSE_CAP_NS`]。
    fn ep_release(&mut self, e: EpId) {
        self.ep_release_sess0(e);
        if self.table.owner_slot_count(e) == 0 {
            return;
        }
        let dl = self.release_deadline();
        let t0 = now();
        // 分类前先泵一步：接收环里可能已有握手第三步的 ACK，入了状态机就
        // 是已建成、可挥手。
        self.pump_step();
        let inert = self.table.drop_owner_inert(e);
        let mut settled = self.table.fin_owner_slots(self.d, self.regs, self.mac, self.gw_mac, e);
        let mut nap_ns = POLL_STEP_NS;
        while !settled && now() < dl {
            if self.pump_step() {
                nap_ns = POLL_STEP_NS;
            } else {
                if berry_thread_sleep(now() + nap_ns) != 0 {
                    trap();
                }
                nap_ns = (nap_ns * 2).min(COLLECT_NAP_CAP_NS);
            }
            settled = self.table.fin_owner_slots(self.d, self.regs, self.mac, self.gw_mac, e);
        }
        let (n, open) = self.table.drop_owner_rest(e);
        ep_trace!(
            "vnet: ep slots-close id={} inert={} fins={} open={} ms={}",
            e, inert, n, open, (now() - t0) / 1_000_000
        );
    }

    /// 活性巡检的强制形（分派臂内用，不受到点形的限速）：做一轮探测，并
    /// 把巡检时刻记给到点形当限速基准。无在册端点即无可探：直接返回、不
    /// 读钟——L 等于 0 时分派臂内的这几处巡检零 syscall、零钟读，与基线同。
    fn reap_dead_forced(&mut self, t: &mut EpTable) {
        if t.live_count() == 0 {
            return;
        }
        self.reap_dead_at(t, now());
    }

    /// 活性巡检的一轮：对镜像里每个在册端点的属主做零超时退出码探测，已
    /// 退（或句柄坏）即回收；`at` 是本轮的巡检时刻。
    fn reap_dead_at(&mut self, t: &mut EpTable, at: u64) {
        self.last_reap = Some(at);
        for id in 1..EP_SLOTS {
            let proc = self.proc[id];
            if proc != 0 && !proc_alive(proc) {
                self.ep_reclaim(t, id as EpId, "reap");
            }
        }
    }

    /// 回收端点 `e` 及其会话（裁决单 1a-7）——一切回收入口（等待集属主项
    /// 命中 `wait`、到点与臂内巡检 `reap`、分派内回收 `backlog`、ATTACH 应
    /// 答发送失败的收槽 `attach`）的必经步，`why` 只进诊断行。次序：会话
    /// 面同 [`Self::ep_release`]（完成队列里来源为 `e` 的条目随 `reset` 一
    /// 并弃置；session-0 与已建成的表槽先线上收口再撤）；表槽置 Free；镜
    /// 像同步清零；排干其来料队列（随行句柄逐个关闭——内核不释放队列内
    /// 令牌）；最后关 `cli` 与 `proc`。幂等——不在册的端点再回收只把表置
    /// 空。粘性端点若为 `e`，由 `vnet::run` 的循环头活性闸复位。
    fn ep_reclaim(&mut self, t: &mut EpTable, e: EpId, why: &str) {
        let i = e as usize;
        let (cli, proc) = match (self.cli.get(i), self.proc.get(i)) {
            (Some(&c), Some(&p)) => (c, p),
            _ => return,
        };
        if cli == 0 && proc == 0 {
            t.reclaim(e);
            return;
        }
        ep_trace!("vnet: ep unreg id={} cli={} proc={} why={}", e, cli, proc, why);
        self.ep_release(e);
        t.reclaim(e);
        self.cli[i] = 0;
        self.proc[i] = 0;
        self.backlog[i] = false;
        // 先排干再关 cli：关端不释放队列内令牌（[`Self::discard_queue`]）。
        self.discard_queue(cli);
        for h in [cli, proc] {
            if h != 0 {
                let s = berry_handle_close(h);
                if s != 0 && s != BERRY_ERR_BUSY {
                    trap(); // 自持的两个句柄：-EBUSY 结构性不达，非 0 即链断
                }
            }
        }
    }
}

impl VnetPort<'_> {
    /// 一步泵的布尔形（[`Port::pump`] 与属主槽收口的驱动环共用）：返回本
    /// 步是否消费到帧。
    fn pump_step(&mut self) -> bool {
        tcp::pump_serve(self.d, self.regs, self.mac, self.gw_mac, self.table, &mut self.sess, self.rt)
    }

    /// 离场收口的截止——全系统的停摆预算：上一个截止还没到就沿用它（不往
    /// 后推），到了才另起一个。于是一个帽窗之内的一切离场收口合起来至多
    /// 停摆一个 [`RELEASE_CLOSE_CAP_NS`]——逐个死属主各起一个帽的话，一轮
    /// 巡检的停摆上界是「帽乘死属主数」，两个撞帽的回收背靠背就能烧穿快
    /// op 的收侧帽。窗内靠后的收口若赶上截止已过，FIN 照发（FIN 入环先于
    /// 帽的判定）、握手不等。
    fn release_deadline(&mut self) -> u64 {
        let t = now();
        if t >= self.release_dl {
            self.release_dl = t + RELEASE_CLOSE_CAP_NS;
        }
        self.release_dl
    }

    /// ATTACH 臂（裁决单 1a-2；[`VnetPort::dispatch`] 的首臂，先于两个
    /// `nh == 1` 臂）。`hs` 是本条请求的随行句柄 `[cli, proc]`。**全程不发
    /// 任何应答到共享队列**——控制应答只出现在随行送来的私有端或登记端点
    /// 上。返回 true = 两个随行句柄被采纳（已入表，调用方不得再关）；false
    /// = 未采纳，两随行句柄由分派尾的关闭环回收、不占槽。
    ///
    /// 次序：表满先 [`Self::reap_dead_forced`]（强制形，不受到点形的限速）
    /// 仍满答 FULL → 验 `proc` 是活的 Process → 验 `cli` 是空的来料端 →
    /// 分配槽、记镜像 → 在 `cli` 上按私有端规则发 2B 应答。验形不力的两
    /// 个面各自对应一种冒充：`proc` 用 `berry_process_get_exit_code` 而不是
    /// `wait_one(TERMINATED, 0)`——后者只证明「不是已终止的可等对象」，
    /// Event、通道端、活线程句柄都能冒充（内核勘察 S1）；`cli` 零超时
    /// recv 只证明「是通道、带 RECV、队空」，不证明带 SEND——对端把 SEND
    /// 裁掉时下面的发送得非 EBUSY 错，按回收该槽处置。
    fn op_attach(&mut self, t: &mut EpTable, src: EpId, hs: &[Handle]) -> bool {
        let (cli, proc) = (hs[0], hs[1]);
        if src != EP_SHARED {
            // 登记只在共享端受理：登记端点送来的 ATTACH 在该端点上答
            // BAD（控制应答只出现在私有通道或登记端点上，不落共享队列）。
            self.ep_reply(ndp::ST_BAD, Peer::Ep(src), self.chan_of(src));
            return false;
        }
        // 表满：先巡检回收（强制形），仍满答 FULL。
        if t.live_count() == EP_MAX as usize {
            self.reap_dead_forced(t);
            if t.live_count() == EP_MAX as usize {
                self.ep_reply(ndp::ST_FULL, Peer::Adopt { proc: 0 }, cli);
                return false;
            }
        }
        // 验 [1]：活的 Process——得 -EAGAIN 才算；得 0（登记前已死）或
        // -EBADF（不是 Process）都是 BAD。
        let mut st = ndp::ST_OK;
        if !proc_alive(proc) {
            st = ndp::ST_BAD;
        }
        // 验 [0]：零超时收须得 -EAGAIN（队空）。
        if st == ndp::ST_OK {
            let mut h2 = [0 as Handle; CHAN_HND_MAX];
            let mut nb = self.probe.len();
            let mut nh = h2.len();
            let s = berry_channel_recv(cli, self.probe.as_mut_ptr(), &mut nb, h2.as_mut_ptr(), &mut nh);
            if s != BERRY_ERR_AGAIN {
                st = ndp::ST_BAD;
                if s == 0 {
                    // 来料端里已有预填消息（合规客户端在收到应答前不会
                    // 发）：消费掉，其随行句柄逐个关闭。
                    for i in 0..nh {
                        if h2[i] != 0 {
                            let s = berry_handle_close(h2[i]);
                            if s != 0 && s != BERRY_ERR_BUSY {
                                trap();
                            }
                        }
                    }
                }
            }
        }
        if st != ndp::ST_OK {
            self.ep_reply(st, Peer::Adopt { proc: 0 }, cli);
            return false;
        }
        // 验形过后分配槽（此时表未满、两句柄非零，分配必成——None 是防御面）。
        let id = match t.alloc(cli, proc) {
            Some(id) => id,
            None => {
                self.ep_reply(ndp::ST_FULL, Peer::Adopt { proc: 0 }, cli);
                return false;
            }
        };
        self.cli[id as usize] = cli;
        self.proc[id as usize] = proc;
        self.backlog[id as usize] = false;
        ep_trace!("vnet: ep reg id={} cli={} proc={}", id, cli, proc);
        // 在 [0] 上按私有端规则发 2B 应答；这次发送出非 EBUSY 错则回收该槽
        // （句柄已在回收里关闭——返回 true 让调用方跳过尾部关闭环，免二次
        // 关；回收里的排干对经验形为空的来料队列只多一次零超时 recv）。
        if matches!(
            self.ep_reply(ndp::ST_OK, Peer::Adopt { proc }, cli),
            SendRes::Dead | SendRes::PeerGone
        ) {
            self.ep_reclaim(t, id, "attach");
        }
        true
    }

    /// 死会话接管：session-0 在席且可接管（[`tcp::Sess::reclaimable`]——
    /// Closed 或 CloseWait）时按序 retire：① 对旧会话驱动一次
    /// [`tcp::RtPipe::poll`]——回显已齐的 op 答 OK，其余尚未答过的挂起 op 以
    /// BAD 进完成队列（已答 TIMEOUT 的只弹不答——每个 op 至多一条终局应答）；
    /// ② 经 [`Port::drain_done`] 把这些应答先送出（按完成项的来源端点路
    /// 由——旧属主仍在册则它得到终局，不随会话位一起蒸发；已回收则弃
    /// 置）；③ [`tcp::RtPipe::reset`] 清场；④ 线上收口
    /// （[`Self::close_sess0_wire`]，帽 [`RELEASE_CLOSE_CAP_NS`]）后腾空会话
    /// 位，随后的 OPEN 按无会话路径建新会话、把属主记为来料端点。
    ///
    /// 接管只取 Closed 或 CloseWait 会话，腾位动作本身不夺活连接（被腾的会
    /// 话已不可收发）。可接管的会话任何来料端点都能接管（裁决单 1a-5）；
    /// 旧属主若仍持 Client fd，其后的 RT 与 CLOSE 过不了属主校验，落不到
    /// 新属主的 session-0 上——仅新旧属主同为 legacy（共享端）时才是现状
    /// 行为（分不出来料者）。
    ///
    /// 「对端已死」的判定不依赖泵的节拍：在席且尚不可接管时先泵一步。空闲
    /// 拍是 [`SVC_IDLE_NS`] 10 秒，对端的 FIN 或 RST 可能早已在接收环里却还
    /// 没进状态机——不泵则这次 OPEN 照旧答 ST_BUSY，接管要等到下一次。泵后
    /// 仍不可接管即活会话，无操作（OPEN 答 ST_BUSY 的裁定留在分派臂）。
    /// 代价只在「OPEN 撞在席会话」这条路：多一步泵；无会话在席零成本。
    fn retire_dead_sess(&mut self) {
        if self.sess.is_none() {
            return;
        }
        if !self.sess.as_ref().unwrap().reclaimable() {
            tcp::pump_serve(self.d, self.regs, self.mac, self.gw_mac, self.table, &mut self.sess, self.rt);
            if !self.sess.as_ref().unwrap().reclaimable() {
                return;
            }
        }
        tcp::rtpipe().poll(self.sess.as_ref().unwrap());
        self.drain_done();
        // 属主位随新会话的 OPEN 成功再记；腾位后无会话，先清为无属主。
        tcp::rtpipe().reset(EP_NONE);
        // 线上收口（[`Self::close_sess0_wire`]）：Closed 直过；CloseWait 是对
        // 端已 FIN、本端还欠一个 FIN——补完握手再腾位，静默弃置会让对端停
        // 在 FIN_WAIT_2 等一个永不再来的 FIN。
        let t0 = now();
        let dl = self.release_deadline();
        let ok = self.close_sess0_wire(dl);
        ep_trace!("vnet: sess0-takeover ok={} ms={}", ok, (now() - t0) / 1_000_000);
    }

    /// TCP legacy Open/Close 服务路径（T-d，草案 §3.4 单会话三 op 折叠；四刀
    /// P8 起本函数只承 legacy Open/Close——session-0 Roundtrip 已由分派前置
    /// 入挂起 op 队列，防御臂保留）：一次 RPC 走一段会话——OPEN 建会话 /
    /// CLOSE 先收口在途 op 再挥手弃置；单会话独占（在席再 OPEN → ST_BUSY；
    /// 在席会话已死可接管时由分派臂先 [`Self::retire_dead_sess`] 腾位）。
    /// `owner` 是本次 OPEN 的来料端点：OPEN 成功即 RtPipe 的属主（完成项
    /// `src` 的来源），调用方同步记 `sess0_owner`。返回 (st, data_len)——
    /// data 在 rt 前缀（服务端真实收到的回显字节，对拍归 client）。段③ 起
    /// 会话族（Listen/Accept/Poll）由分派前置拦截。
    fn tcp_op(&mut self, req: ndp::TcpSReq<'_>, owner: EpId) -> (u8, usize) {
        use ndp::TcpSReq as R;
        match req {
            R::Open { port } => {
                if self.sess.is_some() {
                    return (ndp::ST_BUSY, 0); // 单会话独占（草案 §8 文档化语义）——可接管的死会话已由分派臂 retire，在席必是活会话
                }
                // 在临时端口区间 [48081..=65535] 内回绕（绝不分配端口 0 或特权端口），
                // 并避开 `self.table` 已绑定的在用端口。
                let mut sport = 48081u16;
                for _ in 0..17455u16 {
                    let cur = TCP_SPORT_NEXT.fetch_add(1, Ordering::Relaxed);
                    let cand = 48081u16.wrapping_add(cur.wrapping_sub(48081) % (65535 - 48081 + 1));
                    if !self.table.has_local_port(cand) {
                        sport = cand;
                        break;
                    }
                }
                match tcp::Sess::connect(
                    self.d, self.regs, self.mac, self.gw_mac, self.table, sport, port,
                    now() + TCPS_OPEN_CAP_NS,
                ) {
                    Some(s) => {
                        // 新会话起点：挂起 op 队列/完成队列清场（旧会话残留
                        // 只属旧 incarnation——新 op 从新 seq 配对），属主改记
                        // 本次 OPEN 的来料端点。
                        tcp::rtpipe().reset(owner);
                        self.sess = Some(s);
                        (ndp::ST_OK, 0)
                    }
                    None => (ndp::ST_TIMEOUT, 0), // 握手帽到/RST/重传到帽——会话不成立无残留
                }
            }
            R::Roundtrip { data } => {
                // 防御臂（分派已前置挂起 op 队列——到达即分派面漂移）：
                // 阻塞面保语义。
                let s2 = match self.sess.as_mut() {
                    Some(s) => s,
                    None => return (ndp::ST_BAD, 0),
                };
                match s2.roundtrip(
                    self.d, self.regs, self.mac, self.gw_mac, self.table, data, self.rt,
                    now() + TCPS_RT_CAP_NS,
                ) {
                    tcp::RtRes::Ok(n) => (ndp::ST_OK, n),
                    tcp::RtRes::Timeout => (ndp::ST_TIMEOUT, 0),
                    tcp::RtRes::Bad => (ndp::ST_BAD, 0),
                }
            }
            R::Close => {
                if self.sess.is_none() {
                    return (ndp::ST_BAD, 0);
                }
                // 四刀 P8：先收口在途 op（帽内泵到挂起队列清空——迟到 echo 流
                // 位对齐、环腾空）再 shutdown——FIN 排队零改动。收集期完成的
                // op 应答留在完成队列（循环头 drain 后于本 CLOSE 应答到达——
                // seq 配对下次序无约束）。
                //
                // 睡步：泵一步没消费到帧（按 recv_frame 返 Some 计）就睡一步再
                // 泵，步长自 POLL_STEP_NS 起每步翻倍、COLLECT_NAP_CAP_NS 为帽；
                // 消费到帧则不睡且步长复位。取代原热自旋（每圈两个 VMO SVC 加
                // 钟读空转到挂起队列清空或 60s 帽到）。berry_thread_sleep 对
                // 已过的 deadline 返 0，非 0 只可能是时钟面断链——同 now()
                // 口径 trap。
                let collect_cap = now() + TCPS_CLOSE_CAP_NS;
                let mut nap_ns = POLL_STEP_NS;
                while tcp::rtpipe().has_ops() && now() < collect_cap {
                    if tcp::pump_serve(self.d, self.regs, self.mac, self.gw_mac, self.table, &mut self.sess, self.rt) {
                        nap_ns = POLL_STEP_NS;
                        continue;
                    }
                    if berry_thread_sleep(now() + nap_ns) != 0 {
                        trap();
                    }
                    nap_ns = (nap_ns * 2).min(COLLECT_NAP_CAP_NS);
                }
                let mut s2 = match self.sess.take() {
                    Some(s) => s,
                    None => return (ndp::ST_BAD, 0),
                };
                tcp::rtpipe().reset_ops();
                // take() = 无论成败会话弃置（内存态，无设备面残留——Sess 无 Drop
                // 面，conn 纯内存几何；对端超时自收）。
                if s2.shutdown(self.d, self.regs, self.mac, self.gw_mac, self.table, now() + TCPS_CLOSE_CAP_NS) {
                    (ndp::ST_OK, 0)
                } else {
                    (ndp::ST_TIMEOUT, 0) // 挥手帽到——本地已弃置
                }
            }
            // 会话族（Listen/Accept/Poll）由分派前置拦截——走不到本臂；
            // 穷尽性防御（编译器保 match 全覆盖，到达即形域外）。
            _ => (ndp::ST_BAD, 0),
        }
    }
}

/// 有界发送的结果。
#[derive(Clone, Copy, PartialEq, Eq)]
enum SendRes {
    /// 发出。
    Sent,
    /// 弃置：到帽仍满，或满队时探得对端属主已死。
    Dropped,
    /// 弃置：发送被判对端端点 DEAD（[`classify_send`] 的 PeerGone——外部引用
    /// 已归零，无人能再收）。不是链断：共享端与私有端同律，不自陷。
    PeerGone,
    /// 发送返 BUSY 与对端 DEAD 之外的错码（句柄坏 / 缺 SEND 权）。
    Dead,
}

/// 应答的对端——决定满队等待帽与出错处置。
#[derive(Clone, Copy)]
enum Peer {
    /// 共享匿名端（legacy 应答队列）：帽 [`REPLY_WAIT_NS`]，
    /// 非 EBUSY 错 = 链断 trap。
    Shared,
    /// 登记端点：帽 [`EP_REPLY_WAIT_NS`]，满队先探属主；非 EBUSY 错降为
    /// 弃置（属主刚被回收时句柄已关——现形若 trap 即杀死 vnet，服务端报
    /// 告 S11）；到帽置该端点积压旗。
    Ep(EpId),
    /// ATTACH 随行送来、尚未（或刚）入表的私有端：帽同登记端点；`proc`
    /// 是探活用的属主句柄（0 = 不探——验形未过时的应答）。
    Adopt { proc: Handle },
}

/// 有界发送核（vnet 内 `berry_channel_send` 的唯一调用点——serve 分派尾、
/// 完成队列 drain、ATTACH 应答、[`serve_nodev`] 全部经此）：满队
/// （-EBUSY）时等 WRITABLE 并重试，自首次 EBUSY 起总帽 `wait_ns`；到帽仍
/// 满则弃置本条应答、计数、节流诊断（应答无重发面——被弃应答的发起方按
/// 自己的收侧帽超时）。`peer_dead` 只在满队时问一次：真 = 对端已死即弃、
/// 不空等（私有端规则，裁决单 1a-10；共享端传恒假的闭包——纯计算，零
/// syscall，共享端的调用序列与登记端点接入之前逐调用不变）。发送结果经全仓单源
/// [`classify_send`] 四态判别：0 即 [`SendRes::Sent`]；-EBUSY 走等待环；对端
/// DEAD 即 [`SendRes::PeerGone`]（弃置计数，应答无随行句柄可漏）；其余错码交
/// 调用方处置（[`SendRes::Dead`]）。帽在首次 EBUSY 时才起算：首发即成的热路径（K
/// 窗每 op 一次）零额外钟读、零额外 syscall。
fn send_bounded(h: Handle, rep: &[u8], wait_ns: u64, peer_dead: impl Fn() -> bool) -> SendRes {
    let mut obs = 0u64;
    // 等待截止（None = 尚未遇到满队，帽未起算）。
    let mut cap: Option<u64> = None;
    loop {
        let s = berry_channel_send(h, rep.as_ptr(), rep.len(), core::ptr::null(), 0);
        match classify_send(s) {
            SendOutcome::Queued => return SendRes::Sent,
            // 对端 DEAD（分类单源 `classify_send`；判读序同内核——消息必未入队、
            // 随行句柄未被 take）：无人能再收，应答弃置即返，不自陷——client
            // 先死不杀常驻服务。
            SendOutcome::PeerGone => {
                note_reply_dropped(now());
                return SendRes::PeerGone;
            }
            SendOutcome::Fatal(_) => return SendRes::Dead,
            SendOutcome::Busy => {}
        }
        if peer_dead() {
            note_reply_dropped(now());
            return SendRes::Dropped;
        }
        let t = now();
        let deadline = *cap.get_or_insert_with(|| t + wait_ns);
        if t >= deadline {
            note_reply_dropped(t);
            return SendRes::Dropped;
        }
        // 截止即帽：读者取走一条，对端队列不再满 → WRITABLE 摘起本任务
        // 重试。等待返回值不读——醒因不等于结果，无论何因醒来都回到上面
        // 「重发或弃置」的裁定，不会无界等。
        let _ = berry_object_wait_one(h, SIGNAL_WRITABLE, deadline, &mut obs);
    }
}

/// 记一笔应答弃置：累计数加一；诊断行首笔即打，其后至多每
/// [`REPLY_DROP_LOG_NS`] 一行。
fn note_reply_dropped(t: u64) {
    let total = REPLY_DROPPED.fetch_add(1, Ordering::Relaxed) + 1;
    let last = REPLY_DROP_LOG_AT.load(Ordering::Relaxed);
    if last != 0 && t.saturating_sub(last) < REPLY_DROP_LOG_NS {
        return;
    }
    REPLY_DROP_LOG_AT.store(t, Ordering::Relaxed);
    println!("vnet: reply dropped total={}", total);
}

/// 无 NIC 拓扑的常驻应答环（A2-3）：`find_device` 无 net 槽（MMIO 窗在、
/// netdev 缺席——B4 掉电相拓扑）时 main 转入此处。netd 端已随 env gift[2]
/// 迁入本表、svcmgr 侧 NET_A 已 store——**trap 死 = 消费者空等帽**（bsh
/// EVS LISTEN 10s 超时 bail 断 fat 链、svcmgr DNS/TCP 自验各烧应答帽——
/// A2-3 首跑 B4 掉电相 Boot A 实踩：`FAT ok n=5000` 240s 门 FAIL）。应答
/// 分派：LISTEN/OPEN → 1B [`ndp::ST_NODEV`]（bsh 的拓扑跳过信号——两域
/// 均已收该码，OPEN 域 A3-3 扩面）；ATTACH（恰 1B、随行恰 2）→ 在随行
/// [0] 上答 2B NODEV 控制应答、无共享端应答；RELEASE 与 SYNC → 静默（随
/// 行句柄照常回收，无任何应答）；其余一切 op/垃圾帧 → 1B [`ndp::ST_BAD`]
/// （serve() 未知 op 同款先例——POLL/DRAIN/RT/CLOSE 等会话面域不收 NODEV，
/// 域内 BAD = 消费者既有分诊面零改动）。常驻纪律同 serve()：不退出、client 错误一律应答服务不死、
/// 空队 wait 超时重臂（心跳非死线）；应答发送同走 [`send_bounded`] 有界形
/// （此前是它的逐字复制环——同样无界）。
fn serve_nodev() -> ! {
    let h = gift2_h();
    if h == 0 {
        // gift 缺席 = boot 预拉链断——park 挂起（serve() 同款）。
        berry_libc::park();
    }
    let mut msg = [0u8; 256];
    // 随行收口容量 = CHAN_HND_MAX = 8（serve() 同款满额窗——deviceless 面
    // 同拒多带 trap 面）。
    let mut hs = [0 as Handle; CHAN_HND_MAX];
    loop {
        let mut nb = msg.len();
        let mut nh = hs.len();
        let s = berry_channel_recv(h, msg.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh);
        if s != 0 {
            if s == BERRY_ERR_AGAIN {
                let mut obs = 0u64;
                let _ = berry_object_wait_one(h, SIGNAL_READABLE, now() + SVC_IDLE_NS, &mut obs);
                continue;
            }
            trap(); // 非空队错码 = 链断（serve() 同口径）
        }
        // netd 私有应答通道 1a 的 ATTACH（裁决单 1a-2 的设备缺席相）：不建
        // 端点表，在随行 [0] 上答 2B 的 NODEV 控制应答——私有端规则（随行
        // 送来的端未经验形，非 EBUSY 错降为弃置不 trap；帽取登记端点的
        // 一秒），不落共享队列。两个随行句柄由臂内的关闭助手回收——随后
        // `continue` 回循环头，底部的关闭环对 ATTACH 不可达；本条无共享端
        // 应答。
        if nb == ndp::EP_REQ_LEN && nh == ndp::EP_ATTACH_HANDLES
            && ndp::parse_ep_attach_request(&msg[..nb]).is_some()
        {
            let mut erep = [0u8; ndp::EP_REP_LEN];
            match ndp::encode_ep_reply(&mut erep, ndp::ST_NODEV) {
                Some(rl) => {
                    if send_bounded(hs[0], &erep[..rl], EP_REPLY_WAIT_NS, || false) == SendRes::Dead {
                        note_reply_dropped(now());
                    }
                }
                None => trap(), // NODEV 在 encode_ep_reply 的 st 域内；防御面
            }
            close_trailing(&hs, nh, &[false; CHAN_HND_MAX]);
            continue;
        }
        // RELEASE 与 SYNC 在共享端上一律静默（裁决单 1a-6 / 2a-2，与 serve()
        // 的首部静默臂同口径）：设备缺席相没有登记端点，这两个 op 无从受
        // 理；不答 BAD——随行句柄照常回收，本条无任何应答。
        if nb >= 1 && (msg[0] == ndp::OP_EP_RELEASE || msg[0] == ndp::OP_EP_SYNC) {
            close_trailing(&hs, nh, &[false; CHAN_HND_MAX]);
            continue;
        }
        // 应答定值：恰 LISTEN/OPEN 单形（无随行 handle）→ NODEV（A3-3 扩
        // OPEN：bsh skt client 腿 connect = OP_TCP_OPEN——deviceless 下原落
        // 「其余 → BAD」→ EIO bail 断 fat 链，B4 掉电相 Boot A 240s FAT ok
        // FAIL 实抓；拓扑真值对两个会话创建 op 同码）；其余（含垃圾帧/
        // nb==0/带随行）→ BAD。
        let mut st = if nh == 0 && nb >= 1 && (msg[0] == ndp::OP_TCP_LISTEN || msg[0] == ndp::OP_TCP_OPEN) {
            ndp::ST_NODEV
        } else {
            ndp::ST_BAD
        };
        // 协议无随行面：多带 handle 全部回收（EBUSY 降级 BAD 服务不死——
        // serve() 五清的同义简化：应答本就 1B 定值，无成功值可残留）。
        for i in 0..nh {
            if hs[i] != 0 {
                let s = berry_handle_close(hs[i]);
                if s == BERRY_ERR_BUSY {
                    st = ndp::ST_BAD;
                } else if s != 0 {
                    trap();
                }
            }
        }
        if send_bounded(h, &[st], REPLY_WAIT_NS, || false) == SendRes::Dead {
            trap(); // 共享端非 EBUSY 错 = 链断（serve() 同口径）
        }
    }
}

/// 自陷：读未映射地址 → D-abort(lower) → `user_fault_exit` 只死自己
/// （vprobe/vblk 同款——链断 loud，`NET ok` 缺失 = smoke FAIL 兜底）。
///
/// **整洁面先行**（vblk `CLAIMED_SLOT` / gui-inputd `CLAIMED_REGS` 同款）：
/// 已认领槽（[`CLAIMED_SLOT`]）则先 STATUS=0 复位设备、有界回读，再自陷。
/// trap 只死自己，但 DRIVER_OK 下 rx avail 环挂着指向 DMA VMO 页的缓冲，
/// SLIRP 周期性 IPv6 RA 会不请自来——进程死后内核回收这些帧，设备继续往
/// 已回收帧里 DMA = 静默腐化无关进程（[`reset_device`] 文档点名的同一
/// 形态；服务常驻 `serve() -> !` 没有退出路径，trap 是唯一的死亡面）。
/// 回读帽 = [`TRAP_RESET_SPINS`] 定次自旋（不依赖 clock/sleep——两者可能
/// 正是 trap 成因），未确认不拦死路。认领前触发的 trap 行为不变。
#[cold]
fn trap() -> ! {
    // SAFETY: 单线程进程；CLAIMED_SLOT 认领后恒定——取值（Option<usize>
    // 是 Copy）不取引用。
    let claimed = unsafe { core::ptr::read(core::ptr::addr_of!(CLAIMED_SLOT)) };
    if let Some(slot) = claimed {
        let regs = mmio(slot);
        wr(regs, vio::mmio::STATUS, 0);
        let mut confirmed = false;
        for _ in 0..TRAP_RESET_SPINS {
            if rd(regs, vio::mmio::STATUS) == 0 {
                confirmed = true;
                break;
            }
            core::hint::spin_loop();
        }
        println!(
            "vnet: trap 前 slot {} 复位 STATUS 回读{}",
            slot,
            if confirmed { "确认" } else { "未确认" }
        );
    }
    // SAFETY: 故意触发的未映射读（0x4000_0000 与用户布局无交集——家族惯例值）。
    unsafe { core::ptr::read_volatile(0x4000_0000usize as *const u64) };
    loop {
        core::hint::spin_loop();
    }
}
