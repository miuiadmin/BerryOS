//! 逐行装页（`berry_ui::flow::Pager`）：没有滚动容器的页面按量出来的行高分页。
//!
//! 钉住的四件事：行高是量出来的不是声明的；不是末页的页给翻页行留位；页首那一行再高也留；
//! 要建的页号落在末页之后时游标如实报出末页。
//!
//! 纪律：全部断言值级、只用公共 API；字符串字面量限 ASCII（开机日志字形门）。

use berry_gfx::cmd::Color;
use berry_gfx::font::FontSize;
use berry_ui::desc::{ColProps, Props, RectProps, RowProps, TextBuf, TextProps, TextStyle, ViewSpec};
use berry_ui::flow::Pager;
use berry_ui::layout::CrossAlign;
use berry_ui::{NodeId, UiMain, ViewKind};

const BG: Color = Color { r: 0x10, g: 0x20, b: 0x30 };
const GAP: u32 = 10;
const PAGER_H: u32 = 20;

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn rect(h: u32) -> ViewSpec {
    vspec(ViewKind::Rect, Props::Rect(RectProps { bg: BG, w: Some(300), h: Some(h), radius: 0 }))
}

/// 行区：根下的一列，行间缝 [`GAP`]。
fn content(ui: &mut UiMain) -> NodeId {
    let root = ui.root();
    ui.add(
        root,
        vspec(ViewKind::Col, Props::Col(ColProps { gap: GAP, w: Some(400), h: None, cross: CrossAlign::Start })),
    )
    .unwrap()
}

/// 把 `heights` 逐行加进 `col` 并归页：返回 (每行的节点, 每行留没留在要建的那一页, 游标)。
fn place(ui: &mut UiMain, col: NodeId, heights: &[u32], target: usize, avail: u32) -> (Vec<NodeId>, Vec<bool>, Pager) {
    let mut rows = Pager::new(target, avail, PAGER_H);
    let (mut nodes, mut kept) = (Vec::new(), Vec::new());
    for (i, h) in heights.iter().enumerate() {
        let unit = ui.add(col, rect(*h)).unwrap();
        nodes.push(unit);
        kept.push(rows.place(ui, unit, GAP, i + 1 == heights.len()).unwrap());
    }
    (nodes, kept, rows)
}

/// 三个 30 高的行、缝 10、翻页行 20：行区 100 高时前两行在第一页（第二行下面恰好留出翻页行），第三行另起一页。
const THREE: [u32; 3] = [30, 30, 30];

#[test]
fn rows_split_by_measured_height() {
    let mut ui = UiMain::new(400, 800);
    let col = content(&mut ui);
    let (nodes, kept, rows) = place(&mut ui, col, &THREE, 0, 100);
    assert_eq!(kept, [true, true, false]);
    assert_eq!(rows.next_first(), Some(2), "the third row opens the next page");
    assert_eq!(rows.last_page(), 1);
    assert_eq!((rows.avail(), Pager::new(3, 100, PAGER_H).avail()), (100, 100));
    // The kept rows are laid out one under the other; the third is gone from the tree.
    ui.layout();
    let c = ui.bounds(col).unwrap();
    let r0 = ui.bounds(nodes[0]).unwrap();
    let r1 = ui.bounds(nodes[1]).unwrap();
    assert_eq!((r0.y - c.y, r0.h), (0, 30));
    assert_eq!((r1.y - r0.y, r1.h), (40, 30), "the second row follows the first across the gap");
    assert!(ui.bounds(nodes[2]).is_err(), "a row of another page is removed, not merely hidden");
}

#[test]
fn a_later_page_keeps_only_its_own_rows() {
    let mut ui = UiMain::new(400, 800);
    let col = content(&mut ui);
    let (nodes, kept, rows) = place(&mut ui, col, &THREE, 1, 100);
    assert_eq!(kept, [false, false, true]);
    assert_eq!(rows.next_first(), None, "the last page has no next page");
    assert_eq!(rows.last_page(), 1);
    ui.layout();
    let c = ui.bounds(col).unwrap();
    let r2 = ui.bounds(nodes[2]).unwrap();
    assert_eq!((r2.y - c.y, r2.h), (0, 30), "the kept row sits at the top of the row region");
    assert_eq!(ui.bounds(col).unwrap().h, 30, "the column closes up over the removed rows");
    assert!(nodes[..2].iter().all(|n| ui.bounds(*n).is_err()));
}

/// 翻页行留位：末行之前的一行放得下、却给翻页行留不出位置时，它去下一页——那一页才是末页。
#[test]
fn a_page_with_more_rows_reserves_the_pager_row() {
    let mut ui = UiMain::new(400, 800);
    let col = content(&mut ui);
    // 100 高：两行都放得下，第二行是末行，不必留翻页行。
    let (_, kept, rows) = place(&mut ui, col, &THREE[..2], 0, 100);
    assert_eq!((kept.as_slice(), rows.next_first(), rows.last_page()), ((&[true, true][..]) as &[bool], None, 0));
    // 65 高：第二行底边 70 越界，另起一页（一棵新树——同一列里前一场的行还在）。
    let mut ui = UiMain::new(400, 800);
    let col = content(&mut ui);
    let (nodes, kept, rows) = place(&mut ui, col, &THREE[..2], 0, 65);
    assert_eq!(kept, [true, false]);
    assert_eq!((rows.next_first(), rows.last_page()), (Some(1), 1));
    assert!(ui.bounds(nodes[1]).is_err());
    let mut ui = UiMain::new(400, 800);
    let col = content(&mut ui);
    let (nodes, kept, rows) = place(&mut ui, col, &THREE[..2], 1, 65);
    assert_eq!(kept, [false, true]);
    assert_eq!((rows.next_first(), rows.last_page()), (None, 1));
    ui.layout();
    let c = ui.bounds(col).unwrap();
    assert_eq!(ui.bounds(nodes[1]).unwrap().y - c.y, 0);
}

/// 页首那一行再高也留：行区 100、第一行 200——不把它推成一页一行还放不下的死局。
#[test]
fn a_tall_first_row_stays() {
    let mut ui = UiMain::new(400, 800);
    let col = content(&mut ui);
    let (nodes, kept, rows) = place(&mut ui, col, &[200, 30], 0, 100);
    assert_eq!(kept, [true, false]);
    assert_eq!((rows.next_first(), rows.last_page()), (Some(1), 1));
    ui.layout();
    assert_eq!(ui.bounds(nodes[0]).unwrap().h, 200, "kept as built, the page bottom crops it");
    let (_, kept, rows) = place(&mut ui, col, &[200, 30], 1, 100);
    assert_eq!(kept, [false, true]);
    assert_eq!(rows.next_first(), None);
}

#[test]
fn a_page_past_the_end_reports_the_last_page() {
    let mut ui = UiMain::new(400, 800);
    let col = content(&mut ui);
    let fresh = Pager::new(5, 100, PAGER_H);
    assert_eq!((fresh.next_first(), fresh.last_page()), (None, 0), "before any row the last page is page 0");
    let (nodes, kept, rows) = place(&mut ui, col, &THREE, 5, 100);
    assert_eq!(kept, [false, false, false]);
    assert_eq!((rows.next_first(), rows.last_page()), (None, 1), "nothing follows page 5; the rows end on page 1");
    assert!(nodes.iter().all(|n| ui.bounds(*n).is_err()));
    ui.layout();
    assert_eq!(ui.bounds(col).unwrap().h, 0, "an empty column measures zero");
}

/// 行高是量出来的：一行是没给高的 Row，高来自它里头的件。
fn row_of_44(ui: &mut UiMain, col: NodeId) -> NodeId {
    let unit = ui.add(col, vspec(ViewKind::Row, Props::Row(RowProps { gap: 0, w: None, h: None, cross: CrossAlign::Center }))).unwrap();
    ui.add(unit, rect(44)).unwrap();
    unit
}

#[test]
fn the_height_is_measured_through_containers() {
    // 行区 130：两行 44 高的行放得下（第二行是末行，底边 98）。
    let mut ui = UiMain::new(400, 800);
    let col = content(&mut ui);
    let mut rows = Pager::new(0, 130, PAGER_H);
    let mut nodes = Vec::new();
    for i in 0..2 {
        let unit = row_of_44(&mut ui, col);
        nodes.push(unit);
        rows.place(&mut ui, unit, GAP, i == 1).unwrap();
    }
    ui.layout();
    let r0 = ui.bounds(nodes[0]).unwrap();
    let r1 = ui.bounds(nodes[1]).unwrap();
    assert_eq!((r0.h, r0.y), (44, ui.bounds(col).unwrap().y));
    assert_eq!(r1.y - r0.y, 54, "the second row starts 44 + the gap below the first");
    assert_eq!((rows.next_first(), rows.last_page()), (None, 0));
    // 行区 50：第二行底边 98 越界，另起一页；第一行在页首，照留。
    let mut ui = UiMain::new(400, 800);
    let col = content(&mut ui);
    let mut rows = Pager::new(0, 50, PAGER_H);
    let mut nodes = Vec::new();
    for i in 0..2 {
        let unit = row_of_44(&mut ui, col);
        nodes.push(unit);
        rows.place(&mut ui, unit, GAP, i == 1).unwrap();
    }
    assert_eq!((rows.next_first(), rows.last_page()), (Some(1), 1));
    assert!(ui.bounds(nodes[0]).is_ok() && ui.bounds(nodes[1]).is_err());
}

/// 翻页行按给足的高留位：不是末页的页，留下的行之后补上「一行缝加翻页行」不出行区——照设置的翻页行那样
/// 在留下的行后面补一行定高的翻页行，量它的底边。翻页行给得高（字大）时，多出来的那一行让到下一页。
#[test]
fn the_reserved_pager_row_ends_inside_the_region() {
    const ROWS_AVAIL: u32 = 300;
    // 五行 40、缝 10、翻页行 20、行区 300：末行不必给翻页行留位——五行全留在第一页，这一页成了末页。
    let mut ui = UiMain::new(400, 800);
    let col = content(&mut ui);
    let (_, kept, rows) = place(&mut ui, col, &[40, 40, 40, 40, 40], 0, ROWS_AVAIL);
    assert_eq!(kept, [true, true, true, true, true]);
    assert_eq!(rows.pager_h(), PAGER_H);
    // 这成了末页（后面没有行），不出翻页行。
    assert_eq!(rows.next_first(), None);
    let pager = ui
        .add(col, vspec(ViewKind::Rect, Props::Rect(RectProps { bg: BG, w: Some(300), h: Some(PAGER_H), radius: 0 })))
        .unwrap();
    ui.layout();
    let c = ui.bounds(col).unwrap();
    let p = ui.bounds(pager).unwrap();
    let pager_bottom = (p.y + p.h - c.y) as u32;
    assert_eq!(pager_bottom, 5 * 50 + PAGER_H, "five rows, five gaps, then the pager row");
    assert!(pager_bottom <= rows.avail());
    // 翻页行高过留下的余量时，行让位：行区 300、翻页行 200——第二行之后正好放得下翻页行
    // （90 + 10 + 200 = 300），第三行起去下一页。
    let mut ui = UiMain::new(400, 800);
    let col = content(&mut ui);
    let mut rows = Pager::new(0, ROWS_AVAIL, 200);
    let (mut kept, mut nodes) = (Vec::new(), Vec::new());
    for i in 0..4 {
        let unit = ui.add(col, rect(40)).unwrap();
        nodes.push(unit);
        kept.push(rows.place(&mut ui, unit, GAP, i == 3).unwrap());
    }
    assert_eq!(kept, [true, true, false, false]);
    assert_eq!((rows.next_first(), rows.last_page()), (Some(2), 1));
    ui.layout();
    assert!(nodes[2..].iter().all(|n| ui.bounds(*n).is_err()));
}

/// 量一行的高（应用的翻页行、标题行这样量——字随字号比例长，不能拿按钮的高估）：直接挂在根下面的行会被
/// 拉成整幅高，量出来是帧的高；放进一枚定尺寸的容器里，行照自然高。摘掉容器之后，页里原有节点的界不变。
#[test]
fn a_row_under_the_root_stretches_to_the_frame() {
    let natural = |ui: &mut UiMain, parent: NodeId| -> NodeId {
        let r = ui.add(parent, vspec(ViewKind::Row, Props::Row(RowProps { gap: 0, w: None, h: None, cross: CrossAlign::Start }))).unwrap();
        ui.add(
            r,
            vspec(
                ViewKind::Text,
                Props::Text(TextProps { style: TextStyle::new(BG, FontSize::S32x48), text: TextBuf::new(b"0/0").unwrap() }),
            ),
        )
        .unwrap();
        r
    };
    let holder_spec = vspec(ViewKind::Col, Props::Col(ColProps { gap: 0, w: Some(1), h: Some(1), cross: CrossAlign::Start }));
    let mut ui = UiMain::new(400, 800);
    let root = ui.root();
    let page = content(&mut ui);
    let kept = ui.add(page, rect(40)).unwrap();
    ui.layout();
    let before = ui.bounds(kept).unwrap();
    let bare = natural(&mut ui, root);
    ui.layout();
    assert_eq!(ui.bounds(bare).unwrap().h, 800, "a bare row under the root takes the whole frame height");
    ui.remove(bare).unwrap();
    let holder = ui.add(root, holder_spec).unwrap();
    let probed = natural(&mut ui, holder);
    ui.layout();
    assert_eq!(ui.bounds(probed).unwrap().h, 48, "inside a fixed-size holder the row keeps its natural height");
    ui.remove(holder).unwrap();
    ui.layout();
    let after = ui.bounds(kept).unwrap();
    assert_eq!((after.x, after.y, after.w, after.h), (before.x, before.y, before.w, before.h), "the page is untouched");
    assert!(ui.bounds(probed).is_err() && ui.bounds(holder).is_err(), "the probe and its holder are gone");
}
