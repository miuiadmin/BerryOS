//! One boot gift → one non-duplicable Event → one bounded self trace.
//! No global observer, user-memory lookups or scheduler telemetry records.

use super::*;
use berry_hal_aarch64::{fwcfg, kern_lock::kern_acquire_irqsave_reentrant, timer};
use berry_telface::syscall_trace::*;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static ARMED: AtomicBool = AtomicBool::new(false);
static OWNER: AtomicU64 = AtomicU64::new(0);

struct Session {
    issued: bool,
    pid: u32,
    remaining: usize,
    pending: Option<SyscallTraceRecordV1>,
    ring: SyscallTraceRing,
}

// KL serializes *all* accesses, including the lock-free SVC classes' short
// entry/return windows. Never hold a guard or a borrow across the handler.
static mut SESSION: Session = Session {
    issued: false,
    pid: 0,
    remaining: 0,
    pending: None,
    ring: SyscallTraceRing::new(),
};

pub(super) fn install() {
    // Same exact fw_cfg contract as the RSP target. No trimming or defaults.
    let Some(gift) = fwcfg::find_file("opt/berry/debug-gift") else {
        return;
    };
    let mut flag = [0];
    if gift.size != 1 || !fwcfg::read_to(&gift, &mut flag) || flag != *b"1" {
        return;
    }
    let Some(build) = fwcfg::find_file("opt/berry/build-type") else {
        return;
    };
    let mut bytes = [0; 9];
    let Some(ty) = bytes.get_mut(..build.size as usize) else {
        return;
    };
    if fwcfg::read_to(&build, ty) && (ty == b"userdebug" || ty == b"eng") {
        ARMED.store(true, Ordering::Release);
        berry_hal_aarch64::syscall::set_trace_entry(enter);
    }
}

/// Only the one-shot issuer can mint an Event with INSPECT. Ordinary events
/// have SIGNAL|DUPLICATE|TRANSFER and duplicate/replace cannot amplify rights.
const GIFT_RIGHTS: Rights = RIGHT_INSPECT | RIGHT_TRANSFER;

pub(super) fn control(
    tf: &TrapFrame,
    table: &mut HandleTable,
    auth: NonNull<ObjRef>,
    can_issue: bool,
) -> Result<i64, i32> {
    if !ARMED.load(Ordering::Acquire) {
        return Err(ERR_NOT_SUPPORTED);
    }
    let r = &tf.regs;
    if caller_is_el1(tf) || auth.as_ptr() as usize != berry_sched::current_pinned() {
        return Err(ERR_ACCESS_DENIED);
    }
    if r[5] != 0 || r[6] != 0 {
        return Err(ERR_INVALID_ARG);
    }
    // SAFETY: Process/MANAGE checked by sys_policy_bind, current task pins
    // this object. The two policy keys are monotonic IDs, never proc_tag.
    let key = unsafe { auth.as_ref().obj.as_process() }
        .ok_or(ERR_BAD_HANDLE)?
        .policy_key;
    let pid = u32::try_from(key).map_err(|_| ERR_OUT_OF_RANGE)?;
    let task = berry_sched::current_policy_key();
    if pid == 0 || task == 0 {
        return Err(ERR_ACCESS_DENIED);
    }
    // SAFETY: policy_bind is TABLE-class (KL), including all copy-out paths.
    let s = unsafe { &mut *(&raw mut SESSION) };
    match r[2] {
        SYSCALL_TRACE_GIFT => {
            if !can_issue || s.issued {
                return Err(ERR_ACCESS_DENIED);
            }
            if r[4] != 0 {
                return Err(ERR_INVALID_ARG);
            }
            let h = table.insert(KernelObj::Event(Event::new()), GIFT_RIGHTS)?;
            if let Err(e) = copy_out_u32(false, r[3], h) {
                let _ = table.close(h);
                return Err(e);
            }
            s.issued = true;
            Ok(0)
        }
        SYSCALL_TRACE_ENABLE => {
            if !s.issued || s.pid != 0 || !(1..=SYSCALL_TRACE_MAX_CALLS as u64).contains(&r[4]) {
                return Err(ERR_ACCESS_DENIED);
            }
            let h = u32::try_from(r[3]).map_err(|_| ERR_BAD_HANDLE)?;
            if !matches!(
                table.get_raw(h, ObjType::Event, GIFT_RIGHTS),
                Ok((_, GIFT_RIGHTS))
            ) {
                return Err(ERR_ACCESS_DENIED);
            }
            table.close(h)?;
            s.pid = pid;
            s.remaining = r[4] as usize;
            s.ring.set_enabled(true);
            OWNER.store(task, Ordering::Release);
            Ok(0)
        }
        SYSCALL_TRACE_READ if s.pid == pid && OWNER.load(Ordering::Acquire) == task => {
            dump(&s.ring, r[3], r[4] as usize)
        }
        _ => Err(ERR_ACCESS_DENIED),
    }
}

fn dump(ring: &SyscallTraceRing, dst: u64, len: usize) -> Result<i64, i32> {
    if dst == 0 && len == 0 {
        return Ok(ring.events() as i64);
    }
    // Validate the whole frame before writing. Keep the PT lock across the
    // batch, reusing a 96-byte window, not a second buffer or a 6 KiB stack.
    let mut buf = [0; SYSCALL_TRACE_RECEIPT_HDR];
    let need = ring.encode_header(&mut buf).map_err(|_| ERR_BAD_STATE)?;
    if len < need {
        return Err(ERR_INVALID_ARG);
    }
    let _pt = crate::vmar::pt_lock_current();
    if !access_ok(false, dst, need as u64, true) {
        return Err(ERR_FAULT);
    }
    let mut page = SAME_PAGE_NONE;
    copy_to_user_locked(false, dst, &buf, &mut page)?;
    let mut addr = dst + buf.len() as u64;
    for i in 0..ring.events() {
        let rec = ring.at(i).ok_or(ERR_BAD_STATE)?;
        syscall_trace_record_write(&rec, &mut buf);
        copy_to_user_locked(false, addr, &buf, &mut page)?;
        addr += SYSCALL_TRACE_RECORD_SIZE as u64;
    }
    Ok(need as i64)
}

/// (class, arity capped at three, scalar register mask). Default deny:
/// unknown calls contribute no register values; addresses and unclassified
/// slots get a constant redaction, not a hash of a pointer or its contents.
fn layout(nr: usize) -> (u8, usize, u8) {
    match nr {
        NR_HANDLE_CLOSE => (SYSCALL_CLASS_SECURITY, 1, 1),
        NR_HANDLE_DUPLICATE | NR_HANDLE_REPLACE | NR_PROCESS_PLEDGE => {
            (SYSCALL_CLASS_SECURITY, 3, 3)
        }
        NR_CPRNG_DRAW => (SYSCALL_CLASS_SECURITY, 2, 2),
        NR_OBJECT_SIGNAL | NR_OBJECT_WAIT_ONE => (SYSCALL_CLASS_CHANNEL, 3, 7),
        NR_OBJECT_WAIT_MANY => (SYSCALL_CLASS_CHANNEL, 3, 4),
        NR_EVENT_CREATE => (SYSCALL_CLASS_CHANNEL, 2, 1),
        NR_CHANNEL_CREATE | NR_CHANNEL_RECV => (SYSCALL_CLASS_CHANNEL, 3, 1),
        NR_CHANNEL_SEND | NR_CHANNEL_RECV_N => (SYSCALL_CLASS_CHANNEL, 3, 5),
        NR_VMO_COMMIT
        | NR_VMO_DECOMMIT
        | NR_VMO_CACHE_OP
        | NR_VMAR_MAP
        | NR_PAGER_SUPPLY_PAGES
        | NR_PAGER_SUPPLY_MAPPED => (SYSCALL_CLASS_MEMORY, 3, 7),
        NR_VMO_READ | NR_VMO_WRITE | NR_VMAR_UNMAP => (SYSCALL_CLASS_MEMORY, 3, 5),
        NR_VMO_CREATE | NR_VMO_GET_PHYS | NR_VMAR_ALLOCATE | NR_VMAR_PROTECT => {
            (SYSCALL_CLASS_MEMORY, 3, 3)
        }
        NR_VMO_GET_SIZE => (SYSCALL_CLASS_MEMORY, 2, 1),
        NR_PAGER_SUPPLY_MAPPED_TABLE => (SYSCALL_CLASS_MEMORY, 2, 2),
        NR_THREAD_SLEEP => (SYSCALL_CLASS_TIME, 1, 1),
        NR_CLOCK_READ => (SYSCALL_CLASS_TIME, 2, 1),
        NR_TIMER_SET => (SYSCALL_CLASS_TIME, 3, 7),
        NR_THREAD_YIELD => (SYSCALL_CLASS_SCHED, 0, 0),
        NR_SCHED_GETATTR | NR_SCHED_SETATTR => (SYSCALL_CLASS_SCHED, 2, 1),
        NR_SCHED_UTIL_SNAPSHOT => (SYSCALL_CLASS_SCHED, 2, 2),
        0x83 => (SYSCALL_CLASS_SCHED, 3, 3),
        0x84 => (SYSCALL_CLASS_IO, 3, 5),
        NR_CBOX_DRAIN => (SYSCALL_CLASS_IO, 3, 2),
        NR_BOOT_EVENT | NR_POWER_CAP_COMMIT => (SYSCALL_CLASS_IO, 3, 7),
        NR_POWER_UCLAMP_COMMIT => (SYSCALL_CLASS_IO, 2, 3),
        NR_POWER_OFF => (SYSCALL_CLASS_IO, 0, 0),
        NR_PROCESS_CREATE | NR_THREAD_CREATE | NR_PROCESS_SUSPEND | NR_PROCESS_START => {
            (SYSCALL_CLASS_PROCESS, 3, 3)
        }
        NR_THREAD_START => (SYSCALL_CLASS_PROCESS, 3, 1),
        NR_PROCESS_STATS | NR_PROCESS_GET_EXIT_CODE => (SYSCALL_CLASS_PROCESS, 2, 1),
        NR_PROCESS_TERMINATE | NR_SIGNAL_SEND => (SYSCALL_CLASS_PROCESS, 2, 3),
        NR_SIGNAL_TAKE => (SYSCALL_CLASS_PROCESS, 1, 0),
        NR_PROCESS_EXIT => (SYSCALL_CLASS_PROCESS, 1, 1),
        NR_THREAD_EXIT => (SYSCALL_CLASS_PROCESS, 0, 0),
        _ => (SYSCALL_CLASS_OTHER, 0, 0),
    }
}

fn enter(tf: &TrapFrame) -> Option<fn(i64)> {
    let owner = OWNER.load(Ordering::Acquire);
    let r = &tf.regs;
    if owner == 0
        || caller_is_el1(tf)
        || berry_sched::current_pinned() == 0
        || owner != berry_sched::current_policy_key()
        || (r[0] == 0x83
            && matches!(
                r[2],
                SYSCALL_TRACE_READ | SYSCALL_TRACE_GIFT | SYSCALL_TRACE_ENABLE
            ))
    {
        return None;
    }
    let _kl = kern_acquire_irqsave_reentrant();
    // SAFETY: KL held; exactly one owner thread can have an EL0 SVC in flight.
    let s = unsafe { &mut *(&raw mut SESSION) };
    if s.remaining == 0 {
        return None;
    }
    let (class, count, mask) = layout(r[0] as usize);
    let mut args = [SyscallTraceArg::redacted(0); 3];
    for i in 0..count {
        if mask & (1 << i) != 0 {
            args[i] = SyscallTraceArg::scalar(r[i + 1]);
        }
    }
    s.pending = SyscallTraceRecordV1::new(
        timer::cntvct(),
        0,
        owner,
        s.pid,
        r[0] as u32,
        class.into(),
        &args[..count],
        0,
        0,
    );
    Some(finish)
}

fn finish(ret: i64) {
    let end = timer::cntvct();
    let _kl = kern_acquire_irqsave_reentrant();
    // SAFETY: KL held; callback belongs to the returning owner's SVC stack.
    let s = unsafe { &mut *(&raw mut SESSION) };
    if let Some(mut event) = s.pending.take() {
        event.duration = end.wrapping_sub(event.vct);
        event.ret = ret;
        event.errno = if ret < 0 {
            ret.wrapping_neg() as i32
        } else {
            0
        };
        s.ring.push(event);
        s.remaining -= 1;
    }
}

pub(super) fn retire(pid: u64) {
    if OWNER.load(Ordering::Acquire) == 0 {
        return;
    }
    let _kl = kern_acquire_irqsave_reentrant();
    // SAFETY: last-thread exit under KL. Do not re-arm the spent boot gift.
    let s = unsafe { &mut *(&raw mut SESSION) };
    if u64::from(s.pid) == pid {
        OWNER.store(0, Ordering::Release);
        s.remaining = 0;
        s.pending = None;
        s.ring.set_enabled(false);
    }
}
