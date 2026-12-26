//! 内核内存管理初始化：帧分配器的静态后备 + 一次初始化的全局实例。
//!
//! 后备与全局实例是 `static mut`，启动单线程期一次 init；运行期的并发访问由第 5 层
//! [`ALLOC_LOCK`] 保护——锁版取口 [`with_frames`] 与 [`frames_locked`]，裸口 [`frames`]
//! 只许单线程窗的调用者（见其函数文档）。全局单例不换形，换的是访问纪律。
//!
//! 后备放 BSS（boot.asm 已清零）：一块按 HAL 最大窗定容的整页池 [`FRAME_META_POOL`]，
//! [`init`] 按本靴实际页数切出四段后备（布局单源 `berry_mm::frame::BackingLayout`），
//! 未用尾巴整页归还空闲池。`FrameAllocator` 借 `'static` 后备。
//!
//! V-1b 起构造口径 = **全窗** `[RAM_BASE, RAM_TOP)` + 显式 [`reserve`]：
//! 1. **无条件先保内核自身足迹** `[RAM_BASE, kernel_end)`（两条路同源）——
//!    `__kernel_end` 是内核真相：含 256KiB 主栈（链接脚本用纯 `. += 0x40000`
//!    保留、**不进任何 PT_LOAD**——装载器与固件图都看不见它；2026-10 EFI
//!    实测错位：__kernel_end=168 页 vs 固件 md0 只认领 PT_LOAD 窗 104 页，
//!    错位 64 页被固件图标 Conventional，不先保则 buddy 把主栈页发给新任务
//!    当内核栈 = 主任务栈被踩、ret 到 0 崩——V-1b 首版实踩）。
//! 2. EFI 路（handoff 携 memmap）：整图形状校验（`map_ok`）→ 两遍走图——
//!    pass 1 全描述符校验（任一 Bad → **整图拒绝降级**，绝不走半张图）；
//!    pass 2 非 Conventional 段逐段 reserve。打 `MMAP ok segs=<n> pages=<N>`
//!    （EFI 路专属标记；QEMU 路零新增输出）。md0 与内核足迹交叠保留幂等。
//! 3. QEMU `-kernel` 路（无 handoff）/坏图降级路：只有第 1 步。
//!
//! 分配序口径（诚实声明）：全窗 + reserve 前缀与旧「base=kernel_end」构造
//! **不保分配序**——旧构造小碎片在窗尾（首分配 ≈ RAM 顶），新构造在保留
//! 上界（首分配 = kernel_end 页）。两侧同为合法 buddy 序、可分配总量守恒
//! （buddy 测试 `reserve_prefix_*` 钉板）；smoke 零漂移不依赖分配序（标记
//! 全是逻辑断言，PA 不进输出/断言）。
//!
//! `static_mut_refs` 的良定义来自两点：启动单线程期的唯一写者，与运行期 `ALLOC_LOCK` 的独占。
#![allow(static_mut_refs)]

use berry_hal_aarch64::{RAM_BASE, RAM_TOP, RAM_TOP_DEFAULT};
use berry_hal_aarch64::kern_lock::TicketSpinLock as SpinLock;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use berry_mm::frame::{BackingLayout, FrameAllocator};
use berry_mm::va::PAGE_SIZE;
use berry_tierface::HardwareCaps;

/// F0-3：第 5 层（`CLASS_ALLOC`，rank 5：位于 `TABLE`/`PT` 之内、`ASID`/`PRINT` 之外）
/// 物理帧与 Slab 小对象统一分配器公平 FIFO Ticket 自旋锁（64B 缓存行对齐，非重入；
/// #62 Lock-Model Wave 2 升级自 TTAS `AtomicBool`）。锁内的帧操作面：堆 `SlabHeap` 的
/// alloc/dealloc、`Vmo::drop` 与 `commit_global`/`decommit_global`、[`allocated_pages`]
/// （都经 [`alloc_lock`]、[`with_frames`]、[`frames_locked`]）；KL 窗内的裸口 [`frames`]
/// 调用者不取本锁。
static ALLOC_LOCK: SpinLock = SpinLock::new();
/// 帧窗取锁累计：[`with_frames`] 取锁成功的次数——堆的直取 [`alloc_lock`]（slab 路径）
/// 不计。ktest 用它把「出帧经 `ALLOC_LOCK`」与同窗内恰好也取锁的堆分配分开数（锁版
/// `map_global` 首次映页时 `regions` 的预留走堆，会混进 `ALLOC_ACQ`）。Relaxed——纯计数。
static ALLOC_FRAME_WINS: AtomicU64 = AtomicU64::new(0);
/// `ALLOC_LOCK` 持有者镜像（同核重入检查与 [`alloc_lock_held`] 的判据）：0 = 无人持，
/// n+1 = 核 n 持。维护序同 `kern_lock` 的 `KL_HELD`：取锁成功即置，放锁**先清再放**
/// （先放后清 = 别核立刻取锁置新值、被本核迟到的清写覆盖 = 判据丢失）。检查点读的是
/// 本核自己写的值，无撕裂窗口。
static ALLOC_HOLDER: AtomicUsize = AtomicUsize::new(0);
/// `ALLOC_LOCK` 取锁成功累计（按次计；Relaxed——纯计数无序语义）。消费面 = ktest
/// `heap_alloc_lock`（堆入锁后一轮分配释放须推进计数）。
static ALLOC_ACQ: AtomicU64 = AtomicU64::new(0);
/// `ALLOC_LOCK` 争用累计（按趟计非按轮计：快路径 `try_acquire` 失手即记 +1 后转入公平
/// FIFO Ticket 排队，同 `kern_lock` 的 `KL_CONTENDED_CAS` 口径；Relaxed）。双核争用
/// 观测面——单核 boot/ktest 窗恒 0。
static ALLOC_CONTENDED: AtomicU64 = AtomicU64::new(0);

/// `ALLOC_LOCK` RAII 守卫（自带 `DAIF` 保存/恢复、`lockdep` `CLASS_ALLOC` 记账与 `!Send` 约束）。
///
/// `#[must_use]`：守卫一落地即持锁，即刻析构等于没取。裸语句 `alloc_lock();` 编译期出
/// 告警；`let _ = alloc_lock();` 是编译器认可的消警写法，不拦——跨语句持锁只能绑定具名
/// 变量（`let _g = alloc_lock();`），`#[must_use]` 管不到 `let _` 形。
#[must_use]
pub struct AllocGuard {
    saved_daif: u64,
    _not_send: PhantomData<*const ()>,
}

/// 取 `ALLOC_LOCK`（公平 FIFO Ticket；irqsave）。入口先快照 `DAIF` 并屏蔽，再做同核重入检查：
/// 本锁非重入，持锁窗内（[`with_frames`] 闭包内、[`frames_locked`] 借用期）再入即
/// 同核硬自旋死锁——检查常开不走 `debug_assert`（release 面重入是静默挂死），
/// 命中即 panic；检查先于 lockdep 记账，panic 时链上不留半枚取锁词条。重入 panic 时
/// 本核仍持着锁（不放），对核下一次取 `ALLOC_LOCK` 即关中断自旋——系统停在这一刻，
/// 比静默挂死多出三行取证。
#[inline]
pub fn alloc_lock() -> AllocGuard {
    let saved_daif = berry_hal_aarch64::irq_save();
    berry_hal_aarch64::disable_irq();
    let me = berry_hal_aarch64::smp::cpu_id() + 1;
    if ALLOC_HOLDER.load(Ordering::Relaxed) == me {
        panic!("ALLOC_LOCK 同核重入——ALLOC 窗内触发了堆分配或帧操作（with_frames 闭包禁令）");
    }
    #[cfg(feature = "lockdep")]
    berry_hal_aarch64::lockdep::acquire(berry_hal_aarch64::lockdep::CLASS_ALLOC);
    if !ALLOC_LOCK.try_acquire() {
        ALLOC_CONTENDED.fetch_add(1, Ordering::Relaxed);
        ALLOC_LOCK.acquire();
    }
    ALLOC_HOLDER.store(me, Ordering::Relaxed);
    ALLOC_ACQ.fetch_add(1, Ordering::Relaxed);
    AllocGuard {
        saved_daif,
        _not_send: PhantomData,
    }
}

impl Drop for AllocGuard {
    #[inline]
    fn drop(&mut self) {
        #[cfg(feature = "lockdep")]
        berry_hal_aarch64::lockdep::release(berry_hal_aarch64::lockdep::CLASS_ALLOC);
        ALLOC_HOLDER.store(0, Ordering::Relaxed); // 先清镜像再放锁（见 ALLOC_HOLDER 注）
        ALLOC_LOCK.release();
        berry_hal_aarch64::irq_restore(self.saved_daif);
    }
}

/// `ALLOC_LOCK` 是否正被任一核持有（ktest 往返自证：分配与释放返回后须为假）。
pub fn alloc_lock_held() -> bool {
    ALLOC_LOCK.is_locked()
}

/// `ALLOC_ACQ` 读口：`ALLOC_LOCK` 取锁成功累计。
pub fn alloc_acquires() -> u64 {
    ALLOC_ACQ.load(Ordering::Relaxed)
}

/// `ALLOC_FRAME_WINS` 读口：帧窗（[`with_frames`]）取锁累计。
pub fn alloc_frame_wins() -> u64 {
    ALLOC_FRAME_WINS.load(Ordering::Relaxed)
}

/// `ALLOC_CONTENDED` 读口：`ALLOC_LOCK` 外层 CAS 失败累计（双核争用观测面）。
pub fn alloc_contended() -> u64 {
    ALLOC_CONTENDED.load(Ordering::Relaxed)
}


/// buddy 后备定容：按整段 RAM 计（RAM 几何来自 HAL 平台常量；2026-12-03 扩至 1GiB）。
const MAX_PAGES: usize = (RAM_TOP - RAM_BASE) / PAGE_SIZE; // 262144（1GiB 上限）
/// 后备池总字节数（按 1GiB 窗上限向上对齐到 4KiB 整页：242 页 = 968KiB）。
/// 四片后备（`free` / `order` / `bmaps` / `sums`）线性排在一块整页池里，布局单源在
/// `berry_mm::frame::BackingLayout`；启动时只按本靴实际页数切用前段，余下整页尾巴在
/// [`init`] 末尾归还 buddy——小内存机不再为未用窗口付常驻保留页（128MiB 机归还 211 页、
/// 36MiB 机归还 233 页，1GiB 机归还 0 页）。
const FRAME_META_POOL_BYTES: usize =
    BackingLayout::for_pages(MAX_PAGES).used_bytes_aligned(PAGE_SIZE);
/// 后备池页数（[`FRAME_META_POOL_BYTES`] / 4KiB = 242；ktest 对账口）。
pub(crate) const FRAME_META_POOL_PAGES: usize = FRAME_META_POOL_BYTES / PAGE_SIZE;

/// 整页对齐的 buddy 后备静态池（放 BSS，开机汇编已清零；首尾皆 4KiB 对齐，不与其他静态量共页）。
#[repr(C, align(4096))]
struct FrameMetaPool([u8; FRAME_META_POOL_BYTES]);

static mut FRAME_META_POOL: FrameMetaPool = FrameMetaPool([0; FRAME_META_POOL_BYTES]);

/// 本靴从 buddy 后备池归还给空闲池的整页数（[`init`] 定下后只读，ktest 对账用）。
static META_RECLAIMED_PAGES: AtomicUsize = AtomicUsize::new(0);

/// 全局帧分配器（`init()` 后可用）。
static mut FRAMES: Option<FrameAllocator<'static>> = None;

/// 本靴帧窗的顶（PA，开区间端点）——[`init`] 构造帧分配器时定下，此后只读；
/// 0 = 尚未 init。只读口给界检用（`dtb::boot_slice`）；帧分配器本身仍只经
/// [`frames`] 一族访问。
static RAM_TOP_ACTUAL: AtomicUsize = AtomicUsize::new(0);

/// 本靴帧窗顶的来历：`true` = EFI 路，按交接结构定；`false` = `-kernel` 直加载
/// 路。与 [`RAM_TOP_ACTUAL`] 同在 [`init`] 里定下，此后只读；[`init`] 之前为 `false`。
static RAM_TOP_FROM_HANDOFF: AtomicBool = AtomicBool::new(false);

/// `-kernel` 直加载路是否显式覆盖了帧窗顶（设备树 `/memory` 或 fw_cfg `opt/berry/ram-mib`）。
static RAM_TOP_OVERRIDDEN: AtomicBool = AtomicBool::new(false);

/// Wave 9（6D Tiering 内存消费面）：启动期实测可用物理 RAM 字节数与派生策略缓存（全原子，零 `static mut`）。
const DEFAULT_MEM_POLICY: berry_mm::MemPolicy = berry_mm::mem_policy_for_bytes(0, 0);
static TIER_RAM_BYTES: AtomicUsize = AtomicUsize::new(0);
static TIER_MEMORY_TIER: AtomicU8 = AtomicU8::new(berry_mm::MemoryTier::M0Constrained as u8);
static TIER_SHELL_HEAP_LIMIT_KIB: AtomicU32 =
    AtomicU32::new(DEFAULT_MEM_POLICY.shell_heap_limit_kib);
static TIER_TEXTURE_CACHE_LIMIT_KIB: AtomicU32 =
    AtomicU32::new(DEFAULT_MEM_POLICY.texture_cache_limit_kib);
static TIER_MAX_CACHED_APPS: AtomicU16 = AtomicU16::new(DEFAULT_MEM_POLICY.max_cached_apps);
static TIER_MAX_TOMBSTONES: AtomicU16 = AtomicU16::new(DEFAULT_MEM_POLICY.max_tombstones);
static TIER_AMGRAD_DEBOUNCE_MS: AtomicU16 = AtomicU16::new(DEFAULT_MEM_POLICY.amgrad_debounce_ms);
static TIER_ZRAM_CAP_PCT: AtomicU8 = AtomicU8::new(DEFAULT_MEM_POLICY.zram_cap_pct);
static TIER_AGGRESSIVE_DISCARDABLE: AtomicBool =
    AtomicBool::new(DEFAULT_MEM_POLICY.aggressive_discardable);
static TIER_FORBID_WALLPAPER_PREBLUR_CACHE: AtomicBool =
    AtomicBool::new(DEFAULT_MEM_POLICY.forbid_wallpaper_preblur_cache);
static TIER_PREFER_QOS_THROTTLE_OVER_FREEZE: AtomicBool =
    AtomicBool::new(DEFAULT_MEM_POLICY.prefer_qos_throttle_over_freeze);
static TIER_DYNAMIC_MULTIBANK_META: AtomicBool =
    AtomicBool::new(DEFAULT_MEM_POLICY.dynamic_multibank_meta);

#[allow(dead_code)]
#[inline]
fn memory_tier_from_u8(raw: u8) -> berry_mm::MemoryTier {
    match raw {
        1 => berry_mm::MemoryTier::M1Compact,
        2 => berry_mm::MemoryTier::M2Standard,
        3 => berry_mm::MemoryTier::M3Large,
        4 => berry_mm::MemoryTier::M4Massive,
        _ => berry_mm::MemoryTier::M0Constrained,
    }
}

#[inline]
fn store_mem_policy(policy: &berry_mm::MemPolicy) {
    TIER_SHELL_HEAP_LIMIT_KIB.store(policy.shell_heap_limit_kib, Ordering::Release);
    TIER_TEXTURE_CACHE_LIMIT_KIB.store(policy.texture_cache_limit_kib, Ordering::Release);
    TIER_MAX_CACHED_APPS.store(policy.max_cached_apps, Ordering::Release);
    TIER_MAX_TOMBSTONES.store(policy.max_tombstones, Ordering::Release);
    TIER_AMGRAD_DEBOUNCE_MS.store(policy.amgrad_debounce_ms, Ordering::Release);
    TIER_ZRAM_CAP_PCT.store(policy.zram_cap_pct, Ordering::Release);
    TIER_AGGRESSIVE_DISCARDABLE.store(policy.aggressive_discardable, Ordering::Release);
    TIER_FORBID_WALLPAPER_PREBLUR_CACHE
        .store(policy.forbid_wallpaper_preblur_cache, Ordering::Release);
    TIER_PREFER_QOS_THROTTLE_OVER_FREEZE
        .store(policy.prefer_qos_throttle_over_freeze, Ordering::Release);
    TIER_DYNAMIC_MULTIBANK_META.store(policy.dynamic_multibank_meta, Ordering::Release);
}

/// 读本靴静态内存能力分级（`M0`–`M4`；[`init`] 之前回 `M0Constrained`）。
#[allow(dead_code)]
pub fn memory_tier() -> berry_mm::MemoryTier {
    memory_tier_from_u8(TIER_MEMORY_TIER.load(Ordering::Acquire))
}

/// 读当前生效的内存管理与缓存预算策略 [`berry_mm::MemPolicy`]。
#[allow(dead_code)]
pub fn mem_policy() -> berry_mm::MemPolicy {
    berry_mm::MemPolicy {
        shell_heap_limit_kib: TIER_SHELL_HEAP_LIMIT_KIB.load(Ordering::Acquire),
        texture_cache_limit_kib: TIER_TEXTURE_CACHE_LIMIT_KIB.load(Ordering::Acquire),
        max_cached_apps: TIER_MAX_CACHED_APPS.load(Ordering::Acquire),
        max_tombstones: TIER_MAX_TOMBSTONES.load(Ordering::Acquire),
        amgrad_debounce_ms: TIER_AMGRAD_DEBOUNCE_MS.load(Ordering::Acquire),
        zram_cap_pct: TIER_ZRAM_CAP_PCT.load(Ordering::Acquire),
        aggressive_discardable: TIER_AGGRESSIVE_DISCARDABLE.load(Ordering::Acquire),
        forbid_wallpaper_preblur_cache: TIER_FORBID_WALLPAPER_PREBLUR_CACHE.load(Ordering::Acquire),
        prefer_qos_throttle_over_freeze: TIER_PREFER_QOS_THROTTLE_OVER_FREEZE
            .load(Ordering::Acquire),
        dynamic_multibank_meta: TIER_DYNAMIC_MULTIBANK_META.load(Ordering::Acquire),
        _pad: 0,
    }
}

/// 按运行期内存压力档位（`0..=3`）重算并原子更新当前生效 [`berry_mm::MemPolicy`]。
#[allow(dead_code)]
pub fn apply_mem_pressure(pressure: u8) {
    let ram_bytes = TIER_RAM_BYTES.load(Ordering::Acquire);
    let policy = berry_mm::mem_policy_for_bytes(ram_bytes, pressure);
    store_mem_policy(&policy);
}

/// Replace the boot-time memory projection with the shared HardwareCaps
/// snapshot.  The collector is the authority for usable DRAM after reserved
/// regions; this hook keeps mm on the same `berry-tierface` classifier as
/// sched and the read-only receipt.
pub fn apply_hardware_caps(caps: &HardwareCaps) {
    let ram_bytes = (caps.ram_mib as usize).saturating_mul(1024 * 1024);
    TIER_RAM_BYTES.store(ram_bytes, Ordering::Release);
    TIER_MEMORY_TIER.store(berry_mm::memory_tier_for_caps(caps) as u8, Ordering::Release);
    store_mem_policy(&berry_mm::mem_policy_for_caps(caps, 0));
}

/// fw_cfg 动态内存容量的具名键（无交接结构路按 MiB 指定物理内存，如 `64` / `512`）。
const RAM_MIB_PROBE_NAME: &str = "opt/berry/ram-mib";

/// 读 `opt/berry/ram-mib`（仅 `-kernel` 直加载路消费，缺席或畸形回 `None`）。
fn fwcfg_ram_top() -> Option<u64> {
    let e = berry_hal_aarch64::fwcfg::find_file(RAM_MIB_PROBE_NAME)?;
    if e.size == 0 || e.size > 16 {
        return None;
    }
    let mut buf = [0u8; 16];
    if !berry_hal_aarch64::fwcfg::read_to(&e, &mut buf[..e.size as usize]) {
        return None;
    }
    berry_mm::ramtop::parse_ram_mib(&buf[..e.size as usize], RAM_BASE as u64, RAM_TOP as u64)
}

/// 本靴帧窗的顶：`[RAM_BASE, ram_top())` 之内才有 RAM（`-kernel` 路优先设备树/键、
/// 缺席取 HAL `RAM_TOP_DEFAULT`；EFI 路按交接结构与内存图定）。[`init`] 之前回 0。
pub fn ram_top() -> usize {
    RAM_TOP_ACTUAL.load(Ordering::Acquire)
}

/// 本靴帧窗顶是否按交接结构定下（EFI 路）；`false` = `-kernel` 直加载路。
pub fn ram_top_from_handoff() -> bool {
    RAM_TOP_FROM_HANDOFF.load(Ordering::Acquire)
}

/// `-kernel` 路是否由设备树或 `opt/berry/ram-mib` 显式覆盖了默认 128MiB 帧窗顶。
pub fn ram_top_overridden() -> bool {
    RAM_TOP_OVERRIDDEN.load(Ordering::Acquire)
}

/// 本靴从 buddy 后备静态池未用尾巴归还给空闲池的页数。
pub fn meta_reclaimed_pages() -> usize {
    META_RECLAIMED_PAGES.load(Ordering::Acquire)
}

/// 用链接脚本导出的 `__kernel_end`（高半 VMA）减 `KERNEL_VA_BASE` 得 PA 侧下界。
/// （不直接导入 `__kernel_end_pa`：高半代码 ADRP 引用低半绝对符号会越界，
/// 高半符号 + 运行时减法才是同半寻址。）
///
/// 实际 RAM 顶：交接结构的 `dram_top` 由装载器按 UEFI 内存图实探写入（2026-12-03 起，
/// 读不到图才是 128MiB 模板）；内核这边再用图里 RAM 类段的最大 end 修正（cap 到 HAL
/// `RAM_TOP` 1GiB）。无图/坏图时退回 handoff `dram_top`。
///
/// W3-Q35 起折叠律单源在 `berry_mm::ramtop`（host 钉板——checked 双拒/
/// 非 Conventional 不参与/cap+clamp 判序）；本壳只做走图（`desc_at` raw
/// 指针臂留此）+ 纯投影入参装配。
fn efi_ram_top(h: &crate::handoff::BerryHandoff) -> usize {
    let n = berry_mm::memmap::map_ok(
        h.memmap_pa,
        h.memmap_size,
        h.memmap_desc_size,
        h.memmap_desc_version,
        RAM_BASE as u64,
        RAM_TOP as u64,
    );
    // project_raw 只遍历 map_ok 返回的条目；整段窗内，boot 单线程只读。
    let projs = berry_mm::ramtop::DescProj::project_raw(n, |i| {
        // SAFETY: map_ok 已过且下标在图内；交接后固件不再写图。
        unsafe { berry_mm::memmap::desc_at(h.memmap_pa, h.memmap_desc_size, i) }
    });
    berry_mm::ramtop::efi_ram_top(h.dram_top, projs, RAM_BASE as u64, RAM_TOP as u64) as usize
}

/// `handoff` = `handoff::probe` 命中的交接结构（EFI 路）；`None` = QEMU
/// `-kernel` 直加载路。EFI 路且图过校验 → 按 EFI 内存图 reserve；否则
/// （QEMU 路 / 无图 / 坏图）降级 reserve `[RAM_BASE, kernel_end)`。
///
/// # Safety
/// 仅在启动单线程、`rust_main` 入口调用一次；之后只经 [`frames`]、[`with_frames`]
/// 与 [`frames_locked`] 访问。
pub unsafe fn init(handoff: Option<&'static crate::handoff::BerryHandoff>, boot_x0: usize) {
    extern "C" {
        static __kernel_end: u8;
    }
    let kernel_end =
        core::ptr::addr_of!(__kernel_end) as usize - berry_hal_aarch64::KERNEL_VA_BASE;
    // 全窗构造（V-1b + 2026-12-03 动态内存）：EFI 路按交接与内存图定（含小内存机封顶
    // 与最高 1GiB 放开）；无交接结构路按「设备树 /memory > fw_cfg opt/berry/ram-mib >
    // 默认 128MiB」定。
    let (ram_top, overridden) = match handoff {
        Some(h) => (efi_ram_top(h), false),
        None => {
            let dtb_top = crate::dtb::direct_memory_top(boot_x0);
            let fw_top = fwcfg_ram_top();
            let top = berry_mm::ramtop::direct_ram_top(
                dtb_top,
                fw_top,
                RAM_BASE as u64,
                RAM_TOP as u64,
                RAM_TOP_DEFAULT as u64,
            ) as usize;
            (top, dtb_top.is_some() || fw_top.is_some())
        }
    };
    // Non-QEMU x0 DTB is the runtime memory topology source.  Keep the plan
    // before constructing the buddy so every DRAM bank and no-map hole is
    // applied before a frame can be released to the allocator.
    let runtime_plan = if handoff.is_none() {
        crate::dtb::early_platform_plan(boot_x0, ram_top)
    } else {
        None
    };
    let ram_bytes = ram_top.saturating_sub(RAM_BASE);
    let tier = berry_mm::memory_tier_for_bytes(ram_bytes);
    let policy = berry_mm::mem_policy_for_bytes(ram_bytes, 0);
    TIER_RAM_BYTES.store(ram_bytes, Ordering::Release);
    TIER_MEMORY_TIER.store(tier as u8, Ordering::Release);
    store_mem_policy(&policy);
    let npages = (ram_top - RAM_BASE) / PAGE_SIZE;
    let lay = BackingLayout::for_pages(npages);
    let used_aligned = lay.used_bytes_aligned(PAGE_SIZE);
    assert!(
        used_aligned <= FRAME_META_POOL_BYTES,
        "buddy 后备池装不下 npages={npages}"
    );
    let pool_ptr = core::ptr::addr_of_mut!(FRAME_META_POOL).cast::<u8>();
    let pool_pa = pool_ptr as usize - berry_hal_aarch64::KERNEL_VA_BASE;
    assert_eq!(pool_pa & (PAGE_SIZE - 1), 0, "FRAME_META_POOL 未 4KiB 对齐");
    // SAFETY: FRAME_META_POOL 位于 BSS（开机汇编已清零，free 段全 0 为合法 bool）、4KiB 对齐
    // （满足 u64 8B 对齐）、容量 ≥ used_aligned ≥ lay.len；init 单核只调一次，之后
    // [0, lay.len) 只经 FrameAllocator 访问，尾巴 [used_aligned, ..) 从未建立 Rust 引用。
    let (free, order, bmaps, sums) = unsafe { berry_mm::frame::carve_backing(pool_ptr, lay) };
    let mut fa = FrameAllocator::new(RAM_BASE, ram_top, free, order, bmaps, sums);

    if let Some(plan) = runtime_plan.as_ref() {
        // Start with the entire frame window reserved, then release only the
        // DT-declared usable bank pieces.  This represents split banks and
        // inter-bank holes with the existing contiguous buddy backend without
        // ever handing out an address absent from the runtime DTB.
        fa.reserve(RAM_BASE, ram_top - RAM_BASE);
        for region in &plan.usable_banks[..plan.usable_bank_count] {
            fa.release(region.base as usize, region.size as usize);
        }
    }

    // 内核自身足迹无条件先保（**两条路同源，第一步**）：__kernel_end 含
    // ELF 外足迹（256KiB 主栈——纯 `. += 0x40000` 保留、不进 PT_LOAD，
    // 固件图看不见 → md0 只认 PT_LOAD 窗，错位段在图里是 Conventional）。
    // 先保内核再走图：图是外围真相，kernel_end 是内核真相，并集才完整。
    fa.reserve(RAM_BASE, kernel_end - RAM_BASE);

    if let Some(plan) = runtime_plan.as_ref() {
        for hole in &plan.no_map_holes[..plan.no_map_count] {
            fa.reserve(hole.base as usize, hole.size as usize);
        }
        if let Some(ramoops) = plan.ramoops {
            fa.reserve(ramoops.base as usize, ramoops.size as usize);
        }
    }

    // DTB 直入路：在第一页可发出之前保留 DTB 本体与 `/chosen` initrd。
    // EFI 路的 x0 是 handoff PA，不是 DTB——只在无交接结构时解析。
    if handoff.is_none() {
        let spans = crate::dtb::direct_boot_spans(boot_x0, ram_top, kernel_end);
        if let Some((pa, len)) = spans.dtb {
            fa.reserve(pa, len);
        }
        if let Some((start, end)) = spans.initrd {
            fa.reserve(start as usize, (end - start) as usize);
        }
    }

    // EFI 路：两遍走图。两遍纪律——pass 1 全描述符校验通过之前**不得 reserve
    // 任何一段**（中途降级会留下已发出去的 firmware 页 = 腐化源）。
    let mut efi_map = false;
    if let Some(h) = handoff {
        // 几何哨兵：handoff 窗与 HAL 常量不符 = 配置错位（改 -m 必须同步 HAL），
        // boot 期 fail-loud 优于带错几何继续。
        assert_eq!(h.dram_base, RAM_BASE as u64, "handoff dram_base != HAL RAM_BASE");
        assert!(
            h.dram_top >= RAM_BASE as u64 && h.dram_top <= RAM_TOP as u64,
            "handoff dram_top outside HAL window"
        );
        let pa = h.memmap_pa;
        let size = h.memmap_size;
        let dsize = h.memmap_desc_size;
        let ver = h.memmap_desc_version;

        if let Some(n) = berry_mm::memmap::map_ok(pa, size, dsize, ver, RAM_BASE as u64, ram_top as u64) {
            // pass 1：全量决策预演——任一 Bad 即弃图降级（reserve 零副作用）。
            let mut bad = false;
            for i in 0..n {
                // SAFETY: map_ok 已过（窗内可直读）；boot 单线程只读。
                let d = unsafe { berry_mm::memmap::desc_at(pa, dsize, i) };
                if matches!(
                    berry_mm::memmap::desc_range(&d, RAM_BASE as u64, RAM_TOP as u64),
                    berry_mm::memmap::DescDecision::Bad
                ) {
                    bad = true;
                    break;
                }
            }
            if !bad {
                // pass 2：非 Conventional 段逐段 reserve，累计保留页数。
                let mut reserved: usize = 0;
                for i in 0..n {
                    // SAFETY: 同 pass 1。
                    let d = unsafe { berry_mm::memmap::desc_at(pa, dsize, i) };
                    if let berry_mm::memmap::DescDecision::Reserve(lo, hi) =
                        berry_mm::memmap::desc_range(&d, RAM_BASE as u64, ram_top as u64)
                    {
                        reserved += fa.reserve(lo as usize, (hi - lo) as usize);
                    }
                }
                efi_map = true;
                berry_hal_aarch64::uart_puts(b"MMAP ok segs=");
                berry_hal_aarch64::uart_put_dec(n as u64);
                berry_hal_aarch64::uart_puts(b" pages=");
                berry_hal_aarch64::uart_put_dec(reserved as u64);
                berry_hal_aarch64::uart_puts(b"\n");
            }
        }
    }
    if !efi_map {
        // QEMU 路 / 坏图降级：内核足迹已在上面无条件保过（两路共用的第一步）。
        // EFI 路图被拒（形状不过 / 描述符 Bad）须 loud——降级窗不保护 firmware
        // 页，静默降级 = 日后腐化无对账线索。
        if handoff.is_some() {
            berry_hal_aarch64::uart_puts(b"MMAP degrade\n");
        }
    }
    // 归还后备池未用尾巴：上面两条路（内核足迹 + EFI 内存图）都已把 .bss 标过保留，
    // 这里把 [used_aligned, pool_end) 的整页还给空闲池（1GiB 机尾巴为 0 跳过）。
    let tail_len = FRAME_META_POOL_BYTES - used_aligned;
    let reclaimed = if tail_len > 0 {
        fa.release(pool_pa + used_aligned, tail_len)
    } else {
        0
    };
    META_RECLAIMED_PAGES.store(reclaimed, Ordering::Release);
    // SAFETY: 单核启动期；此后只经 frames()、with_frames() 与 frames_locked() 访问。
    core::ptr::addr_of_mut!(FRAMES).write(Some(fa));
    RAM_TOP_ACTUAL.store(ram_top, Ordering::Release);
    RAM_TOP_FROM_HANDOFF.store(handoff.is_some(), Ordering::Release);
    RAM_TOP_OVERRIDDEN.store(overridden, Ordering::Release);
}

/// 取全局帧分配器的可变引用——**裸取口**，不取 [`ALLOC_LOCK`]。
///
/// # Safety（调用方视角）
/// 只给单线程窗的调用者：副核拉起之前的 boot 直构（`rust_main` 体内、`sched::init`
/// 前后的 ktest、bench 与装配）——此窗内没有第二个写者，堆路径也尚未上 CPU。
/// 运行期路径（系统调用、缺页探针、回收排水、遥测）一律走锁版 [`with_frames`] /
/// [`frames_locked`]（堆 `SlabHeap`、`Vmo::drop`、`Vmar` 的 `*_global` 孪生与
/// `allocated_pages` 即此形）：KL 窗串行不到不持 KL 的堆路径，裸口与之并发即对
/// 同一套 buddy 元数据的并发写。
pub fn frames() -> &'static mut FrameAllocator<'static> {
    // SAFETY: 裸取口——调用语境须为单线程窗（见函数文档），无并发别名。
    unsafe {
        FRAMES
            .as_mut()
            .expect("mm::init() 未调用就访问 frames()")
    }
}

/// 在第 5 层 [`ALLOC_LOCK`] 保护下访问全局帧分配器（推荐全运行时路径使用；闭包内严禁触发堆分配或取更外层锁）。
#[inline]
pub fn with_frames<R>(f: impl FnOnce(&mut FrameAllocator<'static>) -> R) -> R {
    let mut guard = alloc_lock();
    ALLOC_FRAME_WINS.fetch_add(1, Ordering::Relaxed);
    f(frames_locked(&mut guard))
}

/// 凭已持有的 [`AllocGuard`] 零重入借用全局帧分配器（供 `SlabHeap` 缺页补仓/大页直退同窗复用）。
#[inline]
pub fn frames_locked<'a>(_guard: &'a mut AllocGuard) -> &'a mut FrameAllocator<'static> {
    // SAFETY: 调用方以 `&mut AllocGuard` 静态证明本核独占持有 ALLOC_LOCK 且已屏蔽 IRQ。
    unsafe {
        (*(&raw mut FRAMES))
            .as_mut()
            .expect("mm::init() 未调用就访问 frames_locked()")
    }
}

/// 线程安全读取当前已分配物理页总数（SMP 遥测与压测对账单口）。
#[inline]
pub fn allocated_pages() -> usize {
    with_frames(|fa| fa.allocated_pages())
}


/// 遥测 memstat 三元组单口（0x84 op=1 消费面）：单次 [`with_frames`] 锁窗内
/// 背靠背一致读 `(total, reserved, allocated)`——三值取自同一分配器实例的
/// 同一锁窗（帧分配器由第 5 层 `ALLOC_LOCK` 保护，与对核的堆分配和帧操作互斥；
/// 调用语境是 KL 窗或单线程窗，TABLE → ALLOC 正序）。`free` 由消费方按
/// `total − reserved − allocated` 读点派生（零第二记账源——free 无独立计数器，
/// 恒等式按构造闭合）。
pub(crate) fn memstat_frame_counts() -> (usize, usize, usize) {
    with_frames(|fa| (fa.npages(), fa.reserved_pages(), fa.allocated_pages()))
}
