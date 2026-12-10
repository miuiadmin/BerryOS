//! P0 巡检钉板（URG-20261207-052457）：启动进度状态机的畸形输入、整数溢出与异常状态迁移。
//!
//! 与 `host_tests.rs` 分文件：那边的轨迹模型与夹具回放不动，这边只放对抗边界。期望值全部
//! 手算（不从被测物反推）；越界档都用**合法配置**（`Config::validate()` 为真）构造——
//! 五处步长收窄的用例里，u64 乘积越过 u32 后旧形 `as u32` 截断成一个落进限速帽之下的
//! 小值，改动前后读数不同。

use berry_progface::*;

/// 把 dt 帽拉满、余量归零（让封顶恰是下一里程碑）。
fn extreme(level: Level) -> Config {
    Config { level, dt_cap_ms: Config::MAX_DT_MS, margin: 0, ..Config::default() }
}

fn ev(t: u32, kind: EventKind, stage: u8) -> Event {
    Event { t_ms: t, kind, stage, done: 0, total: 0 }
}

fn frac(t: u32, stage: u8, done: u64, total: u64) -> Event {
    Event { t_ms: t, kind: EventKind::Fraction, stage, done, total }
}

// ---- 事件口：span 的域 ----

#[test]
fn fraction_total_over_q8_domain_is_rejected() {
    // 域上界 = done << Q 不回卷的最大 total = 2^56 − 1。
    let lim = u64::MAX >> Q;
    assert_eq!(lim, (1u64 << 56) - 1);
    let mut sh = Shaper::new(&[500, 1000], &[1000, 1000], Config::default(), 0).unwrap();
    // 恰在域内：done = total = 2^56 − 1 → f = 256 → 真值 = 整段 500‰。
    sh.on_event(frac(0, 0, lim, lim));
    assert_eq!((sh.truth(), sh.rejected()), (500 * ONE, 0));
    // 恰在域外：done = total = 2^56——旧形 `done << Q` 丢掉高位，算出 f = 0 且不计数。
    sh.on_event(frac(1, 0, 1 << 56, 1 << 56));
    assert_eq!((sh.truth(), sh.rejected()), (500 * ONE, 1));
    sh.on_event(frac(2, 0, u64::MAX, u64::MAX));
    assert_eq!((sh.truth(), sh.rejected()), (500 * ONE, 2));
    // total 在域内、done 贴顶：f = 255（整段差一格走完）。
    let mut sh = Shaper::new(&[500, 1000], &[1000, 1000], Config::default(), 0).unwrap();
    sh.on_event(frac(0, 0, lim - 1, lim));
    assert_eq!((sh.truth(), sh.rejected()), (500 * 255, 0));
}

#[test]
fn pseudo_and_out_of_range_events() {
    let mut sh = Shaper::new(&[100, 500, 1000], &[1000; 3], Config::default(), 0).unwrap();
    // 首帧伪事件（stage = 255）的里程碑：不计数、不改真值。
    sh.on_event(ev(0, EventKind::Milestone, u8::MAX));
    assert_eq!((sh.truth(), sh.rejected(), sh.cur()), (0, 0, 0));
    // 同形真实量：按坏 span 拒收计数。
    sh.on_event(frac(0, u8::MAX, 1, 2));
    assert_eq!(sh.rejected(), 1);
    // 末格与非终态类别、远越界段号：里程碑拒收。
    sh.on_event(ev(1, EventKind::Milestone, 2));
    sh.on_event(ev(1, EventKind::Milestone, 3));
    sh.on_event(ev(1, EventKind::Milestone, 200));
    assert_eq!((sh.rejected(), sh.truth(), sh.cur()), (4, 0, 0));
    // 未来段的真实量：拒收。
    sh.on_event(frac(2, 1, 1, 2));
    assert_eq!(sh.rejected(), 5);
    // 终态类别的段号不看（终态只看类别）。
    sh.on_event(ev(3, EventKind::Terminal, 200));
    assert_eq!((sh.state(), sh.truth(), sh.rejected()), (State::Finishing, FULL, 5));
}

// ---- 整数溢出：u64 中间积收窄 ----

#[test]
fn chase_step_narrows_by_saturation() {
    // 追赶步长 `gap × dt ÷ tau_fast`：tau = 1 ms、dt = 20000 ms、缺口 214749（963‰ × 223/256）。
    // 214749 × 20000 = 4294980000，越过 u32（4294967296）12704——旧形截断成 12704，落在
    // 限速帽 rate_step(41, 20000) = 209920 之下；正解 = min(饱和值, 帽, 缺口) = 209920。
    let cfg = Config {
        level: Level::EventsOnly,
        tau_fast_ms: 1,
        vfast_max: 41,
        dt_cap_ms: Config::MAX_DT_MS,
        ..Config::default()
    };
    assert!(cfg.validate());
    let mut sh = Shaper::new(&[963, 1000], &[1000, 1000], cfg, 0).unwrap();
    assert_eq!(sh.tick(0, 1000, 10).disp, 0);
    sh.on_event(frac(0, 0, 223, 256));
    assert_eq!(sh.truth(), 214_749);
    assert_eq!(sh.tick(20_000, 1000, 10).disp, 209_920);
}

#[test]
fn final_fill_step_narrows_by_saturation() {
    // 终态补满步长：final_fill = 3 ms（tau = 1）、缺口 214749、dt = 20000——同一个越界乘积。
    // 窗口 650 封顶、补满速率 = 838 × 1000 ÷ (650 − 3) = 1295‰/s；since = 600 < 650 不强制置满。
    let cfg = Config { final_fill_ms: 3, dt_cap_ms: Config::MAX_DT_MS, ..Config::default() };
    assert!(cfg.validate());
    let mut sh = Shaper::new(&[963, 1000], &[1000, 1000], cfg, 0).unwrap();
    sh.tick(0, 1000, 10);
    sh.disp_for_test(FULL - 214_749);
    sh.on_event(ev(19_400, EventKind::Terminal, 1));
    assert_eq!((sh.state(), sh.final_window_ms(), sh.final_rate_pm()), (State::Finishing, 650, 1295));
    let fr = sh.tick(20_000, 1000, 10);
    assert_eq!((fr.state, fr.disp), (State::Done, FULL));
}

#[test]
fn creep_step_narrows_by_saturation() {
    // L1 时间曲线步长 `gap × dt ÷ tau_l1`：tau_l1 = 1 ms、限速 40‰/s、dt = 18642 ms。
    // 缺口 = 1000‰ − 100‰ = 230400；230400 × 18642 = 4295116800，越过 u32 149504——旧形
    // 截断成 149504，落在限速帽 rate_step(40, 18642) = 190894 之下。正解 190894。
    let cfg = Config {
        vcreep_max: 40,
        vcreep_min: 0,
        tau_l1_ms: 1,
        creep_max: 1000,
        ..extreme(Level::CreepBounded)
    };
    assert!(cfg.validate());
    let mut sh = Shaper::new(&[100, 1000], &[1000, 1000], cfg, 0).unwrap();
    sh.tick(0, 1000, 10);
    sh.on_event(ev(18_642, EventKind::Milestone, 0));
    assert_eq!(sh.tick(18_642, 1000, 10).tc, 25_600 + 190_894);
}

#[test]
fn asymptotic_step_narrows_by_saturation() {
    // L2：tau = max(1, hi ÷ 3) = 1（hi = 1 ms）。里程碑与拍点同刻到达 → 段内耗时 0，慢段旗不置。
    let cfg = Config {
        vcreep_max: 40,
        vcreep_min: 0,
        tau_creep_floor_ms: 1,
        ..extreme(Level::ProfileAsymptotic)
    };
    assert!(cfg.validate());
    let mut sh = Shaper::new(&[100, 1000], &[1, 1], cfg, 0).unwrap();
    sh.tick(0, 1000, 10);
    sh.on_event(ev(18_642, EventKind::Milestone, 0));
    let fr = sh.tick(18_642, 1000, 10);
    assert_eq!((fr.slow, fr.tc), (false, 25_600 + 190_894));
}

#[test]
fn linear_step_narrows_by_saturation() {
    // L3 线性：步长 = 段权 × 256 × dt ÷ hi = 900 × 256 × 18642 ÷ 1 = 4295116800——旧形截断成
    // 149504；正解被「下一里程碑 − 余量」封顶 = 230400，时间曲线一步到顶 256000。
    let cfg = extreme(Level::ProfileLinear);
    assert!(cfg.validate());
    let mut sh = Shaper::new(&[100, 1000], &[1, 1], cfg, 0).unwrap();
    sh.tick(0, 1000, 10);
    sh.on_event(ev(18_642, EventKind::Milestone, 0));
    assert_eq!(sh.tick(18_642, 1000, 10).tc, 256_000);
}

#[test]
fn fill_px_saturates_at_u16_not_wraps() {
    // px 是 u16：条宽 65536 时满格真值 65536——旧形 `as u16` 回卷成 0（满格画出 0 列）；
    // 70000 回卷成 4464。饱和到 65535。
    assert_eq!(fill_px(FULL, 65535, 10), 65535);
    assert_eq!(fill_px(FULL, 65536, 10), 65535);
    assert_eq!(fill_px(FULL, 70000, 10), 65535);
    assert_eq!(fill_px(FULL, u32::MAX, 10), 65535);
    // 域内逐位不变：半格 200 列、最小可见 1 列、零显示无填充。
    assert_eq!(fill_px(FULL / 2, 400, 10), 200);
    assert_eq!(fill_px(1, 400, 10), 1);
    assert_eq!(fill_px(0, 70000, 10), 0);
    assert_eq!(fill_px(FULL, 0, 10), 1);
    // 重画区间对饱和后的端点仍单调：px1 > px0 才有区间，左端不回卷。
    assert_eq!(repaint_range(0, 65535, 40), Some((0, 65535)));
    assert_eq!(repaint_range(65535, 65535, 40), None);
    assert_eq!(repaint_range(10, 20, 40), Some((0, 20)));
}

#[test]
fn final_fns_are_total_on_invalid_config() {
    // 不合法配置（vfast_max = 0）：旧形在补满速率上除零 panic（release 面同样 panic）。
    // pub 面对任意 Config 都得是全函数；速率取 max(1) 后给出有限值。
    let bad = Config { vfast_max: 0, ..Config::default() };
    assert!(!bad.validate());
    assert_eq!((final_window_ms(895 * ONE, &bad), final_rate_pm(895 * ONE, &bad)), (650, 1790));
    assert_eq!((final_window_ms(0, &bad), final_rate_pm(0, &bad)), (150, 1));
    // 设了补满最短行程、速率却为 0：基速回落到 vfast_max = 0 → 同样不除零。
    let bad2 = Config { vfast_max: 0, final_fill_ms: 12, final_min_ms: FINAL_MIN_MS, ..Config::default() };
    assert!(!bad2.validate());
    assert_eq!((final_window_ms(56 * ONE, &bad2), final_rate_pm(56 * ONE, &bad2)), (650, 87));
    // 合法配置逐位不变（编译期钉板同值的运行期对照）。
    let d = Config::default();
    assert_eq!((final_window_ms(895 * ONE, &d), final_rate_pm(895 * ONE, &d)), (650, 1790));
    assert_eq!((final_window_ms(30 * ONE, &d), final_rate_pm(30 * ONE, &d)), (225, 400));
}

// ---- 异常状态迁移 ----

#[test]
fn post_terminal_events_never_pull_the_machine_back() {
    // 终态之后到达的失败 / 终态 / 当前段真实量：状态与真值不动、失败不计数。
    let mut sh = Shaper::new(&[100, 500, 1000], &[1000; 3], Config::default(), 0).unwrap();
    sh.on_event(ev(10, EventKind::Terminal, 2));
    assert_eq!(sh.state(), State::Finishing);
    sh.on_event(ev(11, EventKind::Fail, 0));
    sh.on_event(ev(12, EventKind::Terminal, 2));
    sh.on_event(frac(13, 0, 1, 2));
    assert_eq!((sh.state(), sh.truth(), sh.fail_count(), sh.rejected()), (State::Finishing, FULL, 0, 0));
    // 迟到的里程碑（i < n−1）：不是拒收对象，但不改状态与真值。
    sh.on_event(ev(14, EventKind::Milestone, 1));
    assert_eq!((sh.state(), sh.truth(), sh.rejected()), (State::Finishing, FULL, 0));
    let mut t = 12;
    let mut done = false;
    for _ in 0..400 {
        t += 16;
        if sh.tick(t, 400, 10).state == State::Done {
            done = true;
            break;
        }
    }
    assert!(done, "缺省档窗口 ≤ 650 ms，400 拍 × 16 ms 内必到 Done");
    // Done 吸收：失败、终态忽略；末格的真实量拒收计数。
    sh.on_event(ev(t, EventKind::Fail, 0));
    sh.on_event(ev(t, EventKind::Terminal, 2));
    sh.on_event(frac(t + 1, 2, 1, 2));
    assert_eq!((sh.state(), sh.truth(), sh.disp(), sh.fail_count()), (State::Done, FULL, FULL, 0));
    assert_eq!(sh.rejected(), 1);
    // Done 之后每拍读数恒定。
    let fr = sh.tick(t + 100, 400, 10);
    assert_eq!((fr.state, fr.disp, fr.px, fr.px_from), (State::Done, FULL, 400, 400));
}

#[test]
fn fail_in_failed_counts_and_freeze_needs_new_info() {
    // 连续失败：每次计数并置旗；重放与迟到真实量不解冻。
    let mut sh = Shaper::new(&[100, 500, 1000], &[1000; 3], Config::default(), 0).unwrap();
    sh.on_event(ev(0, EventKind::Milestone, 0));
    sh.on_event(ev(1, EventKind::Fail, 0));
    sh.on_event(ev(2, EventKind::Fail, 0));
    assert_eq!((sh.state(), sh.fail_count()), (State::Failed, 2));
    let fr = sh.tick(3, 400, 10);
    assert!(fr.failed, "失败旗留到下一拍");
    assert!(!sh.tick(4, 400, 10).failed, "只报一拍");
    // 重放旧里程碑（i < cur）与不带来增量的真实量：不解冻。
    sh.on_event(ev(5, EventKind::Milestone, 0));
    assert_eq!(sh.state(), State::Failed);
    sh.on_event(frac(6, 1, 0, 4));
    assert_eq!((sh.state(), sh.rejected()), (State::Failed, 0));
    // 当前段有增量的真实量：解冻。
    sh.on_event(frac(7, 1, 1, 4));
    assert_eq!(sh.state(), State::Running);
}

#[test]
fn clock_going_backwards_is_absorbed() {
    // 回拨：dt 饱和成 0——显示值不回退、状态不变；之后的大跳仍受 dt 帽约束。
    let mut sh = Shaper::new(&[500, 1000], &[1000, 1000], Config::default(), 0).unwrap();
    sh.on_event(ev(0, EventKind::Milestone, 0));
    for t in [0u32, 16, 32, 48] {
        sh.tick(t, 400, 10);
    }
    let d = sh.disp();
    assert!(d > 0 && d <= CEIL);
    let fr = sh.tick(5, 400, 10);
    assert_eq!((fr.disp, fr.state), (d, State::Running));
    let fr = sh.tick(u32::MAX, 400, 10);
    assert!(fr.disp >= d && fr.disp <= CEIL);
    // 终态窗口内回拨：dt 与 since 都饱和成 0——不强制置满、不回退。
    let d3 = sh.disp();
    sh.on_event(ev(u32::MAX, EventKind::Terminal, 1));
    let fr = sh.tick(0, 400, 10);
    assert_eq!((fr.state, fr.disp), (State::Finishing, d3));
    assert_eq!(sh.reveal_at(), None, "窗口没走完不揭幕");
}

// ---- 剖面与表：敌意时长 ----

#[test]
fn table_from_hostile_durations() {
    let mut one = [0u16; MAX_STAGES];
    one[0] = 1000;
    assert_eq!(Profile::cumulative_from(&[u32::MAX]), Some(one));
    // 1 与 u32 上界：总和 2^32 在 u64 内；1 ms 夹到 1‰、余下 999‰。
    let mut two = [0u16; MAX_STAGES];
    two[..2].copy_from_slice(&[1, 1000]);
    assert_eq!(Profile::cumulative_from(&[1, u32::MAX]), Some(two));
    // 24 段全取 u32 上界：总和 103079215080 在 u64 内；每段 41.666‰ → 41 + 余数补 16 段。
    let all = [
        42, 84, 126, 168, 210, 252, 294, 336, 378, 420, 462, 504, 546, 588, 630, 672, 713, 754, 795, 836,
        877, 918, 959, 1000,
    ];
    assert_eq!(Profile::cumulative_from(&[u32::MAX; MAX_STAGES]), Some(all));
    // 最小非零时长夹到 1‰ 后超配：从最大段扣回，仍严格递增、和为 1000。
    let mut three = [0u16; MAX_STAGES];
    three[..3].copy_from_slice(&[1, 999, 1000]);
    assert_eq!(Profile::cumulative_from(&[0, 5, 0]), Some(three));
    // 长度越界与全零。
    assert!(Profile::cumulative_from(&[]).is_none());
    assert!(Profile::cumulative_from(&[0; MAX_STAGES]).is_none());
    assert!(Profile::cumulative_from(&vec![1u32; MAX_STAGES + 1]).is_none());
}

#[test]
fn profile_update_hostile_samples() {
    // 首样本取 u32 上界、次样本 1：离群帽饱和、EMA 与上界的衰减都不溢出。
    let mut p = Profile::default();
    p.update(&[u32::MAX]);
    assert_eq!((p.count[0], p.ema_ms[0], p.hi_ms[0], p.n_stages), (1, u32::MAX, u32::MAX, 1));
    p.update(&[1]);
    assert_eq!((p.ema_ms[0], p.hi_ms[0]), (2_147_483_647, 4_026_531_840));
    // 计数与靴数饱和在 255。
    for _ in 0..300 {
        p.update(&[1]);
    }
    assert_eq!((p.count[0], p.boots), (255, 255));
    // 超过表长的输入：只取前 24 段，n_stages 封顶。
    let mut q = Profile::default();
    q.update(&[7; 30]);
    assert_eq!((q.n_stages, q.count), (24, [1; MAX_STAGES]));
}

#[test]
fn profile_record_rejects_zero_stage_record() {
    // 0 段 + 全零载荷 + 校验和 0：旧形只判 n_stages 上界，这份记录能过门。
    let rec = ProfileRecord::from_profile(&Profile::default());
    assert_eq!((rec.n_stages, rec.checksum), (0, 0));
    assert!(rec.to_profile().is_none(), "n_stages ∈ 1..=24（头注读入校验）");
    // 对照：一段的记录照收、逐字段相等。
    let mut p = Profile::default();
    p.update(&[7]);
    assert_eq!(ProfileRecord::from_profile(&p).to_profile(), Some(p));
}

// ---- 突变对拍实抓（2026-12-09 车道自主巡检）：域界、饱和与载荷校验 ----

#[test]
fn config_validate_exact_bounds_and_final_sum_saturation() {
    let d = Config::default();
    // 上下恰界都在合法域内（闭界 `>= 1` / `<= MAX` 误写成严格不等时炸）。
    let lo = Config {
        tau_fast_ms: 1,
        vfast_max: 1,
        vcreep_max: 1,
        vcreep_min: 1,
        tau_creep_floor_ms: 1,
        tau_l1_ms: 1,
        margin: 0,
        slow_num: 1,
        slow_den: 1,
        slow_hi0_ms: 1,
        overrun_rate: 1,
        dt_cap_ms: 1,
        ..d
    };
    assert!(lo.validate(), "所有下闭界与 vcreep_min == overrun_rate == vcreep_max");
    let hi = Config {
        tau_fast_ms: Config::MAX_T_MS,
        vfast_max: Config::MAX_RATE,
        vcreep_max: Config::MAX_RATE,
        vcreep_min: Config::MAX_RATE,
        tau_creep_floor_ms: Config::MAX_T_MS,
        creep_max: 1000,
        tau_l1_ms: Config::MAX_T_MS,
        margin: 1000,
        slow_num: 1000,
        slow_den: 1000,
        slow_hi0_ms: Config::MAX_T_MS,
        overrun_rate: Config::MAX_RATE,
        dt_cap_ms: Config::MAX_DT_MS,
        ..d
    };
    assert!(hi.validate(), "所有上闭界");
    // 饱和加防回卷：`final_min_ms + final_fill_ms` 若裸加回卷到 49 < 650，荒唐的大值会过门。
    let wrap = Config { final_fill_ms: 100, final_min_ms: u32::MAX - 50, ..d };
    assert!(!wrap.validate(), "回卷和不得绕过窗口帽门");
}

#[test]
fn final_fns_saturate_on_wild_final_fill_ms() {
    // 非法配置下的全函数性：final_fill_ms 贴近 u32 上界时，加 travel 与 cap − final_fill_ms
    // 都须饱和。gap_pm = 100、final_min_ms = 100 → base = 1000、travel = 100；饱和加到 u32::MAX
    // > 650、t = 650.saturating_sub(u32::MAX - 10) = 0 → 窗口封顶 650、速率回落 vfast_max 5000。
    let wild = Config {
        vfast_max: 5000,
        final_fill_ms: u32::MAX - 10,
        final_min_ms: 100,
        ..Config::default()
    };
    assert!(!wild.validate());
    assert_eq!(final_window_ms(100 * ONE, &wild), FINAL_WINDOW_CAP_MS);
    assert_eq!(final_rate_pm(100 * ONE, &wild), 5000);
    // final_fill_ms 刚过帽（700 > 650）：cap − final_fill_ms 饱和到 0 → 速率回落 vfast_max 400。
    let over = Config { final_fill_ms: 700, ..Config::default() };
    assert!(!over.validate());
    assert_eq!(final_window_ms(100 * ONE, &over), FINAL_WINDOW_CAP_MS);
    assert_eq!(final_rate_pm(100 * ONE, &over), 400);
}

#[test]
fn shaper_new_table_gates_and_l0_l1_invariants() {
    let d = Config::default();
    // 空表 / 超 MAX_STAGES / 与 hi_ms 长度不符 / 相邻相等非严格递增：全拒。
    assert!(Shaper::new(&[], &[], d, 0).is_none());
    let mut over_cum = [0u16; MAX_STAGES + 1];
    for (i, x) in over_cum.iter_mut().enumerate() {
        *x = if i == MAX_STAGES { 1000 } else { (i + 1) as u16 };
    }
    assert!(Shaper::new(&over_cum, &[100; MAX_STAGES + 1], d, 0).is_none());
    assert!(Shaper::new(&[500, 1000], &[100], d, 0).is_none());
    assert!(Shaper::new(&[500, 500, 1000], &[100; 3], d, 0).is_none());
    // L0（EventsOnly）的 cap_now 等于真值目标（0），不抬到下一里程碑。
    let l0 = Shaper::new(&[500, 1000], &[1000, 1000], Config { level: Level::EventsOnly, ..d }, 0).unwrap();
    assert_eq!(l0.cap_now(), 0);
    // L1（CreepBounded）按 tau_l1_ms=4000 指数慢爬，不按限速帽猛跳：
    // cap = 40*256 = 10240，dt = 100 → s = 10240*100/4000 = 256（限速帽 3840 远高于它）。
    let l1_cfg = Config {
        level: Level::CreepBounded,
        tau_l1_ms: 4000,
        vcreep_max: 150,
        vcreep_min: 0,
        creep_max: 40,
        margin: 15,
        ..d
    };
    let mut l1 = Shaper::new(&[500, 1000], &[1000, 1000], l1_cfg, 0).unwrap();
    assert_eq!(l1.tick(0, 400, 10).tc, 0);
    assert_eq!(l1.tick(100, 400, 10).tc, 256);
}

#[test]
fn clock_backwards_after_nonzero_milestone_and_terminal_saturates() {
    // 里程碑在 t=1000 落账后再回拨到 t=0：in_seg 与 dwell_ms 都须饱和到 0（不回卷成大数
    // 误置 slow 旗或报出 u32::MAX 级滞留）。
    let mut sh = Shaper::new(&[500, 1000], &[1000, 1000], Config::default(), 0).unwrap();
    sh.tick(1000, 400, 10);
    sh.on_event(ev(1000, EventKind::Milestone, 0));
    let fr = sh.tick(0, 400, 10);
    assert_eq!((fr.state, fr.slow, fr.dwell_ms), (State::Running, false, 0));
    // 终态在 t=1000 落账后再回拨到 t=0：since 饱和到 0（< 650 窗口），不得误判到期置满。
    sh.on_event(ev(1000, EventKind::Terminal, 1));
    let fr = sh.tick(0, 400, 10);
    assert_eq!(fr.state, State::Finishing);
    assert!(fr.disp < FULL);
}

#[test]
fn cumulative_tie_break_takes_smaller_index() {
    // 最大余数法的并列取小下标：[5, 5, 1] 总和 11 → raw = 5×10^6÷11 = 454545（两个）、
    // 10^6÷11 = 90909；千分率 454、454、90，和 998 缺 2；余数 545、545、909 → 余数序
    // 是 [2, 0, 1]（并列的 0 与 1 按下标）。补 1 给第 2、第 0 段：权重 [455, 454, 91]。
    let mut want = [0u16; MAX_STAGES];
    want[..3].copy_from_slice(&[455, 909, 1000]);
    assert_eq!(Profile::cumulative_from(&[5, 5, 1]), Some(want));
    // 对照（手算）：并列全等时不补不减。[1, 1, 2] 总和 4 → 250、250、500，和恰 1000。
    let mut flat = [0u16; MAX_STAGES];
    flat[..3].copy_from_slice(&[250, 500, 1000]);
    assert_eq!(Profile::cumulative_from(&[1, 1, 2]), Some(flat));
}

#[test]
fn profile_record_checksum_golden_and_outside_slots_must_be_zero() {
    // Fletcher-32 载荷打包的手算金值：24 段、每段计数 1，只有第 23 段的 ema/hi 高半字非零
    // （ema = 0x0001_0000、hi = 0x0002_0000）。108 个小端 u16 字——w[0..12] 各 0x0101 = 257，
    // w[12..59) 全 0，w[59] = 1（ema[23] 高半字），w[60..107) 全 0，w[107] = 2（hi[23] 高半字）。
    // s1、s2 模 65535：12 × 257 = 3084，s2 = 257 × (1 + … + 12) = 257 × 78 = 20046；
    // 47 个零字 → 20046 + 47 × 3084 = 164994 ≡ 33924；w[59] = 1 → s1 = 3085、s2 = 37009；
    // 47 个零字 → 37009 + 47 × 3085 = 182004 ≡ 50934；w[107] = 2 → s1 = 3087、s2 = 54021。
    // checksum = (54021 << 16) | 3087 = 0xD305_0C0F。
    let mut p = Profile { n_stages: MAX_STAGES as u8, boots: 0, ..Profile::default() };
    p.count = [1; MAX_STAGES];
    p.ema_ms[MAX_STAGES - 1] = 0x0001_0000;
    p.hi_ms[MAX_STAGES - 1] = 0x0002_0000;
    let rec = ProfileRecord::from_profile(&p);
    assert_eq!(rec.checksum, 0xD305_0C0F);
    assert_eq!(rec.to_profile(), Some(p));
    // 校验和不重算，动高半字或尾计数：拒。
    for i in 0..3 {
        let mut bad = rec;
        match i {
            0 => bad.ema_ms[MAX_STAGES - 1] ^= 0x0001_0000,
            1 => bad.hi_ms[MAX_STAGES - 1] ^= 0x0002_0000,
            _ => bad.count[MAX_STAGES - 1] ^= 1,
        }
        assert!(bad.to_profile().is_none(), "i={i}");
    }

    // n_stages 之外的槽须全零：计数、ema、hi 三个字段各自单独非零都拒——哪怕校验和重算过关。
    let mut one = Profile::default();
    one.update(&[100]);
    assert_eq!(one.n_stages, 1);
    assert_eq!(ProfileRecord::from_profile(&one).to_profile(), Some(one));
    for which in 0..3 {
        let mut dirty = one;
        match which {
            0 => dirty.count[1] = 1,
            1 => dirty.ema_ms[1] = 1,
            _ => dirty.hi_ms[1] = 1,
        }
        let rec = ProfileRecord::from_profile(&dirty);
        assert!(rec.to_profile().is_none(), "which={which}");
    }
}

// ---- 「> 改 >=」对拍分诊出的恰等边界（2026-12-09）：读数全部手算 ----

#[test]
fn final_window_at_exactly_the_cap_reports_the_uncapped_rate() {
    // 行程 = 1‰ × 1000 ÷ 499 = 2 ms，窗口 = 648 + 2 = 650 恰在帽上：不算封顶，速率仍报基速 499。
    // 缺省档钉不住这条边界（400 整除 200000，帽上两式都得 400）——取不整除的 499：封顶式会报
    // 1000 ÷ (650 − 648) = 500。
    let c = Config { vfast_max: 499, final_fill_ms: 648, ..Config::default() };
    assert!(c.validate());
    assert_eq!((final_window_ms(ONE, &c), final_rate_pm(ONE, &c)), (650, 499));
    // 再多一‰：行程 2000 ÷ 499 = 4 ms → 652 越帽 → 窗口 650、速率 2000 ÷ 2 = 1000。
    assert_eq!((final_window_ms(2 * ONE, &c), final_rate_pm(2 * ONE, &c)), (650, 1000));
    // 无缺口：行程 0 → 窗口 = 收尾段，速率 = 基速。
    assert_eq!((final_window_ms(0, &c), final_rate_pm(0, &c)), (648, 499));
}

#[test]
fn milestone_that_does_not_advance_truth_keeps_the_dwell_clock() {
    // 段 0 的真实量报到 100%（真值 = 500‰），随后的 0 号里程碑是同一读数：真值与「真值上次
    // 变动的时刻」都不动，只把段指针推到 1——停留时长仍从真实量那一刻起算。
    let cfg = Config::default();
    let mut sh = Shaper::new(&[500, 800, 1000], &[1000; 3], cfg, 0).unwrap();
    sh.on_event(frac(100, 0, 4, 4));
    assert_eq!((sh.truth(), sh.cur()), (500 * ONE, 0));
    sh.on_event(ev(500, EventKind::Milestone, 0));
    assert_eq!((sh.truth(), sh.cur()), (500 * ONE, 1));
    assert_eq!(sh.tick(500, 761, 40).dwell_ms, 500 - 100);
    // 段 1 同理：真实量 100% → 800‰，1 号里程碑同读数。
    sh.on_event(frac(700, 1, 8, 8));
    sh.on_event(ev(900, EventKind::Milestone, 1));
    assert_eq!((sh.truth(), sh.cur()), (800 * ONE, 2));
    assert_eq!(sh.tick(900, 761, 40).dwell_ms, 900 - 700);
    // 对照：里程碑自己把真值推上去（前面没有真实量）→ 停留从这一刻起算。
    let mut sh = Shaper::new(&[500, 800, 1000], &[1000; 3], cfg, 0).unwrap();
    sh.on_event(ev(100, EventKind::Milestone, 0));
    sh.on_event(ev(500, EventKind::Milestone, 1));
    assert_eq!((sh.truth(), sh.cur()), (800 * ONE, 2));
    assert_eq!(sh.tick(500, 761, 40).dwell_ms, 0);
}

#[test]
fn slow_flag_trips_only_past_the_threshold_not_on_it() {
    // 段内耗时严格大于 3/2 × 阈值才置旗：hi = 1000 ms → 1500 ms 恰在阈值上不置，1501 ms 置。
    let cfg = Config::default();
    let mut sh = Shaper::new(&[500, 1000], &[1000, 1000], cfg, 0).unwrap();
    sh.on_event(ev(0, EventKind::Milestone, 0));
    assert!(!sh.tick(1500, 761, 40).slow);
    assert!(sh.tick(1501, 761, 40).slow);
    // hi = 0 的段走 slow_hi0_ms = 10000 → 15000 ms 恰在阈值上不置，15001 ms 置。
    let mut sh = Shaper::new(&[500, 1000], &[1000, 0], cfg, 0).unwrap();
    sh.on_event(ev(0, EventKind::Milestone, 0));
    assert!(!sh.tick(15000, 761, 40).slow);
    assert!(sh.tick(15001, 761, 40).slow);
}

#[test]
fn chase_rate_drops_to_creep_once_the_display_reaches_the_truth() {
    // 真值领先显示值（真值 > 显示值）才用 vfast_max 追真值；显示值追平真值之后条跟的是时间
    // 曲线，限速取 vcreep_max。线性档的时间曲线不受蠕变速率封顶（每拍 485‰ × 256 × 100 ÷
    // 1000 = 12416），一拍就把显示值甩开，限速选边看得见；渐近/有界两档时间曲线自己也被
    // vcreep_max 封着，缺口停在指数步恰等于限速步的地方，两边读数相同。
    let cfg = Config { level: Level::ProfileLinear, tau_fast_ms: 50, vfast_max: 1000, ..Config::default() };
    assert!(cfg.validate());
    let mut sh = Shaper::new(&[100, 600, 1000], &[1000; 3], cfg, 0).unwrap();
    sh.on_event(ev(0, EventKind::Milestone, 0));
    sh.tick(0, 761, 40);
    // 首拍：真值 100‰ = 25600 领先 → 快追。时间曲线 25600 + 12416 = 38016 是目标；
    // 指数步 38016 × 100 ÷ 50 = 76032 被 1000 × 256 × 100 ÷ 1000 = 25600 封住 → 显示值 = 真值。
    let f = sh.tick(100, 761, 40);
    assert_eq!((f.truth, f.tc, f.disp), (100 * ONE, 38016, 100 * ONE));
    // 次拍：时间曲线再走 12416 → 50432；显示值 == 真值 → 限速 150‰/s：指数步 24832 × 100 ÷
    // 250 = 9932 被 150 × 256 × 100 ÷ 1000 = 3840 封住 → 显示值 29440（115‰）。
    // 按快档限速走会到 25600 + 9932 = 35532。
    let f = sh.tick(200, 761, 40);
    assert_eq!((f.tc, f.disp), (50432, 29440));
}

#[test]
fn final_fill_survives_a_zero_width_bar() {
    // 条宽 0 是 pub 面上的输入（生产形版式拒收条宽小于条高，到不了这里）：收尾的像素地板取 1，
    // 不得除零。终态在 t = 10：缺口 1000‰、窗口 150 + 2500 → 封顶 650、速率 1000 × 1000 ÷ 500 = 2000。
    let mut sh = Shaper::new(&[500, 1000], &[1000, 1000], Config::default(), 0).unwrap();
    sh.tick(0, 0, 8);
    sh.on_event(ev(10, EventKind::Terminal, 0));
    assert_eq!((sh.state(), sh.final_window_ms(), sh.final_rate_pm()), (State::Finishing, 650, 2000));
    // dt = 20（距上一拍，不是距终态）：指数步 256000 × 20 ÷ 50 = 102400，被
    // 2000 × 256 × 20 ÷ 1000 = 10240 封住；非零显示值在零宽条上至少画 1 列。
    let f = sh.tick(20, 0, 8);
    assert_eq!((f.state, f.disp, f.px), (State::Finishing, 10240, 1));
}

#[test]
fn shrink_loop_tie_break_takes_smaller_index() {
    // 两段各 500000 × 10^6 ÷ 1000007 = 499996 微千分率 → 499‰，七段不足 1‰（各按地板 1‰）：
    // 和 1005，多出的 5 从最大者减。两大段并列 → 每次都从下标小的减（0、1、0、1、0）→
    // 权重 [496, 497, 1 × 7]。与补余循环同一条并列规则。
    let mut want = [0u16; MAX_STAGES];
    want[..9].copy_from_slice(&[496, 993, 994, 995, 996, 997, 998, 999, 1000]);
    assert_eq!(Profile::cumulative_from(&[500000, 500000, 1, 1, 1, 1, 1, 1, 1]), Some(want));
}

#[test]
fn profile_record_accepts_durations_exactly_at_the_one_hour_cap() {
    // 读入门：ema/hi ≤ PROFILE_MAX_MS，含等号——恰一小时往返无损，多一毫秒才是垃圾。
    for which in 0..2 {
        let mut p = Profile { n_stages: 1, ..Profile::default() };
        p.count[0] = 1;
        p.ema_ms[0] = 1;
        p.hi_ms[0] = 1;
        if which == 0 {
            p.ema_ms[0] = PROFILE_MAX_MS;
        } else {
            p.hi_ms[0] = PROFILE_MAX_MS;
        }
        assert_eq!(ProfileRecord::from_profile(&p).to_profile(), Some(p), "which={which}");
        if which == 0 {
            p.ema_ms[0] = PROFILE_MAX_MS + 1;
        } else {
            p.hi_ms[0] = PROFILE_MAX_MS + 1;
        }
        assert!(ProfileRecord::from_profile(&p).to_profile().is_none(), "which={which}");
    }
    // 量得到的形：首靴样本就是 3600000 ms。
    let mut p = Profile::default();
    p.update(&[PROFILE_MAX_MS]);
    assert_eq!(ProfileRecord::from_profile(&p).to_profile(), Some(p));
}

#[test]
fn linear_time_curve_crawls_one_unit_per_tick_when_the_stage_is_narrower_than_the_margin() {
    // 线性档的时间曲线步长 = (段宽 − 余量) × 256 × dt ÷ 上界。段宽 10‰ 不足余量 15‰ 时饱和减到 0，
    // 步长只剩「每拍至少一格」（生产形剖面表里就有 1‰–8‰ 的窄格）。真实量把真值推到
    // 200 × 256 + 10 × 128 = 52480 后封顶随之抬高，时间曲线每拍走 1（51200 → 51201），
    // 不是一步跳到封顶。
    let cfg = Config { level: Level::ProfileLinear, ..Config::default() };
    let mut sh = Shaper::new(&[200, 210, 1000], &[1000; 3], cfg, 0).unwrap();
    sh.on_event(ev(0, EventKind::Milestone, 0));
    assert_eq!((sh.truth(), sh.tc_now(), sh.cur()), (200 * ONE, 200 * ONE, 1));
    sh.tick(0, 761, 40);
    sh.on_event(frac(10, 1, 5, 10));
    assert_eq!(sh.truth(), 200 * ONE + 10 * 128);
    assert_eq!(sh.tick(10, 761, 40).tc, 200 * ONE + 1);
    // 对照：段宽够扣余量时按比例走——段宽 800‰、上界 1000 ms、dt = 10 ms：
    // 785 × 256 × 10 ÷ 1000 = 2009。真实量 4/800 把真值推到 100‰ + 1 格。
    let mut sh = Shaper::new(&[100, 900, 1000], &[1000; 3], cfg, 0).unwrap();
    sh.on_event(ev(0, EventKind::Milestone, 0));
    sh.tick(0, 761, 40);
    sh.on_event(frac(10, 1, 4, 800));
    assert_eq!(sh.truth(), 100 * ONE + 800);
    assert_eq!(sh.tick(10, 761, 40).tc, 100 * ONE + 2009);
}
