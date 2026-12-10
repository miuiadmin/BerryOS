//! W3-Q84 host 钉板：display 模式请求五门判定链全表。

use crate::{parse_display_mode, MAX_ITEM_BYTES};

#[test]
fn happy_path_full_chain() {
    // 全门全过：合法 WxH（含 @Hz 后缀截断 + NUL 填充 trim）。
    assert_eq!(parse_display_mode(b"1024x768"), Some((1024, 768)));
    assert_eq!(parse_display_mode(b"1280x720@60"), Some((1280, 720)));
    assert_eq!(parse_display_mode(b"640x480@59.94"), Some((640, 480)));
    assert_eq!(parse_display_mode(b"1920x1080\0"), Some((1920, 1080)));
    assert_eq!(parse_display_mode(b"\0 800x600 \0"), Some((800, 600)));
    // 空白族全收（ASCII whitespace）：space/tab/CR/LF。
    assert_eq!(parse_display_mode(b" \t1024x768\r\n"), Some((1024, 768)));
}

#[test]
fn size_gate_boundaries() {
    // 门 1：size 域 (0, 32]。
    assert_eq!(parse_display_mode(b""), None); // 空项
    // 恰 32B 过：W=7 位 + x + H=10 位 = 18 字符 + 14 NUL 填充 = 32。
    let mut buf = [0u8; MAX_ITEM_BYTES];
    buf[..18].copy_from_slice(b"1111111x1111111111");
    assert_eq!(parse_display_mode(&buf), Some((1111111, 1111111111)));
    // 33B 拒：同样式 + 15 NUL。
    let mut big = [0u8; MAX_ITEM_BYTES + 1];
    big[..18].copy_from_slice(b"1111111x1111111111");
    assert_eq!(parse_display_mode(&big), None);
    // kernel 侧 e.size 门与本地帽同值执法（单源锚）。
    assert_eq!(MAX_ITEM_BYTES, 32);
}

#[test]
fn utf8_gate() {
    // 门 2：畸形 UTF-8 拒。
    assert_eq!(parse_display_mode(&[0xff, b'x', b'1']), None);
    assert_eq!(parse_display_mode(b"102\xF0\x80x768"), None);
}

#[test]
fn at_suffix_and_missing_x() {
    // 门 4/5：@ 截断后无 x 拒；x 缺席拒。
    assert_eq!(parse_display_mode(b"1024"), None); // 无 x
    assert_eq!(parse_display_mode(b"1024@"), None); // @ 截断后无 x
    assert_eq!(parse_display_mode(b"x768"), None); // W 空
    assert_eq!(parse_display_mode(b"1024x"), None); // H 空
    assert_eq!(parse_display_mode(b"1024xx768"), None); // 双 x：H="x768" parse 拒
    // 多 @：split('@').next() 取首段。
    assert_eq!(parse_display_mode(b"800x600@60@60"), Some((800, 600)));
}

#[test]
fn decimal_domain() {
    // 门 5：u32 域——越界拒、零/前导零合法、非十进制拒。
    assert_eq!(parse_display_mode(b"99999999999x1"), None); // W > u32::MAX
    assert_eq!(parse_display_mode(b"1x4294967296"), None); // H = u32::MAX+1
    assert_eq!(parse_display_mode(b"4294967295x1"), Some((u32::MAX, 1))); // 恰界
    assert_eq!(parse_display_mode(b"0x0"), Some((0, 0))); // 零合法（kernel 消费侧自决）
    assert_eq!(parse_display_mode(b"01024x0768"), Some((1024, 768))); // 前导零
    assert_eq!(parse_display_mode(b"0x10x768"), None); // hex 前缀形 parse 拒
    assert_eq!(parse_display_mode(b"1_024x768"), None); // 下划线拒
    assert_eq!(parse_display_mode(b"+1024x768"), Some((1024, 768))); // 前导 + 合法（u32 parse 域）
    assert_eq!(parse_display_mode(b"-1024x768"), None); // 负号拒
    assert_eq!(parse_display_mode(b"1024X768"), None); // 大写 X 拒（大小写敏感）
}

#[test]
fn trim_only_then_reject() {
    // trim 后空串 → split_once 拒。
    assert_eq!(parse_display_mode(b"\0\0\0"), None);
    assert_eq!(parse_display_mode(b"   "), None);
    // 首段 trim 合法（内部空白不 trim——parse 拒）。
    assert_eq!(parse_display_mode(b"10 24x768"), None);
}

// ---- P0 巡检（URG-20261207-052457）：畸形输入的全函数性与恰界 ----
//
// 纯面本身全函数：size 门先于一切、`u32::from_str` 自带越界拒，没有可溢出的算术。
// 这里钉的是「任何字节进去都不 panic」与几条此前没钉的恰界。期望值手算。

#[test]
fn exhaustive_one_and_two_byte_inputs_are_none() {
    // 1 字节全域（256）：无 x 可拆。
    for b in 0..=255u8 {
        assert_eq!(parse_display_mode(&[b]), None, "{:#x}", b);
    }
    // 2 字节全域（65536）：最短合法形 `DxD` 是 3 字节——恒 None。
    for a in 0..=255u8 {
        for b in 0..=255u8 {
            assert_eq!(parse_display_mode(&[a, b]), None, "{:#x} {:#x}", a, b);
        }
    }
}

#[test]
fn three_char_alphabet_sweep_is_total() {
    let alphabet = [b'0', b'1', b'9', b'x', b'X', b'@', b'+', b' ', 0, b'\t'];
    let digit = |c: u8| (c == b'0' || c == b'1' || c == b'9').then_some((c - b'0') as u32);
    let mut hits = 0;
    for &a in &alphabet {
        for &b in &alphabet {
            for &c in &alphabet {
                match parse_display_mode(&[a, b, c]) {
                    None => {}
                    Some((w, h)) => {
                        // 命中当且仅当 D x D（D ∈ 0 / 1 / 9）：10^3 个组合里恰 9 个。
                        assert_eq!((b, w, h), (b'x', digit(a).unwrap(), digit(c).unwrap()), "{:?}{:?}{:?}", a as char, b as char, c as char);
                        hits += 1;
                    }
                }
            }
        }
    }
    assert_eq!(hits, 9);
}

#[test]
fn soup_never_panics_and_size_cap_counts_padding() {
    // 确定性字节汤（LCG 高位）：长度 0..=40。帽按原字节数判——33 起恒 None。
    let mut s = 0x2545_F491_4F6C_DD1Du64;
    for len in 0..=40usize {
        let mut c = Vec::new();
        for _ in 0..len {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            c.push((s >> 33) as u8);
        }
        let r = parse_display_mode(&c);
        if len > MAX_ITEM_BYTES {
            assert_eq!(r, None, "len={}", len);
        }
    }
    // 恰 32 字节：`1024x768@60` 11 字节 + 21 个 NUL。
    let mut buf = [0u8; MAX_ITEM_BYTES];
    buf[..11].copy_from_slice(b"1024x768@60");
    assert_eq!(parse_display_mode(&buf), Some((1024, 768)));
    // 33 字节：同串 + 22 个 NUL——NUL 填充计入帽，拒。
    let mut big = [0u8; MAX_ITEM_BYTES + 1];
    big[..11].copy_from_slice(b"1024x768@60");
    assert_eq!(parse_display_mode(&big), None);
}

#[test]
fn interior_nul_and_non_ascii_are_not_trimmed() {
    // 内部 NUL 不剥（trim 只剥两端）。
    assert_eq!(parse_display_mode(b"10\x0024x768"), None);
    assert_eq!(parse_display_mode(b"1024x76\x008"), None);
    assert_eq!(parse_display_mode(b"1024x768\n\x00@60"), None);
    // 非 ASCII 空白与数字：全角数字、不换行空格、阿拉伯-印度数字都不在 trim 域、
    // 也不在十进制域。
    assert_eq!(parse_display_mode("１０２４x７６８".as_bytes()), None);
    assert_eq!(parse_display_mode("\u{a0}1024x768".as_bytes()), None);
    assert_eq!(parse_display_mode("1024x768\u{a0}".as_bytes()), None);
    assert_eq!(parse_display_mode("١٠٢٤x٧٦٨".as_bytes()), None);
}

#[test]
fn digit_string_edges_within_cap() {
    // 21 个前导零 + 1024：29 字节，在帽内；u32 parse 认任意长前导零。
    let mut z = vec![b'0'; 21];
    z.extend_from_slice(b"1024x768");
    assert_eq!(z.len(), 29);
    assert_eq!(parse_display_mode(&z), Some((1024, 768)));
    // 两维同取 u32 上界：纯面原值放行——几何门归消费侧（kernel 的 `w0 + 31` 在这个值
    // 上会回卷，见 PR 巡检结论）。
    assert_eq!(parse_display_mode(b"4294967295x4294967295"), Some((u32::MAX, u32::MAX)));
    assert_eq!(parse_display_mode(b"4294967296x1"), None);
    // 裸符号 / 裸分隔符族。
    let bare: &[&[u8]] = &[b"+", b"x", b"@", b"x@", b"@x", b"+x", b"x+", b"+x+"];
    for bad in bare {
        assert_eq!(parse_display_mode(bad), None, "{:?}", bad);
    }
    assert_eq!(parse_display_mode(b"+0001x0001"), Some((1, 1)));
    assert_eq!(parse_display_mode(b"-0x1"), None);
    // 空白被 trim 后再截 @：`@` 前的尾空白属于几何段尾 → parse 拒。
    assert_eq!(parse_display_mode(b"1024x768 @60"), None);
}
