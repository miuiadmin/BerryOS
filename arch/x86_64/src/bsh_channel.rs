//! Bootstrap, synchronous output and optional serial input for the pinned bsh.
//! No blanket process or device authority. Only one owner; never reissued.
use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

pub const ARGS: &[u8] = b"bsh\0--no-selftest\0";
const BOOT: u64 = 1;
const OUT: u64 = 2;
const BAD_HANDLE: i32 = -9;
const AGAIN: i32 = -11;
const DENIED: i32 = -13;
const FAULT: i32 = -14;
const INVALID: i32 = -22;
const PENDING: u8 = 1;
const DELIVERED: u8 = 2;
const EMPTY: u8 = 3;
const EOF: u8 = 4;
const DEAD: u8 = 5;
const REJECTED_NULL: u8 = 6;

// Keep the grant mode in the same atomic as the bootstrap/output phase.
#[cfg(any(test, feature = "bsh-input"))]
const INPUT: u8 = 0x80;
#[cfg(not(any(test, feature = "bsh-input")))]
const INPUT: u8 = 0;
/// `bsh-env`: a child spawned with a preloaded environment carries an ENV
/// flag; the second receive on the bootstrap handle delivers it.
#[cfg(any(test, feature = "bsh-env"))]
const ENV: u8 = 0x40;
#[cfg(not(any(test, feature = "bsh-env")))]
const ENV: u8 = 0;
/// Flag bits kept in the state atomic but excluded from state comparisons.
const FLAGS: u8 = INPUT | ENV;
/// `DELIVERED | ENV`: the bootstrap went out, the environment is still due.
#[cfg(any(test, feature = "bsh-env"))]
pub const DELIVERED_WITH_ENV: u8 = DELIVERED | ENV;
#[cfg(any(test, feature = "bsh-input"))]
const IN: u64 = 3;
/// Handles of a pipe-enabled child's bootstrap: [OUT, IN] when stdin was
/// preloaded (libc reads fd 0 from IN), [OUT] otherwise.
#[cfg(any(test, feature = "bsh-pipe"))]
pub const CHILD_OUT: u32 = 2;
#[cfg(any(test, feature = "bsh-pipe"))]
pub const CHILD_IN: u32 = 3;

fn outputs<const N: usize>(
    base: usize,
    len: usize,
    fields: [(usize, usize, usize); N], // address, size, alignment
) -> Result<[usize; N], i32> {
    let mut starts = [0; N];
    for (i, (addr, size, align)) in fields.into_iter().enumerate() {
        let start = addr.checked_sub(base).ok_or(FAULT)?;
        let end = start.checked_add(size).ok_or(FAULT)?;
        if end > len || !addr.is_multiple_of(align) || addr.checked_add(size).is_none() {
            return Err(FAULT);
        }
        if (0..i).any(|j| start < starts[j] + fields[j].1 && starts[j] < end) {
            return Err(INVALID);
        }
        starts[i] = start;
    }
    Ok(starts)
}

fn capacity(stack: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(stack[i..i + 8].try_into().unwrap())
}

pub struct Session(AtomicU8);

impl Session {
    pub const fn new() -> Self {
        Self(AtomicU8::new(0))
    }

    #[cfg(any(test, all(feature = "bsh-output", not(feature = "bsh-input"))))]
    pub fn grant(&self) -> bool {
        self.0
            .compare_exchange(0, PENDING, Relaxed, Relaxed)
            .is_ok()
    }

    #[cfg(any(test, feature = "bsh-input"))]
    pub fn grant_input(&self) -> bool {
        self.0
            .compare_exchange(0, PENDING | INPUT, Relaxed, Relaxed)
            .is_ok()
    }

    #[cfg(any(test, feature = "bsh-input"))]
    fn check_input(&self, h: u64) -> Result<(), i32> {
        let raw = self.0.load(Relaxed);
        let state = raw & !FLAGS;
        if h == BOOT && state == PENDING {
            return Err(DENIED);
        }
        if !matches!(state, DELIVERED | EMPTY | EOF) {
            return Err(BAD_HANDLE);
        }
        match h {
            IN if raw & INPUT != 0 => Ok(()),
            OUT | BOOT => Err(DENIED),
            _ => Err(BAD_HANDLE),
        }
    }

    #[cfg(any(test, feature = "bsh-input"))]
    pub fn input(
        &self,
        h: u64,
        args: [usize; 4],
        base: usize,
        stack: &mut [u8],
        read: impl FnOnce() -> Option<u8>,
    ) -> i32 {
        if let Err(e) = self.check_input(h) {
            return e;
        }
        // libc requests one byte-only message with a null handle array.
        let [bytes, nb, handles, nh] = args;
        let fields = [(bytes, 1, 1), (nb, 8, 8), (nh, 8, 8)];
        let [bytes, nb, nh] = match outputs(base, stack.len(), fields) {
            Ok(offsets) => offsets,
            Err(e) => return e,
        };
        if handles != 0 || capacity(stack, nh) != 0 || capacity(stack, nb) == 0 {
            return INVALID;
        }
        let Some(byte) = read() else {
            return AGAIN;
        };
        stack[bytes] = byte;
        stack[nb..nb + 8].copy_from_slice(&1u64.to_le_bytes());
        stack[nh..nh + 8].fill(0);
        0
    }

    #[cfg(any(test, feature = "bsh-input"))]
    pub fn wait(
        &self,
        h: u64,
        args: [usize; 4],
        base: usize,
        stack: &mut [u8],
        wait: impl FnOnce() -> bool,
    ) -> i32 {
        if let Err(e) = self.check_input(h) {
            return e;
        }
        let [signals, deadline, observed, _] = args;
        if signals != 1 || deadline != usize::MAX {
            return INVALID;
        }
        let [obs] = match outputs(base, stack.len(), [(observed, 8, 8)]) {
            Ok(offsets) => offsets,
            Err(e) => return e,
        };
        if !wait() {
            return AGAIN;
        }
        stack[obs..obs + 8].copy_from_slice(&1u64.to_le_bytes());
        0
    }

    /// Raw state word (state | flags).
    pub fn raw(&self) -> u8 {
        self.0.load(Relaxed)
    }

    /// Kernel-arranged bootstrap for the second window: output-only, no input.
    pub fn grant_once(&self) {
        self.0.store(PENDING, Relaxed);
    }

    /// Bootstrap followed by a second message (the preloaded environment).
    #[cfg(any(test, feature = "bsh-env"))]
    pub fn grant_once_env(&self) {
        self.0.store(PENDING | ENV, Relaxed);
    }

    /// Bootstrap receive with a caller-supplied argv payload (the child ELF
    /// gets its own name instead of the parent's fixed arguments).
    #[cfg_attr(feature = "bsh-pipe", allow(dead_code))] // the pipe build uses receive_named_with
    pub fn receive_named(
        &self,
        h: u64,
        args: [usize; 4],
        payload: &[u8],
        base: usize,
        stack: &mut [u8],
    ) -> i32 {
        self.receive_named_with(h, args, payload, &[OUT as u32], base, stack)
    }

    /// Same bootstrap receive with an explicit processargs handle set. The
    /// shell still supplies at most [OUT, IN]; init can supply all eight.
    pub fn receive_named_with(
        &self,
        h: u64,
        args: [usize; 4],
        payload: &[u8],
        handles: &[u32],
        base: usize,
        stack: &mut [u8],
    ) -> i32 {
        if handles.is_empty() || handles.len() > 8 {
            return INVALID;
        }
        let raw = self.0.load(Relaxed);
        let state = raw & !FLAGS;
        if h != BOOT || state != PENDING {
            return if state == 0 || state == DEAD { BAD_HANDLE } else { AGAIN };
        }
        let status = Self::copy_message(args, payload, handles, base, stack);
        if status == 0 {
            self.0.store(DELIVERED | (raw & FLAGS), Relaxed);
        }
        status
    }

    // The same checked receive layout for the init process's one-shot handoff.
    pub(crate) fn copy_message(
        args: [usize; 4], payload: &[u8], handles: &[u32], base: usize, stack: &mut [u8],
    ) -> i32 {
        if payload.len() > 256 || handles.len() > 8 { return INVALID; }
        // An empty handle array may be null (notably libc read on stdin).
        let fields = [
            (args[0], payload.len(), 1),
            (args[1], 8, 8),
            (if handles.is_empty() { base } else { args[2] }, handles.len() * 4, 4),
            (args[3], 8, 8),
        ];
        let [bytes, nb, handles_at, nh] = match outputs(base, stack.len(), fields) {
            Ok(offsets) => offsets,
            Err(e) => return e,
        };
        if capacity(stack, nb) < payload.len() as u64 || capacity(stack, nh) < handles.len() as u64 {
            return INVALID;
        }
        stack[bytes..bytes + payload.len()].copy_from_slice(payload);
        stack[nb..nb + 8].copy_from_slice(&(payload.len() as u64).to_le_bytes());
        for (i, handle) in handles.iter().enumerate() {
            stack[handles_at + i * 4..handles_at + i * 4 + 4].copy_from_slice(&handle.to_le_bytes());
        }
        stack[nh..nh + 8].copy_from_slice(&(handles.len() as u64).to_le_bytes());
        0
    }

    /// Copy a received message into any validated page of the current user
    /// window. Bootstrap handoff still uses [`copy_message`] with the fixed
    /// stack slice, but ordinary channel receives may target a static `.bss`
    /// buffer (or another user page) far below that stack. The old caller
    /// passed `spec.stack` as the base for every receive, so an in-window
    /// address such as `0x3006350` was rejected before the copy callback could
    /// run. Validate every destination page against the active child page
    /// table first, then use the same overlap/capacity/atomic copy contract.
    pub(crate) fn copy_message_window(
        args: [usize; 4],
        payload: &[u8],
        handles: &[u32],
        base: usize,
        end: usize,
        leaf: impl Fn(usize) -> u64 + Copy,
        window: &mut [u8],
    ) -> i32 {
        if end < base || window.len() != end - base {
            return FAULT;
        }
        if payload.len() > 256 || handles.len() > 8 {
            return INVALID;
        }
        let fields = [
            (args[0], payload.len()),
            (args[1], 8),
            (if handles.is_empty() { base } else { args[2] }, handles.len() * 4),
            (args[3], 8),
        ];
        // The copy below is intentionally unchanged from `copy_message`; this
        // pass only adds the page-table permission check that a full-window
        // slice cannot express on its own. Zero-length handle output is a
        // null-compatible field and needs no page check.
        for (ptr, len) in fields {
            if len != 0 && !writable(ptr, len, base, end, leaf) {
                return FAULT;
            }
        }
        Self::copy_message(args, payload, handles, base, window)
    }

    /// Bootstrap second receive (`bsh-env`): the preloaded environment as one
    /// NUL-separated `K=V` message with no handles, exactly once after the
    /// bootstrap; anything else is AGAIN (libc then keeps an empty environ).
    #[cfg(any(test, feature = "bsh-env"))]
    pub fn receive_env(&self, h: u64, args: [usize; 4], payload: &[u8], base: usize, stack: &mut [u8]) -> i32 {
        if h != BOOT || self.raw() != DELIVERED | ENV || payload.is_empty() || payload.len() > 192 {
            return AGAIN;
        }
        let fields = [
            (args[0], payload.len(), 1),
            (args[1], 8, 8),
            (args[2], 4, 4),
            (args[3], 8, 8),
        ];
        let [bytes, nb, _handles, nh] = match outputs(base, stack.len(), fields) {
            Ok(offsets) => offsets,
            Err(e) => return e,
        };
        if capacity(stack, nb) < payload.len() as u64 {
            return INVALID;
        }
        stack[bytes..bytes + payload.len()].copy_from_slice(payload);
        stack[nb..nb + 8].copy_from_slice(&(payload.len() as u64).to_le_bytes());
        stack[nh..nh + 8].fill(0);
        self.0.store(DELIVERED, Relaxed);
        0
    }

    /// Preloaded stdin for a pipe-enabled child: one chunk (≤ the caller's
    /// buffer) from `data[pos..]`, or the zero-length EOF once drained. libc
    /// requests a data message with a null handle array; never AGAIN — every
    /// byte is already in kernel memory.
    #[cfg(any(test, feature = "bsh-pipe"))]
    pub fn receive_chunk(
        &self,
        h: u64,
        args: [usize; 4],
        data: &[u8],
        pos: usize,
        base: usize,
        stack: &mut [u8],
    ) -> Result<usize, i32> {
        if h != IN {
            return Err(BAD_HANDLE);
        }
        let [bytes, nb, handles, nh] = args;
        let fields = [(bytes, 1, 1), (nb, 8, 8), (nh, 8, 8)];
        let [bytes, nb, nh] = outputs(base, stack.len(), fields)?;
        if handles != 0 || capacity(stack, nh) != 0 {
            return Err(INVALID);
        }
        let n = data.len().saturating_sub(pos).min(capacity(stack, nb) as usize);
        stack[bytes..bytes + n].copy_from_slice(&data[pos..pos + n]);
        stack[nb..nb + 8].copy_from_slice(&(n as u64).to_le_bytes());
        stack[nh..nh + 8].fill(0);
        Ok(n)
    }

    /// Optional second processargs message for the input-owning parent only.
    /// Never consult the child ENV_LOAD buffer or grant an extra handle.
    #[cfg(any(test, all(feature = "bsh-verify-child", feature = "bsh-trace", feature = "bsh-env")))]
    pub fn parent_env(&self, h: u64, args: [usize; 4], payload: &[u8], base: usize, stack: &mut [u8]) -> Option<i32> {
        if h != BOOT || self.raw() != DELIVERED | INPUT {
            return None;
        }
        let rc = Self::copy_message(args, payload, &[], base, stack);
        if rc == 0 {
            self.0.store(EMPTY | INPUT, Relaxed);
        }
        Some(rc)
    }

    /// Only fixed bsh bootstrap destinations on its own user stack are accepted.
    /// Validate every range and both capacities before touching any output.
    pub fn receive(&self, h: u64, args: [usize; 4], base: usize, stack: &mut [u8]) -> i32 {
        let raw = self.0.load(Relaxed);
        let mode = raw & INPUT;
        let state = raw & !FLAGS;
        if h == OUT && matches!(state, DELIVERED | EMPTY | EOF) {
            return DENIED;
        }
        if h != BOOT || matches!(state, 0 | DEAD | REJECTED_NULL) {
            return BAD_HANDLE;
        }
        if state != PENDING {
            if state == DELIVERED {
                self.0.store(EMPTY | mode, Relaxed);
            }
            return AGAIN;
        }
        let count = if mode != 0 { 2 } else { 1 };
        let fields = [
            (args[0], ARGS.len(), 1),
            (args[1], 8, 8),
            (args[2], 4 * count, 4),
            (args[3], 8, 8),
        ];
        let [bytes, nb, handles, nh] = match outputs(base, stack.len(), fields) {
            Ok(offsets) => offsets,
            Err(e) => return e,
        };
        if capacity(stack, nb) < ARGS.len() as u64 || capacity(stack, nh) < count as u64 {
            return INVALID;
        }
        stack[bytes..bytes + ARGS.len()].copy_from_slice(ARGS);
        stack[nb..nb + 8].copy_from_slice(&(ARGS.len() as u64).to_le_bytes());
        stack[handles..handles + 4].copy_from_slice(&(OUT as u32).to_le_bytes());
        #[cfg(any(test, feature = "bsh-input"))]
        if mode != 0 {
            stack[handles + 4..handles + 8].copy_from_slice(&(IN as u32).to_le_bytes());
        }
        stack[nh..nh + 8].copy_from_slice(&(count as u64).to_le_bytes());
        self.0.store(DELIVERED | mode, Relaxed);
        0
    }

    pub fn send(
        &self,
        h: u64,
        args: [usize; 4],
        deliver: impl FnOnce(usize, usize) -> Result<(), i32>,
    ) -> i32 {
        let raw = self.0.load(Relaxed);
        let mode = raw & INPUT;
        let state = raw & !FLAGS;
        if h == 0 && state == 0 && args[1] != 0 && args[3] == 0 {
            // The ungranted run must reach a genuine failed stderr send.
            self.0.store(REJECTED_NULL, Relaxed);
            return BAD_HANDLE;
        }
        if h == BOOT && !matches!(state, 0 | DEAD | REJECTED_NULL) {
            return DENIED;
        }
        #[cfg(any(test, feature = "bsh-input"))]
        if h == IN && mode != 0 && matches!(state, DELIVERED | EMPTY | EOF) {
            return DENIED;
        }
        if h != OUT || !matches!(state, DELIVERED | EMPTY | EOF) {
            return BAD_HANDLE;
        }
        if state == EOF {
            return -37;
        }
        let [ptr, n, _, nh] = args;
        if n > 256 || nh != 0 {
            return INVALID;
        }
        if n == 0 {
            self.0.store(EOF | mode, Relaxed);
            return 0;
        }
        if ptr.checked_add(n).is_none() {
            return FAULT;
        }
        deliver(ptr, n).err().unwrap_or(0)
    }

    pub fn finish(&self, granted: bool) -> bool {
        let old = self.0.swap(DEAD, Relaxed);
        if granted {
            old & !FLAGS == EOF
        } else {
            old == REJECTED_NULL
        }
    }
}

/// Range check for a kernel-written destination: every page must be present,
/// user and writable, and map the window's own virtual address (≤ 256 B: the
/// channel's own transfers). [`writable_sector`] lifts the size to one disk
/// sector for the block device.
pub fn writable(
    ptr: usize,
    len: usize,
    base: usize,
    end: usize,
    leaf: impl Fn(usize) -> u64,
) -> bool {
    access(ptr, len, 256, true, base, end, leaf)
}

/// [`writable`] for one 512-byte disk sector (BLK_RW read destination).
pub fn writable_sector(
    ptr: usize,
    len: usize,
    base: usize,
    end: usize,
    leaf: impl Fn(usize) -> u64,
) -> bool {
    access(ptr, len, 512, true, base, end, leaf)
}

/// Check the entire half-open range, including the second page of a split send.
pub fn readable(
    ptr: usize,
    len: usize,
    base: usize,
    end: usize,
    leaf: impl Fn(usize) -> u64,
) -> bool {
    access(ptr, len, 256, false, base, end, leaf)
}

/// [`readable`] for one 512-byte disk sector (BLK_RW write source).
pub fn readable_sector(
    ptr: usize,
    len: usize,
    base: usize,
    end: usize,
    leaf: impl Fn(usize) -> u64,
) -> bool {
    access(ptr, len, 512, false, base, end, leaf)
}

/// The private x86 IPC request layout keeps `buf` for the requested signal
/// mask and `out` for `OBJECT_WAIT_ONE`'s observed pointer.  Keep that mapping
/// as a tiny pure contract so the host fixture can pin it independently of the
/// no-std supervisor harness.
#[inline]
pub(crate) const fn wait_observed_ptr(_signals: u64, observed: u64) -> u64 {
    observed
}

fn access(
    ptr: usize,
    len: usize,
    cap: usize,
    want_write: bool,
    base: usize,
    end: usize,
    leaf: impl Fn(usize) -> u64,
) -> bool {
    if len == 0 || len > cap || ptr < base {
        return false;
    }
    let Some(top) = ptr.checked_add(len) else {
        return false;
    };
    if top > end {
        return false;
    }
    let need = if want_write { 7 } else { 5 };
    ((ptr & !4095)..top).step_by(4096).all(|va| {
        let bits = leaf((va - base) / 4096);
        bits & need == need && bits & 0x000f_ffff_ffff_f000 == va as u64
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const BASE: usize = 0x1000;
    const ARGS_IN: [usize; 4] = [BASE + 32, BASE, BASE + 16, BASE + 8];
    fn memory() -> [u8; 64] {
        let mut b = [0xa5; 64];
        b[..8].copy_from_slice(&256u64.to_le_bytes());
        b[8..16].copy_from_slice(&8u64.to_le_bytes());
        b
    }
    #[test]
    fn absent_and_dead_never_touch_payload() {
        let s = Session::new();
        let mut m = memory();
        assert_eq!(s.receive(BOOT, ARGS_IN, BASE, &mut m), BAD_HANDLE);
        assert_eq!(s.send(OUT, [0, 1, 0, 0], |_, _| panic!()), BAD_HANDLE);
        assert_eq!(s.send(0, [1, 1, 0, 0], |_, _| panic!()), BAD_HANDLE);
        assert_eq!(s.receive(BOOT, ARGS_IN, BASE, &mut m), BAD_HANDLE);
        assert!(s.finish(false));
        assert!(!s.grant());
        assert_eq!(m, memory());
    }
    #[test]
    fn bad_receive_is_atomic_and_retryable() {
        let s = Session::new();
        assert!(s.grant());
        assert!(!s.grant());
        for i in 0..4 {
            for bad in [0, BASE - 1, BASE + 63, usize::MAX] {
                let mut a = ARGS_IN;
                a[i] = bad;
                let mut m = memory();
                assert_eq!(s.receive(BOOT, a, BASE, &mut m), FAULT);
                assert_eq!(m, memory());
            }
        }
        for i in [0, 8] {
            let mut m = memory();
            m[i..i + 8].fill(0);
            let before = m;
            assert_eq!(s.receive(BOOT, ARGS_IN, BASE, &mut m), INVALID);
            assert_eq!(before, m);
        }
        let mut m = memory();
        let mut a = ARGS_IN;
        a[0] = a[1];
        assert_eq!(s.receive(BOOT, a, BASE, &mut m), INVALID);
        assert_eq!(m, memory());
        assert_eq!(s.receive(BOOT | 1 << 32, ARGS_IN, BASE, &mut m), BAD_HANDLE);
        assert_eq!(s.send(OUT, [0, 1, 0, 0], |_, _| panic!()), BAD_HANDLE);
        assert_eq!(s.receive(BOOT, ARGS_IN, BASE, &mut m), 0);
        assert_eq!(&m[32..32 + ARGS.len()], ARGS);
        assert_eq!(&m[16..20], &2u32.to_le_bytes());
        assert_eq!(&m[8..16], &1u64.to_le_bytes());
        assert_eq!(&m[..8], &(ARGS.len() as u64).to_le_bytes());
        let copy = m;
        assert_eq!(s.receive(BOOT, ARGS_IN, BASE, &mut m), AGAIN);
        assert_eq!(m, copy);
        assert_eq!(s.receive(OUT, ARGS_IN, BASE, &mut m), DENIED);
        assert_eq!(s.send(BOOT, [0; 4], |_, _| panic!()), DENIED);
        assert_eq!(s.send(OUT, [0, 257, 0, 0], |_, _| panic!()), INVALID);
        assert_eq!(s.send(OUT, [0, 0, 0, 1], |_, _| panic!()), INVALID);
        assert_eq!(s.send(OUT, [usize::MAX, 1, 0, 0], |_, _| panic!()), FAULT);
        assert_eq!(s.send(OUT, [1, 1, 0, 0], |_, _| Err(-5)), -5);
        assert_eq!(s.send(OUT, [0, 1, 0, 0], |_, _| Err(FAULT)), FAULT);
        assert_eq!(
            s.send(OUT, [1, 256, 0, 0], |a, b| {
                assert_eq!((a, b), (1, 256));
                Ok(())
            }),
            0
        );
        assert_eq!(s.send(OUT, [0; 4], |_, _| panic!()), 0);
        assert_eq!(s.send(OUT, [0; 4], |_, _| panic!()), -37);
        assert!(s.finish(true));
        assert_eq!(s.send(OUT, [0; 4], |_, _| panic!()), BAD_HANDLE);
    }
    const READ: [usize; 4] = [BASE + 32, BASE, 0, BASE + 8];
    const WAIT: [usize; 4] = [1, usize::MAX, BASE + 56, 42];

    fn input_memory() -> [u8; 64] {
        let mut m = memory();
        m[8..16].fill(0);
        m
    }

    fn denied_input(s: &Session, h: u64, code: i32) {
        let mut m = input_memory();
        assert_eq!(s.input(h, READ, BASE, &mut m, || panic!()), code);
        assert_eq!(s.wait(h, WAIT, BASE, &mut m, || panic!()), code);
        assert_eq!(m, input_memory());
    }

    #[test]
    fn dual_grant_is_atomic_directional_and_revocable() {
        let output = Session::new();
        assert!(output.grant());
        assert!(!output.grant_input());
        assert_eq!(output.receive(BOOT, ARGS_IN, BASE, &mut memory()), 0);
        denied_input(&output, IN, BAD_HANDLE);

        let s = Session::new();
        denied_input(&s, IN, BAD_HANDLE);
        assert!(s.grant_input());
        assert!(!s.grant());
        let mut m = memory();
        m[8] = 1;
        let before = m;
        assert_eq!(s.receive(BOOT, ARGS_IN, BASE, &mut m), INVALID);
        assert_eq!(m, before);
        m[8] = 2;
        for (ptr, err) in [(BASE + 60, FAULT), (BASE + 28, INVALID)] {
            let before = m;
            let mut args = ARGS_IN;
            args[2] = ptr;
            assert_eq!(s.receive(BOOT, args, BASE, &mut m), err);
            assert_eq!(m, before);
        }
        denied_input(&s, IN, BAD_HANDLE);
        assert_eq!(s.receive(BOOT, ARGS_IN, BASE, &mut m), 0);
        assert_eq!(&m[16..24], &[2, 0, 0, 0, 3, 0, 0, 0]);
        assert_eq!(capacity(&m, 8), 2);
        denied_input(&s, OUT, DENIED);
        denied_input(&s, BOOT, DENIED);
        denied_input(&s, IN | 1 << 32, BAD_HANDLE);
        assert_eq!(s.send(IN, [0; 4], |_, _| panic!()), DENIED);
        assert_eq!(s.receive(BOOT, ARGS_IN, BASE, &mut m), AGAIN);
        assert_eq!(s.send(OUT, [0; 4], |_, _| panic!()), 0);
        assert!(s.finish(true));
        denied_input(&s, IN, BAD_HANDLE);
        assert!(!s.grant_input());
    }

    #[test]
    fn parent_env_only_follows_input_bootstrap_once_without_handles() {
        let s = Session::new();
        let mut m = memory();
        let env = b"BERRY_X86_LAYER_TX=1\0";
        assert!(s.grant_input());
        assert_eq!(s.parent_env(BOOT, ARGS_IN, env, BASE, &mut m), None);
        assert_eq!(s.receive(BOOT, ARGS_IN, BASE, &mut m), 0);
        assert_eq!(s.parent_env(IN, ARGS_IN, env, BASE, &mut m), None);
        let old = m;
        assert_eq!(s.parent_env(BOOT, ARGS_IN, env, BASE, &mut m), Some(INVALID));
        assert_eq!(m, old);
        m = memory();
        assert_eq!(s.parent_env(BOOT, ARGS_IN, env, BASE, &mut m), Some(0));
        assert_eq!(&m[32..32 + env.len()], env);
        assert_eq!(capacity(&m, 8), 0);
        assert_eq!(s.parent_env(BOOT, ARGS_IN, env, BASE, &mut m), None);
        assert_eq!(s.check_input(IN), Ok(()));
    }

    #[test]
    fn validate_before_device_access_and_retry_empty_read() {
        let s = Session::new();
        assert!(s.grant_input());
        assert_eq!(s.receive(BOOT, ARGS_IN, BASE, &mut memory()), 0);
        let mut m = input_memory();
        for (i, bad, err) in [
            (0, BASE + 64, FAULT),
            (1, BASE + 1, FAULT),
            (3, usize::MAX, FAULT),
            (0, BASE + 7, INVALID),
            (3, BASE, INVALID),
            (2, BASE, INVALID),
        ] {
            let mut args = READ;
            args[i] = bad;
            assert_eq!(s.input(IN, args, BASE, &mut m, || panic!()), err);
        }
        for i in [1, 8] {
            let mut bad = m;
            bad[i] ^= 1;
            let before = bad;
            assert_eq!(s.input(IN, READ, BASE, &mut bad, || panic!()), INVALID);
            assert_eq!(bad, before);
        }
        for (i, bad, err) in [
            (0, 3, INVALID),
            (1, usize::MAX - 1, INVALID),
            (2, BASE + 1, FAULT),
            (2, BASE + 64, FAULT),
        ] {
            let mut args = WAIT;
            args[i] = bad;
            assert_eq!(s.wait(IN, args, BASE, &mut m, || panic!()), err);
        }
        assert_eq!(s.input(IN, READ, BASE, &mut m, || None), AGAIN);
        assert_eq!(s.wait(IN, WAIT, BASE, &mut m, || false), AGAIN);
        assert_eq!(m, input_memory());
        assert_eq!(s.wait(IN, WAIT, BASE, &mut m, || true), 0);
        assert_eq!(capacity(&m, 56), 1);
        assert_eq!(s.input(IN, READ, BASE, &mut m, || Some(0xff)), 0);
        assert_eq!(&m[32..34], &[0xff, 0xa5]);
        assert_eq!(capacity(&m, 0), 1);
        assert_eq!(capacity(&m, 8), 0);
    }

    #[test]
    fn no_partial_copy_across_guard_or_non_user_leaf() {
        let ok = |i: usize| ((i + 1) * 4096) as u64 | 5;
        assert!(readable(8191, 2, BASE, 12288, ok));
        for bad in [0, 8193, 8196, 12293] {
            assert!(!readable(8191, 2, BASE, 12288, |i| if i == 1 {
                bad
            } else {
                ok(i)
            }));
        }
        for bad in [0, BASE - 1, 12287, usize::MAX] {
            assert!(!readable(bad, 2, BASE, 12288, ok));
        }
    }

    #[test]
    fn window_receive_accepts_static_buffer_below_child_stack() {
        const WINDOW: usize = 0x0300_0000;
        const END: usize = WINDOW + 0x7000;
        const MESSAGE: usize = WINDOW + 0x6350;
        const NBYTES: usize = WINDOW + 0x6400;
        const NHANDLES: usize = WINDOW + 0x6410;
        let mut memory = [0xa5u8; END - WINDOW];
        memory[NBYTES - WINDOW..NBYTES - WINDOW + 8].copy_from_slice(&256u64.to_le_bytes());
        memory[NHANDLES - WINDOW..NHANDLES - WINDOW + 8].copy_from_slice(&8u64.to_le_bytes());
        let payload = b"reply";
        let leaf = |i: usize| ((WINDOW + i * 4096) as u64) | 7;
        let rc = Session::copy_message_window(
            [MESSAGE, NBYTES, WINDOW + 0x6420, NHANDLES],
            payload,
            &[],
            WINDOW,
            END,
            leaf,
            &mut memory,
        );
        assert_eq!(rc, 0);
        assert_eq!(&memory[MESSAGE - WINDOW..MESSAGE - WINDOW + payload.len()], payload);
        assert_eq!(
            &memory[NBYTES - WINDOW..NBYTES - WINDOW + 8],
            &(payload.len() as u64).to_le_bytes()
        );
    }

    #[test]
    fn window_receive_rejects_unmapped_destination_before_copy() {
        const WINDOW: usize = 0x0300_0000;
        const END: usize = WINDOW + 0x7000;
        const MESSAGE: usize = WINDOW + 0x2350;
        const NBYTES: usize = WINDOW + 0x2400;
        let mut memory = [0xa5u8; END - WINDOW];
        memory[NBYTES - WINDOW..NBYTES - WINDOW + 8].copy_from_slice(&256u64.to_le_bytes());
        let before = memory;
        let payload = b"reply";
        let leaf = |i: usize| if i == (MESSAGE - WINDOW) / 4096 {
            0
        } else {
            ((WINDOW + i * 4096) as u64) | 7
        };
        let rc = Session::copy_message_window(
            [MESSAGE, NBYTES, 0, WINDOW + 0x2410],
            payload,
            &[],
            WINDOW,
            END,
            leaf,
            &mut memory,
        );
        assert_eq!(rc, FAULT);
        assert_eq!(memory, before);
    }

    #[test]
    fn window_receive_rejects_cross_window_end_without_partial_copy() {
        const WINDOW: usize = 0x0300_0000;
        const END: usize = WINDOW + 0x7000;
        const MESSAGE: usize = END - 2;
        const NBYTES: usize = WINDOW + 0x2400;
        let mut memory = [0xa5u8; END - WINDOW];
        memory[NBYTES - WINDOW..NBYTES - WINDOW + 8].copy_from_slice(&256u64.to_le_bytes());
        let before = memory;
        let payload = [0x5au8; 5];
        let leaf = |i: usize| ((WINDOW + i * 4096) as u64) | 7;
        assert_eq!(
            Session::copy_message_window(
                [MESSAGE, NBYTES, 0, WINDOW + 0x2410],
                &payload,
                &[],
                WINDOW,
                END,
                leaf,
                &mut memory,
            ),
            FAULT
        );
        assert_eq!(memory, before);
    }

    #[test]
    fn window_receive_rejects_middle_unmapped_page_without_partial_copy() {
        const WINDOW: usize = 0x0300_0000;
        const END: usize = WINDOW + 0x7000;
        const MESSAGE: usize = WINDOW + 0x1ff0;
        const NBYTES: usize = WINDOW + 0x2400;
        let mut memory = [0xa5u8; END - WINDOW];
        memory[NBYTES - WINDOW..NBYTES - WINDOW + 8].copy_from_slice(&256u64.to_le_bytes());
        let before = memory;
        let payload = [0x5au8; 256];
        let hole = (MESSAGE - WINDOW) / 4096 + 1;
        let leaf = |i: usize| {
            if i == hole { 0 } else { ((WINDOW + i * 4096) as u64) | 7 }
        };
        assert_eq!(
            Session::copy_message_window(
                [MESSAGE, NBYTES, 0, WINDOW + 0x2410],
                &payload,
                &[],
                WINDOW,
                END,
                leaf,
                &mut memory,
            ),
            FAULT
        );
        assert_eq!(memory, before);
    }

    #[test]
    fn window_receive_rejects_read_only_destination_without_partial_copy() {
        const WINDOW: usize = 0x0300_0000;
        const END: usize = WINDOW + 0x7000;
        const MESSAGE: usize = WINDOW + 0x2350;
        const NBYTES: usize = WINDOW + 0x2400;
        let mut memory = [0xa5u8; END - WINDOW];
        memory[NBYTES - WINDOW..NBYTES - WINDOW + 8].copy_from_slice(&256u64.to_le_bytes());
        let before = memory;
        let page = (MESSAGE - WINDOW) / 4096;
        let payload = b"reply";
        let leaf = |i: usize| {
            if i == page { ((WINDOW + i * 4096) as u64) | 5 }
            else { ((WINDOW + i * 4096) as u64) | 7 }
        };
        assert_eq!(
            Session::copy_message_window(
                [MESSAGE, NBYTES, 0, WINDOW + 0x2410],
                payload,
                &[],
                WINDOW,
                END,
                leaf,
                &mut memory,
            ),
            FAULT
        );
        assert_eq!(memory, before);
    }

    #[test]
    fn window_receive_preserves_output_overlap_rejection_on_stack() {
        const WINDOW: usize = 0x0300_0000;
        const END: usize = WINDOW + 0x7000;
        const STACK: usize = WINDOW + 0x5000;
        let mut memory = [0xa5u8; END - WINDOW];
        memory[STACK - WINDOW..STACK - WINDOW + 8].copy_from_slice(&256u64.to_le_bytes());
        let before = memory;
        let leaf = |i: usize| ((WINDOW + i * 4096) as u64) | 7;
        assert_eq!(
            Session::copy_message_window(
                [STACK, STACK, 0, STACK + 0x20],
                b"reply",
                &[],
                WINDOW,
                END,
                leaf,
                &mut memory,
            ),
            INVALID
        );
        assert_eq!(memory, before);
    }

    #[test]
    fn wait_observed_pointer_uses_out_not_signal_mask() {
        assert_eq!(wait_observed_ptr(1, 0x0300_6400), 0x0300_6400);
        assert_ne!(wait_observed_ptr(1, 0x0300_6400), 1);
    }
}
