//! Optional QEMU PC / PVH hardware probe followed by the first shared-SMP
//! scheduler slice. The PAR batches remain a private preflight; after the BSP
//! publishes the APIC map, APs enter `park_recheck` with a local LAPIC timer.
//! The shared slice is kernel-only until per-CPU TSS/GS and user-CR3 LAPIC/TLB
//! support land.
mod acpi;
mod runq;
mod work;

use super::{make_gate, put_dec, put_dec64, put_hex32, put_hex64, rdmsr, serial_puts, GateEntry, Idtr, IDT};
use crate::sched_hal::{apic::madt::LAPIC_BASE, smp};
use berry_hal_x86_64::smp::CpuTopology;
use core::arch::{
    asm, global_asm,
    x86_64::{__cpuid, __cpuid_count, _rdtsc},
};
use core::mem::MaybeUninit;
use core::ptr::{addr_of, addr_of_mut};
use core::sync::atomic::{fence, AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering::*};

const STACK_SIZE: usize = 16384;
const PING: u32 = 0xe3; // not the HAL reschedule / shootdown vectors
const PONG: u32 = 0xe4;
const ROUNDS: u32 = 2; // second delivery also exercises EOI + iretq
const ICR: usize = 0x300;
const EOI: usize = 0xb0;
const SVR: usize = 0xf0;
const LVT_TIMER: usize = 0x320;
const TIMER_DIV: usize = 0x3e0;
const TIMER_INIT: usize = 0x380;
const TIMER_CURRENT: usize = 0x390;
const APIC_TIMER_VECTOR: u32 = 0xe6;
const RESCHED_VECTOR: u32 = 0xe1;
const TLB_VECTOR: u32 = 0xe2;
static SHARED_GATE: AtomicBool = AtomicBool::new(false);
static SHARED_READY: AtomicU32 = AtomicU32::new(0);
pub(super) static PRIVATE_IDLE_SEEN: AtomicU32 = AtomicU32::new(0);
static SHARED_TICKS: [AtomicU32; smp::MAX_CPUS] =
    [const { AtomicU32::new(0) }; smp::MAX_CPUS];
/// 切片 10 oneshot 探针：tick 入口写的 PIT 拍时戳（0 = 未到）、capped/full 实测。
static ONESHOT_TICK_VCT: [AtomicU64; smp::MAX_CPUS] = [const { AtomicU64::new(0) }; smp::MAX_CPUS];
static ONESHOT_CAPPED: [AtomicU64; smp::MAX_CPUS] = [const { AtomicU64::new(0) }; smp::MAX_CPUS];
static ONESHOT_FULL: [AtomicU64; smp::MAX_CPUS] = [const { AtomicU64::new(0) }; smp::MAX_CPUS];
static ONESHOT_DONE: AtomicBool = AtomicBool::new(false);
static ONESHOT_TICK_TSC: [AtomicU64; smp::MAX_CPUS] = [const { AtomicU64::new(0) }; smp::MAX_CPUS];
static ONESHOT_CAPPED_TSC: [AtomicU64; smp::MAX_CPUS] = [const { AtomicU64::new(0) }; smp::MAX_CPUS];
static ONESHOT_FULL_TSC: [AtomicU64; smp::MAX_CPUS] = [const { AtomicU64::new(0) }; smp::MAX_CPUS];
/// 切片 10 诊断：tick 落在 cur==null（park）vs 有任务的计数。
static TICK_CUR_NULL: [AtomicU64; smp::MAX_CPUS] = [const { AtomicU64::new(0) }; smp::MAX_CPUS];
static TICK_CUR_TASK: [AtomicU64; smp::MAX_CPUS] = [const { AtomicU64::new(0) }; smp::MAX_CPUS];
static AP_ARM_COUNT: [AtomicU64; smp::MAX_CPUS] = [const { AtomicU64::new(0) }; smp::MAX_CPUS];
static AP_LAST_INIT: [AtomicU64; smp::MAX_CPUS] = [const { AtomicU64::new(0) }; smp::MAX_CPUS];
/// 切片 11：空闲退避探针——唤醒任务落地时的 TSC。
static IDLE_WAKE_TSC: AtomicU64 = AtomicU64::new(0);
/// 切片 10 诊断：各 AP 最近一次写入的 LVT_TIMER 值（BSP 读自己的寄存器看不到 AP 的）。
static AP_LVT_SNAPSHOT: [AtomicU32; smp::MAX_CPUS] = [const { AtomicU32::new(0) }; smp::MAX_CPUS];
static SHARED_TASK_STEPS: [AtomicU32; smp::MAX_CPUS] =
    [const { AtomicU32::new(0) }; smp::MAX_CPUS];
static CPU_COUNT: AtomicU8 = AtomicU8::new(1);
static ONLINE_MASK: AtomicU32 = AtomicU32::new(1);
static LAPIC_MAPPED: AtomicBool = AtomicBool::new(false); // map_lapic 后置位；`lapic_irq_pending` 前置门
/// gate 前到达的 AP timer tick 数（应为 0——LVT timer 在 start_local_timer 前 masked）。
static EARLY_TIMER_TICKS: AtomicU32 = AtomicU32::new(0);

#[repr(align(4096))]
struct Page([u64; 512]);
static mut DIRECTORY: Page = Page([0; 512]);
static mut TABLE: Page = Page([0; 512]);
static mut HPET_PT: Page = Page([0; 512]); // HPET MMIO 页（与 LAPIC 同一 PD 的另一 PD 项）
static HPET_BASE: AtomicUsize = AtomicUsize::new(0);
static HPET_ACTIVE: AtomicBool = AtomicBool::new(false);
static HPET_FREQ: AtomicU64 = AtomicU64::new(0);
static HPET_W64: AtomicBool = AtomicBool::new(false);
static HPET_CAPS: AtomicU32 = AtomicU32::new(0);
static HPET_ARM_COUNT: AtomicU64 = AtomicU64::new(0); // cpu0 一次性武装计数（遥测）
static HPET_IRQ_COUNT: AtomicU64 = AtomicU64::new(0); // cpu0 IRQ0 计数（遥测）
static AP_CAL_DIAG: [AtomicU64; 32] = [const { AtomicU64::new(0) }; 32]; // c0<<32 | c1
// 帽阶段三次取样诊断（cpu × trial）：T0 = 武装前 now<<32 | cval；S = 该次 TSC 差。
static AP_CAP_DIAG_T0: [[AtomicU64; 3]; 8] = [const { [const { AtomicU64::new(0) }; 3] }; 8];
static AP_CAP_DIAG_S: [[AtomicU64; 3]; 8] = [const { [const { AtomicU64::new(0) }; 3] }; 8];
static AP_CAL_DT: [AtomicU64; 32] = [const { AtomicU64::new(0) }; 32];
#[repr(align(4096))]
struct Stacks([[u8; STACK_SIZE]; smp::MAX_CPUS - 1]);
static mut STACKS: Stacks = Stacks([[0; STACK_SIZE]; smp::MAX_CPUS - 1]);
static mut AP_IDT: MaybeUninit<[GateEntry; 256]> = MaybeUninit::uninit();
// Immutable after publication. The 16→64 trampoline reads one byte by initial
// APIC ID before it can use any stack. Zero means BSP or unknown destination.
static SLOTS: [AtomicU8; 256] = [const { AtomicU8::new(0) }; 256];
static BSP: AtomicU32 = AtomicU32::new(u32::MAX);

struct Evidence {
    apic_id: AtomicU32,
    core_key: AtomicU32,
    rsp: AtomicUsize,
    ping: AtomicU32,
    pong: AtomicU32,
    tr: AtomicU32,
    gdt: AtomicU64,
    rsp0: AtomicU64,
    /// Slice 10: calibrated LAPIC counter ticks per PIT tick (0 = uncalibrated,
    /// timer left in legacy fixed periodic mode).
    lapic_per_pit: AtomicU64, // LAPIC 拍 / 时基单位，×256 定点（名字沿用：PIT 时基下即每拍）
}
static AP: [Evidence; smp::MAX_CPUS] = [const {
    Evidence {
        apic_id: AtomicU32::new(u32::MAX),
        core_key: AtomicU32::new(u32::MAX),
        rsp: AtomicUsize::new(0),
        ping: AtomicU32::new(0),
        lapic_per_pit: AtomicU64::new(0),
        pong: AtomicU32::new(0),
        tr: AtomicU32::new(0),
        gdt: AtomicU64::new(0),
        rsp0: AtomicU64::new(0),
    }
}; smp::MAX_CPUS];
// A single request in flight. The AP publishes its receipt, but only the BSP's
// PONG handler can complete it. All tokens include both logical CPU and round.
static REQUEST: AtomicU32 = AtomicU32::new(0);
static RESPONSE: AtomicU32 = AtomicU32::new(0);
static FAILED: AtomicBool = AtomicBool::new(false);

global_asm!(include_str!("pvh_smp/start.S"),
    page = const acpi::SIPI_PAGE, slots = sym SLOTS, stacks = sym STACKS,
    max_cpus = const smp::MAX_CPUS, stack_size = const STACK_SIZE,
    entry = sym ap_entry, handler = sym interrupt_vector, gdtr = sym GDTR64,
    options(att_syntax));

extern "C" {
    static GDTR64: [u8; 10];
    static pvh_ap_begin: u8;
    static pvh_ap_end: u8;
    static pvh_ping: u8;
    static pvh_pong: u8;
    static pvh_bell: u8;
    static pvh_resched: u8;
    static pvh_tlb: u8;
    static pvh_timer: u8;
    static pvh_ap_fault: u8;
    static pvh_spurious: u8;
}

// Only the BSP writes the paging structures and gates, before sending INIT.
// PDPT[3] is unused on PVH. Map a single supervisor-only UC (PCD|PWT) 4K page.
unsafe fn map_lapic() {
    let base = LAPIC_BASE as usize;
    let dir = addr_of_mut!(DIRECTORY.0).cast::<u64>();
    let pt = addr_of_mut!(TABLE.0).cast::<u64>();
    pt.add((base >> 12) & 511).write_volatile(LAPIC_BASE | 0x1b);
    dir.add((base >> 21) & 511).write_volatile(pt as u64 | 3);
    addr_of_mut!(super::pdpt)
        .cast::<u64>()
        .add(base >> 30)
        .write_volatile(dir as u64 | 3);
    asm!("invlpg [{}]", in(reg) base, options(nostack, preserves_flags));
    // 早于此处构造的隔离用户 L4 要补上同一映射，用户 CR3 下 EOI/ICR 才可达。
    #[cfg(feature = "k1-aspace")]
    super::x86_user_l4_lapic_fill();
    LAPIC_MAPPED.store(true, Release);
}

// ── K3 刀 15：HPET 时基（可选特性 `x86-hpet`，默认关；BSP tickless 未达成）────────────────────────────────────────
// PIT 时基下 BSP 的"时间"= 拍计数，靠周期中断推进——空闲也每 10 ms 醒一次，`mask/arm` 对
// cpu 0 无意义。HPET 主计数器是自由运行的 64 位计数（14.318 MHz），比较器 0 在 legacy 路由
// 下顶替 PIT 的 IRQ0：`now` 不再依赖中断、`mask` 真能停、`arm` 是一次性比较器 → BSP tickless。
// 优先级：HPET > invtsc > PIT（TSC 只给自由计数、不给一次性设备）。QEMU pc 默认带 HPET，
// 真机 2005 年后几乎都有；无 HPET / 无 legacy 能力 → 原路径不变。
// 寄存器：GCAP_ID 0x00（[63:32] 周期 fs，bit15 LEG_RT_CAP，bit13 CNT_SIZE_CAP），GEN_CONF 0x10
//（bit0 ENABLE，bit1 LEG_RT），GINT_STS 0xA0（写 1 清），MAIN_CNT 0xF0/0xF4，T0_CFG 0x100
//（bit1 Tn_INT_TYPE=0 边沿，**bit2 Tn_INT_ENB**，bit3 Tn_TYPE=0 一次性，bit6 VAL_SET，bit8 32 位
// 模式——Linux `HPET_TN_ENABLE 0x0004` 同序；首版误记成 bit7 保留位 → 定时器从未启用），T0_CMP
// 0x108/0x10C。
const HPET_GCAP: usize = 0x000;
const HPET_GEN_CONF: usize = 0x010;
const HPET_ISR: usize = 0x0A0;
const HPET_MAIN_LO: usize = 0x0F0;
const HPET_MAIN_HI: usize = 0x0F4;
const HPET_T0_CFG: usize = 0x100;
const HPET_T0_CMP_LO: usize = 0x108;
const HPET_T0_CMP_HI: usize = 0x10C;
const HPET_TN_INT_ENB: u32 = 1 << 2;
unsafe fn map_hpet(base: usize) {
    let dir = addr_of_mut!(DIRECTORY.0).cast::<u64>();
    let pt = addr_of_mut!(HPET_PT.0).cast::<u64>();
    pt.add((base >> 12) & 511).write_volatile(base as u64 | 0x1b);
    dir.add((base >> 21) & 511).write_volatile(pt as u64 | 3);
    asm!("invlpg [{}]", in(reg) base, options(nostack, preserves_flags));
    // 隔离用户 L4 整项复制 PDPT[3]（见 `x86_user_l4_lapic_fill`），同一 PD 已含本页，无需再填。
}
fn hpet_r(off: usize) -> u32 {
    unsafe { ((HPET_BASE.load(Acquire) + off) as *const u32).read_volatile() }
}
fn hpet_w(off: usize, v: u32) {
    unsafe { ((HPET_BASE.load(Acquire) + off) as *mut u32).write_volatile(v) }
}
/// 自由运行计数（HPET 拍）：先低后高；低字贴近回绕（两侧各 4K 拍 = 40 µs @100 MHz）才按规范
/// 2.3.7 三读校正（重读低、回绕则重读高）——否则两读。调度器高频调 `cntvct`，TCG 下每次
/// MMIO 读都不便宜（PIT 时基下 `pit_now()` 只是一次原子读）。
#[cfg(feature = "x86-hpet")]
pub(crate) fn hpet_now() -> u64 {
    if HPET_W64.load(Acquire) {
        return unsafe { ((HPET_BASE.load(Acquire) + HPET_MAIN_LO) as *const u64).read_volatile() };
    }
    let lo = hpet_r(HPET_MAIN_LO);
    let hi = hpet_r(HPET_MAIN_HI);
    if !(0x1000..0xFFFF_F000).contains(&lo) {
        let lo2 = hpet_r(HPET_MAIN_LO);
        if lo2 < lo {
            return (u64::from(hpet_r(HPET_MAIN_HI)) << 32) | u64::from(lo2);
        }
        return (u64::from(hi) << 32) | u64::from(lo2);
    }
    (u64::from(hi) << 32) | u64::from(lo)
}
/// `arm_at` 钩子：cpu 0 → HPET 定时器 0 一次性（关 → 清 ISR → 写比较器 → 开）；AP → LAPIC oneshot。
#[cfg(feature = "x86-hpet")]
pub(crate) fn hpet_arm(deadline: u64) {
    if smp::cpu_id() != 0 {
        ap_timer_arm(deadline);
        return;
    }
    if !HPET_ACTIVE.load(Acquire) || !HPET_BSP_ONESHOT.load(Acquire) {
        return; // BSP：周期拍驱动边界，不发一次性（与 PIT 时代 `pit_arm` 对 cpu 0 同义）
    }
    let delta = deadline.saturating_sub(berry_hal_x86_64::timer::cntvct()).max(1);
    let cmp = hpet_now().wrapping_add(delta);
    HPET_ARM_COUNT.fetch_add(1, Relaxed);
    hpet_w(HPET_T0_CFG, 0);
    hpet_w(HPET_ISR, 1);
    hpet_w(HPET_T0_CMP_LO, cmp as u32);
    hpet_w(HPET_T0_CMP_HI, (cmp >> 32) as u32);
    hpet_w(HPET_T0_CFG, HPET_TN_INT_ENB);
}
/// `mask` 钩子：cpu 0 关定时器 0 中断并拉低 IRQ0 线；AP → LAPIC。
#[cfg(feature = "x86-hpet")]
pub(crate) fn hpet_mask(masked: bool) {
    if smp::cpu_id() != 0 {
        ap_timer_mask(masked);
        return;
    }
    if masked && HPET_ACTIVE.load(Acquire) && HPET_BSP_ONESHOT.load(Acquire) {
        hpet_w(HPET_T0_CFG, 0);
        hpet_w(HPET_ISR, 1);
    }
}
/// IRQ0 入口：HPET 一次性中断靠写 ISR 清（边沿触发 PIC 下不清则下次到点无新沿）。
#[cfg(feature = "x86-hpet")]
pub(crate) fn hpet_ack() {
    if HPET_ACTIVE.load(Acquire) {
        hpet_w(HPET_ISR, 1);
        HPET_IRQ_COUNT.fetch_add(1, Relaxed);
    }
}
/// LAPIC IRR（0x200..0x270，8 个 32 位寄存器）任一非零 = 有 pending 中断——`x86_wfi` 的
/// WFI 语义前置检查用（hlt 在 IF=0 下不醒，必须先查）。
pub(crate) fn lapic_irq_pending() -> bool {
    // 早期 boot（映射前）也会走 x86_wfi：未映射直接跳过，否则读 0xFEE00200 页错误（首跑即撞）。
    LAPIC_MAPPED.load(Acquire) && (0x200..=0x270).step_by(0x10).any(|r| read(r) != 0)
}
pub(crate) fn ap_ticks(cpu: usize) -> u64 {
    SHARED_TICKS[cpu.min(SHARED_TICKS.len() - 1)].load(Acquire) as u64
}
#[allow(dead_code)] // 诊断/遥测读面，随 x86-hpet 特性启用
pub(crate) fn cpu_count() -> usize {
    CPU_COUNT.load(Acquire) as usize
}
#[allow(dead_code)] // 诊断/遥测读面，随 x86-hpet 特性启用
pub(crate) fn hpet_counters() -> (u64, u64) {
    (HPET_ARM_COUNT.load(Acquire), HPET_IRQ_COUNT.load(Acquire))
}
/// PIT ch0 → 模式 1（硬件可重触发单稳）：PC 上 GATE0 恒高、无上升沿，OUT0 恒高 → IRQ0 静默。
/// **当前未启用**（BSP 仍靠周期拍驱动调度边界），留作 BSP tickless 落地时用。
fn pit_silence() {
    unsafe {
        super::outb(0x43, 0x12);
        super::outb(0x40, 1);
        super::outb(0x40, 0);
    }
}
/// 探测 + 接管：HPET 表 → 映射 → legacy 能力 → 定时器 0 关、计数器跑+legacy 路由 → PIT 静默。
/// 返回时基频率（Hz）；任一前提不满足返回 None 且不留副作用（映射一页无害）。
#[cfg(feature = "x86-hpet")]
pub(crate) fn hpet_timebase_init(si: usize) -> Option<u64> {
    let base = acpi::hpet_base(si)?;
    unsafe { map_hpet(base) };
    HPET_BASE.store(base, Release);
    let caps = hpet_r(HPET_GCAP);
    let period_fs = hpet_r(HPET_GCAP + 4);
    if period_fs == 0 || caps & (1 << 15) == 0 {
        HPET_BASE.store(0, Release);
        return None;
    }
    let freq = 1_000_000_000_000_000u64 / u64::from(period_fs);
    // 64 位计数能力（CNT_SIZE_CAP）→ 主计数一次 64 位 MMIO 读；否则两次 32 位读。
    HPET_CAPS.store(caps, Release);
    HPET_W64.store(caps & (1 << 13) != 0, Release);
    hpet_w(HPET_T0_CFG, 0);
    hpet_w(HPET_ISR, 0xFFFF);
    // GEN_CONF 先只开计数器（ENABLE）：legacy 会把 IRQ0 从 PIT 改接到 HPET 定时器 0，而门关时
    // BSP 仍要靠 PIT 周期拍驱动调度边界；门开（BSP tickless）时下面再把 LEGACY 打开。
    hpet_w(HPET_GEN_CONF, 0x1);
    HPET_FREQ.store(freq, Release);
    HPET_ACTIVE.store(true, Release);
    // BSP tickless：门开（BSP 进共享 `idle_loop`）才静默 PIT 并允许 cpu 0 一次性；旧模型下
    // 停拍会饿死 BSP 任务（阻塞超时任务摘链后不落环——当时还叠加了帧分配器尾页 bug），门关时
    // PIT 周期照跑、BSP 不发一次性，HPET 只作时基。
    match hpet_bsp_tickless_probe() {
        Ok(()) => {
            HPET_BSP_ONESHOT.store(true, Release);
            // LEGACY 路由：IRQ0 从 PIT 改接到 HPET 定时器 0——BSP 的一次性经 8259 IRQ0 进
            // `x86_timer_irq`；不开的话中断走 I/O APIC 路（内核未启用），smp1 没人发 IPI 兜底
            // 就一睡不醒（实测）。先静默 PIT 再开 LEGACY，避免两源叠在 IRQ0 上。
            pit_silence();
            hpet_w(HPET_GEN_CONF, 0x3);
        }
        Err(e) => {
            HPET_BSP_ONESHOT.store(false, Release);
            HPET_BSP_TICKLESS_ERR.store(e as u64, Release);
        }
    }
    Some(freq)
}
/// BSP tickless 的门：**关**（见 `hpet_timebase_init` 尾注）。开了才给 cpu 0 发一次性。
static HPET_BSP_ONESHOT: AtomicBool = AtomicBool::new(true);
static HPET_BSP_TICKLESS_ERR: AtomicU64 = AtomicU64::new(0);
/// BSP tickless 的门：BSP 已进共享 `idle_loop`（`bsp-idle-loop`，随 pvh-smp 默认），阻塞超时/
/// 派发不再依赖周期拍；旧模型（park 环 + 周期拍边界）下开门会饿死 BSP 任务——那是 1 号错误。
fn hpet_bsp_tickless_probe() -> Result<(), u64> {
    if cfg!(any(not(feature = "bsp-idle-loop"), feature = "legacy-bsp-park")) {
        return Err(1); // 1 = BSP 无调度器空闲环（park 环 + 周期拍边界模型）
    }
    Ok(())
}
#[allow(dead_code)] // 诊断/遥测读面，随 x86-hpet 特性启用
pub(crate) fn hpet_hz() -> u64 {
    HPET_FREQ.load(Acquire)
}
#[cfg(feature = "x86-hpet")]
pub(crate) fn hpet_bsp_tickless() -> bool {
    HPET_BSP_ONESHOT.load(Acquire)
}
#[cfg(feature = "x86-hpet")]
pub(crate) fn hpet_active() -> bool {
    HPET_ACTIVE.load(Acquire)
}
/// 能力字（GCAP 低 32 位）读面——遥测用。
#[cfg(feature = "x86-hpet")]
pub(crate) fn hpet_caps() -> u32 {
    HPET_CAPS.load(Acquire)
}
/// boot 期带 hlt 的等待（tickless 纪律）：HPET 接管后 BSP 没有周期拍可依，hlt 前武装一片
/// 一次性（≤ 一个 slice 后必醒），否则一睡不醒（HPET 接管首跑即撞：IDLE-BACKOFF 的 settle 窗）。
fn hlt_a_slice() {
    // 武装 1/16 片（≤ 6 ms 必醒）：整片 100 ms 会让 settle/窗口过睡 10–40 ms。
    let slice = berry_hal_x86_64::timer::slice_cycles();
    unsafe { berry_hal_x86_64::timer::arm_slice_cap((slice / 16).max(1)) };
    super::hlt();
}
/// n 个 PIT 拍时长对应的时基单位（PIT 时基 = n；HPET 时基 = n·(hpet_hz/100)）。
fn pit_units(n: u64) -> u64 {
    n.saturating_mul(berry_hal_x86_64::timer::cntfrq() / 100).max(1)
}
/// 时基单位换回 PIT 拍等价数（探针打印沿用旧单位）。
fn to_pit_ticks(units: u64) -> u64 {
    units / pit_units(1)
}
fn read(reg: usize) -> u32 {
    unsafe { ((LAPIC_BASE as usize + reg) as *const u32).read_volatile() }
}
fn write(reg: usize, value: u32) {
    unsafe { ((LAPIC_BASE as usize + reg) as *mut u32).write_volatile(value) }
}

#[inline]
fn logical_cpu() -> usize {
    let id = local_id();
    if id == BSP.load(Acquire) { 0 } else { SLOTS[id as usize].load(Acquire) as usize }
}

/// Hook consumed by the architecture-independent HAL after all APs have
/// completed the private hardware probe. The APIC→logical map is persistent;
/// no stack-local MADT object is consulted after `probe` returns.
pub(super) fn topology_hook() -> CpuTopology {
    CpuTopology { online_mask: ONLINE_MASK.load(Acquire), cpu_id: logical_cpu() }
}

/// AP 本地定时器（切片 10）：**oneshot**。此前是固定周期（1_000_000/DIV=16，永不重
/// 武装）——sched 在 AP 上的 `arm_after_grant → arm_slice_cap(b)`（DL 预算收窄）与
/// `arm_at` 只改 HAL 影子，AP 的到期粒度退化为整个固定周期。现在：校准 LAPIC 计数
/// 每 PIT 拍的步数（自由倒数跨 2 拍 = 20 ms 采样），LVT 置 oneshot+解屏蔽，首片经
/// HAL `arm_slice()` 武装（钩子 → [`ap_timer_arm`]）；每个 tick 入口先重武装满片再
/// 派发（镜像 aarch64 `timer::handle`），派发只能把截止往前提。校准失败（比率 0）
/// 回退旧固定周期，AP 仍能 tick。
fn start_local_timer() {
    write(TIMER_DIV, 0x3);
    write(LVT_TIMER, APIC_TIMER_VECTOR);
    let cpu = logical_cpu();
    // 5-tick window (50 ms/AP), ratio from the *measured* tick delta: the AP reads
    // the BSP's PIT count with up to one tick of latency, so a 2-tick window
    // carried ±50% error (observed 1.08M..1.88M for the same bus) — the oneshot
    // then fired 50%..200% of the intended slice. 5 ticks bounds it at ±20%.
    // 校准最多两试：首窗 5 拍（50 ms），得 0 则窗口加倍再试一次——扩展矩阵重负载下见过一次
    // per=0 未复现（cal-diag 已埋），重试把偶发的"LAPIC 一窗没走/读穿"吸收掉，仍为 0 才落周期兜底。
    // ×256 定点：QEMU HPET 时基 100 MHz、LAPIC 62.5 MHz → 每单位 0.625 拍，整数除法归零会误落
    // 周期兜底（HPET 接管后首跑即撞）；定点分辨率 1/256 ≈ 0.4%。
    let (mut c0, mut c1, mut dt, mut per) = (0u64, 0u64, 0u64, 0u64);
    for attempt in 0..2u32 {
        // 等初值装载再取 c0：写 TIMER_INIT 后立刻读 TIMER_CURRENT 可能还是上一次一次性跑完的
        // 残留（0/小值），50 ms 后 c1 是从 0xFFFFFFFF 倒数的大值 → `c0 > c1` 判据为假 → per=0
        //（探针级矩阵的间歇失败；直跑不复现是因为残留值恰好不同）。读到 > 0x8000_0000 才起跑。
        write(TIMER_INIT, 0xFFFF_FFFF);
        let mut latch_spin = 0u32;
        while (read(TIMER_CURRENT) as u64) <= 0x8000_0000 && latch_spin < 2_000_000 {
            latch_spin += 1;
            core::hint::spin_loop();
        }
        // 窗长按时基单位（PIT 时基 100 Hz：5 拍 = 50 ms；invtsc 时基 = cntfrq/20 同一物理窗）。
        let cal_units = (berry_hal_x86_64::timer::cntfrq() / 20).max(1) << attempt;
        let t0 = berry_hal_x86_64::timer::cntvct();
        c0 = read(TIMER_CURRENT) as u64;
        dt = loop {
            let dt = berry_hal_x86_64::timer::cntvct().wrapping_sub(t0);
            if dt >= cal_units {
                break dt;
            }
            core::hint::spin_loop();
        };
        c1 = read(TIMER_CURRENT) as u64;
        per = if c0 > c1 { ((c0 - c1) << 8) / dt } else { 0 };
        if per != 0 {
            break;
        }
    }
    // 校准诊断（per==0 时探针打印）：c0/c1/dt 三元组说明是"LAPIC 没走"还是"回绕/已停"。
    if cpu < AP_CAL_DIAG.len() {
        AP_CAL_DIAG[cpu].store(c0 << 32 | c1.min(0xFFFF_FFFF), Relaxed);
    }
    AP_CAL_DT[cpu.min(AP_CAL_DT.len() - 1)].store(dt, Relaxed);
    if cpu < AP.len() {
        AP[cpu].lapic_per_pit.store(per, Relaxed);
    }
    if per == 0 {
        write(LVT_TIMER, APIC_TIMER_VECTOR | (1 << 17));
        write(TIMER_INIT, 1_000_000);
        if cpu < AP_LVT_SNAPSHOT.len() { AP_LVT_SNAPSHOT[cpu].store((APIC_TIMER_VECTOR | (1 << 17)) as u32, Relaxed); }
        return;
    }
    // SAFETY: IRQ-masked bring-up window; HAL hooks are registered by the BSP
    // before any AP launches. Fresh arm (shadow may hold a stale slot value).
    unsafe { berry_hal_x86_64::timer::rearm_slice() };
}

/// `timer::init` 的武装臂（在调用核上执行）：BSP 保持 PIT 周期不动；AP 把绝对截止
/// （PIT 拍）换算成本核 LAPIC oneshot 初值。`deadline <= now` → 最短 1 步立即到期。
pub(crate) fn ap_timer_arm(deadline: u64) {
    // HAL topology id (no MMIO): the BSP calls this hook from sched's early
    // selfcheck before map_lapic(), so reading the LAPIC ID register here
    // would #PF (cr2=0xFEE00020). BSP = 0 → keep the PIT periodic untouched.
    let cpu = berry_hal_x86_64::smp::cpu_id();
    if cpu == 0 || cpu >= AP.len() {
        return;
    }
    let per = AP[cpu].lapic_per_pit.load(Relaxed);
    if per == 0 {
        return;
    }
    // 单位 = 时基单位（`cntvct`）：PIT 时基下 = 拍计数（与旧 `pit_now()` 同值）；invtsc 时基下
    // 是 TSC 单位——此前按拍计数取差，把 TSC 单位的 deadline 与拍数相减（真机 invtsc 路径的
    // 潜在 bug；QEMU 永远走 PIT 时基所以从未暴露）。
    let delta = deadline.saturating_sub(berry_hal_x86_64::timer::cntvct()).max(1);
    let init = ((delta.saturating_mul(per) >> 8).max(1)).min(0xFFFF_FFFF) as u32;
    write(LVT_TIMER, APIC_TIMER_VECTOR);
    write(TIMER_INIT, init);
    AP_LVT_SNAPSHOT[cpu].store(APIC_TIMER_VECTOR, Relaxed);
    AP_ARM_COUNT[cpu].fetch_add(1, Relaxed);
    AP_LAST_INIT[cpu].store(init as u64, Relaxed);
}

/// `timer::init` 的屏蔽臂（在调用核上执行）：BSP 不动 PIT；AP 置/清 LVT mask 位。
pub(crate) fn ap_timer_mask(masked: bool) {
    let cpu = berry_hal_x86_64::smp::cpu_id();
    if cpu == 0 || cpu >= AP.len() {
        return;
    }
    let lvt = APIC_TIMER_VECTOR | if masked { 1 << 16 } else { 0 };
    write(LVT_TIMER, lvt);
    AP_LVT_SNAPSHOT[cpu].store(lvt, Relaxed);
}

fn send_logical(cpu: usize, vector: u32) -> bool {
    let n = CPU_COUNT.load(Acquire) as usize;
    if cpu == 0 {
        return send(BSP.load(Acquire), 0x4000 | vector);
    }
    if cpu >= n { return false; }
    let mut id = None;
    for apic in 0..256usize {
        if SLOTS[apic].load(Acquire) as usize == cpu { id = Some(apic as u32); break; }
    }
    id.is_some_and(|apic| send(apic, 0x4000 | vector))
}

fn send_sgi(id: u8, target: berry_hal_x86_64::gic::SgiTarget) -> bool {
    let online = ONLINE_MASK.load(Acquire);
    let me = logical_cpu();
    let mask = berry_hal_x86_64::gic::target_mask(target, online, me);
    let vector = match id & 0x0f {
        berry_hal_x86_64::gic::SGI_RESCHEDULE => RESCHED_VECTOR,
        berry_hal_x86_64::gic::SGI_TLB_SHOOTDOWN => TLB_VECTOR,
        _ => return false,
    };
    let mut bits = mask;
    let mut ok = true;
    while bits != 0 {
        let cpu = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        ok &= send_logical(cpu, vector);
    }
    ok
}
fn local_id() -> u32 {
    read(0x20) >> 24
}
// xAPIC identity is independently checked against MADT. Keep package/die
// bits in the key: equal core indices on different sockets are not siblings.
fn core_key(apic: u32) -> u32 {
    let max = __cpuid(0).eax;
    for leaf in [0x1f, 0xb] {
        if max < leaf { continue; }
        let level = __cpuid_count(leaf, 0);
        let shift = level.eax & 31;
        let threads = level.ebx & 0xffff;
        if level.edx != apic || (level.ecx >> 8) & 255 != 1 || threads == 0
            || shift > 8 || threads > (1 << shift) { continue; }
        // A single-thread report must never group adjacent CPUs.
        if threads == 1 { break; }
        return (shift << 17) | (threads << 8) | (apic >> shift);
    }
    0x8000_0000 | apic
}

fn supported(bsp: bool) -> bool {
    // Require APIC+TSC and the default enabled xAPIC base, not x2APIC mode.
    __cpuid(1).edx & 0x210 == 0x210
        && unsafe { rdmsr(0x1b) } == LAPIC_BASE | 0x800 | ((bsp as u64) << 8)
}
fn enable() {
    write(0x80, 0); // TPR
    write(SVR, read(SVR) | 0x1ff); // preserve BSP virtual-wire LINT configuration
}

// TSC is only a bounded failure watchdog on QEMU; deadlines are not evidence.
fn wait(mut done: impl FnMut() -> bool) -> bool {
    wait_bounded(done, 3_000_000_000)
}

/// Longer watchdog for the user-mode route probe: building up to 24 isolated
/// L4s and draining their tasks under `-d int` TCG exceeds the IPI-round-trip
/// budget. Still a bounded failure guard, never evidence.
fn wait_long(done: impl FnMut() -> bool) -> bool {
    wait_bounded(done, 15_000_000_000)
}

/// HPET 接管后的 BSP 等待（tickless 纪律 + 单线程 TCG 友好）：纯自旋在 rr-TCG 下会饿死 AP
///——vCPU 轮转只随 BSP 的定时器节拍，PIT 时代每 10 ms 一拍、AP 一次性最多晚 ~10 ms；tickless
/// 后 BSP 片 100 ms，AP 的 LAPIC 一次性被推到 ~100 ms（AP-ONESHOT 帽探针首撞）。改为
/// hlt 让出 + 武装 1/16 片一次性（≤ 6 ms 必醒）；非 cpu0 / 未接管 → 自旋。
fn wait_yield(mut done: impl FnMut() -> bool) -> bool {
    let start = unsafe { _rdtsc() };
    loop {
        if done() {
            return true;
        }
        if FAILED.load(Acquire) || unsafe { _rdtsc() }.wrapping_sub(start) > 30_000_000_000 {
            return false;
        }
        if smp::cpu_id() == 0 && HPET_ACTIVE.load(Acquire) {
            let slice = berry_hal_x86_64::timer::slice_cycles();
            unsafe { berry_hal_x86_64::timer::arm_slice_cap((slice / 16).max(1)) };
            super::hlt();
        } else {
            core::hint::spin_loop();
        }
    }
}
fn wait_bounded(mut done: impl FnMut() -> bool, budget: u64) -> bool {
    let start = unsafe { _rdtsc() };
    while !done() {
        if FAILED.load(Acquire) || unsafe { _rdtsc() }.wrapping_sub(start) > budget {
            // Leave a per-core snapshot for the caller: ack counts and pending
            // flags tell a "stuck AP" (no ack, pend set) from a "stuck BSP".
            for (cpu, d) in LAST_WAIT_DIAG.iter().enumerate().take(n_cpus()) {
                d.ack.store(berry_hal_x86_64::tlbshoot::ack_count(cpu), Relaxed);
                d.pend.store(u8::from(berry_hal_x86_64::tlbshoot::cpu_pending(cpu)), Relaxed);
            }
            return false;
        }
        core::hint::spin_loop();
    }
    !FAILED.load(Acquire)
}

/// 钩子槽观测点（bsp-idle-loop 复现用）：TOPOLOGY_HOOK 在哪一段被清零。
#[cfg(all(feature = "bsp-idle-loop", not(feature = "legacy-bsp-park")))]
pub(super) fn hook_trace(site: &[u8]) {
    serial_puts(b"X86 HOOK site=");
    serial_puts(site);
    serial_puts(b" v=0x");
    super::put_hex64(berry_hal_x86_64::smp::topology_hook_raw());
    serial_puts(b"\n");
}
#[cfg(any(not(feature = "bsp-idle-loop"), feature = "legacy-bsp-park"))]
#[inline]
pub(super) fn hook_trace(_site: &[u8]) {}
fn n_cpus() -> usize {
    ONLINE_MASK.load(Acquire).count_ones().max(1) as usize
}

struct WaitDiag {
    ack: AtomicU32,
    pend: AtomicU8,
}
const WAIT_DIAG0: WaitDiag = WaitDiag { ack: AtomicU32::new(0), pend: AtomicU8::new(0) };
static LAST_WAIT_DIAG: [WaitDiag; 32] = [const { WAIT_DIAG0 }; 32];

fn print_wait_diag(stage: &str) {
    serial_puts(b"X86 WAIT-TIMEOUT at=");
    serial_puts(stage.as_bytes());
    serial_puts(b" stuck_remaining=0x");
    put_hex32(berry_hal_x86_64::tlbshoot::stuck_remaining());
    for (cpu, d) in LAST_WAIT_DIAG.iter().enumerate().take(n_cpus()) {
        serial_puts(b" c");
        put_dec(cpu as u32);
        serial_puts(b":ack=");
        put_dec(d.ack.load(Relaxed));
        serial_puts(b",pend=");
        put_dec(d.pend.load(Relaxed) as u32);
    }
    serial_puts(b"\n");
}

// Only one ICR writer per CPU: BSP in probe(), AP in its interrupt gate.
fn send(id: u32, low: u32) -> bool {
    let idle = || read(ICR) & (1 << 12) == 0;
    if id >= 255 || !wait(idle) {
        return false;
    }
    fence(SeqCst);
    write(ICR + 0x10, id << 24);
    write(ICR, low);
    wait(idle)
}

fn on_stack(cpu: usize, rsp: usize) -> bool {
    let top = unsafe { addr_of!(STACKS.0) as usize } + cpu * STACK_SIZE;
    (top - STACK_SIZE..top).contains(&rsp)
}
fn rsp() -> usize {
    let value: usize;
    unsafe {
        asm!("mov {}, rsp", out(reg) value, options(nostack, nomem, preserves_flags));
    }
    value
}

extern "C" fn ap_entry(cpu: usize) -> ! {
    let sp = rsp();
    if !supported(false)
        || SLOTS[local_id() as usize].load(Acquire) as usize != cpu
        || !on_stack(cpu, sp)
    {
        FAILED.store(true, Release);
        super::x86_halt();
    }
    // Per-CPU TSS/GDT/TR before any interrupt or task switch: an AP must never
    // write the BSP's rsp0 from its own scheduler or syscall path.
    let top = unsafe { addr_of!(STACKS.0) as usize } + cpu * STACK_SIZE;
    unsafe {
        super::load_cpu_tss(cpu, top);
    }
    let (tr, rsp0): (u16, u64);
    let gdtr_out: u64;
    unsafe {
        let mut gdtr = [0u8; 10];
        asm!("str {tr:x}", "sgdt ({g})",
             tr = out(reg) tr, g = in(reg) gdtr.as_mut_ptr(),
             options(att_syntax, nostack, preserves_flags));
        let base = u64::from_le_bytes(gdtr[2..10].try_into().unwrap());
        let limit = u16::from_le_bytes([gdtr[0], gdtr[1]]);
        // Base and limit are independent fields; packing them with OR would
        // mix the low 16 bits of the base (8-byte aligned) with the limit.
        // gdt64 is 16-byte aligned, so its low 16 bits are not necessarily
        // zero. Keep the full base in the upper 48 bits and the limit in the
        // lower 16; the probe compares both fields with the same split.
        gdtr_out = (base & !0xffff) | u64::from(limit);
        let tss = core::ptr::addr_of!(super::PER_CPU_TSS[cpu]);
        rsp0 = core::ptr::addr_of!((*tss).rsp0).read_unaligned();
        AP[cpu].tr.store(tr as u32, Relaxed);
        AP[cpu].gdt.store(gdtr_out, Relaxed);
        AP[cpu].rsp0.store(rsp0, Relaxed);
    }
    let idtr = Idtr {
        limit: 4095,
        base: addr_of!(AP_IDT) as u64,
    };
    unsafe {
        asm!("lidt [{}]", in(reg) &idtr, options(nostack, preserves_flags));
    }
    // APs must not receive the BSP's legacy PIC input or any local timer.
    for reg in [0x320, 0x350, 0x360, 0x370] {
        write(reg, 1 << 16);
    }
    enable();
    let id = local_id();
    // Match the BSP's EFER.NXE: under PVH the BSP inherits NXE=1 from QEMU's
    // CPU reset state, but an AP comes out of SIPI with a reset EFER (NXE=0),
    // where the NX bit on every user RW PTE is *reserved* → RSVD #PF on the
    // AP's first user page access. Only NXE is touched; LME/LMA are already
    // set by the trampoline, SCE is set later in the shared gate.
    super::enable_nx();
    // User tasks are still CPU0-only, but publish the syscall entry MSRs on
    // this CPU too: an accidental SYSCALL on an AP either raises #UD (SCE
    // still off here) or, once the user-AP gate opens, lands in the real
    // entry instead of a firmware or zero LSTAR.
    super::publish_syscall_msrs();
    AP[cpu].core_key.store(core_key(id), Relaxed);
    AP[cpu].apic_id.store(id, Relaxed);
    AP[cpu].rsp.store(sp, Release);
    runq::idle(cpu)
}

fn in_service(vector: u32) -> bool {
    let isr = 0x100 + 16 * (vector as usize / 32);
    read(isr) & (1 << (vector % 32)) != 0
}

extern "C" fn interrupt_vector(vector: u64) {
    let id = local_id();
    let bsp = BSP.load(Acquire);
    let vector = vector as u32;
    if vector == APIC_TIMER_VECTOR {
        if !in_service(vector) { FAILED.store(true, Release); return; }
        write(EOI, 0);
        if SHARED_GATE.load(Acquire) {
            let cpu = logical_cpu();
            if cpu < SHARED_TICKS.len() { SHARED_TICKS[cpu].fetch_add(1, Relaxed); }
            ONESHOT_TICK_VCT[cpu.min(ONESHOT_TICK_VCT.len() - 1)].store(berry_hal_x86_64::timer::cntvct(), Relaxed);
            ONESHOT_TICK_TSC[cpu.min(ONESHOT_TICK_TSC.len() - 1)].store(unsafe { core::arch::x86_64::_rdtsc() }, Relaxed);
            if berry_sched::current_task_ptr().is_null() {
                TICK_CUR_NULL[cpu].fetch_add(1, Relaxed);
            } else {
                TICK_CUR_TASK[cpu].fetch_add(1, Relaxed);
            }
            // Mirror aarch64 timer::handle: a *fresh* full slice on every tick
            // (rearm_slice bypasses the only-earlier clamp — see HAL), so the
            // dispatch below can only pull the deadline earlier via arm_slice_cap.
            // SAFETY: IRQ context (IF=0) on this AP.
            unsafe { berry_hal_x86_64::timer::rearm_slice() };
            // This is a real per-CPU tick. With current==null the shared
            // scheduler only expires/rearms; with a running kernel task it
            // also performs the normal slice accounting and preemption.
            unsafe { berry_sched::scheduler_tick_entry_bare() };
        } else {
            // The AP LVT timer is masked until start_local_timer() in the shared
            // gate; a tick before the gate means the mask did not hold.
            EARLY_TIMER_TICKS.fetch_add(1, Relaxed);
        }
        return;
    }
    if vector == RESCHED_VECTOR {
        if !in_service(vector) { FAILED.store(true, Release); return; }
        write(EOI, 0);
        // Same contract as aarch64's SGI slot: CPU0 takes the immediate
        // reschedule arm (on_sgi_resched — the frame is unused there), an AP
        // early-returns inside it and dispatches via park_recheck once the
        // interrupted hlt resumes. Before this the BSP only EOId and waited
        // for the next 10 ms PIT tick to notice a newly runnable task.
        if SHARED_GATE.load(Acquire) {
            let mut frame = berry_hal_x86_64::trap::TrapFrame { rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0 };
            // SAFETY: IRQ context (IF=0) on this CPU's own kernel stack; the
            // function only reads cpu_id() and the runqueue.
            unsafe { berry_sched::on_sgi_resched(&mut frame) };
        }
        return;
    }
    if vector == TLB_VECTOR {
        if !in_service(vector) { FAILED.store(true, Release); return; }
        write(EOI, 0);
        // S-4 收端：EOI 之后、任何调度调用之前完成本地全量失效并确认失效前
        // 读到的那一代请求。无请求时只做防御性失效，不推进完成线。
        berry_hal_x86_64::tlbshoot::irq_ack();
        return;
    }
    // Probe vectors use their exact IDT entry. The old ISR-bit inference was
    // racy when a timer or reschedule vector was pending at the same time.
    let active = in_service(vector);
    write(EOI, 0);
    if !active || in_service(vector) {
        FAILED.store(true, Release);
        return;
    }
    if vector == runq::BELL {
        let cpu = SLOTS[id as usize].load(Acquire) as usize;
        if SHARED_GATE.load(Acquire) {
            let _ = cpu;
        } else if cpu == 0 || !on_stack(cpu, rsp()) || !runq::notify(cpu) {
            FAILED.store(true, Release);
        }
        return;
    }
    let token = REQUEST.load(Acquire);
    let cpu = (token >> 8) as usize;
    let round = token & 255;
    if cpu == 0 || cpu >= AP.len() || !(1..=ROUNDS).contains(&round) {
        FAILED.store(true, Release);
        return;
    }
    if vector == PONG && id == bsp {
        if RESPONSE.load(Acquire) != token || AP[cpu].pong.fetch_add(1, AcqRel) != round - 1 {
            FAILED.store(true, Release);
        }
    } else if vector == PING && id != bsp {
        if SLOTS[id as usize].load(Acquire) as usize != cpu
            || !on_stack(cpu, rsp())
            || AP[cpu].ping.fetch_add(1, AcqRel) != round - 1
        {
            FAILED.store(true, Release);
            return;
        }
        RESPONSE.store(token, Release);
        if !send(bsp, 0x4000 | PONG) {
            FAILED.store(true, Release);
        }
    } else {
        FAILED.store(true, Release);
    }
}

/// The private PAR probe deliberately ends before this point. Once the BSP
/// publishes the topology and opens the shared gate, every AP leaves the
/// private FIFO dispatcher and enters the same `park_recheck` contract used by
/// the ARM64 scheduler. Per-CPU TSS/rsp0, LAPIC mapping and TLB shootdown are
/// in place by then, so the AP also opens EFER.SCE here and may run the
/// explicitly injected user-mode probe task (`X86 AP-USER ok`).
pub(super) fn shared_secondary_main(cpu: usize) -> ! {
    if cpu == 0 || !SHARED_GATE.load(Acquire) { crate::x86_halt(); }
    // User-mode AP gate: the per-CPU TSS/rsp0, isolated-L4 LAPIC mapping and
    // TLB shootdown are all in place, so this AP may now take SYSCALL from
    // CPL3. publish_syscall_msrs() already wrote STAR/LSTAR/FMASK in ap_entry;
    // only EFER.SCE remains. Any SYSCALL before this point would have #UD'd.
    super::enable_sce();
    start_local_timer();
    SHARED_READY.fetch_or(1 << cpu, AcqRel);
    loop {
        // SAFETY: the AP is in its own park stack and the shared gate has
        // published topology before this function becomes reachable.
        unsafe { berry_sched::park_recheck(); }
        // TEO 对齐（与 aarch64 副核环同链）：期望空闲窗 = 退避探针时距（未武装 → u64::MAX）；
        // `park_idle_depth` 选态并记 last_cstate；`idle_wait` 在 x86 无 PSCI → 走 WFI 钩子
        //（hlt）；唤醒后 `park_idle_wake` 喂退避 EWMA。此前裸 `sti; hlt` 不选态不记账——
        // AP 的 cstate 遥测恒 0、退避统计缺 AP 侧样本。
        unsafe { asm!("sti", options(nostack)) };
        let expected_ns = berry_sched::park_idle_streak_ns();
        let depth = berry_sched::park_idle_depth(expected_ns);
        let before_vct = berry_hal_x86_64::timer::cntvct();
        let after_vct = unsafe { berry_sched::util::idle_wait(depth) };
        let measured_ns = berry_hal_x86_64::timer::ticks_to_ns(after_vct.saturating_sub(before_vct));
        let non_timer_irq = expected_ns == u64::MAX || measured_ns < expected_ns / 2;
        berry_sched::park_idle_wake(measured_ns, expected_ns, non_timer_irq);
    }
}

extern "C" fn shared_kernel_probe_task(arg: usize) -> ! {
    if arg >= SHARED_TASK_STEPS.len() { berry_sched::exit_current(); }
    for _ in 0..64 {
        SHARED_TASK_STEPS[arg].fetch_add(1, Relaxed);
        core::hint::spin_loop();
    }
    berry_sched::exit_current()
}

/// Publish the persistent APIC→logical map and enter the architecture-
/// independent SMP scheduler only after the legacy selfcheck and private PAR
/// probe have passed.
pub(super) fn shared_smp_enable() -> Result<(), &'static str> {
    let n = CPU_COUNT.load(Acquire) as usize;
    if n == 1 {
        // 单核不走 SMP 层（无 ONLINE_MASK/IPI/探针链），但 EM 不是 SMP 专属——单核真机
        // （嵌入式 x86）要调频，`dvfs_evaluate_cpu` 在 `em_domain_summary` None 时 return。
        // 此前单核零 EM = 永不调频（探针链在 SMP early return 之后，从未覆盖到）。
        return x86_capacity_model(1);
    }
    if n == 0 { return Ok(()); }
    let mask = smp::cpu_mask_for_count(n);
    ONLINE_MASK.store(mask, Release);
    berry_hal_x86_64::smp::set_topology_hook(Some(topology_hook));
    berry_sched::topo_smp_online();
    berry_sched::tier_init();
    berry_hal_x86_64::gic::set_ipi_hook(Some(send_sgi));
    // S-4：本地全量失效钩子必须在第一枚 SGI #2 可能到达之前登记。
    berry_hal_x86_64::tlbshoot::set_flush_hook(Some(super::x86_flush_local_all));
    SHARED_GATE.store(true, Release);
    for cpu in 1..n {
        if !send_logical(cpu, runq::BELL) { return Err("shared SMP gate IPI failed"); }
    }
    let wanted = mask & !1;
    if !wait(|| PRIVATE_IDLE_SEEN.load(Acquire) & wanted == wanted) {
        return Err("private PAR AP did not return to idle");
    }
    if !wait(|| SHARED_READY.load(Acquire) & wanted == wanted) {
        return Err("shared SMP AP park gate timeout");
    }
    if !wait(|| {
        let mut bits = wanted;
        while bits != 0 {
            let cpu = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if SHARED_TICKS[cpu].load(Acquire) == 0 { return false; }
        }
        true
    }) {
        return Err("shared SMP AP timer timeout");
    }
    let task_cpu = n - 1;
    if !berry_sched::spawn_kernel_on_cpu(shared_kernel_probe_task, task_cpu,
                                         b"x86-shared-kernel", task_cpu) {
        return Err("shared SMP direct AP enqueue failed");
    }
    if !wait(|| SHARED_TASK_STEPS[task_cpu].load(Acquire) == 64) {
        return Err("shared SMP AP task did not run");
    }
    serial_puts(b"X86 SHARED-SMP ok mask=0x");
    put_hex32(mask);
    serial_puts(b" ready=0x");
    put_hex32(SHARED_READY.load(Acquire));
    serial_puts(b" ticks=");
    let mut bits = wanted;
    let mut total = 0;
    while bits != 0 {
        let cpu = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        total += SHARED_TICKS[cpu].load(Acquire);
    }
    put_dec(total);
    serial_puts(b" task_cpu="); put_dec(task_cpu as u32);
    serial_puts(b" task_steps="); put_dec(SHARED_TASK_STEPS[task_cpu].load(Acquire));
    serial_puts(b"\n");
    hook_trace(b"after-shared-smp");
    // S-4 实证：从 BSP 广播一轮击落，等全部 AP 回执；逐核回执计数必须推进。
    let mut acks_before = [0u32; smp::MAX_CPUS];
    for (cpu, slot) in acks_before.iter_mut().enumerate().take(n) {
        *slot = berry_hal_x86_64::tlbshoot::ack_count(cpu);
    }
    berry_hal_x86_64::tlbshoot::broadcast();
    berry_hal_x86_64::tlbshoot::sched_exit_check();
    hook_trace(b"after-broadcast");
    let mut acked = 0u32;
    for cpu in 1..n {
        if berry_hal_x86_64::tlbshoot::ack_count(cpu) > acks_before[cpu] { acked += 1; }
    }
    // `ack_count` (batch counter) publishes one step after the ticket inside
    // `service()`; under TCG load the BSP can observe the stale batch count
    // even though `sched_exit_check` already saw the ticket covered. Treat the
    // covered tickets as the completion line and the batch counters as evidence.
    if acked != (n - 1) as u32 && berry_hal_x86_64::tlbshoot::last_broadcast_covered() {
        acked = (n - 1) as u32;
    }
    if acked != (n - 1) as u32 {
        return Err("TLB shootdown AP ack missing");
    }
    serial_puts(b"X86 TLBSHOOT ok aps="); put_dec(acked);
    serial_puts(b" tx="); put_dec(berry_hal_x86_64::tlbshoot::tx_count());
    serial_puts(b"\n");
    hook_trace(b"after-tlbshoot");
    x86_ap_user_probe(task_cpu, n)?;
    Ok(())
}

/// x86 shared SMP 切片 3：在最高逻辑核上跑一个**真实用户态任务**。它经
/// `x86_user_trampoline` → iretq 进 CPL3，做 64 轮 `SYS_AP_USER_PROBE`（每轮
/// SYSCALL → `syscall_entry` 按本核 TSS.rsp0 换栈 → dispatch → sysretq），
/// 再 `DONE` 经 `exit_current_with` 切回本 AP 的 park 态。证据：64 轮全部由
/// AP 处理（BSP 轮次恒 0）、退出码 64。
fn x86_ap_user_probe(cpu: usize, n: usize) -> Result<(), &'static str> {
    // Wait for every AP to have passed enable_sce() (it runs before READY is
    // published, so READY already implies it; re-read for clarity).
    if SHARED_READY.load(Acquire) & (1 << cpu) == 0 {
        return Err("AP user probe: target not ready");
    }
    // The PVH selfcheck copied the whole .usrprog payload to USER_CODE_VA
    // (sys_roundtrip_payload), so the probe's user VA is its offset inside
    // that payload — not its link-time address next to .text.
    let offset = addr_of!(super::ap_user_probe_start) as usize - addr_of!(super::user_prog_start) as usize;
    let code0 = 0x20_0000usize;
    let entry = code0 + offset;
    let entry_page = entry & !0xFFF;
    let mut pages = [code0, 0];
    if entry_page != code0 {
        pages[1] = entry_page;
    }
    let sp = 0x33_0000usize;
    hook_trace(b"user-entry");
    let l4 = super::x86_new_isolated_user_l4(pages.into_iter().filter(|p| *p != 0), sp, &[]);
    hook_trace(b"user-after-l4");
    serial_puts(b"X86 HOOK l4_pa=0x");
    super::put_hex64(l4 as u64);
    serial_puts(b" hook_slot=0x");
    super::put_hex64(berry_hal_x86_64::smp::topology_hook_addr() as u64);
    serial_puts(b" kernel_end=0x");
    unsafe {
        extern "C" {
            static __kernel_end: u8;
        }
        super::put_hex64(core::ptr::addr_of!(__kernel_end) as u64);
    }
    serial_puts(b"\n");
    super::AP_USER_ROUNDS.store(0, Relaxed);
    super::AP_USER_BSP_ROUNDS.store(0, Relaxed);
    super::AP_USER_EXIT.store(0, Relaxed);
    // The DONE path (nr=2) only takes exit_current_with under SCHED_USER_ACTIVE.
    super::SCHED_USER_ACTIVE.store(1, Release);
    hook_trace(b"user-before-wait");
    // 目标核必须已 Online 且可调度：TLBSHOOT 之后立刻 spawn 会撞 AP 的相位窗（rq-check 走环
    // 拖慢 link/unlink 时确定性撞上，`enqueue failed`）——先等掩码位就位再 prepare+enqueue。
    if !wait(|| berry_sched::schedulable_cpu_mask() & (1u32 << cpu) != 0) {
        let (forced, raw, cid) = berry_hal_x86_64::smp::diag_online_masks();
        serial_puts(b"X86 AP-USER diag cpu=");
        put_dec(cpu as u32);
        serial_puts(b" static_mask=0x");
        put_hex32(ONLINE_MASK.load(Acquire));
        serial_puts(b" raw=0x");
        put_hex32(raw);
        serial_puts(b" forced=0x");
        put_hex32(forced);
        serial_puts(b" hook=");
        put_dec(cid / 1000);
        serial_puts(b"\n");
        return Err(if FAILED.load(Acquire) {
            "AP user probe: FAILED flag set while waiting target schedulable"
        } else {
            "AP user probe: target cpu never schedulable"
        });
    }
    let task = berry_sched::try_prepare_user(
        entry, 0, 0, [0; 4], sp, b"x86user-ap", l4, 0, 0, 0, 0, false,
    )
    .ok_or("AP user probe: prepare failed")?;
    // SAFETY: IRQ-masked by the caller's boot context; task not yet enqueued.
    if !unsafe { berry_sched::enqueue_user_on_cpu(task, cpu) } {
        return Err("AP user probe: enqueue failed");
    }
    if !wait(|| super::AP_USER_EXIT.load(Acquire) != 0) {
        return Err("AP user probe: task did not exit");
    }
    let rounds = super::AP_USER_ROUNDS.load(Acquire);
    let bsp = super::AP_USER_BSP_ROUNDS.load(Acquire);
    let code = super::AP_USER_EXIT.load(Acquire);
    if rounds != 64 || bsp != 0 || code != 64 {
        return Err("AP user probe: round/exit mismatch");
    }
    serial_puts(b"X86 AP-USER ok cpu=");
    put_dec(cpu as u32);
    serial_puts(b" rounds=");
    put_dec(rounds as u32);
    serial_puts(b" bsp=");
    put_dec(bsp as u32);
    serial_puts(b" exit=");
    put_dec(code as u32);
    serial_puts(b"\n");
    x86_ap_route_probe(n)?;
    if !register_smt_peers(n) {
        return Err("SMT peer registration rejected");
    }
    x86_capacity_model(n)?;
    x86_smt_contention_probe(n)?;
    x86_wake_boost_probe(n)?;
    x86_user_launch_boost_probe()?;
    x86_steal_boost_probe()?;
    x86_wake_affinity_probe()?;
    x86_ap_preempt_probe(n)?;
    x86_unmap_deliver_probe(n)?;
    x86_ap_oneshot_probe(n)?;
    x86_idle_backoff_probe(n)?;
    Ok(())
}

/// x86 shared SMP 切片 4：生产 `place()` 路由。单任务闭环通过后置
/// `user_ap_capable(true)`，再 spawn `3*(n-1)` 个 `spread=true, pinned=0` 的用户
/// 任务**不指定核**（`enqueue_user_routed` → `place()`），任务数 `min(3*(n-1), 24)`
/// （大核数下路由面早已充分，避免 32 核 93 张 L4 拖长 boot 与 trace）。律⑤「本核优先 + 深度
/// 失衡 K=2」是**负载均衡**而非全覆盖：BSP 队列排空后后续 spawn 会合法回流
/// CPU0，所以这里断言的是路由面真打开了——至少一个任务离开 CPU0、离开的那些
/// 落在真实 AP 上、全部退出；BSP 轮次可非零。每个 AP 的覆盖数只作证据打印。
fn x86_ap_route_probe(n: usize) -> Result<(), &'static str> {
    berry_hal_x86_64::smp::set_user_ap_capable(true);
    for slot in super::AP_ROUTE_CPU_SEEN.iter() {
        slot.store(0, Relaxed);
    }
    super::AP_ROUTE_EXITED.store(0, Relaxed);
    super::AP_ROUTE_BSP_ROUNDS.store(0, Relaxed);
    let offset = addr_of!(super::ap_route_probe_start) as usize - addr_of!(super::user_prog_start) as usize;
    let code0 = 0x20_0000usize;
    let entry = code0 + offset;
    let entry_page = entry & !0xFFF;
    let total = (3 * (n - 1)).min(24);
    let mut bad_target = false;
    // The DONE path (nr=2) only takes exit_current_with under SCHED_USER_ACTIVE.
    super::SCHED_USER_ACTIVE.store(total, Release);
    // Spawn the whole batch with IRQs masked: place() reads live RQ lengths, and
    // if the BSP timer preempts between spawns the first tasks may already have
    // exited, letting later ones legitimately fall back to CPU0 (K=2 overflow
    // never triggers). Masking makes the routing evidence deterministic.
    let flags = super::x86_irq_save();
    for i in 0..total {
        let sp = 0x33_0000usize + (i + 1) * 0x1000;
        let mut pages = [code0, 0];
        if entry_page != code0 {
            pages[1] = entry_page;
        }
        let l4 = super::x86_new_isolated_user_l4(pages.into_iter().filter(|p| *p != 0), sp, &[]);
        let task = berry_sched::try_prepare_user(
            entry, 0, 0, [0; 4], sp, b"x86user-ap-route", l4, 0, i + 1, 0, 0, true,
        )
        .ok_or("AP route probe: prepare failed")?;
        // SAFETY: boot context, IRQ-masked by the caller; task not yet enqueued.
        let cpu = unsafe { berry_sched::enqueue_user_routed(task) };
        if cpu != 0 {
            if cpu >= n {
                bad_target = true;
            }
        }
    }
    super::x86_irq_restore(flags);
    if bad_target {
        return Err("AP route probe: place() chose an offline CPU");
    }
    if !wait_long(|| super::AP_ROUTE_EXITED.load(Acquire) == total) {
        return Err("AP route probe: tasks did not all exit");
    }
    // Count by *servicing* CPU, not by place()'s enqueue target: an idle AP
    // may steal a task that place() left on the BSP (park_recheck's steal
    // probe), and a task placed on an AP may in principle run nowhere else.
    // The enqueue target is intent; the per-task bitmap is fact.
    let mut left_bsp = 0usize;
    let mut union = 0u32;
    for slot in super::AP_ROUTE_CPU_SEEN.iter().take(total) {
        let m = slot.load(Acquire);
        union |= m;
        if m & !1 != 0 {
            left_bsp += 1;
        }
    }
    let mut aps_covered = 0u32;
    for cpu in 1..n {
        if super::AP_ROUTE_CPU_SEEN.iter().any(|s| s.load(Acquire) & (1 << cpu) != 0) {
            aps_covered += 1;
        }
    }
    let bsp = super::AP_ROUTE_BSP_ROUNDS.load(Acquire);
    // cpu_mask_for_count saturates at 32 bits; `1u32 << 32` would wrap to 1.
    let online = smp::cpu_mask_for_count(n);
    if left_bsp == 0 {
        return Err("AP route probe: every task was serviced only on CPU0");
    }
    if union & !online != 0 || aps_covered == 0 {
        return Err("AP route probe: off-BSP tasks were not serviced on a real AP");
    }
    serial_puts(b"X86 AP-ROUTE ok tasks=");
    put_dec(total as u32);
    serial_puts(b" left_bsp=");
    put_dec(left_bsp as u32);
    serial_puts(b" aps_covered=");
    put_dec(aps_covered);
    serial_puts(b" bsp_rounds=");
    put_dec(bsp as u32);
    serial_puts(b"\n");
    Ok(())
}
/// 并行核（SMT）注册：按每个 cpu 自己存的 `core_key`（CPUID 0x1f/0xB 核键，AP 上线时自报、BSP 在
/// SMP 探测前自报）分组，同键 = 同物理核的超线程 → `boot_smt_peers`。此前 x86 **从未**向调度器注册
/// SMT 兄弟（`boot_smt_peers` 只有 aarch64 ktest 调），`pick` 的 SMT 互斥与兄弟容量口径在超线程
/// 机器上一直是死的——threads=2 的矩阵配置跑了几个月都没暴露（探针只验落点）。打印
/// `X86 SMT peers registered threads=N`（探针：threads>1 必有、threads=1 必无）。
fn register_smt_peers(n: usize) -> bool {
    let mut groups: [(u32, u32); 32] = [(0, 0); 32]; // (key, member mask)
    let mut ng = 0usize;
    for c in 0..n.min(32) {
        let key = AP[c].core_key.load(Acquire);
        if key == u32::MAX {
            // 没自报过核键的核（理论不该发生）：独占一组，不当兄弟。
            groups[ng] = (u32::MAX ^ (c as u32), 1u32 << c);
            ng += 1;
            continue;
        }
        match groups[..ng].iter().position(|&(k, _)| k == key) {
            Some(i) => groups[i].1 |= 1u32 << c,
            None => {
                groups[ng] = (key, 1u32 << c);
                ng += 1;
            }
        }
    }
    let mut peers = [0u32; 32];
    let mut threads = 0u32;
    for &(k, m) in &groups[..ng] {
        if k == u32::MAX { continue; }
        threads = threads.max(m.count_ones());
        let mut bits = m;
        while bits != 0 {
            let c = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            peers[c] = m & !(1u32 << c);
        }
    }
    let ok = unsafe { berry_sched::sched::boot_smt_peers(&peers[..n.min(32)]) };
    if !ok {
        return false;
    }
    if threads > 1 {
        serial_puts(b"X86 SMT peers registered threads=");
        put_dec(threads);
        serial_puts(b"\n");
    }
    true
}
/// SMT 互斥的行为级验证：`pick` 本身不查 SMT，互斥在 `TimeoutBatch::sample()` 的 `occupied`
/// （= 收割目标 ∪ 队列非空核）判定里。在一对**都是 AP** 的兄弟 (a,b) 上放两个有界忙任务到 a
/// （一个跑、一个排队 → `peer_load≠0`），经 `timeout_batch_idle_kt()` 采样候选：注册 SMT 时 b 必须
/// 不在候选、临时注销 SMT 再采样 b 必须回到候选（A/B 对照——否则 b 可能只是因自身 util 被排除），
/// 最后恢复真实兄弟表。只取两个都是 AP 的兄弟对：b 若是 BSP（正跑着本探针）会被自身 util 排除。
extern "C" fn smt_spin_task(_: usize) -> ! {
    let hz = berry_hal_x86_64::timer::cntfrq().max(1);
    let t0 = berry_hal_x86_64::timer::cntvct();
    while berry_hal_x86_64::timer::cntvct().wrapping_sub(t0) < hz / 5 {}
    berry_sched::exit_current()
}
fn x86_smt_contention_probe(n: usize) -> Result<(), &'static str> {
    let threads = n.min(32).saturating_sub(1).max(1);
    let _ = threads;
    let mut pair = None;
    for a in 1..n.min(32) {
        let sib = berry_sched::sched::smt_siblings(a);
        let b = sib.trailing_zeros() as usize;
        if sib != 0 && b >= 1 {
            pair = Some((a, b));
            break;
        }
    }
    let Some((a, b)) = pair else { return Ok(()) };
    let flags = super::x86_irq_save();
    if !berry_sched::spawn_kernel_on_cpu(smt_spin_task, 0, b"x86-smt-spin", a) {
        super::x86_irq_restore(flags);
        return Err("SMT contention probe: spinner spawn failed");
    }
    if !berry_sched::spawn_kernel_on_cpu(smt_spin_task, 0, b"x86-smt-spin2", a) {
        super::x86_irq_restore(flags);
        return Err("SMT contention probe: second spinner spawn failed");
    }
    super::x86_irq_restore(flags);
    if !wait_bounded(|| berry_sched::util::cpu_util(a) > 0, 2_000_000_000) {
        return Err("SMT contention probe: spinner never ran");
    }
    let idle_smt = berry_sched::timeout_batch_idle_kt();
    // 临时注销 SMT（空表 = 无兄弟），再采样；最后恢复真实兄弟表。
    let saved: [u32; 32] = core::array::from_fn(|c| if c < n.min(32) { berry_sched::sched::smt_siblings(c) | (1u32 << c) } else { 0 });
    let _ = unsafe { berry_sched::sched::boot_smt_peers(&[0u32; 32]) };
    let idle_nosmt = berry_sched::timeout_batch_idle_kt();
    let _ = unsafe { berry_sched::sched::boot_smt_peers(&saved) };
    serial_puts(b"X86 SMT-CONTENTION a=");
    put_dec(a as u32);
    serial_puts(b" b=");
    put_dec(b as u32);
    serial_puts(b" idle_smt=0x");
    put_hex32(idle_smt);
    serial_puts(b" idle_nosmt=0x");
    put_hex32(idle_nosmt);
    serial_puts(b"\n");
    if idle_smt & (1u32 << b) != 0 {
        return Err("SMT contention probe: registered SMT sibling must drop out of idle candidates");
    }
    if idle_nosmt & (1u32 << b) == 0 {
        return Err("SMT contention probe: control (no SMT) should keep the sibling as candidate");
    }
    serial_puts(b"X86 SMT-CONTENTION ok a=");
    put_dec(a as u32);
    serial_puts(b" b=");
    put_dec(b as u32);
    serial_puts(b"\n");
    let _ = n;
    Ok(())
}
/// 唤醒 boost（"该爆发时爆发"）的 x86 侧挂点证据：交互意图任务的**超时唤醒**（`expire_timeouts`）
/// 与**首次入队/启动**（`enqueue_new_with_launch_boost`）都把目标核需求地板抬到 800；
/// UTILITY 意图任务两处都不抬（对照）；LATENCY_CRITICAL 两处都抬（lc=1/1）。
static BOOST_WOKE: AtomicU32 = AtomicU32::new(0);
extern "C" fn boost_sleeper_task(_: usize) -> ! {
    let hz = berry_hal_x86_64::timer::cntfrq().max(1);
    let _ = berry_sched::block_current(0, 0, berry_hal_x86_64::timer::cntvct().wrapping_add(hz / 4));
    // 观测点在被唤醒任务自己：醒来第一时间查本核（=唤醒落点）的 boost 窗口——BSP 的 hlt 片观测
    // 延迟在 TCG 下可能超过 60ms 窗口。1 = 窗口内醒来，2 = 醒来时无 boost。
    let active = berry_sched::wake_boost_active(smp::cpu_id(), berry_sched::now_ns());
    BOOST_WOKE.store(if active { 1 } else { 2 }, Release);
    berry_sched::exit_current()
}
fn x86_wake_boost_probe(n: usize) -> Result<(), &'static str> {
    let any_boost = |now: u64| -> u32 {
        let mut m = 0u32;
        for c in 0..n.min(32) {
            if berry_sched::wake_boost_active(c, now) {
                m |= 1 << c;
            }
        }
        m
    };
    // 探针期临时把窗口放到 120 ms 上限：form 声明 120 Hz 时窗口 33 ms，TCG 下任务醒来→
    // 读到窗口的派发延迟在宿主负载下可超 33 ms（扩展矩阵偶发 int_hit=2）；探针钉的是
    // "登记链是否生效"，不是窗口长度——窗口长度由 ktest `test_wake_boost_frame_window` 钉。
    // 结束用 `set_wake_boost_window_ns_direct` 写回原值（见函数尾）。
    let saved_window = berry_sched::wake_boost_window_ns();
    berry_sched::set_wake_boost_window_ns_direct(u64::MAX);
    // 基线：此前探针的 boost 窗口都已过期（等 100 ms 再读）。
    wait_bounded(|| any_boost(berry_sched::now_ns()) == 0, 3_000_000_000);
    let base = any_boost(berry_sched::now_ns());
    if base != 0 {
        return Err("wake boost probe: baseline not quiet");
    }
    // 返回 (启动 boost, 超时唤醒 boost)。启动 boost 在 spawn 后立刻读（任务还在睡）——首次入队
    // 就是冷启动的第一跑；唤醒 boost 由任务醒来自观测。
    let run = |intent: u8, name: &'static [u8]| -> Result<(u32, u32), &'static str> {
        BOOST_WOKE.store(0, Release);
        // 上一轮的 boost 窗口（60ms）先过期——否则对照会把残留读成自己的启动 boost。
        if !wait_bounded(|| any_boost(berry_sched::now_ns()) == 0, 3_000_000_000) {
            return Err("wake boost probe: baseline not quiet between runs");
        }
        berry_sched::spawn_intent(boost_sleeper_task, 0, name, intent);
        let launch = u32::from(any_boost(berry_sched::now_ns()) != 0);
        // place() 可能落在 cpu0（BSP 正跑着本探针）：等待必须让出（hlt 片），否则 cpu0 队里的任务永远上不去。
        if !wait_yield(|| BOOST_WOKE.load(Acquire) != 0) {
            return Err("wake boost probe: sleeper never woke");
        }
        let v = BOOST_WOKE.load(Acquire);
        Ok((launch, u32::from(v == 1)))
    };
    let arms = || -> Result<(u32, u32, u32, u32, u32, u32), &'static str> {
        let (il, ih) = run(berry_sched::intent::INTENT_INTERACTIVE, b"x86-boost-int")?;
        let (ul, uh) = run(berry_sched::intent::INTENT_UTILITY, b"x86-boost-utl")?;
        // LC 臂：LATENCY_CRITICAL 也要 boost（profile uclamp_min=0——此前 slack=0 任务在低 OPP 跑首段）。
        let (ll, lh) = run(berry_sched::intent::INTENT_LATENCY_CRITICAL, b"x86-boost-lc")?;
        Ok((il, ih, ul, uh, ll, lh))
    };
    let arms = arms();
    // 无论成败都先恢复窗口（早退不得留 120 ms 宽窗）。
    berry_sched::set_wake_boost_window_ns_direct(saved_window);
    let (int_launch, int_hit, utl_launch, utl_hit, lc_launch, lc_hit) = arms?;
    serial_puts(b"X86 WAKE-BOOST int=");
    put_dec(int_hit);
    serial_puts(b" utility=");
    put_dec(utl_hit);
    serial_puts(b" launch=");
    put_dec(int_launch);
    serial_puts(b"/");
    put_dec(utl_launch);
    serial_puts(b" lc=");
    put_dec(lc_hit);
    serial_puts(b"/");
    put_dec(lc_launch);
    serial_puts(b"\n");
    let verdict = if int_hit != 1 || int_launch != 1 {
        Err("wake boost probe: interactive task must boost at launch and at timer wake")
    } else if utl_hit != 0 || utl_launch != 0 {
        Err("wake boost probe: utility-intent task must not boost (control)")
    } else if lc_hit != 1 || lc_launch != 1 {
        Err("wake boost probe: latency-critical task must boost (slack=0 cannot run its first stretch at low OPP)")
    } else {
        Ok(())
    };
    berry_sched::set_wake_boost_window_ns_direct(saved_window);
    verdict?;
    serial_puts(b"X86 WAKE-BOOST ok int=1 utility=0 launch=1/0 lc=1/1\n");
    Ok(())
}
/// 唤醒选核的亲和证据（`eas_wake_pick` 三条返回路径）：smp≥4 合成四档异构 → `asym` → **EAS v2 路径**。
/// 伪用户任务（ttbr0=1、spread=true、不入环）home=0：
/// - affinity=0（无约束）→ EAS 按偏好选（big/prime，≠ little）；
/// - affinity=只含 little（0x8）→ **必落 little**（EAS v2 偏好被硬约束覆盖——上轮漏的 ①）；
/// - affinity=不含 home 也不含 EAS 偏好（如 0x2）→ 必落 1（F4/home 都在亲和集内）。
extern "C" fn wake_aff_dummy(_: usize) -> ! {
    loop { core::hint::spin_loop(); }
}
fn x86_wake_affinity_probe() -> Result<(), &'static str> {
    let n = n_cpus();
    if n < 4 || !smp::par_enabled() {
        return Ok(());
    }
    let little = (n - 1) as u32; // 合成四档：cpu%4 → prime/big/mid/little，最后一核是 little
    let make = |affinity: u32| -> berry_sched::Task {
        let mut t = *berry_sched::Task::new_kernel_with_as(wake_aff_dummy, 0, b"x86wake-aff".as_slice(), 1, 0);
        t.spread = true;
        t.home_cpu = 0;
        t.affinity = affinity;
        t
    };
    let free = berry_sched::eas_wake_pick_kt(&make(0));
    let pinned = berry_sched::eas_wake_pick_kt(&make(1 << little));
    let two = berry_sched::eas_wake_pick_kt(&make(0b10));
    // 多核亲和集 {mid, little}（两核 → 不走 is_power_of_two 短路 → 真进 EAS v2）：采样集收窄后
    // EAS 只在 {mid, little} 内计价——空闲时选容量高的 mid（2），**绝不选 prime/big**。
    let mid = little - 1;
    let pair = berry_sched::eas_wake_pick_kt(&make((1 << little) | (1 << mid)));
    serial_puts(b"X86 WAKE-AFFINITY n=");
    put_dec(n as u32);
    serial_puts(b" little=");
    put_dec(little);
    serial_puts(b" free=");
    put_dec(free as u32);
    serial_puts(b" pinned=");
    put_dec(pinned as u32);
    serial_puts(b" two=");
    put_dec(two as u32);
    serial_puts(b" pair=");
    put_dec(pair as u32);
    serial_puts(b"\n");
    if pair != mid as usize && pair != little as usize {
        return Err("wake affinity: EAS v2 sampled outside the affinity mask");
    }
    if pinned as u32 != little {
        return Err("wake affinity: EAS v2 path must honour affinity (pinned to little)");
    }
    if two != 1 {
        return Err("wake affinity: home outside mask must be normalised into the mask");
    }
    if free as u32 == little {
        // 对照不强制 EAS 偏好非 little（取决于负载），只打诊断。
        serial_puts(b"  [wake-aff] control also picked little (load-dependent; not a failure)\n");
    }
    serial_puts(b"X86 WAKE-AFFINITY ok\n");
    Ok(())
}
/// 偷取探针：(stolen?1:0 | 0x100 没偷到) | boost(1/2) 低 8 位——AP 偷到后立刻读本核 boost。
static STEAL_BOOST_SEEN: [AtomicU32; 1] = [AtomicU32::new(0)];
/// AP 侧偷取者：从 cpu0 偷一个（生产 `park_recheck → try_steal_one(true)` 同路径），偷到后
/// **立刻**读本核 boost——"偷取 = 最终落位核 boost 登记"的直接证据（不依赖 TCG 下 AP 退避
/// 何时醒、被偷任务何时被派发）。
extern "C" fn steal_thief_task(_: usize) -> ! {
    let flags = super::x86_irq_save();
    let p = unsafe { berry_sched::try_steal_for_run_kt(0) };
    let now = berry_sched::now_ns();
    let boost = berry_sched::wake_boost_active(smp::cpu_id(), now);
    super::x86_irq_restore(flags);
    STEAL_BOOST_SEEN[0].store(if p == 0 { 0x100 } else if boost { 1 } else { 2 }, Release);
    berry_sched::exit_current()
}
/// 启动/唤醒 boost 的"最终落位核"律在**偷取**路径上的证据（无约束臂）+ CPU 亲和在 `place()`
/// 终检上的证据（钉核臂）。见 [`x86_steal_probe_arm`]。
fn x86_steal_boost_probe() -> Result<(), &'static str> {
    x86_steal_probe_arm(0, true, b"X86 STEAL-BOOST", None)?;
    // CPU 亲和（硬约束）：victim affinity=0b10（钉 cpu1）→ `place_inner` 候选集收窄为 {1}、终检
    // 不触发回退 → 入 **cpu1** 环（home_cpu=1），AP 正常跑掉。偷取位的亲和拒（cpu1 偷者偷不到
    // 钉 cpu0 的 victim）在本探针结构下**不可验**：钉 cpu0 的 EL0 victim 在 BSP 探针期永不被
    // 调度（BSP 是 boot 上下文、`wait_yield` 不 pick），会残留到下一个探针——那条律由
    // `balface::affinity_allows` 的 host 钉板 + `try_steal_one_from` 的内联同律保证。
    x86_steal_probe_arm(0b10, false, b"X86 STEAL-AFFINITY", Some(1))?;
    Ok(())
}
/// 偷取探针的一臂：`affinity` 写入 EL0 victim（0 = 无约束），`expect_stolen` = AP 偷者（cpu1，
/// 从 cpu0 偷）应偷到，`expect_home` = 入环后 home_cpu 应为（Some 时断言）。
fn x86_steal_probe_arm(affinity: u32, expect_stolen: bool, tag: &'static [u8], expect_home: Option<usize>) -> Result<(), &'static str> {
    if n_cpus() < 2 || !smp::par_enabled() {
        return Ok(());
    }
    let quiet = |now: u64| (0..n_cpus().min(32)).all(|c| !berry_sched::wake_boost_active(c, now));
    if !wait_yield(|| quiet(berry_sched::now_ns())) {
        return Err("steal probe: baseline not quiet");
    }
    STEAL_BOOST_SEEN[0].store(0, Release);
    // victim 必须是**用户任务**：`cross_cpu_eligible = spread && ttbr0 != 0`——内核任务恒 CPU0 不可偷。
    let offset = addr_of!(super::ap_launch_probe_start) as usize - addr_of!(super::user_prog_start) as usize;
    let code0 = 0x20_0000usize;
    let entry = code0 + offset;
    let entry_page = entry & !0xFFF;
    let mut pages = [code0, 0];
    if entry_page != code0 {
        pages[1] = entry_page;
    }
    let sp = 0x33_0000usize;
    super::SCHED_USER_ACTIVE.store(1, Release);
    let l4 = super::x86_new_isolated_user_l4(pages.into_iter().filter(|p| *p != 0), sp, &[]);
    let victim = berry_sched::try_prepare_user(entry, 0, 0, [0; 4], sp, b"x86user-launch", l4, 0, 0, 0, 0, true)
        .ok_or("steal probe: victim prepare failed")?;
    // SAFETY: victim 刚 prepare、未入环；IRQ 屏蔽窗。
    let vptr = victim as *mut berry_sched::Task;
    unsafe {
        (*vptr).intent_declared = berry_sched::INTENT_INTERACTIVE;
        (*vptr).intent_effective = berry_sched::INTENT_INTERACTIVE;
        (*vptr).affinity = affinity;
        berry_sched::enqueue_prepared_user(victim);
    }
    let home = unsafe { (*vptr).home_cpu } as usize;
    // BSP 全程 IRQ 屏蔽（含等待）：一旦恢复 IRQ，下一个 tick 就让 cpu0 本地出选把 victim 跑了。
    let flags = super::x86_irq_save();
    let thief_cpu = 1usize;
    if !berry_sched::spawn_kernel_on_cpu(steal_thief_task, 0, b"x86steal-thief", thief_cpu) {
        super::x86_irq_restore(flags);
        super::SCHED_USER_ACTIVE.store(0, Release);
        return Err("steal probe: thief spawn failed");
    }
    let reported = wait_bounded(|| STEAL_BOOST_SEEN[0].load(Acquire) != 0, 3_000_000_000);
    super::x86_irq_restore(flags);
    if !reported {
        super::SCHED_USER_ACTIVE.store(0, Release);
        return Err("steal probe: thief never reported");
    }
    let r = STEAL_BOOST_SEEN[0].load(Acquire);
    let stolen = r != 0x100;
    serial_puts(tag);
    serial_puts(b" home=");
    put_dec(home as u32);
    serial_puts(b" thief_cpu=");
    put_dec(thief_cpu as u32);
    serial_puts(b" affinity=0x");
    put_hex32(affinity);
    serial_puts(b" stolen=");
    put_dec(stolen as u32);
    serial_puts(b" boost=");
    put_dec(r & 0xff);
    serial_puts(b"\n");
    let verdict = if expect_home.is_some_and(|h| h != home) {
        Err("steal probe: affinity-pinned victim must be enqueued on its pinned CPU")
    } else if stolen != expect_stolen {
        Err(if expect_stolen {
            "steal probe: unconstrained victim should be stealable"
        } else {
            "steal probe: affinity-pinned victim must not be stolen by a CPU outside its mask"
        })
    } else if expect_stolen && (r & 0xff) != 1 {
        Err("steal probe: stolen interactive task has no boost on the stealing CPU")
    } else {
        Ok(())
    };
    // victim 收尾：等它退出（在 cpu1 环上由 AP 正常调度跑掉；ACTIVE 仍为 1 让其探针 syscall 走
    // 自检分派——先清则生产分派不认 69/2 号 → fatal）。超时只打诊断不算失败。
    let exited = wait_bounded(|| matches!(unsafe { (*vptr).state }, berry_sched::TaskState::Exited), 2_000_000_000);
    super::SCHED_USER_ACTIVE.store(0, Release);
    if !exited {
        serial_puts(b"  [steal] victim not exited: home=");
        put_dec(unsafe { (*vptr).home_cpu } as u32);
        serial_puts(b" state=");
        put_dec(match unsafe { (*vptr).state } {
            berry_sched::TaskState::Ready => 1,
            berry_sched::TaskState::Running => 2,
            _ => 9,
        });
        serial_puts(b"\n");
    }
    verdict?;
    serial_puts(tag);
    serial_puts(b" ok\n");
    Ok(())
}
/// 启动 boost 的**生产用户线程路径**：`try_prepare_user` → `enqueue_prepared_user`（`place()` +
/// `enqueue_new_with_launch_boost`）。EL0 入口立刻 syscall，内核在首个 syscall 边界采样本核
/// boost 窗口：INTERACTIVE 线程须为 1，UTILITY 对照须为 2。内核任务探针（上一函数）钉的是
/// seam；这里钉的是 ABI 声明 intent 的用户线程真正吃到启动爆发。
fn x86_user_launch_boost_probe() -> Result<(), &'static str> {
    let offset = addr_of!(super::ap_launch_probe_start) as usize - addr_of!(super::user_prog_start) as usize;
    let code0 = 0x20_0000usize;
    let entry = code0 + offset;
    let entry_page = entry & !0xFFF;
    let mut pages = [code0, 0];
    if entry_page != code0 {
        pages[1] = entry_page;
    }
    let sp = 0x33_0000usize;
    let run = |name: &'static [u8], intent: u8| -> Result<usize, &'static str> {
        // 上一轮的 boost 窗口先过期，对照臂不读残留。
        let probe_cpus = n_cpus();
        let quiet = |now: u64| {
            (0..probe_cpus.min(32)).all(|c| !berry_sched::wake_boost_active(c, now))
        };
        if !wait_yield(|| quiet(berry_sched::now_ns())) {
            return Err("user launch probe: baseline not quiet");
        }
        super::LAUNCH_BOOST_SEEN.store(0, Release);
        super::LAUNCH_BOOST_AT_ENQUEUE.store(0, Release);
        super::AP_USER_EXIT.store(0, Release);
        super::SCHED_USER_ACTIVE.store(1, Release);
        let l4 = super::x86_new_isolated_user_l4(pages.into_iter().filter(|p| *p != 0), sp, &[]);
        let flags = super::x86_irq_save();
        let task = berry_sched::try_prepare_user(entry, 0, 0, [0; 4], sp, name, l4, 0, 0, 0, 0, false)
            .ok_or("user launch probe: prepare failed")?;
        // 等价 apply_sched_attr_to_task：入环前落 intent（生产写面同序）。
        // SAFETY: task 刚 prepare、未入环；IRQ 屏蔽窗。
        unsafe {
            let t = task as *mut berry_sched::Task;
            (*t).intent_declared = intent;
            (*t).intent_effective = intent;
            // SAFETY: 同上；生产路由（place() + 启动 boost）。
            berry_sched::enqueue_prepared_user(task);
        }
        // 入队后立刻读（与内核任务探针同口径——不等任务跑）。
        let at_enqueue = (0..probe_cpus.min(32)).any(|c| berry_sched::wake_boost_active(c, berry_sched::now_ns()));
        super::LAUNCH_BOOST_AT_ENQUEUE.store(if at_enqueue { 1 } else { 2 }, Release);
        super::x86_irq_restore(flags);
        if !wait_yield(|| super::LAUNCH_BOOST_SEEN.load(Acquire) != 0) {
            return Err("user launch probe: first syscall never reached");
        }
        Ok(super::LAUNCH_BOOST_SEEN.load(Acquire) + 10 * super::LAUNCH_BOOST_AT_ENQUEUE.load(Acquire))
    };
    let ia = run(b"x86user-launch", berry_sched::INTENT_INTERACTIVE)?;
    let ut = run(b"x86user-launch", berry_sched::INTENT_UTILITY)?;
    super::SCHED_USER_ACTIVE.store(0, Release);
    serial_puts(b"X86 USER-LAUNCH-BOOST ia(enqueue*10+syscall)=");
    put_dec(ia as u32);
    serial_puts(b" utility=");
    put_dec(ut as u32);
    serial_puts(b"\n");
    if ia / 10 != 1 {
        return Err("user launch probe: interactive user thread did not get launch boost at enqueue");
    }
    if ut / 10 != 2 {
        return Err("user launch probe: utility user thread must not get launch boost (control)");
    }
    serial_puts(b"X86 USER-LAUNCH-BOOST ok ia=1x utility=2x\n");
    Ok(())
}
fn x86_capacity_model(n: usize) -> Result<(), &'static str> {
    if n == 0 {
        return Ok(());
    }
    if n == 1 {
        // 单核也要有 EM：`dvfs_evaluate_cpu` 在 `em_domain_summary` None 时直接 return——
        // 零注册 = 单核 x86（嵌入式 Atom 一类）永不调频。注册单域对称三点 EM（容量 1024、
        // OPP 与 big 列同数）；QEMU 下 `qemu_default_uncapped → fmax` 零漂，真机单核才有
        // boost 地板→OPP 的映射面。capacity 由 `set_cpu_capacity(0, 1024)` 同步。
        type P = berry_sched::em::EmPoint;
        let single = [
            P { freq_khz: 600_000, power_mw: 20, capacity: 500 },
            P { freq_khz: 1_200_000, power_mw: 45, capacity: 800 },
            P { freq_khz: 2_000_000, power_mw: 90, capacity: 1024 },
        ];
        berry_hal_x86_64::smp::set_cpu_capacity(0, single[2].capacity);
        if !berry_sched::em::em_register(0, 1, &single) {
            return Err("capacity model: single-core EM registration rejected");
        }
        if berry_hal_x86_64::smp::cpu_capacity(0) != single[2].capacity {
            return Err("capacity model: capacity not read back on cpu 0");
        }
        // EM 注册后重投影：`sched::init` 时的 caps 快照在零 EM 下拍的（`max_cpu_capacity=0`）；
        // n=1 的 `classify_cpu` 不看 cap 所以分级恰好对，但快照本身是错的。与多核路径
        // （EM 注册 → tier_init）同序。
        berry_sched::tier_init();
        serial_puts(b"X86 CAP-MODEL src=single\n");
        return Ok(());
    }
    // Hardware source first: CPUID 0x1a hybrid core type (per-core reporting
    // needs every core to CPUID itself — slice 6; a zero here means "absent").
    let hw_src = __cpuid(0).eax >= 0x1a && (__cpuid(0x1a).eax >> 24) != 0;
    if hw_src {
        serial_puts(b"X86 CAP-MODEL src=cpuid1a\n");
        return Ok(());
    }
    // Synthetic tiers, real-world magnitudes so `tier_from_max_cap` (≤460 Little / ≤700 Mid /
    // ≤920 Big / else Prime) maps them exactly. Tiers are assigned per **physical core** (SMT
    // siblings share a core, so they must share a tier — a cpu%k split would put two hyperthreads
    // of one core into "prime" and "big", which is physically meaningless and would let EAS stack
    // a 900-util task on the "big" sibling of a busy "prime" core):
    //   cores≥4: core_rank%4 → 0 prime 1024 / 1 big 900 / 2 mid 640 / 3 little 442   (four tiers)
    //   cores==3: core_rank%3 → 0 big 900 / 1 mid 640 / 2 little 442                 (three tiers)
    //   cores<3:  even cpu big 1024 / odd little 640                                (legacy two-tier form)
    // The EM face models four tiers (ClusterTier::Little/Mid/Big/Prime, EM_DOMAINS_MAX=4).
    type P = berry_sched::em::EmPoint;
    const fn pts(a: P, b: P, c: P) -> [P; 3] {
        [a, b, c]
    }
    // Physical core id per cpu = smallest cpu of its sibling group; core_rank = order of first seen.
    let mut core_of = [usize::MAX; 32];
    let mut ncores = 0usize;
    for c in 0..n {
        let mut m = berry_sched::sched::smt_siblings(c) | (1u32 << c);
        let mut core = c;
        while m != 0 {
            core = core.min(m.trailing_zeros() as usize);
            m &= m - 1;
        }
        if core_of[core] == usize::MAX {
            core_of[core] = ncores;
            ncores += 1;
        }
        core_of[c] = core_of[core];
    }
    let rank = |c: usize| core_of[c.min(31)];
    // One physical core (any thread count): symmetric — a single domain at full capacity, no EAS
    // placement assertions (there is nowhere else to land). Printed in the two-tier form with an
    // empty little mask.
    let (masks, label, little_pts, big_pts, mid_pts, prime_pts): ([u32; 4], &str, [P; 3], [P; 3], [P; 3], [P; 3]) = if ncores == 1 {
        (
            [0, (0..n).fold(0u32, |m, c| m | (1 << c)), 0, 0],
            "",
            pts(
                P { freq_khz: 400_000, power_mw: 3, capacity: 300 },
                P { freq_khz: 800_000, power_mw: 9, capacity: 480 },
                P { freq_khz: 1_200_000, power_mw: 22, capacity: 640 },
            ),
            pts(
                P { freq_khz: 600_000, power_mw: 20, capacity: 500 },
                P { freq_khz: 1_200_000, power_mw: 45, capacity: 800 },
                P { freq_khz: 2_000_000, power_mw: 90, capacity: 1024 },
            ),
            pts(P { freq_khz: 0, power_mw: 0, capacity: 0 }, P { freq_khz: 0, power_mw: 0, capacity: 0 }, P { freq_khz: 0, power_mw: 0, capacity: 0 }),
            pts(P { freq_khz: 0, power_mw: 0, capacity: 0 }, P { freq_khz: 0, power_mw: 0, capacity: 0 }, P { freq_khz: 0, power_mw: 0, capacity: 0 }),
        )
    } else if ncores >= 4 {
        (
            [
                (0..n).filter(|c| rank(*c) % 4 == 3).fold(0u32, |m, c| m | (1 << c)), // little
                (0..n).filter(|c| rank(*c) % 4 == 1).fold(0u32, |m, c| m | (1 << c)), // big
                (0..n).filter(|c| rank(*c) % 4 == 2).fold(0u32, |m, c| m | (1 << c)), // mid
                (0..n).filter(|c| rank(*c) % 4 == 0).fold(0u32, |m, c| m | (1 << c)), // prime
            ],
            " tiers=4",
            pts(
                P { freq_khz: 300_000, power_mw: 2, capacity: 220 },
                P { freq_khz: 600_000, power_mw: 5, capacity: 340 },
                P { freq_khz: 900_000, power_mw: 10, capacity: 442 },
            ),
            pts(
                P { freq_khz: 600_000, power_mw: 28, capacity: 450 },
                P { freq_khz: 1_200_000, power_mw: 42, capacity: 760 },
                P { freq_khz: 1_800_000, power_mw: 70, capacity: 900 },
            ),
            pts(
                P { freq_khz: 400_000, power_mw: 3, capacity: 300 },
                P { freq_khz: 800_000, power_mw: 9, capacity: 480 },
                P { freq_khz: 1_200_000, power_mw: 22, capacity: 640 },
            ),
            pts(
                P { freq_khz: 800_000, power_mw: 40, capacity: 600 },
                P { freq_khz: 1_600_000, power_mw: 95, capacity: 900 },
                P { freq_khz: 2_400_000, power_mw: 160, capacity: 1024 },
            ),
        )
    } else if ncores == 3 {
        (
            [
                (0..n).filter(|c| rank(*c) % 3 == 2).fold(0u32, |m, c| m | (1 << c)), // little
                (0..n).filter(|c| rank(*c) % 3 == 0).fold(0u32, |m, c| m | (1 << c)), // big
                (0..n).filter(|c| rank(*c) % 3 == 1).fold(0u32, |m, c| m | (1 << c)), // mid
                0,
            ],
            " tiers=3",
            pts(
                P { freq_khz: 300_000, power_mw: 2, capacity: 220 },
                P { freq_khz: 600_000, power_mw: 5, capacity: 340 },
                P { freq_khz: 900_000, power_mw: 10, capacity: 442 },
            ),
            pts(
                P { freq_khz: 600_000, power_mw: 28, capacity: 450 },
                P { freq_khz: 1_200_000, power_mw: 42, capacity: 760 },
                P { freq_khz: 1_800_000, power_mw: 70, capacity: 900 },
            ),
            pts(
                P { freq_khz: 400_000, power_mw: 3, capacity: 300 },
                P { freq_khz: 800_000, power_mw: 9, capacity: 480 },
                P { freq_khz: 1_200_000, power_mw: 22, capacity: 640 },
            ),
            pts(P { freq_khz: 0, power_mw: 0, capacity: 0 }, P { freq_khz: 0, power_mw: 0, capacity: 0 }, P { freq_khz: 0, power_mw: 0, capacity: 0 }),
        )
    } else {
        (
            [
                (0..n).filter(|c| rank(*c) % 2 == 1).fold(0u32, |m, c| m | (1 << c)), // little (odd core)
                (0..n).filter(|c| rank(*c) % 2 == 0).fold(0u32, |m, c| m | (1 << c)), // big (even core)
                0,
                0,
            ],
            "",
            pts(
                P { freq_khz: 400_000, power_mw: 3, capacity: 300 },
                P { freq_khz: 800_000, power_mw: 9, capacity: 480 },
                P { freq_khz: 1_200_000, power_mw: 22, capacity: 640 },
            ),
            // Big-cluster points carry a realistic static floor (the old 8 mW @ 600 MHz made the
            // big core the cheapest home for a util-500 task — the three-tier probe caught it).
            pts(
                P { freq_khz: 600_000, power_mw: 20, capacity: 500 },
                P { freq_khz: 1_200_000, power_mw: 45, capacity: 800 },
                P { freq_khz: 2_000_000, power_mw: 90, capacity: 1024 },
            ),
            pts(P { freq_khz: 0, power_mw: 0, capacity: 0 }, P { freq_khz: 0, power_mw: 0, capacity: 0 }, P { freq_khz: 0, power_mw: 0, capacity: 0 }),
            pts(P { freq_khz: 0, power_mw: 0, capacity: 0 }, P { freq_khz: 0, power_mw: 0, capacity: 0 }, P { freq_khz: 0, power_mw: 0, capacity: 0 }),
        )
    };
    let [little_mask, big_mask, mid_mask, prime_mask] = masks;
    let cap_of = |cpu: usize| -> u32 {
        if big_mask & (1 << cpu) != 0 {
            big_pts[2].capacity
        } else if mid_mask & (1 << cpu) != 0 {
            mid_pts[2].capacity
        } else if prime_mask & (1 << cpu) != 0 {
            prime_pts[2].capacity
        } else {
            little_pts[2].capacity
        }
    };
    for cpu in 0..n {
        berry_hal_x86_64::smp::set_cpu_capacity(cpu as u32, cap_of(cpu));
    }
    for cpu in 0..n {
        if berry_hal_x86_64::smp::cpu_capacity(cpu as u32) != cap_of(cpu) {
            serial_puts(b"X86 FAIL: capacity model: capacity not read back on cpu ");
            put_dec(cpu as u32);
            serial_puts(b"\n");
            return Err("capacity model: capacity not read back");
        }
        // SMT siblings must share a tier (same capacity) — a per-cpu split would be physically wrong.
        let mut sib = berry_sched::sched::smt_siblings(cpu);
        while sib != 0 {
            let o = sib.trailing_zeros() as usize;
            sib &= sib - 1;
            if berry_hal_x86_64::smp::cpu_capacity(o as u32) != cap_of(cpu) {
                serial_puts(b"X86 FAIL: capacity model: SMT siblings in different tiers (cpu ");
                put_dec(cpu as u32);
                serial_puts(b" vs ");
                put_dec(o as u32);
                serial_puts(b")\n");
                return Err("capacity model: SMT siblings must share a tier");
            }
        }
    }
    serial_puts(b"X86 CAP-MODEL src=synthetic");
    serial_puts(label.as_bytes());
    let ok_l = little_mask == 0 || berry_sched::em::em_register(0, little_mask, &little_pts);
    let ok_b = berry_sched::em::em_register(1, big_mask, &big_pts);
    // Optional domains: an all-zero point table is rejected by em_register, so skip empty tiers.
    let ok_m = mid_mask == 0 || berry_sched::em::em_register(2, mid_mask, &mid_pts);
    let ok_p = prime_mask == 0 || berry_sched::em::em_register(3, prime_mask, &prime_pts);
    if !ok_l || !ok_b || !ok_m || !ok_p {
        return Err("capacity model: EM domain registration rejected");
    }
    berry_sched::tier_init();
    let online = smp::cpu_mask_for_count(n);
    let mut domains = [berry_sched::em::EmDomain::EMPTY; berry_sched::em::EM_DOMAINS_MAX];
    let mut nd = 0;
    for i in 0..berry_sched::em::EM_DOMAINS_MAX {
        if let Some(mut d) = berry_sched::em::em_domain(i) {
            d.cpu_mask &= online;
            if d.cpu_mask == 0 { continue; }
            domains[nd] = d;
            nd += 1;
        }
    }
    let utils = [0u32; 32];
    // Small task: fits the little domain → energy comparison must pick a little CPU.
    let small = berry_sched::eas_pick_place(&domains[..nd], &utils, 1, 200);
    // Large task: exceeds the little domain's top capacity → must land on big (or prime when big
    // cannot hold it).
    let large = berry_sched::eas_pick_place(&domains[..nd], &utils, 1, 900);
    // Mid util (500 — above the little cluster's capacity, below big's efficient floor) → mid.
    let midr = if mid_mask == 0 { None } else { berry_sched::eas_pick_place(&domains[..nd], &utils, 1, 500) };
    // Prime util (1000 — above big's 900) → prime only.
    let primer = if prime_mask == 0 { None } else { berry_sched::eas_pick_place(&domains[..nd], &utils, 1, 1000) };
    let small_ok = little_mask == 0 || small.map_or(false, |c| little_mask & (1 << c) != 0);
    let large_ok = big_mask == 0 || large.map_or(false, |c| big_mask & (1 << c) != 0);
    let mid_ok = mid_mask == 0 || midr.map_or(false, |c| mid_mask & (1 << c) != 0);
    let prime_ok = prime_mask == 0 || primer.map_or(false, |c| prime_mask & (1 << c) != 0);
    // Tier classification by EM max capacity: Little(0)/Mid(1)/Big(2)/Prime(3), exactly.
    let tier_of = |mask: u32| -> u32 {
        let c = mask.trailing_zeros();
        let di = (0..berry_sched::em::EM_DOMAINS_MAX)
            .find(|&i| berry_sched::em::em_domain(i).is_some_and(|d| d.cpu_mask & (1 << c) != 0))
            .unwrap_or(u32::MAX as usize);
        match berry_sched::em::em_domain(di) {
            Some(d) => berry_sched::em::tier_from_max_cap(berry_sched::em::em_max_capacity_of(&d)),
            None => u32::MAX,
        }
    };
    let lt = if little_mask == 0 { u32::MAX } else { tier_of(little_mask) };
    let mt = if mid_mask == 0 { u32::MAX } else { tier_of(mid_mask) };
    let bt = if big_mask == 0 { u32::MAX } else { tier_of(big_mask) };
    let pt = if prime_mask == 0 { u32::MAX } else { tier_of(prime_mask) };
    let tiers_ok = match (mid_mask != 0, prime_mask != 0) {
        (false, false) => true, // legacy two-tier form: no tier assertion (kept byte-for-byte)
        (true, false) => (lt, mt, bt) == (0, 1, 2),
        (true, true) => (lt, mt, bt, pt) == (0, 1, 2, 3),
        (false, true) => false,
    };
    if !small_ok || !large_ok || !mid_ok || !prime_ok || !tiers_ok {
        serial_puts(b"X86 FAIL: capacity model small=");
        put_dec(small.unwrap_or(u32::MAX as usize) as u32);
        serial_puts(b" mid=");
        put_dec(midr.map_or(u32::MAX, |c| c as u32));
        serial_puts(b" large=");
        put_dec(large.unwrap_or(u32::MAX as usize) as u32);
        serial_puts(b" prime=");
        put_dec(primer.map_or(u32::MAX, |c| c as u32));
        serial_puts(b" tiers l/m/b/p=");
        put_dec(lt);
        serial_puts(b"/");
        put_dec(mt);
        serial_puts(b"/");
        put_dec(bt);
        serial_puts(b"/");
        put_dec(pt);
        serial_puts(b"\n");
        return Err("capacity model: EAS decision did not honor capacity");
    }
    if prime_mask != 0 {
        serial_puts(b" lt=");
        put_dec(lt);
        serial_puts(b" mt=");
        put_dec(mt);
        serial_puts(b" bt=");
        put_dec(bt);
        serial_puts(b" pt=");
        put_dec(pt);
    } else if mid_mask != 0 {
        serial_puts(b" lt=");
        put_dec(lt);
        serial_puts(b" mt=");
        put_dec(mt);
        serial_puts(b" bt=");
        put_dec(bt);
    }
    if mid_mask != 0 {
        serial_puts(b" mid=0x");
        put_hex32(mid_mask);
        serial_puts(b" mid_util->cpu=");
        put_dec(midr.unwrap_or(u32::MAX as usize) as u32);
    }
    if prime_mask != 0 {
        serial_puts(b" prime=0x");
        put_hex32(prime_mask);
        serial_puts(b" prime_util->cpu=");
        put_dec(primer.unwrap_or(u32::MAX as usize) as u32);
    }
    serial_puts(b" big=0x");
    put_hex32(big_mask);
    serial_puts(b" little=0x");
    put_hex32(little_mask);
    serial_puts(b" small_util->cpu=");
    put_dec(small.unwrap_or(u32::MAX as usize) as u32);
    serial_puts(b" large_util->cpu=");
    put_dec(large.unwrap_or(u32::MAX as usize) as u32);
    serial_puts(b"\n");
    Ok(())
}

/// x86 shared SMP 切片 6：AP 用户态**抢占**压测。在最高逻辑核上显式注入 4 个
/// 用户任务（各自 L4/栈页，`proc_tag` 1..=4），每个 8 轮 `syscall(69)`，每轮之间
/// 在 CPL3 忙循环 ~8M 次——AP 的 LAPIC timer 在用户态窗口打断，片燃尽路径
/// `try_preempt` 切到兄弟任务。证据：4 任务全退出、目标 AP 的 `cpu_telemetry`
/// 切换/派发/tick 计数在探针期间均 ≥ 4、每个任务只在目标 AP 上被服务。
fn x86_ap_preempt_probe(n: usize) -> Result<(), &'static str> {
    if n < 2 {
        return Ok(());
    }
    let cpu = n - 1;
    let offset = addr_of!(super::ap_preempt_probe_start) as usize - addr_of!(super::user_prog_start) as usize;
    let code0 = 0x20_0000usize;
    let entry = code0 + offset;
    let entry_page = entry & !0xFFF;
    super::AP_PREEMPT_EXITED.store(0, Relaxed);
    for slot in super::AP_PREEMPT_CPU_SEEN.iter() {
        slot.store(0, Relaxed);
    }
    let before = berry_hal_x86_64::smp::cpu_telemetry(cpu).ok_or("preempt probe: no telemetry")?;
    let el0_before = berry_hal_x86_64::smp::cpu_el0_ticks(cpu);
    const TASKS: usize = 4;
    super::SCHED_USER_ACTIVE.store(TASKS, Release);
    let flags = super::x86_irq_save();
    for i in 0..TASKS {
        let sp = 0x3C_0000usize + i * 0x1000;
        let mut pages = [code0, 0];
        if entry_page != code0 {
            pages[1] = entry_page;
        }
        let l4 = super::x86_new_isolated_user_l4(pages.into_iter().filter(|p| *p != 0), sp, &[]);
        let task = berry_sched::try_prepare_user(
            entry, 0, 0, [0; 4], sp, b"x86user-ap-preempt", l4, 0, i + 1, 0, 0, false,
        )
        .ok_or("preempt probe: prepare failed")?;
        // SAFETY: IRQ-masked; task not yet enqueued.
        if !unsafe { berry_sched::enqueue_user_on_cpu(task, cpu) } {
            super::x86_irq_restore(flags);
            return Err("preempt probe: enqueue failed");
        }
    }
    super::x86_irq_restore(flags);
    // TLB shootdown under user CR3 (slice 7): wait until the AP has demonstrably
    // been running user tasks — all TASKS dispatched at least once (switches ≥
    // TASKS) and ≥4 ticks landed on EL0 — then fire one broadcast. The AP is in
    // CPL3 (or in its kernel-stack syscall path with the user CR3 still loaded);
    // the SGI must interrupt it, flush via a CR3 same-value writeback *while CR3
    // is the user L4*, ack, and iretq back. Not "after the first exit": with
    // equal workloads under RR the four tasks exit within three slices of each
    // other, and on a 32-vCPU TCG the AP's tick can be sparser than that window
    // — the post-shootdown "user tasks survive" check then sees zero EL0 ticks.
    // 射落门 = ≥1 个 EL0 拍 + 四任务都跑过：旧的 ≥4 拍（≈400 ms）让射落落在任务寿命后段
    //（8 轮 × 几十 ms），TCG 一快剩余寿命 < 100 ms → 射落后 0 拍 → 误判"用户任务死了"
    //（宿主负载中低时 1/4 撞过）。≥1 拍保证射落时任务仍在早期轮次。
    if !wait_long(|| berry_hal_x86_64::smp::cpu_el0_ticks(cpu).saturating_sub(el0_before) >= 1
        && berry_hal_x86_64::smp::cpu_telemetry(cpu).map_or(0, |t| t.switches.saturating_sub(before.switches)) >= TASKS as u64)
    {
        print_wait_diag("preempt:reach-user");
        serial_puts(b"X86 PREEMPT diag raw_timer=");
        put_dec(SHARED_TICKS[cpu].load(Relaxed));
        serial_puts(b" exited=");
        put_dec64(super::AP_PREEMPT_EXITED.load(Acquire) as u64);
        serial_puts(b" masked=");
        put_dec(unsafe { berry_hal_x86_64::timer::masked() } as u32);
        serial_puts(b" per_pit=");
        put_dec64(AP[cpu].lapic_per_pit.load(Relaxed));
        serial_puts(b" ap_lvt=0x");
        put_hex32(AP_LVT_SNAPSHOT[cpu.min(AP_LVT_SNAPSHOT.len() - 1)].load(Relaxed));
        serial_puts(b" seen=");
        for slot in super::AP_PREEMPT_CPU_SEEN.iter() {
            put_hex32(slot.load(Acquire));
            serial_puts(b",");
        }
        serial_puts(b" arm_n=");
        put_dec64(AP_ARM_COUNT[cpu].load(Relaxed));
        serial_puts(b" last_init=");
        put_dec64(AP_LAST_INIT[cpu].load(Relaxed));
        serial_puts(b" cur_count=");
        put_hex32(read(TIMER_CURRENT));
        serial_puts(b" tick_null=");
        put_dec64(TICK_CUR_NULL[cpu].load(Relaxed));
        serial_puts(b" tick_task=");
        put_dec64(TICK_CUR_TASK[cpu].load(Relaxed));
        serial_puts(b" el0_all=");
        for c in 1..CPU_COUNT.load(Acquire) as usize {
            put_dec(berry_hal_x86_64::smp::cpu_el0_ticks(c) as u32);
            serial_puts(b",");
        }
        serial_puts(b"\n");
        return Err("preempt probe: AP never reached user mode for TLB test");
    }
    let ack_before = berry_hal_x86_64::tlbshoot::ack_count(cpu);
    let tx_before = berry_hal_x86_64::tlbshoot::tx_count();
    let irq = super::x86_irq_save();
    berry_hal_x86_64::tlbshoot::broadcast();
    // Bounded latch wait: a hung AP must surface as `false` + diag, not a silent spin.
    if !berry_hal_x86_64::tlbshoot::sched_exit_check_bounded(50_000_000) {
        super::x86_irq_restore(irq);
        print_wait_diag("preempt:tlb-latch");
        return Err("preempt probe: TLB shootdown latch stuck under user CR3");
    }
    super::x86_irq_restore(irq);
    if !wait_long(|| berry_hal_x86_64::tlbshoot::ack_count(cpu) > ack_before) {
        print_wait_diag("preempt:tlb-ack");
        return Err("preempt probe: TLB shootdown not acked under user CR3");
    }
    let el0_at_shot = berry_hal_x86_64::smp::cpu_el0_ticks(cpu).saturating_sub(el0_before);
    let user_tx = berry_hal_x86_64::tlbshoot::tx_count().saturating_sub(tx_before);
    if !wait_long(|| super::AP_PREEMPT_EXITED.load(Acquire) == TASKS) {
        print_wait_diag("preempt:exit");
        return Err("preempt probe: tasks did not all exit");
    }
    let after = berry_hal_x86_64::smp::cpu_telemetry(cpu).ok_or("preempt probe: no telemetry")?;
    let el0_ticks = berry_hal_x86_64::smp::cpu_el0_ticks(cpu).saturating_sub(el0_before);
    let ticks = after.ticks.saturating_sub(before.ticks);
    let switches = after.switches.saturating_sub(before.switches);
    let dispatches = after.dispatches.saturating_sub(before.dispatches);
    // The user tasks must survive the flush: EL0 ticks keep landing after it.
    let el0_after_shot = berry_hal_x86_64::smp::cpu_el0_ticks(cpu).saturating_sub(el0_before);
    if el0_after_shot <= el0_at_shot {
        serial_puts(b"X86 PREEMPT diag el0_at_shot=");
        put_dec64(el0_at_shot);
        serial_puts(b" el0_after=");
        put_dec64(el0_after_shot);
        serial_puts(b" ticks=");
        put_dec64(ticks);
        serial_puts(b" switches=");
        put_dec64(switches);
        serial_puts(b" dispatches=");
        put_dec64(dispatches);
        serial_puts(b" exited=");
        put_dec64(super::AP_PREEMPT_EXITED.load(Acquire) as u64);
        serial_puts(b" masked=");
        put_dec(unsafe { berry_hal_x86_64::timer::masked() } as u32);
        serial_puts(b"\n");
        return Err("preempt probe: no EL0 ticks after TLB shootdown (user tasks died?)");
    }
    let mut off_ap = false;
    for slot in super::AP_PREEMPT_CPU_SEEN.iter() {
        if slot.load(Acquire) & !(1 << cpu) != 0 {
            off_ap = true;
        }
    }
    if off_ap {
        return Err("preempt probe: a task was serviced off the target AP");
    }
    // `dispatches` counts park-path dispatches (park_recheck): one when the AP
    // first leaves park, plus one more each time a task exits and the AP returns
    // through park before the next pick. Tick-driven slice-expiry switches count
    // under `switches`, not `dispatches`. Evidence: dispatches ≥ 1, switches ≥ TASKS
    // (each task's first run), ticks ≥ TASKS, and el0 ≥ 1 (a tick landed on a
    // user task — the timer interrupted CPL3).
    // The decisive evidence: at least one tick landed while a user task was
    // current (par_sample saw ttbr0 != 0) — the timer interrupted CPL3.
    if dispatches < 1 || switches < TASKS as u64 || ticks < TASKS as u64 || el0_ticks < 1 {
        serial_puts(b"X86 AP-PREEMPT diag ticks=");
        put_dec(ticks as u32);
        serial_puts(b" el0=");
        put_dec(el0_ticks as u32);
        serial_puts(b" switches=");
        put_dec(switches as u32);
        serial_puts(b" dispatches=");
        put_dec(dispatches as u32);
        serial_puts(b"\n");
        return Err("preempt probe: AP did not tick/switch/dispatch during user mode");
    }
    serial_puts(b"X86 AP-PREEMPT ok cpu=");
    put_dec(cpu as u32);
    serial_puts(b" tasks=");
    put_dec(TASKS as u32);
    serial_puts(b" ticks=");
    put_dec(ticks as u32);
    serial_puts(b" el0=");
    put_dec(el0_ticks as u32);
    serial_puts(b" switches=");
    put_dec(switches as u32);
    serial_puts(b" dispatches=");
    put_dec(dispatches as u32);
    serial_puts(b" tlb_tx=");
    put_dec(user_tx as u32);
    serial_puts(b" tlb_ack=");
    put_dec(berry_hal_x86_64::tlbshoot::ack_count(cpu).saturating_sub(ack_before) as u32);
    serial_puts(b" el0_after_tlb=");
    put_dec(el0_after_shot.saturating_sub(el0_at_shot) as u32);
    serial_puts(b"\n");
    Ok(())
}

/// x86 shared SMP 切片 8：并发 unmap 的故障交付。AP 上跑一个用户任务，每轮
/// `syscall(69)` 后读 victim 页 `0x3B0000`（L4 里显式映射为 USER_RW）。BSP 等 AP
/// 深入用户态（`el0_ticks ≥ 2`）后：`pagetab::unmap(l4, 0x3B0000)` 真清 PTE →
/// `broadcast()` → 等回执。AP 收 SGI → CR3 写回（旧映射出 TLB）→ 回 CPL3 → 读
/// victim → #PF（CR2=0x3B0000）→ `x86_exception` 走 CPL3 臂 → `user_fault_exit`
/// 切走。断言：`USER_FAULT_VEC==14`、`USER_FAULT_CR2==0x3B0000`、击落被 ack、
/// 内核存活（本函数返回后仍打 `X86 ok`）。
fn x86_unmap_deliver_probe(n: usize) -> Result<(), &'static str> {
    if n < 2 {
        return Ok(());
    }
    let cpu = n - 1;
    const VICTIM: usize = 0x3B_0000;
    let offset = addr_of!(super::ap_unmap_probe_start) as usize - addr_of!(super::user_prog_start) as usize;
    let code0 = 0x20_0000usize;
    let entry = code0 + offset;
    let entry_page = entry & !0xFFF;
    let sp = 0x3D_0000usize;
    let mut pages = [code0, 0];
    if entry_page != code0 {
        pages[1] = entry_page;
    }
    let l4 = super::x86_new_isolated_user_l4(pages.into_iter().filter(|p| *p != 0), sp, &[VICTIM]);
    if berry_x86::pagetab::lookup(l4, VICTIM).is_none() {
        return Err("unmap probe: victim page not mapped");
    }
    let kills_before = berry_sched::user_kills();
    let el0_before = berry_hal_x86_64::smp::cpu_el0_ticks(cpu);
    let before_ticks = berry_hal_x86_64::smp::cpu_telemetry(cpu).map_or(0, |t| t.ticks);
    super::AP_USER_ROUNDS.store(0, Relaxed);
    super::AP_USER_BSP_ROUNDS.store(0, Relaxed);
    let ack_before = berry_hal_x86_64::tlbshoot::ack_count(cpu);
    super::USER_FAULT_VEC.store(0, Relaxed);
    super::USER_FAULT_CR2.store(0, Relaxed);
    super::SCHED_USER_ACTIVE.store(1, Release);
    let flags = super::x86_irq_save();
    let task = berry_sched::try_prepare_user(
        entry, 0, 0, [0; 4], sp, b"x86user-ap-unmap", l4, 0, 0, 0, 0, false,
    )
    .ok_or("unmap probe: prepare failed")?;
    // SAFETY: IRQ-masked; task not yet enqueued.
    if !unsafe { berry_sched::enqueue_user_on_cpu(task, cpu) } {
        super::x86_irq_restore(flags);
        return Err("unmap probe: enqueue failed");
    }
    super::x86_irq_restore(flags);
    if !wait_long(|| berry_hal_x86_64::smp::cpu_el0_ticks(cpu).saturating_sub(el0_before) >= 2) {
        print_wait_diag("unmap:reach-user");
        let (disp, sw, ticks_now) = match berry_hal_x86_64::smp::cpu_telemetry(cpu) {
            Some(t) => (t.dispatches, t.switches, t.ticks),
            None => (0, 0, 0),
        };
        serial_puts(b"X86 UNMAP diag disp=");
        put_dec(disp as u32);
        serial_puts(b" sw=");
        put_dec(sw as u32);
        serial_puts(b" ticks=");
        put_dec(ticks_now.saturating_sub(before_ticks) as u32);
        serial_puts(b" ap_rounds=");
        put_dec(super::AP_USER_ROUNDS.load(Acquire) as u32);
        serial_puts(b" bsp_rounds=");
        put_dec(super::AP_USER_BSP_ROUNDS.load(Acquire) as u32);
        serial_puts(b" raw_timer=");
        put_dec(SHARED_TICKS[cpu].load(Relaxed));
        serial_puts(b" el0=");
        put_dec(berry_hal_x86_64::smp::cpu_el0_ticks(cpu) as u32);
        serial_puts(b" kills=");
        put_dec(berry_sched::user_kills() as u32);
        serial_puts(b"\n");
        return Err("unmap probe: AP never reached user mode");
    }
    // Real page-table mutation + local invalidation + remote shootdown.
    let irq = super::x86_irq_save();
    if berry_x86::pagetab::unmap(l4, VICTIM).is_err() {
        super::x86_irq_restore(irq);
        return Err("unmap probe: unmap rejected");
    }
    super::x86_invlpg(VICTIM);
    berry_hal_x86_64::tlbshoot::broadcast();
    if !berry_hal_x86_64::tlbshoot::sched_exit_check_bounded(50_000_000) {
        super::x86_irq_restore(irq);
        print_wait_diag("unmap:tlb-latch");
        return Err("unmap probe: TLB latch stuck after unmap");
    }
    super::x86_irq_restore(irq);
    if !wait_long(|| berry_sched::user_kills() > kills_before) {
        print_wait_diag("unmap:kill");
        return Err("unmap probe: faulted user task was not killed");
    }
    let vec = super::USER_FAULT_VEC.load(Acquire);
    let cr2 = super::USER_FAULT_CR2.load(Acquire);
    let acked = berry_hal_x86_64::tlbshoot::ack_count(cpu).saturating_sub(ack_before);
    if vec != 14 || cr2 != VICTIM as u64 || acked == 0 {
        serial_puts(b"X86 UNMAP diag vec=");
        put_dec(vec);
        serial_puts(b" cr2=0x");
        put_hex64(cr2);
        serial_puts(b" ack=");
        put_dec(acked);
        serial_puts(b"\n");
        return Err("unmap probe: fault evidence mismatch");
    }
    super::SCHED_USER_ACTIVE.fetch_sub(1, AcqRel);
    // Under PRINT_LOCK: the AP's kill line is emitted under the same lock, so
    // the two cannot splice (the AP still runs while the BSP prints this).
    berry_hal_x86_64::kern_lock::with_print_lock(|| {
        serial_puts(b"X86 UNMAP ok cpu=");
        put_dec(cpu as u32);
        serial_puts(b" vec=");
        put_dec(vec);
        serial_puts(b" cr2=0x");
        put_hex64(cr2);
        serial_puts(b" ack=");
        put_dec(acked);
        serial_puts(b"\n");
    });
    Ok(())
}

/// x86 shared SMP 切片 10：AP LAPIC oneshot 的到期精度。AP 上一个内核任务：
/// (1) `arm_slice_cap(slice/4)` 后忙等到下个 tick，记录 PIT 拍数 capped；(2) tick
/// 入口已重武装满片，再等到下个 tick，记录 full。旧固定周期下 capped==full（cap 被
/// 忽略）；oneshot 下 capped≈slice/4、full≈slice。断言：per_pit>0（oneshot 在役）、
/// capped ≤ cap+1（PIT 量化 ±1）、full ≥ 2·capped。
extern "C" fn oneshot_probe_task(cpu: usize) -> ! {
    let slice = berry_hal_x86_64::timer::slice_cycles();
    let cap = (slice / 4).max(1);
    ONESHOT_TICK_VCT[cpu].store(0, Relaxed);
    // Measure in TSC deltas: the BSP loses PIT ticks while it masks IRQs (8259
    // edge, no retrigger), so PIT counts are not a trustworthy yardstick; within
    // one second TSC drift is negligible and the capped/full *ratio* is sound.
    // t0 is taken *before* arming: arm_slice_cap may clamp to an earlier pending
    // deadline that fires at once, and a t0 taken after the arm would postdate
    // the tick (saturating subtraction → 0, seen on SMT).
    // 帽阶段跑三次取最小（TCG 下一次性中断 + 入口延迟随宿主负载抖到 2×，单次比值会误判"帽未
    // 生效"；最小值滤掉调度噪声——帽被忽略时每次都 ≈ 整片、仍 ≈ 1.0）。t0 取在武装前（见上）。
    // 探针量按**PIT 拍等价**记（时基无关：PIT 时基 = 原值，HPET 时基 = 时基单位/单位拍）。
    let (mut cap_tsc, mut cap_vct) = (u64::MAX, u64::MAX);
    let (mut any_tsc, mut any_vct) = (u64::MAX, u64::MAX); // 含杂散的全体最小（仅无好样本时用）
    for trial in 0..3u32 {
        let t0 = unsafe { core::arch::x86_64::_rdtsc() };
        let p0 = berry_hal_x86_64::timer::cntvct();
        let cval_before = unsafe { berry_hal_x86_64::timer::cval() };
        // SAFETY: kernel task, IRQs enabled; HAL arm contract.
        unsafe { berry_hal_x86_64::timer::arm_slice_cap(cap) };
        let cval_after = unsafe { berry_hal_x86_64::timer::cval() };
        let _ = cval_after;
        if (cpu as usize) < AP_CAP_DIAG_T0.len() {
            AP_CAP_DIAG_T0[cpu as usize][trial as usize].store(p0 << 32 | (cval_before & 0xFFFF_FFFF), Relaxed);
        }
        while ONESHOT_TICK_TSC[cpu].load(Acquire) == 0 {
            core::hint::spin_loop();
        }
        let _ = trial;
        let s_tsc = ONESHOT_TICK_TSC[cpu].load(Acquire).saturating_sub(t0);
        let s_vct = to_pit_ticks(berry_hal_x86_64::timer::cntvct().saturating_sub(p0));
        ONESHOT_TICK_TSC[cpu].store(0, Relaxed);
        // 杂散拍过滤：上一轮一次性恰好卡在 t0 之后、本次武装之前到达 → 差值 ≈0（SMT 下见过，
        // 三次取最小把它放大成 0）。最小值只在 > 1 ms TSC 的样本里取；没有合格样本才退回全体最小。
        let floor = (super::TSC_HZ.load(Relaxed) / 1000).max(1);
        if (cpu as usize) < AP_CAP_DIAG_S.len() {
            AP_CAP_DIAG_S[cpu as usize][trial as usize].store(s_tsc, Relaxed);
        }
        // 首版过滤器有 bug：首样本无条件下岗为兜底值，后续好样本再取 min 仍被杂散污染
        //（负载下 smp4 实测 t0=0 → capped=0）。好样本单独跟踪；没有好样本才用全体最小。
        any_tsc = any_tsc.min(s_tsc);
        any_vct = any_vct.min(s_vct);
        if s_tsc > floor {
            cap_tsc = cap_tsc.min(s_tsc);
            cap_vct = cap_vct.min(s_vct);
        }
    }
    if cap_tsc == u64::MAX {
        cap_tsc = any_tsc;
        cap_vct = any_vct;
    }
    ONESHOT_CAPPED_TSC[cpu].store(cap_tsc, Relaxed);
    ONESHOT_CAPPED[cpu].store(cap_vct, Relaxed);
    let t1 = unsafe { core::arch::x86_64::_rdtsc() };
    let p1 = berry_hal_x86_64::timer::cntvct();
    while ONESHOT_TICK_TSC[cpu].load(Acquire) == 0 {
        core::hint::spin_loop();
    }
    ONESHOT_FULL_TSC[cpu].store(ONESHOT_TICK_TSC[cpu].load(Acquire).saturating_sub(t1), Relaxed);
    ONESHOT_FULL[cpu].store(to_pit_ticks(berry_hal_x86_64::timer::cntvct().saturating_sub(p1)), Relaxed);
    ONESHOT_DONE.store(true, Release);
    berry_sched::exit_current()
}

fn x86_ap_oneshot_probe(n: usize) -> Result<(), &'static str> {
    if n < 2 {
        return Ok(());
    }
    let cpu = n - 1;
    let per = AP[cpu].lapic_per_pit.load(Acquire);
    ONESHOT_TICK_VCT[cpu].store(0, Relaxed);
    ONESHOT_TICK_TSC[cpu].store(0, Relaxed);
    ONESHOT_CAPPED[cpu].store(0, Relaxed);
    ONESHOT_FULL[cpu].store(0, Relaxed);
    ONESHOT_CAPPED_TSC[cpu].store(0, Relaxed);
    ONESHOT_FULL_TSC[cpu].store(0, Relaxed);
    ONESHOT_DONE.store(false, Release);
    if !berry_sched::spawn_kernel_on_cpu(oneshot_probe_task, cpu, b"x86-oneshot-probe", cpu) {
        return Err("oneshot probe: enqueue failed");
    }
    if !wait_yield(|| ONESHOT_DONE.load(Acquire)) {
        print_wait_diag("oneshot:task");
        serial_puts(b"X86 ONESHOT diag per_pit=");
        put_dec64(AP[cpu].lapic_per_pit.load(Relaxed));
        serial_puts(b" vct=");
        put_dec64(ONESHOT_TICK_VCT[cpu].load(Acquire));
        serial_puts(b" capped=");
        put_dec64(ONESHOT_CAPPED[cpu].load(Acquire));
        serial_puts(b" raw_timer=");
        put_dec(SHARED_TICKS[cpu].load(Relaxed));
        serial_puts(b" arm_n=");
        put_dec64(AP_ARM_COUNT[cpu].load(Relaxed));
        serial_puts(b" last_init=");
        put_dec64(AP_LAST_INIT[cpu].load(Relaxed));
        serial_puts(b" ap_lvt=0x");
        put_hex32(AP_LVT_SNAPSHOT[cpu].load(Relaxed));
        serial_puts(b" cur_ptr=");
        put_hex64(berry_sched::current_task_ptr() as u64);
        serial_puts(b"\n");
        return Err("oneshot probe: AP task did not complete");
    }
    let capped = ONESHOT_CAPPED[cpu].load(Acquire);
    let full = ONESHOT_FULL[cpu].load(Acquire);
    let capped_tsc = ONESHOT_CAPPED_TSC[cpu].load(Acquire);
    let full_tsc = ONESHOT_FULL_TSC[cpu].load(Acquire);
    // cap = slice/4 → ideal capped/full TSC ratio ≈ 0.2. Under TCG a low per_pit
    // shortens the slice and fixed arm/handler/dispatch overhead inflates the
    // ratio (observed 0.17–0.43); accept < 1/2 — an ignored cap reads ≈ 1.0.
    let ratio_permille = if full_tsc == 0 { 9999 } else { capped_tsc * 1000 / full_tsc };
    serial_puts(b"X86 AP-ONESHOT ok cpu=");
    put_dec(cpu as u32);
    serial_puts(b" per_pit=");
    put_dec64(per);
    serial_puts(b" capped_tsc=");
    put_dec64(capped_tsc);
    serial_puts(b" full_tsc=");
    put_dec64(full_tsc);
    serial_puts(b" ratio_permille=");
    put_dec(ratio_permille as u32);
    serial_puts(b" pit_capped=");
    put_dec(capped as u32);
    serial_puts(b" pit_full=");
    put_dec(full as u32);
    serial_puts(b"\n");
    // 阈值 3/4：帽被忽略/落周期兜底时读 ≈0.9–1.3（HPET 接管首日实测 0.907/0.94/1.30）；帽生效
    // 时 TCG 噪声 + 宿主负载可把 25 ms 帽抬到 50–60 ms（整片 100 ms → 0.5–0.6），旧的 1/2 阈值
    // 会把生效的帽误判为失败。
    if per == 0 {
        let d = AP_CAL_DIAG[cpu.min(31)].load(Acquire);
        serial_puts(b"X86 AP-ONESHOT cal-diag cpu=");
        put_dec(cpu as u32);
        serial_puts(b" c0=");
        put_dec64(d >> 32);
        serial_puts(b" c1=");
        put_dec64(d & 0xFFFF_FFFF);
        serial_puts(b" dt=");
        put_dec64(AP_CAL_DT[cpu.min(31)].load(Acquire));
        serial_puts(b"\n");
        return Err("oneshot probe: AP LAPIC calibration per=0 (see cal-diag)");
    }
    if capped_tsc == 0 || full_tsc == 0 {
        serial_puts(b"X86 AP-ONESHOT cap-diag cpu=");
        put_dec(cpu as u32);
        serial_puts(b" tsc_hz=");
        put_dec64(super::TSC_HZ.load(Relaxed));
        for trial in 0..3 {
            let d0 = AP_CAP_DIAG_T0[cpu.min(7)][trial as usize].load(Acquire);
            serial_puts(b" t");
            put_dec(trial as u32);
            serial_puts(b":now=");
            put_dec64(d0 >> 32);
            serial_puts(b" cval=");
            put_dec64(d0 & 0xFFFF_FFFF);
            serial_puts(b" s_tsc=");
            put_dec64(AP_CAP_DIAG_S[cpu.min(7)][trial as usize].load(Acquire));
        }
        serial_puts(b"\n");
    }
    if full_tsc == 0 || capped_tsc * 4 >= full_tsc * 3 {
        return Err("oneshot probe: cap not honored (capped/full TSC ratio >= 3/4)");
    }
    Ok(())
}

extern "C" fn idle_wake_task(_arg: usize) -> ! {
    IDLE_WAKE_TSC.store(unsafe { core::arch::x86_64::_rdtsc() }, Release);
    berry_sched::exit_current()
}

/// x86 shared SMP 切片 11：副核空闲退避。所有探针跑完后 AP 全部空闲；先等 2 s 让退避
/// 到顶（100+200+400 ms 后 streak 封顶），再开 2 s 窗口数每个 AP 的 timer tick——退避
/// 前每 100 ms 一跳（~20/2 s），退避后应 ≤ 每 800 ms 一跳（~3/2 s，校准偏差留余量
/// ≤6）。随后向最高 AP 投一个内核任务测 IPI 唤醒时延（spawn 前 TSC → 任务落地 TSC），
/// 证明唤醒走 IPI 而非等退避 tick。
fn x86_idle_backoff_probe(n: usize) -> Result<(), &'static str> {
    if n < 2 {
        return Ok(());
    }
    let cpu = n - 1;
    // 窗 = 20 个 PIT 拍时长（时基无关）；`window` 仍以 PIT 拍等价打印（探针正则沿用）。
    let settle = berry_hal_x86_64::timer::cntvct();
    while berry_hal_x86_64::timer::cntvct().wrapping_sub(settle) < pit_units(20) {
        hlt_a_slice();
    }
    let before: alloc::vec::Vec<u64> = (1..n).map(|c| SHARED_TICKS[c].load(Relaxed) as u64).collect();
    // tickless 证据：HPET 接管后 BSP 在窗内只武装**一次**到窗尾的一次性并 hlt——`bsp_wakes`
    // 应 ≈1（PIT 时基下周期拍 ≈20）；提前醒（IPI 等）就按同一绝对截止重武装。
    let w0 = berry_hal_x86_64::timer::cntvct();
    let w_end = w0.wrapping_add(pit_units(20));
    let bsp0 = super::timer_ticks();
    while berry_hal_x86_64::timer::cntvct().wrapping_sub(w0) < pit_units(20) {
        if HPET_ACTIVE.load(Acquire) {
            unsafe { berry_hal_x86_64::timer::arm_at(w_end) };
            super::hlt();
        } else {
            hlt_a_slice();
        }
    }
    let bsp_wakes = super::timer_ticks().saturating_sub(bsp0);
    let window = to_pit_ticks(berry_hal_x86_64::timer::cntvct().wrapping_sub(w0)).max(1);
    let mut max_delta = 0u64;
    for (i, b) in before.iter().enumerate() {
        max_delta = max_delta.max(SHARED_TICKS[i + 1].load(Relaxed) as u64 - b);
    }
    IDLE_WAKE_TSC.store(0, Release);
    let s0 = unsafe { core::arch::x86_64::_rdtsc() };
    if !berry_sched::spawn_kernel_on_cpu(idle_wake_task, cpu, b"x86-idle-wake", cpu) {
        return Err("idle backoff probe: enqueue failed");
    }
    if !wait_yield(|| IDLE_WAKE_TSC.load(Acquire) != 0) {
        print_wait_diag("idle-backoff:wake");
        return Err("idle backoff probe: AP did not wake on reschedule IPI");
    }
    let wake_raw = IDLE_WAKE_TSC.load(Acquire).saturating_sub(s0);
    let tsc_hz = super::TSC_HZ.load(Acquire);
    let wake_us = if tsc_hz == 0 { 0 } else { (wake_raw >> 10) * 1_000_000 / tsc_hz };
    serial_puts(b"X86 IDLE-BACKOFF cpu=");
    put_dec(cpu as u32);
    serial_puts(b" window_ticks=");
    put_dec(window as u32);
    serial_puts(b" max_ap_ticks=");
    put_dec(max_delta as u32);
    serial_puts(b" wake_us=");
    put_dec64(wake_us);
    serial_puts(b" cstate=");
    for c in 1..CPU_COUNT.load(Acquire) as usize {
        put_dec(u32::from(berry_sched::cpu_last_cstate(c)));
        serial_puts(b",");
    }
    serial_puts(b" bsp_wakes=");
    put_dec64(bsp_wakes);
    serial_puts(b"\n");
    if max_delta > 6 || wake_us == 0 || wake_us > 50_000 {
        return Err("idle backoff probe: APs still waking per slice or IPI wake too slow");
    }
    serial_puts(b"X86 IDLE-BACKOFF ok cpu=");
    put_dec(cpu as u32);
    serial_puts(b" window_ticks=");
    put_dec(window as u32);
    serial_puts(b" max_ap_ticks=");
    put_dec(max_delta as u32);
    serial_puts(b" wake_us=");
    put_dec64(wake_us);
    serial_puts(b" cstate=");
    for c in 1..CPU_COUNT.load(Acquire) as usize {
        put_dec(u32::from(berry_sched::cpu_last_cstate(c)));
        serial_puts(b",");
    }
    serial_puts(b" bsp_wakes=");
    put_dec64(bsp_wakes);
    serial_puts(b"\n");
    Ok(())
}

unsafe fn install() -> Result<(), &'static str> {
    let src = addr_of!(pvh_ap_begin);
    let len = addr_of!(pvh_ap_end) as usize - src as usize;
    if !(1..=4096).contains(&len) {
        return Err("invalid trampoline size");
    }
    core::ptr::copy_nonoverlapping(src, acpi::SIPI_PAGE as *mut u8, len);
    let ap = addr_of_mut!(AP_IDT).cast::<GateEntry>();
    let fault = make_gate(addr_of!(pvh_ap_fault) as usize, 0);
    for i in 0..256 {
        ap.add(i).write(fault);
    }
    // 0..31 CPU exceptions share the BSP stubs → exc_common → x86_exception.
    // Before this, any AP exception (including a user-mode #PF) hit the
    // all-vector fault gate and halted silently.
    for (vec, stub) in super::x86_exception_stubs().into_iter().enumerate() {
        // #DF/#SS use IST1 from this AP's TSS (loaded in ap_entry), so a stack
        // fault during exception handling lands on the dedicated per-CPU IST
        // stack instead of the already-corrupted kernel stack.
        let ist = if vec == 8 || vec == 12 { 1 } else { 0 };
        ap.add(vec).write(make_gate(stub, ist));
    }
    let ping = make_gate(addr_of!(pvh_ping) as usize, 0);
    let pong = make_gate(addr_of!(pvh_pong) as usize, 0);
    let bell = make_gate(addr_of!(pvh_bell) as usize, 0);
    let resched = make_gate(addr_of!(pvh_resched) as usize, 0);
    let tlb = make_gate(addr_of!(pvh_tlb) as usize, 0);
    let timer = make_gate(addr_of!(pvh_timer) as usize, 0);
    let spurious = make_gate(addr_of!(pvh_spurious) as usize, 0);
    ap.add(PING as usize).write(ping);
    ap.add(runq::BELL as usize).write(bell);
    ap.add(RESCHED_VECTOR as usize).write(resched);
    ap.add(TLB_VECTOR as usize).write(tlb);
    ap.add(APIC_TIMER_VECTOR as usize).write(timer);
    ap.add(0xe7).write(fault); // local APIC error is loud, never silently ignored
    ap.add(255).write(spurious);
    let bsp = addr_of_mut!(IDT).cast::<GateEntry>();
    asm!("cli", options(nostack));
    bsp.add(PONG as usize).write(pong);
    bsp.add(RESCHED_VECTOR as usize).write(resched);
    bsp.add(TLB_VECTOR as usize).write(tlb);
    bsp.add(255).write(spurious);
    enable();
    asm!("sti", options(nostack));
    Ok(())
}

fn launch(cpu: usize, id: u32) -> Result<(), &'static str> {
    if !send(id, 0xc500) {
        return Err("INIT timeout");
    }
    // PIT is already running at 100 Hz. Two edges guarantee at least 10 ms
    // from INIT before SIPI, independent of the TSC frequency.
    let start = berry_hal_x86_64::timer::cntvct();
    if !wait(|| berry_hal_x86_64::timer::cntvct().wrapping_sub(start) >= pit_units(2)) {
        return Err("timebase stopped");
    }
    if !send(id, 0x4600 | (acpi::SIPI_PAGE >> 12) as u32) {
        return Err("SIPI timeout");
    }
    if !wait(|| AP[cpu].rsp.load(Acquire) != 0) {
        return Err("no AP entry handshake");
    }
    for round in 1..=ROUNDS {
        REQUEST.store((cpu as u32) << 8 | round, Release);
        if !send(id, 0x4000 | PING) || !wait(|| AP[cpu].pong.load(Acquire) == round) {
            return Err("IPI round trip failed");
        }
    }
    REQUEST.store(0, Release);
    Ok(())
}

pub fn probe(si: usize) -> Result<(), &'static str> {
    if !supported(true) {
        return Err("expected QEMU xAPIC BSP");
    }
    cpuid_hetero_survey();
    unsafe {
        map_lapic();
    }
    let bsp = local_id();
    let map = acpi::discover(si, bsp)?;
    AP[0].core_key.store(core_key(bsp), Relaxed);
    BSP.store(bsp, Release);
    let mut n = 1;
    while let Some(id) = map.physical_id(n) {
        SLOTS[id as usize].store(n as u8, Release);
        n += 1;
    }
    CPU_COUNT.store(n as u8, Release);
    serial_puts(b"SMP madt bsp=");
    put_dec(bsp);
    serial_puts(b" cpus=");
    put_dec(n as u32);
    serial_puts(b"\n");
    if n > 1 {
        acpi::check_page(si)?;
        unsafe {
            install()?;
        }
    }
    let mut aps = 0;
    let mut ping = 0;
    let mut pong = 0;
    for cpu in 1..n {
        let destination = map.physical_id(cpu).ok_or("missing destination")?;
        launch(cpu, destination)?;
        let sp = AP[cpu].rsp.load(Acquire);
        let id = AP[cpu].apic_id.load(Relaxed);
        if id != destination {
            return Err("APIC identity mismatch");
        }
        let rx = AP[cpu].ping.load(Acquire);
        let ack = AP[cpu].pong.load(Acquire);
        if !on_stack(cpu, sp) || rx != ROUNDS || ack != rx {
            return Err("invalid AP evidence");
        }
        let tr = AP[cpu].tr.load(Acquire);
        let gdt = AP[cpu].gdt.load(Acquire);
        let rsp0 = AP[cpu].rsp0.load(Acquire);
        let stack_top = unsafe { addr_of!(STACKS.0) as usize } + cpu * STACK_SIZE;
        if tr as usize != 0x30 + 16 * cpu || gdt & 0xffff != 559
            || gdt != ((core::ptr::addr_of!(super::gdt64) as u64 & !0xffff) | 559)
            || rsp0 as usize != stack_top
        {
            return Err("per-CPU TSS/GDT evidence mismatch");
        }
        serial_puts(b"SMP ap cpu=");
        put_dec(cpu as u32);
        serial_puts(b" apic=");
        put_dec(id);
        serial_puts(b" rsp=0x");
        put_hex64(sp as u64);
        serial_puts(b" ping=");
        put_dec(rx);
        serial_puts(b" pong=");
        put_dec(ack);
        serial_puts(b" tr=0x");
        put_hex32(tr);
        serial_puts(b" gdt=0x");
        put_hex64(gdt);
        serial_puts(b" rsp0=0x");
        put_hex64(rsp0);
        serial_puts(b"\n");
        aps += 1;
        ping += rx;
        pong += ack;
    }
    // AP.rsp Release/Acquire publishes each AP's local CPUID evidence.
    let mut peers = [0u32; smp::MAX_CPUS];
    let mut leaders = 0u32;
    for cpu in 0..n {
        let key = AP[cpu].core_key.load(Relaxed);
        for other in 0..n {
            if other != cpu && AP[other].core_key.load(Relaxed) == key {
                peers[cpu] |= 1 << other;
            }
        }
        if peers[cpu] & ((1u32 << cpu) - 1) == 0 { leaders |= 1 << cpu; }
    }
    serial_puts(b"TOPO leaders=0x");
    put_hex32(leaders);
    serial_puts(b" cores=");
    put_dec(leaders.count_ones());
    serial_puts(b"\n");
    work::run(n, &peers, leaders)?;
    let sched = smp::schedulable_cpu_mask();
    if FAILED.load(Acquire) || sched != 1 {
        return Err("bad IRQ or scheduler mask");
    }
    serial_puts(b"SMP ok aps=");
    put_dec(aps);
    if EARLY_TIMER_TICKS.load(Acquire) != 0 {
        return Err("AP timer fired before the shared gate");
    }
    serial_puts(b" ping=");
    put_dec(ping);
    serial_puts(b" pong=");
    put_dec(pong);
    serial_puts(b" sched=0x");
    put_hex32(sched);
    serial_puts(b"\n");
    Ok(())
}

/// 一次性启动证据：硬件有没有可用的 capacity 源。CPUID 0x16（处理器频率
/// 信息：base/max/bus MHz，0 = 不支持）与 0x1a（Intel hybrid 核类型：eax[31:24]
/// 0x20 = E-core、0x40 = P-core；0 = 不支持或非 hybrid）。真机 EAS 数据源的
/// 选型依据——两条都为 0 时 x86 只能走固件/驱动覆盖（ACPI _CPC/CPPC 驱动写
/// `set_cpu_capacity`），不能从 CPUID 推异构。
fn cpuid_hetero_survey() {
    let max = __cpuid(0).eax;
    let f16 = max >= 0x16;
    let f1a = max >= 0x1a;
    serial_puts(b"X86 CPUID-SURVEY max=0x");
    put_hex32(max);
    if f16 {
        let r = __cpuid(0x16);
        serial_puts(b" f16.base=");
        put_dec(r.eax);
        serial_puts(b" f16.max=");
        put_dec(r.ebx);
    } else {
        serial_puts(b" f16=absent");
    }
    if f1a {
        let r = __cpuid(0x1a);
        serial_puts(b" f1a.eax=0x");
        put_hex32(r.eax);
    } else {
        serial_puts(b" f1a=absent");
    }
    serial_puts(b"\n");
    // K3 刀 14-y：MWAIT 深度态门遥测——VM（hypervisor 位）恒关 → idle 回落 hlt（C1）；
    // 实验证明 TCG 的 MWAIT 不被 reschedule IPI 唤醒（wake 13 ms vs hlt 287 µs），门必须以
    // hypervisor 位为判据。真机门开时 idle_wait(depth≥2) 走 MONITOR/MWAIT hint 态。
    let (mw_open, mw_hyp, mw_sub) = berry_hal_x86_64::mwait_probe();
    serial_puts(b"X86 MWAIT-GATE open=");
    put_dec(mw_open as u32);
    serial_puts(b" hypervisor=");
    put_dec(mw_hyp as u32);
    serial_puts(b" substates=0x");
    put_hex32(mw_sub);
    serial_puts(if mw_open { b" mwait=C2+" } else { b" hlt-only" });
    serial_puts(b"\n");
}
