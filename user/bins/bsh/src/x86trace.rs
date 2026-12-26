//! x86 bsh builtin sink: `berryctl trace --save /data/systrace.bin`.
//!
//! The builtin is only the caller-side adapter.  The x86 kernel owns the same
//! 5.2 ring and op=12/13/14 request-block implementation; this module converts
//! its frozen receipt bytes into the FAT16 sink file without a second wrapper.

use std::io::Write;
use berry_libc::io::self_proc_h;
use berry_telface::syscall_trace::{decode_receipt, SYSCALL_TRACE_CAPACITY, SYSCALL_TRACE_RECEIPT_HDR, SYSCALL_TRACE_RECORD_SIZE};

const SAVE_NAME: &str = "SYSTRACE.BIN";
const PROBE_CALLS: usize = 32;

fn trace_auth() -> u32 {
    // The x86 preview has no env-gift process handle yet; its fixed request
    // block authority token is 1.  Keep a real nonzero auth field so the
    // kernel-side request gate rejects malformed zero-auth callers.
    let auth = self_proc_h();
    if auth == 0 { 1 } else { auth }
}

pub fn save(rest: &str, out: &mut std::io::Stdout) -> (Vec<u8>, i32) {
    let args: Vec<&str> = rest.split_whitespace().collect();
    if args.len() != 3 || args[0] != "trace" || args[1] != "--save" {
        writeln!(out, "usage: berryctl trace --save /data/systrace.bin").ok();
        return (Vec::new(), 2);
    }
    save_path(args[2], out)
}

pub fn save_path(path: &str, out: &mut std::io::Stdout) -> (Vec<u8>, i32) {
    if path != "/data/systrace.bin" && path != "SYSTRACE.BIN" && path != "/SYSTRACE.BIN" {
        writeln!(out, "usage: berryctl trace --save /data/systrace.bin").ok();
        return (Vec::new(), 2);
    }
    let auth = trace_auth();
    let mut gift = 0u32;
    if berry_sys::berry_syscall_trace_gift(auth, &mut gift) != 0 {
        writeln!(out, "berryctl: trace gift refused").ok();
        return (Vec::new(), 1);
    }
    if berry_sys::berry_syscall_trace_enable(auth, gift, PROBE_CALLS) != 0 {
        writeln!(out, "berryctl: trace enable refused").ok();
        return (Vec::new(), 1);
    }
    // Deterministic probes exercise the real x86 dispatch path while keeping
    // the sink command itself out of the trace control family.
    for _ in 0..8 {
        let mut now = 0u64;
        let _ = berry_sys::berry_clock_read(berry_sys::CLOCK_MONOTONIC, &mut now);
        let mut sectors = 0u64;
        let _ = berry_sys::x86_blk_info(&mut sectors);
    }
    let count = berry_sys::berry_syscall_trace_read(auth, std::ptr::null_mut(), 0);
    if count < 0 {
        writeln!(out, "berryctl: trace count failed ({count})").ok();
        return (Vec::new(), 1);
    }
    let count = count as usize;
    let receipt_len = SYSCALL_TRACE_RECEIPT_HDR + count.min(SYSCALL_TRACE_CAPACITY) * SYSCALL_TRACE_RECORD_SIZE;
    let mut receipt = vec![0u8; receipt_len];
    let n = berry_sys::berry_syscall_trace_read(auth, receipt.as_mut_ptr(), receipt.len());
    if n < 0 {
        writeln!(out, "berryctl: trace dump failed ({n})").ok();
        return (Vec::new(), 1);
    }
    let decoded = match decode_receipt(&receipt[..n as usize]) {
        Ok(frame) => frame,
        Err(error) => {
            writeln!(out, "berryctl: trace receipt malformed ({error:?})").ok();
            return (Vec::new(), 1);
        }
    };
    let sink_len = n as usize;
    if let Err(error) = bsh::x86fat16::write(SAVE_NAME, &receipt[..sink_len]) {
        writeln!(out, "berryctl: trace save failed: {}", error.text()).ok();
        return (Vec::new(), 1);
    }
    writeln!(out, "berryctl trace --save {} ok dropped={} count={}", path,
        decoded.header.dropped, decoded.len()).ok();
    (Vec::new(), 0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn save_name_is_a_single_fat_83_entry() {
        assert_eq!(super::SAVE_NAME, "SYSTRACE.BIN");
        assert!(bsh::x86fat16::name11(super::SAVE_NAME).is_some());
    }
}
