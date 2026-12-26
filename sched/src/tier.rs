//! Wave 2BU/2BV/2BX/2BY/2BZ/2CA/2CB：`berry-tierface` 的调度侧首接——per-intent
//! timer slack 的 utility/bg 两档从平台 CPU 分级投影；EAS 异构拓扑门（对称
//! 拓扑无能量收益——Linux 同律）、AI advisor 策略门（`0x83 policy_bind`
//! 写面——`C0`/`C1` 及热临界/电量储备态禁写）、众核尾延迟守卫（C4 深睡
//! 退出延迟帽 C2 150µs）、`slice_hz` 平台分级缺省（bootparams 缺席臂）、
//! FairBand 后台严格带门（C1/C2 移动与穿戴——`sched::init` 自动武装
//! BACKGROUND 带预算）与激进深睡驻留倍率（C1 穿戴——预测驻留 ×2，更深
//! C-State 提前回本）从同一分级单源落位。
//!
//! 语义：
//! - **静态基线**：`HardwareCaps`（启动期 collector 组装的 28B 全快照；缺席维度
//!   向下收敛——无屏/GPU 时为 G0/S0/E0；板级 expected metadata 不进入策略分支）；
//! - **策略投影**：`berry_tierface::derive_policies(profile, nominal)` 的
//!   `SchedPolicy.timer_slack_utility_us / timer_slack_bg_us`（µs 域）→
//!   本模块静态存（ns 域）；`SchedPolicy.eas_hetero_enabled` 与
//!   `SchedPolicy.ai_advisor_enabled` → 同一静态存（bool）——`place()` 的
//!   EAS 臂与 `0x83 policy_bind` 的写面分别消费；
//! - **消费面**：`intent::timer_slack_ns_for_intent` 的 UTILITY/BACKGROUND
//!   两档改读本静态存（init 前 0 = 回落 `berry_iprofile` 手表表——ktest
//!   纯函数面零漂移；init 后 = 平台分级投影）。LC/IA/UNSPEC/MAINT 四档
//!   仍走 `berry_iprofile` 表值（tierface 未给这四档的 slack 列）。
//!
//! 纪律：
//! - **单一事实源**：分级判定与 slack/EAS/AI 门数值都在 `berry-tierface`——
//!   本模块不复制任何分级表；
//! - **零漂移**：`init` 前 utility/bg 静态存为 0（消费面回落 iprofile
//!   表值）、EAS 门与 AI advisor 门为 `true`（`place()` / `policy_bind`
//!   写面行为不变）——ktest 纯函数面零漂移；
//! - **init 后自适应**：`sched::init`（EM 注册后、首任务 spawn 前）调用
//!   [`init`]——HAL `nr_cpus/capacity` + EM 对称位 → CPU 分级 → slack +
//!   EAS 门 + AI advisor 门。16 核对称 1024 容量（QEMU virt）→
//!   `C3HighMulti` → utility 3ms / bg 50ms / EAS 门 false（对称拓扑无能量
//!   收益）/ AI 门 true；1 核 1024 → `C0LowSingle` → 10ms / 20ms /
//!   EAS 门 false（单核无放置面）/ AI 门 false（单核弱机禁 AI 注入）；
//!   2 核对称 1024 → `C2MobileHetero` → 15ms / 200ms / EAS 门 true /
//!   AI 门 true（移动异构档起启用轻量 advisor）。

use berry_hal_aarch64 as hal;
use berry_tierface::{HardwareCaps, RuntimePressure, SchedPolicy, TierProfile, TierReceipt};
use crate::spin::TypedSpinLock;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, Ordering};

/// 平台分级 utility slack（ns；0 = 未 init——消费面回落 iprofile 表值）。
static TIER_SLACK_UTILITY_NS: AtomicU64 = AtomicU64::new(0);
/// 平台分级 background slack（ns；0 = 未 init——同上）。
static TIER_SLACK_BACKGROUND_NS: AtomicU64 = AtomicU64::new(0);
/// 平台分级调度时间片频率（Hz；0 = 未 init——ktest 纯函数面零漂移）。
static TIER_SLICE_HZ: AtomicU16 = AtomicU16::new(0);
/// 启动期 `init()` 采集的运行期 `HardwareCaps` 快照（全 28B 字段逐项原子化，
/// 供 [`apply_runtime_pressure`] 重算与 CAPS_READ 只读 ABI）。
static TIER_CAPS_INITIALIZED: AtomicBool = AtomicBool::new(false);
static TIER_CAPS_NR_CPUS: AtomicU16 = AtomicU16::new(0);
static TIER_CAPS_MAX_CPU_CAPACITY: AtomicU16 = AtomicU16::new(0);
static TIER_CAPS_IS_SYMMETRIC_DOMAINS: AtomicBool = AtomicBool::new(true);
static TIER_CAPS_GPU_KIND: AtomicU8 = AtomicU8::new(0);
static TIER_CAPS_POWER_KIND: AtomicU8 = AtomicU8::new(0);
static TIER_CAPS_HAS_DISPLAY: AtomicBool = AtomicBool::new(false);
static TIER_CAPS_SHELL_KIND: AtomicU8 = AtomicU8::new(0);
static TIER_CAPS_RAM_MIB: AtomicU32 = AtomicU32::new(0);
static TIER_CAPS_PRIMARY_WIDTH_VP: AtomicU32 = AtomicU32::new(0);
static TIER_CAPS_BATTERY_ENERGY_MWH: AtomicU32 = AtomicU32::new(0);
static TIER_CAPS_PANEL_MAX_HZ: AtomicU16 = AtomicU16::new(0);
static TIER_CAPS_PANEL_FREE_RANGE: AtomicBool = AtomicBool::new(false);
/// EAS 异构拓扑门（Linux 同律：对称拓扑无能量收益——`place()` 消费）。
/// 缺省 `true` = 未 init（ktest 纯函数面零漂移）；`init` 后按
/// `SchedPolicy.eas_hetero_enabled` 落位。
static TIER_EAS_HETERO_ENABLED: AtomicBool = AtomicBool::new(true);
/// AI advisor 策略门（`0x83 policy_bind` 写面——`C0`/`C1` 与热临界/电量
/// 储备态禁写）。缺省 `true` = 未 init（ktest 纯函数面零漂移）；`init`
/// 后按 `SchedPolicy.ai_advisor_enabled` 落位。
static TIER_AI_ADVISOR_ENABLED: AtomicBool = AtomicBool::new(true);
/// 众核尾延迟守卫（C4 服务器对称众核——深睡退出延迟帽 C2 150µs）。
/// 缺省 `false` = 未 init（ktest 纯函数面零漂移）；`init` 后按
/// `SchedPolicy.prefer_tail_latency_guard` 落位。
static TIER_PREFER_TAIL_LATENCY_GUARD: AtomicBool = AtomicBool::new(false);
/// FairBand 后台严格带门（C1/C2 移动与穿戴 + 热严重/唤醒洪泛/电量
/// 储备态——`sched::init` 消费：自动武装 BACKGROUND 带预算）。
/// 缺省 `false` = 未 init（ktest 纯函数面零漂移）；`init` 后按
/// `SchedPolicy.fair_band_strict_bg` 落位。
static TIER_FAIR_BAND_STRICT_BG: AtomicBool = AtomicBool::new(false);
/// 激进深睡（C1 小核穿戴——「该省电时省电」档）。缺省 `false` = 未 init
///（ktest 纯函数面零漂移）；`init` 后按 `SchedPolicy.aggressive_deep_idle`
/// 落位。消费点 = `idle_loop` 的 `select_idle_cstate` 输入面（预测驻留
/// ×2——更深 C-State 提前回本）。
static TIER_AGGRESSIVE_DEEP_IDLE: AtomicBool = AtomicBool::new(false);

/// 激进深睡档的驻留倍率：预测驻留 ×2——C1 穿戴档把「更长驻留」的
/// 回本判据提前一倍（例：C3 `min_residency 2.5ms` 在 1.25ms 预测即回本）。
/// 非激进档恒 1（零漂移）。倍率只作用于**选档输入**（预测驻留），不改
/// `record_idle_wake` 的实测回喂（预测器学习面保持真值）。
pub const IDLE_RESIDENCY_AGGRESSIVE_SCALE: u64 = 2;

/// 读平台分级 utility slack（ns；`init` 前恒 0）。
pub fn slack_utility_ns() -> u64 {
    TIER_SLACK_UTILITY_NS.load(Ordering::Acquire)
}

/// 读平台分级 background slack（ns；`init` 前恒 0）。
pub fn slack_background_ns() -> u64 {
    TIER_SLACK_BACKGROUND_NS.load(Ordering::Acquire)
}

/// 读平台分级调度时间片频率（Hz；`init` 前恒 0）。
pub fn slice_hz() -> u16 {
    TIER_SLICE_HZ.load(Ordering::Acquire)
}

/// 读 EAS 异构拓扑门（`init` 前恒 `true`——ktest 纯函数面零漂移；
/// `init` 后 = `SchedPolicy.eas_hetero_enabled`）。
pub fn eas_hetero_enabled() -> bool {
    TIER_EAS_HETERO_ENABLED.load(Ordering::Acquire)
}

/// 读 AI advisor 策略门（`init` 前恒 `true`——ktest 纯函数面零漂移；
/// `init` 后 = `SchedPolicy.ai_advisor_enabled`。`0x83 policy_bind` 的
/// 写面消费；STATUS（op=2）只读不受门）。
pub fn ai_advisor_enabled() -> bool {
    TIER_AI_ADVISOR_ENABLED.load(Ordering::Acquire)
}

/// 读众核尾延迟守卫（`init` 前恒 `false`——ktest 纯函数面零漂移；
/// `init` 后 = `SchedPolicy.prefer_tail_latency_guard`。idle C-state
/// 选档的退出延迟帽消费面）。
pub fn prefer_tail_latency_guard() -> bool {
    TIER_PREFER_TAIL_LATENCY_GUARD.load(Ordering::Acquire)
}

/// 读 FairBand 后台严格带门（`init` 前恒 `false`——ktest 纯函数面零漂移；
/// `init` 后 = `SchedPolicy.fair_band_strict_bg`。`sched::init` 消费：
/// 严格档自动武装 BACKGROUND 带预算——quota/period 走 iprofile 表行，
/// 已武装槽不覆写〔bootparams 显式配置优先〕）。
pub fn fair_band_strict_bg() -> bool {
    TIER_FAIR_BAND_STRICT_BG.load(Ordering::Acquire)
}

/// 读激进深睡档（`init` 前恒 `false`——ktest 纯函数面零漂移；`init` 后 =
/// `SchedPolicy.aggressive_deep_idle`。C1 小核穿戴恒 `true`；其余档恒
/// `false`）。消费点 = `idle_loop` 的 `select_idle_cstate` 输入面。
pub fn aggressive_deep_idle() -> bool {
    TIER_AGGRESSIVE_DEEP_IDLE.load(Ordering::Acquire)
}

/// 读 **timer slack 网格聚合门**（Wave 2CI——`block_current` 的
/// `timer_slack_defer_for_intent_coalesce` 消费面）。
///
/// 运行期设备情况自适应判据（任一命中即开）：
/// - `aggressive_deep_idle`（C1 小核穿戴 / 电池储备 / 熄屏电池态）；
/// - `RuntimePressure.thermal_level >= THERMAL_SEVERE`（热严重——省电
///   优先，交互/LC 档仍不受影响）；
/// - `RuntimePressure.power_mode >= POWER_MODE_AOD`（熄屏/AOD——
///   唤醒合并收益最大窗）；
/// - `RuntimePressure.power_reserve`（纯表盘保底档）；
/// - `RuntimePressure.wake_flood_active`（唤醒洪泛冷却期——合并唤醒
///   正是止血面）。
///
/// 语义边界：只影响 UTILITY/BACKGROUND/MAINTENANCE 三档（交互/LC/
/// UNSPECIFIED 恒精确——`timer_slack_coalesce` 的 intent 门）；门关时
/// `block_current` 走旧 `timer_slack_defer_for_intent`（现役行为逐位
/// 零漂移）。
pub fn timer_coalesce_enabled() -> bool {
    let p = runtime_pressure();
    aggressive_deep_idle()
        || p.thermal_level >= berry_tierface::THERMAL_SEVERE
        || p.power_mode >= berry_tierface::POWER_MODE_AOD
        || p.power_reserve
        || p.wake_flood_active
}

/// **运行期设备情况 → EAS 放置偏置**（Wave 2CL——「该省电时省电」的
/// 放置面消费：`eas_place` 在 policy placement hint **无意见（0）**时消费）。
///
/// 判据（任一命中即偏 little——与 `runtime_pressure_factor` 的 512/256 档
/// 同源，不含 768 档的洪泛/内存压力〔那是「降频」不是「改放置」〕）：
/// - `thermal_level >= THERMAL_SEVERE`（热严重——小核散热压力小）
/// - `power_mode >= POWER_MODE_AOD`（熄屏 / AOD——无交互面，小核足够）
/// - `power_reserve`（纯表盘保底——能效优先）
///
/// 返回值 = policy placement hint 词汇域内的「偏 little」值 `1`；常态返 `0`
/// （无偏置——既有 `hint==0 → None 不进 EAS 面` 行为零漂移）。
pub fn runtime_placement_bias() -> u8 {
    let p = runtime_pressure();
    if p.thermal_level >= berry_tierface::THERMAL_SEVERE
        || p.power_mode >= berry_tierface::POWER_MODE_AOD
        || p.power_reserve
    {
        1
    } else {
        0
    }
}

/// 读 idle C-state 选档的预测驻留倍率（`init` 前恒 1——ktest 纯函数面
/// 零漂移；`init` 后：C1 穿戴 = 2〔激进深睡——更深 C-State 提前回本〕，
/// 其余档 = 1）。消费点 = `idle_loop` 调 `select_idle_cstate` 前对
/// `next_timer_ns` 的 `saturating_mul`——只偏置选档输入，不改
/// `record_idle_wake` 的实测回喂。
pub fn idle_residency_scale() -> u64 {
    if aggressive_deep_idle() {
        IDLE_RESIDENCY_AGGRESSIVE_SCALE
    } else {
        1
    }
}

// ---- Wave 2CH：运行期压力快照（自适应设备情况调整）----

/// 运行期压力快照（`TypedSpinLock` 保护；缺省 = `nominal`）。
///
/// 读面：[`runtime_pressure`] 拷一份快照；写面：[`set_runtime_pressure`]
/// 整份换装 + 即时重投影（`hardware_caps_from_runtime` × 当前压力 →
/// `SchedPolicy` → 全部静态存同步刷新）。锁窗 O(1)——12B 快照 + 一次
/// 投影，无分配、无 HAL MMIO（`hardware_caps_from_runtime` 只读原子）。
static RUNTIME_PRESSURE: TypedSpinLock<RuntimePressure> =
    TypedSpinLock::new(RuntimePressure::nominal());

/// 压力世代号（每次 [`set_runtime_pressure`]/op=8 提交 +1；0 = boot 基线）。
static PRESSURE_GEN: core::sync::atomic::AtomicU32 =
    core::sync::atomic::AtomicU32::new(0);
/// 六端执行回执（Wave 2CL：op=8 提交时同代投影落账，op=10 读回）。
static TIER_RECEIPT: TypedSpinLock<TierReceipt> =
    TypedSpinLock::new(TierReceipt::zeroed());

/// 读当前运行期压力快照（整份拷贝——读窗内不受后续换装影响）。
pub fn runtime_pressure() -> RuntimePressure {
    *RUNTIME_PRESSURE.lock()
}

/// 运行期压力换装 + 即时重投影（Wave 2CH——「该省电时省电、该爆发时
/// 爆发」的自适应面）。
///
/// 语义：
/// - 压力快照整份换装（`thermal_level` / `battery_pct` / `on_ac_power` /
///   `power_reserve` / `power_mode` / `mem_pressure` / `wake_flood_active` /
///   `gpu_fault_fallback` / `reduce_motion` / `reduce_transparency`）；
/// - 即时重投影：`HardwareCaps`（当前 HAL/EM 实测）× 新压力 →
///   `SchedPolicy` → 全部静态存（utility/bg slack、EAS 拓扑门、AI
///   advisor 门、尾延迟守卫、FairBand 严格后台、激进深睡）同步刷新；
/// - 返回刷新后的 `SchedPolicy`（调用方对账/遥测消费）。
///
/// 值域执法归调用方（syscall 面 / future berry-power 注入面）——本面
/// 信任调用方（同 `set_timer_slack_ns` 纪律）。
pub fn set_runtime_pressure(p: &RuntimePressure) -> SchedPolicy {
    let caps = recorded_runtime_caps().unwrap_or_else(hardware_caps_from_runtime);
    let mut guard = RUNTIME_PRESSURE.lock();
    *guard = *p;
    let policy = sched_policy_with_pressure(&caps, &guard);
    apply_policy(&policy);
    // Wave 2CL：六端执行回执落账——同代 caps × 压力完整投影（六域
    // `EffectivePolicies`），世代号 +1 原子递增后整份换装（读面
    // [`tier_receipt`] 拷快照，见 op=10 TIER_RECEIPT）。
    let gen = PRESSURE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let profile: TierProfile = berry_tierface::classify(&caps);
    let eff = berry_tierface::derive_policies(profile, &guard);
    *TIER_RECEIPT.lock() = TierReceipt {
        gen,
        thermal_level: guard.thermal_level,
        battery_pct: guard.battery_pct,
        mem_pressure: guard.mem_pressure,
        cpu_tier: profile.cpu as u8,
        mem_tier: profile.memory as u8,
        gpu_tier: profile.gpu as u8,
        power_tier: profile.power as u8,
        screen_tier: profile.screen as u8,
        effects_tier: eff.effects.tier as u8,
        max_refresh_hz: eff.screen.max_refresh_hz,
        target_fps_cap: eff.effects.target_fps_cap,
        freeze_bg_strict: u8::from(eff.power.freeze_bg_strict),
        sched_deep_idle: u8::from(eff.sched.aggressive_deep_idle),
        _rsv: 0,
    };
    // Wave 2CK：运行期设备情况同步落 DVFS 频率帽（「该省电时省电、该爆发
    // 时爆发」的功耗预算面——CAP_SRC_POWER 槽；不碰热控槽的 per-CPU
    // 热压联动，避免与热控来源双写竞争）。
    crate::dvfs::apply_runtime_pressure(p);
    policy
}

/// 读当前六端执行回执（整份拷快照；boot 基线 gen=0，op=8 每提交 +1）。
pub fn tier_receipt() -> TierReceipt {
    *TIER_RECEIPT.lock()
}

/// 复位回常态无压力快照 + 重投影（测试/boot 收口面）。
pub fn runtime_pressure_reset() {
    let nominal = RuntimePressure::nominal();
    let _ = set_runtime_pressure(&nominal);
}

/// 运行期压力重算（base 语义兼容面）：等价于 [`set_runtime_pressure`]
/// 的整份换装 + 即时重投影 + DVFS 帽同步（返回值面归调用方自行对账）。
pub fn apply_runtime_pressure(pressure: RuntimePressure) {
    let _ = set_runtime_pressure(&pressure);
}

/// 由 `SchedPolicy` 投影 idle C-state 选档的退出延迟帽（ns）：
/// - `prefer_tail_latency_guard`（C4 服务器众核）→ `DEFAULT_ARM_CSTATES[2]`
///   的退出延迟 150µs——拦下 C3 簇下电（600µs），保常驻服务尾延迟；
/// - 其余档（含 `aggressive_deep_idle` 的 C1 穿戴）→ `u64::MAX`——
///   TEO/Menu 按预测驻留自然选最深档。
pub fn idle_lat_constraint_ns_of(policy: &SchedPolicy) -> u64 {
    if policy.prefer_tail_latency_guard {
        berry_tickface::DEFAULT_ARM_CSTATES[2].exit_lat_ns
    } else {
        u64::MAX
    }
}

/// 读当前平台分级投影的 idle C-state 退出延迟帽（ns；`init` 前恒
/// `u64::MAX`——ktest 纯函数面零漂移）。消费点 = `idle_loop` 的
/// `select_idle_cstate` 第三参（`TeoIdleGovernor::select_cstate` 的
/// `lat_constraint_ns`）。
pub fn idle_lat_constraint_ns() -> u64 {
    if prefer_tail_latency_guard() {
        berry_tickface::DEFAULT_ARM_CSTATES[2].exit_lat_ns
    } else {
        u64::MAX
    }
}

/// 纯投影：`HardwareCaps` → `SchedPolicy`（`classify` + `derive_policies`
/// 常态压力——ktest 可用合成 `HardwareCaps` 直测，不触 HAL/EM）。
pub fn sched_policy_from_caps(caps: &HardwareCaps) -> SchedPolicy {
    sched_policy_from_caps_and_pressure(caps, &RuntimePressure::nominal())
}

/// 纯投影：`HardwareCaps` × 运行期压力 → `SchedPolicy`
///（`classify` + `derive_policies`——ktest 可用合成 `HardwareCaps` 与
/// 压力快照直测，不触 HAL/EM）。
pub fn sched_policy_with_pressure(
    caps: &HardwareCaps,
    pressure: &RuntimePressure,
) -> SchedPolicy {
    let profile: TierProfile = berry_tierface::classify(caps);
    berry_tierface::derive_policies(profile, pressure).sched
}

/// 旧名兼容（Wave 2CH 形——`sched_policy_with_pressure` 的别名）。
pub fn sched_policy_from_caps_and_pressure(
    caps: &HardwareCaps,
    pressure: &RuntimePressure,
) -> SchedPolicy {
    sched_policy_with_pressure(caps, pressure)
}

/// 把 `SchedPolicy` 投影到全部静态存（`init` 与运行期压力换装共用）。
fn apply_policy(policy: &SchedPolicy) {
    let (u_ns, b_ns) = slack_ns_of_policy(policy);
    TIER_SLACK_UTILITY_NS.store(u_ns, Ordering::Release);
    TIER_SLACK_BACKGROUND_NS.store(b_ns, Ordering::Release);
    TIER_SLICE_HZ.store(policy.slice_hz, Ordering::Release);
    TIER_EAS_HETERO_ENABLED.store(policy.eas_hetero_enabled, Ordering::Release);
    TIER_AI_ADVISOR_ENABLED.store(policy.ai_advisor_enabled, Ordering::Release);
    TIER_PREFER_TAIL_LATENCY_GUARD
        .store(policy.prefer_tail_latency_guard, Ordering::Release);
    TIER_FAIR_BAND_STRICT_BG.store(policy.fair_band_strict_bg, Ordering::Release);
    TIER_AGGRESSIVE_DEEP_IDLE
        .store(policy.aggressive_deep_idle, Ordering::Release);
}

/// 从 `SchedPolicy` 抽 utility/bg 两档 slack（µs → ns）。
fn slack_ns_of_policy(p: &SchedPolicy) -> (u64, u64) {
    (
        p.timer_slack_utility_us as u64 * 1_000,
        p.timer_slack_bg_us as u64 * 1_000,
    )
}

/// 启动期 `init()` 采集的运行期 `HardwareCaps` 快照落原子（28B 全字段）；此后
/// 运行期压力换装不再重复走 HAL/EM 只读探测（`set_runtime_pressure` 的热路径面）。
#[inline]
fn record_runtime_caps(caps: &HardwareCaps) {
    TIER_CAPS_NR_CPUS.store(caps.nr_cpus, Ordering::Release);
    TIER_CAPS_MAX_CPU_CAPACITY.store(caps.max_cpu_capacity, Ordering::Release);
    TIER_CAPS_IS_SYMMETRIC_DOMAINS.store(caps.is_symmetric_domains, Ordering::Release);
    TIER_CAPS_GPU_KIND.store(caps.gpu_kind as u8, Ordering::Release);
    TIER_CAPS_POWER_KIND.store(caps.power_kind as u8, Ordering::Release);
    TIER_CAPS_HAS_DISPLAY.store(caps.has_display, Ordering::Release);
    TIER_CAPS_SHELL_KIND.store(caps.shell_kind, Ordering::Release);
    TIER_CAPS_RAM_MIB.store(caps.ram_mib, Ordering::Release);
    TIER_CAPS_PRIMARY_WIDTH_VP.store(caps.primary_width_vp, Ordering::Release);
    TIER_CAPS_BATTERY_ENERGY_MWH.store(caps.battery_energy_mwh, Ordering::Release);
    TIER_CAPS_PANEL_MAX_HZ.store(caps.panel_max_hz, Ordering::Release);
    TIER_CAPS_PANEL_FREE_RANGE.store(caps.panel_free_range, Ordering::Release);
    TIER_CAPS_INITIALIZED.store(true, Ordering::Release);
}

/// 读回启动期记录的 `HardwareCaps`（`init` 前恒 `None`——零漂移）。
#[inline]
fn recorded_runtime_caps() -> Option<HardwareCaps> {
    if !TIER_CAPS_INITIALIZED.load(Ordering::Acquire) {
        return None;
    }
    let mut caps = HardwareCaps::zeroed();
    caps.nr_cpus = TIER_CAPS_NR_CPUS.load(Ordering::Acquire);
    caps.max_cpu_capacity = TIER_CAPS_MAX_CPU_CAPACITY.load(Ordering::Acquire);
    caps.is_symmetric_domains = TIER_CAPS_IS_SYMMETRIC_DOMAINS.load(Ordering::Acquire);
    caps.gpu_kind = match TIER_CAPS_GPU_KIND.load(Ordering::Acquire) {
        1 => berry_tierface::GpuTier::G1SwRaster,
        2 => berry_tierface::GpuTier::G2EntryGpu,
        3 => berry_tierface::GpuTier::G3MidGpu,
        4 => berry_tierface::GpuTier::G4FlagshipGpu,
        _ => berry_tierface::GpuTier::G0None,
    };
    caps.power_kind = match TIER_CAPS_POWER_KIND.load(Ordering::Acquire) {
        1 => berry_tierface::PowerTier::P1MicroBattery,
        2 => berry_tierface::PowerTier::P2MobileBattery,
        3 => berry_tierface::PowerTier::P3LargeBattery,
        _ => berry_tierface::PowerTier::P0MainsServer,
    };
    caps.has_display = TIER_CAPS_HAS_DISPLAY.load(Ordering::Acquire);
    caps.shell_kind = TIER_CAPS_SHELL_KIND.load(Ordering::Acquire);
    caps.ram_mib = TIER_CAPS_RAM_MIB.load(Ordering::Acquire);
    caps.primary_width_vp = TIER_CAPS_PRIMARY_WIDTH_VP.load(Ordering::Acquire);
    caps.battery_energy_mwh = TIER_CAPS_BATTERY_ENERGY_MWH.load(Ordering::Acquire);
    caps.panel_max_hz = TIER_CAPS_PANEL_MAX_HZ.load(Ordering::Acquire);
    caps.panel_free_range = TIER_CAPS_PANEL_FREE_RANGE.load(Ordering::Acquire);
    Some(caps)
}

/// Read the immutable boot collector snapshot for the CAPS_READ ABI.
/// Before scheduler initialization this returns the conservative zeroed
/// snapshot, never a partially initialized mix of fields.
pub fn hardware_caps() -> HardwareCaps {
    recorded_runtime_caps().unwrap_or_else(HardwareCaps::zeroed)
}

/// Seed the immutable boot collector snapshot before a scheduler projection.
/// This is intentionally separate from policy application so early kernel
/// probes can publish one shared caps value and `init_with_caps` can consume it
/// without a second hardware read.
pub fn set_hardware_caps(caps: &HardwareCaps) {
    record_runtime_caps(caps);
}

/// 运行期 `HardwareCaps` 快照：未接 collector 时从 HAL/EM 构造 CPU 字段；已接
/// collector 时保留 GPU/电源/屏幕/RAM 等事实，仅在 SMP 复位时刷新 CPU 拓扑。
fn hardware_caps_from_runtime() -> HardwareCaps {
    // Preserve the collector's non-CPU fields across the post-SMP refresh;
    // only online CPU topology is re-read from HAL after secondary bring-up.
    let mut caps = recorded_runtime_caps().unwrap_or_else(HardwareCaps::zeroed);
    let nr = hal::smp::nr_cpus();
    caps.nr_cpus = nr as u16;
    let mut max_cap: u32 = 0;
    for c in 0..nr {
        let cap = hal::smp::cpu_capacity(c as u32);
        if cap > max_cap {
            max_cap = cap;
        }
    }
    caps.max_cpu_capacity = max_cap.min(1024) as u16;
    caps.is_symmetric_domains = crate::em::em_is_symmetric_online(nr);
    caps
}

/// 初始化（`sched::init` 内调用一次；EM 注册后、首任务 spawn 前）：
/// HAL + EM → `HardwareCaps` → **原子记录硬件快照** + 常态压力 →
/// `SchedPolicy` → 全部静态存（含 `slice_hz`）。
pub fn init() {
    let caps = hardware_caps_from_runtime();
    init_with_caps(&caps);
}

/// Initialize tierface from a complete boot collector snapshot.  The legacy
/// [`init`] entry remains for early callers and fills the CPU-only fallback.
pub fn init_with_caps(caps: &HardwareCaps) {
    let caps = *caps;
    set_hardware_caps(&caps);
    let pressure = runtime_pressure();
    let policy = sched_policy_with_pressure(&caps, &pressure);
    apply_policy(&policy);
    // Wave 2CL：基线回执刷新（gen 取当前计数器——boot 首调时天然 0；
    // ktest/重投影再入时保累计值不归零：重投影不是一次新的压力提交）。
    let profile: TierProfile = berry_tierface::classify(&caps);
    let eff = berry_tierface::derive_policies(profile, &pressure);
    *TIER_RECEIPT.lock() = TierReceipt {
        gen: PRESSURE_GEN.load(Ordering::Acquire),
        thermal_level: pressure.thermal_level,
        battery_pct: pressure.battery_pct,
        mem_pressure: pressure.mem_pressure,
        cpu_tier: profile.cpu as u8,
        mem_tier: profile.memory as u8,
        gpu_tier: profile.gpu as u8,
        power_tier: profile.power as u8,
        screen_tier: profile.screen as u8,
        effects_tier: eff.effects.tier as u8,
        max_refresh_hz: eff.screen.max_refresh_hz,
        target_fps_cap: eff.effects.target_fps_cap,
        freeze_bg_strict: u8::from(eff.power.freeze_bg_strict),
        sched_deep_idle: u8::from(eff.sched.aggressive_deep_idle),
        _rsv: 0,
    };
}

#[cfg(test)]
mod tests {
    use super::sched_policy_with_pressure;
    use berry_tierface::{
        HardwareCaps, PowerTier, RuntimePressure, POWER_MODE_OFF, THERMAL_CRITICAL,
        THERMAL_NOMINAL,
    };

    #[test]
    fn pressure_monotonically_tightens_policy_without_mutating_globals() {
        let mut caps_c3 = HardwareCaps::zeroed();
        caps_c3.nr_cpus = 8;
        caps_c3.max_cpu_capacity = 1024;
        caps_c3.is_symmetric_domains = true;

        let nominal = RuntimePressure::nominal();
        let p_nom = sched_policy_with_pressure(&caps_c3, &nominal);
        assert!(p_nom.ai_advisor_enabled);
        assert_eq!(p_nom.timer_slack_utility_us, 3_000);
        assert_eq!(p_nom.timer_slack_bg_us, 50_000);

        // 1. 临界温控：禁用 AI advisor、抬高聚合 slack（>= nominal）、降 slice_hz。
        let crit_thermal = RuntimePressure {
            thermal_level: THERMAL_CRITICAL,
            ..RuntimePressure::nominal()
        };
        let p_therm = sched_policy_with_pressure(&caps_c3, &crit_thermal);
        assert!(!p_therm.ai_advisor_enabled);
        assert!(p_therm.timer_slack_utility_us >= p_nom.timer_slack_utility_us);
        assert!(p_therm.timer_slack_bg_us >= p_nom.timer_slack_bg_us);
        assert!(p_therm.slice_hz <= p_nom.slice_hz);
        assert!(p_therm.fair_band_strict_bg);

        // 2. 电池设备低电 + 熄屏 + 电量储备：slack 单调不减、深睡激进、reserve 禁 AI advisor。
        let mut caps_mobile = HardwareCaps::zeroed();
        caps_mobile.nr_cpus = 8;
        caps_mobile.max_cpu_capacity = 1024;
        caps_mobile.is_symmetric_domains = false;
        caps_mobile.power_kind = PowerTier::P2MobileBattery;

        let p_mob_nom = sched_policy_with_pressure(&caps_mobile, &nominal);
        assert!(p_mob_nom.ai_advisor_enabled);
        assert!(!p_mob_nom.aggressive_deep_idle);

        let low_batt_screen_off = RuntimePressure {
            thermal_level: THERMAL_NOMINAL,
            battery_pct: 10,
            on_ac_power: false,
            power_mode: POWER_MODE_OFF,
            ..RuntimePressure::nominal()
        };
        let p_mob_off = sched_policy_with_pressure(&caps_mobile, &low_batt_screen_off);
        assert!(p_mob_off.aggressive_deep_idle);
        assert_eq!(
            p_mob_off.timer_slack_utility_us,
            p_mob_nom.timer_slack_utility_us * 2
        );
        assert_eq!(p_mob_off.timer_slack_bg_us, p_mob_nom.timer_slack_bg_us * 2);

        let power_reserve = RuntimePressure {
            power_reserve: true,
            ..low_batt_screen_off
        };
        let p_reserve = sched_policy_with_pressure(&caps_mobile, &power_reserve);
        assert!(!p_reserve.ai_advisor_enabled);
        assert!(p_reserve.timer_slack_utility_us >= p_mob_off.timer_slack_utility_us);
        assert!(p_reserve.timer_slack_bg_us >= p_mob_off.timer_slack_bg_us);
        assert!(p_reserve.slice_hz <= p_mob_nom.slice_hz);
    }
}
