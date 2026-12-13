//! Pure USB HID boot-keyboard descriptor and report handling.
//! Test independently with `rustc --test --edition 2021 kernel/src/usb_console/hid.rs`.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Endpoint {
    pub interface: u8,
    pub number: u8,
    pub max_packet: u16,
    pub interval: u8,
    pub config: u8,
}

/// Select an IN interrupt endpoint belonging to a boot keyboard, not a mouse,
/// alternate configuration or non-boot HID interface on a composite device.
pub(crate) fn endpoint(config: &[u8]) -> Option<Endpoint> {
    if config.len() < 9
        || config[..2] != [9, 2]
        || u16::from_le_bytes([config[2], config[3]]) as usize != config.len()
        || config[5] == 0
    {
        return None;
    }
    let mut rest = &config[9..];
    let mut interface = None;
    let mut candidate = None;
    while !rest.is_empty() {
        let n = *rest.first()? as usize;
        if n < 2 || n > rest.len() {
            return None;
        }
        let d = &rest[..n];
        rest = &rest[n..];
        match d[1] {
            4 => {
                if d.len() < 9 {
                    return None;
                }
                interface = (d[3] == 0 && d[4] != 0 && d[5..8] == [3, 1, 1]).then_some(d[2]);
            }
            5 if interface.is_some() => {
                if d.len() < 7 {
                    return None;
                }
                if d[2] & 0xf0 != 0x80 || d[3] & 3 != 3 {
                    continue;
                }
                let number = d[2] & 15;
                let max_packet = u16::from_le_bytes([d[4], d[5]]);
                if number == 0 || !(8..=1024).contains(&max_packet) || d[6] == 0 {
                    return None;
                }
                candidate.get_or_insert(Endpoint {
                    interface: interface?,
                    number,
                    max_packet,
                    interval: d[6],
                    config: config[5],
                });
            }
            _ => {}
        }
    }
    candidate
}

#[derive(Default)]
pub(crate) struct Keys {
    held: [u8; 6],
    caps: bool,
}
impl Keys {
    /// Emit presses, never releases. Each boot report contains up to six keys.
    pub fn decode(&mut self, report: [u8; 8], dst: &mut [u8]) -> usize {
        let usages = &report[2..];
        if usages.iter().any(|c| (1..=3).contains(c)) {
            return 0;
        } // HID rollover
        let shift = report[0] & 0x22 != 0;
        let ctrl = report[0] & 0x11 != 0;
        let mut n = 0;
        for (i, &key) in usages.iter().enumerate() {
            if key == 0 || self.held.contains(&key) || usages[..i].contains(&key) {
                continue;
            }
            if key == 57 {
                self.caps = !self.caps;
                continue;
            }
            let seq = match key {
                79 => b"\x1b[C".as_slice(),
                80 => b"\x1b[D",
                81 => b"\x1b[B",
                82 => b"\x1b[A",
                _ => &[],
            };
            if !seq.is_empty() {
                if let Some(out) = dst.get_mut(n..n + seq.len()) {
                    out.copy_from_slice(seq);
                    n += seq.len();
                }
                continue;
            }
            let v = match key {
                4..=29 if ctrl => key - 3,
                4..=29 if shift ^ self.caps => b'A' + (key - 4),
                4..=29 => b'a' + (key - 4),
                30..=39 => (if shift { b"!@#$%^&*()" } else { b"1234567890" })[(key - 30) as usize],
                40 | 88 => b'\r',
                41 => 27,
                42 => 127,
                43 => b'\t',
                44 => b' ',
                45..=56 => {
                    (if shift {
                        b"_+{}|~:\"~<>?"
                    } else {
                        b"-=[]\\#;'`,./"
                    })[(key - 45) as usize]
                }
                _ => continue,
            };
            if let Some(out) = dst.get_mut(n) {
                *out = v;
                n += 1;
            }
        }
        self.held.copy_from_slice(usages);
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const K: [u8; 25] = [
        9, 2, 25, 0, 1, 1, 0, 128, 50, 9, 4, 2, 0, 1, 3, 1, 1, 0, 7, 5, 129, 3, 64, 0, 4,
    ];
    #[test]
    fn accepts_only_a_complete_boot_keyboard() {
        assert_eq!(
            endpoint(&K),
            Some(Endpoint {
                interface: 2,
                number: 1,
                max_packet: 64,
                interval: 4,
                config: 1
            })
        );
        for i in 0..K.len() {
            assert!(endpoint(&K[..i]).is_none());
        }
        for (idx, val) in [
            (2, 26),
            (5, 0),
            (9, 0),
            (9, 1),
            (12, 1),
            (14, 2),
            (15, 0),
            (16, 2),
            (18, 1),
            (18, 8),
            (20, 1),
            (20, 128),
            (21, 2),
            (22, 7),
            (23, 5),
            (24, 0),
        ] {
            let mut bad = K;
            bad[idx] = val;
            assert_eq!(endpoint(&bad), None, "index={idx}");
        }
    }
    #[test]
    fn ignores_held_and_rollover_and_releases() {
        let mut k = Keys::default();
        let mut out = [0u8; 18];
        let a = [0, 0, 4, 4, 0, 0, 0, 0];
        assert_eq!(k.decode(a, &mut out), 1);
        assert_eq!(out[0], b'a');
        assert_eq!(k.decode(a, &mut out), 0);
        assert_eq!(k.decode([1; 8], &mut out), 0);
        assert_eq!(k.decode(a, &mut out), 0);
        assert_eq!(k.decode([0; 8], &mut out), 0);
        assert_eq!(k.decode(a, &mut out), 1);
    }
    #[test]
    fn console_controls_and_shift() {
        let mut k = Keys::default();
        let mut out = [0u8; 18];
        let n = k.decode([2, 0, 29, 45, 56, 40, 42, 80], &mut out);
        assert_eq!(&out[..n], b"Z_?\r\x7f\x1b[D");
        assert_eq!(k.decode([1, 0, 6, 0, 0, 0, 0, 0], &mut out), 1);
        assert_eq!(out[0], 3);
        assert_eq!(k.decode([0, 0, 82, 0, 0, 0, 0, 0], &mut out[..2]), 0);
        for key in 0..=255 {
            let _ = k.decode([0x22, 0, key, 0, 0, 0, 0, 0], &mut out);
        }
    }
}
