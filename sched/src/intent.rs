//! berry_intent 编码冻结 + intent 随消息传播（ADR #42，`调度器设计.md` §3.8、
//! `IPC设计.md` §2.1 五件套；4-3c）。
//!
//! v1 语义面 = **传播机制**（TCB 字段 + send 快照 / recv 结算 + 三道帽），
//! 无调度消费点——IntentProfile→latency-nice/EPP 的第一消费者随 EEVDF/v2；
//! 「查表键先于消费者落地」= ADR #42 第一段的形状（免 TCB 布局返工）。
//!
//! **数值约定：u8 越小档越高**（0x00=UNSPECIFIED 不设限为顶——「未声明」不是
//! 「声明了低档」，XNU 式）。故「借入取 max(own, 借来的)」按语义强度取，
//! 数值上即 `min`；未声明任务（0x00）发消息 = 借出最强档（不设限的保守方向，
//! 永不因未分类而错杀），通胀计数器（telemetry）即其可观测信号。
//!
//! 「reply 即回退」的 v1 形态 = **下次 dequeue 重导**（每条消息独立重算
//! `intent_effective = min(declared, msg_intent)`，非单调累积——QNX MsgReply
//! 继承不回退的粘性膨胀是已出货病态，这里从机制上不可能粘滞到下一条消息
//! 之后）。v1 无 reply syscall；两消息之间保持当前值（=「server 处理该消息
//! 期间持有」）。
//!
//! W3-Q13：判定律/编码冻结/三道帽单源已迁 `berry-intface`（host 可测钉板，
//! 18 测）；本模块保留 `Task` 字段桥接（[`IntentState`] 投影 ↔ 写回）——
//! `PI_MAX_HOPS` 迁 `berry-piface` 同款纪律。
//!
//! Wave 2CG：IntentProfile 表从**编译期手表表**升**运行时可换装表**
//!（[`PROFILE_TABLE`]）——读面走整表快照（[`profile_table_snapshot`]），
//! 写面经 `berry_iprofile::sanitize` 整表执法 + 保守回退
//!（[`profile_table_install`]）；缺省逐位等价手表表（零漂移）。

use crate::spin::TypedSpinLock;
use crate::task::Task;
use berry_intface::IntentState;
use berry_iprofile::{IntentProfile, INTENT_PROFILE_ROWS, WATCH_PROFILE_TABLE};
use core::sync::atomic::{AtomicU64, AtomicU8, Ordering};

// ---- 编码冻结 + 三道帽（单源 = berry-intface；此处 re-export 供
// kernel/ktest 既有消费面零改动）----

pub use berry_intface::{
    intent_valid, MsgIntent, SettleOut, SnapOut, INTENT_BACKGROUND,
    INTENT_CHAIN_BUDGET_NS, INTENT_HOP_BUDGET_NS, INTENT_HOP_MAX, INTENT_INTERACTIVE,
    INTENT_LATENCY_CRITICAL, INTENT_MAINTENANCE, INTENT_UNSPECIFIED, INTENT_UTILITY,
};

/// 唤醒/启动 boost 的 intent 资格（**单源**——四处挂点〔首次入队 / 信号唤醒 / 超时唤醒 /
/// 偷取〕共用）：`INTERACTIVE` 与 `LATENCY_CRITICAL`。此前只有 INTERACTIVE，而 LC 档
/// 的 profile `uclamp_min = 0`——闹钟/心率告警这类 slack=0 的任务靠 weight 512–1024 抢到
/// CPU，却在低 OPP 上跑首段：比交互更急的任务反而不"爆发"（档位语义倒挂）。UTILITY /
/// BACKGROUND / MAINTENANCE / UNSPECIFIED 零开销。
pub const fn wants_wake_boost(intent: u8) -> bool {
    matches!(intent, INTENT_INTERACTIVE | INTENT_LATENCY_CRITICAL)
}

// ---- G5（§1.6-补）：intent_default——新任务缺省 intent 的产品级覆盖 ----

/// 新任务 declared/effective 的产品级缺省档（boot-params
/// `intent_default`——kernel/src/bootparams.rs 消费注入）。缺省
/// [`INTENT_UNSPECIFIED`] = 现役行为零漂移（空 params 镜像逐位不变；
/// §1.6-补「现役 0x00=UNSPECIFIED……改缺省 = 调度域行为变更」的落体：
/// 变更只在产品显式声明时发生）。原子 Relaxed：boot 单写者 + 之后
/// 任务装配点多核只读（免 unsafe 面——hal timer NS_MUL 同款纪律）。
static INTENT_DEFAULT: AtomicU8 = AtomicU8::new(INTENT_UNSPECIFIED);

/// 设置新任务缺省 intent（boot 早期、首个 spawn 前；编码域执法归调用
/// 方——词表映射在 bootparams::parse）。
pub fn set_intent_default(code: u8) {
    INTENT_DEFAULT.store(code, Ordering::Relaxed);
}

/// 读新任务缺省 intent（`Task` 装配点消费——task.rs `try_assemble`）。
pub fn intent_default() -> u8 {
    INTENT_DEFAULT.load(Ordering::Relaxed)
}

// ---- CP-11（§3.8 运行时更新面）：IntentProfile 表运行时换装 + 保守回退 ----

/// 运行时 IntentProfile 表（Wave 2CG 起可换装；缺省 = 手表表）。
///
/// - **读面**：[`profile_table_snapshot`] 拷整表（6 行）——调用方拿到的
///   是稳定快照，不持锁、不撕裂；
/// - **写面**：[`profile_table_install`] 经 `berry_iprofile::sanitize`
///   整表执法（值域/包络序/uclamp 序），违表整体回落
///   `FALLBACK_PROFILE_TABLE`（宁可不省、不可错放）；
/// - **锁**：`TypedSpinLock`（64B 缓存行对齐公平 FIFO）；本表只在
///   换装/快照两窗内持锁，热路径（`timer_slack_ns_for_intent` /
///   `uclamp_of_intent`）取快照后立即放锁，锁窗 O(1)。
static PROFILE_TABLE: TypedSpinLock<[IntentProfile; INTENT_PROFILE_ROWS]> =
    TypedSpinLock::new(WATCH_PROFILE_TABLE);

/// 拷一份当前运行时 IntentProfile 表（6 行整表快照）。
///
/// 调用方持有的是本核栈上的稳定拷贝——读窗内不受后续换装影响。
pub fn profile_table_snapshot() -> [IntentProfile; INTENT_PROFILE_ROWS] {
    *PROFILE_TABLE.lock()
}

/// 运行时换装 IntentProfile 表（CP-11 §3.8「表运行时更新 + 保守回退」）。
///
/// - 候选表过 `berry_iprofile::profile_table_valid` → 整表拷入安装槽，
///   返回 `true`；
/// - 违表（值域/包络序/uclamp 序任一不合法）→ 安装槽整体回落
///   `FALLBACK_PROFILE_TABLE`（**宁可不省、不可错放**），返回 `false`。
///
/// 本函数只做**整表换装**，不做逐列增量——列间自洽（`weight_floor ≤
/// weight_ceiling`、`uclamp_min ≤ uclamp_max`）必须在一次换装内成立，
/// 逐列增量会把表拆成多个半新半旧窗。
pub fn profile_table_install(candidate: &[IntentProfile]) -> bool {
    let mut guard = PROFILE_TABLE.lock();
    berry_iprofile::sanitize(candidate, &mut guard)
}

/// 运行时 IntentProfile 表复位回手表缺省表（测试/boot 收口面）。
pub fn profile_table_reset() {
    let mut guard = PROFILE_TABLE.lock();
    *guard = WATCH_PROFILE_TABLE;
}

// ---- CP-11（§3.8 机制面·2026-11-15）：timer_slack——系统缺省 timer slack ----

/// 系统缺省 timer slack（纳秒；boot-params 第三键 `timer_slack`——
/// kernel/src/bootparams.rs 消费注入，slackface `PolicyTriple.timer_slack_ns`
/// 的内核全局存）。缺省 0 = 无松弛 = 现役行为零漂移（空 params 镜像逐位
/// 不变——`INTENT_DEFAULT` 同款合同）。原子 Relaxed：boot 单写者 + 之后
/// `block_current` 多核只读（免 unsafe 面——`INTENT_DEFAULT` 同款纪律）。
static TIMER_SLACK_NS: AtomicU64 = AtomicU64::new(0);

/// 设置系统缺省 timer slack（boot 早期；值域 [0, 999_999_999] 执法归
/// bootparams 词表——本面信任调用方）。
pub fn set_timer_slack_ns(ns: u64) {
    TIMER_SLACK_NS.store(ns, Ordering::Relaxed);
}

/// 读系统缺省 timer slack（`block_current` 消费点）。
pub fn timer_slack_ns() -> u64 {
    TIMER_SLACK_NS.load(Ordering::Relaxed)
}

/// timer slack 的 LATE-only 顺延判定律（纯函数；判定律单源在
/// `user/berry-slackface`——L1 late-only / L2 最紧不越两律的内核消费面，
/// 聚合分桶不在此重实现）。
///
/// 语义：`intent` 档 **>= UTILITY**（`INTENT_UTILITY..=INTENT_MAINTENANCE`
/// 三档——UTILITY/BACKGROUND/MAINTENANCE）才顺延；**交互零牺牲**（§3.8
/// :156——INTERACTIVE/LATENCY_CRITICAL 不加，slackface L2 的推论）+ 未声明
/// 零漂移（UNSPECIFIED 不加——「未声明不是声明了低档」，保存量任务
/// BLOCK/INTENT/G1.5 时序逐位不变）；保留域（0x06..）保守回 exact。
/// 数学面：零 slack / 异常频率 / 无限等哨兵（`u64::MAX`）恒等；否则 ns→tick
/// **截尾**换算（floor——实际顺延恒 ≤ 声明 slack，LATE-only 永不提前），
/// 顶域夹 `u64::MAX - 1`（不回绕、不撞无限等哨兵）。
pub fn timer_slack_defer(intent: u8, deadline_vct: u64, slack_ns: u64, freq: u64) -> u64 {
    if slack_ns == 0 || freq == 0 || deadline_vct == u64::MAX {
        return deadline_vct;
    }
    if !(INTENT_UTILITY..=INTENT_MAINTENANCE).contains(&intent) {
        return deadline_vct;
    }
    let delta = slack_ns as u128 * freq as u128 / 1_000_000_000;
    if delta == 0 {
        return deadline_vct;
    }
    let deferred = deadline_vct as u128 + delta;
    let cap = (u64::MAX - 1) as u128;
    deferred.min(cap) as u64
}

/// 指定 intent 档位的**表值 timer slack**（纳秒；单源 = `berry_iprofile::
/// lookup_watch` 的 `timer_slack_ns` 列——手表表六档行）。
///
/// - 词表外（`0x06..`）返 **全局缺省** [`timer_slack_ns`]（保守回
///   `global`，不借表值优势）；
/// - `INTENT_UNSPECIFIED` 也走表值（50ms——「未声明不是声明了低档」的
///   省电侧对偶：全局帽 > 0 时未声明者也可聚合，全局帽 0 时恒零漂移）。
///
/// 本函数只做**表值读取**；与全局帽的合成（`min`）在
/// [`timer_slack_defer_for_intent`] 内完成。
pub fn timer_slack_ns_for_intent(intent: u8) -> u64 {
    if !intent_valid(intent) {
        return timer_slack_ns();
    }
    let idx = match berry_iprofile::intent_index(intent) {
        Some(i) => i,
        None => return timer_slack_ns(),
    };
    let table = profile_table_snapshot();
    let mut table_ns = table[idx].timer_slack_ns;
    // Wave 2BU：UTILITY/BACKGROUND 两档优先读平台分级投影（init 前恒 0
    // → 回落运行时表值——ktest 纯函数面零漂移；init 后 = tierface
    // CpuSchedTier 的平台自适应两档）。其余四档（LC/IA/UNSPEC/MAINT）
    // tierface 未给 slack 列，仍走运行时表值。
    match intent {
        INTENT_UTILITY => {
            let tier_ns = crate::tier::slack_utility_ns();
            if tier_ns != 0 {
                table_ns = tier_ns;
            }
        }
        INTENT_BACKGROUND => {
            let tier_ns = crate::tier::slack_background_ns();
            if tier_ns != 0 {
                table_ns = tier_ns;
            }
        }
        _ => {}
    }
    table_ns
}

/// per-intent 分级 slack 的取量（[`timer_slack_defer_for_intent`] 与
/// [`timer_slack_align_for_intent`] 共用）：全局帽帽住表值取 `min`，词表外直接用
/// 全局帽；全局帽 0 / 无限等哨兵取 0（恒等）。
fn slack_pick(intent: u8, deadline_vct: u64, global_slack_ns: u64) -> u64 {
    if global_slack_ns == 0 || deadline_vct == u64::MAX {
        return 0;
    }
    let table_ns = timer_slack_ns_for_intent(intent);
    if intent_valid(intent) {
        table_ns.min(global_slack_ns)
    } else {
        global_slack_ns
    }
}

/// **per-intent 分级 timer slack**，精确 `+delta` 形（Wave 2BT；2026-12-09 起
/// `block_current` 的消费面换成网格对齐的 [`timer_slack_align_for_intent`]，本函数
/// 原样保留——ktest `test_timer_slack_tiered` 钉的就是它）：
/// 全局帽 [`timer_slack_ns`]（bootparams 第三键）**帽住**表值
/// [`timer_slack_ns_for_intent`]，LATE-only 顺延取 `min(全局帽, 表值)`。
///
/// - 全局帽 **0**（缺省）→ 恒等零漂移（现役行为逐位不变）；
/// - 全局帽 > 0 → 六档各自聚合到**自身表值与全局帽的较小者**：
///   LC=0（exact）、INTERACTIVE=10ms、UNSPECIFIED/UTILITY=50ms、
///   BACKGROUND=500ms、MAINTENANCE=10s——帽收紧只可能**变省电**
///   （顺延更短/不变），永不放大表值；
/// - 词表外（`0x06..`）→ 直接用全局帽（保守回 exact 的对偶：不借表值）。
///
/// 与 [`timer_slack_defer`] 的差异：本函数**不做 intent 档门控**（LC 的
/// 0 表值即 exact；INTERACTIVE 的 10ms 是设计允许的交互聚合窗），且
/// `slack_ns` 参语义从「直接顺延量」换为「全局帽」。
pub fn timer_slack_defer_for_intent(
    intent: u8,
    deadline_vct: u64,
    global_slack_ns: u64,
    freq: u64,
) -> u64 {
    let slack_ns = slack_pick(intent, deadline_vct, global_slack_ns);
    if slack_ns == 0 || freq == 0 {
        return deadline_vct;
    }
    let delta = slack_ns as u128 * freq as u128 / 1_000_000_000;
    if delta == 0 {
        return deadline_vct;
    }
    let deferred = deadline_vct as u128 + delta;
    let cap = (u64::MAX - 1) as u128;
    deferred.min(cap) as u64
}

/// per-intent 分级 timer slack 的**网格对齐**形（2026-12-09 smp-sched 道——
/// `block_current` 的现役消费面）：slack 量与 [`timer_slack_defer_for_intent`] 同一
/// 口径（表值，UTILITY / BACKGROUND 两档优先取平台分级，再与全局帽取小），形状换成
/// v2.0 的网格对齐（[`berry_tickface::align_deadline_vct`]）——截止顺延到窗尾所在的
/// 网格边界（网格 = 不大于 slack 的最大二次幂），同一格里的定时器聚到至多两拍
///（slack 为二次幂时恰一拍）。
///
/// - 与精确 `+delta` 形的关系：结果落在 `[deadline, deadline + slack]`，**不晚于**
///   `+delta` 形；`+delta` 给每个定时器加同一个常量，相对散布原样保留，并不聚合。
/// - 全局帽 0（缺省）恒等零漂移；LC 表值 0 即 exact；零频 / 无限等哨兵恒等。
/// - [`timer_slack_defer_for_intent`] 原样保留：它是 ktest `test_timer_slack_tiered`
///   钉着的精确形。
pub fn timer_slack_align_for_intent(
    intent: u8,
    deadline_vct: u64,
    global_slack_ns: u64,
    freq: u64,
) -> u64 {
    let slack_ns = slack_pick(intent, deadline_vct, global_slack_ns);
    if slack_ns == 0 || freq == 0 {
        return deadline_vct;
    }
    berry_tickface::align_deadline_vct(deadline_vct, slack_ns, freq)
}

/// 读取指定 intent 档位在手表表（`berry_iprofile::lookup_watch`）中的默认 UClamp 区间
/// `(uclamp_min, uclamp_max)`。
///
/// `INTENT_UNSPECIFIED`（0x00）固定返回 `(0, 1024)`，保持缺省任务零漂移；保留域（0x06..）
/// 经 `lookup_watch` 回落保守表同行同样返回 `(0, 1024)`。
#[inline]
pub fn uclamp_of_intent(intent: u8) -> (u32, u32) {
    if intent == INTENT_UNSPECIFIED {
        return (0, 1024);
    }
    let idx = match berry_iprofile::intent_index(intent) {
        Some(i) => i,
        None => return (0, 1024),
    };
    let table = profile_table_snapshot();
    let p = table[idx];
    (p.uclamp_min as u32, p.uclamp_max as u32)
}

/// 按intent 档位初始化/重导任务的默认 UClamp 算力下/上限（`INTENT_UNSPECIFIED`
/// 恒 `(0, 1024)`，保持缺省任务零漂移）。spawn 侧首导与 recv settle 侧重导共用
/// 本单源——`pi_uclamp_min` 独立保留（PI 传播的抬升不随 intent 回落清零）。
#[inline]
pub(crate) fn apply_uclamp(task: &mut Task, intent: u8) {
    let (umin, umax) = uclamp_of_intent(intent);
    task.uclamp_min = umin;
    task.uclamp_max = umax;
}

/// Wave 2AM：EL0 spawn SETATTR 入口的公开重导面。
///
/// `try_prepare_user` 先按 boot 缺省夹紧，随后 `apply_sched_attr_to_task`
/// 写 declared/effective——本面把同一份档位立即重导到 UClamp，补上
/// “只写档位、不写区间”的旁路。PI 传播的 `pi_uclamp_min` 独立保留。
#[inline]
pub fn apply_uclamp_for_intent(task: &mut Task, intent: u8) {
    apply_uclamp(task, intent);
}

/// Scheduler v2.0 网格对齐聚合 timer slack（`berry_tickface::align_timer_slack` 消费面）：
///
/// 当 `slack_ns > 0` 且 `intent` 处于可松弛档（`INTENT_UTILITY..=INTENT_MAINTENANCE`）时，
/// 将 `deadline_vct` 换算为纳秒后经 [`berry_tickface::align_timer_slack`] 对齐到最大不大于
/// `slack_ns` 的二次幂网格边界，将零散定时器聚合到同一硬件唤醒时刻，再安全折回 VCT 周期
/// （严格保证 LATE-only `result >= deadline_vct`、不超声明 `slack_ns`、不回绕且不撞
/// `u64::MAX` 无限等哨兵）。
///
/// `slack_ns == 0` / `freq == 0` / `deadline_vct == u64::MAX` / 非可松弛档（交互、LC、
/// `INTENT_UNSPECIFIED`、保留域）直接原样返回 `deadline_vct`。
///
/// 注：既有 `timer_slack_defer` 保留精确 `+delta` 截尾语义以维持 ktest `test_timer_slack` /
/// `test_loadgen` LG-0b / `test_slack_smp` SS-1 的逐位断言零漂移。
pub fn timer_slack_coalesce(intent: u8, deadline_vct: u64, slack_ns: u64, freq: u64) -> u64 {
    if slack_ns == 0 || freq == 0 || deadline_vct == u64::MAX {
        return deadline_vct;
    }
    if !(INTENT_UTILITY..=INTENT_MAINTENANCE).contains(&intent) {
        return deadline_vct;
    }
    berry_tickface::align_deadline_vct(deadline_vct, slack_ns, freq)
}

/// **per-intent 分级 timer slack + 网格聚合**（Wave 2CI——`block_current`
/// 的聚合编排消费面）：
///
/// 与 [`timer_slack_defer_for_intent`] 的差异：
/// - 两者都做「全局帽帽住 IntentProfile 表值」的合成；
/// - 本函数把合成后的 `slack_ns` 直接交给 [`timer_slack_coalesce`] 做
///   **网格对齐聚合**（同一网格桶内的零散定时器精确收敛到同一硬件
///   唤醒时刻），而不是 `+delta` 的精确顺延；
/// - 语义保证不变：LATE-only（结果 ≥ deadline）、不越合成 slack、
///   不回绕、不撞 `u64::MAX` 无限等哨兵；
/// - 调用侧（`block_current`）按 [`crate::tier::timer_coalesce_enabled`]
///   的运行期设备情况自适应门择一——**门关时走旧函数**（现役行为
///   逐位零漂移），门开时走本函数（省电第二杠杆的聚合编排）。
pub fn timer_slack_defer_for_intent_coalesce(
    intent: u8,
    deadline_vct: u64,
    global_slack_ns: u64,
    freq: u64,
) -> u64 {
    if global_slack_ns == 0 || freq == 0 || deadline_vct == u64::MAX {
        return deadline_vct;
    }
    let table_ns = timer_slack_ns_for_intent(intent);
    let slack_ns = if intent_valid(intent) {
        table_ns.min(global_slack_ns)
    } else {
        global_slack_ns
    };
    if slack_ns == 0 {
        return deadline_vct;
    }
    timer_slack_coalesce(intent, deadline_vct, slack_ns, freq)
}

/// `Task` intent 五字段 → 纯值域投影（W3-Q13：判定律只读这五个数）。
#[inline]
fn state_of(t: &Task) -> IntentState {
    IntentState::new(
        t.intent_declared,
        t.intent_effective,
        t.intent_hop,
        t.intent_since,
        t.intent_acc,
    )
}

/// 投影写回（借入/回落后的 effective + 记录三元组）。
///
/// Wave 2AG：effective 档位变化时同步重导 UClamp 区间——IPC 意图借入
/// （BACKGROUND server 借 INTERACTIVE/LC）与回落（弱消息/opt-out/超帽）
/// 都立即反映到 `effective_demand` / EAS / DVFS 的算力供给区间；
/// `pi_uclamp_min` 独立保留（PI 传播的抬升不随 intent 回落清零）。
#[inline]
fn write_back(t: &mut Task, s: IntentState) {
    let prev_effective = t.intent_effective;
    t.intent_effective = s.effective;
    t.intent_hop = s.hop;
    t.intent_since = s.since;
    t.intent_acc = s.acc;
    if prev_effective != s.effective {
        apply_uclamp(t, s.effective);
    }
}

/// send 侧快照：发送者 `intent_effective` 打包进消息头（fastpath 增量 = 一次
/// 结构体填充；记账/帽判定全在 recv 结算 slowpath——五件套之 2「fastpath
/// 零记账」）。判定律单源 [`berry_intface::snapshot`]。
pub fn snapshot(t: &Task, now_ns: u64) -> (MsgIntent, SnapOut) {
    berry_intface::snapshot(&state_of(t), now_ns)
}

/// recv 侧结算（slowpath，dequeue 即结算）：**每消息重导**
/// `intent_effective = min(declared, msg_intent)`（数值越小档越高）——非单调
/// 累积，下一条弱消息自然回落（reply 即回退的无 reply 等价物）。借入生效时
/// 记 hop/since/acc（转发快照与两道时间帽的数据源）。opt-out 通道（五件套
/// 之 4）与超帽一律回落 declared——固定优先级 server 永不借入。
/// 判定律单源 [`berry_intface::settle`]。
///
/// 结算之后 [`drop_stale_throttle`]：这一写回是生产唯一在环 `intent_effective`
/// 写点，带限流位变成残留只可能发生在这一次写回上。
pub fn settle(t: &mut Task, m: MsgIntent, opt_out: bool, now_ns: u64) -> SettleOut {
    let mut s = state_of(t);
    let out = berry_intface::settle(&mut s, m, opt_out, now_ns);
    write_back(t, s);
    drop_stale_throttle(t);
    out
}

/// 结算之后，fair 任务若带着限流位 [`HELD_THROTTLE`] 而所在的档没武装，清掉它
/// （2026-12-08 smp-sched 道巡检）。
///
/// running 任务也常驻环，带的 `throttle_all` 连它一起置位；到下一拍强制让点之前
/// 它还在跑，这段窗里的一次 recv 就能走到这里。结算把它的 effective 回落到一个
/// 没武装的档（还没懒武装的带）之后，原带的 `unthrottle_all` 只认现任成员，pick
/// 扫描的 `lazy_enforce` 在未武装槽又按契约零动作——限流位再没有愈合点，任务
/// 永远不出选。fair 任务的这一位只可能来自带限流；没武装的带不翻期、不解限，
/// 位留不住，当场清。
///
/// 不动的三种：没带限流位的；deadline 任务（它的位归 S5-c 逐任务预算执法——判据
/// 单源 `band_member`）；所在带已武装的（pick 扫描照那一带的限流状态补置或清位）。
#[inline]
fn drop_stale_throttle(t: &mut Task) {
    if t.held_locks & crate::task::HELD_THROTTLE == 0 {
        return;
    }
    let now = t.intent_effective;
    if !berry_bandface::band_member(now, t.prio_effective, now) {
        return;
    }
    if crate::band::band_on(now) {
        return;
    }
    t.held_locks &= !crate::task::HELD_THROTTLE;
}
