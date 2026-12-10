//! # net —— socket ABI 面（A3-1 地基 + A3-2 桩批转真）
//!
//! `docs/事件循环A3设计草案-v1.0.md` §3 的 libc 侧落点：
//! - 字节序四件（htons/ntohs/htonl/ntohl——sockaddr_in 构造消费面）；
//! - sockaddr/addrinfo ABI `#[repr(C)]` + offset_of 全字段编译期钉板
//!   （C-2a Stat 布局案同族执法：「同尺寸不同字段序 = 最阴的静默错」；
//!   布局对源 = libc crate linux_like 非 android 分支——addrinfo 的
//!   ai_addr 紧随 ai_addrlen（glibc 序，musl 同；hermit 是 canonname
//!   先行的异序反例，不可跨 OS 平移））；
//! - socket fd 表宿主（`SOCKETS` static = berry-fsclient `SocketTable`，
//!   fd 15..=22 段）+ fcntl F_GETFL/F_SETFL 旗投影（stubs.rs fcntl 的
//!   socket 腿消费）；
//! - **A3-2 桩批转真**：socket/connect/bind/listen/accept(+4)/send/recv/
//!   setsockopt/getsockopt 真身（RPC 底座 = bsh netd_rpc 移植——严格
//!   串行、超时不重发、共享端 = crt0 GIFT_H[4]）；
//! - **端点登记（私有应答通道 1b/2a）**：进程首个 netd RPC 入口经
//!   [`netd_ep`] 取端点——向共享端发 ATTACH 登记一个私有端点，登记
//!   成功后本进程的 RPC 走私有客户端端（应答发来料端点，别的进程读不
//!   走）；建制失败累计、登记帽到、ATTACH 被拒（BAD、FULL、NODEV）或 RPC
//!   连续放弃则入回退态走共享端（即此前行为）。登记状态机纯逻辑在 berry-fsclient `AttachFsm`。
//!   Private 态下一次 RPC 放弃即欠下一道 SYNC 栅栏：欠账清掉之前，每次
//!   RPC 入口先在该 RPC 自己的帽内等到栅栏应答才发请求（[`netd_gate`]），
//!   等不到这一次就不发——放弃的那条 RPC 的陈应答不会被下一条捡到。
//! - getaddrinfo/freeaddrinfo 真实现（IP 字面量快路 + **DNS 慢路**
//!   （A4-2）：miss → 预检本地拒 → netd `OP_DNS_QUERY` RPC → 错码
//!   全表（ST_TIMEOUT → EAI_AGAIN）；netd gift 缺席 = 静默门
//!   EAI_NONAME——拓扑降级同 evs/skt）。
//!
//! ## v1 语义裁定（A3-2 实录，wire 实读定形）
//!
//! - **协议无出站地址域**：OP_TCP_OPEN 只携 port，vnet 段构造 dst=GW_IP
//!   （10.0.2.2）钉死——connect 只认网关地址（其余 ENETUNREACH 诚实拒，
//!   不静默连到别处）；bind/listen 的本地地址同理忽略（单网卡单址）。
//! - **无命名出站连接**：「Open 携 sid = 形域外」（vnet serve 域执法）
//!   ——connect 走 legacy session-0（vnet `sess` 单例，**系统同时至多一个
//!   客户端会话**，二连由 vnet ST_BUSY → EBUSY 收口：会话位被占，
//!   不是链断；在席会话可接管（Closed / CloseWait）时 vnet 先腾位，
//!   不答 BUSY；libc 侧有界重试至多 3 次、间隔 1s 后把 EBUSY 交给调用
//!   方）。session-0 无 POLL/DRAIN 面：
//!   客户端收 = legacy RT 应答随行回显入槽缓冲（`RESIDUE`），recv 缓冲
//!   空时恒 EAGAIN（独立阻塞收留 v2 协议）；「每写必回等长应答」对端
//!   （echo/回显族）上 POSIX 写读流同构可用。
//! - **服务端会话（listen/accept 产出的 dsid）**：send = 命名 RT 纯发送
//!   臂（A3-1 案②裁定）、recv = DRAIN-first 收割 + POLL 冷节拍/EOF 面
//!   （A' 案，e 门解锁——RPC 热路径去 POLL：数据在途时单 recv 纯 DRAIN
//!   循环「填满用户缓冲或抽干会话缓冲」，零收成才发一次 POLL 查旗，
//!   阻塞冷节拍 1s（bsh evs 同款））；CLOSED 旗 = 可读余量 + EOF 收口、
//!   NOSESSION = 会话已收口（recv 返 0 = POSIX EOF）。
//! - **VMO 大块通道形**（NET 大块刀·三轨统一契约，2026-11-19）：进程级
//!   单例收割 VMO（2048B，create 即 commit）+ 每进程一次全局探针（探针 =
//!   首个 VMO 形 op 的应答形本身：3B/4B 新形 ↔ 旧 netd 拒形（DNS 形 5B/
//!   nodev 1B ST_BAD）→ 永久回退 legacy inline）。Server 臂 send 大块
//!   （>250）走 `OP_TCP_RT_VMO`（op10：本体预填 + duplicate 别名随行，
//!   应答 4B `[st][dlen][seq]` dlen/seq 回显配对——单片 2048 = 8×legacy）；
//!   大缓冲 recv（余量+槽 ≥2048 的「无弃字节」容量门）走
//!   `OP_TCP_DRAIN_VMO`（op9：别名随行，应答 3B `[st][dlen]`，数据经
//!   本体回搬——单割幅 250→2048）；≤250 小载荷/小缓冲/旧 netd 恒 legacy
//!   inline 旧形（小载荷不付 VMO 税）。
//! - send 恒 RPC 至应答（v1 无「仅入队」语义——O_NONBLOCK 对 send 不
//!   分岔，A3-1 残留条目同源文档化）；四刀起 Client 臂升级 **K 窗流水线**
//!   （`TCP_PIPE_K`=3：K 个 RT op 在途、应答按尾随 seq 配对收割、陈值
//!   弃、BUSY 同 seq 退避重发——八 op 对外语义零漂移，纯实现面；DNS/
//!   慢 op/Server 臂保持严格串行 v1 形）；connect 恒阻塞至握手帽（无
//!   EINPROGRESS 谎报面）。私有端点上一窗一批至多 K 条；回退态的共享端
//!   一批一条（不一次吃走邻居的应答）。
//!
//! ## 应答归属（私有应答通道 1b 之后的边界）
//!
//! 共享 netd 应答队列是多读者单队列、应答无关联号、唤醒广播。登记端点
//! 之间这条债已闭合：登记成功的进程只在私有端点上收自己的应答，RPC
//! 放弃后的陈应答由 SYNC 栅栏（[`netd_ep_sync`]）挡在下一条 RPC 之前。
//! 回退态（`AttachState::Shared`——建制失败累计、登记帽到、ATTACH 被拒、
//! RPC 连续放弃）与旧二进制如旧：仍走共享端，同形陈应答不可辨、邻居应答互劫、
//! 弃置越界即 EIO。
//!
//! 本模块无 host 测试（berry-tls 先例：libc 同名符号在 host 测试二进制
//! 对 libSystem 符号插入劫自旋——test-host recipe 注释）；纯函数面
//! （错码映射/revents 映射/容量钉板/端点登记状态机）在 berry-fsclient，
//! 钉板全走编译期 const assert + fsclient host 测双执法。

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::{c_char, c_int, c_void, ssize_t};
use berry_fsclient::{
    poll_revents, sock_domain_err, sock_rpc_errno, dns_name_ok, dns_rpc_eai, dns_cap_covers_svc,
    DNS_CLIENT_CAP_NS, ATTACH_REG_CAP_NS, ATTACH_RPC_TIMEOUT_MAX, ATTACH_SETUP_FAIL_MAX,
    ATTACH_SYNC_CAP_NS, EpollCtlErr,
    EpollTable, SockDomErr, SockEntry, SockKind, SockOp, SocketTable, AF_INET, EPOLLERR, EPOLLHUP,
    EPOLL_CTL_DEL, EPOLL_FD_BASE, EPOLL_FD_MAX, IPPROTO_TCP, POLLERR, POLLHUP, POLLIN, POLLOUT,
    SOCK_FD_BASE, SOCK_FD_MAX, SOCK_STREAM, parse_ipv4, EADDRINUSE, EAGAIN, EAI_AGAIN, EAI_NONAME,
    EBUSY, EIO, EINVAL, ENODEV, EPIPE, ETIMEDOUT,
    AttachDiag, AttachEvent, AttachFsm, AttachState,
};
use berry_netdproto as ndp;
use berry_sys::{
    berry_channel_create, berry_channel_recv, berry_channel_recv_n, berry_channel_send,
    berry_clock_read, berry_handle_close, berry_handle_duplicate, berry_object_wait_one,
    berry_thread_sleep, berry_vmo_commit, berry_vmo_create, berry_vmo_read, berry_vmo_write,
    BERRY_ERR_AGAIN, BERRY_ERR_BUSY, CLOCK_MONOTONIC, Handle, RIGHT_READ, RIGHT_TRANSFER,
    RIGHT_WRITE, SIGNAL_READABLE, SIGNAL_WRITABLE, RecvNSlot, RECV_N_HANDLES_MAX, RECV_N_MAX,
    RECV_N_PAYLOAD_LEN, RECV_N_SLOT_STRIDE,
};

// —— 字节序四件（`arpa/inet.h`；小端 AArch64 上 to_be/from_be = 字节
//    交换——核心一行族，`rotate` 非必需）——

#[no_mangle]
pub extern "C" fn htons(v: u16) -> u16 {
    v.to_be()
}

#[no_mangle]
pub extern "C" fn ntohs(v: u16) -> u16 {
    u16::from_be(v)
}

#[no_mangle]
pub extern "C" fn htonl(v: u32) -> u32 {
    v.to_be()
}

#[no_mangle]
pub extern "C" fn ntohl(v: u32) -> u32 {
    u32::from_be(v)
}

// —— sockaddr ABI（musl aarch64 asm-generic 口径，草案 §3.4）——

pub type sa_family_t = u16;
pub type in_port_t = u16;
pub type in_addr_t = u32;

/// IPv4 套接字地址（16B）：sin_port/sin_addr 网络序（BE——构造经
/// htons/htonl），sin_zero 恒零。
#[repr(C)]
pub struct SockAddrIn {
    pub sin_family: sa_family_t,
    pub sin_port: in_port_t,
    pub sin_addr: in_addr_t,
    pub sin_zero: [u8; 8],
}

/// 通用套接字地址（16B：family + 14B 数据区）。
#[repr(C)]
pub struct SockAddr {
    pub sa_family: sa_family_t,
    pub sa_data: [u8; 14],
}

/// `sockaddr_storage`（128B、8 对齐——POSIX「装下任意 sockaddr」的通用
/// 槽；A3-2 钉板：accept/connect 出参族的调用方缓冲形态）。零消费面时
/// 不长第二套（A3-1 纪律）——出参面真消费的正是本刀。
#[repr(C, align(8))]
pub struct SockAddrStorage {
    pub ss_family: sa_family_t,
    pub __data: [u8; 126],
}

/// getaddrinfo 结果链节点（48B；libc crate linux_like 字段序：ai_addrlen
/// u32 + 4B 自然填充 → ai_addr@24。std（musl 预编译）经 libc crate 绑定
/// 读 ai_addr/ai_next——布局错位 = 调用方读野指针，编译期钉死）。
#[repr(C)]
pub struct AddrInfo {
    pub ai_flags: c_int,
    pub ai_family: c_int,
    pub ai_socktype: c_int,
    pub ai_protocol: c_int,
    pub ai_addrlen: u32,
    /// 显式填充（repr(C) 自然填充的具名化——加字段时错位炸得更响）。
    pub __pad: u32,
    pub ai_addr: *mut SockAddr,
    pub ai_canonname: *mut c_char,
    pub ai_next: *mut AddrInfo,
}

// 布局钉板（fs.rs Stat 全字段钉板同族；相邻同型对 ai_family↔ai_socktype
// ↔ai_protocol、ai_addr↔ai_canonname↔ai_next 全在覆盖内）。
const _: () = {
    use core::mem::{offset_of, size_of};
    assert!(size_of::<SockAddrIn>() == 16);
    assert!(offset_of!(SockAddrIn, sin_family) == 0);
    assert!(offset_of!(SockAddrIn, sin_port) == 2);
    assert!(offset_of!(SockAddrIn, sin_addr) == 4);
    assert!(offset_of!(SockAddrIn, sin_zero) == 8);
    assert!(size_of::<SockAddr>() == 16);
    assert!(offset_of!(SockAddr, sa_family) == 0);
    assert!(size_of::<SockAddrStorage>() == 128);
    assert!(offset_of!(SockAddrStorage, ss_family) == 0);
    assert!(size_of::<AddrInfo>() == 48);
    assert!(offset_of!(AddrInfo, ai_flags) == 0);
    assert!(offset_of!(AddrInfo, ai_family) == 4);
    assert!(offset_of!(AddrInfo, ai_socktype) == 8);
    assert!(offset_of!(AddrInfo, ai_protocol) == 12);
    assert!(offset_of!(AddrInfo, ai_addrlen) == 16);
    assert!(offset_of!(AddrInfo, ai_addr) == 24);
    assert!(offset_of!(AddrInfo, ai_canonname) == 32);
    assert!(offset_of!(AddrInfo, ai_next) == 40);
};

// errno 单源对拍（fsclient 映射面用 i32 立值、libc lib.rs 同名 c_int
// ——两侧任一漂移编译期炸响；O_NONBLOCK 单源纪律的镜像面）。
const _: () = {
    assert!(EIO == crate::EIO as i32);
    assert!(EAGAIN == crate::EAGAIN as i32);
    assert!(EINVAL == crate::EINVAL as i32);
    assert!(EPIPE == crate::EPIPE as i32);
    assert!(ENODEV == crate::ENODEV as i32);
    assert!(EADDRINUSE == crate::EADDRINUSE as i32);
    assert!(ETIMEDOUT == crate::ETIMEDOUT as i32);
    assert!(EBUSY == crate::EBUSY as i32);
    // EAI 面（A4-2 DNS 档映射锚——getaddrinfo 直接返回码，非 errno）。
    assert!(EAI_NONAME == crate::EAI_NONAME as i32);
    assert!(EAI_AGAIN == crate::EAI_AGAIN as i32);
};

/// `SockDomErr` → errno（A3-1 立常量时的挂账映射面，本刀消费）。
fn dom_errno(e: SockDomErr) -> c_int {
    match e {
        SockDomErr::Af => crate::EAFNOSUPPORT,
        SockDomErr::Type => crate::ESOCKTNOSUPPORT,
        SockDomErr::Proto => crate::EPROTONOSUPPORT,
    }
}

// —— RPC 底座（bsh netd_rpc 移植，A2-3；语义逐字保真）——

/// SLIRP 网关（v1 唯一可达对端——host 序 10.0.2.2；vnet 段构造
/// dst=GW_IP 钉死、OP_TCP_OPEN 无地址域）。
const GW_ADDR_HOST: u32 = 0x0A00_0202;

/// 快 op 收侧帽（LISTEN/ACCEPT/POLL/DRAIN——bsh netd_rpc 同口径 10s）。
const CAP_FAST_NS: u64 = 10_000_000_000;
/// 慢 op 收侧帽（OPEN/RT/CLOSE——vnet 内帽 RT 60s、OPEN 20s，对 60s 档余量
/// 30s（S-2b §5.4 整族 ×2）：「服务慢 ≠ 服务死」，P6 A-6 纪律）。例外是
/// legacy CLOSE：vnet 侧是收口环 60s 加 shutdown 60s 两段，最坏 120s，长于
/// 本帽——close() 在 90s 处带着放弃返回，会话由 vnet 在其后收掉；Private
/// 态下这次放弃欠一道栅栏，其后的 RPC 在入口闸里等到 vnet 答出 SYNC 才发
/// （SYNC 排在 CLOSE 之后）。svcmgr 自验的 CLOSE 帽是 150s（其
/// `TCPS_CLOSE_CAP` 头注）。
const CAP_SLOW_NS: u64 = 90_000_000_000;
/// 两帽的 fsclient 镜像（私有应答通道 1b/2a）：登记帽取 CAP_SLOW 同值、
/// SYNC 栅栏帽取 CAP_FAST 同值——裁决单定值，状态机 crate 立值、本侧
/// const assert 双执法（DNS_CLIENT_CAP_NS 同款纪律：两处任一漂移编译期
/// 炸响）。
const _: () = assert!(ATTACH_REG_CAP_NS == CAP_SLOW_NS);
const _: () = assert!(ATTACH_SYNC_CAP_NS == CAP_FAST_NS);
/// DNS 慢路收侧帽不取 CAP_FAST（10s < vnet DNS_CAP_NS 20s 服务帽——
/// 「服务帽 < client 帽」A-8c 纪律在 libc 第二客户端面漏接线），单源
/// fsclient [`DNS_CLIENT_CAP_NS`]；本侧 const assert 双执法镜像关系。
const _: () = assert!(dns_cap_covers_svc(DNS_CLIENT_CAP_NS));
/// 阻塞循环轮询节拍（accept-wait/data-wait——bsh evs 1s 同款；connect 的
/// EBUSY 重试间隔同此节拍）。
const POLL_TICK_NS: u64 = 1_000_000_000;

/// connect 得 EBUSY 的有界重试次数（私有应答通道 1b-5）：至多 3 次——
/// vnet 对在席且不可接管的会话答 ST_BUSY，等的是在席连接自己收口；重试
/// 尽仍忙即把 EBUSY 交给调用方。
const CONNECT_EBUSY_RETRIES: u32 = 3;

/// Client 臂 BUSY 全局帽（F87 liveness 收口）：单 op 自首次 ST_BUSY 起持续
/// 背压超此时长 → bail EIO。对齐 vnet 侧 op 帽 TCPS_RT_CAP_NS=60s 的语义
/// ——服务端 60s 内必给终局（OK/TIMEOUT），持续 BUSY 超窗 = ops 环占死/
/// 对抗背压迫使客户端弃写（此前无帽形：退避 1s 重发无限循环，send 永不返）。
const BUSY_CAP_NS: u64 = 60_000_000_000;

fn now() -> u64 {
    let mut t = 0u64;
    // 失败 t=0 → 帽值退化为「now+帽」下界，无害。
    berry_clock_read(CLOCK_MONOTONIC, &mut t);
    t
}

/// 阻塞循环的 1s 节拍睡（berry_thread_sleep 绝对时刻帽——park() 同底座；
/// bsh sleep_ms 的 Event-帽形态在 libc 侧无事件资产，线程睡眠直取）。
fn sleep_tick() {
    let mut t = 0u64;
    berry_clock_read(CLOCK_MONOTONIC, &mut t);
    if t != 0 {
        berry_thread_sleep(t + POLL_TICK_NS);
    }
}

/// 外来应答弃置界（五刀①）：单发壳/K 窗收割弹出的消息若非本请求形状
/// （他请求的迟到应答——共享 netd 通道 wave10/14 已知债的活性面，
/// 2026-11-17 复现靴活体实证），弃置续收而非立即 EIO——帽内至多
/// [`FOREIGN_DROP_MAX`] 条，超出 = 真病面（洪泛/协议破缺）loud 返 None。
/// 弃置即消费：被弃应答出通道（对后续消费者的毒化面顺带清偿一条）。
/// 私有应答通道 1b 起登记端点之间这条债已闭合（模块头注「应答归属」）：
/// 回退态的共享端如旧，私有端点上本界只兜协议破缺洪泛。
const FOREIGN_DROP_MAX: usize = 16;

// —— 端点登记（私有应答通道 1b/2a）——
//
// io::netd_h() 是共享端（NET_A 的 dup）：全系统同一条请求队列、同一条应答
// 队列。登记把本进程的应答引到一条私有通道上——ATTACH 在共享端受理、
// 应答发在随行的私有通道上，此后请求自私有端发、应答回它（应答发来料
// 端点是 netdproto 端点控制面的恒等式，ATTACH 是唯一例外）。端点选择与
// 建制都在 RPC 入口做（[`netd_ep`]），没有后台登记：进程不发 netd RPC 就
// 不登记。状态机与两条上限的语义见 fsclient `AttachFsm` 头注。

/// 端点快照（1b-3）：一条 RPC 在壳入口取一次，发出相与收割相同用。两相
/// 各自取句柄会在登记决出的瞬间落在不同端点上（请求发共享端、应答等私
/// 有端）。`h` = 该用的 netd 句柄（0 = 无 netd gift）；`private` = 私有端
/// 点（K 窗批收上界与放弃后的 SYNC 栅栏按它分岔）。
#[derive(Clone, Copy)]
struct NetdEp {
    h: Handle,
    private: bool,
}

/// 登记状态机字（fsclient `AttachFsm` 的 u32 压形；0 = Unregistered 零
/// 计数——零初始化的静态量即初值）。AtomicU32 而非 static mut：读写走安全
/// 原子操作。单线程 ABI 口径同 SOCKETS（lib.rs ABI 口径——socket 面整体
/// 非线程安全），Relaxed 序即足。
static ATTACH: AtomicU32 = AtomicU32::new(0);

/// 私有端点的客户端端（0 = 未建出），Private 态下 RPC 的句柄。**ATTACH
/// 一经发出永不关闭**：vnet 的端点槽要到属主 TERMINATED 才回收——活着时裸关
/// 只丢自己这一侧，槽照旧占位（vnet 服务端仍持它那一端的引用，通道对不拆
/// 环；内核的发送面对端 DEAD 即答 -EBADSTATE，vnet 的迟到应答由此被判
/// PeerGone 静默弃置，不堆进死队列）。登记帽到后它也留着：vnet 可能迟到登记
/// 成功，只是本进程不再使用。
static EP_CLI: AtomicU32 = AtomicU32::new(0);

fn attach_load() -> AttachFsm {
    AttachFsm::from_u32(ATTACH.load(Ordering::Relaxed))
}

/// 状态机推进一步并写回（字未变不写）；入回退态的诊断在此打（经
/// io::console_write——回退后本进程重新与旧客户端共读共享应答队列，必须
/// 可见）。`st` = ReplyBad 的应答码（其余事件无码，传 0）。返回新状态机。
fn attach_step(ev: AttachEvent, st: u8) -> AttachFsm {
    let (next, diag) = attach_advance(ev);
    if let Some(d) = diag {
        attach_diag(d, st);
    }
    next
}

/// 状态机推进一步并写回（字未变不写），返回（新状态机，入回退态的诊断
/// 档）——诊断打不打由调用方定（不打的那一处见 [`netd_attach`]）。
fn attach_advance(ev: AttachEvent) -> (AttachFsm, Option<AttachDiag>) {
    let fsm = attach_load();
    let (next, diag) = fsm.step(ev);
    if next != fsm {
        ATTACH.store(next.to_u32(), Ordering::Relaxed);
    }
    (next, diag)
}

/// 入回退态的诊断行（loud，整行一条消息——多进程共写 console，分段发会
/// 被邻进程的输出插行）。`st` 仅 ReplyBad 用：BAD = 验形不过、FULL = 端点
/// 表满（NODEV 一档不打，见 [`netd_attach`]）。
fn attach_diag(d: AttachDiag, st: u8) {
    let mut line = [0u8; 80];
    let mut n = 0usize;
    let mut num = [0u8; 24];
    // 追加一段（越界截断——行短，恒不触发）。
    fn put(line: &mut [u8], n: &mut usize, s: &[u8]) {
        let c = s.len().min(line.len() - *n);
        line[*n..*n + c].copy_from_slice(&s[..c]);
        *n += c;
    }
    put(&mut line, &mut n, b"libc: netd attach: ");
    match d {
        AttachDiag::ReplyBad => {
            put(&mut line, &mut n, b"refused st=");
            put(&mut line, &mut n, crate::vprintf::utoa_dec(u64::from(st), &mut num));
        }
        AttachDiag::RegTimeout => put(&mut line, &mut n, b"no reply before register cap"),
        AttachDiag::SetupGiveUp => {
            put(&mut line, &mut n, b"setup failed x");
            put(
                &mut line,
                &mut n,
                crate::vprintf::utoa_dec(u64::from(ATTACH_SETUP_FAIL_MAX), &mut num),
            );
        }
        AttachDiag::RpcTimeoutGiveUp => {
            put(&mut line, &mut n, b"rpcs abandoned x");
            put(
                &mut line,
                &mut n,
                crate::vprintf::utoa_dec(u64::from(ATTACH_RPC_TIMEOUT_MAX), &mut num),
            );
        }
    }
    put(&mut line, &mut n, b", using shared endpoint\n");
    crate::io::console_write(&line[..n]);
}

/// 本进程该用的 netd 端点（公开面 [`netd_cli_h`] 的取值体）：无 netd gift →
/// 句柄 0；回退态 → 共享端；Private → 私有客户端端；Unregistered → 就地
/// 登记（阻塞至 ATTACH 应答或登记帽）后按结局定。只许从 netd RPC 路径
/// 到达——同槽多产面见 [`netd_cli_h`] 注。
fn netd_ep() -> NetdEp {
    let shared = crate::io::netd_h();
    if shared == 0 {
        return NetdEp { h: 0, private: false };
    }
    let shared_ep = NetdEp { h: shared, private: false };
    match attach_load().state() {
        AttachState::Shared => shared_ep,
        AttachState::Private => NetdEp {
            h: EP_CLI.load(Ordering::Relaxed),
            private: true,
        },
        AttachState::Unregistered => netd_attach(shared),
        // 登记在 RPC 入口同步完成，别的入口不该见到在途态——见到即上次
        // 登记没有收尾、私有端不可信：按登记帽到处理入回退态（loud）。
        AttachState::Pending => {
            attach_step(AttachEvent::RegTimeout, 0);
            shared_ep
        }
    }
}

/// netd 端点句柄（io.rs 同名转发——bsh 的 EVS 自验取句柄处）：0 = 无
/// netd gift（EFI/裸/无盘拓扑）；否则登记已决出——Private 返私有客户端
/// 端，回退态返共享端。**只能从 netd RPC 路径调**：`GIFT_H[4]` 是同槽多
/// 产面（对 guifbd/gui-wmd/berry-launcher 是别的通道端，io.rs 注），非
/// socket 程序调它会把 ATTACH 发进 present/app 通道。
pub fn netd_cli_h() -> u32 {
    let ep = netd_ep();
    // 裸收发方（bsh 的 EVS 自验）在这里过闸：它取队里第一条消息就按自己的
    // 应答解析，不按形状弃置外来消息——欠着栅栏时先在栅栏帽内等栅栏应答。
    // 等不到照给句柄（裸方没有「放弃」可走），欠账留给下一次 RPC。
    if attach_load().sync_owed() && ep_sync_wait(ep.h, now() + ATTACH_SYNC_CAP_NS) {
        attach_step(AttachEvent::SyncSeen, 0);
    }
    ep.h
}

/// ATTACH 一轮的结局。
enum AttachTry {
    /// 收到控制应答：st 取 OK/BAD/FULL/NODEV（`parse_ep_reply` 的域内值）。
    Reply(u8),
    /// ATTACH 已发出而登记帽内无应答（或私有端链断）。
    NoReply,
}

/// 就地登记（Unregistered 态的 RPC 入口）：建对 → dup 属主 Process 句柄 →
/// 向共享端发 ATTACH → 只在私有端等应答至登记帽。结局落状态机：OK →
/// Private；BAD/FULL → Shared（诊断随行打码值）；NODEV → Shared（不打诊
/// 断——设备缺席相是设计内的跳过信号，见臂注）；登记帽到 → Shared
/// （loud——混版本镜像的信号）；建制失败（请求确未发出，本地句柄已收
/// 口）→ [`AttachEvent::SetupFail`]（累计上限归状态机）。ATTACH 发出之前
/// 的失败关闭全部本地句柄：此时 vnet 手里没有该端点的任何句柄，不存在
/// 「槽保持 Live」面（[`EP_CLI`] 注的「永不关闭」自发出起算）。
fn netd_attach(shared: Handle) -> NetdEp {
    let shared_ep = NetdEp { h: shared, private: false };
    // 结构上「有 netd gift 必有自身 Process 句柄」（berry-exec 把自描述对
    // 与 extras 装在同一个条件块里）——为 0 即无法登记。gift 是进程级不变
    // 事实，每次判定同值，不入状态机：直接按回退态走共享端，无诊断。
    if crate::io::self_proc_h() == 0 {
        return shared_ep;
    }
    attach_step(AttachEvent::Start, 0);
    match netd_attach_try(shared) {
        Ok(AttachTry::Reply(ndp::ST_OK)) => {
            attach_step(AttachEvent::ReplyOk, 0);
            NetdEp {
                h: EP_CLI.load(Ordering::Relaxed),
                private: true,
            }
        }
        Ok(AttachTry::Reply(ndp::ST_NODEV)) => {
            // 设备缺席相（vnet 无 NIC 拓扑、serve_nodev 应答）是设计内的跳
            // 过信号：该拓扑里每个发 netd RPC 的进程都会走到这里，不是混
            // 版本镜像或配置错——入 Shared 不打诊断（状态机照走 ReplyBad，
            // 它返的诊断档在此不下发）。
            attach_advance(AttachEvent::ReplyBad);
            shared_ep
        }
        Ok(AttachTry::Reply(st)) => {
            attach_step(AttachEvent::ReplyBad, st);
            shared_ep
        }
        Ok(AttachTry::NoReply) => {
            attach_step(AttachEvent::RegTimeout, 0);
            shared_ep
        }
        Err(()) => {
            attach_step(AttachEvent::SetupFail, 0);
            shared_ep
        }
    }
}

/// ATTACH 的建制与收发。Err = 建制失败（请求确未发出，本地句柄已全部收
/// 口）。收发缓冲全用栈：demand 装载进程的 .bss 页不暖会让首个 RPC 起全
/// 败且无诊断（HARVEST_SLOTS 注同坑），本面不落静态缓冲。
fn netd_attach_try(shared: Handle) -> Result<AttachTry, ()> {
    // 建对：out0 留作客户端端、out1 随行给 vnet（fs_client/net_b 先例——
    // 对的 out1 侧是服务端端）。失败不 trap（1b-6）：-ENOMEM = per-Process
    // 通道端点帽 64 或内核堆枯竭，退回共享端；出参先置 0 的种子约定——
    // 失败即无句柄可漏。
    let mut cli: Handle = 0;
    let mut srv: Handle = 0;
    if berry_channel_create(0, &mut cli, &mut srv) != 0 {
        return Err(());
    }
    // 属主 Process 句柄：TRANSFER-only dup——vnet 只等它的 TERMINATED 与探
    // 退出码，不能 terminate 也不能再 dup（最小权利）。
    let mut proc: Handle = 0;
    if berry_handle_duplicate(crate::io::self_proc_h(), RIGHT_TRANSFER, &mut proc) != 0 {
        attach_drop(&[srv, cli]);
        return Err(());
    }
    // ATTACH：恰 1B、随行恰 2 句柄（[0] 私有通道的服务端端、[1] 属主
    // Process 句柄）。满队 -EBUSY 等 WRITABLE 重试（CAP_FAST 总帽）。发送
    // 失败两句柄仍在手（满检与随行预检都先于 take）——连同客户端端收口。
    const _: () = assert!(ndp::EP_REQ_LEN == 1 && ndp::EP_ATTACH_HANDLES == 2);
    let req = [ndp::OP_EP_ATTACH];
    let hs = [srv, proc];
    let send_dl = now() + CAP_FAST_NS;
    loop {
        let s = berry_channel_send(shared, req.as_ptr(), req.len(), hs.as_ptr(), hs.len());
        if s == 0 {
            break;
        }
        if s != BERRY_ERR_BUSY {
            attach_drop(&[srv, proc, cli]);
            return Err(());
        }
        let mut obs = 0u64;
        if berry_object_wait_one(shared, SIGNAL_WRITABLE, send_dl, &mut obs) != 0 {
            attach_drop(&[srv, proc, cli]);
            return Err(());
        }
    }
    // 已发出：srv 与 proc 迁出本表归 vnet；客户端端自此永不关闭。
    EP_CLI.store(cli, Ordering::Relaxed);
    // 只在私有端等应答至登记帽——不读共享队列（读即消费别人的应答）。
    let dl = now() + ATTACH_REG_CAP_NS;
    let mut msg = [0u8; ndp::CHAN_MSG_MAX];
    let mut dropped = 0usize;
    loop {
        let n = match ep_recv_one(cli, &mut msg) {
            Ok(Some(n)) => n,
            Ok(None) => {
                let mut obs = 0u64;
                if berry_object_wait_one(cli, SIGNAL_READABLE, dl, &mut obs) != 0 {
                    return Ok(AttachTry::NoReply); // 登记帽到
                }
                continue;
            }
            Err(()) => return Ok(AttachTry::NoReply), // 私有端链断：同按无应答
        };
        if let Some(st) = ndp::parse_ep_reply(&msg[..n]) {
            return Ok(AttachTry::Reply(st));
        }
        // 非控制应答形：此刻私有端上只该有 ATTACH 应答——弃置续等；越界
        // 即协议破缺，按无应答收口（帽内不无限收）。
        dropped += 1;
        if dropped > FOREIGN_DROP_MAX {
            return Ok(AttachTry::NoReply);
        }
    }
}

/// 建制失败的本地收口：逐个关闭未迁出的句柄（失败忽略——都是刚建出的
/// 本表句柄）。
fn attach_drop(hs: &[Handle]) {
    for &h in hs {
        let _ = berry_handle_close(h);
    }
}

/// 私有端单条收（栈缓冲满幅 256B/8 句柄——内核容量门：消息装不下即
/// -EINVAL 压回队首，窄窗会把端点钉死）：Ok(Some(n)) = 收到 n 字节（随行
/// 句柄已逐个关闭——端点上的应答恒零句柄，携句柄即外来，入表即关防
/// 漏）；Ok(None) = 队空；Err = 非 EAGAIN 错（链断）。
fn ep_recv_one(cli: Handle, msg: &mut [u8; ndp::CHAN_MSG_MAX]) -> Result<Option<usize>, ()> {
    let mut hs = [0 as Handle; RECV_N_HANDLES_MAX];
    let mut nb = msg.len();
    let mut nh = hs.len();
    let s = berry_channel_recv(cli, msg.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh);
    if s == 0 {
        for &h in hs.iter().take(nh.min(hs.len())) {
            let _ = berry_handle_close(h);
        }
        return Ok((nb > 0).then_some(nb.min(msg.len())));
    }
    if s == BERRY_ERR_AGAIN {
        return Ok(None);
    }
    Err(())
}

/// SYNC 栅栏（2a-1）：Private 态下 RPC 放弃后欠下一道。放弃的那条 RPC 的
/// 应答可能还在途（帽到先于应答、或链断后服务端照常执行），晚于下一条 RPC
/// 的应答到达时会被当成下一条的应答（单发壳按形状判、v1 无关联号）。同端
/// 点 FIFO 保证陈应答都排在 SYNC 之前：发恰 1B 的 OP_EP_SYNC，逐条收到 OK
/// 控制应答为止，此前的消息一律按陈应答弃置（K 窗里更晚完成的 op 应答带
/// seq，由下一窗的 seq 配对弃）。
///
/// 两段各是一个函数：发出相只在放弃处调一次（已欠着就不再叠发——叠发的
/// 每一道各有一条控制应答，前一道清欠之后，后几道就成了队里的外来消息）；
/// 收割相在放弃处（帽 [`ATTACH_SYNC_CAP_NS`]）、RPC 入口闸（帽取该 RPC
/// 自己的）与公开面 [`netd_cli_h`]（帽同栅栏帽）各调。服务端 SYNC 臂受理
/// 即答；帽到有两种可能：vnet 还在处理排在前面的长 op，或者端点已经不可
/// 用（被服务端回收、vnet 挂死）。两种都把欠账留着（fsclient `AttachFsm`
/// 的欠账位），由下一次 RPC 入口接着等；端点真不可用时每一次 RPC 都在帽内
/// 等不到、按放弃记账，连续三次即降回共享端——那是唯一的出口。
///
/// 两段都只用裸收发，**不调任何 RPC 壳**——壳放弃后会再触发栅栏（递归）。
fn ep_sync_send(cli: Handle, dl: u64) -> bool {
    let req = [ndp::OP_EP_SYNC];
    loop {
        let s = berry_channel_send(cli, req.as_ptr(), req.len(), core::ptr::null(), 0);
        if s == 0 {
            return true;
        }
        if s != BERRY_ERR_BUSY {
            return false;
        }
        let mut obs = 0u64;
        if berry_object_wait_one(cli, SIGNAL_WRITABLE, dl, &mut obs) != 0 {
            return false;
        }
    }
}

/// SYNC 收割相：`dl` 之内逐条收 [`cli`]，直到 OK 控制应答；此前的消息一律
/// 按陈应答弃置。排队深度 8 限住了它的条数——越界即协议破缺。返回是否见
/// 到栅栏应答。
fn ep_sync_wait(cli: Handle, dl: u64) -> bool {
    let mut msg = [0u8; ndp::CHAN_MSG_MAX];
    let mut dropped = 0usize;
    loop {
        let n = match ep_recv_one(cli, &mut msg) {
            Ok(Some(n)) => n,
            Ok(None) => {
                let mut obs = 0u64;
                if berry_object_wait_one(cli, SIGNAL_READABLE, dl, &mut obs) != 0 {
                    return false;
                }
                continue;
            }
            Err(()) => return false,
        };
        if ndp::parse_ep_reply(&msg[..n]) == Some(ndp::ST_OK) {
            return true;
        }
        dropped += 1;
        if dropped > FOREIGN_DROP_MAX {
            return false;
        }
    }
}

/// 放弃处的栅栏（帽 [`ATTACH_SYNC_CAP_NS`]）：发 SYNC、排干到它的应答。
fn netd_ep_sync(cli: Handle) -> bool {
    let dl = now() + ATTACH_SYNC_CAP_NS;
    ep_sync_send(cli, dl) && ep_sync_wait(cli, dl)
}

/// 最近一次 RPC 的请求确未发出（入口闸拦下，或发出相链断与满队帽到）：只对
/// 紧随其后的一次 [`netd_ep_release`] 有意义——没发出的 OPEN 不可能建出会
/// 话，不能为它 RELEASE（会误丢本端点名下已有的 session-0）。每次进闸先
/// 清、确未发出时置位。单线程 ABI 口径同 [`ATTACH`]。
static EP_UNISSUED: AtomicBool = AtomicBool::new(false);

/// RPC 入口闸（2a-3）：Private 态下欠着栅栏时，先在 `dl` 之内等到栅栏应答
/// ——同端点 FIFO 保证 vnet 在栅栏之前处理完的请求的应答都已排在栅栏应答
/// 之前，见到它，这些陈应答就都已弃置。见到即清欠、放行；到帽仍欠着返回
/// false，调用方这一次**不发请求**（按放弃记账，了结钩子照走）。不设闸的
/// 后果（2026-11-25 客机实抓，见实施笔记）：放弃处的栅栏帽只有 10 秒，vnet
/// 一次 legacy CLOSE 却停摆 60 秒——栅栏等不到应答就返回，陈应答留在队里，
/// 其后两次 connect 各读到了前一条的应答：对 18080 的 connect 报了
/// ETIMEDOUT，而 vnet 那边这次 OPEN 其实成功，留下一条无人认领的会话。
///
/// 闸只管「栅栏之前处理完的」应答。session-0 的 K 窗回显由 vnet 的泵异步
/// 完成、应答带 seq，可以晚于栅栏应答到达：单发壳按形状拒 seq 形，下一窗
/// 按 seq 配对弃陈值（见 [`netd_ep_sync`] 注）。回退态与无 netd 不设闸
/// （欠账随降级清掉，私有端不再使用）。裸收发方经公开面 [`netd_cli_h`]
/// 取句柄，那一处过同一道闸。
fn netd_gate(ep: NetdEp, dl: u64) -> bool {
    EP_UNISSUED.store(false, Ordering::Relaxed);
    if !ep.private || !attach_load().sync_owed() {
        return true;
    }
    if !ep_sync_wait(ep.h, dl) {
        EP_UNISSUED.store(true, Ordering::Relaxed);
        return false;
    }
    attach_step(AttachEvent::SyncSeen, 0);
    true
}

/// RPC 了结钩子（三个 RPC 壳——单发壳、随行壳、K 窗——的出口各调一次，
/// 1b-2/2a-1）：收到状态
/// 应答 = 了结，给状态机记 RpcOk（连续放弃计数清零）；放弃（收割相帽到、
/// 链断、弃置越界、入口闸拦下——没有发出或没有收到状态应答）记 RpcTimeout
/// 并欠下栅栏：这一次放弃是新欠的（推进前不欠）就过一遍栅栏——发 SYNC、
/// 在栅栏帽内排干到它的应答，见到即清欠；已经欠着（上一道的应答还没到）
/// 就不再叠发，欠账留给下一次 RPC 的入口闸在该 RPC 自己的帽内接着等。
/// 这一次放弃恰使状态机降级（连续放弃满三次）时，翻转前先向私有端补发
/// 一次 RELEASE（[`ep_send_release`]）；欠账随降级作废。共享端上的 RPC 不
/// 入状态机（回退态即此前行为）。
fn netd_rpc_settle(ep: NetdEp, ok: bool) {
    if !ep.private {
        return;
    }
    if !ok {
        // 降级的那一次：状态翻转前补发 RELEASE。此后本进程走共享端，再也
        // 关不掉私有端点名下的 session-0（CLOSE 过不了属主校验）——不丢，
        // 它就占着系统单例到本进程退出，其余端点的 connect 恒 EBUSY。此
        // 时端点仍登记着，vnet 的 RELEASE 臂丢得掉它。纯函数先判这一步会
        // 不会降级，不靠事后读态。
        let giving_up = attach_load().step(AttachEvent::RpcTimeout).0.state()
            == AttachState::Shared;
        if giving_up {
            ep_send_release(ep.h);
        }
    }
    let owed_before = attach_load().sync_owed();
    let next = attach_step(if ok { AttachEvent::RpcOk } else { AttachEvent::RpcTimeout }, 0);
    if !ok && next.state() == AttachState::Private && !owed_before && netd_ep_sync(ep.h) {
        attach_step(AttachEvent::SyncSeen, 0);
    }
}

/// 向私有客户端端 `cli` 发恰 1B 的 OP_EP_RELEASE，不等应答（服务端
/// RELEASE 臂无应答）。best-effort：满队或链断即弃，失败不打断调用方的
/// 收口。只用裸发送，不走 RPC 壳。
fn ep_send_release(cli: Handle) {
    let req = [ndp::OP_EP_RELEASE];
    let _ = berry_channel_send(cli, req.as_ptr(), req.len(), core::ptr::null(), 0);
}

/// connect 放弃后的端点释放（1b-5）：OPEN 的应答没收到时会话可能已建成、
/// 或仍在服务端握手——留在端点上占着 session-0（系统单例：在席且不可接
/// 管时任何端点的 OPEN 都答 ST_BUSY）。向私有端发 RELEASE 丢弃它。仍在
/// Private 态才发：降级的那一次放弃已由了结钩子在翻转前补发（此时状态
/// 已是 Shared，不再发）。请求被入口闸拦下（确未发出）时不发：没发出的
/// OPEN 建不出会话，RELEASE 反而会误丢本端点名下已有的 session-0——本进
/// 程另一条已连接的套接字。次序上 SYNC 恒先于 RELEASE 进请求队列：放弃处
/// 的栅栏见到了应答，队列已净；没见到，欠账由下一次 RPC 的入口闸接着等，
/// 陈应答不会被 RELEASE 之后的 RPC 捡到。
fn netd_ep_release() {
    if attach_load().state() != AttachState::Private || EP_UNISSUED.load(Ordering::Relaxed) {
        return;
    }
    ep_send_release(EP_CLI.load(Ordering::Relaxed));
}

/// 严格串行 RPC 的线上层（A2-3 底座；四刀 P2 拆 issue/harvest 两壳）：
/// encode 产物字节 → send（满队 -EBUSY 阻塞等 WRITABLE 重试，见
/// [`netd_rpc_issue`]）→ 帽内收割判形。**超时不重发**：晚到应答滞留队列
/// 毒化下一请求是 v1 设计面——四刀起 Client 臂 K 窗（[`sock_send`]）用
/// seq 配对收割（陈值 = seq ∉ 在途集即弃），本单发壳供 DNS/OPEN/CLOSE/
/// 慢 op/Server 臂保持 v1 严格串行。**五刀①（2026-11-17）**：共享通道漂
/// 应答的毒化面收口——K 窗与本壳对非本请求形状的外来消息弃置续收（帽内
/// ≤[`FOREIGN_DROP_MAX`] 条，弃置即消费出通道）；同形陈应答（v1 无关联
/// 号）在共享端上仍不可辨——登记端点之间由私有应答通道 1b 闭合（放弃后
/// 的陈应答过 [`netd_ep_sync`] 栅栏），回退态与旧二进制如旧。无 netd gift
/// （netd_h()==0）与链断同返 None（调用方按 op 定 errno——gift 面由公开
/// 入口先查，此处 None 即链断面）。A4-2 抽出：TcpSReq 包装层
/// （[`netd_rpc_valid`]）与 DNS 请求层（[`dns_query`]——请求形态非
/// TcpSReq）共用同一线上协议。
///
/// 端点快照（1b-3）在入口取一次、下传两相；出口经 [`netd_rpc_settle`]
/// 给状态机记了结或放弃。
///
/// 判形收割（五刀① P2）：issue 一次后帽内循环——每条消息先经 `valid`
/// 判形，非本请求形状弃置续收；链断/帽到/弃置越界返 None。收割走
/// [`netd_rpc_harvest_n`]（一次一条）取满幅槽——单发 recv 以 `rep` 幅为
/// 容量，254-256B 外来消息 `-EINVAL` 回滚钉死队首，此后每次收割即刻
/// None（收割面永久毒化点）；槽载荷区 256B 满形预储，该错误面结构性
/// 消失。过检帧须 ≤ `rep` 幅（截断会伪装成合法 v1 形落成功路——审查
/// 实抓），越幅按外来弃置。
fn netd_rpc_raw_valid(
    req: &[u8],
    cap_ns: u64,
    rep: &mut [u8],
    valid: fn(&[u8]) -> bool,
) -> Option<usize> {
    let ep = netd_ep();
    let got = netd_rpc_judge(ep, req, cap_ns, rep, valid);
    netd_rpc_settle(ep, got.is_some());
    got
}

/// [`netd_rpc_raw_valid`] 的判形收割体（端点已定）。
fn netd_rpc_judge(
    ep: NetdEp,
    req: &[u8],
    cap_ns: u64,
    rep: &mut [u8],
    valid: fn(&[u8]) -> bool,
) -> Option<usize> {
    // 入口闸：欠着栅栏就先在本 RPC 自己的帽内等它的应答；等不到这一次不发。
    if !netd_gate(ep, now() + cap_ns) {
        return None;
    }
    if netd_rpc_issue(ep.h, req).is_none() {
        EP_UNISSUED.store(true, Ordering::Relaxed); // 链断或满队帽到：请求确未发出
        return None;
    }
    let dl = now() + cap_ns;
    let mut dropped = 0usize;
    loop {
        netd_rpc_harvest_n(ep.h, dl, 1)?;
        if let Some(n) = harvest_slot_take(0, rep) {
            if valid(&rep[..n]) {
                return Some(n);
            }
        }
        dropped += 1;
        if dropped > FOREIGN_DROP_MAX {
            return None;
        }
    }
}

/// [`netd_rpc_raw_valid`] 的 TcpSReq 形（rpc_st/rpc_data/rpc_sid 消费面：
/// encode 委托后走判形收割）。
fn netd_rpc_valid(
    req: ndp::TcpSReq<'_>,
    session: u32,
    cap_ns: u64,
    rep: &mut [u8],
    valid: fn(&[u8]) -> bool,
) -> Option<usize> {
    let mut buf = [0u8; ndp::REQ_S_LEN_MAX];
    let n = ndp::encode_tcp_s_request(&mut buf, req, session)?;
    // buf 前 n 字节已初始化（encode 产物）。
    netd_rpc_raw_valid(&buf[..n], cap_ns, rep, valid)
}

/// RPC 发出相（四刀 P2 拆壳）：`netd` = 端点快照的句柄（0 = 无 netd，
/// None——调用方壳入口已取快照，本函数不自己取）；send 满队 -EBUSY 阻塞
/// 等 WRITABLE 重试（CAP_FAST 帽）；链断 None。K 窗的 issue 相直用。
fn netd_rpc_issue(netd: Handle, req: &[u8]) -> Option<()> {
    if netd == 0 {
        return None;
    }
    let send_dl = now() + CAP_FAST_NS;
    loop {
        let s = berry_channel_send(netd, req.as_ptr(), req.len(), core::ptr::null(), 0);
        if s == 0 {
            return Some(());
        }
        if s != BERRY_ERR_BUSY {
            return None; // 链断面（非满队）——非慢而活
        }
        let mut obs = 0u64;
        if berry_object_wait_one(netd, SIGNAL_WRITABLE, send_dl, &mut obs) != 0 {
            return None;
        }
    }
}

/// netd 通道收割的批收槽（`channel_recv_n` 一次 syscall 排空至多 K 条：
/// K 窗一批 K 条，单发壳一次一条——批内余量由调用方栈上游标逐条取用，
/// 零 syscall）。静态不占栈：RESIDUE 同款 static mut。并发口径是本模块的
/// 单线程 ABI **约定**而非进程事实（本 crate 明文 pthread_create 为真实现
/// ——socket 面整体非线程安全，SOCKETS/RESIDUE 等既有静态同暴露，本件不
/// 新增风险类别）。三个收割面之间不嵌套（K 窗内不发单发/VMO RPC），槽区
/// 同一时刻只属一个收割面。
///
/// 槽区只由内核写（recv_n 的 EL0 写窗）、用户态只读。demand 装载的进程里
/// .bss 页在 EL0 首触前没有页表叶，而内核收包前的 access_ok 预扫遇缺叶
/// 直接 -EFAULT 不供页——所以 [`netd_rpc_harvest_n`] 每次收割前先在用户态
/// 触槽区首尾两页（暖页）；不暖则该进程首个 netd RPC 起全线失败且无诊断。
const _: () = assert!(ndp::RT_PIPE_K >= 1 && ndp::RT_PIPE_K <= RECV_N_MAX);
// 载荷区长与 netdproto 的通道 inline 帽镜像系住：两处手抄镜像之一漂移
// 即编译红（berry-sys 不依赖 kernel chanface，理由见其 lib.rs）。
const _: () = assert!(RECV_N_PAYLOAD_LEN == ndp::CHAN_MSG_MAX);
static mut HARVEST_SLOTS: [RecvNSlot; ndp::RT_PIPE_K] = [RecvNSlot::ZERO; ndp::RT_PIPE_K];

/// netd 通道收割相（四刀 P2 拆壳的收割半边；recv_n 批收形）：排空至多
/// `k_max`（夹取到 `1..=K`）条到批收槽，返回实收条数（≥ 1——队空则等
/// READABLE 至 `dl`）。帽到/链断 None（不重发——迟到应答按陈值由各收割
/// 面弃）。
///
/// 内核 0x57 契约与单发 recv 的两处差异：其一，队空返 `0` 且实收数 0
/// （**不返 `-EAGAIN`**）——与 EAGAIN 同按队空处理，照常等；其二，中途
/// 失败返错误码且实收数 = 已消费条数——已消费的先交付，败条原样留队由
/// 下一轮收割重试（败条持续失败即退化为链断 None）。
///
/// 全部 netd 收割面（K 窗、单发壳、VMO 随行壳）统一走本函数：单发 recv
/// 以调用方缓冲幅为容量，254-256B 外来消息 `-EINVAL` 回滚钉死队首——
/// 此后每次收割即刻 None/bail EIO（收割面永久毒化点，五刀① 同族）；
/// 批收槽载荷区 256B 满形预储，任何合法消息恒容得下，该错误面结构性
/// 消失。`netd` = 端点快照的句柄（0 = 无 netd，None——调用方壳入口已取
/// 快照，须与本 RPC 的发出相同一个）。
fn netd_rpc_harvest_n(netd: Handle, dl: u64, k_max: usize) -> Option<usize> {
    if netd == 0 {
        return None;
    }
    // 内核拒 k=0（-EINVAL）；调用方传 1 或 K——夹取防越槽区。
    let k_max = k_max.clamp(1, ndp::RT_PIPE_K);
    // 暖页（HARVEST_SLOTS 注）：首尾各一次 volatile 读——槽区至多跨两页；
    // 两条 load 相对 syscall 可忽略，故每次收割都做（无状态）。
    // SAFETY: 仅读；地址在静态槽区界内。
    unsafe {
        let base = core::ptr::addr_of!(HARVEST_SLOTS).cast::<u8>();
        let _ = core::ptr::read_volatile(base);
        let _ = core::ptr::read_volatile(base.add(ndp::RT_PIPE_K * RECV_N_SLOT_STRIDE - 1));
    }
    loop {
        let mut n = 0usize;
        // 槽区基址取指针不解引用（addr_of_mut 对静态是安全操作）；独占性
        // 依 HARVEST_SLOTS 注的口径——收割期间槽区只属本收割面。
        let base = core::ptr::addr_of_mut!(HARVEST_SLOTS).cast::<u8>();
        let s = berry_channel_recv_n(netd, base, k_max, &mut n);
        // 界检加固：实收数上界本由内核契约保证（got ≤ k_max）——夹取使契约
        // 破缺时不越槽区（否则调用方下标读 .bss 相邻静态）。
        let n = n.min(k_max);
        if n > 0 {
            // 成功，或中途失败但已有消费——已消费的先交付。
            return Some(n);
        }
        if s != 0 && s != BERRY_ERR_AGAIN {
            return None; // 坏 handle 类链断——立即死不空等
        }
        // 队空（0/0；EAGAIN 防御同论）→ 等 READABLE 至 dl。
        let mut obs = 0u64;
        if berry_object_wait_one(netd, SIGNAL_READABLE, dl, &mut obs) != 0 {
            return None; // 帽到无应答 = 断链面（不重发）
        }
    }
}

/// 取用批收槽 `i`（`i <` 实收数由调用方保证）：载荷拷入 `rep` 返其长；
/// 非应答形外来槽返 None——载荷零长或越 `rep` 幅、携句柄（netd 应答恒
/// 零句柄，故携句柄即外来；句柄已入本进程句柄表，逐个关闭防漏）或槽头
/// 腐坏。零长槽不调判形直接弃。
///
/// 取用**即写** `rep`（先拷后由调用方判形）——判形不过时 `rep` 已含该槽
/// 载荷且尾部可残留前一条外来消息的字节，与旧单发壳「过检才写」不同：
/// 调用方的失败返回路径不得读 `rep`。同一槽只取用一次（携句柄槽的关闭
/// 是副作用，二次取用 = 同组句柄关两遍）。
///
/// 指向静态槽区的引用只在两个取数块内存续——块内零 syscall、无别名写；
/// 关句柄的 syscall 在引用消亡之后发（句柄值先拷到栈）。
fn harvest_slot_take(i: usize, rep: &mut [u8]) -> Option<usize> {
    // SAFETY: 单线程 static mut 只读取用（RES_LEN 同款）；下标由调用方
    // 保证；本块内零 syscall。
    let head = {
        let slot = unsafe { &*core::ptr::addr_of!(HARVEST_SLOTS).cast::<RecvNSlot>().add(i) };
        let (nbytes, nhandles) = slot.head()?;
        let mut handles = [0 as Handle; RECV_N_HANDLES_MAX];
        for (j, h) in handles.iter_mut().enumerate().take(nhandles) {
            *h = slot.handle(j).unwrap_or(0);
        }
        (nbytes, nhandles, handles)
    };
    let (nbytes, nhandles, handles) = head;
    if nhandles > 0 {
        for h in handles.iter().take(nhandles) {
            let _ = berry_handle_close(*h);
        }
        return None;
    }
    if nbytes == 0 || nbytes > rep.len() {
        return None;
    }
    // SAFETY: 同上——拷贝块内零 syscall。
    unsafe {
        let slot = &*core::ptr::addr_of!(HARVEST_SLOTS).cast::<RecvNSlot>().add(i);
        rep[..nbytes].copy_from_slice(&slot.payload()[..nbytes]);
    }
    Some(nbytes)
}

/// DNS A 查询（A4-2）：name → netd `OP_DNS_QUERY` RPC → 点分序四字节
/// 地址。应答错码映射走 [`dns_rpc_eai`] 全表（ST_TIMEOUT → EAI_AGAIN /
/// ST_BAD → EAI_NONAME）；RPC 链断（含 netd gift 缺席——公开入口已先查
/// 静默门，此处 None = 真链断）与畸形应答（parse_reply 烘焙线拒）同路
/// **EAI_NONAME**（拓扑降级同 evs/skt——v1 无 EAI_SYSTEM 档，链断对
/// 调用方 = 「此名此路不可解」，musl 对解析器不可达同用 NONAME 族）。
/// 帽 = fsclient [`DNS_CLIENT_CAP_NS`]（25s——服务侧 vnet DNS_CAP_NS 20s
/// + 5s 余量；A-8c「服务帽 < client 帽」纪律）：此前用 CAP_FAST 10s <
/// 服务帽，服务端 10-20s 间完成的查询被 client 先判死走链断 EAI_NONAME
/// （W3 run15 实证：vnet W3DNS OK 与 libc W3H0t 同窗，bsh epl gai
/// r=-2）——ST_TIMEOUT → EAI_AGAIN 映射结构性不可达。
fn dns_query(name: &[u8]) -> Result<[u8; 4], c_int> {
    let mut req = [0u8; 2 + ndp::NAME_MAX];
    let n = match ndp::encode_request(&mut req, ndp::OP_DNS_QUERY, name) {
        Some(n) => n,
        None => return Err(crate::EAI_NONAME), // 空/越帽——预检已拦，防御面
    };
    let mut rep = [0u8; ndp::REPLY_LEN];
    let got = netd_rpc_raw_valid(&req[..n], DNS_CLIENT_CAP_NS, &mut rep, |b| {
        ndp::parse_reply(b).is_some()
    });
    let r = got
        .and_then(|n| ndp::parse_reply(&rep[..n]))
        .ok_or(crate::EAI_NONAME)?; // 链断/畸形同路
    match r.st {
        ndp::ST_OK => Ok(r.addr),
        st => Err(dns_rpc_eai(st)),
    }
}

/// RPC 终局失败的二分（私有应答通道 1b-5）：放弃 = 没有收到状态应答
/// （收割相帽到、链断、弃置越界）；St = 收到状态应答而非 OK。connect 对
/// 放弃有善后（私有端点上补一次 RELEASE），其余调用方两者同为 errno。
enum RpcFail {
    Abandoned,
    St(c_int),
}

impl RpcFail {
    /// errno 投影（放弃 = 链断 loud EIO）。
    fn errno(self) -> c_int {
        match self {
            RpcFail::Abandoned => crate::EIO,
            RpcFail::St(e) => e,
        }
    }
}

/// Tcp 形应答（OPEN / 命名 RT / DRAIN）的 st-only 消费：ST_OK → Ok；
/// 非 OK → op 参数化 errno；RPC/parse 失败 → [`RpcFail::Abandoned`]（调用
/// 方按 EIO loud）。五刀①：非 Tcp 形外来应答经 [`netd_rpc_valid`] 弃置续
/// 收——同形陈应答（v1 无关联号）在共享端上仍不可辨；登记端点之间由私有
/// 应答通道 1b 闭合（头注见 [`netd_rpc_raw_valid`]）。
fn rpc_st(op: SockOp, req: ndp::TcpSReq<'_>, session: u32, cap_ns: u64) -> Result<(), RpcFail> {
    let mut rep = [0u8; ndp::TCP_REP_MAX];
    // 五刀①（审查收紧）：本面请求恒 v1 无 seq——seq 形应答结构性外来
    // （≤ rep 幅的 seq 形能走到判形，须在此拒；越幅帧在取用槽时已弃）。
    let n = netd_rpc_valid(req, session, cap_ns, &mut rep, |b| {
        ndp::parse_tcp_reply(b).map_or(false, |r| r.seq.is_none())
    })
    .ok_or(RpcFail::Abandoned)?;
    let r = ndp::parse_tcp_reply(&rep[..n]).ok_or(RpcFail::Abandoned)?;
    if r.st == ndp::ST_OK {
        Ok(())
    } else {
        Err(RpcFail::St(sock_rpc_errno(op, r.st)))
    }
}

/// Tcp 形应答的携数据消费（legacy RT 回显 / DRAIN 收割）：数据拷入 out
/// （截 min），返回拷出长度。
fn rpc_data(
    op: SockOp,
    req: ndp::TcpSReq<'_>,
    session: u32,
    cap_ns: u64,
    out: &mut [u8],
) -> Result<usize, c_int> {
    let mut rep = [0u8; ndp::TCP_REP_MAX];
    // 五刀①（审查收紧）：同 rpc_st——seq 形应答对本面结构性外来。
    let n = netd_rpc_valid(req, session, cap_ns, &mut rep, |b| {
        ndp::parse_tcp_reply(b).map_or(false, |r| r.seq.is_none())
    })
    .ok_or(crate::EIO)?;
    let r = ndp::parse_tcp_reply(&rep[..n]).ok_or(crate::EIO)?;
    if r.st != ndp::ST_OK {
        return Err(sock_rpc_errno(op, r.st));
    }
    let c = r.data.len().min(out.len());
    out[..c].copy_from_slice(&r.data[..c]);
    Ok(c)
}

/// Sid 形应答（LISTEN session=0 恰长形 / ACCEPT 尾随 lsid 形）：ST_OK →
/// sid；非 OK → op 参数化 errno。
fn rpc_sid(op: SockOp, req: ndp::TcpSReq<'_>, session: u32, cap_ns: u64) -> Result<u32, c_int> {
    let mut rep = [0u8; ndp::SID_REP_LEN];
    let valid: fn(&[u8]) -> bool = match op {
        SockOp::Listen => |b| ndp::parse_listen_reply(b).is_some(),
        _ => |b| ndp::parse_accept_reply(b).is_some(),
    };
    let n = netd_rpc_valid(req, session, cap_ns, &mut rep, valid).ok_or(crate::EIO)?;
    let r = match op {
        SockOp::Listen => ndp::parse_listen_reply(&rep[..n]),
        _ => ndp::parse_accept_reply(&rep[..n]),
    }
    .ok_or(crate::EIO)?;
    if r.st == ndp::ST_OK {
        Ok(r.sid)
    } else {
        Err(sock_rpc_errno(op, r.st))
    }
}

/// POLL 快照三分：活会话（flags/rbytes）/ 会话已收口（NOSESSION——recv
/// 的 EOF 语义位，非 errno 面）/ 错误。
enum PollState {
    Live { flags: u8, rbytes: u16 },
    Gone,
}

fn rpc_poll(session: u32) -> Result<PollState, c_int> {
    let mut rep = [0u8; ndp::POLL_REP_LEN];
    // 五刀①（审查补）：Server 臂最热收割面换免疫形——4B 小幅 rep 会被
    // 超幅外来消息 EINVAL 回滚钉死队首（recv 恒 EIO/epoll 恒 POLLERR）。
    let n = netd_rpc_valid(ndp::TcpSReq::Poll, session, CAP_FAST_NS, &mut rep, |b| {
        ndp::parse_poll_reply(b).is_some()
    })
    .ok_or(crate::EIO)?;
    let r = ndp::parse_poll_reply(&rep[..n]).ok_or(crate::EIO)?;
    match r.st {
        ndp::ST_OK => Ok(PollState::Live {
            flags: r.flags,
            rbytes: r.rbytes,
        }),
        ndp::ST_NOSESSION => Ok(PollState::Gone),
        st => Err(sock_rpc_errno(SockOp::Recv, st)),
    }
}

// —— VMO 大块通道形（NET 大块刀·三轨统一契约 2026-11-19）：进程级单例
//    VMO + 随行别名 RPC——drain 单割幅 250→2048、Server 臂大块回发单片
//    2048 = 8×legacy inline 幅。wire 名义家 = netdproto（op9/op10 + 定长
//    帧编解码/解析器）；blkproto 先例锚：svcmgr blk_rpc（客户端
//    duplicate(READ|WRITE|TRANSFER)→send 随行→recv 无 handle）+ vblk 臂
//    （服务侧 nh==1→vmo_read/write 别名→close）。——

/// VMO 通道幅：收割/回发共用 2048B（e 臂 16K 突发下单 RPC 搬 8×legacy
/// inline 幅）。客户端收面几何定值——与服务侧 VMO_CHUNK=2048 同值对齐
///（drivers/bins/vnet/src/tcp.rs VMO 契约块；协议层 dlen u16 全域合法，
/// 两侧各自按面几何收口）。
const VMO_CAP: usize = 2048;

/// 进程级单例收割 VMO（0 = 未建）。create 即 commit——**commit-before-
/// write 坑**：新 VMO 无已提交页，先 vmo_write/vmo_read = -EFAULT；blk/
/// vblk 先例同款 create→commit→用三连。
static mut VMO_D: Handle = 0;

/// VMO 通道可用性（每进程一次全局记忆）：0 = 未探，1 = 可用（netd 识
/// op9/op10——应答 3B/4B 新形），2 = 旧 netd 永久回退。首用探针 = 首个
/// VMO 形 op 的应答形本身（新形 ↔ 旧 netd 拒形），drain/send 两臂共享。
static mut VMO_PROBE: u8 = 0;

/// 单例 VMO 建制（false = 本地失败，瞬态不记忆——本趟 legacy 下趟再试）。
fn vmo_ensure() -> bool {
    // SAFETY: 单线程 static mut 直写（本模块 ABI 口径，SOCKETS 同款）。
    unsafe {
        if VMO_D != 0 {
            return true;
        }
        let mut h: Handle = 0;
        if berry_vmo_create(VMO_CAP as u64, 0, &mut h) != 0 || h == 0 {
            return false;
        }
        if berry_vmo_commit(h, 0, VMO_CAP as u64) != 0 {
            let _ = berry_handle_close(h);
            return false;
        }
        VMO_D = h;
        true
    }
}

/// 单例句柄（vmo_ensure 后调用）。
fn vmo_h() -> Handle {
    // SAFETY: 只读。
    unsafe { VMO_D }
}

/// 旧 netd 拒形判别：serve() 未知 op / 带随行 = DNS 形 5B `[ST_BAD][0×4]`
/// （addr 五清零，随行别名由服务侧收口环回收）；serve_nodev() 无 NIC
/// 拓扑 = 1B `[ST_BAD]`。与既有 st 应答同幅不可辨（1B v1 tcp 形 / 5B
/// sid 形的陈 ST_BAD 应答）——**仅 VMO_PROBE==0（首探窗）作权威信号**（审查
/// 修）：probe==1 后 1B/5B 拒形按构造必为外来弃置（计 FOREIGN_DROP 续
/// 收）。首探窗误读面 = 永久回退 + op9 侧该批收割字节滞 VMO 丢一次 /
/// op10 侧新 netd 可能已执行而 legacy 重发同片 = 线上静默重复（旧注释
/// 「零重复」仅对真旧 netd 成立，误读场景不成立——wave10/14 陈应答债
/// 同族，文档化残余）。
fn vmo_old_netd_reject(b: &[u8]) -> bool {
    (b.len() == 1 && b[0] == ndp::ST_BAD)
        || (b.len() == ndp::REPLY_LEN && b[0] == ndp::ST_BAD && b[1..5] == [0u8; 4])
}

/// VMO 形应答收割三态。
enum VmoHarvest {
    /// judge 过检帧已拷入 rep（语义解归调用方）。
    Frame,
    /// 旧 netd 拒形（别名已被服务侧收口）——调用方永久回退 legacy。
    OldNetd,
}

/// RPC 发出相的随行形（blk_rpc 先例）：`netd` = 端点快照的句柄（0 = 无
/// netd，别名收口关闭、false——调用方壳入口已取快照，本函数不自己取）；
/// 满队 -EBUSY 阻塞等 WRITABLE 重试（[`netd_rpc_issue`] 同口径 CAP_FAST
/// 总帽）；成功 = 别名已随行**迁出调用者表**（channel_send 迁移语义）——
/// 此后禁 close（归服务侧收口）；失败 = 别名未被 take 未迁出，本函数收口
/// 关闭。false = 请求未达（op 未被执行，调用方走 legacy 重发安全）。
fn netd_rpc_issue_h(netd: Handle, req: &[u8], dup: Handle) -> bool {
    if netd == 0 {
        let _ = berry_handle_close(dup);
        return false;
    }
    let send_dl = now() + CAP_FAST_NS;
    loop {
        let hs = [dup];
        let s = berry_channel_send(netd, req.as_ptr(), req.len(), hs.as_ptr(), 1);
        if s == 0 {
            return true;
        }
        if s != BERRY_ERR_BUSY {
            break; // 链断面——别名未被 take，收口
        }
        let mut obs = 0u64;
        if berry_object_wait_one(netd, SIGNAL_WRITABLE, send_dl, &mut obs) != 0 {
            break; // 满队帽到——别名未被 take，收口
        }
    }
    let _ = berry_handle_close(dup);
    false
}

/// VMO 形 RPC 线上层（[`netd_rpc_raw_valid`] 的随行版）：issue（别名
/// 随行）→ 帽内收割判形——judge 过检帧入 rep；旧 netd 拒形返
/// [`VmoHarvest::OldNetd`]；其余 = 外来弃置续收（帽 [`FOREIGN_DROP_MAX`]
/// ——共享端上的活性面，单发壳同纪律；登记端点之间由私有应答通道 1b 闭
/// 合）。Err = 链断/帽到/弃置越界（**不重发**——请求可能仍在途，blk_rpc
/// 应答帽纪律）。收割走 [`netd_rpc_harvest_n`]（一次一条）取满幅槽——单
/// 发 recv 以缓冲幅为容量，超幅外来消息 EINVAL 回滚钉死队首（收割面永久
/// 毒化点）。端点快照（1b-3）在入口取一次下传两相，出口经
/// [`netd_rpc_settle`] 给状态机记了结（收到应答，含旧 netd 拒形）或放弃。
fn netd_vmo_rpc(
    req: &[u8],
    dup: Handle,
    cap_ns: u64,
    judge: impl Fn(&[u8]) -> bool,
    rep: &mut [u8],
) -> Result<VmoHarvest, ()> {
    let ep = netd_ep();
    let r = netd_vmo_judge(ep, req, dup, cap_ns, judge, rep);
    netd_rpc_settle(ep, r.is_ok());
    r
}

/// [`netd_vmo_rpc`] 的判形收割体（端点已定）。
fn netd_vmo_judge(
    ep: NetdEp,
    req: &[u8],
    dup: Handle,
    cap_ns: u64,
    judge: impl Fn(&[u8]) -> bool,
    rep: &mut [u8],
) -> Result<VmoHarvest, ()> {
    // 入口闸：欠着栅栏就先在本 RPC 自己的帽内等它的应答；等不到这一次不发
    // （别名未被 take 未迁出，本函数收口关闭——同 issue_h 的失败契约）。
    if !netd_gate(ep, now() + cap_ns) {
        let _ = berry_handle_close(dup);
        return Err(());
    }
    if !netd_rpc_issue_h(ep.h, req, dup) {
        return Err(());
    }
    let dl = now() + cap_ns;
    // 单次取用暂存：须同时容得下本请求应答（op9 3B/op10 4B）与旧 netd 拒形
    // （1B/5B，[`vmo_old_netd_reject`]）——5B 拒形可越 rep 幅，故按
    // REPLY_LEN 幅取一次再分别判，不对同一槽二次取用（取用对携句柄槽有
    // 关句柄副作用，双调 = 同组句柄关两遍）。
    const _: () = assert!(ndp::REPLY_LEN >= ndp::VMO_REP_LEN && ndp::REPLY_LEN >= ndp::RT_VMO_REP_LEN);
    let mut buf = [0u8; ndp::REPLY_LEN];
    let mut dropped = 0usize;
    loop {
        netd_rpc_harvest_n(ep.h, dl, 1).ok_or(())?;
        if let Some(n) = harvest_slot_take(0, &mut buf) {
            if judge(&buf[..n]) && n <= rep.len() {
                rep[..n].copy_from_slice(&buf[..n]);
                return Ok(VmoHarvest::Frame);
            }
            // 旧 netd 拒形仅在探针未明（VMO_PROBE==0）时作权威信号（审查修：
            // probe==1 后新 netd 对 op9/op10 恒答 3B/4B 形，任何 1B/5B 拒形帧
            // 按构造必为外来弃置——计 FOREIGN_DROP 续收，不翻永久回退，防
            // 陈 ST_BAD 帧致 op9 割量滞丢/op10 线上静默重复）。单线程 ABI
            // 口径（`sock_send` Server 臂的 `VMO_PROBE != 2` 读点同款）
            // ——static mut 直读。
            let probe = unsafe { core::ptr::read_volatile(&raw const VMO_PROBE) };
            if probe == 0 && vmo_old_netd_reject(&buf[..n]) {
                return Ok(VmoHarvest::OldNetd);
            }
        }
        dropped += 1;
        if dropped > FOREIGN_DROP_MAX {
            return Err(());
        }
    }
}

// —— socket fd 表（宿主；单线程 static mut 直写——fs.rs FDT/io.rs
//    ALIASES 同口径）——

static mut SOCKETS: SocketTable = SocketTable::new();

/// fd 是在册 socket（15..=22 且槽非空）——stubs.rs fcntl/poll 腿与
/// io.rs read/write/close 分派链尾的归属谓词。
pub(crate) fn sock_valid(fd: c_int) -> bool {
    // SAFETY: 只读；唯一写点 = 本模块（单线程 lib.rs ABI 口径）。
    unsafe { SOCKETS.get(fd).is_some() }
}

/// F_GETFL 旗投影：socket fd 恒读写两用（POSIX 访问模式位 O_RDWR），
/// O_NONBLOCK 按表项旗。非在册 socket = None（EBADF 面，调用方收口）。
pub(crate) fn sock_getfl(fd: c_int) -> Option<c_int> {
    // SAFETY: 只读借用（生命周期不跨调用）。
    unsafe {
        SOCKETS
            .get(fd)
            .map(|e| crate::fs::O_RDWR | if e.nonblock { crate::fs::O_NONBLOCK } else { 0 })
    }
}

/// F_SETFL 旗写入：v1 只认 O_NONBLOCK 一位（其余位忽略不拒——std 的
/// 读改写形态 F_GETFL→改位→F_SETFL 天然兼容：读回什么写回什么，只有
/// O_NONBLOCK 真生效）。非在册 = None（EBADF 面）。
pub(crate) fn sock_setfl(fd: c_int, arg: c_int) -> Option<()> {
    // SAFETY: get_mut 短借写旗（单线程无并发 take）。
    unsafe { SOCKETS.get_mut(fd).map(|e| e.nonblock = (arg & crate::fs::O_NONBLOCK) != 0) }
}

/// 表安装口：fd 15..=22 最低空位，满表 None → EMFILE。
fn sock_alloc(e: SockEntry) -> Option<c_int> {
    // SAFETY: 单线程 static mut 直写（lib.rs ABI 口径）。
    unsafe { SOCKETS.alloc(e) }
}

/// fd → 槽号（sock_valid 已保证在段内；RESIDUE 寻址用）。
fn slot_of(fd: c_int) -> usize {
    (fd - SOCK_FD_BASE) as usize
}

// —— 槽缓冲（RESIDUE）：客户端 legacy RT 回显 + 服务端 DRAIN 短读余量
//    （io.rs PEND 同款偏移口径；单槽容量四刀 P3 = K×TCP_DATA_MAX——
//    「恰一应答」收发粒度帽随 K 窗同步放宽，准入式见 sock_send）——

/// 槽缓冲容量（四刀 P3 250 起步，五刀③随 K=3）：K×TCP_DATA_MAX=750——
/// K 窗在途 op 的回显暂存上限（SOCK_FD_MAX=8，静态 +4KB）。
const RES_MAX: usize = ndp::RT_PIPE_K * ndp::TCP_DATA_MAX;
static mut RESIDUE: [[u8; RES_MAX]; SOCK_FD_MAX] = [[0; RES_MAX]; SOCK_FD_MAX];
static mut RES_LEN: [usize; SOCK_FD_MAX] = [0; SOCK_FD_MAX];
static mut RES_OFF: [usize; SOCK_FD_MAX] = [0; SOCK_FD_MAX];

fn res_pending(slot: usize) -> usize {
    // SAFETY: 只读。
    unsafe { RES_LEN[slot] - RES_OFF[slot] }
}

/// 追加（尾空间不足先压缩 off 前缀——data ≤ RES_MAX 压缩后必容；空表
/// 且超容 = false，调用方保证不达）。
fn res_append(slot: usize, data: &[u8]) {
    // SAFETY: 单线程 static mut 直写；data ≠ RESIDUE 同槽区（RPC 应答
    // 缓冲是栈上独立对象）。
    unsafe {
        if RES_MAX - RES_LEN[slot] < data.len() {
            let keep = RES_LEN[slot] - RES_OFF[slot];
            core::ptr::copy(
                RESIDUE[slot].as_ptr().add(RES_OFF[slot]),
                RESIDUE[slot].as_mut_ptr(),
                keep,
            );
            RES_LEN[slot] = keep;
            RES_OFF[slot] = 0;
        }
        let l = RES_LEN[slot];
        RESIDUE[slot][l..l + data.len()].copy_from_slice(data);
        RES_LEN[slot] = l + data.len();
    }
}

/// 取出（min(avail, out.len())；读穿归零复位）。
fn res_take(slot: usize, out: &mut [u8]) -> usize {
    // SAFETY: 单线程 static mut 读写；out 是调用方缓冲。
    unsafe {
        let avail = RES_LEN[slot] - RES_OFF[slot];
        if avail == 0 {
            return 0;
        }
        let c = avail.min(out.len());
        out[..c].copy_from_slice(&RESIDUE[slot][RES_OFF[slot]..RES_OFF[slot] + c]);
        RES_OFF[slot] += c;
        if RES_OFF[slot] == RES_LEN[slot] {
            RES_LEN[slot] = 0;
            RES_OFF[slot] = 0;
        }
        c
    }
}

fn res_clear(slot: usize) {
    // SAFETY: 单线程 static mut 直写。
    unsafe {
        RES_LEN[slot] = 0;
        RES_OFF[slot] = 0;
    }
}

// —— socket 族真身（A3-2；stubs.rs 同名桩已摘除）——

/// `socket(2)`：域执法（AF_INET + SOCK_STREAM + proto ∈ {0, IPPROTO_TCP}）
/// + 本地表安装（不发包）。type 旗位（SOCK_NONBLOCK/SOCK_CLOEXEC——
/// Linux 2.6.27+ 原子旗）：剥后域检，NONBLOCK 入表项；CLOEXEC v1 无
/// exec 面忽略（O_NONBLOCK 与 SOCK_NONBLOCK 同值 0x800——Linux 故意
/// 对齐，单一常量面）。
#[no_mangle]
pub extern "C" fn socket(domain: c_int, ty: c_int, protocol: c_int) -> c_int {
    const SOCK_CLOEXEC: c_int = 0o2000000; // 0x80000（Linux/musl 同值）
    let masked = ty & !(SOCK_CLOEXEC | crate::fs::O_NONBLOCK);
    if let Err(e) = sock_domain_err(domain, masked, protocol) {
        crate::set_errno(dom_errno(e));
        return -1;
    }
    let entry = SockEntry {
        kind: SockKind::Unconnected,
        port: 0,
        sid: 0,
        nonblock: (ty & crate::fs::O_NONBLOCK) != 0,
    };
    match sock_alloc(entry) {
        Some(fd) => fd,
        None => {
            crate::set_errno(crate::EMFILE);
            -1
        }
    }
}

/// `connect(2)`：目标 = legacy OP_TCP_OPEN（session-0 恰长形）。**地址
/// 裁定（v1）**：协议无出站地址域（目的地恒 = SLIRP 网关 10.0.2.2，vnet
/// 段构造钉死）——sin_addr 非网关 → ENETUNREACH 诚实拒；port 0 →
/// EINVAL；family 域外 → EAFNOSUPPORT。恒阻塞至握手帽（vnet 握手帽
/// `TCPS_OPEN_CAP_NS` 20s → client 收侧帽 `CAP_SLOW_NS` 90s；O_NONBLOCK
/// 不分岔——无 EINPROGRESS 谎报面，异步连接 v1 无协议承载）。成功 →
/// Client 表项（sid=0：session-0 系统独占——二连由 vnet ST_BUSY → EBUSY
/// 收口：会话位被占不是链断；在席会话已死（Closed/CloseWait）时 vnet 接
/// 管腾位，不答 BUSY；libc 侧有界重试 [`CONNECT_EBUSY_RETRIES`] 次、间隔
/// [`POLL_TICK_NS`]，尽仍忙才把 EBUSY 交给调用方）。失败不写表项、fd
/// 保持未连接；其中 **RPC 放弃**（帽到/链断——不是状态应答）时会话可能
/// 已在服务端建成，私有端点经 [`netd_ep_release`] 丢弃它；请求被入口闸拦
/// 下（确未发出）时不发 RELEASE。欠着栅栏时最长阻塞是栅栏等待加本 RPC 的
/// 帽（各 [`CAP_SLOW_NS`]）。
#[no_mangle]
pub unsafe extern "C" fn connect(fd: c_int, addr: *const SockAddr, len: u32) -> c_int {
    let mut e = match sock_entry(fd) {
        Some(e) => e,
        None => return err_ret(crate::EBADF),
    };
    if e.kind != SockKind::Unconnected {
        return err_ret(crate::EINVAL); // 已连/已听：v1 近似档（POSIX EISCONN 族不立案）
    }
    // SAFETY: 调用方保证 addr 指向 len 字节有效区（libc 契约）。
    let sa = match sockaddr_in_view(addr, len) {
        Some(sa) => sa,
        None => return err_ret(crate::EINVAL),
    };
    if sa.family != AF_INET as sa_family_t {
        return err_ret(crate::EAFNOSUPPORT);
    }
    if sa.port == 0 {
        return err_ret(crate::EINVAL);
    }
    if sa.addr != GW_ADDR_HOST {
        return err_ret(crate::ENETUNREACH);
    }
    if crate::io::netd_h() == 0 {
        return err_ret(crate::ENODEV); // 无 netd gift（EFI/裸/无盘拓扑）
    }
    let mut busy = 0u32;
    loop {
        match rpc_st(SockOp::Connect, ndp::TcpSReq::Open { port: sa.port }, 0, CAP_SLOW_NS) {
            Ok(()) => {
                e.kind = SockKind::Client;
                // SAFETY: 短借写回（Copy 值语义——RPC 期间无表操作）。
                unsafe {
                    if let Some(slot) = SOCKETS.get_mut(fd) {
                        *slot = e;
                    }
                }
                return 0;
            }
            // 会话位被占：等在席连接自己收口，节拍后重试。
            Err(RpcFail::St(errno)) if errno == crate::EBUSY && busy < CONNECT_EBUSY_RETRIES => {
                busy += 1;
                sleep_tick();
            }
            Err(RpcFail::Abandoned) => {
                netd_ep_release();
                return err_ret(crate::EIO);
            }
            Err(f) => return err_ret(f.errno()),
        }
    }
}

/// `bind(2)`：纯本地端口记账（netdproto LISTEN 自带 port——bind/listen
/// 拆 POSIX 面、合 RPC 面，草案 §3.2）。addr 值忽略（协议无本地地址域
/// ——单网卡单址）；port 0 收下（listen 时拒——netdproto LISTEN 无 0 端
/// 口编码面，v1 无临时端口分配）。
#[no_mangle]
pub unsafe extern "C" fn bind(fd: c_int, addr: *const SockAddr, len: u32) -> c_int {
    let mut e = match sock_entry(fd) {
        Some(e) => e,
        None => return err_ret(crate::EBADF),
    };
    if e.kind != SockKind::Unconnected {
        return err_ret(crate::EINVAL);
    }
    // SAFETY: libc 契约（同 connect）。
    let sa = match sockaddr_in_view(addr, len) {
        Some(sa) => sa,
        None => return err_ret(crate::EINVAL),
    };
    if sa.family != AF_INET as sa_family_t {
        return err_ret(crate::EAFNOSUPPORT);
    }
    e.port = sa.port;
    // SAFETY: 短借写回。
    unsafe {
        if let Some(slot) = SOCKETS.get_mut(fd) {
            *slot = e;
        }
    }
    0
}

/// `listen(2)`：OP_TCP_LISTEN（恰长形 session=0）→ lsid → Listen 表项。
/// 需先 bind 显式端口（port 0 → EINVAL——v1 无临时端口面）；backlog v1
/// 忽略（netd 会话表容量 8 是真上界）。
#[no_mangle]
pub extern "C" fn listen(fd: c_int, _backlog: c_int) -> c_int {
    let mut e = match sock_entry(fd) {
        Some(e) => e,
        None => return err_ret(crate::EBADF),
    };
    if e.kind != SockKind::Unconnected {
        return err_ret(crate::EINVAL);
    }
    if e.port == 0 {
        return err_ret(crate::EINVAL);
    }
    if crate::io::netd_h() == 0 {
        return err_ret(crate::ENODEV);
    }
    match rpc_sid(SockOp::Listen, ndp::TcpSReq::Listen { port: e.port }, 0, CAP_FAST_NS) {
        Ok(lsid) => {
            e.kind = SockKind::Listen;
            e.sid = lsid;
            // SAFETY: 短借写回。
            unsafe {
                if let Some(slot) = SOCKETS.get_mut(fd) {
                    *slot = e;
                }
            }
            0
        }
        Err(errno) => err_ret(errno),
    }
}

/// `accept4(2)`：OP_TCP_ACCEPT（尾随 lsid）→ dsid → Server 表项 + 新
/// fd。空队 ST_EAGAIN 立即返——阻塞档 1s 节拍重拉（bsh evs accept-wait
/// 同款；ACCEPT 非阻塞快返是 wire 真值），非阻塞档（表项旗或 SOCK_
/// NONBLOCK 旗）EAGAIN 直返。flags 只收 SOCK_NONBLOCK（新套接字旗，POSIX
/// 不继承 listen fd 旗）/SOCK_CLOEXEC（v1 无 exec 面，忽略）。对端地址
/// 出参 = 钉 10.0.2.2（hostfwd 宿主源——wire 不携对端端口，sin_port=0
/// 诚实未知）；addr/addrlen 任一 NULL 跳写。
#[no_mangle]
pub unsafe extern "C" fn accept4(
    fd: c_int,
    addr: *mut SockAddr,
    addrlen: *mut u32,
    flags: c_int,
) -> c_int {
    const SOCK_CLOEXEC: c_int = 0o2000000;
    if flags & !(SOCK_CLOEXEC | crate::fs::O_NONBLOCK) != 0 {
        return err_ret(crate::EINVAL);
    }
    let e = match sock_entry(fd) {
        Some(e) => e,
        None => return err_ret(crate::EBADF),
    };
    if e.kind != SockKind::Listen {
        return err_ret(crate::EINVAL); // POSIX「非监听套接字」档
    }
    if crate::io::netd_h() == 0 {
        return err_ret(crate::ENODEV);
    }
    loop {
        match rpc_sid(SockOp::Accept, ndp::TcpSReq::Accept, e.sid, CAP_FAST_NS) {
            Ok(dsid) => {
                let entry = SockEntry {
                    kind: SockKind::Server,
                    port: e.port,
                    sid: dsid,
                    nonblock: (flags & crate::fs::O_NONBLOCK) != 0,
                };
                let nfd = match sock_alloc(entry) {
                    Some(n) => n,
                    None => {
                        // 表满：netd 侧会话即弃（best-effort CLOSE 释 vnet
                        // 槽——不弃 = 会话表泄一个真容量位）。
                        let _ = rpc_st(SockOp::Close, ndp::TcpSReq::Close, dsid, CAP_SLOW_NS);
                        return err_ret(crate::EMFILE);
                    }
                };
                if !addr.is_null() {
                    // SAFETY: 出参写点（libc 契约）。
                    unsafe {
                        *addr = SockAddr {
                            sa_family: AF_INET as sa_family_t,
                            sa_data: [
                                0, 0, // sin_port = 0（未知）
                                10, 0, 2, 2, // sin_addr = 10.0.2.2（网关/hostfwd 源）
                                0, 0, 0, 0, 0, 0, 0, 0,
                            ],
                        };
                        if !addrlen.is_null() {
                            *addrlen = core::mem::size_of::<SockAddrIn>() as u32;
                        }
                    }
                }
                return nfd;
            }
            Err(crate::EAGAIN) => {
                if e.nonblock {
                    return err_ret(crate::EAGAIN);
                }
                sleep_tick();
            }
            Err(errno) => return err_ret(errno),
        }
    }
}

/// `accept(2)` = accept4(flags=0) 委托（musl 同形）。
#[no_mangle]
pub unsafe extern "C" fn accept(fd: c_int, addr: *mut SockAddr, addrlen: *mut u32) -> c_int {
    unsafe { accept4(fd, addr, addrlen, 0) }
}

/// `setsockopt(2)`：谎报白名单（草案 §3.2——std::net connect 链设
/// TCP_NODELAY/SO_KEEPALIVE 族；v1 无 sockopt 语义面，「v1 无此语义」≠
/// 诚实失败：上游消费面把这些失败当异常。C-2a errno 档位纪律同族）。
/// 在册 socket 恒 0；非 socket fd → EBADF。
#[no_mangle]
pub unsafe extern "C" fn setsockopt(
    fd: c_int,
    _level: c_int,
    _optname: c_int,
    _optval: *const c_void,
    _optlen: u32,
) -> c_int {
    if !sock_valid(fd) {
        return err_ret(crate::EBADF);
    }
    0
}

/// `getsockopt(2)`：SO_TYPE → SOCK_STREAM / SO_ERROR → 0 / 其余定值 0
/// （白名单面同 setsockopt）。optval/optlen 空缺跳写（EFAULT 档不立——
/// 现役消费面恒携有效出参）。
#[no_mangle]
pub unsafe extern "C" fn getsockopt(
    fd: c_int,
    level: c_int,
    optname: c_int,
    optval: *mut c_void,
    optlen: *mut u32,
) -> c_int {
    const SOL_SOCKET: c_int = 1;
    const SO_TYPE: c_int = 3;
    if !sock_valid(fd) {
        return err_ret(crate::EBADF);
    }
    let v: c_int = if level == SOL_SOCKET && optname == SO_TYPE {
        SOCK_STREAM
    } else {
        0
    };
    if !optval.is_null() && !optlen.is_null() {
        // SAFETY: 出参写点（长度帽内 4B——i32 对齐由 c_int 指针类型承载）。
        unsafe {
            if *optlen >= 4 {
                *(optval as *mut c_int) = v;
                *optlen = 4;
            }
        }
    }
    0
}

// —— send/recv（分形：Client = legacy RT 回显缓冲；Server = 命名 RT /
//    DRAIN-first + POLL 冷节拍——v1 语义裁定见模块头注）——

/// errno 置位 + -1 收口（pub 面小助手）。
fn err_ret(e: c_int) -> c_int {
    crate::set_errno(e);
    -1
}

/// 表项拷出（Copy 值语义——RPC 期间不持表借用）。
fn sock_entry(fd: c_int) -> Option<SockEntry> {
    // SAFETY: 只读拷出。
    unsafe { SOCKETS.get(fd).copied() }
}

/// sockaddr_in 视图（len < 16 → None；字段已转主机序）。
struct AddrView {
    family: sa_family_t,
    port: u16,
    addr: u32,
}

/// # Safety
/// addr 指向至少 len 字节有效区（libc 契约）。
unsafe fn sockaddr_in_view(addr: *const SockAddr, len: u32) -> Option<AddrView> {
    if addr.is_null() || (len as usize) < core::mem::size_of::<SockAddrIn>() {
        return None;
    }
    // SAFETY: 上方长度已验；repr(C) 布局编译期钉板（本文件 const 块）。
    let sa = unsafe { &*(addr as *const SockAddrIn) };
    Some(AddrView {
        family: sa.sin_family,
        port: u16::from_be(sa.sin_port),
        addr: u32::from_be(sa.sin_addr),
    })
}

/// Client 臂 K 窗流水线深度（四刀 P2、五刀③ 2→3）：与 vnet session-0
/// 挂起 op 队列共源（netdproto [`ndp::RT_PIPE_K`] 单源——750 ≤
/// min(环容 8×128, 通告窗)=1024 双界）。
const TCP_PIPE_K: usize = ndp::RT_PIPE_K;

/// K 窗在途 op 槽（issue/harvest 两相的暂存：请求序号 + 回显缓冲——
/// BUSY 重发时 buf 前缀即请求原文，got>0 后被回显覆写）。
#[derive(Clone, Copy)]
struct PipeOp {
    seq: u8,
    len: usize,
    got: usize,
    /// ST_BUSY 退避重发时刻（0 = 无待重发）。
    retry_dl: u64,
    /// 首次 ST_BUSY 时刻（0 = 从未背压；F87 全局帽起算点——重发-再 BUSY
    /// 循环不顺延，仅 ST_OK 收割清零）。
    busy_since: u64,
    echo: [u8; ndp::TCP_DATA_MAX],
}

/// `send(2)` / write 链尾（sock_send）：按 kind 分形——
/// - Client：legacy RT（session-0）分片 ≤TCP_DATA_MAX 走 **K 窗流水线**
///   （四刀 P2：issue/harvest 两相——K 个 op 在途、应答按 seq 配对收割、
///   陈值弃、BUSY 同 seq 退避重发＋持续背压 60s 全局帽到 EIO（F87）；回显按 op 序入槽缓冲——每 op 应答
///   仍严格等长携本 op 回显，ROUNDTRIP 对外语义零漂移）；缓冲余量不足
///   → 部分写返回（首片即不足 = EAGAIN——读写节奏面，容量 = K×250）；
/// - Server：命名 RT 纯发送臂（应答不携数据，A3-1 案②）；大块（>250）
///   走 op10 VMO 形单片（[`rt_vmo_chunk`]——单片 2048 = 8×legacy；≤250
///   尾片/通道不可用 = legacy inline 分片续传，小载荷不付 VMO 税）；
/// - Unconnected/Listen → EPIPE（Linux 口径：非连接套接字 send）。
pub(crate) fn sock_send(fd: c_int, buf: *const u8, n: usize) -> ssize_t {
    let e = match sock_entry(fd) {
        Some(e) => e,
        None => return err_ret(crate::EBADF) as ssize_t,
    };
    match e.kind {
        SockKind::Unconnected | SockKind::Listen => err_ret(crate::EPIPE) as ssize_t,
        SockKind::Client => sock_send_pipe(fd, buf, n),
        SockKind::Server => {
            let mut sent = 0usize;
            while sent < n {
                let rem = n - sent;
                // 大块回发（>250）：op10 VMO 形单片帽 min(rem, VMO_CAP)——
                // 单 RPC 搬 8×legacy 幅；探针态非「永久回退」才入（2 =
                // 旧 netd 直 legacy）。通道不可用（旧 netd 拒形已记忆回
                // 退/本地建制瞬态——首探窗误读形下 op10 可能已被新 netd
                // 执行,legacy 重发=线上重复(窄面:probe==0 恰逢陈拒形帧)）落 legacy 重发本片(
                // 重复；真错 = 部分写/errno（同 legacy 臂纪律）。
                // SAFETY: 只读探针态（单线程）。
                if rem > ndp::TCP_DATA_MAX && unsafe { VMO_PROBE } != 2 {
                    let chunk = rem.min(VMO_CAP);
                    // SAFETY: 调用方缓冲前 n 字节有效（libc 契约）。
                    let data = unsafe { core::slice::from_raw_parts(buf.add(sent), chunk) };
                    match rt_vmo_chunk(e.sid, data) {
                        Ok(Some(k)) => {
                            sent += k;
                            continue;
                        }
                        Ok(None) => {}
                        Err(errno) => {
                            return if sent > 0 {
                                sent as ssize_t
                            } else {
                                err_ret(errno) as ssize_t
                            };
                        }
                    }
                }
                let chunk = rem.min(ndp::TCP_DATA_MAX);
                // SAFETY: 同上。
                let data = unsafe { core::slice::from_raw_parts(buf.add(sent), chunk) };
                match rpc_st(SockOp::Send, ndp::TcpSReq::Roundtrip { data }, e.sid, CAP_SLOW_NS) {
                    Ok(()) => sent += chunk,
                    Err(f) => {
                        let errno = f.errno();
                        return if sent > 0 {
                            sent as ssize_t
                        } else {
                            err_ret(errno) as ssize_t
                        };
                    }
                }
            }
            sent as ssize_t
        }
    }
}

/// K 窗出口三态（[`sock_send_win`] 的返回）。
enum WinOut {
    /// 全窗回显入槽。
    Done(usize),
    /// 中途返回：(已发量, errno, 是否放弃)。op 级状态应答（TIMEOUT/BAD
    /// 等）是了结、不是放弃；链断/帽到/弃置越界/回显破缺是放弃——放弃的
    /// 那一窗可能留有在途未了结的 op，要过 SYNC 栅栏。
    Err(usize, c_int, bool),
    /// 节奏面：窗空且发不出（槽缓冲余量不足——首片 EAGAIN/部分写）。
    /// 没有 RPC 在途，不入状态机。
    Pace(usize),
}

impl WinOut {
    /// ABI 返回值（在途 op 的迟到应答按陈值弃——seq 收割面纪律，echo 不再
    /// 入槽）。Done 恒返已发量（零长写 = 0，不置 errno）；其余两态同旧
    /// bail 收口：已发部分 → 部分写；首片 → errno（Pace 恒 EAGAIN 档）。
    fn ret(self) -> ssize_t {
        let (sent, errno) = match self {
            WinOut::Done(s) => return s as ssize_t,
            WinOut::Err(s, e, _) => (s, e),
            WinOut::Pace(s) => (s, crate::EAGAIN),
        };
        if sent > 0 {
            sent as ssize_t
        } else {
            err_ret(errno) as ssize_t
        }
    }

    /// 入状态机的了结事件：Some(true) 收到状态应答 / Some(false) 放弃 /
    /// None 节奏面不入。
    fn settle(&self) -> Option<bool> {
        match *self {
            WinOut::Done(_) => Some(true),
            WinOut::Err(_, _, abandoned) => Some(!abandoned),
            WinOut::Pace(_) => None,
        }
    }
}

/// Client 臂 K 窗实现（四刀 P2）。
///
/// 收割相走 recv_n 批收（[`netd_rpc_harvest_n`]，一批至多 K 条）：批内
/// 余量由栈上游标跨迭代持有、逐条零 recv syscall 取用（携句柄槽除外
/// ——每个句柄一次 close）；全部出口经 `leave!`
/// 收尾——余槽只可能是陈值/外来（本窗已无可配对的在途 op，或本窗即弃），
/// 排空只为关掉槽内已入表的句柄，不产生可观察行为（旧单发形下这些消息
/// 留队由下一次 RPC 弃置——差别仅在下一次 RPC 的外来计数起点更干净）。
///
/// 端点快照（1b-3）在入口取一次、整窗持有——一窗跨多次 issue 与 harvest，
/// 两相必须同一端点。批收上界（1b-4）：私有端点一批至多 K 条；回退态的
/// 共享端一批一条，一次吃走 K 条会把邻居进程的应答一同弃出。出口经
/// [`netd_rpc_settle`] 给状态机记了结或放弃（见 [`WinOut`]）。
fn sock_send_pipe(fd: c_int, buf: *const u8, n: usize) -> ssize_t {
    if n == 0 {
        return 0; // 零长写 = 0（不触 RPC——旧形窗口体空转同值；recv 零长读同款）
    }
    let ep = netd_ep();
    let out = sock_send_win(ep, fd, buf, n);
    if let Some(ok) = out.settle() {
        netd_rpc_settle(ep, ok);
    }
    out.ret()
}

/// [`sock_send_pipe`] 的窗口体（端点已定）。
fn sock_send_win(ep: NetdEp, fd: c_int, buf: *const u8, n: usize) -> WinOut {
    let slot = slot_of(fd);
    // 节奏面前置判据（与下面准入式同式：槽缓冲余量连一片都放不下）：这条出口
    // 不触 RPC、不入状态机，所以放在入口闸之前——不该在闸里空等，也不该记一次
    // 放弃。
    if res_pending(slot) + ndp::TCP_DATA_MAX > RES_MAX {
        return WinOut::Pace(0);
    }
    // 入口闸：欠着栅栏就先在窗口帽内等它的应答；等不到这一窗不发（按放弃
    // 记——请求确未发出，没有在途 op）。
    if !netd_gate(ep, now() + CAP_SLOW_NS) {
        return WinOut::Err(0, crate::EIO, true);
    }
    let mut sent = 0usize;
    // 窗口槽 FIFO（占用区 head..head+inflight）；seq 滚动发号（回绕距
    // 256 ≫ K——陈值判定 = seq ∉ 在途集即弃，超时 op 的迟到应答不毒化
    // 下一窗）。
    let mut win: [Option<PipeOp>; TCP_PIPE_K] = [None; TCP_PIPE_K];
    let (mut head, mut inflight) = (0usize, 0usize);
    // 五刀①：外来消息（非 Tcp 形/陈 seq）弃置计数——帽内续收，越界
    // （> FOREIGN_DROP_MAX）= 洪泛/协议破缺真病面，loud bail。
    let mut foreign = 0usize;
    // recv_n 批收游标：`[b_next..b_len)` = 已批收未处理的槽
    // （netd_rpc_harvest_n → HARVEST_SLOTS），先于下次 syscall 取用。
    let (mut b_next, mut b_len) = (0usize, 0usize);
    /// 出口收尾 + 返回：先排空批内余槽——余槽必为陈值/外来（本窗已无
    /// 可配对的在途 op，或本窗即弃），取用只为关掉槽内已入表的句柄
    /// （内核已把它们插进本进程句柄表，不走取用即泄漏）；零 recv syscall
    /// ——槽已在内存，只有携句柄槽逐句柄 close。
    macro_rules! leave {
        ($v:expr) => {{
            while b_next < b_len {
                let _ = harvest_slot_take(b_next, &mut []);
                b_next += 1;
            }
            return $v;
        }};
    }
    'win: while sent < n || inflight > 0 {
        // —— issue 相 ——
        // ① BUSY 退避到期：同 seq 重发（请求原文在 echo 前缀——BUSY 即
        //    未入环必无回显覆写）。
        for w in win.iter_mut() {
            if let Some(op) = w {
                if op.retry_dl != 0 && now() >= op.retry_dl {
                    let mut req = [0u8; ndp::RT_SEQ_REQ_MAX];
                    if let Some(rn) =
                        ndp::encode_rt_seq_request(&mut req, &op.echo[..op.len], op.seq)
                    {
                        let _ = netd_rpc_issue(ep.h, &req[..rn]); // 链断留收割相收口
                    }
                    op.retry_dl = 0;
                }
            }
        }
        // ② 空槽 + 余量准入 → 发下一片（seq 形）。
        while inflight < TCP_PIPE_K && sent < n {
            let chunk = (n - sent).min(ndp::TCP_DATA_MAX);
            // 余量准入（P3）：槽缓冲余量 ≥ 在途 + 新片（在途 op 的回显
            // 将全部入槽）——不足时不再 issue，先收割腾位。
            if res_pending(slot) + (inflight + 1) * ndp::TCP_DATA_MAX > RES_MAX {
                break;
            }
            // SAFETY: 调用方缓冲前 n 字节有效（libc 契约）。
            let data = unsafe { core::slice::from_raw_parts(buf.add(sent), chunk) };
            let seq = seq_next();
            let mut req = [0u8; ndp::RT_SEQ_REQ_MAX];
            let rn = match ndp::encode_rt_seq_request(&mut req, data, seq) {
                Some(rn) => rn,
                None => break, // 参数面（chunk ≤ TCP_DATA_MAX 恒过——防御）
            };
            if netd_rpc_issue(ep.h, &req[..rn]).is_none() {
                if inflight == 0 {
                    leave!(WinOut::Err(sent, crate::EIO, true));
                }
                break;
            }
            let i = (head + inflight) % TCP_PIPE_K;
            let mut echo = [0u8; ndp::TCP_DATA_MAX];
            echo[..chunk].copy_from_slice(data);
            win[i] = Some(PipeOp { seq, len: chunk, got: 0, retry_dl: 0, busy_since: 0, echo });
            inflight += 1;
            sent += chunk;
        }
        // —— 收割相前置判据：窗空且全发完 = 收工；窗空但发不出 = 节奏面
        //（首片即不足 = EAGAIN——读写节奏面，调用方先读再写）。
        if inflight == 0 {
            if sent >= n {
                leave!(WinOut::Done(sent));
            }
            leave!(WinOut::Pace(sent));
        }
        // —— harvest 相：帽内等一应答（有 BUSY 待重发时收割帽收到退避
        // 时刻——空等帽不吞重发窗）；seq 配对，陈值弃续收。——
        let mut cap = now() + CAP_SLOW_NS;
        for w in win.iter() {
            if let Some(op) = w {
                if op.retry_dl != 0 && op.retry_dl < cap {
                    cap = op.retry_dl;
                }
            }
        }
        let mut rep = [0u8; ndp::RT_SEQ_REP_MAX];
        // —— 取下一条可解析应答：批内有余量 → 零 syscall 取下一槽；批空 →
        //    recv_n 一次排空一批（帽同上；批幅见函数头注）。外来槽（越幅/
        //    携句柄——非 Tcp 形）弃置续取，计入弃置界。——
        let got = loop {
            if b_next >= b_len {
                let batch = if ep.private { ndp::RT_PIPE_K } else { 1 };
                match netd_rpc_harvest_n(ep.h, cap, batch) {
                    Some(k) => {
                        b_len = k;
                        b_next = 0;
                    }
                    None => {
                        // 帽到：若因退避时刻截短（重发窗到）→ 回 issue 相；真帽到
                        // → 部分写/EIO。
                        let retry_due = win.iter().any(|w| {
                            w.as_ref()
                                .map(|o| o.retry_dl != 0 && now() >= o.retry_dl)
                                == Some(true)
                        });
                        if retry_due {
                            continue 'win;
                        }
                        leave!(WinOut::Err(sent, crate::EIO, true));
                    }
                }
            }
            let i = b_next;
            b_next += 1;
            match harvest_slot_take(i, &mut rep) {
                Some(g) => break g,
                None => {
                    // 五刀①同款：非 Tcp 形外来槽弃置续收；越界 = 真病面 loud。
                    foreign += 1;
                    if foreign > FOREIGN_DROP_MAX {
                        leave!(WinOut::Err(sent, crate::EIO, true));
                    }
                }
            }
        };
        let r = match ndp::parse_tcp_reply(&rep[..got]) {
            Some(r) => r,
            None => {
                // 五刀①：非 Tcp 形外来应答（他请求迟到——共享端活性面）
                // 弃置续收，不 bail 本窗口；越界 = 真病面 loud。
                foreign += 1;
                if foreign > FOREIGN_DROP_MAX {
                    leave!(WinOut::Err(sent, crate::EIO, true));
                }
                continue;
            }
        };
        // seq 配对：命中在途 op 收割；陈值（∉ 在途集——迟到/无 seq 形）
        // 弃置续收（五刀① 起计入弃置界——陈值洪泛同 loud）。
        let hit = (0..TCP_PIPE_K).find(|&i| win[i].as_ref().map(|o| o.seq) == r.seq);
        let Some(i) = hit else {
            foreign += 1;
            if foreign > FOREIGN_DROP_MAX {
                leave!(WinOut::Err(sent, crate::EIO, true));
            }
            continue;
        };
        match r.st {
            ndp::ST_OK => {
                let Some(op) = win[i].as_mut() else { continue };
                if r.data.len() != op.len {
                    // 回显短斤/超长 = 协议破缺（loud 错误面）。
                    leave!(WinOut::Err(sent, crate::EIO, true));
                }
                op.echo[..op.len].copy_from_slice(r.data);
                op.got = op.len;
                op.busy_since = 0;
            }
            ndp::ST_BUSY => {
                // 环/op 容量背压：同 seq 退避重发（1s 节拍，收割帽内）。
                // F87 liveness 帽：自首次 BUSY 起 60s 仍持续背压（vnet 侧
                // ops 环占死/对抗形——TIMEOUT 终局被占死吞掉）→ bail，send
                // 不再无限退避。窗内其余 op 可能仍在途——按放弃收口。
                let Some(op) = win[i].as_mut() else { continue };
                let t = now();
                if op.busy_since == 0 {
                    // now() 读失败返 0 与哨兵同值——t.max(1) 消除首样本
                    // 恰采 0 时的记账顺延面（F107；持续读失败形态由收割
                    // 帽快速 bail 兜底，无 liveness 洞）。
                    op.busy_since = t.max(1);
                } else if t >= op.busy_since + BUSY_CAP_NS {
                    leave!(WinOut::Err(sent, crate::EIO, true));
                }
                op.retry_dl = t + POLL_TICK_NS;
                continue;
            }
            st => {
                // TIMEOUT/BAD 等 op 级错误：状态应答即了结，不是放弃。
                leave!(WinOut::Err(sent, sock_rpc_errno(SockOp::Send, st), false));
            }
        }
        // —— 队头收割入槽（按 op 序——回显流序不变式）。——
        while inflight > 0 {
            let done = match &win[head] {
                Some(op) => op.got == op.len && op.retry_dl == 0,
                None => false,
            };
            if !done {
                break;
            }
            let op = win[head].take().unwrap();
            res_append(slot, &op.echo[..op.len]);
            head = (head + 1) % TCP_PIPE_K;
            inflight -= 1;
        }
    }
    leave!(WinOut::Done(sent))
}

/// Server 臂大块 RT 的 VMO 形（op10）单片：本体 vmo_write 预填 →
/// duplicate(READ|WRITE|TRANSFER) 别名随行（netdproto 定长帧）→ 4B
/// `[st][dlen][seq]`——seq 恒回携（Server 臂填 0），OK dlen = 受纳载荷
/// 全等回显（判形配对——4B 外来 POLL 应答同幅不可辨的收窄面：需 dlen
/// 全等才过检，误伤残机率再降一档；非 OK 恒零 dlen = 解析器烘焙线）。
/// Ok(Some(k)) = k 字节已发；Ok(None) = 通道不可用（旧 netd 拒形已记忆
/// 永久回退 / 本地建制失败瞬态——真旧 netd 下 op10 未被执行，legacy
/// 重发零重复；首探窗误读形下 op10 可能已执行=线上重复（窄面，审查记档）；
/// Err = RPC 链断帽到（EIO，**不重发**——请求可能仍在途；且 Err 后单例
/// VMO 视为仍被在途请求借用——下一次 VMO 形 op 覆写偏 0 会使迟出队的旧
/// 请求读到新载荷（静默流损坏窄面，TCG 帽到形触发——文档化残余，加固
/// 归后续：Err 后一次成功 RPC 完成收割才复用 VMO 形））/
/// op 级错码。
fn rt_vmo_chunk(sid: u32, data: &[u8]) -> Result<Option<usize>, c_int> {
    if data.is_empty() || data.len() > VMO_CAP {
        return Err(crate::EIO); // 防御（调用方几何保证不达）
    }
    if !vmo_ensure() {
        return Ok(None);
    }
    let vmo = vmo_h();
    if berry_vmo_write(vmo, data.as_ptr(), 0, data.len()) != 0 {
        return Ok(None); // 内核面瞬态——不记忆，legacy 本趟
    }
    let mut dup: Handle = 0;
    if berry_handle_duplicate(vmo, RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER, &mut dup) != 0 {
        return Ok(None); // 表满/瞬态——不记忆，legacy 本趟
    }
    let mut req = [0u8; ndp::RT_VMO_REQ_LEN];
    // Server 臂命名 RT 无 seq——恒填 0（应答 seq 回显配对面）。
    let rn = match ndp::encode_rt_vmo_request(&mut req, data.len() as u16, 0, sid) {
        Some(n) => n,
        None => {
            let _ = berry_handle_close(dup);
            return Err(crate::EIO); // sid/dlen 域外——防御（dsid ∈ 1..=8 恒过）
        }
    };
    let echo = data.len() as u16;
    let mut rep = [0u8; ndp::RT_VMO_REP_LEN];
    let v = netd_vmo_rpc(
        &req[..rn],
        dup,
        CAP_SLOW_NS, // RT 形慢 op 帽（legacy Roundtrip 同值）
        |b| {
            match ndp::parse_rt_vmo_reply(b) {
                // seq 回显 = 配对令牌（Server 臂恒 0）；OK 需 dlen 全等
                // 回显，非 OK 恒零 dlen（解析器烘焙线）。
                Some((st, dlen, seq)) if seq == 0 => st != ndp::ST_OK || dlen == echo,
                _ => false,
            }
        },
        &mut rep,
    )
    .map_err(|_| crate::EIO)?;
    match v {
        VmoHarvest::OldNetd => {
            // SAFETY: 单线程 static mut 直写。
            unsafe { VMO_PROBE = 2; }
            return Ok(None);
        }
        VmoHarvest::Frame => {
            // SAFETY: 同上。4B 形已证 netd 识 op10。
            unsafe { VMO_PROBE = 1; }
        }
    }
    // judge 已过烘焙线（恰长/st 域/零值律/seq 配对）——解包必 Some。
    let (st, _, _) = ndp::parse_rt_vmo_reply(&rep).ok_or(crate::EIO)?;
    if st == ndp::ST_OK {
        Ok(Some(data.len()))
    } else {
        Err(sock_rpc_errno(SockOp::Send, st))
    }
}

/// Client 臂 K 窗 seq 发号器（滚动 u8；单线程 static mut 直写——本模块
/// 单线程 ABI 口径）。回绕距 256 ≫ K=3：同 seq 复用需 256 op 间隔，迟到
/// 应答窗口（vnet 内帽 60s）内结构性无碰撞。
fn seq_next() -> u8 {
    // SAFETY: 单线程读写。
    static mut SEQ: u8 = 0;
    unsafe {
        SEQ = SEQ.wrapping_add(1);
        SEQ
    }
}

/// `recv(2)` / read 链尾（sock_recv）：按 kind 分形——
/// - Client：槽缓冲（send 的回显随行）优先；空 → EAGAIN（v1 客户端无
///   独立收面——session-0 无 POLL/DRAIN，阻塞档同返：文档化取舍）；
/// - Server：DRAIN-first 收割 + POLL 冷节拍/EOF 面（A' 案，e 门解锁——
///   RPC 热路径去 POLL）——槽缓冲排空后 DRAIN 循环（填满用户缓冲或抽干
///   会话缓冲，任一轮得手即部分返），零收成才一次 POLL 查旗：CLOSED 旗
///   = 余量续 drain 收尾后 EOF（0）；NOSESSION（会话已收口）= EOF（0）；
///   非阻塞零收 → EAGAIN；
/// - Unconnected/Listen → EPIPE。
pub(crate) fn sock_recv(fd: c_int, buf: *mut u8, n: usize) -> ssize_t {
    let e = match sock_entry(fd) {
        Some(e) => e,
        None => return err_ret(crate::EBADF) as ssize_t,
    };
    if n == 0 {
        return 0; // POSIX recv 零长读 = 0（不触 RPC）
    }
    let slot = slot_of(fd);
    match e.kind {
        SockKind::Unconnected | SockKind::Listen => err_ret(crate::EPIPE) as ssize_t,
        SockKind::Client => {
            // SAFETY: 调用方缓冲前 n 字节可写（libc 契约）。
            let out = unsafe { core::slice::from_raw_parts_mut(buf, n) };
            let c = res_take(slot, out);
            if c > 0 {
                return c as ssize_t;
            }
            err_ret(crate::EAGAIN) as ssize_t
        }
        SockKind::Server => {
            // 槽缓冲优先（上一轮 DRAIN 短读余量）。
            // SAFETY: 同上。
            let out = unsafe { core::slice::from_raw_parts_mut(buf, n) };
            let c = res_take(slot, out);
            if c > 0 {
                return c as ssize_t;
            }
            // A' 案 DRAIN-first（e 门解锁——热路径去 POLL）：先 DRAIN 循环
            // 填满用户缓冲或抽干会话缓冲（任一轮 k>0 落袋 = POSIX 部分
            // 返），零收成才发一次 POLL 查旗（冷节拍/EOF 面）——数据在途
            // 的单次 recv 零 POLL（旧形每 op POLL+DRAIN 双 RPC 量子）。
            let mut got = 0usize;
            // 防御帽（审查 P3）：continue 支（CLOSED 带余量 / Live 泵窗入数）
            // 的连续零收计数——「串行 DRAIN 必非零」约定是文档面保证（单
            // 消费者+Closed 后无补给三重论证），若未来 dup/fork 共享 sid 破
            // 约定，帽 3 连零收按现刻态出（EOF/部分返），防不饱和小自旋。
            let mut zero_streak = 0u8;
            loop {
                match drain_once(e.sid, slot, &mut out[got..]) {
                    Ok(k) if k > 0 => {
                        got += k;
                        zero_streak = 0;
                        if got == out.len() {
                            // 用户缓冲满 = 部分返（会话余量下轮收）。
                            return got as ssize_t;
                        }
                        // 用户缓冲有余：续 DRAIN（余量入槽只发生在缓冲恰
                        // 满形——此支槽恒空，drain_once 前置不变量保持）。
                    }
                    Ok(_) => match rpc_poll(e.sid) {
                        // k==0 冷节拍：一次 POLL 查旗定 EOF / 续候。
                        Ok(PollState::Gone) => {
                            // 会话已收口 = EOF（已收量先行部分返）。
                            return got as ssize_t;
                        }
                        Ok(PollState::Live { flags, rbytes }) => {
                            if flags & ndp::POLL_FLAG_CLOSED != 0 {
                                if rbytes > 0 && zero_streak < 3 {
                                    zero_streak += 1;
                                    // 对端收口带余量：槽仍 Data，续 DRAIN
                                    // 收尾量（余量尽后下轮冷节拍收 EOF）。
                                    continue;
                                }
                                // 对端收口余量尽（或帽到）= EOF（got>0
                                // 部分返先行）。
                                return got as ssize_t;
                            }
                            if rbytes > 0 && zero_streak < 3 {
                                // 泵窗入数（drain-0 后应答窗间数据到）：
                                // POLL 已见可读即回 DRAIN——旧形同款立即
                                // 返数据，不浪费一拍（审查 F1 修）。
                                zero_streak += 1;
                                continue;
                            }
                            if got > 0 {
                                // 已收量在手 = 部分返（EAGAIN/阻塞只属零收）。
                                return got as ssize_t;
                            }
                            if e.nonblock {
                                return err_ret(crate::EAGAIN) as ssize_t;
                            }
                            sleep_tick();
                        }
                        Err(errno) => {
                            // 已收量先行（审查 P2 修：禁把已抽走的字节随
                            // -1 蒸发——vnet 侧 rx_drain 已消费,丢 got=
                            // 静默流空洞;同 send 侧「已发部分→部分返」纪律）。
                            if got > 0 {
                                return got as ssize_t;
                            }
                            return err_ret(errno) as ssize_t;
                        }
                    },
                    Err(errno) => {
                        // DRAIN 错误面（审查 P2 修×2）：got>0 部分返先行；
                        // 零收的 ST_BAD（EIO 映射）面——Free 槽 drain 报
                        // BAD 而旧形 poll 首步报 Gone(EOF)，语义漂移以
                        // POLL 复核闭合：Gone=EOF 零返,余者原错误 loud。
                        if got > 0 {
                            return got as ssize_t;
                        }
                        if errno == crate::EIO {
                            if let Ok(PollState::Gone) = rpc_poll(e.sid) {
                                return 0;
                            }
                        }
                        return err_ret(errno) as ssize_t;
                    }
                }
            }
        }
    }
}

/// 单次 DRAIN 收割（VMO 形优先的分派器）。VMO 形准入两门：①全局探针
/// 非「永久回退」；②收割容量几何门 `out.len() + RES_MAX ≥ VMO_CAP`——
/// 2048 单割幅的「无弃字节」契约：溢出槽余量 = take − out 幅 ≤ RES_MAX
/// 且槽恒空必容（legacy 形 250 幅恒容的 VMO 版不变量；服务端单割幅无
/// 请求侧帽域，割多少只能收多少——小缓冲落 legacy 零风险，e 臂 16384
/// 缓冲常态过门）。旧 netd 拒形 → 永久回退（每进程一次）；本地建制
/// 失败（瞬态）本趟 legacy。k == 0 = 会话缓冲现刻空的诚实零收（两形
/// 同义——冷节拍信号，vnet 侧 DRAIN 臂口径明文「0 是调用方节奏面诚实
/// 值非协议错」（drivers/bins/vnet/src/main.rs:1131-1139）；旧不变量
/// 「POLL 报 rbytes>0 后 DRAIN 零收 = 协议破缺」随 recv 热路径去 POLL
/// 溶解）。死 sid 不入零收支：ST_BAD 经错误面 loud。
fn drain_once(sid: u32, slot: usize, out: &mut [u8]) -> Result<usize, c_int> {
    // SAFETY: 只读探针态（单线程）。
    if unsafe { VMO_PROBE } != 2 && out.len() + RES_MAX >= VMO_CAP {
        match drain_vmo(sid, slot, out) {
            Ok(Some(k)) => return Ok(k),
            Ok(None) => {} // 旧 netd（已记忆永久回退）/本地瞬态——落 legacy
            Err(errno) => return Err(errno),
        }
    }
    drain_inline(sid, slot, out)
}

/// legacy inline DRAIN 旧形（A' 案原身）：应答数据直拷用户缓冲（截
/// min），余量入槽缓冲（此时槽缓冲恒空——recv 首步已排空，k ≤ 250 恒
/// 被 out+槽容纳）。死 sid 不入零收支：ST_BAD 经 rpc_data 错误面 loud。
fn drain_inline(sid: u32, slot: usize, out: &mut [u8]) -> Result<usize, c_int> {
    let mut tmp = [0u8; RES_MAX];
    let k = rpc_data(SockOp::Recv, ndp::TcpSReq::Drain, sid, CAP_FAST_NS, &mut tmp)?;
    if k == 0 {
        return Ok(0);
    }
    let c = k.min(out.len());
    out[..c].copy_from_slice(&tmp[..c]);
    if k > c {
        res_append(slot, &tmp[c..k]);
    }
    Ok(c)
}

/// VMO 形 DRAIN（op9）单片：duplicate(READ|WRITE|TRANSFER) 别名随行
/// （netdproto 定长帧）→ 3B `[st][dlen]` → 本体 vmo_read(take) → 入用户
/// 缓冲、余量入槽（容量门几何保证余量 ≤ RES_MAX 且槽恒空）。Ok(Some(k))
/// = 直入用户缓冲 k 字节；Ok(None) = 通道不可用（旧 netd 拒形已记忆
/// 永久回退 / 本地建制失败瞬态——op9 未被执行或被域外拒，legacy 重割
/// 安全）；Err = RPC 链断帽到（EIO）/ op 级错码（sock_rpc_errno）。
/// vmo_read 失败面 EIO loud 不可回退——数据已被服务侧从会话收割进
/// VMO，legacy 重割 = 流空洞。
fn drain_vmo(sid: u32, slot: usize, out: &mut [u8]) -> Result<Option<usize>, c_int> {
    if !vmo_ensure() {
        return Ok(None);
    }
    let mut dup: Handle = 0;
    if berry_handle_duplicate(vmo_h(), RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER, &mut dup) != 0 {
        return Ok(None); // 表满/瞬态——不记忆，legacy 本趟
    }
    let mut req = [0u8; ndp::DRAIN_VMO_REQ_LEN];
    let rn = match ndp::encode_drain_vmo_request(&mut req, sid) {
        Some(n) => n,
        None => {
            let _ = berry_handle_close(dup);
            return Err(crate::EIO); // sid 域外——防御（dsid ∈ 1..=8 恒过）
        }
    };
    let mut rep = [0u8; ndp::VMO_REP_LEN];
    let v = netd_vmo_rpc(
        &req[..rn],
        dup,
        CAP_FAST_NS, // DRAIN 快 op 帽（legacy drain 同值）
        // 3B 形判形 = netdproto 解析器烘焙线（恰长/st 域/非 OK 零 dlen）。
        // 3B 外来与 v1 tcp 形 1 数据字节 `[st][1][x]` 结构巧合（netdproto
        // 契约块注记的跨面歧义）——严格串行下不跨面解析即无歧义；弃置
        // 陈应答撞形 = 误伤一次面（文档化残余）。
        |b| ndp::parse_tcp_reply_vmo(b).is_some(),
        &mut rep,
    )
    .map_err(|_| crate::EIO)?;
    match v {
        VmoHarvest::OldNetd => {
            // SAFETY: 单线程 static mut 直写。
            unsafe { VMO_PROBE = 2; }
            return Ok(None);
        }
        VmoHarvest::Frame => {
            // SAFETY: 同上。3B 形已证 netd 识 op9。
            unsafe { VMO_PROBE = 1; }
        }
    }
    // judge 已过烘焙线——解包必 Some。
    let (st, dlen) = ndp::parse_tcp_reply_vmo(&rep).ok_or(crate::EIO)?;
    if st == ndp::ST_NOSESSION {
        // 会话已收口 = EOF 语义位（Poll 族同码）：零收落冷节拍——sock_recv
        // 的 POLL 复核收口 Gone→EOF，legacy ST_BAD→EIO→复核 Gone 同归。
        return Ok(Some(0));
    }
    if st != ndp::ST_OK {
        return Err(sock_rpc_errno(SockOp::Recv, st));
    }
    let take = dlen as usize;
    if take == 0 {
        return Ok(Some(0)); // 冷节拍诚实零收（legacy k==0 同义；服务侧零收不触 VMO）
    }
    if take > VMO_CAP {
        return Err(crate::EIO); // 幅超 VMO——协议破缺 loud（vmo_read 越界前拦）
    }
    let mut tmp = [0u8; VMO_CAP];
    if berry_vmo_read(vmo_h(), tmp.as_mut_ptr(), 0, take) != 0 {
        return Err(crate::EIO); // 收割已消费——loud，禁 legacy 重割
    }
    let c = take.min(out.len());
    out[..c].copy_from_slice(&tmp[..c]);
    if take > c {
        // 容量门几何：take − out 幅 ≤ RES_MAX，槽恒空（drain_once 前置
        // 不变量）必容。
        res_append(slot, &tmp[c..take]);
    }
    Ok(Some(c))
}

/// `send(2)`：flags 只收 MSG_NOSIGNAL（v1 无信号面 = 语义恒真）；其余
/// MSG_* → EINVAL（MSG_OOB/PEAK 类谎报必致协议错位）。
#[no_mangle]
pub unsafe extern "C" fn send(fd: c_int, buf: *const c_void, n: usize, flags: c_int) -> ssize_t {
    const MSG_NOSIGNAL: c_int = 0x4000; // Linux/musl 同值
    if flags & !MSG_NOSIGNAL != 0 {
        return err_ret(crate::EINVAL) as ssize_t;
    }
    sock_send(fd, buf as *const u8, n)
}

/// `recv(2)`：flags v1 零容忍（MSG_PEEK/DONTWAIT 谎报必致消费面错位）。
#[no_mangle]
pub unsafe extern "C" fn recv(fd: c_int, buf: *mut c_void, n: usize, flags: c_int) -> ssize_t {
    if flags != 0 {
        return err_ret(crate::EINVAL) as ssize_t;
    }
    sock_recv(fd, buf as *mut u8, n)
}

/// close 链尾（io.rs close 分派）：摘表 + 槽缓冲清 + best-effort CLOSE
/// RPC（Client = legacy 恰长形、Listen/Server = 命名形；netd 缺席跳过、
/// RPC 失败不恋战——vnet close_sid 帽到自释槽，POSIX close 恒收口本地
/// fd 面）。返回恒 0。
pub(crate) fn sock_close(fd: c_int) -> c_int {
    // SAFETY: take = 摘表（单线程）。
    let e = match unsafe { SOCKETS.take(fd) } {
        Some(e) => e,
        None => return err_ret(crate::EBADF),
    };
    res_clear(slot_of(fd));
    if e.kind != SockKind::Unconnected && crate::io::netd_h() != 0 {
        let _ = rpc_st(SockOp::Close, ndp::TcpSReq::Close, e.sid, CAP_SLOW_NS);
    }
    0
}

/// poll 链尾（stubs.rs poll 的 socket 项）：单 fd 快照 → revents。
/// Listen fd 恒 0（accept 就绪不建模——wire 无此面，v1 文档化）；Client
/// = 槽缓冲就绪 POLLIN + 恒 POLLOUT（RPC 发送面常开）；Server = POLL
/// 快照经 `poll_revents`（fsclient 钉板）；Gone → POLLIN|POLLHUP；链断
/// → POLLERR（恒报位）。
pub(crate) fn sock_poll_one(fd: c_int, events: i16) -> i16 {
    let e = match sock_entry(fd) {
        Some(e) => e,
        None => return 0,
    };
    let always = events | POLLERR | POLLHUP | berry_fsclient::POLLNVAL;
    match e.kind {
        SockKind::Listen => 0,
        SockKind::Unconnected => POLLOUT & always,
        SockKind::Client => {
            let mut r = POLLOUT;
            if res_pending(slot_of(fd)) > 0 {
                r |= POLLIN;
            }
            r & always
        }
        SockKind::Server => match rpc_poll(e.sid) {
            Ok(PollState::Live { flags, rbytes }) => poll_revents(flags, rbytes, events),
            Ok(PollState::Gone) => (POLLIN | POLLHUP) & always,
            Err(_) => POLLERR,
        },
    }
}

// —— epoll 真实现（A4-1，docs/事件循环A4设计草案-v1.0.md §3.1/§3.2——epoll
//    fd 皮 + interest 注册 + wait 三档节拍循环；语义蓝本 berry-poll：
//    LT / poll-first / timeout 三档，对象面 = socket fd 快照）——

/// epoll fd 段归属谓词（io.rs read/write/writev/close 分派面——fd 四段
/// （console 别名/fs/socket/epoll）区间排他，段内空槽由各入口收口）。
pub(crate) fn epoll_valid(fd: c_int) -> bool {
    (EPOLL_FD_BASE..EPOLL_FD_BASE + EPOLL_FD_MAX as c_int).contains(&fd)
}

/// epoll 事件出参结构：**Linux UAPI packed 12B**（events@0 u32 +
/// data@4 u64）——glibc/musl 全 arch 同款 `__attribute__((packed))`；
/// 草案 §3.3「aarch64 自然对齐 16B」预判被首查推翻（§7 沿革修正）。C-2a
/// Stat 布局案同族执法：下方 offset_of 编译期钉板（「同尺寸不同字段序 =
/// 最阴的静默错」）。字段访问只走值存取（packed 字段禁引用）。
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct EpollEvent {
    pub events: u32,
    pub data: u64,
}

const _: () = assert!(core::mem::size_of::<EpollEvent>() == 12);
const _: () = assert!(core::mem::offset_of!(EpollEvent, events) == 0);
const _: () = assert!(core::mem::offset_of!(EpollEvent, data) == 4);

/// epoll 表静态实例（SOCKETS 同款——单线程，lib.rs ABI 口径）。
static mut EPOLLS: EpollTable = EpollTable::new();

/// EpollCtlErr → errno 映射（fsclient 表面错误与 errno 两层——
/// sock_rpc_errno 同先例）。
fn epoll_ctl_errno(e: EpollCtlErr) -> c_int {
    match e {
        EpollCtlErr::BadFd => crate::EBADF,
        EpollCtlErr::OpBad | EpollCtlErr::NotSock | EpollCtlErr::Mask => crate::EINVAL,
        EpollCtlErr::Exists => crate::EEXIST,
        EpollCtlErr::Noent => crate::ENOENT,
        EpollCtlErr::Full => crate::ENOSPC,
    }
}

/// epoll_create1（A4-1 真身）：flags 只认 0——EPOLL_CLOEXEC v1 无 exec
/// 面诚实拒 EINVAL（收下不执法是谎报）；alloc 满表 EMFILE（4 槽 23..=26）。
#[no_mangle]
pub unsafe extern "C" fn epoll_create1(flags: c_int) -> c_int {
    if flags != 0 {
        return err_ret(crate::EINVAL);
    }
    // SAFETY: 单线程 static mut（SOCKETS 同款）。
    match unsafe { EPOLLS.alloc() } {
        Some(fd) => fd,
        None => err_ret(crate::EMFILE),
    }
}

/// epoll_ctl（A4-1 真身）：ADD/MOD/DEL 三 op。ADD/MOD 必须携 event
/// （NULL → EFAULT）；DEL 的 event POSIX 忽略（v1 同）；epfd 域检在
/// event 解引用**前**（EBADF 优先序——4-2「坏 handle 优先」同款）。
/// target 白名单/掩码/撞槽/帽全在表内执法（fsclient host 钉板）。
#[no_mangle]
pub unsafe extern "C" fn epoll_ctl(
    epfd: c_int,
    op: c_int,
    fd: c_int,
    event: *const EpollEvent,
) -> c_int {
    if !epoll_valid(epfd) {
        return err_ret(crate::EBADF);
    }
    let (events, data) = if op == EPOLL_CTL_DEL {
        (0, 0)
    } else if event.is_null() {
        return err_ret(crate::EFAULT);
    } else {
        // SAFETY: libc 契约——非 NULL 即有效 epoll_event；packed 读 =
        // 字段值拷贝（无字段引用）。
        let e = unsafe { &*event };
        (e.events, e.data)
    };
    // SAFETY: 单线程。
    match unsafe { EPOLLS.ctl(epfd, op, fd, events, data) } {
        Ok(()) => 0,
        Err(e) => err_ret(epoll_ctl_errno(e)),
    }
}

/// epoll_wait（A4-1 真身）：快照 + 节拍循环。**LT 语义** = 每轮全量
/// 复报（berry-poll 同款免费——静态 interest 无消费即再报）；**timeout
/// 三档**：0 = 纯快照立即返；-1 = 无帽节拍循环（v1 无跨线程 ctl 唤醒
/// 面，1s 粒度文档化）；>0 = ms→ns deadline 到帽返 0（POSIX 超时 = 0
/// 事件成功返）。快照源 = 逐 interest 项 `sock_poll_one`（EPOLL↔POLL
/// 位数值同源 fsclient const 对拍钉板——i16 revents 直转 u32 零换算）；
/// interest 中 fd 已 close（socket 表不在册）→ 该项报 EPOLLERR|
/// EPOLLHUP（POSIX 近似——真实 epoll 由内核摘 interest，v1 无生命周
/// 期联动，fd 号复用风险 v1 文档化，草案 §3.2）。命中项 events = re
/// 掩码档 + data 原样透传；就绪数超 cap 截断（LT 下轮复报）。
#[no_mangle]
pub unsafe extern "C" fn epoll_wait(
    epfd: c_int,
    events: *mut EpollEvent,
    maxevents: c_int,
    timeout: c_int,
) -> c_int {
    // errno 优先序（Linux 同款）：EBADF → EINVAL → EFAULT。
    if !epoll_valid(epfd) {
        return err_ret(crate::EBADF);
    }
    if maxevents <= 0 {
        return err_ret(crate::EINVAL);
    }
    if events.is_null() {
        return err_ret(crate::EFAULT);
    }
    // SAFETY: 单线程值快照（wait 循环持副本——与表后续变更解耦）。
    let interest = match unsafe { EPOLLS.snapshot(epfd) } {
        Some(i) => i,
        None => return err_ret(crate::EBADF),
    };
    let cap = core::cmp::min(maxevents as usize, berry_fsclient::EPOLL_ITEMS_MAX);
    let deadline = if timeout > 0 {
        Some(now() + timeout as u64 * 1_000_000)
    } else {
        None
    };
    loop {
        let mut n = 0usize;
        for it in interest.iter().flatten() {
            let re: u32 = if sock_valid(it.fd) {
                // 订阅掩码 u32 白名单位（≤0x10）→ i16 无损；re 非负位
                // 域（≤0x3F）→ u32 直转。
                sock_poll_one(it.fd, it.events as i16) as u32
            } else {
                EPOLLERR | EPOLLHUP
            };
            if re != 0 && n < cap {
                // SAFETY: 出参区（libc 契约；n < cap ≤ maxevents 界
                // 内）；packed 写 = 字段值存取（无字段引用）。
                let slot = unsafe { &mut *events.add(n) };
                slot.events = re;
                slot.data = it.data;
                n += 1;
            }
            if n == cap {
                break;
            }
        }
        if n > 0 {
            return n as c_int;
        }
        match timeout {
            0 => return 0,
            -1 => {}
            _ => {
                if now() >= deadline.unwrap_or(u64::MAX) {
                    return 0;
                }
            }
        }
        // 1s 节拍重快照（accept-wait/data-wait 同款底座）。
        sleep_tick();
    }
}

/// close 链尾（io.rs close 的 epoll 段）：释槽 + interest 全清（wait 侧
/// 持值快照，无悬挂面）；不在册（段内空槽）→ EBADF。
pub(crate) fn epoll_close(fd: c_int) -> c_int {
    // SAFETY: 单线程。
    if unsafe { EPOLLS.free(fd) } {
        0
    } else {
        err_ret(crate::EBADF)
    }
}

// —— getaddrinfo/freeaddrinfo 真实现（IP 字面量档，草案 §3.3）——

/// C 字符串 → 字节切片（止于首 NUL；strlen 同 crate 单源）。
unsafe fn cstr<'a>(p: *const c_char) -> &'a [u8] {
    // SAFETY: 调用方保证 NUL 终结（C 契约）。
    unsafe { core::slice::from_raw_parts(p as *const u8, crate::strmem::strlen(p)) }
}

/// service → 端口（host 序）：NULL = 0（不解析端口，sin_port=0）；十
/// 进制（前导零按十进制——strtoul 基 10 口径）、值 ≤65535；空串/非数字/
/// 超域 = None（EAI_SERVICE——v1 无 getservbyname，服务名档拒）。
fn parse_port(service: *const c_char) -> Option<u16> {
    if service.is_null() {
        return Some(0);
    }
    // SAFETY: C 字符串契约。
    let s = unsafe { cstr(service) };
    if s.is_empty() {
        return None;
    }
    let mut v: u32 = 0;
    for &c in s {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v * 10 + u32::from(c - b'0');
        if v > 65535 {
            return None;
        }
    }
    Some(v as u16)
}

/// getaddrinfo（真实现·IP 字面量快路 + DNS 慢路，A4-2）：node 先试点分
/// 四段 IPv4 字面量（musl 语义：字面量自消化不走 DNS——现状零漂移按
/// 构造）；miss 且名字过预检（[`dns_name_ok`]——非法/超长 → EAI_NONAME
/// 纯本地拒零发包）→ netd `OP_DNS_QUERY` RPC（netd gift 缺席 = 静默门
/// EAI_NONAME——拓扑降级同 evs/skt，EFI/无盘路行为与现状零漂移按构造；
/// 应答错码 [`dns_rpc_eai`] 全表——ST_TIMEOUT → EAI_AGAIN）。node NULL
/// → EAI_NONAME（AI_PASSIVE 0.0.0.0 档 v1 不做，std::net 消费面不走此
/// 形，文档化）。hints 域检：family ∈ {AF_INET, 0}（外 → EAI_FAMILY）、
/// socktype ∈ {SOCK_STREAM, 0}（外 → EAI_SERVICE——musl 对不支持
/// socktype 用此码）；AI_* flags v1 忽略（ai_canonname 恒 NULL）。结果 =
/// 单节点链（malloc ai 48B + sa 16B；任一失败释放已分配块 → EAI_MEMORY，
/// 无泄漏路径）。成功 0 且 `*res` 指链头。
#[no_mangle]
pub unsafe extern "C" fn getaddrinfo(
    node: *const c_char,
    service: *const c_char,
    hints: *const AddrInfo,
    res: *mut *mut AddrInfo,
) -> c_int {
    // SAFETY: 出参写点（libc 契约：错误路径也置 NULL）。
    unsafe { *res = core::ptr::null_mut() };
    if node.is_null() {
        return crate::EAI_NONAME;
    }
    if !hints.is_null() {
        // SAFETY: hints 指调用方 AddrInfo（libc 契约）。
        let h = unsafe { &*hints };
        if h.ai_family != 0 && h.ai_family != AF_INET {
            return crate::EAI_FAMILY;
        }
        if h.ai_socktype != 0 && h.ai_socktype != SOCK_STREAM {
            return crate::EAI_SERVICE;
        }
    }
    // SAFETY: C 字符串契约。
    let name = unsafe { cstr(node) };
    let addr = match parse_ipv4(name) {
        Some(a) => a, // 快路命中：字面量自消化零 RPC
        None => {
            // DNS 慢路（A4-2）：预检本地拒 → 静默门 → RPC + 错码全表。
            if !dns_name_ok(name) {
                return crate::EAI_NONAME;
            }
            if crate::io::netd_h() == 0 {
                return crate::EAI_NONAME; // 拓扑降级（同 evs/skt 静默门）
            }
            match dns_query(name) {
                Ok(octets) => u32::from_be_bytes(octets),
                Err(eai) => return eai,
            }
        }
    };
    let port = match parse_port(service) {
        Some(p) => p,
        None => return crate::EAI_SERVICE,
    };
    let ai = crate::alloc::malloc(core::mem::size_of::<AddrInfo>()) as *mut AddrInfo;
    if ai.is_null() {
        return crate::EAI_MEMORY;
    }
    let sa = crate::alloc::malloc(core::mem::size_of::<SockAddrIn>()) as *mut SockAddrIn;
    if sa.is_null() {
        crate::alloc::free(ai as *mut c_void);
        return crate::EAI_MEMORY;
    }
    // SAFETY: malloc 返回块 ≥16B 对齐（alloc.rs 堆口径）——指针字段对齐
    // 达标；两块均为本调用私有（未逃逸），全字段初始化无读未定义。
    unsafe {
        *sa = SockAddrIn {
            sin_family: AF_INET as sa_family_t,
            sin_port: htons(port),
            sin_addr: htonl(addr),
            sin_zero: [0; 8],
        };
        *ai = AddrInfo {
            ai_flags: 0,
            ai_family: AF_INET,
            ai_socktype: SOCK_STREAM,
            ai_protocol: IPPROTO_TCP,
            ai_addrlen: core::mem::size_of::<SockAddrIn>() as u32,
            __pad: 0,
            ai_addr: sa as *mut SockAddr,
            ai_canonname: core::ptr::null_mut(),
            ai_next: core::ptr::null_mut(),
        };
        *res = ai;
    }
    0
}

/// freeaddrinfo（真实现·链释放）：沿 ai_next 逐节点释放——每节点先取
/// next 再 free（UAF 防线）、先 free ai_addr 再 free 本体；free(NULL)
/// no-op（alloc.rs 在册）。NULL 入参 = 空循环。与 getaddrinfo 的 malloc
/// 面严格对偶。
#[no_mangle]
pub unsafe extern "C" fn freeaddrinfo(ai: *mut AddrInfo) {
    let mut p = ai;
    while !p.is_null() {
        // SAFETY: p 指本链节点（getaddrinfo 产物或 NULL——libc 契约）；
        // 先取 next/addr 再释放本节点。
        unsafe {
            let next = (*p).ai_next;
            let addr = (*p).ai_addr;
            crate::alloc::free(addr as *mut c_void);
            crate::alloc::free(p as *mut c_void);
            p = next;
        }
    }
}
