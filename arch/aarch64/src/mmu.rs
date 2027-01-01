//! ARM64 stage-1 **boot 页表** + 开启 MMU（plan Step 4，命门）。
//!
//! 2b-1 高半翻转后（`内存管理设计.md` §5.1）：内核主体在高半执行；本模块的
//! `build_boot_pt`/`enable_mmu` 留 `.text.boot` 低半（VMA==LMA，boot asm 在开 MMU
//! 前后 `bl` 调用），4 张表留 `.bss.boot` 低半（VMA==PA：早期代码 ADRP 只有 ±4GB，
//! 引用不了高半静态量；也使 TTBR 写入的地址算式恒为 PA，无需 virt_to_phys）。
//!
//! 映射（低半 PA 与高半 `KERNEL_VA_BASE+pa` 两个别名同此规则）：
//!  - RAM `[RAM_BASE, RAM_TOP)`（含内核镜像 + 空闲 RAM）：**Normal WB**；
//!  - UART `0x0900_0000`、GIC `0x0800_0000` 各所在 2MiB 块：**Device-nGnRnE**。
//!  - TTBR0 = BOOT_L1 身份表（**临时**，2b-2 退役——届时低半访问必然 fault 是正向断言）；
//!    TTBR1 = KERNEL_L1 高半内核表（canonical，正式）。
//!
//! **最高风险点（任一漏=静默挂死无输出）**：开 MMU **前**设备 MMIO 必须先映进来——
//! 否则开启后下一次 `uart_putc` 写 VA 0x0900_0000 会同步外部中止、静默挂死。
//! cache 从 boot 起空（`boot.rs` 已 `sctlr_el1=0`，C=I=0），故建表后无需刷 cache，
//! 只需 `dsb ish` 保证表写入对页表遍历可见，再置 `sctlr_el1 = M|C|I`、`isb`。

use crate::paging::*;
use crate::{
    GICD_BASE, GICR_BASE, GICR_SIZE, KERNEL_VA_BASE, RAM_BASE, RAM_TOP, UART0_BASE,
    VIRTIO_MMIO0_PA, VIRTIO_MMIO_LEN,
};
use berry_asidface::{contextidr_decode, contextidr_encode, tcr_as_config, ASID_SHIFT, TCR_AS_BIT};
use berry_memface::{cache_line_span, ctr_dmin_line, ctr_pou_plan, IcachePolicy};
use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};

/// Lock Model #62 Wave 2L：将每核当前 `TTBR0_EL1` 激活 ASID 镜像扩至 16 核 × 64B 缓存行对齐，
/// 彻底消除每次上下文切换时的跨核伪共享并支持 4/8/16 核 SMP ASID 钉死防撞。
#[repr(align(64))]
struct AlignedCpuAsid(AtomicU16);

static ACTIVE_CPU_ASID: [AlignedCpuAsid; crate::smp::MAX_CPUS_V2] =
    [const { AlignedCpuAsid(AtomicU16::new(0)) }; crate::smp::MAX_CPUS_V2];

/// 免失效激活档（P0-3 `activate_ttbr0_keep_tlb`）可信度：`true` = 虚拟化层
/// 不环回 TTBR0 的 ASID 位域（QEMU HVF 实测形态——Hypervisor 自管 guest
/// ASID，寄存器读面丢弃位域），按号 TLB 语义不可依托。boot 单线程窗由
/// [`probe_asid_field_roundtrip`] 探测写入；调度切换临界区只读（Relaxed
/// 足够——程序序即真实序，A12 同款纪律）。
static ASID_TLB_UNTRUSTED: AtomicBool = AtomicBool::new(false);

/// `CTR_EL0` 惰性缓存（`u64::MAX` = 未探测；同型核只读系统寄存器幂等写）。
static CTR_CACHE: AtomicU64 = AtomicU64::new(u64::MAX);

const TWO_MB: usize = 1 << 21;
const L2_INDEX_MASK: usize = PTES_PER_TABLE - 1; // 9 位

/// L1 表（512 项，4KiB）。
#[repr(C, align(4096))]
struct L1Table([u64; PTES_PER_TABLE]);
/// L2 表（512 项，4KiB）。
#[repr(C, align(4096))]
struct L2Table([u64; PTES_PER_TABLE]);
/// L3 表（512 项，4KiB；W3-Q104 块拆分用——叶描述符表与 L2 同构）。
#[repr(C, align(4096))]
struct L3Table([u64; PTES_PER_TABLE]);

// boot.asm 先清 .bss.boot（__boot_bss_*）；静态零初始化 → NOLOAD 低半段。
// 2b-2 低半退役后，这些表经 phys_to_virt(pa==va) 访问，规则不变。
#[link_section = ".bss.boot"]
#[no_mangle]
static mut BOOT_L1: L1Table = L1Table([0; PTES_PER_TABLE]);
/// L1[0]：低区（设备 MMIO，`[0, 1GiB)`）。
#[link_section = ".bss.boot"]
static mut BOOT_L2_LOW: L2Table = L2Table([0; PTES_PER_TABLE]);
#[link_section = ".bss.boot"]
static mut BOOT_L2_DISPLAY: L2Table = L2Table([0; PTES_PER_TABLE]);
/// L1[1]：RAM 区（`[0x4000_0000, 0x8000_0000)`，实际映 `[RAM_BASE, RAM_TOP)`）。
#[link_section = ".bss.boot"]
static mut BOOT_L2_RAM: L2Table = L2Table([0; PTES_PER_TABLE]);

/// TTBR1 内核表（2b-0 引入）。条目与 BOOT_L1 同构——指向**同一对 L2 表**：
/// 描述符输出的是 PA，与从哪张 L1 走查无关；`KERNEL_VA_BASE` bits[38:0]=0，
/// 故 KVA[38:30] == PA[38:30]，高半 L1 索引镜像身份 L1 索引。2b-2 低半退役后
/// 这张表成为内核唯一页表根。
#[link_section = ".bss.boot"]
static mut KERNEL_L1: L1Table = L1Table([0; PTES_PER_TABLE]);

/// 内核空表（2b-2 低半退役）：TTBR0 的「无 AS」落点——全零 → 任何低半访问必然
/// fault（身份表退役的正向断言即由此而来）。放普通 `.bss`（高半 VMA，boot 期已清零；
/// 仅供高半代码经直映访问）；TTBR0 写入时按 `VMA - KERNEL_VA_BASE` 折算 PA。
static NULL_L1: L1Table = L1Table([0; PTES_PER_TABLE]);

/// 2b-2 回退开关（§5.1「保留身份表分支」）：`false` 时 [`retire_low_half`] 不动
/// TTBR0（低半身份继续可用），供问题定位时快速回退。
const RETIRE_IDENTITY: bool = true;

/// TCR_EL1：4KiB granule、39-bit VA（T0SZ=T1SZ=25）、inner shareable、WB 页表走查、IPS=0。
///
/// 逐字段拼（cortex-a72 / ARMv8.0）。TG1 编码与 TG0 不同（4KiB: TG0=00、TG1=10）。
/// AS 位（bit 36）不在此常量内——[`enable_mmu`] 写入时按 `ID_AA64MMFR0_EL1.ASIDBits`
/// 运行期或入（`tcr_as_config` 第二元；mm 总体设计第二节第 1 项：分配器位宽与硬件
/// 解释宽度是同一探测值的两个消费者）。
const TCR_EL1: u64 = (25 << 0) // T0SZ
    | (0b01 << 8)  // IRGN0（页表走查 inner WB）
    | (0b01 << 10) // ORGN0
    | (0b11 << 12) // SH0 = inner shareable
    | (0b00 << 14) // TG0 = 4KiB
    | (25 << 16)   // T1SZ
    | (0b01 << 24) // IRGN1
    | (0b01 << 26) // ORGN1
    | (0b11 << 28) // SH1
    | (0b10 << 30) // TG1 = 4KiB
    | (0b000 << 32); // IPS = 32-bit PA（UART/GIC/RAM 全 < 4GiB）

/// SCTLR_EL1 使能值：`M | C | I | SPAN`（开 MMU + 数据/统一 cache + 指令 cache +
/// 禁「异常入 EL1 自动置 PAN」）。A=0（不查对齐）。
///
/// SPAN（bit 23，ARMv8.1-PAN 扩展）= **必置 1**（2026-11-15 北极星审计修）：
/// PAN 实现上该位复位值 0 = 「取异常进 EL1 时硬件自动置 PSTATE.PAN=1」——
/// 本内核从不使用 PAN（无任何 `msr pan` 面；copy_from/to_user 靠 SW 走查
/// 逐页验 AP 位后直接访问，v1 契约 = EL1 可自由读写用户页），PAN 一开则
/// 一切 EL0 可访问页（AP=01）的 EL1 数据访问全变 level-3 权限错——首个
/// 踩雷点 = svcmgr 首个带用户出参的 syscall（`copy_to_user → memcpy` 写
/// `vmo_get_size` 出参），症状 = TAGTAB ok 后 D-abort(current) ISS=0x4f
/// （WnR=1 权限错 L3）fatal 停机。HVF `-cpu host`（Apple Silicon，
/// ARMv8.1+ PAN 在席）/ TCG `-cpu max` 必现；TCG `-cpu cortex-a72`
/// （ARMv8.0 无 PAN，SPAN RES 1）天然免疫——故冒烟主路（A72）全绿而
/// HVF 面 fatal 的「档间语义差」。写 1 对无 PAN 硬件 = 写 RES1 位，
/// 零漂移；对 PAN 硬件 = 显式回归 v1「内核自由访问用户页」契约。
/// 真正的 PAN 硬化（EL1 访用户面前 `msr pan` 显式开关）留 v2 安全批。
const SCTLR_ENABLE: u64 = (1 << 0) | (1 << 2) | (1 << 12) | (1 << 23);

/// 只由低半建表器调用，逐个写入标量描述符，避免引用高半常量池。
#[inline(always)]
unsafe fn map_boot_device(l2: *mut L2Table, addr: usize) {
    let pa = addr & !(TWO_MB - 1);
    let idx = (pa >> 21) & L2_INDEX_MASK;
    (&raw mut (*l2).0[idx]).write_volatile(block_descriptor_xn(pa, ATTR_DEVICE, SH_NONE));
}

/// 建表 + 编程系统寄存器 + 开 MMU。
///
/// 2b-1 起由 boot asm 在开 MMU 前后直接 `bl` 调用（顺序固定：先本函数后
/// [`enable_mmu`]）；不再经 HAL `init()`——rust_main 进来时 MMU 已开、在高半。
///
/// # Safety
/// 须在 EL1、MMU 关、启动单线程早期调用一次（由 boot asm 保证）；
/// 本函数与所调 paging 辅助全部落 `.text.boot` / 表落 `.bss.boot`（低半）。
#[no_mangle]
#[link_section = ".text.boot"]
pub unsafe extern "C" fn build_boot_pt(alt: usize) {
    // `&raw mut`：取静态裸指针，避开 `static_mut_refs` 借用告警（G0 单访问点）。
    let l1 = &raw mut BOOT_L1;
    let l2_low = &raw mut BOOT_L2_LOW;
    let l2_ram = &raw mut BOOT_L2_RAM;

    // L1[0] → 低区 L2；L1[1] → RAM L2。
    (&raw mut (*l1).0[0]).write_volatile(table_descriptor(l2_low as usize));
    (&raw mut (*l1).0[1]).write_volatile(table_descriptor(l2_ram as usize));

    // 低区 L2：仅映射本板设备。板型由 x0 传入，低半代码不取高半静态量。
    if alt >= 2 {
        // Reuse the otherwise unused low device table for L1[3]. L1[2]
        // covers the measured display and xHCI above the mapped RAM window.
        (&raw mut (*l1).0[0]).write_volatile(0);
        (&raw mut (*l1).0[3]).write_volatile(table_descriptor(l2_low as usize));
        if alt == 2 { map_boot_device(l2_low, crate::HIGH_UART); }
        map_boot_device(l2_low, crate::HIGH_GICD);
        map_boot_device(l2_low, crate::HIGH_GICR);
        map_boot_device(l2_low, if alt == 2 { 0xfee0_d000 } else { 0xfee0_e000 });
        let display = &raw mut BOOT_L2_DISPLAY;
        (&raw mut (*l1).0[2]).write_volatile(table_descriptor(display as usize));
        map_boot_device(display, crate::HIGH_GOP);
        map_boot_device(display, crate::HIGH_GOP + TWO_MB);
        map_boot_device(display, 0x8a80_0000);
    } else if alt != 0 {
        // PL011 与 GICD 同在 0x0200_0000 块；EFI 单核只需首个 GICR 的 RD 和 SGI 帧。
        map_boot_device(l2_low, crate::ALT_UART0_BASE);
        map_boot_device(l2_low, crate::ALT_GICD_BASE);
        map_boot_device(l2_low, crate::ALT_GICR_BASE);
        // The KBD1 consumer verifies the ACPI/PCI handoff before accessing either block.
        map_boot_device(l2_low, 0x0231_8000); // segment 0, bus 0, function 03.0
        map_boot_device(l2_low, 0x1400_F000); // validated xHCI BAR0
        // Device mapping only. The consumer also checks the actual GOP address,
        // pitch, pixel format and extent supplied by the firmware before writing.
        map_boot_device(l2_low, crate::ALT_GOP_BASE);
        map_boot_device(l2_low, crate::ALT_GOP_BASE + TWO_MB);
    } else {
        map_boot_device(l2_low, UART0_BASE);
        map_boot_device(l2_low, GICD_BASE);
        // VirtIO-MMIO：reset_virtio_mmio_window 在 VMO Drop 时通过高半直映访问。
        map_boot_device(l2_low, VIRTIO_MMIO0_PA);
        // QEMU virt：GICR 整窗 [0x080A_0000, 0x0900_0000)，首块与 GICD 重合。
        let mut pa = GICR_BASE & !(TWO_MB - 1);
        while pa < GICR_BASE + GICR_SIZE {
            map_boot_device(l2_low, pa);
            pa += TWO_MB;
        }
    }

    // RAM L2：[RAM_BASE, RAM_TOP) 逐 2MiB Normal 块（identity）。
    // BOOT_L2_RAM 由 L1[1] 指向，覆盖 [0x4000_0000, 0x8000_0000)（恰 1GiB）；
    // pa>>21 & 0x1FF 对 [RAM_BASE, RAM_TOP) 恰落在 [0, 512)。
    //
    // K-2：本循环与上方 dev_blocks 循环**必须 volatile 标量写**——release（fat LTO
    // +O3）把全展开后的 64 个编译期常量描述符折叠成 .rodata.cst16 常量池（匿名
    // .LCP 符号，源码钉不住段位），以 adrp+ldr q 从高半 .rodata 装载 + stp q,q
    // 向量化直写 → .text.boot（低半）ADRP ±4GB 越界断链（debug opt=1 保留标量
    // 循环故不断）。volatile 逐写从语义上禁绝向量化/常量池化，值退回 movz/movk
    // 立即数（LLVM AArch64 标量整数不走 literal pool）——与 2b-1 gotcha 同源的
    // boot 路径纪律：.text.boot 不得产生对高半数据的引用。
    // K-3：上方 BOOT_L1[0]/[1] 与下方 KERNEL_L1[0]/[1] 四写同款 volatile 化——
    // stp 合并对写同样是值折叠→cst16 池化的合法 O3 入口形态（折叠为绝对常量
    // 对后可走 ldr q+str q 直写）；至此 build_boot_pt 内同类「编译期常量表填充」
    // 复发向量已全关（配套断言：size.py --assert-flip 钉 .text.boot 全部 ADRP
    // 目标必低半，debug/release 双面执法）。
    let mut pa = RAM_BASE;
    while pa < RAM_TOP {
        let idx = (pa >> 21) & L2_INDEX_MASK;
        (&raw mut (*l2_ram).0[idx]).write_volatile(block_descriptor(pa, ATTR_NORMAL, SH_INNER));
        pa += TWO_MB;
    }

    // 2b-0：TTBR1 内核表——高半 KVA 与低半 PA 走同一对 L2（见 KERNEL_L1 文档）。
    let k_l1 = &raw mut KERNEL_L1;
    (&raw mut (*k_l1).0[0]).write_volatile(table_descriptor(l2_low as usize));
    (&raw mut (*k_l1).0[1]).write_volatile(table_descriptor(l2_ram as usize));

    if alt >= 2 {
        // L1[2] is reserved for guarded kernel stacks. Use an explicit low
        // device alias in TTBR1 only; leave the actual RAM and DMA PA intact.
        (&raw mut (*k_l1).0[0]).write_volatile(table_descriptor((&raw mut BOOT_L2_DISPLAY) as usize));
        (&raw mut (*k_l1).0[3]).write_volatile(table_descriptor(l2_low as usize));
    }
    // 表写入对页表遍历可见。
    dsb_ish();
}

/// K3 刀 3-3 件 2：身份表 `BOOT_L1` 的 PA（低半 VMA==PA 取址——PSCI 唤醒入口 `berry_psci_resume`
/// 过桥开 MMU 用；只从低半 asm `bl`）。高半 Rust 直取低半符号越 ADRP ±4GB，所以留在这个段里。
#[no_mangle]
#[link_section = ".text.boot"]
extern "C" fn boot_l1_pa() -> u64 {
    (&raw const BOOT_L1) as u64
}

#[no_mangle]
#[link_section = ".text.boot"]
unsafe extern "C" fn enable_mmu() {
    write_mair_el1(MAIR_EL1);
    // AS 位随 `ID_AA64MMFR0_EL1.ASIDBits`（16 位机置位）——读与判定全内联（本函数
    // 在开 MMU 之前执行，不得出现高半调用与新 ADRP 目标）。
    write_tcr_el1(TCR_EL1 | tcr_as_config(read_id_aa64mmfr0_el1()).1);
    // TTBR0 = 身份表（临时，2b-2 退役）；TTBR1 = 高半内核表（2b-0 起）。
    // 表在 .bss.boot 低半（VMA==PA），地址即 PA——2b-2 后新增表才需 virt_to_phys。
    write_ttbr0_el1((&raw const BOOT_L1) as u64);
    write_ttbr1_el1((&raw const KERNEL_L1) as u64);
    isb();
    // TTBR / 表写入全部落定后再开 MMU。
    dsb_ish();
    // 切换点：M|C|I 一齐开。本函数在 .text.boot（VA==PA，身份 TTBR0 已映），
    // 开启后下一条取指无缝；跳高半由 boot asm 随后完成（换 __stack_top 后 br）。
    write_sctlr_el1(SCTLR_ENABLE);
    isb();
}

/// 高半自校验（2b-0 引入；2b-2 起**只走高半**——低半身份已退役，PA 别名侧探针
/// 移交 ktest 的期望故障正向断言）：
/// - RAM 探针 = 静态魔数经高半直映读回并比对；
/// - 设备探针 = GICD_PIDR2（只读外设 ID 寄存器）经高半 Device 块读回，比对
///   GICv2 架构修订号——不只证「翻译不 fault」，还证读到的确是该外设。
/// 翻译坏了通常根本读不回（同步异常挂死）；值比对再兜一层「读回值正确」。
pub(crate) fn kva_alias_probe() -> bool {
    static PROBE_MAGIC: u64 = 0x0B05_2B0B_5A5C_0FF0;
    // 主体符号已链高半：本体 VMA 在高半直映区。
    let va = (&raw const PROBE_MAGIC) as usize;
    // SAFETY: 只读自身静态量（Normal 直映），读无副作用。
    let ram_ok = unsafe { (va as *const u64).read_volatile() } == PROBE_MAGIC;
    // GIC 初始化已按板型确定版本，复用同一判定与基址，不再探测另一块板的地址。
    let is_v3 = crate::gic::is_v3();
    let pidr2_off = if is_v3 { 0x0FFE8 } else { 0x0FE8 };
    // SAFETY: GICD 在本板的高半 Device 块内，PIDR2 是只读 ID 寄存器。
    let pidr2 = unsafe { crate::mmio::read(crate::gic::dist_base() + pidr2_off) };
    // PIDR2 bits[7:4] = 架构修订号（GICv2 = 0b0010、GICv3 = 0b0011）。
    let want_rev = if is_v3 { 0b0011 } else { 0b0010 };
    let gic_ok = (pidr2 >> 4) & 0xf == want_rev;
    ram_ok && gic_ok
}

// ---- 2b-2：ASID + 每任务 TTBR0 激活 + 低半退役（内存管理设计 §5.1/§5.2）----

/// 探测 ASID 位宽：`ID_AA64MMFR0_EL1.ASIDBits`（bits[7:4]）——0 → 8 位、2 → 16 位；
/// 其余为架构保留值，保守取 8。QEMU `virt`/cortex-a72 实测值由 ktest 打进关卡记录。
pub(crate) fn asid_bits() -> u32 {
    let v: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {0}, id_aa64mmfr0_el1", out(reg) v, options(nostack, preserves_flags)) };
    tcr_as_config(v).0
}

/// 读回 `TCR_EL1` 原值——[`enable_mmu`] 写入值的读面（启动自检比对用）。
pub fn tcr_el1() -> u64 {
    let v: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {0}, tcr_el1", out(reg) v, options(nostack, preserves_flags)) };
    v
}

/// `TCR_EL1.AS`（bit 36）读回：`true` = 硬件按 16 位解释 ASID。mm 总体设计第二节
/// 第 1 项的启动自检「`asid_bits()` 等于 16 当且仅当本位为 1」的读点（消费点 =
/// 内核 `aspace::try_alloc_asid` 首调用与 ktest 样本）。
pub fn tcr_as_set() -> bool {
    tcr_el1() & TCR_AS_BIT != 0
}

/// ASID 在 TTBR0 / `tlbi aside1` 操作数里的移位量：16 位 → [63:48]、8 位 → [55:48]
/// （TCR.A1=0：硬件 ASID 取自 TTBR0，与 TCR.AS=0 的 8 位取位一致）。
/// F0-2：ARMv8-A `TTBR0_EL1` 与 `TLBI ASIDE1*` 的 ASID 起始位恒为 bit 48
/// （8 位模式用 `[55:48]`，16 位模式 `TCR_EL1.AS=1` 用 `[63:48]`；修复此前 8 位错移 56 缺陷）。
#[inline(always)]
const fn asid_shift() -> u32 {
    ASID_SHIFT
}

/// 返回全部在线核当前在硬件 `TTBR0_EL1` 上激活的 ASID 快照
/// （Wave 2BC 起全域 16 槽——旧 `[u16; 2]` 形在 4..16 核上会漏掉 CPU2+ 的
/// 钉死号，ASID 分配器与页表帧回收的 I3 判据因此误判可复用）。
pub fn active_cpu_asids() -> [u16; crate::smp::MAX_CPUS_V2] {
    let mut out = [0u16; crate::smp::MAX_CPUS_V2];
    for (cpu, slot) in ACTIVE_CPU_ASID.iter().enumerate() {
        out[cpu] = slot.0.load(Ordering::Acquire);
    }
    out
}

/// 按 ASID 失效（`tlbi aside1is`；IS 口径——单核下与非 IS 等价，多核语义先立对）。
/// Vmar 的 unmap/protect 改叶后调用（2b-3 起独立出口，激活路径复用）。
pub(crate) unsafe fn tlbi_aside1(asid: u16) {
    let shift = asid_shift();
    asm!("tlbi aside1is, {0}", in(reg) (asid as u64) << shift, options(nostack, preserves_flags));
    dsb_ish();
    isb();
}

/// TTBR0 ASID 位域环回探针（2026-11-15 北极星审计修第三刀；boot 高半单线程
/// 窗调一次，`rust_main` 早期）。
///
/// 干什么：保 TTBR0 表基不动、只把 ASID 位域换成探针值（1）→ isb → 读回。
/// 位域丢（≠ 探针值）= 虚拟化层自管 guest ASID、寄存器读面不回真值（QEMU
/// HVF `-accel hvf` 实测：写 `1<<56|base` 读回 `0|base`）→ 按号 TLB 语义
/// （`tlbi aside1` + P0-3 免失效激活档的「同号项只来自同号激活史」前提）
/// 不可依托，置 [`ASID_TLB_UNTRUSTED`]。
///
/// 为什么这是**安全可探测面**：表基不变 ⇒ 本探针不改变任何翻译结果，只动
/// TLB 标记（换号 → 旧号项天然失配、按需重填，无正确性面）；真机/TCG/KVM
/// 位域忠实环回（TCR.A1=0 下 TTBR0.ASID 就是架构 ASID 源）→ 探针零命中、
/// 免失效档照走，行为零漂移。
///
/// # Safety
/// EL1、MMU 已开、boot 单线程 DAIF 屏蔽窗（调用点 `rust_main` 早期，先于
/// 任何任务地址空间激活）；本函数自恢复原 TTBR0 值。
pub unsafe fn probe_asid_field_roundtrip() {
    let saved: u64;
    // SAFETY: 特权读；EL1，无副作用。
    unsafe { asm!("mrs {0}, ttbr0_el1", out(reg) saved, options(nostack, preserves_flags)) };
    let shift = asid_shift();
    let probe_ttbr = (saved & !(0xFFFF_u64 << shift)) | (1u64 << shift);
    // SAFETY: 特权写；表基不变，仅换 ASID 标记（见函数注）。
    unsafe { write_ttbr0_el1(probe_ttbr) };
    // SAFETY: 特权读；isb 后必见新值（或虚拟化层的丢弃形）。
    let back: u64;
    unsafe {
        isb();
        asm!("mrs {0}, ttbr0_el1", out(reg) back, options(nostack, preserves_flags));
    }
    // SAFETY: 自恢复；特权写。
    unsafe { write_ttbr0_el1(saved) };
    // SAFETY: 特权屏障；恢复后指令流必见原值。
    unsafe { isb() };
    if (back >> shift) & 0xFFFF != 1 {
        ASID_TLB_UNTRUSTED.store(true, Ordering::Relaxed);
    }
}

/// [`ASID_TLB_UNTRUSTED`] 只读透传（可观测性——关卡行/诊断面用）。
pub fn asid_tlb_untrusted() -> bool {
    ASID_TLB_UNTRUSTED.load(Ordering::Relaxed)
}

/// 激活任务地址空间：TTBR0 ← `ttbr0_pa` + ASID（`ttbr0_pa == 0` = 无 AS → 内核
/// 空表，低半必然 fault）；CONTEXTIDR.PROCID = asid（可观测性——硬件 ASID 恒取
/// TTBR0，A1=0）；`tlbi aside1is` 防上一轮同号映射经 TLB 残留（§5.1 坑「TLB」）。
///
/// 只做寄存器操作，**不负责页表内容屏障**——填表方须在调用前 `dsb ish`
/// （见内核 `aspace` 模块）。
pub(crate) unsafe fn activate_ttbr0(ttbr0_pa: usize, asid: u16) {
    activate_ttbr0_regs(ttbr0_pa, asid);
    // 同号旧映射失效。
    tlbi_aside1(asid);
}

/// 激活的**寄存器面**（P0-3 抽出件）：TTBR0 ← 表+ASID + CONTEXTIDR.PROCID，
/// **不做任何 TLB 失效**——与 [`activate_ttbr0`] 共用，另经
/// `activate_ttbr0_keep_tlb` 对调度器开放（激活代数消费的免失效档）。
unsafe fn activate_ttbr0_regs(ttbr0_pa: usize, asid: u16) {
    let table = if ttbr0_pa == 0 {
        (&raw const NULL_L1) as usize - KERNEL_VA_BASE
    } else {
        ttbr0_pa
    };
    let shift = asid_shift();
    let ttbr = (asid as u64) << shift | table as u64;
    write_ttbr0_el1(ttbr);
    // CONTEXTIDR_EL1：PROCID = asid（软件镜像 + trace 关联；写后必跟 isb 保证同核后继 mrs 立即可见）。
    // 编码单源 berry-asidface（号直接落 PROCID 低 16 位——ARMv8.0 的 PROCID 是 24 位，整个号放得进）。
    asm!(
        "msr contextidr_el1, {0}",
        in(reg) contextidr_encode(asid),
        options(nostack, preserves_flags)
    );
    isb();
    // 镜像**后置**于硬件切换的上下文同步点（页表帧回收刀 K1a 第 6 件）：
    // 读者 Acquire 见新号 ⇒ 本核 TTBR0 已切到新表（isb 保证后续指令不再用
    // 旧翻译，其后才发布的镜像不可能先于切换可见）。这是页表帧归还判据 I3
    // 的正确性前提——「某号不在任一核镜像里 = 无核 TTBR0 在该号的表上」。
    // 原位（isb 之前）留有几条指令的窗：读者会看到「新号加旧 TTBR0」。
    // 反向窗（硬件已切、镜像仍是旧号）对两类读者无害：①窗内硬件刚载入的
    // 新号属正在被激活的活树——其 root Vmar 被运行任务经 Process 钉着，
    // 结构性不可能同时进入归还判定；②窗内镜像多报的旧号此刻仍在用（它
    // 刚被换下——号随表帧归还才放，而归还在镜像仍报它时不会发生），故对
    // 归还判定与分配器钉死掩码只是偏保守（多延迟一拍、少发一个仍在用的
    // 号），不会跳过任何空闲号，也不会多发任何在用号。两条 `asm!` 均未
    // 声明 `nomem`，本 store 不会被编译器提到 TTBR0 写入之前。
    let cpu = crate::smp::cpu_id();
    if cpu < ACTIVE_CPU_ASID.len() {
        ACTIVE_CPU_ASID[cpu].0.store(asid, Ordering::Release);
    }
}

/// 激活任务地址空间（**免失效档**）：寄存器面同 [`activate_ttbr0`]，但跳过
/// `tlbi aside1is`+`dsb ish`。调用方合同（P0-3 激活代数消费律）：本核上次
/// 激活该 ASID 以来**回卷代数未变**——该号在本核 TLB 里的项全为有效项
/// （改叶路径自带按号失效 + 广播；同号复用的安全依据**不是**「只经回卷」
/// ——分配器的 `free` 直接清位图位且不回退游标，跨回卷存活的号迟释放后
/// 会被前向扫描不经回卷重发〔`rolled=false`〕。真正的依据是上一代持有者
/// 的根 Vmar `Drop`：整树清零后 `tlbi aside1is`〔Inner Shareable 域广播，
/// 内含 `dsb ish`〕加 SGI 全核全量失效，把该号的旧项清在前；回卷 quiesce
/// 只是回卷路径上的兜底）。违约 = 同号旧映射可能残留（§5.1 坑「TLB」）。
///
/// **虚化降级**（2026-11-15 北极星审计修第三刀）：[`ASID_TLB_UNTRUSTED`]
/// 置位（TTBR0 ASID 位域读回不环回——QEMU HVF 形虚拟化）时**整档退化为
/// [`activate_ttbr0` 全量档**。免失效档的正确性前提 = 「按号失效 + 按号
/// 标记的 TLB 语义」成立（同号项只可能来自同号激活史）；HVF 把 guest 的
/// TTBR0.ASID 自管（读回丢弃位域——boot 探针实测），TLB 标记面不随 guest
/// ASID 走 ⇒ 跨表切换不失效 = 旧表项对新表别名（实测形态：TAGTAB 后 pager
/// 取指 0x10c64 / svcmgr `copy_to_user` 写栈页，均 L3 翻译错——SW 走查叶
/// 在、HW 走查叶无，HW/SW 走查面分裂）。全量档多付一次 `tlbi aside1is`，
/// 正确性优先；TCG/KVM/真机（位域环回）零漂移照走免失效档。
pub(crate) unsafe fn activate_ttbr0_keep_tlb(ttbr0_pa: usize, asid: u16) {
    if ASID_TLB_UNTRUSTED.load(Ordering::Relaxed) {
        activate_ttbr0(ttbr0_pa, asid);
        return;
    }
    activate_ttbr0_regs(ttbr0_pa, asid);
}

/// 读当前 TTBR0_EL1 的表基 PA（bits[47:12]，ASID 位剔除；无 AS 时 = 内核空表
/// PA）。3-2：syscall copy 路径逐页走查**调用者自身表**用——EL0 svc 时异常
/// 不切 AS，TTBR0 仍是调用者页表。
pub(crate) fn current_ttbr0_pa() -> usize {
    let ttbr: u64;
    // SAFETY: 特权读；EL1，无副作用。
    unsafe { asm!("mrs {0}, ttbr0_el1", out(reg) ttbr, options(nostack, preserves_flags)) };
    ttbr as usize & 0x0000_FFFF_FFFF_F000
}

/// 读当前 TTBR1_EL1 内核表基 PA（bits[47:12]；W3-Q104 freeze_syscalls_table
/// walk 用——高半 .text 不得静态引用 `.bss.boot` 低半表符号，见该函数内注释）。
pub(crate) fn current_ttbr1_pa() -> usize {
    let ttbr: u64;
    // SAFETY: 特权读；EL1，无副作用。
    unsafe { asm!("mrs {0}, ttbr1_el1", out(reg) ttbr, options(nostack, preserves_flags)) };
    ttbr as usize & 0x0000_FFFF_FFFF_F000
}

/// Wave 0 W0-8b：在内核高半 `TTBR1_EL1` 根表 `L1[l1_idx]` 挂接一张 L2 表（如 `l1_idx = 2`
/// 用于 `0xFFFF_FF80_8000_0000` 起的带守卫页内核栈 vmalloc 窗）。
///
/// # Safety
/// `l1_idx` 须在 2..512 之间且尚未被占用；`l2_pa` 须为 4KiB 对齐、已清零的常驻物理页。
pub unsafe fn ttbr1_install_l2(l1_idx: usize, l2_pa: usize) {
    debug_assert!((2..PTES_PER_TABLE).contains(&l1_idx));
    debug_assert_eq!(l2_pa & 0xFFF, 0);
    let l1 = (current_ttbr1_pa() + KERNEL_VA_BASE) as *mut u64;
    // SAFETY: 表项清零完毕，先屏障再写 L1 项并再屏障。
    unsafe {
        dsb_ish();
        l1.add(l1_idx).write_volatile(table_descriptor(l2_pa));
        dsb_ish();
        isb();
    }
}

/// Wave 0 W0-8b：Inner Shareable 域单页内核高半 VA TLB 失效（`tlbi vaae1is`）。
#[inline]
pub fn tlbi_vaae1is(va: usize) {
    let arg = (va as u64 >> 12) & 0x0000_0FFF_FFFF_FFFF;
    // SAFETY: 特权 TLB 维护指令，EL1 安全执行，无内存副作用。
    unsafe {
        asm!(
            "dsb ishst",
            "tlbi vaae1is, {0}",
            "dsb ish",
            "isb",
            in(reg) arg,
            options(nostack, preserves_flags),
        );
    }
}

/// Wave 0 W0-8b：构造 EL1 可读写、双禁执行（`AP_EL1_RW | PXN | UXN`）的 4KiB 内核页描述符。
#[inline(always)]
pub const fn page_descriptor_kernel_rw_xn(pa: usize) -> u64 {
    page_descriptor_kernel(pa, AP_EL1_RW, PXN | UXN)
}

/// S-4 4-2：当前 ASID——syscall copy 链读者解析 per-AS PT 锁的键；demand
/// 探针（`dpg::probe`）asid 反查同源。与 [`current_ttbr0_pa`] 同一激活窗
/// （EL0 syscall 不切 AS，天然 = 调用者 ASID，同窗一致键）。
///
/// **读点 = CONTEXTIDR_EL1（软件镜像），不读 TTBR0 位域**（2026-11-15 北极
/// 星审计修第二刀）：TTBR0 读回取位在两档加速器上都不可靠——①TCG/HVF
/// 8 位 ASID 机（HVF `-cpu host` 实测 `ID_AA64MMFR0.ASIDBits=0`）上 ASID
/// 落 [63:56]，`>>48` 读出的是 `asid<<8`（错键）；②HVF 对 TTBR0_EL1 读回
/// **丢弃 ASID 位域**（实测写 `1<<56|table` 读回 `0|table`——Hypervisor 自管
/// shadow TLB 的 ASID，寄存器读面不回真值）。CONTEXTIDR 是激活面
/// [`activate_ttbr0_regs`] 每次同窗写入的软件镜像——编码单源 berry-asidface 的
/// `contextidr_encode`（号直接落 `PROCID` 低 16 位：ARMv8.0 的 `PROCID` 是 24 位，
/// 16 位号整个放得进；早先的 `asid << 13` 只对 8 位号成立，号不小于 2048 即被
/// `PROCID` 位宽截断），两档加速器均忠实回读。per-CPU 寄存器 = SMP 各核各自回读
/// 各自激活值，无共享静态镜像的跨核串键面。
pub(crate) fn current_asid() -> u16 {
    let cid: u64;
    // SAFETY: 特权读；EL1，无副作用。
    unsafe { asm!("mrs {0}, contextidr_el1", out(reg) cid, options(nostack, preserves_flags)) };
    contextidr_decode(cid)
}

/// `CONTEXTIDR_EL1` 软件镜像的环回自检（ktest 用）：按 [`activate_ttbr0_regs`] 同一编码
/// 写入 `asid`，经 [`current_asid`] 读回，返回读回值，原值复原。QEMU TCG 忠实保留 32 位，
/// 新旧编码都过；只有把 `PROCID` 之外的位清掉的 ARMv8.0 真机才分得出——编码律的牙在
/// berry-asidface 的宿主机钉板，本函数在真机上的读数是行为面的那份。
pub(crate) fn contextidr_roundtrip(asid: u16) -> u16 {
    let saved: u64;
    // SAFETY: 只读系统寄存器；EL1，无副作用。
    unsafe { asm!("mrs {0}, contextidr_el1", out(reg) saved, options(nostack, preserves_flags)) };
    // SAFETY: 写 CONTEXTIDR_EL1（软件镜像，不参与地址翻译）；ktest 的单线程屏蔽窗内调用。
    unsafe {
        asm!("msr contextidr_el1, {0}", in(reg) contextidr_encode(asid), options(nostack, preserves_flags));
        isb();
    }
    let got = current_asid();
    // SAFETY: 写回原值；同上窗。
    unsafe {
        asm!("msr contextidr_el1, {0}", in(reg) saved, options(nostack, preserves_flags));
        isb();
    }
    got
}

/// 低半身份表退役（2b-2）：TTBR0 ← 内核空表（ASID 0）+ **全量 TLB 失效**。
/// 此后低半任何访问必然 fault——ktest 以期望故障正向断言之。
/// 用 `vmalle1is`：身份时代的低半 TLB 项是 global（boot 块描述符 nG=0），按号
/// 失效够不着 global 项；全量清（高半内核项随后经 TTBR1 重走查，无害）。
/// 回退开关：[`RETIRE_IDENTITY`]。
pub(crate) unsafe fn retire_low_half() {
    if !RETIRE_IDENTITY {
        return;
    }
    activate_ttbr0(0, 0);
    flush_all_asid();
}

/// 全量失效（ASID 分配器回卷 / 低半退役用）。注意：正确的「全量」指令是
/// `vmalle1is`（含 global 项；`aside1` 家族只按号失效、够不着 global）。
/// 设计文档 §5.2 原文写的 `tlbi aside1all` 并非真实助记符，此处即更正。
pub(crate) unsafe fn flush_all_asid() {
    asm!("tlbi vmalle1is", options(nostack, preserves_flags));
    dsb_ish();
    isb();
}

/// S-4 收端本地全量失效（SGI #2 handler 专用，tlbshoot::irq_ack 调）：非 IS
/// `vmalle1`——发端 SGI 已按核定向（Others 排自核），收端只清自己的 TLB、
/// 不再广播。含 global 项（`aside1` 家族按号失效够不着 global）。`dsb ish`
/// 保证失效完成先于回执可见。自解不经过 eret，显式 ISB 同步两条路径。
pub(crate) unsafe fn flush_local_all() {
    dsb_ish();
    asm!("tlbi vmalle1", options(nostack, preserves_flags));
    dsb_ish();
    asm!("isb", options(nostack, preserves_flags));
}

// ---- W3-Q104（03 号分派审计机会五 5b）：SYSCALLS 派发表固化 RO ----

/// 固化完成标记（ktest 自证用；boot 窗内置位后恒 `true`）。
static SYSCALLS_RO: AtomicBool = AtomicBool::new(false);

/// SYSCALLS 表是否已固化只读（ktest 断言门自证用）。
pub fn syscalls_table_ro() -> bool {
    SYSCALLS_RO.load(Ordering::Relaxed)
}

/// 把 `SYSCALLS` 派发表所在 2MiB 块拆成 4KiB 叶、**仅表页本体**置
/// **EL1 只读**（表 = 256 槽 × 16B 恰一整页，#[repr(C, align(4096))]
/// wrapper 保证页对齐 + 整页独占），其余 511 页逐位保真原块 RW——函数
/// 指针表 W^X 固化（`research/内核深度进化/03-syscall分派审计.md`
/// 机会五 5b：boot 期 [`crate::syscall::install`] 填毕、终生只读却留
/// 可写页的分派面关死；此后任何写 = D-abort(current-EL) 权限错
/// fatal——ktest 期望故障探针正向断言之）。
/// R490 三轮：**不冻邻页**——邻页静态量随链接布局漂移换人（两轮 smoke
/// 红：debug 布局冻住 ktest EBUF、CI 布局冻住 KLOG_SNAP_STAGE 区带写
/// 者），「邻页无运行期写者」论断不可靠；表整页独占后冻本页即完备。
///
/// 为什么必须拆块：高半内核映射是 L2 2MiB **块描述符**（`build_boot_pt`），
/// AP 位长在块上——直接改块权限 = 整个 2MiB（`.data`/`.bss` 同块全体静态
/// 量）一起失写，boot 必死。故插一张 L3 把该块劈成 512 张 4KiB 叶。
///
/// 时序合同：**只能在高半经 TTBR1 活跃时调**（`rust_main` 单线程 DAIF 屏
/// 蔽尾窗、smp_bringup 前）——本函数对该块内代码/数据的取指与数据访问
/// 走高半映射；低半身份已在 2b-2 退役（`retire_low_half` 在 boot 早期），
/// 不存在低半走查面。副核 `bl enable_mmu` 消费表基只读，walk 到的即新
/// 拓扑（表项写毕经 `dsb ish` 才切 L2 项），无共享窗。
///
/// # Safety
/// boot 单线程调用一次；只写页表项（RAM L2 目标槽 + `SPLIT_L3_SYSCALLS`
/// 专表，高半 .bss）与 `SYSCALLS_RO` 标记，不触碰任何运行期数据。
pub unsafe fn freeze_syscalls_table() {
    extern "C" {
        static __text_start: u8;
        static __text_end: u8;
        static __rodata_start: u8;
        static __rodata_end: u8;
        static __kernel_end: u8;
    }
    // 镜像布局：VMA - KERNEL_VA_BASE == LMA（linker 脚本，全段 4KiB 对齐）。
    let sva = crate::syscall::table_addr();
    debug_assert_eq!(sva & 0xFFF, 0, "SYSCALLS 须 4KiB 对齐");
    let spa = sva - KERNEL_VA_BASE;
    let tgt_pf = spa >> 12;

    let text_start_pa = (&raw const __text_start as usize) - KERNEL_VA_BASE;
    let text_end_pa = (&raw const __text_end as usize) - KERNEL_VA_BASE;
    let rodata_start_pa = (&raw const __rodata_start as usize) - KERNEL_VA_BASE;
    let rodata_end_pa = (&raw const __rodata_end as usize) - KERNEL_VA_BASE;
    let kernel_end_pa = (&raw const __kernel_end as usize) - KERNEL_VA_BASE;

    let text_start_pf = text_start_pa >> 12;
    let text_end_pf = text_end_pa >> 12;
    let rodata_start_pf = rodata_start_pa >> 12;
    let rodata_end_pf = rodata_end_pa >> 12;

    // 覆盖 [RAM_BASE, align_up(__kernel_end, 2MiB)) 的全部 L2 2MiB 块（上限 16 块 = 32MiB 内核镜像）。
    const SPLIT_L3_MAX: usize = 16;
    let img_blocks = ((kernel_end_pa - RAM_BASE) + TWO_MB - 1) / TWO_MB;
    assert!(
        img_blocks <= SPLIT_L3_MAX,
        "freeze_syscalls_table: 内核镜像超过 32MiB L3 拆分上限"
    );
    assert!(
        spa >= RAM_BASE && spa < RAM_BASE + img_blocks * TWO_MB,
        "freeze_syscalls_table: SYSCALLS 越出内核镜像 L2 拆分范围"
    );

    // RAM L2 表基：运行期从 TTBR1_EL1 walk（避免 ADRP ±4GiB 断链）。
    let l1_pa = current_ttbr1_pa();
    let l1 = (l1_pa + KERNEL_VA_BASE) as *const u64;
    let l2_desc = unsafe { (&raw const *l1.add(1)).read_volatile() };
    debug_assert_eq!(l2_desc & 0x3, 0b11, "L1[1] 须是有效表描述符");
    let l2 = (((l2_desc & 0x0000_FFFF_FFFF_F000) as usize) + KERNEL_VA_BASE) as *mut L2Table;

    // Wave 0 W0-6a 全核 EL1 W^X 拆分表（高半普通 .bss，boot asm 已清零）：
    // - [RAM_BASE, __text_start): .text.boot + 早期栈 + .bss.boot → RW + UXN（副核 enable_mmu 仍需执行）
    // - [__text_start, __text_end): .text → AP_RO + UXN（EL1 只读可执行，禁写代码段）
    // - [__rodata_start, __rodata_end): .rodata + PT_NOTE → AP_RO + PXN + UXN（只读禁执行）
    // - SYSCALLS 页 → AP_RO + PXN + UXN（只读禁执行）
    // - 其余镜像页（.data/.bss/栈/尾页）→ AP_EL1_RW + PXN + UXN（读写禁执行）
    // - 镜像之后的全部 2MiB RAM 直映块 → 块级置 PXN | UXN（内核堆与物理页帧禁执行）
    static mut SPLIT_L3_SYSCALLS: [L3Table; SPLIT_L3_MAX] =
        [const { L3Table([0; PTES_PER_TABLE]) }; SPLIT_L3_MAX];

    for b in 0..img_blocks {
        let old_block = unsafe { (&raw const (*l2).0[b]).read_volatile() };
        debug_assert_eq!(old_block & 0x3, 0b01, "拆分目标须是有效 2MiB 块描述符");
        let block_pa = (old_block & !0x1F_FFFF) as usize;
        let l3 = unsafe { &raw mut SPLIT_L3_SYSCALLS[b] };
        for i in 0..PTES_PER_TABLE {
            let pf = (block_pa >> 12) + i;
            let (ap, xn) = if pf < text_start_pf {
                (AP_EL1_RW, UXN)
            } else if pf < text_end_pf {
                (AP_RO, UXN)
            } else if pf >= rodata_start_pf && pf < rodata_end_pf {
                (AP_RO, PXN | UXN)
            } else if pf == tgt_pf {
                (AP_RO, PXN | UXN)
            } else {
                (AP_EL1_RW, PXN | UXN)
            };
            unsafe {
                (&raw mut (*l3).0[i]).write_volatile(page_descriptor_kernel(pf << 12, ap, xn));
            }
        }
    }

    // 标记先置后翻（单线程窗零观察者）。
    SYSCALLS_RO.store(true, Ordering::Release);

    // 先 L3 后 L2，并将镜像之外的全部直映 RAM 2MiB 块置 PXN | UXN，最后统一刷 TLB。
    unsafe { dsb_ish() };
    for b in 0..img_blocks {
        let l3_pa = (unsafe { &raw const SPLIT_L3_SYSCALLS[b] } as usize) - KERNEL_VA_BASE;
        unsafe { (&raw mut (*l2).0[b]).write_volatile(table_descriptor(l3_pa)) };
    }
    for b in img_blocks..PTES_PER_TABLE {
        let old = unsafe { (&raw const (*l2).0[b]).read_volatile() };
        if old & 0x3 == 0b01 {
            unsafe { (&raw mut (*l2).0[b]).write_volatile(old | PXN | UXN) };
        }
    }
    unsafe { dsb_ish() };
    unsafe { flush_all_asid() };
}

/// F0-1：PoU 指令/数据缓存一致性同步（ARM DDI 0487 B2.4.4）。
///
/// 内核经高半直映 `kva`（`KERNEL_VA_BASE + pa`）写代码页或填零页后、向页表装入
/// 可执行有效叶 PTE 之前调用：
/// 1. `CTR_EL0.IDC == 0` 时按 `DminLine` 执行 `dc cvau` 将脏数据推至 PoU；
/// 2. `dsb ish` 保数据写及 D-cache 清理对 Inner Shareable 域取指面可见；
/// 3. `CTR_EL0.DIC == 0` 时失效 I-cache：`L1Ip == PIPT` 用 `ic ivau`（Inner
///    Shareable 硬件广播），VIPT/别名形态用 `ic ialluis` 全集失效防跨 VA 色彩残留；
/// 4. `dsb ish` + `isb` 收口。
pub(crate) fn sync_icache_pou(kva: usize, len: usize) {
    if len == 0 {
        return;
    }
    let mut ctr = CTR_CACHE.load(Ordering::Relaxed);
    if ctr == u64::MAX {
        // SAFETY: ctr_el0 为只读缓存类型寄存器，EL1 直读无副作用。
        unsafe { asm!("mrs {0}, ctr_el0", out(reg) ctr, options(nostack, preserves_flags)) };
        CTR_CACHE.store(ctr, Ordering::Relaxed);
    }
    let plan = ctr_pou_plan(ctr);
    if let Some(dline) = plan.d_clean_step {
        if let Some((mut p, end)) = cache_line_span(kva, len, dline) {
            while p < end {
                // SAFETY: kva 属内核有效 Normal WB 直映窗口，dc cvau 仅刷缓存行到 PoU。
                unsafe { asm!("dc cvau, {0}", in(reg) p, options(nostack, preserves_flags)) };
                p += dline;
            }
        }
    }
    // SAFETY: 屏障指令，保证前序数据写与 dc cvau 在 Inner Shareable 域完结。
    unsafe { dsb_ish() };
    if let Some(iline) = plan.i_inval_step {
        match plan.icache_policy {
            IcachePolicy::Pipt => {
                if let Some((mut p, end)) = cache_line_span(kva, len, iline) {
                    while p < end {
                        // SAFETY: PIPT 下按物理标记匹配，kva 与用户 VA 共享同一物理行且 IS 广播。
                        unsafe {
                            asm!("ic ivau, {0}", in(reg) p, options(nostack, preserves_flags))
                        };
                        p += iline;
                    }
                }
            }
            IcachePolicy::ViptOrAliasing => {
                // SAFETY: EL1 特权全集指令缓存失效（Inner Shareable），消除高半 KVA 与低半 EL0 VA 异色别名。
                unsafe { asm!("ic ialluis", options(nostack, preserves_flags)) };
            }
        }
        // SAFETY: 屏障指令，等待 I-cache 失效广播完成并刷新本核取指流水线。
        unsafe {
            dsb_ish();
            isb();
        }
    } else {
        // SAFETY: DIC=1 免显式失效 I-cache，但本核后续取指仍须上下文同步。
        unsafe { isb() };
    }
}

#[inline]
fn read_ctr_cached() -> u64 {
    let mut ctr = CTR_CACHE.load(Ordering::Relaxed);
    if ctr == u64::MAX {
        // SAFETY: ctr_el0 为只读缓存类型寄存器，EL1 直读无副作用。
        unsafe { asm!("mrs {0}, ctr_el0", out(reg) ctr, options(nostack, preserves_flags)) };
        CTR_CACHE.store(ctr, Ordering::Relaxed);
    }
    ctr
}

/// F0-4：DMA 发送前将数据缓存脏行推至一致性点 PoC（`dc cvac` + `dsb sy`）。
pub(crate) fn cache_poc_clean(kva: usize, len: usize) {
    if len == 0 {
        return;
    }
    let dline = ctr_dmin_line(read_ctr_cached());
    if let Some((mut p, end)) = cache_line_span(kva, len, dline) {
        while p < end {
            // SAFETY: kva 属内核有效 Normal WB 直映窗口，dc cvac 将脏缓存行刷至 PoC。
            unsafe { asm!("dc cvac, {0}", in(reg) p, options(nostack, preserves_flags)) };
            p += dline;
        }
    }
    // SAFETY: 全系统屏障，确保缓存行写回在后续设备门铃 MMIO 写之前对外部总线可见。
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
}

/// F0-4：DMA 接收/双向缓冲清理并失效至一致性点 PoC（`dc civac` + `dsb sy`；用 `civac` 而非裸 `ivac`
/// 防止非缓存行对齐边界丢弃相邻 CPU 脏字节）。
pub(crate) fn cache_poc_clean_invalidate(kva: usize, len: usize) {
    if len == 0 {
        return;
    }
    let dline = ctr_dmin_line(read_ctr_cached());
    if let Some((mut p, end)) = cache_line_span(kva, len, dline) {
        while p < end {
            // SAFETY: kva 属内核有效 Normal WB 直映窗口，dc civac 先刷脏再失效该行。
            unsafe { asm!("dc civac, {0}", in(reg) p, options(nostack, preserves_flags)) };
            p += dline;
        }
    }
    // SAFETY: 全系统屏障，确保缓存失效先于后续 CPU 读完成。
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
}

/// F0-4：MMIO 窗口销毁时的内核级 VirtIO `STATUS = 0` 自动复位防线。
///
/// 扫描 `[pa_base, pa_base + size)` 与板级 `[VIRTIO_MMIO0_PA, +VIRTIO_MMIO_LEN)` 的交集内所有
/// `0x200` 对齐传输槽：若 `MagicValue == 0x74726976`（`"virt"`）、`DeviceID != 0` 且当前 `Status != 0`，
/// 立即经 `KERNEL_VA_BASE` Device-nGnRnE 高半直映写 `Status = 0` 并 `dsb sy`，切断崩溃驱动遗留的异步 DMA。
pub(crate) fn reset_virtio_mmio_window(pa_base: usize, size: usize) {
    if crate::alt_board() {
        return; // 未映射 QEMU 的 virtio-mmio 窗，禁探槽。
    }
    const SLOT_STRIDE: usize = 0x200;
    const VIRTIO_MAGIC: u32 = 0x7472_6976;
    const OFF_DEVICE_ID: usize = 0x008;
    const OFF_STATUS: usize = 0x070;

    let Some(pa_end) = pa_base.checked_add(size) else {
        return;
    };
    let win_start = pa_base.max(VIRTIO_MMIO0_PA);
    let win_end = pa_end.min(VIRTIO_MMIO0_PA + VIRTIO_MMIO_LEN);
    if win_start >= win_end {
        return;
    }
    let mut slot_pa = (win_start + SLOT_STRIDE - 1) & !(SLOT_STRIDE - 1);
    let mut did_reset = false;
    while slot_pa + SLOT_STRIDE <= win_end {
        let base_kva = KERNEL_VA_BASE + slot_pa;
        // SAFETY: KERNEL_L2_LOW 已将 [0, 0x4000_0000) 映射为 EL1 Device-nGnRnE；32 位对齐寄存器访问。
        unsafe {
            let magic = (base_kva as *const u32).read_volatile();
            if magic == VIRTIO_MAGIC {
                let dev_id = ((base_kva + OFF_DEVICE_ID) as *const u32).read_volatile();
                if dev_id != 0 {
                    let status_ptr = (base_kva + OFF_STATUS) as *mut u32;
                    if status_ptr.read_volatile() != 0 {
                        status_ptr.write_volatile(0);
                        did_reset = true;
                    }
                }
            }
        }
        slot_pa += SLOT_STRIDE;
    }
    if did_reset {
        // SAFETY: 全系统屏障，确保 VirtIO 复位写立即送达设备总线。
        unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
    }
}

#[inline(always)]
unsafe fn write_mair_el1(v: u64) {
    asm!("msr mair_el1, {0}", in(reg) v, options(nostack, preserves_flags));
}
/// 读 `ID_AA64MMFR0_EL1`。**必须内联**——唯一调用者 [`enable_mmu`] 在 `.text.boot`
/// 低半、开 MMU 之前执行，不得出现高半调用与新 ADRP 目标。
#[inline(always)]
unsafe fn read_id_aa64mmfr0_el1() -> u64 {
    let v: u64;
    // SAFETY: 只读 ID 寄存器；EL1 任意异常级可读，无副作用（开 MMU 前的 boot 窗同样成立）。
    asm!("mrs {0}, id_aa64mmfr0_el1", out(reg) v, options(nostack, preserves_flags));
    v
}
#[inline(always)]
unsafe fn write_tcr_el1(v: u64) {
    asm!("msr tcr_el1, {0}", in(reg) v, options(nostack, preserves_flags));
}
#[inline(always)]
unsafe fn write_ttbr0_el1(v: u64) {
    asm!("msr ttbr0_el1, {0}", in(reg) v, options(nostack, preserves_flags));
}
#[inline(always)]
unsafe fn write_ttbr1_el1(v: u64) {
    asm!("msr ttbr1_el1, {0}", in(reg) v, options(nostack, preserves_flags));
}
#[inline(always)]
unsafe fn write_sctlr_el1(v: u64) {
    asm!("msr sctlr_el1, {0}", in(reg) v, options(nostack));
}
#[inline(always)]
unsafe fn isb() {
    asm!("isb", options(nostack, preserves_flags));
}
#[inline(always)]
unsafe fn dsb_ish() {
    asm!("dsb ish", options(nostack, preserves_flags));
}
