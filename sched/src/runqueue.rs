//! Runqueue（侵入式双向环形链表，`NonNull<Task>` 裸指针）+ CPU 拓扑（`Topo`）。

use crate::spin::SpinLock;
use crate::task::Task;
use berry_ringface::eevdf_math::DlServer;
use berry_ringface::ilist::RingStore;
use berry_tickface::{active_cstates_for, TeoIdleGovernor};
use core::cell::Cell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// 单 CPU 的运行队列。G0 单核：全局一个。
///
/// 链表游标 `head` 用 `Cell`：使 [`crate::class::SchedClass::pick_next`] 在
/// `&Runqueue`（不可变）下仍能旋转游标（round-robin），**无需改冻结合约为
/// `&mut Runqueue`**（plan Bug 5）。
///
/// 环形：尾节点的 `rq_next == head`、`head.rq_prev == 尾`。`head` 是「下一个将被
/// pick 的任务」；`rotate()` 返回旧 head 并把游标前移到 `head.next`。
///
/// 64B 缓存行对齐（Scheduler v2.0 Wave 0）：保证 `PER_CPU_RQ` 任两槽绝不共享
/// 缓存行，消除跨核抢锁与账本更新的伪共享（Wave 2AT 起全域槽宽 =
/// `berry_balface::PERCPU_SLOTS`）。
#[repr(C, align(64))]
pub struct Runqueue {
    head: Cell<Option<NonNull<Task>>>,
    /// 环长记账（link_back 增 / unlink 减——均在实际接线后）。`ring_check`
    /// 以「走查步数 == len」执法：**孤儿段形态下从 head 走圈仍闭合**（活圈
    /// 自闭合），只有对账才能显形「有成员不在头可达圈上」（复盘雷 2 残留
    /// 诊断——五任务静默失联的确诊机制即此形态）。
    ///
    /// **S-3c c-2b slice 3（Q3 收口）**：`Cell<usize>` → `AtomicUsize`——
    /// `place()` 表锁语境免锁读远环 len，撕裂读由原子性消解（Q3 二选一取
    /// 原子化：入锁窗方案 = 表窗内碰 RQ 面 F-E1 同族逆序 + C20 后双 RQ
    /// 升序双取；原子化免锁序牵连、终态合法）。取放恒在本队列 RQ 锁窗内
    ///（单写者——load+store 即可，全序由锁提供；原子性只为跨核**读**不
    /// 撕裂），两端 Relaxed；K=2 放置启发式与金丝雀对账容忍近似值。
    /// codegen 与 Cell 等形（ldr/str）——icount 零漂。
    len: AtomicUsize,
    /// 机会五③密度账本化（2026-11-19）：per-queue「在环两现役带计数」——
    /// interactive(0x02)/utility(0x03) 各一槽。消费面 = `sched::try_steal_one`
    /// 带感知偷取快照（旧形 = len 空判门+本队列 RQ 锁+整圈走查，账本化后
    /// 降两次 Relaxed 免锁读——快照恒得近真密度，不再只覆盖非空环）。
    ///
    /// **账点挂 `link_back`/`unlink` 结构原语层**（同 `len`/`sum_vruntime`/
    /// `DL_ON_RING` 三先例）：出环生产路径不止 `Fair::dequeue` 一条——block
    /// 直调 `unlink`、steal 摘对核环也直调——挂类层必漏账。
    ///
    /// **纪律同 [`Self::len`]**：一切写点（link/unlink/`density_reclass`）
    /// 在本队列 RQ 锁窗内单写者，load+store 免 RMW、两端 Relaxed；原子性
    /// 只为跨核读者（偷取快照）防撕裂（`place()` 的 len 免锁读先例）。
    ///
    /// **在环改档须重登**（settle 带变）：与 `DL_ON_RING` 的「带位在环上
    /// 不变」假设不同——密度轴有生产在环 `intent_effective` 写点（intent
    /// 结算借入/回落，`sched::intent_settle_current_ext` 锁包调
    /// [`Self::density_reclass`]）；漏登 = 账本无界漂移（usize 下溢回绕
    /// 巨值），后果有界于偷取偏好序次优，执法 = `integrity_check` 双边
    /// 等式（每 100 切换金丝雀内必捕获）。ktest 直改在环 intent 后须调
    /// [`Self::resync_density`] 洗账（现存零回填点，义务纯前瞻）。
    ///
    /// **单源等价律**：`band_of_task(t)==INTENT_x ⟺ intent_effective==INTENT_x`
    /// （`FairBand::new(intent,·)` 使 band_id==intent 恒成立）——link/unlink
    /// 的常量比较与偷取旧走查的 `band_of_task` match 逐位等价。
    ///
    /// 命名消歧：与 `util.rs` 的 utilization EWMA 族（`UTIL_*`——PM 频率
    /// 信号）无涉；`util_count` 是 utility **意图带**在环计数。
    int_count: AtomicUsize,
    util_count: AtomicUsize,
    /// Wave 2AE：本环当前带 `misfit_up` 标记的在环任务数——忙态
    /// misfit 拉取门的数据源（大核自身环深 ≥ 2 时，只要对核环上有
    /// 失配任务，也主动拉取一任务——big.LITTLE 忙态切换的另一半）。
    ///
    /// 账点三处闭环：`link_back`/`unlink` 结构原语层读写**当下**
    /// `misfit_up`；运行期 flag 翻转（`class.rs::update_v2_signals` 与
    /// `try_steal_one` 清位）经 `sched::misfit_count_add` 同步入账。
    /// integrity_check 双边等式执法（漏账 = 拉取门漏开/恒开，均响亮失败）。
    ///
    /// **这个账本有两个写者**，与 `int_count` / `util_count` 不同：flag 翻转在
    /// tick 与切出结算里做，不持本环 RQ 锁；入环 / 摘环在 RQ 锁窗内做，而持
    /// 本环锁的可以是对核（对核唤醒往本环入队、对核偷取从本环摘）。所以三处
    /// 写点**都得走 [`Self::misfit_count_add`] 的原子加减**——锁内那两处要是
    /// 「读—改—写」的裸存，与锁外的 CAS 撞上就盖掉一次入账（账本漂移，
    /// integrity_check 随后 panic）。
    misfit_count: AtomicUsize,
    /// 本环当前在环 deadline 任务数（与 `len` 同为 RQ 锁窗内单写者 load+store，
    /// 供 `Fair::tick` O(1) 免锁判定本核是否存在等待中的 Fair 任务驱动 `dl_server`）。
    dl_count: AtomicUsize,
    /// Σvruntime 增量账本（1.1/S2b+：EEVDF `avg_vruntime` 的 O(1) 化——
    /// 消费面 = `crate::class::avg_vruntime`，pick_next 热路径少一圈 O(n)
    /// 全环扫描）。账点三处闭环：`link_back` 加 / `unlink` 减（**结构原语
    /// 层**——steal 路径直调 `unlink` 不经 `Fair::dequeue`，挂原语层才无
    /// 漏账）/ `Fair::tick` 随 vdelta 加（在环门控：`IDLE_TASK` 永不在环，
    /// idle tick 不入账——与旧全环扫描从不含 idle 口径一致）。生产代码
    /// vruntime 写点仅此三处 ⇒ 账本与全环扫描逐位一致。
    ///
    /// 写侧 = **多写者 RMW**（fetch_add/fetch_sub，两端 Relaxed）：SMP 下
    /// 三账点不全在本队列 RQ 锁窗内——`Fair::tick`（IRQ 上下文免锁）与对
    /// 核锁窗内 link/unlink 并发写同一账本，load+store 非原子序 = 丢更新
    /// （账本偏低恰一个 vdelta 形态——ring_check 尸检 2026-11-11 定谳；
    /// 同 `DL_ON_RING` 的 fetch_add/fetch_sub 先例与论证）。tick 侧**不可**
    /// 收入锁窗：SVC 窗/SGI 回执忙等等路径持 RQ 锁跨核等待，tick 取锁 =
    /// 双核互等 wedge（实测）。读侧（pick/enqueue 的 avg）恒在锁窗内，值
    /// 稳定口径不变；原子性对免锁读者防撕裂。**已知残留**：走查侧（
    /// `ring_check`/`dl_on_ring_walk` 持锁）与对核免锁 tick 的（vruntime,
    /// 账本）二元组写仍可 ns 级撕裂（两写各自原子、二元组非原子）——
    /// 理论假阳性窗 ≪ 丢更新窗三个量级（本相 bug 已闭），实测未见。
    /// **一致性执法** =
    /// [`Self::ring_check`] 走查对账（每 100 切换金丝雀）：真和 ≠ 账本即
    /// panic——测试在环上直改 `Task::vruntime` 后须
    /// [`Self::resync_vruntime_sum`] 洗账。
    ///
    /// 溢出界：vruntime 增速 ≤ CNTVCT（weight ≥ SCALE=1024 ⇒ vdelta ≤
    /// delta），账本 u64 回绕需 ~9e3 年 @62.5MHz——工程不可达（原
    /// saturating 语义在可达域内与 RMW 等价；漂移域回绕仍被 ring_check
    /// 对账响亮捕获——等式比较对回绕值恒假）。
    sum_vruntime: AtomicU64,
    /// per-queue 自旋锁（S-3c c-2a 落形 → **c-2b 取放启用**；持有位 =
    /// `HELD_RQ0`/`HELD_RQ1`，记账在 `sched::rq_lock_of` 统一承担）。crate 内
    /// 自持 [`SpinLock`]（零 arch 依赖——b-1 时「A4 侦察形 lock 字段被依赖
    /// 方向约束否决」的解方即此；彼时注释预告的「S-3c 拆锁时结构再扩」由本
    /// 字段兑现）。过渡态 KL 全量在场 ⇒ 恒零争用（窗形先行，§A108）。
    lock: SpinLock,
    /// Scheduler v2.1：Linux 6.12+ 5% Fair 防饥饿 CBS 截止期服务器（默认 50ms / 1000ms）。
    /// 使用 `Cell` 维持与 `head` 一致的免 `RefCell` panic 内部可变性纪律（本核 IRQ 屏蔽单流写）。
    dl_server: Cell<DlServer>,
    /// Scheduler v2.1：每核 TEO/Menu 混合 C-State 空闲预测器（嵌于 Runqueue，零额外全局静态）。
    teo_idle: Cell<TeoIdleGovernor>,
    /// Scheduler v2.1：副核 `park_recheck` 跨 `wfi()` 测算实测睡眠时长的本核暂存（0 = 无在途）。
    park_idle_start_vct: Cell<u64>,
    park_idle_deadline_vct: Cell<u64>,
    park_idle_expected_ns: Cell<u64>,
}

const _: () = assert!(core::mem::align_of::<Runqueue>() == 64);

/// 环走查步数帽：**不低于线程合法总量加内核任务余量**——用户态经合法 API
/// 可造的线程上限是 `PROCESS_MAX × MAX_THREADS_PER_PROC`（64 × 16 = 1024，
/// 常量在内核 crate，编译期钉板在 `kernel/src/process.rs`：本帽须 ≥ 该积 +
/// 64），只挡断链死循环（走不回 head 的形态）——超帽即断言违约。旧值 128
/// 低于合法规模（调度审计 S03：129 个同环可运行任务或 129 个睡眠者即在下一次
/// 金丝雀拍点 panic 停机）；2048 与 sched-rt-gfx 设计的目标就绪队列规模同数。
/// 五处走查同吃本常量，改一处即全覆盖：生产四处是 [`Runqueue::ring_check`]、
/// `dl_on_ring_walk`、`dens_on_ring_walk` 与 SLEEPQ 链走查，另加仅测试与诊断用的
/// `resync_vruntime_sum`。
pub const RING_WALK_CAP: usize = 2048;

/// 入环前置判据：`t` 的链接字段须均 `None`（不在任何环上）。对在环者
/// `link_back` 会**覆盖写**其 prev/next——把环劈成「头可达活圈 + 孤儿段」
/// 的唯一结构原语（被劈出的任务 Ready 却永不被 pick = 静默失联；其
/// 「不在环上」契约此前只有文档零执法）。生产执法 = `link_back` 入口
/// assert 同一判据；独立导出供 ktest RING3 直测判据本身（真触发断言 =
/// panic = halt，ktest 只能测判据不能测炸）。
pub fn linkable(t: &Task) -> bool {
    t.rq_prev.get().is_none() && t.rq_next.get().is_none()
}

/// **S5-c 计数门账本**：全域「在环 deadline 任务数」（消费面 = `class.rs::
/// lazy_unthrottle_deadlines` 头部门——0 时跳过整圈环扫描；v1 常态全员
/// fair，门常闭 = 每次 pick 零扫描）。
///
/// **账点挂结构原语层**（`link_back`/`unlink`——同 `len`/`sum_vruntime`
/// 先例）：出环生产路径不止 `Fair::dequeue` 一条——block 直调 `unlink`
/// （`RR.dequeue` 会置 Exited，语义不符）、steal 摘对核环也直调——挂
/// `Fair::enqueue`/`dequeue` 必漏账。原语层全覆盖：出/入环结构手术
/// 只此两函数。
///
/// **全局而非 per-RQ**（设计取舍）：SMP 下本核 pick 读到的可能是对核
/// 环的份额——保守方向（多扫不漏扫），不会漏。多计来源恒合法：ktest
/// 本地环（只增不减）与 on-ring 降带（ktest D3 直改 prio——计数只反映
/// link 时刻带位）。**漏计（危险向：门跳过需要的解冻扫描）生产不存在**：
/// 生产升 DL 唯一点 = `apply_sched_attr_to_task`，恒在 enqueue 前
/// （`try_prepare_user` → 属性 → `enqueue_prepared_user`）；PI 捐赠只写
/// SLEEPQ 在队者（离环），唤醒入环时按已升值计数；`policy::apply` 权重
/// 夹紧 ±64 与 spawn 基线（≤64）够不到 1000 带。执法 = `integrity_check`
/// 单边对账（真扫 ≤ 账本，见 `dl_on_ring_walk`）。
///
/// **真 RMW 而非 len 的 load+store**：`len`/`sum_vruntime` 是 per-queue
/// 单写者（本队列 RQ 锁窗内免 RMW）；本账本全局双 RQ 锁窗多写者，
/// 须 `fetch_add`/`fetch_sub`。Relaxed 够——纯计数门无序角色（门读偏旧
/// = 保守），账点与结构手术同锁窗（锁全序保证读者可见性，同 `len` 论证）。
static DL_ON_RING: AtomicU32 = AtomicU32::new(0);

/// 计数门读（S5-c）：全域在环 deadline 任务数。0 = 环上（全域）无
/// link 时带位 ≥ PRIO_DEADLINE 的任务——lazy 解冻扫描可整圈跳过。
#[inline]
pub(crate) fn dl_on_ring() -> u32 {
    DL_ON_RING.load(Ordering::Relaxed)
}

impl Runqueue {
    pub const fn new() -> Self {
        Runqueue {
            head: Cell::new(None),
            len: AtomicUsize::new(0),
            int_count: AtomicUsize::new(0),
            util_count: AtomicUsize::new(0),
            misfit_count: AtomicUsize::new(0),
            dl_count: AtomicUsize::new(0),
            sum_vruntime: AtomicU64::new(0),
            lock: SpinLock::new(),
            dl_server: Cell::new(DlServer::new_default()),
            teo_idle: Cell::new(TeoIdleGovernor::new()),
            park_idle_start_vct: Cell::new(0),
            park_idle_deadline_vct: Cell::new(u64::MAX),
            park_idle_expected_ns: Cell::new(0),
        }
    }

    /// 取本队列自旋锁（S-3c c-2b 启用）。纪律同 `crate::spin` 头注：IRQ 屏蔽
    /// 窗内取放、不可重入、持窗禁切换；过渡态一切取放点在 KL 窗内（§A108
    /// 过渡态逆序——C20 收缩时随分号类别消解）。持有位记账由
    /// `sched::rq_lock_of`/`rq_unlock_of` 统一承担（本面不重复记账）。
    ///
    /// # Safety
    /// 调用方契约如上（屏蔽窗 + 不重入 + 窗内禁切换）。
    pub(crate) unsafe fn lock_acquire(&self) {
        self.lock.acquire();
    }

    /// **非阻塞**取本队列自旋锁（F3——SMP-01 §3.3）：单次 CAS，失败即返
    /// `false`（不自旋——`SpinLock::try_acquire` 直通）。**持有**语义与
    /// [`Self::lock_acquire`] 逐位相同（放锁配对 [`Self::lock_release`]、
    /// 窗内禁切换、不可重入），唯一差异 = 获取失败立即让路而非等待——
    /// tick 上下文（IRQ）自旋等本队列锁会与对核「持锁等本核」成环（wedge
    /// 判例，`sched::Fair::tick` 调用点注）。持有位记账不在此层（同
    /// [`Self::lock_acquire`]——由 `sched::try_rq_lock_of`/`rq_unlock_of`
    /// 统一承担）；lockdep 只记成功物理取（`sched::rq_try_acquire`）。
    ///
    /// # Safety
    /// 调用方契约同 [`Self::lock_acquire`]（屏蔽窗 + 不重入 + 窗内禁切换）。
    pub(crate) unsafe fn try_lock_acquire(&self) -> bool {
        self.lock.try_acquire()
    }

    /// 放本队列自旋锁（先清持有位后放——位与锁恒同窗，见 `sched::rq_unlock_of`）。
    pub(crate) fn lock_release(&self) {
        self.lock.release();
    }

    /// # Safety
    /// `rq` 指向存活、对齐的队列。调用者无需拥有该环；只访问原子字段。
    #[inline]
    pub(crate) unsafe fn peer_load(rq: *const Self) -> (usize, bool) {
        let len = unsafe { &*core::ptr::addr_of!((*rq).len) };
        let misfit = unsafe { &*core::ptr::addr_of!((*rq).misfit_count) };
        (len.load(Ordering::Relaxed), misfit.load(Ordering::Relaxed) != 0)
    }

    /// 环长（走查对账用；Relaxed 免锁读——c-2b slice 3 原子化，跨核读者
    /// （`place`/integrity）无撕裂，本核锁窗内读者值稳定）。
    pub fn len(&self) -> usize {
        self.len.load(Ordering::Relaxed)
    }

    /// 机会五③密度账本读：interactive(0x02) 在环数（消费面 = 偷取快照两
    /// load 之一）。Relaxed 免锁读同 [`Self::len`] 口径：跨核读者不撕裂，
    /// 本核锁窗内读者值稳定。
    pub fn int_count(&self) -> usize {
        self.int_count.load(Ordering::Relaxed)
    }

    /// 机会五③密度账本读：utility(0x03) 在环数。口径同 [`Self::int_count`]
    /// （命名消歧见字段注——与 utilization EWMA 族无涉）。
    pub fn util_count(&self) -> usize {
        self.util_count.load(Ordering::Relaxed)
    }

    /// Wave 2AE：本环当前带 `misfit_up` 标记的在环任务数。消费面 =
    /// `sched::on_irq_tick` 的忙态 misfit 拉取门（对核环失配候选 ≥ 1
    /// 且本核算力更高时，即使本核环深 ≥ 2 也主动拉取）。口径同
    /// [`Self::int_count`]（Relaxed 免锁读；本核锁窗内读者值稳定）。
    pub fn misfit_count(&self) -> usize {
        self.misfit_count.load(Ordering::Relaxed)
    }

    /// Wave 2AE：misfit 账本增量——三个写点共用（flag 翻转侧不持锁；
    /// `link_back`/`unlink` 在 RQ 锁窗内，持锁的可以是对核）。负向饱和到 0
    /// （账本漏账由 integrity 双边等式响亮捕获，不做静默回绕）。
    pub(crate) fn misfit_count_add(&self, delta: i32) {
        let mut old = self.misfit_count.load(Ordering::Relaxed);
        loop {
            let new = if delta >= 0 {
                old.saturating_add(delta as usize)
            } else {
                old.saturating_sub((-delta) as usize)
            };
            match self.misfit_count.compare_exchange_weak(
                old,
                new,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(v) => old = v,
            }
        }
    }

    /// Σvruntime 账本读（S2b+；消费面 = `crate::class::avg_vruntime`——
    /// pick_next/enqueue 的 avg 直除）。Relaxed 免锁读同 [`Self::len`]
    /// 口径：读者恒在锁窗内值稳定，原子性防未来免锁读者撕裂。
    pub(crate) fn vruntime_sum(&self) -> u64 {
        self.sum_vruntime.load(Ordering::Relaxed)
    }

    /// Σvruntime 账本增量入账（S2b+；唯一生产调用点 = `Fair::tick`——
    /// 在环任务 vruntime 前进 vdelta 时同额入账）。RMW（多写者——tick
    /// 免锁窗与对核锁窗 link/unlink 并发，见字段注；load+store 丢更新
    /// 实证即本相 bug）。
    pub(crate) fn vruntime_add(&self, v: u64) {
        self.sum_vruntime.fetch_add(v, Ordering::Relaxed);
    }

    /// 全环重算 Σvruntime 并回写账本（S2b+ 洗账面——**仅测试/诊断用**）：
    /// 在环上直改 `Task::vruntime` 的手搓场景（ktest 的 EEVDF 钉板）改后
    /// 调用，否则账本与真和漂移（`ring_check` 对账将 panic）。生产路径的
    /// vruntime 变更全经 link/unlink/tick 入账，无需 resync。返回重算和；
    /// 空环清零账本。调用契约同 [`Self::ring_check`]（环变更屏蔽窗内或
    /// 其串行等价）。
    pub fn resync_vruntime_sum(&self) -> u64 {
        let Some(h) = self.head.get() else {
            self.sum_vruntime.store(0, Ordering::Relaxed);
            return 0;
        };
        // SAFETY: 环走查同款不变式（§A136 形状：先访当前节点、后判回
        // head）；调用方契约保证走查期间无并发出/入环。W3-Q53 起走查
        // 累加单源 berry_ringface::ilist::run_resync（host 钉板——步
        // 数帽/先访后判/断链响亮）；物理臂 = Cell 链接字读（RqStore）。
        let (steps, sum) = unsafe {
            berry_ringface::ilist::run_resync(
                &mut RqStore,
                Some(h.as_ptr() as usize),
                |id| (*(id as *mut Task)).vruntime,
                RING_WALK_CAP,
            )
        };
        let _ = steps; //（帽执法已在 run_resync 内 assert——执行器语义）
        let s = sum.min(u64::MAX as u128) as u64;
        self.sum_vruntime.store(s, Ordering::Relaxed);
        s
    }

    /// 环完整性走查（复盘雷 2 残留诊断）：从 head 沿 `rq_next` 走一圈须回到
    /// head 且步数 ≤ `RING_WALK_CAP`。**只读、零分配**；返回步数——调用方
    ///（ktest / `on_irq_tick` 金丝雀分支）对账「步数 == [`len`](Self::len)」：
    /// 步数 < len = 有成员不在头可达圈上（孤儿段）；步数到帽 = 断链。
    /// 走查同时累加环上真 Σvruntime，与 [`Self::sum_vruntime`] 账本对账
    /// （S2b+ 执法面：增量账本漂移 = 当场响亮失败——走查本 O(n)，顺带
    /// 累加零复杂度增量）。调用契约：环变更屏蔽窗内或其串行等价（IRQ
    /// 上下文 / ktest 本地环）。
    pub fn ring_check(&self) -> usize {
        let Some(h) = self.head.get() else {
            assert_eq!(
                self.sum_vruntime.load(Ordering::Relaxed),
                0,
                "ring_check: empty ring but vruntime ledger non-zero"
            );
            return 0;
        };
        // SAFETY: 环上任务均调度器拥有（pick_next 扫描同款不变式）；调用方
        // 契约保证走查期间无并发出/入环。
        unsafe {
            let mut cur = h;
            let mut steps = 0;
            let mut vsum: u128 = 0;
            loop {
                steps += 1;
                // W3-Q12：步数帽执法判单源 berry_ringface::walk_step_cap
                // （host 钉板恰帽/超帽/退化帽面）。
                assert!(
                    berry_ringface::walk_step_cap(steps, RING_WALK_CAP),
                    "ring_check: ring walk exceeds cap (broken links?)"
                );
                vsum += (*cur.as_ptr()).vruntime as u128;
                let next = (*cur.as_ptr())
                    .rq_next
                    .get()
                    .expect("ring_check: on-ring node must have next");
                cur = next;
                if cur == h {
                    let ledger = self.sum_vruntime.load(Ordering::Relaxed) as u128;
                    assert!(
                        vsum == ledger,
                        "ring_check: vruntime ledger {} != walk sum {} (stale ledger? \
                         resync after direct Task::vruntime writes)",
                        ledger,
                        vsum
                    );
                    return steps;
                }
            }
        }
    }

    /// 队列是否为空。
    pub fn is_empty(&self) -> bool {
        self.head.get().is_none()
    }

    /// 真扫本环数 deadline 任务（S5-c 计数门对账面——消费点 =
    /// `sched::integrity_check` 金丝雀：本环真扫值不得高于 [`dl_on_ring`]
    /// 全局账本，**单边断言**）。单边的理由：多计恒合法（ktest 本地环 /
    /// on-ring 降带只增不减）；漏计是危险向（门跳过需要的解冻扫描）——
    /// 只有它须响亮失败。走查判据带位读**当下**值（同 `lazy_unthrottle_
    /// deadlines` 扫描面口径——对账的正是「门看到的账」vs「扫描看到的真」）。
    ///
    /// 调用契约同 [`Self::ring_check`]（本环 RQ 锁窗内或其串行等价——
    /// 走查期间无并发出/入环；账本读须同窗，见消费点注）。
    pub(crate) fn dl_on_ring_walk(&self) -> usize {
        let Some(h) = self.head.get() else {
            return 0;
        };
        // SAFETY: 环走查同款不变式（§A136：先访当前节点、后判回 head）；
        // 环上任务均调度器拥有（ring_check 扫描同款）。
        unsafe {
            let mut cur = h;
            let mut steps = 0;
            let mut n = 0;
            loop {
                steps += 1;
                // W3-Q12：同上单源（walk_step_cap）。
                assert!(
                    berry_ringface::walk_step_cap(steps, RING_WALK_CAP),
                    "dl_on_ring_walk: ring walk exceeds cap (broken links?)"
                );
                if crate::class::is_deadline(&*cur.as_ptr()) {
                    n += 1;
                }
                cur = (*cur.as_ptr())
                    .rq_next
                    .get()
                    .expect("dl_on_ring_walk: on-ring node must have next");
                if cur == h {
                    return n;
                }
            }
        }
    }

    /// 把 `task` 插到环尾（head 的前驱）——新任务排到最后被 pick。
    ///
    /// W3-Q53：接线律单源 `berry_ringface::ilist`（形状分流 + 写回集）；
    /// 本体只剩物理臂——`Cell` 链接字读写适配 + 账本五件（len/
    /// sum_vruntime/DL_ON_RING/机会五③密度两槽）随线增减。
    ///
    /// # Safety
    /// `task` 须当前不在任何 runqueue 上（`rq_prev`/`rq_next` 均为
    /// `None`），且在被摘下前地址保持稳定（调度器拥有其 `Box`）。
    pub(crate) unsafe fn link_back(&self, task: NonNull<Task>) {
        let t = task.as_ptr();
        // 入环执法断言（复盘雷 2 残留诊断）：对在环者再 link_back 是唯一能把
        // 环劈成「头可达活圈 + 孤儿段」的结构原语（覆盖写 prev/next 造子环，
        // 被劈出者 Ready 却永不被 pick——30s 长跑五任务静默失联的确诊机制）。
        // 契约此前只有文档零执法；断言把静默分裂变成当场、带位置的响亮失败。
        // 成本 = 两次 load + branch（IRQ 屏蔽热路径、零分配纪律不破）。
        // W3-Q53：判据单源 `ringface::ilist::linkable`（host 钉板四态全
        // 表——双 None 唯一可入环）。
        assert!(
            berry_ringface::ilist::linkable(&berry_ringface::ilist::NodeLinks::new(
                (*t).rq_prev.get().map(|p| p.as_ptr() as usize),
                (*t).rq_next.get().map(|p| p.as_ptr() as usize)
            )),
            "link_back: task already in-ring (ring-split hazard)"
        );
        // SAFETY: 调用方契约（不在环、地址稳定）；接线写回集单源执行器，
        // 物理臂 = Cell 链接字（见 RqStore 适配器注释）。违约（在环者）
        // 由执行器 panic 响亮失败——返回值恒 Some（新环头）。
        let new_head = berry_ringface::ilist::run_link(
            &mut RqStore,
            self.head.get().map(|h| h.as_ptr() as usize),
            task.as_ptr() as usize,
        );
        self.head.set(new_head.map(|id| {
            // SAFETY: 执行器写回的 id 均为本环在环者（调用方契约——环
            // 上任务均调度器拥有）。
            NonNull::new_unchecked(id as *mut Task)
        }));
        // 单写者（本队列 RQ 锁窗内）——load+store 免 fetch_add（ldadd 会破
        // 与 Cell 形的指令等价；全序由锁提供，原子性只为读不撕裂）。
        self.len.store(self.len.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
        // Σvruntime 入账（S2b+）：账入环时刻的终值——Fair::enqueue 的 avg
        // clamp 在 link 前完成，此处入账的即 clamp 后值（先 clamp 后入账）。
        // RMW（多写者——与免锁 tick 的 vruntime_add 并发；字段注），回绕
        // 界见字段注（工程不可达）。
        self.sum_vruntime.fetch_add((*t).vruntime, Ordering::Relaxed);
        // S5-c 计数门入账：link 时刻带位是 DL 则全局账本 +1。账点挂结构
        // 原语层的理由见 `DL_ON_RING` 字段注——block/steal 出环不经
        // `Fair::dequeue`，挂类层必漏账。真 RMW（全局账本双 RQ 锁窗
        // 多写者），与结构接线同锁窗（读者可见性同 `len` 的锁全序论证）。
        if crate::class::is_deadline(&*t) {
            DL_ON_RING.fetch_add(1, Ordering::Relaxed);
            self.dl_count
                .store(self.dl_count.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
        }
        // 机会五③密度账本入账：link 时刻 `intent_effective` 落两现役带槽
        // 即计（单源等价律见字段注——与偷取旧走查的 `band_of_task` match
        // 逐位等价）。单写者 load+store（本队列 RQ 锁窗内——同 len 纪律，
        // 非带任务两比较分支零访存）。在环改档（settle 借入/回落）经
        // `density_reclass` 重登——入/出账消歧由此保证：改档者的出账读
        // 摘线时刻档位，与期间 reclass 的减增恰配平。
        match (*t).intent_effective {
            crate::intent::INTENT_INTERACTIVE => {
                self.int_count
                    .store(self.int_count.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
            }
            crate::intent::INTENT_UTILITY => {
                self.util_count
                    .store(self.util_count.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
            }
            _ => {}
        }
        // Wave 2AE：misfit 账本入账——link 时刻带标记即计（运行期 flag
        // 翻转由 update_v2_signals / try_steal_one 清位侧的
        // sched::misfit_count_add 同步补账）。入队走原子加减：持本环锁的
        // 可以是对核，本核 tick 正锁外翻标记。
        if (*t).misfit_up.load(Ordering::Relaxed) {
            self.misfit_count_add(1);
        }
        self.rq_check("link_back", t);
    }

    /// 把 `task` 从环上摘下（任意位置）。若 `task == head`，游标前移到 `next`。
    /// 不在环上（`rq_prev==None`）则幂等返回。
    ///
    /// W3-Q53：摘链律单源 `berry_ringface::ilist::run_unlink`（形状分流
    /// 含两元环陷阱判据 + 写回集）；本体只剩物理臂 + 账本五件（同
    /// [`link_back`] 头注）。
    ///
    /// # Safety
    /// 同 [`link_back`]。
    /// 刀 15 抓手（`rq-check` 特性）：len/环一致性——走环数点（帽 4096 步防环断裂死循环）与
    /// `len` 计数比对，不一致打印现场（不断言：要看第一现场之后系统怎么演化）。
    #[cfg(feature = "rq-check")]
    fn rq_check(&self, site: &str, t: *mut Task) {
        let mut walked = 0usize;
        let mut cur = self.head.get();
        let start = cur.map(|n| n.as_ptr() as usize);
        while let Some(n) = cur {
            walked += 1;
            if walked > 4096 {
                break;
            }
            let p = n.as_ptr();
            // SAFETY: 走环只读链接字段；调用方持 rq 锁（link_back/unlink 内）。
            cur = unsafe { (*p).rq_next.get() };
            if cur.map(|c| c.as_ptr() as usize) == start {
                break;
            }
        }
        let len = self.len.load(Ordering::Relaxed);
        if walked != len {
            let name: &[u8] = unsafe { (*t).name };
            hal::uart_puts(b"RQ-DESYNC site=");
            hal::uart_puts(site.as_bytes());
            hal::uart_puts(b" len=");
            hal::uart_put_dec(len as u64);
            hal::uart_puts(b" walked=");
            hal::uart_put_dec(walked as u64);
            hal::uart_puts(b" head=");
            hal::uart_put_dec(self.head.get().map_or(0, |h| h.as_ptr() as usize) as u64);
            hal::uart_puts(b" task=");
            hal::uart_puts(name);
            hal::uart_puts(b" tprev=");
            hal::uart_put_dec(unsafe { (*t).rq_prev.get().map_or(0, |p| p.as_ptr() as usize) } as u64);
            hal::uart_puts(b" tnext=");
            hal::uart_put_dec(unsafe { (*t).rq_next.get().map_or(0, |p| p.as_ptr() as usize) } as u64);
            hal::uart_puts(b"
");
        }
    }
    #[cfg(not(feature = "rq-check"))]
    #[inline]
    fn rq_check(&self, _site: &str, _t: *mut Task) {}
    pub(crate) unsafe fn unlink(&self, task: NonNull<Task>) {
        let t = task.as_ptr();
        // 幂等早退（不在环上）：先记在环与否——run_unlink 内形状分流同判。
        let on_ring = (*t).rq_prev.get().is_some();
        // SAFETY: 调用方契约同 link_back（环上任务均调度器拥有、地址
        // 稳定）；摘链写回集单源执行器，物理臂 = Cell 链接字。
        let new_head = berry_ringface::ilist::run_unlink(
            &mut RqStore,
            self.head.get().map(|h| h.as_ptr() as usize),
            task.as_ptr() as usize,
        );
        if !on_ring {
            return; // 零写回零出账（幂等早退——同旧形）
        }
        self.head.set(new_head.map(|id| {
            // SAFETY: 执行器写回 id = 本环节点（调用方契约）。
            NonNull::new_unchecked(id as *mut Task)
        }));
        // 同 link_back：len 单写者 load+store（RQ 锁窗内——len 的写点全在
        // 锁窗，单写者前提成立）。Σvruntime 出账 = 摘线时刻该任务的
        // vruntime（与入账/后续 tick 入账同额反向）；RMW（多写者——与
        // 免锁 tick 的 vruntime_add 并发；字段注）。幂等早退分支（不在环）
        // 不触此处——无重复出账。漂移域下溢回绕仍被 ring_check 对账响亮
        // 捕获（等式比较对回绕值恒假；回绕界见字段注）。
        self.len.store(self.len.load(Ordering::Relaxed) - 1, Ordering::Relaxed);
        let vr = (*t).vruntime;
        self.sum_vruntime.fetch_sub(vr, Ordering::Relaxed);
        // S5-c 计数门出账：判据读**摘线时刻**带位（与入账的 link 时刻带位
        // 在生产恒同——带位在环上不变，见 `DL_ON_RING` 字段注）。漂移两向
        // 均落安全侧：ktest 降带后摘线 → 漏减 = 账本偏高 = 多扫；理论上
        // （生产不存在）升带后摘线 → 无配对减 = u32 回绕到巨值 = 门常开。
        // 幂等早退分支（不在环——函数头 `else { return; }`）不触此处，无
        // 重复出账；steal 的「对核 unlink + 本核 link_back」两腿同额反向，
        // 全局账本净零。
        if crate::class::is_deadline(&*t) {
            DL_ON_RING.fetch_sub(1, Ordering::Relaxed);
            self.dl_count.store(
                self.dl_count.load(Ordering::Relaxed).saturating_sub(1),
                Ordering::Relaxed,
            );
        }
        // 机会五③密度账本出账：判据读**摘线时刻** `intent_effective`（当下
        // 判据——与 DL 的「link 时刻带位==摘线时刻带位」假设不同：密度轴
        // 在环改档存在，入/出账消歧由 `density_reclass` 重登保证——改档者
        // 出账读改后档位，与 reclass 的减增恰配平）。单写者 load+store
        //（本队列 RQ 锁窗内——同 len 纪律）；幂等早退分支（不在环——函数
        // 头）不触此处，无重复出账；steal 的「对核 unlink+本核 link_back」
        // 两腿各按档位在两队列账本内同额转移。漂移域下溢回绕仍被
        // integrity 双边等式响亮捕获（等式比较对回绕值恒假）。
        match (*t).intent_effective {
            crate::intent::INTENT_INTERACTIVE => {
                self.int_count
                    .store(self.int_count.load(Ordering::Relaxed) - 1, Ordering::Relaxed);
            }
            crate::intent::INTENT_UTILITY => {
                self.util_count
                    .store(self.util_count.load(Ordering::Relaxed) - 1, Ordering::Relaxed);
            }
            _ => {}
        }
        // Wave 2AE：misfit 账本出账——摘线时刻带标记即减（flag 清位侧
        // 已减过时此处读 false 不再减；steal 清位先减后摘线 likewise
        // 不双计）。摘环同样走原子加减，理由同入账。
        if (*t).misfit_up.load(Ordering::Relaxed) {
            self.misfit_count_add(-1);
        }
        self.rq_check("unlink", t);
    }

    /// 机会五③（2026-11-19）带档重登：在环任务 intent 结算改档时两计数槽
    /// 转移——`from` 槽减、`to` 槽增（仅 0x02/0x03 有槽，其余档位 no-op，
    /// 槽选择常量与 link/unlink 同源）。**调用方须持本队列 RQ 锁**（单写者
    /// 纪律——同 `len` 写点面）；前置 = `from`/`to` 为同一任务改档前后带档
    /// 且 TCB 档位写（settle 的 `write_back`）与本调用**同锁窗**——窗外
    /// write_back 则 integrity 同窗双读见「新带任务旧账」假火。生产唯一
    /// 调用者 = `sched::intent_settle_current_ext` 锁包臂（带变才调）。
    pub(crate) fn density_reclass(&self, from: u8, to: u8) {
        match from {
            crate::intent::INTENT_INTERACTIVE => {
                self.int_count
                    .store(self.int_count.load(Ordering::Relaxed) - 1, Ordering::Relaxed);
            }
            crate::intent::INTENT_UTILITY => {
                self.util_count
                    .store(self.util_count.load(Ordering::Relaxed) - 1, Ordering::Relaxed);
            }
            _ => {}
        }
        match to {
            crate::intent::INTENT_INTERACTIVE => {
                self.int_count
                    .store(self.int_count.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
            }
            crate::intent::INTENT_UTILITY => {
                self.util_count
                    .store(self.util_count.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
            }
            _ => {}
        }
    }

    /// 机会五③（2026-11-19）密度走查真值：真扫本环数两现役带在环数（判据
    /// 读**当下** `intent_effective`——对账的正是「账本入账口径」vs「扫描
    /// 看到的真」，同 `dl_on_ring_walk` 口径）。消费面 =
    /// `sched::integrity_check` 金丝雀双边等式对账 + [`Self::resync_density`]
    /// 重数。走查判据与账本入账判据同源（单源等价律见字段注）。
    ///
    /// 调用契约同 [`Self::dl_on_ring_walk`]（本环 RQ 锁窗内或其串行等价——
    /// 走查期间无并发出/入环）。
    pub(crate) fn dens_on_ring_walk(&self) -> (usize, usize) {
        let Some(h) = self.head.get() else {
            return (0, 0);
        };
        // SAFETY: 环走查同款不变式（§A136：先访当前节点、后判回 head）；
        // 环上任务均调度器拥有（ring_check 扫描同款）。
        unsafe {
            let mut cur = h;
            let mut steps = 0;
            let (mut ni, mut nu) = (0usize, 0usize);
            loop {
                steps += 1;
                // W3-Q12：同上单源（walk_step_cap）。
                assert!(
                    berry_ringface::walk_step_cap(steps, RING_WALK_CAP),
                    "dens_on_ring_walk: ring walk exceeds cap (broken links?)"
                );
                match (*cur.as_ptr()).intent_effective {
                    crate::intent::INTENT_INTERACTIVE => ni += 1,
                    crate::intent::INTENT_UTILITY => nu += 1,
                    _ => {}
                }
                cur = (*cur.as_ptr())
                    .rq_next
                    .get()
                    .expect("dens_on_ring_walk: on-ring node must have next");
                if cur == h {
                    return (ni, nu);
                }
            }
        }
    }

    /// 机会五③（2026-11-19）全环重数两带在环数并回写账本（洗账面——
    /// **仅测试/诊断用**，照 [`Self::resync_vruntime_sum`] 纪律）：在环上
    /// 直改 `Task::intent_effective` 的手搓场景（ktest）改后调用，否则账本
    /// 与走查真值漂移（`integrity_check` 双边等式对账将 panic）。生产路径
    /// 的 intent 变更全经 link/unlink/`density_reclass` 入账，无需 resync
    /// （现存零回填点，义务纯前瞻）。返回重数值；空环清零两账本。调用
    /// 契约同 [`Self::ring_check`]（环变更屏蔽窗内或其串行等价）。
    pub fn resync_density(&self) -> (usize, usize) {
        let (ni, nu) = self.dens_on_ring_walk();
        self.int_count.store(ni, Ordering::Relaxed);
        self.util_count.store(nu, Ordering::Relaxed);
        (ni, nu)
    }

    /// Wave 2AE：本环带 `misfit_up` 标记的在环任务数走查真值（integrity
    /// 双边等式对账 + 洗账面重数）。调用契约同
    /// [`Self::dens_on_ring_walk`]（本环 RQ 锁窗内或其串行等价）。
    pub(crate) fn misfit_on_ring_walk(&self) -> usize {
        let Some(h) = self.head.get() else {
            return 0;
        };
        // SAFETY: 环走查同款不变式（§A136：先访当前节点、后判回 head）；
        // 环上任务均调度器拥有（ring_check 扫描同款）。
        unsafe {
            let mut cur = h;
            let mut steps = 0;
            let mut n = 0usize;
            loop {
                steps += 1;
                assert!(
                    berry_ringface::walk_step_cap(steps, RING_WALK_CAP),
                    "misfit_on_ring_walk: ring walk exceeds cap (broken links?)"
                );
                if (*cur.as_ptr()).misfit_up.load(Ordering::Relaxed) {
                    n += 1;
                }
                cur = (*cur.as_ptr())
                    .rq_next
                    .get()
                    .expect("misfit_on_ring_walk: on-ring node must have next");
                if cur == h {
                    return n;
                }
            }
        }
    }

    /// Wave 2AE：全环重数 misfit 在环任务数并回写账本（洗账面——仅测试/
    /// 诊断用；生产路径的 flag 翻转全经 `sched::misfit_count_add` 入账）。
    /// 调用契约同 [`Self::ring_check`]。
    pub fn resync_misfit(&self) -> usize {
        let n = self.misfit_on_ring_walk();
        self.misfit_count.store(n, Ordering::Relaxed);
        n
    }

    /// 本环当前在环 deadline 任务数（免锁 Relaxed 读）。
    #[inline]
    pub(crate) fn dl_count(&self) -> usize {
        self.dl_count.load(Ordering::Relaxed)
    }

    /// O(1) 免锁判定本环是否存在至少一个等待中的 Fair 任务（`len > dl_count`）。
    #[inline]
    pub(crate) fn has_fair_waiting(&self) -> bool {
        self.len.load(Ordering::Relaxed) > self.dl_count()
    }

    /// Scheduler v2.1：推进本核 5% Fair 防饥饿 `DlServer`（默认 50ms / 1000ms CBS）。
    ///
    /// - `fair_waiting == false`：停止服务器（保留当前周期账本以防快速启停绕过 CBS 上限），返回 `false`；
    /// - `fair_waiting == true`：按 CBS 规则启动或到期补给，在 `Active` 态下扣减 `delta_ns`；
    ///   返回本拍推进后服务器是否处于 `Active` 态（可抢占服务 Fair 任务）。
    ///
    /// 零分配、零锁、无 `RefCell` panic 风险（IRQ 屏蔽窗本核单流安全）。
    pub fn dl_server_tick(&self, fair_waiting: bool, delta_ns: u64, now_ns: u64) -> bool {
        let mut srv = self.dl_server.get();
        if !fair_waiting {
            if !srv.is_stopped() {
                srv.stop();
                self.dl_server.set(srv);
            }
            return false;
        }
        if srv.is_stopped() {
            srv.start(now_ns);
        } else if srv.is_throttled() {
            srv.replenish_if_due(now_ns);
        }
        if srv.is_active() {
            if delta_ns > 0 {
                let _ = srv.account_runtime(delta_ns, now_ns);
            } else {
                srv.start(now_ns);
            }
        }
        let active = srv.is_active();
        self.dl_server.set(srv);
        active
    }

    /// Scheduler v2.1：查询本核 `DlServer` 当前是否处于 `Active` 态。
    #[inline]
    pub fn dl_server_active(&self) -> bool {
        self.dl_server.get().is_active()
    }

    /// Scheduler v2.1：使用本核 TEO/Menu 混合空闲预测器选出满足延迟约束与驻留回本条件的
    /// 最深 ARM64 C-State（`0..4`），返回选中的状态索引（跨核观测槽由 `sched::CPU_LAST_CSTATE`
    /// 独立纯原子数组维护，避免跨核借用含 `Cell` 的 `Runqueue`）。
    #[inline]
    pub fn select_idle_cstate(&self, next_timer_ns: u64, lat_constraint_ns: u64) -> usize {
        let gov = self.teo_idle.get();
        // per-cluster 空闲表：按本核取簇表（簇外落全局——零漂移）。
        gov.select_cstate(active_cstates_for(hal::smp::cpu_id()), next_timer_ns, lat_constraint_ns)
    }

    /// Scheduler v2.1：空闲唤醒后向本核 TEO/Menu 预测器回喂实测睡眠时长与唤醒来源，
    /// 更新 4 桶指数衰减拦截计数与 8 槽最近实测睡眠环。
    #[inline]
    pub fn record_idle_wake(&self, measured_ns: u64, expected_ns: u64, non_timer_irq: bool) {
        let mut gov = self.teo_idle.get();
        gov.record_wake(
            active_cstates_for(hal::smp::cpu_id()),
            measured_ns,
            expected_ns,
            non_timer_irq,
        );
        self.teo_idle.set(gov);
    }

    /// Scheduler v2.1：副核 `park_recheck` 退回 `wfi()` 前暂存本轮停泊入睡锚点。
    #[inline]
    pub(crate) fn park_idle_begin(
        &self,
        start_vct: u64,
        deadline_vct: Option<u64>,
        expected_ns: u64,
    ) {
        self.park_idle_start_vct.set(start_vct.max(1));
        self.park_idle_deadline_vct
            .set(deadline_vct.unwrap_or(u64::MAX));
        self.park_idle_expected_ns.set(expected_ns);
    }

    /// Scheduler v2.1：副核 `park_recheck` 醒来入场时消费入睡锚点，返回
    /// `(measured_vct_ticks, expected_ns, non_timer_irq)`。
    #[inline]
    pub(crate) fn park_idle_end(&self, wake_vct: u64) -> Option<(u64, u64, bool)> {
        let start = self.park_idle_start_vct.get();
        if start == 0 {
            return None;
        }
        self.park_idle_start_vct.set(0);
        let dl = self.park_idle_deadline_vct.get();
        let expected_ns = self.park_idle_expected_ns.get();
        let non_timer_irq = dl == u64::MAX || wake_vct < dl;
        Some((wake_vct.saturating_sub(start), expected_ns, non_timer_irq))
    }

    /// 环游标（4-3a：`RoundRobin::pick_next` 环形扫描的起点）。crate 内策略
    /// 实现细节——环形链表的遍历原语，不承载调度语义。
    /// （旧 `rotate()` =「取 head + 游标前移」的纯 FIFO 出选原语，4-3a 起
    /// pick 按 `prio_effective` 环形扫描取代之——语义拆为 `head()` +
    /// `advance_past()` 两半，见 `class.rs`。）
    pub(crate) fn head(&self) -> Option<NonNull<Task>> {
        self.head.get()
    }

    /// 把游标前移到 `node` 的后继（4-3a：pick 选中 `node` 后调用——环形扫描
    /// 出选可不命中 head；对 head 调用即旧 `rotate` 的游标前移，语义不变）。
    /// 选中者留在环上（runnable 常驻环），仅游标移动。
    ///
    /// # Safety
    /// `node` 须当前在本环上（环上节点必有 next）。
    pub(crate) unsafe fn advance_past(&self, node: NonNull<Task>) {
        // SAFETY: 调用方契约（在环节点）；环非空必有 next。W3-Q12 起游标
        // 前移律单源 berry_ringface::advance_past（host 钉板：常形前移/
        // 单元素环自指/断链 None 三面）——NonNull 直传（泛型 T），零投影。
        let next = (*node.as_ptr()).rq_next.get().expect("环上节点必有 next");
        let next = berry_ringface::advance_past(node, Some(next)).expect("环上节点必有 next");
        self.head.set(Some(next)); // 单元素环时 next==node，游标不变（保持指向它）
    }

    // 过滤版只读探峰（S-2b；S-3b 改形）——W3-Q93（04 机会一② 双圈合一）
    // 退役：唯一生产消费点 try_preempt 改走 `Fair::pick_next_if_above`
    // 单圈（解冻 → 扫描 → 带门 → 出选；带门 = `ScanAcc::best_eff > v`
    // 单源——本函数谓词的累加器内形，ringface host 钉板
    // `best_eff_above_gate_matches_reference` 参考实现即本函数纯值域形，
    // 3000 例对拍在册）。幻影出选防线语义在 pick_next_if_above 带门
    // 延续（门假不消耗 head 槽位）。
}

/// W3-Q53：`RingStore` 的 sched 物理臂适配器——id 域即 `*mut Task` 地址
/// 值，`load_*`/`store_*` 包 `Cell<Option<NonNull<Task>>>` 链接字的
/// 读写（`run_link`/`run_unlink` 单源执行器的消费面）。零字段（链接
/// 字均在节点自身——与队列无涉）。
///
/// # Safety 契约（由 `link_back`/`unlink` 的调用方契约承载）
/// 传入的 id 均为本队列在环任务的地址（调度器拥有其 `Box`、地址稳定
/// 至摘下）——store 写裸指针字段即原手写接线段的机械重放。
struct RqStore;

impl RingStore for RqStore {
    fn load_prev(&mut self, id: usize) -> Option<usize> {
        // SAFETY: id = 调用方契约内的在环任务地址（见结构注）。
        unsafe {
            (*(id as *mut Task))
                .rq_prev
                .get()
                .map(|p| p.as_ptr() as usize)
        }
    }
    fn load_next(&mut self, id: usize) -> Option<usize> {
        // SAFETY: 同上。
        unsafe {
            (*(id as *mut Task))
                .rq_next
                .get()
                .map(|p| p.as_ptr() as usize)
        }
    }
    fn store_prev(&mut self, id: usize, v: Option<usize>) {
        // SAFETY: 同上；写回集由单源执行器决定（本适配器零判定）。
        unsafe {
            (*(id as *mut Task)).rq_prev.set(v.map(|p| {
                // SAFETY: 执行器写回的 id 均为在环任务地址（非空）。
                NonNull::new_unchecked(p as *mut Task)
            }))
        }
    }
    fn store_next(&mut self, id: usize, v: Option<usize>) {
        // SAFETY: 同 store_prev。
        unsafe {
            (*(id as *mut Task)).rq_next.set(v.map(|p| {
                // SAFETY: 同上。
                NonNull::new_unchecked(p as *mut Task)
            }))
        }
    }
}

/// CPU 拓扑（capacity 表占位）。G0 单核：一个条目。多核（G2+）由 HAL 填表，
/// 核心逻辑架构无关（`调度器设计.md` §3.1 的 capacity(0..1023) 抽象 v3 落地）。
/// S-3b（子案 §9.6 步 b-1）真化：`capacity` 定长数组由
/// `sched::init` 从 HAL `cpu_capacity()` 填——QEMU virt 同核 1024/1024 占位，
/// 真差异容量（大小核）= EAS 面 v2+。Wave 2BF 起槽宽 =
/// `berry_balface::PERCPU_SLOTS`（32），现役双核直索引零漂移。
#[derive(Clone, Copy)]
pub struct Topo {
    /// CPU 数。G0 = 1。
    pub nr_cpus: u32,
    /// 每核算力（0..=1023 同构尺度，Linux `scale_capacity` 口径）。索引 = 核号；
    /// 超出在册核数的槽位恒 0（单核形态只 [0] 有效）。
    pub capacity: [u32; berry_balface::PERCPU_SLOTS],
    /// **CP-19 llc_mask（Wave 2CS）**：每核的「同末级缓存域」位图
    ///（`llc_mask[cpu]` 的 bit i = CPU i 与该核共享 LLC）。
    ///
    /// v1 数据源 = EM 域 `cpu_mask`（性能域与 LLC 在现役 QEMU/单簇形
    /// 逐位重合；真机 DT/CLIDR 解析后由 boot 换真源——字段与填充链
    /// 先立，消费面随后接线）。未填槽恒 0。
    pub llc_mask: [u32; berry_balface::PERCPU_SLOTS],
    /// **CP-19 reserved 位（Wave 2CS）**：管家核位图（bit i = CPU i 保留
    /// 给 housekeeping / advisor；LB/偷取/放置须绕行）。
    ///
    /// v1 恒 0（未配置——bootparams `reserved_cpu` 键归后续刀）。
    pub reserved_mask: u32,
}

impl Topo {
    /// 单核拓扑（G0/G1）。
    pub const fn single() -> Self {
        Topo {
            nr_cpus: 1,
            capacity: [0; berry_balface::PERCPU_SLOTS],
            llc_mask: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                       0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            reserved_mask: 0,
        }
    }

    /// **CP-19 reserved 位（Wave 2CW）**：把 `cpu` 标为管家核
    ///（`reserved_mask` 置位；域外静默零动作——bootparams 域执法在 bpface）。
    #[inline]
    pub fn set_reserved_cpu(&mut self, cpu: u32) {
        if cpu < 32 {
            self.reserved_mask |= 1u32 << cpu;
        }
    }

    /// 清空保留核位图（ktest 收口 / 缺省态）。
    #[inline]
    pub fn clear_reserved(&mut self) {
        self.reserved_mask = 0;
    }

    /// 保留核位图读出口（bit i = CPU i 保留）。
    #[inline]
    pub const fn reserved_mask(&self) -> u32 {
        self.reserved_mask
    }
}

impl Default for Topo {
    fn default() -> Self {
        Self::single()
    }
}
