//! S-2 E0（BKL 纪元）：KERN_LOCK / PRINT_LOCK —— 自旋锁对（现为公平 FIFO 票号锁）。
//! 设计单一事实源 = `docs/SMP-S2实施设计草案-v1.0.md` §2.1/§2.2。
//!
//! - **公平 FIFO 票号锁**（#62 Lock-Model Wave 1 起取代 TTAS；原语单源
//!   `berry_lkface::TicketLock`，下方 re-export 为 [`TicketSpinLock`]）：取锁
//!   `fetch_add` 领票、只读轮询 `serving` 直到叫号，放锁推进 `serving`。等票期间
//!   不碰共享行（TAS 的 LL/SC 失败重试风暴、TCG 原子慢路径都绕开），后来者不插队。
//!   **wfe 否决**不变：TCG `wfe` = 立即返回的 hint（S-1 实测副核忙转拖主核 ~40%
//!   吞吐——雷册 §A99），纯自旋；长自旋 = 违约信号（草案 §6 R1 观测面）。
//! - **屏障**：等票读 `serving` 用 `Acquire`、放锁写 `serving` 用 `Release`（映射
//!   LDAXR/STLXR），临界区与锁外访问的序由序语义保证——不手写 dmb（重复发明）；dsb
//!   唯一保留场景 = S-1 门铃序（smp.rs），本锁不经邮箱传递。cortex-a72 无 LSE
//!   （ARMv8.0——outline-atomics 先例）→ `fetch_add` / `compare_exchange` 走 LL/SC
//!   循环，正确。
//! - **const-init**：`static` + 常量初值，无 init 调用——boot 最早路径（含
//!   ktest/bench 窗）即可用；单核非竞争路径 = 每次 SVC 一对原子操作纯开销。
//! - **PRINT_LOCK**：独立实例，粒度 = 整条消息（多段 uart 拼行原子）；嵌套单向
//!   KERN→PRINT（持 PRINT_LOCK 者禁取任何锁）；**panic bypass**——panic 路径
//!   直写 UART 绕锁（停机面前锁无意义，也免 panic-in-lock 递归死锁）。
//! - **irqsave 纪律（G43，G3-1c-1 console 写域解蔽改版）**：任务态经
//!   [`with_print_lock`] 取锁 = **preempt 计数包络**（enter 槽 +1 / exit 槽
//!   配平+检查点——槽反转接线，HAL 不知 scheduler 之名）：持 PRINT_LOCK 期
//!   IRQ 不再定向屏蔽（调用方入口本在屏蔽窗则维持原样——包络不触 DAIF），
//!   本核 tick/SGI 仍可入但抢占支按 preempt_count 闭门不切（sched 侧门）；
//!   同核硬死锁的旧解（irqsave）由新解（禁切）承接——tick 的 switches=
//!   金丝雀行要同一把锁，持锁被切走 = 持锁者对自旋于己核 IRQ 语境不可让，
//!   两种包络同效。sched 侧槽对（`print_lock`/`print_unlock`）与 arch 侧裸
//!   `print_lock` **不带**包络——IRQ 语境裸调用面两处（on_irq_tick 金丝雀行 /
//!   trap 未知 IRQ 诊断臂），**门纪律（§A114 追记二，m5 立法）**：IRQ 语境裸取
//!   PRINT_LOCK 前必先过 preempt_count 门——count>0 = 被打断者可能在窗内，
//!   让位不取（同核自旋等不可运行者 = 自死锁）。tick 金丝雀行天然在门后
//!   （抢占支 go 分支闭门早退），trap 诊断臂自带同款门（errata m1）。

use core::cell::UnsafeCell;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// 内核各子系统（`KERN_LOCK`、`PRINT_LOCK`、[`IrqSpinLock`] 及 `aspace` / `mm` / `vmar` /
/// `cprng` 的锁）共用的取锁原语：64B 缓存行独占的公平 FIFO 票号自旋锁（#62
/// Lock-Model Wave 1/2 起替代各处手写非公平 TTAS `AtomicBool` 循环）。
///
/// 单源 = [`berry_lkface::TicketLock`]——宿主可测（互斥、入锁次序 = 票号次序、
/// `try_acquire` 语义、`u32` 票号回绕都有钉板）；此处 re-export 维持
/// `kern_lock::TicketSpinLock` 路径零改动，尺寸与对齐的编译期断言随收。
/// sched 侧 `spin.rs` 按零依赖纪律留着同算法副本，由 lkface 的对拍测试守漂移。
///
/// **调用方纪律**（原语不触 `DAIF`、不挂 lockdep、不可重入）：
/// - 取与放都在 IRQ 屏蔽窗内，或改用自动保恢 `DAIF` + lockdep 执法的 [`IrqSpinLock`]；
/// - **等票也算取锁**：票号锁下等锁者手里已有一张排了队的票，同核 IRQ 处理程序对同一
///   把锁做阻塞取锁会排在那张停摆的票后面——同核硬死锁（TTAS 下处理程序可以插到
///   被打断的等锁者前面，没有这一条）。IRQ / tick 语境只能用 `try_acquire`。
pub use berry_lkface::TicketLock as TicketSpinLock;

/// 内核入口大锁：一切 syscall 主体 / IRQ tick 主体 / EL0 fault kill 链的临界区
/// 边界（E0 话术：**内核串行 + 用户并行**——S-3 才可说内核并发）。持锁者
/// **永不睡眠**——睡眠点先放锁（sched 侧按 Task 位舞蹈，草案 §2.3）。
/// #62 Lock-Model Wave 1 升级为 64B 缓存行对齐的公平 FIFO [`TicketSpinLock`]。
static KERN_LOCK: TicketSpinLock = TicketSpinLock::new();
/// KERN_LOCK 争用计数（S-3c c-2c 前置微刀）：kern_acquire 首检发现
/// `ticket != serving` 时 +1（按趟计非按轮计——轮数计数有观察者效应；快路径零
/// 新指令）。消费面 = on_irq_tick switches= 金丝雀行尾 ` kl=<n>`（C20 KL 收缩
/// 前后对照观测，非门禁）。Relaxed：纯计数无序语义。
static KL_CONTENDED_CAS: AtomicU64 = AtomicU64::new(0);
/// KERN_LOCK 持有者镜像（3-1b recompute TABLE 子窗位感知判据）：0 = 无人
/// 持，n+1 = 核 n 持。**为什么任务位不够**：ktest/boot 窗 CURRENT=null 位
/// 记账不存在，但 SVC 主体 HAL 直取 KL 的物理持有态与位无关
/// （sys_handle_close 直调 recompute 的重入面）——判据必须问锁本身。
/// 维护序：acquire 领票入主即置；release **先清再放**（先放后清 = 别核
/// 立刻 acquire 置新值、被本核迟到的清写覆盖 = 记账丢失；先清 = 窗口期
/// 「holder=0 而 LOCK 已占」只对本核可见，本核此刻不会再读）。kl_held
/// 读点恒在 IRQ 屏蔽窗（recompute 发射点全在锁窗/屏蔽窗）⇒ 无撕裂窗口。
static KL_HELD: AtomicUsize = AtomicUsize::new(0);
// 探针族退役刀（2026-11-19）：S-6 ③b 诊断账面随 spin_bark 全族退役——
// KL_HELD_SINCE（持锁起算 cntvct）/ NAME_HOOK + KL_HELD_TAG_PTR/LEN（持者
// 点名镜像）/ set_kl_name_hook 安装面 / lock_bark + BARK_LAST/BARK_CNT
// （自旋看门狗）及 kern_acquire/print_lock 两处 bark 环全撤（「spin!」行
// 宿主零消费者）；kl_diag_gate 门控维护块同撤。**必保面**：KL_HELD
// （kl_held 退化判据依赖）+ KL_CONTENDED_CAS→kl_contention（switches= 行
// 尾 kl= 字段的活消费者——bcts-parkprobe 正则词法依赖）。

/// 打印互斥锁（整条消息粒度；64B 缓存行对齐公平 FIFO [`TicketSpinLock`]）。
static PRINT_LOCK: TicketSpinLock = TicketSpinLock::new();

/// KERN_LOCK 取锁（公平 FIFO Ticket）。首检 `ticket != serving` 时记账
/// `KL_CONTENDED_CAS`（`kl=` 字段活消费者）；入主后维护 `KL_HELD` 持有者镜像
/// （`kl_held` 退化判据依赖）。
#[inline]
pub fn kern_acquire() {
    // 雷 2 纪律执法（debug 面）：解蔽态取 KL = 取锁后可被本核 tick 打断、持锁者被
    // 切走的同核死锁前形（见 [`klock_enter`] 次序铁则）；现役取点的入口全在
    // 屏蔽态（异常入口硬件屏蔽 / `disable_irq` 先行 / `TableIrqSaveGuard` 先屏蔽）。
    debug_assert!(
        !irq_enabled(),
        "kern_acquire: IRQ 解蔽态取 KL（雷 2——disable_irq 必须先于一切取锁）"
    );
    // G3-3 lockdep：物理取点记账（feature 关 = 编译消除；类 = TABLE——七类
    // 全序位 4，KL 类内末取立法）。
    #[cfg(feature = "lockdep")]
    crate::lockdep::acquire(crate::lockdep::CLASS_TABLE);
    // 原子操作序列与内联写法逐条相同：领票（fetch_add）→ 首检 serving → 记账 → 等票。
    let (ticket, contended) = KERN_LOCK.take_ticket();
    if contended {
        KL_CONTENDED_CAS.fetch_add(1, Ordering::Relaxed);
        KERN_LOCK.wait_ticket(ticket);
    }
    KL_HELD.store(crate::smp::cpu_id() + 1, Ordering::Relaxed);
}

/// 读 KERN_LOCK 争用计数（S-3c c-2c 观测面；非门禁——§4 :101 同款裁决）。
pub fn kl_contention() -> u64 {
    KL_CONTENDED_CAS.load(Ordering::Relaxed)
}

/// **本核**是否已持 KERN_LOCK（3-1b recompute TABLE 子窗位感知退化判据）：
/// 已持 → 子窗跳物理取放（防同核重入自旋死锁——合法重入面 = SVC TABLE
/// 类主体内经 close/block 发射 PI 重推）。未持核调 kern_acquire = 正常
/// 跨核互斥自旋（持有者终放，非死锁）。
pub fn kl_held() -> bool {
    KL_HELD.load(Ordering::Relaxed) == crate::smp::cpu_id() + 1
}

/// KERN_LOCK 放锁。
#[inline]
pub fn kern_release() {
    #[cfg(feature = "lockdep")]
    crate::lockdep::release(crate::lockdep::CLASS_TABLE);
    KL_HELD.store(0, Ordering::Relaxed); // 先清镜像再放锁（见 KL_HELD 注）
    KERN_LOCK.release();
}

// ---- SVC 派发包络（草案 3.1-1）：取锁 + 置当前任务持锁义务位 ----
// S-3c c-2c slice 2b 起按类分档（入口位集预取 + 内层窗按位退化）。

/// SVC 入口锁类位集（S-3c c-2c slice 2b）：位值镜像 sched `task.rs` 的
/// HELD_*（bit1=SQ 0x02 / bit2=RQ0 0x04 / bit3=RQ1 0x08 / bit4=REAPQ 0x10 /
/// bit5=TABLE 0x20）；跨 crate 位对齐由 kernel main 编译期断言执法。
/// 分类审计（34 号修正版落类表）= `docs/SMP-S3实施设计草案-v1.0.md`；NONE 类
/// 号**完全不取任何锁**（默认槽/越界号 + W3-Q100 后继审计白名单实装号
/// 0x61/0x40/0x87）。实装号落 NONE 的前置 = §A115 四问 PT 锁后继审计
/// （copy 链 §A113 读者义务由 per-AS PT 锁同窗接管〔S-4 4-2〕且 KL 无剩
/// 余义务——svcface `NONE_DOWNGRADED_NRS` 白名单钉板执法）；未经复审的
/// copy_out/copy_in 链或共享面号仍禁落 NONE。
/// W3-Q67 起位集常量单源在 `berry_svcface`（host 可测纯面 crate——类位集
/// 对 HELD_* 组装律/注册表/NONE 后继审计律钉板）；此处 re-export 维持
/// 既有引用路径零改动（kernel install()/trap.rs/main 断言面）。
pub use berry_svcface::{
    SVC_CLASS_ALL, SVC_CLASS_NONE, SVC_CLASS_RQ_TABLE, SVC_CLASS_SQ_RQ,
    SVC_CLASS_SQ_RQ_TABLE, SVC_CLASS_TABLE,
};

/// 结构锁窗出口与退出钩子入口的清账律（同在 `berry_svcface`，W3-Q67 同款
/// 单源）：[`svc_exit_clean`]、[`svc_hook_clean`] 只看锁位，
/// [`HELD_STATE_BITS`]（冻结、限流两位状态位）不计。消费点 = sched
/// `svc_window` 出口的诊断行与调试断言、退出链进钩子之前的断言；ktest
/// SVWX-K 经本路径取用并对拍位值单源。
pub use berry_svcface::{svc_exit_clean, svc_hook_clean, HELD_STATE_BITS};

/// SVC 入口**结构锁窗**槽（slice 2b）：kernel main 装
/// `berry_sched::svc_window` 对（(class, true)=取 / (class, false)=放）。
/// HAL 侧只管 KL——类含 TABLE 位则**类内末取**（slice 3-1b 终态正序：
/// 结构先行、KL 最内——七层冻结序 SQ>队列>REAPQ>表；与舞蹈取步/recompute
/// TABLE 子窗全域单向一致，跨核 ABBA 不可能；槽体只管结构位集不触 KL）。
/// 结构位集的物理
/// 取/放 + held 记账 + `svc_mask` 声明全经槽交 sched 侧。None = 未装窗
///（boot 最早路径）——KL 仍直取直放（物理配平恒成立），结构窗跳过
///（handler 内层窗照旧自取，今日形态）。
static mut SVC_WINDOW: Option<unsafe extern "C" fn(u8, bool)> = None;

/// 注册 SVC 结构锁窗回调（kernel main，ktest 前恰一次；slice 2b）。
pub fn set_svc_window_hook(f: unsafe extern "C" fn(u8, bool)) {
    // SAFETY: boot 单线程注册；此后只读。
    unsafe { SVC_WINDOW = Some(f) };
}

/// SVC 入口按类包络（slice 2b 真行为变更点；slice 3-1b 翻**终态正序**）：
/// 先经槽让 sched 侧结构升序物理取（SQ→RQ0→RQ1→REAPQ）+ 全类位记账 +
/// `svc_mask=bits`——handler 内层窗（sq_lock/rq_lock 等）由此全退化（位已
/// 置 → 跳物理取放，位归本对收口）；类含 TABLE 位 → `kern_acquire` **类内
/// 末取**（终态全局锁序 KL 最内：七层冻结序 SQ>队列>REAPQ>表——与舞蹈取步
/// /recompute TABLE 子窗同序，跨核 ABBA 不可能）。类不含 TABLE 位（NONE
/// 类）= 零锁零槽直达 handler。槽未装（boot 窗）= 只取 KL 直进（今日形态）。
/// `-> !` handler（0x33/0x36）不归——放锁在 sched.rs `switch_away_forever_with`
/// 舞蹈收口，出口对对其不可达。
pub fn svc_enter_class(class: u8) {
    if let Some(f) = unsafe { SVC_WINDOW } {
        // SAFETY: 槽在 boot 单线程期注册；f 是 C-ABI fn 指针。
        unsafe { f(class, true) };
    }
    if class & SVC_CLASS_TABLE != 0 {
        kern_acquire();
    }
}

/// SVC 出口按类包络（slice 3-1b 翻终态对称）：KL **先放**（最内先放）→ 槽侧
/// 结构降序物理放 + 断言锁位 == class 清账（状态位不计，见 `svc_exit_clean`）。取放严格逆序（取 = 结构先行 KL
/// 末取 / 放 = KL 先行结构后放）——与舞蹈放步同形。`regs[0]` 栈写不触共享
/// 结构。仅 dispatch 正常返可达。
pub fn svc_exit_class(class: u8) {
    if class & SVC_CLASS_TABLE != 0 {
        kern_release();
    }
    if let Some(f) = unsafe { SVC_WINDOW } {
        // SAFETY: 同上。
        unsafe { f(class, false) };
    }
}

/// SVC 入口包络（全量形）：EL0 fault kill 链专用（`trap.rs` 非 0x15 臂）——
/// dump + 杀链可触任何结构 ⇒ 五锁全取、全位记账、mask=全谱。等价历史
/// `svc_enter`（BKL 纪元）＋ slice 2b 结构位集；收口同为舞蹈按位放。
pub fn svc_enter() {
    svc_enter_class(SVC_CLASS_ALL);
}

// ---- 内核任务直调包络（草案 §2.2/§2.3；F31-F36/F39-F42 改造点）----

/// 内核任务直调临界区入口：= 屏蔽 IRQ + 结构先行全谱包络 + KL 类内末取，一次
/// 完成（草案 §2.2）。F 位点原形态均为任务语境 `disable_irq()` 无条件对
/// （入口 IRQ 解蔽态）。睡眠点（`block_current` 等）在窗内由 sched 舞蹈按位
/// 放锁/重取——舞蹈分诊对 ALL 位集通用（KL 臂 = kern_acquire/release 本体，
/// KL_HELD 随切走清/切回置）。
///
/// **S-4 判例（直调族取锁序与 SVC 族不同序 = 潜在跨核 AB-BA 边，2026-11-03
/// 全谱化收编）**：历史形态 = KL 先取 + 只置 TABLE 位（KLOCK_FLAG 槽），窗体
/// （wake_matching/block_current/for_each_sleeper）物理取 SQ = 「持 KL 等 SQ」
/// 违序边；对核 KL-free SQ 窗（tick expire / rx）内 recompute 又「持 SQ 等
/// KL」⇒ 结构性跨核互锁边（理论边——**未捕获实尸**：同日三轮 lldb 尸检的
/// ai panic 定谳为 wait deadline 单位错配（雷册 §A118 修订版），双核现场均
/// 在自由推进，本边未触发）。工程裁决：边真实存在且修法干净——改道
/// [`svc_enter_class`] 全谱窗（EL0 kill 链 `svc_enter` 同形）：结构先行 KL
/// 最内，窗内结构锁全退化 ⇒ KL 持有者恒无等待、一切 KL 等待有限，防御性
/// 收编不挂尸检名。boot 窗（CURRENT 空）= 槽跳过仅取 KL——与历史形态等价。
///
/// **次序铁则**：`disable_irq` 必须先于一切取锁——反例 = 取锁后被本核 tick
/// 打断，tick 语境的结构锁窗自旋于本核持有的锁（IRQ 上下文不能让出 CPU）
/// = 同核硬死锁（雷 2 判例）。
pub fn klock_enter() {
    crate::disable_irq();
    svc_enter_class(SVC_CLASS_ALL);
}

/// 对称出口：KL 先放（最内先放）→ 结构降序物理放 + 断言锁位 == ALL 清账（状态位不计）→
/// 解蔽。`enable_irq` 必须最后——放锁前解蔽则 tick 可在持锁期闯入（同款
/// 死锁推理，见 [`klock_enter`]）。
pub fn klock_exit() {
    svc_exit_class(SVC_CLASS_ALL);
    crate::enable_irq();
}

// ---- PRINT_LOCK ----

/// PRINT_LOCK 取锁（裸对——**不含 preempt 包络**：IRQ 语境调用者（tick go 支
/// 金丝雀行 + trap 未知 IRQ 诊断臂）各带 preempt_count 门——count>0 = 本核有
/// 禁切窗（被打断者可能正持 PRINT_LOCK），让位不取；任务态一律走
/// [`with_print_lock`]）。
pub fn print_lock() {
    // G3-3 lockdep：类 = PRINT（rank 7 最内）——「持 PRINT_LOCK 者禁取任何
    // 锁」由此自动执法（其后任何取锁 = rank 降 = violation）。
    #[cfg(feature = "lockdep")]
    crate::lockdep::acquire(crate::lockdep::CLASS_PRINT);
    PRINT_LOCK.acquire();
}

/// PRINT_LOCK 放锁。
pub fn print_unlock() {
    #[cfg(feature = "lockdep")]
    crate::lockdep::release(crate::lockdep::CLASS_PRINT);
    PRINT_LOCK.release();
}

/// 读 DAIF.I（bit 7）：true = IRQ 解蔽。（S-3a probe ③ 观测位跨 crate 复用。）
#[inline]
pub fn irq_enabled() -> bool {
    let daif: u64;
    // SAFETY: 只读系统寄存器；无内存副作用；EL1。
    unsafe { core::arch::asm!("mrs {}, daif", out(reg) daif, options(nostack, preserves_flags)) };
    daif & (1 << 7) == 0
}

/// 读全宽 DAIF（p1 哨兵专用：包络契约「不触 DAIF」= enter/exit 全值相等，
/// 只看 bit 7 盖不住 D/A/F 位被改的形态）。只供 `debug_assertions` 下的两处
/// 哨兵用，release 不编译。
#[cfg(debug_assertions)]
#[inline]
fn daif_raw() -> u64 {
    let daif: u64;
    // SAFETY: 同 [`irq_enabled`]——只读系统寄存器，无内存副作用；EL1。
    unsafe { core::arch::asm!("mrs {}, daif", out(reg) daif, options(nostack, preserves_flags)) };
    daif
}

// ---- G3-1c-1（console 写域解蔽）：PRINT_LOCK preempt 包络槽（HAL→sched
// 反转，避循环依赖——同 SVC_EXIT_CHECKPOINT 模式，HAL 永不知 scheduler 之名）----
//
// with_print_lock 的窗包络从 irqsave 换 preempt 计数：enter = preempt_disable
//（+1 计数）；exit = 配平 + 条件检查点（屏蔽窗调用者跳过——详 sched 侧
// print_window_exit 注）。槽空（boot 注册前）= 平凡直过：该窗 IRQ 恒屏蔽
//（单线程 boot），零行为差。
static mut PREEMPT_ENVELOPE: Option<(fn(), fn())> = None;

/// 注册 PRINT_LOCK 窗 preempt 包络（kernel boot 在 enable_irq 前调用一次）。
pub fn set_preempt_envelope(enter: fn(), exit: fn()) {
    // SAFETY: boot 单线程（IRQ 未开）注册，此后全系统只读。
    unsafe { PREEMPT_ENVELOPE = Some((enter, exit)) };
}

#[inline]
fn preempt_enter() {
    // SAFETY: 只读快照；set_preempt_envelope 全在 boot 单线程期。
    if let Some((e, _)) = unsafe { PREEMPT_ENVELOPE } {
        e();
    }
}

#[inline]
fn preempt_exit() {
    // SAFETY: 同上。
    if let Some((_, x)) = unsafe { PREEMPT_ENVELOPE } {
        x();
    }
}

/// 拼行 API（G44 / Wave 0 W0-4 死锁根治）：整条消息在 PRINT_LOCK 内一次拼完
/// （多段 `uart_puts` 原子）。
///
/// 窗包络 = preempt 计数对 + **持锁期局部 IRQ 屏蔽（`irq_save` / `disable_irq` →
/// `print_lock` → `f()` → `print_unlock` → `irq_restore`）**：
/// - 彻底消除 `PRINT_LOCK` × IRQ `SLEEPQ_LOCK` 跨核 AB-BA 硬死锁（此前持
///   `PRINT_LOCK` 期间解蔽 IRQ，本核若被 timer `expire_timeouts` 或 UART RX
///   `wake_matching` 打断去等 `SLEEPQ_LOCK`，而对核正持 `SLEEPQ_LOCK`/KL 等
///   `PRINT_LOCK`，即构成双核死锁，且 `lockdep` IRQ 地板对该环失明）。
/// - 保持入口/出口 DAIF 逐位还原（满足 `print_window_exit` 的 DAIF 分诊与
///   `p1` 哨兵契约）。panic 路径 bypass 直写（模块头）。
pub fn with_print_lock<R>(f: impl FnOnce() -> R) -> R {
    // p1 哨兵（errata 批）：包络契约「出口恢复入口 DAIF」机器化，debug_assert
    // fail loud；release 编译消除。
    #[cfg(debug_assertions)]
    let daif0 = daif_raw();
    preempt_enter();
    let saved_daif = crate::irq_save();
    crate::disable_irq();
    print_lock();
    let r = f();
    print_unlock();
    crate::irq_restore(saved_daif);
    preempt_exit();
    #[cfg(debug_assertions)]
    debug_assert_eq!(daif_raw(), daif0, "with_print_lock: f() 内改了 DAIF（包络契约 = 出口复原 DAIF，分诊前提失效）");
    r
}


/// F0-3：保存/恢复 `DAIF` 的全谱锁 RAII 守卫（同步异常探针 `dpg::probe` / `probe_el0` 专用）。
///
/// 解决旧 `klock_enter`/`klock_exit` 在异常返回前无条件执行 `enable_irq()`（提前把 `PSTATE.I`
/// 清 0，使 `eret` 前的 `ELR_EL1`/`SPSR_EL1` 暴露在嵌套时钟 IRQ 踩踏窗口下）的致命竞态：
/// 入口先快照 `DAIF` 并屏蔽 IRQ，析构时先释放 `SVC_CLASS_ALL`，再精确恢复入口 `DAIF`（对
/// EL0 异常探针维持 `PSTATE.I == 1` 直至 `eret` 原子落地）。
pub struct KlockIrqSaveGuard {
    saved_daif: u64,
}

#[inline]
pub fn klock_enter_irqsave() -> KlockIrqSaveGuard {
    let saved_daif = crate::irq_save();
    crate::disable_irq();
    svc_enter_class(SVC_CLASS_ALL);
    KlockIrqSaveGuard { saved_daif }
}

impl Drop for KlockIrqSaveGuard {
    #[inline]
    fn drop(&mut self) {
        svc_exit_class(SVC_CLASS_ALL);
        crate::irq_restore(self.saved_daif);
    }
}

/// F0-3：保存/恢复 `DAIF` 且支持同核 `kl_held()` 重入退化的 `TABLE(KERN_LOCK)` RAII 守卫
/// （析构器 `Vmar::Drop` 等可在任意锁态/中断态触发的收口点专用）。
pub struct TableIrqSaveGuard {
    saved_daif: u64,
    acquired: bool,
}

#[inline]
pub fn kern_acquire_irqsave_reentrant() -> TableIrqSaveGuard {
    let saved_daif = crate::irq_save();
    crate::disable_irq();
    let acquired = !kl_held();
    if acquired {
        kern_acquire();
    }
    TableIrqSaveGuard {
        saved_daif,
        acquired,
    }
}

impl Drop for TableIrqSaveGuard {
    #[inline]
    fn drop(&mut self) {
        if self.acquired {
            kern_release();
        }
        crate::irq_restore(self.saved_daif);
    }
}

// ---- #62 Lock-Model Wave 1：泛型类型安全 + DAIF 自动保恢 + LockRank 锁秩自旋锁 ----

/// 泛型 IRQ 安全、带静态锁秩标签的公平 FIFO Ticket 自旋锁（#62 Lock-Model Wave 1）。
///
/// - **零 `unsafe` 消费面**：将 64B 缓存行对齐的公平 FIFO [`TicketSpinLock`] 与 [`UnsafeCell<T>`]
///   封装为单一类型；`lock` 占首条 64B 缓存行，`data` 自下一缓存行起始，消除自旋轮询与数据写回
///   的伪共享；
/// - **原子 DAIF 生命周期**：[`Self::lock`] / [`Self::try_lock`] 先快照 `DAIF` 再屏蔽 IRQ，
///   [`IrqSpinGuard::drop`] 析构时自动释放 Ticket、出栈 `lockdep` 并逐位恢复入口 `DAIF`，
///   早退路径零泄漏；
/// - **编译期锁秩绑定 + 运行期 lockdep 执法**：类型参数 `R: berry_lkface::LockRank` 将锁类
///   `R::CLASS_ID` 绑定至锁实例，开启 `--features lockdep` 时自动记账并校验偏序/重入/配平。
#[repr(C)]
pub struct IrqSpinLock<T, R: berry_lkface::LockRank> {
    lock: TicketSpinLock,
    data: UnsafeCell<T>,
    _rank: PhantomData<fn() -> R>,
}

// SAFETY: `IrqSpinLock<T, R>` 通过局部 IRQ 屏蔽与公平 FIFO Ticket 锁保证同一时刻至多一个
// 执行流访问内部 `UnsafeCell<T>`；只要 `T: Send`，多线程共享 `&IrqSpinLock<T, R>` 并顺序
// 读写/替换 `T` 不会引发数据竞争或非法所有权转移。`R` 为零尺寸锁秩标签，无运行期值。
unsafe impl<T: Send, R: berry_lkface::LockRank> Sync for IrqSpinLock<T, R> {}
// SAFETY: 转移 `IrqSpinLock<T, R>` 所有权仅转移其内部 `T`（`TicketSpinLock` 纯原子、`R` 零尺寸），
// 故 `T: Send` 即充分保证安全。
unsafe impl<T: Send, R: berry_lkface::LockRank> Send for IrqSpinLock<T, R> {}

impl<T, R: berry_lkface::LockRank> IrqSpinLock<T, R> {
    /// const 构造（static / 结构体内嵌组合用）。
    #[inline]
    pub const fn new(val: T) -> Self {
        IrqSpinLock {
            lock: TicketSpinLock::new(),
            data: UnsafeCell::new(val),
            _rank: PhantomData,
        }
    }

    /// 保存 `DAIF` → 屏蔽 IRQ → 记录 `lockdep`（`feature = "lockdep"`）→ 获取公平 FIFO
    /// Ticket 锁，返回 RAII 守卫 [`IrqSpinGuard`]。
    #[inline]
    pub fn lock(&self) -> IrqSpinGuard<'_, T, R> {
        let saved_daif = crate::irq_save();
        crate::disable_irq();
        #[cfg(feature = "lockdep")]
        crate::lockdep::acquire(R::CLASS_ID);
        self.lock.acquire();
        IrqSpinGuard {
            lock: self,
            saved_daif,
            _not_send: PhantomData,
        }
    }

    /// 非阻塞尝试取锁：保存 `DAIF` → 屏蔽 IRQ → 无等待单次 Ticket CAS；
    /// - 失败时立即恢复入口 `DAIF` 并返回 `None`（不触发 `lockdep` 记账）；
    /// - 成功时记录 `lockdep`（`feature = "lockdep"`）并返回 `Some(IrqSpinGuard)`。
    #[inline]
    pub fn try_lock(&self) -> Option<IrqSpinGuard<'_, T, R>> {
        let saved_daif = crate::irq_save();
        crate::disable_irq();
        if !self.lock.try_acquire() {
            crate::irq_restore(saved_daif);
            return None;
        }
        #[cfg(feature = "lockdep")]
        crate::lockdep::acquire(R::CLASS_ID);
        Some(IrqSpinGuard {
            lock: self,
            saved_daif,
            _not_send: PhantomData,
        })
    }

    /// 持有 `&mut Self` 独占借用时免锁获取内部数据的可变引用。
    #[inline]
    pub fn get_mut(&mut self) -> &mut T {
        self.data.get_mut()
    }

    /// 消耗锁并取出受保护的内部值。
    #[inline]
    pub fn into_inner(self) -> T {
        self.data.into_inner()
    }
}

impl<T: Default, R: berry_lkface::LockRank> Default for IrqSpinLock<T, R> {
    #[inline]
    fn default() -> Self {
        Self::new(T::default())
    }
}

/// [`IrqSpinLock<T, R>`] 的 RAII 持锁守卫：提供零 `unsafe` 的 [`Deref`]/[`DerefMut`] 访问，
/// 并在 [`Drop`] 时按「释放 Ticket → `lockdep::release(R::CLASS_ID)` → 恢复 `DAIF`」顺序收口。
/// 内嵌 `PhantomData<*const ()>` 强制 `!Send`，确保放锁、`lockdep` 弹栈与 `DAIF` 恢复恒在
/// 取锁本核配对完成。
pub struct IrqSpinGuard<'a, T, R: berry_lkface::LockRank> {
    lock: &'a IrqSpinLock<T, R>,
    saved_daif: u64,
    _not_send: PhantomData<*const ()>,
}

// SAFETY: 当 `T: Sync` 时，共享 `&IrqSpinGuard<'a, T, R>` 仅通过 `Deref` 暴露 `&T`；
// 守卫本身因 `_not_send: PhantomData<*const ()>` 维持 `!Send`，禁止跨核移交持锁态。
unsafe impl<T: Sync, R: berry_lkface::LockRank> Sync for IrqSpinGuard<'_, T, R> {}

impl<T, R: berry_lkface::LockRank> Deref for IrqSpinGuard<'_, T, R> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        // SAFETY: 守卫存活期间本核独占持有 `self.lock.lock` 且本核 IRQ 已屏蔽，
        // 不存在并发可变借用或同核重入竞争。
        unsafe { &*self.lock.data.get() }
    }
}

impl<T, R: berry_lkface::LockRank> DerefMut for IrqSpinGuard<'_, T, R> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: `&mut self` 与本核独占持锁共同保证对 `UnsafeCell<T>` 的唯一可变借用。
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T, R: berry_lkface::LockRank> Drop for IrqSpinGuard<'_, T, R> {
    #[inline]
    fn drop(&mut self) {
        self.lock.lock.release();
        #[cfg(feature = "lockdep")]
        crate::lockdep::release(R::CLASS_ID);
        crate::irq_restore(self.saved_daif);
    }
}
