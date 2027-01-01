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
//! - **静态基线**：`HardwareCaps`（CPU 面：在线核数 + 最快核归一化算力 +
//!   性能域对称位；其余维度暂取保守零值——`G0None` GPU / `P0MainsServer`
//!   供电 / 无屏 / 无壳 / 0 MiB RAM / 0 mWh 电池。真机板级描述与
//!   `berry-power`/`berry-thermal` 的运行期压力注入是后续刀的接线面，
//!   本刀只立「CPU 分级 → timer slack 两档 + EAS 拓扑门 + AI advisor 门」
//!   的第一滴水）；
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

use berry_tierface::{HardwareCaps, PowerTier, RuntimePressure, SchedPolicy, TierProfile, TierReceipt};
use crate::spin::TypedSpinLock;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};

/// 平台分级 utility slack（ns；0 = 未 init——消费面回落 iprofile 表值）。
static TIER_SLACK_UTILITY_NS: AtomicU64 = AtomicU64::new(0);
/// 平台分级 background slack（ns；0 = 未 init——同上）。
static TIER_SLACK_BACKGROUND_NS: AtomicU64 = AtomicU64::new(0);
/// 平台分级调度时间片频率（Hz；0 = 未 init——ktest 纯函数面零漂移）。
static TIER_SLICE_HZ: AtomicU16 = AtomicU16::new(0);
// 锁内一次投影后发布，唤醒/投放路径只需一个原子读，不持压力锁。
const COALESCE: u8 = 1;
const SAVER: u8 = 2;
static PRESSURE_FLAGS: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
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
    PRESSURE_FLAGS.load(Ordering::Acquire) & COALESCE != 0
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
    u8::from(PRESSURE_FLAGS.load(Ordering::Acquire) & SAVER != 0)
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

/// 控制面只保留一把锁。压力、拓扑及完整回执由同一写者一次换装；
/// IRQ 屏蔽避免同核重入，计时器和放置热路径只读 PRESSURE_FLAGS。
struct Projection {
    caps: Option<HardwareCaps>,
    pressure: RuntimePressure,
    receipt: TierReceipt,
    motion_slot: Option<&'static core::sync::atomic::AtomicU32>,
}
static PROJECTION: TypedSpinLock<Projection> = TypedSpinLock::new(Projection {
    caps: None,
    pressure: RuntimePressure::nominal(),
    receipt: TierReceipt::zeroed(),
    motion_slot: None,
});

fn control<R>(f: impl FnOnce(&mut Projection) -> R) -> R {
    let saved = hal::irq_save();
    hal::disable_irq();
    let result = {
        let mut state = PROJECTION.lock();
        f(&mut state)
    };
    hal::irq_restore(saved);
    result
}

/// 仅发布规范化执行上限。CPU 的保守画像尚无屏幕能力，不能把其 E0 当成
/// 所有窗口的上限；由窗口另与实际能力相交。未知供电时仅在设备确实
/// 报出电池放电时使用移动档阈值（无电池按约定上报 100）。
fn publish_motion(s: &Projection) {
    use berry_tierface::PowerTier;
    let Some(slot) = s.motion_slot else { return };
    let power = s.caps.map_or(PowerTier::P0MainsServer, |c| effective_power(c.power_kind, &s.pressure));
    let word = berry_tierface::motion_ceiling(power, &s.pressure).to_word();
    if slot.load(Ordering::Relaxed) != word { slot.store(word, Ordering::Release); }
}

/// 由平台在初始化永驻用户只读页时绑定一次。不传递原始压力、硬件或管理句柄。
pub fn install_motion_slot(slot: &'static core::sync::atomic::AtomicU32) {
    control(|s| {
        assert!(s.motion_slot.is_none(), "motion slot already bound");
        s.motion_slot = Some(slot);
        publish_motion(s);
    });
}

/// 内核自测读回平台实际发布字；无此通道的平台返回 0。
pub fn motion_word() -> u32 {
    control(|s| s.motion_slot.map_or(0, |slot| slot.load(Ordering::Acquire)))
}

pub fn runtime_pressure() -> RuntimePressure {
    control(|s| s.pressure)
}

/// 只报电源供给（电量 %、是否市电）——其余压力字段（温控/内存/储备）保留（K3 电源闭环：
/// berry-power 的电池帧只有电量/市电，`set_runtime_pressure` 是整份替换、它不敢用未知值
/// 填温控/内存——留窗表窗 1）。同值不重投影（去抖：每帧电池帧都调，变化才动）。
/// 返回是否生效了变化。
pub fn set_power_supply(battery_pct: u8, on_ac_power: bool) -> bool {
    let pct = battery_pct.min(100);
    control(|s| {
        if s.pressure.battery_pct == pct && s.pressure.on_ac_power == on_ac_power {
            return false;
        }
        s.pressure.battery_pct = pct;
        s.pressure.on_ac_power = on_ac_power;
        s.receipt.gen = s.receipt.gen.wrapping_add(1);
        crate::dvfs::apply_runtime_pressure(&s.pressure);
        project(s);
        true
    })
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
    control(|s| {
        s.pressure = *p;
        s.receipt.gen = s.receipt.gen.wrapping_add(1);
        crate::dvfs::apply_runtime_pressure(p);
        project(s)
    })
}

/// 运行态电源修正：caps 的 `power_kind` 是**硬件静态**（有无电池/多大）；`pressure.on_ac_power`
/// 是**运行态**（插没插电）。市电档（P0）的机器报了"没插电 + 电量 <100%"——它其实有电池
/// （DT/固件把它当台式机报错了，或笔记本固件只报 AC 存在）→ 当 P2 手机电池算。反向不升：
/// P2/P3 插电仍是电池档（P3 的"AC/电池双态瞬切"是 derive_policies 里的 power_mode 事，
/// 不是 power_kind 的事）。`publish_motion` 与 `project` 同律——**一处修正两处吃到**
///（之前只有 motion 修，policy 看 P0——同一 caps 两个 tier）。
/// 最近一次 `project()` 算出的运行期电源身份（`effective_power` 结果；0 = 未投影）。dvfs 的
/// `runtime_pressure_factor` 据此派生储备频帽——手机 10% 电池态不只 SchedPolicy 收紧，
/// 频帽同收（之前 dvfs 只读显式 `power_reserve`，派生储备它看不见）。
static CURRENT_POWER: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

pub(crate) fn current_power_kind() -> PowerTier {
    match CURRENT_POWER.load(Ordering::Acquire) {
        1 => PowerTier::P1MicroBattery,
        2 => PowerTier::P2MobileBattery,
        3 => PowerTier::P3LargeBattery,
        _ => PowerTier::P0MainsServer,
    }
}

fn effective_power(static_power: PowerTier, pressure: &RuntimePressure) -> PowerTier {
    if static_power == PowerTier::P0MainsServer && !pressure.on_ac_power && pressure.battery_pct < 100 {
        PowerTier::P2MobileBattery
    } else {
        static_power
    }
}

fn project(s: &mut Projection) -> SchedPolicy {
    let mut caps = s.caps.unwrap_or_else(hardware_caps_from_runtime);
    let guard = s.pressure;
    caps.power_kind = effective_power(caps.power_kind, &guard);
    CURRENT_POWER.store(caps.power_kind as u8, Ordering::Release);
    let profile: TierProfile = berry_tierface::classify(&caps);
    let mut eff = berry_tierface::derive_policies(profile, &guard);
    eff.sched = topology_policy(&caps, eff.sched);
    apply_policy(&eff.sched);
    let saver = guard.thermal_level >= berry_tierface::THERMAL_SEVERE
        || guard.power_mode >= berry_tierface::POWER_MODE_AOD
        || berry_tierface::derive_power_reserve(caps.power_kind, &guard);
    let coalesce = saver || eff.sched.aggressive_deep_idle || guard.wake_flood_active;
    PRESSURE_FLAGS.store(u8::from(saver) * SAVER | u8::from(coalesce) * COALESCE, Ordering::Release);
    s.receipt = TierReceipt {
        gen: s.receipt.gen,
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
        _rsv: (caps.shell_kind & 0xFF) as u16, // 低字节 = 形态（fw_cfg form / DT / user 态报）——壳据此选默认布局
    };
    publish_motion(s);
    eff.sched
}

/// 读当前六端执行回执（整份拷快照；boot 基线 gen=0，op=8 每提交 +1）。
pub fn tier_receipt() -> TierReceipt {
    control(|s| s.receipt)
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
/// `HardwareCaps` → `CpuSchedTier` 序数（tierface `classify().cpu`——ktest 真容量断言用；
/// kernel 不直接依赖 tierface）。
pub fn cpu_tier_of(caps: &HardwareCaps) -> u8 {
    berry_tierface::classify(caps).cpu as u8
}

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
    topology_policy(caps, berry_tierface::derive_policies(profile, pressure).sched)
}

/// C4 是核数和尾延迟档，不是同构证明。保留其时间片同时给真实异构域开放 EAS。
fn topology_policy(caps: &HardwareCaps, mut sched: SchedPolicy) -> SchedPolicy {
    if sched.prefer_tail_latency_guard && !caps.is_symmetric_domains {
        sched.eas_hetero_enabled = true;
    }
    sched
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

/// 使用同一份可投放位图，不按最高编号推测在线数。没有完整 EM 时仍识别
/// 硬件原始容量差；单核降频不永久改变机器的硬件分型。
fn hardware_caps_from_runtime() -> HardwareCaps {
    let mut caps = HardwareCaps::zeroed();
    let online = hal::smp::schedulable_cpu_mask();
    caps.nr_cpus = online.count_ones().max(1) as u16;
    let (mut min_cap, mut max_cap) = (u32::MAX, 0u32);
    let mut bits = online;
    while bits != 0 {
        let c = bits.trailing_zeros();
        bits &= bits - 1;
        let cap = hal::smp::cpu_capacity(c).min(1024);
        if cap != 0 { min_cap = min_cap.min(cap); }
        max_cap = max_cap.max(cap);
    }
    caps.max_cpu_capacity = max_cap as u16;
    caps.is_symmetric_domains = min_cap >= max_cap && crate::em::em_is_symmetric_mask(online);
    merge_caps_override(&mut caps);
    caps
}

/// 运行期 caps 的**外部覆盖**——HAL/EM 推不出的维度（显示/内存/电源/形态）由内核启动期
///（DT 解析——K3 刀 2；或 `main.rs` 自知量如 `ram_mib`）报上来。**user 态上报（Launcher 报
/// 屏宽/形态——折叠屏展开/合上时的形态切换）是零实现**：无 syscall 面，`primary_width_vp`/
/// `shell_kind` boot 后冻结；最自然的入口是 `berry_policy_bind` op=8 的 `RuntimePressureAbi._pad`
/// （6B 保留恒 0）扩字段——与横屏接线同族，留档待做。`zeroed()` = 无覆盖。**合并律**：覆盖的非零字段信覆盖（`Option`-式：0 = 未报），
/// CPU 维度（`nr_cpus`/`max_cpu_capacity`/`is_symmetric_domains`）**恒以 runtime 为准**——
/// 它们每次拓扑变化重算，覆盖不该冻结它们。`topology_changed`/`cpu_online` 重算时同律。
static CAPS_OVERRIDE: TypedSpinLock<HardwareCaps> = TypedSpinLock::new(HardwareCaps::zeroed());

/// 提交覆盖（启动期或 user 态报形态）。零值 = 该字段不覆盖。每次提交**整表替换**（不是按位或
/// ——撤报 = 再提交一个 zeroed）。
pub fn commit_caps_override(ov: HardwareCaps) {
    // 第一次 lock 也要关 IRQ：`merge_caps_override` 在 `control`（IRQ 关）内持 CAPS_OVERRIDE，
    // 若本函数在 IRQ 开时被打断到那边再回来……不会（单线程顺序）——但 IRQ 里若有人调本函数
    // （未来 user 态 op 经 syscall 不在 IRQ；保险起见同律）。
    let saved = hal::irq_save();
    hal::disable_irq();
    *CAPS_OVERRIDE.lock() = ov;
    hal::irq_restore(saved);
    // 已 init 过就立刻重投影——未 init 则 init 时自然吃到
    control(|s| {
        if s.caps.is_some() {
            s.caps = Some(hardware_caps_from_runtime());
            project(s);
        }
    });
}

/// ktest 读面：当前投影的 caps 三个字段（覆盖面测试用）。
pub fn caps_ram_mib_for_ktest() -> u32 { control(|s| s.caps.map_or(0, |c| c.ram_mib)) }
pub fn caps_shell_for_ktest() -> u8 { control(|s| s.caps.map_or(0, |c| c.shell_kind)) }
pub fn caps_nr_cpus_for_ktest() -> u16 { control(|s| s.caps.map_or(0, |c| c.nr_cpus)) }

fn merge_caps_override(caps: &mut HardwareCaps) {
    let ov = CAPS_OVERRIDE.lock();
    let o = *ov;
    drop(ov);
    if o.gpu_kind != berry_tierface::GpuTier::G0None { caps.gpu_kind = o.gpu_kind; }
    if o.power_kind != berry_tierface::PowerTier::P0MainsServer { caps.power_kind = o.power_kind; }
    if o.has_display { caps.has_display = true; }
    if o.shell_kind != 0 { caps.shell_kind = o.shell_kind; }
    if o.ram_mib != 0 { caps.ram_mib = o.ram_mib; }
    if o.primary_width_vp != 0 { caps.primary_width_vp = o.primary_width_vp; }
    if o.battery_energy_mwh != 0 { caps.battery_energy_mwh = o.battery_energy_mwh; }
    if o.panel_max_hz != 0 { caps.panel_max_hz = o.panel_max_hz; }
    if o.panel_free_range { caps.panel_free_range = true; }
}

/// 初始化（`sched::init` 内调用一次；EM 注册后、首任务 spawn 前）：
/// HAL + EM → `HardwareCaps` → **原子记录硬件快照** + 常态压力 →
/// `SchedPolicy` → 全部静态存（含 `slice_hz`）。
pub fn init() {
    control(|s| {
        s.caps = Some(hardware_caps_from_runtime());
        project(s);
    });
}

/// 仅在发生真实可调度集合变更后调用，且在 RQ/REAPQ 解锁后执行。
/// 不把 KT 核数试探误当成首次引导；不清压力、不增加提交代际。
pub(crate) fn topology_changed() {
    control(|s| {
        if s.caps.is_some() {
            s.caps = Some(hardware_caps_from_runtime());
            project(s);
        }
    });
}

/// 重新上线后也需给该时钟域恢复已有的比例帽与热控帽；不依赖新任务第一次 Tick。
pub(crate) fn cpu_online(cpu: usize) {
    control(|s| {
        if s.caps.is_some() {
            s.caps = Some(hardware_caps_from_runtime());
            crate::dvfs::restore_online_cpu(cpu, &s.pressure);
            project(s);
        }
    });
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
