//! berry-progface —— 开机进度整形算法核心（纯整数、零依赖、零堆）。
//!
//! 来源：审计包 `ev/algo/progface_core.rs` 原样入库（规格 = `design-algo-v2.md`
//! §1 到 §4），外加契约 `CONTRACT.md` §7 的一条修订：终态补满窗口封顶 650 ms
//! （见 [`FINAL_WINDOW_CAP_MS`]）。审计包里的 `progface_core.rs` 自入库起只是
//! `#[path]` 指到本文件的壳，对拍脚本不改路径继续跑。
//!
//! 与 Python 参考模型 `ev/algo/bootprog.py` 逐行同构：同一份场景文件两边必须产出
//! 逐帧相同的轨迹（`crosscheck.py` 对拍八列；`tests/host_tests.rs` 内嵌 Python
//! 轨迹做第二重钉板）。
//!
//! 单位：真值/显示值/时间曲线 = 千分率 Q8 定点（1‰ = 256；满格 256000）；时间 =
//! 毫秒 u32；速率 = ‰/s，步长 = rate × 256 × dt / 1000 截断取整。中间积一律 u64；
//! [`Config::validate`] 把速率封在 65535、dt 封在 65535，最大积 < 2^42。
//!
//! 三件分离：真值只由事件改写；时间曲线只由时间推进、被「下一里程碑 − 余量」
//! 封顶；显示值每拍追 target = max(真值, 时间曲线)，单调不减，终态前 ≤ 990‰，
//! 只有终态事件到 1000‰。
//!
//! 事件口 fail-closed：里程碑只收 0 ≤ stage < n−1（末格只能由终态写）；真实量只收
//! 当前段且 0 < total ≤ 2^56 − 1、done ≤ total（span 的 fail-closed；total 的上界是
//! `done << Q` 不回卷的域）；拒收的事件不改真值也不改状态机；失败冻结只被带来新信息的
//! 事件解除。
//!
//! 表驱动、不依赖阶段号：[`Shaper::new`] 的 `cum`（累计千分率表）与 `hi_ms`
//! （每段期望时长上界表）都是切片入参，事件里的 `stage` 是**表的下标**。下标即
//! 契约 §6.1 阶段词表（`berry-bootprogress::BootStage`，单源在那边）的表序
//! （0 起）：生产形 20 格、自检形在 `KERNEL_ROOTFS` 之后多一格 `KTEST_SELFTEST`
//! 共 21 格；`KTEST_SELFTEST` 的号 30 只是词表号，不是下标。末格（`DESKTOP`）
//! 的完成只能由终态事件写入。表长上限 [`MAX_STAGES`]——词表长度与表长的配对
//! 断言在事件口，不在核心。
//!
//! 纪律：纯函数、零 panic、零 unsafe、零分配；坏表与越界配置由 [`Shaper::new`]
//! 返回 `None`（fail-closed，调用方退缺省）。宿主测试走 `cfg(test)` 链 std。

#![cfg_attr(not(test), no_std)]

pub const Q: u32 = 8;
pub const ONE: u32 = 1 << Q;
pub const FULL: u32 = 1000 << Q;
pub const CEIL: u32 = 990 << Q;
/// 表长上限 24：契约 §6.1 的阶段词表生产形 20 格、自检形 21 格（ berry-bootprogress 的
/// `STAGE_COUNT`），留三格余量。
pub const MAX_STAGES: usize = 24;

/// 终态补满窗口帽（契约 §7 修订）：窗口 `W = min(final_fill_ms + 缺口/未封顶的补满速率, 650 ms)`
/// （未封顶的补满速率是追赶限速再按补满最短行程夹一道；窗口封顶时速率抬高，见 [`final_rate_pm`]）。
/// 理由：固件等待去掉后 hvf 到桌面只有一秒出头，按原式快机要补 1.1 到 2.4 秒才揭幕。
pub const FINAL_WINDOW_CAP_MS: u32 = 650;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    EventsOnly = 0,
    CreepBounded = 1,
    ProfileAsymptotic = 2,
    ProfileLinear = 3,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Running = 1,
    Failed = 2,
    Finishing = 3,
    Done = 4,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EventKind {
    Milestone = 1,
    Fraction = 2,
    Fail = 3,
    Terminal = 4,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Config {
    pub level: Level,
    pub tau_fast_ms: u32,
    pub vfast_max: u32,
    pub vcreep_max: u32,
    pub vcreep_min: u32,
    pub tau_creep_floor_ms: u32,
    pub creep_max: u32,
    pub tau_l1_ms: u32,
    pub margin: u32,
    pub slow_num: u32,
    pub slow_den: u32,
    pub slow_hi0_ms: u32,
    pub overrun_rate: u32,
    pub final_fill_ms: u32,
    /// 补满最短行程（毫秒）。0 = 不设（缺省档，与 Python 参考模型逐位同构）；缩放档取
    /// [`FINAL_MIN_MS`]——终态缺口按补满速率走不满这么久时，补满速率降到「缺口 ÷ 本值」。
    /// 设了就得有窗口（[`Self::final_fill_ms`] 非 0），且收尾段加本值要给窗口帽留出行程的余量。
    pub final_min_ms: u32,
    pub min_visible_ms: u32,
    pub dt_cap_ms: u32,
}

impl Config {
    pub const MAX_RATE: u32 = 65535;
    pub const MAX_T_MS: u32 = 3_600_000;
    pub const MAX_DT_MS: u32 = 65535;

    /// 合法性（与 Python Config::validate 同构）。`Shaper::new` 对不合法配置返回 None（fail-closed）；
    /// const fn 便于对编译常量做编译期自检。final_fill_ms 须为 0（立即置满）或小于窗口帽
    /// （否则窗口内没有「行程」段可走，速率式子的分母为零）。
    pub const fn validate(&self) -> bool {
        matches!(
            self.level,
            Level::EventsOnly | Level::CreepBounded | Level::ProfileAsymptotic | Level::ProfileLinear
        ) && self.tau_fast_ms >= 1
            && self.tau_fast_ms <= Self::MAX_T_MS
            && self.vfast_max >= 1
            && self.vfast_max <= Self::MAX_RATE
            && self.vcreep_max >= 1
            && self.vcreep_max <= Self::MAX_RATE
            && self.vcreep_min <= self.vcreep_max
            && self.tau_creep_floor_ms >= 1
            && self.tau_creep_floor_ms <= Self::MAX_T_MS
            && self.creep_max <= 1000
            && self.tau_l1_ms >= 1
            && self.tau_l1_ms <= Self::MAX_T_MS
            && self.margin <= 1000
            && self.slow_num >= 1
            && self.slow_num <= 1000
            && self.slow_den >= 1
            && self.slow_den <= 1000
            && self.slow_hi0_ms >= 1
            && self.slow_hi0_ms <= Self::MAX_T_MS
            && self.overrun_rate <= self.vcreep_max
            && (self.final_fill_ms == 0 || self.final_fill_ms < FINAL_WINDOW_CAP_MS)
            && (self.final_min_ms == 0 || self.final_fill_ms != 0)
            && (self.final_min_ms == 0 || self.final_min_ms.saturating_add(self.final_fill_ms) < FINAL_WINDOW_CAP_MS)
            && self.dt_cap_ms >= 1
            && self.dt_cap_ms <= Self::MAX_DT_MS
    }
}

/// 扫程地板与封顶（毫秒）：条从零走到满至少用 `clamp(总期望时长 ÷ 2, MIN, MAX)`。地板 200 毫秒
/// 是 60 Hz 上的十二帧——再快，条的移动就只看得见一闪。
pub const MIN_SWEEP_MS: u64 = 200;
pub const MAX_SWEEP_MS: u64 = 2500;
/// 缩放档的补满最短行程（毫秒，约三拍半）：限速高到「终态缺口一拍就走完」时，最后一程降速
/// 跨满这段时间。缺省档的 400‰/s 一拍最多走 6.8‰，本来就跨好几拍，不设。
pub const FINAL_MIN_MS: u32 = 60;
/// 缩放档收尾段的地板（毫秒，60 Hz 的两拍）：窗口「收尾段 + 行程」按连续时间算，拍点是离散的——
/// 整形者建好、首拍之前就到终态时首拍的 dt 为 0、走不动，行程整体后移一拍。收尾段不足两拍，
/// 到期强制置满会抢在自然走满之前，把两拍的步进并成一跳（5000‰/s 下 33 毫秒的拍点是 274‰）。
pub const FINAL_FILL_MIN_MS: u32 = 34;

impl Config {
    /// 建议档（L2 剖面渐近）的字面配置；`Default` 与按形态缩放都从它出发。
    pub const fn default_config() -> Self {
        Self {
            level: Level::ProfileAsymptotic,
            tau_fast_ms: 250,
            vfast_max: 400,
            vcreep_max: 150,
            vcreep_min: 2,
            tau_creep_floor_ms: 1500,
            creep_max: 40,
            tau_l1_ms: 4000,
            margin: 15,
            slow_num: 3,
            slow_den: 2,
            slow_hi0_ms: 10000,
            overrun_rate: 1,
            final_fill_ms: 150,
            final_min_ms: 0,
            min_visible_ms: 700,
            dt_cap_ms: 100,
        }
    }

    /// 按剖面的总期望时长缩放显示速率：条从零走到满至少用 `min_sweep_ms`，
    /// `min_sweep_ms = clamp(total_hi_ms ÷ 2, 200, 2500)`。缺省档的 400‰/s 是给 36 秒形定的
    /// 「整条至少 2.5 秒」；固件等待与自检剥掉之后快机到桌面只有一秒上下，照搬缺省档等于
    /// 让进度条把开机拖慢一两秒。`vfast_max = 1_000_000 ÷ min_sweep_ms`（‰/s），
    /// `vcreep_max` 取其八分之三（缺省档 400 与 150 之比），`tau_fast_ms = 100_000 ÷ vfast_max`
    /// （缺省档 250 ms）；总期望时长不短于 5 秒时与缺省档逐字段相同。
    ///
    /// 终态收尾段与最短可见跟着缩，缺省档的 150 与 700 照搬不到快机上——收尾窗口是
    /// 「收尾段 + 缺口 ÷ 限速」，150 毫秒的地板比行程本身还长；最短可见 700 毫秒自首帧起算，
    /// 快靴上条走完了还得为它扣住桌面。
    ///
    /// - `final_fill_ms = clamp(3 ÷ 5 × tau_fast_ms, FINAL_FILL_MIN_MS, 150)`：缺省档 150 = 0.6 × 250，
    ///   逐字段相同。与追针时间常数同比缩；最快的几档上（收尾段 34、36 毫秒）时间常数不足一拍，
    ///   补满就是按限速的线性段——地板两拍是给拍点留的余量，让自然走满先于到期强制置满。缺省档
    ///   （150 毫秒）的指数尾与到期残量（常态一像素以内）不变。
    /// - `min_visible_ms = clamp(total_hi_ms ÷ 2, 200, 700)`：与扫程同一把尺子，封顶缺省档。
    /// - `final_min_ms = FINAL_MIN_MS`：只在限速高过缺省档的形态上设（缺省档一拍走不了几像素，用不着）。
    pub const fn scaled(total_hi_ms: u64) -> Self {
        let half = total_hi_ms / 2;
        let sweep_ms = if half < MIN_SWEEP_MS {
            MIN_SWEEP_MS
        } else if half > MAX_SWEEP_MS {
            MAX_SWEEP_MS
        } else {
            half
        };
        let vfast = (1_000_000u64 / sweep_ms) as u32;
        let mut c = Self::default_config();
        let d = Self::default_config();
        c.vfast_max = vfast;
        c.vcreep_max = vfast * 3 / 8;
        // 追针惯性时间常数同比缩放（缺省档 250 ms 对 400‰/s）：否则真值跳变后显示值拖 150 ms 以上，
        // 终态时缺口大、补满窗口又把揭幕推后。
        c.tau_fast_ms = 100_000 / vfast;
        if sweep_ms < MAX_SWEEP_MS {
            let f = c.tau_fast_ms * 3 / 5;
            let f = if f < FINAL_FILL_MIN_MS { FINAL_FILL_MIN_MS } else { f };
            c.final_fill_ms = if f < d.final_fill_ms { f } else { d.final_fill_ms };
            c.min_visible_ms = if half < MIN_SWEEP_MS {
                MIN_SWEEP_MS as u32
            } else if half > d.min_visible_ms as u64 {
                d.min_visible_ms
            } else {
                half as u32
            };
        }
        if vfast > d.vfast_max {
            c.final_min_ms = FINAL_MIN_MS;
        }
        c
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::default_config()
    }
}

/// 终态补满的未封顶速率（‰/s）：`vfast_max`，再按 [`Config::final_min_ms`] 夹一道——缺口非零
/// 且设了最短行程时不超过「缺口 ÷ 最短行程」。合法配置下这一档至少 1‰/s（最短行程不到 650
/// 毫秒、缺口至少 1‰）。`final_fill_ms = 0`（立即置满）时无窗口可言，仍报 `vfast_max`。
const fn final_base_rate_pm(gap_pm: u32, c: &Config) -> u32 {
    if c.final_fill_ms == 0 || c.final_min_ms == 0 || gap_pm == 0 {
        return c.vfast_max;
    }
    let r = ((gap_pm as u64 * 1000) / c.final_min_ms as u64) as u32;
    if r < c.vfast_max {
        r
    } else {
        c.vfast_max
    }
}

/// 补满速率的地板 1：合法配置下基速本就 ≥ 1，逐位不变；不合法配置（vfast_max = 0）进来时
/// 除零会 panic——pub 面对任意 Config 都得是全函数（越界配置的正式拒口在 `Shaper::new`）。
/// const fn 里整数 `max` 不是 const 可调，用 if 写。
const fn at_least_one(rate_pm_s: u32) -> u32 {
    if rate_pm_s == 0 {
        1
    } else {
        rate_pm_s
    }
}

/// 终态补满窗口（ms）= min(final_fill_ms + 缺口 ÷ 未封顶的补满速率, FINAL_WINDOW_CAP_MS)（缺省档与
/// Python final_window_ms 同构：速率即追赶限速）。缺口以这个速率走完，再加 final_fill_ms 收
/// 一阶追的指数尾；封顶生效时补满速率改由 [`final_rate_pm`] 抬高，在窗口内走完。
/// final_fill_ms = 0 → 窗口 0 → 立即置满。
pub const fn final_window_ms(gap_q8: u32, c: &Config) -> u32 {
    if c.final_fill_ms == 0 {
        return 0;
    }
    let gap_pm = gap_q8 / ONE;
    let travel = ((gap_pm as u64 * 1000) / at_least_one(final_base_rate_pm(gap_pm, c)) as u64) as u32;
    let w = c.final_fill_ms.saturating_add(travel);
    if w > FINAL_WINDOW_CAP_MS {
        FINAL_WINDOW_CAP_MS
    } else {
        w
    }
}

/// 终态补满速率（‰/s；缺省档与 Python final_rate_pm 同构）：窗口未封顶时 = [`final_base_rate_pm`]
/// （缺省档即 vfast_max，与修订前逐位一致）；封顶时 = 缺口 ÷ (W − final_fill_ms)，让条恰好在
/// 窗口的「行程」段走完缺口，再留 final_fill_ms 收指数尾；封在 MAX_RATE 内（rate_step 的 u32
/// 商不溢）。final_fill_ms = 0 时无窗口可言，仍报 vfast_max。
pub const fn final_rate_pm(gap_q8: u32, c: &Config) -> u32 {
    if c.final_fill_ms == 0 {
        return c.vfast_max;
    }
    let gap_pm = gap_q8 / ONE;
    let base = at_least_one(final_base_rate_pm(gap_pm, c)); // 同 final_window_ms：合法配置逐位不变、不合法配置不除零
    let travel = ((gap_pm as u64 * 1000) / base as u64) as u32;
    if c.final_fill_ms.saturating_add(travel) > FINAL_WINDOW_CAP_MS {
        let t = FINAL_WINDOW_CAP_MS.saturating_sub(c.final_fill_ms);
        if t == 0 {
            return c.vfast_max;
        }
        let r = (gap_pm as u64 * 1000) / t as u64;
        if r > Config::MAX_RATE as u64 {
            Config::MAX_RATE
        } else {
            r as u32
        }
    } else {
        base
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub t_ms: u32,
    pub kind: EventKind,
    pub stage: u8,
    pub done: u64,
    pub total: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub t_ms: u32,
    pub state: State,
    pub stage: u8,
    pub truth: u32,
    pub tc: u32,
    pub disp: u32,
    pub px: u16,
    pub px_from: u16,
    pub px_to: u16,
    pub slow: bool,
    pub failed: bool,
    pub dwell_ms: u32,
    pub hold_ms: u32,
}

#[inline]
fn rate_step(rate_pm_s: u32, dt_ms: u32) -> u32 {
    ((rate_pm_s as u64 * ONE as u64 * dt_ms as u64) / 1000) as u32
}

/// u64 中间积收窄回 u32（饱和、不回卷）。`a × dt ÷ tau` 这类步长在合法配置的极值档
/// （tau = 1 ms、dt 到 65535 ms）上会越过 u32——旧形 `as u32` 截断后可能落进限速帽之下，
/// 步长凭空变小（P0 巡检 URG-20261207-052457）。饱和值恒大于任何限速帽与缺口，后面的
/// `min` 自然取到对的一侧；不越界时逐位同旧形。
#[inline]
fn narrow(x: u64) -> u32 {
    x.min(u32::MAX as u64) as u32
}

/// 显示值 → 填充右端列（半开区间 [bx, bx+px)）。0 时无填充；否则从 1 起连续单调
/// （宽 < bar_h 画圆、否则画胶囊——圆形长成胶囊，没有 40 px 圆点台阶）。
/// `px` 是 u16：条宽超过 65535 时饱和到 65535，不回卷成小值（回卷会让满格画出 0 列）。
pub fn fill_px(disp: u32, bar_w: u32, _bar_h: u32) -> u16 {
    if disp == 0 {
        return 0;
    }
    ((disp as u64 * bar_w as u64 / FULL as u64) as u32).max(1).min(u16::MAX as u32) as u16
}

/// 从 px0 推进到 px1 要重画的列区间 [px0 − r, px1)（含左端旧端盖），r = bar_h/2。
pub fn repaint_range(px0: u16, px1: u16, bar_h: u16) -> Option<(u16, u16)> {
    if px1 <= px0 {
        return None;
    }
    let r = bar_h / 2;
    Some((px0.saturating_sub(r), px1))
}

pub struct Shaper<'a> {
    cfg: Config,
    cum: &'a [u16],
    hi_ms: &'a [u32],
    state: State,
    cur: usize,
    truth: u32,
    tc: u32,
    disp: u32,
    last_t: Option<u32>,
    first_frame_t: u32,
    seg_entry_t: u32,
    seg_entry_truth: u32,
    last_truth_t: u32,
    finish_t: u32,
    fin_gap: u32,
    fin_rate: u32,
    final_window_ms: u32,
    done_t: Option<u32>,
    reveal_t: Option<u32>,
    fail_count: u32,
    rejected: u32,
    slow: bool,
    failed_flag: bool,
    events_seen: u32,
}

impl<'a> Shaper<'a> {
    /// `cum`：各阶段完成时的累计真值（‰，严格递增，末项恰为 1000）；`hi_ms`：各段剖面上界
    /// （毫秒；0 = 无资料，该段不做时间推进但慢段旗仍按 slow_hi0_ms 判）。下标 = 契约 §6.1
    /// 词表表序（见模块头）。返回 None = 表坏或配置越界（fail-closed，调用方退 L0）。
    /// 词表长度 == 表长是事件口的职责。
    pub fn new(cum: &'a [u16], hi_ms: &'a [u32], cfg: Config, first_frame_ms: u32) -> Option<Self> {
        if cum.is_empty() || cum.len() > MAX_STAGES || cum.len() != hi_ms.len() {
            return None;
        }
        if !cfg.validate() {
            return None;
        }
        if cum[cum.len() - 1] != 1000 {
            return None;
        }
        for w in cum.windows(2) {
            if w[0] >= w[1] {
                return None;
            }
        }
        Some(Self {
            cfg,
            cum,
            hi_ms,
            state: State::Running,
            cur: 0,
            truth: 0,
            tc: 0,
            disp: 0,
            last_t: None,
            first_frame_t: first_frame_ms,
            seg_entry_t: first_frame_ms,
            seg_entry_truth: 0,
            last_truth_t: first_frame_ms,
            finish_t: 0,
            fin_gap: 0,
            fin_rate: cfg.vfast_max,
            final_window_ms: 0,
            done_t: None,
            reveal_t: None,
            fail_count: 0,
            rejected: 0,
            slow: false,
            failed_flag: false,
            events_seen: 0,
        })
    }

    #[inline]
    fn stage_weight(&self, i: usize) -> u32 {
        let lo = if i > 0 { self.cum[i - 1] as u32 } else { 0 };
        self.cum[i] as u32 - lo
    }

    pub fn state(&self) -> State {
        self.state
    }
    pub fn truth(&self) -> u32 {
        self.truth
    }
    pub fn disp(&self) -> u32 {
        self.disp
    }
    /// 时间曲线当前值（Q8）——给宿主测试与轨迹用。
    pub fn tc_now(&self) -> u32 {
        self.tc
    }
    /// 当前封顶（Q8）——给宿主测试断言用。
    pub fn cap_now(&self) -> u32 {
        self.cap()
    }
    pub fn reveal_at(&self) -> Option<u32> {
        self.reveal_t
    }
    pub fn done_at(&self) -> Option<u32> {
        self.done_t
    }
    /// 拒收的事件数（越界里程碑、非终态类别的末格、非当前段或坏 total/done 的真实量）。
    pub fn rejected(&self) -> u32 {
        self.rejected
    }
    pub fn fail_count(&self) -> u32 {
        self.fail_count
    }
    /// 终态补满窗口（ms）；进入 Finishing 时按缺口定，封顶 650。
    pub fn final_window_ms(&self) -> u32 {
        self.final_window_ms
    }
    /// 终态补满速率（‰/s）；进入 Finishing 时按缺口定（未封顶 = vfast_max，再按补满最短行程夹一道；
    /// 封顶 = 缺口 ÷ 行程段）。
    /// 诊断行与宿主门的「每帧步进上界」按它折算。
    pub fn final_rate_pm(&self) -> u32 {
        self.fin_rate
    }
    /// 当前段下标（契约 §6.1 词表表序）。
    pub fn cur(&self) -> usize {
        self.cur
    }

    /// 只给宿主测试摆 Finishing 段的起点（真值、时间曲线、显示值一起置）；产品代码不调。
    #[doc(hidden)]
    pub fn disp_for_test(&mut self, disp: u32) {
        self.truth = disp;
        self.tc = disp;
        self.disp = disp;
    }

    /// 事件只改真值与状态机，不改显示值。
    pub fn on_event(&mut self, ev: Event) {
        self.events_seen += 1;
        let t = ev.t_ms;
        match ev.kind {
            EventKind::Terminal => {
                if matches!(self.state, State::Running | State::Failed) {
                    self.state = State::Finishing;
                    self.finish_t = t;
                    self.truth = FULL;
                    self.fin_gap = FULL - self.disp;
                    self.final_window_ms = final_window_ms(self.fin_gap, &self.cfg);
                    self.fin_rate = final_rate_pm(self.fin_gap, &self.cfg);
                }
            }
            EventKind::Fail => {
                if matches!(self.state, State::Running | State::Failed) {
                    // 第二次失败也计数、也置旗；Finishing/Done 之后桌面已上屏，忽略。
                    self.fail_count += 1;
                    self.failed_flag = true;
                    self.state = State::Failed;
                }
            }
            EventKind::Milestone => {
                if ev.stage == u8::MAX {
                    return; // 首帧伪事件（事件口把 stage = −1 编成 255）：只定 t0，不改真值也不解冻
                }
                let n = self.cum.len();
                let i = ev.stage as usize;
                if i >= n - 1 {
                    self.rejected += 1; // 越界，或末格以非终态类别到达：拒收（R5）
                    return;
                }
                let new = self.cum[i] as u32 * ONE;
                if new > self.truth {
                    self.truth = new.min(FULL);
                    self.last_truth_t = t;
                }
                if i >= self.cur {
                    // 带来新信息：段指针前进、解除冻结；i < cur 的重放是 no-op（R11）
                    self.cur = i + 1;
                    self.seg_entry_t = t;
                    self.seg_entry_truth = self.truth;
                    // 新段时间曲线从该段起点的真值出发（§3.1；旧 min(tc, truth) 在可达状态下恒等于保持 tc，
                    // 冻结后或快机上 tc 远落后于真值时条会追上真值后停住等 tc）
                    self.tc = self.truth;
                    self.slow = false;
                    if self.state == State::Failed {
                        self.state = State::Running;
                    }
                }
            }
            EventKind::Fraction => {
                let n = self.cum.len();
                let i = ev.stage as usize;
                // total 的域上限 = `done << Q` 不回卷的域（done ≤ total ≤ 2^56 − 1）：旧形只判
                // total > 0 与 done ≤ total，total ≥ 2^56 时移位静默丢高位——done = total = 2^56
                // 算出 0‰ 而不是 256（P0 巡检 URG-20261207-052457）。越上界按坏 span 拒收。
                if ev.stage == u8::MAX
                    || i != self.cur
                    || i >= n - 1
                    || ev.total == 0
                    || ev.total > (u64::MAX >> Q)
                    || ev.done > ev.total
                {
                    // 非当前段（重放或未来段）、末格、total = 0、total 越域、done > total：拒收（span 的 fail-closed）
                    self.rejected += 1;
                    return;
                }
                let lo = if i > 0 { self.cum[i - 1] as u32 } else { 0 };
                let w = self.stage_weight(i);
                let f = ((ev.done << Q) / ev.total) as u32; // 0..=256
                let new = lo * ONE + w * f; // < cum[n−1] × ONE = FULL
                if new > self.truth {
                    // 迟到真实量（new ≤ truth）是 no-op，也不解冻
                    self.truth = new.min(FULL);
                    self.last_truth_t = t;
                    if self.state == State::Failed {
                        self.state = State::Running;
                    }
                }
            }
        }
    }

    /// 段内时间推进的封顶：下一里程碑 − 余量；L0 无；永不低于真值目标。
    fn cap(&self) -> u32 {
        let c = self.cfg;
        let target_real = self.truth.min(CEIL);
        if c.level == Level::EventsOnly || self.cur >= self.cum.len() {
            return target_real;
        }
        let nxt = (self.cum[self.cur] as u32).saturating_sub(c.margin);
        let mut cap = nxt * ONE;
        if c.level == Level::CreepBounded {
            cap = cap.min(self.seg_entry_truth + c.creep_max * ONE);
        }
        cap.max(target_real)
    }

    fn dt(&self, t_ms: u32) -> u32 {
        match self.last_t {
            None => 0,
            Some(l) => t_ms.saturating_sub(l).min(self.cfg.dt_cap_ms),
        }
    }

    /// 慢段旗：段内耗时 > slow_num/slow_den × 阈值；阈值 = hi，hi = 0 用 slow_hi0_ms。
    /// 独立于许可档与时间曲线是否已停住——整段超限期间旗保持置位。
    fn update_slow(&mut self, t_ms: u32) {
        let c = self.cfg;
        let hi = if self.cur < self.hi_ms.len() { self.hi_ms[self.cur] } else { 0 };
        let thr = if hi > 0 { hi } else { c.slow_hi0_ms };
        let in_seg = t_ms.saturating_sub(self.seg_entry_t);
        if in_seg.saturating_mul(c.slow_den) > thr.saturating_mul(c.slow_num) {
            self.slow = true;
        }
    }

    fn advance_tc(&mut self, dt: u32, _t_ms: u32) {
        let c = self.cfg;
        let cap = self.cap();
        let hi = if self.cur < self.hi_ms.len() { self.hi_ms[self.cur] } else { 0 };
        if cap <= self.tc || dt == 0 || hi == 0 {
            return; // 无资料不估
        }
        let gap = cap - self.tc;
        let mut step: u32 = match c.level {
            Level::CreepBounded => {
                let s = narrow((gap as u64 * dt as u64) / c.tau_l1_ms.max(1) as u64);
                s.min(rate_step(c.vcreep_max, dt))
            }
            Level::ProfileAsymptotic => {
                let tau = c.tau_creep_floor_ms.max(hi / 3);
                let s = narrow((gap as u64 * dt as u64) / tau as u64);
                s.min(rate_step(c.vcreep_max, dt))
            }
            Level::ProfileLinear => {
                let w = self.stage_weight(self.cur).saturating_sub(c.margin);
                narrow((w as u64 * ONE as u64 * dt as u64) / hi as u64)
            }
            Level::EventsOnly => 0,
        };
        if matches!(c.level, Level::CreepBounded | Level::ProfileAsymptotic) {
            step = step.max(rate_step(c.vcreep_min, dt).min(gap));
        }
        step = step.max(1);
        if self.slow && c.level == Level::ProfileAsymptotic {
            step = step.min(rate_step(c.overrun_rate, dt));
        }
        self.tc += step.min(cap - self.tc);
    }

    /// 每拍：推进时间曲线、追目标、产出本帧。
    pub fn tick(&mut self, t_ms: u32, bar_w: u32, bar_h: u32) -> Frame {
        let c = self.cfg;
        let dt = self.dt(t_ms);
        self.last_t = Some(t_ms);
        let prev_disp = self.disp;
        let prev_px = fill_px(prev_disp, bar_w, bar_h);
        self.slow = false;

        match self.state {
            State::Finishing => {
                let since = t_ms.saturating_sub(self.finish_t);
                if c.final_fill_ms == 0 || since >= self.final_window_ms {
                    // 到期强制置满：结束必达的保险；窗口随缺口放大（封顶 650）。收尾段够两拍时它即使先到，
                    // 残量也不超过一步的量，见 `Config::scaled`。
                    self.disp = FULL;
                } else if dt > 0 {
                    let gap = FULL - self.disp;
                    let tau = (c.final_fill_ms / 3).max(1);
                    let s = narrow((gap as u64 * dt as u64) / tau as u64);
                    // 补满受补满速率封顶（未封顶 = 追赶限速，再按补满最短行程夹一道；窗口封顶时更快，见 final_rate_pm）：
                    // 没有一帧几百像素的跳。
                    // 像素地板：每拍至少走 1 像素——一阶追的指数尾 会让条在离满格一两像素处爬
                    // 二三百毫秒（百分比停在 99 的「卡死」观感的缩小版）；条看着满了就算满，揭幕随之提前。
                    let px_step = if bar_w > 0 { (FULL as u64 / bar_w as u64) as u32 } else { 1 };
                    let cap = rate_step(self.fin_rate, dt).max(1);
                    self.disp += s.max(px_step).min(cap).min(gap);
                }
                if self.disp >= FULL {
                    self.disp = FULL;
                    self.state = State::Done;
                    self.done_t = Some(t_ms);
                    self.reveal_t = Some(t_ms.max(self.first_frame_t.saturating_add(c.min_visible_ms)));
                }
            }
            State::Running => {
                self.update_slow(t_ms);
                if c.level != Level::EventsOnly {
                    self.advance_tc(dt, t_ms);
                }
                let target_real = self.truth.min(CEIL);
                let target = target_real.max(self.tc).min(CEIL);
                if self.disp < target && dt > 0 {
                    let gap = target - self.disp;
                    let vmax = if target_real > self.disp { c.vfast_max } else { c.vcreep_max };
                    let s = narrow((gap as u64 * dt as u64) / c.tau_fast_ms.max(1) as u64);
                    let s = s.max(1).min(rate_step(vmax, dt).max(1));
                    self.disp += s.min(gap);
                }
            }
            State::Failed | State::Done => {}
        }
        debug_assert!(self.disp >= prev_disp, "display regressed");
        let px = fill_px(self.disp, bar_w, bar_h);
        let failed_now = self.failed_flag;
        self.failed_flag = false;
        let hold = match (self.state, self.done_t, self.reveal_t) {
            (State::Done, Some(d), Some(r)) => r.saturating_sub(d),
            _ => 0,
        };
        Frame {
            t_ms,
            state: self.state,
            stage: self.cur as u8,
            truth: self.truth,
            tc: self.tc,
            disp: self.disp,
            px,
            px_from: prev_px,
            px_to: px,
            slow: self.slow,
            failed: failed_now,
            dwell_ms: if self.state == State::Running { t_ms.saturating_sub(self.last_truth_t) } else { 0 },
            hold_ms: hold,
        }
    }
}

/// 历史剖面（按形态分桶）：每段 EMA（α=1/2）与上界（新极值重置、逐次衰减 1/16），带离群帽。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub n_stages: u8,
    pub boots: u8,
    pub count: [u8; MAX_STAGES],
    pub ema_ms: [u32; MAX_STAGES],
    pub hi_ms: [u32; MAX_STAGES],
}

impl Profile {
    /// 离群帽：一次靴的样本最多按 max(3 × ema, ema + 5 s) 计入——一次宿主卡顿/虚机暂停
    /// 不会把 hi 顶到十倍以上、也不会把权重翻倍；真正变慢的机器仍按靴收敛（ema 翻倍→帽随之抬高）。
    pub const OUTLIER_NUM: u32 = 3;
    pub const OUTLIER_ADD_MS: u32 = 5000;

    pub fn update(&mut self, d_ms: &[u32]) {
        for (i, &x) in d_ms.iter().enumerate().take(MAX_STAGES) {
            if self.count[i] == 0 {
                self.ema_ms[i] = x;
                self.hi_ms[i] = x;
            } else {
                let e = self.ema_ms[i];
                let cap = e.saturating_mul(Self::OUTLIER_NUM).max(e.saturating_add(Self::OUTLIER_ADD_MS));
                let xc = x.min(cap);
                self.ema_ms[i] = e.saturating_add(xc).saturating_add(1) / 2;
                self.hi_ms[i] = xc.max(self.hi_ms[i] - self.hi_ms[i] / 16);
            }
            self.count[i] = self.count[i].saturating_add(1);
        }
        self.n_stages = self.n_stages.max(d_ms.len().min(MAX_STAGES) as u8);
        self.boots = self.boots.saturating_add(1);
    }

    /// 时长 → 千分率累计表（最大余数法，整数 µ‰：raw_i = d_i × 10^6 / total；每段 ≥ 1‰，和恰为 1000）。
    /// 余数 = raw mod 1000（微千分率除以 1000 的余），从大到小补，并列取小下标——与 Python
    /// scenarios.weights_from_durations 逐位同构（crosscheck 的 tabgen 一组对拍）。返回 None = 全零时长。
    pub fn cumulative_from(d_ms: &[u32]) -> Option<[u16; MAX_STAGES]> {
        let n = d_ms.len();
        if n == 0 || n > MAX_STAGES {
            return None;
        }
        let total: u64 = d_ms.iter().map(|&x| x as u64).sum();
        if total == 0 {
            return None;
        }
        let mut w = [0u32; MAX_STAGES];
        let mut sum = 0u64;
        for (i, &x) in d_ms.iter().enumerate() {
            let raw = (x as u64 * 1_000_000) / total; // 微千分率，最小 1‰ = 1000
            let val = (raw / 1000).max(1) as u32;
            w[i] = val;
            sum += val as u64;
        }
        // 余数：按 (raw mod 1000) 从大到小补；并列取小下标（选择排序、严格大于才换）
        // 余数 = 微千分率除以 1000 的余（raw mod 1000），不是 µ‰ 除法 (x × 10^6) % total 的余——后者排序完全错位
        let rem = |i: usize| (((d_ms[i] as u64 * 1_000_000) / total) % 1000) as u32;
        let mut idx: [usize; MAX_STAGES] = [0; MAX_STAGES];
        for i in 0..n {
            idx[i] = i;
        }
        for a in 0..n {
            for b in (a + 1)..n {
                // 严格大于才换；并列时小下标在前（交换式选择排序不稳定，并列要显式比下标）
                let (ra, rb) = (rem(idx[a]), rem(idx[b]));
                if rb > ra || (rb == ra && idx[b] < idx[a]) {
                    idx.swap(a, b);
                }
            }
        }
        let mut k = 0;
        while sum < 1000 {
            w[idx[k % n]] += 1;
            sum += 1;
            k += 1;
        }
        while sum > 1000 {
            let mut j = 0;
            for i in 1..n {
                if w[i] > w[j] {
                    j = i;
                }
            }
            if w[j] <= 1 {
                break;
            }
            w[j] -= 1;
            sum -= 1;
        }
        let mut cum = [0u16; MAX_STAGES];
        let mut s = 0u32;
        for i in 0..n {
            s += w[i];
            cum[i] = s.min(1000) as u16;
        }
        cum[n - 1] = 1000;
        Some(cum)
    }
}

/// 持久化记录：头 { magic "BPRF", version, n_stages, boots, checksum } + 定长数组，repr(C) 定长 228 字节
/// （4 + 2 + 1 + 1 + 4 + 24 + 96 + 96，无填充）。checksum = 载荷 108 个 u16 字的 Fletcher-32
/// （计数 12 个字、期望时长 48 个字、上界 48 个字）。
/// 读入校验：magic、version、n_stages ∈ 1..=24、校验和、ema/hi ≤ PROFILE_MAX_MS、
/// n_stages 之外全零、之内每段 count ≥ 1；任一不满足返回 None，调用方退缺省表（§1.4）。
/// 本刀不做持久化（契约 §7 推后），格式随 MAX_STAGES 走。
pub const PROFILE_MAGIC: u32 = 0x4250_5246; // "BPRF"
pub const PROFILE_VERSION: u16 = 1;
pub const PROFILE_MAX_MS: u32 = 3_600_000; // 单段上界 1 小时，超出即垃圾

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileRecord {
    pub magic: u32,
    pub version: u16,
    pub n_stages: u8,
    pub boots: u8,
    pub checksum: u32,
    pub count: [u8; MAX_STAGES],
    pub ema_ms: [u32; MAX_STAGES],
    pub hi_ms: [u32; MAX_STAGES],
}

impl ProfileRecord {
    pub const SIZE: usize = 4 + 2 + 1 + 1 + 4 + MAX_STAGES + 4 * MAX_STAGES * 2;

    pub fn from_profile(p: &Profile) -> Self {
        let mut r = Self {
            magic: PROFILE_MAGIC,
            version: PROFILE_VERSION,
            n_stages: p.n_stages,
            boots: p.boots,
            checksum: 0,
            count: p.count,
            ema_ms: p.ema_ms,
            hi_ms: p.hi_ms,
        };
        r.checksum = r.compute_checksum();
        r
    }

    fn payload_words(&self) -> [u16; MAX_STAGES / 2 + 4 * MAX_STAGES] {
        const CW: usize = MAX_STAGES / 2; // 计数打包成的字数
        let mut w = [0u16; CW + 4 * MAX_STAGES];
        for i in 0..CW {
            w[i] = u16::from_le_bytes([self.count[2 * i], self.count[2 * i + 1]]);
        }
        for i in 0..MAX_STAGES {
            let e = self.ema_ms[i].to_le_bytes();
            let h = self.hi_ms[i].to_le_bytes();
            w[CW + 2 * i] = u16::from_le_bytes([e[0], e[1]]);
            w[CW + 2 * i + 1] = u16::from_le_bytes([e[2], e[3]]);
            w[CW + 2 * MAX_STAGES + 2 * i] = u16::from_le_bytes([h[0], h[1]]);
            w[CW + 2 * MAX_STAGES + 2 * i + 1] = u16::from_le_bytes([h[2], h[3]]);
        }
        w
    }

    fn compute_checksum(&self) -> u32 {
        let (mut s1, mut s2) = (0u32, 0u32);
        for x in self.payload_words() {
            s1 = (s1 + x as u32) % 65535;
            s2 = (s2 + s1) % 65535;
        }
        (s2 << 16) | s1
    }

    pub fn to_profile(&self) -> Option<Profile> {
        // n_stages ∈ 1..=MAX_STAGES（头注的读入校验）：旧形只判上界，0 段的全零记录能过门——
        // 与「n_stages ∈ 1..=24，任一不满足返回 None」不合（P0 巡检 URG-20261207-052457）。
        if self.magic != PROFILE_MAGIC
            || self.version != PROFILE_VERSION
            || self.n_stages == 0
            || self.n_stages as usize > MAX_STAGES
        {
            return None;
        }
        if self.compute_checksum() != self.checksum {
            return None;
        }
        let n = self.n_stages as usize;
        let mut p = Profile { n_stages: self.n_stages, boots: self.boots, ..Profile::default() };
        for i in 0..MAX_STAGES {
            let inside = i < n;
            if self.ema_ms[i] > PROFILE_MAX_MS || self.hi_ms[i] > PROFILE_MAX_MS {
                return None;
            }
            if inside {
                if self.count[i] == 0 {
                    return None; // 之内每段至少见过一次，否则是撕裂/垃圾
                }
            } else if self.count[i] != 0 || self.ema_ms[i] != 0 || self.hi_ms[i] != 0 {
                return None; // 之外必须全零
            }
            p.count[i] = self.count[i];
            p.ema_ms[i] = self.ema_ms[i];
            p.hi_ms[i] = self.hi_ms[i];
        }
        Some(p)
    }
}

// ---- 编译期钉板（const 求值，零运行时成本）----

const _: () = {
    // 缺省配置合法；窗口帽与缺省 final_fill_ms 的关系：行程段 = 650 − 150 = 500 ms > 0
    const D: Config = Config {
        level: Level::ProfileAsymptotic,
        tau_fast_ms: 250,
        vfast_max: 400,
        vcreep_max: 150,
        vcreep_min: 2,
        tau_creep_floor_ms: 1500,
        creep_max: 40,
        tau_l1_ms: 4000,
        margin: 15,
        slow_num: 3,
        slow_den: 2,
        slow_hi0_ms: 10000,
        overrun_rate: 1,
        final_fill_ms: 150,
        final_min_ms: 0,
        min_visible_ms: 700,
        dt_cap_ms: 100,
    };
    assert!(D.validate(), "default config must validate at compile time");
    assert!(FINAL_WINDOW_CAP_MS > D.final_fill_ms, "cap must leave a travel segment");
    // 36 秒形缺口 30‰：150 + 75 = 225 < 650 不封顶，速率仍 = vfast_max（与修订前逐位一致）
    assert!(final_window_ms(30 * ONE, &D) == 225 && final_rate_pm(30 * ONE, &D) == 400);
    // 0.5 秒形缺口 895‰：150 + 2237 → 封顶 650，速率 = 895 × 1000 / 500 = 1790‰/s
    assert!(final_window_ms(895 * ONE, &D) == 650 && final_rate_pm(895 * ONE, &D) == 1790);
    // 恰在帽上（150 + 500 = 650）不算封顶：速率不变
    assert!(final_window_ms(200 * ONE, &D) == 650 && final_rate_pm(200 * ONE, &D) == 400);
    // 立即置满：窗口 0、速率报 vfast_max
    const Z: Config = Config { final_fill_ms: 0, ..D };
    assert!(final_window_ms(895 * ONE, &Z) == 0 && final_rate_pm(895 * ONE, &Z) == 400);
    // final_fill_ms ≥ 帽：配置不合法（fail-closed）
    const B: Config = Config { final_fill_ms: FINAL_WINDOW_CAP_MS, ..D };
    assert!(!B.validate(), "final_fill_ms at/over the cap must not validate");
    // 补满最短行程：缺省档不设（速率与窗口同修订前）；设了之后小缺口的速率降到「缺口 ÷ 行程」、
    // 窗口随之变成「收尾段 + 行程」，大缺口不受影响；≥ 帽的配置不合法。
    const M: Config = Config { final_fill_ms: 12, final_min_ms: FINAL_MIN_MS, vfast_max: 5000, vcreep_max: 1875, tau_fast_ms: 20, ..D };
    assert!(M.validate(), "scaled config must validate at compile time");
    assert!(final_rate_pm(56 * ONE, &M) == 933 && final_window_ms(56 * ONE, &M) == 12 + 60);
    assert!(final_rate_pm(615 * ONE, &M) == 5000 && final_window_ms(615 * ONE, &M) == 12 + 123);
    assert!(final_rate_pm(0, &M) == 5000 && final_window_ms(0, &M) == 12);
    assert!(final_base_rate_pm(56, &D) == 400 && final_window_ms(56 * ONE, &D) == 150 + 140);
    const X: Config = Config { final_min_ms: FINAL_WINDOW_CAP_MS, ..D };
    assert!(!X.validate(), "final_min_ms at/over the cap must not validate");
    // 最短行程要有窗口，且收尾段加最短行程给窗口帽留出余量；缩放档的收尾段不短于两拍。
    const Y: Config = Config { final_fill_ms: 0, final_min_ms: FINAL_MIN_MS, ..D };
    assert!(!Y.validate(), "final_min_ms needs a fill window");
    const Y2: Config = Config { final_min_ms: FINAL_WINDOW_CAP_MS - 150, ..D };
    assert!(!Y2.validate(), "fill + min travel must leave room under the cap");
    const Y3: Config = Config { final_min_ms: FINAL_WINDOW_CAP_MS - 151, ..D };
    assert!(Y3.validate(), "fill + min travel just under the cap is fine");
    assert!(Config::scaled(400).final_fill_ms == FINAL_FILL_MIN_MS && Config::scaled(400).final_fill_ms >= 2 * 17);
};
