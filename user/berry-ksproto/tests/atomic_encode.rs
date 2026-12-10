//! berry-ksproto 编码器的「失败不动缓冲」host 测试（2026-12-08 车道自主查漏）。
//!
//! 库里 [`put_auth_list`] 的头注写着「一律 None，不落半帧」「校验先行，再一次性
//! 定长写」。本文件把这条契约钉到每一个编码器上：**返回 None 时，`out` 必须
//! 与调用前逐字节相同**——不留半帧。喂法：每个编码器的合法入参 × 每一种不够
//! 的缓冲长度（0 到恰差一字节），加值域穷举——状态字节 256 值、槽位号四个边
//! 界值、载荷长度四个边界值；非法入配大缓冲。期望值按各编码器的头注独立写
//! （状态域用字面量），不取库的私有判定。
//!
//! 此前的缺口在 [`encode_attest_request`]：keyblob 写进去之后才发现 challenge
//! 放不下，缓冲里留着半帧。

use berry_ksproto::*;

/// 哨兵底：缓冲里先铺一层图案，调用之后逐字节比对。
const PAINT: u8 = 0xEE;
const BIG: usize = 1024;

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

/// `n` 条合法条目（TAG_PURPOSE 是 U32 族——值宽 4）。
fn entries(n: usize) -> Vec<AuthEntry<'static>> {
    (0..n)
        .map(|_| AuthEntry { tag: TAG_PURPOSE, value: &[0x11; 4] })
        .collect()
}

fn cases() -> Vec<Case> {
    use CounterReq as C;
    use SecurityLevel as L;
    let mut v: Vec<Case> = Vec::new();
    let mut add = |name: String, valid: bool, call: Call| v.push(Case { name, valid, call });

    // ---- blob 三件套：负载非空、不越 cap、cap 自身不越 255 ----
    for (len, cap) in [
        (0usize, 160usize),
        (1, 160),
        (160, 160),
        (161, 160),
        (0, 256),
        (1, 256),
        (255, 255),
        (256, 255),
        (161, 255),
        (161, 162),
    ] {
        let payload = vec![0x5A; len];
        let ok = !payload.is_empty() && len <= cap && cap <= 255;
        add(format!("put-blob len {len} cap {cap}"), ok, Box::new(move |o: &mut [u8]| put_blob(o, 0x0102, &payload, cap)));
    }

    // ---- 授权表与 KEY_GENERATE 请求 ----
    for n_sw in [0usize, 1, 8, 9] {
        for n_hw in [0usize, 1, 8, 9] {
            let (sw, hw) = (entries(n_sw), entries(n_hw));
            add(format!("put-auth-list sw {n_sw} hw {n_hw}"), n_sw <= 8 && n_hw <= 8, Box::new(move |o: &mut [u8]| put_auth_list(o, &sw, &hw)));
            let (sw, hw) = (entries(n_sw), entries(n_hw));
            add(format!("generate-req sw {n_sw} hw {n_hw}"), n_sw <= 8 && n_hw <= 8, Box::new(move |o: &mut [u8]| encode_generate_request(o, &sw, &hw)));
        }
    }
    // 值宽与类别不符、未知 tag（留位段 blockMode）——各在软域、硬域出现一次。
    let wide = vec![AuthEntry { tag: TAG_PURPOSE, value: &[0x11; 5] }];
    add("put-auth-list 值宽不符".into(), false, Box::new(move |o: &mut [u8]| put_auth_list(o, &wide, &[])));
    let unknown = vec![AuthEntry { tag: 4, value: &[0x11; 4] }];
    add("put-auth-list 未知 tag".into(), false, Box::new(move |o: &mut [u8]| put_auth_list(o, &[], &unknown)));
    let unknown = vec![AuthEntry { tag: 4, value: &[0x11; 4] }];
    add("generate-req 未知 tag".into(), false, Box::new(move |o: &mut [u8]| encode_generate_request(o, &[], &unknown)));

    // ---- 成功应答（keyblob / token）与 1B 状态应答 ----
    for len in [0usize, 1, 160, 161] {
        let payload = vec![0x5A; len];
        add(format!("generate-reply len {len}"), (1..=160).contains(&len), Box::new(move |o: &mut [u8]| encode_generate_reply(o, L::StrongBox, 0x0304, &payload)));
        let payload = vec![0x5A; len];
        add(format!("attest-reply len {len}"), (1..=160).contains(&len), Box::new(move |o: &mut [u8]| encode_attest_reply(o, L::TrustedEnvironment, 0x0304, &payload)));
    }
    for st in 0u8..=255 {
        // 1B 形只收 BAD(1) / NOENT(2)：成功必携 blob，counter 专属状态另形。
        add(format!("status-reply st {st}"), st == 1 || st == 2, Box::new(move |o: &mut [u8]| encode_status_reply(o, st)));
    }

    // ---- KEY_ATTEST 请求：keyblob 四个边界长度 × challenge 四个边界长度 ----
    for blen in [0usize, 1, 160, 161] {
        for clen in [0usize, 1, 64, 65] {
            let blob = vec![0x5A; blen];
            let challenge = vec![0xC3; clen];
            let ok = (1..=160).contains(&blen) && (1..=64).contains(&clen);
            add(format!("attest-req blob {blen} challenge {clen}"), ok, Box::new(move |o: &mut [u8]| encode_attest_request(o, 0x0102, &blob, &challenge)));
        }
    }

    // ---- COUNTER 请求 / 应答 ----
    let reqs: Vec<(&'static str, CounterReq)> = vec![
        ("read", C::Read { slot: 0 }),
        ("increment", C::Increment { slot: 1 }),
        ("cas", C::CompareAndSet { slot: 1, expected: 7, new: 8 }),
    ];
    for (label, req) in reqs {
        for slot in [0u32, 32, 33, u32::MAX] {
            let r = match req {
                C::Read { .. } => C::Read { slot },
                C::Increment { .. } => C::Increment { slot },
                C::CompareAndSet { expected, new, .. } => C::CompareAndSet { slot, expected, new },
            };
            add(format!("counter-req {label} slot {slot}"), slot <= 32, Box::new(move |o: &mut [u8]| encode_counter_request(o, &r)));
        }
    }
    for st in 0u8..=255 {
        for value in [0u64, 1, u64::MAX] {
            // 9B 形收 OK / BAD / NOENT / ROLLBACK / CAS_FAIL；非 OK 恒零 value。
            let ok = (st <= 4) && (st == 0 || value == 0);
            add(format!("counter-reply st {st} value {value}"), ok, Box::new(move |o: &mut [u8]| encode_counter_reply(o, st, value)));
        }
    }
    drop(add);
    v
}

#[test]
fn every_encoder_leaves_the_buffer_untouched_on_failure() {
    let v = cases();
    let valid_n = v.iter().filter(|c| c.valid).count();
    let invalid_n = v.len() - valid_n;
    // 清单不是空转：合法与非法两栏都成规模，每个公开编码器都在册。
    assert!(valid_n > 30 && invalid_n > 500, "合法 {valid_n} 非法 {invalid_n}");
    let names: std::collections::BTreeSet<&str> = [
        "put-blob", "put-auth-list", "generate-req", "generate-reply", "status-reply",
        "attest-req", "attest-reply", "counter-req", "counter-reply",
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

/// 此前的缺口本身：KEY_ATTEST 请求 = 1 + (3 + keyblob) + 1 + challenge。缓冲
/// 放得下 keyblob、放不下 challenge 时必须一字不动——此前 keyblob 三件套已
/// 经写进去了。
#[test]
fn attest_request_in_a_short_buffer_leaves_no_half_frame() {
    let (blob, challenge) = (vec![0x5A; 10], vec![0xC3; 10]);
    let total = 1 + 3 + 10 + 1 + 10;
    for k in 0..total {
        let mut buf = vec![PAINT; k];
        assert_eq!(encode_attest_request(&mut buf, 0x0102, &blob, &challenge), None, "缓冲 {k}");
        assert!(buf.iter().all(|&b| b == PAINT), "缓冲 {k}：返回 None 却动了");
    }
    // 对照：恰好放得下就编成，字节面 = op ‖ blob 三件套 ‖ clen ‖ challenge。
    let mut buf = vec![PAINT; total];
    assert_eq!(encode_attest_request(&mut buf, 0x0102, &blob, &challenge), Some(total));
    assert_eq!(buf[0], OP_KEY_ATTEST);
    let mut blob_part = vec![PAINT; 13];
    assert_eq!(put_blob(&mut blob_part, 0x0102, &blob, 160), Some(13));
    assert_eq!(&buf[1..14], &blob_part[..]);
    assert_eq!(buf[14], 10);
    assert_eq!(&buf[15..], &challenge[..]);
    // 最大的合法帧也编得成（满 keyblob + 满 challenge = 229）。
    let (blob, challenge) = (vec![0x5A; 160], vec![0xC3; 64]);
    let mut buf = vec![PAINT; ATTEST_REQ_MAX];
    assert_eq!(encode_attest_request(&mut buf, 0x0102, &blob, &challenge), Some(ATTEST_REQ_MAX));
    assert_eq!(ATTEST_REQ_MAX, 229);
    // 值的校验没有被容量预检抢走：缓冲够大时野值照拒。
    let mut buf = vec![PAINT; BIG];
    assert_eq!(encode_attest_request(&mut buf, 0x0102, &[], &challenge), None);
    assert_eq!(encode_attest_request(&mut buf, 0x0102, &blob, &[]), None);
    assert_eq!(encode_attest_request(&mut buf, 0x0102, &blob, &vec![0xC3; 65]), None);
    assert!(buf.iter().all(|&b| b == PAINT));
}
