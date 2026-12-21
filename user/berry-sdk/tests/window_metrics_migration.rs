#![cfg(feature = "ui")]

//! 多形态窗口事件的协议往返与 SDK 投影契约（仅宿主，不驱动图形壳）。

use berry_guiproto::{
    encode_wm_evt_configure, encode_wm_evt_display_metrics, parse_wm_evt_configure,
    parse_wm_evt_display_metrics, WmConfigureMetrics, WmDisplayMetrics,
};
use berry_sdk::window_migration::{MigrationError, WindowState, WindowStateMigration};
use berry_sdk::SizeClass;

const WINDOW: u16 = 17;

fn configure(width_vp: u32, height_vp: u32) -> WmConfigureMetrics {
    WmConfigureMetrics {
        window_id: WINDOW,
        width_vp,
        height_vp,
        safe_top: 0,
        safe_bottom: 0,
        safe_left: 0,
        safe_right: 0,
        safe_ime: 0,
        src_bits: 0,
    }
}

fn display(shell_kind: u8, density_q8: u32) -> WmDisplayMetrics {
    WmDisplayMetrics { shell_kind, density_q8, input_caps: 0 }
}

fn roundtrip_pair(
    migration: &mut WindowStateMigration,
    serial: u32,
    configure: WmConfigureMetrics,
    display: WmDisplayMetrics,
) -> Result<berry_sdk::window_migration::LayoutProjection, MigrationError> {
    let mut cbuf = [0u8; 32];
    let mut dbuf = [0u8; 16];
    let cn = encode_wm_evt_configure(&mut cbuf, configure).expect("configure encodes");
    let dn = encode_wm_evt_display_metrics(&mut dbuf, display).expect("display encodes");
    let c = parse_wm_evt_configure(&cbuf[..cn]).expect("configure parses");
    let d = parse_wm_evt_display_metrics(&dbuf[..dn]).expect("display parses");
    assert_eq!(c, configure);
    assert_eq!(d, display);
    migration.apply(serial, c, d)
}

#[test]
fn watch_preserves_identity_across_widths() {
    let mut m = WindowStateMigration::new(WINDOW, state(), 105);
    // 竖屏的投影被钳到 98，横屏必须从业务锚 99 而非上次的投影重新计算。
    for (serial, w, h, rows, anchor) in [(1, 599, 900, 7, 98), (2, 840, 599, 4, 99)] {
        let p = roundtrip_pair(&mut m, serial, configure(w, h), display(1, 256)).unwrap();
        assert_eq!((p.size_class, p.columns), (SizeClass::Watch, 2));
        assert_eq!((p.visible_rows, p.scroll_anchor), (rows, anchor));
        assert_eq!(p.pager_page, state().pager_page);
        assert_eq!(p.orientation_landscape, w > h);
        assert_eq!(m.state(), state());
        assert_eq!(m.last_serial(), Some(serial));
    }
}

#[test]
fn headless_wire_frame_never_consumes_a_window_serial() {
    let mut m = WindowStateMigration::new(WINDOW, state(), 50);
    // 0 是协议内合法的无壳声明。首帧与迁移中都应拒绝，同序号仍可重试。
    for (serial, w) in [(1, 840), (2, 599)] {
        let before = m;
        let cfg = configure(w, 900);
        assert_eq!(
            roundtrip_pair(&mut m, serial, cfg, display(0, 256)),
            Err(MigrationError::InvalidDisplayMetrics)
        );
        assert_eq!(m, before);
        roundtrip_pair(&mut m, serial, cfg, display(4, 256)).unwrap();
        assert_eq!(m.last_serial(), Some(serial));
    }
}

#[test]
fn graphical_shells_follow_logical_width() {
    // Phone / Tablet / Desktop 都按 vp 分档，窄窗也不猜测成手表。
    for shell in 2..=4 {
        let mut m = WindowStateMigration::new(WINDOW, state(), 120);
        for (width, class, cols) in [
            (319, SizeClass::Compact, 2),
            (599, SizeClass::Compact, 2),
            (600, SizeClass::Medium, 4),
            (839, SizeClass::Medium, 4),
            (840, SizeClass::Expanded, 6),
        ] {
            let p = roundtrip_pair(&mut m, width, configure(width, 900), display(shell, 512)).unwrap();
            assert_eq!((p.size_class, p.columns), (class, cols));
            assert_eq!(m.state(), state());
        }
    }
}

#[test]
fn unknown_shell_is_rejected_by_codec_and_direct_apply() {
    let mut bytes = [0u8; berry_guiproto::WM_EVT_DISPLAY_METRICS_LEN];
    let invalid = display(5, 256);
    assert_eq!(encode_wm_evt_display_metrics(&mut bytes, invalid), None);
    let n = encode_wm_evt_display_metrics(&mut bytes, display(4, 256)).unwrap();
    bytes[1] = 5;
    assert_eq!(parse_wm_evt_display_metrics(&bytes[..n]), None);

    let mut m = WindowStateMigration::new(WINDOW, state(), 50);
    let before = m;
    assert_eq!(m.apply(1, configure(840, 900), invalid), Err(MigrationError::InvalidDisplayMetrics));
    assert_eq!(m, before);
}

fn state() -> WindowState {
    WindowState {
        selected_key: Some(101),
        focus_key: Some(202),
        filter_key: Some(303),
        scroll_anchor: 99,
        pager_page: 4,
    }
}

#[test]
fn strict_codec_pair_preserves_identity_through_portrait_wide_portrait() {
    let mut m = WindowStateMigration::new(WINDOW, state(), 50);
    let a = roundtrip_pair(&mut m, 1, configure(599, 900), display(2, 256)).unwrap();
    let b = roundtrip_pair(&mut m, 2, configure(840, 599), display(2, 512)).unwrap();
    let c = roundtrip_pair(&mut m, 3, configure(599, 900), display(2, 256)).unwrap();
    assert!(!a.orientation_landscape && b.orientation_landscape && !c.orientation_landscape);
    assert_eq!(m.state(), state(), "projection cannot mutate application identity");
    assert_eq!(m.last_serial(), Some(3));
}

#[test]
fn duplicate_out_of_order_wrong_window_and_migration_rejection_are_explicit() {
    let mut m = WindowStateMigration::new(WINDOW, state(), 10);
    roundtrip_pair(&mut m, 10, configure(600, 800), display(2, 256)).unwrap();
    assert_eq!(roundtrip_pair(&mut m, 10, configure(840, 800), display(2, 256)), Err(MigrationError::DuplicateSerial));
    assert_eq!(roundtrip_pair(&mut m, 9, configure(840, 800), display(2, 256)), Err(MigrationError::OutOfOrderSerial));
    assert_eq!(roundtrip_pair(&mut m, 11, WmConfigureMetrics { window_id: WINDOW + 1, ..configure(840, 800) }, display(2, 256)), Err(MigrationError::WrongWindow));
    assert_eq!(roundtrip_pair(&mut m, 11, configure(840, 800), display(2, 64)), Err(MigrationError::InvalidDisplayMetrics));
}

#[test]
fn codec_rejects_truncation_and_trailing_bytes_before_migration() {
    let c = configure(840, 1280);
    let d = display(2, 256);
    let mut cbuf = [0u8; 32];
    let mut dbuf = [0u8; 16];
    let cn = encode_wm_evt_configure(&mut cbuf, c).unwrap();
    let dn = encode_wm_evt_display_metrics(&mut dbuf, d).unwrap();
    assert!(parse_wm_evt_configure(&cbuf[..cn - 1]).is_none());
    assert!(parse_wm_evt_configure(&cbuf[..cn + 1]).is_none());
    assert!(parse_wm_evt_display_metrics(&dbuf[..dn - 1]).is_none());
    assert!(parse_wm_evt_display_metrics(&dbuf[..dn + 1]).is_none());
}

#[test]
fn migration_clamps_scroll_without_feeding_legacy_grid_or_node_ids() {
    let mut m = WindowStateMigration::new(WINDOW, state(), 5);
    let p = roundtrip_pair(&mut m, 1, configure(840, 240), display(2, 256)).unwrap();
    assert_eq!(p.scroll_anchor, 3);
    assert_eq!(p.pager_page, 4);
    assert_eq!(m.state(), state());
    // The adapter exposes projection only; launcher grid columns/NodeIds are not inputs.
    assert_eq!(p.columns, 6);
}
