//! host 钉板（契约 §7 · design-algo-v2 §7.3）：开机进度整形核心 `berry-progface` 的宿主测试——
//! 性质（随机事件流 × 帧节拍 × 四档，debug 整数溢出即 panic 即失败）、与 Python 轨迹逐帧钉板
//! （`fixtures/*.pytrace`，`ev/algo/crosscheck.py` 产出）、剖面学习与持久化记录、表生成器对拍、
//! 极值不溢出、契约 §7 修订（终态补满窗口封顶 650 ms）。
//!
//! 来源：审计包 `ev/algo/progface_tests.rs` 原样入库（文件自此只留壳）；`include_str!` 的
//! 路径改指 `../fixtures/`。改任何一条算术都会在 `pin_*` 红；改规格必须同时换 fixtures（评审可见）——
//! 换 fixtures 的唯一来源是重跑 `bash ev/algo/run-all.sh`（Python 参考模型 bootprog.py 产出）。

use berry_progface::*;

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
}

fn hz(n: u32, horizon: u32) -> Vec<u32> {
    let mut v = Vec::new();
    let mut k = 0u64;
    loop {
        let t = (k * 1000 / n as u64) as u32;
        if t > horizon {
            break;
        }
        v.push(t);
        k += 1;
    }
    v
}

/// 随机事件流（与 props.py 同构但独立）：n 段、随机时长、随机 hi（含 0 与 3×）、当前段分数、
/// 偶发的坏事件（done>total、total=0、未来段分数、末格/越界里程碑）、重放、失败（含连续两次）、
/// 可缺席的终态。
fn random_case(rng: &mut Lcg) -> (Vec<u16>, Vec<u32>, Vec<Event>, bool) {
    let n = (3 + rng.below(14)) as usize;
    let mut d = Vec::new();
    for _ in 0..n {
        let r = rng.below(10);
        d.push(if r < 1 { 0 } else if r < 4 { rng.below(60) as u32 + 1 } else { rng.below(20000) as u32 + 60 });
    }
    let cum = Profile::cumulative_from(&d).expect("weights");
    let cum = cum[..n].to_vec();
    let hi: Vec<u32> = d
        .iter()
        .map(|&x| {
            if x == 0 || rng.chance(10) {
                0
            } else {
                let f = rng.below(4);
                match f {
                    0 => x / 2,
                    1 => x,
                    2 => x + x / 2,
                    _ => x * 3,
                }
                .max(1)
            }
        })
        .collect();
    let mut events = Vec::new();
    let mut t = 0u32;
    for i in 0..n {
        let dur = d[i];
        if dur > 0 && rng.chance(50) {
            let k_max = 2 + rng.below(10);
            let total: u64 = [1u64, 7, 1 << 20, 1 << 40, 1609220, 48513024][rng.below(6) as usize];
            for k in 1..=k_max {
                let done = if rng.chance(90) { total * k / (k_max + 1) } else { total + rng.below(100) };
                events.push(Event { t_ms: t + dur * k as u32 / (k_max + 1) as u32, kind: EventKind::Fraction, stage: i as u8, done, total });
            }
            if rng.chance(15) {
                // 坏真实量：total = 0，或未来段的真实量
                let bad_total = rng.chance(50);
                let st = if bad_total { i as u8 } else { ((i + 1 + rng.below(3) as usize).min(n)) as u8 };
                let (dn, tt) = if bad_total { (rng.below(10), 0u64) } else { (1u64, 1u64 << 20) };
                events.push(Event { t_ms: t + dur / 2, kind: EventKind::Fraction, stage: st, done: dn, total: tt });
            }
        }
        t += dur;
        if i + 1 < n {
            events.push(Event { t_ms: t, kind: EventKind::Milestone, stage: i as u8, done: 0, total: 0 });
            if rng.chance(10) {
                events.push(Event { t_ms: t + rng.below(50) as u32, kind: EventKind::Milestone, stage: i.saturating_sub(1) as u8, done: 0, total: 0 });
            }
        }
    }
    if rng.chance(10) {
        // 坏里程碑：越界（n）或末格以里程碑类别到达（n−1）
        let st = if rng.chance(50) { n as u8 } else { (n - 1) as u8 };
        events.push(Event { t_ms: rng.below(t.max(1) as u64) as u32, kind: EventKind::Milestone, stage: st, done: 0, total: 0 });
    }
    if rng.chance(40) {
        let k = 1 + rng.below(3);
        let base = rng.below(t.max(1) as u64) as u32;
        for j in 0..k {
            // 连续两次失败（无真事件间隔）与分散失败各半
            let tj = if rng.chance(50) { base + j as u32 } else { rng.below(t.max(1) as u64) as u32 };
            events.push(Event { t_ms: tj, kind: EventKind::Fail, stage: 0, done: 0, total: 0 });
        }
    }
    let terminal = rng.chance(80);
    if terminal {
        events.push(Event { t_ms: t + rng.below(5000) as u32, kind: EventKind::Terminal, stage: (n - 1) as u8, done: 0, total: 0 });
    }
    events.sort_by_key(|e| e.t_ms);
    (cum, hi, events, terminal)
}

/// 测试夹具自己的「带来新信息」判定（与实现同构但独立于 Shaper 的状态）：只用来决定
/// 「这一事件之后冻结应当解除」——冻结本身的断言仍是对 (disp, tc) 的逐帧比较。
struct Oracle {
    cur: usize,
    truth: u32,
}

fn brings_new_info(o: &mut Oracle, ev: &Event, n: usize, cum: &[u16]) -> bool {
    match ev.kind {
        EventKind::Terminal => true,
        EventKind::Fail => false,
        EventKind::Milestone => {
            if ev.stage == u8::MAX {
                return false;
            }
            let i = ev.stage as usize;
            if i >= n - 1 {
                return false;
            }
            let mut info = false;
            let nv = cum[i] as u32 * ONE;
            if nv > o.truth {
                o.truth = nv;
                info = true;
            }
            if i >= o.cur {
                o.cur = i + 1;
                info = true;
            }
            info
        }
        EventKind::Fraction => {
            if ev.stage == u8::MAX {
                return false;
            }
            let i = ev.stage as usize;
            if i != o.cur || i >= n - 1 || ev.total == 0 || ev.done > ev.total {
                return false;
            }
            let lo = if i > 0 { cum[i - 1] as u32 } else { 0 };
            let w = cum[i] as u32 - lo;
            let nv = lo * ONE + w * ((ev.done << Q) / ev.total) as u32;
            if nv > o.truth {
                o.truth = nv;
                true
            } else {
                false
            }
        }
    }
}

/// 终态后一帧的步进上界（px）：补满速率 × 实际间隔 dt（≥ 被帽住的步长 dt）折成像素再加 1。
fn post_terminal_allow_px(fin_rate: u32, dt: u32, bar_w: u32) -> u64 {
    (bar_w as u64 * (fin_rate as u64 * dt as u64 / 1000 + 1)) / 1000 + 1
}

fn check_case(cum: &[u16], hi: &[u32], events: &[Event], ts: &[u32], cfg: Config, bar_w: u32, bar_h: u32, first_frame_ms: u32) {
    let n = cum.len();
    let mut sh = Shaper::new(cum, hi, cfg, first_frame_ms).expect("table");
    let mut o = Oracle { cur: 0, truth: 0 };
    let mut ei = 0;
    let mut terminal_seen = false;
    let mut terminal_t = 0;
    let mut prev: Option<Frame> = None;
    let mut frozen: Option<(u32, u32)> = None;
    let mut frozen_alive = false;
    let mut done_t = None;
    let mut fails_expected = 0u32;
    let mut finishing_seen = false;
    for &t in ts {
        while ei < events.len() && events[ei].t_ms <= t {
            let was_running = sh.state() == State::Running;
            let truth_before = sh.truth();
            let state_before = sh.state();
            let ev = events[ei];
            let info = brings_new_info(&mut o, &ev, n, cum);
            sh.on_event(ev);
            match ev.kind {
                EventKind::Terminal => {
                    terminal_seen = true;
                    terminal_t = ev.t_ms;
                    finishing_seen = true;
                    // 契约 §7：窗口 ≤ 650；补满速率：封顶时高于追赶限速，未封顶时不高于它——不设最短行程时
                    // 恰等于追赶限速，设了之后小缺口更低（缺口 ÷ 最短行程）。
                    assert!(cfg.final_fill_ms == 0 || sh.final_window_ms() <= FINAL_WINDOW_CAP_MS, "窗口 {} 超过帽", sh.final_window_ms());
                    let rate = sh.final_rate_pm();
                    assert!(rate >= 1 && rate <= Config::MAX_RATE, "补满速率 {} 越界", rate);
                    assert!(rate >= cfg.vfast_max || cfg.final_min_ms > 0, "补满速率 {} 低于追赶限速 {}，可没设最短行程", rate, cfg.vfast_max);
                    if cfg.final_min_ms > 0 && cfg.final_fill_ms > 0 {
                        // 设了最短行程：未封顶时速率 ≤ 缺口 ÷ 最短行程；封顶时是缺口 ÷ (650 − 收尾段)。两者取大做上界。
                        let gap_pm = (FULL - sh.disp()) / ONE;
                        let by_min = gap_pm * 1000 / cfg.final_min_ms;
                        let by_cap = gap_pm * 1000 / (FINAL_WINDOW_CAP_MS - cfg.final_fill_ms);
                        assert!(gap_pm == 0 || rate <= by_min.max(by_cap).max(1), "缺口 {}‰ 的补满速率 {} 高过「缺口 ÷ 最短行程 {}」与「缺口 ÷ (帽 − 收尾段) {}」", gap_pm, rate, by_min, by_cap);
                    }
                }
                EventKind::Fail => {
                    if matches!(state_before, State::Running | State::Failed) {
                        fails_expected += 1;
                    }
                    if was_running {
                        frozen = Some((sh.disp(), sh.tc_now()));
                        frozen_alive = true;
                    }
                }
                EventKind::Milestone => {
                    assert!(!(truth_before < FULL && sh.truth() >= FULL), "非终态里程碑把真值置满");
                    if !info {
                        assert_eq!(sh.state(), state_before, "重放/坏里程碑改变了状态机");
                        assert_eq!(sh.truth(), truth_before, "重放/坏里程碑改变了真值");
                    }
                }
                EventKind::Fraction => {
                    if !info {
                        assert_eq!(sh.state(), state_before, "迟到/坏真实量改变了状态机");
                        assert_eq!(sh.truth(), truth_before, "迟到/坏真实量改变了真值");
                    }
                    assert!(sh.truth() < FULL || sh.state() != State::Running || terminal_seen, "真实量在终态前把真值写成满格");
                }
            }
            if info {
                frozen_alive = false;
            }
            assert_eq!(sh.fail_count(), fails_expected, "失败计数（含 Failed 态下的第二次失败）");
            ei += 1;
        }
        let fr = sh.tick(t, bar_w, bar_h);
        if let Some(p) = prev {
            assert!(fr.disp >= p.disp, "显示值回退");
            assert!(fr.tc >= p.tc, "时间曲线回退");
            assert!(fr.px >= p.px, "像素回退");
            assert!(fr.truth >= p.truth, "真值回退");
            if terminal_seen && matches!(fr.state, State::Finishing | State::Done) {
                // 终态后每一帧（Finishing 帧 = 补满速率一拍的结构上界；Done 帧 = 自然到满的末步或到期置满的残量）
                // 不得超过补满速率一拍的量——按实际间隔折算（dt 帽只让步长更小）
                let dt = t.saturating_sub(p.t_ms).max(1);
                let allow = post_terminal_allow_px(sh.final_rate_pm(), dt, bar_w);
                assert!(fr.px as u64 - p.px as u64 <= allow, "终态后一帧跳了 {} px，补满速率一拍只许 {}", fr.px - p.px, allow);
            }
        }
        if fr.state == State::Running {
            let cap = sh.cap_now();
            assert!(fr.disp <= CEIL, "终态前超过 990‰");
            assert!(fr.disp <= fr.truth.max(cap), "显示值越过封顶");
            assert!(fr.tc <= fr.truth.max(cap), "时间曲线越过封顶");
            if cfg.level == Level::EventsOnly {
                assert!(fr.disp <= fr.truth, "L0 显示值越过真值");
            }
            if fr.disp > fr.truth {
                let cur = fr.stage as usize;
                assert!(fr.disp < cum[cur] as u32 * ONE, "时间曲线独自到达下一里程碑");
            }
        }
        if fr.disp == FULL {
            assert!(terminal_seen, "没有终态事件就满格");
        }
        if fr.state == State::Failed || frozen_alive {
            if let Some(f) = frozen {
                assert_eq!((fr.disp, fr.tc), f, "失败后条未冻结");
            }
        }
        if fr.state == State::Done {
            frozen_alive = false;
            if done_t.is_none() {
                done_t = Some(t);
                if cfg.final_fill_ms > 0 {
                    // 窗口 W = min(final_fill_ms + 缺口/vfast, 650)；一拍 + 300 ms 容差（抖动迟醒 140 ms 在内）
                    let w = sh.final_window_ms();
                    assert!(t.saturating_sub(terminal_t) <= w + 300, "终态后未按时到满：{} > {} + 300", t - terminal_t, w);
                }
            }
            assert_eq!(fr.disp, FULL);
        }
        if finishing_seen && fr.state == State::Finishing {
            // Finishing 帧显示值必须 ≥ 进入时的值且 ≤ 满格（结构保证），且按补满速率走
            assert!(fr.disp <= FULL);
        }
        assert_eq!(fr.px, fill_px(fr.disp, bar_w, bar_h));
        if let Some(p) = prev {
            if fr.px > p.px {
                let r = repaint_range(p.px, fr.px, bar_h as u16).expect("range");
                assert!(r.1 - r.0 <= (fr.px - p.px) + bar_h as u16 / 2);
            }
        }
        prev = Some(fr);
    }
    if terminal_seen && ts.last().copied().unwrap_or(0) >= terminal_t + sh.final_window_ms() + 300 {
        assert_eq!(done_t.is_some(), true, "有终态却没到满格（结束必达）");
    }
    let _ = terminal_seen;
}

#[test]
fn rejects_bad_tables_and_configs() {
    let cfg = Config::default();
    assert!(Shaper::new(&[], &[], cfg, 0).is_none());
    assert!(Shaper::new(&[10, 20], &[100], cfg, 0).is_none());
    assert!(Shaper::new(&[10, 5, 1000], &[1, 1, 1], cfg, 0).is_none());
    assert!(Shaper::new(&[10, 20, 999], &[1, 1, 1], cfg, 0).is_none());
    let big: Vec<u16> = (1..=25u16).collect();
    let hi = vec![1u32; 25];
    assert!(Shaper::new(&big, &hi, cfg, 0).is_none());
    assert!(Shaper::new(&[10, 1000], &[1, 1], cfg, 0).is_some());
    // 配置越界：vfast_max = 0（补满窗口的除数）、overrun > vcreep_max、dt_cap = 0、slow_den = 0
    assert!(Shaper::new(&[10, 1000], &[1, 1], Config { vfast_max: 0, ..Config::default() }, 0).is_none());
    assert!(Shaper::new(&[10, 1000], &[1, 1], Config { overrun_rate: 200, ..Config::default() }, 0).is_none());
    assert!(Shaper::new(&[10, 1000], &[1, 1], Config { dt_cap_ms: 0, ..Config::default() }, 0).is_none());
    assert!(Shaper::new(&[10, 1000], &[1, 1], Config { slow_den: 0, ..Config::default() }, 0).is_none());
    // 契约 §7：final_fill_ms 不得 ≥ 窗口帽（行程段为零，速率式子分母为零）
    assert!(Shaper::new(&[10, 1000], &[1, 1], Config { final_fill_ms: FINAL_WINDOW_CAP_MS, ..Config::default() }, 0).is_none());
    assert!(Shaper::new(&[10, 1000], &[1, 1], Config { final_fill_ms: FINAL_WINDOW_CAP_MS - 1, ..Config::default() }, 0).is_some());
    assert!(Shaper::new(&[10, 1000], &[1, 1], Config { vfast_max: Config::MAX_RATE, dt_cap_ms: Config::MAX_DT_MS, ..Config::default() }, 0).is_some());
    assert!(Config::default().validate());
    // validate 是 const fn：对一个字面配置做编译期自检（Default 不是 const，这里手写字面量）
    const LITERAL: Config = Config { level: Level::ProfileAsymptotic, tau_fast_ms: 250, vfast_max: 400, vcreep_max: 150, vcreep_min: 2, tau_creep_floor_ms: 1500, creep_max: 40, tau_l1_ms: 4000, margin: 15, slow_num: 3, slow_den: 2, slow_hi0_ms: 10000, overrun_rate: 1, final_fill_ms: 150, final_min_ms: 0, min_visible_ms: 700, dt_cap_ms: 100 };
    const _: () = assert!(LITERAL.validate(), "default config must validate at compile time");
    assert_eq!(LITERAL, Config::default());
}

#[test]
fn rate_products_stay_far_from_u64() {
    // 最大积：65535 × 256 × 65535 < 2^42（u64 里不靠近 2^64）
    let p = Config::MAX_RATE as u64 * ONE as u64 * Config::MAX_DT_MS as u64;
    assert!(p < (1u64 << 42));
    let cfg = Config { vfast_max: Config::MAX_RATE, vcreep_max: Config::MAX_RATE, dt_cap_ms: Config::MAX_DT_MS, ..Config::default() };
    let mut sh = Shaper::new(&[500, 1000], &[1000, 1000], cfg, 0).unwrap();
    sh.on_event(Event { t_ms: 0, kind: EventKind::Milestone, stage: 0, done: 0, total: 0 });
    for t in [0u32, 65535, 131070, u32::MAX - 10] {
        let fr = sh.tick(t, 4096, 40);
        assert!(fr.disp <= CEIL);
    }
}

#[test]
fn fill_px_is_continuous_and_monotone() {
    assert_eq!(fill_px(0, 761, 40), 0);
    assert_eq!(fill_px(1, 761, 40), 1);
    let mut prev = 0;
    for d in (1..=FULL).step_by(97) {
        let px = fill_px(d, 761, 40);
        assert!(px >= prev);
        assert_eq!(px as u32, ((d as u64 * 761) / FULL as u64).max(1) as u32, "像素 = max(1, floor(disp×宽/满格))");
        prev = px;
    }
    assert_eq!(fill_px(FULL, 761, 40), 761);
    assert_eq!(fill_px(FULL - 1, 4096, 40), 4095);
    assert_eq!(repaint_range(100, 101, 40), Some((80, 101)));
    assert_eq!(repaint_range(5, 6, 40), Some((0, 6)));
    assert_eq!(repaint_range(10, 10, 40), None);
}

#[test]
fn random_streams_keep_invariants_all_levels() {
    let mut rng = Lcg(0x5eed_2026_1129);
    let mut frames_checked = 0u64;
    for _case in 0..300 {
        let (cum, hi, events, _terminal) = random_case(&mut rng);
        let last = events.last().map(|e| e.t_ms).unwrap_or(0);
        let horizon = last + 3000 + if rng.chance(20) { rng.below(40000) as u32 } else { 0 };
        let (bar_w, bar_h) = [(761u32, 40u32), (560, 24), (756, 20), (336, 24)][rng.below(4) as usize];
        let first_frame_ms = if rng.chance(30) { rng.below(3000) as u32 } else { 0 };
        for level in [Level::EventsOnly, Level::CreepBounded, Level::ProfileAsymptotic, Level::ProfileLinear] {
            let ts = if rng.chance(50) { hz(60, horizon) } else { hz(10, horizon) };
            let cfg = Config { level, ..Config::default() };
            check_case(&cum, &hi, &events, &ts, cfg, bar_w, bar_h, first_frame_ms);
            frames_checked += ts.len() as u64;
        }
    }
    assert!(frames_checked > 100_000);
}

#[test]
fn extremes_do_not_overflow() {
    let cfg = Config::default();
    let mut sh = Shaper::new(&[500, 1000], &[1000, 1000], cfg, 0).unwrap();
    sh.on_event(Event { t_ms: 0, kind: EventKind::Milestone, stage: 0, done: 0, total: 0 });
    for t in [0u32, 5000, 5001, 10000, u32::MAX - 10] {
        let fr = sh.tick(t, 761, 40);
        assert!(fr.disp <= CEIL);
    }
    let mut sh = Shaper::new(&[500, 1000], &[1000, 1000], cfg, 0).unwrap();
    sh.on_event(Event { t_ms: 0, kind: EventKind::Fraction, stage: 0, done: (1u64 << 40) - 1, total: 1 << 40 });
    assert!(sh.truth() > 0 && sh.truth() < 500 * ONE);
    let t0 = sh.truth();
    sh.on_event(Event { t_ms: 1, kind: EventKind::Fraction, stage: 0, done: 5, total: 0 });
    sh.on_event(Event { t_ms: 2, kind: EventKind::Fraction, stage: 0, done: 99, total: 10 });
    assert_eq!(sh.truth(), t0, "total = 0 或 done > total 必须拒收（span 的 fail-closed）");
    assert_eq!(sh.rejected(), 2);
    // 先让显示值追上真值（498‰），再终态：缺口 ≈ 502‰ → 窗口 = min(150 + 缺口/400‰/s, 650) = 650（封顶）、
    // 补满速率 = 缺口 ÷ 500 ms ≈ 1004‰/s（按 disp 算，不是按真值）
    let mut t = 2;
    for _ in 0..200 {
        t += 16;
        sh.tick(t, 4096, 40);
    }
    let disp_at_terminal = sh.disp();
    sh.on_event(Event { t_ms: t, kind: EventKind::Terminal, stage: 1, done: 0, total: 0 });
    let gap_pm = (FULL - disp_at_terminal) / ONE;
    assert_eq!(sh.final_window_ms(), (150 + gap_pm * 1000 / 400).min(FINAL_WINDOW_CAP_MS));
    assert_eq!(sh.final_window_ms(), FINAL_WINDOW_CAP_MS, "缺口 > 200‰ 必封顶");
    assert_eq!(sh.final_rate_pm(), gap_pm * 1000 / (FINAL_WINDOW_CAP_MS - 150));
    let t_term = t;
    loop {
        t += 16;
        let fr = sh.tick(t, 4096, 40);
        if fr.state == State::Done {
            assert!(t <= t_term + sh.final_window_ms() + 17, "Done 可比窗口晚一拍");
            assert_eq!(sh.reveal_at(), Some(t.max(700)), "揭幕 = max(done, t0 + 700)");
            break;
        }
    }
}

#[test]
fn first_frame_plus_min_visible_saturates() {
    let cfg = Config::default();
    // t0 缺席以外的极端：first_frame_t 接近 u32 上限，reveal_at 必须饱和而不是 panic/回绕
    let mut sh = Shaper::new(&[1000], &[1000], cfg, u32::MAX - 100).unwrap();
    sh.on_event(Event { t_ms: 0, kind: EventKind::Terminal, stage: 0, done: 0, total: 0 });
    let mut t = 0;
    loop {
        t += 16;
        let fr = sh.tick(t, 761, 40);
        if fr.state == State::Done {
            assert_eq!(sh.reveal_at(), Some(u32::MAX));
            assert_eq!(fr.hold_ms, u32::MAX - t);
            break;
        }
    }
    // t0 晚于首拍（倒挂）：最短可见从 t0 起算
    let mut sh = Shaper::new(&[500, 1000], &[1000, 1000], cfg, 5000).unwrap();
    sh.on_event(Event { t_ms: 0, kind: EventKind::Terminal, stage: 1, done: 0, total: 0 });
    let mut t = 0;
    loop {
        t += 16;
        let fr = sh.tick(t, 761, 40);
        if fr.state == State::Done {
            assert_eq!(sh.reveal_at(), Some(5700));
            assert_eq!(fr.hold_ms, 5700 - t);
            break;
        }
    }
}

#[test]
fn fail_freezes_until_a_real_event() {
    let cfg = Config::default();
    let mut sh = Shaper::new(&[100, 600, 1000], &[1000; 3], cfg, 0).unwrap();
    sh.on_event(Event { t_ms: 0, kind: EventKind::Milestone, stage: 0, done: 0, total: 0 });
    for t in (16..800).step_by(16) {
        sh.tick(t, 761, 40);
    }
    sh.on_event(Event { t_ms: 800, kind: EventKind::Fail, stage: 1, done: 0, total: 0 });
    let d0 = sh.disp();
    assert_eq!(sh.state(), State::Failed);
    for t in (816..20000).step_by(16) {
        let fr = sh.tick(t, 761, 40);
        assert_eq!(fr.disp, d0, "失败后条动了");
    }
    // 时间曲线也冻结；真事件解除
    sh.on_event(Event { t_ms: 20000, kind: EventKind::Milestone, stage: 1, done: 0, total: 0 });
    assert_eq!(sh.state(), State::Running);
    let mut moved = false;
    for t in (20016..21000).step_by(16) {
        let fr = sh.tick(t, 761, 40);
        moved |= fr.disp > d0;
    }
    assert!(moved, "真实事件到达后条应续走");
}

#[test]
fn fail_not_unfrozen_by_replay_pseudo_or_stale_fraction() {
    let cfg = Config::default();
    let cum: [u16; 12] = [1, 2, 3, 9, 10, 18, 19, 20, 594, 595, 998, 1000];
    let hi: [u32; 12] = [12, 57, 7, 185, 0, 270, 6, 0, 17688, 55, 12438, 84];
    for ev in [
        Event { t_ms: 2000, kind: EventKind::Milestone, stage: 5, done: 0, total: 0 },   // 重放旧里程碑（i < cur）
        Event { t_ms: 2000, kind: EventKind::Milestone, stage: u8::MAX, done: 0, total: 0 }, // 首帧伪事件
        Event { t_ms: 2000, kind: EventKind::Fraction, stage: 8, done: 1, total: 1609220 }, // 迟到真实量（new ≤ truth）
        Event { t_ms: 2000, kind: EventKind::Fail, stage: 8, done: 0, total: 0 },         // 重复失败
    ] {
        let mut sh = Shaper::new(&cum, &hi, cfg, 0).unwrap();
        sh.on_event(Event { t_ms: 0, kind: EventKind::Milestone, stage: 7, done: 0, total: 0 });
        for t in (16..1000).step_by(16) {
            sh.tick(t, 761, 40);
        }
        sh.on_event(Event { t_ms: 1000, kind: EventKind::Fail, stage: 8, done: 0, total: 0 });
        let d0 = sh.disp();
        sh.on_event(ev);
        assert_eq!(sh.state(), State::Failed, "非新信息事件解除了冻结");
        for t in (1016..3000).step_by(16) {
            let fr = sh.tick(t, 761, 40);
            assert_eq!(fr.disp, d0, "冻结被解除后条动了");
        }
        if ev.kind == EventKind::Fail {
            assert_eq!(sh.fail_count(), 2, "Failed 态下第二次失败要计数");
        }
    }
    // 终态与 i ≥ cur 的里程碑、使真值增大的当前段真实量才解除
    for ev in [
        Event { t_ms: 2000, kind: EventKind::Milestone, stage: 8, done: 0, total: 0 },
        Event { t_ms: 2000, kind: EventKind::Fraction, stage: 8, done: 804610, total: 1609220 },   // 半段：真值确实增大
    ] {
        let mut sh = Shaper::new(&cum, &hi, cfg, 0).unwrap();
        sh.on_event(Event { t_ms: 0, kind: EventKind::Milestone, stage: 7, done: 0, total: 0 });
        sh.on_event(Event { t_ms: 1000, kind: EventKind::Fail, stage: 8, done: 0, total: 0 });
        sh.on_event(ev);
        assert_eq!(sh.state(), State::Running);
    }
}

#[test]
fn rejects_last_stage_milestone_and_bad_fractions() {
    let cfg = Config::default();
    let cum: [u16; 12] = [1, 2, 3, 9, 10, 18, 19, 20, 594, 595, 998, 1000];
    let hi: [u32; 12] = [12, 57, 7, 185, 0, 270, 6, 0, 17688, 55, 12438, 84];
    // M11（= n−1）以里程碑类别到达：拒收，真值停在 998‰
    let mut sh = Shaper::new(&cum, &hi, cfg, 0).unwrap();
    sh.on_event(Event { t_ms: 0, kind: EventKind::Milestone, stage: 9, done: 0, total: 0 });
    sh.on_event(Event { t_ms: 100, kind: EventKind::Milestone, stage: 10, done: 0, total: 0 });
    sh.on_event(Event { t_ms: 200, kind: EventKind::Milestone, stage: 11, done: 0, total: 0 });
    assert_eq!(sh.truth(), 998 * ONE);
    assert_eq!(sh.rejected(), 1);
    let mut last = None;
    for t in (216..5000).step_by(16) {
        last = Some(sh.tick(t, 761, 40));
    }
    assert_eq!(last.unwrap().disp, CEIL, "显示卡在 990 上限，永不补满");
    // 越界 M12：拒收（Python 旧版夹到 n−1 → 1000‰，Rust 旧版 return；现在两边都拒收并计数）
    let mut sh = Shaper::new(&cum, &hi, cfg, 0).unwrap();
    sh.on_event(Event { t_ms: 0, kind: EventKind::Milestone, stage: 12, done: 0, total: 0 });
    assert_eq!(sh.truth(), 0);
    assert_eq!(sh.rejected(), 1);
    // total = 0 / done > total：拒收，不记整段完成
    let mut sh = Shaper::new(&cum, &hi, cfg, 0).unwrap();
    sh.on_event(Event { t_ms: 0, kind: EventKind::Milestone, stage: 9, done: 0, total: 0 });
    sh.on_event(Event { t_ms: 10, kind: EventKind::Fraction, stage: 10, done: 7, total: 0 });
    assert_eq!(sh.truth(), 595 * ONE);
    sh.on_event(Event { t_ms: 20, kind: EventKind::Fraction, stage: 10, done: 99, total: 10 });
    assert_eq!(sh.truth(), 595 * ONE);
    // 末格的真实量：拒收（末格的完成就是终态事件）
    sh.on_event(Event { t_ms: 30, kind: EventKind::Fraction, stage: 11, done: 1, total: 1 });
    assert_eq!(sh.truth(), 595 * ONE);
    assert_eq!(sh.rejected(), 3);
    // 当前段的真实量（cur = 10 时来 stage 10 的半段）：接受，真值增大但到不了 cum[10]
    sh.on_event(Event { t_ms: 40, kind: EventKind::Fraction, stage: 10, done: 804610, total: 1609220 });
    assert!(sh.truth() > 595 * ONE && sh.truth() < 998 * ONE);
    // 1/1609220 低于 Q8 分辨率（f = 0）：接受但不带来新信息，真值不动
    let t_mid = sh.truth();
    sh.on_event(Event { t_ms: 41, kind: EventKind::Fraction, stage: 10, done: 1, total: 1609220 });
    assert_eq!(sh.truth(), t_mid);
    // 乱序：cur = 8 时来 stage 10 的真实量：拒收，真值不得越过 GFX ok / LAUNCH v=1
    let mut sh = Shaper::new(&cum, &hi, cfg, 0).unwrap();
    sh.on_event(Event { t_ms: 0, kind: EventKind::Milestone, stage: 7, done: 0, total: 0 });
    sh.on_event(Event { t_ms: 10, kind: EventKind::Fraction, stage: 10, done: 1, total: 1609220 });
    assert_eq!(sh.truth(), 20 * ONE);
    assert_eq!(sh.rejected(), 1);
}

#[test]
fn slow_flag_persists_while_parked_and_works_for_hi0() {
    let cfg = Config::default();
    // 段 8（gfxprobe，hi = 17688）慢三倍：超限期间 tc 触封顶后旗仍置位
    let cum: [u16; 12] = [1, 2, 3, 9, 10, 18, 19, 20, 594, 595, 998, 1000];
    let hi: [u32; 12] = [12, 57, 7, 185, 0, 270, 6, 0, 17688, 55, 12438, 84];
    let mut sh = Shaper::new(&cum, &hi, cfg, 0).unwrap();
    sh.on_event(Event { t_ms: 0, kind: EventKind::Milestone, stage: 7, done: 0, total: 0 });
    let mut parked_frames = 0;
    let mut parked_slow = 0;
    let mut prev_tc = 0;
    for t in (16..50000u32).step_by(16) {
        let fr = sh.tick(t, 761, 40);
        if t > 17688 * 3 / 2 && fr.tc == prev_tc {
            parked_frames += 1;
            parked_slow += fr.slow as u32;
        }
        prev_tc = fr.tc;
    }
    assert!(parked_frames > 1000, "应在封顶上停住（{}）", parked_frames);
    assert_eq!(parked_frames, parked_slow, "停住期间慢段旗被清零");
    // hi = 0 的段（kernel.sched，hi = 0）卡 30 秒：15 秒后置旗（slow_hi0_ms = 10 s × 1.5）
    let mut sh = Shaper::new(&cum, &hi, cfg, 0).unwrap();
    sh.on_event(Event { t_ms: 0, kind: EventKind::Milestone, stage: 3, done: 0, total: 0 });
    let mut first_slow = None;
    for t in (16..30000u32).step_by(16) {
        let fr = sh.tick(t, 761, 40);
        if fr.slow && first_slow.is_none() {
            first_slow = Some(t);
        }
    }
    let f = first_slow.expect("hi=0 段卡住也要置旗");
    assert!(f > 15000 && f <= 15016 + 16);
}

/// 解析场景文件（`fixtures/*.ev`：`t_ms kind stage done total`，stage = −1 编成 255）。
fn parse_events(scn: &str) -> Vec<Event> {
    let mut events = Vec::new();
    for l in scn.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 3 {
            continue;
        }
        let kind = match f[1] { "1" => EventKind::Milestone, "2" => EventKind::Fraction, "3" => EventKind::Fail, _ => EventKind::Terminal };
        let st: i32 = f[2].parse().unwrap_or(-1);
        events.push(Event {
            t_ms: f[0].parse().unwrap(),
            kind,
            stage: if st < 0 { u8::MAX } else { st as u8 },
            done: f.get(3).map(|x| x.parse().unwrap_or(0)).unwrap_or(0),
            total: f.get(4).map(|x| x.parse().unwrap_or(0)).unwrap_or(0),
        });
    }
    events.sort_by_key(|e| e.t_ms);
    events
}

/// 60 Hz 回放到 Done（事件按时刻喂入、每拍画一次；与 ev/algo 的 replay.py hz60 同构）。
/// 返回 (帧序列, 终态时刻, 终态时的窗口, 终态时的补满速率)。
fn replay_hz60(cum: &[u16], hi: &[u32], cfg: Config, first_frame_ms: u32, events: &[Event]) -> (Vec<Frame>, Option<u32>, u32, u32) {
    let mut events = events.to_vec();
    events.sort_by_key(|e| e.t_ms);
    let horizon = events.last().map(|e| e.t_ms).unwrap_or(0) + 5000;
    let mut sh = Shaper::new(cum, &hi, cfg, first_frame_ms).unwrap();
    let mut ei = 0;
    let mut frames = Vec::new();
    let (mut t_term, mut window, mut rate) = (None, 0, 0);
    let mut k = 0u64;
    loop {
        let t = ((k * 1000 + 30) / 60) as u32; // round(k × 1000 / 60)
        k += 1;
        while ei < events.len() && events[ei].t_ms <= t {
            sh.on_event(events[ei]);
            if events[ei].kind == EventKind::Terminal {
                t_term = Some(events[ei].t_ms);
                window = sh.final_window_ms();
                rate = sh.final_rate_pm();
            }
            ei += 1;
        }
        let fr = sh.tick(t, 761, 40);
        let done = fr.state == State::Done;
        frames.push(fr);
        if done || t > horizon {
            break;
        }
    }
    (frames, t_term, window, rate)
}

/// 把 fixtures 里的一个场景按 60 Hz 跑到 Done，返回 (终态前一帧 disp, 终态后每帧步进 px 的最大值,
/// Done 帧跳变 px, done − terminal)；终态后每一帧都先过「补满速率一拍」的结构上界。
struct FastBoot {
    disp_at_terminal: u32,
    max_post_step: u16,
    done_jump: u16,
    done_minus_terminal: u32,
}

macro_rules! fast_boot {
    ($scn:expr) => {{
        let tab = include_str!(concat!("../fixtures/", $scn, ".tab"));
        let cum: Vec<u16> = tab.lines().next().unwrap().split_whitespace().map(|x| x.parse().unwrap()).collect();
        let hi: Vec<u32> = tab.lines().nth(1).unwrap().split_whitespace().map(|x| x.parse().unwrap()).collect();
        let events = parse_events(include_str!(concat!("../fixtures/", $scn, ".ev")));
        let cfg = Config::default();
        let (frames, t_term, window, _rate) = replay_hz60(&cum, &hi, cfg, 0, &events);
        let t_term = t_term.expect("terminal");
        let di = frames.iter().position(|f| f.state == State::Done).expect("done");
        let lr = frames[..di].iter().rposition(|f| f.state == State::Running).expect("running frames before done");
        let disp_at_terminal = frames[lr].disp;
        let mut max_post_step = 0u16;
        for w in frames[lr..=di].windows(2) {
            let (a, b) = (w[0], w[1]);
            let step = b.px - a.px;
            let dt = b.t_ms.saturating_sub(a.t_ms).max(1);
            let allow = post_terminal_allow_px(final_rate_pm(FULL - disp_at_terminal, &cfg), dt, 761);
            assert!(step as u64 <= allow, "{}: 终态后一帧 {} px 超过补满速率一拍 {} px", $scn, step, allow);
            max_post_step = max_post_step.max(step);
        }
        assert!(frames[di].t_ms <= t_term + window + 17, "{}: Done 可比窗口晚一拍", $scn);
        assert!(di - lr >= 2, "{}: 应有 Finishing 帧", $scn);
        FastBoot {
            disp_at_terminal,
            max_post_step,
            done_jump: frames[di].px.saturating_sub(frames[di - 1].px),
            done_minus_terminal: frames[di].t_ms - t_term,
        }
    }};
}

#[test]
fn final_fill_has_no_jump_on_fast_boots() {
    // 3 秒形（fixtures/fast3：同一事件流压缩到 3 秒）：终态时 disp ≈ 609‰，缺口 ≈ 391‰ → 150 + 977 > 650 →
    // 窗口封顶 650、速率 = 缺口 ÷ 500 ≈ 782‰/s；终态后每帧 ≤ 速率一拍（约 11 px），Done 帧跳 1 px，Done 不晚于窗口一拍
    let fb = fast_boot!("fast3");
    let gap_pm = (FULL - fb.disp_at_terminal) / ONE;
    assert!(gap_pm > 200, "3 秒形缺口应超过封顶阈值（{}‰）", gap_pm);
    assert!(fb.done_minus_terminal <= FINAL_WINDOW_CAP_MS + 17, "Done − terminal = {}", fb.done_minus_terminal);
    assert!(fb.done_jump <= 1, "Done 帧跳了 {} px", fb.done_jump);
    let rate = gap_pm * 1000 / (FINAL_WINDOW_CAP_MS - 150);
    assert_eq!(final_window_ms(FULL - fb.disp_at_terminal, &Config::default()), FINAL_WINDOW_CAP_MS);
    assert_eq!(final_rate_pm(FULL - fb.disp_at_terminal, &Config::default()), rate);
    let allow17 = post_terminal_allow_px(rate, 17, 761);
    assert!(fb.max_post_step as u64 <= allow17, "终态后最大步进 {} px > 上界 {}", fb.max_post_step, allow17);
    assert!(fb.max_post_step <= 13, "终态后最大步进 {} px", fb.max_post_step);
    // 36 秒形（fixtures/hvf-prod：缺口 29‰ → 窗口 222 不封顶、速率仍 400‰/s）：终态后每帧 ≤ 6 px，与修订前一致
    let fb = fast_boot!("hvf-prod");
    let gap_pm36 = (FULL - fb.disp_at_terminal) / ONE;
    assert!(gap_pm36 <= 200);
    assert_eq!(final_window_ms(FULL - fb.disp_at_terminal, &Config::default()), 150 + gap_pm36 * 1000 / 400);
    assert_eq!(final_rate_pm(FULL - fb.disp_at_terminal, &Config::default()), 400);
    assert_eq!(final_window_ms(FULL - fb.disp_at_terminal, &Config::default()), 222);
    // 像素地板（补满每拍至少 1 像素）之后条看着满了就算满：36 秒形的揭幕从 231 ms 提前到 148 ms，
    // 补满期间每帧仍不超过限速一拍、Done 帧只跳 1 像素。
    assert_eq!(fb.done_minus_terminal, 148, "36 秒形终态→揭幕");
    assert!(fb.max_post_step <= 6, "不封顶路径终态后最大步进 {} px（修订前 ≤ 6）", fb.max_post_step);
    assert!(fb.done_jump <= 1);
    // 立即置满（final_fill_ms = 0）：窗口 0，首拍即满——跳变 = 缺口本身（这是已知代价，§4.5）
    let mut sh = Shaper::new(&[10, 1000], &[1, 1], Config { final_fill_ms: 0, ..Config::default() }, 0).unwrap();
    sh.on_event(Event { t_ms: 0, kind: EventKind::Milestone, stage: 0, done: 0, total: 0 });
    sh.on_event(Event { t_ms: 3000, kind: EventKind::Terminal, stage: 1, done: 0, total: 0 });
    assert_eq!(sh.final_window_ms(), 0);
    assert_eq!(sh.final_rate_pm(), 400, "立即置满没有窗口，速率报 vfast_max");
    let fr = sh.tick(3016, 761, 40);
    assert_eq!(fr.state, State::Done);
}

#[test]
fn final_window_is_capped_at_650_ms() {
    let cfg = Config::default();
    // 窗口 = min(150 + 缺口/400, 650)：缺口 ≤ 200‰ 不封顶（与修订前逐位一致），> 200‰ 钉在 650
    assert_eq!(final_window_ms(0, &cfg), 150);
    assert_eq!(final_window_ms(30 * ONE, &cfg), 225);
    assert_eq!(final_window_ms(200 * ONE, &cfg), 650);
    assert_eq!(final_window_ms(201 * ONE, &cfg), 650);
    assert_eq!(final_window_ms(895 * ONE, &cfg), 650);
    assert_eq!(final_window_ms(FULL, &cfg), 650);
    // 速率 = 缺口 ÷ (W − 150)：未封顶 = vfast_max；封顶 = 缺口 ÷ 500（201‰ → 402，895‰ → 1790）
    assert_eq!(final_rate_pm(0, &cfg), 400);
    assert_eq!(final_rate_pm(200 * ONE, &cfg), 400);
    assert_eq!(final_rate_pm(201 * ONE, &cfg), 402);
    assert_eq!(final_rate_pm(895 * ONE, &cfg), 1790);
    assert_eq!(final_rate_pm(FULL, &cfg), 2000);
    // 立即置满：窗口 0，速率报 vfast_max
    let z = Config { final_fill_ms: 0, ..Config::default() };
    assert_eq!(final_window_ms(895 * ONE, &z), 0);
    assert_eq!(final_rate_pm(895 * ONE, &z), 400);
    // 行程段极短（final_fill_ms = 649 → 行程 1 ms）：速率封在 MAX_RATE，rate_step 的 u32 商不溢
    let s = Config { final_fill_ms: FINAL_WINDOW_CAP_MS - 1, ..Config::default() };
    assert_eq!(final_rate_pm(895 * ONE, &s), Config::MAX_RATE);
    // 配置校验：final_fill_ms ≥ 帽不合法（Shaper::new 拒收）
    assert!(!Config { final_fill_ms: FINAL_WINDOW_CAP_MS, ..Config::default() }.validate());
    assert!(!Config { final_fill_ms: u32::MAX, ..Config::default() }.validate());
    assert!(Config { final_fill_ms: FINAL_WINDOW_CAP_MS - 1, ..Config::default() }.validate());
    assert!(Config { final_fill_ms: 0, ..Config::default() }.validate());
}

#[test]
fn fast_boot_post_terminal_step_is_bounded() {
    // 契约 §7：快机形（0.5 秒到桌面，fixtures/fast05）终态后每帧步进有上界——上界 = 补满速率 × 一拍；
    // 没有「一帧几百像素」的跳（立即置满的对照是 682 px）
    let fb = fast_boot!("fast05");
    let gap_pm = (FULL - fb.disp_at_terminal) / ONE;
    assert!(gap_pm > 800, "0.5 秒形缺口应 > 800‰（{}‰）", gap_pm);
    let rate = final_rate_pm(FULL - fb.disp_at_terminal, &Config::default());
    assert_eq!(rate, gap_pm * 1000 / 500);
    assert_eq!((gap_pm, rate), (894, 1788), "fast05 终态缺口 894‰（disp 105‰ 的地板）→ 1788‰/s");
    // 60 Hz 下一拍 16/17 ms：1790‰/s × 17 ms ≈ 30‰ ≈ 23 px
    let allow = post_terminal_allow_px(rate, 17, 761);
    assert!(fb.max_post_step as u64 <= allow, "终态后最大步进 {} px > 上界 {}", fb.max_post_step, allow);
    assert!(fb.max_post_step >= 15, "补满应按速率逐帧推进（{} px/帧），而不是一帧跳完", fb.max_post_step);
    assert!(fb.done_jump <= 1, "Done 帧跳了 {} px", fb.done_jump);
    // 封顶窗口是上限不是下限：补满按速率逐帧推进（上一行），条看着满了（像素地板）就提前到 Done。
    assert!(fb.done_minus_terminal >= 150, "补满不足窗口的固定部分就结束了：{}", fb.done_minus_terminal);
    assert!(fb.done_minus_terminal <= FINAL_WINDOW_CAP_MS + 17, "揭幕 {}", fb.done_minus_terminal);
    // 迟醒一拍（dt 帽 100 ms）：步进仍 ≤ 速率 × 实际间隔
    let cum: [u16; 12] = [1, 2, 3, 9, 10, 18, 19, 20, 594, 595, 998, 1000];
    let hi: [u32; 12] = [12, 57, 7, 185, 0, 270, 6, 0, 17688, 55, 12438, 84];
    let evs = parse_events(include_str!("../fixtures/fast05.ev"));
    let mut sh = Shaper::new(&cum, &hi, Config::default(), 0).unwrap();
    let mut ei = 0;
    let mut prev = None;
    for k in 0..=30u64 {
        let t = ((k * 1000 + 30) / 60) as u32;
        while ei < evs.len() && evs[ei].t_ms <= t {
            sh.on_event(evs[ei]);
            ei += 1;
        }
        prev = Some(sh.tick(t, 761, 40));
    }
    let prev = prev.unwrap();
    assert_eq!((prev.t_ms, prev.state), (500, State::Finishing), "终态在 t=500 的拍上喂入");
    let fr = sh.tick(640, 761, 40); // 迟醒 140 ms（dt 被帽在 100）
    assert_eq!(fr.state, State::Finishing);
    assert!((fr.px - prev.px) as u64 <= post_terminal_allow_px(sh.final_rate_pm(), 140, 761));
    let prev = fr;
    let fr = sh.tick(656, 761, 40);
    assert!((fr.px - prev.px) as u64 <= post_terminal_allow_px(sh.final_rate_pm(), 16, 761));
}

/// 表长上限盖得住契约 §6.1 的阶段词表（生产形 20 格、自检形 21 格），再留余量；超出上限的表
/// fail-closed 拒收（返回 None）。
#[test]
fn max_stages_covers_the_contract_vocabulary() {
    assert_eq!(MAX_STAGES, 24);
    let cfg = Config::default();
    for n in [1usize, 12, 16, 20, 21, 24] {
        let cum: Vec<u16> = (1..n as u16).chain([1000]).collect();
        let hi = vec![1u32; n];
        assert!(Shaper::new(&cum, &hi, cfg, 0).is_some(), "{} 格表应可用", n);
        assert!(Profile::cumulative_from(&vec![1u32; n]).is_some(), "{} 段的表生成器应可用", n);
    }
    let cum: Vec<u16> = (1..=25u16).collect();
    let hi = vec![1u32; 25];
    assert!(Shaper::new(&cum, &hi, cfg, 0).is_none(), "25 格表应拒收");
    assert!(Profile::cumulative_from(&[1u32; 25]).is_none());
}

#[test]
fn profile_learns_with_outlier_cap_and_tables_sum_to_one_thousand() {
    let mut p = Profile::default();
    p.update(&[12, 57, 7, 185, 0, 270, 6, 0, 17688, 55, 12438, 84]);
    let cum = Profile::cumulative_from(&p.ema_ms[..12]).unwrap();
    let cum = &cum[..12];
    assert_eq!(cum[11], 1000);
    assert!(cum.windows(2).all(|w| w[0] < w[1]));
    let sum_ok = (0..12).fold(0u32, |s, i| s + if i == 0 { cum[0] as u32 } else { (cum[i] - cum[i - 1]) as u32 });
    assert_eq!(sum_ok, 1000);
    p.update(&[12, 57, 7, 185, 0, 270, 6, 0, 17688, 55, 12438, 84]);
    // 一次离群靴（字库段 137588 ms）：帽 = max(3 × ema, ema + 5 s) = 37314，不是 137588
    p.update(&[12, 57, 7, 185, 0, 270, 6, 0, 17688, 55, 137588, 84]);
    assert_eq!(p.hi_ms[10], 3 * 12438);
    assert_eq!(p.ema_ms[10], (12438 + 3 * 12438 + 1) / 2);
    // 真正变慢（连续离群靴）：ema 逐靴翻倍逼近，帽随之抬高，第 3 靴起 hi 到位
    p.update(&[12, 57, 7, 185, 0, 270, 6, 0, 17688, 55, 137588, 84]);
    p.update(&[12, 57, 7, 185, 0, 270, 6, 0, 17688, 55, 137588, 84]);
    assert_eq!(p.hi_ms[10], 137588);
    assert!(Profile::cumulative_from(&[0, 0, 0]).is_none());
    assert!(Profile::cumulative_from(&[]).is_none());
}

#[test]
fn table_generator_matches_python_fixtures() {
    // .dur（段时长）→ Rust 算表，必须等于 Python 写出的 .tab 首行（最大余数法：raw mod 1000、并列取小下标）
    macro_rules! check_tab {
        ($scn:expr) => {{
            let dur = include_str!(concat!("../fixtures/", $scn, ".dur"));
            let tab = include_str!(concat!("../fixtures/", $scn, ".tab"));
            let d: Vec<u32> = dur.split_whitespace().map(|x| x.parse().unwrap()).collect();
            let py_cum: Vec<u16> = tab.lines().next().unwrap().split_whitespace().map(|x| x.parse().unwrap()).collect();
            let rs_cum = Profile::cumulative_from(&d).unwrap();
            assert_eq!(&rs_cum[..d.len()], &py_cum[..], "{}: 表生成器与 Python 分叉", $scn);
        }};
    }
    check_tab!("hvf-prod");
    check_tab!("tcg-prod");
    check_tab!("hvf-ktest-full");
    check_tab!("hvf-ktest-14s");
    check_tab!("slow3x");
    check_tab!("fast3");
    check_tab!("fast05");
    check_tab!("first-boot");
    check_tab!("fail-norecovery");
    check_tab!("fail-recover");
    check_tab!("smoke-800x600");
    // 评审 tabgen 的三组分歧样例（out-tabgen.txt）：整数 µ‰ + raw mod 1000 + 并列取小下标
    // 第一、二组等于评审的 py 列；第三组并列多，取小下标后是 [67,…]（评审的 py 列是并列取大下标的旧 Python）
    let c = Profile::cumulative_from(&[37, 3, 36, 37, 25, 3]).unwrap();
    assert_eq!(&c[..6], &[263, 284, 539, 802, 979, 1000]);
    let c = Profile::cumulative_from(&[12937, 1582, 2373, 17559, 3084, 11982, 19096, 1900]).unwrap();
    assert_eq!(&c[..8], &[183, 205, 239, 488, 532, 702, 973, 1000]);
    let c = Profile::cumulative_from(&[1, 1, 1, 0, 3, 1, 3, 2, 1, 2]).unwrap();
    assert_eq!(&c[..10], &[67, 134, 201, 202, 402, 468, 668, 801, 867, 1000]);
    let c = Profile::cumulative_from(&[34, 27, 49, 20, 29, 37]).unwrap();
    assert_eq!(&c[..6], &[173, 311, 561, 663, 811, 1000]);
}

#[test]
fn profile_record_roundtrip_size_and_corruption() {
    assert_eq!(std::mem::size_of::<ProfileRecord>(), ProfileRecord::SIZE);
    assert_eq!(ProfileRecord::SIZE, 228);
    let mut p = Profile::default();
    p.update(&[12, 57, 7, 185, 0, 270, 6, 0, 17688, 55, 12438, 84]);
    p.update(&[12, 57, 7, 185, 0, 270, 6, 0, 17688, 55, 137588, 84]);
    let rec = ProfileRecord::from_profile(&p);
    let back = rec.to_profile().expect("roundtrip");
    assert_eq!(back, p);
    // 撕裂写：任一字节翻转 → 校验和拒收
    let mut bytes = [0u8; ProfileRecord::SIZE];
    bytes[..4].copy_from_slice(&rec.magic.to_le_bytes());
    let raw: *const ProfileRecord = &rec;
    unsafe { std::ptr::copy_nonoverlapping(raw as *const u8, bytes.as_mut_ptr(), ProfileRecord::SIZE) };
    for i in [0usize, 5, 11, 12, 20, 60, 100, 160, 200, 227] {
        let mut b = bytes;
        b[i] ^= 0x01;
        let r = unsafe { std::ptr::read_unaligned(b.as_ptr() as *const ProfileRecord) };
        assert!(r.to_profile().is_none(), "字节 {} 翻转后仍被接受", i);
    }
    // 范围检查：ema 超过 1 小时 → 拒收；n_stages 之外非零 → 拒收
    let mut bad = rec;
    bad.ema_ms[10] = PROFILE_MAX_MS + 1;
    bad.checksum = bad_compute(&bad);
    assert!(bad.to_profile().is_none());
    let mut bad = rec;
    bad.count[15] = 1;
    bad.checksum = bad_compute(&bad);
    assert!(bad.to_profile().is_none());
    let mut bad = rec;
    bad.version = 2;
    assert!(bad.to_profile().is_none());
    let mut bad = rec;
    bad.magic = 0;
    assert!(bad.to_profile().is_none());
    let mut bad = rec;
    bad.n_stages = 0;
    bad.checksum = bad_compute(&bad);
    assert!(bad.to_profile().is_none());
    // 全零（从未写过）→ 拒收（magic 不对）→ 调用方退缺省表
    let zero = ProfileRecord { magic: 0, version: 0, n_stages: 0, boots: 0, checksum: 0, count: [0; 24], ema_ms: [0; 24], hi_ms: [0; 24] };
    assert!(zero.to_profile().is_none());
}

fn bad_compute(r: &ProfileRecord) -> u32 {
    // 复刻校验和以便构造「校验和对、范围错」的记录（私有函数的测试替身）
    const CW: usize = MAX_STAGES / 2;
    let mut w = [0u16; CW + 4 * MAX_STAGES];
    for i in 0..CW {
        w[i] = u16::from_le_bytes([r.count[2 * i], r.count[2 * i + 1]]);
    }
    for i in 0..MAX_STAGES {
        let e = r.ema_ms[i].to_le_bytes();
        let h = r.hi_ms[i].to_le_bytes();
        w[CW + 2 * i] = u16::from_le_bytes([e[0], e[1]]);
        w[CW + 2 * i + 1] = u16::from_le_bytes([e[2], e[3]]);
        w[CW + 2 * MAX_STAGES + 2 * i] = u16::from_le_bytes([h[0], h[1]]);
        w[CW + 2 * MAX_STAGES + 2 * i + 1] = u16::from_le_bytes([h[2], h[3]]);
    }
    let (mut s1, mut s2) = (0u32, 0u32);
    for x in w {
        s1 = (s1 + x as u32) % 65535;
        s2 = (s2 + s1) % 65535;
    }
    (s2 << 16) | s1
}

// ---- 与 Python 参考实现逐帧钉板（ev/algo/crosscheck.py 产出的 .pytrace，八列；fixtures/ 随入库）----
macro_rules! pin_trace {
    ($fname:ident, $scn:expr) => {
        #[test]
        fn $fname() {
            let scn = include_str!(concat!("../fixtures/", $scn, ".ev"));
            let tab = include_str!(concat!("../fixtures/", $scn, ".tab"));
            let py = include_str!(concat!("../fixtures/", $scn, ".pytrace"));
            let mut tl = tab.lines();
            let cum: Vec<u16> = tl.next().unwrap().split_whitespace().map(|x| x.parse().unwrap()).collect();
            let hi: Vec<u32> = tl.next().unwrap().split_whitespace().map(|x| x.parse().unwrap()).collect();
            let mut events = Vec::new();
            for l in scn.lines() {
                let f: Vec<&str> = l.split_whitespace().collect();
                if f.len() < 3 {
                    continue;
                }
                let kind = match f[1] { "1" => EventKind::Milestone, "2" => EventKind::Fraction, "3" => EventKind::Fail, _ => EventKind::Terminal };
                let st: i32 = f[2].parse().unwrap_or(-1);
                events.push(Event { t_ms: f[0].parse().unwrap(), kind, stage: if st < 0 { u8::MAX } else { st as u8 }, done: f.get(3).map(|x| x.parse().unwrap_or(0)).unwrap_or(0), total: f.get(4).map(|x| x.parse().unwrap_or(0)).unwrap_or(0) });
            }
            events.sort_by_key(|e| e.t_ms);
            let mut pl = py.lines();
            let hdr: Vec<u32> = pl.next().unwrap().split_whitespace().map(|x| x.parse().unwrap()).collect();
            // 头：bar_w bar_h min_visible_ms first_frame_ms final_fill_ms vcreep_min level
            let cfg = Config { min_visible_ms: hdr[2], final_fill_ms: hdr[4], vcreep_min: hdr[5], level: match hdr[6] { 0 => Level::EventsOnly, 1 => Level::CreepBounded, 3 => Level::ProfileLinear, _ => Level::ProfileAsymptotic }, ..Config::default() };
            let mut sh = Shaper::new(&cum, &hi, cfg, hdr[3]).unwrap();
            let mut ei = 0;
            let mut n = 0usize;
            for l in pl {
                let p: Vec<u32> = l.split('\t').map(|x| x.parse().unwrap()).collect();
                let t = p[0];
                while ei < events.len() && events[ei].t_ms <= t {
                    sh.on_event(events[ei]);
                    ei += 1;
                }
                let fr = sh.tick(t, hdr[0], hdr[1]);
                assert_eq!((fr.t_ms, fr.state as u32, fr.stage as u32, fr.truth, fr.tc, fr.disp, fr.px as u32, fr.dwell_ms),
                           (p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]),
                           "{}: 第 {} 帧与 Python 不一致（rs={:?} py={:?}）", $scn, n,
                           (fr.t_ms, fr.state as u32, fr.stage as u8, fr.truth, fr.tc, fr.disp, fr.px, fr.dwell_ms),
                           (p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]));
                n += 1;
                if fr.state == State::Done {
                    break;
                }
            }
            assert!(n > 10, "{}: 轨迹太短", $scn);
        }
    };
}

pin_trace!(pin_hvf_prod, "hvf-prod");
pin_trace!(pin_tcg_prod, "tcg-prod");
pin_trace!(pin_hvf_ktest_full, "hvf-ktest-full");
pin_trace!(pin_hvf_ktest_14s, "hvf-ktest-14s");
pin_trace!(pin_first_boot, "first-boot");
pin_trace!(pin_slow3x, "slow3x");
pin_trace!(pin_fail_norecovery, "fail-norecovery");
pin_trace!(pin_fail_recover, "fail-recover");
pin_trace!(pin_fast3, "fast3");
pin_trace!(pin_fast05, "fast05");
pin_trace!(pin_fast05_t0, "fast05-t0");
pin_trace!(pin_smoke_800x600, "smoke-800x600");

/// 钉板覆盖面：同一套 fixtures 里既有封顶窗口的快机形（fast3/fast05/fast05-t0：窗口 650、速率高于追赶限速）
/// 也有不封顶的 36 秒形（hvf-prod：窗口 222、速率 400）——契约 §7 修订的两条路径都被 Python 轨迹钉死。
#[test]
fn pinned_fixtures_cover_capped_and_uncapped_windows() {
    macro_rules! window_of {
        ($scn:expr) => {{
            let tab = include_str!(concat!("../fixtures/", $scn, ".tab"));
            let cum: Vec<u16> = tab.lines().next().unwrap().split_whitespace().map(|x| x.parse().unwrap()).collect();
            let hi: Vec<u32> = tab.lines().nth(1).unwrap().split_whitespace().map(|x| x.parse().unwrap()).collect();
            let events = parse_events(include_str!(concat!("../fixtures/", $scn, ".ev")));
            let (_, _, window, rate) = replay_hz60(&cum, &hi, Config::default(), 0, &events);
            (window, rate)
        }};
    }
    for (scn, (window, rate)) in [("fast3", window_of!("fast3")), ("fast05", window_of!("fast05")), ("fast05-t0", window_of!("fast05-t0")), ("hvf-prod", window_of!("hvf-prod"))] {
        match scn {
            "hvf-prod" => assert_eq!((window, rate), (222, 400), "{}: 不封顶路径", scn),
            _ => assert_eq!(window, 650, "{}: 窗口", scn),
        }
        if scn != "hvf-prod" {
            assert!(rate > 400, "{}: 封顶窗口下速率应高于追赶限速（{}）", scn, rate);
        }
    }
}

/// 按形态缩放显示速率：慢形与缺省档逐字段相同，快形加快且恒过校验；条从零到满的
/// 实际用时落在 [MIN_SWEEP_MS, 1_000 × 1000 ÷ vfast_max] 里。
#[test]
fn config_scaling_speeds_up_fast_forms_and_keeps_default_on_slow_ones() {
    assert_eq!(Config::default(), Config::default_config());
    for total in [0u64, 1, 399, 400, 500, 1199, 1200, 1201, 2500, 4999, 5000, 120_000, u64::MAX] {
        let c = Config::scaled(total);
        assert!(c.validate(), "total_hi_ms={} 的缩放配置不合法", total);
    }
    // 总期望时长不短于 5 秒：与缺省档逐字段相同。
    assert_eq!(Config::scaled(5000), Config::default());
    assert_eq!(Config::scaled(120_000), Config::default());
    assert_eq!(Config::scaled(u64::MAX), Config::default());
    // 扫程 = 钳(总时长 ÷ 2, 200, 2500)：地板与封顶两侧各验两点。
    assert_eq!(Config::scaled(400).vfast_max, 5000);
    assert_eq!(Config::scaled(399).vfast_max, 5000);
    assert_eq!(Config::scaled(500).vfast_max, 4000);
    assert_eq!(Config::scaled(1200).vfast_max, 1666);
    assert_eq!(Config::scaled(1201).vfast_max, 1666);
    assert_eq!(Config::scaled(1203).vfast_max, 1663);
    assert_eq!(Config::scaled(4999).vfast_max, 400);
    // 追针八分之三、时间常数十万 ÷ 限速。
    let fast = Config::scaled(500);
    let mid = Config::scaled(2000);
    assert_eq!((fast.vfast_max, fast.vcreep_max), (4000, 1500));
    assert_eq!((mid.vfast_max, mid.vcreep_max), (1000, 375));
    assert_eq!((fast.tau_fast_ms, mid.tau_fast_ms), (25, 100));
    // 收尾段 = 钳(追针时间常数的五分之三, 两拍 34, 150)：5000、4000、2500‰/s 都落在地板 34 上，
    // 1000‰/s 是 60；限速不高过缺省档（400‰/s）时三个新量都同缺省档。
    assert_eq!((Config::scaled(400).final_fill_ms, fast.final_fill_ms, mid.final_fill_ms), (FINAL_FILL_MIN_MS, 34, 60));
    assert_eq!(Config::scaled(800).final_fill_ms, 34, "2500‰/s：0.6 × 40 = 24，抬到两拍");
    assert_eq!(Config::scaled(1200).final_fill_ms, 36, "1667‰/s：0.6 × 60 过了地板");
    assert_eq!(FINAL_FILL_MIN_MS, 2 * 17);
    assert_eq!(Config::scaled(4999).final_fill_ms, 150);
    // 最短可见 = 钳(总时长 ÷ 2, 200, 700)。
    assert_eq!(Config::scaled(0).min_visible_ms, 200);
    assert_eq!(fast.min_visible_ms, 250);
    assert_eq!(Config::scaled(1300).min_visible_ms, 650);
    assert_eq!(Config::scaled(1400).min_visible_ms, 700);
    assert_eq!(mid.min_visible_ms, 700);
    // 补满最短行程：只在限速高过缺省档的形态上设。
    assert_eq!((Config::scaled(400).final_min_ms, fast.final_min_ms, mid.final_min_ms), (FINAL_MIN_MS, FINAL_MIN_MS, FINAL_MIN_MS));
    assert_eq!((Config::scaled(4999).final_min_ms, Config::default().final_min_ms), (0, 0));
    // 其余字段同缺省档。
    let d = Config::default();
    assert_eq!((fast.margin, fast.dt_cap_ms, fast.vcreep_min, fast.tau_creep_floor_ms, fast.level),
               (d.margin, d.dt_cap_ms, d.vcreep_min, d.tau_creep_floor_ms, d.level));
}

/// 快形的实际节奏：真值 16 ms 处到 500‰、600 ms 处到 999‰、1200 ms 处到满。60 Hz 下缩放配置
/// 追得上真值（580 ms 处显示值已过 450‰），终态后按补满速率走完、每帧步进有上界、单调；
/// 缺省档同一事件流在 580 ms 处还落后在 400‰ 以内（36 秒形的节奏用不到一秒的开机上）。
#[test]
fn fast_form_sweeps_the_bar_in_about_its_own_sweep_time() {
    let cum: [u16; 3] = [500, 999, 1000];
    let hi: [u32; 3] = [300, 300, 10];
    let run = |cfg: Config| {
        let mut sh = Shaper::new(&cum, &hi, cfg, 0).unwrap();
        sh.on_event(Event { t_ms: 16, kind: EventKind::Milestone, stage: 0, done: 0, total: 0 });
        let (mut t, mut prev_px, mut max_step, mut done_at, mut at_580, mut term_gap) = (0u32, 0u16, 0u16, None, 0u32, 0u32);
        let mut term_fed = false;
        while t < 6000 {
            t += 17;
            if t >= 600 && !term_fed {
                sh.on_event(Event { t_ms: 600, kind: EventKind::Milestone, stage: 1, done: 0, total: 0 });
            }
            if t >= 1200 && !term_fed {
                term_gap = (FULL - sh.disp()) / ONE;
                sh.on_event(Event { t_ms: 1200, kind: EventKind::Terminal, stage: 2, done: 0, total: 0 });
                term_fed = true;
            }
            let fr = sh.tick(t, 761, 40);
            assert!(fr.px >= prev_px, "条回退：{} → {}", prev_px, fr.px);
            if term_fed {
                max_step = max_step.max(fr.px - prev_px); // 只量终态之后（终态之前的扫程按限速走）
            }
            prev_px = fr.px;
            if t == 595 {
                at_580 = fr.disp / ONE;
            }
            if fr.state == State::Done {
                done_at = Some(t);
                break;
            }
        }
        (done_at.expect("应到 Done"), max_step, at_580, term_gap, sh.final_rate_pm())
    };
    let (done, max_step, at_580, term_gap, fin_rate) = run(Config::scaled(600));
    assert!(at_580 >= 450, "快形在 580 ms 处显示值 {}‰，没追上真值", at_580);
    assert!(term_gap >= 1 && term_gap <= 10, "终态时的缺口 {}‰ 应只剩余量那一点", term_gap);
    // 终态在 t ≥ 1200 的那一拍（1207）喂入；小缺口按最短行程跨四拍（最短 60 毫秒 = 不到四拍，整数步进凑满四拍）。
    assert!(done >= 1207 + 3 * 17, "终态后 {} ms 就 Done 了：小缺口被一拍置满", done - 1200);
    assert!(done <= 1207 + 5 * 17, "终态后 {} ms 才到 Done（超出最短行程两拍）", done - 1200);
    assert!(fin_rate < 3333, "小缺口的补满速率 {}‰/s 该低于限速", fin_rate);
    assert!((max_step as u64) <= post_terminal_allow_px(fin_rate, 17, 761), "终态后单帧步进 {} px 超上界", max_step);
    // 对照（不设最短行程）：同一事件流、同一拍喂终态，下一拍就置满。
    let (done0, _, _, _, fin_rate0) = run(Config { final_min_ms: 0, ..Config::scaled(600) });
    assert_eq!((done0, fin_rate0), (1207, 3333), "不设最短行程：限速走，喂终态的那一拍就置满");
    // 缺省档对照：同一事件流在 580 ms 处还落后在 400‰ 以内。
    let (_, _, at_580_slow, _, _) = run(Config::default());
    assert!(at_580_slow < 400, "缺省档在 580 ms 处显示值 {}‰", at_580_slow);
}

/// 补满最短行程（缩放档）：桌面首帧到得晚、条早已停在前一格真值上时，终态缺口很小——不设
/// 下限，5000‰/s 的限速一拍就把它走完（整段缺口一帧跳满）；设了之后补满速率降到「缺口 ÷
/// FINAL_MIN_MS」，跨三到五拍走完、单拍不超过缺口的三分之一；大缺口照旧按限速走。缺省档
/// 不设（final_min_ms = 0），速率与窗口同修订前。
#[test]
fn small_terminal_gap_spans_several_ticks_on_fast_forms() {
    let cum: [u16; 2] = [944, 1000];
    let hi: [u32; 2] = [10_000, 30];
    let cfg = Config::scaled(400);
    assert_eq!((cfg.vfast_max, cfg.final_fill_ms, cfg.final_min_ms), (5000, FINAL_FILL_MIN_MS, FINAL_MIN_MS));
    let run = |cfg: Config| {
        let mut sh = Shaper::new(&cum, &hi, cfg, 0).unwrap();
        sh.on_event(Event { t_ms: 16, kind: EventKind::Milestone, stage: 0, done: 0, total: 0 });
        let mut t = 16u32;
        let mut prev = 0u32;
        let mut steps = Vec::new();
        let (mut t_term, mut gap) = (0u32, 0u32);
        let mut term_fed = false;
        loop {
            t += 17;
            if !term_fed {
                let f = sh.tick(t, 880, 14);
                if t >= 250 {
                    // 条已追上真值（944‰ 上下）；此刻桌面首帧到。
                    assert!(f.disp / ONE >= 940, "终态前条在 {}‰", f.disp / ONE);
                    t_term = t;
                    // 整形者按整千分率记缺口（`FULL − disp` 截断），这里取同一个数。
                    gap = (FULL - sh.disp()) / ONE;
                    sh.on_event(Event { t_ms: t, kind: EventKind::Terminal, stage: 1, done: 0, total: 0 });
                    term_fed = true;
                    prev = sh.disp() / ONE;
                }
                continue;
            }
            let f = sh.tick(t, 880, 14);
            steps.push(f.disp / ONE - prev);
            prev = f.disp / ONE;
            if f.state == State::Done {
                return (gap, steps, sh.final_rate_pm(), sh.final_window_ms(), t - t_term);
            }
        }
    };
    let (gap, steps, rate, window, took) = run(cfg);
    assert!((45..=75).contains(&gap), "终态缺口 {}‰", gap);
    assert_eq!(rate, gap * 1000 / FINAL_MIN_MS, "补满速率 = 缺口 ÷ 最短行程");
    // 逐拍步进之和就是缺口（逐拍显示值取整，差不过 1‰）。
    assert!((gap - 1..=gap + 1).contains(&steps.iter().sum::<u32>()), "步进之和 {:?} 对不上缺口 {}‰", steps, gap);
    assert_eq!(window, FINAL_FILL_MIN_MS + FINAL_MIN_MS as u32, "窗口 = 收尾段 + 最短行程");
    assert!((3..=5).contains(&steps.len()), "最后一程跨了 {} 拍：{:?}", steps.len(), steps);
    assert!(steps.iter().all(|&s| s * 3 <= gap), "单拍步进超过缺口的三分之一：{:?}", steps);
    assert!(took <= window + 17, "终态后 {} 毫秒才满格（窗口 {}）", took, window);
    // 对照：不设下限，同一拍跳满。
    let (gap0, steps0, rate0, window0, _) = run(Config { final_min_ms: 0, ..cfg });
    assert_eq!(gap0, gap);
    assert!((gap - 1..=gap + 1).contains(&steps0.iter().sum::<u32>()), "一拍跳的量 {:?} 应是整个缺口 {}‰", steps0, gap);
    assert_eq!((steps0.len(), rate0), (1, 5000));
    assert!(window0 < window, "不设下限的窗口 {} 应更短", window0);
    // 大缺口（桌面首帧到得早、条还在半路）：速率仍是限速，窗口 = 收尾段 + 缺口 ÷ 限速。
    assert_eq!(final_rate_pm(615 * ONE, &cfg), 5000);
    assert_eq!(final_window_ms(615 * ONE, &cfg), FINAL_FILL_MIN_MS + 123);
    // 缺省档：速率与窗口同修订前（最短行程为 0）。
    let d = Config::default();
    assert_eq!((final_rate_pm(56 * ONE, &d), final_window_ms(56 * ONE, &d)), (400, 150 + 140));
    // 配置校验：收尾段加最短行程不得 ≥ 窗口帽（缺省收尾段 150：最短行程 500 拒收、499 收）。
    assert!(!Config { final_min_ms: FINAL_WINDOW_CAP_MS, ..d }.validate());
    assert!(!Config { final_min_ms: FINAL_WINDOW_CAP_MS - 150, ..d }.validate());
    assert!(Config { final_min_ms: FINAL_WINDOW_CAP_MS - 151, ..d }.validate());
}

/// 缩放档的收尾：终态之后条按补满速率走，满格那一拍的步进不超过速率一拍——没有「到期强制置满
/// 抢在自然走满之前、把两拍并成一跳」。两种起点各走一遍：终态在首拍之前就到（首拍 dt 为 0、走不动，
/// 行程整体后移一拍）与整形者已在跳时终态到；缺口从 0 到 1000‰ 取十四个样本，限速七档，
/// 拍点 17 与 33 毫秒两种。收尾段的地板两拍（`FINAL_FILL_MIN_MS`）就是为这里的余量定的：
/// 地板拿掉（收尾段 12 毫秒）时 33 毫秒拍点、缺口 439‰ 那一格会跳 274‰，速率一拍只有 165‰。
#[test]
fn scaled_forms_fill_without_a_jump_larger_than_one_tick() {
    for sweep_ms in [200u64, 250, 400, 600, 1000, 1200, 2499] {
        let cfg = Config::scaled(sweep_ms * 2);
        for period in [17u32, 33] {
            for gap_pm in [1000u32, 964, 500, 439, 300, 114, 56, 34, 20, 10, 5, 2, 1, 0] {
                for terminal_before_first_tick in [true, false] {
                    let mut sh = Shaper::new(&[999, 1000], &[30, 30], cfg, 0).unwrap();
                    let mut t = 0u32;
                    if !terminal_before_first_tick {
                        // 整形者已在跳：先走两拍（首拍 dt 为 0，第二拍才动），终态落在这第二拍上；
                        // 之后每一拍 dt 都是一个拍点。
                        sh.tick(t, 880, 14);
                        t += period;
                        sh.tick(t, 880, 14);
                    }
                    // 显示值直接摆到缺口对应的起点（只走 Finishing 段）。
                    sh.disp_for_test(FULL - gap_pm * ONE);
                    let t_term = t;
                    sh.on_event(Event { t_ms: t_term, kind: EventKind::Terminal, stage: 1, done: 0, total: 0 });
                    let window = sh.final_window_ms();
                    let rate = sh.final_rate_pm();
                    let mut prev = sh.disp();
                    let mut done_at = None;
                    for _ in 0..200 {
                        t += period;
                        let f = sh.tick(t, 880, 14);
                        if f.state == State::Done {
                            // 满格那一拍的步进 ≤ 速率一拍（加 1‰ 取整）——到期强制置满若抢在自然走满之前，
                            // 这里会是两拍的量。
                            let step_pm = (f.disp - prev) / ONE;
                            let one_tick = (u64::from(rate) * u64::from(period) + 999) / 1000;
                            assert!(u64::from(step_pm) <= one_tick + 1, "扫程 {} 拍点 {} 缺口 {}‰ 终态{}：满格那一拍跳了 {}‰，速率一拍只有 {}‰",
                                    sweep_ms, period, gap_pm, if terminal_before_first_tick { "在首拍前" } else { "中途到" }, step_pm, one_tick);
                            done_at = Some(t);
                            break;
                        }
                        prev = f.disp;
                    }
                    let done = done_at.unwrap_or_else(|| panic!("扫程 {} 拍点 {} 缺口 {}‰：终态后 200 拍没到 Done", sweep_ms, period, gap_pm));
                    // 结束必达：不晚于窗口加一拍。
                    assert!(done - t_term <= window + period, "扫程 {} 拍点 {} 缺口 {}‰：终态后 {} 毫秒才满格，窗口 {}", sweep_ms, period, gap_pm, done - t_term, window);
                }
            }
        }
    }
    // 对照（收尾段不到两拍）：同一格会跳两拍的量——这条是上面那条断言的腿。
    let cfg = Config { final_fill_ms: 12, ..Config::scaled(400) };
    let mut sh = Shaper::new(&[999, 1000], &[30, 30], cfg, 0).unwrap();
    sh.disp_for_test(FULL - 439 * ONE);
    sh.on_event(Event { t_ms: 0, kind: EventKind::Terminal, stage: 1, done: 0, total: 0 });
    let mut prev = sh.disp();
    let mut t = 0u32;
    loop {
        t += 33;
        let f = sh.tick(t, 880, 14);
        if f.state == State::Done {
            assert_eq!((f.disp - prev) / ONE, 274, "收尾段 12 毫秒：到期强制置满抢在自然走满之前，两拍并成一跳");
            break;
        }
        prev = f.disp;
    }
}
