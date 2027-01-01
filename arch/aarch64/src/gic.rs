//! GICv2 中断控制器驱动（QEMU `virt` 默认 GICv2）。
//!
//! 内存图（QEMU `hw/arm/virt.c`）：GICD（distributor）@`0x0800_0000`、
//! GICC（CPU interface）@`0x0801_0000`。SMP 双核在役（CPU0/CPU1 双 GICC 初始化）：配 **IRQ27 = CNTV 虚拟
//! 定时器** + IRQ33 = PL011_RX、IRQ39 = PL061、IRQ40 = PL1_RX 与 SGI 双号
//!（PPI=16..31、SPI=32+；Phase 1 单核旧注 2026-11-17 系统审计翻正）。
//!
//! **GICD 序**（plan Step 7）：`CTLR=0` → 读 `GICD_TYPER.ITLinesNumber`、逐组
//! （ID 0..31 与全部 SPI 组）禁/清 pending/去活（`ICENABLER<n>`/`ICPENDR<n>`/
//! `ICACTIVER<n>`）→ 向最高一组末位 SPI 的优先级字节写全 1 读回、探优先级位宽 →
//! 设 IRQ27 优先级/target/触发 → `ISENABLER0 bit27` → `CTLR=1`。**GICC**：
//! `PMR`=探测掩码 → `CTLR=1`。DAIF 仍屏蔽——Step 8 才 `daifclr #2`。
//!
//! **IAR-before-EOIR 不变式**：handler 先读 [`acknowledge`]（取 IRQ ID、ack），
//! 处理完写 [`end`]（同 ID）。漏 EOIR → GIC 卡死不再投递（Step 8 在 timer handler 落地）。
//!
//! **触发方式**：ARM 架构定时器（generic timer）内部为电平触发，故 ICFGR 用
//! **level（0b01）**——非 plan 草记的 edge（0b10）。edge 下若重武装时电平仍高会漏周期
//! tick；level 配合「先重武装 timer、再 EOIR」最稳。QEMU ICFGR 对 PPI 可能强制 level，
//! 写 level 与读回一致。

mod routes;
pub use routes::install_cpu_targets;
pub(crate) use routes::{cpu_count, target_mpidr};

use crate::mmio;
use crate::{GICD_BASE, GICC_BASE, GICR_BASE, GICR_STRIDE, KERNEL_VA_BASE};
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// GICv2 分发器寄存器位域（组数/末位 INTID/优先级位宽/掩码）——单源在
/// berry-wakeface（host 钉板在那边，位宽探测的牙只在那边；本模块消费同一函数）。
pub use berry_wakeface::{
    banks_of, prio_bits_of, prio_mask_of, top_intid_of, TOP_INTID_CAP,
};

/// MMIO 走高半直映别名（2b-2 低半退役：低半身份不再可用）。物理基址常量留在
/// `lib.rs` 供 boot 建表（表内容须 PA）。
#[inline]
pub(crate) fn dist_base() -> usize {
    KERNEL_VA_BASE + if crate::high_mmio() {crate::HIGH_GICD} else if crate::alt_board() { crate::ALT_GICD_BASE } else { GICD_BASE }
}

// GICC MMIO 仅 GICv2（QEMU virt）使用，GICv3 经 ICC_* 系统寄存器。
const GICC: usize = KERNEL_VA_BASE + GICC_BASE;

/// IRQ 编号：CNTV 虚拟定时器（PPI 11，GICv2 ID 27）。
pub const IRQ_CNTV: usize = 27;
/// IRQ 编号：PL011 UART0 RX（SPI 1 + 16 SGI + 16 PPI，P5 A-1）。QEMU `virt`
/// 接线活证双源：zCore 同板 `irq_enable(33)` + QEMU 自产 DTB `LEVEL_HIGH`。
/// 若接线有误，`exception_irq` 未知源分支 loud 打 `irq? id=N`（bring-up 面）。
pub const IRQ_PL011_RX: usize = 33;
/// IRQ 编号：第二 PL011 UART1 RX（SPI 8 + 16 SGI + 16 PPI，sim-S1）。QEMU
/// `virt` 双 `-serial` 配置 DTB 实证（QEMU 11.0.3 dumpdtb：`interrupts =
/// <0x00 0x08 0x04>` = SPI 8/LEVEL_HIGH；单串口配置设备不存在——在席门见
/// [`crate::UART1_BASE`] 注，fw_cfg `opt/berry/simdev`）。
pub const IRQ_PL1_RX: usize = 40;
/// IRQ 编号：PL061 GPIO（SPI 7 + 16 SGI + 16 PPI，sim-S2 A4②）。QEMU `virt`
/// DTB 实证：`pl061@9030000` `interrupts = <0x00 0x07 0x04>` = SPI 7/LEVEL_HIGH
///（GPIO3 = 电源键——QMP `system_powerdown` 脉冲）。电平去活 = PL061 ICR
/// 写 1 清边沿锁存（handler pre-EOI 铁序，`pl061.rs` 模块头）。
pub const IRQ_PL061: usize = 39;
/// SGI 号分配（S-3 §2.2）：1 = `SGI_RESCHEDULE`（跨核唤醒戳）；2 = TLB
/// shootdown 回执（S-4 4-1 现役——收端 = trap.rs SGI_TLB 臂 + tlbshoot 模块）；
/// **0 保留不用**（复位默认值域，观测面干净性）。
pub const SGI_RESCHEDULE: u8 = 1;
pub const SGI_TLB_SHOOTDOWN: u8 = 2;
/// IAR 读到的「无中断」值。
pub const SPURIOUS: u32 = 1023;

// ---- GICD 寄存器偏移 ----
const GICD_CTLR: usize = 0x000;
/// 分发器类型寄存器：bits[4:0] = `ITLinesNumber`（寄存器组数为其值加一）。
const GICD_TYPER: usize = 0x004;
const GICD_ISENABLER0: usize = 0x100;
const GICD_ICENABLER0: usize = 0x180;
const GICD_ISPENDR0: usize = 0x200;
const GICD_ICPENDR0: usize = 0x280;
const GICD_ISACTIVER0: usize = 0x300;
const GICD_ICACTIVER0: usize = 0x380;
/// 每 IRQ 一字节。
const GICD_IPRIORITYR: usize = 0x400;
/// 每 IRQ 一字节（PPI/SGI 段只读、固定指向当前 CPU；**SPI 段可写且复位 0**）。
const GICD_ITARGETSR: usize = 0x800;
/// 2-bit 触发配置寄存器组基址（每 16 IRQ 一个寄存器：ICFGR0=SGI 0..15、
/// ICFGR1=PPI 16..31、ICFGR2=SPI 32..47…）。
const GICD_ICFGR: usize = 0xc00;
/// SGI 生成寄存器（S-3a）：**仅受理 32-bit 整字写**——QEMU 对子宽落
/// bad_reg 静默丢弃（宽度敏感铁律 A6 同族）。
const GICD_SGIR: usize = 0xf00;

// ---- GICC 寄存器偏移 ----
const GICC_CTLR: usize = 0x000;
const GICC_PMR: usize = 0x004;
const GICC_IAR: usize = 0x00c;
const GICC_EOIR: usize = 0x010;

// ---- GICv3 版本面 ----
/// GICv3 `GICD_CTLR.ARE_NS`（非安全亲和路由使能）。
const GICD_CTLR_ARE_NS: u32 = 1 << 4;
/// GICv3 `GICD_CTLR.EnableGrp1A`（Group 1 非安全聚合使能）。
const GICD_CTLR_ENABLE_G1A: u32 = 1 << 1;
/// GICv3 `GICD_CTLR.EnableGrp1`（Group 1 使能）。
const GICD_CTLR_ENABLE_G1: u32 = 1 << 0;
/// GICv3 `GICD_IGROUPR` 基址（每 32 条一个字）。
const GICD_IGROUPR: usize = 0x0080;
/// GICv3 `GICD_IROUTER` 基址（每 8 字节一条，64 位）。
const GICD_IROUTER: usize = 0x6000;
/// GICv3 redistributor `GICR_WAKER` 偏移（RD_base）。
const GICR_WAKER: usize = 0x0014;
/// GICv3 redistributor SGI/PPI 段偏移。
const GICR_SGI_OFFSET: usize = 0x10000;
/// GICv3 `GICR_IGROUPR0`（SGI/PPI 组寄存器，per-CPU）。
const GICR_IGROUPR0: usize = GICR_SGI_OFFSET + 0x0080;
/// GICv3 `GICR_ISENABLER0`（SGI/PPI 使能寄存器，per-CPU）。
const GICR_ISENABLER0: usize = GICR_SGI_OFFSET + 0x0100;
/// GICv3 `GICR_ICENABLER0`（SGI/PPI 禁能寄存器，per-CPU）。
const GICR_ICENABLER0: usize = GICR_SGI_OFFSET + 0x0180;
/// GICv3 `GICR_ISPENDR0`（SGI/PPI 挂起寄存器，per-CPU）。
const GICR_ISPENDR0: usize = GICR_SGI_OFFSET + 0x0200;
/// GICv3 `GICR_ICPENDR0`（SGI/PPI 清挂起寄存器，per-CPU）。
const GICR_ICPENDR0: usize = GICR_SGI_OFFSET + 0x0280;
/// GICv3 `GICR_ICACTIVER0`（SGI/PPI 去活寄存器，per-CPU）。
const GICR_ICACTIVER0: usize = GICR_SGI_OFFSET + 0x0380;
/// GICv3 `GICR_IPRIORITYR0`（SGI/PPI 优先级字节，per-CPU）。
const GICR_IPRIORITYR0: usize = GICR_SGI_OFFSET + 0x0400;
/// GICv3 `GICR_ICFGR1`（PPI 触发配置寄存器，per-CPU）。
const GICR_ICFGR1: usize = GICR_SGI_OFFSET + 0x0C04;
/// GICv3 `GICR_IGRPMODR0`（SGI/PPI 组修改寄存器，per-CPU）。
const GICR_IGRPMODR0: usize = GICR_SGI_OFFSET + 0x0D00;
/// GICv3 `GICR_WAKER.ProcessorSleep`（bit 1：1 = 睡眠）。
const GICR_WAKER_PROCESSOR_SLEEP: u32 = 1 << 1;
/// GIC 版本（2 / 3）——[`init`] 探测后单写点，运行期只读。
/// 检测到的 GIC 版本（2 或 3），[`init`] 写一次后只读；导出给 `smp.rs` 副核汇编
/// `secondary_entry` 直读，避免依赖 Apple HVF 上未置位的 `GICD_TYPER[25:24]` 启发式。
#[no_mangle]
pub static GIC_VERSION: AtomicU8 = AtomicU8::new(2);

/// IRQ27 优先级（0=最高）。PMR 取探测掩码（QEMU virt 八位全实现 = `0xFF` 全放行，
/// 故任意值通过）；取 0xa0 避开 secure 预留口径。写入寄存器前由 `set_priority`
/// 与探测掩码 [`PRIO_MASK`] 相与。
const PRIO_CNTV: u8 = 0xa0;

/// 优先级掩码——[`init`] 探测后写入：实现的最高若干位全 1（QEMU virt 读回
/// `0xFF`）。`GICC_PMR` 与各中断优先级字节按它对齐；未探测前取八位全放行。
static PRIO_MASK: AtomicU8 = AtomicU8::new(0xFF);
/// 分发器寄存器组数——[`init`] 探测后写入（未初始化为 0）。
static BANKS: AtomicU8 = AtomicU8::new(0);
/// 优先级实现位数——[`init`] 探测后写入（未探测按八位）。
static PRIO_BITS: AtomicU8 = AtomicU8::new(8);
/// 优先级探测的读回值——[`init`] 写入（未探测为 0）；ktest 样本对它重算位宽。
static PRIO_READBACK: AtomicU8 = AtomicU8::new(0);
/// [`ktest_inject`] 改写目标字节前的原值——[`ktest_uninject`] 复原用。
static KTEST_TARGET_SAVED: AtomicU8 = AtomicU8::new(0);
/// [`KTEST_TARGET_SAVED`] 是否有效（原值本身可为 0，故另立一位）。
static KTEST_TARGET_VALID: AtomicBool = AtomicBool::new(false);

/// 当前 GIC 版本是否为 GICv3（[`init`] 探测后真化）。
pub fn is_v3() -> bool {
    GIC_VERSION.load(Ordering::Relaxed) == 3
}

/// 探测 GIC 版本：按 ARM GIC 架构权威位 `GICD_PIDR2.ArchRev`（bits[7:4]）优先判定：
/// - 先读首 4KiB 内的 GICv2 `GICD_PIDR2`（`+0x0FE8`——GICv2 与 GICv3 均映射）：
///   若 ArchRev == 2 即确认为 GICv2，绝不触碰 4KiB 以外的 `+0xFFE8`（QEMU TCG GICv2
///   在 `+0xFFE8` 会触发同步外部中止 ISS=0x10）；
/// - 否则读 GICv3 `GICD_PIDR2`（`+0xFFE8`）：ArchRev 为 3 或 4 即为 GICv3（兼容 Apple HVF
///   内核态 vGICv3，不依赖可选的 `GICD_TYPER.{A3V,No1N}` 同时置位）；
/// - 兜底回落 `GICD_TYPER` bits[25:24] 启发式。
unsafe fn detect_version() -> u8 {
    const GICD_PIDR2_V2: usize = 0x0FE8;
    const GICD_PIDR2_V3: usize = 0xFFE8;
    // 非 QEMU 板已由 MADT 确认 v3；其 A3V/No1N 组合不必与 QEMU 相同。
    if crate::alt_board() {
        return 3;
    }
    let rev_v2 = (mmio::read(dist_base() + GICD_PIDR2_V2) >> 4) & 0xf;
    if rev_v2 == 2 {
        return 2;
    }
    let rev_v3 = (mmio::read(dist_base() + GICD_PIDR2_V3) >> 4) & 0xf;
    if rev_v3 == 3 || rev_v3 == 4 {
        return 3;
    }
    let typer = mmio::read(dist_base() + GICD_TYPER);
    if typer & (0b11 << 24) == (0b11 << 24) {
        3
    } else {
        2
    }
}

/// 当前核的 GICv3 redistributor 基址；另一板型走 EFI 单核入口。
fn redist_base(cpu: usize) -> usize {
    let base = if crate::high_mmio() {crate::HIGH_GICR} else if crate::alt_board() { crate::ALT_GICR_BASE } else { GICR_BASE };
    KERNEL_VA_BASE + base + routes::redist_slot(cpu) * GICR_STRIDE
}

/// 初始化 GIC（GICv2/GICv3 双路）：distributor + CPU interface，启用 IRQ27。
///
/// **主核（CPU0）boot 期一次、仅此一处**——S-1 起副核**绝不**调用本函数：
/// GICD 是全局单份，重跑的 `GICD_CTLR=0` 会清光 CPU0 已配的中断（结构性
/// 灾难）；副核 GICC 面由 secondary_entry asm 内联配置（S-1）、CNTV 使能
/// 面经 [`enable_cntv_this_core`]（S-2b）。唯一例外：ktest 样本 `gic_banks`
/// 在副核拉起前的屏蔽窗内重跑一次——此刻尚无 SPI 被使能、无他核在跑，重跑
/// 把样本注入的使能/挂起/活跃三位清掉，并原样重建 IRQ27 与两条 SGI 的配置。
///
/// # Safety
/// MMIO 写（Device 映射区）；EL1、启动早期、单核。
pub unsafe fn init() {
    let v = detect_version();
    GIC_VERSION.store(v, Ordering::Relaxed);
    if v == 3 {
        init_v3();
    } else {
        init_v2();
    }
}

/// GICv2 初始化（现行路径——Wave 2BL 起从 [`init`] 分流）。
unsafe fn init_v2() {
    // ---- distributor：先关，按组清状态，再探优先级位宽 ----
    let banks = dist_sanitize();
    BANKS.store(banks as u8, Ordering::Relaxed);
    let bits = probe_prio_bits(top_intid_of(banks));
    PRIO_BITS.store(bits as u8, Ordering::Relaxed);
    PRIO_MASK.store(prio_mask_of(bits), Ordering::Relaxed);

    // IRQ27 配置。
    set_priority(IRQ_CNTV, PRIO_CNTV);
    // PPI target 段只读（固定指向当前 CPU=CPU0）；写为 no-op 但无害。
    set_target(IRQ_CNTV, 0x01);
    // 触发：level（见模块注释）。
    set_config(IRQ_CNTV, 0b01);

    // 启用 IRQ27 + 开 distributor。
    mmio::write(dist_base() + GICD_ISENABLER0, 1 << IRQ_CNTV);
    // SGI_RESCHEDULE(1) 本核（CPU0）banked 使能（S-3a）：上方逐组 `ICENABLER<n>=!0`
    // 把 ID 0..31 全段禁了（含 SGI 0..15），收端必须逐核补——CPU0 此处、
    // 副核 secondary_main 起手（[`enable_sgi_this_core`]，banked 纪律同款）。
    // 单核相零漂移：只使能无发送者，面结构性不触发。
    mmio::write(dist_base() + GICD_ISENABLER0, 1 << SGI_RESCHEDULE);
    // S-4 4-1：SGI_TLB_SHOOTDOWN(2) 本核（CPU0）banked 使能——收端必须逐核
    // 补（副核 secondary_main 起手同款）；单核相零漂移同上：只使能无发送者，
    // 面结构性不触发（发送计数 tlbshoot::TX 单核恒 0 = 等价镜实证项）。
    mmio::write(dist_base() + GICD_ISENABLER0, 1 << SGI_TLB_SHOOTDOWN);
    mmio::write(dist_base() + GICD_CTLR, 1);

    // ---- CPU interface：全优先级放行 + 开 ----
    mmio::write(GICC + GICC_PMR, prio_mask() as u32);
    mmio::write(GICC + GICC_CTLR, 1);
}

/// GICv3 初始化（Wave 2BL 起接入 QEMU `virt` `gic-version=3`）。
unsafe fn init_v3() {
    // ① 分发器清态 + 组数/优先级位宽探测（GICv3 的 GICD_TYPER.ITLinesNumber
    //    与 GICv2 同位；位宽走 `ICC_CTLR_EL1.PRIbits`——系统寄存器是 v3 的
    //    权威源，Linux 同律；`PRIO_READBACK` 存合成值 = 位宽掩码，ktest 样本
    //    对它重算位宽仍闭环）。
    let banks = dist_sanitize();
    BANKS.store(banks as u8, Ordering::Relaxed);
    icc_sre_enable(); // EFI / HVF 不保证 ICC_SRE_EL1.SRE 已开；先于 icc_pri_bits 的首次 ICC 访问。
    let bits = icc_pri_bits();
    let mask = prio_mask_of(bits);
    PRIO_BITS.store(bits as u8, Ordering::Relaxed);
    PRIO_MASK.store(mask, Ordering::Relaxed);
    PRIO_READBACK.store(mask, Ordering::Relaxed);

    // ② SPI 段全量置 Group 1（非安全）——GICv3 的 IGROUPR 是 32 位一组。
    for n in 1..banks {
        mmio::write(dist_base() + GICD_IGROUPR + 4 * n, !0);
    }

    // ③ CPU0 redistributor + CPU interface 系统寄存器。
    gicv3_init_this_core();

    // ④ 开 distributor：ARE_NS + EnableGrp1A + EnableGrp1（Linux 同款序）。
    mmio::write(
        dist_base() + GICD_CTLR,
        GICD_CTLR_ARE_NS | GICD_CTLR_ENABLE_G1A | GICD_CTLR_ENABLE_G1,
    );

    // ⑤ CPU0 的 PPI27 / SGI1 / SGI2 补使能——`enable_cntv_this_core` 只在
    //    secondary_main 起手被副核调用，CPU0 若漏此步即无 tick（G1.5 超时根因）。
    let rbase = redist_base(0);
    mmio::write_u8(rbase + GICR_IPRIORITYR0 + IRQ_CNTV, PRIO_CNTV & prio_mask());
    let cfg_off = rbase + GICR_ICFGR1;
    let cfg_shift = 2 * (IRQ_CNTV % 16);
    let mut cfg = mmio::read(cfg_off);
    cfg &= !(0b11u32 << cfg_shift);
    cfg |= 0b01u32 << cfg_shift; // level
    mmio::write(cfg_off, cfg);
    mmio::write(rbase + GICR_ICPENDR0, 1 << IRQ_CNTV);
    mmio::write(rbase + GICR_ISENABLER0, 1 << IRQ_CNTV);
    mmio::write(rbase + GICR_ICPENDR0, 1 << SGI_RESCHEDULE);
    mmio::write(rbase + GICR_ISENABLER0, 1 << SGI_RESCHEDULE);
    mmio::write(rbase + GICR_ICPENDR0, 1 << SGI_TLB_SHOOTDOWN);
    mmio::write(rbase + GICR_ISENABLER0, 1 << SGI_TLB_SHOOTDOWN);
}

/// GICv3 当前核初始化：redistributor + CPU interface 系统寄存器。
/// CPU0 由 [`init_v3`] 调；副核由 `secondary_main` 的
// ── K3 刀 3-3 真机前置④：GICv3 redistributor 睡眠握手 ─────────────────────────────
// power down 前：`GICR_WAKER.ProcessorSleep = 1`，轮询 `ChildrenAsleep = 1`（redistributor 已把本核
// 的唤醒边沿/挂起状态收口，此后除 WAKER 外的 GICR 访问被忽略）；唤醒后：清 ProcessorSleep，轮询
// ChildrenAsleep = 0 再碰别的 GICR。GICv2（无 redistributor）恒 true。轮询有上限——握不成返 false，
// 调用方按"没握成"处理（不进 power down）。QEMU 的 GICv3 模型实现 WAKER 语义（ktest 钉）。

/// `GICR_WAKER.ChildrenAsleep`（bit 2）。
const GICR_WAKER_CHILDREN_ASLEEP: u32 = 1 << 2;
/// WAKER 轮询上限（MMIO 读次数；真机微秒级、TCG 下也只是慢一点）。
const GICR_WAKER_POLL_MAX: u32 = 1_000_000;

/// 是否 GICv3（有 redistributor）。
pub fn is_v3_pm() -> bool {
    is_v3()
}

/// 本核 redistributor SGI 帧基址（ktest 搅乱/读回 banked 寄存器用；GICv2 返 0）。
pub fn redist_sgi_base_for_ktest() -> usize {
    if !is_v3() {
        return 0;
    }
    redist_base(crate::smp::cpu_id()) + GICR_SGI_OFFSET
}

/// ktest 搅乱口：写本核 redistributor SGI 帧内相对偏移 `off`（GICv2 无动作）。
pub fn redist_sgi_write_for_ktest(off: usize, v: u32) {
    if !is_v3() {
        return;
    }
    // SAFETY: 本核 banked 寄存器，IRQ 屏蔽、单写者。
    unsafe { mmio::write(redist_base(crate::smp::cpu_id()) + GICR_SGI_OFFSET + off, v) }
}

/// 本核 GICR_WAKER 原值（ktest 钉握手前后；GICv2 返 0）。
pub fn waker_for_ktest() -> u32 {
    if !is_v3_pm() {
        return 0;
    }
    // SAFETY: 只读 MMIO；GIC 已初始化（ktest 期副核未起、本核 redistributor 在位）。
    unsafe { mmio::read(redist_base(crate::smp::cpu_id()) + GICR_WAKER) }
}

/// 睡眠握手进入：ProcessorSleep=1 → 等 ChildrenAsleep=1。返 false = 超时/非 v3 之外的情形未握成。
pub fn cpu_pm_enter() -> bool {
    if !is_v3_pm() {
        return true;
    }
    let rbase = redist_base(crate::smp::cpu_id());
    // SAFETY: 本核 redistributor 帧 single-writer（调用方 IRQ 屏蔽、本核上下文）。
    unsafe {
        let waker = mmio::read(rbase + GICR_WAKER);
        mmio::write(rbase + GICR_WAKER, waker | GICR_WAKER_PROCESSOR_SLEEP);
        let mut n = 0;
        while mmio::read(rbase + GICR_WAKER) & GICR_WAKER_CHILDREN_ASLEEP == 0 {
            n += 1;
            if n >= GICR_WAKER_POLL_MAX {
                return false;
            }
        }
    }
    true
}

/// 睡眠握手退出：清 ProcessorSleep → 等 ChildrenAsleep=0。
pub fn cpu_pm_exit() -> bool {
    if !is_v3_pm() {
        return true;
    }
    let rbase = redist_base(crate::smp::cpu_id());
    // SAFETY: 同上。
    unsafe {
        let waker = mmio::read(rbase + GICR_WAKER);
        mmio::write(rbase + GICR_WAKER, waker & !GICR_WAKER_PROCESSOR_SLEEP);
        let mut n = 0;
        while mmio::read(rbase + GICR_WAKER) & GICR_WAKER_CHILDREN_ASLEEP != 0 {
            n += 1;
            if n >= GICR_WAKER_POLL_MAX {
                return false;
            }
        }
    }
    true
}

/// `GICR_ICFGR0`（SGI 触发配置，per-CPU）。
const GICR_ICFGR0: usize = GICR_SGI_OFFSET + 0x0C00;
/// `GICR_IACTIVER0`（SGI/PPI 活跃状态读面，per-CPU）。
const GICR_IACTIVER0: usize = GICR_SGI_OFFSET + 0x0300;

/// per-CPU GICR 状态（刀 3-3 前置④的第二半边）：power down 前存、唤醒握手后恢复——redistributor
/// 的 banked 寄存器在 core power down 后是否保持取决于实现（Linux `gic_cpu_save/restore` 同集：
/// IGROUPR0 / ISENABLER0 / ISPENDR0 / IACTIVER0 / IPRIORITYR0..7 / ICFGR0..1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GicCpuState {
    pub igroupr0: u32,
    pub isenabler0: u32,
    pub ispendr0: u32,
    pub iactiver0: u32,
    pub ipriorityr: [u32; 8],
    pub icfgr: [u32; 2],
    /// CPU 接口系统寄存器（power down 后复位——PMR/BPR0/CTLR/IGRPEN1 要装回，否则唤醒后中断投递
    /// 的门槛/使能全是复位值；Linux `gic_cpu_pm_notifier` 同集）。GICv2 没有 ICC_*，由 `is_v3` 门住。
    pub icc_pmr: u64,
    pub icc_bpr0: u64,
    pub icc_ctlr: u64,
    pub icc_igrpen1: u64,
}

fn read_icc(reg: &str) -> u64 {
    let v: u64;
    // SAFETY: 只读 ICC 系统寄存器（GICv3 机型、EL1）。
    unsafe {
        match reg {
            "pmr" => core::arch::asm!("mrs {}, ICC_PMR_EL1", out(reg) v, options(nostack, preserves_flags)),
            "bpr0" => core::arch::asm!("mrs {}, ICC_BPR0_EL1", out(reg) v, options(nostack, preserves_flags)),
            "ctlr" => core::arch::asm!("mrs {}, ICC_CTLR_EL1", out(reg) v, options(nostack, preserves_flags)),
            _ => core::arch::asm!("mrs {}, ICC_IGRPEN1_EL1", out(reg) v, options(nostack, preserves_flags)),
        }
    }
    v
}

fn write_icc(reg: &str, v: u64) {
    // SAFETY: 只写 ICC 系统寄存器（GICv3 机型、EL1）；值为本核保存的原值。
    unsafe {
        match reg {
            "pmr" => core::arch::asm!("msr ICC_PMR_EL1, {0}", in(reg) v, options(nostack, preserves_flags)),
            "bpr0" => core::arch::asm!("msr ICC_BPR0_EL1, {0}", in(reg) v, options(nostack, preserves_flags)),
            "ctlr" => core::arch::asm!("msr ICC_CTLR_EL1, {0}", in(reg) v, options(nostack, preserves_flags)),
            _ => core::arch::asm!("msr ICC_IGRPEN1_EL1, {0}", in(reg) v, options(nostack, preserves_flags)),
        }
    }
}

/// 存本核 GICR 状态（GICv2 无 redistributor → None）。须在 [`cpu_pm_enter`] **之前**（睡眠后 GICR
/// 除 WAKER 外被忽略）。
pub fn cpu_pm_save() -> Option<GicCpuState> {
    if !is_v3() {
        return None;
    }
    let r = redist_base(crate::smp::cpu_id());
    // SAFETY: 本核 redistributor 帧，IRQ 屏蔽、本核上下文，只读。
    unsafe {
        let mut ipriorityr = [0u32; 8];
        for (i, slot) in ipriorityr.iter_mut().enumerate() {
            *slot = mmio::read(r + GICR_IPRIORITYR0 + i * 4);
        }
        Some(GicCpuState {
            igroupr0: mmio::read(r + GICR_IGROUPR0),
            isenabler0: mmio::read(r + GICR_ISENABLER0),
            ispendr0: mmio::read(r + GICR_ISPENDR0),
            iactiver0: mmio::read(r + GICR_IACTIVER0),
            ipriorityr,
            icfgr: [mmio::read(r + GICR_ICFGR0), mmio::read(r + GICR_ICFGR1)],
            icc_pmr: read_icc("pmr"),
            icc_bpr0: read_icc("bpr0"),
            icc_ctlr: read_icc("ctlr"),
            icc_igrpen1: read_icc("igrpen1"),
        })
    }
}

/// 恢复本核 GICR 状态（须在 [`cpu_pm_exit`] **之后**）。序同 Linux `gic_cpu_restore`：组 → 优先级 →
/// 触发 → 全清后按写 1 置位寄存器回填使能/挂起/活跃。GICv2 无动作。
pub fn cpu_pm_restore(st: &GicCpuState) {
    if !is_v3() {
        return;
    }
    let r = redist_base(crate::smp::cpu_id());
    // SAFETY: 同上，写本核 banked 寄存器。
    unsafe {
        mmio::write(r + GICR_IGROUPR0, st.igroupr0);
        for (i, &v) in st.ipriorityr.iter().enumerate() {
            mmio::write(r + GICR_IPRIORITYR0 + i * 4, v);
        }
        mmio::write(r + GICR_ICFGR0, st.icfgr[0]);
        mmio::write(r + GICR_ICFGR1, st.icfgr[1]);
        mmio::write(r + GICR_ICENABLER0, !0);
        mmio::write(r + GICR_ISENABLER0, st.isenabler0);
        mmio::write(r + GICR_ICPENDR0, !0);
        mmio::write(r + GICR_ISPENDR0, st.ispendr0);
        mmio::write(r + GICR_ICACTIVER0, !0);
        mmio::write(r + GICR_IACTIVER0, st.iactiver0);   // 写 1 置活跃（ICACTIVER 是写 1 去活）
    }
    // CPU 接口：先装回门槛/分组使能，最后 CTLR（使能位）。
    write_icc("pmr", st.icc_pmr);
    write_icc("bpr0", st.icc_bpr0);
    write_icc("igrpen1", st.icc_igrpen1);
    write_icc("ctlr", st.icc_ctlr);
}

/// ktest 搅乱口：写 ICC_PMR_EL1（GICv2 无动作）。
pub fn icc_pmr_write_for_ktest(v: u64) {
    if is_v3() {
        write_icc("pmr", v);
    }
}

/// ktest 读面：ICC_PMR_EL1（GICv2 返 0）。
pub fn icc_pmr_for_ktest() -> u64 {
    if is_v3() { read_icc("pmr") } else { 0 }
}

/// [`enable_cntv_this_core`]/[`enable_sgi_this_core`] 首调触发（幂等）。
unsafe fn gicv3_init_this_core() {
    let cpu = crate::smp::cpu_id();
    let rbase = redist_base(cpu);

    // ① 唤醒 redistributor：清 ProcessorSleep（bit1）。
    let waker = mmio::read(rbase + GICR_WAKER);
    mmio::write(rbase + GICR_WAKER, waker & !GICR_WAKER_PROCESSOR_SLEEP);

    // ② SGI/PPI 段清态（per-CPU banked）。
    mmio::write(rbase + GICR_ICENABLER0, !0);
    mmio::write(rbase + GICR_ICPENDR0, !0);
    mmio::write(rbase + GICR_ICACTIVER0, !0);

    // ③ SGI/PPI 全量置 Group 1（非安全）——GICv3 的 IGROUPR0 是 per-CPU 的。
    mmio::write(rbase + GICR_IGROUPR0, !0);
    // Group modifiers belong to the security extensions, absent on the high-MMIO layout.
    if !crate::high_mmio() { mmio::write(rbase + GICR_IGRPMODR0, 0); }

    // ④ CPU interface 系统寄存器：先开 SRE（系统寄存器使能），再配 PMR/BPR/IGRPEN1。
    icc_sre_enable();
    icc_pmr_write(prio_mask() as u64);
    icc_bpr1_write(0);
    icc_igrpen1_write(1);
}

/// 读 `ICC_SRE_EL1`。
#[inline]
unsafe fn icc_sre_read() -> u64 {
    let v: u64;
    core::arch::asm!("mrs {}, icc_sre_el1", out(reg) v, options(nostack, preserves_flags));
    v
}

/// 读 `ICC_CTLR_EL1`（GICv3 权威优先级位宽源）。
#[inline]
unsafe fn icc_ctlr_read() -> u64 {
    let v: u64;
    core::arch::asm!("mrs {}, icc_ctlr_el1", out(reg) v, options(nostack, preserves_flags));
    v
}

/// 从 `ICC_CTLR_EL1.PRIbits` 取实现位数（字段值 0..7 → 位数 1..8）。
fn icc_pri_bits() -> u32 {
    // SAFETY: 只读系统寄存器，无副作用。
    let v = unsafe { icc_ctlr_read() } as u32;
    ((v >> 8) & 0x7) as u32 + 1
}

/// 写 `ICC_SRE_EL1`。
#[inline]
unsafe fn icc_sre_write(v: u64) {
    core::arch::asm!("msr icc_sre_el1, {}", in(reg) v, options(nostack, preserves_flags));
}

/// 使能 `ICC_SRE_EL1.SRE`（系统寄存器访问使能）。
#[inline]
unsafe fn icc_sre_enable() {
    let v = icc_sre_read() | 1;
    icc_sre_write(v);
    core::arch::asm!("isb", options(nostack, preserves_flags));
}

/// 写 `ICC_PMR_EL1`。
#[inline]
unsafe fn icc_pmr_write(v: u64) {
    core::arch::asm!("msr icc_pmr_el1, {}", in(reg) v, options(nostack, preserves_flags));
}

/// 读 `ICC_PMR_EL1`。
#[inline]
unsafe fn icc_pmr_read() -> u64 {
    let v: u64;
    core::arch::asm!("mrs {}, icc_pmr_el1", out(reg) v, options(nostack, preserves_flags));
    v
}

/// 写 `ICC_BPR1_EL1`。
#[inline]
unsafe fn icc_bpr1_write(v: u64) {
    core::arch::asm!("msr icc_bpr1_el1, {}", in(reg) v, options(nostack, preserves_flags));
}

/// 写 `ICC_IGRPEN1_EL1`。
#[inline]
unsafe fn icc_igrpen1_write(v: u64) {
    core::arch::asm!("msr icc_igrpen1_el1, {}", in(reg) v, options(nostack, preserves_flags));
}

/// 读 `ICC_IGRPEN1_EL1`。
#[inline]
unsafe fn icc_igrpen1_read() -> u64 {
    let v: u64;
    core::arch::asm!("mrs {}, icc_igrpen1_el1", out(reg) v, options(nostack, preserves_flags));
    v
}

/// 读 `ICC_IAR1_EL1`。
#[inline]
unsafe fn icc_iar1_read() -> u64 {
    let v: u64;
    core::arch::asm!("mrs {}, icc_iar1_el1", out(reg) v, options(nostack, preserves_flags));
    v
}

/// 写 `ICC_EOIR1_EL1`。
#[inline]
unsafe fn icc_eoir1_write(v: u64) {
    core::arch::asm!("msr icc_eoir1_el1, {}", in(reg) v, options(nostack, preserves_flags));
}

/// 写 `ICC_SGI1R_EL1`。
#[inline]
unsafe fn icc_sgi1r_write(v: u64) {
    core::arch::asm!("msr icc_sgi1r_el1, {}", in(reg) v, options(nostack, preserves_flags));
}

/// 分发器清态（hal 总体设计分发器初始化契约）：关分发器，读 `GICD_TYPER`
/// 取 `ITLinesNumber`、组数为其值加一，对每一组写 `GICD_ICENABLER<n>`、
/// `GICD_ICPENDR<n>`、`GICD_ICACTIVER<n>` 全 `1`——禁能、清挂起、去激活覆盖
/// ID 0..31 与全部 SPI 组。返回组数。
///
/// # Safety
/// MMIO 写（Device 映射区）；仅 [`init`] 调用——EL1、单核、DAIF 屏蔽窗。
unsafe fn dist_sanitize() -> usize {
    mmio::write(dist_base() + GICD_CTLR, 0);
    let banks = banks_of(mmio::read(dist_base() + GICD_TYPER) & 0x1F);
    // On GICv3 the private bank is managed through GICR, not GICD.
    for n in usize::from(is_v3())..banks {
        let off = 4 * n;
        mmio::write(dist_base() + GICD_ICENABLER0 + off, !0); // 禁用该组 32 条
        mmio::write(dist_base() + GICD_ICPENDR0 + off, !0); // 清 pending
        mmio::write(dist_base() + GICD_ICACTIVER0 + off, !0); // 去活
    }
    banks
}

/// 优先级位宽探测（GICv2 契约）：向未使用 SPI `unused_intid` 的优先级字节先存
/// 原值、写 `0xFF`、读回、写回原值；读回值交 [`prio_bits_of`]（置位的前导位数
/// 即实现位数）。读回值另存 [`PRIO_READBACK`]（ktest 样本对它重算）。
/// GICv3 不走本函数——位宽来自 `ICC_CTLR_EL1.PRIbits`，[`PRIO_READBACK`] 存
/// 合成值 = 位宽掩码（同一 ktest 重算闭环）。
///
/// # Safety
/// MMIO 读写（Device 映射区）；仅 [`init`] 调用——`unused_intid` 须是无设备的
/// SPI（最高一组的末位）。
unsafe fn probe_prio_bits(unused_intid: usize) -> u32 {
    let addr = dist_base() + GICD_IPRIORITYR + unused_intid;
    let saved = mmio::read_u8(addr);
    mmio::write_u8(addr, 0xFF);
    let readback = mmio::read_u8(addr);
    mmio::write_u8(addr, saved);
    PRIO_READBACK.store(readback, Ordering::Relaxed);
    prio_bits_of(readback)
}

/// 读回 IRQ27 配置自检（Step 7 信号）。`PMR` 与优先级的比较值随探测掩码走。
pub fn verify() -> bool {
    if is_v3() {
        // SAFETY: 只读 MMIO/系统寄存器，无副作用。
        unsafe {
            let dist =
                mmio::read(dist_base() + GICD_CTLR) & (GICD_CTLR_ARE_NS | GICD_CTLR_ENABLE_G1A | GICD_CTLR_ENABLE_G1) != 0;
            let rbase = redist_base(crate::smp::cpu_id());
            let waker = mmio::read(rbase + GICR_WAKER);
            let redist_ok = waker & GICR_WAKER_PROCESSOR_SLEEP == 0;
            let cpuif_ok = icc_igrpen1_read() & 1 != 0;
            dist && redist_ok && cpuif_ok
        }
    } else {
        // SAFETY: 只读 MMIO，无副作用。
        unsafe {
            let en = mmio::read(dist_base() + GICD_ISENABLER0) & (1 << IRQ_CNTV) != 0;
            let dist = mmio::read(dist_base() + GICD_CTLR) & 1 != 0;
            let cpuif = mmio::read(GICC + GICC_CTLR) & 1 != 0;
            let pmr = mmio::read(GICC + GICC_PMR);
            let prio = mmio::read_u8(dist_base() + GICD_IPRIORITYR + IRQ_CNTV);
            let mask = prio_mask();
            en && dist && cpuif && pmr == mask as u32 && prio == (PRIO_CNTV & mask)
        }
    }
}

// ---- 探测结果读口（ktest 样本与诊断面用；[`init`] 之前读到的是上列静态量的初值）----

/// 分发器寄存器组数（[`init`] 探测写入；未初始化为 0）。
pub fn banks() -> usize {
    BANKS.load(Ordering::Relaxed) as usize
}

/// 优先级实现位数（[`init`] 探测写入；未探测按八位）。
pub fn prio_bits() -> u32 {
    PRIO_BITS.load(Ordering::Relaxed) as u32
}

/// 优先级掩码（[`init`] 探测写入；未探测取八位全放行）。
pub fn prio_mask() -> u8 {
    PRIO_MASK.load(Ordering::Relaxed)
}

/// 优先级探测的读回值（[`init`] 写入；未探测为 0）——ktest 样本对它重算位宽。
pub fn prio_readback() -> u8 {
    PRIO_READBACK.load(Ordering::Relaxed)
}

/// 读回本核优先级阈值（GICv2 = `GICC_PMR`；GICv3 = `ICC_PMR_EL1`）。
pub fn pmr() -> u32 {
    if is_v3() {
        // SAFETY: 只读系统寄存器，无副作用。
        unsafe { icc_pmr_read() as u32 }
    } else {
        // SAFETY: 只读 MMIO（GICC_PMR），无副作用。
        unsafe { mmio::read(GICC + GICC_PMR) }
    }
}

/// 读 IAR 应答并取 IRQ ID（1023=无/spurious；GICv2 = `GICC_IAR`、GICv3 = `ICC_IAR1_EL1`）。
#[allow(dead_code)]
pub fn acknowledge() -> u32 {
    if is_v3() {
        // SAFETY: 只读系统寄存器，无副作用。
        unsafe { icc_iar1_read() as u32 & 0x3ff }
    } else {
        // SAFETY: 只读 MMIO，无副作用。
        unsafe { mmio::read(GICC + GICC_IAR) & 0x3ff }
    }
}

/// 写 EOIR 结束（必须传 [`acknowledge`] 读到的同一 ID；GICv2 = `GICC_EOIR`、GICv3 = `ICC_EOIR1_EL1`）。
#[allow(dead_code)]
pub fn end(irq_id: u32) {
    if is_v3() {
        // SAFETY: 只写系统寄存器，无副作用。
        unsafe { icc_eoir1_write((irq_id & 0x3ff) as u64) };
    } else {
        // SAFETY: 只写 MMIO，无副作用。
        unsafe { mmio::write(GICC + GICC_EOIR, irq_id & 0x3ff) };
    }
}

// ---- 单 IRQ 配置原语 ----

/// 写一个中断的优先级字节——与探测掩码 [`prio_mask`] 相与（未实现低位归零）。
unsafe fn set_priority(irq: usize, prio: u8) {
    mmio::write_u8(dist_base() + GICD_IPRIORITYR + irq, prio & prio_mask());
}

unsafe fn set_target(irq: usize, target: u8) {
    mmio::write_u8(dist_base() + GICD_ITARGETSR + irq, routes::v2_targets(target));
}

/// `cfg`：0b01=level、0b10=edge（见模块注释，定时器/PL011 均电平）。ICFGR 组
/// 寻址按 `irq/16` 泛化（P5 A-1 前硬编码 PPI 段；SPI 33 → 33/16=2 落 ICFGR2、
/// 33%16=1 即 **bits[3:2]**（bits[1:0] 是 IRQ 32 的）。irq=27 时 idx=1/shift=22，
/// 与旧硬编码恒等）。
unsafe fn set_config(irq: usize, cfg: u32) {
    let shift = 2 * (irq % 16);
    let off = dist_base() + GICD_ICFGR + 4 * (irq / 16);
    let mut v = mmio::read(off);
    v &= !(0b11u32 << shift);
    v |= (cfg & 0b11) << shift;
    mmio::write(off, v);
}

/// 使能一个 SPI（≥32；P5 A-1：PL011 RX=33，GICv2 第二个 IRQ 源）。
/// distributor/CPU interface 已由 [`init`] 开启，本函数只配该线：优先级 /
/// target / 触发 + **清历史 pending**（GIC 对 disable 的线照样锁存 pending——
/// boot 前 UART 线若有粘滞先擦掉，防使能即吃旧中断）+ ISENABLER。
///
/// **SPI 段 ITARGETSR 可写且复位 0（= 不投任何核）**——与 PPI 段只读不同，
/// target 必须真写：漏写 = 中断永远不上 CPU 且无任何报错（静默丢）。
///
/// # Safety
/// MMIO 写；boot 单线程、DAIF 屏蔽窗内调用（使能后首中断须 handler 已就绪）。
pub unsafe fn enable_spi(irq: usize, prio: u8, target: u8, cfg: u32) {
    if is_v3() {
        // SPI 路由按首个置位逻辑核查询完整 Aff3:Aff2:Aff1:Aff0。
        if target == 0 { return; }
        let Some(target_cpu) = target_mpidr(target.trailing_zeros() as usize) else { return };
        let group_off = dist_base() + GICD_IGROUPR + 4 * (irq / 32);
        let mut group = mmio::read(group_off);
        group |= 1u32 << (irq % 32);
        mmio::write(group_off, group);
        mmio::write_u64(dist_base() + GICD_IROUTER + 8 * irq, target_cpu);
        mmio::write_u8(dist_base() + GICD_IPRIORITYR + irq, prio & prio_mask());
        set_config(irq, cfg);
        mmio::write(dist_base() + GICD_ICPENDR0 + 4 * (irq / 32), 1 << (irq % 32));
        mmio::write(dist_base() + GICD_ISENABLER0 + 4 * (irq / 32), 1 << (irq % 32));
    } else {
        set_priority(irq, prio);
        set_target(irq, target);
        set_config(irq, cfg);
        mmio::write(dist_base() + GICD_ICPENDR0 + 4 * (irq / 32), 1 << (irq % 32));
        mmio::write(dist_base() + GICD_ISENABLER0 + 4 * (irq / 32), 1 << (irq % 32));
    }
}

/// 副核使能本核 CNTV（PPI27，S-2b）：INTID<32 的 ISENABLER0/IPRIORITYR 是
/// **per-CPU banked**——写 GICD 偏移落的是**调用核自己的 bank**，与 CPU0
/// init 配置互不可见、互不干扰；ICFGR 不 banked（CPU0 已配 level，免配）；
/// GICD_CTLR/SPI 面一概不碰（S-1 纪律：副核绝不动全局面）。GICC CTLR 已由
/// secondary_entry asm 配好（S-1 §3.2 ⑥）；PMR 由本函数按探测掩码覆盖（asm 的
/// 字面量 `0xff` 是开 MMU 前的先行值——asm 取不到高半静态量）。本核 CVAL 由
/// secondary_main 循环的 arm_slice 武装。
///
/// # Safety
/// MMIO 写；副核 DAIF 屏蔽窗内调用（secondary_main 起手，使能后首中断须
/// 探测环已就位）。
pub unsafe fn enable_cntv_this_core() {
    routes::note_local_interface();
    if is_v3() {
        // GICv3：redistributor + CPU interface 系统寄存器（幂等）。
        gicv3_init_this_core();
        let rbase = redist_base(crate::smp::cpu_id());
        // PPI27（GIC INTID 27）优先级 + 触发 + 清历史 pending + 使能。
        mmio::write_u8(rbase + GICR_IPRIORITYR0 + IRQ_CNTV, PRIO_CNTV & prio_mask());
        let cfg_off = rbase + GICR_ICFGR1;
        let cfg_shift = 2 * (IRQ_CNTV % 16);
        let mut cfg = mmio::read(cfg_off);
        cfg &= !(0b11u32 << cfg_shift);
        cfg |= 0b01u32 << cfg_shift; // level（同 v2 模块注）
        mmio::write(cfg_off, cfg);
        mmio::write(rbase + GICR_ICPENDR0, 1 << IRQ_CNTV);
        mmio::write(rbase + GICR_ISENABLER0, 1 << IRQ_CNTV);
    } else {
        mmio::write(GICC + GICC_PMR, prio_mask() as u32);
        set_priority(IRQ_CNTV, PRIO_CNTV);
        mmio::write(dist_base() + GICD_ICPENDR0, 1 << IRQ_CNTV); // 擦历史 pending
        mmio::write(dist_base() + GICD_ISENABLER0, 1 << IRQ_CNTV);
    }
}

// ---- ktest 注入与读回面（内核补全计划：GIC 按 bank 初始化的验收样本）----

/// ktest 注入面：向 `irq` 写使能、挂起、活跃三位（样本自证「初始化前注入、
/// 初始化后读回为零」）。SPI 的软件挂起只落在该线 `GICD_ITARGETSR` 的目标核位图
/// 上——复位态单核机为 1、多核机为 0（多核机上不钉目标则挂起位写不进），故先把
/// 目标字节钉到 CPU0；原目标字节存 [`KTEST_TARGET_SAVED`]，[`ktest_uninject`]
/// 复原。
///
/// # Safety
/// MMIO 写（Device 映射区）；仅 ktest 于 DAIF 屏蔽窗内对未使用的 SPI 调用。
pub unsafe fn ktest_inject(irq: usize) {
    KTEST_TARGET_SAVED.store(mmio::read_u8(dist_base() + GICD_ITARGETSR + irq), Ordering::Relaxed);
    KTEST_TARGET_VALID.store(true, Ordering::Relaxed);
    mmio::write_u8(dist_base() + GICD_ITARGETSR + irq, 0x01);
    let bit = 1u32 << (irq % 32);
    mmio::write(dist_base() + GICD_ISENABLER0 + 4 * (irq / 32), bit);
    mmio::write(dist_base() + GICD_ISPENDR0 + 4 * (irq / 32), bit);
    mmio::write(dist_base() + GICD_ISACTIVER0 + 4 * (irq / 32), bit);
}

/// ktest 注入复原：把 [`ktest_inject`] 改写的目标字节写回原值。
///
/// # Safety
/// 同 [`ktest_inject`]。
pub unsafe fn ktest_uninject(irq: usize) {
    if KTEST_TARGET_VALID.load(Ordering::Relaxed) {
        mmio::write_u8(dist_base() + GICD_ITARGETSR + irq, KTEST_TARGET_SAVED.load(Ordering::Relaxed));
        KTEST_TARGET_VALID.store(false, Ordering::Relaxed);
    }
}

/// ktest 读回面：`irq` 的三位——bit0 使能、bit1 挂起、bit2 活跃（SPI 位在全核
/// 位图上判）。
pub fn ktest_state(irq: usize) -> u8 {
    // SAFETY: 只读 MMIO（GICD 使能/挂起/活跃寄存器组），无副作用。
    unsafe {
        let bit = 1u32 << (irq % 32);
        let off = 4 * (irq / 32);
        let en = mmio::read(dist_base() + GICD_ISENABLER0 + off) & bit;
        let pend = mmio::read(dist_base() + GICD_ISPENDR0 + off) & bit;
        let act = mmio::read(dist_base() + GICD_ISACTIVER0 + off) & bit;
        ((en != 0) as u8) | (((pend != 0) as u8) << 1) | (((act != 0) as u8) << 2)
    }
}

// ---- S-3a：SGI IPI 面（`docs/SMP-S3实施设计草案-v1.0.md` §2）----

/// SGI 目标形态（GICD_SGIR TargetListFilter[25:24] 直映）。
pub enum SgiTarget {
    /// 0b00：按核位图（affinity 0 簇内每核 1 bit，bit0=CPU0）。
    /// Wave 2BG 起升 16 位；Wave 2CE 起再升 32 位——调度侧 `PERCPU_SLOTS=32`
    /// 的核号位图可整装传入；GICv2 `GICD_SGIR.CPUTargetList` 只有低 8 位
    /// （[23:16]），高 24 位在发送时被硬件截断（v2 机型核数上限 8，结构性
    /// 不越界；GICv3 路按 16 核/簇拆多发，覆盖 32 位全域）。
    List(u32),
    /// 0b01：除发送核外全体。
    Others,
    /// 0b10：仅发送核自身。
    Self_,
}

/// 发 SGI（32-bit 整字写，见 [`GICD_SGIR`] 宽度注）。字段**实证钉板 =
/// QEMU `hw/intc/arm_gic.c` `gic_dist_writel`（2026-11-01 源码核对）**：
/// SGIINTID=`value & 0xF`、CPUTargetList=bits[23:16]、TargetListFilter=
/// bits[25:24]——不照规范想象写死（S-0 实证纪律）。收端 pending 在其
/// bank 锁存、**使能前不投递**——先发后使能不丢（S-3a probe 实证面）。
///
/// # Safety
/// MMIO 写；任意上下文可调（无锁、零分配、零打印——IRQ 上下文纪律合规；
/// 不动 distributor 全局面，仅本寄存器写即投递）。
pub unsafe fn send_sgi(id: u8, target: SgiTarget) {
    if is_v3() {
        let online = crate::smp::online_cpu_mask();
        let list = online & match target {
            SgiTarget::List(m) => m,
            SgiTarget::Others => !(1u32 << crate::smp::cpu_id()),
            SgiTarget::Self_ => 1u32 << crate::smp::cpu_id(),
        };
        routes::send_v3(id, list);
        return;
    }

    let (filter, list) = match target {
        // GICv2 列表仅 [23:16]；逻辑核 8/9 直接左移会污染 TargetListFilter。
        SgiTarget::List(m) => {
            let valid = m & crate::smp::online_cpu_mask() & 0xff;
            if valid == 0 { return; }
            (0u32, u32::from(routes::v2_targets(valid as u8)) << 16)
        }
        SgiTarget::Others => (1u32 << 24, 0),
        SgiTarget::Self_ => (2u32 << 24, 0),
    };
    // Lock Model #62 Wave 2F 修复（ARMv8 真硅序律，同 Linux irq-gic.c::gic_raise_softirq）：
    // 向 Device-nGnRnE 寄存器 GICD_SGIR 发射核间中断前必须插入 `dsb ishst`，确保此前写入
    // Normal Inner-Shareable 内存的队列/TLB 请求载荷对目标核 SGI 处理函数绝对可见。
    core::arch::asm!("dsb ishst", options(nostack, preserves_flags));
    mmio::write(dist_base() + GICD_SGIR, filter | list | (id as u32 & 0xf));
}

/// 本核使能一个 SGI（S-3a）：INTID<32 的 ISENABLER0/IPRIORITYR **per-CPU
/// banked**——写 GICD 偏移落的是调用核自己的 bank（[`enable_cntv_this_core`]
/// 同款纪律）。CPU0 的 `gic::init` 已用 `ICENABLER0=!0` 禁过 ID 0..31（每核
/// 各禁各的 bank；副核 bank 复位态不可假设），收端必须自己补使能 + 擦历史
/// pending。IPRIORITYR 复位 0（最高优先级）免配；GICD_CTLR=1 全局面已开、
/// SGI 路由无需再动。
///
/// # Safety
/// MMIO 写；本核 DAIF 屏蔽窗内调用（收端 handler 就位后再放中断）。
pub unsafe fn enable_sgi_this_core(id: u8) {
    if is_v3() {
        // GICv3：per-CPU 初始化已由 [`enable_cntv_this_core`] 先行完成
        //（secondary_main 起手序恒先调它），这里只补使能位——重跑 init 会把
        // 先前使能的 SGI 清掉（实测 16 核 SGI1 被随后 SGI2 的 init 清零）。
        let rbase = redist_base(crate::smp::cpu_id());
        mmio::write(rbase + GICR_ICPENDR0, 1 << (id & 0xf));
        mmio::write(rbase + GICR_ISENABLER0, 1 << (id & 0xf));
    } else {
        mmio::write(dist_base() + GICD_ICPENDR0, 1 << (id & 0xf)); // 擦历史 pending
        mmio::write(dist_base() + GICD_ISENABLER0, 1 << (id & 0xf));
    }
}

/// 读本核 bank 的 SGI/PPI pending 位（S-3a probe ③）：`GICD_ISPENDR0` 对
/// INTID<32 **per-CPU banked**——调用核只见自己 bank 的 pending 面。DAIF
/// 屏蔽窗内发送的 Self SGI 不投递、pending 锁存于此——直读即「锁存后投递」
/// 语义的**发端**自证（收端版 = probe ①「先发后使能不丢」）。
pub fn sgi_pending_this_core(id: usize) -> bool {
    if is_v3() {
        // SAFETY: 只读 MMIO（GICR_ISPENDR0 本核 bank），无写面无副作用。
        unsafe {
            let rbase = redist_base(crate::smp::cpu_id());
            mmio::read(rbase + GICR_ISPENDR0) & (1 << (id & 0xf)) != 0
        }
    } else {
        // SAFETY: 只读 MMIO（GICD ISPENDR0 本核 bank），无写面无副作用。
        unsafe { mmio::read(dist_base() + GICD_ISPENDR0) & (1 << (id & 0xf)) != 0 }
    }
}

// ---- S-1：per-源 SPI 路由表（`SMP设计草案.md` §3.4 裁决）----
// 原先 target 散在调用点硬编码（uart.rs 曾 0x01 三处硬编）——副核时代收敛
// 为常量表：单核钉 CPU0（0x01），S-3 起按核扩。新 SPI 源必须入表（表外源
// = 路由未入册，enable_spi_routed 拒配 loud）。

/// per-源 SPI 路由表：(irq, prio, target, cfg)。console/RX 钉 CPU0——
/// S-1 盒子边界（副核稳态零中断源、零 UART 写）。
pub const SPI_ROUTES: &[(usize, u8, u8, u32)] = &[
    (IRQ_PL011_RX, 0xa0, 0x01, 0b01), // PL011 RX：电平触发（DTB LEVEL_HIGH）
    (IRQ_PL1_RX, 0xa0, 0x01, 0b01),   // PL011#1 RX（sim-S1）：电平（DTB 实证同上）
    (IRQ_PL061, 0xa0, 0x01, 0b01),    // PL061 电源键（sim-S2 A4②）：电平（DTB 实证）
];

/// 经 [`SPI_ROUTES`] 使能一个 SPI：查表命中才动 GICD（表外源返 false——
/// 路由漂移在调用点 loud，不静默散落）。
pub fn enable_spi_routed(irq: usize) -> bool {
    for &(r_irq, r_prio, r_target, r_cfg) in SPI_ROUTES {
        if r_irq == irq {
            // SAFETY: boot 单线程、DAIF 屏蔽窗内调用（与 enable_spi 同契约）。
            unsafe { enable_spi(r_irq, r_prio, r_target, r_cfg) };
            return true;
        }
    }
    false
}

// 副核 GIC 面（§3.2 ⑥）：**只动本核 banked 的 GICC**（PMR + CTLR）——GICD
// 全局零触碰（重跑 `gic::init` 的 GICD_CTLR=0 会清光 CPU0 中断）。PMR 的 asm
// 字面量 `0xff` 随后由 `enable_cntv_this_core` 按探测掩码覆盖。实现在 `smp.rs`
// 副核 asm（PA 直写，开 MMU 前后读面进报告）；此注为口径锚点：副核对 GIC 的
// 全部写面收敛在 GICC 两寄存器。
