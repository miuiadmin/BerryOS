//! berry-peltface —— 每任务不变利用率（需求）跟踪与适配判定纯函数面。
//!
//! **动机**：异构核（大小核、多档核、容量会变的核）上的每一条放置判据都要
//! 先回答两个问题——「这个任务要多少算力」「这颗核给不给得起」。现役树里只有
//! 每核算力的占位（`Topo.capacity`，选核不读）与每核占空比的 EWMA
//! （`sched/src/util.rs`）：占空比不是不变量——同一段工作在大核上跑占空比低、
//! 在小核上跑占空比高；每任务的需求数则没有，新任务放置用固定估计
//! （`SPAWN_UTIL_EST`），「任务放不下所在核」（misfit）无从判起。本 crate 把
//! 「需求怎么记账、放不放得下怎么判」抽成纯函数与一个小状态机，host 钉死；
//! `sched` 侧只做事件接线。
//!
//! **模型**（与 Linux 的 PELT 同位，数学不同——这里取事件驱动的闭式指数加权，
//! 不取窗口求和）：
//! - 信号：任务在跑时取所在核的**运行尺度** [`run_scale`]（0..=1024；最快核
//!   最高频率下满负荷为 1024），不在跑（排队或睡眠）时取 0。
//! - 需求 [`TaskUtil::util`]：上述信号对墙钟的指数加权——每拍（一个 tick）
//!   余 7/8。拍频、平滑系数与满格同 `berry-emface` 的每核 EWMA
//! （[`WINDOW_HZ`]、[`EWMA_ALPHA_SHIFT`]、[`UTIL_MAX`]），半衰期约 5.2 拍；
//!   两组常数的相等由本 crate 的宿主测试编译期互钉。
//! - 频不变与核不变由「尺度进信号」保证：同一段工作在大核上跑得短、在小核上
//!   跑得长，「尺度 × 时间」不变，需求相同；同一颗核降频跑同理。
//! - 结算是闭式的：一段恒定状态的间隔不论多长，一次乘法收敛到位（衰减表见
//!   [`DECAY_TICKS`]），与间隔长短无关。时间量化到 1 ms；不足一个量子的尾数
//!   在跑与不跑各记一本，留给该状态自己的下一段——短跑长歇的任务，跑的零头
//!   不会记到歇的账上。
//!
//! **适配律**：任务放得下某颗核 ⟺ 任务需求在该核容量上不过载，判据与
//! `berry_emface::overutil_judgment` 同式取反（互钉见测试）。
//!
//! **保持量** [`UtilEst`]：唤醒放置读的「任务有多大」。需求对墙钟衰减，任务睡一觉
//! 就掉下去；保持量只在入睡那一刻采样、睡眠里不衰减（Linux `util_est` 的同位件，
//! 规则照 6.12 源码），放置与均衡读它和当前需求的大者。
//!
//! 域界（机械面留 sched）：事件从哪里发（出选、入环、换核、调频通知）、
//! 每核尺度谁维护、misfit 迁不迁——本面只钉数与判定。接线处以编译期断言核
//! 两边的拍频、平滑系数与过载阈值仍相等（本 crate 测试里的那几条是同一份）。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

/// 满格需求：最快核最高频率下满负荷（与每核算力 `capacity` 同尺度）。
pub const UTIL_MAX: u32 = 1024;

/// 拍频（每秒多少拍；一拍余 7/8）——与 `berry_emface::UTIL_WINDOW_HZ` 相等。
pub const WINDOW_HZ: u64 = 100;

/// 平滑系数 α = 1/2^`EWMA_ALPHA_SHIFT`（每拍）——与
/// `berry_emface::EWMA_ALPHA_SHIFT` 相等。
pub const EWMA_ALPHA_SHIFT: u32 = 3;

/// 一拍的纳秒数。
pub const TICK_NS: u64 = 1_000_000_000 / WINDOW_HZ;

/// 一拍分几个量子（时间量化单位）。
pub const QUANTA_PER_TICK: u64 = 10;

/// 一个量子的纳秒数。
pub const QUANTUM_NS: u64 = TICK_NS / QUANTA_PER_TICK;

/// 过载阈值（0..=1024 尺度上约八成）——与
/// `berry_emface::OVERUTIL_THRESHOLD` 相等。
pub const OVERUTIL_THRESHOLD: u32 = 819;

/// 衰减到底所需的拍数：状态恒定不短于这么多拍时，需求恰等于目标值。
pub const DECAY_TICKS: u64 = 110;

/// 内部定点：需求以满格的 1/2^`Q` 计。
const Q: u32 = 10;

/// 衰减系数表的定点小数位。
const D: u32 = 20;

/// 不足一拍的衰减系数：`(7/8)^(j / QUANTA_PER_TICK) × 2^D`，`j = 0..=QUANTA_PER_TICK`。
const FINE_DECAY: [u32; QUANTA_PER_TICK as usize + 1] =
    [1048576, 1034667, 1020943, 1007401, 994038, 980853, 967843, 955005, 942337, 929838, 917504];

/// 整拍的衰减系数：`(7/8)^k × 2^D`，`k = 0..=DECAY_TICKS`（末项为 0）。
const TICK_DECAY: [u32; DECAY_TICKS as usize + 1] = [
    1048576, 917504, 802816, 702464, 614656, 537824, 470596, 411772, 360300, 315263, 275855,
    241373, 211201, 184801, 161701, 141488, 123802, 108327, 94786, 82938, 72571, 63499, 55562,
    48617, 42540, 37222, 32569, 28498, 24936, 21819, 19092, 16705, 14617, 12790, 11191, 9792,
    8568, 7497, 6560, 5740, 5023, 4395, 3845, 3365, 2944, 2576, 2254, 1972, 1726, 1510, 1321,
    1156, 1012, 885, 775, 678, 593, 519, 454, 397, 348, 304, 266, 233, 204, 178, 156, 137,
    119, 105, 91, 80, 70, 61, 54, 47, 41, 36, 31, 27, 24, 21, 18, 16, 14, 12, 11, 9, 8, 7, 6,
    6, 5, 4, 4, 3, 3, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0,
];

/// 把需求值钳到 `0..=UTIL_MAX`。
#[inline]
const fn clamp_util(v: u32) -> u32 {
    if v > UTIL_MAX {
        UTIL_MAX
    } else {
        v
    }
}

/// 频率尺度（0..=1024 的定点，1024 = 最高频率）：当前频率除以最高频率，向下取整。
///
/// 最高频率未知（传 0）或当前频率不低于最高频率时取 1024（不缩）。
#[inline]
pub const fn freq_factor(freq_khz: u32, freq_max_khz: u32) -> u32 {
    if freq_max_khz == 0 || freq_khz >= freq_max_khz {
        UTIL_MAX
    } else {
        ((freq_khz as u64 * UTIL_MAX as u64) / freq_max_khz as u64) as u32
    }
}

/// 运行尺度 = 算力 × 算力系数 × 频率尺度，向下取整，钳到 `0..=UTIL_MAX`。
///
/// 三路入参各是一路独立的量，不预先乘成一个：
/// - `capacity`：核的算力（越界钳到 `0..=UTIL_MAX`）；
/// - `cap_factor`：算力系数（0..=1024 的定点，1024 = 不缩）——热约束、功耗预算、
///   变形核切换容量时的「当前容量系数」从这一路进；
/// - `ff`：频率尺度（[`freq_factor`] 的积）。
///
/// 两路系数各自独立乘入：只调频时只有频率尺度变，只变容量时只有算力系数变，
/// 需求记账对两路的响应相同（见测试的两条正交腿）。
#[inline]
pub const fn run_scale(capacity: u32, cap_factor: u32, ff: u32) -> u32 {
    let cap = clamp_util(capacity) as u64;
    let cf = clamp_util(cap_factor) as u64;
    let ff = clamp_util(ff) as u64;
    // 三个不大于 1024 的数连乘不超过 2^30，u64 域内安全。
    (cap * cf / UTIL_MAX as u64 * ff / UTIL_MAX as u64) as u32
}

/// 热限频形态的运行尺度（Wave 2AF）：现役 `thermal_pressure` 由 DVFS 的
/// 热频率帽派生，同一份降频已体现在 `ff` 里；再乘 `cap_factor` 会把同一
/// 降频折算两次（1024 → 512 → 256）。本 helper 固定 `cap_factor = 1024`，
/// 只保留「算力 × 频率尺度」一次折叠；有效容量仍单独用于放置/适配判断。
#[inline]
pub const fn run_scale_thermal_once(capacity: u32, ff: u32) -> u32 {
    run_scale(capacity, UTIL_MAX, ff)
}

/// 不变的每核占用 = 占空比 × 运行尺度 / 满格（向下取整）。
///
/// 每核占空比 EWMA（`sched/src/util.rs`，非不变量）乘上本核运行尺度，就与
/// 本面的任务需求同尺度可比。两路入参越界钳住。
#[inline]
pub const fn invariant_cpu_util(duty: u32, scale: u32) -> u32 {
    ((clamp_util(duty) as u64 * clamp_util(scale) as u64) / UTIL_MAX as u64) as u32
}

/// 需求的上下限（利用率夹取）：先按上限钳，再按不高于上限的下限抬。
///
/// 下限高于上限时上限优先（下限压不过上限）；入参越界钳到 `0..=UTIL_MAX`。
#[inline]
pub const fn clamp_demand(util: u32, min: u32, max: u32) -> u32 {
    let hi = clamp_util(max);
    let lo = if min > hi { hi } else { min };
    let u = clamp_util(util);
    if u < lo {
        lo
    } else if u > hi {
        hi
    } else {
        u
    }
}

/// 放得下判据：需求 `demand` 在容量 `capacity` 的核上不过载——
/// `demand <= capacity × OVERUTIL_THRESHOLD / 1024`。
///
/// 与 `berry_emface::overutil_judgment` 同式取反：容量为 0 按 1 计（无算力的核
/// 上只有需求 0 算放得下），恰在阈值上算放得下。满格需求在哪颗核上都放不下
/// （占满还嫌不够，按定义是 misfit）；最小可容容量见 [`min_capacity_for`]。
#[inline]
pub const fn fits_capacity(demand: u32, capacity: u32) -> bool {
    (demand as u64)
        <= ((if capacity < 1 { 1 } else { capacity }) as u64 * OVERUTIL_THRESHOLD as u64) / 1024
}

/// 放得下需求 `demand` 的最小容量（[`fits_capacity`] 的反函数，向上取整）。
///
/// 结果可以大于 [`UTIL_MAX`]：那样的需求没有哪颗核放得下。与 `fits_capacity`
/// 互为逆——对任意需求，本函数的积放得下，再小 1 就放不下（测试穷举钉）。
#[inline]
pub const fn min_capacity_for(demand: u32) -> u32 {
    ((demand as u64 * 1024 + OVERUTIL_THRESHOLD as u64 - 1) / OVERUTIL_THRESHOLD as u64) as u32
}

/// 剩余算力：容量减去该核已有的不变占用，负数按 0 计。
#[inline]
pub const fn spare_capacity(capacity: u32, cpu_util: u32) -> u32 {
    if cpu_util >= capacity {
        0
    } else {
        capacity - cpu_util
    }
}

/// 一段恒定状态的间隔的闭式结算：需求向 `target`（定点 `Q`）收敛 `quanta` 个量子。
#[inline]
fn fold(u: u32, target: u32, quanta: u64) -> u32 {
    if quanta == 0 {
        return u;
    }
    let k = (quanta / QUANTA_PER_TICK).min(DECAY_TICKS) as usize;
    let j = (quanta % QUANTA_PER_TICK) as usize;
    // 两张表相乘再截回定点：积不大于 2^(2D)，u64 域内安全。
    let d = ((TICK_DECAY[k] as u64) * (FINE_DECAY[j] as u64)) >> D;
    // |u - target| 不大于满格的定点值（2^20），乘 d（小于 2^20）在 i64 域内。
    let t = target as i64;
    (t + (((u as i64) - t) * (d as i64) >> D)) as u32
}

/// 每任务不变利用率（需求）的记账状态机。
///
/// 事件驱动的闭式指数加权：调度器在任务出选（开始跑）、被挤出或入睡（停跑）、
/// 换核或调频（尺度变）时各调一次，状态机先把「上一段」按上一段的目标结清，
/// 再记新状态。所有入参注入（时刻纳秒、运行尺度），本面不读时钟、不读拓扑。
///
/// 不变量：任何事件序列之后 `0 <= util() <= UTIL_MAX`；状态恒定不短于
/// [`DECAY_TICKS`] 拍后需求恰等于目标（在跑 = 运行尺度，不跑 = 0）；时钟倒退
/// 按原地不动处理。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskUtil {
    /// 需求，满格的 1/2^Q 定点。
    util_q: u32,
    /// 最近一次记下的运行尺度（0..=`UTIL_MAX`）。
    scale: u32,
    /// 是否在跑。
    running: bool,
    /// 上次结算到的时刻。
    last_ns: u64,
    /// 不足一个量子的尾数（纳秒），在跑与不跑各记一本：下标 0 = 不在跑，1 = 在跑。
    rem_ns: [u64; 2],
}

impl TaskUtil {
    /// 新建：时刻 `now_ns`、初值 `util`（越界钳住），不在跑。
    ///
    /// 初值是放置面在没有历史时的估计；此后不跑的每一拍都向 0 衰减，所以
    /// 调用方按「何时出生」传时刻，初值不会凭空被出生前的时光衰减掉。
    pub const fn new(now_ns: u64, util: u32) -> Self {
        TaskUtil { util_q: clamp_util(util) << Q, scale: 0, running: false, last_ns: now_ns, rem_ns: [0; 2] }
    }

    /// 需求（0..=`UTIL_MAX`，四舍五入）。
    #[inline]
    pub const fn util(&self) -> u32 {
        (self.util_q + (1 << (Q - 1))) >> Q
    }

    /// 需求的定点原值（满格 = `1 << 10`）——给要自己做比较的调用方。
    #[inline]
    pub const fn util_q10(&self) -> u32 {
        self.util_q
    }

    /// 最近一次记下的运行尺度。
    #[inline]
    pub const fn scale(&self) -> u32 {
        self.scale
    }

    /// 是否在跑。
    #[inline]
    pub const fn is_running(&self) -> bool {
        self.running
    }

    /// 上次结算到的时刻。
    #[inline]
    pub const fn last_ns(&self) -> u64 {
        self.last_ns
    }

    /// 结清到时刻 `now_ns`，状态不变。
    pub fn settle(&mut self, now_ns: u64) {
        let now = if now_ns > self.last_ns { now_ns } else { self.last_ns };
        let idx = self.running as usize;
        // 尾数不足一个量子，间隔不长于 u64 的跨度：饱和加防两端同时顶格。
        let total = (now - self.last_ns).saturating_add(self.rem_ns[idx]);
        self.last_ns = now;
        let quanta = total / QUANTUM_NS;
        self.rem_ns[idx] = total % QUANTUM_NS;
        let target = if self.running { clamp_util(self.scale) << Q } else { 0 };
        self.util_q = fold(self.util_q, target, quanta);
    }

    /// 开始跑（或已在跑时换尺度）：先按「不跑」结清上一段，此后以 `scale` 为目标。
    /// `scale` 越界钳到 `0..=UTIL_MAX`。
    pub fn start(&mut self, now_ns: u64, scale: u32) {
        self.settle(now_ns);
        self.scale = clamp_util(scale);
        self.running = true;
    }

    /// 停跑（被挤出或入睡）：先按「在跑」结清上一段，此后向 0 衰减。
    /// 本来就不在跑时只结清。
    pub fn stop(&mut self, now_ns: u64) {
        self.settle(now_ns);
        self.running = false;
    }

    /// 尺度变了（换核、调频、容量系数变），在跑与否都记：先按旧尺度结清上一段，
    /// 此后（在跑的话）以新尺度为目标。`scale` 越界钳到 `0..=UTIL_MAX`。
    pub fn rescale(&mut self, now_ns: u64, scale: u32) {
        self.settle(now_ns);
        self.scale = clamp_util(scale);
    }
}

impl Default for TaskUtil {
    fn default() -> Self {
        TaskUtil::new(0, 0)
    }
}

/// 「连续几拍不放得下」计数器——misfit 要持续才算数。
///
/// 每拍喂一次 [`Self::observe`]：放得下清零并报 false；不放得下累加，累计到
/// 调用方给的 `limit` 拍才报 true，其后持续 true。门槛由调用方传入——变形核
/// 切换容量的瞬间会有几拍假的「放不下」，那里要用更长的门槛。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FitStreak {
    limit: u32,
    misses: u32,
}

impl FitStreak {
    /// 新建：连续 `limit` 拍不放得下才报。`limit` 为 0 按 1 计（首拍即报）。
    pub const fn new(limit: u32) -> Self {
        FitStreak { limit: if limit == 0 { 1 } else { limit }, misses: 0 }
    }

    /// 门槛（拍数）。
    #[inline]
    pub const fn limit(&self) -> u32 {
        self.limit
    }

    /// 当前已连续不放得下的拍数（饱和计数）。
    #[inline]
    pub const fn misses(&self) -> u32 {
        self.misses
    }

    /// 喂一拍：`fits` = 这拍放得下。返回这拍之后是否算「持续放不下」。
    pub fn observe(&mut self, fits: bool) -> bool {
        if fits {
            self.misses = 0;
            false
        } else {
            self.misses = self.misses.saturating_add(1);
            self.misses >= self.limit
        }
    }

    /// 清零（换核、换世代之后重来）。
    pub fn reset(&mut self) {
        self.misses = 0;
    }
}

/// 保持量的死区：读数比保持量低得不到这么多就不动（满格的约 1%，与 Linux
/// `UTIL_EST_MARGIN` 同值）。
pub const UTIL_EST_MARGIN: u32 = UTIL_MAX / 100;

/// 保持量下降的权重移位：每采一次把差距收掉四分之一（与 Linux
/// `UTIL_EST_WEIGHT_SHIFT` 同值）。
pub const UTIL_EST_WEIGHT_SHIFT: u32 = 2;

/// 需求的保持量——唤醒放置读的那个「任务有多大」（Linux `util_est` 的同位件，
/// 规则照 6.12 源码的 `util_est_update`）。
///
/// [`TaskUtil`] 的需求对墙钟衰减，任务睡一觉就掉下去；唤醒放置若只读它，周期
/// 任务永远按轻任务选核，重任务每次醒来都先落小核。保持量只在任务**入睡**那一刻
/// 采样，睡眠里不更新、不衰减：
/// - 入睡时的读数与入队时记下的一样（这一段没跑）：不采；
/// - 读数不低于保持量：直接换成新读数——涨与平立即跟，平均只用来平滑下降；
/// - 读数更低，差距小于 [`UTIL_EST_MARGIN`]：不动；
/// - 读数高于这一段所在核的容量（没闲过，读数里混着等核）：不动；容量传 0 当不知道，不判这条；
/// - 这一段想跑而没跑全（`starved`）：不动；
/// - 其余：保持量减去差距的四分之一。
///
/// 被抢占、被偷走、迁核都不采。放置与均衡读 [`Self::read`]：保持量与当前需求取大。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UtilEst {
    ewma: u32,
    at_wake: u32,
}

impl UtilEst {
    /// 新建：保持量初值 `ewma`（越界钳住）。
    pub const fn new(ewma: u32) -> Self {
        UtilEst { ewma: clamp_util(ewma), at_wake: 0 }
    }

    /// 保持量本身。
    #[inline]
    pub const fn ewma(&self) -> u32 {
        self.ewma
    }

    /// 入队（从睡眠中唤醒）时调：记下这一刻的需求读数，返回放置该读的值
    /// （[`Self::read`]）。
    pub fn on_wake(&mut self, demand_now: u32) -> u32 {
        self.at_wake = clamp_util(demand_now);
        self.read(demand_now)
    }

    /// 入睡时调一次（先 [`TaskUtil::settle`] 再取读数）。
    ///
    /// - `demand`：这一刻的需求读数（越界钳住）；
    /// - `capacity`：这一段所在核的容量；传 0 当不知道，不判「没闲过」那条；
    /// - `starved`：这一段想跑而没跑全（就绪等待明显多于实跑）。
    pub fn on_block(&mut self, demand: u32, capacity: u32, starved: bool) {
        let d = clamp_util(demand);
        if d == self.at_wake {
            return;
        }
        if self.ewma <= d {
            self.ewma = d;
            return;
        }
        let diff = self.ewma - d;
        if diff < UTIL_EST_MARGIN {
            return;
        }
        if capacity != 0 && d > clamp_util(capacity) {
            return;
        }
        if starved {
            return;
        }
        self.ewma = ((self.ewma << UTIL_EST_WEIGHT_SHIFT) - diff) >> UTIL_EST_WEIGHT_SHIFT;
    }

    /// 放置与均衡读的值：保持量与当前需求取大。
    #[inline]
    pub const fn read(&self, demand_now: u32) -> u32 {
        let d = clamp_util(demand_now);
        if d > self.ewma {
            d
        } else {
            self.ewma
        }
    }
}

impl Default for UtilEst {
    fn default() -> Self {
        UtilEst::new(0)
    }
}

/// 「想跑而没跑全」的判据余量移位：自上次唤醒以来，就绪等待的时长超过实跑时长的
/// `1/2^3`（12.5%）才算被饿。等一点点不算——健康系统上周期任务的排队等待通常远小于
/// 实跑，保持量该落就落；余量与 `util_fits_cpu` 族的 113/100 同量级。
pub const UTIL_EST_STARVED_SHIFT: u32 = 3;

/// 入睡前判定这一段是否「想跑而没跑全」（[`UtilEst::on_block`] 的 `starved` 入参）：
/// `wait_ticks` = 自上次唤醒以来在就绪环里等待的时长，`run_ticks` = 同期实跑的时长
/// （同一时钟域即可，单位不限）。
///
/// 没等过的恒为假（哪怕一步没跑——刚出生就睡的任务没有「想跑」）；等过且等待
/// 超过实跑的八分之一为真。`wait > run >> 3` 与 `8 × wait > run` 逐点等价
/// （宿主钉板 `starved_since_wake_matches_eightfold` 与 u128 乘法对拍），整数域内不溢出。
#[inline]
pub const fn starved_since_wake(wait_ticks: u64, run_ticks: u64) -> bool {
    wait_ticks != 0 && wait_ticks > run_ticks >> UTIL_EST_STARVED_SHIFT
}

/// 定点 EWMA（α = 1/4）：向 `sample` 收敛四分之一；双向向目标舍入，保证精确收敛不卡尾。
#[inline]
const fn ewma_quarter(old: u32, sample: u32) -> u32 {
    let num = (old as u64) * 3 + (sample as u64);
    if sample > old {
        ((num + 3) >> 2) as u32
    } else {
        (num >> 2) as u32
    }
}

// ============================================================================
// Wave 1+2: WALT / HybridUtil / MicroarchStats / ThermalCapTracker / Misfit
// ============================================================================

/// 8 ms 滑动窗口长度（WALT，高通/Android 风格窗口辅助负载追踪）。
pub const WALT_WINDOW_NS: u64 = 8_000_000;

/// 8 ms 窗口辅助负载追踪器（WALT）：弥补 PELT 对触控/帧突发爬坡慢的短板。
///
/// 单个 8 ms 窗口内即可拉满到 [`UTIL_MAX`]（1024）；空闲窗口里峰值按每窗 1/4 衰减。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaltWindow {
    win_start_ns: u64,
    curr_scaled_ns: u64,
    prev_demand: u32,
    recent_peak: u32,
}

impl WaltWindow {
    /// 新建全零窗口追踪器。
    pub const fn new() -> Self {
        WaltWindow { win_start_ns: 0, curr_scaled_ns: 0, prev_demand: 0, recent_peak: 0 }
    }

    /// 当前窗口起点时刻（纳秒）。
    #[inline]
    pub const fn win_start_ns(&self) -> u64 {
        self.win_start_ns
    }

    /// 当前窗口已累积的按运行尺度折算的运行时间（纳秒）。
    #[inline]
    pub const fn curr_scaled_ns(&self) -> u64 {
        self.curr_scaled_ns
    }

    /// 上一个刚关闭窗口的需求值（0..=`UTIL_MAX`）。
    #[inline]
    pub const fn prev_demand(&self) -> u32 {
        self.prev_demand
    }

    /// 近期窗口需求峰值（每个空闲窗口衰减 1/4，0..=`UTIL_MAX`）。
    #[inline]
    pub const fn recent_peak(&self) -> u32 {
        self.recent_peak
    }

    /// 当前有效 WALT 需求（0..=`UTIL_MAX`）：当前窗口进度、上窗需求与近期峰值取大。
    #[inline]
    pub const fn demand(&self) -> u32 {
        let capped =
            if self.curr_scaled_ns > WALT_WINDOW_NS { WALT_WINDOW_NS } else { self.curr_scaled_ns };
        let curr = ((capped * UTIL_MAX as u64) / WALT_WINDOW_NS) as u32;
        let a = if curr > self.prev_demand { curr } else { self.prev_demand };
        let b = if a > self.recent_peak { a } else { self.recent_peak };
        clamp_util(b)
    }

    #[inline]
    const fn is_quiescent(&self) -> bool {
        self.curr_scaled_ns == 0 && self.prev_demand == 0 && self.recent_peak == 0
    }

    #[inline]
    fn close_current_window(&mut self) {
        let capped = self.curr_scaled_ns.min(WALT_WINDOW_NS);
        let closed = clamp_util(((capped * UTIL_MAX as u64) / WALT_WINDOW_NS) as u32);
        self.prev_demand = closed;
        let decayed = (self.recent_peak * 3) >> 2;
        self.recent_peak = if closed > decayed { closed } else { decayed };
        self.curr_scaled_ns = 0;
        self.win_start_ns = self.win_start_ns.saturating_add(WALT_WINDOW_NS);
    }

    #[inline]
    fn decay_idle_windows(&mut self, count: u64) {
        if count == 0 {
            return;
        }
        self.prev_demand = 0;
        let mut i = 0;
        while i < count && self.recent_peak > 0 {
            self.recent_peak = (self.recent_peak * 3) >> 2;
            i += 1;
        }
        self.win_start_ns = self.win_start_ns.saturating_add(count.saturating_mul(WALT_WINDOW_NS));
    }

    /// 推进空闲时间到 `now_ns`：关闭已跨过的窗口，每个空闲窗口把 `recent_peak` 衰减 1/4。
    pub fn on_idle(&mut self, now_ns: u64) {
        if self.is_quiescent() {
            if now_ns >= self.win_start_ns {
                self.win_start_ns = now_ns;
            }
            return;
        }
        if now_ns < self.win_start_ns {
            return;
        }
        let elapsed = now_ns - self.win_start_ns;
        if elapsed < WALT_WINDOW_NS {
            return;
        }
        self.close_current_window();
        let extra_idle = (elapsed / WALT_WINDOW_NS) - 1;
        self.decay_idle_windows(extra_idle);
    }

    /// 记入一段在 `now_ns` 结束、时长 `delta_ns`、运行尺度 `scale` 的执行。
    pub fn on_run(&mut self, now_ns: u64, delta_ns: u64, scale: u32) {
        if delta_ns == 0 {
            self.on_idle(now_ns);
            return;
        }
        let run_start = now_ns.saturating_sub(delta_ns);
        if self.is_quiescent() {
            self.win_start_ns = run_start;
        } else if run_start > self.win_start_ns {
            self.on_idle(run_start);
            if self.is_quiescent() {
                self.win_start_ns = run_start;
            }
        }
        if now_ns < self.win_start_ns {
            return;
        }
        let s = clamp_util(scale) as u64;
        let cursor = run_start.max(self.win_start_ns);
        let win_end = self.win_start_ns.saturating_add(WALT_WINDOW_NS);

        if now_ns < win_end {
            let part = now_ns - cursor;
            let scaled = (part * s + (UTIL_MAX as u64 / 2)) / UTIL_MAX as u64;
            self.curr_scaled_ns = self.curr_scaled_ns.saturating_add(scaled).min(WALT_WINDOW_NS);
            return;
        }

        // 填完当前窗口的剩余片段并关窗。
        let first_part = win_end - cursor;
        let first_scaled = (first_part * s + (UTIL_MAX as u64 / 2)) / UTIL_MAX as u64;
        self.curr_scaled_ns = self.curr_scaled_ns.saturating_add(first_scaled).min(WALT_WINDOW_NS);
        self.close_current_window();

        // 跨过的完整满载运行窗口（O(1) 界内收敛）。
        let after = now_ns.saturating_sub(self.win_start_ns);
        let full_wins = after / WALT_WINDOW_NS;
        let tail_ns = after % WALT_WINDOW_NS;
        if full_wins > 0 {
            let full_demand = s as u32;
            self.prev_demand = full_demand;
            if full_demand >= self.recent_peak {
                self.recent_peak = full_demand;
            } else {
                let mut i = 0;
                while i < full_wins && self.recent_peak > full_demand {
                    let decayed = (self.recent_peak * 3) >> 2;
                    self.recent_peak = if full_demand > decayed { full_demand } else { decayed };
                    i += 1;
                }
            }
            self.win_start_ns =
                self.win_start_ns.saturating_add(full_wins.saturating_mul(WALT_WINDOW_NS));
        }
        if tail_ns > 0 {
            let tail_scaled = (tail_ns * s + (UTIL_MAX as u64 / 2)) / UTIL_MAX as u64;
            self.curr_scaled_ns = tail_scaled.min(WALT_WINDOW_NS);
        }
    }
}

impl Default for WaltWindow {
    fn default() -> Self {
        WaltWindow::new()
    }
}

/// WALT + PELT + UtilEst 三路融合的任务需求追踪器。
///
/// - `walt`：8 ms 窗口快速响应触控/帧突发；
/// - `pelt`：频率与核容量不变的平滑稳态需求；
/// - `est`：跨长睡眠保留历史需求估计。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HybridUtil {
    pub pelt: TaskUtil,
    pub est: UtilEst,
    pub walt: WaltWindow,
}

impl HybridUtil {
    /// 新建：时刻 `now_ns`、初值 `init_util`（越界钳到 `0..=UTIL_MAX`）。
    pub const fn new(now_ns: u64, init_util: u32) -> Self {
        let u = clamp_util(init_util);
        HybridUtil { pelt: TaskUtil::new(now_ns, u), est: UtilEst::new(u), walt: WaltWindow::new() }
    }

    /// 未经 UClamp 夹取的三路融合原始需求。
    ///
    /// Wave 2AM：EAS v2 的加法负载必须用这个“实际工作量”读数；
    /// `effective_demand` 是性能/容量底线，不是本核真实占用。
    #[inline]
    pub fn raw_demand(&self) -> u32 {
        let p = self.pelt.util();
        p.max(self.est.read(p)).max(self.walt.demand())
    }

    /// 经 `[uclamp_min, uclamp_max]` 夹取后的三路融合有效需求。
    #[inline]
    pub fn effective_demand(&self, uclamp_min: u32, uclamp_max: u32) -> u32 {
        clamp_demand(self.raw_demand(), uclamp_min, uclamp_max)
    }

    /// 任务开始运行或运行中周期结清/换尺度。
    pub fn on_running(&mut self, now_ns: u64, scale: u32) {
        if self.pelt.is_running() {
            let delta = now_ns.saturating_sub(self.pelt.last_ns());
            let prev_scale = self.pelt.scale();
            self.walt.on_run(now_ns, delta, prev_scale);
        } else {
            self.walt.on_idle(now_ns);
        }
        self.pelt.start(now_ns, scale);
    }

    /// 任务入睡：先结清最后一段运行或空闲，再采样 `UtilEst`。
    pub fn on_sleep(&mut self, now_ns: u64, scale: u32, was_running: bool, starved: bool) {
        let delta = now_ns.saturating_sub(self.pelt.last_ns());
        if was_running {
            let run_s = if self.pelt.is_running() { self.pelt.scale() } else { clamp_util(scale) };
            self.walt.on_run(now_ns, delta, run_s);
        } else {
            self.walt.on_idle(now_ns);
        }
        self.pelt.stop(now_ns);
        self.est.on_block(self.pelt.util(), clamp_util(scale), starved);
    }

    /// 任务从睡眠中唤醒：结清睡眠衰减并记录唤醒时刻的 PELT 读数。
    pub fn on_wake(&mut self, now_ns: u64) {
        self.pelt.settle(now_ns);
        self.walt.on_idle(now_ns);
        let _ = self.est.on_wake(self.pelt.util());
    }

    /// 任务被抢占或主动让出离核（仍在就绪环，未入睡）：结清本段运行并停止 PELT 计跑，
    /// 避免在就绪队列等待的墙钟时间被误算为 100% 运行占用。WALT 段沿用 PELT 记下的
    /// 上一段尺度，不读 `scale`——形参保留只为与 [`Self::on_sleep`] 同形。
    pub fn on_preempt(&mut self, now_ns: u64, _scale: u32) {
        if self.pelt.is_running() {
            let delta = now_ns.saturating_sub(self.pelt.last_ns());
            self.walt.on_run(now_ns, delta, self.pelt.scale());
            self.pelt.stop(now_ns);
        } else {
            self.walt.on_idle(now_ns);
        }
    }
}

impl Default for HybridUtil {
    fn default() -> Self {
        HybridUtil::new(0, 0)
    }
}

/// AMU/PMU 采样最小核心周期数：低于此阈值的微小窗口被忽略，避免噪声。
pub const AMU_MIN_CORE_CYCLES: u64 = 4096;

/// ARMv8.4-AMUv1 / PMUv3 微架构工作负载分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicroarchClass {
    Unknown,
    Balanced,
    ComputeBound,
    MemoryBound,
}

impl Default for MicroarchClass {
    fn default() -> Self {
        MicroarchClass::Unknown
    }
}

/// 无 `u128` 除法的 Q10 比值计算（要求调用方保证 `den >= AMU_MIN_CORE_CYCLES`）。
#[inline]
const fn ratio_q10(num: u64, den: u64, cap: u32) -> u32 {
    let raw = if num <= (u64::MAX >> 10) { (num << 10) / den } else { num / (den >> 10) };
    if raw > cap as u64 {
        cap
    } else {
        raw as u32
    }
}

/// 基于 ARMv8.4-AMUv1 / PMUv3 硬件计数器的定点 EWMA 微架构分类器。
///
/// 维护 Q10 定点（1.0 = 1024）的 IPC 与访存停顿占比 EWMA（α = 1/4），
/// 并以带死区的迟滞阈值抑制分类抖动。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MicroarchStats {
    ipc_q10: u32,
    mem_stall_q10: u32,
    samples: u32,
    class: MicroarchClass,
}

impl MicroarchStats {
    /// 新建未分类状态（`samples = 0`, `class = MicroarchClass::Unknown`）。
    pub const fn new() -> Self {
        MicroarchStats {
            ipc_q10: 0,
            mem_stall_q10: 0,
            samples: 0,
            class: MicroarchClass::Unknown,
        }
    }

    /// IPC 的 Q10 定点 EWMA（1024 = 1.0 IPC）。
    #[inline]
    pub const fn ipc_q10(&self) -> u32 {
        self.ipc_q10
    }

    /// 访存停顿占比的 Q10 定点 EWMA（0..=1024，1024 = 100% 停顿）。
    #[inline]
    pub const fn mem_stall_q10(&self) -> u32 {
        self.mem_stall_q10
    }

    /// 已采纳的有效窗口样本数（饱和计数）。
    #[inline]
    pub const fn samples(&self) -> u32 {
        self.samples
    }

    /// 当前迟滞分类结果。
    #[inline]
    pub const fn class(&self) -> MicroarchClass {
        self.class
    }

    /// 喂入一段硬件计数器增量：`delta_core < 4096` 的微小窗口直接忽略。
    pub fn update(&mut self, delta_core: u64, delta_inst: u64, delta_mem_stall: u64) {
        if delta_core < AMU_MIN_CORE_CYCLES {
            return;
        }
        let sample_ipc = ratio_q10(delta_inst, delta_core, 16 * UTIL_MAX);
        let sample_stall = ratio_q10(delta_mem_stall, delta_core, UTIL_MAX);

        if self.samples == 0 {
            self.ipc_q10 = sample_ipc;
            self.mem_stall_q10 = sample_stall;
        } else {
            self.ipc_q10 = ewma_quarter(self.ipc_q10, sample_ipc);
            self.mem_stall_q10 = ewma_quarter(self.mem_stall_q10, sample_stall);
        }
        self.samples = self.samples.saturating_add(1);

        if self.samples < 2 {
            self.class = MicroarchClass::Unknown;
            return;
        }

        let enter_mem = self.mem_stall_q10 >= 512 && self.ipc_q10 <= 768;
        let enter_comp = self.ipc_q10 >= 1280 && self.mem_stall_q10 <= 256;

        self.class = match self.class {
            MicroarchClass::MemoryBound => {
                if self.mem_stall_q10 < 384 || self.ipc_q10 > 896 {
                    if enter_comp {
                        MicroarchClass::ComputeBound
                    } else {
                        MicroarchClass::Balanced
                    }
                } else {
                    MicroarchClass::MemoryBound
                }
            }
            MicroarchClass::ComputeBound => {
                if self.ipc_q10 < 1088 || self.mem_stall_q10 > 384 {
                    if enter_mem {
                        MicroarchClass::MemoryBound
                    } else {
                        MicroarchClass::Balanced
                    }
                } else {
                    MicroarchClass::ComputeBound
                }
            }
            MicroarchClass::Unknown | MicroarchClass::Balanced => {
                if enter_mem {
                    MicroarchClass::MemoryBound
                } else if enter_comp {
                    MicroarchClass::ComputeBound
                } else {
                    MicroarchClass::Balanced
                }
            }
        };
    }
}

impl Default for MicroarchStats {
    fn default() -> Self {
        MicroarchStats::new()
    }
}

/// 热节流与 RT 占用扣除后的每核有效算力下限（防除零与彻底饿死）。
pub const THERMAL_CAP_FLOOR: u32 = 64;

/// 热压与容量反转追踪器（支持频率上限折算 EWMA 与 RT 算力扣除）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThermalCapTracker {
    cap_orig: u32,
    pressure_ewma: u32,
    rt_util: u32,
    inverted: bool,
}

impl ThermalCapTracker {
    /// 新建：原始算力 `cap_orig`（越界钳到 `0..=UTIL_MAX`）。
    pub const fn new(cap_orig: u32) -> Self {
        ThermalCapTracker {
            cap_orig: clamp_util(cap_orig),
            pressure_ewma: 0,
            rt_util: 0,
            inverted: false,
        }
    }

    /// 核的原始算力。
    #[inline]
    pub const fn cap_orig(&self) -> u32 {
        self.cap_orig
    }

    /// 当前热压 EWMA（从 `cap_orig` 扣除的算力损失）。
    #[inline]
    pub const fn pressure_ewma(&self) -> u32 {
        self.pressure_ewma
    }

    /// 当前实时任务（RT）占用的算力。
    #[inline]
    pub const fn rt_util(&self) -> u32 {
        self.rt_util
    }

    /// 是否处于高档核有效算力低于低档核的容量反转态。
    #[inline]
    pub const fn is_inverted(&self) -> bool {
        self.inverted
    }

    /// 根据当前热限频上限 `freq_cap_khz` 与最高频 `freq_max_khz` 更新热压 EWMA（α = 1/4）。
    pub fn update_freq_cap(&mut self, freq_cap_khz: u32, freq_max_khz: u32) {
        let instant_pressure = if freq_max_khz == 0 || freq_cap_khz >= freq_max_khz {
            0
        } else {
            let capped = ((self.cap_orig as u64 * freq_cap_khz as u64) / freq_max_khz as u64) as u32;
            self.cap_orig.saturating_sub(capped)
        };
        self.pressure_ewma = ewma_quarter(self.pressure_ewma, instant_pressure);
    }

    /// 更新当前核上 RT 任务的算力占用（越界钳到 `0..=UTIL_MAX`）。
    pub fn update_rt_util(&mut self, rt_util: u32) {
        self.rt_util = clamp_util(rt_util);
    }

    /// 结合低档核有效算力更新并返回容量反转状态（带 10% 退出迟滞）。
    pub fn update_inversion(&mut self, low_tier_eff: u32) -> bool {
        self.inverted =
            check_capacity_inversion(self.effective_capacity(), low_tier_eff, self.inverted);
        self.inverted
    }

    /// 扣除热压与 RT 占用后的有效可用算力（不低于 [`THERMAL_CAP_FLOOR`] = 64）。
    #[inline]
    pub const fn effective_capacity(&self) -> u32 {
        if self.cap_orig == 0 {
            return 0;
        }
        let floor = if self.cap_orig < THERMAL_CAP_FLOOR {
            self.cap_orig
        } else {
            THERMAL_CAP_FLOOR
        };
        let eff = self.cap_orig.saturating_sub(self.pressure_ewma).saturating_sub(self.rt_util);
        if eff < floor {
            floor
        } else {
            eff
        }
    }
}

/// 容量反转判定（10% 退出迟滞防热振荡）：
/// - 进入反转：`high_tier_eff < low_tier_eff`；
/// - 退出反转：`high_tier_eff >= low_tier_eff + low_tier_eff / 10`。
#[inline]
pub const fn check_capacity_inversion(
    high_tier_eff: u32,
    low_tier_eff: u32,
    was_inverted: bool,
) -> bool {
    if was_inverted {
        let exit_threshold = low_tier_eff.saturating_add(low_tier_eff / 10);
        high_tier_eff < exit_threshold
    } else {
        high_tier_eff < low_tier_eff
    }
}

/// 迁移后的缓存热期（2 ms）：热期内抑制迁移，防止异构核档位间来回乒乓。
pub const CACHE_HOT_NS: u64 = 2_000_000;

/// 连续满足降核条件多少拍才触发向下收拢（[`MisfitDecision::DownPack`]）。
pub const DOWN_PACK_STREAK: u8 = 3;

/// 异构核适配迁移判定结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MisfitDecision {
    /// 留在当前核档位。
    None,
    /// 当前核档位放不下，向更高算力档位上迁。
    UpMigrate,
    /// 需求持续可被更低档位容纳，向更低功耗档位收拢。
    DownPack,
}

/// 评估异构核上的 misfit 上迁与低负载下拢决策。
///
/// - 缓存热期：`last_mig_ns != 0 && now_ns.saturating_sub(last_mig_ns) < CACHE_HOT_NS` 时直接返回 `None`；
/// - 上迁（`UpMigrate`）：当前档位放不下（`!fits_capacity(demand, cur_cap_eff)`）、存在更高有效算力档位
///   （`higher_tier_cap_eff > cur_cap_eff`）、且非「已在 Mid/Big（`lower_tier_cap_eff > 0`）的
///   `MemoryBound` 任务向 Prime 跃迁」，并在 `fit_streak` 触发后返回 `UpMigrate`；
/// - 下拢（`DownPack`）：`lower_tier_cap_eff > 0` 且 `fits_capacity(demand, lower_tier_cap_eff)` 连续
///   达到 `down_streak >= 3` 时返回 `DownPack`。
#[allow(clippy::too_many_arguments)]
pub fn evaluate_misfit(
    demand: u32,
    cur_cap_eff: u32,
    lower_tier_cap_eff: u32,
    higher_tier_cap_eff: u32,
    microarch: MicroarchClass,
    fit_streak: &mut FitStreak,
    down_streak: &mut u8,
    last_mig_ns: u64,
    now_ns: u64,
) -> MisfitDecision {
    if last_mig_ns != 0 && now_ns.saturating_sub(last_mig_ns) < CACHE_HOT_NS {
        return MisfitDecision::None;
    }

    if !fits_capacity(demand, cur_cap_eff) {
        let suppress_mem_prime =
            microarch == MicroarchClass::MemoryBound && lower_tier_cap_eff > 0;
        if higher_tier_cap_eff > cur_cap_eff && !suppress_mem_prime {
            *down_streak = 0;
            if fit_streak.observe(false) {
                return MisfitDecision::UpMigrate;
            }
            return MisfitDecision::None;
        }
        fit_streak.reset();
    } else {
        fit_streak.observe(true);
    }

    if lower_tier_cap_eff > 0 && fits_capacity(demand, lower_tier_cap_eff) {
        *down_streak = down_streak.saturating_add(1);
        if *down_streak >= DOWN_PACK_STREAK {
            return MisfitDecision::DownPack;
        }
    } else {
        *down_streak = 0;
    }

    MisfitDecision::None
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_emface::{
        EWMA_ALPHA_SHIFT as EM_ALPHA, OVERUTIL_THRESHOLD as EM_OVERUTIL, UTIL_WINDOW_HZ as EM_HZ,
    };

    // ---- 与 berry-emface 每核 EWMA 的常数互钉（编译期）----

    const _: () = assert!(WINDOW_HZ == EM_HZ, "拍频须与每核 EWMA 的窗频相等");
    const _: () = assert!(EWMA_ALPHA_SHIFT == EM_ALPHA, "平滑系数须与每核 EWMA 相等");
    const _: () = assert!(OVERUTIL_THRESHOLD == EM_OVERUTIL, "过载阈值须与每核 EWMA 的相等");

    const MS: u64 = QUANTUM_NS;
    const TICK: u64 = TICK_NS;

    /// 实数参考模型：同一套量化、尾数分账与事件，衰减系数不取整。
    #[derive(Clone, Copy)]
    struct Ref {
        u: f64,
        scale: f64,
        running: bool,
        last: u64,
        rem: [f64; 2],
    }

    impl Ref {
        fn new(now: u64, util: u32) -> Self {
            Ref { u: util as f64, scale: 0.0, running: false, last: now, rem: [0.0; 2] }
        }
        fn settle(&mut self, now: u64) {
            let now = now.max(self.last);
            let idx = self.running as usize;
            let total = (now - self.last) as f64 + self.rem[idx];
            self.last = now;
            let quanta = (total / QUANTUM_NS as f64).floor();
            self.rem[idx] = total - quanta * QUANTUM_NS as f64;
            let q = quanta as u64;
            let k = (q / QUANTA_PER_TICK).min(DECAY_TICKS) as i32;
            let j = (q % QUANTA_PER_TICK) as f64;
            let d = 0.875f64.powi(k) * 0.875f64.powf(j / QUANTA_PER_TICK as f64);
            let t = if self.running { self.scale } else { 0.0 };
            self.u = t + (self.u - t) * d;
        }
        fn start(&mut self, now: u64, scale: u32) {
            self.settle(now);
            self.scale = clamp_util(scale) as f64;
            self.running = true;
        }
        fn stop(&mut self, now: u64) {
            self.settle(now);
            self.running = false;
        }
        fn rescale(&mut self, now: u64, scale: u32) {
            self.settle(now);
            self.scale = clamp_util(scale) as f64;
        }
    }

    /// 确定性伪随机数（线性同余）。
    fn lcg(state: &mut u64) -> u64 {
        *state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *state >> 11
    }

    /// 恒定尺度下「每周期跑 `run_ms` 毫秒、歇到 `period_ms` 毫秒」地跑到稳态后，
    /// 逐毫秒采样一个周期，回需求的时间平均与所用尺度。
    fn steady_average(cap: u32, cap_factor: u32, ff: u32, run_ms: u64, period_ms: u64) -> (f64, u32) {
        let scale = run_scale(cap, cap_factor, ff);
        let mut t = TaskUtil::new(0, 0);
        let mut now = 0u64;
        for _ in 0..200 {
            t.start(now, scale);
            now += run_ms * MS;
            t.stop(now);
            now += (period_ms - run_ms) * MS;
        }
        let mut sum = 0u64;
        t.start(now, scale);
        for i in 0..period_ms {
            if i == run_ms {
                t.stop(now);
            }
            now += MS;
            t.settle(now);
            sum += t.util() as u64;
        }
        t.stop(now);
        (sum as f64 / period_ms as f64, scale)
    }

    #[test]
    fn decay_tables_match_reference() {
        for (j, &v) in FINE_DECAY.iter().enumerate() {
            let want = 0.875f64.powf(j as f64 / QUANTA_PER_TICK as f64) * (1u64 << D) as f64;
            assert!((v as f64 - want).abs() <= 1.0, "FINE[{j}]={v} 期望 {want}");
        }
        for (k, &v) in TICK_DECAY.iter().enumerate() {
            let want = 0.875f64.powi(k as i32) * (1u64 << D) as f64;
            assert!((v as f64 - want).abs() <= 1.0, "TICK[{k}]={v} 期望 {want}");
        }
        assert_eq!(TICK_DECAY[0], 1 << D);
        assert_eq!(TICK_DECAY[1], FINE_DECAY[QUANTA_PER_TICK as usize]);
        assert_eq!(*TICK_DECAY.last().unwrap(), 0);
        for w in TICK_DECAY.windows(2) {
            assert!(w[0] >= w[1]);
        }
        for w in FINE_DECAY.windows(2) {
            assert!(w[0] >= w[1]);
        }
        // 末项之前还没有衰完。
        assert!(TICK_DECAY[TICK_DECAY.len() - 2] > 0);
        assert_eq!(TICK_NS, 10_000_000);
        assert_eq!(QUANTUM_NS, 1_000_000);
    }

    #[test]
    fn running_converges_to_scale() {
        for s in [1u32, 7, 128, 300, 512, 1023, 1024] {
            let mut t = TaskUtil::new(0, 0);
            t.start(0, s);
            t.settle(TICK);
            let want1 = (s as f64 / 8.0).round() as i32;
            assert!((t.util() as i32 - want1).abs() <= 1, "s={s} 一拍后 {} 期望约 {want1}", t.util());
            t.settle(2 * TICK);
            let want2 = (s as f64 * 15.0 / 64.0).round() as i32;
            assert!((t.util() as i32 - want2).abs() <= 1, "s={s} 两拍后 {} 期望约 {want2}", t.util());
            t.settle(20 * TICK);
            let want20 = (s as f64 * (1.0 - 0.875f64.powi(20))).round() as i32;
            assert!((t.util() as i32 - want20).abs() <= 1, "s={s} 二十拍后 {} 期望约 {want20}", t.util());
            // 衰减到底看的是「这一段的长度」：离上次结算满 DECAY_TICKS 拍才恰等于尺度。
            t.settle((20 + DECAY_TICKS) * TICK);
            assert_eq!(t.util_q10(), s << Q, "s={s} 衰减到底后须恰等于尺度");
            assert!(t.util() <= UTIL_MAX);
        }
    }

    #[test]
    fn off_decays_to_zero() {
        let mut t = TaskUtil::new(0, 1024);
        assert!(!t.is_running());
        t.settle(TICK);
        assert_eq!(t.util_q10(), 896 << Q, "一拍余 7/8");
        t.settle((1 + DECAY_TICKS) * TICK);
        assert_eq!(t.util_q10(), 0);
        t.settle(1000 * TICK);
        assert_eq!(t.util(), 0);
    }

    #[test]
    fn invariance_core_changes_frequency_does_not() {
        // 核变了、频率没变：同一段工作在小核上跑四倍长，需求相同。
        let (big, big_scale) = steady_average(1024, 1024, 1024, 5, 20);
        let (small, small_scale) = steady_average(256, 1024, 1024, 20, 20);
        assert_eq!((big_scale, small_scale), (1024, 256));
        assert!((big - small).abs() <= 1.5, "核变了需求须不变：{big} 对 {small}");
        assert!((big - 256.0).abs() <= 1.5, "时间平均应约等于工作量 / 周期 = 256：{big}");
        // 有牙：只量占空比的记账在两种情形下是 25% 对 100%（256 对 1024），
        // 与本面的 256 对 256 分得清——记账若无视尺度，小核那一腿就成了 1024。
        let duty_only_big: f64 = 5.0 / 20.0 * 1024.0;
        let duty_only_small: f64 = 20.0 / 20.0 * 1024.0;
        assert!((duty_only_small - duty_only_big - 768.0).abs() < 1e-9);
        assert!((duty_only_small - small).abs() > 700.0);
    }

    #[test]
    fn invariance_frequency_changes_core_does_not() {
        // 频率变了、核没变：同一颗核降到一半频率，同一段工作跑两倍长，需求相同。
        let (full, full_scale) = steady_average(1024, 1024, 1024, 5, 20);
        let (half, half_scale) = steady_average(1024, 1024, freq_factor(500_000, 1_000_000), 10, 20);
        assert_eq!((full_scale, half_scale), (1024, 512));
        assert!((full - half).abs() <= 1.5, "频率变了需求须不变：{full} 对 {half}");
        // 有牙：只量占空比的记账是 256 对 512。
        assert!((10.0 / 20.0 * 1024.0 - half).abs() > 200.0);
        // 两路系数正交可换：算力一半乘频率满，等于算力满乘频率一半。
        assert_eq!(run_scale(512, 1024, 1024), run_scale(1024, 1024, 512));
        let (via_cap, via_cap_scale) = steady_average(512, 1024, 1024, 10, 20);
        assert_eq!(via_cap_scale, 512);
        assert!((via_cap - half).abs() <= 1.5, "两路系数须等价：{via_cap} 对 {half}");
        // 容量系数一路单独起作用：变形核把容量系数降到一半，等于算力减半。
        let (via_factor, via_factor_scale) = steady_average(1024, 512, 1024, 10, 20);
        assert_eq!(via_factor_scale, 512);
        assert!((via_factor - half).abs() <= 1.5, "容量系数一路须与算力一路等价：{via_factor} 对 {half}");
        // 只调频：容量两路都不动，尺度随频率变。
        assert_eq!(run_scale(300, 1024, freq_factor(250_000, 1_000_000)), 75);
        assert_eq!(run_scale(300, 1024, freq_factor(750_000, 1_000_000)), 225);
    }

    #[test]
    fn invariance_table_same_work_same_period() {
        // 每周期工作量 5 × 1024 = 5120（毫秒 × 尺度单位），周期都是 40 毫秒：
        // 四种核上跑的长短差八倍，需求的时间平均都约等于 128。
        let rows = [(1024u32, 5u64), (512, 10), (256, 20), (128, 40)];
        let mut averages = Vec::new();
        for (cap, run_ms) in rows {
            let (avg, scale) = steady_average(cap, 1024, 1024, run_ms, 40);
            assert_eq!(scale, cap);
            assert!((avg - 128.0).abs() <= 1.5, "cap={cap}：{avg}");
            averages.push(avg);
        }
        for a in &averages {
            for b in &averages {
                assert!((a - b).abs() <= 1.5, "{a} 对 {b}");
            }
        }
        // 工作量翻倍需求翻倍；周期拉长而工作量不变需求减半。
        let (double_work, _) = steady_average(1024, 1024, 1024, 10, 40);
        assert!((double_work - 256.0).abs() <= 1.5, "{double_work}");
        let (long_period, _) = steady_average(1024, 1024, 1024, 5, 80);
        assert!((long_period - 64.0).abs() <= 1.5, "{long_period}");
    }

    #[test]
    fn closed_form_matches_reference_on_random_events() {
        let mut seed = 0x33_2026_1205u64;
        for round in 0..8u64 {
            let mut t = TaskUtil::new(0, (lcg(&mut seed) % 1025) as u32);
            let mut r = Ref::new(0, t.util());
            let mut now = 0u64;
            for i in 0..2000u64 {
                now += lcg(&mut seed) % 50_000_000;
                match lcg(&mut seed) % 4 {
                    0 | 1 => {
                        let s = (lcg(&mut seed) % 1400) as u32;
                        t.start(now, s);
                        r.start(now, s);
                    }
                    2 => {
                        t.stop(now);
                        r.stop(now);
                    }
                    _ => {
                        let s = (lcg(&mut seed) % 1400) as u32;
                        t.rescale(now, s);
                        r.rescale(now, s);
                    }
                }
                if i % 97 == 0 {
                    t.settle(now);
                    r.settle(now);
                }
                assert!(t.util() <= UTIL_MAX, "round {round} 第 {i} 步越界");
                let diff = (t.util_q10() as f64 - r.u * 1024.0).abs();
                assert!(diff <= 256.0, "round {round} 第 {i} 步：{} 对 {}（差 {diff}）", t.util_q10(), r.u * 1024.0);
            }
            assert_eq!(t.is_running(), r.running);
            assert_eq!(t.last_ns(), r.last);
        }
    }

    #[test]
    fn sub_quantum_tail_is_kept_per_state() {
        // 对称交替（每 400 微秒换一次跑停，比量子短）：不卡死，终值约半格。
        let mut t = TaskUtil::new(0, 0);
        let mut now = 0u64;
        for _ in 0..2000 {
            t.start(now, UTIL_MAX);
            now += 400_000;
            t.stop(now);
            now += 400_000;
        }
        t.settle(now);
        assert!((t.util() as f64 - 512.0).abs() <= 40.0, "对称交替终值 {}", t.util());
        // 短跑长歇（每毫秒跑 100 微秒）：跑的零头不许记到歇的账上——终值约 102
        // （一个周期内有十几的锯齿，容差放宽到 10）。
        // 尾数若混记，每次凑满量子的都是跟着的那段长歇，需求会衰到 0。
        let mut s = TaskUtil::new(0, 0);
        let mut now = 0u64;
        for _ in 0..2000 {
            s.start(now, UTIL_MAX);
            now += 100_000;
            s.stop(now);
            now += 900_000;
        }
        s.settle(now);
        assert!((s.util() as f64 - 102.4).abs() <= 10.0, "短跑长歇终值 {}", s.util());
        // 长跑短歇对称的一面（每毫秒跑 900 微秒）：终值约 922。
        let mut l = TaskUtil::new(0, 0);
        let mut now = 0u64;
        for _ in 0..2000 {
            l.start(now, UTIL_MAX);
            now += 900_000;
            l.stop(now);
            now += 100_000;
        }
        l.settle(now);
        assert!((l.util() as f64 - 921.6).abs() <= 10.0, "长跑短歇终值 {}", l.util());
        // 小核上的短跑长歇：需求跟着尺度缩。
        let mut m = TaskUtil::new(0, 0);
        let mut now = 0u64;
        for _ in 0..2000 {
            m.start(now, 256);
            now += 100_000;
            m.stop(now);
            now += 900_000;
        }
        m.settle(now);
        assert!((m.util() as f64 - 25.6).abs() <= 4.0, "小核短跑长歇终值 {}", m.util());
    }

    #[test]
    fn transition_laws() {
        // 初值不被出生前的时光衰减；同一时刻再结清是空操作。
        let mut t = TaskUtil::new(1_000, 128);
        assert_eq!((t.util(), t.is_running(), t.scale(), t.last_ns()), (128, false, 0, 1_000));
        t.settle(1_000);
        assert_eq!(t.util_q10(), 128 << Q);
        // 开跑一拍：128 → 128 + (1024 - 128) / 8 = 240（精确）。
        t.start(1_000, UTIL_MAX);
        assert_eq!((t.is_running(), t.scale()), (true, 1024));
        t.settle(1_000 + TICK);
        assert_eq!(t.util_q10(), 240 << Q);
        // 已在跑再开跑 = 换尺度：同一时刻不衰减。
        t.start(1_000 + TICK, 512);
        assert_eq!((t.util_q10(), t.scale()), (240 << Q, 512));
        // 换尺度：先按旧尺度结清上一段（这里没有间隔），同一时刻不改值。
        t.rescale(1_000 + TICK, 512);
        assert_eq!(t.util_q10(), 240 << Q);
        // 换尺度后一拍：240 → 240 + (512 - 240) / 8 = 274（精确）。
        t.settle(1_000 + 2 * TICK);
        assert_eq!(t.util_q10(), 274 << Q);
        // 停跑：先按在跑结清，再向 0 衰减——同一时刻停跑不改值。
        t.stop(1_000 + 2 * TICK);
        assert_eq!((t.util_q10(), t.is_running()), (274 << Q, false));
        t.settle(1_000 + 3 * TICK);
        // 274 × 7/8 = 239.75：定点保住四分之一，不取整（239.75 × 1024 = 245504）。
        assert_eq!(t.util_q10(), 245_504);
        // 不在跑时停跑只结清；换尺度照记。
        t.stop(1_000 + 3 * TICK);
        t.rescale(1_000 + 3 * TICK, 300);
        assert_eq!((t.util_q10(), t.scale(), t.is_running()), (245_504, 300, false));
        // 尺度越界钳住；尺度 0 上跑等于不贡献。
        let mut z = TaskUtil::new(0, 0);
        z.start(0, 5000);
        assert_eq!(z.scale(), UTIL_MAX);
        let mut o = TaskUtil::new(0, 400);
        o.start(0, 0);
        o.settle(TICK);
        assert_eq!(o.util_q10(), 350 << Q);
        o.settle((1 + DECAY_TICKS) * TICK);
        assert_eq!(o.util_q10(), 0);
        // 值语义与默认值。
        let c1 = TaskUtil::new(5, 300);
        let c2 = c1;
        assert_eq!(c1, c2);
        let d = TaskUtil::default();
        assert_eq!((d.util(), d.is_running(), d.last_ns()), (0, false, 0));
        assert_ne!(c1, d);
        assert_eq!(format!("{:?}", TaskUtil::new(0, 0)), "TaskUtil { util_q: 0, scale: 0, running: false, last_ns: 0, rem_ns: [0, 0] }");
    }

    #[test]
    fn clock_and_overflow_edges() {
        // 时钟倒退：原地不动，不回拨记账时刻。
        let mut t = TaskUtil::new(10_000, 512);
        t.settle(5_000);
        assert_eq!((t.util_q10(), t.last_ns()), (512 << Q, 10_000));
        t.start(10_000, UTIL_MAX);
        t.settle(3_000);
        assert_eq!((t.util_q10(), t.last_ns(), t.is_running()), (512 << Q, 10_000, true));
        // 之后前进：从 10_000 起算——512 → 512 + (1024 - 512) / 8 = 576。
        t.settle(10_000 + TICK);
        assert_eq!(t.util_q10(), 576 << Q);
        // 极长间隔：衰到底、不溢出。
        t.stop(1_000_000);
        t.settle(u64::MAX);
        assert_eq!(t.util_q10(), 0);
        t.start(u64::MAX, UTIL_MAX);
        t.settle(u64::MAX);
        assert_eq!(t.util_q10(), 0);
        // 初值越界钳住。
        let c = TaskUtil::new(0, 9999);
        assert_eq!(c.util(), UTIL_MAX);
        // 值域：任意事件后 0 <= util <= UTIL_MAX，定点原值不超满格。
        let mut seed = 7u64;
        let mut x = TaskUtil::new(0, 0);
        let mut now = 0u64;
        for _ in 0..5000 {
            now += lcg(&mut seed) % 1_000_000_000;
            match lcg(&mut seed) % 3 {
                0 => x.start(now, lcg(&mut seed) as u32),
                1 => x.rescale(now, lcg(&mut seed) as u32),
                _ => x.stop(now),
            }
            assert!(x.util() <= UTIL_MAX);
            assert!(x.util_q10() <= UTIL_MAX << Q);
        }
    }

    #[test]
    fn scale_laws() {
        assert_eq!(freq_factor(1_000_000, 1_000_000), 1024);
        assert_eq!(freq_factor(500_000, 1_000_000), 512);
        assert_eq!(freq_factor(2_000_000, 1_000_000), 1024, "超过最高频率不放大");
        assert_eq!(freq_factor(500_000, 0), 1024, "最高频率未知不缩");
        assert_eq!(freq_factor(0, 1_000_000), 0);
        assert_eq!(freq_factor(333, 1000), 340, "向下取整：333 × 1024 / 1000 = 340.992");
        assert_eq!(run_scale(1024, 1024, 1024), 1024);
        assert_eq!(run_scale(300, 1024, 1024), 300);
        assert_eq!(run_scale(1024, 1024, 512), 512);
        assert_eq!(run_scale(1024, 512, 1024), 512);
        assert_eq!(run_scale(1024, 512, 512), 256);
        assert_eq!(run_scale(300, 1024, 333), 97, "300 × 333 / 1024 = 97.56");
        assert_eq!(run_scale(5000, 5000, 5000), 1024, "三路越界都钳住");
        assert_eq!(run_scale(300, 0, 1024), 0);
        assert_eq!(run_scale(0, 1024, 1024), 0);
        // Wave 2AF：热限频的降频量已在 ff 里，运行尺度只折一次——
        // 不再把 cap_factor 一起乘进去（1024→512→256 的双折洞）。
        assert_eq!(run_scale_thermal_once(1024, 1024), 1024);
        assert_eq!(run_scale_thermal_once(1024, 512), 512);
        assert_eq!(run_scale_thermal_once(640, 512), 320);
        assert_eq!(run_scale_thermal_once(640, 0), 0);
        assert_eq!(run_scale_thermal_once(0, 512), 0);
        assert_eq!(run_scale_thermal_once(5000, 5000), 1024, "两路越界都钳住");
        assert_eq!(invariant_cpu_util(1024, 300), 300);
        assert_eq!(invariant_cpu_util(512, 1024), 512);
        assert_eq!(invariant_cpu_util(1024, 1024), 1024);
        assert_eq!(invariant_cpu_util(9999, 300), 300);
        assert_eq!(invariant_cpu_util(100, 9999), 100);
        assert_eq!(invariant_cpu_util(333, 300), 97);
        assert_eq!(invariant_cpu_util(0, 1024), 0);
        // 同一个数两条路：独占一颗核的任务需求 → 尺度 = 占空比满格的每核不变占用。
        for s in [1u32, 64, 300, 1024] {
            let mut t = TaskUtil::new(0, 0);
            t.start(0, s);
            t.settle(DECAY_TICKS * TICK);
            assert_eq!(t.util(), invariant_cpu_util(UTIL_MAX, s));
        }
    }

    #[test]
    fn clamp_law() {
        assert_eq!(clamp_demand(300, 0, UTIL_MAX), 300);
        assert_eq!(clamp_demand(300, 512, UTIL_MAX), 512, "下限抬");
        assert_eq!(clamp_demand(900, 0, 512), 512, "上限压");
        assert_eq!(clamp_demand(300, 200, 400), 300);
        assert_eq!(clamp_demand(300, 400, 200), 200, "下限压不过上限");
        assert_eq!(clamp_demand(300, 0, 0), 0);
        assert_eq!(clamp_demand(0, UTIL_MAX, UTIL_MAX), UTIL_MAX);
        assert_eq!(clamp_demand(9999, 0, 9999), UTIL_MAX, "越界钳住");
        assert_eq!(clamp_demand(300, 9999, 0), 0);
        // 单调：放宽上限不降需求，抬高下限不降需求，结果不超满格。
        for u in [0u32, 1, 300, 1023, 1024] {
            assert!(clamp_demand(u, 0, 512) <= clamp_demand(u, 0, 1024));
            assert!(clamp_demand(u, 100, 1000) >= clamp_demand(u, 50, 1000));
            assert!(clamp_demand(u, 0, 1024) <= 1024);
        }
    }

    #[test]
    fn fit_law() {
        assert!(fits_capacity(0, 0), "容量 0 按 1 计：只有需求 0 放得下");
        assert!(!fits_capacity(1, 0));
        assert!(fits_capacity(819, 1024), "恰在阈值上放得下（过载是严格大于）");
        assert!(!fits_capacity(820, 1024));
        assert!(fits_capacity(239, 300));
        assert!(!fits_capacity(240, 300));
        assert!(fits_capacity(0, 1024));
        assert!(!fits_capacity(1024, 1024), "满格需求在哪颗核上都放不下");
        assert!(!fits_capacity(300, 300), "占满小核的任务在小核上就是放不下——misfit 的驱动例");
        assert!(fits_capacity(300, 512), "同一任务到大核上放得下");
        // 与 emface 的过载判据同式取反。
        for d in 0..=2048u32 {
            for c in [0u32, 1, 100, 300, 512, 1023, 1024, 2048] {
                assert_eq!(fits_capacity(d, c), !berry_emface::overutil_judgment(d, c), "d={d} c={c}");
            }
        }
        // 反函数：积放得下，再小 1 放不下。
        assert_eq!(min_capacity_for(0), 0);
        assert_eq!(min_capacity_for(819), 1024);
        assert_eq!(min_capacity_for(820), 1026, "1025 上是 floor(1025 × 819 / 1024) = 819，还差 1");
        for d in 0..=2048u32 {
            let c = min_capacity_for(d);
            assert!(fits_capacity(d, c), "d={d} c={c}");
            if c > 0 {
                assert!(!fits_capacity(d, c - 1), "d={d} c-1={}", c - 1);
            }
        }
        assert_eq!(spare_capacity(1024, 300), 724);
        assert_eq!(spare_capacity(300, 300), 0);
        assert_eq!(spare_capacity(300, 900), 0, "负数按 0");
        assert_eq!(spare_capacity(0, 0), 0);
    }

    #[test]
    fn fit_streak_law() {
        // 门槛 1：首拍不放得下即报；放得下清零。
        let mut s = FitStreak::new(1);
        assert_eq!((s.limit(), s.misses()), (1, 0));
        assert!(!s.observe(true));
        assert_eq!(s.misses(), 0);
        assert!(s.observe(false));
        assert_eq!(s.misses(), 1);
        assert!(s.observe(false), "持续不放得下持续报");
        assert!(!s.observe(true));
        assert_eq!(s.misses(), 0);
        assert!(s.observe(false), "门槛 1：清零后首拍即报");
        // 门槛 0 按 1 计。
        let mut z = FitStreak::new(0);
        assert_eq!(z.limit(), 1);
        assert!(!z.observe(true));
        assert!(z.observe(false));
        // 门槛 4：第四拍才报；中间一次放得下就从头数；reset 同。
        let mut s = FitStreak::new(4);
        assert!(!s.observe(false));
        assert!(!s.observe(false));
        assert!(!s.observe(false));
        assert_eq!(s.misses(), 3);
        assert!(s.observe(false));
        assert!(s.observe(false), "到门槛之后持续报");
        assert_eq!(s.misses(), 5);
        assert!(!s.observe(true));
        assert!(!s.observe(false));
        assert!(!s.observe(false));
        assert!(!s.observe(false));
        assert!(s.observe(false));
        s.reset();
        assert_eq!(s.misses(), 0);
        assert!(!s.observe(false));
        // 饱和：数不溢出。
        let mut s = FitStreak::new(2);
        s.misses = u32::MAX;
        assert!(s.observe(false));
        assert_eq!(s.misses(), u32::MAX);
        // 值语义。
        let a = FitStreak::new(3);
        let b = a;
        assert_eq!(a, b);
        assert_ne!(a, FitStreak::new(4));
        assert_eq!(format!("{a:?}"), "FitStreak { limit: 3, misses: 0 }");
    }

    #[test]
    fn util_est_survives_sleep_and_lightens_by_quarter() {
        // 重任务睡长觉：当前需求已衰到 0，放置读到的还是保持量。
        let mut e = UtilEst::new(900);
        for _ in 0..100 {
            assert_eq!(e.on_wake(0), 900, "睡一觉不掉");
        }
        assert_eq!(e.read(0), 900);
        // 轻下来（每次醒来跑一点点，入睡读数 1）：每采一次把差距收掉四分之一。
        let mut e = UtilEst::new(1024);
        for want in [768u32, 576, 432, 324, 243, 182, 136, 102, 76, 57, 43, 32, 24, 18, 13, 10] {
            assert_eq!(e.on_wake(0), e.ewma());
            e.on_block(1, UTIL_MAX, false);
            assert_eq!(e.ewma(), want);
            assert!(e.ewma() > 1, "保持量不降到读数以下");
        }
        // 死区托底：差距不到 10 就不再动。
        for _ in 0..20 {
            e.on_wake(0);
            e.on_block(1, UTIL_MAX, false);
        }
        assert_eq!(e.ewma(), 10);
        assert_eq!(e.read(1), 10);
        // 涨回去立即跟。
        e.on_wake(0);
        e.on_block(700, UTIL_MAX, false);
        assert_eq!(e.ewma(), 700);
    }

    #[test]
    fn util_est_rise_follows_immediately() {
        let mut e = UtilEst::new(300);
        assert_eq!(e.on_wake(100), 300, "入队时读的是两者的大");
        assert_eq!(e.ewma(), 300, "入队不改保持量");
        e.on_block(700, UTIL_MAX, false);
        assert_eq!(e.ewma(), 700);
        // 涨与平不看两条不采：核容量小、没跑全，照样跟。
        e.on_wake(700);
        e.on_block(800, 100, true);
        assert_eq!(e.ewma(), 800);
        e.on_wake(0);
        e.on_block(800, 0, true);
        assert_eq!(e.ewma(), 800);
        // 平：读数恰等于保持量。
        e.on_wake(0);
        e.on_block(800, UTIL_MAX, false);
        assert_eq!(e.ewma(), 800);
    }

    #[test]
    fn util_est_skip_when_unchanged_since_wake() {
        // 这一睡一醒没跑：入睡读数与入队时记的一样——不采，哪怕按下降律该动。
        let mut e = UtilEst::new(800);
        assert_eq!(e.on_wake(700), 800);
        e.on_block(700, UTIL_MAX, false);
        assert_eq!(e.ewma(), 800);
        // 跑了（读数变了）就采。
        e.on_wake(700);
        e.on_block(699, UTIL_MAX, false);
        assert_eq!(e.ewma(), 774, "差距 101：(3200 - 101) >> 2");
        // 被抢占、被偷走、迁核不采——接线处不调 on_block；这里钉读数不受读影响。
        assert_eq!(e.read(100), 774);
        assert_eq!(e.ewma(), 774);
    }

    #[test]
    fn util_est_deadzone_legs() {
        // 差 9：不动。
        let mut e = UtilEst::new(500);
        e.on_wake(0);
        e.on_block(491, UTIL_MAX, false);
        assert_eq!(e.ewma(), 500);
        // 差 10：动——(2000 - 10) >> 2 = 497。
        e.on_wake(0);
        e.on_block(490, UTIL_MAX, false);
        assert_eq!(e.ewma(), 497);
        assert_eq!(UTIL_EST_MARGIN, 10);
        assert_eq!(UTIL_EST_WEIGHT_SHIFT, 2);
    }

    #[test]
    fn util_est_over_capacity_legs() {
        // 读数超过所在核容量：没闲过，不动。
        let mut e = UtilEst::new(800);
        e.on_wake(0);
        e.on_block(700, 512, false);
        assert_eq!(e.ewma(), 800);
        // 容量够：动——(3200 - 100) >> 2 = 775。
        e.on_wake(0);
        e.on_block(700, 1024, false);
        assert_eq!(e.ewma(), 775);
        // 容量传 0：当不知道，照常采。
        let mut z = UtilEst::new(800);
        z.on_wake(0);
        z.on_block(700, 0, false);
        assert_eq!(z.ewma(), 775);
        // 容量越界钳到满格：照常采。
        let mut b = UtilEst::new(800);
        b.on_wake(0);
        b.on_block(700, 9999, false);
        assert_eq!(b.ewma(), 775);
        // 边界：读数恰等于容量不算超过——(3200 - 288) >> 2 = 728。
        let mut m = UtilEst::new(800);
        m.on_wake(0);
        m.on_block(512, 512, false);
        assert_eq!(m.ewma(), 728);
        // 涨的一路不受容量拦：读数超容量但不低于保持量，直接跟。
        let mut r = UtilEst::new(600);
        r.on_wake(0);
        r.on_block(700, 512, false);
        assert_eq!(r.ewma(), 700);
    }

    #[test]
    fn util_est_starved_legs() {
        // 想跑而没跑全：不动（降下去会低估）。
        let mut e = UtilEst::new(800);
        e.on_wake(0);
        e.on_block(700, UTIL_MAX, true);
        assert_eq!(e.ewma(), 800);
        // 跑全了：动。
        e.on_wake(0);
        e.on_block(700, UTIL_MAX, false);
        assert_eq!(e.ewma(), 775);
    }

    /// `starved_since_wake` 的钉板（期望手算）：没等过恒假；等过则等待超过
    /// 实跑的八分之一才真。逐点边界，并与「8 × 等待 > 实跑」（u128 乘法当参照）
    /// 对拍。
    #[test]
    fn starved_since_wake_matches_eightfold() {
        // 没等过：恒假——哪怕一步没跑、哪怕实跑顶格。
        assert!(!starved_since_wake(0, 0));
        assert!(!starved_since_wake(0, 7));
        assert!(!starved_since_wake(0, u64::MAX));
        // 等过而没跑：真。
        assert!(starved_since_wake(1, 0));
        // 实跑 7：八倍等待是 8 > 7，真；实跑 8：8 不大于 8，假（严格大于）。
        assert!(starved_since_wake(1, 7));
        assert!(!starved_since_wake(1, 8));
        // 实跑 1000：等待 125 → 1000 不大于 1000，假；126 → 1008 > 1000，真。
        assert!(!starved_since_wake(125, 1000));
        assert!(starved_since_wake(126, 1000));
        // 顶格不溢出：u64::MAX 的八倍要 128 位才放得下，移位形照判。
        assert!(starved_since_wake(u64::MAX, u64::MAX));
        assert!(starved_since_wake(1 << 61, u64::MAX));
        assert!(!starved_since_wake((1 << 61) - 1, u64::MAX));

        let rs = [0u64, 1, 2, 7, 8, 9, 15, 16, 17, 63, 64, 100, 999, 1000, 1001, 12345];
        for r in rs {
            // 实跑 r 的「八分之一取整」处假，再多一个周期真。
            let q = r >> 3; // 整数商，纯移位
            assert!(!starved_since_wake(q, r), "r={r}");
            assert!(starved_since_wake(q + 1, r), "r={r}");
            // 与「8 × 等待 > 实跑」逐点等价。
            for w in [0u64, 1, q, q + 1, q + 2, r, r + 1, u64::MAX] {
                assert_eq!(starved_since_wake(w, r), (w as u128) * 8 > r as u128, "w={w} r={r}");
            }
        }
    }

    #[test]
    fn util_est_read_takes_the_larger() {
        let e = UtilEst::new(500);
        assert_eq!(e.read(100), 500);
        assert_eq!(e.read(500), 500);
        assert_eq!(e.read(600), 600);
        assert_eq!(e.read(5000), UTIL_MAX, "越界钳住");
        assert_eq!(UtilEst::new(5000).ewma(), UTIL_MAX);
        // 值语义、默认值。
        let mut d = UtilEst::default();
        assert_eq!((d.ewma(), d.read(0), d.on_wake(0)), (0, 0, 0));
        assert_eq!(format!("{d:?}"), "UtilEst { ewma: 0, at_wake: 0 }");
        let a = UtilEst::new(300);
        let b = a;
        assert_eq!(a, b);
        assert_ne!(a, UtilEst::new(301));
    }

    #[test]
    fn util_est_invariants_on_random_sequences() {
        // 任意序列后：放置读到的值不低于当前需求；保持量只经「四分之一」一步下降，
        // 且降完仍高于这一段的读数。
        let mut seed = 0x2026_1205u64;
        let mut e = UtilEst::new((lcg(&mut seed) % 1025) as u32);
        let mut prev = e.ewma();
        for i in 0..5000u64 {
            let wake = (lcg(&mut seed) % 1100) as u32;
            let got = e.on_wake(wake);
            assert!(got >= wake.min(UTIL_MAX) && got >= e.ewma());
            let d = (lcg(&mut seed) % 1100) as u32;
            let cap = [0u32, 300, 512, 1024, 2048][(lcg(&mut seed) % 5) as usize];
            let starved = lcg(&mut seed) % 2 == 1;
            e.on_block(d, cap, starved);
            let now = e.ewma();
            assert!(e.read(d) >= d.min(UTIL_MAX), "第 {i} 步");
            if now < prev {
                let diff = prev - d.min(UTIL_MAX);
                assert_eq!(now, ((prev << UTIL_EST_WEIGHT_SHIFT) - diff) >> UTIL_EST_WEIGHT_SHIFT, "第 {i} 步：只经四分之一一步下降");
                assert!(now > d.min(UTIL_MAX), "第 {i} 步：降完仍高于读数");
            }
            prev = now;
        }
    }

    #[test]
    fn one_tick_step_agrees_with_emface_on_grid_points() {
        // 整拍上的整点：本面一拍的收敛量与 emface 逐拍折叠读数一致
        // （emface 以 1 为单位截断，这里只取不产生截断的格点；elapsed 传 1 免除零）。
        for u in [0u32, 128, 256, 384, 896] {
            let mut t = TaskUtil::new(0, u);
            t.start(0, UTIL_MAX);
            t.settle(TICK);
            assert_eq!(t.util(), berry_emface::ewma_fold(1, 1, u), "u={u} 向满格");
            let mut d = TaskUtil::new(0, u);
            d.settle(TICK);
            assert_eq!(d.util(), berry_emface::ewma_fold(0, 1, u), "u={u} 向 0");
        }
    }

    // ---- Wave 1+2: WALT / HybridUtil / MicroarchStats / ThermalCapTracker / Misfit ----

    #[test]
    fn walt_fast_ramps_within_single_8ms_window() {
        assert_eq!(WALT_WINDOW_NS, 8_000_000);
        let mut w = WaltWindow::new();
        assert_eq!(w.demand(), 0);
        assert_eq!(WaltWindow::default(), w);

        // 触控/帧突发：单个 8 ms 窗口内 2/4/6/8 ms 线性快爬到 1024。
        w.on_run(2_000_000, 2_000_000, UTIL_MAX);
        assert_eq!(w.demand(), 256);
        w.on_run(4_000_000, 2_000_000, UTIL_MAX);
        assert_eq!(w.demand(), 512);
        w.on_run(6_000_000, 2_000_000, UTIL_MAX);
        assert_eq!(w.demand(), 768);
        w.on_run(8_000_000, 2_000_000, UTIL_MAX);
        assert_eq!(w.demand(), UTIL_MAX);
        assert_eq!(w.prev_demand(), UTIL_MAX);
        assert_eq!(w.recent_peak(), UTIL_MAX);
        assert_eq!(w.win_start_ns(), 8_000_000);
        assert_eq!(w.curr_scaled_ns(), 0);

        // 对照 PELT：同样 8 ms 突发下 PELT 还不到 150，WALT 已满格响应。
        let mut p = TaskUtil::new(0, 0);
        p.start(0, UTIL_MAX);
        p.settle(WALT_WINDOW_NS);
        assert!(p.util() < 150, "PELT 8 ms 后应仍在爬坡：{}", p.util());
        assert_eq!(w.demand(), UTIL_MAX);
    }

    #[test]
    fn walt_decays_recent_peak_by_quarter_per_idle_window() {
        let mut w = WaltWindow::new();
        w.on_run(8_000_000, 8_000_000, UTIL_MAX);
        assert_eq!(w.demand(), 1024);

        // 窗口未跨边界不衰减。
        w.on_idle(12_000_000);
        assert_eq!(w.demand(), 1024);

        // 每跨过 1 个完整 8 ms 空闲窗口，recent_peak 精确衰减 1/4（余 3/4）。
        let mut t = 8_000_000u64;
        for want in [768u32, 576, 432, 324, 243, 182] {
            t += WALT_WINDOW_NS;
            w.on_idle(t);
            assert_eq!(w.prev_demand(), 0);
            assert_eq!(w.recent_peak(), want);
            assert_eq!(w.demand(), want);
        }

        // 一次长跳与逐窗衰减路径等价。
        let mut jump = WaltWindow::new();
        jump.on_run(8_000_000, 8_000_000, UTIL_MAX);
        jump.on_idle(8_000_000 + 4 * WALT_WINDOW_NS);
        assert_eq!(jump.recent_peak(), 324);
        assert_eq!(jump.demand(), 324);

        // 长空闲彻底衰到 0（不卡在 3）。
        jump.on_idle(10_000_000_000);
        assert_eq!(jump.recent_peak(), 0);
        assert_eq!(jump.demand(), 0);
    }

    #[test]
    fn walt_multi_window_and_scale_invariance_edges() {
        // 连续跑 20 ms（跨 2.5 个窗）在半尺度核上：需求精确为 512。
        let mut w = WaltWindow::new();
        w.on_run(20_000_000, 20_000_000, 512);
        assert_eq!(w.win_start_ns(), 16_000_000);
        assert_eq!(w.prev_demand(), 512);
        assert_eq!(w.recent_peak(), 512);
        assert_eq!(w.curr_scaled_ns(), 2_000_000);
        assert_eq!(w.demand(), 512);

        // 奇数尺度 301 单整窗无舍入漂移。
        let mut odd = WaltWindow::new();
        odd.on_run(WALT_WINDOW_NS, WALT_WINDOW_NS, 301);
        assert_eq!(odd.demand(), 301);

        // 超长连续运行（百万窗）O(1) 收敛，不溢出不卡死。
        let mut long = WaltWindow::new();
        long.on_run(WALT_WINDOW_NS, WALT_WINDOW_NS, UTIL_MAX);
        assert_eq!(long.recent_peak(), UTIL_MAX);
        let huge_delta = WALT_WINDOW_NS * 1_000_000;
        long.on_run(WALT_WINDOW_NS + huge_delta, huge_delta, 256);
        assert_eq!(long.prev_demand(), 256);
        assert_eq!(long.recent_peak(), 256);
        assert_eq!(long.demand(), 256);

        // 时钟倒退与越界尺度保护。
        let snap = long;
        long.on_idle(1_000);
        long.on_run(1_000, 500, 9999);
        assert_eq!(long, snap);

        let mut clamped = WaltWindow::new();
        clamped.on_run(WALT_WINDOW_NS, WALT_WINDOW_NS, 9999);
        assert_eq!(clamped.demand(), UTIL_MAX);
    }

    #[test]
    fn hybrid_util_fuses_walt_pelt_est_and_uclamp() {
        let mut h = HybridUtil::new(0, 0);
        assert_eq!(HybridUtil::default(), h);
        assert_eq!(h.effective_demand(0, UTIL_MAX), 0);

        // 阶段 1：冷启动 8 ms 突发——WALT 率先拉满到 1024，压过慢热的 PELT/UtilEst。
        h.on_wake(0);
        h.on_running(0, UTIL_MAX);
        h.on_running(WALT_WINDOW_NS, UTIL_MAX);
        assert_eq!(h.walt.demand(), UTIL_MAX);
        assert!(h.pelt.util() < 150);
        assert_eq!(h.effective_demand(0, UTIL_MAX), UTIL_MAX);

        // 阶段 2：持续跑 200 ms 后入睡——PELT 爬升且 UtilEst 在入睡时记账。
        h.on_sleep(200_000_000, UTIL_MAX, true, false);
        let pelt_at_sleep = h.pelt.util();
        assert!(pelt_at_sleep > 900);
        assert_eq!(h.est.ewma(), pelt_at_sleep);

        // 阶段 3：长睡 2 秒后唤醒——PELT 与 WALT 全衰到 0，UtilEst 兜底保住历史需求。
        h.on_wake(2_200_000_000);
        assert_eq!(h.pelt.util(), 0);
        assert_eq!(h.walt.demand(), 0);
        assert_eq!(h.est.ewma(), pelt_at_sleep);
        assert_eq!(h.effective_demand(0, UTIL_MAX), pelt_at_sleep);

        // 阶段 4：uclamp 上下限夹取（含 min > max 时上限优先）。
        assert_eq!(h.effective_demand(0, 400), 400);
        assert_eq!(h.effective_demand(1000, UTIL_MAX), 1000);
        assert_eq!(h.effective_demand(700, 300), 300);

        // Wave 2AM：raw_demand 是实际工作量，effective_demand 是性能底线。
        // EAS v2 的加法负载必须用前者——min 抬升不得伪装成本核真实占用。
        let floor = pelt_at_sleep + 1;
        assert_eq!(h.effective_demand(floor, UTIL_MAX), floor);
        assert_eq!(h.raw_demand(), pelt_at_sleep);
    }

    #[test]
    fn hybrid_util_rescale_mid_run_and_sleep_not_running() {
        // 运行中途换尺度：前 4 ms 按 1024（折算 4 ms），后 4 ms 按 512（折算 2 ms），合 6 ms -> 768。
        let mut h = HybridUtil::new(0, 0);
        h.on_wake(0);
        h.on_running(0, UTIL_MAX);
        h.on_running(4_000_000, 512);
        h.on_sleep(8_000_000, 512, true, false);
        assert_eq!(h.walt.demand(), 768);
        assert!(!h.pelt.is_running());

        // 未在跑时入睡且 starved=true：WALT 走空闲、UtilEst 不因饿死而下调。
        let mut h2 = HybridUtil::new(0, 800);
        h2.on_wake(0);
        h2.on_sleep(50_000_000, UTIL_MAX, false, true);
        assert_eq!(h2.walt.demand(), 0);
        assert!(h2.pelt.util() < 500);
        assert_eq!(h2.est.ewma(), 800);
        assert_eq!(h2.effective_demand(0, UTIL_MAX), 800);
    }

    #[test]
    fn microarch_ignores_tiny_windows_and_waits_two_samples() {
        let mut s = MicroarchStats::new();
        assert_eq!(MicroarchStats::default(), s);
        assert_eq!(MicroarchClass::default(), MicroarchClass::Unknown);
        assert_eq!((s.samples(), s.class()), (0, MicroarchClass::Unknown));

        // 低于 4096 周期的微小窗口完全忽略。
        s.update(0, 0, 0);
        s.update(4095, 8190, 0);
        assert_eq!((s.samples(), s.ipc_q10(), s.class()), (0, 0, MicroarchClass::Unknown));

        // 第 1 个有效样本只建初值，仍为 Unknown。
        s.update(AMU_MIN_CORE_CYCLES, 8192, 0);
        assert_eq!((s.samples(), s.ipc_q10(), s.mem_stall_q10()), (1, 2048, 0));
        assert_eq!(s.class(), MicroarchClass::Unknown);

        // 第 2 个有效样本产出分类。
        s.update(AMU_MIN_CORE_CYCLES, 8192, 0);
        assert_eq!((s.samples(), s.class()), (2, MicroarchClass::ComputeBound));

        // 中性负载在 2 个样本后进入 Balanced。
        let mut b = MicroarchStats::new();
        b.update(10_240, 10_240, 3_072);
        assert_eq!(b.class(), MicroarchClass::Unknown);
        b.update(10_240, 10_240, 3_072);
        assert_eq!(b.class(), MicroarchClass::Balanced);
    }

    #[test]
    fn microarch_memory_bound_hysteresis() {
        let mut s = MicroarchStats::new();
        // 进入 MemoryBound：mem_stall_q10 >= 512 && ipc_q10 <= 768。
        s.update(10_240, 5_120, 6_144); // ipc=512, stall=614
        s.update(10_240, 5_120, 6_144);
        assert_eq!(s.class(), MicroarchClass::MemoryBound);

        // 推入迟滞死区：mem_stall 落在 [384, 512)、ipc 落在 (768, 896]——须保持 MemoryBound。
        for _ in 0..32 {
            s.update(10_240, 8_192, 4_096); // ipc=819, stall=409
        }
        assert!(s.mem_stall_q10() >= 384 && s.mem_stall_q10() < 512);
        assert!(s.ipc_q10() > 768 && s.ipc_q10() <= 896);
        assert_eq!(s.class(), MicroarchClass::MemoryBound, "死区内不应退出 MemoryBound");

        // 通过 mem_stall_q10 < 384 退出到 Balanced。
        for _ in 0..32 {
            s.update(10_240, 7_680, 2_048); // ipc=768, stall=204
        }
        assert!(s.mem_stall_q10() < 384);
        assert_eq!(s.class(), MicroarchClass::Balanced);

        // 重新进入 MemoryBound，再通过 ipc_q10 > 896 退出（即使 stall 仍 >= 512）。
        for _ in 0..32 {
            s.update(10_240, 5_120, 6_144);
        }
        assert_eq!(s.class(), MicroarchClass::MemoryBound);
        for _ in 0..32 {
            s.update(10_240, 10_240, 6_144); // ipc=1024, stall=614
        }
        assert!(s.ipc_q10() > 896 && s.mem_stall_q10() >= 512);
        assert_eq!(s.class(), MicroarchClass::Balanced);
    }

    #[test]
    fn microarch_compute_bound_hysteresis() {
        let mut s = MicroarchStats::new();
        // 进入 ComputeBound：ipc_q10 >= 1280 && mem_stall_q10 <= 256。
        s.update(10_240, 15_360, 1_024); // ipc=1536, stall=102
        s.update(10_240, 15_360, 1_024);
        assert_eq!(s.class(), MicroarchClass::ComputeBound);

        // 推入迟滞死区：ipc 落在 [1088, 1280)、mem_stall 落在 (256, 384]——须保持 ComputeBound。
        for _ in 0..32 {
            s.update(10_240, 11_264, 3_072); // ipc=1126, stall=307
        }
        assert!(s.ipc_q10() >= 1088 && s.ipc_q10() < 1280);
        assert!(s.mem_stall_q10() > 256 && s.mem_stall_q10() <= 384);
        assert_eq!(s.class(), MicroarchClass::ComputeBound, "死区内不应退出 ComputeBound");

        // 通过 ipc_q10 < 1088 退出到 Balanced。
        for _ in 0..32 {
            s.update(10_240, 9_216, 1_024); // ipc=921, stall=102
        }
        assert!(s.ipc_q10() < 1088);
        assert_eq!(s.class(), MicroarchClass::Balanced);

        // 重新进入 ComputeBound，再通过 mem_stall_q10 > 384 退出（即使 ipc 仍 >= 1280）。
        for _ in 0..32 {
            s.update(10_240, 15_360, 1_024);
        }
        assert_eq!(s.class(), MicroarchClass::ComputeBound);
        for _ in 0..32 {
            s.update(10_240, 15_360, 5_120); // ipc=1536, stall=512
        }
        assert!(s.ipc_q10() >= 1280 && s.mem_stall_q10() > 384);
        assert_eq!(s.class(), MicroarchClass::Balanced);
    }

    #[test]
    fn microarch_extreme_counters_no_overflow() {
        let mut s = MicroarchStats::new();
        s.update(u64::MAX, u64::MAX, u64::MAX);
        assert_eq!(s.samples(), 1);
        assert_eq!(s.ipc_q10(), UTIL_MAX);
        assert_eq!(s.mem_stall_q10(), UTIL_MAX);

        s.update(AMU_MIN_CORE_CYCLES, u64::MAX, u64::MAX);
        assert_eq!(s.samples(), 2);
        assert!(s.ipc_q10() <= 16 * UTIL_MAX);
        assert!(s.mem_stall_q10() <= UTIL_MAX);
    }

    #[test]
    fn thermal_cap_tracker_pressure_ewma_and_floor() {
        let mut t = ThermalCapTracker::new(UTIL_MAX);
        assert_eq!((t.cap_orig(), t.pressure_ewma(), t.rt_util(), t.is_inverted()), (1024, 0, 0, false));
        assert_eq!(t.effective_capacity(), 1024);

        // 50% 热限频（1.5 GHz / 3.0 GHz）：瞬时压降 512，EWMA α=1/4 逐拍平滑。
        t.update_freq_cap(1_500_000, 3_000_000);
        assert_eq!(t.pressure_ewma(), 128);
        assert_eq!(t.effective_capacity(), 896);
        t.update_freq_cap(1_500_000, 3_000_000);
        assert_eq!(t.pressure_ewma(), 224);
        assert_eq!(t.effective_capacity(), 800);

        for _ in 0..40 {
            t.update_freq_cap(1_500_000, 3_000_000);
        }
        assert_eq!(t.pressure_ewma(), 512);
        assert_eq!(t.effective_capacity(), 512);

        // 扣除 RT 算力占用。
        t.update_rt_util(200);
        assert_eq!(t.effective_capacity(), 312);

        // 极端热压 + 重 RT 占用下，有效算力保底 64。
        t.update_rt_util(900);
        assert_eq!(t.effective_capacity(), THERMAL_CAP_FLOOR);
        assert_eq!(THERMAL_CAP_FLOOR, 64);

        // 限频解除后平滑恢复到 1024。
        t.update_rt_util(0);
        for _ in 0..40 {
            t.update_freq_cap(3_000_000, 3_000_000);
        }
        assert_eq!(t.pressure_ewma(), 0);
        assert_eq!(t.effective_capacity(), 1024);
    }

    #[test]
    fn thermal_capacity_inversion_10_percent_hysteresis() {
        // 低档有效算力 600，10% 退出迟滞门槛 = 660。
        assert!(!check_capacity_inversion(600, 600, false));
        assert!(check_capacity_inversion(599, 600, false), "低于低档即进入反转");
        assert!(check_capacity_inversion(600, 600, true), "追平不足以退出反转");
        assert!(check_capacity_inversion(659, 600, true), "差 1 到 +10% 仍保持反转");
        assert!(!check_capacity_inversion(660, 600, true), "达到 +10% 才退出反转");
        assert!(!check_capacity_inversion(620, 600, false), "退出后轻度回落不振荡");

        // 结合 ThermalCapTracker::update_inversion 端到端验证。
        let mut big = ThermalCapTracker::new(1024);
        for _ in 0..40 {
            big.update_freq_cap(1_500_000, 3_000_000); // eff -> 512
        }
        assert!(big.update_inversion(600));
        assert!(big.is_inverted());
        // 缓回升到 ~630（高于 600 但低于 660）：仍应保持反转。
        big.update_freq_cap(3_000_000, 3_000_000); // pressure 512 -> 384, eff = 640
        assert_eq!(big.effective_capacity(), 640);
        assert!(big.update_inversion(600));
        // 再冷却一拍：pressure 384 -> 288, eff = 736 >= 660 -> 退出反转。
        big.update_freq_cap(3_000_000, 3_000_000);
        assert_eq!(big.effective_capacity(), 736);
        assert!(!big.update_inversion(600));
        assert!(!big.is_inverted());
    }

    #[test]
    fn misfit_up_migrate_and_fit_streak() {
        let mut fs = FitStreak::new(3);
        let mut ds = 0u8;
        // Little(300) 上需求 250 放不下（300 × 819 / 1024 = 239），更高档 Mid(600) 可上迁。
        assert_eq!(
            evaluate_misfit(250, 300, 0, 600, MicroarchClass::Balanced, &mut fs, &mut ds, 0, 10_000_000),
            MisfitDecision::None
        );
        assert_eq!(fs.misses(), 1);
        assert_eq!(
            evaluate_misfit(250, 300, 0, 600, MicroarchClass::Balanced, &mut fs, &mut ds, 0, 20_000_000),
            MisfitDecision::None
        );
        assert_eq!(fs.misses(), 2);
        assert_eq!(
            evaluate_misfit(250, 300, 0, 600, MicroarchClass::Balanced, &mut fs, &mut ds, 0, 30_000_000),
            MisfitDecision::UpMigrate
        );
        assert_eq!(ds, 0);

        // 需求回落到放得下时 FitStreak 清零。
        assert_eq!(
            evaluate_misfit(200, 300, 0, 600, MicroarchClass::Balanced, &mut fs, &mut ds, 0, 40_000_000),
            MisfitDecision::None
        );
        assert_eq!(fs.misses(), 0);

        // 已在顶档 Prime（higher=0）时不再上迁。
        let mut top_fs = FitStreak::new(1);
        assert_eq!(
            evaluate_misfit(950, 1024, 600, 0, MicroarchClass::ComputeBound, &mut top_fs, &mut ds, 0, 50_000_000),
            MisfitDecision::None
        );
    }

    #[test]
    fn misfit_memory_bound_suppresses_prime_jump_only() {
        // 已在 Mid/Big（lower=300 > 0）的 MemoryBound 任务禁止跃迁到 Prime（higher=1024）。
        let mut fs = FitStreak::new(1);
        let mut ds = 0u8;
        assert_eq!(
            evaluate_misfit(550, 600, 300, 1024, MicroarchClass::MemoryBound, &mut fs, &mut ds, 0, 10_000_000),
            MisfitDecision::None
        );
        assert_eq!(fs.misses(), 0);

        // 同条件下 ComputeBound / Balanced / Unknown 均允许跃迁到 Prime。
        for class in [MicroarchClass::ComputeBound, MicroarchClass::Balanced, MicroarchClass::Unknown] {
            let mut f = FitStreak::new(1);
            let mut d = 0u8;
            assert_eq!(
                evaluate_misfit(550, 600, 300, 1024, class, &mut f, &mut d, 0, 10_000_000),
                MisfitDecision::UpMigrate,
                "class={class:?} 应允许上迁到 Prime"
            );
        }

        // 在 Little（lower=0）上的 MemoryBound 任务仍允许上迁到 Mid/Big。
        let mut little_fs = FitStreak::new(1);
        assert_eq!(
            evaluate_misfit(280, 300, 0, 600, MicroarchClass::MemoryBound, &mut little_fs, &mut ds, 0, 10_000_000),
            MisfitDecision::UpMigrate
        );
    }

    #[test]
    fn misfit_down_pack_streak_and_thermal_inversion_rescue() {
        let mut fs = FitStreak::new(2);
        let mut ds = 0u8;
        // Big(1024) 上需求 400 可被 Mid(600) 容纳（600 × 819 / 1024 = 479），连续 3 拍触发 DownPack。
        assert_eq!(
            evaluate_misfit(400, 1024, 600, 0, MicroarchClass::Balanced, &mut fs, &mut ds, 0, 10_000_000),
            MisfitDecision::None
        );
        assert_eq!(ds, 1);
        assert_eq!(
            evaluate_misfit(400, 1024, 600, 0, MicroarchClass::Balanced, &mut fs, &mut ds, 0, 20_000_000),
            MisfitDecision::None
        );
        assert_eq!(ds, 2);
        // 中间一拍脉冲超低档容量，down_streak 清零。
        assert_eq!(
            evaluate_misfit(500, 1024, 600, 0, MicroarchClass::Balanced, &mut fs, &mut ds, 0, 30_000_000),
            MisfitDecision::None
        );
        assert_eq!(ds, 0);
        // 重新连续 3 拍触发 DownPack。
        for i in 1..=2u8 {
            assert_eq!(
                evaluate_misfit(400, 1024, 600, 0, MicroarchClass::Balanced, &mut fs, &mut ds, 0, 40_000_000 + i as u64 * 10_000_000),
                MisfitDecision::None
            );
            assert_eq!(ds, i);
        }
        assert_eq!(
            evaluate_misfit(400, 1024, 600, 0, MicroarchClass::Balanced, &mut fs, &mut ds, 0, 70_000_000),
            MisfitDecision::DownPack
        );
        assert_eq!(ds, DOWN_PACK_STREAK);

        // 热反转场景：当前大核限频到 300 放不下 280，未限频低档核 600 反而放得下 -> 3 拍后 DownPack 脱困。
        let mut inv_fs = FitStreak::new(1);
        let mut inv_ds = 0u8;
        assert_eq!(
            evaluate_misfit(280, 300, 600, 0, MicroarchClass::ComputeBound, &mut inv_fs, &mut inv_ds, 0, 10_000_000),
            MisfitDecision::None
        );
        assert_eq!(
            evaluate_misfit(280, 300, 600, 0, MicroarchClass::ComputeBound, &mut inv_fs, &mut inv_ds, 0, 20_000_000),
            MisfitDecision::None
        );
        assert_eq!(
            evaluate_misfit(280, 300, 600, 0, MicroarchClass::ComputeBound, &mut inv_fs, &mut inv_ds, 0, 30_000_000),
            MisfitDecision::DownPack
        );
    }

    #[test]
    fn misfit_cache_hot_anti_ping_pong() {
        assert_eq!(CACHE_HOT_NS, 2_000_000);
        let last_mig = 10_000_000u64;

        // 2 ms 缓存热期内同时抑制 UpMigrate 与 DownPack，不污染 streak。
        let mut up_fs = FitStreak::new(1);
        let mut up_ds = 0u8;
        assert_eq!(
            evaluate_misfit(280, 300, 0, 600, MicroarchClass::ComputeBound, &mut up_fs, &mut up_ds, last_mig, last_mig),
            MisfitDecision::None
        );
        assert_eq!(
            evaluate_misfit(280, 300, 0, 600, MicroarchClass::ComputeBound, &mut up_fs, &mut up_ds, last_mig, last_mig + CACHE_HOT_NS - 1),
            MisfitDecision::None
        );
        assert_eq!(up_fs.misses(), 0);
        // 满 2 ms 冷却结束，立即允许上迁。
        assert_eq!(
            evaluate_misfit(280, 300, 0, 600, MicroarchClass::ComputeBound, &mut up_fs, &mut up_ds, last_mig, last_mig + CACHE_HOT_NS),
            MisfitDecision::UpMigrate
        );

        let mut dn_fs = FitStreak::new(1);
        let mut dn_ds = 2u8;
        assert_eq!(
            evaluate_misfit(200, 1024, 600, 0, MicroarchClass::Balanced, &mut dn_fs, &mut dn_ds, last_mig, last_mig + 1_500_000),
            MisfitDecision::None
        );
        assert_eq!(dn_ds, 2, "热期内不应推进 down_streak");
        assert_eq!(
            evaluate_misfit(200, 1024, 600, 0, MicroarchClass::Balanced, &mut dn_fs, &mut dn_ds, last_mig, last_mig + CACHE_HOT_NS),
            MisfitDecision::DownPack
        );

        // last_mig_ns == 0 表示从未迁移，不触发热期抑制。
        let mut fresh_fs = FitStreak::new(1);
        let mut fresh_ds = 0u8;
        assert_eq!(
            evaluate_misfit(280, 300, 0, 600, MicroarchClass::Balanced, &mut fresh_fs, &mut fresh_ds, 0, 500_000),
            MisfitDecision::UpMigrate
        );
    }
}
