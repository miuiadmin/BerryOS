//! 每任务用户地址空间的组装层（2b-2 引入；2b-3 起填表改走 **Vmar/Vmo 正式映射
//! 路径**，手工 L2/L3 填表退役）。ASID 记账与激活约定不变（`内存管理设计.md`
//! §5.1/§5.2）。

use crate::vmar::{Perm, Vmar};
use crate::vmo::Vmo;
use berry_mm::asid::AsidAllocator;
use berry_mm::va::PAGE_SIZE;
use berry_hal_aarch64::kern_lock::TicketSpinLock as SpinLock;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, Ordering};

/// 测试/任务私有页的低半 VA（页 1——Vmar root 管辖界 `[0x1000, USER_VA_TOP)`，
/// 页 0 留作 NULL 解引用保护区，2b-4 起对用户禁 0 页）。
pub const USER_VA: usize = 0x1000;

/// 全局 ASID 分配器（S-4 4-3 起双核并发——`sys_process_create` 于任一核
/// SVC 窗调用，计数器推进由 [`ASID_LOCK`] 互斥）。宽度首用时探测注入。
static mut ASIDS: Option<AsidAllocator> = None;

/// ASID 分配器公平 FIFO Ticket 自旋锁（64B 缓存行对齐；#62 Lock-Model Wave 2
/// 升级自 TTAS `AtomicBool`）。锁序第六层位：KL/分配器之下、打印之上
/// （`SMP-S4实施设计草案.md` §3.2）——持 KL 窗内取本锁 = 正序嵌套。持锁窗只护
/// 计数器推进（取号 + 回卷代数 bump），无等待、无打印、无分配。取锁期由
/// [`AsidLockGuard`] 统一保存/屏蔽并在析构时恢复 `DAIF`，消除可抢占内核任务窗
/// （asidroll 测试）下的同核抢占死锁与 `lockdep` 跨流风险。
static ASID_LOCK: SpinLock = SpinLock::new();

/// [`ASID_LOCK`] 的内部 RAII 持锁守卫：自动维护 `DAIF` 保存/恢复、`lockdep`
/// `CLASS_ASID` 记账与公平 FIFO Ticket 锁释放，早退路径永不漏锁；内嵌
/// `PhantomData<*const ()>` 强制 `!Send`，禁止持锁守卫跨核移交。
#[must_use]
struct AsidLockGuard {
    saved_daif: u64,
    _not_send: PhantomData<*const ()>,
}

/// 取 ASID 锁（irqsave + 公平 FIFO Ticket），返回自动放锁的 [`AsidLockGuard`]。
#[inline]
fn asid_lock() -> AsidLockGuard {
    let saved_daif = berry_hal_aarch64::irq_save();
    berry_hal_aarch64::disable_irq();
    // G3-3 lockdep（g3-3c）：物理取点记账——集中本函数覆盖全部取点
    // （try_alloc_asid / free_asid / asid_active_count / asid_force_near_roll）；
    // feature 关 = 编译消除。
    #[cfg(feature = "lockdep")]
    berry_hal_aarch64::lockdep::acquire(berry_hal_aarch64::lockdep::CLASS_ASID);
    ASID_LOCK.acquire();
    AsidLockGuard {
        saved_daif,
        _not_send: PhantomData,
    }
}

/// 放 ASID 锁：`lockdep` `CLASS_ASID` 出栈 → 释放公平 Ticket 锁 → 恢复入口 `DAIF`。
#[inline]
fn asid_unlock(saved_daif: u64) {
    // G3-3 lockdep（g3-3c）：物理放点统一收口于 RAII 守卫 Drop。
    #[cfg(feature = "lockdep")]
    berry_hal_aarch64::lockdep::release(berry_hal_aarch64::lockdep::CLASS_ASID);
    ASID_LOCK.release();
    berry_hal_aarch64::irq_restore(saved_daif);
}

impl Drop for AsidLockGuard {
    #[inline]
    fn drop(&mut self) {
        asid_unlock(self.saved_daif);
    }
}

/// 启动自检已过标记（[`tcr_self_check`] 首次调用后恒真）。
static TCR_SELF_CHECKED: AtomicBool = AtomicBool::new(false);

/// 一次性启动自检（mm 总体设计第二节第 1 项）：`TCR_EL1.AS` 置位当且仅当
/// `asid_bits()` 为 16——分配器位宽与硬件解释宽度须是同一探测值的两个消费者，
/// 失配即 256 及以上的地址空间与低 8 位同号者共用 TLB 标签而串表。首个取号者
/// 在 [`ASID_LOCK`] 之外做（panic 时不持锁）；读回面是 HAL `tcr_as_set`。
fn tcr_self_check() {
    if TCR_SELF_CHECKED.load(Ordering::Acquire) {
        return;
    }
    let as_set = berry_hal_aarch64::tcr_as_set();
    let bits = berry_hal_aarch64::asid_bits();
    assert!(
        as_set == (bits == 16),
        "ASPACE：TCR_EL1.AS 与 asid_bits 不一致（mm 总体设计第二节第 1 项）：tcr_as={} asid_bits={} tcr_el1={:#x}",
        as_set,
        bits,
        berry_hal_aarch64::tcr_el1()
    );
    TCR_SELF_CHECKED.store(true, Ordering::Release);
}

/// 尝试分配一个空闲且未在任一核 `TTBR0_EL1` 钉死的 ASID（F0-2 分代位图
/// 形；首调用惰性初始化）。S-4 4-3 锁形不变：计数器/位图推进由
/// [`ASID_LOCK`] 互斥（原「单核顺序访问」假设随 `sys_process_create`
/// 双核化失效）；回卷 quiesce 恒在**锁外**——锁内取号 + 回卷代数 bump
/// （代数序 = 取号序），rolled 即放锁，锁外 [`roll_quiesce_arm`]（本核
/// 全量失效 + 广播置闩，**不等待**——SVC 路等待归 dispatch 尾，内核任务
/// 路显式驱动）。单核（boot 前期 / ktest）零争用直过，arm 短路为仅本地
/// 失效（与 4-3 前行为零漂移）。全范围满载时返回 `None`，供
/// `sys_process_create` 折返 `-ENOMEM`，严禁重复发放活跃号击穿 TLB 隔离。
///
/// 钉死掩码在新次序下仍偏保守（页表帧回收刀 K1a 第 6 件：`mmu.rs` 把
/// `ACTIVE_CPU_ASID` 的发布移到硬件切换的 `isb` 之后）：掩码只对**空闲**
/// 号有意义，而本函数锁外读到的镜像要么是某核当前真在用的号、要么是刚被
/// 换下但仍在用的旧号——窗内刚载入的新号恒属正在被激活的活树（在用号不
/// 在可发放集合里），少报它不改变发放结果。
pub fn try_alloc_asid() -> Option<u16> {
    tcr_self_check();
    let pinned = berry_hal_aarch64::active_cpu_asids();
    let picked = {
        let _guard = asid_lock();
        // SAFETY: ASID_LOCK 临界区（互斥且已屏蔽 IRQ）；惰性初始化同临界区内完成。boot
        // DAIF 窗 / SVC 屏蔽窗 / 测试任务窗均可达，持锁窗有界（纯位图操作）。
        unsafe {
            let slot = &raw mut ASIDS;
            if (*slot).is_none() {
                *slot = Some(AsidAllocator::new(berry_hal_aarch64::asid_bits()));
            }
            let res = (*slot).as_mut().unwrap().try_alloc(&pinned);
            if let Some((_, true)) = res {
                berry_hal_aarch64::tlbshoot::roll_gen_bump();
            }
            res
        }
    };
    if let Some((asid, rolled)) = picked {
        if rolled {
            // 锁外武装：本核全量失效 + 广播置闩（本函数绝不等待）。
            berry_hal_aarch64::tlbshoot::roll_quiesce_arm();
        }
        Some(asid)
    } else {
        None
    }
}

/// 取一个新 ASID（boot / ktest 可信语境便捷形；耗尽即 panic——生产路径
/// 用 [`try_alloc_asid`]）。
pub fn alloc_asid() -> u16 {
    try_alloc_asid().expect("alloc_asid: 硬件可用 ASID 全部耗尽")
}

/// 归还已销毁根地址空间的 ASID（F0-2 分代位图：位图精确跟踪在用号，
/// 归还后可安全复用；`0` 或重复释放为空操作）。
pub fn free_asid(asid: u16) {
    if asid == 0 {
        return;
    }
    let _guard = asid_lock();
    // SAFETY: ASID_LOCK 临界区（互斥且已屏蔽 IRQ）。
    unsafe {
        let slot = &raw mut ASIDS;
        if let Some(alloc) = (*slot).as_mut() {
            alloc.free(asid);
        }
    }
}

/// 只读口：分配器当前在用（已发放未归还）的非零 ASID 数。页表帧回收刀的
/// 「放号恰一次」判据面——号与表帧同点归还，ktest 以本计数的增减对拍
/// Drop 与排水点；锁外无一致快照保证（诊断与单线程 ktest 语境用）。
pub fn asid_active_count() -> usize {
    let _guard = asid_lock();
    // SAFETY: ASID_LOCK 临界区（互斥且已屏蔽 IRQ）；分配器未建（首次取号前）按 0 计。
    unsafe {
        (*(&raw mut ASIDS))
            .as_mut()
            .map_or(0, |a| a.active_count())
    }
}

/// 测试注入（fw_cfg `opt/berry/asidroll` 门内专用——smoke-smp 相 4）：
/// 计数器快进到回卷前，下次 [`alloc_asid`] 即真回卷。生产路径零调用。
pub fn asid_force_near_roll() {
    let _guard = asid_lock();
    // SAFETY: ASID_LOCK 临界区（同 alloc_asid——互斥且已屏蔽 IRQ + 惰性初始化同窗）。
    unsafe {
        let slot = &raw mut ASIDS;
        if (*slot).is_none() {
            *slot = Some(AsidAllocator::new(berry_hal_aarch64::asid_bits()));
        }
        (*slot).as_mut().unwrap().force_near_roll();
    }
}

/// 一个最小任务地址空间：root Vmar + 一页 VMO 映在 `USER_VA`（Normal RW，nG=1）。
///
/// 2b-3 起内部为「`Vmar::new_root` + `Vmo::create/commit/write` + `map`」——
/// 即 2b-4 进程组装的同一条路径；`ttbr0_pa`/`asid`/`activate` 对外不变。
pub struct MiniAspace {
    /// L1 表 PA——`hal::activate_aspace` / `Task::ttbr0` 用的就是它。
    pub ttbr0_pa: usize,
    /// 本空间 ASID。
    pub asid: u16,
    /// 表树属主（`ttbr0_pa` 即其根）。
    vmar: Vmar,
    /// 私有页后备所有权（页归 VMO）。**Box 形（2026-11-22 帧归还刀 UAF 修）**
    /// ：`Region.vmo` 存 map 时的对象地址——旧形把栈局部映射后随 `Self`
    /// 构造/返回**移动两次**，`Vmar::Drop` 清账解引用即悬空（ktest
    /// `test_aspace` 的 a/b 栈 Drop 实崩：untrack_map 读死帧垃圾当
    /// `slots.ptr`，FAR=`MAGIC_A`=0x00A5_C0DE_0000_0001——test_aspace 常量
    /// 溢写死栈位判例；同形先例 `dpg.rs` init「先泄漏后映射」注）。Box 目标
    /// 堆地址恒定：指针跨构造移动、跨 Drop 存活。字段序 = Drop 序（声明序）
    /// ：`vmar` 先落（清账 untrack——此刻 `_vmo` 活）→ `_vmo` 后落（mapcnt
    /// 已归零 → `Vmo::Drop` 还帧）。
    _vmo: alloc::boxed::Box<Vmo>,
}

impl MiniAspace {
    /// 建空间并在私有页首写 `magic`（任务体/测试用来自证「我在自己的空间里」）。
    pub fn new(asid: u16, magic: u64) -> Self {
        let mut vmar = Vmar::new_root_global(asid).expect("MiniAspace: 建 root Vmar（boot 可信语境）");
        // **先入堆再映射**（Region.vmo 地址恒定契约——栈局部映射后移动即
        // 悬空，见字段注；dpg.rs init 同款正序，Box 形 = 保留 Drop 还帧面）。
        let mut vmo = alloc::boxed::Box::new({
            let mut v = Vmo::create(PAGE_SIZE).expect("MiniAspace: 装 VMO（boot 可信语境）");
            v.commit_global(0, PAGE_SIZE).expect("MiniAspace: commit 私有页");
            v.write(0, &magic.to_le_bytes()).expect("MiniAspace: 写 magic");
            v
        });
        vmar.map_global(&mut vmo, USER_VA, 0, PAGE_SIZE, Perm::Rw)
            .expect("MiniAspace: map 私有页");
        Self { ttbr0_pa: vmar.ttbr0_pa(), asid: vmar.asid(), vmar, _vmo: vmo }
    }

    /// 激活本空间（TTBR0+CONTEXTIDR+`tlbi aside1is`，见 HAL）。
    pub fn activate(&self) {
        self.vmar.activate();
    }

    /// 经**当前 TTBR0** 读 `USER_VA`（证翻译——须已激活本空间或等价表）。
    pub fn read_va(&self) -> u64 {
        // SAFETY: 只读一页 Normal 映射（未映射则同步异常——测试语境即断言失败信号）。
        unsafe { (USER_VA as *const u64).read_volatile() }
    }

    /// 经当前 TTBR0 写 `USER_VA`。
    pub fn write_va(&self, v: u64) {
        // SAFETY: 写自身映射页（同上）。
        unsafe { (USER_VA as *mut u64).write_volatile(v) };
    }
}
