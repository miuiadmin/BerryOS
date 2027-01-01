//! PVH-only cooperative kernel executor. Each CPU has one generation-tagged
//! inbox and a local two-entry FIFO. The BSP is the only producer/reaper.
//! Never use the scheduler's switch hook here: it updates the *BSP* TSS.rsp0.
use super::{local_id, on_stack, rsp, send, smp, wait, work, AP, BSP, FAILED};
use crate::sched_hal::task::TaskContext;
use berry_sched::parallel::Plan;
use core::arch::asm;
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering::*};

pub(super) const BELL: u32 = 0xe5;
const CPUS: usize = smp::MAX_CPUS;
const STACK: usize = 16 * 1024;
const DISPATCHER: usize = 2;
const PHASE: u32 = 7;
const FREE: u32 = 0;
const POSTED: u32 = 1;
const READY: u32 = 2;
const RUNNING: u32 = 3;
const DONE: u32 = 4;
const EXIT: u32 = 1 << 16;

// Only the physical owner may touch these three contexts or these two stacks.
// Neither the IRQ handler nor the BSP reaper accesses another CPU's context.
#[repr(align(4096))]
struct Stacks([[[u8; STACK]; 2]; CPUS]);
static mut STACKS: Stacks = Stacks([[[0; STACK]; 2]; CPUS]);
static mut CTX: [[TaskContext; 3]; CPUS] = [[TaskContext::ZERO; 3]; CPUS];

#[repr(align(64))]
struct Mail {
    state: AtomicU32, // generation << 3 | phase; FREE retains the last generation
    first: AtomicU32,
    end: AtomicU32,
    event: AtomicU32,
    apic: AtomicU32,
    turns: AtomicU32,
    resumed: AtomicU32,
    retired: AtomicU32,
    trace: AtomicU32,
    saved_sp: [AtomicUsize; 2],
}
static MAIL: [Mail; CPUS] = [const {
    Mail {
        state: AtomicU32::new(FREE),
        first: AtomicU32::new(0),
        end: AtomicU32::new(0),
        event: AtomicU32::new(0),
        apic: AtomicU32::new(0),
        turns: AtomicU32::new(0),
        resumed: AtomicU32::new(0),
        retired: AtomicU32::new(0),
        trace: AtomicU32::new(0),
        saved_sp: [const { AtomicUsize::new(0) }; 2],
    }
}; CPUS];
static PARKED: AtomicU32 = AtomicU32::new(0);
static ACTIVE: AtomicU32 = AtomicU32::new(0);
static BELLS: AtomicU32 = AtomicU32::new(0);
static ARRIVED: AtomicU32 = AtomicU32::new(0);

/// IRQ path: authorize exactly one wakeup per posted generation. No stack
/// switch or matrix work until IRET has restored the idle dispatcher.
pub(super) fn notify(cpu: usize) -> bool {
    let m = &MAIL[cpu];
    let s = m.state.load(Acquire);
    s & PHASE == POSTED
        && m.state
            .compare_exchange(s, (s & !PHASE) | READY, AcqRel, Acquire)
            .is_ok()
        && BELLS.fetch_or(1 << cpu, AcqRel) & (1 << cpu) == 0
}

pub(super) fn idle(cpu: usize) -> ! {
    let bit = 1 << cpu;
    super::PRIVATE_IDLE_SEEN.fetch_or(bit, AcqRel);
    loop {
        PARKED.fetch_or(bit, Release);
        loop {
            // STI's shadow closes the negative-check / HLT race.
            unsafe {
                asm!("cli", options(nostack));
            }
            if super::SHARED_GATE.load(Acquire) {
                super::shared_secondary_main(cpu);
            }
            if MAIL[cpu].state.load(Acquire) & PHASE == READY {
                break;
            }
            unsafe {
                asm!("sti", "hlt", options(nostack));
            }
        }
        PARKED.fetch_and(!bit, AcqRel);
        unsafe {
            asm!("sti", options(nostack));
        }
        if !drain(cpu) {
            FAILED.store(true, Release);
            crate::x86_halt();
        }
        if super::SHARED_GATE.load(Acquire) {
            super::shared_secondary_main(cpu);
        }
    }
}

fn ctx(cpu: usize, slot: usize) -> *mut TaskContext {
    unsafe { addr_of_mut!(CTX[cpu][slot]) }
}
fn stack(cpu: usize, lane: usize) -> core::ops::Range<usize> {
    let base = unsafe { addr_of_mut!(STACKS.0[cpu][lane]) as usize };
    base..base + STACK
}

// SAFETY: this owner is switching only between its pinned dispatcher and one
// of its own live kernel tasks. The two-argument SysV switch saves RSP and
// callee-saved registers without changing TSS, HAL topology or task ownership.
unsafe fn switch(cpu: usize, from: usize, to: usize) {
    asm!("cli", options(nostack));
    crate::context_switch(ctx(cpu, from), ctx(cpu, to));
    asm!("sti", options(nostack));
}

/// Two ready tasks receive 2:1 row budgets, alternating which one is heavy
/// between generations. Both retire, even for a partial final quantum.
fn quota(epoch: u32, lane: usize) -> u32 {
    if lane as u32 == (epoch - 1) & 1 {
        2
    } else {
        1
    }
}

extern "C" fn task(arg: usize) -> ! {
    unsafe {
        asm!("sti", options(nostack));
    }
    let (cpu, lane) = (arg / 2, arg % 2);
    let m = &MAIL[cpu];
    let state = m.state.load(Acquire);
    let epoch = state >> 3;
    let first = m.first.load(Relaxed);
    let end = m.end.load(Relaxed);
    let q = quota(epoch, lane);
    // Cursor and witness live across suspensions on this task's own stack or
    // in its callee-saved registers. No cursor is reconstructed by the FIFO.
    let mut cursor = first + if lane == 0 { 0 } else { 3 - q };
    let mut witness = 0u64;
    let mut ok = state & PHASE == RUNNING;
    while ok && cursor < end {
        if !stack(cpu, lane).contains(&rsp())
            || !crate::x86_irq_enabled()
            || m.apic.load(Relaxed) != local_id()
            || m.state.load(Acquire) != state
        {
            break;
        }
        let rows = q.min(end - cursor);
        for row in cursor..cursor + rows {
            ok &= work::compute(epoch, arg, row);
            if row == first {
                // Every selected CPU must have produced its first result
                // before any CPU can finish the batch.
                ARRIVED.fetch_or(1 << cpu, AcqRel);
                let mask = ACTIVE.load(Acquire);
                ok &= wait(|| ARRIVED.load(Acquire) == mask);
            }
        }
        if !ok {
            break;
        }
        cursor += 3;
        let last = cursor >= end;
        let cookie = (epoch as u64) << 32 | (arg as u64) << 16 | cursor as u64;
        unsafe {
            addr_of_mut!(witness).write_volatile(cookie);
        }
        m.event.store(
            ((lane as u32 + 1) << 8) | rows | if last { EXIT } else { 0 },
            Release,
        );
        unsafe {
            switch(cpu, lane, DISPATCHER);
        }
        // Only reachable after a genuine re-dispatch; a finished task must
        // never be resumed. Check a stack local before counting restoration.
        if last || unsafe { addr_of_mut!(witness).read_volatile() } != cookie {
            break;
        }
        m.resumed.fetch_add(1, Relaxed);
    }
    FAILED.store(true, Release);
    unsafe {
        switch(cpu, lane, DISPATCHER);
    }
    crate::x86_halt()
}

fn drain(cpu: usize) -> bool {
    let m = &MAIL[cpu];
    let id = local_id();
    let state = m.state.load(Acquire);
    let tag = state & !PHASE;
    let owner = if cpu == 0 {
        BSP.load(Acquire) == id
    } else {
        AP[cpu].apic_id.load(Acquire) == id && on_stack(cpu, rsp())
    };
    if !owner
        || state & PHASE != READY
        || !crate::x86_irq_enabled()
        || m.state
            .compare_exchange(state, tag | RUNNING, AcqRel, Acquire)
            .is_err()
    {
        return false;
    }
    m.apic.store(id, Relaxed);
    m.resumed.store(0, Relaxed);
    let mut fifo = [0usize, 1];
    for lane in fifo {
        let top = stack(cpu, lane).end;
        // The previous generation was retired on this dispatcher, never on
        // its own stack. Both terminal frames are now safe to replace.
        let new = TaskContext::new_kernel(task, 2 * cpu + lane, top);
        unsafe {
            ctx(cpu, lane).write(new);
        }
    }
    let (mut head, mut len) = (0usize, 2usize);
    let (mut turns, mut retired, mut trace) = (0u32, 0u32, 0u32);
    while len != 0 {
        let lane = fifo[head];
        head ^= 1;
        len -= 1;
        m.event.store(0, Relaxed);
        unsafe {
            switch(cpu, DISPATCHER, lane);
        }
        let event = m.event.load(Acquire);
        let sp = unsafe { (*ctx(cpu, lane)).rsp as usize };
        if FAILED.load(Acquire)
            || !stack(cpu, lane).contains(&sp)
            || (event >> 8) & 255 != lane as u32 + 1
            || !(1..=quota(tag >> 3, lane)).contains(&(event & 255))
        {
            return false;
        }
        m.saved_sp[lane].store(sp, Relaxed);
        turns += 1;
        trace = trace.rotate_left(5) ^ event;
        if event & EXIT == 0 {
            fifo[(head + len) & 1] = lane;
            len += 1;
        } else {
            unsafe {
                ctx(cpu, lane).write(TaskContext::ZERO);
            }
            retired += 1;
        }
    }
    if retired != 2 || m.resumed.load(Relaxed) + retired != turns {
        return false;
    }
    m.turns.store(turns, Relaxed);
    m.retired.store(retired, Relaxed);
    m.trace.store(trace, Relaxed);
    m.state.store(tag | DONE, Release);
    true
}

pub(super) struct Ticket {
    pub epoch: u32,
    pub mask: u32,
    pub reused: u32,
}

/// Single BSP producer. Validate all destinations before publishing any.
/// A timeout is terminal: no outstanding stack or payload gets reused.
pub(super) fn submit(n: usize, epoch: u32, p: &Plan) -> Result<Ticket, &'static str> {
    if n == 0 || n > CPUS {
        return Err("PVH CPU count outside HAL capacity");
    }
    let allowed = smp::cpu_mask_for_count(n);
    let mask = p.mask.to_u32().ok_or("parallel mask exceeds x86 PVH width")?;
    if mask == 0
        || mask & !allowed != 0
        || !(1..=u32::MAX >> 3).contains(&epoch)
        || ACTIVE.load(Acquire) != 0
        || !wait(|| PARKED.load(Acquire) == allowed & !1)
    {
        return Err("kernel queues busy or unparked");
    }
    let mut reused = 0;
    for (cpu, m) in MAIL[..n].iter().enumerate() {
        let prior = m.state.load(Acquire);
        if prior & PHASE != FREE || prior >> 3 >= epoch {
            return Err("stale kernel ticket");
        }
        if mask & (1 << cpu) != 0 {
            if p.range(cpu).len() < 3 {
                return Err("short kernel shard");
            }
            if prior != FREE {
                reused |= 1 << cpu;
            }
        }
    }
    ARRIVED.store(0, Relaxed);
    BELLS.store(0, Relaxed);
    ACTIVE.store(mask, Release);
    for (cpu, m) in MAIL[..n].iter().enumerate() {
        if mask & (1 << cpu) == 0 {
            continue;
        }
        let range = p.range(cpu);
        m.first.store(range.start, Relaxed);
        m.end.store(range.end, Relaxed);
        m.state
            .store(epoch << 3 | if cpu == 0 { READY } else { POSTED }, Release);
        if cpu != 0 && !send(AP[cpu].apic_id.load(Acquire), 0x4000 | BELL) {
            return Err("kernel doorbell timeout");
        }
    }
    Ok(Ticket {
        epoch,
        mask,
        reused,
    })
}

impl Ticket {
    pub fn join(&self) -> Result<u32, &'static str> {
        if self.mask & 1 != 0 && !drain(0) {
            return Err("BSP kernel queue failed");
        }
        let done = self.epoch << 3 | DONE;
        if !wait(|| {
            (0..CPUS)
                .all(|cpu| self.mask & (1 << cpu) == 0 || MAIL[cpu].state.load(Acquire) == done)
                && PARKED.load(Acquire) & self.mask == self.mask & !1
        }) {
            return Err("kernel join timeout");
        }
        let bells = BELLS.load(Acquire);
        if bells != self.mask & !1 || ARRIVED.load(Acquire) != self.mask {
            return Err("kernel rendezvous mismatch");
        }
        Ok(bells)
    }

    pub fn reap(self) -> Result<u32, &'static str> {
        let tag = self.epoch << 3;
        let mut freed = 0;
        for (cpu, m) in MAIL.iter().enumerate() {
            if self.mask & (1 << cpu) == 0 {
                continue;
            }
            m.state
                .compare_exchange(tag | DONE, tag | FREE, AcqRel, Acquire)
                .map_err(|_| "kernel ticket reaped twice")?;
            freed |= 1 << cpu;
        }
        ACTIVE.store(0, Release);
        Ok(freed)
    }
}

pub(super) struct Receipt {
    pub apic: u32,
    pub turns: u32,
    pub resumed: u32,
    pub retired: u32,
    pub trace: u32,
    pub sp: [usize; 2],
}

pub(super) fn receipt(cpu: usize) -> Receipt {
    let m = &MAIL[cpu];
    Receipt {
        apic: m.apic.load(Relaxed),
        turns: m.turns.load(Relaxed),
        resumed: m.resumed.load(Relaxed),
        retired: m.retired.load(Relaxed),
        trace: m.trace.load(Relaxed),
        sp: core::array::from_fn(|i| m.saved_sp[i].load(Relaxed)),
    }
}
