#![cfg(feature = "ui")]

//! Protocol-to-migration pairing contract for tablet window events.
//!
//! This host-only suite proves the strict codec boundary before the SDK projection:
//! each Configure and DisplayMetrics frame is encoded, parsed, paired by a monotonic
//! serial, then applied to WindowStateMigration. It deliberately does not drive
//! launcher/guifbd or claim runtime tablet re-layout.

use berry_guiproto::{
    encode_wm_evt_configure, encode_wm_evt_display_metrics, parse_wm_evt_configure,
    parse_wm_evt_display_metrics, WmConfigureMetrics, WmDisplayMetrics,
};
use berry_sdk::window_migration::{MigrationError, WindowState, WindowStateMigration};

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

fn display(density_q8: u32) -> WmDisplayMetrics {
    WmDisplayMetrics { shell_kind: 2, density_q8, input_caps: 0 }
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
    migration.apply(serial, c, d)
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
    let a = roundtrip_pair(&mut m, 1, configure(599, 900), display(256)).unwrap();
    let b = roundtrip_pair(&mut m, 2, configure(840, 599), display(512)).unwrap();
    let c = roundtrip_pair(&mut m, 3, configure(599, 900), display(256)).unwrap();
    assert!(!a.orientation_landscape && b.orientation_landscape && !c.orientation_landscape);
    assert_eq!(m.state, state(), "projection cannot mutate application identity");
    assert_eq!(m.last_serial, Some(3));
}

#[test]
fn duplicate_out_of_order_wrong_window_and_migration_rejection_are_explicit() {
    let mut m = WindowStateMigration::new(WINDOW, state(), 10);
    roundtrip_pair(&mut m, 10, configure(600, 800), display(256)).unwrap();
    assert_eq!(roundtrip_pair(&mut m, 10, configure(840, 800), display(256)), Err(MigrationError::DuplicateSerial));
    assert_eq!(roundtrip_pair(&mut m, 9, configure(840, 800), display(256)), Err(MigrationError::OutOfOrderSerial));
    assert_eq!(roundtrip_pair(&mut m, 11, WmConfigureMetrics { window_id: WINDOW + 1, ..configure(840, 800) }, display(256)), Err(MigrationError::WrongWindow));
    assert_eq!(roundtrip_pair(&mut m, 11, configure(840, 800), display(64)), Err(MigrationError::InvalidDisplayMetrics));
}

#[test]
fn codec_rejects_truncation_and_trailing_bytes_before_migration() {
    let c = configure(840, 1280);
    let d = display(256);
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
    let p = roundtrip_pair(&mut m, 1, configure(840, 240), display(256)).unwrap();
    assert_eq!(p.scroll_anchor, 3);
    assert_eq!(p.pager_page, 4);
    assert_eq!(m.state, state());
    // The adapter exposes projection only; launcher grid columns/NodeIds are not inputs.
    assert_eq!(p.columns, 6);
}
