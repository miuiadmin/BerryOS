//! 组件包 `berry_ui::shell` 的宿主测试。
//!
//! 覆盖：
//! 1. 页面骨架的设备档矩阵（三键大档、三键紧凑档、无系统栏紧凑档、带左右安全区的大档 × 亮暗两档）：
//!    页面底色铺到物理四边，顶栏背景上铺到屏幕顶沿、底栏背景下铺到屏幕底沿，栏里的按钮与标题落在
//!    安全区之内，内容锚夹在两栏之间并让开左右安全区，悬浮按钮落在底栏之上，着墨建议随底色翻。
//! 2. 顶栏两种标题落位：标题居左；标题居中（带副标题、返回键与动作位时仍居中，换字后重新居中）。
//! 3. 页签栏的点击归属与换选中；悬浮胶囊底栏的落位与四周留白命中透明；贴底工具条。
//! 4. 列表行、开关、页签条、对话框、提示条、搜索框与它们的读屏角色。
//! 5. 拒面：动作位越帽、页签数越界、选中下标越界。
//! 6. 根的内容落位：安全区交给界面库之后，根的子默认落在安全区之内（没重排的旧页面一行不改就对了），
//!    登记了铺到边的子拿整幅；内容视口与整幅是两个读数；安全区全零时与原先逐值相同。
//!
//! 纪律：全部断言值级、只用公共 API；字符串字面量限 ASCII（开机日志字形门）。

use berry_gfx::cmd::Color;
use berry_guiproto::{PHASE_DOWN, PHASE_UP};
use berry_ui::desc::{
    ColProps, Msg, ProgressStyle, Props, RectProps, ViewKind, ViewSpec,
};
use berry_ui::hit::PtrEvent;
use berry_ui::Density;
use berry_ui::layout::CrossAlign;
use berry_ui::pattern::{self, icons};
use berry_ui::shell::{
    badge, bottom_app_bar, chip, dialog, divider, floating_tab_bar, list_item, navigation_bar, progress,
    scaffold, search_bar, snackbar, snackbar_expired, switch, tabs, top_app_bar, Action, BottomBar,
    BottomBarSpec, DialogSpec, FabSpec, ListItemSpec, ScaffoldSpec, SearchBarSpec, TabItem,
    TopAppBarSpec, Trailing, ACTIONS_MAX, BAR_PAD_VP, BOTTOM_BAR_VP, FAB_MARGIN_VP,
    FLOATING_BAR_MARGIN_BOT_VP, FLOATING_BAR_MARGIN_X_VP, LIST_ITEM_VP, SNACKBAR_MARGIN_VP, SNACKBAR_TTL_NS,
    TABS_MAX,
    TOP_APP_BAR_VP,
};
use berry_ui::theme::{Theme, Tokens, BG_PAGE, BRAND};
use berry_ui::damage::RectI;
use berry_ui::{Insets, NodeId, UiError, UiMain, BLEED_MAX, ROLE_BUTTON, ROLE_LIST_ITEM, ROLE_TEXT, ROLE_TOGGLE};

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn fill(bg: Color) -> ViewSpec {
    vspec(ViewKind::Rect, Props::Rect(RectProps { bg, w: None, h: None, radius: 0 }))
}

fn column() -> ViewSpec {
    vspec(ViewKind::Col, Props::Col(ColProps { gap: 0, w: None, h: None, cross: CrossAlign::Stretch }))
}

fn click_at(ui: &mut UiMain, x: u32, y: u32) -> Option<NodeId> {
    ui.push_pointer(PtrEvent::from_wire(PHASE_DOWN, 1, x, y, 1_000_000, 1, 500)).unwrap();
    let _ = ui.pump_input(0);
    ui.push_pointer(PtrEvent::from_wire(PHASE_UP, 1, x, y, 20_000_000, 0, 0)).unwrap();
    let m = ui.pump_input(0);
    let hit = m.iter().find_map(|m| match *m {
        Msg::Click { node } => Some(node),
        _ => None,
    });
    hit
}

fn role_of(ui: &UiMain, node: NodeId) -> Option<u8> {
    ui.a11y_iter().find(|e| e.node == node).map(|e| e.role)
}

fn b(ui: &UiMain, node: NodeId) -> RectI {
    ui.bounds(node).unwrap()
}

fn center(r: RectI) -> (u32, u32) {
    ((r.x + r.w / 2).max(0) as u32, (r.y + r.h / 2).max(0) as u32)
}

fn click_center(ui: &mut UiMain, node: NodeId) -> Option<NodeId> {
    let (x, y) = center(b(ui, node));
    click_at(ui, x, y)
}

const THREE_KEY_BIG: Insets = Insets { top: 117, right: 0, bottom: 135, left: 0, hinge: None };
const THREE_KEY_COMPACT: Insets = Insets { top: 44, right: 0, bottom: 44, left: 0, hinge: None };

fn actions() -> [Action<'static>; 2] {
    [
        Action { icon: icons::STAR, label: b"star", on_tap: 11 },
        Action { icon: icons::GLOBE, label: b"globe", on_tap: 12 },
    ]
}

fn tabs_items() -> [TabItem<'static>; 3] {
    [
        TabItem { icon: icons::HOME, label: b"Home" },
        TabItem { icon: icons::GRID, label: b"Grid" },
        TabItem { icon: icons::SETTINGS, label: b"Set" },
    ]
}

// ---------- 1. 页面骨架矩阵 ----------

#[test]
fn scaffold_matrix_reaches_physical_edges_and_keeps_controls_inside_safe_area() {
    let acts = actions();
    let items = tabs_items();
    let cases: [(u32, u32, u32, Insets); 4] = [
        (1088, 1920, 3, THREE_KEY_BIG),
        (800, 600, 1, THREE_KEY_COMPACT),
        (800, 600, 1, Insets::ZERO),
        (1088, 1920, 3, Insets { top: 117, right: 40, bottom: 135, left: 40, hinge: None }),
    ];
    for (vw, vh, d, ins) in cases {
        for theme in [Theme::Light, Theme::Dark] {
            let mut ui = UiMain::new(vw, vh);
            ui.set_density(Density::from_int(d));
            ui.set_insets(ins);
            ui.set_theme_mode(theme);
            let t = Tokens::pick(theme);
            let bar = BOTTOM_BAR_VP * d;
            let top_bar = TOP_APP_BAR_VP * d;
            let spec = ScaffoldSpec {
                top: Some(TopAppBarSpec::new(b"Title").back(1).actions(&acts)),
                bottom: BottomBarSpec::Tabs { items: &items, active: 1, floating: false, bg: None },
                fab: Some(FabSpec { icon: icons::ADD, label: b"", on_tap: 12 }),
                bg: None,
            };
            let root = ui.root();
            let sc = scaffold(&mut ui, root, &t, &spec).unwrap();
            let _content_fill = ui.add(sc.content, fill(t.brand)).unwrap();
            ui.layout();

            // 页面底色铺到物理四边。
            assert_eq!(b(&ui, sc.bg), RectI::new(0, 0, vw as i32, vh as i32));
            // 顶栏背景自屏幕顶沿铺到栏底，标题、返回键与动作位落在顶部安全区之下。
            let top = sc.top.unwrap();
            assert_eq!(b(&ui, top.frame), RectI::new(0, 0, vw as i32, (ins.top + top_bar) as i32));
            assert_eq!(b(&ui, top.bg), b(&ui, top.frame));
            for n in [top.title, top.back.unwrap(), top.actions[0].unwrap(), top.actions[1].unwrap()] {
                let r = b(&ui, n);
                assert!(r.y >= ins.top as i32, "top bar control above the status inset: {:?}", r);
                assert!(r.y + r.h <= (ins.top + top_bar) as i32, "top bar control below the bar: {:?}", r);
                assert!(r.x >= 0 && r.x + r.w <= vw as i32, "top bar control off screen: {:?}", r);
            }
            // 贴底页签栏的背景下铺到屏幕底沿，图标与小字在底部安全区之上。
            let nb = match sc.bottom {
                BottomBar::Tabs(nb) => nb,
                _ => panic!("expected tabs"),
            };
            assert_eq!(
                b(&ui, nb.frame),
                RectI::new(0, (vh - ins.bottom - bar) as i32, vw as i32, (ins.bottom + bar) as i32)
            );
            for i in 0..nb.n {
                for n in [nb.cell_icon(i).unwrap(), nb.cell_label(i).unwrap()] {
                    let r = b(&ui, n);
                    assert!(r.y + r.h <= (vh - ins.bottom) as i32, "tab control inside the nav inset: {:?}", r);
                    assert!(r.y >= (vh - ins.bottom - bar) as i32, "tab control above the bar: {:?}", r);
                }
            }
            // 内容锚夹在两栏之间并让开左右安全区（量锚本身——光秃秃的矩形子没有内在高）。
            let c = b(&ui, sc.content);
            assert_eq!(
                c,
                RectI::new(
                    ins.left as i32,
                    (ins.top + top_bar) as i32,
                    (vw - ins.left - ins.right) as i32,
                    (vh - ins.top - top_bar - ins.bottom - bar) as i32
                )
            );
            // 悬浮按钮落在底栏之上、右安全区之内，离右边与下边各留一档。
            let f = b(&ui, sc.fab.unwrap());
            assert_eq!(f.x + f.w, (vw - ins.right - FAB_MARGIN_VP as u32 * d) as i32, "fab right margin");
            assert!(f.y + f.h <= (vh - ins.bottom - bar) as i32, "fab inside the bottom bar: {:?}", f);
            assert!(!sc.floating);
            // 着墨建议：亮档页面底色用深墨，暗档用浅墨。
            assert_eq!(sc.ink.status_light_ink, theme == Theme::Dark);
            assert_eq!(sc.ink.nav_light_ink, theme == Theme::Dark);
            // 读屏角色。
            assert_eq!(role_of(&ui, top.back.unwrap()), Some(ROLE_BUTTON));
            assert_eq!(role_of(&ui, top.actions[0].unwrap()), Some(ROLE_BUTTON));
            assert_eq!(role_of(&ui, nb.cell_label(0).unwrap()), Some(ROLE_BUTTON));
        }
    }
}

#[test]
fn scaffold_without_top_bar_pads_the_safe_area_and_bottom_actions_sit_above_the_inset() {
    let acts = actions();
    let (vw, vh, d) = (1088u32, 1920u32, 3u32);
    let mut ui = UiMain::new(vw, vh);
    ui.set_density(Density::from_int(d));
    ui.set_insets(THREE_KEY_BIG);
    let t = Tokens::pick(Theme::Light);
    let spec = ScaffoldSpec {
        top: None,
        bottom: BottomBarSpec::Actions { actions: &acts, bg: Some(t.bg_comp) },
        fab: None,
        bg: None,
    };
    let root = ui.root();
    let sc = scaffold(&mut ui, root, &t, &spec).unwrap();
    let _content_fill = ui.add(sc.content, fill(t.brand)).unwrap();
    ui.layout();
    let bar = BOTTOM_BAR_VP * d;
    assert_eq!(b(&ui, sc.bg), RectI::new(0, 0, vw as i32, vh as i32));
    // 没有顶栏：内容从顶部安全区之下开始，背景仍是页面底色。
    assert_eq!(b(&ui, sc.content), RectI::new(0, 117, vw as i32, (vh - 117 - 135 - bar) as i32));
    let bab = match sc.bottom {
        BottomBar::Actions(bab) => bab,
        _ => panic!("expected actions"),
    };
    assert_eq!(b(&ui, bab.frame), RectI::new(0, (vh - 135 - bar) as i32, vw as i32, (135 + bar) as i32));
    for n in bab.actions.into_iter().flatten() {
        let r = b(&ui, n);
        assert!(r.y >= (vh - 135 - bar) as i32 && r.y + r.h <= (vh - 135) as i32, "action off its band: {:?}", r);
        assert_eq!(role_of(&ui, n), Some(ROLE_BUTTON));
    }
    assert_eq!(bab.bg_color, t.bg_comp);
    assert_eq!(sc.bottom.height(), 135 + bar);
    assert_eq!(sc.bottom.bg_color(), Some(t.bg_comp));
    // 底栏是自定义的浅底色时，导航带用深墨。
    assert!(!sc.ink.nav_light_ink);

    // 什么栏都没有：内容让开上下安全区。
    let mut ui2 = UiMain::new(vw, vh);
    ui2.set_density(Density::from_int(d));
    ui2.set_insets(THREE_KEY_BIG);
    let root = ui2.root();
    let sc2 = scaffold(&mut ui2, root, &t, &ScaffoldSpec::default()).unwrap();
    ui2.layout();
    assert_eq!(b(&ui2, sc2.content), RectI::new(0, 117, vw as i32, (vh - 117 - 135) as i32));
    assert!(matches!(sc2.bottom, BottomBar::None));
    assert_eq!(sc2.bottom.height(), 0);
    assert_eq!(sc2.bottom.bg_color(), None);
}

// ---------- 2. 顶栏两种标题落位 ----------

#[test]
fn top_app_bar_leading_and_centered_titles() {
    let acts = actions();
    let (vw, d) = (1088u32, 3u32);
    let mut ui = UiMain::new(vw, 1920);
    ui.set_density(Density::from_int(d));
    ui.set_insets(THREE_KEY_BIG);
    let t = Tokens::pick(Theme::Light);

    // 标题居左：标题紧跟返回键，末一个动作位贴右留白。
    let root = ui.root();
    let lead = top_app_bar(&mut ui, root, &t, &TopAppBarSpec::new(b"Files").back(1).actions(&acts)).unwrap();
    // 直接挂在根上的栏自己处理安全区：登记铺到边拿整幅（在骨架里用时骨架已登记）。
    ui.set_bleed(lead.frame, true).unwrap();
    ui.layout();
    let back = b(&ui, lead.back.unwrap());
    let title = b(&ui, lead.title);
    let last = b(&ui, lead.actions[1].unwrap());
    assert!(title.x >= back.x + back.w, "leading title must follow the back button");
    assert_eq!(last.x + last.w, (vw - BAR_PAD_VP * d) as i32);
    assert_eq!(lead.height, 117 + TOP_APP_BAR_VP * d);
    assert_eq!(lead.bar_height, TOP_APP_BAR_VP * d);
    assert!(lead.subtitle.is_none() && lead.divider.is_none());

    // 标题居中：带副标题、返回键与两个动作位时仍在栏的水平正中；副标题在标题正下方。
    let root = ui.root();
    let mid = top_app_bar(
        &mut ui,
        root,
        &t,
        &TopAppBarSpec::new(b"Inbox").back(2).subtitle(b"3 unread").centered().actions(&acts).divided(),
    )
    .unwrap();
    ui.set_bleed(mid.frame, true).unwrap();
    ui.layout();
    let title = b(&ui, mid.title);
    let sub = b(&ui, mid.subtitle.unwrap());
    assert!((2 * (title.x + title.w / 2) - vw as i32).abs() <= 2, "title not centered: {:?}", title);
    assert!((2 * (sub.x + sub.w / 2) - vw as i32).abs() <= 2, "subtitle not centered: {:?}", sub);
    assert_eq!(sub.y, title.y + title.h + (4 * d) as i32);
    assert!(title.y >= 117 && sub.y + sub.h <= 117 + mid.bar_height as i32);
    assert_eq!(mid.bar_height, (TOP_APP_BAR_VP + 20) * d);
    let dv = b(&ui, mid.divider.unwrap());
    assert_eq!(dv.y + dv.h, mid.height as i32, "divider sits on the bar bottom edge");
    assert!(dv.h >= 1);

    // 换一个更长的标题后重新居中。
    mid.set_title(&mut ui, b"Shared with me").unwrap();
    ui.layout();
    let title = b(&ui, mid.title);
    assert!((2 * (title.x + title.w / 2) - vw as i32).abs() <= 2, "title not re-centered: {:?}", title);
    assert_eq!(role_of(&ui, mid.title), Some(ROLE_TEXT));
    assert!(mid.hit_back(mid.back.unwrap()));
    assert!(!mid.hit_back(mid.title));
    assert_eq!(mid.action_index(mid.actions[1].unwrap()), Some(1));
    assert_eq!(mid.action_index(mid.title), None);
}

// ---------- 3. 页签栏、悬浮胶囊与工具条 ----------

#[test]
fn navigation_bar_maps_clicks_to_destinations_and_switches_active() {
    let items = tabs_items();
    let mut ui = UiMain::new(1088, 1920);
    ui.set_density(Density::THREE);
    ui.set_insets(THREE_KEY_BIG);
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let mut nb = navigation_bar(&mut ui, root, &t, &items, 0, None).unwrap();
    // 直接挂在根上的栏自己登记铺到边拿整幅（挂在页面骨架里时由骨架铺）。
    ui.set_bleed(nb.frame, true).unwrap();
    ui.layout();
    assert_eq!(nb.height, (BOTTOM_BAR_VP + 45) * 3);
    let nf = b(&ui, nb.frame);
    assert_eq!((nf.x, nf.y + nf.h, nf.w), (0, 1920, 1088), "the bar sits on the physical bottom edge");
    let hit = click_center(&mut ui, nb.cell_icon(2).unwrap());
    assert_eq!(nb.hit(hit.unwrap()), Some(2), "a tap on the icon is a tap on that destination");
    let hit = click_center(&mut ui, nb.cell_label(1).unwrap());
    assert_eq!(nb.hit(hit.unwrap()), Some(1), "a tap on the label is a tap on that destination");
    assert!(nb.set_active(&mut ui, 2));
    assert_eq!(nb.active, 2);
    assert!(!nb.set_active(&mut ui, 2), "same destination is a no-op");
    assert!(!nb.set_active(&mut ui, nb.n), "out of range is a no-op");
    assert_eq!(nb.active, 2);
    assert_eq!(nb.hit(root), None);
}

#[test]
fn floating_tab_bar_margins_pass_taps_through_and_bottom_app_bar_aligns_actions() {
    let acts = actions();
    let items = tabs_items();
    let (vw, vh, d) = (1088u32, 1920u32, 3u32);
    let ins = Insets { top: 117, right: 40, bottom: 135, left: 40, hinge: None };
    let mut ui = UiMain::new(vw, vh);
    ui.set_density(Density::from_int(d));
    ui.set_insets(ins);
    let t = Tokens::pick(Theme::Light);
    let spec = ScaffoldSpec {
        top: None,
        bottom: BottomBarSpec::Tabs { items: &items, active: 0, floating: true, bg: None },
        fab: None,
        bg: None,
    };
    let root = ui.root();
    let sc = scaffold(&mut ui, root, &t, &spec).unwrap();
    let _content_fill = ui.add(sc.content, fill(t.brand)).unwrap();
    ui.layout();
    assert!(sc.floating);
    let nb = match sc.bottom {
        BottomBar::Tabs(nb) => nb,
        _ => panic!("expected tabs"),
    };
    assert!(nb.floating);
    let pill = b(&ui, nb.frame);
    assert_eq!(pill.x, (ins.left + FLOATING_BAR_MARGIN_X_VP * d) as i32);
    assert_eq!(pill.x + pill.w, (vw - ins.right - FLOATING_BAR_MARGIN_X_VP * d) as i32);
    assert_eq!(pill.y + pill.h, (vh - ins.bottom - FLOATING_BAR_MARGIN_BOT_VP * d) as i32);
    // 悬浮形态下主列底端不留空：内容一直铺到屏幕底沿（从胶囊与导航带下面穿过，滚动内容自己给末尾留出安全区）。
    let c = b(&ui, sc.content);
    assert_eq!(c.y + c.h, vh as i32);
    // 胶囊左侧留白里的点击穿到下面的内容，胶囊里的点击归页签。
    let (my, _) = center(pill);
    let probe = (ins.left + FLOATING_BAR_MARGIN_X_VP * d / 2, my);
    assert_eq!(ui.node_at(probe.0, probe.1), Some(sc.content), "the margin around the pill must pass taps through");
    let hit = click_center(&mut ui, nb.cell_icon(0).unwrap());
    assert_eq!(nb.hit(hit.unwrap()), Some(0));
    // 悬浮形态的着墨建议：导航带背后露出的是页面底色。
    assert!(!sc.ink.nav_light_ink);
    assert!(sc.bottom.bg_color().is_some());

    // 贴底工具条：动作位靠左，行高与贴底页签栏相同，动作位落在底部安全区之上。
    let mut ui2 = UiMain::new(vw, vh);
    ui2.set_density(Density::from_int(d));
    ui2.set_insets(THREE_KEY_BIG);
    let root = ui2.root();
    let bab = bottom_app_bar(&mut ui2, root, &t, &acts, None).unwrap();
    ui2.set_bleed(bab.frame, true).unwrap();
    ui2.layout();
    assert_eq!(
        b(&ui2, bab.frame),
        RectI::new(0, (vh - 135 - BOTTOM_BAR_VP * d) as i32, vw as i32, (135 + BOTTOM_BAR_VP * d) as i32)
    );
    let first = b(&ui2, bab.actions[0].unwrap());
    assert_eq!(first.x, (BAR_PAD_VP * d) as i32);
    assert!(first.y >= (vh - 135 - BOTTOM_BAR_VP * d) as i32 && first.y + first.h <= (vh - 135) as i32);
    assert_eq!(bab.action_index(bab.actions[1].unwrap()), Some(1));
    assert_eq!(bab.action_index(root), None);

    // 不带安全区、单独建的悬浮胶囊：高就是内容行的高，不吃底部安全区。
    let mut ui3 = UiMain::new(800, 600);
    ui3.set_density(Density::ONE);
    let root = ui3.root();
    let alone = floating_tab_bar(&mut ui3, root, &t, &items, 1, None).unwrap();
    ui3.layout();
    assert_eq!(alone.height, BOTTOM_BAR_VP);
    assert_eq!(alone.active, 1);
    assert!(alone.floating);
    // 挂在根上的悬浮胶囊自己落在底沿之上、离左右各留边距；贴底形态则压着底沿。
    assert_eq!(
        b(&ui3, alone.frame),
        RectI::new(
            FLOATING_BAR_MARGIN_X_VP as i32,
            (600 - FLOATING_BAR_MARGIN_BOT_VP - BOTTOM_BAR_VP) as i32,
            (800 - 2 * FLOATING_BAR_MARGIN_X_VP) as i32,
            BOTTOM_BAR_VP as i32
        )
    );
}

// ---------- 4. 列表行、开关、页签条、对话框、提示条、搜索框 ----------

#[test]
fn list_item_switch_tabs_and_small_widgets_carry_roles_and_geometry() {
    let d = 3u32;
    let mut ui = UiMain::new(1088, 1920);
    ui.set_density(Density::from_int(d));
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let host = ui.add(root, column()).unwrap();
    let item = list_item(
        &mut ui,
        host,
        &t,
        &ListItemSpec::new(b"Alice")
            .subtitle(b"mobile")
            .leading(icons::STAR)
            .trailing(Trailing::Switch { checked: true, on_change: 7 }),
    )
    .unwrap();
    let plain = list_item(&mut ui, host, &t, &ListItemSpec::new(b"Bob")).unwrap();
    let with_badge = list_item(
        &mut ui,
        host,
        &t,
        &ListItemSpec::new(b"Carol").trailing(Trailing::Badge(3)),
    )
    .unwrap();
    let sw = switch(&mut ui, host, b"Wi-Fi", false, 8).unwrap();
    let mut tb = tabs(&mut ui, host, &t, &[b"All", b"Favorites"], 0).unwrap();
    let ch = chip(&mut ui, host, b"work", true, 9).unwrap();
    let bd = badge(&mut ui, host, 3).unwrap();
    let pg = progress(&mut ui, host, 500, ProgressStyle::Linear).unwrap();
    let dv = divider(&mut ui, host).unwrap();
    ui.layout();
    assert_eq!(b(&ui, item.node).h, (LIST_ITEM_VP * d) as i32);
    assert_eq!(b(&ui, plain.node).h, (LIST_ITEM_VP * d) as i32);
    assert_eq!(b(&ui, with_badge.node).h, (LIST_ITEM_VP * d) as i32);
    assert!(with_badge.badge.is_some() && with_badge.trailing.is_none());
    let row = b(&ui, item.node);
    let swb = b(&ui, item.trailing.unwrap());
    assert!(swb.x + swb.w <= row.x + row.w - (BAR_PAD_VP * d) as i32, "trailing switch inside the row padding");
    let title = b(&ui, item.title);
    assert!(title.x >= (BAR_PAD_VP + 24 + 8) as i32 * d as i32, "title starts after the leading icon");
    assert!(item.contains(item.title) && item.contains(item.leading.unwrap()) && item.contains(item.trailing.unwrap()));
    assert!(!item.contains(plain.title));
    item.set_title(&mut ui, b"Alicia").unwrap();
    assert!(item.set_subtitle(&mut ui, b"desk").is_ok());
    assert!(plain.set_subtitle(&mut ui, b"x").is_err(), "no subtitle node to write");
    assert_eq!(role_of(&ui, item.node), Some(ROLE_LIST_ITEM));
    assert_eq!(role_of(&ui, item.trailing.unwrap()), Some(ROLE_TOGGLE));
    assert_eq!(role_of(&ui, sw), Some(ROLE_TOGGLE));
    assert_eq!(role_of(&ui, ch), Some(ROLE_BUTTON));
    assert_eq!(role_of(&ui, bd), Some(ROLE_TEXT));
    assert_eq!(role_of(&ui, pg), Some(ROLE_TEXT));
    for n in [sw, ch, bd, pg, dv] {
        assert!(ui.bounds(n).is_ok());
    }
    let hit = click_center(&mut ui, tb.cell_label(1).unwrap());
    assert_eq!(tb.hit(hit.unwrap()), Some(1));
    assert!(!tb.set_active(&mut ui, 0));
    assert!(tb.set_active(&mut ui, 1));
    assert_eq!(tb.active, 1);
    assert_eq!(b(&ui, tb.frame).h, (BOTTOM_BAR_VP * d) as i32);
}

#[test]
fn dialog_snackbar_and_search_bar() {
    let (vw, vh, d) = (1088u32, 1920u32, 3u32);
    let mut ui = UiMain::new(vw, vh);
    ui.set_density(Density::from_int(d));
    ui.set_insets(THREE_KEY_BIG);
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let spec = ScaffoldSpec {
        top: Some(TopAppBarSpec::new(b"Notes")),
        bottom: BottomBarSpec::None,
        fab: None,
        bg: None,
    };
    let sc = scaffold(&mut ui, root, &t, &spec).unwrap();
    let dg = dialog(
        &mut ui,
        sc.frame,
        &t,
        &DialogSpec {
            title: b"Delete?",
            body: b"This cannot be undone.",
            confirm: Some(b"Delete"),
            cancel: Some(b"Cancel"),
            on_confirm: 21,
            on_cancel: 22,
        },
    )
    .unwrap();
    let sb = snackbar(&mut ui, sc.frame, b"Deleted", 1_000, 135).unwrap();
    let sbar = search_bar(&mut ui, sc.content, &t, &SearchBarSpec { placeholder: b"Search", max_len: 32 }).unwrap();
    ui.layout();
    let frame = b(&ui, sc.frame);
    assert_eq!(b(&ui, dg.scrim), frame, "the scrim covers the whole page including the system bars");
    let panel = b(&ui, dg.panel);
    // Panel is centred *inside the safe rect* (not the full frame): asymmetric top/bottom
    // insets shift its centre off the frame centre by (top - bottom) / 2.
    let safe = ui.display_rect();
    assert!((panel.x + panel.w / 2 - (safe.x + safe.w / 2)).abs() <= 2, "dialog panel centred in the safe rect: {:?}", panel);
    assert!((panel.y + panel.h / 2 - (safe.y + safe.h / 2)).abs() <= 2, "dialog panel centred vertically in the safe rect: {:?}", panel);
    assert!(panel.x >= safe.x && panel.x + panel.w <= safe.x + safe.w, "dialog panel inside the safe area horizontally: {:?}", panel);
    assert!(panel.y >= safe.y && panel.y + panel.h <= safe.y + safe.h, "dialog panel inside the safe area: {:?}", panel);
    assert!(dg.confirm.is_some() && dg.cancel.is_some());
    assert_eq!(role_of(&ui, dg.confirm.unwrap()), Some(ROLE_BUTTON));
    assert!(dg.hit_outside(dg.scrim));
    assert!(!dg.hit_outside(dg.panel));
    let sr = b(&ui, sb.node);
    assert_eq!(sr.y + sr.h, (vh - 135 - SNACKBAR_MARGIN_VP * d) as i32);
    assert!((sr.x + sr.w / 2 - vw as i32 / 2).abs() <= 2, "snackbar centered");
    assert!(!snackbar_expired(&sb, sb.born_ns + SNACKBAR_TTL_NS - 1), "alive one nanosecond before the ttl");
    assert!(snackbar_expired(&sb, sb.born_ns + SNACKBAR_TTL_NS), "expired at the ttl");
    assert_eq!(role_of(&ui, sb.text), Some(ROLE_TEXT));
    assert_eq!(b(&ui, sbar.frame).h, (BOTTOM_BAR_VP * d) as i32);
    assert!(ui.bounds(sbar.input).is_ok());
}

// ---------- 5. 拒面 ----------

#[test]
fn rejects_bad_arity() {
    let mut ui = UiMain::new(800, 600);
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let four = [
        Action { icon: icons::STAR, label: b"a", on_tap: 1 },
        Action { icon: icons::GLOBE, label: b"b", on_tap: 2 },
        Action { icon: icons::HOME, label: b"c", on_tap: 3 },
        Action { icon: icons::GRID, label: b"d", on_tap: 4 },
    ];
    assert!(top_app_bar(&mut ui, root, &t, &TopAppBarSpec::new(b"X").actions(&four)).is_err());
    assert!(bottom_app_bar(&mut ui, root, &t, &four, None).is_err());
    assert!(navigation_bar(&mut ui, root, &t, &[], 0, None).is_err());
    assert!(navigation_bar(&mut ui, root, &t, &tabs_items(), 3, None).is_err());
    assert!(floating_tab_bar(&mut ui, root, &t, &tabs_items(), 9, None).is_err());
    assert!(tabs(&mut ui, root, &t, &[b"a"], 1).is_err());
    assert_eq!((ACTIONS_MAX, TABS_MAX), (3, 8));
}

// ---------- 6. 根的内容落位 ----------

#[test]
fn root_children_sit_inside_the_safe_area_and_bleed_children_take_the_frame() {
    let ins = Insets { top: 117, right: 16, bottom: 135, left: 20, hinge: None };
    let mut ui = UiMain::new(1088, 1920);
    ui.set_density(Density::THREE);
    ui.set_insets(ins);
    let root = ui.root();
    // 没重排的旧页面：整棵挂在根下，自己不读安全区。
    let page = pattern::stack(&mut ui, root).unwrap();
    let inner = ui.add(page, fill(BG_PAGE)).unwrap();
    ui.layout();
    assert_eq!(b(&ui, page), RectI::new(20, 117, 1088 - 36, 1920 - 252));
    assert_eq!(b(&ui, inner), b(&ui, page), "a child that fills its parent fills the safe area, not the frame");
    // 内容视口让开了四边安全区；整幅另有一个读数。
    assert_eq!(ui.viewport(), (1088 - 36, 1920 - 252));
    assert_eq!(ui.frame_size(), (1088, 1920));
    assert!(!ui.bleeds(page));
    // 指针坐标是窗内坐标（铺到边窗的原点就是屏幕左上角），根让开之后节点界也是整屏坐标：命中不用换算。
    assert_eq!(ui.node_at(40, 200), Some(inner));
    assert_eq!(ui.node_at(10, 50), None, "a tap in the status band hits nothing");
    assert_eq!(ui.node_at(1070, 1900), None, "a tap in the nav band hits nothing");

    // 铺到边的子拿整幅。
    let band = ui.add(root, fill(BRAND)).unwrap();
    ui.set_bleed(band, true).unwrap();
    assert!(ui.bleeds(band));
    ui.layout();
    assert_eq!(b(&ui, band), RectI::new(0, 0, 1088, 1920));
    // 取消铺到边：回到安全区之内；重复登记与重复取消都是空操作。
    ui.set_bleed(band, false).unwrap();
    ui.layout();
    assert_eq!(b(&ui, band), b(&ui, page));
    assert!(ui.set_bleed(band, true).is_ok() && ui.set_bleed(band, true).is_ok());
    assert!(ui.bleeds(band));
    // 摘掉铺到边的节点：表项跟着回收。
    ui.remove(band).unwrap();
    assert!(!ui.bleeds(band));
    // 安全区全零：与原先逐值相同。
    ui.set_insets(Insets::ZERO);
    ui.layout();
    assert_eq!(b(&ui, page), RectI::new(0, 0, 1088, 1920));
    assert_eq!(ui.viewport(), (1088, 1920));
}

#[test]
fn bleed_table_is_bounded_and_rejects_dead_handles() {
    let mut ui = UiMain::new(800, 600);
    let root = ui.root();
    let first = ui.add(root, fill(BG_PAGE)).unwrap();
    let mut last = first;
    for _ in 1..=BLEED_MAX {
        last = ui.add(root, fill(BG_PAGE)).unwrap();
        ui.set_bleed(last, true).unwrap();
    }
    let overflow = ui.add(root, fill(BG_PAGE)).unwrap();
    assert!(matches!(ui.set_bleed(overflow, true), Err(UiError::NodeFull)), "the bleed table is bounded");
    assert!(ui.set_bleed(first, false).is_ok(), "clearing an unregistered node is a no-op");
    ui.remove(last).unwrap();
    assert!(matches!(ui.set_bleed(last, true), Err(UiError::NodeBad)), "a dead handle is refused");
    assert!(ui.set_bleed(overflow, true).is_ok(), "removing a node gives its slot back");
}

#[test]
fn dialog_stacks_title_body_and_buttons_without_overlap() {
    let mut ui = UiMain::new(1088, 1920);
    ui.set_density(Density::THREE);
    ui.set_insets(THREE_KEY_BIG);
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let sc = scaffold(
        &mut ui,
        root,
        &t,
        &ScaffoldSpec { top: None, bottom: BottomBarSpec::None, fab: None, bg: None },
    )
    .unwrap();
    let dg = dialog(
        &mut ui,
        sc.frame,
        &t,
        &DialogSpec {
            title: b"Delete?",
            body: b"This cannot be undone.",
            confirm: Some(b"Delete"),
            cancel: Some(b"Cancel"),
            on_confirm: 21,
            on_cancel: 22,
        },
    )
    .unwrap();
    ui.layout();
    let find_a11y = |label: &[u8]| {
        ui.a11y_iter()
            .find(|e| e.label.as_bytes() == label)
            .expect("a11y entry present")
            .node
    };
    let panel = b(&ui, dg.panel);
    let title = b(&ui, find_a11y(b"Delete?"));
    let body = b(&ui, find_a11y(b"This cannot be undone."));
    let cancel = b(&ui, dg.cancel.unwrap());
    let confirm = b(&ui, dg.confirm.unwrap());
    assert!(title.y + title.h < body.y, "body must sit below title: title={title:?} body={body:?}");
    assert!(body.y + body.h < cancel.y, "buttons must sit below body: body={body:?} cancel={cancel:?}");
    assert_eq!(cancel.y, confirm.y, "cancel and confirm share one row");
    assert!(cancel.x + cancel.w < confirm.x, "confirm sits right of cancel: cancel={cancel:?} confirm={confirm:?}");
    assert!(confirm.x + confirm.w <= panel.x + panel.w, "buttons stay inside panel: panel={panel:?} confirm={confirm:?}");
    assert!(confirm.y + confirm.h <= panel.y + panel.h, "panel height covers buttons: panel={panel:?} confirm={confirm:?}");
    assert_eq!(click_center(&mut ui, dg.cancel.unwrap()), Some(dg.cancel.unwrap()));
    assert_eq!(click_center(&mut ui, dg.confirm.unwrap()), Some(dg.confirm.unwrap()));
}

#[test]
fn list_item_contains_hits_across_entire_row_surface() {
    let mut ui = UiMain::new(1088, 1920);
    ui.set_density(Density::THREE);
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let host = ui.add(root, column()).unwrap();
    let plain = list_item(&mut ui, host, &t, &ListItemSpec::new(b"Bob")).unwrap();
    let full = list_item(
        &mut ui,
        host,
        &t,
        &ListItemSpec::new(b"Alice")
            .subtitle(b"mobile")
            .leading(icons::STAR)
            .trailing(Trailing::Switch { checked: true, on_change: 7 }),
    )
    .unwrap();
    ui.layout();

    for (name, item) in [("plain", plain), ("full", full)] {
        let r = b(&ui, item.node);
        // Probe blank right area (inside tc Col), left edge padding (inside line Row), and top margin.
        let probes = [
            ("right_blank", (r.x + r.w * 3 / 4) as u32, (r.y + r.h / 2) as u32),
            ("left_pad", (r.x + 4) as u32, (r.y + r.h / 2) as u32),
            ("top_margin", (r.x + r.w / 2) as u32, (r.y + 4) as u32),
        ];
        for (tag, x, y) in probes {
            let hit = ui.node_at(x, y).expect("tap inside list_item hits a node");
            assert!(
                item.contains(hit),
                "{name}/{tag} at ({x},{y}) hit {hit:?} not recognized by ListItem::contains"
            );
        }
    }
}

#[test]
fn navigation_bar_and_tabs_hit_anywhere_inside_cell() {
    let items = tabs_items();
    let mut ui = UiMain::new(1088, 1920);
    ui.set_density(Density::THREE);
    ui.set_insets(THREE_KEY_BIG);
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let host = ui.add(root, column()).unwrap();
    let tb = tabs(&mut ui, host, &t, &[b"All", b"Favorites", b"Recent"], 0).unwrap();
    let nb = navigation_bar(&mut ui, root, &t, &items, 0, None).unwrap();
    ui.set_bleed(nb.frame, true).unwrap();
    ui.layout();

    // Tap near the left edge of each NavigationBar cell (outside the centered icon & label).
    let nbar = b(&ui, nb.bar);
    let ncw = nbar.w / nb.n as i32;
    for i in 0..nb.n {
        let x = (nbar.x + i as i32 * ncw + 8) as u32;
        let y = (nbar.y + nbar.h / 2) as u32;
        let hit = ui.node_at(x, y).expect("tap inside nav bar cell");
        assert_eq!(nb.hit(hit), Some(i), "nav bar cell {i} edge tap at ({x},{y}) must map to {i}");
    }

    // Tap near the left edge of each Tabs cell (outside the centered label).
    let tbar = b(&ui, tb.frame);
    let tcw = tbar.w / tb.n as i32;
    for i in 0..tb.n {
        let x = (tbar.x + i as i32 * tcw + 8) as u32;
        let y = (tbar.y + tbar.h / 2) as u32;
        let hit = ui.node_at(x, y).expect("tap inside tabs cell");
        assert_eq!(tb.hit(hit), Some(i), "tabs cell {i} edge tap at ({x},{y}) must map to {i}");
    }
}

#[test]
fn scaffold_at_large_font_scale_keeps_fab_above_enlarged_bottom_bar() {
    let items = tabs_items();
    let t = Tokens::pick(Theme::Light);
    for floating in [false, true] {
        let mut ui = UiMain::new(1088, 1920);
        ui.set_density(Density::THREE);
        ui.set_font_scale(1800);
        ui.set_insets(THREE_KEY_BIG);
        let root = ui.root();
        let sc = scaffold(
            &mut ui,
            root,
            &t,
            &ScaffoldSpec {
                top: None,
                bottom: BottomBarSpec::Tabs { items: &items, active: 0, floating, bg: None },
                fab: Some(berry_ui::shell::FabSpec { icon: icons::ADD, label: b"", on_tap: 1 }),
                bg: None,
            },
        )
        .unwrap();
        ui.layout();
        let nb = match sc.bottom {
            BottomBar::Tabs(nb) => nb,
            _ => panic!("expected tabs"),
        };
        assert!(nb.height > BOTTOM_BAR_VP * 3, "floating={floating}: large font scale must enlarge bottom bar");
        let bar_b = b(&ui, nb.frame);
        let fab_b = b(&ui, sc.fab.unwrap());
        assert_eq!(bar_b.h, nb.height as i32, "floating={floating}: bottom bar frame keeps its full grown height");
        if floating {
            assert_eq!(
                bar_b.y + bar_b.h,
                (1920 - THREE_KEY_BIG.bottom - FLOATING_BAR_MARGIN_BOT_VP * 3) as i32,
                "floating pill bottom stays above bottom inset + margin"
            );
        }
        let margin = (berry_ui::shell::FAB_MARGIN_VP as i32) * 3;
        assert!(
            fab_b.y + fab_b.h + margin <= bar_b.y,
            "floating={floating}: fab {fab_b:?} + margin {margin} must sit above enlarged bottom bar {bar_b:?}"
        );
    }
}

#[test]
fn search_bar_input_fills_available_width_and_clamps_in_narrow_containers() {
    let t = Tokens::pick(Theme::Light);
    // Wide phone (1088px @3x): pad=48 on each side -> input fills 992px instead of sticking at 600px.
    let mut ui = UiMain::new(1088, 1920);
    ui.set_density(Density::THREE);
    let root = ui.root();
    let host = ui.add(root, column()).unwrap();
    let sbar = search_bar(&mut ui, host, &t, &SearchBarSpec { placeholder: b"Search", max_len: 32 }).unwrap();
    ui.layout();
    let pad = (BAR_PAD_VP * 3) as i32;
    let h = (BOTTOM_BAR_VP * 3) as i32;
    assert_eq!(b(&ui, sbar.frame), RectI::new(0, 0, 1088, h));
    assert_eq!(
        b(&ui, sbar.input),
        RectI::new(pad, 0, 1088 - 2 * pad, h),
        "flex input inside search_bar must span the full width between the side pads"
    );
    // Tapping near the right side of the search bar (x=1000, past the intrinsic 600px mark) hits the input.
    assert_eq!(
        click_at(&mut ui, 1000, (h / 2) as u32),
        Some(sbar.input),
        "right half of search bar must still hit and focus the input"
    );

    // Narrow container (400px @3x): available width 304 < intrinsic 600 -> input shrinks to fit inside frame.
    let mut narrow = UiMain::new(400, 600);
    narrow.set_density(Density::THREE);
    let root = narrow.root();
    let host = narrow.add(root, column()).unwrap();
    let sbar = search_bar(&mut narrow, host, &t, &SearchBarSpec { placeholder: b"Find", max_len: 32 }).unwrap();
    narrow.layout();
    let nb = b(&narrow, sbar.input);
    assert_eq!(nb, RectI::new(pad, 0, 400 - 2 * pad, h), "narrow search_bar input must not overflow its frame");
    assert!(nb.x + nb.w <= 400 - pad);
}

/// 圆角系数只乘一次：`RectProps.radius` 是基准像素，paint 的 `scaled_r` 再乘
/// `Ui::radius_scale`。此前 Snackbar/浮动底栏/搜索框在建 Rect 时用 `radius_px_scaled`
/// 预乘过一次——@1、500‰ 下 8vp 的 Snackbar 半径 8→4→2；初始系数 0 时基准被乘成 0
/// 存进 props，之后改回 1000 也保持方角。
#[test]
fn radius_scale_is_applied_exactly_once() {
    use berry_gfx::cmd::{Cmd, CommandEncoder, GlyphPos};
    fn rounded_radii(ui: &mut berry_ui::UiMain) -> Vec<u32> {
        let mut enc = CommandEncoder::new();
        let mut scratch = [GlyphPos { ch: 0, x: 0, y: 0 }; 16];
        let _ = ui.render_frame(0, &mut scratch, &mut enc);
        enc.finish()
            .iter()
            .filter_map(|c| match c {
                Cmd::FillRectRounded { radius, .. } => Some(*radius),
                _ => None,
            })
            .collect()
    }
    let mut ui = berry_ui::UiMain::new(400, 800);
    let root = ui.root();
    let base = ui.density().vp(berry_ui::tokens::shape::SNACKBAR);
    ui.set_radius_scale(500);
    let _sb = berry_ui::shell::snackbar(&mut ui, root, b"Saved", 0, 0).unwrap();
    ui.layout();
    assert_eq!(rounded_radii(&mut ui), vec![(base * 500 + 500) / 1000], "500 permille applied once, not squared");
    let mut ui = berry_ui::UiMain::new(400, 800);
    let root = ui.root();
    ui.set_radius_scale(0);
    let _sb = berry_ui::shell::snackbar(&mut ui, root, b"Saved", 0, 0).unwrap();
    ui.layout();
    assert!(rounded_radii(&mut ui).is_empty(), "radius_scale 0 paints square corners");
    ui.set_radius_scale(1000);
    assert_eq!(rounded_radii(&mut ui), vec![base], "restoring 1000 permille recovers the base radius");
}

/// bottom_sheet 在安全区内：宽 = 安全区宽、x = 安全区左（横屏侧 cutout 不被铺到）；
/// closed 时面板顶 = 安全区底；open 时占安全区底部 `panel_h + bottom` 那一段。
/// 此前取整屏宽且不锚底，调用方漏锚就从父容器顶部出现。
#[test]
fn bottom_sheet_is_anchored_inside_the_safe_rect() {
    let mut ui = UiMain::new(1088, 1920);
    ui.set_density(Density::from_int(3));
    ui.set_insets(Insets { top: 117, right: 90, bottom: 135, left: 60, hinge: None });
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let mut sh = berry_ui::shell::bottom_sheet(&mut ui, root, &t, 600).unwrap();
    ui.layout();
    let safe = ui.display_rect();
    let p = b(&ui, sh.panel);
    assert_eq!((p.x, p.w), (safe.x, safe.w), "sheet spans the safe width, not the frame width");
    assert_eq!(p.h, 735, "panel height = content + bottom inset");
    assert_eq!(p.y, safe.y + safe.h, "closed: panel top sits on the safe-rect bottom edge");
    sh.set_open(&mut ui, true);
    let _ = sh.tick(&mut ui, 0);
    let _ = sh.tick(&mut ui, 1_000_000_000_000);
    let p = b(&ui, sh.panel);
    assert_eq!(p.y, safe.y + safe.h - 735, "open: sheet fills the bottom band of the safe rect");
    // Same absolute placement when hung off the bleed scaffold frame (RootGuide does
    // not inset it) — the anchoring is computed from the laid-out position.
    let mut ui = UiMain::new(1088, 1920);
    ui.set_density(Density::from_int(3));
    ui.set_insets(Insets { top: 117, right: 90, bottom: 135, left: 60, hinge: None });
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let sc = scaffold(&mut ui, root, &t, &ScaffoldSpec { top: Some(TopAppBarSpec::new(b"Notes")), bottom: BottomBarSpec::None, fab: None, bg: None }).unwrap();
    let mut sh = berry_ui::shell::bottom_sheet(&mut ui, sc.frame, &t, 600).unwrap();
    sh.set_open(&mut ui, true);
    let _ = sh.tick(&mut ui, 0);
    let _ = sh.tick(&mut ui, 1_000_000_000_000);
    ui.layout();
    let p = b(&ui, sh.panel);
    let safe = ui.display_rect();
    assert_eq!((p.x, p.y, p.w, p.h), (safe.x, safe.y + safe.h - 735, safe.w, 735), "bleed parent: same absolute placement");
}

/// 骨架的顶/底/侧留白跟随 inset（键盘弹出 = bottom inset 变大）：底栏与内容上移、内容变矮，
/// 收起后复位。此前留白只在构造时按当时的 inset 定尺寸，底栏被键盘盖住。
#[test]
fn scaffold_spacers_follow_inset_changes() {
    let mut ui = UiMain::new(1088, 1920);
    ui.set_density(Density::from_int(3));
    ui.set_insets(Insets { top: 117, right: 0, bottom: 0, left: 0, hinge: None });
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let sc = scaffold(&mut ui, root, &t, &ScaffoldSpec { top: Some(TopAppBarSpec::new(b"Notes")), bottom: BottomBarSpec::None, bg: None, fab: None }).unwrap();
    ui.layout();
    let before = b(&ui, sc.content);
    assert_eq!(before.y, 117 + 168, "content starts under the status bar + top bar");
    assert_eq!(before.y + before.h, 1920, "no bottom inset: content reaches the bottom");
    // 键盘弹出：bottom inset 0 → 600。
    ui.set_insets(Insets { top: 117, right: 0, bottom: 600, left: 0, hinge: None });
    ui.layout();
    let during = b(&ui, sc.content);
    assert_eq!(during.h, before.h - 600, "content shrinks by the keyboard height: {during:?}");
    assert_eq!(during.y, before.y, "content keeps its top");
    // 旋转出侧 cutout：left/right inset 出现，内容横向收窄。
    ui.set_insets(Insets { top: 117, right: 90, bottom: 600, left: 60, hinge: None });
    ui.layout();
    let sides = b(&ui, sc.content);
    assert_eq!((sides.x, sides.w), (60, 1088 - 60 - 90), "content avoids the side cutouts: {sides:?}");
    // 收起键盘、回竖屏：复位。
    ui.set_insets(Insets { top: 117, right: 0, bottom: 0, left: 0, hinge: None });
    ui.layout();
    let after = b(&ui, sc.content);
    assert_eq!((after.x, after.y, after.w, after.h), (before.x, before.y, before.w, before.h), "restored");
}

/// 顶栏/底栏的 inset 部分 inset 绑定：栏高 = 内容 + inset，背景铺满含 inset；键盘弹出（bottom
/// 135→300）底栏随之变高、内容区上移，状态栏 inset 归零时顶栏收缩。此前 inset 烧进栏高。
#[test]
fn app_bars_follow_inset_changes() {
    let mut ui = UiMain::new(1088, 1920);
    ui.set_density(Density::from_int(3));
    ui.set_insets(Insets { top: 117, right: 0, bottom: 135, left: 0, hinge: None });
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let items = tabs_items();
    let sc = scaffold(&mut ui, root, &t, &ScaffoldSpec {
        top: Some(TopAppBarSpec::new(b"Notes")),
        bottom: BottomBarSpec::Tabs { items: &items, active: 0, floating: false, bg: None },
        fab: None,
        bg: None,
    })
    .unwrap();
    ui.layout();
    let top0 = b(&ui, sc.top.as_ref().unwrap().frame);
    let BottomBar::Tabs(nav) = &sc.bottom else { panic!("tabs bar") };
    let bot0 = b(&ui, nav.frame);
    let content0 = b(&ui, sc.content);
    assert_eq!(top0.y + top0.h, content0.y, "content starts right under the top bar (incl. status inset)");
    assert_eq!(content0.y + content0.h, bot0.y, "content ends right above the bottom bar (incl. nav inset)");
    assert_eq!(bot0.y + bot0.h, 1920);
    // 键盘弹出：bottom 135 → 300；状态栏 inset 归零（全屏）。
    ui.set_insets(Insets { top: 0, right: 0, bottom: 300, left: 0, hinge: None });
    ui.layout();
    let top1 = b(&ui, sc.top.as_ref().unwrap().frame);
    let bot1 = b(&ui, nav.frame);
    let content1 = b(&ui, sc.content);
    assert_eq!(top0.h - top1.h, 117, "top bar shrinks by the status inset");
    assert_eq!(bot1.h - bot0.h, 300 - 135, "bottom bar grows by the keyboard inset delta");
    assert_eq!(top1.y + top1.h, content1.y);
    assert_eq!(content1.y + content1.h, bot1.y);
    // 内容区底部让出键盘增量 165、顶部因状态栏归零收回 117 → 净减 48。
    assert_eq!(content0.h - content1.h, (300 - 135) - 117, "content net change = bottom delta − top delta");
    assert_eq!(bot1.y + bot1.h, 1920);
}

/// dialog 的长标题/正文按面板内宽换行（L5 首刀接入）：不再单行溢出面板；短标题仍一行。
#[test]
fn dialog_long_title_and_body_wrap_inside_the_panel() {
    let mut ui = UiMain::new(1088, 1920);
    ui.set_density(Density::from_int(3));
    ui.set_insets(Insets { top: 117, right: 0, bottom: 135, left: 0, hinge: None });
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let long = b"Delete all saved searches and offline caches on this device?";
    let body = b"This removes every saved search, offline map and cached image.";
    let d = dialog(&mut ui, root, &t, &DialogSpec { title: long, body, confirm: Some(b"Delete"), cancel: Some(b"Cancel"), on_confirm: 0, on_cancel: 0 }).unwrap();
    ui.layout();
    let title_rows = ui.text_rows(d.title).expect("title wraps");
    let body_rows = ui.text_rows(d.body.expect("body")).expect("body wraps");
    assert!(title_rows >= 2, "long title wraps: rows={title_rows}");
    assert!(body_rows >= 2, "long body wraps: rows={body_rows}");
    let tb = b(&ui, d.title);
    let pb = b(&ui, d.panel);
    assert!(tb.x >= pb.x && tb.x + tb.w <= pb.x + pb.w, "title stays inside the panel: title={tb:?} panel={pb:?}");
    assert!(tb.h % i32::from(title_rows) == 0, "height is rows × line height: {tb:?}");
    // 短标题仍一行。

    let mut ui2 = UiMain::new(1088, 1920);
    ui2.set_density(Density::from_int(3));
    let root2 = ui2.root();
    let d2 = dialog(&mut ui2, root2, &t, &DialogSpec { title: b"OK", body: b"", confirm: Some(b"Yes"), cancel: Some(b"No"), on_confirm: 0, on_cancel: 0 }).unwrap();
    ui2.layout();
    assert_eq!(ui2.text_rows(d2.title), Some(1));
    let tb2 = b(&ui2, d2.title);
    assert_eq!(tb2.h, tb.h / i32::from(title_rows), "one line = the same line height as the wrapped title");
}

/// dialog 按钮放不下时竖排（Material 同律）：窄屏 + 长标签 → 两按钮各占一行、满内宽；
/// 放得下（短标签）照旧横排同行。此前放不下时第二个按钮被夹到剩余空间近乎归零。
#[test]
fn dialog_stacks_buttons_when_they_do_not_fit() {
    let mut ui = UiMain::new(320, 640);
    ui.set_density(Density::from_int(1));
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let d = dialog(&mut ui, root, &t, &DialogSpec {
        title: b"Delete", body: b"", confirm: Some(b"Delete everything now"), cancel: Some(b"Cancel anyway please"),
        on_confirm: 0, on_cancel: 0,
    })
    .unwrap();
    ui.layout();
    let (c, k) = (b(&ui, d.confirm.unwrap()), b(&ui, d.cancel.unwrap()));
    let (tb, pb) = (b(&ui, d.title), b(&ui, d.panel)); // 内容左沿参照标题；右沿不越面板
    assert_ne!(c.y, k.y, "long labels do not fit side by side: stacked (confirm={c:?} cancel={k:?})");
    // 竖排列：等宽满内宽（set_fill_width 交叉轴拉伸 opt-in）、左沿 = 内容左沿、都在面板内。
    assert!(ui.fill_width(d.confirm.unwrap()) && ui.fill_width(d.cancel.unwrap()), "stacked buttons opt into cross fill");
    assert_eq!((c.x, c.w), (k.x, k.w), "stacked buttons are equal width: {c:?} {k:?}");
    assert_eq!(c.x, tb.x, "stacked buttons start at the content left edge: {c:?} content={tb:?}");
    assert!(c.x + c.w <= pb.x + pb.w && c.w >= pb.w / 2, "stacked buttons span the content width inside the panel: {c:?} panel={pb:?}");
    assert!(k.y < c.y, "stack keeps build order: cancel above confirm: {c:?} {k:?}");
    // 短标签放得下 → 同行。
    let mut ui2 = UiMain::new(320, 640);
    ui2.set_density(Density::from_int(1));
    let root2 = ui2.root();
    let d2 = dialog(&mut ui2, root2, &t, &DialogSpec { title: b"Delete", body: b"", confirm: Some(b"OK"), cancel: Some(b"No"), on_confirm: 0, on_cancel: 0 }).unwrap();
    ui2.layout();
    let (c2, k2) = (b(&ui2, d2.confirm.unwrap()), b(&ui2, d2.cancel.unwrap()));
    assert_eq!(c2.y, k2.y, "short labels fit side by side: {c2:?} {k2:?}");
    assert!(!ui2.fill_width(d2.confirm.unwrap()), "side-by-side buttons keep intrinsic width (no fill flag)");
}
