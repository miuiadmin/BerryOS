//! 内核启动入口 `_start`：检测异常级别，从 EL2/EL3 降到 EL1，设早期低半栈、
//! 清 `.bss.boot` 与主体 `.bss`（PA 侧），建表开 MMU（`build_boot_pt`/`enable_mmu`），
//! 换高半主栈后 `br rust_main`——2b-1 起内核主体在高半执行（`内存管理设计.md` §5.1）。
//!
//! 经链接脚本 `ENTRY(_start)` + `KEEP(.text.boot)` 根化；
//! HAL↔kernel 入口 `rust_main` 用 C-ABI 约定（ADR #18），符号名与 asm 精确匹配。
//! 串口标记：走 EL2 路径打 `'2'`、到达 EL1 打 `'1'`（EL3 罕见，桩打 `'3'`）。
use core::arch::global_asm;

global_asm!(
    ".section .text.boot",
    ".globl _start",
    ".type _start,%function",
    "_start:",
    "    mov x19, x0",              // 入口 x0：BRYH 页 / DTB / 0。
    // 早于任何 MMIO：仅采信 BerryBoot 验证过的 v4 PL011 元组，不用外设试读猜板型。
    // 页对齐且落在整页对齐的 RAM 窗内，最大读偏移 252；-kernel 的 x0=0 直接跳过。
    "    mov x21, xzr",             // 板型位（AAPCS callee-saved，跨建表和开 MMU）
    "    ldr x22, ={virt_uart}",     // 三个 EL 的串口标记共用同一 PA
    "    ldr x4, ={ram_base}",
    "    cmp x19, x4",
    "    b.lo .Lvirt_boot",
    "    ldr x4, ={ram_top}",
    "    cmp x19, x4",
    "    b.hs .Lvirt_boot",
    "    tst x19, #0xfff",
    "    b.ne .Lvirt_boot",
    "    ldr w4, [x19]",
    "    ldr w5, =0x42525948",      // HANDOFF_MAGIC
    "    cmp w4, w5",
    "    b.ne .Lvirt_boot",
    "    ldr w4, [x19, #4]",
    "    cmp w4, #4",
    "    b.ne .Lvirt_boot",
    "    ldr w4, [x19, #380]",
    "    ldr w5, ={high_note}",
    "    cmp w4, w5",
    "    b.ne .Llegacy_layout",
    "    ldr w6, [x19, #252]",
    "    ldr x22, [x19, #240]",
    "    mov x21, #3",
    "    cbnz x22, .Lhigh_serial",
    "    cbnz w6, .Lhang",
    "    b .Lboot_el",
    ".Lhigh_serial:",
    "    cmp w6, #2",
    "    b.ne .Lhang",
    "    ldr x5, ={high_uart}",
    "    cmp x22, x5",
    "    b.ne .Lhang",
    "    mov x21, #2",
    "    b .Lboot_el",
    ".Llegacy_layout:",
    "    ldr w4, [x19, #252]",      // early_uart_type = PL011
    "    cmp w4, #2",
    "    b.ne .Lvirt_boot",
    "    ldr x4, [x19, #240]",      // early_uart_paddr
    "    ldr x5, ={alt_uart}",
    "    cmp x4, x5",
    "    b.ne .Lvirt_boot",
    "    mov x21, #1",
    "    mov x22, x5",
    "    b .Lboot_el",              // EFI 单核入口，不按 QEMU 的 MPIDR 假设误入 secondary_entry
    ".Lvirt_boot:",
    "    mrs x1, mpidr_el1",        // S-1 防御位：_start 只应主核（亲和域
    "    tst x1, #0xffffff",        // Aff0..Aff2 bits[23:0] 全 0——0xffffff 为
    "    b.ne secondary_entry",     // 合法掩码立即数）到达；PSCI 副核入口 =
                                    // secondary_entry（smp.rs）；他核落此
                                    // （spin-table 类入口——含偶数 Aff0/双簇
                                    // Aff1≠0 型拓扑，单测 bit0 防不住）一律
                                    // 按副核路由
    ".Lboot_el:",
    "    mrs x0, CurrentEL",        // EL 检测要占 x0；x19 为 AAPCS callee-saved，
    "    lsr x0, x0, #2",           // x0 = 异常级别 (1/2/3)
    "    mov x20, x0",              // S-1：钉存**入口** EL 过降级路径（eret 不动
    "    cmp x0, #2",               // GPR；x20 callee-saved 跨 build_boot_pt/
    "    b.eq .Lfrom_el2",          // enable_mmu 两 bl 存活）——.Lbss_done 处落
    "    cmp x0, #3",               // BOOT_EL（smp.rs conduit 分型门）。
    "    b.eq .Lfrom_el3",
    "    b .Lat_el1",

    // ---- 从 EL2 降到 EL1 ----
    ".Lfrom_el2:",
    "    mrs x0, sctlr_el2",
    "    bic x0, x0, #1",              // 清 M 位：关 EL2 MMU
    "    msr sctlr_el2, x0",
    "    isb",
    "    tlbi alle2",
    "    dsb sy",
    "    isb",
    "    movz x0, #0x8000, lsl #16",   // HCR_EL2.RW=1 → EL1 为 AArch64
    "    msr hcr_el2, x0",
    "    msr sctlr_el1, xzr",          // EL1 MMU 干净状态
    "    isb",
    "    mov x1, x22",         // 串口标记 '2'：走了 EL2 路径
    "    mov x0, #0x32",
    "    cbz x1, 7f",
    "    str w0, [x1]",
    "7:",
    "    ldr x0, =.Lat_el1",
    "    msr elr_el2, x0",
    "    mov x0, #0x3c5",              // EL1h + DAIF 屏蔽
    "    msr spsr_el2, x0",
    "    eret",

    // ---- EL3（QEMU virt 默认不出现；桩，Phase 1+ 补正确 EL3→EL2→EL1）----
    ".Lfrom_el3:",
    "    mov x1, x22",
    "    mov x0, #0x33",               // 串口标记 '3'
    "    cbz x1, 7f",
    "    str w0, [x1]",
    "7:",
    "    b .Lfrom_el2",

    // ---- EL1 入口（直达 或 eret 后）----
    ".Lat_el1:",
    "    mov x1, x22",         // 串口标记 '1'：到达 EL1
    "    mov x0, #0x31",
    "    cbz x1, 7f",
    "    str w0, [x1]",
    "7:",
    "    msr daifset, #0xf",           // 屏蔽 D/A/I/F：EL1 直入路继承 reset DAIF=0
    "    isb",                         // （解蔽）——与 EL2 路 eret SPSR=0x3c5 对齐；
                                     // 「boot DAIF 屏蔽直到 enable_irq」契约双径归
                                     // 一（S-3a probe ③ daif 锚实测 entry=1 揪出）
    "    movz x0, #0x30, lsl #16",     // CPACR_EL1.FPEN=0b11：显式开 EL1 FP/SIMD（ADR #34）
    "    msr cpacr_el1, x0",           // 消 reset 依赖：QEMU 8.2 reset=FPEN 0（架构值），
    "    isb",                         // 编译器 SIMD memset 一执行即 EC=0x07 陷阱（CI 实测）；
    "    ldr x0, =__boot_stack_top",   // QEMU 11 reset 宽容。用户态 FP 陷+保存归 Phase 2b。
    "    mov sp, x0",                  // 早期低半栈（VMA==LMA）：EL 检测到此全程用它
    "    ldr x0, =__boot_bss_start",   // 清 .bss.boot（4 张页表，低半 VMA==PA）
    "    ldr x1, =__boot_bss_end",
    ".Lbss_boot:",
    "    cmp x0, x1",
    "    b.ge .Lbss_boot_done",
    "    str xzr, [x0], #8",
    "    b .Lbss_boot",
    ".Lbss_boot_done:",
    "    ldr x0, =__bss_start_pa",     // 清主体 .bss：其 VMA 在高半，MMU 未开 → 走 PA 侧
    "    ldr x1, =__bss_end_pa",       // （镜像布局：PA = VMA - KERNEL_VA_BASE = LMA）
    ".Lbss:",
    "    cmp x0, x1",
    "    b.ge .Lbss_done",
    "    str xzr, [x0], #8",
    "    b .Lbss",
    ".Lbss_done:",
    "    ldr x1, =BOOT_EL",         // S-1：入口 EL 落 BOOT_EL（smp.rs 高半 .bss
    "    ldr x2, =0xFFFFFF8000000000", // ——须经 PA 写（VMA−基址，与上方清零
    "    sub x1, x1, x2",           // 循环同口径）；必须在 .bss 清零**之后**
    "    str x20, [x1]",            //（先清后存）；x20 = _start 钉存的入口 EL
    "    mov x1, x19",                // build_boot_pt(alt, dtb_pa)：x0 DTB 是运行时唯一拓扑源
    "    mov x0, x21",                // build_boot_pt(alt)：低半不取高半静态量
    "    bl build_boot_pt",
    "    bl enable_mmu",
    "    ldr x1, ={board_flag}",       // TTBR1 已开，写高半 AtomicBool 的 0/1
    "    strb w21, [x1]",
    "    msr tpidr_el1, xzr",         // cpu0_init 之前，cpu_id() 的空槽为逻辑核 0
    // PAN 判例（HVF/M 系真硬件）：清 PSTATE.PAN 存量——mmu.rs SPAN=1 只防
    // 「异常注入自动置位」增量；boot 时已置的存量仍需清。CPUID 门控
    // （ID_AA64MMFR1.PAN bits[23:20] ≥ 1 才有 pan 寄存器；TCG A72 v8.0 裸
    // msr pan = UNDEFINED trap 杀 CI smoke）。
    ".arch armv8.2-a+pan",
    "    mrs x1, id_aa64mmfr1_el1",
    "    ubfx x1, x1, #20, #4",
    "    cbz x1, 9f",
    "    msr pan, #0",
    "9:",
    ".arch armv8-a",
    "    ldr x1, =__stack_top",     // 换高半主栈 + 跳高半入口（此后不再回低半执行；
    "    mov sp, x1",               //  本段 VA==PA 走身份 TTBR0，开 MMU 无缝衔接）
    "    ldr x1, =rust_main",       // C-ABI 首参 = 入口 x0（DTB/handoff PA，
    "    mov x0, x19",              // V-1a 起内核按 magic 分流）；x19 跨两个
    "    br x1",                    // extern "C" bl（boot_pt/mmu）存活至此
    ".Lhang:",                         // 绝不返回
    "    wfe",
    "    b .Lhang",
    ".size _start, . - _start",
    ram_base = const crate::RAM_BASE,
    ram_top = const crate::RAM_TOP,
    virt_uart = const crate::UART0_BASE,
    alt_uart = const crate::ALT_UART0_BASE,
    high_uart = const crate::HIGH_UART,
    high_note = const u32::from_le_bytes(*b"HIV3"),
    board_flag = sym crate::ALT_BOARD,
);
