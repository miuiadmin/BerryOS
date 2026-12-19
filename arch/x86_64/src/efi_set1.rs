//! Translated PS/2 Set 1 bytes for the EFI probe. No port I/O or shared state.

const LEFT_SHIFT: u8 = 1;
const RIGHT_SHIFT: u8 = 2;
const LEFT_CTRL: u8 = 4;
const RIGHT_CTRL: u8 = 8;
const E0: u8 = 0xe0;

/// PgUp 滚回哨兵（仅内核读拦截面消费，用户态永不见——控制台写字节域
/// 32..=126 与 8|9|10|12|13|27 之外）。
pub(crate) const PGUP_SENTINEL: u8 = 0xFE;
/// PgDn 滚回哨兵。
pub(crate) const PGDN_SENTINEL: u8 = 0xFF;

#[derive(Default)]
pub(crate) struct Decoder {
    pub(crate) mods: u8,
    // Zero, E0, or the number of remaining bytes in a Pause sequence.
    pub(crate) prefix: u8,
}

impl Decoder {
    /// Consume one byte already read from the controller's output buffer.
    pub(crate) fn feed(&mut self, status: u8, code: u8) -> Option<u8> {
        if status & 0x20 != 0 {
            return None; // AUX belongs to a separate stream, even on error.
        }
        if status & 0xc0 != 0 {
            // A lost break or prefix could otherwise leave a modifier stuck.
            *self = Self::default();
            return None;
        }
        if self.prefix != 0 && self.prefix != E0 {
            self.prefix -= 1;
            return None;
        }
        let extended = self.prefix == E0;
        self.prefix = 0;
        match code {
            E0 => self.prefix = E0,
            0xe1 => self.prefix = 5, // Pause: E1 1D 45 E1 9D C5
            _ => {
                let mask = match (extended, code & 0x7f) {
                    (false, 0x2a) => LEFT_SHIFT,
                    (false, 0x36) => RIGHT_SHIFT,
                    (false, 0x1d) => LEFT_CTRL,
                    (true, 0x1d) => RIGHT_CTRL,
                    (true, _) => {
                        // Never interpret PrintScreen's E0 2A / E0 AA as Shift.
                        return match code {
                            0x1c => Some(b'\n'),
                            0x35 => Some(b'/'),
                            // PgUp/PgDn（E0 49/51）：控制台滚回哨兵（main 读
                            // 拦截面消费，不透传用户态——Linux VT 吃 Shift-PgUp
                            // 同位；此处裸 PgUp/PgDn 直达，简化一层）。
                            // Mini shell accepts the same commands from Ctrl keys and PS/2.
                            0x4b if cfg!(feature = "mini-shell") => Some(2), // Left / Ctrl-B
                            0x4d if cfg!(feature = "mini-shell") => Some(6), // Right / Ctrl-F
                            0x47 if cfg!(feature = "mini-shell") => Some(1), // Home / Ctrl-A
                            0x4f if cfg!(feature = "mini-shell") => Some(5), // End / Ctrl-E
                            0x53 if cfg!(feature = "mini-shell") => Some(4), // Delete / Ctrl-D
                            0x49 => Some(PGUP_SENTINEL),
                            0x51 => Some(PGDN_SENTINEL),
                            _ => None,
                        };
                    }
                    (false, _) => return decode(code, self.mods),
                };
                if code & 0x80 == 0 {
                    self.mods |= mask;
                } else {
                    self.mods &= !mask;
                }
            }
        }
        None
    }
}

fn decode(code: u8, mods: u8) -> Option<u8> {
    let shifted = mods & (LEFT_SHIFT | RIGHT_SHIFT) != 0;
    let (base, plain, upper): (u8, &[u8], &[u8]) = match code {
        0x02..=0x0d => (0x02, b"1234567890-=", b"!@#$%^&*()_+"),
        0x10..=0x1b => (0x10, b"qwertyuiop[]", b"QWERTYUIOP{}"),
        0x1e..=0x29 => (0x1e, b"asdfghjkl;'`", b"ASDFGHJKL:\"~"),
        0x2b..=0x35 => (0x2b, b"\\zxcvbnm,./", b"|ZXCVBNM<>?"),
        0x0e => return Some(8),
        0x1c => return Some(b'\n'),
        0x39 => return Some(b' '),
        _ => return None,
    };
    let b = (if shifted { upper } else { plain })[(code - base) as usize];
    Some(
        if mods & (LEFT_CTRL | RIGHT_CTRL) != 0 && b.is_ascii_alphabetic() {
            b & 31
        } else {
            b
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(codes: &[u8], expected: &[u8]) {
        let mut decoder = Decoder::default();
        let bytes = codes.iter().filter_map(|&code| decoder.feed(1, code));
        assert_eq!(bytes.collect::<Vec<_>>(), expected);
        assert_eq!((decoder.mods, decoder.prefix), (0, 0));
    }

    #[test]
    fn plain_repeat_break_and_both_shifts() {
        check(
            &[0x1e, 0x1e, 0x9e, 2, 0x39, 0x0e, 0x1c, 0x0f],
            b"aa1 \x08\n",
        );
        check(
            &[0x2a, 2, 0x36, 0xaa, 0x10, 0x29, 0x35, 0xb6, 0x35],
            b"!Q~?/",
        );
    }

    #[test]
    fn either_ctrl_can_be_released_first() {
        check(&[0x1d, E0, 0x1d, 0x9d, 0x2e, E0, 0x9d, 0x2e], b"\x03c");
        check(
            &[E0, 0x1d, 0x1d, E0, 0x9d, 0x2a, 0x2c, 2, 0xaa, 0x9d],
            b"\x1a!",
        );
    }

    #[test]
    fn keypad_makes_only_and_unknown_extended_keys() {
        check(
            &[0x2a, E0, 0x35, E0, 0xb5, E0, 0x1c, E0, 0x9c, E0, 0x1e, 0xaa],
            b"/\n",
        );
    }

    #[test]
    fn fake_modifiers_leave_real_keys_alone() {
        check(
            &[
                E0, 0x2a, E0, 0x37, 0x1e, 0x2a, E0, 0xb7, E0, 0xaa, 0x1e, 0xaa,
            ],
            b"aA",
        );
        check(
            &[0x1d, 0xe1, 0x1d, 0x45, 0xe1, 0x9d, 0xc5, 0x1e, 0x9d, 0x1e],
            b"\x01a",
        );
    }

    #[test]
    fn aux_does_not_consume_prefix() {
        let mut d = Decoder::default();
        assert_eq!(d.feed(1, E0), None);
        assert_eq!(d.feed(0x21, 0x2a), None);
        assert_eq!(d.feed(0xe1, 0x1e), None);
        assert_eq!(d.feed(1, 0x1e), None);
        assert_eq!(d.feed(1, 0x1e), Some(b'a'));
    }

    #[test]
    fn keyboard_errors_reset_modifiers_and_prefix() {
        for status in [0x41, 0x81] {
            for prefix in [E0, 0xe1] {
                let mut d = Decoder::default();
                assert_eq!(d.feed(1, 0x1d), None);
                assert_eq!(d.feed(1, prefix), None);
                assert_eq!(d.feed(status, 0x35), None);
                assert_eq!(d.feed(1, 0x1e), Some(b'a'));
            }
        }
    }
}
