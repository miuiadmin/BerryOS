//! 字符映射表（`cmap`）：码点 → 字形号。
//!
//! 一张表里有若干子表（平台、编码、偏移）。取用次序：全 Unicode 的子表
//! （格式 12、13，平台 3 编码 10 或平台 0 编码 4 到 6）优先，其次是
//! BMP 的子表（格式 4：平台 3 编码 1、平台 0 编码 3，或平台 0 的 0 到 2），
//! 再其次是平台 3 编码 0，最后其余。只认格式 0、4、6、12、13，别的格式
//! 当没有这张子表。

use crate::font::FontError;
use crate::reader::Rd;

/// 子表的偏好分：越大越优先。
fn score(platform: u16, encoding: u16) -> u8 {
    match (platform, encoding) {
        (3, 10) | (0, 4) | (0, 6) => 5,
        (3, 1) | (0, 3) => 4,
        (0, 0) | (0, 1) | (0, 2) => 3,
        (3, 0) => 2,
        // 平台 0 的编码 5（ variation sequence 序列）与 10 到 14 不取：它们不映射
        // 普通码点到字形。
        (0, 5) | (0, 10..=14) => 0,
        _ => 1,
    }
}

/// 码点 → 字形号（0 是缺字符，按「没有映射」返 `None`）。
pub fn lookup(t: &[u8], cp: u32) -> Result<Option<u16>, FontError> {
    let Some((sub, fmt)) = select(t)? else { return Ok(None) };
    lookup_in(sub, fmt, cp)
}

/// 选最佳子表并判格式——字体级常量，`Font::parse` 时调一次缓存。
/// 返 `None` = 没有可用子表（`lookup` 恒返 `None`）。
pub fn select(t: &[u8]) -> Result<Option<(&[u8], u16)>, FontError> {
    let mut r = Rd::new(t);
    if r.u16()? != 0 {
        return Err(FontError::BadTable("cmap"));
    }
    let n = r.u16()?;
    let (mut best, mut best_off) = (0u8, 0usize);
    for _ in 0..n {
        let platform = r.u16()?;
        let encoding = r.u16()?;
        let off = r.u32()? as usize;
        let s = score(platform, encoding);
        if s > best && off <= t.len() {
            best = s;
            best_off = off;
        }
    }
    if best == 0 {
        return Ok(None);
    }
    let sub = t.get(best_off..).ok_or(FontError::Truncated)?;
    let fmt = Rd::new(sub).u16().map_err(|_| FontError::BadTable("cmap"))?;
    Ok(Some((sub, fmt)))
}

/// 在已选子表里查码点。`sub`/`fmt` 须来自 [`select`]。
pub fn lookup_in(sub: &[u8], fmt: u16, cp: u32) -> Result<Option<u16>, FontError> {
    match fmt {
        0 => {
            let g = sub.get(6..).and_then(|a| a.get(cp as usize)).copied().unwrap_or(0);
            Ok((cp < 256 && g != 0).then_some(u16::from(g)))
        }
        4 => format4(sub, cp),
        6 => {
            let mut r = Rd::new(sub);
            r.skip(6)?;
            let first = r.u16()? as u32;
            let count = r.u16()? as u32;
            if cp >= first && cp - first < count {
                let mut r = r;
                r.skip(2 * (cp - first) as usize)?;
                let g = r.u16()?;
                Ok((g != 0).then_some(g))
            } else {
                Ok(None)
            }
        }
        12 => format12(sub, cp, true),
        13 => format12(sub, cp, false),
        _ => Ok(None),
    }
}

/// 格式 4：分段数组（BMP）。
fn format4(sub: &[u8], cp: u32) -> Result<Option<u16>, FontError> {
    if cp > 0xFFFF {
        return Ok(None);
    }
    let cp = cp as u16;
    let seg_x2 = Rd::new(sub).at(6).u16()? as usize;
    if seg_x2 == 0 || seg_x2 % 2 != 0 {
        return Err(FontError::BadTable("cmap"));
    }
    let seg = seg_x2 / 2;
    let end_off = 14;
    let start_off = end_off + seg_x2 + 2;
    let delta_off = start_off + seg_x2;
    let range_off = delta_off + seg_x2;
    let u16at = |off: usize| Rd::new(sub).at(off).u16();
    // 二分找第一个 endCode 不小于 cp 的段。
    let (mut lo, mut hi) = (0usize, seg);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if u16at(end_off + 2 * mid)? < cp {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo == seg {
        return Ok(None);
    }
    let i = lo;
    let start = u16at(start_off + 2 * i)?;
    if cp < start {
        return Ok(None);
    }
    let delta = u16at(delta_off + 2 * i)?;
    let range = u16at(range_off + 2 * i)?;
    if range == 0 {
        let g = cp.wrapping_add(delta);
        return Ok((g != 0).then_some(g));
    }
    // glyphIdArray 的下标地址：range 项自己的位置加 range，再加段内偏移。
    let addr = range_off + 2 * i + usize::from(range) + 2 * usize::from(cp - start);
    let g = u16at(addr)?;
    if g == 0 {
        return Ok(None);
    }
    let g = g.wrapping_add(delta);
    Ok((g != 0).then_some(g))
}

/// 格式 12（连续映射）与 13（同一起始字形的连续区间）：分组数组。表头十六
/// 字节——格式、保留位、长度、语言、组数各归各位，组记录从第十六字节起。
fn format12(sub: &[u8], cp: u32, delta: bool) -> Result<Option<u16>, FontError> {
    let mut r = Rd::new(sub);
    r.skip(12)?; // 格式、保留位、长度、语言
    let n = r.u32()? as usize;
    // 每组 12 字节：n 必须装得进表里，不然是畸形。
    if n.checked_mul(12).map_or(true, |need| need > sub.len()) {
        return Err(FontError::BadTable("cmap"));
    }
    let (mut lo, mut hi) = (0usize, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let mut g = Rd::new(sub).at(16 + 12 * mid);
        let (s, e, first) = (g.u32()?, g.u32()?, g.u32()?);
        if cp < s {
            hi = mid;
        } else if cp > e {
            lo = mid + 1;
        } else {
            // 起始字形号加上区间内偏移可能溢出：按坏表拒，不回绕成一个小号。
            let gid = if delta { first.checked_add(cp - s).ok_or(FontError::BadTable("cmap"))? } else { first };
            return Ok(u16::try_from(gid).ok().filter(|&g| g != 0));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push16(v: &mut Vec<u8>, x: u16) {
        v.extend_from_slice(&x.to_be_bytes());
    }

    /// 手拼一张只有一条 (3, 1) 格式 4 子表的 `cmap`，三个段：
    /// `A` 到 `Z` 走 idDelta（字形 1 到 26）；0x4E00 与 0x4E01 走
    /// glyphIdArray（字形 100、101）；终止段 0xFFFF 映射到缺字符。
    fn sample() -> Vec<u8> {
        let seg: usize = 3;
        let seg_x2 = seg * 2;
        let (range_off, arr_off) = (16 + 3 * seg_x2, 16 + 4 * seg_x2);
        let mut v = Vec::new();
        push16(&mut v, 0); // 版本
        push16(&mut v, 1); // 子表数
        push16(&mut v, 3); // 平台
        push16(&mut v, 1); // 编码
        v.extend_from_slice(&12u32.to_be_bytes()); // 子表偏移
        let sub = v.len();
        push16(&mut v, 4); // 格式
        let len_at = v.len();
        push16(&mut v, 0); // 长度（后补）
        push16(&mut v, 0); // 语言
        push16(&mut v, seg_x2 as u16);
        v.extend_from_slice(&[0, 0, 0, 0, 0, 0]); // searchRange、entrySelector、rangeShift
        for e in [0x5Au16, 0x4E01, 0xFFFF] {
            push16(&mut v, e);
        }
        push16(&mut v, 0); // reservedPad
        for s in [0x41u16, 0x4E00, 0xFFFF] {
            push16(&mut v, s);
        }
        for d in [(1u16.wrapping_sub(0x41)), 0, 1] {
            push16(&mut v, d);
        }
        push16(&mut v, 0); // 段零：range 0（走 idDelta）
        push16(&mut v, (arr_off - (range_off + 2)) as u16); // 段一：指向 glyphIdArray 的开头
        push16(&mut v, 0); // 终止段
        push16(&mut v, 100);
        push16(&mut v, 101);
        push16(&mut v, 0);
        let len = v.len() - sub;
        v[len_at..len_at + 2].copy_from_slice(&(len as u16).to_be_bytes());
        v
    }

    #[test]
    fn format4_sample() {
        let t = sample();
        assert_eq!(lookup(&t, u32::from(b'A')).unwrap(), Some(1));
        assert_eq!(lookup(&t, u32::from(b'Z')).unwrap(), Some(26));
        assert_eq!(lookup(&t, u32::from(b'M')).unwrap(), Some(13));
        assert_eq!(lookup(&t, 0x4E00).unwrap(), Some(100));
        assert_eq!(lookup(&t, 0x4E01).unwrap(), Some(101));
        assert_eq!(lookup(&t, 0x4E02).unwrap(), None);
        assert_eq!(lookup(&t, u32::from(b'a')).unwrap(), None);
        assert_eq!(lookup(&t, 0xFFFF).unwrap(), None, "终止段映射到缺字符，按没有映射算");
        assert_eq!(lookup(&t, 0x10000).unwrap(), None, "BMP 之外的码点格式 4 管不到");
    }

    #[test]
    fn malformed_never_panics() {
        let t = sample();
        for cut in 0..t.len() {
            // 逐字节截断：要么报错，要么查不到——绝不 panic。
            let _ = lookup(&t[..cut], 0x4E00);
            let _ = lookup(&t[..cut], u32::from(b'A'));
        }
        assert_eq!(lookup(&t[..1], u32::from(b'A')), Err(FontError::Truncated));
        let mut bad = t.clone();
        bad[0] = 0xFF; // 版本不对
        assert_eq!(lookup(&bad, u32::from(b'A')), Err(FontError::BadTable("cmap")));
        // 子表偏移越界：不取那条子表。
        let mut far = t.clone();
        far[11] = 0x7F;
        assert_eq!(lookup(&far, u32::from(b'A')).unwrap(), None);
        // 随机改动字节：不 panic。
        let mut seed = 0x1234_5678u64;
        for _ in 0..4000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let mut m = t.clone();
            for _ in 0..3 {
                let i = (seed >> 33) as usize % m.len();
                m[i] ^= 0xFF;
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(17);
            }
            let _ = lookup(&m, 0x4E00);
            let _ = lookup(&m, u32::from(b'A'));
        }
    }

    /// 全 Unicode 子表优先于 BMP 子表；格式 12 按组取。
    #[test]
    fn full_unicode_subtable_wins_and_format12() {
        let mut v = Vec::new();
        push16(&mut v, 0); // 版本
        push16(&mut v, 2); // 两条子表
        // (3, 1)：格式 4，只有终止段。
        push16(&mut v, 3);
        push16(&mut v, 1);
        v.extend_from_slice(&24u32.to_be_bytes());
        // (0, 4)：格式 12，排在后面。
        push16(&mut v, 0);
        push16(&mut v, 4);
        v.extend_from_slice(&56u32.to_be_bytes());
        assert_eq!(v.len(), 20);
        v.extend_from_slice(&[0; 4]); // 对齐到子表偏移 24
        push16(&mut v, 4);
        push16(&mut v, 32); // 长度
        push16(&mut v, 0); // 语言
        push16(&mut v, 2); // 一段
        v.extend_from_slice(&[0; 6]); // 搜索提示
        push16(&mut v, 0xFFFF); // endCode
        push16(&mut v, 0); // reservedPad
        push16(&mut v, 0xFFFF); // startCode
        push16(&mut v, 1); // idDelta
        push16(&mut v, 0); // idRangeOffset
        assert_eq!(v.len(), 48);
        v.extend_from_slice(&[0; 8]); // 对齐到子表偏移 56
        push16(&mut v, 12);
        push16(&mut v, 0); // 保留位
        v.extend_from_slice(&28u32.to_be_bytes()); // 长度
        v.extend_from_slice(&0u32.to_be_bytes()); // 语言
        v.extend_from_slice(&1u32.to_be_bytes()); // 组数
        v.extend_from_slice(&0x1F600u32.to_be_bytes());
        v.extend_from_slice(&0x1F601u32.to_be_bytes());
        v.extend_from_slice(&7u32.to_be_bytes());
        assert_eq!(lookup(&v, 0x1F600).unwrap(), Some(7));
        assert_eq!(lookup(&v, 0x1F601).unwrap(), Some(8));
        assert_eq!(lookup(&v, 0x1F602).unwrap(), None);
        // BMP 的格式 4 子表仍然能当备胎吗：不能——全 Unicode 子表优先，它说没有就是没有。
        assert_eq!(lookup(&v, 0xFFFF).unwrap(), None);
    }

    /// 格式 0 与格式 6。
    #[test]
    fn format0_and_format6() {
        let mut v = Vec::new();
        push16(&mut v, 0);
        push16(&mut v, 1);
        push16(&mut v, 1);
        push16(&mut v, 0);
        v.extend_from_slice(&12u32.to_be_bytes());
        push16(&mut v, 0); // 格式 0
        push16(&mut v, 262); // 长度
        push16(&mut v, 0); // 语言
        v.extend_from_slice(&[0; 256]); // 256 项字形号
        let base = v.len() - 256;
        v[base + 65] = 9;
        assert_eq!(lookup(&v, 65).unwrap(), Some(9));
        assert_eq!(lookup(&v, 66).unwrap(), None);
        assert_eq!(lookup(&v, 300).unwrap(), None);
        let mut v = Vec::new();
        push16(&mut v, 0);
        push16(&mut v, 1);
        push16(&mut v, 3);
        push16(&mut v, 1);
        v.extend_from_slice(&12u32.to_be_bytes());
        push16(&mut v, 6); // 格式 6
        push16(&mut v, 16); // 长度
        push16(&mut v, 0); // 语言
        push16(&mut v, 0x4E00); // firstCode
        push16(&mut v, 2); // entryCount
        push16(&mut v, 30);
        push16(&mut v, 31);
        assert_eq!(lookup(&v, 0x4E00).unwrap(), Some(30));
        assert_eq!(lookup(&v, 0x4E01).unwrap(), Some(31));
        assert_eq!(lookup(&v, 0x4E02).unwrap(), None);
    }
    /// 格式 12 的起始字形号贴着 u32 上沿：加法溢出按坏表拒，不 panic、不回绕成一个小号。
    #[test]
    fn format12_start_glyph_near_u32_max_is_refused() {
        let mut t = Vec::new();
        for x in [0u16, 1, 3, 10] {
            t.extend_from_slice(&x.to_be_bytes());
        }
        t.extend_from_slice(&12u32.to_be_bytes());
        for x in [12u16, 0u16] {
            t.extend_from_slice(&x.to_be_bytes());
        }
        t.extend_from_slice(&28u32.to_be_bytes());
        t.extend_from_slice(&0u32.to_be_bytes());
        t.extend_from_slice(&1u32.to_be_bytes());
        t.extend_from_slice(&0x41u32.to_be_bytes());
        t.extend_from_slice(&0x5Au32.to_be_bytes());
        t.extend_from_slice(&0xFFFF_FFF0u32.to_be_bytes());
        assert_eq!(lookup(&t, 0x40), Ok(None), "区间之外");
        assert_eq!(lookup(&t, 0x41), Ok(None), "字形号装不进 u16：没有映射");
        assert_eq!(lookup(&t, 0x50), Ok(None));
        assert_eq!(lookup(&t, 0x51), Err(FontError::BadTable("cmap")), "再加 16 就溢出");
        assert_eq!(lookup(&t, 0x5A), Err(FontError::BadTable("cmap")));
    }
}
