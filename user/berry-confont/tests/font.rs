//! host 测试：表结构/覆盖面/查表语义 + UTF-8 解码器全分支。
//! 生成物一致性由 tools/genconfont.py --check（PIL 重产对拍）守卫，此处只
//! 钉 API 契约。

use berry_confont::{ascii, decode_step, narrow, placeholder, wide, width_of, Utf8,
                    ASCII_FIRST, ASCII_LAST, CJK_COUNT, GLYPH_H, GLYPH_W};

#[test]
fn coverage_bounds() {
    assert_eq!((ASCII_FIRST, ASCII_LAST), (32, 126));
    assert_eq!((GLYPH_W, GLYPH_H), (8, 16));
    assert!(CJK_COUNT >= 3500);
}

#[test]
fn ascii_lookup_domain() {
    assert!(ascii(b' ').is_some());
    assert!(ascii(b'~').is_some());
    assert!(ascii(b'A').is_some());
    for ch in [0u8, 8, 10, 27, 31, 127, 128, 255] {
        assert!(ascii(ch).is_none(), "0x{ch:02x} 应在域外");
    }
    // 域内形非全零（除空格）。
    for ch in b'!'..=b'~' {
        let g = ascii(ch).unwrap();
        assert!(g.iter().any(|&b| b != 0), "'{}' 形全空", ch as char);
    }
}

#[test]
fn wide_and_narrow_semantics() {
    // 中/文/控制台在 CJK 宽形域；é/ï 在 Latin 窄形域。
    for cp in [0x4E2D, 0x6587, 0x63A7, 0x5236, 0x53F0] {
        assert!(wide(cp).is_some(), "U+{cp:04X} 缺宽形");
        assert_eq!(width_of(cp), 2);
    }
    for cp in [0xE9, 0xEF] {
        assert!(narrow(cp).is_some(), "U+{cp:04X} 缺窄形");
        assert_eq!(width_of(cp), 1);
    }
    // 域外：占位框一格。
    assert!(wide(0x10FFFF).is_none());
    assert!(narrow(0x10FFFF).is_none());
    assert_eq!(width_of(0x10FFFF), 1);
    // 宽形 32 字节、窄形/占位框 16 字节（长度由类型钉）。
    assert_eq!(placeholder().len(), 16);
}

#[test]
fn utf8_decoder_roundtrip() {
    let mut d = Utf8::new();
    // ASCII 即成。
    assert_eq!(d.push(b'A'), Some(0x41));
    // 三字节（中）：前两字节续装、末字节成码。
    assert_eq!(d.push(0xE4), None);
    assert_eq!(d.push(0xB8), None);
    assert_eq!(d.push(0xAD), Some(0x4E2D));
    // 两字节（é）。
    assert_eq!(d.push(0xC3), None);
    assert_eq!(d.push(0xA9), Some(0xE9));
    // 四字节（😀）。
    assert_eq!(d.push(0xF0), None);
    assert_eq!(d.push(0x9F), None);
    assert_eq!(d.push(0x98), None);
    assert_eq!(d.push(0x80), Some(0x1F600));
}

#[test]
fn utf8_rejects_and_recovers() {
    let mut d = Utf8::new();
    // 孤续字节即拒。
    assert_eq!(d.push(0x80), None);
    assert_eq!(d.push(b'x'), Some(0x78));
    // 超界起始（0xF5+）即拒。
    assert_eq!(d.push(0xFF), None);
    assert_eq!(d.push(b'y'), Some(0x79));
    // 打断不吞键：半途序列遇 ASCII 即废且 ASCII 成码（Linux VT 语义）。
    assert_eq!(d.push(0xE4), None);
    assert_eq!(d.push(b'z'), Some(0x7A));
    // 代理区拼装拒 + 复位。
    assert_eq!(d.push(0xED), None);
    assert_eq!(d.push(0xA0), None);
    assert_eq!(d.push(0x80), None);
    assert_eq!(d.push(b'w'), Some(0x77));
}

#[test]
fn decode_step_state_packing() {
    // 纯函数形态：状态跨调用往返。
    let (s1, r1) = decode_step(0, 0xE4);
    assert_eq!(r1, None);
    assert_ne!(s1, 0);
    let (s2, r2) = decode_step(s1, 0xB8);
    assert_eq!(r2, None);
    let (s3, r3) = decode_step(s2, 0xAD);
    assert_eq!(r3, Some(0x4E2D));
    assert_eq!(s3, 0);
}
