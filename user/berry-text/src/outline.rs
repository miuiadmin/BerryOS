//! 轮廓：字形与图标的矢量形状——点、动词与曲线平坦化。
//!
//! 坐标是 26.6 定点（[`Point`]，单位 1/64 像素），y 轴向下（位图口径；
//! 字体设计的 y 向上由字库读取方翻转）。曲线只有二次与三次贝塞尔两种
//! （TrueType 的 `glyf` 是二次、CFF 是三次），光栅前统一平坦化成直线段
//! （[`flatten`]）。平坦化只有整数算术——库不依赖浮点。

use alloc::vec::Vec;

/// 平面点（26.6 定点）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// 26.6 的一像素。
pub const PX: i32 = 64;

/// 26.6 的十六分之一像素。
pub const PX16: i32 = 4;

impl Point {
    /// 以 26.6 定点构造。
    pub const fn new(x: i32, y: i32) -> Point {
        Point { x, y }
    }

    /// 以「十六分之一像素」构造（`PX16` 的倍数——测试与调用方常用的粒度）。
    pub const fn from_px16(x: i32, y: i32) -> Point {
        Point::new(x * PX16, y * PX16)
    }

    /// 以整像素构造。
    pub const fn from_px(x: i32, y: i32) -> Point {
        Point::new(x * PX, y * PX)
    }
}

/// 轮廓动词。一次 `MoveTo` 起一个新子路径；`Close` 回到该子路径的起点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    MoveTo(Point),
    LineTo(Point),
    /// 二次贝塞尔：控制点、终点。
    QuadTo(Point, Point),
    /// 三次贝塞尔：两个控制点、终点。
    CubicTo(Point, Point, Point),
    Close,
}

/// 直线段（26.6 定点）。y 轴向下；方向由起点到终点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

/// 平坦化拒面（敌意轮廓的有界性——绝不算到天荒地老）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlattenError {
    /// 线段数超过 [`MAX_SEGMENTS`]（曲线嵌套过深或动词流过长）。
    TooManySegments,
    /// 坐标超出 [`COORD_LIMIT`]（26.6 定点；内部算术按此界取宽位）。
    CoordinateOutOfRange,
    /// 没起子路径就落笔（`LineTo`、`QuadTo`、`CubicTo` 出现在 `MoveTo`
    /// 之前，或出现在 `Close` 之后）。字库里的轮廓每个子路径都以
    /// `MoveTo` 起头，别的形态按畸形拒。
    NoSubpath,
}

/// 单次平坦化的线段数上界。
pub const MAX_SEGMENTS: usize = 1 << 16;
/// 坐标绝对值上界（26.6 定点，即 ±2048 像素——字形与图标蒙版远在其内）。
pub const COORD_LIMIT: i32 = 2048 * PX;

/// 细分深度帽（每层减半，12 层后一段曲线至多 4096 段）。
const MAX_DEPTH: u8 = 12;

/// 把动词流平坦化成首尾相接的直线段流。`tol` 是平坦度容差（26.6 定点，
/// 控制点离弦的距离）：曲线被二分到每个控制点离弦不超过 `tol` 为止；
/// 零容差退化为深度帽下的最细二分。容差为负、没起子路径就落笔、坐标越界
/// 都拒（[`FlattenError`]）——光栅核只吃合法段流。
pub fn flatten(verbs: &[Verb], tol: i32, out: &mut Vec<Segment>) -> Result<(), FlattenError> {
    if tol < 0 {
        return Err(FlattenError::CoordinateOutOfRange);
    }
    let mut st = Flat { out, tol2: (tol as i64) * tol as i64, cur: Point::new(0, 0), origin: Point::new(0, 0), open: false };
    for v in verbs {
        match *v {
            Verb::MoveTo(p) => {
                st.close_subpath()?;
                st.check(p)?;
                st.cur = p;
                st.origin = p;
                st.open = true;
            }
            Verb::LineTo(p) => {
                st.check(p)?;
                st.closed()?;
                let p0 = st.cur;
                st.push(p0, p)?;
                st.cur = p;
            }
            Verb::QuadTo(c, p) => {
                st.check(c)?;
                st.check(p)?;
                st.closed()?;
                let p0 = st.cur;
                st.quad(p0, c, p, 0)?;
                st.cur = p;
            }
            Verb::CubicTo(c1, c2, p) => {
                st.check(c1)?;
                st.check(c2)?;
                st.check(p)?;
                st.closed()?;
                let p0 = st.cur;
                st.cubic(p0, c1, c2, p, 0)?;
                st.cur = p;
            }
            Verb::Close => st.close_subpath()?,
        }
    }
    // 流尾没写 Close 的子路径同样闭合——出去的段流恒是闭多边形边流。
    st.close_subpath()?;
    Ok(())
}

struct Flat<'a> {
    out: &'a mut Vec<Segment>,
    /// 容差的平方。
    tol2: i64,
    /// 当前点。
    cur: Point,
    /// 当前子路径的起点。
    origin: Point,
    /// 有没有起了子路径。
    open: bool,
}

impl Flat<'_> {
    fn check(&self, p: Point) -> Result<(), FlattenError> {
        if p.x.unsigned_abs() > COORD_LIMIT as u32 || p.y.unsigned_abs() > COORD_LIMIT as u32 {
            Err(FlattenError::CoordinateOutOfRange)
        } else {
            Ok(())
        }
    }

    fn closed(&self) -> Result<(), FlattenError> {
        if self.open {
            Ok(())
        } else {
            Err(FlattenError::NoSubpath)
        }
    }

    /// 闭合当前子路径：末点回到起点出一段（末点已在起点时是零长段，光栅核
    /// 自然丢弃），然后标记为未起。
    fn close_subpath(&mut self) -> Result<(), FlattenError> {
        if self.open {
            let (end, origin) = (self.cur, self.origin);
            self.push(end, origin)?;
            self.cur = origin;
            self.open = false;
        }
        Ok(())
    }

    fn push(&mut self, a: Point, b: Point) -> Result<(), FlattenError> {
        if self.out.len() >= MAX_SEGMENTS {
            return Err(FlattenError::TooManySegments);
        }
        self.out.push(Segment { x0: a.x, y0: a.y, x1: b.x, y1: b.y });
        Ok(())
    }

    /// 点 `p` 到线段 `ab` 的距离不超过容差（处处交叉相乘，无除法）。
    fn near(a: Point, b: Point, p: Point, tol2: i64) -> bool {
        let (ax, ay, bx, by, px, py) = (a.x as i64, a.y as i64, b.x as i64, b.y as i64, p.x as i64, p.y as i64);
        let (dx, dy) = (bx - ax, by - ay);
        let (ex, ey) = (px - ax, py - ay);
        let len2 = dx * dx + dy * dy;
        if len2 == 0 {
            return ex * ex + ey * ey <= tol2; // 弦退化成点：按点距算
        }
        let dot = dx * ex + dy * ey;
        if dot < 0 {
            return ex * ex + ey * ey <= tol2; // 垂足在 a 之前：按到 a 的距离算
        }
        if dot > len2 {
            let (fx, fy) = (px - bx, py - by);
            return fx * fx + fy * fy <= tol2; // 垂足在 b 之后：按到 b 的距离算
        }
        // 距离 = |叉积| / 弦长 ⇒ 距离² ≤ 容差² ⇔ 叉积² ≤ 容差²·弦长²。
        // 坐标界 ±2048 像素下叉积到 2³⁸、平方到 2⁷⁶——积用 i128。
        let cross = i128::from(dx * ey - dy * ex);
        cross * cross <= i128::from(tol2) * i128::from(len2)
    }

    fn mid(a: Point, b: Point) -> Point {
        Point::new((a.x + b.x) / 2, (a.y + b.y) / 2)
    }

    fn quad(&mut self, p0: Point, c: Point, p2: Point, depth: u8) -> Result<(), FlattenError> {
        if depth >= MAX_DEPTH || Self::near(p0, p2, c, self.tol2) {
            return self.push(p0, p2);
        }
        let m01 = Self::mid(p0, c);
        let m12 = Self::mid(c, p2);
        let m = Self::mid(m01, m12);
        self.quad(p0, m01, m, depth + 1)?;
        self.quad(m, m12, p2, depth + 1)
    }

    fn cubic(&mut self, p0: Point, c1: Point, c2: Point, p3: Point, depth: u8) -> Result<(), FlattenError> {
        if depth >= MAX_DEPTH || (Self::near(p0, p3, c1, self.tol2) && Self::near(p0, p3, c2, self.tol2)) {
            return self.push(p0, p3);
        }
        let (m01, m12, m23) = (Self::mid(p0, c1), Self::mid(c1, c2), Self::mid(c2, p3));
        let (ma, mb) = (Self::mid(m01, m12), Self::mid(m12, m23));
        let m = Self::mid(ma, mb);
        self.cubic(p0, m01, ma, m, depth + 1)?;
        self.cubic(m, mb, m23, p3, depth + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: i32, y: i32, w: i32, h: i32) -> Vec<Verb> {
        vec![
            Verb::MoveTo(Point::from_px(x, y)),
            Verb::LineTo(Point::from_px(x + w, y)),
            Verb::LineTo(Point::from_px(x + w, y + h)),
            Verb::LineTo(Point::from_px(x, y + h)),
            Verb::Close,
        ]
    }

    // —— 闭合矩形出四条首尾相接的段（Close 补出回到起点的那一段）——
    #[test]
    fn flatten_square_closes_on_close() {
        let mut out = Vec::new();
        flatten(&square(1, 2, 3, 4), PX16, &mut out).unwrap();
        let want = [
            (64, 128, 256, 128),
            (256, 128, 256, 384),
            (256, 384, 64, 384),
            (64, 384, 64, 128),
        ];
        assert_eq!(out.len(), want.len());
        for (s, w) in out.iter().zip(want) {
            assert_eq!((s.x0, s.y0, s.x1, s.y1), w);
        }
    }

    // —— 流尾没写 Close 的子路径同样闭合——
    #[test]
    fn flatten_closes_at_end_of_stream() {
        let mut out = Vec::new();
        flatten(&square(0, 0, 2, 2)[..4], PX16, &mut out).unwrap();
        assert_eq!(out.len(), 4, "三条边加一条闭合段");
        let last = out[3];
        assert_eq!((last.x0, last.y0, last.x1, last.y1), (0, 128, 0, 0));
    }

    // —— 两个子路径各自闭合——
    #[test]
    fn flatten_two_subpaths_each_close() {
        let mut verbs = square(0, 0, 2, 2);
        verbs.extend(square(10, 10, 2, 2));
        let mut out = Vec::new();
        flatten(&verbs, PX16, &mut out).unwrap();
        assert_eq!(out.len(), 8);
        // 第一子路径的闭合段之后紧跟第二子路径的第一段。
        assert_eq!((out[3].x1, out[3].y1), (0, 0));
        assert_eq!((out[4].x0, out[4].y0), (640, 640));
    }

    // —— 拒面：没起子路径就落笔、坐标越界、容差为负、段数越界 ——
    #[test]
    fn flatten_rejects_malformed_streams() {
        let mut out = Vec::new();
        assert_eq!(flatten(&[Verb::LineTo(Point::new(1, 1))], PX16, &mut out), Err(FlattenError::NoSubpath));
        assert_eq!(flatten(&[Verb::Close, Verb::LineTo(Point::new(1, 1))], PX16, &mut out), Err(FlattenError::NoSubpath));
        assert!(out.is_empty(), "拒面零落段");
        assert_eq!(
            flatten(&square(0, 0, 1, 1), -1, &mut out),
            Err(FlattenError::CoordinateOutOfRange)
        );
        let mut far = square(0, 0, 1, 1);
        far[1] = Verb::LineTo(Point::new(COORD_LIMIT + 1, 0));
        assert_eq!(flatten(&far, PX16, &mut out), Err(FlattenError::CoordinateOutOfRange));
        far[1] = Verb::LineTo(Point::new(i32::MAX, i32::MIN));
        assert_eq!(flatten(&far, PX16, &mut out), Err(FlattenError::CoordinateOutOfRange));
        assert!(out.is_empty());
    }

    // —— 段数上界：直线段流越过上界即拒，已收的段停在上界处 ——
    #[test]
    fn flatten_rejects_runaway_segment_count() {
        let mut verbs = vec![Verb::MoveTo(Point::from_px(0, 0))];
        for i in 0..(MAX_SEGMENTS as i32 + 10) {
            let (x, y) = (i % 300, (i / 300) % 300);
            verbs.push(Verb::LineTo(Point::from_px(x, y)));
        }
        let mut out = Vec::new();
        assert_eq!(flatten(&verbs, PX16, &mut out), Err(FlattenError::TooManySegments));
        assert_eq!(out.len(), MAX_SEGMENTS, "恰停在上界");
        // 零容差的曲线二分到整数中点重合为止，段数有界、不越界即放行。
        let mut verbs = Vec::new();
        for _ in 0..20 {
            verbs.push(Verb::MoveTo(Point::from_px(0, 0)));
            verbs.push(Verb::CubicTo(
                Point::from_px(30, 0),
                Point::from_px(0, 30),
                Point::from_px(30, 30),
            ));
            verbs.push(Verb::Close);
        }
        out.clear();
        flatten(&verbs, 0, &mut out).unwrap();
        assert!(out.len() <= MAX_SEGMENTS && out.len() >= 20 * 16);
    }

    // —— 二次曲线：平坦化后每一段都在容差内贴着曲线，段数随容差收紧而增 ——
    #[test]
    fn flatten_quad_within_tolerance() {
        let (p0, c, p2) = (Point::from_px(0, 0), Point::from_px(50, 80), Point::from_px(100, 0));
        // 曲线上的点 q(t) = (1−t)²p0 + 2t(1−t)c + t²p2；逐点量到折线的距离。
        let dist_to_polyline = |t: f64, segs: &[Segment]| -> f64 {
            let (mt, tt) = (1.0 - t, t);
            let qx = 2.0 * mt * tt * c.x as f64 + tt * tt * p2.x as f64;
            let qy = 2.0 * mt * tt * c.y as f64 + tt * tt * p2.y as f64;
            let mut best = f64::MAX;
            for s in segs {
                let (ax, ay, bx, by) = (s.x0 as f64, s.y0 as f64, s.x1 as f64, s.y1 as f64);
                let (dx, dy) = (bx - ax, by - ay);
                let len2 = dx * dx + dy * dy;
                let tt2 = if len2 == 0.0 { 0.0 } else { (((qx - ax) * dx + (qy - ay) * dy) / len2).clamp(0.0, 1.0) };
                let (ex, ey) = (qx - (ax + dx * tt2), qy - (ay + dy * tt2));
                best = best.min((ex * ex + ey * ey).sqrt());
            }
            best
        };
        let mut coarse = Vec::new();
        flatten(&[Verb::MoveTo(p0), Verb::QuadTo(c, p2), Verb::Close], 8 * PX, &mut coarse).unwrap();
        let mut fine = Vec::new();
        flatten(&[Verb::MoveTo(p0), Verb::QuadTo(c, p2), Verb::Close], PX16, &mut fine).unwrap();
        assert!(fine.len() > coarse.len(), "容差收紧段数应增：细 {} 粗 {}", fine.len(), coarse.len());
        for k in 1..40 {
            let t = k as f64 / 40.0;
            assert!(dist_to_polyline(t, &fine) <= PX16 as f64 + 0.01, "t={t}: {}", dist_to_polyline(t, &fine));
        }
        // 端点精确：首段起点是 p0、倒数第二段的终点是 p2（末段是 Close 补的回起点段）。
        assert_eq!((fine[0].x0, fine[0].y0), (p0.x, p0.y));
        assert_eq!((fine[fine.len() - 2].x1, fine[fine.len() - 2].y1), (p2.x, p2.y));
        let close = fine[fine.len() - 1];
        assert_eq!((close.x0, close.y0, close.x1, close.y1), (p2.x, p2.y, p0.x, p0.y));
    }
}
