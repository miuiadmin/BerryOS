//! S-1 副核 bring-up 基建（`SMP设计草案.md` §3.2 十项 + §4 S-1 行）。
//!
//! 主核侧 [`smp_bringup`]：PSCI `CPU_ON`（S-0 钉板：HVC conduit、
//! fnid `0xC400_0003`、target MPIDR Aff0=1、entry PA、context_id）拉起副核
//! → CNTVCT 截止帽轮询心跳（状态谓词非竞速，4-5a 纪律）→ dump 副核自报
//! → release（store → dsb sy → sev 门铃序）→ 等 hb2 → `SMP ok ncores=2`。
//!
//! 副核路径 `secondary_entry`（global_asm 落 `.text.boot` 低半 VMA==PA——
//! entry PA 直填符号裸值），§3.2 十项：
//! ①入口 EL 分流：EL2 → 复刻 boot.rs 降级段（elr 落回本函数 EL1 续行）；
//!   EL1 直达（默认机型 PSCI 入口）；EL3 不预期 → 直入 park；
//! ②不清 .bss（主核 boot 已清一次——副核再清 = 扬主核状态）；
//! ③`bl enable_mmu`（表 = 主核所建只读消费；TTBR0/1/SCTLR/TCR/MAIR 皆
//!   per-CPU 寄存器，值全核同构）；
//! ④VBAR_EL1 ← 同一向量表（`__vectors` 高半 VMA − 基址 = PA；CPU1 身份
//!   TTBR0 常活，PA 向量开 MMU 前后皆有效）；
//! ⑤CPACR_EL1.FPEN=0b11（同 boot.rs——消 reset 依赖）；
//! ⑥GIC per-CPU：只动本核 GICC（banked）PMR=0xff + CTLR=1——**绝不碰
//!   GICD**（全局；副核重跑 gic::init 的 GICD_CTLR=0 会清光 CPU0 中断）；
//! ⑦SP 从一开始就独占逻辑核栈，开 MMU 后从物理地址换成同槽高半地址；
//! ⑧稳态 park = `wfi` 真睡（TCG 实证 wfe=立即返回的 hint 忙转——副核
//!   忙转会拖主核 ~40% 吞吐，S-0 B 相对照）；
//! ⑨CNTKCTL_EL1.EL0VCTEN 自开（per-CPU 复位 0——主核开过不影响副核）；
//! ⑩TPIDR_EL1 = 副核 per-CPU块地址（`.bss` 高半；S-3 per-CPU 区的种子）。
//!
//! 启动输出由主核独占；迟到的副核也不向 UART 插入字符。
//!
//! 纪律：asm 只用 movz/movk/ldr=（无 ADRP——2b-1 双向坑）；高半取低半
//! 符号地址越 ±4GB，入口 PA 经链接脚本 `.rodata` 指针字 `__smp_sec_entry`
//! 间接递送（唯一已验证解法，S-0 probe A/B/C 三相实证）；报告区/心跳区
//! 全在高半 `.bss`（主核 boot 清一次；副核经 PA = VMA − KERNEL_VA_BASE 写）。
//!
//! S-1 盒子边界：无 KERN_LOCK（S-2）、无 per-CPU runqueue/IPI（S-3）、
//! console/RX 钉 CPU0（SPI_ROUTES target=0x01）、副核稳态零 UART 写。

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};

use crate::{uart_put_dec, uart_put_hex64, uart_puts};

/// 副核自报字段（asm 偏移 ×8 与此结构逐字段对应；编译期钉板见下方 const 断言）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SmpReport {
    pub entry_el: u64,  // 入口 CurrentEL>>2（默认机型 1 / virtualization=on 2——实测面）
    pub mpidr: u64,     // 入口 MPIDR_EL1 原始值（期望 0x8000_0001：U 位 + Aff0=1）
    pub x0: u64,        // PSCI context_id 回显（S-0 钉板：x0 递送、x1..x3=0）
    pub x1: u64,
    pub x2: u64,
    pub x3: u64,
    pub cntkctl0: u64,  // CNTKCTL 复位读（per-core 证据：主核已开 bit1，副核应为 0）
    pub cntkctl1: u64,  // 自开 EL0VCTEN 后读回（期望 bit1=1）
    pub cntv_ctl: u64,  // CNTV_CTL（期望 0=屏蔽——副核无定时器源）
    pub cntvct: u64,    // CNTVCT 直读（全局计数器）
    pub cntfrq: u64,    // CNTFRQ（期望 62.5MHz=0x3B9ACA0）
    pub gicc_ctlr: u64, // 本核 GICC CTLR 使能前复位读（期望 0）
    pub gicc_pmr: u64,  // PMR 写 0xff 后读回
    pub gicc_iar: u64,  // IAR（期望 0x3ff spurious——无 routed 源）
    pub itgt33: u64,    // GICD ITARGETSR[33]（期望 0x01=主核 SPI_ROUTES 所写路由证据）
    pub tpidr: u64,     // TPIDR_EL1 ← per-CPU 块地址写读
}

const fn zero_report() -> SmpReport {
    SmpReport {
        entry_el: 0, mpidr: 0, x0: 0, x1: 0, x2: 0, x3: 0,
        cntkctl0: 0, cntkctl1: 0, cntv_ctl: 0, cntvct: 0, cntfrq: 0,
        gicc_ctlr: 0, gicc_pmr: 0, gicc_iar: 0, itgt33: 0, tpidr: 0,
    }
}

// 编译期钉板：asm 字段偏移 ×8 与结构布局一致（C-2a Stat 布局案立法——同尺寸
// 不同字段序是最阴的静默错，钉全不钉零头）。
const _: () = assert!(core::mem::size_of::<SmpReport>() == 16 * 8);
const _: () = assert!(core::mem::offset_of!(SmpReport, entry_el) == 0);
const _: () = assert!(core::mem::offset_of!(SmpReport, mpidr) == 8);
const _: () = assert!(core::mem::offset_of!(SmpReport, x0) == 16);
const _: () = assert!(core::mem::offset_of!(SmpReport, x1) == 24);
const _: () = assert!(core::mem::offset_of!(SmpReport, x2) == 32);
const _: () = assert!(core::mem::offset_of!(SmpReport, x3) == 40);
const _: () = assert!(core::mem::offset_of!(SmpReport, cntkctl0) == 48);
const _: () = assert!(core::mem::offset_of!(SmpReport, cntkctl1) == 56);
const _: () = assert!(core::mem::offset_of!(SmpReport, cntv_ctl) == 64);
const _: () = assert!(core::mem::offset_of!(SmpReport, cntvct) == 72);
const _: () = assert!(core::mem::offset_of!(SmpReport, cntfrq) == 80);
const _: () = assert!(core::mem::offset_of!(SmpReport, gicc_ctlr) == 88);
const _: () = assert!(core::mem::offset_of!(SmpReport, gicc_pmr) == 96);
const _: () = assert!(core::mem::offset_of!(SmpReport, gicc_iar) == 104);
const _: () = assert!(core::mem::offset_of!(SmpReport, itgt33) == 112);
const _: () = assert!(core::mem::offset_of!(SmpReport, tpidr) == 120);

/// 每核独占 128B 报告，先经 PA 写再经高半补齐。只有 HB1 Acquire 后才可读。
#[no_mangle]
pub static mut SMP_SEC_REPORT: [SmpReport; MAX_CPUS_V2] = [zero_report(); MAX_CPUS_V2];

/// 心跳 1：副核十项初始化全走完、入 park 前（主核见此才解除静默开始打印）。
/// Wave 2BE 起按核分槽——多核 bring-up 各自心跳，互不覆写。
#[no_mangle]
pub static SMP_HB1: [AtomicU64; MAX_CPUS_V2] = [const { AtomicU64::new(0) }; MAX_CPUS_V2];
/// 心跳 2：副核收到 release、离开 wfe 邮箱后（握手闭环）。
/// Wave 2BE 起按核分槽——多核 bring-up 各自闭环，互不覆写。
#[no_mangle]
pub static SMP_HB2: [AtomicU64; MAX_CPUS_V2] = [const { AtomicU64::new(0) }; MAX_CPUS_V2];
/// release 邮箱（主核 store→dsb sy→sev 门铃序；副核查条件→wfe→醒来重查
/// 与之配套才构成丢唤醒免疫——store 全局可见性先于事件投递由 DSB 保证，
/// 见 `smp_bringup` release 段注）。Wave 2BE 起按核分槽。
#[no_mangle]
pub static SMP_RELEASE: [AtomicU64; MAX_CPUS_V2] = [const { AtomicU64::new(0) }; MAX_CPUS_V2];
/// wfe 返回计数（诊断面：TCG wfe=hint 立返 → 此值高；真机应为小值）。
/// Wave 2BE 起按核分槽。
#[no_mangle]
pub static SMP_SEC_SPINS: [AtomicU64; MAX_CPUS_V2] = [const { AtomicU64::new(0) }; MAX_CPUS_V2];

/// per-CPU 块（副核 §3.2 ⑩ / 主核 S-2 前置件 2）：TPIDR_EL1 钉本核块地址
/// ——S-3 起扩为真 per-CPU 区（runqueue/current 指针等）。64 对齐（cache 行
/// 口径预留）。S-2 起首个真字段 = `last_vct`（A11：RR.tick 周期数记账基准
/// per-CPU 化——双 tick 结构性必须：两核共享全局时每核只对「自对方核上次
/// tick 以来的增量」扣减 = slice 约半速不确定燃烧，§3.4 红线；本核只写本核块）。
#[repr(C, align(64))]
pub struct SmpCpu {
    pub cpu: u64,        // 逻辑核号（主核=0 / 副核=1）
    pub mpidr: u64,      // 入口 MPIDR 原始值
    pub present: u64,    // 主核恒 1；副核 = bring-up 心跳闭环（hb2 后置）
    pub last_vct: u64,   // RR.tick 记账基准（A11 per-CPU——本核独占写）
    pub current: AtomicU64, // 本核 Release 发布，跨核 ACK 用 Acquire；0 = park
    pub el0_ticks: u64,  // PAR 金丝雀：tick 采样时 CURRENT 为 EL0 用户任务的计数
    pub last_task: u64,  // PAR 见证：tick 采样时本核当前任务（0 = 非 EL0 清钉）
    pub par_witness: u64, // PAR 粘性 witness（仅 CPU0 块有意义，见 par_sample）
    /// 本核 on_irq_tick 总计数（诊断面：PAR absent 时区分「tick 没响」vs
    /// 「tick 响了但派发不出」——与 el0_ticks 不同，park/内核态 tick 也计）。
    pub ticks: u64,
    /// 本核 tick **入口**计数（klock_acquire 之前——诊断面：ticks_pre 涨而
    /// ticks 不涨 = 卡锁；两者同冻 = CNTV/IRQ 链死。S-2b 排障期）。
    pub ticks_pre: u64,
    /// 本核 park 派发计数（on_irq_tick cur==null 出选真任务的次数——
    /// c1 恒 0 时证「派发发生过但任务没活到下个 tick」。S-2b 排障期）。
    pub disp_cnt: u64,
    /// 本核上下文切换计数（S-5a per-CPU 统计——`SWITCHES` 全局原子的分核
    /// 面；sched 切换位点调 [`note_switch_cpu`]，本核独占写）。soak-smp 心跳
    /// 侧 sw0/sw1 各自严格递增 = 双核各自调度活（全局计数盖不住对核冻死）。
    pub sw_cnt: u64,
    /// 本核 park 入口计数（S-5a——idle_loop None 臂/secondary_main park 尾
    /// 调 [`note_park_cpu`]）。soak 双核满载证明：满载核 park 停增（深 park
    /// 窗无醒源）；心跳侧 idle 增量有界帽 = 满载谓词（`测试策略.md` idle
    /// residency 常设义务的最低限度兑现）。
    pub park_cnt: u64,
    /// 本核抢占禁用计数（G3-1a——P-A 抢占点加密基座）：>0 = 禁切窗（第三窗，
    /// SVC 主体无锁段/长循环段；语义等价今日 IRQ 屏蔽窗的「非零即禁」）。本核
    /// 独占写（禁切窗只在本核开合）；读点 = 切换原语入口配平断言 + 检查点探峰
    /// （g3-1b 起）。零行为变更步：g3-1a 落位后恒 0（无人 inc），g3-1c 域解蔽
    /// 才有真消费者。AtomicU64（f4 m3 修复批）：g3-1c 起窗口在 IRQ 解蔽态开合，
    /// 非原子 RMW 会被 tick 撕裂（读/写之间打断 = tick 见旧值判可切）——原子
    /// 类型同尺寸 8B，偏移 104/尺寸断言不动。
    pub preempt_count: AtomicU64,
    /// G3-3 lockdep per-CPU 持有链（尾插第四组）：类号栈（物理取序记录，
    /// [`crate::lockdep`] 独用——feature `lockdep` 关时无人读写，字段常零）。
    /// 本核独占：一切取放点恒在 IRQ 屏蔽窗（雷 2 纪律）⇒ 无原子需求。
    pub lockdep_chain: [u8; crate::lockdep::DEPTH_MAX],
    /// 链深（栈顶位）。
    pub lockdep_depth: u8,
    /// IRQ 地板（`exception_irq` 入口深度快照——跨流分层，lockdep 模块头）。
    pub lockdep_floor: u8,
    /// dispatch 尾合并闩（W3-Q108；03 号分派审计机会一 1b + 机会五 5a 同刀）：
    /// TLB shootdown 等待闩与 ASID 回卷 quiesce 闩的 per-CPU 单字合并面——
    /// 两闩旧形态各为全局数组一格（`tlbshoot::PENDING`/`ROLL_PENDING`），
    /// dispatch 尾每号各付一次 MRS tpidr 追链 + 一次闩数组 Acquire 读；合并
    /// 后尾查一次 TPIDR → 单 load 本字全零直返。bit0 = TLB shootdown 闩、
    /// bit1 = ASID 回卷 quiesce 闩。本核独占写（置位点 broadcast/
    /// roll_quiesce_arm 与消费点 sched_exit_check/roll_quiesce_check 恒同核
    /// ——跨核 SGI 只走 ACKS 回执计数，不触本字）；原子口径 = 与旧闩一致
    /// （Release 置 / Acquire 读，见 tlbshoot.rs 迁移注）。
    pub exit_latch: AtomicU8,
}

const fn zero_cpu() -> SmpCpu {
    SmpCpu {
        cpu: 0,
        mpidr: 0,
        present: 0,
        last_vct: 0,
        current: AtomicU64::new(0),
        el0_ticks: 0,
        last_task: 0,
        par_witness: 0,
        ticks: 0,
        ticks_pre: 0,
        disp_cnt: 0,
        sw_cnt: 0,
        park_cnt: 0,
        preempt_count: AtomicU64::new(0),
        lockdep_chain: [0; crate::lockdep::DEPTH_MAX],
        lockdep_depth: 0,
        lockdep_floor: 0,
        exit_latch: AtomicU8::new(0),
    }
}

// 编译期钉板：secondary_entry asm 硬编码偏移（cpu@[x24]、mpidr@[x24,#8]、
// present 兼容槽偏移 16）与结构布局一致——SmpReport 同款纪律（钉全不钉零头）。
// 本块是 S-3 per-CPU 区的种子，重排/插字段要到 S-3 才有消费者显形，
// 编译期先拦（C-2a Stat 布局案：同尺寸不同字段序 = 最阴的静默错）。
const _: () = assert!(core::mem::size_of::<SmpCpu>() == 128); // ticks@64 起第二 cache 行
const _: () = assert!(core::mem::offset_of!(SmpCpu, cpu) == 0);
const _: () = assert!(core::mem::offset_of!(SmpCpu, mpidr) == 8);
const _: () = assert!(core::mem::offset_of!(SmpCpu, present) == 16);
const _: () = assert!(core::mem::offset_of!(SmpCpu, last_vct) == 24);
const _: () = assert!(core::mem::offset_of!(SmpCpu, current) == 32);
const _: () = assert!(core::mem::offset_of!(SmpCpu, el0_ticks) == 40);
const _: () = assert!(core::mem::offset_of!(SmpCpu, last_task) == 48);
const _: () = assert!(core::mem::offset_of!(SmpCpu, par_witness) == 56);
const _: () = assert!(core::mem::offset_of!(SmpCpu, ticks) == 64);
const _: () = assert!(core::mem::offset_of!(SmpCpu, ticks_pre) == 72);
const _: () = assert!(core::mem::offset_of!(SmpCpu, disp_cnt) == 80);
// S-5a 尾插两字段（sw_cnt@88/park_cnt@96）：逻辑尺寸 104 仍向上取整 128
// （align 64）——size 断言不变；asm 只钉 0/8/16 三偏移，不受尾插影响。
const _: () = assert!(core::mem::offset_of!(SmpCpu, sw_cnt) == 88);
const _: () = assert!(core::mem::offset_of!(SmpCpu, park_cnt) == 96);
// G3-1a 尾插第三字段（preempt_count@104）：同 S-5a 尾插纪律——逻辑尺寸 112
// 仍 ≤ 128 帽，size 断言不变、asm 不受影响。
const _: () = assert!(core::mem::offset_of!(SmpCpu, preempt_count) == 104);
// G3-3 尾插第四组（lockdep_chain@112 / depth@124 / floor@125）：g3-3c 抬
// DEPTH_MAX 8→12（PT/ASID 入检测域留裕），逻辑尺寸 126 仍 ≤ 128 帽
// （align 64）——size 断言不变、asm 只钉 0/8/16 不受影响。
const _: () = assert!(core::mem::offset_of!(SmpCpu, lockdep_chain) == 112);
const _: () = assert!(core::mem::offset_of!(SmpCpu, lockdep_depth) == 124);
const _: () = assert!(core::mem::offset_of!(SmpCpu, lockdep_floor) == 125);
// W3-Q108 尾插第五字段（exit_latch@126）：同尾插纪律——逻辑尺寸 127 仍
// ≤ 128 帽（align 64），size 断言不变、asm 只钉 0/8/16 不受影响。
const _: () = assert!(core::mem::offset_of!(SmpCpu, exit_latch) == 126);

/// per-CPU 块全域槽（Wave 2AZ 起升 16——`MAX_CPUS_V2` 单源；TPIDR_EL1 由
/// `cpu0_init` / `secondary_entry` asm ⑩ 自钉到本核槽）。
#[no_mangle]
pub static mut SMP_CPUS: [SmpCpu; MAX_CPUS_V2] = [const { zero_cpu() }; MAX_CPUS_V2];

/// 主核自钉 per-CPU 块：boot DAIF 屏蔽尾窗、`arm_slice`/`enable_irq` 前调用
///（首 tick 前必达）。副核同款动作在 secondary_entry asm ⑩——各核各自
/// TPIDR_EL1 钉各自槽（Wave 2AZ/2CC 起全域 32 槽）。
pub fn cpu0_init() {
    let mpidr: u64;
    // SAFETY: 只读系统寄存器；boot 单线程窗。
    unsafe {
        asm!("mrs {}, mpidr_el1", out(reg) mpidr);
        let p: *mut SmpCpu = &raw mut SMP_CPUS[0];
        (*p).cpu = 0;
        (*p).mpidr = mpidr;
        (*p).present = 1; // 主核恒在场（无 bring-up 握手）
        asm!("msr tpidr_el1, {0}", in(reg) p as u64);
        asm!("isb");
    }
}

/// 本核 LAST_VCT 槽（A11/前置件 2）：TPIDR_EL1 → `SmpCpu.last_vct`。返回
/// 裸指针由调用方 volatile 读写（IRQ 热路径零包装）；None = TPIDR_EL1 未装
///（cpu0_init 前防御窗——RR.tick 实际不可达此态）——调用方回落自有全局。
pub fn last_vct_slot() -> Option<*mut u64> {
    let base: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) base) };
    if base == 0 {
        return None;
    }
    // SAFETY: 非零即本核钉入的 SmpCpu 地址（cpu0_init / secondary_entry ⑩）；
    // last_vct 字段本核独占（tick 锁窗内单写者）。
    Some(unsafe { core::ptr::addr_of_mut!((*(base as *mut SmpCpu)).last_vct) })
}

/// 本核 CURRENT 槽（S-2b）：TPIDR_EL1 → `SmpCpu.current`——CURRENT per-CPU
/// 访问器的存储面（sched 侧 current_task/set_current 经此读写；null = 副核
/// park 态空态契约）。None = TPIDR_EL1 未装（cpu0_init/ktest 前防御窗）——
/// 调用方回落自有全局（与 last_vct_slot 同款契约）。
pub fn current_slot() -> Option<&'static AtomicU64> {
    let base: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) base) };
    if base == 0 {
        return None;
    }
    // SAFETY: 非零即开机钉入的静态 SmpCpu 地址。只借用原子字段，不借用整块。
    Some(unsafe { &*(&raw const (*(base as *const SmpCpu)).current) })
}

/// 读取指定核的 CURRENT 原始指针。副核进入 park 后为 0；CPU0 的 idle
/// 上下文仍是非零指针。仅供热插拔 owner 的排空检查使用，不构造 Task 引用。
#[inline]
pub fn cpu_current_raw(cpu: usize) -> u64 {
    if cpu >= MAX_CPUS_V2 {
        return 0;
    }
    // SAFETY: 下标已验证；启动和离线均不释放静态槽。只读指针值，不借用任务。
    unsafe { (&*(&raw const SMP_CPUS[cpu].current)).load(Ordering::Acquire) }
}

/// ktest 口：直接写指定核的 CURRENT 原始槽（[`cpu_current_raw`] 的配对写口），
/// 返回旧值供成对恢复——热插拔 ACK 样本在对核造 `CurrentActive`。只写 raw
/// 槽、不触任何调度结构；生产面 CURRENT 写点只有切换原语锁窗，本口仅供
/// ktest。越界核号忽略并返回 0。
///
/// # Safety
/// 屏蔽窗、单线程；`cpu` 的归属核此刻不在跑（ktest 对核未起，槽无并发写者）；
/// `raw` 若非零，须在恢复前保持有效且地址稳定。
pub unsafe fn cpu_current_set_raw_kt(cpu: usize, raw: u64) -> u64 {
    if cpu >= MAX_CPUS_V2 {
        return 0;
    }
    // SAFETY: 核号已检查，按上述 ktest 契约替换并返回原值。
    unsafe { (&*(&raw const SMP_CPUS[cpu].current)).swap(raw, Ordering::AcqRel) }
}

/// 抢占禁用计数的 per-CPU 存储面（sched 侧 preempt_disable/enable 经此读写；
/// m3 修复批起原子面——返回共享引用，sched 侧消费全安全代码）。
/// None = TPIDR_EL1 未装（cpu0_init/ktest 前防御窗）——调用方回落自有全局
///（与 [`current_slot`] 同款契约）。
pub fn preempt_count_slot() -> Option<&'static AtomicU64> {
    let base: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) base) };
    if base == 0 {
        return None;
    }
    // SAFETY: 非零即本核钉入的 SmpCpu 地址（boot 期钉、此后不变）；
    // preempt_count 字段本核独占写（禁切窗只在本核开合——跨核不触达）。
    Some(unsafe { &*(core::ptr::addr_of_mut!((*(base as *mut SmpCpu)).preempt_count)) })
}

/// 本核 dispatch 尾合并闩槽（W3-Q108；03 号机会一 1b/机会五 5a）：TPIDR_EL1
/// 一次追链 → `SmpCpu.exit_latch` 单字——TLB shootdown 闩（bit0）与 ASID
/// 回卷 quiesce 闩（bit1）合并读面。置位点（broadcast/roll_quiesce_arm）与
/// 消费点（sched_exit_check/roll_quiesce_check）恒同核 = 本核独占写；跨核
/// SGI 走 ACKS 回执计数不触本字。None = TPIDR_EL1 未装（cpu0_init/ktest 前
/// 防御窗）——调用方回落 false（无闩可等，与单核闩恒 0 语义一致）。
pub fn exit_latch_slot() -> Option<&'static AtomicU8> {
    let base: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) base) };
    if base == 0 {
        return None;
    }
    // SAFETY: 非零即本核钉入的 SmpCpu 地址（boot 期钉、此后不变）；
    // exit_latch 字段本核独占写（闩置位点与消费点恒同核）。
    Some(unsafe { &*(core::ptr::addr_of_mut!((*(base as *mut SmpCpu)).exit_latch)) })
}

/// 本核 LOCKDEP 槽（G3-3）：TPIDR_EL1 → `SmpCpu` 尾插链三元组（类栈首址 /
/// 深度 / 地板裸指针）。仅 [`crate::lockdep`] 消费——模块常驻编译（feature
/// 只门调用点），feature 关时链零读写零成本。本核独占写窗 = 取放点 IRQ 屏蔽
/// 窗，无原子需求。None = TPIDR_EL1 未装（ktest/极早 boot 窗）——lockdep
/// 全检跳过（覆盖缺口注记见模块头）。
pub(crate) fn lockdep_slot() -> Option<(*mut u8, *mut u8, *mut u8)> {
    let base: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) base) };
    if base == 0 {
        return None;
    }
    // SAFETY: 非零即本核钉入的 SmpCpu 地址（boot 期钉、此后不变）；使用
    // `addr_of_mut!` 逐字段投影，绝不物化整块 `&mut SmpCpu`（避免令并存的
    // `&'static AtomicU8`/`AtomicU32` 借用失效的 Rust 别名 UB）。
    let base_ptr = base as *mut SmpCpu;
    unsafe {
        Some((
            core::ptr::addr_of_mut!((*base_ptr).lockdep_chain) as *mut u8,
            core::ptr::addr_of_mut!((*base_ptr).lockdep_depth),
            core::ptr::addr_of_mut!((*base_ptr).lockdep_floor),
        ))
    }
}

/// 本核逻辑核号（S-2b）：TPIDR_EL1 未装（ktest/boot 早期窗）→ 0（CPU0）。
/// 副核 pick 过滤（pinned!=0）与 on_irq_tick 副核早退按此分诊。
pub fn cpu_id() -> usize {
    let base: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) base) };
    if base == 0 {
        return 0;
    }
    // SAFETY: 非零即本核钉入的 SmpCpu 地址；cpu 字段块建成后只读。
    unsafe { (&raw const (*(base as *mut SmpCpu)).cpu).read_volatile() as usize }
}

/// per-CPU park 上下文槽（S-2b §2.3「首派发上下文」；S-3b b-2 雷② 收口——
/// 子案 §9.5 末）：某核 park 态 wfi 被打断 → park 派发把该核栈上下文惰性
/// 存进**本核槽位**；任务侧 block/preempt 回 park = `context_switch(cur.ctx,
/// park_ctx)` 恢复同一帧 → eret 回该核统一环。非调度语义 Task：不进
/// RUNQUEUE、无 TCB、仅 TaskContext 存档（不立第二个 IDLE_TASK——A7 口径
/// 延续）。首次派发前 = ZERO 纯 sink（switch asm 写 prev 读 next，ZERO 起步
/// 安全）；「切回 park 前必有 park→task 派发」构造性保证。
///
/// S-3b b-2 起单槽真化 per-CPU `[ctx; 2]`：全局单槽形态下，CPU0 idle 若经
/// 本块派发会**覆写 CPU1 park 帧**（跨核帧灾难——雷②，从未触发：CPU0 idle
/// 旧形态结构性不达本块，wedge 比静默跨核腐坏更安全）。分诊按 cpu_id 后
/// CPU0 槽防御性在位（现调用面 block/exit 两 park 切点均 `cpu_id != 0` 臂
/// 独占；S-3c 拆锁若开 CPU0 park 面即天然就位，不再改本块）。
///
/// Wave 2AY/2CC 起槽宽 = [`MAX_CPUS_V2`]（32）——per-CPU park 帧不再被双核钉死；
/// 现役 bring-up 只有 CPU1，行为零漂移。
#[no_mangle]
pub static mut SMP_SEC_PARK_CTX: [crate::task::TaskContext; MAX_CPUS_V2] =
    [const { crate::task::TaskContext::ZERO }; MAX_CPUS_V2];

/// 本核 park ctx 槽指针（切换原语消费；block/exit 两 park 切点调用零改）。
pub fn sec_park_ctx() -> *mut crate::task::TaskContext {
    // SAFETY: static mut 槽位寻址（无并发窗——本核槽本核独占读写，跨核槽
    // 只经 KERN_LOCK 串行的切换原语触达）。
    unsafe { &raw mut SMP_SEC_PARK_CTX[cpu_id()] }
}

/// 副核早期栈与高半栈共用本核物理页，不借用主核早期栈；
/// 汇编在 HB1 之前换到本核栈，Rust 序言、探测环、IRQ 和 park 存档均在高半。
/// 用户表只共享内核高半，恢复 park 帧时不得再依赖低半映射。
/// `sec_stack_top()` 与汇编的寻址步长一致，每核独占 16 KiB。
#[repr(C, align(16))]
struct SecStackBuf([u8; 16384]);
/// Wave 0 W0-6a 实抓根修：此前声明为不可变 `static` 被编译器放进 `.rodata`，
/// 启用 EL1 W^X（`.rodata` 只读禁执行）后副核首压栈即触发硬件权限异常。
/// 改为 `static mut` 使其正确落入可写禁执行的 `.bss` 段。
#[no_mangle]
static mut SMP_SEC_STACK: [SecStackBuf; MAX_CPUS_V2] =
    [const { SecStackBuf([0; 16384]) }; MAX_CPUS_V2];
const _: () = assert!(core::mem::size_of::<SecStackBuf>() == (1 << 14));

/// 本核高半栈顶（满减栈 = 数组尾）。
pub fn sec_stack_top() -> usize {
    // SAFETY: static mut 槽位寻址（本核槽本核独占——secondary_main 入口
    // 单线程换栈窗，此后本核栈自用；跨核槽只经各自 secondary_main 独占）。
    unsafe { (&raw const SMP_SEC_STACK[cpu_id()]).addr() + 16384 }
}

// ── 刀 3-3 前置⑤·簇 refcount ──────────────────────────────────────────────────
// 每核所属簇的 CPU 掩码（kernel `platform_cpu::install` 按 DT `cpu-map` 写；0 = 无簇信息 = 单成员）。
static CLUSTER_MASK: [AtomicU32; MAX_CPUS_V2] = [const { AtomicU32::new(0) }; MAX_CPUS_V2];
// 每簇"已声明入睡"计数，按簇首核号（mask 最低位）索引。
static CLUSTER_SLEEPING: [AtomicU32; MAX_CPUS_V2] = [const { AtomicU32::new(0) }; MAX_CPUS_V2];

/// 写本核簇掩码（install 期单写者；0 = 无簇信息）。
pub fn set_cluster_mask(cpu: usize, mask: u32) {
    if cpu < MAX_CPUS_V2 {
        CLUSTER_MASK[cpu].store(mask, Ordering::Release);
    }
}

/// 本核簇掩码（0 = 无簇信息）。
pub fn cluster_mask(cpu: usize) -> u32 {
    CLUSTER_MASK.get(cpu).map_or(0, |a| a.load(Ordering::Acquire))
}

/// 本核簇的成员数（0 = 无簇信息——律里簇级一律不放行）。
pub fn cluster_members(cpu: usize) -> u32 {
    cluster_mask(cpu).count_ones()
}

/// 本核声明簇入睡（只在请求簇级 power down 时调）：计数 +1，返 true = 全员已入睡、簇级放行；
/// false = 有兄弟醒着，调用方降级核级（**此时也算入了计数**，必须配对 [`cluster_sleep_exit`]——
/// 否则兄弟永远凑不齐）。律在 `psface::cluster_level_allowed`。
pub fn cluster_sleep_enter(cpu: usize) -> bool {
    let leader = cluster_mask(cpu).trailing_zeros() as usize;
    let after = CLUSTER_SLEEPING[leader.min(MAX_CPUS_V2 - 1)].fetch_add(1, Ordering::AcqRel) + 1;
    berry_psface::cluster_level_allowed(1, after, cluster_members(cpu))
}

/// 配对退出（回来后调）：计数 −1。
pub fn cluster_sleep_exit(cpu: usize) {
    let leader = cluster_mask(cpu).trailing_zeros() as usize;
    CLUSTER_SLEEPING[leader.min(MAX_CPUS_V2 - 1)].fetch_sub(1, Ordering::AcqRel);
}

/// ktest 读面：簇首核的入睡计数。
pub fn cluster_sleeping_for_ktest(cpu: usize) -> u32 {
    let leader = cluster_mask(cpu).trailing_zeros() as usize;
    CLUSTER_SLEEPING[leader.min(MAX_CPUS_V2 - 1)].load(Ordering::Acquire)
}

/// 本核**主栈**（idle 调用链所在）的栈顶：主核 = 链接器 `__stack_top`（boot 换的高半主栈）；
/// 副核 = [`sec_stack_top`]。消费面：`psci::cpu_suspend` 包装的栈帧 clean-to-PoC 界（刀 3-3）。
pub fn cpu_stack_top() -> usize {
    extern "C" {
        static __stack_top: u8;
    }
    if cpu_id() == 0 {
        // SAFETY: 链接器定值符号，只取地址。
        unsafe { (&raw const __stack_top).addr() }
    } else {
        sec_stack_top()
    }
}

/// 副核参与门（gate，S-2a/S-2b 拆步天然缝）：置位前副核 secondary_main
/// 探测环每 slice 空转（on_irq_tick 早退、零共享触达）；置位后入正式参与
///（tick 进锁窗 pick）。主核 smp_bringup 成功后置位（Release 序，副核
/// 下次 tick 醒来生效——无 IPI 的 E0 代价，轮询免疫丢唤醒）。
static SMP_PAR: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// 置位参与门（主核 boot 尾、DAIF 屏蔽窗内单写点）。
pub fn par_enable() {
    SMP_PAR.store(1, core::sync::atomic::Ordering::Release);
}

/// 副核参与门状态（on_irq_tick 副核早退判据）。
pub fn par_enabled() -> bool {
    SMP_PAR.load(core::sync::atomic::Ordering::Acquire) >= 1
}

/// 架构声明：`pinned==0` 的 boot 直构用户任务是否可被放置路由到副核。
///
/// aarch64 恒 false——这类任务共享 BOOTSTRAP_HT/共表特形，`place()` 律②
/// 继续把它们钉在 CPU0（放置纯度是副核出选正确性的唯一保证）。只有硬件
/// 前置（每核 TSS/syscall/CR3 击落）全部就位、并经显式用户态 AP 闭环验证过的
/// 架构才把它置 true；x86 的 shared SMP 切片 4 起这么做。
pub fn user_ap_capable() -> bool {
    false
}

/// Scheduler v2.0 最大支持逻辑核数（Per-CPU 动态算力 / 热压力 / 频率缩放表维度）。
pub const MAX_CPUS_V2: usize = 32;

// 单字原子快照：cap[10:0]、热损[21:11]、(频率尺度-1)[31:22]。
// Q10 的 0..=1024 需要 11 位，而频率范围 1..=1024 恰好 10 位。
// 按核隔离，避免邻核频率写无故使本核所在的 64B 行失效。
#[repr(align(64))]
struct PerfSlot(AtomicU32);
const PERF_FULL: u32 = 1024 | (1023 << 22);
static CPU_PERF: [PerfSlot; MAX_CPUS_V2] =
    [const { PerfSlot(AtomicU32::new(PERF_FULL)) }; MAX_CPUS_V2];

#[inline]
fn update_perf(cpu: u32, mask: u32, field: u32) {
    let Some(slot) = CPU_PERF.get(cpu as usize) else { return };
    let mut old = slot.0.load(Ordering::Relaxed);
    loop {
        let new = (old & !mask) | field;
        if old == new { return; }
        match slot.0.compare_exchange_weak(old, new, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return,
            Err(next) => old = next,
        }
    }
}

/// 一次读取某个逻辑 CPU 的完整画像。越界返回无容量、无热压、标称频率。
#[inline]
pub fn cpu_perf_snapshot(cpu: u32) -> (u32, u32, u32) {
    let Some(slot) = CPU_PERF.get(cpu as usize) else { return (0, 0, 1024) };
    let word = slot.0.load(Ordering::Relaxed);
    (word & 0x7ff, (word >> 11) & 0x7ff, (word >> 22) + 1)
}

/// 热控降频时成对发布，保留架构算力。
pub fn set_thermal_and_freq(cpu: u32, heat: u32, scale: u32) {
    update_perf(cpu, !0x7ff, (heat.min(1024) << 11) | ((scale.clamp(1, 1024) - 1) << 22));
}

pub fn cpu_capacity(cpu: u32) -> u32 { cpu_perf_snapshot(cpu).0 }
pub fn cpu_thermal_pressure(cpu: u32) -> u32 { cpu_perf_snapshot(cpu).1 }
pub fn cpu_freq_scale(cpu: u32) -> u32 { cpu_perf_snapshot(cpu).2 }

pub fn set_cpu_capacity(cpu: u32, cap: u32) {
    update_perf(cpu, 0x7ff, cap.min(1024));
}

/// 容量来源是否为**权威描述**（DT `capacity-dmips-mhz` / 固件表——`platform_cpu::install` 写）。
/// 为真时副核 bring-up 不再用 MIDR 猜值覆盖：旧判据"槽位 1024 = 未设"在 DT 合法给 1024 的
/// 大核簇上会把它们砍成 MIDR 推值（probe-arm-dt 合成表：DT [682,682,1024,1024] 在 TCG A72 上
/// 变 [682,682,750,750]——主核保留、副核被砍）。DT 缺席（virt 缺省）时为假，副核走 MIDR。
static CAPS_AUTHORITATIVE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// 标记容量来源是否权威（`install` 单写者、关 IRQ、先于副核 bring-up）。
pub fn set_caps_authoritative(v: bool) {
    CAPS_AUTHORITATIVE.store(v, Ordering::Release);
}

/// 容量是否已由权威描述给出（副核 bring-up 读；Acquire 对齐 `install` 的 Release）。
pub fn caps_authoritative() -> bool {
    CAPS_AUTHORITATIVE.load(Ordering::Acquire)
}

/// 读本核 `MIDR_EL1`（Implementer[31:24] | Variant[23:20] | Architecture[19:16] | PartNo[15:4] | Rev[3:0]）。
pub fn midr() -> u64 {
    let v: u64;
    unsafe { asm!("mrs {}, midr_el1", out(reg) v, options(nostack, preserves_flags)) };
    v
}

/// 按 MIDR 推相对算力（A76 = 1024 基准——Linux `arch_scale_cpu_capacity` 思路，值取 ARM 公开
/// DMIPS/MHz 相对表）。只有 ARM 自家 implementer（0x41）的几个 part 在表；其他 → 1024（对称缺省，
/// `platform_cpu::install` 若给了 DT/firmware 容量会覆盖本表——它是更权威的源）。
/// 容量只影响异构路径（EAS/`asymmetric_at`）——对称 QEMU（全 A72）全 750 → `min==max` 仍对称。
pub const fn capacity_for_midr(midr: u64) -> u32 {
    if (midr >> 24) & 0xFF != 0x41 {
        return 1024;
    }
    match (midr >> 4) & 0xFFF {
        0xD03 => 431,  // Cortex-A53
        0xD04 => 380,  // Cortex-A35（效率核，低于 A53）
        0xD05 => 442,  // Cortex-A55
        0xD07 => 750,  // Cortex-A57
        0xD08 => 750,  // Cortex-A72
        0xD09 => 900,  // Cortex-A73
        0xD0A => 850,  // Cortex-A75（A75/A55 对：912/442——这里取 850 留档）
        0xD0B => 1024, // Cortex-A76（本表基准核心）
        0xD0D => 950,  // Cortex-A77：中核档（< X 系 1024）
        0xD0E => 950,  // Cortex-A78：中核档
        0xD4E => 442,  // Neoverse E1：A55 级（原值 1024 与自身注释矛盾——2026-11 审计修正）
        0xD40 => 1024, // Neoverse V1
        0xD4C => 1024, // Neoverse N2
        0xD44 => 1024, // Cortex-X1
        0xD4D => 1024, // Cortex-X2
        0xD4F => 900,  // Cortex-A710：三簇（X2/A710/A510）里的"中核"档（原值 1024 让中核在表里不存在）
        0xD80 => 442,  // Cortex-A510（小核，A55 级；不是 1024）
        _ => 1024,
    }
}

pub fn set_thermal_pressure(cpu: u32, pressure: u32) {
    update_perf(cpu, 0x7ff << 11, pressure.min(1024) << 11);
}

pub fn set_freq_scale(cpu: u32, scale: u32) {
    update_perf(cpu, 1023 << 22, (scale.clamp(1, 1024) - 1) << 22);
}

pub fn cpu_effective_capacity(cpu: u32) -> u32 {
    let (cap, heat, _) = cpu_perf_snapshot(cpu);
    berry_balface::effective_capacity(cap, heat)
}

/// SMP 活性（bring-up 闭环 = 至少一枚副核已上线）：PAR 金丝雀 spawn 门 =
/// 单核相零漂移自动成立（ncores >= 2 才 spawn）。Wave 2BE 起直接读 HAL
/// 在线核数单源——多核 bring-up 后 `nr_cpus() > 1` 即活性成立。
pub fn smp_active() -> bool {
    nr_cpus() > 1
}

/// CPU 生命周期阶段：独立于 raw online mask，避免下线期间 IRQ/探针复活核位。
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CpuPhase {
    Online = 0,
    Draining = 1,
    Quiesced = 2,
    Offline = 3,
}

static CPU_PHASE: [AtomicU8; MAX_CPUS_V2] =
    [const { AtomicU8::new(CpuPhase::Online as u8) }; MAX_CPUS_V2];
static CPU_PHASE_EPOCH: [AtomicU64; MAX_CPUS_V2] =
    [const { AtomicU64::new(0) }; MAX_CPUS_V2];

#[inline]
fn phase_load(cpu: usize) -> CpuPhase {
    match CPU_PHASE[cpu].load(Ordering::Acquire) {
        1 => CpuPhase::Draining,
        2 => CpuPhase::Quiesced,
        3 => CpuPhase::Offline,
        _ => CpuPhase::Online,
    }
}

#[inline]
pub fn cpu_phase_epoch(cpu: usize) -> u64 {
    if cpu >= MAX_CPUS_V2 {
        return 0;
    }
    CPU_PHASE_EPOCH[cpu].load(Ordering::Acquire)
}

#[inline]
pub fn cpu_phase(cpu: usize) -> CpuPhase {
    if cpu >= MAX_CPUS_V2 || (online_cpu_mask() & (1u32 << cpu)) == 0 {
        CpuPhase::Offline
    } else {
        phase_load(cpu)
    }
}

/// 只返回可接收新任务的核（严格 Online 阶段）。O(1)：由
/// [`SCHEDULABLE_CPU_MASK`] 缓存，与 phase 转换同窗维护。
#[inline]
pub fn schedulable_cpu_mask() -> u32 {
    SCHEDULABLE_CPU_MASK.load(Ordering::Acquire)
}

/// ktest 探针：O(1) 缓存与旧 O(N) 扫描（`online & phase==Online`）逐位相等。
/// 返回 `None` 表示一致；`Some((cached, scanned))` 给出分裂现场。ktest 在每次
/// phase 转换（publish/begin_offline/republish/set_online_mask）之后调它。
pub fn schedulable_mask_consistency_kt() -> Option<(u32, u32)> {
    let mut raw = online_cpu_mask();
    let mut scanned = 0u32;
    while raw != 0 {
        let cpu = raw.trailing_zeros() as usize;
        raw &= raw - 1;
        if cpu < MAX_CPUS_V2 && phase_load(cpu) == CpuPhase::Online {
            scanned |= 1u32 << cpu;
        }
    }
    let cached = SCHEDULABLE_CPU_MASK.load(Ordering::Acquire);
    if cached == scanned { None } else { Some((cached, scanned)) }
}

/// ktest 探针：`reap_target_cpu_mask` O(1) 缓存与 O(N) 扫描（`online &
/// phase ∈ {Online, Draining}`）逐位相等。与 [`schedulable_mask_consistency_kt`]
/// 同形；两者一起断言即覆盖 Draining 中间态的两个位图分裂面。
pub fn reap_target_mask_consistency_kt() -> Option<(u32, u32)> {
    let mut raw = online_cpu_mask();
    let mut scanned = 0u32;
    while raw != 0 {
        let cpu = raw.trailing_zeros() as usize;
        raw &= raw - 1;
        if cpu < MAX_CPUS_V2 {
            match phase_load(cpu) {
                CpuPhase::Online | CpuPhase::Draining => scanned |= 1u32 << cpu,
                CpuPhase::Quiesced | CpuPhase::Offline => {}
            }
        }
    }
    let cached = REAP_TARGET_CPU_MASK.load(Ordering::Acquire);
    if cached == scanned { None } else { Some((cached, scanned)) }
}

/// REAPQ/延杀可用目标：Draining 仍可排水，Quiesced/Offline 不再接收。
#[inline]
pub fn reap_target_cpu_mask() -> u32 {
    REAP_TARGET_CPU_MASK.load(Ordering::Acquire)
}

/// Bring-up 完成后的唯一在线发布点。
#[inline]
pub fn publish_cpu_online(cpu: usize) {
    if cpu < MAX_CPUS_V2 {
        CPU_PHASE_EPOCH[cpu].fetch_add(1, Ordering::AcqRel);
        CPU_PHASE[cpu].store(CpuPhase::Online as u8, Ordering::Release);
        ONLINE_CPU_MASK.fetch_or(1u32 << cpu, Ordering::Release);
        SCHEDULABLE_CPU_MASK.fetch_or(1u32 << cpu, Ordering::Release);
        REAP_TARGET_CPU_MASK.fetch_or(1u32 << cpu, Ordering::Release);
    }
}

/// 请求下线：只排除新放置，不声称已完成迁移/排空。
#[inline]
pub fn begin_cpu_offline(cpu: usize) -> bool {
    if cpu == 0 || cpu >= MAX_CPUS_V2 || (online_cpu_mask() & (1u32 << cpu)) == 0 {
        return false;
    }
    if CPU_PHASE[cpu]
        .compare_exchange(
            CpuPhase::Online as u8,
            CpuPhase::Draining as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok()
    {
        CPU_PHASE_EPOCH[cpu].fetch_add(1, Ordering::AcqRel);
        SCHEDULABLE_CPU_MASK.fetch_and(!(1u32 << cpu), Ordering::Release);
        true
    } else {
        false
    }
}

/// owner 完成 RQ/DEPARTED/REAPQ 排空后的阶段推进；本函数不执行迁移。
#[inline]
pub fn mark_cpu_quiesced(cpu: usize) -> bool {
    if cpu == 0 || cpu >= MAX_CPUS_V2 || (online_cpu_mask() & (1u32 << cpu)) == 0 {
        return false;
    }
    if CPU_PHASE[cpu]
        .compare_exchange(
            CpuPhase::Draining as u8,
            CpuPhase::Quiesced as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok()
    {
        CPU_PHASE_EPOCH[cpu].fetch_add(1, Ordering::AcqRel);
        REAP_TARGET_CPU_MASK.fetch_and(!(1u32 << cpu), Ordering::Release);
        true
    } else {
        false
    }
}

/// 完成下线：仅允许 Quiesced 核清除 raw online bit。
#[inline]
pub fn finish_cpu_offline(cpu: usize) -> bool {
    if cpu == 0 || cpu >= MAX_CPUS_V2 || (online_cpu_mask() & (1u32 << cpu)) == 0 {
        return false;
    }
    crate::tlbshoot::try_offline(cpu, || {
        if CPU_PHASE[cpu]
            .compare_exchange(
                CpuPhase::Quiesced as u8,
                CpuPhase::Offline as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            return false;
        }
        CPU_PHASE_EPOCH[cpu].fetch_add(1, Ordering::AcqRel);
        unregister_cpu_online(cpu);
        true
    })
}


/// 在线 CPU 位图真源（bit i = 1 表示逻辑核 i 在线）。初始只有 boot CPU0。
/// 热插拔/稀疏拓扑直接读本位图，旧 ktest 通过 `set_nr_cpus` 仍得到连续低位形。
static ONLINE_CPU_MASK: AtomicU32 = AtomicU32::new(1);
/// 严格 Online 阶段核位图（= `schedulable_cpu_mask` 的 O(1) 缓存）。与
/// `ONLINE_CPU_MASK` 分离：后者含 Draining，前者不含。写入点与 `CPU_PHASE`
/// 的全部转换同窗（publish/republish/begin_offline/set_online_mask），
/// CAS 成功分支内更新；Quiesced/Offline 转换时该位已在 Draining 时清掉。
static SCHEDULABLE_CPU_MASK: AtomicU32 = AtomicU32::new(1);
/// REAPQ/延杀可用目标位图（Online ∪ Draining）——`reap_target_cpu_mask` 的
/// O(1) 缓存。与 `SCHEDULABLE_CPU_MASK` 同窗维护，差异只在 Draining：
/// `begin_cpu_offline` 清 schedulable 但保留 reap_target，
/// `mark_cpu_quiesced` 才清 reap_target。
static REAP_TARGET_CPU_MASK: AtomicU32 = AtomicU32::new(1);
/// 将已完成下线的核重新发布为 Online；不隐式修改 raw mask 以外的调度结构。
/// 调用者必须先完成 PSCI/硬件上线，再显式调用此接口。
#[inline]
pub fn republish_cpu_online(cpu: usize) -> bool {
    if cpu == 0 || cpu >= MAX_CPUS_V2 {
        return false;
    }
    if CPU_PHASE[cpu]
        .compare_exchange(
            CpuPhase::Offline as u8,
            CpuPhase::Online as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok()
    {
        CPU_PHASE_EPOCH[cpu].fetch_add(1, Ordering::AcqRel);
        ONLINE_CPU_MASK.fetch_or(1u32 << cpu, Ordering::Release);
        SCHEDULABLE_CPU_MASK.fetch_or(1u32 << cpu, Ordering::Release);
        REAP_TARGET_CPU_MASK.fetch_or(1u32 << cpu, Ordering::Release);
        true
    } else {
        false
    }
}
/// 将核数转换为低位连续位图，32 核边界不发生 `1u32 << 32` 溢移。
#[inline]
const fn contiguous_cpu_mask(n: usize) -> u32 {
    if n >= 32 {
        u32::MAX
    } else {
        (1u32 << n) - 1
    }
}

/// 读取 HAL 真源在线 CPU 位图（Acquire 与发布侧 Release 配对）。
#[inline]
pub fn online_cpu_mask() -> u32 {
    ONLINE_CPU_MASK.load(Ordering::Acquire)
}

/// 旧版 TLB 注册兼容口。在线位图已经是唯一真源，无需重复置位；
/// 在核下线期间重放旧注册也不能复活该核。
#[inline]
pub fn register_cpu_online(_cpu: usize) {}

/// 发布逻辑核 `cpu` 离线；越界核号静默忽略。
#[inline]
pub fn unregister_cpu_online(cpu: usize) {
    if cpu < MAX_CPUS_V2 {
        let bit = 1u32 << cpu;
        let mut old = ONLINE_CPU_MASK.load(Ordering::Acquire);
        loop {
            let cleared = old & !bit;
            let next = if cleared == 0 { 1 } else { cleared };
            match ONLINE_CPU_MASK.compare_exchange_weak(
                old,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(v) => old = v,
            }
        }
    }
}

/// 直接替换在线 CPU 位图；只保留 HAL 支持的核号。
/// boot/test fixture 也同步 CPU_PHASE，避免 raw mask 与生命周期阶段分裂；生产热插拔
/// 仍必须使用 publish/begin/mark/finish/republish 事务接口。
#[inline]
pub fn set_online_mask(mask: u32) {
    let mask = mask & contiguous_cpu_mask(MAX_CPUS_V2);
    let mask = if mask == 0 { 1 } else { mask };
    let old = ONLINE_CPU_MASK.swap(mask, Ordering::AcqRel);
    // 批量设置把每个核都定为 Online 或 Offline，可调度集与 REAP 目标集都
    // 恰等于 online 集。
    SCHEDULABLE_CPU_MASK.store(mask, Ordering::Release);
    REAP_TARGET_CPU_MASK.store(mask, Ordering::Release);
    let mut changed = old ^ mask;
    while changed != 0 {
        let cpu = changed.trailing_zeros() as usize;
        changed &= changed - 1;
        if (mask & (1u32 << cpu)) != 0 {
            CPU_PHASE[cpu].store(CpuPhase::Online as u8, Ordering::Release);
            CPU_PHASE_EPOCH[cpu].fetch_add(1, Ordering::AcqRel);
        } else {
            CPU_PHASE[cpu].store(CpuPhase::Offline as u8, Ordering::Release);
            CPU_PHASE_EPOCH[cpu].fetch_add(1, Ordering::AcqRel);
        }
    }
}

/// 设置在线核数（钳位至 `1..=MAX_CPUS_V2`；兼容测试与连续拓扑启动）。
/// 该兼容API同时恢复连续低位在线掩码。
pub fn set_nr_cpus(n: usize) {
    let n = n.clamp(1, MAX_CPUS_V2);
    set_online_mask(contiguous_cpu_mask(n));
}

/// 读在线核数（`Acquire`；由 authoritative 在线位图的人口数派生）。
pub fn nr_cpus() -> usize {
    ONLINE_CPU_MASK.load(Ordering::Acquire).count_ones().max(1) as usize
}

/// PAR 金丝雀采样（S-2b §5.2 D1——on_irq_tick 锁窗内每 tick 一次；
/// per-CPU 块本核独占写，跨核读 volatile，BKL 锁窗串行无撕裂）：
/// - EL0 tick：本核 el0_ticks+1、last_task=cur 钉板；
/// - 非 EL0：last_task 清钉（0 = 非 EL0 见证缺席，witness 不误置）；
/// - 粘性 witness（仅 CPU0）：自身 EL0 且读到 CPU1 last_task 为**另一**
///   EL0 任务 → 双核重叠执行真并行见证，单向置位后不清。
pub fn par_sample(cur: usize, is_el0: bool) {
    let base: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) base) };
    if base == 0 {
        return; // ktest/早期防御窗：无本核块（PAR 面不可达）
    }
    // SAFETY: 本核块；el0_ticks/last_task/par_witness 本核独占写（tick
    // 锁窗内），SMP_CPUS[1].last_task 跨核 volatile 读（对齐 u64 原子无撕裂）。
    unsafe {
        let my = base as *mut SmpCpu;
        if is_el0 {
            (*my).el0_ticks = (*my).el0_ticks.wrapping_add(1);
            (*my).last_task = cur as u64;
            if (*my).cpu == 0 {
                let c1_last = (&raw const SMP_CPUS[1].last_task).read_volatile();
                if c1_last != 0 && c1_last != cur as u64 {
                    (*my).par_witness = 1;
                }
            }
        } else {
            (*my).last_task = 0;
        }
    }
}

/// PAR 读数（打印任务消费：volatile 单字读，下界断言无需一致快照）：
/// 返回 (el0_ticks0, el0_ticks1, witness, ticks0, ticks1)——后两位是本核
/// on_irq_tick 总计数（诊断：`t1==0` = 副核 tick 链路死（探测环没被 CNTV
/// 打醒），`t1>0 && c1==0` = tick 活但派发/出选面问题）。
pub fn par_readout() -> (u64, u64, u64, u64, u64) {
    // SAFETY: 跨核 volatile 读（对齐 u64 原子无撕裂；谓词为下界断言）。
    unsafe {
        let c0 = (&raw const SMP_CPUS[0].el0_ticks).read_volatile();
        let c1 = (&raw const SMP_CPUS[1].el0_ticks).read_volatile();
        let w = (&raw const SMP_CPUS[0].par_witness).read_volatile();
        let t0 = (&raw const SMP_CPUS[0].ticks).read_volatile();
        let t1 = (&raw const SMP_CPUS[1].ticks).read_volatile();
        (c0, c1, w, t0, t1)
    }
}

/// 排障期扩展读数（S-2b 诊断面）：(pre0, pre1, disp1)——pre = klock 前 tick
/// 入口计数（pre 涨/ticks 冻 = 卡锁；同冻 = CNTV/IRQ 链死），disp1 = 副核
/// park 派发计数（disp1>0 && c1==0 = 派发出的任务没活到下个 tick）。
pub fn diag_readout() -> (u64, u64, u64) {
    // SAFETY: 跨核 volatile 读（诊断谓词，无需一致快照）。
    unsafe {
        let p0 = (&raw const SMP_CPUS[0].ticks_pre).read_volatile();
        let p1 = (&raw const SMP_CPUS[1].ticks_pre).read_volatile();
        let d1 = (&raw const SMP_CPUS[1].disp_cnt).read_volatile();
        (p0, p1, d1)
    }
}

/// S-2b：副核 park 派发**限频门**——每 4 tick（800ms 周期）放行一次摘取。
/// pinned 满速循环（child 类）占空比砍到 25%：console 单通道的生产率降回
/// CPU0 轮转可消化量级（fix4/fix5 双向实锤——低优消费者 → 生产者深饿；
/// 高优消费者 → 0 层验收任务全饿；无界生产下下游怎么调都错，正解在源头
/// 限频）。
///
/// **已退役（S-3a 六件义务⑥，子案 §9.5 步 B）**：tickless park + SGI 事件
/// 驱动唤醒落地后，副核参与节奏由 CPU0 入队事件定步（往返背压——console
/// 消费一轮才唤醒生产一轮），周期轮询限频失去存在前提，两处调用点摘除。
/// 保留 fn 与注释供诊断史对照（复发盯面 = smoke-smp 相 2 现存断言：
/// rootfs 帽 6.5× 余量 + echod/-ETIMEDOUT 标记链——帽断言 FAIL 即复发信号）。
#[allow(dead_code)]
pub fn park_due() -> bool {
    // SAFETY: 本核块（调用点在 CPU1 tick 锁窗内）；对齐 u64 volatile 无撕裂。
    unsafe { ((&raw const SMP_CPUS[1].ticks).read_volatile() & 3) == 0 }
}

/// 本核 on_irq_tick 计数（on_irq_tick gate 检查后调用——两核都计，per-CPU
/// 块本核独占写）。诊断面：见 [`par_readout`]。
pub fn note_tick() {
    let base: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) base) };
    if base == 0 {
        return; // ktest/早期防御窗
    }
    // SAFETY: 本核块；ticks 本核独占写（tick 锁窗内）。
    unsafe {
        let my = base as *mut SmpCpu;
        (*my).ticks = (*my).ticks.wrapping_add(1);
    }
}

/// 本核 tick **入口**计数（klock_acquire 之前调用——含 gate 早退轮）。
/// 诊断面：见 [`diag_readout`]。S-2b 排障期。
pub fn note_tick_entry() {
    let base: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) base) };
    if base == 0 {
        return; // ktest/早期防御窗
    }
    // SAFETY: 本核块；ticks_pre 本核独占写（IRQ 入口，锁外）。
    unsafe {
        let my = base as *mut SmpCpu;
        (*my).ticks_pre = (*my).ticks_pre.wrapping_add(1);
    }
}

/// 本核上下文切换计数（S-5a——sched 六切换位点全局 `SWITCHES` 自增后调用；
/// 与全局计数器同窗、本核独占写）。读面：[`sw_park_readout`]。
pub fn note_switch_cpu() {
    let base: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) base) };
    if base == 0 {
        return; // ktest/早期防御窗（切换面实际不可达，防御对齐 note_tick 族）
    }
    // SAFETY: 本核块；sw_cnt 本核独占写（切换位点 IRQ 屏蔽/锁窗内）。
    unsafe {
        let my = base as *mut SmpCpu;
        (*my).sw_cnt = (*my).sw_cnt.wrapping_add(1);
    }
}

/// 本核 park 入口计数（S-5a——idle_loop None 臂 / secondary_main park 尾
/// wfi 前调用；本核独占写）。读面：[`sw_park_readout`]。
pub fn note_park_cpu() {
    let base: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) base) };
    if base == 0 {
        return; // ktest/早期防御窗
    }
    // SAFETY: 本核块；park_cnt 本核独占写（park 尾屏蔽窗内单写者）。
    unsafe {
        let my = base as *mut SmpCpu;
        (*my).park_cnt = (*my).park_cnt.wrapping_add(1);
    }
}

/// S-5a per-CPU 统计读数（跨核 volatile 单字读，对齐 u64 原子无撕裂；谓词
/// 为严格递增/有界增量断言，无需一致快照）：返回 (sw0, sw1, park0, park1)。
/// soak-smp 心跳消费：sw0/sw1 各自严格递增 = 双核各自调度活；park 增量
/// 有界 = 满载谓词（满载核 park 停增）。
pub fn sw_park_readout() -> (u64, u64, u64, u64) {
    // SAFETY: 跨核 volatile 读（诊断谓词）。
    unsafe {
        let s0 = (&raw const SMP_CPUS[0].sw_cnt).read_volatile();
        let s1 = (&raw const SMP_CPUS[1].sw_cnt).read_volatile();
        let p0 = (&raw const SMP_CPUS[0].park_cnt).read_volatile();
        let p1 = (&raw const SMP_CPUS[1].park_cnt).read_volatile();
        (s0, s1, p0, p1)
    }
}

/// 本核 park 派发计数（on_irq_tick cur==null 出选真任务时调用——锁窗内）。
/// 诊断面：见 [`diag_readout`]。S-2b 排障期。
pub fn note_dispatch() {
    let base: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) base) };
    if base == 0 {
        return; // ktest/早期防御窗
    }
    // SAFETY: 本核块；disp_cnt 本核独占写（tick 锁窗内）。
    unsafe {
        let my = base as *mut SmpCpu;
        (*my).disp_cnt = (*my).disp_cnt.wrapping_add(1);
    }
}

/// boot asm 钉存的**入口** EL（1/2/3）：`_start` 处检测、经 x20（callee-saved，
/// eret 不动 GPR）携带过 EL2→EL1 降级路径，`.Lbss_done`（`.bss` 清零之后）
/// 经 PA 写入——在 EL1 落点再读 CurrentEL 只会得到降级后的 1，必须入口即钉。
/// S-1 conduit 分型门：PSCI HVC 只在默认机型（boot EL1）发放——
/// `virtualization=on` 下 HVC 从 EL1 陷阱到 EL2 且 QEMU 不再拦截为 PSCI
/// （VBAR_EL2=0 → PC=0 死循环，probe C 相 + S-1 主树首跑双实据挂死），
/// SMC 变体留档不实现（S-1 盒子）。高半普通 `.bss`（boot asm 写
/// PA = VMA − 基址——与 .bss 清零循环同款口径）。
#[no_mangle]
pub static mut BOOT_EL: u64 = 0;

extern "C" {
    /// 链接脚本高半 `.rodata` 指针字 = 低半 `secondary_entry` 绝对地址
    /// （VMA==PA）。高半 Rust 直取低半符号地址越 ADRP ±4GB（2b-1 双向坑），
    /// 经指针字间接取——S-0 probe 三相验证的唯一解法。
    static __smp_sec_entry: u64;
}

global_asm!(
    ".section .text.boot",
    ".globl secondary_entry",
    ".type secondary_entry,%function",
    "secondary_entry:",
    "    ldr x27, =0xFFFFFF8000000000",      // x27 = KERNEL_VA_BASE（全程钉住）
    // 在首次按槽写内存之前验证完整上下文；x23 跨 enable_mmu 由 AAPCS64 保留。
    "    and x23, x0, #0xff",
    "    cbz x23, .Lsmp_el3_park",
    "    cmp x23, #{slots}",
    "    b.hs .Lsmp_el3_park",
    "    ldr x9, ={cookie}",
    "    orr x9, x9, x23",
    "    cmp x0, x9",
    "    b.ne .Lsmp_el3_park",
    "    ldr x26, =SMP_SEC_REPORT",
    "    sub x26, x26, x27",
    "    add x26, x26, x23, lsl #7",         // 本核报告槽 PA
    "    stp x0, x1, [x26, #16]",            // 第一时间保存入口 x0..x3
    "    stp x2, x3, [x26, #32]",
    "    mrs x0, CurrentEL",
    "    lsr x0, x0, #2",
    "    str x0, [x26]",                     // entry_el
    "    mrs x1, mpidr_el1",
    "    str x1, [x26, #8]",                 // mpidr
    "    ldr x0, =__vectors",                // ④VBAR_EL1 ← 向量表 PA（同 CPU0
    "    sub x0, x0, x27",                   //  一张表；CPU1 身份 TTBR0 常活）
    "    msr vbar_el1, x0",
    "    isb",
    "    ldr x0, [x26]",                     // entry_el 重载（x0 已用作向量地址）
    "    cmp x0, #2",
    "    b.eq .Lsmp_from_el2",
    "    cmp x0, #3",
    "    b.eq .Lsmp_el3_park",              // EL3 不预期（virt 无）；MMU 未开
    "    b .Lsmp_el1",                       //   → 独立 PA wfi 环（读不得高半指针字）

    // ---- ① EL2 → EL1 降级（复刻 boot.rs .Lfrom_el2；elr 落回本函数）----
    ".Lsmp_from_el2:",
    "    mrs x0, sctlr_el2",
    "    bic x0, x0, #1",                    // 清 M 位：关 EL2 MMU
    "    msr sctlr_el2, x0",
    "    isb",
    "    tlbi alle2",
    "    dsb sy",
    "    isb",
    "    movz x0, #0x8000, lsl #16",         // HCR_EL2.RW=1 → EL1 为 AArch64
    "    msr hcr_el2, x0",
    "    msr sctlr_el1, xzr",                // EL1 MMU 干净状态
    "    isb",
    "    ldr x0, =.Lsmp_el1",
    "    msr elr_el2, x0",
    "    mov x0, #0x3c5",                    // EL1h + DAIF 屏蔽
    "    msr spsr_el2, x0",
    "    eret",

    // ---- EL1 续行（直达 或 eret 后）----
    ".Lsmp_el1:",
    "    ldr x0, =SMP_SEC_STACK",
    "    sub x0, x0, x27",
    "    add x9, x23, #1",
    "    add x0, x0, x9, lsl #14",           // ⑦本核栈顶 PA
    "    mov sp, x0",
    "    movz x0, #0x30, lsl #16",           // ⑤CPACR_EL1.FPEN=0b11（同 boot.rs）
    "    msr cpacr_el1, x0",
    // PAN 判例续（副核同 boot 主修）：CPUID 门控条件清 PSTATE.PAN——
    // ID_AA64MMFR1.PAN bits[23:20] ≥ 1 才有 pan 寄存器（TCG A72 v8.0 无，
    // 裸 msr pan = UNDEFINED trap 杀 CI smoke）。HVF/M 系副核异常路径
    // 同样会自动置位，须清。
    ".arch armv8.2-a+pan",
    "    mrs x0, id_aa64mmfr1_el1",
    "    ubfx x1, x0, #20, #4",
    "    cbz x1, 8f",
    "    msr pan, #0",
    "8:",
    ".arch armv8-a",
    "    isb",
    "    mrs x0, cntkctl_el1",               // ⑨复位读（per-core 证据面）
    "    str x0, [x26, #48]",
    "    orr x0, x0, #2",                    // EL0VCTEN=1（B-1 同款门，自开）
    "    msr cntkctl_el1, x0",
    "    isb",
    "    mrs x0, cntkctl_el1",
    "    str x0, [x26, #56]",
    "    mrs x0, cntv_ctl_el0",
    "    str x0, [x26, #64]",
    "    mrs x0, cntvct_el0",
    "    str x0, [x26, #72]",
    "    mrs x0, cntfrq_el0",
    "    str x0, [x26, #80]",
    // ---- ⑥GIC per-CPU：按主核 `gic::detect_version()` 钉存的 `GIC_VERSION` 分流 ----
    // 兼容 Apple HVF vGICv3（其 GICD_TYPER[25:24] 读 0，不可再用 TYPER 启发式）与 TCG GICv2/v3。
    "    ldr x1, =GIC_VERSION",
    "    sub x1, x1, x27",
    "    ldrb w0, [x1]",
    "    cmp w0, #3",
    "    b.eq .Lsmp_gicv3",
    "    ldr x1, =0x08010000",               // GICC PA
    "    ldr w0, [x1]",                      // CTLR 复位读（期望 0）
    "    str x0, [x26, #88]",
    "    mov w0, #0xff",
    "    str w0, [x1, #4]",                  // PMR=0xff（全优先级放行）
    "    ldr w0, [x1, #4]",
    "    str x0, [x26, #96]",
    "    ldr w0, [x1, #0xC]",                // IAR spurious 读（无副作用）
    "    str x0, [x26, #104]",
    "    mov w0, #1",
    "    str w0, [x1]",                      // GICC CTLR=1（无 routed 源 → 无中断）
    "    ldr x1, =0x08000000",               // GICD PA（只读面）
    "    ldrb w0, [x1, #0x821]",             // ITARGETSR[33]（0x800+33）
    "    str x0, [x26, #112]",
    "    b .Lsmp_gic_done",
    ".Lsmp_gicv3:",
    "    mov x0, #0",                         // v3：GICC 面缺席，报告槽清零
    "    str x0, [x26, #88]",
    "    str x0, [x26, #96]",
    "    str x0, [x26, #104]",
    "    str x0, [x26, #112]",
    ".Lsmp_gic_done:",
    // ---- ③开 MMU（表 = 主核 boot 所建、只读消费；寄存器全 per-CPU）----
    "    bl enable_mmu",
    // ---- 高半续行：⑩TPIDR_EL1 = per-CPU 块 ----
    "    ldr x26, =SMP_SEC_REPORT",          // 换 VMA（TTBR1 生效）
    "    add x26, x26, x23, lsl #7",         // 同一报告槽高半地址
    "    ldr x24, =SMP_CPUS",                // per-CPU 块基址（128B/槽）
    "    add x24, x24, x23, lsl #7",         // x24 = 本核 per-CPU 块地址
    "    str x23, [x24]",                    // cpu = 逻辑核号
    "    mrs x1, mpidr_el1",
    "    str x1, [x24, #8]",                 // mpidr
    "    msr tpidr_el1, x24",                // TPIDR_EL1 ← per-CPU 块地址
    "    mrs x1, tpidr_el1",
    "    str x1, [x26, #120]",               // 写读证据
    // enable_mmu 已返回；切换为相同私有栈的高半别名。
    "    ldr x9, =SMP_SEC_STACK",
    "    add x10, x23, #1",
    "    add x9, x9, x10, lsl #14",
    "    mov sp, x9",
    // ---- 心跳 1 → wfe 邮箱 park（先置后查再 wfe：丢失唤醒免疫序）----
    "    dmb ish",
    "    ldr x9, =SMP_HB1",
    "    add x9, x9, x23, lsl #3",           // 本核心跳 1 槽
    "    mov x0, #1",
    "    str x0, [x9]",
    "    dmb ish",
    ".Lsmp_park:",
    "    ldr x9, =SMP_RELEASE",
    "    add x9, x9, x23, lsl #3",           // 本核 release 邮箱槽
    "    ldr x0, [x9]",
    "    cmp x0, #1",
    "    b.eq .Lsmp_released",
    "    cbnz x0, .Lsmp_el3_park",           // 已超时或身份不符：终止，绝不进入 Rust
    "    wfe",
    "    ldr x9, =SMP_SEC_SPINS",
    "    add x9, x9, x23, lsl #3",           // 本核自旋计数槽
    "    ldr x0, [x9]",
    "    add x0, x0, #1",
    "    str x0, [x9]",
    "    b .Lsmp_park",
    ".Lsmp_released:",
    "    dmb ish",
    // HB2 就绪后由主核置 present；未通过准入者始终保持 0。
    // ---- ⑧转高半 secondary_main（S-2b）：指针字 + blr——直接 `bl` 低半→高半
    //      CALL26 ±128MiB 越界断链，经 `.rodata` 指针字寄存器间接跳无此限
    //      （__smp_sec_entry 同款先例）；MMU 已开（bl enable_mmu 之后）高半
    //      字面量可读。gate 检查在 on_irq_tick 早退（统一探测/参与环合一，
    //      secondary_main 自身无 gate 分支）——不归（-> !）。
    ".Lsmp_final:",
    "    ldr x0, =__secondary_main_ptr",
    "    ldr x1, [x0]",
    "    blr x1",
    ".Lsmp_el3_park:",                       // EL3 兜底：MMU 未开，PA wfi 永停
    "    wfi",
    "    b .Lsmp_el3_park",
    ".size secondary_entry, . - secondary_entry",
    ".ltorg",
    slots = const MAX_CPUS_V2,
    cookie = const SEC_COOKIE,
);

/// 读 boot asm 钉存的入口 EL（高半 `.bss` 普通静态量，主核单写点后只读）。
fn boot_el() -> u64 {
    // SAFETY: 读 boot asm 单写点钉存的静态量（此后只读）。
    unsafe { (&raw const BOOT_EL).read_volatile() }
}

fn cntvct() -> u64 {
    let v: u64;
    // SAFETY: 只读系统寄存器。
    unsafe { asm!("mrs {}, cntvct_el0", out(reg) v) };
    v
}

/// 仅统计目标集合。重复抵达某一核绝不能代替漏收的另一核。
struct ReceiptProbe {
    mask: u32,
    before: [u32; MAX_CPUS_V2],
    read: fn(usize) -> u32,
}

impl ReceiptProbe {
    fn new(mask: u32, read: fn(usize) -> u32) -> Self {
        let mut before = [0; MAX_CPUS_V2];
        let mut pending = mask;
        while pending != 0 {
            let cpu = pending.trailing_zeros() as usize;
            pending &= pending - 1;
            before[cpu] = read(cpu);
        }
        Self { mask, before, read }
    }

    fn received(&self) -> Option<u32> {
        let mut pending = self.mask;
        let mut total = 0u32;
        while pending != 0 {
            let cpu = pending.trailing_zeros() as usize;
            pending &= pending - 1;
            let delta = (self.read)(cpu).wrapping_sub(self.before[cpu]);
            if delta == 0 { return None; }
            total = total.saturating_add(delta);
        }
        Some(total)
    }

    fn wait(&self) -> Option<u32> {
        let mut result = None;
        wait_secs(3, || {
            result = self.received();
            result.is_some()
        });
        result
    }
}

/// 状态谓词轮询（CNTVCT 截止帽；非竞速——谓词满足即真，到点再验一次即假）。
fn wait_secs(secs: u64, mut pred: impl FnMut() -> bool) -> bool {
    // 取频走 timer::cntfrq（全系统唯一的取频口：寄存器读零的机型上是设备树补值）。
    let freq = crate::timer::cntfrq();
    let deadline = cntvct().saturating_add(secs.saturating_mul(freq));
    loop {
        if pred() {
            return true;
        }
        if cntvct() >= deadline {
            return pred();
        }
        for _ in 0..256 {
            core::hint::spin_loop();
        }
    }
}

const SEC_COOKIE: u64 = 0x5EC0_DEAD_BEEF_0000;
const _: () = assert!(MAX_CPUS_V2 <= 256 && SEC_COOKIE & 255 == 0);
const SEC_INIT: u64 = 1;
const SEC_ADMITTED: u64 = 2;
const SEC_REJECTED: u64 = 3;

// 单次启动握手：0 等待，1 允许初始化，2 主核确认在线，3 放弃。只有主核写。
fn boot_signal(cpu: usize, stage: u64) {
    SMP_RELEASE[cpu].store(stage, Ordering::Release);
    // SAFETY: 主核 EL1，先让发布可见，再唤醒正在检查邮箱的副核。
    unsafe { asm!("dsb sy", "sev") };
}

/// 接收端初始化完成后等待主核最终确认。超时迟到者保持 IRQ 屏蔽，不触碰调度队列。
/// # Safety
/// 仅可由副核在 EL1、关中断且不持锁的启动窗调用一次。
pub unsafe fn secondary_ready() {
    let cpu = cpu_id();
    // 异构容量（K2 刀 d）：副核自己读 MIDR 推相对算力——主核读不到别的核的 MIDR。
    // DT/firmware 容量（`platform_cpu::install`，先于 bring-up）在席时它更权威，不覆盖——
    // 见 [`CAPS_AUTHORITATIVE`] 头注（旧"1024 缺省=未设"判据会砍 DT 给 1024 的大核副核）。
    let m = midr();
    if !caps_authoritative() {
        set_cpu_capacity(cpu as u32, capacity_for_midr(m));
    }
    uart_puts(b"\nSMP: cpu");
    uart_put_dec(cpu as u64);
    uart_puts(b" midr=");
    uart_put_hex64(m);
    uart_puts(b" cap=");
    uart_put_dec(cpu_capacity(cpu as u32) as u64);
    // 行尾换行：最后一个副核的 `cap=NNN` 此后紧跟主核的 `SMP ok ncores=N`——不换行会把两行
    // 粘成 `cap=1024SMP ok ncores=4`（probe-arm-topology 的 fullmatch 标记读臂因此失配）。
    uart_puts(b"\n");
    SMP_HB2[cpu].store(1, Ordering::Release);
    loop {
        match SMP_RELEASE[cpu].load(Ordering::Acquire) {
            SEC_ADMITTED => return,
            SEC_INIT => unsafe { asm!("wfe", options(nostack, preserves_flags)) },
            _ => loop { crate::wfi(); },
        }
    }
}

/// 单枚副核 bring-up：CPU_ON → 心跳 1 → dump → release → 心跳 2。
/// 心跳、栈、报告、准入邮箱全部按核分槽，不复用超时副核的资源。
/// PSCI 与 GIC 路由共享亲和表。没有设备树时才回到 virt 的每簇 16 核编码。
fn bring_up_one(cpu: usize, entry_pa: usize) -> bool {
    let ctx_id: u64 = SEC_COOKIE | cpu as u64; // 低 8 位 = 逻辑核号
    let Some(target_mpidr) = crate::gic::target_mpidr(cpu) else { return false };
    let ret: u64;
    uart_puts(b"\nSMP: cpu_on cpu=");
    uart_put_dec(cpu as u64);
    uart_puts(b" entry=");
    uart_put_hex64(entry_pa as u64);
    uart_puts(b"\n");
    unsafe {
        asm!(
            // 刀 3-4：conduit 分流（x17 此刻空着——CPU_ON 只占 x0–x3）。
            "adrp x17, {c}",
            "add x17, x17, :lo12:{c}",
            "ldrb w17, [x17]",
            "cbz w17, 1f",
            "smc #0",
            "b 2f",
            "1: hvc #0",
            "2:",
            c = sym crate::psci::CONDUIT_SMC,
            inout("x0") 0xC400_0003u64 => ret,   // PSCI CPU_ON（S-0 钉板 fnid）
            inout("x1") target_mpidr => _,         // target MPIDR（完整亲和域）
            inout("x2") entry_pa as u64 => _,     // entry PA（.text.boot VMA==PA）
            inout("x3") ctx_id => _,              // context_id（低 8 位 = 逻辑核号）
            out("x4") _, out("x5") _, out("x6") _, out("x7") _,
            out("x8") _, out("x9") _, out("x10") _, out("x11") _,
            out("x12") _, out("x13") _, out("x14") _, out("x15") _,
            out("x16") _, out("x17") _, out("x18") _,
        );
    }
    if ret != 0 {
        uart_puts(b"SMP: cpu_on skipped cpu=");
        uart_put_dec(cpu as u64);
        uart_puts(b" ret=");
        uart_put_hex64(ret);
        uart_puts(b"\n");
        return false;
    }
    if !wait_secs(5, || SMP_HB1[cpu].load(Ordering::Acquire) >= 1) {
        // 无发布握手，volatile 也不能代替同步。只读主核已知参数与原子计数。
        boot_signal(cpu, SEC_REJECTED);
        uart_puts(b"SMP: FAIL hb timeout cpu=");
        uart_put_dec(cpu as u64);
        uart_puts(b" target=");
        uart_put_hex64(target_mpidr);
        uart_puts(b" spins=");
        uart_put_hex64(SMP_SEC_SPINS[cpu].load(Ordering::Relaxed));
        uart_puts(b"\n");
        return false;
    }
    // 副核已入 wfe park（静默）——dump 报告 + 主控打印窗口。
    // SAFETY: 副核此后只写本核 RELEASE 观察位与 spins 计数，报告区冻结。
    let r = unsafe { (&raw const SMP_SEC_REPORT[cpu]).read_volatile() };
    // HB1 已在私有栈上。身份不符不发 release、更不把误唤醒的核发布为在线。
    if r.mpidr & 0xff_00ff_ffff != target_mpidr || r.x0 != ctx_id {
        boot_signal(cpu, SEC_REJECTED);
        uart_puts(b"SMP: FAIL secondary identity\n");
        return false;
    }
    uart_puts(b"SMP: sec up cpu=");
    uart_put_dec(cpu as u64);
    uart_puts(b" el=");
    uart_put_hex64(r.entry_el);
    uart_puts(b" mpidr=");
    uart_put_hex64(r.mpidr);
    uart_puts(b" x0=");
    uart_put_hex64(r.x0);
    uart_puts(b" ck0=");
    uart_put_hex64(r.cntkctl0);
    uart_puts(b" ck1=");
    uart_put_hex64(r.cntkctl1);
    uart_puts(b" gctl=");
    uart_put_hex64(r.gicc_ctlr);
    uart_puts(b" gpmr=");
    uart_put_hex64(r.gicc_pmr);
    uart_puts(b" itgt33=");
    uart_put_hex64(r.itgt33);
    uart_puts(b" tpidr=");
    uart_put_hex64(r.tpidr);
    uart_puts(b"\n");
    // release：置本核邮箱 → dsb sy → sev（Arm ARM 门铃序——store 的全局可见性
    // 先于事件投递由 DSB 保证；副核侧查条件→wfe→醒来重查，与之配套才构成
    // 丢唤醒免疫）。缺 DSB 时真机存在按次随机的丢唤醒窗口：副核被 SEV 兑换
    // 的一次重查若仍读 0，回 wfe 后事件寄存器已清、全系统再无唤醒源 → 永久
    // 睡死（5s 帽收口 `SMP: FAIL hb2 timeout`）。TCG 的 wfe=hint 立返
    // （副核实际忙轮询 RELEASE）结构性掩蔽此窗——恰因此真机序必须在代码里
    // 修掉，不能靠 CI。
    boot_signal(cpu, SEC_INIT);
    if !wait_secs(5, || SMP_HB2[cpu].load(Ordering::Acquire) >= 1) {
        boot_signal(cpu, SEC_REJECTED);
        uart_puts(b"SMP: FAIL hb2 timeout cpu=");
        uart_put_dec(cpu as u64);
        uart_puts(b"\n");
        return false;
    }
    // CPU_ON、初始化、release、hb2 全部成功后才进入 authoritative HAL 位图；
    // 失败/超时路径不会把未完成的逻辑核误报为在线。
    // SAFETY: HB2 已 Acquire，副核只在等待最终许可。present 在启动窗由主核
    // 单写，先于 online 位发布；不把仅完成第一阶段的迟到者计为在场。
    unsafe { (&raw mut SMP_CPUS[cpu].present).write(1); }
    publish_cpu_online(cpu);
    boot_signal(cpu, SEC_ADMITTED);
    true
}

/// 主核侧 bring-up：逐核 CPU_ON → 心跳 → dump → release → hb2 →
/// `SMP ok ncores=<实际在线核数>`。
///
/// 调用窗口契约：boot DAIF 屏蔽尾窗（全 spawn/回调注册后、`arm_slice`/
/// `enable_irq` 前）——主核轮询期间静默、无中断、无调度，与副核窗口
/// 结构性无重叠。
///
/// 门（S-1 盒子）：`efi_boot`（EFI/handoff 路的 PSCI conduit 归固件管，
/// 未实测——跳过）+ 入口 EL==1（默认机型；EL2 机型 HVC 挂死风险见
/// [`BOOT_EL`] 注）。默认 virt 单核由 GIC 数量判定，不发多余 CPU_ON。
///
/// `observe` 只控制 SGI3 诊断；双发观察在各核首次推进时采样，不证明第二发
/// 是否已经合并。功能性探针均要求每个目标核独立推进。
pub fn smp_bringup(efi_boot: bool, observe: bool) {
    // 非默认 virt 板的 EFI/handoff 路（PSCI conduit / MADT 亲和拓扑归真板固件管）仍保持单核安全门；
    // QEMU virt EFI 生产镜像（HVF/TCG）与 `-kernel` 同样在 EL1 通过 HVC 提供 PSCI CPU_ON，
    // 放行副核拉起（单核 `-smp 1` 时 `gic::cpu_count() == 1` 自动零副作用退出）。
    if efi_boot && (crate::alt_board() || crate::high_mmio()) {
        uart_puts(b"SMP: skip (EFI non-virt handoff boot)\n");
        return;
    }
    let el = boot_el();
    if el != 1 {
        uart_puts(b"SMP: skip (boot el=");
        uart_put_dec(el);
        uart_puts(b"; HVC conduit = default machine only, S-1 box)\n");
        return;
    }
    // SAFETY: 读链接期定值指针字（高半 .rodata，无副作用）；同时把主核写入的
    // `GIC_VERSION` 缓存行刷至 PoC，确保非一致性真机副核在开 MMU 前按 PA 直读可见。
    unsafe {
        let gv_va = (&raw const crate::gic::GIC_VERSION) as usize;
        asm!("dc cvac, {}", "dsb sy", in(reg) gv_va, options(nostack, preserves_flags));
    }
    let entry_pa = unsafe { (&raw const __smp_sec_entry).read_volatile() } as usize;
    // Wave 2BE/2CE：多核 bring-up 逐核尝试 1..MAX_CPUS_V2；某个逻辑核缺席
    // 不再截断后续核，成功核由 bring_up_one 发布到 HAL authoritative mask。
    let mut brought_up: usize = 0;
    // SAFETY: 主核启动单写窗，GIC 与默认 virt MMIO 已初始化，副核均未 release。
    let slots = unsafe { crate::gic::cpu_count() };
    for cpu in 1..slots {
        if !bring_up_one(cpu, entry_pa) {
            continue;
        }
        // bring_up_one 已发布 HAL 在线位；TLB 直接使用该位图。
        brought_up += 1;
    }
    if brought_up == 0 {
        return;
    }
    // 不调用 set_nr_cpus：它会把稀疏成功集合错误压成低位连续掩码。
    let online = online_cpu_mask();
    let secondary_mask = online & !1u32;
    let nr_secondaries = secondary_mask.count_ones();
    // 状态谓词全过才打标记（4-5a 纪律）：非竞速——两心跳都是内存状态断言。
    uart_puts(b"SMP ok ncores=");
    uart_put_dec(nr_cpus() as u64);
    uart_puts(b"\n");
    // S-3a probe ①：只向真实在线副核发送，避免 sparse {0,31} 被压成 bit1。
    let sgi_mask = secondary_mask;
    let sgi = ReceiptProbe::new(sgi_mask, crate::trap::sgi_count);
    // SAFETY: MMIO 写；boot DAIF 屏蔽窗内（发不等收）。
    if sgi_mask != 0 {
        unsafe {
            crate::gic::send_sgi(
                crate::gic::SGI_RESCHEDULE,
                crate::gic::SgiTarget::List(sgi_mask),
            )
        };
    }
    // S-3a probe ②：收讫状态谓词等待（HB2 同款 wait_secs——非竞速，命中才打
    // 标记；smoke-smp 按相断言 `SGI ok` 恰一次）。超时 = 链断 loud。
    if let Some(n) = sgi.wait() {
        uart_puts(b"SGI ok n=");
        uart_put_dec(n as u64);
        uart_puts(b"\n");
    } else {
        uart_puts(b"SMP: FAIL sgi timeout\n");
    }
    // SGI3 观察轮不进入生产形和必过的 SGI/SGI2 收讫判据。
    if observe {
        // S-3a probe ③：形态 + pending 合并语义观测（观察轮——实测入母案后 SGI
        // 观测面收官；`SGI3` 前缀与 `SGI ok`/`SMP: FAIL` 断言面零碰撞，观察行
        // 不进 smoke 断言）。bringup 全程 boot DAIF 屏蔽（main.rs 装载序：全
        // spawn/回调注册后、arm_slice/enable_irq 前）。
        //
        // 观测 1——Others(0b01)：除己外全体 = 全部在线副核。SAFETY: MMIO 写；
        // DAIF 屏蔽窗内（发不等收）。
        let others = ReceiptProbe::new(secondary_mask, crate::trap::sgi_count);
        unsafe {
            crate::gic::send_sgi(crate::gic::SGI_RESCHEDULE, crate::gic::SgiTarget::Others)
        };
        if let Some(n) = others.wait() {
            uart_puts(b"SGI3 others ok n=");
            uart_put_dec(n as u64);
            uart_puts(b"\n");
        } else {
            uart_puts(b"SGI3 others timeout\n");
        }
        // 观测 2——同源双发合并：背靠背两发不等首投递。GICv2 同源 SGI 共享一个
        // pending 位 → 次发合并（计数 +1）；实测可能 delta=n（合并）/delta=2n
        // （逐发竞速胜出）。首次收齐时的计数只是下界。SAFETY: 双发 SGI，DAIF 屏蔽。
        let merge = ReceiptProbe::new(secondary_mask, crate::trap::sgi_count);
        unsafe {
            crate::gic::send_sgi(crate::gic::SGI_RESCHEDULE, crate::gic::SgiTarget::List(sgi_mask));
            crate::gic::send_sgi(crate::gic::SGI_RESCHEDULE, crate::gic::SgiTarget::List(sgi_mask));
        }
        if let Some(delta) = merge.wait() {
            uart_puts(b"SGI3 merge ok n=");
            uart_put_dec(delta as u64);
            if delta < 2 * nr_secondaries {
                uart_puts(b" pending-or-merged");
            }
            uart_puts(b"\n");
        } else {
            uart_puts(b"SGI3 merge timeout\n");
        }
        // 观测 3——Self(0b10)：仅发送核自身。CPU0 屏蔽窗内发送 → 不投递、
        // pending 锁存本核 bank（ISPENDR0 直读自证）；boot 尾 enable_irq 后才
        // 投递。「先发后解蔽不丢」发端版，与 probe ① 收端版互补。首跑实测
        // pending=0（≠预期 1）——补 seen/daif_i 观测位定谳：seen=4 → 未投递
        // 且未锁存（Self filter 路径疑点）；seen=5/daif_i=1 → 窗内被解蔽、
        // 即发即消费。
        // SAFETY: MMIO 写；DAIF 屏蔽窗内。
        unsafe {
            crate::gic::send_sgi(crate::gic::SGI_RESCHEDULE, crate::gic::SgiTarget::Self_)
        };
        uart_puts(b"SGI3 self ok pending=");
        uart_put_dec(
            crate::gic::sgi_pending_this_core(crate::gic::SGI_RESCHEDULE as usize) as u64,
        );
        uart_puts(b" seen=");
        uart_put_dec(crate::trap::sgi_total() as u64);
        uart_puts(b" daif_i=");
        uart_put_dec(crate::kern_lock::irq_enabled() as u64);
        uart_puts(b"\n");
    }
    // S-4 4-1 probe ④：TLB shootdown 回执链——给在线副核置起请求后裸发 SGI #2 Others
    // （probe 专用无闩形态；生产面 = broadcast() 闩 + dispatch 尾等待，4-2 接线）→ 全部
    // 在线副核 handler 全量本地失效 + 回执计数。等待 = wait_secs 内存状态谓词（4-5a
    // 非竞速纪律）——boot DAIF 屏蔽窗内不依赖本核 IRQ 开，副核 handler 侧置位。
    // `SGI2 ok n=` 恰一次 = smoke-smp 裸相断言源（S-4 §2 4-1 验收；Wave 2BH 起全域化——
    // 副核面从 CPU1 单核扩为 1..nr_cpus-1；2026-12-08 起收端只认在席请求，须先置再发）。
    {
        let ack = ReceiptProbe::new(secondary_mask, crate::tlbshoot::ack_count);
        crate::tlbshoot::probe_shoot_others();
        if let Some(n) = ack.wait() {
            uart_puts(b"SGI2 ok n=");
            uart_put_dec(n as u64);
            uart_puts(b"\n");
        } else {
            uart_puts(b"SMP: FAIL sgi2 timeout\n");
        }
    }
}
