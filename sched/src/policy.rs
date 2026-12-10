//! AI 策略注入——**三槽 RCU 式原子换表基础设施**（3-4c 留桩的机制面升级；
//! `AI调度设计.md` §2/§9、`路线图.md` Phase 3 出口增项）。
//!
//! 形态演进：策略表不再持 `&'static [Entry]` 热路径线性扫，而是**快照化**——
//! [`bind`] 把 `&[Entry]` 语义映射进 [`Snap`]（哈希桶 + 定长槽），经 [`publish`]
//! 原子换入三槽轮转区；决策路径（[`apply`]/[`weight_of`]）经 [`ACTIVE_GATE`]
//! Acquire 载入取**一份稳定快照**指针，O(1) 开放寻址查表（≤[`PROBE_MAX`] 步
//! 上界）。这是 v3 `policy_bind`（0x83）换表协议的机制底座**提前落地**——
//! 「事务化原子换表快照」半件已在本模块，共享环 + 键域扩展半件随 v3 协议落。
//!
//! 空态等价性不变（§2「AI 不在线时表为空/默认，等价于纯启发式」）：未绑
//! （[`ACTIVE_GATE`] = [`SENTINEL_EMPTY`] 哨兵 → [`EMPTY_SNAP`]），或已绑空表
//! （`count == 0`）→ [`apply`] 两次分支即返、**零写入**，与「接口缺席」逐位
//! 等价（ktest `POLICY ok` 断言，非口号）。唯一例外是 band 覆盖位：位非零的
//! 任务在空表下清位（见 [`apply`] 头注）——清完才与「接口缺席」逐位等价。
//!
//! 动作空间四类封顶（§2 战略裁决）：①放置 hint；②频率/热限 hint（**走 PM
//! 服务**、不经调度路径——不在表里）；③包络内权重微调（调度上是优先级档位，
//! 见 [`apply`] 头注）；④EPP 二值。**没有
//! 第五类**（尤其没有「直接改 RT 优先级/创建/杀任务」）。
//!
//! 并发纪律（SMP 三件套①原子化 ②hazard-lite ③写者锁俱落）：
//! [`apply`]/[`weight_of`] 对**表**只读——IRQ 屏蔽的决策路径调用，每次
//! 调用取一次快照指针、窗内不换（RCU 读临界区形态；apply 另递 divergence
//! 对账计数器——纯原子统计，非表写、非 TCB 写，见文件尾「Shadow
//! divergence 对账」节）；写点经 [`POLICY_LOCK`] 写者自旋锁串行化（③——
//! bind/bind_gen/bind_gen_shadow/bind_stashed/restore_stash_if_gen/promote/
//! demote 入口持锁，gen 检查+写入等复合临界区原子化；[`unbind`] 仍 boot/
//! ktest 清理专用单写者裸存）。
//! 槽一经发布内容不再改写——②起写者只写**非活跃且无 hazard**槽（读者进窗向
//! 本核 [`HAZARD`] 位发布在读槽号并验证 ACTIVE 未翻转，写者 [`publish`]
//! 扫描避让），他核在用槽不被覆写。读者出窗不清读标记，停泊核的位停在上次读
//! 的槽——故写者 [`publish`] 入口先走一次读者协议把**本核**位刷成当前 ACTIVE，
//! 阻塞集恒 ⊆ {ACTIVE, 对核读标记}：两核三槽下恒有空闲（旧前提「读窗串行 ⇒
//! 两核 hazard 收敛同槽」对停泊核不成立，调度审计 S22 止血）——这是遗留
//! [`HAZARD`] 位的账；[`RefCountHazardGate`] 的引用计数另算，嵌套守卫跨翻转
//! 可再占一槽，满覆盖在两核也可达。满覆盖时 [`publish`] 返 `None` 不 panic，经 [`promote`] 的 `Err` 折
//! -EAGAIN。单核/现状与旧固定轮转等价（锁恒立即获取，零行为变化）。
//! **active/shadow 双谱系单源槽门**（#62 锁模型 Wave 1 + S22 16 核根治）：
//! [`ACTIVE_GATE`] 与 [`SHD_GATE`] 均消费单源 `berry_polface::RefCountHazardGate<3, HAZARD_CPUS>`
//! （64B 对齐每核每槽引用计数 + 空态哨兵零占位快路径 + 嵌套/IRQ 抢占安全 + 满覆盖优雅退回
//! `None`/`-EAGAIN` 永不 panic），active 侧写者选槽经 `extra_blocked` 兼容遗留 [`HAZARD`]。
//!
//! 语义映射的边界（写者是受信内核侧，拒收面在此收口）：
//! - **key == 0 保留**：空槽哨兵键，注入条目带 0 键直接丢弃（`proc_tag = 0`
//!   的内核任务本就不可注入）；
//! - **重复键 first-wins**：与旧线性扫 `find` 语义一致（先到先得）；
//! - **溢出拒收**：条目数超 [`TBL_MAX`] 或探测窗（[`PROBE_MAX`] 步）满 →
//!   丢弃该条——O(1) 查表上界的代价面；
//! - **权重三点夹紧**：build 时夹 + [`apply`]/[`weight_of`] 消费点再夹
//!   （±[`WEIGHT_MAX`] 单调收窄，F9②——夹取是唯一方向，无提权路径）。

use crate::class::{class_of_task, TaskClass};
use crate::runqueue::Runqueue;
use crate::task::{EppHint, Task};
use berry_hal_aarch64 as hal;
use berry_polface::RefCountHazardGate;
use core::sync::atomic::{fence, AtomicBool, AtomicU32, AtomicU64, Ordering};

// ---- 判定面单源（W3-Q20）：常量族与查表/插槽/EPP 打包数学已迁
// `berry-polface`（host 可测钉板——散列锚点/探测窗不变式/first-wins/
// 窗满拒收/打包往返 13 测）；此处 re-export 后零第二实现，本文件只剩
// 存储机械（SNAPS/SHD 三槽区 + 原子发布/hazard-lite/写者锁——换表
// 并发协议判定律亦单源在 polface：RefCountHazardGate，active/shadow 双侧消费）。----
pub use berry_polface::{
    bucket_of, epp_pack, epp_unpack, lookup_slot_idx, InsertOut, BAND_SEL_NONE, KEY_EMPTY,
    BUCKETS, EPP_HAS, EPP_VAL, PROBE_MAX, Slot, TBL_MAX, WEIGHT_MAX,
};

/// 活跃槽号的哨兵值：三槽 0..=2 之外的 3 = OFF/回退态（指向 [`EMPTY_SNAP`]）。
const SENTINEL_EMPTY: u8 = 3;

/// 单条策略指令（v1 词汇表：③权重 + ④EPP + ①放置记录）。
#[derive(Debug, Clone, Copy)]
pub struct Directive {
    /// ① 放置 hint（目标核/簇；0 = 无意见）。v1 单核不消费，仅落字段。
    pub placement: u8,
    /// ③ 包络内权重微调（应用时夹紧 ±[`WEIGHT_MAX`]，写入 `prio_effective`）。
    pub weight: i32,
    /// ④ EPP 二值（`None` = 不覆盖）。
    pub epp: Option<EppHint>,
}

/// 表条目：`task_key` 命中的任务应用 `directive`。
///
/// v1 key = [`Task::proc_tag`]（进程标签；内核任务共 0——已有唯一稳定载体；
/// **0 键被空槽哨兵保留、注入即弃**）；v3 真 ABI 的 per-thread 键随
/// `policy_bind` 协议定（届时换键源，接口不变）。
#[derive(Debug, Clone, Copy)]
pub struct Entry {
    pub task_key: u64,
    pub directive: Directive,
}

// ---- 快照表示（#[repr(C)]：槽内 key 落偏移 0，可按位审计）----
// 槽值形单源 = `berry_polface::Slot`（W3-Q20 外迁）；本文件以别名消费，
// 既有代码路径零改动。

/// 快照槽：一条指令的扁平表示（16 字节）。`key == 0` = 空槽。
type SnapSlot = berry_polface::Slot;

/// 策略表快照：发布后**内容不可变**（写者只写非活跃槽——RCU 式换表）。
#[repr(C)]
pub(crate) struct Snap {
    /// 世代计数（每次 [`bind`] 递增；v3 遥测/换表协议的世代词汇先落地）。
    gen: u64,
    /// 实际入槽数（0 = 空表——[`apply`]/[`weight_of`] 的快路径分支位）。
    count: u32,
    _pad: u32,
    slots: [SnapSlot; BUCKETS],
}

impl Snap {
    /// 全零空快照（const fn——静态初始化 + build 基底两用）。
    const fn empty() -> Snap {
        Snap {
            gen: 0,
            count: 0,
            _pad: 0,
            slots: [SnapSlot::EMPTY; BUCKETS],
        }
    }
}

// ---- 三槽轮转 + 哨兵空表 ----

/// 三槽轮转区：写者写**非活跃且无 hazard**槽（三件套②）、经 [`ACTIVE_GATE`]
/// 发布——读者经指针取整表。
/// `static mut`（写面——`&raw mut` 取裸指针，不立引用；`static` 非 mut 拒
/// 可变裸指针借用，E0596——同 `class.rs` LAST_VCT 纪律）。
static mut SNAPS: [Snap; 3] = [const { Snap::empty() }; 3];
/// 哨兵空表——OFF/回退态（`ACTIVE_GATE.active() == SENTINEL_EMPTY` 时指向这里）。
static EMPTY_SNAP: Snap = Snap::empty();
/// 活跃侧三槽 RCU 引用计数槽门（单源 `berry_polface::RefCountHazardGate`）：
/// 初始活跃槽号为 [`SENTINEL_EMPTY`]（3 = 未绑/回退态），内含 64B 对齐的 16 核每槽
/// 原子引用计数表，支持嵌套读与 IRQ 抢占；发布序由 [`RefCountHazardGate::publish`] 保证。
static ACTIVE_GATE: RefCountHazardGate<3, HAZARD_CPUS> = RefCountHazardGate::new(SENTINEL_EMPTY);
/// 世代计数器（单写者递增，非通信值——Relaxed 足够）。
static GEN_NEXT: AtomicU64 = AtomicU64::new(1);

// ---- hazard-lite 槽回收（SMP 安全三件套②）----
//
// 防写者覆写他核在用槽：读者进窗先向**本核固定位**发布在读槽号，写者
// [`publish`] 扫描 {ACTIVE} ∪ HAZARD 避让。比真 hazard pointer 简在结构：
// 固定位（无链表、无动态分配）+ 无回收回调（避让判定内联在 publish）。
// 读者出窗**不清**（简化）：读窗在 IRQ 屏蔽窗内有限，下次进窗覆盖旧值
// 自然释放；单核形态 HAZARD[1] 恒 [`SLOT_NONE`] → 写者扫描恒让过。
// 停泊核不再进窗则其位**停在上次读的槽**不释放——「两核位收敛同槽」只对
// 两核都在频繁 pick 成立；写者 [`publish`] 入口先走一次 [`active_snap`] 把
// 本核位刷成当前 ACTIVE，阻塞集恒 ⊆ {ACTIVE, 对核位}（调度审计 S22 止血，
// 2026-11-24——停泊核下 EL0 经 PROMOTE 三槽占满撞 expect 的面由此关闭）。

/// hazard 位核数（支持 2..16 核——S22 根治：CPU 0..15 各自独占 64B 缓存行，
/// 永不别名 `HAZARD[1]`）。
pub const HAZARD_CPUS: usize = 16;
/// [`HAZARD`] 的未在读哨兵：0xFF，远离 ACTIVE 值域（0..=3）——永不与任何
/// 槽号/哨兵相等，写者扫描视同「该核未在读」。
pub const HAZARD_NONE: u32 = 0xFF;
/// 向后兼容别名（与 [`HAZARD_NONE`] 同值）。
#[allow(dead_code)]
const SLOT_NONE: u32 = HAZARD_NONE;
/// 64B 缓存行对齐的每核 hazard 发布位（Wave 0 W0-5：消除跨核伪共享）。
#[repr(C, align(64))]
struct AlignedHazard(AtomicU32);
const _: () = assert!(core::mem::align_of::<AlignedHazard>() == 64);

/// 每核在读槽号发布位：值 = 本核当前读窗的槽号，或 [`HAZARD_NONE`]（未在读）。
/// 热路径读者经 [`active_snap_guard`] 进窗占位、[`SnapGuard::drop`] 析构清回
/// [`HAZARD_NONE`]，停泊/空闲核绝不跨调用遗留陈旧槽号钉死三槽轮转。
static HAZARD: [AlignedHazard; HAZARD_CPUS] =
    [const { AlignedHazard(AtomicU32::new(HAZARD_NONE)) }; HAZARD_CPUS];

// ---- 策略写者自旋锁（SMP 安全三件套③）----
//
// 串行化所有策略表写者（bind/bind_gen/bind_gen_shadow/promote/demote）：
// bind_gen 的「gen 检查 + 写入」、promote 的「shadow 读 + 4KiB 拷贝 +
// publish」等复合写临界区须原子——两核写者交错会造成 gen 倒灌/旧表覆盖
// 新表（世代单调性被竞态穿透）。比 KL 轻量：无递归、无中断区分（写点
// 全在 SVC 上下文；决策路径 apply/weight_of 只读不加锁——读者由②
// hazard-lite + 已发布槽不可变保护，与写者锁无交集故无死锁面）。
// 锁序：在冻结锁序中钉「表/KL」档——禁嵌 RQ/SLEEPQ 窗内获取（持 RQ/
// SLEEPQ 者不得再进写者入口；POLICY_LOCK 窗内亦不得反向取队列锁）。
// 内部写辅助（build_snap/publish）不自行加锁——由公共写者入口统一持有
// 后调用；错误路径（early return）同解锁，锁不泄漏。
// 单核：CAS 首试即成（无争用）→ 零行为变化。
static POLICY_LOCK: AtomicBool = AtomicBool::new(false);

/// 取写者锁（三件套③）：CAS 自旋。失败侧 Relaxed（仅重试判定，无同步
/// 语义）；成功侧 Acquire——临界区内写（槽写/ACTIVE 翻转）不下沉到锁外。
fn policy_lock() {
    while POLICY_LOCK
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
}

/// 尝试非阻塞获取写者锁（IRQ 安全：锁忙立即返回 `false` 而非自旋，防同核 IRQ
/// 抢占正持 [`POLICY_LOCK`] 的写者路径导致自死锁）。
#[inline]
fn try_policy_lock() -> bool {
    POLICY_LOCK
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_ok()
}

/// 放写者锁：Release——临界区写先于锁释放对他核可见（解锁即发布）。
fn policy_unlock() {
    POLICY_LOCK.store(false, Ordering::Release);
}

// bucket_of 单源 = `berry_polface::bucket_of`（上方 re-export 位）；散列
// 锚点指纹钉板在 polface host 测（改乘数/移位量必红）。

/// 发布新快照（写者协议，三件套②）：**先走一次读者协议**（[`active_snap`]）把本核
/// [`HAZARD`] 刷成当前 ACTIVE，再扫描选**非活跃且无 hazard** 的槽写入 →
/// fence(Release) → ACTIVE.store(Release) 翻转。返回写入的槽号；三槽全在
/// {ACTIVE} ∪ HAZARD 里（满覆盖）则返 `None`、ACTIVE 不动、不 panic。
///
/// **先刷本核位（调度审计 S22 止血，2026-11-24）**：读者出窗不清读标记，停泊核
/// 的位永久停在上次读的槽；旧形 publish 直接扫描，阻塞集 = {ACTIVE, 本核陈旧
/// 读槽, 对核读槽} 可占满三槽——EL0 经 PROMOTE（唯一不经读者协议的写者入口：
/// bind_gen 先 `self_gen_now()`、bind_gen_shadow 先 `shadow_gen()` 都已刷新）
/// 三次即可撞「恒有空闲」的 expect，当核带 POLICY_LOCK 停摆。刷过之后遗留位的
/// 阻塞集恒 ⊆ {ACTIVE, 对核读标记}（本核位 == ACTIVE 只排除一槽，对核位至多再
/// 排除一槽；ACTIVE 为哨兵 3 时本核位落 3、对写者扫描惰性）。**这不再是满覆盖
/// 不可达的论证**：#62 Wave 1 换成 [`RefCountHazardGate`] 后阻塞集要并上全部核
/// 的引用计数，嵌套守卫跨翻转会让同一核同时持两个槽、第三槽是活跃槽——满覆盖
/// 在两核也可达。`None` 由调用方按各自语义处置（[`promote`] 折 Err、
/// [`bind_gen`] 折 false、shadow 侧折 false；[`bind`] 一族的 expect 只在「没有
/// 跨翻转的嵌套守卫在世」的 boot/ktest 单写者面成立）。
///
/// 槽选择不再固定 `(cur+1)%3` 轮转，改避让扫描——跳过①当前活跃槽（新读者
/// 持续经 ACTIVE 进入）②两核 [`HAZARD`] 位（他核在读/最近读窗的槽，未确认
/// 退出前不得复用）。hazard 位 Acquire 载入与读者「store(Release) + fence」
/// 发布序配对：读者先发 hazard 后读数据、写者先读 hazard 后写槽。写者经
/// [`POLICY_LOCK`] 全串行（③）无需 CAS；ACTIVE 入口载 Relaxed 即精确（锁内
/// 单写者自见 + 写点全串行；[`active_snap`] 的验证环在锁窗内首验即过）。
/// 写者协议的选槽（[`publish`] 的前半，三件套②）：**先走一次读者协议**
/// （[`active_snap`]）把本核 [`HAZARD`] 刷成当前 ACTIVE，再扫描选**非活跃且无
/// hazard** 的槽。返回可写的槽号；三槽全在 {ACTIVE} ∪ HAZARD 里（满覆盖）则返
/// `None`、ACTIVE 不动。调用契约：[`POLICY_LOCK`] 窗内。
fn pick_slot() -> Option<u8> {
    // S22 根治 + #62 Wave 1 单源槽门：写者在 POLICY_LOCK 窗内且不持任何活跃快照引用；
    // 若本核此前经 CPU 0 兼容路径的 `gen()`（保留读标记）遗留陈旧槽号，清回 `HAZARD_NONE`；
    // 随后经 `ACTIVE_GATE.try_pick_write_with` 发写侧 SeqCst Dekker 屏障并联合避让
    // 16 核引用计数与兼容 `HAZARD[0..HAZARD_CPUS]`。
    let cpu = hal::smp::cpu_id().min(HAZARD_CPUS - 1);
    HAZARD[cpu].0.store(HAZARD_NONE, Ordering::Release);
    ACTIVE_GATE.try_pick_write_with(|slot| {
        let s = slot as u32;
        for c in 0..HAZARD_CPUS {
            if HAZARD[c].0.load(Ordering::Acquire) == s {
                return true;
            }
        }
        false
    })
}

fn publish(new: Snap) -> Option<usize> {
    let w = pick_slot()?;
    // SAFETY: 单写者独占写**非活跃且无 hazard**槽——在窗读者经 ACTIVE_GATE 引用计数
    // 或兼容 HAZARD 保护（写者扫描已避让），写窗内无别名引用。static 存储期 = 整个
    // 程序运行期，ptr::write 不越界（槽号 < 3 经 RefCountHazardGate<3, _> 保证）。
    unsafe { core::ptr::write(&raw mut SNAPS[w as usize], new) };
    ACTIVE_GATE.publish(w);
    Some(w as usize)
}

/// 同 [`publish`]，内容取自留底 [`STASH`]：整份拷进选中的槽、世代改成 `gen`。
/// 留底是静态区里的一份（一张快照约 4 KiB），不给调用方的栈再压一份。
/// 调用契约：[`POLICY_LOCK`] 窗内。
fn publish_stash(gen: u64) -> Option<usize> {
    let w = pick_slot()?;
    // SAFETY: STASH 与 SNAPS[w] 都只在 POLICY_LOCK 窗内由独占写者访问（留底的
    // 两个写者入口与各 publish 入口同一把锁）；w 是非活跃且无 hazard 的槽
    // （pick_slot 已刷过本核读标记），拷完才经 ACTIVE_GATE.publish 定序翻转——
    // 发布前改写世代不违反「已发布槽内容不可变」。
    unsafe {
        core::ptr::copy_nonoverlapping(&raw const STASH, &raw mut SNAPS[w as usize], 1);
        (&raw mut SNAPS[w as usize].gen).write(gen);
    }
    ACTIVE_GATE.publish(w);
    Some(w as usize)
}

/// [`publish`] 满覆盖的错误型（三槽全在 {ACTIVE} ∪ HAZARD 里，无可写槽）——
/// [`promote`] 的 `Err` 侧，syscall `policy_bind` op3 折 -EAGAIN。嵌套守卫跨
/// 翻转时可达（见 [`publish`] 头注），不是拓扑扩核之后才有的语义位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublishFull;

/// RAII 快照读保护器（#62 Wave 1 单源 `ACTIVE_GATE` + 嵌套/IRQ 抢占完全安全）：
/// 进窗屏蔽 IRQ 并经 [`ACTIVE_GATE`] 递增每核每槽引用计数 + `SeqCst` 复检活跃槽，
/// 外层与内层守卫同时持各自槽号的独立引用计数，绝不互相覆盖；析构经
/// [`RefCountHazardGate::reader_exit`] 递减并恢复 IRQ 状态。
pub(crate) struct SnapGuard {
    cpu: usize,
    slot: Option<u8>,
    irq_flags: u64,
    snap: *const Snap,
}

impl SnapGuard {
    /// 借出受本守卫保护的不可变快照引用（生命周期绑定 `&self` ≤ 读窗）。
    #[inline]
    pub(crate) fn as_snap(&self) -> &Snap {
        // SAFETY: `self.snap` 指向静态区 `SNAPS[0..3]` 或 `EMPTY_SNAP`（'static 存储期）；
        // 若 `self.slot` 为 `Some(idx)`，`ACTIVE_GATE` 持有 `(cpu, idx)` 引用计数 ≥ 1
        // 经 SeqCst + active 复检保护本槽直至 `Drop`，且已发布槽内容不可变。
        unsafe { &*self.snap }
    }

    /// 取受保护快照裸指针（仅限守卫在世窗内消费，如 `bind_stashed` 整份拷贝）。
    #[inline]
    pub(crate) fn as_ptr(&self) -> *const Snap {
        self.snap
    }
}

impl Drop for SnapGuard {
    #[inline]
    fn drop(&mut self) {
        if let Some(slot) = self.slot {
            // Release：保证窗内全部快照读先于引用计数归零对他核写者可见。
            ACTIVE_GATE.reader_exit(self.cpu, slot);
        }
        hal::irq_restore(self.irq_flags);
    }
}

/// 取带 RAII 保护的活跃快照守卫（读者协议，三件套② + #62 Wave 1 单源 `ACTIVE_GATE`）。
pub(crate) fn active_snap_guard() -> SnapGuard {
    let irq_flags = hal::irq_save();
    hal::disable_irq();
    let cpu = hal::smp::cpu_id().min(HAZARD_CPUS - 1);
    let slot = ACTIVE_GATE.reader_enter(cpu);
    // SAFETY: `static mut` 取 `&raw const` 裸指针（不立引用）；槽内容发布后不可变，
    // 若 `slot == Some(idx)`，读窗由 `ACTIVE_GATE` 引用计数 ≥ 1 保护直至 `Drop`。
    let snap = unsafe {
        match slot {
            Some(0) => &raw const SNAPS[0],
            Some(1) => &raw const SNAPS[1],
            Some(2) => &raw const SNAPS[2],
            _ => &raw const EMPTY_SNAP,
        }
    };
    SnapGuard {
        cpu,
        slot,
        irq_flags,
        snap,
    }
}

/// 取活跃快照指针（兼容旧签名，保留 hazard 位不自动清——供 `gen()` 与 ktest
/// `POLHZ-K` 契约保留；热路径一律走 [`active_snap_guard`]）。
pub(crate) fn active_snap() -> *const Snap {
    let cpu = hal::smp::cpu_id().min(HAZARD_CPUS - 1);
    let mut idx = ACTIVE_GATE.active();
    loop {
        // 发布：本核在读 idx（哨兵 3 原样落位——对写者扫描惰性）。
        HAZARD[cpu].0.store(idx as u32, Ordering::Release);
        // Wave 0 W0-5：StoreLoad 全序屏障——保证 hazard 写先于 ACTIVE 复检读。
        fence(Ordering::SeqCst);
        // 验证：hazard 生效前 ACTIVE 未翻转。翻转 ⇒ 换当前槽号重发；
        // 单写者下 ACTIVE 静默期必至，环有限步收敛。
        let recheck = ACTIVE_GATE.active();
        if recheck == idx {
            break;
        }
        idx = recheck;
    }
    // SAFETY: `static mut` 取 `&raw const` 裸指针（不立引用——E0133 解除的
    // 就是这一层）；解引用的读窗纪律在调用点（读临界区内快照稳定）。
    unsafe {
        match idx {
            0 => &raw const SNAPS[0],
            1 => &raw const SNAPS[1],
            2 => &raw const SNAPS[2],
            _ => &raw const EMPTY_SNAP, // OFF/回退态
        }
    }
}

// ---- ktest 面（调度审计 S22 钉板：三槽 hazard-lite 的「恒有空闲」前提在停泊核下
// 不成立）——ACTIVE 侧读标记与活跃槽号的观察/注入口。单核 ktest 无对核在跑，
// 「对核停泊：最近一次读窗停在某实槽、此后不再 pick」只能手置对核位模拟。----

/// ktest 面：把 `cpu` 核的 ACTIVE 侧在读标记（[`HAZARD`]）置成 `slot`——模拟该核
/// 「最近一次读窗停在 `slot` 且此后不再 pick」的停泊形态（读者出窗不清是现状，
/// 见 HAZARD 块注）。生产路径该位只由 [`active_snap`] 写；本口仅供 ktest 手搭
/// 停泊核。调用契约：屏蔽窗内、无并发读者（ktest 单线程窗）。
pub fn hazard_set_kt(cpu: usize, slot: u32) {
    assert!(cpu < HAZARD_CPUS, "hazard_set_kt: cpu {} 超出核数 {}", cpu, HAZARD_CPUS);
    HAZARD[cpu].0.store(slot, Ordering::Release);
}

/// ktest 面：读 `cpu` 核 ACTIVE 侧在读标记原值（钉板存盘/恢复用；哨兵
/// [`SLOT_NONE`] = 该核未在读）。
pub fn hazard_get_kt(cpu: usize) -> u32 {
    assert!(cpu < HAZARD_CPUS, "hazard_get_kt: cpu {} 超出核数 {}", cpu, HAZARD_CPUS);
    HAZARD[cpu].0.load(Ordering::Acquire)
}

/// ktest 面：当前活跃槽号（[`ACTIVE_GATE`] 一次 Acquire 载入——[`SENTINEL_EMPTY`] = 未绑）。
/// **纯观察、不发 hazard**：要在 ktest 里「读一次 [`active_snap`]」（发本核在读
/// 标记的读者协议本体）用 [`gen`]；本口专为「两次换表之间本核不读」的断言取落点
/// ——用 [`gen`] 观察会把陈旧读标记刷掉，钉板即失牙。
pub fn active_slot_kt() -> u32 {
    ACTIVE_GATE.active() as u32
}

/// O(1) 查表：开放寻址线性探测，≤[`PROBE_MAX`] 步；`key == 0`（空槽哨兵）
/// 早退。**空槽早退可靠性**：插入与查表走同一探测序列、插入落**首个**空槽
/// → 键在槽 i 当且仅当其探测序列 0..i 全被占——查表先遇空槽即可断缺席。
fn lookup_o1(snap: &Snap, key: u64) -> Option<&SnapSlot> {
    // 判定律单源 `berry_polface::lookup_slot_idx`（W3-Q20 外迁——探测环
    // 唯一实现），此处零拷贝壳：切片借入、下标回投引用（生命周期挂
    // snap，消费点 apply/weight_of 的 &SnapSlot 面不变）。
    berry_polface::lookup_slot_idx(&snap.slots, key).map(|i| &snap.slots[i])
}

/// 快照插槽（壳——判定律单源 `berry_polface::insert_slot`，W3-Q20 外迁）：
/// 探测窗内首个空槽写入；重复键 first-wins；窗满拒收。消费侧按
/// [`InsertOut`] 三态入账（越包络夹取/窗满拒收的原子计数归本模块——纯面
/// 无存储）。返回是否真插入。
///
/// M4 band 选择位（ADR #42 第二段骨架）：v1 [`Directive`] 无 band 字段
/// （kernel 侧 `PolicyEntryABI._rsv` 非 0 一律 -EINVAL，v1 ABI 不透传）
/// ——写路恒 [`BAND_SEL_NONE`]（无意见）；band 位真值写入随 v3
/// `policy_bind` 协议开（届时扩 Directive/ABI 镜像，Snap 槽位已预留——
/// `Slot::band` @ 偏移 14，16B 布局不变）。带 id ↔ intent 档映射单源
/// `berry_iprofile::band_id_of_intent`（带键 = intent：现役集 = 四带
/// 0x01–0x04——词汇门 `band_enabled` 单源，2026-11-17 ×4 全开）。
/// **ADR #21 带内纪律**：band/intent 不入 AI 动作空间——
/// v3 写者的授权面（product 配置/manifest 通道，非策略服务动作）随协议
/// 立法再定，本刀只落数据位。
fn snap_insert(snap: &mut Snap, key: u64, d: &Directive) -> bool {
    // 判定与写入单源；计数按三态分支（与旧内联实现逐语义对齐）。
    let out = berry_polface::insert_slot(
        &mut snap.slots, key, d.weight, d.placement, BAND_SEL_NONE, d.epp,
    );
    match out {
        InsertOut::Inserted { weight } => {
            if weight != d.weight {
                CLAMP_WEIGHT.fetch_add(1, Ordering::Relaxed); // 越包络被夹入账
            }
            true
        }
        InsertOut::Duplicate => false, // 重复键：先到先得（无计数面）
        InsertOut::ProbeFull => {
            REJECT_PROBE_FULL.fetch_add(1, Ordering::Relaxed); // 窗满拒收入账
            false
        }
    }
}

/// 从 `&[Entry]` 构建快照：TBL_MAX 截尾、0 键丢弃、重复/溢出拒收（计数只
/// 记真入槽者）。build 后即不可变——发布后无人再改写。
fn build_snap(tbl: &[Entry], gen: u64) -> Snap {
    let mut snap = Snap::empty();
    let mut n: u32 = 0;
    // 拒收入账：超载截尾（take 前先记——被截掉的每条都是注入方给多的）。
    REJECT_OVERFLOW.fetch_add(tbl.len().saturating_sub(TBL_MAX) as u64, Ordering::Relaxed);
    for e in tbl.iter().take(TBL_MAX) {
        if e.task_key == KEY_EMPTY {
            REJECT_KEY0.fetch_add(1, Ordering::Relaxed); // 哨兵键丢弃入账
            continue; // 哨兵键保留
        }
        if snap_insert(&mut snap, e.task_key, &e.directive) {
            n += 1;
        }
    }
    snap.gen = gen;
    snap.count = n;
    snap
}

/// 绑定表（v1 仅内核侧 ktest/boot 期调用；v3 由 `policy_bind` 经共享环换表）。
/// 语义映射：`&[Entry]` → [`Snap`] 快照 + [`publish`] 原子换入。写者入口
/// （③）：[`POLICY_LOCK`] 全程持锁——gen 自增与 publish 同锁内原子。
///
/// 满覆盖（[`publish`] 返 `None`）：本入口不是 EL0 可达面（ktest/boot 单写者），
/// 调用时没有跨翻转的嵌套守卫在世即不可达（见 [`publish`] 头注）；保持响亮——
/// boot 表未发布即当场抓住，不静默。调用侧别在持着快照守卫的时候调它。
pub fn bind(tbl: &'static [Entry]) {
    policy_lock();
    let gen = GEN_NEXT.fetch_add(1, Ordering::Relaxed); // 锁内单写者，非通信值
    let published = publish(build_snap(tbl, gen));
    policy_unlock();
    published.expect("policy::bind：boot/ktest 单写者面 publish 满覆盖 = 协议违约");
}

/// 读活跃快照 gen（内部，走 RAII [`SnapGuard`] 出窗自动清 hazard 位）。
fn self_gen_guarded() -> u64 {
    let guard = active_snap_guard();
    guard.as_snap().gen
}

/// 读活跃快照 gen（内部）：经 [`active_snap`] 读 `.gen`，保留本核 hazard 位
/// （供 [`gen`] 与 ktest `POLHZ-K` 停泊核验证契约消费）。
fn self_gen_now() -> u64 {
    // SAFETY: 指针源自 active_snap（静态区槽位/哨兵，'static 生存期）；
    // 已发布槽内容不可变（写者只写非活跃且无 hazard 槽，②）——本读窗内快照稳定。
    unsafe { (*active_snap()).gen }
}

/// 当前活跃快照的世代数（读点观察用）：未绑（哨兵 [`EMPTY_SNAP`]）→ 0，
/// 已绑 → 最后一次 [`bind`]/[`bind_gen`] 发布的 gen。v3 `policy_bind`
/// 换表协议世代词汇的读侧——写者带 gen 重放对账、遥测基准值。
///
/// S22 16 核护栏：仅 CPU 0 保留旧 [`active_snap`] 不清位行为以满足 boot ktest
/// `POLHZ-K`（该测在 CPU 0 断言 `gen()` 后 `hazard_get_kt(0)` 落当前活动槽）；
/// CPU 1..15 全部走 RAII [`self_gen_guarded`] 出窗自动恢复 hazard，保证停泊副核
/// 永不滞留槽号（至多 CPU 0 占 1 槽 + `ACTIVE` 占 1 槽 ≤ 2 < 3，三槽轮转永不被
/// 停泊核永久钉死）。
pub fn gen() -> u64 {
    if hal::smp::cpu_id() == 0 {
        self_gen_now()
    } else {
        self_gen_guarded()
    }
}

/// 带世代的换表 + 陈旧拒收（v3 `policy_bind` 换表协议的写侧底座）：传入
/// gen 必须**严格大于**当前活跃世代（`gen <= self_gen_guarded()` 即拒收）——
/// 写者重放/乱序到达的旧表不得覆盖新表，世代单调性在此收口。受理则用
/// **传入 gen**（非 [`GEN_NEXT`] 自增——那是 [`bind`] 的自动通道）
/// build_snap + publish，gen 记入 [`Snap::gen`]。输入放宽到非 `'static`
/// `&[Entry]`：快照化后条目 build 时全量拷入 [`Snap`]，发布即与调用方
/// 数据解耦，无需静态生存期。
///
/// 返回：true = 换表成功；false = 未受理（活跃快照未动）——陈旧拒收（`gen <=
/// self_gen_guarded()`）或 [`publish`] 满覆盖（`policy_bind` op1 对 false
/// 统一回 -EAGAIN，两种未受理都是「稍后重试」语义）。写者入口（③）：gen 检查
/// 与 publish 同在 [`POLICY_LOCK`] 窗内——两核写者交错不会把「检查过的新 gen」
/// 写进「已被更新的表」（检查+写入原子性在此收口）。
pub fn bind_gen(tbl: &[Entry], gen: u64) -> bool {
    policy_lock(); // gen 检查 + 写入的复合临界区（③）：锁内原子
    if gen <= self_gen_guarded() {
        policy_unlock(); // 错误路径同解锁（early return 不泄漏锁）
        return false; // 陈旧拒收：世代必须严格递增
    }
    let ok = publish(build_snap(tbl, gen)).is_some();
    policy_unlock();
    ok
}

// ---- CP-13 v3（Wave 2DC）：band 位写路——活跃快照合并式换装 ----
//
// 形态：`0x83 policy_bind` op=9 BAND_COMMIT 的写侧底座。**不动 `Directive`**
// （44 处既有构造零漂移）——band 覆盖位直接写进快照槽的预留位
// （`Slot.band` @ 偏移 14，16B 布局不变），合并语义 = **活跃快照整份拷贝
// + 逐键改 band**（既有键保 weight/EPP/placement，缺席键以 weight=0 /
// placement=0 / EPP=None 插入）。

/// 合并缓冲：活跃快照的整份拷贝（约 4 KiB；`static mut`——只在
/// [`POLICY_LOCK`] 窗内由独占写者经裸指针读写，不立引用）。
static mut BAND_SNAP: Snap = Snap::empty();

/// 同 [`publish_stash`]，内容取自 [`BAND_SNAP`]：整份拷进选中的槽、世代
/// 改成 `gen`。调用契约：[`POLICY_LOCK`] 窗内。
fn publish_band(gen: u64) -> Option<usize> {
    let w = pick_slot()?;
    // SAFETY: BAND_SNAP 与 SNAPS[w] 都只在 POLICY_LOCK 窗内由独占写者访问
    // （band 写者入口与各 publish 入口同一把锁）；w 是非活跃且无 hazard 的
    // 槽（pick_slot 已刷过本核读标记），拷完才经 ACTIVE_GATE.publish 定序
    // 翻转——发布前改写世代不违反「已发布槽内容不可变」。
    unsafe {
        core::ptr::copy_nonoverlapping(&raw const BAND_SNAP, &raw mut SNAPS[w as usize], 1);
        (&raw mut SNAPS[w as usize].gen).write(gen);
    }
    ACTIVE_GATE.publish(w);
    Some(w as usize)
}

/// **band 位写路**（CP-13 v3 / Wave 2DC）：活跃快照合并式换装——
/// 把 `(task_key, band)` 覆盖位合并进一份活跃快照拷贝再以新世代发布。
///
/// 语义：
/// - `entries` 的 band 值域 = 0..=4（0 = 撤销覆盖——回 intent 派生；
///   1..=4 = 显式带 id）——**值域执法在调用方**（syscall handler 收口，
///   本函数只做合并与发布）；
/// - 既有键：**只改 band**，weight/EPP/placement 原样保留；
/// - 缺席键：以 weight=0 / placement=0 / EPP=None 插入（band-only 条目）；
/// - `gen` 必须严格大于当前活跃世代（陈旧拒收，同 [`bind_gen`]）；
/// - 满覆盖（三槽全在 {ACTIVE} ∪ HAZARD）→ false（调用方折 -EAGAIN）。
///
/// 调用方纪律：同 [`bind_gen`]——IRQ 屏蔽窗（klock 包络）内调。
pub fn bind_band_gen(entries: &[(u64, u8)], gen: u64) -> bool {
    policy_lock();
    if gen <= self_gen_guarded() {
        policy_unlock();
        return false; // 陈旧拒收：世代必须严格递增
    }
    // ①活跃快照整份拷进合并缓冲（RCU 读守卫窗内源稳定）。
    {
        let guard = active_snap_guard();
        // SAFETY: POLICY_LOCK 独占写者写 BAND_SNAP；源指针来自
        // active_snap_guard（静态区槽位/哨兵，'static；已发布槽内容不可
        // 变，guard 持有期间不被写者复用）。整份拷贝，不立引用。
        unsafe { core::ptr::copy_nonoverlapping(guard.as_ptr(), &raw mut BAND_SNAP, 1) };
        drop(guard);
    }
    // ②逐键合并：既有键改 band、缺席键插入 band-only 条目。
    // SAFETY: BAND_SNAP 只在 POLICY_LOCK 窗内由本独占写者访问。
    let snap = unsafe { &mut *core::ptr::addr_of_mut!(BAND_SNAP) };
    for &(key, band) in entries.iter() {
        if key == KEY_EMPTY {
            continue; // 哨兵键：与既有 build 语义一致（丢弃）
        }
        match berry_polface::lookup_slot_idx(&snap.slots, key) {
            Some(idx) => {
                snap.slots[idx].band = band; // 既有键：只改 band
            }
            None => {
                // 缺席键：band-only 插入（weight=0 / placement=0 / EPP=None）。
                if let InsertOut::Inserted { .. } = berry_polface::insert_slot(
                    &mut snap.slots,
                    key,
                    0,
                    0,
                    band,
                    None,
                ) {
                    snap.count = snap.count.saturating_add(1);
                }
                // Duplicate 不可达（先查过缺席）；ProbeFull = 表满拒收
                //（count 不加，静默丢这一条——与 build_snap 同语义）。
            }
        }
    }
    // ③以传入 gen 发布合并快照。
    let ok = publish_band(gen).is_some();
    policy_unlock();
    ok
}

/// 解绑：持 [`POLICY_LOCK`]（L4-06 写者锁齐平）翻转 [`ACTIVE_GATE`] 回
/// [`SENTINEL_EMPTY`] 哨兵（读路径回落 [`EMPTY_SNAP`]，恢复「接口缺席」态——
/// 等价性测试的对照分支；ktest 收尾清理）。
pub fn unbind() {
    policy_lock();
    ACTIVE_GATE.publish(SENTINEL_EMPTY);
    policy_unlock();
}

/// 按世代解绑：活跃快照的 gen 等于 `gen`（且已绑）才翻回 [`SENTINEL_EMPTY`]，回
/// true；活跃的不是这一代（别的写者换过表）或本来就未绑 → 不动，回 false。给
/// 「绑—用—解」的临时写者用（boot 演示 ai_demo）：它的窗口内表被别的写者顶过
/// 之后，无条件的 [`unbind`] 等于替它清表（2026-12-04 ai_probe 探针刀）。判与写
/// 同在 [`POLICY_LOCK`] 窗内——同 [`bind_gen`] 的检查加写入原子，两核写者交错
/// 不会把「检查过的这一代」之后才换上的表清掉。调用方照 [`bind`] 的纪律在 IRQ
/// 屏蔽窗（klock 包络）里调。
pub fn unbind_if_gen(gen: u64) -> bool {
    policy_lock();
    let mine = ACTIVE_GATE.active() != SENTINEL_EMPTY && self_gen_guarded() == gen;
    if mine {
        ACTIVE_GATE.publish(SENTINEL_EMPTY);
    }
    policy_unlock();
    mine
}

// ---- 临时写者的留底与还原（2026-12-06 berry-power 策略表刀）----
//
// 「绑—用—解」的临时写者（boot 演示 ai_demo）此前绑自己的表时顶掉在位的别人的表、
// 解的时候只解不还原：生产形里 berry-power 的单发提交先于演示的绑表到，它的表每一靴
// 都这样丢（演示的 `policy: reject` 行之后在位的表是空的，berry-power 提交一次就
// park、不重发）。现在临时写者绑表之前把在位的表整份抄进 [`STASH`]，解自己的表时
// （在位的还是它那一代）把留底以新世代发布回去。留底只有一格——给同一时刻只有一个
// 临时写者的现状；第二个临时写者要来，先改成按写者分格。

/// 留底：活跃快照的整份拷贝（约 4 KiB；`static mut`——只在 [`POLICY_LOCK`] 窗内
/// 由独占写者经裸指针读写，不立引用）。
static mut STASH: Snap = Snap::empty();
/// 留底里有内容（[`bind_stashed`] 置位；还原或作废时清位）。
static STASH_VALID: AtomicBool = AtomicBool::new(false);
/// 留底那一刻是否有表在位（未绑 → false：还原时解回未绑）。
static STASH_HAD: AtomicBool = AtomicBool::new(false);

/// 留底在位的表并绑新表（临时写者的入口）：同一把 [`POLICY_LOCK`] 窗内先抄走
/// 活跃快照、再 [`bind`] 的语义发新表——两步原子，别核写者插不进「抄」与「绑」
/// 之间（插进来它的表没被留底、反被顶掉）。留底时是否有表在位由随后的
/// [`restore_stash_if_gen`] 报回，本入口不回值。调用方照 [`bind`] 的纪律在 IRQ
/// 屏蔽窗（klock 包络）里调；满覆盖同 [`bind`]：boot/ktest 单写者面，响亮。
pub fn bind_stashed(tbl: &'static [Entry]) {
    policy_lock();
    let guard = active_snap_guard();
    // SAFETY: POLICY_LOCK 独占写者写 STASH；源指针来自 active_snap_guard（静态区槽位/
    // 哨兵，'static；已发布槽内容不可变，guard 持有期间不被写者复用）。整份拷贝，不立引用。
    unsafe { core::ptr::copy_nonoverlapping(guard.as_ptr(), &raw mut STASH, 1) };
    drop(guard);
    STASH_HAD.store(ACTIVE_GATE.active() != SENTINEL_EMPTY, Ordering::Relaxed);
    STASH_VALID.store(true, Ordering::Relaxed);
    let gen = GEN_NEXT.fetch_add(1, Ordering::Relaxed);
    let published = publish(build_snap(tbl, gen));
    policy_unlock();
    published.expect("policy::bind_stashed：boot/ktest 单写者面 publish 满覆盖 = 协议违约");
}

/// 按世代还原留底（临时写者解自己的表时调）：活跃快照的 gen 等于 `gen`（且已绑）
/// 才动——留底时有表在位，就把留底以**新世代**发布回去（世代不倒灌：之后的写者
/// 照 [`bind_gen`] 的「严格大于」律提交）；留底时未绑，就翻回 [`SENTINEL_EMPTY`]
/// （同 [`unbind_if_gen`]）。回 `Some(留底时是否有表)`。
///
/// 活跃的不是这一代（窗口内被别的写者换过表）→ 不动别人的表、留底作废，回 `None`。
/// 没留过底就调（或留底已被上一次还原/作废消费掉）：按「解自己的表」处理——翻回
/// 未绑，回 `Some(false)`。判与写同在 [`POLICY_LOCK`] 窗内。调用方照 [`bind`] 的
/// 纪律在 IRQ 屏蔽窗（klock 包络）里调。
pub fn restore_stash_if_gen(gen: u64) -> Option<bool> {
    policy_lock();
    let mine = ACTIVE_GATE.active() != SENTINEL_EMPTY && self_gen_guarded() == gen;
    if !mine {
        STASH_VALID.store(false, Ordering::Relaxed); // 留底作废：在位的是别人的表
        policy_unlock();
        return None;
    }
    let valid = STASH_VALID.swap(false, Ordering::Relaxed);
    let had = STASH_HAD.load(Ordering::Relaxed);
    if valid && had {
        let new_gen = GEN_NEXT.fetch_add(1, Ordering::Relaxed);
        publish_stash(new_gen)
            .expect("policy::restore_stash_if_gen：boot/ktest 单写者面 publish 满覆盖 = 协议违约");
    } else {
        ACTIVE_GATE.publish(SENTINEL_EMPTY);
    }
    policy_unlock();
    Some(valid && had)
}

/// 接口是否在位（测试观察用）：已发布快照（含**空表**——接口在位、表空
/// 是等价性测试的主断言态）即 true，哨兵态 false。
pub fn bound() -> bool {
    ACTIVE_GATE.active() != SENTINEL_EMPTY
}

/// 决策路径挂钩：pick_next 出选后调用。查到指令 → 写 TCB 表示法字段
/// （**幂等**：`prio_effective = max(prio_base + 夹紧权重, pi_inherited)`
/// 自基线重算、EPP 直接赋值——非累积，重复 pick 不漂移）；查不到 → **零
/// 写入**，字段保持基线，与接口缺席逐位等价（ktest `POLICY ok` 断言对象）
/// ——唯一例外是 band 覆盖位：查不到即该键已不在表里，覆盖随表撤销
/// （[`revoke_band`]；位本来为零时同样零写入）。
/// IRQ 热路径零分配。快路径：哨兵/空表两次分支即返（§2「开销恒定」的
/// 空态兑现；band 位为零时多一次字节判，仍零写入）。v1.3 起顺带消费 ①放置
/// 偏置：SMP 参与门开且 placement≠0
/// 才写 `Task::placement_hint`（单核 = 零写入——空表等价纪律延伸到放置
/// 面；**只存不路由**——放置路由的真消费面在 [`crate::sched::place`] 的
/// EAS 接线（06 号终判管道②；hint 读出口 = [`placement_hint`]），TCB
/// 字段留遥测/迁移面消费）。
///
/// **shadow 对账挂最前**（每次调用都对账，active 决策逻辑零改动）：
/// [`shadow_reconcile`] 只读只计数——shadow 谱系空时一次 gen 读即返，热
/// 路径开销恒定。须在 active 早退路径**之前**：active 空表/未命中的 pick
/// 也要对账（demote 后 active 空、shadow 有表正是双轨观测的主场景）。
///
/// **权重在调度上是优先级档位，不是「微调」**：`prio_effective` 是出选扫描的
/// 第一键——先定最高一档再在档内选，所以 +1 就是严格高于 0；带权的任务让出
/// （`thread_yield`）或片尽被抢占时，出选还是选回它，其余档的任务上不了核。
/// 开机自检钉着这条语义（`POLICY：eff=32 者须独占出选`）。写策略表的一方要
/// 知道自己写的是什么：带权的任务若在用户态走「回忙就让出重试」的环，环里
/// 让不出去，全系统只剩它在转（2026-12-08 实测：berry-power 起机给自己的键
/// 加权 16，控制台通道一满整系统冻住；掐掉自加权同一靴走通——见
/// `.agents/notes/proposed/2026-12-08-baseline-rootfs-eco-freeze-pick-storm.md`）。
/// 任务的现役带 id（`class_of_task` 单源派生；unit = 0）——
/// [`apply`] 的 band 覆盖位改档前后读带臂（密度重登判据）。
#[inline]
fn task_band_id(t: &Task) -> u8 {
    match class_of_task(t) {
        TaskClass::Band(fb) => fb.band_id,
        TaskClass::Unit => 0,
    }
}

/// band 覆盖撤销（[`apply`] 的查不到臂）：未绑、空表、哨兵键、未命中——这个
/// 键已不在表里，覆盖随表撤销（整表换装后不再列出本键，走的正是这一臂）。
/// 改档判据同命中臂：before/after 经 `class_of_task` 单源派生，改档才重登
/// 密度账本。位为零（从未覆盖、或已撤销）一次字节判即返、零写入。
#[inline]
fn revoke_band(task: &mut Task, rq: Option<&Runqueue>) {
    if task.band_hint == 0 {
        return;
    }
    let before = task_band_id(task);
    task.band_hint = 0;
    let after = task_band_id(task);
    if before != after {
        if let Some(rq) = rq {
            rq.density_reclass(before, after);
        }
    }
}

pub fn apply(task: &mut Task, rq: Option<&Runqueue>) {
    shadow_reconcile(task);
    // 宪法不变量（NEW-P0-1）：RT/deadline 任务免疫 AI 策略注入（禁改权重/EPP/放置/band 覆盖）。
    if task.prio_base >= crate::class::PRIO_DEADLINE {
        return;
    }
    let guard = active_snap_guard();
    let snap: &Snap = guard.as_snap();
    let slot = if snap.count == 0 {
        None // 空表/哨兵
    } else {
        let key = task.effective_policy_key();
        // 哨兵键：内核任务不可注入（同旧表语义边界收紧，见模块注）
        if key == 0 {
            None
        } else {
            lookup_o1(snap, key)
        }
    };
    let Some(slot) = slot else {
        // 空表/哨兵键/未命中：不注入（零写入，同旧）；只撤 band 覆盖位。
        revoke_band(task, rq);
        return;
    };
    // CP-13 v3（Wave 2DC）：band 覆盖位的在环改档须重登密度账本——
    // before/after 都经 class_of_task 单源派生（band_hint 优先于 intent）。
    let before = task_band_id(task);
    // Wave 0 W0-7 实时调度护栏：AI 策略表严禁拉低或扰动 Deadline 类任务的有效优先级
    //（防止负权重击穿 PRIO_DEADLINE(1000) 翻转 is_deadline() 破坏 DL_ON_RING 与 EDF 序）。
    if !crate::class::is_deadline(task) {
        let w = slot.weight.clamp(-WEIGHT_MAX, WEIGHT_MAX);
        // 4-3b：策略权重与 PI 捐赠同合成（冻结的 boost 不被 apply 抹平）。
        task.prio_effective = (task.prio_base + w).max(task.pi_inherited);
    }
    // EPP 解码单源 = `berry_polface::epp_unpack`（两位打包律 W3-Q20 外迁）。
    if let Some(e) = epp_unpack(slot.epp_flags) {
        task.epp = e;
    }
    // v1.3 EAS-1 首刀（`调点调度-v1.3` §6 placement 第一消费者·基础设施）：
    // ①放置偏置的 TCB 落点——**只存不路由**（放置路由面已由
    // `crate::sched::place` EAS 接线消费——06 号终判管道②，读出口 =
    // [`placement_hint`]；本 TCB 字段留遥测/迁移面）。单核形态（SMP 参与门
    // 关）→ 零写入：placement 有值 = 无操作，不改变任何行为（空表等价纪律
    // 延伸到放置面）。
    // 短路序 = placement==0 先判：无放置偏置的常见态零新增原子读。
    if slot.placement != 0 && hal::smp::par_enabled() {
        task.placement_hint = slot.placement;
    }
    // CP-13 v3（Wave 2DC）：band 覆盖位——非零显式覆盖、零撤销（表换装
    // 即撤销；`class_of_task` 优先消费本位）。
    task.band_hint = slot.band;
    let after = task_band_id(task);
    if before != after {
        if let Some(rq) = rq {
            rq.density_reclass(before, after);
        }
    }
}

/// 该任务当前绑定的夹紧权重（未绑/无表/空表 → 0）。[`crate::sched::
/// refresh_effective`] 的合成分量——PI 重推刷 effective 时与 pick 侧 apply
/// 用同一份权重，两写入者公式一致才不会互相踩（4-3b）。
pub(crate) fn weight_of(task: &Task) -> i32 {
    // 宪法不变量（NEW-P0-1）：RT/deadline 任务免疫 AI 策略权重微调。
    if task.prio_base >= crate::class::PRIO_DEADLINE {
        return 0;
    }
    let guard = active_snap_guard();
    let snap: &Snap = guard.as_snap();
    if snap.count == 0 {
        return 0;
    }
    let key = task.effective_policy_key();
    if key == 0 {
        return 0;
    }
    match lookup_o1(snap, key) {
        Some(s) => s.weight.clamp(-WEIGHT_MAX, WEIGHT_MAX),
        None => 0,
    }
}

/// 某核占空比 EWMA 的**不变利用率**（频/容不变量）：占空比 × 运行尺度 / 满格，
/// 运行尺度 = 算力 × 频率尺度 / 满格（`berry_peltface::run_scale_thermal_once`
/// ——热压力只经频率尺度折一次）。满频对称核上（算力 1024、频率尺度 1024）
/// 不变量 == 原占空比；降频小核上不是——算力 400、频率尺度 512 的核，占空比
/// 326 的不变利用率只有 63。
pub fn invariant_util(cpu: usize) -> u32 {
    let cap = hal::smp::cpu_capacity(cpu as u32);
    let ff = hal::smp::cpu_freq_scale(cpu as u32);
    berry_peltface::invariant_cpu_util(
        crate::util::cpu_util(cpu),
        berry_peltface::run_scale_thermal_once(cap, ff),
    )
}

/// 全域 overutilized 的**不变利用率**形：任一核的不变利用率（[`invariant_util`]）
/// 严格大于它所在域顶容量的 80%（`berry_emface::overutil_judgment`）即真。
/// [`placement_hint`] 的门控判据——与 spawn 放置决策面的 overutil 门
/// （[`crate::sched::eas_pick_place`]，Wave 2AJ 起按不变利用率快照判）同律。
/// 占空比直判的 [`crate::util::any_overutilized`] 会把降频小核上的高占空比
/// 误报成饱和：hint 在这一道门就被清掉，`eas_place` 回 `None`，决策面那道按
/// 不变利用率判的门根本走不到。
pub fn any_overutilized_invariant() -> bool {
    (0..crate::util::UTIL_NR_CPU).any(|cpu| {
        berry_emface::overutil_judgment(invariant_util(cpu), crate::em::em_max_capacity_of_cpu(cpu))
    })
}

/// 该 key 当前绑定的放置偏置（动作空间①：`调点调度-v1.3` §6 placement
/// 第一消费者）：读活跃快照 O(1) 查表透传 [`SnapSlot::placement`]。三值词汇表：**0 = 无意见**（默认——未绑/空表/
/// 未命中/哨兵键，与接口缺席等价）、1 = 偏 little（省电簇——域顶容量
/// 最低的域）、2 = 偏 big（性能簇——域顶容量最高的域）。越域注入值
/// 原样透传——词汇执法在消费面收口（[`crate::sched::eas_pick_place`]：
/// 非 {1,2} 一律按无意见处理；hint→核映射经 `berry-emface::
/// hint_prev_cpu` 按域容量序取档，无域数据/单域对称回退 {1→0, 2→1}）。
/// 消费面已接：spawn 放置路径 [`crate::sched::place`] →
/// [`crate::sched::eas_place`]（06 号终判管道②首接——hint 经 prev 入座
/// 进 berry-em `eas_pick_cpu` 两段选核，「偏好非钉死」）。
///
/// **overutilized 门控**（§7 回退——EAS 永远是机会主义）：任一核的**不变
/// 利用率**超它所在域最高容量 80%（[`any_overutilized_invariant`]）→ 恒 0
/// （放置 hint 失效）——饱和系统里能量/放置比较失真（所有候选都「贵」），
/// 回退普通负载均衡（= 无 hint 默认行为）。Linux EAS 同名纪律：overutilized
/// 时能量感知选核整域让位。满频对称核上不变量 == 占空比，与原先的占空比
/// 直判逐位一致。
pub fn placement_hint(task_key: u64) -> u8 {
    // overutilized 回退（v1.3 §7）：任一核超容量 80% → 放置 hint 失效
    //（短路序 = 门控最前：饱和态下表查不查都无意义，热路径省一次快照读）。
    // 按不变利用率判（Wave 2AJ 同律）——见 [`any_overutilized_invariant`]。
    if any_overutilized_invariant() {
        return 0; // 无意见（= 回退到无 hint 的默认行为）
    }
    let guard = active_snap_guard();
    let snap: &Snap = guard.as_snap();
    if snap.count == 0 {
        return 0; // 未绑（哨兵）/空表：无意见
    }
    match lookup_o1(snap, task_key) {
        Some(s) => s.placement,
        None => 0, // 未命中/哨兵键（0 保留，lookup 早退）：无意见
    }
}

/// [`placement_hint`] 的**非门控**读（overutil 让位律不在此面）：
/// 同一张活跃快照的 O(1) 查表透传，去掉 any_overutilized 短路——
/// 消费面唯一 = wake 重放（`crate::sched::eas_wake_replay`，SMP-01 F4 修）。
///
/// 为什么 wake 面不吃 overutil 让位：spawn 放置是**能量判据**（饱和系统
/// 里能量比较失真 → 让位负载均衡，Linux EAS 同律）；wake 重放是**负载
/// 动机迁移**——其触发条件恰是「home 核 util>80%」（[`crate::sched::
/// eas_wake_pick`] 防乒乓第一门 = `overutil_judgment` 同尺），若沿用
/// overutil 门控则 hint 恒 0、重放结构性死火。饱和下的迁移裁决由重放
/// 自己的防乒乓双门承担（home >80% ∧ 新核 spare>25%）——Linux 平行
/// 律：overutil 时 EAS 退场，但 wake 路负载均衡/select_idle_sibling
/// 照常工作。词汇执法（非 {1,2} 按无意见）在消费面 [`crate::sched::
/// eas_wake_pick`] 收口（与 spawn 面同律）。〔审计注 2026-11-17：eas_wake_pick 实只读 cpu_util 双门阈值、不读 hint——本出口当前零消费者，接线归调度 owner 裁量〕
///
/// 读纪律同 [`placement_hint`]（经 `active_snap_guard` RAII 保护读窗）。
pub fn placement_hint_ungated(task_key: u64) -> u8 {
    let guard = active_snap_guard();
    let snap: &Snap = guard.as_snap();
    if snap.count == 0 {
        return 0; // 未绑（哨兵）/空表：无意见
    }
    match lookup_o1(snap, task_key) {
        Some(s) => s.placement,
        None => 0, // 未命中/哨兵键（0 保留，lookup 早退）：无意见
    }
}

/// 该 key 当前绑定的 band 选择位读出口（M4 骨架——ADR #42 第二段「策略
/// 注入表 band 选择位」的读侧）：读活跃快照 O(1) 查表透传 [`SnapSlot::
/// band`]。词汇：**0 = 无意见**（[`BAND_SEL_NONE`]——未绑/空表/未命中/
/// 哨兵键）、现役带 id（= intent 档编码，四带 0x01–0x04，映射单源
/// `berry_iprofile::band_id_of_intent`、词汇门 `band_enabled`；0x00 无
/// 专带、0x05 冻结不启用）。
///
/// **CP-13 v3（Wave 2DC）写路已开**：`0x83 policy_bind` op=9 BAND_COMMIT
/// 经 [`bind_band_gen`] 合并式换装（既有键只改 band、缺席键 band-only
/// 插入）；消费面 = `class.rs::class_of_task`（`Task.band_hint` 优先于
/// `intent_effective`——策略面意见高于 intent 派生）。ADR #21 带内纪律：
/// band/intent 不入 AI 动作空间——写者授权面随协议立法定（product
/// 配置/manifest 通道）。读纪律同 [`placement_hint`]（经
/// `active_snap_guard` RAII 保护读窗）。
pub fn band_of(task_key: u64) -> u8 {
    let guard = active_snap_guard();
    let snap: &Snap = guard.as_snap();
    if snap.count == 0 {
        return BAND_SEL_NONE; // 未绑（哨兵）/空表：无意见
    }
    match lookup_o1(snap, task_key) {
        Some(s) => s.band,
        None => BAND_SEL_NONE, // 未命中/哨兵键：无意见
    }
}

// ---- Shadow 谱系：双轨道决策计算（COMMIT + PROMOTE/DEMOTE）----
//
// 双轨道隔离的**结构性**保证（约束①：快路径零改动）：[`ACTIVE`] 的值域只有
// 0..=2/哨兵——经 [`active_snap_guard`] 永远只达 [`SNAPS`]/[`EMPTY_SNAP`]，shadow
// 槽对快路径**不可达**（非口头约定，是地址空间上无别名）。shadow 侧写纪律
// 同 [`SNAPS`]（约束② + S22 16 核根治）：只写**非活跃且无 hazard**槽再翻转发布——
// 经 [`SHD_ACTIVE`]（初始 [`SENTINEL_EMPTY`] = 空态快路径哨兵，零 hazard 占位）+
// 64B 对齐 [`SHD_HAZARD`] + RAII [`ShadowSnapGuard`]（保存/恢复 `prev_hazard`，
// 嵌套/IRQ 抢占安全，出窗即释放，停泊核永不滞留槽号）；写者 [`pick_shadow_slot`]
// 扫描避让 `SHD_ACTIVE` ∪ `SHD_HAZARD[0..HAZARD_CPUS]`，三槽并发满占时优雅返回
// `None` → [`bind_gen_shadow`] 返回 `false`（-EAGAIN）永不 panic；写者互斥由
// [`POLICY_LOCK`] 串行化（`bind_gen_shadow`/`promote` 全程持锁）。
//
// **divergence 对账**（计数器/判定见文件尾「Shadow divergence 对账」节）：
// [`apply`] 每调一次，shadow 谱系非空即对同一 key 双表各算一份决策、只读
// 对比**只计数**（shadow 差异永不应用——只算不用原则的观测面延伸）；轨道
// 切换（promote/demote）自动清零，对账期与轨道绑定。

/// shadow 三槽轮转区：写者经 [`SHD_GATE`] 选**非活跃且无 hazard**槽写入 →
/// [`RefCountHazardGate::publish`] 发布。`static mut` 纪律同 [`SNAPS`]
/// （`&raw mut` 取裸指针，不立引用——E0596）。
static mut SHD: [Snap; 3] = [const { Snap::empty() }; 3];
/// shadow 侧三槽 RCU 引用计数槽门（单源 `berry_polface::RefCountHazardGate`）：
/// 初始为 [`SENTINEL_EMPTY`]（3 = 未绑定 / 空 shadow 快路径哨兵），使 [`shadow_reconcile`]
/// 与 [`shadow_snap_guard`] 一次 Acquire 读即早退、零引用占位；内含 64B 对齐的 16 核每槽
/// 原子引用计数表，支持嵌套读与 IRQ 抢占，满占优雅返回 `None` 永不 panic。
static SHD_GATE: RefCountHazardGate<3, HAZARD_CPUS> = RefCountHazardGate::new(SENTINEL_EMPTY);

/// shadow 侧 RAII 快照读保护器（#62 Wave 1 单源 `SHD_GATE` + 嵌套/IRQ 抢占完全安全）：
/// 屏蔽 IRQ 并经 [`SHD_GATE`] 递增引用计数 + `SeqCst` 复检，析构经
/// [`RefCountHazardGate::reader_exit`] 递减并恢复 IRQ。
struct ShadowSnapGuard {
    cpu: usize,
    slot: u8,
    irq_flags: u64,
    snap: *const Snap,
}

impl ShadowSnapGuard {
    #[inline]
    fn as_snap(&self) -> &Snap {
        // SAFETY: `self.snap` 指向静态区 `SHD[0..3]`（'static 存储期）；`SHD_GATE` 持有
        // `(cpu, slot)` 引用计数 ≥ 1 经 SeqCst + active 复检保护直至 `Drop`，且已发布槽内容不可变。
        unsafe { &*self.snap }
    }

    #[inline]
    fn as_ptr(&self) -> *const Snap {
        self.snap
    }
}

impl Drop for ShadowSnapGuard {
    #[inline]
    fn drop(&mut self) {
        SHD_GATE.reader_exit(self.cpu, self.slot);
        hal::irq_restore(self.irq_flags);
    }
}

/// 取带 RAII 保护的 shadow 快照守卫：空 shadow 态零占位早退；非空时屏蔽 IRQ 并经
/// [`SHD_GATE`] 递增每核每槽引用计数 + `SeqCst` 复检活跃槽。
fn shadow_snap_guard() -> Option<ShadowSnapGuard> {
    if SHD_GATE.active() >= 3 {
        return None;
    }
    let irq_flags = hal::irq_save();
    hal::disable_irq();
    let cpu = hal::smp::cpu_id().min(HAZARD_CPUS - 1);
    let slot = match SHD_GATE.reader_enter(cpu) {
        Some(s) => s,
        None => {
            hal::irq_restore(irq_flags);
            return None;
        }
    };
    // SAFETY: `static mut` 取 `&raw const` 裸指针（不立引用）；槽内容发布后不可变，
    // 读窗由 `SHD_GATE` 引用计数 ≥ 1 保护直至 `Drop`。
    let snap = unsafe {
        match slot {
            0 => &raw const SHD[0],
            1 => &raw const SHD[1],
            2 => &raw const SHD[2],
            _ => &raw const EMPTY_SNAP,
        }
    };
    Some(ShadowSnapGuard {
        cpu,
        slot,
        irq_flags,
        snap,
    })
}

/// shadow 侧 gen 观察（双轨道遥测/对账）：从未绑定（`SHD_GATE.active() == SENTINEL_EMPTY`）
/// → 0（零 hazard 占位），已绑 → 最后一次 [`bind_gen_shadow`] 受理的 gen（RAII 守卫出窗清位）。
pub fn shadow_gen() -> u64 {
    match shadow_snap_guard() {
        Some(guard) => guard.as_snap().gen,
        None => 0,
    }
}

/// 绑 shadow 表（COMMIT + SHADOW flag 语义——双轨道写侧）：校验 +
/// [`build_snap`]（gen 须**严格大于** shadow 侧当前 gen——陈旧拒收同
/// [`bind_gen`] 语义，但比照对象换 **shadow 谱系**，与 active 侧 gen 无关）
/// → [`SHD_GATE`] 避让选非活跃且无引用槽写入 → [`RefCountHazardGate::publish`] 发布。
/// **ACTIVE 不动**：shadow 只算不用，决策路径（apply/weight_of）零感知（约束①）。
///
/// 返回：true = shadow 表已换；false = 陈旧拒收或三槽全被并发读窗占用（优雅退回
/// `-EAGAIN`，绝不在 3..16 核下 panic）。写者入口（③）：shadow gen 检查 + 选槽 +
/// 写槽 + 翻转同在 [`POLICY_LOCK`] 窗内——检查与发布原子，与他核 promote 读 shadow 槽互斥。
pub fn bind_gen_shadow(tbl: &[Entry], gen: u64) -> bool {
    policy_lock(); // shadow gen 检查 + 选槽 + 写槽 + 翻转的复合临界区（③）
    if gen <= shadow_gen() {
        policy_unlock(); // 错误路径同解锁（early return 不泄漏锁）
        return false; // 陈旧拒收：shadow 世代必须严格递增（同 bind_gen 语义）
    }
    // 避让扫描（② + #62 Wave 1 单源 `SHD_GATE`）：先检查是否存在空闲槽，三槽并发满占时
    // 优雅退回 false（-EAGAIN），绝不 panic，且不污染拒收统计计数器。
    let next = match SHD_GATE.try_pick_write() {
        Some(slot) => slot,
        None => {
            policy_unlock();
            return false;
        }
    };
    let snap = build_snap(tbl, gen);
    // SAFETY: POLICY_LOCK 独占写者（③）写**非活跃且无 hazard** shadow 槽——
    // `SHD_GATE.try_pick_write()` 已发写侧 SeqCst 屏障并让过活跃槽与全部在窗读者，
    // 写窗内无别名引用；static 存储期 = 整个程序运行期，`next < 3` 经门上界保证不越界。
    unsafe {
        core::ptr::write(&raw mut SHD[next as usize], snap);
    }
    // 发布序（三件套①+②，单源 `SHD_GATE.publish`）：槽写在前、fence(Release) 定序、
    // Release 翻转在后——读者见新槽号必见新槽内容。
    SHD_GATE.publish(next);
    policy_unlock();
    true
}

/// shadow → enforced 原子转正（PROMOTE）：读当前 shadow 活槽 → **一次 ~4KiB
/// 受控拷贝**（`Snap` 按值 4112B，源/目的地均在写者手里的静态区——无逃逸、
/// 无分配、非共享数据竞争面）→ [`publish`] 单条 Release store 原子可见
/// （约束③：机制面完全复用三槽轮转 publish，不新开同步原语）。gen 取
/// shadow 侧的 gen：转正后 active 谱系 gen = shadow gen——此后 active 侧
/// [`bind_gen`] 的陈旧拒收比照该值。
///
/// 返回：`Ok(true)` = 已转正（ACTIVE 指向新表，立即参与决策）；`Ok(false)` =
/// shadow 表为空（未绑定或 gen == 0）——无表可转正，ACTIVE 不动；
/// `Err(PublishFull)` = [`publish`] 满覆盖未转正（ACTIVE 不动，稍后重试即成）。
/// 转正即**轨道切换**：对账计数自动清零（[`divergence_reset`]——shadow 表已成 active，
/// 此后偏差开新对账期从零计；`Ok(false)`/`Err` 支不切换不清零）。
///
/// 写者入口（③）：shadow 读 + 4KiB 拷贝 + publish 同在 [`POLICY_LOCK`]
/// 窗内——与 [`bind_gen_shadow`] 的 shadow 换表互斥，拷贝源不被中途覆写。
pub fn promote() -> Result<bool, PublishFull> {
    policy_lock(); // shadow 读 + 拷贝 + publish 的复合临界区（③）
    let src_guard = match shadow_snap_guard() {
        Some(g) => g,
        None => {
            policy_unlock(); // 错误路径同解锁（false 支不切轨道不清零）
            return Ok(false); // shadow 空（从未绑定）：无表可转正
        }
    };
    if src_guard.as_snap().gen == 0 {
        drop(src_guard);
        policy_unlock();
        return Ok(false); // shadow 空：无表可转正
    }
    // SAFETY: `src_guard` 持有 `SHD_HAZARD[cpu]` 且 `POLICY_LOCK` 互斥写者；
    // `ptr::read` 按值拷出（4112B 受控拷贝），随后立即析构 `src_guard` 释放 shadow
    // hazard，源槽内容保留在 shadow 谱系（demote 后可再次 promote 复转正）。
    let copy = unsafe { core::ptr::read(src_guard.as_ptr()) };
    drop(src_guard);
    let published = publish(copy);
    match published {
        Some(_) => {
            divergence_reset(); // 轨道切换 = 新对账期（仅成功支）
            policy_unlock();
            Ok(true)
        }
        None => {
            policy_unlock(); // 满覆盖支：ACTIVE 不动、不切轨道不清零
            Err(PublishFull)
        }
    }
}

/// enforced → shadow 降级（DEMOTE）：经 [`ACTIVE_GATE`] 单条 Release store 打回
/// [`SENTINEL_EMPTY`]——读路径立即回落 [`EMPTY_SNAP`]，等价 [`unbind`] 的
/// 「接口缺席」态（apply/weight_of 空表两次分支即返、零写入——约束④：active
/// 立即回空表语义）。**shadow 表保留**（SHD/SHD_WHERE 不动）：双轨道计算
/// 可继续，随时 [`promote`] 复转正。降级即**轨道切换**：对账计数自动清零
/// （[`divergence_reset`]）——此后 active 空 vs shadow 有表，每次命中都是
/// divergence，降级态偏差从零观测。写者入口（③）：ACTIVE 打回 + 对账清零
/// 同在 [`POLICY_LOCK`] 窗内——轨道切换不与他核写者交错。
pub fn demote() {
    policy_lock();
    demote_locked();
    policy_unlock();
}

/// 持 [`POLICY_LOCK`] 窗内的降级核心（[`demote`] 与 [`watchdog_poll`] 同源）。
fn demote_locked() {
    ACTIVE_GATE.publish(SENTINEL_EMPTY);
    divergence_reset(); // 轨道切换 = 新对账期
}

// ---- Shadow divergence 对账：shadow「会做什么」vs active「做了什么」----
//
// 语义：[`apply`] 每次调用时，shadow 谱系非空（gen > 0）即对**同一 task
// key** 双表各算一份消费点决策（夹紧权重 + EPP 覆盖位；未命中/空表/key 0 =
// 「无意见」），决策不同（weight **或** EPP 差异）只**计数**不应用——shadow
// 侧零 TCB 写、零表写（纯读 + 原子计数），active 决策与写入逻辑零改动。
// 计数是**对账期**口径：轨道切换（promote/demote）自动清零，新旧表的偏差
// 不混账；divergence_count / shadow_eval_count = 当前对账期的 divergence 率。

/// 对账期内 shadow/active 决策不一致次数（weight 或 EPP 差异）。
/// **per-CPU 分账（SMPD-4 + 16 核扩展）**：写方限本核（cpu_id 索引）零跨核争用；
/// 读时合并（各核只增不减直和无损）。64B 对齐防伪共享（HDR CpuHdr 同款纪律）。
const RECON_CPUS: usize = HAZARD_CPUS;

#[repr(C, align(64))]
struct CountSlot(AtomicU64);
const _: () = assert!(core::mem::align_of::<CountSlot>() == 64);
const _: () = assert!(core::mem::size_of::<CountSlot>() == 64);
static DIVERGENCE_PER_CPU: [CountSlot; RECON_CPUS] =
    [const { CountSlot(AtomicU64::new(0)) }; RECON_CPUS];
/// 对账期内 shadow 决策评估次数（shadow 谱系非空时的 apply 调用数）——
/// divergence 率的分母。
static EVAL_PER_CPU: [CountSlot; RECON_CPUS] =
    [const { CountSlot(AtomicU64::new(0)) }; RECON_CPUS];

// —— 拒收入账（P1-a + L4-08：全 64 位无回绕 AtomicU64）——
// 注入受理面的四类静默处置从此有账：拒收/截尾/窗满/夹取各一计。写点在
// bind/unbind（boot/ktest 期 SVC 屏蔽、单写者），Relaxed 纯统计同
// divergence 对账形态——决策路径（apply/weight_of）零新增写面。
/// key==0 哨兵键丢弃数（proc_tag=0 的内核任务不可注入——语义性丢弃）。
static REJECT_KEY0: AtomicU64 = AtomicU64::new(0);
/// build 期 TBL_MAX 截尾丢弃的条目数（表超载——注入方一次给太多）。
static REJECT_OVERFLOW: AtomicU64 = AtomicU64::new(0);
/// 探测窗满拒收数（散列聚簇到 PROBE_MAX 仍无空槽——O(1) 上界的代价面）。
static REJECT_PROBE_FULL: AtomicU64 = AtomicU64::new(0);
/// weight 被包络夹取数（注入越 ±WEIGHT_MAX 被夹——护栏生效频率的量化）。
static CLAMP_WEIGHT: AtomicU64 = AtomicU64::new(0);

/// 拒收/夹取面快照（遥测/ktest 消费；v3 接环前的读出口）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RejectStats {
    pub key0: u64,
    pub overflow: u64,
    pub probe_full: u64,
    pub clamped: u64,
}

/// 读拒收入账四计数（Relaxed 快照——纯统计，无重置面；对账期语义归
/// divergence 族，本账自 bind 以来单调累计）。
pub fn reject_stats() -> RejectStats {
    RejectStats {
        key0: REJECT_KEY0.load(Ordering::Relaxed),
        overflow: REJECT_OVERFLOW.load(Ordering::Relaxed),
        probe_full: REJECT_PROBE_FULL.load(Ordering::Relaxed),
        clamped: CLAMP_WEIGHT.load(Ordering::Relaxed),
    }
}

/// L4-08 显式 64 位拒收总量读口（`key0 + overflow + probe_full`，饱和加无回绕）。
pub fn reject_total_u64() -> u64 {
    REJECT_KEY0
        .load(Ordering::Relaxed)
        .saturating_add(REJECT_OVERFLOW.load(Ordering::Relaxed))
        .saturating_add(REJECT_PROBE_FULL.load(Ordering::Relaxed))
}

/// 单次对账（apply 每调一次、shadow 谱系非空时生效）：同 key 双表决策对比
/// + 计数。**只读不写**——不写 TCB（差异不应用）、不写表（shadow 侧纯
/// 观察）。谱系空时一次 gen 读即返：apply 热路径开销恒定（空 shadow 的
/// 快路径零感知——约束①在对账侧的兑现）。
fn shadow_reconcile(task: &Task) {
    // 宪法不变量（NEW-P0-1）：RT/deadline 任务免疫策略注入，不参与 shadow 对账
    //（避免对永不生效的 DL 任务产生虚假 divergence 计数）。
    if task.prio_base >= crate::class::PRIO_DEADLINE {
        return;
    }
    // 快路径：shadow 尚未绑定（SHD_GATE.active() == SENTINEL_EMPTY）时在触碰引用计数
    // 之前即返回，零占位、零 SeqCst 屏障开销。
    if SHD_GATE.active() == SENTINEL_EMPTY {
        return;
    }
    let shd_guard = match shadow_snap_guard() {
        Some(g) => g,
        None => return,
    };
    let shd: &Snap = shd_guard.as_snap();
    if shd.gen == 0 {
        return; // shadow 谱系空：一次 gen 读 + 分支即返（守卫析构自动释放 hazard）
    }
    let guard = active_snap_guard();
    let act: &Snap = guard.as_snap();
    // key 0（内核任务）：lookup_o1 早退返 None → 双方同为「无意见」，计入
    // eval 不可能 divergence——与注入侧「0 键丢弃」同一语义边界。
    let key = task.effective_policy_key();
    let a = lookup_o1(act, key);
    let s = lookup_o1(shd, key);
    // 消费点语义的决策：命中取夹紧权重（同 apply/weight_of 的第三道夹紧），
    // 未命中/空表 = 0。
    let aw = a.map_or(0, |sl| sl.weight.clamp(-WEIGHT_MAX, WEIGHT_MAX));
    let sw = s.map_or(0, |sl| sl.weight.clamp(-WEIGHT_MAX, WEIGHT_MAX));
    // EPP 决策 = epp_flags 整字节（bit0 有无覆盖 + bit1 取值两位打包）——
    // None↔Some、Efficiency↔Perf 的差异都落在字节差异上。
    let ae = a.map_or(0, |sl| sl.epp_flags);
    let se = s.map_or(0, |sl| sl.epp_flags);
    drop(guard);
    drop(shd_guard);
    let cpu = hal::smp::cpu_id().min(RECON_CPUS - 1);
    if aw != sw || ae != se {
        DIVERGENCE_PER_CPU[cpu].0.fetch_add(1, Ordering::Relaxed);
    }
    EVAL_PER_CPU[cpu].0.fetch_add(1, Ordering::Relaxed);
}

/// 对账期内决策不一致次数（shadow 会做的 ≠ active 做了的：weight 或 EPP
/// 差异）。遥测口径：`divergence_count() / shadow_eval_count()` = 当前
/// 对账期的 divergence 率。
pub fn divergence_count() -> u64 {
    let mut sum = 0u64;
    for slot in &DIVERGENCE_PER_CPU {
        sum = sum.saturating_add(slot.0.load(Ordering::Relaxed));
    }
    sum
}

/// 对账期内 shadow 决策评估次数（divergence 率的分母）。
pub fn shadow_eval_count() -> u64 {
    let mut sum = 0u64;
    for slot in &EVAL_PER_CPU {
        sum = sum.saturating_add(slot.0.load(Ordering::Relaxed));
    }
    sum
}

/// L4-08 显式 64 位 shadow 对账评估计数读口（无 32 位回绕，等价 [`shadow_eval_count`]）。
pub fn shadow_reconcile_count_u64() -> u64 {
    shadow_eval_count()
}

/// L4-08 显式 64 位 shadow 分歧计数读口（无 32 位回绕，等价 [`divergence_count`]）。
pub fn shadow_divergence_count_u64() -> u64 {
    divergence_count()
}

/// 清零对账计数（两个计数器同清——新对账期从零起算）。[`promote`]/
/// [`demote`] 轨道切换时自动调用；测试观察亦可用。
pub fn divergence_reset() {
    for i in 0..RECON_CPUS {
        DIVERGENCE_PER_CPU[i].0.store(0, Ordering::Relaxed);
        EVAL_PER_CPU[i].0.store(0, Ordering::Relaxed);
    }
}

// ---- 表龄看门狗自动降级（Scheduler v2.1：AI 策略服务失联保护）----
//
// 默认 `POLICY_WATCHDOG_CYCLES == 0`（关闭），保证既有 ktest 零行为漂移；
// 启用后若超过 `timeout_cycles` 未收到 [`heartbeat`]，[`watchdog_poll`] 自动
// 触发降级（与 [`demote`] 同源）回退到保守基线，并递增 [`WATCHDOG_TRIPS`]。

/// 最近一次策略服务心跳时间戳（CNTVCT 周期口径）。
static POLICY_HEARTBEAT_VCT: AtomicU64 = AtomicU64::new(0);
/// 策略表龄看门狗超时周期数（CNTVCT 周期；0 = 关闭，默认关闭）。
static POLICY_WATCHDOG_CYCLES: AtomicU64 = AtomicU64::new(0);
/// 看门狗触发自动降级累计次数（64 位单调计数）。
static WATCHDOG_TRIPS: AtomicU64 = AtomicU64::new(0);

/// 设置策略表龄看门狗超时周期并刷新心跳锚点。
/// `timeout_cycles == 0` 关闭看门狗；非 0 时先写心跳再开启阈值（Release 定序），
/// 防止并发核读到旧心跳误触发自动降级。
pub fn set_watchdog_cycles(timeout_cycles: u64, now_vct: u64) {
    POLICY_HEARTBEAT_VCT.store(now_vct, Ordering::Release);
    POLICY_WATCHDOG_CYCLES.store(timeout_cycles, Ordering::Release);
}

/// 刷新策略服务心跳时间戳（CNTVCT 周期口径）。
pub fn heartbeat(now_vct: u64) {
    POLICY_HEARTBEAT_VCT.store(now_vct, Ordering::Release);
}

/// 读取表龄看门狗自动降级累计次数（64 位无回绕）。
pub fn watchdog_trips() -> u64 {
    WATCHDOG_TRIPS.load(Ordering::Relaxed)
}

/// 轮询策略表龄看门狗：
/// - 快路径：1 次 Relaxed 载入 `POLICY_WATCHDOG_CYCLES == 0` 即返 `false`（关闭态零开销）；
/// - 启用且有活跃策略表、且 `now_vct.saturating_sub(last_hb) > timeout` 时，
///   经非阻塞 [`try_policy_lock`] 尝试取锁（IRQ 安全：锁忙立即返回 `false` 延至下一
///   tick，根绝同核 IRQ 抢占写者导致的自死锁）；取锁后复检并执行降级（等价 [`demote`]）
///   回退保守基线、递增 [`WATCHDOG_TRIPS`] 并返回 `true`；否则返回 `false`。
pub fn watchdog_poll(now_vct: u64) -> bool {
    let timeout = POLICY_WATCHDOG_CYCLES.load(Ordering::Relaxed);
    if timeout == 0 {
        return false;
    }
    if ACTIVE_GATE.active() == SENTINEL_EMPTY {
        return false;
    }
    fence(Ordering::Acquire);
    let last_hb = POLICY_HEARTBEAT_VCT.load(Ordering::Acquire);
    if now_vct.saturating_sub(last_hb) <= timeout {
        return false;
    }
    if !try_policy_lock() {
        return false;
    }
    let armed_timeout = POLICY_WATCHDOG_CYCLES.load(Ordering::Acquire);
    let hb = POLICY_HEARTBEAT_VCT.load(Ordering::Acquire);
    let tripped = armed_timeout != 0
        && ACTIVE_GATE.active() != SENTINEL_EMPTY
        && now_vct.saturating_sub(hb) > armed_timeout;
    if tripped {
        demote_locked();
        WATCHDOG_TRIPS.fetch_add(1, Ordering::Relaxed);
    }
    policy_unlock();
    tripped
}
