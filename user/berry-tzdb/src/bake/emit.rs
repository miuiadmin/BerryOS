//! 写出读面的 v1 布局：一组 [`RawZone`] → 字节。布局写在 `crate` 的头注里，这里是它的另一半。
//!
//! 跳变、类型下标与类型三个段是全表共用的池：跳变表与类型完全相同的时区共用同一段（别名、
//! 规则相同的一族只多一项目录与一个名字）；规则串与时区名各去重一次。时区按名字的字节序
//! 排列。整张表补零到 [`PAGE`] 的整倍数，头部记补零之前的字节数。

use std::collections::BTreeMap;

use super::tzif::RawZone;
use super::{BakeError, BakeResult};
use crate::{HEADER, MAGIC, PAGE, TRANSITIONS_MAX, TYPE_ENTRY, VERSION, ZONES_MAX, ZONE_ENTRY};

/// 这次出表的读数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmitStats {
    /// 时区数（目录项数）。
    pub zones: usize,
    /// 互不相同的跳变表数（池里实际存了几份）。
    pub tables: usize,
    /// 跳变总条数（按池算，共用的只算一次）。
    pub transitions: usize,
    /// 页填充之前与整张表的字节数。
    pub used: usize,
    pub total: usize,
}

struct DirEntry {
    name_off: usize,
    times_off: usize,
    idx_off: usize,
    cnt: usize,
    types_off: usize,
    types_cnt: usize,
    pre_type: u8,
    rule_off: usize,
}

fn intern(map: &mut BTreeMap<Vec<u8>, usize>, pool: &mut Vec<u8>, s: &[u8]) -> usize {
    if let Some(&off) = map.get(s) {
        return off;
    }
    let off = pool.len();
    pool.extend_from_slice(s);
    pool.push(0);
    map.insert(s.to_vec(), off);
    off
}

/// 出表。`zones` 会被按名字排序（原地）。`version` 是烘表用的 tzdata 版本（如 `2026f`）。
pub fn emit(zones: &mut [RawZone], version: &str) -> BakeResult<(Vec<u8>, EmitStats)> {
    if zones.len() > ZONES_MAX {
        return Err(BakeError::Name);
    }
    zones.sort_by(|a, b| a.name.cmp(&b.name));
    let vb = version.trim().as_bytes();
    if vb.is_empty() || vb.len() > 15 || !vb.iter().all(|b| b.is_ascii_alphanumeric()) {
        return Err(BakeError::Version);
    }

    let mut times_pool: Vec<u8> = Vec::new();
    let mut idx_pool: Vec<u8> = Vec::new();
    let mut types_pool: Vec<u8> = Vec::new();
    let mut strs: Vec<u8> = vec![0]; // 偏移 0 是空串：给「没有规则」的时区用。
    let mut seen: BTreeMap<Vec<u8>, (usize, usize)> = BTreeMap::new();
    let mut names: BTreeMap<Vec<u8>, usize> = BTreeMap::new();
    let mut rules: BTreeMap<Vec<u8>, usize> = BTreeMap::new();
    let mut dir: Vec<DirEntry> = Vec::with_capacity(zones.len());
    let mut prev: Option<Vec<u8>> = None;

    for z in zones.iter() {
        if z.name.is_empty() || z.name.len() > 127 || z.name.contains(&0) || z.name.contains(&b'\n') {
            return Err(BakeError::Name);
        }
        if prev.as_deref() == Some(&z.name[..]) {
            return Err(BakeError::Name);
        }
        prev = Some(z.name.clone());
        if z.types.is_empty() || z.types.len() > 256 || z.pre_type as usize >= z.types.len() {
            return Err(BakeError::Range);
        }
        let mut times = Vec::with_capacity(z.trans.len() * crate::TIME_ENTRY);
        let mut idxs = Vec::with_capacity(z.trans.len());
        let mut last: Option<i64> = None;
        for &(at, i) in &z.trans {
            if at < 0 || i as usize >= z.types.len() || last.map_or(false, |l| at < l) {
                return Err(BakeError::Range);
            }
            last = Some(at);
            times.extend_from_slice(&at.to_le_bytes());
            idxs.push(i);
        }
        let mut types = Vec::with_capacity(z.types.len() * TYPE_ENTRY);
        for &(utoff, dst) in &z.types {
            types.extend_from_slice(&utoff.to_le_bytes());
            types.push(dst as u8);
            types.push(0);
        }
        let mut key = Vec::new();
        key.extend_from_slice(&(times.len() as u32).to_le_bytes());
        key.extend_from_slice(&times);
        key.extend_from_slice(&idxs);
        key.extend_from_slice(&types);
        let (times_off, idx_off) = match seen.get(&key) {
            Some(&offs) => offs,
            None => {
                let offs = (times_pool.len(), idx_pool.len());
                times_pool.extend_from_slice(&times);
                idx_pool.extend_from_slice(&idxs);
                seen.insert(key, offs);
                offs
            }
        };
        dir.push(DirEntry {
            name_off: intern(&mut names, &mut strs, &z.name),
            times_off,
            idx_off,
            cnt: z.trans.len(),
            types_off: types_pool.len(),
            types_cnt: z.types.len(),
            pre_type: z.pre_type,
            rule_off: intern(&mut rules, &mut strs, &z.rule),
        });
        types_pool.extend_from_slice(&types);
    }
    if times_pool.len() / crate::TIME_ENTRY > TRANSITIONS_MAX {
        return Err(BakeError::Range);
    }

    let dir_len = dir.len() * ZONE_ENTRY;
    let times_off = HEADER + dir_len;
    let idx_off = times_off + times_pool.len();
    let types_off = idx_off + idx_pool.len();
    let strs_off = types_off + types_pool.len();
    let version_off = intern(&mut BTreeMap::new(), &mut strs, vb);
    let used = strs_off + strs.len();
    if used > u32::MAX as usize {
        return Err(BakeError::Range);
    }

    let mut out = Vec::with_capacity(used.div_ceil(PAGE) * PAGE);
    let u32s = |out: &mut Vec<u8>, vals: &[usize]| {
        for &v in vals {
            out.extend_from_slice(&(v as u32).to_le_bytes());
        }
    };
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    u32s(&mut out, &[dir.len(), HEADER, times_off, times_pool.len(), idx_off, idx_pool.len()]);
    u32s(&mut out, &[types_off, types_pool.len(), strs_off, strs.len(), used]);
    u32s(&mut out, &[version_off]);
    out.extend_from_slice(&[0u8; 8]);
    debug_assert_eq!(out.len(), HEADER);
    for e in &dir {
        // 池里的相对偏移在这里换成整张表里的绝对偏移（读面的口径）。
        u32s(&mut out, &[e.name_off, e.times_off + times_off, e.idx_off + idx_off]);
        out.extend_from_slice(&(e.cnt as u16).to_le_bytes());
        u32s(&mut out, &[e.types_off + types_off]);
        out.push(e.types_cnt as u8);
        out.push(e.pre_type);
        u32s(&mut out, &[e.rule_off]);
    }
    out.extend_from_slice(&times_pool);
    out.extend_from_slice(&idx_pool);
    out.extend_from_slice(&types_pool);
    out.extend_from_slice(&strs);
    debug_assert_eq!(out.len(), used);
    while out.len() % PAGE != 0 {
        out.push(0);
    }
    let stats = EmitStats {
        zones: dir.len(),
        tables: seen.len(),
        transitions: times_pool.len() / crate::TIME_ENTRY,
        used,
        total: out.len(),
    };
    Ok((out, stats))
}
