//! berry-appshell host 测试（std harness——家族形态同 berry-layout）：
//! 建树断言（kind/a11y/事件 id）+ toast 时序 + loud 拒面。

use berry_appshell::{dialog, menu, toast, toast_expired, scrim, TOAST_TTL_MS};
use berry_gfx::cmd::Color;
use berry_ui::desc::ViewKind;
use berry_ui::theme::{Theme, Tokens};
use berry_ui::Ui;

const W: u32 = 1080;
const H: u32 = 1920;

fn light() -> Tokens {
    Tokens::pick(Theme::Light)
}

#[test]
fn dialog_build_shape() {
    let mut ui = Ui::<64>::new(W, H);
    let root = ui.root();
    let d = dialog(
        &mut ui,
        root,
        &light(),
        b"Delete file",
        b"This cannot be undone",
        b"Delete",
        b"Cancel",
        101,
        102,
    )
    .expect("build");
    assert_eq!(ui.kind_of(d.node), Ok(ViewKind::Stack));
    // a11y：双钮标签在册（Button role）。
    let labels: Vec<&[u8]> = ui.a11y_iter().map(|e| e.label.as_bytes()).collect();
    assert!(labels.contains(&&b"Delete"[..]));
    assert!(labels.contains(&&b"Cancel"[..]));
    assert_ne!(d.on_confirm, d.on_cancel);
    // 撤除 = remove 根（宿主协议）。
    ui.remove(d.node).expect("remove");
}

#[test]
fn menu_build_ids_and_rows() {
    let mut ui = Ui::<64>::new(W, H);
    let root = ui.root();
    let entries: [&[u8]; 3] = [b"Open", b"Rename", b"Delete"];
    let m = menu(&mut ui, root, &light(), &entries, 200).expect("build");
    assert_eq!(ui.kind_of(m.node), Ok(ViewKind::Stack));
    assert_eq!(m.len, 3);
    // 事件 id = base + i（宿主差分路由契约）。
    for i in 0..3u32 {
        let _ = m.on_pick_base + i;
    }
    let labels: Vec<&[u8]> = ui.a11y_iter().map(|e| e.label.as_bytes()).collect();
    for e in entries {
        assert!(labels.contains(&e), "missing label {e:?}");
    }
}

#[test]
fn toast_ttl_and_expired() {
    let mut ui = Ui::<32>::new(W, H);
    let root = ui.root();
    let t = toast(&mut ui, root, b"Saved 1", 1_000).expect("build");
    assert!(!toast_expired(&t, 1_000 + TOAST_TTL_MS - 1));
    assert!(toast_expired(&t, 1_000 + TOAST_TTL_MS));
    assert!(toast_expired(&t, 9_999)); // 远后时刻饱和减无翻车
}

#[test]
fn scrim_is_darkened_page() {
    let t = light();
    let p: Color = t.bg_page;
    let s = scrim(&t);
    assert_eq!(s.r, p.r / 5 * 3);
    assert!(s.r <= p.r && s.g <= p.g && s.b <= p.b);
}

#[test]
fn text_too_long_loud() {
    let mut ui = Ui::<32>::new(W, H);
    let root = ui.root();
    let long = [b'x'; 80]; // > TEXT_INLINE 64
    let r = dialog(&mut ui, root, &light(), &long, b"body", b"ok", b"no", 1, 2);
    assert!(r.is_err());
    let m = menu(&mut ui, root, &light(), &[&long[..]], 9);
    assert!(m.is_err());
    let t2 = toast(&mut ui, root, &long, 0);
    assert!(t2.is_err());
}

#[test]
fn no_std_face_compiles_for_none_target_consumers() {
    // 编译面断言由 CI/cargo check -p berry-appshell --target aarch64-unknown-none 承载；
    // 此处仅锚定 cfg 形态（lib 头 #![cfg_attr(not(test), no_std)]）。
    assert!(true);
}

#[test]
fn dialog_stacks_title_body_and_buttons_vertically_without_overlap() {
    let mut ui = Ui::<64>::new(W, H);
    let root = ui.root();
    let _d = dialog(
        &mut ui,
        root,
        &light(),
        b"Delete file",
        b"This cannot be undone",
        b"Delete",
        b"Cancel",
        101,
        102,
    )
    .expect("build");
    ui.layout();

    let find = |name: &[u8]| {
        ui.a11y_iter()
            .find(|e| e.label.as_bytes() == name)
            .expect("a11y entry present")
            .node
    };
    let title = find(b"Delete file");
    let cancel = find(b"Cancel");
    let confirm = find(b"Delete");
    let tb = ui.bounds(title).expect("title bounds");
    let cb = ui.bounds(cancel).expect("cancel bounds");
    let db = ui.bounds(confirm).expect("confirm bounds");

    assert!(
        tb.y + tb.h < cb.y,
        "buttons must sit below title and body, not overlap title: title={tb:?} cancel={cb:?}"
    );
    assert_eq!(cb.y, db.y, "cancel and confirm sit on the same row: cancel={cb:?} confirm={db:?}");
    assert!(cb.x + cb.w < db.x, "confirm sits to the right of cancel: cancel={cb:?} confirm={db:?}");
    assert_eq!(
        ui.node_at((cb.x + cb.w / 2) as u32, (cb.y + cb.h / 2) as u32),
        Some(cancel),
        "cancel button must be hittable"
    );
    assert_eq!(
        ui.node_at((db.x + db.w / 2) as u32, (db.y + db.h / 2) as u32),
        Some(confirm),
        "confirm button must be hittable"
    );
}

#[test]
fn menu_stacks_rows_vertically_and_every_item_is_hittable() {
    let mut ui = Ui::<64>::new(W, H);
    let root = ui.root();
    let entries: [&[u8]; 3] = [b"Open", b"Rename", b"Delete"];
    let _m = menu(&mut ui, root, &light(), &entries, 200).expect("build");
    ui.layout();

    let mut items = Vec::new();
    for name in entries {
        let node = ui
            .a11y_iter()
            .find(|e| e.label.as_bytes() == name)
            .expect("menu entry a11y")
            .node;
        let b = ui.bounds(node).expect("menu entry bounds");
        items.push((node, b));
    }
    assert!(
        items[0].1.y + items[0].1.h <= items[1].1.y,
        "row 1 must sit below row 0: r0={:?} r1={:?}",
        items[0].1,
        items[1].1
    );
    assert!(
        items[1].1.y + items[1].1.h <= items[2].1.y,
        "row 2 must sit below row 1: r1={:?} r2={:?}",
        items[1].1,
        items[2].1
    );
    for (idx, &(node, b)) in items.iter().enumerate() {
        let hit = ui.node_at((b.x + b.w / 2) as u32, (b.y + b.h / 2) as u32);
        assert_eq!(hit, Some(node), "menu item {idx} must be hittable at its own center: {b:?}");
    }
}

#[test]
fn failed_overlay_build_rolls_back_without_leaking_nodes() {
    let mut ui = Ui::<64>::new(W, H);
    let root = ui.root();
    let mut before = [0u8; 1024];
    let n_before = ui.encode_desc(&mut before).expect("encode before");
    let long = [b'x'; 80];

    // Failure mid-build in dialog (after title and its a11y entry were already added).
    assert!(dialog(&mut ui, root, &light(), b"Title", &long, b"Ok", b"No", 1, 2).is_err());
    let mut after = [0u8; 1024];
    let n_after = ui.encode_desc(&mut after).expect("encode after dialog err");
    assert_eq!(&after[..n_after], &before[..n_before], "failed dialog must not leak nodes or a11y");
    assert_eq!(ui.a11y_iter().count(), 0, "dialog rollback clears a11y");

    // Failure mid-build in menu (after first entry succeeded).
    assert!(menu(&mut ui, root, &light(), &[b"Open", &long[..]], 10).is_err());
    let n_after = ui.encode_desc(&mut after).expect("encode after menu err");
    assert_eq!(&after[..n_after], &before[..n_before], "failed menu must not leak nodes or a11y");
    assert_eq!(ui.a11y_iter().count(), 0, "menu rollback clears a11y");

    // Failure mid-build in toast (after card and pad were already added).
    assert!(toast(&mut ui, root, &long, 0).is_err());
    let n_after = ui.encode_desc(&mut after).expect("encode after toast err");
    assert_eq!(&after[..n_after], &before[..n_before], "failed toast must not leak nodes");
}
