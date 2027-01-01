//! 任务（内核线程）对象 + 状态。

use alloc::boxed::Box;
use hal::task::TaskContext;
use core::cell::Cell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, AtomicU64};

/// Fallible 装箱（3b3 审查 H2 try 化；与 `kernel/src/heap.rs` 的 `try_box` 同义
/// ——本 crate 不依赖内核 crate，故本地一份）：`Box::new` OOM 即 abort，EL0
/// 经 `process_start` 装配任务可触发，违 ABI §8.0；syscall 可达路径一律走
/// try 变体，boot/ktest 可信语境仍可 expect。
fn try_box<T>(val: T) -> Option<Box<T>> {
    let layout = core::alloc::Layout::for_value(&val);
    // SAFETY: layout 非零（T 至少 1 字节）；走全局分配器。
    let ptr = unsafe { alloc::alloc::alloc(layout) } as *mut T;
    if ptr.is_null() {
        return None; // OOM：不 abort（Box::new 走 handle_alloc_error 即 abort）
    }
    // SAFETY: ptr 有效未初始化——write 转移所有权。
    unsafe { ptr.write(val) };
    // SAFETY: 该块按全局分配器 + for_value 布局分配，from_raw 收回构成合法 Box
    // （std `Box::try_new` 内部实现同构；try_new 本体仍锁 allocator_api）。
    Some(unsafe { Box::from_raw(ptr) })
}

/// 每个任务的内核栈大小：32 KiB（Wave 0 W0-8b：原 16 KiB 无守卫页——v1 切换在 IRQ-mask 中
/// （无嵌套 IRQ）、无深递归，够用，16KiB 无守卫页的定谳见规则/01 瘦行 + 雷册 §A144——在启用
/// 硬件守卫页后实靴当场抓出 debug 版 `sys_process_create` 单帧越过 16 KiB（~22.5 KiB），升级为
/// 32 KiB 有效栈 + 16 KiB 硬件未映射守卫区）。**改这个数时把按它定的算术一并看一眼**：水位
/// 探针的带宽、每轮舰队在册帧数的下限——PTCHURN 的带是按 16 KiB（4 帧）的栈定的，栈翻倍后
/// 开机金丝雀退场那一枚栈就越带（8 帧），相 10 在基线上红）。
pub const STACK_SIZE: usize = 32 * 1024;

// EppHint 单源已迁 `berry-iprofile`（W3-Q1：intent 六档 IntentProfile 映射
// 表与 EPP 同 crate——查表键先于消费者落地）；本模块 re-export，既有引用
// 路径（`berry_sched::task::EppHint` / `crate::task::EppHint`）零改动。
pub use berry_iprofile::EppHint;

/// 持有集位图常量（S-3c 义务⑥，F-L9）：`Task::held_locks` 的位定义。
/// bit0 已退役（原 klock_window 单 bool 语义位，c-2c slice 1 起随 bit5 定名
/// 迁移删除——KL 本尊即表锁，无双位并立）；bit1..=4 = 结构锁四位
/// （S-3c c-2a 定名启用：SQ 随 `sq_lock`/`sq_unlock` 记账；RQ0/RQ1/REAPQ
/// 随 c-2b 取放启用）。
/// 表锁持有位（c-2c slice 1 起置/清、切换舞蹈分诊——C20
/// 收缩后 KL 本尊兼职表锁，位语义随收：SVC/fault 入口与内核任务直调包络
///（S-4 判例起统一经 svc_window 全谱位集）置、dispatch 尾/直调出口清、
/// 切换舞蹈分诊放/取；bit0→bit5 单 commit 原子迁移，防
/// 半迁移 KL 永不放全核自旋）。
pub const HELD_TABLE: u8 = 1 << 5;
/// SLEEPQ 持有位（c-2a 起 `sq_lock`/`sq_unlock` 置/清）。
pub const HELD_SQ: u8 = 1 << 1;
/// CPU0 runqueue 持有位（c-2b 取放启用）。
pub const HELD_RQ0: u8 = 1 << 2;
/// CPU1 runqueue 持有位（c-2b 取放启用）。
pub const HELD_RQ1: u8 = 1 << 3;
/// REAPQ 持有位（c-2b slice 2 起随 `reapq_push`/`reap_drain` 置/清）。
pub const HELD_REAPQ: u8 = 1 << 4;
/// 1.1/S3：冻结位（held_locks bit5——process_suspend 置 / SuspendToken close 清）。
/// W3-Q12 起位值单源在 `berry_ringface::HELD_FROZEN`（host 可测纯面
/// crate——过滤判定律同面单源）；此处 re-export 维持既有引用路径零改动
/// （ktest 的 `berry_sched::HELD_FROZEN` 面）。
pub use berry_ringface::HELD_FROZEN;
/// 1.1/S5-c：预算限流位（budget 耗尽 → 置位；周期到 lazy_unthrottle → 清位）。
/// 与 [`HELD_FROZEN`]（进程/线程冻结）**分立**——共用一位会导致预算周期到期
/// 误清进程冻结位（进程冻结须由 SuspendToken close 独占解除）。
/// W3-Q12 起位值单源在 `berry_ringface::HELD_THROTTLE`（同上 re-export 面）。
pub use berry_ringface::HELD_THROTTLE;

/// 任务生命周期状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    /// 在 runqueue 上、可被 pick。
    Ready,
    /// 正在 CPU 上跑（`current`）。
    Running,
    /// 在睡眠队列上等待条件/超时（4-0；`sched::block_current` 置入，唤醒方/
    /// 超时扫描置回 Ready 再入 runqueue）。
    Blocked,
    /// 已从入口返回 / 主动退出；v1 暂不回收（idle 循环不 free，见 plan Step 3）。
    Exited,
}

/// 睡眠唤醒原因（4-0）。v1 单核屏蔽窗下无丢唤醒：唤醒方只在条件真满足时摘队，
/// 故 Signaled 必条件真；Timeout 时条件也可能**已**真（signal 与到期同窗竞争、
/// 先到先摘）——调用方唤醒后一律重验条件（惊群安全兜底）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeReason {
    /// 尚未唤醒（入队初值；睡眠者被调度续行时必非此值）。
    Pending,
    /// 条件方唤醒（signal / 数据到达——4-1 起 Event/Channel 唤醒路径）。
    Signaled,
    /// 超时扫描摘除（deadline 到）。
    Timeout,
}

/// 内核线程。拥有自己的内核栈；`ctx` 存协作者切换所需的 callee-saved（HAL）。
///
/// runqueue 链表是**侵入式双向环形**的（`rq_prev`/`rq_next`），用 `Cell` 以便
/// `pick_next(&Runqueue)` 在不可变借用下旋转游标（[`crate::runqueue::Runqueue`]）。
///
/// **所有权/稳定性**：`Task` 由调度器以 `Box<Task>` 拥有、地址稳定（runqueue 与
/// `current` 持有的裸指针即源自该 Box——须在其被引用期间保持存活、不移动）。
///
/// **idle/初始任务例外**（plan Bug 4）：复用 boot 栈、`kstack=None`，作为 `const`
/// 静态存在（首切出时由 `switch` 把活 callee-saved+boot 栈 SP 覆盖进 `ctx`）。
/// Wave 0 W0-8b：任务内核栈载体——支持带 4KiB 硬件未映射守卫页的高半 vmalloc 栈
/// （`Guarded(top_va)`）与早期启动/宿主机兜底堆栈（`Heap(Box<[u8]>)`）。
///
/// 实现 `Deref<Target = [u8]>` / `DerefMut` 保持对 `ktest` 切片读写的零回归兼容；
/// `Drop` 时自动经注册的 `KSTACK_FREE_FN` 解除页表映射、刷 TLB 并归还 4 张物理帧。
pub enum KStack {
    Heap(Box<[u8]>),
    Guarded(usize),
}

impl KStack {
    #[inline]
    pub fn top(&self) -> usize {
        match self {
            KStack::Heap(b) => b.as_ptr() as usize + b.len(),
            KStack::Guarded(top) => *top,
        }
    }

    /// 若为带硬件守卫页的高半内核栈，返回其 4KiB 未映射守卫页基址（栈底前 1 页）。
    #[inline]
    pub fn guard_page_va(&self) -> Option<usize> {
        match self {
            KStack::Guarded(top) => Some(top - STACK_SIZE - 4096),
            KStack::Heap(_) => None,
        }
    }
}

impl core::ops::Deref for KStack {
    type Target = [u8];
    #[inline]
    fn deref(&self) -> &[u8] {
        match self {
            KStack::Heap(b) => b,
            // SAFETY: Guarded(top) 映射了 [top - STACK_SIZE, top) 共 `STACK_SIZE`（32 KiB）可读写内核栈。
            KStack::Guarded(top) => unsafe {
                core::slice::from_raw_parts((*top - STACK_SIZE) as *const u8, STACK_SIZE)
            },
        }
    }
}

impl core::ops::DerefMut for KStack {
    #[inline]
    fn deref_mut(&mut self) -> &mut [u8] {
        match self {
            KStack::Heap(b) => b,
            // SAFETY: 同 Deref；当前持有 `&mut KStack` 独占访问权。
            KStack::Guarded(top) => unsafe {
                core::slice::from_raw_parts_mut((*top - STACK_SIZE) as *mut u8, STACK_SIZE)
            },
        }
    }
}

impl Drop for KStack {
    fn drop(&mut self) {
        if let KStack::Guarded(top) = *self {
            let f = KSTACK_FREE_FN.load(core::sync::atomic::Ordering::Acquire);
            if f != 0 {
                // SAFETY: `set_kstack_ops` 在 boot 单线程期写入有效 `fn(usize)` 指针。
                let free_fn: fn(usize) = unsafe { core::mem::transmute(f) };
                free_fn(top);
            }
        }
    }
}

static KSTACK_ALLOC_FN: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static KSTACK_FREE_FN: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Wave 0 W0-8b：注册带硬件守卫页的内核栈分配/释放钩子（`kernel::kstack::init` 在
/// `mm::init` 后单线程窗调用一次；遵循 `arch ← sched ← kernel` 反转纪律，零 `static mut`）。
pub fn set_kstack_ops(alloc: fn() -> Option<usize>, free: fn(usize)) {
    KSTACK_FREE_FN.store(free as usize, core::sync::atomic::Ordering::Release);
    KSTACK_ALLOC_FN.store(alloc as usize, core::sync::atomic::Ordering::Release);
}

pub struct Task {
    /// 协作者切换上下文（HAL 的 callee-saved 子集）。
    pub ctx: TaskContext,
    /// 该任务私有内核栈（栈顶 16 对齐）。`None` = 复用 boot 栈（仅 idle/初始任务）。
    pub kstack: Option<KStack>,
    /// 调试名（串口打印）。
    pub name: &'static [u8],
    pub state: TaskState,
    /// 剩余时间片（**周期数**，2b-4 起）：由 `tick` 按 CNTVCT 增量递减（DVFS 后
    /// 实际时长不随频率漂移）；0 表示该被重调度。授予量 = `timer::slice_cycles()`。
    pub slice_left: u64,
    /// 1.1/S2：EEVDF 虚拟运行时间（权重归一后的周期数；`tick` 按实际周期增量
    /// 累加，`enqueue` 抬到当前平均虚拟时间）。仅 `Fair` 类消费。
    pub vruntime: u64,
    /// 1.1/S2：EEVDF 虚拟截止期（`vruntime + slice/weight`）；`Fair` 在
    /// `enqueue`/片耗尽时重算，作为同 `prio_effective` 带内的第一排序键。
    pub vdeadline: u64,
    /// 2b-2：任务地址空间 = TTBR0 页表 PA + ASID。`ttbr0 == 0` = 无 AS（内核空表，
    /// 低半必然 fault——身份表已退役）。switch 时经 HAL 激活（变化才写寄存器）。
    pub ttbr0: usize,
    /// 2b-2：`ttbr0` 对应的 ASID（0 = 无 AS）。
    pub asid: u16,
    /// 3-4a：任务所属进程的标签（调用方传入的不透明指针，0 = 无——内核任务/
    /// 早期 boot）。语义归 `内核` crate（syscall 层解释为该任务的 handle 表指针，
    /// per-process 表的派发载体）；sched 层只存取、不解释——保持 crate 边界
    /// 干净（进程调度不反向依赖内核）。
    pub proc_tag: usize,
    /// Wave 0 W0-7b：不透明单调策略键（0 = 未分配/内核任务哨兵；非 0 = 进程出生单调
    /// 序号 1,2,3…）。与内核堆指针 `proc_tag` 解耦，彻底消除 `policy_bind op=2`
    /// 向 EL0 泄露原始 EL1 堆地址。
    pub policy_key: u64,
    /// CP-13 v3（Wave 2DB）：**per-thread 不透明单调策略键**（0 = 未分配；
    /// 非 0 = 线程出生单调序号 1,2,3…——`try_prepare_user` 在
    /// `thread_key != 0` 时发放）。`effective_policy_key` 优先消费本键：
    /// 用户线程的策略粒度从**进程级**升到**线程级**；内核任务 / boot 手搭
    /// 任务仍走 `policy_key` / `proc_tag` 回退链（零漂移）。
    pub thread_policy_key: u64,
    /// CP-13 v3（Wave 2DC）：**策略面 band 覆盖位**（0 = 无覆盖——走
    /// `intent_effective` 派生；1..=4 = 显式带 id 覆盖）。写点 =
    /// `policy::apply`（活跃快照命中且 `Slot.band != 0` 时落位，`== 0`
    /// 时清位——表换装即撤销）；消费点 = `class_of_task`（**优先于
    /// `intent_effective`**——策略面意见高于 intent 派生）。在环改档经
    /// `Runqueue::density_reclass` 重登密度账本（改档不重登 = 账本
    /// 下溢回绕——`classify_unspecified_tick` 同律）。
    pub band_hint: u8,
    /// Plan B v0.5：本任务钉住的 Process `ObjRef` 地址（`process_start` 成功
    /// 时由 syscall 层写入——与那次 `retain` 同点成对；0 = 无（内核任务 /
    /// boot 手搭用户进程）。**退出钩子消费**：任务退出时置 Exited + 唤醒
    /// TERMINATED 等待者 + drain 该 Process 的表 + release 本钉住。语义归
    /// `内核` crate，sched 只存取（同 `proc_tag` 的 crate 边界纪律）。
    pub pinned: usize,
    /// T-1：本任务钉住的 Thread `ObjRef` 地址（`thread_start` 成功时由
    /// syscall 层写入——与那次 `retain` 同点成对；0 = 无（首线程/内核任务
    /// ——首线程无独立 Thread 钉住对）。**退出钩子消费**：Thread 簿记
    /// （exited 置位 + join 唤醒）+ release 本钉住。语义归 `内核` crate，
    /// sched 只存取（同 `pinned` 的 crate 边界纪律）。
    pub thread_key: usize,
    /// S-3b（子案 §9.6 步 b-1）：归属核（home CPU）——per-CPU runqueue 时代
    /// 任务的家队列号。spawn 时由放置路由（sched.rs 的 `place`）定一次（无表
    /// 内核任务恒 0；可铺核任务见它的六条律）；改写它的有三处——唤醒迁核
    /// （sched.rs 的 `eas_wake_pick`，只迁可跨核的任务）、跨核偷取（随迁）、
    /// 入环位（每次入环以目标环回写）。超时回家读它。单核形态恒 0。
    pub home_cpu: u8,
    /// S-3b（b-1 判谳补）：**可铺核资格位**——false（默认）= 恒家核（放置、
    /// 唤醒迁核、跨核偷取三条路都不挪它）；true = 放置时可按 EAS 与深度失衡
    /// K=2 判据改道对核（舰队放置目标在席时恒落目标核），此后可被唤醒迁核与
    /// 偷取挪到对核——挪不挪还要看有没有地址空间（可跨核资格
    /// `berry_balface::cross_cpu_eligible`）。写入源 =
    /// [`crate::sched::try_spawn_user`] 调用方语境（thread_start 铺核、
    /// process_start 恒家）。b-1 排障定谳：process 根（服务/IPC 公民——
    /// 含 console 灌沟形态的 burst 生产者）路由上快核后以即时派发垄断
    /// 共享通道槽（唤醒序/上限救不了派发延迟差）——v1 只铺**同进程计算
    /// 线程**（并行收益面），服务根留家核；b-2 偷取迁移再放开。语义归
    /// `内核` crate，sched 只存取（同 `pinned` 的 crate 边界纪律）。
    pub spread: bool,
    /// v1.3 EAS-1 首刀（`调点调度-v1.3` §6 placement 第一消费者·基础设施）：
    /// 放置偏置 hint——策略表 [`crate::policy::Directive::placement`] 三值
    /// 词汇（0 = 无意见（默认）/ 1 = 偏 little 省电簇 / 2 = 偏 big 性能簇）。
    /// 写点 = [`crate::policy::apply`]（表命中且 SMP 参与门开——**只存不
    /// 路由**）；消费点 = 唤醒路径核选择（真路由面等 smoke-smp 三相 LB
    /// 稳定后接）。单核形态恒 0（gate 关 = 写点零触发——空表等价纪律延伸
    /// 到放置面：placement 有值 = 无操作）。
    pub placement_hint: u8,
    /// S-2 E0（BKL 纪元，`SMP-S2实施设计草案.md` §2.3）：持锁义务位——「本任务
    /// 当前处于 KERN_LOCK 持锁窗」随任务走（不放 per-CPU——SVC 入口/切走点
    /// 可能换核）。置位 = arch SVC/fault 入口（`kern_lock::svc_enter` 经槽）；
    /// 清位 = dispatch 尾 `svc_exit` / `switch_away_forever_with` 收口 /
    /// `klock_exit`（内核任务直调包络）。sched 切换原语按位分诊：切走前放锁、
    /// 切回后重取（SVC 层 ~31 个 handler 零改动；内核任务直调位=0 幂等跳过）。
    /// 位只在任务自身执行流中被写 → 挂起期间稳定。
    ///
    /// **S-3c 义务⑥（F-L9）升持有集位图 u8**：bit0 已退役（原 KERN_LOCK
    /// 单 bool 位，c-2c slice 1 随 bit5 定名迁移删除）；bit1..=4 = 结构锁
    /// 四位（[`HELD_SQ`] 随 `sq_lock`/`sq_unlock` 记账，[`HELD_RQ0`]/
    /// [`HELD_RQ1`] 随 `rq_lock_of` 记账，[`HELD_REAPQ`] 随 `reapq_push`/
    /// `reap_drain` 记账）；bit5 = 表锁（C20 KL 收缩后 KL 本尊兼职）。
    ///
    /// **c-2c slice 2a 起切换舞蹈扩全位集**：切点按位集**逆序**物理放
    /// （内→外：TABLE→REAPQ→RQ1→RQ0→SQ）、**位保持置位**（跨挂起逻辑
    /// 持有义务——位只在任务自身执行流写 ⇒ 挂起期稳定），切回**正序**
    /// 物理重取（外→内，与嵌套窗取序/入口位集预取序一致，防跨核 ABBA）。
    /// 位号 = 锁序 rank（冻结序 SQ>队列>REAPQ>表）。结构取放对随位感知
    /// 退化（位已置 = 外层逻辑持有 → 物理取放跳过、配对闭窗同退化）；
    /// 2b 入口位集预取后方有结构位跨切点携带者（2a 全惰性零行为差）。
    pub held_locks: u8,
    /// SVC 入口锁类声明（c-2c slice 2b）：SVC 窗内 = 当前号类位集，窗外恒 0
    /// ——纯**断言执法元数据**（舞蹈分诊仍以 `held_locks` 物理真值为基：
    /// 内核任务窗外 held=0 而 mask≠0 的形态若用 mask 基会漏取 KL 永不放）。
    /// 执法点：`svc_window` 出口「锁位 == mask」、退出钩子点「锁位 ⊆ mask」
    ///（律单源 `berry_svcface::svc_exit_clean` / `svc_hook_clean`：TABLE 位
    /// 豁免、bit6/bit7 两位状态位不计；全谱死亡路径 mask=0x3E 时结构位恒 ⊆
    /// mask——该谓词空转面，见 sched.rs 注）。内核任务永不过 SVC 派发 ⇒
    /// 恒 0 亦执法成立。
    pub svc_mask: u8,
    /// RQ 持有掩码（2026-12-09 smp-sched 道）：本任务**逻辑持有**的 runqueue 锁
    /// 集合，位 = 核号——此刻物理持有，或跨挂起的持有义务（切换舞蹈物理放、
    /// 切回重取）。位感知退化的判定源（`sched.rs::rq_held_test`）：`held_locks`
    /// 只有 0 / 1 号环两位，槽宽升 16 之后原先「1 号及以上全记 RQ1 位」会把
    /// 别的环也当成已持有——包络里取 2 号环的锁被当成重入跳过，不持锁访问。
    /// 0 / 1 号环两位照旧记在 `held_locks` 上，与此处同置同清。只在本核、IRQ
    /// 屏蔽窗内读写（同 `held_locks`）。
    ///
    /// 宽度（2026-12-10 并流）：`u32`——`PERCPU_SLOTS` 随 Wave 2CC 升到 32 之后，
    /// 原先的 `u16` 在 16 号及以上的环上移位溢出（`1u16 << 16` 起：调试构建
    /// panic、发布构建回卷到低位——把 16..31 号环当成 0..15 号去放 / 取）。
    /// 掩码容量钉在 `sched.rs`（`PERCPU_SLOTS <= 32`），槽宽再升须先换这里。
    pub rq_held: u32,
    /// 多核延杀标记（延杀刀，2026-12-05）：对核发起的群杀（`process_terminate`
    /// / `process_exit`）只在对核环的锁窗里给本任务打这枚标记，由本任务所在
    /// 的核在下一个调度点（系统调用返回边界、tick、阻塞入口）或闲窗
    /// （idle 环顶、park 醒窗）消费并走标准退出链——对核绝不跨核摘环。合同
    /// 与首因码律单源 `berry_reapface::DeferKill`；sched 只存取。
    pub kill: berry_reapface::DeferKill,
    /// S19 切换护栏（Scheduler v2.0 Wave 0）：任务是否在某个核上持有硬件上下文/
    /// 内核栈的原子标志。切出侧经 [`hal::task::context_switch_release`]
    /// 在保存完 `prev` 末寄存器后以 `stlrb wzr, [x3]`（Release）清零，确保对核
    /// 仅在 `prev` 完整保存上下文并离栈后才可认领该任务。
    pub on_cpu: AtomicBool,

    // ---- 2b-4 表示法字段（`调度器设计.md` §3.6/§6：字段随 Phase 2b 落地，语义随后续
    // Phase 兑现——RR 不消费，为 EAS/PI/AI 调度预埋，免后改 TCB 布局返工）----
    /// 基础优先级（越大越高；`class_rt`/`class_deadline` 用，RR 不用）。
    pub prio_base: i32,
    /// 有效优先级 = max(base, 继承)（§3.6 PI 双优先级：判定一律看 effective）。
    /// v1 无 IPC/继承，恒等于 `prio_base`；P4 channel 落地后开始分叉。
    pub prio_effective: i32,
    /// PI 捐赠暂存（4-3b，`IPC设计.md` §2.1 QNX 发送者语义）：睡眠者等 channel
    /// 派生位（READABLE/WRITABLE）时，其有效优先级**捐赠给持有 peer 端点且
    /// 带解锁 right 的任务（SLEEPQ 在队或本核 RQ 在环）**——本字段记受捐额。
    /// 合成公式（[`crate::sched::refresh_effective`]）
    /// ：`prio_effective = max(prio_base + 策略权重, pi_inherited)`。
    /// **冻结语义（形 B 后）**：全图重推清/算 SLEEPQ 在队者 + 本核 RQ 在环者；
    /// P2 门闭窗（无 donor 可能且无待清睡眠者 boost）无重推 ⇒ 环上 boost
    /// 冻结随行（「server 处理消息期间持有」的 v1 形态），门开或任务自身
    /// 入睡时被重推清零回落（=「reply 即回退」的无 reply 等价物）。
    pub pi_inherited: i32,
    /// 预期运行时长 hint（纳秒；0 = 未指定）——AI 调度慢/快循环切分词汇
    /// （`AI调度设计.md`）。
    pub duration_hint_ns: u64,
    /// 能效倾向（EPP，§6）。
    pub epp: EppHint,
    /// 抢占阈值（ThreadX 语义：优先级不高于阈值者不抢占本任务；0 = 不设）——
    /// v3 AI 护栏词汇（`AI调度设计.md` 护栏节）。
    pub preempt_threshold: i32,

    // ---- 4-3c intent 字段（ADR #42 / `调度器设计.md` §3.8；编码 `intent.rs`
    // 冻结 0x00–0x05。v1 无调度消费点——字段先于消费者落地，免 TCB 返工）----
    /// 声明档（创建者定；0x00=UNSPECIFIED 不设限；pledge 只降不升——入口随
    /// 声明入口落地）。**u8 越小档越高**。
    pub intent_declared: u8,
    /// 有效档 = min(declared, 消息借来的)（**每消息重导**，`intent.rs::settle`
    /// ——非单调累积，弱消息自然回落）。在环直改本字段须配
    /// [`crate::runqueue::Runqueue::density_reclass`] 重登（生产唯一在环
    /// 写点 = settle 锁包臂）或 [`crate::runqueue::Runqueue::resync_density`]
    /// 洗账（ktest 手搓面）——机会五③密度账本化 2026-11-19，漏登 =
    /// `integrity_check` 双边等式响亮。
    pub intent_effective: u8,
    /// 当前借入 intent 的消息链跳数（借入时随消息头记录；转发快照 +1）。
    pub intent_hop: u8,
    /// 本次借入开始时刻（纳秒，结算侧戳——每跳执行预算帽的计时起点）。
    pub intent_since: u64,
    /// 借入消息携带的链累计持有时长（纳秒；转发快照累加自己持有段）。
    pub intent_acc: u64,
    /// K4 刀 1：AI 负载阶段类（`SchedAttr.phase`——0 None / 1 Compute / 2 MemoryBound / 3 IoBound /
    /// 4 Display）。与 intent 正交：intent 说"多急"、phase 说"在做什么"。消费：`place()` 对
    /// MemoryBound 反 LLC 亲和（多 LLC 机器上分散 KV-cache 扫描）；IoBound 放宽 timer slack。
    pub phase: u8,
    /// CPU 亲和掩码（bit i = 可在 CPU i；0 = 无约束）。生效位 `SA_FLAG_AFFINITY`（wire v2）。
    /// **硬约束**：`place()` spread 分支 / 唤醒选核 / 偷取目标三处与 online ∩ 候选取交集；
    /// 候选全空时回退 mask 内最闲核——亲和是约束，EAS/LLC 是偏好。`spread=false` 任务恒
    /// CPU0（亲和位忽略——与 ttbr0==0 内核任务同律）。syscall 入口校验 mask ∩ online 非空。
    pub affinity: u32,
    /// Wave 2CJ：per-task timer slack 覆写位（0x63 timer_set 三元组的
    /// slack 槽）。`u64::MAX` = 未覆写（走全局帽/intent 表）；有限值 =
    /// 本任务下一次睡眠的显式 slack 帽（LATE-only——zx_timer_set 形
    /// 单形，CENTER 留窗）。消费点 = `block_current` 的 timer_slack
    /// 合成；`timer_set` 睡醒后清回 `MAX`（一次性）。
    pub timer_slack_ns: u64,

    // ---- 侵入式双向环形链表链接（runqueue 用；`Cell` 以支持 `&Runqueue` 下旋转）----
    pub(crate) rq_prev: Cell<Option<NonNull<Task>>>,
    pub(crate) rq_next: Cell<Option<NonNull<Task>>>,

    // ---- 4-0 睡眠/等待字段（`sched::block_current`；SLEEPQ 侵入式链接）----
    /// 睡眠队列链接（SLEEPQ 双向、按 `wait_deadline` 升序——最近到期在头，
    /// 超时扫描可早停）。与 runqueue 链接**互斥使用**：Blocked 任务不在
    /// runqueue 上、Ready/Running 任务不在 SLEEPQ 上。
    pub(crate) sleep_prev: Cell<Option<NonNull<Task>>>,
    pub(crate) sleep_next: Cell<Option<NonNull<Task>>>,
    /// 等待对象标识（0 = 纯 sleep（thread_sleep）；非 0 = 对象地址（4-1 起
    /// Event/Channel 的 ObjRef 地址）——唤醒方 `wake_matching` 按此匹配）。
    pub wait_obj: usize,
    /// 等待的信号位请求（唤醒方须 `wait_obj` 匹配**且**与本掩码相交才摘）。
    pub wait_signals: u64,
    /// 等待截止（CNTVCT 周期；`u64::MAX` = 无限等）。超时扫描摘除置 Timeout。
    pub wait_deadline: u64,
    /// 入睡时刻 CNTVCT（`block_current` 戳；唤醒遥测环记 block→wake 延迟用
    /// ——`AI调度设计.md` §4 第一级「唤醒模式」数据源）。
    pub wait_since: u64,
    /// 睡眠钉登记（2026-11-24）：`sleep_pins` = 本任务内核栈上「跨睡眠
    /// retain 的对象指针数组」首地址（元素 = ObjRef 地址），`sleep_pins_n` =
    /// 元素数；(0, 0) = 无登记。写点 = kernel 侧 wait_one/wait_many 与 pager
    /// 供给号入口（retain 之后、睡前）与各自唯一出口（放钉之前清零）；消费
    /// 点 = 三条退出面——群杀路径 [`crate::sched::kill_all_tasks_by_pinned`]
    /// 的两臂与自退尾（被杀的任务永不续行，原定醒来出口的放钉不会发生，
    /// 由放行方经登记指针代放）。登记形是「指向栈上数组的指针」而非内联
    /// 集合：钉数随调用面变（wait_many 至多 16、供给表至多 64），Task 不背
    /// 定容数组。语义归 `内核` crate，sched 只存取（同 `pinned` 的 crate
    /// 边界纪律）。
    pub sleep_pins: usize,
    pub sleep_pins_n: u8,
    /// 唤醒原因（`block_current` 的返回值来源；唤醒方/超时扫描写入，
    /// 睡眠者续行时读取即消费）。
    pub wakeup: Cell<WakeReason>,
    /// 唤醒时刻 CNTVCT（G3-4 bench-lat：`note_wake` 戳，醒来任务续行时
    /// `wake_stamp_take` 取走即消费——run 侧读点 = 醒后首段内核执行，
    /// rt_probe 的 wake_vct 读点同族。0 = 无在途戳）。
    pub wake_vct: Cell<u64>,

    // ---- P2-1 同键兄弟链（`sched::KEY_HEADS` 键桶链；与 SLEEPQ 双挂）----
    /// 同键链上一个等待者（非环形双向——同 `sleep_prev`/`sleep_next` 形制；
    /// 维护收口在 `SleepQueue::insert_sorted`/`unlink` 两机械面，见
    /// `sched.rs` KEY_HEADS 块注）。真对象键等待者入队时接线、离队时摘线；
    /// 纯睡（0）/WAIT_ANY 哨兵不入链（两字段恒 `None`）。
    pub(crate) key_prev: Cell<Option<NonNull<Task>>>,
    /// 同键链下一个等待者（同上）。
    pub(crate) key_next: Cell<Option<NonNull<Task>>>,

    // ---- 运行账第一真源（可观测性 §3 :35 ProcStatRec 家——进程账读口
    // op4 刀）：调度器切点/醒点是运行账的唯一发生点 = 账本本体，本组字段
    // 是其自然存放（memstat 裁决 5「聚合账 vs 明细账」镜像论证——非第二
    // 记账源）。计数器族常开不随 trace_off（op3「观测计数 ≠ 环记录面」
    // 判例直移）；全 Relaxed（统计信号无序角色）----
    /// 累计在核 CNTVCT 周期（v1 诚实口径 = 墙钟在核时长含 IRQ 屏蔽窗；
    /// 切出侧结算差，ns 换算归消费方——快照头 cntfrq 唯一源）。
    pub cpu_ticks: AtomicU64,
    /// 累计让出 CPU 次数（yield/抢占/睡眠/退出/park 五形全计——与全局
    /// SWITCHES 13 位口径对齐非 SWITCHES_TT 窄口径）。
    pub switches: AtomicU64,
    /// 累计唤醒次数（Signaled+Timeout 双因合计——note_wake 无条件臂）。
    pub wakes: AtomicU64,
    /// 当前段切入戳（CNTVCT；0 = 无在途段〔含从未上核〕——内部瞬态不
    /// 导出，ProcStatRec 面结构性缺席）。切出结算后清 0：park 派发路径
    ///（dispatch_from_park_ctx 无 note_switch）不盖戳，残留旧戳会把
    /// park+就绪时长记入 cpu_ticks（歪账）——清 0 使未盖戳段零结算
    ///（诚实少计非虚计）。
    pub run_since: AtomicU64,

    // ---- Scheduler v2.0 Wave 3+4：异构核不变需求、微架构画像与 UClamp/Misfit 字段 ----
    /// 三路融合不变算力需求（PELT + UtilEst + WALT 8ms 窗口）。
    pub util: berry_peltface::HybridUtil,
    /// ARMv8.4-AMUv1 / PMUv3 定点 EWMA 微架构工作负载分类器（IPC + 访存停顿）。
    pub microarch: berry_peltface::MicroarchStats,
    /// 上一次采样到的 AMUv1 Group-0 四路计数器快照（全零 = 尚未采样）。
    pub amu_last: hal::amu::AmuSample,
    /// 任务声明的 UClamp 算力下限（0..=1024；默认 0 = 无下限抬升）。
    pub uclamp_min: u32,
    /// 任务声明的 UClamp 算力上限（0..=1024；默认 1024 = 不设限）。
    pub uclamp_max: u32,
    /// 优先级继承（PI）传播来的 UClamp 下限（0..=1024；默认 0）。
    pub pi_uclamp_min: u32,
    /// 连续算力失配（misfit）拍数计数器（默认门槛 3 拍防抖）。
    pub fit_streak: berry_peltface::FitStreak,
    /// 连续可下拢到更低算力档位的拍数计数器（低负载回落防抖）。
    pub down_streak: u8,
    /// 上次跨核迁移时间戳（纳秒；0 = 尚未迁移，用于 2ms 缓存热期抑制乒乓）。
    pub last_mig_ns: u64,
    /// 失配上迁请求原子标记（`Fair::tick` / `account_switch_out` 置位 Release，负载均衡面消费）。
    pub misfit_up: AtomicBool,

    // ---- Scheduler v2.1：每任务物理能耗归因、生产唤醒延迟时间戳与 FrameToken 跨代句柄 ----
    /// 每任务累计物理 CPU 能耗归因（微焦耳 μJ，Relaxed 纯原子统计）。
    pub energy_uj: AtomicU64,
    /// 分母为固定系统计数器频率；单写者为当前运行核，随任务迁移。
    pub(crate) energy_remainder: u64,
    /// 最近一次唤醒时刻 CNTVCT（0 = 无在途戳；`note_switch` 切入时原子 `swap(0)`
    /// 计算真实 wake-to-run 延迟并写入生产级 `hdr::record_wake_lat_ns`）。
    pub wake_ts_vct: AtomicU64,
    /// 自上次唤醒以来在就绪环里等待的 CNTVCT 周期——UtilEst「想跑而没跑全」判据
    /// （`berry_peltface::starved_since_wake`）的等待账。唤醒点清零；切入时累加：
    /// 首段取 `wake_ts_vct`（唤醒到首次上核），其后各段取 `ready_since`。
    pub wake_wait_ticks: AtomicU64,
    /// 自上次唤醒以来实跑的 CNTVCT 周期——同一判据的实跑账。唤醒点清零；切出时
    /// 与 `cpu_ticks` 同笔累加（同样只在 `run_since` 盖过戳时结算）。
    pub wake_run_ticks: AtomicU64,
    /// 本段就绪等待的起点（CNTVCT；0 = 不在就绪等待中）：切出后仍在环上
    /// （`Ready`）时盖戳，切入时消费并入 `wake_wait_ticks`。阻塞与退出者记 0——
    /// 睡眠不是「想跑」。
    pub ready_since: AtomicU64,
    /// 当前绑定的活跃 `FrameToken` 64 位跨代句柄（`crate::frame_token::FRAME_TOKEN_NONE` = 未持有令牌；
    /// 预算耗尽、越期或句柄失配时自动剥离回 `FRAME_TOKEN_NONE`，免疫槽位复用 ABA）。
    pub frame_token_handle: AtomicU64,
}

impl Task {
    /// 读取策略查表有效键——优先返回 per-thread 不透明单调
    /// `thread_policy_key`（CP-13 v3：用户线程的策略粒度 = 线程级）；
    /// 其次返回进程级不透明单调 `policy_key`（内核任务 / boot 手搭用户
    /// 任务）；最后仅在 ktest 手搭 Task（两者皆 0 但直填 `proc_tag`）时
    /// 回退 `proc_tag as u64`。
    #[inline]
    pub const fn effective_policy_key(&self) -> u64 {
        if self.thread_policy_key != 0 {
            self.thread_policy_key
        } else if self.policy_key != 0 {
            self.policy_key
        } else {
            self.proc_tag as u64
        }
    }
}

impl Task {
    /// 分配一个新内核线程：32 KiB 栈 + 由 `new_kernel` 接线的初始上下文。
    ///
    /// 返回的 `Box<Task>` 地址即 runqueue / `current` 持有的裸指针来源。`entry` 须
    /// `-> !`（`exit` 原语或 loop 收尾；误返回经 trampoline 落 `task_exited_trap`）。
    /// **可信语境便捷包装**（OOM 直接 expect）；EL0 可达路径用 try 系。
    pub fn new_kernel(
        entry: extern "C" fn(usize) -> !,
        arg: usize,
        name: &'static [u8],
    ) -> Box<Task> {
        Self::new_kernel_with_as(entry, arg, name, 0, 0)
    }

    /// 同 [`Task::new_kernel`]，但挂地址空间（2b-2：`ttbr0`/`asid`，0/0 = 无 AS）。
    pub fn new_kernel_with_as(
        entry: extern "C" fn(usize) -> !,
        arg: usize,
        name: &'static [u8],
        ttbr0: usize,
        asid: u16,
    ) -> Box<Task> {
        Self::try_new_kernel_with_as(entry, arg, name, ttbr0, asid)
            .expect("内核线程装配（boot/ktest 可信语境）")
    }

    /// [`Task::new_kernel_with_as`] 的 try 版（3b3 H2）：栈/TCB 任一分配失败返
    /// `None` 而非 abort。
    pub fn try_new_kernel_with_as(
        entry: extern "C" fn(usize) -> !,
        arg: usize,
        name: &'static [u8],
        ttbr0: usize,
        asid: u16,
    ) -> Option<Box<Task>> {
        let (kstack, stack_top) = Self::try_alloc_kstack()?;
        let ctx = TaskContext::new_kernel(entry, arg, stack_top);
        Self::try_assemble(ctx, kstack, name, ttbr0, asid, 0)
    }

    /// 用户线程版（2b-4 首个 EL0）：`entry_va`/`sp0_va` 为**用户 VA**（须已在
    /// `ttbr0` 页表映射、AP 放行 EL0——`Perm::UserRw`），内核侧仍走 trampoline
    /// 接线（首切 `eret` 降 EL0，见 HAL `user_entry_trampoline`）。内核栈同
    /// 内核线程一样是 32 KiB（EL0 异常帧 + handler 都跑在它上面）。`proc_tag` = 所属进程标签
    /// （3-4a：syscall 层映射为该进程的 handle 表指针；0 = 无表——内核任务）。
    /// **可信语境便捷包装**（boot 直构用户进程用；OOM 直接 expect）。
    /// `arg1` = 入口第二参（x1——boot env 旗标面，06 号修窗件 1 后半；
    /// 既有单参消费者传 0）。`tls` = 入口 x2..x5 四元组
    ///（appspawn TLS 寄存器协议刀 2026-11-22——boot 直构路恒 `[0;4]`）。
    pub fn new_user_with_as(
        entry_va: usize,
        arg: usize,
        arg1: usize,
        tls: [usize; 4],
        sp0_va: usize,
        name: &'static [u8],
        ttbr0: usize,
        asid: u16,
        proc_tag: usize,
    ) -> Box<Task> {
        Self::try_new_user_with_as(entry_va, arg, arg1, tls, sp0_va, name, ttbr0, asid, proc_tag)
            .expect("用户线程装配（boot 可信语境）")
    }

    /// [`Task::new_user_with_as`] 的 try 版（3b3 H2）：32 KiB 栈 + TCB 装箱任一
    /// OOM 返 `None`——EL0 经 `process_start` 触发时内核侧折 -ENOMEM（原
    /// `vec!`/`Box::new` 直接 abort = EL0 可触发 panic，违 ABI §8.0）。
    pub fn try_new_user_with_as(
        entry_va: usize,
        arg: usize,
        arg1: usize,
        tls: [usize; 4],
        sp0_va: usize,
        name: &'static [u8],
        ttbr0: usize,
        asid: u16,
        proc_tag: usize,
    ) -> Option<Box<Task>> {
        let (kstack, stack_top) = Self::try_alloc_kstack()?;
        let ctx = TaskContext::new_user(entry_va, arg, arg1, tls, sp0_va, stack_top);
        Self::try_assemble(ctx, kstack, name, ttbr0, asid, proc_tag)
    }

    /// 出 32 KiB 内核栈 + 栈顶地址（栈向下长，顶 = 最高地址；页对齐 → 16 对齐）。
    /// Wave 0 W0-8b：若内核已注册守卫页分配器（`kstack::init` 后），优先分配带 4KiB
    /// 硬件未映射守卫页的高半 `KStack::Guarded`；注册前兜底回落堆分配 `KStack::Heap`。
    fn try_alloc_kstack() -> Option<(KStack, usize)> {
        let a = KSTACK_ALLOC_FN.load(core::sync::atomic::Ordering::Acquire);
        if a != 0 {
            // SAFETY: `set_kstack_ops` 在 boot 单线程期写入有效 `fn() -> Option<usize>`。
            let alloc_fn: fn() -> Option<usize> = unsafe { core::mem::transmute(a) };
            let top = alloc_fn()?;
            return Some((KStack::Guarded(top), top));
        }
        let mut v: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
        v.try_reserve_exact(STACK_SIZE).ok()?;
        v.resize(STACK_SIZE, 0);
        let kstack: Box<[u8]> = v.into_boxed_slice();
        let top = kstack.as_ptr() as usize + STACK_SIZE;
        Some((KStack::Heap(kstack), top))
    }

    /// 装配 Task 主体（两种入口共用；表示法字段全默认值）。try 化（3b3 H2）。
    fn try_assemble(
        ctx: TaskContext,
        kstack: KStack,
        name: &'static [u8],
        ttbr0: usize,
        asid: u16,
        proc_tag: usize,
    ) -> Option<Box<Task>> {
        // G5（§1.6-补）：intent_default 产品级缺省——boot-params 在位则
        // 新任务出生即带声明档（declared/effective 同置——`spawn_intent`
        // :1105 先例；推断注：设计表只指名 intent_declared，effective
        // 随置是「出生档 = 自身声明」语义的一致化，非设计明文）。缺席 =
        // UNSPECIFIED 现役零漂移。
        let idefault = crate::intent::intent_default();
        try_box(Task {
            ctx,
            kstack: Some(kstack),
            name,
            state: TaskState::Ready,
            slice_left: 0,
            vruntime: 0,
            vdeadline: 0,
            ttbr0,
            asid,
            proc_tag,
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
            prio_base: 0,
            prio_effective: 0,
            pi_inherited: 0,
            duration_hint_ns: 0,
            epp: EppHint::Efficiency,
            preempt_threshold: 0,
            intent_declared: idefault,
            intent_effective: idefault,
            intent_hop: 0,
            intent_since: 0,
            intent_acc: 0,
            phase: 0,
            affinity: 0,
            // Wave 2CJ：per-task timer slack 覆写位（0x63 timer_set 三元组
            // 的 slack 槽）。`u64::MAX` = 未覆写（走全局帽/intent 表）；
            // 有限值 = 本任务下一次睡眠的显式 slack 帽（LATE-only——
            // zx_timer_set 形单形，CENTER 留窗）。消费点 = block_current
            // 的 timer_slack 合成；timer_set 睡醒后清回 MAX（一次性）。
            timer_slack_ns: u64::MAX,
            rq_prev: Cell::new(None),
            rq_next: Cell::new(None),
            sleep_prev: Cell::new(None),
            sleep_next: Cell::new(None),
            wait_obj: 0,
            wait_signals: 0,
            wait_deadline: 0,
            wait_since: 0,
            sleep_pins: 0,
            sleep_pins_n: 0,
            wakeup: Cell::new(WakeReason::Pending),
            wake_vct: Cell::new(0),
            key_prev: Cell::new(None),
            key_next: Cell::new(None),
            // 运行账第一真源四字段（op4 刀 R1）：计数三件零起步、run_since
            // 0 = 无在途段。
            cpu_ticks: AtomicU64::new(0),
            switches: AtomicU64::new(0),
            wakes: AtomicU64::new(0),
            run_since: AtomicU64::new(0),
            // Scheduler v2.0 Wave 3+4：异构核不变需求、微架构画像与 UClamp/Misfit 默认值。
            util: berry_peltface::HybridUtil::new(0, 0),
            microarch: berry_peltface::MicroarchStats::new(),
            amu_last: hal::amu::AmuSample::default(),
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
        })
    }

    /// Scheduler v2.0 有效 UClamp 下限：取自身声明与 PI 继承的大者，再与
    /// **全局 PM UClamp 下限**（[`crate::class::uclamp_floor`]）取大者，最后
    /// 受上限（钳至 1024）约束——全局提频不破 per-task `uclamp_max` 钳位。
    #[inline]
    pub fn effective_uclamp_min(&self) -> u32 {
        self.uclamp_min
            .max(self.pi_uclamp_min)
            .max(crate::class::uclamp_floor())
            .min(self.uclamp_max.min(1024))
    }

    /// Wave 2AR：PI donor 的容量下限地板（Q10，0..=1024）。
    ///
    /// 1. 自身声明 / PI 继承的 UClamp 下限先合成；
    /// 2. INTERACTIVE 给 256、LATENCY_CRITICAL 给 512（关键路径服务
    ///    不因 prio=0 被压回小核）；
    /// 3. `d_eff > 0`（prio 或 PI 继承优先级非零）给 512；
    /// 4. 三路取 max 后钳到 1024。
    ///
    /// 该值与 `pi_donor_candidate_uclamp` 的第四参同源——旧判据只看
    /// `d_eff > 0`，会把 clamp-only donor 关在重推门外。
    #[inline]
    pub fn donor_uclamp_floor(&self) -> u32 {
        let base = self.effective_uclamp_min().max(self.pi_uclamp_min);
        let intent_floor = match self.intent_effective {
            crate::intent::INTENT_LATENCY_CRITICAL => 512,
            crate::intent::INTENT_INTERACTIVE => 256,
            _ => 0,
        };
        let prio_floor = if self.prio_effective.max(self.pi_inherited) > 0 {
            512
        } else {
            0
        };
        base.max(intent_floor).max(prio_floor).min(1024)
    }

    /// Scheduler v2.0 有效算力需求：三路融合需求（PELT + UtilEst + WALT）经有效 UClamp 区间夹取。
    #[inline]
    pub fn effective_demand(&self) -> u32 {
        self.util
            .effective_demand(self.effective_uclamp_min(), self.uclamp_max.min(1024))
    }
}
