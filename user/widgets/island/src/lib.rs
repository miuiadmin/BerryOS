//! berry-island——G3 刀 13：灵动岛四态流体弹簧动画。
//!
//! **Spring2D 临界阻尼弹簧**：驱动 Compact/Minimal/Expanded/LockScreen
//! Banner 四态切换。临界阻尼（ζ=1）= 无超调无振荡，位置+速度双通道。
//! 圆角半径有自己的第三通道，与宽高同刚度、同步长——到位后三者都等于该状态的
//! 几何表值。
//!
//! 纯面纪律：弹簧积分/状态机/几何计算 = 零 I/O 纯函数（host 可测）。
#![cfg_attr(not(test), no_std)]

/// 二维弹簧——临界阻尼（ζ=1）。
/// 每通道独立：位置 x 与速度 vx 的显式欧拉积分。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring2D {
    pub x: f32, pub y: f32,
    pub vx: f32, pub vy: f32,
    /// 目标位置。
    pub tx: f32, pub ty: f32,
    /// 弹簧刚度（ω²——角频率平方）。临界阻尼 ζ=1 → damping = 2ω。
    pub stiffness: f32,
    /// 时间步长（秒）。
    pub dt: f32,
}

/// √k。core 的 f32 没有开方（本钉版工具链 no_std 下没有 `f32::sqrt`），用牛顿
/// 迭代：先按位模式把指数折半取初值（差在 2 的幂次以内），再迭代五步到 f32 精度。
/// k 小于最小正规格数（含 0、负、NaN）按 0 处理——ω=0，阻尼也就没有了。
fn sqrt_pos(k: f32) -> f32 {
    if !(k >= f32::MIN_POSITIVE) {
        return 0.0;
    }
    let mut r = f32::from_bits((k.to_bits() >> 1) + 0x1FC0_0000);
    for _ in 0..5 {
        r = 0.5 * (r + k / r);
    }
    r
}

/// 临界阻尼通道积分一步（半隐式欧拉：先推速度、再用新速度推位置）。
/// `stiffness` 是 ω²、`omega` 是 √stiffness，阻尼取 2ω——ζ=1 对任何刚度都成立。
/// 宽、高、圆角三个通道都走这一条。
#[inline]
fn integrate(x: f32, v: f32, target: f32, stiffness: f32, omega: f32, dt: f32) -> (f32, f32) {
    let a = -stiffness * (x - target) - 2.0 * omega * v;
    let v = v + a * dt;
    (x + v * dt, v)
}

impl Spring2D {
    /// 标准灵动岛弹簧——ω=12（≈2Hz 收敛）。
    pub fn island_default() -> Spring2D {
        Spring2D {
            x: 0.0, y: 0.0, vx: 0.0, vy: 0.0,
            tx: 0.0, ty: 0.0,
            stiffness: 12.0 * 12.0, // ω² = 144
            dt: 1.0 / 120.0,        // 120fps
        }
    }

    /// 设定目标位置。
    pub fn set_target(&mut self, tx: f32, ty: f32) {
        self.tx = tx;
        self.ty = ty;
    }

    /// 积分一步（半隐式欧拉——临界阻尼ζ=1）。
    /// 返回 (x, y, settled)——settled=距目标 < ε 且速度 < ε。
    pub fn step(&mut self) -> (f32, f32, bool) {
        // 半隐式欧拉：每通道独立，ζ=1 的阻尼随刚度走（此前 ω 写死 12——stiffness
        // 一改就不是临界阻尼了：调硬会超调，调软会拖沓）。
        let omega = sqrt_pos(self.stiffness);
        let (x, vx) = integrate(self.x, self.vx, self.tx, self.stiffness, omega, self.dt);
        let (y, vy) = integrate(self.y, self.vy, self.ty, self.stiffness, omega, self.dt);
        self.x = x;
        self.y = y;
        self.vx = vx;
        self.vy = vy;

        let settled = (self.x - self.tx).abs() < 0.5
            && (self.y - self.ty).abs() < 0.5
            && self.vx.abs() < 1.0
            && self.vy.abs() < 1.0;
        (self.x, self.y, settled)
    }
}

/// 灵动岛状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IslandState {
    /// 紧凑态——药丸形（默认）。
    Compact,
    /// 最小态——圆点（通知到达前过渡）。
    Minimal,
    /// 展开态——全宽面板（长按/点击）。
    Expanded,
    /// 锁屏横幅。
    LockBanner,
}

/// 状态几何——每种状态的 (width, height, corner_radius)。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IslandGeometry {
    pub width: f32,
    pub height: f32,
    pub corner_radius: f32,
}

impl IslandState {
    /// 该状态的目标几何（逻辑像素——390pt 域面）。
    pub fn geometry(&self) -> IslandGeometry {
        match self {
            IslandState::Compact => IslandGeometry { width: 180.0, height: 36.0, corner_radius: 18.0 },
            IslandState::Minimal => IslandGeometry { width: 36.0, height: 36.0, corner_radius: 18.0 },
            IslandState::Expanded => IslandGeometry { width: 358.0, height: 160.0, corner_radius: 24.0 },
            IslandState::LockBanner => IslandGeometry { width: 358.0, height: 64.0, corner_radius: 16.0 },
        }
    }

    /// 合法状态转移表。
    pub fn can_transition(&self, to: IslandState) -> bool {
        use IslandState::*;
        matches!(
            (self, to),
            (Compact, Minimal) | (Compact, Expanded) | (Compact, LockBanner)
                | (Minimal, Compact) | (Minimal, Expanded)
                | (Expanded, Compact)
                | (LockBanner, Compact)
        )
    }
}

/// 圆角半径的弹簧通道——与 [`Spring2D`] 同一组系数，只是单维。
struct CornerSpring {
    radius: f32,
    velocity: f32,
    target: f32,
}

/// 灵动岛控制器——状态+弹簧+几何。新建即停在 Compact 的几何上；转移时宽、高、
/// 圆角三个通道从当前值连续地流向目标。
pub struct IslandController {
    pub state: IslandState,
    pub spring: Spring2D,
    /// 当前几何（弹簧驱动中的实时值）。
    pub current_geom: IslandGeometry,
    /// 目标几何。
    pub target_geom: IslandGeometry,
    /// 圆角通道。
    corner: CornerSpring,
}

impl IslandController {
    pub fn new() -> IslandController {
        let g = IslandState::Compact.geometry();
        // 弹簧的起点就是当前几何。（此前弹簧留在原点 (0,0) 而当前几何写的是
        // 180×36：开机后第一次转移，几何从第一帧起就塌到 0 再长出来。）
        let mut spring = Spring2D::island_default();
        spring.x = g.width;
        spring.y = g.height;
        spring.set_target(g.width, g.height);
        IslandController {
            state: IslandState::Compact,
            spring,
            current_geom: g,
            target_geom: g,
            corner: CornerSpring { radius: g.corner_radius, velocity: 0.0, target: g.corner_radius },
        }
    }

    /// 请求状态转移——合法则更新目标几何并返回 true。
    pub fn transition(&mut self, to: IslandState) -> bool {
        if !self.state.can_transition(to) {
            return false;
        }
        self.state = to;
        self.target_geom = to.geometry();
        self.spring.set_target(self.target_geom.width, self.target_geom.height);
        self.corner.target = self.target_geom.corner_radius;
        true
    }

    /// 逐帧步进——弹簧积分后更新当前几何。
    /// 返回 settled（宽高到位且速度趋零；圆角的行程至多 8pt，同节奏下总先到位）。
    pub fn step(&mut self) -> bool {
        let (w, h, settled) = self.spring.step();
        self.current_geom.width = w;
        self.current_geom.height = h;
        // 圆角跟自己的通道走。（此前按宽度线性折算：Compact 算成 20.68、锁屏
        // 横幅算成 24，几何表写的是 18 和 16。）
        let (r, rv) = integrate(
            self.corner.radius,
            self.corner.velocity,
            self.corner.target,
            self.spring.stiffness,
            sqrt_pos(self.spring.stiffness),
            self.spring.dt,
        );
        self.corner.radius = r;
        self.corner.velocity = rv;
        self.current_geom.corner_radius = r;
        settled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_converges() {
        let mut s = Spring2D::island_default();
        s.set_target(100.0, 50.0);
        let mut settled = false;
        for i in 0..600 { // 5 秒 @120fps
            let (_, _, st) = s.step();
            if st {
                settled = true;
                break;
            }
            assert!(i < 599, "应在 5s 内收敛（600 帧帽）");
        }
        assert!(settled);
        assert!((s.x - 100.0).abs() < 1.0);
        assert!((s.y - 50.0).abs() < 1.0);
    }

    #[test]
    fn spring_critical_no_overshoot() {
        let mut s = Spring2D::island_default();
        s.set_target(100.0, 0.0);
        let mut max_x = 0.0f32;
        for _ in 0..600 {
            let (x, _, _) = s.step();
            if x > max_x { max_x = x; }
        }
        assert!(max_x <= 101.0, "临界阻尼无超调：max_x={} ≤ 101", max_x);
    }

    #[test]
    fn state_geometry() {
        let c = IslandState::Compact.geometry();
        assert_eq!(c.width, 180.0);
        assert_eq!(c.height, 36.0);
        let e = IslandState::Expanded.geometry();
        assert!(e.width > c.width);
        assert!(e.height > c.height);
    }

    #[test]
    fn state_transitions() {
        assert!(IslandState::Compact.can_transition(IslandState::Expanded));
        assert!(IslandState::Expanded.can_transition(IslandState::Compact));
        assert!(!IslandState::Minimal.can_transition(IslandState::LockBanner));
    }

    #[test]
    fn controller_transition_and_settle() {
        let mut ic = IslandController::new();
        assert!(ic.transition(IslandState::Expanded));
        assert_eq!(ic.target_geom.width, 358.0);
        let mut settled = false;
        for _ in 0..600 {
            if ic.step() { settled = true; break; }
        }
        assert!(settled);
        assert!((ic.current_geom.width - 358.0).abs() < 2.0);
    }

    #[test]
    fn controller_rejects_invalid() {
        let mut ic = IslandController::new();
        // Minimal→LockBanner 不合法
        ic.state = IslandState::Minimal;
        assert!(!ic.transition(IslandState::LockBanner));
    }
    // ---- 起点与几何一致、开机首帧、圆角到位、刚度可改 ----

    /// 新建的控制器停在 Compact 的几何上：弹簧的起点就是当前几何——不步进则已，
    /// 一步进几何不动、即报到位。（此前弹簧从原点 (0,0) 起步：第一帧几何塌成
    /// 0×0。）
    #[test]
    fn new_controller_is_at_rest_on_the_compact_geometry() {
        let mut ic = IslandController::new();
        let c = IslandState::Compact.geometry();
        assert_eq!((ic.current_geom.width, ic.current_geom.height, ic.current_geom.corner_radius), (180.0, 36.0, 18.0));
        assert_eq!((c.width, c.height, c.corner_radius), (180.0, 36.0, 18.0), "Compact 几何表");
        assert!(ic.step(), "已在目标上：一步即到位");
        assert_eq!((ic.current_geom.width, ic.current_geom.height), (180.0, 36.0));
        assert!((ic.current_geom.corner_radius - 18.0).abs() < 1e-4);
        assert!(ic.step(), "再一步仍到位");
    }

    /// 开机后第一次展开：宽、高、圆角都从 Compact 的值流向 Expanded 的值——全程
    /// 夹在起点与目标之间，从静止起步不回头。
    #[test]
    fn first_transition_starts_from_the_current_geometry() {
        let mut ic = IslandController::new();
        assert!(ic.transition(IslandState::Expanded));
        let (mut prev_w, mut prev_h, mut prev_r) = (180.0f32, 36.0f32, 18.0f32);
        let mut frames = 0usize;
        let mut settled = false;
        while frames < 600 {
            frames += 1;
            settled = ic.step();
            let (w, h, r) = (ic.current_geom.width, ic.current_geom.height, ic.current_geom.corner_radius);
            assert!(w >= 179.999 && w <= 358.001, "宽度夹在 180 与 358 之间：{w}");
            assert!(h >= 35.999 && h <= 160.001, "高度夹在 36 与 160 之间：{h}");
            assert!(r >= 17.999 && r <= 24.001, "圆角夹在 18 与 24 之间：{r}");
            assert!(w >= prev_w - 1e-3 && h >= prev_h - 1e-3 && r >= prev_r - 1e-3, "从静止起步：不回头 {w} {h} {r}");
            (prev_w, prev_h, prev_r) = (w, h, r);
            if settled {
                break;
            }
        }
        assert!(settled, "600 帧内到位");
        assert!((ic.current_geom.width - 358.0).abs() < 0.5);
        assert!((ic.current_geom.height - 160.0).abs() < 0.5);
        assert!((ic.current_geom.corner_radius - 24.0).abs() < 0.05);
    }

    /// 圆角跟状态几何表走：Compact、Minimal、Expanded、锁屏横幅到位后，圆角、宽、
    /// 高都等于该状态几何表里的值。（此前圆角按宽度线性折算：Compact 算成
    /// 20.68、锁屏横幅算成 24，几何表写的是 18 和 16。）
    #[test]
    fn corner_radius_settles_on_every_state_geometry() {
        // (从 Compact 起的转移路径, 终态)
        let paths: [(&[IslandState], IslandState); 4] = [
            (&[], IslandState::Compact),
            (&[IslandState::Minimal], IslandState::Minimal),
            (&[IslandState::Expanded], IslandState::Expanded),
            (&[IslandState::LockBanner], IslandState::LockBanner),
        ];
        // 各态几何表：(宽, 高, 圆角)。
        let table = [
            (180.0f32, 36.0f32, 18.0f32),
            (36.0, 36.0, 18.0),
            (358.0, 160.0, 24.0),
            (358.0, 64.0, 16.0),
        ];
        for ((path, end), (w, h, r)) in paths.iter().zip(table) {
            let mut ic = IslandController::new();
            for to in path.iter() {
                assert!(ic.transition(*to), "{end:?}");
            }
            assert_eq!(ic.target_geom, end.geometry());
            let mut settled = false;
            for _ in 0..600 {
                if ic.step() {
                    settled = true;
                    break;
                }
            }
            assert!(settled, "{end:?}：600 帧内到位");
            let g = ic.current_geom;
            assert!((g.width - w).abs() < 0.5, "{end:?} 宽 {} 对 {w}", g.width);
            assert!((g.height - h).abs() < 0.5, "{end:?} 高 {} 对 {h}", g.height);
            assert!((g.corner_radius - r).abs() < 0.05, "{end:?} 圆角 {} 对 {r}", g.corner_radius);
        }
    }

    /// 转移途中再转移：三个通道从当时的值连续流向新目标，不跳。
    #[test]
    fn retarget_mid_flight_stays_continuous() {
        let mut ic = IslandController::new();
        assert!(ic.transition(IslandState::Expanded));
        let mut frames = 1usize;
        while frames < 12 {
            ic.step();
            frames += 1;
        }
        let before = ic.current_geom;
        assert!(before.width > 181.0 && before.width < 300.0, "途中：{}", before.width);
        assert!(ic.transition(IslandState::Compact), "Expanded → Compact 合法");
        assert_eq!(ic.target_geom, IslandState::Compact.geometry());
        ic.step();
        let after = ic.current_geom;
        assert!((after.width - before.width).abs() < 20.0, "宽度不跳：{} → {}", before.width, after.width);
        assert!((after.height - before.height).abs() < 10.0, "高度不跳");
        assert!((after.corner_radius - before.corner_radius).abs() < 1.0, "圆角不跳：{} → {}", before.corner_radius, after.corner_radius);
        let mut settled = false;
        for _ in 0..600 {
            if ic.step() {
                settled = true;
                break;
            }
        }
        assert!(settled);
        assert!((ic.current_geom.width - 180.0).abs() < 0.5);
    }

    /// 开方对得上：默认刚度 144 给出恰好的 12（阻尼与此前写死的 2×12 逐位相同）；
    /// 以 std 的 `f32::sqrt` 为准，2 的幂次跨 60 个数量级相对误差在十万分之一以内；
    /// 0、负、NaN、次规格数按 0；最大有限值不溢出。
    #[test]
    fn sqrt_pos_matches_known_roots() {
        assert_eq!(sqrt_pos(144.0), 12.0, "默认刚度：开方结果恰为 12");
        for e in -30..=30 {
            for m in [1.0f32, 1.1, 1.5, 3.7, 9.9] {
                let k = m * 2f32.powi(e);
                let (got, want) = (sqrt_pos(k), k.sqrt());
                assert!(got > 0.0 && ((got / want) - 1.0).abs() < 1e-5, "sqrt({k}) = {got}，应为 {want}");
            }
        }
        for k in [0.0f32, -4.0, f32::NAN, f32::MIN_POSITIVE * 0.5] {
            assert_eq!(sqrt_pos(k), 0.0, "{k} 按 0");
        }
        assert!(((sqrt_pos(f32::MAX) / f32::MAX.sqrt()) - 1.0).abs() < 1e-5, "最大有限值");
    }

    /// 刚度是公开字段：改了它，临界阻尼仍成立。调硬（k=400、ω=20）不超调；调软
    /// （k=36、ω=6）按临界阻尼的节奏到位——解 x(t)=100·(1−e^(−6t)(1+6t))，
    /// 速度 3600·t·e^(−6t) 降到 1 以下约在 t≈1.45s，即 175 帧上下；过阻尼要
    /// 400 帧左右。
    #[test]
    fn stiffness_change_keeps_critical_damping() {
        let mut s = Spring2D::island_default();
        s.stiffness = 400.0;
        s.set_target(100.0, 50.0);
        let (mut max_x, mut max_y) = (0.0f32, 0.0f32);
        let mut stiff_frames = 0usize;
        for i in 0..600 {
            let (x, y, settled) = s.step();
            max_x = max_x.max(x);
            max_y = max_y.max(y);
            if settled {
                stiff_frames = i + 1;
                break;
            }
        }
        assert!(stiff_frames > 0, "调硬后 600 帧内到位");
        assert!(max_x <= 100.5, "临界阻尼不超调：max_x={max_x}");
        assert!(max_y <= 50.5, "临界阻尼不超调：max_y={max_y}");
        assert!((s.x - 100.0).abs() < 0.5 && (s.y - 50.0).abs() < 0.5);
        let mut s = Spring2D::island_default();
        s.stiffness = 36.0;
        s.set_target(100.0, 0.0);
        let mut soft_frames = 0usize;
        let mut max_x = 0.0f32;
        for i in 0..600 {
            let (x, _, settled) = s.step();
            max_x = max_x.max(x);
            if settled {
                soft_frames = i + 1;
                break;
            }
        }
        assert!(soft_frames > 0 && soft_frames <= 240, "角频率 6 的临界阻尼，约 175 帧到位：{soft_frames}");
        assert!(max_x <= 100.5);
    }
}
