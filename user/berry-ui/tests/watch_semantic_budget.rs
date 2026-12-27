//! Host proof for the watch semantic low-budget contract.
//!
//! This test deliberately uses the existing P0 record shape and no new wire or
//! syscall. The watch projection owns no storage: the caller supplies both
//! buffers and every rejection leaves the output sentinel unchanged.

use berry_ui::desc::{Props, RectProps, ViewSpec};
use berry_ui::sem::{self, A11yRegion, WatchSemanticRequest, WatchSnapshotError};
use berry_ui::{Ui, ViewKind};

fn rect(w: u32, h: u32) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Rect,
        key: 0,
        props: Props::Rect(RectProps {
            bg: berry_gfx::cmd::Color { r: 1, g: 2, b: 3 },
            w: Some(w),
            h: Some(h),
            radius: 0,
        }),
    }
}

fn ui_with_records(count: usize) -> Ui<16> {
    let mut ui = Ui::<16>::new(120, 120);
    let root = ui.root();
    for i in 0..count {
        let node = ui.add(root, rect(8 + i as u32, 8)).unwrap();
        ui.set_a11y(node, berry_ui::ROLE_BUTTON, b"watch").unwrap();
    }
    ui.layout();
    ui
}

fn empty_scratch() -> [A11yRegion; sem::WATCH_SEMANTIC_MAX_RECORDS] {
    [A11yRegion {
        node_id: 0,
        parent_id: 0,
        x: 0,
        y: 0,
        w: 0,
        h: 0,
        role: 0,
        actions: 0,
        state: 0,
        label_len: 0,
        label: [0; sem::A11Y_LABEL_MAX],
    }; sem::WATCH_SEMANTIC_MAX_RECORDS]
}

#[test]
fn under_and_at_boundary_use_only_caller_buffers() {
    assert_eq!(core::mem::size_of::<A11yRegion>(), sem::A11Y_REGION_LEN);
    let request = WatchSemanticRequest::new(true, false);
    for count in 0..=sem::WATCH_SEMANTIC_MAX_RECORDS {
        let ui = ui_with_records(count);
        let mut scratch = empty_scratch();
        let mut out = [0xa5; sem::WATCH_SEMANTIC_MAX_WIRE_BYTES];
        let bytes = ui
            .dump_watch_a11y_snapshot(request, &mut scratch, &mut out)
            .expect("within watch boundary");
        assert_eq!(bytes, count * sem::A11Y_REGION_LEN);
        assert!(out[bytes..].iter().all(|&byte| byte == 0xa5));
    }
}

#[test]
fn over_boundary_fails_as_one_operation_and_preserves_output() {
    let ui = ui_with_records(sem::WATCH_SEMANTIC_MAX_RECORDS + 1);
    let mut scratch = empty_scratch();
    let mut out = [0xa5; sem::WATCH_SEMANTIC_MAX_WIRE_BYTES];
    let before = out;
    assert_eq!(
        ui.dump_watch_a11y_snapshot(
            WatchSemanticRequest::new(true, false),
            &mut scratch,
            &mut out
        ),
        Err(WatchSnapshotError::Budget {
            records: sem::WATCH_SEMANTIC_MAX_RECORDS + 1,
            bytes: (sem::WATCH_SEMANTIC_MAX_RECORDS + 1) * sem::A11Y_REGION_LEN,
        })
    );
    assert_eq!(
        out, before,
        "over-budget projection must not write a prefix"
    );
}

#[test]
fn capability_and_screen_off_gates_reject_without_polling_or_mutation() {
    let ui = ui_with_records(1);
    let mut scratch = empty_scratch();
    let mut out = [0xa5; sem::WATCH_SEMANTIC_MAX_WIRE_BYTES];
    let before = out;
    assert_eq!(
        ui.dump_watch_a11y_snapshot(
            WatchSemanticRequest::new(false, false),
            &mut scratch,
            &mut out
        ),
        Err(WatchSnapshotError::CapabilityDenied)
    );
    assert_eq!(out, before);
    assert_eq!(
        ui.dump_watch_a11y_snapshot(
            WatchSemanticRequest::new(true, true),
            &mut scratch,
            &mut out
        ),
        Err(WatchSnapshotError::ScreenOff)
    );
    assert_eq!(out, before);
}

#[test]
fn desktop_sized_caller_buffers_are_rejected() {
    let ui = ui_with_records(1);
    let mut scratch = [empty_scratch()[0]; berry_ui::A11Y_MAX];
    let mut out = [0xa5; berry_ui::A11Y_MAX * sem::A11Y_REGION_LEN];
    let before = out;
    assert!(matches!(
        ui.dump_watch_a11y_snapshot(
            WatchSemanticRequest::new(true, false),
            &mut scratch,
            &mut out
        ),
        Err(WatchSnapshotError::BufferTooLarge { .. })
    ));
    assert_eq!(
        out, before,
        "desktop buffer must never receive a watch prefix"
    );
}
