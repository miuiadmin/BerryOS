//! Test the exact no_std decoder without linking the bare-metal kernel or HAL.
#[path = "../src/usb_console/hid.rs"]
mod hid;
#[cfg(test)]
mod tests {
    use super::hid::*;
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
    #[test]
    fn absolute_reports_keep_press_and_release_separate_from_ascii() {
        assert_eq!(TABLET_CONFIG[25] as usize, TABLET_REPORT.len());
        assert_eq!(TABLET_CONFIG[31], 8);
        assert!(endpoint(&TABLET_CONFIG).is_none());
        assert_eq!(
            tablet_packet([1, 0, 0, 0, 0xe1, 0x3f, 0x25, 0x1b]),
            Some([255, 1, 0xe1, 0x3f, 0x25, 0x1b])
        );
        assert_eq!(
            tablet_packet([0, 0, 0, 0, 0, 0, 255, 127]),
            Some([255, 0, 0, 0, 255, 127])
        );
        assert_eq!(
            tablet_packet([2, 255, 1, 0, 0, 0, 0, 0]),
            Some([255, 0, 0, 0, 0, 0])
        );
        for (i, mask) in [(0, 32), (5, 128), (7, 128)] {
            let mut bad = [0; 8];
            bad[i] = mask;
            assert!(tablet_packet(bad).is_none());
        }
    }
}
