//! berry-ksproto 对抗边界 host 测试（2026-12-07 车道自主查漏 Wave 3）。
//!
//! 与 `berry-netproto/tests/adversarial.rs` 同一条性质——**收下即规范**：解析器
//! 收下的缓冲必能由配对的编码器逐字节复现（授权表按回调序收集后重发射，重复
//! tag 的 TLV 袋因此也是单一解释）。喂法：每种合法形的逐前缀 / 逐追加长度、
//! 逐字节 256 值，counter 面与 1B / 2B 应答的穷举，带结构提示的随机风暴。

use berry_ksproto::*;

type Re = fn(&[u8], &mut [u8]) -> Option<Vec<u8>>;

fn enc(out: &mut [u8], f: impl FnOnce(&mut [u8]) -> Option<usize>) -> Option<Vec<u8>> {
    let n = f(out)?;
    Some(out[..n].to_vec())
}

/// 某 tag 的合法宽度值（图案字节）。
fn value_for(tag: u16) -> Vec<u8> {
    let w = tag_kind(tag).expect("KNOWN_TAGS 全在册").width();
    (0..w).map(|i| (tag as u8).wrapping_add(i as u8 * 7)).collect()
}

fn entries(from: usize, to: usize) -> Vec<AuthEntry<'static>> {
    let mut v = Vec::new();
    for &t in &KNOWN_TAGS[from..to] {
        // 值 Leak 进 'static：夹具常量，测试进程存续期内有效。
        let val: &'static [u8] = Box::leak(value_for(t).into_boxed_slice());
        v.push(AuthEntry { tag: t, value: val });
    }
    v
}

/// 收集一份授权表的两域条目（回调里的值切片只在回调体内有效——先拷出来，
/// 重发射时再向本地的存储借）。
fn collect(
    buf: &[u8],
    parse: impl FnOnce(&[u8], &mut dyn FnMut(AuthDomain, u16, &[u8])) -> Option<()>,
) -> Option<(Vec<(u16, Vec<u8>)>, Vec<(u16, Vec<u8>)>)> {
    let (mut sw, mut hw) = (Vec::new(), Vec::new());
    parse(buf, &mut |d: AuthDomain, tag: u16, v: &[u8]| {
        if d == AuthDomain::Software {
            sw.push((tag, v.to_vec()));
        } else {
            hw.push((tag, v.to_vec()));
        }
    })?;
    Some((sw, hw))
}

fn entries_of(v: &[(u16, Vec<u8>)]) -> Vec<AuthEntry<'_>> {
    v.iter().map(|(t, val)| AuthEntry { tag: *t, value: val.as_slice() }).collect()
}

fn re_gen_request(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let (sw, hw) = collect(b, |buf, cb| parse_generate_request(buf, cb))?;
    let (sw_e, hw_e) = (entries_of(&sw), entries_of(&hw));
    let again = enc(o, |o| encode_generate_request(o, &sw_e, &hw_e))?;
    // 授权表裸面由同一批条目复现（回调序 = 线上序）。
    assert_eq!(enc(o, |o| put_auth_list(o, &sw_e, &hw_e)), Some(b[1..].to_vec()));
    Some(again)
}

fn re_auth_list(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let (sw, hw) = collect(b, |buf, cb| parse_auth_list(buf, cb))?;
    let (sw_e, hw_e) = (entries_of(&sw), entries_of(&hw));
    enc(o, |o| put_auth_list(o, &sw_e, &hw_e))
}

fn re_blob_keyblob(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let (ver, p) = parse_blob(b, KEYBLOB_MAX)?;
    enc(o, |o| put_blob(o, ver, p, KEYBLOB_MAX))
}

fn re_blob_token(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let (ver, p) = parse_blob(b, ATTEST_TOKEN_MAX)?;
    enc(o, |o| put_blob(o, ver, p, ATTEST_TOKEN_MAX))
}

fn re_gen_reply(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let r = parse_generate_reply(b)?;
    if b.len() == 1 {
        enc(o, |o| encode_status_reply(o, r.st))
    } else {
        enc(o, |o| encode_generate_reply(o, r.level, r.blob_ver, r.blob))
    }
}

fn re_attest_request(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let r = parse_attest_request(b)?;
    enc(o, |o| encode_attest_request(o, r.blob_ver, r.blob, r.challenge))
}

fn re_attest_reply(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let r = parse_attest_reply(b)?;
    if b.len() == 1 {
        enc(o, |o| encode_status_reply(o, r.st))
    } else {
        enc(o, |o| encode_attest_reply(o, r.level, r.token_ver, r.token))
    }
}

fn re_counter_request(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let r = parse_counter_request(b)?;
    enc(o, |o| encode_counter_request(o, &r))
}

fn re_counter_reply(b: &[u8], o: &mut [u8]) -> Option<Vec<u8>> {
    let r = parse_counter_reply(b)?;
    enc(o, |o| encode_counter_reply(o, r.st, r.value))
}

const PARSERS: &[(&str, Re)] = &[
    ("generate 请求", re_gen_request),
    ("授权表", re_auth_list),
    ("blob（keyblob 帽）", re_blob_keyblob),
    ("blob（token 帽）", re_blob_token),
    ("generate 应答", re_gen_reply),
    ("attest 请求", re_attest_request),
    ("attest 应答", re_attest_reply),
    ("counter 请求", re_counter_request),
    ("counter 应答", re_counter_reply),
];

fn built(f: impl FnOnce(&mut [u8]) -> Option<usize>) -> Vec<u8> {
    let mut out = vec![0xEE; 512];
    let n = f(&mut out).expect("夹具必须编得出");
    out.truncate(n);
    out
}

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

struct Shape {
    name: &'static str,
    bytes: Vec<u8>,
    parser: usize,
}

fn shapes() -> Vec<Shape> {
    let (sw, hw) = (entries(0, 7), entries(7, 13));
    let blob: Vec<u8> = (0..32).map(|i| i as u8 * 3 + 1).collect();
    let chal: Vec<u8> = (0..16).map(|i| (i as u8).wrapping_mul(11)).collect();
    let tok: Vec<u8> = (0..48).map(|i| (i as u8).wrapping_mul(5)).collect();
    vec![
        Shape { name: "generate 请求（双域）", bytes: built(|o| encode_generate_request(o, &sw, &hw)), parser: 0 },
        Shape { name: "generate 请求（空表）", bytes: built(|o| encode_generate_request(o, &[], &[])), parser: 0 },
        Shape { name: "generate 请求（重复 tag 袋）", bytes: built(|o| encode_generate_request(o, &[sw[0], sw[0], sw[3]], &[])), parser: 0 },
        Shape { name: "授权表（双域）", bytes: built(|o| put_auth_list(o, &sw, &hw)), parser: 1 },
        Shape { name: "授权表（空表）", bytes: built(|o| put_auth_list(o, &[], &[])), parser: 1 },
        Shape { name: "blob keyblob", bytes: built(|o| put_blob(o, 0x0102, &blob, KEYBLOB_MAX)), parser: 2 },
        Shape { name: "blob keyblob 满帽", bytes: built(|o| put_blob(o, 0xFFFF, &[0xEE; KEYBLOB_MAX], KEYBLOB_MAX)), parser: 2 },
        Shape { name: "blob token", bytes: built(|o| put_blob(o, 7, &tok, ATTEST_TOKEN_MAX)), parser: 3 },
        Shape { name: "generate 应答 OK", bytes: built(|o| encode_generate_reply(o, SecurityLevel::TrustedEnvironment, 3, &blob)), parser: 4 },
        Shape { name: "generate 应答 BAD", bytes: built(|o| encode_status_reply(o, ST_BAD)), parser: 4 },
        Shape { name: "generate 应答 NOENT", bytes: built(|o| encode_status_reply(o, ST_NOENT)), parser: 4 },
        Shape { name: "attest 请求", bytes: built(|o| encode_attest_request(o, 2, &blob, &chal)), parser: 5 },
        Shape { name: "attest 请求 challenge 满帽", bytes: built(|o| encode_attest_request(o, 2, &blob, &[0x5A; CHALLENGE_MAX])), parser: 5 },
        Shape { name: "attest 应答 OK", bytes: built(|o| encode_attest_reply(o, SecurityLevel::StrongBox, 9, &tok)), parser: 6 },
        Shape { name: "attest 应答 BAD", bytes: built(|o| encode_status_reply(o, ST_BAD)), parser: 6 },
        Shape { name: "counter 读", bytes: built(|o| encode_counter_request(o, &CounterReq::Read { slot: SLOT_L0_BOOT })), parser: 7 },
        Shape { name: "counter 增", bytes: built(|o| encode_counter_request(o, &CounterReq::Increment { slot: COUNTER_SLOTS_MAX })), parser: 7 },
        Shape { name: "counter CAS", bytes: built(|o| encode_counter_request(o, &CounterReq::CompareAndSet { slot: 5, expected: 7, new: 8 })), parser: 7 },
        Shape { name: "counter 应答 OK", bytes: built(|o| encode_counter_reply(o, ST_OK, u64::MAX)), parser: 8 },
        Shape { name: "counter 应答 ROLLBACK", bytes: built(|o| encode_counter_reply(o, ST_ROLLBACK, 0)), parser: 8 },
        Shape { name: "counter 应答 CAS_FAIL", bytes: built(|o| encode_counter_reply(o, ST_CAS_FAIL, 0)), parser: 8 },
    ]
}

#[test]
fn every_legal_shape_is_canonical_and_no_prefix_parses() {
    for s in shapes() {
        let re = PARSERS[s.parser].1;
        let n = s.bytes.len();
        assert!(canonical(&s.bytes, re, s.name), "{}：规范形必须收", s.name);
        for cut in 0..n {
            assert!(!canonical(&s.bytes[..cut], re, s.name), "{}：前缀 {cut}/{n} 不该收", s.name);
        }
        for fill in [0x00u8, 0x01, 0x08, 0xFF] {
            for extra in 1..=8 {
                let mut m = s.bytes.clone();
                m.extend(std::iter::repeat(fill).take(extra));
                canonical(&m, re, &format!("{} 追加 {extra}B（0x{fill:02x}）", s.name));
            }
        }
        for p in 0..n {
            for v in 0..=255u8 {
                let mut m = s.bytes.clone();
                m[p] = v;
                canonical(&m, re, &format!("{} 偏移 {p} 值 0x{v:02x}", s.name));
            }
        }
    }
}

#[test]
fn small_spaces_are_exhausted() {
    let mut o = vec![0xEE; 512];
    // 1B 应答：generate / attest 面只收 BAD 与 NOENT（OK 必携 blob；ROLLBACK /
    // CAS_FAIL 是 counter 9B 形专属）。
    for st in 0..=255u8 {
        let want = st == ST_BAD || st == ST_NOENT;
        assert_eq!(canonical(&[st], re_gen_reply, "1B generate"), want, "generate 1B 0x{st:02x}");
        assert_eq!(canonical(&[st], re_attest_reply, "1B attest"), want, "attest 1B 0x{st:02x}");
    }
    // 2B 全量：两面的应答都不收（1B 非 OK 形之外最短是 blob 形 ≥ 6B）。
    for a in 0..=255u8 {
        for b in 0..=255u8 {
            assert!(!canonical(&[a, b], re_gen_reply, "2B"), "generate 2B [{a:02x},{b:02x}]");
            assert!(!canonical(&[a, b], re_attest_reply, "2B"), "attest 2B [{a:02x},{b:02x}]");
            assert!(!canonical(&[a, b], re_blob_keyblob, "2B"), "blob 2B");
        }
    }
    // counter 请求短形：sub 全域 × slot 边沿。
    for sub in 0..=255u8 {
        for slot in [0u32, 1, 32, 33, u32::MAX] {
            let mut buf = vec![OP_COUNTER, sub];
            buf.extend_from_slice(&slot.to_le_bytes());
            let got = canonical(&buf, re_counter_request, "counter 6B");
            let sub_ok = sub == SUB_COUNTER_READ || sub == SUB_COUNTER_INCREMENT;
            assert_eq!(got, sub_ok && slot <= COUNTER_SLOTS_MAX, "counter 6B sub {sub} slot {slot}");
        }
        for slot in [0u32, 33] {
            let mut buf = vec![OP_COUNTER, sub];
            buf.extend_from_slice(&slot.to_le_bytes());
            buf.extend_from_slice(&[0x11; 16]);
            let got = canonical(&buf, re_counter_request, "counter 22B");
            assert_eq!(got, sub == SUB_COUNTER_CAS && slot <= COUNTER_SLOTS_MAX, "counter 22B sub {sub} slot {slot}");
        }
    }
    // counter 应答：st 全域 × 值边沿——非 OK 携非零值必拒。
    for st in 0..=255u8 {
        for value in [0u64, 1, u64::MAX, 0x0102_0304_0506_0708] {
            let mut buf = vec![st];
            buf.extend_from_slice(&value.to_le_bytes());
            let got = canonical(&buf, re_counter_reply, "counter 9B");
            let known = [ST_OK, ST_BAD, ST_NOENT, ST_ROLLBACK, ST_CAS_FAIL].contains(&st);
            assert_eq!(got, known && (st == ST_OK || value == 0), "counter 9B st {st} value {value}");
        }
    }
    // 域计数全量：两域的 n 各 0..=255——超 8 拒，域内要看后面有没有那么多条目。
    for n in 0..=255u8 {
        assert_eq!(canonical(&[n, 0], re_auth_list, "n 0"), n == 0, "sw n={n}");
        assert_eq!(canonical(&[0, n], re_auth_list, "0 n"), n == 0, "hw n={n}");
    }
    // 条目 vlen 全域：只有与 kind 宽度相符的收。
    for &t in &KNOWN_TAGS {
        let w = tag_kind(t).expect("KNOWN_TAGS 全在册").width() as u8;
        for vlen in 0..=255u8 {
            let mut e = vec![(t & 0xFF) as u8, (t >> 8) as u8, vlen];
            e.extend(std::iter::repeat(0xAB).take(vlen as usize));
            let mut buf = vec![1];
            buf.extend_from_slice(&e);
            buf.push(0);
            assert_eq!(canonical(&buf, re_auth_list, "vlen"), vlen == w, "tag {t} vlen {vlen}");
        }
    }
    // op 字节全域：generate / attest 请求只认自己的 op。
    for op in 0..=255u8 {
        assert_eq!(canonical(&[op, 0, 0], re_gen_request, "op"), op == OP_KEY_GENERATE, "generate op {op}");
        assert_eq!(re_attest_request(&[op], &mut o).is_some(), false);
    }
}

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
            0 => [0u8, 1, 2, 3, 4, 8, 0x2E, 0x01, 0xC3, 0xFE, 0xFF][(self.next() % 11) as usize],
            _ => self.next() as u8,
        }
    }
}

#[test]
fn mutation_storm_only_ever_accepts_canonical_bytes() {
    // 每种合法形的 1500 个变体：原样 / 换 1 到 3 字节 / 截断 / 追加 1 到 3 字节。
    let mut r = Rng(0x6B535054);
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
