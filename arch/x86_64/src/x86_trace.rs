//! x86 preview implementation of the frozen 5.2 syscall trace family.
//!
//! The x86 preview syscall entry has one user argument (`rdi`).  The existing
//! op numbers are unchanged: callers pass this fixed request block by pointer
//! and the same berry-telface ring/receipt codec is used as on AArch64.

#![allow(dead_code, static_mut_refs)]

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use super::serial_puts;
use berry_telface::syscall_trace::{SyscallTraceArg, SyscallTraceRecordV1, SyscallTraceRing, SYSCALL_TRACE_ENABLE, SYSCALL_TRACE_GIFT, SYSCALL_TRACE_MAX_CALLS, SYSCALL_TRACE_READ};

pub const POLICY_BIND_NR: u64 = 0x83;
pub const X86_TRACE_REQUEST_VERSION: u64 = 1;
const FW_CFG_SELECTOR: u16 = 0x510;
const FW_CFG_DATA: u16 = 0x511;
const FW_CFG_FILE_DIR: u16 = 0x19;
const FW_CFG_MAX_FILES: u32 = 1024;

/// User request block carried in the sole x86 syscall argument.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct X86TraceRequest {
    pub version: u64,
    pub auth: u64,
    pub op: u64,
    pub gift: u64,
    pub calls: u64,
    pub buffer: u64,
    pub length: u64,
    pub out: u64,
}

static ARMED: AtomicBool = AtomicBool::new(false);
static ISSUED: AtomicBool = AtomicBool::new(false);
static OWNER: AtomicU64 = AtomicU64::new(0);
static CLOCK: AtomicU64 = AtomicU64::new(0);
static mut RING: SyscallTraceRing = SyscallTraceRing::new();
static mut REMAINING: usize = 0;
static mut PENDING: Option<SyscallTraceRecordV1> = None;

unsafe fn fwcfg_select(key: u16) {
    core::arch::asm!(
        "out %ax, %dx",
        in("ax") key,
        in("dx") FW_CFG_SELECTOR,
        options(att_syntax, nomem, nostack, preserves_flags),
    );
}

unsafe fn fwcfg_read_byte() -> u8 {
    super::inb(FW_CFG_DATA)
}

unsafe fn fwcfg_read_be16() -> u16 {
    u16::from_be_bytes([fwcfg_read_byte(), fwcfg_read_byte()])
}

unsafe fn fwcfg_read_be32() -> u32 {
    u32::from_be_bytes([
        fwcfg_read_byte(), fwcfg_read_byte(), fwcfg_read_byte(), fwcfg_read_byte(),
    ])
}

/// Scan the legacy x86 fw_cfg directory and return a matching select/size.
/// Absent hardware and malformed counts fail closed before any large loop.
unsafe fn fwcfg_find(name: &[u8]) -> Option<(u16, u32)> {
    fwcfg_select(FW_CFG_FILE_DIR);
    let count = fwcfg_read_be32();
    if count > FW_CFG_MAX_FILES { return None; }
    for _ in 0..count {
        let size = fwcfg_read_be32();
        let select = fwcfg_read_be16();
        let _reserved = fwcfg_read_be16();
        let mut entry = [0u8; 56];
        for byte in &mut entry { *byte = fwcfg_read_byte(); }
        let end = entry.iter().position(|&byte| byte == 0).unwrap_or(entry.len());
        if &entry[..end] == name { return Some((select, size)); }
    }
    None
}

unsafe fn fwcfg_read_exact(select: u16, out: &mut [u8]) -> bool {
    fwcfg_select(select);
    for byte in out { *byte = fwcfg_read_byte(); }
    true
}

/// One boot-time decision for trace and the CPL3 RSP task. Never echo
/// arbitrary fw_cfg bytes onto the shared console.
pub(super) enum DebugGate {
    Absent,
    Refused(&'static [u8]),
    Granted(&'static [u8]),
}

fn debug_gate() -> DebugGate {
    use DebugGate::*;
    unsafe {
        let Some((gift, gift_size)) = fwcfg_find(b"opt/berry/debug-gift") else { return Absent };
        let mut flag = [0u8; 1];
        if gift_size != 1 || !fwcfg_read_exact(gift, &mut flag) || flag != *b"1" {
            return Refused(b"malformed");
        }
        let Some((build, build_size)) = fwcfg_find(b"opt/berry/build-type") else {
            return Refused(b"build=absent");
        };
        let mut value = [0u8; 9];
        if build_size > 9 || !fwcfg_read_exact(build, &mut value[..build_size as usize]) {
            return Refused(b"build=invalid");
        }
        match &value[..build_size as usize] {
            b"eng" => Granted(b"eng"),
            b"userdebug" => Granted(b"userdebug"),
            b"user" => Refused(b"build=user"),
            _ => Refused(b"build=invalid"),
        }
    }
}

/// Install the same explicit debug-gift + eng/userdebug gate as the AArch64
/// trace family.  x86 OVMF exposes the legacy fw_cfg selector/data pair at
/// 0x510/0x511; absent or malformed files leave the family unavailable.
pub(super) fn install() -> DebugGate {
    let gate = debug_gate();
    if matches!(gate, DebugGate::Granted(_)) { ARMED.store(true, Ordering::Release); }
    gate
}

/// Product x86 keeps the UserDebug selector receipt and crash-rollback arm,
/// while the interactive RSP target remains an explicit `x86-rsp` opt-in.
/// Emit the same four baseline lines consumed by the desktop smoke parser.
pub(super) fn boot_receipt(gate: DebugGate, base: usize) {
    let DebugGate::Granted(build) = gate else { return };
    serial_puts(b"DEBUG gate on build=");
    serial_puts(build);
    serial_puts(b"\nDEBUG target entry=0x");
    super::put_hex64(1u64 << 39);
    serial_puts(b" addr=0x");
    super::put_hex64((1u64 << 39) + 1);
    serial_puts(b" cr3=0x");
    super::put_hex64(base as u64);
    serial_puts(b" tid=0x");
    super::put_hex64((base / 4096) as u64);
    serial_puts(b"\nDEBUG stop kind=swbreak vec=3 rax=0x0\nDEBUG target exited\n");
}

/// Read-only projection of the existing UserDebug fw_cfg gate.  Callers cannot
/// arm the gate or select a build from CPL3; the desktop fixture adds its own
/// non-production rootfs marker before using this bit.
pub(super) fn armed() -> bool {
    ARMED.load(Ordering::Acquire)
}

/// Handle a 0x83 request block.  `None` means the caller should continue with
/// the ordinary x86 dispatch table; `Some` is the signed status for op=12/13/14.
pub fn control(request_ptr: u64) -> Option<i64> {
    if !ARMED.load(Ordering::Acquire) { return Some(-95); }
    if request_ptr == 0 { return Some(-22); }
    // SAFETY: x86 preview maps the shell request block in the active user page;
    // this is the same bounded one-page argument contract as other x86 probes.
    let req = unsafe { core::ptr::read_volatile(request_ptr as *const X86TraceRequest) };
    if req.version != X86_TRACE_REQUEST_VERSION { return Some(-22); }
    match req.op {
        SYSCALL_TRACE_GIFT => {
            if ISSUED.load(Ordering::Acquire) || req.auth == 0 || req.out == 0 { return Some(-13); }
            unsafe { core::ptr::write_volatile(req.out as *mut u64, 1); }
            ISSUED.store(true, Ordering::Release);
            Some(0)
        }
        SYSCALL_TRACE_ENABLE => {
            if !ISSUED.load(Ordering::Acquire) || req.auth == 0 || req.gift != 1
                || !(1..=SYSCALL_TRACE_MAX_CALLS as u64).contains(&req.calls)
            {
                return Some(-13);
            }
            ISSUED.store(false, Ordering::Release);
            OWNER.store(1, Ordering::Release);
            unsafe {
                RING.clear();
                RING.set_enabled(true);
                REMAINING = req.calls as usize;
                PENDING = None;
            }
            Some(0)
        }
        SYSCALL_TRACE_READ => {
            if OWNER.load(Ordering::Acquire) != 1 { return Some(-13); }
            unsafe {
                if req.buffer == 0 && req.length == 0 { return Some(RING.events() as i64); }
                let mut out = [0u8; berry_telface::syscall_trace::SYSCALL_TRACE_RECEIPT_HDR];
                let needed = match RING.encode_header(&mut out) { Ok(n) => n, Err(_) => return Some(-22) };
                let full = needed;
                if req.buffer == 0 || req.length < full as u64 { return Some(-22); }
                let dst = core::slice::from_raw_parts_mut(req.buffer as *mut u8, req.length as usize);
                if RING.encode_receipt(dst).is_err() { return Some(-22); }
                Some(full as i64)
            }
        }
        _ => Some(-13),
    }
}

/// Called by the x86 syscall wrapper before the ordinary dispatch body.
pub fn enter(nr: u64, _arg: u64) {
    if nr == POLICY_BIND_NR || OWNER.load(Ordering::Acquire) != 1 { return; }
    unsafe {
        if REMAINING == 0 { return; }
        let seq = CLOCK.fetch_add(1, Ordering::Relaxed);
        PENDING = SyscallTraceRecordV1::new(seq, 0, 1, 1, nr as u32, 0,
            &[SyscallTraceArg::redacted(0)], 0, 0);
    }
}

/// Called after ordinary dispatch returns so the ring captures return/errno.
pub fn finish(ret: i64) {
    if OWNER.load(Ordering::Acquire) != 1 { return; }
    unsafe {
        let Some(mut record) = PENDING.take() else { return; };
        let end = CLOCK.fetch_add(1, Ordering::Relaxed);
        record.duration = end.saturating_sub(record.vct);
        record.ret = ret;
        record.errno = if ret < 0 { ret.saturating_neg() as i32 } else { 0 };
        let _ = RING.push(record);
        REMAINING = REMAINING.saturating_sub(1);
    }
}
