//! TZif 文件（RFC 8536）→ [`RawZone`]：只读第二个数据块（64 位时刻）与脚部的规则串。
//!
//! 第一个数据块（32 位时刻）只用来定位第二个。只有 v1 形（没有第二个块）拒收——1970 年到
//! 2038 年之外的时刻它给不了。名称缩写、闰秒、标准/墙上与 UT/本地指示位都不读。
//!
//! 跳变只留 1970-01-01T00:00:00Z 起的（时刻是 8 字节，2038 年之后的照留）；「第一条跳变之前的
//! 类型」取 epoch 那一刻的类型——最后一条不晚于 0 的跳变的类型，没有这样的跳变就取第一个非
//! 夏令时类型（RFC 8536 §3.2 的口径），再没有就取第 0 个。

use super::{BakeError, BakeResult};
use crate::rule;

/// 构建器里一个时区的原样读数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawZone {
    /// IANA 名（快照里的成员名）。
    pub name: Vec<u8>,
    /// 跳变：(发生的 UTC 时刻〔秒，距 epoch；不早于 0〕, 其后的类型下标)，升序。2038 年之后数据
    /// 里排着的跳变照留——规则写不成一行 POSIX 串的时区会一直排到 2086 年。
    pub trans: Vec<(i64, u8)>,
    /// 类型：(偏移秒〔东正西负〕, 是否夏令时)。
    pub types: Vec<(i32, bool)>,
    /// 第一条跳变之前的类型下标。
    pub pre_type: u8,
    /// 脚部的规则串（可空）。
    pub rule: Vec<u8>,
}

struct Head {
    version: u8,
    isutcnt: usize,
    isstdcnt: usize,
    leapcnt: usize,
    timecnt: usize,
    typecnt: usize,
    charcnt: usize,
}

const COUNT_MAX: usize = 1 << 20;

fn head(b: &[u8], o: usize) -> BakeResult<Head> {
    let h = b.get(o..o + 44).ok_or(BakeError::Tzif)?;
    if &h[..4] != b"TZif" {
        return Err(BakeError::Tzif);
    }
    let be = |i: usize| -> BakeResult<usize> {
        let v = u32::from_be_bytes(h[i..i + 4].try_into().unwrap()) as usize;
        if v > COUNT_MAX {
            return Err(BakeError::Tzif);
        }
        Ok(v)
    };
    Ok(Head {
        version: h[4],
        isutcnt: be(20)?,
        isstdcnt: be(24)?,
        leapcnt: be(28)?,
        timecnt: be(32)?,
        typecnt: be(36)?,
        charcnt: be(40)?,
    })
}

/// 解析一个 TZif 文件。`name` 只用于错误信息与结果里的名字。
pub fn parse_tzif(name: &[u8], bytes: &[u8]) -> BakeResult<RawZone> {
    let h1 = head(bytes, 0)?;
    if h1.version == 0 {
        return Err(BakeError::Tzif);
    }
    let v1 = h1.timecnt * 5 + h1.typecnt * 6 + h1.charcnt + h1.leapcnt * 8 + h1.isstdcnt + h1.isutcnt;
    let o2 = 44 + v1;
    let h2 = head(bytes, o2)?;
    let mut p = o2 + 44;
    let mut take = |n: usize| -> BakeResult<&[u8]> {
        let s = bytes.get(p..p + n).ok_or(BakeError::Tzif)?;
        p += n;
        Ok(s)
    };
    if h2.typecnt == 0 || h2.typecnt > 256 || h2.timecnt > u32::MAX as usize {
        return Err(BakeError::Tzif);
    }
    let times_raw = take(h2.timecnt * 8)?;
    let idx = take(h2.timecnt)?;
    let types_raw = take(h2.typecnt * 6)?;
    take(h2.charcnt)?;
    take(h2.leapcnt * 12)?;
    take(h2.isstdcnt)?;
    take(h2.isutcnt)?;
    // 脚部：换行、规则串、换行。
    let rest = &bytes[p..];
    if rest.first() != Some(&b'\n') {
        return Err(BakeError::Tzif);
    }
    let end = rest[1..].iter().position(|&b| b == b'\n').ok_or(BakeError::Tzif)?;
    let rule = &rest[1..1 + end];
    if rule.len() > 128 || rule.contains(&0) {
        return Err(BakeError::Tzif);
    }
    if !rule.is_empty() && rule::parse(rule).is_err() {
        return Err(BakeError::Rule);
    }

    let types: Vec<(i32, bool)> = types_raw
        .chunks_exact(6)
        .map(|t| (i32::from_be_bytes(t[..4].try_into().unwrap()), t[4] != 0))
        .collect();
    let mut all: Vec<(i64, u8)> = Vec::with_capacity(h2.timecnt);
    let mut last: Option<i64> = None;
    for (k, raw) in times_raw.chunks_exact(8).enumerate() {
        let at = i64::from_be_bytes(raw.try_into().unwrap());
        if at < last.unwrap_or(i64::MIN) || idx[k] as usize >= types.len() {
            return Err(BakeError::Range);
        }
        last = Some(at);
        all.push((at, idx[k]));
    }
    // epoch 那一刻的类型。
    let pre_type = match all.iter().rposition(|&(at, _)| at <= 0) {
        Some(k) => all[k].1,
        None => types.iter().position(|(_, dst)| !dst).map_or(0, |k| k as u8),
    };
    let trans: Vec<(i64, u8)> = all.iter().filter(|&&(at, _)| at >= 0).map(|&(at, i)| (at, i)).collect();
    Ok(RawZone { name: name.to_vec(), trans, types, pre_type, rule: rule.to_vec() })
}
