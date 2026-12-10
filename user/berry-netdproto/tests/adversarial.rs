//! berry-netdproto 对抗边界 host 测试（2026-12-07 车道自主查漏 Wave 3）。
//!
//! `src/lib.rs` 的 61 条内联测试钉的是逐 op 的规范形与拒面。本文件把线上字节
//! 当作敌意输入，用一条性质把它们串起来——**收下即规范**：任何一个解析器
//! 收下的缓冲，必能由配对的编码器逐字节复现（双形 / 三形协议里恰由代表它
//! 那一形的编码器复现）。 Janus 形（同一串字节两种读法、或解析器收下了编码器
//! 发不出来的形）在这条性质下无处藏身。喂法五种：每种合法形的逐前缀 / 逐
//! 追加长度、逐字节 256 值、小空间的穷举（1B / 2B 全量、OPEN 的全部端口）、
//! 以及带结构提示的随机风暴。

use berry_netdproto::*;

/// 一个解析器 + 它的规范重发射：`None` = 解析拒；`Some(bytes)` = 逐字节复现。
type Re = fn(&[u8], &mut [u8]) -> Option<Vec<u8>>;

fn enc(out: &mut [u8], f: impl FnOnce(&mut [u8]) -> Option<usize>) -> Option<Vec<u8>> {
    let n = f(out)?;
    Some(out[..n].to_vec())
}

fn re_dns_request(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    match parse_request(b)? {
        Req::DnsQuery { name } => enc(o, |o| encode_request(o, OP_DNS_QUERY, name)),
    }
}

fn re_dns_reply(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let r = parse_reply(b)?;
    enc(o, |o| encode_reply(o, r.st, r.addr))
}

fn re_tcp_request(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    match parse_tcp_request(b)? {
        TcpReq::Open { port } => enc(o, |o| encode_tcp_request(o, TcpReq::Open { port })),
        TcpReq::Roundtrip { data } => enc(o, |o| encode_tcp_request(o, TcpReq::Roundtrip { data })),
        TcpReq::Close => enc(o, |o| encode_tcp_request(o, TcpReq::Close)),
    }
}

fn re_tcp_reply(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let r = parse_tcp_reply(b)?;
    enc(o, |o| encode_tcp_reply(o, r.st, r.data, r.seq))
}

fn re_tcp_s_request(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let (req, sid, seq) = parse_tcp_s_request(b)?;
    match seq {
        None => enc(o, |o| encode_tcp_s_request(o, req, sid)),
        Some(s) => match req {
            // seq 形只属 session-0 的 ROUNDTRIP，且只能由 seq 形编码器复现。
            TcpSReq::Roundtrip { data } => {
                let again = enc(o, |o| encode_rt_seq_request(o, data, s))?;
                assert_ne!(enc(o, |o| encode_tcp_s_request(o, TcpSReq::Roundtrip { data }, 0)), Some(again.to_vec()));
                assert_ne!(enc(o, |o| encode_tcp_s_request(o, TcpSReq::Roundtrip { data }, sid)), Some(again.to_vec()));
                Some(again)
            }
            _ => panic!("解析器给非 ROUNDTRIP 的请求配了 seq"),
        },
    }
}

fn re_listen_reply(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let r = parse_listen_reply(b)?;
    enc(o, |o| encode_listen_reply(o, r.st, r.sid))
}

fn re_accept_reply(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let r = parse_accept_reply(b)?;
    enc(o, |o| encode_accept_reply(o, r.st, r.sid))
}

fn re_poll_reply(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let r = parse_poll_reply(b)?;
    enc(o, |o| encode_poll_reply(o, r.st, r.flags, r.rbytes))
}

fn re_drain_vmo_request(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    enc(o, |o| encode_drain_vmo_request(o, parse_drain_vmo_request(b)?))
}

fn re_rt_vmo_request(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let (dlen, seq, sid) = parse_rt_vmo_request(b)?;
    enc(o, |o| encode_rt_vmo_request(o, dlen, seq, sid))
}

fn re_tcp_reply_vmo(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let (st, dlen) = parse_tcp_reply_vmo(b)?;
    enc(o, |o| encode_tcp_reply_vmo(o, st, dlen))
}

fn re_rt_vmo_reply(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let (st, dlen, seq) = parse_rt_vmo_reply(b)?;
    enc(o, |o| encode_rt_vmo_reply(o, st, dlen, seq))
}

fn re_ep_reply(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    enc(o, |o| encode_ep_reply(o, parse_ep_reply(b)?))
}

macro_rules! re_ep {
    ($name:ident, $parse:ident, $op:expr) => {
        fn $name(b: &[u8], _o: &mut [u8]) -> Option<Vec<u8>> {
            $parse(b)?;
            Some(vec![$op]) // ep 请求无编码器：恰 1B 的 op 字节
        }
    };
}

re_ep!(re_ep_attach, parse_ep_attach_request, OP_EP_ATTACH);
re_ep!(re_ep_release, parse_ep_release_request, OP_EP_RELEASE);
re_ep!(re_ep_sync, parse_ep_sync_request, OP_EP_SYNC);

/// 全部解析器 + 各自的规范重发射。
const PARSERS: &[(&str, Re)] = &[
    ("dns 请求", re_dns_request),
    ("dns 应答", re_dns_reply),
    ("tcp 请求", re_tcp_request),
    ("tcp 应答", re_tcp_reply),
    ("tcp 会话化请求", re_tcp_s_request),
    ("listen 应答", re_listen_reply),
    ("accept 应答", re_accept_reply),
    ("poll 应答", re_poll_reply),
    ("drain_vmo 请求", re_drain_vmo_request),
    ("rt_vmo 请求", re_rt_vmo_request),
    ("tcp_reply_vmo", re_tcp_reply_vmo),
    ("rt_vmo_reply", re_rt_vmo_reply),
    ("ep 应答", re_ep_reply),
    ("ep attach 请求", re_ep_attach),
    ("ep release 请求", re_ep_release),
    ("ep sync 请求", re_ep_sync),
];

fn built(f: impl FnOnce(&mut [u8]) -> Option<usize>) -> Vec<u8> {
    let mut out = vec![0xEE; 512];
    let n = f(&mut out).expect("夹具必须编得出");
    out.truncate(n);
    out
}

/// 收下即规范：解析器收下的缓冲，由它配对的重发射逐字节复现。
fn canonical(buf: &[u8], re: Re, ctx: &str) -> bool {
    let mut scratch = vec![0xEE; 512];
    match re(buf, &mut scratch) {
        None => false,
        Some(again) => {
            assert_eq!(again, buf, "{ctx}：收下的不是规范形 {buf:02x?}");
            true
        }
    }
}

/// 一种合法线上形：(说明, 字节, 解析器下标, 仍能收下的前缀长——双形协议里
/// 去掉尾随字段后是另一合法形)。
struct Shape {
    name: &'static str,
    bytes: Vec<u8>,
    parser: usize,
    prefix_ok: &'static [usize],
}

fn shapes() -> Vec<Shape> {
    let data = [0xA5u8; 8];
    vec![
        Shape { name: "dns 请求", bytes: built(|o| encode_request(o, OP_DNS_QUERY, b"a.berryos.dev")), parser: 0, prefix_ok: &[] },
        Shape { name: "dns 应答 OK", bytes: built(|o| encode_reply(o, ST_OK, [127, 0, 0, 1])), parser: 1, prefix_ok: &[] },
        Shape { name: "dns 应答 BAD", bytes: built(|o| encode_reply(o, ST_BAD, [0; 4])), parser: 1, prefix_ok: &[] },
        Shape { name: "tcp open", bytes: built(|o| encode_tcp_request(o, TcpReq::Open { port: 8080 })), parser: 2, prefix_ok: &[] },
        Shape { name: "tcp close", bytes: built(|o| encode_tcp_request(o, TcpReq::Close)), parser: 2, prefix_ok: &[] },
        Shape { name: "tcp roundtrip", bytes: built(|o| encode_tcp_request(o, TcpReq::Roundtrip { data: &data })), parser: 2, prefix_ok: &[] },
        Shape { name: "tcp 回复 [OK]", bytes: built(|o| encode_tcp_reply(o, ST_OK, &[], None)), parser: 3, prefix_ok: &[] },
        Shape { name: "tcp 回复 [TIMEOUT]", bytes: built(|o| encode_tcp_reply(o, ST_TIMEOUT, &[], None)), parser: 3, prefix_ok: &[] },
        Shape { name: "tcp 回复 [BUSY][seq]", bytes: built(|o| encode_tcp_reply(o, ST_BUSY, &[], Some(0x5A))), parser: 3, prefix_ok: &[1] },
        Shape { name: "tcp 回复 [OK][dlen][data]", bytes: built(|o| encode_tcp_reply(o, ST_OK, &data, None)), parser: 3, prefix_ok: &[1] },
        Shape { name: "tcp 回复 [OK][dlen][data][seq]", bytes: built(|o| encode_tcp_reply(o, ST_OK, &data, Some(200))), parser: 3, prefix_ok: &[1, 10] },
        Shape { name: "tcp_s open sid=3", bytes: built(|o| encode_tcp_s_request(o, TcpSReq::Open { port: 443 }, 3)), parser: 4, prefix_ok: &[3] },
        Shape { name: "tcp_s open sid=8", bytes: built(|o| encode_tcp_s_request(o, TcpSReq::Open { port: 1 }, 8)), parser: 4, prefix_ok: &[3] },
        Shape { name: "tcp_s roundtrip sid=1", bytes: built(|o| encode_tcp_s_request(o, TcpSReq::Roundtrip { data: &data }, 1)), parser: 4, prefix_ok: &[10, 11] },
        Shape { name: "tcp_s roundtrip 尾 4B 恰似 sid 的数据", bytes: built(|o| encode_tcp_s_request(o, TcpSReq::Roundtrip { data: &[1, 0, 0, 0] }, 0)), parser: 4, prefix_ok: &[] },
        Shape { name: "tcp_s close sid=8", bytes: built(|o| encode_tcp_s_request(o, TcpSReq::Close, 8)), parser: 4, prefix_ok: &[1] },
        Shape { name: "tcp_s listen", bytes: built(|o| encode_tcp_s_request(o, TcpSReq::Listen { port: 8080 }, 0)), parser: 4, prefix_ok: &[] },
        Shape { name: "tcp_s accept", bytes: built(|o| encode_tcp_s_request(o, TcpSReq::Accept, 2)), parser: 4, prefix_ok: &[] },
        Shape { name: "tcp_s poll 默认会话", bytes: built(|o| encode_tcp_s_request(o, TcpSReq::Poll, 0)), parser: 4, prefix_ok: &[] },
        Shape { name: "tcp_s poll sid=4", bytes: built(|o| encode_tcp_s_request(o, TcpSReq::Poll, 4)), parser: 4, prefix_ok: &[1] },
        Shape { name: "tcp_s drain sid=5", bytes: built(|o| encode_tcp_s_request(o, TcpSReq::Drain, 5)), parser: 4, prefix_ok: &[] },
        Shape { name: "rt seq 请求", bytes: built(|o| encode_rt_seq_request(o, &data, 0x7F)), parser: 4, prefix_ok: &[10] },
        Shape { name: "rt seq 请求 数据尾 4B 恰似 sid", bytes: built(|o| encode_rt_seq_request(o, &[9, 9, 9, 1, 0, 0, 0], 0)), parser: 4, prefix_ok: &[9] },
        Shape { name: "listen 应答 OK", bytes: built(|o| encode_listen_reply(o, ST_OK, 1)), parser: 5, prefix_ok: &[] },
        Shape { name: "listen 应答 FULL", bytes: built(|o| encode_listen_reply(o, ST_FULL, 0)), parser: 5, prefix_ok: &[] },
        Shape { name: "listen 应答 NODEV", bytes: built(|o| encode_listen_reply(o, ST_NODEV, 0)), parser: 5, prefix_ok: &[] },
        Shape { name: "accept 应答 OK", bytes: built(|o| encode_accept_reply(o, ST_OK, 8)), parser: 6, prefix_ok: &[] },
        Shape { name: "accept 应答 EAGAIN", bytes: built(|o| encode_accept_reply(o, ST_EAGAIN, 0)), parser: 6, prefix_ok: &[] },
        Shape { name: "accept 应答 NOSESSION", bytes: built(|o| encode_accept_reply(o, ST_NOSESSION, 0)), parser: 6, prefix_ok: &[] },
        Shape { name: "poll 应答 OK", bytes: built(|o| encode_poll_reply(o, ST_OK, POLL_FLAG_WRITABLE | POLL_FLAG_CLOSED, 1500)), parser: 7, prefix_ok: &[] },
        Shape { name: "poll 应答 BAD", bytes: built(|o| encode_poll_reply(o, ST_BAD, 0, 0)), parser: 7, prefix_ok: &[] },
        Shape { name: "drain_vmo 请求", bytes: built(|o| encode_drain_vmo_request(o, 6)), parser: 8, prefix_ok: &[] },
        Shape { name: "rt_vmo 请求", bytes: built(|o| encode_rt_vmo_request(o, 250, 3, 7)), parser: 9, prefix_ok: &[] },
        Shape { name: "tcp_reply_vmo OK", bytes: built(|o| encode_tcp_reply_vmo(o, ST_OK, 4096)), parser: 10, prefix_ok: &[] },
        Shape { name: "tcp_reply_vmo NOSESSION", bytes: built(|o| encode_tcp_reply_vmo(o, ST_NOSESSION, 0)), parser: 10, prefix_ok: &[] },
        Shape { name: "rt_vmo_reply OK", bytes: built(|o| encode_rt_vmo_reply(o, ST_OK, 1, 255)), parser: 11, prefix_ok: &[] },
        Shape { name: "rt_vmo_reply BAD", bytes: built(|o| encode_rt_vmo_reply(o, ST_BAD, 0, 0)), parser: 11, prefix_ok: &[] },
        Shape { name: "ep attach", bytes: vec![OP_EP_ATTACH], parser: 13, prefix_ok: &[] },
        Shape { name: "ep release", bytes: vec![OP_EP_RELEASE], parser: 14, prefix_ok: &[] },
        Shape { name: "ep sync", bytes: vec![OP_EP_SYNC], parser: 15, prefix_ok: &[] },
        Shape { name: "ep 应答 OK", bytes: built(|o| encode_ep_reply(o, ST_OK)), parser: 12, prefix_ok: &[] },
        Shape { name: "ep 应答 NODEV", bytes: built(|o| encode_ep_reply(o, ST_NODEV)), parser: 12, prefix_ok: &[] },
    ]
}

#[test]
fn every_legal_shape_is_canonical_and_only_its_prefix_forms_parse() {
    for s in shapes() {
        let re = PARSERS[s.parser].1;
        let n = s.bytes.len();
        assert!(canonical(&s.bytes, re, s.name), "{}：规范形必须收", s.name);
        // 逐前缀：只有列出的「去尾随字段仍是合法形」的前缀收得下。
        for cut in 0..n {
            let got = canonical(&s.bytes[..cut], re, &format!("{} 前缀 {cut}", s.name));
            assert_eq!(got, s.prefix_ok.contains(&cut), "{}：前缀 {cut}/{n} 收下与否", s.name);
        }
        // 逐追加长度：收下即规范（双形协议里 +1 seq / +4 sid 是合法形）。
        for fill in [0x00u8, 0x01, 0x08, 0xFF] {
            for extra in 1..=8 {
                let mut m = s.bytes.clone();
                m.extend(std::iter::repeat(fill).take(extra));
                canonical(&m, re, &format!("{} 追加 {extra}B（0x{fill:02x}）", s.name));
            }
        }
        // 逐字节 256 值：收下即规范。
        let mut ok_n = 0usize;
        for p in 0..n {
            for v in 0..=255u8 {
                let mut m = s.bytes.clone();
                m[p] = v;
                if canonical(&m, re, &format!("{} 偏移 {p} 值 0x{v:02x}", s.name)) {
                    ok_n += 1;
                }
            }
        }
        assert!(ok_n >= 1, "{}：字节风暴不是空转", s.name);
    }
}

#[test]
fn small_spaces_are_exhausted() {
    let mut o = vec![0xEE; 512];
    // 1B 请求：tcp 请求 / 会话化请求只收 CLOSE 与 POLL。
    let mut tcp_req = Vec::new();
    let mut tcp_s = Vec::new();
    for v in 0..=255u8 {
        if re_tcp_request(&[v], &mut o).is_some() {
            tcp_req.push(v);
        }
        if re_tcp_s_request(&[v], &mut o).is_some() {
            tcp_s.push(v);
        }
        // ep 三个请求各只收自己的 op。
        assert_eq!(re_ep_attach(&[v], &mut o).is_some(), v == OP_EP_ATTACH);
        assert_eq!(re_ep_release(&[v], &mut o).is_some(), v == OP_EP_RELEASE);
        assert_eq!(re_ep_sync(&[v], &mut o).is_some(), v == OP_EP_SYNC);
        // 1B 应答：tcp 应答只收带空数据的已知 st。
        let got = re_tcp_reply(&[v], &mut o).is_some();
        let known = [ST_OK, ST_BAD, ST_TIMEOUT, ST_BUSY, ST_NODEV].contains(&v);
        assert_eq!(got, known, "tcp 1B 应答 0x{v:02x}");
    }
    assert_eq!(tcp_req, vec![OP_TCP_CLOSE]);
    assert_eq!(tcp_s, vec![OP_TCP_CLOSE, OP_TCP_POLL]);
    // 2B 全量：tcp 应答 = `[st][seq]`（非 OK）与 `[st][0]`?（dlen 0 恒拒）——
    // 收下的恰是「已知非 OK st × 任意 seq」。
    let mut ok_n = 0usize;
    for a in 0..=255u8 {
        for b in 0..=255u8 {
            let got = canonical(&[a, b], re_tcp_reply, "tcp 2B");
            let non_ok = [ST_BAD, ST_TIMEOUT, ST_BUSY, ST_NODEV].contains(&a);
            assert_eq!(got, non_ok, "tcp 2B 应答 [{a:02x},{b:02x}]");
            ok_n += got as usize;
            // 2B 的会话化请求 / dns 请求 / 应答一律拒（最短合法形 ≥ 3B）。
            assert!(!canonical(&[a, b], re_tcp_s_request, "2B tcp_s"), "2B 会话化请求不该收");
            assert!(!canonical(&[a, b], re_dns_request, "2B dns"), "2B dns 请求不该收");
            assert!(!canonical(&[a, b], re_dns_reply, "2B dns"), "2B dns 应答不该收");
        }
    }
    assert_eq!(ok_n, 4 * 256);
}

#[test]
fn tcp_open_covers_every_port_and_reply_covers_every_status_length_pair() {
    let mut o = vec![0xEE; 512];
    for port in 0..=u16::MAX {
        let buf = [OP_TCP_OPEN, port as u8, (port >> 8) as u8];
        let got = re_tcp_request(&buf, &mut o).is_some();
        assert_eq!(got, port != 0, "open port {port}");
    }
    // `[st][dlen][x]`：st 全域 × dlen 边沿 × x 边沿——收下与否只由烘焙线定。
    for st in 0..=255u8 {
        for dlen in [0u8, 1, 2, 3, TCP_DATA_MAX as u8, 251, 255] {
            for x in [0u8, 0xFF] {
                let got = canonical(&[st, dlen, x], re_tcp_reply, "tcp 3B");
                let data_ok = (1..=TCP_DATA_MAX as u8).contains(&dlen);
                // 非 OK 的 3B（`[st][dlen][x]`）：v1 读法是「非 OK 携数据」、
                // seq 读法多一字节——两形都不合，恒拒。
                let want = st == ST_OK && data_ok && dlen == 1;
                assert_eq!(got, want, "[{st:02x}][{dlen:02x}][{x:02x}]");
            }
        }
    }
    // sid 形的 sid 全域：1..=8 收、0 与 9.. 拒（open 的 +4B 尾随）。
    for sid in 0u32..=1024 {
        let mut buf = vec![OP_TCP_OPEN, 0x01, 0x1F];
        buf.extend_from_slice(&sid.to_le_bytes());
        let got = re_tcp_s_request(&buf, &mut o).is_some();
        assert_eq!(got, (1..=TCP_SESSIONS_MAX).contains(&sid), "sid {sid}");
    }
    for sid in [0u32, 1, 8, 9, u32::MAX] {
        let mut buf = vec![OP_TCP_ROUNDTRIP, 1, 0xAA];
        buf.extend_from_slice(&sid.to_le_bytes());
        assert_eq!(re_tcp_s_request(&buf, &mut o).is_some(), (1..=TCP_SESSIONS_MAX).contains(&sid));
        let mut buf = vec![OP_TCP_ACCEPT];
        buf.extend_from_slice(&sid.to_le_bytes());
        assert_eq!(re_tcp_s_request(&buf, &mut o).is_some(), (1..=TCP_SESSIONS_MAX).contains(&sid));
    }
}

// ---- 带结构提示的随机风暴 ----

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn byte(&mut self) -> u8 {
        match self.next() % 3 {
            0 => [0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 0xEE, 0xFF, 0xFA, 250, 251][(self.next() % 19) as usize],
            _ => self.next() as u8,
        }
    }
}

#[test]
fn mutation_storm_only_ever_accepts_canonical_bytes() {
    // 每种合法形的 1500 个变体：原样 / 换 1 到 3 字节 / 截断 / 追加 1 到 3 字节。
    let mut r = Rng(0x6E657444);
    for s in shapes() {
        let re = PARSERS[s.parser].1;
        let mut ok_n = 0usize;
        for _ in 0..1500 {
            let mut m = s.bytes.clone();
            match r.next() % 4 {
                0 => {}
                1 => {
                    for _ in 0..1 + r.next() % 3 {
                        let at = (r.next() as usize) % m.len();
                        m[at] = r.byte();
                    }
                }
                2 => {
                    let cut = (r.next() as usize) % (m.len() + 1);
                    m.truncate(cut);
                }
                _ => {
                    let n = 1 + r.next() % 3;
                    m.extend((0..n).map(|_| r.byte()));
                }
            }
            if canonical(&m, re, s.name) {
                ok_n += 1;
            }
        }
        // 原样占四分之一：收下数由此有下界；其余变体收下的必是规范形。
        assert!(ok_n >= 300, "{}：风暴不是空转（收 {}）", s.name, ok_n);
    }
    // 纯随机缓冲：只钉「零 panic + 收下即规范」。
    for _ in 0..8000 {
        let n = (r.next() % 49) as usize;
        let buf: Vec<u8> = (0..n).map(|_| r.byte()).collect();
        for (name, re) in PARSERS.iter() {
            canonical(&buf, *re, name);
        }
    }
}
