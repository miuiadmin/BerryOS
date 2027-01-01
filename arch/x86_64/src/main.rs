// P7-x0（ADR #41 x86_64 最小集第一刀）：PVH 引导 + 32→64 长模式 + COM1 串口。
// P7-x1（第二刀）：PIT 100Hz + 8259 PIC 重映射 + 最小 IDT——五原语之 2/5 定时器。
// P7-x2（第三刀）：异常向量 0..31 dump 面 + #UD 自证恢复——五原语之 3/5 异常向量。
// P7-x3（第四刀）：内核任务上下文切换 + A/B 乒乓自证——五原语之 4/5。
// P7-x4（第五刀 · 收官）：SYSCALL/SYSRET 入口 + TSS + CPL3 用户程序自证——五原语之 5/5。
// P7-x5（调度 HAL 第一刀）：sched_hal 模块——单核生命周期面（掩码/phase/epoch/四转换口，
// 与 aarch64 HAL 同形同名）+ PIT tick 边界单一入口；冒烟加 `SCHEDHAL ok` 标记。
// P7-x6（帧尾递入）：timer_isr 桩以 `lea 8(%rbp), %rdi` 把 CPU 中断帧尾递入调度边界，
// 自检钉 cs/rip/rflags 配对——将来 x86 TrapFrame 的最小核。
// P7-x7..x11（HAL 成 crate + 接缝）：sched_hal 面迁出成 berry-hal-x86_64（本 bin 经
// `use berry_hal_x86_64 as sched_hal` 消费）；控制台/时间/IRQ/idle 四族钩子在 boot 登记；
// TaskContext 形状入 crate（本 bin 的切换 asm 偏移与 crate const 钉板对齐，CTX 乒乓
// 128 轮自证仍绿）；berry-sched 已经 halface 分派壳为 x86_64 编译通过（尚未链接运行）。
// P7-x12（接线）：bump 全局分配器 + berry-sched 链接进本 bin——klock_ops 四臂登记、init、
// spawn 探针任务入 RQ；SCHEDHAL 自检加 `sched=1 rq=1 ack=2 heap=32KiB`。
// P7-x13（tick 接线）：`scheduler_tick_entry_bare()` 接到 `on_tick_boundary` 之后；EOI 前移到
// 调度边界之前（切走 ISR 不得滞留 i8259 ISR 位）；探针醒 3 次后 exit_current——自检
// `rq=0 probe=3 sw=2`。tick 本体无 wfi（idle 臂的 wfi 在 idle 环不在 tick 内）。
// P7-x14：owner-ACK ktest 子集（现为 `SCHEDKT ok seq=1,2,5,0,8,0,7,0,6,0,4,2`）——HAL
// fixture `set_phase_kt` / `cpu_current_set_raw_kt` 强设 Draining / 空 CURRENT / transit 槽。
// P7-x15：7/6 两类补齐（独占盒压 REAPQ 排水 / 存离场槽取回）——序列 12 样本八类全覆盖。
// P7-x16（用户任务出生）：TaskContext 携 kstack_top，切换臂写 TSS.rsp0、syscall 桩按 TSS.rsp0 换
// 核栈（每任务内核栈）；sysret_init(true) 提前到 spawn_user 前（SCE/LSTAR/用户叶 U/S）；20 字节 CPL3
// 程序（syscall(60,5)=22 → syscall(2,22) 退出）经 spawn_user/trampoline/iretq 进用户态；dispatch 的
// nr=2 在役分流 exit_current_with。自检 `user=22 sw=3`。
// P7-x17（用户态抢占）：A/B 以 tick deadline + 小段 pause 窗运行，不按主机速度钉固定忙环；每名用户由
// SwitchKind::Preempt + 后续切入钉住真实抢占/回切，callee-saved canary 仍分别为 rbx/r12。
// GDT：0x28 加用户代码（sysret 落点 CS=0x2B 原指 TSS 描述符——TCG 不校验，iretq 回用户即 #GP(0x28)），
// TSS 描述符移 0x30/0x38（ltr 0x30），limit 63。
// P7-x18（双用户并存）：用户 B（syscall(60,7)=28，r12d 携带，tick deadline，栈顶 0x30_0000）；在役计数 +
// 按码记账（22→A、28→B）；两用户在 RQ 里轮转出选——自检 `userA=1 userB=1` 且各自 pre/back=1。
// P7-x19（用户睡眠/唤醒）：C/D 先入 A/B 完成 keyed gate，不再轮询在役数；C keyed Signaled 后读取真实 t1−t0，
// 再独立纯 sleep 验证一次真实 Timeout，任何 reason 失配都立即置失败。
// P7-x20：D 以 UTILITY 档出生，nr=65 在 block_current 前注入 AOD pressure，验证 coalesce 门；D 以独立 keyed
// Signaled 返回真实时长，退出时恢复 nominal pressure 与 UNSPECIFIED 默认配置。
// P7-x22：C keyed sleep（nr 67，obj=USER_WAKE_OBJ/signals=USER_WAKE_SIG，超时20拍仅作故障保护）；yielder 在 C 真入
// SLEEPQ 后调用 `wake_matching`，dispatch 验证 WakeReason::Signaled，`sig=1 match=1 repeat0=1`；C 的时长不加常量。
// IF 查询钩子：`kern_lock::irq_enabled` 改以 pushfq 为准——影子跨 iretq/sysret 失实曾致 irq_ok 假红。
// P7-x21：D 先 `set_intent_default(UTILITY)` 出生，nr=65 在 block_current 前注入 AOD pressure，记录
// `timer_coalesce_enabled()==true` 后退出恢复 nominal；自检 `coal=1 utility=1 restore=1`，时长按真实 t1−t0。
// P7-x22/P7-x24/P7-x30：C/D keyed sleep 均由 yielder `wake_matching` 真实 Signaled，且第二次同键调用返回0；
// C 另有一次独立 obj=0 纯 sleep，必须由 expire_timeouts 返回 Timeout。两路匹配完成后 yielder 才退出。
// P7-x23：直接递入 `on_sgi_resched` 做单核 gate 活证：TrapFrame 形状可过、`par_enabled()==false` 早退、IPI 计数恰不变，
// `SCHEDSGI ok gate=0 sent=0` 成为第10冒烟标记；PVH 私有探针之后由 shared_smp_enable 发布拓扑、接 APIC IPI/timer 并进入 shared park_recheck。
// P7-x24：第一次keyed wake命中后立即第二次同键/同信号 `wake_matching`，自检 `repeat0=1`（返回0、无重复入环/钩子）；
// 上述用户程序在 QEMU 的 x86 PVH 单核路径验证，未在物理机测量。
// P7-x25：x86 gic面增加注册式 `IpiHook`——无hook保持单核回退计数，APIC/SMP bring-up 后登记真实臂即可转发，
// berry-sched 的 `send_sgi` ABI不变；host钉板覆盖List/ Others透传、hook路径不增回退计数、注销后回退恢复。
// P7-x26：x86 `SgiTarget` 对齐AArch64加入 `Self_`；`target_mask` 纯面支持稀疏在线位图、Others排本核、
// List裁离线位；SGI id统一低四位规范化。host钉板覆盖稀疏mask与离线Self/ Others，给未来APIC/大小核拓扑一个无硬件依赖的路由单源。
// P7-x27：x86 HAL加入 `CpuTopology`/`TopologyHook`——默认仍是单核CPU0；APIC/ACPI bring-up后可注册稀疏在线mask与本核ID，
// `nr_cpus/schedulable/reap_target/par_enabled/cpu_phase` 自动读取；scheduler ABI不变，host用0b1011三核稀疏拓扑活证。
// P7-x28：per-CPU phase/epoch、有效在线覆盖位、CURRENT/LAST_VCT/preempt/park数组落地；CPU3可完整Draining→Quiesced→Offline→Online。
// P7-x29：IpiRoute 经 ApicMap 将低四位逻辑 SGI 与物理目标显式转换为 xAPIC/x2APIC ICR；
// 编码测试不代表 APIC 已在实靴启用。
// P7-x30：最后用户D 使用独立 `USER_D_WAKE_OBJ/SIG` keyed sleep；yielder 等 C/D 两路真实匹配、重复匹配均为0 后再退出，
// D 保存 WakeReason，AOD/coalesce 门在 block_current 入队点真实消费；退出恢复 nominal 配置；一次性 boot watchdog 早报回切失败。
// P7-x31：x86 HAL容量/热压/频率面改为32槽per-CPU数组，并增加 `CpuPerf`/`PerfHook`；设备层可为Big/Mid/Little/Prime
// 提供独立capacity、thermal_pressure、freq_scale，调度器已有cpu_capacity/effective_capacity/freq_scale消费口无需改ABI。
//
// 引导协议（G-eco fw_cfg 同款方法论：四层实证收敛，QEMU 11.0.3 源码核实）：
//  - multiboot 路对 ELF64 明确拒收（hw/core/loader.c：EM_X86_64 直接报
//    "Cannot load x86-64 image"）——别试。
//  - PVH 路对 ELF64 成立：内核 ELF note `Xen`/type 18（XEN_ELFNOTE_PHYS32_ENTRY，
//    desc=32 位入口地址）声明 PVH；QEMU 主侧按 program header 装载 ELF 本体，
//    pvh.bin option ROM 建好 hvm_start_info + e820 后以
//    **32 位保护模式、分页关闭**（CR0=PE、CS=0x08 flat、数据段 0x10）跳入口，
//    **EBX = &hvm_start_info**（物理地址）。
//  - 入口职责：自建 4 级恒等页表（首 1GiB，512×2MiB 大页——qemu64 默认 CPU
//    不广播 1GiB 页，2MiB 是可移植面）→ PAE/EFER.LME/CR0.PG → 远跳 64 位代码。
//
// 验收标记（状态谓词，非竞速）：`BerryOS boot (x86_64)` + `PVH ok`（hvm_start_info
// magic == XEN_HVM_START_MAGIC_VALUE 且 version==1——引导协议握手的**内容活证**，
// 非仅「串口能出字」）+ `TIMER ok n=`（PIT→PIC→IDT→ sti 全链真中断收满 100 拍——
// 拍数只能来自 handler 递增，内容活证）+ `EXC ok vec=6`（ud2 触发 #UD → dump 落
// 串口 → rip+2 恢复续行 + rax 金丝雀往返不变——异常门/桩帧/全量保存恢复三环的
// 机器断言）+ `CTX ok n=`（A/B 两内核任务在独立 .bss 栈上经 context_switch
// 严格乒乓 128 轮——每轮双方互验对方计数，计数值只能来自真实交替切换而非
// 两个独立自增）+ `SYS ok n=`（CPL3 用户程序 128 轮 SYSCALL 往返对拍
// 3i+7 + DONE 哨兵经内核恢复路径归位——MSR/TSS/syscall 桩/用户段全链的
// 机器断言）+ `X86 ok`。
//
// 范围盒子（ADR #41）：五原语（串口 + 定时器 + 异常向量 + 上下文切换 +
// SVC 入口）全落地；PVH shared SMP 已走通 per-CPU TSS/GDT/TR、TLB shootdown
// 真回执、用户 CR3 下 LAPIC 映射、显式注入的用户态 AP 闭环（`X86 AP-USER ok`），
// 并经 `user_ap_capable` 架构门让生产 `place()` 对 spread 用户任务生效（`X86 AP-ROUTE ok`）。
// 剩余：AP 用户态抢占/跨核偷取/用户 CR3 下击落的多任务并发压测、x86 EM/EAS 数据源。

#![no_std]
#![no_main]

mod fwcfg;
#[cfg(feature = "pvh-smp")]
mod pvh_smp;
mod efi_keyboard;
#[cfg(feature = "bsh-start")]
mod bsh_start;
#[cfg(feature = "bsh-stdio")]
mod bsh_channel;
#[cfg(feature = "bsh-input")]
mod bsh_uart;
#[cfg(not(feature = "mini-shell"))]
mod efi_console;
#[cfg(not(feature = "mini-shell"))]
static CONSOLE: efi_console::Console = efi_console::Console::new();
#[cfg(not(feature = "mini-shell"))]
#[path = "../../../user/berry-sys/src/x86_wire.rs"]
mod x86_wire;
#[cfg(feature = "mini-shell")]
mod mini_fs;
#[cfg(feature = "mini-shell")]
mod mini_exec;
#[cfg(feature = "mini-shell")]
mod mini_data;
#[cfg(feature = "mini-shell")]
mod mini_disk;
mod efi_user_stack;
mod efi_user_tls;
mod efi_window;
// P7-x7：调度 HAL 面迁出成独立 crate（host 可测）；别名保住既有路径名。
use berry_hal_x86_64 as sched_hal;
mod alloc_bump;
// P7-x12：全局分配器（bump）——berry-sched 的 `Box<Task>` 链接前提。
#[global_allocator]
static ALLOC: alloc_bump::BumpHeap = alloc_bump::BumpHeap;
// P7-x15：ktest 独占任务盒（`Box::leak`）需要 alloc crate 面。
extern crate alloc;

use core::arch::{asm, global_asm};
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

// ---------- PVH note：ELF note `Xen`/type 18 = 32 位入口声明 ----------
// 布局（ELF64 note，4 字节对齐）：namesz=4（"Xen\0"）/descsz=4（入口地址）/
// type=18/name/desc。绝不能被链接脚本 DISCARD（见 link-x86.ld 头注）。
global_asm!(
    ".section .note.xen, \"a\"",
    ".balign 4",
    "    .long 4",              // namesz
    "    .long 4",              // descsz
    "    .long 18",             // XEN_ELFNOTE_PHYS32_ENTRY
    "    .asciz \"Xen\"",
    "    .long _start",         // 32 位物理入口（链接基址 32 MiB < 4 GiB）
    // rustc 1.97 默认 Intel 语法（本仓 aarch64 全线 AT&T——显式钉死防漂）
    options(att_syntax)
);

// ---------- GDT + boot 页表（.rodata 文件面预零：PT_LOAD 装载即零，弹床免清）----------
// P7-x4：GDT 扩 7 quads——0x18 用户代码 / 0x20 用户数据（DPL3）/ TSS 描述符；
// P7-x17 扩 8 quads：0x28 加用户代码（sysret 落点），TSS 描述符移 0x30+0x38
//（16B 系统描述符，运行期 gdt_tss_init 填）。恒等映射把 .rodata 页映
// RW（硬件写权限看 PTE 位不看 PT_LOAD 旗标，P7-x0 留档）——运行期写 0x30/0x38
// 不 fault。boot 32 位侧 lgdt 仍 limit=23（弹床只需前 3 段）；gdt_tss_init 以
// limit=63 重载。.balign 4096 的 pml4 吸收扩展，无搬迁。
global_asm!(
    ".section .rodata",
    ".balign 16",
    ".globl gdt64",
    "gdt64:",
    "    .quad 0",                    // 0x00：空描述符
    "    .quad 0x00AF9A000000FFFF",  // 0x08：64 位代码（L=1, D=0, P=1, exec）
    "    .quad 0x00CF92000000FFFF",  // 0x10：数据（RW, P=1）
    "    .quad 0x00AFFA000000FFFF",  // 0x18：用户代码（L=1, DPL3）—— iretq 进 CPL3 的 cs=0x1B
    "    .quad 0x00CFF2000000FFFF",  // 0x20：用户数据（RW, DPL3）—— ss=0x23 / sysret 的 SS=STAR[47:32]+8
    // P7-x17：sysret 载 CS = STAR[47:32]+0x10 = 0x18+0x10 = 0x2B（index 5）——此处必须
    // 是一枚 64 位用户代码描述符。首版 TSS 描述符占着 0x28，sysret 后的 CS=0x2B 指向
    // 系统段：TCG 的 sysret 不校验、syscall/sysret 往返照常，但 timer ISR 从 CPL3
    // iretq 回用户即 #GP(0x28)（QEMU 实证：err=0x28=选择子 0x2B 去 RPL）。
    "    .quad 0x00AFFA000000FFFF",  // 0x28：用户代码（sysret 落点，L=1, DPL3）
    "    .quad 0",                    // 0x30：TSS 描述符 low（运行期填）
    "    .quad 0",                    // 0x38：TSS 描述符 high（<4GiB 恒 0）
    "    .zero 496",                  // 0x40..：31 个 AP TSS 描述符对（每核 16B）
    ".balign 8",
    "gdtr64:",
    "    .word 23",                   // limit = 3 段 × 8 - 1（boot 32 位侧够用；gdt_tss_init 重载 559）
    "    .long gdt64",                // 32 位 lgdt 只取 6 字节（word limit + dword base）
    ".balign 8",
    ".globl GDTR64",
    "GDTR64:",                        // 64 位侧完整 10 字节 GDTR（limit + 8B base）
    "    .word 559",                  // = GDT_LIMIT（6 段 + 32 对 TSS 描述符）
    "    .quad gdt64",
    ".balign 4096",
    ".globl pml4",
    "pml4:",
    "    .zero 4096",
    ".globl pdpt",
    "pdpt:",
    "    .zero 4096",
    ".globl pd",
    "pd:",
    "    .zero 4096",
    options(att_syntax)
);

// ---------- .bss 静态槽（PVH start_info 留档 + 引导栈）----------
global_asm!(
    ".section .bss",
    ".balign 4",
    ".globl pvh_start_info",
    "pvh_start_info:",
    "    .long 0",
    ".balign 16",
    ".globl boot_stack",
    "boot_stack:",
    "    .space 16384",
    ".globl boot_stack_top",
    "boot_stack_top:",
    options(att_syntax)
);

// ---------- 32 位入口 + 长模式弹床 ----------
global_asm!(
    ".section .text.boot, \"ax\"",
    ".code32",
    ".globl _start",
    ".type _start, @function",
    "_start:",
    "    cli",
    // .bss 清零——不信任 loader 对 NOBITS 的处理（aarch64 boot.rs 同款纪律）。
    // 顺序敏感：先清 .bss **再** stash EBX（槽自身在 .bss 里，倒序会被清零抹掉）。
    "    mov $__bss_start, %edi",
    "    mov $__bss_end, %esi",
    "    xor %eax, %eax",
    "1:  cmp %esi, %edi",
    "    jae 2f",
    "    mov %eax, (%edi)",
    "    add $4, %edi",
    "    jmp 1b",
    "2:",
    // PVH ABI：EBX = &hvm_start_info（物理地址 < 1GiB，恒等映射内可读）
    "    mov %ebx, pvh_start_info",
    "    mov $boot_stack_top, %esp",
    // 首级表项（表体 .rodata 预零，只填两级指针）：PML4[0]→PDPT、PDPT[0]→PD
    "    mov $pdpt, %eax",
    "    or $3, %eax",                // P|RW
    "    mov %eax, pml4",
    "    mov $pd, %eax",
    "    or $3, %eax",                // P|RW（非大页项：无 PS 位）
    "    mov %eax, pdpt",
    // PD：512 × 2MiB 大页恒等映射 [0, 1GiB)
    "    mov $pd, %edi",
    "    mov $0x83, %eax",            // PS(0x80)|RW|P
    "    mov $512, %ecx",
    "3:  mov %eax, (%edi)",
    "    add $8, %edi",
    "    add $0x200000, %eax",        // 2MiB 步进
    "    loop 3b",
    // 开长模式：PAE → CR3 → EFER.LME → CR0.PG（PG 置位后下一条取指即走新映射，
    // 恒等映射保证无缝）→ 换 GDT → 远跳 64 位代码段
    "    mov %cr4, %eax",
    "    or $0x20, %eax",             // PAE
    "    mov %eax, %cr4",
    "    mov $pml4, %eax",
    "    mov %eax, %cr3",
    "    mov $0xC0000080, %ecx",      // IA32_EFER
    "    rdmsr",
    "    or $0x100, %eax",            // LME
    "    wrmsr",
    "    mov %cr0, %eax",
    "    or $0x80000001, %eax",       // PG|PE
    "    mov %eax, %cr0",
    "    lgdt gdtr64",
    "    ljmp $0x08, $x86_entry64",
    // ---- 64 位侧 ----
    ".code64",
    "x86_entry64:",
    "    mov $0x10, %eax",
    "    mov %eax, %ss",
    "    mov %eax, %ds",
    "    mov %eax, %es",
    "    xor %eax, %eax",             // fs/gs 清零（ROM 残留基址无害但统一清）
    "    mov %eax, %fs",
    "    mov %eax, %gs",
    "    mov $boot_stack_top, %rsp",
    "    call x86_main",
    "4:  hlt",
    "    jmp 4b",
    ".size _start, . - _start",
    options(att_syntax)
);

// 独立于 ELF e_entry/Xen note 的诊断入口；不会读取 PVH 指针。
// 调用方须退出 UEFI Boot Services，并提供 CPL0、长模式及恒等映射的
// 已装载代码/数据与可写内核栈。进入 Rust 后接管页表和描述符表，保持 IF=0。
global_asm!(
    ".section .note.berry.efi64, \"a\", @note",
    ".balign 4",
    "    .long 6, 16, 0x45464901", // owner, descriptor size, Berry EFI64
    "    .asciz \"BERRY\"",
    "    .balign 4",
    "    .long 3, 0",            // contract version and reserved word
    "    .quad berry_x86_efi_entry",
    ".section .text.boot, \"ax\"",
    ".code64",
    ".globl berry_x86_efi_entry",
    ".type berry_x86_efi_entry, @function",
    "berry_x86_efi_entry:",
    "    cli",
    "    cld",
    "    lea boot_stack_top(%rip), %rsp",
    "    and $-16, %rsp",
    "    call berry_x86_efi_probe",
    "5:  hlt",
    "    jmp 5b",
    ".size berry_x86_efi_entry, . - berry_x86_efi_entry",
    ".globl berry_x86_efi_reload_segments",
    ".type berry_x86_efi_reload_segments, @function",
    "berry_x86_efi_reload_segments:",
    "    pushq $0x08",
    "    lea 6f(%rip), %rax",
    "    pushq %rax",
    "    lretq",
    "6:  mov $0x10, %eax",
    "    mov %eax, %ss",
    "    mov %eax, %ds",
    "    mov %eax, %es",
    "    xor %eax, %eax",
    "    mov %eax, %fs",
    "    mov %eax, %gs",
    "    ret",
    ".size berry_x86_efi_reload_segments, . - berry_x86_efi_reload_segments",
    ".section .bss",
    ".balign 4096",
    ".globl efi_gop_pd",
    "efi_gop_pd:",
    "    .zero 8192",
    ".globl efi_user_pt",
    "efi_user_pt:",
    "    .zero 4096",

    options(att_syntax)
);

static mut EFI_PROBE_DATA: u64 = 0x4245_5252_5945_4649;
static mut EFI_PROBE_BSS: u64 = 0;
// K1 刀 1：页帧分配器——位图 4 GiB 上限 128 KiB。boot 期填（CMOS 真源），运行期只在
// IRQ 屏蔽内调（`new_user_aspace` 建任务 L4 时经 `TableSource` 分配）。单写者。
static mut FRAME_BITS: berry_x86::frame::Bitmask = [0u64; berry_x86::frame::WORDS];
static mut FRAME_ALLOC: berry_x86::frame::FrameAlloc = berry_x86::frame::FrameAlloc::new();

#[no_mangle]
extern "C" fn berry_x86_efi_probe(user_base: usize, user_len: usize, rootfs: usize, rootfs_len: usize, fb: u64, geometry: u64) -> ! {
    serial_init();
    // Keep the checks as actual reads of the loader's data and BSS, not
    // constants substituted by the compiler. The probe is the only reader.
    let (data, bss) = unsafe {
        (core::ptr::read_volatile(&raw const EFI_PROBE_DATA),
         core::ptr::read_volatile(&raw const EFI_PROBE_BSS))
    };
    let window = efi_window::Window::decode(fb, geometry).filter(|window| {
        use core::arch::x86_64::__cpuid;
        let bits = if __cpuid(0x8000_0000).eax >= 0x8000_0008 {
            __cpuid(0x8000_0008).eax as u8
        } else { 32 };
        window.fits(bits)
    });
    if data == 0x4245_5252_5945_4649 && bss == 0 && unsafe { efi_own_cpu_tables(window) } {
        serial_puts(b"X86 EFI kernel tables ok\n");
        serial_puts(b"BERRY x86 EFI kernel ok\n");
        #[cfg(feature = "bsh-start")]
        if user_len != bsh_start::SIZE {
            serial_puts(b"X86 bsh window failed\n");
            park();
        }
        #[cfg(feature = "bsh-start")]
        if user_len == bsh_start::SIZE {
            #[cfg(feature = "bsh-input")]
            if let Some(gop) = window {
                gop.start();
                EFI_KEYBOARD_PROBE.store(true, Ordering::Relaxed);
                serial_puts(b"X86 bsh console=ps2+gop\n");
            }
            unsafe { bsh_start::run(user_base, rootfs, rootfs_len) };
            park();
        }
        if let Some(window) = window {
            window.start();
            serial_puts(b"X86 EFI GOP window drawn\n");
            if !efi_keyboard::start() {
                serial_puts(b"X86 EFI keyboard init failed\n");
                park();
            }
            EFI_KEYBOARD_PROBE.store(true, Ordering::Relaxed);
            serial_puts(b"X86 EFI input=ps2 ready\n");
        }
        if user_base == USER_CODE_VA && user_len == USER_STACK_TOP - USER_CODE_VA
        {
            let Some((entry, rx, boot)) = efi_rootfs_payload(rootfs, rootfs_len) else {
                serial_puts(b"X86 EFI rootfs probe failed\n");
                park();
            };
            serial_puts(b"X86 EFI rootfs user ELF entry=0x");
            put_hex32(entry as u32);
            serial_puts(b"\n");
            #[cfg(feature = "mini-shell")]
            mini_data::init();
            EFI_CONSOLE_PROBE.store(true, Ordering::Relaxed);
            let roundtrip = sys_roundtrip_payload(entry, rx, boot);
            EFI_CONSOLE_PROBE.store(false, Ordering::Relaxed);
            if !roundtrip {
                serial_puts(b"X86 EFI CPL3 selftest failed\n");
                park();
            }
            let rflags: u64;
            unsafe { asm!("pushfq", "pop {}", out(reg) rflags, options(att_syntax)); }
            if rflags & (1 << 9) == 0 {
                serial_puts(b"X86 EFI CPL3 ok n=128 irq=off\n");
                park();
            }
        }
        serial_puts(b"X86 EFI CPL3 selftest failed\n");
    } else {
        serial_puts(b"BERRY x86 EFI kernel bad image\n");
    }
    park()
}

/// Take ownership of translation and descriptor tables in the EFI probe only.
/// The existing early map covers [0, 1 GiB); no allocator or IRQ is enabled.
unsafe fn efi_own_cpu_tables(window: Option<efi_window::Window>) -> bool {
    extern "C" {
        fn berry_x86_efi_reload_segments();
        static mut efi_gop_pd: [u64; 1024];
    }
    let mut cr4: u64;
    asm!("mov %cr4, {}", out(reg) cr4, options(att_syntax, nostack));
    if cr4 & (1 << 12) != 0 { return false; } // LA57 requires a different hierarchy.
    let (l4, l3, l2) = (core::ptr::addr_of_mut!(pml4).cast::<u64>(),
        core::ptr::addr_of_mut!(pdpt).cast::<u64>(), core::ptr::addr_of_mut!(pd).cast::<u64>());
    for table in [l4, l3, l2] {
        core::ptr::write_bytes(table, 0, 512);
    }
    l4.write(l3 as u64 | 3);
    l3.write(l2 as u64 | 3);
    for i in 0..512 {
        l2.add(i).write(((i as u64) << 21) | 0x83);
    }
    if let Some(window) = window {
        window.map(l3, core::ptr::addr_of_mut!(efi_gop_pd).cast::<u64>(), rdmsr(MSR_EFER) & (1 << 11) != 0);
    }
    // Drop PGE so no global firmware translations survive the CR3 change.
    asm!("mov {}, %cr4", "mov {}, %cr3", in(reg) cr4 & !(1 << 7), in(reg) l4,
         options(att_syntax, nostack));
    gdt_tss_init();
    berry_x86_efi_reload_segments();
    idt_init();

    let (mut gdtr, mut idtr) = (Idtr { limit: 0, base: 0 }, Idtr { limit: 0, base: 0 });
    let (cr3, cs, tr): (u64, u16, u16);
    asm!("mov %cr3, {cr3}", "mov %cs, {cs:x}", "str {tr:x}", "sgdt ({g})", "sidt ({i})",
        cr3 = out(reg) cr3, cs = out(reg) cs, tr = out(reg) tr,
        g = in(reg) &mut gdtr, i = in(reg) &mut idtr, options(att_syntax, nostack));
    cr3 == l4 as u64 && cs == 8 && tr == TSS_SELECTOR
        && gdtr.base == core::ptr::addr_of!(gdt64) as u64 && gdtr.limit == GDT_LIMIT
        && idtr.base == core::ptr::addr_of!(IDT) as u64 && idtr.limit == 4095
}

// ---------- IRQ0 中断桩（P7-x1）----------
// 对齐两件事，缺一不可：
//  1. 被打断上下文的奇偶不可假设（park 循环/未来任意上下文都可能被打断）——
//     数 push 个数凑对齐只在单一被打断点成立；锚 rbp 后 and $-16 归一。
//  2. **call 边界奇偶（SysV ABI）**：call 指令执行前 RSP 须 ≡ 0 (mod 16)。
//     and $-16 只解决 1；下方恰压 9 个调用者保存 GP = 72B（奇数个 push），
//     call 现场 RSP ≡ 8 (mod 16)——今日 handler 纯整数路径零可观测影响，但
//     P7-x2/x4 克隆此桩后任何 handler 调用树出现 movaps（对齐 SSE 栈槽）
//     即 #GP。故 and 后 sub $8 凑偶（尾部 rbp 恢复兜底，无需对称 add）。
// 中断门入口 CPU 已清 IF，无重入。只压调用者保存寄存器（Rust ABI 允许
// callee 破坏的全部 GP 面；XMM 亦 caller-saved——builtin target 禁 SSE 使
// 其结构性安全，见 .cargo/config.toml 注）。iretq 恢复 RFLAGS（含 IF）。
global_asm!(
    ".section .text, \"ax\"",
    ".globl timer_isr",
    ".type timer_isr, @function",
    "timer_isr:",
    "    cld",
    "    push %rbp",
    "    mov %rsp, %rbp",
    "    and $-16, %rsp",
    "    sub $8, %rsp",              // 9 push 奇数——call 前 RSP 补 8 凑 16 对齐（SysV）
    // P7-x6：call 前以 `lea 8(%rbp), %rdi` 把 CPU 中断帧尾（[rip][cs][rflags]
    // ——同 CPL 来源不压 rsp/ss、CPL3 来源追加，前三项同位）作首参递入 Rust
    // 处理函数；rbp 是上方 `mov %rsp, %rbp` 定下的桩帧指针，8(%rbp) 恰是 rip 槽。
    "    push %rax",
    "    push %rdi",
    "    push %rsi",
    "    push %rdx",
    "    push %rcx",
    "    push %r8",
    "    push %r9",
    "    push %r10",
    "    push %r11",
    "    lea 8(%rbp), %rdi",         // P7-x6：CPU 中断帧尾（rip 槽）作首参递入；rbp = 桩帧指针
    "    call x86_timer_irq",
    "    pop %r11",
    "    pop %r10",
    "    pop %r9",
    "    pop %r8",
    "    pop %rcx",
    "    pop %rdx",
    "    pop %rsi",
    "    pop %rdi",
    "    pop %rax",
    "    mov %rbp, %rsp",
    "    pop %rbp",
    "    iretq",
    ".size timer_isr, . - timer_isr",
    options(att_syntax)
);

// ---------- P7-x2：CPU 异常桩 0..31 + 公共入口 ----------
// 两类向量帧形不同：8/10/11/12/13/14/17/21/29/30 CPU 自动压错误码（Exception
// Error Code），其余不压——无错误码桩先 `push $0` 占位，统一成
// [regs..][vec][err][rip][cs][rflags] 形状（rsp/ss 仅 CPL3 来源由 CPU 追加，
// 本刀异常只来自 CPL0）。64 位 iretq 对**同 CPL 来源只弹 rip/cs/rflags**
// （timer_isr 100 拍往返已实证）。
macro_rules! exc_stub {
    ($name:ident, $vec:expr, err) => {
        global_asm!(
            concat!(
                ".section .text, \"ax\"\n",
                ".globl ", stringify!($name), "\n",
                ".type ", stringify!($name), ", @function\n",
                stringify!($name), ":\n",
                "    push $", stringify!($vec), "\n",
                "    jmp exc_common\n",
                ".size ", stringify!($name), ", . - ", stringify!($name), "\n",
            ),
            options(att_syntax)
        );
    };
    ($name:ident, $vec:expr, noerr) => {
        global_asm!(
            concat!(
                ".section .text, \"ax\"\n",
                ".globl ", stringify!($name), "\n",
                ".type ", stringify!($name), ", @function\n",
                stringify!($name), ":\n",
                "    push $0\n",
                "    push $", stringify!($vec), "\n",
                "    jmp exc_common\n",
                ".size ", stringify!($name), ", . - ", stringify!($name), "\n",
            ),
            options(att_syntax)
        );
    };
}

exc_stub!(exc_stub_0, 0, noerr);   // #DE
exc_stub!(exc_stub_1, 1, noerr);   // #DB
exc_stub!(exc_stub_2, 2, noerr);   // NMI
exc_stub!(exc_stub_3, 3, noerr);   // #BP
exc_stub!(exc_stub_4, 4, noerr);   // #OF
exc_stub!(exc_stub_5, 5, noerr);   // #BR
exc_stub!(exc_stub_6, 6, noerr);   // #UD（自证向量）
exc_stub!(exc_stub_7, 7, noerr);   // #NM
exc_stub!(exc_stub_8, 8, err);     // #DF
exc_stub!(exc_stub_9, 9, noerr);   // #CO（保留）
exc_stub!(exc_stub_10, 10, err);   // #TS
exc_stub!(exc_stub_11, 11, err);   // #NP
exc_stub!(exc_stub_12, 12, err);   // #SS
exc_stub!(exc_stub_13, 13, err);   // #GP
exc_stub!(exc_stub_14, 14, err);   // #PF
exc_stub!(exc_stub_15, 15, noerr); // 保留
exc_stub!(exc_stub_16, 16, noerr); // #MF
exc_stub!(exc_stub_17, 17, err);   // #AC
exc_stub!(exc_stub_18, 18, noerr); // #MC
exc_stub!(exc_stub_19, 19, noerr); // #XM
exc_stub!(exc_stub_20, 20, noerr); // #VE
exc_stub!(exc_stub_21, 21, err);   // #CP
exc_stub!(exc_stub_22, 22, noerr); // 保留
exc_stub!(exc_stub_23, 23, noerr);
exc_stub!(exc_stub_24, 24, noerr);
exc_stub!(exc_stub_25, 25, noerr);
exc_stub!(exc_stub_26, 26, noerr);
exc_stub!(exc_stub_27, 27, noerr);
exc_stub!(exc_stub_28, 28, noerr); // #HV
exc_stub!(exc_stub_29, 29, err);   // #VC
exc_stub!(exc_stub_30, 30, err);   // #SX
exc_stub!(exc_stub_31, 31, noerr); // 保留

// 公共入口：全量 16 GP 入栈构成 ExcFrame（push 序 = 结构体字段升序），rbp 锚定
// 帧基后 and $-16 归一——打断点奇偶不可假设（timer_isr 同款两层对齐纪律）；
// 此处 and 后零 push 即 call，天然满足 call 边界 RSP ≡ 0 (mod 16)。帧基经 rbx
// 转交（rbx 原值已入栈；SysV callee-saved，跨 Rust call 存活）。恢复路径改
// frame.rip 由 handler 完成；栈上其余字段原样 iretq 弹回。
global_asm!(
    ".section .text, \"ax\"",
    "exc_common:",
    "    cld",
    "    push %r15",
    "    push %r14",
    "    push %r13",
    "    push %r12",
    "    push %r11",
    "    push %r10",
    "    push %r9",
    "    push %r8",
    "    push %rdi",
    "    push %rsi",
    "    push %rbp",
    "    push %rbx",
    "    push %rdx",
    "    push %rcx",
    "    push %rax",
    "    mov %rsp, %rbx",
    "    mov %rsp, %rbp",
    "    and $-16, %rsp",
    "    mov %rbx, %rdi",
    "    call x86_exception",
    "    mov %rbp, %rsp",
    "    pop %rax",
    "    pop %rcx",
    "    pop %rdx",
    "    pop %rbx",
    "    pop %rbp",
    "    pop %rsi",
    "    pop %rdi",
    "    pop %r8",
    "    pop %r9",
    "    pop %r10",
    "    pop %r11",
    "    pop %r12",
    "    pop %r13",
    "    pop %r14",
    "    pop %r15",
    "    add $16, %rsp",           // 弹桩压的 vec + err（错误码向量随之一并弹走）
    "    iretq",
    options(att_syntax)
);

extern "C" {
    static pvh_start_info: u32;
    static gdt64: u64;   // P7-x4：GDT 基（u64 桩取地址，运行期写 0x30/0x38 TSS 描述符）
    static mut pml4: [u64; 512];    // boot 页表三级（用户页 U/S 授权的 RMW 对象）
    static mut pdpt: [u64; 512];
    static mut pd: [u64; 512];
    static timer_isr: u8; // global_asm 定义（u8 桩只取地址，永不读值）
    static exc_stub_0: u8;
    static exc_stub_1: u8;
    static exc_stub_2: u8;
    static exc_stub_3: u8;
    static exc_stub_4: u8;
    static exc_stub_5: u8;
    static exc_stub_6: u8;
    static exc_stub_7: u8;
    static exc_stub_8: u8;
    static exc_stub_9: u8;
    static exc_stub_10: u8;
    static exc_stub_11: u8;
    static exc_stub_12: u8;
    static exc_stub_13: u8;
    static exc_stub_14: u8;
    static exc_stub_15: u8;
    static exc_stub_16: u8;
    static exc_stub_17: u8;
    static exc_stub_18: u8;
    static exc_stub_19: u8;
    static exc_stub_20: u8;
    static exc_stub_21: u8;
    static exc_stub_22: u8;
    static exc_stub_23: u8;
    static exc_stub_24: u8;
    static exc_stub_25: u8;
    static exc_stub_26: u8;
    static exc_stub_27: u8;
    static exc_stub_28: u8;
    static exc_stub_29: u8;
    static exc_stub_30: u8;
    static exc_stub_31: u8;
}

// XEN_HVM_START_MAGIC_VALUE（"xEn\3" LE）
const HVM_START_MAGIC: u32 = 0x336e_c578;

// ---------- COM1 串口（16550，-nographic 重定向到 stdio）----------
const COM1: u16 = 0x3F8;

pub(crate) unsafe fn outb(port: u16, val: u8) {
    asm!("out %al, %dx", in("al") val, in("dx") port, options(att_syntax, nomem, nostack, preserves_flags));
}

pub(crate) unsafe fn inb(port: u16) -> u8 {
    let ret: u8;
    asm!("in %dx, %al", lateout("al") ret, in("dx") port, options(att_syntax, nomem, nostack, preserves_flags));
    ret
}
/// 16 位端口写（fw_cfg 合并口的 selector——必须一次 2 字节写）。
pub(crate) unsafe fn outw(port: u16, val: u16) {
    asm!("out %ax, %dx", in("ax") val, in("dx") port, options(att_syntax, nomem, nostack, preserves_flags));
}

fn serial_init() {
    unsafe {
        outb(COM1 + 1, 0x00); // 关串口中断（串口无 IRQ 面：IRQ4 双重掩闭——设备级 IER=0 + PIC OCW1 主片 0xFE 的 bit4）
        outb(COM1 + 3, 0x80); // DLAB=1
        outb(COM1 + 0, 0x01); // divisor=1（115200；QEMU 不校验速率）
        outb(COM1 + 1, 0x00);
        outb(COM1 + 3, 0x03); // 8N1
        outb(COM1 + 2, 0xC7); // FIFO 使能 + 清
        outb(COM1 + 4, 0x0B); // RTS|DTR|OUT2
    }
}

fn serial_putc(c: u8) -> bool {
    unsafe {
        // LSR bit5 = THR 空；QEMU model 下首写即就绪，轮询为真机保真
        // Optional COM1 must not prevent the local GOP console from starting.
        for _ in 0..65536 {
            let status = inb(COM1 + 5);
            if status == 0xff { return false; }
            if status & 0x20 != 0 { outb(COM1, c); return true; }
        }
    }
    false
}

fn serial_puts(s: &[u8]) {
    // Deepest leaf of every print chain (sched diag lines, with_print_lock
    // closures, exc_dump): sample the boot-stack watermark here.
    note_rsp();
    for &b in s {
        serial_putc(b);
    }
}

/// u32 → 小写十六进制（无前导零，调用方自带 0x 前缀）
fn put_hex32(v: u32) {
    let mut started = false;
    for i in (0..8).rev() {
        let nib = ((v >> (i * 4)) & 0xF) as u8;
        if nib != 0 || started || i == 0 {
            serial_putc(if nib < 10 { b'0' + nib } else { b'a' + nib - 10 });
            started = true;
        }
    }
}

fn put_dec(v: u32) {
    put_dec64(v as u64);
}

/// u64 十进制（TSC Hz 等 64 位量；u32 版委托至此）。
pub(crate) fn put_dec64(v: u64) {
    let mut buf = [0u8; 20];
    let mut i = 0;
    let mut n = v;
    loop {
        buf[i] = b'0' + (n % 10) as u8;
        i += 1;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    while i > 0 {
        i -= 1;
        serial_putc(buf[i]);
    }
}

/// u64 → 16 位定宽十六进制（dump 面：前导零保留，寄存器行可对齐/可 grep）
fn put_hex64(v: u64) {
    for i in (0..16).rev() {
        let nib = ((v >> (i * 4)) & 0xF) as u8;
        serial_putc(if nib < 10 { b'0' + nib } else { b'a' + nib - 10 });
    }
}

pub fn hlt() {
    unsafe { asm!("hlt", options(att_syntax, nomem, nostack, preserves_flags)) };
}

fn park() -> ! {
    loop {
        hlt();
    }
}

// ---------- P7-x1：8259 PIC + PIT 100Hz + 最小 IDT（ADR #41 五原语之 2/5）----------
// 盒内明确无 APIC——legacy PIC 重映射到 0x20/0x28（避开 CPU 异常向量 0..31），
// 只放行 IRQ0（PIT ch0）。异常向量 0..31 dump 面已随 P7-x2 落地（见下节）。

static TIMER_TICKS: AtomicUsize = AtomicUsize::new(0);
/// BSP 的 IRQ0 计数读面（IDLE-BACKOFF 的 `bsp_wakes` 遥测：tickless 证据）。
pub(crate) fn timer_ticks() -> u64 {
    TIMER_TICKS.load(Ordering::Relaxed) as u64
}
/// boot主循环进度：1=等待用户任务清零，2=已越过TIMER标记。仅watchdog诊断消费。
static MAIN_PROGRESS: AtomicUsize = AtomicUsize::new(0);
static TIMER_WATCHDOG_FIRED: AtomicBool = AtomicBool::new(false);

#[inline]
fn x86_sched_tick_boundary(frame: *const sched_hal::IrqFrameTail) {
    // P7-x5：调度边界收口到 sched_hal——PIT IRQ0 进入调度面的唯一入口在那边
    // （现只计数 + 记帧尾形状；接共享 berry-sched 时替换 sched_hal::on_tick_boundary
    // 的函数体为统一 trampoline，PIC handler 零改动）。P7-x6 起帧尾随 ISR 递入。
    // P7-x17：帧来源分诊——用户代码段选择子即打断的是 CPL3（用户任务）：用户态 tick 计数。
    // SAFETY: frame 由 timer_isr 桩指向当前 ISR 栈上的 CPU 中断帧尾（桩保证）；只读 cs 槽。
    // cs=0x1B（iretq 进 CPL3：trampoline / enter_user）或 0x2B（sysret 落点，P7-x17）。
    let cs = unsafe { (*frame).cs };
    // Any CPL3 code selector is a real user-mode interrupt; keep the exact selectors
    // in the comment as documentation while avoiding a false zero if STAR/GDT adds a
    // compatible user code selector.
    if cs & 3 == 3 {
        USER_TICKS.fetch_add(1, Ordering::Relaxed);
        let cur = berry_sched::current_task_ptr();
        if !cur.is_null() {
            let name = unsafe { (*cur).name };
            if name == b"x86user" {
                USER_TICKS_A.fetch_add(1, Ordering::Relaxed);
            } else if name == b"x86user2" {
                USER_TICKS_B.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    // SAFETY: 同上。
    unsafe { sched_hal::on_tick_boundary(frame) };
    // P7-x13：接共享调度器——帧无关 tick 入口（`on_irq_tick` 的帧参数本就未用）。
    // SAFETY: PIT ISR 语境、IF=0（中断门）；与 aarch64 `scheduler_tick_entry` 同合同。
    // 本调用可能切走本 ISR（切到 RQ 里的任务），切回时从此处续行到 ISR 尾 iretq。
    unsafe { berry_sched::scheduler_tick_entry_bare() };
}

const PIC1_CMD: u16 = 0x20;
const PIC1_DATA: u16 = 0x21;
const PIC2_CMD: u16 = 0xA0;
const PIC2_DATA: u16 = 0xA1;
const PIT_CH0: u16 = 0x40;
const PIT_CMD: u16 = 0x43;
const PIT_HZ: u32 = 100;
const TIMER_TICKS_GOAL: usize = 100;
/// 用户任务样本的硬上限（PIT 拍）：正常 keyed/timeout 路径远早于此值完成；
/// 到期仍有在役任务时由 IRQ watchdog 立即报 FAIL。
const TIMER_TICKS_WAIT_MAX: usize = 160;
const USER_WATCHDOG_TICKS: usize = 80;

/// ICW 间真实硬件需要 settle 时间（QEMU 不需要）——读 0x80 调试口当 io_wait，
/// Linux 同款惯例。
fn io_wait() {
    unsafe { inb(0x80) };
}

fn pic_init() {
    unsafe {
        // ICW1：INIT + 级联 + ICW4。注意：init 序列期间 IMR 被清零（全部 IRQ
        // 短暂敞开）——必须在 IF=0 包络内做（boot cli 至此从未 sti），且 ICW4
        // 后立即 OCW1 掩回。
        outb(PIC1_CMD, 0x11);
        io_wait();
        outb(PIC1_DATA, 0x20); // ICW2：主片向量基 0x20（IRQ0 → 向量 0x20）
        io_wait();
        outb(PIC1_DATA, 0x04); // ICW3：主片 IRQ2 接从片
        io_wait();
        outb(PIC1_DATA, 0x01); // ICW4：8086 模式
        io_wait();
        outb(PIC2_CMD, 0x11);
        io_wait();
        outb(PIC2_DATA, 0x28); // ICW2：从片向量基 0x28
        io_wait();
        outb(PIC2_DATA, 0x02); // ICW3：从片级联 id 2
        io_wait();
        outb(PIC2_DATA, 0x01); // ICW4
        io_wait();
        outb(PIC1_DATA, 0xFE); // OCW1：只放行 IRQ0（bit0=0）
        outb(PIC2_DATA, 0xFF); // 从片全掩
    }
}

fn pic_eoi_master() {
    unsafe { outb(PIC1_CMD, 0x20) }; // 非特定 EOI
}

fn pit_init() {
    // 输入时钟 1193182Hz；mode 3 方波 + lobyte/hibyte（PC 定时器传统配置 0x36）
    let div = 1_193_182u32 / PIT_HZ;
    unsafe {
        outb(PIT_CMD, 0x36);
        outb(PIT_CH0, (div & 0xFF) as u8);
        outb(PIT_CH0, ((div >> 8) & 0xFF) as u8);
    }
}

/// PIT IRQ 的架构边界：当前 x86 最小运行域只记账并发送 EOI；共享
/// berry-sched 接入时必须在此处替换为统一的 `on_irq_tick` trampoline，
/// 不能在PIC handler内直接调用AArch64 HAL。保持该钩子单一，便于后续
/// x86 单核→APIC 多核逐步接线。
#[no_mangle]
extern "C" fn x86_timer_irq(frame: *const sched_hal::IrqFrameTail) {
    note_rsp();
    #[cfg(all(feature = "pvh-smp", feature = "x86-hpet"))]
    pvh_smp::hpet_ack();
    let ticks = TIMER_TICKS.fetch_add(1, Ordering::Relaxed) + 1;
    if ticks >= USER_WATCHDOG_TICKS
        && MAIN_PROGRESS.load(Ordering::Acquire) != 2
        && SCHED_USER_ACTIVE.load(Ordering::Acquire) != 0
        && !TIMER_WATCHDOG_FIRED.swap(true, Ordering::AcqRel)
    {
        serial_puts(b"X86 FAIL: early user watchdog ticks=");
        put_dec(ticks as u32);
        serial_puts(b" active=");
        put_dec(SCHED_USER_ACTIVE.load(Ordering::Relaxed) as u32);
        serial_puts(b" gate=");
        put_dec(SCHED_USER_GATE_SIGNAL_MATCHES.load(Ordering::Relaxed) as u32);
        serial_puts(b" sig=");
        put_dec(SCHED_USER_SIGNAL_MATCHES.load(Ordering::Relaxed) as u32);
        serial_puts(b" dsig=");
        put_dec(SCHED_USER_D_SIGNAL_MATCHES.load(Ordering::Relaxed) as u32);
        serial_puts(b" tout=");
        put_dec(SCHED_USER_TIMEOUT_SEEN.load(Ordering::Relaxed) as u32);
        serial_puts(b" utk=");
        put_dec(USER_TICKS.load(Ordering::Relaxed) as u32);
        serial_puts(b" schedtick=");
        put_dec(x86_sched_tick_count() as u32);
        serial_puts(b" rq=");
        put_dec(berry_sched::cpu_drain_snapshot(0).rq_len as u32);
        serial_puts(b" sw=");
        put_dec(sched_hal::sw_park_readout().0 as u32);
        let cur = berry_sched::current_task_ptr();
        if cur.is_null() {
            serial_puts(b" current=null\n");
        } else {
            serial_puts(b" current=");
            for &b in unsafe { (*cur).name.iter().take(16) } {
                serial_putc(b);
            }
            serial_puts(b" state=");
            let state = match unsafe { (*cur).state } {
                berry_sched::TaskState::Ready => 0,
                berry_sched::TaskState::Running => 1,
                berry_sched::TaskState::Blocked => 2,
                berry_sched::TaskState::Exited => 3,
            };
            put_dec(state);
            serial_puts(b" slice=");
            put_dec(unsafe { (*cur).slice_left } as u32);
            serial_puts(b"\n");
        }
        // This is the failure path itself: leave the interrupted user frame parked and
        // make smoke observe X86 FAIL immediately, rather than waiting for its deadline.
        x86_halt();
    }
    // P7-x13：EOI 先于调度边界——边界内可能 `context_switch` 切走本 ISR（aarch64 的
    // 「每任务内核栈自带 IRQ 帧」模型）：若 EOI 留在切换之后，i8259 的 ISR 位滞留 →
    // 不再投 IRQ0 → 新任务 sti 后永无 tick → 永不切回（QEMU 实证：-d int 8s 仅 1 次
    // v=20，探针补发一次 EOI 后恢复 100Hz）。IF 此刻仍为 0（中断门），EOI 后不会在
    // 本函数内嵌套；下一次 IRQ0 最早在 iretq / 新任务 sti 之后到来。
    pic_eoi_master();
    x86_sched_tick_boundary(frame);
}

/// P7-x9：时间 face 的三架构臂（PIT 100Hz 单核形）——时钟读 = PIT 拍计数；
/// 武装/屏蔽空实现（见 init 调用点注）。
fn pit_now() -> u64 {
    TIMER_TICKS.load(Ordering::Relaxed) as u64
}
/// `timer::init` 武装臂：BSP 的 PIT 保持 100 Hz 周期不动；AP 由 pvh_smp 换算成
/// 本核 LAPIC oneshot 初值（切片 10——此前是空函数，sched 的 arm 在 AP 上零效果）。
fn pit_arm(deadline: u64) {
    #[cfg(feature = "pvh-smp")]
    pvh_smp::ap_timer_arm(deadline);
    #[cfg(not(feature = "pvh-smp"))]
    let _ = deadline;
}
fn pit_mask(masked: bool) {
    #[cfg(feature = "pvh-smp")]
    pvh_smp::ap_timer_mask(masked);
    #[cfg(not(feature = "pvh-smp"))]
    let _ = masked;
}

/// TSC 时基（切片 9）：`cntvct` 从 BSP 的 PIT 拍计数切到每核自己的 TSC。
/// PIT 拍作时基时 AP 的每次 tick 读到的是 BSP 的全局拍数——AP 的 LAPIC 周期
/// 与 PIT 无关，`tick_on` 每次减的 slice 是 0 或 1 拍（随机），timeout/deadline
/// 在 AP 上失真。TSC 在 x86_64 上 per-CPU 单调（QEMU 所有 vCPU 共享基准；真机
/// INVTSC 同步），频率由 PIT 校准（10 拍窗口，±0.1%）。
///
/// 刻度化：`cntvct = rdtsc >> TSC_SHIFT`。tickface 快路（单乘）只对 ≤1 GHz 的
/// 刻度开放，TSC 原始频率 1–5 GHz 会落到慢路（每次换算一次 u64 除法）；>>10 后
/// 1–5 GHz 变 1–5 MHz 刻度，快路有效，分辨率 0.2–1 µs——比 PIT 的 10 ms 细
/// 10⁴ 倍。片长 = 刻度频率/SLICE_HZ(10) = 100 ms，与 aarch64 virt（62.5 MHz/10）
/// 同量级；PIT 时基下的 1 s 片是粗度妥协。
const TSC_SHIFT: u32 = 10;
pub(crate) static TSC_HZ: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

fn tsc_now() -> u64 {
    // SAFETY: rdtsc 非特权、无副作用。
    unsafe { core::arch::x86_64::_rdtsc() >> TSC_SHIFT }
}

/// 用 PIT 校准 TSC 频率。前置：PIT 已稳定运行（`TIMER_TICKS` 在涨）、IRQ 开。
/// 窗口 = 10 拍（100 ms）。返回 TSC Hz；PIT 停摆返回 0。
fn tsc_calibrate() -> u64 {
    const WINDOW: u64 = 10;
    let t0 = TIMER_TICKS.load(Ordering::Relaxed) as u64;
    let c0 = tsc_now();
    loop {
        let t1 = TIMER_TICKS.load(Ordering::Relaxed) as u64;
        if t1.wrapping_sub(t0) >= WINDOW {
            let c1 = tsc_now();
            let hz = (c1 - c0).wrapping_mul(PIT_HZ as u64) / WINDOW;
            TSC_HZ.store(hz, Ordering::Release);
            return hz;
        }
        hlt();
    }
}


#[inline]
fn x86_sched_tick_count() -> usize {
    sched_hal::tick_boundary_count() as usize
}

#[derive(Clone, Copy)]
#[repr(C, align(16))] // IDT 基址 16 对齐（SDM 要求至少 8；16 全覆盖）
struct GateEntry {
    off_lo: u16,
    sel: u16,
    ist: u8,
    typ: u8, // P|DPL|S|type：0x8E = 在位 + DPL0 + 中断门（type 0xE）
    off_mid: u16,
    off_hi: u32,
    zero: u32,
}

#[repr(C, packed)] // lidt 读 10 字节：u16 limit + u64 base 紧排，无 Rust 对齐垫
struct Idtr {
    limit: u16,
    base: u64,
}

// wire 形状编译期钉板（TaskContext 偏移 const assert 同款惯例）：布局错 =
// 静默错硬件交互，单侧漂移须在编译期炸响。
const _: () = assert!(core::mem::size_of::<GateEntry>() == 16); // IDT 每门 16B 步进
const _: () = assert!(core::mem::size_of::<Idtr>() == 10); // lidt 读 6+8=10B（64 位）

static mut IDT: [GateEntry; 256] = [GateEntry {
    off_lo: 0,
    sel: 0,
    ist: 0,
    typ: 0,
    off_mid: 0,
    off_hi: 0,
    zero: 0,
}; 256];

/// 门构造：sel 0x08（GDT 64 位代码段）/ typ 0x8E（在位 + DPL0 中断门——进入
/// 即清 IF 防重入）。ist：0 = 用当前 RSP（red zone 已被 builtin target 禁）；
/// 1 = 换 TSS.IST[0] 专用栈（#DF/#SS——异常处理中栈再故障不在腐化栈上三重
/// 故障，P7-x2 refuted 留档「ist=0 加固项」的 P7-x4 兑现）。
fn make_gate(isr: usize, ist: u8) -> GateEntry {
    GateEntry {
        off_lo: (isr & 0xFFFF) as u16,
        sel: 0x08,
        ist,
        typ: 0x8E,
        off_mid: ((isr >> 16) & 0xFFFF) as u16,
        off_hi: (isr >> 32) as u32,
        zero: 0,
    }
}

/// 0..31 CPU 异常桩地址（BSP 与 AP IDT 共用——AP 上任何异常都必须进同一套
/// `exc_common` → `x86_exception`，用户态来源走 CPL3 击杀臂，不再静默 halt）。
pub(crate) fn x86_exception_stubs() -> [usize; 32] {
    [
        core::ptr::addr_of!(exc_stub_0) as usize,
        core::ptr::addr_of!(exc_stub_1) as usize,
        core::ptr::addr_of!(exc_stub_2) as usize,
        core::ptr::addr_of!(exc_stub_3) as usize,
        core::ptr::addr_of!(exc_stub_4) as usize,
        core::ptr::addr_of!(exc_stub_5) as usize,
        core::ptr::addr_of!(exc_stub_6) as usize,
        core::ptr::addr_of!(exc_stub_7) as usize,
        core::ptr::addr_of!(exc_stub_8) as usize,
        core::ptr::addr_of!(exc_stub_9) as usize,
        core::ptr::addr_of!(exc_stub_10) as usize,
        core::ptr::addr_of!(exc_stub_11) as usize,
        core::ptr::addr_of!(exc_stub_12) as usize,
        core::ptr::addr_of!(exc_stub_13) as usize,
        core::ptr::addr_of!(exc_stub_14) as usize,
        core::ptr::addr_of!(exc_stub_15) as usize,
        core::ptr::addr_of!(exc_stub_16) as usize,
        core::ptr::addr_of!(exc_stub_17) as usize,
        core::ptr::addr_of!(exc_stub_18) as usize,
        core::ptr::addr_of!(exc_stub_19) as usize,
        core::ptr::addr_of!(exc_stub_20) as usize,
        core::ptr::addr_of!(exc_stub_21) as usize,
        core::ptr::addr_of!(exc_stub_22) as usize,
        core::ptr::addr_of!(exc_stub_23) as usize,
        core::ptr::addr_of!(exc_stub_24) as usize,
        core::ptr::addr_of!(exc_stub_25) as usize,
        core::ptr::addr_of!(exc_stub_26) as usize,
        core::ptr::addr_of!(exc_stub_27) as usize,
        core::ptr::addr_of!(exc_stub_28) as usize,
        core::ptr::addr_of!(exc_stub_29) as usize,
        core::ptr::addr_of!(exc_stub_30) as usize,
        core::ptr::addr_of!(exc_stub_31) as usize,
    ]
}

fn idt_init() {
    // 0..31 CPU 异常门 + 0x20 定时器门。仅 bsh-input 另装 IRQ1/4。其他向量无门 →
    // 触发即 #GP(13) → dump + EXC panic halt（有门可观测，三重故障路退役）。
    let stubs = x86_exception_stubs();
    unsafe {
        let idt: *mut GateEntry = core::ptr::addr_of_mut!(IDT).cast();
        for (v, s) in stubs.iter().enumerate() {
            idt.add(v).write(make_gate(*s, 0));
        }
        idt.add(0x20).write(make_gate(core::ptr::addr_of!(timer_isr) as usize, 0));
        #[cfg(feature = "bsh-input")]
        idt.add(0x21).write(make_gate(core::ptr::addr_of!(bsh_uart::bsh_key_irq) as usize, 0));
        #[cfg(feature = "bsh-input")]
        idt.add(0x24).write(make_gate(core::ptr::addr_of!(bsh_uart::bsh_rx_irq) as usize, 0));
        // #DF(8)/#SS(12) 挂 IST1：栈类故障自身常因栈坏——ist=0 会把 handler
        // 落回腐化栈再故障 = 三重故障静默退场；IST1 专用栈保住 dump 面。
        // （lidt 起 ist=1 门就可能真读 TSS——gdt_tss_init 必须已先跑。）
        idt.add(8).write(make_gate(stubs[8], 1));
        idt.add(12).write(make_gate(stubs[12], 1));
        let idtr = Idtr {
            limit: (core::mem::size_of::<[GateEntry; 256]>() - 1) as u16,
            base: idt as u64,
        };
        asm!(
            "lidt (%rax)",
            in("rax") (&idtr as *const Idtr),
            options(att_syntax, nostack, preserves_flags)
        );
    }
}

fn sti() {
    // sti 置 IF（改 RFLAGS）——不得标 preserves_flags
    unsafe { asm!("sti", options(att_syntax, nomem, nostack)) };
}

/// P7-x10：清 IF（改 RFLAGS）——不得标 preserves_flags。IRQ face 的关中断钩子用。
fn cli() {
    // SAFETY: 只改 RFLAGS.IF。
    unsafe { asm!("cli", options(att_syntax, nomem, nostack)) };
}

/// P7-x10：读 RFLAGS 全宽（IF 位 bit 9 与 HAL 面保存值同位）。IRQ face 的保存钩子用。
fn rflags() -> u64 {
    let f: u64;
    // SAFETY: pushfq/pop 只读标志寄存器。
    unsafe { asm!("pushfq", "pop {0}", out(reg) f, options(att_syntax, preserves_flags)) };
    f
}

/// IRQ face 四钩子（bin 侧物理臂）：保存 = 读 RFLAGS 后 cli；恢复 = 按保存值 IF 位 sti。
pub(crate) fn x86_irq_save() -> u64 {
    let f = rflags();
    cli();
    f & berry_hal_x86_64::RFLAGS_IF_BIT
}
pub(crate) fn x86_irq_restore(f: u64) {
    if f & berry_hal_x86_64::RFLAGS_IF_BIT != 0 {
        sti();
    }
}
fn x86_irq_enable() {
    sti();
}
fn x86_irq_disable() {
    cli();
}
fn x86_irq_enabled() -> bool {
    rflags() & berry_hal_x86_64::RFLAGS_IF_BIT != 0
}

/// P7-x16/x18：调度用户任务在役**计数**（多用户任务并存）/ 按退出码记账（dispatch 的
/// nr=2 分流依据；退出码即任务身份：22 = 用户 A、28 = 用户 B）。
pub(crate) static SCHED_USER_ACTIVE: AtomicUsize = AtomicUsize::new(0);
static SCHED_USER_EXIT_A: AtomicBool = AtomicBool::new(false);
static SCHED_USER_EXIT_B: AtomicBool = AtomicBool::new(false);
/// P7-x19：用户 C keyed wait 后的真实 tick 差；不再用常量人为抬高样本。
static SCHED_USER_EXIT_C: AtomicUsize = AtomicUsize::new(usize::MAX);
/// P7-x20/P7-x30：用户 D（UTILITY + AOD keyed wake）的真实 keyed-wait 时长。
static SCHED_USER_EXIT_D: AtomicUsize = AtomicUsize::new(usize::MAX);
/// P7-x21：D 的 sleep 是否真正打开过运行期 coalesce 门（AOD pressure + UTILITY intent）。
static SCHED_USER_COALESCE_SEEN: AtomicBool = AtomicBool::new(false);
static SCHED_USER_UTILITY_SEEN: AtomicBool = AtomicBool::new(false);
static SCHED_USER_CONFIG_RESTORED: AtomicBool = AtomicBool::new(false);
/// C/D 的启动闸门：A/B 退出后一次 keyed Signaled 唤醒两名 waiter，去掉 nr=64 轮询。
static SCHED_USER_AB_EXITED: AtomicUsize = AtomicUsize::new(0);
static SCHED_USER_GATE_SIGNAL_MATCHES: AtomicUsize = AtomicUsize::new(0);
static SCHED_USER_GATE_WAKE_MATCHES: AtomicUsize = AtomicUsize::new(0);
static SCHED_USER_GATE_TIMEOUT: AtomicBool = AtomicBool::new(false);
const USER_AB_WAKE_OBJ: usize = 0x5A17_2202;
const USER_AB_WAKE_SIG: u64 = 1 << 35;
/// P7-x22：用户 C keyed sleep → yielder `wake_matching` 的活证。
static SCHED_USER_SIGNAL_ARMED: AtomicBool = AtomicBool::new(false);
static SCHED_USER_SIGNAL_SEEN: AtomicBool = AtomicBool::new(false);
static SCHED_USER_SIGNAL_MATCHES: AtomicUsize = AtomicUsize::new(0);
/// P7-x24：同一 keyed waiter 第二次唤醒的幂等证据（wake_matching 返回 0）。
static SCHED_USER_SIGNAL_REPEAT_ZERO: AtomicBool = AtomicBool::new(false);
/// P7-x30：D 的 AOD/coalesce sleep 也用独立 keyed wake，避免最后一个阻塞者只靠超时。
static SCHED_USER_D_SIGNAL_ARMED: AtomicBool = AtomicBool::new(false);
static SCHED_USER_D_SIGNAL_SEEN: AtomicBool = AtomicBool::new(false);
static SCHED_USER_D_SIGNAL_MATCHES: AtomicUsize = AtomicUsize::new(0);
static SCHED_USER_D_SIGNAL_REPEAT_ZERO: AtomicBool = AtomicBool::new(false);
const USER_D_WAKE_OBJ: usize = 0x5A17_2201;
const USER_D_WAKE_SIG: u64 = 1 << 34;
const USER_WAKE_OBJ: usize = 0x5A17_2200;
const USER_WAKE_SIG: u64 = 1 << 33;
/// C 在 keyed Signaled 后另做一次纯 sleep；nr=66 只有真实 expire 才置位。
static SCHED_USER_TIMEOUT_SEEN: AtomicBool = AtomicBool::new(false);
static SCHED_USER_FATAL: AtomicBool = AtomicBool::new(false);

/// P7-x17：切换钩子对两名用户分别钉住「时间片抢占」和「随后重新切入」。
/// `SwitchKind::Preempt` 来自真实 tick 片耗尽，不把 Block/Exit 误算成抢占。
static SCHED_USER_A_PREEMPTED: AtomicBool = AtomicBool::new(false);
static SCHED_USER_A_RETURNED: AtomicBool = AtomicBool::new(false);
static SCHED_USER_B_PREEMPTED: AtomicBool = AtomicBool::new(false);
static SCHED_USER_B_RETURNED: AtomicBool = AtomicBool::new(false);
static USER_TICKS_A: AtomicUsize = AtomicUsize::new(0);
static USER_TICKS_B: AtomicUsize = AtomicUsize::new(0);

fn x86_sched_switch_probe(prev: &berry_sched::Task, next: &berry_sched::Task, kind: berry_sched::SwitchKind) {
    let prev_a = prev.name == b"x86user";
    let prev_b = prev.name == b"x86user2";
    let next_a = next.name == b"x86user";
    let next_b = next.name == b"x86user2";
    if kind == berry_sched::SwitchKind::Preempt {
        if prev_a { SCHED_USER_A_PREEMPTED.store(true, Ordering::Release); }
        if prev_b { SCHED_USER_B_PREEMPTED.store(true, Ordering::Release); }
    }
    if next_a && !prev_a && SCHED_USER_A_PREEMPTED.load(Ordering::Acquire) {
        SCHED_USER_A_RETURNED.store(true, Ordering::Release);
    }
    if next_b && !prev_b && SCHED_USER_B_PREEMPTED.load(Ordering::Acquire) {
        SCHED_USER_B_RETURNED.store(true, Ordering::Release);
    }
}

/// wake_matching 的调用契约是 IRQ 屏蔽窗；yielder 本身保持 IF=1 等待中断，
/// 所以每次匹配都显式保存/清除/恢复 IF，避免在锁窗中被 tick 重入。
#[inline]
fn x86_wake_matching(obj: usize, signals: u64) -> usize {
    let saved = x86_irq_save();
    let matched = berry_sched::wake_matching(obj, signals);
    x86_irq_restore(saved);
    matched
}

/// P7-x17：让点任务自证计数（每醒一次 +1）；醒 `YIELDER_GOAL` 次后退出。
static YIELDER_TICKS: AtomicUsize = AtomicUsize::new(0);
const YIELDER_GOAL: usize = 2;
/// P7-x17：落在用户态（帧 cs=0x1B）的 tick 数——用户任务被中断/抢占的直接证据。
static USER_TICKS: AtomicUsize = AtomicUsize::new(0);

extern "C" fn x86_sched_yielder(_arg: usize) -> ! {
    berry_hal_x86_64::enable_irq();
    loop {
        let k = YIELDER_TICKS.fetch_add(1, Ordering::Relaxed) + 1;
        if SCHED_USER_SIGNAL_ARMED.load(Ordering::Acquire) {
            let matched = x86_wake_matching(USER_WAKE_OBJ, USER_WAKE_SIG);
            if matched != 0 {
                SCHED_USER_SIGNAL_MATCHES.fetch_add(matched, Ordering::AcqRel);
                SCHED_USER_SIGNAL_ARMED.store(false, Ordering::Release);
                // 同键/同信号再次唤醒：睡者已摘，必须没有重复匹配。
                if x86_wake_matching(USER_WAKE_OBJ, USER_WAKE_SIG) == 0 {
                    SCHED_USER_SIGNAL_REPEAT_ZERO.store(true, Ordering::Release);
                }
            }
        }
        if SCHED_USER_D_SIGNAL_ARMED.load(Ordering::Acquire) {
            let matched = x86_wake_matching(USER_D_WAKE_OBJ, USER_D_WAKE_SIG);
            if matched != 0 {
                SCHED_USER_D_SIGNAL_MATCHES.fetch_add(matched, Ordering::AcqRel);
                SCHED_USER_D_SIGNAL_ARMED.store(false, Ordering::Release);
                if x86_wake_matching(USER_D_WAKE_OBJ, USER_D_WAKE_SIG) == 0 {
                    SCHED_USER_D_SIGNAL_REPEAT_ZERO.store(true, Ordering::Release);
                }
            }
        }
        // 两个 keyed sleeper 都真正摘下后才退出；避免最后一个 waiter 尚未入 SLEEPQ 时退场。
        if k >= YIELDER_GOAL
            && SCHED_USER_SIGNAL_MATCHES.load(Ordering::Acquire) == 1
            && SCHED_USER_D_SIGNAL_MATCHES.load(Ordering::Acquire) == 1
        {
            berry_sched::exit_current();
        }
        x86_wfi();
    }
}

/// P7-x15：ktest 独占任务盒的入口（永不执行——盒只进 REAPQ/离场槽）。
extern "C" fn x86_sched_dummy(_arg: usize) -> ! {
    loop {
        x86_wfi();
    }
}

/// P7-x13：探针任务自证计数（每醒一次 +1）；醒 `PROBE_GOAL` 次后退出。
static PROBE_TICKS: AtomicUsize = AtomicUsize::new(0);
const PROBE_GOAL: usize = 3;

/// P7-x12/x13：调度器探针任务——经 berry-sched spawn 入 RQ，首个 tick 直派：切换 asm
/// 的 ret 弹 trampoline → rdi=arg → 进此函数。此刻 **IF=0**（中断门进入 ISR 后切来，
/// 新任务的 IF 态由任务自管——aarch64 任务入口同律）：先经 HAL 面开中断（IF 影子同步），
/// 再「等中断 → 计数」PROBE_GOAL 次后 `exit_current`（切回 IDLE = boot 环；退出任务经
/// REAPQ 由 tick 排水回收）。不退出就是独占者——RQ 空时片燃尽不出选（设计如此），
/// boot 环永不恢复（QEMU 实证：989 拍全落在探针栈上）。
extern "C" fn x86_sched_probe(_arg: usize) -> ! {
    berry_hal_x86_64::enable_irq();
    loop {
        let k = PROBE_TICKS.fetch_add(1, Ordering::Relaxed) + 1;
        if k >= PROBE_GOAL {
            berry_sched::exit_current();
        }
        x86_wfi();
    }
}

/// P7-x10：idle 钩子（bin 侧物理臂）。
/// x86 的 WFI 语义（刀 15 发现）：aarch64 的 WFI 在中断屏蔽下也被 pending 中断唤醒——共享
/// `idle_loop` 以 IF=0 进 `idle_wait`、醒后再短暂开中断取走，就建立在这个语义上；x86 的 `hlt`
/// 在 IF=0 下**不醒**（只有 NMI/SMI/reset），BSP 从没跑过空闲环所以这条缝今天才暴露。
/// 做法：先查 pending（8259 IRR + LAPIC IRR），有则直接返回（环随后 enable_irq 取走）；
/// 否则 `pushfq; sti; hlt; popfq`（保留调用方 IF）。醒来后环在再次睡前重查工作量（pick/
/// has_eligible 先于 idle_wait），
/// 故无丢失唤醒。**无残余窗口**：x86 的 STI 中断允许效果延迟一条指令生效（STI shadow）——
/// `sti` 之前已 pending 的中断一定在 `hlt` 执行之后才被识别、hlt 随即唤醒，中断不可能卡在
/// sti 与 hlt 之间（Linux `native_safe_halt` 用 `sti; hlt` 正是此理）；`irq_pending()` 预检因此
/// 只是优化（省一次立刻醒的 hlt 进入），不是正确性所需。
fn x86_wfi() {
    // `legacy-bsp-park` 回退：裸 hlt（旧 BSP park 环与 AP 环都以 IF=1 进 `idle_wait`）。
    // WFI 语义版随 `bsp-idle-loop`（pvh-smp 默认）编入。曾以为它导致 "no EL0 ticks after TLB
    // shootdown"（1/4），后来证实是探针射落门的时序彩票（≥4 拍才射落、任务寿命已过大半）。
    #[cfg(any(not(feature = "bsp-idle-loop"), feature = "legacy-bsp-park"))]
    {
        hlt();
    }
    // IF=1：裸 hlt（AP 环）。IF=0（共享 idle_loop）：查 pending（有则返回，环随后 enable_irq
    // 取走）；否则 sti;hlt;popfq 保留 IF=0（环醒后自己 enable/disable）。醒来后环在再次睡前重查
    // 工作量（pick/has_eligible 先于 idle_wait），故无丢失唤醒；STI shadow 保证 `sti` 前
    // pending 的中断在 hlt 后识别（见函数头注释），无残余窗口。
    #[cfg(all(feature = "bsp-idle-loop", not(feature = "legacy-bsp-park")))]
    {
        if rflags_if() {
            hlt();
            return;
        }
        if irq_pending() {
            return;
        }
        unsafe {
            // pushfq/popfq 触碰栈（红区不可用）：不给 nostack/nomem。
            asm!("pushfq", "sti", "hlt", "popfq");
        }
    }
}
#[cfg(all(feature = "bsp-idle-loop", not(feature = "legacy-bsp-park")))]
#[inline]
fn rflags_if() -> bool {
    let f: u64;
    unsafe {
        asm!("pushfq", "pop {}", out(reg) f, options(nostack));
    }
    f & 0x200 != 0
}
#[cfg(all(feature = "bsp-idle-loop", not(feature = "legacy-bsp-park")))]
/// 8259 IRR（只有 cpu 0 查：PIC 由 BSP 持有，AP 写 OCW3 会改 BSP 的读选择——首版就撞了
/// "no EL0 ticks after TLB shootdown"；OCW3=0x0A 选 IRR 读，0x0B 是 ISR；屏蔽从片级联位 2）
/// + LAPIC IRR（0x200..0x270，所有核）。
fn irq_pending() -> bool {
    if berry_hal_x86_64::smp::cpu_id() == 0 {
        unsafe {
            outb(0x20, 0x0A);
            let master = inb(0x20);
            outb(0xA0, 0x0A);
            let slave = inb(0xA0);
            if master & 0xFB != 0 || slave != 0 {
                return true;
            }
        }
    }
    #[cfg(feature = "pvh-smp")]
    {
        // AP 与 BSP 都经 LAPIC 收 IPI/定时器；x2APIC 不在支持面。
        if pvh_smp::lapic_irq_pending() {
            return true;
        }
    }
    false
}
fn x86_halt() -> ! {
    cli();
    loop {
        hlt();
    }
}

// ---------- P7-x2：异常 dump 面 + #UD 自证恢复（ADR #41 五原语之 3/5）----------

/// 异常帧 = exc_common 入栈布局（字段序 = 内存升序）。rsp/ss 仅 CPL3 来源
/// 有效（CPU 才压）；CPL0 来源这两槽不存在——handler 只在 cs&3 != 0 时读。
#[repr(C)]
struct ExcFrame {
    rax: u64,
    rcx: u64,
    rdx: u64,
    rbx: u64,
    rbp: u64,
    rsi: u64,
    rdi: u64,
    r8: u64,
    r9: u64,
    r10: u64,
    r11: u64,
    r12: u64,
    r13: u64,
    r14: u64,
    r15: u64,
    vec: u64, // 桩压的向量号（非 CPU 行为）
    err: u64, // CPU 错误码（无错误码向量 = 桩压 0 占位）
    rip: u64,
    cs: u64,
    rflags: u64,
    rsp: u64, // 以下两字段仅 CPL3 来源有效
    ss: u64,
}

// wire 形状编译期钉板（GateEntry/Idtr 同款惯例）：15 GP（rsp 除外——它就
// 是帧锚，被中断者 rsp = 帧基 + 176 处由 CPU/桩秩序隐含）+ vec + err +
// rip/cs/rfl + rsp/ss = 22 × 8 = 176B。
const _: () = assert!(core::mem::size_of::<ExcFrame>() == 176);

const EXC_NAMES: [&str; 32] = [
    "#DE", "#DB", "NMI", "#BP", "#OF", "#BR", "#UD", "#NM", "#DF", "#CO", "#TS", "#NP", "#SS",
    "#GP", "#PF", "rsvd", "#MF", "#AC", "#MC", "#XM", "#VE", "#CP", "rsvd", "rsvd", "rsvd", "rsvd",
    "rsvd", "rsvd", "#HV", "#VC", "#SX", "rsvd",
];

static EXC_SELFTEST: AtomicBool = AtomicBool::new(false);
static EXC_RECOVERED: AtomicBool = AtomicBool::new(false);
/// 切片 8：最近一次用户态故障（CPL3 来源异常）的取证面——向量、rip、CR2。
pub(crate) static USER_FAULT_VEC: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
pub(crate) static USER_FAULT_RIP: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
pub(crate) static USER_FAULT_CR2: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
const EXC_CANARY: u64 = 0x600d_f00d_c0de_0006; // 低 4 位 = #UD 向量号 6

fn read_cr2() -> u64 {
    let v: u64;
    unsafe { asm!("mov %cr2, {}", out(reg) v, options(att_syntax, nomem, nostack, preserves_flags)) };
    v
}

/// dump 寄存器行助手：` name=0x…`（16 位定宽 hex，见 put_hex64 注）
fn dump_reg(name: &[u8], v: u64) {
    serial_putc(b' ');
    serial_puts(name);
    serial_puts(b"=0x");
    put_hex64(v);
}

fn exc_dump(f: &ExcFrame) {
    let vec = f.vec as usize;
    let name = if vec < 32 { EXC_NAMES[vec] } else { "???" };
    serial_puts(b"EXC dump vec=");
    put_dec(vec as u32);
    serial_putc(b' ');
    serial_puts(name.as_bytes());
    serial_puts(b" err=0x");
    put_hex64(f.err);
    dump_reg(b"rip", f.rip);
    dump_reg(b"cs", f.cs);
    dump_reg(b"rfl", f.rflags);
    if vec == 14 {
        dump_reg(b"cr2", read_cr2()); // #PF：故障线性地址（ARM64 FAR 对位面）
    }
    if f.cs & 3 != 0 {
        dump_reg(b"rsp", f.rsp); // CPL3 来源才读（两槽才存在）
        dump_reg(b"ss", f.ss);
    }
    serial_puts(b"\n rax=0x");
    put_hex64(f.rax);
    dump_reg(b"rcx", f.rcx);
    dump_reg(b"rdx", f.rdx);
    dump_reg(b"rbx", f.rbx);
    serial_puts(b"\n rbp=0x");
    put_hex64(f.rbp);
    dump_reg(b"rsi", f.rsi);
    dump_reg(b"rdi", f.rdi);
    dump_reg(b"r8", f.r8);
    serial_puts(b"\n r9=0x");
    put_hex64(f.r9);
    dump_reg(b"r10", f.r10);
    dump_reg(b"r11", f.r11);
    dump_reg(b"r12", f.r12);
    serial_puts(b"\n r13=0x");
    put_hex64(f.r13);
    dump_reg(b"r14", f.r14);
    dump_reg(b"r15", f.r15);
    serial_puts(b"\n");
}

/// 异常公共入口（exc_common 桩调入，frame 映射在栈上）。v1 政策：
/// dump 落串口后——#UD 且自证 armed 且 CPL0 来源 → rip+2 恢复续行（ud2 两
/// 字节，自证专用路径）；其余一律 `EXC panic` + cli halt（真异常 loud 死，
/// smoke 快败 grep EXC panic；-no-reboot 下 QEMU 停在原地不刷日志）。
/// 自证 arm 与 ud2 间是 ~3 条直代码无分支无 #UD 源——armed 窗口内不存在
/// 「别处 #UD 被误恢复」的可达路径（release 代码零 ud2/unreachable 指令）。
#[no_mangle]
extern "C" fn x86_exception(frame: &mut ExcFrame) {
    note_rsp();
    exc_dump(frame);
   if frame.vec == 8 {
       // #DF forensics: which CPU, its TSS.rsp0 and CR3 — the two things a
       // CPL3→CPL0 syscall-entry fault depends on.
       let cpu = berry_hal_x86_64::smp::cpu_id();
       let rsp0 = unsafe { core::ptr::addr_of!(PER_CPU_TSS[cpu]).cast::<u8>().add(4).cast::<u64>().read_unaligned() };
       let cr3: u64;
       unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nostack, preserves_flags)) };
       serial_puts(b"X86 #DF cpu=");
       put_dec(cpu as u32);
       serial_puts(b" rsp0=0x");
       put_hex64(rsp0);
       serial_puts(b" cr3=0x");
       put_hex64(cr3);
       serial_puts(b"\n");
   }
    // Slice 8: a fault from CPL3 is a *task* fault, not a kernel fault. The
    // current task is a user task (ttbr0 != 0 — no kernel path runs at CPL3),
    // so deliver it the way aarch64 does: count, record, switch away forever.
    // The fault frame lives on the dying task's own kernel stack (TSS.rsp0).
    // Before this arm any user wild pointer halted the whole machine.
    if frame.cs & 3 != 0 {
        USER_FAULT_VEC.store(frame.vec as u32, Ordering::Relaxed);
        USER_FAULT_RIP.store(frame.rip, Ordering::Relaxed);
        USER_FAULT_CR2.store(read_cr2(), Ordering::Relaxed);
        // Second-fault detector: a user task that already exited and faulted
        // again means something re-dispatched a dead task (its kstack/L4 may
        // already be recycled). Surface it loudly instead of #DF'ing later.
        if let Some(state) = berry_sched::current_task_state_debug() {
            if state == berry_sched::TaskStateDebug::Exited {
                serial_puts(b"X86 FAIL: CPL3 fault on an already-exited task vec=");
                put_dec(frame.vec as u32);
                serial_puts(b" rip=0x");
                put_hex64(frame.rip);
                serial_puts(b"\n");
                x86_halt();
            }
        }
        // SAFETY: exception context (IF=0, no locks held); CURRENT is a user task.
        unsafe { berry_sched::user_fault_exit() }
    }
    if frame.vec == 6 && frame.cs & 3 == 0 && EXC_SELFTEST.swap(false, Ordering::SeqCst) {
        frame.rip += 2; // 恢复点 = ud2 后第一条（asm 块内/编译器代码皆续行）
        EXC_RECOVERED.store(true, Ordering::SeqCst);
        return;
    }
    serial_puts(b"EXC panic\n");
    unsafe { asm!("cli", options(att_syntax, nomem, nostack)) };
    park();
}

// ---------- P7-x3：内核任务上下文切换（ADR #41 五原语之 4/5）----------
// SysV 协作式切换的最小契约集：callee-saved GP + rsp。不保存 caller-saved
// （调用边界约定本就可破坏）、不保存 XMM（builtin target -sse 软浮点，二进制
// 零 xmm 指令——P7-x1 纪律）、不保存 rflags/IF（单核协作式切换，任务间共享
// 中断使能态；timer 中断落在当前栈上、iretq 原样返回，与切换 asm 无交织）。
// ARM64 task.rs TaskContext 的 x86 对位面。

// P7-x11：TaskContext 形状迁入 berry-hal-x86_64::task（host 可钉；下方 asm 偏移与
// crate 内 const 钉板逐一对齐——两侧单漂即编译期炸响）。
use berry_hal_x86_64::task::TaskContext;

// 保存当前任务的 callee-saved + rsp 进 *cur，载入 *next 的同名并 ret。对
// 「被切走的任务」这是一次正常的函数调用往返（SysV callee-saved 契约按逻辑
// 任务成立）；对新任务，ret 从其栈顶弹入口/续行点（call 帧仿真）。rdi/rsi
// 自身 caller-saved——先读后破坏安全（ret 前无再读）。
global_asm!(
    ".section .text, \"ax\"",
    ".globl context_switch",
    ".type context_switch, @function",
    "context_switch:",
    "    movq %rbx, 0(%rdi)",
    "    movq %rbp, 8(%rdi)",
    "    movq %r12, 16(%rdi)",
    "    movq %r13, 24(%rdi)",
    "    movq %r14, 32(%rdi)",
    "    movq %r15, 40(%rdi)",
    "    movq %rsp, 48(%rdi)",
    "    movq 0(%rsi), %rbx",
    "    movq 8(%rsi), %rbp",
    "    movq 16(%rsi), %r12",
    "    movq 24(%rsi), %r13",
    "    movq 32(%rsi), %r14",
    "    movq 40(%rsi), %r15",
    "    movq 48(%rsi), %rsp",
    "    ret",
    ".size context_switch, . - context_switch",
    options(att_syntax)
);

// 伪返回地址 gadget：entry 意外 ret 的落点。用 ud2 而非写 0（P7-x3 对抗
// 审查实抓）：地址 0 被自身恒等映射覆盖（PD[0] 2MiB supervisor RW、EFER
// 无 NXE），near-ret 到 0 无异常——执行的是物理 0 的 SeaBIOS IVT 残留字节
// （53 ff 00 f0… = push rbx; incl (%rax)（rax 落映射内时静默写穿 4B）→
// lock push → #UD(6) rip=0x3），向量/rip/机理全错。gadget 是 .text 内
// 符号：#UD(6) dump rip=ctx_bad_ret 精确直指，零栈操作零寄存器假设；
// EXC_SELFTEST 未 armed 时 #UD 走 EXC panic 分支（dump + halt loud），
// smoke-x86 的 "EXC panic" 快败 grep 兜底。
global_asm!(
    ".section .text, \"ax\"",
    ".globl ctx_bad_ret",
    ".type ctx_bad_ret, @function",
    "ctx_bad_ret:",
    "    ud2",
    ".size ctx_bad_ret, . - ctx_bad_ret",
    options(att_syntax)
);

// P7-x11：带 on_cpu 释放的切换臂 + 两枚任务入口 trampoline（berry-hal-x86_64::task
// 的钩子目标）。释放写落在「保存完 cur、载入 next 之前」——与 aarch64
// `context_switch_release` 的 `stlrb` 同位（x86 TSO 下单字节 store 即 release）。
global_asm!(
    ".section .text, \"ax\"",
    ".globl x86_context_switch_release",
    ".type x86_context_switch_release, @function",
    "x86_context_switch_release:",
    "    movq %rbx, 0(%rdi)",
    "    movq %rbp, 8(%rdi)",
    "    movq %r12, 16(%rdi)",
    "    movq %r13, 24(%rdi)",
    "    movq %r14, 32(%rdi)",
    "    movq %r15, 40(%rdi)",
    "    movq %rsp, 48(%rdi)",
    "    testq %rdx, %rdx",
    "    jz 1f",
    "    movb $0, (%rdx)",
    "1:",
    // P7-x16：先换核栈顶再载入 next——CPL3 来源的中断 / syscall 桩按本核 TSS.rsp0
    // 落到 next 自己的内核栈（aarch64 SP_EL1 随任务走的对位面）。TSS 由本核逻辑
    // 号索引：AP 永不写 BSP 的 TSS。rax/rcx/rdx 是 caller-saved，本函数合同内可破坏。
    "    movq 56(%rsi), %rax",
    "    xorl %ecx, %ecx",
    "    str %cx",
    "    andq $0xfff8, %rcx",
    "    subq $0x30, %rcx",
    "    shrq $4, %rcx",
    "    imulq $104, %rcx, %rcx",
    "    movq %rax, {percpu_tss}+4(%rcx)",
    "    movq 0(%rsi), %rbx",
    "    movq 8(%rsi), %rbp",
    "    movq 16(%rsi), %r12",
    "    movq 24(%rsi), %r13",
    "    movq 32(%rsi), %r14",
    "    movq 40(%rsi), %r15",
    "    movq 48(%rsi), %rsp",
    "    ret",
    ".size x86_context_switch_release, . - x86_context_switch_release",
    // 内核任务 trampoline：rbx=entry、r12=arg → SysV 首参后跳 entry。
    ".globl x86_task_trampoline",
    ".type x86_task_trampoline, @function",
    "x86_task_trampoline:",
    "    movq %r12, %rdi",
    "    sti",
    "    jmp *%rbx",
    ".size x86_task_trampoline, . - x86_task_trampoline",
    // ↑ `sti`（切片 10）：新内核任务起步即解蔽——首次 switch 经 `ret` 进此蹦床
    // （非 iretq），继承切换时刻的 IF=0（yield/tick/IRQ 路径都先屏蔽）。不解蔽 →
    // 内核任务永跑在屏蔽态：片不到期、超时不触发、AP 上收不到 tick（实抓：
    // oneshot 探针内核任务自旋 15 s 零 tick，LAPIC 已倒数到 0 但中断不投递）。
    // 与 aarch64 `task_entry_trampoline` 的 `msr daifclr,#2` 同构；switch 本身仍在
    // IF=0 完成，解蔽在 switch 之后的蹦床里。
    // 用户任务 trampoline：参向量落 SysV 寄存器、callee-saved 清零（K2 入口洁净），iretq 进 CPL3。
    ".globl x86_user_trampoline",
    ".type x86_user_trampoline, @function",
    "x86_user_trampoline:",
    "    movq %rbx, %rdi",
    "    movq %r12, %rsi",
    "    movq %rbp, %rdx",
    "    movq %r13, %rcx",
    "    movq %r14, %r8",
    "    movq %r15, %r9",
    "    xorl %eax, %eax",
    "    xorl %ebx, %ebx",
    "    xorl %ebp, %ebp",
    "    xorl %r12d, %r12d",
    "    xorl %r13d, %r13d",
    "    xorl %r14d, %r14d",
    "    xorl %r15d, %r15d",
    "    iretq",
    ".size x86_user_trampoline, . - x86_user_trampoline",
    percpu_tss = sym PER_CPU_TSS,
    options(att_syntax)
);
extern "C" {
    fn x86_context_switch_release(cur: *mut TaskContext, next: *const TaskContext, on_cpu: *const AtomicBool);
    fn x86_task_trampoline() -> !;
    fn x86_user_trampoline() -> !;
}

// ---------- P7-x4：SYSCALL/SYSRET 入口 + TSS 栈槽（ADR #41 五原语之 5/5）----------
// syscall 主体栈（16 对齐——movabsq 载入后 RSP≡0，4 push 32B 保持，call 边界
// SysV 对齐成立）+ IST1 专用栈（#DF/#SS 换栈目标，4KiB——dump 定长输出够用）。
global_asm!(
    ".section .bss",
    ".balign 16",
    ".globl sys_kstack",
    "sys_kstack:",
    "    .space 16384",
    ".globl sys_kstack_top",
    "sys_kstack_top:",
    ".balign 16",
    ".balign 8",
    // P7-x16：syscall 主体栈（每次入口的 user_rsp 也随本任务桩帧保存）。
    // sysret_main_rsp 仅供 boot 的 enter_user 一次性返回；阻塞用户任务不读全局槽。
    ".globl sysret_main_rsp",
    "sysret_main_rsp:",
    "    .quad 0",
    ".globl sysret_if_mask",
    "sysret_if_mask:",
    "    .quad 0",
    options(att_syntax)
);

// syscall 入口（LSTAR 目标）。FMASK 已清 IF ⇒ 首指令前无中断窗；syscall 不换
// 栈——rsp 仍是用户栈。`user_rsp` 与一个对齐填充字随 nr/arg/rcx/r11
// 一起压到当前任务的 TSS.rsp0 栈；任务阻塞并切走时，整枚帧随任务上下文保留。
// 桩帧（内存升序，[rsp] 起）：[nr][arg][rcx][r11][pad][user_rsp]。
// dispatch 是普通 SysV 调用：callee-saved 过 call 存活，用户 rbx 计数器往返
// 不丢；caller-saved 由桩帧 + dispatch 自身 prologue 自管（本桩刻意不碰）。
// SysV AMD64 returns Dispatch in RAX (value) and RDX (resume kernel).
// Keep the control bit separate: even a user result of -1 must go to SYSRET.
global_asm!(
    ".section .text, \"ax\"",
    ".globl syscall_entry",
    ".type syscall_entry, @function",
    "syscall_entry:",
    // FMASK 已清 IF；此时不会有另一枚 syscall 覆盖这枚入口寄存器。
    // r9 暂存 user rsp；真实 r11（SYSRET 恢复用）压入本任务帧槽。换栈的 TSS
    // 索引只能用 r11 本身（r9/r10 都承载 ABI 数据），r11 的真实值此时已在栈下。
    "    movq %rsp, %r9",
    "    movq %r11, %r8",                    // 临时：真实 r11（r8 随后由 stdio 分支入帧，非 stdio 路径 caller-saved）
    "    xorl %r11d, %r11d",
    "    str %r11w",
    "    andq $0xfff8, %r11",
    "    subq $0x30, %r11",
    "    shrq $4, %r11",
    "    imulq $104, %r11, %r11",
    "    movq {percpu_tss}+4(%r11), %rsp",
    "    pushq %r9",                         // 6 字帧（内存升序）：[user_rsp][pad][r11][rcx][nr][arg]
    "    pushq $0",
    "    pushq %r8",
    "    pushq %rcx",
    "    pushq %rdi",
    "    pushq %rax",
    "    movq 24(%rsp), %r11",               // 恢复真实 r11
    "    cld",
    // bsh-exec: the user callee-saved registers are still pristine here; the
    // window-swap reply path restores them from these slots because it
    // bypasses every Rust epilogue.
    "    .if {bshexec}",
    "    movq %rbx, SAVED_RBX(%rip)",
    "    movq %rbp, SAVED_RBP(%rip)",
    "    movq %r12, SAVED_R12(%rip)",
    "    movq %r13, SAVED_R13(%rip)",
    "    movq %r14, SAVED_R14(%rip)",
    "    movq %r15, SAVED_R15(%rip)",
    "    .endif",
    // Capture the four trailing channel arguments before rearranging SysV
    // registers. Four pushes preserve stack alignment, unlike a fifth argument.
    "    .if {stdio}",
    "    pushq %r8", "    pushq %r10", "    pushq %rdx", "    pushq %rsi",
    "    movq %rcx, %rdx",
    "    movq %rsp, %rcx",
    "    .else",
    "    movq %rcx, %rdx",
    "    .endif",
    "    movq %rax, %rdi",              // nr → 首参
    "    movq 8+32*{stdio}(%rsp), %rsi",
    // Only the foreground execution ABI switches between user contexts.
    "    .if {mini}",
    "    pushq %rbx", "    pushq %rbp", "    pushq %r12", "    pushq %r13", "    pushq %r14", "    pushq %r15",
    "    movq %rsp, %rdx",
    "    .endif",
    "    call x86_syscall_dispatch",
    "    movq %rdx, %r10",
    "    .if {stdio}",
    "    addq $32, %rsp",
    "    xor %edi, %edi", "    xor %esi, %esi", "    xor %edx, %edx",
    "    xor %r8d, %r8d", "    xor %r9d, %r9d",
    "    .endif",
    "    .if {mini}",
    "    popq %r15", "    popq %r14", "    popq %r13", "    popq %r12", "    popq %rbp", "    popq %rbx",
    "    xor %edi, %edi", "    xor %esi, %esi", "    xor %edx, %edx",
    "    xor %r8d, %r8d", "    xor %r9d, %r9d",
    "    .endif",
    "    addq $16, %rsp",             // 弹 nr/arg
    "    popq %rcx",
    "    popq %r11",
    "    addq $8, %rsp",              // 弹对齐 pad
    "    popq %r9",                   // 本任务自己的 user_rsp；两条返回路径均保留 rax
    "    testq %r10, %r10",
    "    jne sys_kern_return",
    "    movq %r9, %rsp",
    "    xor %r9d, %r9d",
    "    movq sysret_if_mask(%rip), %r10",
    "    orq %r10, %r11",              // PVH=IF1；EFI mask=0，保留其 IF0 自检语义
    "    sysretq",                    // rip←rcx、rflags←r11
    "sys_kern_return:",
    "    movq sysret_main_rsp(%rip), %rsp",
    "    popq %r15",
    "    popq %r14",
    "    popq %r13",
    "    popq %r12",
    "    popq %rbp",
    "    popq %rbx",
    "    popfq",                        // 恢复调用者 IF：PVH 开，EFI 验证盘关
    "    ret",
    ".size syscall_entry, . - syscall_entry",
    mini = const cfg!(feature = "mini-shell") as usize,
    stdio = const cfg!(feature = "bsh-stdio") as usize,
    bshexec = const cfg!(feature = "bsh-exec") as usize,
    percpu_tss = sym PER_CPU_TSS,
    options(att_syntax)
);

// 首跳 CPL3：rdi=用户 rip、rsi=用户 rsp、rdx=用户 RFLAGS。压 6 个 callee-saved——用户面/桩都
// 不保它们，没有这层，用户寄存器状态会砸 x86_main 调用帧（内核续行的恢复
// 对称面），另保存调用者 RFLAGS。IRET 五槽：PVH 开 IF，EFI 自检保持 IF=0。
global_asm!(
    ".section .text, \"ax\"",
    ".globl enter_user",
    ".type enter_user, @function",
    "enter_user:",
    "    pushfq",
    "    pushq %rbx",
    "    pushq %rbp",
    "    pushq %r12",
    "    pushq %r13",
    "    pushq %r14",
    "    pushq %r15",
    "    movq %rsp, sysret_main_rsp(%rip)",
    "    pushq $0x23",                  // ss 用户数据
    "    pushq %rsi",                   // rsp
    "    pushq %rdx",                   // rflags：调用方选择 IF，仅内核可调用
    "    pushq $0x1B",                  // cs 用户代码 RPL3
    "    pushq %rdi",                   // rip
    // Only the explicit fourth kernel argument survives as the bootstrap
    // handle. All default entry points pass zero (including PVH and mini).
    "    movl %ecx, %edi",
    "    xor %eax, %eax",
    "    xor %ebx, %ebx",
    "    xor %ecx, %ecx",
    "    xor %edx, %edx",
    "    xor %esi, %esi",
    "    xor %ebp, %ebp",
    "    xor %r8d, %r8d",
    "    xor %r9d, %r9d",
    "    xor %r10d, %r10d",
    "    xor %r11d, %r11d",
    "    xor %r12d, %r12d",
    "    xor %r13d, %r13d",
    "    xor %r14d, %r14d",
    "    xor %r15d, %r15d",
    "    iretq",
    ".size enter_user, . - enter_user",
    options(att_syntax)
);

// build.rs 单独编译 CPL3 探针，链接器用 [user_prog_start, user_prog_end)
// 钉住完整字节。两路皆在入口检查寄存器、做 128 轮 3i+7 往返；PVH 用 DONE，EFI 用带标记的退出桩
// 归位；只有 PVH 在 0x200000 执行且全程不用栈。EFI 从 rootfs ELF 入口
// 执行，先检查首栈，再用该栈调用 Rust 校验函数并进入诊断控制台。

unsafe extern "C" {
    /// # Safety
    /// 切走当前执行流（换栈 + 换 callee-saved）：cur 须指向当前任务的
    /// TaskContext（现场将存入）；next 须指向已 ctx_init 或此前保存过的
    /// TaskContext，且其背后栈内存有效。
    fn context_switch(cur: *mut TaskContext, next: *const TaskContext);
    /// 永不返回（ud2 → #UD → dump + halt）——ctx_init 伪返回槽的唯一合法落点。
    fn ctx_bad_ret() -> !;
    // P7-x4：u8 桩只取地址
    static mut efi_user_pt: [u64; 512];
    static sys_kstack_top: u8;   // syscall 主体栈顶（RSP0 共用基）
    static syscall_entry: u8;    // LSTAR 目标
    static mut sysret_if_mask: u64; // PVH=RFLAGS.IF，EFI=0
    static user_prog_start: u8;  // 用户自证程序 [start, end)
    static user_prog_end: u8;
    /// # Safety
    /// 首跳 CPL3（iretq 换特权级）：rip 须指向已拷贝就绪的用户代码、rsp 为
    /// 用户栈顶；返回不走正常路径——用户经退出或 PVH DONE 时从
    /// sys_kern_return 恢复到本函数调用点的下一条指令。
    fn enter_user(rip: usize, rsp: usize, rflags: u64, bootstrap: usize) -> u64;
}

/// 任务栈（.bss 静态，16 对齐——ret 仿真 call 入口的 ABI 前提）。16KiB =
/// boot 栈同尺寸。v1 无 guard 页：栈溢出 = 越界写 .bss 相邻区（P7-x2 对抗
/// 审查 refuted 留档「ist=0 加固项」已随 P7-x4 兑现——#DF/#SS 挂 IST1 专用
/// 栈，异常处理中栈再故障不再三重故障；guard 页仍不设：静态栈恒等映射内，
/// 动态栈/用户内存触发面 v2 再议）。
#[repr(C, align(16))]
struct TaskStack([u8; 16384]);

static mut STACK_A: TaskStack = TaskStack([0; 16384]);
static mut STACK_B: TaskStack = TaskStack([0; 16384]);
static mut MAIN_CTX: TaskContext = TaskContext::ZERO;
static mut CTX_A: TaskContext = TaskContext::ZERO;
static mut CTX_B: TaskContext = TaskContext::ZERO;

static CTX_TICKS_A: AtomicUsize = AtomicUsize::new(0);
static CTX_TICKS_B: AtomicUsize = AtomicUsize::new(0);
static CTX_FAULT: AtomicBool = AtomicBool::new(false);
const CTX_PINGS: usize = 128;

/// 新任务上下文 + 栈排布。栈顶 16B = [entry][ctx_bad_ret]：entry 槽 16 对齐
/// （top 对齐 − 16 仍对齐），context_switch 的 ret 弹 entry 后
/// rsp ≡ 8 (mod 16)——与真 call 入口同形（编译器按 SysV 入口假设生成
/// prologue）。entry 槽下方 = ctx_bad_ret（ud2 gadget）伪返回地址：entry
/// 按契约永不返回（循环/切走），意外 ret → #UD(6) dump rip=ctx_bad_ret
/// 符号直指（loud 兜底；为何不用 0 见 gadget 定义处的审查实录）。
fn ctx_init(ctx: *mut TaskContext, stack: *const TaskStack, entry: extern "C" fn()) {
    unsafe {
        let top = stack as usize + core::mem::size_of::<TaskStack>();
        let sp = (top - 16) as *mut u64; // entry 槽（16 对齐）
        sp.write_volatile(entry as usize as u64);
        sp.add(1).write_volatile(ctx_bad_ret as *const () as usize as u64); // 伪返回地址
        (*ctx) = TaskContext::ZERO;
        (*ctx).rsp = sp as u64;
    }
}

/// 任务 A：第 k 轮断言 B == k−1（严格乒乓——计数值只能来自对方上一轮的
/// 真实切换推进，不是两个独立自增），置 A = k，切 B。N 轮毕切回 MAIN。
extern "C" fn ctx_task_a() {
    for k in 1..=CTX_PINGS {
        if CTX_TICKS_B.load(Ordering::Relaxed) != k - 1 {
            CTX_FAULT.store(true, Ordering::Relaxed);
        }
        CTX_TICKS_A.store(k, Ordering::Relaxed);
        unsafe {
            context_switch(core::ptr::addr_of_mut!(CTX_A), core::ptr::addr_of!(CTX_B));
        }
    }
    unsafe {
        // 收官切回 main——本任务自此悬停在该 context_switch 内（现场已存
        // CTX_A，无人再切回）。
        context_switch(core::ptr::addr_of_mut!(CTX_A), core::ptr::addr_of!(MAIN_CTX));
    }
}

/// 任务 B：第 k 轮断言 A == k 后置 B = k 切回 A。N 轮全由 A 的循环驱动；
/// 末次切走后永不再被切回——尾部 park 兜底防裸 ret（不可达路径）。
extern "C" fn ctx_task_b() {
    for k in 1..=CTX_PINGS {
        if CTX_TICKS_A.load(Ordering::Relaxed) != k {
            CTX_FAULT.store(true, Ordering::Relaxed);
        }
        CTX_TICKS_B.store(k, Ordering::Relaxed);
        unsafe {
            context_switch(core::ptr::addr_of_mut!(CTX_B), core::ptr::addr_of!(CTX_A));
        }
    }
    park();
}

// ---------- P7-x4：MSR + TSS + syscall 语义面（ADR #41 五原语之 5/5）----------

const MSR_EFER: u32 = 0xC000_0080;
const MSR_STAR: u32 = 0xC000_0081;
const MSR_LSTAR: u32 = 0xC000_0082;
const MSR_FMASK: u32 = 0xC000_0083;
/// syscall 进入即清的 rflags 位：TF|IF|DF|IOPL|NT|AC（0x47700——**非 0x44700**，
/// 少掩 IOPL = 用户态可带 IOPL=3 做 IO）。IF 在内 = 主体天然不可中断（免锁
/// 根基的 x86 版，对齐 ARM64 侧「SVC 入口硬件置 DAIF」）。SDM 序：R11 ←
/// RFLAGS 发生在掩位**之前** ⇒ r11 存掩前值（IF=1），sysret 自 r11 恢复——
/// 「用户态可被 timer 打断」成立的关键。
const SYSRET_FMASK: u64 = 0x47700;

unsafe fn rdmsr(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") lo,
            out("edx") hi,
            options(att_syntax, nomem, nostack, preserves_flags)
        );
    }
    (lo as u64) | ((hi as u64) << 32)
}

unsafe fn wrmsr(msr: u32, val: u64) {
    unsafe {
        asm!(
            "wrmsr",
            in("ecx") msr,
            in("eax") (val & 0xFFFF_FFFF) as u32,
            in("edx") ((val >> 32) & 0xFFFF_FFFF) as u32,
            options(att_syntax, nomem, nostack, preserves_flags)
        );
    }
}

/// TSS（x86_64 = 104B，io_bitmap_offset@102）。rsp0 =
/// CPL3→内核的换栈目标（timer 中断/异常走它，与 syscall 主体栈同基不叠层：
/// syscall 主体 IF=0 无嵌套，中断只从用户态 IF=1 进）；ist[0] = IST1 专用栈
/// （#DF/#SS 门）。
#[repr(C, packed)]
struct Tss {
    reserved0: u32,
    rsp0: u64,
    rsp1: u64,
    rsp2: u64,
    reserved1: u64,
    ist: [u64; 7],
    reserved2: [u16; 5],
    io_bitmap_offset: u16, // 104 = 描述符界限之外，无 I/O 权限位图
}
const TSS_SELECTOR: u16 = 6 * 8;
/// GDT 界限：6 段 + 32 个逻辑核各一对 TSS 描述符 = 70 项。
const GDT_LIMIT: u16 = (6 + 2 * sched_hal::smp::MAX_CPUS) as u16 * 8 - 1;
const fn cpu_tss_selector(cpu: usize) -> u16 {
    (TSS_SELECTOR as usize + 16 * cpu) as u16
}
const _: () = {
    assert!(core::mem::size_of::<Tss>() == 104);
    assert!(core::mem::offset_of!(Tss, rsp0) == 4);
    assert!(core::mem::offset_of!(Tss, ist) == 36);
    assert!(core::mem::offset_of!(Tss, io_bitmap_offset) == 102);
    assert!(cpu_tss_selector(0) == 0x30 && cpu_tss_selector(31) == 0x220);
    assert!((cpu_tss_selector(31) & 0xfff8) + 16 <= GDT_LIMIT + 1);
};
const _: () = assert!(GDT_LIMIT == 70 * 8 - 1);

/// One TSS and one system-descriptor pair per logical CPU. Every AP loads its
/// own TR before it can take any interrupt, and switch/syscall code addresses
/// `rsp0` through this table so it never writes the BSP's TSS from another core.
pub(crate) static mut PER_CPU_TSS: [Tss; sched_hal::smp::MAX_CPUS] =
    [const { Tss {
        reserved0: 0, rsp0: 0, rsp1: 0, rsp2: 0, reserved1: 0,
        ist: [0; 7], reserved2: [0; 5], io_bitmap_offset: 104,
    } }; sched_hal::smp::MAX_CPUS];
static PER_CPU_TSS_GATES: [AtomicBool; sched_hal::smp::MAX_CPUS] =
    [const { AtomicBool::new(false) }; sched_hal::smp::MAX_CPUS];
#[repr(align(4096))]
struct IstStack(#[allow(dead_code)] [u8; 4096]);
static mut PER_CPU_IST: [IstStack; sched_hal::smp::MAX_CPUS] =
    [const { IstStack([0; 4096]) }; sched_hal::smp::MAX_CPUS];

/// Publish the per-CPU TSS descriptor and load TR for `cpu`. The BSP's
/// descriptor stays at 0x30/0x38 for compatibility; APs get one 16-byte
/// system-descriptor pair each at 0x40 + cpu*16. Call with IF=0 and before
/// this CPU takes any interrupt that can switch stacks.
pub(crate) unsafe fn load_cpu_tss(cpu: usize, bootstrap_top: usize) {
    let tss = core::ptr::addr_of_mut!(PER_CPU_TSS[cpu]) as usize;
    let ist = core::ptr::addr_of!(PER_CPU_IST[cpu]) as usize + 4096;
    core::ptr::addr_of_mut!(PER_CPU_TSS[cpu].ist[0]).write_unaligned(ist as u64);
    // rsp0 is later published by context_switch_release for the running task.
    // The caller supplies the bootstrap kernel stack top: the BSP passes the
    // syscall stack top, an AP passes its own private park stack top, so an
    // interrupt before the first switch never lands on a foreign frame.
    core::ptr::addr_of_mut!(PER_CPU_TSS[cpu].rsp0).write_unaligned(bootstrap_top as u64);
    let index = (cpu_tss_selector(cpu) & 0xfff8) as usize / 8;
    let g = core::ptr::addr_of!(gdt64) as *mut u64;
    let base = tss as u64;
    g.add(index).write_volatile(
        0x67 | ((base & 0xFF_FFFF) << 16) | (0x89u64 << 40) | (((base >> 24) & 0xFF) << 56),
    );
    g.add(index + 1).write_volatile(base >> 32);
    // Reload the full GDT on this CPU so the new descriptor pair is visible
    // to the local TR load. APs boot on the temporary 4-entry GDT in start.S
    // and must switch to the kernel GDT before taking any kernel interrupt.
    let gdtr = Idtr { limit: GDT_LIMIT, base: g as u64 };
    asm!(
        "lgdt (%rax)",
        in("rax") (&gdtr as *const Idtr),
        options(att_syntax, nostack, preserves_flags)
    );
    let selector = cpu_tss_selector(cpu);
    asm!("ltr %ax", in("ax") selector, options(att_syntax, nostack, preserves_flags));
    PER_CPU_TSS_GATES[cpu].store(true, Ordering::Release);
}

/// GDT 扩段重载（limit 23→GDT_LIMIT）+ BSP TSS 描述符填装（0x30/0x38）+ ltr。**必须先于 idt_init**：
/// ist=1 门在 lidt 起就可能真读 TSS，TR 未载 → #TS → 三重故障静默退场。
/// 描述符打包在 Rust 侧（勿用 GAS 符号算术）：0x67 = limit 104−1；0x89 =
/// P|DPL0|S=0|type9（64 位 available TSS）；高 quad = base>>32（恒等映射
/// < 4GiB ⇒ 恒 0）。
fn gdt_tss_init() {
    unsafe {
        // The BSP uses slot 0 of the same per-CPU table the switch/syscall asm
        // indexes by TR selector; the legacy single TSS is no longer consumed.
        load_cpu_tss(0, core::ptr::addr_of!(sys_kstack_top) as usize);
    }
}

// syscall 语义面 consts/statics
const SYS_PING: u64 = 1;
const SYS_DONE: u64 = 2;
const SYS_PROBE_CONSOLE_PRESENT: u64 = 3;
const SYS_PROBE_CONSOLE_READ: u64 = 4;
const SYS_PROBE_CONSOLE_WRITE: u64 = 5;
/// P7-x16：调度用户任务的 roundtrip 号——与 SYS_PING 同算式但不计入 SYS_COUNT（SYS 自证
/// 要求 PING 计数恰 128，调度用户任务不得污染）。
const SYS_SCHED_PROBE: u64 = 60;
const SYS_SCHED_TIMEOUT: u64 = 66;
const SYS_SCHED_KEYED: u64 = 67;
const SYS_SCHED_GATE: u64 = 68;
/// x86 shared SMP 切片 3：AP 用户态探针号。每轮由内核记录**处理该轮的 CPU**
/// （`cpu_id()`）与累计轮次；BSP 处理任何一轮都是路由失败。回复 3*i+7 与
/// PING 同算式但不计入 SYS_COUNT（SYS 自证要求 PING 计数恰 128）。
const SYS_AP_USER_PROBE: u64 = 69;
pub(crate) static AP_USER_ROUNDS: AtomicUsize = AtomicUsize::new(0);
pub(crate) static AP_USER_BSP_ROUNDS: AtomicUsize = AtomicUsize::new(0);
pub(crate) static AP_USER_EXIT: AtomicUsize = AtomicUsize::new(0);
/// 切片 4：按任务 tag 记「服务过该任务的 CPU」位图（tag 1..=31 → 下标 0..30）。
pub(crate) static AP_ROUTE_CPU_SEEN: [core::sync::atomic::AtomicU32; 93] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 93];
pub(crate) static AP_ROUTE_EXITED: AtomicUsize = AtomicUsize::new(0);
pub(crate) static AP_ROUTE_BSP_ROUNDS: AtomicUsize = AtomicUsize::new(0);
/// 切片 6：同一 AP 上并发用户任务的抢占压测——退出计数与按 tag 的 CPU 位图。
pub(crate) static AP_PREEMPT_EXITED: AtomicUsize = AtomicUsize::new(0);
/// Launch-boost probe: 0 = 未采样，1 = 首个 syscall 边界处于 boost 窗口，2 = 无 boost（对照臂）。
pub(crate) static LAUNCH_BOOST_SEEN: AtomicUsize = AtomicUsize::new(0);
/// 入队后立刻读的同一窗口（0 = 未采样，1 = 窗口内，2 = 无 boost）——与 SEEN 对照区分登记与观测延迟。
pub(crate) static LAUNCH_BOOST_AT_ENQUEUE: AtomicUsize = AtomicUsize::new(0);
pub(crate) static AP_PREEMPT_CPU_SEEN: [core::sync::atomic::AtomicU32; 4] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 4];
extern "C" {
    static ap_user_probe_start: u8;
    pub(crate) static ap_route_probe_start: u8;
    pub(crate) static ap_launch_probe_start: u8;
    pub(crate) static ap_preempt_probe_start: u8;
    pub(crate) static ap_unmap_probe_start: u8;
}
const SYS_PROBE_NO_BYTE: u64 = 256;
const SYS_CALLS: u64 = 128;
#[repr(C)]
struct Dispatch {
    value: u64,
    resume: u64,
}

impl Dispatch {
    fn reply(value: u64) -> Self { Self { value, resume: 0 } }
    fn finish(value: u64) -> Self { Self { value, resume: 1 } }
}
const USER_CODE_VA: usize = 0x20_0000;
/// 两路测试窗 [2 MiB, 4 MiB) 的排他端点，本身不是用户映射。仅 PVH 沿用
/// 2 MiB 叶和此初始 RSP：全程不访栈，syscall 桩保存 RSP 后立即换内核栈。
/// EFI 开放代码、栈及仅在 TLS 探针中使用的第三个 4 KiB 页，初始 RSP 落在末页内，供首栈、CALL 和控制台用。
const USER_STACK_TOP: usize = 0x40_0000;

static SYS_COUNT: AtomicUsize = AtomicUsize::new(0);
static SYS_USER_OK: AtomicBool = AtomicBool::new(false);
static EFI_CONSOLE_PROBE: AtomicBool = AtomicBool::new(false);
static EFI_KEYBOARD_PROBE: AtomicBool = AtomicBool::new(false);

/// x86 验证 ABI：IF=0，位于内核栈；串口仅供固定 EFI 探针，
/// 不接受用户指针、不阻塞、不执行命令。
#[no_mangle]
extern "C" fn x86_syscall_dispatch(nr: u64, arg: u64, #[cfg(feature = "mini-shell")] frame: *mut u64,
    #[cfg(feature = "bsh-start")] rip: u64,
    #[cfg(feature = "bsh-stdio")] tail: *const [usize; 4]) -> Dispatch {
    // S-4 §3.2：TLB 击落回执的包络外等待点放在本函数返回前（dispatch 的全部
    // 内核锁已放），sysret 路径回用户态前不会带着待等闩。
    struct ExitChecks;
    impl Drop for ExitChecks {
        fn drop(&mut self) {
            berry_hal_x86_64::tlbshoot::exit_checks();
        }
    }
    let _exit_checks = ExitChecks;
    // P7-x16：调度用户任务的退出（nr=2 = 本 bin 的 DONE 号）：不走 enter_user 的
    // 续行路径，而是 exit_current_with 切回 IDLE——用户任务的内核栈（TSS.rsp0 =
    // 其 kstack_top）上的桩帧随任务退役。此刻在任务自己的核栈上（syscall 桩已按
    // TSS.rsp0 换栈）。
    if SCHED_USER_ACTIVE.load(Ordering::Acquire) != 0 {
        match nr {
            // C/D first wait on a keyed A/B completion gate; both waiters are spawned
            // before A/B, so the wake cannot race ahead of their SLEEPQ insertion.
            SYS_SCHED_GATE => {
                if SCHED_USER_AB_EXITED.load(Ordering::Acquire) == 2 {
                    // 发现未先入等待队列的任务就报告夹具失序，绝不合成 Signaled 或匹配数。
                    SCHED_USER_FATAL.store(true, Ordering::Release);
                    return Dispatch::reply(berry_sched::WakeReason::Pending as u64);
                }
                let deadline = berry_hal_x86_64::timer::cntvct().saturating_add(arg);
                let reason = berry_sched::block_current(USER_AB_WAKE_OBJ, USER_AB_WAKE_SIG, deadline);
                match reason {
                    berry_sched::WakeReason::Signaled => {
                        SCHED_USER_GATE_SIGNAL_MATCHES.fetch_add(1, Ordering::AcqRel);
                    }
                    berry_sched::WakeReason::Timeout => {
                        SCHED_USER_GATE_TIMEOUT.store(true, Ordering::Release);
                        SCHED_USER_FATAL.store(true, Ordering::Release);
                    }
                    berry_sched::WakeReason::Pending => {
                        SCHED_USER_FATAL.store(true, Ordering::Release);
                    }
                }
                return Dispatch::reply(reason as u64);
            }
            // P7-x22：C keyed sleep → yielder `wake_matching` → Signaled。
            SYS_SCHED_KEYED => {
                SCHED_USER_SIGNAL_ARMED.store(true, Ordering::Release);
                let deadline = berry_hal_x86_64::timer::cntvct().saturating_add(arg);
                let reason = berry_sched::block_current(USER_WAKE_OBJ, USER_WAKE_SIG, deadline);
                if reason == berry_sched::WakeReason::Signaled {
                    SCHED_USER_SIGNAL_SEEN.store(true, Ordering::Release);
                } else {
                    SCHED_USER_FATAL.store(true, Ordering::Release);
                }
                return Dispatch::reply(reason as u64);
            }
            // Independent pure timeout: obj=0 is never matchable by wake_matching;
            // only expire_timeouts can return Timeout here.
            SYS_SCHED_TIMEOUT => {
                let deadline = berry_hal_x86_64::timer::cntvct().saturating_add(arg);
                let reason = berry_sched::block_current(0, 0, deadline);
                if reason == berry_sched::WakeReason::Timeout {
                    SCHED_USER_TIMEOUT_SEEN.store(true, Ordering::Release);
                } else {
                    SCHED_USER_FATAL.store(true, Ordering::Release);
                }
                return Dispatch::reply(reason as u64);
            }
            // P7-x21/P7-x30：D 的 AOD/UTILITY keyed sleep。pressure 在真实入队点
            // 设置，wake reason 仍由 yielder 的 keyed Signaled 给出，不靠 timeout。
            65 => {
                let cur = berry_sched::current_task_ptr();
                let utility = !cur.is_null()
                    && unsafe { (*cur).intent_effective == berry_sched::INTENT_UTILITY };
                SCHED_USER_UTILITY_SEEN.store(utility, Ordering::Release);
                if !utility {
                    SCHED_USER_FATAL.store(true, Ordering::Release);
                }
                let mut p = berry_sched::runtime_pressure();
                p.power_mode = 2; // POWER_MODE_AOD（tierface 常量值）
                berry_sched::set_runtime_pressure(&p);
                SCHED_USER_COALESCE_SEEN.store(berry_sched::timer_coalesce_enabled(), Ordering::Release);
                SCHED_USER_D_SIGNAL_ARMED.store(true, Ordering::Release);
                let deadline = berry_hal_x86_64::timer::cntvct().saturating_add(arg);
                let reason = berry_sched::block_current(USER_D_WAKE_OBJ, USER_D_WAKE_SIG, deadline);
                if reason == berry_sched::WakeReason::Signaled {
                    SCHED_USER_D_SIGNAL_SEEN.store(true, Ordering::Release);
                } else {
                    SCHED_USER_FATAL.store(true, Ordering::Release);
                }
                return Dispatch::reply(reason as u64);
            }
            // Retain the generic pure-sleep ABI for the scheduler surface; the x86
            // sample itself uses SYS_SCHED_TIMEOUT so its Timeout is independently checked.
            61 | 63 => {
                let deadline = berry_hal_x86_64::timer::cntvct().saturating_add(arg);
                let reason = berry_sched::block_current(0, 0, deadline);
                return Dispatch::reply(reason as u64);
            }
            // 读当前 tick（PIT 拍计数）。
            62 => return Dispatch::reply(berry_hal_x86_64::timer::cntvct()),
            2 => {
                match (berry_sched::current_task_name(), arg as usize) {
                    (Some(b"x86user"), 22) | (Some(b"x86user2"), 28) => {
                        let exited = if arg == 22 { &SCHED_USER_EXIT_A } else { &SCHED_USER_EXIT_B };
                        if exited.swap(true, Ordering::AcqRel) {
                            SCHED_USER_FATAL.store(true, Ordering::Release);
                        }
                        if SCHED_USER_AB_EXITED.fetch_add(1, Ordering::AcqRel) + 1 == 2 {
                            let matched = x86_wake_matching(USER_AB_WAKE_OBJ, USER_AB_WAKE_SIG);
                            SCHED_USER_GATE_WAKE_MATCHES.store(matched, Ordering::Release);
                            if matched != 2 {
                                SCHED_USER_FATAL.store(true, Ordering::Release);
                            }
                        }
                    }
                    (Some(b"x86user4"), d) => {
                        SCHED_USER_EXIT_D.store(d, Ordering::Release);
                        berry_sched::runtime_pressure_reset();
                        let restored = berry_sched::runtime_pressure() == berry_sched::RuntimePressure::nominal()
                            && berry_sched::intent_default() == berry_sched::INTENT_UNSPECIFIED;
                        SCHED_USER_CONFIG_RESTORED.store(restored, Ordering::Release);
                        if !restored {
                            SCHED_USER_FATAL.store(true, Ordering::Release);
                        }
                    }
                    (Some(b"x86user3"), c) => SCHED_USER_EXIT_C.store(c, Ordering::Release),
                    (Some(b"x86user-ap"), rounds) => {
                        // AP 用户态探针退出：轮次与累计对账，经 exit_current_with
                        // 切回**本 AP** 的 park 态（current==null），不走 BSP 的
                        // sys_kern_return 全局返回槽。
                        AP_USER_EXIT.store(rounds, Ordering::Release);
                    }
                    (Some(b"x86user-ap-route"), rounds) if rounds == 16 => {
                        AP_ROUTE_EXITED.fetch_add(1, Ordering::AcqRel);
                    }
                    (Some(b"x86user-ap-preempt"), rounds) if rounds == 8 => {
                        AP_PREEMPT_EXITED.fetch_add(1, Ordering::AcqRel);
                    }
                    _ => SCHED_USER_FATAL.store(true, Ordering::Release),
                }
                SCHED_USER_ACTIVE.fetch_sub(1, Ordering::AcqRel);
                berry_sched::exit_current_with(arg as i32);
            }
            _ => {}
        }
    }
    #[cfg(feature = "bsh-start")]
    if bsh_start::active() {
        // Window-swap spawn: the parent blocks in its stub while one pinned
        // child ELF runs in a second isolated user window.
        #[cfg(feature = "bsh-exec")]
        if let Some(reply) = unsafe { bsh_start::spawn(nr, arg as usize, rip, tail.read()[0]) } {
            return Dispatch::reply(reply as i64 as u64);
        }
        #[cfg(feature = "bsh-stdio")]
        // SAFETY: syscall_entry created this exact array on the kernel stack.
        if let Some(reply) = unsafe { bsh_start::channel(nr, arg, rip, tail.read()) } {
            return Dispatch::reply(reply as i64 as u64);
        }
        return bsh_start::dispatch(nr, arg, rip);
    }
    #[cfg(not(feature = "mini-shell"))]
    let mut arg = arg;
    #[cfg(not(feature = "mini-shell"))]
    if EFI_CONSOLE_PROBE.load(Ordering::Relaxed) {
        // The fixed EFI image is the sole user context. No address is read,
        // no diagnostic number is obtained by truncating an untrusted word.
        if nr == u64::from(x86_wire::PROCESS_EXIT) {
            return Dispatch::finish(arg as i32 as i64 as u64);
        }
        if nr == u64::from(x86_wire::HANDLE_CLOSE) {
            return Dispatch::reply(CONSOLE.close(arg));
        }
        // Validate before either PS/2 or serial input and before any output.
        match nr {
            SYS_PROBE_CONSOLE_PRESENT if arg == 1 => return Dispatch::reply(CONSOLE.claim()),
            SYS_PROBE_CONSOLE_PRESENT if arg != 0 => return Dispatch::reply((-95i64) as u64),
            SYS_PROBE_CONSOLE_READ => {
                if let Err(e) = CONSOLE.read(arg) { return Dispatch::reply(e); }
            }
            SYS_PROBE_CONSOLE_WRITE => match CONSOLE.write(arg) {
                Ok(byte) => arg = byte,
                Err(e) => return Dispatch::reply(e),
            },
            _ => (),
        }
        if nr == SYS_DONE {
            return Dispatch::reply((-95i64) as u64);
        }
    }
    #[cfg(feature = "mini-shell")]
    if EFI_CONSOLE_PROBE.load(Ordering::Relaxed) {
        match nr {
            SYS_DONE if mini_exec::child() => {
                let status = unsafe { mini_exec::finish(arg, frame) };
                return Dispatch::reply(mini_data::finish(status));
            }
            SYS_PROBE_CONSOLE_WRITE if mini_exec::child() && mini_data::capture(arg) => return Dispatch::reply(0),
            9..=11 if !mini_exec::child() => return Dispatch::reply(mini_data::syscall(nr, arg)),
            7 => return Dispatch::reply(mini_exec::append(arg)),
            8 if !mini_exec::child() => {
                let status = unsafe { mini_exec::run(arg, frame) };
                return Dispatch::reply(if status == 0 { 0 } else { mini_data::finish(status) });
            }
            _ => (),
        }
    }
    Dispatch::reply(match nr {
        SYS_AP_USER_PROBE => {
            let cpu = berry_hal_x86_64::smp::cpu_id();
            let tag = berry_sched::current_tag();
            if tag == 0 {
                if cpu == 0 {
                    AP_USER_BSP_ROUNDS.fetch_add(1, Ordering::Relaxed);
                } else {
                    AP_USER_ROUNDS.fetch_add(1, Ordering::Relaxed);
                }
            } else if berry_sched::current_task_name() == Some(b"x86user-ap-route") {
                if cpu == 0 {
                    AP_ROUTE_BSP_ROUNDS.fetch_add(1, Ordering::Relaxed);
                }
                if let Some(slot) = AP_ROUTE_CPU_SEEN.get(tag.wrapping_sub(1)) {
                    slot.fetch_or(1 << cpu, Ordering::Relaxed);
                }
            }
            if berry_sched::current_task_name() == Some(b"x86user-ap-preempt") {
                if let Some(slot) = AP_PREEMPT_CPU_SEEN.get(tag.wrapping_sub(1)) {
                    slot.fetch_or(1 << cpu, Ordering::Relaxed);
                }
            }
            // Launch-boost probe: the user thread's very first syscall boundary samples
            // whether the production enqueue path raised this CPU's demand floor before
            // the thread could run. 1 = inside window, 2 = no boost (control arm).
            if berry_sched::current_task_name() == Some(b"x86user-launch") {
                let active = berry_sched::wake_boost_active(cpu, berry_sched::now_ns());
                LAUNCH_BOOST_SEEN.store(if active { 1 } else { 2 }, Ordering::Release);
            }
            arg.wrapping_mul(3).wrapping_add(7)
        }
        SYS_PING => {
            SYS_COUNT.fetch_add(1, Ordering::Relaxed);
            arg.wrapping_mul(3).wrapping_add(7)
        }
        SYS_SCHED_PROBE => arg.wrapping_mul(3).wrapping_add(7),
        SYS_DONE => {
            #[cfg(feature = "mini-shell")]
            if EFI_CONSOLE_PROBE.load(Ordering::Relaxed) && arg == 0 {
                serial_puts(b"X86 EFI mini shell exited\n");
                park();
            }
            if arg == SYS_CALLS && SYS_COUNT.load(Ordering::Relaxed) == SYS_CALLS as usize {
                SYS_USER_OK.store(true, Ordering::Relaxed);
            }
            return Dispatch::finish(0);
        }
        #[cfg(feature = "mini-shell")]
        6 if EFI_CONSOLE_PROBE.load(Ordering::Relaxed) => mini_fs::byte(arg),
        SYS_PROBE_CONSOLE_PRESENT if EFI_CONSOLE_PROBE.load(Ordering::Relaxed) => 0,
        SYS_PROBE_CONSOLE_READ if EFI_CONSOLE_PROBE.load(Ordering::Relaxed)
            && EFI_KEYBOARD_PROBE.load(Ordering::Relaxed) => {
                efi_keyboard::poll().map_or(SYS_PROBE_NO_BYTE, u64::from)
            }
        SYS_PROBE_CONSOLE_READ if EFI_CONSOLE_PROBE.load(Ordering::Relaxed) => unsafe {
            let state = inb(0x3fd);
            if state & 0x1e != 0 { return Dispatch::reply((-5i64) as u64); }
            if state & 1 != 0 { inb(0x3f8) as u64 } else { SYS_PROBE_NO_BYTE }
        },
        SYS_PROBE_CONSOLE_WRITE if EFI_CONSOLE_PROBE.load(Ordering::Relaxed)
            && (arg == 10 || (32..=126).contains(&arg)
                || (cfg!(feature = "mini-shell") && matches!(arg, 8 | 12))) => unsafe {
            #[cfg(feature = "mini-shell")]
            if EFI_KEYBOARD_PROBE.load(Ordering::Relaxed) {
                efi_window::put(arg as u8);
                serial_putc(arg as u8);
                return Dispatch::reply(0);
            }
            if inb(0x3fd) & 0x20 == 0 { return Dispatch::reply(SYS_PROBE_NO_BYTE); }
            outb(0x3f8, arg as u8);
            efi_window::put(arg as u8);
            0
        },
        _ => (-95i64) as u64, // -ENOTSUP：未知号永不杀调用者（ABI §8.0 最小集版）
    })
}

/// 写两条启动路径共用的 SYSCALL/SYSRET MSR。
fn sysret_init(legacy_pvh: bool) {
    unsafe {
        // EFER：boot 只设过 LME——运行期增量置 SCE，不整写覆写。
        wrmsr(MSR_EFER, rdmsr(MSR_EFER) | 1);
        publish_syscall_msrs();
        core::ptr::addr_of_mut!(sysret_if_mask)
            .write_volatile(if legacy_pvh { berry_hal_x86_64::RFLAGS_IF_BIT } else { 0 });
        if !legacy_pvh { return; }
        // 用户页授权：U/S 位三级全开才可见——PML4[0]/PDPT[0]（中间级）+ PD[1]
        // （[2MiB,4MiB) 2MiB 叶：0x200083 → 0x200087）。RMW + volatile。
        let pml4_p: *mut u64 = core::ptr::addr_of_mut!(pml4).cast::<u64>();
        let pdpt_p: *mut u64 = core::ptr::addr_of_mut!(pdpt).cast::<u64>();
        let pd_p: *mut u64 = core::ptr::addr_of_mut!(pd).cast::<u64>();
        pml4_p.add(0).write_volatile(pml4_p.add(0).read_volatile() | 4);
        pdpt_p.add(0).write_volatile(pdpt_p.add(0).read_volatile() | 4);
        pd_p.add(1).write_volatile(pd_p.add(1).read_volatile() | 4);
        // 分页结构缓存可能持 supervisor-only 陈旧中间项——显式失效。
        // **勿标 nomem**（对抗审查实抓）：invlpg 与上面三个 RMW 零寄存器依赖，
        // nomem 授予编译器跨 RMW 上提许可 → 失效落空（SDM §4.10：直线取指会
        // 以旧 supervisor 项重填分页结构缓存，store 只改内存不刷缓存——CPL3
        // 取指 0x200000 即 #PF；TCG 不建模该缓存，冒烟恒绿真机才爆）。
        // aarch64 侧 mmu.rs 的 tlbi 同不标 nomem（页表写→失效同构面）。
        asm!(
            "invlpg (%rax)",
            in("rax") 0x200000usize,
            options(att_syntax, nostack, preserves_flags)
        );
    }
}

/// Publish the SYSCALL entry MSRs on the calling CPU. The BSP does this from
/// `sysret_init` (which also enables EFER.SCE); every AP does it from
/// `ap_entry` while leaving SCE off, so an accidental SYSCALL on an AP raises
/// #UD instead of jumping through a firmware or zero LSTAR.
pub(crate) fn publish_syscall_msrs() {
    // SAFETY: STAR/LSTAR/FMASK are per-CPU registers; writing the same values
    // the BSP uses is idempotent on any CPU.
    unsafe {
        // STAR：syscall 载 CS=0x08/SS=0x10（内核）；sysret 载 CS=0x1B/SS=0x23（用户）。
        wrmsr(MSR_STAR, (0x1Bu64 << 48) | (0x08u64 << 32));
        wrmsr(MSR_LSTAR, core::ptr::addr_of!(syscall_entry) as usize as u64);
        wrmsr(MSR_FMASK, SYSRET_FMASK);
    }
}

/// 在调用核上开 EFER.NXE（AP 入口用——SIPI 复位态 NXE=0，用户 RW PTE 的 NX 位变保留位）。
pub(crate) fn enable_nx() {
    // SAFETY: EFER 是 per-CPU MSR；只置 NXE 位。
    unsafe { wrmsr(MSR_EFER, rdmsr(MSR_EFER) | (1 << 11)) };
}

/// 在调用核上开 EFER.SCE（用户态 SYSCALL 可用）。BSP 由 `sysret_init` 自己开；
/// 每个 AP 在进入共享 park 前、所有用户态前置（TSS/rsp0/LAPIC 映射/击落）就位后调。
pub(crate) fn enable_sce() {
    // SAFETY: EFER 是 per-CPU MSR；只置 SCE 位，其余位保留。
    unsafe { wrmsr(MSR_EFER, rdmsr(MSR_EFER) | 1) };
}

/// S-4 收端本地全量失效（`tlbshoot::irq_ack` 经登记钩子调）：本内核没有任何
/// Global 页（`pagetab` 不产 PTE_G），所以把当前 CR3 原值写回即刷新本核全部
/// 非 global 项——等价 aarch64 `tlbi vmalle1` 的本地语义。用户 CR3 下 LAPIC 页
/// 已在各 L4 恒等映射（`pdpt[3]` 在隔离 L4 构造时继承），寄存器写不 fault。
pub(crate) fn x86_flush_local_all() {
    let cr3: u64;
    // SAFETY: 读 CR3 是特权非破坏读。
    unsafe { asm!("mov %cr3, {}", out(reg) cr3, options(att_syntax, nostack, preserves_flags)) };
    // SAFETY: 同值写回 = 全 TLB 失效（非 global 页）。
    unsafe { asm!("mov {}, %cr3", in(reg) cr3, options(att_syntax, nostack, preserves_flags)) };
}

/// 单页本地失效（unmap 路径的本地臂；远程核经 TLB shootdown）。
pub(crate) fn x86_invlpg(va: usize) {
    // SAFETY: invlpg 特权指令；任何 VA 合法。
    unsafe { asm!("invlpg ({})", in(reg) va, options(att_syntax, nostack, preserves_flags)) };
}

/// `k1-aspace` 下 selfcheck 期构造的用户 L4（最多 4 张）。`pvh_smp` 的
/// `map_lapic()` 晚于它们的构造，装好 LAPIC 页后经 [`x86_user_l4_lapic_fill`]
/// 回填各 L4 的 PDPT[3]，使用户 CR3 下 EOI/ICR 仍可达。
#[cfg(all(feature = "k1-aspace", feature = "pvh-smp"))]
static USER_L4S: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

#[cfg(all(feature = "k1-aspace", feature = "pvh-smp"))]
fn x86_user_l4_register(l4s: &[usize]) {
    for (slot, l4) in USER_L4S.iter().zip(l4s) {
        slot.store(*l4, Ordering::Release);
    }
}

/// `map_lapic()` 之后调用：把内核 PDPT[3]（LAPIC 页，supervisor-only）回填进每张
/// 已登记的用户 L4 的 PDPT[3]。新构造的隔离 L4 由 `aspace` 层直接继承。
#[cfg(all(feature = "k1-aspace", feature = "pvh-smp"))]
pub(crate) fn x86_user_l4_lapic_fill() {
    let entry = unsafe {
        core::ptr::addr_of!(pdpt).cast::<u64>().add(berry_x86::aspace::LAPIC_PDPT_INDEX).read()
    };
    for l4 in USER_L4S.iter() {
        let l4 = l4.load(Ordering::Acquire);
        if l4 == 0 {
            continue;
        }
        // SAFETY: l4 是本内核构造的 L4 表（恒等映射）；selfcheck 期单写者。
        unsafe {
            let pdpt_pa = ((l4 as *const u64).read() & berry_x86::pagetab::PTE_PA_MASK) as usize;
            (pdpt_pa as *mut u64).add(berry_x86::aspace::LAPIC_PDPT_INDEX).write(entry);
        }
    }
}

/// 构造一张隔离用户 L4：共享代码页（RX）+ 各自栈页（RW），其余大页 supervisor-only。
/// `extra_code` 是用户程序入口所在的额外页（同一 2 MiB 叶内）——AP 用户态探针的
/// 代码在 `.usrprog` 段后部，不一定与 `user_prog_start` 同页。boot 单写者、IRQ 屏蔽内调。
#[cfg(any(feature = "k1-aspace", feature = "pvh-smp"))]
pub(crate) fn x86_new_isolated_user_l4(
    code_pages: impl IntoIterator<Item = usize>,
    sp_va: usize,
    extra_rw: &[usize],
) -> usize {
    use berry_x86::aspace::{new_user_aspace_isolated, UserPage};
    use berry_x86::pagetab::TableSource;
    // SAFETY: boot 单线程；FRAME_ALLOC/FRAME_BITS 单写者（见声明处注）。
    let (fa, bits) = unsafe {
        (
            &mut *core::ptr::addr_of_mut!(FRAME_ALLOC),
            &mut *core::ptr::addr_of_mut!(FRAME_BITS),
        )
    };
    let src: &mut dyn TableSource = &mut (fa, bits);
    let sp = sp_va & !0xFFF;
    let mut pages: alloc::vec::Vec<UserPage> = alloc::vec::Vec::new();
    for code in code_pages {
        pages.push(UserPage { va: code, pa: code, prot: berry_x86::pagetab::PROT_USER_RX });
    }
    pages.push(UserPage { va: sp, pa: sp, prot: berry_x86::pagetab::PROT_USER_RW });
    for &va in extra_rw {
        let va = va & !0xFFF;
        if va != sp {
            pages.push(UserPage { va, pa: va, prot: berry_x86::pagetab::PROT_USER_RW });
        }
    }
    new_user_aspace_isolated(core::ptr::addr_of!(pml4) as usize, &pages, src)
        .expect("x86: isolated user L4")
}

/// 稳态 tickless 遥测任务（见 x86_main 尾）：静默 3 s（三段 1 s 超时阻塞）后数 1 s 的 IRQ0。
extern "C" fn bsp_tickless_task(_arg: usize) -> ! {
    #[cfg(feature = "pvh-smp")]
    {
        let f = berry_hal_x86_64::timer::cntfrq().max(1);
        for _ in 0..3 {
            let _ = berry_sched::block_current(0, 0, berry_hal_x86_64::timer::cntvct().wrapping_add(f));
        }
        let t0 = TIMER_TICKS.load(Ordering::Relaxed);
        let _ = berry_sched::block_current(0, 0, berry_hal_x86_64::timer::cntvct().wrapping_add(f));
        let n = TIMER_TICKS.load(Ordering::Relaxed).saturating_sub(t0);
        serial_puts(b"X86 BSP-TICKLESS ticks_per_s=");
        put_dec(n as u32);
        serial_puts(b" timebase=");
        #[cfg(feature = "x86-hpet")]
        serial_puts(if pvh_smp::hpet_active() { b"hpet" } else { b"pit/tsc" });
        #[cfg(not(feature = "x86-hpet"))]
        serial_puts(b"pit/tsc");
        serial_puts(b"\n");
    }
    berry_sched::exit_current()
}

#[no_mangle]
pub extern "C" fn x86_main() -> ! {
    serial_init();
    serial_puts(b"\nBerryOS boot (x86_64)\n");
    stack_watermark_init();

    // PVH 握手内容活证：hvm_start_info { magic u32 @0, version u32 @4 }
    let si = unsafe { core::ptr::addr_of!(pvh_start_info).read_volatile() } as usize;
    let magic = unsafe { core::ptr::read_volatile(si as *const u32) };
    let ver = unsafe { core::ptr::read_volatile((si + 4) as *const u32) };
    serial_puts(b"PVH start_info=0x");
    put_hex32(si as u32);
    serial_puts(b" magic=0x");
    put_hex32(magic);
    serial_puts(b" ver=");
    put_dec(ver);
    serial_puts(b"\n");
    if magic != HVM_START_MAGIC {
        serial_puts(b"X86 FAIL: hvm_start_info magic mismatch\n");
        park();
    }
    if ver != 1 {
        serial_puts(b"X86 FAIL: hvm_start_info version != 1\n");
        park();
    }
    serial_puts(b"PVH ok\n");
    // 平台 caps 覆盖的真值源（供 `sched::init` 前 `commit_caps_override`）：CMOS 内存容量
    // 与（若在位）fw_cfg `opt/berry/form`。aarch64 路径同序（`caps ram_mib=` / `caps form`）。
    let mut caps_ram_bytes: u64 = 0;
    // K1 刀 1 接线：页帧分配器。QEMU 直加载 PVH ELF **不给 E820**（实测
    // `memmap_entries=0`、表全零——`pvh.bin` option ROM 那条路才给），CMOS 是兜底真源：
    // 0x15/0x16 低 KB、0x17/0x18 扩展 KB、0x34/0x35 64K 块。RAM 当单段 [1 MiB, size)，
    // 排除 [0, 1 MiB)（BIOS/显存/null 页）与内核映像 [1 MiB, __kernel_end)。
    // 位图 .bss 静态（4 GiB 上限 128 KiB）。单写者：boot 期填、运行期 IRQ 屏蔽内调。
    {
        use berry_x86::frame::FrameAlloc;
        let cmos = |idx: u8| -> u8 {
            let v: u8;
            // SAFETY: boot 单线程；CMOS 索引/数据端口读无内存副作用。
            unsafe { core::arch::asm!("out 0x70, al", in("al") idx, options(nostack, preserves_flags)) };
            unsafe { core::arch::asm!("in al, 0x71", out("al") v, options(nostack, preserves_flags)) };
            v
        };
        let base_kb = (cmos(0x16) as u16) << 8 | cmos(0x15) as u16;
        let ext_kb = (cmos(0x18) as u16) << 8 | cmos(0x17) as u16;
        let ext64k = (cmos(0x35) as u16) << 8 | cmos(0x34) as u16;
        let ram = FrameAlloc::ram_bytes_from_cmos(base_kb, ext_kb, ext64k);
        caps_ram_bytes = ram;
        extern "C" {
            static __kernel_end: u8;
        }
        let kend = unsafe { core::ptr::addr_of!(__kernel_end) as usize };
        let n = unsafe {
            let fa = &mut *core::ptr::addr_of_mut!(FRAME_ALLOC);
            fa.init(
                &mut *core::ptr::addr_of_mut!(FRAME_BITS),
                &[(0x10_0000, (ram as usize).saturating_sub(0x10_0000) as u64)],
                &[(0x10_0000, (kend - 0x10_0000) as u64)],
            )
        };
        serial_puts(b"FRAME pages=");
        put_dec(n as u32);
        serial_puts(b" ram=0x");
        put_hex64(ram);
        serial_puts(b" cmos=");
        put_hex32(base_kb as u32);
        put_hex32(ext_kb as u32);
        put_hex32(ext64k as u32);
        serial_puts(b"\n");
    }
    // P7-x8：控制台 face 注册——HAL crate 的 `uart_puts/put_dec/put_hex64`（berry-sched
    // 诊断行的消费面）经此钩子落到本 bin 的 COM1 写函数；未注册前 HAL 面静默。
    berry_hal_x86_64::set_uart_hook(Some(serial_puts));
    // P7-x9：时间 face——PIT 100Hz 拍计数即 vct（粗粒度 10ms 时钟；freq=100 → 片长
    // 10 拍 = 1s）。武装/屏蔽臂单核 v1 为空实现：周期拍本身就是 tick 源，tickless
    // 单次武装归 APIC 刀（届时臂体换成真重编程，HAL 面零改动）。
    // SAFETY: boot 单线程窗；三钩子皆可在 IRQ 语境调用。
    unsafe { berry_hal_x86_64::timer::init(PIT_HZ as u64, pit_now, pit_arm, pit_mask) };
    // P7-x10：IRQ face——四钩子落到 pushfq/cli/sti；IF 影子自此与硬件同源。
    berry_hal_x86_64::set_irq_hooks(x86_irq_save, x86_irq_restore, x86_irq_enable, x86_irq_disable);
    // P7-x20：硬件 IF 查询钩子——`kern_lock::irq_enabled` 以 pushfq 为准（影子跨 iretq/sysret 失实）。
    berry_hal_x86_64::set_irq_query_hook(x86_irq_enabled);
    // P7-x10：idle 两钩子——wfi = hlt（等中断）；halt = cli + hlt 永驻。
    berry_hal_x86_64::set_idle_hooks(x86_wfi, x86_halt);
    // P7-x11：切换面——三枚 trampoline 地址 + 带 on_cpu 释放的切换臂登记给 HAL crate
    //（berry-sched 经 hal::task::context_switch(_release) 消费；本 bin 的 CTX 自证仍直调
    // 两参 context_switch asm）。
    berry_hal_x86_64::task::set_entry_trampolines(
        x86_task_trampoline,
        x86_user_trampoline,
        ctx_bad_ret as *const () as usize,
    );
    berry_hal_x86_64::task::set_context_switch_hook(x86_context_switch_release);
    // P7-x12：接线共享调度器——klock_ops 四臂登记（物理臂 = HAL crate 的单核 KL /
    // 打印锁）；init 落 CURRENT=IDLE；spawn 一个探针任务进 RQ（**不切换**——tick 边界
    // 未接，on_irq_tick 的 idle 臂审计后下一刀再接）。
    berry_sched::set_klock_ops(berry_sched::KlockOps {
        kern_acquire: || berry_hal_x86_64::kern_lock::kern_acquire(),
        kern_release: || berry_hal_x86_64::kern_lock::kern_release(),
        print_lock: || berry_hal_x86_64::kern_lock::print_lock(),
        print_unlock: || berry_hal_x86_64::kern_lock::print_unlock(),
    });
    // K1 刀 4：登记内核页表 CR3——`activate_aspace(ttbr0==0)` 切回内核任务时用。
    // 分页已开（PVH 弹床 / EFI 路径各在自己的入口开），此处是两路径汇合后第一个
    // 调度点，早于任何 `ttbr0!=0` 的切换。
    // SAFETY: `pml4` 是 .bss 4K 对齐的 L4 表，boot 单线程期只读其地址。
    unsafe {
        berry_hal_x86_64::register_kernel_cr3(core::ptr::addr_of!(pml4) as u64);
    }
    let mut form_panel_max_hz: u16 = 0;
    // fw_cfg 显示参数（aarch64 `display_mode_req` 同源：`WxH[@Hz]`）——x86 的唯一帧率/显示
    // 真值。读一次，供 caps（有显示 + 面板 hz）与 boost 窗口两处消费。
    // 第四元 = `@Hz` 是否显式（false = 无 @Hz 回落 60 默认，非真值）。
    let display_opt: Option<(u32, u32, u16, bool)> = if fwcfg::present() {
        let mut dbuf = [0u8; 32];
        fwcfg::read_opt_string("display", &mut dbuf).and_then(|n| {
            let s = core::str::from_utf8(&dbuf[..n]).ok()?;
            let (dims, hz_s) = match s.split_once('@') { Some((d, h)) => (d, Some(h)), None => (s, None) };
            let hz: u16 = match hz_s {
                None => 60,
                Some(t) => t.trim().parse::<u16>().ok().filter(|v| (1..=1000).contains(v))?,
            };
            let (w, h) = dims.split_once('x')?;
            let w: u32 = w.trim().parse().ok().filter(|v| *v > 0 && *v <= 8192)?;
            let h: u32 = h.trim().parse().ok().filter(|v| *v > 0 && *v <= 8192)?;
            Some((w, h, hz, hz_s.is_some()))
        })
    } else {
        None
    };
    if let Some((w, h, hz, _)) = display_opt {
        serial_puts(b"X86 FWCFG display ");
        put_dec(w);
        serial_puts(b"x");
        put_dec(h);
        serial_puts(b"@");
        put_dec(hz as u32);
        serial_puts(b"
");
    }
    // 平台 caps 覆盖（与 aarch64 `rust_main` 的 caps 块同序）：`ram_mib` 从 CMOS 容量来；
    // `opt/berry/form`（若在位）给 shell/vp 宽/面板 hz/gpu/power；无 form 但有 `display` 时
    // 至少声明"有显示"+ 面板 hz + 短边 vp 宽（tier 按 vp 宽分桶推形态）——用户说有 90 Hz
    // 面板却推无头（screen=0/max_hz=0）是错判。此前 x86 **从不提交覆盖**——tier 按"无显示、
    // 无内存、市电服务器"投影，形态相关的省电/爆发策略在 x86 上全是默认档。
    {
        let mut ov = berry_sched::HardwareCaps::zeroed();
        ov.ram_mib = (caps_ram_bytes >> 20).min(u32::MAX as u64) as u32;
        let mut fbuf = [0u8; 48];
        let form = fwcfg::read_opt_string("form", &mut fbuf)
            .and_then(|n| core::str::from_utf8(&fbuf[..n]).ok())
            .and_then(berry_sched::HardwareCaps::parse_form_str);
        if let Some(form) = form {
            form_panel_max_hz = form.panel_max_hz;
            // 合并律：形态的非零字段覆盖（与 tier::merge_caps_override 同律）。
            if form.gpu_kind != berry_sched::GpuTier::G0None { ov.gpu_kind = form.gpu_kind; }
            if form.power_kind != berry_sched::PowerTier::P0MainsServer { ov.power_kind = form.power_kind; }
            ov.has_display = form.has_display;
            ov.shell_kind = form.shell_kind;
            ov.primary_width_vp = form.primary_width_vp;
            ov.panel_max_hz = form.panel_max_hz;
        } else if let Some((w, h, hz, _)) = display_opt {
            ov.has_display = true;
            ov.primary_width_vp = w.min(h);
            ov.panel_max_hz = hz;
        }
        berry_sched::commit_caps_override(ov);
        serial_puts(b"X86 CAPS ram_mib=");
        put_dec(ov.ram_mib);
        serial_puts(b" shell=");
        put_dec(ov.shell_kind as u32);
        serial_puts(b" vp_w=");
        put_dec(ov.primary_width_vp);
        serial_puts(b" hz=");
        put_dec(ov.panel_max_hz as u32);
        serial_puts(b"
");
    }
    // 唤醒/启动 boost 窗口按显示帧周期自适配（与 aarch64 `rust_main` 同形：帧周期 × 4 夹
    // [16,120] ms；无显示 = 默认 60 ms 零漂）。
    if let Some((_, _, hz, hz_truth)) = display_opt {
        // 两源融合（aarch64 同律）：display 无 `@Hz`（回落 60 非真值）而 form 声明更高面板
        // 能力 → 用 form 的——协商没拿到节拍真值时 boost 窗口不该按默认 60 Hz 算。
        let form_hz = form_panel_max_hz;
        let hz_eff = if !hz_truth && form_hz > hz { form_hz } else { hz };
        let w = berry_sched::set_wake_boost_frame_ns(1_000_000_000 / hz_eff as u64);
        serial_puts(b"X86 FWCFG display hz=");
        put_dec(hz_eff as u32);
        serial_puts(b" boost_window_us=");
        put_dec((w / 1000) as u32);
        serial_puts(b"
");
    }
    berry_sched::init();
    // caps 覆盖的**效果**读面（钉"提交了 ≠ 生效了"）：tier::init 已投影，回执里的
    // screen/gpu/power 档与刷新帽应随形态变——探针按形态钉值。
    {
        let r = berry_sched::tier_receipt();
        serial_puts(b"X86 TIER screen=");
        put_dec(r.screen_tier as u32);
        serial_puts(b" gpu=");
        put_dec(r.gpu_tier as u32);
        serial_puts(b" power=");
        put_dec(r.power_tier as u32);
        serial_puts(b" cpu=");
        put_dec(r.cpu_tier as u32);
        serial_puts(b" mem=");
        put_dec(r.mem_tier as u32);
        serial_puts(b" max_hz=");
        put_dec(r.max_refresh_hz as u32);
        serial_puts(b"\n");
    }
    // P7-x16：IDLE（= boot 环）的内核栈顶 = boot 共享核栈——切回 IDLE 时切换臂把
    // TSS.rsp0 写回 sys_kstack_top，PVH 的 SYS 自证（enter_user 直跳 CPL3）与 boot 期
    // 中断落栈路径零漂移。
    {
        let idle = berry_sched::current_task_ptr();
        if idle.is_null() {
            serial_puts(b"X86 FAIL: init did not install IDLE\n");
            park();
        }
        // SAFETY: init 刚写 CURRENT=IDLE_TASK（sched 静态盒）；屏蔽窗单写者。
        unsafe {
            (*idle).ctx.kstack_top = core::ptr::addr_of!(sys_kstack_top) as u64;
        }
    }
    // P7-x22：SGI resched 入口形状自检——单核 `par_enabled()==false` gate 早退，TrapFrame
    // 形状可递入、IPI 计数不变；真正的APIC/IPI分发随SMP刀接入。
    {
        let mut sgi_frame = berry_hal_x86_64::TrapFrame { rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0 };
        let before = berry_hal_x86_64::gic::sgi_would_send_total();
        // SAFETY: boot屏蔽窗；单核gate在入口第一段返回，不触CURRENT/RQ。
        unsafe { berry_sched::on_sgi_resched(&mut sgi_frame) };
        let after = berry_hal_x86_64::gic::sgi_would_send_total();
        if berry_hal_x86_64::par_enabled() || after != before {
            serial_puts(b"X86 FAIL: SGI gate\n");
            park();
        }
        serial_puts(b"SCHEDSGI ok gate=0 sent=0\n");
    }

    // P7-x14：sched ktest 子集（x86 单核形；boot 屏蔽窗、init 后、sti 前）——ACK 码序列
    // 1/2/5/0/8/0/7/0/6/0/4/2 覆盖 InvalidCpu / PhaseMismatch / CurrentActive / ok / TransitPending /
    // ReapqNotEmpty / DepartedPending / RqNotEmpty 全部八类阻塞码（7/6 两类用 `Box::leak`
    // 独占盒：压本核 REAPQ 槽后排水释放、存离场槽后取回）。ok 样本同时钉 summary（低字节 0、
    // bit16 quiescent）与「Draining + 空 CURRENT」的 phase 携带；
    // 代际恰 +4（Draining/Online 两轮）。对位 kernel/src/ktest.rs `test_cpu_phase_hotplug`。
    static mut KT_SEQ: [u8; 12] = [0; 12];
    static mut KT_DIAG: [u64; 4] = [0; 4];
    let kt_ok = (|| -> bool {
        use berry_hal_x86_64::CpuPhase;
        let code = |cpu: usize| berry_sched::cpu_owner_ack(cpu).block_code;
        let mut seq = [0u8; 12];
        let e0 = sched_hal::cpu_phase_epoch(0);
        seq[0] = code(32); // InvalidCpu
        seq[1] = code(0); // Online → PhaseMismatch
        if sched_hal::set_phase_kt(0, CpuPhase::Draining) != CpuPhase::Online {
            return false;
        }
        seq[2] = code(0); // Draining + CURRENT=IDLE → CurrentActive
        let idle_raw = sched_hal::cpu_current_set_raw_kt(0, 0);
        let a0 = berry_sched::cpu_owner_ack(0);
        seq[3] = a0.block_code; // 空 CURRENT → ok
        let sum = berry_sched::cpu_owner_ack_summary(a0);
        // SAFETY: 屏蔽窗单线程；手搭本核 transit 槽（ktest fixture，非对核——单核形）。
        unsafe {
            berry_sched::steal_transit_set_kt(
                0,
                core::ptr::NonNull::<berry_sched::Task>::dangling().as_ptr(),
            )
        };
        seq[4] = code(0); // TransitPending
        // SAFETY: 同上；null 清槽。
        unsafe { berry_sched::steal_transit_set_kt(0, core::ptr::null_mut()) };
        seq[5] = code(0); // 清槽 → ok
        // REAPQ 残留（7）：独占盒压本核槽（home_cpu=0）→ ReapqNotEmpty；按槽排水恰收回一枚
        //（盒所有权归队列，排水即释放）→ 槽空、epoch 归零、恢复 ok。
        let reap_task: *mut berry_sched::Task = alloc::boxed::Box::leak(
            berry_sched::Task::new_kernel_with_as(x86_sched_dummy, 0, b"x86-reap", 0, 0),
        );
        // SAFETY: 屏蔽窗；独占盒，压队后所有权归队列。
        let put = unsafe { berry_sched::reapq_push_kt(reap_task) };
        if !matches!(put, berry_sched::ReapPut::Push { .. }) || berry_sched::reapq_len_cpu(0) != 1 {
            return false;
        }
        seq[6] = code(0); // 7
        // SAFETY: 排水恰一枚（释放盒）。
        if unsafe { berry_sched::reapq_drain_slot_kt(0, 4) } != 1
            || berry_sched::reapq_len_cpu(0) != 0
            || berry_sched::reapq_epoch_cpu(0) != 0
        {
            return false;
        }
        seq[7] = code(0); // 0
        // DEPARTED 残留（6）：离场槽存盒 → DepartedPending；取回恰为存入盒 → ok；收回盒。
        let dep_task: *mut berry_sched::Task = alloc::boxed::Box::leak(
            berry_sched::Task::new_kernel_with_as(x86_sched_dummy, 0, b"x86-departed", 0, 0),
        );
        // SAFETY: 屏蔽窗；独占盒。
        unsafe { berry_sched::departed_store_kt(0, dep_task) };
        seq[8] = code(0); // 6
        let taken = berry_sched::departed_take_kt(0);
        if taken != dep_task {
            return false;
        }
        // SAFETY: 盒已离槽、不在任何环/队列上——由本样本收回一次（drop 释放）。
        drop(unsafe { alloc::boxed::Box::from_raw(taken) });
        seq[9] = code(0); // 0
        sched_hal::cpu_current_set_raw_kt(0, idle_raw);
        if sched_hal::set_phase_kt(0, CpuPhase::Online) != CpuPhase::Draining {
            return false;
        }
        // spawn 只能在 Online 下做：「Draining 核不得接收新放置」是调度器合同（Draining
        // 下 spawn 落不进本核 RQ——首版真机实踩 seq[6]=0）。
        berry_sched::spawn(x86_sched_probe, 0, b"x86probe");
        if sched_hal::set_phase_kt(0, CpuPhase::Draining) != CpuPhase::Online {
            return false;
        }
        seq[10] = code(0); // RqNotEmpty（判定序先于 CurrentActive）
        if sched_hal::set_phase_kt(0, CpuPhase::Online) != CpuPhase::Draining {
            return false;
        }
        seq[11] = code(0); // Online → PhaseMismatch
        let e1 = sched_hal::cpu_phase_epoch(0);
        // SAFETY: boot 屏蔽窗单线程。
        unsafe {
            KT_SEQ = seq;
            KT_DIAG = [e0, e1, a0.phase as u64, sum as u64];
        }
        a0.quiescent
            && a0.phase == CpuPhase::Draining
            && sum & 0xFF == 0
            && sum & (1 << 16) != 0
            && seq == [1, 2, 5, 0, 8, 0, 7, 0, 6, 0, 4, 2]
            && e1 == e0.wrapping_add(4)
    })();
    if !kt_ok {
        serial_puts(b"X86 FAIL: sched ktest seq=");
        // SAFETY: 只读诊断。
        for c in unsafe { KT_SEQ } {
            put_dec(c as u32);
            serial_puts(b",");
        }
        serial_puts(b"\r\nX86 FAIL: e0=");
        // SAFETY: 只读诊断。
        unsafe {
            for v in KT_DIAG {
                put_hex32(v as u32);
                serial_puts(b" ");
            }
        }
        serial_puts(b"\r\n");
        park();
    }
    serial_puts(b"SCHEDKT ok seq=1,2,5,0,8,0,7,0,6,0,4,2\n");
    // P7-x16：调度用户任务——20 字节 CPL3 程序（syscall(60,5) → rax=22；syscall(2, rax) 退出）拷到用户页
    // 0x21_0000（[2,4) MiB 用户映射内），用户栈顶 0x3F_F000（映射内、不访栈）；dispatch 的 nr=2
    // 在「调度用户任务在役」下走 exit_current_with——退出码按码记账（22 → A、28 → B）。
    // 前置：PVH 用户叶的 U/S 位与 syscall 面（EFER.SCE/LSTAR/STAR/FMASK）都在 `sysret_init(true)`
    // 里——它原本只在 SYS 自证前调用（boot 末尾）。调度用户任务在首个 tick 就进 CPL3，
    // 必须提前装好（幂等：EFER/STAR 同值重写、U/S RMW、invlpg 无害；SYS 自证处照旧再调）。
    // 首版实踩：未提前装 → CPL3 取指 0x210000 即 #PF err=0x5（U/S=0）。
    #[cfg(not(feature = "mini-shell"))]
    sysret_init(true);
    // 程序放 0x20_0800（PVH 2 MiB 用户叶内、EFI 形的 4 KiB 代码页内，user_prog < 2 KiB 之后）。
    const SCHED_USER_VA: usize = 0x20_0800;
    const SCHED_USER_SP: usize = 0x3F_F000;
    // 运行时 #PF 隔离探针**已撤**（2026-12）：在 A 入口插 `mov (0x300000),%eax` +
    // handler 自恢复臂，单配置稳定 `ISOLATE pf ok`，但 `probe-x86-smp --extended`
    // 下抖动（两次 11/14、13/14，挂的配置不同）——A 的首指令地址和 #PF 往返改变了
    // SCHEDHAL 的时序预算。页表层 `ISOLATE ok a-b=0 b-a=0` 已证隔离；运行时 #PF 留给
    // ktest（不动 A 的代码）。
    const SCHED_USER_CODE: &[u8] = &[
        0xb8, 0x3c, 0x00, 0x00, 0x00, // mov $60, %eax
        0xbf, 0x05, 0x00, 0x00, 0x00, // mov $5, %edi
        0x0f, 0x05, // syscall → rax = 22
        0x89, 0xc3, // mov %eax, %ebx（callee-saved，抢占/回切后仍须为22）
        0xb8, 0x3e, 0x00, 0x00, 0x00, // mov $62, %eax
        0x0f, 0x05, // syscall → t0
        0x83, 0xc0, 0x18, // add $24, %eax（tick deadline）
        0x41, 0x89, 0xc6, // mov %eax, %r14d（syscall 会 clobber ecx）
        // 1: pause 批次只提供 IRQ 可交付窗口；总时长仍由下方 tick deadline 控制。
        0x41, 0xbf, 0x00, 0x04, 0x00, 0x00, // mov $1024, %r15d
        0xf3, 0x90, // 2: pause
        0x41, 0xff, 0xcf, // dec %r15d
        0x75, 0xf9, // jnz 2b
        0xb8, 0x3e, 0x00, 0x00, 0x00, // mov $62, %eax
        0x0f, 0x05, // syscall → now
        0x41, 0x39, 0xc6, // cmp %eax, %r14d（deadline - now）
        0x77, 0xe7, // ja 1b（deadline > now）
        0x89, 0xdf, // mov %ebx, %edi
        0xb8, 0x02, 0x00, 0x00, 0x00, // mov $2, %eax
        0x0f, 0x05, // syscall → exit(22)
    ];
    // SAFETY: 目标页在用户映射内（boot 已把 user_prog 拷到同一区域的 0x20_0000——
    // 内核写用户页的既有路径）；源是 .rodata 切片。
    #[cfg(not(feature = "mini-shell"))]
    unsafe {
        core::ptr::copy_nonoverlapping(SCHED_USER_CODE.as_ptr(), SCHED_USER_VA as *mut u8, SCHED_USER_CODE.len());
    }
    // P7-x18：用户 B——第二枚程序（syscall(60,7)=28，r12d 携带，tick deadline + pause 窗）放 0x20_0900，用户栈顶
    // 0x30_0000（PVH 2 MiB 用户叶内）；与用户 A 共享地址空间（恒等映射）、各有内核栈（TSS.rsp0
    // 随任务）与用户栈页。两用户在 RQ 里轮转出选：A 片燃尽 → … → B → A …。
    #[cfg(not(feature = "mini-shell"))]
    const SCHED_USER_B_VA: usize = 0x20_0900;
    #[cfg(not(feature = "mini-shell"))]
    const SCHED_USER_B_SP: usize = 0x30_0000;
    #[cfg(not(feature = "mini-shell"))]
    const SCHED_USER_B_CODE: &[u8] = &[
        0xb8, 0x3c, 0x00, 0x00, 0x00, // mov $60, %eax
        0xbf, 0x07, 0x00, 0x00, 0x00, // mov $7, %edi
        0x0f, 0x05, // syscall → rax = 28
        0x41, 0x89, 0xc4, // mov %eax, %r12d（callee-saved，抢占/回切后仍须为28）
        0xb8, 0x3e, 0x00, 0x00, 0x00, // mov $62, %eax
        0x0f, 0x05, // syscall → t0
        0x83, 0xc0, 0x18, // add $24, %eax（tick deadline）
        0x41, 0x89, 0xc6, // mov %eax, %r14d（syscall 会 clobber ecx）
        // 1: pause 批次只提供 IRQ 可交付窗口；总时长仍由下方 tick deadline 控制。
        0x41, 0xbf, 0x00, 0x04, 0x00, 0x00, // mov $1024, %r15d
        0xf3, 0x90, // 2: pause
        0x41, 0xff, 0xcf, // dec %r15d
        0x75, 0xf9, // jnz 2b
        0xb8, 0x3e, 0x00, 0x00, 0x00, // mov $62, %eax
        0x0f, 0x05, // syscall → now
        0x41, 0x39, 0xc6, // cmp %eax, %r14d（deadline - now）
        0x77, 0xe7, // ja 1b（deadline > now）
        0x44, 0x89, 0xe7, // mov %r12d, %edi
        0xb8, 0x02, 0x00, 0x00, 0x00, // mov $2, %eax
        0x0f, 0x05, // syscall → exit(28)
    ];
    #[cfg(not(feature = "mini-shell"))]
    unsafe {
        core::ptr::copy_nonoverlapping(SCHED_USER_B_CODE.as_ptr(), SCHED_USER_B_VA as *mut u8, SCHED_USER_B_CODE.len());
    }
    // P7-x19：用户 C——A/B keyed gate → 读 t0 → keyed Signaled → 读 t1 → 独立 Timeout → exit(t1−t0)
    //（callee-saved rbx 携带 t0，r14 携带真实 keyed 时长）。放 0x20_0A00，栈顶 0x31_0000。
    #[cfg(not(feature = "mini-shell"))]
    const SCHED_USER_C_VA: usize = 0x20_0A00;
    #[cfg(not(feature = "mini-shell"))]
    const SCHED_USER_C_SP: usize = 0x31_0000;
    #[cfg(not(feature = "mini-shell"))]
    const SCHED_USER_C_CODE: &[u8] = &[
        0xb8, 0x44, 0x00, 0x00, 0x00, // mov $68, %eax（A/B keyed completion gate）
        0xbf, 0x50, 0x00, 0x00, 0x00, // mov $80, %edi（gate timeout，仅故障保护）
        0x0f, 0x05, // syscall → gate WakeReason::Signaled
        0xb8, 0x3e, 0x00, 0x00, 0x00, // mov $62, %eax
        0x0f, 0x05, // syscall → t0
        0x89, 0xc3, // mov %eax, %ebx（跨 keyed block 保存 t0）
        0xb8, 0x43, 0x00, 0x00, 0x00, // mov $67, %eax（C keyed sleep）
        0xbf, 0x14, 0x00, 0x00, 0x00, // mov $20, %edi（keyed 超时兜底）
        0x0f, 0x05, // syscall → WakeReason::Signaled
        0xb8, 0x3e, 0x00, 0x00, 0x00, // mov $62, %eax
        0x0f, 0x05, // syscall → t1
        0x29, 0xd8, // sub %ebx, %eax（真实 keyed-wait 时长）
        0x41, 0x89, 0xc6, // mov %eax, %r14d（跨独立 timeout block 保存样本）
        0xb8, 0x42, 0x00, 0x00, 0x00, // mov $66, %eax（独立纯 timeout）
        0xbf, 0x03, 0x00, 0x00, 0x00, // mov $3, %edi
        0x0f, 0x05, // syscall → 必须由 expire_timeouts 返回 Timeout
        0x44, 0x89, 0xf7, // mov %r14d, %edi
        0xb8, 0x02, 0x00, 0x00, 0x00, // mov $2, %eax
        0x0f, 0x05, // syscall → exit(真实 keyed 时长)
    ];
    #[cfg(not(feature = "mini-shell"))]
    unsafe {
        core::ptr::copy_nonoverlapping(SCHED_USER_C_CODE.as_ptr(), SCHED_USER_C_VA as *mut u8, SCHED_USER_C_CODE.len());
    }
    // P7-x20/P7-x30：用户 D 以 **UTILITY** 档出生；nr=65 注入 AOD pressure，并使用独立
    // USER_D_WAKE_OBJ/SIG keyed wait。yielder 真唤醒后退出码为原始 tick 差。
    #[cfg(not(feature = "mini-shell"))]
    const SCHED_USER_D_VA: usize = 0x20_0B00;
    #[cfg(not(feature = "mini-shell"))]
    const SCHED_USER_D_SP: usize = 0x32_0000;
    #[cfg(not(feature = "mini-shell"))]
    const SCHED_USER_D_CODE: &[u8] = &[
        0xb8, 0x44, 0x00, 0x00, 0x00, // mov $68, %eax（A/B keyed completion gate）
        0xbf, 0x50, 0x00, 0x00, 0x00, // mov $80, %edi（gate timeout，仅故障保护）
        0x0f, 0x05, // syscall → gate WakeReason::Signaled
        0xb8, 0x3e, 0x00, 0x00, 0x00, // mov $62, %eax
        0x0f, 0x05, // syscall → t0
        0x89, 0xc3, // mov %eax, %ebx（跨 D keyed block 保存 t0）
        0xb8, 0x41, 0x00, 0x00, 0x00, // mov $65, %eax（D AOD/UTILITY keyed sleep）
        0xbf, 0x05, 0x00, 0x00, 0x00, // mov $5, %edi（coalesce 前的 deadline）
        0x0f, 0x05, // syscall → WakeReason::Signaled
        0xb8, 0x3e, 0x00, 0x00, 0x00, // mov $62, %eax
        0x0f, 0x05, // syscall → t1
        0x29, 0xd8, // sub %ebx, %eax（真实 keyed-wait 时长）
        0x89, 0xc7, // mov %eax, %edi，身份由内核当前任务判断
        0xb8, 0x02, 0x00, 0x00, 0x00, // mov $2, %eax
        0x0f, 0x05, // syscall → exit(t1−t0)
    ];
    #[cfg(not(feature = "mini-shell"))]
    unsafe {
        core::ptr::copy_nonoverlapping(SCHED_USER_D_CODE.as_ptr(), SCHED_USER_D_VA as *mut u8, SCHED_USER_D_CODE.len());
    }
    #[cfg(not(feature = "mini-shell"))]
    {
        SCHED_USER_ACTIVE.store(4, Ordering::Release);
        berry_sched::set_switch_hook(Some(x86_sched_switch_probe));
        // C/D enter the keyed A/B gate first; A/B are spawned afterwards, so their
        // completion wake sees both waiters already on SLEEPQ.
        //
        // K1 刀 3（feature `k1-aspace`）：每任务独立 L4——拷内核高位、映共享代码页
        // （RX）+ 各自栈页（RW）。四任务互不可见对方栈页。默认关（ttbr0=0 共享内核
        // 页表，行为与 P7-x16 同）；开 = 首次让 `ttbr0!=0`，`activate_aspace` 写 CR3。
        //
        // v2 隔离：每任务 L4 深拷两级（PDPT+PD），`pd[1]` 从 2 MiB 大页改成自己的 4K
        // 页表，只映共享代码页（RX）+ 自己栈页（RW）。其余大页 supervisor-only。
        // v1（整张拷 L4、四任务互见 `pd[1]` 大页）是首次跑通 CR3 切换的形态；v2 才隔离。
        // 隔离探针（页表层）：四个 L4 互查对方栈页，`ISOLATE ok` 后才 spawn。
        #[cfg(feature = "k1-aspace")]
        fn user_l4(sp_va: usize) -> usize {
            use berry_x86::aspace::{new_user_aspace_isolated, UserPage};
            use berry_x86::pagetab::TableSource;
            // SAFETY: boot 单线程；FRAME_ALLOC/FRAME_BITS 单写者（见声明处注）。
            let (fa, bits) = unsafe {
                (
                    &mut *core::ptr::addr_of_mut!(FRAME_ALLOC),
                    &mut *core::ptr::addr_of_mut!(FRAME_BITS),
                )
            };
            let src: &mut dyn TableSource = &mut (fa, bits);
            let (code, sp) = (0x20_0000usize, sp_va & !0xFFF);
            new_user_aspace_isolated(
                unsafe { core::ptr::addr_of!(pml4) } as usize,
                &[
                    UserPage { va: code, pa: code, prot: berry_x86::pagetab::PROT_USER_RX },
                    UserPage { va: sp, pa: sp, prot: berry_x86::pagetab::PROT_USER_RW },
                ],
                src,
            )
            .expect("k1-aspace: 隔离 L4")
        }
        #[cfg(feature = "k1-aspace")]
        let (c4, d4, a4, b4) = (
            user_l4(SCHED_USER_C_SP),
            user_l4(SCHED_USER_D_SP),
            user_l4(SCHED_USER_SP),
            user_l4(SCHED_USER_B_SP),
        );
        #[cfg(all(feature = "k1-aspace", feature = "pvh-smp"))]
        x86_user_l4_register(&[c4, d4, a4, b4]);
        // 隔离探针：a 的 L4 里 b 的栈 VA 必须是 supervisor 恒等（U=0、PA=VA，不是 b
        // 的栈帧），反之亦然；自己的栈页必须是用户页。pt' 自切片 9 起把 2–4 MiB 未映射
        // 项填成 supervisor 恒等（内核 kstack/页表帧在该区间时用户 CR3 下须可达），所以
        // 隔离性由 U 位而非"存在性"判。页表层的证明——运行时 #PF 留给 ktest。
        #[cfg(feature = "k1-aspace")]
        {
            use berry_x86::pagetab::{lookup, PTE_U};
            let (pa, pb) = (SCHED_USER_SP & !0xFFF, SCHED_USER_B_SP & !0xFFF);
            let supervisor_identity = |l4: usize, va: usize| {
                matches!(lookup(l4, va), Some((p, f)) if p == va && f & PTE_U == 0)
            };
            let user_page = |l4: usize, va: usize| {
                matches!(lookup(l4, va), Some((_, f)) if f & PTE_U != 0)
            };
            let ok = supervisor_identity(a4, pb)
                && supervisor_identity(b4, pa)
                && user_page(a4, pa)
                && user_page(b4, pb);
            serial_puts(if ok { b"ISOLATE ok a-b=0 b-a=0
" } else { b"ISOLATE FAIL
" });
            if !ok {
                x86_halt();
            }
        }
        #[cfg(not(feature = "k1-aspace"))]
        let (c4, d4, a4, b4): (usize, usize, usize, usize) = (0, 0, 0, 0);
        berry_sched::spawn_user(SCHED_USER_C_VA, 0, SCHED_USER_C_SP, b"x86user3", c4, 0, 0);
        berry_sched::set_intent_default(berry_sched::INTENT_UTILITY);
        berry_sched::spawn_user(SCHED_USER_D_VA, 0, SCHED_USER_D_SP, b"x86user4", d4, 0, 0);
        berry_sched::set_intent_default(berry_sched::INTENT_UNSPECIFIED);
        // 让点任务保持驻留，直到 C/D 两路 keyed wake 都实际命中。
        berry_sched::spawn(x86_sched_yielder, 0, b"x86yield");
        berry_sched::spawn_user(SCHED_USER_VA, 0, SCHED_USER_SP, b"x86user", a4, 0, 0);
        berry_sched::spawn_user(SCHED_USER_B_VA, 0, SCHED_USER_B_SP, b"x86user2", b4, 0, 0);
    }

    // P7-x1：PIT 100Hz → 8259 IRQ0 → IDT 0x20 → sti 全链。收满 100 拍打标记
    // （状态谓词非竞速：拍数只能来自 handler 递增，PIT/PIC/IDT/sti 任一环断
    // 则标记缺失；恰一次由 break 保证——100 拍 ≈ 1s 后打印）。标记后中断
    // 保持敞开进 park（拍数继续涨，无害——系统持续可中断的活证）。
    pic_init();
    pit_init();
    // gdt_tss_init 必须先于 idt_init：ist=1 门（#DF/#SS）在 lidt 起就会真读
    // TSS，TR 未载 → #TS → 三重故障静默退场（P7-x4 头注「顺序约束」）。
    gdt_tss_init();
    idt_init();
    // P7-x10：boot 的首次开中断经 HAL 面（IF 影子随之置位）；此后 irq_save/restore
    // 的保存值恢复路径与此同源。
    berry_hal_x86_64::enable_irq();
    if rflags() & berry_hal_x86_64::RFLAGS_IF_BIT == 0 {
        serial_puts(b"X86 FAIL: enable_irq hook did not set IF\n");
        park();
    }
    loop {
        MAIN_PROGRESS.store(1, Ordering::Release);
        let n = TIMER_TICKS.load(Ordering::Relaxed);
        if SCHED_USER_FATAL.load(Ordering::Acquire) {
            serial_puts(b"X86 FAIL: user selftest reason mismatch active=");
            put_dec(SCHED_USER_ACTIVE.load(Ordering::Relaxed) as u32);
            serial_puts(b" gate=");
            put_dec(SCHED_USER_GATE_SIGNAL_MATCHES.load(Ordering::Relaxed) as u32);
            serial_puts(b" gatewake=");
            put_dec(SCHED_USER_GATE_WAKE_MATCHES.load(Ordering::Relaxed) as u32);
            serial_puts(b" sig=");
            put_dec(SCHED_USER_SIGNAL_MATCHES.load(Ordering::Relaxed) as u32);
            serial_puts(b" dsig=");
            put_dec(SCHED_USER_D_SIGNAL_MATCHES.load(Ordering::Relaxed) as u32);
            serial_puts(b" tout=");
            put_dec(SCHED_USER_TIMEOUT_SEEN.load(Ordering::Relaxed) as u32);
            serial_puts(b"\n");
            x86_halt();
        }
        if n >= TIMER_TICKS_WAIT_MAX {
            serial_puts(b"X86 FAIL: user tasks did not drain by tick cap active=");
            put_dec(SCHED_USER_ACTIVE.load(Ordering::Relaxed) as u32);
            serial_puts(b" armed=");
            put_dec(SCHED_USER_SIGNAL_ARMED.load(Ordering::Relaxed) as u32);
            serial_puts(b" sig=");
            put_dec(SCHED_USER_SIGNAL_SEEN.load(Ordering::Relaxed) as u32);
            serial_puts(b" match=");
            put_dec(SCHED_USER_SIGNAL_MATCHES.load(Ordering::Relaxed) as u32);
            serial_puts(b" a=");
            put_dec(SCHED_USER_EXIT_A.load(Ordering::Relaxed) as u32);
            serial_puts(b" b=");
            put_dec(SCHED_USER_EXIT_B.load(Ordering::Relaxed) as u32);
            serial_puts(b" c=");
            put_dec(SCHED_USER_EXIT_C.load(Ordering::Relaxed) as u32);
            serial_puts(b" d=");
            put_dec(SCHED_USER_EXIT_D.load(Ordering::Relaxed) as u32);
            serial_puts(b" yl=");
            put_dec(YIELDER_TICKS.load(Ordering::Relaxed) as u32);
            serial_puts(b"\n");
            park();
        }
        if n >= TIMER_TICKS_GOAL && SCHED_USER_ACTIVE.load(Ordering::Acquire) == 0 {
            serial_puts(b"TIMER ok n=");
            put_dec(n as u32);
            serial_puts(b" tick=");
            put_dec(x86_sched_tick_count() as u32);
            serial_puts(b"\n");
            break;
        }
        hlt();
    }
    MAIN_PROGRESS.store(2, Ordering::Release);
    // 切片 9：PIT 已稳定跑满 GOAL 拍——用它校准 TSC，然后把 sched 的时基切到 TSC。
    // 切换后 `cntvct/cntfrq/slice_cycles/ticks_to_ns` 全部以 TSC 周期为单位，AP
    // 每次 LAPIC tick 读到的是本核真实流逝周期（此前读的是 BSP 的 PIT 拍数）。
    // `pit_arm/pit_mask` 保持空臂（APIC oneshot 归后续刀）；BSP PIT 继续作 100 Hz
    // 调度 tick 源，只是不再是时间刻度。
    // Time base (slice 9): sched assumes one system-wide monotonic clock
    // (aarch64 CNTVCT). x86 has none for free: PIT lives on the BSP, each AP's
    // LAPIC counter runs at its own bus rate, and TSC is only trustworthy when
    // the CPU advertises INVTSC. Survey on QEMU TCG: INVTSC=0 and the TSC rate
    // wanders 8–38% between 100 ms windows (host-scheduling wall clock), so the
    // TSC path is gated on INVTSC and the PIT stays the time base under TCG.
    // The AP-side defect this slice targeted (AP ticks reading the BSP's PIT
    // count) therefore remains open under QEMU; on INVTSC hardware it closes.
    let tsc_hz = tsc_calibrate();
    if tsc_hz == 0 {
        serial_puts(b"X86 FAIL: TSC calibration returned 0\n");
        park();
    }
    let invtsc = (core::arch::x86_64::__cpuid(0x8000_0000).eax >= 0x8000_0007
        && core::arch::x86_64::__cpuid(0x8000_0007).edx & (1 << 8) != 0) as u32;
    // Stability survey: five more windows. INVTSC holds within calibration
    // tolerance; TCG's wall-clock TSC wanders with host load.
    serial_puts(b"X86 TSC hz=");
    put_dec64(tsc_hz);
    serial_puts(b" invtsc=");
    put_dec(invtsc);
    serial_puts(b" windows=");
    let mut max_dev = 0u64;
    for _ in 0..5 {
        const WINDOW: u64 = 10;
        let t0 = TIMER_TICKS.load(Ordering::Relaxed) as u64;
        let c0 = tsc_now();
        loop {
            if TIMER_TICKS.load(Ordering::Relaxed) as u64 - t0 >= WINDOW { break; }
            hlt();
        }
        let hz = (tsc_now() - c0).wrapping_mul(PIT_HZ as u64) / WINDOW;
        let dev = hz.abs_diff(tsc_hz) * 1_000_000 / tsc_hz.max(1);
        max_dev = max_dev.max(dev);
        put_dec((hz / 1000) as u32);
        serial_puts(b"k/");
        put_dec(dev as u32);
        serial_puts(b"ppm ");
    }
    // Gate: only an invariant TSC (and a survey that agrees within 1%) may
    // carry the scheduler's time base. Otherwise keep the PIT.
    let use_tsc = invtsc != 0 && max_dev <= 10_000;
    if use_tsc {
        unsafe { berry_hal_x86_64::timer::init(tsc_hz, tsc_now, pit_arm, pit_mask) };
    }
    serial_puts(b"\nX86 TIMEBASE src=");
    serial_puts(if use_tsc { b"invtsc" } else { b"pit" });
    serial_puts(b" hz=");
    put_dec64(if use_tsc { tsc_hz } else { PIT_HZ as u64 });
    serial_puts(b" max_dev_ppm=");
    put_dec(max_dev as u32);
    serial_puts(b"\n");

    // P7-x5：调度 HAL 自检（单核生命周期面 + tick 边界单一入口的状态谓词）。
    // ISR 先涨 TIMER_TICKS 再进边界计数，主核可能在两者之间取样——下限按
    // goal-1 取；其余字段全由 sched_hal 静态面/常量决定（非竞速）。代际律：
    // 两次 kt 推进恰 +1 递增、他核代际恒 0。
    {
        let s = sched_hal::snapshot();
        let e1 = sched_hal::note_phase_epoch_bump_kt();
        let e2 = sched_hal::note_phase_epoch_bump_kt();
        let epoch_ok = e1 == s.epoch0.wrapping_add(1)
            && e2 == e1.wrapping_add(1)
            && sched_hal::cpu_phase_epoch(0) == e2
            && sched_hal::cpu_phase_epoch(1) == 0;
        let min_ticks = (TIMER_TICKS_GOAL as u64).saturating_sub(1);
        // P7-x9：时间 face 自检——频率/换算/片长逐值，时钟读与 PIT 拍计数同源。
        // P7-x12：调度器接线自检——快照如实读到 HAL 的 Online/掩码在位，RQ 里恰有探针
        // 任务（spawn 经 bump 堆拿了 32 KiB kstack），klock_ops 已登记。ACK 码取 2
        //（PhaseMismatch）：排空 ACK 的合同前提是核已 Draining，单核 CPU0 不可下线 →
        // Draining 结构性不可达 → 2 正是「调度器如实读到 Online」的读回（首版写成 4
        // 是把 RqNotEmpty 的判定序记错了——phase 检查在 rq 之前）。
        let snap = berry_sched::cpu_drain_snapshot(0);
        let ack = berry_sched::cpu_owner_ack(0);
        let heap_used = alloc_bump::BumpHeap::used();
        // P7-x13：探针任务真被调度到、醒了恰 PROBE_GOAL 次后退出（PROBE_TICKS 只能来自
        // trampoline 后的任务体；退出后 RQ 回空——boot 环能续跑即隐含「已切回 IDLE」）。
        let probe_ticks = PROBE_TICKS.load(Ordering::Relaxed);
        // P7-x16：用户任务经 trampoline 进 CPL3、跑过 roundtrip 系统调用、以 22 退出。
        // P7-x18：两用户各以自己的码退出（22 / 28），在役计数归零。
        let user_a = SCHED_USER_EXIT_A.load(Ordering::Acquire);
        let user_b = SCHED_USER_EXIT_B.load(Ordering::Acquire);
        let user_c = SCHED_USER_EXIT_C.load(Ordering::Acquire);
        // C keyed wait 的时长是实际 t1−t0：Signaled 可同拍返回，允许 0，绝不加常量伪造下界。
        let user_c_ok = user_c <= 20;
        // D 同样只按真实 keyed t1−t0 验证；coalesce/UTILITY/AOD 与退出恢复另由状态谓词钉住。
        let user_d = SCHED_USER_EXIT_D.load(Ordering::Acquire);
        let coalesce_seen = SCHED_USER_COALESCE_SEEN.load(Ordering::Acquire);
        let signal_seen = SCHED_USER_SIGNAL_SEEN.load(Ordering::Acquire);
        let signal_matches = SCHED_USER_SIGNAL_MATCHES.load(Ordering::Acquire);
        let signal_repeat_zero = SCHED_USER_SIGNAL_REPEAT_ZERO.load(Ordering::Acquire);
        let d_signal_seen = SCHED_USER_D_SIGNAL_SEEN.load(Ordering::Acquire);
        let d_signal_matches = SCHED_USER_D_SIGNAL_MATCHES.load(Ordering::Acquire);
        let d_signal_repeat_zero = SCHED_USER_D_SIGNAL_REPEAT_ZERO.load(Ordering::Acquire);
        let utility_seen = SCHED_USER_UTILITY_SEEN.load(Ordering::Acquire);
        let config_restored = SCHED_USER_CONFIG_RESTORED.load(Ordering::Acquire);
        let gate_matches = SCHED_USER_GATE_SIGNAL_MATCHES.load(Ordering::Acquire);
        let gate_wake_matches = SCHED_USER_GATE_WAKE_MATCHES.load(Ordering::Acquire);
        let timeout_seen = SCHED_USER_TIMEOUT_SEEN.load(Ordering::Acquire);
        let signal_ok = signal_seen
            && signal_matches == 1
            && signal_repeat_zero
            && !SCHED_USER_SIGNAL_ARMED.load(Ordering::Acquire)
            && d_signal_seen
            && d_signal_matches == 1
            && d_signal_repeat_zero
            && !SCHED_USER_D_SIGNAL_ARMED.load(Ordering::Acquire)
            && gate_matches == 2
            && gate_wake_matches == 2
            && !SCHED_USER_GATE_TIMEOUT.load(Ordering::Acquire)
            && timeout_seen;
        let user_d_ok = user_d <= 20 && coalesce_seen && utility_seen && config_restored;
        let user_a_preempted = SCHED_USER_A_PREEMPTED.load(Ordering::Acquire);
        let user_a_returned = SCHED_USER_A_RETURNED.load(Ordering::Acquire);
        let user_b_preempted = SCHED_USER_B_PREEMPTED.load(Ordering::Acquire);
        let user_b_returned = SCHED_USER_B_RETURNED.load(Ordering::Acquire);
        // P7-x17：两名用户都必须有真实 Preempt 切出，且随后重新切入；仅有总 switch 数不够。
        let user_ticks = USER_TICKS.load(Ordering::Relaxed);
        let yielder_ticks = YIELDER_TICKS.load(Ordering::Relaxed);
        let switches = sched_hal::sw_park_readout().0;
        let user_ok = SCHED_USER_ACTIVE.load(Ordering::Acquire) == 0
            && !SCHED_USER_FATAL.load(Ordering::Acquire)
            && user_a
            && user_b
            && user_c_ok
            && user_d_ok
            && signal_ok
            && user_a_preempted
            && user_a_returned
            && user_b_preempted
            && user_b_returned
            && USER_TICKS_A.load(Ordering::Acquire) != 0
            && USER_TICKS_B.load(Ordering::Acquire) != 0
            && user_ticks >= 20
            // keyed wake fixture keeps yielder resident until C is actually armed; it may wake many times while waiting.
            && yielder_ticks >= YIELDER_GOAL
            // 两用户轮转出选的切换数随 TCG 节奏（每片燃尽次数）浮动——钉下界 7（三连跑实测恒 8）：
            // idle→probe / probe→userA / A→yielder / yielder→B / B→A / A→B / B→idle 是两用户各至少
            // 出选一次的最小序（P7-x17 单用户时恰 5）。
            && switches >= 7;
        let sched_ok = user_ok
            && snap.valid
            && snap.phase == berry_hal_x86_64::CpuPhase::Online
            && snap.raw_online
            && probe_ticks == PROBE_GOAL
            && snap.rq_len == 0
            && sched_hal::sw_park_readout().0 >= 2
            && ack.cpu == 0
            && ack.phase == berry_hal_x86_64::CpuPhase::Online
            && ack.block_code == 2
            && heap_used >= 32 * 1024
            && heap_used <= alloc_bump::BumpHeap::capacity()
            && berry_sched::klock_ops().is_some();
        // P7-x10：IRQ face 自检——硬件 IF 与 HAL 影子同源（boot 经 enable_irq 开中断）。
        let irq_ok = rflags() & berry_hal_x86_64::RFLAGS_IF_BIT != 0
            && berry_hal_x86_64::kern_lock::irq_enabled();
        // P7-x9：时间 face 自检——按实际时基断言。PIT 路径：频率 100、100 拍 = 1 s、
        // 片长 10 拍、cntvct 超过 min_ticks。INVTSC 路径：频率 = 校准刻度、1 s 换算
        // 在倒数乘累积误差（≤ tsc_hz/2 ns）内、片长 = 刻度/SLICE_HZ、cntvct ≥ 1 s 刻度。
        let tsc_hz = TSC_HZ.load(Ordering::Acquire);
        let use_tsc = berry_hal_x86_64::timer::cntfrq() == tsc_hz && tsc_hz != 0;
        let clk_ok = if use_tsc {
            let one_sec_ns = berry_hal_x86_64::timer::ticks_to_ns(tsc_hz);
            one_sec_ns.abs_diff(1_000_000_000) <= tsc_hz / 2 + 2
                && berry_hal_x86_64::timer::slice_cycles()
                    == berry_hal_x86_64::timer::slice_cycles_for_hz(10)
                && berry_hal_x86_64::timer::cntvct() >= tsc_hz
        } else {
            berry_hal_x86_64::timer::cntfrq() == PIT_HZ as u64
                && berry_hal_x86_64::timer::ticks_to_ns(100) == 1_000_000_000
                && berry_hal_x86_64::timer::slice_cycles() == 10
                && berry_hal_x86_64::timer::cntvct() >= min_ticks
        };
        if epoch_ok && irq_ok && clk_ok && sched_ok && sched_hal::selfcheck_ok(&s, min_ticks) {
            serial_puts(b"SCHEDHAL ok mask=");
            put_dec(s.online);
            serial_puts(b" phase=Online epoch=");
            put_dec(e2 as u32);
            serial_puts(b" ticks=");
            put_dec(s.ticks as u32);
            // P7-x6：IRQ 帧尾形状自检——全拍可信、末帧 cs/rip/rflags 实值。
            serial_puts(b" frame=ok cs=");
            put_dec(s.last_cs as u32);
            serial_puts(b" rip=");
            put_hex32(s.last_rip as u32);
            serial_puts(b" rflags=");
            put_hex32(s.last_rflags as u32);
            serial_puts(b" clk=");
            put_dec(berry_hal_x86_64::timer::cntfrq() as u32);
            serial_puts(b" now=");
            put_dec(berry_hal_x86_64::timer::cntvct() as u32);
            serial_puts(b" irq=1");
            serial_puts(b" sched=1 rq=");
            put_dec(snap.rq_len as u32);
            serial_puts(b" probe=");
            put_dec(probe_ticks as u32);
            serial_puts(b" sw=");
            put_dec(sched_hal::sw_park_readout().0 as u32);
            serial_puts(b" userA=");
            put_dec(user_a as u32);
            serial_puts(b" userB=");
            put_dec(user_b as u32);
            serial_puts(b" preA=");
            put_dec(user_a_preempted as u32);
            serial_puts(b" backA=");
            put_dec(user_a_returned as u32);
            serial_puts(b" preB=");
            put_dec(user_b_preempted as u32);
            serial_puts(b" backB=");
            put_dec(user_b_returned as u32);
            serial_puts(b" userC=");
            put_dec(user_c as u32);
            serial_puts(b" userD=");
            put_dec(user_d as u32);
            serial_puts(b" coal=");
            put_dec(coalesce_seen as u32);
            serial_puts(b" sig=");
            put_dec(signal_seen as u32);
            serial_puts(b" match=");
            put_dec(signal_matches as u32);
            serial_puts(b" repeat0=");
            put_dec(signal_repeat_zero as u32);
            serial_puts(b" dsig=");
            put_dec(d_signal_seen as u32);
            serial_puts(b" dmatch=");
            put_dec(d_signal_matches as u32);
            serial_puts(b" drepeat0=");
            put_dec(d_signal_repeat_zero as u32);
            serial_puts(b" gate=");
            put_dec(gate_matches as u32);
            serial_puts(b" gatewake=");
            put_dec(gate_wake_matches as u32);
            serial_puts(b" tout=");
            put_dec(timeout_seen as u32);
            serial_puts(b" utility=");
            put_dec(utility_seen as u32);
            serial_puts(b" restore=");
            put_dec(config_restored as u32);
            serial_puts(b" utk=");
            put_dec(USER_TICKS.load(Ordering::Relaxed) as u32);
            serial_puts(b" utkA=");
            put_dec(USER_TICKS_A.load(Ordering::Relaxed) as u32);
            serial_puts(b" utkB=");
            put_dec(USER_TICKS_B.load(Ordering::Relaxed) as u32);
            serial_puts(b" yl=");
            put_dec(YIELDER_TICKS.load(Ordering::Relaxed) as u32);
            serial_puts(b" ack=");
            put_dec(ack.block_code as u32);
            serial_puts(b" heap=");
            put_dec((heap_used / 1024) as u32);
            serial_puts(b"KiB");
            serial_puts(b"\n");
        } else {
            serial_puts(b"X86 FAIL: sched_hal selfcheck\r\n");
            serial_puts(b"X86 FAIL: epoch_ok=");
            put_dec(epoch_ok as u32);
            serial_puts(b" irq_ok=");
            put_dec(irq_ok as u32);
            serial_puts(b" clk_ok=");
            put_dec(clk_ok as u32);
            serial_puts(b" sched_ok=");
            put_dec(sched_ok as u32);
            serial_puts(b" user_ok=");
            put_dec(user_ok as u32);
            serial_puts(b" a=");
            put_dec(SCHED_USER_EXIT_A.load(Ordering::Relaxed) as u32);
            serial_puts(b" b=");
            put_dec(SCHED_USER_EXIT_B.load(Ordering::Relaxed) as u32);
            serial_puts(b" c=");
            put_dec(SCHED_USER_EXIT_C.load(Ordering::Relaxed) as u32);
            serial_puts(b" d=");
            put_dec(SCHED_USER_EXIT_D.load(Ordering::Relaxed) as u32);
            serial_puts(b" coal=");
            put_dec(SCHED_USER_COALESCE_SEEN.load(Ordering::Relaxed) as u32);
            serial_puts(b" sig=");
            put_dec(SCHED_USER_SIGNAL_SEEN.load(Ordering::Relaxed) as u32);
            serial_puts(b" match=");
            put_dec(SCHED_USER_SIGNAL_MATCHES.load(Ordering::Relaxed) as u32);
            serial_puts(b" repeat0=");
            put_dec(SCHED_USER_SIGNAL_REPEAT_ZERO.load(Ordering::Relaxed) as u32);
            serial_puts(b" dsig=");
            put_dec(SCHED_USER_D_SIGNAL_SEEN.load(Ordering::Relaxed) as u32);
            serial_puts(b" dmatch=");
            put_dec(SCHED_USER_D_SIGNAL_MATCHES.load(Ordering::Relaxed) as u32);
            serial_puts(b" act=");
            put_dec(SCHED_USER_ACTIVE.load(Ordering::Relaxed) as u32);
            serial_puts(b" sw=");
            put_dec(sched_hal::sw_park_readout().0 as u32);
            serial_puts(b" probe=");
            put_dec(PROBE_TICKS.load(Ordering::Relaxed) as u32);
            serial_puts(b" utk=");
            put_dec(USER_TICKS.load(Ordering::Relaxed) as u32);
            serial_puts(b" utkA=");
            put_dec(USER_TICKS_A.load(Ordering::Relaxed) as u32);
            serial_puts(b" utkB=");
            put_dec(USER_TICKS_B.load(Ordering::Relaxed) as u32);
            serial_puts(b" yl=");
            put_dec(YIELDER_TICKS.load(Ordering::Relaxed) as u32);
            serial_puts(b" valid=");
            put_dec(snap.valid as u32);
            serial_puts(b" rq=");
            put_dec(snap.rq_len as u32);
            serial_puts(b" online=");
            put_dec(snap.raw_online as u32);
            serial_puts(b" ack=");
            put_dec(ack.block_code as u32);
            serial_puts(b" heap_kib=");
            put_dec((heap_used / 1024) as u32);
            serial_puts(b"\r\n");
            let (all_ok, rip, cs, rflags) = sched_hal::last_irq_frame();
            serial_puts(b"X86 FAIL: frame all_ok=");
            serial_puts(if all_ok { b"1" } else { b"0" });
            serial_puts(b" cs=0x");
            put_hex32(cs as u32);
            serial_puts(b" rip=0x");
            put_hex32(rip as u32);
            serial_puts(b" rflags=0x");
            put_hex32(rflags as u32);
            serial_puts(b"\n");
            park();
        }
    }

    // P7-x2：异常面自证——ud2 触发 #UD(6)，dump 落串口后 rip+2 恢复续行。
    // rax 金丝雀随行（exc_common 16 GP 全量入栈/弹回的机器断言面——桩漏存
    // 任一 caller-saved 且 handler 破坏它，往返即变值）；恢复判定 =
    // EXC_RECOVERED 状态谓词非竞速。asm 不标 nomem：handler 写 statics 须
    // 经编译器视野（不标 = 假定可触碰内存，后续 load 不缓存到 asm 前）。
    EXC_SELFTEST.store(true, Ordering::SeqCst);
    let mut canary = EXC_CANARY;
    unsafe { asm!("ud2", inlateout("rax") canary, options(att_syntax)) };
    if EXC_RECOVERED.load(Ordering::SeqCst) && canary == EXC_CANARY {
        serial_puts(b"EXC ok vec=6\n");
    } else {
        serial_puts(b"X86 FAIL: exc selftest (recovered/canary mismatch)\n");
        park();
    }

    // P7-x3：上下文切换自证——A/B 两内核任务在独立 .bss 栈上严格乒乓 128
    // 轮（每轮双方互验对方计数——计数只能来自真实交替切换）；毕后 A 切回
    // MAIN_CTX，此处续行（main 的 callee-saved/rsp 在首次切走时保存）。
    // 状态谓词非竞速；恰一次由单次直线驱动保证。全程中断敞开（timer ISR 落
    // 当前栈 iretq 原样返回，与切换无交织——切走时被打断的现场含在 callee-
    // saved/rsp 里，ISR 帧在其下方不触达）。
    unsafe {
        ctx_init(core::ptr::addr_of_mut!(CTX_A), core::ptr::addr_of!(STACK_A), ctx_task_a);
        ctx_init(core::ptr::addr_of_mut!(CTX_B), core::ptr::addr_of!(STACK_B), ctx_task_b);
        context_switch(core::ptr::addr_of_mut!(MAIN_CTX), core::ptr::addr_of!(CTX_A));
    }
    let na = CTX_TICKS_A.load(Ordering::Relaxed);
    let nb = CTX_TICKS_B.load(Ordering::Relaxed);
    if !CTX_FAULT.load(Ordering::Relaxed) && na == CTX_PINGS && nb == CTX_PINGS {
        serial_puts(b"CTX ok n=");
        put_dec(na as u32);
        serial_puts(b"\n");
    } else {
        serial_puts(b"X86 FAIL: ctx selftest (alternation/count mismatch)\n");
        park();
    }

    // P7-x4：SYSCALL/SYSRET + CPL3 用户程序自证——MSR 四件 + 用户页授权 →
    // user_prog 逐字节拷到 0x200000 → iretq 首跳 CPL3。返回点 = DONE 哨兵经
    // sys_kern_return 恢复到 enter_user 调用点的下一条（此处续行）。
    // 状态谓词非竞速：SYS_COUNT/SYS_USER_OK 只能来自 128 轮真实 syscall 对拍
    // （回显错配 → CPL3 #UD → dump + EXC panic loud；smoke 快败兜底）。
    if sys_roundtrip() {
        serial_puts(b"SYS ok n=");
        put_dec(SYS_COUNT.load(Ordering::Relaxed) as u32);
        serial_puts(b"\n");
    } else {
        serial_puts(b"X86 FAIL: sys selftest (count/flag mismatch)\n");
        park();
    }
    // 独立于 EFI 入口。共享调度器仍只看见 BSP，AP 只接收专用测试 IPI。
    #[cfg(feature = "pvh-smp")]
    if let Err(reason) = pvh_smp::probe(si) {
        serial_puts(b"X86 FAIL: PVH SMP ");
        serial_puts(reason.as_bytes());
        serial_puts(b"\n");
        x86_halt();
    }
    // K3 刀 15：HPET 时基接管（**可选特性 `x86-hpet`，默认关**；"BSP tickless" 未达成，见下）——
    // 放在 SCHEDKT 单核窗之后、共享 SMP 门之前：
    // 单核 ktest 仍按周期拍跑；此后 BSP 的 `now` = HPET 自由计数、`mask/arm` 是真的一次性
    // 定时器，PIT 静默。无 HPET / 无 legacy 能力 → 时基不变。
    #[cfg(all(feature = "pvh-smp", feature = "x86-hpet"))]
    if let Some(hz) = pvh_smp::hpet_timebase_init(si) {
        unsafe {
            berry_hal_x86_64::timer::init(hz, pvh_smp::hpet_now, pvh_smp::hpet_arm, pvh_smp::hpet_mask)
        };
        serial_puts(b"X86 TIMEBASE2 src=hpet hz=");
        put_dec64(hz);
        serial_puts(b" tickless-bsp=");
        put_dec(pvh_smp::hpet_bsp_tickless() as u32);
        serial_puts(b" caps=0x");
        put_hex32(pvh_smp::hpet_caps());
        serial_puts(b"\n");
    }
    #[cfg(feature = "pvh-smp")]
    if let Err(reason) = pvh_smp::shared_smp_enable() {
        serial_puts(b"X86 FAIL: shared SMP ");
        serial_puts(reason.as_bytes());
        x86_halt();
    }
    // AP 上线（`shared_smp_enable → tier_init` 重投影）后再读一次 tier 回执：`nr_cpus` 是
    // runtime 量，若 AP 上线没触发重投影，cpu_tier 会卡在 sched::init 时刻（AP 未起 = C0 单核）。
    #[cfg(feature = "pvh-smp")]
    {
        let r = berry_sched::tier_receipt();
        serial_puts(b"X86 TIER-AFTER-AP online=");
        put_dec(berry_sched::online_cpu_mask().count_ones());
        serial_puts(b" cpu=");
        put_dec(r.cpu_tier as u32);
        serial_puts(b" nr_cpus=");
        put_dec(berry_sched::tier::caps_nr_cpus_for_ktest() as u32);
        serial_puts(b"\n");
    }
    note_rsp();
    let (used, smashed) = stack_watermark_report();
    let limit = core::ptr::addr_of!(boot_stack_top) as usize - core::ptr::addr_of!(boot_stack) as usize;
    serial_puts(b"X86 STACK ok used=");
    put_dec(used as u32);
    serial_puts(b" limit=");
    put_dec(limit as u32);
    serial_puts(b" canary=");
    serial_puts(if smashed { b"smashed" } else { b"intact" });
    serial_puts(b" base=0x");
    put_hex64(core::ptr::addr_of!(boot_stack) as u64);
    serial_puts(b" min=0x");
    put_hex64(MIN_RSP.load(Ordering::Relaxed) as u64);
    serial_puts(b"\n");
    // K3 刀 15 续：稳态 tickless 遥测——静默 3 s 后数 1 s 内 BSP 的 IRQ0 次数（HPET 接管下空闲
    // BSP 应接近 0：只剩采样任务自己的一次到点；PIT 周期时基下 ≈100）。任务排在 park 之前的
    // cpu 0 环上，进调度器后才跑。
    #[cfg(feature = "pvh-smp")]
    if !berry_sched::spawn_kernel_on_cpu(bsp_tickless_task, 0, b"x86-bsp-tickless", 0) {
        serial_puts(b"X86 FAIL: bsp tickless telemetry enqueue\n");
    }
    // 刀 15 常驻自检：每个可调度 cpu 的运行队列 len 计数 == 走环数点（帧分配器尾页 bug 曾把
    // .bss 尾页清零、表现为 len=2/环空；等式再破就值得停下来看）。
    #[cfg(feature = "pvh-smp")]
    {
        let (bad, total) = berry_sched::rq_len_consistency();
        serial_puts(b"X86 RQ-CONSISTENT bad=");
        put_dec(bad as u32);
        serial_puts(b" total=");
        put_dec(total as u32);
        serial_puts(b"\n");
        if bad != 0 {
            serial_puts(b"X86 FAIL: runqueue len/ring inconsistent at boot end\n");
        }
    }
    serial_puts(b"X86 ok\n");
    // K3 刀 15 续（**未达成，如实回退**）：BSP 仍是 `park()` = hlt 环——x86 BSP 的调度模型是
    // "周期拍边界 + AP 侧 sleep handoff"派发，没有调度器空闲环。试过让 BSP 进共享 `idle_loop`：
    // 任务能派发，但 `block_current` 的超时任务在 `expire_timeouts` 摘链后不落任何环（睡眠队列
    // 空、cpu0 环空、peer_load=2），饿死；且停掉周期拍后 cpu 0 全靠它——BSP tickless 需要先
    // 重做 BSP 调度模型（idle_loop 与 sleep-handoff 的兼容），本轮不做。HPET 只作时基，PIT
    // 周期照跑。稳态遥测任务保留：`X86 BSP-TICKLESS ticks_per_s≈100` 即为"BSP 仍周期拍"的证据。
    // 复现配置（`bsp-idle-loop` 特性）：BSP 进共享 `idle_loop` + sched `rq-check`，抓 len/环
    // 不同步的第一现场——见 docs/调度彻底计划-v1.2.md 切片 15。
    #[cfg(all(feature = "bsp-idle-loop", not(feature = "legacy-bsp-park")))]
    berry_sched::idle_loop();
    #[cfg(any(not(feature = "bsp-idle-loop"), feature = "legacy-bsp-park"))]
    park();
}

extern "C" {
    static boot_stack: u8;
    static boot_stack_top: u8;
}
const STACK_CANARY: u64 = 0x5441_434b_4e41_5254; // "STACKCAN"-ish
static MIN_RSP: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(usize::MAX);

/// boot 栈水位追踪：栈底放 canary，`note_rsp` 记录最小 rsp。BSP 从 `x86_main` 到
/// `X86 ok` 全在 16 KiB boot 栈上（selfcheck + 用户任务 syscall + tick 嵌套 + 打印锁），
/// 溢出会踩进紧邻的 `FRAME_BITS`——表现为 #DF 在 ISR 入口 push、寄存器全是位图模式。
fn stack_watermark_init() {
    // SAFETY: boot 单线程；栈底 8 字节此刻无人用。
    unsafe { (core::ptr::addr_of!(boot_stack) as *mut u64).write_volatile(STACK_CANARY) }
}

#[inline]
fn note_rsp() {
    let sp: usize;
    // SAFETY: 读 rsp 非破坏。
    unsafe { asm!("mov {}, rsp", out(reg) sp, options(nomem, nostack, preserves_flags)) };
    // Only the BSP's boot stack is tracked: APs run on their own STACKS/tasks.
    let base = core::ptr::addr_of!(boot_stack) as usize;
    let top = core::ptr::addr_of!(boot_stack_top) as usize;
    if (base..=top).contains(&sp) {
        MIN_RSP.fetch_min(sp, Ordering::Relaxed);
    }
}

fn stack_watermark_report() -> (usize, bool) {
    // SAFETY: 只读 canary。
    let c = unsafe { (core::ptr::addr_of!(boot_stack) as *const u64).read_volatile() };
    let top = core::ptr::addr_of!(boot_stack_top) as usize;
    let min = MIN_RSP.load(Ordering::Relaxed);
    // Stack grows down: usage = top - lowest rsp seen.
    (top.saturating_sub(min), c != STACK_CANARY)
}

/// PVH executes a copy of these bytes; EFI requires the complete RX payload
/// from the archive to match them, then copies from the archive itself.
fn embedded_user_probe() -> &'static [u8] {
    let start = core::ptr::addr_of!(user_prog_start);
    let end = core::ptr::addr_of!(user_prog_end);
    // Both linker symbols delimit the same read-only section.
    unsafe { core::slice::from_raw_parts(start, end as usize - start as usize) }
}

enum UserBoot {
    Pvh,
    #[cfg(feature = "mini-shell")]
    Mini,
    #[cfg(not(feature = "mini-shell"))]
    StaticTls(berry_loader::x86_tls::TlsPlan<'static>),
}

fn efi_rootfs_payload(pa: usize, len: usize) -> Option<(usize, &'static [u8], UserBoot)> {
    extern "C" { static __kernel_end: u8; }
    if pa & 0xfff != 0 || len == 0 || len > 64 * 1024 { return None; }
    let end = pa.checked_add(len)?.checked_add(0xfff)? & !0xfff;
    if pa < 0x100000 || end > 0x10000000 || pa < core::ptr::addr_of!(__kernel_end) as usize
        || (pa < USER_STACK_TOP && USER_CODE_VA < end) { return None; }
    // The paired v3 EFI loader retained the read-only archive pages.
    let archive = unsafe { core::slice::from_raw_parts(pa as *const u8, len) };
    let mut payload = None;
    for item in berry_loader::cpio_walk(archive) {
        let item = item.ok()?;
        #[cfg(feature = "mini-shell")]
        let program = "bin/mini";
        #[cfg(not(feature = "mini-shell"))]
        let program = "boot/x86-probe.elf";
        if item.name != program { continue; }
        if payload.is_some() || item.mode & berry_loader::CPIO_MODE_TYPE_MASK != berry_loader::CPIO_MODE_REG {
            return None;
        }
        #[cfg(not(feature = "mini-shell"))]
        {
            let image = efi_user_tls::parse(item.data, embedded_user_probe())?;
            payload = Some((image.entry, item.data, UserBoot::StaticTls(image.tls)));
        }
        #[cfg(feature = "mini-shell")]
        {
            let elf = item.data;
            let plan = berry_loader::elf_head_x86_user_strict(elf, elf.len() as u64).ok()?;
            let [segment] = plan.segments() else { return None };
            if plan.tls.is_some() || plan.entry != segment.vaddr || segment.flags != 5
                || segment.filesz != segment.memsz || segment.filesz == 0 {
                return None;
            }
            let entry = usize::try_from(plan.entry).ok()?;
            let len = usize::try_from(segment.filesz).ok()?;
            if entry <= USER_CODE_VA || entry.checked_add(len)? > USER_CODE_VA + 4096 {
                return None;
            }
            if elf != include_bytes!(env!("BERRY_X86_SHELL_ELF")).as_slice() { return None; }
            payload = Some((entry, elf, UserBoot::Mini));
        }
    }
    #[cfg(feature = "mini-shell")]
    if payload.is_some() { mini_fs::publish(archive); }
    payload
}

fn sys_roundtrip() -> bool {
    sys_roundtrip_payload(USER_CODE_VA, embedded_user_probe(), UserBoot::Pvh)
}

fn sys_roundtrip_payload(entry: usize, payload: &[u8], boot: UserBoot) -> bool {
    let legacy_pvh = matches!(boot, UserBoot::Pvh);
    if legacy_pvh {
        // PVH uses the built-in flat probe, not the EFI archive's ELF.
        for (i, byte) in payload.iter().enumerate() {
            unsafe { (entry as *mut u8).add(i).write_volatile(*byte); }
        }
    } else {
        // efi_rootfs_payload already checked the pin and a single RX LOAD.
        // This narrow physical window is not a general user address space.
        use berry_loader::x86_image::{Image, Permission};
        let va = USER_CODE_VA as u64;
        let Ok(image) = Image::plan(payload, va, va + 4096) else { return false };
        let Some(code) = image.page(va) else { return false };
        if image.entry() != entry as u64 || code.permission() != Permission::ReadExecute {
            return false;
        }
        // SAFETY: EFI owns this supervisor-only leaf and the immutable archive
        // was checked disjoint before parsing. No live user mappings yet.
        code.fill(unsafe { &mut *(USER_CODE_VA as *mut [u8; 4096]) });
    }
    if !legacy_pvh {
        // The firmware reserved this window; initialize stack and TLS while
        // supervisor-only, before the SMAP-sensitive permission change.
        let base = USER_STACK_TOP - 4096;
        let page = unsafe { core::slice::from_raw_parts_mut(base as *mut u8, 4096) };
        let Some(sp) = efi_user_stack::build(page, base, entry) else { return false };
        #[cfg(not(feature = "mini-shell"))]
        if let UserBoot::StaticTls(plan) = boot {
            let tls = unsafe { &mut *(efi_user_tls::PAGE as *mut [u8; 4096]) };
            if !efi_user_tls::init(tls, &plan) { return false; }
        }
        if !unsafe { efi_install_user_pages() } { return false; }
        serial_puts(b"X86 EFI user pages RX+RW-NX ok\n");
        sysret_init(false);
        // The preview and its foreground programs retain the original two
        // leaves. Never expose parent TLS to a foreground program.
        #[cfg(feature = "mini-shell")]
        unsafe { enter_user(entry, sp, 0x02, 0); }
        #[cfg(not(feature = "mini-shell"))]
        {
            // EFI loaded a null FS selector. This single-threaded, IRQ-off kernel
            // and its syscall handler do not use FS; no FSGSBASE enablement needed.
            const FS_BASE: u32 = 0xc000_0100;
            unsafe {
                let saved = rdmsr(FS_BASE);
                wrmsr(FS_BASE, efi_user_tls::TP as u64);
                let installed = rdmsr(FS_BASE) == efi_user_tls::TP as u64;
                let status = if installed && CONSOLE.begin() { enter_user(entry, sp, 0x02, 0) } else { 0 };
                let closed = CONSOLE.finish();
                wrmsr(FS_BASE, saved);
                if rdmsr(FS_BASE) != saved || !installed || !closed || status != (-37i64) as u64 { return false; }
            }
            serial_puts(b"X86 EFI FS base restored\n");
            serial_puts(b"X86 EFI console grants closed\n");
            serial_puts(b"X86 EFI process exit=-37\n");
            return SYS_COUNT.load(Ordering::Relaxed) == SYS_CALLS as usize;
        }
    } else {
        sysret_init(true);
        // K1 不变量：直跳前 CR3 必须是内核页表——`sys_roundtrip` 假设单一内核页表
        // （`pd[1]` 整段 RWX 可见）；k1-aspace 下用户任务 L4 的 PT 只有两页，若此时
        // CR3 是某用户 L4，用户程序第一条 `%fs:`（TLS 页）就 #PF。`activate_if_changed`
        // 切回 IDLE（ttbr0=0）时已 `activate_aspace(0)`——此断言钉住它。
        {
            let cr3: u64;
            unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nostack, preserves_flags)) };
            let want = core::ptr::addr_of!(pml4) as u64;
            if cr3 != want {
                serial_puts(b"X86 FAIL: CR3 before enter_user=0x");
                put_hex64(cr3);
                serial_puts(b" want pml4=0x");
                put_hex64(want);
                serial_puts(b"\n");
                park();
            }
        }
        unsafe { enter_user(entry, USER_STACK_TOP, 0x202, 0); }
    }
    SYS_USER_OK.load(Ordering::Relaxed) && SYS_COUNT.load(Ordering::Relaxed) == SYS_CALLS as usize
}

/// Replace the previously supervisor-only temporary identity leaf, *after*
/// copying the vetted flat probe bytes. Only code, stack and (for the TLS probe) TLS survive.
unsafe fn efi_install_user_pages() -> bool {
    const NX: u64 = 1 << 63;
    const NXE: u64 = 1 << 11;
    const WP: u64 = 1 << 16;
    const AD: u64 = (1 << 5) | (1 << 6);
    const ENTRY: u64 = USER_CODE_VA as u64 | 0x05;
    const TLS_INDEX: usize = (efi_user_tls::PAGE - USER_CODE_VA) / 4096;
    const _: () = assert!(TLS_INDEX > 1 && TLS_INDEX < 510 && efi_user_tls::PAGE & 4095 == 0);
    const TLS: u64 = efi_user_tls::PAGE as u64 | NX | 0x07;
    const STACK: u64 = (USER_STACK_TOP as u64 - 4096) | NX | 0x07;
    let max = core::arch::x86_64::__cpuid(0x8000_0000).eax;
    if max < 0x8000_0001 || core::arch::x86_64::__cpuid(0x8000_0001).edx & (1 << 20) == 0 {
        return false;
    }
    wrmsr(MSR_EFER, rdmsr(MSR_EFER) | NXE);
    let mut cr0: u64;
    asm!("mov {}, cr0", out(reg) cr0, options(nostack));
    asm!("mov cr0, {}", in(reg) cr0 | WP, options(nostack));

    let table = core::ptr::addr_of_mut!(efi_user_pt).cast::<u64>();
    let l4 = core::ptr::addr_of_mut!(pml4).cast::<u64>();
    let l3 = core::ptr::addr_of_mut!(pdpt).cast::<u64>();
    let l2 = core::ptr::addr_of_mut!(pd).cast::<u64>();
    let leaf = l2.add(1);
    core::ptr::write_bytes(table, 0, 512);
    table.write_volatile(ENTRY);
    if !cfg!(feature = "mini-shell") { table.add(TLS_INDEX).write_volatile(TLS); }
    table.add(511).write_volatile(STACK);
    l4.write_volatile(l4.read_volatile() | 4);
    l3.write_volatile(l3.read_volatile() | 4);
    leaf.write_volatile(table as u64 | 7);
    // The old 2 MiB supervisor-only translation and intermediate entries
    // must not survive replacement. Load the known kernel CR3 with no PCID.
    asm!("mov cr3, {}", in(reg) l4, options(nostack));
    asm!("mov {}, cr0", out(reg) cr0, options(nostack));
    let cr3: u64;
    asm!("mov {}, cr3", out(reg) cr3, options(nostack));
    cr3 == l4 as u64 && cr0 & WP != 0 && rdmsr(MSR_EFER) & NXE != 0
        // Follow the exact hierarchy just installed, not merely matching low
        // permission bits. None of its siblings (including GOP) may grant U/S.
        && l4.read_volatile() & !AD == (l3 as u64 | 7)
        && l3.read_volatile() & !AD == (l2 as u64 | 7)
        && (1..512).all(|i| (l4.add(i).read_volatile() | l3.add(i).read_volatile()) & 4 == 0)
        && (0..512).all(|i| i == 1 || l2.add(i).read_volatile() & 4 == 0)
        && leaf.read_volatile() & !AD == (table as u64 | 7)
        && table.read_volatile() & !AD == ENTRY && table.add(511).read_volatile() & !AD == STACK
        && table.add(TLS_INDEX).read_volatile() & !AD == (if cfg!(feature = "mini-shell") { 0 } else { TLS })
        && (1..511).all(|i| i == TLS_INDEX || table.add(i).read_volatile() == 0)
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    serial_puts(b"\nx86 panic: ");
    if let Some(p) = info.location() {
        serial_puts(b"@");
        serial_puts(p.file().as_bytes());
        serial_puts(b":");
        put_dec(p.line());
    }
    serial_puts(b"\n");
    park()
}
