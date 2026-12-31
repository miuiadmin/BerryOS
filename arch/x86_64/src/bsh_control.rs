//! Pure policy for the optional desktop COM1 control line. No I/O here.

const MARKER: &[u8] = b"BerryOS x86 desktop persistent session v1\n";
const STOP: &[u8] = b"desktop-stop";
const INVALID: usize = STOP.len() + 1;

pub(crate) fn enabled(debug: bool, crash: bool, hotplug: bool, marker: Option<&[u8]>) -> bool {
    debug && !crash && !hotplug && marker == Some(MARKER)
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
            let gate = |marker| enabled(mask & 1 != 0, mask & 2 != 0, mask & 4 != 0, marker);
            assert_eq!(gate(Some(MARKER)), mask == 1);
            for marker in [None, Some(&MARKER[..MARKER.len() - 1]), Some(&b"1"[..])] {
                assert!(!gate(marker));
            }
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
