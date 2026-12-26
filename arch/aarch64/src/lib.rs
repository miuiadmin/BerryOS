//! berry-hal-aarch64 —— ARM64 HAL（arch 层，unsafe 收敛地）。
//!
//! Phase 0：boot 入口（EL2→EL1 降级，见 `boot.rs`）+ PL011 UART 输出 + halt。
//! Phase 1 Step 4：stage-1 页表 + 开 MMU（见 [`mmu`]、[`paging`]）。
//! Phase 1 Step 6：异常向量表 + 同步异常/IRQ 处理（见 [`trap`]）。
//! Phase 1 Step 7：GICv2 中断控制器（见 [`gic`]）。
//! Phase 1 Step 8：CNTV 虚拟定时器（见 [`timer`]）。
//! Phase 1 Step 9：SVC syscall 派发（见 [`syscall`]）。
//! Phase 2a Step 1：任务上下文 + 上下文切换 asm（见 [`task`]）。
//! 仅 `#![no_std]`；`panic_handler` / `no_main` 由最终 bin crate（`kernel/`）提供。
#![no_std]

pub mod amu;
pub use berry_dtbface::board;
mod boot;
pub mod early_fdt;
pub mod fwcfg;
pub mod gic;
pub mod kern_lock;
pub mod klog_ring;
pub mod lockdep;
mod mmio;
mod mmu;
mod paging;
pub mod pl061;
pub mod psci;
pub mod smp;
pub mod syscall;
pub mod task;
pub mod tlbshoot;
pub mod timer;
pub mod trap;
pub mod uaccess;
pub mod uart;
pub mod wake;
pub mod wake_gen;

// P5 A-1：UART TX 四函数迁入 `uart` 模块——crate root 重导出转发，crate 内
// 既有 `use crate::uart_putc` 与下游 `berry_hal_aarch64::uart_putc` 均零改动。
pub use uart::{uart_put_dec, uart_put_hex64, uart_putc, uart_puts};

// ---- 平台内存图（QEMU `virt`）----
// RAM 几何原在 berry-mm，现挪进 HAL（平台层；berry-mm 保持 arch 无关，由调用方传入）。

/// 物理内存起点（QEMU `virt` RAM）。
pub const RAM_BASE: usize = 0x4000_0000;
/// 物理内存**最大**窗口（1GiB——一张 L2 表的 2MiB 块数恰盖满；2026-12-03 自 256MiB
/// 扩）：boot 页表、交接面界检与帧窗的上界。实际帧窗顶按启动路定——EFI 路取
/// 交接结构 `dram_top` 与 EFI 内存图 Conventional 段最大末址的较大者、再以内存图
/// 里 RAM 类段最大末址封顶（小内存机不被 128MiB 模板顶出界；`berry_mm::ramtop`），
/// 都夹在本窗内；无交接结构（QEMU `-kernel` / Linux boot 协议直入）时取设备树
/// `/memory`、其次 fw_cfg `opt/berry/ram-mib`、都缺席取 [`RAM_TOP_DEFAULT`]。
pub const RAM_TOP: usize = 0x8000_0000;
/// 无交接结构且无设备树/键可读时的缺省 RAM 顶（128MiB）。
pub const RAM_TOP_DEFAULT: usize = 0x4800_0000;
// BerryBoot 在 EFI 期核验过的另一组 ACPI 地址；只把完整板型作为一个整体切换。
const ALT_UART0_BASE: usize = 0x0211_0000;
const ALT_GICD_BASE: usize = 0x0201_0000;
const ALT_GICR_BASE: usize = 0x0250_0000;
/// EFI linear scanout aperture on the ACPI PL011 + GICv3 board.
pub const ALT_GOP_BASE: usize = 0x1000_0000;
pub const ALT_GOP_LEN: usize = 4 * 1024 * 1024;

// boot.rs 清 BSS、开启高半映射后写入板型编号，早于 rust_main；之后只读。
static ALT_BOARD: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
const HIGH_UART: usize = 0xffdd_f000;
const HIGH_GICD: usize = 0xfcd3_0000;
const HIGH_GICR: usize = 0xfcd4_0000;
pub const HIGH_GOP: usize = 0x8800_0000;

/// HID-capable high device aperture, with (2) or without (3) PL011.
#[inline]
pub fn high_mmio() -> bool {
    ALT_BOARD.load(core::sync::atomic::Ordering::Relaxed) >= 2
}
#[inline]
pub fn no_uart() -> bool {
    ALT_BOARD.load(core::sync::atomic::Ordering::Relaxed) == 3
}
#[inline]
pub fn gop_base() -> usize {
    if high_mmio() { HIGH_GOP } else { ALT_GOP_BASE }
}

/// 当前是否为 EFI 交接的非 QEMU PL011 + GICv3 板型（不探测任何外设）。
#[inline]
pub fn alt_board() -> bool {
    ALT_BOARD.load(core::sync::atomic::Ordering::Relaxed) != 0
}

/// QEMU `virt` PL011 UART0 基址。
pub const UART0_BASE: usize = 0x0900_0000;
/// QEMU `virt` 第二 PL011（UART1）基址（sim-S1：PM-16 §2/§3、`docs/sim设备通道
/// 与契约设计-v1.1.md` §2）。**存在性 = 拓扑事实非常量**：DTB 实证（QEMU 11.0.3
/// dumpdtb + info mtree）——配置第二个 `-serial` 才建设备（节点 pl011@9040000，
/// SPI 8/GIC INTID 40、LEVEL_HIGH）；单串口配置**该地址是洞**（mtree 无映射——
/// 盲探 PID = external abort）。内核面在席门 = fw_cfg 具名键 `opt/berry/simdev`
///（GUI P2 `opt/berry/display` 同款拓扑真值纪律；justfile 同一行配 serial1+键，
/// 裸跑/EFI 零扰动）——门开才许碰此基址。virt 机型稳定 ABI（virt-2.4 起未变）。
pub const UART1_BASE: usize = 0x0904_0000;
/// QEMU `virt` PL061 GPIO 基址（sim-S2 A4②：电源键通道——GPIO3 = QMP
/// `system_powerdown` 脉冲，SPI 7 → GIC INTID 39）。与 UART1 的关键差异：
/// PL061 是**板级常在设备**（非 `-serial` 配置依赖）——内核面在席门仍与
/// UART1 同线（fw_cfg `opt/berry/simdev` 注入族策略门，PM-16 §2/§3）：门开
/// 才使能 SPI 39，裸跑/EFI 零扰动。同落 2MiB Device 块（`mmu.rs
/// build_boot_pt` 已覆盖），零页表工作。
pub const PL061_BASE: usize = 0x0903_0000;
/// GICv2 distributor 基址（QEMU `virt`）。
pub const GICD_BASE: usize = 0x0800_0000;
/// GICv2 CPU interface 基址（QEMU `virt`）。
pub const GICC_BASE: usize = 0x0801_0000;
/// GICv3 redistributor 基址（QEMU `virt`，`dumpdtb` 实证：单 region，`0x080A_0000`）。
pub const GICR_BASE: usize = 0x080A_0000;
/// GICv3 redistributor 槽距（QEMU `virt`：`GICV3_REDIST_SIZE = 0x20000`）。
pub const GICR_STRIDE: usize = 0x20000;
/// GICv3 redistributor 整窗幅（QEMU `virt` `dumpdtb`：`0xF6_0000`）。
pub const GICR_SIZE: usize = 0x00F6_0000;
/// virtio-mmio 传输层窗口基 PA（QEMU `virt` 板 32 槽之槽 0）。板子按槽
/// 31→0 倒序创建总线、首个 `-device` 落**最高槽**（monitor `info qtree`
/// 实证：virtio-blk 挂 virtio-mmio-bus.31 = 0x0A00_3E00）——**设备落位随
/// `-device` 顺序漂移，消费端须扫窗定位、不可绑死槽号**（DTB 枚举随 v2
/// 真机路径——`dtb.rs` 已留位）。P6 A-2 起用户态驱动地基：boot 把
/// `[此值, +VIRTIO_MMIO_LEN)` 整窗包成 MMIO VMO 授 svcmgr。
pub const VIRTIO_MMIO0_PA: usize = 0x0A00_0000;
/// virtio-mmio 传输层整窗幅：32 槽 × 槽距 0x200（QEMU 11 `virt` 板
/// monitor `info mtree` 实证：`[0x0A00_0000, 0x0A00_4000)` 连续 32 个
/// virtio-mmio 区域，空槽也在席应答规范 ID 头）。VMO 页对齐交付 = 4 页。
pub const VIRTIO_MMIO_LEN: usize = 0x4000;

/// 内核高半基址 = 39-bit VA 高半的底（T1SZ=25 → TTBR1 区 = `[此值, 2^64)`）。
/// `KERNEL_VA_BASE + pa` 是内核 direct map 的**唯一规则**（RAM 与 MMIO 统一，见
/// `内存管理设计.md` §5）；bits[38:0]=0 使 KVA 表索引 == PA 表索引。2b-1 起
/// 内核主体已链高半；`berry_mm::va` 的交换点由 `rust_main` 注入此值（x86_64 最小
/// 集移植时按目标另定，注入 0 = 恒等）。
pub const KERNEL_VA_BASE: usize = 0xFFFF_FF80_0000_0000;

// Runtime DTB-selected MMIO bases. Zero means the established QEMU/EFI path;
// non-zero values are installed from the retained x0 DTB plan before GIC/UART.
static RUNTIME_UART_BASE: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
static RUNTIME_GICD_BASE: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
static RUNTIME_GICR_BASE: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);
static RUNTIME_UARTDM: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
static RUNTIME_TIMER_FREQ: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);

pub(crate) fn runtime_uart_base() -> usize {
    RUNTIME_UART_BASE.load(core::sync::atomic::Ordering::Acquire)
}
pub(crate) fn runtime_gicd_base() -> usize {
    RUNTIME_GICD_BASE.load(core::sync::atomic::Ordering::Acquire)
}
pub(crate) fn runtime_gicr_base() -> usize {
    RUNTIME_GICR_BASE.load(core::sync::atomic::Ordering::Acquire)
}
pub(crate) fn runtime_uartdm() -> bool {
    RUNTIME_UARTDM.load(core::sync::atomic::Ordering::Acquire)
}
pub(crate) fn runtime_timer_frequency() -> Option<u64> {
    let hz = RUNTIME_TIMER_FREQ.load(core::sync::atomic::Ordering::Acquire);
    (hz != 0).then_some(hz)
}

pub fn install_runtime_plan(plan: &early_fdt::EarlyPlatformPlan) {
    if plan.timer_frequency_hz != 0 {
        RUNTIME_TIMER_FREQ.store(
            plan.timer_frequency_hz,
            core::sync::atomic::Ordering::Release,
        );
    }
    if let (Some(uart), Some(kind), Some(gicd), Some(gicr)) =
        (plan.uart, plan.uart_kind, plan.gicd, plan.gicr)
    {
        RUNTIME_UART_BASE.store(uart.base as usize, core::sync::atomic::Ordering::Release);
        RUNTIME_GICD_BASE.store(gicd.base as usize, core::sync::atomic::Ordering::Release);
        RUNTIME_GICR_BASE.store(gicr.base as usize, core::sync::atomic::Ordering::Release);
        RUNTIME_UARTDM.store(
            matches!(kind, berry_dtbface::EarlyUartKind::UartDm),
            core::sync::atomic::Ordering::Release,
        );
    }
}

/// 启动后期初始化：装异常向量表 + 初始化 GIC。
/// （MMU/页表已在 boot 期由 `.text.boot` 的 `build_boot_pt`/`enable_mmu` 就绪，
/// 2b-1 起 `rust_main` 进来时内核已在高半执行。）
///
/// 必须在 `rust_main`、单核、EL1、MMU 开时调用一次。
pub fn init() {
    // 先于内核 RTC、display 等第一次 fw_cfg 访问，不能等待 mm::init 后再判平台。
    if alt_board() {
        crate::fwcfg::dtb_deny();
    }
    // SAFETY: EL1、MMU 已开（向量表在直映的内核镜像内）；任何 DAIF 解蔽之前。
    unsafe { trap::init() };
    // SAFETY: MMIO（Device 映射区）；EL1、单核、DAIF 仍屏蔽。
    unsafe { gic::init() };
}

/// 高半别名自校验（2b-2 起只走高半——低半身份已退役）：RAM 魔数 + GIC PIDR2
/// 经高半直映读回。证 TTBR1 翻译生效——逐进程页表 / 低半退役的地基。
pub fn kva_ok() -> bool {
    mmu::kva_alias_probe()
}

/// 2b-2：探测 ASID 位宽（8/16；`ID_AA64MMFR0_EL1.ASIDBits`）。实测值打进关卡记录
/// （`内存管理设计.md` §5.2）。
pub fn asid_bits() -> u32 {
    mmu::asid_bits()
}

/// 读回 `TCR_EL1` 原值（`enable_mmu` 写入值的读面——启动自检比对用）。
pub fn tcr_el1() -> u64 {
    mmu::tcr_el1()
}

/// `TCR_EL1.AS`（bit 36）读回：`true` = 硬件按 16 位解释 ASID。mm 总体设计第二节
/// 第 1 项：`asid_bits()` 等于 16 当且仅当本位为 1（启动自检由内核侧首个取号者做）。
pub fn tcr_as_set() -> bool {
    mmu::tcr_as_set()
}

/// F0-2：返回全部在线核当前在硬件 `TTBR0_EL1` 上激活的 ASID 快照
/// （Wave 2BC 起全域 16 槽；供 ASID 分配器钉死防撞与页表帧回收 I3 判据）。
pub fn active_cpu_asids() -> [u16; crate::smp::MAX_CPUS_V2] {
    mmu::active_cpu_asids()
}

/// 北极星审计修（2026-11-15）：TTBR0 ASID 位域环回探针——boot 单线程窗调
/// 一次（`rust_main` 早期、任何任务地址空间激活之前）。位域不环回（QEMU
/// HVF 形虚拟化）⇒ 按号 TLB 语义不可依托，P0-3 免失效激活档整档退化全量
/// 档（见 `mmu::ASID_TLB_UNTRUSTED`）。
///
/// # Safety
/// EL1、MMU 已开、boot 单线程 DAIF 屏蔽窗；先于首个 `activate_aspace`。
pub unsafe fn probe_asid_field_roundtrip() {
    // SAFETY: 调用点合同见函数注（rust_main 早期单线程窗）。
    unsafe { mmu::probe_asid_field_roundtrip() };
}

/// 北极星审计修：探针结果只读透传（关卡行/诊断面用）。
pub fn asid_tlb_untrusted() -> bool {
    mmu::asid_tlb_untrusted()
}

// ---- W3-Q104（03 号分派审计机会五 5b）：SYSCALLS 派发表固化 ----

/// W3-Q104：把 SYSCALLS 派发表所在 2MiB 块拆 4KiB 叶、**仅表页本体**置
/// EL1 只读（W^X 分派面固化；表整页独占，不冻邻页——布局漂移教训见
/// `mmu::freeze_syscalls_table` 头注）。窗位合同：`syscall::install` 毕、
/// smp_bringup/arm_slice/enable_irq 前的 boot 单线程 DAIF 屏蔽窗调用一次
///（详见 `mmu::freeze_syscalls_table`）。
///
/// # Safety
/// 见 `mmu::freeze_syscalls_table`（boot 单线程窗；只动 boot 页表项）。
pub unsafe fn freeze_syscalls_table() {
    // SAFETY: 调用点合同见上（rust_main 单线程窗）。
    unsafe { mmu::freeze_syscalls_table() };
}

/// W3-Q104：固化完成标记只读透传（ktest 自证用）。
pub fn syscalls_table_ro() -> bool {
    mmu::syscalls_table_ro()
}

/// 2b-2：激活任务地址空间——TTBR0 ← 表+ASID、CONTEXTIDR、`tlbi aside1is`
/// （变化才调，比较由调度器做）。`ttbr0_pa == 0` = 无 AS → 内核空表（低半必然
/// fault——身份表已退役）。填表方须先 `dsb ish`（本函数只管寄存器）。
pub fn activate_aspace(ttbr0_pa: usize, asid: u16) {
    // SAFETY: EL1、单核、切换临界区（IRQ 屏蔽）内调用。
    unsafe { mmu::activate_ttbr0(ttbr0_pa, asid) };
}

/// P0-3（ASID 代数消费）：激活任务地址空间——**免失效档**。寄存器写入
/// （TTBR0/CONTEXTIDR）与 [`activate_aspace`] 同源，跳过 `tlbi aside1is`+
/// `dsb ish`。调用方合同：本核上次激活该 ASID 以来回卷代数未变（读
/// `tlbshoot::roll_gen` 对账，由调度器 `activate_if_changed` 的 per-CPU
/// 激活代数表执法）——该号在本核 TLB 的项全为有效项。代数变（回卷过）
/// 须走 [`activate_aspace`] 原档。`ttbr0_pa == 0` = 无 AS → 内核空表，同上。
pub fn activate_aspace_keep_tlb(ttbr0_pa: usize, asid: u16) {
    // SAFETY: EL1、切换临界区（IRQ 屏蔽）内调用；免失效正确性由调用方
    // 代数对账合同保证（见函数文档）。
    unsafe { mmu::activate_ttbr0_keep_tlb(ttbr0_pa, asid) };
}

/// 2b-2：低半身份表退役——TTBR0 ← 内核空表 + `tlbi vmalle1is`。此后低半任何
/// 访问必然 fault（ktest 期望故障正向断言）。回退开关见 `mmu::RETIRE_IDENTITY`。
pub fn retire_low_half() {
    // SAFETY: EL1、启动单线程、任何任务切走之前调用一次。
    unsafe { mmu::retire_low_half() };
}

/// 全量 ASID 失效（ASID 分配器回卷时调用；用户叶 nG=1，按号失效可达）。
pub fn flush_all_asid() {
    // SAFETY: EL1。
    unsafe { mmu::flush_all_asid() };
}

/// 2b-3：按 ASID 失效 TLB——Vmar `unmap`/`protect` 改叶后调用（用户叶 nG=1，
/// 按号可达；boot 时代 global 项与此无关）。
pub fn tlbi_aside1(asid: u16) {
    // SAFETY: EL1。
    unsafe { mmu::tlbi_aside1(asid) };
}

/// 3-2：读当前 TTBR0_EL1 表基 PA——syscall copy 路径走查调用者自身表用
/// （EL0 svc 时 TTBR0 仍是调用者页表）。
pub fn current_ttbr0_pa() -> usize {
    mmu::current_ttbr0_pa()
}

/// S-4 4-2：读当前 TTBR0_EL1 的 ASID 字段（bits[63:48]）——per-AS PT 锁的
/// 读者键（与 [`current_ttbr0_pa`] 同一读点，同窗一致）。
pub fn current_asid() -> u16 {
    mmu::current_asid()
}

/// `CONTEXTIDR_EL1` 软件镜像的环回自检（ktest 用）：写入 `asid`、经 [`current_asid`]
/// 读回、原值复原，返回读回值。
pub fn contextidr_roundtrip(asid: u16) -> u16 {
    mmu::contextidr_roundtrip(asid)
}

/// F0-1：PoU 指令/数据缓存一致性同步——内核经高半直映 `kva` 写代码页后、装入
/// 有效可执行 PTE 前调用（`dc cvau` + `dsb ish` + `ic ivau`/`ic ialluis` + `dsb ish` + `isb`）。
pub fn sync_icache_pou(kva: usize, len: usize) {
    mmu::sync_icache_pou(kva, len);
}

/// F0-4：DMA 发送前将数据缓存脏行推至 PoC（`dc cvac` + `dsb sy`）。
pub fn cache_poc_clean(kva: usize, len: usize) {
    mmu::cache_poc_clean(kva, len);
}

/// F0-4：DMA 接收/双向缓冲清理并失效至 PoC（`dc civac` + `dsb sy`）。
pub fn cache_poc_clean_invalidate(kva: usize, len: usize) {
    mmu::cache_poc_clean_invalidate(kva, len);
}

/// F0-4：MMIO 窗口销毁时的内核级 VirtIO `STATUS = 0` 自动复位防线。
pub fn reset_virtio_mmio_window(pa_base: usize, size: usize) {
    mmu::reset_virtio_mmio_window(pa_base, size);
}

// 描述符构造导出（2b-2 起内核侧填用户页表用；boot 建表在 crate 内部直接用）。
// P6 A-2 起加 ATTR_DEVICE/SH_NONE：用户侧 MMIO 窗口叶（Device-nGnRnE + 不
// 共享——内核直映 MMIO 同款，见 mmu.rs）。
pub use mmu::{page_descriptor_kernel_rw_xn, tlbi_vaae1is, ttbr1_install_l2};

pub use paging::{
    page_descriptor, table_descriptor, AP_RO, AP_USER_RO, AP_USER_RW, ATTR_DEVICE, ATTR_NORMAL,
    PXN, SH_INNER, SH_NONE, UXN,
};

// ---- IRQ 派发回调（HAL→上层，函数指针槽反转）----
//
// HAL 是叶子 crate，**不依赖** berry-sched（否则循环依赖：sched → hal → sched）。
// 但 timer/IRQ 抖动需要通知调度器（Step 5 打印 tick、Step 6 驱动抢占）——用**函数指针
// 槽**把调用反转：调度器不进 HAL 的依赖图，`内核` 在 boot 时注册回调（`set_irq_dispatch`），
// `exception_irq` 经槽调。HAL 永不知 scheduler 之名（plan 循环依赖规避 + R10）。

/// IRQ 派发回调类型（EOIR 之后、`eret` 之前调；C-ABI 约定——ADR #18 syscall/FFI 边界）。
pub type IrqDispatch = unsafe extern "C" fn(&mut trap::TrapFrame);

static mut IRQ_DISPATCH: Option<IrqDispatch> = None;

/// 注册 IRQ 派发回调。须在**任何 `enable_irq` 之前**调用一次（否则首 IRQ 落空槽——
/// 由下方 `if let Some` 平凡处理，但 boot 期就该注册好）。
pub fn set_irq_dispatch(f: IrqDispatch) {
    // SAFETY: 启动单线程、DAIF 屏蔽（enable_irq 前）；无并发 IRQ、无竞态。
    unsafe { IRQ_DISPATCH = Some(f) };
}

/// 取已注册的 IRQ 派发回调（`exception_irq` 用）。未注册时返回 `None`。
///
/// # Safety
/// 读 `static mut`。仅 IRQ 上下文（单核顺序）调用。
pub unsafe fn irq_dispatch() -> Option<IrqDispatch> {
    IRQ_DISPATCH
}

/// 入队 SGI（`SGI_RESCHED_US`）接收侧回调槽（义务⑧ S-3b b-1）——与 tick 槽
/// **分立**：SGI 路径无 `timer::handle`/RR.tick 记账面（快速重调度 ≠ tick 语义），
/// 且副核不进（park 承接架构——SGI 醒经 eret 回 park 环，handler 内零调度；
/// gate 在回调体内）。注册/调用模式同上（EOIR 之后、`eret` 之前；C-ABI）。
pub type SgiDispatch = unsafe extern "C" fn(&mut trap::TrapFrame);

static mut SGI_DISPATCH: Option<SgiDispatch> = None;

/// 注册 SGI 派发回调。须在任何 `enable_irq` 之前调用一次（同 `set_irq_dispatch`）。
pub fn set_sgi_dispatch(f: SgiDispatch) {
    // SAFETY: 启动单线程、DAIF 屏蔽（enable_irq 前）；无并发 IRQ、无竞态。
    unsafe { SGI_DISPATCH = Some(f) };
}

/// 取已注册的 SGI 派发回调（`exception_irq` SGI 分支用）。未注册返回 `None`。
///
/// # Safety
/// 读 `static mut`。仅 IRQ 上下文（单核顺序）调用。
pub unsafe fn sgi_dispatch() -> Option<SgiDispatch> {
    SGI_DISPATCH
}

// ---- 用户故障击杀回调（HAL→sched，函数指针槽反转；同上避循环依赖）----
//
// 2b-4 G1.5：EL0 用户任务致命故障（野指针/畸形 syscall/brk）→ `exception_sync_el0`
// 经此槽让**调度器**杀当前任务（出 runqueue + 切走，只死自己）。HAL 永不知
// scheduler 之名。

/// 用户故障击杀回调类型（同步异常上下文调用；`-> !`——切走永不回）。
pub type UserFaultExit = unsafe extern "C" fn() -> !;

static mut USER_FAULT_EXIT: Option<UserFaultExit> = None;

/// 注册用户故障击杀回调。须在**首个用户任务被调度之前**调用一次。
pub fn set_user_fault_exit(f: UserFaultExit) {
    // SAFETY: 启动单线程、DAIF 屏蔽；无并发 IRQ、无竞态。
    unsafe { USER_FAULT_EXIT = Some(f) };
}

/// 取已注册的用户故障击杀回调（`exception_sync_el0` 用）。未注册时返回 `None`。
///
/// # Safety
/// 读 `static mut`。仅同步异常上下文（单核顺序）调用。
pub unsafe fn user_fault_exit() -> Option<UserFaultExit> {
    USER_FAULT_EXIT
}

// ---- 6.2 RSP 调试停止回调槽（HAL→内核，函数指针槽反转；仅 EL0 同步异常臂）----
//
// 异常向量在本叶子 crate，RSP 会话与断点表在内核——回调保住依赖方向。
// 槽未注册 = production 路径：EL0 BRK/单步异常沿既有 G1.5 杀链，零调试
// 标记；注册仅发生在显式 debug-gift + eng/userdebug 双门之后（内核
// `debug_target::init`）。回调返 `false` 时调用方的原异常策略逐位不变。

/// 调试异常回调：返 `true` 仅当显式 debug gift 消费了该帧（停点/继续/
/// 单步）；返 `false` 调用方原路径不变。
pub type DebugTrap = unsafe extern "C" fn(&mut trap::TrapFrame) -> bool;

static mut DEBUG_TRAP: Option<DebugTrap> = None;

/// 显式 fw_cfg gift + build-type 双门过后、首个用户任务执行前注册。
pub fn set_debug_trap(f: DebugTrap) {
    // SAFETY: boot is single-threaded and DAIF is masked during registration.
    unsafe { DEBUG_TRAP = Some(f) };
}

/// Read the callback from synchronous exception context.
pub unsafe fn debug_trap() -> Option<DebugTrap> {
    DEBUG_TRAP
}

// ---- 崩溃记录钩子（HAL→内核 cbox，函数指针槽反转；同上避循环依赖）----
//
// cbox 黑匣子（`kernel/src/cbox.rs` / `.agents/plans/cbox/design.md`）：同步异常
// fatal 路径（EL0 kill 链 / EL1 halt 前）经此槽把故障帧镜像进内核 RAM 记录表。
// HAL 只传 (kind, &TrapFrame)；表、序号与排液语义全在内核侧。

/// 崩溃记录回调类型：kind 1 = EL0 sync（用户任务 fault）、2 = EL1 sync（内核
/// fault）；同步异常上下文调用（PSTATE.I=1）——实现侧须零分配零锁零 uart。
pub type CboxHook = unsafe extern "C" fn(u8, *const crate::trap::TrapFrame);

static mut CBOX_HOOK: Option<CboxHook> = None;

/// 注册崩溃记录钩子。须在**首个用户任务被调度之前**调用一次。
pub fn set_cbox_hook(f: CboxHook) {
    // SAFETY: 启动单线程、DAIF 屏蔽；无并发 IRQ、无竞态。
    unsafe { CBOX_HOOK = Some(f) };
}

/// 取已注册的崩溃记录钩子（trap.rs fatal 路用）。未注册时返回 `None`（早期
/// boot fault 静默跳过——表未接线，与 kill 槽未装兜底语义同族）。
///
/// # Safety
/// 读 `static mut`。同步异常上下文调用；boot 后槽恒定只读。
pub unsafe fn cbox_hook() -> Option<CboxHook> {
    CBOX_HOOK
}

// ---- svcmgr 自陷点名仪表槽（HAL→内核取证面，同上反转模式）----
//
// svcmgr 崩 B 取证仪表（crash 侦查建议，2026-11-22）：EL0 致命故障杀链上
// `exception_sync_el0` 见 FAR==0x4000_0000（svcmgr/berry-exec `trap()` 自陷
// 块特征地址——读未映射 VA 自杀，panic 兜底同点）时经此槽回调内核：读用户
// 栈 [SP] 槽（蹦床把真 panic/trap 调用点压在那）并点名打印——下一次复现
// 直接钉住违约站点。零行为面：条件不命中或槽未装 = 杀链原样。

/// 自陷点名回调类型：`sp` = 故障帧的用户 SP；实现侧走查页表读 [sp,sp+8)
/// 的 u64 打 `selftrap retsite=...` 行（走查失败打 UNREADABLE，不 panic）。
/// 同步异常上下文调用（PSTATE.I=1、svc_enter KERN 窗内）。
pub type SelftrapProbe = unsafe extern "C" fn(sp: usize, x30: usize);

static mut SELFTRAP_PROBE: Option<SelftrapProbe> = None;

/// 注册自陷点名回调。须在**首个用户任务被调度之前**调用一次（boot 屏蔽窗）。
pub fn set_selftrap_probe(f: SelftrapProbe) {
    // SAFETY: 启动单线程、DAIF 屏蔽；无并发 IRQ、无竞态。
    unsafe { SELFTRAP_PROBE = Some(f) };
}

/// 取已注册的自陷点名回调（trap.rs EL0 杀链用）。未注册时返回 `None`
/// （boot 早期 fault 静默跳过——同 cbox 槽兜底语义）。
///
/// # Safety
/// 读 `static mut`。仅同步异常上下文（单核顺序）调用；boot 后槽恒定只读。
pub unsafe fn selftrap_probe() -> Option<SelftrapProbe> {
    SELFTRAP_PROBE
}

// ---- EL0 故障站点取证仪表槽（HAL→内核取证面，同上反转模式）----
//
// EL0 致命故障杀链上 `exception_sync_el0` 在寄存器全集之后经此槽回调内核：内核侧
// 打当前 TTBR0_EL1/CONTEXTIDR 与任务账面上的页表基址/ASID、按页表走查 PC（D-abort
// 另加 FAR）的各级描述符与叶的物理页、PC 处经虚址与经物理直映读到的指令字——分辨
// 「任务跑在别人的页表上」「影子 TLB 里串了别人的翻译」「页表本身指到了别人的页」。
// 零行为面：槽未装 = 杀链原样。

/// 故障站点回调类型：`pc`/`far`/`esr` = 故障帧的 ELR/FAR/ESR 原值。同步异常上下文
/// 调用（PSTATE.I=1、svc_enter KERN 窗内）。
pub type FaultSiteProbe = unsafe extern "C" fn(pc: usize, far: usize, esr: usize);

static mut FAULT_SITE_PROBE: Option<FaultSiteProbe> = None;

/// 注册故障站点回调。须在**首个用户任务被调度之前**调用一次（boot 屏蔽窗）。
pub fn set_fault_site_probe(f: FaultSiteProbe) {
    // SAFETY: 启动单线程、DAIF 屏蔽；无并发 IRQ、无竞态。
    unsafe { FAULT_SITE_PROBE = Some(f) };
}

/// 取已注册的故障站点回调（trap.rs EL0 杀链用）。未注册时返回 `None`。
///
/// # Safety
/// 读 `static mut`。仅同步异常上下文（单核顺序）调用；boot 后槽恒定只读。
pub unsafe fn fault_site_probe() -> Option<FaultSiteProbe> {
    FAULT_SITE_PROBE
}

// ---- G4-1 按需调页故障探针槽（HAL→内核 mm，同上反转模式）----
//
// D-abort（current-EL 0x25 / lower-EL 0x24）在杀链**之前**先问此槽：
// 「FAR 命中 demand 区间吗？」——命中则槽内实现（内核 dpg 模块）走 pager
// 协议（阻塞/供给/唤醒）并返回 true，eret 重试；未命中返回 false，原
// 杀链不变量保持。未注册（boot 早期）恒 false = 零行为面。

/// 按需调页故障探针类型：`esr` = 同步异常 ESR_EL1（实现方自滤 ISS——
/// demand 只认翻译缺页 fsc 4..=7，权限/访问标志 fault 归原杀链，G4-1 三镜
/// mech-M-2 活锁株）；`far` = 故障 VA；`true` = 已处理（fault 线程已
/// 阻塞又唤醒、页已供给），eret 重试即可；`false` = 非 demand 面，调用方
/// 走原路径。实现契约：同步异常上下文调用，入口 DAIF 恒全屏蔽（异常入
/// EL1 时硬件置 DAIF，same-EL 与 lower-EL 同律）；**实现方自管 KL 窗，且
/// 返回时须交还入口屏蔽态**——放锁不得解蔽：调用方 `load_frame` 把
/// `ELR_EL1`/`SPSR_EL1` 写回之后到 `eret` 之间不许开中断（嵌套 IRQ 会改写
/// 二者，`kern_lock::KlockIrqSaveGuard` 头注的竞态；三镜 P1-1 的上下文纪律）；
/// 返回 true 前须完成供给（或保证重试指令再 fault 时有出路——递归防线归
/// 内核侧）。
pub type DemandFaultProbe = unsafe extern "C" fn(esr: usize, far: usize) -> bool;

static mut DEMAND_FAULT_PROBE: Option<DemandFaultProbe> = None;

/// G4-2 第二槽：EL0 臂专用探针（current-EL 臂与 EL0 臂分流——dpg 内核
/// pager 对不劫 EL0 请求，arm 侧按臂武装不同请求槽/唤不同键，§5-③ 裁决）。
static mut DEMAND_FAULT_PROBE_EL0: Option<DemandFaultProbe> = None;

/// 注册按需调页故障探针。须在首个可能触 demand 区间访问的任务被调度之前
/// 调用一次（boot DAIF 屏蔽窗）。
pub fn set_demand_fault_probe(f: DemandFaultProbe) {
    // SAFETY: 启动单线程、DAIF 屏蔽；无并发 IRQ、无竞态。
    unsafe { DEMAND_FAULT_PROBE = Some(f) };
}

/// 注册 EL0 臂按需调页探针（注册窗合同同 [`set_demand_fault_probe`]）。
pub fn set_demand_fault_probe_el0(f: DemandFaultProbe) {
    // SAFETY: 同上——boot 屏蔽窗单线程。
    unsafe { DEMAND_FAULT_PROBE_EL0 = Some(f) };
}

/// 取已注册的按需调页探针（`exception_sync` current-EL 0x25 臂用）。
/// 未注册/未命中 → `false`（= 原路径不变量保持）。
///
/// # Safety
/// 读 `static mut`。仅同步异常上下文（单核顺序）调用。
pub unsafe fn demand_fault_probe(esr: usize, far: usize) -> bool {
    // SAFETY: 本函数自身契约即异常上下文；槽注册于 boot 屏蔽窗后恒定。
    match DEMAND_FAULT_PROBE {
        Some(f) => unsafe { f(esr, far) },
        None => false,
    }
}

/// 取 EL0 臂探针（`exception_sync_el0` D-abort 0x24 臂用）；合同同
/// [`demand_fault_probe`]。
///
/// # Safety
/// 读 `static mut`。仅同步异常上下文（单核顺序）调用。
pub unsafe fn demand_fault_probe_el0(esr: usize, far: usize) -> bool {
    // SAFETY: 同上。
    match DEMAND_FAULT_PROBE_EL0 {
        Some(f) => unsafe { f(esr, far) },
        None => false,
    }
}

// ---- G3-1b 落点①：syscall 返回边界检查点槽（HAL→sched 反转，避循环依赖；
// 上方 IRQ/SGI/用户故障槽同模式——HAL 永不知 scheduler 之名）----
//
// SVC 派发尾（`syscall::dispatch` 的 svc_exit_class 毕后、x0 写回前）调用
// 的显式抢占检查点；kernel boot 期注册 berry_sched::preempt_checkpoint
//（计数==0 探峰 + 可能直切，自带 irqsave 包络——sched 侧安全 API）。
// 零行为变更步（g3-1b）：现役 SVC 全程 IRQ 屏蔽 ⇒ 单核 rq 状态窗内不可变
// ⇒ 探峰恒空 = 纯空探；g3-1c 域解蔽后承重。
static mut SVC_EXIT_CHECKPOINT: Option<fn()> = None;

/// 注册 syscall 返回边界检查点（kernel boot 在 enable_irq / 首个用户任务
/// 被调度前调用一次；槽空 = 派发尾平凡跳过）。
pub fn set_svc_exit_checkpoint(f: fn()) {
    // SAFETY: boot 单线程（IRQ 未开）注册，此后全系统只读。
    unsafe { SVC_EXIT_CHECKPOINT = Some(f) };
}

// ---- SVC 入口钩子槽（HAL→kernel 反转，同上方检查点槽模式）：`syscall::dispatch`
// 在按类取锁**之前**调用的钩子；kernel boot 期注册用户缓冲预缺页（那里可以睡：
// 零锁持有态下走缺页探针同款的武装、睡、被唤）。槽空 = 平凡跳过。----
static mut SVC_ENTRY_HOOK: Option<fn(&mut crate::trap::TrapFrame)> = None;

/// 注册 SVC 入口钩子（kernel boot 在首个用户任务被调度前调用一次；槽空 = 入口平凡跳过）。
pub fn set_svc_entry_hook(f: fn(&mut crate::trap::TrapFrame)) {
    // SAFETY: boot 单线程（IRQ 未开）注册，此后全系统只读。
    unsafe { SVC_ENTRY_HOOK = Some(f) };
}

// ---- SVC 许可守卫槽（API 1 防绕过底座：进程 syscall_mask + 跳板区间校验）----
// 在 `SVC_ENTRY_HOOK` 与按类取锁之前执行，零锁持有；使用 AtomicUsize 存储函数指针
// 避免新增 static mut 全局变量，返回 false 时直接拒绝并写 `-EACCES`。
static SVC_ALLOW_GATE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// 注册 SVC 许可守卫（kernel boot 单线程期调用）。
pub fn set_svc_allow_gate(f: fn(&crate::trap::TrapFrame, usize) -> bool) {
    SVC_ALLOW_GATE.store(f as usize, core::sync::atomic::Ordering::Release);
}

#[inline]
pub(crate) fn check_svc_allow_gate(tf: &crate::trap::TrapFrame, nr: usize) -> bool {
    let addr = SVC_ALLOW_GATE.load(core::sync::atomic::Ordering::Acquire);
    if addr == 0 {
        return true;
    }
    // SAFETY: addr 由 set_svc_allow_gate 写入有效的 `fn(&TrapFrame, usize) -> bool`。
    let gate: fn(&crate::trap::TrapFrame, usize) -> bool = unsafe { core::mem::transmute(addr) };
    gate(tf, nr)
}

// SVC 派发尾回收钩子槽（上方检查点槽的同款反转模式）：`syscall::dispatch`
// 在 TLB 回执点之后、抢占检查点之前调用——kernel boot 期注册
// `process::exit_reclaim_svc_tail`（忙核上的退出回收驱动点，2026-11-24：
// REAPQ 有界弹出加 HT_DRAINQ 小拍；零积压时付 REAPQ_LEN 的一次原子读加
// HT_DRAINQ_LEN 的一次单字读）。槽空（注册前/未注册）= 平凡跳过。
static mut SVC_TAIL_REAP: Option<fn()> = None;

/// 注册 SVC 派发尾回收钩子（kernel boot 在 enable_irq / 首个用户任务被调度
/// 前调用一次）。
pub fn set_svc_tail_reap(f: fn()) {
    // SAFETY: boot 单线程（IRQ 未开）注册，此后全系统只读。
    unsafe { SVC_TAIL_REAP = Some(f) };
}

/// 清空 SVC 派发尾回收钩子槽（ktest 接线钉板恢复测前值用）。
///
/// # Safety
/// 仅限单核、IRQ 屏蔽、无并发派发的语境调用（ktest 窗）。
pub unsafe fn clear_svc_tail_reap() {
    unsafe { SVC_TAIL_REAP = None };
}

/// 读 SVC 派发尾回收钩子槽的当前值。
///
/// # Safety
/// 读 `static mut`。仅限单核、IRQ 屏蔽的语境调用（boot 注册自证、ktest 窗）。
pub unsafe fn svc_tail_reap_slot() -> Option<fn()> {
    // SAFETY: 调用点合同见函数文档（单核 IRQ 屏蔽窗）。
    unsafe { SVC_TAIL_REAP }
}

/// 新任务首切钩子槽：两个首切蹦床（内核任务的 `task_entry_trampoline` 与用户
/// 任务的 `user_entry_trampoline`，`task.rs`）起步的第一件事——槽非空即经
/// C-ABI 调一次。现役注册件 = `sched::departed_flush_hook`（把本核离场槽里
/// 已离场的任务压进 REAPQ）：新任务首切落在蹦床、不经过任何切换返回点，没有
/// 这一处，本核上一枚离场任务要滞留到下一次恢复点。槽空（注册前）= 蹦床跳过。
/// 符号 `FIRST_RUN_HOOK` 供两个蹦床的汇编按名取址（`#[no_mangle]`）；
/// `Option<unsafe extern "C" fn()>` 无值时字面为零，蹦床以 `cbz` 判空。
#[no_mangle]
static mut FIRST_RUN_HOOK: Option<unsafe extern "C" fn()> = None;

/// 注册新任务首切钩子（kernel boot 在 enable_irq 与副核拉起之前调用一次）。
///
/// # Safety
/// 仅限单核、IRQ 屏蔽、无并发首切的语境调用（boot 窗、ktest 窗）。
pub unsafe fn set_first_run_hook(f: unsafe extern "C" fn()) {
    unsafe { FIRST_RUN_HOOK = Some(f) };
}

/// 读新任务首切钩子槽的当前值。
///
/// # Safety
/// 读 `static mut`。仅限单核、IRQ 屏蔽的语境调用（boot 注册自证、ktest 窗）。
pub unsafe fn first_run_hook_slot() -> Option<unsafe extern "C" fn()> {
    // SAFETY: 调用点合同见函数文档（单核 IRQ 屏蔽窗）。
    unsafe { FIRST_RUN_HOOK }
}

/// 清新任务首切钩子槽（回到注册前的空槽；ktest 临时装槽后恢复测前值用）。
///
/// # Safety
/// 仅限单核、IRQ 屏蔽、无并发首切的语境调用（ktest 窗）。
pub unsafe fn clear_first_run_hook() {
    unsafe { FIRST_RUN_HOOK = None };
}
/// 解蔽 IRQ（`daifclr #2`，清 DAIF.I）。解蔽序的最后一步（VBAR→GIC→timer→此）。
pub fn enable_irq() {
    // SAFETY: 写 DAIF 标志位；EL1。
    unsafe { core::arch::asm!("msr daifclr, #2", options(nostack, preserves_flags)) };
}

/// 存当前 DAIF 全字（G3-1b 检查点 irqsave 包络用）。返回值只可回喂
/// [`irq_restore`]，不得解读位含义（跨形态只保往返配对语义）。
pub fn irq_save() -> u64 {
    let daif: u64;
    // SAFETY: 读 DAIF 标志寄存器；EL1。
    unsafe { core::arch::asm!("mrs {}, daif", out(reg) daif, options(nostack, preserves_flags)) };
    daif
}

/// 恢复 DAIF（与 [`irq_save`] 配对；含屏蔽→解蔽 / 解蔽→屏蔽两向，恢复的是
/// 保存点快照而非定向操作——G3-1c 域解蔽后窗内 DAIF 形态随落点变，两向都要）。
pub fn irq_restore(daif: u64) {
    // SAFETY: 写 DAIF 标志寄存器；EL1。值仅来自 irq_save 同核快照。
    unsafe { core::arch::asm!("msr daif, {}", in(reg) daif, options(nostack, preserves_flags)) };
}

/// 屏蔽 IRQ（`daifset #2`，置 DAIF.I）。
#[allow(dead_code)]
pub fn disable_irq() {
    unsafe { core::arch::asm!("msr daifset, #2", options(nostack, preserves_flags)) };
}

/// 单次 `wfi`（等中断唤醒一次）。idle 循环用——区别于 [`halt`] 的死循环 wfi。
pub fn wfi() {
    // SAFETY: 特权指令；EL1。
    unsafe { core::arch::asm!("wfi", options(nostack, preserves_flags)) };
}

/// 永久挂起（`wfi` 循环）。DAIF 屏蔽时无中断唤醒 → 真正停；
/// 解蔽后 IRQ 唤醒 wfi、走完向量再回此循环（idle 主循环）。
pub fn halt() -> ! {
    loop {
        // unsafe 收敛在此：特权指令。
        unsafe { core::arch::asm!("wfi") };
    }
}
