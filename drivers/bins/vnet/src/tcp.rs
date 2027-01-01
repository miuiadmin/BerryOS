//! vnet TCP 会话驱动（T-c 自验 + T-d 服务化共用——「不长第二套」，
//! `docs/TCP栈设计草案-v1.0.md` §3/§8）：guest 主动 connect SLIRP 宿主回显
//! 服务——10.0.2.2 = host 本机（QEMU user 网标准，guest 主动出站由 SLIRP
//! 转发宿主 127.0.0.1 同端口，**不用 hostfwd**——那是 host 连 guest 的反向
//! 面 v2）；宿主侧 = `tools/echod.py`（smoke/justfile 起，被动关闭——client
//! 恰好验主动关闭全路径）。
//!
//! 分工（§3 分层裁决）：berry-tcp 状态机管状态与序号推进，本模块管 IO——
//! Action 翻译成 tx_send、入段经四元组过滤翻译成 TcpSeg、RTO/TIME_WAIT
//! 定时由 now() 驱动（纯函数层不吃时钟）。组帧照 dns_roundtrip 家族：TCP
//! 段先进独立栈缓冲，再 eth/IP 层层包裹进 IOB（独立缓冲无借用冲突、无自
//! 重叠搬移——A-7「组帧在位就不要再搬」纪律）。
//!
//! [`Sess`] = 一次会话的完整生命周期（connect 握手 → N × roundtrip →
//! shutdown 挥手）：`selftest`（`TCP ok echo=64`）与 serve() 的 TCP 三 op
//! （T-d）同一驱动。定时面：RTO 挂臂（二刀臂语义 = 覆盖全环最晚段尾——
//! Syn/Data/Fin 出段即重挂、臂端只进不退；对账 = snd_una wrapping 覆盖臂
//! 尾或 state==Closed 即清——LastAck 例外：FIN 的 ACK 走 on_seg_lastack
//! 不推进 snd_una，靠 Closed 兜）+ TIME_WAIT 2s（**每步按状态重挂**——
//! v1 环境窗内唯一合法到达帧 = 重复 FIN 本就应重挂，杂散/被四元组过滤跳过
//! 的段重挂无害且各相位帽兜底）。重传载荷源 = [`Sess`] 的 tx 发送暂存
//!（op 首段整批拷入、重发按 (seq−tx_seq0) 切片；环空即失效——berry-tcp
//! 维持零拷贝纯状态机，载荷归属本 IO 层）。
//!
//! ---------- 会话表（A2-2 段③：LISTEN/ACCEPT/POLL + hostfwd 入站）----------
//!
//! [`TcpMux`] = 单收发线程的会话多路复用表（槽 = netdproto sid 域
//! 1..=TCP_SESSIONS_MAX）：Listen 口 + 被动打开（Pending→Ready）+ 已接
//! 受（Data）三类并存，[`route_seg`] 对每帧先四元组配既有会话、无匹配再
//! SYN×Listen 口被动打开（accept 帽满/无空槽 → 丢——TCP 规范不应答即
//! 丢）。**单线程互锁的结构性解**：客户端阻塞等握手（等对端 SYN-ACK）与
//! 服务端被动打开（等对端 SYN）在单线程里互为前置——入站自验
//! （[`listen_selftest`]，`LSN ok n=7`）把**全部会话（含客户端）进表**，
//! 由 [`drive_until`] 泵统一驱动（收帧路由 + RTO/TIME_WAIT 定时）；同一
//! 泵在 serve() 空闲窗步进（hostfwd 入站不等 client RPC——POLL 拉模型的
//! 服务端活性面）。阻塞法（connect/roundtrip/shutdown）保留给 session-0
//! legacy 面，其 step() 的非匹配帧从「丢弃」改路由进表——表空时行为与
//! v1 逐字节恒等（零漂移按构造成立）。hostfwd 环回自连链：guest 主动
//! connect 10.0.2.2:18081 → SLIRP 转发宿主 loopback:18081 → hostfwd 规则
//! 转回 guest:18081（echod 同机制的方向反转）；服务端会话四元组取自入
//! 站 SYN（对端口 = SLIRP 分配），客户端侧 peer 恒 10.0.2.2:18081。

use crate::{now, recv_frame, trap, Dma, TxBatch, GW_IP, IOB, OUR_IP, POLL_STEP_NS};
use berry_netdproto as ndp;
use berry_netproto as np;
use berry_sys::{berry_vmo_read, berry_vmo_write, Handle};
use berry_tcp as bt;
// 属主值的家在 lib 面（`vnet::EpId`、`vnet::EP_SHARED`、`vnet::EP_NONE`）：
// 本模块只存取属主值、不做判定——判定（`vnet::owner_allows`）与执法在
// serve 分派。guest 面与 lib 面同包，bin 自动可 `use vnet::`。
use vnet::{EpId, EP_NONE, EP_SHARED};

/// echod 端口（宿主 127.0.0.1:18080，`tools/echod.py` 定值）——自验目标。
const ECHO_PORT: u16 = 18080;
/// 自验源端口（避开 DNS 5353；四元组过滤 + SLIRP 原路回发）。serve() 的
/// 服务会话从 48081 起发号（main.rs `TCP_SPORT_NEXT`），与自验口错开。
const TCP_SPORT: u16 = 48080;
/// 自验各相位帽（ns）：握手/往返/挥手单相位预算（§6 RPC 成本模型：单帧
/// poll ~1s 级 TCG；成功路径三相位合计 ≈10 帧往返）。
const SELFTEST_CAP_NS: u64 = 60_000_000_000;

/// 自验整生命周期重试数（F122 族修：瞬态饥饿帽到先重试再 trap）。
const SELFTEST_RETRIES: u32 = 3;
/// send_data 分批入环的阻塞泵帽（ns，二刀）：环满/零窗等位 ACK 的相位预算
///（serve RT 臂另持 TCPS_RT_CAP_NS 60s 收全 ACK——本帽只管入环相）。
const SEND_CAP_NS: u64 = 30_000_000_000;
/// 单帧组帧缓冲：TCP 头 20 + MSS 选项 4 + 段体 MSS=128 = 152B。
const SEG_BUF_SZ: usize = np::TCP_HDR_SZ + np::TCP_OPT_MSS_SZ + bt::MSS as usize;
/// 发送暂存跨 op 容量（四刀 P5，五刀③随环扩）= berry-tcp 在途环容量
/// TX_SLOTS×MSS=1024——K 窗多 op 并发在途时 tx 暂存跨 op 连续（tx_seq0
/// 基点不因单 op 完成重立，环空才失效——post_account 语义不变）。
pub(crate) const TX_CAP: usize = bt::TX_SLOTS * bt::MSS as usize;
/// tx 批量单帧槽步长（四刀 P10，含 12B virtio-net 头）：TCP 段最大帧
/// 12+14+20+152 = 198B——desc 各指 TX_BUF_PAGE 内偏移，整批一次页写/
/// 单门铃/单 poll。
pub(crate) const TX_FRAME_STEP: usize = berry_virtio::NET_HDR_SZ
    + np::ETH_HDR_SZ
    + np::IPV4_HDR_SZ
    + SEG_BUF_SZ;
/// 每批帧数帽 = TX_SLOTS（一个批 = 环内一次可压入的段数上界；ARP/ICMP/
/// DNS 单帧路径不经批——main.rs tx_send batch-of-1 原样）。
/// TX 批帽(P4 与环解耦):批=单 q 突发帧数上界,字面 3=ceil(VMO_CHUNK/MSS)
/// 对齐(几何语义钉 :146 批布局把守)。**实况注(F168 修正)**:现行一切
/// 发送路径每批至多 1 帧(send_data 逐片建批逐段 flush——e 臂 2048B=3
/// 门铃非 1;enqueue 是唯一跨片合批点但 inline ≤250 恰 1 帧)——「一批
/// 一量子」非现状,批合并属后续优化面(泵前 IOB 冲突约束,见 F168-bss)。
pub(crate) const TX_BATCH_MAX: usize = 3;
/// session-0 挂起 op 的回显收流幅（四刀 P6）：echod/SLIRP 可把 K 个在途
/// op 的回显拼成单段（MTU 域内）——准入缓冲必须容 K×TCP_DATA_MAX，否则
/// 拼段被首刀准入闸拒收 = 重传同形拒 = 死锁面（几何不变式：未收回显 ≤
/// 挂起 op 数 × 单 op 帽）。
pub(crate) const RT_ECHO_MAX: usize = ndp::RT_PIPE_K * ndp::TCP_DATA_MAX;
/// 收段 payload 上限（首刀入站大段容忍：满 MTU TCP 段 1460B）。vnet 侧
/// 定值，与 bt::MSS（发送帽 + 通告几何）解耦——NET-01 §3.3 实证 SLIRP
/// 不读我方 MSS/WINDOW 通告、按 MTU 拼段，>128B 入站段是常态而非违约；
/// 发送面几何不动（停等 128B，吞吐抬升属二刀）。
const RX_SEG_MAX: usize = 1460;
/// 会话入站收缓冲幅（首刀 512→2048）：容纳 1×1460 大段 + 常规段余量。
/// 与 bt::WINDOW（五刀③通告 512→1024）解耦——本值只钉「实际能收」，
/// WINDOW ≤ 本值由五刀③ const assert 机器钉（对端守约发满窗也容得下）；
/// netdproto DRAIN TCP_DATA_MAX=250 拉模型天然多次拉取。表
/// 8 槽静态段随之 +约 11KB（boot 冒烟面，见 TCPTABLE 注）。
const RX_SESS_BUF: usize = 2048;

// ==================== VMO 数据面（三轨统一契约，e 门续刀）====================
//
// 随行 VMO 数据面两 op（先例锚：svcmgr blk_rpc 客户端 duplicate
// (READ|WRITE|TRANSFER) → send 随行 → 服务侧 recv 收 handle（vblk 臂
// nh==1 → vmo_read/write 别名 → close））。op 号/wire 形/请求应答编解码
// 的名义家 = netdproto（`OP_TCP_DRAIN_VMO=9`/`OP_TCP_RT_VMO=10` + 定长帧
// 编解码器 + sid 域执法——本 crate 不镜像协议值，分派门与应答编码全引
// ndp）。两 op 随行恰 1 handle（`CHAN_HND_MAX=8` 域内恒法——服务侧收窗
// 已按 8 满额，多带面走 nh>1 → ST_BAD 应答不死）。

/// 单次 VMO 面幅帽（服务侧几何定值 2048）：drain 侧 = take 上限（一次收割
/// 清空整槽——恰与会话收缓冲 [`RX_SESS_BUF`] 同值）；rt 侧 = 单次 vmo_read
/// 抽载上界（[`VMO_STAGE`] 同幅）。协议层 dlen 抬 u16 破 250B inline 帽
/// 全域合法，本服务面按客户端 VMO 收面几何 2048 收口——越幅 ST_BAD 协议
/// 面拒。
const VMO_CHUNK: usize = 2048;

// T-c 对抗审查 ③（首刀换锚）：旧钉「对端按我方通告（MSS=128）回的最大
// 段」假设已被 NET-01 实证证伪——SLIRP 不读通告按 MTU 拼段，1460B 段是
// 常态入站。RX 侧改钉「满 MTU 段 + 帧开销 + vnet_hdr + 选项必须装进
// RX_BUF_SZ」（否则 main.rs recv_frame 的 len 检查拒收 → 入站黑洞第一道
// 闸复现）；recv_frame 整帧读入 IOB → RX_BUF_SZ ≤ IOB_SZ 同机器钉住。
// TX 侧整帧装进 IOB 不变。v2 抬过线即编译期炸响，A-4 SECTOR_SZ const
// assert 同族先例。
const _: () = assert!(
    berry_virtio::NET_HDR_SZ + np::ETH_HDR_SZ + np::IPV4_HDR_SZ + np::TCP_HDR_SZ
        + np::TCP_OPT_MSS_SZ + RX_SEG_MAX
        <= crate::RX_BUF_SZ
);
const _: () = assert!(
    berry_virtio::NET_HDR_SZ + np::ETH_HDR_SZ + np::IPV4_HDR_SZ + SEG_BUF_SZ
        <= crate::IOB_SZ
);
const _: () = assert!(crate::RX_BUF_SZ <= crate::IOB_SZ);
// T-d 对抗审查 ②（二刀换锚）：旧钉「TCP_DATA_MAX == bt::MSS」的单段假设
// 已由多段化裁决解除——TCP_DATA_MAX（RPC 单 op 载荷帽 250）与 bt::MSS
//（段长 128）解耦，一个 op 拆 ceil(250/128)=2 段在途。换双向几何钉：
// ① TCP_DATA_MAX > MSS（多段钉——单侧抬 MSS 回到一段/op 即编译期炸响）；
// ② TX_SLOTS × MSS ≥ TCP_DATA_MAX（在途环容量钉——缩环/抬帽即炸，op 整
// 批入环的容量不变式）。MSS 单侧改动另有 berry-tcp consts_pinned 字面
// 128 钉板把守。
const _: () = assert!(bt::MSS as usize >= berry_netdproto::TCP_DATA_MAX); // P4 单段钉(旧多段钉反向):inline op 恒单段;生产多段面=e 臂 VMO 块(存在性钉在下)
const _: () = assert!(bt::TX_SLOTS * bt::MSS as usize >= berry_netdproto::TCP_DATA_MAX);
// 几何钉（四刀立、五刀③环扩换锚）：① K 窗在途 K×TCP_DATA_MAX ≤
// TX_CAP=TX_SLOTS×MSS——四刀 K=2 恰满双界（500 ≤ 环容 512=通告窗 512），
// 五刀③ K=2→3：环扩 4→8 + 通告窗 512→1024 联动，750 ≤ min(TX_CAP,
// WINDOW)=1024 余 274B+2 槽（K=4 恰满零余量拒）；② tx 批布局装进 IOB
//（批帧数 × 步长 ≤ IOB_SZ——TX_SLOTS=8 下 8×198=1584 ≤ 1600 余 16B）；
// ③ session-0 回显收流幅 = K×TCP_DATA_MAX 单源（拼段准入几何）。
const _: () = assert!(ndp::RT_PIPE_K * ndp::TCP_DATA_MAX <= TX_CAP);
const _: () = assert!(TX_BATCH_MAX * TX_FRAME_STEP <= crate::IOB_SZ);
const _: () = assert!(RT_ECHO_MAX == ndp::RT_PIPE_K * ndp::TCP_DATA_MAX);
// 五刀③环扩双钉（与上钉同族）：① K 窗未收回显 ≤ 通告窗（K×TCP_DATA_MAX
// ≤ bt::WINDOW——收侧半边：通告窗与 TX_CAP 同值 1024,缩窗（<750）或抬 K≥5 即编译期炸响;K=4 为字节钉盲区（1000≤1024 过——槽几何恰满零 FIN 余量,由槽级钉把守）,
// 编译期炸响）；② 通告窗 ≤ 会话收缓冲（WINDOW ≤ RX_SESS_BUF——对端守约
// 发满窗也装得下，rx 准入预检不越界）。
const _: () = assert!(ndp::RT_PIPE_K * ndp::TCP_DATA_MAX <= bt::WINDOW as usize);
const _: () = assert!(bt::WINDOW as usize <= RX_SESS_BUF);
const _: () = assert!(
    ndp::RT_PIPE_K * ((berry_netdproto::TCP_DATA_MAX + bt::MSS as usize - 1) / bt::MSS as usize) + 2
        <= bt::TX_SLOTS
); // 槽级钉(P4 通用式):K op 各 ceil(TCP_DATA_MAX/MSS) 段+FIN 1+余量 1(MSS=1000:3+2=5 恰容;K=4 结构性拒)
// P4 新钉族(MSS=1000):① e 臂 VMO 块单纪元(VMO_CHUNK ≤ TX_CAP=5000——缩环
// 即炸);② 生产多段面存在性(VMO_CHUNK > MSS——e 臂恒拆 ≥2 段,MSS 抬过
// 2048 或 VMO_CHUNK 缩 ≤1000 即炸,多段机制休眠警报);③ TX 页区钉(批帽×
// 步长 ≤ DMA_LEN−TX_BUF_PAGE=4096——IOB 钉之外的第二把守);④ 批帽几何
// (≥ ceil(VMO_CHUNK/MSS)——纯几何对齐语义,非「一批一量子」见 TX_BATCH_MAX 注)。
const _: () = assert!(VMO_CHUNK <= TX_CAP);
const _: () = assert!(VMO_CHUNK > bt::MSS as usize);
const _: () = assert!(TX_BATCH_MAX * TX_FRAME_STEP <= (crate::DMA_LEN - crate::TX_BUF_PAGE) as usize);
const _: () = assert!(TX_BATCH_MAX >= (VMO_CHUNK + bt::MSS as usize - 1) / bt::MSS as usize);

/// 回显载荷 64B（ICMP 32B probe 同族确定性 pattern）。
static PATTERN: &[u8; 64] = b"berryos-tcp-probe-0123456789012345678901234567890123456789abcdef";
const _: () = assert!(PATTERN.len() == 64);

/// RTO 挂臂：in-flight 段尾序号 + 到期时刻（wrapping 覆盖判定见下）。
#[derive(Clone, Copy)]
struct Arm {
    end: u32,
    deadline: u64,
}

/// roundtrip 结果（serve() 翻译成 netdproto st）。
pub(crate) enum RtRes {
    /// 收齐等长回显且全环 ACK 到（arm 清）——n = 回显字节数（out 前缀有效）。
    Ok(usize),
    /// 相位帽到（不销毁会话——在途环占用使后续 roundtrip 恒 Bad，
    /// 唯 close 可收口：FIN 排队尾、队头重发清偿）。
    Timeout,
    /// 会话态不可用（非 Established / 在途环占用 / 会话已被 RST 或重传
    /// 到帽终结）。
    Bad,
}

/// 一次 TCP 会话：状态机 + 四元组 + RTO/TIME_WAIT 挂臂。session-0 独占
/// （草案 §8：v1 并发 TCP 无面）——serve() 持 `Option<Sess>`，OPEN 撞在席
/// 会话 ST_BUSY（在席会话已死则由 serve 接管腾位，见
/// [`Sess::reclaimable`]）；段③ 起表会话（TcpMux 槽）另持副本，rx 面见下。
#[derive(Clone, Copy)]
pub(crate) struct Sess {
    conn: bt::Conn,
    sport: u16,
    dport: u16,
    arm: Option<Arm>,
    tw: Option<u64>,
    /// 入站交付缓冲（段③ 表会话 rx 面）：无读端游标——读取走 poll_of 的
    /// rbytes 快照 + 自验对拍拷出（rx_copy）；客户端阻塞面（roundtrip）不
    /// 经此（交付直拷调用方 out）。幅 = RX_SESS_BUF（与 WINDOW 通告解耦，
    /// 见常量注；准入预检见 route_seg）。
    rx: [u8; RX_SESS_BUF],
    rx_len: usize,
    /// 发送暂存（二刀重传载荷源，四刀 P5 跨 op 扩容、五刀③随环扩
    /// TX_CAP=1024）：op 首段发送时整批拷入（≤K×TCP_DATA_MAX，基点
    /// tx_seq0），重发按 (seq−tx_seq0,
    /// len) 切片组帧——berry-tcp 维持零拷贝纯状态机，载荷归属 IO 层。环空
    /// 即失效（post_account 收账——K 窗下 = 全部挂起 op 收口；下一 op 重立
    /// 基）；净生成面 = step/pump_timers 两处 RTO 路径 act(&[])。
    tx: [u8; TX_CAP],
    tx_len: usize,
    tx_seq0: u32,
    /// 泵突发窗纯 ACK 暂存（四刀 P9）：hold_ack=true 时 Ack 动作只立旗、
    /// 突发尾 [`Sess::ack_flush`] 一次发出（累计 rcv_nxt 覆盖）——每突发
    /// 一发送量子替代每段一量子。阻塞路径恒 false = 行为零漂移。
    hold_ack: bool,
    ack_due: bool,
}

/// RTO 挂臂对账：snd_una wrapping 覆盖段尾（差值落在前半 = 已越过）或会话
/// 已终（LastAck 的 ACK 不推进 snd_una，靠 Closed 兜）即清。判据本体是 lib
/// 面的 [`vnet::arm_settled`]（可宿测），这里只做形变。
fn arm_settled(conn: &bt::Conn, arm: &Arm) -> bool {
    vnet::arm_settled(conn.state == bt::State::Closed, conn.snd_una, arm.end)
}

/// 组一个 TCP 段进 IOB 批槽（四刀 P10：帧布局偏移 slot×TX_FRAME_STEP，
/// 不发送——发送归 [`crate::tx_flush_batch`] 整批一次页写/单门铃/单 poll）。
/// 段先进独立栈缓冲，再层层包裹进 IOB 槽位（dns_roundtrip 家族模板；返回
/// 帧长 = eth+ip+tcp 段总长，desc len 用）。
#[allow(clippy::too_many_arguments)]
fn stage_seg(
    mac: &[u8; 6],
    gw_mac: &[u8; 6],
    sport: u16,
    dport: u16,
    seq: u32,
    ack: u32,
    flags: np::TcpFlags,
    mss: Option<u16>,
    payload: &[u8],
    slot: usize,
) -> usize {
    // P4 栈溢出修(终验实抓):SEG_BUF_SZ 152→1024 后栈帧击穿 vnet 任务栈
    // (NET ok 后 D-abort PC≈SP)——暂存 static 化(vnet 单线程,VMO_STAGE/
    // IOB 同族家法;调用点串行无重入)。
    static mut SEG_STAGE: [u8; SEG_BUF_SZ] = [0; SEG_BUF_SZ];
    let seg: &mut [u8; SEG_BUF_SZ] = unsafe { &mut *core::ptr::addr_of_mut!(SEG_STAGE) };
    let tl = match np::encode_tcp(
        seg.as_mut_slice(), OUR_IP, GW_IP, sport, dport, seq, ack, flags, bt::WINDOW, mss, payload,
    ) {
        Some(n) => n,
        None => trap(),
    };
    let base = slot * TX_FRAME_STEP;
    {
        let iob: &mut [u8; crate::IOB_SZ] = unsafe { &mut *core::ptr::addr_of_mut!(IOB) };
        if base + berry_virtio::NET_HDR_SZ + np::ETH_HDR_SZ + np::IPV4_HDR_SZ + tl > iob.len() {
            trap(); // 批布局几何由 const assert 钉；防御面
        }
        if np::encode_eth(
            &mut iob[base + berry_virtio::NET_HDR_SZ..],
            gw_mac,
            mac,
            np::ET_IPV4,
        )
        .is_none()
        {
            trap();
        }
        if np::encode_ipv4(
            &mut iob[base + berry_virtio::NET_HDR_SZ + np::ETH_HDR_SZ..],
            64,
            np::IP_PROTO_TCP,
            OUR_IP,
            GW_IP,
            &seg[..tl],
        )
        .is_none()
        {
            trap();
        }
    }
    np::ETH_HDR_SZ + np::IPV4_HDR_SZ + tl
}

impl Sess {
    /// 主动打开会话构造（connect / 表 open_active 同构）。
    fn from_active(conn: bt::Conn, sport: u16, dport: u16) -> Sess {
        Sess {
            conn, sport, dport, arm: None, tw: None,
            rx: [0; RX_SESS_BUF], rx_len: 0,
            tx: [0; TX_CAP], tx_len: 0, tx_seq0: 0,
            hold_ack: false, ack_due: false,
        }
    }

    /// 被动打开会话构造（表 route_seg SYN×Listen 口）：sport = 本地监听口、
    /// dport = 对端源口——与主动面同向约定（出段 sport→dport、入段四元组
    /// 反查）。
    fn from_passive(conn: bt::Conn, local_port: u16, remote_port: u16) -> Sess {
        Sess {
            conn, sport: local_port, dport: remote_port, arm: None, tw: None,
            rx: [0; RX_SESS_BUF], rx_len: 0,
            tx: [0; TX_CAP], tx_len: 0, tx_seq0: 0,
            hold_ack: false, ack_due: false,
        }
    }

    /// 入站交付追加 rx：溢出在准入预检（route_seg 喂 on_seg 前的「宁拒不
    /// 腐化」闸 + session-0 同构预检）后结构性不可达——防御 trap。原「丢
    /// 新字节 + loud」策略的防御假设「SLIRP 遵守通告」已被 NET-01 实证
    /// 证伪；而状态机交付时 rcv_nxt 已推进，截断 = 字节永久丢 + ACK 谎报
    /// 的静默腐化面——闸门必须前移到状态机喂入之前（首刀核心正确性件）。
    fn rx_push(&mut self, del: &[u8]) {
        let room = self.rx.len() - self.rx_len;
        if del.len() > room {
            println!("vnet: tcp rx 溢出（防御面不应到达） {}->{} room={} got={}", self.dport, self.sport, room, del.len());
            trap();
        }
        self.rx[self.rx_len..self.rx_len + del.len()].copy_from_slice(del);
        self.rx_len += del.len();
    }

    /// 是否可被下一次 OPEN 接管（死会话接管）：Closed（RST / 重传到帽 /
    /// 挥手收口）或 CloseWait（对端已 FIN）。CloseWait 计入的依据：本栈
    /// 该态不可收发——berry-tcp `Conn::send` 要求 Established、
    /// [`RtPipe::enqueue`] 同拒，对端流已尽故挂起 op 等不到回显。接管只取
    /// 这两态的会话，接管动作本身不夺活连接（被腾的会话已不可收发）。
    /// 接管后的属主换成来料端点（serve 分派臂记 `sess0_owner` 并改
    /// [`RtPipe::reset`] 的属主）——旧属主若仍持 Client fd，其后的 RT 与
    /// CLOSE 过不了 `vnet::owner_allows`，落不到新属主的 session-0 上；仅
    /// 当新旧属主同为 legacy（共享端）时才是现状行为（分不出来料者）。
    pub(crate) fn reclaimable(&self) -> bool {
        matches!(self.conn.state, bt::State::Closed | bt::State::CloseWait)
    }

    /// 挂臂对账 + 发送暂存紧缩 + TIME_WAIT 按状态重挂（原 step 尾内联段，
    /// 段③ 提取——表槽会话喂完后同口径收账）。
    ///
    /// 暂存紧缩（五刀②）：ACK 已覆盖前缀即弃置、基点前移——占用从「纪元
    /// 高水位」变「未确认在途字节」（echo 相第 3 op 起重回 ACK 步调的结构
    /// 解锁件，NET-04 §2）。弃置水印取 berry-tcp 权威重发源
    /// [`bt::Conn::tx_retx_floor`]（环头 Data 段首——straddling 部分覆盖
    /// ACK 保段 + RTO 整段重发下，snd_una 会切掉仍需重发的段前缀，绝不取，
    /// 五刀 plan 裁决 2；裁决由 state.rs tx_retx_floor_straddling 臂钉死）。
    /// 环空或环头 Syn|Fin ⇒ floor==snd_nxt ⇒ N≥tx_len 整体失效——旧
    /// 「环空失效」臂成为紧缩特例（行为对数据面逐字节等价；头为 Fin 形
    /// 旧臂保守残留、新臂顺带清数据尾——Fin 无载荷重发不读暂存，安全）；
    /// FIN 占序号的 +1 面以 N≥tx_len 分支整体失效处理（非 assert）。两处
    /// F121 闸的 staged=snd_nxt−tx_seq0 随基点自动受益（前移即准入重开）。
    /// memmove ≤ TX_CAP=1024B，post_account 每收 ACK 步一次，单线程可忽略。
    fn post_account(&mut self) {
        let floor = self.conn.tx_retx_floor();
        let d = floor.wrapping_sub(self.tx_seq0);
        if self.tx_len != 0 {
            if d < self.tx_len as u32 {
                // 部分紧缩：floor 在基点与有效尾之间——左移未确认尾。
                let (n, keep) = (d as usize, self.tx_len - d as usize);
                self.tx.copy_within(n..n + keep, 0);
                self.tx_seq0 = floor;
                self.tx_len = keep;
            } else {
                // 覆盖到尾（含环空/Syn|Fin 头/FIN+1 面）：整体失效。
                self.tx_len = 0;
            }
        }
        if let Some(a) = &self.arm {
            if arm_settled(&self.conn, a) {
                self.arm = None;
            }
        }
        self.tw = if self.conn.state == bt::State::TimeWait {
            Some(now() + bt::TIME_WAIT_MS * 1_000_000)
        } else {
            None
        };
    }

    /// 主动打开：SYN → SYN-ACK → ACK 握手至 Established。整体帽到 / 重传
    /// 到帽 / RST → None（调用方按超时语义应答，会话不成立不留残）。
    pub(crate) fn connect(
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        table: &mut TcpMux,
        sport: u16,
        dport: u16,
        deadline: u64,
    ) -> Option<Sess> {
        let iss = now() as u32;
        let (conn, out) = bt::Conn::open(iss);
        let mut sess = Sess::from_active(conn, sport, dport);
        sess.act(d, regs, mac, gw_mac, out.action, &[]);
        // 幅 = TCP_DATA_MAX：握手相交付面防御（SYN-ACK 空载常态；对端同段
        // 捎带 ≤250 数据可容，越幅 = 准入拒段）。取舍：泵期交付字节被丢弃
        // （rcv_nxt 已推进 + 已 ACK，但 session-0 connect 无半途数据承接
        // 面）——SYN-ACK 捎带数据在 echod/SLIRP 域结构性不出现，不为此
        // 设通路。
        let mut scratch = [0u8; ndp::TCP_DATA_MAX];
        loop {
            if sess.conn.state == bt::State::Established {
                return Some(sess);
            }
            if sess.conn.state == bt::State::Closed {
                return None; // RST / 重传到帽
            }
            match sess.step(d, regs, mac, gw_mac, table, deadline, &mut scratch) {
                Ok(_) => {} // 交付字节弃置（取舍见上注释）
                Err(()) => return None, // 整体帽
            }
        }
    }

    /// 会话上发一批收等长回显（二刀多段化）：data 按 MSS 分批入环
    /// （128+…，in-flight>1；环/窗阻塞时 step 泵等位）→ 回显段交付拷入
    /// out → 全环 ACK 到（arm 清）即 Ok。echod 逐段回显——发送相泵期的
    /// 交付并入 got（先拷后发不丢字节）。相位帽 Timeout；会话被 RST/重传
    /// 到帽终结 Bad；上一 op 未收口（在途环占用）Bad（Timeout 契约延续）。
    pub(crate) fn roundtrip(
        &mut self,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        table: &mut TcpMux,
        data: &[u8],
        out: &mut [u8],
        deadline: u64,
    ) -> RtRes {
        if self.conn.tx_inflight() != 0 {
            return RtRes::Bad; // 上一 op 在途未收口（老 in-flight 占位契约保持）
        }
        let mut got = 0usize;
        // 幅 = TCP_DATA_MAX：覆盖 SLIRP 不理通告形态的单段 250B 回显；越
        // 250 回显 = 契约外（step 准入拒段 + 相位帽 TIMEOUT）。
        let mut scratch = [0u8; ndp::TCP_DATA_MAX];
        // 发送相：分批入环。
        let mut off = 0usize;
        while off < data.len() {
            let end = (off + bt::MSS as usize).min(data.len());
            let ev = self.conn.send((end - off) as u32);
            if let bt::Action::Data { .. } = ev.action {
                self.act(d, regs, mac, gw_mac, ev.action, &data[off..end]);
                off = end;
                continue;
            }
            if self.conn.state != bt::State::Established {
                return RtRes::Bad; // 会话态不可用（RST/重传到帽/已收口）
            }
            // 环满/越窗：泵等位（ACK 弹槽/窗更新 ACK 解锁）。
            match self.step(d, regs, mac, gw_mac, table, deadline, &mut scratch) {
                Ok(n) => {
                    if got + n > out.len() {
                        return RtRes::Bad; // 超收防御（对端违约大段面，§5 第二道门）
                    }
                    out[got..got + n].copy_from_slice(&scratch[..n]);
                    got += n; // n=0 无交付，两行皆无操作
                }
                Err(()) => return RtRes::Timeout,
            }
        }
        // 收流相：回显收齐 + 全环 ACK 到。
        loop {
            if got == data.len() && self.arm.is_none() {
                return RtRes::Ok(got);
            }
            if self.conn.state == bt::State::Closed {
                return RtRes::Bad; // RST / 重传到帽
            }
            match self.step(d, regs, mac, gw_mac, table, deadline, &mut scratch) {
                Ok(n) => {
                    if got + n > out.len() {
                        return RtRes::Bad; // 超收防御（对端违约大段面，§5 第二道门）
                    }
                    out[got..got + n].copy_from_slice(&scratch[..n]);
                    got += n; // n=0 无交付，两行皆无操作
                }
                Err(()) => return RtRes::Timeout,
            }
        }
    }

    /// 主动关闭：close()（Established→FinWait1 / CloseWait→LastAck，其余态
    /// 无动作照常驱动剩余挥手）→ 挥手四帧 + TIME_WAIT 至 Closed。正常收口
    /// true；相位帽 false（会话由调用方弃置——内存态，无设备面残留）。
    pub(crate) fn shutdown(
        &mut self,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        table: &mut TcpMux,
        deadline: u64,
    ) -> bool {
        self.shutdown_impl(d, regs, mac, gw_mac, table, deadline, true, &mut [])
    }

    /// 线上收口形（属主离场路径：RELEASE、属主回收、死会话接管）：与
    /// [`Sess::shutdown`] 同一段握手，差别三处。其一，推进到本端 FIN 被对端
    /// 确认即返（[`Sess::wire_settled`]：FinWait2 时对端视角已见 EOF，它关
    /// 不关是它的事；TimeWait 时四帧已齐）——不等对端关闭（没有上界），也
    /// 不等 TIME_WAIT 计满（离场的属主没人等这条收口，每多等一秒都是全系
    /// 统网络面的停摆）。其二，FIN 入环
    /// 由 [`fin_step`] 逐步补（属主死时环里可能还有未被确认的数据，规则见
    /// 该函数）。其三，收帧缓冲由调用方给、须取 [`RT_ECHO_MAX`] 幅——离场
    /// 路径没有 legacy CLOSE 的收集相，K 窗多 op 在途时宿主的拼段回显（至
    /// 多 750B）会在握手里到达，250B 的缓冲会在准入预检上拒段、对端重传再
    /// 拒直到帽。返回 true = 达成态（Closed、FinWait2 或 TimeWait）；false =
    /// 帽到，会话停
    /// 在当时的态（FIN 若已入环则已在线上、RTO 在帽内重发过；若环里的数据
    /// 始终未被确认则 FIN 未能入环——对端连数据都不确认，属静默失联面）。
    pub(crate) fn shutdown_tw(
        &mut self,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        table: &mut TcpMux,
        deadline: u64,
        rcv: &mut [u8],
    ) -> bool {
        self.shutdown_impl(d, regs, mac, gw_mac, table, deadline, false, rcv)
    }

    /// 线上收口对它有意义的状态：已建成、对端已 FIN、或本端已在关。握手
    /// 未完成的态（SynSent / SynRcvd）与 Listen 无从挥手，Closed 已无需。
    pub(crate) fn wire_closable(&self) -> bool {
        matches!(
            self.conn.state,
            bt::State::Established
                | bt::State::CloseWait
                | bt::State::FinWait1
                | bt::State::FinWait2
                | bt::State::LastAck
                | bt::State::TimeWait
        )
    }

    /// 线上收口已达成：本端 FIN 已被对端确认（FinWait2：对端视角已见 EOF，它
    /// 关不关是它的事，稍后到达的 FIN 会得到本端的 RST；TimeWait：四帧握手已
    /// 齐），或会话已 Closed。不等对端关闭——那没有上界，离场的属主也不需要等。
    pub(crate) fn wire_settled(&self) -> bool {
        matches!(
            self.conn.state,
            bt::State::Closed | bt::State::TimeWait | bt::State::FinWait2
        )
    }

    /// 握手核（[`Sess::shutdown`] 与 [`Sess::shutdown_tw`] 共用）。legacy 形
    /// （`through_tw` 为真）的调用序列自四刀 P8 起逐语句未变：close 一次入
    /// 环、收帧缓冲取本地 250B、推进到 Closed 才返。离场形：FIN 交给
    /// [`fin_step`] 逐步补、收帧缓冲取调用方的、推进到本端 FIN 被对端确认
    /// 即返。
    #[allow(clippy::too_many_arguments)]
    fn shutdown_impl(
        &mut self,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        table: &mut TcpMux,
        deadline: u64,
        through_tw: bool,
        rcv_ext: &mut [u8],
    ) -> bool {
        if self.conn.state == bt::State::Closed {
            return true; // 幂等收口（前次 op 已终）
        }
        let mut scratch = [0u8; ndp::TCP_DATA_MAX];
        let rcv: &mut [u8] = if through_tw { &mut scratch } else { rcv_ext };
        if through_tw {
            let ev = self.conn.close();
            self.act(d, regs, mac, gw_mac, ev.action, &[]);
        }
        // 幅 = TCP_DATA_MAX：挥手相对端末段数据 ≤250 可交付（FIN 同段捎带
        // 面）；越幅 = 准入拒段靠对端重传。取舍：可交付 ≠ 被消费——泵期
        // 交付字节被静默丢弃（rcv_nxt 已推进 + 已 ACK，对端不再重传，
        // 挥手相带尾数据无人承接），echod/SLIRP 域握手空载结构性不达。
        // （离场形的幅见 [`Sess::shutdown_tw`] 注。）
        loop {
            if self.conn.state == bt::State::Closed {
                return true;
            }
            if !through_tw {
                if self.wire_settled() {
                    return true; // 本端 FIN 已被对端确认——线上收口即返
                }
                fin_step(self, d, regs, mac, gw_mac);
            }
            match self.step(d, regs, mac, gw_mac, table, deadline, rcv) {
                Ok(_) => {} // 交付字节弃置（取舍见上注释）
                Err(()) => return false,
            }
        }
    }

    /// 单步推进：deadline = min(相位帽, RTO 挂臂, TIME_WAIT, **表最早定时**
    /// ——段③：阻塞 legacy op 期间表会话的 RTO/TIME_WAIT 也准点唤醒，不被
    /// legacy 相位帽压到错过重传窗) 收帧——目标段（四元组过滤 + parse）→
    /// on_seg → 交付拷 rcv（**先拷后应答**——deliver 借用收帧视图，act 写
    /// IOB 即失效，T-c 实踩）→ act（应答/重挂）→ 挂臂对账 + TIME_WAIT 按
    /// 状态重挂 + 表定时泵；**非匹配 GW TCP 段路由进表**（段③：杂散非 TCP
    /// 帧仍跳过——表空时无槽可配等同丢弃，行为与 v1 逐字节恒等）。到点：
    /// RTO 挂臂到 → on_rto 重发重挂 / TIME_WAIT 到 → expire / 表定时到 →
    /// 泵后 Ok(0) 续驱动（自会话无事件）/ 其余 = 相位帽 Err。返回交付字节数
    /// （0 = 本步无交付）。
    fn step(
        &mut self,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        table: &mut TcpMux,
        cap: u64,
        rcv: &mut [u8],
    ) -> Result<usize, ()> {
        // 阻塞面（selftest/legacy）：单步即冲（出段数 ≤1，批退化单帧——
        // 行为与二刀逐帧发送零漂移）。
        let mut q = TxBatch::new();
        let r = self.step_q(d, regs, mac, gw_mac, table, cap, rcv, &mut q);
        crate::tx_flush_batch(d, regs, &mut q);
        r
    }

    /// 批量形单步（四刀 P10）：出段 staged 进 `q`（Ack 受 hold_ack 暂存），
    /// 调用方突发尾 flush——serve 泵（pump_serve）用。
    #[allow(clippy::too_many_arguments)]
    fn step_q(
        &mut self,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        table: &mut TcpMux,
        cap: u64,
        rcv: &mut [u8],
        q: &mut TxBatch,
    ) -> Result<usize, ()> {
        let mut dl = cap;
        if let Some(a) = &self.arm {
            dl = dl.min(a.deadline);
        }
        if let Some(t) = self.tw {
            dl = dl.min(t);
        }
        if let Some(t) = table.earliest_timer() {
            dl = dl.min(t);
        }
        let frame = match recv_frame(d, regs, dl) {
            Some(f) => f,
            None => {
                let t = now();
                if let Some(a) = self.arm {
                    if t >= a.deadline {
                        // RTO 到：on_rto 重发队头（act 内 arm_extend 保尾重挂
                        //——backoff 已 +1 用新值；重发载荷切 Sess.tx 暂存）；
                        // 无重发面（环空/到帽放弃 → Closed）清臂。
                        let ev = self.conn.on_rto();
                        if matches!(ev.action, bt::Action::None) {
                            self.arm = None;
                        } else {
                            self.act_q(d, regs, mac, gw_mac, ev.action, &[], q);
                        }
                        crate::tx_flush_batch(d, regs, q); // F168 修②:泵前冲 staged 防表会话 RTO 帧覆写 IOB 槽 0(存量 P2 收口)
                        pump_timers(d, regs, mac, gw_mac, table);
                        return Ok(0);
                    }
                }
                if let Some(x) = self.tw {
                    if t >= x {
                        self.conn.expire_timewait();
                        self.tw = None;
                        crate::tx_flush_batch(d, regs, q); // F168 修②:泵前冲 staged 防表会话 RTO 帧覆写 IOB 槽 0(存量 P2 收口)
                        pump_timers(d, regs, mac, gw_mac, table);
                        return Ok(0);
                    }
                }
                crate::tx_flush_batch(d, regs, q); // F168 修②:泵前冲 staged 防表会话 RTO 帧覆写 IOB 槽 0(存量 P2 收口)
                pump_timers(d, regs, mac, gw_mac, table);
                if t >= cap {
                    return Err(()); // 相位帽
                }
                return Ok(0); // 表定时到点唤醒（自会话无事件）——续驱动
            }
        };
        // 目标段喂状态机；非匹配 GW TCP 段路由进表。payload 先拷 pbuf——
        // deliver/路由都借用收帧 IOB 视图，任何 act 写 IOB 即失效（T-c
        // 「先拷后应答」的路由版）。
        let mut delivered = 0usize;
        let mut pbuf = [0u8; RX_SEG_MAX];
        if let Some((sport, dport, seg)) = parse_gw_tcp(frame, &mut pbuf) {
            if sport == self.dport && dport == self.sport {
                // 准入预检（宁拒不腐化，route_seg 同构）：交付缓冲放不下
                // 整段 → 不喂状态机、回当前 ACK（重复 ACK）靠对端重传
                // ——rcv_nxt 不推进；截断交付 = rcv_nxt 已推进 + 字节丢 =
                // ACK 谎报的静默腐化面。客户端 op 契约收等长 ≤MSS 回显，
                // 超规格回显语义外 = 相位帽 TIMEOUT（首刀后不再有截断
                // 腐化可能，行为变化仅消除腐化面）。
                if seg.payload.len() > rcv.len() {
                    println!(
                        "vnet: tcp session-0 准入拒段 dport={} seg={} rcv={}",
                        self.dport, seg.payload.len(), rcv.len()
                    );
                    self.act_q(d, regs, mac, gw_mac, bt::Action::Ack, &[], q);
                } else {
                    let out = self.conn.on_seg(&seg);
                    if let Some(del) = out.deliver {
                        let n = del.len().min(rcv.len());
                        rcv[..n].copy_from_slice(&del[..n]);
                        delivered = n;
                    }
                    self.act_q(d, regs, mac, gw_mac, out.action, &[], q);
                }
            } else {
                route_seg(d, regs, mac, gw_mac, table, sport, dport, &seg);
            }
        }
        // 挂臂对账 + TIME_WAIT 按状态重挂（模块头注）+ 表定时泵。
        self.post_account();
        crate::tx_flush_batch(d, regs, q); // F168 修②:泵前冲 staged 防表会话 RTO 帧覆写 IOB 槽 0(存量 P2 收口)
        pump_timers(d, regs, mac, gw_mac, table);
        Ok(delivered)
    }

    /// Action → wire 段统一翻译 + RTO 挂臂（立即发送面——批次即冲，阻塞
    /// 路径/表路由用；四刀 P10 起内部 = [`Sess::act_q`] + 单批 flush）。
    fn act(
        &mut self,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        action: bt::Action,
        data: &[u8],
    ) {
        let mut q = TxBatch::new();
        self.act_q(d, regs, mac, gw_mac, action, data, &mut q);
        crate::tx_flush_batch(d, regs, &mut q);
    }

    /// 批量形（四刀 P10）：出段先 staged 进 IOB 批槽（满批即自动 flush），
    /// 调用方突发尾一次 [`crate::tx_flush_batch`]——整批帧一次页写/单门铃/
    /// 单 poll。RTO 挂臂语义同二刀：Syn/Data/Fin 出段即重挂、臂端只进不退
    /// ——RTO 队头重发不清尾，部分 ACK 不清臂、snd_una 推进后 arm_settled
    /// 判全环清；Data 臂双面：初次发送（data 非空且恰长）拷入暂存再组帧；
    /// 重发（data 空）按 (seq−tx_seq0) 切暂存组帧——失配/无暂存/越界 trap
    /// loud。Ack 臂在 hold_ack 泵突发窗只立旗（`ack_flush` 突发尾收口）。
    #[allow(clippy::too_many_arguments)]
    fn act_q(
        &mut self,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        action: bt::Action,
        data: &[u8],
        q: &mut TxBatch,
    ) {
        // 臂端 wrapping 取更晚（只进不退：重发队头不改尾、新段扩尾）——判据
        // 本体是 lib 面的 [`vnet::arm_end`]（可宿测）。2026-12-08 之前这里写
        // 反了（恒取更早者）：多段在途时臂只罩最老一段，它一被确认臂就清，
        // 环里余下的段没人再为它们重传。
        let arm_extend = |prev: Option<Arm>, end: u32, backoff: u8| {
            Arm {
                end: vnet::arm_end(prev.map(|a| a.end), end),
                deadline: now() + bt::rto_ms(backoff) * 1_000_000,
            }
        };
        // 批槽占位（满批自动 flush——批容量 = TX_SLOTS 恒 ≥ 单突发帧数上界，
        /// 防御帽）。
        macro_rules! stage {
            ($seq:expr, $ack:expr, $flags:expr, $mss:expr, $payload:expr) => {{
                if q.n == TX_BATCH_MAX {
                    crate::tx_flush_batch(d, regs, q);
                }
                let fl = stage_seg(mac, gw_mac, self.sport, self.dport, $seq, $ack, $flags, $mss, $payload, q.n);
                q.lens[q.n] = fl;
                q.n += 1;
            }};
        }
        match action {
            bt::Action::None => {}
            bt::Action::Syn { seq } => {
                stage!(seq, 0, np::TcpFlags { syn: true, ..Default::default() }, Some(bt::MSS), &[]);
                self.arm = Some(arm_extend(self.arm, seq.wrapping_add(1), self.conn.rto_backoff));
            }
            // 服务端握手应答（A2-2 段② 与 berry-tcp 服务端半边同步入册；会话表
            // 接线在段③——本臂 = SYN|ACK 线上编码 + RTO 挂臂（SYN 占一序号同 Syn）。
            bt::Action::SynAck { seq, ack } => {
                stage!(
                    seq, ack,
                    np::TcpFlags { syn: true, ack: true, ..Default::default() },
                    Some(bt::MSS), &[]
                );
                self.arm = Some(arm_extend(self.arm, seq.wrapping_add(1), self.conn.rto_backoff));
            }
            bt::Action::Data { seq, len } => {
                let payload: &[u8] = if !data.is_empty() {
                    // 初次发送：整批拷入暂存（基点未立先立——环空后首段）。
                    if data.len() != len as usize {
                        println!("vnet: tcp data 段失配 len={} data={}", len, data.len());
                        trap();
                    }
                    if self.tx_len == 0 {
                        self.tx_seq0 = seq;
                    }
                    let off = seq.wrapping_sub(self.tx_seq0) as usize;
                    if off + data.len() > self.tx.len() {
                        println!(
                            "vnet: tcp tx 暂存越界 seq=0x{:x} base=0x{:x} len={} cap={}",
                            seq, self.tx_seq0, data.len(), self.tx.len()
                        );
                        trap();
                    }
                    self.tx[off..off + data.len()].copy_from_slice(data);
                    if off + data.len() > self.tx_len {
                        self.tx_len = off + data.len();
                    }
                    &data[..]
                } else {
                    // 重发：切暂存（RTO 路径零调用方上下文——载荷源唯一）。
                    let off = seq.wrapping_sub(self.tx_seq0) as usize;
                    if self.tx_len == 0 || off + len as usize > self.tx_len {
                        println!(
                            "vnet: tcp tx 重发无源 seq=0x{:x} base=0x{:x} len={} stash={}",
                            seq, self.tx_seq0, len, self.tx_len
                        );
                        trap();
                    }
                    &self.tx[off..off + len as usize]
                };
                stage!(
                    seq, self.conn.rcv_nxt,
                    np::TcpFlags { ack: true, ..Default::default() }, None, payload
                );
                self.arm = Some(arm_extend(self.arm, seq.wrapping_add(len), self.conn.rto_backoff));
            }
            bt::Action::Fin { seq } => {
                stage!(
                    seq, self.conn.rcv_nxt,
                    np::TcpFlags { fin: true, ack: true, ..Default::default() }, None, &[]
                );
                self.arm = Some(arm_extend(self.arm, seq.wrapping_add(1), self.conn.rto_backoff));
            }
            bt::Action::Ack => {
                if self.hold_ack {
                    self.ack_due = true; // 泵突发窗暂存——ack_flush 突发尾收口
                } else {
                    stage!(
                        self.conn.snd_nxt, self.conn.rcv_nxt,
                        np::TcpFlags { ack: true, ..Default::default() }, None, &[]
                    );
                }
            }
        }
    }

    /// 泵突发尾的暂存 ACK 一次收口（四刀 P9）：累计 rcv_nxt 一段覆盖突发
    /// 内全部交付——对端 RTO（≥200ms）≫ 突发窗（ms 级），迟发不触发对端
    /// 重传风暴；无暂存即无操作。
    pub(crate) fn ack_flush(&mut self, d: &mut Dma, regs: *mut u32, mac: &[u8; 6], gw_mac: &[u8; 6]) {
        if !self.ack_due {
            return;
        }
        self.ack_due = false;
        let fl = stage_seg(
            mac, gw_mac, self.sport, self.dport, self.conn.snd_nxt, self.conn.rcv_nxt,
            np::TcpFlags { ack: true, ..Default::default() }, None, &[], 0,
        );
        let mut q = TxBatch::new();
        q.lens[0] = fl;
        q.n = 1;
        crate::tx_flush_batch(d, regs, &mut q);
    }
}

// ==================== 会话表（A2-2 段③）====================

/// 表容量 = netdproto sid 域上限（sid = 槽号+1，1..=TCP_SESSIONS_MAX）。
const SLOTS: usize = ndp::TCP_SESSIONS_MAX as usize;

/// 槽位：Free / Listen 口（非会话）/ 被动打开三阶段（Pending 握手中 →
/// Ready 就绪待 accept → Data 已被客户端认领）。Sess 为 Copy——槽位存值，
/// 喂状态机走「拷出副本改写后整写回」两段式（`match &mut` 内对同槽赋值
/// 违约借用）。
#[derive(Clone, Copy)]
enum Slot {
    Free,
    Listen { port: u16 },
    Pending(Sess),
    Ready(Sess),
    Data(Sess),
}

/// 单收发线程会话多路复用表：Listen 口 + 被动/主动会话并存，每帧四元组
/// 反查（`route_seg`）。`owners` 与 `slots` 平行——每槽的属主端点（lib 面
/// `EpId`：共享端 0 是 legacy 属主、1 到 15 是登记端点、[`EP_NONE`] 是无属
/// 主）；本表只存取，判定在 serve 分派（`vnet::owner_allows`）。
pub(crate) struct TcpMux {
    slots: [Slot; SLOTS],
    owners: [EpId; SLOTS],
}

/// 表单例（首刀几何注：Sess rx 512→2048 后 8 槽表 ≈ 17KB；连带 IOB 扩容，
/// .bss 实测增量 +9.5KB——boot 冒烟面，128M 帧边敏感见 NET-01 环境战记。
/// Sess.tx 发送暂存二刀 250B/槽起，四刀 P5 跨 op 扩 TX_CAP=512、五刀③
/// 环扩至 1024B/槽（8 槽累计 ≈8KB,五刀③自身增量 +4KB）。属主表 8 槽
/// 8B，全 [`EP_NONE`] 起；自验期（`listen_selftest`）建出的槽属主记共享
/// 端，serve 起点的 `reset` 归零后才接待客户端。
static mut TCPTABLE: TcpMux = TcpMux { slots: [Slot::Free; SLOTS], owners: [EP_NONE; SLOTS] };

/// 全局表单例（vnet 单线程：自验与 serve() 串行，无并发面——SAFETY：无
/// 别名窗口，每个函数体经此入口取唯一 &mut；`addr_of_mut!` 绕开
/// static_mut_refs 拒绝）。
pub(crate) fn mux() -> &'static mut TcpMux {
    unsafe { &mut *core::ptr::addr_of_mut!(TCPTABLE) }
}

/// rt_vmo 载荷抽取暂存（static 免大栈帧——main.rs IOB 家法；单线程独占窗：
/// serve 串行分派，用毕即弃，send_data 泵不经本缓冲）。
static mut VMO_STAGE: [u8; VMO_CHUNK] = [0; VMO_CHUNK];

/// LISTEN 失败形（serve() 翻译：Dup→ST_BAD / Full→ST_FULL）。
#[derive(Debug)]
pub(crate) enum ListenErr {
    /// 同口重听。
    Dup,
    /// 表满（无 Free 槽）。
    Full,
}

/// ACCEPT 失败形（serve() 翻译：NoSession→ST_NOSESSION / Again→ST_EAGAIN）。
#[derive(Debug)]
pub(crate) enum AcceptErr {
    /// lsid 非 Listen 槽（越界/已撤/非口）。
    NoSession,
    /// 口在但无就绪连接。
    Again,
}

/// 收帧 → GW TCP 段视图（eth→ipv4（src==GW_IP/dst==OUR_IP/proto TCP）→
/// parse_tcp）。**payload 先拷 pbuf**——返回的 TcpSeg 借 pbuf 不借 frame
/// （调用方随后的 act 写 IOB 不影响段视图，「先拷后应答」的 parse 版）；
/// payload 超 RX_SEG_MAX（=1460 满段域）或 pbuf 容量拒收不入状态机
/// （截断会腐化序号记账——宁拒勿断；拒收线锚**实际链路几何**（MTU 域）
/// 而非对端通告——NET-01 实证 SLIRP 不读我方 MSS 通告。超限帧对端重传
/// 同形仍拒 = 死锁面，由以太 MTU 1514 上限结构性兜底；IP/TCP 选项使
/// 帧超 RX_BUF_SZ 时第一道闸（recv_frame len 检查）先行拒收，同不死锁
/// 交付语义）。返回 (源口, 目的口, 段)。
fn parse_gw_tcp<'a>(frame: &[u8], pbuf: &'a mut [u8]) -> Option<(u16, u16, bt::TcpSeg<'a>)> {
    let e = np::parse_eth(frame)?;
    if e.ethertype != np::ET_IPV4 {
        return None;
    }
    let ip = np::parse_ipv4(e.payload)?;
    if ip.src != GW_IP || ip.dst != OUR_IP || ip.proto != np::IP_PROTO_TCP {
        return None;
    }
    let t = np::parse_tcp(ip.payload, ip.src, ip.dst)?;
    let n = t.payload.len();
    if n > RX_SEG_MAX || n > pbuf.len() {
        return None; // 超长段拒收
    }
    pbuf[..n].copy_from_slice(t.payload);
    Some((
        t.sport,
        t.dport,
        bt::TcpSeg {
            seq: t.seq,
            ack: t.ack,
            flags: bt::SegFlags {
                syn: t.flags.syn,
                ack: t.flags.ack,
                fin: t.flags.fin,
                rst: t.flags.rst,
            },
            window: t.window,
            mss: t.mss,
            payload: &pbuf[..n],
        },
    ))
}

/// 非本 Sess（session-0）段的表路由：①四元组匹配既有会话（Pending/Ready/
/// Data——sport=本地口/dport=远口）→ on_seg + rx 面交付 + act + 收账，
/// Pending 收到握手第三步 ACK（→Established）原地转 Ready；②无匹配 SYN（非
/// RST）× Listen 口 → accept 帽（ACCEPT_Q_MAX）未满且有 Free 槽 →
/// passive_open + SynAck（超帽/表满/口无 → 丢——TCP 不应答即丢，client 重传
/// 兜底）；③其余（孤儿 ACK/RST/杂散）丢弃。
#[allow(clippy::too_many_arguments)]
fn route_seg(
    d: &mut Dma,
    regs: *mut u32,
    mac: &[u8; 6],
    gw_mac: &[u8; 6],
    table: &mut TcpMux,
    sport: u16,
    dport: u16,
    seg: &bt::TcpSeg<'_>,
) {
    for i in 0..SLOTS {
        // 第一段（不可变探测）：四元组命中既有会话槽（0/1/2 = 种类标记）。
        let kind = match &table.slots[i] {
            Slot::Pending(s) if s.sport == dport && s.dport == sport => 0,
            Slot::Ready(s) if s.sport == dport && s.dport == sport => 1,
            Slot::Data(s) if s.sport == dport && s.dport == sport => 2,
            _ => continue,
        };
        // 第二段（Copy 拷出改写）：副本喂状态机后整写回。
        let mut s = match table.slots[i] {
            Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) => s,
            _ => continue, // 探测已保证会话槽（防御面）
        };
        // 准入预检（宁拒不腐化，首刀核心正确性件）：会话收缓冲放不下
        // 整段 → 不喂状态机、回当前 ACK（重复 ACK）靠对端重传——rcv_nxt
        // 不推进，DRAIN 腾空后重传段到达；截断交付 = rcv_nxt 已推进 +
        // 字节丢 = ACK 谎报的静默腐化面（NET-01 实证 SLIRP 不理我方窗口
        // 通告，超通告段是常态入站而非违约——原 rx_push 截断策略的防御
        // 假设已证伪）。空段恒过检（纯 ACK/FIN 无收缓冲面）。
        if s.rx_len + seg.payload.len() > s.rx.len() {
            println!(
                "vnet: tcp 准入拒段 sid={} rx_len={} seg={} cap={}",
                i as u32 + 1,
                s.rx_len,
                seg.payload.len(),
                s.rx.len()
            );
            s.act(d, regs, mac, gw_mac, bt::Action::Ack, &[]);
            // 状态机未动（Ack 无挂臂），槽原样回写（arm/tw 记账无变化）。
            table.slots[i] = match kind {
                0 => Slot::Pending(s),
                1 => Slot::Ready(s),
                _ => Slot::Data(s),
            };
            return; // 端口分配唯一 → 四元组命中即唯一
        }
        let out = s.conn.on_seg(seg);
        if let Some(del) = out.deliver {
            s.rx_push(del);
        }
        s.act(d, regs, mac, gw_mac, out.action, &[]);
        s.post_account();
        // SynRcvd→Established（握手第三步 ACK）：Pending → Ready 待 accept；
        // 其余种类不变（Pending/Ready 死会话由 accept 弃置扫收，Data 死会话
        // 留位供 poll CLOSED 旗）。
        let kind = if kind == 0 && s.conn.state == bt::State::Established { 1 } else { kind };
        table.slots[i] = match kind {
            0 => Slot::Pending(s),
            1 => Slot::Ready(s),
            _ => Slot::Data(s),
        };
        return; // 端口分配唯一 → 四元组命中即唯一
    }
    // ② 无匹配 SYN × Listen 口 → 被动打开。
    if seg.flags.syn && !seg.flags.rst {
        // 同时取监听槽下标与口：新槽属主继承监听槽属主（裁决单 1a-4）——
        // 只取回 `port` 会把 `li` 丢掉，继承无从取值。
        let listen = (0..SLOTS).find_map(|li| match table.slots[li] {
            Slot::Listen { port } if port == dport => Some((li, port)),
            _ => None,
        });
        if let Some((li, port)) = listen {
            if table.ready_on(port) < bt::ACCEPT_Q_MAX {
                if let Some(fi) = (0..SLOTS).find(|&j| matches!(table.slots[j], Slot::Free)) {
                    let iss = now() as u32;
                    if let Some((conn, out)) = bt::Conn::passive_open(iss, seg) {
                        let mut s = Sess::from_passive(conn, port, sport);
                        s.act(d, regs, mac, gw_mac, out.action, &[]); // SYN-ACK + RTO 挂臂
                        s.post_account();
                        table.slots[fi] = Slot::Pending(s);
                        table.owners[fi] = table.owners[li];
                    }
                }
            }
        }
    }
    // ③ 其余丢弃（TCP 丢段语义）。
}

/// 表定时泵：armed 会话 RTO 到 → on_rto 重发队头（act 内 arm_extend 保尾
/// 重挂、载荷切 Sess.tx 暂存；无重发面清臂——与 step RTO 分支同序）；
/// TIME_WAIT 到 → expire。探测/改写两段式同 route_seg。
fn pump_timers(d: &mut Dma, regs: *mut u32, mac: &[u8; 6], gw_mac: &[u8; 6], table: &mut TcpMux) {
    let t = now();
    for i in 0..SLOTS {
        // 第一段（不可变探测）：arm / tw 到期与否。
        let (arm_due, tw_due) = match &table.slots[i] {
            Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) => (
                matches!(&s.arm, Some(a) if t >= a.deadline),
                matches!(&s.tw, Some(x) if t >= *x),
            ),
            _ => continue,
        };
        if !arm_due && !tw_due {
            continue;
        }
        // 第二段（Copy 拷出改写）。
        let mut s = match table.slots[i] {
            Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) => s,
            _ => continue,
        };
        if arm_due {
            // RTO 到：on_rto 重发队头（act 内 arm_extend 保尾重挂；重发载荷
            // 切 Sess.tx 暂存）；无重发面（环空/到帽）清臂。
            let ev = s.conn.on_rto();
            if matches!(ev.action, bt::Action::None) {
                s.arm = None;
            } else {
                s.act(d, regs, mac, gw_mac, ev.action, &[]);
            }
        }
        if tw_due {
            s.conn.expire_timewait();
            s.tw = None;
        }
        s.post_account();
        table.slots[i] = match table.slots[i] {
            Slot::Pending(_) => Slot::Pending(s),
            Slot::Ready(_) => Slot::Ready(s),
            _ => Slot::Data(s),
        };
    }
}

/// 单发泵：收一帧（step_ns=0 → recv_frame(now()) 非阻塞单 poll 不睡；
/// >0 → now()+step_ns 睡步进）路由 + 表定时收账。serve() EAGAIN 空闲窗
/// （非阻塞 + wait_one 让出 CPU）与 drive_until（睡步进）共用。
pub(crate) fn pump_once(
    d: &mut Dma,
    regs: *mut u32,
    mac: &[u8; 6],
    gw_mac: &[u8; 6],
    table: &mut TcpMux,
    step_ns: u64,
) {
    let dl = if step_ns == 0 { now() } else { now() + step_ns };
    let frame = match recv_frame(d, regs, dl) {
        Some(f) => f,
        None => {
            pump_timers(d, regs, mac, gw_mac, table);
            return;
        }
    };
    let mut pbuf = [0u8; RX_SEG_MAX];
    if let Some((sport, dport, seg)) = parse_gw_tcp(frame, &mut pbuf) {
        route_seg(d, regs, mac, gw_mac, table, sport, dport, &seg);
    }
    pump_timers(d, regs, mac, gw_mac, table);
}

/// 谓词驱动泵：直到谓词真或帽到（表会话收口全靠它——含 TIME_WAIT 泵）。
/// 返回谓词是否达成。A2-3 起 serve 命名 RT 臂直用（ACK 等待谓词）。
pub(crate) fn drive_until(
    d: &mut Dma,
    regs: *mut u32,
    mac: &[u8; 6],
    gw_mac: &[u8; 6],
    table: &mut TcpMux,
    pred: impl Fn(&TcpMux) -> bool,
    cap: u64,
) -> bool {
    while !pred(table) {
        if now() >= cap {
            return false;
        }
        pump_once(d, regs, mac, gw_mac, table, POLL_STEP_NS);
    }
    true
}

/// 离场收口的 FIN 入环一步（[`Sess::shutdown_tw`] 与
/// [`TcpMux::fin_owner_slots`] 共用）：对会话 `s` 发 FIN。Established：环有
/// 空位即入环，排在未确认数据之后（满环时 berry-tcp 的 `close()` 被拒且不
/// 动状态，下一步再试——环位随 ACK 腾出，FinWait1 态的 ACK 处理会弹已确认
/// 的数据段）。CloseWait：须环空才入环——转 LastAck 之后入段处理只认环头
/// 的 FIN、不弹已确认的数据段，FIN 排在数据之后就永远到不了环头；环里的
/// 数据先由 ACK（CloseWait 仍走共路处理）与 RTO 重发收干净。其余态无动作
/// （已 Closed 直过；FinWait / LastAck / TimeWait 的 FIN 已在环上）。
fn fin_step(s: &mut Sess, d: &mut Dma, regs: *mut u32, mac: &[u8; 6], gw_mac: &[u8; 6]) {
    let ready = match s.conn.state {
        bt::State::Established => true,
        bt::State::CloseWait => s.conn.tx_inflight() == 0,
        _ => false,
    };
    if !ready {
        return;
    }
    let ev = s.conn.close();
    if !matches!(ev.action, bt::Action::None) {
        s.act(d, regs, mac, gw_mac, ev.action, &[]);
        s.post_account();
    }
}

// ==================== session-0 RT 流水线（四刀 P6/P8/P9）====================
//
// 「入环即注册挂起 op，应答延迟至完成」：libc Client 臂 K 窗（
// netdproto RT_PIPE_K）发来的 ≤K 个在途 RT 各注册一条挂起记录，回显流
// 按 op 序填充（echod/SLIRP 拼段准入几何 = RT_ECHO_MAX），完成判据 =
// echo 收齐 + snd_una 覆盖本 op 末段尾——完成/超时/会话死进完成队列，
// serve 每泵步后 drain 发应答（seq 戳配对）。超时记录保留至 echo 收齐
// 才弃置（流位对齐——迟到 echo 字节不致错位下一 op，对抗面必测）。

/// 挂起 op 记录（FIFO 环槽）。
#[derive(Clone, Copy)]
struct SessOp {
    /// netdproto 请求尾随 seq（v1 形串行消费者 = None——应答同形零漂移）。
    seq: Option<u8>,
    /// 请求载荷长（回显期望长）。
    len: usize,
    /// 本 op 末段后的 snd_nxt（完成判据：snd_una wrapping 覆盖）。
    end: u32,
    echo_got: usize,
    deadline: u64,
    /// 已应答 TIMEOUT、记录保留至 echo 收齐（流位对齐）。
    timed_out: bool,
}

/// 完成记录（serve 应答面——echo 数据内联，槽位复用不悬空）。`src` 是请
/// 求的来料端点：应答恒发来料端点，完成是异步的（入环与应答之间隔着
/// 若干泵步），来料端点只有入环时知道——故在入完成队列时戳上（裁决单
/// 1a-9）；`src` 在完成时已不是活端点的完成项由 drain 弃置。
#[derive(Clone, Copy)]
pub(crate) struct RtDone {
    pub(crate) src: EpId,
    pub(crate) seq: Option<u8>,
    pub(crate) st: u8,
    pub(crate) echo: [u8; ndp::TCP_DATA_MAX],
    pub(crate) len: usize,
}

/// session-0 挂起 op 队列 + 完成队列（定槽环 ×2——零分配家法）。单例
/// 静态（vnet 单线程：自验与 serve 串行；session-0 独占——表会话无此面）。
pub(crate) struct RtPipe {
    /// 挂起 op 的属主端点：session-0 的属主，OPEN 成功时随 [`RtPipe::reset`]
    /// 置，接管与回收时随之变。它是完成项 `src` 的唯一来源——入环的 RT
    /// 请求在分派臂已过属主校验，故 `owner` 即来料端点。
    owner: EpId,
    ops: [Option<SessOp>; ndp::RT_PIPE_K],
    ops_head: usize,
    ops_tail: usize,
    /// 显式占用计数（head==tail 的满/空歧义不可用模算术消解——K=2 时
    /// 双 op 在环被算成空 = 回显超收+完成丢失,四刀实测实抓;计数与
    /// head/tail 同步维护）。
    ops_len: usize,
    echo: [[u8; ndp::TCP_DATA_MAX]; ndp::RT_PIPE_K],
    done: [Option<RtDone>; ndp::RT_PIPE_K],
    done_head: usize,
    done_tail: usize,
    done_len: usize,
    /// 超收防御计数（无挂起 op 可承接的回显字节——诊断面）。
    overflow: usize,
}

static mut RTPIPE: RtPipe = RtPipe {
    owner: EP_NONE,
    ops: [None; ndp::RT_PIPE_K],
    ops_head: 0,
    ops_tail: 0,
    ops_len: 0,
    echo: [[0; ndp::TCP_DATA_MAX]; ndp::RT_PIPE_K],
    done: [None; ndp::RT_PIPE_K],
    done_head: 0,
    done_tail: 0,
    done_len: 0,
    overflow: 0,
};

/// 全局 RtPipe 单例（SAFETY 同 [`mux`]：单线程无别名窗口）。
pub(crate) fn rtpipe() -> &'static mut RtPipe {
    unsafe { &mut *core::ptr::addr_of_mut!(RTPIPE) }
}

impl RtPipe {
    /// 清场并改记属主：session-0 的新纪元起点（OPEN 成功、或可接管会话
    /// 被腾位后建新会话）。`owner` 取本次 OPEN 的来料端点——此后入环的
    /// RT 请求须过 `owner_allows(src, owner)`，完成项的 `src` 戳它。
    pub(crate) fn reset(&mut self, owner: EpId) {
        self.owner = owner;
        self.ops = [None; ndp::RT_PIPE_K];
        self.ops_head = 0;
        self.ops_tail = 0;
        self.ops_len = 0;
        self.done = [None; ndp::RT_PIPE_K];
        self.done_head = 0;
        self.done_tail = 0;
        self.done_len = 0;
    }

    /// 只清挂起 op 环（完成队列保留——CLOSE 收口期完成的 op 应答仍由
    /// serve 循环头 drain 送出，seq 配对无次序约束）。`ops_len` 随槽同
    /// 归零——不变量「ops_len = Some 槽数」在此破则 stale 期 `busy()` 恒真
    /// 空转（实害）＋ [`RtPipe::poll`] 的 `unwrap` 对 None 槽 panic（潜在
    /// 面：当前调用图 poll 于 stale 期不可达——无 sess 会话早退＋下轮
    /// OPEN 先 reset；F108 标注防按字面理解）——下轮 OPEN 的 `reset()`
    /// 才自愈。
    pub(crate) fn reset_ops(&mut self) {
        self.ops = [None; ndp::RT_PIPE_K];
        self.ops_head = 0;
        self.ops_tail = 0;
        self.ops_len = 0;
    }

    fn olen(&self) -> usize {
        self.ops_len
    }

    pub(crate) fn has_ops(&self) -> bool {
        self.olen() != 0
    }

    /// 会话-0 是否有待驱动面（serve 等待窗节拍判据——P9 短 tick 面）：
    /// 挂起 op 在途 **或完成队列未 drain**（完成即答的时延面——done 在队
    /// 而 tick 取 SVC_IDLE = 应答白等 10s 心跳，四刀实测 10.2s/op 主因）。
    pub(crate) fn busy(sess: &Option<Sess>) -> bool {
        let rtp_has = rtpipe_olen_snapshot();
        let done_has = rtpipe_done_snapshot();
        let arm_alive = match sess {
            Some(s) => s.arm.is_some() || s.tw.is_some(),
            None => false,
        };
        rtp_has || done_has || arm_alive
    }

    fn push_done(&mut self, seq: Option<u8>, st: u8, echo: &[u8]) {
        let t = self.done_tail;
        if self.done_len == ndp::RT_PIPE_K {
            // 完成队列满：不变量「每 op 终身至多一条终局应答」破——两次
            // drain 之间曾在挂起环里的 op 不超过 K 个（收口环内不入环、
            // serve 两次 drain 之间至多一次分派入环），[`RtPipe::poll`] 的
            // 死臂又跳过已答 TIMEOUT 的记录，done_len 至多 K。防御 loud。
            println!("vnet: rt done 队列满（防御面不应到达）");
            trap();
        }
        let mut e = [0u8; ndp::TCP_DATA_MAX];
        let n = echo.len().min(e.len());
        e[..n].copy_from_slice(&echo[..n]);
        self.done[t] = Some(RtDone { src: self.owner, seq, st, echo: e, len: n });
        self.done_tail = (t + 1) % ndp::RT_PIPE_K;
        self.done_len += 1;
    }

    /// 完成队列 drain（FIFO）。
    pub(crate) fn pop_done(&mut self) -> Option<RtDone> {
        if self.done_len == 0 {
            return None;
        }
        let r = self.done[self.done_head].take();
        self.done_head = (self.done_head + 1) % ndp::RT_PIPE_K;
        self.done_len -= 1;
        r
    }

    /// 入环即注册（四刀 P8 session-0 RT 臂）：环容量准入（空槽 ≥
    /// ceil(len/MSS) + op 槽空——`Err(ST_BUSY)` 背压，客户端同 seq 重发）
    /// → 分批入环（批量 tx）→ 注册挂起 op。`Err(ST_BAD)` = 会话态不可用。
    ///
    /// 暂存容量跨层不变量（F88 钉板＋F121 容量闸＋五刀② 紧缩后语义，
    /// 动此边界前必读）：`post_account` 每收 ACK 按
    /// [`bt::Conn::tx_retx_floor`]（环头 Data 段首）部分紧缩——占用 =
    /// 未确认在途字节（snd_nxt−tx_seq0），高水位不再跨纪元存续；
    /// floor≥tx_seq0+tx_len（环空／环头 Syn|Fin／FIN+1 面）时整体失效。
    /// F121 闸按在途字节执法，ACK 推进即部分解闸（echo 门解锁件），
    /// 环空为全解特例；五刀② 紧缩 TX_CAP 须保 K×TCP_DATA_MAX ≤ 新值
    /// （编译期钉 :121），否则稳态 BUSY 风暴。错误路径由 RTO 死亡
    /// （3+6+12s 三连重发后第 4 次 24s 到期弃链 ≈ 45s）< op 帽 60s 兜住；
    /// 防御窗门拒（准入过检仍拒）下 BUSY 重发会把同内容错位重暂存——
    /// 浅偏移=echo 流错位；深偏移（纪元内已发 ≥263B）的越界 trap 形态
    /// 由 F121 闸拒于入环前闭合。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn enqueue(
        &mut self,
        sess: &mut Sess,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        data: &[u8],
        seq: Option<u8>,
        deadline: u64,
    ) -> Result<(), u8> {
        if sess.conn.state != bt::State::Established {
            return Err(ndp::ST_BAD);
        }
        let need = data.len().div_ceil(bt::MSS as usize);
        let free = bt::TX_SLOTS - sess.conn.tx_inflight();
        if self.olen() == ndp::RT_PIPE_K || free < need {
            println!(
                "vnet: rt busy seq={:?} len={} need={} free={} ops={}",
                seq, data.len(), need, free, self.olen()
            );
            return Err(ndp::ST_BUSY);
        }
        // 暂存容量闸（F121，非阻塞形——与环容量 BUSY 同轨）：F105 构造
        // （紧缩前形态）——客户端 read 清 res_pending 后新 op 准入重开，
        // 而旧纪元尾段未全 ACK 时基点不前移，新 op 落旧基点连暂存可越
        // TX_CAP 击 act_q Data 臂防御 trap（五刀③新几何构造：K=3 纪元
        // A/B/C 三 op 750 在途 → 完成+回显被应用 read 收走 → D 准入
        // 重开落 off=750 暂存至 1000（余 24B 不足下一 op）→ E 再入
        // 1250>1024 拒——紧缩前形态；紧缩后 ACK 推进即部分解闸，此构造
        // 的暂存量已被在途字节界住）。
        // 环/op 有空槽 ≠ 暂存有余位：不足即 BUSY——同 seq 退避重发（客户端
        // 60s 全局帽 F87 兜底，二者组成完整背压环）；ACK 推进使部分紧缩
        // 腾位、环空为全解特例，重发即过。
        let staged = if sess.tx_len == 0 {
            0
        } else {
            sess.conn.snd_nxt.wrapping_sub(sess.tx_seq0) as usize
        };
        if staged + data.len() > sess.tx.len() {
            println!(
                "vnet: rt busy(staging) seq={:?} len={} staged={}",
                seq, data.len(), staged
            );
            return Err(ndp::ST_BUSY);
        }
        // 整 op 口径系结构必然（F123 成文，与 send_data 段片形 :1571 相对）：
        // 本函数注册 SessOp 覆盖整 op 长度、RTO 重发按 (seq−tx_seq0) 跨全
        // op 跨度切暂存、echo 记账按 op.len——三面都要求暂存 all-or-nothing
        // （要么全入要么 BUSY），段片形部分入暂存会破 op 语义；send_data
        // 无 op 注册故可逐段闸＋阻塞泵等。
        let mut q = TxBatch::new();
        let mut off = 0usize;
        while off < data.len() {
            let end = (off + bt::MSS as usize).min(data.len());
            let ev = sess.conn.send((end - off) as u32);
            match ev.action {
                bt::Action::Data { .. } => {
                    sess.act_q(d, regs, mac, gw_mac, ev.action, &data[off..end], &mut q);
                    off = end;
                }
                _ => {
                    // 准入已过检仍拒 = 窗门（SLIRP 65535 域不可达）/态变——
                    // 防御面：已入环段留在环内靠 ACK/关闭收口，本 op 不注册
                    // 背压重发。
                    crate::tx_flush_batch(d, regs, &mut q);
                    return Err(ndp::ST_BUSY);
                }
            }
        }
        crate::tx_flush_batch(d, regs, &mut q);
        self.ops[self.ops_tail] = Some(SessOp {
            seq,
            len: data.len(),
            end: sess.conn.snd_nxt,
            echo_got: 0,
            deadline,
            timed_out: false,
        });
        self.ops_tail = (self.ops_tail + 1) % ndp::RT_PIPE_K;
        self.ops_len += 1;
        Ok(())
    }

    /// 回显流按 op 序切分填充（FIFO 头起逐 op 灌满；无承接者的字节计
    /// 超收防御——op 靠相位帽收口，宁超时不腐化）。
    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        let mut b = bytes;
        let mut idx = self.ops_head;
        let mut n = self.olen();
        while n > 0 && !b.is_empty() {
            let Some(op) = self.ops[idx].as_mut() else { break };
            let want = op.len - op.echo_got;
            let c = want.min(b.len());
            self.echo[idx][op.echo_got..op.echo_got + c].copy_from_slice(&b[..c]);
            op.echo_got += c;
            b = &b[c..];
            idx = (idx + 1) % ndp::RT_PIPE_K;
            n -= 1;
        }
        if !b.is_empty() {
            self.overflow += b.len();
            println!(
                "vnet: rt 回显超收 {}B（无挂起 op 承接，累计 {}）",
                b.len(), self.overflow
            );
        }
    }

    /// 完成收割（回显流严格有序 ⇒ 只有队头 op 可完成）：echo 齐 + snd_una
    /// 覆盖末段 → OK；帽到 → TIMEOUT 应答但记录保留（流位对齐）；已超时
    /// op 的迟到 echo 收齐 → 静默弃置。会话死（Closed：RST／重传到帽；
    /// CloseWait：对端已 FIN，该态不可收发，判据同 [`Sess::reclaimable`]）
    /// → 余下尚未答过的挂起 op 即刻 BAD 收口；已答过 TIMEOUT 的记录
    /// 只弹不答（每个 op 终身至多一条终局应答——收口环内 TIMEOUT 与
    /// BAD 可叠加，由死臂跳过已答记录保证完成队列不被撑爆）。
    ///
    /// 次序是「先收割、后判死」：对端回显完就关连接时，回显与 FIN 会在同一
    /// 突发里到齐——回显已在流里的 op 是真完成，必须答 OK；先判死会把它们
    /// 一律打成 BAD（CloseWait 入可接管集后新开的回归面）。死臂不读钟。
    pub(crate) fn poll(&mut self, sess: &Sess) {
        // 第一遍：只收已经齐备的完成项，不读钟、不判超时。
        loop {
            if self.olen() == 0 {
                return;
            }
            let op = self.ops[self.ops_head].unwrap();
            if op.timed_out {
                if op.echo_got >= op.len {
                    // 迟到 echo 收齐——流位对齐后弃置，下一 op 干净。
                    self.ops[self.ops_head] = None;
                    self.ops_head = (self.ops_head + 1) % ndp::RT_PIPE_K;
                    self.ops_len -= 1;
                    continue;
                }
                break; // 等迟到回显（帽内）
            }
            let covered = sess.conn.snd_una.wrapping_sub(op.end) < 0x8000_0000;
            if op.echo_got >= op.len && covered {
                let hi = self.ops_head;
                let mut ebuf = [0u8; ndp::TCP_DATA_MAX];
                ebuf[..op.len].copy_from_slice(&self.echo[hi][..op.len]);
                self.push_done(op.seq, ndp::ST_OK, &ebuf[..op.len]);
                self.ops[self.ops_head] = None;
                self.ops_head = (self.ops_head + 1) % ndp::RT_PIPE_K;
                self.ops_len -= 1;
                continue;
            }
            break; // 队头未完成——后面必然也未完成（流序不变式）
        }
        if sess.reclaimable() {
            while self.ops_len > 0 {
                let op = self.ops[self.ops_head].unwrap();
                // 已答过 TIMEOUT 的记录只弹不答：每个 op 终身至多一条终局
                // 应答（OK、TIMEOUT、BAD 三取一）——CLOSE 收口环内不 drain，
                // 叠答会把完成队列撑到 K 条以上。
                if !op.timed_out {
                    self.push_done(op.seq, ndp::ST_BAD, &[]);
                }
                self.ops[self.ops_head] = None;
                self.ops_head = (self.ops_head + 1) % ndp::RT_PIPE_K;
                self.ops_len -= 1;
            }
            return;
        }
        // 队头未完成且会话仍活：只对队头判帽（已报过 TIMEOUT 的队头只等
        // 迟到回显，不再读钟）。
        let mut op = self.ops[self.ops_head].unwrap();
        if op.timed_out || now() < op.deadline {
            return;
        }
        op.timed_out = true;
        self.ops[self.ops_head] = Some(op);
        self.push_done(op.seq, ndp::ST_TIMEOUT, &[]);
    }
}

/// [`RtPipe::busy`] 的只读快照（单线程下立取；隔一层避免双 &mut）。
fn rtpipe_olen_snapshot() -> bool {
    // SAFETY: 只读；唯一写点与本调用方同线程串行。
    unsafe { (*core::ptr::addr_of!(RTPIPE)).olen() != 0 }
}

/// 完成队列非空快照（busy 判据的 drain 面）。
fn rtpipe_done_snapshot() -> bool {
    // SAFETY: 只读；同上。
    unsafe { (*core::ptr::addr_of!(RTPIPE)).done_len != 0 }
}

/// serve 泵步（四刀 P8/P9）：session-0 挂起 op 在席时的驱动面——突发
/// 收帧（帧已在环即连步不睡）、纯 ACK 暂存突发尾一次 flush（每突发一
/// 发送量子）、RtPipe 完成收割。sess None 时退化为表泵（hostfwd 面，
/// 零漂移）。返回本步是否消费到帧（按 `recv_frame` 返 Some 计——CLOSE
/// 收口环据此决定睡不睡；serve 的 EAGAIN 泵路不读返回值）。
pub(crate) fn pump_serve(
    d: &mut Dma,
    regs: *mut u32,
    mac: &[u8; 6],
    gw_mac: &[u8; 6],
    table: &mut TcpMux,
    sess: &mut Option<Sess>,
    scratch: &mut [u8],
) -> bool {
    // 「消费到帧」判据：recv_frame 每返一次 Some 恰把 rx_harvested 推进
    // 一次（收割对账的自由运行计数），步前后取值比较即得——不必改
    // step_q 的返回形（帧与定时到点在它的返回值里同为 Ok(0)，分不开）。
    let harvested0 = d.rx_harvested;
    let Some(s) = sess else {
        pump_once(d, regs, mac, gw_mac, table, 0);
        return d.rx_harvested != harvested0;
    };
    let rtp = rtpipe();
    s.hold_ack = true;
    let mut burst = 0usize;
    loop {
        let mut q = TxBatch::new();
        // cap=now() → recv 非阻塞单 poll 不睡（帧已在环即 Ok，定时到点
        // 亦 Ok(0) 续驱动；无事件 Err 收突发）。
        match s.step_q(d, regs, mac, gw_mac, table, now(), scratch, &mut q) {
            Ok(n) => {
                if n > 0 {
                    rtp.feed(&scratch[..n]);
                }
                crate::tx_flush_batch(d, regs, &mut q);
                burst += 1;
                if burst >= 16 {
                    break; // 防御帽（持续流帧下次泵续收）
                }
            }
            Err(()) => {
                crate::tx_flush_batch(d, regs, &mut q);
                break;
            }
        }
    }
    s.ack_flush(d, regs, mac, gw_mac);
    rtp.poll(s);
    s.hold_ack = false;
    d.rx_harvested != harvested0
}

impl TcpMux {
    /// sid → 槽索引（sid = 槽号+1，域 1..=SLOTS；0/越界 None）。
    fn idx_of(sid: u32) -> Option<usize> {
        if sid == 0 || sid > SLOTS as u32 {
            None
        } else {
            Some(sid as usize - 1)
        }
    }

    /// 清场（selftest / serve() 起点确定性）：槽与属主一并归零。
    pub(crate) fn reset(&mut self) {
        self.slots = [Slot::Free; SLOTS];
        self.owners = [EP_NONE; SLOTS];
    }

    /// 槽 `sid` 的属主端点：Listen 槽与各会话槽返其属主；Free 槽与越界
    /// sid 返 `None`——调用方按无属主处置（`vnet::owner_allows` 对
    /// [`EP_NONE`] 恒假，即拒收：空槽上的引用没有任何来料方能通过）。
    pub(crate) fn owner_of(&self, sid: u32) -> Option<EpId> {
        let i = Self::idx_of(sid)?;
        match self.slots[i] {
            Slot::Free => None,
            _ => Some(self.owners[i]),
        }
    }

    /// 改记在册槽的属主（ACCEPT 以监听槽当时的属主显式覆写数据槽——裁决
    /// 单 1a-4）。Free 槽与越界 sid 不动：属主只随槽的生命周期走，写空槽
    /// 会让下一次 `listen` 之前的槽带上陈属主。
    pub(crate) fn set_owner(&mut self, sid: u32, owner: EpId) {
        if let Some(i) = Self::idx_of(sid) {
            if !matches!(self.slots[i], Slot::Free) {
                self.owners[i] = owner;
            }
        }
    }

    /// LISTEN：占一 Free 槽记口并把属主记为 `owner`（来料端点——新监听
    /// 槽的属主取来料端点）；同口重听 Dup、无空槽 Full。
    pub(crate) fn listen(&mut self, port: u16, owner: EpId) -> Result<u32, ListenErr> {
        let mut free: Option<usize> = None;
        for i in 0..SLOTS {
            match self.slots[i] {
                Slot::Listen { port: p } if p == port => return Err(ListenErr::Dup),
                Slot::Free if free.is_none() => free = Some(i),
                _ => {}
            }
        }
        let i = free.ok_or(ListenErr::Full)?;
        self.slots[i] = Slot::Listen { port };
        self.owners[i] = owner;
        Ok(i as u32 + 1)
    }

    /// lsid → (监听槽下标, 监听口)（非 Listen 槽 None）。下标给 ACCEPT 取
    /// 监听槽属主用。
    fn listen_slot_of(&self, lsid: u32) -> Option<(usize, u16)> {
        let i = Self::idx_of(lsid)?;
        match self.slots[i] {
            Slot::Listen { port } => Some((i, port)),
            _ => None,
        }
    }

    /// 查询本地端口是否已被任意在用槽（Listen / Pending / Ready / Data）占用，
    /// 供出站临时端口分配避让。
    pub(crate) fn has_local_port(&self, port: u16) -> bool {
        self.slots.iter().any(|s| match s {
            Slot::Listen { port: p } => *p == port,
            Slot::Pending(v) | Slot::Ready(v) | Slot::Data(v) => v.sport == port,
            Slot::Free => false,
        })
    }

    /// 口上待 accept 的就绪数（Ready 且未死——Closed 弃置不计（accept 幻
    /// 影防线）、Pending 握手中不计）。
    fn ready_on(&self, port: u16) -> usize {
        self.slots
            .iter()
            .filter(|s| {
                matches!(s, Slot::Ready(v) if v.sport == port && v.conn.state != bt::State::Closed)
            })
            .count()
    }

    /// ACCEPT：先回收该口 Closed 弃置（Pending/Ready 死会话——无人认领，
    /// 留位只挤占容量）→ Free（属主随之清），再取首条活 Ready → Data
    /// （**槽位不变 → sid 不变**——accept 只改种类；属主以监听槽**当时**
    /// 的属主显式覆写：被动打开时新槽已继承过一次，但监听槽若其间被
    /// CLOSE 再由另一端点重听，两值分叉，以认领时的监听槽为准）。无活就
    /// 绪 Again；lsid 非 Listen 槽 NoSession。
    pub(crate) fn accept(&mut self, lsid: u32) -> Result<u32, AcceptErr> {
        let (li, port) = self.listen_slot_of(lsid).ok_or(AcceptErr::NoSession)?;
        for i in 0..SLOTS {
            let dead = match &self.slots[i] {
                Slot::Pending(s) | Slot::Ready(s) => {
                    s.sport == port && s.conn.state == bt::State::Closed
                }
                _ => false,
            };
            if dead {
                self.slots[i] = Slot::Free;
                self.owners[i] = EP_NONE;
            }
        }
        for i in 0..SLOTS {
            let hit = match &self.slots[i] {
                Slot::Ready(s) => s.sport == port && s.conn.state != bt::State::Closed,
                _ => false,
            };
            if hit {
                let s = match self.slots[i] {
                    Slot::Ready(s) => s,
                    _ => unreachable!("探测已保证 Ready"),
                };
                self.slots[i] = Slot::Data(s);
                let lowner = self.owners[li];
                self.set_owner(i as u32 + 1, lowner);
                return Ok(i as u32 + 1);
            }
        }
        Err(AcceptErr::Again)
    }

    /// POLL：Listen 槽 → (0, ready_on)（可接数面）；会话槽 → flags
    /// （WRITABLE=Established / CLOSED=Closed）+ rbytes=rx_len；Free/越界
    /// None（serve() 翻 ST_NOSESSION）。
    pub(crate) fn poll_of(&self, sid: u32) -> Option<(u8, u16)> {
        let slot = self.slots.get(Self::idx_of(sid)?)?;
        match slot {
            Slot::Listen { port } => Some((0, self.ready_on(*port) as u16)),
            Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) => {
                let mut flags = 0u8;
                if s.conn.state == bt::State::Established {
                    flags |= ndp::POLL_FLAG_WRITABLE;
                }
                if s.conn.state == bt::State::Closed {
                    flags |= ndp::POLL_FLAG_CLOSED;
                }
                Some((flags, s.rx_len as u16))
            }
            Slot::Free => None,
        }
    }

    /// 会话槽状态视图（自验谓词面）。
    fn state_of(&self, sid: u32) -> Option<bt::State> {
        match self.slots.get(Self::idx_of(sid)?)? {
            Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) => Some(s.conn.state),
            _ => None,
        }
    }

    /// 会话槽 rx 驻留字节数（自验谓词面）。
    fn rx_len_of(&self, sid: u32) -> Option<usize> {
        match self.slots.get(Self::idx_of(sid)?)? {
            Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) => Some(s.rx_len),
            _ => None,
        }
    }

    /// 会话槽 rx 拷出（自验对拍面；返回拷出字节数）。
    fn rx_copy(&self, sid: u32, out: &mut [u8]) -> Option<usize> {
        let s = match self.slots.get(Self::idx_of(sid)?)? {
            Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) => s,
            _ => return None,
        };
        let n = s.rx_len.min(out.len());
        out[..n].copy_from_slice(&s.rx[..n]);
        Some(n)
    }

    /// 会话槽 rx 收割（A2-3 DRAIN 数据面）：拷出 + `copy_within` 压实消费
    ///（memmove 语义，重叠安全——P6 A-7 组帧坑的正面形态）。返回收割字节数
    ///（可为 0——「POLL 报过 rbytes 后串行收割必非零」由调用方节奏保证，
    /// 协议面诚实报 0 而非错）。Free/Listen/越界 None（serve() 翻 ST_BAD
    /// ——Form::Tcp 域内无 NOSESSION 位，诊断位留 Form::Poll）。
    pub(crate) fn rx_drain(&mut self, sid: u32, out: &mut [u8]) -> Option<usize> {
        let s = match self.slots.get_mut(Self::idx_of(sid)?)? {
            Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) => s,
            _ => return None,
        };
        let take = s.rx_len.min(out.len());
        out[..take].copy_from_slice(&s.rx[..take]);
        s.rx.copy_within(take..s.rx_len, 0);
        s.rx_len -= take;
        Some(take)
    }

    /// DRAIN 的 VMO 形（三轨统一契约 drain_vmo）：收割字节直写随行客户端
    /// VMO——take = min(rx_len, [`VMO_CHUNK`]) 经 berry_vmo_write 后
    /// copy_within 压实消费（与 [`TcpMux::rx_drain`] 同构，免应答 inline
    /// 中转）。死 sid（Free/Listen/越界）None；**客户端供给 handle 的
    /// vmo_write 失败同样 None**——两路都 ST_BAD，服务不死。
    ///
    /// 错误面纪律（与 DMA 面有意分道，**防后人统一**）：本函数操作的是
    /// **客户端随行 handle**（客户端资产）——坏 VMO/未 commit/尺寸不足是
    /// 客户端错误，答 ST_BAD + serve 尾部 close 环收别名即止（vblk blk
    /// READ 臂同款）；DMA 面（main.rs 自有 d.vmo 上的 vmo_write/read）失败
    /// = 传输层断链 trap 是**另一族**——那边是自建常驻资产，断链即真死。
    /// 勿把两族错误面并轨。
    pub(crate) fn rx_drain_vmo(&mut self, sid: u32, vmo: Handle) -> Option<usize> {
        let s = match self.slots.get_mut(Self::idx_of(sid)?)? {
            Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) => s,
            _ => return None,
        };
        let take = s.rx_len.min(VMO_CHUNK);
        // take=0（零收成）不触 VMO——诚实 0 值（「POLL 后串行收割必非零」的
        // 节奏面语义与 rx_drain 同注）。
        if take > 0 && berry_vmo_write(vmo, s.rx.as_ptr(), 0, take) != 0 {
            return None; // 客户端 VMO 访问失败——ST_BAD 面（纪律见上注）
        }
        s.rx.copy_within(take..s.rx_len, 0);
        s.rx_len -= take;
        Some(take)
    }

    /// 会话槽无挂臂谓词（send 的 ACK 已到——自验同步点；A2-3 起 serve
    /// 命名 RT 臂的收口谓词：Closed 态 arm 亦空 = RST-in-wait 可接受裁定）。
    pub(crate) fn arm_idle(&self, sid: u32) -> Option<bool> {
        match self.slots.get(Self::idx_of(sid)?)? {
            Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) => Some(s.arm.is_none()),
            _ => None,
        }
    }

    /// 表会话上发数据（二刀多段化 + 四刀 P7 容量化）：data 按 MSS 分批
    /// 入环（环满/越窗时 pump_once 泵等位，帽 = SEND_CAP_NS 内——「去
    /// up-front 独占拒,保逐段泵等位」：连续命名 RT 的环占用由泵收口，非
    /// BUSY 拒面）。仅 Ready/Data 槽（Pending 握手中 / Closed 不可发）→
    /// false；拷出改写两段式同 route_seg——阻塞泵后表内状态已变，逐分片
    /// 重取副本。四刀 P8 起命名 RT 臂不再 drive_until arm_idle（入环即
    /// ST_OK「入环受纳，ACK 归泵收口」——应答字节形状零漂移，时序提前；
    /// 重传臂由 serve 空闲泵收口）。
    pub(crate) fn send_data(
        &mut self,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        sid: u32,
        data: &[u8],
    ) -> bool {
        let i = match Self::idx_of(sid) {
            Some(i) => i,
            None => return false,
        };
        let ready_kind = match &self.slots[i] {
            Slot::Ready(_) => 1,
            Slot::Data(_) => 2,
            _ => return false,
        };
        let mut off = 0usize;
        let send_cap = now() + SEND_CAP_NS;
        while off < data.len() {
            // 泵后表内状态已变：逐分片重取副本（send/act 改写即写回）。
            let mut s = match self.slots[i] {
                Slot::Ready(s) | Slot::Data(s) => s,
                _ => return false, // 防御面（泵不换槽种类）
            };
            let end = (off + bt::MSS as usize).min(data.len());
            // 暂存容量闸（verify 波实抓）：入环即答后命名 RT 连发可在 ACK
            // 归泵前把 snd_nxt−tx_seq0 推过 TX_CAP——act_q Data 臂的暂存
            // 越界 trap 即崩（echo 相 16KB 连发 3 op 必中）。环有空槽 ≠
            // 暂存有余位：暂存容不下下一片时泵等位（五刀② 紧缩后 ACK 推进
            // 即部分紧缩腾位解闸，环空整体失效为全解特例——tx_len==0 时
            // 暂存空、tx_seq0 陈值不算在途），帽内；ACK 跟得上时零等待
            // ——入环即答时序不受扰。
            let staged = if s.tx_len == 0 {
                0
            } else {
                s.conn.snd_nxt.wrapping_sub(s.tx_seq0) as usize
            };
            if staged + (end - off) > s.tx.len() {
                if s.conn.state != bt::State::Established {
                    self.slots[i] = if ready_kind == 1 { Slot::Ready(s) } else { Slot::Data(s) };
                    return false;
                }
                if now() >= send_cap {
                    println!("vnet: rt send 暂存等位帽到 sid={} off={}", sid, off);
                    return false;
                }
                self.slots[i] = if ready_kind == 1 { Slot::Ready(s) } else { Slot::Data(s) };
                pump_once(d, regs, mac, gw_mac, self, POLL_STEP_NS);
                continue;
            }
            let ev = s.conn.send((end - off) as u32);
            if let bt::Action::Data { .. } = ev.action {
                let mut q = TxBatch::new();
                s.act_q(d, regs, mac, gw_mac, ev.action, &data[off..end], &mut q);
                crate::tx_flush_batch(d, regs, &mut q);
                s.post_account();
                self.slots[i] = if ready_kind == 1 { Slot::Ready(s) } else { Slot::Data(s) };
                off = end;
                continue;
            }
            if s.conn.state != bt::State::Established {
                // 拒面 loud 诊断（排障期；绿路零输出）：state≠Established /
                // len 越域（0 或 >MSS）两面一次可辨。
                println!(
                    "vnet: rt bad sid={} len={} state={:?} infl={} rx={} una=0x{:x} nxt=0x{:x}",
                    sid,
                    data.len(),
                    s.conn.state,
                    s.conn.inflight_kind(),
                    s.rx_len,
                    s.conn.snd_una,
                    s.conn.snd_nxt
                );
                self.slots[i] = if ready_kind == 1 { Slot::Ready(s) } else { Slot::Data(s) };
                return false;
            }
            // 环满/越窗：泵一步等位（ACK 弹槽/窗更新解锁；帽内）。
            if now() >= send_cap {
                println!("vnet: rt send 等位帽到 sid={} off={}", sid, off);
                return false;
            }
            pump_once(d, regs, mac, gw_mac, self, POLL_STEP_NS);
        }
        true
    }

    /// RT 的 VMO 形服务臂（三轨统一契约 rt_vmo）：随行客户端 VMO 抽 dlen
    /// 字节进 [`VMO_STAGE`] 暂存 → 既有 [`TcpMux::send_data`] 面（暂存闸/
    /// 环准入/泵等位**零改**——2048 大载荷靠既有逐段闸 + 五刀②紧缩泵收
    /// 口）。dlen 域 1..=[`VMO_CHUNK`]（0 = inline RT 的空载拒同语义；越幅
    /// = 抽载几何拒）；返回受纳与否（serve 臂编码 ST_OK/ST_BAD）。
    ///
    /// 错误面纪律（与 DMA 面有意分道，**防后人统一**）：客户端供给 handle
    /// 的 vmo_read 失败 = 客户端错误（false → ST_BAD + serve 尾部 close 环
    /// 收别名，服务不死——vblk blk WRITE 臂同款）；DMA 面（自有 d.vmo）
    /// 失败 trap 是另一族（自建资产断链即真死）。勿把两族错误面并轨。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rt_vmo_send(
        &mut self,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        sid: u32,
        vmo: Handle,
        dlen: usize,
    ) -> bool {
        if dlen == 0 || dlen > VMO_CHUNK {
            return false;
        }
        // SAFETY: 单线程独占窗（serve 串行分派；send_data 泵不触 VMO_STAGE）。
        let stage: &mut [u8; VMO_CHUNK] = unsafe { &mut *core::ptr::addr_of_mut!(VMO_STAGE) };
        if berry_vmo_read(vmo, stage.as_mut_ptr(), 0, dlen) != 0 {
            return false; // 客户端 VMO 访问失败——ST_BAD 面（纪律见上注）
        }
        self.send_data(d, regs, mac, gw_mac, sid, &stage[..dlen])
    }

    /// 表会话主动关闭第一段：close() → act（FIN 段；Established→FinWait1 /
    /// CloseWait→LastAck，其余态 Action::None 同受理 true——挥手剩余帧由
    /// 泵收口）。仅非会话槽（Free/Listen/越界）拒 false。
    fn close_init(&mut self, d: &mut Dma, regs: *mut u32, mac: &[u8; 6], gw_mac: &[u8; 6], sid: u32) -> bool {
        let i = match Self::idx_of(sid) {
            Some(i) => i,
            None => return false,
        };
        let kind = match &self.slots[i] {
            Slot::Pending(_) => 0,
            Slot::Ready(_) => 1,
            Slot::Data(_) => 2,
            _ => return false,
        };
        let mut s = match self.slots[i] {
            Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) => s,
            _ => return false,
        };
        let ev = s.conn.close();
        if !matches!(ev.action, bt::Action::None) {
            s.act(d, regs, mac, gw_mac, ev.action, &[]);
        }
        s.post_account();
        self.slots[i] = match kind {
            0 => Slot::Pending(s),
            1 => Slot::Ready(s),
            _ => Slot::Data(s),
        };
        true
    }

    /// 服务面 CLOSE：Listen → 纯撤表 Some(true)；会话 → close_init +
    /// drive_until 本槽 Closed（TIME_WAIT 由泵收口）后**无论成败释槽**
    /// （v1 无重试语义面，槽容量优先——帽到 Some(false) 但槽已释）；Free/
    /// 越界 None（Form::Tcp 域内翻 ST_BAD——诊断位留 Form::Poll）。
    /// A2-3 serve 命名 CLOSE 臂已接线（dead_code 冻结期收束）。
    pub(crate) fn close_sid(
        &mut self,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        sid: u32,
        deadline: u64,
    ) -> Option<bool> {
        let i = Self::idx_of(sid)?;
        let is_listen = matches!(self.slots[i], Slot::Listen { .. });
        if is_listen {
            self.slots[i] = Slot::Free;
            self.owners[i] = EP_NONE;
            return Some(true);
        }
        if matches!(self.slots[i], Slot::Free) {
            return None;
        }
        // 会话：先试主动关闭（可关态发 FIN，已 Closed 则直过），泵到本槽
        // Closed 或帽，然后释槽。
        {
            let mut s = match self.slots[i] {
                Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) => s,
                _ => return None, // 探测已排除（防御面）
            };
            let ev = s.conn.close();
            if !matches!(ev.action, bt::Action::None) {
                s.act(d, regs, mac, gw_mac, ev.action, &[]);
            }
            s.post_account();
            self.slots[i] = match self.slots[i] {
                Slot::Pending(_) => Slot::Pending(s),
                Slot::Ready(_) => Slot::Ready(s),
                _ => Slot::Data(s),
            };
        }
        let ok = drive_until(
            d, regs, mac, gw_mac, self,
            |t| {
                matches!(&t.slots[i],
                    Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s)
                        if s.conn.state == bt::State::Closed)
            },
            deadline,
        );
        self.slots[i] = Slot::Free; // 无论成败释槽
        self.owners[i] = EP_NONE;
        Some(ok)
    }

    /// 属主 `owner` 名下的在册槽数（纯读）：回收路径据此决定要不要走槽收口。
    pub(crate) fn owner_slot_count(&self, owner: EpId) -> usize {
        (0..SLOTS)
            .filter(|&i| self.owners[i] == owner && !matches!(self.slots[i], Slot::Free))
            .count()
    }

    /// 属主离场的槽收口·第一步：撤掉属主为 `owner` 的槽里无需在线上收口的
    /// ——Listen 槽，以及无从挥手的会话槽（握手未成的 Pending / Ready、已
    /// Closed 的）。先撤监听口：此后入站 SYN 配不到监听槽，不会再有新槽被
    /// 记到这个属主名下（入站被动打开继承监听槽的属主）。返回撤掉的槽数。
    pub(crate) fn drop_owner_inert(&mut self, owner: EpId) -> usize {
        let mut n = 0;
        for i in 0..SLOTS {
            if self.owners[i] != owner || matches!(self.slots[i], Slot::Free) {
                continue;
            }
            let closable = matches!(&self.slots[i],
                Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) if s.wire_closable());
            if !closable {
                self.slots[i] = Slot::Free;
                self.owners[i] = EP_NONE;
                n += 1;
            }
        }
        n
    }

    /// 属主离场的槽收口·第二步（非阻塞，驱动环每泵一步调一次）：给属主为
    /// `owner` 的会话槽补 FIN（规则见 [`fin_step`]）。返回这些槽是否都已
    /// 达成线上收口（[`Sess::wire_settled`]）；属主名下没有槽时为真。静默
    /// 撤表会让对端留一条对端自己关不掉的半开连接。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fin_owner_slots(
        &mut self,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        owner: EpId,
    ) -> bool {
        let mut settled = true;
        for i in 0..SLOTS {
            if self.owners[i] != owner {
                continue;
            }
            if let Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) = &mut self.slots[i] {
                if !s.wire_settled() {
                    settled = false;
                    fin_step(s, d, regs, mac, gw_mac);
                }
            }
        }
        settled
    }

    /// 属主离场的槽收口·第三步：撤掉属主为 `owner` 的全部槽，返回（撤掉
    /// 的槽数，其中未达成线上收口的数）。未达成的是帽到截断的槽——FIN 已
    /// 发出，等不到对端确认。
    pub(crate) fn drop_owner_rest(&mut self, owner: EpId) -> (usize, usize) {
        let (mut n, mut open) = (0, 0);
        for i in 0..SLOTS {
            if self.owners[i] != owner || matches!(self.slots[i], Slot::Free) {
                continue;
            }
            n += 1;
            if matches!(&self.slots[i],
                Slot::Pending(s) | Slot::Ready(s) | Slot::Data(s) if !s.wire_settled())
            {
                open += 1;
            }
            self.slots[i] = Slot::Free;
            self.owners[i] = EP_NONE;
        }
        (n, open)
    }

    /// 表上主动打开（自验客户端面 / serve 不用——client 走 legacy session-0
    /// 或 A2-3 事件循环）：Conn::open + SYN（act 含 RTO 挂臂）→ Data 槽；
    /// 无空槽 None。属主记共享端（自验方即 legacy 属主）。
    fn open_active(
        &mut self,
        d: &mut Dma,
        regs: *mut u32,
        mac: &[u8; 6],
        gw_mac: &[u8; 6],
        sport: u16,
        dport: u16,
    ) -> Option<u32> {
        let i = (0..SLOTS).find(|&j| matches!(self.slots[j], Slot::Free))?;
        let iss = now() as u32;
        let (conn, out) = bt::Conn::open(iss);
        let mut s = Sess::from_active(conn, sport, dport);
        s.act(d, regs, mac, gw_mac, out.action, &[]); // SYN + RTO 挂臂
        s.post_account();
        self.slots[i] = Slot::Data(s);
        self.owners[i] = EP_SHARED;
        Some(i as u32 + 1)
    }

    /// 表最早定时（RTO 挂臂 / TIME_WAIT）——step() dl min 与 serve() 空闲
    /// 步进共用；空表 None（dl 不受影响——legacy 零漂移按构造）。
    pub(crate) fn earliest_timer(&self) -> Option<u64> {
        self.slots
            .iter()
            .filter_map(|s| match s {
                Slot::Pending(v) | Slot::Ready(v) | Slot::Data(v) => {
                    v.arm.map(|a| a.deadline).or(v.tw)
                }
                _ => None,
            })
            .min()
    }
}

/// 入站自验监听口 = hostfwd 规则 `tcp::18081-:18081` 定值对齐（guest 18081
/// 入站经 SLIRP 转回）；与 18080 echod / 48080 自验出站源口 / 48081 服务面
/// （serve() TCP_SPORT_NEXT）全错开。
const LSN_PORT: u16 = 18081;
/// 入站自验客户端源口（48080/48081 错开——hostfwd 回程 PORT_X 无四元组
/// 交叉，边界例亦验证过）。
const LSN_SPORT: u16 = 48082;
/// 入站自验各相位帽（ns）——同 SELFTEST_CAP_NS 口径。
const LSN_CAP_NS: u64 = 60_000_000_000;

/// 入站自验（A2-2 段③，rootfs 相 `LSN ok n=7`）：hostfwd 环回自连自验——
/// guest 主动 connect 10.0.2.2:18081 → SLIRP host-alias 代理宿主 loopback:
/// 18081 → hostfwd listener 接受转回 guest:18081（echod 同机制方向反转）。
/// **单线程互锁的结构性解**：全部会话（含客户端）进表，由 drive_until 泵
/// 统一驱动（收帧路由 + RTO/TIME_WAIT 定时）。七步：⓪listen+Dup 拒
/// ①open_active→双 Established+ready_on ②accept+双 poll ③client 64B 发
/// →dsid rx 对拍 ④dsid 回发→csid rx 对拍 ⑤双侧 close→双 Closed（TIME_WAIT
/// 泵收口）⑥accept Again（无幻影）。失败各相位 println 诊断 + trap loud
/// （标记缺失 = smoke FAIL 兜底）。插在 `tcp::selftest` 之后、serve() 之前。
pub(crate) fn listen_selftest(d: &mut Dma, regs: *mut u32, mac: &[u8; 6], gw_mac: &[u8; 6]) {
    let table = mux();
    table.reset();
    let cap = now() + LSN_CAP_NS;

    // ⓪ LISTEN + 同口重听 Dup 拒（自验方即 legacy 属主：共享端）。
    let lsid = match table.listen(LSN_PORT, EP_SHARED) {
        Ok(sid) => sid,
        Err(e) => {
            println!("vnet: lsn ⓪ listen 失败 {:?}", e);
            trap();
        }
    };
    if !matches!(table.listen(LSN_PORT, EP_SHARED), Err(ListenErr::Dup)) {
        println!("vnet: lsn ⓪ 同口重听未拒");
        trap();
    }

    // ① 客户端主动打开（hostfwd 环回）→ 泵到双 Established + 口上就绪 1。
    let csid = match table.open_active(d, regs, mac, gw_mac, LSN_SPORT, LSN_PORT) {
        Some(sid) => sid,
        None => {
            println!("vnet: lsn ① 表满（open_active）");
            trap();
        }
    };
    let ci = TcpMux::idx_of(csid).unwrap();
    if !drive_until(
        d, regs, mac, gw_mac, table,
        |t| {
            matches!(&t.slots[ci], Slot::Data(s) if s.conn.state == bt::State::Established)
                && t.ready_on(LSN_PORT) == 1
        },
        cap,
    ) {
        println!("vnet: lsn ① 握手未达双 Established");
        trap();
    }

    // ② accept（Ready→Data，sid 不变）+ 双 poll 面：listen 口 (0,0)（就绪
    // 数已清）、dsid WRITABLE。
    let dsid = match table.accept(lsid) {
        Ok(sid) => sid,
        Err(e) => {
            println!("vnet: lsn ② accept 失败 {:?}", e);
            trap();
        }
    };
    match table.poll_of(lsid) {
        Some((0, 0)) => {}
        other => {
            println!("vnet: lsn ② listen poll 异常 {:?}", other);
            trap();
        }
    }
    match table.poll_of(dsid) {
        Some((f, 0)) if f & ndp::POLL_FLAG_WRITABLE != 0 => {}
        other => {
            println!("vnet: lsn ② dsid poll 异常 {:?}", other);
            trap();
        }
    }

    // ③ 客户端 64B pattern → 泵到 dsid 收齐 + csid 数据段 ACK 到 → 对拍。
    if !table.send_data(d, regs, mac, gw_mac, csid, PATTERN) {
        println!("vnet: lsn ③ 客户端 send 拒");
        trap();
    }
    if !drive_until(
        d, regs, mac, gw_mac, table,
        |t| t.rx_len_of(dsid) == Some(PATTERN.len()) && t.arm_idle(csid) == Some(true),
        cap,
    ) {
        println!("vnet: lsn ③ 送达泵超时");
        trap();
    }
    let mut rxb = [0u8; PATTERN.len()];
    match table.rx_copy(dsid, &mut rxb) {
        Some(n) if n == PATTERN.len() && rxb == *PATTERN => {}
        _ => {
            println!("vnet: lsn ③ 服务端对拍失败");
            trap();
        }
    }

    // ④ 服务端回发同 pattern → 泵到 csid 收齐 + dsid ACK 到 → 对拍。
    if !table.send_data(d, regs, mac, gw_mac, dsid, PATTERN) {
        println!("vnet: lsn ④ 服务端 send 拒");
        trap();
    }
    if !drive_until(
        d, regs, mac, gw_mac, table,
        |t| t.rx_len_of(csid) == Some(PATTERN.len()) && t.arm_idle(dsid) == Some(true),
        cap,
    ) {
        println!("vnet: lsn ④ 回发泵超时");
        trap();
    }
    let mut rxb2 = [0u8; PATTERN.len()];
    match table.rx_copy(csid, &mut rxb2) {
        Some(n) if n == PATTERN.len() && rxb2 == *PATTERN => {}
        _ => {
            println!("vnet: lsn ④ 客户端对拍失败");
            trap();
        }
    }

    // ⑤ 双侧主动关闭：client FIN → dsid CloseWait → dsid FIN → 双 Closed
    //（client 侧 TIME_WAIT 2s 由泵收口）。
    if !table.close_init(d, regs, mac, gw_mac, csid) {
        println!("vnet: lsn ⑤ client close 拒");
        trap();
    }
    if !drive_until(
        d, regs, mac, gw_mac, table,
        |t| t.state_of(dsid) == Some(bt::State::CloseWait),
        cap,
    ) {
        println!("vnet: lsn ⑤ dsid 未及 CloseWait");
        trap();
    }
    if !table.close_init(d, regs, mac, gw_mac, dsid) {
        println!("vnet: lsn ⑤ dsid close 拒");
        trap();
    }
    if !drive_until(
        d, regs, mac, gw_mac, table,
        |t| {
            t.state_of(csid) == Some(bt::State::Closed) && t.state_of(dsid) == Some(bt::State::Closed)
        },
        cap,
    ) {
        println!("vnet: lsn ⑤ 挥手未收口");
        trap();
    }

    // ⑥ 口上无幻影待接（死会话已由 accept 弃置扫回收）+ 清场。
    match table.accept(lsid) {
        Err(AcceptErr::Again) => {}
        other => {
            println!("vnet: lsn ⑥ accept 幻影 {:?}", other);
            trap();
        }
    }
    table.reset();
    println!("LSN ok n=7");
}

/// TCP 自验主循环（T-c，rootfs 相第 19 标记）：`Sess` 全生命周期走一遍——
/// connect → 64B pattern roundtrip 逐字节对拍 → shutdown → `TCP ok echo=64`。
/// 插在 `NET ok` 自验之后、serve() 之前（A-8b 同款：自验毕转常驻、DNS/TCP
/// 服务面零回归）。失败各相位 println 诊断 + trap loud（标记缺失 = smoke
/// FAIL 兜底）。
///
/// F122 族修（2026-11-19 根因定谳）：TCG/宿主饥饿窗可烧穿自验绝对帽
/// （guest 单调钟下 60s 帽在宿主调度伸缩下工作量不可达——B2p 死窗实证：
/// 握手成、64B 回环 60s 帽穿 → trap → TCP 面全 EIO 的「网面死窗」，内核
/// 与其余套件照常）。修=整生命周期（connect+roundtrip+shutdown）瞬态类
/// 超时先重试 [`SELFTEST_RETRIES`] 次再 trap——瞬态饥饿再给机会，协议
/// 破缺（对拍失败/会话异常）仍首犯即 hard trap；attempt 间 table.reset()
/// 清 mux 残留。
pub fn selftest(d: &mut Dma, regs: *mut u32, mac: &[u8; 6], gw_mac: &[u8; 6]) {
    for attempt in 1..=SELFTEST_RETRIES {
        let table = mux();
        table.reset();
        match selftest_once(d, regs, mac, gw_mac, attempt) {
            Ok(()) => {
                println!("TCP ok echo=64");
                return;
            }
            // 瞬态类（各相位帽到）：attempt 间已 println 诊断——重试。
            Err(Transient) => continue,
            // 协议破缺类：首犯即 loud（重试也治不了对拍/异常）。
            Err(Hard) => trap(),
        }
    }
    println!("vnet: tcp 自验重试耗尽（{} 次瞬态帽到）", SELFTEST_RETRIES);
    trap();
}

/// 自验单次生命周期。Err(Transient)=某相位绝对帽到（饥饿面，可重试）；
/// Err(Hard)=协议破缺（对拍失败/会话异常终止，重试无义）。
enum SelftestFail {
    Transient,
    Hard,
}
use SelftestFail::{Transient, Hard};

fn selftest_once(
    d: &mut Dma,
    regs: *mut u32,
    mac: &[u8; 6],
    gw_mac: &[u8; 6],
    attempt: u32,
) -> Result<(), SelftestFail> {
    let table = mux();
    let mut sess = match Sess::connect(d, regs, mac, gw_mac, table, TCP_SPORT, ECHO_PORT, now() + SELFTEST_CAP_NS) {
        Some(s) => s,
        None => {
            println!("vnet: tcp 自验握手失败（第 {} 次）", attempt);
            return Err(Transient);
        }
    };
    // P4 栈溢出修:同 SEG_STAGE 家法(MSS=1000 栈帧)。
    static mut OUT_STAGE: [u8; bt::MSS as usize] = [0; bt::MSS as usize];
    let out: &mut [u8; bt::MSS as usize] = unsafe { &mut *core::ptr::addr_of_mut!(OUT_STAGE) };
    match sess.roundtrip(d, regs, mac, gw_mac, table, PATTERN, out.as_mut_slice(), now() + SELFTEST_CAP_NS) {
        RtRes::Ok(n) if n == PATTERN.len() && out[..n] == PATTERN[..] => {}
        RtRes::Ok(n) => {
            println!("vnet: tcp 回显对拍失败 got={}", n);
            return Err(Hard);
        }
        RtRes::Timeout => {
            println!(
                "vnet: tcp 自验超时（roundtrip）state={:?}（第 {} 次）",
                sess.conn.state, attempt
            );
            // 线上收口再重试：这条会话在 echod 眼里是活的——宿主侧的 echod
            // 是串行服务（一回连接一 accept、收到对端 FIN 才 accept 下一条），
            // 静默丢弃会让它停在这条连接的 recv 上，重试的握手线上成功、回
            // 显永不来（F122 的三次重试结构上不可能成功）。有界握手（帽取
            // 离场收口帽）：FIN 发出、推进到本端 FIN 被对端确认，帽到即弃置。
            // 自验载荷 64B，回显单段恒在 250B 收窗内。
            let mut rcv = [0u8; ndp::TCP_DATA_MAX];
            sess.shutdown_tw(
                d,
                regs,
                mac,
                gw_mac,
                table,
                now() + crate::RELEASE_CLOSE_CAP_NS,
                rcv.as_mut_slice(),
            );
            return Err(Transient);
        }
        RtRes::Bad => {
            println!("vnet: tcp 会话异常终止（roundtrip）");
            return Err(Hard);
        }
    }
    if !sess.shutdown(d, regs, mac, gw_mac, table, now() + SELFTEST_CAP_NS) {
        println!("vnet: tcp 挥手超时 state={:?}（第 {} 次）", sess.conn.state, attempt);
        return Err(Transient);
    }
    Ok(())
}
