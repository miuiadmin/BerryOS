//! Cooperative boot cohort for the EFI fixed-window preview. Init alone may
//! create processes. Each syscall returns to the boot stack; the kernel never
//! keeps a Rust syscall frame suspended on the shared syscall stack. One
//! runnable window at a time, no timer preemption or general process VMAR.
use super::*;
use berry_tierface::{
    classify, derive_policies, GfxBackend, HardwareCaps, RuntimePressure, TierReceipt,
};
use efi_window::ServiceFb;
use x86_wire::{self as wire, X86IpcRequest as Request};
#[path = "bsh_links.rs"]
mod links;
use links::{loopback_signals, Links};
#[path = "bsh_lease.rs"]
mod lease;

#[cfg(feature = "bsh-desktop-session")]
#[path = "bsh_session.rs"]
mod session;
#[cfg(feature = "bsh-desktop-session")]
use session::Op;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static BOOTED: AtomicBool = AtomicBool::new(false);
const PROCESS_BASE: u64 = 0x1_3000;
const SELF_BASE: u32 = 0x1_5000;
const KEYBOARD_OWNER: u8 = 254; // outside all task IDs and Links::IN_FLIGHT
const SOFT_PANEL_HZ: u16 = 60; // software panel policy, not measured scanout
// Existing v1 right bits: abi_gen RIGHT_READ/RIGHT_WRITE, wire::TRANSFER (fifth).
const RIGHT_READ: u64 = 1;
const RIGHT_WRITE: u64 = 2;
const RIGHT_TRANSFER: u64 = wire::TRANSFER;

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
    /// stdout EOF sent: the exit protocol's next syscall must be PROCESS_EXIT.
    OutputClosed,
    /// Closed stdout and then asked for anything else (libc::park's clock
    /// loop on this port): frozen until init reaps it as TERMINATED.
    Parked,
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
    gifts: [u32; 8],
    count: usize,
    wait: Option<[u64; 8]>,
    /// The frame being dispatched is a parked wait re-entering: an expired
    /// deadline returns TIMEDOUT now instead of parking another turn.
    redeliver: bool,
    display: bool,
    /// Launcher may borrow only the two ServiceFb frame leases granted by
    /// init.  This bit enables the shared RW/NX service page-table slot but
    /// never enables VMO creation or arbitrary mapping.
    frame_lease: bool,
    /// Restage generation (0 = first stage). Only the non-production hotplug
    /// fixture restages a reaped window; the process handle carries it so a
    /// handle of a previous generation never names the new task.
    gen: u8,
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
        gifts: [2, 3, 0, 0, 0, 0, 0, 0],
        count: 2,
        wait: None,
        redeliver: false,
        display: false,
        frame_lease: false,
        gen: 0,
        phase: Phase::Free,
        code: 0,
    };

    unsafe fn stage(&mut self, index: usize, argv: &[u8], output: u64) -> Result<(), i32> {
        // No reuse within a boot: a stale index can never name a new task.
        // The one exception is the non-production hotplug fixture (4.13): a
        // window init already reaped may start a new generation, and its
        // process handle then differs from every handle of the previous one.
        match self.phase {
            Phase::Free => {}
            Phase::Reaped if hotplug_armed() => {}
            _ => return Err(-16),
        }
        let (tp, sp) = stage_child(index, argv).ok_or(-6)?;
        let gen = self.gen.wrapping_add(u8::from(self.phase == Phase::Reaped));
        // A fresh authority record: no gift, wait or lease of the previous
        // generation survives into the new one.
        *self = Task::EMPTY;
        self.gen = gen;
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

    /// Process handle of the current generation. Bits above the window index
    /// carry the restage generation; the first stage keeps the historic value.
    fn process_handle(&self, index: usize) -> u64 {
        PROCESS_BASE + ((self.gen as u64) << 8) + index as u64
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

    /// Drop only this task's frame-lease names. The backing pair stays with
    /// guifbd for the rest of the cohort; no other gift is touched. The RW/NX
    /// mapping itself leaves with the task's address space on exit.
    fn drop_frame_lease(&mut self) {
        if self.frame_lease {
            self.frame_lease = false;
            lease::drop_all(&mut self.gifts);
        }
    }

    /// Close exactly one frame-lease gift. Neighbours keep their values.
    fn close_frame_gift(&mut self, h: u32) -> bool {
        if self.frame_lease {
            return lease::close_one(&mut self.gifts, h);
        }
        false
    }

    fn stop(&mut self, code: i32, persistent: bool) {
        let lease = if self.frame_lease {
            Some((self.gifts[lease::FRAME_A], self.gifts[lease::FRAME_B]))
        } else {
            None
        };
        self.session.finish(false);
        self.drop_frame_lease();
        #[cfg(feature = "bsh-trace")]
        if let Some((_a, _b)) = lease {
            if crash_debug_armed() || hotplug_armed() || persistent {
                // The launcher names are cleared above while SERVICE_FB still
                // owns the backing pair. Report actual post-drop slots and the
                // backing lookup; this is a diagnostic receipt, not a sentinel.
                let retained = unsafe {
                    let fb = &*core::ptr::addr_of!(SERVICE_FB);
                    // Lease names are fixed ServiceFb::VMAR+1/+2 even if the
                    // child explicitly closed its aliases before crashing.
                    fb.frame_handle(ServiceFb::VMAR + 1).is_some()
                        && fb.frame_handle(ServiceFb::VMAR + 2).is_some()
                };
                serial_puts(b"X86 launcher leases revoked gifts[5]=");
                put_dec(self.gifts[lease::FRAME_A]);
                serial_puts(b" gifts[6]=");
                put_dec(self.gifts[lease::FRAME_B]);
                serial_puts(if retained { b" backing=retained\n" } else { b" backing=missing\n" });
            }
        }
        // 4.13: a stopped guifbd must not keep its borrowed frame pair. The
        // launcher (sole lease holder) is already gone in the reverse stop
        // order and the service slot is withdrawn, so the tails may be
        // scrubbed and the names retired while the cohort lives on.
        if self.display && (hotplug_armed() || persistent) {
            unsafe { (&mut *core::ptr::addr_of_mut!(SERVICE_FB)).release() };
            serial_puts(b"X86 guifbd frames released created=0\n");
        }
        self.phase = Phase::Exited;
        self.code = code;
        self.output = 0;
    }
}

// SAFETY: one IRQ-off boot transaction, bisected from shell execution. Keep
// FXSAVE areas and bootstrap blobs off the 16 KiB EFI continuation stack.
static mut BOOT_TASKS: [Task; CHILD_CAP] = [const { Task::EMPTY }; CHILD_CAP];
static mut BOOT_LINKS: Links = Links::EMPTY;
static mut SERVICE_FB: ServiceFb = ServiceFb::EMPTY;

// x86 crash rollback is a diagnostic-only fixture. The bit is set only when
// the existing UserDebug fw_cfg gate and the non-production rootfs marker both
// match; ordinary product boots never publish this control path.
#[cfg(feature = "bsh-trace")]
static CRASH_DEBUG: AtomicBool = AtomicBool::new(false);
/// Slice 4.13: hot stop/start of the desktop composition is a diagnostic
/// fixture as well. Armed only by the same fw_cfg gate plus its own rootfs
/// marker; it alone lets init restage a reaped window, releases the guifbd
/// frame pair at stop and widens the boot turn budget for two generations.
#[cfg(feature = "bsh-trace")]
static HOTPLUG_DEBUG: AtomicBool = AtomicBool::new(false);

#[inline]
fn crash_debug_armed() -> bool {
    #[cfg(feature = "bsh-trace")]
    {
        return CRASH_DEBUG.load(Ordering::Acquire);
    }
    #[cfg(not(feature = "bsh-trace"))]
    false
}

#[inline]
fn hotplug_armed() -> bool {
    #[cfg(feature = "bsh-trace")]
    {
        return HOTPLUG_DEBUG.load(Ordering::Acquire);
    }
    #[cfg(not(feature = "bsh-trace"))]
    false
}

struct Cohort<'a> {
    init: usize,
    #[cfg(feature = "bsh-desktop-session")]
    control: &'a mut session::Control,
    tasks: &'a mut [Task],
    contract: Option<&'a [u8]>,
    info: Option<u32>,
    links: &'a mut Links,
    keyboard: Option<u32>,
    display_entry: Option<u64>,
    receipt: TierReceipt,
}

fn channel_index(handle: u64) -> Option<usize> {
    handle
        .checked_sub(u64::from(IPC_CHANNEL_BASE))
        .filter(|i| *i < IPC_CHANNEL_CAP as u64)
        .map(|i| i as usize)
}

// Same nominal projection as sched::tier at boot. One online boot CPU;
// no memory map, battery or accelerator claims from the product manifest.
fn boot_receipt(display: Option<FbVmo>) -> TierReceipt {
    let mut caps = HardwareCaps::zeroed();
    caps.nr_cpus = 1;
    if let Some(fb) = display {
        caps.has_display = true;
        caps.primary_width_vp = fb.info.width;
        caps.gpu_kind = GfxBackend::Raster2d.gpu_tier();
        caps.panel_max_hz = SOFT_PANEL_HZ;
    }
    let p = classify(&caps);
    let pressure = RuntimePressure::nominal();
    let eff = derive_policies(p, &pressure);
    TierReceipt {
        gen: 0,
        thermal_level: pressure.thermal_level,
        battery_pct: pressure.battery_pct,
        mem_pressure: pressure.mem_pressure,
        cpu_tier: p.cpu as u8,
        mem_tier: p.memory as u8,
        gpu_tier: p.gpu as u8,
        power_tier: p.power as u8,
        screen_tier: p.screen as u8,
        effects_tier: eff.effects.tier as u8,
        max_refresh_hz: eff.screen.max_refresh_hz,
        target_fps_cap: eff.effects.target_fps_cap,
        freeze_bg_strict: eff.power.freeze_bg_strict as u8,
        sched_deep_idle: eff.sched.aggressive_deep_idle as u8,
        _rsv: 0,
    }
}

// Syscall input and output are always in the current identity-mapped window.
// In particular, the service's extra device mapping is never a copy buffer.
struct User<'a>(&'a ChildSpec);

impl User<'_> {
    unsafe fn access(&self, p: u64, size: usize, write: bool) -> bool {
        let s = self.0;
        let pt = core::ptr::addr_of!(child_pt).cast::<u64>().add(s.pt_off);
        ipc_access(p as usize, size, write, s.base, s.end, |i| {
            pt.add(i).read_volatile()
        })
    }

    unsafe fn put<T: Copy>(&self, p: u64, v: T) -> Result<(), i32> {
        if !self.access(p, core::mem::size_of::<T>(), true) {
            return Err(-14);
        }
        (p as *mut T).write_unaligned(v);
        Ok(())
    }
}

#[inline]
fn vmo_index(h: u32) -> Option<usize> {
    h.checked_sub(IPC_VMO_BASE)
        .map(|i| i as usize)
        .filter(|&i| i < IPC_VMO_CAP)
}

unsafe fn vmo_alias(owner: u8, h: u32, rights: u8) -> Result<u32, i32> {
    let src = vmo_index(h).ok_or(-9)?;
    let slots = &mut *core::ptr::addr_of_mut!(IPC_VMOS);
    let slot = slots[src];
    if slot.live == 0 || slot.owner != owner { return Err(-9); }
    if rights == 0 || rights & !((RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER) as u8) != 0
        || u64::from(rights & slot.rights) != u64::from(rights)
    {
        return Err(-13);
    }
    let Some(index) = slots.iter().enumerate().position(|(index, s)|
        s.live == 0 && !slots.iter().any(|other| other.live != 0 && other.backing == index as u8)
    ) else { return Err(-12) };
    slots[index] = IpcVmoSlot {
        live: 1,
        owner,
        size: slot.size,
        mapped: 0,
        backing: slot.backing,
        rights,
        _pad: 0,
    };
    Ok(IPC_VMO_BASE + index as u32)
}

unsafe fn vmo_create(owner: u8, size: u64) -> Result<u32, i32> {
    if size == 0 || size > IPC_PAGE as u64 { return Err(-22); }
    let slots = &mut *core::ptr::addr_of_mut!(IPC_VMOS);
    let Some(index) = slots.iter().enumerate().position(|(index, s)|
        s.live == 0 && !slots.iter().any(|other| other.live != 0 && other.backing == index as u8)
    ) else { return Err(-12) };
    slots[index] = IpcVmoSlot {
        live: 1,
        owner,
        size: size as u16,
        mapped: 0,
        backing: index as u8,
        rights: (RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER) as u8,
        _pad: 0,
    };
    core::ptr::write_bytes(core::ptr::addr_of_mut!(IPC_VMO_BYTES[index].0), 0, 1);
    Ok(IPC_VMO_BASE + index as u32)
}

unsafe fn vmo_close(owner: u8, h: u32) -> Result<(), i32> {
    let index = vmo_index(h).ok_or(-9)?;
    let slots = &mut *core::ptr::addr_of_mut!(IPC_VMOS);
    if slots[index].live == 0 || slots[index].owner != owner { return Err(-9); }
    slots[index] = IpcVmoSlot::EMPTY;
    Ok(())
}

impl Cohort<'_> {
    #[inline]
    fn session_armed(&self) -> bool {
        #[cfg(feature = "bsh-desktop-session")]
        { self.control.armed() }
        #[cfg(not(feature = "bsh-desktop-session"))]
        { false }
    }

    /// Wait signals for every end the caller may legally name: init's private
    /// loopback output channels and the cohort's Links ends. Any other owner
    /// or name is -EBADF before the observed slot is touched.
    unsafe fn wait_signals(&self, owner: u8, h: u32) -> Result<u64, i32> {
        let init = self.init as u8 + 1;
        match channel_index(u64::from(h)) {
            Some(i) => {
                let ch = (&*core::ptr::addr_of!(IPC_CHANNELS))[i];
                loopback_signals(ch.live != 0, ch.owner, init, owner, ch.pending != 0)
            }
            None => self.links.signals(owner, h),
        }
    }

    // Only calls from pinned IPC stubs enter here. A blocked wait retains a
    // frame, never a kernel stack or a visible window across a context switch.
    unsafe fn ipc(&mut self, index: usize, frame: [u64; 8]) -> Result<i32, i32> {
        let u = User(&specs()[index]);
        let owner = (index + 1) as u8;
        let ptr = frame[5];
        if !u.access(ptr, core::mem::size_of::<Request>(), true) {
            return Err(-14);
        }
        let req = (ptr as *const Request).read_unaligned();
        let init = index == self.init;
        if req.flags != 0 && !(init && req.op == wire::PROCESS_SPAWN) {
            return Err(-22);
        }
        let h = u32::try_from(req.n).map_err(|_| -9)?;
        // Direct VMO operations name the object in req.n. The two indirect
        // paths (spawn vector and Links attachment) check before moving it.
        #[cfg(feature = "bsh-desktop-session")]
        if let Some(i) = vmo_index(h) {
            let op = match req.op {
                wire::IPC_VMO_READ => Some(Op::Read { offset: req.aux, len: req.out }),
                wire::IPC_VMO_WRITE => Some(Op::Write),
                wire::IPC_VMO_MAP => Some(Op::Map),
                wire::HANDLE_DUPLICATE => Some(Op::Alias),
                wire::HANDLE_CLOSE => Some(Op::Close),
                _ => None,
            };
            if let Some(op) = op {
                self.control.check(i, owner, op)?;
            }
        }
        match req.op {
            wire::POLICY_BIND => {
                if req.buf != wire::TIER_RECEIPT
                    || req.out != 0
                    || init
                    || h != self.tasks[index].gifts[2]
                {
                    return Err(-13);
                }
                u.put(req.aux, self.receipt)?;
            }
            wire::IPC_VMO_READ | wire::IPC_VMO_WRITE => {
                let write = req.op == wire::IPC_VMO_WRITE;
                if self.info == Some(h) && !write {
                    return Ok(ipc_checked(ptr as usize, frame[6]).unwrap_or(-13));
                }
                if let Some(slot_index) = vmo_index(h) {
                    let slot = (&*core::ptr::addr_of!(IPC_VMOS))[slot_index];
                    let right = if write { IPC_VMO_RIGHT_WRITE } else { IPC_VMO_RIGHT_READ };
                    if slot.live == 0 || slot.owner != owner || slot.rights & right == 0 {
                        return Err(-13);
                    }
                    let len = usize::try_from(req.out).map_err(|_| -22)?;
                    let u = User(&specs()[index]);
                    if !u.access(req.buf, len, !write) || req.aux.checked_add(len as u64).is_none_or(|end| end > u64::from(slot.size)) {
                        return Err(-14);
                    }
                    let page = core::ptr::addr_of_mut!(IPC_VMO_BYTES[slot.backing as usize].0).cast::<u8>();
                    if write {
                        core::ptr::copy_nonoverlapping(req.buf as *const u8, page.add(req.aux as usize), len);
                    } else {
                        core::ptr::copy_nonoverlapping(page.add(req.aux as usize), req.buf as *mut u8, len);
                        #[cfg(feature = "bsh-desktop-session")]
                        self.control.note_read(slot_index, req.aux, len);
                    }
                    return Ok(0);
                }
                if write { return Err(-13); }
                let fb = &*core::ptr::addr_of!(SERVICE_FB);
                // guifbd reads the leased planes back through its own blit path
                // (it owns the backing); the launcher may only observe them.
                if !(self.tasks[index].frame_lease || self.tasks[index].display)
                    || fb.frame_handle(h).is_none()
                {
                    return Err(-13);
                }
                let len = usize::try_from(req.out).map_err(|_| -22)?;
                let u = User(&specs()[index]);
                if !u.access(req.buf, len, true) {
                    return Err(-14);
                }
                unsafe { fb.read(h, req.buf as *mut u8, req.aux as usize, len)?; }
            }
            wire::IPC_VMO_CREATE | wire::IPC_VMO_MAP => {
                let fb = &mut *core::ptr::addr_of_mut!(SERVICE_FB);
                if req.op == wire::IPC_VMO_CREATE {
                    // Only guifbd owns frame creation. A launcher can receive
                    // and map a lease but can never mint another pixel VMO.
                    if !self.tasks[index].display {
                        let handle = vmo_create(owner, req.n)?;
                        u.put(req.out, u64::from(handle))?;
                        return Ok(0);
                    }
                    if req.buf != 0 || req.aux != 0 {
                        return Err(-22);
                    }
                    let holes = specs().iter().enumerate().filter_map(|(i, s)| {
                        if i == index || self.tasks[i].phase != Phase::Running {
                            return None;
                        }
                        // Zeroed in stage_child; the cohort has no operation
                        // that can grow, refill or re-stage a donor window.
                        let pt = core::ptr::addr_of!(child_pt).cast::<u64>().add(s.pt_off);
                        Some((
                            s.base,
                            core::slice::from_raw_parts(pt, (s.guard - s.base) / PAGE),
                        ))
                    });
                    let mut reply = req;
                    reply.out = u64::from(fb.create(h as usize, holes)?);
                    reply.status = 0;
                    u.put(ptr, reply)?;
                } else if self.tasks[index].display {
                    // IPC_VMO_MAP always uses the current root, never a
                    // caller-selected address space. Reload CR3 on re-entry.
                    fb.map(self.tasks[index].gifts[3], h, req.buf, req.aux)?;
                    serial_puts(b"X86 guifbd frame mapped rw-nx bytes=");
                    put_dec(fb.size() as u32);
                    serial_puts(b" va=0x");
                    put_hex32(req.buf as u32);
                    serial_puts(b"\n");
                } else if !self.tasks[index].frame_lease
                    || fb.frame_handle(h).is_none()
                    || !fb.mapped_at(h, req.buf)
                    || req.aux != (RIGHT_READ | RIGHT_WRITE)
                {
                    return Err(-13);
                }
            }
            wire::CHANNEL_CREATE => {
                if h != 0 || req.buf.abs_diff(req.aux) < 4 {
                    return Err(-22);
                }
                if !u.access(req.buf, 4, true) || !u.access(req.aux, 4, true) {
                    return Err(-14);
                }
                let [a, b] = self.links.pair(owner)?;
                u.put(req.buf, a)?;
                u.put(req.aux, b)?;
            }
            wire::HANDLE_DUPLICATE if vmo_index(h).is_some() => {
                let rights = u8::try_from(req.buf).map_err(|_| -22)?;
                let alias = vmo_alias(owner, h, rights)?;
                u.put(req.aux, u64::from(alias))?;
            }
            wire::HANDLE_CLOSE if vmo_index(h).is_some() => {
                vmo_close(owner, h)?;
            }
            wire::HANDLE_DUPLICATE if req.buf == wire::TRANSFER => {
                if !u.access(req.aux, 4, true) {
                    return Err(-14);
                }
                u.put(req.aux, self.links.duplicate_transfer(owner, h)?)?;
            }
            wire::HANDLE_DUPLICATE
                if self.tasks[index].frame_lease
                    && (&*core::ptr::addr_of!(SERVICE_FB)).frame_handle(h).is_some()
                    && req.buf & !(RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER) == 0
                    && req.buf & (RIGHT_READ | RIGHT_TRANSFER) == (RIGHT_READ | RIGHT_TRANSFER) =>
            {
                if !u.access(req.aux, 4, true) {
                    return Err(-14);
                }
                // Frame leases are global synthetic handles. Duplication only
                // narrows rights; the supervisor remains the sole revoker.
                u.put(req.aux, h)?;
            }
            wire::HANDLE_CLOSE
                if (&*core::ptr::addr_of!(SERVICE_FB)).frame_handle(h).is_some() =>
            {
                let _ = self.tasks[index].close_frame_gift(h);
            }
            wire::HANDLE_CLOSE if self.links.close(owner, h).is_ok() => (),
            wire::CLOCK_READ if h == 0 => {
                u.put(
                    req.buf,
                    TIMER_TICKS.load(Ordering::Relaxed) as u64 * 10_000_000,
                )?;
            }
            wire::OBJECT_WAIT_ONE | wire::OBJECT_WAIT_MANY => {
                let redeliver = core::mem::take(&mut self.tasks[index].redeliver);
                let mut hit = None;
                let (deadline, idx, observed) = if req.op == wire::OBJECT_WAIT_ONE {
                    let signals = self.wait_signals(owner, h)?;
                    if signals & req.buf != 0 {
                        hit = Some((0usize, signals));
                    }
                    (req.aux, None, req.out)
                } else {
                    if !u.access(req.buf, 48, false) {
                        return Err(-14);
                    }
                    let [hs, ss, n, deadline, idx, obs] =
                        (req.buf as *const [u64; 6]).read_unaligned();
                    if !(1..=16).contains(&n) {
                        return Err(-22);
                    }
                    if !u.access(hs, n as usize * 4, false) || !u.access(ss, n as usize * 8, false)
                    {
                        return Err(-14);
                    }
                    for i in 0..n as usize {
                        let h = (hs as *const u32).add(i).read_unaligned();
                        let mask = (ss as *const u64).add(i).read_unaligned();
                        let signals = self.wait_signals(owner, h)?;
                        if hit.is_none() && signals & mask != 0 {
                            hit = Some((i, signals));
                        }
                    }
                    (deadline, Some(idx), obs)
                };
                if !u.access(observed, 8, true) {
                    return Err(-14);
                }
                if let Some((pos, signals)) = hit {
                    if let Some(p) = idx {
                        u.put(p, pos)?;
                    }
                    u.put(observed, signals)?;
                } else if deadline == 0 {
                    return Err(-11);
                } else if deadline <= TIMER_TICKS.load(Ordering::Relaxed) as u64 * 10_000_000 {
                    // An expired deadline yields one turn rather than
                    // busy-looping (the launcher's overdue vsync wait under
                    // TCG); the redelivered frame reports TIMEDOUT.
                    if redeliver {
                        return Err(-110);
                    }
                    self.tasks[index].wait = Some(frame);
                } else {
                    self.tasks[index].wait = Some(frame);
                }
            }
            // The process table, output channels and published process IDs
            // remain private to init. A self receipt handle is NOT a child ID.
            _ if init => return Ok(self.request(ptr as usize, frame[6])),
            _ => return Err(-95),
        }
        Ok(0)
    }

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
        let channel = |h| {
            channel_index(h)
                .filter(|&i| IPC_CHANNELS[i].live != 0 && IPC_CHANNELS[i].owner == owner)
        };
        match req.op {
            wire::IPC_CHANNEL_CREATE => return ipc_checked(ptr, rip).unwrap_or(-13),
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
                if index == self.init || specs()[index].ipc == 0 {
                    return -13;
                }
                // Init passes stdin + up to four regular processargs extras.
                // Validate the entire grant vector before staging or moving a
                // right. Only guifbd gets a frame-only VMAR in slot 3.
                let count = req.flags as usize;
                let mut grants = [0u32; 5];
                if !(1..=grants.len()).contains(&count)
                    || !bsh_channel::readable(req.out as usize, count * 4, base, end, leaf)
                {
                    return -22;
                }
                core::ptr::copy_nonoverlapping(
                    req.out as *const u8,
                    grants.as_mut_ptr().cast::<u8>(),
                    count * 4,
                );
                let display = specs()[index].name() == b"guifbd";
                let input = specs()[index].name() == b"gui-inputd";
                let launcher = specs()[index].name() == b"berry-launcher";
                let fb = &*core::ptr::addr_of!(SERVICE_FB);
                let frame_lease = launcher
                    && (count == 4 || count == 5)
                    && fb.frame_handle(grants[2]).is_some()
                    && fb.frame_handle(grants[3]).is_some()
                    && grants[2] != grants[3];
                if input && grants[0] != 0 {
                    return -13; // stdin is reserved for the real PS/2 source
                }
                if display && (self.display_entry.is_none() || self.info != Some(grants[1])) {
                    return -6;
                }
                for (pos, &h) in grants[..count].iter().enumerate() {
                    if pos == 0 && h == 0 {
                        continue;
                    }
                    if grants[..pos].contains(&h) {
                        return -22;
                    }
                    #[cfg(feature = "bsh-desktop-session")]
                    if let Some(i) = vmo_index(h) {
                        if self.control.check(i, owner, Op::Transfer).is_err() { return -9; }
                    }
                    if display && pos == 1 {
                        continue;
                    }
                    if frame_lease && (pos == 2 || pos == 3) {
                        continue;
                    }
                    if let Some(vmo) = vmo_index(h) {
                        let slot = (&*core::ptr::addr_of!(IPC_VMOS))[vmo];
                        if slot.live == 0 || slot.owner != owner
                            || slot.rights & IPC_VMO_RIGHT_TRANSFER == 0
                        {
                            return -9;
                        }
                        continue;
                    }
                    if self.links.endpoint(owner, h).is_err() {
                        return -9;
                    }
                }
                if let Err(e) = self.tasks[index].stage(index, argv, req.aux) {
                    return e;
                }
                let child = (index + 1) as u8;
                let task = &mut self.tasks[index];
                task.display = display;
                task.frame_lease = frame_lease;
                task.gifts[1] = grants[0];
                task.gifts[2] = SELF_BASE + index as u32;
                if display || frame_lease {
                    task.gifts[3] = ServiceFb::VMAR;
                }
                let keyboard_started = input && EFI_KEYBOARD_PROBE.load(Ordering::Relaxed)
                    && efi_keyboard::start_desktop();
                if keyboard_started {
                    #[cfg(feature = "bsh-input")]
                    {
                        // QEMU's i8042 raises the keyboard output-buffer edge
                        // only while IRQ1 is unmasked.  The IRQ1 handler is the
                        // existing EOI-only stub; this poll loop stays the sole
                        // reader (one status read per turn) and bsh re-takes the
                        // controller in its own IRQ mode after teardown.
                        outb(PIC1_DATA, 0xfc); // keep IRQ0 and enable IRQ1
                    }
                    // Only the keyboard backend can write this stdin. bsh
                    // reinitializes the controller in IRQ mode after teardown.
                    if let Ok([tx, rx]) = self.links.pair(KEYBOARD_OWNER) {
                        if self.links.transfer(KEYBOARD_OWNER, child, rx).is_ok() {
                            self.keyboard = Some(tx);
                            task.gifts[1] = rx;
                        }
                    }
                }
                if frame_lease {
                    // ServiceFb leases stay in the supervisor authority record;
                    // libc must never see them as fs/app slots.  The dedicated
                    // launcher input end is the fifth grant and is exposed only
                    // at gift[7] (processargs hs[7] -> input_h()).
                    task.count = if count == 5 { 8 } else { 5 };
                    task.gifts[4] = grants[1];
                    task.gifts[5] = grants[2];
                    task.gifts[6] = grants[3];
                    if count == 5 {
                        task.gifts[7] = grants[4];
                    }
                } else {
                    let extras = count;
                    task.count = extras + 3;
                    task.gifts[4..task.count].copy_from_slice(&grants[1..extras]);
                }
                for (pos, &h) in grants[..count].iter().enumerate() {
                    if display && pos == 1 {
                        IPC_VMOS[(h - IPC_VMO_BASE) as usize].owner = child;
                    } else if frame_lease && (pos == 2 || pos == 3) {
                        // Synthetic ServiceFb leases stay globally named and
                        // are revoked with the cohort; no channel ownership
                        // transfer is performed here.
                    } else if let Some(vmo) = vmo_index(h) {
                        IPC_VMOS[vmo].owner = child;
                    } else if h != 0 {
                        // Already checked above, with no intervening execution.
                        let _ = self.links.transfer(owner, child, h);
                    }
                }
                #[cfg(feature = "bsh-env")]
                if specs()[index].name() == b"berry-launcher" {
                    task.session.grant_once_env();
                }
                req.out = task.process_handle(index);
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
                // Low byte = window, higher bytes = restage generation: a
                // handle of a previous generation names nothing (-EBADF).
                let Some(rel) = req.n.checked_sub(PROCESS_BASE) else {
                    return -9;
                };
                let (gen, i) = (rel >> 8, (rel & 0xff) as usize);
                let Some(task) = self.tasks.get_mut(i) else {
                    return -9;
                };
                if i == self.init || gen != u64::from(task.gen)
                    || matches!(task.phase, Phase::Free | Phase::Reaped)
                {
                    return -9;
                }
                match req.op {
                    wire::PROCESS_TERMINATE if task.phase != Phase::Exited => {
                        self.stop_child(i, -9);
                    }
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

    /// Stop a child and retire what it owned: its frame-lease names, its Links
    /// ends and — for the PS/2 bridge — the kernel's keyboard end, so a later
    /// generation starts from a clean pair (4.13). The reverse cohort order
    /// guarantees the launcher is gone before guifbd releases the frames.
    unsafe fn stop_child(&mut self, index: usize, code: i32) {
        let owner = (index + 1) as u8;
        let persistent = self.session_armed();
        self.tasks[index].stop(code, persistent);
        self.links.revoke(owner);
        if self.keyboard.is_some() && specs()[index].name() == b"gui-inputd" {
            if let Some(tx) = self.keyboard.take() {
                let _ = self.links.close(KEYBOARD_OWNER, tx);
            }
        }
    }

    unsafe fn dispatch(&mut self, index: usize, frame: [u64; 8]) -> i32 {
        let [a, b, c, d, nr, arg, rip, _flags] = frame;
        let args = [a as usize, b as usize, c as usize, d as usize];
        let spec = &specs()[index];
        if spec.ipc != 0 && nr == u64::from(wire::IPC) && rip == spec.ipc as u64 + 7 {
            return self.ipc(index, frame).unwrap_or_else(|e| e);
        }
        let owner = (index + 1) as u8;
        let task = &mut self.tasks[index];
        if nr == u64::from(wire::PROCESS_EXIT) && rip == spec.exit as u64 + 7 {
            self.stop_child(index, arg as i32);
            return 0;
        }
        // Both stdio stubs take a u32 Handle in EDI. SysV leaves the high
        // half of RDI unspecified (notably when a pair was packed in a u64).
        let arg = u64::from(arg as u32);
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
            if arg != 1 {
                // A normal child receive is not constrained to the fixed
                // bootstrap stack. berryctl keeps its 256B reply buffer in
                // `.bss` (0x3006350 in the observed run), still inside the
                // child window. Validate the whole destination range against
                // that child's PTEs before copying; the bootstrap path above
                // intentionally remains stack-only.
                let pt = core::ptr::addr_of!(child_pt).cast::<u64>().add(spec.pt_off);
                let leaf = |i: usize| pt.add(i).read_volatile();
                let window = core::slice::from_raw_parts_mut(
                    spec.base as *mut u8,
                    spec.end - spec.base,
                );
                // Links::receive transfers ownership for channel/alias names
                // only; a VMO alias (0x11000..) stays in the IN_FLIGHT state the
                // send path stamped on it. Move it to the receiving task after
                // the copy succeeded, so the launcher can write the reply page.
                let mut received_vmo = 0;
                let rc = self.links.receive(owner, arg as u32, |bytes, hs| {
                    if let [handle] = hs {
                        if vmo_index(*handle).is_some() { received_vmo = *handle; }
                    }
                    bsh_channel::Session::copy_message_window(
                        args,
                        bytes,
                        hs,
                        spec.base,
                        spec.end,
                        leaf,
                        window,
                    )
                });
                if rc == 0 && received_vmo != 0 {
                    if let Some(slot) = vmo_index(received_vmo) {
                        (&mut *core::ptr::addr_of_mut!(IPC_VMOS))[slot].owner = owner;
                    }
                }
                return rc;
            }
            #[cfg(feature = "bsh-env")]
            if task.session.raw() == bsh_channel::DELIVERED_WITH_ENV {
                // Init fixtures require their own rootfs marker. Only the
                // launcher can opt into a delayed diagnostic readback, and
                // only with both the UserDebug gate and a live USB keyboard.
                #[cfg(all(feature = "bsh-input", feature = "bsh-trace"))]
                let usb_probe = spec.name() == b"berry-launcher" && efi_keyboard::usb_active()
                    && crate::x86_trace::armed() && !crash_debug_armed() && !hotplug_armed();
                #[cfg(not(all(feature = "bsh-input", feature = "bsh-trace")))]
                let usb_probe = false;
                // The pointer-frame probe is a q35-only companion to the
                // marker+UserDebug persistent session.  Keep the existing
                // USB probe branch byte-for-byte unchanged when usb-kbd owns
                // the input backend; default desktops never receive this env.
                #[cfg(all(feature = "bsh-input", feature = "bsh-trace"))]
                let pointer_probe = spec.name() == b"berry-launcher" && session_armed()
                    && !efi_keyboard::usb_active() && crate::x86_trace::armed()
                    && !crash_debug_armed() && !hotplug_armed();
                #[cfg(not(all(feature = "bsh-input", feature = "bsh-trace")))]
                let pointer_probe = false;
                let env: &[u8] = if index == self.init && crash_debug_armed() {
                    b"BERRY_X86_CRASH_ROLLBACK=1\0"
                } else if index == self.init && hotplug_armed() {
                    b"BERRY_X86_DESKTOP_HOTPLUG=1\0"
                } else if usb_probe {
                    b"BERRY_PROD_FORM=1\0BERRY_X86_USB_PROBE=1\0"
                } else if pointer_probe {
                    b"BERRY_PROD_FORM=1\0BERRY_X86_POINTER_PROBE=1\0"
                } else {
                    b"BERRY_PROD_FORM=1\0"
                };
                #[cfg(feature = "bsh-desktop-session")]
                if index == self.init && self.control.armed() {
                    return self.control.deliver(owner, |bytes| {
                        task.session.receive_env(arg, args, bytes, spec.stack, stack)
                    });
                }
                return task.session.receive_env(
                    arg,
                    args,
                    env,
                    spec.stack,
                    stack,
                );
            }
            // Frame leases are a supervisor-only authority record.  Mask them
            // from libc-visible processargs slots 5/6 while preserving their
            // numeric names in `task.gifts` for close/revoke bookkeeping.
            let mut visible = task.gifts;
            if task.frame_lease && task.count == 8 {
                visible[5] = 0;
                visible[6] = 0;
            }
            let handles = &visible[..task.count];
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
                #[cfg(feature = "bsh-desktop-session")]
                if index == self.init {
                    self.control.bootstrap(task.session.raw() == bsh_channel::DELIVERED_WITH_ENV);
                }
            }
            return rc;
        }
        if nr != u64::from(wire::CHANNEL_SEND) || rip != spec.send as u64 + 10 {
            return -95;
        }
        let pt = core::ptr::addr_of!(child_pt).cast::<u64>().add(spec.pt_off);
        let leaf = |i: usize| pt.add(i).read_volatile();
        if arg != 2 {
            let h = arg as u32;
            if d > 1 {
                return -22;
            }
            if !bsh_channel::readable(a as usize, b as usize, spec.base, spec.end, leaf) {
                return -14;
            }
            let attached = if d == 0 {
                None
            } else {
                if !bsh_channel::readable(c as usize, 4, spec.base, spec.end, leaf) {
                    return -14;
                }
                Some((c as *const u32).read_unaligned())
            };
            let bytes = core::slice::from_raw_parts(a as *const u8, b as usize);
            let mut vmo_alias_h = None;
            let attached = if let Some(handle) = attached {
                if let Some(slot) = vmo_index(handle) {
                    #[cfg(feature = "bsh-desktop-session")]
                    if let Err(e) = self.control.check(slot, owner, Op::Transfer) { return e; }
                    let rights = (&*core::ptr::addr_of!(IPC_VMOS))[slot].rights;
                    let alias = match vmo_alias(owner, handle, rights) {
                        Ok(alias) => alias,
                        Err(e) => return e,
                    };
                    (&mut *core::ptr::addr_of_mut!(IPC_VMOS))[vmo_index(alias).unwrap()].owner = IPC_OWNER_IN_FLIGHT;
                    vmo_alias_h = Some(alias);
                    Some(alias)
                } else { Some(handle) }
            } else { None };
            let rc = self.links.send(owner, h, bytes, attached).err().unwrap_or(0);
            if rc != 0 {
                if let Some(alias) = vmo_alias_h {
                    (&mut *core::ptr::addr_of_mut!(IPC_VMOS))[vmo_index(alias).unwrap()] = IpcVmoSlot::EMPTY;
                }
            }
            return rc;
        }
        if index == self.init {
            return task.session.send(arg, args, |p, n| {
                // Don't overwrite guifbd's scanout with the serial mirror.
                if self.display_entry.is_some() {
                    if !bsh_channel::readable(p, n, spec.base, spec.end, leaf) {
                        return Err(-14);
                    }
                    serial_puts(core::slice::from_raw_parts(p as *const u8, n));
                    return Ok(());
                }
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
        let service_slot = core::ptr::addr_of_mut!(pdpt)
            .cast::<u64>()
            .add(ServiceFb::SLOT);
        let l4 = core::ptr::addr_of!(pml4);
        // One syscall per runnable task per turn. A full output queue sleeps
        // its writer until init drains it; a stopped window never re-enters.
        // 524288 turns (was 4096): the signed TREE_QUERY exporter needs five
        // presented frames, and under TCG the launcher's overdue vsync wait
        // keeps the cohort runnable at tens of thousands of turns per second
        // for the whole session. The boot probe itself is bounded by guest
        // time; this is the loud last resort (~17 s of full-speed spinning).
        // The hotplug fixture (4.13) runs two such generations: double cap,
        // gated, so the production cohort keeps its historic budget.
        let turns = if self.session_armed() { u64::MAX }
                    else if hotplug_armed() { 1_048_576 } else { 524_288 };
        for _ in 0..turns {
            // Only accept IRQ0 between turns with all CPL3 windows withdrawn.
            // Halt only once the whole cohort is parked: a waiting init with
            // a launcher or guifbd still rendering must not pace the boot at
            // the PIT tick, while an all-blocked cohort lets PS/2 arrive
            // without a busy loop.
            let waiting = self.tasks[self.init].wait.is_some();
            let idle = waiting
                && self
                    .tasks
                    .iter()
                    .all(|t| !matches!(t.phase, Phase::Running | Phase::OutputClosed) || t.wait.is_some());
            if idle {
                asm!("sti", "hlt", "cli", options(nostack));
            } else {
                asm!("sti", "nop", "cli", options(nostack));
            }
            #[cfg(feature = "bsh-desktop-session")]
            self.control.poll();
            if let Some(tx) = self
                .keyboard
                // The kernel keyboard backend is the sole PS/2 + HID reader while
                // the composition is live; bytes only ever flow to gui-inputd's
                // stdin, and bsh re-initializes the controller in IRQ mode after
                // teardown.  Delivery cannot depend on `waiting`: init may keep
                // draining service output instead of parking in WAIT_MANY.
                .filter(|&h| self.links.signals(KEYBOARD_OWNER, h) == Ok(2))
            {
                match efi_keyboard::poll_event() {
                    Some(efi_keyboard::PollEvent::Key(byte))
                        if !matches!(byte, efi_keyboard::PGUP_SENTINEL | efi_keyboard::PGDN_SENTINEL) =>
                    {
                        let _ = self.links.send(KEYBOARD_OWNER, tx, &[byte], None);
                    }
                    Some(efi_keyboard::PollEvent::Aux(packet)) => {
                        // The existing keyboard Links pair carries one-byte
                        // translated keys and raw three-byte AUX packets. The
                        // message length is the discriminator; no new tag,
                        // syscall, or wire operation is introduced.
                        let _ = self.links.send(KEYBOARD_OWNER, tx, &packet, None);
                    }
                    _ => {}
                }
            }
            for (i, spec) in specs().iter().enumerate() {
                let task = &mut self.tasks[i];
                if !matches!(task.phase, Phase::Running | Phase::OutputClosed) {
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
                let display = task.display;
                let lease = task.frame_lease;
                if display || lease {
                    service_slot.write_volatile(self.display_entry.unwrap());
                }
                asm!("mov cr3, {}", in(reg) l4, options(nostack));
                // libc's exit sends the stdout EOF and then calls
                // PROCESS_EXIT one syscall later; the old supervisor froze
                // the task at the EOF and lost its exit code. A task seen
                // already closed gets exactly one more syscall: the exit
                // completes it, anything else (park's unsupported clock
                // loop) freezes it instead of spinning one syscall per turn.
                let closing = matches!(task.phase, Phase::OutputClosed);
                let frame = if let Some(f) = task.wait.take() {
                    EXIT_RIP.store(spec.exit + 7, Ordering::Relaxed);
                    task.redeliver = true;
                    f
                } else {
                    task.step(spec)
                };
                let status = self.dispatch(i, frame);
                if closing && matches!(self.tasks[i].phase, Phase::OutputClosed) {
                    self.tasks[i].phase = Phase::Parked;
                }
                self.tasks[i].regs[2] = status as i64 as u64;
                EXIT_RIP.store(0, Ordering::Relaxed);
                if display || lease {
                    service_slot.write_volatile(0);
                }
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
    use berry_hofface::bootinfo as bi;
    bi::wr64(page, bi::OFF_GUI_MODE, bi::GUI_SPLASH);
    bi::wr64(page, bi::OFF_HZ, SOFT_PANEL_HZ as u64);
    bi::wr64(
        page,
        bi::OFF_FLAGS,
        bi::flags_pack(berry_hofface::BOOT_FACE_SPLASH, true, false, false),
    );
    slots[i] = IpcVmoSlot {
        live: 1,
        owner,
        size: IPC_PAGE as u16,
        mapped: 0,
        backing: i as u8,
        rights: IPC_VMO_RIGHT_READ | IPC_VMO_RIGHT_TRANSFER,
        _pad: 0,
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
    if form.contains(&0) || form.len() > SPAWN_MAX - 8 {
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
    #[cfg(feature = "bsh-trace")]
    let crash_debug = crate::x86_trace::armed()
        && entry(b"etc/x86-crash-rollback-debug").is_some();
    #[cfg(feature = "bsh-trace")]
    CRASH_DEBUG.store(crash_debug, Ordering::Release);
    // 4.13: the hot stop/start fixture has its own marker behind the same
    // fw_cfg gate; it never arms together with the crash fixture's env.
    #[cfg(feature = "bsh-trace")]
    let hotplug_debug = crate::x86_trace::armed() && !crash_debug
        && entry(b"etc/x86-desktop-hotplug-debug").is_some();
    #[cfg(feature = "bsh-trace")]
    HOTPLUG_DEBUG.store(hotplug_debug, Ordering::Release);
    #[cfg(feature = "bsh-desktop-session")]
    let mut control = session::Control::arm(
        owner, crash_debug, hotplug_debug, entry(b"etc/x86-desktop-persistent"),
    );
    #[cfg(feature = "bsh-desktop-session")]
    let persistent = control.armed();
    #[cfg(all(feature = "bsh-env", not(feature = "bsh-desktop-session")))]
    let persistent = false;
    #[cfg(feature = "bsh-env")]
    if crash_debug_armed() || hotplug_armed() || persistent {
        tasks[init].session.grant_once_env();
    }
    let info = fbinfo(owner);
    // A supervisor identity mapping (e.g. an overlapping BAR) always wins.
    let slot = core::ptr::addr_of!(pdpt).cast::<u64>().add(ServiceFb::SLOT);
    let display_entry = if info.is_some() && slot.read_volatile() == 0 {
        (*core::ptr::addr_of_mut!(SERVICE_FB)).prepare(&*core::ptr::addr_of!(FB_TABLES))
    } else {
        None
    };
    let links = &mut *core::ptr::addr_of_mut!(BOOT_LINKS);
    let saved_fs = rdmsr(FS);
    let mut fx = Fx([0; 512]);
    asm!("fxsave64 [{}]", in(reg) fx.0.as_mut_ptr(), options(nostack));
    pic_init(); // PIT only, no user-mode interrupts or preemption
    pit_init();
    ACTIVE.store(true, Ordering::Relaxed);
    Cohort {
        init,
        #[cfg(feature = "bsh-desktop-session")]
        control: &mut control,
        tasks,
        contract: entry(b"etc/product-contract"),
        info,
        links,
        keyboard: None,
        display_entry,
        receipt: boot_receipt(FB_VMO),
    }
    .run();
    ACTIVE.store(false, Ordering::Relaxed);
    outb(PIC1_DATA, 0xff);
    if display_entry.is_some() {
        (*core::ptr::addr_of_mut!(SERVICE_FB)).revoke();
        efi_window::put(12); // clear the former scanout before returning to bsh
    }
    asm!("fxrstor64 [{}]", in(reg) fx.0.as_ptr(), options(nostack));
    wrmsr(FS, saved_fs);
    // Even a failed init cannot leak grants to the next foreground session.
    *links = Links::EMPTY;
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
    #[cfg(feature = "bsh-desktop-session")]
    control.release_page(owner);
    let pt = core::ptr::addr_of!(bsh_pt).cast::<u64>();
    for n in 0..3 {
        l2.add(1 + n).write_volatile(pt.add(n * 512) as u64 | 7);
    }
    asm!("mov cr3, {}", in(reg) l4, options(nostack));
    serial_puts(b"X86 init grants revoked\n");
}
