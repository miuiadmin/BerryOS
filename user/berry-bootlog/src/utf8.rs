//! UTF-8 解码：一段完整行字节 → 码点数组。非法序列按 WHATWG 的「maximal
//! subpart」口径，每个最大合法前缀段换一个 U+FFFD（例：`E4 B8` 接换行是一个
//! 替换符，不是两个）；调用方再把 U+FFFD 与查不到字的码点画成占位框。
//!
//! 跟随解析在码点边界切行与硬切，所以这里的「截断」只会来自真非法的环字节。

/// 替换码点（解码失败的占位；显示时再换成占位框）。
pub const REPLACEMENT: u32 = 0xFFFD;

/// 解码 `bytes` 到 `out`，返回写入个数（`out` 不够就停在 `out.len()`）。
pub fn decode(bytes: &[u8], out: &mut [u32]) -> usize {
    let mut i = 0;
    let mut n = 0;
    while i < bytes.len() && n < out.len() {
        let b0 = bytes[i];
        match b0 {
            0x00..=0x7F => {
                out[n] = b0 as u32;
                n += 1;
                i += 1;
            }
            0xC2..=0xDF => {
                i += seq(bytes, i, 1, 0x80, 0xBF, &mut out[n]);
                n += 1;
            }
            0xE0..=0xEF => {
                let lo = if b0 == 0xE0 { 0xA0 } else { 0x80 };
                let hi = if b0 == 0xED { 0x9F } else { 0xBF };
                i += seq(bytes, i, 2, lo, hi, &mut out[n]);
                n += 1;
            }
            0xF0..=0xF4 => {
                let lo = if b0 == 0xF0 { 0x90 } else { 0x80 };
                let hi = if b0 == 0xF4 { 0x8F } else { 0xBF };
                i += seq(bytes, i, 3, lo, hi, &mut out[n]);
                n += 1;
            }
            _ => {
                // 孤立续字节、C0/C1、F5..=FF：一字一替换。
                out[n] = REPLACEMENT;
                n += 1;
                i += 1;
            }
        }
    }
    n
}

/// 从 `bytes[i]`（合法前导字节）起解一个序列：需要 `need` 个续字节，第二字节
/// 另有 `[lo, hi]` 的范围限制（拒过长编码、代理项、超 U+10FFFF）。中途失败就
/// 把已合法的前缀段换成 U+FFFD。返回消费的字节数。
fn seq(bytes: &[u8], i: usize, need: usize, lo: u8, hi: u8, out: &mut u32) -> usize {
    let b0 = bytes[i];
    let mut cp = match b0 {
        0xE0..=0xEF => (b0 & 0x0F) as u32,
        0xF0..=0xF4 => (b0 & 0x07) as u32,
        _ => (b0 & 0x1F) as u32,
    };
    let mut k = 1;
    let mut ok = true;
    // 第二字节的范围限制。
    match bytes.get(i + 1) {
        Some(&b) if (lo..=hi).contains(&b) => {
            cp = (cp << 6) | (b & 0x3F) as u32;
            k = 2;
        }
        _ => ok = false,
    }
    if ok && need >= 2 {
        for j in 2..=need {
            match bytes.get(i + j) {
                Some(&b) if (0x80..=0xBF).contains(&b) => {
                    cp = (cp << 6) | (b & 0x3F) as u32;
                    k = j + 1;
                }
                _ => {
                    ok = false;
                    break;
                }
            }
        }
    }
    *out = if ok { cp } else { REPLACEMENT };
    k
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(b: &[u8]) -> alloc::vec::Vec<u32> {
        let mut out = [0u32; 64];
        let n = decode(b, &mut out);
        out[..n].to_vec()
    }

    /// 三字节汉字、ASCII 混排。
    #[test]
    fn decodes_cjk_and_ascii() {
        // U+5206 = E5 88 86；U+25A1 = E2 96 A1。
        assert_eq!(dec(b"vblk: \xE5\x88\x86 ok"), vec![b'v' as u32, b'b' as u32, b'l' as u32, b'k' as u32, b':' as u32, b' ' as u32, 0x5206, b' ' as u32, b'o' as u32, b'k' as u32]);
        assert_eq!(dec(&[0xE2, 0x96, 0xA1]), vec![0x25A1]);
        assert_eq!(dec(&[0xF0, 0x9F, 0x98, 0x80]), vec![0x1F600]);
        assert_eq!(dec(b""), vec![]);
    }

    /// 非法序列：过长编码、代理项、孤立续字节、截断——按最大子段一替换。
    #[test]
    fn rejects_malformed_by_maximal_subpart() {
        assert_eq!(dec(&[0xC0, 0x80]), vec![REPLACEMENT, REPLACEMENT]); // 过长的 NUL
        assert_eq!(dec(&[0xC1, 0xBF]), vec![REPLACEMENT, REPLACEMENT]);
        assert_eq!(dec(&[0xED, 0xA0, 0x80]), vec![REPLACEMENT, REPLACEMENT, REPLACEMENT]); // 代理项：ED 后 A0 越界 → 三段
        assert_eq!(dec(&[0xF5, 0x80, 0x80, 0x80]), vec![REPLACEMENT; 4]);
        assert_eq!(dec(&[0x80, 0x80]), vec![REPLACEMENT, REPLACEMENT]); // 孤立续字节
        assert_eq!(dec(&[0xE5, 0x88]), vec![REPLACEMENT]); // 截断：前导加一合法续字节 = 一段
        assert_eq!(dec(&[0xE5, 0x88, 0x41]), vec![REPLACEMENT, 0x41]); // 第三字节不是续字节
        assert_eq!(dec(&[0xE5, 0x41, 0x88]), vec![REPLACEMENT, 0x41, REPLACEMENT]); // 第二字节越界
        assert_eq!(dec(&[0xF0, 0x80, 0x80, 0x80]), vec![REPLACEMENT, REPLACEMENT, REPLACEMENT, REPLACEMENT]); // F0 后 80 越界
        assert_eq!(dec(&[0xF4, 0x90, 0x80, 0x80]), vec![REPLACEMENT, REPLACEMENT, REPLACEMENT, REPLACEMENT]); // > U+10FFFF
        assert_eq!(dec(&[0xFF]), vec![REPLACEMENT]);
    }

    /// 输出缓冲不够就停。
    #[test]
    fn stops_at_out_len() {
        let mut out = [0u32; 2];
        assert_eq!(decode(b"abcd", &mut out), 2);
        assert_eq!(out, [b'a' as u32, b'b' as u32]);
    }
}
