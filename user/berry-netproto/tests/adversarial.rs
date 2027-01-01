//! berry-netproto 对抗边界 host 测试（畸形报文巡检；2026-12-07 车道自主查漏）。
//!
//! `tests/net.rs` 钉的是「编得出就解得回 + 逐点拒面」。本文件把入帧当作敌意
//! 字节流，补穷举与属性这一层，期望值独立写（校验和用逐字节加权的另一种写法）：
//!
//! - **DNS 压缩指针的环**：`[label][指针→label]` 形——指针后向、label 前向又走回
//!   指针位，每一跳都满足「目标 < 当前位」，旧实现却永远转不出去（vnet 的收帧
//!   循环会卡死在一个这样的应答上）。**本文件对 DNS 解析器的每一次调用都走
//!   10 秒死线包装**（`parse_dns_bounded`）：回归了是红，不是把 CI 挂死——
//!   首版把风暴用例写成直调，撤掉修复后测试进程转了十一分钟不退，正是这个洞
//!   的现场。
//! - **截断**：每种合法 PDU 的每一个前缀长度只有完整时才收（ARP 按文档容忍尾随）。
//! - **单 bit 翻转**：IPv4 头、ICMP / UDP / TCP 整报文的每一个 bit 翻转都被校验和
//!   抓住（奇偶两种载荷长）。
//! - **长度权威与帽**：IPv4 total_len、UDP len、TCP data offset 与选项步进、DNS
//!   展开长与跳转次数的两侧。
//! - **属性风暴**：随机缓冲喂八个解析器零 panic；校验和修补后的头必收。

use berry_netproto::*;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const SRC: [u8; 4] = [10, 0, 2, 15];
const DST: [u8; 4] = [10, 0, 2, 2];
const MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
const ID: u16 = 0x1234;

// ---- 独立小工具 ----

/// 独立校验和：各段顺次逐字节加权（偶位进高半、奇位进低半）u64 累加后折叠取反。
fn naive_csum(pieces: &[&[u8]]) -> u16 {
    let mut acc: u64 = 0;
    let mut i = 0usize;
    for piece in pieces {
        for &b in *piece {
            acc += if i % 2 == 0 { (b as u64) << 8 } else { b as u64 };
            i += 1;
        }
    }
    while acc >> 16 != 0 {
        acc = (acc & 0xffff) + (acc >> 16);
    }
    !(acc as u16)
}

fn pseudo(proto: u8, len: usize) -> [u8; 12] {
    [
        SRC[0],
        SRC[1],
        SRC[2],
        SRC[3],
        DST[0],
        DST[1],
        DST[2],
        DST[3],
        0,
        proto,
        (len >> 8) as u8,
        len as u8,
    ]
}

fn payload(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 37 + 11) as u8).collect()
}

fn framed(ethertype: u16, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0xEE; ETH_HDR_SZ + body.len()];
    encode_eth(&mut out, &MAC, &MAC, ethertype).expect("夹具");
    out[ETH_HDR_SZ..].copy_from_slice(body);
    out
}

fn arp_msg() -> Vec<u8> {
    let mut out = vec![0xEE; ARP_LEN];
    encode_arp(&mut out, ARP_OPER_REPLY, &MAC, SRC, &MAC, DST).expect("夹具");
    out
}

fn ipv4_msg(proto: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0xEE; IPV4_HDR_SZ + body.len()];
    encode_ipv4(&mut out, 64, proto, SRC, DST, body).expect("夹具");
    out
}

fn icmp_msg(body: &[u8]) -> Vec<u8> {
    let mut out = vec![0xEE; ICMP_HDR_SZ + body.len()];
    encode_icmp_echo(&mut out, ICMP_TY_ECHO_REPLY, 7, 9, body).expect("夹具");
    out
}

fn udp_msg(body: &[u8]) -> Vec<u8> {
    let mut out = vec![0xEE; UDP_HDR_SZ + body.len()];
    encode_udp(&mut out, SRC, DST, 53, 40_000, body).expect("夹具");
    out
}

fn tcp_syn_msg(body: &[u8]) -> Vec<u8> {
    let mut out = vec![0xEE; 64 + body.len()];
    let n = encode_tcp(
        &mut out,
        SRC,
        DST,
        80,
        50_000,
        1,
        0,
        TcpFlags { syn: true, fin: false, rst: false, ack: false },
        65535,
        Some(1460),
        body,
    )
    .expect("夹具");
    out.truncate(n);
    out
}

/// 手搓 IPv4 头（字段任填；校验和按独立算法算出后写入，或由调用方覆写）+ 载荷。
fn ip_hand(ver_ihl: u8, total: u16, id: u16, flags_frag: u16, ttl: u8, proto: u8, csum: Option<u16>, body: &[u8]) -> Vec<u8> {
    let mut m = vec![0u8; IPV4_HDR_SZ + body.len()];
    m[0] = ver_ihl;
    m[2..4].copy_from_slice(&total.to_be_bytes());
    m[4..6].copy_from_slice(&id.to_be_bytes());
    m[6..8].copy_from_slice(&flags_frag.to_be_bytes());
    m[8] = ttl;
    m[9] = proto;
    m[12..16].copy_from_slice(&SRC);
    m[16..20].copy_from_slice(&DST);
    let c = naive_csum(&[&m[..IPV4_HDR_SZ]]);
    m[10..12].copy_from_slice(&csum.unwrap_or(c).to_be_bytes());
    m[IPV4_HDR_SZ..].copy_from_slice(body);
    m
}

/// 手搓 UDP 报文：校验和覆盖前 `min(len, 全长)` 字节（len 之外的按文档当链路
/// padding 不进校验）；算得 0 发 0xFFFF；或由调用方覆写。
fn udp_hand(len: u16, csum: Option<u16>, body: &[u8]) -> Vec<u8> {
    let mut m = vec![0u8; UDP_HDR_SZ + body.len()];
    m[0..2].copy_from_slice(&53u16.to_be_bytes());
    m[2..4].copy_from_slice(&40_000u16.to_be_bytes());
    m[4..6].copy_from_slice(&len.to_be_bytes());
    m[UDP_HDR_SZ..].copy_from_slice(body);
    let covered = (len as usize).min(m.len());
    let c = naive_csum(&[&pseudo(IP_PROTO_UDP, covered), &m[..covered]]);
    let wire = if c == 0 { 0xFFFF } else { c };
    m[6..8].copy_from_slice(&csum.unwrap_or(wire).to_be_bytes());
    m
}

/// 手搓 TCP 段：data offset、flags 字节、选项区 + 载荷任填，校验和独立算出。
fn tcp_hand(offset: usize, flags: u8, body: &[u8]) -> Vec<u8> {
    let mut m = vec![0u8; TCP_HDR_SZ + body.len()];
    m[0..2].copy_from_slice(&80u16.to_be_bytes());
    m[2..4].copy_from_slice(&50_000u16.to_be_bytes());
    m[4..8].copy_from_slice(&1u32.to_be_bytes());
    m[8..12].copy_from_slice(&0u32.to_be_bytes());
    m[12] = (((offset / 4) << 4) & 0xFF) as u8;
    m[13] = flags;
    m[14..16].copy_from_slice(&1234u16.to_be_bytes());
    m[TCP_HDR_SZ..].copy_from_slice(body);
    fix_tcp_csum(&mut m);
    m
}

/// 把段的校验和字段清零后按独立算法重算写回（改过头 / 选项字节之后用）。
fn fix_tcp_csum(seg: &mut [u8]) {
    seg[16] = 0;
    seg[17] = 0;
    let c = naive_csum(&[&pseudo(IP_PROTO_TCP, seg.len()), seg]);
    let wire = if c == 0 { 0xFFFF } else { c };
    seg[16..18].copy_from_slice(&wire.to_be_bytes());
}

// ---- DNS 夹具 ----

fn dns_query(name: &str) -> Vec<u8> {
    let mut out = vec![0xEE; 1024];
    let n = encode_dns_query_a(&mut out, ID, name).expect("夹具名合法");
    out.truncate(n);
    out
}

/// 把查询翻成应答：flags = QR+RD+RA，ANCOUNT 置数， answers 续在 question 之后。
fn to_reply(q: &[u8], ancount: u16, answers: &[u8]) -> Vec<u8> {
    let mut r = q.to_vec();
    r[2] = 0x81;
    r[3] = 0x80;
    r[6..8].copy_from_slice(&ancount.to_be_bytes());
    r.extend_from_slice(answers);
    r
}

/// A 记录尾：type A / class IN / ttl 60 / rdlen 4。
const A_TAIL: [u8; 10] = [0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3C, 0x00, 0x04];

fn a_record(name: &[u8], addr: [u8; 4]) -> Vec<u8> {
    let mut v = name.to_vec();
    v.extend_from_slice(&A_TAIL);
    v.extend_from_slice(&addr);
    v
}

fn ptr_to(target: usize) -> [u8; 2] {
    [0xC0 | (target >> 8) as u8, (target & 0xFF) as u8]
}

fn flat_name(labels: &[usize]) -> Vec<u8> {
    let mut v = Vec::new();
    for (i, &n) in labels.iter().enumerate() {
        v.push(n as u8);
        v.extend(std::iter::repeat(b'a' + i as u8).take(n));
    }
    v.push(0);
    v
}

/// 带 10 秒死线的 DNS 解析：外层 `None` = 卡死（回归即红，不挂 CI）。
fn parse_dns_bounded(buf: &[u8], id: u16) -> Option<Option<[u8; 4]>> {
    parse_dns_bounded_in(buf, id, Duration::from_secs(10))
}

/// 同上，死线可调——风暴用例取短档（回归时每个转圈的输入只赔两秒）。
fn parse_dns_bounded_in(buf: &[u8], id: u16, deadline: Duration) -> Option<Option<[u8; 4]>> {
    let (tx, rx) = mpsc::channel();
    let b = buf.to_vec();
    thread::spawn(move || {
        let _ = tx.send(parse_dns_a_reply(&b, id));
    });
    rx.recv_timeout(deadline).ok()
}

/// 死线内收下（给 fn 指针表用）。
fn dns_ok(b: &[u8]) -> bool {
    matches!(parse_dns_bounded_in(b, ID, Duration::from_secs(2)), Some(Some(_)))
}

// ─── 1. 压缩指针的环 ───

#[test]
fn dns_pointer_label_cycles_terminate_in_none() {
    // (a) question 名里的环：[len=1]['a'][指针→12]。
    let mut q_cycle = vec![0x12, 0x34, 0x81, 0x80, 0x00, 0x01, 0x00, 0x01, 0, 0, 0, 0];
    q_cycle.extend_from_slice(&[0x01, b'a', 0xC0, 0x0C]);
    q_cycle.extend_from_slice(&a_record(&ptr_to(0x0C), [1, 2, 3, 4]));
    assert_eq!(parse_dns_bounded(&q_cycle, ID), Some(None), "question 名的环");

    // (b) answer 名里的环：label 占两字节、指针指回 label。
    let q = dns_query("a"); // question 占 12..19
    let mut cyc = vec![0x01, b'a', 0xC0, 0x13]; // 19: len 1；21: 指针 → 19
    cyc.extend_from_slice(&A_TAIL);
    cyc.extend_from_slice(&[5, 6, 7, 8]);
    let r = to_reply(&q, 1, &cyc);
    assert_eq!(parse_dns_bounded(&r, ID), Some(None), "answer 名的环");

    // (c) 更长的 label 再转回；两个指针加一个 label 的三角。
    let mut long = vec![0x03, b'x', b'y', b'z', 0xC0, 0x13]; // 19: len 3；23: 指针 → 19
    long.extend_from_slice(&A_TAIL);
    let r = to_reply(&q, 1, &long);
    assert_eq!(parse_dns_bounded(&r, ID), Some(None), "长 label 的环");
    let mut tri = Vec::new(); // 19 → 21；21: label；23 → 19
    tri.extend_from_slice(&ptr_to(21));
    tri.extend_from_slice(&[0x01, b'q']);
    tri.extend_from_slice(&ptr_to(19));
    tri.extend_from_slice(&A_TAIL);
    let r = to_reply(&q, 1, &tri);
    assert_eq!(parse_dns_bounded(&r, ID), Some(None), "指针-label-指针的环");

    // 对照臂：answer 名 = 指回 question 名的指针（合法压缩）照收。
    let r = to_reply(&q, 1, &a_record(&ptr_to(12), [9, 9, 9, 9]));
    assert_eq!(parse_dns_bounded(&r, ID), Some(Some([9, 9, 9, 9])));
}

#[test]
fn dns_pointer_chain_cap_is_32_jumps() {
    // answer1（CNAME）的 rdata 里铺 n 个两字节指针槽，槽 i 指向槽 i−1、槽 0 指向
    // question 名；answer2 的名 = 指向最后一个槽。走完 answer2 的名共 n + 1 跳。
    let build = |n: usize| -> Vec<u8> {
        let q = dns_query("a");
        let mut ans1 = vec![0x01, b'x', 0x00, 0x00, 0x05, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3C];
        ans1.extend_from_slice(&((2 * n) as u16).to_be_bytes()); // rdlen
        let base = 19 + ans1.len();
        for i in 0..n {
            let target = if i == 0 { 12 } else { base + 2 * (i - 1) };
            ans1.extend_from_slice(&ptr_to(target));
        }
        let mut answers = ans1;
        answers.extend_from_slice(&ptr_to(base + 2 * (n - 1)));
        answers.extend_from_slice(&A_TAIL);
        answers.extend_from_slice(&[1, 2, 3, 4]);
        to_reply(&q, 2, &answers)
    };
    assert_eq!(parse_dns_bounded(&build(31), ID), Some(Some([1, 2, 3, 4])), "32 跳恰在帽内");
    assert_eq!(parse_dns_bounded(&build(30), ID), Some(Some([1, 2, 3, 4])), "31 跳");
    assert_eq!(parse_dns_bounded(&build(32), ID), Some(None), "33 跳越帽");
    assert_eq!(parse_dns_bounded(&build(200), ID), Some(None), "长链");
}

#[test]
fn dns_expanded_name_cap_is_255_octets() {
    let q = dns_query("a");
    let expect = |labels: &[usize]| -> Option<Option<[u8; 4]>> {
        let mut ans = flat_name(labels);
        ans.extend_from_slice(&A_TAIL);
        ans.extend_from_slice(&[1, 2, 3, 4]);
        parse_dns_bounded(&to_reply(&q, 1, &ans), ID)
    };
    // 各 label 的长度前缀与本体合计 254：加根终结符恰 255，收。
    assert_eq!(expect(&[63, 63, 63, 61]), Some(Some([1, 2, 3, 4])));
    assert_eq!(expect(&[63, 63, 63, 62]), Some(None), "合计 255 + 根 = 256：越帽");
    assert_eq!(expect(&[63, 63, 63, 63]), Some(None));
    assert_eq!(expect(&[63, 63, 63, 63, 63]), Some(None));
    // 单个 64 字节的「label」：长度字节 0x40 落在指针 / 保留位形里，拒。
    assert_eq!(expect(&[64]), Some(None));
    // 本 crate 能编出的最长名（三 63 加一 60）进 question，指针回指：收。
    let longest = ["x".repeat(63), "y".repeat(63), "z".repeat(63), "w".repeat(60)].join(".");
    let q = dns_query(&longest);
    let r = to_reply(&q, 1, &a_record(&ptr_to(12), [4, 3, 2, 1]));
    assert_eq!(parse_dns_bounded(&r, ID), Some(Some([4, 3, 2, 1])));
}

#[test]
fn dns_negative_reply_handles_nxdomain_tc_empty_and_non_a_only() {
    let q = dns_query("a.example");
    // 1) Valid A reply -> NOT negative.
    let valid_a = to_reply(&q, 1, &a_record(&ptr_to(12), [10, 0, 2, 2]));
    assert!(!berry_netproto::is_dns_negative_reply(&valid_a, ID));
    // 2) NXDOMAIN (rcode=3, ancount=0) -> negative.
    let mut nx = to_reply(&q, 0, &[]);
    nx[3] = (nx[3] & 0xF0) | 3;
    assert!(berry_netproto::is_dns_negative_reply(&nx, ID));
    assert!(!berry_netproto::is_dns_negative_reply(&nx, ID ^ 1)); // wrong ID ignored
    // 3) Truncated TC=1 (rcode=0, ancount=1) -> fast-fail negative.
    let mut tc = valid_a.clone();
    tc[2] |= 0x02;
    assert!(berry_netproto::is_dns_negative_reply(&tc, ID));
    // 4) NOERROR + ANCOUNT=0 -> negative.
    let empty = to_reply(&q, 0, &[]);
    assert!(berry_netproto::is_dns_negative_reply(&empty, ID));
    // 5) NOERROR + ANCOUNT=1 but CNAME-only (type=5, non-A) -> negative.
    let mut cname_rr = ptr_to(12).to_vec();
    cname_rr.extend_from_slice(&[0, 5, 0, 1, 0, 0, 0, 60, 0, 2, 0xC0, 12]);
    let cname_only = to_reply(&q, 1, &cname_rr);
    assert_eq!(parse_dns_a_reply(&cname_only, ID), None);
    assert!(berry_netproto::is_dns_negative_reply(&cname_only, ID));
    // 6) Short / malformed packet -> ignored (false).
    assert!(!berry_netproto::is_dns_negative_reply(&nx[..8], ID));
}

// ─── 2. 截断与单 bit 翻转 ───

#[test]
fn every_prefix_of_a_valid_pdu_is_rejected_below_its_own_length_authority() {
    type Parse = fn(&[u8]) -> bool;
    let padded = {
        let mut v = ipv4_msg(IP_PROTO_ICMP, &icmp_msg(&payload(8)));
        v.extend_from_slice(&[0xEE; 6]); // 以太网最小帧 padding
        v
    };
    // (说明, 缓冲, 最小可收前缀长, 收下判定)——恰在「长度权威」处翻面：
    // 之前每个前缀都拒，之后（含链路 padding）都收。
    let cases: [(&str, Vec<u8>, usize, Parse); 7] = [
        ("eth+arp", framed(ET_ARP, &arp_msg()), ETH_HDR_SZ + ARP_LEN, |b| {
            parse_eth(b).and_then(|e| parse_arp(e.payload)).is_some()
        }),
        ("eth+ip+icmp", framed(ET_IPV4, &ipv4_msg(IP_PROTO_ICMP, &icmp_msg(&payload(37)))), 14 + 20 + 8 + 37, |b| {
            parse_eth(b).and_then(|e| parse_ipv4(e.payload)).and_then(|i| parse_icmp_echo(i.payload)).is_some()
        }),
        ("eth+ip+udp", framed(ET_IPV4, &ipv4_msg(IP_PROTO_UDP, &udp_msg(&payload(36)))), 14 + 20 + 8 + 36, |b| {
            parse_eth(b).and_then(|e| parse_ipv4(e.payload)).and_then(|i| parse_udp(i.payload, i.src, i.dst)).is_some()
        }),
        ("eth+ip+tcp", framed(ET_IPV4, &ipv4_msg(IP_PROTO_TCP, &tcp_syn_msg(&payload(20)))), 14 + 20 + 24 + 20, |b| {
            parse_eth(b).and_then(|e| parse_ipv4(e.payload)).and_then(|i| parse_tcp(i.payload, i.src, i.dst)).is_some()
        }),
        ("ip+icmp，尾随 6B padding", padded, 20 + 8 + 8, |b| {
            parse_ipv4(b).and_then(|i| parse_icmp_echo(i.payload)).is_some()
        }),
        ("arp", arp_msg(), ARP_LEN, |b| parse_arp(b).is_some()),
        ("dns 应答", to_reply(&dns_query("a.berryos.dev"), 1, &a_record(&ptr_to(12), [127, 0, 0, 1])), 31 + 16, dns_ok),
    ];
    for (name, buf, min_ok, f) in cases {
        let n = buf.len();
        assert!(n >= min_ok, "{name}：夹具长度");
        for cut in 0..=n {
            assert_eq!(f(&buf[..cut]), cut >= min_ok, "{name}：前缀 {cut}/{n}");
        }
        for extra in [1usize, 18, 200] {
            let mut t = buf.clone();
            t.extend(std::iter::repeat(0xEE).take(extra));
            assert!(f(&t), "{name}：尾随 {extra}B 是链路 padding，照收");
        }
    }
}

#[test]
fn every_single_bit_flip_inside_a_checksummed_region_is_detected() {
    for len in [36usize, 37] {
        let body = payload(len);
        // IPv4：头 20B 的每个 bit（载荷不在头校验和里）。
        let ip = ipv4_msg(IP_PROTO_ICMP, &body);
        for p in 0..IPV4_HDR_SZ {
            for bit in 0..8 {
                let mut m = ip.clone();
                m[p] ^= 1 << bit;
                assert!(parse_ipv4(&m).is_none(), "ip 头偏移 {p} bit {bit}");
            }
        }
        // ICMP / UDP / TCP：整报文的每个 bit。
        let icmp = icmp_msg(&body);
        for p in 0..icmp.len() {
            for bit in 0..8 {
                let mut m = icmp.clone();
                m[p] ^= 1 << bit;
                assert!(parse_icmp_echo(&m).is_none(), "icmp 偏移 {p} bit {bit} len {len}");
            }
        }
        let udp = udp_msg(&body);
        let ucsum = u16::from_be_bytes([udp[6], udp[7]]);
        assert_ne!(ucsum, 0, "夹具的 UDP 校验和不应恰为 0");
        assert_ne!(ucsum.count_ones(), 1, "也不应是 2 的幂（翻掉那一位就成 0 = 未算）");
        for p in 0..udp.len() {
            for bit in 0..8 {
                let mut m = udp.clone();
                m[p] ^= 1 << bit;
                assert!(parse_udp(&m, SRC, DST).is_none(), "udp 偏移 {p} bit {bit} len {len}");
            }
        }
        let tcp = tcp_syn_msg(&body);
        for p in 0..tcp.len() {
            for bit in 0..8 {
                let mut m = tcp.clone();
                m[p] ^= 1 << bit;
                assert!(parse_tcp(&m, SRC, DST).is_none(), "tcp 偏移 {p} bit {bit} len {len}");
            }
        }
        // 伪头参与：原样报文换源 / 目的地址同样必拒。
        assert!(parse_tcp(&tcp, [SRC[0] ^ 1, SRC[1], SRC[2], SRC[3]], DST).is_none());
        assert!(parse_udp(&udp, SRC, [DST[0], DST[1], DST[2], DST[3] ^ 0x80]).is_none());
    }
}

// ─── 3. 长度权威与帽 ───

#[test]
fn ipv4_boundary_table() {
    use IP_PROTO_TCP as P;
    let one = [0xABu8];
    let cases: Vec<(&str, Vec<u8>, Option<usize>)> = vec![
        ("恰 20B 无载荷", ip_hand(0x45, 20, 0, 0, 64, P, None, &[]), Some(0)),
        ("total 19", ip_hand(0x45, 19, 0, 0, 64, P, None, &[]), None),
        ("total 0", ip_hand(0x45, 0, 0, 0, 64, P, None, &[]), None),
        ("total 21 + 1B 载荷", ip_hand(0x45, 21, 0, 0, 64, P, None, &one), Some(1)),
        ("total 22 只给 1B", ip_hand(0x45, 22, 0, 0, 64, P, None, &one), None),
        ("total 20 尾随 1B padding", ip_hand(0x45, 20, 0, 0, 64, P, None, &one), Some(0)),
        ("total 65535 只给 21B", ip_hand(0x45, u16::MAX, 0, 0, 64, P, None, &one), None),
        ("IHL 4", ip_hand(0x44, 20, 0, 0, 64, P, None, &[]), None),
        ("IHL 6（带选项）", ip_hand(0x46, 20, 0, 0, 64, P, None, &[]), None),
        ("IHL 15", ip_hand(0x4F, 20, 0, 0, 64, P, None, &[]), None),
        ("version 6", ip_hand(0x65, 20, 0, 0, 64, P, None, &[]), None),
        ("version 0", ip_hand(0x05, 20, 0, 0, 64, P, None, &[]), None),
        ("DF 置位", ip_hand(0x45, 20, u16::MAX, 0x4000, 64, P, None, &[]), Some(0)),
        ("MF 置位", ip_hand(0x45, 20, 0, 0x2000, 64, P, None, &[]), None),
        ("片偏移 1 单位", ip_hand(0x45, 20, 0, 0x0001, 64, P, None, &[]), None),
        ("片偏移 8 单位", ip_hand(0x45, 20, 0, 0x0080, 64, P, None, &[]), None),
        ("ttl 0", ip_hand(0x45, 20, 0, 0, 0, P, None, &[]), None),
        ("ttl 1", ip_hand(0x45, 20, 0, 0, 1, P, None, &[]), Some(0)),
        ("ttl 255", ip_hand(0x45, 20, 0, 0, 255, P, None, &[]), Some(0)),
        ("校验和字段留 0", ip_hand(0x45, 20, 0, 0, 64, P, Some(0), &[]), None),
        ("校验和翻一位", {
            let mut m = ip_hand(0x45, 20, 0, 0, 64, P, None, &[]);
            m[10] ^= 0x40;
            m
        }, None),
        ("0 字节输入", vec![], None),
        ("19 字节输入", ip_hand(0x45, 20, 0, 0, 64, P, None, &[])[..19].to_vec(), None),
    ];
    for (name, buf, want) in cases {
        assert_eq!(parse_ipv4(&buf).map(|i| i.payload.len()), want, "{name}");
    }
}

#[test]
fn ipv4_header_checksum_zero_is_a_legal_checksum() {
    // IPv4 头校验和没有 UDP/TCP 那条「0 = 未算」的保留：正确值恰为 0x0000 的头必收。
    let mut zero_ids = Vec::new();
    for id in 0..=u16::MAX {
        if ip_hand(0x45, 20, id, 0, 64, IP_PROTO_TCP, None, &[])[10..12] == [0, 0] {
            zero_ids.push(id);
        }
    }
    assert!(!zero_ids.is_empty(), "必有一个 id 让头的正确校验和为 0");
    for id in &zero_ids {
        assert!(parse_ipv4(&ip_hand(0x45, 20, *id, 0, 64, IP_PROTO_TCP, None, &[])).is_some());
    }
    let id = zero_ids[0];
    assert!(parse_ipv4(&ip_hand(0x45, 20, id.wrapping_add(1), 0, 64, IP_PROTO_TCP, None, &[])).is_some(), "差 1 的 id 另有非零校验和");
    assert!(parse_ipv4(&ip_hand(0x45, 20, id.wrapping_add(1), 0, 64, IP_PROTO_TCP, Some(0), &[])).is_none());
}

#[test]
fn udp_boundary_table() {
    let body = payload(5);
    let cases: Vec<(&str, Vec<u8>, Option<usize>)> = vec![
        ("len 0", udp_hand(0, None, &body), None),
        ("len 7", udp_hand(7, None, &body), None),
        ("len 8 载荷全算 padding", udp_hand(8, None, &body), Some(0)),
        ("len 9", udp_hand(9, None, &body), Some(1)),
        ("len = 全长", udp_hand(13, None, &body), Some(5)),
        ("len = 全长 + 1", udp_hand(14, None, &body), None),
        ("len = 65535", udp_hand(u16::MAX, None, &body), None),
        ("校验和翻一位", udp_hand(13, Some(0x0001), &body), None),
        ("校验和字段 0 = 未算（放行不校）", udp_hand(13, Some(0), &[0xEE; 5]), Some(5)),
        ("0 字节输入", vec![], None),
        ("7 字节输入", udp_hand(8, None, &[])[..7].to_vec(), None),
    ];
    for (name, buf, want) in cases {
        assert_eq!(parse_udp(&buf, SRC, DST).map(|u| u.payload.len()), want, "{name}");
    }
    // 收下时载荷恰是 len 之内的字节，padding 一个都不进。
    let m = udp_hand(9, None, &body);
    assert_eq!(parse_udp(&m, SRC, DST).map(|u| u.payload.to_vec()), Some(vec![body[0]]));
    // 伪头参与：源 / 目的任换一个字节必拒。
    assert!(parse_udp(&udp_hand(13, None, &body), [SRC[0], SRC[1], SRC[2] ^ 1, SRC[3]], DST).is_none());
}

#[test]
fn udp_computed_zero_checksum_travels_as_0xffff() {
    let mut hit = None;
    for w in 0..=u16::MAX {
        let m = udp_hand(10, None, &w.to_be_bytes());
        if m[6..8] == [0xFF, 0xFF] {
            hit = Some(w);
            break;
        }
    }
    let w = hit.expect("必有一个 16 位载荷使算得的校验和为 0");
    // 编码器同口径：同载荷编出来也是 0xFFFF，解析侧复核照过。
    let mut out = vec![0xEE; 10];
    encode_udp(&mut out, SRC, DST, 53, 40_000, &w.to_be_bytes()).expect("夹具");
    assert_eq!(&out[6..8], &[0xFF, 0xFF]);
    assert_eq!(parse_udp(&out, SRC, DST).map(|u| u.csum), Some(0xFFFF));
    // 线路上的 0x0000 是「未算」，不是 0xFFFF 的替身：两者在线路上不同义。
    let zero = udp_hand(10, Some(0), &w.to_be_bytes());
    assert_eq!(parse_udp(&zero, SRC, DST).map(|u| u.csum), Some(0));
}

#[test]
fn tcp_option_walk_table() {
    const M: u8 = TCP_OPT_MSS;
    // (说明, 选项区, 期望 mss；None = 整段拒)
    let cases: Vec<(&str, Vec<u8>, Option<Option<u16>>)> = vec![
        ("MSS", vec![M, 4, 0x05, 0xB4], Some(Some(0x05B4))),
        ("NOP×3 + EOL", vec![1, 1, 1, 0], Some(None)),
        ("EOL 开头其后当 padding", vec![0, M, 4, 5], Some(None)),
        ("MSS 值 0 忽略", vec![M, 4, 0, 0], Some(None)),
        ("选项头落在选项区末字节", vec![1, 1, 1, M], None),
        ("MSS len 3 当普通选项", vec![M, 3, 0, 0], Some(None)),
        ("未知选项 len 3 + 垫", vec![3, 3, 0, 0], Some(None)),
        ("len 0", vec![4, 0, 0, 0], None),
        ("len 1", vec![4, 1, 0, 0], None),
        ("len 越过 data offset", vec![3, 5, 0, 0], None),
        ("NOP 后接 MSS 头但值落在载荷", vec![1, M, 4, 5], None),
        ("未知选项 len 4", vec![7, 4, 0xEE, 0xEE], Some(None)),
        ("未知 len 2 再 EOL", vec![0xFF, 2, 0, 0], Some(None)),
        ("两个 MSS 取首个", vec![M, 4, 5, 0xB4, M, 4, 4, 0], Some(Some(0x05B4))),
        ("首个 MSS 值 0 取次个", vec![M, 4, 0, 0, M, 4, 4, 0], Some(Some(0x0400))),
        ("NOP×4 + MSS", vec![1, 1, 1, 1, M, 4, 5, 0xB4], Some(Some(0x05B4))),
        ("MSS len 6 当普通选项", vec![M, 6, 0, 0, 0, 0, 0, 0], Some(None)),
        ("未知 len 6 再 EOL", vec![3, 6, 1, 1, 1, 1, 0, 0], Some(None)),
        ("未知 len 7 再 NOP", vec![3, 7, 0, 0, 0, 0, 0, 1], Some(None)),
        ("未知 len 8 恰填满", vec![3, 8, 0, 0, 0, 0, 0, 0], Some(None)),
        ("未知 len 9 越界", vec![3, 9, 0, 0, 0, 0, 0, 0], None),
    ];
    let body = payload(5);
    for (name, opts, want) in cases {
        let mut b = opts.clone();
        b.extend_from_slice(&body);
        let seg = tcp_hand(TCP_HDR_SZ + opts.len(), 0x12, &b); // SYN|ACK
        let got = parse_tcp(&seg, SRC, DST).map(|t| (t.mss, t.payload.to_vec()));
        match want {
            None => assert_eq!(got, None, "{name}"),
            Some(mss) => assert_eq!(got, Some((mss, body.clone())), "{name}"),
        }
        // 同一选项区不带载荷：结论不变（选项头不得伸进不存在的载荷）。
        let bare = tcp_hand(TCP_HDR_SZ + opts.len(), 0x12, &opts);
        assert_eq!(parse_tcp(&bare, SRC, DST).map(|t| (t.mss, t.payload.len())), match want {
            None => None,
            Some(mss) => Some((mss, 0)),
        }, "{name}（无载荷）");
    }
    // data offset 两侧：19（< 20）、20（无选项）、24、60（15 × 4，恰帽）、61（× 4 = 64 > 段长）。
    assert!(parse_tcp(&tcp_hand(16, 0x10, &[]), SRC, DST).is_none(), "offset 16");
    assert!(parse_tcp(&tcp_hand(20, 0x10, &[]), SRC, DST).is_some());
    assert!(parse_tcp(&tcp_hand(24, 0x10, &[0; 4]), SRC, DST).is_some());
    assert!(parse_tcp(&tcp_hand(60, 0x10, &[0; 40]), SRC, DST).is_some(), "offset 60 恰是 4 位可表上限");
    assert!(parse_tcp(&tcp_hand(64, 0x10, &[0; 40]), SRC, DST).is_none(), "offset 64：高 4 位溢成 0");
    assert!(parse_tcp(&tcp_hand(24, 0x10, &[0; 3]), SRC, DST).is_none(), "offset 越过段长");
    // 保留位：byte12 低 4 位任一、byte13 高 2 位（ECE / CWR）任一 → 拒。
    for bit in 0..4 {
        let mut seg = tcp_hand(20, 0x10, &[]);
        seg[12] |= 1 << bit;
        fix_tcp_csum(&mut seg);
        assert!(parse_tcp(&seg, SRC, DST).is_none(), "byte12 bit {bit}");
    }
    for bit in 6..8 {
        let mut seg = tcp_hand(20, 0x10, &[]);
        seg[13] |= 1 << bit;
        fix_tcp_csum(&mut seg);
        assert!(parse_tcp(&seg, SRC, DST).is_none(), "byte13 bit {bit}");
    }
    // 段长越过 u16（IP 面到不了）：防御性界检先行，不去做六万五千字的校验和。
    assert!(parse_tcp(&vec![0u8; u16::MAX as usize + 1], SRC, DST).is_none());
    assert!(parse_tcp(&vec![0u8; 19], SRC, DST).is_none());
    assert!(parse_tcp(&[], SRC, DST).is_none());
}

#[test]
fn arp_and_eth_boundary_tables() {
    let good = arp_msg();
    assert!(parse_arp(&good).is_some());
    assert!(parse_arp(&good[..ARP_LEN - 1]).is_none());
    for extra in [1usize, 32] {
        let mut t = good.clone();
        t.extend(std::iter::repeat(0).take(extra));
        assert_eq!(parse_arp(&t), parse_arp(&good), "尾随 {extra}B 容忍");
    }
    for (name, at, val) in [
        ("htype", 0usize, 2u8),
        ("ptype 低位", 3, 0x06),
        ("hlen", 4, 8),
        ("plen", 5, 6),
        ("oper 高位（0x0101）", 6, 1),
        ("oper 低位（3）", 7, 3),
        ("oper 低位（0）", 7, 0),
        ("oper 低位（0xFF）", 7, 0xFF),
    ] {
        let mut m = good.clone();
        m[at] = val;
        assert!(parse_arp(&m).is_none(), "{name}");
    }
    for oper in [ARP_OPER_REQ, ARP_OPER_REPLY] {
        let mut out = vec![0xEE; ARP_LEN];
        encode_arp(&mut out, oper, &MAC, SRC, &MAC, DST).expect("夹具");
        assert_eq!(parse_arp(&out).map(|a| a.oper), Some(oper));
    }
    // 以太网头：13B 拒；ethertype 只认 ARP / IPv4。
    let f = framed(ET_IPV4, &[]);
    assert!(parse_eth(&f).is_some());
    assert!(parse_eth(&f[..ETH_HDR_SZ - 1]).is_none());
    assert!(parse_eth(&f[..ETH_HDR_SZ]).is_some(), "零载荷帧合法");
    for et in [0x86DDu16, 0x8100, 0x0800 + 1, 0x0000, 0xFFFF] {
        let mut m = f.clone();
        m[12..14].copy_from_slice(&et.to_be_bytes());
        assert!(parse_eth(&m).is_none(), "ethertype {et:#06x}");
    }
    for et in [ET_ARP, ET_IPV4] {
        let mut out = vec![0xEE; ETH_HDR_SZ];
        encode_eth(&mut out, &MAC, &MAC, et).expect("夹具");
        assert_eq!(parse_eth(&out).map(|e| e.ethertype), Some(et));
    }
    assert!(encode_eth(&mut [0xEE; ETH_HDR_SZ - 1], &MAC, &MAC, ET_IPV4).is_none());
    assert!(encode_arp(&mut [0xEE; ARP_LEN - 1], ARP_OPER_REQ, &MAC, SRC, &MAC, DST).is_none());
}

// ─── 4. 属性风暴 ───

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 敌意字节：偏置到「边界值」（0 / 1 / 0x7F / 0x80 / 0xFE / 0xFF / 0xC0 / 指针形）。
    fn byte(&mut self) -> u8 {
        match self.next() % 4 {
            0 => 0,
            1 => 0xFF,
            2 => [1u8, 0x7F, 0x80, 0xC0, 0xFE, 0x3F, 0x40, 0x10][self.next() as usize % 8],
            _ => self.next() as u8,
        }
    }

    fn buf(&mut self, max: usize) -> Vec<u8> {
        let n = (self.next() % (max as u64 + 1)) as usize;
        (0..n).map(|_| self.byte()).collect()
    }
}

#[test]
fn random_buffers_never_panic_across_all_parsers() {
    // 敌意字节流，每四件里挑一件给一个解析器的「结构提示」（以太网 ethertype、
    // ARP 四前件、规范 IPv4 头），让风暴真的走进各解析器的深处——其余照旧纯随机。
    let mut r = Rng(0x6E65_7450);
    let (mut eth_ok, mut arp_ok, mut ip_ok) = (0usize, 0usize, 0usize);
    for step in 0..30_000 {
        let mut b = r.buf(200);
        match r.next() % 4 {
            1 if b.len() >= ETH_HDR_SZ => b[12..14].copy_from_slice(&ET_IPV4.to_be_bytes()),
            2 if b.len() >= ARP_LEN => b[..8].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 1]),
            3 if b.len() >= IPV4_HDR_SZ => {
                let n = b.len() as u16;
                b[0] = 0x45;
                b[2..4].copy_from_slice(&n.to_be_bytes());
                b[6..8].copy_from_slice(&[0, 0]);
                b[8] = 64;
                b[10..12].copy_from_slice(&[0, 0]);
                let c = naive_csum(&[&b[..IPV4_HDR_SZ]]);
                b[10..12].copy_from_slice(&c.to_be_bytes());
            }
            _ => {}
        }
        eth_ok += parse_eth(&b).is_some() as usize;
        arp_ok += parse_arp(&b).is_some() as usize;
        ip_ok += parse_ipv4(&b).is_some() as usize;
        let _ = parse_icmp_echo(&b);
        let _ = parse_udp(&b, SRC, DST);
        let _ = parse_tcp(&b, SRC, DST);
        // 随机缓冲恰好排出指针-label 环的概率极低——这条主要钉「零 panic」；
        // 环的定点用例在 dns_pointer_label_cycles_terminate_in_none。每四件喂一次
        // DNS（走死线包装，线程开销所限）。
        if step % 4 == 0 {
            let _ = parse_dns_bounded_in(&b, ID, Duration::from_secs(2));
        }
    }
    assert!(eth_ok > 3000 && arp_ok > 1000 && ip_ok > 3000, "风暴不是空转：eth {eth_ok} arp {arp_ok} ip {ip_ok}");
}

#[test]
fn mutated_valid_pdus_decide_consistently() {
    // 合法件 + 1 到 6 处突变：无校验和的面（以太网头、ARP、DNS 头部标志位与
    // 记录体）要有成规模的收下；带整报文校验和的面（ICMP / UDP / TCP）几乎必拒。
    type Parse = fn(&[u8]) -> bool;
    let q = dns_query("a.berryos.dev");
    let cases: [(&str, Vec<u8>, usize, Parse); 7] = [
        ("eth", framed(ET_IPV4, &ipv4_msg(IP_PROTO_TCP, &tcp_syn_msg(&payload(30)))), 200, |b| parse_eth(b).is_some()),
        ("arp", arp_msg(), 100, |b| parse_arp(b).is_some()),
        ("ipv4", ipv4_msg(IP_PROTO_TCP, &tcp_syn_msg(&payload(30))), 100, |b| parse_ipv4(b).is_some()),
        ("icmp", icmp_msg(&payload(30)), 0, |b| parse_icmp_echo(b).is_some()),
        ("udp", udp_msg(&payload(30)), 0, |b| parse_udp(b, SRC, DST).is_some()),
        ("tcp", tcp_syn_msg(&payload(30)), 0, |b| parse_tcp(b, SRC, DST).is_some()),
        ("dns", to_reply(&q, 1, &a_record(&ptr_to(12), [127, 0, 0, 1])), 100, dns_ok),
    ];
    let mut r = Rng(0x4D55_7450);
    for (name, base, floor, f) in cases {
        let mut ok_n = 0usize;
        for _ in 0..3000 {
            let mut m = base.clone();
            for _ in 0..1 + r.next() % 6 {
                let at = (r.next() as usize) % m.len();
                m[at] = r.byte();
            }
            ok_n += f(&m) as usize;
        }
        assert!(ok_n >= floor, "{name}：突变后收下 {ok_n}（下限 {floor}）");
        if floor == 0 {
            assert!(ok_n <= 60, "{name}：带校验和的面突变后仍收 {ok_n}——超过了多位互抵的偶发量");
        }
    }
}

#[test]
fn repaired_headers_are_always_accepted_with_exact_length_authority() {
    let mut r = Rng(0xACE1_ACE1);
    let (mut n_ip, mut n_udp, mut n_tcp) = (0usize, 0usize, 0usize);
    for _ in 0..4000 {
        let body = r.buf(120);
        // IPv4：规范头 + 修补校验和 → 必收，载荷 = total − 20，字段回读一致。
        let m = ip_hand(0x45, (IPV4_HDR_SZ + body.len()) as u16, r.next() as u16, 0x4000, 1 + r.byte() % 255, r.byte(), None, &body);
        let ip = parse_ipv4(&m).expect("修补后的 IPv4 头必收");
        assert_eq!(ip.payload.len(), body.len());
        assert_eq!((ip.src, ip.dst, ip.ttl, ip.proto), (SRC, DST, m[8], m[9]));
        n_ip += 1;
        // UDP：len = 全长 + 修补校验和 → 必收。
        let m = udp_hand((UDP_HDR_SZ + body.len()) as u16, None, &body);
        let u = parse_udp(&m, SRC, DST).expect("修补后的 UDP 报文必收");
        assert_eq!(u.payload.len(), body.len());
        n_udp += 1;
        // TCP：保留位清零、data offset 20 + 修补校验和 → 必收，载荷从 20 起。
        let m = tcp_hand(20, r.byte() & 0x3F, &body);
        let t = parse_tcp(&m, SRC, DST).expect("修补后的 TCP 段必收");
        assert_eq!(t.payload, &body[..]);
        n_tcp += 1;
    }
    assert_eq!((n_ip, n_udp, n_tcp), (4000, 4000, 4000));
}

#[test]
fn random_tcp_option_areas_never_panic_and_end_at_the_data_offset() {
    // 选项区按「选项令牌」铺：三成是 MSS、一成半 NOP、一成 EOL、其余是任意
    // kind 配任意 len（含 0 / 1 / 越界）的坏选项——铺到 data offset 为止。
    let mut r = Rng(0x7C0D_0000_0000_0001);
    let (mut ok_n, mut mss_n) = (0usize, 0usize);
    for _ in 0..6000 {
        let opts_len = 4 * (1 + r.next() as usize % 10); // 4..=40
        let mut opts = Vec::with_capacity(opts_len + 8);
        while opts.len() < opts_len {
            let mut tok: Vec<u8> = match r.next() % 20 {
                0..=5 => vec![TCP_OPT_MSS, 4, r.byte(), r.byte()],
                6..=8 => vec![TCP_OPT_NOP],
                9 | 10 => vec![TCP_OPT_EOL],
                _ => {
                    let len = [0u8, 1, 2, 3, 4, 5, 6, 8, 255][(r.next() % 9) as usize];
                    let mut t = vec![r.byte(), len];
                    t.extend((0..len.saturating_sub(2) as usize).map(|_| r.byte()));
                    t
                }
            };
            tok.truncate(opts_len - opts.len());
            opts.extend_from_slice(&tok);
        }
        let body: Vec<u8> = r.buf(9);
        let mut b = opts.clone();
        b.extend_from_slice(&body);
        let seg = tcp_hand(TCP_HDR_SZ + opts_len, r.byte() & 0x3F, &b);
        if let Some(t) = parse_tcp(&seg, SRC, DST) {
            ok_n += 1;
            assert_eq!(t.payload, &body[..], "载荷恰从 data offset 起、逐字节等于喂进去的载荷");
            match t.mss {
                Some(m) => {
                    mss_n += 1;
                    assert!(m >= 1);
                }
                None => {}
            }
        }
    }
    assert!(ok_n > 300 && mss_n > 50, "风暴不是空转：收 {ok_n}，带 MSS {mss_n}");
}
