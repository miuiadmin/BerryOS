//! 协作调度器核心（plan Phase 2a Step 3）。
//!
//! 单核、抢占点（G0 协作式）：`yield_now` / `exit_current` 是唯一切换点，**无 timer
//! 驱动**（Step 4/6 起）。`current` 指向当前任务；`IDLE_TASK` 是 boot 上下文
//! （`rust_main` 的活栈——Bug 4 懒捕获，首切出时由 `switch` 把活 callee-saved+sp
//! 存进它的 ctx）。
//!
//! 承载不变式（plan Bug 2）：`switch` 永不在 `PSTATE.I=0`（中断解蔽）时到达——
//! `yield_now`/`exit_current` 均先 `disable_irq` 再切。

use crate::class::{class_of_task, dl_grant, Fair, TaskClass};
use crate::runqueue::{Runqueue, Topo};
use crate::spin::SpinLock;
use crate::task::{
    Task, TaskState, WakeReason, HELD_RQ0, HELD_RQ1, HELD_REAPQ, HELD_SQ, HELD_TABLE,
};
use berry_reapface::PushVerdict;
use core::cell::Cell;
use core::ptr::{addr_of, addr_of_mut, NonNull};
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// per-CPU 计数槽（04 号审计机会三（2026-11-17））：跨核热计数器分核记账的缓存行独占壳。
/// 形照 WaitBucket 判例：`#[repr(C, align(64))]` 单字段、逐槽对齐——硬约束。
/// 禁退回 LB_TICKS 裸 `[AtomicU64; 2]` 形：两槽 8B 同缓存行共存 = 跨核 RMW 伪共享照旧、整刀收益归零（勘察头号暗礁）。
#[repr(C, align(64))]
struct Counter {
    v: AtomicU64,
}

impl Counter {
    /// 零初值（const fn——static 槽位数组初始化用；WaitBucket 的 ZERO 具名件同用途判例）。
    const fn new() -> Self {
        Counter { v: AtomicU64::new(0) }
    }
}

/// 上下文切换计数（切换原语位共享递增——[`bump_switches`]，位谱勘正见彼注）。里程碑金丝雀：两任务在 timer slice 下分时 → 计数持续涨（≥数千 = G1 过关）；冻结在某值 = switch 坏（卡死/饿死）。
/// 04 号审计机会三（2026-11-17）起 per-CPU 分槽：写侧本核槽 fetch_add（LB_TICKS 同款路由）、读侧全域槽求和快照（[`switches`]）——拆掉同点跨核 RMW 的缓存行争用。Wave 2CC 起槽宽 = `berry_balface::PERCPU_SLOTS`（32），现役双核直索引零漂移。
static SWITCHES: [Counter; berry_balface::PERCPU_SLOTS] =
    [const { Counter::new() }; berry_balface::PERCPU_SLOTS];
/// 金丝雀时间节流锚（金丝雀时间节流刀（2026-11-19））：上次 switches= 行
/// 打点时的 CNTVCT。全局单锚**非 per-CPU**——打印节律按墙钟定，与切换率/
/// 核数双解耦；双核同窗双过点由取档 CAS 单赢家裁决（见 [`bump_switches`]）。
/// 0 初值无哨兵特例（canary_due 纯函数形定谳）——首行落在计数原点起满一
/// 周期时（QEMU 复位起 ~15s），smoke 120-400s 窗内裕量足。
static CANARY_LAST: AtomicU64 = AtomicU64::new(0);

/// CP-13 v3（Wave 2DB）：per-thread 不透明单调策略键发号器（1 起步——
/// 0 = 未分配哨兵）。`try_prepare_user` 在 `thread_key != 0`（用户线程，
/// 含首线程）时 `fetch_add` 发号；内核任务 / boot 手搭任务零发号（走
/// `policy_key` / `proc_tag` 回退链）。
static NEXT_THREAD_POLICY_KEY: AtomicU64 = AtomicU64::new(1);

/// SWITCHES 递增 + 金丝雀打印（S-6 ①：全域唯一递增/打印口径）。
/// 全部十三个切换原语位共享本 helper（04 号审计机会三（2026-11-17）勘察勘正：实数 13 位/8 函数——旧注「十一位」漏了 on_irq_tick F5 限流让点的副核 park/idle 两臂）。
/// 位谱：yield/exit/block 三函数各直切+park 双臂（6 位）+ tick 抢占 go 臂 + F5 让点副核 park/idle 两臂 + SGI resched 直切 + try_preempt 直切 + park/idle 两派发位。
/// 沿革九十四发现①收口（两层）：打印若只挂 tick 抢占支（旧单点）SMP 稳态
/// 忙对各占核时结构性冷；更深的洞 = **直切臂（出选有货即切）旧完全不计数**
/// ——park 臂冷、直切臂热，漏计 = 金丝雀对 SMP 稳态主干结构性失明（S-6
/// 复跑 0/53K 切换字符实证）。A12「SWITCHES 计入金丝雀」至此全量兑现。
/// 金丝雀时间节流刀（2026-11-19）：打印判定自事件数取模（旧本核槽
/// %SOAK_PRINT_EVERY，常量已随 balface 退役）改 CNTVCT 时间节流
///（`berry_balface::canary_due`，周期常量单源 berry_balface::CANARY_PERIOD
/// ——15s vct 起步待实跑定标）。定案论据 = **活性证据与切换率解耦**：按
/// 事件数定节奏自拆台——被测对象越慢（最需要活性证据时）行越少，TCG 相窗
/// 双核各 ~500 切换永不跨 10000 档 = 零行结构性必红（0ea3d11ad 既账至此
/// 闭合）；按墙钟定节奏则快机更稀（降频收益保持且改善）、慢机必在。宿主
/// 三件（smoke-smp canary_check / smoke-image 阶段 4/6 / bcts-parkprobe
/// churn 尾判）零改动自动复活。计数面（SWITCHES 每 switch 递增）零变化；
/// watchdog/soakmon 走 [`switches`] 计数器直读，与本打印频率解耦。
/// 返回 true = 本次到期取档（调用方可据此做**锁窗已证面**的附带走查）。
/// 时间节流起返回语义 = 「全局到期」布尔——integrity_check 两消费点频率
/// ≤1 次/周期全局。
///
/// SAFETY 契约（print_lock_raw 要求）：调用点 IRQ 屏蔽窗内——十三位皆然
/// （切换原语锁窗/屏蔽窗，见各位注）。只取 PRINT_LOCK（与任务态
/// with_print_lock 同锁——G43 拼行互斥保持），不触 RQ/SQ/REAPQ 结构锁；
/// 任务持 PRINT_LOCK 期不可达切换原语（with_print_lock 为作用域闭包、
/// 窗内禁切）⇒ 无自死锁面。
fn bump_switches() -> bool {
    // 写侧 = 本核槽（LB_TICKS 同款路由；cpu_id() TPIDR==0 防御窗回落 0 槽 = 单核正确）。
    SWITCHES[hal::smp::cpu_id() as usize].v.fetch_add(1, Ordering::Relaxed);
    // 金丝雀时间节流刀（2026-11-19）：读-判-写三步——先 load 锚、due 判定
    //（门律单源 balface）、判过后 CAS 取档（CANARY_LAST: last→now）。CAS
    // 输者 = 对核同窗先取档，跳过打印（计数照记）——单窗 ≤1 打印者，行
    // 周期观测保语义。
    let now = hal::timer::cntvct();
    let last = CANARY_LAST.load(Ordering::Relaxed);
    if berry_balface::canary_due(now, last)
        && CANARY_LAST
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    {
        // S-2 E0 打印面（草案 3.1-3）：金丝雀三段在 PRINT_LOCK 内拼行原子
        //（IRQ 屏蔽窗内调用——print 对不带 irqsave，纪律见 kern_lock 模块头）。
        // 打印值 = 两槽求和快照（下方 sw_sum，锁内读）：**打印者自身的本次
        // 增量必含于其锁内和读 ⇒ 相邻两行结构性严格递增**——旧取模形态的
        // 等值残边（对核同窗跨点+锁争用下相邻行可逐位相等的理论红面）随
        // 时间节流消灭（单窗 ≤1 打印者）。读序必须保持在 print_lock_raw
        // 之后（锁外预读会复活等值残边）。
        print_lock_raw();
        let sw_sum = berry_balface::slots_sum(|c| SWITCHES[c].v.load(Ordering::Relaxed));
        hal::uart_puts(b"switches=");
        hal::uart_put_dec(sw_sum);
        // S-3c c-2c 前置微刀：行尾拼 KL 争用计数（C20 收缩前后对照观测，
        // 非门禁）。kl_contention 经 hal 直调——with_print_lock 同款先例
        //（ops 槽只服务取放对，读数无语境约束）。
        hal::uart_puts(b" kl=");
        hal::uart_put_dec(hal::kern_lock::kl_contention());
        hal::uart_puts(b"\n");
        print_unlock_raw();
        return true;
    }
    false
}

/// 当前在 CPU 上跑的任务。S-2b 起为**回落位**：主位 = 本核 `SmpCpu.current`
///（TPIDR_EL1 寻址，经 [`current_task`]/[`set_current`] 存取）；boot 起 =
/// `&IDLE_TASK`（由 [`init`] 设）。
static CURRENT: AtomicU64 = AtomicU64::new(0);

/// 未装 per-CPU 块时只在 CPU0 使用回落槽；park 时返回 null。
/// 本核读者和 owner ACK 读者采用同一原子访问协议。跨核读者不解引用任务。
#[inline]
unsafe fn current_task() -> *mut Task {
    hal::smp::current_slot().unwrap_or(&CURRENT).load(Ordering::Acquire) as *mut Task
}

/// 仅本核在切换锁窗写入；发布清空前的调度状态对排空观察者可见。
#[inline]
unsafe fn set_current(t: *mut Task) {
    hal::smp::current_slot().unwrap_or(&CURRENT).store(t as u64, Ordering::Release);
}

// ---- G3-1a（P-A 抢占点加密基座，草案 §8.A.3/§8.C）：per-CPU preempt_count ----
//
// 语义：>0 = 本核禁切窗（「计数 > 0 窗内禁切换」不变量——等价今日 IRQ 屏蔽窗
// 的「非零即禁」，把第三窗（SVC 主体无锁段/长循环段）纳入同一执法面）。g3-1a
// 为零行为变更步：本刀只落计数基座 + 切换原语入口配平断言，无人 inc ⇒ 恒 0、
// 断言恒过；真消费者 = g3-1b 检查点族（探峰前自查）与 g3-1c 域解蔽（拷贝分块
// preempt_disable）。

/// PREEMPT_COUNT 回落位（TPIDR_EL1 未装窗 = ktest/cpu0_init 前防御——与
/// `CURRENT` 回落同款契约；该窗只可能在 CPU0，单核语义正确）。
static PREEMPT_COUNT: AtomicU64 = AtomicU64::new(0);

/// 本核 preempt_count 槽（主位 = `SmpCpu.preempt_count`；None 回落本 static）。
#[inline]
fn preempt_slot() -> &'static AtomicU64 {
    hal::smp::preempt_count_slot().unwrap_or(&PREEMPT_COUNT)
}

/// 开本核禁切窗（可嵌套；须与 [`preempt_enable`] 严格配平）。窗内禁切换——
/// 切换原语入口配平断言（debug_assert count==0）执法。
///
/// 原子 RMW（f4 m3 修复批）：g3-1c 起禁切窗在 IRQ 解蔽态开合——非原子
/// read-modify-write 会被 tick 打断在读/写之间（tick 见 count 仍 0 判可切 =
/// 撕裂窗漏切）；fetch_add 单指令序，tick 要么见自增前要么见自增后。Relaxed
/// 口径 = 本核顺序即够（per-CPU 字段，跨核零序角色；执法点同核 IRQ 屏蔽读）。
pub fn preempt_disable() {
    preempt_slot().fetch_add(1, Ordering::Relaxed);
}

/// 关本核禁切窗一层（嵌套弹一层；归零点 = 可切点）。下溢 = 配平违约，
/// debug 构建 fail-loud（fetch_sub 前值判——sub 已落地才判，违约时计数翻
/// u64::MAX = 永禁切方向（fail-safe：宁可卡死调度不静默漏禁），dev 面
/// panic 先停机）。
pub fn preempt_enable() {
    let prev = preempt_slot().fetch_sub(1, Ordering::Relaxed);
    debug_assert!(prev > 0, "preempt_enable: count 下溢（disable/enable 配平违约）");
}

/// 读本核禁切计数（诊断/检查点探峰自查面——g3-1b 消费）。
pub fn preempt_count() -> u64 {
    preempt_slot().load(Ordering::Relaxed)
}

/// 切换原语入口配平断言（G3-1a 执法面）：进切换原语 = 本核必须可切
///（count==0）。主面 `just build` = dev profile ⇒ debug_assert 活执法
///（2026-11-04 勘正；ktest preempt API 位（计数语义）双面执法）。
#[inline]
fn assert_preempt_balanced(where_: &str) {
    debug_assert_eq!(preempt_count(), 0, "切换原语 {}：preempt_count 非零（禁切窗内禁切换）", where_);
}

/// G3-1b：显式抢占检查点（草案 §8.C 落点族）——带 irqsave 包络的
///「计数==0 探峰 + 可能直切」。计数 >0（禁切窗）直返；否则 try_preempt
/// 语义（探峰集 == 出选集，幻影出选防线内置）。切换原语全员要求 IRQ
/// 屏蔽（调用方契约，草案 §8 交织铁则）⇒ 探峰+直切窗内局部重屏蔽：
/// 存 DAIF → 屏蔽 → 探/切 → 恢复（直切发生时，恢复点 = 被切任务日后续跑
/// 至此，其保存 DAIF 即其检查点前态；被切走期间新任务走自身上下文的
/// DAIF 形态，不继承本窗）。
/// 零行为变更步（g3-1b）：现役 SVC 全程 IRQ 屏蔽 ⇒ 单核 rq 状态窗内
/// 不可变 ⇒ 探峰恒空 = 纯空探（无直切）；g3-1c 域解蔽后本检查点真承重。
///
/// g3-1d 观测面：真探形（len 门 + count==0 支）命中计数——递增点在
/// try_preempt 之前 = **rq_lock 窗外**，无锁原子加（Relaxed 单指令序），
/// 不引入任何锁序面（f4 g3-1d 预警①）；空探（len<=1 或计数>0 直返）不计。
/// 04 号审计机会三（2026-11-17）起 per-CPU 分槽（SVC 检查点两核各自热路径）——写本核槽、读两槽求和快照（[`preempt_checkpoint_hits`]）。
static PREEMPT_CKPT_HITS: [Counter; berry_balface::PERCPU_SLOTS] =
    [const { Counter::new() }; berry_balface::PERCPU_SLOTS];

pub fn preempt_checkpoint() {
    // 多核延杀（延杀刀 2026-12-05）：当前任务带延杀标记且此刻是零锁点——
    // 在这里死（不归）。位置在下方 len 门**之前**：环上只剩自己时 len 门
    // 早退，被标者照样要退。开火律单源 `berry_reapface::ckpt_can_fire`：本
    // 函数的零锁调用点（系统调用派发尾、打断 EL0 的 RX 中断）开火；0x2E 类
    // 系统调用体内的三处段出口检查点在身 SQ、双 RQ、KL——不开火，让到
    // 派发尾（微秒之后）。全局快门为零（常态）= 一次 Relaxed 读直过。
    if kill_ckpt_hit() {
        // SAFETY: 开火律已判零锁点；函数不归。
        unsafe { kill_current_checkpoint(KillPoint::Svc) };
    }
    // 04 号审计快赢（机会一①：len 门）：cur-in-ring 不变式（Running 常驻环
    //——`class.rs` `Fair` 结构注；pick 不摘任务，仅 block/exit 动环）下本核
    // len<=1 ⟹ 环上至多 cur 自己 ⟹ eligible 集（my_cur 自豁免 + Running
    // 排除）恒空 ⟹ 探峰必空、必不直切——整段（DAIF 往返 + 计数 RMW + RQ
    // 锁对 + O(n) 环扫）跳过，零行为变化（空探本就无副作用）。判例 =
    // `on_sgi_resched` 的 len>=2 出选门（彼在 RQ 锁窗内、替探峰；此处
    // Relaxed 免锁前置过滤——`runqueue.rs` `len` 的跨核读者口径）：读到
    // 假阳（len 实已回落）走到下方锁窗探峰自然落空；读到假阴（跨核新
    // 入队未可见）漏看的他者由 `enqueue_with_kick` 窗外 SGI 唤醒戳兜底
    // → `on_sgi_resched` 出选，不丢切换。单任务 SVC 尾常态 = 每调用省
    // 1 全局原子 RMW + RQ 锁对 + O(n) 扫描。
    // SAFETY: rq() 取本核 per-CPU 队列引用；此处只读 len，无环手术。
    if unsafe { rq().len() } <= 1 {
        return;
    }
    let daif = hal::irq_save();
    hal::disable_irq();
    if preempt_count() == 0 {
        // 04 号审计机会三（2026-11-17）分槽：写本核槽（LB_TICKS 同款路由，cpu_id() 防御窗回落 0 槽）。
        PREEMPT_CKPT_HITS[hal::smp::cpu_id() as usize].v.fetch_add(1, Ordering::Relaxed);
        try_preempt();
    }
    hal::irq_restore(daif);
}

/// g3-1d：检查点真探形命中数（boot 起累计；fa ktest 尾 `ckpt=` 字段打印）。
/// 04 号审计机会三（2026-11-17）分槽起 = 各槽 Relaxed load 求和快照（全 `PERCPU_SLOTS` 槽）。
/// 快照语义：槽和非原子 ns 窗（读各槽之间对核可再 bump）——读者全 ≥/增长型（fa ckpt>=1）安全，禁新增等值比较。
pub fn preempt_checkpoint_hits() -> u64 {
    berry_balface::slots_sum(|c| PREEMPT_CKPT_HITS[c].v.load(Ordering::Relaxed))
}

/// G3-1c-1：PRINT_LOCK 窗 preempt 包络对（with_print_lock 的 enter/exit 槽
/// 接线——kernel boot 经 set_preempt_envelope 注册）。
///
/// enter = [`preempt_disable`]（+1 计数；**不触 DAIF**——入口屏蔽者维持屏蔽）。
///
/// exit = 配平 + **按 DAIF 态分诊的检查点**：出口 IRQ 解蔽（= 入口解蔽——
/// 包络与 f() 均不改 DAIF，IRQ 往返保调用方态）⇒ 任务态打印（console 域
/// 正主）：enable 归零后立即探峰——禁切期被双门（tick/SGI 抢占支）挡下的
/// 切换诉求在出锁边界兑现。兑现分档（errata m2 勘正）：严格更高 eff 者
/// 检查点直切 = µs 级上界；同 eff 轮转诉求 try_preempt 不切（严格更高才
/// 切），落回下个 tick 重探（rearm-at-entry 名义整片 100ms、TCG 实效
/// ≈200ms）。出口屏蔽（= 入口屏蔽：klock 窗 / SVC 主体 / boot / ktest）
/// ⇒ **跳检查点**：窗内 IRQ 屏蔽 ⇒ 无 tick/SGI ⇒ 无新增切换诉求；
/// handler 自身唤醒的诉求由 g3-1b 落点①
/// （SVC 派发尾检查点，svc_exit_class 毕 = 零锁持有）安全承接——此处若探
/// = 持 KL/结构锁窗内切换，pick 取 RQ 锁 = 七类锁序（队列>表）逆序违约。
pub fn print_window_enter() {
    preempt_disable();
}

/// 退出半（文档见 [`print_window_enter`]——DAIF 分诊论证在彼）。
pub fn print_window_exit() {
    preempt_enable();
    if hal::kern_lock::irq_enabled() {
        preempt_checkpoint();
    }
}

/// 本核 pick 过滤器（S-2b §2.3「内核串行/用户并行」）：CPU0 全量视图（与旧
/// `pick_next` 单核语义恒等）；副核（cpu_id != 0）`user_only`——只出选
/// `pinned != 0` 的用户任务（svcmgr `process_start` 派生的 EL0 进程；内核任务
/// 与 boot 裸表进程全钉 CPU0）。`my_cur` = 本核当前任务（Running-elsewhere
/// 自豁免指针；park 派发态传 null——park 上下文非调度语义 Task，永不入环）。
/// per-CPU runqueue（S-3b 步 b-1，子案 §9.6 / §8.C A4）：定长数组按核分诊，
/// 索引 = 核号（v1 = 2）。锁界 = KERN_LOCK 全量窗（S-3b 事实——SVC 入口仍
/// 全量锁，一切入/出环手术跨核互斥）；A4 侦察形的 per-queue lock 字段曾因
/// 「sched 架构无关不引 arch 锁类型」被否决——c-2a 已以 crate 内自持
/// `SpinLock`（`runqueue.rs` 字段落形，零 arch 依赖）兑现「届时再扩」，
/// c-2b 起取放启用。单核形态（gate 恒关）`cpu_id()` 恒 0 →
/// `[0]` 行为等价旧全局 RUNQUEUE（零漂移根基）。
static mut PER_CPU_RQ: [Runqueue; berry_balface::PERCPU_SLOTS] =
    [const { Runqueue::new() }; berry_balface::PERCPU_SLOTS];
/// CPU 拓扑（capacity 由 [`init`] 从 HAL `cpu_capacity()` 填——S-3b 真化；
/// 单核默认 `[1024, 0]` 同构占位，QEMU virt 双核 1024/1024，真差异容量 =
/// EAS 面 v2+）。
static mut TOPO: Topo = Topo::single();
// 物理拓扑独立于运行期 online 集合。只在 boot 写入，对热插拔取交集而不破坏原图。
static SMT_PEERS: [AtomicU32; berry_balface::PERCPU_SLOTS] =
    [const { AtomicU32::new(0) }; berry_balface::PERCPU_SLOTS];
static HAS_SMT: AtomicBool = AtomicBool::new(false);

/// 启动期一次性安装同核心逻辑线程。先验证整张等价关系表，拒绝单向、自环及非传递分组。
///
/// # Safety
/// 仅允许在副核启动前、无并发调度读者的 IRQ 屏蔽窗口内调用。
pub unsafe fn boot_smt_peers(peers: &[u32]) -> bool {
    if peers.is_empty() || peers.len() > SMT_PEERS.len() { return false; }
    let all = u32::MAX >> (32 - peers.len());
    let mut active = false;
    for (cpu, &mask) in peers.iter().enumerate() {
        let group = mask | (1 << cpu);
        if mask & !all != 0 || mask == group { return false; }
        active |= mask != 0;
        let mut bits = mask;
        while bits != 0 {
            let other = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if peers[other] != group & !(1 << other) { return false; }
        }
    }
    for (cpu, slot) in SMT_PEERS.iter().enumerate() {
        slot.store(peers.get(cpu).copied().unwrap_or(0), Ordering::Relaxed);
    }
    HAS_SMT.store(active, Ordering::Release);
    true
}

/// 当前可运行的同胞掩码，排除自身；未描述 SMT、查询核不在线或越界均为空。
pub fn smt_siblings(cpu: usize) -> u32 {
    if cpu >= SMT_PEERS.len() || !HAS_SMT.load(Ordering::Acquire) { return 0; }
    let online = schedulable_cpu_mask();
    if online & (1 << cpu) == 0 { return 0; }
    online & SMT_PEERS[cpu].load(Ordering::Relaxed)
}
/// **CP-19 reserved 位（Wave 2CW）**：bootparams `reserved_cpu` 的内核侧
/// 落点（`u32::MAX` = 无保留核；boot 单线程写一次，此后只读）。
static RESERVED_CPU: core::sync::atomic::AtomicU32 =
    core::sync::atomic::AtomicU32::new(u32::MAX);
/// 调度类（round-robin，G0/G1 默认）。M4 集成面起 = **队列级**消费位
/// （`pick_next_filtered` 三调用点——混合带同环出选的扫描面，不经
/// per-task 分派）+ [`class_of_task`] 分派的回落臂（unit Fair 本体）。
static RR: Fair = Fair;

/// idle / 初始任务 = `rust_main` 的活上下文（boot 栈 `__stack_top`）。**不分配栈**
/// （Bug 4）：`kstack=None`、`ctx` 留零——首切出时由 `switch` 覆盖为活的 callee-saved
/// + boot 栈 SP。idle 永不在 runqueue 上（runqueue 空时停在此）。
static mut IDLE_TASK: Task = Task {
    ctx: hal::task::TaskContext::ZERO,
    kstack: None,
    name: b"idle",
    state: TaskState::Running,
    slice_left: 0,
    vruntime: 0,
    vdeadline: 0,
    ttbr0: 0,
    asid: 0,
    prio_base: 0,
    prio_effective: 0,
    pi_inherited: 0,
    duration_hint_ns: 0,
    epp: crate::task::EppHint::Efficiency,
    preempt_threshold: 0,
    intent_declared: 0,
    intent_effective: 0,
    intent_hop: 0,
    intent_since: 0,
    intent_acc: 0,
    phase: 0,
    affinity: 0,
    timer_slack_ns: u64::MAX,
    proc_tag: 0,
    policy_key: 0,
    thread_policy_key: 0,
    band_hint: 0,
    pinned: 0,
    thread_key: 0,
    home_cpu: 0,
    spread: false,
    placement_hint: 0,
    held_locks: 0,
    svc_mask: 0,
    rq_held: 0,
    kill: berry_reapface::DeferKill::new(),
    on_cpu: AtomicBool::new(false),
    rq_prev: core::cell::Cell::new(None),
    rq_next: core::cell::Cell::new(None),
    sleep_prev: core::cell::Cell::new(None),
    sleep_next: core::cell::Cell::new(None),
    wait_obj: 0,
    wait_signals: 0,
    wait_deadline: 0,
    wait_since: 0,
    sleep_pins: 0,
    sleep_pins_n: 0,
    wakeup: core::cell::Cell::new(crate::task::WakeReason::Pending),
    wake_vct: core::cell::Cell::new(0),
    key_prev: core::cell::Cell::new(None),
    key_next: core::cell::Cell::new(None),
    // 运行账第一真源四字段（op4 刀 R1）：idle 恒不在三并集面（导出结构
    // 性缺席），字段零起步保形完整。
    cpu_ticks: AtomicU64::new(0),
    switches: AtomicU64::new(0),
    wakes: AtomicU64::new(0),
    run_since: AtomicU64::new(0),
    // Scheduler v2.0 Wave 3+4：异构核不变需求、微架构画像与 UClamp/Misfit 默认值。
    util: berry_peltface::HybridUtil::new(0, 0),
    microarch: berry_peltface::MicroarchStats::new(),
    amu_last: hal::amu::AmuSample {
        core_cycles: 0,
        const_cycles: 0,
        inst_retired: 0,
        mem_stall_cycles: 0,
    },
    uclamp_min: 0,
    uclamp_max: 1024,
    pi_uclamp_min: 0,
    fit_streak: berry_peltface::FitStreak::new(3),
    down_streak: 0,
    last_mig_ns: 0,
    misfit_up: AtomicBool::new(false),
    // Scheduler v2.1：每任务物理能耗归因、生产唤醒延迟与 FrameToken 跨代句柄默认值。
    energy_uj: AtomicU64::new(0),
    energy_remainder: 0,
    wake_ts_vct: AtomicU64::new(0),
    wake_wait_ticks: AtomicU64::new(0),
    wake_run_ticks: AtomicU64::new(0),
    ready_since: AtomicU64::new(0),
    frame_token_handle: AtomicU64::new(crate::frame_token::FRAME_TOKEN_NONE),
};

/// IDLE 判定（v1.3 §7 util 记账门）：`t` 是否 CPU0 idle 上下文
/// （`IDLE_TASK`）。消费面 = [`crate::class::Fair::tick`]——idle 上跑的
/// tick 不计入 utilization EWMA（idle 时间是低 util 信号本身，不是运行
/// 时间；否则 CPU0 空转等睡眠者时 util 恒虚高满格）。副核 park 态
/// cur==null 早退，不经此门。
pub(crate) fn is_idle(t: *const Task) -> bool {
    // 取裸地址不出引用（edition 2024 下 addr_of_mut! 于 static mut 为安全形）。
    addr_of_mut!(IDLE_TASK) as usize == t as usize
}

/// S19 切换护栏（Scheduler v2.0 Wave 0）：等待目标任务在远核彻底完成上下文保存
/// 与离栈（`on_cpu == false` 经 Acquire 与远核 `stlrb wzr, [x3]` 配对建立
/// happens-before），随后以 Release 宣称本核占用 `next` 的硬件上下文/内核栈。
///
/// 正常单核与绝大多数 SMP 切换中 `on_cpu` 为 false，单次 Acquire load 即过；
/// 仅在远核已放锁但尚未执行 `stlrb` 的微窗内短自旋。永不死锁：全部调用点均在
/// 所有锁释放后、且 `next != prev`。
#[inline]
unsafe fn claim_next_on_cpu(next: *mut Task) {
    // 认领用 CAS（2026-12-08）：原来是「读到假就写真」两步——两个核同时读到假就
    // 各写各的真、双双放行，这道 S19 屏障在那个窗里等于没有。改成 CAS：同一时刻
    // 只有一个核认领成功，其余的等到持有者切换出去再认领。
    while (*next)
        .on_cpu
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
}

/// 只借用本核队列，访问非原子成员仍须遵守本核独占或 RQ 锁窗契约。
#[inline]
unsafe fn rq() -> &'static Runqueue {
    rq_of(hal::smp::cpu_id())
}

/// # Safety
/// `cpu` 是有效逻辑槽。环结构和普通 Cell 不允许锁外跨核读写；对核
/// 可以同时读取负载原子字和竞争锁，因此即使在持锁期间也不独占整条队列。
#[inline]
unsafe fn rq_of(cpu: usize) -> &'static Runqueue {
    debug_assert!(cpu < berry_balface::PERCPU_SLOTS);
    &*addr_of!(PER_CPU_RQ).cast::<Runqueue>().add(cpu)
}

/// 只读取原子负载计数，不能用 rq_of 在对核持锁时额外生成 &mut Runqueue。
#[inline]
fn peer_load(cpu: usize) -> (usize, bool) {
    assert!(cpu < berry_balface::PERCPU_SLOTS);
    // SAFETY: 静态定容队列，已经核实下标，不解引用环或任务。
    unsafe { Runqueue::peer_load(core::ptr::addr_of!(PER_CPU_RQ).cast::<Runqueue>().add(cpu)) }
}

/// Wave 2AE：per-RQ misfit 账本增量（消费面 = `class.rs::
/// update_v2_signals` 的 flag 翻转与 `try_steal_one` 的清位侧）。
/// 只做原子计数加减，不触环结构；负向饱和到 0（账本漏账由
/// integrity 双边等式响亮捕获，不做静默回绕）。
#[inline]
pub(crate) fn misfit_count_add(cpu: usize, delta: i32) {
    // SAFETY: cpu ∈ {0,1}（调用面为 IRQ/tick 上下文的本核号或 steal 的
    // 对核号）；本函数只触原子字，不物化跨槽引用。
    unsafe { rq_of(cpu).misfit_count_add(delta) }
}

/// 拓扑只读视图（S-3b：`static mut` 化后调用面统一走本访问器；init 一次性
/// 写、其后只读）。
#[inline]
unsafe fn topo() -> &'static Topo {
    &*addr_of_mut!(TOPO)
}

/// CP-19 llc_mask 填充（Wave 2CS）：EM 域 `cpu_mask` 作为 LLC 域位图
///（v1 代理源——真机 DT/CLIDR 后换真源）。未注册 CPU 槽恒 0。
/// 位图与在线核掩码取交（离线核不进 LLC 域——拓扑面只描述**当前在线**
/// 的共享关系）。
fn fill_llc_mask(t: &mut Topo) {
    let online_mask = crate::sched::schedulable_cpu_mask();
    let nr = if online_mask == 0 {
        0
    } else {
        (32 - online_mask.leading_zeros() as usize)
            .min(berry_balface::PERCPU_SLOTS)
    };
    for c in 0..nr {
        if (online_mask & (1u32 << c)) == 0 {
            t.llc_mask[c] = 0;
            continue;
        }
        t.llc_mask[c] = crate::em::em_domain_summary(c)
            .map(|(_, mask, _, _, _)| mask & online_mask)
            .unwrap_or(0);
    }
    // 未在册槽清零（防上一形态残留——ktest 反复 topo_smp_online 的收口律）。
    for c in nr..berry_balface::PERCPU_SLOTS {
        t.llc_mask[c] = 0;
    }
}

/// **CP-19 reserved 位填充（Wave 2CW）**：bootparams `reserved_cpu` →
/// `Topo.reserved_mask`（init / topo_smp_online 同窗——单写点，此后只读）。
fn fill_reserved_mask(t: &mut Topo) {
    t.reserved_mask = topo_reserved_mask();
}

/// CP-19 llc_mask 读出口（Wave 2CS）：指定 CPU 的同 LLC 域位图。
/// init/topo_smp_online 后 = EM 域掩码；init 前恒 0（ktest 零漂移）。
pub fn topo_llc_mask(cpu: usize) -> u32 {
    // SAFETY: TOPO 只在 boot 单线程窗内写一次，此后只读稳定（topo() 契约）。
    unsafe {
        let t = topo();
        if cpu < berry_balface::PERCPU_SLOTS {
            t.llc_mask[cpu]
        } else {
            0
        }
    }
}

/// **CP-19 reserved 位（Wave 2CW）**：bootparams `reserved_cpu` 的写面
///（域外静默零动作——bpface 域执法已拒，本面只做防御）。
pub fn set_reserved_cpu(cpu: u32) {
    if cpu < 32 {
        RESERVED_CPU.store(cpu, core::sync::atomic::Ordering::Release);
    } else {
        // 域外 = 清缺省（u32::MAX 哨兵）——ktest 收口/防御面。
        RESERVED_CPU.store(u32::MAX, core::sync::atomic::Ordering::Release);
    }
}

/// **CP-19 reserved 位（Wave 2CW）**：当前保留核下标（`None` = 无保留核）。
pub fn reserved_cpu() -> Option<u32> {
    let v = RESERVED_CPU.load(core::sync::atomic::Ordering::Acquire);
    if v < 32 { Some(v) } else { None }
}

/// **CP-19 reserved 位（Wave 2CW）**：保留核位图（bit i = CPU i 保留）。
pub fn topo_reserved_mask() -> u32 {
    match reserved_cpu() {
        Some(c) => 1u32 << c,
        None => 0,
    }
}

// ---- S-2 E0（BKL 纪元）：KERN_LOCK 操作槽 + 切换舞蹈分诊（SMP-S2实施设计草案
// §2.1/§2.3）----
//
// 依赖方向（arch(hal) ← sched ← kernel）：sched 架构无关不直引 arch 锁符号 →
// 经函数指针槽注入（EXIT_HOOK / set_irq_dispatch 同款反转先例）。**kernel main
// 在 ktest 前安装**（syscall::install 之后）；None = 直通零开销——覆盖安装前
// 窗口（ktest 早期/boot 最早路径），单核语义全等（锁无竞争纯装饰）。

/// 锁原语槽（arch `kern_lock` 四函数）。
#[derive(Clone, Copy)]
pub struct KlockOps {
    /// KERN_LOCK 取锁（TTAS 自旋；持锁者永不睡眠——睡眠点先放锁）。
    pub kern_acquire: fn(),
    /// KERN_LOCK 放锁。
    pub kern_release: fn(),
    /// PRINT_LOCK 取（**调用方须已在 IRQ 屏蔽窗**——本对不带 irqsave，唯一
    /// 调用点 on_irq_tick 恒 PSTATE.I=1；任务态拼行走 arch 侧 with_print_lock）。
    pub print_lock: fn(),
    /// PRINT_LOCK 放。
    pub print_unlock: fn(),
}

/// 锁原语槽本体（boot 单线程注册，此后只读）。
static mut KLOCK_OPS: Option<KlockOps> = None;

/// 安装锁原语槽（kernel main，ktest 前恰一次）。
pub fn set_klock_ops(ops: KlockOps) {
    // SAFETY: boot 单线程注册；此后只读。
    unsafe { KLOCK_OPS = Some(ops) };
}

/// 读锁原语槽的现值（只读口——ktest 临时装探针后恢复测前值用）。
pub fn klock_ops() -> Option<KlockOps> {
    // SAFETY: 只读。
    unsafe { KLOCK_OPS }
}

/// tick/IRQ 语境直取 KERN_LOCK（非任务上下文——无 Task 位参与）。
/// 舞蹈位感知 KL 臂直调 KERN_LOCK（3-1b 起调用方——klock_acquire_switch/
/// klock_release_switch 的 TABLE 位分诊；tick/IRQ 面 KL 包络已剥）。另一调用
/// 方 = [`reap_drop_batch`]（REAPQ 弹出后的 drop 窗，按 `HELD_TABLE` 位分诊：
/// 位为假才取，取时可不持 REAPQ 锁）。
fn klock_acquire_raw() {
    // SAFETY: 槽安装后只读。
    if let Some(o) = unsafe { KLOCK_OPS } {
        (o.kern_acquire)();
    }
}

/// 舞蹈位感知 KL 臂直放 KERN_LOCK（调用方同上——另一调用方 [`reap_drop_batch`]）。
fn klock_release_raw() {
    // SAFETY: 同上。
    if let Some(o) = unsafe { KLOCK_OPS } {
        (o.kern_release)();
    }
}

/// PRINT_LOCK 取（sched 金丝雀拼行用；IRQ 屏蔽窗内调用）。
fn print_lock_raw() {
    // SAFETY: 同上。
    if let Some(o) = unsafe { KLOCK_OPS } {
        (o.print_lock)();
    }
}

/// PRINT_LOCK 放。
fn print_unlock_raw() {
    // SAFETY: 同上。
    if let Some(o) = unsafe { KLOCK_OPS } {
        (o.print_unlock)();
    }
}

/// 切走前分诊（舞蹈步「放」）：位集**内→外**物理放——**终态序（c-2c
/// slice 3-1b 定谳，§A112 原子刀）**：TABLE(bit5=KL) 最先放（最内）→
/// REAPQ(bit4) → RQ（核号降序：RQ31…RQ0，只放掩码里记着的环）→ SQ(bit1)
/// 最后放（最外），与
/// SVC 入口/出口（结构先行、KL 类内末取/最先放）严格逆序对称——全局
/// 锁序 **KL 最内**（七层冻结序 SQ>队列>REAPQ>表；IRQ 面已无 KL，一切
/// 多锁位点恒升序前缀 ⇒ 跨核 ABBA 不可能）。**位保持置位**——跨挂起
/// 逻辑持有义务（位只在任务自身执行流写 ⇒ 挂起期稳定），切回由「取」步
/// 按同位集重取；物理锁在挂起期对其余核可见为空闲（自旋等待绝不跨挂起）。
/// 位=0（内核任务直调/半装窗）幂等跳过。bit5 单诊路径（内核任务 klock
/// 窗）本序下仅放 KL——行为逐位不变（零漂移）。
///
/// RQ 看任务的持有掩码 [`Task::rq_held`]（2026-12-09 smp-sched 道）：掩码是
/// RQ 持有的唯一事实源，0 / 1 号环在 `held_locks` 上的两位与它同置同清。
unsafe fn klock_release_switch(task: *mut Task) {
    let held = (*task).held_locks;
    if held & HELD_TABLE != 0 {
        klock_release_raw();
    }
    if held & HELD_REAPQ != 0 {
        reapq_release();
    }
    let rqs = (*task).rq_held;
    for cpu in (0..berry_balface::PERCPU_SLOTS).rev() {
        if rqs & (1u32 << cpu) != 0 {
            rq_release(cpu);
        }
    }
    if held & HELD_SQ != 0 {
        sq_release();
    }
}

/// 切回后续行分诊（舞蹈步「取」）：位集**外→内**物理重取——**终态序
/// （c-2c slice 3-1b）**：SQ(bit1) → RQ（核号升序：RQ0…RQ31，只取掩码里
/// 记着的环）→ REAPQ(bit4)
/// → TABLE(bit5=KL) 最后取（最内），与 SVC 入口（结构先行、KL 类内末取）
/// 单向一致，防跨核 ABBA。位已置（「放」步物理放锁不清位）⇒ 本步不触位；
/// wait 重验循环/遥测/后续 handler 逻辑回到锁内；位=0 幂等跳过。bit5 单诊
/// 路径仅取 KL——行为逐位不变。
unsafe fn klock_acquire_switch(task: *mut Task) {
    let held = (*task).held_locks;
    if held & HELD_SQ != 0 {
        sq_acquire();
    }
    let rqs = (*task).rq_held;
    for cpu in 0..berry_balface::PERCPU_SLOTS {
        if rqs & (1u32 << cpu) != 0 {
            rq_acquire(cpu);
        }
    }
    if held & HELD_REAPQ != 0 {
        reapq_acquire();
    }
    if held & HELD_TABLE != 0 {
        klock_acquire_raw();
    }
}

/// SVC 入口/出口**结构锁窗**槽回调（S-3c c-2c slice 2b；arch `kern_lock`
/// SVC_WINDOW 槽，kernel main 装）。KL 由 HAL 侧类内末取/先放（3-1b 终态
/// 正序——KL 最内）；本对只管结构位集：
/// enter —— 位集升序物理取（SQ→RQ0…RQ(n−1)→REAPQ；RQ 类位一律**在线环**
/// 升序全取——含 Draining，按 [`envelope_mask`] 记进 `Task::rq_held`）
///   + `held_locks |= class` 记账 + `svc_mask = class` 声明。入口预取位让
///   handler 体内层窗（sq_lock/rq_lock/reapq 等）全退化（位已置 → 跳物理
///   取放、位不清）——位归本对收口，穿越体内全部内层窗直达舞蹈切点。
/// exit —— 诊断行与调试断言走 `berry_svcface::svc_exit_clean`：**只比
///   锁位**（泄漏/越类执法——内层退化窗不触位，锁位不等于声明 = 有锁越类
///   持有或泄漏）；bit6、bit7 两位状态位（冻结、限流）不计——它们不是锁，
///   且会在系统调用体中间被置上（拷贝段局部解蔽窗里 tick 的带限流执法扫
///   环，或体内任务语境出选扫描的补位；2026-12-05 二十轮门第 18 轮实抓
///   `held=0xAE class=0x2E` 停机）→ 按位清锁位与 mask → 结构降序物理放
///   （先清位后放，与 `rq_unlock_of`/`sq_unlock` 同律，位与锁恒同窗）。`-> !` 号（0x33/0x36）与 fault 链不达出口——放锁在
///   `switch_away_forever_with` 舞蹈按位收口。
/// CURRENT 空（ktest/boot 窗）→ 全跳过（KL 由 HAL 恒配平，handler 内层窗
/// 照旧自取——今日形态）。NONE 类（0x00）= 位集空 → 零物理取放（mask 写 0
/// 幂等）。
pub unsafe extern "C" fn svc_window(class: u8, enter: bool) {
    let cur = current_task();
    if cur.is_null() {
        return;
    }
    if enter {
        if class & HELD_SQ != 0 {
            sq_acquire();
        }
        if class & (HELD_RQ0 | HELD_RQ1) != 0 {
            // 结构锁保护的是已有任务，不是新放置资格。一次抓取目标集，按逻辑核号升序取锁。
            let held_rq_mask = envelope_mask();
            let mut pending = held_rq_mask;
            while pending != 0 {
                let cpu = pending.trailing_zeros() as usize;
                pending &= pending - 1;
                rq_acquire(cpu);
            }
            (*cur).rq_held |= held_rq_mask;
        }
        if class & HELD_REAPQ != 0 {
            reapq_acquire();
        }
        (*cur).held_locks |= class;
        (*cur).svc_mask = class;
    } else {
        if !hal::kern_lock::svc_exit_clean((*cur).held_locks, class) {
            hal::uart_puts(b"[svm-x name=");
            hal::uart_puts((*cur).name);
            hal::uart_puts(b" held=");
            let mut buf = [0u8; 10];
            buf[0] = b'0'; buf[1] = b'x';
            let mut n = (*cur).held_locks as usize;
            for i in (0..8).rev() {
                let d = (n & 0xF) as u8;
                buf[2 + i] = if d < 10 { b'0' + d } else { b'a' + (d - 10) };
                n >>= 4;
            }
            hal::uart_puts(&buf);
            hal::uart_puts(b" class=");
            let mut n = class as usize; let mut buf2 = [0u8; 10];
            buf2[0] = b'0'; buf2[1] = b'x';
            for i in (0..8).rev() {
                let d = (n & 0xF) as u8;
                buf2[2 + i] = if d < 10 { b'0' + d } else { b'a' + (d - 10) };
                n >>= 4;
            }
            hal::uart_puts(&buf2);
            hal::uart_puts(b" mask=");
            let mut n = (*cur).svc_mask as usize; let mut buf3 = [0u8; 10];
            buf3[0] = b'0'; buf3[1] = b'x';
            for i in (0..8).rev() {
                let d = (n & 0xF) as u8;
                buf3[2 + i] = if d < 10 { b'0' + d } else { b'a' + (d - 10) };
                n >>= 4;
            }
            hal::uart_puts(&buf3);
            hal::uart_puts(b"]\n");
        }
        // 只比锁位：两位状态位（bit6 冻结、bit7 限流）不是锁，可以在系统调用
        // 体中间变——拷贝段局部解蔽窗里 tick 的带限流执法（`throttle_all`）
        // 扫环置位，或体内任务语境出选扫描的 `lazy_enforce` 补位；deadline
        // 预算限流、对核 suspend 置冻结位同理。掩码单源
        // `berry_svcface::HELD_STATE_BITS`（ktest SVWX-K 对拍 ringface 的
        // 冻结位、限流位）。
        debug_assert_eq!(
            (*cur).held_locks & !hal::kern_lock::HELD_STATE_BITS,
            class,
            "svc_window exit: 锁位须恰等于声明类（越类持有/泄漏；状态位不计）"
        );
        // 先清位后放（与 rq_unlock_of / sq_unlock / reapq_pop_tail_capped 同律，
        // 2026-12-08 smp-sched 道巡检）：原先先放 SQ/RQ0/RQ1/REAPQ 再清
        // `held_locks` 与 `svc_mask`，放完之后到清位之前零锁持有，对核的
        // `thaw_by_pinned` / `freeze_by_pinned` 可立刻入 RQ 窗撞上本次非原子
        // 读改写，留下残留结构锁位（下次切出把未持有的票号锁多放一次）或复活
        // 已清的冻结位。四处 `*_release()` 只触锁本身与 lockdep、不读任务字段，
        // 清位挪到放锁之前在锁窗内闭合该竞态面（仅 TABLE 单类号因 KL 已在 HAL 侧
        // 先放而仍待 `held_locks` 原子化收口）。
        (*cur).held_locks &= !class;
        (*cur).svc_mask = 0;
        if class & HELD_REAPQ != 0 {
            reapq_release();
        }
        // RQ：掩码位降序全放（先清位后放）。掩码是 RQ 持有的唯一事实源——
        // 入口全取了几条环，这里就放几条。
        let rqs = core::mem::replace(&mut (*cur).rq_held, 0);
        for cpu in (0..berry_balface::PERCPU_SLOTS).rev() {
            if rqs & (1u32 << cpu) != 0 {
                rq_release(cpu);
            }
        }
        if class & HELD_SQ != 0 {
            sq_release();
        }
    }
}

/// CURRENT 为空时的结构锁持有位回落账本（每核一字；延杀刀 2026-12-05）。
///
/// 位感知退化（[`held_test`]）平时把「本核逻辑持有某把结构锁」记在**当前
/// 任务**的 `held_locks` 上；CURRENT 为空的语境（boot、ktest、副核 park 环）
/// 没有任务可记，内层窗于是照常真取——今日一切 CURRENT 空窗都是一把一把
/// 单取单放，不嵌套，所以不出事。延杀的闲者收割要在 park 环顶（CURRENT
/// 恒空）给退出钩子搭一个「SQ、双 RQ、KL 同持」的包络，钩子内的
/// `wake_matching` 等内层窗必须按位退化——否则对一把本核已物理持有的非
/// 重入自旋锁再取一次就是自锁。本账本只在 CURRENT 为空时读写，且只在
/// [`kill_env_enter`] 到 [`kill_env_exit`] 之间非零（全程 IRQ 屏蔽、线性
/// 无早退）；其余时候恒零 = 今日形态不变。仅本核读写，Relaxed 即够。
/// RQ 持有掩码另记在本字高 32 位起（[`NULL_RQ_SHIFT`]），同样只在本核读写。
static NULL_HELD: [Counter; berry_balface::PERCPU_SLOTS] =
    [const { Counter::new() }; berry_balface::PERCPU_SLOTS];

/// 结构锁持有位记账（S-3c c-2a 义务⑥面）：置/清当前任务 `held_locks` 对应
/// 位。CURRENT 空（ktest/boot/park 窗——结构锁原语在 IRQ 语境也可达，被
/// 打断任务可能为 park 空态）改记 [`NULL_HELD`] 本核槽（延杀刀；此前跳过
/// ——位只服务 c-2c 切换舞蹈「非零即禁」执法与排障可观测，锁本身的互斥
/// 不依赖位；窗内禁切换 ⇒ 位与锁恒同窗配平）。
#[inline]
unsafe fn held_mark(bit: u8, on: bool) {
    let cur = current_task();
    if !cur.is_null() {
        if on {
            (*cur).held_locks |= bit;
        } else {
            (*cur).held_locks &= !bit;
        }
        return;
    }
    let cell = &NULL_HELD[hal::smp::cpu_id() as usize].v;
    if on {
        cell.fetch_or(bit as u64, Ordering::Relaxed);
    } else {
        cell.fetch_and(!(bit as u64), Ordering::Relaxed);
    }
}

/// 持有位测试（c-2c slice 2a 位感知退化面）：位已置 = 外层（同锁外层窗 /
/// 2b 起入口位集预取）已逻辑持有 → 物理取放退化跳过。CURRENT 空窗读
/// [`NULL_HELD`] 本核槽（延杀刀；账本只在延杀包络内非零，其余 CURRENT
/// 空窗恒 false = 照常真取，今日形态不变）。
#[inline]
unsafe fn held_test(bit: u8) -> bool {
    let cur = current_task();
    if !cur.is_null() {
        return ((*cur).held_locks & bit) != 0;
    }
    NULL_HELD[hal::smp::cpu_id() as usize].v.load(Ordering::Relaxed) & (bit as u64) != 0
}

/// 0 / 1 号环的 RQ 持有位（c-2b 义务⑥位面：bit2 / bit3）——只把这两条环的
/// 持有记进 `held_locks`（给按位放 / 取的旧读者与全谱出口的清账律看）；
/// 退化判定本身看 [`rq_held_test`]。2026-12-09 smp-sched 道之前本函数是
/// 「0 号给 RQ0，其余全给 RQ1」：槽宽升到 16 之后，1 号及以上的环共用一位，
/// 持有其中一条就被当成持有全部——见 [`rq_held_get`]。
#[inline]
fn held_rq_bit(cpu: usize) -> Option<u8> {
    match cpu {
        0 => Some(HELD_RQ0),
        1 => Some(HELD_RQ1),
        _ => None,
    }
}

/// SVC 与延迟退出的结构锁包络。Draining 仍有旧队列、迁移和退出事务；
/// 只有在 Quiesced 后才能从结构锁集合移除。位图保留稀疏核号。
#[inline]
fn envelope_mask() -> u32 {
    reap_target_cpu_mask() & ring_mask(berry_balface::PERCPU_SLOTS)
}

/// 结构扫描使用的 RQ 掩码：并行运行时严格受当前逻辑锁包络约束；
/// boot/ktest 单写者没有跨核竞争，可遍历完整槽宽。offline 事务完成前，
/// 不对未持有的离线环裸访，避免冻结路径反向取得新锁破坏 SQ→RQ→REAPQ→KL 锁序。
#[inline]
fn rq_scan_mask() -> u32 {
    if !hal::smp::par_enabled() {
        return ring_mask(berry_balface::PERCPU_SLOTS);
    }
    let held = rq_held_get() & ring_mask(berry_balface::PERCPU_SLOTS);
    if held != 0 {
        held
    } else {
        envelope_mask()
    }
}

/// RQ 持有掩码的容量钉板：掩码是 `u32`、位 = 核号——槽宽升过 32 须先换
/// [`Task::rq_held`] 的类型（`1u32 << 32` 溢出）。
const _: () = assert!(
    berry_balface::PERCPU_SLOTS <= 32,
    "RQ 持有掩码 u32 最多容 32 槽——升宽先换 Task::rq_held"
);


/// `rings` 条环（0..rings）的掩码。全掩码计算一律 u64 移位后截断（升宽检查单
/// ②）：`rings == 32` 不再是移位溢出点，≥ 32 即全 1（`const fn` 里不能调
/// `usize::min`——`Ord` 尚非 const trait，用 if 分支）。
#[inline]
const fn ring_mask(rings: usize) -> u32 {
    if rings >= 32 {
        u32::MAX
    } else {
        ((1u64 << rings) - 1) as u32
    }
}

/// CURRENT 为空时 RQ 持有掩码在 [`NULL_HELD`] 本核字里的位置：高 32 位起
/// （低 8 位是结构锁位）。
const NULL_RQ_SHIFT: u32 = 32;

/// RQ 持有掩码读：当前任务**逻辑持有**的环集合（位 = 核号）——此刻物理持有，
/// 或跨挂起的持有义务（切换舞蹈物理放、切回重取）。CURRENT 空读 [`NULL_HELD`]
/// 本核槽的高位（延杀包络在 park 环顶开合）。只在本核、IRQ 屏蔽窗内读写
/// （同 [`held_mark`]）。
///
/// 为什么不沿用 `held_locks` 的两位：那个字节只有 0 / 1 号环两位，而退化判定
/// 要的是「**这条**环持没持」。3 核以上，原先的映射把 2 号环也记在 RQ1 位上：
/// 包络里（位已置）去取 2 号环的锁会被当成重入而跳过物理取——不持锁访问；
/// 反过来 2 号核自己锁了本核环之后，再取 1 号环也是同一条错路。
#[inline]
fn rq_held_get() -> u32 {
    // SAFETY: 只读本核 CURRENT 指针；IRQ 屏蔽窗内。
    let cur = unsafe { current_task() };
    if !cur.is_null() {
        // SAFETY: cur 指向调度器拥有的在役 Task；rq_held 只有本核写。
        return unsafe { (*cur).rq_held };
    }
    (NULL_HELD[hal::smp::cpu_id() as usize].v.load(Ordering::Relaxed) >> NULL_RQ_SHIFT) as u32
}

/// RQ 持有掩码写（语境同 [`rq_held_get`]）。
#[inline]
fn rq_held_set(mask: u32) {
    // SAFETY: 同上。
    let cur = unsafe { current_task() };
    if !cur.is_null() {
        // SAFETY: 同上。
        unsafe { (*cur).rq_held = mask };
        return;
    }
    let cell = &NULL_HELD[hal::smp::cpu_id() as usize].v;
    let _ = cell.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
        Some((v & !(0xFFFF_FFFFu64 << NULL_RQ_SHIFT)) | ((mask as u64) << NULL_RQ_SHIFT))
    });
}

/// `cpu` 号环此刻是否被本核逻辑持有（位感知退化的判定源）。
#[inline]
fn rq_held_test(cpu: usize) -> bool {
    cpu < berry_balface::PERCPU_SLOTS && rq_held_get() & (1u32 << cpu) != 0
}

/// 置 / 清 `cpu` 号环的持有位（位与锁同窗：取到锁才置位，放锁之前先清位）。
/// `cpu` 须 `< PERCPU_SLOTS`（同 [`rq_lock_of`] 的 Safety 契约）。
#[inline]
fn rq_held_mark(cpu: usize, on: bool) {
    debug_assert!(cpu < berry_balface::PERCPU_SLOTS, "rq_held_mark：核号越槽宽");
    let mut mask = rq_held_get();
    if on {
        mask |= 1u32 << cpu;
    } else {
        mask &= !(1u32 << cpu);
    }
    rq_held_set(mask);
}

/// 取指定核队列锁（S-3c c-2b：RQ 结构面真取放——c-2a 落形字段的启用）。
/// 包络 = 一切环结构手术：pick（游标推进）、enqueue 接线、dequeue/unlink
/// 摘环、len/环走查读。**被选者置 Running 必须在放锁前落定**——被选者留环
/// （cur-in-ring），Running 标记是对核偷取的唯一结构屏障（`eligible` 只排
/// Running；picked-but-Ready 中间态在终态 = 同任务双核双跑）。prev 的
/// Ready 化同理入窗（其暴露面 = Ready 置位到切换 asm 落帧——过渡态由 KL
/// 全量遮蔽；C20 收缩时须另立切换护栏，c-2c 立法面）。
///
/// **位感知退化形（c-2c slice 2a）**：这条环已在持有掩码里（外层逻辑持有）
/// → 不物理取、返 `false`；配对 [`rq_unlock_of`] 收 `false` 同退化跳过。
/// 2a 全号仍全谱 ⇒ 位集在窗点恒零 ⇒ 退化支不可达（机制惰性就绪）；2b 入口
/// 位集预取后内层窗由此省物理取放。判定源 = [`rq_held_test`]（每任务 `u32`
/// 掩码，2026-12-09 smp-sched 道起）——不再看 `held_locks` 那两位。
///
/// 终态（slice 3-1b 起，§A112 原子刀落地）：RQ 号路径脱离 KL 包络，
/// KL> RQ 逆序边消解——RQ 锁独立串行，全局七层冻结序
/// （SQ>队列>REAPQ>表，KL 最内）单向成立。窗纪律同
/// `SLEEPQ_LOCK`：窗内禁切换（切点前必放）、不可重入（同核环同锁再取 =
/// 自死锁——EXIT_HOOK 可 wake_matching 入队，钩子面必须留在窗外）。
///
/// # Safety
/// IRQ 屏蔽；`cpu` < `PERCPU_SLOTS`。
#[inline]
unsafe fn rq_lock_of(cpu: usize) -> bool {
    if rq_held_test(cpu) {
        return false; // 已持有——外层逻辑持有，物理退化（c-2c slice 2a）
    }
    rq_acquire(cpu);
    rq_held_mark(cpu, true);
    if let Some(bit) = held_rq_bit(cpu) {
        held_mark(bit, true); // 0 / 1 号环：held_locks 的位照旧记（旧读者不动）
    }
    true
}

/// 放指定核队列锁（先清位后放——位与锁恒同窗；`phys=false` 退化窗不触
/// ——物理持有归外层，配对 [`rq_lock_of`] 的返回值）。
///
/// # Safety
/// 同 [`rq_lock_of`]。
#[inline]
unsafe fn rq_unlock_of(cpu: usize, phys: bool) {
    if !phys {
        return; // 退化窗——物理持有归外层
    }
    rq_held_mark(cpu, false);
    if let Some(bit) = held_rq_bit(cpu) {
        held_mark(bit, false);
    }
    rq_release(cpu);
}

/// 取/放本核队列锁（pick×8 + dequeue×3 直调面的便捷形——`rq()` 的锁侧
/// 同款按核分诊；语义/纪律/退化形同 [`rq_lock_of`]）。
///
/// # Safety
/// 同 [`rq_lock_of`]。
#[inline]
unsafe fn rq_lock() -> bool {
    rq_lock_of(hal::smp::cpu_id())
}

/// # Safety
/// 同 [`rq_unlock_of`]。
#[inline]
unsafe fn rq_unlock(phys: bool) {
    rq_unlock_of(hal::smp::cpu_id(), phys)
}

// ---- G3-3 lockdep 物理取放包装组（feature 关 = 纯转发零成本；spin.rs 零
// 依赖纪律不破——钩子挂语义命名层，非 SpinLock 本体）----
// 纪律：**只在物理取放点调**——位感知退化支（位已置跳物理取放）不触，故
// 钩子不记退化窗；SLEEPQ/REAPQ/RQ 全树物理直取点收敛到本组（runqueue.rs
// 方法保持纯净，RQ 类号由本组 idx 分诊）。

/// SLEEPQ_LOCK 物理取（lockdep 类 = SQ）。
#[inline]
fn sq_acquire() {
    #[cfg(feature = "lockdep")]
    hal::lockdep::acquire(hal::lockdep::CLASS_SQ);
    SLEEPQ_LOCK.acquire();
}

/// SLEEPQ_LOCK 物理放。
#[inline]
fn sq_release() {
    #[cfg(feature = "lockdep")]
    hal::lockdep::release(hal::lockdep::CLASS_SQ);
    SLEEPQ_LOCK.release();
}

/// REAPQ_LOCK 物理取（类 = REAPQ）。
#[inline]
fn reapq_acquire() {
    #[cfg(feature = "lockdep")]
    hal::lockdep::acquire(hal::lockdep::CLASS_REAPQ);
    REAPQ_LOCK.acquire();
}

/// REAPQ_LOCK 物理放。
#[inline]
fn reapq_release() {
    #[cfg(feature = "lockdep")]
    hal::lockdep::release(hal::lockdep::CLASS_REAPQ);
    REAPQ_LOCK.release();
}

/// 指定核 RQ 锁物理取，lockdep 通过 Rq(idx) 检查真实核号和升序。
///
/// # Safety
/// 同 [`rq_lock_of`]（IRQ 屏蔽；`idx` < `PERCPU_SLOTS`）。
#[inline]
unsafe fn rq_acquire(idx: usize) {
    #[cfg(feature = "lockdep")]
    hal::lockdep::acquire_rq(idx);
    rq_of(idx).lock_acquire();
}

/// 指定核 RQ 锁物理**非阻塞**取（F3——SMP-01 §3.3）：单次 CAS，失败即
/// 返 `false`（不自旋）。lockdep 只在成功后记——失败未持锁，不记（「只在
/// 物理取放点调」纪律的成功面形态）。
///
/// # Safety
/// 同 [`rq_acquire`]（IRQ 屏蔽；`idx` < `PERCPU_SLOTS`）。
#[inline]
unsafe fn rq_try_acquire(idx: usize) -> bool {
    if !rq_of(idx).try_lock_acquire() {
        return false;
    }
    #[cfg(feature = "lockdep")]
    hal::lockdep::acquire_rq(idx);
    true
}

/// 指定核 RQ 锁物理放。
///
/// # Safety
/// 同 [`rq_acquire`]。
#[inline]
unsafe fn rq_release(idx: usize) {
    #[cfg(feature = "lockdep")]
    hal::lockdep::release_rq(idx);
    rq_of(idx).lock_release();
}

// ---- F3（SMP-01 §3.3，2026-11-17 收口）：RQ 锁 try 面——tick 面 band 环扫
// 的非阻塞锁窗（永不阻塞 ⇒ 永不 wedge）----

/// **非阻塞**取指定核 RQ 锁（F3——SMP-01 §3.3 收口）：tick 面 band 环扫
/// （tick 入口 `band_period_sweep` 与 `FairBand::tick` 的 throttle_all/
/// unthrottle_all）的锁窗形态。缺口背景：三面此前都在**不持本环 RQ 锁**
/// 的屏蔽窗内扫环，与对核 `try_steal_one`（持本环 RQ 锁 unlink——被摘
/// 节点 prev/next 双字清 `None`，ringface `run_unlink`）存在走查撕裂窗
/// （§A113 族：免锁走查可读到半摘节点——`rq_next` 暂 `None`/游标已前移
/// ，环走查断言或提前截断均撕态）。直觉修法「tick 面把 band 扫收入
/// `rq_lock` 阻塞窗」被 wedge 判例否决：SVC 窗入口预持双 RQ 跨核忙等，
/// tick（IRQ 上下文）自旋抢锁 = 与对核「持锁等本核」成环——实测双核对
/// spin（RQ0/RQ1 锁地址对 0x…a68/0x…ab0，7.7K 切换即 wedge；`Fair::tick`
/// 调用点注沿革一八五）。本 try 形去掉自旋：**锁可用 → 持有 → 扫环
/// （安全）；不可用 → 立即让路跳过本轮**——永不等待 = 永不加入忙等环 =
/// 永不 wedge（失败是「迟一轮」不是「死」）。
///
/// 跳过为何可接受：①band 执法是幂等追认制——本锁的持有窗都是 ns 级
/// 临界段（偷取/pick 的 RQ 窗），连续跨多个 tick 边界全失败测度趋零，
/// 下轮 tick 重扫即追上（锁窗与 tick 边界不同尺度）；②F1 lazy 执法兜底
/// （`band.rs::lazy_enforce`）已在本核出选的 pick 扫描（`Fair::
/// scan_filtered`——生产八调用点全在本核 RQ 锁窗内）逐节点双向对账：
/// 限流补位/翻期清残留不依赖 tick 环扫（SMP-01 §4.1）；③单核无对核持有
/// 者，try 恒成功——单核行为逐位零漂移（ktest THRYLD「越线 tick 须置位
/// cur 限流位」/BANDM4 断言即此钉板）。
///
/// 返回 `None` = 未得锁（调用方跳过本轮）；`Some(phys)` = 已持锁，`phys`
/// 语义与配对放锁同 [`rq_lock_of`]（`true` = 物理取·held 位已记；`false`
/// = 位感知退化——外层窗已持，扫环同样安全）。退化支在 tick 语境结构性
/// 不可达（RQ 窗恒 IRQ 屏蔽 ⇒ 打断者必不在窗内）——留作与 [`rq_lock_of`]
/// 的对称防御。
///
/// # Safety
/// 同 [`rq_lock_of`]（IRQ 屏蔽；`cpu` < `PERCPU_SLOTS`；窗内禁切换、不可重入）。
#[inline]
unsafe fn try_rq_lock_of(cpu: usize) -> Option<bool> {
    if rq_held_test(cpu) {
        return Some(false); // 已持有——外层逻辑持有，物理退化（c-2c 同款）
    }
    if !rq_try_acquire(cpu) {
        return None; // 对核/他窗持有——非阻塞让路（wedge 判例：tick 面禁等待）
    }
    rq_held_mark(cpu, true);
    if let Some(bit) = held_rq_bit(cpu) {
        held_mark(bit, true);
    }
    Some(true)
}

/// 本核 RQ 锁 try 窗（[`try_rq_lock_of`] 的按核分诊便捷形——`rq_lock` 的
/// try 对应物）。**class 面出口**：`FairBand::tick` 的环执法两步经此入窗
/// （`pi_rq_lock` 同款安全包装形态——契约全在 doc，调用上下文 = tick
/// 〔IRQ 屏蔽〕或 ktest 单线程窗〔timer/IRQ 未启、TPIDR=0 → 核 0 无竞争〕
/// ）。返回值/跳过语义见 [`try_rq_lock_of`]。
pub fn try_rq_lock() -> Option<bool> {
    // SAFETY: 契约如上（调用语境 IRQ 屏蔽/单线程等价；本核号分诊）。
    unsafe { try_rq_lock_of(hal::smp::cpu_id()) }
}

/// 配对 [`try_rq_lock`]（`phys=false` 退化窗不触——物理持有归外层，语义
/// 同 [`pi_rq_unlock`]）。
pub fn try_rq_unlock(phys: bool) {
    // SAFETY: 同上。
    unsafe { rq_unlock(phys) }
}

/// 初始化调度器：`current = &IDLE_TASK`。须在 `spawn` / `yield_now` 前、`mm::init`
/// 后调用一次。S-2b：经 [`set_current`] 落**本核主位**（CPU0 `cpu0_init` 装槽
/// 后 init 写 SmpCpu0.current；未装窗回落 static——语义逐位对齐）。
pub fn init() {
    // SAFETY: 启动单线程、init 仅调用一次。
    unsafe {
        set_current(addr_of_mut!(IDLE_TASK));
        (*addr_of_mut!(IDLE_TASK))
            .on_cpu
            .store(true, Ordering::Release);
        // S-3b：capacity 填表（HAL 源——QEMU virt 同核 1024；真差异 = EAS v2+）。
        let t = &mut *addr_of_mut!(TOPO);
        // 这里保留raw mask：该统计/底层探针需要观察物理在场核，
        // 不参与任务放置或新执行目标选择。
        let online = hal::smp::online_cpu_mask();
        let span = if online == 0 { 1 } else { (32 - online.leading_zeros() as usize).min(berry_balface::PERCPU_SLOTS) };
        for c in 0..span {
            t.capacity[c] = if (online & (1u32 << c)) != 0 {
                hal::smp::cpu_capacity(c as u32)
            } else {
                0
            };
        }
        for c in span..berry_balface::PERCPU_SLOTS {
            t.capacity[c] = 0;
        }
        // CP-19 llc_mask（Wave 2CS）：EM 域位图作 LLC 代理源。
        fill_llc_mask(t);
        // CP-19 reserved 位（Wave 2CW）：bootparams `reserved_cpu` → 位图。
        fill_reserved_mask(t);
        // REAPQ 溢出 loud 额度分账（回收排水刀）：ktest 纪元的溢出样本
        // （REAPOV-K、REAPLK-K）在 init 之前已把四次额度用光，这里清零让
        // 运行期从零起算——写点全在 REAPQ 锁窗内，此刻 boot 单线程、IRQ
        // 屏蔽，无人持锁。先后序依赖见 REAPQ_WARNED 定义处注。
        REAPQ_WARNED = 0;
        // Wave 2BU：tierface 首接——HAL/EM → CpuSchedTier → per-intent
        // timer slack 的 utility/bg 两档（静态存；消费点 = intent::
        // timer_slack_ns_for_intent）。EM 注册先于本 init（main :1328），
        // classify 的对称位已可读。
        crate::tier::init();
    }
    // Wave 2CA：tierface FairBand 后台严格带门——C1/C2 移动与穿戴
    //（+ 热严重/唤醒洪泛/电量储备态）自动武装 BACKGROUND 带预算。
    // quota/period 走 iprofile `INTENT_BAND_TABLE[4]`（40ms / 250ms）；
    // `FairBand::arm` 的「已武装槽不覆写」合同保持 bootparams / ktest
    // 显式 configure 优先。非严格档（C3/C4 等）零动作——现行为零漂移。
    if crate::tier::fair_band_strict_bg() {
        if let Some(fb) = crate::class::class_fair_intent(crate::intent::INTENT_BACKGROUND) {
            let now = hal::timer::cntvct();
            let _ = fb.arm(now);
        }
    }
    // 探针族退役刀（2026-11-19）：S-6 ③b 自旋看门狗自装对撤除——spin bark
    // 槽安装（spin::set_spin_bark(spin_bark_hal)）与 KL 持者点名钩子安装
    //（kern_lock::set_kl_name_hook(current_name_ptrs)）随 spin_bark 全族
    // 退役（'spin!' 行宿主零消费者）。
}

/// S-3b（子案 §9.6 填充点）bring-up 成功后真化拓扑：`nr_cpus` 与 `capacity`
/// 全表从 HAL 单源取（Wave 2BB 起 `nr_cpus = hal::smp::nr_cpus()`，容量按
/// 在线核数逐槽填——4/6/8/16 核 bring-up 只改 HAL 计数，本面零改动）。
/// 调用点 = main `smp_active` 块（**par_enable 前**——gate 的 Release 序使
/// 本写入对副核 gate 后的一切读全可见；DAIF 屏蔽窗单写点）。单核形态不被
/// 调（`smp_active` 假）——零漂移。现消费者 = LB 金丝雀/未来 EAS 面；v1 pick
/// 不读 nr_cpus（放置路由读队列长），纯账面真化。
pub fn topo_smp_online() {
    // SAFETY: boot 单线程（DAIF 屏蔽窗）、一次性写；此后只读（topo() 契约）。
    unsafe {
        let t = &mut *addr_of_mut!(TOPO);
        // 这里保留raw mask：该统计/底层探针需要观察物理在场核，
    // 不参与任务放置或新执行目标选择。
    let online = hal::smp::online_cpu_mask();
        let nr = if online == 0 {
            1
        } else {
            (32 - online.leading_zeros() as usize).min(berry_balface::PERCPU_SLOTS)
        };
        t.nr_cpus = hal::smp::nr_cpus().min(berry_balface::PERCPU_SLOTS) as u32;
        for c in 0..nr {
            t.capacity[c] = if (online & (1u32 << c)) != 0 {
                hal::smp::cpu_capacity(c as u32)
            } else {
                0
            };
        }
        for c in nr..berry_balface::PERCPU_SLOTS {
            t.capacity[c] = 0;
        }
        // CP-19 llc_mask（Wave 2CS）：EM 域位图作 LLC 代理源。
        fill_llc_mask(t);
        // CP-19 reserved 位（Wave 2CW）：bootparams `reserved_cpu` → 位图。
        fill_reserved_mask(t);
    }
}

/// Wave 2AI ktest 面：把拓扑复位回单核形态——`topo_smp_online` 的
/// ktest 逆操作（ktest 在 sched::init 前跑，测试后必须复位，否则单核
/// boot 会被 2 核拓扑污染）。
pub fn topo_reset_kt() {
    // SAFETY: ktest 单线程（boot DAIF 屏蔽窗）、一次性写；此后只读。
    unsafe {
        *addr_of_mut!(TOPO) = Topo::single();
    }
}

// ---- S-3b 步 b-1：放置路由 + 跨核唤醒戳（子案 §9.4 义务⑧ / §8.C A4）----

/// 放置路由 v1：决定新任务的归属核（[`Task::home_cpu`] 定死一次的写入源）。
/// 判据全静态度——**永不读对核 park 态**（F-E6/F-A3 纪律）：
/// ①内核任务（`ttbr0==0`）恒 CPU0（内核串行纪元不变量）；
/// ②boot 裸表用户进程（`pinned==0`——ktest/boot 直构族，共享 BOOTSTRAP_HT/
/// 共表特形）恒 CPU0——S-2b user_only 出选臂（`pinned!=0`）判据的**放置面
/// 前移**：路由集 ≡ 旧副核出选集（恒等即正确性）；
/// ③单核形态（gate 关）恒 CPU0；
/// ④不可铺核（`spread==false`，b-1 判谳补）恒 CPU0——process 根
/// （服务/IPC 公民）路由上快核后以即时派发垄断共享通道槽（唤醒序/上限
/// 均救不了派发延迟差：快核 µs vs 本核轮转 ms——排障三连实证），v1 只铺
/// thread_start 的同进程计算线程（并行收益面）；b-2 偷取迁移再放开；
/// ⑤（律⑥不在席时）可铺核任务放置判据两路：**EAS 首接**（06 号评估终判管道②——
///   placement hint 有意见时 [`eas_place`] 能量感知选核先行，机会主义：
///   overutil/EM 无据/放不下 → None 回退下案；无意见 = 不进 EAS 面，
///   下案原样零漂移）＋**本核优先 + 深度失衡 K=2**：本核队列长 ≥ 对核
///   + 2 → 改道对核（「4-burst 第 3 个直接路由」语义；len 读 =
///   AtomicUsize 免锁读——c-2b slice 3 Q3 收口：C20 后表锁语境合法无
///   逆序边，K=2 启发式容忍跨核近似值）；Wave 2CU 起同环长平局时
///   **同 LLC 者胜**（locality 只做 tie-breaker，严格更空者仍胜）。
/// ⑥门控舰队的放置目标在席时（[`set_fleet_cpu`]；只有门控压测的 master
///   置位，生产恒不在席），过了律①到④的任务恒落目标核，律⑤的两路都不再
///   看——判序先于⑤。判序单源 `berry_balface::place_path`（host 钉板）。
/// 只在 spawn 调（新放语义）；wake/expire 再入队——expire 恒回 home；wake
/// 自 F4（2026-11-17，[`eas_wake_pick`]）起双门（触发 819/容量 768）条件
/// 性迁核（资格同偷取滤网：可铺核 ∧ 有地址空间——律①④在唤醒路上同样
/// 成立），防 sleeper 被唤醒方弹核由双门承接（F4 前恒 home 不改道）；b-2
/// 偷取迁移时随迁改写 home。
/// ktest 读面：对给定 Task 跑一次 `place()`（只读他核长度，不入环）。
pub fn place_kt(task: &Task) -> usize {
    place(task)
}

fn place(task: &Task) -> usize {
    let cpu = place_inner(task);
    // 亲和终检：`place_inner` 的候选集已收窄，但 `.unwrap_or(me)` 等 fallback 可能让本核穿透——
    // 本核不在 affinity 内时回退到亲和集内环最短者（平局取小号；全下线则保持 cpu——不饿死）。
    // **只对可跨核任务**（`cross_cpu_eligible`：spread ∧ ttbr0≠0）：内核任务 / spread=false 任务恒
    // CPU0 是结构律（KERN_LOCK 单核串行的根基），亲和位对它们不生效——否则 affinity=0b10 的
    // 内核任务会被终检推到 cpu1，撞上并发写者。
    if berry_balface::cross_cpu_eligible(task.spread, task.ttbr0)
        && !berry_balface::affinity_allows(task.affinity, cpu)
    {
        let cand = task.affinity & schedulable_cpu_mask();
        if cand != 0 {
            let (lens, _, _) = snapshot_peer_loads(cand);
            let mut best = cand.trailing_zeros() as usize;
            let mut best_len = lens[best];
            let mut m = cand & (cand - 1);
            while m != 0 {
                let c = m.trailing_zeros() as usize;
                if lens[c] < best_len {
                    best = c;
                    best_len = lens[c];
                }
                m &= m - 1;
            }
            return best;
        }
    }
    cpu
}

fn place_inner(task: &Task) -> usize {
    // 律②的架构开关：默认（aarch64、x86 未就绪）`pinned==0` 仍钉 CPU0；只有 HAL
    // 明确声明用户态 AP 能力就位的架构，才让显式 `spread` 的 boot 直构用户任务
    // 进律⑤的路由面。ttbr0==0 / !spread / 单核 三条恒在前面短路。
    if task.ttbr0 == 0 || !task.spread || !hal::smp::par_enabled()
        || (task.pinned == 0 && !hal::smp::user_ap_capable())
    {
        return 0;
    }
    // 判序单源 berry_balface（host 钉板）：舰队放置目标 → EAS 首接（管道②：
    // hint 有意见 → 能量感知选核）→ 深度失衡 K=2（Wave 2AW 起全域槽推广
    // `place_route_multi`——双核形与旧 `place_path` 逐位等价）。舰队目标被
    // 采纳时按「发起放置的核、被采纳的核」记一次采纳（见 FLEET_HITS 头注）。
    let me = hal::smp::cpu_id();
    let online_all = schedulable_cpu_mask();
    // CPU 亲和（硬约束）：affinity ≠ 0 时把候选集收窄为 online ∩ affinity——后续 EAS / LLC /
    // 深度失衡 / 带宽路由全在收窄集上算，一处改三路全覆盖。交集空（亲和核全下线）回退全集
    // ——亲和失效不饿死（syscall 入口已拒"当下全空"，运行期热插拔才会到这里）。
    let online = if task.affinity != 0 {
        let a = online_all & task.affinity;
        if a != 0 { a } else { online_all }
    } else {
        online_all
    };
    let reserved = topo_reserved_mask();
    let fleet = berry_balface::fleet_target_of(FLEET_CPU.load(Ordering::Relaxed));
    // 舰队目标在席就不问 EAS、不读各环长度（律⑥先于律⑤）。
    if let Some(cpu) = fleet.filter(|cpu| online & !reserved & (1 << cpu) != 0) {
        FLEET_HITS[me][cpu].v.fetch_add(1, Ordering::Relaxed);
        return cpu;
    }
    // NEW-P0-1：RT/deadline 宪法不变量——AI 策略放置指令永不路由 deadline/RT 任务。
    // Wave 2BV：tierface EAS 拓扑门（Linux 同律——对称拓扑无能量收益）。
    // `place()` 路由面吃门；`eas_place()`/`eas_pick_place()` 决策面不吃
    //（ktest 纯函数面零漂移——test_eas_place 直调决策面验算法，不受
    // 运行期拓扑门影响）。
    let eas = if task.prio_base >= crate::class::PRIO_DEADLINE
        || !crate::tier::eas_hetero_enabled()
    {
        None
    } else {
        eas_place_online(task.effective_policy_key(), online)
    };
    if let Some(cpu) = eas {
        return cpu;
    }
    // 深度失衡（全域槽）：读在线各环长度（`nr_online_cpus` 恒 ≤ PERCPU_SLOTS），
    // 非本核里取最小者；`mine ≥ min + K` 才改道，否则本核优先。
    // Wave 2CU（CP-19 llc_mask 消费面·放置）：同环长平局时**同 LLC 者胜**
    //（`topo_llc_mask(me)` 的 bit i = CPU i 与 me 共享 LLC——EM 域位图 ∩
    // 在线掩码）；严格更空者仍胜（locality 只做 tie-breaker）。
    // Wave 2DD（CP-19 容量感知放置首刀）：异构拓扑（在线核有效算力
    // 或 EM 域顶容量真实相异）时深度失衡判据改走容量归一化负载
    //（任务等价量：环长 × 1024 / 有效算力）——同一环长在小核上
    // 折算更高负载，放置真看见「小核更空 / 大核更挤」；对称拓扑
    let nr = cpu_mask_span(online);
    let (lens, caps, _) = snapshot_peer_loads(online);
    // K4 刀 1：MemoryBound（decode 的 KV-cache 扫描）反 LLC 亲和——多 LLC 机器上偏好**不在**
    // me_llc 的核，让并发 decode 分散到不同 LLC；单 LLC（`!me_llc & online == 0`）不动。
    let me_llc = topo_llc_mask(me);
    let me_llc = if task.phase == PHASE_MEMORY_BOUND {
        let other = !me_llc & online & !reserved;
        if other != 0 {
            other
        } else {
            me_llc
        }
    } else {
        me_llc
    };
    let asym = asymmetric_at(online, |i| caps[i]);
    let routed = berry_balface::place_route_multi_llc_cap_online(
        me,
        &lens[..nr],
        &caps[..nr],
        me_llc,
        reserved,
        asym,
        online,
    )
    .unwrap_or(me);
    // K4 刀 2：带宽感知后选——纯函数在 `balface::bandwidth_pick`（host 钉板四律）；这里只接
    // 线：MemoryBound 任务的 per-CPU 访存停顿（`CPU_DEMAND[cpu]` 高 16 位——AMU `mem_stall_cycles`
    // 差值的 EMA，QEMU 无 AMU 恒 0）驱动，`in_llc` = 反亲和选定的 LLC 域。
    if task.phase != PHASE_MEMORY_BOUND {
        return routed;
    }
    berry_balface::bandwidth_pick(
        routed,
        me_llc & online & !reserved,
        BW_RELAXED_Q10,
        |c| crate::dvfs::cpu_stall_q10(c),
        |c| lens[c],
    )
}

/// K4 刀 2：带宽"松"阈值（q10）——与 DVFS 的 `DSU_MEM_STALL_THRESH_Q10`（384）同值：
/// 低于它算计算密集（带宽有余），高于它算访存密集。`place()` 对 MemoryBound 任务用。
pub const BW_RELAXED_Q10: u32 = 384;

// ---- 门控舰队的放置目标（fw_cfg 门控压测专用；生产恒不在席）----
//
// 门控压测的 canary 量的是跨核那一段（TLB 广播、SGI 醒 park 环、对核上的
// 轮转），舰队落在 master 的对核是它的前置条件，不是被测的性质。放置启发式
// （本核优先 + 深度失衡 K=2）读的是两环当下的长度：留下的任务经偷取或唤醒
// 迁核堆到对核、本核环又短的时候，整批写者会全落本核，canary 就量不到跨核
// （雷册 §A177）。置位期间，过了 place() 前四条律的任务（可铺核 ∧ 有地址
// 空间 ∧ `pinned != 0` ∧ 双核形态）经 place() 恒落目标核；调用面只有门控
// master（起舰队前后各一行）。判序（先于 EAS 与深度失衡判据）与 K=2 的算术
// 由 host 纯面钉（`berry_balface::place_path`、`place_route_other`）；靴上
// 没有哪一面分得清直路与偷取、拉取——LB 相量的是「子进程不在 CPU0 上跑」
// 这个结果。
static FLEET_CPU: AtomicUsize = AtomicUsize::new(usize::MAX);
/// 舰队放置目标的采纳计数（只增），按两维分计：发起放置的核、被采纳的核。
/// master 起舰队前后各读一次「从自己所在核发起的放置」那一行的两个核——对核
/// 的差值不小于写者数（目标被读到并采纳），本核的差值为零（目标没写成自己
/// 所在核）。不分核、只读「目标核」一头的话，「对核」算错的 master 读的就是
/// 错的那一核，照样记满采纳数。只数从 master 所在核发起的放置：置位期间全机
/// 只有一个目标，别的核上发起的可铺核任务也落目标核，那些不是这个 master 的
/// 舰队。这个数证明的是「放置被判到了目标核」，不是「这些写者此刻在对核」
/// ——写者真在对核、真在那儿干活，由各相自己的结果断言量（对核的 canary
/// 命中、预算内跑满的轮数、宿主量的对核切换数）。
static FLEET_HITS: [[Counter; berry_balface::PERCPU_SLOTS]; berry_balface::PERCPU_SLOTS] =
    [const { [const { Counter::new() }; berry_balface::PERCPU_SLOTS] }; berry_balface::PERCPU_SLOTS];
// 目标核最终拿去索引 per-CPU 环（`rq_of`，全域 `PERCPU_SLOTS` 槽）；balface
// 的读法 `fleet_target_of` 以 PERCPU_SLOTS 为域——两个数必须相等，编译期钉住。
const _: () = assert!(berry_balface::PERCPU_SLOTS == 32, "per-CPU 环的槽数须等于 berry_balface::PERCPU_SLOTS");

/// 门控舰队的放置目标：`Some(cpu)` = 此后过了 place() 前四条律的任务（可铺核
/// ∧ 有地址空间 ∧ `pinned != 0` ∧ 双核形态）经 place() 恒落该核，EAS 与深度
/// 失衡判据都不看；`None` = 清除（恢复放置启发式）。`cpu` 须小于
/// `berry_balface::PERCPU_SLOTS`，越域即 panic（常开断言——本函数只有门控
/// master 调，生产不调）。
///
/// 不受它影响的任务：不可铺核的（process 根、无表内核任务）与 `pinned == 0`
/// 的——它们在 place() 的前四条律里就回了家核。master 自己是无表内核任务，
/// 靠唤醒迁核的资格门恒在 CPU0，目标核因此按「自己的对核」推。
///
/// 这是一个全局单槽，没有属主：同一靴至多一个 master 置位。窗口已经开着时
/// 再置位即 panic（常开断言）——两个 master 的窗口要是交错，后进的那个红在
/// 置位这一行上，不会悄悄盖掉先来的目标、再被先来的收尾清掉。
/// ktest 面：`place()` 是私有选择函数——这里暴露给 ktest 验"某 phase 下不炸"。
/// 生产代码不得调用。
pub fn place_for_ktest(task: &Task) -> usize {
    place(task)
}

/// K4 刀 1：阶段类常量（与 `berry_polface::SA_PHASE_*` 同值——sched 不依赖 polface，双钉）。
pub const PHASE_NONE: u8 = 0;
pub const PHASE_COMPUTE: u8 = 1;
pub const PHASE_MEMORY_BOUND: u8 = 2;
pub const PHASE_IO_BOUND: u8 = 3;
pub const PHASE_DISPLAY: u8 = 4;

/// 设当前任务的 phase（syscall 面 `sched_setattr` 的 `apply_sched_attr_to_task` 直写 Task 字段；
/// 这个是 sched 侧无 Task 指针的入口——供 ktest/内核其他面）。
pub fn set_current_phase(phase: u8) -> bool {
    if phase > PHASE_DISPLAY {
        return false;
    }
    let cur = current_task_ptr();
    if cur.is_null() {
        return false;
    }
    unsafe { (*cur).phase = phase };
    true
}

pub fn set_fleet_cpu(cpu: Option<usize>) {
    match cpu {
        Some(c) => {
            assert!(c < berry_balface::PERCPU_SLOTS, "set_fleet_cpu：目标核越域");
            if FLEET_CPU
                .compare_exchange(usize::MAX, c, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
            {
                panic!("set_fleet_cpu：舰队放置目标的窗口已经开着——同一靴至多一个 master 置位");
            }
        }
        None => FLEET_CPU.store(usize::MAX, Ordering::Relaxed),
    }
}

/// 舰队放置目标的累计采纳数（配 [`set_fleet_cpu`]）：从核 `origin` 发起的放置里，
/// 被核 `cpu` 采纳的次数。master 起舰队前后各读一次自己所在核那一行的两个核——
/// 对核的差值不小于写者数（目标被读到并采纳），本核的差值为零。两个下标的核域
/// 都是 `PERCPU_SLOTS`。
pub fn fleet_hits(origin: usize, cpu: usize) -> usize {
    FLEET_HITS[origin][cpu].v.load(Ordering::Relaxed) as usize
}

// ---- EAS 选核首接（06 号评估终判「水通管道」②：berry-em → place 放置消费）----
//
// 断点闭合：`policy::placement_hint`（动作空间①读出口）此前有产无消
// （01 号实测「placement hint 产」）——本节把它接进 berry-em `eas_pick_cpu`
// 两段选核（每域最高 spare capacity 候选 ∪ prev，最小能量边际胜出），
// 决策落 [`place`] 的放置路由。**hint 是 EAS 消费面第一入口**：policy 表
// 对该 key 无放置意见（0）→ 不进 EAS 面，spawn 维持 K=2 启发式——LB 金丝雀
// （smoke-smp 相 3 `c0==0`——K=2 深度失衡路由）零漂移；对称 QEMU 表下无 hint
// 的能量选核平局粘 prev（Linux EAS 不支持对称拓扑，berry-em 头注⑥），
// 直替 K=2 会把 4-burst 全钉本核——hint 门是机制与门禁双正确的形态。
// overutil 回退（Linux EAS 永远机会主义）：任一候选域成员核 util 超域顶
// 容量 80% → None 让位 K=2 负载均衡（`policy::placement_hint` 门控同律，
// 本面在快照 utils 上再判一次 = 与选核同一份数据，无 TOCTOU）。

/// 新任务 util 估计（spawn 放置面）：spawn 时刻任务无运行历史（v1 无
/// per-task PELT/util_est 记账面），EAS 选核的 task_util 取保守固定估计
/// 1/8 满格——非零使对称 QEMU 表下能量判据非退化（OPP 档界打包可判，
/// est=0 时加任务边际恒平局退化为纯 prev 偏好）；真值随 per-task util
/// 记账落地替换（调点调度 v1.3 §6 后续件）。
const SPAWN_UTIL_EST: u32 = 128;

/// EAS 放置决策（**纯决策面**——输入全注入，ktest 钉板对象）：
/// placement hint → berry-em `eas_pick_cpu` 的组合律。判序：
/// ①hint 词汇执法 + 域档映射：0（无意见）/越域值 → None 不进 EAS 面
/// （词汇 {1=偏 little, 2=偏 big} 在此消费面收口）；hint 经
/// `berry-emface::hint_prev_cpu` 按域顶容量序映射到目标域的最低在线
/// 成员核（无域数据/单域对称回退 {1→0, 2→1}——QEMU 零漂移）；
/// ②overutil 系统级门控（`eas_pick_cpu` 头注「调用侧」义务——任一
/// 候选域任一成员核 util 超域顶容量 80% → None，判定律单源
/// `berry_emface::overutil_judgment`）；③hint → prev_cpu 已在 ① 定
/// （经 prev 入座享 `eas_pick_cpu` 平局保护——「只在严格更省时迁移」=
/// 偏好而非钉死，能量严格更省仍可越 hint）；④`eas_pick_cpu` 两段选核
/// （EM 无据 / task_util 超域顶容量放不下 → None 同回退——spawn
/// 容量检查的决策面形态）。
pub fn eas_pick_place(
    domains: &[crate::em::EmDomain],
    utils: &[u32],
    hint: u8,
    task_util: u32,
) -> Option<usize> {
    eas_pick_place_bounded(domains, utils, hint, task_util, None, &[])
}

fn eas_pick_place_bounded(domains: &[crate::em::EmDomain], utils: &[u32], hint: u8,
                          task_util: u32, limits: Option<&[u32]>, ceilings: &[u32]) -> Option<usize> {
    use berry_emface::{em_max_capacity_of, hint_prev_cpu, overutil_judgment};
    // SMT 感知：忙同胞 = 物理执行资源被占。把每个 cpu 的 util 换成 max(自身, 兄弟) 只用于
    // **能耗计价与余量排序**（余量门控律不变：域顶门控、余量排序——pick_cpu_laws 钉板），并把
    // 原始 util 作为域内平局依据（同胞空闲时绝不往忙线程上叠）。
    let raw_utils = utils;
    let mut eff = [0u32; 32];
    let utils: &[u32] = if HAS_SMT.load(Ordering::Acquire) {
        let n = utils.len().min(32);
        eff[..n].copy_from_slice(&utils[..n]);
        for c in 0..n {
            let mut sib = SMT_PEERS[c].load(Ordering::Relaxed);
            while sib != 0 {
                let o = sib.trailing_zeros() as usize;
                sib &= sib - 1;
                if o < n {
                    eff[c] = eff[c].max(utils[o]);
                }
            }
        }
        &eff[..n]
    } else {
        utils
    };
    // ① 词汇执法 + 域档 prev 映射（单源 berry-emface——little/big 语义按
    // 域容量序取档，不再钉死 CPU0/CPU1；无域/单域对称回退旧值零漂移）。
    let prev = hint_prev_cpu(domains, utils.len(), hint)?;
    // ② overutil 门：候选域成员核逐判（快照 utils——与 ④ 同一份数据）。
    for d in domains.iter().filter(|d| d.npoints > 0) {
        let cap = em_max_capacity_of(d);
        for (cpu, &u) in utils.iter().enumerate() {
            if cpu >= 32 || d.cpu_mask & (1u32 << cpu) == 0 { continue; }
            let effective = match limits { Some(caps) => cap.min(*caps.get(cpu)?), None => cap };
            if overutil_judgment(u, effective) {
                return None; // 饱和回退：放置比较失真，让位负载均衡（Linux 同律）
            }
        }
    }
    // ④ 两段选核（③的 prev 已定；空域/放不下由 eas_pick_cpu 内部除名）。
    // Wave 2CX（CP-19 EAS 域内同 LLC 优先）：域内 spare capacity 平局时
    // 同 LLC 者胜——locality 只做 tie-breaker，严格更大 spare 者仍胜。
    // Wave 2CY（CP-19 reserved 位执法）：保留核不进 EAS 候选集
    //（`topo_reserved_mask()` 的 bit i = CPU i 保留给 housekeeping / advisor）。
    let llc_mask = topo_llc_mask(prev);
    let reserved_mask = topo_reserved_mask();
    let own: &[u32] = if HAS_SMT.load(Ordering::Acquire) { raw_utils } else { &[] };
    berry_em::eas_pick_cpu_llc_limited(
        domains, utils, task_util, prev, llc_mask, reserved_mask, limits, ceilings,
        if own.is_empty() { None } else { Some(own) },
    )
}

/// EAS 放置（**现役面收集** + 决策——[`place`] 的 SMP 消费面，ktest 直调
/// 面；par 门在 place() 不在此，决策面独立可测）。三源真值：EM 域表
/// （[`crate::em::em_domain`]——boot `em_register_qemu_virt` 注册）、
/// per-CPU util EWMA（[`crate::util::cpu_util`]——PM 频率信号同源读面）、
/// policy placement hint（[`crate::policy::placement_hint`]——overutil
/// 门控在彼，本面快照再判）。hint 无意见/overutil/EM 无据/放不下 →
/// None（place() 回退现役 K=2 启发式）。
///
/// Wave 2AJ：`utils` 快照改用**频/容不变利用率**——小核/降频核上的
/// 占空比不再被当作满频不变量，spawn-EAS 的 overutil 门与能量比较
/// 不再系统性失真；对称满频 QEMU 上 `scale==1024`，不变量 == 原占空比，
/// 既有行为零漂移。换算单源 [`crate::policy::invariant_util`]，与头一道门
/// `placement_hint` 里的 [`crate::policy::any_overutilized_invariant`] 同一处
/// ——原先这里的私有 `invariant_util_snapshot` 与它同式，合成一份。
///
/// Wave 2BW/2CC：utils 快照从硬编码 2 核升**全域槽**（`UTIL_NR_CPU` = 32）——
/// 4/6/8/16 核拓扑不再只看 CPU0/1；切片长 = `nr_online_cpus()`（真在线
/// 核数单源——`hint_prev_cpu` / `eas_pick_cpu` 按切片长裁候选域与兄弟核）。
pub fn eas_place(task_key: u64) -> Option<usize> {
    eas_place_online(task_key, schedulable_cpu_mask())
}

fn eas_place_online(task_key: u64, online: u32) -> Option<usize> {
    // 统一在 eas_pick_place 中对同一份工作量判过载，避免每次先做一遍全核查询。
    let mut hint = crate::policy::placement_hint_ungated(task_key);
    // Wave 2CL：policy hint 无意见（0）时，运行期设备情况可给「偏 little」
    // 的省电偏置（热严重 / 熄屏 AOD / 电量储备——`tier::runtime_placement_bias`
    // 单源）；显式 hint（1/2）不被覆写——策略面优先于设备情况偏置。
    if hint == 0 {
        hint = crate::tier::runtime_placement_bias();
    }
    if !matches!(hint, 1 | 2) { return None; }
    let mut domains = [crate::em::EmDomain::EMPTY; crate::em::EM_DOMAINS_MAX];
    let loads = crate::em::CpuLoads::sample(online);
    let mut ceilings = [u32::MAX; crate::em::EM_DOMAINS_MAX];
    let mut modeled = 0;
    let mut n = 0;
    for i in 0..crate::em::EM_DOMAINS_MAX {
        if let Some(d) = crate::em::em_domain(i) {
            let mut live = d;
            live.cpu_mask &= online;
            if live.cpu_mask == 0 {
                continue;
            }
            ceilings[n] = loads.khz[i];
            modeled |= live.cpu_mask;
            domains[n] = live;
            n += 1;
        }
    }
    // Wave 2BW/2CC：utils 快照从硬编码 2 核升全域槽（`UTIL_NR_CPU` = 32）——
    // 4/6/8/16 核拓扑不再只看 CPU0/1；切片长 = `nr_online_cpus()`（真在线
    // 核数单源——`hint_prev_cpu`/`eas_pick_cpu` 按切片长裁候选域与兄弟核）。
    let nr = cpu_mask_span(online);
    let mut bits = online & !modeled;
    while bits != 0 {
        let c = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        // 无 EM 的核只要有负载，就没有比较能耗的依据（沿用 overutil 保守回退）。
        if loads.work[c] != 0 { return None; }
    }
    let picked = eas_pick_place_bounded(&domains[..n], &loads.work[..nr], hint, SPAWN_UTIL_EST,
                                        Some(&loads.caps[..nr]), &ceilings[..n]);
    // 探针族退役刀（2026-11-19）：EAS 决策日志面退役（EAS_LOG_CNT/
    // EAS_LOG_EVERY + 首调/每 256 次的「EAS place」打印块——宿主零消费者，
    // run-smp 实测零 Some 行在案）；决策管道（eas_place/eas_pick_place/
    // placement hint 消费）保留——生产放置路由 + ktest test_eas_place
    // 直调钉板。
    picked
}

/// 入队 + 跨核唤醒戳（义务⑧回归——S-3a 判词降级件，发送条件就此成立：
/// 路由/归属使「目标核队列真有货」恒真，深 park 核的 peek 不再被恒 Ready
/// child 遮蔽）。发送判据 = `cpu != cpu_id()` 两静态度，**绝不读对核 park
/// 态**（F-E6/F-A3）；单核形态（gate 关）本核恒等 → 零发送（零漂移）。
/// 副核收 SGI → eret 回 park 环 → `park_recheck` 读**本核**队列自然出选
/// （S-3a 睡穿边界收口）。
///
/// # Safety
/// KERN_LOCK/IRQ 屏蔽窗内（spawn/wake/expire 调用面契约）。目的地可随生命周期改变。
unsafe fn enqueue_with_kick(task: &mut Task, requested_cpu: usize) -> usize {
    enqueue_with_kick_mode(task, requested_cpu, false)
}

/// 入队的内部变体：`launch_boost=true` 时，必须在最终路由 CPU 已经锁定、任务已入环、
/// 但跨核 SGI 尚未发送的窗口登记 boost。这样不会把 boost 写到 race 中下线后被重新路由的旧 CPU，
/// 也不会让远端核先收到 SGI、先运行首帧再看到需求地板。
unsafe fn enqueue_with_kick_mode(task: &mut Task, requested_cpu: usize, launch_boost: bool) -> usize {
    let reserved = topo_reserved_mask();
    // SVC 进入后若有新 CPU 上线，不能在已持 KL/REAPQ 的情况下补取它的 RQ。
    let held = rq_held_get();
    let mut allowed = if held == 0 { u32::MAX } else { held };
    let cpu = loop {
        let online = schedulable_cpu_mask() & allowed;
        // 亲和（硬约束）——所有入环的汇聚点：`expire_timeouts` 的 `timeout_target` 不知道亲和，
        // 超时唤醒会把亲和任务放到 mask 外；候选集收窄到 online ∩ affinity 在纯函数内做
        // （`enqueue_target_cpu_aff`，host 钉板）。
        // 平台契约：boot 核不可下线；单次最多排除 31 个漂移目标。
        let cpu = berry_balface::enqueue_target_cpu_aff(
            requested_cpu, online, reserved, task.spread, task.ttbr0, task.affinity,
        );
        assert!(online & (1 << cpu) != 0, "enqueue: no reachable online CPU for task");
        debug_assert!(berry_balface::ring_insert_ok(task.spread, task.ttbr0, cpu));
        let epoch = hal::smp::cpu_phase_epoch(cpu);
        let phys = rq_lock_of(cpu);
        if !cpu_phase_epoch_is(cpu, hal::smp::CpuPhase::Online, epoch) {
            rq_unlock_of(cpu, phys);
            allowed &= !(1 << cpu);
            continue;
        }
        // 只在目标 RQ 及 epoch 双重确认后记迁移；不把候选、重试或首次 spawn 记成迁移。
        if task.state == TaskState::Blocked && task.home_cpu as usize != cpu {
            task.last_mig_ns = hal::timer::ticks_to_ns(task.wake_ts_vct.load(Ordering::Relaxed));
        }
        task.home_cpu = cpu as u8;
        class_of_task(task).enqueue_on(task, rq_of(cpu));
        rq_unlock_of(cpu, phys);
        break cpu;
    };
    if launch_boost && crate::intent::wants_wake_boost(task.intent_effective) {
        crate::dvfs::dvfs_wake_boost(cpu, crate::dvfs::now_ns());
    }
    if cpu != hal::smp::cpu_id() && hal::smp::par_enabled() {
        // SAFETY: 写 GICD_SGIR（EL1）；List 位图 = 路由目标核。
        unsafe {
            hal::gic::send_sgi(
                hal::gic::SGI_RESCHEDULE,
                hal::gic::SgiTarget::List(1u32 << cpu),
            )
        };
    }
    cpu
}

/// 生成一个内核线程：分配 32 KiB 栈 + 接线 + 入 runqueue（无地址空间）。
///
/// **调用方须保证 IRQ 屏蔽**（alloc/enqueue 不可被打断——plan「IRQ 热路径零分配」）：
/// Step 3 main 在 boot 屏蔽态调用；Step 6+ 若从任务体 spawn，需自行 disable/enable 包络。
/// v1 不回收栈（leak；Step 7+ 加 reap）。
pub fn spawn(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8]) {
    spawn_as(entry, arg, name, 0, 0);
}

/// Architecture bring-up hook: place a **kernel-only** task on an explicitly
/// selected online RQ. It bypasses normal placement because `ttbr0==0` tasks
/// are intentionally CPU0-pinned in production. The hook is used only while
/// an architecture is proving its shared park/timer path; user tasks still
/// require a per-CPU TSS/GS and must not call it.
pub fn spawn_kernel_on_cpu(entry: extern "C" fn(usize) -> !, arg: usize,
                           name: &'static [u8], cpu: usize) -> bool {
    let saved = hal::irq_save();
    let task = alloc::boxed::Box::leak(Task::new_kernel_with_as(entry, arg, name, 0, 0));
    crate::intent::apply_uclamp(task, task.intent_effective);
    let ok = if cpu >= berry_balface::PERCPU_SLOTS
        || schedulable_cpu_mask() & (1u32 << cpu) == 0
    {
        false
    } else {
        let epoch = hal::smp::cpu_phase_epoch(cpu);
        let phys = unsafe { rq_lock_of(cpu) };
        let ok = cpu_phase_epoch_is(cpu, hal::smp::CpuPhase::Online, epoch);
        if ok {
            task.home_cpu = cpu as u8;
            class_of_task(task).enqueue_on(task, unsafe { rq_of(cpu) });
        }
        unsafe { rq_unlock_of(cpu, phys) };
        if ok && cpu != hal::smp::cpu_id() && hal::smp::par_enabled() {
            // SAFETY: the target was checked online and the gate is open.
            unsafe {
                hal::gic::send_sgi(hal::gic::SGI_RESCHEDULE,
                                   hal::gic::SgiTarget::List(1u32 << cpu));
            }
        }
        ok
    };
    hal::irq_restore(saved);
    ok
}

/// 同 [`spawn`]，但挂地址空间（2b-2）：`ttbr0` 页表 PA + `asid`（0/0 = 无 AS）。
/// 表须已填好且对页表走查可见（调用方 `dsb ish`），activate 只管寄存器。
pub fn spawn_as_spread(entry: extern "C" fn(usize) -> !, arg: usize,
                          name: &'static [u8], ttbr0: usize, asid: u16) {
    let task: &'static mut Task =
        alloc::boxed::Box::leak(Task::new_kernel_with_as(entry, arg, name, ttbr0, asid));
    crate::intent::apply_uclamp(task, task.intent_effective);
    // S-6：显式可迁移内核带 AS 任务（矩阵对等金丝雀）。服务/ pager 根任务
    // 保持 spread=false 恒家核；跨核偷取只消费显式可迁移面。
    task.spread = true;
    unsafe {
        let cpu = place(task);
        unsafe { enqueue_new_with_launch_boost(task, cpu) };
    }
}

pub fn spawn_as(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8],
                ttbr0: usize, asid: u16) {
    // SAFETY: CURRENT 已由 init 设好；allocator 已就绪。
    let task: &'static mut Task =
        alloc::boxed::Box::leak(Task::new_kernel_with_as(entry, arg, name, ttbr0, asid));
    crate::intent::apply_uclamp(task, task.intent_effective);
    unsafe {
        let cpu = place(task);
        unsafe { enqueue_new_with_launch_boost(task, cpu) };
    }
}

/// 同 [`spawn`]，但带基础优先级（4-3b PI 验收：高优 client 的捐赠源）。
/// `prio` 直接落 `prio_base`/`prio_effective` 双字段（pick 出选看 effective，
/// 4-3a）——boot 可信语境一步到位。
pub fn spawn_with(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8],
                  prio: i32) {
    // SAFETY: 同 spawn_as（CURRENT 已设、allocator 就绪）。
    let task: &'static mut Task =
        alloc::boxed::Box::leak(Task::new_kernel_with_as(entry, arg, name, 0, 0));
    crate::intent::apply_uclamp(task, task.intent_effective);
    task.prio_base = prio;
    task.prio_effective = prio;
    unsafe {
        let cpu = place(task);
        unsafe { enqueue_new_with_launch_boost(task, cpu) };
    }
}

/// 同 [`spawn_with`]，但挂内核侧**私有 handle 表** tag（4-5 前置：常驻内核服务
/// 不进共享内核侧表——PI 受捐判定按持有表反查，共享表上的睡眠者会被视作持有
/// 表内一切 handle（4-3b v1 粒度），常驻任务 = 每轮捐赠周期错捐 + 级联）。
/// `tag` 须为 boot 侧 `Box::leak` 常驻 `HandleTable` 指针（内核 crate 分配，
/// 此处不透明 usize；语义层 `caller_table` EL1 分支与 `pi::holder_table` 均按
/// 非 0 tag 走私有表——与 EL0 每进程表同粒度）。
pub fn spawn_with_tag(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8],
                      prio: i32, tag: usize) {
    assert!(tag != 0, "spawn_with_tag：tag 不得为 0（共享表任务用 spawn/spawn_with）");
    // SAFETY: 同 spawn_as（CURRENT 已设、allocator 就绪）。
    let task: &'static mut Task =
        alloc::boxed::Box::leak(Task::new_kernel_with_as(entry, arg, name, 0, 0));
    crate::intent::apply_uclamp(task, task.intent_effective);
    task.prio_base = prio;
    task.prio_effective = prio;
    task.proc_tag = tag;
    unsafe {
        let cpu = place(task);
        unsafe { enqueue_new_with_launch_boost(task, cpu) };
    }
}

/// 生成一个**用户**线程（2b-4 首个 EL0）：内核栈 + `new_user` 上下文（首切经
/// trampoline `eret` 降 EL0）+ 入 runqueue。`entry_va`/`sp0_va` 是用户 VA（该 AS
/// 已映射、AP 放行 EL0）。`proc_tag` = 所属进程标签（3-4a：syscall 层解释为该
/// 进程的 handle 表指针——EL0 syscall 按任务派发到自己的表；0 = 无表）。
/// 前置同 [`spawn`]（IRQ 屏蔽态）。
pub fn spawn_user(entry_va: usize, arg: usize, sp0_va: usize, name: &'static [u8],
                  ttbr0: usize, asid: u16, proc_tag: usize) {
    // boot 可信语境一步到位；EL0 路径（process_start）走 [`try_spawn_user`]
    // 折 -ENOMEM（3b3 H2——原 Task 装配内嵌 vec!/Box::new，OOM 直接 abort）。
    // 返回的任务指针 boot 手搭场景不消费（无 Process 钉住——UserProcess 裸表
    // 形态），丢弃即可。
    try_spawn_user(entry_va, arg, 0, [0; 4], sp0_va, name, ttbr0, asid, proc_tag, 0, 0, false)
        .expect("spawn_user：用户任务装配（boot 可信语境）");
}

/// 同 [`spawn_user`] 但入口带第二参（x1 = boot env 旗标面——06 号修窗件 1
/// 后半：内核 boot 期消费的 fw_cfg 键值随 spawn 递 EL0 服务，零新 ABI/
/// 零句柄槽位重排；现役消费者 = svcmgr demo-face 门）。旗标位定义归内核
/// crate（[`crate`] 边界外——语义层 `USER_ENV_*` 常量镜像）。
pub fn spawn_user_env(entry_va: usize, arg: usize, env: usize, sp0_va: usize,
                      name: &'static [u8], ttbr0: usize, asid: u16, proc_tag: usize) {
    try_spawn_user(entry_va, arg, env, [0; 4], sp0_va, name, ttbr0, asid, proc_tag, 0, 0, false)
        .expect("spawn_user_env：用户任务装配（boot 可信语境）");
}

/// 同 [`spawn_user`] 但 try 化（3b3 审查 H2）：32 KiB 栈 / TCB 装箱任一 OOM 返
/// `None`、**不入队、零副作用**——EL0 经 `process_start` 触发时内核侧折
/// -ENOMEM（原路径 abort = EL0 可触发内核 panic，违 ABI §8.0）。前置同
/// [`spawn`]（IRQ 屏蔽态）。
///
/// Plan B v0.5：返回新任务的裸指针（usize 不透明值——语义层写入 `pinned`
/// 钉住字段；crate 边界纪律同 `proc_tag`）。返回时**尚未入环**——入环
/// 拆至 [`enqueue_prepared_user`]（F-E1/S-6：SMP 下入环后即可被对核偷取，
/// 调用侧簿记须先完成）；指针即 `&'static mut Task` 的地址（Box::leak）。
pub fn try_prepare_user(entry_va: usize, arg: usize, arg1: usize, tls: [usize; 4], sp0_va: usize,
                         name: &'static [u8], ttbr0: usize, asid: u16, proc_tag: usize,
                         pinned: usize, thread_key: usize, spread: bool) -> Option<usize> {
    let task = Task::try_new_user_with_as(entry_va, arg, arg1, tls, sp0_va, name, ttbr0, asid, proc_tag)?;
    // SAFETY: CURRENT 已由 init 设好；allocator 已就绪；IRQ 屏蔽态。
    let task: &'static mut Task = alloc::boxed::Box::leak(task);
    // F-E1 / S-6 SMP：pinned/thread_key/spread 在 enqueue 前写入。SMP 下
    // 远端核可能在入环后立刻偷取并运行新任务；一切调用侧簿记（started、
    // live_threads、retain、调度属性）都必须在 enqueue 前完成。
    task.pinned = pinned;
    task.thread_key = thread_key;
    task.spread = spread;
    // CP-13 v3（Wave 2DB）：用户线程发 per-thread 策略键（0 = 内核任务 /
    // boot 手搭任务哨兵——不进本分支）。发号点与 thread_key 写入同窗
    // （enqueue 前——对核偷取后立即可见稳定键）。
    if thread_key != 0 {
        task.thread_policy_key = NEXT_THREAD_POLICY_KEY.fetch_add(1, Ordering::Relaxed);
    }
    crate::intent::apply_uclamp(task, task.intent_effective);
    Some(task as *mut Task as usize)
}

/// 把 [`try_prepare_user`] 产出的已初始化任务入环。调用侧必须已完成一切
/// 可被新任务退出钩子/属性消费观察的簿记；本函数不再分配、不可失败。
///
/// # Safety
/// IRQ 屏蔽窗内；`task` 来自 `try_prepare_user` 且尚未入任何 runqueue。
pub unsafe fn enqueue_prepared_user(task_ptr: usize) {
    let task = task_ptr as *mut Task;
    // SAFETY: 上述调用契约；place 只读本/对核长度。
    let cpu = place(unsafe { &*task });
    // SAFETY: 同 try_spawn_user 旧路径。
    unsafe { enqueue_new_with_launch_boost(&mut *task, cpu) };
}
/// 首次入队 = 启动（应用冷启动的首帧链、新线程的第一跑）——交互意图此刻最需要爆发，却只有
/// 之后的唤醒才抬频。与两条唤醒路径同一挂点语义：目标核 60ms 需求地板（切片 14 续）。
unsafe fn enqueue_new_with_launch_boost(task: &mut Task, cpu: usize) -> usize {
    enqueue_with_kick_mode(task, cpu, true)
}

/// Architecture bring-up hook: enqueue a [`try_prepare_user`]-produced user task
/// on an explicitly chosen online RQ, bypassing `place()` (whose rules ②③ pin
/// boot-table user tasks to CPU0). Only for an architecture proving its
/// user-mode AP path (per-CPU TSS/syscall/CR3 all in place); production routing
/// must keep using [`enqueue_prepared_user`].
///
/// # Safety
/// IRQ-masked window; `task_ptr` from [`try_prepare_user`], not yet enqueued;
/// the caller has finished every piece of bookkeeping a remote pick could observe.
pub unsafe fn enqueue_user_on_cpu(task_ptr: usize, cpu: usize) -> bool {
    let task = task_ptr as *mut Task;
    if cpu >= berry_balface::PERCPU_SLOTS || schedulable_cpu_mask() & (1u32 << cpu) == 0 {
        return false;
    }
    let epoch = hal::smp::cpu_phase_epoch(cpu);
    let phys = unsafe { rq_lock_of(cpu) };
    let ok = cpu_phase_epoch_is(cpu, hal::smp::CpuPhase::Online, epoch);
    if ok {
        (*task).home_cpu = cpu as u8;
        class_of_task(&*task).enqueue_on(&mut *task, unsafe { rq_of(cpu) });
    }
    unsafe { rq_unlock_of(cpu, phys) };
    if ok && cpu != hal::smp::cpu_id() && hal::smp::par_enabled() {
        // SAFETY: target checked online; the gate is open.
        unsafe {
            hal::gic::send_sgi(hal::gic::SGI_RESCHEDULE, hal::gic::SgiTarget::List(1u32 << cpu));
        }
    }
    ok
}

/// Place a [`try_prepare_user`]-produced user task through the production
/// `place()` routing (rules ①–⑥, including the `user_ap_capable` gate) and
/// enqueue it. The bring-up counterpart of [`enqueue_user_on_cpu`]: same
/// preconditions, but the target CPU is chosen by the scheduler, not the caller.
///
/// # Safety
/// IRQ-masked window; `task_ptr` from [`try_prepare_user`], not yet enqueued;
/// all bookkeeping a remote pick could observe is already complete.
pub unsafe fn enqueue_user_routed(task_ptr: usize) -> usize {
    let task = task_ptr as *mut Task;
    let cpu = place(unsafe { &*task });
    unsafe { enqueue_new_with_launch_boost(&mut *task, cpu) }
}

pub fn try_spawn_user(entry_va: usize, arg: usize, arg1: usize, tls: [usize; 4], sp0_va: usize,
                      name: &'static [u8], ttbr0: usize, asid: u16, proc_tag: usize,
                      pinned: usize, thread_key: usize, spread: bool) -> Option<usize> {
    let task_ptr = try_prepare_user(
        entry_va, arg, arg1, tls, sp0_va, name, ttbr0, asid, proc_tag,
        pinned, thread_key, spread,
    )?;
    // SAFETY: prepare 返回尚未入环；本 wrapper 无调用侧额外簿记。
    unsafe { enqueue_prepared_user(task_ptr) };
    Some(task_ptr)
}

/// 当前任务的进程标签（3-4a per-process handle 表派发用）。0 = 无（内核任务/
/// `init` 之前的 boot 期——ktest 在 `init` 前跑，此时 CURRENT 为 null → 0）。
/// 语义归 `内核` crate；本函数只透传，单核只读。
pub fn current_tag() -> usize {
    // SAFETY: 只读；锁窗/屏蔽窗内单核顺序访问（写点全在切换原语锁窗）。
    let cur = unsafe { current_task() };
    if cur.is_null() {
        0
    } else {
        unsafe { (*cur).proc_tag }
    }
}

/// 读取当前运行任务的不透明单调策略键（不暴露原始 EL1 堆指针 `proc_tag`）。
/// CP-13 v3（Wave 2DB）：用户线程优先返回 **per-thread** 键
/// （`thread_policy_key`）；内核任务 / boot 手搭任务回退进程级
/// `policy_key` / `proc_tag`。
pub fn current_policy_key() -> u64 {
    // SAFETY: 同 `current_tag`。
    let cur = unsafe { current_task() };
    if cur.is_null() {
        0
    } else {
        unsafe { (*cur).effective_policy_key() }
    }
}

/// Wave 0 W0-7b：为刚经 [`try_prepare_user`] 构造但尚未入环的任务写入进程级不透明策略键。
///
/// # Safety
/// `task_addr` 须为刚由 `try_prepare_user` 返回且尚未入环的有效 `Task` 地址。
pub unsafe fn set_task_policy_key(task_addr: usize, key: u64) {
    if task_addr != 0 {
        (*(task_addr as *mut Task)).policy_key = key;
    }
}

/// 撤销当前任务的地址空间快照（根 Vmar 自杀形——`kernel/src/vmar.rs` 拆树步
/// 在「本核 TTBR0 正在本树」时随本核脱离一并调用）：当前任务的 `ttbr0`/
/// `asid` 快照若仍指 `l1_pa`，改写为内核空表 `(0, 0)` 并返 true。此后它若
/// 在 eret 前被切走再切回，`activate_if_changed` 按快照激活的是空表（下一
/// 趟 EL0 取指即翻译故障进杀链），而不是拿已归还、可能易主的表树帧地址
/// 当页表走查。快照不指它（或 CURRENT 为 null——init 前）则零动作返 false。
/// 调用语境：当前任务的 SVC 窗（IRQ 屏蔽——CURRENT 与快照字段的写者互斥；
/// 快照的其余写点只在装配期，此刻不在场）。
pub fn revoke_current_aspace(l1_pa: usize) -> bool {
    // SAFETY: 屏蔽窗内单核读写；cur 非空时是调度器钉入的活跃任务。
    unsafe {
        let cur = current_task();
        if cur.is_null() || (*cur).ttbr0 != l1_pa {
            return false;
        }
        (*cur).ttbr0 = 0;
        (*cur).asid = 0;
        // 撤销之后它成了不可跨核的任务（无表）：家核拨回 CPU0——此后若再入队
        // （唤醒、超时回家）落的是 CPU0 的环，入环位的结构断言才成立。
        (*cur).home_cpu = 0;
    }
    true
}

/// cbox（黑匣子）读面：当前任务调试名。空态（boot 早期 CURRENT null / 副核
/// park）= None——调用方落 `(boot)` 类占位名。读侧契约同 [`current_task`]
/// （屏蔽窗/锁窗内读；cbox 钩子在异常入口 PSTATE.I=1 下调用，满足）。
pub fn current_task_name() -> Option<&'static [u8]> {
    // SAFETY: 读侧契约同 current_task（见上）；空指针判空先行。
    let p = unsafe { current_task() };
    if p.is_null() {
        None
    } else {
        // SAFETY: 指针来自调度器钉入槽（活跃任务，生命周期至退出回收）；
        // name 是 &'static [u8] 只读域。
        Some(unsafe { (*p).name })
    }
}

/// 当前任务的页表基址 PA、ASID 与调试名（EL0 故障站点取证：与 TTBR0_EL1/
/// CONTEXTIDR_EL1 的硬件读值对照——两者不等即「在跑的表不是任务账上的表」）。
/// 空态（boot 早期 CURRENT null / 副核 park）= `(0, 0, 空名)`。读侧契约同
/// [`current_task_name`]。
pub fn current_aspace() -> (usize, u16, &'static [u8]) {
    // SAFETY: 读侧契约同 current_task；空指针判空先行。
    let p = unsafe { current_task() };
    if p.is_null() {
        (0, 0, b"")
    } else {
        // SAFETY: 指针来自调度器钉入槽；三字段皆任务存活期内的只读域。
        unsafe { ((*p).ttbr0, (*p).asid, (*p).name) }
    }
}

/// Wave 2CJ：覆写当前任务的 timer slack 帽（0x63 timer_set 三元组的 slack
/// 槽）。`u64::MAX` = 未覆写（走全局帽/intent 表）；有限值 = 本任务下一次
/// 睡眠的显式 slack 帽（LATE-only）。调用点 = `sys_timer_set`（SQ_RQ 锁窗
/// 内——与 `block_current` 同窗，无并发撕裂）。
pub fn set_current_timer_slack(ns: u64) {
    // SAFETY: 写侧契约同 current_task（SVC 锁窗/屏蔽窗内单核顺序访问；
    // timer_slack_ns 是本任务私有域，无跨核读者）。
    let cur = unsafe { current_task() };
    if !cur.is_null() {
        unsafe { (*cur).timer_slack_ns = ns };
    }
}

/// Wave 2CJ：清回当前任务的 timer slack 覆写位（`timer_set` 睡醒后的一次
/// 性收口——下一次睡眠回到全局帽/intent 表）。调用点 = `sys_timer_set`
/// 尾（block 返回后）。幂等（已清再清无漂移）。
pub fn clear_current_timer_slack() {
    // SAFETY: 同上。
    let cur = unsafe { current_task() };
    if !cur.is_null() {
        unsafe { (*cur).timer_slack_ns = u64::MAX };
    }
}

/// 当前任务钉住的 Process 对象键（C-4b `process_terminate` 的自杀判别用）：
/// `Task.pinned` 只读透传（写点 = [`try_spawn_user`] 装配期，F-E1 前移）。
/// 0 = 无（内核任务 / boot 裸表用户进程 / ktest 期 CURRENT=null）——调用方
/// 拿它跟目标 Process ObjRef 地址比对，0 恒不等任何在表对象指针。单核只读。
pub fn current_pinned() -> usize {
    // SAFETY: 只读；锁窗/屏蔽窗内单核顺序访问（写点全在切换原语锁窗）。
    let cur = unsafe { current_task() };
    if cur.is_null() {
        0
    } else {
        unsafe { (*cur).pinned }
    }
}

/// 1.1/S3-a：冻结前置谓词——按钉住键扫描，任一任务命中即返 false。
/// 检查项：① `pi_inherited != 0`（PI 捐赠边）；② `wait_signals` 含内核
/// 派生位（READABLE/WRITABLE——donor 面）；③ `held_locks != 0` 或
/// `svc_mask != 0`——**仅对 RQ 在席者拒**（SVC 窗记账位；睡眠者带残影
/// 进 SLEEPQ，app-1 段 a-1 实证豁免——详函数体注；RQ 侧 held 剥
/// HELD_FROZEN/HELD_THROTTLE 位）。
pub fn freeze_precheck_by_pinned(pinned: usize) -> bool {
    // ABI 冻结值镜像已随 W3-Q27 单源外迁 berry-frzface::SIG_READABLE/
    // SIG_WRITABLE（host 钉板 test_abi_mirror_frozen_values 执法同值）。
    if pinned == 0 {
        return false;
    }
    // SAFETY: SVC 路径 KL 已持；只读扫描。
    unsafe {
        // app-1 段 a-1（2026-11-08 实证）：svc_mask 只在 SVC 窗口出口清零
        //（:486），**睡在 syscall 内的任务（block_current 舞蹈放锁入队）带着
        // 非零 mask 挂 SLEEPQ**——若对睡眠者也查 svc_mask，任何睡着的进程
        // 结构性不可冻（16×50ms 采样全拒实证），与「到期 sleep 摘 RQ 挂起」
        // 的冻结设计矛盾。睡眠者已放全部结构锁（舞蹈语义），mask 只是
        // 「syscall 尚未走完出口」的记账残影——真正在飞（可被抢占于 SVC
        // 窗内）的形态 = RQ 在席。故 svc_mask 只对 RQ 任务拒。

        // app-1 段 a-1 双残影定谳（2026-11-08 实证 16 试全拒，其中睡眠者
        // 持锁残影样本 ×15）：svc_mask 与 held_locks 位都是 SVC 窗
        // 记账，随「睡在 syscall 内」的任务带进 SLEEPQ（block 舞蹈放的是
        // 物理锁，位不清——醒后重取复用）。睡眠者位是残影、锁已放：冻结
        // 只暂停执行、不动锁，无停摆面（防停摆的是 pi_inherited 检查，保留
        // ——PI 边上冻结 = 捐赠链断）。真在飞 = RQ 在席（窗内可抢占形），
        // svc_mask + held 结构位都对 RQ 任务拒。冻结可能延迟「睡眠者真持
        // 锁时的等待者」= 策略域代价（AM-01 Q1-c 唤醒即解冻配套），非谓词域。
        //
        // W3-Q27：三谓词判定律单源外迁 berry-frzface（host 钉板 12 测；
        // FreezeProbe 纯结构投影入参——dpgface SlotSnapshot 同款），此处
        // 装包消费即唯一事实源，判序与本函数历史形态逐字等价。
        let probe_of = |t: &Task| -> berry_frzface::FreezeProbe {
            berry_frzface::FreezeProbe {
                pi_inherited: t.pi_inherited,
                wait_signals: t.wait_signals,
                svc_mask: t.svc_mask,
                held_locks: t.held_locks,
            }
        };
        use berry_frzface::{freeze_ok_for, Where};
        // SLEEPQ
        let mut cur = sleepq().head.get();
        while let Some(c) = cur {
            let t = c.as_ptr();
            cur = (*t).sleep_next.get();
            if (*t).pinned == pinned && !freeze_ok_for(Where::SleepQ, &probe_of(&*t)) {
                return false;
            }
        }
        let scan_mask = rq_scan_mask();
        for cpu in 0..berry_balface::PERCPU_SLOTS {
            if scan_mask & (1u32 << cpu) == 0 { continue; }
            let head = rq_of(cpu).head();
            let mut cur = head;
            while let Some(c) = cur {
                let t = c.as_ptr();
                // §A136：先访当前节点，再推进并判回 head——先 break 会漏尾/单元素。
                if (*t).pinned == pinned && !freeze_ok_for(Where::Rq, &probe_of(&*t)) {
                    return false;
                }
                cur = (*t).rq_next.get();
                if cur == head { break; } // 环终止
            }
        }
    }
    true
}

/// 1.1/S3-a：按钉住键冻结该进程全部任务（SLEEPQ + 双 RQ 扫描）。
/// 仅置 `frozen` 位——不改队列结构（任务留队，`Fair::eligible` 过滤）。
/// 返回**匹配**任务数（0 = 无匹配任务——嵌套第二 token 不要求找到新的
/// 未冻任务，`sys_process_suspend` 注释契约；置位幂等 = `freeze_by_thread`
/// 同款形——AM-1.5 前实现已冻跳过不计数，嵌套进程冻恒折 -EBADSTATE，
/// 与 depth 帽 8 的嵌套设计自相矛盾，本刀对齐）。调用侧：SVC 路径
///（KL 已持——单核无并发）。
pub fn freeze_by_pinned(pinned: usize) -> usize {
    if pinned == 0 {
        return 0;
    }
    let mut count = 0;
    // SAFETY: SVC 路径 KL 已持（单核无并发队列变更）；只写 Cell 不动链。
    unsafe {
        // SLEEPQ 扫描
        let mut cur = sleepq().head.get();
        while let Some(c) = cur {
            let t = c.as_ptr();
            cur = (*t).sleep_next.get();
            if (*t).pinned == pinned {
                (*t).held_locks = berry_frzface::freeze_bit_set((*t).held_locks); // 幂等置位（W3-Q27 单源）
                count += 1;
            }
        }
        let scan_mask = rq_scan_mask();
        for cpu in 0..berry_balface::PERCPU_SLOTS {
            if scan_mask & (1u32 << cpu) == 0 { continue; }
            let head = rq_of(cpu).head();
            let mut cur = head;
            while let Some(c) = cur {
                let t = c.as_ptr();
                // §A136：先访当前节点，再推进并判回 head。
                if (*t).pinned == pinned {
                    (*t).held_locks = berry_frzface::freeze_bit_set((*t).held_locks); // 幂等置位（W3-Q27 单源）
                    count += 1;
                }
                cur = (*t).rq_next.get();
                if cur == head { break; } // 环终止

            }
        }
    }
    count
}

/// S11 & S14（Scheduler v2.0 Wave 0）：在环任务解冻收口——
/// ① 在清 `HELD_FROZEN` 前计算活跃公平基准 `avg`（排除含自身在内的冻结/DL 任务）；
/// ② 清 `HELD_FROZEN` 位；
/// ③ 非 deadline 任务执行 lag=0 屏障：若 `vruntime < avg`，抬到 `avg` 并同步
///    `rq_ref.vruntime_add(delta)` 维护 Σvruntime 账本精确守恒，随后重算 `vdeadline`；
/// ④ deadline 任务若 `vdeadline <= now` 且 `duration_hint_ns > 0`，重锚
///    `vdeadline = now.saturating_add(duration_hint_ns)`；
/// ⑤ 若归属远核且 SMP 已参与，返回目标核号以便调用方补发 `SGI_RESCHEDULE`。
///
/// # Safety
/// `t` 有效且当前位于 `rq_ref` 环上；调用侧在 SVC/IRQ 屏蔽路径。
#[inline]
unsafe fn thaw_on_ring_task(t: *mut Task, rq_ref: &Runqueue, now: u64) -> Option<usize> {
    let was_frozen = (*t).held_locks & crate::task::HELD_FROZEN != 0;
    if !was_frozen {
        return None;
    }
    let on_ring = (*t).rq_prev.get().is_some();
    // 仅对已离核（非 Running 且 !on_cpu）的在环任务执行 lag=0 抬升与 deadline 重锚
    // （2026-12-08 smp-sched 道巡检）：被冻结的任务在片燃尽强制让点前仍可能在对核
    // Running，对核 `on_irq_tick` 调 `Fair::tick` 不持 RQ 锁并直接读写该任务的
    // `vruntime`/`vdeadline` 及累加 `rq.sum_vruntime`。跨核在此时抬升 `vruntime`
    // 并向 `sum_vruntime` 加 delta，会与对核 `Fair::tick` 写回旧基线 + vdelta 撞写，
    // 让 `sum_vruntime` 永久多出 delta（或 vdelta）直至 `ring_check` 停机；仍在核上
    // 运行或刚切走离栈中的任务本就没有离线滞后，也不需要 lag=0 屏障。
    let off_cpu = (*t).state != TaskState::Running && !(*t).on_cpu.load(Ordering::Acquire);
    if on_ring && off_cpu {
        // 先完成 vruntime/sum_vruntime/vdeadline 调整再清 HELD_FROZEN，防止
        // 清位后远核在账本更新前立刻出选/偷取并摘环造成 sum_vruntime 撕裂。
        if !crate::class::is_deadline(&*t) {
            let avg = crate::class::Fair::avg_vruntime_of(rq_ref).unwrap_or(0);
            if (*t).vruntime < avg {
                let delta = avg - (*t).vruntime;
                (*t).vruntime = avg;
                rq_ref.vruntime_add(delta);
            }
            (*t).vdeadline = (*t)
                .vruntime
                .saturating_add(crate::class::Fair::slice_virtual_of_task(&*t));
        } else if (*t).held_locks & crate::task::HELD_THROTTLE == 0
            && (*t).vdeadline <= now
            && (*t).duration_hint_ns > 0
        {
            // 未限流的过期 deadline 任务重锚到 now + period 防连吃多期；
            // 已带 HELD_THROTTLE 且到期者保留原 vdeadline，交给下次 pick 的
            // lazy_unthrottle_deadlines 立即解限并按 replenish_cbs 重充预算。
            (*t).vdeadline = now.saturating_add((*t).duration_hint_ns);
        }
    }
    (*t).held_locks = berry_frzface::freeze_bit_clear((*t).held_locks);
    if !on_ring {
        return None;
    }
    let target_cpu = (*t).home_cpu as usize;
    if target_cpu < berry_balface::PERCPU_SLOTS && target_cpu != hal::smp::cpu_id() && hal::smp::par_enabled() {
        Some(target_cpu)
    } else {
        None
    }
}

/// 1.1/S3-a：按钉住键解冻（SuspendToken Drop 路径调用）。
/// S11 & S14（Scheduler v2.0 Wave 0）：在环任务解冻经 [`thaw_on_ring_task`]
/// 施加 lag=0 屏障、deadline 重锚及远核 `SGI_RESCHEDULE` 唤醒。
pub fn thaw_by_pinned(pinned: usize) {
    if pinned == 0 {
        return;
    }
    let now = hal::timer::cntvct();
    let mut kick_mask: u32 = 0;
    // SAFETY: 同 freeze_by_pinned——handle close 也在 SVC/IRQ 屏蔽路径。
    unsafe {
        let mut cur = sleepq().head.get();
        while let Some(c) = cur {
            let t = c.as_ptr();
            cur = (*t).sleep_next.get();
            if (*t).pinned == pinned {
                (*t).held_locks = berry_frzface::freeze_bit_clear((*t).held_locks);
            }
        }
        let scan_mask = rq_scan_mask();
        for cpu in 0..berry_balface::PERCPU_SLOTS {
            if scan_mask & (1u32 << cpu) == 0 { continue; }
            let rq_ref = rq_of(cpu);
            let head = rq_ref.head();
            let mut cur = head;
            while let Some(c) = cur {
                let t = c.as_ptr();
                // §A136：先访当前节点，再推进并判回 head。
                if (*t).pinned == pinned {
                    if let Some(tgt) = thaw_on_ring_task(t, rq_ref, now) {
                        kick_mask |= 1u32 << tgt;
                    }
                }
                cur = (*t).rq_next.get();
                if cur == head { break; } // 环终止

            }
        }
    }
    let kick_mask = kick_mask & schedulable_cpu_mask();
    if kick_mask != 0 {
        // SAFETY: 写 GICD_SGIR（EL1）；List 位图 = 需要唤醒重调度的远核集合。
        unsafe {
            hal::gic::send_sgi(
                hal::gic::SGI_RESCHEDULE,
                hal::gic::SgiTarget::List(kick_mask),
            );
        }
    }
}

/// 同 [`spawn`]，但带声明档（4-3c intent 验收：借入/拒借的档位差源）。
/// `intent` 直落 `intent_declared`/`intent_effective` 双字段——boot 可信语境
/// 一步到位；非法值（编码域外）直接 panic（同 `new_kernel` 系 expect 政策）。
///
/// **M4 集成面（06 号 §5「水通管道」任务①收口，2026-11-16）**：task→band
/// 赋值在此闭合——intent 双落后 [`enqueue_with_kick`] 经 [`class_of_task`]
/// 按带分派（现役集四带 0x01–0x04 → [`crate::class::FairBand`] 带实例〔表行
/// quantum/权重包络〕+ boot 串口 `[band]` 行；其余档 unit Fair 零漂移）。
/// 策略覆盖通道 = `policy::band_of`（v3 `policy_bind` 写路）仍归 v3。
pub fn spawn_intent(entry: extern "C" fn(usize) -> !, arg: usize, name: &'static [u8],
                    intent: u8) {
    assert!(crate::intent::intent_valid(intent), "spawn_intent：编码域外");
    // SAFETY: 同 spawn_as（CURRENT 已设、allocator 就绪）。
    let task: &'static mut Task =
        alloc::boxed::Box::leak(Task::new_kernel_with_as(entry, arg, name, 0, 0));
    // 内核任务（ttbr0==0）恒 CPU0：`cross_cpu_eligible = spread && ttbr0 != 0`——spread 对
    // 内核任务是死语义，不开放 spread 变体（偷取路径的 boost 证据用 EL0 victim 钉）。
    task.intent_declared = intent;
    task.intent_effective = intent;
    crate::intent::apply_uclamp(task, intent);
    // M4 链路闭合可见面（06 号 §5 任务③）：现役带 spawn 打一行 boot 串口
    // ——intent→band→带参数（quantum/权重包络）经本行可见（QEMU 证据面）。
    // boot 可信语境（DAIF 屏蔽）直写 uart，同 boot 打印纪律。
    if let TaskClass::Band(fb) = class_of_task(task) {
        hal::uart_puts(b"[band] ");
        hal::uart_puts(name);
        hal::uart_puts(b" intent=");
        hal::uart_put_dec(intent as u64);
        hal::uart_puts(b" q_ns=");
        hal::uart_put_dec(fb.band.quantum_ns);
        hal::uart_puts(b" w=");
        hal::uart_put_dec(fb.band.low_weight as u64);
        hal::uart_puts(b"..");
        hal::uart_put_dec(fb.band.high_weight as u64);
        hal::uart_puts(b"\n");
    }
    unsafe {
        let cpu = place(task);
        unsafe { enqueue_new_with_launch_boost(task, cpu) };
    }
}

/// 4-3c：send 侧 intent 快照（syscall 层调用；语义在 [`crate::intent`]）。
/// CURRENT 无效（ktest 在 `init` 前跑）→ `None`——调用方按零值打包消息头，
/// 不记遥测。IRQ 屏蔽窗内单核访问。
pub fn intent_snapshot_current(now_ns: u64) -> Option<(crate::intent::MsgIntent, crate::intent::SnapOut)> {
    // SAFETY: 只读 CURRENT；写点全在 IRQ 屏蔽路径（单核顺序）。
    let cur = unsafe { current_task() };
    if cur.is_null() {
        None
    } else {
        Some(crate::intent::snapshot(unsafe { &*cur }, now_ns))
    }
}

/// 4-3c：recv 侧 intent 结算（slowpath；语义在 [`crate::intent`]）。CURRENT
/// 无效 → `None`（消息照常投递，不结算不记遥测）。IRQ 屏蔽窗内单核访问。
/// W3-Q6：结算后附 `(declared, effective)` 双档读出（`intent_settle_note`
/// 的档位直方/通胀计数源——`Task` 字段在锁窗内单核读安全）。
/// 机会五③密度账本化（2026-11-19）契约扩张——**新增本核 RQ 锁触达**：
/// settle 的 `write_back` 是生产唯一在环 `intent_effective` 写点
/// （cur-in-ring 不变量——Running 常驻环），锁包后按带变重登 per-RQ 密度
/// 账本（`Runqueue::density_reclass`）。调用方须 IRQ 屏蔽（`rq_lock` 取放
/// 契约）：现役唯一调用者 syscall.rs recv slowpath 已满足（PreemptSpan
/// 禁切 + syscall 全屏蔽窗）；裸调风险 = 未屏蔽窗内阻塞取锁+本核 tick
/// 自等。锁窗内纯算术无切换；**write_back 与计数修正必须同窗**（
/// write_back 留窗外 = integrity 同窗双读见「新带账旧值」假火）。
pub fn intent_settle_current_ext(
    m: crate::intent::MsgIntent,
    opt_out: bool,
    now_ns: u64,
) -> Option<(crate::intent::SettleOut, u8, u8)> {
    // SAFETY: CURRENT 可写；syscall 主体 IRQ 屏蔽（免锁根基 + 本刀起 RQ
    // 锁取放契约——doc 契约扩张注）。
    let cur = unsafe { current_task() };
    if cur.is_null() {
        None
    } else {
        // SAFETY: 同上。
        let t = unsafe { &mut *cur };
        // 机会五③锁包重登：before/after 两读带档（`band_of_task` 单源
        // 派生），带变则重登——本核 RQ（cur-in-ring ⇒ CURRENT 恒在本核
        // 环）；band 不变（仅 hop/since/acc 变）时 reclass 短路但仍取放
        // 锁（窗内纯算术，µs 级——recv slowpath 可付）。
        let before = band_of_task(&*t);
        // SAFETY: 调用方 IRQ 屏蔽（doc 契约）；窗内禁切换（纯算术）。
        let phys = unsafe { rq_lock() };
        let out = crate::intent::settle(t, m, opt_out, now_ns);
        let after = band_of_task(&*t);
        if before != after {
            // SAFETY: 本核分诊；重登在本核 RQ 锁窗内（单写者纪律）。
            unsafe { rq() }.density_reclass(before, after);
        }
        // SAFETY: 配对上行 rq_lock（phys 退化形同款直通）。
        unsafe { rq_unlock(phys) };
        Some((out, t.intent_declared, t.intent_effective))
    }
}

/// 4-3c：recv 侧 intent 结算（旧面——W3-Q6 前 9 个调用点零改动；
/// 实现在 [`intent_settle_current_ext`]）。
pub fn intent_settle_current(m: crate::intent::MsgIntent, opt_out: bool,
                             now_ns: u64) -> Option<crate::intent::SettleOut> {
    intent_settle_current_ext(m, opt_out, now_ns).map(|(out, _, _)| out)
}

/// 2b-2：任务地址空间激活——`ttbr0`/`asid` **变化才**写 TTBR0+CONTEXTIDR+`tlbi`
/// （`内存管理设计.md` §5.1：switch 必带按号失效；同 AS 连续切换零额外开销）。
/// 调用点：三个切换位（yield/exit/IRQ 抢占）在 `CURRENT = next` 之后、
/// `context_switch` 之前——先换表再切栈，全程高半执行，无低半依赖。
///
/// P0-3（ASID 代数消费）：`tlbi_aside1is` 不再无条件——同号**回切**且回卷
/// 代数未变时免失效（见 [`hal::activation_generation`]）。本核在 IRQ 屏蔽窗内独占槽，
/// 零值表示未激活，回卷加一溢出到零也保守地执行失效。
#[inline]
unsafe fn activate_if_changed(prev: *mut Task, next: *mut Task) {
    if (*prev).ttbr0 != (*next).ttbr0 || (*prev).asid != (*next).asid {
        // P0-3：激活代数对账。cur = 当前回卷代数 +1；
        // rec == cur ⇔ 本核上次激活该号以来无回卷 ⇒ 该号在本核 TLB 的项全为
        // 有效项（改叶路径 unmap/protect/supply 自带按号失效+广播；同号不经
        // 回卷被重发时，上一代持有者的根 Vmar `Drop` 已做整树清零加 IS 域
        // `tlbi aside1is`——依据全文见 mmu.rs 免失效档 `activate_ttbr0_keep_tlb`
        // 的调用方合同注）⇒ 免 tlbi_aside1is+dsb。
        // rec != cur（首切哨兵 / 回卷过）⇒ 走原档（含 tlbi，防同号旧映射残留
        // ——§5.1 坑「TLB」）+ 记新代。
        let asid = (*next).asid;
        let Some(slot) = hal::activation_generation(asid) else {
            hal::activate_aspace((*next).ttbr0, asid);
            return;
        };
        let cur = hal::tlbshoot::roll_gen().wrapping_add(1);
        let rec = slot.load(Ordering::Relaxed);
        if rec != 0 && rec == cur {
            hal::activate_aspace_keep_tlb((*next).ttbr0, asid);
        } else {
            hal::activate_aspace((*next).ttbr0, asid);
            slot.store(cur, Ordering::Relaxed);
        }
    }
}

/// 让出落空时让出者的收尾（[`yield_now_impl`] 副核 park 臂的前半，出选窗内调）：
/// 回 Ready、归还让出片、记一次走证。让出者马上离开核，不能以 Running 留环。
///
/// 原先它带着 Running 回 park：出选恒能选回它自己（让出成了空操作），落空被当作
/// 不可达。出选律把带延杀标记者排除之后（冻结、限流者同理）落空真会落到这里——
/// Running 留环者既不出选（Running-elsewhere 臂）、也不被收割（栈可能活跃），永远
/// 卡死（延杀刀冷读第二轮抓）。回 Ready 之后由 park 环顶收割或派发。另一层兜底在
/// 收割侧：CURRENT 为空的核上留环的 Running 视为陈旧态（[`find_flagged_idle`]）。
///
/// # Safety
/// IRQ 屏蔽；持本核 RQ 锁；`prev` 是本核环上的当前任务。
unsafe fn yield_park_finalize(prev: *mut Task) {
    // SAFETY: 函数 Safety 契约。
    unsafe {
        (*prev).state = TaskState::Ready;
        YIELD_PARK_ARMS.fetch_add(1, Ordering::Relaxed);
        if (*prev).rq_prev.get().is_some() {
            // M4：yield 片归还同经 class 赋值面（直切臂同形）。
            let cls = class_of_task(&*prev);
            cls.yield_slice_return(&mut *prev, rq());
        }
    }
}

/// ktest 口：[`yield_park_finalize`] 的直调形——让出臂的收尾在单核 ktest 里不可达
///（它只在副核出选落空时走），TERMY 手搭「正在跑的让出者」直接调它。
///
/// # Safety
/// IRQ 屏蔽；调用方持本核 RQ 锁（[`try_rq_lock`] 的窗）；`prev` 是本核环上的任务
///（CURRENT 指着它或为空均可）。
pub unsafe fn yield_park_finalize_kt(prev: *mut Task) {
    // SAFETY: 函数 Safety 契约。
    unsafe { yield_park_finalize(prev) }
}

/// 协作让出：切到 `pick_next` 选出的下一个任务（若有且非自己）。
/// Bug 2：`disable_irq` → `switch` → （被切回时）`enable_irq`。
///
/// S-3b：pick 走本核队列（per-CPU 分诊 + eligible Running 排除单臂——
/// PickFilter user_only 臂随放置纯度退役）；副核 pick None = 本核队无货（让出者
/// 自己也出不了选——带延杀标记、被冻结或被限流时）→ 让出者回 Ready、切回 park
/// 探测环（park 三切点保舞蹈完备）。
pub fn yield_now() {
    yield_now_impl(true);
}

/// SVC 0x3F 专用协作让出：与 [`yield_now`] 同舞蹈，但**出口保持 IRQ 屏蔽**——
/// syscall 派发尾仍需 `svc_exit_class` 放锁；提前解蔽 = 「持锁开窗」违反
/// S-3c 锁窗纪律（tick 可在锁内闯入）。eret 由异常返回路径恢复 PSTATE。
pub fn yield_now_keep_irq() {
    yield_now_impl(false);
}

fn yield_now_impl(enable_irq_at_end: bool) {
    hal::disable_irq();
    assert_preempt_balanced("yield_now");
    // SAFETY: IRQ 已屏蔽；CURRENT/本核 runqueue 顺序访问。
    unsafe {
        let prev = current_task();
        // 入口已 disable_irq：本核不迁移，park 臂守卫（两处）与切换统计共用一次读。
        let me = hal::smp::cpu_id();
        // RQ 窗（c-2b）：出选 + 状态定形同窗——next 置 Running = 防对核偷取
        // 屏障（放锁前落定）；prev Ready 化同窗。切换舞蹈在窗外（窗内禁切换）。
        let phys = rq_lock();
        // S18（Scheduler v2.0 Wave 0）：协作让出前结算 prev 已消耗周期并推进
        // last_vct，确保让出者按真实耗时入账且后继不背锅（IDLE_TASK 仅推进基准）。
        if !prev.is_null() {
            crate::class::account_switch_out(&mut *prev, rq());
        }
        let picked: Option<*mut Task> = RR
            .pick_next_filtered(rq(), topo(), prev)
            .map(|n| n as *mut Task);
        if let Some(next_ptr) = picked {
            if next_ptr != prev {
                (*prev).state = TaskState::Ready;
                // yield 片归还（moss yield_slice 语义的 BerryOS 形态）——让出者
                // 不得带未耗虚拟优势回场，提案 2026-11-08，SMP 前单核窗内安全；
                // 双任务真让出补刀（同日）：抬到环上 vruntime max（原抬均——
                // 双任务环 avg<max 恒有零操作区），让出者本轮垫底（POSIX
                // sched_yield 对齐）。冻结（HELD_FROZEN）与 deadline 任务路径
                // 不受影响——只动 vruntime，S5 手动 vdeadline 不碰。
                //
                // Σvruntime 账本防线（06 号修窗件 1 后半实抓）：抬值同步账本
                // 的前提 = 让出者**在环**（`yield_slice_return` 调用契约注）。
                // IDLE 永不在环——单核 idle_loop「有活」支恒经本臂从 IDLE
                // 让出，旧代码无条件抬值 = 账本灌水（ledger 独加、walk 不含
                // 环外者）——忙环时代 idle 长期不入此臂（ rq 恒非空直转）+
                // 演示面清空后旧代码退化为空环 yield（head None 零操作）双
                // 重掩盖；idle 停泊补（rq 空睡者停泊→醒即入环→「有活」支
                // yield）使每醒一灌，OFF 态实测 1.38M 漂移被百切换对账金丝雀
                // 响亮捕获。在环才抬（`rq_prev` Some = 在环——link 置 Some/
                // unlink 清 None 的结构不变式，幂等早退同判据）。
                if (*prev).rq_prev.get().is_some() {
                    // M4：yield 片归还同经 class 赋值面（per-task 分派）。
                    let cls = class_of_task(&*prev);
                    cls.yield_slice_return(&mut *prev, rq());
                }
                (*next_ptr).state = TaskState::Running;
            }
        }
        if picked.is_none() && me != 0 {
            // S-2b park 臂（让出者离核）同窗定形：见 [`yield_park_finalize`]。
            // SAFETY: 本核 RQ 窗内；`prev` 是本核环上的当前任务。
            yield_park_finalize(prev);
        }
        rq_unlock(phys);
        if let Some(next) = picked {
            let next_ptr: *mut Task = next;
            if next_ptr != prev {
                set_current(next_ptr);
                // S-6 ① 补数：直切臂（出选有货）旧不计 SWITCHES——SMP 稳态忙对
                // 占双核时 park 切点结构性冷、本臂才是热路径，漏计=金丝雀盲区。
                bump_switches();
                hal::smp::note_switch_cpu(); // S-5a per-CPU 统计（本核独占写）
                activate_if_changed(prev, next_ptr);
                let sw_cpu = me;
                hal::wake::wake_src_task_ctx();
                note_switch_prev(prev, sw_cpu, hal::timer::cntvct());
                emit_switch_hook(prev, next_ptr, SwitchKind::Yield);
                // S-2 E0 舞蹈（草案 §2.3）：SVC 持锁窗内走到切换点 → 切前放锁
                //（内核任务直调位=0 幂等跳过）；切回即重取——续行回锁窗。
                klock_release_switch(prev);
                // 零锁持有后先经 S19 认领 next_ptr.on_cpu，确保对核已完整离栈再独占写
                // next_ptr 的 slice_left / run_since / amu_last / util（2026-12-08 smp-sched 道）。
                claim_next_on_cpu(next_ptr);
                (*next_ptr).slice_left = class_of_task(&*next_ptr).grant_cycles_of(&*next_ptr);
                // 授片臂写过 CVAL 才复收紧醒源（补审 2026-11-24）：此刻零锁持有且
                // CURRENT 已翻转为 next，必须走无位形 `retighten_wake_src`。
                if arm_after_grant(next_ptr) {
                    retighten_wake_src();
                }
                note_switch_next(next_ptr, sw_cpu, hal::timer::cntvct());
                hal::task::context_switch_release(
                    &raw mut (*prev).ctx,
                    &raw const (*next_ptr).ctx,
                    &raw const (*prev).on_cpu,
                );
                // 恢复点冲刷本核离场槽：此刻物理锁全放、`held_locks` 位集仍是
                // 挂起前的逻辑持有（冲刷恒物理取 REAPQ 锁，不走位感知）。
                // SAFETY: IRQ 屏蔽（yield_now 包络）；结构锁与 KL 均未物理持有。
                departed_flush();
                klock_acquire_switch(prev);
                // <- 被切回 prev 时续行于此（CURRENT==prev）。
            }
        } else if me != 0 {
            // 进 park 之前让出者必已回 Ready：收尾在上方 RQ 窗内做过（[`yield_park_finalize`]）。
            // 这个调用点没有确定性样本（单核 ktest 到不了副核臂；双核探针靴里副核恒有
            // 别的可出选者，出选不落空）——收尾的调用一旦被删，带标者有收割认陈旧 Running
            // 兜底不卡死，不带标的冻结、限流让出者却会悄悄回到 Running 留环、永不出选的
            // 潜伏形。断言把这一形在臂被执行的第一趟当场显形。
            debug_assert!(
                (*prev).state == TaskState::Ready,
                "yield park: 让出者进 park 之前仍是 Running（收尾没做）"
            );
            // S-2b park 切点（yield 形态，防御面）：置 null 空哨兵 + 回 park。
            // park 上下文跑内核高半（ttbr0!=0 才回内核空表）；SWITCHES 计入
            // 金丝雀（A12 口径：写点在锁窗/屏蔽窗内）。
            set_current(core::ptr::null_mut());
            if (*prev).ttbr0 != 0 {
                hal::activate_aspace(0, 0);
            }
            bump_switches(); // S-6 ①：递增+打印共享 helper（A12 兑现）
            hal::smp::note_switch_cpu(); // S-5a per-CPU 统计（本核独占写）
            note_switch(prev, core::ptr::null_mut(), SwitchKind::Yield);
            klock_release_switch(prev);
            hal::task::context_switch_release(
                &raw mut (*prev).ctx,
                hal::smp::sec_park_ctx() as *const _,
                &raw const (*prev).on_cpu,
            );
            // 恢复点冲刷本核离场槽（同直切臂）。
            // SAFETY: IRQ 屏蔽（yield_now 包络）；结构锁与 KL 均未物理持有。
            departed_flush();
            klock_acquire_switch(prev);
            // 被 park 派发切回时续行于此（IRQ 仍屏蔽——yield_now 包络对称）。
        }
    }
    // Plan B：切回后顺手回收退出任务（drop Box + 内核栈）——本上下文非被回收
    // 者自身栈；无切换发生时也 drain（环形忙转下 idle 可能长期不来）。
    // S-2b：参与态下 REAPQ push 可来自 CPU1 锁窗退出链——drain 经 REAPQ 锁
    // 串行（c-2b slice 2；3-1b 起无 KL 包络——reap_drain 弹出段自持 REAPQ
    // 窗、drop 段自取 KL，独立单锁面）。回收排水刀起 REAPQ 每核一份：
    // 各核的切回尾都排**本核槽**（副核的排水点之一——副核没有 tick 入口
    // 排水），不再套 CPU0 门；W3-Q141 的 CPU0 门单源
    // `berry_reapface::tick_drain_due` 自此只管 tick 入口。
    //
    // 锁序前提（2026-11-26，雷册 §A154）：SVC 0x3F（锁类 RQ_TABLE）续行到此，
    // 在身的是 RQ0、RQ1、KL 而没有 REAPQ 位——REAPQ 段此时取 REAPQ 是逆序
    //（lockdep 冒烟相 2 实抓）。reap_drain 体内按 KL 冲突判据跳过 REAPQ 段——
    // 由 tick 入口（CPU0）、片燃尽拍的回收让点与 idle/park 环顶承接——尾钩
    // 子照旧在 KL 窗内退化跑。
    reap_drain();
    if enable_irq_at_end {
        hal::enable_irq();
    }
}

/// 当前任务退出：出 runqueue + 切到下一个（或 idle）。永不返回。
/// Plan B v0.5：经 [`switch_away_forever_with`]（退出码 0——内核任务退场与
///「无 Process」路径的码面；fault 杀走 [`user_fault_exit`] 负码，真退出码走 [`exit_current_with`]）。
pub fn exit_current() -> ! {
    hal::disable_irq();
    // SAFETY: IRQ 已屏蔽；cur 已 dequeue 后无人切回它。
    unsafe { switch_away_forever_with(0) }
}

/// 当前任务带退出码退出（Plan B v0.5：`process_exit`/`thread_exit` 的
/// syscall 语义层调用）。钩子把码落进 Process 账面再切走，永不返回。
pub fn exit_current_with(code: i32) -> ! {
    hal::disable_irq();
    // SAFETY: 同 exit_current（SVC 语境 IRQ 本就屏蔽——disable_irq 幂等）。
    unsafe { switch_away_forever_with(code) }
}

/// 当前任务状态（debug 读面——架构层异常入口用来识别"已退出任务再次故障"）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStateDebug {
    Ready,
    Running,
    Exited,
    Other,
}

/// 读当前任务状态；park 态（current==null）返 None。
pub fn current_task_state_debug() -> Option<TaskStateDebug> {
    // SAFETY: 只读；调用方在 IRQ 屏蔽窗内。
    let cur = unsafe { current_task() };
    if cur.is_null() {
        return None;
    }
    // SAFETY: cur 由调度器持有，生命周期内有效。
    Some(match unsafe { (*cur).state } {
        TaskState::Ready => TaskStateDebug::Ready,
        TaskState::Running => TaskStateDebug::Running,
        TaskState::Exited => TaskStateDebug::Exited,
        _ => TaskStateDebug::Other,
    })
}

/// 用户任务致死计数（G1.5 验收：watchdog 断言 == 期望杀数）。
/// S-2 E0 前置件 A12：原子化（写点在锁内 kill 链，读侧 watchdog 锁外）。
static USER_KILLS: AtomicU64 = AtomicU64::new(0);

/// 最近被杀用户任务名（G1.5 验收：watchdog 断言**杀的是 rogue**——杀数==1 但错杀
/// good/abuser 不得过关）。A12 原子化：胖指针拆 `AtomicPtr + AtomicUsize` 对
///（名字本体 = Task.name 的 `&'static` 字面量，写后永不失效）；ptr/len 对经 len
/// 的 Release/Acquire 定序——撕裂最坏形 = 新 ptr 配旧 len，watchdog 的整切片
/// 比较天然免疫（诊断读、非正确性依赖）。
static LAST_KILLED_PTR: AtomicPtr<u8> = AtomicPtr::new(core::ptr::null_mut());
static LAST_KILLED_LEN: AtomicUsize = AtomicUsize::new(0);

/// 当前用户任务因致命故障被杀（HAL `exception_sync_el0` 经函数指针槽调；2b-4
/// G1.5——**只死自己**，内核与其余任务无恙）。打印 + 计数 + 切走，永不返回：
/// 被弃的是故障帧所在的内核栈（同步异常入口 PSTATE.I=1，无 GIC 状态要收拾）。
///
/// # Safety
/// 同步异常上下文（PSTATE.I=1）；C-ABI fn 指针槽；CURRENT 是用户任务。
/// S-2 E0：fault 臂 dump 前已 `svc_enter`（trap.rs 3.1-2）——本函数全程在
/// KERN_LOCK 锁窗内，切走经 switch_away_forever_with 按位收口。
pub unsafe extern "C" fn user_fault_exit() -> ! {
    let cur = current_task();
    USER_KILLS.fetch_add(1, Ordering::Relaxed);
    LAST_KILLED_PTR.store((&(*cur).name).as_ptr() as *mut u8, Ordering::Relaxed);
    LAST_KILLED_LEN.store((&(*cur).name).len(), Ordering::Release);
    // The kill line must not interleave with another core's serial output. On
    // aarch64 the caller already holds KERN_LOCK (svc_enter) and PRINT_LOCK is
    // reentrant; on x86 the fault path holds nothing, so an AP's kill line used
    // to splice into the BSP's evidence line mid-print.
    hal::kern_lock::with_print_lock(|| {
        hal::uart_puts(b"\nG1.5: kill user task '");
        hal::uart_puts((*cur).name);
        hal::uart_puts(b"'\n");
    });
    // Plan B：fault 杀也走退出钩子（Process 置 Exited，末线程落进程退出码）。
    // K1：码 = `crate::FAULT_EXIT_CODE`（-14 负故障码，与正常 exit(0) 严格区分）。
    switch_away_forever_with(crate::FAULT_EXIT_CODE)
}

/// c-2c slice 2a 执法面：EXIT_HOOK 三调用点前置断言——结构位（bits1-4）
/// 全零（钩子 = 结构锁窗外契约的执法点：任一置位 = 位/锁失同步或窗纪律
/// 破缺，dev 构建 fail-loud）。bit5 表锁随调用语境可置（SVC 包络/直调
/// 包络）可清（boot 早期内核任务直退），不诊。钩子内 wake_matching 自持
/// 开窗不受本断言约束（窗外契约针对**入口**持有态）。
#[inline]
unsafe fn assert_exit_hook_windows_closed() {
    let cur = current_task();
    if !cur.is_null() {
        // c-2c slice 2b 演化：SVC 全谱/含结构类号（0x2E/0x2C/0x3E）合法携带
        // 入口预取结构位过此点（收口在尾部舞蹈）⇒ 断言基从「无结构位」放宽
        // 为「结构位 ⊆ svc_mask 声明类」（TABLE 位豁免——内核任务/直调面
        // 无声明恒携带）。越类结构位 = 泄漏，照杀。**空转面**：全谱死亡路径
        // （0x33/0x36/EL0 fault 链，mask=0x3E）四结构位恒 ⊆ mask——谓词在该
        // 面不设防，防漏靠入口预取物理配平 + 舞蹈按位放；快照级执法（held
        // == 入口记录）= slice 3-2 挂账加固。
        // 两位状态位（bit6 冻结、bit7 限流）同样不计（2026-12-05，与
        // `svc_window` 出口断言同族）：在 EL0 被限位的任务转头调
        // process_exit，限流位一路带进全谱死亡路径——比整字节即在这里停机。
        // 律单源 `berry_svcface::svc_hook_clean`（宿主测试；ktest SVWX-K 经
        // [`assert_exit_hook_windows_closed_kt`] 钉取用路径）。
        debug_assert!(
            hal::kern_lock::svc_hook_clean((*cur).held_locks, (*cur).svc_mask),
            "exit hook: structural lock bit beyond declared class"
        );
    }
}

/// ktest 口：[`assert_exit_hook_windows_closed`] 的直调形——SVWX-K 钉退出钩子
/// 入口断言只看锁位（生产的三个调用点都在不归的退出链上，ktest 到不了）。
pub fn assert_exit_hook_windows_closed_kt() {
    // SAFETY: 只读 CURRENT 的两个位字节；ktest 单核屏蔽窗。
    unsafe { assert_exit_hook_windows_closed() }
}

/// exit/kill 共用尾部：当前任务出 runqueue + 切到下一个（或 idle），永不回到它。
/// Plan B v0.5 扩两刀：①退出前调**任务退出钩子**（`内核` crate 注册——Process
/// Exited 落账 + TERMINATED 唤醒 + 钉住引用移交 HT_DRAINQ（P2-2：drain 子表
/// 的 O(表) 重活由 REAP 排水点异步完成，退出窗只剩 O(1) 簿记）；未注册/
/// pinned=0 空转）；②cur 的 Task Box + 32 KiB 内核栈回收（退出即泄漏不可
/// 接受——bsh `run` 子进程无界）：cur 存进本核离场槽（[`departed_store`]），
/// 由切换后本核第一个恢复点压进 REAPQ（[`departed_flush`]），真正释放在
/// 其它上下文的 [`reap_drain`]——此刻还在 cur 栈上跑，不能自己拆自己的栈。
///
/// # Safety
/// IRQ 已屏蔽（显式 disable_irq 或异常入口硬件屏蔽）；CURRENT 有效。
unsafe fn switch_away_forever_with(code: i32) -> ! {
    let cur = current_task();
    assert_preempt_balanced("exit 族（switch_away_forever_with）");
    debug_assert!((*cur).state != TaskState::Exited, "double exit");
    assert_exit_hook_windows_closed();
    // 多核延杀：被标者在归属核消费之前自愿退出或故障死亡——这里是竞速的
    // 单点消费（标记在此清、全局待办数在此减，不留滞留）；首因码归首次
    // terminate（自愿退出的码让位）。
    let code = consume_kill_request(cur).unwrap_or(code);
    // 防御面：睡眠钉登记只存在于 wait / 供给调用内（调用中不会自退），自退
    // 路径当前恒为空登记；放在这里使「群杀两臂 + 自退」三条退出面都代放
    // 成为不变式（漏一面 = 那一面上的睡者钉整枚泄漏）。延杀刀起阻塞入口
    // 的检查点让带钉的自退成为一条真实路径（登记在、还没睡）——由本面代放。
    release_sleep_pins_of(cur);
    if let Some(hook) = EXIT_HOOK {
        // 语义层钩子：pinned=0（内核任务/boot 裸表进程）直通。钩子内可能
        // wake_matching（唤醒者入 runqueue——下方 pick 自然可见）。
        hook((*cur).pinned, (*cur).thread_key, code);
    }
    // RQ 窗（c-2b）：dequeue（自摘环置 Exited）+ 出选 + 被选者置 Running 同
    // 窗；离场槽存入在内（槽里若有旧占位者，顶掉时经 reapq_push 压队——
    // REAPQ 锁嵌套 = 终态 RQ>REAPQ 正序，c-2b slice 2 落形）。cur 不在这里
    // 压 REAPQ：它还在自己的栈与 Task Box 上执行，压了即被排水侧在放锁到
    // 换栈之间取走 drop——存进本核离场槽，由切回后的恢复点压队
    // （[`departed_flush`]）。EXIT_HOOK 留窗前（钩子可 wake_matching 入队 =
    // 同核环同锁重入，绝不入窗）。
    let phys = rq_lock();
    // S18 切出结算（2026-12-08 补齐）：退出者最后一段在离环前结算——此刻它还在环上，
    // Σ 账本按同一笔走；本核 last_vct 同步推进，后继的首拍不替退出者背这一段。带配额与
    // 预算执法同此入账（预算恰在这一段耗尽的 deadline 任务会被置上限流位——状态位不计入
    // 退出链的锁位清账，无害）。IDLE 不走本面。
    crate::class::account_switch_out(&mut *cur, rq());
    // M4：退出摘环同经 class 赋值面（per-task 分派）。
    let cls = class_of_task(&*cur);
    cls.dequeue_on(&mut *cur, rq());
    // 延杀标记的防御性复查（今日生产里走不到）。带键的任务只有进程线程，它们的
    // 自退全在带类位锁的路径上：首消费之后本任务全程持全谱类锁（或检查点补齐的
    // 全谱包络），对核的群杀要 SQ 加双 RQ 加 KL，插不进来。留这一手是防日后出现
    // 不带类位锁自退的带键任务（内核任务今天都无键）——那时节点仍在环上、对核标
    // 得上，窗内再消费一次只清全局待办数，退出码已在上方钩子里定案。
    let _ = consume_kill_request(cur);
    departed_store(cur);
    // S-2b：pick 走本核过滤器——副核环上无可见货（pinned!=0 全无）时不落
    // IDLE fallthrough（IDLE_TASK 是 CPU0 boot 上下文，副核不得切入）而切回
    // park 探测环（exit 形态 park 切点，真实可达面：CPU1 用户任务退出）。
    let picked: Option<*mut Task> = RR
        .pick_next_filtered(rq(), topo(), cur)
        .map(|n| n as *mut Task);
    if let Some(p) = picked {
        (*p).state = TaskState::Running;
    }
    rq_unlock(phys);
    let next_ptr: *mut Task = match picked {
        Some(p) => p,
        None if hal::smp::cpu_id() != 0 => {
            set_current(core::ptr::null_mut());
            if (*cur).ttbr0 != 0 {
                hal::activate_aspace(0, 0);
            }
            bump_switches(); // S-6 ①：递增+打印共享 helper（A12 兑现）
            hal::smp::note_switch_cpu(); // S-5a per-CPU 统计（本核独占写）
            note_switch(cur, core::ptr::null_mut(), SwitchKind::Exit);
            // 「-> ! 的 syscall 永不返回」同款：cur 已 dequeue 永不回——park
            // 切走后本上下文废弃（halt 不可达兜底保持）。
            klock_release_switch(cur);
            hal::task::context_switch_release(
                &raw mut (*cur).ctx,
                hal::smp::sec_park_ctx() as *const _,
                &raw const (*cur).on_cpu,
            );
            hal::halt();
        }
        None => addr_of_mut!(IDLE_TASK),
    };
    set_current(next_ptr);
    // S-6 ① 补数：退出直切臂（含切 IDLE）旧不计——同 park 臂口径补齐。
    bump_switches();
    hal::smp::note_switch_cpu(); // S-5a per-CPU 统计（本核独占写）
    activate_if_changed(cur, next_ptr);
    let sw_cpu = hal::smp::cpu_id();
    hal::wake::wake_src_task_ctx();
    note_switch_prev(cur, sw_cpu, hal::timer::cntvct());
    emit_switch_hook(cur, next_ptr, SwitchKind::Exit);
    // S-2 E0（草案 3.2 边界②收口点）：`-> !` 唯一放锁点——放锁后先认领 next_ptr.on_cpu，
    // 再独占写 next_ptr 的 slice_left / run_since / amu_last / util（S19 护栏收口）。
    klock_release_switch(cur);
    // prev=cur（已出 runqueue、将废弃）；切走后永不回到 cur。
    claim_next_on_cpu(next_ptr);
    (*next_ptr).slice_left = class_of_task(&*next_ptr).grant_cycles_of(&*next_ptr);
    if next_ptr != addr_of_mut!(IDLE_TASK) && arm_after_grant(next_ptr) {
        retighten_wake_src();
    }
    note_switch_next(next_ptr, sw_cpu, hal::timer::cntvct());
    hal::task::context_switch_release(
        &raw mut (*cur).ctx,
        &raw const (*next_ptr).ctx,
        &raw const (*cur).on_cpu,
    );
    // 不可达：cur 已 dequeue，无人切回。halt 兜底。
    hal::halt();
}

// ---- Plan B v0.5：任务退出钩子 + 待回收队列 ----

/// 任务退出钩子槽（反转通知，`set_user_fault_exit` 同模式——sched 不依赖
/// `内核` crate）。签名 `(pinned, thread_key, code)`：pinned = Task 钉住的
/// Process ObjRef 地址（0 = 无）；thread_key = Task 钉住的 Thread ObjRef
/// 地址（0 = 无——首线程/内核任务）；code = 退出码（fault 杀 = [`crate::FAULT_EXIT_CODE`]，内核任务/兄弟 kill 传 0）。
/// **在 cur 出 runqueue 之前、IRQ 屏蔽窗内调用**——钩子内唤醒/表操作与
/// syscall 主体同纪律。内核内部 C-ABI 槽（非用户 ABI——T-1 扩 thread_key）。
static mut EXIT_HOOK: Option<unsafe extern "C" fn(pinned: usize, thread_key: usize, code: i32)> =
    None;

/// 注册任务退出钩子（`内核` crate 语义层 boot 期调用，见 `syscall::install`）。
pub fn set_exit_hook(f: unsafe extern "C" fn(pinned: usize, thread_key: usize, code: i32)) {
    // SAFETY: boot 单线程注册；此后只读。
    unsafe { EXIT_HOOK = Some(f) };
}

/// 睡眠钉代放钩子（kernel 语义层 boot 期注册，[`EXIT_HOOK`] 同模式）：
/// 参数 = 被杀任务登记的钉数组（首地址，元素数），数组在该任务内核栈上
/// ——调用时该任务不在跑、永不续行、尚未压 REAPQ（栈与 Task 都活；两种
/// 调用语境见 [`release_sleep_pins_of`]）。未注册（纯 sched 消费者）时代放
/// 退化为整枚泄漏（v1 旧行为）。
static mut SLEEP_PIN_RELEASE_HOOK: Option<unsafe extern "C" fn(pins: *mut usize, n: usize)> =
    None;

/// 注册睡眠钉代放钩子（kernel `syscall::install` 在 ktest 之前调一次）。
pub fn set_sleep_pin_release_hook(f: unsafe extern "C" fn(pins: *mut usize, n: usize)) {
    // SAFETY: boot 单线程注册；此后只读。
    unsafe { SLEEP_PIN_RELEASE_HOOK = Some(f) };
}

/// 登记当前任务的睡眠钉：`pins` = 调用方内核栈上的钉数组，`n` = 元素
/// 数（元素 = 跨睡眠 retain 的 ObjRef 地址）。调用语境 = 本任务的 SVC 屏蔽
/// 窗内、[`block_current`] 之前；覆盖全部睡眠轮次，唯一出口以
/// [`clear_current_sleep_pins`] 清登记后再经数组放钉。登记面五个半号
///（kernel 侧五个登记点、六个系统调用号）：`object_wait_one`（0x04）、
/// `object_wait_many`（0x05）、`pager_supply_pages`（0x21）、
/// `pager_supply_mapped`（0x23，与 0x21 共用函数体）、
/// `pager_supply_mapped_table`（0x24）与 `process_terminate`（0x3B，多核
/// 延杀刀的等进程退——钉的是目标进程那一枚跨睡眠引用）。重入断言（dev 档）是漏清登记的唯一
/// 运行期执法：同一任务再次登记时，上一轮登记须已清。无任务语境（CURRENT
/// 为空——ktest 直调 poll 形）不登记：没有群杀面可及。
pub fn set_current_sleep_pins(pins: *mut usize, n: usize) {
    // SAFETY: 调用点合同见函数文档（本任务在跑，独占写自己的字段）。
    unsafe {
        let t = current_task();
        if t.is_null() {
            return;
        }
        debug_assert!((*t).sleep_pins_n == 0, "睡眠钉登记重入：上一轮未清");
        (*t).sleep_pins = pins as usize;
        (*t).sleep_pins_n = n as u8;
    }
}

/// 清当前任务的睡眠钉登记（等待与供给各号唯一出口、放钉之前调——
/// [`set_current_sleep_pins`] 所列登记面共用这一个出口动作）。
pub fn clear_current_sleep_pins() {
    // SAFETY: 同 [`set_current_sleep_pins`]。
    unsafe {
        let t = current_task();
        if t.is_null() {
            return;
        }
        (*t).sleep_pins = 0;
        (*t).sleep_pins_n = 0;
    }
}

/// 退出路径代放任务 `t` 登记的睡眠钉（群杀两臂与自退尾共用）：先清登记
///（此后本函数与该任务的醒来出口不会放同一枚钉——它不在跑且永不续行），
/// 再经钩子逐枚放。返回放掉的钉数（无登记或钩子未注册 = 0）。
///
/// # Safety
/// IRQ 屏蔽；`t` 活、此后永不续行（群杀语境 `t` 不在 CPU 上跑；自退语境 `t`
/// 就是 CURRENT——见下，调用点须保证返回后直达换栈、不再触钉数组）；登记非空时数组首地址起
/// 的 `sleep_pins_n` 个元素是定值——每个非零元素 = 入口 retain 过、尚未放的
/// 活 ObjRef 地址，本函数之后无人再经该数组放钉。两种调用语境：群杀两臂
///（[`kill_all_tasks_by_pinned`]）——`t` 已置 Exited、已出 SLEEPQ 或
/// runqueue、结构锁窗已闭、尚未压 REAPQ；自退尾——`t` 就是 CURRENT，仍在
/// runqueue 环上，本函数跑在它自己的栈上（[`switch_away_forever_with`]），
/// 返回后出环切走、永不回到该栈帧。钩子内的 Drop 链要求 KL 在身（同
/// [`EXIT_HOOK`]）：群杀两臂与 SVC、故障路的自退都在 KL 窗内；内核任务直调
/// `exit_current` 的自退不在 KL 窗内——那条路径上登记恒空（登记只存在于
/// wait / 供给调用内，调用环内无自退入口），钩子不会被调到。
pub unsafe fn release_sleep_pins_of(t: *mut Task) -> usize {
    let n = (*t).sleep_pins_n as usize;
    if n == 0 {
        return 0;
    }
    let p = (*t).sleep_pins as *mut usize;
    (*t).sleep_pins = 0;
    (*t).sleep_pins_n = 0;
    // SAFETY: 静态槽 boot 期注册后只读。
    match unsafe { SLEEP_PIN_RELEASE_HOOK } {
        Some(h) => {
            // SAFETY: 调用点合同（见函数文档）；p 起的 n 个元素是定值。
            unsafe { h(p, n) };
            n
        }
        None => 0,
    }
}

/// REAP 后处理钩子槽（P2-2 退出异步化）：[`reap_drain`] 尾部（REAPQ 锁窗外）
/// 调用。注册者 = `内核` crate boot 期（`syscall::install`——sched 不依赖
/// kernel，EXIT_HOOK 同款反转注入）。用途：kernel 侧 pending ht-drain 队列
/// （末线程退出钩子只 O(1) 移交 Process 钉住引用，`ht.drain()` 的 O(表) 清理
/// 移到本异步半场——见 kernel/src/process.rs HT_DRAINQ 块）。
///
/// 调用语境 = [`reap_drain`] 的全部调用点（CPU0 `idle_loop` 两臂 +
/// `yield_now` 切回尾 + [`on_irq_tick`] 入口〔W3-KL4-b：忙核 tick 排水〕）：
/// 恒 CPU0、IRQ 屏蔽；REAPQ 锁已放（REAPQ 段让位或排完），其余在身锁随调用点
/// ——idle 环顶与 tick 打断 EL0 零锁；SVC 0x3F 续行尾在身 RQ0、RQ1、KL（锁类
/// RQ_TABLE）；tick 打断 0x2E 拷贝窗时在身被断流的 SQ、RQ0、RQ1、KL；tick
/// 打断任务态打印窗的形态到不了这里（`reap_drain` 整拍让位）。KL 在身的臂
/// 退化（不取不放），KL 不在身的臂钩子内物理取放。
/// SVC 派发尾回收驱动点走 [`reap_drain_bounded`]，不调本钩子——那边的句柄
/// 表推进由 kernel 侧的小拍自带（带上限，单次系统调用返回的延迟有界）。
/// 未注册（ktest/boot 早期窗、纯 sched 消费者）静默空过。
static mut REAP_POST_HOOK: Option<fn()> = None;

/// 注册 REAP 后处理钩子（kernel 语义层 boot 期调用，EXIT_HOOK 同模式；
/// 签名 `fn()`——无参无返，队列在 kernel 侧自治）。
pub fn set_reap_post_hook(f: fn()) {
    // SAFETY: boot 单线程注册；此后只读。
    unsafe { REAP_POST_HOOK = Some(f) };
}

/// REAP 待办钩子槽（回收排水刀）：问内核「句柄排水队列是否有待办」（kernel
/// 侧 HT_DRAINQ 的待办位，`process::ht_drain_pending`——sched 不依赖
/// kernel，REAP_POST_HOOK 同款反转注入）。用途 = [`on_irq_tick`] 片燃尽支
/// 的回收让点判据（`berry_balface::reap_yield_due` 的中间参，见
/// [`reap_yield_due_now`]）与派发返回处的回环重查（[`reap_pending_here`]）：
/// REAPQ 已排空而 HT_DRAINQ 还压着已退进程的钉住引用时，仅靠本核 REAPQ
/// 长度看不出待办，须经本钩子问。只读钩子、零锁零分配——调用语境可以是
/// 中断上下文（tick），钩子体内只做一次原子读。未注册（纯 sched 消费者、
/// 注册前的 boot 早期窗）视为无待办。A12 纪律外的例外：钩子槽沿 REAP_POST_HOOK
/// 的 `static mut Option` 形（已入册 writable_globals），不另立原子壳。
static mut REAP_PENDING_HOOK: Option<fn() -> bool> = None;

/// 注册 REAP 待办钩子（kernel 语义层 boot 期调用，[`set_reap_post_hook`]
/// 同模式；签名 `fn() -> bool`——返真 = 句柄排水队列有待办）。
pub fn set_reap_pending_hook(f: fn() -> bool) {
    // SAFETY: boot 单线程注册；此后只读。
    unsafe { REAP_PENDING_HOOK = Some(f) };
}

/// 待回收任务队列，**每核一份**（回收排水刀，调度域遗漏审计 S04/S06；2026-11-24
/// 立、2026-12-04 随 H2 并线落地）。槽数取 `berry_balface::PERCPU_SLOTS`
/// （[`REAPQ_CPUS`]），核 k 排槽 k。**cap 256 每槽**（SMP 第三虫修复，沿革 189
/// 的单核旧值 32 → 256）：rootfs 相 app/uutils churn 的退出突发在两核竞速下实测
/// 33-60 个，256 = 实测峰值的 4-8 倍余量（数组只存指针 8B/槽；栈本体随任务存活
/// 堆分配，与此无关）。
///
/// 现行约束（条目按家核入槽，路由与溢出分路见 [`reapq_push`]）：
/// - **自退出条闭合**：自退者先存本核离场槽（[`DEPARTED`]），恢复点
///   [`departed_flush`] 在它完成寄存器保存与换栈之后压进**本核槽**——「在队即
///   已离栈」的不变式由离场槽立住，每核一份之后排水者与入队者同核，不变式不变。
/// - **杀链条目按被回收者的家核入槽**（[`kill_all_tasks_by_pinned`]）：RQ 臂只
///   扫杀出者本核的环，环上任务的 `home_cpu` 即本核，条目仍落本核槽；SLEEPQ
///   臂杀到的被杀者可能还在它家核的栈上跑 `block_current` 放锁之后的收尾指令
///   （state 已是 Blocked、已入 SLEEPQ、切换存帧未完成——入队不等于已切出），
///   条目落它家核的槽，由家核的排水点释放：家核此刻还在跑它的收尾指令，
///   家核的排水者只能在它的切换存帧完成之后运行（收尾指令全程 IRQ 屏蔽，
///   家核的任务语境排水点与中断语境的 tick 入口排水都要等它换栈之后才轮到），
///   「入睡者在副核、杀出者在主核」与反向都闭合。依据的不变式两条：在核 X 的
///   环上（Ready 或 Running）的任务 `home_cpu == X`；在 SLEEPQ 里的任务
///   `home_cpu == 它上次运行（调 `block_current`）的核`。`home_cpu` 的运行期
///   写点只有四处，前三处都不作用于正在环上运行的任务：[`enqueue_with_kick`]
///   入环前写目标核号（spawn、唤醒、超时三条调用面——后两条先把它摘出
///   SLEEPQ）、[`try_steal_one`] 回插本环前写本核号（偷取只取非 Running
///   者）、`eas_wake_pick` 唤醒迁核时改写（只经唤醒路径、同样先摘出 SLEEPQ）；
///   [`revoke_current_aspace`] 把当前任务的 `home_cpu` 拨回 0 只发生在它自退的
///   路上（走离场槽压本核槽，不经家核路由）。不经 [`enqueue_with_kick`] 直接入
///   环的手搭盒（ktest、REAPSMP 探针）由调用侧把 `home_cpu` 写成入环的核。
///   残余窗（不在本刀闭合范围）：被杀者刚被唤醒迁核、原核还停在它的收尾指令
///   里时，它在新核的环上是 Ready、`home_cpu` 已是新核——RQ 臂的条目落新核槽，
///   新核的排水可在原核存帧完成之前释放它；要闭须 `TaskContext` 加 quiesced
///   标志。
/// - **排水点**：CPU0 `idle_loop` 环顶两臂、副核 `park_recheck` 环顶、各核
///   `yield_now` 切回尾、各核 SVC 派发尾的有界形 [`reap_drain_bounded`]、CPU0
///   的 tick 入口（W3-KL4-b）——见 [`reap_drain`]；都只排**本核槽**。常驻忙
///   任务占核、idle/park 环顶与 yield 尾都到不了时，由 tick 片燃尽拍的回收让点
///   把 cur 逼回环顶（`reap_yield_due_now`）。
/// - **互斥面**：[`REAPQ_LOCK`] 全局一把加 `HELD_REAPQ` 位感知协议原样保留
///   （SVC ALL 类入口物理持锁到舞蹈放锁或 SVC 出口；kill 链/内核任务直调的
///   压队与各排水点按位退化或物理取放）。条目按家核入槽之后同一槽有两个写者
///   （槽核自己的 push 与 drain、对核 push 来的杀链条目），全在 REAPQ 锁窗内
///   写——槽与计数在锁内是真值；锁外的门读与 tick 判据读到陈旧零的后果分两
///   种核：忙核由片燃尽拍的回收让点兜住（晚一拍排水）；深 park 的核不漏靠的
///   不是 Ordering 模型——压队侧 `dmb ish` 先于 SGIR 写完成（槽核副本已被无效
///   化）加异常入口冲刷投机态，这是硬件屏障论证。对核压入之后向槽核发一发
///   `SGI_RESCHEDULE`（深 park 的核没有 tick、不会自己醒来排水）；发送数按
///   目的核计入 [`REAPQ_KICKS`]。
/// - **溢出面**（调度审计 S06）三路：current 条目泄漏；不是 current 且槽是
///   本核的条目同步释放；不是 current 且槽是对核的条目泄漏。三路都记
///   [`REAPQ_OVERFLOW`] 计数并 loud 前 4 次——见 [`reapq_push`]。
static mut REAPQ: [[*mut Task; REAPQ_CAP]; REAPQ_CPUS] =
    [[core::ptr::null_mut(); REAPQ_CAP]; REAPQ_CPUS];
/// REAPQ 各核槽的「占用数加累计排水数」，一个原子字（04 号审计机会五②，
/// 2026-11-17 原子化免锁门；回收排水刀起每核一槽）：低 `REAPQ_LEN_BITS` 位是
/// 占用槽数（帽 256，不向高位进位），其余位是累计排水数。两段同在一个字里，
/// 读者一次读数拿到的就是一致的一对——REAPSMP 探针据此算「这一批落进副核
/// 槽的枚数」：压队前后两个读数的「占用数增量加累计排水增量」只增于落槽、
/// 不减于排水（排水把占用数减 n 的同一次读改写里给累计排水加 n），与家核何时
/// 排水无关。各槽的写点 = [`reapq_put`] 的 `fetch_add(1)`（先槽后计数；条目按
/// 家核入槽，两核都可能写同一槽）与槽核排水那一次 `fetch_add`，全在 REAPQ 锁
/// 窗内。锁窗外读者 = 两排水函数入口的免锁门与 [`reapq_pending`] /
/// [`reapq_len`] 一族的只读口、tick 回收让点判据与 `reap_pending_here`
/// （Relaxed 快照，不是锁内真值）。位宽、两段解码与排水增量的算术单源在
/// `berry_balface`（`REAPQ_LEN_BITS`、`reapq_len_of`、`reapq_reaped_of`、
/// `reapq_drain_bump`，宿主机测试钉住）。
/// A12 纪律：原子 static（非 static mut），WAIT_HASH 同款口径，免入册
/// writable_globals（该门禁只执法 static mut / UnsafeCell 直写形态）。分核槽
/// 用 [`Counter`] 缓存行独占壳（SWITCHES 同款——两槽同缓存行 = 跨核 RMW
/// 伪共享，04 号审计机会三判例）。
static REAPQ_LEN: [Counter; REAPQ_CPUS] = [const { Counter::new() }; REAPQ_CPUS];
static REAPQ_EPOCH: [AtomicU64; REAPQ_CPUS] =
    [const { AtomicU64::new(0) }; REAPQ_CPUS];
/// REAPQ 溢出的 loud 计数：前 4 次溢出各打一行串口。写点全在 REAPQ 锁窗内
/// （[`reapq_put`]），读改写经 `berry_reapface::bounded_push`。[`init`] 把它
/// 清零——ktest 的溢出样本在 init 之前跑、自己就把四次额度用光，分账之后
/// 运行期从零起算（依赖 `ktest::run()` 先于 `berry_sched::init()` 的先后序，
/// kernel/src/main.rs `rust_main`：前者在 ktest 门内、后者在其后的 boot 屏蔽窗）。
static mut REAPQ_WARNED: usize = 0;
// W3-Q141：容量单源迁 berry_reapface（host 钉板）——HT_DRAINQ_CAP 同值
// 256 的「同容量哲学」自此机器对拍（face 测 constants_frozen）。
const REAPQ_CAP: usize = berry_reapface::REAPQ_CAP;
/// REAPQ 槽数（每核一份）：与 per-CPU 计数器槽宽同数（Wave 2AT 起全域
/// `PERCPU_SLOTS` 槽——`SWITCHES`/`SmpCpu` 槽位制同宽，
/// `berry_balface::PERCPU_SLOTS` 单源）。
const REAPQ_CPUS: usize = berry_balface::PERCPU_SLOTS;
/// REAPQ 互斥锁（S-3c c-2a 落形 → **c-2b slice 2 取放启用**；持有位 =
/// `HELD_REAPQ`，记账在 `reapq_push`/`reap_drain` 本面）。七层冻结锁序第三
/// 层；3-1b 起 KL 包络剥除——独立串行面（SLEEPQ_LOCK/RQ 锁同口径）。条目按
/// 家核入槽之后它串行两核对同一槽的 push 与槽核的 drain。
static REAPQ_LOCK: SpinLock = SpinLock::new();
/// REAPQ 溢出累计（调度审计 S06：溢出支原只打四次告警、零计数——泄漏多少
/// 无账）。全局一个原子计数：错误路径的低频事件，不做每核槽（读侧免求和）；
/// 写点 = [`reapq_put`] 溢出支（三路都记）。读侧 = [`reapq_overflow_total`]
/// （ktest 溢出样本与 REAPLB churn 探针）。原子 static（非 static mut），
/// A12 纪律同 [`REAPQ_LEN`]。
static REAPQ_OVERFLOW: AtomicUsize = AtomicUsize::new(0);
static REAPQ_KICK_EPOCH_MISMATCH: AtomicUsize = AtomicUsize::new(0);

/// REAPQ 跨核踢的发送计数，按目的核分槽（回收排水刀评审 S-1、T-1、G-1）：
/// 写点 = [`reapq_kick`]，`send_sgi` 返回之后加一（计数所示的发数必已写完
/// SGIR）。计数下标与 SGIR 的目标位图同取自槽号：分槽只把发送数按槽核分开
/// 记，钉的是「压队走了踢的支」——条目入错槽时踢支不进、读数为 0，与落槽数
/// 同红；SGIR 里实际写的位图、SGI 号与栅不在这枚计数的判别范围内。只记发
/// 送，不记到达——到达数是全核口径且 GIC 会合并同号 SGI，不能当判据。读侧 =
/// [`reapq_kicks`]（REAPSMP 探针第二幕）。[`Counter`] 缓存行独占壳。
static REAPQ_KICKS: [Counter; REAPQ_CPUS] = [const { Counter::new() }; REAPQ_CPUS];

/// 核号 → REAPQ 槽下标（钳位：域外核号收敛尾槽，不 panic——硬件口径下
/// `cpu_id()` 只产 0/1，ktest/boot 早期窗恒 0）。
#[inline]
fn reapq_slot(cpu: usize) -> usize {
    if cpu < REAPQ_CPUS {
        cpu
    } else {
        REAPQ_CPUS - 1
    }
}

/// 从在线掩码选本核优先的 REAPQ 槽：当前核在线时保持本核语义；当前核离线
/// （热插拔测试或在线掩码竞态）时退到最低在线槽；HAL 在线位图始终保留
/// CPU0，因此无在线目标时仍使用 slot 0 作为 boot 保底。
#[inline]
fn reapq_online_local_slot(online: u32) -> usize {
    let width = REAPQ_CPUS.min(32);
    let slots_mask = if width == 32 {
        u32::MAX
    } else {
        (1u32 << width) - 1
    };
    let online_slots = online & slots_mask;
    let me = reapq_slot(hal::smp::cpu_id());
    if (online_slots & (1u32 << me)) != 0 {
        me
    } else if online_slots != 0 {
        online_slots.trailing_zeros() as usize
    } else {
        0
    }
}

/// 取 [`REAPQ_LEN`] 一个读数里的占用数（解码单源在 `berry_balface`；位宽 16，
/// 帽 256 之外留余量，`fetch_add(1)` 不会进位到累计排水那一段）。
#[inline]
fn reapq_len_of(word: u64) -> usize {
    berry_balface::reapq_len_of(word)
}

/// 取 [`REAPQ_LEN`] 一个读数里的累计排水数（解码单源在 `berry_balface`）。
#[inline]
fn reapq_reaped_of(word: u64) -> usize {
    berry_balface::reapq_reaped_of(word)
}

/// [`reapq_put`] 的结果（REAPQ 锁窗外处置用；ktest 压队口 [`reapq_push_kt`]
/// 把它原样回给调用方断言——loud 与分路靠断言钉，不靠串口行）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum ReapPut {
    /// 入队；`kick` = 槽不是本核（参与门开着时 [`reapq_push_routed`] 向槽核发
    /// 一发踢）。
    Push { kick: bool },
    /// 溢出：`loud` = 这次的溢出在 loud 额度内（前 4 次——生产口据此打告警
    /// 行）；`leak` = 条目只能泄漏（是 current，或槽是对核的——拿不准它切
    /// 出去没有）；否则已同步释放。
    Overflow { loud: bool, leak: bool },
}

/// 压队（IRQ 屏蔽窗内）：条目是 current（ktest 的 REAPLK 样本手搭的形；生产的
/// 自退者走离场槽、不经这里）压本核槽；其余条目（[`kill_all_tasks_by_pinned`]
/// 的被杀者、ktest 与探针经 [`reapq_push_kt`] 压的手搭盒）按条目的 `home_cpu`
/// 压进它家核的槽——闭窗依据与所依赖的不变式见 [`REAPQ`] 头注「杀链条目按被
/// 回收者的家核入槽」。REAPQ 锁窗（c-2b slice 2）：kill 链调用点在 RQ/SQ 锁窗
/// 外（KL 窗内裸 REAPQ 窗）；ktest 直调无锁在身。位感知退化（c-2c slice 2a）：
/// REAPQ 位已置（SVC 入口预取的结构位集含它）即物理锁在手，只写槽。跨核入槽
/// 是跨核写槽，REAPQ 锁照取（调用点本就物理持锁或位感知退化）——槽与计数在
/// 锁内是真值。
///
/// **跨核踢**：槽核不是本核且参与门已开时，锁窗外向槽核发一发
/// `SGI_RESCHEDULE`（[`reapq_kick`]——[`enqueue_with_kick`] 同款写法）：深
/// park 的核没有 tick、不会自己醒来排水。每枚都踢，不按「槽由空变非空」节流：
/// 环顶排水之后到武装 wfi 之间入槽的条目不过任何回环重查，醒源只有随行的
/// SGI。不节流的必要性没有实证，记在欠账。代价 = 收端每枚一次中断。
///
/// **溢出支**（调度审计 S06）三路：条目是 current（还在自己的栈与盒上跑尾
/// 码）只能泄漏；条目不是 current 且槽是本核（SLEEPQ 臂的被杀者在本核入睡、
/// RQ 臂的被杀者在本核环上 Ready，而本核此刻跑着压队者）同步 drop——它从未
/// 入队、独占持有，释放经 [`reap_free_sync`] 在 KL 窗内做（分配器纪律同
/// [`reap_drop_batch`]）；条目不是 current 且槽是对核（拿不准它切出去没有）
/// 泄漏——家核槽满 256 时那核本就压着一批待排。三路都对 [`REAPQ_OVERFLOW`]
/// 计数、前 4 次 loud（措辞分 leak 与 freed）。loud 打印在锁窗外（错误路径，
/// 窗最短化）。
unsafe fn reapq_push(t: *mut Task) {
    // SAFETY: 调用方契约（IRQ 屏蔽；非 current 的条目压队后不再触）；生产口不静音。
    // 回执不看：溢出的处置（同步释放或泄漏）与 loud 行都已在共同体里做完。
    let _ = reapq_push_inner(t, false);
}

/// 压队的槽路由共同体（生产口 [`reapq_push`] 与 ktest 口 [`reapq_push_kt`] 共
/// 用；`quiet` 见 [`reapq_push_routed`]）：条目是 current 压当前在线本核槽，其余按条目的
/// `home_cpu` 压进它家核的槽，家核离线时回退到当前在线本核槽（当前核离线则取最低在线槽，
/// 无在线槽保留 slot 0 兜底；域外核号钳位到尾槽，与排水同一路由——核 k 排槽 k）。
///
/// # Safety
/// IRQ 屏蔽窗内调用；`t` 是独占的 Task 指针；回执为溢出且 `leak` 为假时 `t`
/// 已被释放、调用方不得再触。
unsafe fn reapq_push_inner(t: *mut Task, quiet: bool) -> ReapPut {
    // SAFETY: IRQ 屏蔽窗内读 CURRENT；手搭的 current 此刻仍是 current。
    let is_cur = t == current_task();
    // 槽路由：current 条目恒取当前在线本核（本核若理论离线则取最低在线槽）；
    // 其余条目优先按 home_cpu，home_cpu 已离线时回退到上述在线本核槽。
    // home_cpu 在任何可能的释放之前读，在线掩码与路由使用同一份快照。
    let online = reap_target_cpu_mask();
    let local = reapq_online_local_slot(online);
    let slot = if is_cur {
        local
    } else {
        let requested = reapq_slot((*t).home_cpu as usize);
        if (online & (1u32 << requested)) != 0 {
            requested
        } else {
            local
        }
    };
    // SAFETY: 调用方契约（IRQ 屏蔽；非 current 的条目压队后不再触）。
    reapq_push_routed(slot, t, is_cur, quiet)
}

/// [`reapq_push`] 的槽已定形：把 `t` 压进槽 `slot`（`is_cur` 见彼处），锁窗外
/// 按结果踢槽核或同步释放，把裁决回给调用方。`quiet` = 不打 loud 行（ktest
/// 压队口 [`reapq_push_kt`] 专用——冒烟的见行即红助手 `reclaim_overflow_check`
/// 对 `reapq overflow` 行零容忍，样本造的溢出不是健康靴的溢出，不许它落到
/// 串口上；生产口恒假，照旧打印）。
///
/// # Safety
/// IRQ 屏蔽窗内调用；`t` 是独占的 Task 指针，`is_cur` 为假时压队之后调用方
/// 不得再触它（溢出支可能已释放）。
unsafe fn reapq_push_routed(slot: usize, t: *mut Task, is_cur: bool, quiet: bool) -> ReapPut {
    let me = reapq_slot(hal::smp::cpu_id());
    let phys = !held_test(HELD_REAPQ); // 位感知退化（c-2c slice 2a）
    if phys {
        reapq_acquire();
        held_mark(HELD_REAPQ, true);
    }
    let requested = reapq_slot(slot);
    // 先验证再写，不能先覆盖旧 token 再拿新值同自己比较。偏好家核，
    // 生命周期已变时改选当前可排水核；仅成功压入才由 reapq_put 发布代际。
    let mut target = None;
    for _ in 0..3 {
        let live = reap_target_cpu_mask();
        if live == 0 { break; }
        let candidate = if live & (1u32 << requested) != 0 {
            requested
        } else {
            reapq_online_local_slot(live)
        };
        let epoch = hal::smp::cpu_phase_epoch(candidate);
        if reapq_epoch_compatible(candidate, epoch)
            && reap_target_cpu_mask() & (1u32 << candidate) != 0
            && hal::smp::cpu_phase_epoch(candidate) == epoch
        {
            target = Some((candidate, epoch));
            break;
        }
    }
    // 没有稳定接收槽时也必须走同一个解锁出口。远核栈可能仍在使用，按跨核满槽处置。
    let out = if let Some((slot, epoch)) = target {
        reapq_put(slot, t, is_cur, me, epoch)
    } else {
        REAPQ_OVERFLOW.fetch_add(1, Ordering::Relaxed);
        let (verdict, warned) = berry_reapface::bounded_push(REAPQ_CAP, REAPQ_CAP, REAPQ_WARNED);
        REAPQ_WARNED = warned;
        let loud = matches!(verdict, PushVerdict::Overflow { loud: true, .. });
        ReapPut::Overflow { loud, leak: is_cur || requested != me }
    };
    if phys {
        held_mark(HELD_REAPQ, false);
        reapq_release();
    }
    match out {
        ReapPut::Push { kick: true } => {
            if let Some((slot, _)) = target { reapq_kick(slot); }
        }
        ReapPut::Push { kick: false } => {}
        ReapPut::Overflow { loud, leak: true } => {
            if loud && !quiet {
                hal::uart_puts(b"reapq overflow (leak)\n");
            }
        }
        ReapPut::Overflow { loud, leak: false } => {
            // SAFETY: 调用方契约（`is_cur` 假 = 压队后无人再触 `t`）；条目从未
            // 入队、独占持有。先释放后打印（措辞里的 freed 是既成事实）。
            reap_free_sync(t);
            if loud && !quiet {
                hal::uart_puts(b"reapq overflow (freed)\n");
            }
        }
    }
    out
}

/// 物理取放 REAPQ 锁、把 `t` 压进**本核槽**、按非 current 处置——**不看持有
/// 位**。恢复点专用（[`departed_flush`]）：刚切回的任务 `held_locks` 位集仍是
/// 挂起前的逻辑持有（位只在切回的「取」步之后才重新对应物理锁，见
/// [`klock_acquire_switch`]），此刻物理锁全放，位感知退化会把压队错当成「锁在
/// 手」而无锁写槽。两处的条目都已离栈、家核就是本核，不走 [`reapq_push`] 的
/// 家核路由。
///
/// # Safety
/// IRQ 屏蔽窗内调用；`t` 是独占的 Task 指针，压队之后调用方不得再触它。
unsafe fn reapq_push_local(t: *mut Task) {
    let me = reapq_slot(hal::smp::cpu_id());
    reapq_acquire();
    // SAFETY: 物理持 REAPQ 锁。
    let out = reapq_put(me, t, false, me, hal::smp::cpu_phase_epoch(me));
    reapq_release();
    match out {
        ReapPut::Push { .. } => {}
        ReapPut::Overflow { loud, .. } => {
            // SAFETY: 调用方契约（独占、此后不再触）；条目从未入队。
            reap_free_sync(t);
            if loud {
                hal::uart_puts(b"reapq overflow (freed)\n");
            }
        }
    }
}

/// REAPQ 锁窗内压一条到槽 `slot`（先槽后计数，04 号审计机会五②，2026-11-17：
/// 窗内程序序 = 槽写先落、计数后涨——计数所示槽数必已写；免锁门读者读非零只
/// 引入慢路径）。Relaxed 全家 = 家法先例（WAIT_HASH/LB_TICKS 同款），不加
/// Release——正确性边界是锁窗，门读漏由后续排水点兜底。容量律与 loud 防风暴
/// 计数推进的单源是 [`berry_reapface::bounded_push`]（host 钉板；槽写与溢出
/// 分路留此物理壳）。
///
/// # Safety
/// REAPQ 锁窗内调用（物理持锁或 `HELD_REAPQ` 位在集）。
unsafe fn reapq_put(slot: usize, t: *mut Task, is_cur: bool, me: usize, epoch: u64) -> ReapPut {
    let n = reapq_len_of(REAPQ_LEN[slot].v.load(Ordering::Relaxed));
    let (verdict, warned) = berry_reapface::bounded_push(n, REAPQ_CAP, REAPQ_WARNED);
    REAPQ_WARNED = warned;
    match verdict {
        PushVerdict::Push => {
            if n == 0 {
                REAPQ_EPOCH[slot].store(epoch_token_expected(epoch), Ordering::Release);
            }
            REAPQ[slot][n] = t;
            REAPQ_LEN[slot].v.fetch_add(1, Ordering::Relaxed);
            ReapPut::Push { kick: slot != me }
        }
        PushVerdict::Overflow { loud, .. } => {
            REAPQ_OVERFLOW.fetch_add(1, Ordering::Relaxed);
            ReapPut::Overflow { loud, leak: is_cur || slot != me }
        }
    }
}

/// 跨核踢：向槽核发一发 `SGI_RESCHEDULE`（[`enqueue_with_kick`] 同款写法）。
/// 栅：槽写与计数涨先于 SGI 的 MMIO 写对外可见——深 park 的槽核被叫醒后
/// `reap_drain` 的免锁门读读的是现值。这是硬件屏障论证（dmb ish 先于 SGIR
/// 写完成，异常入口又冲刷投机态），不是 Ordering 模型给的保证：中断不是同步
/// 事件，发端计数涨是 Relaxed，只改门读的 Ordering 或只在收端补栅都造不出
/// happens-before（回收排水刀评审 T-4）。
///
/// 调用语境：[`reapq_push_routed`] 的取放段之外（MMIO 非阻塞、不触槽结构）。发送前
/// 重读在线掩码：若原目标在压队到踢核之间离线，改踢当前在线本核（本核离线则最低在线槽），
/// 避免把 SGI 发往已离线核；回退到本核时无需自踢。
/// ALL 类调用面里能走到这一臂的只有两条杀链调用面：process_exit（0x33）的
/// 物理 REAPQ 锁要到 `switch_away_forever_with` 的舞蹈放锁才开；
/// process_terminate（0x3B）正常返回，要到派发尾才开（其间隔着 handler 尾巴
/// 与 TERM 行的 PRINT_LOCK 自旋）。槽核此刻来排水会在取锁上自旋到那一步，
/// 有界无环（两条路上压队者都不等槽核——TLB 回执等待在 `svc_exit_class`
/// 之后）。
fn reapq_kick(slot: usize) {
    if !hal::smp::par_enabled() {
        return;
    }
    let online = reap_target_cpu_mask();
    let requested = reapq_slot(slot);
    let target = if (online & (1u32 << requested)) != 0 {
        requested
    } else if online != 0 {
        reapq_online_local_slot(online)
    } else {
        return;
    };
    let target_epoch = hal::smp::cpu_phase_epoch(target);
    if hal::smp::cpu_phase(target) == hal::smp::CpuPhase::Offline
        || !reapq_epoch_compatible(target, target_epoch)
    {
        REAPQ_KICK_EPOCH_MISMATCH.fetch_add(1, Ordering::Relaxed);
        return;
    }
    // 原调用只在远槽入队时进入；目标热插拔回退到本核后无需自踢。
    if target == reapq_slot(hal::smp::cpu_id()) {
        return;
    }
    core::sync::atomic::fence(Ordering::Release);
    // SAFETY: 写 GICD_SGIR（EL1）；List 位图 = 在线目标核。
    unsafe {
        hal::gic::send_sgi(
            hal::gic::SGI_RESCHEDULE,
            hal::gic::SgiTarget::List(1u32 << target),
        )
    };
    REAPQ_KICKS[target].v.fetch_add(1, Ordering::Relaxed);
}

/// 溢出支的同步释放（非 current 且槽是本核的条目——从未入队、独占持有）：
/// drop 须在 KL 窗内（Task Box 与 32 KiB 栈帧的归还是两次分配面的放，纪律同
/// [`reap_drop_batch`]）。在身与否看**物理持有镜像** `kl_held` 而不看任务
/// 位——这条路的调用面里有 EL0 故障杀链：IRQ 语境经 irqsave 守卫持 KL，而
/// 被打断任务的位集是它进中断前的（全零）。
///
/// # Safety
/// IRQ 屏蔽；`t` 是独占的 Task 指针（对应的任务已离栈或从未在执行）；不持
/// REAPQ 锁；取 KL 的点无内层锁在手（KL 是最内的一把）。
unsafe fn reap_free_sync(t: *mut Task) {
    let held = hal::kern_lock::kl_held();
    if !held {
        klock_acquire_raw();
    }
    drop(alloc::boxed::Box::from_raw(t));
    if !held {
        klock_release_raw();
    }
}

/// 自退任务的 per-CPU 离场槽（每核一格，存一枚尚未压 REAPQ 的离场任务）。
/// 自退任务 ([`switch_away_forever_with`]) 把自己存进来时还在自己的栈与
/// Task Box 上执行；到 [`hal::task::context_switch`] 把它的寄存器存进
/// `Task::ctx` 并换栈之后，排水侧才可能安全 drop 它。直接在 RQ 窗内
/// `reapq_push` 的话，入队核放锁到换栈之间（放锁三次加切换汇编）排水核
/// 即可取锁弹出并 drop——32 KiB 栈被还帧重分配、Task 槽被推回 slab，而
/// 入队核还在其上运行。
///
/// 契约：**每核独占写**——存 = 本核上正在自退的当前任务（IRQ 屏蔽、存后
/// 到换栈之间本核不切换）；取 = 本核任一恢复点（[`departed_flush`]，同样
/// IRQ 屏蔽）。他核永不触达别核的槽，跨核交接全走 REAPQ 锁。
/// 原子 static 而非 static mut：A12 纪律（[`REAPQ_LEN`] 同款——免入册
/// writable_globals）；Relaxed 即可，槽本身不跨核。
static DEPARTED: [AtomicPtr<Task>; berry_balface::PERCPU_SLOTS] =
    [const { AtomicPtr::new(core::ptr::null_mut()) }; berry_balface::PERCPU_SLOTS];

/// 把正在自退的当前任务存进本核离场槽。槽里若已有一枚，旧占位者此刻必已
/// 离栈：本任务能在本核执行，说明存它之后本核已经完成过一次换栈——直接压
/// REAPQ，不让它被顶掉泄漏。这是防御面：十一处恢复点与两个首切蹦床都冲刷，
/// 生产面走到本核下一次自退之前槽已空；ktest 直调面可造出占位来钉这一手。
///
/// 调用语境：[`switch_away_forever_with`] 的 RQ 窗内（原 `reapq_push` 位）；
/// 旧占位者经 [`reapq_push_routed`] 压**本核槽**、按非 current 处置——**位
/// 感知**（SVC ALL 类的主体此刻物理持着 REAPQ 锁、位在集：走退化支只写槽，
/// 再物理取一次非重入的自旋锁就是自锁；这条调用点不是恢复点，不能用
/// [`reapq_push_local`]），RQ>REAPQ 正序或入口预取位退化，同原形；旧占位
/// 者早已离栈——本任务能在本核执行，说明存它之后本核已经完成过一次换栈。
///
/// # Safety
/// IRQ 屏蔽；`t` 是独占的 Task 指针，存后到它被冲刷压队之间没有任何执行流
/// 在它的栈与 Task Box 上（生产面：`t` 是本核当前任务，存后不再执行任何
/// 任务代码、直达 `context_switch`，本核经一次切换后才可能再存；ktest 直调
/// 面：`t` 不在任何队列上，存后调用方不再触它）。槽里若有旧占位者，它必
/// 已离栈（生产面由本核经一次切换保证；直调面由调用方按同一语义保证）。
pub unsafe fn departed_store(t: *mut Task) {
    let cpu = hal::smp::cpu_id();
    let slot = &DEPARTED[cpu];
    let old = slot.swap(t, Ordering::Relaxed);
    if !old.is_null() {
        // SAFETY: `old` 已离栈（见函数头注）；独占，压队后不再触。位感知压本核
        // 槽（见头注）；回执的处置（同步释放或泄漏）与 loud 行都已在里面做完。
        let _ = reapq_push_routed(reapq_slot(cpu), old, false, false);
    }
}

/// 恢复点冲刷：取本核离场槽压 REAPQ（槽空 = 零动作）。此刻槽里的任务已
/// 完成寄存器保存与换栈，排水侧弹出即可 drop。
///
/// 调用语境：`sched` 内每一处会返回的 `hal::task::context_switch` 调用点
/// 之后、`klock_acquire_switch` 之前（本核物理锁全放、IRQ 屏蔽）——共十一
/// 处：`yield_now` 直切臂与副核 park 臂、`block_current` 直切臂与 park 臂、
/// `try_preempt` 直切臂、`on_irq_tick` 的片燃尽直切臂与 F5 强制让点两臂
///（副核 park、CPU0 切 IDLE）、`on_sgi_resched` 直切臂、
/// `dispatch_from_park_ctx` 与 `dispatch_from_idle` 的切回点。新任务首切
/// 落在 arch 侧蹦床、不路过这里——蹦床起步经 `FIRST_RUN_HOOK` 槽调
/// [`departed_flush_hook`]，是第十二处冲刷点。
///
/// # Safety
/// IRQ 屏蔽；本核物理结构锁与 KL 均未持（压队恒物理取 REAPQ 锁）。
pub unsafe fn departed_flush() {
    let slot = &DEPARTED[hal::smp::cpu_id()];
    let t = slot.swap(core::ptr::null_mut(), Ordering::Relaxed);
    if !t.is_null() {
        // SAFETY: 槽里的任务已完成寄存器保存与换栈（见函数头注）；独占，压队后不再触。
        reapq_push_local(t);
    }
}

/// ktest 口：向环 `cpu` 的离场槽存一枚盒（[`departed_store`] 的按核形，不
/// 压旧占位者——测试保证槽空）。给热插拔 ACK 样本造对核 `DepartedPending`。
///
/// # Safety
/// IRQ 屏蔽；`t` 是独占的 Task 指针，不在任何环/队列上，存后到取回之间无
/// 执行流触它；`cpu` 的归属核此刻不在跑（ktest 对核未起）。
pub unsafe fn departed_store_kt(cpu: usize, t: *mut Task) {
    if cpu < berry_balface::PERCPU_SLOTS {
        DEPARTED[cpu].store(t, Ordering::Relaxed);
    }
}

/// ktest 口：取回环 `cpu` 的离场槽（[`departed_flush`] 的不压队形——盒由
/// 测试自己收回，所有权随之移交返回值；槽空返回 null）。
pub fn departed_take_kt(cpu: usize) -> *mut Task {
    if cpu >= berry_balface::PERCPU_SLOTS {
        return core::ptr::null_mut();
    }
    DEPARTED[cpu].swap(core::ptr::null_mut(), Ordering::Relaxed)
}

/// [`departed_flush`] 的 C-ABI 包装——arch 两个首切蹦床经 `FIRST_RUN_HOOK` 槽
/// 调用（kernel boot 注册）。蹦床语境即它的调用合同：IRQ 屏蔽，本核物理结构
/// 锁与 KL 均未持（新任务起步的第一条指令之前）。
pub unsafe extern "C" fn departed_flush_hook() {
    // SAFETY: 蹦床语境满足 [`departed_flush`] 的 Safety 前提（见函数文档）。
    unsafe { departed_flush() }
}

/// REAPQ 是否有积压——kernel 侧 SVC 派发尾回收钩子（`process::
/// exit_reclaim_svc_tail`）的免锁慢路门：每次系统调用返回只付这一次
/// Relaxed 读（锁窗外门读与 [`reap_drain`] 的免锁空门同款）。每核一份
/// 之后读的是**本核槽**：回写点 = 本核自己的排水，单边漏读只有「对核压
/// 进来的杀链条目恰落门后」一种，至多迟一拍（忙核由片燃尽拍的回收让点
/// 兜住，深 park 的核有随行的踢）。
pub fn reapq_pending() -> bool {
    reapq_len_slot(reapq_slot(hal::smp::cpu_id())) != 0
}

/// 本核 REAPQ 槽在册条数（只读口——ktest 对拍注册件单拍上限用；每核一份
/// 之后 = 本核槽）。[`REAPQ_LEN`] 是 Relaxed 原子：弹出侧持 REAPQ 锁读改
/// 写；本读只用于断言与诊断，不作快照一致性依据。
pub fn reapq_len() -> usize {
    reapq_len_cpu(hal::smp::cpu_id())
}

/// 核 `cpu` 的 REAPQ 槽占用数读口（回收排水刀——REAPSMP 探针读副核槽；
/// 域外核号钳位到尾槽，与压队/排水同一路由）。Relaxed 快照：与
/// [`reap_drain`] 入口免锁门同口径（非锁窗内真值，只供增长型与上界型
/// 断言）。
pub fn reapq_len_cpu(cpu: usize) -> usize {
    reapq_len_slot(reapq_slot(cpu))
}

/// 槽 `slot` 的占用数（一次原子读；读口与本核判据的共同底座）。
fn reapq_len_slot(slot: usize) -> usize {
    reapq_len_of(REAPQ_LEN[slot].v.load(Ordering::Relaxed))
}

#[inline]
fn reapq_epoch_compatible(slot: usize, phase_epoch: u64) -> bool {
    let queued = reapq_len_slot(slot);
    if queued == 0 {
        return true;
    }
    let token = REAPQ_EPOCH[slot].load(Ordering::Acquire);
    epoch_token_compatible(token, phase_epoch)
}


/// 本核 REAPQ 槽的「（占用数，累计排水数）」读口——两段出自同一次原子
/// 给累计数加上恰好的枚数）。Relaxed 快照。
pub fn reapq_len_reaped() -> (usize, usize) {
    reapq_len_reaped_cpu(hal::smp::cpu_id())
}

/// 核 `cpu` 的 REAPQ 槽「（占用数，累计排水数）」读口——两段出自同一次
/// 原子读（域外核号钳位到尾槽）。消费面是 REAPSMP 探针第二幕：压队前后各
/// 读一次，两个读数的「占用数增量加累计排水增量」就是这一批落进该槽的枚
/// 数的下界（依据见 [`REAPQ_LEN`] 注）；压队之后「累计排水增量不小于压队
/// 后读数的占用数」即那批条目已被排掉。Relaxed 快照。
pub fn reapq_len_reaped_cpu(cpu: usize) -> (usize, usize) {
    let word = REAPQ_LEN[reapq_slot(cpu)].v.load(Ordering::Relaxed);
    (reapq_len_of(word), reapq_reaped_of(word))
}

#[inline]
pub fn reapq_epoch_cpu(cpu: usize) -> u64 {
    REAPQ_EPOCH[reapq_slot(cpu)].load(Ordering::Acquire)
}

/// REAPQ 溢出累计读口（调度审计 S06 的计数面；ktest 与 REAPLB churn 探针
/// 以「探针前后差值为零」判没有新的溢出——loud 次数 [`REAPQ_WARNED`] 无读
/// 口，计数才是判据）。
pub fn reapq_overflow_total() -> usize {
    REAPQ_OVERFLOW.load(Ordering::Relaxed)
}

#[inline]
pub fn reapq_kick_epoch_mismatch_total() -> usize {
    REAPQ_KICK_EPOCH_MISMATCH.load(Ordering::Relaxed)
}

/// REAPQ 发往核 `cpu` 的跨核踢累计数读口（域外核号钳位到尾槽）。Relaxed
/// 快照，只供增长型断言（压队前后差不小于压进的批数——REAPSMP 探针第二幕）。
pub fn reapq_kicks(cpu: usize) -> usize {
    REAPQ_KICKS[reapq_slot(cpu)].v.load(Ordering::Relaxed) as usize
}

/// ktest 专用压队口（静音形）：把一个手搭的任务盒经 [`reapq_push`] 压进 REAPQ，
/// 把裁决（[`ReapPut`]）原样回给调用方。
/// 契约同 `reapq_push` 的 kill 链调用点——`t` 指向独占持有的 `Task` 盒
/// （`Box::leak` 所出、已离环离队、无他处引用），压队后调用方不再触它，
/// 所有权归队列、由 [`reap_drain`] 释放。槽路由同 `reapq_push`：手搭盒的
/// `home_cpu` 是构造初值 0、ktest 在 CPU0 上跑，条目落本核槽（在别的核上
/// 压手搭盒的调用方须先把 `home_cpu` 写成该核，REAPSMP 探针即如此）。溢出
/// 支按条目是不是 current 分路：不是 current（多数样本）同步释放而非泄漏——
/// 手搭盒从不在任何栈上运行，所有权随之释放；是 current（`REAPLK-K` 经
/// `current_set_kt` 把一枚手搭盒钉成当前任务再压）走泄漏路，所有权不移交。
///
/// **静音**：本口造的溢出不打 loud 行——冒烟的见行即红助手
/// `reclaim_overflow_check` 对 `reapq overflow` 行零容忍（每个带 ktest 的靴都
/// 跑溢出样本，不静音则冒烟的裸相与各专项相整片见行即红）。loud 与否由回执
/// 的 `loud` 字段带给调用方断言；生产压队口 [`reapq_push`] 不经本口，照旧
/// 打印。同步释放与跨核踢两件处置与生产口逐位相同。
///
/// # Safety
/// IRQ 屏蔽窗内调用；`t` 非空、有效且如上所述独占；回执为溢出且 `leak`
/// 为假时 `t` 已被释放。
pub unsafe fn reapq_push_kt(t: *mut Task) -> ReapPut {
    // SAFETY: 调用方契约（屏蔽窗、独占盒；所有权按回执处置）；槽路由与分路与
    // 生产口同一共同体，只多静音一件。
    reapq_push_inner(t, true)
}

/// 回收让点判据的物理臂（回收排水刀；判定律单源
/// `berry_balface::reap_yield_due`）：三参 = 本核 REAPQ 槽长度（原子读）、
/// 句柄排水队列是否待办（经 [`REAP_PENDING_HOOK`] 问内核，未注册 = 无待
/// 办）、`cur` 是否 idle 任务（[`is_idle`]）。调用语境 = [`on_irq_tick`]
/// 片燃尽支（IRQ 上下文，PSTATE.I=1）：全程只做原子读，零锁零分配。
/// `cur` 须非空。
#[inline]
fn reap_yield_due_now(cur: *const Task) -> bool {
    // SAFETY: 钩子槽 boot 单线程注册、此后只读（REAP_POST_HOOK 同款契约）。
    let hook = unsafe { REAP_PENDING_HOOK };
    let ht_pending = hook.map(|f| f()).unwrap_or(false);
    let cpu = hal::smp::cpu_id();
    let draining_cpu = hal::smp::cpu_phase(cpu) == hal::smp::CpuPhase::Draining;
    berry_balface::reap_yield_due(reapq_len_cpu(cpu), ht_pending, is_idle(cur))
        || draining_cpu
}

/// 派发返回处回环重查的「本核仍有回收待办」判据（回收排水刀评审 S-2）：本核
/// REAPQ 槽非空，或句柄排水队列待办（经 [`REAP_PENDING_HOOK`] 问内核，未
/// 注册 = 无待办）。读数与 tick 的回收让点判据（[`reap_yield_due_now`]）同
/// 一对，只是不等下一次 tick 来逼——任务自己经 block/exit/yield 离核时槽里
/// 可能已有条目、待办位可能已置。任务语境、IRQ 屏蔽窗内调用，全程只做原子读。
#[inline]
fn reap_pending_here() -> bool {
    let cpu = hal::smp::cpu_id() as usize;
    // Draining owner 只在源 RQ 仍有任务时要求回到环顶；RQ 已空时让
    // park_prepare_idle 正常选择低功耗状态，CURRENT/DEPARTED/REAPQ
    // 仍由下面的既有待办门负责。
    let draining_ready = hal::smp::cpu_phase(cpu) == hal::smp::CpuPhase::Draining
        && peer_load(cpu).0 != 0;
    if draining_ready {
        return true;
    }
    // SAFETY: 钩子槽 boot 单线程注册、此后只读（REAP_POST_HOOK 同款契约）。
    let hook = unsafe { REAP_PENDING_HOOK };
    let ht_pending = hook.map(|f| f()).unwrap_or(false);
    reapq_len_cpu(cpu) != 0 || ht_pending
}

/// 单批弹出的 Task 指针数帽（栈上定长数组，512 字节）：弹出一批只开一次
/// REAPQ 锁窗、随后只开一次 KL 窗，批间两锁都不持。
const REAP_DROP_BATCH: usize = 64;

/// [`reap_drain`] 的整拍让位判据（雷册 §A154，见其头注）：本核在身
/// KERN_LOCK 取自持有镜像（物理态），禁切计数取当前任务的。
unsafe fn reap_defer_all() -> bool {
    berry_reapface::reap_drain_defer_all(hal::kern_lock::kl_held(), preempt_count() > 0)
}

/// REAPQ 锁窗内自队尾弹出至多 `REAP_DROP_BATCH` 条到 `batch`（槽置空、
/// 计数回写），返回弹出条数（0 = 队列空）。免锁空门 + 锁窗内 Acquire 权威
/// 重读的双检形见 [`reapq_pop_tail_capped`]。
///
/// # Safety
/// IRQ 屏蔽；REAPQ 写点全在 IRQ 屏蔽退出路径；弹出侧持 REAPQ 锁串行。
unsafe fn reapq_pop_tail(batch: &mut [*mut Task; REAP_DROP_BATCH]) -> usize {
    reapq_pop_tail_capped(batch, batch.len())
}

/// 在 KL 窗内 drop 一批已弹出 REAPQ 的 Task（前 `k` 项非空，`k` 由调用方
/// 给出；逐项取走置空，纯释放零分配——「IRQ 上下文不碰分配器」铁则不破，
/// 释放非分配）。KL 取放走 `KLOCK_OPS` 槽；在身与否看当前任务的 KL 位
/// （[`HELD_TABLE`]，位感知退化——位在集的臂在身不重取，不在集的臂才取）。
/// 调用臂两形：KL 位不在集的臂——idle 环顶、tick 入口打断 EL0、派发尾与
/// park/idle 恢复点，本核零物理锁，取放 KL；KL 位在集的臂——本核已在类目
/// 含 REAPQ 位的全谱锁窗里（窗内被 tick 打断或窗内 yield），KL 与 REAPQ 都
/// 按逻辑持有退化、不重取。SVC 0x3F（`sys_thread_yield` 续行，锁类
/// RQ_TABLE——有 KL 位、无 REAPQ 位）到不了这里：弹出段按锁序前提让位
/// （见 [`reapq_pop_tail_capped`]）。位为假而取 KL 的那一步不持 REAPQ 锁
/// （两段锁窗分开）、取锁点无内层锁在手（KL 是此刻最内的一把——分配器、
/// ASID 与打印锁都在它之内、此刻都不在身；打印窗在身时整拍已在
/// [`reap_drain`] 入口让位）；持 REAPQ 锁的一侧从不等内层锁，故不成环。
///
/// # Safety
/// IRQ 屏蔽；`batch` 各项为 REAPQ 弹出的独占 Task Box 指针（对应的任务
/// 已离栈或从未在执行）；不持 REAPQ 锁；KL 的物理持有态与当前任务的 KL
/// 位一致（位为假 = 此刻可取 KL——取锁点无内层锁在手；位为真 = 已在身，
/// 不重取，外层结构锁持否不论）。
unsafe fn reap_drop_batch(batch: &mut [*mut Task; REAP_DROP_BATCH], k: usize) {
    if k == 0 {
        return;
    }
    // 合同自证（dev 构建立红）：任务位与物理持有镜像在此入口必同判——位假而
    // 锁在身，下面的取锁会在本核自旋死锁（KERN_LOCK 非重入）；位真而锁不在身，
    // 该取的没取。弹出段
    // 的锁序前提保证「位假 ⇒ 锁不在身」（类目含 REAPQ 位的必含表位，故位假
    // 时弹出段只在锁不在身下放行），切换舞蹈里「位真而锁暂放」的窗到不了这里。
    debug_assert_eq!(
        held_test(HELD_TABLE),
        hal::kern_lock::kl_held(),
        "reap_drop_batch: KL 任务位与物理持有镜像不一致"
    );
    let held = held_test(HELD_TABLE);
    if !held {
        klock_acquire_raw();
    }
    for i in 0..k {
        let p = core::mem::replace(&mut batch[i], core::ptr::null_mut());
        if !p.is_null() {
            drop(alloc::boxed::Box::from_raw(p));
        }
    }
    if !held {
        klock_release_raw();
    }
}

/// 回收退出任务的 Task Box + 内核栈（32 KiB/个，W0-8b 起；带宽类算术按 8 帧一枚算）——只排**本核槽**（回收排水
/// 刀起 REAPQ 每核一份）。调用面 = CPU0 `idle_loop` 稳态、副核
/// [`park_recheck`] 环顶、各核 `yield_now` 切回后、CPU0 的 [`on_irq_tick`]
/// 入口（W3-KL4-b：忙核 tick 排水，RQ 恒非空时 idle/yield 排水点饥饿的
/// 收口）；各核系统调用派发尾走带上限的
/// [`reap_drain_bounded`]（同一套两段锁窗）——**永不在被回收者自身上下文**。
/// 退出者已出 runqueue/
/// SLEEPQ、且已离栈（REAPQ 两源：自退 [`switch_away_forever_with`] 经离场槽
/// 在恢复点压队——压队时寄存器保存与换栈已完成；C-4b `process_terminate` /
/// T-1 `process_exit` 经 [`kill_all_tasks_by_pinned`] 先摘队再压队，从 Blocked
/// （SLEEPQ）/ Ready（runqueue）两态——见其头注）+ 钩子已平衡 pinned/
/// thread_key 引用（retain/release 成对；字段残留数值随 Box drop 无害）。
///
/// **drop 在 KL 窗内**：Task Box 与 32 KiB 栈帧的归还是两次分配面的放——
/// 堆与帧分配器自内核小刀第二批起有第 5 层 `ALLOC_LOCK` 自锁（KL 在外、
/// 分配器在内，与 `ht_drain_flush` 同一锁分层），这一窗对释放是冗余的充分
/// 条件，留作两段锁窗的结构（ktest ST5(3) 钉取放对称）。故 REAPQ 锁窗内只
/// 把指针弹到栈上定长数组，闭窗后取 KL 再逐个 drop（[`reap_drop_batch`]，
/// 在身与否的判法见其头注）。**不在持 REAPQ 锁时取 KL**：锁序 REAPQ 在外、
/// KL 在内，取锁时不持任何结构锁。
///
/// 压队侧全部持 REAPQ 锁（c-2b slice 2——参与态 CPU1 锁窗退出链可 push；
/// 3-1b 起 KL 包络剥除，REAPQ 锁独立串行——锁窗正确性自足）。
///
/// **锁序前提（2026-11-26，雷册 §A154）**：REAPQ 段进锁窗物理取 REAPQ，取的
/// 时刻在身锁里不得有 rank 高于 REAPQ 的锁（七类全序 SQ>队列>REAPQ>表，
/// KERN_LOCK 最内，PRINT_LOCK 更内）；drop 段与尾钩子在 KERN_LOCK 不在身时会
/// 物理取 KERN_LOCK，取的时刻同样不得在身更内的锁。两条判据
/// （`berry_reapface`，host 钉板）：
/// - `reap_drain_kl_conflict`——在身 KERN_LOCK 而 REAPQ 位不在集：弹出段跳过
///   （零条可丢，drop 段随之空过），尾钩子照跑。现役形态：yield 切回尾在 SVC
///   0x3F（锁类 RQ_TABLE）下在身 RQ0、RQ1、KERN_LOCK；tick 入口打断 0x2E 类
///   send/recv 的解蔽拷贝窗时被断流在身 KERN_LOCK（IRQ 地板让检测器看不见后
///   一种）。REAPQ 位在集时弹出段按位退化、不触物理取放，不受这一条约束。
/// - `reap_drain_defer_all`——IRQ 流打断任务态打印窗（被断流在身 PRINT_LOCK、
///   禁切计数大于零、KERN_LOCK 不在身）：REAPQ 段、drop 段与尾钩子都不进
///   ——打印窗下取 REAPQ 或 KERN_LOCK 都是逆序，整拍在入口让位。
///
/// 不让位的形态照排：idle 环顶零锁，tick 入口打断 EL0 零锁。被跳过的排水没有
/// 硬上界——由下一个不在解蔽持锁窗内送达的 tick 或 idle 环顶承接（每拍一个
/// 时间片，连续落进窗里的概率按窗占比几何衰减）；忙核上以 tick 入口排水点在席
/// 为前提。
pub fn reap_drain() {
    // SAFETY: REAPQ 写点（push）全在 IRQ 屏蔽退出路径；参与态下 CPU1 锁窗
    // 退出链可 push——弹出段持 REAPQ 锁串行。drop 段在 KL 窗内（头注）。
    unsafe {
        // 锁序前提（见头注）：打印包络窗里被 tick 打断——REAPQ 段、drop 段
        // 与尾钩子都不进。
        if reap_defer_all() {
            return;
        }
        let mut batch: [*mut Task; REAP_DROP_BATCH] = [core::ptr::null_mut(); REAP_DROP_BATCH];
        loop {
            let k = reapq_pop_tail(&mut batch);
            if k == 0 {
                break;
            }
            reap_drop_batch(&mut batch, k);
        }
    }
    // P2-2 退出异步化：REAP 排水尾钩子（两段锁窗之外、本函数所有调用点共用
    // ——CPU0 idle/yield/tick 语境）。kernel 侧 pending ht-drain 队列在此排水：
    // 退出钩子把末线程 Process 收口的 O(表) drain 移交到本半场，退出切换窗
    // 只剩 O(1) 簿记。未注册（ktest/boot 早期窗）静默空过；钩子内 KL 取放
    // 自管（kl_held 门——idle 臂与 tick 打断 EL0 的臂不在身取、SVC yield 续行
    // 臂在身退化跳过）。钩子恒调（REAPQ 空门的短路只罩弹出段；唯一的例外是
    // 入口的整拍让位）：HT_DRAINQ 分块尾账与 REAPQ 条数解耦，吞钩子 = 静默期
    // 无界滞留，违 process.rs「滞后上界 = 一个收割周期」不变式。
    if let Some(f) = unsafe { REAP_POST_HOOK } {
        f();
    }
}

/// [`reap_drain`] 的带上限形（SVC 派发尾回收驱动点专用）：从队尾弹出至多
/// `max` 条并丢弃（丢 Task Box 连带归还内核栈，纯释放零分配），返回实际
/// 弹出条数。**不调 [`REAP_POST_HOOK`]**——整条排空加大拍排句柄表属于
/// [`reap_drain`] 的 idle、yield 与 tick 三处调用点；派发尾把这一拍记在任意
/// 一次系统调用返回的延迟里（IRQ
/// 屏蔽、不可抢占），两条队列各带上限、各走各的拍。
///
/// 调用语境：恒 CPU0、IRQ 屏蔽、结构锁与 KL 均未持（派发尾在 SVC 出口放锁
/// 之后）。弹出段自持 REAPQ 锁窗；drop 段在 KL 窗内（[`reap_drain`] 头注
/// ——`max` 大于一拍时按 [`REAP_DROP_BATCH`] 分批，批间两锁都不持）。免锁
/// 空门同 [`reap_drain`]：门读在锁窗外，锁窗内以 Acquire 重读为权威。锁序
/// 前提的两条判据同 [`reap_drain`]（派发尾语境两项恒不触发——零锁、禁切
/// 计数零；判在是为了两个排水函数走同一条律）。
pub fn reap_drain_bounded(max: usize) -> usize {
    if max == 0 || reapq_len_slot(reapq_slot(hal::smp::cpu_id())) == 0 {
        return 0;
    }
    // SAFETY: 只读两个持有镜像（整拍让位判据，见 reap_drain 头注）。
    if unsafe { reap_defer_all() } {
        return 0;
    }
    let mut popped = 0;
    // SAFETY: 同 reapq_pop_tail / reap_drop_batch（IRQ 屏蔽；弹出的独占
    // Task Box 指针；KL 逻辑位如实）。
    unsafe {
        let mut batch: [*mut Task; REAP_DROP_BATCH] = [core::ptr::null_mut(); REAP_DROP_BATCH];
        while popped < max {
            // 余量不足一批时把数组可视长度截到余量——弹出条数帽仍是 max。
            let want = core::cmp::min(max - popped, batch.len());
            let k = reapq_pop_tail_capped(&mut batch, want);
            if k == 0 {
                break;
            }
            reap_drop_batch(&mut batch, k);
            popped += k;
        }
    }
    popped
}

/// ktest 清场口：排水**指定核**的 REAPQ 槽至多 `max` 条（弹出 + 归还——
/// [`reap_drain_bounded`] 的按槽形）。热插拔 ACK 样本把条目压进对核槽后，
/// 对核在 ktest 期不起、无人排它，不收场会让条目跨样本滞留。
///
/// # Safety
/// IRQ 屏蔽；无 REAPQ/KL 在手；`cpu` 的归属核此刻不在排水（ktest 对核未起）。
pub unsafe fn reapq_drain_slot_kt(cpu: usize, max: usize) -> usize {
    let slot = reapq_slot(cpu);
    if max == 0 || reapq_len_slot(slot) == 0 {
        return 0;
    }
    // SAFETY: 只读两个持有镜像（整拍让位判据，同 reap_drain_bounded）。
    if unsafe { reap_defer_all() } {
        return 0;
    }
    let mut popped = 0;
    // SAFETY: 同 reap_drain_bounded（弹出的独占 Task Box 指针；KL 逻辑位如实）。
    unsafe {
        let mut batch: [*mut Task; REAP_DROP_BATCH] = [core::ptr::null_mut(); REAP_DROP_BATCH];
        while popped < max {
            let want = core::cmp::min(max - popped, batch.len());
            let k = reapq_pop_slot_capped(slot, &mut batch, want);
            if k == 0 {
                break;
            }
            reap_drop_batch(&mut batch, k);
            popped += k;
        }
    }
    popped
}

/// REAPQ 锁窗内自**本核槽**队尾弹出至多 `cap` 条到 `batch`（`cap` 不超过
/// 批容量；槽置空、计数字的占用数减 k 累计排水数加 k 同一次读改写），返回
/// 弹出条数（0 = 队列空）。免锁空门 + 锁窗内
/// Acquire 权威重读的双检形：门读在锁窗外 Relaxed——单边漏读只有「跨核
/// push 恰落门后」一种，由后续排水点承接（四处排水点见 [`REAPQ`] 头注）；
/// 深 park 滞留面沿用 cap 256 既有契约，门不扩面。双检裁决单源
/// [`berry_reapface::reap_gate`]（host 钉板）：门读 0 短路；非零取锁后权威
/// 重读定真值（`Empty` = 他路已排空，零写）。
///
/// 锁序前提（雷册 §A154，全称见 [`reap_drain`] 头注）：本核在身 KERN_LOCK 而
/// REAPQ 位不在集时，弹出段将物理取 REAPQ——带着 KERN_LOCK 取是逆序，返回 0
/// （本拍不进锁窗，由下一个排水点承接）。REAPQ 位在集时按位退化、不触物理
/// 取放，不受这一条约束。
///
/// # Safety
/// IRQ 屏蔽；REAPQ 写点全在 IRQ 屏蔽退出路径；弹出侧持 REAPQ 锁串行。
unsafe fn reapq_pop_tail_capped(batch: &mut [*mut Task; REAP_DROP_BATCH], cap: usize) -> usize {
    // 每核一份：弹的恒是本核槽（核 k 排槽 k）。
    unsafe { reapq_pop_slot_capped(reapq_slot(hal::smp::cpu_id()), batch, cap) }
}

/// [`reapq_pop_tail_capped`] 的按槽形：弹出段对任意槽结构同构（REAPQ 全局
/// 锁串行，「核 k 排槽 k」是归属约定而非结构约束）。生产排水面只走本核槽
/// 形；本形只给 ktest 清场口 [`reapq_drain_slot_kt`] 用。
///
/// # Safety
/// 同 [`reapq_pop_tail_capped`]（IRQ 屏蔽；弹出侧持 REAPQ 锁串行）；调用方
/// 另须保证 `slot` 的归属核此刻不在排水（ktest 的对核未起，结构上成立）。
unsafe fn reapq_pop_slot_capped(slot: usize, batch: &mut [*mut Task; REAP_DROP_BATCH], cap: usize) -> usize {
    let cap = core::cmp::min(cap, batch.len());
    let gate = reapq_len_of(REAPQ_LEN[slot].v.load(Ordering::Relaxed));
    if gate == 0 {
        return 0; // 空门短路——免 REAPQ 锁对（真空无竞争面）。
    }
    let phys = !held_test(HELD_REAPQ); // 位感知退化（c-2c slice 2a）
    // 锁序前提（见头注）：在身 KL 而 REAPQ 位不在集 → 本拍不进 REAPQ 锁窗。
    if berry_reapface::reap_drain_kl_conflict(hal::kern_lock::kl_held(), !phys) {
        return 0;
    }
    if phys {
        reapq_acquire();
        held_mark(HELD_REAPQ, true);
    }
    // 权威重读（Acquire——与锁外 Relaxed 门读配对）：门读可为旧非零，锁窗内
    // （push/排水两写者全持锁）定真值。裁决只定「队里真有几条」，本次弹出
    // 条数再受 `cap` 夹（自队尾弹，留下的前段计数回写）。
    let auth = reapq_len_of(REAPQ_LEN[slot].v.load(Ordering::Acquire));
    let current_epoch = hal::smp::cpu_phase_epoch(slot);
    if auth != 0 && !reapq_epoch_compatible(slot, current_epoch) {
        if phys {
            held_mark(HELD_REAPQ, false);
            reapq_release();
        }
        return 0;
    }
    let mut n = auth;
    let mut k = 0;
    if let berry_reapface::ReapGate::Drain(avail) = berry_reapface::reap_gate(gate, auth) {
        let take = core::cmp::min(avail, cap);
        while k < take {
            n -= 1;
            batch[k] = REAPQ[slot][n];
            REAPQ[slot][n] = core::ptr::null_mut();
            k += 1;
        }
    }
    if k != 0 {
        // 占用数减 k 与累计排水加 k 是同一次读改写：加 reapq_drain_bump(k as u64)
        REAPQ_LEN[slot]
            .v
            .fetch_add(berry_balface::reapq_drain_bump(k as u64), Ordering::Relaxed);
        if reapq_len_of(REAPQ_LEN[slot].v.load(Ordering::Acquire)) == 0 {
            REAPQ_EPOCH[slot].store(0, Ordering::Release);
        }
    }
    if phys {
        held_mark(HELD_REAPQ, false);
        reapq_release();
    }
    k
}

// ---- 多核延杀（延杀刀，2026-12-05；决策笔记
// `.agents/notes/implemented/2026-12-05-多核延杀process_terminate够得着对核环上的线程.md`）----
//
// `process_terminate` / `process_exit` 的群杀（[`kill_all_tasks_by_pinned`]）
// 原先只摘调用者本核环上的线程；对核环上的 Ready/Running 线程够不着——
// 线程被唤醒迁核或铺核到对核之后，terminate 空手而归（-EAGAIN）或留活口
// （返回 0 而进程不死）。多核冒烟 PREFAULT 第 37 行的偶发红（
// `process_terminate rc=-11`）就是这一条。
//
// 做法（旧线 `wip/smp-terminate-deferred-kill` 2026-11-14 的设计，在现行
// 开发线上重放）——**标记，归属核消费**，不开第二退出面：
//
// - **标记**：群杀第三臂扫对核环（调用者是全谱类号，双 RQ 锁全程在手），
//   持该键的任务只打 [`Task::kill`]（首标律 `berry_reapface::DeferKill`），
//   出窗向对核发一发 `SGI_RESCHEDULE`。绝不跨核摘环、不钩子、不进 REAPQ：
//   对核的 Running 者在自己的栈上，Ready 者可能处在对核「放 RQ 锁 →
//   context_switch」的尾声里。
// - **消费（当前任务）**：对核环上带标的 Running 者在本核的三个点自己死——
//   系统调用返回边界（[`preempt_checkpoint`]）、tick（[`on_irq_tick`]，记账之后、
//   出选之前）、阻塞入口（[`block_current`] 入口的 SQ 窗内）。走标准自退链：退出钩子、HT_DRAINQ
//   移交、离场槽，全部同自愿退出。
// - **带标者不出选**：出选律 `berry_ringface::eligible` 加一位延杀位。带标的
//   Ready 者若照常出选，得先上核、白跑一个片才轮到自己的检查点——同核 N 枚
//   带标忙者 N 个片；不出选之后归属核下一拍就空下来（或落 idle 与 park 环
//   顶），闲窗一次收尽，群杀等待与带标人数无关。
// - **消费（闲者）**：本核环上带标的非 Running 者（Ready、被冻结的、被限
//   流的——出选过滤得到它们，等不到派发）由本核在闲窗就地收割：tick 每拍
//   一小批（零锁点处）、CPU0 idle 环顶与副核 park 醒窗排空。包络先于扫环打开、收口
//   之后才关（[`kill_env_enter`]——被收者从在环上到钩子记完账没有夹缝），
//   条目压**本核槽**。
// - **竞速**：被标者在消费之前自愿退出或故障死亡，[`switch_away_forever_with`]
//   单点消费标记（首因码归首次 terminate）。
//
// 不变式与依据：
// - 调用者是全谱类（SQ、双 RQ、REAPQ、KL 全程在手），入环方（thread_start
//   / process_start）是 SQ+双 RQ+KL 类：群杀与入环被 SQ 串行。所以标记窗
//   必持 SQ——**能调 [`block_current`] 的进程线程只走 0x37 与 0x2E 族；阻塞
//   入口的查标在 SQ 窗内**：取到 SQ 之后不可能再被标；带标者也不可能
//   睡进 SLEEPQ（入口检查点先死）。SLEEPQ 里没有带标者，闲者收割不扫
//   SLEEPQ。
// - 检查点开火律 `berry_reapface::ckpt_can_fire`：只在零锁点开火，再按位
//   把包络补到全谱（升序）。阻塞入口例外——那里带着类位，补包络由
//   [`kill_envelope_fill_all`] 分步做。
// - 片燃尽拍的禁切门之后被打断者不持锁（解蔽拷贝窗带段级禁切）；idle 与
//   park 环顶零锁。三处收割的前提因此成立：本核零结构锁、KL 不在身。
// - 唤醒迁核没有无归属窗（摘 SLEEPQ 与入环同一个 SQ 窗）；跨核偷取有无
//   归属窗（放远端锁 → 入本环再取本地），窗内的任务不在任何环上——由
//   [`STEAL_TRANSIT`] 发布，第三臂一并标记。
// - 残余窗（不在本刀闭合，REAPQ 头注已挂账）：被杀者刚被唤醒迁核、原核
//   还停在它的收尾指令里时，新核的排水可在原核存帧完成之前释放它。

/// 全系统在册的延杀待办数：首标成功加一、消费成功减一（[`mark_kill_request`]
/// / [`consume_kill_request`]）。两个用途——tick、idle、park 与系统调用
/// 返回边界的**免扫快门**（零 = 常态，热路径只付一次 Relaxed 读）；观测与
/// ktest（群杀收口后须回零——不回零 = 有带标者漏消费）。它是提示不是账本：
/// 标记的读改写与计数的加减是两步，标记者还没加、消费者已经减的那一瞬计数
/// 会回绕成极大值，再加回来即平——各核的门读到非零只是多扫一遍空环，终值
/// 恒准。
static KILL_PENDING: AtomicUsize = AtomicUsize::new(0);

/// 延杀踢的发送计数，按目的核分槽（[`REAPQ_KICKS`] 同款形）：写点 =
/// [`kill_kick`]，`send_sgi` 返回之后加一。只记发送、不记到达（GIC 合并
/// 同号 SGI）。读侧 = [`kill_kicks`]（探针与 ktest 的「踢走了」判据）。
static KILL_KICKS: [Counter; berry_balface::PERCPU_SLOTS] =
    [const { Counter::new() }; berry_balface::PERCPU_SLOTS];

/// 闲者收割计数，按收割核分槽：写点 = [`kill_one_flagged_on`]。读侧 =
/// [`kill_harvests`]。
static KILL_HARVESTS: [Counter; berry_balface::PERCPU_SLOTS] =
    [const { Counter::new() }; berry_balface::PERCPU_SLOTS];

/// 让出落空而回 park 的次数（让出臂定形的走证）：`yield_now_impl` 在副核出选落空、
/// 让出者回 Ready 的那一臂加一（[`yield_park_finalize`] 里）。观测面——ktest 的 TERMY 直调
/// 收尾时它加一；双核探针靴里副核恒有别的可出选者、出选不落空，探针判决行的 `yp=` 实测
/// 恒 0，只作证据。
static YIELD_PARK_ARMS: AtomicU64 = AtomicU64::new(0);

/// 当前任务检查点的消费计数，按消费点分槽（[`KillPoint`] 为下标）。读侧 =
/// [`kill_ckpt_counts`]。
static KILL_CKPTS: [Counter; 3] = [Counter::new(), Counter::new(), Counter::new()];

/// tick 检查点开火那一刻当前任务的时间片恰好已经燃尽的次数（写点 = tick 里的检查点，
/// 读侧 = [`kill_tick_at_expiry`]）。观测位：tick 里的自死排在记账之后、片燃尽支之前，
/// 不等片燃尽——探针的自标形 K3 先把自己的片续成四倍再自标，它的死若记在这里，就是
/// 自死被挪进了片燃尽支。
static KILL_TICK_AT_EXPIRY: Counter = Counter::new();

/// tick 每拍至多收割的闲者枚数（小批：钩子与 REAPQ 面不占长拍；忙核上的
/// 带标闲者至多几拍收尽，群杀方在内核里等进程退的上限因此有界）。
const KILL_TICK_BATCH: usize = 4;

/// 跨核偷取的无归属窗发布槽（每核一枚）。
static STEAL_TRANSIT: [AtomicPtr<Task>; berry_balface::PERCPU_SLOTS] =
    [const { AtomicPtr::new(core::ptr::null_mut()) }; berry_balface::PERCPU_SLOTS];
static STEAL_TRANSIT_EPOCH: [AtomicU64; berry_balface::PERCPU_SLOTS] =
    [const { AtomicU64::new(0) }; berry_balface::PERCPU_SLOTS];

/// CPU 生命周期代际 token 的统一律——迁核在途（[`STEAL_TRANSIT_EPOCH`]）、
/// REAPQ 槽（[`REAPQ_EPOCH`]）、owner ACK 的 transit 门三处同源。定义单源在
/// `berry_balface`（纯函数，host 钉板 `cpu_epoch_token_law_pinned`）：期望
/// token = phase epoch + 1（u64::MAX 取哨兵 u64::MAX）；token 0 = 无 reservation；
/// 非零且 ≠ 期望 = 来自旧生命周期，须拒绝。
use berry_balface::cpu_epoch_token_expected as epoch_token_expected;
use berry_balface::cpu_epoch_token_compatible as epoch_token_compatible;

/// 目标核处于 `phase` 且代际未漂移——放置 / 在途落地前的稳定门（RQ 锁窗内
/// 二次确认用；与 [`epoch_token_compatible`] 合用即「同一生命周期」全判）。
#[inline]
fn cpu_phase_epoch_is(cpu: usize, phase: hal::smp::CpuPhase, phase_epoch: u64) -> bool {
    hal::smp::cpu_phase(cpu) == phase && hal::smp::cpu_phase_epoch(cpu) == phase_epoch
}

/// 一个源核可同时被多个目标拉取，不能用单个布尔位表示。最后一枚完成后才可静止。
static TRANSIT_OUT: [Counter; berry_balface::PERCPU_SLOTS] =
    [const { Counter::new() }; berry_balface::PERCPU_SLOTS];

/// 在源 RQ 锁内、摘环之前预留；失败时不得改动被选任务或源环账本。
#[inline]
unsafe fn steal_transit_reserve(src: usize, dst: usize, task: *mut Task, phase_epoch: u64) -> bool {
    let token = epoch_token_expected(phase_epoch);
    if STEAL_TRANSIT_EPOCH[dst]
        .compare_exchange(0, token, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    if STEAL_TRANSIT[dst]
        .compare_exchange(core::ptr::null_mut(), task, Ordering::Release, Ordering::Acquire)
        .is_err()
    {
        let _ = STEAL_TRANSIT_EPOCH[dst].compare_exchange(token, 0, Ordering::AcqRel, Ordering::Acquire);
        return false;
    }
    TRANSIT_OUT[src].v.fetch_add(1, Ordering::Release);
    true
}

#[inline]
fn transit_accepts(dst: usize, task: *mut Task, epoch: u64) -> bool {
    cpu_phase_epoch_is(dst, hal::smp::CpuPhase::Online, epoch)
        && STEAL_TRANSIT_EPOCH[dst].load(Ordering::Acquire) == epoch_token_expected(epoch)
        && STEAL_TRANSIT[dst].load(Ordering::Acquire) == task
}

#[inline]
fn steal_transit_clear(src: usize, dst: usize, task: *mut Task) {
    let token = STEAL_TRANSIT_EPOCH[dst].load(Ordering::Acquire);
    if STEAL_TRANSIT[dst]
        .compare_exchange(task, core::ptr::null_mut(), Ordering::Release, Ordering::Acquire)
        .is_ok()
    {
        let _ = STEAL_TRANSIT_EPOCH[dst].compare_exchange(token, 0, Ordering::AcqRel, Ordering::Acquire);
        let old = TRANSIT_OUT[src].v.fetch_sub(1, Ordering::AcqRel);
        debug_assert!(old > 0, "transit: source count underflow");
    }
}

/// 目标锁已释放、任务仍归迁移槽。先回插源环才撤掉可供延杀扫描的指针。
/// home_cpu 只在目的核接收成功后改动，回滚无须重写。
unsafe fn rollback_transit(src: usize, dst: usize, victim: NonNull<Task>) {
    let phys = rq_lock_of(src);
    rq_of(src).link_back(victim);
    steal_transit_clear(src, dst, victim.as_ptr());
    rq_unlock_of(src, phys);
}

/// 据此断言带标者走的是哪条路。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillPoint {
    /// 系统调用返回边界（[`preempt_checkpoint`] 的零锁调用点）。
    Svc = 0,
    /// tick（[`on_irq_tick`]：记账之后、出选之前，不等片燃尽）。
    Tick = 1,
    /// 阻塞入口（[`block_current`] 入口）。
    Block = 2,
}

/// 给一枚任务打延杀标记。返真 = 首标成功（全局待办数由本函数加）；已标
/// 者不覆盖首因码、不重复计数。
///
/// # Safety
/// 调用方持该任务所在环的 RQ 锁（群杀面 = 全谱类号在手）；`t` 是环上节点
/// 或 STEAL_TRANSIT 槽里的在途任务，地址稳定。只触原子字。
unsafe fn mark_kill_request(t: *mut Task, code: i32) -> bool {
    // SAFETY: 契约如上；`kill` 是 Task 内的原子字。
    if unsafe { (*t).kill.mark(code) } {
        KILL_PENDING.fetch_add(1, Ordering::Relaxed);
        true
    } else {
        false
    }
}

/// 消费延杀标记，返首因码；未标返 `None`。`take` 是标记的唯一消费点，
/// 成功即把全局待办数减一。
///
/// # Safety
/// `t` 是当前任务，或本核刚在对核/本核 RQ 锁窗里摘下的独占节点。
unsafe fn consume_kill_request(t: *mut Task) -> Option<i32> {
    // SAFETY: 契约如上。
    let code = unsafe { (*t).kill.take() };
    if code.is_some() {
        KILL_PENDING.fetch_sub(1, Ordering::Relaxed);
    }
    code
}

/// 向对核发一发延杀踢（[`reapq_kick`] 同款写法）：对核深 park 时没有 tick、
/// 不会自己醒来收割，靠这一发回 park 环顶。栅：标记的读改写先于 SGIR 的
/// MMIO 写对外可见（硬件屏障论证，同 [`reapq_kick`] 头注）。
fn kill_kick(cpu: usize) {
    if !hal::smp::par_enabled()
        || cpu >= berry_balface::PERCPU_SLOTS
        || (reap_target_cpu_mask() & (1u32 << cpu)) == 0
    {
        return;
    }
    core::sync::atomic::fence(Ordering::Release);
    // SAFETY: 写 GICD_SGIR（EL1）；List 位图 = 目的核。
    unsafe {
        hal::gic::send_sgi(
            hal::gic::SGI_RESCHEDULE,
            hal::gic::SgiTarget::List(1u32 << cpu),
        )
    };
    KILL_KICKS[cpu].v.fetch_add(1, Ordering::Relaxed);
}

/// 群杀第三臂：对核环上持该键的任务只标记、不摘环，顺带看对核的偷取
/// 无归属窗（[`STEAL_TRANSIT`]）。返回 `(首枚的名, 在场待办数)`——这一臂
/// 扫到的持键者里首标成功的与已经带着标记的都算（它们同样在死）；一枚都
/// 没有返回 `None`。标记过就向对核发踢（对核 Running 者与闲者的醒源）。
///
/// 对核环上的 Running 者也在标记之列——它就是对核的当前任务，由对核的
/// 检查点消费；Ready 者由对核的闲窗收割或被派发后在检查点死。不区分，
/// 标记对两者都成立。
///
/// # Safety
/// 群杀面调用（全谱类号在手）：SQ、双 RQ 锁全程在身，对核的入环、出环、
/// 偷取、入睡、唤醒都不能与本窗交错。IRQ 屏蔽。
unsafe fn kill_mark_other_rings(me: usize, pinned: usize, code: i32) -> Option<(&'static [u8], usize)> {
    debug_assert!(
        sq_is_held(),
        "延杀标记窗须持 SQ（封「被标者带标记睡进 SLEEPQ」——阻塞入口都持 SQ）"
    );
    // SAFETY: 函数 Safety 契约（全谱锁窗在手、IRQ 屏蔽）；环走查在各自 RQ
    // 锁窗内，槽读见下方行注。
    unsafe {
        let mut first: Option<&'static [u8]> = None;
        let mut n = 0usize;
        // 终止不是放置：Draining 不再接新任务，但旧环和迁移槽仍由它持有。
        // 遍历与 kill_kick 相同的排水目标集，稀疏拓扑只访问实际在场的核。
        let mut targets = reap_target_cpu_mask() & rq_scan_mask();
        while targets != 0 {
            let cpu = targets.trailing_zeros() as usize;
            targets &= targets - 1;
            let phys = rq_lock_of(cpu);
            let mut kick = false;
            // 本核环归同步退出臂，但其他核可向本核推送排空任务；本核入站槽也须标记。
            let head = if cpu == me { None } else { rq_of(cpu).head() };
            if let Some(h) = head {
                let mut cur = h;
                loop {
                    let t = cur.as_ptr();
                    // 在场且待办：首标成功的，或先前一次群杀已经标过、此刻还带着
                    // 标记的（重复 terminate、调用方重试——它们同样在死，计数不
                    // 能把它们漏成「杀数不足活线程数」）。对核的当前者若刚消费
                    // 了标记还在退出途中，这里再标上的那一枚由它退出链的第二次
                    // 消费清掉，钩子只跑一次。
                    if (*t).pinned == pinned
                        && (mark_kill_request(t, code) || (*t).kill.is_pending())
                    {
                        if first.is_none() {
                            first = Some((*t).name);
                        }
                        n += 1;
                        kick = true;
                    }
                    // SAFETY: 环上节点必有 next（环形不变式）。
                    cur = (*t).rq_next.get().expect("ring node must have next");
                    if cur == h {
                        break;
                    }
                }
            }
            // 入站槽与目的环同锁走查；release 必须在读完任务名和原子标记后。
            let transit = STEAL_TRANSIT[cpu].load(Ordering::Acquire);
            if !transit.is_null()
                && (*transit).pinned == pinned
                && (mark_kill_request(transit, code) || (*transit).kill.is_pending())
            {
                if first.is_none() {
                    first = Some((*transit).name);
                }
                n += 1;
                kick = true;
            }
            rq_unlock_of(cpu, phys);
            if kick && cpu != me {
                kill_kick(cpu);
            }
        }
        first.map(|name| (name, n))
    }
}

/// 把当前任务的锁包络补到全谱（位感知：缺哪把取哪把），供延杀检查点在
/// 就地自退之前调用——此后 `exit_current_with` 的切换舞蹈按位收口，
/// 同一个全谱类号的 `-> !` 系统调用。
///
/// 两步：
/// 1. KL 在身而 REAPQ 位不在集（阻塞入口唯一可达的形态：0x2E 类体内）——
///    **KL 最内先放，REAPQ 按升序补，KL 再取**。带着 KL 取 REAPQ 逆七类
///    全序；先放 KL 的那一小段里本任务的内核对象状态已定型（它正要入睡，
///    睡得下去就死得下去）。
/// 2. 结构位升序补齐（SQ → RQ0 → RQ1 → REAPQ），KL 不在身再取。
///
/// 声明类 `svc_mask` 置全位：冻结位与限流位住在同一个字节里，退出钩子
/// 窗口断言按「结构位 ⊆ 声明类」执法；带冻结位的 Running 线程正是要在
/// 检查点死的那一类。垂死任务的声明类只是断言元数据，放宽无害。
///
/// # Safety
/// IRQ 屏蔽；CURRENT 有效（`cur`）；调用后直达换栈、不再回到本栈帧。
unsafe fn kill_envelope_fill_all(cur: *mut Task) {
    // SAFETY: 函数 Safety 契约（IRQ 屏蔽；`cur` 是 CURRENT）。
    unsafe {
        let mut held = (*cur).held_locks;
        let kl = hal::kern_lock::kl_held();
        if kl && held & HELD_REAPQ == 0 {
            klock_release_raw();
            reapq_acquire();
            held |= HELD_REAPQ;
            klock_acquire_raw();
        }
        if held & HELD_SQ == 0 {
            sq_acquire();
            held |= HELD_SQ;
        }
        // 已持有的锁保留，缺失环按升序补齐；0/1 的历史位仍随物理锁记账。
        let mut rqs = (*cur).rq_held;
        let mut pending = envelope_mask() & !rqs;
        while pending != 0 {
            let cpu = pending.trailing_zeros() as usize;
            pending &= pending - 1;
            rq_acquire(cpu);
            rqs |= 1u32 << cpu;
            if let Some(bit) = held_rq_bit(cpu) {
                held |= bit;
            }
        }
        (*cur).rq_held = rqs;
        if held & HELD_REAPQ == 0 {
            reapq_acquire();
            held |= HELD_REAPQ;
        }
        if !kl {
            klock_acquire_raw();
        }
        held |= HELD_TABLE;
        (*cur).held_locks = held;
        (*cur).svc_mask = 0xFF;
    }
}

/// 当前任务延杀检查点（不归）：消费标记、记消费点、补全谱包络、走标准
/// 自退链。调用方已判当前任务带标。
///
/// # Safety
/// [`KillPoint::Svc`] / [`KillPoint::Tick`]：零锁点（开火律
/// `berry_reapface::ckpt_can_fire`），禁切计数为零；IRQ 态不问——函数自己
/// 先钉屏蔽（打印窗出口的检查点在解蔽态到达，`kern_acquire` 有「解蔽态取
/// 锁」的调试断言；不归，不必恢复）。
/// [`KillPoint::Block`]：[`block_current`] 入口的 SQ 窗内（取到 SQ 之后、动
/// 队列状态之前）——此刻在身的只有 SQ 与调用方的类位结构锁、KL。不归。
unsafe fn kill_current_checkpoint(point: KillPoint) -> ! {
    let _daif = hal::irq_save();
    hal::disable_irq();
    // SAFETY: 函数 Safety 契约（IRQ 自此屏蔽）。
    unsafe {
        let cur = current_task();
        let code = consume_kill_request(cur).unwrap_or(0);
        KILL_CKPTS[point as usize].v.fetch_add(1, Ordering::Relaxed);
        kill_envelope_fill_all(cur);
        exit_current_with(code)
    }
}

/// 延杀检查点的免锁预判（[`preempt_checkpoint`] 与 [`block_current`] 入口
/// 共用）：全局快门为零直返（常态一次 Relaxed 读）；非零才读当前任务的
/// 标记。
#[inline]
fn kill_flagged_current() -> bool {
    if KILL_PENDING.load(Ordering::Relaxed) == 0 {
        return false;
    }
    // SAFETY: IRQ 屏蔽窗内读 CURRENT 与它的原子字；空指针短路。
    unsafe {
        let cur = current_task();
        !cur.is_null() && (*cur).kill.is_pending()
    }
}

/// 此刻是不是零锁点（开火律单源 `berry_reapface::ckpt_can_fire` 的取用形）：当前
/// 任务不持结构锁（`held_locks` 的位，外加 RQ 持有掩码——2 号起的环只记在
/// 掩码里）、KL 不在身、禁切计数为零。检查点开火与闲者收割共用这一个前提
/// （收割要取 SQ、在线环、KL——带着被打断者的锁取是自锁）。CURRENT 空恒假。
#[inline]
fn at_zero_lock_point() -> bool {
    // SAFETY: 只读 CURRENT 的字段与两个镜像；IRQ 屏蔽窗内。
    unsafe {
        let cur = current_task();
        !cur.is_null()
            && (*cur).rq_held == 0
            && berry_reapface::ckpt_can_fire(
                (*cur).held_locks,
                hal::kern_lock::kl_held(),
                preempt_count(),
            )
    }
}

/// [`preempt_checkpoint`] 的开火预判：带标且此刻是零锁点。
#[inline]
fn kill_ckpt_hit() -> bool {
    kill_flagged_current() && at_zero_lock_point()
}

/// 零锁语境的退出钩子包络（闲者收割用）：SQ → 持有任务的环升序（含 Draining，
/// [`envelope_mask`]）→ KL，RQ 持有记在 [`Task::rq_held`]（0 / 1 号另记
/// `held_locks` 位）；CURRENT 为空（副核 park 环顶、ktest）记 [`NULL_HELD`]。
/// 包络内钩子的内层窗（`wake_matching` 取 SQ、唤醒入环取 RQ、Drop 链要
/// KL 在身）全部按位退化——与全谱类系统调用里的钩子同一个执行形态。
/// 不取 REAPQ：钩子不碰它，条目随后由 [`reapq_push_local`] 物理压本核槽。
///
/// 包络**先于扫环打开、收口之后才关**：扫环、摘环、退出钩子在同一副锁里
/// ——被收者从「在环上」到「钩子记完账（活线程数已减）」没有夹缝。同时刻
/// 另一核上的群杀（同样要 SQ 加在线环）要么在摘环之前看到它在环上、要么在
/// 记完账之后看到它已退；没有「不在任何环上、又还计在活线程数里」的中间态
/// ——那个中间态会让群杀少数一枚，误报 -EBUSY。群杀两臂同理由全谱类号
/// 全程兜住。
///
/// # Safety
/// IRQ 屏蔽；本核零结构锁、KL 不在身；配对 [`kill_env_exit`]，两函数之间
/// 线性无早退。
unsafe fn kill_env_enter() {
    // SAFETY: 函数 Safety 契约（IRQ 屏蔽、本核零结构锁、KL 不在身）。
    unsafe {
        sq_acquire();
        held_mark(HELD_SQ, true);
        let mut pending = envelope_mask();
        while pending != 0 {
            let cpu = pending.trailing_zeros() as usize;
            pending &= pending - 1;
            rq_acquire(cpu);
            rq_held_mark(cpu, true);
            if let Some(bit) = held_rq_bit(cpu) {
                held_mark(bit, true);
            }
        }
        klock_acquire_raw();
        held_mark(HELD_TABLE, true);
    }
}

/// [`kill_env_enter`] 的配对放锁（内 → 外；先清位后放锁，位与锁恒同窗）。
///
/// # Safety
/// 同 [`kill_env_enter`]，且包络在身。
unsafe fn kill_env_exit() {
    // SAFETY: 函数 Safety 契约（包络在身，取放逐把配对）。
    unsafe {
        held_mark(HELD_TABLE, false);
        klock_release_raw();
        // RQ：掩码位降序全放；0 / 1 号的 `held_locks` 位随后无条件清（入口恒置）。
        let rqs = rq_held_get();
        for cpu in (0..berry_balface::PERCPU_SLOTS).rev() {
            if rqs & (1u32 << cpu) != 0 {
                rq_held_mark(cpu, false);
                rq_release(cpu);
            }
        }
        held_mark(HELD_RQ1, false);
        held_mark(HELD_RQ0, false);
        held_mark(HELD_SQ, false);
        sq_release();
    }
}

/// 本核闲窗收割一枚带标的闲者：在环 `cpu` 上找「不是当前任务、不是
/// Running、带延杀标记」的第一枚，摘环、收口。返真 = 本枚已收，调用方
/// 下一次再调（tick 每拍至多一小批；idle 与 park 环顶排空）。
///
/// 判据的两半：本核环上的 Running 者只可能是本核当前任务（留环不变式）
/// ——它的栈在用，由它自己在检查点死；其余带标者的栈必然不活跃。**不问
/// 出选资格**：被冻结的、被限流的带标者出选过滤得到，等不到派发，只有
/// 这里够得着（terminate 被监督链用来杀冻结进程）。
///
/// 带标者不出选（出选律 `berry_ringface::eligible` 的延杀位）：留环的带标者
/// 不会被派发上核，只会在这里被收——归属核每拍收一小批，空下来时在 idle 与
/// park 环顶一次收尽。
///
/// # Safety
/// IRQ 屏蔽；本核零结构锁、KL 不在身；`cpu` 是本核（生产）或 ktest 手搭
/// 的对核环（单核、无人使用）。零锁是硬前提——包络升序取 SQ、双 RQ、KL，
/// 带着别的锁取是逆序。
/// 环 `cpu` 上第一枚可收的带标者——[`kill_one_flagged_on`] 的判据（判据的两半见
/// 该函数头注）：不是当前任务、不是 Running（CURRENT 为空时例外，见下）、带延杀标记。
///
/// CURRENT 为空（副核 park 环、ktest）时本环上没有任务在执行，留环的 Running 是
/// 陈旧态（离核时没回 Ready的旧形），照收——这是让出臂定形的兜底，不是它的替代。
///
/// # Safety
/// IRQ 屏蔽；持环 `cpu` 的 RQ 锁（物理持有，或收割包络里按持有位退化）。
unsafe fn find_flagged_idle(cpu: usize) -> Option<NonNull<Task>> {
    // SAFETY: 函数 Safety 契约。
    unsafe {
        let cur_task = current_task();
        let stale_running_ok = cur_task.is_null();
        let h = rq_of(cpu).head()?;
        let mut p = h;
        loop {
            let t = p.as_ptr();
            if t != cur_task
                && ((*t).state != TaskState::Running || stale_running_ok)
                && (*t).kill.is_pending()
            {
                return Some(p);
            }
            // SAFETY: 环上节点必有 next（环形不变式）。
            p = (*t).rq_next.get().expect("ring node must have next");
            if p == h {
                return None;
            }
        }
    }
}

unsafe fn kill_one_flagged_on(cpu: usize) -> bool {
    // SAFETY: 函数 Safety 契约。
    unsafe {
        // 预检：只取本环一把锁扫一遍——没有可收的就不开四把锁的包络。全局快门非零
        // 的每一拍与 idle、park 环顶都会调到这里，而带标者多半在对核环上，本环常
        // 空。预检之后才落上的标记由踢或下一拍再来；包络里重扫一遍才算数。
        let phys = rq_lock_of(cpu);
        let hit = find_flagged_idle(cpu);
        rq_unlock_of(cpu, phys);
        if hit.is_none() {
            return false;
        }
        kill_env_enter();
        let Some(node) = find_flagged_idle(cpu) else {
            kill_env_exit();
            return false;
        };
        let t = node.as_ptr();
        let pinned = (*t).pinned;
        let tk = (*t).thread_key;
        // M4：摘环同经 class 赋值面（群杀本环臂同形：unlink + 置 Exited）；环
        // `cpu` 的锁物理持有在包络里，摘环的内层窗按持有位退化。
        let cls = class_of_task(&*t);
        cls.dequeue_on(&mut *t, rq_of(cpu));
        // 与群杀两臂同一套收口：代放睡眠钉 → 退出钩子 → 关包络 → 压本核 REAPQ
        // 槽。钩子的内层窗按位退化；压队最后、压队之后不再触 `t`。
        let code = consume_kill_request(t).unwrap_or(0);
        release_sleep_pins_of(t);
        if let Some(hook) = EXIT_HOOK {
            hook(pinned, tk, code);
        }
        kill_env_exit();
        reapq_push_local(t);
        KILL_HARVESTS[cpu.min(berry_balface::PERCPU_SLOTS - 1)]
            .v
            .fetch_add(1, Ordering::Relaxed);
        true
    }
}

/// [`kill_one_flagged_on`] 的本核形（三处闲窗的生产调用点）。
///
/// # Safety
/// 同 [`kill_one_flagged_on`]（`cpu` = 本核）。
unsafe fn kill_one_flagged_local() -> bool {
    // SAFETY: 函数 Safety 契约（本核环）。
    unsafe { kill_one_flagged_on(hal::smp::cpu_id()) }
}

/// 全系统在册的延杀待办数（观测与 ktest）。
pub fn kill_pending_total() -> usize {
    KILL_PENDING.load(Ordering::Relaxed)
}

/// 延杀踢的发送计数（按目的核；见 [`KILL_KICKS`]）。
pub fn kill_kicks(cpu: usize) -> usize {
    KILL_KICKS[cpu.min(berry_balface::PERCPU_SLOTS - 1)]
        .v
        .load(Ordering::Relaxed) as usize
}

/// 让出落空而回 park 的累计次数（见 [`YIELD_PARK_ARMS`]）。
pub fn yield_park_arms() -> u64 {
    YIELD_PARK_ARMS.load(Ordering::Relaxed)
}

/// 闲者收割计数（按收割核；见 [`KILL_HARVESTS`]）。
pub fn kill_harvests(cpu: usize) -> usize {
    KILL_HARVESTS[cpu.min(berry_balface::PERCPU_SLOTS - 1)]
        .v
        .load(Ordering::Relaxed) as usize
}

/// 当前任务检查点的消费计数：`(系统调用返回边界, tick, 阻塞入口)`。
pub fn kill_ckpt_counts() -> (usize, usize, usize) {
    (
        KILL_CKPTS[0].v.load(Ordering::Relaxed) as usize,
        KILL_CKPTS[1].v.load(Ordering::Relaxed) as usize,
        KILL_CKPTS[2].v.load(Ordering::Relaxed) as usize,
    )
}

/// tick 检查点开火时片恰好已燃尽的次数（见 [`KILL_TICK_AT_EXPIRY`]；探针判据用）。
pub fn kill_tick_at_expiry() -> u64 {
    KILL_TICK_AT_EXPIRY.v.load(Ordering::Relaxed)
}

/// 延杀观测位清零（ktest 与探针起点取基线用；生产不调）。只在全域槽都
/// 没有在册待办时可用——带标者在场时清计数不丢标记，只是读数失真。
pub fn kill_stats_reset_kt() {
    for k in &KILL_KICKS {
        k.v.store(0, Ordering::Relaxed);
    }
    for h in &KILL_HARVESTS {
        h.v.store(0, Ordering::Relaxed);
    }
    for c in &KILL_CKPTS {
        c.v.store(0, Ordering::Relaxed);
    }
    KILL_TICK_AT_EXPIRY.v.store(0, Ordering::Relaxed);
}

/// ktest 口：本核此刻的结构锁持有位快照——CURRENT 非空取它的 `held_locks`
/// 结构位，CURRENT 为空取 [`NULL_HELD`] 本核槽。钉「收割包络取放配平」：
/// 收割前后读数须相等（CURRENT 空窗恒零）。
pub fn held_bits_kt() -> u8 {
    // SAFETY: 只读 CURRENT 与持有位；IRQ 屏蔽窗内（ktest/boot 屏蔽态）。
    unsafe {
        let cur = current_task();
        if cur.is_null() {
            NULL_HELD[hal::smp::cpu_id() as usize].v.load(Ordering::Relaxed) as u8
        } else {
            (*cur).held_locks & berry_reapface::STRUCT_LOCKS
        }
    }
}

/// ktest 口：把一枚手搭盒摘出环 `cpu`（[`rq_link_kt`] 的配对清理；账本出账
/// 同经结构原语层）。
///
/// # Safety
/// IRQ 屏蔽；`t` 此刻在环 `cpu` 上；摘后由测试收回盒。
pub unsafe fn rq_unlink_kt_at(cpu: usize, t: *mut Task) {
    // SAFETY: 契约如上。
    unsafe {
        let phys = rq_lock_of(cpu);
        rq_of(cpu).unlink(NonNull::new_unchecked(t));
        rq_unlock_of(cpu, phys);
    }
}

/// ktest 口：出选资格（[`crate::class::eligible`] 的按指针形）——钉延杀位在
/// 出选律里的 sched 侧投影：带标者不出选，标记消费之后复原。
pub fn eligible_kt(my_cur: *mut Task, t: *const Task) -> bool {
    crate::class::eligible(my_cur, t)
}

/// ktest 与探针口：全域槽的偷取无归属窗槽是否都空。生产里槽只在
/// [`try_steal_one`] 的两段锁窗之间非零——探针收尾查一次，钉「窗关必清」。
pub fn steal_transit_empty_kt() -> bool {
    (0..berry_balface::PERCPU_SLOTS).all(|cpu| !steal_transit_pending_kt(cpu))
}

#[inline]
pub fn steal_transit_pending_kt(cpu: usize) -> bool {
    cpu < berry_balface::PERCPU_SLOTS
        && (STEAL_TRANSIT_EPOCH[cpu].load(Ordering::Acquire) != 0
            || !STEAL_TRANSIT[cpu].load(Ordering::Acquire).is_null()
            || TRANSIT_OUT[cpu].v.load(Ordering::Acquire) != 0)
}

/// 注入真实锁窗之间的瞬时状态，随后执行与 park 路径相同的排空实现。
/// # Safety
/// 单核 boot 屏蔽窗、无结构锁，1 的队列只含给定可迁移盒，31 已在排空；
/// 串行独占所有队列，调用方最终按 home_cpu 摘回测试盒。
pub unsafe fn migration_windows_kt(task: NonNull<Task>) {
    assert!(!hal::smp::par_enabled() && hal::smp::cpu_id() == 0);
    assert_eq!(rq_held_get(), 0);
    assert!(steal_transit_empty_kt());
    assert_eq!(hal::smp::cpu_phase(31), hal::smp::CpuPhase::Draining);
    let epoch = hal::smp::cpu_phase_epoch(31);
    // 模拟已预留但指针尚未公布；即使 token 与代际相容，也不代表空槽。
    STEAL_TRANSIT_EPOCH[31].store(epoch_token_expected(epoch), Ordering::Release);
    assert_eq!(cpu_owner_ack(31).block_code, CpuDrainBlock::TransitPending.code());
    assert!(!mark_cpu_quiesced(31));
    STEAL_TRANSIT_EPOCH[31].store(0, Ordering::Release);

    // 真正进入偷取扫描后才发现目的核被占用。原始 RQ 锁、位置和失配账均须保留正确。
    STEAL_TRANSIT_EPOCH[0].store(epoch_token_expected(hal::smp::cpu_phase_epoch(0)), Ordering::Release);
    assert!(try_steal_one_from(1, false).is_none());
    assert_eq!(rq_held_get(), 0);
    assert_eq!(peer_load(1), (1, true));
    STEAL_TRANSIT_EPOCH[0].store(0, Ordering::Release);
    assert!(begin_cpu_offline(1));
    let phys = rq_lock_of(1);
    assert!(phys && rq_of(1).head() == Some(task));
    assert!(steal_transit_reserve(1, 0, task.as_ptr(), hal::smp::cpu_phase_epoch(0)));
    rq_of(1).unlink(task);
    rq_unlock_of(1, phys);
    assert_eq!(cpu_owner_ack(1).block_code, CpuDrainBlock::TransitPending.code());
    assert!(!mark_cpu_quiesced(1));
    let p = task.as_ptr();
    let key = p as usize;
    let pinned = core::mem::replace(&mut (*p).pinned, key);
    kill_env_enter();
    let mut occurrences = 0;
    for_each_inflight_task(|t| { if t.pinned == key { occurrences += 1; } });
    assert_eq!(occurrences, 1);
    assert_eq!(kill_mark_other_rings(0, key, 19).map(|(_, n)| n), Some(1));
    kill_env_exit();
    assert_eq!(consume_kill_request(p), Some(19));
    (*p).pinned = pinned;
    rollback_transit(1, 0, task);
    assert_eq!(peer_load(1), (1, true));
    assert_eq!(task.as_ref().home_cpu, 1);
    assert!(steal_transit_empty_kt());
}

/// ktest/探针口：从 `src_cpu` 偷一个任务**到本核并立即派发**（`for_run=true`，与 AP 空闲环
/// `park_recheck → try_steal_one` 同路径）——钉"偷取 = 最终落位核 boost 登记"（切片 14 续）。
/// 返回偷到的任务指针（0 = 没偷到：源空/本核非 Online/par 关/保留核）。生产不调。
///
/// # Safety
/// 本核 Online 且 par 开；调用方在 IRQ 屏蔽窗；偷到的任务随本次 pick 派发。
pub unsafe fn try_steal_for_run_kt(src_cpu: usize) -> usize {
    match unsafe { try_steal_one_from(src_cpu, true) } {
        Some(p) => p as usize,
        None => 0,
    }
}

/// # Safety
/// 单核 boot 屏蔽窗，测试独占处于排空阶段的源队列，不得在生产使用。
pub unsafe fn drain_ready_tasks_kt(cpu: usize, budget: usize) -> CpuDrainMoveResult {
    assert!(!hal::smp::par_enabled() && hal::smp::cpu_id() == 0);
    assert_eq!(hal::smp::cpu_phase(cpu), hal::smp::CpuPhase::Draining);
    drain_ready_owned(cpu, budget)
}

#[inline]
pub fn steal_transit_token_kt(cpu: usize) -> u64 {
    if cpu >= berry_balface::PERCPU_SLOTS {
        return 0;
    }
    STEAL_TRANSIT_EPOCH[cpu].load(Ordering::Acquire)
}

/// ktest 口：直接写对核的偷取无归属窗槽（[`STEAL_TRANSIT`]；空指针 = 清）。
/// 钉群杀第三臂的「窗内那一枚也标记」：生产里窗只存在对核的两段锁窗之间，
/// 单核 ktest 造不出来，由测试手搭。
///
/// # Safety
/// IRQ 屏蔽；`t` 非空时是独占的任务盒指针（不在任何环上），测试在清槽之前
/// 不动它；只许写本核以外的槽号（本核槽的写点在 [`try_steal_one`]）。
pub unsafe fn steal_transit_set_kt(cpu: usize, t: *mut Task) {
    debug_assert_ne!(cpu, hal::smp::cpu_id(), "ktest 只手搭对核的无归属窗槽");
    if cpu >= berry_balface::PERCPU_SLOTS { return; }
    if t.is_null() {
        STEAL_TRANSIT[cpu].store(core::ptr::null_mut(), Ordering::Release);
        STEAL_TRANSIT_EPOCH[cpu].store(0, Ordering::Release);
    } else {
        let epoch = hal::smp::cpu_phase_epoch(cpu);
        STEAL_TRANSIT_EPOCH[cpu].store(epoch_token_expected(epoch), Ordering::Release);
        STEAL_TRANSIT[cpu].store(t, Ordering::Release);
    }
}

/// ktest 口：直接给一枚手搭盒打延杀标记（生产写点是群杀第三臂）。
///
/// # Safety
/// IRQ 屏蔽；`t` 是独占的任务盒指针；标记之后由测试决定谁消费（
/// [`kill_harvest_kt`] 或 [`kill_take_kt`]）。计数律同生产面。
pub unsafe fn kill_mark_kt(t: *mut Task, code: i32) -> bool {
    // SAFETY: 契约如上。
    unsafe { mark_kill_request(t, code) }
}

/// ktest 口：直接消费一枚盒上的标记（不经退出链），返首因码。
///
/// # Safety
/// IRQ 屏蔽；`t` 是独占的任务盒指针，此后测试不再依赖它的标记。
pub unsafe fn kill_take_kt(t: *mut Task) -> Option<i32> {
    // SAFETY: 契约如上。
    unsafe { consume_kill_request(t) }
}

/// ktest 与探针口：在环 `cpu` 上收割一枚（[`kill_one_flagged_on`] 的按核
/// 形——单核 ktest 手搭对核环、`-smp 2` 探针量副核自己的收割都用它）。
///
/// # Safety
/// 同 [`kill_one_flagged_on`]。
pub unsafe fn kill_harvest_kt(cpu: usize) -> bool {
    // SAFETY: 契约如上。
    unsafe { kill_one_flagged_on(cpu) }
}

/// ktest 口：群杀第三臂的按核形——对 `me` 以外的环上持 `pinned` 键的任务
/// 只标记，返回首标数。单核（参与门关）下不发踢——踢的生产口在
/// [`kill_kick`]，由 [`kill_kick_kt`] 单独钉。
///
/// # Safety
/// IRQ 屏蔽；持 SQ（生产面 = 全谱类号在手；ktest 直接调时 SQ 无人竞争）；
/// `pinned != 0`。
pub unsafe fn kill_mark_ring_kt(me: usize, pinned: usize, code: i32) -> usize {
    // SAFETY: 契约如上。
    unsafe { kill_mark_other_rings(me, pinned, code) }.map_or(0, |(_, n)| n)
}

/// ktest 与探针口：向 `cpu` 发一发延杀踢（生产口同函数；参与门关时零动作）。
pub fn kill_kick_kt(cpu: usize) {
    kill_kick(cpu);
}

/// ktest 与探针口：把一枚手搭盒挂到环 `cpu` 上（按 class 赋值面入环，家核
/// 写成 `cpu`——环上任务的 `home_cpu` 恒等于环号）。不发踢、不出选。
///
/// # Safety
/// IRQ 屏蔽；`t` 是独占的任务盒指针（不在任何环或队列上）；挂到对核环
/// （参与态）只许给出选过滤得到的盒——无表内核任务不跨核运行是放置律④，
/// 这里是测试在受控地破例（ktest 的对核环无人使用；探针的盒带冻结位、
/// 永不出选，只等收割）。
pub unsafe fn rq_link_kt(cpu: usize, t: *mut Task) {
    // SAFETY: 契约如上。
    unsafe {
        (*t).home_cpu = cpu as u8;
        let phys = rq_lock_of(cpu);
        class_of_task(&*t).enqueue_on(&mut *t, rq_of(cpu));
        rq_unlock_of(cpu, phys);
    }
}

/// 探针口（`opt/berry/term` 的内核任务自标三形）：当前任务给自己打延杀
/// 标记——下一个调度点它必须死。生产写点在对核，这里让一枚任务在自己的
/// 栈上造出「在 EL0 被对核标上」的同一状态，逐点钉三个消费点。
///
/// # Safety
/// 任务语境、IRQ 可解蔽（本函数自取本核 RQ 锁窗）；调用后不要再依赖
/// 当前任务继续运行。
pub unsafe fn kill_flag_self_kt(code: i32) -> bool {
    // SAFETY: 本核 RQ 锁窗（生产写点的锁合同：持目标所在环的锁）；当前
    // 任务就是目标。
    unsafe {
        let phys = rq_lock();
        let first = mark_kill_request(current_task(), code);
        rq_unlock(phys);
        first
    }
}

/// C-4b `process_terminate` / T-1 `process_exit`：按钉住键（Process ObjRef
/// 地址）杀**全部非当前**任务（terminate 的目标进程全部线程；process_exit
/// 的兄弟线程——调用者随后经 `switch_away_forever_with` 自退）。逐个走与
/// [`switch_away_forever_with`] 同一套收口（**不开第二退出面**）——区别仅在
/// 目标不是 CURRENT：无切换位，收尾是 REAPQ 而非 `context_switch`。返回
/// `(首杀任务名, 杀数加标记数)`（观测打印用；延杀刀起对核环上只标记的
/// 也计入——调用方拿它对活线程数）；`None` = SLEEPQ、调用者所在核的环、
/// 对核环（含对核的偷取无归属窗）三处都没有持该键的非当前任务——未
/// start 的进程。已 start 的活线程必在三处之一（全谱锁窗内的快照），
/// 由调用方按 started 位分诊。**每任务走一次钩子**：末任务钩子完成
/// Process 收口（mark_exited + 码 + TERMINATED + HT_DRAINQ 移交——drain/
/// release 由 REAP 排水点异步收口，P2-2）——terminate 不再做 started 路径的
/// Process 侧收口（防 drain 双跑/refs 打穿）。对核环上的被标者由对核消费，
/// 它们的钩子在对核跑（延杀刀；见「多核延杀」段注）。
///
/// **外层重扫循环（T-1）**：钩子内 `wake_matching(TERMINATED)` 会摘 SLEEPQ
/// 匹配者入环（join 等待者被唤醒），不得持游标跨轮——每轮从 SLEEPQ 头 /
/// RQ 头全新扫描，杀一个再重扫，直到两队列均无匹配者。n≤任务总数，O(n²)
/// 无碍（terminate/process_exit 一次性路径）。
///
/// **摘队先于退出钩子**（与 `switch_away_forever_with` 的钩子→dequeue 序相反，
/// 有意为之）：钩子内 `wake_matching(TERMINATED)` 会摘 SLEEPQ 匹配者入环——
/// 病理形态下目标自己就在等它自己的 Process（父把子 process handle 经
/// bootstrap 递入、子 wait TERMINATED），钩子先跑会把目标从 SLEEPQ 摘走入环，
/// 随后的本函数摘队即撞「`SleepQueue::unlink` 不幂等」扬队坑。先摘队 = 目标
/// 已离场，钩子的唤醒面无论如何碰不到它。
///
/// **睡眠钉由群杀方代放**：睡眠（或已唤醒未续行）的任务带着跨睡眠 retain
/// ——登记面五个半号：wait_one（0x04）、wait_many（0x05）、pager 供给面
///（`pager_supply_pages` 0x21、`pager_supply_mapped` 0x23、
/// `pager_supply_mapped_table` 0x24；供给者泊在 EL0 pager 键上）与
/// `process_terminate` 等进程退（0x3B，钉目标进程）——被杀后
/// 永不续行，原定醒来出口的放钉不会发生。钉数组在该任务内核栈上，地址与
/// 个数登记在 [`Task::sleep_pins`]；两臂都在结构锁窗闭窗之后、退出钩子之前
/// 经 [`release_sleep_pins_of`] 代放（钩子由 kernel 侧注册，放钉走
/// `release_with_note`——通道端点的 DEAD 终局在群杀面同样落定；pager 供给
/// 面的钉是 VMO，在类型门零成本返）。此前这里按安全向整枚泄漏：对象永活、
/// 无 UAF，但被杀进程的每一对专属通道两端都到不了终局，两页队列预储块随之
/// 永久滞留（GUI 回收路每轮净漏两页的根因，2026-11-24）。
///
/// # Safety
/// IRQ 屏蔽窗内调用（syscall 主体天然满足）；零阻塞零让出（指针手术 + 钩子
/// + REAPQ 压队——「handler 不得忙等跨任务」铁则不破）。两臂结构锁窗（① SQ
/// / ② RQ）均**闭窗先于退出钩子/REAPQ 面**（c-2b：EXIT_HOOK 可
/// wake_matching 再入同锁 = 自锁面——② 臂 slice 1 / ① 臂 slice 4 立法）。
/// runqueue 扫描**跳过
/// CURRENT**（运行任务在环上且 pinned 匹配——process_exit 杀兄弟会命中自己：
/// 杀 CURRENT = 在自家栈上把自己塞进 REAPQ 后继续跑；terminate 语义下
/// CURRENT=调用者恒不匹配目标键，跳过是双保险）。SLEEPQ 无跳过面（CURRENT
/// 是 Running 恒不在 SLEEPQ）。
pub unsafe fn kill_all_tasks_by_pinned(
    pinned: usize,
    code: i32,
) -> Option<(&'static [u8], usize)> {
    if pinned == 0 {
        return None; // 内核任务/boot 裸表进程无钉住键——无任务面可杀
    }
    let mut first: Option<&'static [u8]> = None;
    let mut count: usize = 0;
    unsafe {
        loop {
            // ① SLEEPQ 扫描（Blocked：wait_one/wait_many/纯 sleep 的目标）。SQ 窗
            // （c-2b slice 4 自锁面第二形）：扫描+摘队+PI 重推发射同窗（发射点
            // 契约 = 五处一律窗内，钩子体 recompute_locked 不自取 SQ——F-L2
            // 不可重入）；**闭窗先于退出钩子/REAPQ 面**（EXIT_HOOK 可
            // wake_matching 再入 SQ = 同核自锁面——② RQ 臂 slice 1「先放锁
            // 再进钩子」同款立法）。
            let mut hit: Option<core::ptr::NonNull<Task>> = None;
            let sq_phys = sq_lock();
            let mut cur = sleepq().head.get();
            while let Some(c) = cur {
                let t = c.as_ptr();
                cur = (*t).sleep_next.get(); // 先存 next 再摘（unlink 清链接字段）
                if (*t).pinned == pinned {
                    hit = Some(c);
                    break;
                }
            }
            if let Some(c) = hit {
                let t = c.as_ptr();
                let tk = (*t).thread_key;
                sleepq().unlink(c); // 在队才摘（刚扫到——契约满足）
                (*t).state = TaskState::Exited;
                note_sleepq_changed(); // 睡眠者集合定型 → PI 全图重推（donor 边随离队消失）
                sq_unlock(sq_phys); // 窗闭先于钩子（EXIT_HOOK 内 wake_matching 再入 SQ）
                assert_exit_hook_windows_closed();
                // 代放睡眠钉（函数头注）：目标已离场，它登记在内核栈上的
                // 跨睡眠 retain 由这里放——先于退出钩子，钩子内的 Process 收口
                // 看到的是本任务自己的引用已全放。
                release_sleep_pins_of(t);
                // 延杀刀：防御性消费——带标者按不变式到不了 SLEEPQ（标记窗持
                // SQ、阻塞入口先死），这里只保证万一到了也不留全局待办数；
                // 首因码仍归首次 terminate。
                let code = consume_kill_request(t).unwrap_or(code);
                if let Some(hook) = EXIT_HOOK {
                    hook(pinned, tk, code); // 同一套收口（线程簿记 + 末任务 Process 收口）
                }
                // 被杀者自 SLEEPQ 摘下后不在任何栈上执行——直接压 REAPQ 即
                // 安全（自退任务此刻仍在自家栈上，走离场槽）。
                // 先读名：条目按被杀者的家核入槽（见 REAPQ 头注），溢出支对
                // 落本核槽的非 current 条目同步释放——压队之后不得再触 `t`。
                let tname = (*t).name;
                reapq_push(t);
                if first.is_none() {
                    first = Some(tname);
                }
                count += 1;
                continue; // 重扫（钩子唤醒可能已搬动两队列）
            }
            sq_unlock(sq_phys); // SLEEPQ 无匹配者——窗闭（② RQ 臂自持窗）
            // ② runqueue 环扫描（Ready；跳过 CURRENT——见 # Safety 注）。
            // RQ 窗（c-2b）：环走查读 + dequeue 同窗；命中后先放锁再进钩子/
            // REAPQ 面（EXIT_HOOK 可 wake_matching 入队 = 同核环同锁重入死锁
            // 面，绝不入窗）。
            let cur_task = current_task();
            let phys = rq_lock();
            let mut hit: Option<core::ptr::NonNull<Task>> = None;
            if let Some(h) = rq().head() {
                let mut cur = h;
                loop {
                    let p = cur.as_ptr();
                    if p != cur_task && (*p).pinned == pinned {
                        hit = Some(cur);
                        break;
                    }
                    // SAFETY: 环上节点必有 next（环形不变式）。
                    cur = (*p).rq_next.get().expect("ring node must have next");
                    if cur == h {
                        break;
                    }
                }
            }
            if let Some(c) = hit {
                let t = c.as_ptr();
                let tk = (*t).thread_key;
                // M4：按 pinned 杀出队同经 class 赋值面（per-task 分派）。
                let cls = class_of_task(&*t);
                cls.dequeue_on(&mut *t, rq()); // unlink（幂等）+ 置 Exited
                rq_unlock(phys);
                assert_exit_hook_windows_closed();
                // 已唤醒未续行的目标可能仍带着睡眠钉（醒来重验未命中、将再睡）
                // ——同 SLEEPQ 臂代放。
                release_sleep_pins_of(t);
                // 延杀刀：本环上也可能有带标者——先前一次群杀在对核环上标了
                // 它、它随后被偷到本环；本核臂当场摘杀，标记在此消费（首因码
                // 归首次 terminate，本次的码让位）。
                let code = consume_kill_request(t).unwrap_or(code);
                if let Some(hook) = EXIT_HOOK {
                    hook(pinned, tk, code);
                }
                // 先读名：条目按被杀者的家核入槽（见 REAPQ 头注），溢出支对
                // 落本核槽的非 current 条目同步释放——压队之后不得再触 `t`。
                let tname = (*t).name;
                reapq_push(t);
                if first.is_none() {
                    first = Some(tname);
                }
                count += 1;
                continue;
            }
            rq_unlock(phys);
            // ③ 对核环（延杀刀；仅参与态）：持该键的任务**只标记、不摘环**
            // ——对核的 Running 者在自己的栈上，由对核的检查点与闲窗消费
            // （见「多核延杀」段注）。本环与 SLEEPQ 都扫空才走到这里，所以
            // 每一枚活线程恰好落在三处之一：SLEEPQ、本环、对核环（含对核
            // 的偷取无归属窗）。首标数计入 `count`——调用方拿它对活线程数。
            if hal::smp::par_enabled() {
                let me = hal::smp::cpu_id();
                if let Some((name, n)) = kill_mark_other_rings(me, pinned, code) {
                    if first.is_none() {
                        first = Some(name);
                    }
                    count += n;
                }
            }
            break; // 三处均无可杀可标者——收工
        }
    }
    first.map(|name| (name, count))
}

/// switches 金丝雀只读访问（watchdog / 遥测读；A12 原子化后锁外读合法）。
/// 04 号审计机会三（2026-11-17）分槽起 = 各槽 Relaxed load 求和快照（全 `PERCPU_SLOTS` 槽；
/// telemetry::total 自 2026-12-10 起也是全环槽求和——两侧同形）。
/// 快照语义：槽和非原子 ns 窗（读各槽之间对核可再 bump）——读者全 ≥/增长型（watchdog 严格增长 / SOAK sw 打印）安全，禁新增等值比较。
pub fn switches() -> u64 {
    berry_balface::slots_sum(|c| SWITCHES[c].v.load(Ordering::Relaxed))
}

/// 任务↔任务切换计数（S-6 ① 双计数器契约）：只在 [`note_switch`] 非空臂
/// 单点自增 = 遥测环的精确分母（每次自增恰对应一次环写——钩子在位且记录面开着时；trace off
/// 下钩子早退，环零写而分母照计，G1.5 断言块随之让位）。
/// 缘起：SWITCHES 自 A12/S-6 起计全部 13 位（04 号审计机会三（2026-11-17）勘察勘正——含 park 语境 5 位：4 park 切点 + park 派发），而遥测环只记任务↔任务（note_switch 空参跳过发射）
///——G1.5「遥测环存活」断言旧比 SWITCHES 的契约在 A12 扩面时即过期，
/// S-6 复跑 3 实证踩中（total=456 < switches=457，park 事件先于断言落地）。
/// 金丝雀（switches= 行）继续走 SWITCHES 原口径——park 语境切换也是活性。
/// 04 号审计机会三（2026-11-17）起 per-CPU 分槽：写本核槽；G1.5 配平两侧对称（tel 侧 2026-12-10 起也升全环槽求和，tt 侧同走求和快照契约不变）。
static SWITCHES_TT: [Counter; berry_balface::PERCPU_SLOTS] =
    [const { Counter::new() }; berry_balface::PERCPU_SLOTS];

/// 任务↔任务切换数（遥测环分母——G1.5 断言比较面，详 [`SWITCHES_TT`] 注）。
/// 04 号审计机会三分槽起 = 各槽求和快照（快照语义注见 [`switches`]——读者 ≥ 型安全，禁新增等值比较）。
/// 分子先行律（2026-12-06）：各槽 Acquire 读——与写点 [`note_switch`] 的 Release 自增配对：读到
/// 某一次自增的读者，必已看见这次自增之前的那一笔环写。G1.5 的读点因此先读本函数、后读环
/// 计数（`telemetry::total`），`total >= switches_tt` 在对核并发切换下恒成立（分子分母都是
/// 全 `PERCPU_SLOTS` 槽求和——2026-12-10 前分子只加 0、1 号环，4 核起假红）。ktest 里
/// [`note_switch_kt`] 的样本对它做等值比较——那是在单核屏蔽窗里直读（槽和只含本核槽），
/// 不受槽和快照语义的影响；别的读者照旧只做增长型比较。
pub fn switches_tt() -> u64 {
    berry_balface::slots_sum(|c| SWITCHES_TT[c].v.load(Ordering::Acquire))
}

// ---- 切换遥测钩子（3-4c；`可观测性设计.md` per-CPU 无锁环的注入点）----

/// 切换原因分型（遥测环 `kind` 字段的语义；v1 三值 = 三个切换位一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchKind {
    /// 协作让出（`yield_now`）。
    Yield,
    /// 时间片到期抢占（`on_irq_tick`）。
    Preempt,
    /// 任务退出/被杀后切走（`switch_away_forever`——exit 与 kill 共用）。
    Exit,
    /// 受控睡眠切走（`block_current`——4-0；被唤醒/超时后经 Ready 入队切回）。
    Block,
}

/// 切换钩子签名。**调用契约**：IRQ 屏蔽路径调用（三切换位全程 PSTATE.I=1）
/// → 钩子本身无需加锁，但必须**零分配、零切换、短平快**（IRQ 热路径纪律，
/// `heap.rs`「分配上下文纪律」——try 化批堵住的 OOM-panic 面不得从这里重开）。
pub type SwitchHook = fn(prev: &Task, next: &Task, kind: SwitchKind);

/// 钩子槽（`None` = 无遥测——boot 期零开销；`telemetry::init` 注册）。
static mut SWITCH_HOOK: Option<SwitchHook> = None;

/// 注册/注销切换钩子。仅 boot 期（IRQ 屏蔽、首个切换发生前）调用。
pub fn set_switch_hook(hook: Option<SwitchHook>) {
    // SAFETY: 写点仅 boot 期（单核、IRQ 屏蔽、无并发切换）。
    unsafe { SWITCH_HOOK = hook };
}

/// 切换位点共用的遥测发射点：在 `CURRENT = next` 之后、`context_switch` 之前
/// 调（此刻 prev/next 的状态字段都已定型）。`None` 钩子 = 一次静态读 + 分支。
/// S-2b null 容忍：任一侧为 null（任务 ↔ park 上下文切换——park 非调度语义
/// Task，无 TCB 可记）跳过发射；遥测环只记任务↔任务切换。
#[inline]
unsafe fn note_switch(prev: *mut Task, next: *mut Task, kind: SwitchKind) {
    // 刀1 唤醒归因基线：切入任务/idle 语境即设 IPC（含 boot→首任务与
    // park↔任务 null 对——空对早退**前**先落：park 醒来在 IRQ 语境外的
    // wake_matching 同归任务侧基线；NONE 只属于副核首任务切入前的未接线窗，
    // 到达记账即绊网）。首个切换后 KERNEL_BOOT 归因冻结（G1.5 断言）。
    hal::wake::wake_src_task_ctx();
    // SAFETY: 契约同 [`note_switch_emit`]（两指针由调用点保证有效；IRQ 屏蔽路径）。
    unsafe { note_switch_emit(prev, next, kind) }
}

/// 切换出侧记账（`cpu_ticks` 闭段、`switches+1`、AMU/PELT/WALT 离核收口、UtilEst
/// 饿死判据的实跑账与等待起点）：在 `block_current` 中须于 `sq_unlock(sq_phys)` 之前
/// 调用，防止放锁后对核立即唤醒并改写 `prev.util`/`amu_last`/`run_since` 与本侧撞写。
#[inline]
unsafe fn note_switch_prev(prev: *mut Task, cpu: usize, now: u64) {
    // SAFETY: 指针由调用点保证有效；IRQ 屏蔽窗内且 prev 尚未放给对核唤醒/派发。
    unsafe {
        let p = &mut *prev;
        let since = p.run_since.load(Ordering::Relaxed);
        if since != 0 {
            let run = now.saturating_sub(since);
            p.cpu_ticks.fetch_add(run, Ordering::Relaxed);
            // UtilEst「想跑而没跑全」判据的实跑账：与 `cpu_ticks` 同笔（同为在核墙钟时长）。
            p.wake_run_ticks.fetch_add(run, Ordering::Relaxed);
            p.run_since.store(0, Ordering::Relaxed); // 段闭口
        }
        p.switches.fetch_add(1, Ordering::Relaxed);
        // 同一判据的等待账起点：离核后仍在环上（让出、被抢占、限流保留）= 起一段就绪
        // 等待，切入时消费；阻塞与退出者记 0——睡眠不是「想跑」。此刻 prev 的 state
        // 已定形（各切换点在出选窗内置好），对核要等放锁之后才能再动它。
        p.ready_since
            .store(if p.state == TaskState::Ready { now } else { 0 }, Ordering::Relaxed);
        crate::class::note_switch_out_v2(p, cpu, now);
    }
}

/// 切换入侧记账（`run_since` 盖戳、`wake_ts_vct` 消费与 wake-to-run ns HDR、
/// UtilEst 饿死判据的等待账累加、AMU/PELT/WALT 上核、Wave 2AQ 即刻 DVFS）：必须在
/// [`claim_next_on_cpu`] 之后调用，确保对核已以 `stlrb` 清零 `next.on_cpu` 并彻底离栈，
/// 本核对 `next` 执行字段独占写。
#[inline]
unsafe fn note_switch_next(next: *mut Task, cpu: usize, now: u64) {
    // SAFETY: `claim_next_on_cpu(next)` 已过，本核独占 next；IRQ 屏蔽路径。
    unsafe {
        let n = &mut *next;
        n.run_since.store(now, Ordering::Relaxed);
        // Scheduler v2.1：消费唤醒时刻戳，将真实 wake-to-run 延迟写入生产级 ns HDR 直方图。
        let wts = n.wake_ts_vct.swap(0, Ordering::Relaxed);
        if wts != 0 && now > wts {
            crate::hdr::record_wake_lat_ns(cpu, hal::timer::ticks_to_ns(now - wts));
            // UtilEst「想跑而没跑全」判据：唤醒到首次上核的等待（首段）。
            n.wake_wait_ticks.fetch_add(now - wts, Ordering::Relaxed);
        }
        // 其后各段：被抢占或让出后在环等待的时长（`note_switch_prev` 盖的戳）。
        let rs = n.ready_since.swap(0, Ordering::Relaxed);
        if rs != 0 && now > rs {
            n.wake_wait_ticks.fetch_add(now - rs, Ordering::Relaxed);
        }
        crate::class::note_switch_in_v2(n, cpu, now);
    }
}

/// 唤醒点记账（UtilEst「想跑而没跑全」判据）：新一轮唤醒，两本账归零。调用点持 SQ
/// 锁、任务刚出 SLEEPQ（没有核在跑它），紧挨着写 `wake_ts_vct`——等待账自那一戳
/// 起由切入侧累加。`ready_since` 对睡眠者本就是 0，一并清掉是防御。
#[inline]
fn reset_starved_ledger(p: &mut Task) {
    p.wake_wait_ticks.store(0, Ordering::Relaxed);
    p.wake_run_ticks.store(0, Ordering::Relaxed);
    p.ready_since.store(0, Ordering::Relaxed);
}

/// 切换遥测钩子与 `SWITCHES_TT` 分母发布（分子先行律：先写环、后 Release 增分母）。
/// 仅读 `prev`/`next` 不可变元数据（`name`、`kstack.is_none()`），不触可变执行字段。
#[inline]
unsafe fn emit_switch_hook(prev: *mut Task, next: *mut Task, kind: SwitchKind) {
    if prev.is_null() || next.is_null() {
        return;
    }
    // S-6 ① 双计数器：非空臂 = 遥测环分母自增（写环在前、计数在后，同一个中断屏蔽窗——
    // G1.5 断言 tel >= switches_tt 的配平点；hook 缺席期零计语义见 icount 配对修注）。
    // SAFETY: 两指针由调用点保证有效；IRQ 屏蔽路径。
    unsafe {
        let hook = SWITCH_HOOK;
        if let Some(h) = hook {
            // 分子先行律（2026-12-06）：先写环、后计分母——任一时刻环计数不小于分母。
            h(&*prev, &*next, kind);
            // 04 号审计机会三（2026-11-17）分槽：写本核槽；Release 与 switches_tt Acquire 配对。
            SWITCHES_TT[hal::smp::cpu_id() as usize].v.fetch_add(1, Ordering::Release);
        }
    }
}

/// [`note_switch`] 去掉唤醒归因基线的那一半：运行账、钩子与分母。ktest 口 [`note_switch_kt`]
/// 直调的就是它——直调不碰唤醒归因的语境格（那是切入任务那一刻的基线，第一个切换之后
/// KERNEL_BOOT 的归因即冻结；ktest 里改写它会让直跑窗的归因提前收口——冷读抓）。
#[inline]
unsafe fn note_switch_emit(prev: *mut Task, next: *mut Task, kind: SwitchKind) {
    // 运行账第一真源充账（进程账读口 op4 刀 R2）：前移到 null 早退之前自处理三对形。
    if !prev.is_null() || !next.is_null() {
        let now = hal::timer::cntvct();
        let cpu = hal::smp::cpu_id();
        if !prev.is_null() {
            unsafe { note_switch_prev(prev, cpu, now) };
        }
        if !next.is_null() {
            unsafe { note_switch_next(next, cpu, now) };
        }
    }
    unsafe { emit_switch_hook(prev, next, kind) };
}

/// ktest 口：[`note_switch`] 的直调形——两枚手搭盒、指定切换原因，走一遍记账、钩子与分母自增
///（直调的是 [`note_switch_emit`]，不碰唤醒归因的语境格）。
/// 钉分子先行律：钩子在场时分母须在钩子返回之后才加（ktest `test_tel_den_after_ring`）。
/// 返发射点返回那一刻的本核分母计数。**计数随后还原**：探针钩子不写环，这一枚分母若留在账上，
/// 开机后 G1.5 的 `total >= switches_tt` 就恒差一（12-06 实抓 `total=976 < switches_tt=977`）。
///
/// # Safety
/// IRQ 屏蔽；`prev`、`next` 是有效且地址稳定的任务盒（不在任何环上跑、无并发写者）；调用前后
/// 自行装、卸切换钩子（[`set_switch_hook`]）。只在 ktest 调（[`init`] 前、单核屏蔽窗）——
/// 生产里的分母计数没有并发写者，还原才是安全的。
pub unsafe fn note_switch_kt(prev: *mut Task, next: *mut Task, kind: SwitchKind) -> u64 {
    // SAFETY: 函数 Safety 契约（IRQ 屏蔽；两枚盒有效且地址稳定；调用方装好了钩子）。ktest 单核
    // 屏蔽窗：本核分母槽此刻只有本流在写，读—调—还原不被打断。
    unsafe {
        let slot = &SWITCHES_TT[hal::smp::cpu_id() as usize].v;
        let before = slot.load(Ordering::Relaxed);
        note_switch_emit(prev, next, kind);
        let after = slot.load(Ordering::Relaxed);
        slot.store(before, Ordering::Relaxed);
        after
    }
}

// ---- 唤醒遥测钩子（4-0 配套；`telemetry.rs` 唤醒环的注入点）----

/// 唤醒钩子签名。**调用契约**与 [`SwitchHook`] 同：IRQ 屏蔽路径调用（两个
/// 唤醒位：`wake_matching`（Signaled）/ `expire_timeouts`（Timeout））→ 钩子
/// 本身无需加锁，但必须**零分配、零切换、短平快**（IRQ 热路径纪律同 3-4c）。
pub type WakeHook = fn(task: &Task, reason: WakeReason);

/// 钩子槽（`None` = 无遥测；`telemetry::init` 注册）。
static mut WAKE_HOOK: Option<WakeHook> = None;

/// 注册/注销唤醒钩子。仅 boot 期（IRQ 屏蔽、首个切换发生前）调用。
pub fn set_wake_hook(hook: Option<WakeHook>) {
    // SAFETY: 写点仅 boot 期（单核、IRQ 屏蔽、无并发唤醒）。
    unsafe { WAKE_HOOK = hook };
}

/// 两个唤醒位共用的遥测发射点：在任务**摘队、置因、入 runqueue 之后**调
///（此刻状态字段定型；`wait_obj`/`wait_since` 唤醒不清除，钩子可读——正是
/// block→wake 延迟与等待对象的记录来源）。`None` 钩子 = 一次静态读 + 分支。
#[inline]
unsafe fn note_wake(t: *mut Task, reason: WakeReason) {
    // SAFETY: 指针由调用点保证有效（刚做过状态写入）；IRQ 屏蔽路径。
    // G3-4 bench-lat：无条件戳唤醒时刻（不随遥测钩子在否漂移——run 侧
    // 读点 wake_stamp_take 与本戳成对；cntvct 读在置因窗内，与 wait_since
    // 同窗纪律）。
    unsafe {
        (*t).wake_vct.set(hal::timer::cntvct());
        // 运行账第一真源充账（进程账读口 op4 刀 R3）：wakes 无条件计数
        //（与 wake_vct 同位——钩子在否无关；Signaled+Timeout 双因合计；
        // 计数器族常开不随 trace_off——op3 判例直移）。
        (*t).wakes.fetch_add(1, Ordering::Relaxed);
    }
    let hook = unsafe { WAKE_HOOK };
    if let Some(h) = hook {
        h(unsafe { &*t }, reason);
    }
}

/// 取走**当前任务**的唤醒时刻戳（G3-4 bench-lat run 侧读点）：返回
/// `Task.wake_vct` 并清零（一次性消费——下次睡眠-唤醒周期由 `note_wake`
/// 重戳）。调用契约 = 刚从 `block_current` 醒来续行的锁窗内（rt_probe 的
/// wake_vct 读序同款：读点与醒点之间零 tick/切换噪声混入）；0 = 无在途
/// 戳（未睡先读 = 调用面违约，消费方自行 L0 断言）。
pub fn wake_stamp_take() -> u64 {
    // SAFETY: current_task 正统读法（per-CPU 槽优先——SMP 形态下 CURRENT
    // 静态从未被写（set_current 恒走槽路径）恒 null，读裸静态 = 空解引用
    // D-abort〔G3-4a 首跑实踩：FAR=0x320 = wake_vct 字段偏移〕）；调用
    // 契约（block_current 返后锁窗内）⇒ 非空（调用者即 current，副核
    // park null 空哨兵语境到不了这里）。读后清零同一窗，无并发写者
    // （note_wake 只在本任务沉睡时写）。
    // 跨核序边承重〔f4 F10〕：waker 的 wake_vct 写在其 SQ 释放（Release）
    // 窗内 → sleeper 经 klock_acquire_switch 的 SQ 获取（Acquire）于
    // block_current 返回前重取该值——边成立依赖这对 SQ 序；未来若拆 wait
    // 路的 SVC 屏蔽窗 SQ 位，本取戳的单消费值序论证随之重审。
    unsafe {
        let cur = current_task();
        let v = (*cur).wake_vct.get();
        (*cur).wake_vct.set(0);
        v
    }
}

// ---- SLEEPQ 变更钩子（4-3b PI；内核 crate 全图重推的注入点）----

/// SLEEPQ 变更钩子：`block_current` 睡下后（切走前）与两个唤醒位
/// （`wake_matching`/`expire_timeouts`）摘队完成后各发射一次——此刻睡眠者
/// 集合已定型。与 [`WakeHook`] 同纪律：**零分配、零切换、短平快**（IRQ
/// 屏蔽热路径）。消费者 = 内核 crate 的 PI 全图重推（`kernel/src/pi.rs`）。
pub type SleepqHook = fn();

/// 钩子槽（`None` = 无 PI；`pi::init` 注册）。
static mut SLEEPQ_HOOK: Option<SleepqHook> = None;

/// 注册/注销 SLEEPQ 变更钩子。仅 boot 期（IRQ 屏蔽、首个切换发生前）调用。
pub fn set_sleepq_hook(hook: Option<SleepqHook>) {
    // SAFETY: 写点仅 boot 期（单核、IRQ 屏蔽、无并发睡眠）。
    unsafe { SLEEPQ_HOOK = hook };
}

/// 睡眠者集合变更的发射点（见 [`SleepqHook`] 契约）。`None` 钩子 = 一次静态
/// 读 + 分支。
#[inline]
unsafe fn note_sleepq_changed() {
    let hook = unsafe { SLEEPQ_HOOK };
    if let Some(h) = hook {
        h();
    }
}

// ---- S-3b 步 b-2 LB 金丝雀记账（子案 §9.6 义务③/⑤；kernel crate 注入判别）----

/// LB 子任务判别注入槽（kernel 侧读自己的 `LB_PROCS[4]` 比对 `thread_key`）。
/// **架构无关纪律**：sched 不持内核对象知识，「哪些任务是 LB 线程」归 kernel
/// （set_wake_hook/policy::bind 同款注入先例）。仅 boot 期（IRQ 屏蔽、lb
/// gate 块内）注册；`None` = 无 LB 相（常规 boot 零开销——采样点一次静态
/// 读 + 分支，同 hook 族形）。
static mut LB_MATCH: Option<fn(key: usize) -> bool> = None;

/// 注册 LB 子任务判别（仅 boot 期 lb gate 块调用）。键 = `thread_key`
/// （每线程唯一——thread_start 造的计算线程逐只入集，进程 root 为 Process
/// 键天然不入：per-child 归因零 root 污染）。
pub fn set_lb_match(f: Option<fn(key: usize) -> bool>) {
    // SAFETY: 写点仅 boot 期（单核、IRQ 屏蔽、tick/steal 采样未启）。
    unsafe { LB_MATCH = f };
}

/// per-CPU LB 子任务 tick 采样计数（义务③ per-child 归因：本核 tick 打在
/// LB 子身上一次 +1——偷到 CPU1 的子在其上跑、tick 记到 c1；直接路由与
/// 偷取同格合格）。Relaxed：纯计数无序角色。
static LB_TICKS: [core::sync::atomic::AtomicU64; berry_balface::PERCPU_SLOTS] =
    [const { core::sync::atomic::AtomicU64::new(0) }; berry_balface::PERCPU_SLOTS];

/// 全局偷取事件计数（st1——`LB ok` 行的诊断字段，9.2 裁决二降格：不做
/// 断言面，c0/c1 才是偷取活证断言）。不筛 LB 子：偷取事件本身稀有，全局
/// 计数对排障（F-A9 静默杀死状同形族）信息量最大。
static LB_STEALS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// LB 统计快照（`(c0, c1, st1)`）——lb_master 在 klock 包络内调（F-A8 Δ
/// 采样点纪律：首入队前/末收割后两快照差值），归因原子性由锁窗序保证。
pub fn lb_stats() -> (u64, u64, u64) {
    (
        LB_TICKS[0].load(Ordering::Relaxed),
        LB_TICKS[1].load(Ordering::Relaxed),
        LB_STEALS.load(Ordering::Relaxed),
    )
}

// ---- 睡眠/唤醒原语（4-0；`IPC设计.md` 阶段化目标 Phase 4 拆步表步 4-0）----

/// `wait_many` 的等待键哨兵（4-2b）：Task 只有单一 `wait_obj` 匹配键，多对象
/// 等待者挂本哨兵——`wake_matching` 对其「任何对象、任何新置位」都命中，醒来
/// 由调用方重验循环定夺（虚假唤醒无害；v1 等待者个位数，全队列误醒开销可忽略）。
///
/// W3-Q2 起单源在 `berry_wqmatch::WAIT_ANY`（host 可测纯面 crate）；此处
/// re-export 维持既有引用路径零改动（`berry_sched::WAIT_ANY` 面——kernel
/// pi.rs 等消费方不动）。值不变（usize::MAX）。
pub use berry_wqmatch::WAIT_ANY;

/// 全局睡眠队列（SLEEPQ）：侵入式双向 + 按 `wait_deadline` 升序（最近到期在头
/// ——超时扫描头未到期即早停）。
///
/// v1 **单队列匹配唤醒**而非「每对象一个 waitq + 超时队列双挂」：Task 只有一对
/// 睡眠链接字段，双挂一致性易错；唤醒方按 `wait_obj`+`wait_signals` 遍历匹配
/// （等待者通常个位数，O(n) 无忧）。§2.1「等待队列按优先级」语义随 4-3 在唤醒
/// 选择侧兑现（遍历选优），队列改 prio 序留优化。
///
/// P2-1 起 Task 另挂**同键兄弟链**（`key_prev`/`key_next`——见 [`KEY_HEADS`]）
/// ——非「每对象 waitq」的全双挂：deadline 主序仍是本队（超时扫描不变），
/// 同键链只把匹配扫描面缩到同桶等待者，接线/摘线收口在本类型两机械面
/// （`insert_sorted`/`unlink`——与成员变更同点，无双挂漂移面）。
///
/// **非环形**双向链表（与 runqueue 的环形不同）：单元素时 head==tail==该任务、
/// 其 prev/next 均 `None`——与「不在队上」无法靠链接字段区分，故 [`SleepQueue::unlink`]
/// **不做幂等**（调用方契约：只在确知在队时摘——三个调用点都满足）。
struct SleepQueue {
    head: Cell<Option<NonNull<Task>>>,
    tail: Cell<Option<NonNull<Task>>>,
    /// 队长（idle_loop 的「有无睡眠者」判定只读；屏蔽窗内读写，Cell 以便
    /// `&self` 方法维护——同 head/tail）。
    len: Cell<usize>,
}

static mut SLEEPQ: SleepQueue = SleepQueue {
    head: Cell::new(None),
    tail: Cell::new(None),
    len: Cell::new(0),
};

/// 取全局 SLEEPQ 的 `&mut`（静态单例；单核顺序访问，借用不重叠）。
#[inline]
unsafe fn sleepq() -> &'static mut SleepQueue {
    &mut *addr_of_mut!(SLEEPQ)
}

// ---- per-key 等待计数门控（P1：wake_matching 无等待者 O(1) 快路径）----
//
// 架构研究 P1 瓶颈：每次 channel_send/signal/wake 调 `wake_matching` 都
// 全扫 SLEEPQ 链表——N 任务并发睡眠时每次唤醒成本线性涨。本表按等待键
// 粗分桶计数睡眠者，`wake_matching` 入口查桶：**计数 == 0 ⇒ 队上必无该键
// 等待者，O(1) 跳过全扫**（常见「无等待者」场景——send 打空 channel、
// signal 无监听者——彻底免扫）。
//
// 计数维护收口在 [`SleepQueue::insert_sorted`]/[`SleepQueue::unlink`] 两
// 函数——SLEEPQ 成员变更的**仅有**机械面（block/sleepq_insert 入、
// wake_one_inner/expire_timeouts/kill/sleepq_unlink 出，全走这两函数），
// 加减天然成对，无第三写点可漏。
//
// **粗计数语义**（只许假阳性、不许漏醒）：桶按哈希分键，冲突桶非零但无
// 匹配者 = 假阳性 → 照走慢路径，正确性不受影响；反向（桶零但队上有匹配
// 者）由计数收口点封死——add 先于接线、sub 后于摘线（见两函数注释）。

/// 桶数（64 static 桶——零分配；`align(64)` 逐桶缓存行对齐防伪共享）。
const WAIT_BUCKETS: usize = 64;

/// 单桶：桶内等待任务总数（粗计数——键哈希进本桶的睡眠者个数）。
#[repr(C, align(64))]
struct WaitBucket {
    count: AtomicU32,
}

/// 桶零初值（const 具名件——数组重复表达式免 Copy 的稳定形）。
const ZERO_WAIT_BUCKET: WaitBucket = WaitBucket {
    count: AtomicU32::new(0),
};

/// per-key 等待计数表（64 桶 static）。写点全在 SQ 锁窗内（SLEEPQ 两机械
/// 函数收口），读点 = [`wake_matching_locked`] 门控（同窗）——A12 纪律：
/// 原子 static（非 static mut），与 LB_TICKS 同款（IRQ_TICKS 已退役——04
/// 号审计机会三），免入册
/// writable_globals（该门禁只执法 static mut / UnsafeCell 直写形态）。
static WAIT_HASH: [WaitBucket; WAIT_BUCKETS] = [ZERO_WAIT_BUCKET; WAIT_BUCKETS];

/// [`WAIT_ANY`] 哨兵等待者（wait_many 收割者）总数。哨兵匹配**任何** obj
/// 的唤醒（`matches_wake` 键门 Any 分支恒真），单键桶罩不住——独立计数，
/// 门控并查（非零 = 任何键都可能命中哨兵，一律慢路径）。
static WAIT_ANY_WAITERS: AtomicU32 = AtomicU32::new(0);

/// 桶号：乘法散列（Fibonacci hashing）取高 6 位——`>> 58` 已落 [0,64)，
/// `% WAIT_BUCKETS` 保险钉域（改桶数时防越界）。
/// 桶号（W3-Q75 单源 = `berry_wqmatch::keyroute::wait_bucket`）。
#[inline]
fn wait_bucket(key: usize) -> usize {
    berry_wqmatch::keyroute::wait_bucket(key)
}

/// 睡眠者入队计数（+1）——[`SleepQueue::insert_sorted`] 入口调。
/// 三形分账：纯睡（obj=0）永不匹配任何唤醒（wake_matching 入口拒 +
/// 谓词 PureSleep 键门恒 false）——不计数，减一处假阳性源。
#[inline]
fn wait_count_add(obj: usize) {
    // W3-Q75 分账判定单源 = keyroute::count_kind（原子 fetch 留壳）。
    match berry_wqmatch::keyroute::count_kind(obj) {
        berry_wqmatch::keyroute::CountKind::Skip => {}
        berry_wqmatch::keyroute::CountKind::AnySentinel => {
            WAIT_ANY_WAITERS.fetch_add(1, Ordering::Relaxed);
        }
        berry_wqmatch::keyroute::CountKind::Bucket(b) => {
            WAIT_HASH[b].count.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// 睡眠者离队计数（-1）——[`SleepQueue::unlink`] 尾调。与 [`wait_count_add`]
/// 同判据分账（同一 `wait_obj` 值——字段在两调用点之间无写者，加减恒对称；
/// 睡眠多轮换键者每轮 block_current 先重写 wait_obj 再入队，逐轮配对）。
#[inline]
fn wait_count_sub(obj: usize) {
    // W3-Q75 分账判定单源（与 wait_count_add 同判据——加减恒对称）。
    match berry_wqmatch::keyroute::count_kind(obj) {
        berry_wqmatch::keyroute::CountKind::Skip => {}
        berry_wqmatch::keyroute::CountKind::AnySentinel => {
            WAIT_ANY_WAITERS.fetch_sub(1, Ordering::Relaxed);
        }
        berry_wqmatch::keyroute::CountKind::Bucket(b) => {
            WAIT_HASH[b].count.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// 门控判据：键桶 + 哨兵计数**双零** → SLEEPQ 上必无「obj 键相等或 WAIT_ANY
/// 哨兵」的等待者（谓词键门仅此两形可命中），可跳过全扫。单核 IRQ 屏蔽窗
/// 内读（计数写点同窗——无竞态）；SMP 实验态读点在 SQ 锁窗内、写点同窗，
/// 锁交接即计数可见性边界——无跨核 staleness 漏醒面。
#[inline]
fn wait_gate_clear(obj: usize) -> bool {
    // W3-Q75 双零门控判定单源（原子读留壳——两计数读出后入判）。
    berry_wqmatch::keyroute::gate_clear(
        WAIT_ANY_WAITERS.load(Ordering::Relaxed),
        WAIT_HASH[wait_bucket(obj)].count.load(Ordering::Relaxed),
    )
}

/// 观察面（ktest 对拍用）：唤醒门此刻对 `obj` 是否清空。读点契约同
/// [`wait_gate_clear`]（单核 IRQ 屏蔽窗内或 SQ 锁窗内）。
pub fn wake_gate_clear(obj: usize) -> bool {
    wait_gate_clear(obj)
}

// ---- per-key 同键兄弟链（P2-1：有等待者的同键链扫描——O(同桶) 替全扫）----
//
// 路线图 P2-1 瓶颈：P1 wait_gate 只免「无等待者」的全扫；「有等待者」时
// wake_matching/find_single_waiter 仍扫全 SLEEPQ——N 任务并发睡眠（多数
// 睡别的键）时每次唤醒成本随全体睡眠者线性涨。本链给 Task 加同键兄弟
// 链接（`key_prev`/`key_next`——与 SLEEPQ **双挂**）：真对象键（wait_obj
// ∉ {0 纯睡, WAIT_ANY 哨兵}）的睡眠者入 SLEEPQ 的同时挂入键桶链，匹配
// 扫描改走同键链——扫描面从「全体睡眠者」缩到「同桶睡眠者」（冲突桶
// 异键者由 [`berry_wqmatch::matches_wake`] 谓词键门拒——只许假阳性、
// 语义零漂移，P1 粗计数同论证）。
//
// 链维护收口在 [`SleepQueue::insert_sorted`]/[`SleepQueue::unlink`] 两
// 函数（SLEEPQ 成员变更仅有两机械面——与 P1/P2 计数同点同纪律），接线
// 摘线天然成对，无第三写点可漏。**WAIT_ANY 哨兵不入链**（设计定谳）：
// 哨兵命中任意 obj 的唤醒，单键链罩不住——留全局 SLEEPQ，由
// [`WAIT_ANY_WAITERS`] 非零时的全扫兜底（v1 哨兵个位数，冷路径）；纯睡
//（0）永不匹配任何唤醒，同不入链。
//
// **键链序 = SLEEPQ 序的同键投影**：插链比较器与 SLEEPQ 逐字相同
//（deadline 升序、相等插尾）→ 同键链遍历序与旧全扫的命中序一致，唤醒
// 顺序（入 runqueue 序）零漂移。
//
// 键桶号复用 [`wait_bucket`]（计数桶与链桶同号：[`WAIT_HASH`] 桶非零
// ⟺ 对应链非空——同点维护的同桶对应律）。KEY_HEADS 持裸指针非原子面
//（链表接线），static mut 形态入册 writable_globals（同 SLEEPQ）；读写
// 点全在 SQ 锁窗内（单核屏蔽窗无竞态；SMP 实验态锁交接即可见性边界
// ——WAIT_HASH 同论证）。

/// 键桶数（与 P1 [`WAIT_BUCKETS`] 同数钉死——桶号复用 `wait_bucket`；
/// W3-Q75 三方执法：crate 散列域 = WAIT_BUCKETS 桶数镜像）。
const KEY_BUCKETS: usize = 64;
const _: () = assert!(KEY_BUCKETS == WAIT_BUCKETS, "键链桶数须与计数桶对齐");
const _: () = assert!(
    WAIT_BUCKETS == berry_wqmatch::keyroute::WAIT_BUCKETS,
    "计数桶数须与 keyroute 单源桶域对齐"
);

/// 桶空初值（const 具名件——数组重复表达式免 Copy 的稳定形；P1
/// `ZERO_WAIT_BUCKET` 同款）。
const NIL_KEY_HEAD: Cell<Option<NonNull<Task>>> = Cell::new(None);

/// per-key 链表头表（桶 → 该桶首个等待者）。非环形双向链（同 SLEEPQ
/// 形制——单元素链成员 prev/next 均 `None`，「不在链上」无法靠链接字段
/// 区分，摘除不幂等、由两机械面的调用方契约罩住）。
static mut KEY_HEADS: [Cell<Option<NonNull<Task>>>; KEY_BUCKETS] =
    [NIL_KEY_HEAD; KEY_BUCKETS];

/// 真键判据：W3-Q75 单源 = `berry_wqmatch::keyroute::key_chainable`
///（0 纯睡 / WAIT_ANY 哨兵不入——见块注；与 [`wait_count_add`]/
/// [`wait_count_sub`] 的真键分账分支逐字对称）。
#[inline]
fn key_chainable(obj: usize) -> bool {
    berry_wqmatch::keyroute::key_chainable(obj)
}

// ---- P2 PI 重推门控计数（消费者 = kernel/src/pi.rs 全图重推入口）----
//
// 架构研究 P2 瓶颈：`recompute_locked` 挂在每次 block/wake 尾部（SLEEPQ
// 钩子），常态（无捐赠边）仍付「O(n) 清零 + O(n²) 不动点扫描 + KL 取放」
// 全量成本。本对计数把「重推可能改动任何字段」压成两个**精确**必要条件：
//
// - [`PI_DERIVED_WAITERS`]：等内核派生位（READABLE/WRITABLE）且挂单一
//   真对象键（obj ∉ {0 纯睡, WAIT_ANY 哨兵}）且 d_eff>0（W3-Q94 刀 a
//   门收紧——d_eff = max(prio_effective, pi_inherited)，判据单源
//   keyroute）**或 donor_uclamp_floor>0**（Wave 2AR——`uclamp_min` /
//   `pi_uclamp_min` / INTERACTIVE / LATENCY_CRITICAL 的 clamp-only
//   donor 同样有捐赠可传）的睡眠者数——捐赠边 **donor 侧必要条件**
//   （`pi::donor_edge` 首门 = 派生位请求 + 键门拒哨兵/纯睡；d_eff=0
//   且地板=0 时传播环 `d_eff > cand.pi_inherited` 与
//   `d_uclamp > cand.pi_uclamp_min` 恒假——prio 0 且无容量下限的 donor
//   恒无捐赠可传，全零稳态〔v1 常态〕门即常闭。§A40 不变量
//   「派生位等待 ⟹ wait_obj 必是真 channel ObjRef」）。零 ⇒ 队上无任何
//   donor ⇒ 不动点零传播——受捐面（持 peer 端点者）再多也无边可走，
//   故受捐侧无需独立计数。哨兵排除让 §A34 常驻服务的 wait_many 稳态
//   形态不钉死门控。**配对安全（欠账必补）**：入队点 d_eff=0 且地板=0
//   未入账的睡眠者，睡眠中 d_eff 0→正 或地板 0→正 的唯一路径 = 重推
//   传播写 pi_inherited / pi_uclamp_min（prio_effective / uclamp_min
//   / intent_effective 睡眠期冻结——写者 = 重推尾趟 refresh_effective/
//   pick 面 apply，后者只对 runnable；prio_base / uclamp_min 睡眠期
//   零写者——sched_setattr 只写 sched_attr 影子、deadline 路写点在
//   spawn 前），而重推必跑尾趟重登 ①（`pi_derived_recount`，与 ②
//   recount 同点）——出队减 ① 基于重登后的计数，永不误减下溢。
// - [`PI_BOOSTED_SLEEPERS`]：`pi_inherited != 0` 的睡眠者数——冻结 boost
//   的**清零面**（重推首趟清在队者受捐额；零 ⇒ 清零趟空转）。队上任务的
//   `pi_inherited` 唯一写者 = 重推本体（清零 + 传播；唤醒冻结只带走值不
//   改值），故「入队点查 / 出队点查 / 重推尾部重数回写」三收口点即可维持
//   不变式「计数 == 队上 pi≠0 者个数」：重推把入队时非零者清零后，回写值
//   不再含它——随后出队查 0 不减，配对经回写成立（ktest J6 冻结随行用例
//   即此序的活体）。
//
// 计数维护收口在 [`SleepQueue::insert_sorted`]/[`SleepQueue::unlink`] 两
// 函数（SLEEPQ 成员变更仅有两机械面——与 P1 wait 计数同点同纪律）。判据
// 字段在入出两点间稳定：`wait_signals` 同 P1 论证；`pi_inherited` 的写者
// 只有重推、其写尾即回写配对。**劣化方向安全**：任何漏减只令计数虚高 ⇒
// 门常开 ⇒ 重推照跑（性能损失、非正确性损失）。读写点全在 SQ 锁窗内
// （单核屏蔽窗无竞态；SMP 锁交接即可见性边界——WAIT_HASH 同论证）；A12
// 纪律：原子 static（非 static mut）免入册 writable_globals。

/// ① 等 kernel 派生位的睡眠者数（donor 面必要条件）。
static PI_DERIVED_WAITERS: AtomicU32 = AtomicU32::new(0);

/// ② `pi_inherited != 0` 的睡眠者数（冻结 boost 清零面；重推尾回写）。
static PI_BOOSTED_SLEEPERS: AtomicU32 = AtomicU32::new(0);

/// 派生位掩码（ABI 冻结值 SIGNAL_READABLE=1 / SIGNAL_WRITABLE=2）。
/// W3-Q75 起值单源 = `berry_wqmatch::keyroute::SIG_DERIVED`（donor 判据
/// 消费面）；此处保留 const assert 执法镜像同值。
const SIG_DERIVED: u64 = 1 | 2;
const _: () = assert!(SIG_DERIVED == berry_wqmatch::keyroute::SIG_DERIVED);

/// 睡眠者入队 PI 计数（+1）——[`SleepQueue::insert_sorted`] 入口调（与
/// [`wait_count_add`] 同点）。donor 面判据 = 派生位请求**且**单一真对象键
/// （obj ∉ {0 纯睡, WAIT_ANY 哨兵}——哨兵多对象等待者被 crate 键门恒拒，
/// §A34 常驻服务的 wait_many 稳态形态不钉死门控）**且 d_eff>0**（W3-Q94
/// 刀 a 门收紧：prio 0 donor 恒无捐赠可传——判据单源 keyroute）。d_eff
/// 入队时值 = max(prio_effective, pi_inherited)；**配对安全**：睡眠期
/// d_eff 0→正 唯一路径 = 重推传播写 pi_inherited（prio_effective 睡眠期
/// 冻结——写者 = 重推尾趟/pick 面 apply 只对 runnable），而重推必跑尾趟
/// 重登 ①（[`pi_derived_recount`]）——欠账必补，出队减 ①永不误减下溢。
#[inline]
fn pi_boost_entry_counted(pi: i32, pi_uclamp: u32) -> bool {
    berry_wqmatch::keyroute::pi_boost_counted(pi) || pi_uclamp != 0
}

#[inline]
fn pi_count_add(obj: usize, signals: u64, pi: i32, eff: i32, uclamp_floor: u32, pi_uclamp: u32) {
    // Wave 2AR：clamp-only donor（prio=0 但 uclamp 地板非零）同入账 ①。
    if berry_wqmatch::keyroute::pi_donor_candidate_uclamp(obj, signals, pi.max(eff), uclamp_floor) {
        PI_DERIVED_WAITERS.fetch_add(1, Ordering::Relaxed);
    }
    // 2026-12-09 smp-sched 道收口：② 与 pi.rs::recompute_locked 尾趟重数
    // (`pi_inherited != 0 || pi_uclamp_min != 0`) 同口径——防止 clamp-only 受捐者
    // 先于 donor 出队漏减 ②，或携带冻结 `pi_uclamp_min` 再入睡时门闭不重推致陈旧容量抬升滞留。
    if pi_boost_entry_counted(pi, pi_uclamp) {
        PI_BOOSTED_SLEEPERS.fetch_add(1, Ordering::Relaxed);
    }
}

/// 睡眠者离队 PI 计数（-1）——[`SleepQueue::unlink`] 尾调（与
/// [`wait_count_sub`] 同点；字段稳定性见上块注释，判据与入队逐字对称）。
#[inline]
fn pi_count_sub(obj: usize, signals: u64, pi: i32, eff: i32, uclamp_floor: u32, pi_uclamp: u32) {
    // Wave 2AR：与 pi_count_add 逐字对称（clamp-only donor 同减）。
    if berry_wqmatch::keyroute::pi_donor_candidate_uclamp(obj, signals, pi.max(eff), uclamp_floor) {
        PI_DERIVED_WAITERS.fetch_sub(1, Ordering::Relaxed);
    }
    if pi_boost_entry_counted(pi, pi_uclamp) {
        PI_BOOSTED_SLEEPERS.fetch_sub(1, Ordering::Relaxed);
    }
}

/// 在 `SQ` 锁窗内为仍在 `SLEEPQ` 上的睡眠者单调抬升 `pi_uclamp_min`（`kernel/src/dpg.rs`
/// `wake_pager_with_boost` 消费），并同步维护 [`PI_BOOSTED_SLEEPERS`] 计数配平：若该任务
/// 入队时未被计入 ② 而本次由 0 抬为非零，则补加 1，保证紧随的 `SleepQueue::unlink` 减 1
/// 严格配对、绝不触发 `u32` 下溢。
#[inline]
pub fn boost_sleeper_uclamp(t: &mut Task, uclamp_min: u32) {
    if uclamp_min > t.pi_uclamp_min {
        let was_counted = pi_boost_entry_counted(t.pi_inherited, t.pi_uclamp_min);
        t.pi_uclamp_min = uclamp_min;
        if !was_counted && pi_boost_entry_counted(t.pi_inherited, t.pi_uclamp_min) {
            PI_BOOSTED_SLEEPERS.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// PI 全图重推门控：双零 ⇒ 队上既无 donor 可能（①零 ⇒ 不动点零传播）
/// 也无待清 boost（②零 ⇒ 清零趟空转）——重推可整体跳过（省 KL 取放 +
/// 双趟全扫）。消费者 = `kernel/src/pi.rs::recompute_locked` 入口；读点
/// 恒在 SQ 窗内（钩子五发射点 + 自持窗手动面），与计数写点同窗。
pub fn pi_recompute_needed() -> bool {
    // W3-Q75 双零门控判定单源（原子读留壳）。
    berry_wqmatch::keyroute::pi_gate_needed(
        PI_DERIVED_WAITERS.load(Ordering::Relaxed),
        PI_BOOSTED_SLEEPERS.load(Ordering::Relaxed),
    )
}

/// 重推尾部重数回写（[`PI_BOOSTED_SLEEPERS`] 的第三收口点）：全图重推刚
/// 写完在队者的 `pi_inherited`（唯一写者面），由它重数非零个数回写本计数。
/// 仅 SQ 窗内调用（重推本体所在窗）。
pub fn pi_boost_recount(n: u32) {
    PI_BOOSTED_SLEEPERS.store(n, Ordering::Relaxed);
}

/// 重推尾趟重登计数 ①（[`PI_DERIVED_WAITERS`] 的第三收口点扩展——W3-Q94
/// 刀 a）：清零趟 + 传播趟跑完后逐睡眠者按**入队同款判据**（keyroute 单源：
/// 真键 ∧ 派生位 ∧ d_eff>0，d_eff = max(prio_effective, pi_inherited)——
/// 此刻 pi_inherited 已是本轮终值）重数回写。价值 = 配对安全：入队 d_eff=0
/// 未入账、睡眠中被传播抬 pi 的睡眠者在此补登——「欠账必补」消灭出队
/// 误减 ①的下溢面（性能语义：计数只可能短暂虚高至下一趟重推，门常开
/// 方向劣化 = 性能损失非正确性损失——与 ② recount 同款）。仅 SQ 窗内
/// 调用（重推本体所在窗）。
pub fn pi_derived_recount(n: u32) {
    PI_DERIVED_WAITERS.store(n, Ordering::Relaxed);
}

/// SLEEPQ 互斥锁（S-3c c-2a：锁族落形 + SQ 窗先行——§3 七层冻结锁序最顶层）。
///
/// **过渡态（c-2a/b）语义**：SVC 入口 KL 全量不动 ⇒ 本锁一切取放点都在 KL
/// 窗内 ⇒ 恒单写者、零争用（真原子互斥尚未启用——**窗形先定形，行为零差**；
/// c-2c C20 收缩后才成为真互斥面）。**过渡态逆序标注（勿引为终态锁序）**：
/// 本锁嵌于 KL 窗内 = KL > 结构锁，与终态七层序（结构锁独立分号、SQ 居
/// 首）方向相反——KL 单持有者串行一切结构锁取放点，此嵌套方向上死锁结构
/// 不可能；C20 收缩后 SQ 号路径脱离 KL 窗，本逆序边随之消解（判词 → 子案
/// §9.7 c-2 拆解段）。
///
/// 窗纪律：取放须在 IRQ 屏蔽窗内（既有 SLEEPQ 面契约，雷 2 判例——同核
/// IRQ 重入 `expire_timeouts` 再取 = 自死锁）；窗内禁切换（终态立法前瞻——
/// c-2a 起一切 SQ 窗在切点前释放）；不可重入（TTAS——跨函数同窗用
/// `_locked` 内层分层）。
static SLEEPQ_LOCK: SpinLock = SpinLock::new();

/// 只有产生有限时限的核需要保留本地倒计时。SQ 内插入/摘除各一次，唤醒改写
/// home_cpu 在摘除之后；本核是唯一会增加自己计数的生产者（block_current）。
/// 其他核可以摘除，读到旧非零至多多设一拍。CPU0 仍保留全局最近截止作为兜底。
#[repr(C, align(64))]
struct SleepAlarm {
    count: AtomicU64,
    // 只保存时刻，绝不在锁外追踪 Task 地址。可提前但不可晚于本核最早截止。
    due: AtomicU64,
}

static TIMED_SLEEPERS: [SleepAlarm; berry_balface::PERCPU_SLOTS] =
    [const { SleepAlarm { count: AtomicU64::new(0), due: AtomicU64::new(u64::MAX) } };
        berry_balface::PERCPU_SLOTS];

// CPU0 以外的控制核只发重检请求，不写别核的本地定时器。SGI 可以合并，
// 接收者总是重读当前全局队头，而非使用发送时可能已经过期的 Task 或时间戳。
static SLEEP_HANDOFF_PENDING: AtomicBool = AtomicBool::new(false);

/// 即使已置位也需发布本次 SQ 更新；只有首次 false→true 的发送者负责敲门。
/// CPU0 先清位再读队头：跨过清位的新一批会得到新的 SGI。
fn request_sleep_handoff(kick: impl FnOnce()) {
    if !SLEEP_HANDOFF_PENDING.swap(true, Ordering::Release) { kick(); }
}

/// # Safety
/// CPU0，IRQ 屏蔽。仅提前硬件闹钟，不取 SQ、不递归执行 tick，也不推迟已有预算。
unsafe fn tighten_primary_sleep_alarm() {
    if let Some(due) = sleep_alarm(0) {
        if let Some(d) = crate::oneshot::tighten_deadline(Some(due), hal::timer::cval()) {
            hal::timer::arm_at(d);
        }
    }
}

/// # Safety
/// CPU0，IRQ 屏蔽。普通 SGI 只读标志，不对每次唤醒做 RMW 或读定时器。
unsafe fn service_sleep_handoff() {
    if SLEEP_HANDOFF_PENDING.load(Ordering::Acquire)
        && SLEEP_HANDOFF_PENDING.swap(false, Ordering::AcqRel)
    {
        tighten_primary_sleep_alarm();
    }
}

/// 启动测试：只替换远端门铃，不更改并行参与门。收方走真实 CNTV 写入路径。
/// # Safety
/// boot CPU0 独占、IRQ 屏蔽，调用者负责保存和恢复定时器。
pub unsafe fn sleep_handoff_kt() {
    assert_eq!(hal::smp::cpu_id(), 0);
    assert!(!hal::smp::par_enabled());
    let mut kicks = 0;
    request_sleep_handoff(|| kicks += 1);
    request_sleep_handoff(|| kicks += 1);
    assert_eq!(kicks, 1);
    service_sleep_handoff();
    assert!(!SLEEP_HANDOFF_PENDING.load(Ordering::Acquire));
}

/// 槽 0 镜像全队最早有限截止，供 CPU0 兜底和各核 tick 快判；其它槽仅覆盖本核。
/// 不代替公开的 nearest_deadline（后者保留 Some(MAX) 与空队的区别）。
#[inline]
pub fn sleep_alarm(cpu: usize) -> Option<u64> {
    let due = TIMED_SLEEPERS.get(cpu)?.due.load(Ordering::Acquire);
    (due != u64::MAX).then_some(due)
}

/// 取 SLEEPQ 锁（含持有位记账）。pub 供 kernel 侧 fastpath 义务④跨窗
///（find→push→fast_wake 同窗，`syscall.rs` 调用方持窗——窗内禁切换故
/// 直切判定在窗外）。
///
/// **位感知退化形（c-2c slice 2a）**：位已置（外层逻辑持有）→ 不物理取、
/// 返 `false`；配对 [`sq_unlock`] 收 `false` 同退化跳过（物理持有归外层）。
/// 2a 全号仍全谱 ⇒ 入口位集恒零 ⇒ 退化支不可达（机制惰性就绪，零行为差）。
pub fn sq_lock() -> bool {
    // SAFETY: 位读当前任务字段；CURRENT 空窗恒 false（照常真取）。
    if unsafe { held_test(HELD_SQ) } {
        return false; // 位已置——外层逻辑持有，物理退化（c-2c slice 2a）
    }
    sq_acquire();
    // SAFETY: 记账位写当前任务字段；CURRENT 空窗由 held_mark 自跳过。
    unsafe { held_mark(HELD_SQ, true) };
    true
}

/// 查询当前任务/执行流是否已持有 SLEEPQ 锁（供跨层析构路径判别锁序）。
#[inline]
pub fn sq_is_held() -> bool {
    // SAFETY: 只读当前任务 held_locks 位；CURRENT 空窗返 false。
    unsafe { held_test(HELD_SQ) }
}

/// 放 SLEEPQ 锁（先清位后放——位与锁恒同窗；`phys=false` 退化窗不触——
/// 配对 [`sq_lock`] 的返回值）。
pub fn sq_unlock(phys: bool) {
    if !phys {
        return; // 退化窗——物理持有归外层
    }
    // SAFETY: 同上。
    unsafe { held_mark(HELD_SQ, false) };
    sq_release();
}

impl SleepQueue {
    /// 按 `wait_deadline` 升序插入；相等插相等段**尾**（同 deadline FIFO——
    /// 先睡先醒，扫描顺序可复现）。
    ///
    /// # Safety
    /// IRQ 屏蔽窗内；`task` 不在 SLEEPQ 上（链接字段均 `None`）且地址稳定。
    unsafe fn insert_sorted(&self, task: NonNull<Task>) {
        let t = task.as_ptr();
        // 入队执法断言（复盘雷 2 残留诊断，同 runqueue link_back 面）：对在队
        // 者重复插入会覆盖写 sleep_prev/sleep_next——非环形链表上直接扬队
        //（被覆盖的旧邻接缝指向失效）。契约「不在 SLEEPQ 上」此前零执法。
        // **单元素例外**（类型注释）：单元素队成员 prev/next 均 None——字段
        // 判据对它失效，须并上「head == 自己」才完整。
        let in_q = (*t).sleep_prev.get().is_some()
            || (*t).sleep_next.get().is_some()
            || self.head.get() == Some(task);
        assert!(!in_q, "sleepq insert: task already in queue");
        // P2-1 键链在队执法（同上 SLEEPQ 面）：对可入链键形，重复插入同样
        // 覆盖写 key_prev/key_next 扬链——判据并上「桶头 == 自己」补单元素
        // 链盲区（非环形链表，同上）；桶号按此刻 wait_obj（入队调用方先定键）。
        let in_kc = key_chainable((*t).wait_obj)
            && ((*t).key_prev.get().is_some()
                || (*t).key_next.get().is_some()
                || (&*addr_of!(KEY_HEADS))[wait_bucket((*t).wait_obj)].get() == Some(task));
        assert!(!in_kc, "key chain insert: task already in chain");
        // P1 等待计数：入队 +1——**先于接线**（见 wait_count_add 注释；与
        // unlink 尾部 -1 对称成窗：窗口期桶只多不少 → 门控只假阳性不漏醒）。
        wait_count_add((*t).wait_obj);
        if (*t).wait_deadline != u64::MAX && (*t).home_cpu != 0 {
            let alarm = &TIMED_SLEEPERS[(*t).home_cpu as usize];
            if (*t).wait_deadline < alarm.due.load(Ordering::Relaxed) {
                alarm.due.store((*t).wait_deadline, Ordering::Release);
            }
            alarm.count.store(alarm.count.load(Ordering::Relaxed) + 1, Ordering::Release);
        }
        // P2 PI 门控计数：入队 +1（wait_signals 此刻已是入睡值——block_
        // current 四写先于本函数；与 unlink 尾部 -1 对称）。
        pi_count_add(
            (*t).wait_obj,
            (*t).wait_signals,
            (*t).pi_inherited,
            (*t).prio_effective,
            (*t).donor_uclamp_floor(),
            (*t).pi_uclamp_min,
        );
        // 从头找第一个 `deadline > 新者` 的节点，插它前面；到尾则插尾。
        let mut cur = self.head.get();
        let before = loop {
            match cur {
                None => break false, // 走到尾 → 插尾
                Some(c) => {
                    if (*c.as_ptr()).wait_deadline > (*t).wait_deadline {
                        break true; // c 是第一个更远者 → 插 c 前
                    }
                    cur = (*c.as_ptr()).sleep_next.get();
                }
            }
        };
        if before {
            // SAFETY: 调用方契约（在队节点有效）；此处以 cur 的 prev/next 接线。
            let n = cur.unwrap_unchecked().as_ptr();
            let prev = (*n).sleep_prev.get();
            (*t).sleep_prev.set(prev);
            (*t).sleep_next.set(cur);
            match prev {
                Some(p) => (*p.as_ptr()).sleep_next.set(Some(task)),
                None => self.head.set(Some(task)),
            }
            (*n).sleep_prev.set(Some(task));
        } else {
            match self.tail.get() {
                Some(old) => {
                    (*old.as_ptr()).sleep_next.set(Some(task));
                    (*t).sleep_prev.set(Some(old));
                }
                None => self.head.set(Some(task)), // 空队 → 新头
            }
            (*t).sleep_next.set(None);
            self.tail.set(Some(task));
        }
        self.len.set(self.len.get() + 1);
        if self.head.get() == Some(task) {
            TIMED_SLEEPERS[0].due.store((*t).wait_deadline, Ordering::Release);
        }
        // P2-1 同键链接线：真键等待者挂键桶链（哨兵/纯睡不入——见 KEY_HEADS
        // 块注）。比较器与上方 SLEEPQ 接线逐字相同（deadline 升序、相等插尾
        // → 同 deadline FIFO）——键链序 = SLEEPQ 序的同键投影，唤醒顺序与
        // 旧全扫零漂移。
        if key_chainable((*t).wait_obj) {
            let head = &(&*addr_of!(KEY_HEADS))[wait_bucket((*t).wait_obj)];
            // 从头找第一个 `deadline > 新者` 的节点，插它前面；全不大于则
            // 插尾（到尾 next=None 自然落尾——无尾指针，桶内 O(同桶)）。
            let mut cur = head.get();
            let mut prev: Option<NonNull<Task>> = None;
            while let Some(c) = cur {
                if (*c.as_ptr()).wait_deadline > (*t).wait_deadline {
                    break; // c 是第一个更远者 → 插 c 前
                }
                prev = Some(c);
                cur = (*c.as_ptr()).key_next.get();
            }
            (*t).key_prev.set(prev);
            (*t).key_next.set(cur);
            match prev {
                Some(p) => (*p.as_ptr()).key_next.set(Some(task)),
                None => head.set(Some(task)), // 空桶/新头
            }
            if let Some(n) = cur {
                (*n.as_ptr()).key_prev.set(Some(task));
            }
        }
    }

    /// O(1) 双向摘除。**不幂等**（非环形链表无法廉价判在队，见类型注释）——
    /// 调用方须确知 `task` 在 SLEEPQ 上；对不在队者调用会扬掉整队（head/tail
    /// 被误清）。`prev`/`next` 为 `None` 合法（队长/队尾——单元素时两者皆
    /// `None` 但在队上，正是无法幂等判定的根源）。
    ///
    /// # Safety
    /// IRQ 屏蔽窗内；`task` 当前在 SLEEPQ 上。
    unsafe fn unlink(&self, task: NonNull<Task>) {
        let t = task.as_ptr();
        let prev = (*t).sleep_prev.get();
        let next = (*t).sleep_next.get();
        match prev {
            Some(p) => (*p.as_ptr()).sleep_next.set(next),
            None => {
                self.head.set(next);
                let due = next.map_or(u64::MAX, |p| (*p.as_ptr()).wait_deadline);
                TIMED_SLEEPERS[0].due.store(due, Ordering::Release);
            }
        }
        match next {
            Some(n) => (*n.as_ptr()).sleep_prev.set(prev),
            None => self.tail.set(prev),
        }
        (*t).sleep_prev.set(None);
        (*t).sleep_next.set(None);
        self.len.set(self.len.get() - 1);
        // P2-1 同键链摘除：真键在队者恒在链上（insert_sorted 接线对称）。
        // 桶号按此刻 wait_obj——字段在入出两点间无写者（P1 计数同论证），
        // 睡眠多轮换键者每轮 block_current 先重写 wait_obj 再入队，逐轮
        // 配对。非环形摘除不幂等（同上 SLEEPQ 契约——调用方确知在队）。
        if key_chainable((*t).wait_obj) {
            let heads = &*addr_of!(KEY_HEADS);
            let kprev = (*t).key_prev.get();
            let knext = (*t).key_next.get();
            match kprev {
                Some(p) => (*p.as_ptr()).key_next.set(knext),
                None => heads[wait_bucket((*t).wait_obj)].set(knext),
            }
            if let Some(n) = knext {
                (*n.as_ptr()).key_prev.set(kprev);
            }
            (*t).key_prev.set(None);
            (*t).key_next.set(None);
        }
        // P1 等待计数：离队 -1——**后于摘线**（wait_obj 此刻仍是入睡时键——
        // 链接字段清空不影响它；与 insert_sorted 入口 +1 对称）。
        wait_count_sub((*t).wait_obj);
        if (*t).wait_deadline != u64::MAX && (*t).home_cpu != 0 {
            let alarm = &TIMED_SLEEPERS[(*t).home_cpu as usize];
            let before = alarm.count.load(Ordering::Relaxed);
            assert_ne!(before, 0, "timed sleeper count underflow");
            // 非最后一个等待者被取消时沿用早闹钟：unlink 仍为 O(1)，不逐项重扫。
            if before == 1 { alarm.due.store(u64::MAX, Ordering::Release); }
            alarm.count.store(before - 1, Ordering::Release);
        }
        // P2 PI 门控计数：离队 -1（wait_obj/wait_signals/pi_inherited 均离
        // 队时值——前两者同 P1 稳定论证，pi = 冻结随行值，配对经重推尾回写）。
        pi_count_sub(
            (*t).wait_obj,
            (*t).wait_signals,
            (*t).pi_inherited,
            (*t).prio_effective,
            (*t).donor_uclamp_floor(),
            (*t).pi_uclamp_min,
        );
    }
}

/// 受控睡眠（4-0）：当前任务挂上 SLEEPQ 等待「`obj` 上出现与 `signals` 相交的
/// 信号」或 `deadline_vct` 超时（`u64::MAX` = 无限等），切走；被唤醒方/超时扫描
/// 摘队入 runqueue、此后被调度切回，返回唤醒原因。
///
/// **调用方须保证 IRQ 屏蔽窗**（SVC 上下文天然满足；内核任务显式 `disable_irq`）
/// ——与 `yield_now` 同款承载不变式（模块注释 Bug 2）。单核屏蔽窗原子 =
/// 「入队+Blocked+切走」不可分割，唤醒方「摘队+Ready+入环」同窗——无丢唤醒/
/// 虚假唤醒（SMP(G2) 重做）。
///
/// **调用方须已验条件不满足**（本函数不验——验条件与入队之间的窗口正是屏蔽窗
/// 要消灭的竞态，条件语义归调用方）；唤醒后**必须重验条件**（Timeout 时条件
/// 可能已真——signal 与到期竞争、先到先摘）。
///
/// **续行时的 IRQ 状态**：屏蔽续行（切回点在唤醒方的屏蔽窗或 IRQ 窗口内）。
/// SVC 语境勿解蔽（eret 自然恢复 SPSR——syscall 主体不可抢占免锁根基）；
/// 内核任务语境续行后自行 `enable_irq`（或走 `yield_now` 出口解蔽）。
pub fn block_current(obj: usize, signals: u64, deadline_vct: u64) -> WakeReason {
    // SAFETY: 调用方契约 = IRQ 屏蔽窗；CURRENT 有效；SLEEPQ 单核顺序访问。
    unsafe {
        assert_preempt_balanced("block_current");
        let cur = current_task();
        // S-3c c-2a：SQ 窗开（义务③「查位+入队同窗」段——等待字段四写 +
        // insert_sorted + rq unlink + 置 Blocked + PI 收尾重推，一体不分割）。
        // 窗内含 pick/RQ 读改（终态 SQ>队列序正确嵌套）；**切点前必闭窗**
        //（下方两路 klock_release_switch 前）——终态「结构锁窗内禁切换」
        // 前瞻。过渡态 KL 全量在手 ⇒ 本窗恒零争用（SLEEPQ_LOCK 注释）。
        let sq_phys = sq_lock();
        // 多核延杀：带标者不睡——死在阻塞入口。查标放在 SQ 窗内（取到 SQ 之后、
        // 队列状态还没动）：标记窗要持 SQ，所以自取到 SQ 那一刻起本任务不可能
        // 再被标，此前标上的此刻必已可见——「带标者不进 SLEEPQ」不靠调用方
        // 持锁的合同，靠这把锁本身。此刻还在环上、没进 SLEEPQ，自退链同自愿
        // 退出。**这是对核 Running 者被标之后最常走的消费点**：它在 EL0 被标，
        // 下一个系统调用若是阻塞的（睡、等、收）就是在这里死。在身的只有 SQ
        // （类位或上面刚取的物理窗）、调用方的类位结构锁与 KL，补全谱包络由
        // 检查点按位分步做——0x37 类（无 KL）补 REAPQ 再取 KL；0x2E 类（KL 在
        // 身）KL 先放、补 REAPQ、再取。登记在册的睡眠钉由自退链代放。
        if kill_flagged_current() {
            kill_current_checkpoint(KillPoint::Block);
        }
        // CP-11（§3.8 机制面）：有限 deadline 按 intent 档 LATE-only 顺延
        //——Wave 2BT 起 per-intent 分级：全局帽 `timer_slack`（bootparams 第三
        // 键）帽住 IntentProfile 表值（LC=0 / IA=10ms / UNSPEC=UTIL=50ms /
        // BG=500ms / MAINT=10s），聚合窗内可延迟。全局帽 0（缺省）= 恒等零
        // 漂移（现役行为逐位不变）。顺延在**入队点一次落定**：下游三臂（idle
        // park 的 arm_at / 忙核授片处的 tighten_deadline / on_irq_tick 的
        // expire 扫描）全读 SLEEPQ 队头 `wait_deadline`——零改动继承顺延值。
        //
        // 形状按门分域（2026-12-10 并流：percpu-slot-index-ship 并入调度道，
        // 两条道各给这一处换过形状——两个函数都留，各自原样管自己那一域）：
        // - **门开**（Wave 2CI：[`crate::tier::timer_coalesce_enabled`]——激进
        //   深睡 / 热严重 / 熄屏 AOD / 电量储备 / 唤醒洪泛任一命中）走
        //   [`crate::intent::timer_slack_defer_for_intent_coalesce`]：同一网格
        //   桶内的零散定时器精确收敛到同一硬件唤醒时刻（省电第二杠杆——唤醒
        //   合并 + 深睡可达）；交互/LC/UNSPECIFIED 三档在 `timer_slack_coalesce`
        //   的 intent 门内恒精确——聚合只作用于 UTILITY/BACKGROUND/MAINT。
        // - **门关**（缺省）走 [`crate::intent::timer_slack_align_for_intent`]
        //  （2026-12-09 smp-sched 道）：slack 量仍是 2BT 的分级口径，形状换成
        //   网格对齐——截止顺延到窗尾所在的网格边界（网格 = 不大于 slack 的
        //   最大二次幂；v2.0 的 `align_deadline_vct`），同一格里的定时器聚到
        //   至多两拍；六档全走（IA 的 10ms 是表值给定的交互聚合窗、LC 表值 0
        //   即 exact），结果不晚于此前精确 `+delta` 形——`+delta` 给每个定时器
        //   加同一个常量，相对散布原样保留，并不聚合。
        // Wave 2CJ：per-task timer slack 覆写位（0x63 timer_set 三元组的
        // slack 槽）——`u64::MAX` = 未覆写（走全局帽/intent 表）；有限值 =
        // 本任务下一次睡眠的显式 slack 帽（LATE-only）。`timer_set` 睡醒
        // 后清回 `MAX`（一次性）。
        let global_slack_ns = if (*cur).timer_slack_ns != u64::MAX {
            (*cur).timer_slack_ns
        } else {
            crate::intent::timer_slack_ns()
        };
        let deadline_vct = if crate::tier::timer_coalesce_enabled() {
            crate::intent::timer_slack_defer_for_intent_coalesce(
                (*cur).intent_effective,
                deadline_vct,
                global_slack_ns,
                hal::timer::cntfrq(),
            )
        } else {
            crate::intent::timer_slack_align_for_intent(
                (*cur).intent_effective,
                deadline_vct,
                global_slack_ns,
                hal::timer::cntfrq(),
            )
        };
        // 填等待描述（唤醒方 wake_matching 的匹配依据）+ 入睡时刻戳（唤醒
        // 遥测环记 block→wake 延迟——`wait_since` 与 deadline 同窗填，无竞态）。
        (*cur).wait_obj = obj;
        (*cur).wait_signals = signals;
        (*cur).wait_deadline = deadline_vct;
        (*cur).wait_since = hal::timer::cntvct();
        (*cur).wakeup.set(WakeReason::Pending);
        // 入 SLEEPQ（升序）+ 出 runqueue 环 + 置 Blocked。Blocked 任务绝不能
        // 留在环上（rotate 会选中它）——RR.dequeue 会置 Exited（语义不符），
        // 故直接 Runqueue::unlink + 手置 Blocked。
        let nn = NonNull::new_unchecked(cur);
        sleepq().insert_sorted(nn);
        // RQ 窗（c-2b，嵌 SQ 窗内——终态 SQ>队列 正序嵌套）：摘环 + 置
        // Blocked + 出选 + 被选者置 Running 同窗（Blocked 落定防本环再选中
        // 入睡者——eligible 只排 Running；Running = 防对核偷取屏障，均须
        // 放锁前落定）。
        let rq_phys = rq_lock();
        rq().unlink(nn);
        // S18（Scheduler v2.0 Wave 0）：阻塞离环后结算 cur 本段已消耗周期并推进
        // last_vct（cur 已离环，rq_prev=None 不触 rq.sum_vruntime，保持 ring_check
        // 精确守恒，同时 cur.vruntime 与 per-CPU util 准确记账且后继不背锅）。
        crate::class::account_switch_out(&mut *cur, rq());
        // Scheduler v2.0 Wave 3+4：阻塞前结清最后运行段并采样 UtilEst，保留周期突发需求。
        let sleep_now = hal::timer::cntvct();
        let sleep_now_ns = hal::timer::ticks_to_ns(sleep_now);
        // 调用方契约 = IRQ 屏蔽窗（见函数头）：本核不迁移，下方 park 臂守卫、
        // park 切出统计与非 park 切入统计共用这一次 cpu_id 读。
        let me = hal::smp::cpu_id();
        let sleep_scale = cpu_run_scale(me);
        // UtilEst「想跑而没跑全」判据：自上次唤醒以来的就绪等待对实跑。本段实跑此刻
        // 尚未入账（`note_switch_prev` 在放 SQ 锁之前才结）——现算并入实跑侧；没盖过
        // 切入戳的段不计（与 `cpu_ticks` 同一口径，诚实少计）。
        let since = (*cur).run_since.load(Ordering::Relaxed);
        let run_now = if since != 0 && sleep_now > since { sleep_now - since } else { 0 };
        let starved = berry_peltface::starved_since_wake(
            (*cur).wake_wait_ticks.load(Ordering::Relaxed),
            (*cur).wake_run_ticks.load(Ordering::Relaxed).saturating_add(run_now),
        );
        (*cur).util.on_sleep(sleep_now_ns, sleep_scale, true, starved);
        (*cur).state = TaskState::Blocked;
        // 4-3b：PI 全图重推——**先于出选**（2026-12-09 smp-sched 道）。新睡眠者
        // 已入队、状态定型，捐赠图在这一刻画完；环上因它而受捐的可运行持有者
        //（形 B——教科书 Mars Pathfinder 形态）要带着新的 `prio_effective` 参加
        // 紧随其后的出选。原先钩子在出选之后才发：入睡刚建立的捐赠边影响不到
        // 这一次 pick，出选按旧 eff 挑了别的任务，被抬的持有者要等后面的 tick
        // 才上核——基线上 `pilat` 探针每跳因此多等几个片，链延迟越过它自己的界。
        // 唤醒一路（`wake_matching` / `expire_timeouts`）本来就是先重推再判直切，
        // 这里同序。SQ 窗内、RQ 窗内（钩子的 `pi_rq_lock` 位感知退化）、IRQ
        // 屏蔽，零分配；写的是 pi / eff 字段，不碰链接。
        note_sleepq_changed();
        // 切走：next = pick（runqueue 空 → idle——idle_loop 已按「SLEEPQ 有货则
        // arm tick 扫超时」改板，睡眠者不会被永睡饿死）。
        let picked: Option<*mut Task> = RR
            .pick_next_filtered(rq(), topo(), cur)
            .map(|n| n as *mut Task);
        if let Some(p) = picked {
            (*p).state = TaskState::Running;
        }
        rq_unlock(rq_phys);
        let next_ptr: *mut Task = match picked {
            Some(p) => p,
            None if me != 0 => {
                // S-2b park 切点（block 形态，真实可达面：CPU1 用户任务入睡后环上
                // 无本核可见货）——PI 重推已在出选前发过（睡眠者集合定型先于
                // 切走），这里只存档 park。被唤醒方摘队入
                // 环后，由 CPU1 park 派发切回本行续行（wakeup 原因在此消费）。
                // **闭窗先于 CURRENT 翻转**（c-2a 排障定谳）：sq_unlock 的
                // held_mark 绑定 CURRENT——翻转后闭窗会把窗主（入睡者）的持有
                // 位清到 park 空态（跳过）= 位终身不清；正常分支同款铁则。
                // 切出侧记账（run_since/cpu_ticks/switches/AMU/util）必须在放 SQ 锁前完成
                // （2026-12-08 smp-sched 道）：sq_unlock(true) 立即把 cur 暴露给对核唤醒
                // （写 cur.util.on_wake 与派发写 run_since/amu_last），放锁后再写构成跨核撞写。
                hal::wake::wake_src_task_ctx();
                note_switch_prev(cur, me, hal::timer::cntvct());
                sq_unlock(sq_phys); // SQ 窗闭（park 切点前 + CURRENT 翻转前）
                set_current(core::ptr::null_mut());
                if (*cur).ttbr0 != 0 {
                    hal::activate_aspace(0, 0);
                }
                bump_switches(); // S-6 ①：递增+打印共享 helper（A12 兑现）
                hal::smp::note_switch_cpu(); // S-5a per-CPU 统计（本核独占写）
                klock_release_switch(cur);
                hal::task::context_switch_release(
                    &raw mut (*cur).ctx,
                    hal::smp::sec_park_ctx() as *const _,
                    &raw const (*cur).on_cpu,
                );
                // 恢复点冲刷本核离场槽（物理锁全放，冲刷恒物理取 REAPQ 锁）。
                // SAFETY: IRQ 屏蔽（调用方契约窗）；结构锁与 KL 均未物理持有。
                departed_flush();
                klock_acquire_switch(cur);
                // <- 被 park 派发切回时续行于此（IRQ 仍屏蔽——调用方契约窗内）。
                return (*cur).wakeup.get();
            }
            None => addr_of_mut!(IDLE_TASK),
        };
        // 4-3b：PI 全图重推已在出选前发过（`(*cur).state = TaskState::Blocked`
        // 之后那一次，2026-12-09 smp-sched 道挪前）——此处不再发。
        // **闭窗先于 set_current 翻转**（c-2a 排障定谳）；且 cur 的切出侧记账与
        // 切换钩子须在 sq_unlock(sq_phys) 之前完成（防止 sq_phys==true 时对核立即
        // 唤醒 cur 撞写 cur.util / amu_last / run_since），next_ptr 的授片与切入侧
        // 记账移至 klock_release_switch + claim_next_on_cpu(next_ptr) 之后（2026-12-08）。
        let sw_cpu = me;
        hal::wake::wake_src_task_ctx();
        note_switch_prev(cur, sw_cpu, hal::timer::cntvct());
        emit_switch_hook(cur, next_ptr, SwitchKind::Block);
        sq_unlock(sq_phys); // SQ 窗闭（CURRENT 翻转前——窗主上下文闭窗）
        set_current(next_ptr);
        // S-6 ① 补数：入睡直切臂（出选有货）旧不计——服务 IPC 蓄睡/唤醒往返
        // 的主干切点，漏计=金丝雀盲区（SMP 稳态 park 臂结构性冷）。
        bump_switches();
        hal::smp::note_switch_cpu(); // S-5a per-CPU 统计（本核独占写）
        activate_if_changed(cur, next_ptr);
        // S-2 E0 舞蹈（草案 §2.3）：SLEEPQ 入队后放锁入睡（睡眠点先放锁 = 持锁者
        // 永不睡眠的执法点；多轮睡眠的重复放/取靠随 Task 位不错配）。
        klock_release_switch(cur);
        // SAFETY: IRQ 已屏蔽（调用方契约）；零锁持有；prev/next 有效、不别名。
        claim_next_on_cpu(next_ptr);
        if next_ptr != addr_of_mut!(IDLE_TASK) {
            (*next_ptr).slice_left = class_of_task(&*next_ptr).grant_cycles_of(&*next_ptr);
            arm_after_grant(next_ptr);
            // 忙核 arm-to-nearest-deadline 件三：新睡眠者刚入 SLEEPQ，无条件收紧至最近
            // 醒源（零锁持有且 CURRENT 已是 next_ptr，须用无位形 retighten_wake_src）。
            retighten_wake_src();
        }
        note_switch_next(next_ptr, sw_cpu, hal::timer::cntvct());
        hal::task::context_switch_release(
            &raw mut (*cur).ctx,
            &raw const (*next_ptr).ctx,
            &raw const (*cur).on_cpu,
        );
        // 恢复点冲刷本核离场槽（物理锁全放，冲刷恒物理取 REAPQ 锁）。
        // SAFETY: 同上；结构锁与 KL 均未物理持有。
        departed_flush();
        // S-2 E0：被唤醒方/超时扫描摘队入 runqueue、此后被 pick 切回，续行于此
        //——位=1（SVC wait 路径）则重取，重验循环回锁内；内核任务位=0 跳过。
        klock_acquire_switch(cur);
        // <- 被唤醒方/超时扫描摘队入 runqueue、此后被 pick 切回，续行于此
        // （此刻 CURRENT==cur，IRQ 仍屏蔽——语义见函数注释）。
        (*cur).wakeup.get()
    }
}

/// 在一个调度决策点读取一致的 CPU 性能画像 `(capacity, thermal_pressure, freq_scale)`。
/// x86 PerfHook 三字段来自同一次 hook 调用；AArch64 取单个性能原子字。
#[inline]
pub(crate) fn cpu_perf_snapshot(cpu: usize) -> (u32, u32, u32) {
    hal::cpu_perf_snapshot(cpu as u32)
}

/// 放置、迁移与失配救援共用本次决策的频域上限；热压只扣一次。
#[inline]
fn placement_capacity(cpu: usize, limits: &crate::dvfs::PlacementLimits) -> u32 {
    let (orig, heat, _) = cpu_perf_snapshot(cpu);
    limits.bound(cpu, orig, berry_balface::effective_capacity(orig, heat))
}

/// 计算指定核当前的频率/容量综合运行尺度（Q10，0..=1024；QEMU 对称满频缺省恒 1024）。
#[inline]
fn cpu_run_scale(cpu: usize) -> u32 {
    let (cap_orig, _thermal_pressure, freq_scale) = cpu_perf_snapshot(cpu);
    // Wave 2AF：热压力由 DVFS 热频率帽派生，同一份降频已体现在
    // freq_scale；运行尺度只折一次，不再乘 cap_factor。
    berry_peltface::run_scale_thermal_once(cap_orig, freq_scale)
}

/// 复用当前决策的有效容量表。只在静态容量相同的情况下再看已注册 EM 域，
/// 没有出现在该掩码中的域无权改变本轮策略。PI 路径无需构建一份数组。
fn asymmetric_at(mut mask: u32, mut cap: impl FnMut(usize) -> u32) -> bool {
    if mask.count_ones() < 2 { return false; }
    let all = mask;
    let first = cap(mask.trailing_zeros() as usize);
    mask &= mask - 1;
    while mask != 0 {
        let cpu = mask.trailing_zeros() as usize;
        if cap(cpu) != first { return true; }
        mask &= mask - 1;
    }
    !crate::em::em_is_symmetric_mask(all)
}

/// 单等待者唤醒内部序列（4-4 抽取）：摘队→置因→入环→唤醒遥测——`wake_matching`
/// 的每匹配者与 fastpath 定点唤醒（[`fast_wake_locked`]）**共用此一处**（「分层不是
/// 特例，不长第二套」——两路唤醒序列一字不差，PI 收尾重推同样经调用方各自
/// 发射 [`note_sleepq_changed`]）。
///
/// # Safety
/// IRQ 屏蔽窗内 + **SQ 锁已持**（c-2a 起两路调用方都在窗内）；`t` 当前在
/// SLEEPQ 上（调用方契约同 `SleepQueue::unlink`——对不在队者调用会扬掉
/// 整队）。
/// F4 wake 重放：任务唤醒时条件性重评选核（SMP-01 §3.4 遗留修，2026-11-16）。
///
/// 设计律（与 [`crate::policy::placement_hint_ungated`] 头注同源）：
/// - **资格门**：只有可跨核任务才进双门——可铺核 ∧ 有地址空间，与偷取
///   滤网同一对判据（`berry_balface::cross_cpu_eligible`）；process 根与
///   无表内核任务恒家核（放置律①④）；
/// - **负载动机迁移**（非能量判据）：触发门 = home 核 util > 80%（1024 归一）；
/// - **容量门**：对核 util < 75%（spare > 25%）才迁——不足则留 home；
/// - **不吃 overutil 让位**（wake 面的触发条件恰是 home 过载——若沿用
///   overutil 门控则重放结构性死火；Linux 平行律：overutil 时 EAS 退场，
///   但 wake 路负载均衡照常工作）；
/// - **防乒乓**：迁移后改写 `home_cpu`（下次 wake 从新 home 出发）；
/// - **单核零改**（`par_enabled` 门控内）；
/// - **无 band 差异**（v1——所有带同等适用；band 感知迁移归后续刀）。
///
/// 返回目标核号（home 或对核）。
/// Wave 2AM：EAS v2 的加法负载读数——**原始工作量**，不是 UClamp 抬升后的
/// 性能/容量底线。`effective_demand()` 是“这个任务至少要多大”，而本核
/// 真实新增占用只有 `raw_demand()`；把前者当加法负载会把 min=400、
/// raw=60 的任务伪报成 400，压垮省电核并虚抬 OPP。
pub fn eas_wake_task_util(t: &Task) -> u32 {
    t.util.raw_demand()
}

/// ktest/探针口：对一个未入环的 Task 跑 `eas_wake_pick`（只读字段与他核负载，不入环、不改归属）。
/// 验亲和在唤醒选核三条返回路径（EAS v2 / F4 迁移 / home）上的一致性。
pub fn eas_wake_pick_kt(t: &Task) -> usize {
    // SAFETY: 只读；eas_wake_pick 不写 *p（归属与时间戳留给拿到 RQ 后的提交点）。
    unsafe { eas_wake_pick(t as *const Task as *mut Task) }
}

unsafe fn eas_wake_pick(p: *mut Task) -> usize {
    let remembered = (*p).home_cpu as usize;
    if !hal::smp::par_enabled() || !berry_balface::cross_cpu_eligible((*p).spread, (*p).ttbr0) {
        return remembered; // 单核和固定归属任务不做 O(N) 扫描；最终入队仍复核生命周期。
    }
    let online = schedulable_cpu_mask();
    // 管家核仍计入 EM 域真实负载，但不可拿它的忙闲状态作迁移触发门。
    let reserved = topo_reserved_mask();
    // CPU 亲和（硬约束）：唤醒选核的候选集同样收窄（`normalize_home_cpu` 会把 remembered 投进
    // 亲和集；交集空回退全集——与 place() 同律）。
    let targets = online & !reserved & if (*p).affinity != 0 { (*p).affinity } else { !0 };
    let targets = if targets == 0 { online & !reserved } else { targets };
    let Some(home) = berry_balface::normalize_home_cpu(remembered, targets) else { return 0 };
    if targets.is_power_of_two() { return home; }
    // EAS 的采样集 = 亲和候选 ∪ 管家核：管家核要进能耗底景（`eas_pick_cpu_v2_limited` 内部剔
    // 它不出选），亲和集外的核**不进采样**——EAS 的域裁剪/能耗计价只在 mask 内比较，从源头
    // 不会选 mask 外（而不是选了再拒）。asym 是机器属性，按全集判。
    let loads = crate::em::CpuLoads::sample(targets | reserved);
    // asym 按**采样集**判（亲和集内的对称性决定走 EAS 还是 F4）：全集判会让 mask 外的 cap=0
    // 把对称机器误判成 asym。
    let asym = asymmetric_at(targets | reserved, |i| loads.caps[i]);
    // Scheduler v2.0 Wave 3+4：真实非对称异构核拓扑（Prime/Big/Mid/Little）走 EAS v2
    // 能量+微架构+UClamp+迟滞感知选核；对称拓扑（含 QEMU virt 双核）走下方既有 F4 双门
    // 路径，100% 零漂移。
    if asym {
        let mut cpu_idle_mask = 0u32;
        let mut bits = targets | reserved; // 与采样集一致（管家核由 EAS 内部剔）
        while bits != 0 {
            let c = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if peer_load(c).0 == 0 {
                cpu_idle_mask |= 1u32 << c;
            }
        }
        let latency_sensitive = (*p).intent_effective == crate::intent::INTENT_LATENCY_CRITICAL
            || (*p).intent_effective == crate::intent::INTENT_INTERACTIVE
            || (*p).prio_effective >= crate::class::PRIO_DEADLINE;
        // Wave 2BO：任务 EPP 性能位进 EAS v2——EppHint::Perf 独立触发 OpenUp
        //（软偏置，不改 uclamp / microarch / 过载回退判序）；Efficiency 缺省
        // false，既有行为零漂移。
        let epp_perf = (*p).epp == crate::task::EppHint::Perf;
        if let Some(target) = crate::em::eas_pick_sampled(
            &loads,
            eas_wake_task_util(&*p),
            (*p).effective_uclamp_min(),
            (*p).uclamp_max,
            (*p).microarch.class(),
            latency_sensitive,
            epp_perf,
            home,
            cpu_idle_mask,
        ) {
            // 亲和（硬约束）：`eas_pick_sampled` 读全集 loads 建域，返回值可能落在 mask 外——
            // 不可直接 return；落在 mask 内才采纳，否则落到下方 F4 路径（其 `targets` 已收窄）。
            if target < berry_balface::PERCPU_SLOTS && berry_balface::affinity_allows((*p).affinity, target) {
                return target; // 归属与时间戳一律留给拿到 RQ 后的提交点。
            }
        }
    }
    // F4 双门单源 berry_balface::wake_migrate_gate（W3-Q87）：触发门
    // home util > 819（80%·1024）+ 容量门对核 util < 768（spare > 25%）
    // ——恰界/判序/防乒乓律 host 钉板在 balface；util 原子读与
    // home_cpu 改写（物理臂）留此壳。
    // 资格门：可跨核（可铺核 ∧ 有地址空间）才进双门——与偷取滤网同一对判据。
    // 律①④在唤醒路上靠它成立（雷册 §A176）。
    // Wave 2BN：多核对称拓扑的目标核选择全域化——`wake_migrate_multi_llc`
    // 在非 home 里取最小 util 者（同 util 取最小核号），不再钉死
    // `1 - home`（16 核上旧式只会看 1 号核）。双核形与旧
    // `wake_migrate_eligible` 逐位等价（balface host 全表对拍钉板）。
    // Wave 2CT（CP-19 llc_mask 消费面首刀）：同 util 平局时**同 LLC 者胜**
    //（`topo_llc_mask(home)` 的 bit i = CPU i 与 home 共享 LLC——EM 域
    let nr = cpu_mask_span(online);
    // 相同的占空比在小核和大核上代表不同工作量。异构回退须用和 EAS
    // 相同的频/容不变工作量去除以有效容量，不能对原始占空比再除一次小核算力。
    let home_llc = topo_llc_mask(home);
    match berry_balface::wake_migrate_multi_llc_cap_online(
        (*p).spread,
        (*p).ttbr0,
        home,
        if asym { &loads.work[..nr] } else { &loads.duty[..nr] },
        &loads.caps[..nr],
        home_llc,
        reserved,
        asym,
        targets, // 候选集 = 亲和收窄版（纯函数内部只在集内选；外层门作纵深）
    ) {
        // 亲和：迁移目标也须在 mask 内；否则不迁（home 已被 normalize_home_cpu 投进亲和集）。
        Some(other) if other < berry_balface::PERCPU_SLOTS
            && berry_balface::affinity_allows((*p).affinity, other) => other,
        _ => home, // 无资格或双门任一不过——不迁（防乒乓/无处可去）
    }
}

unsafe fn wake_one_inner(t: NonNull<Task>) {
    // SAFETY: 契约如上；SLEEPQ 单核顺序访问。
    unsafe {
        let p = t.as_ptr();
        sleepq().unlink(t);
        (*p).wakeup.set(WakeReason::Signaled);
        // Scheduler v2.0 Wave 3+4 + v2.1：记录生产唤醒时刻戳并结清睡眠衰减/更新 UtilEst，
        // 使 eas_wake_pick 读到最新有效算力需求，同时供 note_switch 计录 wake-to-run 延迟。
        let wake_now = hal::timer::cntvct();
        (*p).wake_ts_vct.store(wake_now, Ordering::Relaxed);
        reset_starved_ledger(&mut *p);
        let now_ns = hal::timer::ticks_to_ns(wake_now);
        (*p).util.on_wake(now_ns);
        // F4：wake 重放——条件性重评目标核（原：恒 home_cpu）。
        let cpu = eas_wake_pick(p);
        // 交互带唤醒 → 目标核 DVFS 需求地板短窗上拉（"该爆发时爆发"；窗口内下一次
        // 记账评估即上拉，过期自然回落）。非交互带零开销。
        if crate::intent::wants_wake_boost((*p).intent_effective) {
            crate::dvfs::dvfs_wake_boost(cpu, crate::dvfs::now_ns());
        }
        enqueue_with_kick(&mut *p, cpu); // 置 Ready + 入目标核队入环
        note_wake(p, WakeReason::Signaled);
    }
}

/// 条件方唤醒（4-0）：摘除所有「`wait_obj == obj` 且请求位与 `set_signals`
/// 相交」的睡眠者——置 Signaled、入 runqueue（**不立即抢占**：唤醒方自身不切
/// 换，等 tick/yield 再切；4-3a 起 pick 按 `prio_effective` 出选——被唤醒/
/// boost 者下一轮 pick 自然优先，无优先级抢占点；4-4 fastpath 例外——见
/// [`try_preempt`] 的直切点）。返回唤醒数。**IRQ 屏蔽窗内调用**（signal /
/// 数据到达路径——4-1 起 Event signal、Channel send/recv；4-0 消费者 = boot
/// waker 验收任务）。
///
/// `obj == 0` 非法（0 = 纯 sleep，只能超时自醒）——直接返回 0。纯 sleep 者
/// `wait_signals == 0`，与任何掩码不相交，本就不会被误摘。
///
/// [`WAIT_ANY`] 等待者（wait_many，4-2b）无条件命中任何 `set_signals != 0` 的
/// 唤醒——醒来重验归调用方（哨兵 ≠ 真对象地址，永不与 `obj` 相等，靠谓词的
/// 哨兵分支命中）。
///
/// **b-1 排障定谳（S-3b）**：唤醒面 = 纯广播，**公平/上限绝不进唤醒选择器**。
/// 曾试「按 `wait_since` 到达序醒 1（send/recv 容量配对）」——广播同集合仅
/// 换序即断 CHAIN 链：到达序是**内生量**（唤醒序→入队序→运行序→重睡序→
/// 到达序闭环，选择器零熵），首个被选者永久锁死独占腾出的每个槽（实测
/// user_child 连胜 60/60 轮，pinger/ponger 链 30s 断供）。容量槽公平归
/// 放置面（[`place`] 的 thread/process 切分）与 b-2 偷取迁移，不归唤醒面。
///
/// **S-3c c-2a 起**：全体包 SQ 锁窗（扫描摘队 + PI 收尾一体；窗内
/// `enqueue_with_kick` 的 RQ 手术 = 终态 SQ>队列序正确嵌套）。**c-2b
/// slice 4 起**：本体 = 取放锁薄壳 + 持窗版 [`wake_matching_locked`]（自锁
/// 面：IRQ 生产者「写位+扫描同窗」复用；#[inline] 内联回原指令流）。
///
/// **P1 门控**（per-key 等待计数）：入口先查 [`wait_gate_clear`]——该键
/// 桶 + 哨兵计数双零 ⇒ 队上必无匹配者，O(1) 返回免全扫（无等待者的
/// send/signal 常见场景）；非零（含哈希冲突假阳性）进入扫描，语义不变。
/// **P2-1**（扫描面）：无哨兵时只扫同键链（[`KEY_HEADS`] 键桶——有等待
/// 者的 O(同桶) 替全 SLEEPQ 扫描）；有哨兵退全扫兜底（见
/// [`wake_matching_locked`]）。
pub fn wake_matching(obj: usize, set_signals: u64) -> usize {
    if obj == 0 {
        return 0;
    }
    let phys = sq_lock(); // SQ 窗开（写位+扫描同窗——义务③/④对偶面）
    let n = wake_matching_locked(obj, set_signals);
    sq_unlock(phys); // SQ 窗闭
    n
}

/// [`wake_matching`] 的持窗版（c-2b slice 4 自锁面第三形——IRQ 生产者消费）：
/// **须已持 SLEEPQ 锁**（`sq_lock`）且同窗配对 `sq_unlock`——扫描摘队 + PI
/// 收尾发射一体（与自持窗版同体，仅去取放锁）；窗内禁切换。消费面 =
/// `rx_irq_notify`（F-L2 第三处「IRQ 上下文 SQ 面」）：**写位+扫描同窗**（义务③
/// IRQ 面）——Event 位写与本扫描同一 SQ 窗内原子，防分段后「位已置而队上
/// 无等待者」窗口丢唤醒。`#[inline]` 使自持窗版壳内联回原指令流（icount
/// 等形——slice 1-3 先例同纪律）。
///
/// P1 门控在本版入口（SQ 锁窗内——计数读写点同窗）：[`wait_gate_clear`]
/// 双零即 O(1) 返回 0，免全扫与 PI 钩子发射（队未动）。**P2-1**：门开后
/// 无哨兵（[`WAIT_ANY_WAITERS`] == 0）→ 非哨兵匹配者的键门唯一形是
/// 「obj 相等」，全在键桶链上——只扫同键链（O(同桶) 替 O(全体睡眠者)）；
/// 有哨兵 → 哨兵可命中任意 obj，退全 SLEEPQ 扫描兜底（原路径逐字保留）。
/// **钩子只在真摘了人（n > 0）时发射**：零命中则睡眠者集合未动、捐赠图未变，
/// 重推一遍只会得到同一结果。
#[inline]
pub fn wake_matching_locked(obj: usize, set_signals: u64) -> usize {
    if obj == 0 {
        return 0;
    }
    // P1 门控：该键桶 + 哨兵计数双零 → 队上必无匹配者（谓词键门两形：
    // obj 相等 / WAIT_ANY——计数同两形罩全），O(1) 返回免全扫。判位在
    // SQ 锁窗内（自持窗版壳先取锁后进本体系；持窗直调者同窗）——计数
    // 一读写点同窗，单核屏蔽窗无竞态、SMP 实验态锁交接即发布。假阳性
    // （冲突桶非零）照走下方慢路径，唤醒语义逐字不变。
    if wait_gate_clear(obj) {
        return 0; // 无等待者——队未动，PI 钩子（note_sleepq_changed）免发
    }
    let mut n = 0;
    // SAFETY: 调用方持窗（屏蔽窗等价）；SLEEPQ/KEY_HEADS 单核顺序访问；
    // 遍历中摘除的节点仍有效（调度器拥有其 Box）。
    unsafe {
        if WAIT_ANY_WAITERS.load(Ordering::Relaxed) == 0 {
            // P2-1 主路径：无哨兵 → 匹配集全在键桶链（真键等待者入队即挂
            // 链——KEY_HEADS 块注；冲突桶异键者被谓词键门拒）。摘除走
            // wake_one_inner（SLEEPQ + 键链在 SleepQueue::unlink 同点双摘）。
            let mut cur = (&*addr_of!(KEY_HEADS))[wait_bucket(obj)].get();
            while let Some(c) = cur {
                let t = c.as_ptr();
                cur = (*t).key_next.get(); // 先存 next 再摘（unlink 清键链字段）
                // W3-Q2：谓词单源 berry_wqmatch::matches_wake（键门+位门；
                // b-1 广播不变量 host 钉板面）。手写内联逻辑与此逐字等价。
                let d = berry_wqmatch::WaiterDesc {
                    key: berry_wqmatch::WaitKey::from_raw((*t).wait_obj),
                    wait_signals: (*t).wait_signals,
                };
                if berry_wqmatch::matches_wake(&d, obj, set_signals) {
                    wake_one_inner(c);
                    n += 1;
                }
            }
        } else {
            // P2-1 哨兵兜底：哨兵在队（可命中任意 obj 的唤醒，单键链罩不
            // 住）→ 全 SLEEPQ 扫描，P2-1 前原路径逐字保留（哨兵个位数，
            // 冷路径；纯睡者谓词键门恒 false 不误摘）。
            let mut cur = sleepq().head.get();
            while let Some(c) = cur {
                let t = c.as_ptr();
                cur = (*t).sleep_next.get(); // 先存 next 再摘（unlink 清链接字段）
                // W3-Q2：谓词单源 berry_wqmatch::matches_wake（键门+位门；
                // b-1 广播不变量 host 钉板面）。手写内联逻辑与此逐字等价。
                let d = berry_wqmatch::WaiterDesc {
                    key: berry_wqmatch::WaitKey::from_raw((*t).wait_obj),
                    wait_signals: (*t).wait_signals,
                };
                if berry_wqmatch::matches_wake(&d, obj, set_signals) {
                    wake_one_inner(c);
                    n += 1;
                }
            }
        }
    }
    // 4-3b：摘队完成 = 睡眠者集合定型（离队者冻结 boost、在队者重算捐赠图）。
    // 零命中（n == 0）队未动——钩子免发，与上方门清空返同口径。键桶被异键等待者
    // 占住（散列撞桶）或哨兵在队时，无等待者的唤醒也会走到这里；曾无条件发射，
    // 每次白付一遍 PI 全图重推（ai_demo 的 pong 每次往返有两次结构性零命中唤醒，
    // 撞桶的靴里重推从每往返 3 趟涨到 5 趟；task_waker 的轮询环同理成风暴）。
    if n != 0 {
        // SAFETY: 同上；发射点契约 = SQ 窗内（钩子体 recompute_locked 不自取）。
        unsafe { note_sleepq_changed() };
    }
    n
}

// ---- fastpath/slowpath 分层原语（4-4；`IPC设计.md` §7 检查链的调度侧）----

/// 4-4 fastpath 检查链的 SLEEPQ 侧：找「睡单一对象 `obj` 等与 `signals` 相交
/// 位」的等待者。`Some(t)` = 恰有一个非哨兵匹配者；`None` = 零/多个匹配者，
/// 或队列上任一处存在**位相交**的 [`WAIT_ANY`] 哨兵等待者（哨兵与唤醒位
/// 相交 = wake_matching 也会摘它——单点唤醒的集合 ≠ 全匹配集，一律退
/// slowpath 保两路语义逐条对齐；位不相交的哨兵不在唤醒集内，不挡 fastpath
/// ——b-2 LB 修正：wait_many 收割者常驻挂 TERMINATED 位，若无条件退
/// slowpath，其存活期 = 全系统 send 直切关停，ai_ping 类 poll-0 直切确定
/// 性测试结构必断）。**IRQ 屏蔽窗内调用**（S-2 起锁窗等价：`klock_enter` 先
/// disable_irq 后取锁——KERN_LOCK 窗内 IRQ 必屏蔽，SMP 下另享跨核互斥）；
/// 返回指针仅在**同一窗口内**有效（窗口内无插队——[`fast_wake_locked`] 的
/// 契约）。
///
/// S-3c c-2a 起：**自持窗版**（取放 SQ 锁自包）——消费面 = ktest FAST L0-L4
/// 谓词层直调（boot 屏蔽态零争用，每调用一平衡窗）。生产 fastpath 用
/// [`find_single_waiter_locked`]（义务④跨 find→push→fast_wake 单窗）。
pub fn find_single_waiter(obj: usize, signals: u64) -> Option<NonNull<Task>> {
    let phys = sq_lock();
    let r = find_single_waiter_locked(obj, signals);
    sq_unlock(phys);
    r
}

/// [`find_single_waiter`] 的持窗版：**须已持 SLEEPQ 锁**（`sq_lock`）且整段
/// 使用窗内完成（同窗配对 `sq_unlock` / [`fast_wake_locked`]）——义务④
/// fastpath 的 find 臂。谓词语义与自持窗版一字不差。**P2-1**：无哨兵时
/// 匹配者资格判只扫同键链（[`KEY_HEADS`] 键桶——O(同桶) 替全 SLEEPQ
/// 扫描）；有哨兵（[`WAIT_ANY_WAITERS`] 非零）退全扫（哨兵不入同键链，
/// 位相交挡门判须见全体哨兵——原路径逐字保留）。
pub fn find_single_waiter_locked(obj: usize, signals: u64) -> Option<NonNull<Task>> {
    if obj == 0 || signals == 0 {
        return None;
    }
    let mut found: Option<NonNull<Task>> = None;
    // SAFETY: IRQ 屏蔽窗（调用方契约）；只读遍历、不摘除。
    unsafe {
        if WAIT_ANY_WAITERS.load(Ordering::Relaxed) == 0 {
            // P2-1 主路径：无哨兵 → 哨兵挡门恒空，非哨兵匹配者（键门唯一
            // 形 obj 相等）全在键桶链上——资格判缩到同键链扫描（冲突桶
            // 异键者被谓词键门拒）。
            let mut cur = (&*addr_of!(KEY_HEADS))[wait_bucket(obj)].get();
            while let Some(c) = cur {
                let t = c.as_ptr();
                cur = (*t).key_next.get();
                // W3-Q2：资格判单源 berry_wqmatch（多匹配者挡门——host
                // 钉板面）；与全扫支逐字同构。
                let d = berry_wqmatch::WaiterDesc {
                    key: berry_wqmatch::WaitKey::from_raw((*t).wait_obj),
                    wait_signals: (*t).wait_signals,
                };
                if berry_wqmatch::matches_wake(&d, obj, signals) {
                    if found.is_some() {
                        return None; // 多匹配者 → slowpath（wake_matching 全摘）
                    }
                    found = Some(c);
                }
            }
        } else {
            // P2-1 哨兵兜底：哨兵在队 → 全 SLEEPQ 扫描（原路径逐字保留
            // ——位相交哨兵挡门须见全体哨兵，同键链罩不住）。
            let mut cur = sleepq().head.get();
            while let Some(c) = cur {
                let t = c.as_ptr();
                cur = (*t).sleep_next.get();
                // W3-Q2：资格判单源 berry_wqmatch（哨兵位相交挡门 + 多匹配者
                // 挡门 + b-2 LB 修正「位不相交哨兵不挡」——host 钉板面）。
                // 与 berry_wqmatch::single_waiter 的循环逐字同构（那边返回
                // 下标、这边持有指针）。
                let d = berry_wqmatch::WaiterDesc {
                    key: berry_wqmatch::WaitKey::from_raw((*t).wait_obj),
                    wait_signals: (*t).wait_signals,
                };
                if d.key == berry_wqmatch::WaitKey::Any
                    && (d.wait_signals & signals) != 0
                {
                    return None; // 位相交哨兵在唤醒集内：唤醒集不可约 → slowpath
                }
                if berry_wqmatch::matches_wake(&d, obj, signals) {
                    if found.is_some() {
                        return None; // 多匹配者 → slowpath（wake_matching 全摘）
                    }
                    found = Some(c);
                }
            }
        }
    }
    found
}

/// 4-4 fastpath 定点唤醒：唤醒同窗 [`find_single_waiter_locked`] 找到的唯一
/// 等待者（内部序列与 `wake_matching` 每匹配者共用 [`wake_one_inner`] + 同款
/// 收尾 PI 全图重推）。供 `sys_channel_send` fastpath 调用——检查链命中即
/// 「一次 SLEEPQ 定点查找替代全队列匹配扫描」。
///
/// # Safety
/// `t` 须为**同一 SQ 窗内** `find_single_waiter_locked` 的返回值（窗内无
/// 插队 ⇒ 此刻仍在 SLEEPQ 上）；**SQ 锁已持**（c-2a 起契约——调用方窗内
/// 收尾 `sq_unlock`，窗内禁切换故直切判定在窗外）。
pub unsafe fn fast_wake_locked(t: NonNull<Task>) {
    // SAFETY: 契约如上。
    unsafe {
        wake_one_inner(t);
        note_sleepq_changed();
    }
}

/// 直切类切出点的切出结算（S18；2026-12-08 补到 [`try_preempt`] 与
/// [`on_sgi_resched`]；同批补的还有退出的 [`switch_away_forever_with`]——yield 与
/// block 之外的切出点原先都不结算，被打断者自上一拍以来的那段全记到后继头上：IPC
/// 快径每醒一次高优服务，服务就替发送者背最多一拍）。
///
/// 出选已定、本核真要切走 `cur` 时在 RQ 锁窗内调：把 `cur` 自上一拍以来消耗的周期
/// 结算到它身上并推进本核 `last_vct`——让出者按真实耗时入账（片、vruntime、util、带
/// 配额与预算执法同此入账），后继的首拍不替它背这一段。只在真要切时做：直切判定的
/// 调用量远大于真切的量（每条 fastpath send、每次 SVC 尾都过这里），不切时结算是白跑。
///
/// 结算可能让 `cur` 所在的带首越线，`throttle_all` 把同带更高 eff 的 `next` 一起置位
/// ——刚被限流的成员不派发。返回 `next` 此刻是否仍可出选；不可时这一刀作废，两个任务的
/// 状态已在窗内复原。
///
/// # Safety
/// RQ 锁窗内、IRQ 屏蔽；`cur` 是本核当前任务，`next` 是刚出选者，二者有效、不别名。
unsafe fn settle_direct_switch(
    cur: *mut Task,
    next: *mut Task,
    go: &mut Option<*mut Task>,
) -> bool {
    crate::class::account_switch_out(&mut *cur, rq());
    if (*next).held_locks & (crate::task::HELD_THROTTLE | crate::task::HELD_FROZEN) != 0 {
        (*cur).state = TaskState::Running;
        (*next).state = TaskState::Ready;
        *go = None;
        return false;
    }
    true
}

/// 4-4 直切点（§7「直切投递」，seL4 direct switch 的 v1 形态）：fastpath 唤醒
/// 后调用——若 `pick_next` 出选者 `prio_effective` **严格高于**当前任务，立即
/// 切过去（高优等待者被投递后不必等 tick/yield 才上 CPU——4-0 唤醒「不立即
/// 抢占」在 fastpath 的例外出口）；否则原样返回（同层 FIFO：等/低优先等待者
/// 不因 IPC 插队——4-3a 语义）。返回是否真的发生直切。
///
/// **幻影出选防线（4-6 修）**：先 [`Runqueue::has_eff_above`] 只读探峰——环上
/// 无严格更高者**根本不调 `pick_next`** 再判不切。`pick_next` 不是纯查询：选中
/// 即 `advance_past` 消耗 head 槽位——「出选后不切走」= 幻影出选，游标被白耗
/// 一格。稳态矩阵全员 eff 相同（4-3a 同层）时每条 fastpath send 都幻影消耗一格，
/// 而真实出选（block/yield/tick）只认 head——重复性 IPC 节奏会把真实出选相位
/// 锁死在环上固定节点集，其余节点**结构性饿死**（4-6 实测：echo 服务被饿死
/// 永久冻结——出选:切入 = 29:1，其 client svcmgr 10s 等超时自陷）。
/// 探峰是只读一圈 O(n)，n = 环长；不可能切走时零副作用返回。
///
/// **调用方保证 IRQ 屏蔽窗**（SVC 天然满足；内核任务自行 `disable_irq`）——
/// 协议同 [`block_current`]：可从 syscall 主体中途切走（当前任务留在其内核
/// 栈上的异常帧不动），切回点续行于此、IRQ 仍屏蔽，SVC 语境 eret 自然恢复
/// SPSR。遥测记 `SwitchKind::Preempt`（同 tick 抢占分型；4-4 直切次数另有
/// telemetry 专用计数器区分）。
pub fn try_preempt() -> bool {
    // SAFETY: 契约如上；CURRENT/本核 runqueue 顺序访问。
    // W3-Q59：本判序三门（null 护栏/has_eff_above 探峰〔幻影出选防线〕/
    // 严格更高才切）的纯值域钉板 = berry_dpgface::fastpath（dpg.rs 线1d
    // 消费面锚；探峰过滤谓词 = berry_ringface::eligible 单源直引——零
    // 第二实现）。物理臂（RQ 锁窗/出选/切换舞蹈）留此。
    unsafe {
        assert_preempt_balanced("try_preempt");
        let cur = current_task();
        // ktest 护栏（复盘雷 3）：`sched::init` 前 CURRENT=null——fastpath 若在
        // 手搭睡眠者在队时被走到（ktest 纪律明令禁止、但仅注释执法），下行的
        // has_eff_above 解引用会直接挂死在 boot 期、难归因。null 早退把违约
        // 显形为「无直切」；正常运行期 CURRENT 恒非 null（SVC/IRQ 上下文），
        // 本分支零成本。
        if cur.is_null() {
            return false;
        }
        // IRQ 屏蔽下本核不迁移：锁进出与切换统计共用一次 cpu_id 读。
        let me = hal::smp::cpu_id();
        // S-3b：探峰集 == 出选集（同 eligible 门）；PickFilter 退役改形。
        // 幻影出选防线：环上无严格更高 eff → 必不直切 → 不消耗 head 槽位。
        // RQ 窗（c-2b）：探峰走查 + 出选 + 状态定形同窗（探峰也是环读——
        // 终态无锁走查可读到摘环中的 stale 链接）；切换舞蹈在窗外。
        //
        // W3-Q93（04 机会一② 双圈合一）：旧形「has_eff_above_filtered
        // 探峰一圈（早退）→ true 时 pick_next_filtered 出选二圈」换
        // `pick_next_if_above` 单圈（解冻 → 扫描 → 带门 → 出选三件套）。
        // 语义逐位等价：带门 = 旧探峰谓词的累加器内单源形（ScanAcc::
        // best_eff > v，host 钉板 3000 例对拍）；门假不消耗 head 槽位
        //（幻影出选防线保持）。差异面 = 解冻时序前移（探峰假也解冻，
        // 见 pick_next_if_above 注——解冻面扩大，正确性方向）。
        let phys = rq_lock_of(me);
        let mut go: Option<*mut Task> = None;
        if let Some(next) = RR.pick_next_if_above(rq(), topo(), cur, (*cur).prio_effective) {
            let next_ptr: *mut Task = next;
            if next_ptr != cur && (*next_ptr).prio_effective > (*cur).prio_effective {
                (*cur).state = TaskState::Ready;
                (*next_ptr).state = TaskState::Running;
                go = Some(next_ptr);
            }
        }
        if let Some(next_ptr) = go {
            // S18 切出结算：直切也是切出点（2026-12-08 补齐），真要切才结算。
            // SAFETY: RQ 锁窗内、IRQ 屏蔽；cur / next 有效（见 settle_direct_switch）。
            settle_direct_switch(cur, next_ptr, &mut go);
        }
        rq_unlock_of(me, phys);
        if let Some(next_ptr) = go {
            set_current(next_ptr);
            // S-6 ① 补数：try_preempt 直切臂（fastpath/send 授片切换）旧不计
            //——IPC ping-pong 最热切点，漏计=金丝雀对服务往返结构性失明。
            bump_switches();
            hal::smp::note_switch_cpu(); // S-5a per-CPU 统计（本核独占写）
            activate_if_changed(cur, next_ptr);
            hal::wake::wake_src_task_ctx();
            note_switch_prev(cur, me, hal::timer::cntvct());
            emit_switch_hook(cur, next_ptr, SwitchKind::Preempt);
            // S-2 E0 舞蹈（草案 §2.3）：fastpath/send 授片切换——切前放锁
            //（SVC 语境位=1；bench ping/pong 等内核任务直调位=0 跳过）。
            klock_release_switch(cur);
            // SAFETY: IRQ 已屏蔽；零锁持有；先认领 next_ptr.on_cpu 再独占写 next_ptr。
            claim_next_on_cpu(next_ptr);
            (*next_ptr).slice_left = class_of_task(&*next_ptr).grant_cycles_of(&*next_ptr);
            if arm_after_grant(next_ptr) {
                retighten_wake_src();
            }
            note_switch_next(next_ptr, me, hal::timer::cntvct());
            hal::task::context_switch_release(
                &raw mut (*cur).ctx,
                &raw const (*next_ptr).ctx,
                &raw const (*cur).on_cpu,
            );
            // 恢复点冲刷本核离场槽（物理锁全放，冲刷恒物理取 REAPQ 锁）。
            // SAFETY: 同上；结构锁与 KL 均未物理持有。
            departed_flush();
            klock_acquire_switch(cur);
            // <- 被切回时续行于此（IRQ 仍屏蔽——SVC eret 自然恢复）。
            return true;
        }
    }
    false
}

/// # Safety
/// 持 SQ，或单写者启动自测。调用前已将截止不晚于 now 的项全部摘出。
unsafe fn refresh_alarm_locked(me: usize, now: u64) {
    // 别核已摘掉本核的最小项时也会走到这里。到旧截止只修一次，
    // 在 SQ 内沿全局升序找到第一个同属本核的有限项，避免用过期值反复设臂。
    if me != 0 && TIMED_SLEEPERS[me].due.load(Ordering::Relaxed) <= now {
        let mut cur = sleepq().head.get();
        let mut next = u64::MAX;
        while let Some(p) = cur {
            let t = p.as_ptr();
            if (*t).wait_deadline == u64::MAX { break; }
            if (*t).home_cpu as usize == me { next = (*t).wait_deadline; break; }
            cur = (*t).sleep_next.get();
        }
        TIMED_SLEEPERS[me].due.store(next, Ordering::Release);
    }
}

/// 诊断/探针读面：此刻超时扫描的空闲候选掩码（`TimeoutBatch::sample().idle`——含 SMT 兄弟
/// 互斥与余量门）。x86 SMT 争用探针做 A/B：注册兄弟时忙核的同胞应不在候选里。
pub fn timeout_batch_idle_kt() -> u32 {
    TimeoutBatch::sample().idle
}
/// 仅供启动自测重演远核取消后旧闹钟到期；不摘出等待者、不操作硬件。
pub fn refresh_alarm_kt(cpu: usize, now: u64) {
    assert!(cpu < TIMED_SLEEPERS.len());
    let phys = sq_lock();
    // SAFETY: SQ 锁内只扫描；即使有更早到期项也保留该最早闹钟。
    unsafe { refresh_alarm_locked(cpu, now); }
    sq_unlock(phys);
}

/// 每次超时扫描至多建立一次候选表。SQ 窗内只读各核发布值，不取远核 RQ。
/// 同批给每个空闲物理核至多一次额外投递；余者仍以 home 入队，保留生命周期终检。
struct TimeoutBatch {
    idle: u32,
    spare: [u16; berry_balface::PERCPU_SLOTS],
}

impl TimeoutBatch {
    fn sample() -> Self {
        let mut out = Self { idle: 0, spare: [0; berry_balface::PERCPU_SLOTS] };
        let mut bits = schedulable_cpu_mask() & !topo_reserved_mask();
        let limits = crate::dvfs::PlacementLimits::sample(bits);
        let smt = HAS_SMT.load(Ordering::Acquire);
        let mut occupied = 0u32;
        if smt {
            // 保留、排空中的线程也能占据同胞的物理执行资源。
            let mut owners = reap_target_cpu_mask();
            while owners != 0 {
                let cpu = owners.trailing_zeros() as usize;
                owners &= owners - 1;
                if peer_load(cpu).0 != 0 { occupied |= 1 << cpu; }
            }
        }
        while bits != 0 {
            let cpu = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if smt {
                if occupied & ((1 << cpu) | SMT_PEERS[cpu].load(Ordering::Relaxed)) != 0 { continue; }
            } else if peer_load(cpu).0 != 0 { continue; }
            let duty = crate::util::cpu_util(cpu);
            if duty >= berry_balface::WAKE_SPARE_UTIL { continue; }
            // duty 是占空比，不是工作量。以热压后的有效容量折算空闲部分。
            let cap = placement_capacity(cpu, &limits).min(1024);
            let spare = cap * (1024 - duty) / 1024;
            if spare == 0 { continue; }
            out.spare[cpu] = spare as u16;
            out.idle |= 1 << cpu;
        }
        out
    }

    fn pick(&self, home: usize, need: u32, fast: bool, shared: u32) -> usize {
        let mut bits = self.idle & !(1u32 << home);
        let mut best = None;
        while bits != 0 {
            let cpu = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let spare = u32::from(self.spare[cpu]);
            if spare < need { continue; }
            // 交互或明确性能请求优先最大余量；常规任务选够用的最小余量。
            let key = (if fast { spare } else { 1024 - spare }, shared & (1 << cpu) != 0);
            if best.is_none_or(|(k, _)| key > k) { best = Some((key, cpu)); }
        }
        best.map_or(home, |(_, cpu)| cpu)
    }

    fn committed(&mut self, cpu: usize) {
        self.idle &= !((1u32 << cpu) | SMT_PEERS[cpu].load(Ordering::Relaxed));
    }
}

fn timeout_target(t: &Task, batch: &mut Option<TimeoutBatch>, now_ns: u64) -> usize {
    let remembered = t.home_cpu as usize;
    if !hal::smp::par_enabled() || !berry_balface::cross_cpu_eligible(t.spread, t.ttbr0) {
        return remembered;
    }
    // Draining/Quiesced 已经不接新任务，最终 Offline 交接前也可能超时。
    let targets = schedulable_cpu_mask() & !topo_reserved_mask();
    let Some(home) = berry_balface::normalize_home_cpu(remembered, targets) else { return 0 };
    if targets.is_power_of_two() { return home; }
    timeout_choice(t, home, batch, now_ns, || crate::util::cpu_util(home), || peer_load(home).0 != 0, || {
        let (orig, heat, _) = cpu_perf_snapshot(home);
        crate::dvfs::PlacementLimits::running(home, orig, berry_balface::effective_capacity(orig, heat))
    })
}

fn timeout_choice(t: &Task, home: usize, batch: &mut Option<TimeoutBatch>, now_ns: u64,
                  duty: impl FnOnce() -> u32, occupied: impl FnOnce() -> bool,
                  home_limit: impl FnOnce() -> u32) -> usize {
    if home >= berry_balface::PERCPU_SLOTS || !berry_balface::cross_cpu_eligible(t.spread, t.ttbr0)
        || t.on_cpu.load(Ordering::Acquire) || t.prio_effective >= crate::class::PRIO_DEADLINE
        || crate::tier::runtime_placement_bias() != 0 || crate::tier::timer_coalesce_enabled()
        || matches!(crate::em::sched_mode(), berry_em::SchedProfileMode::UltraSaver)
        || (t.last_mig_ns != 0 && now_ns.saturating_sub(t.last_mig_ns) < 2_000_000)
    { return home; }
    let fast = matches!(t.intent_effective, crate::intent::INTENT_INTERACTIVE | crate::intent::INTENT_LATENCY_CRITICAL)
        || t.epp == crate::task::EppHint::Perf;
    // 低占空比不等于算力够用：带明确性能意图且下限超过本核可达能力的任务，
    // 直接借用本批空闲物理核，避免先落小核再等 tick 救援。空闲低频不是硬上限。
    if duty() <= berry_balface::WAKE_MIGRATE_UTIL || !occupied() {
        if !fast { return home; }
        let floor = t.effective_uclamp_min();
        if floor == 0 || floor <= home_limit() { return home; }
    }
    let plan = batch.get_or_insert_with(TimeoutBatch::sample);
    if plan.idle == 0 { return home; }
    plan.pick(home, t.effective_demand(), fast, topo_llc_mask(home))
}

/// 启动时验证真实超时批次的可分配余量，不向远端投递。
pub fn timeout_spare_kt(cpu: usize) -> u16 {
    assert!(!hal::smp::par_enabled());
    let online = schedulable_cpu_mask();
    let (_, peer_caps, _) = snapshot_peer_loads(online);
    let wake_caps = crate::em::CpuLoads::sample(online).caps;
    assert_eq!(peer_caps, wake_caps, "placement capacity disagrees with EAS");
    let (orig, heat, _) = cpu_perf_snapshot(cpu);
    let running = crate::dvfs::PlacementLimits::running(cpu, orig,
        berry_balface::effective_capacity(orig, heat));
    assert_eq!(running, wake_caps[cpu], "tick capacity disagrees with wake");
    TimeoutBatch::sample().spare[cpu]
}

/// 启动自测：读取真实 RQ/SMT/热压投影，不派发任务，不修改硬件状态。
pub fn timeout_idle_kt(committed: Option<usize>) -> u32 {
    assert!(!hal::smp::par_enabled());
    let mut sample = TimeoutBatch::sample();
    if let Some(cpu) = committed { sample.committed(cpu); }
    sample.idle
}

/// boot 自测：验证生产分支的单核早退、容量筛选和同批次去重；不临时打开并行闸。
pub fn wake_replay_kt(t: &mut Task) {
    assert!(!hal::smp::par_enabled());
    let mut batch = None;
    let home = t.home_cpu as usize;
    // SAFETY: 启动期独占测试任务，par 门关闭，无队列写入。
    assert_eq!(unsafe { eas_wake_pick(t) }, home);
    assert_eq!(timeout_target(t, &mut batch, 10_000_000), home);
    assert!(batch.is_none());
    let mut fixture = TimeoutBatch { idle: (1 << 31) | (1 << 7) | (1 << 3) | 2, spare: [0; 32] };
    fixture.spare[1] = 256;
    fixture.spare[3] = 640;
    fixture.spare[7] = 640;
    fixture.spare[31] = 1024;
    assert_eq!(fixture.pick(0, 256, false, 0), 1);
    assert_eq!(fixture.pick(0, 257, false, 1 << 7), 7);
    assert_eq!(fixture.pick(0, 257, true, 0), 31);
    let mut sample = Some(TimeoutBatch { idle: fixture.idle, spare: fixture.spare });
    let saved_min = t.uclamp_min;
    t.home_cpu = 0;
    t.uclamp_min = 700;
    let choose = |t: &Task, batch: &mut Option<TimeoutBatch>, duty, busy| {
        timeout_choice(t, t.home_cpu as usize, batch, 10_000_000, || duty, || busy,
            || panic!("ordinary wake should not sample a second capacity"))
    };
    assert_eq!(choose(t, &mut sample, 819, true), 0);
    assert_eq!(choose(t, &mut sample, 820, false), 0);
    assert_eq!(choose(t, &mut sample, 820, true), 31);
    t.spread = false;
    assert_eq!(choose(t, &mut sample, 1024, true), 0);
    t.spread = true;
    t.last_mig_ns = 9_000_000;
    assert_eq!(choose(t, &mut sample, 1024, true), 0);
    t.last_mig_ns = 8_000_000;
    assert_eq!(choose(t, &mut sample, 1024, true), 31);
    let saved_epp = t.epp;
    t.epp = crate::task::EppHint::Perf;
    let fast = |t: &Task, batch: &mut Option<TimeoutBatch>, limit| {
        timeout_choice(t, 0, batch, 10_000_000, || 10, || unreachable!(), || limit)
    };
    assert_eq!(fast(t, &mut batch, 700), 0, "exact fit keeps locality");
    assert!(batch.is_none());
    assert_eq!(fast(t, &mut sample, 699), 31, "performance floor beats idle Little");
    sample.as_mut().unwrap().committed(31);
    assert_eq!(fast(t, &mut sample, 256), 0, "no second placement on the committed core");
    t.uclamp_min = 512;
    assert_eq!(fast(t, &mut sample, 400), 3, "Mid fits after Prime was consumed");
    t.last_mig_ns = 9_000_000;
    assert_eq!(fast(t, &mut sample, 256), 0, "cooldown covers capacity rescue too");
    t.epp = saved_epp;
    t.last_mig_ns = 0;
    t.home_cpu = home as u8;
    t.uclamp_min = saved_min;
    fixture.committed(31);
    assert_eq!(fixture.pick(0, 700, true, 0), 0);
    assert_eq!(fixture.pick(0, 500, true, 0), 3);
}

/// SLEEPQ 超时扫描（`on_irq_tick` 开头调；tick 粗粒度扫描——忙核 arm-to-
/// nearest-deadline 起唤醒时刻已 oneshot 精确（oneshot 收紧律），本扫描只
/// 负责摘队）。升序队列头未到期即早停（空队近零开销）。**返回是否摘出过
/// 到期者**（忙核超时唤醒出口检查点的门——见 on_irq_tick 收消费点）。
/// S-3c c-2a 起：全体包 SQ 锁窗（扫描摘队 + PI 收尾一体；IRQ 语境调用 ⇒
/// 同核重入不可能——窗纪律见 `SLEEPQ_LOCK`）。
///
/// # Safety
/// IRQ 屏蔽窗内（on_irq_tick 调用）。
unsafe fn expire_timeouts() -> bool {
    let now = hal::timer::cntvct();
    let me = hal::smp::cpu_id();
    // 本核新增有限等待者必经 block_current 重新设臂。远核新入队由其本地时钟
    // 保证；各核已因其它原因醒来仍可协助摘取全局过期项。
    if TIMED_SLEEPERS[0].due.load(Ordering::Acquire) > now
        && (me == 0 || TIMED_SLEEPERS[me].due.load(Ordering::Acquire) > now)
    {
        return false;
    }
    let phys = sq_lock(); // SQ 窗开
    let mut batch = None;
    let mut popped = false;
    loop {
        let Some(h) = sleepq().head.get() else { break };
        if (*h.as_ptr()).wait_deadline > now {
            break; // 头未到期 → 后面更远，早停
        }
        // 摘头 → Timeout → 入 runqueue（enqueue 置 Ready）。
        let t = h.as_ptr();
        sleepq().unlink(h);
        (*t).wakeup.set(WakeReason::Timeout);
        (*t).wake_ts_vct.store(now, Ordering::Relaxed);
        reset_starved_ledger(&mut *t);
        let now_ns = hal::timer::ticks_to_ns(now);
        (*t).util.on_wake(now_ns);
        let target = timeout_target(&*t, &mut batch, now_ns);
        // 唤醒 boost（切片 14）此前只挂在信号唤醒（wake_one_inner）：超时唤醒——vsync/帧截止/
        // 动画节拍，正是合成器的醒来方式——从不抬频，首帧照旧在低 OPP 上跑。同一挂点补齐：
        // 交互意图 → 目标核 60ms 需求地板（x86 WAKE-BOOST 探针以超时唤醒钉住此路径）。
        if crate::intent::wants_wake_boost((*t).intent_effective) {
            crate::dvfs::dvfs_wake_boost(target, now_ns);
        }
        let committed = enqueue_with_kick(&mut *t, target);
        // 只消费最终目标。远端发布后不回读任务的 home_cpu。
        if let Some(plan) = &mut batch { plan.committed(committed); }
        note_wake(t, WakeReason::Timeout);
        popped = true;
    }
    refresh_alarm_locked(me, now);
    // 只有本核真的摘出等待者时，捐赠图才发生变化。多核同拍不让空扫描者
    // 再次持 SQ → RQ → KL 重推同一图，也不触碰其他核刚留下的优先级快照。
    if popped { note_sleepq_changed(); }
    sq_unlock(phys); // SQ 窗闭
    popped
}

// ---- PI 图推导支撑原语（4-3b；消费者 = `kernel/src/pi.rs`，图语义在那侧）----

/// 遍历全局 SLEEPQ 上所有睡眠者（head → tail）。**调用契约**：IRQ 屏蔽窗内
/// （block/wake/syscall 尾路径天然满足；S-2 起锁窗等价——`klock_enter` 先
/// disable_irq 后取锁，KERN_LOCK 窗内 IRQ 必屏蔽、SMP 下另享跨核互斥）；回调
/// 中不得改动任何任务的睡眠链接字段（`sleep_prev`/`sleep_next`——遍历中
/// 接线会扬队）、不得 block/wake。
/// 只读字段或写 `pi_inherited`/`prio_*` 等非链接字段安全（PI 重推的用法）。
pub fn for_each_sleeper(mut f: impl FnMut(&mut Task)) {
    // SAFETY: 契约如上；SLEEPQ 单核顺序访问；摘除中的节点由调度器拥有。
    unsafe {
        let mut cur = sleepq().head.get();
        while let Some(n) = cur {
            let t = &mut *n.as_ptr();
            cur = t.sleep_next.get(); // 先存 next 再交给回调（回调可能改其它字段）
            f(t);
        }
    }
}

/// [`for_each_sleeper`] 的裸指针形（2026-12-09 smp-sched 道）：遍历 SLEEPQ 时只把
/// `NonNull<Task>` 交给回调而不让外层 `&mut Task` 活跨回调体——供 `kernel/src/pi.rs::
/// propagate_full` 外层读完 donor 即结束短共享借用，再嵌套调 `for_each_sleeper` 写 cand，
/// 消除同节点同时存在两枚 `&mut Task` 的 Rust 别名 UB。
pub fn for_each_sleeper_ptr(mut f: impl FnMut(NonNull<Task>)) {
    // SAFETY: 同 `for_each_sleeper`（SQ 锁 + IRQ 屏蔽窗内；仅读链接字段推进）。
    unsafe {
        let mut cur = sleepq().head.get();
        while let Some(n) = cur {
            cur = (*n.as_ptr()).sleep_next.get();
            f(n);
        }
    }
}

/// PI 重推 RQ 窗（4-3b PI 形 B——runnable 受捐盲区收口）：位感知取**本核**
/// runqueue 锁，返回 `phys` 配对 [`pi_rq_unlock`]。
///
/// 调用契约 = `kernel/src/pi.rs::recompute_locked` 语境：**SQ 锁已持 + IRQ
/// 屏蔽窗内**。锁序 = 终态七层冻结序（SQ>队列>REAPQ>表，KL 最内）的升序
/// 前缀 SQ→RQ（`klock_release_switch` 注 / arch `kern_lock` SVC 类注）；
/// **KL 子窗（表读面）必须晚于本窗开启、早于本窗闭合**——KL 取用点一律
/// 结构先取 KL 后取（kern_lock.rs `SVC_CLASS_SQ_RQ` 注），持 RQ 取 KL 合法
/// （升序），持 KL 取 RQ 违序（本窗永不制造）。SVC 窗入口已预取结构位的
/// 发射面（wait/send 族 0x2E / thread_sleep 0x0E / kill 全谱——入口恒持
/// 完整 SQ+RQ0+RQ1）经位感知退化免物理取放——热路径零新增锁活动；
/// IRQ/tick 与 ktest/boot 窗真取（RQ 窗恒 IRQ 屏蔽 ⇒ 被打断者必不在 RQ
/// 窗内，无同核重入；KL 子窗的 `kl_held` 同核退化另兜「打断 KL 持有者」
/// 形态）。窗内禁切换（recompute 无切点——切点前必放纪律自动满足）。
pub fn pi_rq_lock() -> bool {
    // SAFETY: 契约如上（SQ 窗内 IRQ 已屏蔽；本核号分诊）。
    unsafe { rq_lock() }
}

/// 配对 [`pi_rq_lock`]（`phys=false` 退化窗不触——物理持有归外层，语义同
/// [`sq_unlock`]/`rq_unlock_of`] 的退化跳过）。
pub fn pi_rq_unlock(phys: bool) {
    // SAFETY: 同上。
    unsafe { rq_unlock(phys) }
}

/// 遍历**本核** runqueue 环上全部 runnable 任务（head → 一圈；
/// `lazy_unthrottle_deadlines` 同款环形走查——Running 常驻环（cur-in-ring）、
/// IDLE 恒不在环，环成员 = 全体本核 runnable）。**调用契约**：
/// [`pi_rq_lock`] 窗内（环结构稳定）；回调中不得改动 `rq_prev`/`rq_next`
/// （遍历中接线会扬环）、不得出/入环、不得 block/wake（同
/// [`for_each_sleeper`] 契约面）——只读字段或写 `pi_inherited`/`prio_*`
/// 等非链接字段安全（PI 重推的用法）。SMP 残留：只罩**本核**环（对核环
/// 持有者收口需远核 RQ 锁，v2 议）。
pub fn for_each_runnable(mut f: impl FnMut(&mut Task)) {
    // SAFETY: 契约如上；调用方持本核 RQ 锁（走查期间无并发出/入环）；
    // 环上任务均调度器拥有（pick_next 扫描同款不变式）。
    unsafe {
        let head = rq().head();
        let mut cur = head;
        while let Some(c) = cur {
            let t = &mut *c.as_ptr();
            cur = t.rq_next.get(); // 先存 next 再交回调（回调只写非链接字段）
            f(t);
            if cur == head {
                break; // 环回起点 → 一圈完成
            }
        }
    }
}

/// 遍历在役任务：SLEEPQ 头→尾，再按持锁核号升序遍历 RQ 和未落队的迁移槽。
/// 面 = Blocked+Ready+Running 全体在役（cur-in-ring 不变式：Running 常驻
/// 环、IDLE 恒不在环）；Exited（REAPQ 瞬态）与 idle/park 语境（无 TCB）
/// 结构性不在面。
///
/// **调用契约**：全谱包络内——在线环全持的 RQ 类 SVC 窗（[`svc_window`]
/// 入口按 [`envelope_mask`] 升序全取 Online 和 Draining 环；如 0x84 op=4
/// SVC 入口 SQ_RQ_TABLE 预取形或等价）＋ IRQ 屏蔽；回调只读（禁改链接字段
/// `sleep_prev`/`sleep_next`/`rq_prev`/`rq_next`、禁出/入队/入环、禁
/// block/wake——[`for_each_sleeper`] 契约面）。
pub fn for_each_inflight_task(mut f: impl FnMut(&Task)) {
    // SAFETY: 契约如上——三并集锁窗内走查期间无并发出/入队；先存 next
    // 再交回调（§A136 环终止先存 next；回调只读不改链接）。
    unsafe {
        // SLEEPQ 头→尾。
        let mut cur = sleepq().head.get();
        while let Some(c) = cur {
            let t = c.as_ptr();
            cur = (*t).sleep_next.get();
            f(&*t);
        }
        let mut scan = rq_scan_mask();
        while scan != 0 {
            let cpu = scan.trailing_zeros() as usize;
            scan &= scan - 1;
            let head = rq_of(cpu).head();
            let mut cur = head;
            while let Some(c) = cur {
                let t = c.as_ptr();
                cur = (*t).rq_next.get();
                f(&*t);
                if cur == head {
                    break; // 环终止
                }
            }
            // 全谱包络阻止源摘环、目的入环与回滚；迁移槽中的任务只出现一次。
            let transit = STEAL_TRANSIT[cpu].load(Ordering::Acquire);
            if !transit.is_null() { f(&*transit); }
        }
    }
}

/// 把 `t` 链到本核 runqueue 环尾。**ktest 手搭 runnable 者专用**（生产路径
/// 一律走 class enqueue/`enqueue_with_kick`——本函数不置 Ready、不路由）。
/// 契约同 `Runqueue::link_back`：IRQ 屏蔽窗内、`t` 不在任何环上（链接字段
/// 均 `None`）且地址稳定（ktest `Box::leak`）；各账本（len/Σvruntime/
/// DL_ON_RING/机会五③密度两槽）经结构原语层入账——ring_check/integrity
/// 金丝雀对账不漂移。
pub fn rq_insert_kt(t: &mut Task) {
    // SAFETY: 契约如上；ktest 单核屏蔽窗（sched::init 前，环空零争用）。
    unsafe { rq().link_back(core::ptr::NonNull::from(t)) };
}

/// 把 `t` 摘出本核 runqueue 环（ktest 清理专用；不在环上幂等返回——同
/// `sleepq_unlink` 的清面定位）。账本出账同经结构原语层，与插入配对。
pub fn rq_unlink_kt(t: &mut Task) {
    // SAFETY: 同上。
    unsafe { rq().unlink(core::ptr::NonNull::from(t)) };
}

/// 机会五③密度账本化（2026-11-19）ktest 面：对给定（本地）Runqueue 做带档
/// 重登——[`Runqueue::density_reclass`] 的跨 crate 出口（pub(crate) 面
/// kernel/ktest 不可达；生产唯一调用者 = [`intent_settle_current_ext`]
/// 锁包臂）。ktest 本地环单线程窗（timer/IRQ 未启）——RQ 锁契约的串行
/// 等价。与 TCB 档位写**成对**使用（settle 锁包的本地环镜像：只调其一
/// 即账本与走查漂移——DENS 族 D-3 钉的病理面）。
pub fn density_reclass_kt(rq: &Runqueue, from: u8, to: u8) {
    rq.density_reclass(from, to);
}

/// 机会五③密度账本化（2026-11-19）ktest 面：对给定（本地）Runqueue 走查
/// 密度真值——[`Runqueue::dens_on_ring_walk`] 的跨 crate 出口（生产消费
/// 面 = `integrity_check` 金丝雀与 `Runqueue::resync_density` 重数）。
pub fn dens_on_ring_walk_kt(rq: &Runqueue) -> (usize, usize) {
    rq.dens_on_ring_walk()
}

/// 机会五③密度账本化（2026-11-19）ktest 面的 S5-c 姊妹口：对给定（本地）Runqueue
/// 走查在环 deadline 任务真值——[`Runqueue::dl_on_ring_walk`] 的跨 crate 出口
///（调度审计 S03 钉板：三处生产环走查同吃 `RING_WALK_CAP`，ktest 逐处走到）。
pub fn dl_on_ring_walk_kt(rq: &Runqueue) -> usize {
    rq.dl_on_ring_walk()
}

/// Wave 2AI ktest 面：读指定核 runqueue 的 misfit 账本当前值——
/// PI 侧路置位/清位与 `update_v2_signals` 同账本的执法读口。
pub fn misfit_count_kt(cpu: usize) -> usize {
    // SAFETY: cpu ∈ {0,1}（ktest 手搭双核形态）；本函数只读原子字，
    // 不物化跨槽引用。
    unsafe { rq_of(cpu).misfit_count() }
}

/// Scheduler v2.0 Wave 3+4：跨簇 PI 算力抬升与算力失配（misfit）上迁踢核。
///
/// 仅在非对称异构拓扑（`!crate::em::em_is_symmetric()`）下生效；对称拓扑直接短路
/// 零漂移。当可跨核任务（`spread && ttbr0 != 0`）的有效 UClamp 下限超过其归属核当前
/// 有效算力容量时，置位 `misfit_up`（Release）并在归属核为远核且 SMP 参与门开启时发
/// `SGI_RESCHEDULE` 触发重调度。
///
/// Wave 2AI：PI 侧路置位/清位并入 misfit 账本单源——`swap` 形与
/// `update_v2_signals` 完全同构；boost 回落（`pi_uclamp_min` 撤销/重推清零）
/// 不再留下永久置位的 flag 与漏账。
pub fn kick_if_misfit_or_pi_boost(t: *mut Task) {
    if t.is_null() {
        return;
    }
    // SAFETY: 调用方保证非空 `t` 指向调度器拥有的稳定 Task（Box::leak）。
    let (eligible, uclamp_min, home_cpu, on_ring) = unsafe {
        let task = &*t;
        (
            berry_balface::cross_cpu_eligible(task.spread, task.ttbr0),
            task.effective_uclamp_min(),
            task.home_cpu as usize,
            task.rq_prev.get().is_some(),
        )
    };
    if home_cpu >= berry_balface::PERCPU_SLOTS { return; }
    // off-ring 只更新标记，link_back 将在真正入队时计入相应 RQ。
    // 固定归属任务不参与跨核救援。
    if !eligible { return; }
    let online = schedulable_cpu_mask();
    let fits_badly = uclamp_min != 0 && online & (1 << home_cpu) != 0 && online.count_ones() > 1 && {
        let limits = crate::dvfs::PlacementLimits::sample(online);
        let cap_eff = placement_capacity(home_cpu, &limits);
        uclamp_min > cap_eff && asymmetric_at(online, |c| {
            if c == home_cpu { cap_eff } else { placement_capacity(c, &limits) }
        })
    };
    let changed = unsafe { (*t).misfit_up.swap(fits_badly, Ordering::AcqRel) } != fits_badly;
    if !changed || !on_ring { return; }
    misfit_count_add(home_cpu, if fits_badly { 1 } else { -1 });
    if fits_badly && home_cpu != hal::smp::cpu_id() && hal::smp::par_enabled() {
        // SAFETY: 当前归属核刚进入失配态；不要为同一条件反复触发重调度。
        unsafe {
            hal::gic::send_sgi(hal::gic::SGI_RESCHEDULE, hal::gic::SgiTarget::List(1u32 << home_cpu));
        }
    }
}

/// 重算 `t` 的有效优先级（4-3b 统一合成公式）：
/// `prio_effective = max(prio_base + 策略权重, pi_inherited)`——与 pick 侧
/// [`crate::policy::apply`] 同公式（两写入者不互踩）。调用面 = PI 重推尾趟
/// （SLEEPQ 在队者 + 本核在环者——形 B 起环上也刷，boost 落进 effective
/// 才被 pick 消费）；runnable 者的 P2 门闭窗无重推 = 冻结值随行（见
/// [`Task::pi_inherited`]）。
pub fn refresh_effective(t: &mut Task) {
    // Wave 0 W0-7 实时调度护栏：与 policy::apply 同律，Deadline 任务免受策略负权重拉低。
    if crate::class::is_deadline(t) {
        t.prio_effective = t.prio_base.max(t.pi_inherited);
        return;
    }
    let w = crate::policy::weight_of(t);
    t.prio_effective = (t.prio_base + w).max(t.pi_inherited);
    if t.state != TaskState::Blocked {
        kick_if_misfit_or_pi_boost(t as *mut Task);
    }
}

/// 入队前置判据（ktest RING3 直测用；生产执法 = `SleepQueue::insert_sorted`
/// 入口 assert 同一判据）：`sleep_prev`/`sleep_next` 均 `None` **且** 自己
/// 不是队头——单元素队成员两字段均 None（`SleepQueue` 类型注释），字段判据
/// 单用对它失效。
pub fn sleepq_insertable(t: &Task) -> bool {
    // SAFETY: 只读全局 SLEEPQ head（单核顺序；ktest 在 init 前读 const 初值）。
    let is_head = unsafe { sleepq().head.get() == Some(core::ptr::NonNull::from(t)) };
    !(t.sleep_prev.get().is_some() || t.sleep_next.get().is_some() || is_head)
}

/// 把 `t` 按 deadline 升序压入全局 SLEEPQ。**ktest 手搭睡眠者专用**（生产
/// 路径一律走 [`block_current`]——本函数不切走、不置 Blocked）。契约同
/// `SleepQueue::insert_sorted`：IRQ 屏蔽窗内、`t` 不在队（链接字段均
/// `None`）且地址稳定（ktest `Box::leak`）。
pub fn sleepq_insert(t: &mut Task) {
    // SAFETY: 契约如上。
    unsafe { sleepq().insert_sorted(NonNull::from(t)) };
}

/// 把 `t` 摘出全局 SLEEPQ（ktest 清理专用）。**不幂等**——对不在队者调用会
/// 扬队（`SleepQueue::unlink` 注释）；调用方须确知 `t` 在队。
pub fn sleepq_unlink(t: &mut Task) {
    // SAFETY: 契约如上。
    unsafe { sleepq().unlink(NonNull::from(t)) };
}

/// 用户任务致死计数只读访问（G1.5 watchdog 断言用；A12 原子化）。
pub fn user_kills() -> u64 {
    USER_KILLS.load(Ordering::Relaxed)
}

/// 最近被杀用户任务名只读访问（watchdog 断言「杀对了人」用；空串 = 尚无杀）。
/// A12：ptr/len 对组装（len 的 Acquire 保证见到 ptr 的新值——见 LAST_KILLED_*）。
pub fn last_killed() -> &'static [u8] {
    let len = LAST_KILLED_LEN.load(Ordering::Acquire);
    if len == 0 {
        return b"";
    }
    let p = LAST_KILLED_PTR.load(Ordering::Relaxed) as *const u8;
    // SAFETY: 指针源自 Task.name（&'static 字面量），写后永不失效；len 与该
    // 指针同源成对写入（Release/Acquire 定序）。
    unsafe { core::slice::from_raw_parts(p, len) }
}

/// 环/SLEEPQ 完整性周期走查（复盘雷 2 残留诊断）：环分裂成「头可达活圈 +
/// 孤儿段」对 pick 完全不可见——smoke 标记全部分裂前打完，30s 长跑五任务
/// 静默失联由此漏网。本检查对账：①runqueue 走查步数 == len 记账
/// （步数 < len = 孤儿段；到帽 = 断链）；②SLEEPQ 链走计数 == len 记账；
/// ③（机会五③密度账本化，2026-11-19）per-RQ 密度两计数 == 本环走查真值
/// （双边等式——见循环内注）；④（Wave 2AE）per-RQ misfit 计数 == 本环
/// 走查真值（双边等式——失配拉取门的账本执法）。
/// 消费点 = `on_irq_tick` 金丝雀分支（随 [`bump_switches`] 时间节流到期——
/// 金丝雀时间节流刀（2026-11-19）起全局 ≤1 次/周期；O(n) 极小）与 ktest。
/// **零分配、成功路径零输出**；违约即 panic 带时刻响亮失败（失败路径才
/// 格式化）。调用契约：IRQ 上下文（环/队变更屏蔽窗的串行等价）。
fn integrity_check() {
    // S-3c slice 3-1a 分窗走查（拆解勘误同刀）：原 KL 串行裸走查是侦察
    // 「全域最后一位 KL-only 读者」论漏数的**第二位**——0x37 降档免 KL 后
    // 其 block/wake 的 SQ/RQ 写与本对账走查失去共同串行化点（§A113 读者
    // 面：对账撕读 = assert 假火 = 内核 fatal，读者面随降档同刀收口）。
    // **裸物理窗而非位感知退化对**：调用点在 set_current(next) 之后、
    // context_switch 之前——current=next 义务位置位而物理锁未重取（重取
    // 在 next 自身续行点），位在此说谎；被抢占者持锁 ⟂ 可抢占（屏蔽窗
    // 矛盾律）⇒ 本核无自持，裸取无自死锁。三窗独立开闭无嵌套（3-1b ③
    // 终态形提前落定——KL 剥离后本面零改）。
    // SAFETY: IRQ 上下文（调用方保证——KL 窗内 + 屏蔽窗）；只读走查 +
    // Cell 记账读；窗内禁切换（对账两读同窗一致）。
    unsafe {
        // S-3b：双队列各自走查对账（per-CPU 分诊后账面 = 每核独立环 + 全局
        // SLEEPQ 三段；孤儿段形态对 pick 不可见，只有记账对账显形）。恒走查
        // 两槽——未参与核槽恒空环（walk 0 == len 0 恒过，零成本）。
        for cpu in 0..berry_balface::PERCPU_SLOTS {
            rq_acquire(cpu);
            let steps = rq_of(cpu).ring_check();
            let want = rq_of(cpu).len();
            // S5-c 计数门对账（计数 vs 真扫）：本环真扫 DL 数不得高于全局
            // 账本——**单边**断言（多计合法：ktest 本地环 / on-ring 降带只
            // 增不减；漏计是危险向 = 门会跳过需要的解冻扫描，须响亮失败）。
            // 真扫与账本读**同锁窗**：本环成员的 link/unlink+记账在本队列
            // RQ 锁下整体落定（锁全序），窗外读会被随后摘环的 fetch_sub
            // 打穿（走查见 1 → 摘线减账 → 读到 0 = 假火）；跨核在途迁移
            // （对核已 unlink、本核未 link）不在本环走查集也不在账本——
            // 单边断言对在途态免疫。
            let dl_walk = rq_of(cpu).dl_on_ring_walk();
            let dl_ledger = crate::runqueue::dl_on_ring();
            // 机会五③密度账本对账（2026-11-19）：本环走查真值 vs per-RQ
            // 两计数 load——**双边等式**（与上 DL 单边不同：per-RQ 账本环
            // 私有，无 ktest 本地环污染源——DL 单边理由不适用；settle 锁包
            // 后一切 intent 写点在本队列 RQ 锁窗内 ⇒ 同窗双读必恰等；跨核
            // 在途偷取〔对核已 unlink、本核未 link〕两环两账同缺席——
            // per-ring 断言免疫；两向响亮 = 漏登/漂移即捕获，含下溢回绕
            // 巨值形——等式比较对回绕值恒假）。读须**同锁窗**（同上 DL
            // 论证：窗外读会被随后的入/出账打穿 = 假火）。
            let (dens_walk_i, dens_walk_u) = rq_of(cpu).dens_on_ring_walk();
            let dens_ledger = (rq_of(cpu).int_count(), rq_of(cpu).util_count());
            let misfit_walk = rq_of(cpu).misfit_on_ring_walk();
            let misfit_ledger = rq_of(cpu).misfit_count();
            rq_release(cpu);
            assert!(
                steps == want,
                "integrity: cpu{} ring walk {} != len {} (orphan segment or broken links)",
                cpu,
                steps,
                want
            );
            assert!(
                dl_walk as u32 <= dl_ledger,
                "integrity: cpu{} ring has {} deadline tasks but DL_ON_RING ledger {} \
                 (under-count: unthrottle gate would skip needed scans)",
                cpu,
                dl_walk,
                dl_ledger
            );
            assert!(
                dens_ledger == (dens_walk_i, dens_walk_u),
                "integrity: cpu{} density ledger {:?} != walk ({}, {}) \
                 (missed density_reclass? resync_density after direct intent writes)",
                cpu,
                dens_ledger,
                dens_walk_i,
                dens_walk_u
            );
            assert!(
                misfit_ledger == misfit_walk,
                "integrity: cpu{} misfit ledger {} != walk {} \
                 (missed flag transition accounting? resync_misfit after direct flag writes)",
                cpu,
                misfit_ledger,
                misfit_walk
            );
        }
        sleepq_check();
    }
}

/// SLEEPQ 链走查对账（自 [`integrity_check`] 的 SLEEPQ 段抽出——行为零变化；
/// 调度审计 S03 钉板的 ktest 直调口）：从 head 沿 `sleep_next` 走到尾计步数，
/// 每访一个节点即执法 [`crate::runqueue::RING_WALK_CAP`]（成环/断链死循环在帽处
/// 响亮失败），SLEEPQ 锁窗内对账「步数 == len」。返回步数（== 队长）。调用契约
/// 同 [`integrity_check`]：屏蔽窗内（IRQ 上下文或 ktest 单线程窗）、窗内禁切换。
/// 常驻不变量读面：每个可调度 cpu 的运行队列 `len` 计数必须等于走环数点（帽 4096 步）。
/// 返回 (不一致的 cpu 数, 走过的任务总数)。刀 15 实测过一次 len=2/环空的"不同步"——后来证实
/// 是帧分配器把 .bss 尾页发出去了（静态被清零），不是环逻辑；留作启动末尾的自检，任何架构
/// 上这个等式破了都值得停下来看。
pub fn rq_len_consistency() -> (usize, usize) {
    let mut bad = 0usize;
    let mut total = 0usize;
    let mask = hal::smp::schedulable_cpu_mask();
    for cpu in 0..berry_balface::PERCPU_SLOTS {
        if mask & (1u32 << cpu) == 0 {
            continue;
        }
        let mut walked = 0usize;
        unsafe {
            let phys = rq_lock_of(cpu);
            let start = rq_of(cpu).head();
            let mut cur = start;
            while let Some(n) = cur {
                walked += 1;
                if walked > 4096 {
                    break;
                }
                let p = n.as_ptr();
                cur = (*p).rq_next.get();
                if cur.map(|c| c.as_ptr() as usize) == start.map(|c| c.as_ptr() as usize) {
                    break;
                }
            }
            let len = rq_of(cpu).len();
            rq_unlock_of(cpu, phys);
            if len != walked {
                bad += 1;
            }
        }
        total += walked;
    }
    (bad, total)
}
/// 诊断读面：cpu 运行队列前 4 个任务的 (state, held_locks, kill_pending, prio_effective, home_cpu)。
/// 只读（rq 锁窗内），供 x86 tickless 遥测打印"就绪任务为什么不被选"。
pub fn rq_desc_diag(cpu: usize) -> [(u8, u8, bool, i32, u8); 4] {
    let mut out = [(0, 0, false, 0, 0); 4];
    if cpu >= berry_balface::PERCPU_SLOTS {
        return out;
    }
    unsafe {
        let phys = rq_lock_of(cpu);
        let mut cur = rq_of(cpu).head();
        let mut i = 0;
        while let Some(n) = cur {
            if i == 4 {
                break;
            }
            let t = n.as_ptr();
            out[i] = ((*t).state as u8, (*t).held_locks, (*t).kill.is_pending(), (*t).prio_effective, (*t).home_cpu);
            i += 1;
            cur = (*t).rq_next.get();
        }
        rq_unlock_of(cpu, phys);
    }
    out
}
/// 诊断读面：睡眠队列头的 (截止 vct, home_cpu, 已入队时长 tick) 与 TIMED_SLEEPERS[cpu].due。
/// 只读（SQ 锁窗内取头），供 x86 tickless 遥测任务打印"阻塞任务为什么没被摘除"。
pub fn sleepq_head_diag() -> (Option<(u64, u8, u64)>, [u64; 8]) {
    let mut dues = [u64::MAX; 8];
    for (i, d) in dues.iter_mut().enumerate() {
        *d = TIMED_SLEEPERS.get(i).map_or(u64::MAX, |t| t.due.load(Ordering::Acquire));
    }
    unsafe {
        sq_acquire();
        let head = sleepq().head.get().map(|h| {
            let t = h.as_ptr();
            ((*t).wait_deadline, (*t).home_cpu, hal::timer::cntvct().saturating_sub((*t).wait_since))
        });
        sq_release();
        (head, dues)
    }
}
pub fn sleepq_check() -> usize {
    // SAFETY: 调用方契约（屏蔽窗、窗内禁切换）；只读走查 + Cell 记账读；步数与
    // len 两读同在 SLEEPQ 锁窗内（对账一致）。
    unsafe {
        sq_acquire();
        let mut n = 0;
        let mut timed = [0u64; berry_balface::PERCPU_SLOTS];
        let mut first = [u64::MAX; berry_balface::PERCPU_SLOTS];
        let mut cur = sleepq().head.get();
        while let Some(c) = cur {
            n += 1;
            assert!(
                n <= crate::runqueue::RING_WALK_CAP,
                "integrity: sleepq walk exceeds cap (broken links?)"
            );
            let t = c.as_ptr();
            if (*t).home_cpu != 0 && (*t).wait_deadline != u64::MAX {
                let cpu = (*t).home_cpu as usize;
                timed[cpu] += 1;
                first[cpu] = first[cpu].min((*t).wait_deadline);
            }
            cur = (*t).sleep_next.get();
        }
        let global = sleepq().head.get().map_or(u64::MAX, |p| (*p.as_ptr()).wait_deadline);
        assert_eq!(TIMED_SLEEPERS[0].due.load(Ordering::Relaxed), global, "sleep alarm: global drift");
        for (cpu, count) in timed.iter().enumerate() {
            if cpu != 0 {
                let due = TIMED_SLEEPERS[cpu].due.load(Ordering::Relaxed);
                assert!(due <= first[cpu] && (*count != 0 || due == u64::MAX), "sleep alarm: cpu {cpu} drift");
            }
            assert_eq!(*count, TIMED_SLEEPERS[cpu].count.load(Ordering::Relaxed),
                "integrity: cpu {cpu} timed sleepers drift");
        }
        let want = sleepq().len.get();
        sq_release();
        assert!(n == want, "integrity: sleepq walk {} != len {}", n, want);
        n
    }
}

/// S30（Scheduler v2.0 Wave 0）：检查本核 runqueue 上是否存在可出选任务。
/// 先运行同源 deadline 懒解限（无在环 DL 任务时一次 Relaxed 读早退，零成本），
/// 再扫描环节点，仅当存在满足 [`crate::class::eligible`] 的任务时返回 `true`。
/// 若环上仅剩冻结（`HELD_FROZEN`）或限流（`HELD_THROTTLE`）任务，返回 `false`，
/// 令单核 `idle_loop` 进入停泊而非 100% 空转。
///
/// # Safety
/// IRQ 屏蔽窗内调用；`rq` 环结构稳定。
unsafe fn has_eligible_on_rq(rq: &Runqueue) -> bool {
    let Some(h) = rq.head() else {
        return false;
    };
    // 到期限流 deadline 任务先解限，防止 WFI 醒后因未跑 pick 而空转。
    crate::class::lazy_unthrottle_deadlines_of(rq);
    let mut cur = h;
    loop {
        let p = cur.as_ptr();
        if crate::class::eligible(core::ptr::null_mut(), p) {
            return true;
        }
        cur = (*p)
            .rq_next
            .get()
            .expect("has_eligible_on_rq: on-ring node must have next");
        if cur == h {
            return false;
        }
    }
}

/// idle 主循环（tickless）：runqueue 空且**无睡眠者**时屏蔽 CNTV + `wfi`
/// （空闲核不收周期中断）；有 runnable 任务时武装 slice + 让出。
///
/// **4-0：睡眠者在队时不能 mask 永睡**——超时扫描靠 on_irq_tick 驱动，SLEEPQ
/// 非空而 runqueue 空（全阻塞）时改为 arm slice + 空转等 tick：tick 扫出超时者
/// 入 runqueue → 下轮即正常分时（粗粒度扫描；tickless 精确 arm 到最近 deadline
/// 留后）。
///
/// **先 `disable_irq` 再判/`mask`**：保证 mask 与解蔽之间无窗口漏进早 IRQ（风险 R6）。
///
/// **S-2b 参与态改形（§2.3 主核 idle）→ S-3b b-2 A7 合流**：回收的弹出段入
/// REAPQ 锁窗（push 可来自 CPU1 锁窗退出链——弹出须同窗串行）、drop 段入
/// KL 窗（3-1b 起结构面无 KL 包络；这一窗对释放是冗余的充分条件——分配面
/// 另有自锁，取放依据见 [`reap_drain`] 头注）；
/// 派发 = park 式直接切换（[`dispatch_from_idle`]——不再「恒 arm_slice + wfi
/// 等 tick 锁内 pick」间接链），皆空深/浅 park（masked-wfi）。IDLE_TASK 降格
/// 为 CPU0 idle ctx（current 恒 IDLE_TASK 不置 null——block/exit 的 pick-None
/// 臂与 on_irq_tick/on_sgi_resched 的 cur 判据都依赖非 null）。单核/未参与
/// 形态零漂移（原样）。
/// K4：进 idle 环顶的内核侧钩子槽——进程语境、锁窗外、IRQ 开；给「不该进 IRQ 的闲时活」
/// （SCMI DVFS 的 pending 下发等）。每核 idle 都会调，被调方自管多核互斥。boot 期单核设。
pub type IdleHook = fn();
pub static mut IDLE_ENTER_HOOK: Option<IdleHook> = None;

pub fn set_idle_enter_hook(h: Option<IdleHook>) {
    // SAFETY: boot 期单核调用（或 ktest 串行窗）。
    unsafe { IDLE_ENTER_HOOK = h }
}

pub fn idle_enter_hook() -> Option<IdleHook> {
    // SAFETY: 只读；写只在 boot 期。
    unsafe { IDLE_ENTER_HOOK }
}

pub fn idle_loop() -> ! {
    // 刀 15 抓手（rq-check）：前 8 次迭代的分支遥测——定位 x86 BSP 进空闲环后不派发/不醒。
    #[cfg(feature = "rq-check")]
    static IDLE_TRACE: AtomicU64 = AtomicU64::new(0);
    loop {
        #[cfg(feature = "rq-check")]
        if hal::smp::cpu_id() == 0 {
            let n = IDLE_TRACE.fetch_add(1, Ordering::Relaxed);
            if n < 8 {
                let (len, _) = peer_load(0);
                let cur_null = unsafe { current_task().is_null() };
                let alarm = sleep_alarm(0).map_or(u64::MAX, |d| d.saturating_sub(hal::timer::cntvct()));
                hal::uart_puts(b"IDLE-TRACE n=");
                hal::uart_put_dec(n);
                hal::uart_puts(b" par=");
                hal::uart_put_dec(hal::smp::par_enabled() as u64);
                hal::uart_puts(b" len0=");
                hal::uart_put_dec(len as u64);
                hal::uart_puts(b" cur_idle=");
                hal::uart_put_dec((!cur_null) as u64);
                hal::uart_puts(b" alarm0_in=");
                hal::uart_put_dec(alarm);
                hal::uart_puts(b" now=");
                hal::uart_put_dec(hal::timer::cntvct());
                hal::uart_puts(b"\n");
            }
        }
        if let Some(h) = idle_enter_hook() {
            h();
        }        hal::disable_irq();
        if hal::smp::par_enabled() {
            // S-3b b-2（子案 §9.6 件② A7 合流 + 雷① 收口）：CPU0 idle 与副核
            // park 环同形——锁窗内 reap_drain（义务⑥ 维持）→ 本核出选（F5
            // 空判真消费：pick 本身即判，`_empty` 死变量就此消解）→ 偷取探测
            // → 皆空深/浅 park。派发 = park 式直接切换（雷① wedge 收口：
            // S-2b 形「恒 arm_slice + wfi 等 tick 锁内 pick」的间接链拆断——
            // idle 不再等 tick，RR.tick(IDLE) 片衰减延迟边同步消解；环顶重查
            // 承接一切 wfi 醒（在-handler 派发先切走时切回点同径）。REAPQ 深
            // park 滞留面：跨核退出必经 wake_matching 路径的事件入队 SGI 醒
            // 本核（exit 钩子唤醒链），醒即 drain——静默退出者由下次任意醒
            // 承接，cap 256 有界（义务⑥ 账面不变；容量依据见 REAPQ 头注）。
            // 多核延杀（延杀刀）：CPU0 醒窗先把本环上带标的闲者收尽——
            // 排空，收一枚就落穿会把剩下的留到下一次醒。收下来的条目压进
            // 本核槽，紧随其后的 reap_drain 排掉。快门为零（常态）零动作。
            if KILL_PENDING.load(Ordering::Relaxed) != 0 {
                // SAFETY: IRQ 屏蔽；idle 环顶零结构锁、KL 不在身（CURRENT 是
                // IDLE_TASK，位记在它身上）。
                while unsafe { kill_one_flagged_local() } {}
            }
            reap_drain();
            // SAFETY: IRQ 屏蔽窗内（3-1b 起无 KL 包络——drain 自持 REAPQ 窗）；
            // my_cur=null 出选
            // （idle 非 Running 驻环者——环上无 Running 残留，同 park_recheck
            // 判据）；偷取同窗（对核环手术）。
            // RQ 窗（c-2b）：本核出选 + 置 Running 同窗（防偷屏障——helper
            // 首行同值重写幂等，为偷取臂保留）；偷取在窗外（c-2b slice 5
            // 真锁——远端窗+本核窗两段自持，均不嵌本核出选窗）。
            let picked: Option<*mut Task> = {
                let p: Option<*mut Task> = unsafe {
                    let phys = rq_lock();
                    let picked = RR
                        .pick_next_filtered(rq(), topo(), core::ptr::null_mut())
                        .map(|n| n as *mut Task);
                    if let Some(np) = picked {
                        (*np).state = TaskState::Running;
                    }
                    rq_unlock(phys);
                    picked
                };
                p.or_else(|| unsafe { try_steal_one(true) })
            };
            match picked {
                Some(next_ptr) => {
                    // SAFETY: PSTATE.I=1（loop 顶 disable）；结构锁窗在
                    // dispatch 体内按位收口（3-1b 起无 KL）。切回点 = helper 尾
                    // （任务侧 block/exit 的 pick-None
                    // 臂切回 IDLE_TASK.ctx = helper prev 同槽）→ 分支尾 → 环顶
                    // 重检（PSTATE.I=1 续承——block/exit 切换不变式）。
                    unsafe { dispatch_from_idle(next_ptr) };
                }
                None => {
                    // 深浅 park（副核 secondary_main 环同形）：SLEEPQ 全局升序
                    // 队头即最近到期（两核对同一 deadline 双 arm = 至多一次
                    // 冗余醒，锁内 expire 串行无撕）；尽空深 park（mask）醒源
                    // 只剩 SGI/外设 IRQ。
                    // SMP-01：park 入口折一窗（本核 idle 冻结面同副核——
                    // overutil 全域门/EAS 快照读者在跨核，契约见
                    // crate::util::prepare_wait）。IRQ 屏蔽下本核不迁移：park 入口
                    // 三处（prepare_wait / dvfs_cpu_idle / cstate 记录）共用一次读。
                    let me = hal::smp::cpu_id();
                    crate::util::prepare_wait(me);
                    crate::dvfs::dvfs_cpu_idle(me);
                    let deadline = nearest_deadline_park();
                    let before_vct = hal::timer::cntvct();
                    let next_timer_ns = match deadline {
                        // SAFETY: 本核 CVAL 编程到绝对 deadline（过期即醒，环
                        // 顶 expire 承接——tick 进 expire 后 pick 到期者即时
                        // 派发，RR.tick(IDLE) 片衰减边不再挡路）。
                        Some(d) => {
                            unsafe { hal::timer::arm_at(d) };
                            hal::timer::ticks_to_ns(d.saturating_sub(before_vct))
                        }
                        // SAFETY: 写 CNTV 系统寄存器（CVAL=u64::MAX + CTL 置 IMASK=1——深 park）；REAPQ 滞留面见上注。
                        None => {
                            unsafe { hal::timer::mask() };
                            u64::MAX
                        }
                    };
                    // Scheduler v2.1：TEO/Menu 空闲 C-State 预测（记录到独立原子观测槽供观测与未来 PSCI 挂接）。
                    let cstate = unsafe {
                        select_local_idle(rq(), next_timer_ns)
                    };
                    record_cpu_last_cstate(me, cstate);
                    // masked-wfi 三步闭环（丢唤醒窗收口，secondary_main 同款）：
                    // wfi 全程 PSTATE.I=1——醒于 GIC pending 线而不服务；醒后
                    // enable 即取该中断（handler 内 SGI 快速重调度/入队皆可），
                    // 再 disable 回环顶重检。
                    hal::smp::note_park_cpu(); // S-5a per-CPU park 统计（本核独占写）
                    let after_vct = unsafe { crate::util::idle_wait(cstate) };
                    let measured_ns = hal::timer::ticks_to_ns(after_vct.saturating_sub(before_vct));
                    let non_timer_irq = match deadline {
                        Some(d) => after_vct < d,
                        None => true,
                    };
                    unsafe { rq().record_idle_wake(measured_ns, next_timer_ns, non_timer_irq) };
                    hal::enable_irq();
                    hal::disable_irq();
                }
            }
        } else {
            // 单核/未参与形态：零漂移（原样）——唯 06 号修窗件 1 后半补
            // 「rq 空 + 睡者在席」支：旧判据 `rq 空 && SLEEPQ 空` 才停泊，
            // 睡者存在（任意服务的定时睡——pager 50ms/svcmgr 空闲帽 10s/
            // simbattery 1h）即永走 arm_slice+yield 热旋支（忙环时代被结构性
            // 掩盖的缺口——演示面清空后 OFF 态实抓：vCPU 99.6% 旋在
            // reap_drain→kern_acquire+arm_slice 环，串口静默零切换）。修法 =
            // SMP 分支（:3134-3155）同形下放：rq 空即停泊，SLEEPQ 最近
            // deadline oneshot 武装（arm_at）——过期即醒由 on_irq_tick 承接，
            // 尽空深 park（mask）原样；rq 非空支 arm_slice+yield 逐字原样。
            // Plan B：idle 是天然回收点（退出者已不可能在任何执行上下文）——
            // drop Task Box + 内核栈，纯释放零分配。
            reap_drain();
            // SAFETY: IRQ 已屏蔽；本核 runqueue/SLEEPQ 顺序访问。
            // S30（Scheduler v2.0 Wave 0）：以 !has_eligible_on_rq 替代 rq().is_empty()
            // （环上仅剩冻结/限流任务时同样进入停泊，杜绝 CPU0 100% 空转），
            // 并改用与 SMP 分支一致的 masked-WFI 三步闭环消除丢中断窗口。
            if unsafe { !has_eligible_on_rq(rq()) } {
                let me = hal::smp::cpu_id();
                crate::util::prepare_wait(me);
                crate::dvfs::dvfs_cpu_idle(me);
                let deadline = nearest_deadline_park();
                let before_vct = hal::timer::cntvct();
                let next_timer_ns = match deadline {
                    // SAFETY: 本核 CVAL 编程到绝对 deadline（过期即醒——
                    // on_irq_tick expire 承接，醒即环顶重检派发到期者）。
                    Some(d) => {
                        unsafe { hal::timer::arm_at(d) };
                        hal::timer::ticks_to_ns(d.saturating_sub(before_vct))
                    }
                    // tickless：全空（无 runnable 无睡者）不 arm、屏蔽 CNTV，
                    // wfi 睡（原「empty」支逐字原样——Step 4 无源 → 永睡 =
                    // 干净 halt）。
                    // SAFETY: 写 CNTV 系统寄存器（CVAL + CTL）；EL1。
                    None => {
                        unsafe { hal::timer::mask() };
                        u64::MAX
                    }
                };
                // Scheduler v2.1：TEO/Menu 空闲 C-State 预测（记录到独立原子观测槽供观测与未来 PSCI 挂接）。
                let cstate = unsafe {
                    select_local_idle(rq(), next_timer_ns)
                };
                record_cpu_last_cstate(me, cstate);
                hal::smp::note_park_cpu(); // S-5a per-CPU park 统计（本核独占写）
                let after_vct = unsafe { crate::util::idle_wait(cstate) };
                let measured_ns = hal::timer::ticks_to_ns(after_vct.saturating_sub(before_vct));
                let non_timer_irq = match deadline {
                    Some(d) => after_vct < d,
                    None => true,
                };
                unsafe { rq().record_idle_wake(measured_ns, next_timer_ns, non_timer_irq) };
                hal::enable_irq();
                hal::disable_irq();
                // 被唤醒（到期/事件，handler 已在 enable_irq 服务）→ 回 loop 顶重检
                // runqueue。
            } else {
                // 有活（runnable 在队）：武装一个时间片，让给 runnable 任务或
                // 空 tick 扫超时（Step 6 起由 IRQ 驱动抢占）——原样。
                // SAFETY: 写 CNTV 系统寄存器；EL1。
                unsafe { hal::timer::arm_slice() };
                hal::enable_irq();
                yield_now();
            }
        }
    }
}

/// IRQ 派发回调（HAL `exception_irq` 经函数指针槽调，EOIR 之后）。
///
/// **Step 6（里程碑）**：真抢占。`RR.tick` 减当前 `slice_left`；归 0 则 `pick_next`，
/// 若 `Some(next) != current` 则 `switch`。timer 每 slice（10Hz）落一次 → 两忙循环任务
/// 在 slice 下交替（**无任何 yield 调用**）= 里程碑「两个内核任务在定时器上分时」。
///
/// **切换在中断里正确**（plan 核心正确性 trace）：`switch` 是纯叶子 asm——存的 SP 正是
/// `load_frame` 所需 SP（cur 栈上 TrapFrame 下方，扣除冻结的 `exception_irq`/本函数帧）。
/// 切回 cur 时续行于 `context_switch` 之后、经 `exception_irq` 回退到 `load_frame` →
/// `eret` 回 cur 被中断的 PC。IRQ 路径 `PSTATE.I=1`（硬件入口屏蔽），无需再 disable
/// （Bug 2 不变式：switch 永不在 `PSTATE.I=0` 到达）。rearm 已由 `timer::handle`（EOIR
/// 前）完成。
///
/// # Safety
/// IRQ 上下文（`exception_irq` 调，`PSTATE.I=1`）；C-ABI fn 指针槽。

/// 当前任务的 thread_key（S3-b 线程级 freeze 自冻判别用）。
pub fn current_thread_key() -> usize {
    let cur = unsafe { current_task() };
    if cur.is_null() { 0 } else { unsafe { (*cur).thread_key } }
}

/// 1.1/v1.2：当前任务的运行时 deadline 状态（sched_getattr 自查面消费）。
/// 返回 `(vdeadline, slice_left)`——(0,0) = 无当前任务或非 deadline。
/// vdeadline = 绝对截止期（CNTVCT cycles）；slice_left = 剩余预算/片。
pub fn current_deadline_state() -> (u64, u64) {
    let cur = unsafe { current_task() };
    if cur.is_null() {
        return (0, 0);
    }
    unsafe {
        if (*cur).prio_effective < crate::class::PRIO_DEADLINE {
            return (0, 0); // 非 deadline 任务无运行时截止态
        }
        ((*cur).vdeadline, (*cur).slice_left)
    }
}

/// ktest 面（调度审计 S25 钉板）：把当前任务临时钉成 `t`（空指针 = 清空），返回
/// 换下的旧指针供成对恢复。ktest 在 [`init`] 前跑、CURRENT 恒空——而
/// [`current_thread_key`]/[`current_deadline_state`] 都以当前任务为源，
/// `sys_sched_getattr` 的自查臂（`obj == current_thread_key()`）在 ktest 结构性
/// 不可达，须由本口手搭「当前任务」。调用契约：屏蔽窗内（ktest 单线程窗）、窗内
/// 禁切换；`t` 须在恢复前保持有效且地址稳定（`Box::leak`）；调用方须把返回值
/// 原样传回以恢复。
/// 当前任务盒指针的只读口（x86 内核 bin 给 IDLE 的 `ctx.kstack_top` 补 boot 共享
/// 核栈顶用——切换臂据此写 TSS.rsp0）。单核屏蔽窗内调用；null = init 前。
pub fn current_task_ptr() -> *mut Task {
    // SAFETY: 只读；屏蔽窗内单核顺序访问。
    unsafe { current_task() }
}

pub fn current_set_kt(t: *mut Task) -> *mut Task {
    // SAFETY: 调用方契约（屏蔽窗、单线程、禁切换）；current_task/set_current 是
    // CURRENT 的正统读写（per-CPU 槽优先，ktest 期 TPIDR 未装回落 static——见两
    // 函数头注）。
    unsafe {
        let old = current_task();
        set_current(t);
        old
    }
}

/// 1.1/S3-b：按 thread_key 冻结前置谓词（单线程版 freeze_precheck）。
pub fn freeze_precheck_by_thread(thread_key: usize) -> bool {
    // 扫双 RQ + SLEEPQ 找匹配 thread_key 的任务，检查 PI/派生位/持锁。
    // SAFETY: SVC 路径 KL 已持；只读扫描。
    unsafe {
        // app-1 段 a-1 同款修正（见 freeze_precheck_by_pinned 注）：svc_mask
        // 是 SVC 出口清零的窗内记账——睡在 syscall 内的任务带非零 mask 挂
        // SLEEPQ，睡眠者不查（已放全部结构锁）；RQ 在席（真在飞/窗内可抢
        // 占）才拒。
        //
        // W3-Q27：by_thread 族谓词（与 by_pinned 族两张脸——现状忠实镜像，
        // host 钉板 test_thread_family_predicate_divergence 单列差异面）
        // 单源在 berry-frzface::thread_*，此处装包消费即唯一事实源。
        let probe_of = |t: &Task| -> berry_frzface::FreezeProbe {
            berry_frzface::FreezeProbe {
                pi_inherited: t.pi_inherited,
                wait_signals: t.wait_signals,
                svc_mask: t.svc_mask,
                held_locks: t.held_locks,
            }
        };
        use berry_frzface::{thread_freeze_ok_for, Where};
        let scan_mask = rq_scan_mask();
        for cpu in 0..berry_balface::PERCPU_SLOTS {
            if scan_mask & (1u32 << cpu) == 0 { continue; }
            let head = rq_of(cpu).head();
            let mut cur = head;
            while let Some(c) = cur {
                let t = c.as_ptr();
                // §A136：先访当前节点，再推进并判回 head。
                if (*t).thread_key == thread_key
                    && !thread_freeze_ok_for(Where::Rq, &probe_of(&*t))
                {
                    return false;
                }
                cur = (*t).rq_next.get();
                if cur == head { break; } // 环终止

            }
        }
        let mut cur = sleepq().head.get();
        while let Some(c) = cur {
            let t = c.as_ptr();
            cur = (*t).sleep_next.get();
            if (*t).thread_key == thread_key
                && !thread_freeze_ok_for(Where::SleepQ, &probe_of(&*t))
            {
                return false;
            }
        }
    }
    true
}

/// 1.1/S3-b：按 thread_key 冻结单任务（返回冻结数 0/1）。
pub fn freeze_by_thread(thread_key: usize) -> usize {
    // SAFETY: SVC 路径 KL 已持。
    unsafe {
        let scan_mask = rq_scan_mask();
        for cpu in 0..berry_balface::PERCPU_SLOTS {
            if scan_mask & (1u32 << cpu) == 0 { continue; }
            let head = rq_of(cpu).head();
            let mut cur = head;
            while let Some(c) = cur {
                let t = c.as_ptr();
                // §A136：先访当前节点，再推进并判回 head。
                if (*t).thread_key == thread_key {
                    (*t).held_locks = berry_frzface::freeze_bit_set((*t).held_locks);
                    return 1;
                }
                cur = (*t).rq_next.get();
                if cur == head { break; } // 环终止

            }
        }
        let mut cur = sleepq().head.get();
        while let Some(c) = cur {
            let t = c.as_ptr();
            cur = (*t).sleep_next.get();
            if (*t).thread_key == thread_key {
                (*t).held_locks = berry_frzface::freeze_bit_set((*t).held_locks);
                return 1;
            }
        }
    }
    0
}

/// 1.1/S3-b：按 thread_key 解冻。
/// S11 & S14（Scheduler v2.0 Wave 0）：在环任务解冻经 [`thaw_on_ring_task`]
/// 施加 lag=0 屏障、deadline 重锚及远核 `SGI_RESCHEDULE` 唤醒。
pub fn thaw_by_thread(thread_key: usize) {
    let now = hal::timer::cntvct();
    let mut kick_mask: u32 = 0;
    // SAFETY: handle close 路径。
    unsafe {
        let scan_mask = rq_scan_mask();
        for cpu in 0..berry_balface::PERCPU_SLOTS {
            if scan_mask & (1u32 << cpu) == 0 { continue; }
            let rq_ref = rq_of(cpu);
            let head = rq_ref.head();
            let mut cur = head;
            while let Some(c) = cur {
                let t = c.as_ptr();
                // §A136：先访当前节点，再推进并判回 head。
                if (*t).thread_key == thread_key {
                    if let Some(tgt) = thaw_on_ring_task(t, rq_ref, now) {
                        kick_mask |= 1u32 << tgt;
                    }
                }
                cur = (*t).rq_next.get();
                if cur == head { break; } // 环终止

            }
        }
        let mut cur = sleepq().head.get();
        while let Some(c) = cur {
            let t = c.as_ptr();
            cur = (*t).sleep_next.get();
            if (*t).thread_key == thread_key {
                (*t).held_locks = berry_frzface::freeze_bit_clear((*t).held_locks);
            }
        }
    }
    let kick_mask = kick_mask & schedulable_cpu_mask();
    if kick_mask != 0 {
        // SAFETY: 写 GICD_SGIR（EL1）；List 位图 = 需要唤醒重调度的远核集合。
        unsafe {
            hal::gic::send_sgi(
                hal::gic::SGI_RESCHEDULE,
                hal::gic::SgiTarget::List(kick_mask),
            );
        }
    }
}

/// F5（SMP-01 §3.5，2026-11-16 修）+ S10（Scheduler v2.0 Wave 0）：
/// 限流/冻结垄断者强制让点判据——cur 带 [`crate::task::HELD_THROTTLE`] 或
/// [`crate::task::HELD_FROZEN`] 即**不得按「出选 None ⇒ 续跑」旧路继续**。
/// THROTTLE/FROZEN 位只挡「再出选」（ringface `eligible` 位过滤——`my_cur`
/// 自豁免只覆盖 Running 臂，救不了限流/冻结位）不挡「继续跑」：单任务独占核时
/// pick 恒 None ⇒ 旧路 cur 直落续跑到 block/yield/exit，限流与冻结均被架空。
///
/// 位覆盖全部写者：band 越线（`band::throttle_all`——含 SMP-01 lazy 补位）、
/// S5-c 逐任务 deadline 预算（`Fair::tick` 的 `throttle_admissible`）以及
/// 进程/线程冻结（`freeze_by_pinned`/`freeze_by_thread`）——判据只看位不问
/// 写者，三面同执法。
/// 消费点 = [`on_irq_tick`] 片燃尽支的出选 None 臂（限流/冻结则强制切
/// idle/park）。pub = ktest 决策面钉板（SMPLZ 同款先例）；切换舞蹈本体
/// 归 boot/smoke 面。
#[inline]
pub fn throttle_yield_due(cur: *const Task) -> bool {
    !cur.is_null()
        && unsafe { (*cur).held_locks }
            & (crate::task::HELD_THROTTLE | crate::task::HELD_FROZEN)
            != 0
}

/// 架构帧形 tick 入口（aarch64：`hal::trap::TrapFrame`）——kernel
/// `irq_tick_acct` 的消费面。帧参数今日未用（下划线形参），入口只为让
/// 架构侧的帧类型有一个稳定的 ABI 落点；与帧无关入口
/// [`scheduler_tick_entry_bare`] 同体。
///
/// # Safety
/// IRQ 上下文（PSTATE.I=1）；C-ABI fn 指针槽。
pub unsafe extern "C" fn on_irq_tick(_tf: &mut hal::trap::TrapFrame) {
    // SAFETY: 同本函数合同（IRQ 屏蔽）；帧不进本体。
    unsafe { on_irq_tick_inner() }
}

/// tick 本体（入口双签名的共同落点；不含任何架构帧类型）。
///
/// # Safety
/// IRQ 上下文（PSTATE.I=1 / x86 IF=0）；与 [`on_irq_tick`] 同合同。
unsafe fn on_irq_tick_inner() {
    // S-2b 排障期诊断面：tick 入口计数（pre 涨/ticks 冻 = 卡锁；
    // 同冻 = CNTV/IRQ 链死）——含下方 gate 早退轮，两核都计。
    hal::smp::note_tick_entry();
    // W3-KL4-b（2026-11-25）：tick 有界排水——REAPQ/HT_DRAINQ 排水点饥饿收口。
    // 旧形排水点只有 idle 环顶与 yield 切回尾：rootfs 相 RQ 恒非空时 CPU0
    // 永走「有活」支（arm_slice + yield），yield 出选恒有后继不落 idle；
    // idle 臂每拍确到的前提破缺。run24b/24d 实证：`exited=49 dq=49` /
    // `exited=52 dq=52` 两跑六次拒面 dq≡exited 恒等、flush 入口探针 600s
    // 零行——HT_DRAINQ 条目自 push 起从未被 flush，Exited 对象不 Drop，
    // PROCESS_LIVE 撞帽 64（spawn -ENOMEM 级联）。本臂让 tick 成为第三
    // 排水点：每拍调 reap_drain（REAPQ 全排 + HT_DRAINQ ≤32 条分块），忙核
    // 亦可排水。
    //
    // 语境核（reap_drain 两段各自的契约，逐条对上）：
    // - REAPQ 段：IRQ 屏蔽 ✓（IRQ 入口 PSTATE.I=1）。在身锁随被断流走：
    //   打断 EL0 零锁，照排；打断 0x2E 类 send/recv 的解蔽拷贝窗时在身
    //   SQ、RQ0、RQ1、KL，reap_drain 按 KL 冲突判据跳过 REAPQ 段；打断任务态
    //   打印窗时在身 PRINT_LOCK，reap_drain 整拍让位（见下「锁序前提」）。
    // - REAP_POST_HOOK 段（kernel ht_drain_flush）：同样随被断流分臂——KL
    //   不在身（打断 EL0）钩子内物理取放 KL；KL 在身（拷贝窗）退化跑。
    //   Drop 链纯释放零分配（「IRQ 上下文不碰分配器」铁则不破）。
    // - 只排 CPU0：REAPQ 的 drain 点契约 = CPU0 idle/tick 消化（副核防御
    //   yield 面不 drain，见 yield_now 尾注；HT_DRAINQ 同归 CPU0）。
    // - 时延：Vmar Drop 的 broadcast 闩由 flush 尾 sched_exit_check 收割
    //   （零锁自旋——只在 KL 不在身的臂，打断 EL0 者无持锁）；32 条/拍帽
    //   摊平 KL 窗，对核等锁 ≤一拍。
    // 空队列代价 = 两次 Relaxed 原子读（禁切计数、KL 持有镜像）加一次
    // REAPQ_LEN 读；KL 不在身时钩子仍取放一次 KL（先取锁后判队空）。
    // W3-Q141：CPU0 门单源 berry_reapface::tick_drain_due（const fn——host
    // 钉板；三点排水契约 idle 环顶/yield 切回尾/tick 入口同门）。
    //
    // 锁序前提（2026-11-26，雷册 §A154；IRQ 地板让检测器看不见下面两种形态）：
    // 打断 0x2E 类 send/recv 的解蔽拷贝窗时被断流在身 KL 而 REAPQ 位不在集，
    // 本流取 REAPQ 是逆序——reap_drain 体内跳过 REAPQ 段、尾钩子在被断流的
    // KL 窗内退化跑；打断任务态打印窗（console 任务在解蔽态进 with_print_lock）
    // 时被断流在身 PRINT_LOCK，本流取 REAPQ 或 KL 都是逆序，而对核可能正持 KL
    // 等打印锁——reap_drain 体内整拍让位。本 handler 其后的 expire_timeouts
    // 在同一形态下仍物理取 SQ，不在本刀范围，见补全计划。
    // IRQ 屏蔽（PSTATE.I=1）下本核不会迁移，tpidr_el1 在整个 handler 期间
    // 不变：入口读一次，下方 reap 门 / 参与门 / Draining 判定三处复用。
    let me = hal::smp::cpu_id();
    if berry_reapface::tick_drain_due(me) {
        reap_drain();
    }
    // S-2 E0（草案 3.1-3）→ 3-1b KL 剥除：expire（自持 SQ 窗）/RR.tick
    // （免锁——账本写侧 RMW 化，见下方调用点注）/pick（RQ 窗）/打印
    //（PRINT_LOCK 自持）各自独立结构窗串行——KL 包络退役，窗口纪律不变
    //（副核调度原子性前提 = 各结构锁窗，非全局 KL）。槽空直通（安装前窗/
    // 单核装饰窗）。
    // S-2b 未参与副核早退（gate 检查与参与态两态合一——secondary_main 探测
    // 环被 tick 打醒但 gate 未开：只记账零共享触达，防夺走 CPU0 的锁窗）。
    if !hal::smp::par_enabled() && me != 0 {
        return;
    }
    // 04 号审计机会三（2026-11-17）：全局 IRQ_TICKS 退役（write-only 零读者——每 tick 一发跨核共享 RMW 白付）。
    // tick 诊断面已由分核影子承担：SmpCpu.ticks_pre（note_tick_entry，入口计数、含上方 gate 早退轮）+ SmpCpu.ticks（note_tick，下方）。
    // 「pre 涨/ticks 冻 = 卡锁、同冻 = CNTV/IRQ 链死」金丝雀语义在分核面原样存活（hb 行退役后 ticks_pre 读者 = PAR absent 尾注）。
    // S-2b 诊断面：per-CPU tick 计数（两核都计——PAR absent 时区分「副核
    // tick 死」vs「tick 活但派发不出」）。
    hal::smp::note_tick();
    // 卡住看得见（stuck 面）：轮询点在 tick 入口、切片判定之前——不挂 slice 燃尽支：全员在睡或 idle 热旋时没有任务在烧切片，燃尽支永不到达，本面对「全静」就成了瞎的。门同燃尽支的 stats 轮询：preempt_count==0（被 PRINT_LOCK 持窗任务打断的 tick 不进本区）；此处零锁持有（expire 的 SQ 窗与 RQ 窗都还没开）；先于下方 try_preempt（切换后本帧不再续行）。十秒一探高龄等待者与全系统静默，判定律单源 berry-balface；帽与开关见 stuck.rs。
    // S29（Scheduler v2.0 Wave 0）：禁切窗（preempt_count > 0，含被中断线程持
    // PRINT_LOCK 跑 with_print_lock 的窗口）内同样顺延 expire_timeouts 与
    // retighten_wake_src 至下一拍 preempt_count == 0 时再跑——到期摘队会取
    // SLEEPQ_LOCK，而对核可能持 SQ/KL 等待 PRINT_LOCK，打断处若再取 SQ 即构成
    // IRQ→SLEEPQ→PRINT_LOCK ABBA 死锁（与 reap_drain 打印锁让位同律）。
    let expired = if preempt_count() == 0 {
        crate::stuck::stuck_poll();
        // Scheduler v2.1：策略表龄看门狗自动降级（关闭态 1 次 Relaxed 读快退）+
        // FrameToken 越期清扫（零活跃令牌时 1 次 Acquire 读快退）。
        let now = hal::timer::cntvct();
        let _ = crate::policy::watchdog_poll(now);
        let _ = crate::frame_token::sweep_expired(hal::timer::ticks_to_ns(now));
        // 4-0：先扫 SLEEPQ 超时（到期者置 Timeout 入 runqueue——本 tick 后续的
        // pick 即可能选中它们；头未到期早停，空队近零开销）。
        let exp = expire_timeouts();
        // 忙核 arm-to-nearest-deadline（本刀）·件一：expire 后 SLEEPQ 队头即最近
        // 到期——早于现臂（tick 入口 `timer::handle` rearm 的满片终点）即收紧
        // CVAL 到该截止（oneshot 精确唤醒）；无到期/不更早 = 保持现臂（周期 tick
        // 兜底）。永不推迟（与 arm_slice 的 S-6 单调夹取同向）——片终点仍是硬底，
        // RR.tick 记账/slice 燃尽抢占链不丢。忙核（cur 在跑）此前超时扫描只在
        // tick 跑、唤醒粒度恒 1 slice（idle/park 路径早有 arm_at 精确武装——
        // 本臂让忙核同走 oneshot 面）。此点位在 cur 判空/记账/抢占支之前：一切
        // 后续路径（含 context_switch 支——切换后本帧不再续行）都带着收紧后的
        // CVAL 离场。cur==null 的 park 态 tick 亦过此臂——回环 park 环顶同值
        // 重臂幂等（「两核对同一 deadline 双 arm = 至多一次冗余醒」同款）。
        // nearest_deadline 契约：IRQ 屏蔽 ✓、不持结构位 ✓（expire 的 SQ 窗已
        // 闭）。本臂两源（SLEEPQ 队头/带截止）；被限流 DL 的逐任务 vdeadline
        // 刻意不并入忙核臂（wf_be55303c 审查风暴修，2026-11-18）：其过期值经
        // 本臂 arm_at 会在片燃尽 pick 解冻之前反复起爆成定时器风暴——该源只
        // 进停泊形 [`nearest_deadline_park`]（park 武装点专用）。臂体单源 =
        // [`retighten_wake_src`]（授片臂之后同款复收紧，见其注）。
        // SAFETY: IRQ 上下文（PSTATE.I=1）；读 CNTVCT/CVAL + 写 CNTV 系统寄存器。
        unsafe { retighten_wake_src() };
        exp
    } else {
        false
    };
    // M4 并线（第五刀·R4 语义审计链 1 补刀）：带翻期扫——带预算越线
    // 全员限流后无带任务可 tick/pick，翻期由本入口兜底（防带级永久饿死，
    // 见 class::band_period_sweep 注）；无武装槽 8 冷读早退，unit 单带
    // 负载零语义差。IRQ 上下文 = band 环扫的屏蔽窗契约语境（band.rs 同款）。
    // F3（SMP-01 §3.3）：环扫收入 try_rq_lock 非阻塞窗——撕裂窗收口（对核
    // try_steal_one 持本环 RQ 锁 unlink，免锁走查可读半摘节点撕态）。
    // 失败跳过本轮：下轮 tick 追上（幂等追认制）+ F1 lazy_enforce 在
    // pick 扫描窗内兜底；永不阻塞 ⇒ 永不 wedge（判例见 try_rq_lock_of
    // 注——tick 面禁自旋等锁）。单核无竞争恒成功，零漂移。
    if let Some(phys) = try_rq_lock() {
        crate::class::band_period_sweep(rq());
        rq_unlock(phys);
    }
    // 忙核 arm-to-nearest-deadline（本刀）·件二：**超时唤醒出口检查点**——
    // G3-1c 检查点族（「严格更高 eff 直切」）覆盖了 SVC 尾/UART RX/SGI 一切
    // 唤醒出口，唯超时唤醒（本处 expire 摘队）出口无检查点：唤醒者只入
    // runqueue，低优占用者的 slice 燃尽支才会 pick 它——严格更高 eff 的
    // 超时醒者（cyclictest 形）重续仍被片终点支配，oneshot 精确唤醒只醒
    // 了核没醒任务。补齐 = expire 摘出过人且本核可切（preempt_count==0——
    // G43 防 PRINT_LOCK 窗，同下方 slice 燃尽支门）时 try_preempt（探峰
    // 集 == 出选集 + 幻影出选防线内置；IRQ 上下文调用先例 = PL011 RX
    // 检查点）。未摘出（空转 tick）零成本跳过——不改变既有「非超时唤醒
    // 等片尽」语义。try_preempt 内部授片 arm_slice 受 S-6 夹取——上方件一
    // 已收紧的更早截止不会被推走。
    if expired && preempt_count() == 0 {
        try_preempt();
    }
    let cur = current_task();
    // Draining 核不再继续执行新的时间片：当前任务在无锁点让回 park，
    // park_recheck 再调用 drain_ready_tasks 搬走 Ready 任务。若此刻持有
    // 禁切/结构锁，下面既有 preempt_count 门会顺延到安全检查点。
    let draining_cpu = hal::smp::cpu_phase(me) == hal::smp::CpuPhase::Draining;
    if !cur.is_null() && draining_cpu {
        (*cur).slice_left = 0;
    }
    // S-2b PAR 金丝雀采样（草案 §5.2 D1）：EL0 tick 纪事钉板 / 非 EL0 清钉。
    // is_el0 判据 = ttbr0 != 0（有地址空间的任务 = EL0 用户进程；内核任务/
    // IDLE 恒 0；park 态 cur=null 走清钉——witness 不误置）。
    hal::smp::par_sample(
        cur as usize,
        !cur.is_null() && (*cur).ttbr0 != 0,
    );
    // S-3b b-2 LB 金丝雀采样（义务③ per-child 归因）：本核 tick 时 cur 是
    // LB 计算线程（kernel 注入判别 thread_key ∈ LB_PROCS）→ 本核计数 +1。
    // 直接路由到本核与被偷到本核同格记账（裁决二）——LB 均衡度 witness 的
    // 唯一记账点。
    // SAFETY: 读点仅 boot 期写（lb gate 块）；纯计数原子。
    if let Some(f) = unsafe { LB_MATCH } {
        if !cur.is_null() && f((*cur).thread_key) {
            LB_TICKS[me].fetch_add(1, Ordering::Relaxed);
        }
    }
    if cur.is_null() {
        // S-3a（子案 §9.5 步 A）：park 派发整体迁出至 [`park_recheck`]——SGI
        // 醒与 CNTV 醒经 eret 回 secondary_main park 环后收敛单路径承接；本槽
        // 只留 expire/par_sample（上方已毕），cur==null 无记账面即回。
        // mod4 限频门随 tickless park 退役（义务⑥——副核参与节奏改由 CPU0
        // 入队 SGI 事件定步：console 消费一轮才唤醒生产一轮 = 往返背压，
        // 替代占空比限频；复发盯面见 smp.rs park_due 注）。
        return;
    }
    // Σvruntime 账本纪律（SMP 相真 bug 修，沿革一八五移交）：`Fair::tick` 是
    // 三账点中唯一免锁到达的——S2b+ 把账本入账挂进 tick 后，账本即成**多
    // 写者**（本核 tick 无锁窗 + 对核锁窗内 link/unlink），写侧原语随刀改
    // fetch_add/fetch_sub RMW（`Runqueue::sum_vruntime` 字段注——同
    // DL_ON_RING 先例）。此处**不得取 RQ 锁**收窗：SVC 窗（RQ 类位）与
    // SGI 回执忙等等路径持 RQ 锁跨核等待，tick（IRQ 上下文）取锁 = 与
    // 对核「持锁等本核」成环——实测双核对 spin（RQ0/RQ1 锁地址对
    // 0x...a68/0x...ab0，7.7K 切换即 wedge）。
    // M4：tick 记账同经 class 赋值面（per-task 分派；FairBand 委托 Fair
    // ——行为与旧 RR.tick 逐位一致）。
    let cls = class_of_task(&*cur);
    cls.tick_on(&mut *cur, rq()); // 策略部分：减 slice_left + vruntime/账本（RMW）入账
    // 预算片续跑补臂（arm_slice 收紧刀补审 2026-11-23）：带预算 deadline
    // 任务记账后仍有剩余预算（本拍未燃尽）即把 CVAL 再收紧到剩余预算终点。
    // 缺此臂的形态：预算片派发后，预算窗内插入了别的 tick（醒源截止、更早
    // 的既有臂）——入口满片 rearm 已把 CVAL 推回满片，本拍 delta 小于
    // slice_left 不限流，任务带剩余预算一直跑到下个满片 tick（收紧失效）。
    // 补臂后每拍按剩余预算重臂。限流时点按本核记账口径（补审 2026-11-24
    // 勘正）：CVAL 定在「上一次记账时刻加 budget」而非「派发时刻加 budget」
    // ——授片紧跟上一次记账时两者相同，中途派发时限流提前（只让任务自己
    // 吃亏）；经直切/阻塞/让出/退出授片的预算任务首拍 delta 基准必然陈旧
    // （约一个满片），那一拍即限流，本臂所补的形态只在授片与记账同拍、或
    // 授片前一个预算内有过记账时出现。门同
    // [`arm_after_grant`]（b<SLICE——budget>=SLICE 的满片形不触）；非
    // deadline 任务 [`dl_grant`] 不命中即返，零漂移。
    // SAFETY: PSTATE.I=1（IRQ 屏蔽）；写 CNTV 系统寄存器；EL1；不持结构位。
    // S29：复收紧已改用原子闹钟；这里保留原禁切窗顺延纪律，
    // 禁切窗（preempt_count > 0）内顺延以杜绝 IRQ→SLEEPQ→PRINT_LOCK 死锁。
    if preempt_count() == 0 {
        unsafe { arm_budget_reslice(cur) };
    }
    // 多核延杀（延杀刀）：当前任务带标、此刻是零锁点——记账之后、出选之前就地走标准
    // 自退链，不归。不等片燃尽：带标者不出选，片没燃尽时下一拍出选也会把它换下去、
    // 再由闲窗收割；让它在自己的栈上走更直接——被标的当前任务至多再跑到下一拍。纯
    // 忙、不进系统调用的 Running 者只有这里够得着。开火律在 kill_ckpt_hit 里判（零
    // 结构位、KL 不在身、禁切计数为零）：在系统调用拷贝段的解蔽窗里被打断的不开火，
    // 让到它自己的检查点。全局快门为零（常态）一次 Relaxed 读。
    if KILL_PENDING.load(Ordering::Relaxed) != 0 {
        if kill_ckpt_hit() {
            // 观测：开火这一刻片恰好已燃尽（见 [`KILL_TICK_AT_EXPIRY`]）。片没燃尽也开火
            // ——自死不等片燃尽。
            if (*cur).slice_left == 0 {
                KILL_TICK_AT_EXPIRY.v.fetch_add(1, Ordering::Relaxed);
            }
            // SAFETY: 开火律已判零锁点；函数不归。
            unsafe { kill_current_checkpoint(KillPoint::Tick) };
        }
        // 之二：本核环上带标的闲者每拍收一小批（帽 KILL_TICK_BATCH——钩子与 REAPQ
        // 面不占长拍），收到就跳过本拍余下的出选，下拍重探。不等片燃尽：本核另有
        // 不带标的忙任务在跑、或它被直切换来换去总烧不完一个片时，留环的带标者
        // 也至多几拍收尽——群杀方在内核里等进程退的上限因此有界。前提与之一相同
        //（零锁点：收割要取 SQ、双 RQ、KL，带着被打断者的锁取是自锁）。
        if at_zero_lock_point() {
            let mut got = false;
            for _ in 0..KILL_TICK_BATCH {
                // SAFETY: 零锁点（收割的硬前提）；IRQ 屏蔽。
                if !unsafe { kill_one_flagged_local() } {
                    break;
                }
                got = true;
            }
            if got {
                return;
            }
        }
    }
    if (*cur).slice_left == 0 {
        // G3-1c-1（console 写域解蔽）：禁切窗内 slice 燃尽——本次 tick 不切。
        // 诉求分档承接（errata m2 勘正）：出窗检查点只兑现**严格更高 eff**
        // 的直切诉求（try_preempt 判定）；slice 燃尽 = 同 eff 轮转诉求，
        // 检查点不切、落本支下个 tick 重探（rearm-at-entry 名义整片
        // 100ms、TCG ≈200ms）。窗 = with_print_lock preempt 包络（µs 级
        // 指窗本身）。早退点在结构窗开启前（expire/采样/LB 记账全毕、零锁
        // 持有）——pick 白跑免掉。slice_left 已饱和 0，重探成本 = 每 tick
        // 一次 count 原子读。tick go 支金丝雀行在 go 分支内 = 被门挡在
        // 持 PRINT_LOCK 窗外（G43 改版的死锁防线另一半）。
        if preempt_count() > 0 {
            return;
        }
        // 多核延杀：带标闲者的收割与当前带标者的自死都在上方记账之后的零锁点
        // 做过了（每拍），不在片燃尽支。
        // 探针族退役刀（2026-11-19）：S-6 ③ 心跳/stuck 扫描段（hb c0= 行 +
        // stuck 点名 + HB_LAST/STUCK_LAST 双 static）随定谳退役——S-6/E 臂
        // 两定谳已落（2026-11-07/11-08），触发器已 fired；tick 路上最后一对
        // 无条件跨核 RMW（每 slice 燃尽 tick 双核同线乒乓的 HB/STUCK_LAST
        // swap）随之全清。同段 preempt_count==0 门 + par 门骨架原样留给下方
        // 保留代码（stats_line_poll/定时拉取——G43 防死锁论证不动）。
        // OBS-01（06 号 §5 观测维补面）：SCHED 周期行轮询——per-intent
        // picks + per-band picks/runtime 的节流快照（5s 窗 CAS 单赢家，
        // stats.rs）。挂点位 = slice 燃尽支 + preempt_count==0 门内——
        // G43：被 PRINT_LOCK 持窗任务打断的 tick 不进本区，with_print_lock
        // 无自死锁面。观测面非门禁：ktest 零断言、单核照打（par 门外
        //——intent/band 账面单核同样成立）。
        crate::stats::sched_line_poll();
        // S-6 ②（沿革九十四发现②收口）：定时拉取——设计 §3.4「空闲核
        // **定时**或被唤醒时从忙核拉任务」的定时半句最小兑现。旧触发面仅
        // 「本核 pick None」（idle/park 空转点）：对核忙但独占（副核单任务
        // 连续运行）→ 本核永不为空 → 一次偷取后拓扑锁死（run4 实证：22+
        // 任务挤一核各得公平内卷份额，独占者 672:1）。判据 = 环深失衡
        // K=2（place() ⑤ 同 K，AtomicUsize 免锁读——失衡不成立零锁成本）；
        // 拉取复用 try_steal_one 全套（只持远端锁形 / F-E2 双过滤 / 随迁
        // 改写 home / 回插本环置 Ready）——**不直派**：入环即归，本 tick
        // 随后出选自然轮转（直派是 idle 空转点的特权——本点 cur 在跑）。
        // 单向拉 + 迁移粘性 = 无乒乓；触发在 slice 燃尽支 = 每 slice 至多
        // 一拉天然限速；单核 gate 零漂移。
        if hal::smp::par_enabled() {
            // Wave 2AX：全域源核选择（`pull_peer_multi`）——双核形与旧
            // 「pull_due ∨ misfit_pull_due」逐位等价；多核形把「对核」推广
            // 为「全域最优源核」（misfit 优先、负载次之）。
            if let Some(peer) = select_pull_peer() {
                // SAFETY: 调用契约面扩张（第三调用点）：IRQ 屏蔽 ✓、本核
                // RQ 窗未开（rq_lock 在后）✓、preempt_count==0（PRINT_LOCK
                // 持窗已让）✓——与 idle/park 两点的差异仅「本核出选非
                // None」：失衡判据已保证只在源核显著更优时拉。
                // 探针族退役刀（2026-11-19）：PULL_CNT 序号 + 前 8 行
                // sS6: pull 打印退役（宿主零消费者）；偷取全套副作用在函数
                // 体内（摘环/随迁 home/回插本环），返回指针不再消费。
                unsafe { try_steal_one_from(peer, false) };
            }
        }
        // S-3a 义务⑥：mod4 切回 park 门退役——副核 slice 尽与 CPU0 同径出选；
        // 副核 park 化只经任务自身 block/exit/yield 的切回 sec_park_ctx 点，
        // 不再由 tick 强制（参与节奏由入队 SGI 事件定步，与上支注同源）。
        // S-3b（F8）：peek/pick 双视图退役——per-CPU 队列游标私有，副核
        // 回卷饥饿前提（共享游标）不复在，两核同径消费版（FIFO 推进器）。
        // 回收让点（回收排水刀；设计修正——**不问出选**）：片燃尽拍先于出选
        // 算判据 [`reap_yield_due_now`]（本核 REAPQ 槽非空或句柄排水队列待
        // 办，且 cur 不是 idle）。为真即跳过本次出选，直接走下方强制让点舞
        // ——cur 置 Ready，CPU0/单核切 IDLE_TASK、副核切 park 环；排水在承接
        // 环的环顶：CPU0 的 idle_loop 环顶先 [`reap_drain`]（排本核槽并经尾钩
        // 子冲 HT_DRAINQ）再出选派发；副核的 park_recheck 自派发返回后测清回
        // 环重查位，置位即回环顶重跑排水与出选（见其头注）。不问出选的理由：
        // 出选只决定「切给谁」，两个以上常驻任务轮转时大多数拍的出选都拿得到
        // 别的可选者，接在出选结果上让点就只在偶然出选为 None 的拍才触发
        // （常驻忙任务下 REAPQ 与 HT_DRAINQ 按批累积的那个形态）。跳过出选
        // 不丢账：出选的副作用（游标推进、lazy_unthrottle 重授预算）由环顶那次
        // 出选补做；cur 的片已燃尽（slice_left 归零、vruntime 已记账、
        // vdeadline 已重臂），等价于在这一拍被别的任务抢占，授片语义不变。
        // 代价 = 每个「有待办的片燃尽拍」多两次上下文切换，排空一次即止
        // （判据随队列清空而假）。CPU0 上 tick 入口排水（W3-KL4-b）通常已把
        // 待办清掉，这一支只在入口排水按锁序前提让位、或句柄排水队列一拍
        // （HT_DRAINQ_CHUNK 条）冲不完时才接手——被跳过的排水从此有上界。
        // 判据在 IRQ 语境算：全程原子读，零锁零分配。
        let reap_yield = reap_yield_due_now(cur);
        // 回收让点为真即跳过本次出选（见上注）；为假时本段与旧路逐位相同。
        let skip_pick = reap_yield || draining_cpu;
        // RQ 窗（c-2b）：出选 + 状态定形同窗——Running 置位 = 防对核偷取
        // 屏障（放锁前落定）；RR.tick 免锁在前（账本 RMW 化——见其调用点
        // 注）不入本窗，canary 打印/切换舞蹈在窗外（窗内禁切换）。
        let phys = rq_lock();
        let picked = if skip_pick {
            None
        } else {
            RR.pick_next_filtered(rq(), topo(), cur)
        };
        let mut go: Option<*mut Task> = None;
        let mut self_repicked = false;
        if let Some(next) = picked {
            let next_ptr: *mut Task = next;
            if next_ptr != cur {
                // G3-1a 断言补位（f4 M1 修复批）：tick 抢占支 = 第七切换入口
                //（函数入口不断言——expire/采样/LB 记账无切换语义的面不执法）。
                // 定形**前**断言：定形后才断言 = 违约时留下「已定形未切换」
                // 破态（cur=Ready/next=Running 但无切换发生）。
                assert_preempt_balanced("on_irq_tick（tick 抢占支）");
                (*cur).state = TaskState::Ready;
                (*next_ptr).state = TaskState::Running;
                go = Some(next_ptr);
            } else {
                // 出选又选中 cur 自己（环上唯一可选者）——出窗后按剩余预算
                // 补臂（见 rq_unlock 后注）。
                self_repicked = true;
            }
        }
        // F5（SMP-01 §3.5，2026-11-16 修）：限流垄断者强制让点——出选
        // None（无可选后继）而 cur 带限流位时，不得走「未切走路直回」
        // 续跑（THROTTLE 只挡再出选不挡续跑 = 限流被架空）。判据单源
        // [`throttle_yield_due`]；Ready 化在 RQ 窗内落定（同上抢占支的
        // 窗纪律）：限流者**在环保留**（不摘环——翻期解限后原环原位回
        // 场），清 Running = 解除 Running-elsewhere 自锁（否则本核 pick
        // 恒滤、对核偷不得，翻期也回不来）。配额跨线早于片燃尽的形态
        // （quota < quantum 配置）让点推迟到片终点——上界一个本带
        // quantum（CBS 期内超卖同界），非本刀执法面。
        // 强制让点判据两支共用下方切换舞（Ready 化在 RQ 窗内落定）：F5 限流
        // 让点的判据原样（见上注）；回收让点——`skip_pick` 为真时出选已跳过、
        // `go` 恒 None，判据由 `reap_yield` 兑现（限流让点的判据不因这一支
        // 改动）。
        let mut forced_yield = false;
        if go.is_none() && (throttle_yield_due(cur) || reap_yield || draining_cpu) {
            assert_preempt_balanced("on_irq_tick（强制让点支：F5 限流 / 回收待办）");
            (*cur).state = TaskState::Ready;
            forced_yield = true;
        }
        rq_unlock(phys);
        // 自选中补臂（arm_slice 收紧刀补审 2026-11-23）：出选又选中 cur
        // 自己时，pick 面可能已在环上把它解冻并重授预算（pick 头
        // lazy_unthrottle 见周期已到——vdeadline 落后形态）；此时它带新预算
        // 却配入口满片 rearm 的 CVAL，不补臂即续跑满片。与续跑补臂同一
        // 不变式（带预算 deadline 任务在跑且手里有剩余预算 ⇒ CVAL 收紧到
        // 剩余预算终点）；非 deadline 任务 dl_grant 不命中即返。
        // SAFETY: PSTATE.I=1（IRQ 屏蔽）；写 CNTV 系统寄存器；EL1；不持结构位。
        if self_repicked {
            unsafe { arm_budget_reslice(cur) };
        }
        if let Some(next_ptr) = go {
            // S19 护栏收口：rq_unlock 后零锁持有，先认领 next_ptr.on_cpu 再写 slice_left / note_switch。
            claim_next_on_cpu(next_ptr);
            (*next_ptr).slice_left = class_of_task(&*next_ptr).grant_cycles_of(&*next_ptr); // 预算授片分派刀(2026-11-19):dl_grant 双门先行(带预算 deadline→preempt_threshold),余回落 class 面(Unit=全局 slice/Band=本带 quantum)
            // 授片臂补位（arm_slice 收紧刀 2026-11-22·深度优化）：timer::handle
            // 的 rearm-before-EOIR 已在 IRQ 入口重编满片——预算片（budget<SLICE）
            // 收紧到片终点；入口满片 rearm 是硬底非精确面，漏此臂 = tick 派发
            // 形检测延迟照旧到下 tick 边界。
            // 满片授片下本臂**不是无条件 no-op**（补审 2026-11-23 勘正）：S-6
            // 夹取只在现臂严格晚于 now 且早于 want 时保 cur；入口件一若已把
            // CVAL 收紧到某个醒源截止 D，而 D 在本拍处理体内流逝（cur=D 不晚
            // 于 now），夹取保 cur 支不命中，本臂会把 CVAL 改写成更晚的时刻——
            // D 处的唤醒被推迟（≤SLICE），也破了件一「带着收紧后的 CVAL 离场」
            // 的不变式。故授片臂写过 CVAL 才复收紧醒源（单源包装
            // arm_after_grant_rt——补审 2026-11-24：原无条件形与其它派发点
            // 不同形，改条件形后常态零成本；本拍 cls.tick 内新置的带限流醒源
            // 不再由本臂顺带收紧，改由下一拍件一承接，至多迟一个满片）。
            // SAFETY: PSTATE.I=1（IRQ 屏蔽）；写 CNTV 系统寄存器；EL1；
            // rq_unlock 后不持结构位。
            arm_after_grant_rt(next_ptr);
            set_current(next_ptr);
            // S-6 ①：递增+打印迁共享 helper（全域口径，13 位位谱见
            // bump_switches 注——沿革九十四发现①
            // 收口；SMP 稳态忙对各占核时本支结构性冷，打印只挂此位 = 金丝雀
            // 0 条假败）。
            let crossed = bump_switches();
            hal::smp::note_switch_cpu(); // S-5a per-CPU 统计（本核独占写）
            activate_if_changed(cur, next_ptr);
            note_switch(cur, next_ptr, SwitchKind::Preempt);
            // 完整性走查（复盘雷 2 残留诊断）：金丝雀拍点顺带对账环/SLEEPQ。
            // 只在 tick 抢占支跑（rq_unlock 先行 + preempt_count 门挡 PRINT_LOCK 窗）。
            if crossed {
                integrity_check();
            }
            // 切出 cur：存 callee-saved+sp，载 next；ret 进 next（首切→trampoline，
            // 否则→next 上次切出处）。切回 cur 时续行于下一行。
            // S-2 E0 舞蹈（草案 3.1-3，五切走点之一）→ 3-1b KL 剥除：切走前
            // 无锁可放（3-1a 起结构窗已闭、KL 已退役）；**切走后不重取**——
            // 被打断者不持锁（可被抢占 ⟹ 不在屏蔽窗 ⟹ 非 SVC 主体），续行方
            // next 在它自己的挂起点按自身位自理。切走前仅剩
            // context_switch 纯 asm（零共享触达）；early return 防 cur
            // 恢复路径（本函数尾 + IRQ 收尾 eret）双重放锁。
            // SAFETY: PSTATE.I=1（IRQ 屏蔽）；prev/next 有效、不别名；next_ptr.on_cpu 已于块首认领。
            hal::task::context_switch_release(
                &raw mut (*cur).ctx,
                &raw const (*next_ptr).ctx,
                &raw const (*cur).on_cpu,
            );
            // 恢复点冲刷本核离场槽（被打断者不持锁，冲刷恒物理取 REAPQ 锁）。
            // SAFETY: PSTATE.I=1；无锁在身。
            unsafe { departed_flush() };
            return;
        }
        // F5 强制让点切换舞（判据/Ready 化在上方 RQ 窗内已毕；两支共用——F5
        // 限流让点与回收让点）：cur 让出核——CPU0/单核切 IDLE_TASK、副核回
        // park 探测环。回收让点支的承接：CPU0 切 IDLE_TASK 后落回 idle 环尾，
        // 环顶先排水后出选（排水经尾钩子冲 HT_DRAINQ、把待办位清假；让点者在
        // 环保留，照常回场）；副核切 park 环后落回 park_recheck 的派发调用行
        // 下，回环重查位已置——测清即回环顶重跑一次排水与出选，让点者直接被
        // 重查出选派发，不落回 park 环武装 wfi。中断语境只发催收、不排水：
        // 不取 REAPQ 锁、不碰分配器、不等 TLB 回执；深 park 的核没有 tick、靠
        // 环顶排水承接；常驻忙任务占核时排水由这一支逼出来。
        // 醒源护栏 =
        // nearest_deadline_park 已并入限流带截止（band::nearest_throttle_wake，
        // F5）**与被限流 DL 逐任务 vdeadline**（nearest_dl_throttle_wake，
        // S5-c 深 park 醒源刀 2026-11-18——护栏由带级补齐到逐任务级；载体 =
        // 停泊形 [`nearest_deadline_park`]，忙核形 [`nearest_deadline`] 刻意
        // 不并入——wf_be55303c 审查风暴修，2026-11-23 命名勘正）——
        // 停泊核在带翻期/vdeadline 到期时刻自醒，tick 入口 band_period_
        // sweep 翻期解限、park 环顶出选面 lazy_unthrottle 解冻后原任务
        // 回场；无此护栏深 park（mask CNTV 无 tick）= 让点变饿死。
        if forced_yield {
            if me != 0 {
                // 副核：block/exit 的 pick-None park 臂同形——set_current(null)
                // 空哨兵 + 切 sec_park_ctx；park_recheck 承接醒后再派发
                //（ stealing 兜底同在其环顶）。与那三个 park 切点的差别：回收
                // 让点的让点者是带着 Ready 留环走的，所以 `reap_yield` 为真时切
                // 走之前置回环重查位——park_recheck 自派发返回后据此回环顶重跑
                // 排水与出选，而不是直接返回去武装 wfi。F5 限流让点不置位：限流
                // 者留环而被出选过滤（出选得 None 即环上别无可选者），回环重跑
                // 的出选仍是 None、只会多一次偷取探测。返回处另按本核待办回环
                // （`reap_pending_here`）：自退出条目与被吞了 SGI 的跨核条目也经
                // 它排掉，不必等位；限流让点与它相交时（判据读数到派发返回之间
                // 对核压进条目或置起句柄待办），限流的副核会多绕一圈并做一次
                // 偷取探测才武装——微秒窗、零样本，见 park_recheck 环顶注。
                set_current(core::ptr::null_mut());
                if (*cur).ttbr0 != 0 {
                    hal::activate_aspace(0, 0);
                }
                bump_switches(); // S-6 ①：递增+打印共享 helper（A12 兑现）
                hal::smp::note_switch_cpu(); // S-5a per-CPU 统计（本核独占写）
                note_switch(cur, core::ptr::null_mut(), SwitchKind::Preempt);
                if reap_yield {
                    park_recheck_set();
                }
                // SAFETY: PSTATE.I=1（IRQ 屏蔽）；cur/park ctx 有效。被 park
                // 派发切回时续行于下一行 → return 回 IRQ 收尾 eret（tick
                // 抢占支同径；无 klock 配平——被打断者非 SVC 主体，与
                // yield park 臂的 klock 对舞不同源）。
                hal::task::context_switch_release(
                    &raw mut (*cur).ctx,
                    hal::smp::sec_park_ctx() as *const _,
                    &raw const (*cur).on_cpu,
                );
                // 恢复点冲刷本核离场槽（同上）。
                // SAFETY: PSTATE.I=1；无锁在身。
                unsafe { departed_flush() };
                return;
            }
            // CPU0/单核：block/exit 的 pick-None 臂同形——切 IDLE_TASK。
            // idle_loop 承接后续：环顶先排水，环非空（限流者或回收让点者在环
            // 保留）→「有活」支重选派发（限流支：每 tick 跑 band_period_
            // sweep，翻期即解限回场）；尽空则按 nearest_deadline_park（含限流
            // 带截止与被限流 DL 逐任务 vdeadline）武装停泊。
            let idle = addr_of_mut!(IDLE_TASK);
            claim_next_on_cpu(idle);
            // 切 idle 同律授片不 arm（block/exit pick-None 臂——idle_loop
            // 自管武装，arm 反引入空 tick）。idle 免疫：IDLE_TASK
            // prio/threshold 双零——dl_grant 双门结构性不满足，恒回落
            // Unit 臂（同值零漂移）。
            (*idle).slice_left = class_of_task(&*idle).grant_cycles_of(&*idle);
            set_current(idle);
            // S-6 ①：递增+打印共享 helper；金丝雀拍点顺带对账（tick 抢占支
            // 同款 crossed 门挡频率）。
            let crossed = bump_switches();
            hal::smp::note_switch_cpu(); // S-5a per-CPU 统计（本核独占写）
            activate_if_changed(cur, idle);
            note_switch(cur, idle, SwitchKind::Preempt);
            if crossed {
                integrity_check();
            }
            // SAFETY: PSTATE.I=1（IRQ 屏蔽）；cur/idle 有效不别名（cur 在环
            // 限流保留、IDLE 永不在环）。切回 cur（翻期解限后再派发）时
            // 续行于下一行 → return 回 IRQ 收尾 eret。
            hal::task::context_switch_release(
                &raw mut (*cur).ctx,
                &raw const (*idle).ctx,
                &raw const (*cur).on_cpu,
            );
            // 恢复点冲刷本核离场槽（同上）。
            // SAFETY: PSTATE.I=1；无锁在身。
            unsafe { departed_flush() };
            return;
        }
    }
    // 未切走路：直回（3-1b 起无 KL 配平义务；结构窗均已闭）。
}

/// 入队 SGI（`SGI_RESCHED_US`）接收侧半件（义务⑧ S-3b b-1）：CPU0 快速重调度。
///
/// b-1 排障实证的根因：跨核唤醒落 CPU0 队列后只等 tick（无 preempt-on-wake，
/// TCG 有效 tick ≈ SLICE_HZ/2 → 最长整片），而 CPU1 唤醒派发即时（park 环 +
/// SGI + 空 rq[1]）——**唤醒延迟不对称**让快核上的通道灌沟者每次抢走对端腾出
/// 的槽位（console 8 槽全满形态，svcmgr 等 `cur=0 want=2` 转到 10s 帽 -110 被
/// 杀）。本槽把 tickful 核的片尽轮转语义搬到事件面：SGI 到 = rq[0] 刚入新
/// 任务，立即旋转出选（**同 eff 也切**——探峰只防幻影出选，不限制同层轮转）。
/// 窗内例外（errata m2 注）：G3-1c-1 门在场（preempt_count>0）= 禁切窗，
/// 本槽闭门早退——「同 eff 也切」事件面语义窗内暂停，同 eff 诉求落下个
/// tick、严格更高者出窗检查点直切（分档详 print_window_enter 注）。
///
#[inline]
pub unsafe extern "C" fn scheduler_tick_entry(tf: &mut hal::trap::TrapFrame) {
    on_irq_tick(tf)
}

/// 帧无关 tick 入口（跨架构 tick ABI 的第二签名）：供没有
/// `hal::trap::TrapFrame` 类型的架构 HAL 调用——x86 独立工作区的
/// `sched_hal::on_tick_boundary` 接线目标。与 [`scheduler_tick_entry`] 同体
///（都落 [`on_irq_tick_inner`]），两条入口只在是否携带架构帧类型上分叉。
///
/// # Safety
/// IRQ 上下文（x86 IF=0，PIT ISR 内），与 `scheduler_tick_entry` 同合同。
pub unsafe extern "C" fn scheduler_tick_entry_bare() {
    // SAFETY: 同 scheduler_tick_entry 合同（IRQ 屏蔽）。
    unsafe { on_irq_tick_inner() }
}

/// 与 [`on_irq_tick`] 分立（为何不共用 tick 槽）：无 `timer::handle`（无
/// rearm——授片显式 `arm_slice`，同 [`try_preempt`]/yield/park_recheck 形）、
/// 无 `RR.tick` 片记账（SGI 不减片）、无 `expire_timeouts`/`par_sample`/
/// tick 计数（tick 语义面与遥测不稀释；全局 IRQ_TICKS 已退役——04 号审计
/// 机会三，tick 诊断面归分核影子 SmpCpu.ticks/note_tick）。「SGI 不进 tick 槽」纪律（S-3a
/// §9.5）不破——副核仍经 eret 回 park 环 `park_recheck` 单路径承接；本槽
/// 仅 tickful 核（CPU0）进，副核被 gate 挡在锁窗之外零共享触达。
///
/// # Safety
/// IRQ 上下文（`exception_irq` 经 SGI 槽调，`PSTATE.I=1`）；C-ABI fn 指针槽。
pub unsafe extern "C" fn on_sgi_resched(_tf: &mut hal::trap::TrapFrame) {
    if hal::smp::cpu_id() != 0 { return; } // 副核仍经 park 环派发。
    // 最后一颗 AP 退场后并行门可能已关；禁抢占、空环和未切换任务也须接手时钟。
    service_sleep_handoff();
    if !hal::smp::par_enabled() { return; }
    let cur = current_task();
    // 装饰窗护栏（同 on_irq_tick null 支；正常期 CPU0 current 恒非 null）。
    if cur.is_null() {
        return;
    }
    // G3-1c-1（console 写域解蔽）：禁切窗内 SGI 到——闭门不切。诉求分档
    // 承接（errata m2 勘正）：严格更高 eff 出窗检查点直切（µs 级），同
    // eff 轮转（本槽「同 eff 也切」语义）窗内被闭门、落本支下个 tick。
    // on_irq_tick 同款门，先于结构窗开启。原 g3-1a 配平断言退居防线位
    //（门后恒 count==0，零成本）。
    if preempt_count() > 0 {
        return;
    }
    assert_preempt_balanced("on_sgi_resched");
    // 幻影出选防线（同 try_preempt 注）：环上无他者必不出选，不消耗 head
    // 槽位。len 计 cur 自身（Running 仍驻环），≥2 = 有他者可出选。
    // RQ 窗（c-2b）：len 读 + 出选 + 状态定形同窗（len 读也是环面，同窗才
    // 不撕裂）；授片/切换在窗外（窗内禁切换）。
    let phys = rq_lock();
    let mut go: Option<*mut Task> = None;
    if rq().len() >= 2 {
        let picked = RR.pick_next_filtered(rq(), topo(), cur);
        if let Some(next) = picked {
            let next_ptr: *mut Task = next;
            if next_ptr != cur {
                (*cur).state = TaskState::Ready;
                (*next_ptr).state = TaskState::Running;
                go = Some(next_ptr);
            }
        }
    }
    if let Some(next_ptr) = go {
        // S18 切出结算：SGI 重调度也是切出点（2026-12-08 补齐），真要切才结算。
        // SAFETY: RQ 锁窗内、IRQ 屏蔽；cur / next 有效（见 settle_direct_switch）。
        unsafe { settle_direct_switch(cur, next_ptr, &mut go) };
    }
    rq_unlock(phys);
    if let Some(next_ptr) = go {
        // S19 护栏收口：rq_unlock 后零锁持有，先认领 next_ptr.on_cpu 再写 slice_left / note_switch。
        claim_next_on_cpu(next_ptr);
        (*next_ptr).slice_left = class_of_task(&*next_ptr).grant_cycles_of(&*next_ptr); // 预算授片分派刀(2026-11-19):dl_grant 双门先行(带预算 deadline→preempt_threshold),余回落 class 面(Unit=全局 slice/Band=本带 quantum)
        // 授片即重编（绝对截止时间纪律，同 try_preempt/park_recheck）：
        // SGI 入口无 timer::handle 的 rearm-before-EOIR，CVAL 不重编 =
        // 授片无界——必须显式 arm。预算片收紧臂单源 arm_after_grant
        // （arm_slice 收紧刀 2026-11-22·深度优化）；写过 CVAL 才复收紧醒源
        // （补审 2026-11-24——SGI 入口没有 tick 入口件一，授片臂写过 CVAL 时
        // 〔现臂已过期或预算片更早〕可能盖掉队列里更早的醒源截止）。
        // SAFETY: IRQ 屏蔽窗内；写 CNTV 系统寄存器；EL1；rq_unlock 后不持结构位。
        arm_after_grant_rt(next_ptr);
        set_current(next_ptr);
        // S-6 ① 补数：SGI resched 直切臂旧不计——跨核唤醒直切主干，同口径补齐。
        bump_switches();
        hal::smp::note_switch_cpu(); // S-5a per-CPU 统计（本核独占写）
        activate_if_changed(cur, next_ptr);
        note_switch(cur, next_ptr, SwitchKind::Preempt);
        // 切走前无锁可放 + 切后不重取（on_irq_tick 同款协议 3-1b 形，详彼处注）：
        // 被打断者不持锁（IRQ 屏蔽 ⇒ 非 SVC 主体），续行方按自身位自理。
        // SAFETY: PSTATE.I=1（IRQ 屏蔽）；prev/next 有效、不别名；next_ptr.on_cpu 已于块首认领。
        hal::task::context_switch_release(
            &raw mut (*cur).ctx,
            &raw const (*next_ptr).ctx,
            &raw const (*cur).on_cpu,
        );
        // 恢复点冲刷本核离场槽（被打断者不持锁，冲刷恒物理取 REAPQ 锁）。
        // SAFETY: PSTATE.I=1（IRQ 屏蔽）；无锁在身。
        unsafe { departed_flush() };
        // <- 被切回时续行于此（early-return：恢复路径经
        // IRQ 收尾 eret 回 cur 被断点——无锁可重取可放，防双重放锁）。
        return;
    }
    // 未切走路：直回（3-1b 起无 KL 配平义务；结构窗均已闭）。
}

/// S-3a 副核 park 重查（子案 §9.5 步 A）——自 `on_irq_tick` 的 cur==null
/// park 派发段整体迁出：**SGI 醒与 CNTV 醒收敛单路径**（exception_irq 的 SGI
/// 分支对副核只计数不派发——「SGI 不进 tick 槽」纪律不破；CPU0 侧 b-1 起经
/// [`on_sgi_resched`] 快速重调度，与本路径分立；两类 wfi 唤醒都经 eret
/// 回 secondary_main park 环后到此处）。
///
/// 语义与原段逐位同（RQ 窗出选 → 置 Running/授片/set_current →
/// activate → context_switch 入任务；切回点即本函数 context_switch
/// 调用行——任务侧 block/preempt 回 park 从此续行，return 回 park 环）。
/// 差异两处：①派发路径**自行 arm_slice**（S-3a ⑤二分——授片 arm ≠ rearm，
/// rearm 锚仍在 timer::handle IRQ 入口：原「CVAL 已满片终点」假设只成立于
/// CNTV 醒；SGI 醒无 CNTV IRQ，CVAL 或为深 park mask 残留，不重编 = 授片
/// 无界）；②出选窗之前先排本核 REAPQ 槽（[`reap_drain`]——回收排水刀：
/// 副核的排水点，深 park 的核没有 tick、靠本环顶承接）。
///
/// **回环重查**（回收排水刀评审 S-1；第二轮评审 S-2 加待办臂）：函数体是
/// 一个循环，每圈依次做 `util_idle_fold`、[`reap_drain`]、出选、偷取探测。
/// 两臂 [`dispatch_from_park_ctx`] 返回之后测清本核回环重查位
/// （[`park_recheck_take`]；置位点 = [`on_irq_tick`] 副核的回收让点支切回
/// park 环之前），或见本核仍有回收待办（[`reap_pending_here`]）——任一为真
/// 则 `continue` 回环顶重跑排水与出选，两者皆假才 `return`。回收让点者是
/// 带着 Ready 留环走的，环上有可选任务，直接返回会让 secondary_main 无条件
/// 武装 wfi、让它睡到下一次投向副核的中断。位只在回收让点时置：block、exit、
/// yield 三个既有 park 切点与 F5 限流让点都不置位，位臂不因它们多绕；三者
/// 返回时若本核槽非空或句柄排水待办，仍按待办臂回环一圈先排水再出选。不构
/// 成忙旋靠结构：两处 `continue` 都跟在一次真派发之后、环顶先排水，无货路径
/// 直接 `return`。两件留在循环里的理由：`assert_preempt_balanced` 每圈一次
/// ——断言面是「进切换原语」，每圈的派发是一个独立入口，自派发返回即一次切
/// 回点、须仍可切；`util_idle_fold` 每圈一次——回环重查那一圈折的是让点者
/// 刚才运行片段的真账（accum 里有它的 tick 入账）；待办臂多绕的那一圈折的
/// 可以是零，无害（每次 park pass 本就折一次）。`par_enabled` 早退留在循环
/// 之外：参与门只开不关（`par_enable` 是它唯一的运行期写点），且循环只在派
/// 发返回后继续，前提已是参与态。
///
/// 仅副核（secondary_main park 环）调用；CPU0 侧结构性不达（其 idle 不进
/// park 环——S-3b IDLE 深化件）。gate 未开 = 早退零共享触达（探测态轮询
/// 免疫：gate 开启由 park 环 arm_slice 周期醒承载，≤1 slice 内此处开始
/// 真派发）。
///
/// # Safety
/// PSTATE.I=1（park 环屏蔽窗内调用）；结构窗自管（RQ/偷取各自独立窗）。
pub unsafe fn park_recheck() {
    if !hal::smp::par_enabled() {
        return;
    }
    let me = hal::smp::cpu_id();
    if me >= berry_balface::PERCPU_SLOTS
        || (schedulable_cpu_mask() & (1u32 << me)) == 0
    {
        return;
    }
    // Scheduler v2.1：从 secondary_main 的 wfi() 醒来入场，结算上一轮停泊的实测睡眠时长。
    if let Some((measured_ticks, expected_ns, non_timer_irq)) =
        rq().park_idle_end(hal::timer::cntvct())
    {
        rq().record_idle_wake(
            hal::timer::ticks_to_ns(measured_ticks),
            expected_ns,
            non_timer_irq,
        );
    }
    loop {
        assert_preempt_balanced("park_recheck");
        // SMP-01：park 入口折一窗（util 冻结喂 EAS/overutil 跨核读者的收口
        //——深 park 无 tick = 折叠永不发生；本调用点 = park 环每 pass 的
        // 固定位，只触本核槽，契约见 crate::util::prepare_wait）。
        crate::util::prepare_wait(me);
        // 回收排水刀：环顶排本核 REAPQ 槽（与 CPU0 idle 环顶同形）——每次
        // park 环 pass 与每次回环重查的头一步。深 park 的核没有 tick，环顶是
        // 它自己的排水点：对核杀链按家核压进来的条目由随行的那发 SGI 把本核
        // 叫醒送到这里，tick 的回收让点经回环重查位回到这里。环顶排水之后还
        // 会有待办的三形由派发返回处的回环重查兜住（评审 S-2）：tick 的回收
        // 让点（位置过）；本核的自退出条目（经 block/exit/yield 的 park 切点
        // 入槽——那三条切点返回时位未置）；对核压进来的跨核条目——本核在跑
        // 任务时随行 SGI 被服务掉但对副核零调度效果，任务燃尽前经那三条切点
        // 回 park 时同样不过环顶。派发返回时本核槽非空或句柄排水待办
        // （[`reap_pending_here`]）即多绕一圈先排水再出选：每圈先排水，再一次
        // continue 要么要求位被 tick 置过、要么要求派发返回时真有待办，不会
        // 空转。F5 限流让点在 tick 判据读数那一刻无待办；读数到派发返回之间
        // 对核压进条目或置起句柄待办时，本臂会多绕一圈并做一次偷取探测才武装
        // （微秒窗、零样本，笔记 Alternatives 为限流让点否决的形）。更晚入槽
        // 的条目（读数之后）的 SGI 落在屏蔽的 park 环里即 pending，wfi 当场醒。
        // 此刻 current 为空：持有位记在 `NULL_HELD` 本核槽（只在延杀包络内
        // 非零，包络外恒零 ⇒ `held_test` 假），走物理取放；零锁持有（RQ 窗/
        // 偷取窗在后），尾钩子自取 KL。排水不切换、纯释放。
        // 多核延杀（延杀刀）：副核没有 tick 入口排水之外的常驻醒源，深 park
        // 靠对核那一发延杀踢回到这里——环顶先把本环上带标的闲者收尽（排空：
        // 单杀即返会让剩余带标者与钩子唤醒的同核任务一起困在深 park），再
        // 排水。此刻 CURRENT 为空，收割包络的持有位记在 NULL_HELD 本核槽。
        // 快门为零（常态）零动作。
        if KILL_PENDING.load(Ordering::Relaxed) != 0 {
            // SAFETY: PSTATE.I=1；park 环顶零结构锁、KL 不在身。
            while unsafe { kill_one_flagged_local() } {}
        }
        reap_drain();
        if hal::smp::cpu_phase(me) == hal::smp::CpuPhase::Draining {
            // Draining owner 只负责排空自己的 Ready RQ；绝不能在排水后
            // 继续本地pick或偷取别核任务，否则下线核会重新获得Running。
            let moved = drain_ready_tasks(me, 4);
            reap_drain();
            if moved.remaining != 0 {
                if moved.blocked && moved.moved == 0 {
                    // 没有可前进的迁移，进入低功耗等待控制面/目标核改变
                    // 拓扑；不在此处忙旋，也不执行任何新任务。
                    park_prepare_idle();
                    return;
                }
                continue;
            }
            park_prepare_idle();
            return;
        }
        // S-3b（F8）：peek 只读版退役——本核队列游标私有，无回卷饥饿面；
        // 出选即消费版（advance_past 推进本核 FIFO）。my_cur=null：park 态
        // 环上无 Running 残留（任务离环只在 block/exit，切回 park 前已离）
        // ——回环重查那一圈同理：让点者已置 Ready，环上没有 Running 者。
        // RQ 窗（c-2b）：出选 + 置 Running 同窗（防偷屏障——派发 helper 首行
        // 同值重写幂等，为偷取臂保留）；切换在窗外。
        let phys = rq_lock();
        let picked: Option<*mut Task> = RR
            .pick_next_filtered(rq(), topo(), core::ptr::null_mut())
            .map(|n| n as *mut Task);
        if let Some(np) = picked {
            (*np).state = TaskState::Running;
        }
        rq_unlock(phys);
        if let Some(next) = picked {
            let next_ptr: *mut Task = next;
            // S-2b 派发计数（排障期诊断面随段迁入）：note_dispatch/disp_cnt 本体
            // 必保——PAR absent 尾注 d1= 的数据源（smoke-smp 硬断言 d1>0）；
            // 探针族退役刀（2026-11-19）撤前 8 次 sS2b: disp 打名（宿主零消费者）。
            hal::smp::note_dispatch();
            // S-3b b-2：派发尾提取 [`dispatch_from_park_ctx`]（本核出选与偷取
            // 同径；置 Running/授片/显式 arm/set_current/SWITCHES/激活/切入
            // 全在 helper——S-3a ⑤二分的授片侧语义不变）。
            // SAFETY: PSTATE.I=1（park 环屏蔽窗）；结构锁窗在 helper 体内已闭。
            dispatch_from_park_ctx(next_ptr);
            // 回环重查（见环顶注）：位置过、或派发返回时本核仍有回收待办
            // （槽非空或句柄排水待办），即回环顶重跑排水与出选。
            if park_recheck_take() || reap_pending_here() {
                continue;
            }
            park_prepare_idle();
            return;
        }
        // S-3b b-2 件①（子案 §9.6，义务②）：本核无货 → 偷取探测（对核环首
        // eligible 用户任务——F-E2 双过滤见 [`try_steal_one`]）；偷到随迁 home
        // 后与本核出选**同径派发**（LB 记账面同格——件④ per-child 归因的机制
        // 前提）。
        if let Some(next_ptr) = try_steal_one(true) {
            // 同上：note_dispatch 必保（d1 数据源）；前 8 次 sS2b: steal 打名随
            // 探针族退役刀（2026-11-19）撤（宿主零消费者）。
            hal::smp::note_dispatch();
            // SAFETY: PSTATE.I=1（park 环屏蔽窗）；结构锁窗在 helper 体内已闭。
            dispatch_from_park_ctx(next_ptr);
            // 回环重查（同上臂：位置过、或派发返回时本核仍有回收待办）。
            if park_recheck_take() || reap_pending_here() {
                continue;
            }
            park_prepare_idle();
            return;
        }
        // 无货：直回环（park_arm 承接武装策略；3-1b 起无 KL 配平义务）。
        park_prepare_idle();
        return;
    }
}

/// Scheduler v2.1：副核 `park_recheck` 返回 `secondary_main` 执行 `wfi()` 前调用，
/// 按最近定时截止预测本核最优 C-State 并暂存入睡锚点，供下一次 `park_recheck` 醒来入场时
/// 回喂实测睡眠时长与唤醒来源。
#[inline]
unsafe fn park_prepare_idle() {
    let deadline = nearest_deadline_park();
    let now = hal::timer::cntvct();
    let next_timer_ns = match deadline {
        Some(d) => hal::timer::ticks_to_ns(d.saturating_sub(now)),
        None => u64::MAX,
    };
    let q = rq();
    let cstate = select_local_idle(q, next_timer_ns);
    let cpu = hal::smp::cpu_id();
    record_cpu_last_cstate(cpu, cstate);
    crate::dvfs::dvfs_cpu_idle(cpu);
    q.park_idle_begin(now, deadline, next_timer_ns);
    // 切片 11：副核空闲退避。副核此前每片（SLICE_HZ=10 → 100 ms）照醒一次，哪怕无事可做
    //——`mask()`/`arm_at(d)` 只在 CPU0 的 `idle_loop`，副核 park 只记 deadline 不编程。
    // 现在按本核**连续空闲 tick 数**指数退避：下次唤醒 = min(截止, slice·2^n)，n 封顶
    // IDLE_BACKOFF_MAX_POW（100→200→400→800 ms）。任何派发（arm_after_grant）清零 n。
    // 入队唤醒走 reschedule IPI，与定时器无关；退避上限同时是对 IPI 漏发的安全网——
    // 最坏延迟有界（≤8 片），不是永久停摆。截止更早时按截止精确武装。
    arm_idle_backoff(cpu, deadline, now);
}

/// 副核空闲退避的武装本体（切片 11）：按本核连续空闲 tick 数 n 武装
/// `min(截止, slice·2^n)`，n 封顶 [`IDLE_BACKOFF_MAX_POW`]；CPU0 与未 init 定时器不动。
/// [`park_prepare_idle`] 与 [`park_arm_probe_timer`] 共用。
unsafe fn arm_idle_backoff(cpu: usize, deadline: Option<u64>, now: u64) -> bool {
    if cpu == 0 {
        return false;
    }
    let slice = hal::timer::slice_cycles();
    if slice == 0 {
        return false;
    }
    let n = IDLE_STREAK[cpu].fetch_add(1, Ordering::Relaxed).min(IDLE_BACKOFF_MAX_POW);
    let backoff = slice.saturating_mul(1u64 << n);
    let want = now.wrapping_add(backoff);
    let arm = deadline.map_or(want, |d| d.min(want));
    // arm_at 合同：IRQ 屏蔽窗。park_recheck 可能以 IF=1 进入（x86 AP 环在
    // iretq 之后、aarch64 在 eret 之后回环顶），这里自行屏蔽。
    let saved = hal::irq_save();
    hal::timer::arm_at(arm);
    hal::irq_restore(saved);
    true
}

/// 副核 park 环的空闲态选择（切片 13）：与 BSP `idle_loop` 同一套 TEO 选择——预测空闲 =
/// 本次武装的时长（par 开：到最近截止；par 未开：退避 slice·2^n），受 `idle_lat` 约束与
/// [`idle_depth_limit`]（在线 + SMT 兄弟空闲）钳制；选中深度记进 `CPU_LAST_CSTATE`。
/// 此前副核写死 `idle_wait(0)`，800 ms 的退避窗也只进最浅的 wfi。
pub fn park_idle_depth(expected_ns: u64) -> usize {
    let cpu = hal::smp::cpu_id();
    if idle_depth_limit(cpu) == 0 {
        return 0;
    }
    let limit = crate::tier::idle_lat_constraint_ns().min(expected_ns);
    let depth = unsafe { rq_of(cpu).select_idle_cstate(idle_next_timer_ns(expected_ns), limit) };
    record_cpu_last_cstate(cpu, depth);
    depth
}

/// 副核 park 环的唤醒记账（喂 TEO）：`measured_ns` = 实际睡的时长，`expected_ns` = 选择时的
/// 预测，`non_timer_irq` = 是否被非定时器事件（IPI/外设）提前唤醒。
pub fn park_idle_wake(measured_ns: u64, expected_ns: u64, non_timer_irq: bool) {
    let cpu = hal::smp::cpu_id();
    unsafe { rq_of(cpu).record_idle_wake(measured_ns, expected_ns, non_timer_irq) };
}

/// 副核刚武装的退避时长（ns）：`park_arm_probe_timer` 之后调用，`n = min(streak−1, 封顶)`。
pub fn park_idle_streak_ns() -> u64 {
    let cpu = hal::smp::cpu_id();
    let n = IDLE_STREAK[cpu].load(Ordering::Relaxed).saturating_sub(1).min(IDLE_BACKOFF_MAX_POW as u64) as u32;
    hal::timer::ticks_to_ns(hal::timer::slice_cycles().saturating_mul(1u64 << n))
}

/// par 未开阶段（bringup 后、PAR gate 前）副核 park 环的定时器武装。`park_recheck`
/// 在 par 未开时直接早退、不经 `park_prepare_idle`，arch 的副核循环此前只好自己
/// `arm_slice()`——每 100 ms 一跳，退避在 aarch64 上一行都没生效过（实测 settle 1 s
/// 内每 AP 5 跳）。现在走同一套退避；有截止按截止。返 false = 定时器未 init 或本核
/// 是 CPU0，调用方自行兜底。DAIF/IF 屏蔽窗内调用（arch 副核环 wfi 前）。
pub fn park_arm_probe_timer() -> bool {
    let deadline = unsafe { nearest_deadline_park() };
    let now = hal::timer::cntvct();
    unsafe { arm_idle_backoff(hal::smp::cpu_id(), deadline, now) }
}

/// 副核连续空闲 tick 数（切片 11）：`park_prepare_idle` 递增，`arm_after_grant` 清零。
const IDLE_BACKOFF_MAX_POW: u64 = 3;
static IDLE_STREAK: [AtomicU64; berry_balface::PERCPU_SLOTS] =
    [const { AtomicU64::new(0) }; berry_balface::PERCPU_SLOTS];

/// Scheduler v2.1：每核最近一次 TEO/Menu 空闲预测选中的 C-State 索引（`0..=3`）。
/// 独立纯原子数组（零 `static mut`、零 `UnsafeCell`），消除跨核构造含 `Cell` 字段的
/// `&Runqueue` 共享引用触发的 Rust 别名 UB。
static CPU_LAST_CSTATE: [AtomicU8; berry_emface::MAX_CPUS_V2] =
    [const { AtomicU8::new(0) }; berry_emface::MAX_CPUS_V2];

#[inline]
fn record_cpu_last_cstate(cpu: usize, state: usize) {
    if cpu < berry_emface::MAX_CPUS_V2 {
        CPU_LAST_CSTATE[cpu].store(state as u8, Ordering::Relaxed);
    }
}

/// 物理执行核的状态建议不是单个 SMT 线程的私事。无 SMT 描述时不扫其它核；
/// 保留核、仍在排空的同胞都可能有工作。只读已发布的原子环长，不取对核锁。
fn idle_depth_limit(cpu: usize) -> usize {
    if hal::smp::cpu_phase(cpu) != hal::smp::CpuPhase::Online { return 0; }
    if HAS_SMT.load(Ordering::Acquire) {
        let mut peers = SMT_PEERS[cpu].load(Ordering::Relaxed) & reap_target_cpu_mask();
        while peers != 0 {
            let peer = peers.trailing_zeros() as usize;
            peers &= peers - 1;
            if peer_load(peer).0 != 0 { return 0; }
        }
    }
    berry_tickface::DEFAULT_ARM_CSTATES.len() - 1
}

fn select_local_idle(q: &Runqueue, next_timer_ns: u64) -> usize {
    if idle_depth_limit(hal::smp::cpu_id()) == 0 { return 0; }
    // 平台深睡偏置只放宽回本时间，不能放宽真实退出时间或尾延迟预算。
    let limit = crate::tier::idle_lat_constraint_ns().min(next_timer_ns);
    q.select_idle_cstate(idle_next_timer_ns(next_timer_ns), limit)
}

/// 启动自测观测物理同胞与生命周期门，不修改预测历史。
pub fn idle_depth_limit_kt(cpu: usize) -> usize {
    assert!(!hal::smp::par_enabled() && cpu < SMT_PEERS.len());
    idle_depth_limit(cpu)
}

/// Wave 2CB：`select_idle_cstate` 的预测驻留输入偏置——激进深睡档
///（C1 小核穿戴）把 `next_timer_ns` ×2，让更深 C-State 的
/// `min_residency` 回本判据提前一倍；其余档恒等（×1 零漂移）。
/// 只偏置**选档输入**；`record_idle_wake` 的实测回喂与
/// `park_idle_begin` 的 `expected_ns` 保持原值（预测器学习面不吃倍率）。
#[inline]
fn idle_next_timer_ns(next_timer_ns: u64) -> u64 {
    next_timer_ns.saturating_mul(crate::tier::idle_residency_scale())
}

/// Scheduler v2.1：返回当前系统在线 CPU 数（至少 1、至多 `MAX_CPUS_V2`），
/// 供 `dvfs.rs` 与 `em_is_symmetric_online` 使用真实整机核数，避免在 4/8/16 核异构拓扑上
/// 评估 CPU0 时漏看高号 Big/Prime 簇而误判对称。
#[inline]
pub fn nr_online_cpus() -> usize {
    hal::smp::online_cpu_mask().count_ones().max(1) as usize
}

/// Scheduler v2.1：在线 CPU 位图（`bit i = 1` 表示 CPU i 在线）。
/// 直接消费 HAL SMP 真源，因此可表达稀疏在线拓扑；`set_nr_cpus(n)` 的旧测试
/// 兼容面仍由 HAL 生成连续低位掩码。
#[inline]
pub fn online_cpu_mask() -> u32 {
    hal::smp::online_cpu_mask()
}

#[inline]
pub fn cpu_phase_epoch(cpu: usize) -> u64 {
    hal::smp::cpu_phase_epoch(cpu)
}

/// CPU下线前的瞬时排空快照。它只报告状态，不执行迁移或锁操作；调用者
/// 必须在 owner 的 IRQ/调度排空窗口内反复确认，避免把一次快照误当成 ACK。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuDrainSnapshot {
    pub valid: bool,
    pub phase: hal::smp::CpuPhase,
    pub phase_epoch: u64,
    pub raw_online: bool,
    pub rq_len: usize,
    pub current_raw: u64,
    pub departed: bool,
    pub reapq_len: usize,
    pub transit_pending: bool,
    pub transit_token: u64,
}

/// 读取指定核的排空相关状态；越界返回全空快照。
/// 该结构由多个独立原子快照组成，调用者必须在 owner/锁窗口内重复读取，
/// 不得把一次读取当作跨核迁移 ACK。
#[inline]
pub fn cpu_drain_snapshot(cpu: usize) -> CpuDrainSnapshot {
    if cpu >= berry_balface::PERCPU_SLOTS {
        return CpuDrainSnapshot {
            valid: false,
            phase: hal::smp::CpuPhase::Offline,
            phase_epoch: 0,
            raw_online: false,
            rq_len: 0,
            current_raw: 0,
            departed: false,
            reapq_len: 0,
            transit_pending: false,
            transit_token: 0,
        };
    }
    // SAFETY: len 是原子免锁读；current/departed 仅做原始快照；不触环结构。
    let phase = hal::smp::cpu_phase(cpu);
    let phase_epoch = hal::smp::cpu_phase_epoch(cpu);
    let raw_online = (hal::smp::online_cpu_mask() & (1u32 << cpu)) != 0;
    let rq_len = peer_load(cpu).0;
    let current_raw = hal::smp::cpu_current_raw(cpu);
    let departed = DEPARTED[reapq_slot(cpu)].load(Ordering::Acquire) != core::ptr::null_mut();
    let reapq_len = reapq_len_cpu(cpu);
    let transit_token = STEAL_TRANSIT_EPOCH[cpu].load(Ordering::Acquire);
    let transit_pending = transit_token != 0
        || !STEAL_TRANSIT[cpu].load(Ordering::Acquire).is_null()
        || TRANSIT_OUT[cpu].v.load(Ordering::Acquire) != 0;
    CpuDrainSnapshot { valid: true, phase, phase_epoch, raw_online, rq_len, current_raw, departed, reapq_len, transit_pending, transit_token }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuOwnerAck {
    pub cpu: usize,
    pub phase: hal::smp::CpuPhase,
    pub phase_epoch: u64,
    pub transit_token: u64,
    pub reapq_epoch: u64,
    pub quiescent: bool,
    pub block_code: u8,
}

#[inline]
pub fn cpu_owner_ack(cpu: usize) -> CpuOwnerAck {
    let first = cpu_drain_snapshot(cpu);
    let reap_before = if first.valid { reapq_epoch_cpu(cpu) } else { 0 };
    let snap = cpu_drain_snapshot(cpu);
    let reapq_epoch = if snap.valid { reapq_epoch_cpu(cpu) } else { 0 };
    let block_code = if first != snap || reap_before != reapq_epoch {
        9 // 结构变化：当前一对样本不构成稳定 owner ACK
    } else {
        drain_block(snap, hal::smp::CpuPhase::Draining).map_or(0, CpuDrainBlock::code)
    };
    CpuOwnerAck {
        cpu,
        phase: snap.phase,
        phase_epoch: snap.phase_epoch,
        transit_token: snap.transit_token,
        reapq_epoch,
        quiescent: block_code == 0,
        block_code,
    }
}


#[inline]
pub const fn cpu_owner_ack_summary(ack: CpuOwnerAck) -> u32 {
    (ack.block_code as u32)
        | ((ack.phase as u32) << 8)
        | ((ack.quiescent as u32) << 16)
        | (((ack.phase_epoch != 0) as u32) << 17)
        | (((ack.transit_token != 0) as u32) << 18)
        | (((ack.reapq_epoch != 0) as u32) << 19)
}


#[inline]
pub fn cpu_drain_quiescent(cpu: usize) -> bool {
    cpu_owner_ack(cpu).quiescent
}
/// 读取排空门的结构化结果，供控制面记录失败原因并区分无效核、阶段不符和残留对象。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuDrainBlock {
    InvalidCpu,
    PhaseMismatch(hal::smp::CpuPhase),
    RawOffline,
    RqNotEmpty,
    CurrentActive,
    DepartedPending,
    ReapqNotEmpty,
    TransitPending,
}

impl CpuDrainBlock {
    /// Stable telemetry/control-plane code; never expose enum discriminants.
    #[inline]
    pub const fn code(self) -> u8 {
        match self {
            Self::InvalidCpu => 1,
            Self::PhaseMismatch(_) => 2,
            Self::RawOffline => 3,
            Self::RqNotEmpty => 4,
            Self::CurrentActive => 5,
            Self::DepartedPending => 6,
            Self::ReapqNotEmpty => 7,
            Self::TransitPending => 8,
        }
    }

    /// Returns the observed phase for PhaseMismatch, otherwise None.
    #[inline]
    pub const fn observed_phase(self) -> Option<hal::smp::CpuPhase> {
        match self {
            Self::PhaseMismatch(phase) => Some(phase),
            _ => None,
        }
    }
}
#[inline]
pub fn cpu_drain_block_reason(cpu: usize) -> Option<CpuDrainBlock> {
    drain_block(cpu_drain_snapshot(cpu), hal::smp::CpuPhase::Draining)
}

fn drain_block(s: CpuDrainSnapshot, phase: hal::smp::CpuPhase) -> Option<CpuDrainBlock> {
    if !s.valid { return Some(CpuDrainBlock::InvalidCpu); }
    if s.phase != phase { return Some(CpuDrainBlock::PhaseMismatch(s.phase)); }
    if !s.raw_online { return Some(CpuDrainBlock::RawOffline); }
    if s.rq_len != 0 { return Some(CpuDrainBlock::RqNotEmpty); }
    if s.current_raw != 0 { return Some(CpuDrainBlock::CurrentActive); }
    if s.departed { return Some(CpuDrainBlock::DepartedPending); }
    if s.reapq_len != 0 { return Some(CpuDrainBlock::ReapqNotEmpty); }
    if s.transit_pending { return Some(CpuDrainBlock::TransitPending); }
    if !epoch_token_compatible(s.transit_token, s.phase_epoch) {
        return Some(CpuDrainBlock::TransitPending);
    }
    None
}
/// owner 驱动的 Ready 批量迁核结果。`moved` 是本轮成功迁移的任务数，
/// `blocked` 表示目标核不可调度或源核仍有不可迁移任务。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuDrainMoveResult {
    pub moved: usize,
    pub remaining: usize,
    pub blocked: bool,
}

/// 将 Draining CPU 上可跨核的 Ready 任务迁移到当前在线的 schedulable CPU。
///
/// 这是 owner 状态机的第一步：只操作 Ready/RQ，不触碰 current、DEPARTED
/// 或 REAPQ；不可迁移任务保留在源队列并通过 `blocked` 暴露给控制面。
/// 每轮只持一个 RQ 锁，迁移采用「源摘除 → 放锁 → 目标入队」顺序，
/// 与 steal 的无双持锁序一致。
#[inline]
pub fn drain_ready_tasks(cpu: usize, budget: usize) -> CpuDrainMoveResult {
    let owner = hal::smp::cpu_id() as usize;
    if cpu >= berry_balface::PERCPU_SLOTS {
        return CpuDrainMoveResult { moved: 0, remaining: 0, blocked: false };
    }
    if budget == 0 {
        let remaining = peer_load(cpu).0;
        return CpuDrainMoveResult { moved: 0, remaining, blocked: remaining != 0 };
    }
    if owner != cpu || hal::smp::cpu_phase(cpu) != hal::smp::CpuPhase::Draining {
        return CpuDrainMoveResult { moved: 0, remaining: peer_load(cpu).0, blocked: true };
    }
    let flags = hal::irq_save();
    hal::disable_irq();
    // SAFETY: owner 只在零结构锁窗做两段式迁移，IRQ 全程屏蔽。
    let result = unsafe {
        if rq_held_get() != 0 || held_test(HELD_REAPQ) || hal::kern_lock::kl_held() {
            CpuDrainMoveResult { moved: 0, remaining: peer_load(cpu).0, blocked: true }
        } else {
            drain_ready_owned(cpu, budget)
        }
    };
    hal::irq_restore(flags);
    result
}

/// # Safety
/// IRQ 屏蔽、无结构锁，源核正排空；仅本核 owner 或并行门关闭期间的独占测试。
unsafe fn drain_ready_owned(cpu: usize, budget: usize) -> CpuDrainMoveResult {
    let online = schedulable_cpu_mask() & !(1u32 << cpu);
    let (mut lens, caps, _) = snapshot_peer_loads(online);
    let reserved = topo_reserved_mask();
    let llc = topo_llc_mask(cpu);
    let mut kick_mask = 0u32;
    let mut moved = 0usize;
    let mut blocked = false;
    let mut candidates = online;
    while moved < budget {
        candidates &= schedulable_cpu_mask();
        let mut mask = candidates;
        while mask != 0 {
            let dst = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            if STEAL_TRANSIT_EPOCH[dst].load(Ordering::Acquire) != 0 {
                candidates &= !(1 << dst);
            }
        }
        if candidates == 0 { break; }
        let (victim, target, reservation_epoch) = unsafe {
            let phys = rq_lock_of(cpu);
            let rq = rq_of(cpu);
            let Some(head) = rq.head() else {
                rq_unlock_of(cpu, phys);
                break;
            };
            let mut cur = head;
            let mut chosen = None;
            loop {
                let p = cur.as_ptr();
                if (*p).state == TaskState::Ready && !(*p).on_cpu.load(Ordering::Acquire) {
                    let task = &*p;
                    let allowed = if berry_balface::cross_cpu_eligible(task.spread, task.ttbr0) {
                        // 亲和（硬约束）：排空目标也须在 mask 内；交集空（亲和核全下线）回退全集
                        // ——不饿死（与 place() 同律）。
                        let base = candidates & !reserved;
                        let pinned = base & task.affinity;
                        if pinned != 0 { pinned } else { base }
                    } else {
                        candidates & 1 // 无用户地址空间等只可回到主核
                    };
                    let latency = task.prio_effective > 0 || matches!(task.intent_effective,
                        crate::intent::INTENT_LATENCY_CRITICAL | crate::intent::INTENT_INTERACTIVE);
                    if let Some(dst) = berry_balface::drain_target_cpu(
                        allowed, &lens, &caps, berry_peltface::min_capacity_for(task.effective_demand()),
                        latency, llc,
                    ) {
                        chosen = Some((cur, dst));
                        break;
                    }
                }
                let next = (*p).rq_next.get().expect("drain_ready_tasks: broken RQ link");
                if next == head { break; }
                cur = next;
            }
            let Some((v, target)) = chosen else {
                blocked = rq.len() != 0;
                rq_unlock_of(cpu, phys);
                break;
            };
            let epoch = hal::smp::cpu_phase_epoch(target);
            if !steal_transit_reserve(cpu, target, v.as_ptr(), epoch) {
                rq_unlock_of(cpu, phys);
                candidates &= !(1 << target);
                continue;
            }
            rq.unlink(v);
            rq_unlock_of(cpu, phys);
            (v, target, epoch)
        };
        unsafe {
            let p = victim.as_ptr();
            let phys = rq_lock_of(target);
            if !transit_accepts(target, p, reservation_epoch) {
                rq_unlock_of(target, phys);
                rollback_transit(cpu, target, victim);
                candidates &= !(1 << target);
                continue;
            }
            (*p).home_cpu = target as u8;
            class_of_task(&*p).enqueue_on(&mut *p, rq_of(target));
            steal_transit_clear(cpu, target, p);
            rq_unlock_of(target, phys);
        }
        lens[target] = lens[target].saturating_add(1);
        kick_mask |= 1 << target;
        moved += 1;
    }
    let remaining = peer_load(cpu).0;
    let kick_mask = kick_mask & reap_target_cpu_mask();
    if kick_mask != 0 && hal::smp::par_enabled() {
        // 每个成功接收的目标至多一踢；目的核若已开始排空仍需唤醒它处理存量。
        core::sync::atomic::fence(Ordering::Release);
        unsafe {
            hal::gic::send_sgi(hal::gic::SGI_RESCHEDULE, hal::gic::SgiTarget::List(kick_mask));
        }
    }
    CpuDrainMoveResult { moved, remaining, blocked: blocked || remaining != 0 }
}
/// 读取架构层 CPU 生命周期阶段。
#[inline]
pub fn cpu_phase(cpu: usize) -> hal::smp::CpuPhase {
    hal::smp::cpu_phase(cpu)
}

/// 控制面在取任何结构锁之前检查锁序。退出时恢复进入前的 IRQ 状态。
fn phase_window(cpu: usize, op: impl FnOnce() -> bool) -> bool {
    if cpu == 0 || cpu >= berry_balface::PERCPU_SLOTS { return false; }
    let saved = hal::irq_save();
    hal::disable_irq();
    // SAFETY: 本核 IRQ 屏蔽，仅读本核的持锁位。
    let changed = rq_held_get() == 0 && !unsafe { held_test(HELD_REAPQ | HELD_TABLE) }
        && !hal::kern_lock::kl_held() && op();
    hal::irq_restore(saved);
    changed
}

/// # Safety
/// 只在 phase_window 内调用。按 RQ → REAPQ 顺序提交，锁内不发 IPI、不分配。
unsafe fn commit_phase(cpu: usize, commit: impl FnOnce() -> bool) -> bool {
    rq_acquire(cpu);
    reapq_acquire();
    let changed = commit();
    reapq_release();
    rq_release(cpu);
    changed
}

fn phase_transaction(cpu: usize, commit: impl FnOnce() -> bool) -> bool {
    // SAFETY: phase_window 已屏蔽 IRQ 并验证核号和锁序。
    phase_window(cpu, || unsafe { commit_phase(cpu, commit) })
}

/// 仅在当前 RQ、DEPARTED、REAPQ、迁移和 current 都为空时推进到 Quiesced。
#[inline]
pub fn quiesce_cpu_if_drained(cpu: usize) -> bool {
    phase_transaction(cpu, || cpu_drain_quiescent(cpu) && hal::smp::mark_cpu_quiesced(cpu))
}
/// CPU bring-up 完成后的显式在线发布。
#[inline]
pub fn publish_cpu_online(cpu: usize) {
    if hal::smp::par_enabled() {
        let _ = republish_cpu_online(cpu);
    } else {
        hal::smp::publish_cpu_online(cpu);
    }
}

/// 关闭新放置。Online→Draining 不改变旧任务的回收归属，须将尚未排空的
/// REAPQ 一起交给新阶段，否则它们会被代际校验永远挡在排水入口。
pub fn begin_cpu_offline(cpu: usize) -> bool {
    let changed = phase_transaction(cpu, || {
        let epoch = hal::smp::cpu_phase_epoch(cpu);
        if !reapq_epoch_compatible(cpu, epoch) || !hal::smp::begin_cpu_offline(cpu) {
            return false;
        }
        if reapq_len_slot(cpu) != 0 {
            let token = epoch_token_expected(hal::smp::cpu_phase_epoch(cpu));
            REAPQ_EPOCH[cpu].store(token, Ordering::Release);
        }
        true
    });
    if changed { crate::tier::topology_changed(); }
    if changed && hal::smp::par_enabled() && cpu != hal::smp::cpu_id() {
        core::sync::atomic::fence(Ordering::Release);
        // SAFETY: 已从 Online 进入 Draining，物理核仍在场。
        unsafe { hal::gic::send_sgi(hal::gic::SGI_RESCHEDULE, hal::gic::SgiTarget::List(1 << cpu)); }
    }
    changed
}

/// owner 完成排空后推进到 Quiesced；内部强制验证 RQ、current、DEPARTED、REAPQ
/// 均为空，失败时保持 Draining。
#[inline]
pub fn mark_cpu_quiesced(cpu: usize) -> bool {
    quiesce_cpu_if_drained(cpu)
}

/// # Safety
/// cpu 为刚下线的合法副核；从提交前到此处一直持有 SQ，链与闹钟账本同代。
unsafe fn rehome_timed_sleepers_locked(cpu: usize) -> bool {
    let alarm = &TIMED_SLEEPERS[cpu];
    let mut left = alarm.count.load(Ordering::Relaxed);
    if left == 0 { return false; }
    // 按 deadline 升序。移完本核有限项即停，不扫纯事件等待的长尾。
    let head = sleepq().head.get();
    let mut cur = head;
    while let Some(node) = cur {
        let task = node.as_ptr();
        if (*task).wait_deadline == u64::MAX { break; }
        if (*task).home_cpu as usize == cpu {
            (*task).home_cpu = 0;
            left -= 1;
            if left == 0 { break; }
        }
        cur = (*task).sleep_next.get();
    }
    assert_eq!(left, 0, "offline: missing timed sleepers");
    alarm.due.store(u64::MAX, Ordering::Release);
    alarm.count.store(0, Ordering::Release);
    let due = head.map_or(u64::MAX, |p| (*p.as_ptr()).wait_deadline);
    TIMED_SLEEPERS[0].due.store(due, Ordering::Release);
    true
}

/// 仅在 Quiesced 且再次确认排空快照仍为空时清除 raw online bit。
/// 这道二次门覆盖「标记 Quiesced 后、PSCI 清位前」的残留窗口。
#[inline]
pub fn finish_cpu_offline(cpu: usize) -> bool {
    let changed = phase_window(cpu, || {
        // SQ → RQ → REAPQ。先挡住摘队与新一代入睡，内层两锁只覆盖阶段提交。
        if sq_is_held() { return false; }
        let phys = sq_lock();
        // SAFETY: phase_window 已检查核号、IRQ 与锁序，当前仅持有外层 SQ。
        let ok = unsafe { commit_phase(cpu, || {
            let first = cpu_drain_snapshot(cpu);
            let ok = drain_block(first, hal::smp::CpuPhase::Quiesced).is_none()
                && cpu_drain_snapshot(cpu) == first
                && hal::smp::finish_cpu_offline(cpu);
            if ok { crate::dvfs::clear_cpu_demand(cpu); }
            ok
        }) };
        // SAFETY: 下线成功且仍在同一个 SQ 窗。交接前取判据，清账后 count 必为 0。
        let moved = ok && unsafe { rehome_timed_sleepers_locked(cpu) };
        sq_unlock(phys);
        if moved {
            if hal::smp::cpu_id() == 0 {
                // SAFETY: CPU0 本地操作，仍在 IRQ 屏蔽窗，无需自发 SGI。
                unsafe { tighten_primary_sleep_alarm() };
            } else {
                request_sleep_handoff(|| {
                    // SAFETY: CPU0 不可下线；即使最后一个 AP 已退出可调度集合也要通知。
                    unsafe { hal::gic::send_sgi(hal::gic::SGI_RESCHEDULE, hal::gic::SgiTarget::List(1)) };
                });
            }
        }
        ok
    });
    if changed { crate::dvfs::refresh_after_offline(cpu); }
    changed
}

/// 硬件重新上线后显式恢复 Offline CPU。
#[inline]
pub fn republish_cpu_online(cpu: usize) -> bool {
    let changed = phase_transaction(cpu, || hal::smp::republish_cpu_online(cpu));
    if changed { crate::tier::cpu_online(cpu); }
    changed
}
/// 只包含 Online 阶段的可调度 CPU；Draining 核保留物理在场但不接新放置。
#[inline]
pub fn schedulable_cpu_mask() -> u32 {
    hal::smp::schedulable_cpu_mask()
}

/// 独立批处理（图像、张量行等）的瞬时派发建议。未接入执行器的核心不被
/// 本入口激活。调用者必须在投递时仍遵守 RQ / phase epoch 的终检。
/// `siblings` 传空时用平台发布的硬件同胞表，显式输入可增补同胞，不把共享 LLC 当 SMT。
///
/// 生产状态：截至本注释，调用方只有 `kernel::ktest`（含 `balface::parallel`
/// 的参考模型对照与契约性质测试）。x86 `pvh-smp` 直接用更底层的
/// `parallel::plan()`。本入口的优化与验证是为第一个生产调用方准备的，
/// 当前不在任何运行时热路径上；接入时须自行保证 `allowed` 是已就绪的执行器，
/// 并在投递时核对目标 RQ 与生命周期代际——计划不是所有权。
pub fn plan_parallel(
    affinity: u32, siblings: &[u32], work: u32, grain: u32,
    max_workers: usize, requested: crate::parallel::Mode,
) -> crate::parallel::Plan {
    use crate::parallel::{plan, Mode};
    let allowed = schedulable_cpu_mask() & affinity & !topo_reserved_mask();
    if allowed == 0 || work == 0 || max_workers == 0 {
        return plan(&crate::parallel::CpuMask::new(0), &[], &[], &[], work, grain, max_workers, requested);
    }
    let mode = if crate::tier::runtime_placement_bias() != 0
        || matches!(crate::em::sched_mode(), berry_em::SchedProfileMode::UltraSaver)
    {
        Mode::Saver
    } else if requested == Mode::Burst && crate::tier::timer_coalesce_enabled() {
        Mode::Balanced
    } else {
        requested
    };
    // Saver 不假设新任务能触发升频。空闲时间和不变工作量各给一个上限，
    // 取较小的余量，不把同一份热降频或忙碌时间重复扣除。SMT 争用另算。
    let sample = |mask| {
        let limits = crate::dvfs::PlacementLimits::sample(allowed);
        let mut loads = crate::em::CpuLoads::sample_with_limits(mask, &limits);
        if mode == Mode::Saver {
            let mut bits = allowed;
            while bits != 0 {
                let cpu = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let occupied = berry_peltface::invariant_cpu_util(loads.duty[cpu], loads.caps[cpu]);
                loads.work[cpu] = loads.work[cpu].max(occupied);
            }
        }
        loads
    };
    let platform_smt = HAS_SMT.load(Ordering::Acquire);
    if !platform_smt && siblings.is_empty() {
        let loads = sample(allowed);
        return plan(&crate::parallel::CpuMask::from_u32(allowed), &loads.caps, &loads.work, &[], work, grain, max_workers, mode);
    }
    // 投递集合不能扩张。SMT 干扰则按仍能执行的 Online + Draining 观察，
    // 即使同胞已被保留、排空中或在本批 affinity 外。忽略离线核历史账。
    let owners = reap_target_cpu_mask();
    let mut physical = [0; berry_balface::PERCPU_SLOTS];
    for (c, &row) in siblings.iter().take(physical.len()).enumerate() {
        if owners & (1 << c) == 0 { continue; }
        // 稀疏、单向的平台补充描述也按双向共享处理；只扫描有关边。
        let mut bits = row & owners & !(1 << c);
        if allowed & (1 << c) != 0 { physical[c] |= bits; }
        bits &= allowed;
        while bits != 0 {
            let other = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            physical[other] |= 1 << c;
        }
    }
    let mut observe = allowed;
    let mut bits = allowed;
    while bits != 0 {
        let cpu = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        if platform_smt { physical[cpu] |= SMT_PEERS[cpu].load(Ordering::Relaxed) & owners; }
        observe |= physical[cpu];
    }
    let mut loads = sample(observe);
    bits = allowed;
    while bits != 0 {
        let cpu = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        loads.work[cpu] = crate::parallel::with_peer_pressure(
            cpu, loads.caps[cpu], loads.work[cpu], physical[cpu], &loads.duty,
        );
    }
    plan(&crate::parallel::CpuMask::from_u32(allowed), &loads.caps, &loads.work, &physical, work, grain, max_workers, mode)
}

/// REAPQ/延杀目标掩码；Draining 仍可排水，Quiesced/Offline 已排除。
#[inline]
pub fn reap_target_cpu_mask() -> u32 {
    hal::smp::reap_target_cpu_mask()
}


/// Scheduler v2.1：读取指定核最近一次 TEO 空闲预测选中的 C-State（`0..=3`；越界返 `0`）。
pub fn cpu_last_cstate(cpu: usize) -> u8 {
    if cpu >= berry_emface::MAX_CPUS_V2 {
        return 0;
    }
    CPU_LAST_CSTATE[cpu].load(Ordering::Relaxed)
}

/// park 回环重查位（每核一枚，回收排水刀评审 S-1）：置位点 = [`on_irq_tick`]
/// 副核的回收让点支（切回 park 环之前，IRQ 语境；F5 限流让点不置），测清点 =
/// [`park_recheck`] 自派发返回之后（同核 IRQ 屏蔽窗）——写点与读点同核串行，
/// Relaxed 即够；只有副核读写本核位，CPU0 的位恒假。位之外，返回处另按本核
/// 待办（[`reap_pending_here`]）回环；位的独有贡献只有一个微秒窗——tick 判
/// 过让点到切回 park 环之间，对核把句柄排水待办清掉而让点者已留环 Ready
/// （待办读数此时为假，位仍真）。原子 static（非 static mut），A12 纪律同
/// [`REAPQ_LEN`]。
static PARK_RECHECK: [AtomicBool; REAPQ_CPUS] = [const { AtomicBool::new(false) }; REAPQ_CPUS];

/// 置本核 park 回环重查位（[`on_irq_tick`] 副核回收让点支调，切回 park 环之前）。
#[inline]
fn park_recheck_set() {
    PARK_RECHECK[reapq_slot(hal::smp::cpu_id())].store(true, Ordering::Relaxed);
}

/// 测清本核 park 回环重查位（[`park_recheck`] 自派发返回之后调）：返真 =
/// 自上次测清以来被置位过（本次已清）。
#[inline]
fn park_recheck_take() -> bool {
    PARK_RECHECK[reapq_slot(hal::smp::cpu_id())].swap(false, Ordering::Relaxed)
}

// ---- S-3b 步 b-2（子案 §9.6）：偷取初版 + A7 IDLE 合流 ----

// ---- band 感知偷取（本刀：SMP-01「band 偷取」遗留收口）----
//
// 缺口：try_steal_one 的 victim 过滤（W3-Q82 `berry_balface::steal_filter`
// 三值合取）不看带——utility 任务可能被偷到 interactive 密集核（挤占
// 响应敏感负载的供给），interactive 任务也可能被偷离原核（丢响应局部性）。
// 修法 = 偷取时**优先偷与目标核带分布兼容的任务**（三档偏好序，见
// [`steal_band_rank`]）：
// - utility(0x03) → interactive 密集核：降优先（兜底档——比偷 interactive
//   或空手而归优，仍可选）；
// - interactive(0x02)：通常不偷（留原核保响应——末档兜底）；
// - 其余（unit/无带/utility → 非密集核）：带兼容，见首即偷。
// 「interactive 密集」判据 = 目标核（偷取目的地 = 本核）环上两现役带
// 在环数比较（`int > util`——cur-in-ring 不变量使当前任务在计，
// throttled/frozen 在环保留也在计 = 潜在 interactive 负载；空环〔idle
// 偷取常态〕= 0>0 假 = 不密集——空闲核无响应供给之争，utility 入住无害）。
// 两数自机会五③密度账本化（2026-11-19）起读 per-RQ 密度账本（runqueue.rs
// `int_count`/`util_count`——link_back/unlink 结构原语层入出账 + settle
// 带变 `density_reclass` 重登，integrity 金丝雀双边等式执法），不再
// 锁窗整圈走查。

/// 偷取候选的带兼容档（[`steal_band_rank`] 返回值——越小越优）。
pub const STEAL_RANK_COMPAT: u8 = 0;
/// utility → interactive 密集核：降优先（第二档——环扫完无兼容者时的
/// 兜底 victim）。
pub const STEAL_RANK_DEPRIOR: u8 = 1;
/// interactive：通常不偷（留原核保响应——末档兜底，只有它时才偷）。
pub const STEAL_RANK_PROTECT: u8 = 2;

/// **band 感知偷取决策面（纯决策——ktest 钉板对象，`eas_pick_place`
/// 同款纪律）**：候选任务带 id × 目标核环带分布（int/util 在环数）→
/// 偷取偏好档。带 id 取 [`class_of_task`] 派生值（`FairBand::band_id`
/// 单源；非带任务 = 0 走兼容档）。密集判据 `tgt_int > tgt_util`。
pub fn steal_band_rank(band: u8, tgt_int: usize, tgt_util: usize) -> u8 {
    match band {
        crate::intent::INTENT_INTERACTIVE => STEAL_RANK_PROTECT,
        crate::intent::INTENT_UTILITY if tgt_int > tgt_util => STEAL_RANK_DEPRIOR,
        _ => STEAL_RANK_COMPAT,
    }
}

/// 任务的现役带 id（[`class_of_task`] 单源派生——intent_effective 查表；
/// 非带任务〔unit/首批外档〕= 0）。偷取 band 感知面的读带臂。
fn band_of_task(t: &Task) -> u8 {
    match class_of_task(t) {
        TaskClass::Band(fb) => fb.band_id,
        TaskClass::Unit => 0,
    }
}

#[inline]
fn cpu_mask_span(online: u32) -> usize {
    if online == 0 {
        return 0;
    }
    (32 - online.leading_zeros() as usize)
        .min(hal::smp::MAX_CPUS_V2)
        .min(berry_balface::PERCPU_SLOTS)
}

/// 采集在线 CPU 位图覆盖范围内的负载快照；离线槽保持零值。
fn snapshot_peer_loads(
    online: u32,
) -> (
    [usize; berry_balface::PERCPU_SLOTS],
    [u32; berry_balface::PERCPU_SLOTS],
    [bool; berry_balface::PERCPU_SLOTS],
) {
    let mut lens = [0usize; berry_balface::PERCPU_SLOTS];
    let mut caps = [0u32; berry_balface::PERCPU_SLOTS];
    let mut misfits = [false; berry_balface::PERCPU_SLOTS];
    let mut mask = online & ring_mask(berry_balface::PERCPU_SLOTS);
    let limits = crate::dvfs::PlacementLimits::sample(mask);
    while mask != 0 {
        let c = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        (lens[c], misfits[c]) = peer_load(c);
        caps[c] = placement_capacity(c, &limits);
    }
    (lens, caps, misfits)
}

/// Wave 2AX：忙核定时拉取（`on_irq_tick` slice 燃尽支）的源核选择；负载快照
/// 取 [`snapshot_peer_loads`]（与空闲核偷取 [`try_steal_one`] 共用）。
///
/// 读在线各核的 RQ 环长 / misfit 计数 / 有效算力与本核 LB tick 序号，
/// 判序单源 `berry_balface::pull_peer_multi_llc_cap`（host 钉板）：
/// 1. misfit 优先：任一非本核满足 `misfit_pull_due` → 取最小核号
///    （**救援臂不吃 LLC 偏好 / 容量归一化**——性能瓶颈优先于吞吐均衡）；
/// 2. 负载次之：任一非本核满足 `pull_due`（对称拓扑）或
///    `pull_due_cap`（异构拓扑——Wave 2DD 容量归一化负载）→ 取
///    最大环长 / 最大归一化负载者（**同载平局时同 LLC 者胜**——
///    Wave 2CV，CP-19 llc_mask 消费面）；
/// 3. 都不满足 → `None`。
///
/// 候选集不含本核与保留核（`reserved_mask`——Wave 2CW，CP-19「保留核不进
/// 候选集」）；双核形与旧「单对核 `pull_due ∨ misfit_pull_due`」逐位等价（唯一
/// 非本核满足任一臂即返它）；多核形把「对核」推广为「全域最优源核」。
///
/// **目的地侧**（2026-12-10 并流裁①）：本核是保留核 → `None`，不做拉取方
/// （保留核不从别的核上把任务拉到自己环上）。`reserved_mask == 0`（缺省）
/// 零漂移。
///
/// 仅限忙核定时拉取消费；空闲核偷取（[`try_steal_one`]）走
/// `berry_balface::idle_steal_order`，不受 `pull_due` 阻挡。
fn select_pull_peer() -> Option<usize> {
    if !hal::smp::par_enabled() {
        return None;
    }
    let me = hal::smp::cpu_id();
    let reserved = topo_reserved_mask();
    // CP-19 目的地侧：保留核不做拉取方（见头注）。
    if berry_balface::reserved_bit(reserved, me) {
        return None;
    }
    let online = schedulable_cpu_mask();
    let nr = cpu_mask_span(online);
    let (lens, caps, misfits) = snapshot_peer_loads(online);
    let tick = LB_TICKS[me].load(Ordering::Relaxed);
    let me_llc = topo_llc_mask(me);
    // Wave 2DD（CP-19 容量感知 LB 首刀）：异构拓扑（在线核有效算力或
    // EM 域顶容量真实相异）时负载臂改走容量归一化负载——同一环长在
    // 小核上折算更高负载，LB 真看见「小核过载 / 大核仍有余量」；
    // 对称拓扑（现役 QEMU 形态）`asym == false` 与旧环长语义逐位
    // 等价（零漂移）。
    let asym = asymmetric_at(online, |i| caps[i]);
    berry_balface::pull_peer_multi_llc_cap_online(
        me,
        &lens[..nr],
        &caps[..nr],
        &misfits[..nr],
        tick,
        me_llc,
        reserved,
        asym,
        online,
    )
}

/// 偷取初版（义务②）：本核出选 None 后扫对核环，摘首 eligible 有表任务。
/// F-E2 双过滤：①有地址空间者才偷（`ttbr0 != 0`——**无表**内核任务永不
/// 跨核（内核串行纪元不变量），被此臂滤出；带表内核任务（task_a/task_b
/// 隔离金丝雀类，EL1 跑）与 EL0 用户进程皆过此臂——b-2a 实测前者跨核迁移
/// 随环轮转健康）②非 Running 态（环上构造性 Ready；[`crate::class::eligible`]
/// 单臂 my_cur=null 排一切 Running——对核 cur 在其环上 Running，天然跳过，
/// 偷不得）。
/// 触发 = 本核 pick None（idle/park 空转点——非负载阈值探测）；粒度单任务；
/// 双向对称。无乒乓：偷到即**随迁改写 home**（home 的改写点之一：放置定
/// 一次、唤醒迁核与偷取改写、入环位以目标环回写——此后 wake/expire 再入队
/// 回新家核，迁移粘性）；**摘环即回插本核环**
/// （体尾 F-E2 补——出选臂 pick「留环只推游标」，偷来者同形，绝无裸跑）。
/// band 感知（本刀）：victim 选择按 [`steal_band_rank`] 三档偏好序——环扫
/// 全程取**最小档**（同档环序先者胜——严格更优才替换，旧「首 eligible」
/// 公平性保形）；兼容档（0）见首即定（无带/unit 负载零漂移——boot
/// task_a/task_b 等旧形逐位不变）。
///
/// Wave 2AX 补修（2026-12-08 smp-sched 道巡检）：空闲核偷取按
/// `berry_balface::idle_steal_order` 逐核尝试非空对核（失配救援优先、环长降序、
/// 核号升序），不经过忙核的 `select_pull_peer` / `pull_due` 门限——否则本核仅留
/// 冻结/限流任务（`pick == None` 但 `len >= 1`）或对核恰有 1 枚可偷任务时会拒偷
/// 停泊，多核下首候选环全是不可偷任务时也会漏掉其余忙核。
///
/// # Safety
/// IRQ 屏蔽 + 独立远端 RQ 真锁窗（3-1b 起无 KL 包络——窗口正确性自足）；
/// 本核出选已 None 且**本核 RQ 窗已闭**（调用契约：先 pick 放锁后
/// 偷——两调用面 idle_loop/park_recheck 均在 rq_unlock 之后；带分布快照
/// 自机会五③〔2026-11-19〕起为免锁账本读——全程无本核锁触达，更绝不
/// 双持）。
///
/// `for_run`（2026-12-08 smp-sched 道巡检）：偷来即派发的两个调用面传
/// `true`——被偷者在**本核锁窗内**置 Running 后才放锁，与出选臂同序
/// （[`rq_lock_of`] 头注的不变量：Running 标记是对核偷取的唯一结构屏障，
/// picked-but-Ready 中间态 = 同任务双核双跑）。原先留 Ready 出窗、交给调用侧
/// 的派发去置：放锁到置位之间，被偷者是对核 `try_steal_one` 眼里合格的
/// Ready——对核恰在此窗来偷（它刚被入队踢醒、自己的环已空）就把同一枚再偷
/// 一次，两个核各派发一份。tick 拉取（第三调用面）传 `false`：拉来是为了
/// 以后出选，必须留 Ready。
///
/// **CP-19 reserved 位（Wave 2CW 全绕行；2026-12-10 并流裁①）**：
/// - **源核侧**：候选序 [`berry_balface::idle_steal_order`] 吃 `reserved_mask`
///   ——保留核不进候选集，空闲核不把保留核上的任务偷走（并入调度流后本函数
///   是多出来的那条偷取路，不吃掩码则 CP-19 执法面漏一口）；
/// - **目的地侧**：本核是保留核 → 直接 `None`，不做偷取方（空闲的保留核不把
///   别的核上的任务偷到自己环上——「不存在把任务硬塞进保留核的路径」）。
///
/// `reserved_mask == 0`（缺省）两侧皆零漂移。
/// 环手术锁形 = §3 特则「**只持远端**」（c-2b slice 5 真锁包络）：远端
/// 扫描+摘环一窗 → 放远端 → 无归属窗 → 回插本核再取本地——**绝不双持**
/// （F-L1「双持一律核号升序」特则本路径构造性不触发——无归属窗单点入队
/// 即「双队列同时出现」不变量的构造保证）。
unsafe fn try_steal_one(for_run: bool) -> Option<*mut Task> {
    let me = hal::smp::cpu_id();
    if hal::smp::cpu_phase(me as usize) != hal::smp::CpuPhase::Online {
        return None;
    }
    if !hal::smp::par_enabled() {
        return None;
    }
    let reserved = topo_reserved_mask();
    // CP-19 目的地侧：保留核不做偷取方（见头注）。
    if berry_balface::reserved_bit(reserved, me) {
        return None;
    }
    let online = schedulable_cpu_mask();
    let nr = cpu_mask_span(online);
    let (lens, caps, misfits) = snapshot_peer_loads(online);
    let mut peers = [0usize; berry_balface::PERCPU_SLOTS];
    let n = berry_balface::idle_steal_order_online(
        me,
        &lens[..nr],
        &caps[..nr],
        &misfits[..nr],
        reserved,
        &mut peers,
        online,
    );
    for &src_cpu in &peers[..n] {
        // SAFETY: src_cpu ∈ 0..nr、非本核、非保留核（idle_steal_order 保证）。
        if let Some(p) = unsafe { try_steal_one_from(src_cpu, for_run) } {
            return Some(p);
        }
    }
    None
}

/// [`try_steal_one`] 的按源核形（Wave 2AX 拆出）：`src_cpu` 由
/// [`select_pull_peer`] 选出（双核形 = 唯一对核；多核形 = 全域最优源核）；
/// `for_run` 语义见 [`try_steal_one`]（`true` 时在本核 RQ 锁窗内置 Running）。
///
/// # Safety
/// 同 [`try_steal_one`]；`src_cpu` 须为在线核且非本核。
unsafe fn try_steal_one_from(src_cpu: usize, for_run: bool) -> Option<*mut Task> {
    let me = hal::smp::cpu_id();
    if hal::smp::cpu_phase(me as usize) != hal::smp::CpuPhase::Online {
        return None;
    }
    // —— band 感知前置：目标核（本核 = 偷取目的地）带分布快照 ——
    // 机会五③密度账本化（2026-11-19）：本核 RQ per-queue int/util 两在环
    // 计数（runqueue.rs——link_back/unlink 结构原语层 + settle 带变
    // density_reclass 维护，integrity 金丝雀双边等式执法）两次 Relaxed
    // 免锁读，整体取代旧形「机会五① len 空判门 + 门开时锁窗整圈走查」。
    // ①空判门就此吞没（超集定谳）：读旧零 → (0,0) 定义值，仅差 utility
    // 候选一档软偏好（与旧门短路值同形）；读旧非零 → 恒得近真密度 ≡ 旧
    // 形门不开时的锁窗走查——两向均不劣于旧形，①的「扩成恒跳快照即破
    // 带偏好语义」禁令随账本精确化消解（门的存在理由是走查成本，非语义
    // ——账本形走查已零）。账本漂移（漏登）态下空环可能读陈非零（①的
    // 「空环恒 (0,0)」保证让位——已裁可接受买办：漂移的响亮执法在
    // integrity 双边等式，快照面只软消费）。
    // 两次 load 非原子对（int 读于 util 前，间隙对核可入/出环一档）：
    // 偏差 ≤ 在途一档，与既有「快照-扫描间隙容忍」同族——密集是软偏好
    // 输入，无正确性面。全冻结环两计数照计（对应旧形 len>0 门不开），冻结
    // 计数语义保留。
    // SAFETY: 只取本核引用分诊（me ∈ 在线核域）；两计数读为安全方法
    //（Relaxed——跨核读者防撕裂，len 先例）。
    let (tgt_int, tgt_util) = {
        let r = unsafe { rq_of(me) };
        (r.int_count(), r.util_count())
    };
    // —— 远端窗（只持远端）：源核环扫描（旧形 has_eff_above_filtered 同款走查形——符号已退役，现行单源 ringface::eligible）：band 感知三档选优——兼容档见首即定（早退），否则整圈取最小档。
    // 扫描与摘环同窗——victim 定型到 unlink 原子，防扫描后摘环前被源核
    // pick/出队抢走。断链形态由 link/unlink 入口断言执法（环不变式），
    // 走查「环上必有 next」与 ring_check 同口径。
    // 机会性负载均衡不能占用源核的排队名额。锁忙时保留完整源任务，
    // 让 idle 搜索下一个候选；真正的入队、唤醒和排空仍保证提交。
    let phys = try_rq_lock_of(src_cpu)?;
    let src = rq_of(src_cpu);
    let Some(h) = src.head() else {
        rq_unlock_of(src_cpu, phys); // 源核空环——窗闭
        return None;
    };
    // 预选与摘环之间限频可能变化，重新核对两边，不能沿用过期的救援方向。
    let limits = crate::dvfs::PlacementLimits::sample((1 << me) | (1 << src_cpu));
    let my_cap = placement_capacity(me, &limits);
    let src_cap = placement_capacity(src_cpu, &limits);
    let can_rescue_misfit = my_cap > src_cap;
    let mut cur = h;
    let mut victim = None;
    let mut victim_rank = u8::MAX;
    loop {
        let p = cur.as_ptr();
        // W3-Q82：victim 过滤单源 berry_balface::steal_filter（三值合取）。
        // S19 切换护栏：远核尚未执行 context_switch_release 的 stlrb 清零 on_cpu
        // 之前（仍在保存 prev 寄存器帧/离栈），拒绝偷取该候选任务。
        if !(*p).on_cpu.load(Ordering::Acquire)
            // 亲和：affinity ≠ 0 时本核须在集内（否则跳过——不白偷到拒点）。
            && berry_balface::affinity_allows((*p).affinity, me)
            && berry_balface::steal_filter(
                (*p).spread,
                (*p).ttbr0,
                crate::class::eligible(core::ptr::null_mut(), p),
            )
        {
            // Scheduler v2.0 Misfit 主动救援：更高算力核偷取低算力核时，优先捞起
            // 带 misfit_up 标记的任务（立刻脱离小核瓶颈）；对称拓扑 can_rescue_misfit=false 零漂移。
            if can_rescue_misfit && (*p).misfit_up.load(Ordering::Acquire) {
                victim = Some(cur);
                break;
            }
            let r = steal_band_rank(band_of_task(&*p), tgt_int, tgt_util);
            if r < victim_rank {
                victim = Some(cur);
                victim_rank = r;
                if r == STEAL_RANK_COMPAT && !can_rescue_misfit {
                    break; // 带兼容见首即定——无带负载零漂移（旧形逐位）
                }
            }
        }
        // SAFETY: 环上节点必有 next（锁窗内无并发出/入环）。
        let next = (*p).rq_next.get().expect("steal scan: on-ring node must have next");
        if next == h {
            break; // 整圈扫完
        }
        cur = next;
    }
    let Some(v) = victim else {
        rq_unlock_of(src_cpu, phys); // 整圈无 eligible——窗闭
        return None;
    };
    let p = v.as_ptr();
    let reservation_epoch = hal::smp::cpu_phase_epoch(me);
    if !steal_transit_reserve(src_cpu, me, p, reservation_epoch) {
        // 仍在源锁里。这里若按位退化重取再放，phys=false，就会漏掉真正的源锁。
        rq_unlock_of(src_cpu, phys);
        return None;
    }
    // 失配计数由 unlink 结算。直到确认目的核，保留标志、家核与迁移冷却时间。
    src.unlink(v);
    // 延杀刀：无归属窗发布——victim 自此刻无队列归属（§3 特则四步：放远端 → 无归属
    // 窗 → 入本核再取本地；home 随迁在无归属窗内独占写——源核任何路径
    // 此刻都触不到它。延杀刀起群杀者会经 STEAL_TRANSIT 读它的键与名、打
    // 它的标记：都是只读字段与原子字，不与 home 的写相交）。
    rq_unlock_of(src_cpu, phys);
    // 摘环后必须回插本核环（F-E2 补：偷取与出选的形态对齐——出选臂经
    // pick_next_filtered 者「留环只推游标」，偷来者不可裸跑）。缺此步则
    // victim 一旦走 preempt 让出（忙循环任务必经——无 block/wake 重入环
    // 链）即成「Ready 却不在任何环」的孤儿，永不被 pick：b-2a 首版实测
    // task_a/task_b 被偷后饿死绝迹、rq0 偷空后 CPU0 深 park 无醒源永睡
    // （tick/tele 全死），短路偷取 400s 复跑全绿定谳。enqueue 置 Ready、
    // 调用侧 dispatch 随即置 Running——与出选派发同序。
    // —— 本核窗（再取本地）：与前远端窗不重叠（只持远端——绝不双持）。
    let phys = rq_lock_of(me);
    if !transit_accepts(me, p, reservation_epoch) {
        rq_unlock_of(me, phys);
        rollback_transit(src_cpu, me, v);
        return None;
    }
    // 亲和（硬约束）：被偷任务不可落在 affinity 外的核上——在 transit_accepts 之前拒。
    if !berry_balface::affinity_allows((*p).affinity, me) {
        rq_unlock_of(me, phys);
        rollback_transit(src_cpu, me, v);
        return None;
    }
    (*p).home_cpu = me as u8;
    if can_rescue_misfit {
        (*p).misfit_up.store(false, Ordering::Relaxed);
        (*p).last_mig_ns = hal::timer::ticks_to_ns(hal::timer::cntvct());
    }
    // 启动/唤醒 boost 的"最终落位核"律（切片 14 续）：任务被偷到本核 = 又一次首跑落位——
    // 源核入队时登记的 boost 对本核无效（per-CPU 窗口），交互任务在偷取核上会按低 OPP
    // 跑首帧。与 `enqueue_with_kick_mode` / `wake_one_inner` / `expire_timeouts` 同挂点语义：
    // 只抬需求地板、无定时器、非交互带零开销。
    if crate::intent::wants_wake_boost((*p).intent_effective) {
        crate::dvfs::dvfs_wake_boost(me, crate::dvfs::now_ns());
    }
    // M4：偷取重入环同经 class 赋值面（与 spawn/唤醒同款分派）。
    let cls = class_of_task(&*p);
    cls.enqueue_on(&mut *p, rq_of(me));
    if for_run {
        // 偷来即派发：放锁前落定 Running（见函数头注）。
        (*p).state = TaskState::Running;
    }
    // 延杀刀：窗内清槽、放锁之前——随后取到本核锁的群杀者要么见到槽已空
    // 而任务已在环上（扫得到），要么还在窗外没见到槽（任务还在源核环上）。
    steal_transit_clear(src_cpu, me, p);
    rq_unlock_of(me, phys);
    // 偷取事件全局计数（st1 诊断面——`LB ok` 行诊断字段，不做断言）。
    LB_STEALS.fetch_add(1, Ordering::Relaxed);
    Some(p)
}

/// park 派发公共尾（副核）：置 Running + 授片 + **显式 arm**（S-3a ⑤二分的
/// 授片侧——本路径无 CNTV IRQ 先行，SGI 醒/浅 park 到点醒后 CVAL 非满片
/// 终点，不重编 = 授片无界）+ set_current + SWITCHES（A12 全上下文切换计数）
/// + 无条件激活（park 帧无 AS 归属——上次派发者表可能仍驻 TTBR0，故恒显式
/// 激活；F-E2 偷取过滤 = `ttbr0 != 0` = **有地址空间者**——EL0 用户进程与
/// 挂表内核任务（task_a/task_b 隔离金丝雀类，EL1 跑）皆可偷，b-2a 实测
/// 后者跨核迁移随环轮转健康）+ 切入。本核出选与偷取同径（LB 同格
/// 合格）。note_switch prev=null 跳过发射（park 非调度语义上下文）；sS2b
/// 派发计数（note_dispatch）留调用侧（出选/偷取两臂各记——PAR absent
/// d1= 数据源；打名随探针族退役刀（2026-11-19）撤）。
///
/// # Safety
/// PSTATE.I=1（park 环屏蔽窗）；结构锁窗已闭（RQ 窗/偷取窗在调用侧）；
/// `next_ptr` 有效且已在本核环（出选留环 / 偷取回插——派发即置 Running 于
/// 环，cur-in-ring 常态，对核 pick 的 eligible 滤跳过）。
unsafe fn dispatch_from_park_ctx(next_ptr: *mut Task) {
    // S19 护栏收口：零锁持有，先认领 next_ptr.on_cpu 再写 slice_left / note_switch。
    claim_next_on_cpu(next_ptr);
    (*next_ptr).state = TaskState::Running;
    (*next_ptr).slice_left = class_of_task(&*next_ptr).grant_cycles_of(&*next_ptr); // 预算授片分派刀(2026-11-19):dl_grant 双门先行(带预算 deadline→preempt_threshold),余回落 class 面(Unit=全局 slice/Band=本带 quantum)
    // S18（Scheduler v2.0 Wave 0）：从停泊态派发前重置本核 tick 记账基准，
    // 防止停泊空闲间隙被错算到解停后首个任务的账上。
    crate::class::prime_tick_base(hal::timer::cntvct());
    // SAFETY: 本核 CVAL 重臂；PSTATE.I=1；结构锁窗已闭。预算片收紧臂单源
    // arm_after_grant（arm_slice 收紧刀 2026-11-22·深度优化）；写过 CVAL 才
    // 复收紧醒源（补审 2026-11-24——停泊唤醒派发没有 tick 入口件一，授片臂
    // 写过时可能盖掉队列里更早的醒源截止）。
    unsafe { arm_after_grant_rt(next_ptr) };
    set_current(next_ptr);
    bump_switches(); // S-6 ①：递增+打印共享 helper（A12 兑现）
    hal::smp::note_switch_cpu(); // S-5a per-CPU 统计（本核独占写）
    // S18：park 派发经 note_switch(null, next_ptr, Preempt) 统一落 wake_src_task_ctx
    // 并给 next_ptr.run_since 盖戳（prev=null 跳过遥测环与 SWITCHES_TT，不扰配平）。
    note_switch(core::ptr::null_mut(), next_ptr, SwitchKind::Preempt);
    hal::activate_aspace((*next_ptr).ttbr0, (*next_ptr).asid);
    // SAFETY: prev=本核 park ctx（惰性捕获——首次派发把调用帧存进本核槽）、
    // next 有效。next 首切经 trampoline eret 落 EL0；任务侧 block/preempt 回
    // park 从本调用行下续行 → return 回环。
    unsafe {
        hal::task::context_switch_release(
            hal::smp::sec_park_ctx(),
            &raw const (*next_ptr).ctx,
            core::ptr::null(),
        );
        // 恢复点冲刷本核离场槽：任务自退或入睡后切回 park 的第一落点——
        // CURRENT 此刻是 park 空哨兵（pick-None 臂在切换前已置空），本核零
        // 物理锁；冲刷恒物理取 REAPQ 锁，是因为恢复点不在任何位感知窗内。
        departed_flush();
    }
}

/// CPU0 idle 派发（A7 合流形，雷① 收口）：prev = **IDLE_TASK.ctx**（非
/// sec_park_ctx——block/exit 的 pick-None 臂切回 `IDLE_TASK.ctx`，与本处
/// prev 同槽帧一致：idle_loop 派发帧被捕获进 IDLE.ctx，任务侧空转落回时
/// 恰续行于本函数 context_switch 调用行下 → return 回 idle 环顶）。
/// activate_if_changed（idle 在主表或上次 next 表，差量激活——与 tick/SGI
/// preempt-from-IDLE 同形；next 可为内核任务 ttbr0=0，不可无条件激活）。
/// note_switch prev=IDLE（真调度语义上下文，Preempt 记账与 tick 派发对齐）。
///
/// # Safety
/// PSTATE.I=1（idle 环屏蔽窗）；结构锁窗已闭（RQ 窗/偷取窗在 idle_loop）；
/// `next_ptr` 有效。
unsafe fn dispatch_from_idle(next_ptr: *mut Task) {
    // G3-1a 断言补位（f4 m1 修复批）：idle 派发恒切换（无「出选空」支），
    // 入口即切换原语语义——第八入口，至此切换原语配平断言全员在席（八入口）。
    assert_preempt_balanced("dispatch_from_idle");
    let idle = addr_of_mut!(IDLE_TASK);
    // S19 护栏收口：零锁持有，先认领 next_ptr.on_cpu 再写 slice_left / note_switch。
    claim_next_on_cpu(next_ptr);
    (*next_ptr).state = TaskState::Running;
    (*next_ptr).slice_left = class_of_task(&*next_ptr).grant_cycles_of(&*next_ptr); // 预算授片分派刀(2026-11-19):dl_grant 双门先行(带预算 deadline→preempt_threshold),余回落 class 面(Unit=全局 slice/Band=本带 quantum)
    // S18（Scheduler v2.0 Wave 0）：从空闲停泊派发前重置本核 tick 记账基准，
    // 防止 idle 停泊间隙被错算到解停后首个任务的账上。
    crate::class::prime_tick_base(hal::timer::cntvct());
    // SAFETY: 本核 CVAL 重臂（授片侧显式 arm——同 dispatch_from_park_ctx，
    // idle 派发无 CNTV IRQ 先行：wfi 醒 / SGI 醒 / 环顶重查三种入口皆然）。
    // 预算片收紧臂单源 arm_after_grant（arm_slice 收紧刀 2026-11-22·深度
    // 优化）；写过 CVAL 才复收紧醒源（补审 2026-11-24——空闲派发没有 tick
    // 入口件一，授片臂写过时可能盖掉队列里更早的醒源截止）。
    unsafe { arm_after_grant_rt(next_ptr) };
    set_current(next_ptr);
    bump_switches(); // S-6 ①：递增+打印共享 helper（A12 兑现）
    hal::smp::note_switch_cpu(); // S-5a per-CPU 统计（本核独占写）
    activate_if_changed(idle, next_ptr);
    note_switch(idle, next_ptr, SwitchKind::Preempt);
    // SAFETY: prev=IDLE.ctx（idle_loop 帧惰性捕获，与任务侧 None 臂切回点
    // 同槽——见函数头）、next 有效。切回即本行下 → return 回 idle 环。
    unsafe {
        hal::task::context_switch_release(
            &raw mut (*idle).ctx,
            &raw const (*next_ptr).ctx,
            &raw const (*idle).on_cpu,
        );
        // 恢复点冲刷本核离场槽：任务自退或入睡后切回 IDLE 的第一落点——冲
        // 刷后回 idle 环顶，环顶的 reap_drain 随即把它排掉（CURRENT 此刻是
        // IDLE_TASK，本核零物理锁；冲刷恒物理取 REAPQ 锁）。
        departed_flush();
    }
}

/// 授片臂单源（arm_slice 收紧刀 2026-11-22·深度优化）：`grant_cycles_of`
/// 授片后的 CNTV 重编——dl_grant 双门命中（带预算 deadline，与
/// throttle_admissible 前两门同集 = 协调律）且 budget < SLICE 时臂收紧到
/// 片终点（`arm_slice_cap(budget)`）；否则满片 `arm_slice`（Unit/Band/IDLE/
/// 无预算 deadline 与 budget≥SLICE 同值零漂移——Band 轴 quantum<SLICE 的
/// 轮转锐化不触，DL-only 裁决）。budget 即新授片值（调用恒跟在授片行后
/// ——dl_grant 命中时 slice_left==budget 恒等）。S-6 夹取两支全保：满片支
/// want 逐位同旧臂；收紧支只向早——timer::handle 入口满片 rearm 的「最早
/// SLICE 内必一 tick」硬底不受影响。八授片点单形消费（yield/exit/block/
/// try_preempt/on_irq_tick 片燃尽 go 臂〔补臂〕/on_sgi_resched/
/// dispatch_from_park_ctx/dispatch_from_idle；F5 idle 授片不臂——idle_loop
/// 自管，idle 双零门结构性免疫 dl_grant）。
///
/// 效力边界（补审 2026-11-23 勘正——原「预算耗点精确起爆」措辞过强）：本臂
/// 只在授片当拍收紧一次，且 S-6 夹取保留更早的既有臂。以下情形预算片终点
/// 不是定时锚——① 夹取保留了醒源截止（短睡者落在预算窗内）；② 预算窗内
/// 插入了别的 tick，入口满片 rearm 推回满片而本拍 delta 小于 slice_left
/// 不限流。两种情形由 [`arm_budget_reslice`] 在 tick 续跑路按剩余预算
/// 重臂收口。
///
/// 已知代价（另刀）：带预算 deadline 任务在预算耗点之前让出（block/yield/
/// 被抢占）时，其预算终点的 CVAL 经夹取被后继满片任务保留——到点多一记
/// tick，后继片长最多延长 budget（每次让出至多一次）。消除需区分入口
/// 满片臂与预算收紧臂两个来源（per-CPU 影子 CVAL），不在本刀。
///
/// # Safety
/// 同 `arm_slice`：IRQ 屏蔽窗内调用；写 CNTV 系统寄存器；EL1。
///
/// 返回是否写过 CVAL（透传 `arm_slice_cap`——现臂不晚于 now，或不早于
/// want 时为 true；夹取保留既有更早臂时为 false）。只有写过才可能盖掉更
/// 早的醒源截止，调用侧据此决定是否复收紧——见 [`arm_after_grant_rt`]。
unsafe fn arm_after_grant(next: *mut Task) -> bool {
    let me = hal::smp::cpu_id();
    if me < IDLE_STREAK.len() {
        IDLE_STREAK[me].store(0, Ordering::Relaxed);
    }
    let t = &*next;
    match dl_grant(t.prio_effective, t.preempt_threshold) {
        // SAFETY: 调用窗契约由各调用点保证（同旧 arm_slice 位）。
        Some(b) if b < hal::timer::slice_cycles() => unsafe { hal::timer::arm_slice_cap(b) },
        _ => unsafe { hal::timer::arm_slice() },
    }
}

/// 授片加条件复收紧（arm_slice 收紧刀补审 2026-11-24 提取，单源）：授片臂
/// [`arm_after_grant`] 写过 CVAL 才调 [`retighten_wake_src`]。未写时 CVAL
/// 没动，复收紧必为空操作，省一次闹钟读取——常态（夹取保 cur 支）
/// 零成本；写过时的三种情形——现臂已过期（醒源截止在本拍处理体内流逝，
/// 即授片臂会盖掉它的那种）、预算片、停泊唤醒派发——正是需要复收紧的。
///
/// 只读本核闹钟和限流带，不读 CURRENT 持锁位，IRQ 屏蔽时可在任务切换窗中使用。
/// # Safety
/// 同 [`retighten_wake_src`]；`next` 为刚授片的被派发者。
unsafe fn arm_after_grant_rt(next: *mut Task) {
    if arm_after_grant(next) {
        retighten_wake_src();
    }
}

/// 醒源复收紧（arm_slice 收紧刀补审 2026-11-23 提取，臂体单源）：把 CVAL
/// 再收紧到忙核醒源最近截止（[`sleep_alarm`]——CPU0 全局、其它核本地，与带截止
/// 两源）。只向早（[`crate::oneshot::tighten_deadline`] 永不推迟、同值
/// 幂等）；已过期的截止照写——eret 后立即重入服务（入口件一同款语义）。
///
/// 调用面（补审 2026-11-24 由一处补齐）：tick 入口件一（本体，无条件）；
/// 其后每个授片臂写过 CVAL 之后——[`arm_after_grant_rt`] 包装的六处派发
/// 点（tick 片燃尽 go 臂、直切臂、SGI 直切臂、停泊派发、空闲派发、退出
/// 臂）、`yield_now` 放锁舞蹈之后（无位形 [`retighten_wake_src`]）、
/// [`arm_budget_reslice`] 内。原理：入口
/// 件一收紧到的醒源截止可能在同一拍的处理体内流逝，授片臂在现臂不晚于
/// now 时会改写成更晚的时刻，臂后复收紧即恢复；停泊与空闲派发没有 tick
/// 入口件一，授片臂同样可能盖掉停泊武装里更早的醒源。
///
/// 契约：IRQ 屏蔽。读闹钟不取 SQ，也不解引用队列中任务。
///
/// # Safety
/// IRQ 上下文（PSTATE.I=1）；读 CNTVCT/CVAL + 写 CNTV 系统寄存器；EL1。
unsafe fn retighten_wake_src() {
    let armed = hal::timer::cval();
    let next = merge_band_wake(sleep_alarm(hal::smp::cpu_id()));
    if let Some(d) = crate::oneshot::tighten_deadline(next, armed) {
        hal::timer::arm_at(d);
    }
}

/// 预算片补臂（arm_slice 收紧刀补审 2026-11-23）：带预算 deadline 任务在跑
/// 且记账后仍有剩余预算时，把 CVAL 收紧到剩余预算终点。[`arm_after_grant`]
/// 只在授片当拍收紧一次；此后预算窗内若插入别的 tick（醒源截止、更早的
/// 既有臂），入口满片 rearm 把 CVAL 推回满片，而本拍 delta 小于 slice_left
/// 不限流——不补臂任务即带剩余预算跑到下个满片 tick。两个调用面：
/// `on_irq_tick` 记账后的续跑路、出选又选中自己的落点（pick 面解冻并重授
/// 预算）。门同 [`arm_after_grant`]（`dl_grant` 命中且 b<SLICE），另要求
/// slice_left>0（已燃尽者走片燃尽支——cap 为 0 会回落成满片）；夹取只向
/// 早，更早的醒源截止保留，写过才复收紧醒源。非 deadline 任务即返，零漂移。
///
/// 限流时点的记账口径（补审 2026-11-24 勘正，原「累计运行达 budget 当拍
/// 限流」过强）：Fair::tick 的 delta 自本核上一次记账起算，派发不重置基准
/// ——本臂把 CVAL 定在「上一次记账时刻加 budget」，不是「派发时刻加
/// budget」。授片紧跟上一次记账（同拍 Fair::tick 之后）时两者相同；中途
/// 派发时限流会提前，提前量上界为派发点距上一次记账的间隔，方向只让任务
/// 自己吃亏。经直切、阻塞、让出、退出授片的预算任务，授片后首拍的 delta
/// 基准必然陈旧（约一个满片），远大于预算，那一拍即限流——本臂所补的
/// 「插入 tick 后带剩余预算续跑」只在授片与本拍记账同拍（片燃尽 go 臂、
/// 出选自选中）或授片前一个预算内有过记账时出现。
///
/// # Safety
/// 同 [`retighten_wake_src`]；`t` 须为在本核跑的现行任务指针。
unsafe fn arm_budget_reslice(t: *const Task) {
    let Some(b) = dl_grant((*t).prio_effective, (*t).preempt_threshold) else { return };
    if b >= hal::timer::slice_cycles() || (*t).slice_left == 0 {
        return;
    }
    if hal::timer::arm_slice_cap((*t).slice_left) {
        retighten_wake_src();
    }
}

/// S5-c 深 park 醒源刀（2026-11-18）：本核 runqueue 环上被限流 deadline
/// 任务（[`crate::task::HELD_THROTTLE`]）的最近 vdeadline——
/// [`nearest_deadline`] 的第三 min 源。缺口形态（2026-11-17 S5-c 笔记挂账
/// 勘正）：DL 预算燃尽置位后任务 Ready 在环全惰性（`eligible` 位过滤不可出选、
/// `steal_filter` 含 eligible 判不可偷、限流中不可 block/exit），解冻唯一
/// 通道 = 家核 pick 头 `lazy_unthrottle_deadlines`（class.rs 三出选面）；
/// 家核停泊时 SLEEPQ 空且无武装带 ⇒ 两源皆 None ⇒ `mask()` 深 park——
/// vdeadline 到期零醒源，复活迟至任意无关外源醒 = 无界迟延（F5 修前
/// 同形态的逐任务半件）。
///
/// 只走**本核环**（定谳依据）：限流任务不可偷 + 复活唯一途径 = 家核 pick
/// ——对核环上的限流 DL 本核无解冻权也无派发面，对核走查只添冗余 arm
///（功耗负向，移动优先红线）；本核醒 ⇒ 恰是有权解冻并派发的核，零 SGI
/// 零全局账零跨核竞态（停泊期环上 throttled 集不变，锁窗读无撕）。
///
/// 门与锁：头部 `dl_on_ring()==0` 早退（Relaxed 读——门常闭零成本，v1
/// 全员 fair 零行为差；账本单边安全语义见 `DL_ON_RING` 字段注，本走查
/// **不依赖门账双向性**——虚开只多一趟空走查）。门开则 [`try_rq_lock`]
/// 非阻塞窗走查（F3 判例：tick 面禁阻塞自旋等锁——永不等待 ⇒ 永不
/// wedge）；**try 失败跳过返 None**：锁竞争本身 = 环上有活动（跨核持本
/// 环锁仅 try_steal_one unlink 与远核 enqueue_with_kick 两路，后者解锁后
/// 必发 SGI_RESCHEDULE）= 家核醒着有 pick 面，醒源义务由活动面承接，下
/// 次醒回环顶重走查闭环。
///
/// 过滤律逐位镜像 `lazy_unthrottle_deadlines` 四与门**前三**——deadline
/// 带序（`prio_effective >= PRIO_DEADLINE`）+ HELD_THROTTLE 位 +
/// `duration_hint_ns > 0`（名带 _ns 实存 period_cycles——命名漂移见
/// sliceface `DeadlineState` 文档），**不判 now>=vdeadline**：醒源要的是
/// 未来最近到期，过期者当场有 pick 面（park 环顶/tick 片尽）补——只取
/// 值做 min。period=0 滤件是活锁红线：一次性预算 DL 永不被 dl_refill
/// 解冻，漏滤并入其过期 vdeadline ⇒ arm_at 立即醒 ⇒ pick 仍不解冻 ⇒
/// 回环同值再 arm 自旋（负控钉板 THRYLD T5）。
///
/// THROTTLED_ON_RING 第二账本不立（主线裁）：门开走查频度残留（对核
/// 在跑 deadline 任务使本核 park 空走查）先以 dl_on_ring 门 + THROTTLE
/// 位过滤落地，量化后再议。
///
/// 时域：返回绝对 CNTVCT cycles，与 SLEEPQ `wait_deadline` / band
/// `nearest_throttle_wake` / `arm_at` 三面同域零换算。pub = ktest 决策面
/// 钉板（THRYLD T5）；切换舞蹈本体（真 IRQ 真停泊自醒）归 boot/smoke 面。
pub fn nearest_dl_throttle_wake() -> Option<u64> {
    // 快路径：全域环上无 deadline 任务（含本环）——零取锁零扫描（门常闭
    // 时一次 Relaxed 原子读；lazy_unthrottle_deadlines 头部同款门）。
    if crate::runqueue::dl_on_ring() == 0 {
        return None;
    }
    // F3 非阻塞窗（try 失败不返 None——审查轮勘正：「环上有活动=家核醒着」
    // 论枚举不全：对核 try_steal_one 无 victim 扫描持本核锁期间、SVC 结构窗
    // 放锁后无 SGI 两形态里本核恰在 park 前查→弃臂深 park=漏醒窗。改为有界
    // 兜底臂：返 now+一个片（下一次 park 重查有真值机会）——比「漏臂至任意
    // 外源醒」严格更优，一拍浅 park 功耗代价仅在锁竞争瞬态付）。
    let phys = match try_rq_lock() {
        Some(p) => p,
        None => {
            return Some(hal::timer::cntvct().saturating_add(hal::timer::slice_cycles()));
        }
    };
    let mut best: Option<u64> = None;
    let head = unsafe { rq().head() };
    let mut cur = head;
    while let Some(c) = cur {
        let t = c.as_ptr();
        // SAFETY: 本核 RQ 锁窗内环结构稳定（对核 try_steal_one 的 unlink
        // 同窗串行）；环上任务均调度器拥有（pick 扫描同款不变式）；只读
        // 字段（§A136：先访当前节点，再推进并判回 head）。
        unsafe {
            if (*t).prio_effective >= crate::class::PRIO_DEADLINE
                && (*t).held_locks & crate::task::HELD_THROTTLE != 0
                && (*t).duration_hint_ns > 0
            {
                let vd = (*t).vdeadline;
                best = Some(best.map_or(vd, |x: u64| x.min(vd)));
            }
            cur = (*t).rq_next.get();
        }
        if cur == head {
            break; // 环终止（尾节点处理后才判——§A136）
        }
    }
    try_rq_unlock(phys);
    best
}

/// 最近醒源时刻（S-3a tickless park 武装面——子案 §9.5 步 A）：SLEEPQ
/// 队头截止、**限流带翻期截止**（F5，2026-11-16 起——`band::
/// nearest_throttle_wake`）与**被限流 DL 逐任务 vdeadline**（S5-c 深 park
/// 醒源刀，2026-11-18 起——[`nearest_dl_throttle_wake`]）三源的 min。锁窗
/// 内读队头（与 [`expire_timeouts`] 同口径——升序队头即最近到期）；第三
/// 源自持 try RQ 非阻塞窗（SQ 窗外分立开闭、不嵌套——integrity_check 三
/// 窗先例）。
///
/// 调用契约：IRQ 屏蔽窗内（secondary_main park 环天然满足）；**不持任何
/// 结构位**（今日两处调用点皆 park 空态——CURRENT=null 恒真取；任务语境
/// 误入持非 SQ 位 = SQ 内嵌序破，调用方自证）。
///
/// S-3c slice 3-1a：KL-only 裸读（§A113 判定的全域最后一位）改 SQ 锁对
/// ——c-2b slice 4 起 SLEEPQ 一切写者已持 SQ 窗（五发射点），本读换 SQ
/// 即闭合「SLEEPQ 全触面纯 SQ 串行」，0x37 随刀降档免 KL（syscall.rs）。
pub fn nearest_deadline() -> Option<u64> {
    let phys = sq_lock();
    // SAFETY: SQ 锁窗内只读队头（head 经 `sleepq()` 静态单例；SLEEPQ 一切
    // 变更同窗串行——写者清单 = slice 4 五发射点 + 本读，KL 依赖就此归零）。
    let d = unsafe {
        sleepq().head.get().map(|h| (*h.as_ptr()).wait_deadline)
    };
    sq_unlock(phys);
    merge_band_wake(d)
}

/// 带限流翻期并入醒源（min 合并）：限流带截止 = 停泊武装须含「带翻期解限」
/// 时刻（`band::nearest_throttle_wake`），否则深 park mask CNTV 无 tick ⇒
/// band_period_sweep 永不再跑 ⇒ 限流永不翻期（让点变饿死——F5，SMP-01
/// §3.5，2026-11-16 修）。零武装面一次原子读早退（any_armed 门——unit
/// 单带负载零语义差）；band 读面无结构位（原子账 + 屏蔽窗镜像——调用点
/// 契约不变）。
fn merge_band_wake(d: Option<u64>) -> Option<u64> {
    let band_wake = if crate::band::any_armed() {
        crate::band::nearest_throttle_wake()
    } else {
        None
    };
    match (d, band_wake) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// 本核环上带限流残留/待解限 fair 成员的停泊醒源（2026-12-09 smp-sched 道巡检）：
/// 闭合 `pick_next_filtered`/`forced_yield` 与 `nearest_deadline_park` 之间对核翻期
/// 清掉全局 `throttled`、但未清本核环残留 `HELD_THROTTLE` 时的深睡丢唤醒窗。
///
/// 仅在 `band::any_armed()` 为真时走非阻塞 `try_rq_lock()` 扫本核环（零武装态一次
/// Relaxed 原子读早退，零成本；竞争失败同 [`nearest_dl_throttle_wake`] 退回有界
/// 兜底 `now + slice_cycles`）。跳过 `HELD_FROZEN`（解冻自发 `SGI_RESCHEDULE`）与
/// deadline 任务（归 [`nearest_dl_throttle_wake`] 管辖）。
fn nearest_band_residual_wake() -> Option<u64> {
    if !crate::band::any_armed() {
        return None;
    }
    let now = hal::timer::cntvct();
    let phys = match try_rq_lock() {
        Some(p) => p,
        None => {
            return Some(now.saturating_add(hal::timer::slice_cycles()));
        }
    };
    let mut best: Option<u64> = None;
    let head = unsafe { rq().head() };
    let mut cur = head;
    while let Some(c) = cur {
        let t = c.as_ptr();
        // SAFETY: 本核 RQ 锁窗内环结构稳定；仅读任务字段与无锁原子带账（§A136 先访后进）。
        unsafe {
            let hl = (*t).held_locks;
            let b = (*t).intent_effective;
            if hl & crate::task::HELD_THROTTLE != 0
                && hl & crate::task::HELD_FROZEN == 0
                && crate::band::band_member(b, (*t).prio_effective, b)
            {
                if let Some(w) = crate::band::band_wake_for_residual(b, now) {
                    best = Some(best.map_or(w, |x: u64| x.min(w)));
                }
            }
            cur = (*t).rq_next.get();
        }
        if cur == head {
            break;
        }
    }
    try_rq_unlock(phys);
    best
}

/// [`nearest_deadline`] 的停泊多源形（S5-c 深 park 醒源刀 2026-11-18；2026-12-09
/// 补第四源 [`nearest_band_residual_wake`]）：并入被限流 DL 逐任务 vdeadline 与本核环
/// 陈旧带限流残留醒源——**只供 park 武装点**（idle_loop 双臂/secondary_main）。忙核面
/// （on_irq_tick 收紧臂/block_current 忙核臂）**刻意不并入**：过期截止在忙核臂会被
/// `tighten_deadline` 写过去时刻 CVAL 造成 CNTV 电平风暴；深 park 形（mask CNTV）
/// 无 tick 面，过期/当拍 `arm_at` 立即醒 = 停泊核当场回 pick 面经 `lazy_unthrottle` /
/// `lazy_enforce` 清位回场。
pub fn nearest_deadline_park() -> Option<u64> {
    let me = hal::smp::cpu_id();
    let alarm = sleep_alarm(me);
    let has_timer = me == 0 || alarm.is_some();
    let has_work = peer_load(me).0 != 0;
    // 对核新工作经入队 SGI 唤醒；没有运行任务的副核不需要全局带翻期闹钟。
    if !has_timer && !has_work { return None; }
    let dl_wake = nearest_dl_throttle_wake();
    let band_res = nearest_band_residual_wake();
    let mut best = merge_band_wake(alarm);
    if has_work && hal::smp::cpu_phase(me) == hal::smp::CpuPhase::Draining {
        // 全部可达目的核的在途槽正忙时，保留一次有界重试，不能永久睡死在源队列上。
        let retry = hal::timer::cntvct().saturating_add(hal::timer::slice_cycles());
        best = Some(best.map_or(retry, |d| d.min(retry)));
    }
    if let Some(c) = dl_wake {
        best = Some(best.map_or(c, |a: u64| a.min(c)));
    }
    if let Some(r) = band_res {
        best = Some(best.map_or(r, |a: u64| a.min(r)));
    }
    best
}
