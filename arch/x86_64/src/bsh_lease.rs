//! Launcher frame-lease names inside a task's gift table. guifbd owns the
//! ServiceFb backing pair for the whole cohort; the launcher only borrows the
//! two numeric names, granted through the spawn grants vector and kept in gift
//! slots 5/6 as an authority record (never processargs extras: libc would read
//! them as fs/app client slots). This is pure bookkeeping over the table so
//! both revoke rules are host-testable standalone (bsh_links.rs same form). No
//! backing is touched here: the supervisor remains the sole revoker of the
//! ServiceFb pair.

pub(crate) const FRAME_A: usize = 5;
pub(crate) const FRAME_B: usize = 6;

/// Task exit: drop both borrowed names. Every other gift keeps its value.
pub(crate) fn drop_all(gifts: &mut [u32; 8]) {
    gifts[FRAME_A] = 0;
    gifts[FRAME_B] = 0;
}

/// HANDLE_CLOSE on a borrowed name: clear exactly that slot. Returns whether
/// the name was live in this table; a zero handle never matches.
pub(crate) fn close_one(gifts: &mut [u32; 8], h: u32) -> bool {
    if h == 0 {
        return false;
    }
    if gifts[FRAME_A] == h {
        gifts[FRAME_A] = 0;
        true
    } else if gifts[FRAME_B] == h {
        gifts[FRAME_B] = 0;
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leased() -> [u32; 8] {
        // console, stdin, self pair, wm client (count 5), then the two
        // borrowed names recorded beyond the delivered prefix.
        [2, 0, 0x1_5001, 0x1_6000, 0x1_4002, 0x1_6001, 0x1_6002, 0]
    }

    #[test]
    fn exit_drops_only_the_borrowed_frame_names() {
        let mut gifts = leased();
        drop_all(&mut gifts);
        assert_eq!(&gifts[FRAME_A..=FRAME_B], &[0, 0]);
        assert_eq!(gifts[3], 0x1_6000, "self VMAR gift is not a lease");
        assert_eq!(gifts[4], 0x1_4002, "wm client gift survives");
        assert_eq!(gifts[1], 0, "stdin gift is untouched");
        assert_eq!(gifts[7], 0, "slot past the pair is untouched");
    }

    #[test]
    fn close_clears_exactly_the_named_lease() {
        let mut gifts = leased();
        assert!(close_one(&mut gifts, 0x1_6001));
        assert_eq!(&gifts[FRAME_A..=FRAME_B], &[0, 0x1_6002]);
        assert!(close_one(&mut gifts, 0x1_6002));
        assert_eq!(&gifts[FRAME_A..=FRAME_B], &[0, 0]);
        assert!(!close_one(&mut gifts, 0x1_6002), "second close is a no-op");
        assert_eq!(gifts[4], 0x1_4002, "neighbour gifts are unchanged");
    }

    #[test]
    fn close_ignores_foreign_and_zero_handles() {
        let mut gifts = leased();
        assert!(!close_one(&mut gifts, 0x1_4002), "channel handle is not a lease");
        assert!(!close_one(&mut gifts, 0x1_6000), "the VMAR gift is not a lease");
        assert!(!close_one(&mut gifts, 0), "zero never names a lease");
        assert_eq!(&gifts[FRAME_A..=FRAME_B], &[0x1_6001, 0x1_6002]);
        let empty = [0u32; 8];
        let mut plain = empty;
        assert!(!close_one(&mut plain, 0x1_6001), "no lease, no clear");
        assert_eq!(plain, empty);
        drop_all(&mut plain);
        assert_eq!(plain, empty, "exit without a lease changes nothing");
    }
}
