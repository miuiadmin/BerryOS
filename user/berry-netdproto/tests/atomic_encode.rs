//! berry-netdproto 编码器的「失败不动缓冲」host 测试（2026-12-08 车道自主查漏）。
//!
//! 库里各编码器的 None 契约都写着「不截断 / out 太短 → None」。本文件把这条
//! 契约钉成性质：**编码器返回 None 时，`out` 必须与调用前逐字节相同**——不留
//! 半帧，更不留一个「session 0」的完整 v1 帧（会话化请求此前正是这样：v1 帧
//! 写进去之后追加 session 才发现放不下）。喂法：每个编码器的合法入参 × 每
//! 一种不够的缓冲长度（0 到恰差一字节），加值域穷举——状态字节 256 值、会
//! 话号五个边界值、POLL 标志位九个值；非法入配大缓冲。期望值按各编码器的
//! 头注独立写（状态域用字面量），不取库的私有判定。

use berry_netdproto::*;

/// 哨兵底：缓冲里先铺一层图案，调用之后逐字节比对。
const PAINT: u8 = 0xEE;
const BIG: usize = 1024;

/// 状态字节域（字面量取自各编码器头注；`ST_*` 常量值：OK 0 / BAD 1 /
/// TIMEOUT 2 / BUSY 3 / EAGAIN 4 / NOSESSION 5 / FULL 6 / NODEV 7）。
const DNS_ST: [u8; 3] = [0, 1, 2];
const TCP_ST: [u8; 5] = [0, 1, 2, 3, 7];
const VMO_ST: [u8; 6] = [0, 1, 2, 3, 7, 5];
const LISTEN_ST: [u8; 4] = [0, 1, 6, 7];
const ACCEPT_ST: [u8; 5] = [0, 1, 4, 5, 6];
const POLL_ST: [u8; 3] = [0, 1, 5];
const EP_ST: [u8; 4] = [0, 1, 6, 7];
/// 会话号：默认会话、最小命名会话、最大（帽 8）、越帽一、贴顶。
const SIDS: [u32; 5] = [0, 1, 8, 9, u32::MAX];

type Call = Box<dyn Fn(&mut [u8]) -> Option<usize>>;

struct Case {
    name: String,
    /// 合法入参：大缓冲下应 Some，返回值就是帧长。
    valid: bool,
    call: Call,
}

/// 一个调用的三步：大缓冲（合法得 Some 且帧长之外仍是哨兵 / 非法得 None 且
/// 不动）、每一种不够的缓冲长度（None 且不动）、恰好的缓冲（Some）。
fn check(c: &Case) {
    let mut buf = vec![PAINT; BIG];
    let r = (c.call)(&mut buf);
    let n = if c.valid {
        let n = r.unwrap_or_else(|| panic!("{}：合法入参被拒", c.name));
        assert!(buf[n..].iter().all(|&b| b == PAINT), "{}：帧长之外被写了", c.name);
        n
    } else {
        assert!(r.is_none(), "{}：非法入参被收（{} 字节）", c.name, r.unwrap_or(0));
        assert!(buf.iter().all(|&b| b == PAINT), "{}：返回 None 却动了缓冲", c.name);
        return;
    };
    for k in 0..n {
        let mut buf = vec![PAINT; k];
        assert!((c.call)(&mut buf).is_none(), "{}：{k} 字节的缓冲竟编成了", c.name);
        assert!(buf.iter().all(|&b| b == PAINT), "{}：缓冲 {k} 字节，返回 None 却动了", c.name);
    }
    let mut buf = vec![PAINT; n];
    assert_eq!((c.call)(&mut buf), Some(n), "{}", c.name);
}

fn cases() -> Vec<Case> {
    use TcpReq as R;
    use TcpSReq as S;
    let mut v: Vec<Case> = Vec::new();
    let mut add = |name: String, valid: bool, call: Call| v.push(Case { name, valid, call });

    // ---- DNS 请求 / 应答 ----
    add("dns-req".into(), true, Box::new(|o: &mut [u8]| encode_request(o, 1, b"api.example.com")));
    add("dns-req 满长名".into(), true, Box::new(|o: &mut [u8]| encode_request(o, 1, &[b'a'; 64])));
    add("dns-req 坏 op".into(), false, Box::new(|o: &mut [u8]| encode_request(o, 0, b"a.b")));
    add("dns-req 空名".into(), false, Box::new(|o: &mut [u8]| encode_request(o, 1, b"")));
    add("dns-req 名越帽".into(), false, Box::new(|o: &mut [u8]| encode_request(o, 1, &[b'a'; 65])));
    for st in 0u8..=255 {
        let ok = DNS_ST.contains(&st);
        add(format!("dns-reply st {st} 零地址"), ok, Box::new(move |o: &mut [u8]| encode_reply(o, st, [0; 4])));
        add(format!("dns-reply st {st} 非零地址"), ok && st == 0, Box::new(move |o: &mut [u8]| encode_reply(o, st, [127, 0, 0, 1])));
    }

    // ---- TCP 请求（v1）----
    add("tcp-req open".into(), true, Box::new(|o: &mut [u8]| encode_tcp_request(o, R::Open { port: 443 })));
    add("tcp-req open port 0".into(), false, Box::new(|o: &mut [u8]| encode_tcp_request(o, R::Open { port: 0 })));
    add("tcp-req close".into(), true, Box::new(|o: &mut [u8]| encode_tcp_request(o, R::Close)));
    add("tcp-req rt".into(), true, Box::new(|o: &mut [u8]| encode_tcp_request(o, R::Roundtrip { data: b"ping" })));
    add("tcp-req rt 满长".into(), true, Box::new(|o: &mut [u8]| encode_tcp_request(o, R::Roundtrip { data: &[0x5A; 250] })));
    add("tcp-req rt 空".into(), false, Box::new(|o: &mut [u8]| encode_tcp_request(o, R::Roundtrip { data: b"" })));
    let long = vec![0x5A; 251];
    add("tcp-req rt 越帽".into(), false, Box::new(move |o: &mut [u8]| encode_tcp_request(o, R::Roundtrip { data: &long })));
    add("rt-seq 请求".into(), true, Box::new(|o: &mut [u8]| encode_rt_seq_request(o, b"ping", 9)));
    add("rt-seq 满长".into(), true, Box::new(|o: &mut [u8]| encode_rt_seq_request(o, &[0x5A; 250], 255)));
    add("rt-seq 空".into(), false, Box::new(|o: &mut [u8]| encode_rt_seq_request(o, b"", 9)));
    let long = vec![0x5A; 251];
    add("rt-seq 越帽".into(), false, Box::new(move |o: &mut [u8]| encode_rt_seq_request(o, &long, 9)));

    // ---- TCP 应答（v1 两形 + seq 形）----
    for st in 0u8..=255 {
        let known = TCP_ST.contains(&st);
        let shapes: [(&'static [u8], Option<u8>); 4] = [
            (b"", None),
            (b"", Some(7)),
            (b"x", None),
            (b"x", Some(7)),
        ];
        for (data, seq) in shapes {
            // 非 OK 不携 data（空数据带 seq 是背压的 2B 形，合法）；OK 空数据
            // 恒 v1 一字节形（seq 2B 形域外）。
            let ok = known
                && if st == 0 {
                    !(data.is_empty() && seq.is_some())
                } else {
                    data.is_empty()
                };
            add(format!("tcp-reply st {st} data {} seq {seq:?}", data.len()), ok, Box::new(move |o: &mut [u8]| encode_tcp_reply(o, st, data, seq)));
        }
    }
    let long = vec![0x5A; 251];
    add("tcp-reply 越帽 data".into(), false, Box::new(move |o: &mut [u8]| encode_tcp_reply(o, 0, &long, None)));

    // ---- 会话化 TCP 请求（七个 op × 五个会话号）----
    /// 请求的配方（请求本身借用 data、不是 Copy——每次调用照配方现搭）。
    #[derive(Clone, Copy)]
    enum Kind {
        Open(u16),
        Roundtrip(usize),
        Close,
        Listen(u16),
        Accept,
        Poll,
        Drain,
    }
    let reqs: Vec<(&'static str, Kind, bool)> = vec![
        ("open", Kind::Open(443), true),
        ("open port 0", Kind::Open(0), false),
        ("rt", Kind::Roundtrip(4), true),
        ("rt 空", Kind::Roundtrip(0), false),
        ("rt 越帽", Kind::Roundtrip(251), false),
        ("close", Kind::Close, true),
        ("listen", Kind::Listen(8080), true),
        ("listen port 0", Kind::Listen(0), false),
        ("accept", Kind::Accept, true),
        ("poll", Kind::Poll, true),
        ("drain", Kind::Drain, true),
    ];
    for (label, kind, self_ok) in reqs {
        for sid in SIDS {
            // LISTEN 不收命名会话；ACCEPT / DRAIN 必须显式命名会话。
            let session_ok = match kind {
                Kind::Listen(_) => sid == 0,
                Kind::Accept | Kind::Drain => sid != 0,
                _ => true,
            };
            let ok = self_ok && sid <= 8 && session_ok;
            add(
                format!("tcp-s {label} sid {sid}"),
                ok,
                Box::new(move |o: &mut [u8]| {
                    let data = vec![b'x'; match kind {
                        Kind::Roundtrip(n) => n,
                        _ => 0,
                    }];
                    let req = match kind {
                        Kind::Open(port) => S::Open { port },
                        Kind::Roundtrip(n) => S::Roundtrip { data: &data[..n] },
                        Kind::Close => S::Close,
                        Kind::Listen(port) => S::Listen { port },
                        Kind::Accept => S::Accept,
                        Kind::Poll => S::Poll,
                        Kind::Drain => S::Drain,
                    };
                    encode_tcp_s_request(o, req, sid)
                }),
            );
        }
    }

    // ---- LISTEN / ACCEPT 应答 ----
    for st in 0u8..=255 {
        for sid in SIDS {
            // OK 必携有效 sid（1..=8）；非 OK 恒 sid 0。
            let sid_ok = if st == 0 { (1..=8).contains(&sid) } else { sid == 0 };
            add(format!("listen-reply st {st} sid {sid}"), LISTEN_ST.contains(&st) && sid_ok, Box::new(move |o: &mut [u8]| encode_listen_reply(o, st, sid)));
            add(format!("accept-reply st {st} sid {sid}"), ACCEPT_ST.contains(&st) && sid_ok, Box::new(move |o: &mut [u8]| encode_accept_reply(o, st, sid)));
        }
    }

    // ---- POLL 应答 ----
    for st in 0u8..=255 {
        for flags in 0u8..=8 {
            for rbytes in [0u16, 1, u16::MAX] {
                // OK 只收已知标志位；非 OK 恒零 flags、零 rbytes。
                let ok = POLL_ST.contains(&st) && if st == 0 { flags & !0x03 == 0 } else { flags == 0 && rbytes == 0 };
                add(format!("poll-reply st {st} flags {flags} rbytes {rbytes}"), ok, Box::new(move |o: &mut [u8]| encode_poll_reply(o, st, flags, rbytes)));
            }
        }
    }

    // ---- VMO 族与端点应答 ----
    for sid in SIDS {
        add(format!("drain-vmo-req sid {sid}"), (1..=8).contains(&sid), Box::new(move |o: &mut [u8]| encode_drain_vmo_request(o, sid)));
        for dlen in [0u16, 1, u16::MAX] {
            add(format!("rt-vmo-req dlen {dlen} sid {sid}"), dlen != 0 && (1..=8).contains(&sid), Box::new(move |o: &mut [u8]| encode_rt_vmo_request(o, dlen, 0xA5, sid)));
        }
    }
    for st in 0u8..=255 {
        for dlen in [0u16, 1, u16::MAX] {
            // DRAIN_VMO 应答：非 OK 恒零 dlen，OK 零收成合法。
            let drain_ok = VMO_ST.contains(&st) && (st == 0 || dlen == 0);
            add(format!("drain-vmo-reply st {st} dlen {dlen}"), drain_ok, Box::new(move |o: &mut [u8]| encode_tcp_reply_vmo(o, st, dlen)));
            // RT_VMO 应答：非 OK 恒零 dlen；OK 必携非零 dlen。
            let rt_ok = VMO_ST.contains(&st) && if st == 0 { dlen != 0 } else { dlen == 0 };
            add(format!("rt-vmo-reply st {st} dlen {dlen}"), rt_ok, Box::new(move |o: &mut [u8]| encode_rt_vmo_reply(o, st, dlen, 0x5A)));
        }
        add(format!("ep-reply st {st}"), EP_ST.contains(&st), Box::new(move |o: &mut [u8]| encode_ep_reply(o, st)));
    }
    drop(add);
    v
}

#[test]
fn every_encoder_leaves_the_buffer_untouched_on_failure() {
    let v = cases();
    let (valid_n, invalid_n) = (v.iter().filter(|c| c.valid).count(), v.iter().filter(|c| !c.valid).count());
    // 清单不是空转：合法与非法两栏都成规模，每个公开编码器都在册。
    assert!(valid_n > 80 && invalid_n > 5_000, "合法 {valid_n} 非法 {invalid_n}");
    let names: std::collections::BTreeSet<&str> = [
        "dns-req", "dns-reply", "tcp-req", "tcp-reply", "rt-seq", "tcp-s", "listen-reply",
        "accept-reply", "poll-reply", "drain-vmo-req", "rt-vmo-req", "drain-vmo-reply",
        "rt-vmo-reply", "ep-reply",
    ]
    .into_iter()
    .collect();
    for c in &v {
        assert!(names.contains(c.name.split(' ').next().unwrap()), "{} 不在清单里", c.name);
    }
    for c in &v {
        check(c);
    }
}

/// 此前的缺口本身：会话化 OPEN 是 v1 三字节加四字节 session；缓冲三到六字
/// 节时 v1 帧放得下、session 放不下——必须一字不动（此前留下的是 v1 帧原
/// 字节，也就是一个 session 0 的完整合法请求）。
#[test]
fn session_request_in_a_short_buffer_leaves_no_v1_frame() {
    for k in 0..7usize {
        let mut buf = vec![PAINT; k];
        assert_eq!(encode_tcp_s_request(&mut buf, TcpSReq::Open { port: 443 }, 3), None, "缓冲 {k}");
        assert!(buf.iter().all(|&b| b == PAINT), "缓冲 {k}：返回 None 却动了");
    }
    // 对照：七字节恰好编成，字节面 = v1 帧原字节 ‖ session。
    let mut buf = vec![PAINT; 7];
    assert_eq!(encode_tcp_s_request(&mut buf, TcpSReq::Open { port: 443 }, 3), Some(7));
    let mut v1 = vec![PAINT; 3];
    assert_eq!(encode_tcp_request(&mut v1, TcpReq::Open { port: 443 }), Some(3));
    assert_eq!(&buf[..3], &v1[..]);
    assert_eq!(&buf[3..], &3u32.to_le_bytes());
    // session 0 不加尾随：容量门槛与 v1 编码器一致。
    for k in 0..3usize {
        let mut buf = vec![PAINT; k];
        assert_eq!(encode_tcp_s_request(&mut buf, TcpSReq::Open { port: 443 }, 0), None);
        assert!(buf.iter().all(|&b| b == PAINT));
    }
    let mut buf = vec![PAINT; 3];
    assert_eq!(encode_tcp_s_request(&mut buf, TcpSReq::Open { port: 443 }, 0), Some(3));
    assert_eq!(buf, v1);
    // ROUNDTRIP（v1 2+dlen）与 CLOSE（v1 1）同一条门槛。
    let base = 2 + 4usize;
    for k in [base - 1, base, base + 1, base + 2, base + 3] {
        let mut buf = vec![PAINT; k];
        assert_eq!(encode_tcp_s_request(&mut buf, TcpSReq::Roundtrip { data: b"ping" }, 1), None);
        assert!(buf.iter().all(|&b| b == PAINT), "ROUNDTRIP 缓冲 {k}");
    }
    let mut buf = vec![PAINT; base + 4];
    assert_eq!(encode_tcp_s_request(&mut buf, TcpSReq::Roundtrip { data: b"ping" }, 1), Some(base + 4));
    for k in 0..5usize {
        let mut buf = vec![PAINT; k];
        assert_eq!(encode_tcp_s_request(&mut buf, TcpSReq::Close, 1), None);
        assert!(buf.iter().all(|&b| b == PAINT), "CLOSE 缓冲 {k}");
    }
    let mut buf = vec![PAINT; 5];
    assert_eq!(encode_tcp_s_request(&mut buf, TcpSReq::Close, 1), Some(5));
    // 值的校验没有被容量预检抢走：缓冲够大时野值照拒。
    let mut buf = vec![PAINT; BIG];
    assert_eq!(encode_tcp_s_request(&mut buf, TcpSReq::Open { port: 0 }, 3), None);
    assert!(buf.iter().all(|&b| b == PAINT));
}
