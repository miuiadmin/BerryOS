//! 动效预算：`MotionBudget` = 用户偏好（`MotionPolicy`）∩ 设备档（`TierRenderPlan`）
//! ∩ 系统帽（`MotionCeiling`）× 呈现反馈（`Limits`）——四方取最严。
//! + G1 刀 1 的应用动效挂点（`MotionSink`/`MotionTarget`）。
//!
//! **2026-12 二次重建**：本文件曾被误覆盖（未提交）。规格来源：`tests/motion_budget.rs`
//! （605 行集成测试——`thermal_and_power_cut_inflight_motion_and_leave_no_wakeup`/
//! `system_ceiling_intersects_without_overwriting_application_or_user_state`/
//! `policy_intersects_device_ceiling_and_bounds_cross_table_admission`）+ `lib.rs`/
//! `paint.rs`/`swipe.rs` 消费者。**重建后必须跑 `cargo test -p berry-ui`（不带 --lib）。**

use berry_gfx::caps::TierRenderPlan;
use berry_gfx::tier::{EffectsTier, MotionCeiling, transition_cap_ms};
use crate::desc::NodeId;
use crate::{MotionPolicy, Ui};

/// 动效预算——生效值。`anims[]`/`springs[]`/`motion_sinks[]` 的推进与唤醒都看它。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotionBudget {
    pub enabled: bool,
    pub springs: bool,
    pub blur: bool,
    /// 帧率帽（0 = 不限；`POWER_MODE_OFF` 下 0 且 `enabled=false`——与"不限"区分靠 enabled）。
    pub fps_cap: u16,
    /// 过渡时长帽（ns）——tier 决定（`transition_cap_ms`）。
    pub transition_cap_ns: u64,
    pub duration_permille: u16,
    pub max_active: u8,
}

impl MotionBudget {
    /// 过渡时长：名义值经 `duration_permille` 折算 + 帽，再量化到 vsync 周期；**无中间帧截 0**。
    pub fn transition_ns(&self, nominal_ns: u64, period_ns: u64) -> u64 {
        let d = self.duration(nominal_ns);
        if period_ns == 0 || d == 0 {
            return d;
        }
        if d < period_ns.saturating_mul(2) {
            return 0;
        }
        // 量化后仍受帽（9 帧 × 16_666_667 = 150_000_003 > 150ms 帽——测试 `<= 150_000_000`）。
        crate::step::quantize_duration_ns(d, period_ns).min(self.transition_cap_ns)
    }

    /// 按 `duration_permille` 折算时长 + 帽；disabled 折叠到 0。u128 中间量——`u64::MAX × 1000`
    /// 在 u64 里 saturating 后再 /1000 会失真（`quiet_motion` 的 `dur_ns: u64::MAX` 期望醒在 MAX）。
    pub fn duration(&self, dur_ns: u64) -> u64 {
        if !self.enabled {
            return 0;
        }
        let d = (dur_ns as u128 * self.duration_permille as u128 / 1000).min(u64::MAX as u128) as u64;
        d.min(self.transition_cap_ns)
    }
}

/// tier → 两表合计并发动效帽（`motion_active_count` = anims + springs）：E4/E3 不帽
/// （= `MOTION_MAX`——admit 的 `limit < MOTION_MAX` 不成立，加到两表各自满）；
/// E2 = 8（`system_ceiling` DIM 测试断言）；E1/E0 不额外帽（instant cut 是"加了立即到
/// 终点"不是"不让加"）。
pub const fn max_active_for(tier: EffectsTier) -> u8 {
    match tier {
        EffectsTier::E4LiquidGlassOptical | EffectsTier::E3SpringFluid => crate::MOTION_MAX as u8,
        EffectsTier::E2SimpleFadeSlide => 8,
        EffectsTier::E1InstantCut | EffectsTier::E0None => u8::MAX,
    }
}

/// 呈现反馈面——真回执（`FRAME_PRESENTED`，`DISCARDED` 不计、同 seq 重复不计）的
/// late 连击 / 准点连击。**降级阈值 2、恢复滞回 8**（`feedback_requires_real_
/// receipts_and_recovers_with_hysteresis`）：三次 PRESENTED late 就收 springs/blur 并钉 60fps，
/// 要连续八次准点才放回——降快升慢，防抖。
#[derive(Debug, Clone, Copy, Default)]
pub struct Limits {
    last_presented_ns: Option<u64>,
    late_streak: u8,
    clean_streak: u8,
    degraded: bool,
}

impl Limits {
    pub const fn new() -> Self {
        Limits { last_presented_ns: None, late_streak: 0, clean_streak: 0, degraded: false }
    }

    /// 呈现回调。`jank` = 实际呈现晚于期望。只在 `FRAME_PRESENTED` 调（调用方过滤）。
    /// **单调防线**：`presented_ns` 不比上次新 → 丢弃（不倒退 `last`、不动 streak）——
    /// `stale_compositor_receipts_cannot_retime_or_degrade_motion`：过期回执既不 retime
    /// 也不降级。
    pub fn presented(&mut self, presented_ns: u64, _expected_ns: u64, jank: bool) {
        if self.last_presented_ns.is_some_and(|p| presented_ns <= p) {
            return;
        }
        self.last_presented_ns = Some(presented_ns);
        if jank {
            self.late_streak = self.late_streak.saturating_add(1);
            self.clean_streak = 0;
            if self.late_streak >= 3 {
                self.degraded = true;
            }
        } else {
            self.late_streak = 0;
            self.clean_streak = self.clean_streak.saturating_add(1);
            if self.degraded && self.clean_streak >= 8 {
                self.degraded = false;
            }
        }
    }

    pub fn newer(&self, ns: u64) -> bool {
        self.last_presented_ns.is_none_or(|p| ns > p)
    }

    /// 降级态（两次 late 进入，八次准点退出）。
    pub fn degraded(&self) -> bool {
        self.degraded
    }
    #[cfg(test)]
    pub fn dbg_lp(&self) -> Option<u64> { self.last_presented_ns }
}

/// 四方投影：policy ∩ plan ∩ ceiling，再经 limits。每维取最严（enabled 最先）。
pub fn budget_for(
    policy: MotionPolicy,
    plan: Option<&TierRenderPlan>,
    ceiling: Option<&MotionCeiling>,
    limits: &Limits,
    vsync_period_ns: u64,
) -> MotionBudget {
    // ---- enabled ----
    // Reduce Motion = 动效整体关停（`system_ceiling` 测试 123 行：reduce + ceiling 期望 !enabled）
    // ——但 `duration_permille` 保留（同测试 124 行断言 1250 不被清）。
    let mut enabled = policy.enabled && !policy.reduce_motion;
    // ---- tier（plan/ceiling 取低）----
    let mut tier = plan.map(|p| p.effects.tier);
    if let Some(c) = ceiling {
        tier = Some(match tier {
            Some(t) if (t as u8) <= c.tier as u8 => t,
            _ => c.tier,
        });
    }
    // POWER_MODE_OFF / E0 = 熄屏——ceiling 为 E0 时整体关停。
    if tier == Some(EffectsTier::E0None) {
        enabled = false;
    }
    // ---- springs ----
    let plan_springs = plan.map(|p| p.effects.spring_physics).unwrap_or(true);
    // E2SimpleFadeSlide = "简单淡入滑出"——无弹簧物理（system_ceiling 测试：DIM→E2 期望 !springs）。
    let tier_springs = tier.map(|t| matches!(t, EffectsTier::E4LiquidGlassOptical | EffectsTier::E3SpringFluid)).unwrap_or(true);
    let mut springs = enabled && !policy.reduce_motion && plan_springs && tier_springs;
    // ---- blur ----
    let plan_blur = plan.map(|p| p.allow_blur()).unwrap_or(true);
    let ceiling_blur = ceiling.map(|c| c.blur).unwrap_or(true);
    let mut blur = enabled && plan_blur && ceiling_blur;
    // ---- fps_cap：plan.target_fps_cap ∩ ceiling.fps_cap（取非零最小）→ limits。
    // **不含 vsync**——vsync 是 `rate_hz()`/`motion_interval_ns()` 的独立帽；`frame.rs`
    // 的 vote 测试要求 `max_hz=120`（panel）而 preferred=60（ballot 自算）——fps_cap 若
    // 被 vsync(60) 夹住 max_hz 就变 60。
    let plan_fps = plan.map(|p| p.effects.target_fps_cap).unwrap_or(0);
    let ceiling_fps = ceiling.map(|c| c.fps_cap).unwrap_or(0);
    let mut fps_cap = [plan_fps, ceiling_fps].into_iter().filter(|f| *f != 0).min().unwrap_or(0);
    let _ = vsync_period_ns;
    // 呈现反馈降级（需 `set_motion_feedback(true)` 开）：钉 60fps、收 springs/blur。
    if limits.degraded() {
        fps_cap = if fps_cap == 0 { 60 } else { fps_cap.min(60) };
        springs = false;
        blur = false;
    }
    // E0 = 熄屏——fps 无意义，钉 0（`thermal_and_power_cut`：plan(OFF) 的 max_hz==0）。
    // `!enabled`（Reduce Motion）**不**清 fps_cap——帽的值和开关独立（appshell 测试：
    // reduce_motion 下 ceiling 240 仍投影 240）。
    if tier == Some(EffectsTier::E0None) {
        fps_cap = 0;
    }
    // ---- transition_cap：plan 的 transition_duration_ms（nominal 380 / severe 150 / critical 0），
    // ceiling 侧用 transition_cap_ms(tier) 取更严；无 plan 无 tier = 不帽（`quiet_motion` 的 1s 动画）。
    let plan_cap = plan.map(|p| u64::from(p.effects.transition_duration_ms) * 1_000_000);
    let ceiling_cap = ceiling.map(|c| u64::from(transition_cap_ms(c.tier)) * 1_000_000);
    let transition_cap_ns = match (plan_cap, ceiling_cap) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    }.unwrap_or(u64::MAX);
    // ---- duration_permille：policy 投影，Reduce Motion 保留值（测试断言 1250 不被清）----
    let duration_permille = policy.duration_permille;
    // ---- max_active：policy ∩ tier 帽（tier 帽 0 = 不收——E1/E0 instant）----
    let tier_cap = tier.map(max_active_for).unwrap_or(policy.max_active);
    let max_active = policy.max_active.min(tier_cap);
    MotionBudget { enabled, springs, blur, fps_cap, transition_cap_ns, duration_permille, max_active }
}

impl<const N: usize> Ui<N> {
    /// 生效预算——四方投影。
    pub fn motion_budget(&self) -> MotionBudget {
        let off = Limits::new();
        budget_for(
            self.motion_policy,
            self.render_plan.as_ref(),
            self.system_motion_ceiling.as_ref(),
            if self.motion_feedback { &self.motion_limits } else { &off },
            self.vsync_period_ns,
        )
    }

    /// 设备档变更（内核 `PRESSURE_COMMIT` 回执 / embedder 重投影）。在飞 anim/spring
    /// 折到终点——档变低时旧时长的动画会越过新帽，直接切比半截干净。
    pub fn set_render_plan(&mut self, plan: &TierRenderPlan) {
        self.render_plan = Some(*plan);
        // 在飞弹簧按新帽收紧（E2/E1/E0 → cap 0 → deadline = 起拍 → 下一帧落地出槽）。
        // **不**在此立即写回——`no_intermediate_paint_cannot_undo_a_spring_cut`：cut 后
        // `next_wakeup()` 仍是起拍帧，中间不多画；写回由下一次 `render_frame` 的 tick 做。
        self.tighten_spring_budgets();
    }

    /// 系统动效帽（`motion_ceiling(power, pressure)` 的投影）——叠在 plan 之上、不覆盖
    /// 它（`set_render_plan` 不清 ceiling；`None` 才清）。AOD/OFF 在飞折到终点。
    pub fn set_system_motion_ceiling(&mut self, ceiling: Option<MotionCeiling>) {
        self.system_motion_ceiling = ceiling;
        self.tighten_spring_budgets();
    }

    /// policy 变更后按新预算收紧在飞弹簧的时长帽。
    pub(crate) fn tighten_spring_budgets(&mut self) {
        let budget = self.motion_budget();
        for sp in self.springs.iter_mut().flatten() {
            sp.tighten(budget);
        }
    }

    /// 呈现反馈开关（默认关——embedder 没接真回执时不能让它折减）。
    pub fn set_motion_feedback(&mut self, on: bool) {
        self.motion_feedback = on;
        if !on {
            self.motion_limits = Limits::new();
        }
    }

    /// snap 回弹的**节流窗**——和 `motion_interval_ns`（采样间隔）不同：轻域**不节流**
    /// （0——`snap_paint_no_throttle_light_viewport`：`tick(t0+16ms)` 在 16.67ms vsync 内
    /// 也要落画）；重域按 30Hz 落画门；有 fps 帽按帽。
    pub(crate) fn snap_interval_ns(&self) -> u64 {
        let fps = self.motion_budget().fps_cap;
        if fps != 0 {
            return 1_000_000_000 / u64::from(fps);
        }
        let px = u64::from(self.vp_w) * u64::from(self.vp_h);
        if px > crate::frame::SOFT_RENDER_HEAVY_PX { crate::swipe::SNAP_PAINT_MIN_NS } else { 0 }
    }

    /// 动效采样间隔——fps 帽非 0 时 = max(1e9/fps, vsync)（不短于屏周期）；无帽 = vsync
    /// （`stale_compositor`：vsync 重校 16.67ms 后 interval 同值；`system_ceiling`：30fps 帽
    /// → 33_333_333）。无帽 ≠ 0——动效总有一个采样节拍，vsync 是物理下限。
    /// 动效采样间隔：
    /// - 有 fps 帽：`max(1e9/fps, vsync)`（不短于屏周期）——`system_ceiling` 30fps→33_333_333；
    /// - 无帽：`max(vsync, 落画门)`——**高像素软渲染域**（w×h > `SOFT_RENDER_HEAVY_PX`，
    ///   如 1080×1920）加 30Hz 落画门 `SNAP_PAINT_MIN_NS`（`full_frame_owns_throttle`：
    ///   `due == 1 + 33_300_000`）；轻域（400×800）只有 vsync（`stale_compositor`：16_666_667）。
    pub fn motion_interval_ns(&self) -> u64 {
        let fps = self.motion_budget().fps_cap;
        if fps != 0 {
            return (1_000_000_000 / u64::from(fps)).max(self.vsync_period_ns);
        }
        let px = u64::from(self.vp_w) * u64::from(self.vp_h);
        let gate = if px > crate::frame::SOFT_RENDER_HEAVY_PX { crate::swipe::SNAP_PAINT_MIN_NS } else { 0 };
        self.vsync_period_ns.max(gate)
    }
}

// ---------- G1 刀 1：应用动效挂点 ----------

/// sink 写属性的窄面——`Ui<N>` 实现。只开动画写回用的三个方法。
pub trait MotionTarget {
    fn set_offset(&mut self, node: NodeId, ox: i32, oy: i32);
    fn set_opacity(&mut self, node: NodeId, alpha: u8);
    /// 本帧时刻（`Ui::last_now_ns`）——sink 的 `apply` 按它推进。
    fn now_ns(&self) -> u64;
}

/// 应用自定义动效的挂点。
pub trait MotionSink {
    /// 有未完成动效——true 时 `next_wakeup` 把 `next_change_ns` 纳入 min。
    fn active(&self) -> bool;
    /// 下一次可见变化的时刻（`None` = 无——不会被唤醒）。
    /// 从 `now_ns` 起下一次**可见**变化的时刻。无入参的版本（原签名）让 sink 返不了
    /// "从当前起的下一像素"——`HingeSink` 的带高在 240ms 里跨几十个像素，返终点会让
    /// 帧泵在中间漏掉每次像素变化；返 None 又会让它掉出 wake 链。加 `now_ns`（G3 刀 2c）。
    fn next_change_ns(&self, now_ns: u64) -> Option<u64>;
    /// 推进到 `now_ns` 并写属性。每帧对每个 active sink 调一次。
    fn apply(&mut self, target: &mut dyn MotionTarget, now_ns: u64);
    /// 可选的 WM 铰链线：普通 sink 不产生线；`HingeSink` 用拓扑带的
    /// x/y/w 加当前插值角度生成 9B `OP_WM_HINGE` 请求。
    fn wm_hinge_req(&self, _band: &crate::sdk::Hinge, _now_ns: u64) -> Option<[u8; 9]> {
        None
    }
    /// 外部姿态源更新角度；普通 sink 返回 false，HingeSink 从当前插值角续到新目标。
    fn retarget_hinge(&mut self, _angle_deg: u16, _now_ns: u64) -> bool {
        false
    }
    /// 释放（sink 完成后 `Ui` 调——让它丢掉 NodeId 等资源）。
    fn finish(&mut self) {}
}

/// 槽上限——静态定容，和 `ANIM_MAX` 同形。
pub const MOTION_SINKS_MAX: usize = 4;

/// 参考实现：线性 tween——从 `from` 到 `to`，`start_ns` 起 `dur_ns` 内完成。
pub struct LinearTween {
    pub node: NodeId,
    pub axis_x: bool,
    pub from: i32,
    pub to: i32,
    pub start_ns: u64,
    pub dur_ns: u64,
    pub other_axis: i32,
    done: bool,
}

impl LinearTween {
    pub fn new(node: NodeId, axis_x: bool, from: i32, to: i32, start_ns: u64, dur_ns: u64) -> Self {
        LinearTween { node, axis_x, from, to, start_ns, dur_ns, other_axis: 0, done: dur_ns == 0 }
    }

    pub fn with_other_axis(mut self, v: i32) -> Self {
        self.other_axis = v;
        self
    }

    fn value_at(&self, now_ns: u64) -> i32 {
        if now_ns <= self.start_ns {
            return self.from;
        }
        let t = now_ns - self.start_ns;
        if t >= self.dur_ns {
            return self.to;
        }
        // i128：|Δ| ≤ 2^32、t < 2^64，i64 乘法在 dur≈u64::MAX / now=1<<63 时溢出
        //（debug panic、release 回绕；dur ≥ 2^63 时 `as i64` 变负，i64::MIN/-1 两种构建
        // 都 panic）。商 < |Δ|，结果落在 from..to 之间，clamp 只是防御。
        let d = self.to as i128 - self.from as i128;
        let v = self.from as i128 + d * t as i128 / self.dur_ns as i128;
        v.clamp(i32::MIN as i128, i32::MAX as i128) as i32
    }
}

impl MotionSink for LinearTween {
    fn active(&self) -> bool {
        !self.done
    }
    fn next_change_ns(&self, _now_ns: u64) -> Option<u64> {
        if self.done { None } else { Some(self.start_ns.saturating_add(self.dur_ns)) }
    }
    fn apply(&mut self, target: &mut dyn MotionTarget, now_ns: u64) {
        let v = self.value_at(now_ns);
        if self.axis_x {
            target.set_offset(self.node, v, self.other_axis);
        } else {
            target.set_offset(self.node, self.other_axis, v);
        }
        if now_ns >= self.start_ns.saturating_add(self.dur_ns) {
            self.done = true;
        }
    }
    fn finish(&mut self) {
        self.done = true;
    }
}

// ── G3 刀 2c：HingeSink——铰链角度 tween → 带高 → 面板 b 的 y 偏移 ──────────────
//
// 传感器角度是离散的（1° 一跳、几十 ms 一报）。直接按每跳重布局会抖：角度 89→90→91
// 让带高跳三次。HingeSink 把角度当 tween 目标——宿主每次收到新角度就 `retarget`，
// sink 在 `apply` 里按时间平滑到目标角度，再把"角度 → 带高"投影成 `set_offset(b, 0, h)`。
//
// `next_change_ns` 只在**下一个像素边界**返回 Some——带高 floor 到整数像素没变就返
// None（"has_visible_change 只在跨边界时 true"——刀 2c 规格）。角度变了但带高没跨像素
// = 不唤醒帧。
//
// 角度 → 带高 的公式与 `DisplayTopology::hinge_band` 同源（Half 态线性插值）；
// Open/Closed 两态带高是常数（0 / 面板 a 高），sink 只在 Half 态有像素变化。

/// 铰链角度 tween。`panel_b` 是被推的面板节点；`a_h` 是面板 a 的高（带高插值的基数）。
pub struct HingeSink {
    pub panel_b: NodeId,
    /// 面板 a 高——带高 = a_h × (165 − angle) / 150（Half 态；0 = 合上、180 = 展开）。
    pub a_h: i32,
    pub from_angle: u16,
    pub to_angle: u16,
    pub start_ns: u64,
    pub dur_ns: u64,
    /// 面板 b 的 x 偏移（通常 0）——`set_offset` 要两轴一起给。
    pub bx: i32,
    /// 基线带高——`set_offset(b, 0, band_h − base_h)`。双面板模式（`set_topology_dual`）
    /// 下 Col 里的 spacer 已占**初始**带高，b 的 layout y 已含它——offset 只推**差值**；
    /// 单面板模式（b 不在树里、或 spacer 高 0）base_h = 0，offset = 绝对带高。
    pub base_h: i32,
    done: bool,
}

impl HingeSink {
    pub fn new(panel_b: NodeId, a_h: i32, from_angle: u16, to_angle: u16, start_ns: u64, dur_ns: u64) -> Self {
        let (from_angle, to_angle) = (from_angle.min(180), to_angle.min(180));
        // 零时长也要提交一次目标；构造时即 done 会永远丢掉这次写回。
        HingeSink { panel_b, a_h: a_h.max(0), from_angle, to_angle, start_ns, dur_ns, bx: 0, base_h: 0, done: from_angle == to_angle }
    }

    /// 双面板模式：spacer 已占 `base_h`——offset 推差值。
    pub fn with_base_h(mut self, base_h: i32) -> Self {
        self.base_h = base_h;
        self
    }

    /// 宿主收到新角度：从**当前插值角度**续到新目标，不跳。
    pub fn retarget(&mut self, to_angle: u16, now_ns: u64) {
        let to_angle = to_angle.min(180);
        if self.to_angle == to_angle && now_ns < self.start_ns.saturating_add(self.dur_ns) { return; }
        self.from_angle = self.angle_at(now_ns);
        self.to_angle = to_angle;
        self.start_ns = now_ns;
        self.done = self.from_angle == self.to_angle;
    }

    /// 把**当前动画角**打成 `OP_WM_HINGE` 请求体（9B 含 opcode）：带的 x/y/w 来自拓扑的 `band`
    /// （sink 只管角度），角度取 `angle_at(now_ns)`——合成器每帧把这个发给 WM，窗口摆放就跟上动画。
    pub fn wm_hinge_req(&self, band: &crate::sdk::Hinge, now_ns: u64) -> Option<[u8; 9]> {
        let mut out = [0u8; 9];
        let h = crate::sdk::Hinge { angle_deg: self.angle_at(now_ns), ..*band };
        let n = berry_guiproto::encode_wm_hinge_req(&mut out, &h)?;
        (n == out.len()).then_some(out)
    }

    /// 先量化到整度，再投影到像素；饱和时间轴的末点也精确抵达目标。
    pub fn angle_at(&self, now_ns: u64) -> u16 {
        if now_ns < self.start_ns { return self.from_angle; }
        if now_ns >= self.start_ns.saturating_add(self.dur_ns) { return self.to_angle; }
        let delta = i128::from(self.to_angle) - i128::from(self.from_angle);
        let elapsed = i128::from(now_ns - self.start_ns);
        (i128::from(self.from_angle) + delta * elapsed / i128::from(self.dur_ns)) as u16
    }

    /// 角度 → 带高（与 `DisplayTopology::hinge_band` 同源——Half 态线性，Open 0，Closed = a_h；
    /// 0 = 合上、180 = 展开）。
    pub fn band_h_for(angle: u16, a_h: i32) -> i32 {
        use crate::display_area::{FOLD_CLOSED_MAX_DEG, FOLD_OPEN_MIN_DEG};
        if angle >= FOLD_OPEN_MIN_DEG {
            return 0;
        }
        if angle <= FOLD_CLOSED_MAX_DEG {
            return a_h;
        }
        let span = i64::from(FOLD_OPEN_MIN_DEG - FOLD_CLOSED_MAX_DEG);
        crate::damage::i64_to_i32_sat((i64::from(a_h) * i64::from(FOLD_OPEN_MIN_DEG - angle)) / span)
    }

    fn band_at(&self, now_ns: u64) -> i32 {
        Self::band_h_for(self.angle_at(now_ns), self.a_h)
    }

    /// 先在单调的角度序列上找第一个不同像素（0..180 至多八次比较），再向上
    /// 取整映射到绝对时刻。仅按两端带高连线会在整度间隙和开合平台上反复空醒。
    pub fn next_pixel_change(&self, now_ns: u64) -> Option<u64> {
        let end = self.start_ns.saturating_add(self.dur_ns);
        if self.done || now_ns >= end { return None; }
        let angle = self.angle_at(now_ns);
        let height = Self::band_h_for(angle, self.a_h);
        if height == Self::band_h_for(self.to_angle, self.a_h) { return None; }
        let distance = self.from_angle.abs_diff(self.to_angle);
        let mut lo = self.from_angle.abs_diff(angle) + 1;
        let mut hi = distance;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let a = if self.to_angle > self.from_angle { self.from_angle + mid } else { self.from_angle - mid };
            if Self::band_h_for(a, self.a_h) == height { lo = mid + 1; } else { hi = mid; }
        }
        let dt = (u128::from(lo) * u128::from(self.dur_ns)).div_ceil(u128::from(distance));
        Some(self.start_ns.saturating_add(dt as u64))
    }
}

impl MotionSink for HingeSink {
    fn active(&self) -> bool {
        !self.done
    }

    fn next_change_ns(&self, now_ns: u64) -> Option<u64> {
        // 无像素变化时只预约收尾，避免按每次 vsync 空醒，也不漏掉 WM 终点角。
        let end = self.start_ns.saturating_add(self.dur_ns);
        self.next_pixel_change(now_ns).or_else(|| (!self.done && end > now_ns).then_some(end))
    }

    fn apply(&mut self, target: &mut dyn MotionTarget, now_ns: u64) {
        // spacer 已占 base_h。展开时必须允许负偏移，否则面板永远回不到接缝。
        let h = self.band_at(now_ns).saturating_sub(self.base_h);
        target.set_offset(self.panel_b, self.bx, h);
        if now_ns >= self.start_ns.saturating_add(self.dur_ns) {
            self.done = true;
        }
    }

    fn wm_hinge_req(&self, band: &crate::sdk::Hinge, now_ns: u64) -> Option<[u8; 9]> {
        if !self.active() {
            return None;
        }
        HingeSink::wm_hinge_req(self, band, now_ns)
    }

    fn retarget_hinge(&mut self, angle_deg: u16, now_ns: u64) -> bool {
        if self.to_angle == angle_deg.min(180) { return false; }
        self.retarget(angle_deg, now_ns);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 极端时长/时戳不得 panic：dur=u64::MAX、t=2^63、i32 极距——旧 i64 乘法 `d * t`
    /// 溢出（debug panic / release 回绕）；dur ≥ 2^63 时 `as i64` 变负，i64::MIN / -1
    /// 两种构建都 panic。正常路径数值不变。
    #[test]
    fn linear_tween_survives_extreme_duration_and_timestamps() {
        let n = NodeId(1);
        let tw = LinearTween::new(n, true, i32::MIN, i32::MAX, 0, u64::MAX);
        assert_eq!(tw.value_at(0), i32::MIN, "at start → from");
        let v = tw.value_at(1 << 63);
        assert!(v > i32::MIN && v < i32::MAX, "half-way between the extremes, got {v}");
        assert_eq!(LinearTween::new(n, true, 0, 100, 5, 10).value_at(10), 50, "midpoint unchanged");
        assert_eq!(LinearTween::new(n, true, 100, 0, 0, 1 << 63).value_at(1 << 62), 50, "half of a 2^63 duration");
        assert_eq!(LinearTween::new(n, true, 0, 100, 5, 10).value_at(15), 100, "past end → to");
    }

    // —— MotionBudget ——
    #[test]
    fn budget_duration_scales_and_folds() {
        let p = MotionPolicy { enabled: true, reduce_motion: false, duration_permille: 500, max_active: 2 };
        let b = budget_for(p, None, None, &Limits::new(), 0);
        assert_eq!(b.duration(1_000_000), 500_000, "无 plan 无帽——纯 permille 折算");
        assert_eq!(b.duration(u64::MAX), u64::MAX / 2, "500‰ 折半——u128 中间量不失真");
        let p1000 = MotionPolicy { duration_permille: 1000, ..p };
        assert_eq!(budget_for(p1000, None, None, &Limits::new(), 0).duration(u64::MAX), u64::MAX, "1000‰ 原样");
        let p = MotionPolicy { enabled: true, reduce_motion: true, duration_permille: 500, max_active: 2 };
        let b = budget_for(p, None, None, &Limits::new(), 0);
        assert_eq!(b.duration(1_000_000), 0, "Reduce Motion → !enabled → 折叠");
        assert!(!b.springs && !b.enabled);
    }

    #[test]
    fn limits_monotonic_and_hysteresis() {
        let p = MotionPolicy { enabled: true, reduce_motion: false, duration_permille: 1000, max_active: 4 };
        let mut l = Limits::new();
        assert!(l.newer(0), "无呈现记录 = 新");
        assert_eq!(budget_for(p, None, None, &l, 0).fps_cap, 0, "无 plan/ceiling/vsync = 不限");
        // 三次 PRESENTED late → degraded
        for t in [100u64, 200, 300] {
            l.presented(t, t - 10, true);
        }
        assert!(l.degraded(), "3 连 late 降级");
        let b = budget_for(p, None, None, &l, 0);
        assert_eq!(b.fps_cap, 60, "降级钉 60");
        assert!(!b.springs && !b.blur, "降级收 springs/blur");
        // 单调防线：stale 回执丢弃
        l.presented(250, 240, true);
        assert_eq!(l.dbg_lp(), Some(300), "stale 不倒退 last");
        assert!(l.degraded(), "stale 不改状态");
        // 八次准点恢复（七次不够）
        for i in 0..7 {
            l.presented(400 + i as u64 * 100, 0, false);
        }
        assert!(l.degraded(), "7 次准点仍降级（滞回）");
        l.presented(1200, 0, false);
        assert!(!l.degraded(), "8 次准点恢复");
        assert_eq!(budget_for(p, None, None, &l, 0).fps_cap, 0);
    }

    // —— LinearTween ——
    #[test]
    fn linear_tween_value_at() {
        let t = LinearTween::new(NodeId(1), true, 0, 100, 1_000, 100);
        assert_eq!(t.value_at(0), 0);
        assert_eq!(t.value_at(1_000), 0);
        assert_eq!(t.value_at(1_050), 50);
        assert_eq!(t.value_at(1_100), 100);
        assert_eq!(t.value_at(9_999), 100);
    }

    #[test]
    fn linear_tween_descending_and_negative() {
        let t = LinearTween::new(NodeId(1), true, 100, -100, 0, 4);
        assert_eq!(t.value_at(1), 50);
        assert_eq!(t.value_at(2), 0);
        assert_eq!(t.value_at(3), -50);
        assert_eq!(t.value_at(4), -100);
    }

    #[test]
    fn linear_tween_zero_duration_is_done() {
        let t = LinearTween::new(NodeId(1), false, 5, 9, 10, 0);
        assert!(!t.active());
        assert_eq!(t.next_change_ns(0), None);
    }

    struct Recorder {
        offsets: Vec<(NodeId, i32, i32)>,
        now: u64,
    }
    impl MotionTarget for Recorder {
        fn set_offset(&mut self, node: NodeId, ox: i32, oy: i32) {
            self.offsets.push((node, ox, oy));
        }
        fn set_opacity(&mut self, _node: NodeId, _alpha: u8) {}
        fn now_ns(&self) -> u64 {
            self.now
        }
    }

    #[test]
    fn sink_next_change_and_active_lifecycle() {
        let mut t = LinearTween::new(NodeId(7), true, 0, 10, 100, 50);
        assert!(t.active());
        assert_eq!(t.next_change_ns(0), Some(150));
        let mut r = Recorder { offsets: vec![], now: 125 };
        t.apply(&mut r, 125);
        assert!(t.active());
        assert_eq!(r.offsets.last(), Some(&(NodeId(7), 5, 0)));
        r.now = 150;
        t.apply(&mut r, 150);
        assert!(!t.active());
        assert_eq!(t.next_change_ns(0), None);
        assert_eq!(r.offsets.last(), Some(&(NodeId(7), 10, 0)));
    }
}
