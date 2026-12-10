//! ARM64 任务上下文 + 上下文切换原语（plan Phase 2a Step 1）。
//!
//! 与异常帧 [`crate::trap::TrapFrame`]（异常入口保存的完整 x0..x30 + ESR/ELR/...）
//! 不同，本 [`TaskContext`] 存**协作者切换所需的 callee-saved**（x19..x30 + sp）+
//! **FPSIMD 面**（q0..q31 + FPCR/FPSR，GUI-0 起）——因为切换发生在已知的抢占
//! 点（`yield` / IRQ 出口），其余整数寄存器由调用约定或 `TrapFrame` /
//! `exception_irq` 的 save/load 管；FP 面则靠 **内核 SIMD-free 合同**守住「异常/
//! 系统调用路径不碰 q 寄存器」——故 TrapFrame 不存 FP，FP 保存在 switch 点即
//! 完备。合同三层机制（GUI-0 实抓 compiler-builtins NEON memset + 本仓 O1 块拷贝
//! 落 q 寄存器后立）：① `.cargo/config.toml` 目标限域 `-C target-feature=
//! -fp-armv8,-neon`（本仓 crate 全 GPR codegen）；② `kernel/src/mem.rs` 整数版
//! mem* + bcmp 覆写（挤掉 builtins 版——「哪些件今天恰好是 NEON」不进合同）；
//! ③ ktest FP canary 每次开机执法（copy/zero/比较路径链到 SIMD 即 boot 期
//! loud）。core fmt 链仍含 NEON 但仅 panic(=halt) 路径可达。
//!
//! **P3-5 lazy 分诊（X6 裁决书，推翻 S4「无条件全量」）**：no_std 内核代码不
//! 生成 FP 指令（上述合同）→ 内核任务的 FP 寄存器残值是 don't-care，切换免
//! 528B 拷贝；EL0 用户任务（可能用 FP 做 memcpy/浮点）与显式 FP 消费者（GUI
//! 渲染）出生即 `fp_needed=true`。[`context_switch`] 按**双方**该位分诊：双
//! false → [`switch_no_fp`] 快路径（只存取 GPR+SP+TPIDR，省 ~130cy）；任一
//! true → [`switch_full`] 全量（现行为）。安全性论证：跳过保存只发生在「被
//! 跳过的态本就无人认领」时——需要 FP 态的任务恒 true，任一侧在场即全量，
//! 寄存器里属于 true 侧的态必被保存/恢复；false 侧（内核任务）由合同保证
//! 永不读 FP 面，残值串味无受体。S4 的逃逸路径担忧（异常嵌套窗/内核 SIMD
//! 借用/per-task CPACR 翻转）不适用于本形态：不改 CPACR、无陷阱、无脏位
//! 翻转时序——只是把「谁需要 FP」静态化到出生档。
//! 注：AAPCS 下 v8..v15 也是 callee-saved，但 `switch` 是裸 asm 跳转不是调用
//! 边界——调用约定不约束它；即便按调用约定口径看，q0..q31 全量保存也已把
//! v8..v15 子集一并覆盖，无需分层。
//!
//! `switch` 是**纯叶子 asm stub**（无 prologue、不压自己的栈帧、只 `mov sp`）。
//! 这是从 IRQ handler 中途切换、之后 `eret` 重定向到新任务的关键不变式（见 plan
//! 「核心正确性 trace」：`TaskContext` 里存的 SP == `load_frame` 时所需的 SP）。
//! 承载不变式：**`switch` 永不在 `PSTATE.I=0` 时到达**（IRQ 路径硬件屏蔽；协作
//! `yield_now` 自行 `disable_irq`/`enable_irq` 包络——Bug 2）。

use core::arch::global_asm;

/// 任务切换上下文（callee-saved 子集 + TLS 基址，`#[repr(C)]`，与下方 asm 偏移严格对应）。
///
/// 布局：`x19..x29`（11×8=88）+ `lr`(x30)（8）+ `sp`（8）+ `tpidr`（8）+ FPSIMD 面
/// `fp`（512，q0..q31）+ `fpcr`（8）+ `fpsr`（8）+ `fp_needed`（1，P3-5 追加到
/// 末尾——既有字段零偏移漂移）+ 尾垫 7 = **656** 字节。`fp` 用
/// `[u128; 32]` 使结构体自然 16 对齐——SCTLR.A=0（本仓形态）下 `stp q`/`ldp q`
/// 对 Normal 内存非对齐访问架构上**合法**，此处的 16 对齐是纪律而非硬性要求：
/// 消掉对齐边界的情形面 + 让「fp 数组偏移必 16 对齐」成为编译期可断言不变量
/// （Task 内嵌 ctx、Box 布局随结构体对齐，堆 size-class/页路径均满足）。
#[repr(C)]
pub struct TaskContext {
    /// x19..x29（callee-saved，11 个）。r[0]=x19、…、r[10]=x29。
    /// 新任务首切时把 `entry`/`arg` 塞进 r[0](x19)/r[1](x20) 当参向量（见
    /// [`TaskContext::new_kernel`]）。
    pub r: [u64; 11],
    /// x30（lr）。新任务首切时指向 [`task_entry_trampoline`]。
    pub lr: u64,
    /// sp_el1。新任务首切时指向其内核栈顶（16 对齐）。
    pub sp: u64,
    /// tpidr_el0——**每任务**用户 TLS 基址（P6 A-3 实踩补上）：crt0 在 EL0 自设，
    /// 但寄存器本身每 CPU 一份，不随任务切换保存 = 抢占后拿**别人**的 TLS 指针
    /// 裸奔（vblk 首次 TLS 访问在数秒设备 IO 之后，期间 hexyl 改写过 TPIDR_EL0
    /// → 醒来读 [hexyl_TP+0x20] 落未映射区 D-abort；stdhello/hexyl/bsh 幸存只因
    /// 首次 TLS 访问（首个 println 惰性初始化）距自设只有微秒级窗口）。内核任务
    /// 不用 TLS，随行携带的值无害；新任务出生 0（切断残留泄漏的根）。
    pub tpidr: u64,
    /// q0..q31（FPSIMD 全量，GUI-0 起）。**P3-5 起按 [`TaskContext::fp_needed`]
    /// 分诊保存/恢复**（X6 裁决书推翻 S4「无条件全量」——GUI-10 评估的 trap+lazy
    /// 逃逸路径不适用：本形态无陷阱无脏位，只是把 FP 面归属静态化；FPEN 维持
    /// 0b11 不陷）。全量路径（[`switch_full`]）的保存面由 ktest `FPING`/`FP ok`
    /// 对拍执法；快路径跳过面由 ktest `TASK ok` canary 执法。
    /// 新任务出生全零 = 架构复位值（FPCR/FPSR 复位亦为 0）。
    pub fp: [u128; 32],
    /// FPCR（RMODE/FZ/DN/异常陷阱使能等控制位）——随任务保存恢复。
    pub fpcr: u64,
    /// FPSR（NZCV 标志 + 异常累积位）——随任务保存恢复。
    pub fpsr: u64,
    /// FPSIMD lazy（P3-5 裁决 GO）：本上下文是否需要 FPSIMD 保存/恢复。
    /// no_std 内核编译不产 FP 指令 → 内核任务恒 false（快路径免 528B 拷贝）。
    /// EL0 用户任务或显式 FP 消费者（GUI）创建时置 true。
    pub fp_needed: bool,
}

// 编译期校 TaskContext 与 asm 偏移一致（仿 trap.rs 的 TrapFrame 断言，防「asm/
// #[repr(C)] 错位」风险 R1）。
const _: () = assert!(core::mem::size_of::<TaskContext>() == 656);
const _: () = assert!(core::mem::align_of::<TaskContext>() == 16);
const _: () = assert!(core::mem::offset_of!(TaskContext, r) == 0);
const _: () = assert!(core::mem::offset_of!(TaskContext, lr) == 88);
const _: () = assert!(core::mem::offset_of!(TaskContext, sp) == 96);
const _: () = assert!(core::mem::offset_of!(TaskContext, tpidr) == 104);
const _: () = assert!(core::mem::offset_of!(TaskContext, fp) == 112);
const _: () = assert!(core::mem::offset_of!(TaskContext, fpcr) == 624);
const _: () = assert!(core::mem::offset_of!(TaskContext, fpsr) == 632);
const _: () = assert!(core::mem::offset_of!(TaskContext, fp_needed) == 640);

impl TaskContext {
    /// 零值（供静态未初始化上下文占位，如被首次 switch 覆盖的 idle / main）。
    pub const ZERO: TaskContext = TaskContext {
        r: [0; 11],
        lr: 0,
        sp: 0,
        tpidr: 0,
        fp: [0; 32],
        fpcr: 0,
        fpsr: 0,
        fp_needed: false,
    };

    /// 构造一个新内核线程的初始上下文。
    ///
    /// 首次 `switch` 进它时：`ret` 跳到 [`task_entry_trampoline`]，后者把 `arg` 放进
    /// `x0`、`blr` 调 `entry`。新任务**无需 TrapFrame**（未被中断过，不走
    /// `load_frame`/`eret`）——用 callee-saved 槽当参向量（标准 trick）：
    /// `x19=entry`、`x20=arg`、`x29=0(fp)`、`lr=trampoline`、`sp=kstack_top`。
    ///
    /// `fp_needed` 出生 `false`（P3-5）：内核 SIMD-free 合同下内核任务不产 FP
    /// 指令，与同为 false 的对端切换走 [`switch_no_fp`] 快路径。显式用 FP 的
    /// 内核代码（GUI 渲染）在构造后手动置 true。
    ///
    /// `kstack_top` 须 **16 字节对齐**（AArch64 ABI 硬要求，否则首切即 SP-align 异常
    /// EC=0x26——风险 R2）。
    pub fn new_kernel(
        entry: extern "C" fn(usize) -> !,
        arg: usize,
        kstack_top: usize,
    ) -> TaskContext {
        assert!(kstack_top & 0xF == 0, "kstack_top 必须 16 字节对齐");
        let mut ctx = TaskContext::ZERO;
        ctx.r[0] = entry as *const () as usize as u64; // x19 = entry
        ctx.r[1] = arg as u64; // x20 = arg
        // r[10]=x29(fp)=0：回溯干净终止（已由 ZERO 置零）。
        ctx.lr = task_entry_trampoline as *const () as usize as u64; // x30 = trampoline
        ctx.sp = kstack_top as u64;
        ctx
    }

    /// 构造一个新**用户**线程的初始上下文（2b-4 首个 EL0）。
    ///
    /// 首次 `switch` 进它时：`ret` 跳 [`user_entry_trampoline`]，后者设
    /// `ELR_EL1 = entry_va`、`SPSR_EL1 = EL0t`（0——DAIF 全解蔽，用户态可被 timer
    /// 抢占）、`SP_EL0 = sp0_va`、`x0 = arg`、`x1 = arg1`、`x2..x5 = tls`，`eret` 降到 EL0 跳用户
    /// 入口。参向量同 [`TaskContext::new_kernel`] trick：`x19=entry_va`、
    /// `x20=arg`、`x21=sp0_va`、`x22=arg1`（06 号修窗件 1 后半：x1 = boot env
    /// 旗标面——`arg1` 经 r[3] 递入，trampoline `mov x1, x22` 落位；既有
    /// 单参消费者〔EL0 process_start 等〕恒 0，零漂移）、`x23..x26 = tls` 四元组
    ///（appspawn TLS 寄存器协议刀 2026-11-22：装载侧 PT_TLS
    /// 〔vaddr/filesz/memsz/align〕经 r[4..7] 递入 trampoline 落 x2..x5——crt0
    /// 直读装配 TLS、`__ehdr_start` 走查退役；filesz==0 && memsz==0 = 无 TLS 哨兵）。
    /// K2（入口寄存器洁净）：eret 前 x6..x18 与 x30 由 trampoline 清零，x27/x28/
    /// x29 出生即 0（ZERO）；x19..x26 参向量不动，原样带进 EL0。
    ///
    /// EL0 运行期间 SP_EL1 恒留本任务内核栈（eret 前的栈位）——用户态异常/IRQ 入口
    /// （向量 0x400/0x480）硬件强制 SPsel=1，落到的正是该栈，`save_frame_el0` 直接可用。
    ///
    /// `kstack_top`/`sp0_va` 均须 **16 字节对齐**（SP-align EC=0x26）。
    ///
    /// `fp_needed` 出生 `true`（P3-5）：EL0 用户态可能用 FP（memcpy/浮点运算），
    /// 内核侧无法证明其不用 → 恒走 [`switch_full`] 全量路径保 FP 态。
    pub fn new_user(
        entry_va: usize,
        arg: usize,
        arg1: usize,
        tls: [usize; 4],
        sp0_va: usize,
        kstack_top: usize,
    ) -> TaskContext {
        assert!(kstack_top & 0xF == 0, "kstack_top 必须 16 字节对齐");
        assert!(sp0_va & 0xF == 0, "用户栈顶必须 16 字节对齐");
        let mut ctx = TaskContext::ZERO;
        ctx.r[0] = entry_va as u64; // x19 = 用户入口 VA
        ctx.r[1] = arg as u64; // x20 = arg
        ctx.r[2] = sp0_va as u64; // x21 = 用户 sp_el0
        ctx.r[3] = arg1 as u64; // x22 = arg1（env 旗标——06 号修窗件 1 后半）
        ctx.r[4] = tls[0] as u64; // x23 = TLS vaddr（装载侧协议）
        ctx.r[5] = tls[1] as u64; // x24 = TLS filesz
        ctx.r[6] = tls[2] as u64; // x25 = TLS memsz
        ctx.r[7] = tls[3] as u64; // x26 = TLS align
        ctx.lr = user_entry_trampoline as *const () as usize as u64; // x30 = trampoline
        ctx.sp = kstack_top as u64;
        ctx.fp_needed = true; // P3-5：EL0 可能用 FP——出生即全量档
        ctx
    }
}

global_asm!(
    // `.arch` 局部重开 FP/SIMD 汇编解析：全局 -Ctarget-feature=-fp-armv8,-neon
    // （内核 SIMD-free 合同）会令汇编器拒收显式 q/FPCR 指令（"instruction
    // requires: fp-armv8"）——本 asm 单元单独开启，只影响汇编解析、不影响
    // 编译器 codegen（Linux 内核 FP asm 文件与 C 分旗编译同构）。
    ".arch armv8-a+fp+simd",
    ".text",
    ".globl switch_full",
    ".type switch_full,%function",
    "switch_full:",
    // x0 = prev（存当前 callee-saved + sp + FP 面），x1 = next（载入），
    // x2 = prev_on_cpu（*const u8，指向 prev 的 AtomicBool 或 NULL）。纯叶子：
    // 无 prologue、不压自己的栈帧。x2 随后用作 SP/TPIDR/FPCR/FPSR 中转，故
    // 入口先把 x2 挪进 caller-saved 暂存寄存器 x3。
    // P3-5 起本符号只承载「任一侧 fp_needed=true」的全量路径；双 false 走
    // switch_no_fp（见下方）。GPR/SP/TPIDR 段与快路径逐指令相同（两路径唯一
    // 分岔 = q0..q31+FPCR/FPSR 的存/取段）。
    "    mov x3, x2",
    "    stp x19, x20, [x0, #0]",
    "    stp x21, x22, [x0, #16]",
    "    stp x23, x24, [x0, #32]",
    "    stp x25, x26, [x0, #48]",
    "    stp x27, x28, [x0, #64]",
    "    str x29,      [x0, #80]",   // r[10]=x29（fp）
    "    str x30,      [x0, #88]",   // lr
    "    mov x2, sp",
    "    str x2,       [x0, #96]",   // sp
    "    mrs x2, tpidr_el0",
    "    str x2,       [x0, #104]",  // tpidr_el0（每任务 TLS 基址——先存 prev 再动寄存器）
    // ---- FPSIMD 全量保存（GUI-0）：q0..q31 + FPCR/FPSR。P3-5 起仅 FP 档任务
    // ---- 在场时到达（分诊见 context_switch）；成本 ~70 指令，由「任一侧需要
    // ---- FP 态」背书。内核 SIMD-free 合同保证异常路径不碰 q。
    "    stp q0,  q1,  [x0, #112]",
    "    stp q2,  q3,  [x0, #144]",
    "    stp q4,  q5,  [x0, #176]",
    "    stp q6,  q7,  [x0, #208]",
    "    stp q8,  q9,  [x0, #240]",
    "    stp q10, q11, [x0, #272]",
    "    stp q12, q13, [x0, #304]",
    "    stp q14, q15, [x0, #336]",
    "    stp q16, q17, [x0, #368]",
    "    stp q18, q19, [x0, #400]",
    "    stp q20, q21, [x0, #432]",
    "    stp q22, q23, [x0, #464]",
    "    stp q24, q25, [x0, #496]",
    "    stp q26, q27, [x0, #528]",
    "    stp q28, q29, [x0, #560]",
    "    stp q30, q31, [x0, #592]",
    "    mrs x2, fpcr",
    "    str x2,       [x0, #624]",
    "    mrs x2, fpsr",
    "    str x2,       [x0, #632]",
    // S19 切换护栏（Scheduler v2.0 Wave 0）：prev 末寄存器落盘后立即以
    // Release 语义清零 prev_on_cpu（x3 非空时），保证对核只有在 prev 完整
    // 保存上下文且永不再触碰 prev 栈/TCB 之后才能认领它。
    "    cbz x3, 9f",
    "    stlrb wzr, [x3]",
    "9:",
    "    ldp x19, x20, [x1, #0]",
    "    ldp x21, x22, [x1, #16]",
    "    ldp x23, x24, [x1, #32]",
    "    ldp x25, x26, [x1, #48]",
    "    ldp x27, x28, [x1, #64]",
    "    ldr x29,      [x1, #80]",
    "    ldr x30,      [x1, #88]",   // 新 lr：首切时=trampoline
    "    ldr x2,       [x1, #96]",
    "    mov sp, x2",                // 切到新任务的内核栈
    "    ldr x2,       [x1, #104]",
    "    msr tpidr_el0, x2",         // 恢复新任务自己的 TLS 基址（新任务=0）
    // ---- FPSIMD 全量恢复（GUI-0）：载入新任务自己的 q0..q31 + FPCR/FPSR。
    "    ldp q0,  q1,  [x1, #112]",
    "    ldp q2,  q3,  [x1, #144]",
    "    ldp q4,  q5,  [x1, #176]",
    "    ldp q6,  q7,  [x1, #208]",
    "    ldp q8,  q9,  [x1, #240]",
    "    ldp q10, q11, [x1, #272]",
    "    ldp q12, q13, [x1, #304]",
    "    ldp q14, q15, [x1, #336]",
    "    ldp q16, q17, [x1, #368]",
    "    ldp q18, q19, [x1, #400]",
    "    ldp q20, q21, [x1, #432]",
    "    ldp q22, q23, [x1, #464]",
    "    ldp q24, q25, [x1, #496]",
    "    ldp q26, q27, [x1, #528]",
    "    ldp q28, q29, [x1, #560]",
    "    ldp q30, q31, [x1, #592]",
    "    ldr x2,       [x1, #624]",
    "    msr fpcr, x2",
    "    ldr x2,       [x1, #632]",
    "    msr fpsr, x2",
    "    ret",                       // 首切：跳 task_entry_trampoline；否则回新任务上次切出处
    ".size switch_full, . - switch_full",
);

global_asm!(
    ".text",
    ".globl switch_no_fp",
    ".type switch_no_fp,%function",
    "switch_no_fp:",
    // P3-5 快路径（X6 裁决书）：双方 fp_needed=false 的切换专用——只存/取
    // GPR+SP+TPIDR，跳过 q0..q31+FPCR/FPSR 的 528B 拷贝（省 ~130cy）。本单元
    // **不含任何 FP 指令**（无需 `.arch` 重开——快路径自身即守 SIMD-free 合同）；
    // FP 寄存器原样跨切换保留（残值无人认领：false 档 = 内核任务，合同保证
    // 不读 FP 面）。GPR/SP/TPIDR 段与 switch_full 逐指令相同——两路径唯一
    // 分岔 = FP 段在/不在。x0/x1/x2/x3 角色同 switch_full。
    "    mov x3, x2",
    "    stp x19, x20, [x0, #0]",
    "    stp x21, x22, [x0, #16]",
    "    stp x23, x24, [x0, #32]",
    "    stp x25, x26, [x0, #48]",
    "    stp x27, x28, [x0, #64]",
    "    str x29,      [x0, #80]",   // r[10]=x29（fp）
    "    str x30,      [x0, #88]",   // lr
    "    mov x2, sp",
    "    str x2,       [x0, #96]",   // sp
    "    mrs x2, tpidr_el0",
    "    str x2,       [x0, #104]",  // tpidr_el0（每任务 TLS 基址——先存 prev 再动寄存器）
    // S19 切换护栏（Scheduler v2.0 Wave 0）：同 switch_full，prev 末寄存器
    // 落盘后以 Release 语义清零 prev_on_cpu（x3 非空时）。
    "    cbz x3, 9f",
    "    stlrb wzr, [x3]",
    "9:",
    "    ldp x19, x20, [x1, #0]",
    "    ldp x21, x22, [x1, #16]",
    "    ldp x23, x24, [x1, #32]",
    "    ldp x25, x26, [x1, #48]",
    "    ldp x27, x28, [x1, #64]",
    "    ldr x29,      [x1, #80]",
    "    ldr x30,      [x1, #88]",   // 新 lr：首切时=trampoline
    "    ldr x2,       [x1, #96]",
    "    mov sp, x2",                // 切到新任务的内核栈
    "    ldr x2,       [x1, #104]",
    "    msr tpidr_el0, x2",         // 恢复新任务自己的 TLS 基址（新任务=0）
    "    ret",                       // 首切：跳 task_entry_trampoline；否则回新任务上次切出处
    ".size switch_no_fp, . - switch_no_fp",
);

global_asm!(
    ".text",
    ".globl task_entry_trampoline",
    ".type task_entry_trampoline,%function",
    "task_entry_trampoline:",
    // 首切钩子（`FIRST_RUN_HOOK` 槽，lib.rs）：新任务起步第一件事——槽非空即经
    // C-ABI 调一次（现役注册件 = sched 的离场槽冲刷；新任务首切不经过任何切换
    // 返回点，没有这一处，本核上一枚离场任务要滞留到下一次恢复点）。x16/x17 是
    // 调用间可毁的 IP 寄存器；x19/x20（entry/arg）是被调方保存寄存器。全程 IRQ
    // 屏蔽（钩子合同）。五条指令与其后三条的编码由 ktest `test_first_run_hook_pin`
    // 钉住。
    "    adrp x16, FIRST_RUN_HOOK",
    "    add x16, x16, :lo12:FIRST_RUN_HOOK",
    "    ldr x16, [x16]",
    "    cbz x16, 1f",
    "    blr x16",
    "1:",
    // 首次 switch 进新任务：x19=entry、x20=arg（由 new_kernel 设）。
    // 把 arg 移到 x0（C-ABI 第一参），blr 调 entry。entry 须 `-> !`；
    // 若误返回，落到 task_exited_trap（halt）——Step 1 乒乓 fn 切回前不会返回。
    "    mov x0, x20",
    // 新任务起步即解蔽 IRQ：首次 switch 经 `ret` 进此 trampoline（非 eret），继承了
    // switch 时刻的 `PSTATE.I=1`（yield_now/IRQ 路径都先屏蔽）。不在此解蔽 → 新任务
    // 永跑在屏蔽态（如 Step 5 忙循环任务收不到 timer tick）。**不违 Bug 2 不变式**：
    // switch 本身仍在 `PSTATE.I=1` 完成；解蔽发生在 switch 之后的 trampoline 里。
    "    msr daifclr, #2",
    "    blr x19",
    "    bl task_exited_trap",
    ".size task_entry_trampoline, . - task_entry_trampoline",
    // 末标号导出：[`task_entry_trampoline_code`] 跨 CGU 取址（同下方用户蹦床）。
    ".globl task_entry_trampoline_end",
    "task_entry_trampoline_end:",
);

global_asm!(
    ".text",
    ".globl user_entry_trampoline",
    ".type user_entry_trampoline,%function",
    "user_entry_trampoline:",
    // 首次 switch 进新用户任务：x19=entry_va、x20=arg、x21=sp0_va、x22=arg1
    //（new_user 设；arg1 = boot env 旗标，trampoline 落 x1——06 号修窗件 1 后半）。
    // **全程不解蔽 IRQ**（run9 定谳）：switch 合同保证入口 PSTATE.I=1，EL0 的
    // DAIF 由 SPSR_EL1=0 给出——eret 落地即解蔽可抢占（向量 0x480），EL1 侧
    // 无需也不得提前 daifclr。旧序先 daifclr 再写 ELR/SPSR，`msr elr_el1` 与
    // `eret` 退役之间开 IRQ 窗：IRQ 入口把 ELR_EL1 覆写为本 trampoline 内返回
    // 地址，handler 归返后续行 `msr spsr_el1,0` + eret 便以 SPSR=0 落 EL0 执行
    // trampoline 特权指令（EC=0 杀任务——CPU0 派发径因 rearm-before-EOIR 的
    // 「整片无 CNTV」不变式侥幸免疫，副核 park 派发在 deadline 到点态 unmask
    // 即刻吃 IRQ 近确定性命中；判例详雷册 §A）。屏蔽态写 ELR/SPSR 后 eret
    // 原子落地，窗口消灭。
    // 首切钩子（`FIRST_RUN_HOOK` 槽，lib.rs；同 `task_entry_trampoline`）：在
    // 任何寄存器装填之前调——x0..x18 与 x30 由钩子返回后照常装填或清零，x19..x26
    // 是被调方保存寄存器。全程 IRQ 屏蔽。
    "    adrp x16, FIRST_RUN_HOOK",
    "    add x16, x16, :lo12:FIRST_RUN_HOOK",
    "    ldr x16, [x16]",
    "    cbz x16, 1f",
    "    blr x16",
    "1:",
    "    mov x0, x20",           // 用户入口第一参（eret 不动 GP 寄存器）
    "    mov x1, x22",           // 用户入口第二参（boot env 旗标——06 号修窗件 1 后半；单参消费者恒 0）
    "    mov x2, x23",           // TLS vaddr（装载侧协议 2026-11-22——x2..x5 四元组）
    "    mov x3, x24",           // TLS filesz（哨兵 = filesz==0 && memsz==0）
    "    mov x4, x25",           // TLS memsz
    "    mov x5, x26",           // TLS align
    // K2 入口寄存器洁净（2026-11-24）：eret 前 x6..x18 与 x30 清零，x0..x5 保持
    // arg、flags 与 TLS 四元组，x19..x26 参向量不动。switch 之后这 14 个寄存器
    // 是切换前上下文的残值（内核地址、Task 指针或前任任务留下的值；x30 = 本
    // trampoline 的 EL1 地址），而 eret 不动 GP 寄存器，不清即原样带进 EL0。
    // 清零指令必须在屏蔽态执行（本段全程 PSTATE.I=1，见上），且不得夹在
    // `msr elr_el1` 与 `eret` 之间——故置于 x0..x5 装填之后、首个 msr 之前。
    // x27/x28/x29 不加指令：出生即 0（TaskContext::ZERO + switch 的 ldp/ldr 装填）。
    "    mov x6, xzr",           // K2：x6..x18 与 x30 清零（见上）
    "    mov x7, xzr",
    "    mov x8, xzr",
    "    mov x9, xzr",
    "    mov x10, xzr",
    "    mov x11, xzr",
    "    mov x12, xzr",
    "    mov x13, xzr",
    "    mov x14, xzr",
    "    mov x15, xzr",
    "    mov x16, xzr",
    "    mov x17, xzr",
    "    mov x18, xzr",
    "    mov x30, xzr",          // 入口误返回 → ret 到 0（页 0 留 NULL 保卫）：照样被杀，dump 里 PC 不再是内核地址
    "    msr sp_el0, x21",       // 用户栈顶
    "    msr elr_el1, x19",      // 用户入口 PC
    "    msr spsr_el1, xzr",     // EL0t、DAIF 全解蔽
    "    eret",                  // 降 EL0，跳 entry(arg)；不归——任务死走 kill 路径
    ".size user_entry_trampoline, . - user_entry_trampoline",
    // 末标号导出：[`user_entry_trampoline_code`] 跨 CGU 取址（非 globl 时是
    // 局部符号，链得上只因与取址方同处一个 CGU——LTO 划分一变即断链）。
    ".globl user_entry_trampoline_end",
    "user_entry_trampoline_end:",
);

/// [`user_entry_trampoline`] 机器码的只读视图（ktest 结构钉用——断言入口
/// 清零指令在位）。长度由上方汇编的末标号界定。
pub fn user_entry_trampoline_code() -> &'static [u8] {
    // SAFETY: 两个符号都由本文件的 global_asm! 定义，同处 .text 且末标号在
    // 后；只读定长代码，切片全程有效。
    unsafe {
        let begin = user_entry_trampoline as *const u8;
        let len = (core::ptr::addr_of!(user_entry_trampoline_end) as *const u8)
            .offset_from(begin);
        core::slice::from_raw_parts(begin, len as usize)
    }
}

/// [`task_entry_trampoline`] 机器码的只读视图（ktest 结构钉用——断言首切钩子
/// 调用序列与其后三条指令在位）。长度由上方汇编的末标号界定。
pub fn task_entry_trampoline_code() -> &'static [u8] {
    // SAFETY: 两个符号都由本文件的 global_asm! 定义，同处 .text 且末标号在
    // 后；只读定长代码，切片全程有效。
    unsafe {
        let begin = task_entry_trampoline as *const u8;
        let len = (core::ptr::addr_of!(task_entry_trampoline_end) as *const u8)
            .offset_from(begin);
        core::slice::from_raw_parts(begin, len as usize)
    }
}

extern "C" {
    fn switch_full(prev: *mut TaskContext, next: *const TaskContext, prev_on_cpu: *const u8);
    fn switch_no_fp(prev: *mut TaskContext, next: *const TaskContext, prev_on_cpu: *const u8);
    fn task_entry_trampoline();
    fn user_entry_trampoline();
    /// 蹦床末标号（长度界——[`user_entry_trampoline_code`] 用）。
    #[allow(non_upper_case_globals)]
    static user_entry_trampoline_end: u8;
    /// 内核任务蹦床末标号（长度界——[`task_entry_trampoline_code`] 用）。
    #[allow(non_upper_case_globals)]
    static task_entry_trampoline_end: u8;
}

// 编译期校 AtomicBool 单字节布局与 asm `stlrb wzr, [x3]` 严格一致。
const _: () = assert!(core::mem::size_of::<core::sync::atomic::AtomicBool>() == 1);

/// 切换出去并在 `prev` 末寄存器落盘后立即以 Release 语义释放 `prev_on_cpu`
/// （S19 切换护栏，Scheduler v2.0 Wave 0）：把**当前** callee-saved+sp（必要时含
/// FPSIMD 面）存入 `*prev`，若 `prev_on_cpu` 非空则执行 `stlrb wzr, [prev_on_cpu]`
/// 清零之，然后载入 `*next` 并 `ret` 进它。
///
/// P3-5 分诊（X6 裁决书）：双方 `fp_needed` 皆 false → [`switch_no_fp`] 快路径
/// （跳过 q0..q31+FPCR/FPSR 的 528B 拷贝，省 ~130cy）；任一侧 true →
/// [`switch_full`] 全量（现行为）。安全性：false 档 = 内核任务，SIMD-free 合同
/// 保证其永不读 FP 面（寄存器残值串味无受体）；true 档（EL0 用户/显式 FP
/// 消费者）任一侧在场即全量，其 FP 态必被保存/恢复。
///
/// # Safety
/// - 调用方保证 `PSTATE.I == 1`（IRQ 屏蔽）：IRQ 路径硬件自动屏蔽；协作路径须
///   `disable_irq`/`enable_irq` 包络（Bug 2）。否则 IRQ 打进 switch 中途会损坏状态。
/// - `prev`/`next` 须有效、可解引用、且不别名。
/// - `prev_on_cpu` 须为空指针，或指向有效且可原子写入的 `prev` 所属 `AtomicBool`。
#[inline]
pub unsafe fn context_switch_release(
    prev: *mut TaskContext,
    next: *const TaskContext,
    prev_on_cpu: *const core::sync::atomic::AtomicBool,
) {
    let prev_on_cpu_u8 = prev_on_cpu as *const u8;
    // SAFETY：调用方合同（PSTATE.I==1、指针有效不别名、prev_on_cpu 为空或指向
    // 有效 AtomicBool）见上；两 asm 桩同合同。
    if !(*prev).fp_needed && !(*next).fp_needed {
        unsafe { switch_no_fp(prev, next, prev_on_cpu_u8) } // 快路径——省 ~130cy
    } else {
        unsafe { switch_full(prev, next, prev_on_cpu_u8) } // 全量——保 FP 状态
    }
}

/// 切换出去：把**当前** callee-saved+sp（必要时含 FPSIMD 面）存入 `*prev`，
/// 载入 `*next` 并 `ret` 进它（转发到 [`context_switch_release`]，不写 `on_cpu`）。
///
/// # Safety
/// - 调用方保证 `PSTATE.I == 1`（IRQ 屏蔽）：IRQ 路径硬件自动屏蔽；协作路径须
///   `disable_irq`/`enable_irq` 包络（Bug 2）。否则 IRQ 打进 switch 中途会损坏状态。
/// - `prev`/`next` 须有效、可解引用、且不别名。
#[inline]
pub unsafe fn context_switch(prev: *mut TaskContext, next: *const TaskContext) {
    // SAFETY：同 `context_switch_release`（`prev_on_cpu` 为 null，asm 侧跳过 `stlrb`）。
    unsafe { context_switch_release(prev, next, core::ptr::null()) }
}

/// 任务入口误返回的兜底（asm `bl` 调）。正常任务 `-> !`（loop 或 exit 原语），
/// 到这里即 bug → 打印后 halt（Phase 2a 无可回的调度者，先停）。
#[no_mangle]
pub extern "C" fn task_exited_trap() -> ! {
    crate::uart_puts(b"\n!! task returned from entry (bug) -> halt\n");
    crate::halt();
}
