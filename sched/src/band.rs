//! band 预算包络（v1.2 `调点调度-v1.2.md` §7 / ADR #42 第二段）——S5-c
//! 逐任务 deadline 预算的**带级**同构最小面。
//!
//! 已裁机制清单的最小子集：静态 8 槽 [`BandBudget`] 表 + **整数微记账**
//! （QNX 三件套之一——CNTVCT 周期数整数累加，无小数无换算堆）+ **事件驱动
//! 周期翻转**（[`period_check`] 对 CNTVCT 一比较，消费点顺带调——绝不复活
//! 周期 tick）。带键 = intent（§11「band 不加 attr 字段（intent 即带键）」
//! ）：任务侧读 `intent_effective`（§3.6 调度决策一律看 effective），进程
//! 侧 `Process.band_id` 记账（kernel crate——sched 不反向依赖内核，同
//! `proc_tag` 的 crate 边界纪律）。
//!
//! **默认全关**：槽初值 quota/period = 0 = 该带不设包络——`consume` 恒
//! false、`throttle_all` 零扫描，与接口缺席逐位等价。2026-11-16 第五刀
//! M4 并线（R4 语义审计链 1 补刀）：执法经 `class.rs::FairBand` 四 API
//! 包装进热路径——带参数（quantum/latency_target）**懒武装**（首消费时
//! configure，见 `FairBand::arm`）；显式 configure（启动配置/ktest 手驱）
//! 优先，已武装槽不覆写。生产消费点 = `FairBand::tick`（consume_in_period→
//! throttle_all）+ `sched::tick` 入口扫 `class::band_period_sweep`
//! （period_check→unthrottle_all——带全限流时的翻期兜底）。
//!
//! **SMP 安全账面**（v1.3 §5 预研建议③ / `调度器SMP部署设计-v1.0.md` §3
//! 「SMP band 计账」）：热路径两热字——consumed/deadline——自 S6-k 单核
//! 形态升**全局原子账**（[`BAND_ACCOUNTS`] 内每带 64B 合置票锁 +
//! consumed/deadline/throttled，单源 `berry_bandface::BandAccount`）：
//! 消费 [`consume`] 与翻期 [`period_check`] 在同一把公平票锁内成对原子
//! ——翻期先清账、清限流，最后 Release 发布新 deadline；读者见新期
//! deadline 必见清零后的账。Wave 2AS 根修旧「deadline CAS 赢家后再清账」
//! 的窗里他核 fetch_add 被清零吞掉的真实多核丢账竞态。单核锁首试即成
//! = 行为逐位零变化；BANDS 冷配置（quota/period/throttled 镜像）仍
//! `static mut` 屏蔽窗纪律（表已入册 `tools/writable_globals.txt`，
//! 同款例外先例 = policy.rs 三件套①：SHD_WHERE 原子化不拆 SNAPS 的
//! static mut 面）。
//!
//! **与 S5-c 逐任务预算分立**：deadline 任务（`prio_effective ≥
//! PRIO_DEADLINE`）被 RT/deadline 屏蔽不变量豁免（§10）——本模块环扫均
//! 跳过之；其 [`HELD_THROTTLE`] 位只归 S5-c 逐任务执法（`class.rs::tick`
//! 置 / `lazy_unthrottle_deadlines` 清），带级执法永不触碰。fair 任务的
//! THROTTLE 位同理只归本模块（双位分立纪律的位内版本：一消费者一位）。
//!
//! W3-Q19：预算数学判定律（首越线单赢家/下一期界/CAS 防双翻入环门/
//! 配置三态/带成员豁免判）单源已迁 `berry-bandface`（host 可测钉板）；
//! 本模块保留 BANDS static mut 槽镜像 + CONSUMED/DEADLINES 原子账 +
//! throttle/unthrottle 环扫裸并发机械，判定面消费 bandface 纯函数
//! （零第二实现——`berry-emface` 同款纪律）。

use core::sync::atomic::Ordering;

use crate::runqueue::Runqueue;
use crate::task::{Task, HELD_THROTTLE};

// ---- 槽形与判定律（单源 = berry-bandface；此处 re-export 供
// kernel/ktest 既有消费面零改动）----

pub use berry_bandface::{
    armed, band_member, band_util_q12, configure_slot, consumed_crossed, deadline_next, period_due,
    slot_ok, BandAccount, BandBudget, BAND_SLOTS,
};

/// band 静态表（8 槽）——冷配置 + 观测镜像。G0 单核静态例外——与
/// `class.rs::LAST_VCT` / `policy.rs::SNAPS` 同款纪律：`static mut` 写面只
/// 经 `&raw mut` 取裸指针（不立引用），全部调用点在 IRQ 屏蔽/调度窗内
/// （tick / pick_next 语境）单核顺序访问；表已入册
/// `tools/writable_globals.txt`（scheduler 组）。热路径三热字
/// consumed/deadline/throttled 均已升全局原子账（[`CONSUMED`]/
/// [`DEADLINES`]/[`THROTTLED`]）——槽内同名字段只是 [`configure`] 写入的
/// 初始镜像，[`state`] 合并点以原子账为准覆盖读；槽内仍具语义的字段仅剩
/// quota/period（冷配置，configure 启动面单点写）。
static mut BANDS: [BandBudget; BAND_SLOTS] = [const { BandBudget::OFF }; BAND_SLOTS];

/// Lock Model #62 Wave 2AS：每带独占 64B 缓存行的热账槽（票锁 +
/// `consumed`/`deadline`/`throttled` 合置，单源 `berry_bandface::BandAccount`）。
/// 1. 消除原三张紧凑全局数组在 8 带间的跨带伪共享（更新 INTERACTIVE 不再失效 UTILITY/BACKGROUND）；
/// 2. 将 `consume`/`period_check`/`state` 的 3 次独立缓存行访存合并为 1 次单行命中；
/// 3. **Wave 2AS 根修**：消费与翻期同锁成对原子——旧「deadline CAS 赢家
///    后再清账」的窗里，他核 `consume` 的 fetch_add 会落在旧账上随后被
///    清零吞掉（新周期第一笔消费丢失）。票锁临界窗只有几条访存指令；
///    调用点沿用既有 IRQ 屏蔽/调度窗纪律（consume/period_check/configure
///    全在 tick/pick/启动窗内——同-core IRQ 重入面闭合）。
static BAND_ACCOUNTS: [BandAccount; BAND_SLOTS] =
    [const { BandAccount::new() }; BAND_SLOTS];

/// 武装槽计数（SMP-01 lazy 执法扫描门）：configure 维护的武装槽数——
/// 零武装（unit 单带负载的常态）时 [`crate::class`] 的 pick 扫描对每节点
/// 零执法成本（一次 Relaxed 原子读 + 分支）。原子 static 同
/// [`DEADLINES`] 纪律（A12——免入册 writable_globals）；写点唯一 =
/// [`configure`]（boot/ktest 单写者窗）。
static ARMED: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// CP-14 admission band 项（Q12 定点——1.0 = 4096）：全武装带
/// `Σ quota×4096/period`（向下取整、饱和累加）。镜像一致性依据：
/// quota/period 唯一写点 = [`configure`]（冷配置面，重配即整表重算），
/// 读者 Acquire 载入必见与 BANDS 冷配置同批的值。与
/// `DL_TOTAL_UTIL_Q12`（syscall.rs）**分账不分源**——deadline admission
/// 判面在 syscall 入口把两账相加后比 `DL_UTIL_MAX_Q12`（0.95 = 3891）。
static BAND_TOTAL_UTIL_Q12: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);

/// 取带槽裸指针（band 越界 → None）。界门单源 `berry_bandface::slot_ok`。
///
/// # Safety（解引用窗，各访问点挂）
/// 调用点须在 IRQ 屏蔽/调度窗内（单核独占写，同 `LAST_VCT`）。
#[inline]
fn slot(band: u8) -> Option<*mut BandBudget> {
    if !slot_ok(band) {
        return None;
    }
    // SAFETY: 声明点取裸指针不立引用（E0133 解除的就是这一层，同 policy.rs
    // SNAPS）；不解引用、无别名窗问题。
    Some(unsafe { &raw mut BANDS[band as usize] })
}

/// 带成员桥接：读 Task 的 intent/prio effective 后交纯面判（判定律单源
/// `berry_bandface::band_member`——intent 即带键 §11 + deadline 豁免 §10）。
#[inline]
fn task_member(t: *const Task, band: u8) -> bool {
    // SAFETY: 环上任务均调度器拥有；调用侧屏蔽窗内（同 pick）。
    unsafe { band_member((*t).intent_effective, (*t).prio_effective, band) }
}

/// 配置某带包络（启动配置面——§7「数字进启动配置」；quota/period **均正**
/// 才开执法，任一 0 = 关）。`now` = 当前 CNTVCT（首期起点）。
///
/// 返回是否已武装。重配即清账翻期（本期已耗归零）——mid-flight 翻配置的
/// 收口义务：**先 `unthrottle_all` 清环上残留限流位，再 configure(0)**。
/// 原子账（[`CONSUMED`]/[`DEADLINES`]）与槽镜像同批重臂/归零——[`state`]
/// 合并读的逐位等价义务（关态 = `BandBudget::OFF` 逐字段成立）。判序
/// 单源 `berry_bandface::configure_slot`（三态）。
pub fn configure(band: u8, quota: u64, period: u64, now: u64) -> bool {
    let Some(out) = configure_slot(band, quota, period, now) else { return false };
    let Some(s) = slot(band) else { return false }; // 不可达（configure_slot 已界检）
    let i = band as usize;
    let deadline = match out {
        berry_bandface::ConfigOut::Armed { deadline } => deadline,
        berry_bandface::ConfigOut::Off => 0,
    };
    // SAFETY: 屏蔽窗内单核独占写（slot 契约）。
    unsafe {
        *s = if let berry_bandface::ConfigOut::Armed { .. } = out {
            BandBudget { quota, period, consumed: 0, deadline, throttled: false }
        } else {
            BandBudget::OFF
        }
    }
    BAND_ACCOUNTS[i].configure(deadline);
    // SMP-01：武装槽计数随配重算（单写者窗内整表重数——configure 是唯一
    // 冷配置写点，幂等重数无需增量记账）。
    // SAFETY: 只读走查；屏蔽窗内无并发写（slot 契约）。edition 2024 下
    // static mut 数组经 &raw const 建共享引用（不立 static mut 别名）。
    let table: &[BandBudget; BAND_SLOTS] = unsafe { &*&raw const BANDS };
    let mut n = 0u32;
    for s in table.iter() {
        if armed(s) {
            n += 1;
        }
    }
    ARMED.store(n, Ordering::Relaxed);
    // CP-14 admission band 项同批重算：Σ quota×4096/period（饱和累加——
    // 超额带（>100%）保真 > 4096，判面只会更紧不回绕）。
    let total = table.iter().fold(0u64, |acc, s| {
        acc.saturating_add(band_util_q12(s))
    });
    BAND_TOTAL_UTIL_Q12.store(total, Ordering::Release);
    matches!(out, berry_bandface::ConfigOut::Armed { .. })
}

/// 是否存在任一武装槽（pick 扫描的 lazy 执法门——零武装时逐节点零成本；
/// Relaxed 纯统计门，同 [`DEADLINES`] 口径）。
pub fn any_armed() -> bool {
    ARMED.load(Ordering::Relaxed) != 0
}

/// CP-14 admission band 项读出口（Q12 定点——1.0 = 4096；未武装恒 0）。
/// 与 `DL_TOTAL_UTIL_Q12` 相加后与 `DL_UTIL_MAX_Q12`（3891 = 0.95）比较
/// ——band 预算显式计入 deadline admission 头寸（M5 补写件）。
pub fn total_util_q12() -> u64 {
    BAND_TOTAL_UTIL_Q12.load(Ordering::Acquire)
}

/// 该带包络是否在执法（quota/period 均正且带在表内）。判据单源
/// `berry_bandface::armed`。
pub fn band_on(band: u8) -> bool {
    let Some(s) = slot(band) else { return false };
    // SAFETY: 只读；屏蔽窗内无并发写（slot 契约）。
    unsafe { armed(&*s) }
}

/// 武装槽的 quota 周期数镜像（04 号审计机会四①（2026-11-17））：该带在
/// 执法（armed 单源判——quota∧period 均正，同 [`band_on`]）→
/// `Some(quota)`；越界 / 未武装 → None。只读冷配置字段，屏蔽窗契约同
/// [`band_on`]（quota/period 唯一写点 = [`configure`] 启动面，slot 契约）。
///
/// 镜像一致性依据：quota 唯一写点 = [`configure`]（重配面收口义务「先
/// [`unthrottle_all`] 清环上残留限流位，再 configure」——见其 doc），且
/// 消费侧的表行 quantum_ns 与 cntfrq 运行期恒定 ⇒ 槽值 == 现算值
/// （`ns_to_cycles(quantum_ns)`）逐位——消费方（class.rs 私有
/// `FairBand::quantum_cached`）据此免每授片一次 cntfrq MRS + u128 软除法
/// （数十指令）。**语义变化明示**：显式 configure 后授片跟随**槽 quota**
/// ——与 `FairBand::arm`「显式 configure 优先（已武装槽不覆写）」同向，
/// 授片与 [`consume`] 执法同源（同一 quota 判越线）；未来 M4 启动配置
/// 覆盖路径（`FairBand::new` 显式参数面）接入时须记名本跟随语义。全树
/// 零外部直连（class.rs 私有 `quantum_cached` 唯一消费者）——不进
/// lib.rs re-export。
pub fn quota_cycles_of(band: u8) -> Option<u64> {
    let Some(s) = slot(band) else { return None };
    // SAFETY: 只读冷配置字段（quota/period）；屏蔽窗内无并发写（slot 契约）。
    // 单趟读定门（审查轮收口）：quota/period 各读一次、以**同一次读到的值**
    // 定门与返回——杜绝「armed 门过、返回值二次读撞 configure(0) 清零窗」的
    // Some(0) 撕裂形（跨核重配竞态下读旧读新皆有界，但 Some(0) 越出记档口径）。
    unsafe {
        let b = &*s;
        let (q, p) = (b.quota, b.period);
        (q > 0 && p > 0).then_some(q)
    }
}

/// 槽快照拷出（ktest / telemetry 观测面；越界 → None）。**真账合并读**：
/// consumed/deadline/throttled 取自 [`BAND_ACCOUNTS`]（`BandAccount::
/// snapshot`——不取锁，Acquire deadline 先行、Relaxed consumed 后随）；
/// 槽内同名字段已退化为镜像。见新期 deadline 必见清零后的账（翻期
/// 发布序）。
pub fn state(band: u8) -> Option<BandBudget> {
    let s = slot(band)?;
    let i = band as usize;
    // SAFETY: 只读冷配置拷贝（quota/period 仅 configure 写）；动态热字
    // consumed/deadline/throttled 由下方全局原子账覆盖。
    let mut snap = unsafe { *s };
    let (consumed, deadline, throttled) = BAND_ACCOUNTS[i].snapshot();
    snap.deadline = deadline;
    snap.consumed = consumed;
    snap.throttled = throttled;
    Some(snap)
}

/// 微记账：把 `cycles` 周期数记到 `band` 本期账上（tick 记账点按 CNTVCT
/// 增量调——同 `Fair::tick` 的 delta 口径）。返回 true = 本期预算**首**
/// 越线（调用方随后 [`throttle_all`]——记账与环执法分两步，热路径可合并）。
/// 包络关 / 带越界 → false 不记账。
///
/// SMP 安全（SMP §3 / v1.3 §5 预研建议③ + Wave 2AS）：[`BAND_ACCOUNTS`]
/// 票锁内 fetch_add + 首越线判定 + throttled 置位**成对原子**——与
/// [`period_check`] 的清账/翻期互斥，根治旧「CAS 后清账」窗里他核消费
/// 被吞的多核丢账竞态。首越线单赢家律不变（锁内 prev/now 判定全局恰
/// 一次 true）。u64 环绕 = 单期累计 2^64 CNTVCT 周期（@1GHz ≈ 584 年）
/// ——不可达，不设防。
///
/// **裸记账**（无 `now`、不剪辑）：ktest 手驱与不带期内律的调用面用。
/// 生产热路径（`FairBand::tick` / 切出结算）2026-12-10 起走
/// [`consume_in_period`]——期界判断与记账同一次临界区。
pub fn consume(band: u8, cycles: u64) -> bool {
    let Some(s) = slot(band) else { return false };
    // SAFETY: quota/period 冷配置只读（configure 启动面写，slot 契约）。
    let (quota, period) = unsafe { ((*s).quota, (*s).period) };
    if quota == 0 || period == 0 {
        return false;
    }
    let crossed = BAND_ACCOUNTS[band as usize].consume(quota, cycles);
    if crossed {
        // Wave 2DF（CP-14 超支可观测首刀）：首越线入账（每期至多一次；
        // 翻期清零后下期再越线再计——`band_overruns` 读出口 / `SCHED`
        // 行 `ovr=` 消费面）。
        crate::stats::note_band_overrun(band);
    }
    crossed
}

/// 带 CBS 期内律的微记账（2026-12-10）：`delta` 里**落在本期之内**的那一段
/// 记到 `band` 本期账——**期界判断与记账在同一次票锁临界区内完成**
/// （`BandAccount::consume_in_period`：锁内读 deadline → 剪辑到
/// `now − (deadline − period)` → 同一把锁内 fetch_add）。返回 true = 本期
/// 预算**首**越线（调用方随后 [`throttle_all`]）。包络关 / 带越界 → false
/// 不记账。
///
/// 原形是 `FairBand::consume` 的锁外两步——[`state`] 读快照 → 剪辑 →
/// [`consume`] 锁内记账。对核的 [`period_check`] 插在剪辑与记账之间时，
/// 按旧期界剪出来的量落进**刚清零的新期账**：quota < period 的带（效用带
/// 20ms/50ms、后台带 40ms/250ms）新期一开就误限流，白等到下一次翻期。
/// 本入口下剪辑所依的期界与落账的期恒为同一期——翻期在前则按新期起点
/// 重算（旧期那一段不记），记账在前则随后的翻期清账。无交错时的数与
/// 原形逐位相同（`berry-bandface` host 对拍）。
pub fn consume_in_period(band: u8, delta: u64, now: u64) -> bool {
    let Some(s) = slot(band) else { return false };
    // SAFETY: quota/period 冷配置只读（configure 启动面写，slot 契约）。
    let (quota, period) = unsafe { ((*s).quota, (*s).period) };
    if quota == 0 || period == 0 {
        return false;
    }
    let crossed = BAND_ACCOUNTS[band as usize].consume_in_period(quota, period, delta, now);
    if crossed {
        // 同 [`consume`]：首越线入账（每期至多一次）。
        crate::stats::note_band_overrun(band);
    }
    crossed
}

/// 事件驱动周期翻转：`now ≥ deadline` 即翻期（tick / pick_next 顺带调——
/// 零额外定时器，同 S5-c lazy unthrottle 的消费点形态）。翻期 = 清账 +
/// 清限流标记 + 重臂 deadline（固定步数跳到下一期界，保留原预算期相位）。
///
/// 返回 true = 已翻期（调用方随后 [`unthrottle_all`]）。包络关 / 未到期 /
/// 带越界 → false。
///
/// SMP 防双翻（SMP §3 / v1.3 §5 预研建议③ + Wave 2AS）：翻期在
/// [`BAND_ACCOUNTS`] 票锁内**清账 → 清限流 → Release 发布新 deadline**
/// 成对原子——与 [`consume`] 互斥，后进者取锁后重读 deadline 见未来期
/// 即 false。下一期界单源 `berry_bandface::deadline_next`。读者（[
/// `state`] / [`nearest_throttle_wake`]）Acquire 见新期 deadline 必见
/// 清零后的账。旧「deadline CAS 赢家后再清账」形态在 CAS 与清账间给
/// 他核 fetch_add 留窗——新周期第一笔消费被清零吞掉；票锁闭合该窗。
pub fn period_check(band: u8, now: u64) -> bool {
    let Some(s) = slot(band) else { return false };
    let i = band as usize;
    // SAFETY: quota/period 冷配置只读（configure 启动面写，slot 契约）。
    let (quota, period) = unsafe { ((*s).quota, (*s).period) };
    if quota == 0 || period == 0 {
        return false;
    }
    BAND_ACCOUNTS[i].period_check(period, now)
}

/// 最近限流带截止（SMP-01 F5 强制让点的醒源面，2026-11-16）：`armed` 且
/// `throttled` 镜像真的槽中 [`DEADLINES`] 最小值——即最早「翻期解限」时刻。
/// 无（未武装 / 无一在限流）→ None。
///
/// 消费点 = `sched.rs::nearest_deadline`/`nearest_deadline_park`（与 SLEEPQ 队头 min 合并；醒源刀 2026-11-18 起 park 形另并逐任务第三源）：idle/park
/// 停泊武装与 tick 入口收紧据此定时——F5 强制让点（限流 cur 不再续跑、核回
/// idle/park）之后，停泊核在带翻期时刻自醒（tick → `band_period_sweep`
/// 翻期解限 → pick 回场）。缺此面则深 park（mask CNTV 无 tick）把「让点」
/// 变「永久饿死」：sweep 永不再运行、限流永不翻期、无人再醒。非限流武装
/// 槽不参与（无解限义务——零多余醒源）。
///
/// 读序：`throttled` 镜像（`BandAccount::throttled`——Acquire，零锁）
/// 先行、`BandAccount::deadline`（Acquire）后随——与 [`period_check`]
/// 翻期「清镜像 + Release 发布新 deadline」配对：镜像真 ⇒ 读到的
/// deadline 必为置位同窗或之后的值。防御面：镜像真而账 0（configure
/// 半途态——实际同批落账不可达）跳过，方向安全。
pub fn nearest_throttle_wake() -> Option<u64> {
    let mut best: Option<u64> = None;
    for b in 0u8..(BAND_SLOTS as u8) {
        let Some(s) = slot(b) else { continue };
        // SAFETY: 只读冷配置（quota/period 仅 configure 写）；throttled 走
        let acc = &BAND_ACCOUNTS[b as usize];
        if !unsafe { armed(&*s) } || !acc.throttled() {
            continue;
        }
        let d = acc.deadline();
        if d == 0 {
            continue;
        }
        best = Some(best.map_or(d, |x: u64| x.min(d)));
    }
    best
}

/// 为停泊核本环上仍带 `HELD_THROTTLE` 的未冻结 fair 成员算最近醒源（2026-12-09
/// smp-sched 道巡检：闭合 `pick_next_filtered`/`forced_yield` 与
/// `nearest_deadline_park` 之间对核翻期的丢唤醒窗）。
///
/// 读序严格为 **`deadline`（Acquire）先行、`throttled`（Acquire）后随**——与
/// `BandAccount::period_check`「先清 `throttled = false`、最后 Release 发布新
/// `deadline`」配对：
/// - 见到新期 `deadline` 且未在新期再次越线时，`throttled` 必读到 `false` → 返回
///   `Some(now)`（成员身上的 `HELD_THROTTLE` 已成陈旧残留，停泊核须立即醒来经
///   `lazy_enforce` 清位回场，绝不 `mask()` 深睡）；
/// - 仍限流中（`throttled == true`）且 `deadline != 0` → 返回 `Some(deadline)`；
/// - 带未武装或越界 → 返回 `None`（不武装，防未武装槽 `lazy_enforce` 零动作活锁）。
pub(crate) fn band_wake_for_residual(band: u8, now: u64) -> Option<u64> {
    if !band_on(band) {
        return None;
    }
    let acc = &BAND_ACCOUNTS[band as usize];
    let d = acc.deadline();
    if !acc.throttled() {
        Some(now)
    } else if d != 0 {
        Some(d)
    } else {
        None
    }
}

/// 带级限流：扫环上带成员（intent_effective == band 的 fair 任务）置
/// [`HELD_THROTTLE`]（eligible 过滤 → 不再出选，同 S5-c）。幂等（已置位
/// 不重复计数）。deadline 任务豁免（[`band_member`]）；FROZEN 位不碰
/// （进程冻结独占语义）。返回本次置位数。
///
/// # Safety 契约（调用方）
/// rq 环节点有效且在环；屏蔽窗内调用（tick / pick_next 语境——同
/// `lazy_unthrottle_deadlines`）。包络关 / 带越界 → 0 零扫描。
/// SMP 面（F3，SMP-01 §3.3）：生产 tick 路径（`FairBand::tick` /
/// `band_period_sweep`）的调用须另在本核 RQ 锁窗内——对核 `try_steal_one`
/// 持本环锁 unlink（半摘节点 next 暂 None / 残子环自旋），免锁走查读撕
/// 态；tick 面用 `sched::try_rq_lock` 非阻塞窗（永不等待 ⇒ 永不 wedge）。
/// 本函数自身不取锁（ktest 本地环免锁直调不变）。
pub fn throttle_all(band: u8, rq: &Runqueue) -> usize {
    if !band_on(band) {
        return 0;
    }
    // 只在当期限流中才执法：consume 放票锁到本核取 RQ 锁之间的窗里，他核可能已经
    // 翻期清旗，迟到的首越线通知不得把新期的成员限流掉（紧随其后的 low_weight
    // VD 重臂同在此门之后）。
    if !BAND_ACCOUNTS[band as usize].throttled() {
        return 0;
    }
    let mut count = 0;
    let head = rq.head();
    let mut cur = head;
    while let Some(c) = cur {
        let t = c.as_ptr();
        // SAFETY: 环上任务均调度器拥有且在环；调用侧屏蔽窗内（同 pick）。
        unsafe {
            // §A136：先访当前节点，再推进并判回 head。
            if task_member(t, band) && (*t).held_locks & HELD_THROTTLE == 0 {
                (*t).held_locks |= HELD_THROTTLE;
                count += 1;
            }
            cur = (*t).rq_next.get();
        }
        if cur == head {
            break; // 环终止（尾节点处理后才判——§A136）
        }
    }
    count
}

/// 带级解限流：扫环上带成员清 [`HELD_THROTTLE`]（**只清本位**——FROZEN
/// 是 SuspendToken close 独占解除语义，同 S5-c 惰性解冻的单位纪律）。
/// 翻期（[`period_check`] 返 true）后调；也可独立调（关包络前清残留）。
/// 返回本次清位数。
///
/// # Safety 契约（调用方）
/// 同 [`throttle_all`]（环节点有效、屏蔽窗内；带越界 → 0）。
pub fn unthrottle_all(band: u8, rq: &Runqueue) -> usize {
    let mut count = 0;
    let head = rq.head();
    let mut cur = head;
    while let Some(c) = cur {
        let t = c.as_ptr();
        // SAFETY: 环上任务均调度器拥有且在环；调用侧屏蔽窗内（同 pick）。
        unsafe {
            // §A136：先访当前节点，再推进并判回 head。
            if task_member(t, band) && (*t).held_locks & HELD_THROTTLE != 0 {
                (*t).held_locks &= !HELD_THROTTLE;
                count += 1;
            }
            cur = (*t).rq_next.get();
        }
        if cur == head {
            break; // 环终止（尾节点处理后才判——§A136）
        }
    }
    count
}

// ---- SMP-01（双核全路径验证）：跨核限流执法的 lazy-pick 兑现 ----
//
// 缺口（本仓注释此前以「SMP lazy-pick 执法刀（SMP §3）」挂账，本轮收口
// 最小面）：带预算的**记账**已全局原子（[`CONSUMED`]/[`DEADLINES`]——
// SMPD-3），但**环执法**仍是单环面——
// - [`throttle_all`] 只扫**越线核自己的**环：consume 首越线单赢家在核 A，
//   核 B 环上的同带成员照跑（全局配额、局部执法的跨核缝隙）；
// - [`unthrottle_all`] 只扫**翻期 CAS 赢家的**环（`class.rs::
//   band_period_sweep` 头注）：输家核的成员限流位残留；更深的洞 = 残留
//   成员使输家核 pick 恒 None → 深 park（mask CNTV）→ 该核**永无 tick**
//   → 翻期 CAS 永不再被该核争夺——残留成员被结构性无限饿死（不是「迟
//   一期」是「无人再解」；且残留者仍占环长，[`crate::sched::place`] 的
//   K=2 深度失衡判据把死重当负载，路由面也被污染）。
//
// 兑现（lazy-pick 最小形，与 `lazy_unthrottle_deadlines` 同消费点形态）：
// pick 扫描（`Fair::scan_filtered`——本核 RQ 锁窗内，环的**归属核**执行）
// 逐节点双向对账——带限流中（槽 `throttled` 镜像真）→ 补置 THROTTLE；
// 带已翻期（镜像假）→ 清残留。位语义与环扫 API 逐位一致（幂等 / deadline
// 豁免 / FROZEN 不碰）；VD 重臂不在此面（残留清理路径成员 VD 已是
// low_weight 重臂值——EEVDF 的 vruntime 前进兜底不饿死；high_weight 回场
// 优势损失是本最小面的已知代价，记录在案）。

/// 单成员 lazy 执法（pick 扫描逐节点调；调用契约 = 本核 RQ 锁/屏蔽窗内、
/// `t` 为本环在环任务）。未武装槽 / deadline 豁免（[`band_member`] 单源）
/// → 零动作。双窗门 [`any_armed`] 在扫描外层（零武装负载逐节点零成本）。
pub fn lazy_enforce(t: *mut Task) {
    // SAFETY: 调用契约如上（屏蔽窗内读写 Task 的 THROTTLE 单位——fair
    // 任务该位专属本模块，S5-c 逐任务预算只写 deadline 任务而 band_member
    // 已豁免之）；槽字段读取同 state() 的屏蔽窗契约。
    unsafe {
        let b = (*t).intent_effective;
        let Some(s) = slot(b) else {
            return;
        };
        let s = s as *const BandBudget;
        if !armed(&*s) {
            return; // 未武装：零动作（unit 档常态——扫描门兜底的双保险）
        }
        if !task_member(t, b) {
            return; // deadline 豁免（判定单源 band_member——RT 屏蔽不变量）
        }
        // S32：BandAccount::throttled（Acquire，零锁）——与 consume(Release)/
        // period_check(Release) 配对，彻底消除跨核非原子 bool 读数据竞争 UB。
        if BAND_ACCOUNTS[b as usize].throttled() {
            (*t).held_locks |= HELD_THROTTLE; // 幂等置位（跨核补执法）
        } else {
            (*t).held_locks &= !HELD_THROTTLE; // 幂等清位（翻期残留愈合）
        }
    }
}
