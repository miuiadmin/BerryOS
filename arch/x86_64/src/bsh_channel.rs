//! Bootstrap receive + synchronous output, for the pinned, IRQ-off bsh only.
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

pub struct Session(AtomicU8);

impl Session {
    pub const fn new() -> Self {
        Self(AtomicU8::new(0))
    }

    #[cfg(any(test, feature = "bsh-output"))]
    pub fn grant(&self) -> bool {
        self.0
            .compare_exchange(0, PENDING, Relaxed, Relaxed)
            .is_ok()
    }

    /// Only fixed bsh bootstrap destinations on its own user stack are accepted.
    /// Validate every range and both capacities before touching any output.
    pub fn receive(&self, h: u64, args: [usize; 4], base: usize, stack: &mut [u8]) -> i32 {
        let state = self.0.load(Relaxed);
        if h == OUT && matches!(state, DELIVERED | EMPTY | EOF) {
            return DENIED;
        }
        if h != BOOT || matches!(state, 0 | DEAD | REJECTED_NULL) {
            return BAD_HANDLE;
        }
        if state != PENDING {
            if state == DELIVERED {
                self.0.store(EMPTY, Relaxed);
            }
            return AGAIN;
        }
        let mut starts = [0usize; 4];
        let sizes = [ARGS.len(), 8, 4, 8];
        for i in 0..4 {
            let Some(start) = args[i].checked_sub(base) else {
                return FAULT;
            };
            let Some(end) = start.checked_add(sizes[i]) else {
                return FAULT;
            };
            if end > stack.len() || (i != 0 && !args[i].is_multiple_of(sizes[i])) {
                return FAULT;
            }
            if (0..i).any(|j| start < starts[j] + sizes[j] && starts[j] < end) {
                return INVALID;
            }
            starts[i] = start;
        }
        let [bytes, nb, handles, nh] = starts;
        let cap = |i| u64::from_le_bytes(stack[i..i + 8].try_into().unwrap());
        if cap(nb) < ARGS.len() as u64 || cap(nh) < 1 {
            return INVALID;
        }
        stack[bytes..bytes + ARGS.len()].copy_from_slice(ARGS);
        stack[nb..nb + 8].copy_from_slice(&(ARGS.len() as u64).to_le_bytes());
        stack[handles..handles + 4].copy_from_slice(&(OUT as u32).to_le_bytes());
        stack[nh..nh + 8].copy_from_slice(&1u64.to_le_bytes());
        self.0.store(DELIVERED, Relaxed);
        0
    }

    pub fn send(
        &self,
        h: u64,
        args: [usize; 4],
        deliver: impl FnOnce(usize, usize) -> Result<(), i32>,
    ) -> i32 {
        let state = self.0.load(Relaxed);
        if h == 0 && state == 0 && args[1] != 0 && args[3] == 0 {
            // The ungranted run must reach a genuine failed stderr send.
            self.0.store(REJECTED_NULL, Relaxed);
            return BAD_HANDLE;
        }
        if h == BOOT && !matches!(state, 0 | DEAD | REJECTED_NULL) {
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
            self.0.store(EOF, Relaxed);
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
            old == EOF
        } else {
            old == REJECTED_NULL
        }
    }
}

/// Check the entire half-open range, including the second page of a split send.
pub fn readable(
    ptr: usize,
    len: usize,
    base: usize,
    end: usize,
    leaf: impl Fn(usize) -> u64,
) -> bool {
    if len == 0 || len > 256 || ptr < base {
        return false;
    }
    let Some(top) = ptr.checked_add(len) else {
        return false;
    };
    if top > end {
        return false;
    }
    ((ptr & !4095)..top).step_by(4096).all(|va| {
        let bits = leaf((va - base) / 4096);
        bits & 5 == 5 && bits & 0x000f_ffff_ffff_f000 == va as u64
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
}
