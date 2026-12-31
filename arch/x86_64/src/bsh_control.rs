//! Pure policy for the optional desktop COM1 control line and init's VMO loan.

const MARKER: &[u8] = b"BerryOS x86 desktop persistent session v1\n";
const STOP: &[u8] = b"desktop-stop";
const INVALID: usize = STOP.len() + 1;

const PREFIX: &[u8] = b"BERRY_X86_DESKTOP_PERSISTENT=";
pub(crate) const MAGIC: [u8; 8] = *b"DTOPSTOP";
pub(crate) const READ_ONLY: u8 = 1;

/// Project only the fields used to verify a live loan. Ordinary VMOs still
/// go through the supervisor's own rights, owner and user-window checks.
#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Default, Debug, PartialEq))]
pub(crate) struct Slot {
    pub live: u8,
    pub owner: u8,
    pub backing: usize,
    pub bytes: u16,
    pub mapped: usize,
    pub rights: u8,
}

#[derive(Clone, Copy)]
pub(crate) enum Op {
    Read { offset: u64, len: u64 },
    Write,
    Map,
    Alias,
    Close,
    Transfer,
}

/// One boot cohort, one init. A closed gate is not the same as an absent
/// marker, a failed allocation, or a slot already returned to the kernel.
pub(crate) struct Loan {
    pub index: Option<usize>,
    pub gate_closed: bool,
    init: u8,
    delivered: bool,
}

impl Loan {
    pub(crate) fn arm(
        init: u8,
        debug: bool,
        crash: bool,
        hotplug: bool,
        marker: Option<&[u8]>,
        reserve: impl FnOnce() -> Option<usize>,
    ) -> Self {
        let variant = marker == Some(MARKER) && !crash && !hotplug;
        Self {
            index: if variant && debug { reserve() } else { None },
            gate_closed: variant && !debug,
            init,
            delivered: false,
        }
    }

    fn valid(&self, slot: Slot) -> bool {
        self.index == Some(slot.backing)
            && slot.live == 1
            && slot.owner == self.init
            && slot.bytes as usize == MAGIC.len()
            && slot.mapped == 0
            && slot.rights == READ_ONLY
    }

    /// Commit delivery only if the real bootstrap's second copy succeeded.
    pub(crate) fn deliver(
        &mut self,
        caller: u8,
        slot: Slot,
        base: u32,
        send: impl FnOnce(&[u8]) -> i32,
    ) -> i32 {
        if self.delivered || caller != self.init || !self.valid(slot) {
            return -13;
        }
        let mut value = base + slot.backing as u32;
        let mut buf = [0; PREFIX.len() + 10 + 1];
        buf[..PREFIX.len()].copy_from_slice(PREFIX);
        let mut pos = PREFIX.len();
        loop {
            buf[pos] = b'0' + (value % 10) as u8;
            pos += 1;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        buf[PREFIX.len()..pos].reverse();
        let rc = send(&buf[..=pos]);
        self.delivered = rc == 0;
        rc
    }

    /// Empty slots have backing=0, not an alias of slot 0. A live second
    /// name pointing at this backing must pass our check (and will fail it).
    pub(crate) fn covers(&self, index: usize, slot: Slot) -> bool {
        self.index == Some(index) || (slot.live != 0 && self.index == Some(slot.backing))
    }

    pub(crate) fn check(&self, index: usize, slot: Slot, caller: u8, op: Op) -> Result<(), i32> {
        if self.index != Some(index) || !self.delivered || caller != self.init || !self.valid(slot) {
            return Err(-13);
        }
        let Op::Read { offset, len } = op else { return Err(-13) };
        if len == 0 || offset.checked_add(len).is_none_or(|end| end > MAGIC.len() as u64) {
            return Err(-14);
        }
        Ok(())
    }

    /// Retire the name and scrub the whole backing, not just the 8 B window.
    /// Read back from memory rather than folding the check into the fill.
    pub(crate) fn revoke<T>(&mut self, slot: &mut T, empty: T, page: &mut [u8; 4096]) -> bool {
        self.index = None;
        self.delivered = false;
        *slot = empty;
        page.fill(0);
        page.iter().all(|byte| unsafe { core::ptr::read_volatile(byte) } == 0)
    }
}

/// A malformed line stays poisoned through the next delimiter, even if the
/// bytes after a control character form a valid command. No line buffering.
pub(crate) fn advance(prefix: usize, byte: u8) -> (usize, bool) {
    if matches!(byte, b'\r' | b'\n') {
        (0, prefix == STOP.len())
    } else if STOP.get(prefix) == Some(&byte) {
        (prefix + 1, false)
    } else {
        (INVALID, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_marker_and_exclusive_debug_gate() {
        for mask in 0..8 {
            let gate = |marker| Loan::arm(5, mask & 1 != 0, mask & 2 != 0, mask & 4 != 0, marker, || {
                assert_eq!(mask, 1);
                assert_eq!(marker, Some(MARKER));
                Some(3)
            });
            assert_eq!(gate(Some(MARKER)).index, (mask == 1).then_some(3));
            assert_eq!(gate(Some(MARKER)).gate_closed, mask == 0);
            for marker in [None, Some(&MARKER[..MARKER.len() - 1]), Some(&b"1"[..])] {
                assert_eq!(gate(marker).index, None);
                assert!(!gate(marker).gate_closed);
            }
        }
    }

    const SLOT: Slot = Slot { live: 1, owner: 5, backing: 3, bytes: 8, mapped: 0, rights: 1 };
    const READ: Op = Op::Read { offset: 0, len: 8 };
    const BASE: u32 = 0x11000;

    fn armed() -> Loan {
        Loan::arm(5, true, false, false, Some(MARKER), || Some(3))
    }

    #[test]
    fn no_env_without_a_real_slot_or_on_another_window() {
        for debug in [false, true] {
            let mut loan = Loan::arm(5, debug, false, false, Some(MARKER), || None);
            assert_eq!(loan.gate_closed, !debug);
            assert_eq!(loan.deliver(5, SLOT, BASE, |_| panic!()), -13);
        }
        let mut loan = armed();
        assert_eq!(loan.deliver(4, SLOT, BASE, |_| panic!()), -13);
        assert_eq!(loan.deliver(5, SLOT, BASE, |_| -14), -14);
        assert_eq!(loan.check(3, SLOT, 5, READ), Err(-13));
        assert_eq!(loan.deliver(5, SLOT, BASE, |bytes| {
            assert_eq!(bytes, b"BERRY_X86_DESKTOP_PERSISTENT=69635\0");
            0
        }), 0);
        assert_eq!(loan.deliver(5, SLOT, BASE, |_| panic!()), -13);
    }

    #[test]
    fn only_init_can_read_the_original_window() {
        let mut loan = armed();
        assert_eq!(loan.deliver(5, SLOT, BASE, |_| 0), 0);
        assert_eq!(loan.check(3, SLOT, 5, READ), Ok(()));
        assert_eq!(loan.check(3, SLOT, 5, Op::Read { offset: 7, len: 1 }), Ok(()));
        for (offset, len) in [(0, 0), (0, 9), (7, 2), (8, 1), (u64::MAX, 1)] {
            assert_eq!(loan.check(3, SLOT, 5, Op::Read { offset, len }), Err(-14));
        }
        for caller in [0, 4, 6, u8::MAX] {
            assert_eq!(loan.check(3, SLOT, caller, READ), Err(-13));
        }
        for slot in [
            Slot { owner: 4, ..SLOT },
            Slot { backing: 2, ..SLOT },
            Slot { bytes: 4096, ..SLOT },
            Slot { live: 0, ..SLOT },
            Slot { mapped: 0x1000, ..SLOT },
            Slot { rights: 0, ..SLOT },
            Slot { rights: 3, ..SLOT }, // READ | WRITE
            Slot { rights: 33, ..SLOT }, // READ | TRANSFER
        ] {
            assert_eq!(loan.check(3, slot, 5, READ), Err(-13));
            assert_eq!(armed().deliver(5, slot, BASE, |_| panic!()), -13);
        }
    }

    #[test]
    fn no_alias_write_map_early_close_or_transfer() {
        let mut loan = armed();
        assert_eq!(loan.deliver(5, SLOT, BASE, |_| 0), 0);
        assert!(loan.covers(3, SLOT) && loan.covers(2, SLOT));
        assert!(!loan.covers(2, Slot { backing: 2, ..SLOT }));
        for op in [Op::Alias, Op::Write, Op::Map, Op::Close, Op::Transfer] {
            assert_eq!(loan.check(3, SLOT, 5, op), Err(-13));
            assert_eq!(loan.check(2, SLOT, 5, op), Err(-13));
        }
        assert_eq!(loan.check(2, SLOT, 5, READ), Err(-13));
        assert_eq!(loan.check(3, SLOT, 5, READ), Ok(()));
    }

    #[test]
    fn empty_names_are_not_aliases_of_backing_zero() {
        let loan = Loan::arm(5, true, false, false, Some(MARKER), || Some(0));
        assert!(loan.covers(0, Slot::default()));
        assert!(!loan.covers(1, Slot::default()));
        assert!(loan.covers(1, Slot { backing: 0, ..SLOT }));
    }

    #[test]
    fn revoke_scrubs_the_tail_even_if_init_failed_before_env() {
        for delivered in [false, true] {
            let mut loan = armed();
            if delivered {
                assert_eq!(loan.deliver(5, SLOT, BASE, |_| 0), 0);
            }
            let mut slot = SLOT;
            let mut page = [0xa5; 4096];
            page[..8].copy_from_slice(&MAGIC);
            assert!(loan.revoke(&mut slot, Slot::default(), &mut page));
            assert!(loan.index.is_none() && !loan.gate_closed);
            assert_eq!(slot, Slot::default());
            assert_eq!(page, [0; 4096]);
            assert_eq!(loan.check(3, SLOT, 5, READ), Err(-13));
            assert_eq!(loan.deliver(5, SLOT, BASE, |_| panic!()), -13);
        }
    }

    fn lines(input: &[u8]) -> usize {
        let mut prefix = 0;
        input
            .iter()
            .filter(|&&byte| {
                let (next, hit) = advance(prefix, byte);
                prefix = next;
                hit
            })
            .count()
    }

    #[test]
    fn stop_requires_a_whole_line() {
        assert_eq!(lines(b"desktop-stop"), 0);
        assert_eq!(lines(b"desktop-stop\r\n"), 1);
        assert_eq!(lines(b"desktop-stop\n"), 1);
        assert_eq!(
            lines(b"desktop-stop!\n desktop-stop\n\x00desktop-stop\n"),
            0
        );
        assert_eq!(lines(b"desktop-stopdesktop-stop\n\rdesktop-stop\n"), 1);
    }
}
