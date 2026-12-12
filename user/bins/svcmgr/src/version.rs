//! 装配版本烙印的无分配解析；用于宿主回归与运行时对拍。

/// 无符号十进制（u32 帽；空串/非数字/溢出 = None——.berryver 段面严格
/// 口径）。
fn ver_dec_u32(s: &[u8]) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    let mut v: u32 = 0;
    for &b in s {
        if !b.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add((b - b'0') as u32)?;
    }
    Some(v)
}

/// 读 .berryver，将稳定版或 `-beta.N` 预发布版投影到冻结的 VMO 三元组。
/// 单行（mkcpio 烙印合同无尾随换行；尾随 \n 容忍 = 防御面，对冻结产链
/// 零观感差）→ (ident, level, semver)。ident 空串/段缺席/数字溢出/
/// semver 分量超 u16 = None。
pub fn parse_berryver(buf: &[u8]) -> Option<(&[u8], u32, (u16, u16, u16))> {
    let mut s = buf;
    while s.last() == Some(&b'\n') {
        s = &s[..s.len() - 1];
    }
    let p1 = s.iter().position(|&b| b == b'|')?;
    let ident = &s[..p1];
    if ident.is_empty() {
        return None;
    }
    let s = s[p1 + 1..].strip_prefix(b"level ")?;
    let p2 = s.iter().position(|&b| b == b'|')?;
    let level = ver_dec_u32(&s[..p2])?;
    let s = s[p2 + 1..].strip_prefix(b"v")?;
    let d1 = s.iter().position(|&b| b == b'.')?;
    let maj = ver_dec_u32(&s[..d1])?;
    let s = &s[d1 + 1..];
    let d2 = s.iter().position(|&b| b == b'.')?;
    let min = ver_dec_u32(&s[..d2])?;
    let patch = &s[d2 + 1..];
    let patch = if let Some(split) = patch.iter().position(|&b| b == b'-') {
        let ordinal = patch[split + 1..].strip_prefix(b"beta.")?;
        if !matches!(ordinal.first(), Some(b'1'..=b'9')) || !ordinal.iter().all(u8::is_ascii_digit) {
            return None;
        }
        &patch[..split]
    } else {
        patch
    };
    let pat = ver_dec_u32(patch)?;
    if maj > u16::MAX as u32 || min > u16::MAX as u32 || pat > u16::MAX as u32 {
        return None;
    }
    Some((ident, level, (maj as u16, min as u16, pat as u16)))
}

#[cfg(test)]
mod tests {
    use super::parse_berryver;

    #[test]
    fn beta_and_stable_project_to_the_same_numeric_core() {
        let stable = parse_berryver(b"abc123|level 1|v0.2.1");
        assert_eq!(stable, Some((&b"abc123"[..], 1, (0, 2, 1))));
        assert_eq!(parse_berryver(b"abc123|level 1|v0.2.1-beta.2\n"), stable);
    }

    #[test]
    fn malformed_beta_remains_a_parse_error() {
        for input in [
            &b"abc123|level 1|v0.2.1-beta."[..],
            b"abc123|level 1|v0.2.1-beta.0",
            b"abc123|level 1|v0.2.1-beta.01",
            b"abc123|level 1|v0.2.1-beta.2.trailing",
            b"abc123|level 1|v0.2.65536-beta.1",
        ] {
            assert_eq!(parse_berryver(input), None);
        }
    }
}
