//! PSCI 探测与 SYSTEM_SUSPEND 深睡面（PM-16 §4.4 步3 / sim-S3）。
//!
//! HVC conduit 钉板同 [`crate::smp`]（S-0/S-1：默认机型 boot EL1、QEMU
//! `-kernel` 路）；EFI/handoff 路与 EL2 机型门住不发（conduit 归固件管 /
//! 分型未实测——`smp_bringup` 同款盒子）。探测 = PSCI_VERSION 正向对照
//!（conduit 活证诊断行）+ PSCI_FEATURES(SYSTEM_SUSPEND) 三档现实表：
//! TCG virt = FEATURES 返 -1 → `PSCI susp=0`（本刀实测）；KVM = 待 spike
//!（预期 susp=1）；真机 = 待硬件 v2（详 `docs/PM仿真S3断言实施设计-v1.0.md`）。

use core::arch::asm;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::smp::BOOT_EL;
use crate::{uart_put_dec, uart_puts};

// W3-Q72：判定律单源迁 berry-psface（host 钉板）——HVC 臂/诊断行/原子缓存
// 留壳在此。fnid/最小版本门/路由门/FEATURES 侦察/SYSTEM_OFF 能力判全在
// psface；本文件只保留物理臂与 re-export。
pub use berry_psface::{
    features_suspend_supported, off_supported_from, probe_route, version_major, version_minor,
    version_valid, cpu_suspend_supported, cstate_power_state, power_state_is_standby, probe_route_with, ProbeRoute,
    PSCI_FEATURES_FNID, PSCI_SYSTEM_OFF_FNID,
    PSCI_SYSTEM_SUSPEND_FNID, PSCI_VERSION_FNID, PSCI_VERSION_MIN, PSCI_CPU_SUSPEND_FNID,
};

/// 深睡能力探测结果缓存（probe 尾单写点，此后只读；ktest PWRDEG /
/// request_deep_sleep 降级门的消费面）。
static PSCI_SUSPEND_SUPPORTED: AtomicBool = AtomicBool::new(false);
/// K3 刀 3-2：`CPU_SUSPEND` 可用（`FEATURES(CPU_SUSPEND) == 0`）。TCG virt 下 FEATURES 对
/// 所有函数返 -1 → false → `idle_wait` 走 wfi；KVM/真机预期 true。
static PSCI_CPU_SUSPEND_SUPPORTED: AtomicBool = AtomicBool::new(false);

/// K3 刀 3-2：`CPU_SUSPEND` 是否可用——`idle_wait(depth)` 的门。
pub fn cpu_suspend_ok() -> bool {
    PSCI_CPU_SUSPEND_SUPPORTED.load(Ordering::Relaxed)
}

// ── 刀 3-4：PSCI conduit（HVC / SMC）按 DT `/psci` 分流 ───────────────────────────
// 0 = HVC（QEMU virt `-kernel`：boot EL1、EL2 仿真 PSCI）；1 = SMC（真板：ATF 在 EL3、内核在 EL2）。
// boot 单写者（DT 到手时置一次，再重探）；所有 PSCI 调用点（hvc_call / hvc_call2 / 汇编包装 /
// smp CPU_ON）读同一字节分流。QEMU 上恒 0——零漂移；SMC 路在 QEMU 无法执行（无 EL3 → UNDEF），
// 只能钉路由律与标志读写。
#[no_mangle]
pub static CONDUIT_SMC: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// 当前 conduit 是否 SMC。
pub fn conduit_smc() -> bool {
    CONDUIT_SMC.load(core::sync::atomic::Ordering::Acquire) != 0
}

/// 置 conduit（boot 单写者；DT 到手时调一次，随后 [`reprobe_with_smc`]）。
pub fn set_conduit_smc(v: bool) {
    CONDUIT_SMC.store(v as u8, core::sync::atomic::Ordering::Release);
}

/// DT 说要换 conduit 时：置位并重探（同一 boot 静默窗；缓存原子重写无并发）。返 true = 换了。
pub fn reprobe_with_smc(want_smc: bool, efi_boot: bool) -> bool {
    if want_smc == conduit_smc() {
        return false;
    }
    set_conduit_smc(want_smc);
    probe(efi_boot);
    true
}

/// K3 刀 3-2：两参 conduit 调用（`CPU_SUSPEND(power_state, entry_address)`——`hvc_call` 只有 x1）。
fn hvc_call2(fnid: u64, x1: u64, x2: u64) -> i64 {
    let ret: u64;
    unsafe {
        asm!(
            // 刀 3-4：x17 读 conduit 字节分流（x17 是 SMCCC 可破坏寄存器，不是输入）。
            "adrp x17, {c}",
            "add x17, x17, :lo12:{c}",
            "ldrb w17, [x17]",
            "cbz w17, 1f",
            "smc #0",
            "b 2f",
            "1: hvc #0",
            "2:",
            c = sym CONDUIT_SMC,
            inout("x0") fnid => ret,
            inout("x1") x1 => _,
            inout("x2") x2 => _,
            out("x3") _, out("x4") _, out("x5") _, out("x6") _, out("x7") _,
            out("x8") _, out("x9") _, out("x10") _, out("x11") _,
            out("x12") _, out("x13") _, out("x14") _, out("x15") _,
            out("x16") _, out("x17") _,
            options(nomem, nostack),
        );
    }
    ret as i64
}

/// K3 刀 3-2：单核深睡——`CPU_SUSPEND(power_state, entry_pa)`。唤醒后 CPU 从 `entry_pa`
/// （**物理地址**、MMU 关、EL1）跑——调用方给的 stub 要自己开 MMU/回 idle 环。本函数
/// 只发调用；返回值 = PSCI 码（0 = 成功进过深睡并唤醒；-1 NOT_SUPPORTED；-2 INVALID_PARAMS；
/// -3 DENIED；-4 ALREADY_ON）。**调用前须 `cpu_suspend_ok()`**。
/// K3 刀 3-2：`CPU_SUSPEND` 唤醒入口的**物理地址**——0 = 未装（`idle_wait` 退化 wfi）。
/// 刀 3-3 落 stub 后返真值：一个 EL1/PA 的汇编入口，唤醒后重开 MMU、恢复 idle 环。
pub fn suspend_entry_pa() -> u64 {
    0
}

pub fn cpu_suspend_hvc(power_state: u64, entry_pa: u64) -> i64 {
    if !cpu_suspend_ok() {
        return -1;
    }
    hvc_call2(PSCI_CPU_SUSPEND_FNID, power_state, entry_pa)
}

// ── K3 刀 3-3 件 1：`cpu_suspend` 汇编包装（上下文存取）────────────────────────────
// 刀 3-2b 的 standby 路径不需要它（PSCI：standby 保上下文、返调用者）；power down 态唤醒后
// 从 entry（PA、MMU 关）续，入口最终跳回这里的"恢复"段。QEMU 对 CPU_SUSPEND 一律当 WFI
// 返调用者（target/arm/tcg/psci.c）——所以 QEMU 能钉的是：**存段写对、恢复段不炸、寄存器
// 金丝雀无损**；入口本身（件 2）结构性验不到，`suspend_entry_pa()` 仍返 0（门关）。

/// 唤醒上下文（每核一份；`context_id` 传它）。偏移由 `berry_psci_cpu_suspend` 汇编钉死：
/// 0..80 x19–x28、80 x29、88 sp、96 lr（SMCCC 不保证 x30——AAPCS64 caller-saved）、104/112 ttbr0/1、
/// 120/128 tcr/mair。**不存 d8–d15**：内核按无 FP
/// 目标编译、EL1 下 FPSIMD 指令受 CPACR 门控（ktest 里 `stp d8, d9` 实测触发异常停机）——
/// 内核态没有自己的 FP 活值，user 的 FPSIMD 态在切换原语里存取，不在这里。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SuspendCtx {
    pub x19_x28: [u64; 10],
    pub x29: u64,
    pub sp: u64,
    pub lr: u64,
    pub ttbr0_el1: u64,
    pub ttbr1_el1: u64,
    pub tcr_el1: u64,
    pub mair_el1: u64,
}

impl SuspendCtx {
    /// 全零（哨兵用）。
    pub const ZERO: Self = Self {
        x19_x28: [0; 10],
        x29: 0,
        sp: 0,
        lr: 0,
        ttbr0_el1: 0,
        ttbr1_el1: 0,
        tcr_el1: 0,
        mair_el1: 0,
    };
}

/// 编译期钉汇编偏移（改字段序必须同步改 asm）。
const _: () = {
    assert!(core::mem::offset_of!(SuspendCtx, x29) == 80);
    assert!(core::mem::offset_of!(SuspendCtx, sp) == 88);
    assert!(core::mem::offset_of!(SuspendCtx, lr) == 96);
    assert!(core::mem::offset_of!(SuspendCtx, ttbr0_el1) == 104);
    assert!(core::mem::offset_of!(SuspendCtx, tcr_el1) == 120);
    assert!(core::mem::size_of::<SuspendCtx>() == 136);
};

/// 每核上下文（高半 .bss；本核独占写、boot 期单写者清零后不再整体写）。
static mut SUSPEND_CTX: [SuspendCtx; crate::smp::MAX_CPUS_V2] = [SuspendCtx::ZERO; crate::smp::MAX_CPUS_V2];

/// 本核上下文（`&'static mut`——本核独占；调用方在 IRQ 屏蔽窗内使用）。
///
/// # Safety
/// 只被本核在 IRQ 屏蔽窗内取用；跨核不得写。
pub unsafe fn suspend_ctx() -> &'static mut SuspendCtx {
    // SAFETY: 调用契约——下标为本核号（< MAX_CPUS_V2），本核独占该槽。
    unsafe { &mut *(&raw mut SUSPEND_CTX[crate::smp::cpu_id()]) }
}

core::arch::global_asm!(
    // 显式回高半：同 crate 前一个 global_asm（smp.rs `secondary_entry`）把汇编器的当前段切到
    // `.text.boot`，LLVM 的模块级汇编是拼接的——不显式设段就会继承低半（实测：符号落到
    // 0x4000_01f4，高半调用 → 无低半映射 → I-abort）。件 2 的唤醒入口再显式放 `.text.boot`。
    ".section .text.psci, \"ax\"",
    ".globl berry_psci_cpu_suspend",
    ".type berry_psci_cpu_suspend, %function",
    // x0 = power_state, x1 = entry_pa, x2 = ctx（本核 VA）, x3 = context_id（ctx 的 PA——MMU 关的入口要用），
    // x4 = 本核主栈顶（`smp::cpu_stack_top()`——栈帧清 PoC 的界）。
    // 返：x0 = PSCI 码。power down 真唤醒不回"返回路径"——从件 2 入口恢复后跳回 .Lrestore。
    "berry_psci_cpu_suspend:",
    "    stp x19, x20, [x2, 0]",
    "    stp x21, x22, [x2, 16]",
    "    stp x23, x24, [x2, 32]",
    "    stp x25, x26, [x2, 48]",
    "    stp x27, x28, [x2, 64]",
    "    str x29, [x2, 80]",
    "    mov x9, sp",
    "    str x9, [x2, 88]",
    "    str x30, [x2, 96]",
    "    mrs x10, ttbr0_el1",
    "    mrs x11, ttbr1_el1",
    "    stp x10, x11, [x2, 104]",
    "    mrs x10, tcr_el1",
    "    mrs x11, mair_el1",
    "    stp x10, x11, [x2, 120]",
    // 真断电前置（Linux __cpu_suspend 的 clean-to-PoC 同款）：power down 丢 L1 脏行——上下文
    // 136 B = 3 条 64 B 线，先 dc civac 刷到 PoC 再发 HVC。QEMU TCG 当 no-op（ktest 零差别）。
    "    dc civac, x2",
    "    add x10, x2, 64",
    "    dc civac, x10",
    "    add x10, x2, 128",
    "    dc civac, x10",
    // 栈帧半边：从当前 sp（向下对齐到线）清到**真实栈顶**（x4 = `cpu_stack_top()`）——idle 调用链
    //（idle 环 → idle_wait → cpu_suspend_ctx → 包装）各帧的 x29/x30 推栈是 L1 脏行，恢复段 ret
    // 往上走前它们必须在内存。release 不保帧指针走不了 x29 链，按界清；顶 ≤ sp 的病态输入跳过。
    "    mov x10, sp",
    "    bic x10, x10, 63",
    "    cmp x4, x10",
    "    b.ls .Lpsi_cleaned",
    "    sub x11, x4, x10",
    "    add x11, x11, 63",
    "    lsr x11, x11, 6",
    ".Lpsi_clean_stack:",
    "    dc civac, x10",
    "    add x10, x10, 64",
    "    subs x11, x11, 1",
    "    b.ne .Lpsi_clean_stack",
    ".Lpsi_cleaned:",
    "    dsb sy",
    "    mov x19, x2",           // ctx 藏进已保存的 x19（SMCCC 允许破坏 x0–x17）
    "    movz x0, 0x1",          // x0 = PSCI_CPU_SUSPEND fnid 0x8400_0001（x1/x2/x3 已就位）——
    "    movk x0, 0x8400, lsl 16", // 漏装时 x0=power_state=0 → 非 PSCI 号 → HVC 落到客体异常向量（ktest 实测停机）
    "    hvc #0",
    ".globl berry_psci_restore",
    "berry_psci_restore:",      // ← 件 2 的入口重开 MMU 后带 x19 = ctx 跳回这里
    "    mov x2, x19",
    "    ldp x19, x20, [x2, 0]",
    "    ldp x21, x22, [x2, 16]",
    "    ldp x23, x24, [x2, 32]",
    "    ldp x25, x26, [x2, 48]",
    "    ldp x27, x28, [x2, 64]",
    "    ldr x29, [x2, 80]",
    "    ldr x9, [x2, 88]",
    "    mov sp, x9",
    "    ldr x30, [x2, 96]",
    "    ret",
    // 金丝雀：x0..x3 透传给包装；先把 x19–x29 钉成 0xC0DE00nn，调完比对，
    // 返第一个不符的寄存器号（19..=29），全对返 0。
    ".globl berry_psci_suspend_canary",
    ".type berry_psci_suspend_canary, %function",
    "berry_psci_suspend_canary:",
    // 先存调用者的 x19–x28（Rust 把 ctx 等指针放 callee-saved；金丝雀常量不还原 = 调用者解引用 0xC0DE00xx
    // → D-abort，实测）。帧 96 B（16 对齐）。
    "    stp x29, x30, [sp, -96]!",
    "    stp x19, x20, [sp, 16]",
    "    stp x21, x22, [sp, 32]",
    "    stp x23, x24, [sp, 48]",
    "    stp x25, x26, [sp, 64]",
    "    stp x27, x28, [sp, 80]",
    "    movz x19, 0x13",  "    movk x19, 0xC0DE, lsl 16",
    "    movz x20, 0x14",  "    movk x20, 0xC0DE, lsl 16",
    "    movz x21, 0x15",  "    movk x21, 0xC0DE, lsl 16",
    "    movz x22, 0x16",  "    movk x22, 0xC0DE, lsl 16",
    "    movz x23, 0x17",  "    movk x23, 0xC0DE, lsl 16",
    "    movz x24, 0x18",  "    movk x24, 0xC0DE, lsl 16",
    "    movz x25, 0x19",  "    movk x25, 0xC0DE, lsl 16",
    "    movz x26, 0x1A",  "    movk x26, 0xC0DE, lsl 16",
    "    movz x27, 0x1B",  "    movk x27, 0xC0DE, lsl 16",
    "    movz x28, 0x1C",  "    movk x28, 0xC0DE, lsl 16",
    "    mov x29, xzr",    "    movk x29, 0xC0DE, lsl 16",
    "    bl berry_psci_cpu_suspend",   // 同一 asm 块内直调（不经 Rust 函数指针——高半 ADRP 距离踩过链接器红）
    "    movz x16, 0x13",  "    movk x16, 0xC0DE, lsl 16",  "    cmp x19, x16",  "    b.ne .Lcan_bad",
    "    movz x16, 0x14",  "    movk x16, 0xC0DE, lsl 16",  "    cmp x20, x16",  "    b.ne .Lcan_bad",
    "    movz x16, 0x15",  "    movk x16, 0xC0DE, lsl 16",  "    cmp x21, x16",  "    b.ne .Lcan_bad",
    "    movz x16, 0x16",  "    movk x16, 0xC0DE, lsl 16",  "    cmp x22, x16",  "    b.ne .Lcan_bad",
    "    movz x16, 0x17",  "    movk x16, 0xC0DE, lsl 16",  "    cmp x23, x16",  "    b.ne .Lcan_bad",
    "    movz x16, 0x18",  "    movk x16, 0xC0DE, lsl 16",  "    cmp x24, x16",  "    b.ne .Lcan_bad",
    "    movz x16, 0x19",  "    movk x16, 0xC0DE, lsl 16",  "    cmp x25, x16",  "    b.ne .Lcan_bad",
    "    movz x16, 0x1A",  "    movk x16, 0xC0DE, lsl 16",  "    cmp x26, x16",  "    b.ne .Lcan_bad",
    "    movz x16, 0x1B",  "    movk x16, 0xC0DE, lsl 16",  "    cmp x27, x16",  "    b.ne .Lcan_bad",
    "    movz x16, 0x1C",  "    movk x16, 0xC0DE, lsl 16",  "    cmp x28, x16",  "    b.ne .Lcan_bad",
    "    movz x16, 0x00",  "    movk x16, 0xC0DE, lsl 16",  "    cmp x29, x16",  "    b.ne .Lcan_bad",
    "    mov x0, 0",
    "    b .Lcan_out",
    ".Lcan_bad:",
    "    and x0, x16, 0xffff",      // 不符的寄存器号 = 常量低 16 位
    ".Lcan_out:",
    "    ldp x19, x20, [sp, 16]",
    "    ldp x21, x22, [sp, 32]",
    "    ldp x23, x24, [sp, 48]",
    "    ldp x25, x26, [sp, 64]",
    "    ldp x27, x28, [sp, 80]",
    "    ldp x29, x30, [sp], 96",
    "    ret",
);

core::arch::global_asm!(
    // 件 2 的后半（高半、MMU 已开、x19 = ctx **VA**）：把真实表装回去（身份表只是过桥），
    // rc = 0，跳恢复段。QEMU 可测：ktest 直接从高半调它（`berry_psi_resume_sim`）。
    ".section .text.psci, \"ax\"",
    ".globl berry_psci_resume_finish",
    ".type berry_psci_resume_finish, %function",
    "berry_psci_resume_finish:",
    "    ldr x1, [x19, 104]",
    "    ldr x2, [x19, 112]",
    "    msr ttbr0_el1, x1",
    "    msr ttbr1_el1, x2",
    "    ldr x1, [x19, 120]",
    "    ldr x2, [x19, 128]",
    "    msr tcr_el1, x1",
    "    msr mair_el1, x2",
    "    tlbi vmalle1is",
    "    dsb nsh",
    "    ic iallu",                  // core 复位后 IC 语义（Linux cpu_do_resume 同款）；TLB 已刷
    "    dsb nsh",
    "    isb",
    "    mov x0, 0",                 // 唤醒 = PSCI SUCCESS
    "    b berry_psci_restore",
    // ktest 模拟：x0 = ctx（VA）。把 lr/sp 钉到本帧的落点，走 finish → restore → 落点 → 回调用者。
    ".globl berry_psi_resume_sim",
    ".type berry_psi_resume_sim, %function",
    "berry_psi_resume_sim:",
    "    mov x10, x0",               // ctx
    "    stp x19, x20, [x10, 0]",    // 调用者当前的 x19–x28/x29 进槽——restore 后原样回调用者
    "    stp x21, x22, [x10, 16]",   // （不然 callee-saved 被槽里的旧常量顶掉 → 调用者 D-abort）
    "    stp x23, x24, [x10, 32]",
    "    stp x25, x26, [x10, 48]",
    "    stp x27, x28, [x10, 64]",
    "    str x29, [x10, 80]",
    "    stp x29, x30, [sp, -16]!",  // 落点从这里找回真返回地址
    "    adr x1, .Lpsi_land",
    "    str x1, [x10, 96]",         // ctx.lr = 落点
    "    mov x1, sp",
    "    str x1, [x10, 88]",         // ctx.sp = 本帧（restore 后落点在同一 sp 上）
    "    mov x19, x10",
    "    b berry_psci_resume_finish",
    ".Lpsi_land:",
    "    ldp x29, x30, [sp], 16",
    "    ret",                       // x0 = 0（finish 置）回调用者
    // QEMU 过桥演练（ktest）：高半桥——存调用者寄存器、lr/sp 钉落点（表不碰：ctx 里是包装在
    // 暂停时存的**真实**表——此刻 TTBR0 已被 ktest 换成身份表，再存就把身份表当真值带回来了，
    // 实测 rc=0 但 ttbr0 留在 BOOT_L1），然后跳低半
    // 演练蹦床（经指针字取 PA——身份表已由 ktest 临时装回 TTBR0）。蹦床关 MMU → 跳真入口 →
    // 入口过桥开 MMU → 高半 finish 装回真实表 → 恢复段 → 落点。
    ".section .rodata.psi_sim, \"a\"",
    ".globl berry_psi_off_sim_pa_word",
    "berry_psi_off_sim_pa_word:",
    "    .quad berry_psi_off_sim",
    ".globl berry_boot_l1_pa_word",
    "berry_boot_l1_pa_word:",
    "    .quad BOOT_L1",
    ".section .text.psci, \"ax\"",
    ".globl berry_psi_off_bridge",
    ".type berry_psi_off_bridge, %function",
    "berry_psi_off_bridge:",        // x0 = ctx VA
    "    mov x10, x0",
    "    stp x19, x20, [x10, 0]",
    "    stp x21, x22, [x10, 16]",
    "    stp x23, x24, [x10, 32]",
    "    stp x25, x26, [x10, 48]",
    "    stp x27, x28, [x10, 64]",
    "    str x29, [x10, 80]",
    "    stp x29, x30, [sp, -16]!",
    "    adr x1, .Lpsi_land",
    "    str x1, [x10, 96]",
    "    mov x1, sp",
    "    str x1, [x10, 88]",
    "    ldr x11, =berry_psi_off_sim_pa_word",
    "    ldr x11, [x11]",
    "    mov x0, x10",               // ctx VA → 蹦床换算 PA
    "    br x11",
);

core::arch::global_asm!(
    // 件 2 入口（K3 刀 3-3）：固件唤醒后从 **PA、EL1、MMU 关、cache 关、x0 = context_id（ctx PA）**
    // 跑到这里。放 `.text.boot` 低半（VMA==PA，`suspend_entry_pa` 直取符号值）。流程（Linux
    // `__cpu_resume`/`cpu_do_resume` 同构）：BOOT_L1 身份表临时过桥开 MMU → PC 换算高半 VA 续 →
    // 高半把 ctx 里的真实表装回 → 恢复段。**门关**（`suspend_entry_pa()` 仍 0）——QEMU 的
    // CPU_SUSPEND 永远返调用者、从不跳入口（target/arm/tcg/psci.c），这段只能真机验；后半
    // （finish/restore）由 ktest `berry_psi_resume_sim` 从高半直接钉。真机前置见电源草案 2.6d
    //（GICR_WAKER / dc civac / ic / 唤醒源 / 簇 refcount）。
    // 高半 Rust 直取低半符号地址越 ADRP ±4GB（2b-1 双向坑）——入口 PA 经高半 .rodata 指针字间接取
    //（`__smp_sec_entry` 同法）。
    ".section .rodata.psci_entry, \"a\"",
    ".globl berry_psci_resume_pa_word",
    "berry_psci_resume_pa_word:",
    "    .quad berry_psci_resume",
    ".section .text.boot, \"ax\"",
    ".globl berry_psci_resume",
    ".type berry_psci_resume, %function",
    "berry_psci_resume:",
    "    mov x19, x0",              // ctx PA 暂存（x19 在恢复段才从 ctx 装回）
    "    ldr x1, [x19, 112]",       // ctx.ttbr1（高半内核表——唤醒后一直要用）
    "    ldr x2, [x19, 120]",       // ctx.tcr
    "    ldr x3, [x19, 128]",       // ctx.mair
    "    msr mair_el1, x3",
    "    msr tcr_el1, x2",
    "    msr ttbr1_el1, x1",
    "    bl boot_l1_pa",            // x0 = 身份表 PA（低半 Rust 口，±128MB 内）——过桥用
    "    msr ttbr0_el1, x0",
    "    tlbi vmalle1",
    "    dsb nsh",
    "    isb",
    "    movz x1, 0x1005",          // SCTLR_ENABLE = M|C|I(1<<12)|1<<23 → 0x801005
    "    movk x1, 0x80, lsl 16",
    "    msr sctlr_el1, x1",
    "    isb",
    "    adr x16, .Lpsi_va",        // 此刻仍按 PA 执行（身份映射）；换算成高半 VA
    "    ldr x17, =0xFFFFFF8000000000",
    "    add x16, x16, x17",
    "    add x19, x19, x17",        // x19 = ctx PA → VA
    "    br x16",
    ".Lpsi_va:",                    // 已在高半别名上执行
    "    ldr x16, =berry_psci_resume_finish",  // 跨段间接跳（低半/高半静态 VMA 相距 >128MB，直 b 越界）
    "    br x16",
    // 演练蹦床（低半 VMA==PA，身份映射下被高半桥 br 进来）：ctx VA → PA，关 MMU（此刻 PC==PA），
    // 跳真入口。模拟的是"固件从 entry_PA 以 x0 = context_id 续跑"的那一刻。
    ".globl berry_psi_off_sim",
    ".type berry_psi_off_sim, %function",
    "berry_psi_off_sim:",           // x0 = ctx VA
    "    ldr x1, =0xFFFFFF8000000000",
    "    sub x0, x0, x1",           // ctx PA（高半 .bss：VMA − KERNEL_VA_BASE == LMA）
    "    dsb sy",
    "    isb",
    "    msr sctlr_el1, xzr",       // MMU 关（与固件唤醒时同态：M=C=I=0）
    "    isb",
    "    b berry_psci_resume",
);

extern "C" {
    /// 件 2 入口的 PA 指针字（高半 .rodata；内容 = 低半 `berry_psci_resume` 的绝对地址 = PA）。
    static berry_psci_resume_pa_word: u64;
    /// 演练蹦床 / 身份表的 PA 指针字。
    static berry_psi_off_sim_pa_word: u64;
    static berry_boot_l1_pa_word: u64;
    /// QEMU 过桥演练桥（x0 = ctx VA）→ 蹦床 → 真入口 → 回到调用者（x0 = 0）。**前置**：调用者已把
    /// `BOOT_L1` 装回 TTBR0（低半身份映射在位）。
    fn berry_psi_off_bridge(ctx: *mut SuspendCtx) -> i64;
    /// 件 2 后半（高半；x19 = ctx VA）——只由 `berry_psi_resume_sim`（ktest）与入口调。
    fn berry_psci_resume_finish();
    /// ktest 模拟：x0 = ctx VA → finish → restore → 落点 → 回调用者（x0 = 0）。
    fn berry_psi_resume_sim(ctx: *mut SuspendCtx) -> i64;
    /// `CPU_SUSPEND` 包装：x0 = power_state、x1 = entry_pa、x2 = ctx、x3 = context_id。
    fn berry_psci_cpu_suspend(power_state: u64, entry_pa: u64, ctx: *mut SuspendCtx, context_id: u64, stack_top: u64) -> i64;
    /// 金丝雀：调包装一次，返第一个不符的 callee-saved 寄存器号（0 = 全对）。
    fn berry_psci_suspend_canary(power_state: u64, entry_pa: u64, ctx: *mut SuspendCtx, context_id: u64, stack_top: u64) -> u64;
}

/// K3 刀 3-3 件 1：带上下文的 `CPU_SUSPEND`（本核槽；`context_id` 暂传 ctx 的 VA——件 2 的入口
/// 在 MMU 关下要 PA，翻门时改成 `.text.boot` 低半 VMA==PA 或常量偏移换算）。
///
/// # Safety
/// IRQ 屏蔽、本核独占槽；调用方保证 `cpu_suspend_ok()`；须有唤醒源（WFI 语义）。
pub unsafe fn cpu_suspend_ctx(power_state: u64, entry_pa: u64) -> i64 {
    let ctx: *mut SuspendCtx = suspend_ctx();
    // SAFETY: 调用契约——ctx 非空、本核槽；entry_pa = 0 时固件只按 standby/WFI 语义处理（QEMU）。
    unsafe { berry_psci_cpu_suspend(power_state, entry_pa, ctx, ctx as u64, crate::smp::cpu_stack_top() as u64) }
}

/// 件 2 入口的 PA（`.text.boot` 低半 VMA==PA → 符号值即 PA）。**只给 ktest 钉放置与真机翻门用**——
/// [`suspend_entry_pa`] 仍返 0（门关），生产 idle 的 power down 态照旧退化 wfi。
pub fn resume_entry_pa_gated() -> u64 {
    // SAFETY: 静态指针字，链接期定值，只读。
    unsafe { (&raw const berry_psci_resume_pa_word).read() }
}

/// 身份表 `BOOT_L1` 的 PA（指针字读；ktest 演练装回 TTBR0 用）。
pub fn boot_l1_pa_gated() -> u64 {
    // SAFETY: 静态指针字，链接期定值，只读。
    unsafe { (&raw const berry_boot_l1_pa_word).read() }
}

/// QEMU 过桥演练（ktest）：**前置**——调用者已 `msr ttbr0_el0/1 = BOOT_L1` 装回身份映射。
/// 桥把调用者寄存器 + 真实表存进 ctx → 低半蹦床关 MMU → 真入口 `berry_psci_resume`（MMU 关、
/// x0 = ctx PA）→ 过桥开 MMU → 高半 finish 装回真实表 → 恢复段 → 回调用者（x0 = 0）。
///
/// # Safety
/// 单核、IRQ 屏蔽、身份映射已装回；ctx 为本核槽。
pub unsafe fn resume_off_sim(ctx: &mut SuspendCtx) -> i64 {
    // SAFETY: 调用契约——前置已满足，ctx 非空。
    unsafe { berry_psi_off_bridge(ctx as *mut SuspendCtx) }
}

/// K3 刀 3-3：power down 态的完整序列——`gic::cpu_pm_save` → `cpu_pm_enter`（握手不成直接回 -3、
/// 不进）→ 带上下文的 `CPU_SUSPEND` → 回来（返调用者或从入口续，都落在这条 `bl` 之后）→
/// `cpu_pm_exit` → `cpu_pm_restore`。`st` 活在跨调用的 callee-saved 寄存器里，包装的存/恢复段
/// 保证两条路径都拿到同一个 `st`。GICv2 机型 GIC 两步为空操作。**门仍关**：`idle_wait` 的
/// power down 分支要 `suspend_entry_pa() != 0` 才调到这里。
///
/// # Safety
/// 同 [`cpu_suspend_ctx`]：IRQ 屏蔽、本核独占槽、须有唤醒源。
pub unsafe fn cpu_suspend_pd(power_state: u64, entry_pa: u64) -> i64 {
    let st = crate::gic::cpu_pm_save();
    if !crate::gic::cpu_pm_enter() {
        if let Some(s) = st {
            crate::gic::cpu_pm_restore(&s);
        }
        return -3; // PSCI DENIED 口径：没握成就当被拒，调用方照旧 wfi
    }
    // 前置⑤·簇 refcount：请求簇级（power_level ≥ 1）时先清点——兄弟核还醒着就降级核级；
    // 计数一旦入账（放行或降级都算了）必须配对退出。
    let cpu = crate::smp::cpu_id();
    let level = berry_psface::power_state_level(power_state);
    let (power_state, counted) = if level >= 1 {
        let allowed = crate::smp::cluster_sleep_enter(cpu);
        (if allowed { power_state } else { berry_psface::demote_to_core_level(power_state) }, true)
    } else {
        (power_state, false)
    };
    // SAFETY: 调用契约——同 cpu_suspend_ctx。
    let rc = unsafe { cpu_suspend_ctx(power_state, entry_pa) };
    if counted {
        crate::smp::cluster_sleep_exit(cpu);
    }
    crate::gic::cpu_pm_exit();
    if let Some(s) = st {
        crate::gic::cpu_pm_restore(&s);
    }
    rc
}

/// 件 2 后半的 QEMU 模拟（ktest）：ctx 的 sp/lr 钉到本帧落点，走 finish → 真实表装回 → 恢复段
/// → 落点回调用者。返回 0 = SUCCESS。真机的 MMU 关→开过桥段（`berry_psci_resume` 前半）
/// 结构性验不到（QEMU 不跳入口）。
///
/// # Safety
/// 单核、IRQ 屏蔽；调用前 ctx 已由本核填好（x19–x28 任意值、ttbr0/1/tcr/mair = 当前真实表——
/// finish 会把它们装回去）。调用者须保证 ctx 里的 ttbr/tcr/mair 合法。
pub unsafe fn resume_sim(ctx: &mut SuspendCtx) -> i64 {
    // SAFETY: 调用契约——ctx 非空、系统寄存器值合法。
    unsafe { berry_psi_resume_sim(ctx as *mut SuspendCtx) }
}

/// K3 刀 3-3 件 1 的金丝雀（ktest 用）：同上契约，返回不符寄存器号（0 = 恢复段无损）。
///
/// # Safety
/// 同 [`cpu_suspend_ctx`]。
pub unsafe fn suspend_wrapper_canary(power_state: u64, entry_pa: u64) -> (u64, &'static mut SuspendCtx) {
    let ctx: *mut SuspendCtx = suspend_ctx();
    // SAFETY: 调用契约——包装符号由 global_asm 定义，签名一致。
    let bad = unsafe { berry_psci_suspend_canary(power_state, entry_pa, ctx, ctx as u64, crate::smp::cpu_stack_top() as u64) };
    // SAFETY: 本核槽静态存活；只读视图。
    (bad, unsafe { &mut *ctx })
}

/// **conduit 活性**缓存（probe 尾单写点）：PSCI_VERSION 有效（≥1.0）即
/// 活——SYSTEM_OFF 的能力判据（0.2 起强制函数，不查 FEATURES；比
/// SYSTEM_SUSPEND 的三档现实表宽——TCG 的 susp=0 但 SYSTEM_OFF 在）。
/// 消费面：[`off_supported`] / [`system_off_hvc`] 门。
static PSCI_CONDUIT_ALIVE: AtomicBool = AtomicBool::new(false);

/// 深睡能力读面（probe 缓存；未 probe / 门住路恒 false）。
pub fn suspend_supported() -> bool {
    PSCI_SUSPEND_SUPPORTED.load(Ordering::Relaxed)
}

/// SYSTEM_OFF 能力读面（probe 缓存：conduit 活 = PSCI_VERSION 有效；
/// EFI/非 EL1 门住路与 TCG 无 PSCI 路恒 false——调用方诚实降级）。
pub fn off_supported() -> bool {
    PSCI_CONDUIT_ALIVE.load(Ordering::Relaxed)
}

/// 读 boot asm 钉存的入口 EL（`smp.rs` 同款私有 helper 复制：高半 `.bss`
/// 普通静态量，主核单写点后只读）。
fn boot_el() -> u64 {
    // SAFETY: 读 boot asm 单写点钉存的静态量（此后只读）。
    unsafe { (&raw const BOOT_EL).read_volatile() }
}

/// 模块本地 HVC 调用底座（SMCCC 形——`smp_bringup` CPU_ON 的 asm 钉板同款：
/// x0 inout 装 fnid，参数寄存器按调用各自定，x4-x17 + x18 全 clobber——规范
/// 允许固件不保留，不赌实现保留）。返回 i64（SMCCC 符号语义：-1 =
/// NOT_SUPPORTED）。
fn hvc_call(fnid: u64, x1: u64) -> i64 {
    let ret: u64;
    // SAFETY: 特权指令 HVC（EL1 → 固件 PSCI conduit）；调用窗 = boot DAIF
    // 屏蔽尾窗（probe）或 ktest/PM-03 直调窗，单核静默无并发；
    // 除返回值外全 clobber，无内存副作用。
    unsafe {
        asm!(
            "adrp x17, {c}",
            "add x17, x17, :lo12:{c}",
            "ldrb w17, [x17]",
            "cbz w17, 1f",
            "smc #0",
            "b 2f",
            "1: hvc #0",
            "2:",
            c = sym CONDUIT_SMC,
            inout("x0") fnid => ret,
            inout("x1") x1 => _,
            out("x2") _, out("x3") _,
            out("x4") _, out("x5") _, out("x6") _, out("x7") _,
            out("x8") _, out("x9") _, out("x10") _, out("x11") _,
            out("x12") _, out("x13") _, out("x14") _, out("x15") _,
            out("x16") _, out("x17") _, out("x18") _,
            // Rust asm 默认允许破坏 NZCV（未传 preserves_flags），覆盖 SMCCC
            // “callee 可破坏条件标志”语义；AArch64 无独立 "flags" operand。
        );
    }
    ret as i64
}

/// 32 位值 8 位大写 hex（诊断行专用——[`crate::uart_put_hex64`] 为 16 位
/// 小写全宽，形态不合本行）。装配律单源 berry-numface（W3-Q83）——本函数
/// 只留发射循环。
fn put_hex32_upper(v: u32) {
    let mut buf = [0u8; berry_numface::HEX32_DIGITS];
    berry_numface::write_hex32_upper(v, &mut buf);
    uart_puts(&buf);
}

/// boot 期深睡能力探测（**必须在 ktest::run 之前**——PWRDEG 断言读缓存；
/// EFI/EL2/TCG/KVM 四路同点打印）。
///
/// - 门住路（`efi_boot`——conduit 归固件管；或入口非 EL1——HVC 分型未实测）
///   **不发 HVC**，一行降级 `PSCI susp=0`（带原因后缀，保持子串可 grep）。
/// - EL1 路：PSCI_VERSION 有效（≥0x00010000）→ 打诊断行 `PSCI version 0x…`
///   （非标记，hex 大写——conduit 活的正向对照）；无效 → `PSCI susp=0`。
///   有效时再 PSCI_FEATURES(SYSTEM_SUSPEND)：返 0 → `PSCI susp=1`；否则
///   （TCG：无 PSCI_FEATURES 实现，返 -1）→ `PSCI susp=0`。
///
/// 打印走与相邻 boot 行同款 UART 路径（`BerryOS boot` 同期窗口）。
pub fn probe(efi_boot: bool) {
    // 路由门单源（psface）：EFI 门 → 非 EL1 门 → EL1 探测形。
    let mut supported = false;
    let mut alive = false;
    match berry_psface::probe_route_with(efi_boot, boot_el(), conduit_smc()) {
        ProbeRoute::EfiGated => {
            uart_puts(b"PSCI susp=0 (EFI handoff)\n");
        }
        ProbeRoute::BootElGated(el) => {
            uart_puts(b"PSCI susp=0 (EL");
            uart_put_dec(el);
            uart_puts(b")\n");
        }
        ProbeRoute::Probe => {
            // PSCI_VERSION 是 32 位函数：先截到 u32 位型再判值，不赌 conduit
            // 对 -1 做符号扩展还是零扩展（0xFFFFFFFF 一律 NOT_SUPPORTED）。
            let ver = hvc_call(PSCI_VERSION_FNID, 0) as u32;
            if version_valid(ver) {
                alive = true; // conduit 活证（SYSTEM_OFF 门开——0.2 起强制）
                // 正向对照：conduit 活证（PSCI 1.x 在席）——版本号诊断行。
                uart_puts(b"PSCI version 0x");
                put_hex32_upper(ver);
                uart_puts(b"\n");
                // PSCI_FEATURES(SYSTEM_SUSPEND)：0 = 支持；-1/其它 = 不支持。
                if features_suspend_supported(hvc_call(PSCI_FEATURES_FNID, PSCI_SYSTEM_SUSPEND_FNID))
                {
                    supported = true;
                    uart_puts(b"PSCI susp=1\n");
                } else {
                    uart_puts(b"PSCI susp=0\n");
                }
                // K3 刀 3-2：CPU_SUSPEND 门——与 SYSTEM_SUSPEND 同一次探测、同一个 conduit
                if cpu_suspend_supported(hvc_call(PSCI_FEATURES_FNID, PSCI_CPU_SUSPEND_FNID)) {
                    PSCI_CPU_SUSPEND_SUPPORTED.store(true, Ordering::Relaxed);
                    uart_puts(b"PSCI cpu_suspend=1\n");
                } else {
                    uart_puts(b"PSCI cpu_suspend=0\n");
                }
            } else {
                uart_puts(b"PSCI susp=0\n");
            }
        }
    }
    PSCI_SUSPEND_SUPPORTED.store(supported, Ordering::Relaxed);
    PSCI_CONDUIT_ALIVE.store(alive, Ordering::Relaxed);
}

/// K4：通用三参 SMCCC 调用（x0 = 函数号、x1/x2 入参、返回 x0；x0–x17 按 SMCCC 可破坏）——SCMI 的 SMC 传输
///（`arm,smc-id` + shmem 页号/偏移）与其它固件服务共用。按 conduit 分流（同 PSCI 四个调用点）。
/// 与 `hvc_call` 不同：x1/x2 是**输入**（不是占位），调用方自己解释 x0（SCMI：只认 0 为成功）。
pub fn smccc_call3(fnid: u64, x1: u64, x2: u64) -> u64 {
    let ret: u64;
    // SAFETY: 特权指令 HVC/SMC（EL1 → 固件 conduit）；调用窗 = boot DAIF 屏蔽尾窗或 IRQ 屏蔽的 ktest 窗；
    // 除返回值外全 clobber，无内存副作用。
    unsafe {
        asm!(
            "adrp x17, {c}",
            "add x17, x17, :lo12:{c}",
            "ldrb w17, [x17]",
            "cbz w17, 1f",
            "smc #0",
            "b 2f",
            "1: hvc #0",
            "2:",
            c = sym CONDUIT_SMC,
            inout("x0") fnid => ret,
            inout("x1") x1 => _,
            inout("x2") x2 => _,
            out("x3") _, out("x4") _, out("x5") _, out("x6") _, out("x7") _,
            out("x8") _, out("x9") _, out("x10") _, out("x11") _,
            out("x12") _, out("x13") _, out("x14") _, out("x15") _,
            out("x16") _, out("x17") _,
            options(nostack),
        );
    }
    ret
}

/// SYSTEM_SUSPEND HVC（0xC400000E，HVC64 形；x0 装 fnid；**x1=0 = NULL re-entry**：规范要求返
/// INVALID_PARAMETERS(-3)，实现行为不可假设。SMCCC 语义：成功 = 下电不归，**返回（任何值） = 失败**。
/// 此前用 0x8400000C（那是 CPU_DEFAULT_SUSPEND）——QEMU 回 NOT_SUPPORTED 所以 TCG 一直 susp=0。
pub fn system_suspend_hvc() -> i64 {
    hvc_call(PSCI_SYSTEM_SUSPEND_FNID, 0)
}

/// SYSTEM_OFF HVC（0x84000008——0.2 起强制函数；x1 无参数义恒 0）。
/// SMCCC 语义：成功 = 整机下电**不归**，返回（任何值）= 失败（固件
/// 拒收；PSCI 无错码面——按 NOT_SUPPORTED 处理）。
///
/// 门（[`off_supported`]）：conduit 死（EFI/非 EL1/无 PSCI——probe 缓存
/// 恒 false）**不发 HVC**，返 -1 = NOT_SUPPORTED——调用方（syscall
/// `power_off` → berryctl/launcher 关机键）诚实降级。
///
/// 调用窗纪律：boot probe / ktest 窗之外，本函数从 SVC handler（EL1、
/// IRQ 屏蔽窗内）进入——与 [`system_suspend_hvc`] 的 ktest 直调窗同族
/// （单核静默假设不成立于 SMP：HVC 本身 per-CPU 自安全、全 clobber 声明
/// 齐全；诊断行走 UART 与他核打印理论竞态，v1 关机期单发接受——如实注）。
/// QEMU 受理面（TCG `qemu_system_shutdown_request` / KVM shutdown 事件）
/// = 整机退出，两核竞发 = 两次 shutdown 请求幂等无害。
pub fn system_off_hvc() -> i64 {
    if !off_supported() {
        return -1; // NOT_SUPPORTED（conduit 死——不发 HVC）
    }
    uart_puts(b"PSCI SYSTEM_OFF\n");
    hvc_call(PSCI_SYSTEM_OFF_FNID, 0)
}
