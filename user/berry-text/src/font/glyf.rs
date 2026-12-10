//! TrueType 轮廓（`glyf` 加 `loca`）：简单字形的点表与复合字形的部件拼装。
//!
//! TrueType 的曲线是二次贝塞尔：点带「在曲线上」的标志，两个不在曲线上的
//! 点之间隐含一个在曲线上的中点（路径以半个设计单位计，这个中点因此精确）。
//!复合字形把别的字形按部件拼起来（偏移、
//! 缩放、二乘二矩阵），部件可以再嵌套——深度有帽，自引用与超帽即拒。
//!
//! 点匹配对齐（部件靠点号对齐而不是坐标偏移）是已废弃的罕见形，本库不
//! 支持：这样的部件按无偏移画在原点。

use alloc::vec::Vec;

#[cfg(test)]
use alloc::vec;

use crate::font::{FontError, Path, PathVerb};
use crate::reader::Rd;

/// 复合字形的嵌套深度帽。
const MAX_DEPTH: u8 = 8;
/// 一个字形的轮廓动词数帽（与 CFF 那边的 `VERBS_MAX` 同值）。深度有帽、部件数没有帽的
/// 话，轮廓动词数是「每层部件数的嵌套层次次方」——每层 2000 个部件嵌三层就是两百多亿。
const MAX_VERBS: usize = 65536;

/// `loca` 的两项：字形数据在 `glyf` 里的起止偏移（相等即空字形）。
fn loca_range(loca: &[u8], long: bool, gid: u16) -> Result<(usize, usize), FontError> {
    let r = Rd::new(loca);
    let g = usize::from(gid);
    if long {
        Ok((r.at(g * 4).u32()? as usize, r.at((g + 1) * 4).u32()? as usize))
    } else {
        Ok((r.at(g * 2).u16()? as usize * 2, r.at((g + 1) * 2).u16()? as usize * 2))
    }
}

/// 读一个字形的轮廓。`depth` 是复合字形的当前嵌套深度（调用方传 0）。
pub fn outline(
    glyf: &[u8],
    loca: &[u8],
    long: bool,
    gid: u16,
    depth: u8,
    path: &mut Path,
) -> Result<(), FontError> {
    if depth >= MAX_DEPTH {
        return Err(FontError::TooLarge("复合字形嵌套"));
    }
    let (start, end) = loca_range(loca, long, gid)?;
    if start >= end {
        return Ok(());
    }
    let data = glyf.get(start..end).ok_or(FontError::Truncated)?;
    let mut r = Rd::new(data);
    let n_cont = r.i16()?;
    r.skip(8)?; // 包围盒
    if n_cont >= 0 {
        simple(&mut r, n_cont as usize, data.len(), path)
    } else {
        composite(&mut r, glyf, loca, long, gid, depth, path)
    }
}

/// 简单字形：各轮廓的末点下标、指令、带压缩的标志数组、坐标增量。
fn simple(r: &mut Rd<'_>, n_cont: usize, data_len: usize, path: &mut Path) -> Result<(), FontError> {
    let mut ends = Vec::with_capacity(n_cont.min(1024));
    let mut last = 0usize;
    let mut prev_end: Option<usize> = None;
    for _ in 0..n_cont {
        last = r.u16()? as usize;
        // 末点下标必须严格递增（每个轮廓至少一个点）。
        if prev_end.is_some_and(|e| last <= e) {
            return Err(FontError::BadTable("glyf"));
        }
        prev_end = Some(last);
        ends.push(last);
    }
    let n = last.checked_add(1).ok_or(FontError::Truncated)?;
    // 每个点至少要有一字节的标志：点数超过数据长度说明表被截断了。
    if n > data_len {
        return Err(FontError::Truncated);
    }
    let ins_len = r.u16()? as usize;
    r.skip(ins_len)?;
    let mut flags = Vec::with_capacity(n);
    while flags.len() < n {
        let f = r.u8()?;
        flags.push(f);
        if f & 0x08 != 0 {
            let rep = r.u8()?;
            for _ in 0..rep {
                if flags.len() >= n {
                    return Err(FontError::BadTable("glyf"));
                }
                flags.push(f);
            }
        }
    }
    let mut coords = |short_bit: u8, same_bit: u8| -> Result<Vec<i64>, FontError> {
        let mut out = Vec::with_capacity(n);
        let mut acc = 0i64;
        for &f in &flags {
            let d = if f & short_bit != 0 {
                let v = i64::from(r.u8()?);
                if f & same_bit != 0 {
                    v
                } else {
                    -v
                }
            } else if f & same_bit != 0 {
                0
            } else {
                i64::from(r.i16()?)
            };
            acc += d;
            out.push(acc);
        }
        Ok(out)
    };
    let xs = coords(0x02, 0x10)?;
    let ys = coords(0x04, 0x20)?;
    let mut start = 0usize;
    for end in ends {
        contour(&xs[start..=end], &ys[start..=end], &flags[start..=end], path);
        start = end + 1;
    }
    Ok(())
}

/// 一条 TrueType 轮廓：起点的三种形（首点在曲线上、末点在曲线上、首末都
/// 不在曲线上取中点），其后逐点推进——曲线上的点出直线，不在曲线上的点
/// 与下一个点配成一段二次贝塞尔。
fn contour(xs: &[i64], ys: &[i64], flags: &[u8], path: &mut Path) {
    let n = xs.len();
    if n == 0 {
        return;
    }
    let on = |i: usize| flags[i] & 0x01 != 0;
    // 坐标乘二落进路径（半个设计单位）；两个不在曲线上的点的中点是 (a + b)，
    // 在这个尺度下恰好精确。
    let pt = |i: usize| (2 * xs[i], 2 * ys[i]);
    let mid = |a: usize, b: usize| (xs[a] + xs[b], ys[a] + ys[b]);
    // 旋转点序，让轮廓从一个在曲线上的点起步；首末都不在曲线上时起点是
    // 首末两点的中点（虚拟点）。
    let (start, order): ((i64, i64), Vec<usize>) = if on(0) {
        (pt(0), (1..n).collect())
    } else if on(n - 1) {
        (pt(n - 1), (0..n - 1).collect())
    } else {
        (mid(n - 1, 0), (0..n).collect())
    };
    path.move_to(start.0, start.1);
    let mut k = 0usize;
    while k < order.len() {
        let a = order[k];
        if on(a) {
            path.line_to(xs[a] * 2, ys[a] * 2);
            k += 1;
            continue;
        }
        if k + 1 < order.len() {
            let b = order[k + 1];
            if on(b) {
                path.quad_to(2 * xs[a], 2 * ys[a], 2 * xs[b], 2 * ys[b]);
                k += 2;
            } else {
                let m = mid(a, b);
                path.quad_to(2 * xs[a], 2 * ys[a], m.0, m.1);
                k += 1;
            }
        } else {
            // 最后一个点不在曲线上：与起点配成一段。
            path.quad_to(2 * xs[a], 2 * ys[a], start.0, start.1);
            k += 1;
        }
    }
    path.close();
}

/// 复合字形：逐个部件读标志、部件字形号、偏移（或点号）与变换矩阵。
#[allow(clippy::too_many_arguments)]
fn composite(
    r: &mut Rd<'_>,
    glyf: &[u8],
    loca: &[u8],
    long: bool,
    gid: u16,
    depth: u8,
    path: &mut Path,
) -> Result<(), FontError> {
    loop {
        let flags = r.u16()?;
        let idx = r.u16()?;
        // ARG_1_AND_2_ARE_WORDS（1）、ARGS_ARE_XY_VALUES（2）。
        let (arg1, arg2) = if flags & 0x0001 != 0 {
            (i64::from(r.i16()?), i64::from(r.i16()?))
        } else {
            (i64::from(r.u8()?), i64::from(r.u8()?))
        };
        // 变换矩阵（2.14 定点），缺省是单位阵。
        let (mut a, mut b, mut c, mut d) = (1i64 << 14, 0i64, 0i64, 1i64 << 14);
        if flags & 0x0008 != 0 {
            a = i64::from(r.i16()?);
            d = a;
        } else if flags & 0x0040 != 0 {
            a = i64::from(r.i16()?);
            d = i64::from(r.i16()?);
        } else if flags & 0x0080 != 0 {
            a = i64::from(r.i16()?);
            b = i64::from(r.i16()?);
            c = i64::from(r.i16()?);
            d = i64::from(r.i16()?);
        }
        if idx == gid {
            return Err(FontError::BadTable("glyf"));
        }
        let mut part = Path::new();
        outline(glyf, loca, long, idx, depth + 1, &mut part)?;
        // 偏移：带坐标偏移标志时取给定值（随矩阵缩放，除非置了不缩放偏移）；
        // 点匹配形没有偏移。
        // 偏移以半个设计单位计，与部件轮廓同一个尺度。
        let (mut dx, mut dy) = (0i64, 0i64);
        if flags & 0x0002 != 0 {
            if flags & 0x1000 != 0 {
                (dx, dy) = (2 * arg1, 2 * arg2);
            } else {
                (dx, dy) = (apply(a, c, 2 * arg1, 2 * arg2), apply(b, d, 2 * arg1, 2 * arg2));
            }
        }
        let tf = |x: i64, y: i64| (apply(a, c, x, y) + dx, apply(b, d, x, y) + dy);
        let tf_pt = |p: &mut i64, q: &mut i64| {
            let (nx, ny) = tf(*p, *q);
            (*p, *q) = (nx, ny);
        };
        for v in &mut part.verbs {
            match v {
                PathVerb::Move(x, y) | PathVerb::Line(x, y) => tf_pt(x, y),
                PathVerb::Quad(cx, cy, x, y) => {
                    tf_pt(cx, cy);
                    tf_pt(x, y);
                }
                PathVerb::Cubic(c1x, c1y, c2x, c2y, x, y) => {
                    tf_pt(c1x, c1y);
                    tf_pt(c2x, c2y);
                    tf_pt(x, y);
                }
                PathVerb::Close => {}
            }
        }
        path.extend_closed(&part);
        if path.verbs.len() > MAX_VERBS {
            return Err(FontError::TooLarge("复合字形"));
        }
        if flags & 0x0020 == 0 {
            return Ok(());
        }
    }
}

/// 矩阵的一行乘一个点：`m1·x + m2·y`，2.14 定点，四舍五入。
fn apply(m1: i64, m2: i64, x: i64, y: i64) -> i64 {
    (m1 * x + m2 * y + (1 << 13)).div_euclid(1 << 14)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::PathVerb as V;

    fn u16(v: &mut Vec<u8>, x: u16) {
        v.extend_from_slice(&x.to_be_bytes());
    }

    /// 简单字形：各轮廓的点（x、y、是否在曲线上）。标志一律不带压缩（长增量）。
    fn simple_glyph(contours: &[&[(i32, i32, bool)]]) -> Vec<u8> {
        let mut v = Vec::new();
        u16(&mut v, contours.len() as u16);
        v.extend_from_slice(&[0; 8]); // 包围盒
        let mut end = 0usize;
        for c in contours {
            end += c.len();
            u16(&mut v, (end - 1) as u16);
        }
        u16(&mut v, 0); // 指令长度
        for c in contours {
            for p in c.iter() {
                v.push(u8::from(p.2));
            }
        }
        // 坐标增量跨轮廓累加：各轮廓的起点不归零。
        let (mut px, mut py) = (0i32, 0i32);
        for c in contours {
            for p in c.iter() {
                u16(&mut v, (p.0 - px) as i16 as u16);
                px = p.0;
            }
        }
        for c in contours {
            for p in c.iter() {
                u16(&mut v, (p.1 - py) as i16 as u16);
                py = p.1;
            }
        }
        if v.len() % 2 != 0 {
            v.push(0);
        }
        v
    }

    /// 把各字形的数据顺排进 `glyf`，同时产出短形 `loca`。
    fn pack(glyphs: &[Vec<u8>]) -> (Vec<u8>, Vec<u8>) {
        let (mut glyf, mut loca) = (Vec::new(), Vec::new());
        u16(&mut loca, 0);
        for g in glyphs {
            glyf.extend_from_slice(g);
            u16(&mut loca, (glyf.len() / 2) as u16);
        }
        (glyf, loca)
    }

    fn run(glyphs: &[Vec<u8>], gid: u16) -> Result<Path, FontError> {
        let (glyf, loca) = pack(glyphs);
        let mut p = Path::new();
        outline(&glyf, &loca, false, gid, 0, &mut p)?;
        Ok(p)
    }

    const ON: bool = true;
    const OFF: bool = false;

    // —— 简单字形：方框是一圈四条直线 ——
    #[test]
    fn simple_square() {
        let sq = || simple_glyph(&[&[(0, 0, ON), (500, 0, ON), (500, 500, ON), (0, 500, ON)]]);
        let p = run(&[sq()], 0).unwrap();
        assert_eq!(
            p.verbs,
            vec![V::Move(0, 0), V::Line(1000, 0), V::Line(1000, 1000), V::Line(0, 1000), V::Close]
        );
    }

    // —— 二次贝塞尔：不在曲线上的点与下一个在曲线上的点配成一段 ——
    #[test]
    fn quadratic_segments() {
        let g = simple_glyph(&[&[(0, 0, ON), (250, 500, OFF), (500, 0, ON)]]);
        assert_eq!(run(&[g], 0).unwrap().verbs, vec![V::Move(0, 0), V::Quad(500, 1000, 1000, 0), V::Close]);
        // 首末都不在曲线上：起点是首末两点的中点。
        let g = simple_glyph(&[&[(0, 100, OFF), (100, 0, ON), (200, 100, OFF)]]);
        assert_eq!(
            run(&[g], 0).unwrap().verbs,
            vec![V::Move(200, 200), V::Quad(0, 200, 200, 0), V::Quad(400, 200, 200, 200), V::Close]
        );
        // 末点在曲线上：从末点起步。
        let g = simple_glyph(&[&[(0, 0, OFF), (0, 100, ON)]]);
        assert_eq!(run(&[g], 0).unwrap().verbs, vec![V::Move(0, 200), V::Quad(0, 0, 0, 200), V::Close]);
        // 两个不在曲线上的点相邻：中间隐含一个中点。
        let g = simple_glyph(&[&[(0, 0, ON), (100, 100, OFF), (200, 100, OFF), (300, 0, ON)]]);
        assert_eq!(
            run(&[g], 0).unwrap().verbs,
            vec![V::Move(0, 0), V::Quad(200, 200, 300, 200), V::Quad(400, 200, 600, 0), V::Close]
        );
        // 两个轮廓：各自闭合。
        let g = simple_glyph(&[&[(0, 0, ON), (10, 0, ON), (10, 10, ON)], &[(100, 100, ON), (110, 100, ON)]]);
        assert_eq!(
            run(&[g], 0).unwrap().verbs,
            vec![V::Move(0, 0), V::Line(20, 0), V::Line(20, 20), V::Close, V::Move(200, 200), V::Line(220, 200), V::Close]
        );
    }

    // —— 复合字形：缩放、偏移、多部件 ——
    #[test]
    fn composite_glyphs() {
        let sq = || simple_glyph(&[&[(0, 0, ON), (500, 0, ON), (500, 500, ON), (0, 500, ON)]]);
        let tri = simple_glyph(&[&[(0, 0, ON), (250, 500, OFF), (500, 0, ON)]]);
        // 部件一：方框放大到 1.5 倍、偏移 (10, 20)（偏移随矩阵缩放 → (15, 30) 个设计单位）。
        let mut scaled = Vec::new();
        u16(&mut scaled, 0xFFFF); // numberOfContours = -1
        scaled.extend_from_slice(&[0; 8]);
        u16(&mut scaled, 0x0001 | 0x0002 | 0x0008); // 字形偏移给坐标、横纵都是字、带缩放
        u16(&mut scaled, 0); // 部件是 0 号字形
        u16(&mut scaled, 10);
        u16(&mut scaled, 20);
        u16(&mut scaled, 0x6000); // 1.5
        // 部件二与三：两个字节偏移的部件，没有变换。
        let mut two = Vec::new();
        u16(&mut two, 0xFFFF);
        two.extend_from_slice(&[0; 8]);
        u16(&mut two, 0x0002 | 0x0020); // 坐标偏移、还有部件
        u16(&mut two, 0);
        two.push(5);
        two.push(5);
        u16(&mut two, 0x0002);
        u16(&mut two, 1);
        two.push(0);
        two.push(60);
        if two.len() % 2 != 0 {
            two.push(0);
        }
        let glyphs = vec![sq(), tri, scaled, two];
        assert_eq!(
            run(&glyphs, 2).unwrap().verbs,
            vec![V::Move(30, 60), V::Line(1530, 60), V::Line(1530, 1560), V::Line(30, 1560), V::Close]
        );
        assert_eq!(
            run(&glyphs, 3).unwrap().verbs,
            vec![
                V::Move(10, 10),
                V::Line(1010, 10),
                V::Line(1010, 1010),
                V::Line(10, 1010),
                V::Close,
                V::Move(0, 120),
                V::Quad(500, 1120, 1000, 120),
                V::Close
            ]
        );
    }

    // —— 拒面：空字形、自引用、互相引用（深度帽）、截断与畸形 ——
    #[test]
    fn rejects_bad_glyphs() {
        let sq = || simple_glyph(&[&[(0, 0, ON), (500, 0, ON)]]);
        // 空字形：零号字形数据为空。
        let (glyf, loca) = pack(&[Vec::new(), sq()]);
        let mut p = Path::new();
        outline(&glyf, &loca, false, 0, 0, &mut p).unwrap();
        assert!(p.is_empty());
        // 自引用。
        let mut selfref = Vec::new();
        u16(&mut selfref, 0xFFFF);
        selfref.extend_from_slice(&[0; 8]);
        u16(&mut selfref, 0x0002);
        u16(&mut selfref, 0);
        selfref.push(0);
        selfref.push(0);
        assert_eq!(run(&[selfref], 0), Err(FontError::BadTable("glyf")));
        // 甲引乙、乙引甲：深度到帽即拒。
        let mut a = Vec::new();
        u16(&mut a, 0xFFFF);
        a.extend_from_slice(&[0; 8]);
        u16(&mut a, 0x0002);
        u16(&mut a, 1);
        a.extend_from_slice(&[0, 0]);
        let mut b = a.clone();
        b[12..14].copy_from_slice(&0u16.to_be_bytes());
        assert_eq!(run(&[a, b], 0), Err(FontError::TooLarge("复合字形嵌套")));
        // 截断：每个前缀都不 panic。
        let g = sq();
        for cut in 0..g.len() {
            let _ = run(&[g[..cut].to_vec()], 0);
        }
        let mut seed = 7u64;
        for _ in 0..4000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let mut m = g.clone();
            for _ in 0..3 {
                let i = (seed >> 33) as usize % m.len();
                m[i] ^= 0xFF;
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(9);
            }
            let _ = run(&[m], 0);
        }
        // 末点下标不递增。
        let mut bad = Vec::new();
        u16(&mut bad, 2);
        bad.extend_from_slice(&[0; 8]);
        u16(&mut bad, 3);
        u16(&mut bad, 1);
        assert_eq!(run(&[bad], 0), Err(FontError::BadTable("glyf")));
        // loca 越界。
        let (glyf, loca) = pack(&[sq()]);
        assert_eq!(outline(&glyf, &loca, true, 0, 0, &mut p), Err(FontError::Truncated));
    }
    /// 复合字形的总量帽：轮廓动词数超过帽即拒。每层 40 个部件嵌三层是 19 万多个动词——
    /// 一个几十 KB 的字库就能让图形进程把内存吃光。
    #[test]
    fn composite_verb_total_is_capped() {
        let leaf = simple_glyph(&[&[(0, 0, ON), (100, 0, ON)]]);
        let layer = |idx: u16, n: usize| {
            let mut v = Vec::new();
            v.extend_from_slice(&(-1i16).to_be_bytes());
            v.extend_from_slice(&[0; 8]);
            for i in 0..n {
                u16(&mut v, if i + 1 == n { 0x0003 } else { 0x0023 });
                u16(&mut v, idx);
                u16(&mut v, 0);
                u16(&mut v, 0);
            }
            v
        };
        let glyphs = vec![leaf, layer(0, 40), layer(1, 40), layer(2, 40)];
        assert_eq!(run(&glyphs, 1).unwrap().verbs.len(), 3 * 40);
        assert_eq!(run(&glyphs, 2).unwrap().verbs.len(), 3 * 1600);
        assert_eq!(run(&glyphs, 3), Err(FontError::TooLarge("复合字形")));
    }

    /// 帽的边上：恰好 65536 个动词照画，多一组就拒。叶子是 64 个动词的字形（63 个点的——移动加 62 条直线加闭合，
    /// 一条轮廓），拼 1024 份。
    #[test]
    fn composite_verb_cap_boundary() {
        let line63: Vec<(i32, i32, bool)> = (0..63).map(|i| (i, 0, ON)).collect();
        let leaf = simple_glyph(&[&line63]);
        assert_eq!(run(&[leaf.clone()], 0).unwrap().verbs.len(), 64);
        let layer = |n: usize| {
            let mut v = Vec::new();
            v.extend_from_slice(&(-1i16).to_be_bytes());
            v.extend_from_slice(&[0; 8]);
            for i in 0..n {
                u16(&mut v, if i + 1 == n { 0x0003 } else { 0x0023 });
                u16(&mut v, 0);
                u16(&mut v, 0);
                u16(&mut v, 0);
            }
            v
        };
        assert_eq!(run(&[leaf.clone(), layer(1024)], 1).unwrap().verbs.len(), 65536);
        assert_eq!(run(&[leaf, layer(1025)], 1), Err(FontError::TooLarge("复合字形")));
    }
}
