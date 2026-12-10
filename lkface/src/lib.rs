//! berry-lkface——lockdep 检查面纯函数（W3-Q36 host 钉板）。
//!
//! 单源面 = G3-3 锁序检测器（`arch/aarch64/src/lockdep.rs`）的**纯判定律**：
//! - 七类全序 rank 表（S-3 §9.7 立法：SQ > 队列 > REAPQ > 表 > 分配器 >
//!   ASID > 打印，KL 最内/末取；RQ0/RQ1 分立类号同 rank）；
//! - [`check_acquire`] 三检判序（重入 → 先验序 → RQ 升序专项）；
//! - [`check_release`] 两臂（地板下放锁 underflow / 栈顶非本类 unpair）；
//! - [`check_irq_exit`] 配平判（深度恰归地板）。
//!
//! 消费侧：`berry-hal-aarch64::lockdep` re-export（类号/rank/检查面单源）；
//! 物理臂（链槽寻址/记账/violation 停机/selftest）留 HAL 壳——本 crate 零
//! unsafe、零原子、零裸指针：检查入参全是值拷贝（chain 以 `&[u8]` 切片视图
//! 传入，宿主侧直接造数组钉板）。
//!
//! 判序合同（与 HAL 侧逐字等价——`check_acquire` 检查域 = `chain[floor..depth]`，
//! 前置 F5 类号域校验先于环扫，链深帽先行）：
//!
//! ```text
//! check_acquire(chain, depth, floor, class):
//!   ① depth ≥ DEPTH_MAX          → Violation::ChainOverflow
//!   ② class == 0 ∨ class > MAX   → Violation::UnknownClass   （F5 前置）
//!   ③ ∀i ∈ [floor, depth):
//!        held == class           → Violation::Reentry          （同类二取）
//!        rank(held) > rank(class)→ Violation::Order            （先验序）
//!        class==RQ0 ∧ held==RQ1 → Violation::RqDescend       （升序专项）
//!   ④ 全过                        → Ok
//! ```
#![cfg_attr(not(test), no_std)]

/// SLEEPQ 锁类（最外层 rank 1）。
pub const CLASS_SQ: u8 = 1;
/// CPU0 就绪队列锁类（与 RQ1 同 rank=2——分立类号先例）。
pub const CLASS_RQ0: u8 = 2;
/// CPU1 就绪队列锁类。
pub const CLASS_RQ1: u8 = 3;
/// REAPQ 锁类（rank 3）。
pub const CLASS_REAPQ: u8 = 4;
/// 表类（KL——KERN_LOCK，类内末取；rank 4）。
pub const CLASS_TABLE: u8 = 5;
/// 分配器锁类（`kernel/src/mm.rs` 的 `ALLOC_LOCK`——堆与帧分配器的取放点经
/// `alloc_lock` 集中取放；rank 5）。
pub const CLASS_ALLOC: u8 = 6;
/// ASID 锁类（rank 6）。
pub const CLASS_ASID: u8 = 7;
/// 打印锁类（最内层 rank 7——「持 PRINT_LOCK 者禁取任何锁」由 rank 检执法）。
pub const CLASS_PRINT: u8 = 8;
/// PT 页表锁类（与 TABLE 同 rank=4 的分立类号；类号是标签非 rank）。
pub const CLASS_PT: u8 = 9;
/// 类号域上界（1..=CLASS_MAX 在册；F5 前置校验用）。
pub const CLASS_MAX: u8 = CLASS_PT;
/// 链深帽（g3-3c 抬 8→12：PT/ASID 入检测域 + 未来类扩展裕量）。
pub const DEPTH_MAX: usize = 12;

/// 类号 → 立法 rank（1 最外 … 7 最内；S-3 §9.7 七类全序）。
///
/// RQ0/RQ1 同 rank=2（跨取合法，升降序由 [`check_acquire`] 专项检）；
/// TABLE/PT 同 rank=4（层内无序，双向跨取合法）。未知类号 = 腐写兜底
/// （入检侧 F5 已拦，检查面值域恒合法——本臂对合法流不可达）。
#[inline]
pub const fn rank(class: u8) -> u8 {
    match class {
        CLASS_SQ => 1,
        CLASS_RQ0 | CLASS_RQ1 => 2,
        CLASS_REAPQ => 3,
        CLASS_TABLE | CLASS_PT => 4,
        CLASS_ALLOC => 5,
        CLASS_ASID => 6,
        CLASS_PRINT => 7,
        _ => 7,
    }
}

/// 违约定名（与 HAL violation 报告的 kind 字节串一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Violation {
    /// 链深帽越界（`b"chain-overflow"`）。
    ChainOverflow,
    /// 类号域外（`b"unknown-class"`——F5 前置）。
    UnknownClass,
    /// 地板上同类二取（`b"reentry"`——非重入 TTAS 同实例自死锁形）。
    Reentry,
    /// 先验序违约（`b"order"`——已持类 rank > 新类 rank）。
    Order,
    /// RQ 降序（`b"rq-descend"`——持 RQ1 再取 RQ0）。
    RqDescend,
    /// 地板下放锁（`b"release-underflow"`——越流放锁/配平早已破）。
    ReleaseUnderflow,
    /// 栈顶非本类（`b"release-unpair"`——放错对/序错）。
    ReleaseUnpair,
    /// IRQ 出口不配平（`b"irq-unbalanced"`——handler 留残跨流泄漏）。
    IrqUnbalanced,
}

impl Violation {
    /// HAL violation 报告的 kind 字节串（定名单源——报告面与检查面同词）。
    #[inline]
    pub const fn as_bytes(self) -> &'static [u8] {
        match self {
            Violation::ChainOverflow => b"chain-overflow",
            Violation::UnknownClass => b"unknown-class",
            Violation::Reentry => b"reentry",
            Violation::Order => b"order",
            Violation::RqDescend => b"rq-descend",
            Violation::ReleaseUnderflow => b"release-underflow",
            Violation::ReleaseUnpair => b"release-unpair",
            Violation::IrqUnbalanced => b"irq-unbalanced",
        }
    }
}

/// 取锁检查面（纯检查——HAL `acquire` 与 selftest 阳性对照共用）：
/// 返回违约定名（`Some`）或通过（`None`）。检查域 = `chain[floor..depth]`
/// （地板上 = 本流词条——IRQ 跨流分层，被断流词条不参与序检）。
///
/// 判序（逐字对齐 HAL）：链深帽 → F5 类号域前置 → 环扫三检（重入 →
/// 先验序 → RQ 升序专项，逐词条短路）。
pub fn check_acquire(chain: &[u8], depth: u8, floor: u8, class: u8) -> Option<Violation> {
    if depth as usize >= DEPTH_MAX {
        return Some(Violation::ChainOverflow);
    }
    // 前置校验（F5）：类号域外 = fail loud——防未来加类漏登 rank 表被静默
    // 错分（原兜底静默映射 rank 7=PRINT，错分方向不可预测）。
    if class == 0 || class > CLASS_MAX {
        return Some(Violation::UnknownClass);
    }
    for i in floor..depth {
        let held = chain[i as usize];
        // ① 重入：地板上同类二取 = 非重入 TTAS 同实例自死锁形（RQ0/RQ1
        //    分立类号故同类必同锁）。
        if held == class {
            return Some(Violation::Reentry);
        }
        // ② 先验序：地板上已持类 rank 须 ≤ 新类 rank（七类全序执法）。
        if rank(held) > rank(class) {
            return Some(Violation::Order);
        }
        // ③ RQ 升序专项：「双核升序」立法（持 RQ1 再取 RQ0 = 降序；偷取
        //    特则「只持远端」不构成双持——S-3 §9.7，无误报面）。
        if class == CLASS_RQ0 && held == CLASS_RQ1 {
            return Some(Violation::RqDescend);
        }
    }
    None
}

/// 放锁检查面（纯检查——HAL `release` 与 selftest 阳性对照共用，F4）：
/// 两臂：地板下放锁（underflow——越流放锁/配平早已破）+ 栈顶非本类
/// （unpair——放错对/序错）。
pub fn check_release(chain: &[u8], depth: u8, floor: u8, class: u8) -> Option<Violation> {
    if depth == floor {
        return Some(Violation::ReleaseUnderflow);
    }
    if chain[depth as usize - 1] != class {
        return Some(Violation::ReleaseUnpair);
    }
    None
}

/// IRQ 出口配平检查面（纯检查——HAL `irq_floor_lower` 与 selftest 阳性
/// 对照共用，F4）：深度须恰归地板（handler 配平执法——留残 = 有锁未放
/// 跨流泄漏）。
pub fn check_irq_exit(depth: u8, floor: u8) -> Option<Violation> {
    if depth != floor {
        Some(Violation::IrqUnbalanced)
    } else {
        None
    }
}

// ============================================================================
// #62 Lock-Model Wave 1
// 1. Compile-Time Lock Rank Marker Traits (LockRank & CanAcquireAfter)
// 2. Generalized N-Core (up to 64 CPUs) Lockdep Checker (LockClassV2)
// 3. Split held_locks Pure Model (HeldLockMask + TaskInhibitWord)
// 4. N-Core Bitmap TLB Shootdown Protocol State Machine (TlbShootdownState)
// ============================================================================

use core::sync::atomic::{fence, AtomicBool, AtomicU32, AtomicU8, Ordering};

// ---- 1. Compile-Time Lock Rank Marker Traits ----

/// Compile-time lock rank marker trait encoding BerryOS's 7-tier lock order.
///
/// Tier hierarchy (outer -> inner):
/// `SQ (1) < RQ (2) < REAPQ (3) < TABLE | PT (4) < ALLOC (5) < ASID (6) < PRINT (7)`.
pub trait LockRank {
    /// Numeric lock tier rank (`1` = outermost, `7` = innermost).
    const RANK: u8;
    /// Legacy v1 lockdep class identifier (`CLASS_*`).
    const CLASS_ID: u8;
    /// Human-readable lock tier name for diagnostics.
    const NAME: &'static str;
}

/// Rank 1 (outermost): SLEEPQ lock marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RankSq;

/// Rank 2: Runqueue lock marker (per-CPU RQ tier).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RankRq;

/// Rank 3: REAPQ lock marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RankReapq;

/// Rank 4: TABLE (`KERN_LOCK`) lock marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RankTable;

/// Rank 4: Page-table (`PT`) lock marker (same tier as `RankTable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RankPt;

/// Rank 5: Allocator (`ALLOC_LOCK`) lock marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RankAlloc;

/// Rank 6: ASID allocator lock marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RankAsid;

/// Rank 7 (innermost): Console print lock marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RankPrint;

impl LockRank for RankSq {
    const RANK: u8 = 1;
    const CLASS_ID: u8 = CLASS_SQ;
    const NAME: &'static str = "SQ";
}

impl LockRank for RankRq {
    const RANK: u8 = 2;
    const CLASS_ID: u8 = CLASS_RQ0;
    const NAME: &'static str = "RQ";
}

impl LockRank for RankReapq {
    const RANK: u8 = 3;
    const CLASS_ID: u8 = CLASS_REAPQ;
    const NAME: &'static str = "REAPQ";
}

impl LockRank for RankTable {
    const RANK: u8 = 4;
    const CLASS_ID: u8 = CLASS_TABLE;
    const NAME: &'static str = "TABLE";
}

impl LockRank for RankPt {
    const RANK: u8 = 4;
    const CLASS_ID: u8 = CLASS_PT;
    const NAME: &'static str = "PT";
}

impl LockRank for RankAlloc {
    const RANK: u8 = 5;
    const CLASS_ID: u8 = CLASS_ALLOC;
    const NAME: &'static str = "ALLOC";
}

impl LockRank for RankAsid {
    const RANK: u8 = 6;
    const CLASS_ID: u8 = CLASS_ASID;
    const NAME: &'static str = "ASID";
}

impl LockRank for RankPrint {
    const RANK: u8 = 7;
    const CLASS_ID: u8 = CLASS_PRINT;
    const NAME: &'static str = "PRINT";
}

/// Compile-time proof that lock rank `Self` may be acquired while holding `Outer`.
///
/// Implemented ONLY for legal `(Outer, Inner)` pairs under BerryOS's 7-tier
/// lock order (`SQ < RQ < REAPQ < TABLE|PT < ALLOC < ASID < PRINT`), plus
/// same-tier cross-acquisition `TABLE <-> PT`. Same-class reentry and
/// `PRINT -> *` are intentionally unimplemented so violations fail to compile.
pub trait CanAcquireAfter<Outer: LockRank> {}

macro_rules! impl_can_acquire_after {
    ($outer:ty => $($inner:ty),+ $(,)?) => {
        $(
            impl CanAcquireAfter<$outer> for $inner {}
        )+
    };
}

// Outer = RankSq (rank 1) -> ranks 2..=7
impl_can_acquire_after!(RankSq => RankRq, RankReapq, RankTable, RankPt, RankAlloc, RankAsid, RankPrint);
// Outer = RankRq (rank 2) -> ranks 3..=7 (cross-RQ ascending order is enforced by CPU id in v2)
impl_can_acquire_after!(RankRq => RankReapq, RankTable, RankPt, RankAlloc, RankAsid, RankPrint);
// Outer = RankReapq (rank 3) -> ranks 4..=7
impl_can_acquire_after!(RankReapq => RankTable, RankPt, RankAlloc, RankAsid, RankPrint);
// Outer = RankTable (rank 4) -> RankPt (same-tier cross-acquire) + ranks 5..=7
impl_can_acquire_after!(RankTable => RankPt, RankAlloc, RankAsid, RankPrint);
// Outer = RankPt (rank 4) -> RankTable (same-tier cross-acquire) + ranks 5..=7
impl_can_acquire_after!(RankPt => RankTable, RankAlloc, RankAsid, RankPrint);
// Outer = RankAlloc (rank 5) -> ranks 6..=7
impl_can_acquire_after!(RankAlloc => RankAsid, RankPrint);
// Outer = RankAsid (rank 6) -> rank 7
impl_can_acquire_after!(RankAsid => RankPrint);
// Outer = RankPrint (rank 7) -> no legal inner lock acquisitions.

/// Zero-cost compile-time assertion helper verifying `Inner` can be acquired after `Outer`.
#[inline]
pub const fn assert_can_acquire_after<Outer: LockRank, Inner: CanAcquireAfter<Outer>>() {}

// ---- 2. Generalized N-Core (up to 64 CPUs) Lockdep Checker (LockClassV2) ----

/// Maximum supported CPU count for the generalized N-core v2 lockdep model.
///
/// In-domain runqueue classes are exactly `Rq(0..MAX_CPUS_V2)`; [`check_acquire_v2`]
/// rejects `Rq(cpu)` with `cpu >= MAX_CPUS_V2` as [`Violation::UnknownClass`].
/// (Unrelated to the kernel's own same-named `MAX_CPUS_V2` per-CPU table size in
/// `hal::smp` / `emface`: that one must stay `<=` this one.)
pub const MAX_CPUS_V2: usize = 64;

/// Maximum per-CPU lock chain depth in v2 (64 RQs + 7 non-RQ classes + IRQ floor headroom).
pub const DEPTH_MAX_V2: usize = 80;

/// Generalized N-core lock class identifier (supports up to 64 CPUs via `Rq(u16)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockClassV2 {
    /// SLEEPQ lock (rank 1).
    Sq,
    /// Per-CPU runqueue lock for CPU `cpu` (rank 2; ascending CPU-id order).
    Rq(u16),
    /// REAPQ lock (rank 3).
    Reapq,
    /// TABLE (`KERN_LOCK`) lock (rank 4; unordered with `Pt`).
    Table,
    /// Page-table (`PT`) lock (rank 4; unordered with `Table`).
    Pt,
    /// Allocator lock (rank 5).
    Alloc,
    /// ASID allocator lock (rank 6).
    Asid,
    /// Console print lock (rank 7; innermost).
    Print,
}

impl LockClassV2 {
    /// Returns the 7-tier rank (`1` = outermost .. `7` = innermost).
    #[inline]
    pub const fn rank(self) -> u8 {
        match self {
            LockClassV2::Sq => 1,
            LockClassV2::Rq(_) => 2,
            LockClassV2::Reapq => 3,
            LockClassV2::Table | LockClassV2::Pt => 4,
            LockClassV2::Alloc => 5,
            LockClassV2::Asid => 6,
            LockClassV2::Print => 7,
        }
    }

    /// Converts a legacy v1 `CLASS_*` numeric id into a [`LockClassV2`].
    #[inline]
    pub const fn from_v1(class: u8) -> Option<Self> {
        match class {
            CLASS_SQ => Some(Self::Sq),
            CLASS_RQ0 => Some(Self::Rq(0)),
            CLASS_RQ1 => Some(Self::Rq(1)),
            CLASS_REAPQ => Some(Self::Reapq),
            CLASS_TABLE => Some(Self::Table),
            CLASS_PT => Some(Self::Pt),
            CLASS_ALLOC => Some(Self::Alloc),
            CLASS_ASID => Some(Self::Asid),
            CLASS_PRINT => Some(Self::Print),
            _ => None,
        }
    }
}

/// Generalized N-core acquire check over active flow window `chain[floor..depth]`.
///
/// Enforces in order:
/// 1. Chain depth cap (`depth >= DEPTH_MAX_V2 || depth >= chain.len()` -> `ChainOverflow`).
/// 2. RQ class domain (`Rq(cpu)` with `cpu >= MAX_CPUS_V2` -> `UnknownClass`).
/// 3. Exact reentry (`held == class`, including `Rq(c)` on `Rq(c)` -> `Reentry`).
/// 4. Strict rank monotonicity (`held.rank() > class.rank()` -> `Order`).
/// 5. Generalized N-core ascending RQ order (`Rq(a)` held, acquiring `Rq(b)` with `b < a` -> `RqDescend`, `b > a` -> `Ok`).
///
/// Step 2 is the v1 F5 pre-check's counterpart (see [`check_acquire`]): an id outside
/// the model's declared CPU domain fails loud instead of ranking as just another
/// runqueue lock.
pub fn check_acquire_v2(
    chain: &[LockClassV2],
    depth: usize,
    floor: usize,
    class: LockClassV2,
) -> Option<Violation> {
    if depth >= DEPTH_MAX_V2 || depth >= chain.len() {
        return Some(Violation::ChainOverflow);
    }
    // 前置校验（F5 的 v2 同款）：RQ 核号域外 = fail loud。
    if let LockClassV2::Rq(cpu) = class {
        if cpu as usize >= MAX_CPUS_V2 {
            return Some(Violation::UnknownClass);
        }
    }
    let start = if floor <= depth { floor } else { depth };
    for &held in &chain[start..depth] {
        if held == class {
            return Some(Violation::Reentry);
        }
        if held.rank() > class.rank() {
            return Some(Violation::Order);
        }
        if let (LockClassV2::Rq(held_cpu), LockClassV2::Rq(req_cpu)) = (held, class) {
            if req_cpu < held_cpu {
                return Some(Violation::RqDescend);
            }
        }
    }
    None
}

/// Generalized N-core release check over active flow window `chain[floor..depth]`.
///
/// Enforces:
/// 1. Underflow guard (`depth <= floor || depth == 0` -> `ReleaseUnderflow`).
/// 2. Slice bounds guard (`depth > chain.len()` -> `ChainOverflow`).
/// 3. Strict LIFO pairing (`chain[depth - 1] != class` -> `ReleaseUnpair`).
pub fn check_release_v2(
    chain: &[LockClassV2],
    depth: usize,
    floor: usize,
    class: LockClassV2,
) -> Option<Violation> {
    if depth <= floor || depth == 0 {
        return Some(Violation::ReleaseUnderflow);
    }
    if depth > chain.len() {
        return Some(Violation::ChainOverflow);
    }
    if chain[depth - 1] != class {
        return Some(Violation::ReleaseUnpair);
    }
    None
}

// ---- 3. Split held_locks Pure Model (HeldLockMask + TaskInhibitWord) ----

/// Thread-local 64-bit structural lock-held bitset decoupled from task state bits.
///
/// Bit layout:
/// - bit 0: `SQ` (`BIT_SQ`)
/// - bit 1: `REAPQ` (`BIT_REAPQ`)
/// - bit 2: `TABLE` (`BIT_TABLE`)
/// - bit 3: `PT` (`BIT_PT`)
/// - bits 4..=63: per-CPU `RQ(cpu)` for CPUs `0..=59` (`BIT_RQ_BASE + cpu`)
///
/// **RQ ceiling is 60, not 64**: the four structural bits leave exactly sixty RQ
/// bits, while [`MAX_CPUS_V2`] is 64. `set_rq` / `clear_rq` / `has_rq` treat
/// `cpu >= MAX_RQ_CPUS` as a no-op / `false`, so on a 61..=64-CPU configuration
/// this mask under-reports held RQs (a mask-derived chain would even call
/// re-acquiring a held RQ legal). Wiring above 60 CPUs needs a wider layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HeldLockMask(u64);

impl HeldLockMask {
    /// Bit index for `SQ`.
    pub const BIT_SQ: u32 = 0;
    /// Bit index for `REAPQ`.
    pub const BIT_REAPQ: u32 = 1;
    /// Bit index for `TABLE`.
    pub const BIT_TABLE: u32 = 2;
    /// Bit index for `PT`.
    pub const BIT_PT: u32 = 3;
    /// Base bit index for per-CPU `RQ(cpu)` (CPUs `0..=59` occupy bits `4..=63`).
    pub const BIT_RQ_BASE: u32 = 4;
    /// Maximum number of CPUs representable in the `RQ` bitfield (`0..=59`).
    pub const MAX_RQ_CPUS: usize = 60;
    /// Empty lock mask (zero locks held).
    pub const EMPTY: Self = Self(0);

    /// Constructs a mask from a raw `u64` bitset.
    #[inline]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// Returns the raw `u64` bit representation.
    #[inline]
    pub const fn raw(&self) -> u64 {
        self.0
    }

    /// Returns `true` when no locks are marked held.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.0 == 0
    }

    /// Returns the number of locks currently marked held.
    #[inline]
    pub const fn count(&self) -> u32 {
        self.0.count_ones()
    }

    #[inline]
    pub fn set_sq(&mut self) {
        self.0 |= 1u64 << Self::BIT_SQ;
    }

    #[inline]
    pub fn clear_sq(&mut self) {
        self.0 &= !(1u64 << Self::BIT_SQ);
    }

    #[inline]
    pub const fn has_sq(&self) -> bool {
        (self.0 & (1u64 << Self::BIT_SQ)) != 0
    }

    /// Marks `RQ(cpu)` held; `cpu >= MAX_RQ_CPUS` is silently ignored (see the type doc).
    #[inline]
    pub fn set_rq(&mut self, cpu: usize) {
        if cpu < Self::MAX_RQ_CPUS {
            self.0 |= 1u64 << (Self::BIT_RQ_BASE as usize + cpu);
        }
    }

    #[inline]
    pub fn clear_rq(&mut self, cpu: usize) {
        if cpu < Self::MAX_RQ_CPUS {
            self.0 &= !(1u64 << (Self::BIT_RQ_BASE as usize + cpu));
        }
    }

    #[inline]
    pub const fn has_rq(&self, cpu: usize) -> bool {
        if cpu >= Self::MAX_RQ_CPUS {
            return false;
        }
        (self.0 & (1u64 << (Self::BIT_RQ_BASE as usize + cpu))) != 0
    }

    #[inline]
    pub fn set_reapq(&mut self) {
        self.0 |= 1u64 << Self::BIT_REAPQ;
    }

    #[inline]
    pub fn clear_reapq(&mut self) {
        self.0 &= !(1u64 << Self::BIT_REAPQ);
    }

    #[inline]
    pub const fn has_reapq(&self) -> bool {
        (self.0 & (1u64 << Self::BIT_REAPQ)) != 0
    }

    #[inline]
    pub fn set_table(&mut self) {
        self.0 |= 1u64 << Self::BIT_TABLE;
    }

    #[inline]
    pub fn clear_table(&mut self) {
        self.0 &= !(1u64 << Self::BIT_TABLE);
    }

    #[inline]
    pub const fn has_table(&self) -> bool {
        (self.0 & (1u64 << Self::BIT_TABLE)) != 0
    }

    #[inline]
    pub fn set_pt(&mut self) {
        self.0 |= 1u64 << Self::BIT_PT;
    }

    #[inline]
    pub fn clear_pt(&mut self) {
        self.0 &= !(1u64 << Self::BIT_PT);
    }

    #[inline]
    pub const fn has_pt(&self) -> bool {
        (self.0 & (1u64 << Self::BIT_PT)) != 0
    }

    /// Visits every held lock in inner -> outer release order:
    /// `PT -> TABLE -> REAPQ -> RQ(hi..lo) -> SQ`.
    ///
    /// Canonical order assumes the flow acquired `TABLE` before `PT`. The mask is a
    /// set: it cannot tell that legal pair apart from the reverse, and for a flow
    /// that acquired `PT` then `TABLE` the first step here (`Pt`) is not the chain
    /// top — release by the real chain in that case, or [`check_release_v2`] reports
    /// `ReleaseUnpair`.
    #[inline]
    pub fn for_each_release_order<F: FnMut(LockClassV2)>(&self, mut f: F) {
        if self.has_pt() {
            f(LockClassV2::Pt);
        }
        if self.has_table() {
            f(LockClassV2::Table);
        }
        if self.has_reapq() {
            f(LockClassV2::Reapq);
        }
        let mut rq_bits = self.0 >> Self::BIT_RQ_BASE;
        while rq_bits != 0 {
            let cpu = 63 - rq_bits.leading_zeros();
            rq_bits &= !(1u64 << cpu);
            f(LockClassV2::Rq(cpu as u16));
        }
        if self.has_sq() {
            f(LockClassV2::Sq);
        }
    }

    /// Visits every held lock in outer -> inner acquire order:
    /// `SQ -> RQ(lo..hi) -> REAPQ -> TABLE -> PT`.
    ///
    /// Following this order makes the release side of
    /// [`for_each_release_order`](Self::for_each_release_order) exact LIFO.
    #[inline]
    pub fn for_each_acquire_order<F: FnMut(LockClassV2)>(&self, mut f: F) {
        if self.has_sq() {
            f(LockClassV2::Sq);
        }
        let mut rq_bits = self.0 >> Self::BIT_RQ_BASE;
        while rq_bits != 0 {
            let cpu = rq_bits.trailing_zeros();
            rq_bits &= rq_bits - 1;
            f(LockClassV2::Rq(cpu as u16));
        }
        if self.has_reapq() {
            f(LockClassV2::Reapq);
        }
        if self.has_table() {
            f(LockClassV2::Table);
        }
        if self.has_pt() {
            f(LockClassV2::Pt);
        }
    }
}

/// Task suspend/freeze inhibit bit (set by `process_suspend`, cleared by token close).
pub const INHIBIT_FROZEN: u8 = 1 << 0;
/// Task bandwidth-throttle inhibit bit (set on budget exhaustion, cleared on period replenishment).
pub const INHIBIT_THROTTLED: u8 = 1 << 1;
/// Task deferred cross-CPU kill pending inhibit bit.
pub const INHIBIT_KILL_DEFERRED: u8 = 1 << 2;
/// Task cross-CPU migration in-transit inhibit bit.
pub const INHIBIT_MIGRATING: u8 = 1 << 3;
/// Combined mask of all bits that inhibit runqueue pick eligibility.
pub const INHIBIT_RUNNABLE_MASK: u8 =
    INHIBIT_FROZEN | INHIBIT_THROTTLED | INHIBIT_KILL_DEFERRED | INHIBIT_MIGRATING;

/// Cross-CPU atomic task scheduling-inhibit word, fully decoupled from [`HeldLockMask`].
pub struct TaskInhibitWord(AtomicU8);

impl TaskInhibitWord {
    pub const INHIBIT_FROZEN: u8 = INHIBIT_FROZEN;
    pub const INHIBIT_THROTTLED: u8 = INHIBIT_THROTTLED;
    pub const INHIBIT_KILL_DEFERRED: u8 = INHIBIT_KILL_DEFERRED;
    pub const INHIBIT_MIGRATING: u8 = INHIBIT_MIGRATING;
    pub const RUNNABLE_INHIBIT_MASK: u8 = INHIBIT_RUNNABLE_MASK;

    /// Creates a new inhibit word initialized with `bits`.
    #[inline]
    pub const fn new(bits: u8) -> Self {
        Self(AtomicU8::new(bits))
    }

    /// Creates a cleared inhibit word (`0`).
    #[inline]
    pub const fn empty() -> Self {
        Self(AtomicU8::new(0))
    }

    /// Atomically sets the specified inhibit bit(s) (`AcqRel`).
    #[inline]
    pub fn set_bit(&self, bit: u8) {
        self.0.fetch_or(bit, Ordering::AcqRel);
    }

    /// Atomically clears the specified inhibit bit(s) (`AcqRel`).
    #[inline]
    pub fn clear_bit(&self, bit: u8) {
        self.0.fetch_and(!bit, Ordering::AcqRel);
    }

    /// Atomically checks whether any bit in `bit` is currently set (`Acquire`).
    #[inline]
    pub fn has_bit(&self, bit: u8) -> bool {
        (self.0.load(Ordering::Acquire) & bit) != 0
    }

    /// Atomically loads the current raw inhibit bitmask (`Acquire`).
    #[inline]
    pub fn load(&self) -> u8 {
        self.0.load(Ordering::Acquire)
    }

    /// Returns `true` iff none of the runnable-inhibit bits
    /// (`FROZEN | THROTTLED | KILL_DEFERRED | MIGRATING`) are set.
    #[inline]
    pub fn is_runnable_inhibit_clear(&self) -> bool {
        (self.0.load(Ordering::Acquire) & Self::RUNNABLE_INHIBIT_MASK) == 0
    }
}

impl Default for TaskInhibitWord {
    #[inline]
    fn default() -> Self {
        Self::empty()
    }
}

impl core::fmt::Debug for TaskInhibitWord {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("TaskInhibitWord")
            .field(&self.load())
            .finish()
    }
}

// ---- 4. N-Core Bitmap TLB Shootdown Protocol State Machine ----

/// Computes the valid CPU bitmask for `CPUS` cores without shift-overflow warnings.
#[inline]
const fn valid_cpu_mask<const CPUS: usize>() -> u64 {
    if CPUS >= 64 {
        u64::MAX
    } else if CPUS == 0 {
        0
    } else {
        1u64.wrapping_shl(CPUS as u32).wrapping_sub(1)
    }
}

/// Pure `#![no_std]` lock-free N-core bitmap TLB shootdown state machine.
///
/// Models both:
/// - ARMv8 hardware Inner-Shareable broadcast (`hw_broadcast_trusted == true`:
///   zero-SGI fast-path, `begin_broadcast` returns empty wait mask), and
/// - HVF / software SGI #2 bitmap fallback with inline self-resolution in
///   [`Self::poll_wait_step`] so arbitrary N-core simultaneous all-to-all
///   IRQ-disabled shootdown duels never deadlock.
///
/// **Known defect, do not wire as-is（2026-12-07）**：the model only tracks request
/// bits and ack counters, and the ack does not say whether the target's TLB flush
/// ran *after* the request was published. [`Self::poll_wait_step`] can therefore
/// release a sender on an ack that belongs to an older request — see
/// `tlb_release_requires_a_flush_after_publish_known_defect` in
/// `wave1_matrix_tests` and the proposal
/// `.agents/notes/proposed/2026-12-07-tlb-shootdown-release-soundness.md`. Liveness
/// (the all-to-all duels) is sound; the release condition is not.
pub struct TlbShootdownState<const CPUS: usize> {
    hw_broadcast_trusted: bool,
    acks: [AtomicU32; CPUS],
    req_pending: [AtomicBool; CPUS],
    roll_gen: AtomicU32,
    quiesced_gen: AtomicU32,
}

impl<const CPUS: usize> TlbShootdownState<CPUS> {
    /// Creates a new shootdown protocol state machine.
    #[inline]
    pub const fn new(hw_broadcast_trusted: bool) -> Self {
        Self {
            hw_broadcast_trusted,
            acks: [const { AtomicU32::new(0) }; CPUS],
            req_pending: [const { AtomicBool::new(false) }; CPUS],
            roll_gen: AtomicU32::new(0),
            quiesced_gen: AtomicU32::new(0),
        }
    }

    /// Returns whether trusted ARMv8 hardware broadcast fast-path is active.
    #[inline]
    pub const fn hw_broadcast_trusted(&self) -> bool {
        self.hw_broadcast_trusted
    }

    /// Begins a shootdown broadcast from `sender` to `target_mask`.
    ///
    /// - When `hw_broadcast_trusted` is `true`, takes the zero-SGI fast-path
    ///   and returns `([0; CPUS], 0)`.
    /// - Otherwise masks `target_mask` to valid CPUs `0..CPUS`, excludes `sender`,
    ///   snapshots `acks[c]` (`Acquire`) BEFORE setting `req_pending[c]` (`Release`),
    ///   issues a `SeqCst` fence, and returns `(snaps, effective_mask)`.
    pub fn begin_broadcast(&self, sender: usize, target_mask: u64) -> ([u32; CPUS], u64) {
        let mut snaps = [0u32; CPUS];
        if self.hw_broadcast_trusted || CPUS == 0 {
            return (snaps, 0);
        }
        let sender_bit = if sender < 64 { 1u64 << sender } else { 0u64 };
        let effective_mask = (target_mask & valid_cpu_mask::<CPUS>()) & !sender_bit;
        if effective_mask == 0 {
            return (snaps, 0);
        }

        // Snapshot all target ack counters strictly BEFORE publishing req_pending[c].
        let mut rem = effective_mask;
        while rem != 0 {
            let c = rem.trailing_zeros() as usize;
            rem &= rem - 1;
            snaps[c] = self.acks[c].load(Ordering::Acquire);
        }

        // Publish pending request flag to each targeted remote CPU.
        let mut rem = effective_mask;
        while rem != 0 {
            let c = rem.trailing_zeros() as usize;
            rem &= rem - 1;
            self.req_pending[c].store(true, Ordering::Release);
        }

        // Order req_pending publication before caller's SGI send and wait-loop loads.
        fence(Ordering::SeqCst);

        (snaps, effective_mask)
    }

    /// Executes one non-blocking wait step on CPU `me`.
    ///
    /// Returns `(all_acked, did_self_resolve)`:
    /// - First checks `req_pending[me]`: if set, atomically clears it (`AcqRel`)
    ///   and increments `acks[me]` (`Release`) so simultaneous all-to-all N-core
    ///   IRQ-disabled duels always make forward progress even if `all_acked` is
    ///   already satisfied for `me`.
    /// - Then checks whether every remote CPU in `wait_mask` has advanced its
    ///   `acks[c]` past `snaps[c]` (wrap-safe inequality check).
    #[inline]
    pub fn poll_wait_step(
        &self,
        me: usize,
        snaps: &[u32; CPUS],
        wait_mask: u64,
    ) -> (bool, bool) {
        let mut did_self_resolve = false;
        if me < CPUS && self.req_pending[me].swap(false, Ordering::AcqRel) {
            self.acks[me].fetch_add(1, Ordering::Release);
            did_self_resolve = true;
        }

        let mut rem = wait_mask & valid_cpu_mask::<CPUS>();
        if me < 64 {
            rem &= !(1u64 << me);
        }
        let mut all_acked = true;
        while rem != 0 {
            let c = rem.trailing_zeros() as usize;
            rem &= rem - 1;
            if self.acks[c].load(Ordering::Acquire) == snaps[c] {
                all_acked = false;
                break;
            }
        }
        (all_acked, did_self_resolve)
    }

    /// Receiver-side SGI #2 interrupt acknowledgment on CPU `me`.
    ///
    /// Clears `req_pending[me]` and increments `acks[me]` with `Release`.
    #[inline]
    pub fn irq_ack(&self, me: usize) {
        if me >= CPUS {
            return;
        }
        let _ = self.req_pending[me].swap(false, Ordering::AcqRel);
        self.acks[me].fetch_add(1, Ordering::Release);
    }

    /// Bumps the ASID rollover generation counter and returns the new generation.
    /// The counter wraps at `u32::MAX -> 0`; [`Self::quiesce_advance`] and
    /// [`Self::needs_quiesce`] order generations modulo 2^32, so the wrap is harmless.
    #[inline]
    pub fn roll_gen_bump(&self) -> u32 {
        self.roll_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
    }

    /// Monotonically advances `quiesced_gen` to at least `target_gen`（按模 2^32 的先后
    /// 比：`target_gen` 领先当前值、且领先不到半个周期才推进；相等或落后是乱序的旧值，
    /// 不动）。世代回绕之后依然成立——`fetch_max` 在回绕后会被旧的高值卡死。
    #[inline]
    pub fn quiesce_advance(&self, target_gen: u32) {
        let mut cur = self.quiesced_gen.load(Ordering::Acquire);
        while is_newer(target_gen, cur) {
            match self.quiesced_gen.compare_exchange_weak(
                cur,
                target_gen,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Reads the current acknowledgment counter for `cpu` (`0` if out of range).
    #[inline]
    pub fn ack_count(&self, cpu: usize) -> u32 {
        if cpu >= CPUS {
            return 0;
        }
        self.acks[cpu].load(Ordering::Acquire)
    }

    /// Reads whether `cpu` currently has a pending shootdown request.
    #[inline]
    pub fn is_req_pending(&self, cpu: usize) -> bool {
        if cpu >= CPUS {
            return false;
        }
        self.req_pending[cpu].load(Ordering::Acquire)
    }

    /// Reads the current ASID rollover generation.
    #[inline]
    pub fn roll_gen(&self) -> u32 {
        self.roll_gen.load(Ordering::Acquire)
    }

    /// Reads the highest quiesced ASID rollover generation.
    #[inline]
    pub fn quiesced_gen(&self) -> u32 {
        self.quiesced_gen.load(Ordering::Acquire)
    }

    /// Returns `true` when `quiesced_gen` still lags behind `roll_gen`（同样按模 2^32
    /// 比：回绕后的新世代照样算「还没静默」）。
    #[inline]
    pub fn needs_quiesce(&self) -> bool {
        let rolled = self.roll_gen.load(Ordering::Acquire);
        let quiesced = self.quiesced_gen.load(Ordering::Acquire);
        is_newer(rolled, quiesced)
    }
}

/// 模 2^32 的世代先后：`a` 是否领先 `b`（相差 1 到 2^31 − 1）。相等、以及「落后」
/// （差值落在上半周期）都返回 `false`。
#[inline]
const fn is_newer(a: u32, b: u32) -> bool {
    let ahead = a.wrapping_sub(b);
    ahead != 0 && ahead < 0x8000_0000
}

// ============================================================================
// #62 Lock-Model：公平 FIFO 票号自旋锁——在役取锁原语的单源与宿主钉板
// ============================================================================

/// 64B 缓存行独占的公平 FIFO 票号自旋锁——全内核在役的取锁原语（`KERN_LOCK` /
/// `PRINT_LOCK` / `IrqSpinLock` / `PT_LOCKS` / `ALLOC_LOCK` / `ASID_LOCK` /
/// `CPRNG_LOCK` 经 HAL `kern_lock::TicketSpinLock` 消费，那是本类型的 re-export）。
///
/// 状态 = 两张 `u32` 票：`next`（下一张待发的票号，取锁者 `fetch_add` 领票）与
/// `serving`（当前被叫到的票号，持锁者放锁时加一）。`next == serving` = 无人持、
/// 无人等；`next.wrapping_sub(serving)` = 持锁者加排队者的总数。
///
/// - **严格 FIFO**：票号按到达顺序发出，叫号按票号顺序推进——等锁者不会被后来者插队，
///   异构大中小核上慢核不被饿死。
/// - **等票零写流量**：等待只读 `serving`，不碰共享行。
/// - **wait-free [`Self::try_acquire`]**：只在 `next == serving`（无人持、无人等）时
///   以一次 CAS 领票，否则立即返回 `false`，不领票、不自旋。
///
/// **内存序**：领票 `Relaxed`（票号唯一性由读改写保证，不携带数据）；等票读
/// `serving` 用 `Acquire`，与放锁的 `Release` 写配对——叫到票即见上一手持锁者的
/// 全部写入。`u32` 票号在 2^32 次取锁后回绕，两张票一起绕，只要同时未完成的票少于
/// 2^32 张（必然），等式比较不受影响。
///
/// **调用方纪律**：本原语不触 `DAIF`、不挂 lockdep、不可重入。
/// ① 取与放都在 IRQ 屏蔽窗内（或改用自动保恢 `DAIF` 的 `IrqSpinLock`）。
/// ② **等票也算取锁**：TTAS 下等锁者不占位，同核中断处理程序可以插到被打断的等锁者
///    前面把锁拿走再放掉；票号锁下等锁者手里已经有一张排了队的票，同核中断处理程序
///    若对同一把锁做阻塞取锁，就排在那张停摆的票后面，而它的主人要等处理程序返回才
///    能继续——同核硬死锁。所以 IRQ / tick 语境对这类锁只能用 [`Self::try_acquire`]。
#[repr(C, align(64))]
pub struct TicketLock {
    next: AtomicU32,
    serving: AtomicU32,
}

const _: () = assert!(core::mem::align_of::<TicketLock>() == 64);
const _: () = assert!(core::mem::size_of::<TicketLock>() == 64);

impl TicketLock {
    /// const 构造（static / 数组 / 结构体内嵌组合用）。
    #[inline]
    pub const fn new() -> Self {
        TicketLock {
            next: AtomicU32::new(0),
            serving: AtomicU32::new(0),
        }
    }

    /// 公平 FIFO 取锁：`fetch_add(1, Relaxed)` 领取递增票号，随后只读轮询
    /// `serving.load(Acquire)` 直至叫到本票。
    ///
    /// 三个方法（本函数、[`Self::try_acquire`]、[`Self::release`]）的函数体与
    /// `sched/src/spin.rs` 里按零依赖纪律留着的同算法副本逐字相同——
    /// `ticket_lock_tests::sched_copy_bodies_match` 守着这一点。
    #[inline]
    pub fn acquire(&self) {
        let ticket = self.next.fetch_add(1, Ordering::Relaxed);
        while self.serving.load(Ordering::Acquire) != ticket {
            core::hint::spin_loop();
        }
    }

    /// 领票并首检：返回 `(ticket, contended)`。`contended` 为真表示叫到本票之前
    /// 要等（已有持锁者或排队者）。给要给争用记账的调用方用（HAL `kern_acquire`
    /// 的 `kl=` 字段）；语义是 [`Self::acquire`] 的前半。
    #[inline]
    pub fn take_ticket(&self) -> (u32, bool) {
        let ticket = self.next.fetch_add(1, Ordering::Relaxed);
        (ticket, self.serving.load(Ordering::Acquire) != ticket)
    }

    /// 等票：只读轮询 `serving` 直到叫到 `ticket`。只许由 [`Self::take_ticket`] 的
    /// 调用方、拿着它领到的那张票紧跟在后面调；语义是 [`Self::acquire`] 的后半。
    #[inline]
    pub fn wait_ticket(&self, ticket: u32) {
        while self.serving.load(Ordering::Acquire) != ticket {
            core::hint::spin_loop();
        }
    }

    /// 非阻塞单次 CAS 尝试取锁：仅当 `next == serving` 空闲态原子领票并返回 `true`；
    /// 锁已被持有或有排队者时立即返回 `false`（不自旋、不领票）。
    ///
    /// 成功即持锁（`serving == ticket`），配一次 [`Self::release`]。
    #[inline]
    pub fn try_acquire(&self) -> bool {
        let cur = self.serving.load(Ordering::Acquire);
        self.next
            .compare_exchange(
                cur,
                cur.wrapping_add(1),
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .is_ok()
    }

    /// 放锁：以 `Release` 写回递增后的 `serving`，唤醒下一顺位持票者。只许持锁者调。
    #[inline]
    pub fn release(&self) {
        let cur = self.serving.load(Ordering::Relaxed);
        self.serving.store(cur.wrapping_add(1), Ordering::Release);
    }

    /// 查询锁当前是否处于持有或排队占用态（`serving != next`）。
    ///
    /// 仅用于诊断、断言或 ktest 观测；跨核同步请用 [`Self::acquire`] /
    /// [`Self::try_acquire`]。
    #[inline]
    pub fn is_locked(&self) -> bool {
        let serving = self.serving.load(Ordering::Acquire);
        let next = self.next.load(Ordering::Relaxed);
        serving != next
    }

    /// 测试观察口：当前票面 `(next, serving)`。
    #[cfg(test)]
    pub fn tickets(&self) -> (u32, u32) {
        (
            self.next.load(Ordering::Relaxed),
            self.serving.load(Ordering::Relaxed),
        )
    }

    /// 测试摆位：把两张票摆到指定值（回绕边界用；调用方须保证没有在飞的取锁者）。
    #[cfg(test)]
    pub fn set_tickets(&self, next: u32, serving: u32) {
        self.next.store(next, Ordering::Relaxed);
        self.serving.store(serving, Ordering::Relaxed);
    }
}

impl Default for TicketLock {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;

// 票号锁（在役取锁原语）的宿主钉板：互斥、FIFO、try 语义、回绕、与 sched 副本的对拍。
#[cfg(test)]
mod ticket_lock_tests;

// 16/64 核锁序 v2 与 HeldLockMask 的跨核嵌套矩阵 + 边界不变量（sched-lock 车道，
// 急单 URG-20261207-035543-b6c3f5）：Wave 1 的例证式单测在下方 `wave1_tests`，
// 这里补穷举矩阵与边界。
#[cfg(test)]
mod wave1_matrix_tests;

#[cfg(test)]
mod wave1_tests {
    use super::*;
    use core::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Barrier};
    use std::thread;
    use std::vec::Vec;

    #[test]
    fn compile_time_rank_markers_metadata_and_zst() {
        assert_eq!(core::mem::size_of::<RankSq>(), 0);
        assert_eq!(core::mem::size_of::<RankRq>(), 0);
        assert_eq!(core::mem::size_of::<RankReapq>(), 0);
        assert_eq!(core::mem::size_of::<RankTable>(), 0);
        assert_eq!(core::mem::size_of::<RankPt>(), 0);
        assert_eq!(core::mem::size_of::<RankAlloc>(), 0);
        assert_eq!(core::mem::size_of::<RankAsid>(), 0);
        assert_eq!(core::mem::size_of::<RankPrint>(), 0);

        assert_eq!((RankSq::RANK, RankSq::CLASS_ID, RankSq::NAME), (1, CLASS_SQ, "SQ"));
        assert_eq!((RankRq::RANK, RankRq::CLASS_ID, RankRq::NAME), (2, CLASS_RQ0, "RQ"));
        assert_eq!(
            (RankReapq::RANK, RankReapq::CLASS_ID, RankReapq::NAME),
            (3, CLASS_REAPQ, "REAPQ")
        );
        assert_eq!(
            (RankTable::RANK, RankTable::CLASS_ID, RankTable::NAME),
            (4, CLASS_TABLE, "TABLE")
        );
        assert_eq!((RankPt::RANK, RankPt::CLASS_ID, RankPt::NAME), (4, CLASS_PT, "PT"));
        assert_eq!(
            (RankAlloc::RANK, RankAlloc::CLASS_ID, RankAlloc::NAME),
            (5, CLASS_ALLOC, "ALLOC")
        );
        assert_eq!(
            (RankAsid::RANK, RankAsid::CLASS_ID, RankAsid::NAME),
            (6, CLASS_ASID, "ASID")
        );
        assert_eq!(
            (RankPrint::RANK, RankPrint::CLASS_ID, RankPrint::NAME),
            (7, CLASS_PRINT, "PRINT")
        );

        // Consistency with v1 rank table.
        assert_eq!(RankSq::RANK, rank(RankSq::CLASS_ID));
        assert_eq!(RankRq::RANK, rank(RankRq::CLASS_ID));
        assert_eq!(RankReapq::RANK, rank(RankReapq::CLASS_ID));
        assert_eq!(RankTable::RANK, rank(RankTable::CLASS_ID));
        assert_eq!(RankPt::RANK, rank(RankPt::CLASS_ID));
        assert_eq!(RankAlloc::RANK, rank(RankAlloc::CLASS_ID));
        assert_eq!(RankAsid::RANK, rank(RankAsid::CLASS_ID));
        assert_eq!(RankPrint::RANK, rank(RankPrint::CLASS_ID));
    }

    #[test]
    fn compile_time_can_acquire_after_all_legal_pairs() {
        // RankSq -> 7 inner markers
        assert_can_acquire_after::<RankSq, RankRq>();
        assert_can_acquire_after::<RankSq, RankReapq>();
        assert_can_acquire_after::<RankSq, RankTable>();
        assert_can_acquire_after::<RankSq, RankPt>();
        assert_can_acquire_after::<RankSq, RankAlloc>();
        assert_can_acquire_after::<RankSq, RankAsid>();
        assert_can_acquire_after::<RankSq, RankPrint>();

        // RankRq -> 6 inner markers
        assert_can_acquire_after::<RankRq, RankReapq>();
        assert_can_acquire_after::<RankRq, RankTable>();
        assert_can_acquire_after::<RankRq, RankPt>();
        assert_can_acquire_after::<RankRq, RankAlloc>();
        assert_can_acquire_after::<RankRq, RankAsid>();
        assert_can_acquire_after::<RankRq, RankPrint>();

        // RankReapq -> 5 inner markers
        assert_can_acquire_after::<RankReapq, RankTable>();
        assert_can_acquire_after::<RankReapq, RankPt>();
        assert_can_acquire_after::<RankReapq, RankAlloc>();
        assert_can_acquire_after::<RankReapq, RankAsid>();
        assert_can_acquire_after::<RankReapq, RankPrint>();

        // RankTable <-> RankPt same-tier cross-acquire + ranks 5..=7
        assert_can_acquire_after::<RankTable, RankPt>();
        assert_can_acquire_after::<RankTable, RankAlloc>();
        assert_can_acquire_after::<RankTable, RankAsid>();
        assert_can_acquire_after::<RankTable, RankPrint>();

        assert_can_acquire_after::<RankPt, RankTable>();
        assert_can_acquire_after::<RankPt, RankAlloc>();
        assert_can_acquire_after::<RankPt, RankAsid>();
        assert_can_acquire_after::<RankPt, RankPrint>();

        // RankAlloc -> RankAsid, RankPrint
        assert_can_acquire_after::<RankAlloc, RankAsid>();
        assert_can_acquire_after::<RankAlloc, RankPrint>();

        // RankAsid -> RankPrint
        assert_can_acquire_after::<RankAsid, RankPrint>();
    }

    #[test]
    fn lock_class_v2_rank_table_and_v1_bridge() {
        assert_eq!(LockClassV2::Sq.rank(), 1);
        assert_eq!(LockClassV2::Rq(0).rank(), 2);
        assert_eq!(LockClassV2::Rq(15).rank(), 2);
        assert_eq!(LockClassV2::Rq(63).rank(), 2);
        assert_eq!(LockClassV2::Reapq.rank(), 3);
        assert_eq!(LockClassV2::Table.rank(), 4);
        assert_eq!(LockClassV2::Pt.rank(), 4);
        assert_eq!(LockClassV2::Alloc.rank(), 5);
        assert_eq!(LockClassV2::Asid.rank(), 6);
        assert_eq!(LockClassV2::Print.rank(), 7);

        assert_eq!(LockClassV2::from_v1(CLASS_SQ), Some(LockClassV2::Sq));
        assert_eq!(LockClassV2::from_v1(CLASS_RQ0), Some(LockClassV2::Rq(0)));
        assert_eq!(LockClassV2::from_v1(CLASS_RQ1), Some(LockClassV2::Rq(1)));
        assert_eq!(LockClassV2::from_v1(CLASS_REAPQ), Some(LockClassV2::Reapq));
        assert_eq!(LockClassV2::from_v1(CLASS_TABLE), Some(LockClassV2::Table));
        assert_eq!(LockClassV2::from_v1(CLASS_PT), Some(LockClassV2::Pt));
        assert_eq!(LockClassV2::from_v1(CLASS_ALLOC), Some(LockClassV2::Alloc));
        assert_eq!(LockClassV2::from_v1(CLASS_ASID), Some(LockClassV2::Asid));
        assert_eq!(LockClassV2::from_v1(CLASS_PRINT), Some(LockClassV2::Print));
        assert_eq!(LockClassV2::from_v1(0), None);
        assert_eq!(LockClassV2::from_v1(CLASS_MAX + 1), None);
    }

    #[test]
    fn lockdep_v2_16_core_ascending_rq_full_chain() {
        let mut chain = [LockClassV2::Sq; DEPTH_MAX_V2];
        let mut depth = 0usize;

        let mut seq = Vec::new();
        seq.push(LockClassV2::Sq);
        for cpu in 0u16..16 {
            seq.push(LockClassV2::Rq(cpu));
        }
        seq.push(LockClassV2::Reapq);
        seq.push(LockClassV2::Table);
        seq.push(LockClassV2::Pt);
        seq.push(LockClassV2::Alloc);
        seq.push(LockClassV2::Asid);
        seq.push(LockClassV2::Print);

        for &cls in &seq {
            assert_eq!(
                check_acquire_v2(&chain, depth, 0, cls),
                None,
                "legal acquire of {:?} at depth {} must succeed",
                cls,
                depth
            );
            chain[depth] = cls;
            depth += 1;
        }
        assert_eq!(depth, 23);

        for &cls in seq.iter().rev() {
            assert_eq!(
                check_release_v2(&chain, depth, 0, cls),
                None,
                "LIFO release of {:?} at depth {} must succeed",
                cls,
                depth
            );
            depth -= 1;
        }
        assert_eq!(depth, 0);
    }

    #[test]
    fn lockdep_v2_n_core_rq_descend_and_reentry() {
        let mut chain = [LockClassV2::Sq; DEPTH_MAX_V2];
        // Ascending sparse across 64 CPUs: Rq(0) -> Rq(15) -> Rq(63)
        chain[0] = LockClassV2::Sq;
        chain[1] = LockClassV2::Rq(0);
        chain[2] = LockClassV2::Rq(15);
        assert_eq!(check_acquire_v2(&chain, 3, 0, LockClassV2::Rq(63)), None);
        chain[3] = LockClassV2::Rq(63);

        // Exact same RQ -> Reentry
        assert_eq!(
            check_acquire_v2(&chain, 4, 0, LockClassV2::Rq(0)),
            Some(Violation::Reentry)
        );
        assert_eq!(
            check_acquire_v2(&chain, 4, 0, LockClassV2::Rq(15)),
            Some(Violation::Reentry)
        );
        assert_eq!(
            check_acquire_v2(&chain, 4, 0, LockClassV2::Rq(63)),
            Some(Violation::Reentry)
        );

        // Descending RQ (b < a) -> RqDescend
        assert_eq!(
            check_acquire_v2(&chain, 4, 0, LockClassV2::Rq(62)),
            Some(Violation::RqDescend)
        );
        assert_eq!(
            check_acquire_v2(&chain, 4, 0, LockClassV2::Rq(14)),
            Some(Violation::RqDescend)
        );
        assert_eq!(
            check_acquire_v2(&chain, 4, 0, LockClassV2::Rq(1)),
            Some(Violation::RqDescend)
        );
    }

    #[test]
    fn lockdep_v2_table_pt_cross_acquire_and_order_violations() {
        let mut chain = [LockClassV2::Sq; 8];
        // TABLE -> PT legal
        chain[0] = LockClassV2::Table;
        assert_eq!(check_acquire_v2(&chain, 1, 0, LockClassV2::Pt), None);
        assert_eq!(
            check_acquire_v2(&chain, 1, 0, LockClassV2::Table),
            Some(Violation::Reentry)
        );

        // PT -> TABLE legal
        chain[0] = LockClassV2::Pt;
        assert_eq!(check_acquire_v2(&chain, 1, 0, LockClassV2::Table), None);
        assert_eq!(
            check_acquire_v2(&chain, 1, 0, LockClassV2::Pt),
            Some(Violation::Reentry)
        );

        // Strict rank violations
        chain[0] = LockClassV2::Reapq;
        assert_eq!(
            check_acquire_v2(&chain, 1, 0, LockClassV2::Rq(0)),
            Some(Violation::Order)
        );
        chain[0] = LockClassV2::Print;
        assert_eq!(
            check_acquire_v2(&chain, 1, 0, LockClassV2::Sq),
            Some(Violation::Order)
        );
        assert_eq!(
            check_acquire_v2(&chain, 1, 0, LockClassV2::Asid),
            Some(Violation::Order)
        );
        chain[0] = LockClassV2::Asid;
        assert_eq!(
            check_acquire_v2(&chain, 1, 0, LockClassV2::Alloc),
            Some(Violation::Order)
        );
    }

    #[test]
    fn lockdep_v2_chain_overflow_irq_floor_and_release_arms() {
        let small = [LockClassV2::Sq; 4];
        assert_eq!(
            check_acquire_v2(&small, 4, 0, LockClassV2::Print),
            Some(Violation::ChainOverflow)
        );

        let full = [LockClassV2::Sq; DEPTH_MAX_V2 + 4];
        assert_eq!(
            check_acquire_v2(&full, DEPTH_MAX_V2, 0, LockClassV2::Print),
            Some(Violation::ChainOverflow)
        );

        // IRQ floor isolates interrupted flow.
        let mut chain = [LockClassV2::Sq; 8];
        chain[0] = LockClassV2::Print;
        // Interrupted flow held Print (depth=1); IRQ raises floor=1 so IRQ can take Sq.
        assert_eq!(check_acquire_v2(&chain, 1, 1, LockClassV2::Sq), None);
        chain[1] = LockClassV2::Sq;
        // Reentry inside IRQ window is still caught.
        assert_eq!(
            check_acquire_v2(&chain, 2, 1, LockClassV2::Sq),
            Some(Violation::Reentry)
        );

        // Release arms
        assert_eq!(
            check_release_v2(&chain, 1, 1, LockClassV2::Print),
            Some(Violation::ReleaseUnderflow)
        );
        assert_eq!(
            check_release_v2(&chain, 0, 0, LockClassV2::Sq),
            Some(Violation::ReleaseUnderflow)
        );
        assert_eq!(
            check_release_v2(&chain, 2, 1, LockClassV2::Reapq),
            Some(Violation::ReleaseUnpair)
        );
        assert_eq!(check_release_v2(&chain, 2, 1, LockClassV2::Sq), None);
    }

    #[test]
    fn held_lock_mask_bit_layout_and_cpu_0_to_59() {
        let mut m = HeldLockMask::EMPTY;
        assert!(m.is_empty());
        assert_eq!(m.raw(), 0);
        assert_eq!(m.count(), 0);

        m.set_sq();
        assert_eq!(m.raw(), 1u64 << HeldLockMask::BIT_SQ);
        assert!(m.has_sq());

        m.set_reapq();
        assert!(m.has_reapq());
        assert_eq!(m.raw(), (1 << 0) | (1 << 1));

        m.set_table();
        m.set_pt();
        assert!(m.has_table());
        assert!(m.has_pt());
        assert_eq!(m.raw(), 0b1111);

        // Boundary CPUs 0 and 59 (bit 4 and bit 63).
        m.set_rq(0);
        m.set_rq(59);
        assert!(m.has_rq(0));
        assert!(m.has_rq(59));
        assert_eq!(m.raw(), 0b1111 | (1u64 << 4) | (1u64 << 63));
        assert_eq!(m.count(), 6);

        // Out-of-range CPUs (>= 60) safely ignored without panic.
        m.set_rq(60);
        m.set_rq(64);
        m.set_rq(999);
        assert!(!m.has_rq(60));
        assert!(!m.has_rq(64));
        assert_eq!(m.count(), 6);

        // Clear all back to EMPTY.
        m.clear_sq();
        m.clear_reapq();
        m.clear_table();
        m.clear_pt();
        m.clear_rq(0);
        m.clear_rq(59);
        m.clear_rq(60);
        assert!(m.is_empty());
        assert_eq!(m, HeldLockMask::EMPTY);
    }

    #[test]
    fn held_lock_mask_symmetric_acquire_release_order_16_cpus() {
        let mut m = HeldLockMask::EMPTY;
        // Insert in scrambled order to ensure bitset order is canonical.
        m.set_pt();
        for &cpu in &[15, 3, 0, 12, 7, 1, 14, 8, 2, 11, 5, 13, 6, 9, 4, 10] {
            m.set_rq(cpu);
        }
        m.set_table();
        m.set_sq();
        m.set_reapq();

        let mut acq = Vec::new();
        m.for_each_acquire_order(|c| acq.push(c));

        let mut rel = Vec::new();
        m.for_each_release_order(|c| rel.push(c));

        let mut expected_acq = Vec::new();
        expected_acq.push(LockClassV2::Sq);
        for cpu in 0u16..16 {
            expected_acq.push(LockClassV2::Rq(cpu));
        }
        expected_acq.push(LockClassV2::Reapq);
        expected_acq.push(LockClassV2::Table);
        expected_acq.push(LockClassV2::Pt);

        assert_eq!(acq, expected_acq);

        let mut expected_rel = expected_acq.clone();
        expected_rel.reverse();
        assert_eq!(rel, expected_rel);

        // Cross-check: feeding acquire order into lockdep v2 & release order out passes 100%.
        let mut chain = [LockClassV2::Sq; DEPTH_MAX_V2];
        let mut depth = 0usize;
        for &cls in &acq {
            assert_eq!(check_acquire_v2(&chain, depth, 0, cls), None);
            chain[depth] = cls;
            depth += 1;
        }
        for &cls in &rel {
            assert_eq!(check_release_v2(&chain, depth, 0, cls), None);
            depth -= 1;
        }
        assert_eq!(depth, 0);
    }

    #[test]
    fn held_lock_mask_sparse_60_cpu_order() {
        let mut m = HeldLockMask::EMPTY;
        m.set_sq();
        m.set_pt();
        for &cpu in &[59, 0, 42, 7, 31] {
            m.set_rq(cpu);
        }

        let mut acq = Vec::new();
        m.for_each_acquire_order(|c| acq.push(c));
        assert_eq!(
            acq,
            [
                LockClassV2::Sq,
                LockClassV2::Rq(0),
                LockClassV2::Rq(7),
                LockClassV2::Rq(31),
                LockClassV2::Rq(42),
                LockClassV2::Rq(59),
                LockClassV2::Pt,
            ]
        );

        let mut rel = Vec::new();
        m.for_each_release_order(|c| rel.push(c));
        acq.reverse();
        assert_eq!(rel, acq);
    }

    #[test]
    fn task_inhibit_word_independent_atomic_ops() {
        assert_eq!(INHIBIT_FROZEN, 1 << 0);
        assert_eq!(INHIBIT_THROTTLED, 1 << 1);
        assert_eq!(INHIBIT_KILL_DEFERRED, 1 << 2);
        assert_eq!(INHIBIT_MIGRATING, 1 << 3);

        let w = TaskInhibitWord::empty();
        assert_eq!(w.load(), 0);
        assert!(w.is_runnable_inhibit_clear());

        // Setting each bit independently blocks runnability and does not clobber others.
        w.set_bit(INHIBIT_FROZEN);
        assert!(w.has_bit(INHIBIT_FROZEN));
        assert!(!w.has_bit(INHIBIT_THROTTLED));
        assert!(!w.is_runnable_inhibit_clear());

        w.set_bit(INHIBIT_THROTTLED);
        w.set_bit(INHIBIT_KILL_DEFERRED);
        w.set_bit(INHIBIT_MIGRATING);
        assert_eq!(w.load(), INHIBIT_RUNNABLE_MASK);

        // Clearing THROTTLED must leave FROZEN, KILL_DEFERRED, MIGRATING untouched.
        w.clear_bit(INHIBIT_THROTTLED);
        assert!(!w.has_bit(INHIBIT_THROTTLED));
        assert!(w.has_bit(INHIBIT_FROZEN));
        assert!(w.has_bit(INHIBIT_KILL_DEFERRED));
        assert!(w.has_bit(INHIBIT_MIGRATING));
        assert!(!w.is_runnable_inhibit_clear());

        w.clear_bit(INHIBIT_FROZEN);
        w.clear_bit(INHIBIT_KILL_DEFERRED);
        assert!(!w.is_runnable_inhibit_clear());

        w.clear_bit(INHIBIT_MIGRATING);
        assert!(w.is_runnable_inhibit_clear());
        assert_eq!(w.load(), 0);
    }

    #[test]
    fn task_inhibit_word_concurrent_multithreaded_bit_independence() {
        let word = Arc::new(TaskInhibitWord::empty());
        let bits = [
            INHIBIT_FROZEN,
            INHIBIT_THROTTLED,
            INHIBIT_KILL_DEFERRED,
            INHIBIT_MIGRATING,
        ];
        let barrier = Arc::new(Barrier::new(bits.len()));
        let mut handles = Vec::new();

        for &bit in &bits {
            let w = Arc::clone(&word);
            let b = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                b.wait();
                for _ in 0..1000 {
                    w.set_bit(bit);
                    assert!(w.has_bit(bit));
                    w.clear_bit(bit);
                }
                // Leave our dedicated bit set at the end to verify zero lost updates.
                w.set_bit(bit);
            }));
        }

        for h in handles {
            h.join().expect("inhibit worker panicked");
        }
        assert_eq!(word.load(), INHIBIT_RUNNABLE_MASK);
        assert!(!word.is_runnable_inhibit_clear());
    }

    #[test]
    fn tlb_shootdown_hw_broadcast_trusted_fast_path() {
        let state = TlbShootdownState::<8>::new(true);
        assert!(state.hw_broadcast_trusted());

        let (snaps, mask) = state.begin_broadcast(0, 0xFF);
        assert_eq!(snaps, [0u32; 8]);
        assert_eq!(mask, 0);
        for c in 0..8 {
            assert!(!state.is_req_pending(c));
        }
        assert_eq!(state.poll_wait_step(0, &snaps, mask), (true, false));
    }

    #[test]
    fn tlb_shootdown_software_bitmap_irq_ack_and_roll_quiesce() {
        let state = TlbShootdownState::<8>::new(false);
        assert!(!state.hw_broadcast_trusted());

        // Sender CPU 2 targets all 8 CPUs -> sender 2 excluded.
        let (snaps, mask) = state.begin_broadcast(2, 0xFF);
        assert_eq!(mask, 0xFF & !(1u64 << 2));
        assert!(!state.is_req_pending(2));
        for c in 0..8 {
            if c != 2 {
                assert!(state.is_req_pending(c));
            }
        }

        // Before all targets ack, poll_wait_step reports not yet acked.
        assert_eq!(state.poll_wait_step(2, &snaps, mask), (false, false));

        // Ack all remote CPUs one by one; completes only after the last target acks.
        let remotes = [0usize, 1, 3, 4, 5, 6, 7];
        for (idx, &c) in remotes.iter().enumerate() {
            state.irq_ack(c);
            assert!(!state.is_req_pending(c));
            assert_eq!(state.ack_count(c), 1);
            let (all_acked, did_self) = state.poll_wait_step(2, &snaps, mask);
            assert!(!did_self);
            assert_eq!(all_acked, idx + 1 == remotes.len());
        }

        // ASID roll_gen / quiesce_advance monotonic tracking.
        assert!(!state.needs_quiesce());
        let g1 = state.roll_gen_bump();
        let g2 = state.roll_gen_bump();
        assert_eq!(g1, 1);
        assert_eq!(g2, 2);
        assert!(state.needs_quiesce());
        state.quiesce_advance(g2);
        assert_eq!(state.quiesced_gen(), 2);
        assert!(!state.needs_quiesce());
        // Out-of-order older advance must not regress quiesced_gen.
        state.quiesce_advance(g1);
        assert_eq!(state.quiesced_gen(), 2);
    }

    #[test]
    fn tlb_shootdown_8_cpu_simultaneous_all_to_all_duel_zero_deadlock() {
        const CPUS: usize = 8;
        const ROUNDS: usize = 64;

        let state = Arc::new(TlbShootdownState::<CPUS>::new(false));
        let start_barrier = Arc::new(Barrier::new(CPUS));
        let duel_barrier = Arc::new(Barrier::new(CPUS));
        let end_barrier = Arc::new(Barrier::new(CPUS));
        let mut handles = Vec::new();

        for me in 0..CPUS {
            let st = Arc::clone(&state);
            let sb = Arc::clone(&start_barrier);
            let db = Arc::clone(&duel_barrier);
            let eb = Arc::clone(&end_barrier);
            handles.push(thread::spawn(move || {
                let mut self_resolves = 0usize;
                for _ in 0..ROUNDS {
                    sb.wait();
                    let (snaps, mask) = st.begin_broadcast(me, (1u64 << CPUS) - 1);
                    assert_eq!(mask, ((1u64 << CPUS) - 1) & !(1u64 << me));

                    // Synchronize all 8 CPUs inside the IRQ-disabled wait window:
                    // zero irq_ack calls occur — convergence relies 100% on inline self-resolve.
                    db.wait();
                    loop {
                        let (all_acked, did_self) = st.poll_wait_step(me, &snaps, mask);
                        if did_self {
                            self_resolves += 1;
                        }
                        if all_acked {
                            break;
                        }
                        thread::yield_now();
                    }
                    eb.wait();
                }
                self_resolves
            }));
        }

        for (cpu, h) in handles.into_iter().enumerate() {
            let self_resolves = h.join().expect("duel CPU thread panicked");
            assert_eq!(self_resolves, ROUNDS);
            assert_eq!(state.ack_count(cpu), ROUNDS as u32);
            assert!(!state.is_req_pending(cpu));
        }
    }

    #[test]
    fn tlb_shootdown_8_cpu_async_duel_with_irq_service() {
        const CPUS: usize = 8;
        const ROUNDS: usize = 64;

        let state = Arc::new(TlbShootdownState::<CPUS>::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        let start = Arc::new(Barrier::new(CPUS));
        let mut handles = Vec::new();

        for me in 0..CPUS {
            let st = Arc::clone(&state);
            let dn = Arc::clone(&done);
            let sb = Arc::clone(&start);
            handles.push(thread::spawn(move || {
                sb.wait();
                for _ in 0..ROUNDS {
                    let (snaps, mask) = st.begin_broadcast(me, (1u64 << CPUS) - 1);
                    loop {
                        let (all_acked, _) = st.poll_wait_step(me, &snaps, mask);
                        if all_acked {
                            break;
                        }
                        thread::yield_now();
                    }
                    // Simulate IRQ-enabled window between consecutive broadcasts.
                    if st.is_req_pending(me) {
                        st.irq_ack(me);
                    }
                }
                dn.fetch_add(1, Ordering::Release);
                // Keep servicing remote SGI #2 interrupts until all peer CPUs finish.
                while dn.load(Ordering::Acquire) < CPUS {
                    if st.is_req_pending(me) {
                        st.irq_ack(me);
                    }
                    thread::yield_now();
                }
            }));
        }

        for h in handles {
            h.join().expect("async shootdown CPU thread panicked");
        }
        for cpu in 0..CPUS {
            assert!(state.ack_count(cpu) >= 1);
        }
    }
}
