//! G4-1/G4-2 demand paging 内核面（`docs/G4按需调页实施设计草案-v1.0.md` §4 刀序）。
//!
//! G4-1 闭环形状（内核任务自喂——机制面独立验收）：
//!
//! ```text
//! faulter（内核任务，自带 AS + demand 区间）首触 VA
//!   → current-EL D-abort(0x25) → trap 探针（hal 槽，杀链之前）
//!   → TTBR0 现读 asid → vmar 反查登记表 → demand 区间命中
//!   → 武装请求面（零分配单槽）→ 唤 pager → block_current 睡 fault 键
//! pager（内核任务）poll-first 收请求
//!   → supply_page_global（pt_lock 窗 commit + 填叶 + tlbi + broadcast）
//!   → 经 VMO direct map 写 magic → wake faulter → 回睡
//! faulter 醒（block_current 返回）→ 探针返 true → eret 重试（ELR 不动）
//!   → 读到 magic → 自证 → `DPG ok`
//! ```
//!
//! 递归防线（草案 §2.2）在本刀的对应：pager 自身无 AS 无 demand 区间
//! （防线 1）；请求面 boot 预分配、探针零分配零用户态访问（防线 2）；
//! 深度帽/多 faulter 面 = G4-3 压测档。
//!
//! 死锁防线（G4-1 三镜 P1-1/P2-2① 修后口径）：探针**两段式 klock 窗**——
//! 异常入 EL1 时硬件置 DAIF 全屏蔽（same-EL 与 lower-EL 同律），窗由
//! `klock_enter_irqsave` 守卫取：disable_irq + 全谱结构锁即 block_current
//! 契约的「显式 disable_irq」，出口恢复入口 DAIF——屏蔽态保持到 `eret`，出口
//! 自证见 [`EXIT_IRQ_OPEN`]。第一段 asid 反查留
//! KL 外（**hint-only**，G4-2 修批后口径——注销面已落，锁外读不保证指针
//! 仍活，只作快路径 hint；miss 零锁即拒）；第二段（命中臂）全程 KL 窗
//! ——**根槽 fresh 重查** + regions 权威重验（M-3 两段式纪律升格到根槽）
//! 与 pager 供给窗互斥（SMP 双向丢唤窗闭）。block_current
//! 舞蹈放锁入队、醒后重取——睡不持锁（§2.3① 语义保持）；pager 供给全链
//! KL 窗内（SVC vmar_map 同构，§2.3②）；填叶 pt_lock 嵌 KL 正序、
//! broadcast 只发不待（§2.3③）；pager 单线程首形（§2.3④）。
//!
//! G4-2 增 EL0 面（§5-③ 裁决：0x21 阻塞收货）：EL0 D-abort 探针武装
//! EL0 请求槽 + 唤 EL0 pager 键；用户态 pager 经 `pager_supply_pages`
//! (0x21) poll-first 收货（无请求睡 pager 键）→ 供给 → 唤 faulter。
//! 与 EL1 面分槽分键（内核 pager 对不劫 EL0 请求）。G4-3 B 刀：EL0 面
//! per-request 键化——K 槽池认领（B 刀 8 → X-5 扩 32）+ 每槽 fault 键定向唤
//! + 池满溢出 convoy（单槽覆写/全局广播错醒退役，详 EL0 面块注）。X-5 起
//! 0x21/0x23 收货走 `el0_take_for(vd)` **属主过滤取**：错配窗 -EINVAL 让位
//! 不消费（「错配消耗舞」修刀，详函数注）。

use crate::vmar::{self, Perm, Vmar};
use crate::vmo::Vmo;
use berry_hal_aarch64 as hal;
use berry_mm::va::PAGE_SIZE;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU16, AtomicU32, AtomicU64, Ordering};

/// fault-in-fault 递归帽（草案 §2.2 防线 3，G4-3 落地）：per-CPU 深度 >N
/// → panic fail loud——防线 1/2（pager AS 全 eager + 处理路径零分配零用户页
/// 访问）失效时的最后响雷，不静默。
///
/// **shape (a) 计数窗 = 活跃处理段**（区域命中 → 武装/唤醒 + 醒后收尾），
/// `block_current` 睡眠**不计**——并发在飞 faulter（睡在探针内的 N 任务）
/// 各自只占活跃窗瞬间，不灌计数；窗内深度 ≥2 只可能是真嵌套异常（防线破）。
const DPG_DEPTH_CAP: u32 = 2; // 草案 N=2 起步：容忍一层嵌套，第三层响雷

/// Lock Model #62 Wave 2C 修复：原 `[AtomicU32; 2]` 在 >=4 核 SMP 上 CPU 2+ 缺页必
/// 越界 panic 且双核同行伪共享；升级为 64B 缓存行对齐数组（零伪共享、无越界崩溃）。
///
/// 槽宽 = `berry_sched::PERCPU_SLOTS`（2026-12-10 升宽三查③）：Wave 2CC 把槽宽
/// 升到 32 时这里还另钉 16，16..31 号核经下方 `.min()` 折到 15 号槽——多核并发
/// 缺页被记成同核嵌套，误响「fault-in-fault 深度 > 帽」雷。宽度本体单源
/// `PERCPU_SLOTS`，这里不再钉常数（`.min()` 留作野核号护栏）。
#[repr(align(64))]
struct AlignedDepth(AtomicU32);

const DPG_MAX_CPUS: usize = berry_sched::PERCPU_SLOTS;
static DEPTH: [AlignedDepth; DPG_MAX_CPUS] = [const { AlignedDepth(AtomicU32::new(0)) }; DPG_MAX_CPUS];
/// 峰值观测（活证面：正常链恒 1；boot 证据行 `DPG dm=` 读出，非 markers 面）。
static DEPTH_MAX: AtomicU32 = AtomicU32::new(0);

/// 探针入深（异常上下文，提交路径入口）：>帽 = 防线 1/2 破，panic 响雷。
fn depth_enter() {
    let cpu = hal::smp::cpu_id().min(DPG_MAX_CPUS - 1);
    let d = DEPTH[cpu].0.fetch_add(1, Ordering::Relaxed) + 1;
    DEPTH_MAX.fetch_max(d, Ordering::Relaxed);
    assert!(
        d <= DPG_DEPTH_CAP,
        "dpg: fault-in-fault 深度 {} > 帽 {}（防线 1/2 破——pager 自身 demand 化/处理路径触未映射页）",
        d,
        DPG_DEPTH_CAP
    );
}

/// 探针出深（`block_current` 前/返回前各一次——shape (a) 睡不计）。
fn depth_exit() {
    let cpu = hal::smp::cpu_id().min(DPG_MAX_CPUS - 1);
    DEPTH[cpu].0.fetch_sub(1, Ordering::Relaxed);
}

/// faulter AS 内 demand 区间 VA（页 1——root Vmar 管辖界下界；本 AS 无其他
/// 用户映射，读它必走缺页路径）。
const DEMAND_VA: usize = 0x1000;

/// pager 供给后写入 demand 页的 magic（faulter 醒后重读自证供给链闭环）。
const DPG_MAGIC: u64 = 0x6d61_6769_4450_4731; // "DPG1magi"（LE 读回即此值）

/// 裸键握手位（§5-② 裁决：专用等待键不建 Event 对象；位登记 =
/// main.rs `USER_SIGNAL_BITS` 1<<51——fault/pager 双键共用同位，键 = 等待
/// 对象地址，跨键不串）。
pub const DPG_WAKE_BIT: u64 = 1 << 51;

// 等待键：零大小静态取地址作 wait_obj（G3-5c `LAT_TRIG_*` 同族——obj =
// 任意 usize 键，wake_matching 按 (obj, 位相交) 匹配）。
static FAULT_KEY: u8 = 0; // faulter 睡此（pager 供给毕唤醒）
static PAGER_KEY: u8 = 0; // pager 睡此（探针武装请求后唤醒）
static DONE_KEY: u8 = 0; // faulter 自证毕停泊（无人唤醒——park 形）

// ---- 请求面（ADR #9「内核缺页处理零分配」先形：boot 预分配单槽；G4-2 起
// 环化/多槽扩容。单 faulter 首形：槽满语义不存在——探针与 pager 由
// armed 位握手，写入点唯一（探针），取走点唯一（pager swap(false)）。）----

static REQ_FAR: AtomicU64 = AtomicU64::new(0);
static REQ_ASID: AtomicU16 = AtomicU16::new(0);
static REQ_ARMED: AtomicBool = AtomicBool::new(false);
/// Scheduler v2.0 Wave 3+4：EL1 按需调页器延迟隔离 boost 提示（由 [`probe`] 在
/// `REQ_ARMED` Release 前写入，由 [`dpg_pager`] 在 Acquire 后消费并随供给闭环复原）。
static REQ_BOOST_PRIO: AtomicI32 = AtomicI32::new(0);
static REQ_BOOST_UCLAMP: AtomicU32 = AtomicU32::new(0);

/// Scheduler v2.0 Wave 3+4：按需调页器（pager）延迟隔离 boost 提示。
///
/// 当高优或延迟敏感档（`prio_effective > 0 || intent_effective == INTENT_LATENCY_CRITICAL
/// || intent_effective == INTENT_INTERACTIVE`）的 faulter 触发按需缺页时，
/// 在 pager 唤醒路径记录并传递 faulter 的优先级 / 容量下限（`uclamp_min`）提示，
/// 避免高优/交互任务因低优 pager 被压在小核或排在后台任务之后而产生尾部延迟抖动。
///
/// 零回归契约：普通 faulter（`prio_effective <= 0` 且非 LC/INTERACTIVE，包括 boot
/// 自检的 `dpg_faulter`/`dpg_press` 与默认 `INTENT_UNSPECIFIED` 任务）返 [`Self::NONE`]，
/// 指令流与既有 DPG/DPGPRESS/ktest 断言完全一致；全程零分配、零新锁。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PagerBoostHint {
    pub prio: i32,
    pub uclamp_min: u32,
}

impl PagerBoostHint {
    pub const NONE: Self = Self { prio: 0, uclamp_min: 0 };

    #[inline]
    pub const fn is_active(self) -> bool {
        self.prio > 0 || self.uclamp_min > 0
    }
}

/// 读取当前运行任务（faulter）的延迟隔离 boost 提示。
///
/// 仅当 faulter 具备 `prio_effective > 0 || intent_effective == INTENT_LATENCY_CRITICAL
/// || intent_effective == INTENT_INTERACTIVE` 时返回有效提示；`cpu0_init`/`sched::init`
/// 之前（ktest 窗）安全返回 [`PagerBoostHint::NONE`]。
fn current_faulter_boost_hint() -> PagerBoostHint {
    let Some(slot) = hal::smp::current_slot() else {
        return PagerBoostHint::NONE;
    };
    // SAFETY: `current_slot()` 指向本核 `SmpCpu.current`；调用点位于 KL 全谱锁窗内，
    // 非空指针即本核当前运行任务的稳定 TCB（只读字段，不改调度链表）。
    let cur = unsafe { slot.read_volatile() as *const berry_sched::Task };
    if cur.is_null() {
        return PagerBoostHint::NONE;
    }
    // SAFETY: `cur` 非空且在当前核执行流中存活。
    let t = unsafe { &*cur };
    let is_urgent = t.prio_effective > 0
        || t.intent_effective == berry_sched::INTENT_LATENCY_CRITICAL
        || t.intent_effective == berry_sched::INTENT_INTERACTIVE;
    if !is_urgent {
        return PagerBoostHint::NONE;
    }
    let prio = if t.prio_effective > 0 { t.prio_effective } else { 0 };
    let intent_floor = match t.intent_effective {
        berry_sched::INTENT_LATENCY_CRITICAL => 512,
        berry_sched::INTENT_INTERACTIVE => 256,
        _ => 0,
    };
    let prio_floor = if prio > 0 { 512 } else { 0 };
    let uclamp_min = t
        .effective_uclamp_min()
        .max(intent_floor)
        .max(prio_floor)
        .min(1024);
    PagerBoostHint { prio, uclamp_min }
}

/// 在 pager 唤醒路径上传递延迟隔离 boost 提示（须在 KL 全谱锁窗内调用）。
///
/// - 若 `!hint.is_active()`，退化为原始 `wake_matching(pager_key, DPG_WAKE_BIT)`（零开销、
///   对既有非紧急任务与 ktest 零扰动）；
/// - 若 `hint.is_active()`：先在 SLEEPQ 上经 `berry_sched::boost_sleeper_uclamp` 给等待
///   `pager_key` 的 pager 写入 `pi_uclamp_min`（同步维护 `PI_BOOSTED_SLEEPERS` 入/出队
///   配平，避免 `wake_matching` 摘队时 `u32` 下溢）并写 `prio_effective`（不改
///   `pi_inherited`），使 `wake_matching` 内部的 `eas_wake_pick` 能据此把 pager 放到大核；
///   随后执行 `wake_matching`，并在同一全谱锁窗内对刚被唤醒的 Ready pager 复写一次，
///   防止 `wake_matching` 尾部的 PI 全图重推将其临时 boost 抹平。
fn wake_pager_with_boost(pager_key: usize, hint: PagerBoostHint) {
    if !hint.is_active() {
        berry_sched::wake_matching(pager_key, DPG_WAKE_BIT);
        return;
    }
    let mut woken: [Option<NonNull<berry_sched::Task>>; 4] = [None; 4];
    let mut n_woken = 0usize;
    berry_sched::for_each_sleeper(|t| {
        if t.wait_obj == pager_key && (t.wait_signals & DPG_WAKE_BIT) != 0 {
            berry_sched::boost_sleeper_uclamp(t, hint.uclamp_min);
            if hint.prio > t.prio_effective {
                t.prio_effective = hint.prio;
            }
            if n_woken < woken.len() {
                woken[n_woken] = Some(NonNull::from(t));
                n_woken += 1;
            }
        }
    });
    berry_sched::wake_matching(pager_key, DPG_WAKE_BIT);
    // 仍在同一 KL 全谱锁窗（SQ|RQ0|RQ1|REAPQ|TABLE 已持、IRQ 屏蔽），刚入环的
    // pager 不会被对核出队或回收；若 `wake_matching` 触发了 `pi::recompute_locked`，
    // 在此复写以保持延迟隔离 boost 直到供给完成。
    for ptr in woken.iter().take(n_woken).flatten() {
        // SAFETY: 同窗冻结下指针有效；仅写非链表字段，且校验任务处于 Ready 态。
        let t = unsafe { &mut *ptr.as_ptr() };
        if t.state == berry_sched::TaskState::Ready {
            if hint.uclamp_min > t.pi_uclamp_min {
                t.pi_uclamp_min = hint.uclamp_min;
            }
            if hint.prio > t.prio_effective {
                t.prio_effective = hint.prio;
            }
        }
    }
}

/// 在当前运行的 pager 任务上施加延迟隔离 boost（KL 全谱锁窗内调用）。
fn apply_current_pager_boost(hint: PagerBoostHint) {
    if !hint.is_active() {
        return;
    }
    let Some(slot) = hal::smp::current_slot() else {
        return;
    };
    // SAFETY: `current_slot()` 指向本核 `SmpCpu.current`；KL 窗内仅修改当前任务的
    // 非链表调度提示字段。
    let cur = unsafe { slot.read_volatile() as *mut berry_sched::Task };
    if cur.is_null() {
        return;
    }
    // SAFETY: `cur` 非空且在当前核执行流中存活。
    let t = unsafe { &mut *cur };
    if hint.uclamp_min > t.pi_uclamp_min {
        t.pi_uclamp_min = hint.uclamp_min;
    }
    if hint.prio > t.prio_effective {
        t.prio_effective = hint.prio;
    }
}

/// 供给收尾时按剩余待处理请求复原当前 pager 任务的临时 boost（置于 `try_preempt`
/// 之前，使高优 faulter 被唤醒后可立即直切夺回 CPU）。
fn restore_current_pager_boost(remain: PagerBoostHint) {
    let Some(slot) = hal::smp::current_slot() else {
        return;
    };
    // SAFETY: 同 `apply_current_pager_boost`。
    let cur = unsafe { slot.read_volatile() as *mut berry_sched::Task };
    if cur.is_null() {
        return;
    }
    // SAFETY: `cur` 非空且在当前核执行流中存活。
    let t = unsafe { &mut *cur };
    t.pi_uclamp_min = remain.uclamp_min;
    berry_sched::refresh_effective(t);
    if remain.prio > t.prio_effective {
        t.prio_effective = remain.prio;
    }
}

/// 读取当前记录的 EL1 pager boost 提示（观测/诊断面）。
#[allow(dead_code)]
pub(crate) fn el1_pager_boost_hint() -> PagerBoostHint {
    PagerBoostHint {
        prio: REQ_BOOST_PRIO.load(Ordering::Relaxed),
        uclamp_min: REQ_BOOST_UCLAMP.load(Ordering::Relaxed),
    }
}

/// EL1 面累计供给自耗时（Σ〔供给毕 − 取走请求〕，[`dpg_pager`] 每处理一个
/// 请求记一笔）。与 AM-2 台账的区别：台账记 faulter「睡前 → 续行」，pager
/// 与 faulter 排队等 CPU 的时间都算在内；本量只记 pager 处理请求到页就绪
/// 的那一段。dpg_press 反向臂据此区分「供给链停顿」与「排队等 CPU」（F8，
/// 详反向臂块注）。
static SUPPLY_CYC: AtomicU64 = AtomicU64::new(0);

/// EL1 面累计供给自耗时读口（dpg_press 反向臂 F8 归因面）。
pub(crate) fn supply_cyc_total() -> u64 {
    SUPPLY_CYC.load(Ordering::Relaxed)
}

// ---- K9 看门狗自证探针（boot 门控：fw_cfg 具名键 `opt/berry/wdprobe` 在位
// 时 main.rs 于 dpg::init 前置位；dpg_press 改跑两样本后停机，详
// [`wdprobe_run`]。常规靴三静态恒 false——pager 环与供给链零行为差）----

/// 探针模式开关（dpg_press 入口读一次）。
static WDPROBE: AtomicBool = AtomicBool::new(false);
/// 探针钩子①：扣住 pager——取走请求不供给（模拟 pager 挂死）。
static HOLD_PAGER: AtomicBool = AtomicBool::new(false);
/// 探针钩子②：pager 供给但不唤醒（模拟丢唤醒——页在而唤不到）。
static SKIP_WAKE: AtomicBool = AtomicBool::new(false);

/// 置位看门狗探针模式（仅 boot 门控调用，须早于 [`init`]）。
pub(crate) fn arm_wdprobe() {
    WDPROBE.store(true, Ordering::Relaxed);
}

// ---- 探针出口自证（K10）----

/// DAIF 的 I 位（置位 = IRQ 屏蔽）。
const DAIF_IRQ_MASKED: u64 = 1 << 7;

/// 两臂探针返回异常入口时 IRQ 仍解蔽的累计次数，下标 0 = EL1 臂 [`probe`]、
/// 1 = EL0 臂 [`probe_el0`]。两臂的全谱锁窗由 `klock_enter_irqsave` 守卫取，
/// 出口恢复入口 DAIF 而不是解蔽；异常入口 DAIF 恒全屏蔽，屏蔽态因此保持到
/// trap.rs 的 `eret` 弹 SPSR。旧 `klock_exit` 无条件解蔽：`load_frame` 把
/// `ELR_EL1`/`SPSR_EL1` 写回之后、`eret` 之前开着中断，嵌套 IRQ 把二者改写成
/// 它自己的返回地址（kern_lock.rs `KlockIrqSaveGuard` 头注的竞态）。本量恒 0，
/// [`dpg_press`] 收尾断言。做成执法面而不只写注释：同一守卫随 01a19415 落过
/// 地，7848bf63 整文件复原时无声丢失。
static EXIT_IRQ_OPEN: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// 两臂探针出口的累计次数（断言的样本量——零次出口时的零不算数）。
static EXIT_N: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// EL1 探针经看门狗自愈过（[`probe`] 的到时醒而页已在臂置位）。[`dpg_press`]
/// 收尾断言它为假：被看门狗救回的丢唤醒是约 30 秒的真实停顿，进台账与墙钟
/// 却不进供给自耗时 Σs——反向臂按 Σs 归因的软豁免会让它静默通过，故单列。
/// 探针模式（[`wdprobe_run`] 样本一故意造一次）不走到那条断言。
static WD_RESCUED: AtomicBool = AtomicBool::new(false);

/// `dpg_faulter` 自证毕（打完 `DPG ok` 后置位）。[`wdprobe_run`] 等它：两者
/// 首触同一 EL1 单槽请求面（[`REQ_ARMED`] 无条件覆写），faulter 的供给往返
/// 必须先闭环，探针的钩子才不会截到它的请求。
static FAULTER_DONE: AtomicBool = AtomicBool::new(false);

/// 探针出口记账（[`probe_slot`] 与 [`probe_el0_slot`] 在臂返回之后调——此时
/// 守卫已析构，DAIF 就是交还给异常入口的那一份）。
fn note_exit(arm: usize) {
    EXIT_N[arm].fetch_add(1, Ordering::Relaxed);
    if hal::irq_save() & DAIF_IRQ_MASKED == 0 {
        EXIT_IRQ_OPEN[arm].fetch_add(1, Ordering::Relaxed);
    }
}

/// EL1 探针槽（trap.rs current-EL D-abort 臂调）：[`probe`] 加出口自证。
unsafe extern "C" fn probe_slot(esr: usize, far: usize) -> bool {
    let r = probe(esr, far);
    note_exit(0);
    r
}

/// EL0 探针槽（trap.rs lower-EL 臂调）：[`probe_el0`] 加出口 TLB 闩收口与自证。
/// Lock Model #62 Wave 2C 修复：EL0 按需供页/ZFOD 路径可能在无 SVC 派发尾的情况下
/// 触发 `tlbshoot::broadcast()` 置起 `LATCH_TLB`，返回 `eret` 前调用零锁 `sched_exit_check()`
/// 收割本核待等闩，消除悬挂 `LATCH_TLB` 跨 `eret` 泄漏至下次 syscall。
unsafe extern "C" fn probe_el0_slot(esr: usize, far: usize) -> bool {
    let r = probe_el0(esr, far);
    if r {
        hal::tlbshoot::sched_exit_check();
    }
    note_exit(1);
    r
}

/// fault 探针（hal `DemandFaultProbe` 槽注册；异常上下文调用）。
///
/// 返回 true = 已处理（fault 线程已睡又醒、eret 重试即命中或再进探针自愈）；
/// false = 非 demand 面（非翻译缺页 / 未登记 asid / FAR 未落 demand 区间），
/// 原杀链不变量保持；或 K9 看门狗到时醒而页仍缺（pager 挂死或被轮转饿死）——落 trap.rs
/// 既有致命异常转储与停机（内核任务无 fault 杀链）。停机是真停：出口经守卫
/// 交还入口屏蔽态，trap.rs 致命臂的 `halt` 循环不再被 IRQ 唤醒（K10 之前出口
/// 解蔽，楔死的只有当前任务，系统照跑）。停的只是当核——双核形态下对核照跑。
///
/// 上下文纪律（G4-1 三镜 P1-1/P2-2① 修）：命中路径全程 klock 窗（disable_irq
/// + 全谱结构锁 = block_current 契约「内核任务显式 disable_irq」），且与 pager
/// 供给窗（KL）互斥：SMP 双向丢唤窗（FAULT/PAGER 两键方向）闭。窗由
/// `klock_enter_irqsave` 守卫取、单出口交析构（K10——出口恢复入口 DAIF 而
/// 不是解蔽，理由见 [`EXIT_IRQ_OPEN`]）。**两段式**
///（f4 复核推荐形；G4-2 修批 P0-1 面 b 升格）：asid 反查表查找留 KL 外
/// **降为 hint-only**（注销面已落——`Vmar::Drop` KL 窗清槽后对象释放，
/// 锁外读得的指针不保证仍活，**零解引用零依赖**，仅「值得入锁一查」；
/// miss 零锁即拒，rogue fault 快路径不付全谱窗——trap.rs EL0 臂「快路径
/// 零锁」承诺保持）；命中才入 KL 窗 **fresh 重查根槽** + **重验 regions**
///（M-3 纪律升格到根槽：窗内查得即窗内活——注销/释放都发生在 KL 窗内，
/// 他核注销须先取同把 KL；stale 命中在窗内自然折 None → 原杀链）+ arm/
/// wake/block。block_current 舞蹈放锁入队、醒后重取（dpg_pager 同构）；
/// eret 弹 SPSR 自然恢复 fault 前屏蔽态。
///
/// fsc 滤（三镜 mech-M-2）：只收翻译缺页（fsc 4..=7，L0-L3）——权限/
/// 访问标志 fault（已映射只读页写等）走原杀链；否则 armed→供给幂等短路→
/// 回 block = 活锁株。睡限 = [`PAGER_WATCHDOG_SECS`] 看门狗（K9——原
/// `u64::MAX` 死限）：信号醒保持旧律（返 true，eret 重试天然重验、供给失败
/// 再 fault 再进探针自愈）；到时醒探针内重验页表叶，仍缺页 → 错误行 + false。
unsafe extern "C" fn probe(esr: usize, far: usize) -> bool {
    // DFSC = ISS[5:0] = ESR[5:0]（ISS 占 ESR[24:0]——低 6 位直达，勿移位）。
    // W3-Q24：fsc 滤形单源 `berry-dpgface::fsc_is_translation`（位域
    // 合法集 4..=7 host 钉板——probe/probe_el0 同源）。
    if !berry_dpgface::fsc_is_translation(esr) {
        return false; // 非翻译缺页（权限/访问标志/…）——原杀链
    }
    // 第一段（KL 外零锁快拒）：asid 反查——**hint-only**（G4-2 修批 P0-1
    // 面 b：注销面已落，锁外指针不保证仍活；本段零解引用零依赖——stale
    // 命中由第二段窗内重查吸收）。miss = 本 AS 无 demand 面，不付全谱窗。
    let asid = hal::current_asid();
    if vmar::demand_root(asid).is_none() {
        return false;
    }
    // 第二段（KL 窗）：根槽 **fresh 重查**（M-3 升格——窗内查得即窗内活：
    // 注销与对象释放都在 KL 窗内发生，他核注销须先取同把 KL）+ regions
    // 权威重验（变更方经 PT 锁嵌 KL 同序，锁外快查与入锁间的变更由本窗
    // 收口）。守卫 `_kl` 取窗并快照入口 DAIF，全函数唯一的放锁点是它的析构
    //（函数出口）——臂内不再手写 `klock_exit`：手写一次守卫再析构一次 =
    // `svc_exit_class` 双放，held 位断言必炸（01a19415 实证）。
    let _kl = hal::kern_lock::klock_enter_irqsave();
    let Some(root) = vmar::demand_root(asid) else {
        return false; // stage-1 stale 命中折 None——原杀链
    };
    // SAFETY: root = 本 KL 窗内 fresh 查得（窗内活，见上）；region 查只读。
    if unsafe { (*root).demand_region_at(far).is_none() } {
        return false;
    }
    // 命中 = 提交路径：入深（G4-3 深度帽——此后至 block 前的活跃窗计深度）。
    depth_enter();
    // 命中：武装请求面（far/asid/boost 先行、armed 收口 Release——pager 侧
    // Acquire 读 armed 后 far/asid/boost 必可见）。
    let boost_hint = current_faulter_boost_hint();
    REQ_FAR.store(far as u64, Ordering::Relaxed);
    REQ_ASID.store(asid, Ordering::Relaxed);
    REQ_BOOST_PRIO.store(boost_hint.prio, Ordering::Relaxed);
    REQ_BOOST_UCLAMP.store(boost_hint.uclamp_min, Ordering::Relaxed);
    REQ_ARMED.store(true, Ordering::Release);
    // 唤 pager（KL 窗内 SQ 嵌套 = SVC 同构；双序通吃：已睡 → 摘队，未睡 →
    // 位/槽锁存 + pager poll-first 追平——f4 F1 纪律同源）。
    //
    // P0-1 线1b 裁定：此处**不**加 try_preempt 直切（R2 路线图提案否决），
    // 两独立理由：①零收益——紧随的 block_current 即全量派发
    //（pick_next_filtered 直切最高 eff 就绪者），pager 若居首本就即刻上
    // CPU；前置直切只会在「pager eff 严格更高」时把一次入睡派发拆成两次
    // 切换（直切给 pager → pager 供毕自 block → 再派发回本者），纯负优化。
    // ②丢唤醒死锁窗——FAULT_KEY 是裸键无位锁存（wake_matching 只摘队上
    // 睡眠者）；若本点切走（舞蹈放 KL、REQ_ARMED 已可见），pager 供给毕
    // wake_matching(FAULT_KEY) 时本者尚未入 SLEEPQ（被抢占置 Ready）→
    // 唤醒丢失 → 续行 block_current 睡到看门狗到时〔K9 后：到时醒重验页表
    // 叶，页已被供给 → 自愈续行，只赔约 30 秒停顿并打 Warn 行；仍缺页才致命
    // 停机〕。
    // 「arm+wake+block 同一 KL 窗连续执行」正是丢唤窗闭锁，插切换点即破。
    // 直切收益在 pager 侧线1d 兑现（dpg_pager/pager_supply* 唤 faulter 点）。
    wake_pager_with_boost(&PAGER_KEY as *const u8 as usize, boost_hint);
    // 出深再睡（shape (a)：睡眠不计——并发在飞 faulter 不灌计数）；舞蹈放
    // KL 入队、醒后重取。
    depth_exit();
    // AM-2 等页停顿记时点①（睡前沿快照；醒后差值入 telemetry——cntvct 纯读
    // 无锁无分配，KL 窗内安全）。
    let stall_t0 = hal::timer::cntvct();
    // K9 挂死看门狗：死限 `u64::MAX` → [`PAGER_WATCHDOG_SECS`] 有限限（算式
    // 同 EL0 槽键臂：饱和乘 + wrapping 加的 CNTVCT 绝对时刻）；信号醒保持
    // 旧律直接返真，只有到时醒才走下方重验。
    let r = berry_sched::block_current(
        &FAULT_KEY as *const u8 as usize,
        DPG_WAKE_BIT,
        stall_t0.wrapping_add(hal::timer::cntfrq().saturating_mul(PAGER_WATCHDOG_SECS)),
    );
    let stall_now = hal::timer::cntvct();
    crate::telemetry::dpg_stall_note(stall_now.wrapping_sub(stall_t0));
    // AM-2b：note 点惰性翻卷（裁决④——跨窗才付费；语境 = 内核任务探针路径）。
    crate::telemetry::dpg_stall_fold(stall_now);
    // 醒 = 活跃窗重开（收尾段计深度——此窗内嵌套异常同样响雷）。
    depth_enter();
    // 醒因门：Pending 于续行点不可达（task.rs `WakeReason` 注）——仍见 =
    // 唤醒面破损，fail loud。Signaled = 供给毕广播醒，保持旧律；Timeout =
    // 看门狗到时醒，进下方重验。
    assert!(
        !matches!(r, berry_sched::WakeReason::Pending),
        "dpg probe: 醒因 Pending（续行点不可达——唤醒面破损）"
    );
    // K9 分叉点（KL 在身——`block_current` 续行重取；守卫尚未析构）。
    // 信号醒保持旧律：直接返 true，由 eret 重试天然重验——供给失败则再 fault
    // 再进探针重新武装（pager 重调 0x21 自愈），这条自愈环不动；正常路径也不
    // 多付页表走查。只有到时醒（Timeout）才重验：根槽 **fresh 重查**（睡前
    // 指针作废——M-3 纪律，EL0 臂同款）+ 重验**页表叶**（`supply_page_global` 幂等
    // 保叶查询即终判）：叶在 → 页已供给（信号与到期同窗竞速先到先摘），返
    // true；仍缺页 = 看门狗期内零进展（pager 挂死或被轮转饿死）——内核任务无 fault 杀
    // 链，错误行后返 false，走 trap.rs 既有致命异常转储与停机。
    if !matches!(r, berry_sched::WakeReason::Timeout) {
        depth_exit();
        return true; // `_kl` 析构：放 KL + 恢复入口 DAIF
    }
    let va = far & !(PAGE_SIZE - 1);
    let supplied = vmar::demand_root(asid).is_some_and(|root| {
        // SAFETY: root = 醒后 KL 窗内 fresh 查得（窗内活——注销与释放都在
        // KL 窗内发生，他核注销须先取同把 KL）；只读 l1_pa 字段，零解引用
        // 深度。
        vmar::walk_leaf(unsafe { (*root).ttbr0_pa() }, va).is_some()
    });
    if supplied {
        // 自愈臂：页已供给而唤不到（丢唤醒，或信号与到期同窗竞速先到先摘）。
        // 约 30 秒的停顿进台账与墙钟却不进供给自耗时 Σs，反向臂的软豁免盖不住
        // 它——置 [`WD_RESCUED`] 交 [`dpg_press`] 收尾断言，并打 Warn 行留痕。
        WD_RESCUED.store(true, Ordering::Relaxed);
        crate::klog!(
            Warn,
            "dpg probe: pager watchdog: 到时醒而页已在（丢唤醒自愈——约 {}s 停顿）far={:#x} asid={}",
            PAGER_WATCHDOG_SECS,
            far,
            asid
        );
    } else {
        crate::klog!(
            Error,
            "dpg probe: pager watchdog: 到时仍缺页（pager 挂死或被轮转饿死——fail loud）far={:#x} asid={}",
            far,
            asid
        );
    }
    depth_exit();
    supplied // `_kl` 析构：放 KL + 恢复入口 DAIF
}

// ---- G4-2 EL0 面（§5-③ 裁决：0x21 阻塞收货；与 EL1 面分槽，内核 dpg_pager
// 不劫 EL0 请求。G4-3 B 刀 per-request 键化：单槽盲覆写 + 全局单键广播
// 退役〔C-lite 实证自愈无恙后降级为 O(N²) 错醒热点〕——K=8 槽池认领制 +
// 每槽专属 fault 键定向唤 + 池满溢出 convoy。）----

/// EL0 请求槽池容量（B 刀 K=8 → X-5 扩 32：与用户态 svcmgr `PAGER_SLOTS=32`
/// 镜像对齐——X-5 每子 ~5 臂多窗并存时 8 槽高发错配/池满）。选型不变：
/// N > K 才有溢出 convoy 面天然压过（免死码；K=8 时代 C-full soak N=15 实测
/// ovfl=7 档，K=32 后现役拓扑 N≤15 < K → 零发，历史档存照）；池满 faulter 睡
/// [`EOVERFLOW_KEY`]，take 侧消费放槽即唤、重扫续环（poll-first 同构；
/// §5-⑤「MAX deadline 永久阻塞」裁决 K9 起由看门狗取代——睡限 =
/// [`PAGER_WATCHDOG_SECS`]）。容量值与 `berry-dpgface::SLOTS` 三源镜像
/// （W3-Q24 钉板锚点）。
pub(crate) const EREQ_SLOTS: usize = 32;

/// W3-Q24：池容量三源镜像执法（kernel `EREQ_SLOTS` = dpgface `SLOTS`——
/// 不等即编译期炸，防单侧漂移）。
const _: () = assert!(EREQ_SLOTS == berry_dpgface::SLOTS);

/// EL0 武装请求槽（ADR #9 零分配：boot 静态池。互斥依托 **KL 全谱锁**
/// 非单核〔G4-2 修批 C3 口径〕——探针写者与 0x21 读者被 KL 串行，扫描/
/// 写槽/消费全程原子；armed 位 Release 收口，take 侧 Acquire 后 far/asid
/// 必可见）。
struct EReqSlot {
    far: AtomicU64,
    asid: AtomicU16,
    armed: AtomicBool,
    boost_prio: AtomicI32,
    boost_uclamp: AtomicU32,
}

const fn ereq_slot() -> EReqSlot {
    EReqSlot {
        far: AtomicU64::new(0),
        asid: AtomicU16::new(0),
        armed: AtomicBool::new(false),
        boost_prio: AtomicI32::new(0),
        boost_uclamp: AtomicU32::new(0),
    }
}

const EREQ_INIT: EReqSlot = ereq_slot();

static EREQ: [EReqSlot; EREQ_SLOTS] = [EREQ_INIT; EREQ_SLOTS];

/// Scheduler v2.0 Wave 3+4：EL0 槽池聚合延迟隔离 boost 提示（所有武装槽的 max）。
static EPAGER_BOOST_PRIO: AtomicI32 = AtomicI32::new(0);
static EPAGER_BOOST_UCLAMP: AtomicU32 = AtomicU32::new(0);
/// 当前 EL0 pager 是否正携带由高优/低延迟 faulter 触发的临时 boost（默认 false，
/// 非紧急 faulter 与 ktest 零额外开销）。
static EL0_PAGER_BOOST_ACTIVE: AtomicBool = AtomicBool::new(false);

/// 读取当前 EL0 pager 聚合延迟隔离 boost 提示。
pub(crate) fn el0_pager_boost_hint() -> PagerBoostHint {
    PagerBoostHint {
        prio: EPAGER_BOOST_PRIO.load(Ordering::Relaxed),
        uclamp_min: EPAGER_BOOST_UCLAMP.load(Ordering::Relaxed),
    }
}

/// 在 KL 窗内重算 EL0 武装槽池的聚合 boost 提示（消费/超时放槽后调用）。
fn refresh_el0_pager_boost_hint() -> PagerBoostHint {
    let mut max_prio = 0i32;
    let mut max_uclamp = 0u32;
    for s in EREQ.iter() {
        if s.armed.load(Ordering::Relaxed) {
            let p = s.boost_prio.load(Ordering::Relaxed);
            let u = s.boost_uclamp.load(Ordering::Relaxed);
            if p > max_prio {
                max_prio = p;
            }
            if u > max_uclamp {
                max_uclamp = u;
            }
        }
    }
    EPAGER_BOOST_PRIO.store(max_prio, Ordering::Relaxed);
    EPAGER_BOOST_UCLAMP.store(max_uclamp, Ordering::Relaxed);
    PagerBoostHint { prio: max_prio, uclamp_min: max_uclamp }
}

static EFAULT_KEYS: [u8; EREQ_SLOTS] = [0; EREQ_SLOTS]; // faulter[i] 睡此（0x21 供给毕**定向**唤醒——认领直路径 N-1 错醒清零；池满溢出者睡 EOVERFLOW_KEY 另计）
static EOVERFLOW_KEY: u8 = 0; // 槽池满的 faulter 睡此（take 消费放槽即唤——convoy N>K 时 ≤N-K 有界，N≤K 恒空；睡限 = 看门狗，到时仍满走杀链——K9）
static EPAGER_KEY: u8 = 0; // EL0 pager 睡此（0x21 无请求时；探针武装后唤醒）

/// P2-3 pager 挂死看门狗时限（秒）。睡 [`EFAULT_KEYS`] 的 faulter 旧用
/// `u64::MAX` 死限——pager 挂死（bug/panic/OOM）即永睡 SLEEPQ 不可恢复；
/// 改 `cntvct() + cntfrq() * 本值` 有限限（CNTVCT 周期，CNTFRQ 运行时读
/// 不硬编码——QEMU virt 62.5MHz 下 30s = 1.875e9 周期）。正常供给往返
/// << 1s，30s 极宽裕零虚警；超时醒分诊见 [`probe_el0`] Timeout 臂。
/// K9 起盖三处等待：①[`probe_el0`] 槽键睡（P2-3——截止期自认领到槽起
/// 算）；②[`probe_el0`] 池满溢出等待（[`EOVERFLOW_KEY`]——截止期自入提交
/// 路径起算，与 ① 各算各的；到时重扫仍无空槽 → 错误行 + fault 杀链）；
/// ③[`probe`] 的 EL1 面（[`FAULT_KEY`]——截止期自睡前起算；到时醒重验
/// 页表叶，仍缺页 → 错误行 + false 走致命异常停机）。dpg_pager 的
/// PAGER_KEY 空等与两处停泊键不在盖面。
const PAGER_WATCHDOG_SECS: u64 = 30;

/// EL0 fault 探针（hal 第二槽 `*_el0`；`exception_sync_el0` D-abort 臂）。
/// 协议 = [`probe`] 的 EL0 镜像（两段式 + KL 窗 + fsc 滤同款）：武装 EL0
/// 请求槽 + 唤 EL0 pager 键 + 睡 EL0 fault 键——常规唤醒者 = 0x21 供给毕
///（§5-⑤）；P2-3 起睡限 = [`PAGER_WATCHDOG_SECS`] 看门狗（30s）——pager
/// 挂死不再永久阻塞：超时醒重验页表叶分诊（页已在 → 重试；仍缺页 →
/// 警告 + fault kill 失败隔离，详睡点注）。K9 起池满溢出等待
///（[`EOVERFLOW_KEY`]）同盖——自带一份截止期，到时重扫仍无空槽 → 错误行
/// + fault kill（详溢出臂注）。EL0 异常入 EL1 时硬件置 DAIF 全屏蔽（与 EL1
/// 臂同律）——KL 窗仍取（SMP 与 0x21 供给窗的互斥面同 [`probe`]，P2-2①），
/// 窗由 `klock_enter_irqsave` 守卫取、出口恢复入口 DAIF（K10，同 [`probe`]）。
/// 未命中的 EL0 故障由此带着屏蔽态进 trap.rs 杀链——杀链按「IRQ 上下文
/// PSTATE.I=1 同构」设计。
///
/// P1-3 ZFOD 快路径（arm 链**之前**）：命中区间属匿名零页 demand VMO
///（零臂供给学习置位，`Vmo::zfod`）→ KL 窗内 `supply_page_global` 内核直供
/// 新零页即返——不过 pager（省 2 调度片 + IPC 往返）；有内容后备区间
///（零臂未证）原链零漂移。详臂内注。
unsafe extern "C" fn probe_el0(esr: usize, far: usize) -> bool {
    // DFSC = ESR[5:0]（同 [`probe`]——ISS 低 6 位直达，勿移位）。
    // W3-Q24：fsc 滤形单源 `berry-dpgface::fsc_is_translation`（位域
    // 合法集 4..=7 host 钉板）。
    if !berry_dpgface::fsc_is_translation(esr) {
        return false; // 非翻译缺页——原杀链
    }
    let asid = hal::current_asid();
    // stage-1 hint-only（同 [`probe`]——零解引用零依赖，miss 零锁即拒）。
    if vmar::demand_root(asid).is_none() {
        return false; // KL 外零锁快拒（rogue fault 不付全谱窗）
    }
    // 守卫 `_kl` 取窗并快照入口 DAIF，全函数唯一的放锁点是它的析构（函数
    // 出口）——臂内不再手写 `klock_exit`（同 [`probe`] 注）。
    let _kl = hal::kern_lock::klock_enter_irqsave();
    // stage-2 根槽 fresh 重查（同 [`probe`]——窗内查得即窗内活；stale
    // 命中折 None → 原杀链）。
    let Some(root) = vmar::demand_root(asid) else {
        return false;
    };
    // SAFETY: root = 本 KL 窗内 fresh 查得（窗内活）；regions 权威重验在本窗。
    let Some((rvmo, _, _)) = (unsafe { (*root).demand_region_at(far) }) else {
        return false;
    };
    // P1-3 ZFOD 快路径：命中区间属**匿名零页** demand VMO（零臂供给学习
    // 置位——`Vmo::zfod` 字段注：0x21/0x23/0x24 `src=0` 供给成功 = pager
    // 亲证本 VMO 无内容后备）→ KL 窗内直接 `supply_page_global`（出帧清零 +
    // 填叶 + tlbi/broadcast——与 pager 零臂产物**逐字节等价**的任务书
    // 「简化方案」形：非共享新零页，免全局零页 + COW 面）→ 探针返 true
    // → eret 重试即命中。省原链整段往返：arm → 唤 pager → pager 上 CPU
    // → 0x21/0x23/0x24 收货 → 唤 faulter → 再派发（最坏 2 调度片 + 多次
    // IPC）折叠为单异常往返；heap/stack/bss 类匿名首触从此不过 pager。
    //
    // 锁面 = pager 供给窗同链（KL 窗内 pt_lock 嵌套正序、幂等门在
    // `supply_page_global` 内）；供给毕**不**唤 pager 不 arm——本页已了，零
    // 丢唤面。EL1 面（[`probe`]）刻意不加：内核 dpg_pager 供给后写
    // magic（有内容语义），其 VMO 永不经供给面学习置位。
    //
    // SAFETY: rvmo = 本 KL 窗内经 Region 取得（demand 钉活 + 注销/释放
    // 同窗互斥——`el0_take_for` 属主解析同口径）；只读判位零写。
    if unsafe { (*rvmo).is_zfod() } {
        // 入深同款 shape (a)（活跃窗计深度——窗内嵌套异常同样响雷）。
        depth_enter();
        let va = far & !(PAGE_SIZE - 1);
        // SAFETY: root 窗内活；supply_page_global = pt_lock 嵌 KL 正序，帧经
        // ALLOC_LOCK（PT → ALLOC 正序；pager 供给窗同链），幂等（叶已在 → Ok
        // 零动作）。
        let r = unsafe { (*root).supply_page_global(va) };
        match r {
            Ok(()) => {
                depth_exit();
                return true; // `_kl` 析构放窗；eret 重试命中新零叶（ELR 不动——同醒后重试形）
            }
            // 直供失败（帧耗尽/建表失败）：KL 仍持，降级续走下方 pager
            // 武装链（= 快路径从未发生的原语义；pager 侧供给失败 fail
            // loud 兜底不变）。
            Err(_) => depth_exit(),
        }
    }
    // 命中 = 提交路径：入深（G4-3 深度帽，shape (a) 同 [`probe`]）。
    depth_enter();
    // K9：溢出等待的看门狗截止期——入提交路径时起算一次（plans/mm/design.md
    // 第五节第 3 项；溢出臂内反复续睡共用它，不续杯）。槽键睡的截止期另在
    // 认领到槽之后起算一份完整预算（见下方槽键臂注）——两段等待各有一个
    // 时限，不共用同一个绝对时刻。算式同 P2-3 槽键臂原式（cntvct +
    // cntfrq×秒，饱和乘 + wrapping 加）。
    let ovfl_deadline = hal::timer::cntvct()
        .wrapping_add(hal::timer::cntfrq().saturating_mul(PAGER_WATCHDOG_SECS));
    // B 刀键化认领环：扫槽池取空闲槽武装（KL 全谱串行——扫描/写槽原子，
    // C3 口径；far/asid 先行、armed Release 收口）；池满睡溢出 convoy 键，
    // take 侧消费放槽即唤、醒后重扫（block_current 放锁入队/醒后重取同
    // 舞蹈——重扫仍在 KL 窗，无丢唤窗）。
    let boost_hint = current_faulter_boost_hint();
    let slot = loop {
        // W3-Q24：空闲槽选择判定律单源 `berry-dpgface::claim_free_slot`
        //（最低索引空闲槽扫描序 host 钉板）；Some 臂 = store + Release
        // 收口的原子机械（留壳）。
        match (0..EREQ_SLOTS).find(|i| !EREQ[*i].armed.load(Ordering::Relaxed)) {
            Some(i) => {
                EREQ[i].far.store(far as u64, Ordering::Relaxed);
                EREQ[i].asid.store(asid, Ordering::Relaxed);
                EREQ[i].boost_prio.store(boost_hint.prio, Ordering::Relaxed);
                EREQ[i].boost_uclamp.store(boost_hint.uclamp_min, Ordering::Relaxed);
                if boost_hint.is_active() {
                    EPAGER_BOOST_PRIO.fetch_max(boost_hint.prio, Ordering::Relaxed);
                    EPAGER_BOOST_UCLAMP.fetch_max(boost_hint.uclamp_min, Ordering::Relaxed);
                }
                EREQ[i].armed.store(true, Ordering::Release);
                break i;
            }
            None => {
                // 溢出观测面（G4-3 B 刀 OQ-B4：v1 35 号冻结无 debug/info
                // syscall——池满即印作**溢出观测面**唯一活证（区别于子刀 A
                // 的 `DPG dm=` 深度峰值证据行——同为非标记观测族）。smoke
                // 全拓扑 N=4<K=8 零发（lockdep 相 2 断零计）；C-full N=15
                // 满配实测（两树双相 + 复建）五跑恒 7（ovfl=7 档 = dpgsoak
                // 四绿档 + face-1 复建档实证）。KL→PRINT（rank 7 最内）锁序合法；非标记
                // 不入数组）。X-5 K=32 后现役拓扑 N≤15 < K → 零发（历史档
                // 存照，观测面保留）。
                // 阶段五第 14 步首迁点（klog 宏）：形态 = `[ns][W] DPG ovfl`
                // （行首加前缀，观测面 grep 子串契约不变）；KL→PRINT 单向
                // 锁序不变（宏内 with_print_lock）。
                crate::klog!(Warn, "DPG ovfl");
                // 出深再睡（shape (a)：睡眠不计）。
                depth_exit();
                // AM-2 等页停顿记时点③（池满 convoy 等待段——同入停顿台账）。
                let stall_t0 = hal::timer::cntvct();
                // K9：死限 `u64::MAX` → 溢出截止期 `ovfl_deadline`（醒因不再
                // 丢弃——到时醒走下方分诊）。
                let r = berry_sched::block_current(
                    &EOVERFLOW_KEY as *const u8 as usize,
                    DPG_WAKE_BIT,
                    ovfl_deadline,
                );
                let stall_now = hal::timer::cntvct();
                crate::telemetry::dpg_stall_note(stall_now.wrapping_sub(stall_t0));
                // AM-2b：note 点惰性翻卷（裁决④——同上①，语境 = 内核任务）。
                crate::telemetry::dpg_stall_fold(stall_now);
                depth_enter();
                // K9 分诊：醒后回环顶重扫——有空槽照常认领（Signaled/Timeout
                // 皆然）；**到时醒（Timeout）且池仍满** = 看门狗预算内始终无槽
                // 可认领（pager 挂死，或池被持续过载占满、本者优先级最低抢不到槽）
                // → 错误行 + 放 KL + 出深 + false，走
                // fault 杀链（槽键到时臂同款——本者未占槽，无需放槽唤
                // convoy）。未到时（Signaled 而槽被抢先）→ 带同一截止期续睡
                //（不续杯；截止期已过则下一 tick 扫描即到时）。到时而池有空
                // 槽 → 照常认领，槽键睡另有完整预算（见槽键臂注）。
                if matches!(r, berry_sched::WakeReason::Timeout)
                    && (0..EREQ_SLOTS).all(|i| EREQ[i].armed.load(Ordering::Relaxed))
                {
                    crate::klog!(
                        Error,
                        "dpg probe_el0: pager watchdog: 溢出等待到时仍无空槽（pager 挂死或池持续过载——走 fault 杀链）far={:#x} asid={}",
                        far,
                        asid
                    );
                    depth_exit();
                    return false; // `_kl` 析构放窗——杀链带着入口屏蔽态
                }
            }
        }
    };
    // 唤 pager（KL 窗内 SQ 嵌套 = SVC 同构；双序通吃：已睡 → 摘队，未睡 →
    // 位/槽锁存 + pager poll-first 追平——f4 F1 纪律同源）。P0-1 线1b
    // 裁定同 [`probe`] 唤 pager 点：不加 try_preempt（零收益 + 裸键丢唤
    // 死锁窗，判词见彼注）；直切在 pager 供给侧线1d 兑现。
    wake_pager_with_boost(&EPAGER_KEY as *const u8 as usize, boost_hint);
    // 出深再睡（shape (a)：睡眠不计）。
    depth_exit();
    // AM-2 等页停顿记时点②（EL0 槽键睡眠段——svcmgr 供给链的等页面）。
    let stall_t0 = hal::timer::cntvct();
    // P2-3 挂死看门狗：睡限 = 自本点起算的完整预算（`PAGER_WATCHDOG_SECS`
    // 注；cntvct + cntfrq×秒）；超时醒走下方 Timeout 臂分诊（重验页表叶——
    // 竞败/代供/真挂死）。认领到槽之后才起算，不沿用溢出等待的截止期：
    // 溢出排队耗尽预算的 faulter 若带着已过的截止期入睡，下一 tick 即按
    // Timeout 摘队——此刻请求刚武装、pager 尚未来得及供给，会被当成挂死
    // 误杀。
    let r = berry_sched::block_current(
        &EFAULT_KEYS[slot] as *const u8 as usize,
        DPG_WAKE_BIT,
        stall_t0.wrapping_add(hal::timer::cntfrq().saturating_mul(PAGER_WATCHDOG_SECS)),
    );
    let stall_now = hal::timer::cntvct();
    crate::telemetry::dpg_stall_note(stall_now.wrapping_sub(stall_t0));
    // AM-2b：note 点惰性翻卷（裁决④——同上①，语境 = 内核任务）。
    crate::telemetry::dpg_stall_fold(stall_now);
    // 醒 = 活跃窗重开（收尾段计深度）。
    depth_enter();
    // 醒因门（老 assert 语义保真扩 Timeout）：Pending 于续行点不可达
    //（task.rs `WakeReason` 注）——仍见 = 唤醒面破损，fail loud。
    assert!(
        matches!(
            r,
            berry_sched::WakeReason::Signaled | berry_sched::WakeReason::Timeout
        ),
        "dpg probe_el0: 醒因非 Signaled/Timeout（EL0 fault 键无他者——唤醒面破损）"
    );
    // P2-3 分诊：Timeout 非必挂死（signal 与到期同窗竞速先到先摘——
    // `block_current` 契约「唤醒后必须重验条件」），KL 在身（block_current
    // 续行重取）重验**页表叶**（而非槽位——他 faulter 同页代供时本槽仍
    // armed 但页已在，槽位非充分判据；`supply_page_global` 幂等保叶查询即终判）：
    // 叶在 → 页已供给（唤醒竞败 / 同页代供 / 区间重映射为 eager 叶）→
    // true，eret 重试 load 指令即命中；仍缺页 → pager 30s 零进展 = 挂死
    // 面：放槽 + 恒唤溢出 convoy（`el0_take_for` 消费放槽同款不变量——
    // 弃页退场不漏占池）+ 警告 + false（fault kill 失败隔离）。
    let ok = match r {
        berry_sched::WakeReason::Signaled => true, // 0x21 供给毕定向唤——原路径零漂移
        berry_sched::WakeReason::Timeout => {
            let va = far & !(PAGE_SIZE - 1);
            // KL 在身串行一切表写者（PT 恒嵌 KL 取放——vmar.rs `pt_lock`
            // 注），无 copy 链 walk+store TOCTOU 面，免 PT 锁直读；root
            // 窗内 fresh 重查（睡中注销 → None → 仍缺页同走挂死臂）。
            let supplied = vmar::demand_root(asid).is_some_and(|root| {
                // SAFETY: root = 本 KL 窗内 fresh 查得（窗内活）；只读
                // l1_pa 字段，零解引用深度。
                vmar::walk_leaf(unsafe { (*root).ttbr0_pa() }, va).is_some()
            });
            if supplied {
                // Wave 0：同页代供 / 信号与到期竞速先到先摘时，本槽可能仍处于
                // armed==true（未由 pager 消费）；必须释放槽位并唤醒溢出等待者，
                // 防止每次超时竞态永久泄漏一枚全局 EREQ 槽。
                if EREQ[slot].armed.swap(false, Ordering::AcqRel) {
                    EREQ[slot].boost_prio.store(0, Ordering::Relaxed);
                    EREQ[slot].boost_uclamp.store(0, Ordering::Relaxed);
                    if el0_pager_boost_hint().is_active() {
                        refresh_el0_pager_boost_hint();
                    }
                    berry_sched::wake_matching(
                        &EOVERFLOW_KEY as *const u8 as usize,
                        DPG_WAKE_BIT,
                    );
                }
                // 同页代供 / 信号与到期竞速先到先摘——良性，但 30 秒停顿留痕。
                crate::klog!(
                    Warn,
                    "dpg probe_el0: pager watchdog: 到时醒而页已在（同页代供或竞速先摘——约 {}s 停顿）far={:#x} asid={}",
                    PAGER_WATCHDOG_SECS,
                    far,
                    asid
                );
                true
            } else {
                EREQ[slot].boost_prio.store(0, Ordering::Relaxed);
                EREQ[slot].boost_uclamp.store(0, Ordering::Relaxed);
                EREQ[slot].armed.store(false, Ordering::Release);
                if el0_pager_boost_hint().is_active() {
                    refresh_el0_pager_boost_hint();
                }
                berry_sched::wake_matching(
                    &EOVERFLOW_KEY as *const u8 as usize,
                    DPG_WAKE_BIT,
                );
                // 阶段五第 14 步首迁点（klog 宏）：形态 = `[ns][I] dpg:
                // pager watchdog fired`（行首加前缀，无 smoke 契约引用）。
                crate::klog!(Info, "dpg: pager watchdog fired");
                false
            }
        }
        // 醒因门已滤——不可达（matches! 全集穷尽外的防御臂）。
        berry_sched::WakeReason::Pending => true,
    };
    depth_exit();
    ok // `_kl` 析构：放 KL + 恢复入口 DAIF
}

/// 系统调用入口预缺页的一页（`prefault` 模块调）：调用方 = 正在发系统调用的 EL0 任务，零锁持有态（HAL 派发在按类取锁之前调钩子）。
/// 与 [`probe_el0`] 同一条「武装、睡、被唤」路：KL 全谱窗内重验叶与按需区间 → 匿名零页 VMO 直供 → 认领请求槽、唤 pager、睡槽键（看门狗同 [`PAGER_WATCHDOG_SECS`]）→ 醒后重验页表叶。
/// pager 侧是恒唤（供给成功与失败都唤 faulter），所以醒后页可能仍未供上：回环顶重验叶，仍缺则再认领，至 `PREFULT_RETRY_CAP` 次止。
/// 返回 `true` = 叶已在（页可供本次调用读写）；`false` = 不在按需区间、看门狗到时仍缺页、或重试帽尽——调用方照常走系统调用，缺叶由拷贝路径按原语义拒 -EFAULT。
/// 睡死了看得见：看门狗到时打一行点名任务、地址与系统调用号（计数进 [`PREFAULT_WD_FIRED`]）；重试帽尽另打一行（计数进 [`PREFAULT_GAVE_UP`]）。
pub(crate) fn supply_or_wait(far: usize, nr: u64) -> bool {
    /// pager 恒唤下「醒而仍缺」的重试帽（每次 = 一趟 pager 往返；pager 侧供给持续失败到这个次数即判为供不上，不再空转）。
    const PREFULT_RETRY_CAP: u32 = 16;
    let asid = hal::current_asid();
    // stage-1 hint-only（同 [`probe_el0`]）：无按需区间登记的地址空间零锁即返。
    if vmar::demand_root(asid).is_none() {
        return false;
    }
    // 守卫 `_kl` 取全谱窗并快照入口 DAIF，全函数唯一的放锁点是它的析构。
    let _kl = hal::kern_lock::klock_enter_irqsave();
    let Some(root) = vmar::demand_root(asid) else {
        return false;
    };
    let va = far & !(PAGE_SIZE - 1);
    let mut tries: u32 = 0;
    loop {
        // 叶已在（锁外快查后的竞速、同页代供、上一轮供给已落地）→ 页可供。
        if vmar::walk_leaf(unsafe { (*root).ttbr0_pa() }, va).is_some() {
            return true;
        }
        let Some((rvmo, _, _)) = (unsafe { (*root).demand_region_at(far) }) else {
            return false;
        };
        // SAFETY: root = 本 KL 窗内 fresh 查得；rvmo 经 Region 取得，只读判位。
        if unsafe { (*rvmo).is_zfod() } {
            depth_enter();
            // SAFETY: 同 probe_el0 的 ZFOD 臂（supply_page_global = pt_lock 嵌 KL 正序、幂等）。
            let r = unsafe { (*root).supply_page_global(va) };
            depth_exit();
            if r.is_ok() {
                return true;
            }
            // 直供失败（帧耗尽/建表失败）：降级续走下方 pager 武装链。
        }
        tries += 1;
        if tries > PREFULT_RETRY_CAP {
            PREFAULT_GAVE_UP.fetch_add(1, Ordering::Relaxed);
            crate::klog!(
                Warn,
                "prefault: pager supply kept failing nr={:#x} far={:#x} asid={} (giving up, syscall proceeds and faults its copy)",
                nr,
                far,
                asid
            );
            return false;
        }
        depth_enter();
        let ovfl_deadline = hal::timer::cntvct()
            .wrapping_add(hal::timer::cntfrq().saturating_mul(PAGER_WATCHDOG_SECS));
        // 认领请求槽（同 probe_el0：最低索引空闲槽；池满睡溢出键，醒后重扫）。
        let boost_hint = current_faulter_boost_hint();
        let slot = loop {
            match (0..EREQ_SLOTS).find(|i| !EREQ[*i].armed.load(Ordering::Relaxed)) {
                Some(i) => {
                    EREQ[i].far.store(far as u64, Ordering::Relaxed);
                    EREQ[i].asid.store(asid, Ordering::Relaxed);
                    EREQ[i].boost_prio.store(boost_hint.prio, Ordering::Relaxed);
                    EREQ[i].boost_uclamp.store(boost_hint.uclamp_min, Ordering::Relaxed);
                    if boost_hint.is_active() {
                        EPAGER_BOOST_PRIO.fetch_max(boost_hint.prio, Ordering::Relaxed);
                        EPAGER_BOOST_UCLAMP.fetch_max(boost_hint.uclamp_min, Ordering::Relaxed);
                    }
                    EREQ[i].armed.store(true, Ordering::Release);
                    break i;
                }
                None => {
                    crate::klog!(Warn, "DPG ovfl");
                    depth_exit();
                    let r = berry_sched::block_current(
                        &EOVERFLOW_KEY as *const u8 as usize,
                        DPG_WAKE_BIT,
                        ovfl_deadline,
                    );
                    depth_enter();
                    if matches!(r, berry_sched::WakeReason::Timeout)
                        && (0..EREQ_SLOTS).all(|i| EREQ[i].armed.load(Ordering::Relaxed))
                    {
                        crate::klog!(
                            Error,
                            "dpg supply_or_wait: pager watchdog: 溢出等待到时仍无空槽 far={:#x} asid={}",
                            far,
                            asid
                        );
                        depth_exit();
                        return false;
                    }
                }
            }
        };
        // 唤 pager，出深再睡（shape (a)：睡眠不计）。
        wake_pager_with_boost(&EPAGER_KEY as *const u8 as usize, boost_hint);
        depth_exit();
        let stall_t0 = hal::timer::cntvct();
        let r = berry_sched::block_current(
            &EFAULT_KEYS[slot] as *const u8 as usize,
            DPG_WAKE_BIT,
            stall_t0.wrapping_add(hal::timer::cntfrq().saturating_mul(PAGER_WATCHDOG_SECS)),
        );
        let stall_now = hal::timer::cntvct();
        crate::telemetry::dpg_stall_note(stall_now.wrapping_sub(stall_t0));
        crate::telemetry::dpg_stall_fold(stall_now);
        depth_enter();
        let go_on = match r {
            // 供给毕定向唤：回环顶重验叶（在 → true；仍缺 → 再认领）。
            berry_sched::WakeReason::Signaled => true,
            berry_sched::WakeReason::Timeout => {
                let supplied = vmar::demand_root(asid).is_some_and(|root| {
                    // SAFETY: root = 本 KL 窗内 fresh 查得；只读 l1_pa 字段。
                    vmar::walk_leaf(unsafe { (*root).ttbr0_pa() }, va).is_some()
                });
                if supplied {
                    // Wave 0：同 probe_el0——若本槽仍 armed 则释槽并唤溢出队，消除槽泄漏。
                    if EREQ[slot].armed.swap(false, Ordering::AcqRel) {
                        EREQ[slot].boost_prio.store(0, Ordering::Relaxed);
                        EREQ[slot].boost_uclamp.store(0, Ordering::Relaxed);
                        if el0_pager_boost_hint().is_active() {
                            refresh_el0_pager_boost_hint();
                        }
                        berry_sched::wake_matching(
                            &EOVERFLOW_KEY as *const u8 as usize,
                            DPG_WAKE_BIT,
                        );
                    }
                    crate::klog!(
                        Warn,
                        "dpg supply_or_wait: pager watchdog: 到时醒而页已在（约 {}s 停顿）far={:#x} asid={}",
                        PAGER_WATCHDOG_SECS,
                        far,
                        asid
                    );
                    true
                } else {
                    EREQ[slot].boost_prio.store(0, Ordering::Relaxed);
                    EREQ[slot].boost_uclamp.store(0, Ordering::Relaxed);
                    EREQ[slot].armed.store(false, Ordering::Release);
                    if el0_pager_boost_hint().is_active() {
                        refresh_el0_pager_boost_hint();
                    }
                    berry_sched::wake_matching(
                        &EOVERFLOW_KEY as *const u8 as usize,
                        DPG_WAKE_BIT,
                    );
                    PREFAULT_WD_FIRED.fetch_add(1, Ordering::Relaxed);
                    PREFAULT_WD_ASID.store(asid, Ordering::Relaxed);
                    PREFAULT_WD_FAR.store(far as u64, Ordering::Relaxed);
                    crate::klog!(
                        Warn,
                        "prefault: pager watchdog fired nr={:#x} far={:#x} asid={} task={}",
                        nr,
                        far,
                        asid,
                        berry_sched::current_task_name()
                            .and_then(|n| core::str::from_utf8(n).ok())
                            .unwrap_or("?")
                    );
                    false
                }
            }
            berry_sched::WakeReason::Pending => true,
        };
        depth_exit();
        if !go_on {
            return false;
        }
    }
}

/// 入口预缺页的看门狗到时计数（自起机累计；ktest 钉板读回，串口点名行的机读对账）。
static PREFAULT_WD_FIRED: AtomicU32 = AtomicU32::new(0);
/// 最近一次看门狗到时的地址空间与地址（ktest 钉板据此查那一槽确已放掉）。
static PREFAULT_WD_ASID: AtomicU16 = AtomicU16::new(0);
static PREFAULT_WD_FAR: AtomicU64 = AtomicU64::new(0);
/// 入口预缺页的重试帽尽计数（同上）。
static PREFAULT_GAVE_UP: AtomicU32 = AtomicU32::new(0);

/// ktest 读回：入口预缺页看门狗到时次数。
pub(crate) fn prefault_watchdog_fired() -> u32 {
    PREFAULT_WD_FIRED.load(Ordering::Relaxed)
}

/// ktest 读回：最近一次看门狗到时的 `(asid, far)`。
pub(crate) fn prefault_watchdog_site() -> (u16, u64) {
    (PREFAULT_WD_ASID.load(Ordering::Relaxed), PREFAULT_WD_FAR.load(Ordering::Relaxed))
}

/// ktest 读回：入口预缺页重试帽尽次数。
pub(crate) fn prefault_gave_up() -> u32 {
    PREFAULT_GAVE_UP.load(Ordering::Relaxed)
}

/// ktest 读回：请求池里有没有武装着的 `(asid, far)` 槽（看门狗到时臂须把那一槽放掉）。
pub(crate) fn ktest_slot_armed(asid: u16, far: u64) -> bool {
    (0..EREQ_SLOTS).any(|i| {
        EREQ[i].armed.load(Ordering::Relaxed)
            && EREQ[i].asid.load(Ordering::Relaxed) == asid
            && EREQ[i].far.load(Ordering::Relaxed) == far
    })
}


// ---- 0x21 面小件（syscall.rs `sys_pager_supply_pages` 用；键/槽私有，经
// 函数面外借——SVC 面不触裸键纪律）----

/// `el0_take_for` 三态返回（X-5 错配消耗舞修刀：「全局取最低位」改属主
/// 过滤取——错配窗让位不消费）。
pub(crate) enum El0Take {
    /// 属主匹配槽已消费（`(far, asid, slot)`）——供给毕经
    /// [`el0_wake_faulter`] 定向唤本槽。
    Supplied { far: usize, asid: u16, slot: usize },
    /// 池有武装槽但无一属主匹配 `vd`——**零消费零唤醒**（老形此局消费他槽
    /// → 身份验 -EINVAL + 槽已耗 + 他槽 faulter 恒唤重臂 = 舞不收敛根因）。
    NoneForVd,
    /// 全池空（无武装槽）——pager 睡 EL0 pager 键。
    PoolEmpty,
}

/// 属主过滤取武装请求（X-5 改形：`el0_take` 全局取最低位 → `el0_take_for(vd)`
/// 只取**属主匹配** vd 的最低索引 armed 槽）——**KL 窗内**调用（0x21/0x23
/// SVC 类 KL 在身；探针写点同在 KL 窗——改形保持同窗）。互斥依托 **KL 全谱
/// 锁**非「单核」（G4-2 修批 C3 改口：SMP 下跨核探针写者与 0x21 读者被 KL
/// 串行——smoke-smp 跨核供给已实发，「单核屏蔽」论证退役，防 G4-3 误放宽）。
///
/// **W3-Q24**：本函数的判定律（属主过滤取三态 + 孤儿槽 GC 臂 + any_armed
/// 语义）单源钉板在 `berry-dpgface::take_for`（host 表驱动 20 测）；本
/// 实现为其原子池投影（EREQ 直扫 + swap 消费——机械与判定同体故不整段
/// 搬移，判定结构逐字对齐 dpgface 测试锚点）。
///
/// 扫 `0..EREQ_SLOTS`：对每个武装槽解析属主（`vmar::demand_root(asid)` →
/// `demand_region_at(far)` 得 rvmo，与 vd 指针比对——供给体身份验同口径：
/// rvmo 经 demand 钉活、vd 经调用方 retain 活，双活对象同址即同体）；首个
/// 匹配槽 swap(false, Acquire) 消费（latch 习语同 `dpg_pager`；消费即放槽
/// 恒唤溢出 convoy——池满等待者重扫认领，无等待者即无操作），返回
/// [`El0Take::Supplied`]；有武装槽但无一匹配 → [`El0Take::NoneForVd`]
/// （不消费任何槽、不 wake 任何 faulter——调用方 -EINVAL 让位）；全池空
/// → [`El0Take::PoolEmpty`]。解析失败槽（demand_root None / 区间 miss）
/// = **孤儿槽 GC 臂**（非「理论不可达」：armed 钉只保 demand VMO 不放，
/// 不保区间在册——跨窗 `sys_vmar_unmap` 摘区间 / `Vmar::Drop` 注销登记 /
/// faulter 所属进程被杀，三路都留死臂且无人取；老形错配烧槽是它的意外
/// GC，过滤取后无烧 → 死臂囤池即漏。此臂恢复 GC：消费 + 定向唤本槽
/// faulter〔活者重 fault 走区间 miss kill 链；死者无等待者即无操作〕+
/// 放槽唤溢出 convoy + 续扫；不置 any_armed（消费后池态如实）。）
pub(crate) fn el0_take_for(vd: *mut Vmo) -> El0Take {
    let mut any_armed = false;
    for (i, s) in EREQ.iter().enumerate() {
        if !s.armed.load(Ordering::Acquire) {
            continue;
        }
        let far = s.far.load(Ordering::Relaxed) as usize;
        let asid = s.asid.load(Ordering::Relaxed);
        let owner = match vmar::demand_root(asid) {
            // SAFETY: root = KL 窗内查得（本函数 KL 契约——窗内查得即窗内
            // 活，注销与对象释放同窗互斥，0x21 供给窗同口径）；region 查只读。
            Some(root) => match unsafe { (*root).demand_region_at(far) } {
                Some((rvmo, _, _)) => Some(rvmo),
                None => None,
            },
            None => None,
        };
        match owner {
            // 合法他窗（属主在册且非本 vd）——让位面：跳过，不消费不唤醒。
            Some(o) if o != vd => {
                any_armed = true;
                continue;
            }
            // 孤儿槽（GC 臂，详函数注）：消费 + 定向唤本槽 faulter（空
            // SLEEPQ = 无操作）+ 放槽唤溢出 convoy + 续扫——非本 vd 窗，
            // 不置 any_armed（消费后池态如实：无他臂则 PoolEmpty）。
            None => {
                if s.armed.swap(false, Ordering::Acquire) {
                    s.boost_prio.store(0, Ordering::Relaxed);
                    s.boost_uclamp.store(0, Ordering::Relaxed);
                    if el0_pager_boost_hint().is_active() {
                        refresh_el0_pager_boost_hint();
                    }
                    el0_wake_faulter(i);
                    berry_sched::wake_matching(
                        &EOVERFLOW_KEY as *const u8 as usize,
                        DPG_WAKE_BIT,
                    );
                }
                continue;
            }
            // 属主匹配（Some(vd)）——落出 match 走下方消费。
            Some(_) => {}
        }
        // 消费（swap(false, Acquire) latch 收口——KL 串行下 load(true) 后无人
        // 可抢先；false 臂 = KL 契约破的防御跳过，零 panic 零半态）。
        if !s.armed.swap(false, Ordering::Acquire) {
            continue;
        }
        let slot_boost = PagerBoostHint {
            prio: s.boost_prio.swap(0, Ordering::Relaxed),
            uclamp_min: s.boost_uclamp.swap(0, Ordering::Relaxed),
        };
        if slot_boost.is_active() || el0_pager_boost_hint().is_active() {
            let remain = refresh_el0_pager_boost_hint();
            let eff = PagerBoostHint {
                prio: slot_boost.prio.max(remain.prio),
                uclamp_min: slot_boost.uclamp_min.max(remain.uclamp_min),
            };
            if eff.is_active() {
                apply_current_pager_boost(eff);
                EL0_PAGER_BOOST_ACTIVE.store(true, Ordering::Relaxed);
            }
        }
        berry_sched::wake_matching(&EOVERFLOW_KEY as *const u8 as usize, DPG_WAKE_BIT);
        return El0Take::Supplied { far, asid, slot: i };
    }
    if any_armed {
        El0Take::NoneForVd
    } else {
        El0Take::PoolEmpty
    }
}

/// ktest 装配面：直接武装一个 EL0 请求槽（X-5 过滤取用例专用——复刻
/// [`probe_el0`] 的武装动作，绕过异常上下文；ktest 在 `sched::init` 前跑、
/// 池零占用零 pager/faulter 在飞，无干扰面）。返回认领槽号。
pub(crate) fn ktest_arm_el0(far: usize, asid: u16) -> usize {
    let i = (0..EREQ_SLOTS)
        .find(|i| !EREQ[*i].armed.load(Ordering::Relaxed))
        .expect("dpg: ktest_arm_el0 池满（ktest 独占池——容量用例满装后须先 take 放槽）");
    EREQ[i].far.store(far as u64, Ordering::Relaxed);
    EREQ[i].asid.store(asid, Ordering::Relaxed);
    EREQ[i].boost_prio.store(0, Ordering::Relaxed);
    EREQ[i].boost_uclamp.store(0, Ordering::Relaxed);
    EREQ[i].armed.store(true, Ordering::Release);
    i
}

/// EL0 pager 等待键（0x21 阻塞收货的睡点）。
pub(crate) fn el0_pager_key() -> usize {
    &EPAGER_KEY as *const u8 as usize
}

/// 唤本槽 EL0 faulter（B 刀键化：**定向唤**——单槽单键，N-1 广播错醒
/// 清零；0x21 出口恒唤语义不变：成功 = eret 命中新叶；失败 = 重试再
/// fault 再认领，pager 重调 0x21 自愈；不再调 = 看门狗到时走杀链〔§5-⑤ 永久阻塞裁决 K9 起退役〕）。
pub(crate) fn el0_wake_faulter(slot: usize) {
    berry_sched::wake_matching(&EFAULT_KEYS[slot] as *const u8 as usize, DPG_WAKE_BIT);
    // Scheduler v2.0 Wave 3+4：若本 EL0 pager 正持有由紧急 faulter 触发的临时
    // 延迟隔离 boost，则在唤醒 faulter 后、调用方 `try_preempt()` 之前按剩余
    // 待处理请求复原（无剩余紧急槽时落回本任务基础优先级，保证高优 faulter 立即直切）。
    if EL0_PAGER_BOOST_ACTIVE.load(Ordering::Relaxed) {
        let remain = el0_pager_boost_hint();
        if !remain.is_active() {
            EL0_PAGER_BOOST_ACTIVE.store(false, Ordering::Relaxed);
        }
        restore_current_pager_boost(remain);
    }
}

/// 0x21 源拷贝缓冲（4K 静态：ADR #9 零分配 + SVC 栈预算）。独占窗 = 调用方
/// KL 持有期——跨核 0x21 供给者被 KL 全谱锁串行（**非「单核」论证**，G4-2
/// 修批 C3 改口；无重入面：KL 窗内不重入 SVC）。
static mut SUPPLY_BUF: [u8; PAGE_SIZE] = [0; PAGE_SIZE];

/// 借源拷贝缓冲（独占窗 = 调用方 KL 持有期）。
pub(crate) fn supply_buf() -> &'static mut [u8] {
    // SAFETY: 仅 sys_pager_supply_pages KL 窗内借用；跨核借用者被 KL 串行
    //（互斥面 = KL 全谱锁，见 SUPPLY_BUF 注释——单核论证已退役）。
    unsafe { &mut *core::ptr::addr_of_mut!(SUPPLY_BUF) }
}

/// 测试 pager（内核态首形）：poll-first 收请求 → 供给 → 唤 faulter → 回睡。
extern "C" fn dpg_pager(_arg: usize) -> ! {
    loop {
        hal::kern_lock::klock_enter();
        // poll-first（f4 F1 纪律）：swap 取走请求——查见即直取，未查见才睡
        //（查位与入队同 KL 窗，无丢唤醒窗）。
        let armed = REQ_ARMED.swap(false, Ordering::Acquire);
        if !armed {
            // 若唤醒时施加了临时延迟隔离 boost 但请求已被竞争消费，休眠前先复原防泄漏。
            restore_current_pager_boost(PagerBoostHint::NONE);
            // block_current 返回已重取 KL（soakmon 包络同款）——醒后同窗
            // 续环再 poll（虚醒/位锁存均被下一轮 swap 收割）。
            let _ = berry_sched::block_current(
                &PAGER_KEY as *const u8 as usize,
                DPG_WAKE_BIT,
                u64::MAX,
            );
            hal::kern_lock::klock_exit();
            continue;
        }
        // Scheduler v2.0 Wave 3+4：消费本次 EL1 请求携带的延迟隔离 boost 提示。
        let boost = PagerBoostHint {
            prio: REQ_BOOST_PRIO.swap(0, Ordering::Relaxed),
            uclamp_min: REQ_BOOST_UCLAMP.swap(0, Ordering::Relaxed),
        };
        if boost.is_active() {
            apply_current_pager_boost(boost);
        }
        // 看门狗探针钩子①（常规靴恒 false）：扣住——取走请求不供给。
        if HOLD_PAGER.load(Ordering::Relaxed) {
            if boost.is_active() {
                restore_current_pager_boost(PagerBoostHint::NONE);
            }
            hal::kern_lock::klock_exit();
            continue;
        }
        // 供给段自耗时起算（F8 归因面）：从取走请求记到 magic 写毕——pager
        // 排队等 CPU 的时间在此之前，不计入。
        let svc_t0 = hal::timer::cntvct();
        let far = REQ_FAR.load(Ordering::Relaxed) as usize;
        let asid = REQ_ASID.load(Ordering::Relaxed);
        // 供给链全 KL 窗内（SVC vmar_map 同构：pt_lock 嵌 KL 正序；帧经第 5 层
        // `ALLOC_LOCK`，PT → ALLOC 正序）——G4-2 的 0x21 SVC 面即把本窗搬进 syscall 派发。
        // expect 保留（G4-2 修批后改据）：本 pager 服务的 faulter AS = dpg::
        // init 的 boot 装配（Box::leak 永不 Drop → 该登记永不注销）；且本点
        // 在 KL 窗内 fresh 查——窗内查得即窗内活（注销/释放同窗互斥）。
        let root = vmar::demand_root(asid)
            .expect("dpg_pager: asid 反查失败（boot 装配 AS 恒登记——Box::leak 永不 Drop）");
        let (vmo, vmo_off, base) = unsafe { (*root).demand_region_at(far) }
            .expect("dpg_pager: 请求 VA 已不在 demand 区间（unmap 竞窗）");
        let va = far & !(PAGE_SIZE - 1);
        unsafe { (*root).supply_page_global(va) }
            .expect("dpg_pager: supply_page_global 失败（帧耗尽/建表失败——fail loud）");
        // 数据面：供给页是清零页——写 magic（经 VMO direct map 写路径；
        // faulter 经其 VA 读同 PA——跨核可见性 = 供给窗 dsb ish + tlbi/
        // broadcast 在场〔supply_page_global 链〕，KL 全谱串行同 C3 口径）。
        let off = vmo_off + (va - base);
        // SAFETY: Region 的 vmo 指针有效性 = init 泄漏持有（boot 装配恒活）
        // × demand 钉防线（G4-2 修批——handle 层销毁拒面第二分量）双保险。
        unsafe { (*vmo).write(off, &DPG_MAGIC.to_le_bytes()) }
            .expect("dpg_pager: 写 magic 失败（供给页未提交？）");
        SUPPLY_CYC.fetch_add(hal::timer::cntvct().wrapping_sub(svc_t0), Ordering::Relaxed);
        // 供给毕唤 faulter（KL 窗内 SQ 嵌套 = SVC 同构）。看门狗探针钩子②
        //（常规靴恒 false）：供给但不唤醒。
        if !SKIP_WAKE.load(Ordering::Relaxed) {
            berry_sched::wake_matching(&FAULT_KEY as *const u8 as usize, DPG_WAKE_BIT);
        }
        // 在 `try_preempt()` 之前解除本次请求的临时 boost，确保高优 faulter 立即直切。
        if boost.is_active() {
            restore_current_pager_boost(PagerBoostHint::NONE);
        }
        // P0-1 线1d fastpath 直切：唤醒只入环不抢占——被唤 faulter eff
        // 严格更高时立即直切（seL4 direct switch 的 dpg 形，IPC 4-4
        // fastpath 同款参照）。KL 窗内可安全切走：klock_enter 即
        // svc_enter_class(ALL) 记账 held 位，try_preempt 舞蹈
        //（klock_release_switch）按位放锁/切回重取——与本函数睡 PAGER_KEY
        // 的 block_current 同一舞蹈（KL 窗内切换的既有先例）；供给临界段
        //（supply_page_global + magic 写）已在唤醒点前收口，直切不打断锁窗口。
        // 同层 FIFO 不插队（严格更高才切，§A43）；sched::init 前 CURRENT
        // null 早退（ktest 护栏内置）。W3-Q59：直切判序三门（null 护栏/
        // 出选门控〔幻影出选防线——无严格更高不 pick；机会一②
        // （2026-11-17）起 sched 物理面 = Fair::pick_next_if_above（W3-Q93
        // 终形）单圈带门出选，旧 has_eff_above 探峰已退役〕/严格更高才切）+ 本供给链收口序（SupplyPage→MagicWrite→Wake→
        // TryPreempt→KlockExit）host 钉板 berry_dpgface::fastpath——
        // 判序律单源可测；sched 物理臂零改动（消费点锚）。
        berry_sched::try_preempt();
        hal::kern_lock::klock_exit();
    }
}

/// faulter（内核任务，自带 AS）：首触 demand VA = 缺页 → 闭环 → 重试读到
/// pager 写入的 magic → 打 `DPG ok` 关卡标记（smoke 裸相第 28 标记）。
extern "C" fn dpg_faulter(_arg: usize) -> ! {
    // SAFETY: 读自身 AS 的 demand 页（供给前无翻译——本读即断言「缺页 →
    // 供给 → 重试」全链；错值非安全问题是正确性问题）。
    let v = unsafe { core::ptr::read_volatile(DEMAND_VA as *const u64) };
    assert_eq!(
        v, DPG_MAGIC,
        "dpg_faulter: demand 页内容非 pager 供给值（供给链破损）"
    );
    // AM-2 台账端到端自证（真实路径零污染）：本读经 probe 睡醒一轮，台账
    // 必已记一笔（n≥1 且 cyc>0——pager 供给往返 ≥数千指令，cntvct 增量
    // 非零确定性成立）——零值即插桩/记账路径破损，fail loud 不假绿。
    // EL0 臂（记时点②③）无内核侧独立断言：随 svcmgr 供给链 smoke 面覆盖。
    assert!(
        crate::telemetry::dpg_stall_n_total() >= 1
            && crate::telemetry::dpg_stall_cyc_total() > 0,
        "dpg_faulter: 等页停顿台账零值（AM-2 插桩破损——probe 睡醒未记账）"
    );
    hal::kern_lock::with_print_lock(|| {
        hal::uart_puts(b"DPG ok\n");
        // G4-3 深度活证（草案 §3「递归不爆」观测面；非 markers 数组——
        // smoke 零漂移）：正常链峰值恒 1（dp=0 即探针没跑 = 假绿）。
        hal::uart_puts(b"DPG dm=");
        hal::uart_put_dec(DEPTH_MAX.load(Ordering::Relaxed) as u64);
        hal::uart_puts(b"\n");
    });
    FAULTER_DONE.store(true, Ordering::Relaxed);
    // 自证毕停泊（v1 任务不退出——sleeper 族 park 形；DONE 键无人唤醒）。
    hal::kern_lock::klock_enter();
    let _ = berry_sched::block_current(
        &DONE_KEY as *const u8 as usize,
        DPG_WAKE_BIT,
        u64::MAX,
    );
    unreachable!("dpg_faulter: 停泊键被唤醒（唤醒面越界）")
}

// ---- AM-2b 真链路自验臂（载形乙：boot 后任务——AM2B-K 合成臂的姊妹刀）----
//
// AM2B-K（ktest `test_am2b_pressure`）以 `dpg_win_ktest_inject` 直灌窗口累计
// 验机制面（判阈/清零重启/出口置位/真 SVC 清位），但 Σcyc 非真路径产出。
// 本臂补**真链**：`dpg_press`（dpg 自验族第三成员，dpg_faulter 同款
// spawn_as 自带 AS + 多页 demand 区间）首触 = 真缺页 → `probe` 睡 FAULT_KEY
// 等 dpg_pager 真供给（真停顿）→ `dpg_stall_note` 真计值 → note 点惰性翻卷
// 真折卷 → 跨阈经 boot 注册的 PRESSURE_OUTLET 真置压力 Event 用户位
// 1<<40——全链无一处直灌。消费面同真：`object_wait_one` 收位 /
// `object_signal` 清位 / close 全走真 SVC 派发（waker2/pi_server 的 EL1 真
// SVC 先例；handle = boot 期经 `am2b_pressure_ktest_handle` 插取 bootstrap
// 表——ktest 收场 drain 后的 boot 稳定窗，此后无 drain 作废面）。
//
// 为何 boot 任务而非 ktest 用例（载形甲/乙论证）：真停顿 = `block_current`
// 等 pager 供给，需调度器在飞——ktest 先于 sched::init 跑（main.rs 序），
// 造不了真等待；载形甲（ktest 内手动模拟探针等待路径）= 换一种直灌，弃。
// dpg_faulter 同族 spawn 形（sched::init 后真跑）是现成载体——本臂即其
// 多页扩形。
//
// 时序标定（判据量：θ_p·W = win/10 ≈ 437K 周期 @62.5MHz/70ms 窗；单页供给
// 停顿邻 BENCHWAKE p50≈2K 周期量级——距阈 >20× 裕量，实测随负载漂移故臂
// 内一切判据取台账实测值非编译期拍脑袋）：
// - **净场**：入场静默门（dpg 计值流 n 一窗稳定 = boot 期 EL0 平像装载风暴
//   退坡）→ 真 SVC 清位 → 窗冲洗（残段累计翻卷再置位则再清，至一次折卷后
//   位面归零——dpg_faulter 首缺页早窗 RQ 等待可逹数 slice ≥ θ_p·W，其真
//   置位属真压力语义，冲洗消费掉而非否定）。
// - **前向臂（达压）**：连续缺页真供给等待，累计段目标 Δ台账 ≥ 2×θ_p·W
//   （余量对「折卷吃掉前段累计」的时序形态）→ 睡 ≥ 窗长（deadline 与窗龄
//   同为 CNTVCT 域绝对值，醒只迟不早 → 窗必过期）→ 再缺一页：其 note 必
//   折卷，判 [尾段累计] ≥ θ_p·W → 位必置。停顿占空比 ∈ [θ_p, 2θ_p) 时
//   累计段内自然折卷先置位（每页复查位面早出）；占空比 < θ_p = 真缺页
//   结构性不可达压 → 页预算耗尽 panic loud（θ_p/供给速度标定漂移，重校
//   需求不假绿）。
// - **反向臂（不误报）**：净场少量单页缺页（3+1 页，停顿 Σ 远低于阈）→
//   位不置。前提断言面 = 自证缺页供给自耗时 Σs（pager 取走请求到供给毕——
//   外来计值停顿与 pager、faulter 排队等 CPU 的时间都混不进；F8 起）：
//   Σs ≥ θ_p·W = 少量缺页即达压——θ_p 误报判据前提破 panic loud；位置而
//   Σs < 阈 = 外来真停顿或排队等 CPU 混入（非供给标定漂移）——清位静默
//   重试，耗尽则观测行 x=N 记软轮不 panic（忙相 attribution 结构性不可得，
//   杀之即错杀）。墙钟 Σw 仍随 ok 行打印（w=），只作观测。
//   无 CPU 争用的单核净场 x=0 全严格形态（实跑锚点：n≈244-251、
//   c≈880-887K、r≈26-65K << θ_p·W=437.5K）；带 EL0 舰队时排队等 CPU
//   可合法计软轮（F8 第六形态）。**SMP 形例外（AM-2e）**：Σs 阈前提仅
//   单核成立——多消费者形态下 wall 结构性混入外来排队等待
//   （KL/调度器共享管道），硬 panic 降软（详 ⑤ 块注）。

/// 压力自验 demand 区间基 VA（本任务私有 AS——与 dpg_faulter 的 DEMAND_VA
/// 同址异 AS，互不可见）。
const PRESS_VA: usize = 0x1000;

/// 压力自验页数 = 帧预算 4MB（128M 机型 3%）。单页停顿 1K~200K 周期宽谱
/// 下前向臂一轮累计段（2×θ_p·W = 875K）至多 ~875 缺页；耗尽即 panic
/// loud——重校本常量或 θ_p（非静默截断）。
const PRESS_PAGES: usize = 1024;

/// 前向臂累计段目标倍率：Δ台账 ≥ `PRESS_TGT_MULT`×θ_p·W 才进触发段
/// （判阈 θ_p 的双倍余量——折卷吃掉前段累计的形态下被判窗仍 ≥ 阈）。
const PRESS_TGT_MULT: u64 = 2;

/// 静默门轮帽 / 窗冲洗轮帽 / 反向臂污染重试帽（各轮内不收敛的 loud 或
/// 记账出口，见各处注释）。
const PRESS_QUIET_CAP: u32 = 8;
const PRESS_FLUSH_ROUNDS: u32 = 4;
const PRESS_REV_RETRIES: u32 = 3;

/// 前向臂软重试帽（位被外来 EL0 真压力搬运出的轮次——清位重冲再自证；
/// 耗尽记账 x 不 panic：忙相 attribution 结构性不可得，位语义本身正确）。
const PRESS_FWD_TRIES: u32 = 3;

/// 反向臂缺页数（少量单页——远低于阈的自证停顿样本；另 +1 触发页）。
const PRESS_REV_FAULTS: u32 = 3;

/// dpg_press 停泊键（自证毕 park——dpg_faulter 的 DONE_KEY 同形）。
static PRESS_DONE_KEY: u8 = 0;

/// 纯超时真睡眠（sleeper 路径 1 'T' 形：obj=0/signals=0 无信号匹配面，
/// 醒因恒 Timeout；`cyc` = CNTVCT 周期数，绝对 deadline——醒只迟不早）。
fn press_sleep(cyc: u64) {
    let deadline = hal::timer::cntvct().wrapping_add(cyc);
    hal::kern_lock::klock_enter();
    let r = berry_sched::block_current(0, 0, deadline);
    hal::kern_lock::klock_exit();
    assert!(
        matches!(r, berry_sched::WakeReason::Timeout),
        "dpg_press: 睡眠醒因非 Timeout（obj=0/位 0 无匹配面——唤醒面越界）"
    );
}

/// 触一页真缺页：读未供给页 → D-abort → `probe` 睡 FAULT_KEY 等 pager 供给
/// → eret 重试读到 magic（dpg_faulter 首触同链；供给竞窗自愈 = eret 重试
/// 再 fault 再武装，读返回即已闭环；K9 起睡限为看门狗——pager 挂死到时醒
/// 仍缺页才致命停机）。错值非安全问题是正确性问题。
/// 返回**本页缺页往返墙钟**（t1−t0，CNTVCT 周期）——stall ≤ wall 的自有
/// 可测上界：外来**计值**停顿（他者 probe 的台账笔）混不进来。用途：前向臂
/// 严格/软的分类量（`wall >= θ`），反向臂只作 `wall < θ` 软条件——F8 起反向
/// 臂的归因面是供给自耗时 Σs（[`supply_cyc_total`]）。wall 不是供给停顿的
/// 近似：单核下 pager 取走前排到上 CPU、供给毕唤后本者排到上 CPU，两段都进
/// wall 与台账笔而不进 Σs（F8 第六形态，详反向臂块注）；wall 只在无 CPU
/// 争用的场近似供给停顿。**例外（AM-2e SMP 形，详 ⑤ 块注）**：多消费者
/// 形态下排队等待结构性计入 wall——probe 二段 KL 自旋（TTAS 无公平）+ pager
/// 唤醒→上 CPU 迟延 + pager 供给窗 KL 争用 + 醒后重取 KL，全排在对核 0x21
/// 供给窗（4K 拷贝整窗持 KL）与双核舰队之后。
fn press_touch(idx: usize) -> u64 {
    let va = PRESS_VA + idx * PAGE_SIZE;
    let t0 = hal::timer::cntvct();
    // SAFETY: 读自身 AS 的 demand 页（未供给 = 翻译缺页 → probe 闭环）。
    let v = unsafe { core::ptr::read_volatile(va as *const u64) };
    let t1 = hal::timer::cntvct();
    assert_eq!(
        v, DPG_MAGIC,
        "dpg_press: 第 {} 页非 pager 供给值（供给链破损）",
        idx
    );
    t1.wrapping_sub(t0)
}

/// 真 SVC 清压力位（am 消费置位后自清位同路径——AM2B-K 先例：SIGNAL 右
/// 门控 + 高 32 位用户位面 + 真 EL1 派发全链）。
fn press_svc_clear(h: u32, partial: u64, what: &str) {
    use crate::syscall::NR_OBJECT_SIGNAL;
    assert_eq!(
        crate::ktest::svc6(
            NR_OBJECT_SIGNAL as u64,
            h as u64,
            partial,
            0,
            0,
            0,
            0
        ),
        0,
        "dpg_press: object_signal 清位须成功（{}——SIGNAL 右 + 高 32 位用户位面）",
        what
    );
}

/// 静默门：dpg 计值流 n 一窗（win 周期）零增 = 供给面静默（boot 期 EL0
/// 平像装载风暴退坡判据）。帽 `cap` 轮不静默也放行——静默只被反向臂的
/// 「被判窗只含自证停顿」需要；前向臂对并发停顿不敏感（外来 Σ 只助跨阈）。
/// 返 bool 只交出已测得的净场信息：静默窗观察到 = true、帽轮耗尽仍不静默
/// = false（放行行为不变——F7 反向臂断言第四软臂的判据源）。
fn press_quiesce(win: u64, cap: u32) -> bool {
    let mut n0 = crate::telemetry::dpg_stall_n_total();
    for _ in 0..cap {
        press_sleep(win);
        let n1 = crate::telemetry::dpg_stall_n_total();
        if n1 == n0 {
            return true;
        }
        n0 = n1;
    }
    false
}

/// 窗冲洗至净场：重复 [睡 ≥ 窗长 → 缺一页（其 note 必折卷，判当前窗残段
/// 累计）] 至一次折卷后位面归零——此刻窗起点钉在该页 note、Σ=0，此后被判
/// 窗只含其后停顿（前向臂开场净场 + 反向臂前置净场共用）。再置位则清位
/// 重冲；轮帽耗尽返 false（**不 panic**：rootfs 等忙相外来 EL0 停顿可真
/// 跨阈——位语义正确，净场不可得由调用方软路径记账，非标定破损）。
fn press_flush(win: u64, partial: u64, h: u32, page: &mut usize) -> bool {
    for _ in 0..PRESS_FLUSH_ROUNDS {
        assert!(*page < PRESS_PAGES, "dpg_press: 冲洗页预算耗尽");
        press_sleep(win + win / 4);
        press_touch(*page);
        *page += 1;
        if crate::am2b_pressure_bits() & partial == 0 {
            return true;
        }
        press_svc_clear(h, partial, "冲洗轮");
    }
    false
}

/// K9 看门狗两样本自证（探针模式——boot 门控，跑完即停机，不入常规靴）。
///
/// 样本 1（良性到时臂——丢唤醒自愈面）：pager 供给但**不唤醒**（钩子②）→
/// 本者睡到 [`PAGER_WATCHDOG_SECS`] 到时醒 → 探针重验页表叶在 → 返 true →
/// eret 重试读到 magic；断言续行不早于到时。
/// 样本 2（挂死到时臂——fail loud 面）：扣住 pager（钩子①，取走请求不供给）
/// → 缺页 → 到时醒 → 仍缺页 → 错误行 + false → trap.rs 致命异常转储与停机
///（**预期终点**）。样本 2 的读若返回 = 钩子失效或到时臂未触发——panic。
/// 时长 = 两个看门狗时限——只供人工门控靴与取证，不进 smoke。
fn wdprobe_run() -> ! {
    let freq = hal::timer::cntfrq();
    let wd = freq.saturating_mul(PAGER_WATCHDOG_SECS);
    // 先等 `dpg_faulter` 自证毕（spawn 序 pager、faulter、press——出选次序不
    // 保证 press 后上 CPU）：钩子②会让 faulter 的首触也睡满一个看门狗时限，
    // 三靴实测都是 faulter 先闭环，把这份隐含顺序钉成条件（10ms 一询）。
    let mut waited_done = 0u32;
    while !FAULTER_DONE.load(Ordering::Relaxed) {
        assert!(
            waited_done < 3000,
            "wdprobe: dpg_faulter 30s 内未自证毕（DPG ok 未打——供给链破损）"
        );
        press_sleep(freq / 100);
        waited_done += 1;
    }
    assert!(
        !REQ_ARMED.load(Ordering::Acquire),
        "wdprobe: 入场时 EL1 请求槽仍武装（faulter 的请求未闭环）"
    );
    SKIP_WAKE.store(true, Ordering::Relaxed);
    let t0 = hal::timer::cntvct();
    // SAFETY: 读自身 AS 的 demand 页（未供给 = 翻译缺页 → probe 闭环）。
    let v = unsafe { core::ptr::read_volatile(PRESS_VA as *const u64) };
    let waited = hal::timer::cntvct().wrapping_sub(t0);
    SKIP_WAKE.store(false, Ordering::Relaxed);
    assert_eq!(
        v, DPG_MAGIC,
        "wdprobe: 样本 1 重试读非供给值（良性到时臂未按预期返 true）"
    );
    // 到时后两个看门狗时限内必须续行（下界证睡到了到时，上界证到时臂真
    // 走通而非卡死在别处才被唤醒）。
    assert!(
        waited >= wd && waited < wd.saturating_mul(2),
        "wdprobe: 样本 1 须在到时后一个看门狗时限内续行（waited={}，时限={}）",
        waited,
        wd
    );
    crate::klog!(
        Info,
        "WDPG s1 ok waited={}（样本 1 良性到时臂：供给在而唤不到 → 到时醒重验页在 → 续行）",
        waited
    );
    HOLD_PAGER.store(true, Ordering::Relaxed);
    crate::klog!(
        Info,
        "WDPG hold on（样本 2：扣住 pager——预期 {}s 后看门狗到时仍缺页 → 致命停机）",
        PAGER_WATCHDOG_SECS
    );
    // SAFETY: 同上（另一未供给页）。
    let v2 = unsafe { core::ptr::read_volatile((PRESS_VA + PAGE_SIZE) as *const u64) };
    panic!(
        "wdprobe: 样本 2 读返回（值 {:#x}）——看门狗到时臂未触发或钩子①失效",
        v2
    )
}

/// AM-2b 真链路自验任务（spawn 形参照 dpg_faulter；arg = 压力 Event 的
/// bootstrap 表 handle——boot 插取，任务侧真 SVC 全链消费）。恒跑（同
/// dpg_faulter 形——dpg::init 无条件 spawn）；全过打**非标记观测行**
/// `DPGPRESS ok n= c= r= x= w= s=`（`DPG dm=` 族证据行——不进 markers.sh，
/// smoke canon 零漂移；n=前向臂缺页数 c=前向臂台账停顿周期 r=反向臂台账
/// 停顿周期 x=软轮数（外来停顿、排队等 CPU 等混入——无 CPU 争用的单核
/// 净场 x=0 全严格形态；带 EL0 舰队时排队等 CPU 可合法计软轮，F8；SMP 形
/// 另含共享管道排队延迟，AM-2e，详 ⑤ 块注）w=末轮反向臂自证缺页墙钟
/// s=末轮反向臂自证供给自耗时）。
extern "C" fn dpg_press(arg: usize) -> ! {
    use crate::syscall::{NR_CLOCK_READ, NR_HANDLE_CLOSE, NR_OBJECT_WAIT_ONE};
    use crate::telemetry;
    // K9 看门狗探针模式（boot 门控）：改跑两样本自证，不进 AM-2b 双臂。
    if WDPROBE.load(Ordering::Relaxed) {
        wdprobe_run();
    }
    let h = arg as u32;
    let partial = crate::am2b_partial_bit();
    assert_eq!(
        partial,
        1 << 40,
        "dpg_press: partial 位须 1<<40（裁决③——AM2B-K 同断言）"
    );
    let win = telemetry::dpg_win_len();
    assert!(win > 0, "dpg_press: boot 窗口长未换算（dpg_win_init 接线缺失）");
    let theta_w = win / 10; // θ_p·W（判据 Σcyc×100 ≥ W×θ_p 的等价单边）

    // ① 净场：静默门 → 真 SVC 清位（清掉 boot 期任何真置位）→ 窗冲洗
    //    （残段累计消费干净，前向臂被判窗不含 boot 残段）。
    press_quiesce(win, PRESS_QUIET_CAP);
    press_svc_clear(h, partial, "入场");
    assert_eq!(crate::am2b_pressure_bits(), 0, "dpg_press: 入场清位后位面须零");
    let mut page = 0usize;
    press_flush(win, partial, h, &mut page);

    // ②+③ 前向臂（达压）+ 真 wait 收位：多页连续供给等待 → 真计值 → 真折卷
    //    → 真置位 → am 消费形全链收位（poll-first 命中在席位即归，observed
    //    出满足集——真 SVC 等待面，非直读）。外来混入分类（忙相防错杀）：
    //    位置位时自证缺页墙钟 Σw ≥ θ_p·W = **严格过**（净场下被判窗以自证
    //    停顿为主——裸相恒此形态；分类量仍是墙钟——stall ≤ wall 的必要条件
    //    式，不做 Σs 归因：F8 形下自证页墙钟被等 CPU 撑大的位在此记成严格、
    //    在反向臂记成软轮，只损观测不出红）；Σw < θ_p·W = 外来 EL0 真压力搬运
    //    （位语义正确）——清位重冲软重试，耗尽记账 x 不 panic（忙相
    //    attribution 结构性不可得，杀之即错杀真压力）。硬 panic 仅一处：
    //    页预算耗尽而位从未置 = 真缺页结构性不可达压（占空比 < θ_p——
    //    供给停顿/θ_p 标定漂移，重校不假绿）。
    let (mut fwd_n, mut fwd_cyc) = (0u64, 0u64);
    let mut soft = 0u32;
    'fwd: for _ in 0..PRESS_FWD_TRIES {
        let attempt_base = telemetry::dpg_stall_cyc_total();
        let attempt_page0 = page;
        let mut wall = 0u64;
        // 累计段×触发段循环：累计段连续缺页至 Δ台账 ≥ PRESS_TGT_MULT×θ_p·W
        //（每页复查位面——段内自然折卷跨阈即出，占空比 ∈ [θ_p, 2θ_p) 形态）；
        // 触发段睡 ≥ 窗长（CNTVCT 同域绝对 deadline，醒只迟不早 → 窗必过期）
        // 后缺一页，其 note 必折卷判 [尾段累计 ≥ 2×θ_p·W] ≥ 阈 → 置位。
        let mut set = false;
        while !set {
            let seg_base = telemetry::dpg_stall_cyc_total();
            while telemetry::dpg_stall_cyc_total().wrapping_sub(seg_base)
                < PRESS_TGT_MULT * theta_w
            {
                assert!(
                    page < PRESS_PAGES,
                    "dpg_press: 前向臂页预算耗尽而位从未置（真停顿占空比 < θ_p——供给停顿标定漂移，重校 PRESS_PAGES/θ_p）"
                );
                wall = wall.wrapping_add(press_touch(page));
                page += 1;
                if crate::am2b_pressure_bits() & partial != 0 {
                    set = true;
                    break;
                }
            }
            if set {
                break;
            }
            assert!(page < PRESS_PAGES, "dpg_press: 前向臂触发页预算耗尽");
            press_sleep(win + win / 4);
            wall = wall.wrapping_add(press_touch(page));
            page += 1;
            if crate::am2b_pressure_bits() & partial != 0 {
                set = true;
            }
        }
        fwd_n = (page - attempt_page0) as u64;
        fwd_cyc = telemetry::dpg_stall_cyc_total().wrapping_sub(attempt_base);
        // ③ 真 wait 收位（趁位在席——每轮尝试的置位出口立即消费）。
        let mut now = 0u64;
        assert_eq!(
            crate::ktest::svc6(
                NR_CLOCK_READ as u64,
                0,
                core::ptr::addr_of_mut!(now) as u64,
                0,
                0,
                0,
                0
            ),
            0,
            "dpg_press: clock_read"
        );
        let mut observed = 0u64;
        assert_eq!(
            crate::ktest::svc6(
                NR_OBJECT_WAIT_ONE as u64,
                h as u64,
                partial,
                now + 5_000_000_000,
                core::ptr::addr_of_mut!(observed) as u64,
                0,
                0
            ),
            0,
            "dpg_press: object_wait_one 收位须成功（位在席 poll-first 即归——真 SVC 等待面）"
        );
        assert!(
            observed & partial != 0,
            "dpg_press: wait observed={:#x} 缺 1<<40（出口位面失联）",
            observed
        );
        press_svc_clear(h, partial, "前向臂毕");
        if wall >= theta_w {
            break 'fwd; // 严格过：自证缺页墙钟独跨阈（stall ≤ wall 的必要面）
        }
        // 软路径：位系外来搬运——清位重冲（下轮尝试）。
        soft += 1;
        press_flush(win, partial, h, &mut page);
    }

    // ④ 反向净场：前向臂尾段残留若 ≥ 阈，后续 note 折卷会再置位——冲洗至
    //    一次折卷后归零，反向臂被判窗起点即此（冲洗不敛不 panic：外来真
    //    压力下净场不可得，由反向臂软路径记账）。
    press_flush(win, partial, h, &mut page);

    // ⑤ 反向臂：净场少量单页缺页（远低于阈）→ 位不置。前提断言面 = 自证
    //    缺页供给自耗时 Σs（pager 取走请求到供给毕——外来计值停顿与
    //    pager、faulter 排队等 CPU 的时间混不进，F8 起；此前取墙钟 Σw）：
    //    位置而 Σs ≥
    //    θ_p·W = 少量缺页即达压——θ_p 误报判据前提破，panic loud；位置而
    //    Σs < 阈 = 外来真压力或排队等 CPU 混入——清位静默重试，耗尽
    //    记账 x 不 panic。
    //
    //    **SMP 多消费者形态降软（AM-2e，尸检 out/smoke-smp-fail.20261111-
    //    044141/050405.p1.log：Σ=9.69M/10.72M ≥ θ_p·W=437.5K——22-25×，
    //    2/5 复现、b0ac666 账本修后仍在）**：绝对阈前提「wall ≈ 自证停顿
    //    量级」在此形态结构性不成立——press 每页往返 wall 含 probe 二段
    //    KL 自旋（TTAS 无公平，kern_lock）+ dpg_pager 唤醒→上 CPU 迟延 +
    //    供给窗 KL 争用 + 醒后重取 KL，全在对核 svcmgr 0x21 供给窗（4K
    //    拷贝整窗持 KL；裸相 svcmgr 亦在飞——内嵌 userbins，尸检 panic
    //    前 ~15 行即 DPGS/DPGN 供给风暴 ok 行）与双核 waker/sleeper 舰队
    //    之后排队。这不是 dpg_pager 供给队列被他源挤占（EL0/EL1 面分槽
    //    分键，boot 后 EL1 请求者仅 press 一人）——共享管道是 KL 全谱锁
    //    与调度器：多消费者共享时自证/外来停顿不可分，attribution 结构性
    //    不可得（:727 同哲理的第三形态——外来**排队延迟**计入 wall）。
    //    尸检数字同带印证：同靴 BENCHWAKE p50=4096 而 max=13.1M/18.6M
    //    周期（环境级离群本就 10⁶-10⁷），p2 尾部成片 spin! bark = KL 长
    //    自旋活证；单核同舰队零发（锚点 r≈26-65K << 阈）= 前提仅单核
    //    独占静默场成立。故硬 panic 只留给单核形（标定漂移检测面保持）；
    //    SMP 形 wall 超阈与外来混入同走软路径（清位重冲 + x 记账），位
    //    语义与机制面（telemetry/θ_p/折卷）零改动。
    let mut rev_cyc = 0u64;
    let mut wall = 0u64; // 末轮反向臂自证缺页墙钟（ok 行 w= 打印口径，每轮清零）
    let mut supply = 0u64; // 末轮反向臂自证供给自耗时 Σs（ok 行 s= 打印口径，F8 归因面）
    for _ in 0..PRESS_REV_RETRIES {
        let quiet = press_quiesce(win, 4); // 净场复检（外来停顿退坡）；!quiet=供给面仍动
        let base = telemetry::dpg_stall_cyc_total();
        let sup_base = supply_cyc_total();
        wall = 0;
        for _ in 0..PRESS_REV_FAULTS {
            assert!(page < PRESS_PAGES, "dpg_press: 反向臂页预算耗尽");
            wall = wall.wrapping_add(press_touch(page));
            page += 1;
        }
        press_sleep(win + win / 4);
        assert!(page < PRESS_PAGES, "dpg_press: 反向臂触发页预算耗尽");
        wall = wall.wrapping_add(press_touch(page)); // note → 折卷判 [少量停顿] 窗
        page += 1;
        rev_cyc = telemetry::dpg_stall_cyc_total().wrapping_sub(base);
        supply = supply_cyc_total().wrapping_sub(sup_base);
        // 阳性对照：Σs 恒零时下方 `supply < θ` 恒真，硬 panic 面整体失效而全树
        // 无一处红。本轮 4 笔供给都在场（零值 = SUPPLY_CYC 插桩破损），且每笔
        // 供给窗落在对应 press_touch 的墙钟内（Σs ≤ Σw）。
        assert!(
            supply > 0 && supply <= wall,
            "dpg_press: 反向臂供给自耗时 Σs={}（墙钟 Σw={}）——零值或越出墙钟，SUPPLY_CYC 插桩破损",
            supply,
            wall
        );
        if crate::am2b_pressure_bits() & partial == 0 {
            break; // 位不置 = θ_p 不误报自证过
        }
        // 硬 panic 仅单核独占静默形（SMP 多消费者形态 wall 前提破——降软，
        // 详 ⑤ 块注；par_enabled = 副核上线面，与 smoke -smp 形态一致）。
        // F5（SMP-01 §3.5，2026-11-16）起第三形态降软：**带执法在飞**
        //（any_armed——utility 等 FairBand 槽武装）时单核也不再是静默场
        //——限流垄断者强制让点生效后，utility 带进入真实配额占空比
        //（quantum/期），每翻期整批解限（high_weight VD 重臂 = 回场优先）
        //，缺页供给墙钟被回场 Burst 合法推高（对角 A/B 实证：判据关
        // DPGPRESS ok / 判据开 Σ≥4×阈）。「wall ≈ 自证停顿量级」前提与
        // SMP 形同构性破——同走软路径（清位重冲 + x 记账），θ_p 语义零改动。
        // F6（2026-11-17）第四形态降软：**慢速宿主**——QEMU TCG/HVF 形
        // 下宿主执行速度远慢于标定环境，单页 pager 供给往返墙钟被环境性
        // 放大（实测 Σ=12.9-33M cyc vs 阈 437500 = 30-75×，bcts 两 run +
        // 本地 HVF 多跑同签名 panic；CI smoke 快速窗内 wall < 1× 阈
        // 不触发）。环境性放大与真标定漂移的区分 = 量级断层：供给链代码
        // 回归的漂移是常数级（2-10×），宿主慢速是整体执行速度级（30×+
        //，实证域 30-75× 与快速域 <1× 之间无重叠）——断层线取 10× 留
        // 三倍余量，其上视为环境性前提破走软路径（清位重冲 + x 记账
        //），其下保留单核静默形标定漂移检测，θ_p 语义与标定面零改动。
        // F6b（2026-11-17 晚修，BANDM4 判例连带）：断层线判据变量从 wall
        // 改 rev_cyc（Σ 口径）——wall 是自证页墙钟和，rev_cyc 是折卷窗内
        // 停顿累计（打印口径/环境放大语义面）；两变量在带执法在飞时解耦
        //（回场 Burst 把停顿塞进折卷窗但自证页本身跑得快——实测 wall 3×
        // / rev_cyc 12× 同时发生）。判据跟打印同变量，环境性放大按 Σ 判。
        // F7（2026-11-22，gui8-smoke 判例）第五形态降软：**服务 spawn 波
        // onset**——gui8 相位反向臂测量窗恰被服务 spawn 波罩住，装载页风暴
        // 把外来 EL0 停顿灌进折卷窗：同内核 rootfs 严格过（位不置、断言未
        // 评估 r=0.16θ，out/logs/run-rootfs-1795340121.log:252），gui8 位被
        // 外来置 + wall 3.7-3.8×θ 且 rev_cyc<10×θ（两 panic 日志
        // /tmp/gui8-smoke.4iwpt2qu、p6l9upj6 boot-a.log:281 同签名；挂账行
        // .agents/notes/implemented/2026-11-22-appspawn-TLS寄存器协议刀.md:34
        // ）——量级带 2-10× 内假阳与真漂移原理不可分，F6b 断层线判据不可用
        // ，唯一可分信号 = 结构性静默前提破：静默门帽轮耗尽仍不静默（
        // !quiet）= 供给面仍在动。同文件先例 press_flush 827-828「净场不可
        // 得不 panic」——走软路径（清位重冲 + x 记账），θ_p 语义与标定面零
        // 改动。
        // F8（2026-11-24，K9 落地刀程判例）第六形态降软：**排队等 CPU**——
        // pager 处理请求到供给毕只花数千周期，但供给前后排队等 CPU 的时间
        // 被台账整段吸收：pager 排在其他任务之后才上 CPU（队头阻塞），或
        // pager 供给毕唤醒本者后、同层早已就绪的任务先于本者上 CPU（判例：
        // EL0 `user_spawner` 独占 CPU 约 26 ms，其后 ponger/child/svcmgr/
        // console 依次轮转——它不是被 pager 的唤醒吵醒的：它只等 console 写
        // 端的 SIGNAL_WRITABLE，键与请求位同 FAULT_KEY 的唤醒都不相交，是
        // 唤醒前就在就绪环里）——本者续行时
        // 探针才落台账，位由自己的台账笔置起、墙钟同跨阈，旧判据（位置 ∧
        // 墙钟 ≥ 阈 即硬 panic）把它判成标定漂移。判据改按**供给自耗时**
        // Σs（pager 取走请求到供给毕，[`supply_cyc_total`] 读口）归因：
        // Σs ≥ 阈 = 少量缺页的供给时间自身达压（真标定漂移，硬 panic 面保
        // 持）；Σs < 阈而墙钟 ≥ 阈 = 超出部分是排队等 CPU（CPU 争用，非
        // 缺页供给）——与 F5 回场 Burst 同构，走软路径（清位重冲 + x 记账），
        // θ_p 语义与台账口径零改动。
        let slow_host = rev_cyc >= theta_w.saturating_mul(10);
        assert!(
            wall < theta_w
                || supply < theta_w
                || hal::smp::par_enabled()
                || berry_sched::any_armed()
                || slow_host
                || !quiet,
            "dpg_press: 反向臂自证缺页供给自耗时 Σs={}（墙钟 Σw={}）≥ θ_p·W={}（单核独占形：少量缺页即达压——单页供给停顿标定漂移，θ_p 误报判据前提破）",
            supply,
            wall,
            theta_w
        );
        soft += 1; // 外来真停顿或排队等 CPU 混入（单核 F8 形；SMP 形另含共享管道排队延迟）——清位重试
        press_svc_clear(h, partial, "反向臂外来轮");
    }
    if crate::am2b_pressure_bits() & partial != 0 {
        press_svc_clear(h, partial, "反向臂收尾（末轮外来混入）");
    }

    // 看门狗救回过的丢唤醒不记软轮：约 30 秒的真实停顿，进台账与墙钟却不进
    // Σs（[`WD_RESCUED`] 注）——K9 之前这里是永睡，不能让 K9 加 F8 把它变成
    // 静默通过。
    assert!(
        !WD_RESCUED.swap(false, Ordering::Relaxed),
        "dpg_press: 自验期间 EL1 探针经看门狗自愈（丢唤醒——约 {}s 停顿，供给链异常）",
        PAGER_WATCHDOG_SECS
    );
    // K10 出口自证：本任务自己的缺页往返都经 EL1 臂出口（样本量下界 1）；两臂
    // 出口「IRQ 仍解蔽」的累计须为 0（理由见 [`EXIT_IRQ_OPEN`]）。
    let (el1_n, el0_n) = (EXIT_N[0].load(Ordering::Relaxed), EXIT_N[1].load(Ordering::Relaxed));
    let (el1_open, el0_open) =
        (EXIT_IRQ_OPEN[0].load(Ordering::Relaxed), EXIT_IRQ_OPEN[1].load(Ordering::Relaxed));
    assert!(
        el1_n >= 1 && el1_open == 0 && el0_open == 0,
        "dpg_press: 缺页探针出口 IRQ 仍解蔽（EL1 臂 {}/{} 次、EL0 臂 {}/{} 次——eret 前嵌套中断会踩踏 ELR/SPSR）",
        el1_open,
        el1_n,
        el0_open,
        el0_n
    );

    // ⑥ 收尾：close 插取 handle（retain 令牌归还）+ 非标记观测行。
    assert_eq!(
        crate::ktest::svc6(NR_HANDLE_CLOSE as u64, h as u64, 0, 0, 0, 0, 0),
        0,
        "dpg_press: close 插取 handle"
    );
    hal::kern_lock::with_print_lock(|| {
        hal::uart_puts(b"DPGPRESS ok n=");
        hal::uart_put_dec(fwd_n);
        hal::uart_puts(b" c=");
        hal::uart_put_dec(fwd_cyc);
        hal::uart_puts(b" r=");
        hal::uart_put_dec(rev_cyc);
        hal::uart_puts(b" x=");
        hal::uart_put_dec(soft as u64);
        // w= 末轮反向臂自证缺页墙钟（F6b「判据跟打印同变量」前馈——rootfs
        // 基线靴可据此采真实反向臂 wall）；s= 末轮反向臂自证供给自耗时 Σs
        //（F8——w= 与 s= 的差 = pager 醒后等 CPU + 本者醒后等 CPU + 探针开销）。
        hal::uart_puts(b" w=");
        hal::uart_put_dec(wall);
        hal::uart_puts(b" s=");
        hal::uart_put_dec(supply);
        hal::uart_puts(b"\n");
    });

    // 自证毕停泊（dpg_faulter 同形——v1 任务不退出，无人唤醒键）。
    hal::kern_lock::klock_enter();
    let _ = berry_sched::block_current(
        &PRESS_DONE_KEY as *const u8 as usize,
        DPG_WAKE_BIT,
        u64::MAX,
    );
    unreachable!("dpg_press: 停泊键被唤醒（唤醒面越界）")
}

/// boot 装配（main.rs 于 task_a/task_b spawn 后、用户进程 spawn 前调用——
/// 探针注册须先于任何可能触 demand 访问的任务）。
pub fn init() {
    // 对象先泄漏后映射（Region.vmo 指针存的是调用方对象地址——栈对象移入
    // 堆会悬空；MiniAspace 面的 vmo 指针无解引用点故先例无害，本刀有解引用
    // 点〔pager 写 magic〕，故走「先泄漏后映射」正序）。
    let vmo: &'static mut Vmo =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(
            Vmo::create_demand(PAGE_SIZE).expect("dpg: 建 demand VMO"),
        ));
    let asid = crate::aspace::alloc_asid();
    let vmar: &'static mut Vmar =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(
            Vmar::new_root_global(asid).expect("dpg: 建 root Vmar"),
        ));
    vmar.map_demand(vmo, DEMAND_VA, 0, PAGE_SIZE, Perm::Rw)
        .expect("dpg: map_demand");
    vmar::register_demand_root(asid, core::ptr::from_mut(vmar))
        .expect("dpg: 登记 demand root（G4-2 Result 化——boot 面满表/冲突即响雷）");
    // 探针注册（boot DAIF 屏蔽窗——首个可能触 demand 访问的任务调度前）；
    // G4-2：EL0 臂第二槽（process demand 装载面由此臂服务）。
    hal::set_demand_fault_probe(probe_slot);
    hal::set_demand_fault_probe_el0(probe_el0_slot);
    // pager 先入队（faulter 首触时 pager 在席；双序竞速由 poll-first 兜底）。
    berry_sched::spawn(dpg_pager, 0, b"dpg_pager");
    berry_sched::spawn_as(dpg_faulter, 0, b"dpg_flt", vmar.ttbr0_pa(), vmar.asid());
    // AM-2b 真链路自验（载形乙）：压力自验任务的自有 AS + 多页 demand 区间
    //（连续供给等待载体——复用同一 dpg_pager 供给链）+ 压力 Event 消费
    // handle（`am2b_pressure_ktest_handle` 插取 bootstrap 表——ktest 收场
    // drain 后的 boot 稳定窗，此后无 drain 作役面；任务侧真 SVC 全链消费）。
    // 对象先泄漏后映射（Region.vmo 指针存对象地址——上方同款正序）。
    //
    // noktest 门（2026-11-13 判例）：dpg_press 校准断言（θ_p 占空比阈）按
    // TCG 时序标定——HVF 5-6 倍速下供给停顿占比漂移，断言炸 → 任务域
    // PANIC → faulter 链异常放大 → pager 误杀 → 供给断 fatal（实测三炸
    // 同链）。ktest/bench 已进 noktest 门（main.rs 同款键）；本臂同收——
    // 生产 boot 只保生产机制本体（dpg_pager/dpg_faulter），压力校准属
    // 开发自检面。
    if !berry_hal_aarch64::alt_board() && berry_hal_aarch64::fwcfg::find_file(crate::DPG_NOKTEST_PROBE_NAME).is_none() {
        let vmo_p: &'static mut Vmo =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(
                Vmo::create_demand(PRESS_PAGES * PAGE_SIZE).expect("dpg: 建压力自验 demand VMO"),
            ));
        let asid_p = crate::aspace::alloc_asid();
        let vmar_p: &'static mut Vmar =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(
                Vmar::new_root_global(asid_p).expect("dpg: 建压力自验 root Vmar"),
            ));
        vmar_p
            .map_demand(vmo_p, PRESS_VA, 0, PRESS_PAGES * PAGE_SIZE, Perm::Rw)
            .expect("dpg: 压力自验 map_demand");
        vmar::register_demand_root(asid_p, core::ptr::from_mut(vmar_p))
            .expect("dpg: 登记压力自验 demand root（满表即响雷）");
        let h_press = crate::am2b_pressure_ktest_handle();
        berry_sched::spawn_as(
            dpg_press,
            h_press as usize,
            b"dpg_press",
            vmar_p.ttbr0_pa(),
            vmar_p.asid(),
        );
    } else if WDPROBE.load(Ordering::Relaxed) {
        // 探针键与 noktest 同靴：探针的宿主是 dpg_press，门下它不出场——错误行
        // 指路，不让跑架空等到超时（键冲突是靴参错，内核照 noktest 生产形态起）。
        crate::klog!(
            Error,
            "wdprobe: 与 noktest 同靴——dpg_press 不出场，探针无从跑（去掉 opt/berry/noktest 键重靴）"
        );
    }
}
