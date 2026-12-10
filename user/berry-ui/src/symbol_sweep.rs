//! 系统符号覆盖面的钉板（库内测试——要读节点的内部槽位，所以不放 `tests/`）。
//!
//! 界面库自己的模式件画得到的每一个「图标号 × 请求尺寸」、悬浮按钮收得到的每一个图标号，
//! 系统符号包里都得有——没有的话那个图标在真机上一声不响地不画。改了模式件的图标尺寸、或往
//! `pattern::icons` 加了号而没扩包（`tools/gensymbols.py`），这里先红。

use berry_gfx::cmd::Cmd;

use super::*;
use crate::pattern::{self as pat, icons};

/// 在册的系统符号包。
const PACK: &[u8] = include_bytes!("../symbols/BerrySymbols-Regular.bin");

/// 把会画图标的模式件各建一份，图标号把约定域收得到的那些都过一遍；返回全部图标节点的
/// （号, 宽, 高）与全部悬浮按钮的号。
fn build_kit(ui: &mut UiMain) -> (Vec<(u16, i32, i32, u32, u32)>, Vec<u16>) {
    let t = &theme::Tokens::pick(theme::Theme::Light);
    let root = ui.root();
    pat::app_bar(ui, root, t, b"Title", true).unwrap();
    pat::top_bar(ui, root, t, b"Title", &[icons::ADD, icons::SETTINGS, icons::REFRESH]).unwrap();
    pat::step(ui, root, t, 4, 2).unwrap();
    pat::bottom_tabs(ui, root, t, &[pat::NavItem { icon: icons::HOME, label: b"Home" },
                                    pat::NavItem { icon: icons::GRID, label: b"Grid" }], 0).unwrap();
    pat::bottom_tabs_slots(ui, root, &[pat::TabSlot { icon: icons::GLOBE, label: b"Web", selected: true },
                                       pat::TabSlot { icon: icons::STAR, label: b"Star", selected: false }]).unwrap();
    for id in [icons::ADD, icons::BACK, icons::CHECK, icons::REFRESH, icons::HOME, icons::GRID, icons::SETTINGS,
               icons::STAR, icons::TRASH, icons::FLASH, icons::FLIP, icons::GLOBE, icons::STAR_OUTLINE] {
        pat::fab(ui, root, id as u32, b"", 7).unwrap();
        pat::icon_button(ui, root, id as u32, 7).unwrap();
    }
    pat::Refresh::attach(ui, root, t, 7).unwrap();
    ui.layout();
    let mut icon_nodes = Vec::new();
    let mut fab_icons = Vec::new();
    for (idx, slot) in ui.nodes.iter().enumerate() {
        let Some(n) = slot else { continue };
        match &n.props {
            Props::Icon(p) => {
                let b = ui.abs_rect_of(idx);
                icon_nodes.push((p.id, b.x, b.y, b.w as u32, b.h as u32));
            }
            Props::Fab(p) => fab_icons.push(p.icon as u16),
            _ => {}
        }
    }
    (icon_nodes, fab_icons)
}

/// 全部蒙版落笔 `(x, y, w, h, 首字节)`。
fn paint_masks(ui: &mut UiMain) -> Vec<(i32, i32, u32, u32, u8)> {
    ui.wake(0);
    let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 4];
    let mut enc = CommandEncoder::new();
    ui.paint(&mut scr, &mut enc);
    let dl = enc.finish();
    dl.iter()
        .filter_map(|c| match c {
            Cmd::FillMask { mask, x, y, .. } => Some((*x, *y, mask.w, mask.h, mask.rows.first().copied().unwrap_or(0))),
            _ => None,
        })
        .collect()
}

/// 十三枚约定号。
const ALL: [u16; 13] = [
    icons::BACK, icons::CHECK, icons::ADD, icons::REFRESH, icons::HOME, icons::GRID, icons::SETTINGS,
    icons::STAR, icons::TRASH, icons::FLASH, icons::FLIP, icons::GLOBE, icons::STAR_OUTLINE,
];

#[test]
fn every_request_pattern_components_make_is_in_the_pack() {
    let mut ui = UiMain::new(1088, 1920);
    let pack = SymbolPack::parse(PACK).expect("在册的包须合格");
    ui.set_symbol_pack(PACK).unwrap();
    let (icon_nodes, fab_icons) = build_kit(&mut ui);
    assert_eq!(icon_nodes.len(), 11, "图标节点数（应用栏返回 1、顶栏动作 3、步骤点 2、底栏 2、大档页签 2、下拉指示 1）");
    assert_eq!(fab_icons.len(), ALL.len() * 2, "每个约定号各建一个悬浮按钮与一个图标按钮");
    let mut sizes = Vec::new();
    let mut ids = Vec::new();
    for (id, _, _, w, h) in &icon_nodes {
        let cov = pack.coverage(*id, *w, *h).unwrap_or_else(|| panic!("{id:#06x}@{w}×{h}：模式件请求了包里没有的蒙版"));
        assert!(cov.ox + cov.w <= *w && cov.oy + cov.h <= *h, "{id:#06x}@{w}×{h} 墨迹框越出请求方框");
        if !sizes.contains(&(*w, *h)) {
            sizes.push((*w, *h));
        }
        if !ids.contains(id) {
            ids.push(*id);
        }
    }
    for id in &fab_icons {
        pack.coverage(*id, FAB_ICON_PX, FAB_ICON_PX).unwrap_or_else(|| panic!("{id:#06x}：悬浮按钮请求了包里没有的蒙版"));
    }
    // 夹具自证：模式件自定的四档尺寸与它自己会画的七个约定号都在请求面里（改了模式件的尺寸而没扩
    // 包时，上面先红；夹具自己漏建了，这里红）。
    for size in [pat::APP_BAR_BACK, pat::STEP_DOT, pat::REFRESH_IND, pat::ICON_SZ] {
        assert!(sizes.contains(&(size, size)), "模式件的图标档 {size} 不在请求面里 {sizes:?}");
    }
    assert_eq!(FAB_ICON_PX, 24, "悬浮按钮图标档与包的最小一档同值");
    for id in [icons::BACK, icons::CHECK, icons::ADD, icons::REFRESH, icons::HOME, icons::GRID, icons::SETTINGS] {
        assert!(ids.contains(&id), "{id:#06x}：模式件自己会画的号没有被夹具建出来");
    }
}

#[test]
fn pattern_icons_draw_from_the_pack_and_not_without_it() {
    let pack = SymbolPack::parse(PACK).unwrap();
    let mut with = UiMain::new(1088, 1920);
    with.set_symbol_pack(PACK).unwrap();
    let (icon_nodes, fab_icons) = build_kit(&mut with);
    let masks_with = paint_masks(&mut with);
    // 每条落笔都是「包里的墨迹框落在它的节点方框里」：图标节点按各自方框左上平移，悬浮按钮
    // 都贴在原点、圆心居中。叠在别的件底下的节点会被遮挡剔除（应用栏在顶栏下面、底栏与下拉
    // 指示落到视口外），所以不比条数，只比归属。
    let mut icon_boxes = Vec::new();
    for (id, x, y, w, h) in &icon_nodes {
        let cov = pack.coverage(*id, *w, *h).unwrap();
        icon_boxes.push((x + cov.ox as i32, y + cov.oy as i32, cov.w, cov.h, cov.rows[0]));
    }
    let mut fab_boxes = Vec::new();
    for id in &fab_icons {
        let cov = pack.coverage(*id, FAB_ICON_PX, FAB_ICON_PX).unwrap();
        fab_boxes.push((16 + cov.ox as i32, 16 + cov.oy as i32, cov.w, cov.h, cov.rows[0]));
    }
    assert!(masks_with.len() >= fab_icons.len(), "悬浮按钮各画一条（实得 {} 条落笔）", masks_with.len());
    assert!(masks_with.iter().any(|m| icon_boxes.contains(m)), "至少有图标节点的落笔（全被遮挡就测不到这一路）");
    for m in &masks_with {
        assert!(icon_boxes.contains(m) || fab_boxes.contains(m), "落笔 {m:?} 对不上任何一个节点方框里的墨迹框");
    }
    // 悬浮按钮单算：只建悬浮按钮的一棵树里，蒙版落笔的集合恰等于「圆心居中 + 包里的墨迹框」。
    let mut only_fabs = UiMain::new(1088, 1920);
    only_fabs.set_symbol_pack(PACK).unwrap();
    let root = only_fabs.root();
    for id in ALL {
        pat::fab(&mut only_fabs, root, id as u32, b"", 7).unwrap();
        pat::icon_button(&mut only_fabs, root, id as u32, 7).unwrap();
    }
    only_fabs.layout();
    let mut want = Vec::new();
    for id in ALL.iter().chain(ALL.iter()) {
        let cov = pack.coverage(*id, FAB_ICON_PX, FAB_ICON_PX).unwrap();
        want.push((16 + cov.ox as i32, 16 + cov.oy as i32, cov.w, cov.h, cov.rows[0]));
    }
    want.sort();
    let mut got = paint_masks(&mut only_fabs);
    got.sort();
    assert_eq!(got, want, "悬浮按钮的蒙版落笔 = 圆心居中（(56−24)/2 = 16）加包里的墨迹框");

    let mut without = UiMain::new(1088, 1920);
    let (icon_nodes0, fab_icons0) = build_kit(&mut without);
    assert_eq!((icon_nodes0.len(), fab_icons0.len()), (icon_nodes.len(), fab_icons.len()));
    let masks_without = paint_masks(&mut without);
    assert!(masks_without.is_empty(), "没装包：图标节点不画，悬浮按钮退到文字的加号（实得 {} 条蒙版）", masks_without.len());
}
