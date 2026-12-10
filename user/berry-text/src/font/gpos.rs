//! 字形定位表（`GPOS`）里的成对调整，加上旧式字距表（`kern`）。
//!
//! 排面只问一件事：两字形并排时，前一个的推进量该加多少（负数是收紧）。
//! 本模块的答数出自两处——`GPOS` 里标签为 `kern` 的特性所指的成对调整
//! 子表（取首字形的横向推进量修正；经「扩展」子表转指的也算），与旧式
//! `kern` 表里横向、格式零的配对值。两处都有时只用 `GPOS`（OpenType 的
//! 惯例：新表在，旧表只留给不认新表的软件）。
//!
//! 不在范围里：单字形调整、依附定位（重音贴字母一类）、按上下文与链式上下
//! 文的调整、设备表（按像素大小修正的小表）、纵向排版。查不到就是 0，
//! 字距按推进量排。
//!
//! 定位表是辅助数据，畸形了不算字库坏——解析不出就当没有这张表。表是
//! 外部数据，读取一律经边界检查的读取器，下标取值前先核界。

use crate::font::FontError;
use crate::reader::Rd;

/// 取用的特性标签。
const KERN: &[u8; 4] = b"kern";
/// 纳入的成对调整子表数上限。
const MAX_SUBS: usize = 32;
/// 纳入的查找表数上限。
const MAX_LOOKUPS: usize = 32;
/// 纳入的特性数上限。
const MAX_FEATURES: usize = 16;
/// 解析时走访的特性下标总量上限（畸形表里的计数可以到六万多）。
const MAX_FEATURE_REFS: usize = 4096;
/// 没有必选特性。
const NO_FEATURE: u16 = 0xFFFF;

/// 成对调整的查找类型（`GPOS` 的 2 号）与扩展查找类型（9 号）。
const PAIR: u16 = 2;
const EXTENSION: u16 = 9;
/// 值格式里「首字形横向推进量」那一位。
const X_ADVANCE: u16 = 1 << 2;

/// 解析后的定位表：只留字距要用的那几张子表。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gpos<'a> {
    t: &'a [u8],
    /// 成对调整子表：表内字节偏移（扩展形已解到真子表）与所属查找表的
    /// 序号——按纳入的先后递增。
    subs: [(u32, u16); MAX_SUBS],
    n: u8,
}

impl<'a> Gpos<'a> {
    /// 读表头，把 `kern` 特性所指的成对调整子表解出来。版本号不对即返错
    /// （调用方当没有这张表）；目录读坏了带着已经解出的部分收工。
    pub fn parse(t: &'a [u8]) -> Result<Gpos<'a>, FontError> {
        let mut r = Rd::new(t);
        if r.u16()? != 1 {
            return Err(FontError::BadTable("GPOS"));
        }
        r.skip(2)?; // 次版本号
        let script_off = usize::from(r.u16()?);
        let feature_off = usize::from(r.u16()?);
        let lookup_off = usize::from(r.u16()?);
        let mut g = Gpos { t, subs: [(0, 0); MAX_SUBS], n: 0 };
        let _ = g.collect(script_off, feature_off, lookup_off);
        Ok(g)
    }

    /// 一张成对调整子表都没有（没有 `kern` 特性，或都读不出来）。
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// 两字形的字距（设计单位）：各查找表的调整量相加；同一查找表里头一个
    /// 命中的子表说话，它后面的子表不再看。
    pub fn kern(&self, prev: u16, next: u16) -> i16 {
        let n = usize::from(self.n);
        let mut sum = 0i32;
        let mut i = 0usize;
        while i < n {
            let group = self.subs[i].1;
            let mut hit = false;
            while i < n && self.subs[i].1 == group {
                if !hit {
                    if let Some(v) = self.pair(self.subs[i].0, prev, next) {
                        sum += i32::from(v);
                        hit = true;
                    }
                }
                i += 1;
            }
        }
        sum.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
    }

    /// 走目录：文字系统 → 语言系统 → 特性（只留 `kern`）→ 查找表 → 子表。
    fn collect(&mut self, script_off: usize, feature_off: usize, lookup_off: usize) -> Result<(), FontError> {
        let t = self.t;
        let mut feats = [0usize; MAX_FEATURES];
        let mut n_feats = 0usize;
        let mut refs_left = MAX_FEATURE_REFS;
        let mut s = Rd::new(t).at(script_off);
        let n_scripts = s.u16()?;
        'scripts: for _ in 0..n_scripts {
            s.skip(4)?; // 文字系统标签
            let script = script_off + usize::from(s.u16()?);
            let mut sc = Rd::new(t).at(script);
            let default = usize::from(sc.u16()?);
            let n_lang = sc.u16()?;
            for i in 0..=n_lang {
                // 第零轮是缺省语言系统，其后各轮是记录里的语言系统（偏移相对文字系统表）。
                let off = if i == 0 { script + default } else { script + usize::from({ sc.skip(4)?; sc.u16()? }) };
                if off == 0 {
                    continue;
                }
                let mut ls = Rd::new(t).at(off);
                ls.skip(2)?; // lookupOrder
                let required = ls.u16()?;
                let n = ls.u16()?;
                if required != NO_FEATURE {
                    if refs_left == 0 {
                        break 'scripts;
                    }
                    refs_left -= 1;
                    note_feature(t, feature_off, required, &mut feats, &mut n_feats)?;
                }
                for _ in 0..n {
                    if refs_left == 0 {
                        break 'scripts;
                    }
                    refs_left -= 1;
                    let idx = ls.u16()?;
                    note_feature(t, feature_off, idx, &mut feats, &mut n_feats)?;
                }
            }
        }
        let mut lookups = [0usize; MAX_LOOKUPS];
        let mut n_lookups = 0usize;
        'features: for f in &feats[..n_feats] {
            let mut fr = Rd::new(t).at(*f);
            fr.skip(2)?; // featureParams
            let n = fr.u16()?;
            for _ in 0..n {
                let idx = usize::from(fr.u16()?);
                let slot = lookup_off + 2 + 2 * idx;
                let at = lookup_off + usize::from(Rd::new(t).at(slot).u16()?);
                // 同一张查找表被几个特性同引：只按头一次的先后算。
                if lookups[..n_lookups].contains(&at) {
                    continue;
                }
                if n_lookups == MAX_LOOKUPS {
                    break 'features;
                }
                self.add_lookup(at, n_lookups as u16)?;
                lookups[n_lookups] = at;
                n_lookups += 1;
            }
        }
        Ok(())
    }

    /// 一张查找表的各子表：成对调整直接纳入，扩展形解到真子表再纳入，别的类型不管。
    fn add_lookup(&mut self, at: usize, group: u16) -> Result<(), FontError> {
        let t = self.t;
        let mut l = Rd::new(t).at(at);
        let kind = l.u16()?;
        l.skip(2)?; // lookupFlag
        let n = l.u16()?;
        for _ in 0..n {
            let sub = at + usize::from(l.u16()?);
            match kind {
                PAIR => self.add_sub(sub, group),
                EXTENSION => {
                    let mut e = Rd::new(t).at(sub);
                    if e.u16()? == 1 && e.u16()? == PAIR {
                        self.add_sub(sub + e.u32()? as usize, group);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn add_sub(&mut self, at: usize, group: u16) {
        if self.n as usize == MAX_SUBS || at > self.t.len() {
            return;
        }
        self.subs[usize::from(self.n)] = (at as u32, group);
        self.n += 1;
    }

    /// 一张成对调整子表里这一对的推进量修正；这张子表不管这一对时返 `None`。
    fn pair(&self, off: u32, prev: u16, next: u16) -> Option<i16> {
        let t = self.t;
        let base = off as usize;
        let mut r = Rd::new(t).at(base);
        let fmt = r.u16().ok()?;
        let coverage = base + usize::from(r.u16().ok()?);
        let vf1 = r.u16().ok()?;
        let vf2 = r.u16().ok()?;
        if fmt == 1 {
            let count = usize::from(r.u16().ok()?);
            let i = coverage_index(t, coverage, prev)?;
            if i >= count {
                return None;
            }
            // 配值集的偏移在十字节的表头之后、相对子表起点；集内按第二字形升序。
            let set = base + usize::from(Rd::new(t).at(base + 10 + 2 * i).u16().ok()?);
            let n = usize::from(Rd::new(t).at(set).u16().ok()?);
            let rec = 2 + value_size(vf1) + value_size(vf2);
            let (mut lo, mut hi) = (0usize, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                match Rd::new(t).at(set + 2 + mid * rec).u16() {
                    Ok(g) if g < next => lo = mid + 1,
                    Ok(_) => hi = mid,
                    Err(_) => return None,
                }
            }
            if lo == n || Rd::new(t).at(set + 2 + lo * rec).u16().ok()? != next {
                return None;
            }
            x_advance(t, set + 2 + lo * rec + 2, vf1)
        } else if fmt == 2 {
            // 首字形得在覆盖表里——类配的值阵对不在覆盖范围里的首字形不生效。
            coverage_index(t, coverage, prev)?;
            let class_def1 = base + usize::from(r.u16().ok()?);
            let class_def2 = base + usize::from(r.u16().ok()?);
            let n1 = usize::from(r.u16().ok()?);
            let n2 = usize::from(r.u16().ok()?);
            let c1 = class_index(t, class_def1, prev)?;
            let c2 = class_index(t, class_def2, next)?;
            if c1 >= n1 || c2 >= n2 {
                return None;
            }
            x_advance(t, base + 16 + (c1 * n2 + c2) * (value_size(vf1) + value_size(vf2)), vf1)
        } else {
            None
        }
    }
}

/// 语言系统引用了一个特性下标：标签是 `kern` 就把它的特性表位置记下（已记过的不重复）。
fn note_feature(
    t: &[u8],
    feature_off: usize,
    idx: u16,
    feats: &mut [usize; MAX_FEATURES],
    n_feats: &mut usize,
) -> Result<(), FontError> {
    let mut f = Rd::new(t).at(feature_off + 2 + 6 * usize::from(idx));
    let tag = f.bytes(4)?;
    let off = usize::from(f.u16()?);
    if tag != KERN || off == 0 {
        return Ok(());
    }
    let at = feature_off + off;
    if feats[..*n_feats].contains(&at) {
        return Ok(());
    }
    if *n_feats < MAX_FEATURES {
        feats[*n_feats] = at;
        *n_feats += 1;
    }
    Ok(())
}

/// 值格式的字节数：低八位里每一位是一个 2 字节的项（四个数值加四个设备表偏移）。
fn value_size(vf: u16) -> usize {
    2 * (vf & 0xFF).count_ones() as usize
}

/// 值记录里首字形的横向推进量；值格式里没有这一项时按 0 算。
fn x_advance(t: &[u8], at: usize, vf: u16) -> Option<i16> {
    if vf & X_ADVANCE == 0 {
        return Some(0);
    }
    let skip = value_size(vf & (X_ADVANCE - 1));
    Rd::new(t).at(at + skip).i16().ok()
}

/// 字形在覆盖表里的下标；不在覆盖范围返 `None`。
fn coverage_index(t: &[u8], at: usize, g: u16) -> Option<usize> {
    let mut r = Rd::new(t).at(at);
    let fmt = r.u16().ok()?;
    let n = usize::from(r.u16().ok()?);
    let (mut lo, mut hi) = (0usize, n);
    match fmt {
        1 => {
            while lo < hi {
                let mid = (lo + hi) / 2;
                match Rd::new(t).at(at + 4 + 2 * mid).u16() {
                    Ok(x) if x < g => lo = mid + 1,
                    Ok(_) => hi = mid,
                    Err(_) => return None,
                }
            }
            if lo == n || Rd::new(t).at(at + 4 + 2 * lo).u16().ok()? != g {
                return None;
            }
            Some(lo)
        }
        2 => {
            // 各区间按起点升序：找起点不大于 g 的末一个区间，再核终点。
            while lo < hi {
                let mid = (lo + hi) / 2;
                match Rd::new(t).at(at + 4 + 6 * mid).u16() {
                    Ok(s) if s <= g => lo = mid + 1,
                    Ok(_) => hi = mid,
                    Err(_) => return None,
                }
            }
            if lo == 0 {
                return None;
            }
            let range = at + 4 + 6 * (lo - 1);
            let (start, end, first) = (Rd::new(t).at(range).u16().ok()?, Rd::new(t).at(range + 2).u16().ok()?, usize::from(Rd::new(t).at(range + 4).u16().ok()?));
            (g <= end).then(|| first + usize::from(g) - usize::from(start))
        }
        _ => None,
    }
}

/// 字形的类号；类定义表读不了返 `None`（不在类定义里的字形是零类）。
fn class_index(t: &[u8], at: usize, g: u16) -> Option<usize> {
    let mut r = Rd::new(t).at(at);
    let fmt = r.u16().ok()?;
    if fmt == 1 {
        let start = r.u16().ok()?;
        let count = r.u16().ok()?;
        if g < start || g - start >= count {
            return Some(0);
        }
        Some(usize::from(Rd::new(t).at(at + 6 + 2 * usize::from(g - start)).u16().ok()?))
    } else if fmt == 2 {
        let n = usize::from(r.u16().ok()?);
        let (mut lo, mut hi) = (0usize, n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            match Rd::new(t).at(at + 4 + 6 * mid).u16() {
                Ok(s) if s <= g => lo = mid + 1,
                Ok(_) => hi = mid,
                Err(_) => return None,
            }
        }
        if lo == 0 {
            return Some(0);
        }
        let range = at + 4 + 6 * (lo - 1);
        let end = Rd::new(t).at(range + 2).u16().ok()?;
        Some(if g <= end { usize::from(Rd::new(t).at(range + 4).u16().ok()?) } else { 0 })
    } else {
        None
    }
}

/// 旧式字距表（`kern`，微软的零号版本）里这一对的字距：横向、格式零的各
/// 子表的配对值相加；其余格式与纵向子表不认。
pub fn legacy_kern(t: &[u8], prev: u16, next: u16) -> i16 {
    let mut r = Rd::new(t);
    let (Ok(version), Ok(n_tables)) = (r.u16(), r.u16()) else {
        return 0;
    };
    // 苹果的旧版本把版本号写成定点数（头两字节是零）：不认。
    if version != 0 {
        return 0;
    }
    let mut sum = 0i32;
    let mut p = 4usize;
    for _ in 0..n_tables {
        let mut s = Rd::new(t).at(p);
        let (Ok(_version), Ok(len), Ok(coverage), Ok(n_pairs)) = (s.u16(), s.u16(), s.u16(), s.u16()) else {
            break;
        };
        // 格式在高字节，最低位是横向标记。
        if coverage >> 8 == 0 && coverage & 1 != 0 {
            let (rec, base) = (6usize, p + 14);
            let (mut lo, mut hi) = (0usize, usize::from(n_pairs));
            while lo < hi {
                let mid = (lo + hi) / 2;
                match (Rd::new(t).at(base + mid * rec).u16(), Rd::new(t).at(base + mid * rec + 2).u16()) {
                    (Ok(l), Ok(g)) if (l, g) < (prev, next) => lo = mid + 1,
                    (Ok(_), Ok(_)) => hi = mid,
                    _ => return sum.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
                }
            }
            let at = base + lo * rec;
            if lo < usize::from(n_pairs)
                && Rd::new(t).at(at).u16() == Ok(prev)
                && Rd::new(t).at(at + 2).u16() == Ok(next)
            {
                if let Ok(v) = Rd::new(t).at(at + 4).i16() {
                    sum += i32::from(v);
                }
            }
        }
        // 子表长度不足表头十四字节即畸形：到此为止。
        if len < 14 {
            break;
        }
        p += usize::from(len);
        if p > t.len() {
            break;
        }
    }
    sum.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push16(v: &mut Vec<u8>, x: i32) {
        v.extend_from_slice(&(x as u16).to_be_bytes());
    }

    /// 回填一个相对偏移：`hole` 是那个两字节槽的位置，`base` 是相对起点，
    /// `at` 是目标的位置。
    fn patch(v: &mut [u8], hole: usize, base: usize, at: usize) {
        v[hole..hole + 2].copy_from_slice(&((at - base) as u16).to_be_bytes());
    }

    /// 成对调整格式一：首字形各有一个配值集，集内按第二字形升序。每个记录
    /// 的值按 `vf` 里置位的次序列出（只含位 0 到 3 的四项）。返回覆盖表偏移
    /// 的槽位与子表起点（覆盖表排在各子表之后，由调用方回填）。
    fn pair_pos1(v: &mut Vec<u8>, vf: u16, pairs: &[(u16, &[(u16, &[i16])])]) -> (usize, usize) {
        let at = v.len();
        push16(v, 1);
        let hole = v.len();
        push16(v, 0);
        push16(v, vf as i32);
        push16(v, 0);
        push16(v, pairs.len() as i32);
        let mut holes = Vec::new();
        for _ in pairs {
            holes.push(v.len());
            push16(v, 0);
        }
        for (i, (_, recs)) in pairs.iter().enumerate() {
            let set = v.len();
            patch(v, holes[i], at, set);
            push16(v, recs.len() as i32);
            for (g, vals) in recs.iter() {
                push16(v, *g as i32);
                for x in vals.iter() {
                    push16(v, *x as i32);
                }
            }
        }
        (hole, at)
    }

    /// 成对调整格式二：两个类定义、类配的值阵（两行两列，值阵里只有首字形
    /// 的推进量）。类定义一是格式一（0x41 归一类），类定义二是格式二
    /// （0x56、0x57 归一类）；零类配是 −5，覆盖表里没有的首字形不吃这笔。
    fn pair_pos2(v: &mut Vec<u8>) -> (usize, usize) {
        let at = v.len();
        push16(v, 2);
        let hole = v.len();
        push16(v, 0);
        push16(v, X_ADVANCE as i32);
        push16(v, 0);
        let (h1, h2) = (v.len(), v.len() + 2);
        push16(v, 0);
        push16(v, 0);
        push16(v, 2);
        push16(v, 2);
        for x in [-5, 0, -90, -70] {
            push16(v, x);
        }
        let c1 = v.len();
        patch(v, h1, at, c1);
        push16(v, 1);
        push16(v, 0x41);
        push16(v, 1);
        push16(v, 1);
        let c2 = v.len();
        patch(v, h2, at, c2);
        push16(v, 2);
        push16(v, 1);
        push16(v, 0x56);
        push16(v, 0x57);
        push16(v, 1);
        (hole, at)
    }

    /// 扩展子表转指一张成对调整格式一（值格式带首字形的横向位移与推进量）。
    fn extension(v: &mut Vec<u8>) -> (usize, usize) {
        let e = v.len();
        push16(v, 1);
        push16(v, PAIR as i32);
        let h = v.len();
        v.extend_from_slice(&[0; 4]);
        let at = v.len();
        v[h..h + 4].copy_from_slice(&((at - e) as u32).to_be_bytes());
        push16(v, 1);
        let hole = v.len();
        push16(v, 0);
        push16(v, (X_ADVANCE | 1) as i32);
        push16(v, 0);
        push16(v, 2); // 配值集个数
        let mut holes = Vec::new();
        for _ in 0..2 {
            holes.push(v.len());
            push16(v, 0);
        }
        let recs: [&[(u16, &[i16])]; 2] = [&[(0x57, &[3, -20])], &[(0x41, &[0, -15])]];
        for (i, rs) in recs.iter().enumerate() {
            let set = v.len();
            patch(v, holes[i], at, set);
            push16(v, rs.len() as i32);
            for (g, vals) in rs.iter() {
                push16(v, *g as i32);
                for x in vals.iter() {
                    push16(v, *x as i32);
                }
            }
        }
        (hole, at)
    }

    /// 手拼一张定位表：一个文字系统，缺省语言系统引特性 0 与 1，另一个语言
    /// 系统以必选特性引特性 2。特性 0 与 2 是 `kern`（各引一张查找表），特性
    /// 1 是 `liga`。查找表 0 是成对调整（格式一加格式二两子表），查找表 1
    /// 经扩展子表转成对调整，查找表 2 是成对调整但没有特性引它，查找表 3
    /// 是依附定位。覆盖表里有字形 0x41 与 0x57。
    fn build() -> Vec<u8> {
        let mut v = Vec::new();
        push16(&mut v, 1);
        push16(&mut v, 0);
        let (h_script, h_feature, h_lookup) = (v.len(), v.len() + 2, v.len() + 4);
        v.extend_from_slice(&[0; 6]);
        let script_list = v.len();
        push16(&mut v, 1);
        v.extend_from_slice(b"DFLT");
        let h_script_rec = v.len();
        push16(&mut v, 0);
        let script = v.len();
        patch(&mut v, h_script_rec, script_list, script);
        let h_default = v.len();
        push16(&mut v, 0);
        push16(&mut v, 1);
        v.extend_from_slice(b"ABC ");
        let h_lang2 = v.len();
        push16(&mut v, 0);
        let lang = v.len();
        patch(&mut v, h_default, script, lang);
        push16(&mut v, 0);
        push16(&mut v, 0xFFFF);
        push16(&mut v, 2);
        push16(&mut v, 0);
        push16(&mut v, 1);
        let lang2 = v.len();
        patch(&mut v, h_lang2, script, lang2);
        push16(&mut v, 0);
        push16(&mut v, 2);
        push16(&mut v, 0);
        // 特性目录：三条记录连排，三张特性表另放。
        let feature_list = v.len();
        push16(&mut v, 3);
        let specs: [(&[u8; 4], i32); 3] = [(b"kern", 0), (b"liga", 3), (b"kern", 1)];
        let mut feature_holes = Vec::new();
        for (tag, _) in specs {
            v.extend_from_slice(tag);
            feature_holes.push(v.len());
            push16(&mut v, 0);
        }
        for (i, (_, lookup)) in specs.iter().enumerate() {
            let at = v.len();
            patch(&mut v, feature_holes[i], feature_list, at);
            push16(&mut v, 0); // featureParams
            push16(&mut v, 1); // 查找表个数
            push16(&mut v, *lookup);
        }
        let lookup_list = v.len();
        push16(&mut v, 4);
        let mut lookup_holes = Vec::new();
        for _ in 0..4 {
            lookup_holes.push(v.len());
            push16(&mut v, 0);
        }
        // 各查找表：类型与子表种类（1 = 格式一，2 = 格式二，3 = 没被引的格式一，9 = 扩展，0 = 哑的依附定位）。
        struct Pending {
            hole: usize,
            base: usize,
            what: u8,
        }
        let specs: [(u16, &[u8]); 4] = [(PAIR, &[1, 2]), (EXTENSION, &[9]), (PAIR, &[3]), (4, &[0])];
        let mut pend = Vec::new();
        for (i, (kind, subs)) in specs.iter().enumerate() {
            let at = v.len();
            patch(&mut v, lookup_holes[i], lookup_list, at);
            push16(&mut v, *kind as i32);
            push16(&mut v, 0);
            push16(&mut v, subs.len() as i32);
            for what in subs.iter() {
                pend.push(Pending { hole: v.len(), base: at, what: *what });
                push16(&mut v, 0);
            }
        }
        // 偏移是无符号的：覆盖表排在各子表之后，各子表里的偏移最后回填。
        let mut cov_holes = Vec::new();
        for p in &pend {
            let at = v.len();
            patch(&mut v, p.hole, p.base, at);
            cov_holes.push(match p.what {
                1 => pair_pos1(
                    &mut v,
                    X_ADVANCE,
                    &[(0x41, &[(0x54, &[-40]), (0x56, &[-60])]), (0x57, &[(0x6F, &[-30])])],
                ),
                2 => pair_pos2(&mut v),
                3 => pair_pos1(&mut v, X_ADVANCE, &[(0x57, &[(0x6F, &[-999])])]),
                9 => extension(&mut v),
                _ => {
                    v.extend_from_slice(&[0; 12]);
                    continue;
                }
            });
        }
        let cov = v.len();
        for (hole, base) in cov_holes {
            patch(&mut v, hole, base, cov);
        }
        push16(&mut v, 1);
        push16(&mut v, 2);
        push16(&mut v, 0x41);
        push16(&mut v, 0x57);
        v[h_script..h_script + 2].copy_from_slice(&(script_list as u16).to_be_bytes());
        v[h_feature..h_feature + 2].copy_from_slice(&(feature_list as u16).to_be_bytes());
        v[h_lookup..h_lookup + 2].copy_from_slice(&(lookup_list as u16).to_be_bytes());
        v
    }

    const A: u16 = 0x41;
    const T: u16 = 0x54;
    const V: u16 = 0x56;
    const W: u16 = 0x57;
    const O: u16 = 0x6F;

    // —— 各查找表相加；同一查找表里头一个命中的子表说话 ——
    #[test]
    fn pair_adjustment_across_lookups() {
        let t = build();
        let g = Gpos::parse(&t).unwrap();
        assert!(!g.is_empty());
        // 查找表 0 的格式一。
        assert_eq!(g.kern(A, V), -60);
        // 格式二里 (A, T) 的类配查得到，但同一查找表的格式一已经命中：不叠加。
        assert_eq!(g.kern(A, T), -40);
        // 格式一不管，轮到格式二；查找表 1（经扩展）再加一笔。
        assert_eq!(g.kern(A, W), -70 - 20);
        // 格式二的零类配 −5：首字形 0x57 在覆盖表里，吃；查找表 1（经扩展）再加一笔。
        assert_eq!(g.kern(W, A), -5 - 15);
        assert_eq!(g.kern(W, O), -30, "没有特性引的查找表 2 不生效");
        assert_eq!(g.kern(W, V), 0);
        // 首字形 0x54 不在格式二的覆盖表里：类配查得到也不吃。
        assert_eq!(g.kern(T, O), 0);
    }

    // —— 只认被语言系统引到的 kern 特性；没有就当空表 ——
    #[test]
    fn only_referenced_kern_features_apply() {
        let mut t = build();
        // 特性目录里的 kern 标签全改成 liga：一张子表都纳入不了。
        let feature_list = usize::from(u16::from_be_bytes([t[6], t[7]])); // 表头里的特性目录偏移
        for i in 0..3 {
            let at = feature_list + 2 + 6 * i;
            if &t[at..at + 4] == b"kern" {
                t[at..at + 4].copy_from_slice(b"liga");
            }
        }
        let g = Gpos::parse(&t).unwrap();
        assert!(g.is_empty());
        assert_eq!(g.kern(A, V), 0);
        // 版本号不对：报错。
        let mut bad = build();
        bad[0] = 2;
        assert_eq!(Gpos::parse(&bad), Err(FontError::BadTable("GPOS")));
    }

    // —— 逐字节截断与随机破坏：版本头之外都不算错，也绝不 panic ——
    #[test]
    fn table_never_panics_on_corruption() {
        let t = build();
        let mut hits = 0u32;
        for cut in 0..=t.len() {
            let g = Gpos::parse(&t[..cut]);
            assert_eq!(cut < 10, g.is_err(), "只有十字节的表头读不出来才算错：{}", cut);
            if let Ok(g) = g {
                hits += u32::from(g.kern(A, V) == -60);
                let _ = g.kern(W, A);
            }
        }
        assert!(hits > 0);
        let mut seed = 0x600D_F00Du64;
        for _ in 0..20000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let mut m = t.clone();
            for _ in 0..4 {
                let i = (seed >> 33) as usize % m.len();
                m[i] = (seed >> 13) as u8;
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(7919);
            }
            if let Ok(g) = Gpos::parse(&m) {
                let _ = g.kern((seed >> 40) as u16, (seed >> 48) as u16);
            }
        }
    }

    /// 手拼一张旧式字距表：三个子表——横向格式零、纵向格式零（不认）、
    /// 横向格式二（不认）。
    fn legacy() -> Vec<u8> {
        let mut v = Vec::new();
        push16(&mut v, 0);
        push16(&mut v, 3);
        // 横向格式零：表头十四字节，配对按 (左, 右) 升序。
        let recs: [(u16, u16, i32); 3] = [(A, T, -40), (A, V, -60), (W, O, -30)];
        push16(&mut v, 0);
        push16(&mut v, 14 + 6 * recs.len() as i32);
        push16(&mut v, 0x0001);
        push16(&mut v, recs.len() as i32);
        v.extend_from_slice(&[0; 6]);
        for (l, r, x) in recs {
            push16(&mut v, l as i32);
            push16(&mut v, r as i32);
            push16(&mut v, x);
        }
        // 纵向格式零：同一对给个夸张值。
        push16(&mut v, 0);
        push16(&mut v, 20);
        push16(&mut v, 0x0000);
        push16(&mut v, 1);
        v.extend_from_slice(&[0; 6]);
        push16(&mut v, A as i32);
        push16(&mut v, V as i32);
        push16(&mut v, -999);
        // 横向格式二。
        push16(&mut v, 0);
        push16(&mut v, 14);
        push16(&mut v, 0x0201);
        push16(&mut v, 0);
        v.extend_from_slice(&[0; 6]);
        v
    }

    // —— 旧式字距表：只取横向格式零 ——
    #[test]
    fn legacy_kern_table() {
        let t = legacy();
        assert_eq!(legacy_kern(&t, A, V), -60);
        assert_eq!(legacy_kern(&t, A, T), -40);
        assert_eq!(legacy_kern(&t, T, V), 0);
        assert_eq!(legacy_kern(&t, A, O), 0);
        for cut in 0..t.len() {
            let _ = legacy_kern(&t[..cut], A, V);
        }
        assert_eq!(legacy_kern(&[], A, V), 0);
        // 苹果的定点版本号：不认。
        let aat = [0u8, 1, 0, 0, 0, 0, 0, 1, 0xFF, 0xFF];
        assert_eq!(legacy_kern(&aat, A, V), 0);
    }

    // —— 值记录的取位：推进量前面有几项就跳过几项 ——
    #[test]
    fn value_record_field_skip() {
        let t = [0x11, 0x22, 0x33, 0x44, 0xFF, 0xFE, 0x03, 0x00];
        // 四项都有：推进量是第三项。
        assert_eq!(x_advance(&t, 0, 0x000F), Some(-2));
        // 只有位移两项：没有推进量，按 0。
        assert_eq!(x_advance(&t, 0, 0x0003), Some(0));
        assert_eq!(x_advance(&t, 0, 0), Some(0));
        // 只有推进量：第一项。
        assert_eq!(x_advance(&t, 0, X_ADVANCE), Some(0x1122u16 as i16));
        assert_eq!(value_size(0x000F), 8);
        assert_eq!(value_size(0x0010), 2, "设备表的偏移也是两字节一项");
    }

}
