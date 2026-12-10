//! 轮廓光栅：把直线段流变成 8 位覆盖率位图（A8）。
//!
//! 每个像素的覆盖率是轮廓在该像素方格里的**精确面积**（非零环绕数），不是
//! 超采样。做法：逐行、逐边求「边与像素列围出的带符号面积」。直线边在行内
//! 被裁出的那一截，与列 `[c, c+1)` 的重叠长度随行内参数线性变化，夹到
//! `[0, 1]` 后取原函数有闭式（[`span_integral`]）；一行里所有边的带符号面积
//! 相加、取绝对值、夹到单位面积，就是这个列的覆盖面积。边左侧的整列矩形
//! 用差分累加（[`Rasterizer::rasterize`] 的 `rect`），不逐列循环。
//!
//! 结果对直线多边形是数学上精确的面积覆盖，没有纵向子行量化（FreeType 的
//! 灰度光栅取 1/64 行、Skia 取 4 子行）。曲线的误差只来自上游的平坦化
//! （[`crate::outline::flatten`]）。
//!
//! 算术全是整数：输入 26.6 定点，内部放大到 1/65536 像素（左移 10 位，精确），
//! 裁剪点的插值与面积商各有一次四舍五入，误差在 2⁻¹⁶ 像素量级。

use alloc::vec::Vec;

use crate::outline::Segment;

/// 内部单位：一个像素的边长（输入的 26.6 定点左移 10 位）。
const U: i64 = 65536;
/// 26.6 → 内部单位的放大位数。
const SHIFT: u32 = 10;
/// 位图单边上界（像素）。
const MAX_EXTENT: usize = 2048;
/// 位图像素数上界。
const MAX_PIXELS: usize = 1 << 20;

/// 光栅拒面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RasterError {
    /// `out.len()` 小于 `width·height`。
    BufferTooSmall { need: usize, got: usize },
    /// 宽或高超出上界（单边 [`MAX_EXTENT`]、总数 [`MAX_PIXELS`]）。
    TooLarge { width: usize, height: usize },
}

/// 单调边（内部单位）：`y0 < y1`，`dir` 是原方向（向下为正）。
#[derive(Debug, Clone, Copy)]
struct Edge {
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
    dir: i64,
}

/// 可复用的光栅器：持有边表与行累加器，重复光栅化不重新分配。
#[derive(Debug)]
pub struct Rasterizer {
    edges: Vec<Edge>,
    active: Vec<u32>,
    acc: Vec<i64>,
    rect: Vec<i64>,
}

impl Rasterizer {
    pub fn new() -> Rasterizer {
        Rasterizer { edges: Vec::new(), active: Vec::new(), acc: Vec::new(), rect: Vec::new() }
    }

    /// 把 `segs` 光栅化进 `out`（行主序、每像素一字节、步长 `width`）。
    /// 坐标以位图左上为原点（26.6 定点）；位图外的部分裁掉。零长段与水平段
    /// 不贡献面积，自然丢弃。
    pub fn rasterize(
        &mut self,
        segs: &[Segment],
        width: usize,
        height: usize,
        out: &mut [u8],
    ) -> Result<(), RasterError> {
        if width > MAX_EXTENT || height > MAX_EXTENT || width.saturating_mul(height) > MAX_PIXELS {
            return Err(RasterError::TooLarge { width, height });
        }
        let need = width * height;
        if out.len() < need {
            return Err(RasterError::BufferTooSmall { need, got: out.len() });
        }
        out[..need].fill(0);
        if need == 0 {
            return Ok(());
        }

        // —— 收边：每段按 y 排成单调边，丢水平段；完全在位图上下的不收。
        let (top, bottom) = (0i64, height as i64 * U);
        self.edges.clear();
        for s in segs {
            let (ax, ay) = (i64::from(s.x0) << SHIFT, i64::from(s.y0) << SHIFT);
            let (bx, by) = (i64::from(s.x1) << SHIFT, i64::from(s.y1) << SHIFT);
            // 位图上下的越界判在排序后的 y 区间上（向上画的边 ay > by）。
            if ay == by || ay.max(by) <= top || ay.min(by) >= bottom {
                continue;
            }
            let (x0, y0, x1, y1, dir) =
                if ay < by { (ax, ay, bx, by, 1) } else { (bx, by, ax, ay, -1) };
            self.edges.push(Edge { x0, y0, x1, y1, dir });
        }
        // 按 y0 排序：行循环用「下一条未起始的边」游标维护活跃集。
        self.edges.sort_unstable_by_key(|e| e.y0);
        if self.acc.len() < width {
            self.acc.resize(width, 0);
            self.rect.resize(width, 0);
        }
        let (acc, rect) = (&mut self.acc[..width], &mut self.rect[..width]);
        let (edges, active) = (&self.edges, &mut self.active);
        active.clear();
        let mut next = 0usize;
        for r in 0..height {
            let (y_top, y_bot) = (r as i64 * U, (r as i64 + 1) * U);
            acc.fill(0);
            rect.fill(0);
            while next < edges.len() && edges[next].y0 < y_bot {
                active.push(next as u32);
                next += 1;
            }
            active.retain(|&i| edges[i as usize].y1 > y_top);
            for &i in active.iter() {
                let e = edges[i as usize];
                let (ya, yb) = (e.y0.max(y_top), e.y1.min(y_bot));
                if ya >= yb {
                    continue;
                }
                let dy = e.y1 - e.y0;
                let xa = lerp(e.x0, e.x1, ya - e.y0, dy);
                let xb = lerp(e.x0, e.x1, yb - e.y0, dy);
                add_edge_row(acc, rect, width, xa, xb, yb - ya, e.dir);
            }
            let row = &mut out[r * width..r * width + width];
            let mut prefix = 0i64;
            for (c, pixel) in row.iter_mut().enumerate() {
                prefix += rect[c];
                let total = (prefix + acc[c]).abs().min(U * U);
                *pixel = ((total * 255 + U * U / 2) / (U * U)) as u8;
            }
        }
        Ok(())
    }
}

impl Default for Rasterizer {
    fn default() -> Self {
        Rasterizer::new()
    }
}

/// 插值 `a + (b − a)·num / den`（`den > 0`，四舍五入；内部单位）。
#[inline]
fn lerp(a: i64, b: i64, num: i64, den: i64) -> i64 {
    round_div((b - a) * num, den) + a
}

/// 带符号整数的四舍五入除法（`den > 0`；半数远离零）。
#[inline]
fn round_div(num: i64, den: i64) -> i64 {
    if num >= 0 {
        (num + den / 2) / den
    } else {
        -((-num + den / 2) / den)
    }
}

/// `∫₀¹ clamp(g₀ + dx·u, 0, U) du`：`dx == 0` 时是常量；否则原函数
/// `Φ(g) = g₊² − (g − U)₊²`（`Φ′ = 2·dx·clamp`）在两点的差除以 `2·dx`。
#[inline]
fn span_integral(g0: i64, g1: i64, dx: i64) -> i64 {
    if dx == 0 {
        return g0.clamp(0, U);
    }
    let phi = |g: i64| {
        let hi = g.max(0);
        let lo = (g - U).max(0);
        hi * hi - lo * lo
    };
    // Φ 的差最多到 (位图宽·U)·U 的量级——取宽位做乘除，不赌上界。
    round_div_wide(i128::from(phi(g1) - phi(g0)), 2 * i128::from(dx)) as i64
}

/// 宽位的四舍五入除法（分母可正可负；先归一分母的符号再四舍五入——
/// 负分母直接加半数会向零偏一格）。
#[inline]
fn round_div_wide(num: i128, den: i128) -> i128 {
    let (num, den) = if den < 0 { (-num, -den) } else { (num, den) };
    if num >= 0 {
        (num + den / 2) / den
    } else {
        -((-num + den / 2) / den)
    }
}

/// 一条边在当前行里的贡献（内部单位）：`xa`、`xb` 是行内两端的 x，`h` 是
/// 裁出的高度，`dir` 是方向。边在位图右侧时整行都是整矩形；在左侧时不贡献；
/// 否则整列部分进差分，跨线的一两列进精确面积。
fn add_edge_row(acc: &mut [i64], rect: &mut [i64], width: usize, xa: i64, xb: i64, h: i64, dir: i64) {
    let (lo, hi) = if xa <= xb { (xa, xb) } else { (xb, xa) };
    let right = width as i64 * U;
    if hi <= 0 {
        return; // 边在位图左侧：各列都在边的右边，覆盖为零
    }
    if lo >= right {
        rect[0] += dir * h * U; // 边在位图右侧：整行各列都是整矩形
        return;
    }
    let c_lo = lo.div_euclid(U);
    let c_hi = hi.div_euclid(U);
    // 列 [0, c_lo) 整列在边的左侧。
    if c_lo > 0 {
        rect[0] += dir * h * U;
        if (c_lo as usize) < width {
            rect[c_lo as usize] -= dir * h * U;
        }
    }
    let first = c_lo.max(0) as usize;
    let last = (c_hi as i64).min(width as i64 - 1) as usize;
    for c in first..=last {
        let c0 = c as i64 * U;
        let (g0, g1) = (xa - c0, xb - c0);
        acc[c] += dir * h * span_integral(g0, g1, g1 - g0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outline::{flatten, Point, Verb, PX, PX16};

    /// 整像素矩形的段流（26.6）。
    fn square(x: i32, y: i32, w: i32, h: i32) -> Vec<Segment> {
        let mut out = Vec::new();
        flatten(
            &[
                Verb::MoveTo(Point::from_px(x, y)),
                Verb::LineTo(Point::from_px(x + w, y)),
                Verb::LineTo(Point::from_px(x + w, y + h)),
                Verb::LineTo(Point::from_px(x, y + h)),
                Verb::Close,
            ],
            PX16,
            &mut out,
        )
        .unwrap();
        out
    }

    fn run(segs: &[Segment], w: usize, h: usize) -> Vec<u8> {
        let mut out = vec![0xEEu8; w * h + 7];
        Rasterizer::new().rasterize(segs, w, h, &mut out).unwrap();
        assert_eq!(&out[w * h..], &[0xEE; 7], "缓冲尾部的多余字节不动");
        out[..w * h].to_vec()
    }

    fn sum_cov(bm: &[u8]) -> f64 {
        bm.iter().map(|&v| f64::from(v) / 255.0).sum()
    }

    // —— 整像素方格：恰一格全覆盖，邻格全零 ——
    #[test]
    fn unit_square_is_one_full_pixel() {
        let bm = run(&square(1, 1, 1, 1), 4, 4);
        assert_eq!(bm[1 * 4 + 1], 255);
        assert_eq!(bm.iter().filter(|&&v| v != 0).count(), 1);
        assert_eq!(sum_cov(&bm), 1.0);
    }

    // —— 小数偏移与半像素高：每格的覆盖是精确的长度比 ——
    #[test]
    fn fractional_extents_are_exact() {
        // x ∈ [0.25, 1.25] 像素、y ∈ [0, 1] 像素：两列分别是 0.75 与 0.25。
        let verbs = [
            Verb::MoveTo(Point::from_px16(4, 0)),
            Verb::LineTo(Point::from_px16(20, 0)),
            Verb::LineTo(Point::from_px16(20, 16)),
            Verb::LineTo(Point::from_px16(4, 16)),
            Verb::Close,
        ];
        let mut out = Vec::new();
        flatten(&verbs, PX16, &mut out).unwrap();
        let bm = run(&out, 3, 2);
        assert_eq!(&bm[..3], &[191, 64, 0], "0.75 与 0.25 像素");
        assert!(bm[3..].iter().all(|&v| v == 0));
        // 宽 2 像素、y ∈ [0, 0.5] 像素：半格高。
        let verbs = [
            Verb::MoveTo(Point::from_px16(0, 0)),
            Verb::LineTo(Point::from_px16(32, 0)),
            Verb::LineTo(Point::from_px16(32, 8)),
            Verb::LineTo(Point::from_px16(0, 8)),
            Verb::Close,
        ];
        let mut out = Vec::new();
        flatten(&verbs, PX16, &mut out).unwrap();
        let bm = run(&out, 2, 2);
        assert_eq!(&bm[..4], &[128, 128, 0, 0], "半像素高进成 128");
        // 直角三角形 (0,0)、(8,0)、(0,8)：第 r 行有 7−r 个整格加一格恰半。
        let verbs = [
            Verb::MoveTo(Point::from_px(0, 0)),
            Verb::LineTo(Point::from_px(8, 0)),
            Verb::LineTo(Point::from_px(0, 8)),
            Verb::Close,
        ];
        let mut out = Vec::new();
        flatten(&verbs, PX16, &mut out).unwrap();
        let bm = run(&out, 10, 10);
        for r in 0..8usize {
            for c in 0..10usize {
                let want = if c < 7 - r {
                    255
                } else if c == 7 - r {
                    128
                } else {
                    0
                };
                assert_eq!(bm[r * 10 + c], want, "@({c},{r})");
            }
        }
        assert!(bm[8 * 10..].iter().all(|&v| v == 0));
        // 覆盖率是 255 级量化：半格记 128（0.50196），总面积 28 + 8·128/255。
        assert!((sum_cov(&bm) - (28.0 + 8.0 * 128.0 / 255.0)).abs() < 1e-9, "三角形面积");
    }

    // —— 圆（四段三次贝塞尔）的覆盖率积分等于 πr² ——
    #[test]
    fn circle_area_matches_pi_r_squared() {
        // 半径 20 像素、圆心 (24, 24)；kappa·r = 11.046 像素。
        let (r, k) = (20 * PX, 707);
        let c = 24 * PX;
        let verbs = [
            Verb::MoveTo(Point::new(c + r, c)),
            Verb::CubicTo(Point::new(c + r, c + k), Point::new(c + k, c + r), Point::new(c, c + r)),
            Verb::CubicTo(Point::new(c - k, c + r), Point::new(c - r, c + k), Point::new(c - r, c)),
            Verb::CubicTo(Point::new(c - r, c - k), Point::new(c - k, c - r), Point::new(c, c - r)),
            Verb::CubicTo(Point::new(c + k, c - r), Point::new(c + r, c - k), Point::new(c + r, c)),
            Verb::Close,
        ];
        let mut out = Vec::new();
        flatten(&verbs, PX16 / 2, &mut out).unwrap();
        let bm = run(&out, 48, 48);
        let want = std::f64::consts::PI * 20.0 * 20.0;
        let got = sum_cov(&bm);
        assert!((got - want).abs() < want * 0.002, "覆盖率积分 {got:.3} 对 πr² {want:.3}");
        // 圆心全覆盖、四角全零、弧上有过渡色。
        assert_eq!(bm[24 * 48 + 24], 255);
        assert_eq!(bm[0], 0);
        assert_eq!(bm[47 * 48 + 47], 0);
        let row = &bm[24 * 48..24 * 48 + 48];
        assert!(row.iter().any(|&v| (1..=254).contains(&v)), "弧上有过渡色");
        assert_eq!(&row[..3], &[0, 0, 0]);
        // 光栅自身左右对称：把同一段流左右镜像后光栅化，逐像素相差不超过 1
        // （面积商的四舍五入）。原轮廓的逐字节镜像不成立——平坦化的容差
        // （1/32 像素）在弧上带来 1 到 8 级的不对称，那是上游的误差。
        let mirror: Vec<Segment> = out
            .iter()
            .map(|s| Segment { x0: 48 * PX - s.x0, y0: s.y0, x1: 48 * PX - s.x1, y1: s.y1 })
            .collect();
        let bm_m = run(&mirror, 48, 48);
        for y in 0..48usize {
            for x in 0..48usize {
                let d = i32::from(bm[y * 48 + x]) - i32::from(bm_m[y * 48 + 47 - x]);
                assert!(d.abs() <= 1, "镜像 @({x},{y}): {} 对 {}", bm[y * 48 + x], bm_m[y * 48 + 47 - x]);
            }
        }
    }

    // —— 环（外圈正向、内圈反向）：洞是零、环带全覆盖 ——
    #[test]
    fn reversed_inner_contour_makes_a_hole() {
        let mut segs = square(1, 1, 6, 6);
        // 内圈逆序（反绕向）。
        let inner = square(3, 3, 2, 2);
        for s in inner.iter().rev() {
            segs.push(Segment { x0: s.x1, y0: s.y1, x1: s.x0, y1: s.y0 });
        }
        let bm = run(&segs, 8, 8);
        assert_eq!(bm[4 * 8 + 4], 0, "洞");
        assert_eq!(bm[4 * 8 + 2], 255, "环带");
        assert_eq!(bm[1 * 8 + 1], 255, "外圈角");
        assert_eq!(sum_cov(&bm), 32.0, "36 − 4");
        // 同向的内圈不是洞（非零环绕）：整块仍全覆盖。
        let mut same = square(1, 1, 6, 6);
        same.extend(square(3, 3, 2, 2));
        let bm = run(&same, 8, 8);
        assert_eq!(sum_cov(&bm), 36.0);
    }

    // —— 绕向无关：整条轮廓反向，位图逐字节相同 ——
    #[test]
    fn orientation_does_not_matter() {
        let verbs = [
            Verb::MoveTo(Point::from_px16(3, 2)),
            Verb::LineTo(Point::from_px16(37, 5)),
            Verb::LineTo(Point::from_px16(30, 29)),
            Verb::QuadTo(Point::from_px16(12, 40), Point::from_px16(4, 20)),
            Verb::Close,
        ];
        let mut a = Vec::new();
        flatten(&verbs, PX16, &mut a).unwrap();
        let rev: Vec<Segment> = a
            .iter()
            .rev()
            .map(|s| Segment { x0: s.x1, y0: s.y1, x1: s.x0, y1: s.y0 })
            .collect();
        assert_eq!(run(&a, 12, 12), run(&rev, 12, 12));
    }

    // —— 对暴力采样：任意形状逐像素覆盖率与 32×32 网格点的奇偶判断一致 ——
    #[test]
    fn matches_brute_force_parity_sampling() {
        let mut segs = Vec::new();
        flatten(
            &[
                Verb::MoveTo(Point::from_px16(2, 30)),
                Verb::CubicTo(Point::from_px16(0, 6), Point::from_px16(26, 0), Point::from_px16(30, 14)),
                Verb::LineTo(Point::from_px16(18, 16)),
                Verb::LineTo(Point::from_px16(34, 34)),
                Verb::QuadTo(Point::from_px16(10, 36), Point::from_px16(2, 30)),
                Verb::Close,
            ],
            PX16,
            &mut segs,
        )
        .unwrap();
        let (w, h) = (12usize, 12usize);
        let bm = run(&segs, w, h);
        let n = 32;
        let mut worst = 0i32;
        let mut total = 0f64;
        for y in 0..h {
            for x in 0..w {
                let mut inside = 0u32;
                for j in 0..n {
                    for i in 0..n {
                        let (px, py) = ((x as f64 + (i as f64 + 0.5) / n as f64) * 64.0, (y as f64 + (j as f64 + 0.5) / n as f64) * 64.0);
                        // 射线向右，数交点（奇偶）。
                        let mut hit = false;
                        for s in &segs {
                            let (x0, y0, x1, y1) = (f64::from(s.x0), f64::from(s.y0), f64::from(s.x1), f64::from(s.y1));
                            if (y0 > py) != (y1 > py) {
                                let xi = x0 + (py - y0) * (x1 - x0) / (y1 - y0);
                                if xi > px {
                                    hit = !hit;
                                }
                            }
                        }
                        inside += u32::from(hit);
                    }
                }
                let want = (inside * 255 + n * n / 2) / (n * n);
                let d = (i32::from(bm[y * w + x]) - want as i32).abs();
                worst = worst.max(d);
                total += f64::from(d);
            }
        }
        assert!(worst <= 12, "逐像素最大差 {worst}");
        assert!((total / (w * h) as f64) < 1.0, "平均差 {}", total / (w * h) as f64);
    }

    // —— 拒面与敌意几何：缓冲过短、几何越界、空段流、全在位图外、负坐标 ——
    #[test]
    fn rejects_and_survives_hostile_input() {
        let sq = square(0, 0, 2, 2);
        let mut r = Rasterizer::new();
        let mut tiny = vec![0u8; 3];
        assert_eq!(
            r.rasterize(&sq, 2, 2, &mut tiny),
            Err(RasterError::BufferTooSmall { need: 4, got: 3 })
        );
        assert_eq!(tiny, vec![0, 0, 0], "拒面零落笔");
        assert_eq!(
            r.rasterize(&sq, MAX_EXTENT + 1, 1, &mut tiny),
            Err(RasterError::TooLarge { width: MAX_EXTENT + 1, height: 1 })
        );
        assert_eq!(
            r.rasterize(&sq, 2048, 2048, &mut tiny),
            Err(RasterError::TooLarge { width: 2048, height: 2048 })
        );
        // 零尺寸：合法空操作，缓冲不动。
        let mut z = vec![0xABu8; 3];
        r.rasterize(&sq, 0, 7, &mut z).unwrap();
        r.rasterize(&sq, 7, 0, &mut z).unwrap();
        assert_eq!(z, vec![0xAB; 3]);
        // 空段流、全在位图外、负坐标：全零，不 panic。
        let mut bm = vec![0xEEu8; 16];
        r.rasterize(&[], 4, 4, &mut bm).unwrap();
        assert!(bm.iter().all(|&v| v == 0));
        r.rasterize(&square(-50, -50, 10, 10), 4, 4, &mut bm).unwrap();
        assert!(bm.iter().all(|&v| v == 0));
        r.rasterize(&square(400, 400, 10, 10), 4, 4, &mut bm).unwrap();
        assert!(bm.iter().all(|&v| v == 0));
        // 跨界的方格只画可见的那部分：x ∈ [−1, 1] 像素 → 第 0 列全覆盖。
        r.rasterize(&square(-1, 0, 2, 1), 4, 2, &mut bm).unwrap();
        assert_eq!(&bm[..4], &[255, 0, 0, 0]);
        // 复用同一光栅器：上一次的边不残留。
        r.rasterize(&square(3, 1, 1, 1), 4, 2, &mut bm).unwrap();
        assert_eq!(bm[1 * 4 + 3], 255);
        assert_eq!(bm.iter().filter(|&&v| v != 0).count(), 1);
    }
}
