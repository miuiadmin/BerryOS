//! Vmar（地址区间，`内存管理设计.md` §3；2b-3）。
//!
//! root Vmar 覆盖整个用户低半 VA `[0x1000, USER_VA_TOP)`（页 0 留 NULL 解引用
//! 保卫）；`map` 即填用户页表（walk L1→L2→L3、缺中间表按需建帧），`unmap`/
//! `protect` 改叶 + 按 ASID 失效（用户叶 nG=1，`tlbi aside1is` 可达）。
//! `allocate` 切子 Vmar（共享表根/ASID，管辖界收窄——Zircon `zx_vmar_allocate`
//! 语义；v1 用绝对 VA，Phase 3 syscall 层再折 offset 语义）。
//!
//! 区间记账：本 Vmar 直接管辖的 `regions` 线性表（v1 区域个位数；子 Vmar 的
//! 预留在父表登记，防父越子映射）。ASLR 随机化（§3）留 v2（需 RNG）。
//! 预留解除留 v2（`allocate` 登记的 `Reserved` 区间不随子 Vmar 销毁回收）。
//!
//! 页表帧回收（K1a，叠在帧归还刀 4b3a6afc 上的增量刀）：地址空间死亡后，L1
//! 根帧与 L2/L3 中间表帧归还伙伴分配器——此前根 Vmar 死亡只清叶放号，表树
//! 帧永不还（每次进程退出漏约 8 页，退出路径上最后一笔无界泄漏）。树级事实
//! （根帧、属主 ASID、死亡门、中间帧账本）收在堆对象 [`PtTree`]，root 与全部
//! 子 Vmar 经树句柄 [`TreeRef`] 共持（手写强计数 `PtTree::strong`，KL 窗内串行
//! 维护——`ObjRef::refs` 同款口径；建树走可失败装箱 `heap::try_box`，堆 OOM
//! 折 `NoMem` 而非内核停机）。归还不变量（逐条自证）：
//!
//! - I1 表帧只在树已死且本 Vmar 是树的末持有者（Drop 体内读
//!   `strong == 1`）时归还。自证：强计数在本 Vmar 的 Drop 体**末尾**（KL 窗
//!   内、全部归还判定之后）才递减，故读得 1 即「无第二个 Vmar 处于存活或
//!   Drop 进行中」——一切树访问者（map/unmap/protect/supply_page/子 Drop）
//!   都以某个 Vmar 为载体，此刻全数不在场。
//! - I2 归还前整树已清零且已 `dsb ish` 加按 ASID 失效。自证：清零、屏障、
//!   广播与置 `dead` 同在根 Drop 的同一个 PT 锁窗内，账本只在 `dead` 为真
//!   之后才被移出；子末持有者取同一把 PT 锁后读到 `dead`，即晚于根的整个
//!   窗。此后任何走查只遇无效描述符。
//! - I3 归还时没有任何核的 TTBR0 指向本树：判据是 `hal::active_cpu_asids()`
//!   里没有一项等于本树 ASID（ASID 未放，号与树一一对应；该镜像写在本核
//!   TTBR0 切换的 `isb` 之后——见 `mmu.rs` `activate_ttbr0_regs`——读者见
//!   某号即该核硬件确已在该号的表上）。本核由根 Drop 的「本核脱离」保证；
//!   他核由生命周期保证：能在本树上运行的任务都钉着 Process、Process 钉着
//!   root Vmar，末持有者 Drop 时这样的任务已不存在，且异步路的切走在其 KL
//!   窗内先于 flush 取 KL（KL 序）。
//! - I4 不满足 I3 就进延迟队列 [`PT_DEAD_TREES`]，由排水点重判；Drop 在 KL
//!   与 PT 锁窗内，绝不带锁自旋等待。
//! - I5 `free_asid` 与还帧同点（[`pt_tree_release`]），放号恰一次：调用者
//!   只有末持有者的 Drop 与排水点对同一棵树的出队，槽出队即清、
//!   [`PtTree::released`] 闩防重入。
//! - I6 归还只在 Vmar 的 Drop（末持有者语境）与排水点
//!   （[`pt_dead_trees_sweep`]：`ht_drain_flush_bounded` 的 KL 窗开头——idle、
//!   yield、tick 与派发尾小拍四个调用点都经它——与每个 Vmar 的 Drop 尾）发生。
//!
//! 孤儿表重扫（跨表生命周期倒挂的零泄漏闭合，2026-11-24）：`Vmar::Drop`
//! 清账步之后与 `unmap` 的 untrack 之后各调一次 `handle::orphan_rescan`
//! ——表主先死时仍被映射的 VMO 令牌进了 `handle.rs` 孤儿表，等的就是本
//! Vmar 把它的映射计数收回的这一刻；重扫放行后 `Vmo::Drop` 还帧。
//!
//! SMP（S-4 4-2）：写者（map/unmap/protect）全程持 per-AS PT 锁（键 =
//! ASID，见 [`PT_LOCKS`]）；读者（syscall copy 链经 [`walk_leaf`]）由调用
//! 方同窗持锁（walk+copy 同窗铁律，判例 §A113）。跨核改叶后 `broadcast()`
//! 发 SGI #2 广播（非阻塞；回执等待在 SVC 派发尾，见 HAL `tlbshoot`）。
//!
//! 帧的来路（裸版与锁版孪生）：出帧的 `new_root` 与 `map` 各有一份锁版孪生
//! `new_root_global`、`map_global`，页供给只有锁版 `supply_page_global`。各版
//! 共用同一份私有实现，只是 `FrameSrc` 不同——裸版由调用方传入帧分配器的
//! 可变引用，调用方保证帧分配器在此期间被串行（现役调用者都是单线程 boot
//! 窗或 ktest）；锁版经第 5 层 `ALLOC_LOCK` 的锁内取口出帧。运行期路径
//! （系统调用、缺页探针）一律走锁版。建出的中间表帧经 [`next_table`] 入
//! [`PtTree`] 的账本，与来路无关。
//!
//! 全 API 返回 `Result`（syscall 边界无 panic 纪律）。

use crate::vmo::{zero_frame, zero_frame_global, Vmo};
use alloc::boxed::Box;
use alloc::vec::Vec;
use berry_hal_aarch64 as hal;
use berry_mm::frame::FrameAllocator;
use berry_mm::va::{phys_to_virt, PAGE_SHIFT, PAGE_SIZE};
// W3-Q17：槽位/区间判定律单源迁 berry-vslotface（host 钉板）——本文件
// check_slot/find_exact/find_mapped/demand_index 壳化消费。
use berry_vslotface::droot;
use berry_vslotface::{aligned_nonzero, bounds_end, overlaps, SlotError, SlotKind, SlotRegion, SlotView};
use core::cell::{Cell, UnsafeCell};
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};

/// 用户 VA 上界：T0SZ=25 → TTBR0 区 = `[0, 2^39)`。
pub const USER_VA_TOP: usize = 1 << 39;

/// 每级表项数（4KiB 表 / 8 字节）与索引掩码。
const IDX_MASK: usize = 0x1ff;
/// 一张页表帧的槽位数（整树清零按此逐槽写 0）。
const PTES: usize = IDX_MASK + 1;
/// 表描述符 bit[1]（block 此位=0；用户树中间层只可能出现表描述符）。
const TABLE_BIT: u64 = 1 << 1;
/// 描述符里的输出地址掩码（bits[47:12]；PA < 4GiB 绰绰有余）。
const ADDR_MASK: u64 = 0x0000_FFFF_FFFF_F000;
/// AP 字段（bits[7:6]）掩码——protect 改权用。
const AP_MASK: u64 = 0b11 << 6;

// ---- 用户页的 PoU 指令缓存同步（取指一致性）----

/// 取证开关：`true` = 关掉用户页的 PoU 指令缓存同步。只由 fw_cfg 具名键
/// `opt/berry/noicsync` 在 boot 时置位，给「同一份二进制、只去掉修复」的
/// 突变体对照用（停摆率与 ktest 的红绿都靠它成对读数）；生产靴缺席 = 同步恒在。
static ICACHE_SYNC_OFF: AtomicBool = AtomicBool::new(false);

/// 置取证开关（见 [`ICACHE_SYNC_OFF`]；boot 单线程窗调一次）。
pub(crate) fn set_icache_sync_off(v: bool) {
    ICACHE_SYNC_OFF.store(v, Ordering::Relaxed);
}

/// 读取证开关（门控自证行与 ktest 用）。
pub(crate) fn icache_sync_off() -> bool {
    ICACHE_SYNC_OFF.load(Ordering::Relaxed)
}

/// 用户页装进地址空间之前（或已装页被内核改写之后）的 PoU 指令/数据缓存同步：
/// 对后备物理页 `pa` 调 HAL `sync_icache_pou`（`CTR_EL0.IDC=0` 时 `dc cvau`
/// 推到 PoU、`DIC=0` 时 `ic ivau`，位由硬件自报）。
///
/// 为什么必须做：内核经直映写用户页时 I-cache 不随 D 侧写一致。帧分配器
/// 归还再分出的帧不保证干净——前一个主把这一帧当代码页执行过，行里留着的
/// 就是它的指令；新主（下一个子任务）在同一帧上装入自己的代码，页表与
/// TLB 都对，取指却拿到旧行，于是沿自己的控制流执行到别人的字节里（hvf
/// 实测：子任务在自己的地址空间里、于前一个子执行过的页上取到前一个子的
/// 指令）。用户页一律不带 UXN（可执行），所以装页即按代码页对待。
/// tcg 没有独立的指令缓存模型，这个形只在真硬件（hvf）上出。
pub(crate) fn icache_sync_page(pa: usize) {
    if ICACHE_SYNC_OFF.load(Ordering::Relaxed) {
        return;
    }
    hal::sync_icache_pou(phys_to_virt(pa), PAGE_SIZE);
}

// ---- per-AS 页表条带自旋锁（S-4 4-2；#62 Lock-Model Wave 2 升维）----

/// per-AS 页表条带锁桶数（2 的幂，用于位掩码 O(1) 取模路由）。
///
/// 1024 桶 × 64B（缓存行对齐的公平 FIFO Ticket [`berry_hal_aarch64::kern_lock::TicketSpinLock`]）=
/// **精确 64 KiB BSS**，与旧 `[AtomicBool; 0x1_0000]` 足迹完全一致（零额外 RAM，
/// BSS 全零不占镜像体积），同时根除多核（8-16 核）场景下的两处扩展瓶颈：
/// - **零跨进程伪共享**：旧 1 字节数组将 64 个连续 ASID 挤入同一 64B 缓存行，
///   跨核并发缺页/`vmar_map`/拷贝导致缓存行乒乓；条带化后每个桶独占 64B 缓存行，
///   连续 1024 个活跃 ASID 零冲突（远超 BerryOS 64 进程上限，实务零碰撞）；
/// - **异构核严格 FIFO 公平**：公平 Ticket 队列替代非公平 TTAS `AtomicBool`，
///   消除 Prime/Big 核在并发缺页与 `vmar_map` 下对 Little 核的饥饿，自旋期仅读
///   `serving` 零总线写流量。
const PT_LOCK_BUCKETS: usize = 1024;
const PT_LOCK_MASK: usize = PT_LOCK_BUCKETS - 1;

const _: () = assert!(PT_LOCK_BUCKETS.is_power_of_two());
const _: () = assert!(PT_LOCK_BUCKETS <= u16::MAX as usize);
const _: () = assert!(core::mem::align_of::<berry_hal_aarch64::kern_lock::TicketSpinLock>() == 64);
const _: () = assert!(core::mem::size_of::<berry_hal_aarch64::kern_lock::TicketSpinLock>() == 64);
const _: () = assert!(
    core::mem::size_of::<[berry_hal_aarch64::kern_lock::TicketSpinLock; PT_LOCK_BUCKETS]>() == 64 * 1024
);

/// ASID → 条带桶下标（`O(1)` 位掩码映射）。
#[inline]
const fn pt_lock_bucket(asid: u16) -> usize {
    (asid as usize) & PT_LOCK_MASK
}

/// 锁键 = ASID（经 [`pt_lock_bucket`] 路由至 1024 桶 64B 对齐公平 FIFO Ticket
/// 条带锁表）：写者（map/unmap/protect/allocate/supply/Drop）持 `self.asid`，
/// 读者（syscall copy 链、`prefault::peek_u64`、`selftrap_retsite`）持
/// `hal::current_asid()`（与 `current_ttbr0_pa` 同一 TTBR0 读点 = 同窗一致键——
/// walk_leaf 无对象句柄，键控解析闭合此缺口）。子 Vmar 经共享 asid 天然共享同桶
/// 同锁（同树同锁）。ASID 回卷或相隔 1024 的号落入同桶 = 仅过串行化（互斥语义
/// 不破；回卷世代精确隔离 = 4-3 领地）。ASID 0（内核空表）永不取锁——空表无
/// 用户叶、无写者。
///
/// 层位：KL/表之右、分配器之上（§3.1：写者 PT 嵌 KL 窗取放 = §A108 过渡
/// 态合法；map 建中间表出帧 = PT 锁内取第 5 层 `ALLOC_LOCK`，PT(4) →
/// ALLOC(5) 正序——锁版孪生即此链，`ALLOC_LOCK` 只在出帧瞬间持有）。
/// **不进 HELD 位图、不绑 CURRENT**（§A113 三位说谎面）。
static PT_LOCKS: [berry_hal_aarch64::kern_lock::TicketSpinLock; PT_LOCK_BUCKETS] =
    [const { berry_hal_aarch64::kern_lock::TicketSpinLock::new() }; PT_LOCK_BUCKETS];

/// PT 锁 RAII 守卫：Drop 放锁。map 中途回滚臂等多出口路径零漏放（no_std
/// 无 unwind、panic=halt，Drop 只走正常控制流）。内嵌 `PhantomData<*const ()>`
/// 强制 `!Send`，防持锁守卫跨核移交。
#[must_use = "PtGuard 离开作用域立即释放页表锁，必须绑定至具名变量"]
pub(crate) struct PtGuard {
    bucket: u16,
    _not_send: core::marker::PhantomData<*const ()>,
}

impl Drop for PtGuard {
    #[inline]
    fn drop(&mut self) {
        // G3-3 lockdep（g3-3c）：物理放点记账——集中本 Drop 覆盖全树一切
        // PT 放点（RAII 单出口）；feature 关 = 编译消除。
        #[cfg(feature = "lockdep")]
        hal::lockdep::release(hal::lockdep::CLASS_PT);
        PT_LOCKS[self.bucket as usize].release();
    }
}

/// 取本 AS PT 锁（64B 缓存行对齐公平 FIFO Ticket 条带锁）。无环论证（SMP-S4
/// 草案 §3.2）：持有者**可被断但有界**——SVC 多数号全程 IRQ 屏蔽（g3-1c-2 起唯
/// send/recv 拷贝窗局部解蔽：持有者可被窗内 tick/RX/SGI 打断，但段计数 >0 禁切
/// + handler 体有界 → 断有界 → 等待者最终必得）；**铁律：窗内可达 IRQ handler
/// 禁取 PT 锁**——持有者被断期间同核自旋等不可运行者 = 硬死锁（今日零触达；新源
/// 先过审计，雷册 §A126 追记二）。PT 恒在 KL 窗内取放（全系统单一嵌套向，无反转面）。
/// boot/ktest 直调路径同样 DAIF 屏蔽。
/// 读者例外（K-7）：`prefault::peek_u64` 在 SVC 入口、零 KL 持有态下短持本 AS PT 锁做同窗界检与 8 字节读——SVC 入口 DAIF 全屏蔽、窗内不等任何锁，与持 KL 等同 AS PT 的写者只是先后关系不是环；窗在下一次 `dpg::supply_or_wait` 取 KL 之前已放，持有集里从不与 KL 同在。
#[inline]
fn pt_lock(asid: u16) -> PtGuard {
    // G3-3 lockdep（g3-3c）：物理取点记账——集中本函数 + PtGuard::drop 一对
    // 位点即覆盖全树物理取点（写者经 self.asid 直达 + 读者经 pt_lock_current
    // 汇聚于此）；feature 关 = 编译消除。
    // 重入检粒度与条带安全前提：全树无「持 A 槽再取 B 槽」嵌套形态（已穷举审计
    // vmar.rs / syscall.rs / prefault.rs / user.rs，另见 lockdep.rs CLASS_PT 注）
    // ——单类号无假阳性面，1024 桶条带亦零同桶自死锁面；若未来出现跨 ASID 双持
    // 路径，须按升序桶号去重取锁并扩展 lockdep 粒度。
    #[cfg(feature = "lockdep")]
    hal::lockdep::acquire(hal::lockdep::CLASS_PT);
    let bucket = pt_lock_bucket(asid);
    PT_LOCKS[bucket].acquire();
    PtGuard {
        bucket: bucket as u16,
        _not_send: core::marker::PhantomData,
    }
}

/// 读者侧入口（syscall.rs copy_* 链 EL0 路）：锁**当前** AS——`access_ok`
/// 走查与 copy store 同窗（§A113 walk+copy 同窗铁律）。EL1 路（ktest 静态
/// 缓冲）不取：高半直映无用户表。
#[inline]
pub(crate) fn pt_lock_current() -> PtGuard {
    pt_lock(hal::current_asid())
}

/// 映射权限（v1 三档 + W3-Q106 vDSO 四档 + Wave 0 W0-6b EL0 W^X `UserRx`）：
/// - `Rw`/`Ro`：EL1 专用（AP=00/10）；
/// - `UserRw`：EL0/EL1 读写 + `PXN`（硬 SMEP）；
/// - `UserRx`：EL0/EL1 只读 + 可执行 + `PXN`（硬件 W^X 代码段）；
/// - `UserRo`：EL0/EL1 只读 + `PXN | UXN`（vDSO/系统字库等双禁执行数据页）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Perm {
    Rw,
    Ro,
    UserRw,
    UserRx,
    UserRo,
}

impl Perm {
    /// 叶权限位（AP + Wave 0 W0-6a/W0-6b 硬件 SMEP/NX/W^X）：
    /// - `UserRw`：EL0/EL1 读写 + `PXN`（硬禁止 EL1 取指执行用户页，SMEP）；
    /// - `UserRx`：EL0/EL1 只读 + `PXN`（EL0 可执行、不可写，严格 W^X）；
    /// - `UserRo`：EL0/EL1 只读 + `PXN | UXN`（vDSO/系统字库等只读数据页双禁执行）；
    /// - `Rw`/`Ro`：EL1 专用（ktest `test_icache_page` 等测试面保留）。
    const fn ap(self) -> u64 {
        match self {
            Perm::Rw => 0,
            Perm::Ro => hal::AP_RO,
            Perm::UserRw => hal::AP_USER_RW | hal::PXN,
            Perm::UserRx => hal::AP_USER_RO | hal::PXN,
            Perm::UserRo => hal::AP_USER_RO | hal::PXN | hal::UXN,
        }
    }

    /// 是否允许取指执行（只读数据页 `UserRo` 置 `PXN | UXN`，免付 PoU I-cache 同步）。
    #[inline]
    fn may_exec(self) -> bool {
        !matches!(self, Perm::UserRo)
    }
}

/// Vmar 错误。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum VmarError {
    /// VA/offset/len 未页对齐。
    Unaligned,
    /// 越出本 Vmar 管辖界；或（map/map_demand 两路同律）`vmo_offset+len` 溢出、
    /// 越出 VMO 容量（`Vmo::size` 页取整容量——映射到取整后的页算界内）。
    /// VMO 侧越界**先于一切填叶副作用**（不建中间表/不写叶/不登记区间），
    /// 与界内页未提交的 [`VmarError::VmoNotCommitted`] 分家（K7）。
    OutOfBounds,
    /// 与已映射区间/子 Vmar 预留重叠。
    Overlap,
    /// unmap/protect 找不到精确匹配的已映射区间。
    NotMapped,
    /// VMO 覆盖的**界内**页未全部 commit（eager 映射面先查后填；demand VMO
    /// 另走 map_demand 不经此门——G4-1 起）。`off+len` 越出 VMO 容量不落本
    /// 变体——另报 [`VmarError::OutOfBounds`]（越界与未提交分家，K7）。
    VmoNotCommitted,
    /// 帧分配器无空闲页（建中间表/提交页）。
    NoFrames,
    /// regions Vec 预留失败（堆 OOM）。allocate/map 的 `regions.push` try 化
    /// （3b3 审查 H2）：push 增长 OOM 曾是 abort 点（EL0 经 vmar_map/allocate
    /// 可触发，违 ABI §8.0）；预留前置到一切副作用之前，失败时零残留。
    NoMem,
    /// 所属表树已死（根 Vmar 已销毁——页表帧回收刀的死亡门）。子 Vmar 可经
    /// 句柄表活过根，此后它对共享树的一切写操作（map/map_demand/unmap/
    /// protect/allocate/supply_page）在 PT 锁窗内首读 `dead` 即拒：树已整树
    /// 清零、帧进入归还流程，写者再落笔即触碰可能已易主的帧。零副作用。
    Dead,
}

/// 区间登记项。
struct Region {
    start: usize,
    len: usize,
    kind: RegionKind,
    /// `Mapped`/`Demand`：指向关联的 Vmo（`map`/`map_demand` 经 `&mut`
    /// 传入）。**指针有效性依托三条政策**：handle 表路径 close/replace 对
    /// 映射中 **或 demand 登记中** VMO 拒 -EBUSY（判据
    /// `any_mapped() || demand_mapped()`——demand 分量 = G4-2 修批 P0-1
    /// 面 a/c：未供给页 mapcnt 恒 0 而指针已活，独立钉住）；表主已死的
    /// drain 与通道终局排空对同判据的独体 VMO **不递减**，把那一枚引用令牌
    /// 移交 `handle.rs` 孤儿表——对象不先于区间死：孤儿表只在
    /// [`crate::handle::orphan_rescan`] 判得「未映射且未 demand 登记且
    /// refs==1」时才 release，而每一次 untrack（[`Vmar::unmap`]、本类型的
    /// `Drop`）之后紧跟一次重扫（2026-11-24 起取代「整对象随死表泄漏」）；
    /// boot/ktest 直构对象由调用方保证生存期（v1 泄漏持有——见 `user.rs`）。
    ///
    /// **第四条（地址恒定，2026-11-22 帧归还刀 UAF 判例立法）**：上述三
    /// 条保「VMO 不先于 Region 死」，但 Rust 对 `Vmo` 无地址稳定保证——
    /// 栈局部映射后随构造/返回**移动**，指针即悬空而对象仍活。旧 `Drop`
    /// 不解引用 Mapped 区间故无害；帧归还刀起 `Drop` 清账解引用一切非
    /// null `r.vmo`，悬空实崩（ktest `test_aspace` a/b 栈 Drop：
    /// `untrack_map` 读死帧垃圾当 `slots.ptr`，FAR=测试常量 `MAGIC_A`）
    /// 。故契约升格：**被映射的 Vmo 在区间生存期内不得移动地址**——handle
    /// 表 Box / 属主 `Box<Vmo>`（`aspace.rs` MiniAspace、`user.rs`
    /// UserProcess，2026-11-22 修形）/ `Box::leak`（dpg.rs init 先例）/
    /// static（vdso）四形合法；「栈局部映射再移入结构体」禁形。
    /// `Reserved` 恒 null。
    vmo: *mut Vmo,
    /// `Mapped`：本区间对应 VMO 内偏移（unmap 回调映射计数用）。
    vmo_off: usize,
}

/// W3-Q17：Region 切片只读投影（判定律表抽象单点装配——newtype 过
/// orphan rule，零拷贝纯转发）。
struct RegionSlots<'a>(&'a [Region]);

impl SlotView for RegionSlots<'_> {
    fn slot_len(&self) -> usize {
        self.0.len()
    }
    fn slot_get(&self, i: usize) -> SlotRegion {
        let r = &self.0[i];
        SlotRegion {
            start: r.start,
            len: r.len,
            kind: match r.kind {
                RegionKind::Mapped(_) => SlotKind::Mapped,
                RegionKind::Demand(_) => SlotKind::Demand,
                RegionKind::Reserved => SlotKind::Reserved,
            },
        }
    }
}

/// W3-Q17：判定错误投影 → VmarError（四态一一对应）。
fn slot_err(e: SlotError) -> VmarError {
    match e {
        SlotError::Unaligned => VmarError::Unaligned,
        SlotError::OutOfBounds => VmarError::OutOfBounds,
        SlotError::Overlap => VmarError::Overlap,
        SlotError::NotMapped => VmarError::NotMapped,
    }
}

/// `Mapped` 带权限是为 Phase 3 `query`（§3 操作之一）留数据；v1 无读取点。
#[allow(dead_code)]
enum RegionKind {
    /// 已映射（带权限——protect 改写）。
    Mapped(Perm),
    /// 子 Vmar 预留（allocate 占位，禁止父直接映射）。
    Reserved,
    /// 按需映射（G4-1）：登记区间不填叶——首触缺页走 fault 探针 → pager
    /// 协议逐页供给（`supply_page_global` 填叶后该页与 `Mapped` 同形）。带权限 =
    /// 供给时叶 AP 位来源。unmap 收割（供给页清叶 + untrack，未供给页天然
    /// 零动作）；protect 对 demand 区间 v1 拒（`NotMapped`——混合供给态的
    /// 语义留 G4-2 后裁）。
    Demand(Perm),
}

/// 页表树（页表帧回收刀）：一棵用户页表树的树级事实——L1 根帧、属主 ASID、
/// 死亡门与中间表帧账本。root 与全部子 Vmar 经 [`TreeRef`] 共持同一对象
/// （子由 [`Vmar::allocate`] 增计数），故子 Vmar 不可能活过树对象本身；表帧
/// 只在末持有者的 `Drop` 或排水点归还（不变量见模块头 I1 到 I6）。
struct PtTree {
    /// 树句柄数（手写强计数）。**只在 KL 窗内读写**：`new_root` 置 1、
    /// `allocate` 加一、`Vmar::drop` 末尾减一——三个写点全在 KL 窗（SVC 类
    /// KL 在身，boot/ktest 直构经 `Vmar::drop` 的 irqsave 守卫取），与 `ObjRef::refs` 同款
    /// 的 KL 串行口径，故非原子。
    strong: usize,
    /// L1 根帧 PA（= 各 Vmar 的 `l1_pa`；账本只记 L2/L3 中间帧，L1 单列）。
    l1_pa: usize,
    /// 树属主 ASID（树级权威值；`Vmar::asid` 是构造期同值拷贝，调用点零
    /// 扰动）。末持有者把归还事实移出树对象时置 0（[`PtTree::handoff_dead`]）
    /// ——此后树级读到的恒是「号已不属于本树」。
    asid: Cell<u16>,
    /// 死亡门：根 Vmar 的 Drop 在 PT 锁窗内置位（与整树清零、屏障同窗）；
    /// 一切经 PT 锁窗写树的入口取锁后首读。
    dead: AtomicBool,
    /// 中间表帧 PA 账本（L2/L3，建表时入账）。**只在 PT 锁窗内访问**
    /// （`PT_LOCKS[pt_lock_bucket(asid)]`）：建表方 `next_table`（map/supply_page）、根 Drop
    /// 的整树清零与账本移出、只读口 `table_frames` 全在此窗，串行化由该锁
    /// 承担——故用 `UnsafeCell` 加手写串行化说明，不引入 `RefCell` 的运行
    /// 期借用检查 panic 面（syscall 边界与 Drop 路径无 panic 纪律）。
    tables: UnsafeCell<Vec<usize>>,
    /// 归还闩（防双还，I5）：末持有者判定成立时 `swap` 取闩，已置即不再进入
    /// 归还判定。同一棵树两次进入末持有者判定在构造上不可达（末持有者只有
    /// 一个），本闩是纵深防御——双还会把同一帧两次交回伙伴分配器，闩把该
    /// 缺陷折成泄漏而非元数据腐化。
    released: AtomicBool,
}

/// 树句柄（页表帧回收刀）：指向堆上的 [`PtTree`]，带一枚强计数。计数在
/// `PtTree::strong`，由 [`Vmar::new_root`]、[`Vmar::allocate`] 与
/// [`Vmar::drop`] 在 KL 窗内手工维护；**不实现 `Drop`**——释放时机由
/// `Vmar::drop` 显式掌握（必须在全部归还判定之后、KL 窗内）。经 `Deref`
/// 透传树字段，故 `self.tree.dead` 等读法与字段直读同形。
#[derive(Clone, Copy)]
struct TreeRef(core::ptr::NonNull<PtTree>);

impl TreeRef {
    /// 是否末持有者（强计数为 1）。KL 窗内读。
    fn is_last(&self) -> bool {
        self.strong == 1
    }

    /// 再取一枚句柄（`allocate` 切子）。KL 窗内调。
    fn share(&self) -> TreeRef {
        // SAFETY: 树对象由在役句柄保活（self 即一枚）；KL 窗内独占写计数。
        unsafe { (*self.0.as_ptr()).strong += 1 };
        TreeRef(self.0)
    }

    /// 放一枚句柄（按值消费——同枚句柄不可能放两次）：末枚即原地析构树对象
    /// 并收回堆块。KL 窗内调。
    fn release(self) {
        // SAFETY: 同上；减到 0 时本句柄是最后一枚，此后无人再触树对象——
        // `Box::from_raw` 收回 `heap::try_box` 装出的那块（同一全局分配器、
        // 同一 `Layout::for_value` 布局）。
        unsafe {
            let p = self.0.as_ptr();
            (*p).strong -= 1;
            if (*p).strong == 0 {
                drop(Box::from_raw(p));
            }
        }
    }
}

impl core::ops::Deref for TreeRef {
    type Target = PtTree;

    fn deref(&self) -> &PtTree {
        // SAFETY: 树对象由在役句柄保活（self 即一枚）。
        unsafe { self.0.as_ref() }
    }
}

impl PtTree {
    /// 把归还事实移出树对象（末持有者 Drop 的 PT 锁窗内调用；账本由调用方
    /// 先行整体移出后传入）：交出根帧与号，并**把号置 0**——移交之后树对象
    /// 不再持号。延迟路径下树对象先于实际归还析构，置 0 的意义是「树级永
    /// 不在号已移交后再以旧号自证」；I3 判据对 0 号恒答钉着（见
    /// [`pt_tree_asid_pinned`]），误经树对象重入归还判定只会泄漏不会误还。
    fn handoff_dead(&self, tables: Vec<usize>) -> DeadTree {
        DeadTree {
            l1_pa: self.l1_pa,
            asid: self.asid.replace(0),
            tables,
        }
    }

    /// 整树清零（PT 锁窗内、根 Drop 调用，先于一切帧归还）：账本每张表与
    /// L1 各 512 槽写 0——此后任何走查只遇无效描述符。调用方负责其后的
    /// `dsb ish` 与按号失效（I2）。
    fn zero_all(&self) {
        // SAFETY: 调用方持本树 PT 锁——账本唯一访问窗。
        let tables = unsafe { &*self.tables.get() };
        for &pa in tables.iter() {
            // SAFETY: 表帧属本树独占且仍在本树账上（未归还）；512 槽恰一帧。
            unsafe { zero_table(pa) };
        }
        // SAFETY: L1 根帧同上。
        unsafe { zero_table(self.l1_pa) };
    }
}

/// 把一张页表帧的 512 槽清零（volatile 逐槽写——与填表侧 `write_volatile`
/// 同口径，防编译器折叠或重排）。
///
/// # Safety
/// `pa` 须为本树独占且尚未归还的页表帧 PA。
unsafe fn zero_table(pa: usize) {
    let base = table_base(pa);
    for i in 0..PTES {
        // SAFETY: 基指针落在 4KiB 帧内，偏移 i < 512 不越帧。
        unsafe { base.add(i).write_volatile(0) };
    }
}

/// 地址区间对象。root 与子 Vmar 同构（子共享表根/ASID，base/len 收窄）。
pub struct Vmar {
    /// 页表根（L1）PA——TTBR0 写入值。与 `tree.l1_pa` 同值（构造期拷贝，
    /// 调用点零扰动）；表树所有权在 `tree`。
    l1_pa: usize,
    /// 本 AS ASID（表树属主号；与 `tree.asid` 同值）。
    asid: u16,
    /// 管辖 VA 下界（root = 0x1000：页 0 留 NULL 保卫）。
    base: usize,
    /// 管辖长度（字节）。
    len: usize,
    /// 直接管辖的区间（线性表；重叠检查 O(n)，v1 区域个位数）。
    regions: Vec<Region>,
    /// 表树属主标记（帧归还刀件 A ④）：`new_root` 置 true、`allocate` 切子
    /// 置 false——子 Vmar 共享父 `l1_pa`/`asid`，**无条件 free_asid 会放掉
    /// 活根的号**（子先死放号 → 根仍在用 → 同号新 AS 复用 = TLB 隔离击穿）
    /// ，故拆树步（置 `dead`、本核脱离、整树清零）与 ASID 归还判定的入口
    /// 只由根或末持有者执行（见 [`Drop`]）。
    is_root: bool,
    /// 共享表树句柄（页表帧回收刀）：root 与全部子 Vmar 共持，末持有者负责
    /// 归还表帧与 ASID；本 Vmar 的 Drop 末尾放掉这一枚。
    tree: TreeRef,
}

/// 裸版与锁版孪生共用的取帧口：两版共用一份私有实现，只有出帧的来路不同。
/// `Bare` 持调用方传入的帧分配器可变引用——不取 `ALLOC_LOCK`，调用方须保证
/// 帧分配器在此期间被串行（现役调用者都是单线程 boot 窗或 ktest::run 里的同步样本）；`Locked`
/// 经第 5 层 `ALLOC_LOCK` 的锁内取口（[`zero_frame_global`] 与
/// [`Vmo::commit_global`]）——锁只在出帧瞬间持有，清零与落账在锁窗外，
/// 运行期路径一律走它。
enum FrameSrc<'a, 'f> {
    Bare(&'a mut FrameAllocator<'f>),
    Locked,
}

impl FrameSrc<'_, '_> {
    /// 出一页清零帧，返回 PA；帧耗尽折 [`VmarError::NoFrames`]。
    fn zero(&mut self) -> Result<usize, VmarError> {
        match self {
            FrameSrc::Bare(fa) => zero_frame(fa).map_err(|_| VmarError::NoFrames),
            FrameSrc::Locked => zero_frame_global().map_err(|_| VmarError::NoFrames),
        }
    }

}

impl Vmar {
    /// 建 root Vmar：出一帧清零作 L1 表根。ASID 由调用方分配（`aspace::alloc_asid`）。
    /// 帧耗尽返 [`VmarError::NoFrames`]、树对象装箱失败返 [`VmarError::NoMem`]
    /// （后者先还 L1 帧，零残留）——boot/ktest 可信调用方 `.expect`；EL0 路径
    /// （`sys_process_create`，走锁版孪生 [`Self::new_root_global`]）折 -ENOMEM
    /// （3b3 审查 H1：expect 曾是 EL0 可触发的内核停机点，违 ABI §8.0「永不
    /// panic」）。本函数的帧由调用方传入的引用出、不取 `ALLOC_LOCK`——调用语境
    /// 须是单线程 boot 窗（`UserProcess::build`）或 ktest::run 里的同步样本；
    /// ktest.rs 运行期样本区（装臂之后才以任务身份跑的样本）走锁版孪生。
    pub fn new_root(fa: &mut FrameAllocator, asid: u16) -> Result<Self, VmarError> {
        Self::new_root_impl(&mut FrameSrc::Bare(fa), asid)
    }

    /// [`Self::new_root`] 的锁版孪生：语义与错误集同 `new_root`，表根帧经第 5 层
    /// `ALLOC_LOCK` 取出（只在出帧瞬间持锁，清零在锁外）；树对象的装箱在该锁窗
    /// 之外。
    pub fn new_root_global(asid: u16) -> Result<Self, VmarError> {
        Self::new_root_impl(&mut FrameSrc::Locked, asid)
    }

    /// `new_root` 与 `new_root_global` 的共用实现（帧只经 `src` 取）。
    fn new_root_impl(src: &mut FrameSrc<'_, '_>, asid: u16) -> Result<Self, VmarError> {
        let l1_pa = src.zero()?;
        // 树对象 try 化：堆分配失败须还 L1 帧，否则每次堆 OOM 漏一帧。
        // `heap::try_box` 是仓内可失败装箱件（`Box::try_new` 锁 allocator_api；
        // `Arc::from(Box)` 的二次分配不可失败、OOM 即停机，故不用 Arc）——盒子
        // 泄漏成裸指针，由 TreeRef 的强计数接管，零第二次分配。
        let tree = match crate::heap::try_box(PtTree {
            strong: 1,
            l1_pa,
            asid: Cell::new(asid),
            dead: AtomicBool::new(false),
            tables: UnsafeCell::new(Vec::new()),
            released: AtomicBool::new(false),
        }) {
            Some(b) => TreeRef(core::ptr::NonNull::from(Box::leak(b))),
            None => {
                free_pt_frames(&[l1_pa]);
                return Err(VmarError::NoMem);
            }
        };
        Ok(Self {
            l1_pa,
            asid,
            base: PAGE_SIZE,
            len: USER_VA_TOP - PAGE_SIZE,
            regions: Vec::new(),
            is_root: true,
            tree,
        })
    }

    /// 表根 PA（`Task::ttbr0` / 激活用）。
    pub fn ttbr0_pa(&self) -> usize {
        self.l1_pa
    }

    /// ASID。
    pub fn asid(&self) -> u16 {
        self.asid
    }

    /// 表树的中间表帧数（L2/L3 账本长度；L1 不计）。PT 锁窗内读——ktest 对拍
    /// 与诊断只读口。
    pub fn table_frames(&self) -> usize {
        let _pt = pt_lock(self.asid);
        // SAFETY: PT 锁窗内——账本唯一访问窗。
        unsafe { (*self.tree.tables.get()).len() }
    }

    /// 激活本 AS（TTBR0+CONTEXTIDR+按号失效，见 HAL）。
    pub fn activate(&self) {
        // 契约：死树不得再上 TTBR0——树死后帧进入归还流程，再激活即把可能
        // 已易主的帧当页表走查。调用方生命周期保证不发生（模块头 I3），
        // debug 构建响雷。
        debug_assert!(
            !self.tree.dead.load(Ordering::Acquire),
            "Vmar::activate: 死树激活"
        );
        hal::activate_aspace(self.l1_pa, self.asid);
    }

    /// 切子 Vmar：预留 `[vaddr, vaddr+len)`（登记进父表防父越子映射），返回共享
    /// 表树句柄、管辖界收窄的新 Vmar。子**不拥有**表树/ASID（帧归还刀件 A ④
    /// ：`is_root=false`，不做拆树步；表帧与 ASID 的归还只在末持有者——
    /// 子可以是末持有者，见 [`Drop`]）。
    pub fn allocate(&mut self, vaddr: usize, len: usize) -> Result<Vmar, VmarError> {
        // per-AS PT 锁：regions 的读写与同树写者互斥；死亡门在取锁后首读。
        let _pt = pt_lock(self.asid);
        self.check_alive()?;
        self.check_slot(vaddr, len)?;
        // regions 预留先于 push（3b3 H2）：失败点落在纯校验后、零副作用。
        self.regions.try_reserve(1).map_err(|_| VmarError::NoMem)?;
        self.regions.push(Region {
            start: vaddr,
            len,
            kind: RegionKind::Reserved,
            vmo: core::ptr::null_mut(),
            vmo_off: 0,
        });
        Ok(Vmar {
            l1_pa: self.l1_pa,
            asid: self.asid,
            base: vaddr,
            len,
            regions: Vec::new(),
            is_root: false,
            tree: self.tree.share(),
        })
    }

    /// 死亡门（页表帧回收刀）：调用方已持本树 PT 锁。树死即拒——零副作用。
    fn check_alive(&self) -> Result<(), VmarError> {
        if self.tree.dead.load(Ordering::Acquire) {
            return Err(VmarError::Dead);
        }
        Ok(())
    }

    /// 树是否已死（无锁只读快筛；死亡只置不清，读到「死」即终值，读到「活」
    /// 之后的真执法仍在 PT 锁窗内的 [`Self::check_alive`]）。用途：syscall 层
    /// 在映射**之前**的带副作用前置动作（demand 根登记）之前先筛一遍——树已
    /// 死的 Vmar（活过根的子 Vmar）映射必被拒，先登记会白占一枚
    /// `DEMAND_ROOTS` 槽到该 Vmar 被关为止。
    pub fn is_dead(&self) -> bool {
        self.tree.dead.load(Ordering::Acquire)
    }

    /// 把 VMO 的 `[vmo_offset, vmo_offset+len)` 映射到 `[vaddr, vaddr+len)`
    /// （`map 即填用户页表`——§5.1 第 4 步主交付）。v1 要求显式 vaddr（ASLR 留 v2）、
    /// 整页粒度、VMO 覆盖页已全部 commit、`vmo_offset+len` 不越出 VMO 容量。
    /// 返回映射基 VA。成功后回调
    /// `vmo.track_map`（3-2 映射计数——decommit/销毁的悬空 PTE 防线），故收
    /// `&mut Vmo`；Region 存该对象裸指针——**调用方须保 Vmo 此后地址恒定**
    /// （合法四形见 `Region.vmo` 注第四条；2026-11-22 UAF 判例）。
    ///
    /// 失败语义：VMO 侧界检**先于一切副作用**（K7，mm 总体设计第四节「两路
    /// 同律」——与 `map_demand` 同式）：`vmo_offset+len` 溢出或越出 VMO 容量
    ///（`Vmo::size` 页取整容量——映射到取整后的页算界内）即返
    /// [`VmarError::OutOfBounds`]，不建中间表、不写叶、不登记区间；界内页未
    /// 提交才落填叶循环的 [`VmarError::VmoNotCommitted`]——越界与未提交分家。
    /// 中途建表失败（`NoFrames`）时已写叶全部回滚（清叶 + `dsb ish` +
    /// 按号失效），返回错误后无残留翻译；regions 未登记该区间，同 VA 重试 map
    /// 可干净重建——中途新建的中间表帧被重试复用（`next_table` 见 TABLE_BIT
    /// 即用、不重复分配）；即便不复用，这些帧也已在树账本上，随地址空间死亡
    /// 由页表帧回收刀归还（模块头），不再泄漏。本函数的帧由调用方传入的引用
    /// 出、不取 `ALLOC_LOCK`——调用语境须是单线程 boot 窗或 ktest::run 里的同步样本；运行期路径
    /// 走 [`Self::map_global`]。树已死返 [`VmarError::Dead`]（取 PT 锁后首读，
    /// 零副作用）。
    pub fn map(
        &mut self,
        fa: &mut FrameAllocator,
        vmo: &mut Vmo,
        vaddr: usize,
        vmo_offset: usize,
        len: usize,
        perm: Perm,
    ) -> Result<usize, VmarError> {
        self.map_impl(vmo, vaddr, vmo_offset, len, perm, &mut FrameSrc::Bare(fa))
    }

    /// [`Self::map`] 的锁版孪生：语义、失败语义与错误集同 `map`，只有建中间表的
    /// 帧的来路不同——经第 5 层 `ALLOC_LOCK` 取（`FrameSrc::Locked`）。锁只在叶子
    /// 处取：PT 锁在外，`ALLOC_LOCK` 只在出帧瞬间持有，`regions` 的预留与登记、
    /// VMO 记账、屏障与失效都在 `ALLOC_LOCK` 窗外（窗内触发堆分配即同核重入）。
    /// 运行期路径（`sys_vmar_map`、`vdso::map_into_global`）走本函数。
    pub fn map_global(
        &mut self,
        vmo: &mut Vmo,
        vaddr: usize,
        vmo_offset: usize,
        len: usize,
        perm: Perm,
    ) -> Result<usize, VmarError> {
        self.map_impl(vmo, vaddr, vmo_offset, len, perm, &mut FrameSrc::Locked)
    }

    /// `map` 与 `map_global` 的共用实现（帧只经 `src` 取）；语义见 [`Self::map`]。
    fn map_impl(
        &mut self,
        vmo: &mut Vmo,
        vaddr: usize,
        vmo_offset: usize,
        len: usize,
        perm: Perm,
        src: &mut FrameSrc<'_, '_>,
    ) -> Result<usize, VmarError> {
        // per-AS PT 锁（S-4 4-2①）：整方法串行——不止 PTE：同 Vmar 并发调
        // 用的 regions Vec push/check_slot 竞态同窗关死。RAII：中途回滚臂
        // `return Err` 亦放。
        let _pt = pt_lock(self.asid);
        self.check_alive()?;
        self.check_slot(vaddr, len)?;
        if vmo_offset % PAGE_SIZE != 0 {
            return Err(VmarError::Unaligned);
        }
        // K7（mm 总体设计第四节「两路同律」）：VMO 侧界检先于一切填叶副作用
        // ——`off+len` 溢出或越出 VMO 容量（页取整）→ OutOfBounds，零副作用
        //（不建中间表/不写叶/不登记区间）；界内页未提交才落下方循环的
        // VmoNotCommitted——越界与未提交分家。与 map_demand 同式。
        if vmo_offset.checked_add(len).map_or(true, |end| end > vmo.size()) {
            return Err(VmarError::OutOfBounds);
        }
        // 先查后填：VMO 覆盖页须全部提交（eager 面；demand 区间走
        // map_demand 不填叶）。
        let npages = len / PAGE_SIZE;
        let first_page = vmo_offset / PAGE_SIZE;
        // regions 预留前置到一切副作用之前（3b3 H2）：若在收尾 push 时才失败，
        // 叶已填 + track_map 已加——须整链回滚；前置后失败点全在纯校验区。
        self.regions.try_reserve(1).map_err(|_| VmarError::NoMem)?;
        // 内存属性按后备分派（P6 A-2）：MMIO 窗口 = Device-nGnRnE + 不共享
        // （内核直映 MMIO 同款，`mmu.rs` 惯例——设备访问不可缓存不可推测，
        // 无一致性与共享语义）；匿名页 = Normal WB + inner-shareable。
        let mmio = vmo.is_mmio();
        let (attr, sh) = if mmio {
            (hal::ATTR_DEVICE, hal::SH_NONE)
        } else {
            (hal::ATTR_NORMAL, hal::SH_INNER)
        };
        // 填叶（nG=1 内建于 page_descriptor；AP 按权限 OR 上）。filled 计已写
        // 叶数：中途失败（建表 NoFrames / 首遇未提交页 VmoNotCommitted——
        // W3-Q110 两遍 ledger 合一后由本循环承担提交验证）时 0..filled 页叶
        // 已入表而 regions 未登记——残留 PTE 是查不到区间的有效翻译（unmap/
        // protect 永远 NotMapped、同 VA 重 map 绕过重叠检测、已激活 AS 即刻
        // 可见半填映射），须先回滚再报错。
        //
        // 段游标（W3-Q110，01 号审计机会 2）：同一 2MiB 段内 L3 表基恒定——
        // 段首一走查（l3_span_walk），段内逐槽 base.add(slot+j) 线性推进，
        // 跨段（(va>>21) 变化）才重走查；原「每页 l3_slot_create 全走查 +
        // 预检/填叶两遍 page_pa」折叠为「每段一走 + 单遍 page_pa」。
        let mut filled = 0;
        let mut i = 0;
        while i < npages {
            let va = vaddr + i * PAGE_SIZE;
            let (base, slot) = match self.l3_span_walk(src, va) {
                Ok(p) => p,
                Err(e) => {
                    // 回滚已写叶（这些页的中间表失败前已建好，peek 必得槽位）；
                    // 本路径不分配帧、不可失败，filled==0 时空循环照走屏障无害。
                    // 回滚后 regions 无此区间，同 VA 重试 map 可干净重建（语义
                    // 见上文档注释）。
                    self.clear_leaves(vaddr, filled);
                    // SAFETY: 特权指令；EL1。回滚叶对走查可见 + 旧 TLB 项作废。
                    unsafe { core::arch::asm!("dsb ish", options(nostack, preserves_flags)) };
                    hal::tlbi_aside1(self.asid);
                    // S-4 4-2⑤：他核历史缓存项作废广播（锁窗内只发不待，
                    // 回执等待在 SVC 派发尾；单核 TX=0 零扰动）。
                    hal::tlbshoot::broadcast();
                    return Err(e);
                }
            };
            // 段尾（开区间 VA）：本段可填页数 = 段内余量与区间余量的小者。
            let seg_end = ((va >> L2_SHIFT) + 1) << L2_SHIFT;
            let seg_pages = ((seg_end - va) / PAGE_SIZE).min(npages - i);
            for j in 0..seg_pages {
                // 单遍合一：验证（提交态）与取 PA 一遍完成——首遇未提交页
                // 即回滚已填叶报 VmoNotCommitted（错误集与旧预检面恒等，
                // 副作用同为零残留；旧「先全量预检」两遍查由本臂收编）。
                let pa = match vmo.page_pa(first_page + i + j) {
                    Some(pa) => pa,
                    None => {
                        self.clear_leaves(vaddr, filled);
                        // SAFETY: 特权指令；EL1。回滚叶对走查可见 + 旧 TLB 项作废。
                        unsafe { core::arch::asm!("dsb ish", options(nostack, preserves_flags)) };
                        hal::tlbi_aside1(self.asid);
                        // S-4 4-2⑤：他核历史缓存项作废广播（同 NoFrames 回滚臂）。
                        hal::tlbshoot::broadcast();
                        return Err(VmarError::VmoNotCommitted);
                    }
                };
                // 取指一致性：仅对可执行页同步 PoU（设备页与 UserRo 禁执行数据页
                // 如 vDSO/字库免付全核 icache 广播）。
                if !mmio && perm.may_exec() {
                    icache_sync_page(pa);
                }
                // SAFETY: 槽位属本表树独占；volatile 防重排；段内 slot+j ≤ 511
                //（seg_pages 以段尾为界）。
                unsafe {
                    base.add(slot + j)
                        .write_volatile(hal::page_descriptor(pa, attr, sh) | perm.ap());
                }
                filled += 1;
            }
            i += seg_pages;
        }
        // SAFETY: 特权指令；EL1。表写入对页表走查可见。
        unsafe { core::arch::asm!("dsb ish", options(nostack, preserves_flags)) };
        vmo.track_map(vmo_offset, len);
        self.regions.push(Region {
            start: vaddr,
            len,
            kind: RegionKind::Mapped(perm),
            vmo: vmo as *mut Vmo,
            vmo_off: vmo_offset,
        });
        Ok(vaddr)
    }

    /// 按需映射（G4-1）：登记 `RegionKind::Demand` 区间——**不查 commit、不填
    /// 叶、零帧分配**（中间表留待供给时按需建）。VMO 须 demand 后备
    /// （[`crate::vmo::Vmo::is_demand`]——混投 eager VMO 显式拒
    /// [`VmarError::VmoNotCommitted`]，语义 = 「此 VMO 不是按需后备」）。
    /// 成功后**不** track_map（记账起点 = 供给填叶成功时，§5-⑥ 裁决）但
    /// **track_demand**（G4-2 修批 P0-1：Region 裸指针存续期钉活 VMO——
    /// 区间登记即取，未供给页同样算）。fault 语境的反查经
    /// [`register_demand_root`] 全局登记表（本 AS 有 demand 区间方可被探针
    /// 命中）。
    ///
    /// 返回映射基 VA。错误集 = 纯校验面（`Unaligned`/`OutOfBounds`/`Overlap`
    /// /`NoMem`/`Dead`）——无副作用中途态，无回滚臂。
    pub fn map_demand(
        &mut self,
        vmo: &mut Vmo,
        vaddr: usize,
        vmo_offset: usize,
        len: usize,
        perm: Perm,
    ) -> Result<usize, VmarError> {
        let _pt = pt_lock(self.asid);
        self.check_alive()?;
        self.check_slot(vaddr, len)?;
        if vmo_offset % PAGE_SIZE != 0 {
            return Err(VmarError::Unaligned);
        }
        if !vmo.is_demand() {
            return Err(VmarError::VmoNotCommitted);
        }
        // mech-M-1（G4-1 三镜）：demand 后备 bounds 检查——`off+len` 超 VMO
        // 容量即拒；checked 加法（溢出先行拒，不落 wrap——:512 check_slot
        // 同款口径）。
        if vmo_offset.checked_add(len).map_or(true, |end| end > vmo.size()) {
            return Err(VmarError::OutOfBounds);
        }
        self.regions.try_reserve(1).map_err(|_| VmarError::NoMem)?;
        self.regions.push(Region {
            start: vaddr,
            len,
            kind: RegionKind::Demand(perm),
            vmo: vmo as *mut Vmo,
            vmo_off: vmo_offset,
        });
        // 区间登记即钉（G4-2 修批 P0-1）：Region 裸指针已指 vmo——供给前
        // close(vmo) 的销毁面由本钉拦下（handle 层判据第二分量）。
        vmo.track_demand(len);
        Ok(vaddr)
    }

    /// 供给一页（G4-1，pager 侧）：`vaddr` 所在 demand 区间内该页 commit +
    /// 填叶 + 屏障失效——此后该 VA 翻译有效，fault 线程 eret 重试即命中。
    /// **幂等**：叶已存在（并发供给/虚醒重供给）直接返回 Ok——重供给不是
    /// 错误，页内容经 VMO 写路径保证一致。
    ///
    /// 错误：VA 不在任何 demand 区间 → `NotMapped`（探针命中后区间被 unmap
    /// 的竞窗 = 供给方拿 `Err` 自理）；建表/出帧失败 → `NoFrames`（pager
    /// fail loud 面）；树已死 → `Dead`（页表帧回收刀死亡门——取 PT 锁后首读，
    /// 早于 commit，零副作用；调用方拿 `Err` 即零动作返回）。提交页与建中间表
    /// 的帧都经第 5 层 `ALLOC_LOCK` 取（`FrameSrc::Locked`）。锁只在叶子处取：
    /// PT 锁在外，`ALLOC_LOCK` 只在出帧瞬间持有，VMO 记账、账本入账、屏障与失效
    /// 都在窗外。调用者：缺页探针的 ZFOD 直供、`dpg_pager` 的供给臂、
    /// `sys_pager_supply_pages` 族与 ktest 样本。
    pub fn supply_page_global(&mut self, vaddr: usize) -> Result<(), VmarError> {
        // 页内对齐收口（探针传 FAR 原值时容页中偏移）。
        let va = vaddr & !(PAGE_SIZE - 1);
        let _pt = pt_lock(self.asid);
        self.check_alive()?;
        let idx = self.demand_index(va).ok_or(VmarError::NotMapped)?;
        let (vmo, vmo_off) = {
            // SAFETY: Region 的 vmo 指针有效性同 map 的两层政策（见 Region 注释）。
            let r = &self.regions[idx];
            (unsafe { &mut *r.vmo }, r.vmo_off)
        };
        // 幂等门：叶已在（前次供给）→ 零动作成功。
        if let Some(slot) = self.l3_slot_peek(va) {
            // SAFETY: 只读表项。
            if unsafe { slot.read_volatile() } & 1 != 0 {
                return Ok(());
            }
        }
        let page_off = vmo_off + (va - self.regions[idx].start);
        // commit 幂等（已提交页跳过）——两值页态复用，见 vmo 模块注释。
        vmo.commit_global(page_off, PAGE_SIZE).map_err(|e| match e {
            crate::vmo::VmoError::NoFrames => VmarError::NoFrames,
            crate::vmo::VmoError::NoMem => VmarError::NoMem,
            _ => VmarError::NotMapped, // 区间/页参数已上验——不可达兜底
        })?;
        let pa = vmo.page_pa(page_off / PAGE_SIZE).expect("刚 commit 过");
        // 取指一致性：零页装进地址空间之前同步 PoU（刚清零的帧可能带着前一个主执行过的 I-cache 行；demand VMO 无 MMIO 后备，不分设备页）。
        icache_sync_page(pa);
        let slot = self.l3_slot_create(&mut FrameSrc::Locked, va)?;
        // 供给叶 AP 位取区间登记权限（Demand 构造时定）。
        let ap = match self.regions[idx].kind {
            RegionKind::Demand(p) => p.ap(),
            _ => unreachable!("demand_index 已验 kind"),
        };
        // SAFETY: 槽位属本表树独占；volatile 防重排。匿名 demand 页 = Normal
        // WB + inner-shareable（eager map 同款——demand VMO 无 MMIO 后备）。
        unsafe {
            slot.write_volatile(hal::page_descriptor(pa, hal::ATTR_NORMAL, hal::SH_INNER) | ap);
        }
        // SAFETY: 特权指令；EL1。表写入对页表走查可见。
        unsafe { core::arch::asm!("dsb ish", options(nostack, preserves_flags)) };
        hal::tlbi_aside1(self.asid);
        // S-4 4-2⑤：他核历史缓存项作废——锁窗内只发不待（map/unmap 同款）。
        hal::tlbshoot::broadcast();
        // §5-⑥：mapcnt 记账起点 = 供给成功（unmap 的整体 untrack 对未供给
        // 页 saturating_sub 天然零动作——防线对 demand 区间自洽）。
        vmo.track_map(page_off, PAGE_SIZE);
        Ok(())
    }

    /// `va` 所在 demand 区间下标（只读查——fault 探针命中判定 + 供给定位）。
    fn demand_index(&self, va: usize) -> Option<usize> {
        // W3-Q17：探针命中律单源（闭开域 + Demand-only）。
        berry_vslotface::demand_hit_at(&RegionSlots(&self.regions), va)
    }

    /// fault 探针面（G4-1）：`far` 命中本 AS 的 demand 区间 → `(vmo 指针,
    /// vmo_off, 区间基 VA)`——探针据此进 pager 协议；未命中（含 Mapped/
    /// Reserved/界外）→ `None` = 原杀链不变量保持。**调用方均持 KL 窗**
    ///（G4-1 三镜 P2-2/M-3 修后口径：探针两段式第二段权威重验 + pager
    /// 供给链全程 KL——无锁外读者；「只读不锁」旧注安全性仅单核成立，
    /// 已改口）。
    pub fn demand_region_at(&self, far: usize) -> Option<(*mut Vmo, usize, usize)> {
        let idx = self.demand_index(far)?;
        let r = &self.regions[idx];
        Some((r.vmo, r.vmo_off, r.start))
    }

    /// 解除映射：清 L3 叶（此后访问该 VA 必 fault）+ 按号失效 + 回调 VMO 映射
    /// 计数 -1（此后该页可 decommit/销毁）。**不退物理页**（页属 VMO；中间表帧
    /// 随地址空间死亡由页表帧回收刀归还，不随单次 unmap）。区间须与本 Vmar
    /// 登记的映射**精确匹配**（子区间解映射留 v2）。树已死返 `Dead`。
    /// vDSO 页防线不在本方法：`sys_vmar_unmap` 入口对与 `[VDSO_VA,
    /// VDSO_VA + VDSO_PAGE)` 相交的请求一律拒 -EINVAL（谓词单源
    /// `berry_vdsoface::range_hits_vdso`，K6）；直调本方法不过防线。
    ///
    /// 孤儿表重扫点之一（跨表生命周期倒挂的零泄漏闭合）：untrack 之后本 VMO
    /// 可能恰好不再被任何 Region 指着——它若已在 `handle.rs` 孤儿表里（表主
    /// 先死、映射留在了本 Vmar），此处就是它唯一等得到的放行点。重扫在 PT
    /// 锁放出之后、PT 锁嵌 KL 正序不被打破（重扫自身走 KL 门）。
    pub fn unmap(&mut self, vaddr: usize, len: usize) -> Result<(), VmarError> {
        // per-AS PT 锁（S-4 4-2①），整方法串行（同 map）。
        let pt = pt_lock(self.asid);
        self.check_alive()?;
        let idx = self.find_exact(vaddr, len)?;
        // SAFETY: Region 的 vmo 指针经 map/map_demand 的 &mut 传入；有效性
        // 依托 Region 注释三条政策（close/replace -EBUSY 拒面〔含 demand 钉〕
        // + 表主已死时令牌移交孤儿表、对象钉活到 untrack 之后的重扫
        // + 直构面生存期）。
        // 并发面（S-4 4-2 起 SMP，原「单核 + IRQ 屏蔽」假设退役）：本方法
        // 全程 PT 锁 + KL 双串行——同 AS 他核写者被 PT 锁挡；同 VMO 映两 AS
        // 的跨核 untrack 被 KL 挡；对象销毁被 -EBUSY 挡在 PTE 外。
        // demand 区间（G4-1 起）**双记账**（G4-2 修批 P0-1）：mapcnt 收供给
        // 页（track_map 只在供给成功时 +1，§5-⑥——未供给页 saturating_sub(0)
        // 零动作）；demand 钉收整区间（Region 即死，钉即放——部分供给区间
        // 两者各收各的，正交）。
        unsafe {
            let r = &self.regions[idx];
            (*r.vmo).untrack_map(r.vmo_off, r.len);
            if matches!(r.kind, RegionKind::Demand(_)) {
                (*r.vmo).untrack_demand(r.len);
            }
        }
        self.clear_leaves(vaddr, len / PAGE_SIZE);
        // SAFETY: 特权指令；EL1。改叶对走查可见 + 旧 TLB 项作废。
        unsafe { core::arch::asm!("dsb ish", options(nostack, preserves_flags)) };
        hal::tlbi_aside1(self.asid);
        // S-4 4-2⑤：清叶广播——本核 tlbi 管不到他核缓存项。锁窗内只发不
        // 待（回执等待在 SVC 派发尾零锁自旋）；单核 TX=0 零扰动。
        hal::tlbshoot::broadcast();
        self.regions.swap_remove(idx);
        // PT 锁先行放出（RAII 守卫显式 drop）：下方的孤儿表重扫会走 KL 门，
        // 须保持「PT 锁嵌在 KL 窗内」的单向嵌套，不带 PT 锁去取 KL。
        drop(pt);
        // 孤儿表重扫（untrack 之后）：见方法注。SVC 语境 KL 在身直入；ktest
        // 直调面自取自放。
        crate::handle::orphan_rescan();
        Ok(())
    }

    /// 已映射区间当前登记的叶权限（精确匹配语义同 [`Self::protect`]——找不到恰匹配
    /// 的已映射区间返 [`VmarError::NotMapped`]）。`sys_vmar_protect` 用它执「只降
    /// 不升」：只读区间不许升回可写。只读查询，不改叶。
    pub fn perm_of(&self, vaddr: usize, len: usize) -> Result<Perm, VmarError> {
        let _pt = pt_lock(self.asid);
        let idx = self.find_mapped(vaddr, len)?;
        match self.regions[idx].kind {
            RegionKind::Mapped(perm) => Ok(perm),
            // find_mapped 只返回 Mapped 区间——此臂结构性不可达，防御面。
            _ => Err(VmarError::NotMapped),
        }
    }

    /// 改权限：重写叶 AP 位 + 按号失效 + 更新区间登记。精确匹配语义同 unmap。
    /// 树已死返 `Dead`。
    /// vDSO 页防线同 [`Self::unmap`] 的说明：在 `sys_vmar_protect` 入口
    /// （相交即拒 -EINVAL），直调本方法不过防线。
    pub fn protect(&mut self, vaddr: usize, len: usize, perm: Perm) -> Result<(), VmarError> {
        // per-AS PT 锁（S-4 4-2①），整方法串行（同 map）。
        let _pt = pt_lock(self.asid);
        self.check_alive()?;
        let idx = self.find_mapped(vaddr, len)?;
        // W3-Q110 游标化：段内一 peek 得表基，段内线性推进改 AP；跨段重 peek
        //（与 clear_leaves 同款；中间表缺失的页静默跳过——不建表面）。
        let npages = len / PAGE_SIZE;
        let mut i = 0;
        while i < npages {
            let va = vaddr + i * PAGE_SIZE;
            let (base, slot) = match self.l3_span_peek(va) {
                Some(p) => p,
                None => {
                    let seg_end = ((va >> L2_SHIFT) + 1) << L2_SHIFT;
                    i += (seg_end - va) / PAGE_SIZE;
                    continue;
                }
            };
            let seg_end = ((va >> L2_SHIFT) + 1) << L2_SHIFT;
            let seg_pages = ((seg_end - va) / PAGE_SIZE).min(npages - i);
            for j in 0..seg_pages {
                // SAFETY: 槽位属本表树独占。
                unsafe {
                    let leaf = base.add(slot + j);
                    let e = leaf.read_volatile();
                    // Wave 0 W0-6b：W→X 封口（protect 切到 UserRx）前同步 PoU 指令缓存，
                    // 确保装载器/JIT 写入的指令对多核取指立即可见。
                    if perm == Perm::UserRx && (e & 1) != 0 {
                        let pa = (e & ADDR_MASK) as usize;
                        icache_sync_page(pa);
                    }
                    let perm_mask = PERM_MASK;
                    leaf.write_volatile((e & !perm_mask) | perm.ap());
                }
            }
            i += seg_pages;
        }
        // SAFETY: 特权指令；EL1。
        unsafe { core::arch::asm!("dsb ish", options(nostack, preserves_flags)) };
        hal::tlbi_aside1(self.asid);
        // S-4 4-2⑤：权限降级（如 Rw→Ro）后他核 stale 可写项是安全面——广播
        // 作废（同 unmap，锁窗内只发不待）。
        hal::tlbshoot::broadcast();
        self.regions[idx].kind = RegionKind::Mapped(perm);
        Ok(())
    }

    // ---- 内部：区间校验 / 走查 ----

    /// 槽位三查：对齐、管辖界、与既有区间/预留不重叠。
    fn check_slot(&self, vaddr: usize, len: usize) -> Result<(), VmarError> {
        // W3-Q17：三查判序单源 = berry-vslotface（Unaligned → OutOfBounds →
        // Overlap 逐字旧序；重叠谓词半开交集同旧 any 扫描）。
        if !aligned_nonzero(vaddr, len) {
            return Err(VmarError::Unaligned);
        }
        let end = match bounds_end(vaddr, len, self.base, self.len) {
            Some(e) => e,
            None => return Err(VmarError::OutOfBounds),
        };
        if self
            .regions
            .iter()
            .any(|r| overlaps(vaddr, end, r.start, r.len))
        {
            return Err(VmarError::Overlap);
        }
        Ok(())
    }

    /// 找精确匹配的已登记区间（Mapped 或 Demand——G4-1 起 unmap 对 demand
    /// 区间同收割），返回其下标。protect 仍走 [`Self::find_mapped`]
    /// （Mapped-only——demand 区间 protect v1 拒）。
    fn find_exact(&self, vaddr: usize, len: usize) -> Result<usize, VmarError> {
        // W3-Q17：精确匹配判定律单源 = berry-vslotface（kind 收 Mapped|Demand
        // ——G4-1 起 unmap 对 demand 区间同收割；position 首中语义同旧）。
        berry_vslotface::find_exact_at(&RegionSlots(&self.regions), vaddr, len)
            .map_err(slot_err)
    }

    /// 找精确匹配的已映射区间，返回其下标。
    fn find_mapped(&self, vaddr: usize, len: usize) -> Result<usize, VmarError> {
        // W3-Q17：Mapped-only 精确查找单源（demand 区间 protect v1 拒）。
        berry_vslotface::find_mapped_at(&RegionSlots(&self.regions), vaddr, len)
            .map_err(slot_err)
    }

    /// 表 PA → 经 direct map 的表基指针。
    fn table_of(pa: usize) -> *mut u64 {
        table_base(pa)
    }

    /// 读槽位；无效则建新表（清零帧）写入，返回下一级表 PA。SMP（S-4 4-2）：
    /// 写者（map）全程持 per-AS PT 锁——跨核双建表竞态已闭，下方「非零非表」
    /// 断言在 SMP 下同样成立（断言留作双保险）。建表帧只经 `src` 取：锁版在
    /// 出帧处取放第 5 层 `ALLOC_LOCK`（PT → ALLOC 正序），账本入账与写槽在
    /// `ALLOC_LOCK` 窗外。
    ///
    /// 帧账本（页表帧回收刀）：新表帧入 `self.tree` 的账本后地址空间死亡才
    /// 有账可还。次序 = 先 `try_reserve` 账本容量、再出帧、再 push 与写描述符
    /// （ba75f085 先例）——预留失败时零副作用；出帧失败时账本与槽位均未动。
    fn next_table(&self, src: &mut FrameSrc<'_, '_>, slot: *mut u64) -> Result<usize, VmarError> {
        // SAFETY: 槽位属本表树独占；volatile 防重排。
        let e = unsafe { slot.read_volatile() };
        if e & TABLE_BIT != 0 {
            Ok((e as usize) & ADDR_MASK as usize)
        } else {
            assert!(e == 0, "Vmar: 中间层出现非表描述符（用户树只可能由本路径写入）");
            // SAFETY: 调用方（map/supply_page_global）持本树 PT 锁——账本唯一访问窗。
            unsafe { (*self.tree.tables.get()).try_reserve(1) }
                .map_err(|_| VmarError::NoMem)?;
            let pa = src.zero()?;
            // SAFETY: 同上；容量已预留，push 不分配。
            unsafe { (*self.tree.tables.get()).push(pa) };
            // SAFETY: 槽位属本表树独占（调用方持 PT 锁）；volatile 防重排。
            unsafe { slot.write_volatile(hal::table_descriptor(pa)) };
            Ok(pa)
        }
    }

    /// 取 `va` 的 L3 槽位指针（缺中间表则按需建）。VA 须在本 AS 管辖内。帧只经 `src` 取。
    fn l3_slot_create(&self, src: &mut FrameSrc<'_, '_>, va: usize) -> Result<*mut u64, VmarError> {
        let l2_pa = self.next_table(src, unsafe { Self::table_of(self.l1_pa).add((va >> L1_SHIFT) & IDX_MASK) })?;
        let l3_pa = self.next_table(src, unsafe { Self::table_of(l2_pa).add((va >> L2_SHIFT) & IDX_MASK) })?;
        Ok(unsafe { Self::table_of(l3_pa).add((va >> L3_SHIFT) & IDX_MASK) })
    }

    /// L3 游标走查（W3-Q110，01 号审计机会 2）：一次走查取 L3 表基指针与
    /// `va` 段内槽号——同一 2MiB 段（`va>>21` 恒定）内走查结果恒定，段内
    /// 逐槽 `base.add(i)` 线性推进即可，跨段才重走查。建表面（map 用）：
    /// 缺中间表按需建（语义同 [`Self::l3_slot_create`]，只是把「每页全
    /// 走查」折叠成「每段一走 + 段内指针算术」）。帧只经 `src` 取。
    fn l3_span_walk(
        &self,
        src: &mut FrameSrc<'_, '_>,
        va: usize,
    ) -> Result<(*mut u64, usize), VmarError> {
        let l2_pa = self.next_table(src, unsafe { Self::table_of(self.l1_pa).add((va >> L1_SHIFT) & IDX_MASK) })?;
        let l3_pa = self.next_table(src, unsafe { Self::table_of(l2_pa).add((va >> L2_SHIFT) & IDX_MASK) })?;
        Ok((
            Self::table_of(l3_pa),
            (va >> L3_SHIFT) & IDX_MASK,
        ))
    }

    /// L3 游标只读走查（不建表）：中间层缺失 → `None`（unmap/protect 用）。
    /// 与 [`Self::l3_span_walk`] 同构，零分配面。
    fn l3_span_peek(&self, va: usize) -> Option<(*mut u64, usize)> {
        let slot = self.l3_slot_peek(va)?;
        // SAFETY: l3_slot_peek 返回的槽指针 = 段基 + 槽号偏移；减回槽号得段基。
        let base = unsafe { slot.sub((va >> L3_SHIFT) & IDX_MASK) };
        Some((base, (va >> L3_SHIFT) & IDX_MASK))
    }

    /// 只读走查（不建表）：中间层缺失/无效 → `None`。unmap/protect 用。
    fn l3_slot_peek(&self, va: usize) -> Option<*mut u64> {
        let l1 = Self::table_of(self.l1_pa);
        // SAFETY: 只读表项。
        let e0 = unsafe { l1.add((va >> L1_SHIFT) & IDX_MASK).read_volatile() };
        if e0 & TABLE_BIT == 0 {
            return None;
        }
        let l2 = Self::table_of((e0 as usize) & ADDR_MASK as usize);
        // SAFETY: 只读表项。
        let e1 = unsafe { l2.add((va >> L2_SHIFT) & IDX_MASK).read_volatile() };
        if e1 & TABLE_BIT == 0 {
            return None;
        }
        let l3 = Self::table_of((e1 as usize) & ADDR_MASK as usize);
        Some(unsafe { l3.add((va >> L3_SHIFT) & IDX_MASK) })
    }

    /// 清一段区间的 L3 叶（逐槽写 0；不建表、不分配帧，中间表缺失的页静默
    /// 跳过）。unmap 与 map 失败回滚共用；屏障/失效/区间记账由调用方收尾。
    /// W3-Q110 游标化：段内一 peek 得表基，段内线性推进；跨段重 peek。
    fn clear_leaves(&self, vaddr: usize, npages: usize) {
        let mut i = 0;
        while i < npages {
            let va = vaddr + i * PAGE_SIZE;
            let (base, slot) = match self.l3_span_peek(va) {
                Some(p) => p,
                None => {
                    // 中间表缺失：本段全部页静默跳过（建表面不可用——本函数
                    // 零分配契约），整段推进到段尾。
                    let seg_end = ((va >> L2_SHIFT) + 1) << L2_SHIFT;
                    i += (seg_end - va) / PAGE_SIZE;
                    continue;
                }
            };
            let seg_end = ((va >> L2_SHIFT) + 1) << L2_SHIFT;
            let seg_pages = ((seg_end - va) / PAGE_SIZE).min(npages - i);
            for j in 0..seg_pages {
                // SAFETY: 槽位属本表树独占；volatile 防重排。
                unsafe { base.add(slot + j).write_volatile(0) };
            }
            i += seg_pages;
        }
    }
}

// ---- asid → root Vmar 反查登记表（G4-1，草案 §5-④ 裁决：全局小表）----
//
// fault 语境（异常处理器）只有硬件现值——TTBR0_EL1 现读 ASID（`hal::
// current_asid`，单一事实源）——到 root Vmar 对象的映射在本表。**为什么
// 不是 task 字段**（§5-④ 备选）：TTBR0 现读已消掉 asid 来源面，登记面
// 只剩「对象指针」一项；全局小表零 sched 改动、boot 直构/handle 表两语境
// 同形（task 字段对 handle 表 Vmar 还要解决装/卸窗）。
//
// 形：16 槽定长线性扫（探针未命中 16 次原子载入 ≈ 数十周期——fault 快路径
// 可受）。**注销面已落**（G4-2 修批 P0-1 面 b：[`Vmar::Drop`] 在 KL 窗清槽
// ——槽生命周期 = 对象生命周期，16 槽可回收，无「系统终身 16 进程」帽）；
// 登记面含会退出的进程/子 Vmar（dpg_selftest、process 组装）——安全性不
// 依托「登记者不退出」，依托**钉住**（demand 区间存续期 Vmo 被
// `demand_mapped` 钉活）+ **注销**（Drop 先于对象释放清槽，槽永指活对象；
// 探针锁外读降 hint、窗内重查为权威）。ASID 0 = 空槽哨兵（分配器从 1 起）。
//
// C-4 闭案（G4-1 三镜立案「16 槽只进不出 × ASID 回卷」→ 修批结构性解除）：
// 旧 AS 的 Vmar 销毁即注销（[`deregister_demand_root`] asid+ptr 双匹配），
// 回卷复用同号时旧登记已清——同 asid 双活由 `OwnerConflict` 防御拒兜底。

/// 登记槽数（boot/测试语境上界；满 = 后续登记失败 fail loud）。
/// W3-Q60：判序单源 `berry_vslotface::droot`（host 钉板），此处 re-export
/// 执法两形同值。
pub use berry_vslotface::droot::DEMAND_ROOT_SLOTS;
const _: () = assert!(DEMAND_ROOT_SLOTS == 16);

/// 登记失败形（G4-2：SVC 面失败码化——boot 面调用方 expect 收口 fail
/// loud，SVC 面 [`DemandRootError`] → -ENOMEM / -ENOTSUP 错误码出口）。
/// W3-Q60：纯投影单源 `berry_vslotface::droot::DemandRootError`。
pub use berry_vslotface::droot::DemandRootError;

static DEMAND_ROOTS: [(AtomicU16, AtomicUsize); DEMAND_ROOT_SLOTS] =
    [const { (AtomicU16::new(0), AtomicUsize::new(0)) }; DEMAND_ROOT_SLOTS];

/// 原子槽表 → droot [`RootSlots`] 适配器（W3-Q60：纯判序单源消费面——
/// 原子对留壳，登记/反查/注销三步的判序全走 `berry_vslotface::droot`）。
struct AtomicRootSlots;

impl berry_vslotface::droot::RootSlots for AtomicRootSlots {
    fn slot(&self, i: usize) -> berry_vslotface::droot::RootSlot {
        let (a, p) = &DEMAND_ROOTS[i];
        berry_vslotface::droot::RootSlot {
            asid: a.load(Ordering::Relaxed),
            ptr: p.load(Ordering::Relaxed),
        }
    }
    fn set(&mut self, i: usize, s: berry_vslotface::droot::RootSlot) {
        let (a, p) = &DEMAND_ROOTS[i];
        // 发布序（register）：ptr 先（Relaxed）asid 后（Release）——读者按
        // asid 命中即见完整对；卫生序（deregister）：asid 先（Release）ptr
        // 后（Relaxed）。两序对同一格的单次 set 只需「成对可见」，方向由
        // 调用步语义（Ok(true) 新写 / true 清空）区分：本实现统一
        // ptr 先写、asid 后写且 asid 用 Release——登记面读者（Acquire 读
        // asid 命中再读 ptr）见完整对；注销面镜像序由 deregister 先行
        // 判定 + 本 set 原子对落格承载（读者见 X+0 半态按 miss 处理）。
        if s.ptr != 0 {
            p.store(s.ptr, Ordering::Relaxed);
            a.store(s.asid, Ordering::Release);
        } else {
            a.store(0, Ordering::Release);
            p.store(0, Ordering::Relaxed);
        }
    }
}

/// 登记 asid → root Vmar（map_demand 的调用方/对象属主；boot DAIF 屏蔽窗、
/// PT 锁窗或 SVC KL 窗内调用——写者经全谱锁串行，读者〔探针第一段〕锁外
/// append-only 读安全）。**幂等**：同 (asid, root) 再登记 Ok（同 AS 多次
/// demand map 只占一槽）；满表 / 异 root 冲突 = Err——静默丢登记 = 探针
/// 永不命中 = demand 页死循环杀链，宁拒可响。
pub fn register_demand_root(asid: u16, root: *mut Vmar) -> Result<(), DemandRootError> {
    // W3-Q60：判序单源 berry_vslotface::droot（幂等/冲突先于空槽扫描、
    // 首空槽 first-wins、满表 Full——host 钉板）；此处原子臂留壳。
    let mut slots = AtomicRootSlots;
    droot::register_step(&mut slots, asid, root as usize).map(|_| ())
}

/// 反查 asid → root Vmar（fault 探针用；未登记 → `None` = 探针不命中）。
/// **stage-1 hint-only 口径**（G4-2 修批后）：注销面已存在（[`Vmar::Drop`]）
/// ——锁外读得的指针不保证仍活，调用方只可当「值得入锁一查」的快路径
/// hint 消费（miss 零锁即拒仍安全：注销先于对象释放）；**权威取值 = KL
/// 窗内重查**（探针 stage-2 / 0x21 供给窗——窗内查得即窗内活，注销与释放
/// 都在 KL 窗内发生，他核注销须先取同把 KL）。
pub fn demand_root(asid: u16) -> Option<*mut Vmar> {
    // W3-Q60：判序单源 berry_vslotface::droot（0 哨兵直达/线性扫/X+0 半态
    // miss——host 钉板）；此处原子臂留壳。
    let slots = AtomicRootSlots;
    droot::lookup_step(&slots, asid).map(|p| p as *mut Vmar)
}

/// 注销 asid → root Vmar（G4-2 修批 P0-1 面 b——[`Vmar::Drop`] 收口调用，
/// 登记槽不再指向已释放对象）。**asid+ptr 双匹配**才清（asid 复用后旧
/// root 的注销不得误清新登记）；置零次序 = **asid 先清（Release）后 ptr**
/// （卫生序——锁外读者要么见 asid 消失即止步，要么见 X+0 半态按 miss
/// 处理，永不见「新 asid + 旧 ptr」）。调用方须持 KL 窗（与登记、探针
/// stage-2 同锁域互斥——注销与对象释放在同窗内完成，探针窗内查得即
/// 窗内活）。
pub fn deregister_demand_root(asid: u16, root: *mut Vmar) {
    // W3-Q60：判序单源 berry_vslotface::droot（asid+ptr 双匹配才清——
    // host 钉板）；此处原子臂留壳（清序 = 适配器 set 卫生序）。
    let mut slots = AtomicRootSlots;
    droot::deregister_step(&mut slots, asid, root as usize);
}

impl Drop for Vmar {
    /// 对象销毁收口（G4-2 修批 P0-1 面 b 单点执法 + 帧归还刀件 A 重写——
    /// 「刻意的正交不对称」政策就此推翻：残留 Mapped/Demand 区间的 mapcnt
    /// 在此一并清账〔clear_leaves + untrack〕，使关联 VMO 的 `Vmo::Drop`
    /// 还帧判据可满足——A 线主罪〔自映射帧面 VMO 无人 unmap → mapcnt>0
    /// 全额跳过还帧，~469 页/轮净失〕由此拔除）。步骤：
    ///
    /// ① 注销 asid 反查槽（DEMAND_ROOTS 永不指已释放对象——探针 stale
    /// 命中由此消源；**先于一切清账与还帧**：armed EL0 请求槽〔dpg 池〕
    /// 的属主解析全走本反查，注销先行 ⇒ 注销后死臂恒折 GC 臂/让位，
    /// 零 VMO 解引用——「demand 注销序先于还帧」的证明锚点）；
    /// ② PT 锁窗内逐 Region 清账（同 `unmap` 的 531-539 先例：per-AS PT
    /// 锁整段串行——本核/他核同 AS 写者〔map/unmap/protect/supply_page_global〕
    /// 全走 pt_lock(asid) 嵌 KL 正序，Drop 清叶与供给填叶互斥）：
    /// - `Reserved`（vmo == null）**跳过不解引用**（前次实施 boot 崩一级
    ///   崩因：ktest/装配面对 Reserved 区间解引用 null——FAR=0x10 判例）；
    /// - `clear_leaves` **先于** `untrack_map`（**防线分层**〔审查 P2 修正
    ///   回写 2026-11-22〕：KL 全程串行是第一防线——本 Drop 与 Vmo::Drop
    ///   销毁路径、unmap 的全部写者同被 KL 挡，任何次序下并发还帧面不存
    ///   在；叶序（先 clear 后 untrack）是纵深防御——若 KL 假设未来松动
    ///   （如 v2 细锁化），反序会造
    ///   「mapcnt==0 而 PTE 活」的窗口——此刻若 Vmo::Drop 并发跑〔drain
    ///   phase-2〕即还帧，残留 PTE 指已易主 PA = 静默腐败面；先清叶后
    ///   放账，叶死在先，还帧在后，窗口闭合）；
    /// - Demand 区间双记账同 `unmap`：untrack_map 收供给页（未供给页
    ///   saturating_sub(0) 零动作）+ untrack_demand 收整区间钉；
    ///   全部 Region 的 untrack 做完之后、PT 锁放出之后**重扫孤儿表**一次
    ///   （`handle::orphan_rescan`——跨表生命周期倒挂的零泄漏闭合：表主先死
    ///   的 VMO 令牌在孤儿表里等的就是这一刻，本 Vmar 清账后它不再被任何
    ///   Region 指着，由重扫放行 `Vmo::Drop` 还帧）；
    /// ③ 根的拆树步（页表帧回收刀；与②同一 PT 锁窗）：置 `dead`（死亡门——
    /// 此后同树一切写者取锁即拒）→ 本核脱离（`current_ttbr0_pa() == l1_pa`
    /// 即 `activate_aspace(0, 0)` 并经 `sched::revoke_current_aspace` 撤销当前
    /// 任务的地址空间快照；语境：溢出同步回退的垂死任务仍是当前任务，或
    /// 手搭进程自关己根 vmar 柄——先例 ba75f085 aspace.rs 同款一步加快照
    /// 撤销）→ 整树清零（账本每张表与 L1
    /// 各 512 槽写 0，此后任何走查只遇无效描述符）；
    /// ④ 收尾屏障 + 按号失效 + broadcast（锁窗内只发不待——回执收割点见
    /// 下方「回执收割面」）。②到④只走树活路径——树已死的子 Drop（本对象是
    /// 活过根的子 Vmar）只 untrack：不写 PTE、不发 TLBI 与广播（叶已在根的
    /// 整树清零里没了；号可能已随归还易主）；
    /// ⑤ 末持有者归还判定（模块头 I1 到 I5；PT 锁窗内判定、KL 窗内执行）：
    /// 末持有者（`strong == 1`）且树已死 → 账本自树移出，I3 满足就地还帧并
    /// 放号，不满足入延迟队列。`free_asid` 不再在此无条件做：与还帧同点
    /// （I5）——子 Vmar 活过根时号随树扣住，直到末持有者归还。
    ///
    /// **untrack_map 解引用安全性**（Region.vmo 裸指针活性， Region 注释
    /// 三政策 + 地址恒定第四条在此 Drop 的重验）：handle 表路径 close/
    /// replace 对「映射中或 demand 登记中」VMO 拒 -EBUSY（判据
    /// `any_mapped() || demand_mapped()`）——销毁性 close 到不了带活
    /// Region 的 VMO；drain 双相（handle.rs）phase-1 落 Vmar 时 VMO 槽全
    /// 未动（phase-2 才动），phase-2 与通道终局排空对同判据的独体 VMO
    /// 走孤儿表移交臂（refs 不减——`handle.rs` 孤儿表持一枚引用），而孤儿
    /// 表的放行点只在本 Drop 清账步之后与 `unmap` 的 untrack 之后，且须判
    /// 得「未映射且未 demand 登记」——「有 Region 指着的 VMO」永不先于
    /// Vmar 销毁（跨表持有 root Vmar 句柄的形态同样成立：Vmar 晚于表主
    /// 死，孤儿 VMO 被孤儿表钉活到此刻）；boot/ktest 直构由调用方保证生存期
    /// **与地址恒定**（2026-11-22 判例：MiniAspace 旧形栈局部映射后移动
    /// 两次，本 Drop 解引用即悬空——修形 Box 见 `aspace.rs`/`user.rs`，
    /// 契约全文 Region 注释第四条）。故清账点的 `(*r.vmo)` 解引用恒活。
    ///
    /// **回执收割面**（broadcast 只发不待，闩收割点逐语境点名；页表帧回收刀
    /// 起各语境的还帧落点随注）：
    /// - SVC 类（handle_close 0x2E / replace 0x36 归零 drop）：SVC 派发尾
    ///   `exit_checks`（W3-Q108）零锁自旋收割——既有面零改动。能在本类归零
    ///   的 Vmar 都不在任何核的 TTBR0 上：进程任务的运行钉着 Process、Process
    ///   钉着 root Vmar，可归零即无任务在焉（唯一的在焉形 = boot 手搭进程自
    ///   关己根 vmar 柄的自杀形，由拆树步的本核脱离换走并撤销该任务的地址
    ///   空间快照——它下一次进 EL0 即翻译故障被杀，期间被重新调度也只激活
    ///   空表）→ I3 满足，Drop 内就地还帧放号；
    /// - HT_DRAINQ flush（process.rs `ht_drain_flush`，idle/yield/tick 与派发尾
    ///   小拍语境——无 SVC 派发尾可等；tick 臂 = W3-KL4-b，打断 EL0/内核任务时
    ///   同走此收割点，打断持 KL 者时 `held` 门退化、闩归被断者 dispatch 尾）：
    ///   flush 尾 KL 释放后**显式收割点**（件 A ⑤
    ///   接线——idle 臂永不等来 dispatch 尾，闩不得悬挂）。还帧：退出尾段持
    ///   KL 到切走之后，flush 取 KL 必在其后——垂死任务的 TTBR0 已换，I3
    ///   满足，Drop 内就地还帧；偶发的仍被钉住（与生命周期论证相悖的防御
    ///   面）入延迟队列，由 flush 的 KL 窗开头排水点重判（I6）；
    /// - 溢出同步回退（退出钩子内 drain_pinned_process）：垂死任务是当前
    ///   任务，拆树步的「本核脱离」先把本核 TTBR0 换走再还帧（I3 本核侧）；
    ///   闩由本核下一个 SVC dispatch 尾收割（钩子语境 IRQ 屏蔽 + KL 在身，
    ///   不可就地等；挂闩期安全性 = 死 AS 无执行流 + 按号失效是 IS 广播
    ///   〔`tlbi_aside1` 内含 `dsb ish`〕+ 号的再发放有两道防线〔末持有者
    ///   归还点才放号；新树首次上核走 `activate_aspace` 全量档按号失效——
    ///   免失效档只对本核已激活过该号的同代复用成立，见 `mmu.rs` 其合同
    ///   注；回卷另有 quiesce〕）；
    /// - ktest/boot 直构：单核（sched::init 前）broadcast 零发送零闩直返
    ///   ——零扰动。
    ///
    /// 锁：注销 + 清账 + 归还判定须 KL 窗（与登记、探针 stage-2 同锁域）。
    /// I3 的读点同在 KL 窗内：退出尾段与 yield 的激活面持 KL，与之串行；不持
    /// KL 的激活面（idle 派发、IRQ 抢占切走）只会把镜像从旧号改成新号，读点
    /// 看到的旧号此刻仍在用（`mmu.rs` 镜像后置注）——判定只会偏保守。三释放
    /// 点锁态不一——SVC 类 KL 在身；boot/ktest 直构对象的 Drop 在窗外——由
    /// `TableIrqSaveGuard`（`kern_acquire_irqsave_reentrant`）吸收：入口快照
    /// DAIF 并屏蔽，未持才物理取（kern_acquire 非计数锁，同核重入自旋死锁
    /// ——重入判据 = kern_lock.rs 官方 `kl_held`），出口只放所取之锁并恢复
    /// 入口 DAIF（雷 2 纪律：任何入口态下都是屏蔽先于取锁）。PT 锁嵌 KL 正序
    /// （§3.1 单一向）。守卫罩到 Drop 体末尾：放号与还帧同点
    /// （[`pt_tree_release`]，I5），入队与出队延迟队列同在 KL 窗内（I4）；KL 在
    /// 身的入口（SVC 类、`ht_drain_flush`）里守卫不放外层的锁，放号落在外层
    /// KL 窗内——KL→ASID 是 aspace 模块写明的正序嵌套。
    fn drop(&mut self) {
        // KL 窗（守卫形）罩住整个 Drop 体：注销、清账、归还判定、孤儿表重扫、
        // 延迟队列排水与放树句柄。
        let _kl = hal::kern_lock::kern_acquire_irqsave_reentrant();
        // ① 注销先行（KL 窗内；反查表原子臂无需 PT 锁）。
        deregister_demand_root(self.asid, self as *mut Vmar);
        // ⑤ 的输入：末持有者自树移出的归还数据。None = 非末持有者（树帧与
        // 号留给仍活着的持有者），或末持有者但树未死——后者构造上不可达
        // （根的 Drop 必置 dead，子要成末持有者根必已 Drop），防御面 = 不还。
        let mut dead_tree: Option<DeadTree> = None;
        {
            let _pt = pt_lock(self.asid);
            let was_dead = self.tree.dead.load(Ordering::Acquire);
            // ② PT 锁窗清账：写者串行同 unmap 先例；Reserved 跳过（null vmo
            // 不解引用——一级崩因防线）。
            for r in self.regions.iter() {
                if r.vmo.is_null() {
                    continue; // Reserved：无叶无账（allocate 只登记不填叶）
                }
                // 树活才清叶（叶死在先——顺序硬约束见方法注②）；树已死只
                // untrack（叶已在根的整树清零里没了，号可能已易主）。
                if !was_dead {
                    self.clear_leaves(r.start, r.len / PAGE_SIZE);
                }
                // SAFETY: Region 的 vmo 指针有效性 = 方法注「untrack_map
                // 解引用安全性」三政策重验；对象销毁中（Drop 后无任何读者
                // 经本对象到达 regions）。
                unsafe {
                    (*r.vmo).untrack_map(r.vmo_off, r.len);
                    if matches!(r.kind, RegionKind::Demand(_)) {
                        (*r.vmo).untrack_demand(r.len);
                    }
                }
            }
            if !was_dead {
                // ③ 根的拆树步（同窗）：置死亡门 → 本核脱离 → 整树清零。
                if self.is_root {
                    self.tree.dead.store(true, Ordering::Release);
                    if hal::current_ttbr0_pa() == self.l1_pa {
                        hal::activate_aspace(0, 0);
                        // 快照同步撤销：当前任务若在 eret 前被切走再切回，
                        // 按陈旧快照会把刚归还的帧当页表激活。
                        berry_sched::revoke_current_aspace(self.l1_pa);
                    }
                    self.tree.zero_all();
                }
                // ④ 收尾（锁窗内）：清叶/清零对走查可见 + 本核旧 TLB 项作废
                // + 他核广播（单核 TX=0 零扰动；回执收割面见方法注）。
                // SAFETY: 特权指令；EL1。
                unsafe { core::arch::asm!("dsb ish", options(nostack, preserves_flags)) };
                hal::tlbi_aside1(self.asid);
                hal::tlbshoot::broadcast();
            }
            // ⑤ 末持有者判定（I1）。子末持有者时本核理论不在树上（根 Drop 已
            // 脱离、此后无任务再上该树）——仍做一次本核脱离：I3 的本核侧由
            // 归还点自己保证，不依赖根 Drop 落在哪个核。
            let dead_now = was_dead || self.is_root;
            if dead_now
                && self.tree.is_last()
                && !self.tree.released.swap(true, Ordering::AcqRel)
            {
                if hal::current_ttbr0_pa() == self.l1_pa {
                    hal::activate_aspace(0, 0);
                    berry_sched::revoke_current_aspace(self.l1_pa);
                }
                // SAFETY: PT 锁窗内且为末持有者——此后无第二个访问者；take
                // 把账本整体移出（不分配），归还数据在下方 KL 窗内消费。
                let tables = unsafe { core::mem::take(&mut *self.tree.tables.get()) };
                dead_tree = Some(self.tree.handoff_dead(tables));
            }
        }
        // PT 锁已放（RAII）；以下仍在 KL 窗内（I4：绝不带 PT 锁自旋等待）。
        if let Some(t) = dead_tree {
            pt_tree_release_or_defer(t);
        }
        // 孤儿表重扫（跨表生命周期倒挂的零泄漏闭合）：上方清账步已把本 Vmar
        // 全部 Region 的映射计数与 demand 钉收回——在 `handle.rs` 孤儿表里
        // 等着的 VMO 令牌自此不再被任何 Region 指着，由重扫判得 refs==1 即
        // release（`Vmo::Drop` 还帧）。树已死的子末持有者路径同样走到这里
        // （子 Drop 也做 untrack）。KL 在身直入；PT 锁已放，嵌套序不破。
        crate::handle::orphan_rescan();
        // 排水点之一（I6）：本树处理完后顺手扫一遍延迟队列——仍被钉着的槽
        // 留待下一个排水点。
        // SAFETY: KL 窗内（上方门保证）——槽表唯一访问窗。
        unsafe { pt_dead_trees_sweep_locked() };
        // 放本 Vmar 的树句柄（KL 窗内、全部归还判定之后——I1 的读点在此之前；
        // 末枚即析构树对象）。此后不得再触 `self.tree`。
        self.tree.release();
    }
}

// ---- 页表帧回收（K1a）：死树延迟归还队列 ----
//
// I4 的载体：末持有者的 Drop 判得 I3 不满足（某核 TTBR0 仍钉着本树 ASID）
// 时，树帧不能就地还——进本队列，由排水点重判。定长槽表（零堆分配：账本
// Vec 是建表时分配的，入队只是整体移入）；槽满 = 帧与 ASID 一并泄漏并计数
// （[`PT_TREE_DEFER_OVERFLOW`]，只读口可观测），不 panic——Drop 路径无 panic
// 纪律，且「宁可泄漏不可还一帧仍被走查的表」。
//
// 互斥：入队（末持有者 Drop）与出队（排水点）全在 KL 窗内——跨核由 KL 串行，
// 无第二把锁；槽体的读写因此独占，`used` 位原子只为只读口 [`pt_dead_trees_len`]
// 的锁外读。
//
// 容量论证：双核形态下同一时刻至多两棵树被钉（每核 TTBR0 一个 ASID），正常
// 流转下队列长度不超过 2；64 槽是排水点失能时的缓冲，溢出即实现缺陷信号。

/// 延迟归还槽数（定长）。
const PT_DEAD_TREES_CAP: usize = 64;

/// 一棵待归还的死树（树级事实的值拷贝：`PtTree` 对象本身已随末持有者析构）。
struct DeadTree {
    l1_pa: usize,
    asid: u16,
    /// 中间表帧账本（L2/L3；L1 单列于 `l1_pa`）。
    tables: Vec<usize>,
}

/// 延迟归还槽：`used` 在位 = `tree` 为 `Some`。
struct DeadTreeSlot {
    used: AtomicBool,
    tree: UnsafeCell<Option<DeadTree>>,
}

// SAFETY: `tree` 的一切读写都在 KL 窗内（入队 = 末持有者 Drop，出队 = 排水
// 点），跨核互斥由 KL 承担；锁外读者只读 `used` 原子位。
unsafe impl Sync for DeadTreeSlot {}

static PT_DEAD_TREES: [DeadTreeSlot; PT_DEAD_TREES_CAP] =
    [const { DeadTreeSlot { used: AtomicBool::new(false), tree: UnsafeCell::new(None) } }; PT_DEAD_TREES_CAP];

/// 延迟队列溢出计数（单调只增）：每次溢出 = 一棵死树的表帧与 ASID 永久泄漏。
/// 为何不放号自保：号是 I3 的见证——仍被读到钉着时放号，等于把「钉着的核
/// 与重发的新号之间的隔离」全押在分配器的钉死掩码上，而该掩码不是 Drop 路径
/// 的不变量；按 I5 字面「还帧与放号同点」处理，泄漏可见可数。
static PT_TREE_DEFER_OVERFLOW: AtomicUsize = AtomicUsize::new(0);

/// I3 判据（模块头）：`asid` 是否仍被某个核的 TTBR0 钉着。ASID 0 无号可证
/// （内核空表恒以 0 号在役，镜像恒 0）——恒按钉着处理：这类树（现役调用面
/// 不存在）入队后常驻槽位，代价是泄漏而非误还。
fn pt_tree_asid_pinned(asid: u16) -> bool {
    asid == 0 || hal::active_cpu_asids().iter().any(|&x| x == asid)
}

/// 归还一组页表帧（KL 窗内调用）。`ALLOC_LOCK` 窗内只做 `free`——零分配、
/// 不取更外层锁；元数据异常只泄漏不 panic（`Vmo::decommit` 同款口径）。
fn free_pt_frames(frames: &[usize]) {
    crate::mm::with_frames(|fa| {
        for &pa in frames {
            let _ = fa.free(pa >> PAGE_SHIFT, 0);
        }
    });
}

/// 实际归还（KL 窗内调用；调用方已判 I3 满足）：中间表帧先还、L1 根帧后还
/// （叶到根的拆除序，惯例非约束——此刻无核走查本树），随后放号（I5 同点）。
fn pt_tree_release(l1_pa: usize, asid: u16, tables: &[usize]) {
    free_pt_frames(tables);
    free_pt_frames(&[l1_pa]);
    crate::aspace::free_asid(asid);
}

/// 末持有者的归还判定（KL 窗内调用；PT 锁窗外）：I3 满足就地归还，否则入
/// 延迟队列（I4）；槽满计数并泄漏。
fn pt_tree_release_or_defer(tree: DeadTree) {
    if !pt_tree_asid_pinned(tree.asid) {
        pt_tree_release(tree.l1_pa, tree.asid, &tree.tables);
        return;
    }
    for slot in PT_DEAD_TREES.iter() {
        if slot.used.load(Ordering::Relaxed) {
            continue;
        }
        // SAFETY: 空槽——KL 窗内唯一访问者（入队/出队同在 KL 窗）；先写槽体
        // 后以 Release 置位，锁外的 len 读者见位即见完整槽。
        unsafe {
            *slot.tree.get() = Some(tree);
        }
        slot.used.store(true, Ordering::Release);
        return;
    }
    PT_TREE_DEFER_OVERFLOW.fetch_add(1, Ordering::Relaxed);
}

/// KL 窗内的重判本体（调用方须已在 KL 窗内——公开入口 [`pt_dead_trees_sweep`]
/// 与 `Vmar` 的 `Drop` 两处）。逐槽重判 I3：满足即还帧、放号、清槽；仍被钉着
/// 的原位留待下一排水点。零等待、零分配。
unsafe fn pt_dead_trees_sweep_locked() {
    for slot in PT_DEAD_TREES.iter() {
        if !slot.used.load(Ordering::Acquire) {
            continue;
        }
        // SAFETY: `used` 在位 ⇒ 槽体已发布，此后只有 KL 窗内的本函数会动它；
        // 当前即在 KL 窗内。
        let cell = slot.tree.get();
        // SAFETY: 同上；只读判据。
        if unsafe { (*cell).as_ref().is_some_and(|t| pt_tree_asid_pinned(t.asid)) } {
            continue; // 仍被钉着：原位留给下一排水点
        }
        // SAFETY: 同上；take 把槽体整体移出（None = 位在槽空的不可达态——
        // 不还帧，只清位）。账本 Vec 在本语句末析构——已在 `ALLOC_LOCK` 窗外
        // （pt_tree_release 返回即放）。
        if let Some(t) = unsafe { (*cell).take() } {
            pt_tree_release(t.l1_pa, t.asid, &t.tables);
        }
        slot.used.store(false, Ordering::Release);
    }
}

/// 排水点（页表帧回收刀）：重判延迟队列里的每棵死树，I3 满足即归还表帧并
/// 放号。排水点两面——本入口（`process.rs` `ht_drain_flush_bounded` 的 KL 窗开头，
/// ktest 另有多处直调）与每个 Vmar 的 Drop 尾（直调 `_locked` 形，不经本入口）。经
/// irqsave 守卫取 KL（`Vmar::drop` 同款）：先屏蔽中断再物理
/// 取（雷 2 纪律），已在身则不重取，出口只放所取之锁并恢复入口 DAIF——调用者
/// 在解蔽态直调也安全，现役调用点都在屏蔽态、行为不变。零等待：仍被钉着的槽
/// 原位留给下一排水点。
pub fn pt_dead_trees_sweep() {
    let _kl = hal::kern_lock::kern_acquire_irqsave_reentrant();
    // SAFETY: KL 窗内（守卫保证）。
    unsafe { pt_dead_trees_sweep_locked() };
}

/// 延迟队列在册棵数（只读口——诊断与 ktest；锁外读 `used` 位，不为快照一致性）。
pub fn pt_dead_trees_len() -> usize {
    PT_DEAD_TREES
        .iter()
        .filter(|s| s.used.load(Ordering::Acquire))
        .count()
}

/// 延迟队列溢出累计（只读口；恒 0 为期望态，非 0 即有死树帧与 ASID 泄漏）。
pub fn pt_tree_defer_overflow() -> usize {
    PT_TREE_DEFER_OVERFLOW.load(Ordering::Relaxed)
}

/// 只读走查任意表树的 L3 叶描述符（3-2：syscall copy 路径的用户缓冲校验——
/// 经**当前 TTBR0**（= 调用者自身表）逐页查 AP 位）。L1/L2 只可能是表描述符
/// （bit1=1；用户树由 `next_table` 独家产出），L3 须页描述符（bit0=1）；任一层
/// 缺失/形态不符 → `None`。AP 位 [7:6] 由调用方解读（00=仅 EL1 读写、
/// 01=EL0/EL1 读写、10=EL1 只读、11=EL0/EL1 只读）。
///
/// 读者窗纪律（S-4 4-2，判例 §A113 walk+copy 同窗铁律）：调用方（syscall
/// copy 链）须在持本表树 AS 的 PT 锁窗内（[`pt_lock_current`]）走查并完成
/// store——封死「走查通过后写者撤页」的 TOCTOU 窗。
pub(crate) fn walk_leaf(l1_pa: usize, va: usize) -> Option<u64> {
    /// L3 页描述符有效位（bit0）。
    const PAGE_VALID: u64 = 1;
    let l1 = table_base(l1_pa);
    let e0 = unsafe { l1.add((va >> L1_SHIFT) & IDX_MASK).read_volatile() };
    if e0 & TABLE_BIT == 0 {
        return None;
    }
    let l2 = table_base((e0 as usize) & ADDR_MASK as usize);
    let e1 = unsafe { l2.add((va >> L2_SHIFT) & IDX_MASK).read_volatile() };
    if e1 & TABLE_BIT == 0 {
        return None;
    }
    let l3 = table_base((e1 as usize) & ADDR_MASK as usize);
    let leaf = unsafe { l3.add((va >> L3_SHIFT) & IDX_MASK).read_volatile() };
    (leaf & PAGE_VALID != 0).then_some(leaf)
}

/// 表 PA → 经 direct map 的表基指针（walk_leaf 用——walk 不持 Vmar 对象，
/// 不能走 `Vmar::table_of`）。
fn table_base(pa: usize) -> *mut u64 {
    phys_to_virt(pa) as *mut u64
}

// ---- 描述符位域钉板（编译期）----
//
// 同一组硬件事实有两处写本：编码器在 HAL（`table_descriptor` / `page_descriptor`、
// `AP_*` / `PXN` / `UXN`），解码与改权在本文件（`TABLE_BIT` / `ADDR_MASK` / `AP_MASK` /
// `IDX_MASK` 与三级走查的移位）。这里逐位对账——哪一边动了、另一边没跟，编译期就红。
// 位域本身的参照是 ARM ARM D8.2（VMSAv8-64 stage-1 描述符），可机读的同文见 Linux
// arm64 `arch/arm64/include/asm/pgtable-hwdef.h`：`PTE_TYPE_PAGE` = `PMD_TYPE_TABLE`
// = 3 << 0、`PTE_USER`（AP[1]）= 1 << 6、`PTE_RDONLY`（AP[2]）= 1 << 7、`PTE_PXN` =
// 1 << 53、`PTE_UXN` = 1 << 54。HAL 的 `PTES_PER_TABLE` 没有再导出，这里钉不到。

/// 三级走查的索引起始位：L1 索引盖 VA[38:30]，L2 盖 VA[29:21]，L3 盖 VA[20:12]
/// （T0SZ=25）。走查与分段尾巴（2MiB 段）都从这里取，几何钉板见文件末尾。
const L1_SHIFT: u32 = 30;
/// 见 [`L1_SHIFT`]。
const L2_SHIFT: u32 = 21;
/// 见 [`L1_SHIFT`]。
const L3_SHIFT: u32 = 12;

/// 改权掩码：[`Vmar::protect`] 先清掉、再按新区间权限写回的位（AP 字段 + 执行禁止两位）。
/// 每一档 [`Perm`] 能置的位都必须落在里面，否则降权会残留上一档的位。
const PERM_MASK: u64 = AP_MASK | hal::PXN | hal::UXN;

const _: () = {
    // 硬件位域。
    assert!(TABLE_BIT == 1 << 1);
    assert!(AP_MASK == ((1 << 6) | (1 << 7)));
    assert!(ADDR_MASK == 0x0000_FFFF_FFFF_F000);
    assert!(IDX_MASK == 0x1ff);
    assert!(hal::PXN == 1 << 53);
    assert!(hal::UXN == 1 << 54);
    // AP[2:1] 的硬件编码（`walk_leaf` 头注是同一张表）：00 仅 EL1 读写、01 EL0/EL1 读写、
    // 10 EL1 只读（EL0 不可访问）、11 EL0/EL1 只读。
    assert!(hal::AP_RO == 0b10 << 6);
    assert!(hal::AP_USER_RW == 0b01 << 6);
    assert!(hal::AP_USER_RO == 0b11 << 6);
    // 一张表恰是一页：512 槽 × 8 字节。
    assert!(PTES * core::mem::size_of::<u64>() == PAGE_SIZE);
    // 走查的层数盖得住用户 VA 上界：三级 × 9 位索引 + 页内 12 位 = 39 位。上界挪了
    // 而层数没跟（或反过来），高位 VA 会折进低槽——别名。索引掩码须是连续的低位。
    const IDX_BITS: u32 = IDX_MASK.count_ones();
    assert!(IDX_BITS == 9);
    assert!(IDX_MASK == (1 << IDX_BITS) - 1);
    assert!(L1_SHIFT + IDX_BITS == USER_VA_TOP.trailing_zeros());
    assert!(L2_SHIFT + IDX_BITS == L1_SHIFT);
    assert!(L3_SHIFT + IDX_BITS == L2_SHIFT);
    assert!(L3_SHIFT == PAGE_SHIFT);
    // 编码器（HAL）→ 解码器（本文件）：表描述符的有效位是 bit0、表位是 bit1，固定位
    // 不落在地址段里；走查按 ADDR_MASK 取回的表地址就是写进去的那个。
    const TABLE_FLAGS: u64 = hal::table_descriptor(0);
    assert!(TABLE_FLAGS == (1 | TABLE_BIT));
    assert!((TABLE_FLAGS & ADDR_MASK) == 0);
    const TABLE_PA: usize = 0x0000_1234_5678_9000;
    assert!((hal::table_descriptor(TABLE_PA) as usize) & ADDR_MASK as usize == TABLE_PA);
    // 叶（页描述符）：有效位同 bit0（`walk_leaf` 的 PAGE_VALID），固位（属性、共享性、
    // AF、nG）不落在地址段里。
    const LEAF_FIXED: u64 = hal::page_descriptor(0, hal::ATTR_NORMAL, hal::SH_INNER);
    assert!((LEAF_FIXED & 1) == 1);
    assert!((LEAF_FIXED & ADDR_MASK) == 0);
    // 改权掩码盖得住每一档权限位（降权不残留）；权限位与叶的固定位不相交（写叶是按位 OR）；
    // 改权掩码碰不到固定位（改权不清内存属性）。
    assert!((Perm::Rw.ap() & !PERM_MASK) == 0);
    assert!((Perm::Ro.ap() & !PERM_MASK) == 0);
    assert!((Perm::UserRw.ap() & !PERM_MASK) == 0);
    assert!((Perm::UserRx.ap() & !PERM_MASK) == 0);
    assert!((Perm::UserRo.ap() & !PERM_MASK) == 0);
    assert!((Perm::Ro.ap() & LEAF_FIXED) == 0);
    assert!((Perm::UserRw.ap() & LEAF_FIXED) == 0);
    assert!((Perm::UserRx.ap() & LEAF_FIXED) == 0);
    assert!((Perm::UserRo.ap() & LEAF_FIXED) == 0);
    assert!((PERM_MASK & LEAF_FIXED) == 0);
};
