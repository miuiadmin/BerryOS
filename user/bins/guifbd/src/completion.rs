//! Clock selection for display-service completion. No allocation or polling.

/// Execute exactly one blit. A failed VMO read has no successful receipt.
/// The two diagnostic sample fields are independent of transfer success.
/// `stamp` is the scan-domain timestamp for P6, otherwise the earliest
/// possible completion time on the guest monotonic clock.
#[inline]
pub fn after_blit(
    per_frame: bool,
    stamp: u64,
    blit: impl FnOnce() -> (bool, bool, usize),
    clock: impl FnOnce() -> u64,
) -> Option<(u64, bool, usize)> {
    let (read_ok, all_pass, n_pass) = blit();
    if !read_ok {
        return None;
    }
    let ns = if per_frame { stamp } else { clock().max(stamp) };
    Some((ns, all_pass, n_pass))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;

    #[test]
    fn periodic_receipt_includes_the_work() {
        let now = Cell::new(10);
        let result = after_blit(
            false,
            now.get(),
            || {
                now.set(37);
                (true, true, 7)
            },
            || now.get(),
        );
        assert_eq!(result, Some((37, true, 7)));
    }

    #[test]
    fn failed_read_never_stamps_or_advances_the_clock() {
        for mode in [false, true] {
            assert_eq!(after_blit(mode, 17, || (false, true, 7), || panic!()), None);
        }
    }

    #[test]
    fn deterministic_scan_never_mixes_clocks() {
        for stamp in [0, 41, u64::MAX] {
            let result = after_blit(true, stamp, || (true, false, 3), || panic!());
            assert_eq!(result, Some((stamp, false, 3)));
        }
    }

    #[test]
    fn monotonic_floor_and_pixel_diagnostics_are_independent() {
        for (start, end, expected) in [(23, 0, 23), (23, 23, 23), (0, u64::MAX, u64::MAX)] {
            let result = after_blit(false, start, || (true, false, 0), || end);
            assert_eq!(result, Some((expected, false, 0)));
        }
    }
}
