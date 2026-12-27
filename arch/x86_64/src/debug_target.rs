//! 6.8: one synchronous CPL3 diagnostic task, before the EFI shell is mapped.
//! No scheduler or PCIDs in the preview: the task owns a private page-table
//! root for its whole lifetime. Its physical frame number is the RSP thread id.
//! Only the published instruction can be patched; no arbitrary memory access.

use super::{
    asm, dump_reg, enter_user, global_asm, inb, pml4, put_dec, rdmsr, serial_putc, serial_puts,
    sysret_init, wrmsr, x86_trace::DebugGate, ExcFrame, COM1, IDT, MSR_EFER, SYS_DONE,
};
use berry_rspproto::packet::ThreadId;
use berry_rspproto::probe::{ByteTransport, DebugTarget, ExecutionResult, Session, SessionState};
use berry_rspproto::x86_64;
use berry_trapface::debug::{DebugStopKind, DebugStopRecord};
use core::ptr::{addr_of, addr_of_mut, null_mut};
use core::sync::atomic::{AtomicPtr, Ordering};

const PAGE: usize = 4096;
const ENTRY: u64 = 1 << 39; // private PML4[1], separate from the supervisor identity map
const TF: u64 = 1 << 8;
const INT3: u8 = 0xcc;
const SCRATCH: usize = 6 * PAGE; // four paging structures, code, stack
const _: () = assert!(SCRATCH <= super::bsh_start::SIZE);

// A one-shot attach INT3 replaces the initial NOP. The host must install the
// second breakpoint itself. The straight-line INCs make both RIP and RAX
// observable across real TF traps. Exit through the existing probe DONE path.
global_asm!(
    ".pushsection .rodata",
    ".globl rsp_start, rsp_point, rsp_exit, rsp_end",
    "rsp_start:",
    "nop",
    "mov eax, 0x12345678",
    "rsp_point:",
    ".rept 32",
    "inc rax",
    ".endr",
    "mov eax, {done}",
    "rsp_exit:",
    "syscall",
    "ud2",
    "rsp_end:",
    ".popsection",
    done = const SYS_DONE,
);
extern "C" {
    static rsp_start: u8;
    static rsp_point: u8;
    static rsp_exit: u8;
    static rsp_end: u8;
}

struct State {
    root: usize,
    session: Option<Session>,
    control: Control,
}

struct Control {
    bp: u64,
    // Supervisor alias of exactly rsp_point, never a caller-supplied pointer.
    byte: *mut u8,
    original: u8,
    installed: bool,
    stepping: bool,
    rearm: bool,
    silent: bool,
    closed: bool,
}

// Only published during enter_user. A trap takes exclusive ownership until
// IRET; a nested exception or an unrelated task retains the default policy.
static ACTIVE: AtomicPtr<State> = AtomicPtr::new(null_mut());

fn cr3() -> usize {
    let value: usize;
    // SAFETY: read-only CPL0 operation; the EFI preview doesn't use PCIDs.
    unsafe { asm!("mov {}, cr3", out(reg) value, options(nostack, preserves_flags)) };
    value
}

/// SAFETY: single CPU, IRQs off, `base` is the loader-reserved and validated
/// shell window, no user mappings or shell context installed yet.
pub(super) unsafe fn boot(gate: DebugGate, base: usize) {
    let build = match gate {
        DebugGate::Absent => return,
        DebugGate::Refused(reason) => {
            serial_puts(b"DEBUG gift refused ");
            serial_puts(reason);
            serial_putc(b'\n');
            return;
        }
        DebugGate::Granted(build) => build,
    };
    let old = cr3();
    let start = addr_of!(rsp_start) as usize;
    let len = addr_of!(rsp_end) as usize - start;
    let point = addr_of!(rsp_point) as usize - start;
    let cpuid = core::arch::x86_64::__cpuid;
    if old != addr_of!(pml4) as usize
        || len > PAGE
        || point >= len
        || point == 0
        || cpuid(0x8000_0000).eax < 0x8000_0001
        || cpuid(0x8000_0001).edx & (1 << 20) == 0
    {
        serial_puts(b"DEBUG target refused geometry-or-nx\n");
        return;
    }
    // Only the low supervisor branch is inherited. U/S is clear at the root,
    // including for the kernel's writable alias of the RX instruction page.
    core::ptr::write_bytes(base as *mut u8, 0, SCRATCH);
    let l4 = base as *mut u64;
    let l3 = (base + PAGE) as *mut u64;
    let l2 = (base + 2 * PAGE) as *mut u64;
    let l1 = (base + 3 * PAGE) as *mut u64;
    let code = (base + 4 * PAGE) as *mut u8;
    let stack = base + 5 * PAGE;
    l4.write((old as *const u64).read_volatile() & !4);
    l4.add(1).write(l3 as u64 | 7);
    l3.write(l2 as u64 | 7);
    l2.write(l1 as u64 | 7);
    l1.write(code as u64 | 5);
    l1.add(2).write(stack as u64 | 7 | (1 << 63)); // guard between code and stack
    core::ptr::copy_nonoverlapping(start as *const u8, code, len);
    code.write_volatile(INT3);
    let byte = code.add(point);
    let mut state = State {
        root: base,
        session: None,
        control: Control {
            bp: ENTRY + point as u64,
            byte,
            original: byte.read_volatile(),
            installed: false,
            stepping: false,
            rearm: false,
            silent: false,
            closed: false,
        },
    };
    serial_puts(b"DEBUG gate on build=");
    serial_puts(build);
    serial_puts(b"\nDEBUG target");
    dump_reg(b"entry", ENTRY);
    dump_reg(b"addr", state.control.bp);
    dump_reg(b"cr3", base as u64);
    dump_reg(b"tid", (base / PAGE) as u64);
    serial_putc(b'\n');
    wrmsr(MSR_EFER, rdmsr(MSR_EFER) | (1 << 11));
    sysret_init(false);
    // Keep #DB DPL0 (processor-generated only). Permit CPL3 INT3 only during
    // this task. CR3 writes flush, and IRET serializes instruction fetches.
    let gate = addr_of_mut!(IDT[3].typ);
    let saved = gate.read_volatile();
    gate.write_volatile(saved | 0x60);
    ACTIVE.store(addr_of_mut!(state), Ordering::Release);
    asm!("mov cr3, {}", in(reg) base, options(nostack));
    enter_user(ENTRY as usize, ENTRY as usize + 3 * PAGE, 2, 0);
    asm!("mov cr3, {}", in(reg) old, options(nostack));
    ACTIVE.store(null_mut(), Ordering::Release);
    gate.write_volatile(saved);
    core::ptr::write_bytes(base as *mut u8, 0, SCRATCH);
    serial_puts(b"DEBUG target exited\n");
}

struct Target<'a> {
    frame: &'a mut ExcFrame,
    control: &'a mut Control,
}

impl Control {
    fn patch(&self, armed: bool) {
        // SAFETY: the supervisor alias is pinned until the task returns; only
        // this single, stopped CPU writes it. IRET serializes the next fetch.
        unsafe {
            self.byte
                .write_volatile(if armed { INT3 } else { self.original })
        };
    }
}

impl Target<'_> {
    fn resume(&mut self, step: bool) -> ExecutionResult {
        let c = &mut self.control;
        c.rearm = c.installed && self.frame.rip == c.bp;
        if c.rearm {
            c.patch(false);
        }
        // Never single-step into SYSCALL. Only the straight-line template
        // before the exit instruction is available to the debugger.
        let end = addr_of!(rsp_exit) as u64 - addr_of!(rsp_start) as u64;
        c.stepping = (step || c.rearm) && self.frame.rip < ENTRY + end;
        c.silent = !step;
        self.frame.rflags &= !TF;
        if c.stepping {
            self.frame.rflags |= TF;
        }
        ExecutionResult::Running
    }
}

impl DebugTarget for Target<'_> {
    fn target_xml(&self) -> &'static [u8] {
        x86_64::XML
    }

    fn read_register_block(&mut self, out: &mut [u8]) -> Option<usize> {
        x86_64::encode(&registers(self.frame), out)
    }

    fn continue_thread(&mut self, _: ThreadId, _: u64) -> ExecutionResult {
        self.resume(false)
    }
    fn step_thread(&mut self, _: ThreadId, _: u64) -> ExecutionResult {
        self.resume(true)
    }

    fn restore_execution(&mut self, _: ThreadId, _: u64) {
        let c = &mut self.control;
        c.patch(false);
        c.installed = false;
        c.closed = true;
        self.frame.rflags &= !TF;
    }

    fn insert_breakpoint(&mut self, addr: u64, kind: u64) -> bool {
        let c = &mut self.control;
        if kind != 1 || addr != c.bp {
            return false;
        }
        c.patch(true);
        c.installed = true;
        true
    }

    fn remove_breakpoint(&mut self, addr: u64, kind: u64) -> bool {
        let c = &mut self.control;
        if kind != 1 || addr != c.bp || !c.installed {
            return false;
        }
        c.patch(false);
        c.installed = false;
        true
    }
}

fn registers(f: &ExcFrame) -> [u64; 20] {
    [
        f.rax, f.rbx, f.rcx, f.rdx, f.rsi, f.rdi, f.rbp, f.rsp, f.r8, f.r9, f.r10, f.r11, f.r12,
        f.r13, f.r14, f.r15, f.rip, f.rflags, f.cs, f.ss,
    ]
}

struct Com1;

impl ByteTransport for Com1 {
    type Error = ();

    fn read(&mut self, out: &mut [u8]) -> Result<usize, ()> {
        // SAFETY: this is the sole COM1 reader before bsh. Bound idle time in
        // TSC ticks (no IRQs or timer service yet). One byte per pump keeps
        // trailing packets out of a session that has just resumed.
        unsafe {
            let start = core::arch::x86_64::_rdtsc();
            while core::arch::x86_64::_rdtsc().wrapping_sub(start) < 8_000_000_000 {
                let status = inb(COM1 + 5);
                if status & 0x1e != 0 {
                    break;
                }
                if status & 1 != 0 {
                    out[0] = inb(COM1);
                    return Ok(1);
                }
                core::hint::spin_loop();
            }
        }
        Ok(0)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), ()> {
        if bytes.iter().copied().all(serial_putc) {
            Ok(())
        } else {
            Err(())
        }
    }
}

/// Called by the common exception stub with its live IRET frame.
pub(super) fn trap(frame: &mut ExcFrame) -> bool {
    let ptr = ACTIVE.swap(null_mut(), Ordering::Acquire);
    // SAFETY: boot publishes only across synchronous enter_user, while its
    // own stack is suspended. A nested trap sees null, never a second borrow.
    let Some(state) = (unsafe { ptr.as_mut() }) else {
        return false;
    };
    let served = state.handle(frame);
    if !state.control.closed {
        ACTIVE.store(ptr, Ordering::Release);
    }
    served
}

impl State {
    fn handle(&mut self, f: &mut ExcFrame) -> bool {
        if f.cs & 3 != 3 || cr3() != self.root {
            return false;
        }
        let Some(pc) = f.rip.checked_sub(u64::from(f.vec == 3)) else {
            return false;
        };
        let len = addr_of!(rsp_end) as u64 - addr_of!(rsp_start) as u64;
        if !(ENTRY..ENTRY + len).contains(&pc) {
            return false;
        }
        let c = &mut self.control;
        let kind = match f.vec {
            3 if pc == ENTRY && self.session.is_none() => {
                // SAFETY: private code frame, one-shot attach replaces a NOP.
                unsafe { ((self.root + 4 * PAGE) as *mut u8).write_volatile(0x90) };
                f.rip = pc;
                DebugStopKind::SoftwareBreakpoint
            }
            3 if pc == c.bp && c.installed => {
                f.rip = pc; // INT3 saved RIP points *past* the replaced byte
                DebugStopKind::SoftwareBreakpoint
            }
            1 if c.stepping && f.rflags & TF != 0 => {
                f.rflags &= !TF;
                c.stepping = false;
                if c.rearm {
                    c.patch(true);
                    c.rearm = false;
                }
                if c.silent {
                    return true;
                }
                DebugStopKind::SingleStep
            }
            _ => return false,
        };
        let regs = registers(f);
        serial_puts(if f.vec == 3 {
            b"DEBUG stop kind=swbreak"
        } else {
            b"DEBUG stop kind=step"
        });
        serial_puts(b" vec=");
        put_dec(f.vec as u32);
        for (name, value) in x86_64::NAMES.iter().zip(regs) {
            dump_reg(name.as_bytes(), value);
        }
        serial_putc(b'\n');
        // Same 104-byte record. The ISA-specific syndrome slots carry the
        // actual vector/error, not an invented AArch64 ESR or fault address.
        let record = DebugStopRecord {
            kind,
            from_el0: f.cs & 3 == 3,
            brk_imm: 0,
            pc: f.rip,
            sp: f.rsp,
            esr: f.vec,
            far: f.err,
            x: core::array::from_fn(|i| regs[i]),
        };
        let thread = ThreadId::new((self.root / PAGE) as u64);
        let mut target = Target {
            frame: f,
            control: c,
        };
        if let Some(session) = &mut self.session {
            let mut bytes = [0; DebugStopRecord::WIRE_LEN];
            record.encode(&mut bytes);
            if !session.restop(thread, session.generation() + 1, &bytes) {
                return false;
            }
            if session.announce_stop(&mut Com1).is_err() {
                target.restore_execution(thread, session.generation());
                return true;
            }
        } else {
            self.session = Some(Session::new(thread, 1, record));
        }
        let Some(session) = &mut self.session else {
            return false;
        };
        while session.state() == SessionState::Stopped {
            if session.pump(&mut Com1, &mut target).is_err() {
                target.restore_execution(thread, session.generation());
                break;
            }
        }
        true
    }
}
