//! 6.2 RSP kernel leg：显式 debug-gift + eng/userdebug 双门控的软件 BRK + 单步
//! 调试靶，经 UART0 既有调试通道上的裸 RSP 帧提供停点/继续/单步（ktest 自检
//! 窗的 `opt/berry/debug-stub` 服务器 `debug_stub.rs` 原样不动，语义不弱化）。
//!
//! 硬裁决（`docs/整顿切片池-v1.0.md` 6.2、`docs/BerryOS全栈整顿总纲-v1.0.md`
//! 轮 09）：
//! - 仅 fw_cfg `opt/berry/debug-gift`（恰 1 字节 `1`）**且** `opt/berry/build-type`
//!   ∈ {`eng`, `userdebug`} 同时成立，才注册异常回调并装配调试靶用户任务；
//!   production（无 gift）零入口、零 `DEBUG` 标记。
//! - v1 = 软件 BRK（`BRK #0xF000`）+ 单步（PSTATE.SS，`MDSCR_EL1.SS` 跨步前
//!   按需开、步到即关）；
//!   硬件断点/观察点只经 trapface decode，不设、不声称。
//! - L0 syscall 表不变，无新 syscall；不借 console 句柄。
//! - 停止报告只取活 TrapFrame（pc/sp/x0..x30/cpsr），104B `DebugStopRecord`
//!   布局不变，绝不伪造。
//! - 只截获本靶立即数的 EL0 BRK 与本模块武装过的单步异常；其余 BRK（内核
//!   `brk #0x42` 自检、用户态其他自陷）与未武装单步沿既有 G1.5 杀链逐位不变。
//!   出错帧须三重身份齐备（TTBR0、ASID 等于靶进程且 PC 落其 code 区）；RSP
//!   线程号 = 靶进程 ASID（分配器永久保留 0），`DEBUG target … asid=` 行公布。
//! - 坏帧/断连/静默超时恢复原执行；会话（含最后停止记录）留在内核不丢。
//! - 唯一客户端 = host `berry rsp` 会话；会话期 UART0 即调试通道，其余核的
//!   串口输出是帧外杂字节（RSP 解码器按协议丢弃；UART0 无 TX 锁，SMP 下他核
//!   日志可能插入帧内——v1 只在 `-smp 1` 实证）。
//!
//! v1 边界：调试靶 = 本模块装配的单个 EL0 任务（断点只落它自己的 code VMO，
//! 经内核直映射改写——不依赖任何任务的 TTBR0，PAN 开启的硬件上同样成立）；
//! 单停点所有者（另一核同时在会话里时本核走原异常策略）；跨步期间帧屏蔽
//! IRQ（eret 到步异常之间不被调度切走，SS/MDSCR 半武装状态不落到别的任务）；
//! 单步控制在 boot CPU 的 MDSCR 上开（`-smp 1` 验收）。
use berry_hal_aarch64::trap::TrapFrame;
use berry_mm::va::{PAGE_SIZE, phys_to_virt};
use berry_rspproto::aarch64;
use berry_rspproto::packet::ThreadId;
use berry_rspproto::probe::{ByteTransport, DebugTarget, ExecutionResult, Session, SessionState};
use berry_trapface::debug::{
    DebugStopRecord, EC_BRK_AARCH64, EC_SW_STEP_LOWER, PSTATE_SS, SOFTWARE_BREAKPOINT_IMM,
    SOFTWARE_BREAKPOINT_WORD, SoftwareBreakpointTable, brk_imm,
};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use crate::handle::HandleTable;
use crate::user::{self, UserProcess};

/// 显式调试礼物（fw_cfg 具名文件，恰 1 字节 `1`）。缺席 = production。
const DEBUG_GIFT: &str = "opt/berry/debug-gift";
/// 构建档（fw_cfg 字符串）：只有 `eng`/`userdebug` 过门；`user`/缺席/其他一律拒。
const BUILD_TYPE: &str = "opt/berry/build-type";
/// 静默恢复窗：自上一字节起 15s 无宿主请求即恢复原执行（ktest 旧服务器总窗同量级）。
const IDLE_BUDGET_S: u64 = 15;
/// PSTATE.I（IRQ 屏蔽）。
const PSTATE_I: u64 = 1 << 7;

static ARMED: AtomicBool = AtomicBool::new(false);
/// 单停点所有者：异常上下文不可睡等，拿不到即让给既有异常策略。
static SESSION_LOCK: AtomicBool = AtomicBool::new(false);
static GENERATION: AtomicU64 = AtomicU64::new(1);
/// 本模块在停驻帧上武装过 PSTATE.SS（下一次 EL0 单步异常才是我们的）。
static STEPPING: AtomicBool = AtomicBool::new(false);
/// 本次单步只为跨过断点指令并重臂，不报停点。
static STEP_OVER: AtomicBool = AtomicBool::new(false);
/// 跨步后要重臂的断点地址。
static PENDING_REARM: AtomicU64 = AtomicU64::new(0);
/// 跨步期间由本模块屏蔽了帧的 PSTATE.I（恢复时还原）。
static STEP_IRQ_MASKED: AtomicBool = AtomicBool::new(false);
/// 上次恢复是宿主 `c`/`s` 请求（下一次停点由停止包主动应答，RSP 手册口径）。
static RESUMED_BY_HOST: AtomicBool = AtomicBool::new(false);
/// 调试靶进程（`*const UserProcess`，spawn 后只读）。
static TARGET: AtomicUsize = AtomicUsize::new(0);
static mut BREAKPOINTS: SoftwareBreakpointTable = SoftwareBreakpointTable::new();
static mut SESSION: Option<Session> = None;

/// 当前异常级（CurrentEL[3:2]）。
fn current_el() -> u64 {
    let el: u64;
    // SAFETY: 读 CurrentEL 无副作用。
    unsafe {
        core::arch::asm!("mrs {}, CurrentEL", out(reg) el, options(nomem, nostack, preserves_flags))
    };
    (el >> 2) & 3
}

/// 单步控制可达性：仅 EL1 可写 `MDSCR_EL1`；OS Lock 置位时单步被架构屏蔽，
/// 如实拒门。此处只探测，不开 SS——`MDSCR_EL1.SS` 只在真正要跨一步时开、
/// 步到即关（见 [`set_step_control`]）。
fn single_step_reachable() -> bool {
    let (mut mdscr, osdlr): (u64, u64);
    // SAFETY: EL1 读 MDSCR_EL1/OSDLR_EL1（CurrentEL==1 已由调用方核定）。
    unsafe {
        core::arch::asm!("mrs {}, mdscr_el1", "mrs {}, osdlr_el1", out(reg) mdscr, out(reg) osdlr, options(nomem, nostack, preserves_flags));
    }
    osdlr & 0b11 == 0 && mdscr & 1 == 0
}

/// 开/关软件单步控制（`MDSCR_EL1.SS`，本核）。**不能常开**：SS=1 期间每一条
/// EL0 指令执行完都会产生单步异常（QEMU TCG 实测：目标入口首指令即报
/// EC=0x32 而非 BRK）——只在停驻帧即将跨一步前置 1，步到（或任何不跨步的
/// 恢复/分离）清 0。与 Linux `kernel_enable_single_step` 同款「按需开」。
fn set_step_control(on: bool) {
    let mut mdscr: u64;
    // SAFETY: EL1 读改写 MDSCR_EL1 的 SS 位（bit 0），其余位原值。
    unsafe {
        core::arch::asm!("mrs {}, mdscr_el1", out(reg) mdscr, options(nomem, nostack, preserves_flags));
        mdscr = if on { mdscr | 1 } else { mdscr & !1 };
        core::arch::asm!("msr mdscr_el1, {}", "isb", in(reg) mdscr, options(nomem, nostack, preserves_flags));
    }
}

/// boot 早期（`PROD_FORM` 定形后、任何用户任务前）过双门；过门才注册异常回调。
/// 无 gift 键 = production：零输出、零注册。
pub fn init() {
    let Some(gift) = berry_hal_aarch64::fwcfg::find_file(DEBUG_GIFT) else {
        return;
    };
    let mut g = [0u8; 1];
    if gift.size != 1 || !berry_hal_aarch64::fwcfg::read_to(&gift, &mut g) || g != *b"1" {
        berry_hal_aarch64::uart_puts(b"DEBUG gift refused malformed\n");
        return;
    }
    let mut b = [0u8; 16];
    let ty: &[u8] = match berry_hal_aarch64::fwcfg::find_file(BUILD_TYPE) {
        Some(e)
            if e.size as usize <= b.len()
                && berry_hal_aarch64::fwcfg::read_to(&e, &mut b[..e.size as usize]) =>
        {
            &b[..e.size as usize]
        }
        Some(_) => b"<too-long>",
        None => b"absent",
    };
    if ty != b"eng" && ty != b"userdebug" {
        berry_hal_aarch64::uart_puts(b"DEBUG gift refused build=");
        berry_hal_aarch64::uart_puts(ty);
        berry_hal_aarch64::uart_puts(b"\n");
        return;
    }
    if current_el() != 1 || !single_step_reachable() {
        berry_hal_aarch64::uart_puts(b"DEBUG gift refused el-or-osdlr\n");
        return;
    }
    ARMED.store(true, Ordering::Release);
    berry_hal_aarch64::set_debug_trap(debug_trap);
    berry_hal_aarch64::uart_puts(b"DEBUG gate on build=");
    berry_hal_aarch64::uart_puts(ty);
    berry_hal_aarch64::uart_puts(b"\nDEBUG ready\n");
}

/// 双门已过（装配调试靶与截获异常的共同前提）。
pub fn armed() -> bool {
    ARMED.load(Ordering::Acquire)
}

/// 调试靶用户 VA → 后备物理地址（只认它自己 code 区内 4 字节对齐的字）。
fn code_pa(va: u64) -> Option<usize> {
    let a = usize::try_from(va).ok()?;
    let t = target()?;
    let off = a.checked_sub(user::USER_CODE_VA)?;
    if off & 3 != 0 || off.checked_add(4)? > t.code_len() {
        return None;
    }
    Some(t.code_page_pa(off / PAGE_SIZE)? + (off & (PAGE_SIZE - 1)))
}

fn target() -> Option<&'static UserProcess> {
    let p = TARGET.load(Ordering::Acquire);
    if p == 0 {
        return None;
    }
    // SAFETY: spawn 时发布的 `&'static UserProcess` 指针（泄漏形，装配后不再
    // 有可变借用），此后只读。
    Some(unsafe { &*(p as *const UserProcess) })
}

unsafe fn read_word(va: u64) -> Option<u32> {
    // SAFETY: code_pa 已核界并经 VMO 账取后备页（已提交）；内核直映射读 4 字节。
    unsafe {
        Some(core::ptr::read_volatile(
            phys_to_virt(code_pa(va)?) as *const u32
        ))
    }
}

unsafe fn write_word(va: u64, word: u32) -> bool {
    let Some(pa) = code_pa(va) else { return false };
    // SAFETY: 同上，直映射写 4 字节；随后对该页做 PoU 指令缓存同步（已映射
    // 用户页被内核改写后的取指一致性，`vmo::Vmo::write` 同款）。
    unsafe {
        core::ptr::write_volatile(phys_to_virt(pa) as *mut u32, word);
        crate::vmar::icache_sync_page(pa & !(PAGE_SIZE - 1));
    }
    true
}

/// 断点表的可变借用——仅单停点所有者（或 boot 单线程 spawn 窗）调用。
unsafe fn table() -> &'static mut SoftwareBreakpointTable {
    // SAFETY: 见函数头注；无并发可变借用。
    unsafe { &mut *core::ptr::addr_of_mut!(BREAKPOINTS) }
}

/// 装配调试靶：一个无句柄的 EL0 任务，入口处植入 attach 断点（首停 = 会话
/// 入口），并公布内核选定的宿主断点地址。未过门零行为。
pub fn spawn() {
    if !armed() {
        return;
    }
    let up = user::UserProcess::build(user::user_dbg_target_code(), 0);
    let ht: &'static mut HandleTable =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(HandleTable::new()));
    let attach = (user::USER_CODE_VA + user::DBG_TARGET_ATTACH_OFF) as u64;
    let bp = (user::USER_CODE_VA + user::DBG_TARGET_BP_OFF) as u64;
    let up: &'static UserProcess = up;
    TARGET.store(up as *const UserProcess as usize, Ordering::Release);
    // SAFETY: boot 单线程屏蔽窗；表与靶页此刻只本核可达。
    let armed_ok = unsafe {
        read_word(attach)
            .filter(|orig| table().insert(attach, *orig, SOFTWARE_BREAKPOINT_IMM))
            .is_some_and(|_| write_word(attach, SOFTWARE_BREAKPOINT_WORD))
    };
    if !armed_ok {
        TARGET.store(0, Ordering::Release);
        berry_hal_aarch64::uart_puts(b"DEBUG target refused attach\n");
        return;
    }
    berry_sched::spawn_user(
        user::USER_CODE_VA,
        0,
        up.stack_top,
        b"rsp_target",
        up.ttbr0_pa,
        up.asid,
        ht as *mut HandleTable as usize,
    );
    berry_hal_aarch64::uart_puts(b"DEBUG target entry=0x");
    berry_hal_aarch64::uart_put_hex64(attach);
    berry_hal_aarch64::uart_puts(b" addr=0x");
    berry_hal_aarch64::uart_put_hex64(bp);
    // RSP 线程号 = 靶进程的 ASID（分配器永久保留 0，用户进程恒 ≥ 1）：真实、
    // 可核对的任务身份，而非写死的常量。
    berry_hal_aarch64::uart_puts(b" asid=0x");
    berry_hal_aarch64::uart_put_hex64(up.asid as u64);
    berry_hal_aarch64::uart_puts(b"\n");
}

struct Target<'a> {
    frame: &'a mut TrapFrame,
}

impl Target<'_> {
    /// 恢复前的断点簿记：PC 压在活动断点上就先还原原指令并记下待重臂地址，
    /// 再以一次隐式单步跨过它；宿主单步请求同样置 SS。
    fn prepare_resume(&mut self, stepping: bool) {
        let pc = self.frame.elr;
        // SAFETY: 单停点所有者语境。
        let on_breakpoint = unsafe { table().active_at(pc) };
        if on_breakpoint || stepping {
            if on_breakpoint {
                // SAFETY: 同上。
                unsafe {
                    if let Some(original) = table().suspend(pc) {
                        write_word(pc, original);
                    }
                }
                PENDING_REARM.store(pc, Ordering::Release);
            }
            STEP_OVER.store(!stepping, Ordering::Release);
            STEPPING.store(true, Ordering::Release);
            set_step_control(true);
            self.frame.spsr |= PSTATE_SS;
            // 跨步全程屏蔽 IRQ：eret 之后、步异常之前不允许被调度切走，否则
            // 半武装的 SS/MDSCR 状态会落到别的任务头上。靶的 EL0 入口恒 I=0，
            // 恢复普通执行时由 [`unmask_step_irq`] 还原。
            if self.frame.spsr & PSTATE_I == 0 {
                self.frame.spsr |= PSTATE_I;
                STEP_IRQ_MASKED.store(true, Ordering::Release);
            }
        } else {
            STEP_OVER.store(false, Ordering::Release);
            set_step_control(false);
            self.frame.spsr &= !PSTATE_SS;
            unmask_step_irq(self.frame);
        }
    }
}

/// 跨步期间屏蔽的 IRQ 在帧恢复普通执行时还原（继续、静默跨步、恢复三路共用）。
fn unmask_step_irq(frame: &mut TrapFrame) {
    if STEP_IRQ_MASKED.swap(false, Ordering::AcqRel) {
        frame.spsr &= !PSTATE_I;
    }
}

impl DebugTarget for Target<'_> {
    fn continue_thread(&mut self, _thread: ThreadId, _generation: u64) -> ExecutionResult {
        self.prepare_resume(false);
        RESUMED_BY_HOST.store(true, Ordering::Release);
        ExecutionResult::Running
    }

    fn step_thread(&mut self, _thread: ThreadId, _generation: u64) -> ExecutionResult {
        self.prepare_resume(true);
        RESUMED_BY_HOST.store(true, Ordering::Release);
        ExecutionResult::Running
    }

    fn restore_execution(&mut self, _thread: ThreadId, _generation: u64) {
        RESUMED_BY_HOST.store(false, Ordering::Release);
        self.prepare_resume(false);
    }

    fn insert_breakpoint(&mut self, addr: u64, kind: u64) -> bool {
        if kind != 4 || code_pa(addr).is_none() {
            return false;
        }
        // SAFETY: 单停点所有者语境；code_pa 已核界。
        unsafe {
            if table().active_at(addr) {
                return true; // 幂等
            }
            let Some(original) = read_word(addr) else {
                return false;
            };
            table().insert(addr, original, SOFTWARE_BREAKPOINT_IMM)
                && write_word(addr, SOFTWARE_BREAKPOINT_WORD)
        }
    }

    fn remove_breakpoint(&mut self, addr: u64, kind: u64) -> bool {
        if kind != 4 || code_pa(addr).is_none() {
            return false;
        }
        // SAFETY: 同上。
        unsafe {
            let Some(original) = table().remove(addr) else {
                return false;
            };
            let _ = PENDING_REARM.compare_exchange(addr, 0, Ordering::AcqRel, Ordering::Acquire);
            write_word(addr, original)
        }
    }

    fn read_registers(&mut self, out: &mut [u8; aarch64::G_LEN]) -> bool {
        for (num, reg) in self.frame.regs.iter().enumerate() {
            aarch64::write(out, num as u32, *reg);
        }
        aarch64::write(out, aarch64::SP, self.frame.sp);
        aarch64::write(out, aarch64::PC, self.frame.elr);
        aarch64::write(out, aarch64::CPSR, self.frame.spsr & 0xffff_ffff);
        true
    }
}

/// UART0 调试通道的字节传输：读尽 RX 保持寄存器里的字节，静默满窗返回 0
/// （会话视为断连 → 恢复原执行）。
struct UartTransport {
    last: u64,
    budget: u64,
}

impl UartTransport {
    fn new() -> Self {
        Self {
            last: berry_hal_aarch64::timer::cntvct(),
            budget: berry_hal_aarch64::timer::cntfrq().saturating_mul(IDLE_BUDGET_S),
        }
    }
}

impl ByteTransport for UartTransport {
    type Error = ();

    fn read(&mut self, out: &mut [u8]) -> Result<usize, Self::Error> {
        loop {
            let mut n = 0;
            while n < out.len() && berry_hal_aarch64::uart::rx_has_byte() {
                out[n] = berry_hal_aarch64::uart::rx_read_byte();
                n += 1;
            }
            if n != 0 {
                self.last = berry_hal_aarch64::timer::cntvct();
                return Ok(n);
            }
            if berry_hal_aarch64::timer::cntvct().wrapping_sub(self.last) >= self.budget {
                return Ok(0);
            }
            core::hint::spin_loop();
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        for &b in bytes {
            berry_hal_aarch64::uart_putc(b);
        }
        self.last = berry_hal_aarch64::timer::cntvct();
        Ok(())
    }
}

fn put_hex_line(key: &[u8], v: u64) {
    berry_hal_aarch64::uart_puts(key);
    berry_hal_aarch64::uart_put_hex64(v);
}

/// 停点行（人类可读回执，与帧化停止包并行的加法面）：只打活帧里的值。
fn print_stop(tf: &TrapFrame, kind: &str) {
    berry_hal_aarch64::uart_puts(b"DEBUG stop kind=");
    berry_hal_aarch64::uart_puts(kind.as_bytes());
    put_hex_line(b" pc=0x", tf.elr);
    put_hex_line(b" sp=0x", tf.sp);
    put_hex_line(b" cpsr=0x", tf.spsr & 0xffff_ffff);
    for (i, reg) in tf.regs.iter().enumerate() {
        berry_hal_aarch64::uart_puts(b" x");
        berry_hal_aarch64::uart_put_dec(i as u64);
        berry_hal_aarch64::uart_puts(b"=0x");
        berry_hal_aarch64::uart_put_hex64(*reg);
    }
    berry_hal_aarch64::uart_putc(b'\n');
}

/// 分离收场：还原全部断点、关门（此后本靴再无调试入口）。
unsafe fn detach_cleanup() {
    // SAFETY: 单停点所有者语境。
    unsafe {
        let slots = *table().slots();
        for slot in slots {
            if slot.addr != 0 {
                write_word(slot.addr, slot.original);
            }
        }
        *table() = SoftwareBreakpointTable::new();
    }
    PENDING_REARM.store(0, Ordering::Release);
    STEP_OVER.store(false, Ordering::Release);
    STEPPING.store(false, Ordering::Release);
    STEP_IRQ_MASKED.store(false, Ordering::Release);
    set_step_control(false);
    ARMED.store(false, Ordering::Release);
    berry_hal_aarch64::uart_puts(b"DEBUG detached\n");
}

/// EL0 同步异常臂的调试回调（HAL 槽调用）。只在双门已过、且异常确属本靶
/// （EL0 `BRK #0xF000` 或本模块武装的单步）时消费该帧；其余一律 `false`。
pub unsafe extern "C" fn debug_trap(tf: &mut TrapFrame) -> bool {
    if !armed() {
        return false;
    }
    let from_el0 = tf.spsr & 0xf == 0;
    let ec = berry_trapface::ec_of(tf.esr);
    // 只有调试靶自己的帧才算：出错任务的 TTBR0 与 ASID 须等于靶进程的页表
    // 根与 ASID，且 PC 落在靶的 code 区内——其他 EL0 任务即便执行同立即数
    // 的 BRK（或在靶跨步期间被误步进）也一律走原异常策略。
    let owns_frame = target().is_some_and(|t| {
        t.ttbr0_pa == berry_hal_aarch64::current_ttbr0_pa()
            && t.asid == berry_hal_aarch64::current_asid()
            && code_pa(tf.elr).is_some()
    });
    let step_done =
        owns_frame && from_el0 && ec == EC_SW_STEP_LOWER && STEPPING.swap(false, Ordering::AcqRel);
    if step_done {
        // 步到即关：此后任何 EL0 指令不再产生单步异常（恢复/分离路径同样关）。
        set_step_control(false);
    }
    let brk_hit = owns_frame
        && from_el0
        && ec == EC_BRK_AARCH64
        && brk_imm(tf.esr) == SOFTWARE_BREAKPOINT_IMM;
    if !step_done && !brk_hit {
        return false;
    }
    if SESSION_LOCK
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return false;
    }
    // SAFETY: 已是单停点所有者；下方只触碰会话静态与活帧。
    let served = unsafe { serve(tf, step_done) };
    SESSION_LOCK.store(false, Ordering::Release);
    served
}

unsafe fn serve(tf: &mut TrapFrame, step_done: bool) -> bool {
    // 跨步完成：先把跨过的断点重臂。
    let pending = PENDING_REARM.swap(0, Ordering::AcqRel);
    if step_done {
        tf.spsr &= !PSTATE_SS;
    }
    if step_done && pending != 0 {
        // SAFETY: 单停点所有者。
        unsafe {
            if let Some(word) = table().rearm(pending) {
                write_word(pending, word);
            }
        }
    }
    // 受 continue/恢复之托的隐式跨步：不报停点，帧继续跑（SS 已被硬件清）。
    if step_done && STEP_OVER.swap(false, Ordering::AcqRel) {
        tf.spsr &= !PSTATE_SS;
        unmask_step_irq(tf);
        return true;
    }
    let record = DebugStopRecord::from_trap(
        tf.elr,
        tf.sp,
        tf.esr,
        tf.far,
        true,
        [
            tf.regs[0], tf.regs[1], tf.regs[2], tf.regs[3], tf.regs[4], tf.regs[5], tf.regs[6],
            tf.regs[7],
        ],
    );
    let mut bytes = [0u8; DebugStopRecord::WIRE_LEN];
    record.encode(&mut bytes);
    let generation = GENERATION.fetch_add(1, Ordering::AcqRel).max(1);
    // 会话线程号 = 调试靶进程的 ASID（`DEBUG target … asid=` 行公布，宿主可核）。
    let thread = ThreadId::new(target().map_or(0, |t| u64::from(t.asid)));
    if thread.tid == 0 {
        return false;
    }
    print_stop(tf, if step_done { "step" } else { "swbreak" });
    let resumed = RESUMED_BY_HOST.swap(false, Ordering::AcqRel);
    let mut target = Target { frame: tf };
    let mut transport = UartTransport::new();
    // SAFETY: 单停点所有者；会话静态只在此窗内借用。
    let opened = unsafe {
        let slot = &mut *core::ptr::addr_of_mut!(SESSION);
        match slot {
            None => {
                let session = Session::new(thread, generation, record);
                if resumed {
                    let _ = session.announce_stop(&mut transport);
                }
                *slot = Some(session);
                true
            }
            Some(session) => {
                if session.state() == SessionState::Detached
                    || !session.restop(thread, generation, &bytes)
                {
                    false
                } else if resumed {
                    session.announce_stop(&mut transport).is_ok()
                } else {
                    true
                }
            }
        }
    };
    if !opened {
        return false;
    }
    // SAFETY: 同上；pump 只经 Target 钩子改活帧与会话静态。
    let final_state = unsafe {
        let session = (*core::ptr::addr_of_mut!(SESSION))
            .as_mut()
            .expect("session just initialised");
        loop {
            let _ = session.pump(&mut transport, &mut target);
            match session.state() {
                SessionState::Stopped => continue, // 元数据查询/断点增删后仍停驻
                SessionState::Running => break SessionState::Running,
                SessionState::Detached => break SessionState::Detached,
            }
        }
    };
    if final_state == SessionState::Detached {
        // SAFETY: 单停点所有者。
        unsafe { detach_cleanup() };
    }
    true
}
