//! Cooperative boot cohort for the EFI fixed-window preview. Init alone may
//! create processes. Each syscall returns to the boot stack; the kernel never
//! keeps a Rust syscall frame suspended on the shared syscall stack. One
//! runnable window at a time, no timer preemption or general process VMAR.
use super::*;
use x86_wire::{self as wire, X86IpcRequest as Request};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static BOOTED: AtomicBool = AtomicBool::new(false);
const PROCESS_BASE: u64 = 0x1_3000;

pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub(super) fn init_index() -> Option<usize> {
    specs().iter().position(|spec| spec.name() == b"svcmgr")
}

// The audited stubs are C calls. Restore the six SysV non-volatiles, the
// syscall return word and the user stack; rdi is 1 only on initial entry.
// Like enter_user, return via sys_kern_return to *this* kernel continuation.
global_asm!(
    ".section .text, \"ax\"",
    ".globl x86_boot_enter",
    "x86_boot_enter:",
    "pushfq",
    "pushq %rbx",
    "pushq %rbp",
    "pushq %r12",
    "pushq %r13",
    "pushq %r14",
    "pushq %r15",
    "movq %rsp, sysret_main_rsp(%rip)",
    "pushq $0x23",
    "pushq 8(%rdi)",
    "pushq $2",
    "pushq $0x1b",
    "pushq (%rdi)",
    "movq 16(%rdi), %rax",
    "movq 24(%rdi), %rbx",
    "movq 32(%rdi), %rbp",
    "movq 40(%rdi), %r12",
    "movq 48(%rdi), %r13",
    "movq 56(%rdi), %r14",
    "movq 64(%rdi), %r15",
    "movq 72(%rdi), %rdi",
    "xor %ecx, %ecx",
    "xor %edx, %edx",
    "xor %esi, %esi",
    "xor %r8d, %r8d",
    "xor %r9d, %r9d",
    "xor %r10d, %r10d",
    "xor %r11d, %r11d",
    "iretq",
    options(att_syntax)
);

#[derive(PartialEq, Eq)]
enum Phase {
    Free,
    Running,
    OutputClosed,
    Exited,
    Reaped,
}

#[repr(align(16))]
struct Fx([u8; 512]);

struct Task {
    regs: [u64; 10],
    fx: Fx,
    tp: u64,
    session: bsh_channel::Session,
    argv: [u8; SPAWN_MAX],
    len: usize,
    output: u64,
    phase: Phase,
    code: i32,
}

impl Task {
    const EMPTY: Self = Self {
        regs: [0; 10],
        fx: Fx([0; 512]),
        tp: 0,
        session: bsh_channel::Session::new(),
        argv: [0; SPAWN_MAX],
        len: 0,
        output: 0,
        phase: Phase::Free,
        code: 0,
    };

    unsafe fn stage(&mut self, index: usize, argv: &[u8], output: u64) -> Result<(), i32> {
        // No reuse within a boot: a stale index can never name a new task.
        if self.phase != Phase::Free {
            return Err(-16);
        }
        let (tp, sp) = stage_child(index, argv).ok_or(-6)?;
        self.tp = tp;
        self.regs[0] = specs()[index].entry as u64;
        self.regs[1] = sp as u64;
        self.regs[9] = 1;
        self.fx.0[..2].copy_from_slice(&0x37fu16.to_le_bytes());
        self.fx.0[24..28].copy_from_slice(&0x1f80u32.to_le_bytes());
        self.session.grant_once();
        self.argv[..argv.len()].copy_from_slice(argv);
        self.len = argv.len();
        self.output = output;
        self.phase = Phase::Running;
        Ok(())
    }

    unsafe fn step(&mut self, spec: &ChildSpec) -> [u64; 8] {
        unsafe extern "C" {
            fn x86_boot_enter(regs: *const u64);
        }
        EXIT_RIP.store(spec.exit + 7, Ordering::Relaxed);
        wrmsr(FS, self.tp);
        asm!("fxrstor64 [{}]", in(reg) self.fx.0.as_ptr(), options(nostack));
        x86_boot_enter(self.regs.as_ptr());
        asm!("fxsave64 [{}]", in(reg) self.fx.0.as_mut_ptr(), options(nostack));
        let frame = core::ptr::addr_of!(sys_kstack_top)
            .cast::<u64>()
            .sub(8)
            .cast::<[u64; 8]>()
            .read_volatile();
        self.regs = [
            frame[6],
            sys_user_rsp,
            0,
            SAVED_RBX,
            SAVED_RBP,
            SAVED_R12,
            SAVED_R13,
            SAVED_R14,
            SAVED_R15,
            0,
        ];
        frame
    }

    fn stop(&mut self, code: i32) {
        self.session.finish(false);
        self.phase = Phase::Exited;
        self.code = code;
        self.output = 0;
    }
}

// SAFETY: one IRQ-off boot transaction, bisected from shell execution. Keep
// FXSAVE areas and bootstrap blobs off the 16 KiB EFI continuation stack.
static mut BOOT_TASKS: [Task; CHILD_CAP] = [const { Task::EMPTY }; CHILD_CAP];

struct Cohort<'a> {
    init: usize,
    tasks: &'a mut [Task],
    contract: Option<&'a [u8]>,
    info: Option<u32>,
}

fn channel_index(handle: u64) -> Option<usize> {
    handle
        .checked_sub(u64::from(IPC_CHANNEL_BASE))
        .filter(|i| *i < IPC_CHANNEL_CAP as u64)
        .map(|i| i as usize)
}

impl Cohort<'_> {
    // Only init can submit IPC. A child gets a send-only stdout alias, not
    // the init channel handle or the authority to bind another writer.
    unsafe fn request(&mut self, ptr: usize, rip: u64) -> i32 {
        let Some((owner, base, end, table)) = ipc_owner(rip) else {
            return -13;
        };
        let leaf = |i: usize| table.add(i).read_volatile();
        if !bsh_channel::writable(ptr, core::mem::size_of::<Request>(), base, end, leaf) {
            return -14;
        }
        let dst = ptr as *mut Request;
        let mut req = dst.read_unaligned();
        if req.flags != 0 {
            return -22;
        }
        let channel = |h| {
            channel_index(h)
                .filter(|&i| IPC_CHANNELS[i].live != 0 && IPC_CHANNELS[i].owner == owner)
        };
        match req.op {
            wire::IPC_CHANNEL_CREATE => return ipc_checked(ptr, rip).unwrap_or(-13),
            wire::IPC_VMO_READ if self.info.is_some_and(|h| req.n == u64::from(h)) => {
                return ipc_checked(ptr, rip).unwrap_or(-13);
            }
            wire::IPC_CHANNEL_RECV | wire::IPC_WAIT_ONE if channel(req.n).is_some() => {
                return ipc_checked(ptr, rip).unwrap_or(-13);
            }
            wire::PROCESS_SPAWN => {
                if channel(req.aux).is_none() || self.tasks.iter().any(|t| t.output == req.aux) {
                    return -9;
                }
                let len = req.n as usize;
                if len > SPAWN_MAX || !bsh_channel::readable(req.buf as usize, len, base, end, leaf)
                {
                    return -14;
                }
                let argv = core::slice::from_raw_parts(req.buf as *const u8, len);
                let Some(index) = resolve_spawn(argv) else {
                    return -2;
                };
                if index == self.init {
                    return -13;
                }
                if let Err(e) = self.tasks[index].stage(index, argv, req.aux) {
                    return e;
                }
                req.out = PROCESS_BASE + index as u64;
            }
            wire::HANDLE_CLOSE if channel(req.n).is_some() => {
                if self.tasks.iter().any(|t| t.output == req.n) {
                    return -16;
                }
                let Some(i) = channel(req.n) else { return -9 };
                IPC_CHANNELS[i] = IpcChannelSlot::EMPTY;
            }
            wire::IPC_WAIT_ONE
            | wire::PROCESS_GET_EXIT_CODE
            | wire::PROCESS_TERMINATE
            | wire::HANDLE_CLOSE => {
                let Some(i) = req.n.checked_sub(PROCESS_BASE).map(|i| i as usize) else {
                    return -9;
                };
                let Some(task) = self.tasks.get_mut(i) else {
                    return -9;
                };
                if i == self.init || matches!(task.phase, Phase::Free | Phase::Reaped) {
                    return -9;
                }
                match req.op {
                    wire::PROCESS_TERMINATE if task.phase != Phase::Exited => task.stop(-9),
                    _ if task.phase != Phase::Exited => return -11,
                    wire::PROCESS_GET_EXIT_CODE => req.out = task.code as i64 as u64,
                    wire::HANDLE_CLOSE => task.phase = Phase::Reaped,
                    _ => {}
                }
            }
            _ => return -95,
        }
        req.status = 0;
        dst.write_unaligned(req);
        0
    }

    unsafe fn dispatch(&mut self, index: usize, frame: [u64; 8]) -> i32 {
        let [a, b, c, d, nr, arg, rip, _flags] = frame;
        let args = [a as usize, b as usize, c as usize, d as usize];
        let spec = &specs()[index];
        if index == self.init && nr == u64::from(wire::IPC) && rip == spec.ipc as u64 + 7 {
            return self.request(arg as usize, rip);
        }
        let task = &mut self.tasks[index];
        if nr == u64::from(wire::PROCESS_EXIT) && rip == spec.exit as u64 + 7 {
            task.stop(arg as i32);
            return 0;
        }
        if nr == u64::from(wire::CHANNEL_RECV) && rip == spec.recv as u64 + 10 {
            let stack =
                core::slice::from_raw_parts_mut(spec.stack as *mut u8, spec.top - spec.stack);
            if index == self.init && arg == 3 {
                let Some(contract) = self.contract else {
                    return -11;
                };
                let rc = bsh_channel::Session::copy_message(
                    args,
                    contract,
                    self.info.as_slice(),
                    spec.stack,
                    stack,
                );
                if rc == 0 {
                    self.contract = None;
                }
                return rc;
            }
            let handles: &[u32] = if index == self.init { &[2, 3] } else { &[2] };
            let rc = task.session.receive_named_with(
                arg,
                args,
                &task.argv[..task.len],
                handles,
                spec.stack,
                stack,
            );
            if rc == 0 {
                serial_puts(b"X86 bootstrap ");
                serial_puts(spec.name());
                serial_puts(b" gifts=");
                put_dec(handles.len() as u32);
                serial_puts(b"\n");
            }
            return rc;
        }
        if nr != u64::from(wire::CHANNEL_SEND) || rip != spec.send as u64 + 10 {
            return -95;
        }
        let pt = core::ptr::addr_of!(child_pt).cast::<u64>().add(spec.pt_off);
        let leaf = |i: usize| pt.add(i).read_volatile();
        if index == self.init {
            return task.session.send(arg, args, |p, n| {
                console_deliver(p, n, spec.base, spec.end, leaf)
            });
        }
        let Some(slot) = channel_index(task.output) else {
            return -9;
        };
        let ch = &mut *core::ptr::addr_of_mut!(IPC_CHANNELS[slot]);
        if ch.live == 0 || ch.owner as usize != self.init + 1 {
            return -9;
        }
        if ch.pending != 0 {
            return -16;
        }
        let rc = task.session.send(arg, args, |p, n| {
            if !bsh_channel::readable(p, n, spec.base, spec.end, leaf) {
                return Err(-14);
            }
            core::ptr::copy_nonoverlapping(p as *const u8, ch.bytes.as_mut_ptr(), n);
            Ok(())
        });
        if rc == 0 {
            ch.len = b as u16;
            ch.pending = 1;
            // EOF is a real empty message, not a successful process exit.
            // Don't resume libc::park's unsupported clock loop on this port.
            if b == 0 {
                task.phase = Phase::OutputClosed;
            }
        }
        rc
    }

    unsafe fn run(&mut self) {
        let l2 = core::ptr::addr_of_mut!(pd).cast::<u64>();
        let l4 = core::ptr::addr_of!(pml4);
        // One syscall per runnable task per turn. A full output queue sleeps
        // its writer until init drains it; a stopped window never re-enters.
        for _ in 0..4096 {
            for (i, spec) in specs().iter().enumerate() {
                let task = &mut self.tasks[i];
                if task.phase != Phase::Running {
                    continue;
                }
                if channel_index(task.output).is_some_and(|ch| IPC_CHANNELS[ch].pending != 0) {
                    continue;
                }
                let table = core::ptr::addr_of!(child_pt).cast::<u64>().add(spec.pt_off);
                for n in 0..3 {
                    l2.add(spec.l2_n + n)
                        .write_volatile(table.add(n * 512) as u64 | 7);
                }
                asm!("mov cr3, {}", in(reg) l4, options(nostack));
                let frame = task.step(spec);
                let status = self.dispatch(i, frame);
                self.tasks[i].regs[2] = status as i64 as u64;
                EXIT_RIP.store(0, Ordering::Relaxed);
                for n in spec.l2_n..spec.l2_n + 3 {
                    l2.add(n).write_volatile((n as u64) << 21 | 0x83);
                }
                asm!("mov cr3, {}", in(reg) l4, options(nostack));
                if self.tasks[self.init].phase == Phase::Exited {
                    return;
                }
            }
        }
        serial_puts(b"X86 init syscall budget exhausted\n");
    }
}

// Boot lends the trusted init process a read-only 12.9a VMO containing the
// same fbinfo prefix as ARM. No writable BAR or caller-selected physical page.
unsafe fn fbinfo(owner: u8) -> Option<u32> {
    let fb = FB_VMO?;
    let slots = &mut *core::ptr::addr_of_mut!(IPC_VMOS);
    let i = slots.iter().position(|s| s.live == 0)?;
    let page = &mut *core::ptr::addr_of_mut!(IPC_VMO_BYTES[i].0);
    page.fill(0);
    let win = fb.window;
    for (dst, field) in page.chunks_exact_mut(8).zip([
        win.base,
        win.width,
        win.height,
        win.stride * 4,
        fb.info.format as u64,
    ]) {
        dst.copy_from_slice(&field.to_le_bytes());
    }
    slots[i] = IpcVmoSlot {
        live: 1,
        owner,
        size: IPC_PAGE as u16,
        mapped: 0,
    };
    Some(IPC_VMO_BASE + i as u32)
}

/// SAFETY: IRQs masked, NX/WP and kernel page tree verified, no user execution
/// in progress. On every return the tree is restored before bsh starts.
pub(super) unsafe fn boot() {
    let Some(init) = init_index() else { return };
    if BOOTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let entries = &*core::ptr::addr_of!(ARCHIVE_ENTRIES);
    let entry = |name: &[u8]| {
        entries
            .iter()
            .find(|e| e.name() == name)
            .map(|e| core::slice::from_raw_parts(e.data, e.len))
    };
    let mut argv = [0; SPAWN_MAX];
    let form = entry(b"etc/product-form").unwrap_or_default();
    if form.contains(&0) {
        return;
    }
    argv[..8].copy_from_slice(b"svcmgr\0\0");
    argv[7..7 + form.len()].copy_from_slice(form);
    let tasks = &mut *core::ptr::addr_of_mut!(BOOT_TASKS);
    if tasks[init].stage(init, &argv[..8 + form.len()], 0).is_err() {
        serial_puts(b"X86 init stage failed\n");
        return;
    }
    let l2 = core::ptr::addr_of_mut!(pd).cast::<u64>();
    let l4 = core::ptr::addr_of!(pml4);
    for n in 1..=3 {
        l2.add(n).write_volatile((n as u64) << 21 | 0x83);
    }
    asm!("mov cr3, {}", in(reg) l4, options(nostack));
    let owner = (init + 1) as u8;
    let info = fbinfo(owner);
    let saved_fs = rdmsr(FS);
    let mut fx = Fx([0; 512]);
    asm!("fxsave64 [{}]", in(reg) fx.0.as_mut_ptr(), options(nostack));
    ACTIVE.store(true, Ordering::Relaxed);
    Cohort {
        init,
        tasks,
        contract: entry(b"etc/product-contract"),
        info,
    }
    .run();
    ACTIVE.store(false, Ordering::Relaxed);
    asm!("fxrstor64 [{}]", in(reg) fx.0.as_ptr(), options(nostack));
    wrmsr(FS, saved_fs);
    // Even a failed init cannot leak grants to the next foreground session.
    for task in tasks.iter_mut() {
        *task = Task::EMPTY;
    }
    for ch in &mut *core::ptr::addr_of_mut!(IPC_CHANNELS) {
        if ch.owner == owner {
            *ch = IpcChannelSlot::EMPTY;
        }
    }
    if let Some(h) = info {
        let i = (h - IPC_VMO_BASE) as usize;
        IPC_VMOS[i] = IpcVmoSlot::EMPTY;
        core::ptr::write_bytes(core::ptr::addr_of_mut!(IPC_VMO_BYTES[i]), 0, 1);
    }
    let pt = core::ptr::addr_of!(bsh_pt).cast::<u64>();
    for n in 0..3 {
        l2.add(1 + n).write_volatile(pt.add(n * 512) as u64 | 7);
    }
    asm!("mov cr3, {}", in(reg) l4, options(nostack));
    serial_puts(b"X86 init grants revoked\n");
}
