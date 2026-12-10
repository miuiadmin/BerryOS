//! berry-tcp 对抗边界 host 测试（不可信报文 / 突发饥饿巡检，2026-12-07 P0 急单）。
//!
//! `tests/state.rs` 钉的是「按协议走的正路 + 逐点拒面」；本文件把入段当作**敌意
//! 字节流**——标志组合任意、序号 / 确认号 / 窗口 / 载荷长度任意、成批到达——钉三类
//! 不变量：
//!
//! 1. **零 panic、记账守恒**：任何段序列下在途环与序号记账不破（环帽、序号循环
//!    单调、环头槽覆盖 `snd_una`、交付切片即入段载荷的借用），**回绕点两侧同样
//!    成立**——vnet 的 ISS 取时钟低 32 位（`now() as u32`），段尾跨 2^32 周期性
//!    可达，不是理论面；
//! 2. **不被白喂**：幻 ACK / 陈旧 ACK / 握手未完成的段 / 打到监听哨兵与已死连接的
//!    段，不弹槽、不推进、不采窗、不交付；
//! 3. **饥饿有界**：重传 SYN 风暴延长不了半开寿命、ACK 风暴重置不了退避、超环 /
//!    越窗的突发发送一律拒且不留残、accept 队不静默挤占。
//!
//! 约定沿用 state.rs：我方 ISS=1000、对端 ISS=5000；回绕族另取贴 2^32 的 ISS。
//! 随机源 = splitmix64 定种（零依赖、可复现）。

use berry_tcp::{
    Action, Conn, MSS, RTO_MAX_RETRIES, SegFlags, State, TcpSeg, TX_SLOTS, WINDOW, ACCEPT_Q_MAX,
    AcceptQueue,
};

/// 对端宽窗（多段在途族不触窗门）。
const WIDE: u16 = 8192;
const NOF: SegFlags = SegFlags { syn: false, ack: false, fin: false, rst: false };
const ACKF: SegFlags = SegFlags { syn: false, ack: true, fin: false, rst: false };
/// 风暴段载荷池（上限取以太 MTU 域单段 1460）。
static PAY: [u8; 1500] = [0x3C; 1500];

// ---- 段构造 ----

fn mk<'a>(seq: u32, ack: u32, flags: SegFlags, window: u16, payload: &'a [u8]) -> TcpSeg<'a> {
    TcpSeg { seq, ack, flags, window, mss: None, payload }
}

fn pure_syn(seq: u32, window: u16) -> TcpSeg<'static> {
    TcpSeg { seq, ack: 0, flags: SegFlags { syn: true, ..NOF }, window, mss: None, payload: &[] }
}

fn synack(seq: u32, ack: u32, window: u16) -> TcpSeg<'static> {
    TcpSeg { seq, ack, flags: SegFlags { syn: true, ack: true, ..NOF }, window, mss: None, payload: &[] }
}

fn ack(ack: u32) -> TcpSeg<'static> {
    mk(0, ack, ACKF, WINDOW, &[])
}

fn data<'a>(seq: u32, ack: u32, payload: &'a [u8]) -> TcpSeg<'a> {
    mk(seq, ack, ACKF, WINDOW, payload)
}

fn fin(seq: u32, ack: u32) -> TcpSeg<'static> {
    mk(seq, ack, SegFlags { fin: true, ..ACKF }, WINDOW, &[])
}

fn rst() -> TcpSeg<'static> {
    mk(0, 0, SegFlags { rst: true, ..NOF }, WINDOW, &[])
}

// ---- 定种随机源（splitmix64）----

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `[0, n)`；调用方保证 n ≥ 1。
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn rand_flags(r: &mut Rng) -> SegFlags {
    // 四位独立抽：ACK 位对半，SYN / FIN 各 1/8，RST 1/16——RST 过密会把风暴
    // 的大半步数耗在「已死连接」上，数据面走不到。
    let b = r.next();
    SegFlags {
        syn: b & 0x0F == 0,
        ack: b & 0x10 != 0,
        fin: b & 0xF0 == 0,
        rst: b & 0xFF == 0,
    }
}

// ---- 基线态 ----

/// 喂一段并交出 Owned 摘要：(出段动作, 是否交付, 交付字节数)——入段可以是临时量。
fn feed(c: &mut Conn, seg: &TcpSeg) -> (Action, bool, usize) {
    let out = c.on_seg(seg);
    (out.action, out.deliver.is_some(), out.deliver.map_or(0, |d| d.len()))
}

/// 客户端 Established：open(iss) + 收 SYN|ACK(seq=peer_isn, ack=iss+1)。
fn client(iss: u32, peer_isn: u32, peer_wnd: u16) -> Conn {
    let (mut c, _) = Conn::open(iss);
    let (action, delivered, _) = feed(&mut c, &synack(peer_isn, iss.wrapping_add(1), peer_wnd));
    assert_eq!(action, Action::Ack);
    assert!(!delivered);
    assert_eq!(c.state, State::Established);
    c
}

/// 服务端 Established：passive_open(iss) + 握手第三步 ACK(=iss+1)。
fn server(iss: u32, peer_isn: u32, peer_wnd: u16) -> Conn {
    let (mut c, _) = Conn::passive_open(iss, &pure_syn(peer_isn, peer_wnd)).unwrap();
    let third = mk(peer_isn.wrapping_add(1), iss.wrapping_add(1), ACKF, peer_wnd, &[]);
    let (action, delivered, _) = feed(&mut c, &third);
    assert_eq!(action, Action::None);
    assert!(!delivered);
    assert_eq!(c.state, State::Established);
    c
}

// ─── 1. 监听哨兵：任何段、多少段都不动它 ───

#[test]
fn listen_sentinel_frozen_under_segment_storm() {
    let frozen = format!("{:?}", Conn::listen());
    for seed in 1..=4u64 {
        let mut r = Rng(seed);
        let mut c = Conn::listen();
        for _ in 0..4096 {
            let s = mk(
                r.next() as u32,
                r.next() as u32,
                rand_flags(&mut r),
                r.next() as u16,
                &PAY[..r.below(1461) as usize],
            );
            let out = c.on_seg(&s);
            assert_eq!(out.action, Action::None, "seed {seed}");
            assert!(out.deliver.is_none(), "seed {seed}");
            assert_eq!(c.send(r.below(1100) as u32).action, Action::None);
            assert_eq!(c.close().action, Action::None);
            assert_eq!(c.on_rto().action, Action::None);
            c.expire_timewait();
            assert_eq!(format!("{c:?}"), frozen, "seed {seed}");
        }
    }
}

// ─── 2. RST：从每个活态打、带任意序号与载荷，之后彻底静默 ───

fn live_states() -> Vec<(&'static str, Conn)> {
    let mut syn_sent = Conn::open(1000).0;
    syn_sent.on_rto(); // 带上一次重传退避，核 RST 清退避
    let mut fin_wait_1 = client(1000, 5000, WIDE);
    fin_wait_1.send(100);
    fin_wait_1.close();
    let mut close_wait = client(1000, 5000, WIDE);
    close_wait.on_seg(&fin(5001, 1001));
    let mut last_ack = client(1000, 5000, WIDE);
    last_ack.on_seg(&fin(5001, 1001));
    last_ack.close();
    let mut time_wait = client(1000, 5000, WIDE);
    time_wait.close();
    time_wait.on_seg(&ack(1002));
    time_wait.on_seg(&fin(5001, 1001));
    vec![
        ("SynSent", syn_sent),
        ("SynRcvd", Conn::passive_open(1000, &pure_syn(5000, WIDE)).unwrap().0),
        ("Established", client(1000, 5000, WIDE)),
        ("FinWait1+数据在途", fin_wait_1),
        ("CloseWait", close_wait),
        ("LastAck", last_ack),
        ("TimeWait", time_wait),
    ]
}

#[test]
fn rst_blast_from_every_live_state_leaves_quiescent_closed() {
    let all = SegFlags { syn: true, ack: true, fin: true, rst: true };
    let states = || live_states().into_iter().map(|(_, c)| c);
    for form in [SegFlags { rst: true, ..NOF }, all] {
        for mut c in states() {
            // RST 与 SYN / FIN / 1460B 载荷同段：RST 优先——不交付、不出段。
            let (action, delivered, _) = feed(&mut c, &mk(0xDEAD_BEEF, 0, form, 0, &PAY[..1460]));
            assert_eq!(action, Action::None);
            assert!(!delivered);
            assert_eq!(c.state, State::Closed);
            assert_eq!(c.tx_inflight(), 0);
            assert_eq!(c.inflight_kind(), 0);
            assert_eq!(c.rto_backoff, 0);
        }
    }
    // 已死连接对之后的风暴零反应（含重传 SYN、RST、本地四个操作）。
    for seed in 1..=4u64 {
        let mut r = Rng(seed);
        for (name, mut c) in live_states() {
            c.on_seg(&rst());
            let frozen = format!("{c:?}");
            for _ in 0..2048 {
                let (action, delivered, _) = feed(
                    &mut c,
                    &mk(
                        r.next() as u32,
                        r.next() as u32,
                        rand_flags(&mut r),
                        r.next() as u16,
                        &PAY[..r.below(1461) as usize],
                    ),
                );
                assert_eq!(action, Action::None, "{name} seed {seed}");
                assert!(!delivered, "{name} seed {seed}");
                assert_eq!(c.send(r.below(1100) as u32).action, Action::None);
                assert_eq!(c.close().action, Action::None);
                assert_eq!(c.on_rto().action, Action::None);
                c.expire_timewait();
                assert_eq!(format!("{c:?}"), frozen, "{name} seed {seed}");
            }
        }
    }
}

// ─── 3. 饥饿有界 ───

#[test]
fn half_open_lifetime_bounded_under_resyn_storm() {
    // 半开连接：重传 SYN 风暴（每轮 1000 段）+ 杂散段（错 ACK / 早到数据 / FIN）
    // 持续四个 RTO 周期——寿命仍由 RTO 帽裁定，风暴改不了它。
    let (mut c, _) = Conn::passive_open(1000, &pure_syn(5000, 900)).unwrap();
    assert_eq!((c.state, c.snd_wnd), (State::SynRcvd, 900));
    // 重传 SYN 携零窗、MSS=1：不得改写握手记账（窗 / MSS / rcv_nxt）。
    let mut resyn = pure_syn(5000, 0);
    resyn.mss = Some(1);
    let mut answered = 0usize;
    let stray = [
        mk(5001, 999, ACKF, WIDE, &[]),                 // 错 ACK：握手不完成
        mk(5001, 999, SegFlags { fin: true, ..ACKF }, WIDE, &[]), // 带FIN 的错 ACK
        mk(5001, 999, ACKF, WIDE, b"early"),            // 握手未完成的数据
        mk(5001, 0, NOF, WIDE, &PAY[..1460]),           // 无 ACK 位的段
    ];
    let rounds = RTO_MAX_RETRIES as usize + 1;
    for round in 0..rounds {
        for _ in 0..1000 {
            let out = c.on_seg(&resyn);
            if matches!(out.action, Action::SynAck { .. }) {
                answered += 1;
            } else {
                panic!("同 incarnation 的重传 SYN 应回 SYN|ACK，得 {:?}", out.action);
            }
            assert!(out.deliver.is_none());
            for s in &stray {
                let out = c.on_seg(s);
                assert_eq!(out.action, Action::None);
                assert!(out.deliver.is_none());
            }
        }
        if round < RTO_MAX_RETRIES as usize {
            assert_eq!(c.state, State::SynRcvd);
            assert_eq!((c.snd_wnd, c.peer_mss, c.rcv_nxt), (900, None, 5001));
            // 重传 SYN 不重置退避——否则风暴能把半开连接钉成永生。
            assert_eq!(c.rto_backoff, round as u8);
            assert_eq!(c.on_rto().action, Action::SynAck { seq: 1000, ack: 5001 });
            answered += 1;
        }
    }
    assert_eq!(c.on_rto().action, Action::None); // 第 4 次到期：放弃
    assert_eq!(c.state, State::Closed);
    assert_eq!(c.tx_inflight(), 0);
    // 应答数 = 风暴段数 + RTO 重发数：逐段至多一答，零放大。
    assert_eq!(answered, 1000 * rounds + RTO_MAX_RETRIES as usize);
    // 死会话不再应答：重传 SYN 继续灌也不再产生任何出段。
    for _ in 0..10_000 {
        assert_eq!(c.on_seg(&resyn).action, Action::None);
    }
}

#[test]
fn retransmit_giveup_bounded_under_ack_storm() {
    // 对端死机后的会话：重复 / 陈旧 / 幻 ACK 各灌数万段，退避不归零、槽不弹、
    // 窗不被采；RTO 到帽照常放弃——坏邻居拖不住会话槽。
    let mut c = client(1000, 5000, WIDE);
    c.send(1000);
    let nxt = c.snd_nxt;
    assert_eq!(c.on_rto().action, Action::Data { seq: 1001, len: 1000 });
    assert_eq!(c.rto_backoff, 1);
    let storm = [
        ack(1001),                          // 重复 ACK（= snd_una）
        ack(1),                             // 陈旧 ACK
        ack(nxt.wrapping_add(1)),           // 幻 ACK
        ack(nxt.wrapping_add(0x7FFF_FFFF)), // 半窗内沿
        ack(nxt.wrapping_add(0x8000_0000)), // 半窗外沿
        ack(0),
    ];
    for _ in 0..4000 {
        for s in &storm {
            let out = c.on_seg(s);
            assert_eq!(out.action, Action::None);
            assert!(out.deliver.is_none());
        }
    }
    assert_eq!((c.snd_una, c.snd_nxt, c.rto_backoff, c.tx_inflight()), (1001, nxt, 1, 1));
    assert_eq!(c.snd_wnd, WIDE);
    assert_eq!(c.state, State::Established);
    // 退避序列走到帽：共重发 RTO_MAX_RETRIES 次后放弃。
    for backoff in 2..=RTO_MAX_RETRIES {
        assert_eq!(c.on_rto().action, Action::Data { seq: 1001, len: 1000 });
        assert_eq!(c.rto_backoff, backoff);
    }
    assert_eq!(c.on_rto().action, Action::None);
    assert_eq!(c.state, State::Closed);
    assert_eq!(c.tx_inflight(), 0);
}

#[test]
fn send_burst_beyond_ring_cap_rejects_without_side_effects() {
    // 三种段长各灌 2000 次 send（夹 close）：恰 TX_SLOTS 段入环，其余一律 None
    // 且不留残（snd_nxt 不动、状态不动）；弹一个槽恰放行一段。
    for len in [1u32, 250, 1000] {
        let mut c = client(1000, 5000, WIDE);
        let mut accepted = 0usize;
        for i in 0..2000u32 {
            let out = c.send(len);
            if (i as usize) < TX_SLOTS {
                assert_eq!(out.action, Action::Data { seq: 1001 + len * i, len }, "len {len}");
                accepted += 1;
            } else {
                assert_eq!(out.action, Action::None, "len {len} 第 {i} 段");
                // 环满期间 close 也拒：状态与序号原地不动。
                assert_eq!(c.close().action, Action::None);
            }
            assert_eq!(c.state, State::Established);
        }
        assert_eq!(accepted, TX_SLOTS);
        let full_nxt = 1001 + len * TX_SLOTS as u32;
        assert_eq!((c.snd_una, c.snd_nxt, c.tx_inflight()), (1001, full_nxt, TX_SLOTS));
        assert_eq!((c.inflight_kind(), c.tx_retx_floor()), (2, 1001));
        // 弹环头恰放行下一段（seq = snd_nxt），其余仍拒。
        c.on_seg(&ack(1001 + len));
        assert_eq!(c.tx_inflight(), TX_SLOTS - 1);
        assert_eq!(c.send(len).action, Action::Data { seq: full_nxt, len });
        assert_eq!(c.send(1).action, Action::None);
        assert_eq!(c.snd_nxt, full_nxt + len);
        // 全部确认后环空，close 恢复可用。
        c.on_seg(&ack(full_nxt + len));
        assert_eq!(c.tx_inflight(), 0);
        assert_eq!(c.close().action, Action::Fin { seq: full_nxt + len });
    }
}

#[test]
fn zero_window_storm_rejects_every_send_without_state_drift() {
    let (mut c, _) = Conn::open(1000);
    c.on_seg(&synack(5000, 1001, 0));
    assert_eq!((c.state, c.snd_wnd), (State::Established, 0));
    let before = format!("{c:?}");
    for len in [0u32, 1, 10, MSS as u32, MSS as u32 + 1, u32::MAX] {
        for _ in 0..2000 {
            assert_eq!(c.send(len).action, Action::None, "len {len}");
        }
    }
    assert_eq!(format!("{c:?}"), before, "零窗下 send 必须零副作用");
    // 窗更新到 1：恰一段 1B 放行，其后仍拒；再缩回 0 亦然。
    c.on_seg(&mk(5001, 1001, ACKF, 1, &[]));
    assert_eq!(c.send(1).action, Action::Data { seq: 1001, len: 1 });
    assert_eq!(c.send(1).action, Action::None);
    // 对端再把窗缩回 0：同样零副作用。
    c.on_seg(&mk(5002, 1001, ACKF, 0, &[]));
    assert_eq!(c.snd_wnd, 0);
    let before = format!("{c:?}");
    for _ in 0..2000 {
        assert_eq!(c.send(1).action, Action::None);
    }
    assert_eq!(format!("{c:?}"), before, "回缩零窗后 send 必须零副作用");
    assert_eq!(c.tx_inflight(), 1);
}

#[test]
fn accept_queue_burst_keeps_survivors_in_fifo_order() {
    assert_eq!(ACCEPT_Q_MAX, 2);
    let mut q = AcceptQueue::new();
    let mut pushed = 0usize;
    for i in 0..500u32 {
        if q.push(server(1000 + i, 5000, WIDE)) {
            pushed += 1;
        }
        // 半开与已死连接混在突发里：一律拒、不占位。
        assert!(!q.push(Conn::passive_open(1000 + i, &pure_syn(5000, WIDE)).unwrap().0));
        let mut dead = server(9000 + i, 5000, WIDE);
        dead.on_seg(&rst());
        assert!(!q.push(dead));
        assert!(q.len() <= ACCEPT_Q_MAX);
    }
    assert_eq!(pushed, ACCEPT_Q_MAX);
    assert!(q.is_full());
    // 幸存者 = 最早两条，先到先得；后 498 条没有挤占、没有覆盖。
    assert_eq!(q.accept().unwrap().snd_iss, 1000);
    assert_eq!(q.accept().unwrap().snd_iss, 1001);
    assert!(q.accept().is_none());
    // 腾位后恢复接纳。
    assert!(q.push(server(7000, 5000, WIDE)));
    assert_eq!(q.accept().unwrap().snd_iss, 7000);
    assert!(q.is_empty());
}

// ─── 4. 不被白喂：幻 ACK / 陈旧 ACK 的偏移穷举 ───

#[test]
fn phantom_and_stale_ack_offsets_never_pop_or_advance_or_adopt_window() {
    let mut c = client(1000, 5000, WIDE);
    c.send(1000); // [1001, 2001)
    c.send(100); // [2001, 2101)
    let nxt = c.snd_nxt;
    // 新向偏移（确认了没发过的字节）：1..=64 逐点 + 二进制幂 + 半窗内沿 / 恰半窗。
    let mut future: Vec<u32> = (1..=64).collect();
    future.extend([127, 128, 255, 256, 1000, 1023, 1024, 1025, 2047, 2048, 4095, 4096, 8191, 8192]);
    future.extend([0x7FFF_FFFE, 0x7FFF_FFFF, 0x8000_0000]);
    for off in future {
        // 新鲜 seq + 缩窗：① 若没被上界拒掉，就会采窗 / 推进 / 弹槽。
        let (action, _, _) = feed(&mut c, &mk(6000, nxt.wrapping_add(off), ACKF, 1, &[]));
        assert_eq!(action, Action::None, "幻 ACK +{off}");
        assert_eq!((c.snd_una, c.snd_nxt, c.tx_inflight(), c.snd_wnd, c.snd_wl1), (1001, nxt, 2, WIDE, 5000));
    }
    // 陈旧偏移（往回退的确认号）：不回退 snd_una、不弹槽。SEG.SEQ 取新鲜且落在
    // 收窗之内的 6000——「新鲜 SEQ 是否就采窗」是头注偏差 ① 那条自己的事，这里
    // 只钉确认号这一维。
    let mut stale: Vec<u32> = (1..=1000).collect();
    stale.extend([1024, 2048, 4096, 65536, 0x4000, 0x7FFF_FFFF, 0x8000_0000]);
    for off in &stale {
        let (action, _, _) = feed(&mut c, &mk(6000, 1001u32.wrapping_sub(*off), ACKF, 1, &[]));
        assert_eq!(action, Action::None, "陈旧 ACK −{off}");
        assert_eq!((c.snd_una, c.snd_nxt, c.tx_inflight()), (1001, nxt, 2), "陈旧 ACK −{off}");
    }
    // SEG.SEQ 也陈旧（4000 旧于 wl1）：整段零副作用，含窗与新鲜度沿。
    let frozen = format!("{c:?}");
    for off in stale.iter().step_by(37) {
        let (action, _, _) = feed(&mut c, &mk(4000, 1001u32.wrapping_sub(*off), ACKF, 1, &[]));
        assert_eq!(action, Action::None, "陈旧段 −{off}");
        assert_eq!(format!("{c:?}"), frozen, "陈旧段 −{off}");
    }
    // 对照臂：合法累计 ACK 照常弹尽（护栏不伤正常路径）。
    c.on_seg(&ack(nxt));
    assert_eq!((c.snd_una, c.tx_inflight()), (nxt, 0));
}

// ─── 5. 握手相：捎带数据不交付、重复 SYN|ACK 是空操作 ───

#[test]
fn handshake_phase_segments_carrying_data_are_not_delivered() {
    let (mut c, _) = Conn::open(1000);
    let synack_data = mk(5000, 1001, SegFlags { syn: true, ack: true, ..NOF }, WINDOW, b"early");
    let (action, delivered, _) = feed(&mut c, &synack_data);
    assert_eq!(c.state, State::Established);
    assert_eq!(c.rcv_nxt, 5001); // 只消费 SYN 的一个序号
    assert_eq!(action, Action::Ack);
    assert!(!delivered);
    // 对端按 rcv_nxt 重传 → 正常交付（不丢不重）。
    let (action, delivered, dlen) = feed(&mut c, &data(5001, 1001, b"early"));
    assert!(delivered);
    assert_eq!(dlen, 5);
    assert_eq!(action, Action::Ack);
    assert_eq!(c.rcv_nxt, 5006);
    // 重复 SYN|ACK 在 Established 是空操作（SYN 位不触发任何状态转移）。
    let frozen = format!("{c:?}");
    let (action, delivered, _) = feed(&mut c, &synack(5000, 1001, WINDOW));
    assert_eq!(action, Action::None);
    assert!(!delivered);
    assert_eq!(format!("{c:?}"), frozen);
}

// ─── 6. 回绕点两侧 ───
// vnet 的 ISS = `now() as u32`（时钟低 32 位）——贴 2^32 的 ISS 周期性出现。

/// 接收侧按序风暴：对端 ISN=0xFFFF_FC00，握手后 rcv_nxt 距回绕点 1023 字节。
/// 客户端与服务端两个身份同跑一遍（两套握手路径共用 `on_seg_open`）。
fn rcv_wrap_sequence(c: &mut Conn, local_isn1: u32) {
    assert_eq!(c.rcv_nxt, 0xFFFF_FC01);
    let big = [0xABu8; 1000];
    let (action, delivered, dlen) = feed(c, &data(0xFFFF_FC01, local_isn1, &big));
    assert!(delivered);
    assert_eq!(dlen, 1000);
    assert_eq!(action, Action::Ack);
    assert_eq!(c.rcv_nxt, 0xFFFF_FFE9);
    // 第二段自 0xFFFF_FFE9 起 1000B：22 字节后跨过 2^32。
    let (action, delivered, dlen) = feed(c, &data(0xFFFF_FFE9, local_isn1, &big));
    assert!(delivered);
    assert_eq!(dlen, 1000);
    assert_eq!(action, Action::Ack);
    assert_eq!(c.rcv_nxt, 977);
    // 回绕前的旧段重放：丢弃 + 重复 ACK。
    let (action, delivered, _) = feed(c, &data(0xFFFF_FC01, local_isn1, &big));
    assert!(!delivered);
    assert_eq!(action, Action::Ack);
    assert_eq!(c.rcv_nxt, 977);
    // 回绕点两侧的乱序段：一律丢弃回当前 ACK。
    for seq in [0xFFFF_FFF0u32, 0xFFFF_FFFF, 976, 978, 982] {
        let (action, delivered, _) = feed(c, &data(seq, local_isn1, b"stray"));
        assert!(!delivered, "seq {seq:#x}");
        assert_eq!(action, Action::Ack);
        assert_eq!(c.rcv_nxt, 977);
    }
    // 跨点后的按序段照常衔接；FIN 对齐才收。
    let (action, delivered, dlen) = feed(c, &data(977, local_isn1, b"tail"));
    assert!(delivered);
    assert_eq!(dlen, 4);
    assert_eq!(action, Action::Ack);
    assert_eq!(c.rcv_nxt, 981);
    assert_eq!(c.state, State::Established);
    let (action, _, _) = feed(c, &fin(981, local_isn1));
    assert_eq!(action, Action::Ack);
    assert_eq!((c.state, c.rcv_nxt), (State::CloseWait, 982));
    let (action, delivered, _) = feed(c, &fin(981, local_isn1)); // 重复 FIN
    assert_eq!(action, Action::None);
    assert!(!delivered);
    assert_eq!(c.rcv_nxt, 982);
}

#[test]
fn rcv_side_wraps_cleanly_under_in_order_storm() {
    rcv_wrap_sequence(&mut server(1000, 0xFFFF_FC00, WIDE), 1001);
    rcv_wrap_sequence(&mut client(0xFFFF_FFC8, 0xFFFF_FC00, WIDE), 0xFFFF_FFC9);
}

/// 发送侧跨回绕点：段尾在 2^32 之内的段（数值大）收到**部分 ACK**（数值大）
/// 必须保槽——旧实现在此用非回绕 `>=`，部分 ACK 被当成已覆盖，段被弹掉后那
/// 872 字节再无重传载体（对端永远等不到 → 会话悬挂）。
#[test]
fn ack_across_wrap_partial_keeps_slot_then_full_pops() {
    let mut c = client(0xFFFF_FC18, 5000, WIDE);
    assert_eq!((c.snd_una, c.snd_nxt), (0xFFFF_FC19, 0xFFFF_FC19));
    assert_eq!(c.send(1000).action, Action::Data { seq: 0xFFFF_FC19, len: 1000 });
    assert_eq!(c.snd_nxt, 1); // 段尾跨过 2^32
    // 部分 ACK：只确认前 400B。
    assert_eq!(c.on_seg(&ack(0xFFFF_FDA9)).action, Action::None);
    assert_eq!(c.snd_una, 0xFFFF_FDA9);
    assert_eq!(c.tx_inflight(), 1, "部分 ACK 不得弹掉跨回绕点的段");
    assert_eq!(c.tx_retx_floor(), 0xFFFF_FC19);
    assert_eq!(c.on_rto().action, Action::Data { seq: 0xFFFF_FC19, len: 1000 });
    // 全量 ACK = 1（数值小、循环序上更新）：恰此刻弹槽。
    c.on_seg(&ack(1));
    assert_eq!((c.snd_una, c.snd_nxt, c.tx_inflight()), (1, 1, 0));
    assert_eq!(c.send(10).action, Action::Data { seq: 1, len: 10 });
}

/// 发送侧跨回绕点：环里已是一个「数值小」的段时，**数值大、循环序上陈旧**的 ACK
/// 不得把它当成已覆盖（旧实现的第二个误判点）；合法覆盖照常。
#[test]
fn ack_across_wrap_stale_large_ack_keeps_unwrapped_slot() {
    let mut c = client(0xFFFF_FC18, 5000, WIDE);
    c.send(1000); // [0xFFFF_FC19, 1)
    c.send(100); // [1, 101)
    assert_eq!(c.snd_nxt, 101);
    // 累计 ACK = 50：首段弹出，次段部分确认保槽。
    c.on_seg(&ack(50));
    assert_eq!((c.snd_una, c.tx_inflight(), c.tx_retx_floor()), (50, 1, 1));
    // 陈旧 ACK（首段内一点，循环序上落后于 snd_una=50）：不回退、不弹槽。
    c.on_seg(&ack(0xFFFF_FD00));
    assert_eq!((c.snd_una, c.tx_inflight()), (50, 1), "陈旧的大数值 ACK 不得弹掉跨点后的段");
    assert_eq!(c.on_rto().action, Action::Data { seq: 1, len: 100 });
    // 恰覆盖次段尾：弹尽。
    c.on_seg(&ack(101));
    assert_eq!((c.snd_una, c.tx_inflight()), (101, 0));
}

/// LastAck 跨回绕点：FIN 的序号是 0，只有恰覆盖 fin+1 的 ACK 才收口；数值巨大的
/// 陈旧 ACK（= ISS，循环序上落后于 FIN）不得提前判 Closed（否则对端重传的 FIN
/// 打进已死连接无人应答）。
#[test]
fn lastack_across_wrap_only_covering_ack_closes() {
    let mut c = client(0xFFFF_FFFF, 5000, WIDE); // ISS = u32::MAX → snd_nxt = 0
    assert_eq!((c.snd_una, c.snd_nxt), (0, 0));
    assert_eq!(c.on_seg(&fin(5001, 0)).action, Action::Ack);
    assert_eq!(c.state, State::CloseWait);
    assert_eq!(c.close().action, Action::Fin { seq: 0 });
    assert_eq!((c.state, c.snd_nxt), (State::LastAck, 1));
    assert_eq!(c.on_seg(&ack(0xFFFF_FFFF)).action, Action::None);
    assert_eq!((c.state, c.tx_inflight()), (State::LastAck, 1), "陈旧 ACK 不得收口 LastAck");
    assert_eq!(c.on_rto().action, Action::Fin { seq: 0 });
    c.on_seg(&ack(1));
    assert_eq!((c.state, c.tx_inflight()), (State::Closed, 0));
}

/// 终态不带在途槽：同时挥手但对方尚未确认我方数据与 FIN——FinWait1 带两个在途槽
/// 直入 TimeWait；期间 `on_rto` 照常重发（充当 RFC793 的 CLOSING），到期转 Closed
/// 时槽随之下线（旧实现 `expire_timewait` 不清环，Closed 连接带着陈旧槽、
/// `tx_retx_floor` 停在旧段首）。
#[test]
fn timewait_expiry_clears_stale_ring() {
    let mut c = client(1000, 5000, WIDE);
    c.send(100); // [1001, 1101)
    c.close(); // Fin{1101}
    assert_eq!((c.state, c.tx_inflight()), (State::FinWait1, 2));
    // 对端 FIN 到达，ACK 字段只到 1001：我方数据与 FIN 均未确认。
    c.on_seg(&fin(5001, 1001));
    assert_eq!((c.state, c.tx_inflight()), (State::TimeWait, 2));
    assert_eq!(c.tx_retx_floor(), 1001);
    assert_eq!(c.on_rto().action, Action::Data { seq: 1001, len: 100 });
    assert_eq!(c.rto_backoff, 1);
    assert_eq!(c.state, State::TimeWait);
    // 2s 到期 → Closed：环空、水印回到 snd_nxt、再无重发面。
    c.expire_timewait();
    assert_eq!(c.state, State::Closed);
    assert_eq!((c.tx_inflight(), c.inflight_kind()), (0, 0));
    assert_eq!(c.tx_retx_floor(), 1102);
    assert_eq!(c.tx_retx_floor(), c.snd_nxt);
    assert_eq!(c.on_rto().action, Action::None);
}

/// 协议层执法不赌调用方 demux：带 RST 位的段在任何状态都不是开连接的段
/// （`on_seg` 里 RST 先于一切；`passive_open` 同律）。
#[test]
fn passive_open_rejects_rst_bearing_and_non_syn() {
    let syn_rst = SegFlags { syn: true, rst: true, ..NOF };
    assert!(Conn::passive_open(1000, &mk(5000, 0, syn_rst, WIDE, &[])).is_none());
    assert!(Conn::passive_open(1000, &rst()).is_none());
    assert!(Conn::passive_open(1000, &ack(1001)).is_none());
    assert!(Conn::passive_open(1000, &fin(5001, 0)).is_none());
    assert!(Conn::passive_open(1000, &mk(5000, 0, NOF, WIDE, b"data")).is_none());
    // 对照臂：纯 SYN 照开。
    assert!(Conn::passive_open(1000, &pure_syn(5000, WIDE)).is_some());
}

// ─── 7. 十六种标志组合 × 三种载荷，逐状态对表 ───

#[test]
fn flag_combination_sweep_honours_state_contract() {
    let big = [0x11u8; 1460];
    let payloads: [&[u8]; 3] = [&[], &b"hi"[..], &big[..]];
    for bits in 0u32..16 {
        let f = SegFlags { syn: bits & 1 != 0, ack: bits & 2 != 0, fin: bits & 4 != 0, rst: bits & 8 != 0 };
        for p in payloads {
            let len = p.len() as u32;
            // (a) SynSent：只有「SYN|ACK 且 ack = iss+1」完成握手；捎带载荷不交付。
            let (mut c, _) = Conn::open(1000);
            let (action, delivered, _) = feed(&mut c, &mk(5000, 1001, f, WINDOW, p));
            let want_est = f.syn && f.ack && !f.rst;
            assert!(!delivered, "SynSent bits {bits}");
            let want_state = if f.rst {
                State::Closed
            } else if want_est {
                State::Established
            } else {
                State::SynSent
            };
            assert_eq!(c.state, want_state, "SynSent bits {bits}");
            assert_eq!(action, if want_est { Action::Ack } else { Action::None }, "SynSent bits {bits}");
            assert_eq!(c.rcv_nxt, if want_est { 5001 } else { 0 }, "SynSent bits {bits}");

            // (b) SynRcvd：同 incarnation 重传 SYN 重答；其余只有 ack = iss+1 才完成握手。
            let (mut c, _) = Conn::passive_open(1000, &pure_syn(5000, WINDOW)).unwrap();
            let (action, delivered, _) = feed(&mut c, &mk(5001, 1001, f, WINDOW, p));
            let third = !f.rst && f.ack; // ack 字段恰为 iss+1
            let want_state = if f.rst {
                State::Closed
            } else if third && f.fin {
                State::CloseWait
            } else if third {
                State::Established
            } else {
                State::SynRcvd
            };
            let want_action = if third && (!p.is_empty() || f.fin) { Action::Ack } else { Action::None };
            assert_eq!(c.state, want_state, "SynRcvd bits {bits}");
            assert_eq!(delivered, third && !p.is_empty(), "SynRcvd bits {bits}");
            assert_eq!(action, want_action, "SynRcvd bits {bits}");
            let (mut c, _) = Conn::passive_open(1000, &pure_syn(5000, WINDOW)).unwrap();
            let (action, delivered, _) = feed(&mut c, &mk(5000, 0, f, WINDOW, p));
            let resyn = !f.rst && f.syn && !f.ack;
            assert_eq!(c.state, if f.rst { State::Closed } else { State::SynRcvd }, "SynRcvd 重传 bits {bits}");
            assert!(!delivered, "SynRcvd 重传 bits {bits}");
            let want = if resyn { Action::SynAck { seq: 1000, ack: 5001 } } else { Action::None };
            assert_eq!(action, want, "SynRcvd 重传 bits {bits}");

            // (c) Established：数据只按 rcv_nxt 对齐交付；FIN 对齐才收；SYN 位不触发任何转移。
            let mut c = client(1000, 5000, WIDE);
            let (action, delivered, _) = feed(&mut c, &mk(5001, 1001, f, WINDOW, p));
            let live = !f.rst;
            assert_eq!(delivered, live && !p.is_empty(), "Est bits {bits}");
            let want_rcv = if live { 5001 + len + u32::from(f.fin) } else { 5001 };
            assert_eq!(c.rcv_nxt, want_rcv, "Est bits {bits}");
            let want_state = if f.rst {
                State::Closed
            } else if f.fin {
                State::CloseWait
            } else {
                State::Established
            };
            assert_eq!(c.state, want_state, "Est bits {bits}");
            let want_action = if live && (!p.is_empty() || f.fin) { Action::Ack } else { Action::None };
            assert_eq!(action, want_action, "Est bits {bits}");
            let mut c = client(1000, 5000, WIDE);
            let (action, delivered, _) = feed(&mut c, &mk(5002, 1001, f, WINDOW, p)); // 乱序一行
            assert!(!delivered, "Est 乱序 bits {bits}");
            assert_eq!(c.state, if f.rst { State::Closed } else { State::Established }, "Est 乱序 bits {bits}");
            assert_eq!(c.rcv_nxt, 5001, "Est 乱序 bits {bits}");
            let want_action = if !f.rst && !p.is_empty() { Action::Ack } else { Action::None };
            assert_eq!(action, want_action, "Est 乱序 bits {bits}");

            // (d) TimeWait（rcv_nxt=5002）：只重 ACK 对齐的重复 FIN。
            let mut c = client(1000, 5000, WIDE);
            c.close();
            c.on_seg(&ack(1002));
            c.on_seg(&fin(5001, 1001));
            assert_eq!(c.state, State::TimeWait);
            let (action, delivered, _) = feed(&mut c, &mk(5001, 1001, f, WINDOW, p));
            assert!(!delivered, "TimeWait bits {bits}");
            assert_eq!(c.state, if f.rst { State::Closed } else { State::TimeWait }, "TimeWait bits {bits}");
            let want = if !f.rst && f.fin && p.is_empty() { Action::Ack } else { Action::None };
            assert_eq!(action, want, "TimeWait bits {bits}");

            // (g) Closed / Listen：任何组合零输出。
            let mut dead = client(1000, 5000, WIDE);
            dead.on_seg(&rst());
            let mut sentinel = Conn::listen();
            let (fd, fs) = (format!("{dead:?}"), format!("{sentinel:?}"));
            for c in [&mut dead, &mut sentinel] {
                let (action, delivered, _) = feed(c, &mk(5001, 1001, f, WINDOW, p));
                assert_eq!(action, Action::None, "死连接 bits {bits}");
                assert!(!delivered, "死连接 bits {bits}");
            }
            assert_eq!((format!("{dead:?}"), format!("{sentinel:?}")), (fd, fs));
        }
        // (e) LastAck（Fin{1001}，snd_nxt=1002）：确认号逐点对表——只有覆盖 fin+1 的才收口。
        //     0x8000_03EA = fin+1 + 2^31：恰落在半窗沿上的「新」不算覆盖（回绕比较
        //     的沿是开区间下端）。
        let rows: [(u32, bool); 6] = [
            (1001, false),
            (1002, true),
            (5000, true),
            (0, false),
            (0xFFFF_FFFF, false),
            (1002u32.wrapping_add(0x8000_0000), false),
        ];
        for (ackv, closes) in rows {
            let mut c = client(1000, 5000, WIDE);
            c.on_seg(&fin(5001, 1001));
            c.close();
            assert_eq!(c.state, State::LastAck);
            let (action, _, _) = feed(&mut c, &mk(5002, ackv, SegFlags { ack: true, ..NOF }, WINDOW, &[]));
            assert_eq!(action, Action::None, "LastAck ack {ackv}");
            assert_eq!(c.state == State::Closed, closes, "LastAck ack {ackv}");
        }
    }
}

// ─── 8. 属性 Storm：随机段 + 随机本地操作，逐步核不变量 ───

fn pick_iss(r: &mut Rng) -> u32 {
    match r.below(8) {
        0 => 0,
        1 => 1,
        2 => 1000,
        3 => 0x7FFF_FFFF,
        4 => 0x8000_0000,
        5 => 0xFFFF_FC18,
        6 => 0xFFFF_FFFF,
        _ => r.next() as u32,
    }
}

fn pick_wnd(r: &mut Rng) -> u16 {
    [0, 1, 32, 128, 1024, 8192, 65535, r.next() as u16][r.below(8) as usize]
}

fn pick_seq(r: &mut Rng, c: &Conn) -> u32 {
    match r.below(8) {
        0 | 1 | 2 => c.rcv_nxt,
        3 => c.rcv_nxt.wrapping_add(1 + r.below(1500) as u32),
        4 => c.rcv_nxt.wrapping_sub(1 + r.below(1500) as u32),
        5 => c.snd_nxt,
        6 => c.snd_iss.wrapping_add(1),
        _ => r.next() as u32,
    }
}

fn pick_ack(r: &mut Rng, c: &Conn) -> u32 {
    match r.below(7) {
        0 => c.snd_una,
        1 => c.snd_nxt,
        2 => c.snd_nxt.wrapping_add(1 + r.below(64) as u32),
        3 => c.snd_una.wrapping_sub(1 + r.below(64) as u32),
        4 => c.snd_iss.wrapping_add(1),
        5 => c.snd_nxt.wrapping_add(0x7FFF_FFFF + r.below(3) as u32), // 半窗沿
        _ => r.next() as u32,
    }
}

fn fresh(r: &mut Rng) -> Conn {
    let (iss, peer, wnd) = (pick_iss(r), pick_iss(r), pick_wnd(r));
    match r.below(6) {
        0 => Conn::open(iss).0,
        1 => Conn::passive_open(iss, &pure_syn(peer, wnd)).unwrap().0,
        2 => Conn::listen(),
        3 => client(iss, peer, wnd),
        4 => server(iss, peer, wnd),
        _ => {
            let (mut c, _) = Conn::open(iss);
            c.on_seg(&rst());
            c
        }
    }
}

/// 记账守恒不变量（任何状态、任何步之后都必须成立）。
fn check_invariants(c: &Conn, ctx: &str) {
    assert!(c.tx_inflight() <= TX_SLOTS, "{ctx}");
    assert!(c.snd_nxt.wrapping_sub(c.snd_una) <= TX_SLOTS as u32 * MSS as u32, "{ctx}");
    assert!(c.rto_backoff <= RTO_MAX_RETRIES, "{ctx}");
    assert_eq!(c.window, WINDOW, "{ctx}");
    match c.inflight_kind() {
        0 => {
            // 环空 ⇒ 没有未确认字节（RTO 到帽放弃后的 Closed 例外：环被清、序号不动）。
            if c.state != State::Closed {
                assert_eq!(c.snd_una, c.snd_nxt, "{ctx}");
            }
        }
        1 => assert_eq!(c.snd_una, c.snd_iss, "{ctx}：环头 SYN 而 snd_una 已离开 ISS"),
        2 => assert!(c.snd_una.wrapping_sub(c.tx_retx_floor()) <= MSS as u32, "{ctx}：snd_una 不在环头段内"),
        3 => assert_eq!(c.snd_una, c.snd_nxt.wrapping_sub(1), "{ctx}：环头 FIN 而 snd_una 未贴上去"),
        _ => unreachable!(),
    }
    if c.state == State::Closed {
        assert_eq!(c.tx_inflight(), 0, "{ctx}");
    }
}

#[test]
fn storm_random_segments_and_ops_hold_invariants() {
    let (mut delivered, mut sent, mut retxed) = (0usize, 0usize, 0usize);
    for seed in 1..=12u64 {
        let mut r = Rng(seed);
        let mut c = fresh(&mut r);
        for step in 0..4096 {
            // 死连接（以及冻住的监听哨兵）隔几步换一条新连接继续灌。
            let dead = matches!(c.state, State::Closed | State::Listen);
            if dead && r.below(if c.state == State::Closed { 4 } else { 64 }) == 0 {
                c = fresh(&mut r);
            }
            let before = c;
            let ctx = format!("seed {seed} step {step}");
            // 操作权重：入段风暴 9/16、send 3/16、close 1/16、RTO 2/16、TIME_WAIT
            // 到期 1/16——send 只在 Established 且过窗 / 环两道门才放行，权重给低
            // 的话「放行发送」这一面在风暴里走不到。
            match r.below(16) {
                0..=8 => {
                    let s = mk(
                        pick_seq(&mut r, &c),
                        pick_ack(&mut r, &c),
                        rand_flags(&mut r),
                        pick_wnd(&mut r),
                        &PAY[..pick_len(&mut r)],
                    );
                    let out = c.on_seg(&s);
                    if let Some(d) = out.deliver {
                        delivered += 1;
                        assert!(!s.flags.rst && before.state != State::Closed && before.state != State::Listen, "{ctx}");
                        assert_eq!(s.seq, before.rcv_nxt, "{ctx}：只交付对齐段");
                        // 交付切片就是入段载荷的借用（零拷贝）。
                        assert_eq!((d.as_ptr(), d.len()), (s.payload.as_ptr(), s.payload.len()), "{ctx}");
                        // 对齐交付推进 len；同段 FIN 再占一个序号。
                        let fin_cost = u32::from(s.flags.fin);
                        assert_eq!(c.rcv_nxt, before.rcv_nxt.wrapping_add(s.payload.len() as u32 + fin_cost), "{ctx}");
                    }
                    if s.flags.rst && !matches!(before.state, State::Listen | State::Closed) {
                        assert_eq!(c.state, State::Closed, "{ctx}");
                        assert_eq!(c.tx_inflight(), 0, "{ctx}");
                        assert_eq!(c.rto_backoff, 0, "{ctx}");
                        assert_eq!(out.action, Action::None, "{ctx}");
                    }
                    if matches!(before.state, State::Listen | State::Closed) {
                        assert_eq!(out.action, Action::None, "{ctx}");
                        // 已死连接唯一会动的一格：RST 分支把到帽放弃留下的陈旧退避
                        // 归零（终态清理，无害）；其余任何段都逐字节冻结。
                        let mut want = before;
                        if s.flags.rst && before.state == State::Closed {
                            want.rto_backoff = 0;
                        }
                        assert_eq!(format!("{c:?}"), format!("{want:?}"), "{ctx}");
                    }
                }
                9..=11 => {
                    let len = [0, 1, 10, 250, 1000, 1001, r.below(1200) as u32][r.below(7) as usize];
                    match c.send(len).action {
                        Action::Data { seq, len: l } => {
                                sent += 1;
                                assert_eq!((seq, l), (before.snd_nxt, len), "{ctx}");
                                assert_eq!(c.snd_nxt, before.snd_nxt.wrapping_add(len), "{ctx}");
                                assert_eq!(c.tx_inflight(), before.tx_inflight() + 1, "{ctx}");
                                assert_eq!(c.state, before.state, "{ctx}");
                                assert!(c.snd_nxt.wrapping_sub(c.snd_una) <= c.snd_wnd as u32, "{ctx}：越窗放行");
                            }
                            Action::None => assert_eq!(format!("{c:?}"), format!("{before:?}"), "{ctx}：拒发必须零副作用"),
                            other => panic!("{ctx}：send 只出 Data 或 None，得 {other:?}"),
                        }
                }
                12 => match c.close().action {
                    Action::Fin { seq } => {
                        assert_eq!(seq, before.snd_nxt, "{ctx}");
                        assert_eq!(c.snd_nxt, before.snd_nxt.wrapping_add(1), "{ctx}");
                        assert_eq!(c.tx_inflight(), before.tx_inflight() + 1, "{ctx}");
                        assert!(matches!(before.state, State::Established | State::CloseWait), "{ctx}");
                        assert!(matches!(c.state, State::FinWait1 | State::LastAck), "{ctx}");
                    }
                    Action::None => assert_eq!(format!("{c:?}"), format!("{before:?}"), "{ctx}：拒关必须零副作用"),
                    other => panic!("{ctx}：close 只出 Fin 或 None，得 {other:?}"),
                },
                13..=14 => match c.on_rto().action {
                    Action::None => {
                        if before.rto_backoff >= RTO_MAX_RETRIES && before.tx_inflight() > 0 {
                            assert_eq!(c.state, State::Closed, "{ctx}：到帽放弃");
                            assert_eq!(c.tx_inflight(), 0, "{ctx}");
                        } else {
                            assert_eq!(format!("{c:?}"), format!("{before:?}"), "{ctx}：环空 RTO 必须零副作用");
                        }
                    }
                    act => {
                        retxed += 1;
                        assert!(before.tx_inflight() > 0 && before.rto_backoff < RTO_MAX_RETRIES, "{ctx}");
                        assert_eq!(c.rto_backoff, before.rto_backoff + 1, "{ctx}");
                        assert_eq!(c.state, before.state, "{ctx}");
                        match (before.inflight_kind(), act) {
                            (1, Action::Syn { seq }) => assert_eq!(seq, before.snd_iss, "{ctx}"),
                            (1, Action::SynAck { seq, ack }) => {
                                assert_eq!((seq, ack), (before.snd_iss, before.rcv_nxt), "{ctx}")
                            }
                            (2, Action::Data { seq, len }) => {
                                assert_eq!(seq, before.tx_retx_floor(), "{ctx}");
                                assert!((1..=MSS as u32).contains(&len), "{ctx}");
                            }
                            (3, Action::Fin { seq }) => assert_eq!(seq, before.snd_nxt.wrapping_sub(1), "{ctx}"),
                            (kind, got) => panic!("{ctx}：RTO 出段与环头种类 {kind} 不符，得 {got:?}"),
                        }
                    }
                },
                _ => {
                    c.expire_timewait();
                    if before.state == State::TimeWait {
                        assert_eq!(c.state, State::Closed, "{ctx}");
                        assert_eq!(c.tx_inflight(), 0, "{ctx}");
                    } else {
                        assert_eq!(format!("{c:?}"), format!("{before:?}"), "{ctx}");
                    }
                }
            }
            // 序号循环单调：三个序号都只前进（含回绕），不回退。rcv_nxt 例外于
            // SynSent——握手那一步从 0 跳到对端 ISN+1，是「定基」不是「回退」。
            for (name, aft, bef, pinned) in [
                ("rcv_nxt", c.rcv_nxt, before.rcv_nxt, before.state != State::SynSent),
                ("snd_una", c.snd_una, before.snd_una, true),
                ("snd_nxt", c.snd_nxt, before.snd_nxt, true),
            ] {
                if pinned {
                    assert!(aft.wrapping_sub(bef) < 0x8000_0000, "{ctx}：{name} 回退");
                }
            }
            // 有覆盖进度即退避归零。
            if c.snd_una != before.snd_una {
                assert_eq!(c.rto_backoff, 0, "{ctx}");
            }
            check_invariants(&c, &ctx);
        }
    }
    // 风暴不是空转：三件事都成规模地发生过（定种下的实测：交付四千余、放行发送
    // 四百余篇、重发一千五百段上下）。
    assert!(delivered > 2_000, "交付 {delivered}");
    assert!(sent > 200, "放行发送 {sent}");
    assert!(retxed > 500, "重传 {retxed}");
}

fn pick_len(r: &mut Rng) -> usize {
    [0, 0, 1, 2, 64, 250, 1000, 1460, r.below(1461) as usize][r.below(9) as usize]
}
