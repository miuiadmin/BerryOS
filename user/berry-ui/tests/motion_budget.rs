//! 从设备投影、真实节点、实际绘制和呈现回执验证动效预算，不读引擎私有表。
use berry_gfx::caps::{Device, TierRenderPlan};
use berry_gfx::cmd::{Color, CommandEncoder};
use berry_gfx::tier::{
    GpuTier, HardwareCaps, PowerTier, RuntimePressure, ShellKind, POWER_MODE_AOD,
    POWER_MODE_OFF, THERMAL_CRITICAL, THERMAL_SEVERE,
};
use berry_guiproto::{FRAME_DISCARDED, FRAME_PRESENTED};
use berry_ui::anim::{Anim, AnimProp, Easing, SpringPreset, SpringProp};
use berry_ui::sdk::{MotionBudget, MotionPolicy, NodeId, Props, RectProps, Ui, UiError, ViewKind, ViewSpec};
use berry_ui::ANIM_MAX;

/// `MotionPolicy` 的 0 值契约：`duration_permille=0` / `max_active=0` 是**非法值**，`normalized`
/// 钳到 1（不把 0 当"零时长 / 全禁"——那是 `enabled=false` 的职责）；上限分别 2000‰ / MOTION_MAX。
#[test]
fn motion_policy_zero_values_clamp_to_one_not_disable() {
    let p = MotionPolicy { enabled: true, reduce_motion: false, duration_permille: 0, max_active: 0 };
    let n = p.normalized();
    assert_eq!((n.duration_permille, n.max_active), (1, 1), "0 → 1（不是直切 / 全禁）");
    assert!(n.enabled, "enabled 不被 normalized 改写");
    let over = MotionPolicy { duration_permille: 5000, max_active: 255, ..p }.normalized();
    assert_eq!((over.duration_permille, over.max_active), (2000, ANIM_MAX as u8 * 2), "上限钳");
    let ok = MotionPolicy { duration_permille: 1000, max_active: 4, ..p }.normalized();
    assert_eq!((ok.duration_permille, ok.max_active), (1000, 4), "合法值零漂");
    // 真正的"全禁"是 enabled=false：预算 enabled=false，动画入表即完成态。
    let off = MotionPolicy { enabled: false, ..p }.normalized();
    assert!(!off.enabled);
    let mut ui = Ui::<8>::new(100, 100);
    ui.set_motion_policy(off);
    assert!(!ui.motion_budget().enabled, "enabled=false → 预算关停");
}


fn plan(pressure: RuntimePressure) -> TierRenderPlan {
    let mut hw = HardwareCaps::zeroed();
    hw.has_display = true;
    hw.nr_cpus = 8;
    hw.max_cpu_capacity = 1024;
    hw.is_symmetric_domains = true;
    hw.ram_mib = 8192;
    hw.primary_width_vp = 1280;
    hw.power_kind = PowerTier::P0MainsServer;
    hw.panel_max_hz = 120;
    hw.gpu_kind = GpuTier::G4FlagshipGpu;
    hw.shell_kind = ShellKind::Desktop as u8;
    Device::new().tier_render_plan_for_window(&hw, 400, &pressure)
}

fn scene() -> (Ui<8>, NodeId) {
    let mut ui = Ui::new(400, 800);
    let root = ui.root();
    let spec = ViewSpec {
        kind: ViewKind::Rect,
        key: 1,
        props: Props::Rect(RectProps {
            w: Some(10), h: Some(10), radius: 0, bg: Color { r: 1, g: 2, b: 3 },
        }),
    };
    let id = ui.add(root, spec).unwrap();
    ui.set_vsync(8_333_333, 0);
    ui.layout();
    ui.drain_damage();
    (ui, id)
}

fn timeline(node: NodeId) -> Anim {
    Anim { node, prop: AnimProp::OffsetX, from: 0, to: 80, start_ns: 0, dur_ns: 100_000_000, easing: Easing::Linear }
}

fn spring(node: NodeId) -> SpringProp {
    SpringProp::new(node, AnimProp::OffsetY, 0, 100, 0, SpringPreset::Smooth)
}

#[test]
fn thermal_and_power_cut_inflight_motion_and_leave_no_wakeup() {
    let normal = RuntimePressure::nominal();
    for pressure in [
        RuntimePressure { thermal_level: THERMAL_CRITICAL, ..normal },
        RuntimePressure { power_mode: POWER_MODE_AOD, ..normal },
        RuntimePressure { power_mode: POWER_MODE_OFF, ..normal },
        RuntimePressure { reduce_motion: true, ..normal },
    ] {
        let (mut ui, id) = scene();
        ui.set_render_plan(&plan(normal));
        let initial: MotionBudget = ui.motion_budget();
        assert!(initial.springs && initial.blur && initial.enabled);
        ui.anim_add(timeline(id)).unwrap();
        ui.spring_add(spring(id)).unwrap();
        ui.render_frame(1, &mut [], &mut CommandEncoder::new());
        ui.render_frame(16_000_001, &mut [], &mut CommandEncoder::new());
        assert!((1..80).contains(&ui.bounds(id).unwrap().x));
        assert!((1..100).contains(&ui.bounds(id).unwrap().y));
        let limit = plan(pressure);
        ui.set_render_plan(&limit);
        let out = ui.render_frame(17_000_000, &mut [], &mut CommandEncoder::new());
        assert!(out.drew && !ui.anim_active());
        let b = ui.bounds(id).unwrap();
        assert_eq!((b.x, b.y), (80, 100));
        let vote = ui.vote_hint();
        assert!(vote.min_hz <= vote.preferred_hz && vote.preferred_hz <= vote.max_hz);
        assert!(vote.max_hz <= limit.effects.target_fps_cap);
        assert!(u16::from(out.rate_hint_hz) <= limit.effects.target_fps_cap);
        assert_eq!(ui.vsync(), (8_333_333, 0));
        assert!(!ui.render_frame(18_000_000, &mut [], &mut CommandEncoder::new()).drew);
        assert_eq!(ui.next_wakeup(), None);
        ui.set_render_plan(&plan(normal));
        assert_eq!(ui.motion_budget(), initial);
        assert!(!ui.anim_active());
    }
}

#[test]
fn system_ceiling_intersects_without_overwriting_application_or_user_state() {
    use berry_gfx::tier::{motion_ceiling, POWER_MODE_DIM};
    use berry_ui::sdk::MotionCeiling;
    let (mut ui, id) = scene();
    let p = RuntimePressure::nominal();
    let sample = |p: RuntimePressure| {
        MotionCeiling::from_word(motion_ceiling(PowerTier::P2MobileBattery, &p).to_word())
    };
    ui.set_render_plan(&plan(p));
    ui.set_motion_policy(MotionPolicy { duration_permille: 1250, ..MotionPolicy::adaptive() });
    let healthy = ui.motion_budget();
    ui.set_system_motion_ceiling(sample(RuntimePressure { power_mode: POWER_MODE_DIM, ..p }));
    let dim = ui.motion_budget();
    assert!(dim.enabled && !dim.blur && !dim.springs);
    assert_eq!((dim.fps_cap, dim.max_active, dim.transition_cap_ns), (30, 8, 150_000_000));
    assert_eq!(ui.motion_interval_ns(), 1_000_000_000 / 30);
    ui.set_render_plan(&plan(p));
    assert_eq!(ui.motion_budget(), dim);
    ui.set_system_motion_ceiling(None);
    assert_eq!(ui.motion_budget(), healthy);
    ui.anim_add(timeline(id)).unwrap();
    ui.spring_add(spring(id)).unwrap();
    ui.render_frame(1, &mut [], &mut CommandEncoder::new());
    ui.set_system_motion_ceiling(sample(RuntimePressure { power_mode: POWER_MODE_OFF, ..p }));
    assert_eq!(ui.vote_hint().max_hz, 0);
    ui.render_frame(2, &mut [], &mut CommandEncoder::new());
    assert!(!ui.anim_active());
    let r = ui.bounds(id).unwrap();
    assert_eq!((r.x, r.y), (80, 100));
    ui.set_motion_policy(MotionPolicy { reduce_motion: true, ..ui.motion_policy() });
    ui.set_system_motion_ceiling(sample(p));
    assert!(!ui.motion_budget().enabled);
    assert_eq!(ui.motion_budget().duration_permille, 1250);
    assert_eq!(ui.vsync(), (8_333_333, 0));
}

#[test]
fn reduced_motion_keeps_both_full_tables_and_settles_delayed_targets() {
    let (mut ui, id) = scene();
    ui.set_motion_policy(MotionPolicy { reduce_motion: true, ..MotionPolicy::adaptive() });
    ui.set_render_plan(&plan(RuntimePressure::nominal()));
    for _ in 0..ANIM_MAX {
        ui.anim_add(Anim { start_ns: u64::MAX, ..timeline(id) }).unwrap();
        ui.spring_add(spring(id)).unwrap();
    }
    assert_eq!(ui.anim_add(timeline(id)), Err(UiError::AnimFull));
    assert_eq!(ui.spring_add(spring(id)), Err(UiError::AnimFull));
    ui.render_frame(1, &mut [], &mut CommandEncoder::new());
    let b = ui.bounds(id).unwrap();
    assert_eq!((b.x, b.y), (80, 100));
    assert!(!ui.anim_active());
}

#[test]
fn policy_intersects_device_ceiling_and_bounds_cross_table_admission() {
    let (mut ui, id) = scene();
    let p = RuntimePressure::nominal();
    ui.set_render_plan(&plan(RuntimePressure { reduce_transparency: true, ..p }));
    assert!(!ui.motion_budget().blur);
    ui.set_render_plan(&plan(RuntimePressure { thermal_level: THERMAL_SEVERE, ..p }));
    let b = ui.motion_budget();
    assert!(b.enabled && !b.springs && !b.blur);
    assert!(b.transition_ns(u64::MAX, 16_666_667) <= 150_000_000);
    ui.set_motion_policy(MotionPolicy { max_active: 1, ..MotionPolicy::adaptive() });
    ui.spring_add(spring(id)).unwrap();
    assert_eq!(ui.anim_add(timeline(id)), Err(UiError::AnimFull));
    ui.render_frame(0, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.bounds(id).unwrap().y, 100);
    ui.set_render_plan(&plan(p));
    assert_eq!(ui.motion_budget().max_active, 1);
    ui.anim_add(timeline(id)).unwrap();
}

#[test]
fn integer_plateaus_do_not_submit_identical_frames() {
    let (mut ui, id) = scene();
    ui.anim_add(Anim { to: 1, ..timeline(id) }).unwrap();
    ui.anim_add(Anim { prop: AnimProp::Width, from: 10, to: 10, ..timeline(id) }).unwrap();
    let mut draws = 0;
    for i in 0..=100 {
        draws += usize::from(ui.render_frame(i * 1_000_000, &mut [], &mut CommandEncoder::new()).drew);
    }
    assert_eq!(ui.bounds(id).unwrap().x, 1);
    assert!(!ui.anim_active());
    assert_eq!(draws, 1);
    ui.invalidate(id).unwrap();
    assert!(ui.render_frame(101_000_000, &mut [], &mut CommandEncoder::new()).drew);
}

#[test]
fn clipped_layout_waits_until_the_first_positive_pixel() {
    for easing in [Easing::Linear, Easing::QuadOut, Easing::CubicOut] {
        for to in [-3, 100] {
            let (mut ui, id) = scene();
            let dur_ns = 2_000_000_000;
            ui.anim_add(Anim { prop: AnimProp::Width, from: -100, to, easing, dur_ns, ..timeline(id) }).unwrap();
            ui.render_frame(0, &mut [], &mut CommandEncoder::new());
            assert_eq!(ui.bounds(id).unwrap().w, 0);
            let due = ui.next_wakeup().unwrap();
            assert!(due > 100_000_000, "{easing:?} to={to} got {due}");
            if to < 0 { assert_eq!(due, dur_ns); }
            if to > 0 && easing == Easing::Linear { assert_eq!(due, 1_010_000_000); }
            assert!(ui.can_defer_motion_frame(due - 1));
            assert!(!ui.render_frame(due - 1, &mut [], &mut CommandEncoder::new()).drew);
            ui.render_frame(due, &mut [], &mut CommandEncoder::new());
            assert_eq!(ui.bounds(id).unwrap().w, i32::from(to > 0));
            assert_eq!(ui.anim_active(), to > 0);
        }
    }
}

#[test]
fn eased_plateaus_wake_on_the_exact_first_new_pixel() {
    for easing in [Easing::QuadOut, Easing::CubicOut] {
        for to in [3, -3, 1, -1, 17, -17] {
            let (mut ui, id) = scene();
            let dur_ns = 2_000_000_003;
            ui.anim_add(Anim { to, easing, dur_ns, ..timeline(id) }).unwrap();
            let now = 1_700_000_000;
            ui.render_frame(now, &mut [], &mut CommandEncoder::new());
            let current = ui.bounds(id).unwrap().x;
            let due = ui.next_wakeup().unwrap();
            assert!(due > now + 16_666_666 && due <= dur_ns, "{easing:?} {to} {due}");
            ui.render_frame(due - 1, &mut [], &mut CommandEncoder::new());
            assert_eq!(ui.bounds(id).unwrap().x, current);
            ui.render_frame(due, &mut [], &mut CommandEncoder::new());
            if due != dur_ns { assert_ne!(ui.bounds(id).unwrap().x, current); }
            ui.render_frame(dur_ns, &mut [], &mut CommandEncoder::new());
            assert_eq!(ui.bounds(id).unwrap().x, to);
            assert!(!ui.anim_active());
        }
    }
}

#[test]
fn quiet_motion_waits_for_the_first_changed_pixel_not_each_vsync() {
    for (to, easing, due) in [(3, Easing::Linear, 333_333_334), (-3, Easing::Linear, 333_333_334),
                              (4, Easing::StepEnd, 1_000_000_000), (0, Easing::Linear, 1_000_000_000)] {
        let (mut ui, id) = scene();
        ui.anim_add(Anim { to, easing, dur_ns: 1_000_000_000, ..timeline(id) }).unwrap();
        ui.render_frame(0, &mut [], &mut CommandEncoder::new());
        assert_eq!(ui.next_wakeup(), Some(due));
        assert!(ui.can_defer_motion_frame(due - 1));
        assert!(!ui.can_defer_motion_frame(due));
        assert_eq!(ui.vote_hint().preferred_hz, 0);
        ui.render_frame(due, &mut [], &mut CommandEncoder::new());
        assert_eq!(ui.bounds(id).unwrap().x, if due == 1_000_000_000 { to } else { to.signum() });
        ui.render_frame(1_000_000_000, &mut [], &mut CommandEncoder::new());
        assert!(!ui.anim_active());
        assert_eq!(ui.bounds(id).unwrap().x, to);
    }
    let (mut ui, id) = scene();
    ui.anim_add(Anim { to: -1, dur_ns: u64::MAX, ..timeline(id) }).unwrap();
    ui.render_frame(1, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.next_wakeup(), Some(u64::MAX));
    ui.spring_add(spring(id)).unwrap();
    assert!(ui.next_wakeup().unwrap() <= 8_333_333);
    ui.wake(2);
    assert!(!ui.can_defer_motion_frame(2));
}

#[test]
fn delayed_timeline_sleeps_until_start_and_preserves_input_and_emergency() {
    let (mut ui, id) = scene();
    let start = 5_000_000_000;
    ui.anim_add(Anim { start_ns: start, ..timeline(id) }).unwrap();
    ui.render_frame(0, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.next_wakeup(), Some(start));
    assert_eq!(ui.vote_hint().preferred_hz, 0);
    for time in [1, 8_333_333, 100_000_000, start-1] { assert!(ui.can_defer_motion_frame(time)); }
    assert!(!ui.can_defer_motion_frame(start));
    ui.wake(12_000_000);
    assert!(!ui.can_defer_motion_frame(12_000_000));
    assert!(ui.next_wakeup().unwrap() < start);
    ui.render_frame(16_666_666, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.next_wakeup(), Some(start));
    ui.render_frame(start, &mut [], &mut CommandEncoder::new());
    assert!(ui.vote_hint().preferred_hz > 0);
    ui.anim_add(Anim { start_ns: start + 5_000_000_000, ..timeline(id) }).unwrap();
    ui.render_frame(start + 100_000_000, &mut [], &mut CommandEncoder::new());
    ui.set_motion_policy(MotionPolicy { reduce_motion: true, ..MotionPolicy::adaptive() });
    assert_eq!(ui.next_wakeup(), Some(start + 100_000_000));
    ui.render_frame(start + 100_000_000, &mut [], &mut CommandEncoder::new());
    assert!(!ui.anim_active());
}

#[test]
fn out_of_order_timestamps_do_not_rewind_or_double_integrate() {
    let (mut ui, id) = scene();
    ui.anim_add(timeline(id)).unwrap();
    ui.spring_add(spring(id)).unwrap();
    let mut reference = spring(id);
    let mut noisy = spring(id);
    for t in [0, 25_000_000, 50_000_000] {
        reference.step(t);
        noisy.step_monotonic(t);
        ui.render_frame(t, &mut [], &mut CommandEncoder::new());
    }
    let pos = ui.bounds(id).unwrap();
    let wake = ui.next_wakeup();
    for t in [30_000_000, 40_000_000, 50_000_000] {
        noisy.step_monotonic(t);
        ui.render_frame(t, &mut [], &mut CommandEncoder::new());
        assert_eq!(ui.bounds(id).unwrap(), pos);
        assert_eq!(ui.next_wakeup(), wake);
    }
    assert_eq!(noisy.step_monotonic(65_000_000), reference.step(65_000_000));
    assert_eq!(noisy.vel_px_s(), reference.vel_px_s());
    ui.render_frame(65_000_000, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.bounds(id).unwrap().y, reference.value());
}

#[test]
fn no_intermediate_paint_cannot_undo_a_spring_cut() {
    use berry_gfx::tier::{EffectsTier, MotionCeiling};
    for source in 0..3 {
        let (mut ui, id) = scene();
        ui.spring_add(spring(id)).unwrap();
        ui.render_frame(7, &mut [], &mut CommandEncoder::new());
        match source {
            0 => {
                ui.set_system_motion_ceiling(Some(MotionCeiling { tier: EffectsTier::E2SimpleFadeSlide, fps_cap: 30, blur: false }));
                ui.set_system_motion_ceiling(None);
            }
            1 => {
                let old = ui.set_motion_policy(MotionPolicy { reduce_motion: true, ..ui.motion_policy() });
                ui.set_motion_policy(old);
            }
            _ => {
                ui.set_render_plan(&plan(RuntimePressure { thermal_level: THERMAL_CRITICAL, ..RuntimePressure::nominal() }));
                ui.set_render_plan(&plan(RuntimePressure::nominal()));
            }
        }
        assert_eq!(ui.next_wakeup(), Some(7));
        ui.render_frame(7, &mut [], &mut CommandEncoder::new());
        assert_eq!(ui.bounds(id).unwrap().y, 100);
        assert!(!ui.anim_active());
        // 旧的降级只跟随旧条目，不能永久关闭后来新建的动画。
        ui.spring_add(spring(id)).unwrap();
        ui.render_frame(8, &mut [], &mut CommandEncoder::new());
        assert!(ui.anim_active());
    }
}

#[test]
fn slow_spring_defers_until_a_real_pixel_or_settlement() {
    for preset in [SpringPreset::Smooth, SpringPreset::Bouncy] {
        for target in [-2, 1, 3] {
            let (mut ui, id) = scene();
            let sp = SpringProp::new(id, AnimProp::OffsetY, 0, target, 0, preset);
            ui.spring_add(sp).unwrap();
            ui.render_frame(0, &mut [], &mut CommandEncoder::new());
            let due = ui.next_wakeup().unwrap();
            assert!(due > 16_666_666, "idle spring polling: {due}");
            let mut reference = sp;
            reference.step_monotonic(0);
            for at in (0..due).step_by(100_000) {
                assert_eq!(reference.step_monotonic(at), 0);
                assert!(!reference.done());
            }
            assert_eq!(reference.step_monotonic(due - 1), 0);
            assert_eq!(ui.vote_hint().preferred_hz, 0);
            assert!(ui.can_defer_motion_frame(due-1));
            assert!(!ui.can_defer_motion_frame(due));
            ui.render_frame(due, &mut [], &mut CommandEncoder::new());
            assert_eq!(ui.bounds(id).unwrap().y, reference.step_monotonic(due));
            assert_ne!(ui.bounds(id).unwrap().y, 0);
            ui.wake(due + 1);
            assert!(!ui.can_defer_motion_frame(due + 1));
        }
    }
}

#[test]
fn spring_prediction_matches_dense_frames_after_fractional_scaled_steps() {
    for preset in [SpringPreset::Smooth, SpringPreset::Bouncy] {
        for scale in [750, 1333, 2000] {
            let make = || {
                let (mut ui, id) = scene();
                ui.set_motion_policy(MotionPolicy { duration_permille: scale, ..MotionPolicy::adaptive() });
                ui.spring_add(SpringProp::new(id, AnimProp::OffsetY, 0, -7, 0, preset)).unwrap();
                ui.render_frame(0, &mut [], &mut CommandEncoder::new());
                (ui, id)
            };
            let (mut sparse, a) = make();
            let (mut dense, b) = make();
            let mut now = 7_123_457;
            let mut skips = 0;
            for _ in 0..160 {
                sparse.render_frame(now, &mut [], &mut CommandEncoder::new());
                dense.render_frame(now, &mut [], &mut CommandEncoder::new());
                let rect = sparse.bounds(a).unwrap();
                assert_eq!(rect, dense.bounds(b).unwrap());
                assert_eq!(sparse.anim_active(), dense.anim_active());
                if !sparse.anim_active() { break; }
                let due = sparse.next_wakeup().unwrap();
                assert!(due > now);
                if due-now > 16_666_666 {
                    skips += 1;
                    for at in ((now+1)..due).step_by(1_000_000).chain(core::iter::once(due-1)) {
                        dense.render_frame(at, &mut [], &mut CommandEncoder::new());
                        assert_eq!(dense.bounds(b).unwrap(), rect, "missed pixel at {at}, due={due}");
                        assert!(dense.anim_active());
                    }
                }
                now = due;
            }
            assert!(skips > 0 && !sparse.anim_active());
        }
    }
}

#[test]
fn engine_spring_honors_a_tightened_cap_across_budget_release() {
    use berry_gfx::tier::{EffectsTier, MotionCeiling};
    let (mut ui, id) = scene();
    ui.set_motion_policy(MotionPolicy { duration_permille: 2000, ..MotionPolicy::adaptive() });
    ui.spring_add(spring(id)).unwrap();
    ui.render_frame(0, &mut [], &mut CommandEncoder::new());
    ui.set_system_motion_ceiling(Some(MotionCeiling { tier: EffectsTier::E3SpringFluid, fps_cap: 30, blur: false }));
    let end = ui.motion_budget().transition_cap_ns;
    assert_eq!(end, 380_000_000);
    ui.render_frame(end - 5_000_000, &mut [], &mut CommandEncoder::new());
    assert!(ui.anim_active());
    assert_eq!(ui.next_wakeup(), Some(end), "frame cap must not skip the endpoint");
    ui.set_system_motion_ceiling(None);
    assert_eq!(ui.next_wakeup(), Some(end));
    assert!(!ui.can_defer_motion_frame(end));
    ui.render_frame(end, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.bounds(id).unwrap().y, 100);
    assert!(!ui.anim_active());
}

#[test]
fn current_motion_reclaims_stale_budget_before_first_sample() {
    let (mut ui, old) = scene();
    ui.remove(old).unwrap();
    let root = ui.root();
    ui.set_motion_policy(MotionPolicy { max_active: 1, ..ui.motion_policy() });
    ui.anim_add(Anim { start_ns: u64::MAX, ..timeline(old) }).unwrap();
    assert_eq!(ui.spring_add(spring(root)), Ok(()));
    assert_eq!(ui.anim_add(timeline(root)), Err(UiError::AnimFull));
    ui.anim_clear();
    ui.spring_add(spring(old)).unwrap();
    assert_eq!(ui.anim_add(timeline(root)), Ok(()));
    assert_eq!(ui.spring_add(spring(root)), Err(UiError::AnimFull));
}

#[test]
fn late_motion_for_retired_generation_releases_every_slot_on_first_frame() {
    let (mut ui, old) = scene();
    ui.remove(old).unwrap();
    let root = ui.root();
    let fresh = ui.add(root, ViewSpec { kind: ViewKind::Rect, key: 9,
        props: Props::Rect(RectProps { w: Some(12), h: Some(12), radius: 0, bg: Color { r: 4, g: 5, b: 6 } })
    }).unwrap();
    ui.layout();
    ui.drain_damage();
    for _ in 0..ANIM_MAX {
        ui.anim_add(Anim { start_ns: u64::MAX, ..timeline(old) }).unwrap();
        ui.spring_add(spring(old)).unwrap();
    }
    assert!(ui.anim_active());
    assert!(!ui.render_frame(0, &mut [], &mut CommandEncoder::new()).drew);
    assert!(!ui.anim_active(), "stale tracks must not keep the pump alive");
    assert_eq!(ui.next_wakeup(), None);
    assert_eq!(ui.bounds(fresh).unwrap().y, 0);
    ui.spring_add(spring(fresh)).unwrap();
    ui.render_frame(1, &mut [], &mut CommandEncoder::new());
    ui.render_frame(33_000_001, &mut [], &mut CommandEncoder::new());
    assert!(ui.bounds(fresh).unwrap().y > 0);
}

#[test]
fn spring_and_timeline_share_duration_scale() {
    let (mut ui, id) = scene();
    ui.set_motion_policy(MotionPolicy { duration_permille: 500, ..MotionPolicy::adaptive() });
    ui.anim_add(timeline(id)).unwrap();
    ui.spring_add(spring(id)).unwrap();
    let mut reference = spring(id);
    reference.step(0);
    ui.render_frame(0, &mut [], &mut CommandEncoder::new());
    ui.render_frame(25_000_000, &mut [], &mut CommandEncoder::new());
    let b = ui.bounds(id).unwrap();
    assert_eq!((b.x, b.y), (40, reference.step(50_000_000)));
}

#[test]
fn sampled_motion_moves_past_the_edge_but_explicit_wakes_keep_it() {
    let (mut ui, id) = scene();
    let p = 10_000_000;
    ui.set_vsync(p, 0);
    ui.set_motion_policy(MotionPolicy { duration_permille: 2000, ..MotionPolicy::adaptive() });
    ui.anim_add(Anim { start_ns: p, dur_ns: 12_000_000, ..timeline(id) }).unwrap();
    ui.wake(p);
    assert_eq!(ui.next_wakeup(), Some(p));
    ui.render_frame(p, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.next_wakeup(), Some(2 * p), "已采样的拍沿不能反复触发");
    ui.set_render_plan(&plan(RuntimePressure { thermal_level: THERMAL_SEVERE, ..RuntimePressure::nominal() }));
    assert!(ui.motion_budget().fps_cap < 100);
    ui.wake(2 * p);
    assert_eq!(ui.next_wakeup(), Some(2 * p), "限帧不能吃掉输入起振帧");
    ui.render_frame(2 * p, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.next_wakeup(), Some(34_000_000), "慢放时不能用原始截止");
    ui.render_frame(34_000_000, &mut [], &mut CommandEncoder::new());
    assert!(!ui.anim_active());
    assert_eq!(ui.bounds(id).unwrap().x, 80);
}

#[test]
fn skipped_frames_and_zero_expected_time_do_not_let_the_panel_clock_regress() {
    let (mut ui, id) = scene();
    ui.invalidate(id).unwrap();
    let out = ui.render_frame(0, &mut [], &mut CommandEncoder::new());
    assert!(out.drew && out.expected_present_ns == 0);
    ui.note_submitted();
    ui.invalidate(id).unwrap();
    ui.render_frame(1, &mut [], &mut CommandEncoder::new());
    ui.note_submitted();
    ui.note_frame_timing(0, 40_000_000, 10_000_000, FRAME_PRESENTED, 1);
    ui.note_frame_timing(1, 35_000_000, 50_000_000, FRAME_PRESENTED, 2);
    assert_eq!(ui.vsync().0, 10_000_000);
    assert!(!ui.render_frame(50_000_000, &mut [], &mut CommandEncoder::new()).drew);
    ui.note_submitted();
    ui.note_frame_timing(2, 60_000_000, 30_000_000, FRAME_PRESENTED, 2);
    assert_eq!(ui.vsync().0, 10_000_000);
}

#[test]
fn stale_compositor_receipts_cannot_retime_or_degrade_motion() {
    let (mut ui, id) = scene();
    ui.set_motion_feedback(true);
    let submit = |ui: &mut Ui<8>, at| {
        ui.invalidate(id).unwrap();
        assert!(ui.render_frame(at, &mut [], &mut CommandEncoder::new()).drew);
        ui.note_submitted();
        ui.note_submitted(); // 缺陷调用方重复记账不占掉第二个序号
    };
    submit(&mut ui, 1);
    submit(&mut ui, 10_000_001);
    ui.note_frame_timing(1, 65_000_000, 16_666_667, FRAME_PRESENTED, 1);
    ui.note_frame_timing(0, 60_000_000, 100_000_000, FRAME_PRESENTED, 2);
    ui.note_frame_timing(1, 70_000_000, 100_000_000, FRAME_PRESENTED, 2);
    ui.note_frame_timing(77, 90_000_000, 100_000_000, FRAME_PRESENTED, 2);
    assert_eq!(ui.vsync().0, 16_666_667);
    submit(&mut ui, 35_000_000);
    ui.note_frame_timing(2, 65_000_000, 1, FRAME_PRESENTED, 2);
    submit(&mut ui, 70_000_000);
    ui.note_frame_timing(3, 120_000_000, 1, FRAME_DISCARDED, 2);
    assert_eq!(ui.vsync().0, 16_666_667);
    submit(&mut ui, 130_000_000);
    ui.note_frame_timing(4, 160_000_000, 16_666_667, FRAME_PRESENTED, 2);
    assert!(ui.motion_budget().springs); // 只有两张有效迟到帧
    assert_eq!(ui.motion_interval_ns(), 16_666_667);
    ui.invalidate(id).unwrap();
    let out = ui.render_frame(170_000_000, &mut [], &mut CommandEncoder::new());
    assert_eq!(out.rate_hint_hz, 60);
}

#[test]
fn constrained_timer_slows_automatic_motion_but_keeps_the_terminal_frame() {
    let (mut ui, id) = scene();
    ui.set_motion_feedback(true);
    for seq in 0..3 {
        ui.invalidate(id).unwrap();
        let out = ui.render_frame((seq as u64 + 1) * 50_000_000, &mut [], &mut CommandEncoder::new());
        ui.note_submitted();
        ui.note_presented(seq, out.expected_present_ns + 20_000_000, FRAME_PRESENTED, 2);
    }
    assert_eq!(ui.motion_budget().fps_cap, 60);
    let start = 200_000_000u64;
    ui.anim_add(Anim { start_ns: start, dur_ns: 20_000_000, ..timeline(id) }).unwrap();
    ui.render_frame(start, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.next_wakeup(), Some(start + 16_666_666));
    ui.render_frame(start + 16_666_666, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.next_wakeup(), Some(start + 20_000_000));
    ui.set_motion_policy(MotionPolicy { reduce_motion: true, ..MotionPolicy::adaptive() });
    assert_eq!(ui.motion_budget().max_active as usize, 2 * ANIM_MAX);
    assert_eq!(ui.next_wakeup(), Some(start + 16_666_666));
    ui.render_frame(start + 16_666_666, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.bounds(id).unwrap().x, 80);
    assert!(!ui.anim_active());
}

#[test]
fn feedback_requires_real_receipts_and_recovers_with_hysteresis() {
    let (mut ui, id) = scene();
    ui.set_motion_feedback(true);
    let initial = ui.motion_budget();
    let present = |ui: &mut Ui<8>, status, late| {
        let seq = ui.telemetry().frames() as u32;
        ui.invalidate(id).unwrap();
        let out = ui.render_frame((u64::from(seq) + 1) * 40_000_000, &mut [], &mut CommandEncoder::new());
        assert!(out.drew);
        ui.note_submitted();
        let actual = out.expected_present_ns + if late { 15_000_000 } else { 0 };
        ui.note_presented(seq, actual, status, 2);
        ui.note_presented(seq, actual, status, 2); // 已消费的序号不再计费
    };
    for _ in 0..2 {
        present(&mut ui, FRAME_PRESENTED, true);
    }
    present(&mut ui, FRAME_DISCARDED, true);
    assert_eq!(ui.motion_budget(), initial);
    present(&mut ui, FRAME_PRESENTED, true);
    assert!(!ui.motion_budget().springs && !ui.motion_budget().blur);
    assert_eq!(ui.motion_budget().fps_cap, 60);
    for _ in 0..7 {
        present(&mut ui, FRAME_PRESENTED, false);
    }
    assert!(!ui.motion_budget().springs);
    present(&mut ui, FRAME_PRESENTED, false);
    assert_eq!(ui.motion_budget(), initial);
}
