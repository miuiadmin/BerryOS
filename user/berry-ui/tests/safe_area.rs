//! 安全区（Insets）、命中透明侧表与认安全区页面骨架（pattern::page）的宿主测试。
//!
//! 覆盖：
//! 1. `Insets` 与 `Ui::set_insets` / `Ui::insets`：值不变空操作（damage 空集、0 重排）、
//!    值变全树重排 + FULL damage、回读一致、不进 AST/wire。
//! 2. `Ui::set_hit_transparent`：盖在滚动区上的容器空白处穿透到底下可点节点、子节点仍
//!    正常命中、`Ui::node_at` 与 `pump_input` 单一结论、`remove` 回收槽位、满帽 `NodeFull`、
//!    悬空句柄 `NodeBad` 与代数隔离。
//! 3. `pattern::page` 矩阵：4 组 `(视口, insets)` × 2 档主题（Light/Dark），验证顶栏、
//!    底栏、内容区、Fab、着墨建议；全零安全区与旧 `scaffold` 几何逐项相等（零漂移）；
//!    左右安全区仅作用于内容区；无顶栏/无底栏/底栏底色覆盖/动态 `set_viewport`。
//!
//! 纪律：全部断言值级、仅用公共 API；字符串字面量限 ASCII（开机日志字形门）。

use berry_gfx::cmd::Color;
use berry_guiproto::{PHASE_DOWN, PHASE_UP};
use berry_ui::damage::RectI;
use berry_ui::desc::{ButtonProps, ButtonStyle, ColProps, Msg, Props, RectProps, RowProps, ScrollProps, ViewSpec};
use berry_ui::hit::PtrEvent;
use berry_ui::layout::{CrossAlign, LayoutStat};
use berry_ui::pattern::{
    self, icons, BottomBarStyle, NavItem, PageSpec, BOTTOMTABS_H, FAB_MARGIN, TOPBAR_H,
};
use berry_ui::theme::{Theme, Tokens, BG_PAGE, BG_PAGE_DARK, BRAND};
use berry_ui::{
    Insets, NodeId, TextBuf, UiError, UiMain, ViewKind, HIT_TRANSPARENT_MAX,
};

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn rect_spec(bg: Color, w: Option<u32>, h: Option<u32>) -> ViewSpec {
    vspec(ViewKind::Rect, Props::Rect(RectProps { bg, w, h, radius: 0 }))
}

fn button_spec(label: &[u8], on_tap: u32) -> ViewSpec {
    vspec(
        ViewKind::Button,
        Props::Button(ButtonProps {
            label: TextBuf::new(label).unwrap(),
            style: ButtonStyle::Filled,
            on_tap,
        }),
    )
}

fn click_at(ui: &mut UiMain, x: u32, y: u32) -> (Option<NodeId>, Option<NodeId>) {
    ui.push_pointer(PtrEvent::from_wire(PHASE_DOWN, 1, x, y, 1_000_000, 1, 500)).unwrap();
    let m_down = ui.pump_input(0);
    let pressed = m_down.iter().find_map(|m| match *m {
        Msg::Press { node, .. } => Some(node),
        _ => None,
    });
    ui.push_pointer(PtrEvent::from_wire(PHASE_UP, 1, x, y, 20_000_000, 0, 0)).unwrap();
    let m_up = ui.pump_input(0);
    let clicked = m_up.iter().find_map(|m| match *m {
        Msg::Click { node } => Some(node),
        _ => None,
    });
    (pressed, clicked)
}

// ---------- 1. Insets 与 Ui::set_insets / Ui::insets ----------

#[test]
fn set_insets_noop_relayout_and_readback() {
    let mut ui = UiMain::new(1088, 1920);
    assert_eq!(ui.insets(), Insets::ZERO, "default insets must be zero");
    assert!(ui.insets().is_zero());

    let root = ui.root();
    let _box = ui.add(root, rect_spec(BG_PAGE, Some(100), Some(100))).unwrap();
    let st0 = ui.layout();
    assert!(st0.measured > 0 && st0.placed > 0);
    ui.drain_damage();
    assert!(ui.damage().is_empty());

    // 同值（全零）重设：空操作，damage 空集，0 重排。
    let prev = ui.set_insets(Insets::ZERO);
    assert_eq!(prev, Insets::ZERO);
    assert_eq!(ui.insets(), Insets::ZERO);
    assert!(ui.damage().is_empty(), "unchanged insets must leave damage empty");
    assert_eq!(ui.layout(), LayoutStat { measured: 0, placed: 0 }, "unchanged insets must not relayout");

    // 改值：返回旧值、新值可读回、damage 置 FULL、触发重排。
    let a = Insets { top: 117, right: 12, bottom: 135, left: 16, hinge: None };
    let prev = ui.set_insets(a);
    assert_eq!(prev, Insets::ZERO);
    assert_eq!(ui.insets(), a);
    assert!(!a.is_zero());
    assert!(!ui.damage().is_empty(), "changed insets must mark damage");
    assert!(ui.damage().full, "changed insets must mark full damage");
    let st1 = ui.layout();
    assert!(st1.measured > 0 && st1.placed > 0, "changed insets must relayout tree");

    // 再次设同值 a：空操作。
    ui.drain_damage();
    let prev = ui.set_insets(a);
    assert_eq!(prev, a);
    assert!(ui.damage().is_empty(), "repeat same insets must be noop");
    assert_eq!(ui.layout(), LayoutStat { measured: 0, placed: 0 });

    // 再次改值：返回上一次值 a。
    let b = Insets { top: 44, right: 0, bottom: 44, left: 0, hinge: None };
    let prev = ui.set_insets(b);
    assert_eq!(prev, a);
    assert_eq!(ui.insets(), b);
    assert!(ui.damage().full);

    // 不进 AST/wire：改变 insets 不影响 encode_desc 字节流，apply_desc 不清 insets。
    let mut buf1 = [0u8; 512];
    let n1 = ui.encode_desc(&mut buf1).unwrap();
    ui.set_insets(Insets::ZERO);
    let mut buf2 = [0u8; 512];
    let n2 = ui.encode_desc(&mut buf2).unwrap();
    assert_eq!(&buf1[..n1], &buf2[..n2], "insets must not enter AST wire stream");

    ui.set_insets(a);
    ui.apply_desc(&buf1[..n1]).unwrap();
    assert_eq!(ui.insets(), a, "insets must survive apply_desc arena reset");
}

// ---------- 2. 命中透明侧表 ----------

#[test]
fn hit_transparent_passes_through_to_scroll_and_hits_child() {
    let mut ui = UiMain::new(400, 600);
    let root = ui.root();
    let stack = pattern::stack(&mut ui, root).unwrap();

    // 底层：滚动区，内含两个可点矩形行。
    let scroll = ui
        .add(stack, vspec(ViewKind::Scroll, Props::Scroll(ScrollProps { content_height: 600, offset_y: 0 })))
        .unwrap();
    let list = ui
        .add(scroll, vspec(ViewKind::Col, Props::Col(ColProps { gap: 0, w: None, h: None, cross: CrossAlign::Stretch })))
        .unwrap();
    let row0 = ui.add(list, rect_spec(BG_PAGE, None, Some(200))).unwrap();
    let row1 = ui.add(list, rect_spec(BG_PAGE_DARK, None, Some(200))).unwrap();

    // 顶层：盖满整屏的容器，内含一个位于下方区域的可点子按钮。
    let overlay = ui
        .add(stack, vspec(ViewKind::Col, Props::Col(ColProps { gap: 0, w: None, h: None, cross: CrossAlign::Stretch })))
        .unwrap();
    pattern::flex(&mut ui, overlay, 1).unwrap();
    let ov_row = ui
        .add(overlay, vspec(ViewKind::Row, Props::Row(RowProps { gap: 0, w: None, h: None, cross: CrossAlign::Center })))
        .unwrap();
    pattern::flex(&mut ui, ov_row, 1).unwrap();
    let ov_btn = ui.add(ov_row, button_spec(b"Go", 55)).unwrap();

    ui.layout();

    let btn_b = ui.bounds(ov_btn).unwrap();
    let r0_b = ui.bounds(row0).unwrap();
    let r1_b = ui.bounds(row1).unwrap();
    assert_eq!(r0_b, RectI::new(0, 0, 400, 200));
    assert_eq!(r1_b, RectI::new(0, 200, 400, 200));
    assert!(btn_b.x > 200 && btn_b.y > 500, "overlay button sits at bottom right");

    // 对照：未标透明前，点在容器空白处会被 overlay 吞掉，落不到底下的 row0。
    assert_eq!(ui.node_at(50, 50), Some(overlay), "control: opaque overlay must swallow hit");
    assert_eq!(click_at(&mut ui, 50, 50), (Some(overlay), Some(overlay)));

    // 标透明：overlay 与承载行 ov_row 透明，但子节点 ov_btn 不透明。
    ui.set_hit_transparent(overlay, true).unwrap();
    ui.set_hit_transparent(ov_row, true).unwrap();
    assert!(ui.hit_transparent(overlay));
    assert!(ui.hit_transparent(ov_row));
    assert!(!ui.hit_transparent(ov_btn));

    // 点在 overlay 空白处（覆盖 row0 / row1 的区域）：穿透到底下滚动区节点，node_at 与 pump 一致。
    assert_eq!(ui.node_at(50, 50), Some(row0), "empty overlay passes through to row0");
    assert_eq!(click_at(&mut ui, 50, 50), (Some(row0), Some(row0)));

    assert_eq!(ui.node_at(50, 250), Some(row1), "empty overlay passes through to row1");
    assert_eq!(click_at(&mut ui, 50, 250), (Some(row1), Some(row1)));

    // 点在 ov_row 与 ov_btn 同一横带但处于按钮左侧空白：穿透（ov_row 也透明，底下只有 scroll）。
    assert_eq!(ui.node_at(20, (btn_b.y + 10) as u32), Some(scroll));

    // 点在 overlay 的子节点 ov_btn 上：照常下钻命中子节点，并触发组件事件。
    let bx = (btn_b.x + btn_b.w / 2) as u32;
    let by = (btn_b.y + btn_b.h / 2) as u32;
    assert_eq!(ui.node_at(bx, by), Some(ov_btn), "transparent container still hits its child");
    assert_eq!(click_at(&mut ui, bx, by), (Some(ov_btn), Some(ov_btn)));
    let evs = ui.take_events();
    assert_eq!(evs.len(), 1);
    assert_eq!(evs.iter().next().unwrap().event, 55);

    // 取消透明：恢复吞掉命中。
    ui.set_hit_transparent(overlay, false).unwrap();
    assert!(!ui.hit_transparent(overlay));
    assert_eq!(ui.node_at(50, 50), Some(overlay), "clearing hit_transparent restores self hit");
    assert_eq!(click_at(&mut ui, 50, 50), (Some(overlay), Some(overlay)));
}

#[test]
fn hit_transparent_cap_reclaim_and_stale_generation() {
    let mut ui = UiMain::new(400, 400);
    let root = ui.root();

    let mut nodes = Vec::with_capacity(HIT_TRANSPARENT_MAX + 2);
    for _ in 0..HIT_TRANSPARENT_MAX + 2 {
        nodes.push(ui.add(root, rect_spec(BG_PAGE, Some(10), Some(10))).unwrap());
    }

    // 填满侧表至帽 HIT_TRANSPARENT_MAX。
    for &n in &nodes[..HIT_TRANSPARENT_MAX] {
        ui.set_hit_transparent(n, true).unwrap();
    }
    // 满帽时重复标记已有节点：幂等 Ok。
    ui.set_hit_transparent(nodes[0], true).unwrap();
    // 满帽时新登记：loud 拒 NodeFull。
    assert_eq!(
        ui.set_hit_transparent(nodes[HIT_TRANSPARENT_MAX], true),
        Err(UiError::NodeFull),
        "exceeding HIT_TRANSPARENT_MAX must return NodeFull"
    );

    // 显式取消一条释放 1 槽 → 新登记成功；再填满后下一条仍 NodeFull。
    ui.set_hit_transparent(nodes[0], false).unwrap();
    ui.set_hit_transparent(nodes[HIT_TRANSPARENT_MAX], true).unwrap();
    assert_eq!(
        ui.set_hit_transparent(nodes[HIT_TRANSPARENT_MAX + 1], true),
        Err(UiError::NodeFull)
    );

    // 删掉一个含透明子节点的容器：侧表槽回收 + 悬空句柄拒 + 复用同槽的新节点不受旧条目影响。
    let removed = nodes[1];
    ui.remove(removed).unwrap();
    assert!(!ui.hit_transparent(removed), "removed node must not report transparent");
    assert_eq!(ui.set_hit_transparent(removed, true), Err(UiError::NodeBad));
    assert_eq!(ui.set_hit_transparent(removed, false), Err(UiError::NodeBad));

    // remove 回收了 1 槽，现在可以再登记 1 个活节点。
    ui.set_hit_transparent(nodes[HIT_TRANSPARENT_MAX + 1], true).unwrap();

    // 再删一个、立刻 add 一个新节点（arena free_stack 立刻复用刚释放的槽位，gen + 1）：
    let victim = ui.add(root, rect_spec(BG_PAGE, Some(80), Some(80))).unwrap();
    ui.set_hit_transparent(nodes[2], false).unwrap();
    ui.set_hit_transparent(victim, true).unwrap();
    ui.layout();
    assert_ne!(ui.node_at(40, 40), Some(victim), "victim is hit transparent before remove");

    ui.remove(victim).unwrap();
    let reused = ui.add(root, rect_spec(BG_PAGE, Some(80), Some(80))).unwrap();
    assert_ne!(reused, victim, "reused slot must carry incremented generation");
    ui.layout();
    assert!(!ui.hit_transparent(reused), "new node in reused slot must not inherit transparent bit");
    assert_eq!(ui.node_at(40, 40), Some(reused), "new node in reused slot must be hittable");
}

// ---------- 3. 认安全区页面骨架矩阵 ----------

#[test]
fn page_matrix_four_viewports_times_two_themes() {
    let cases: &[(u32, u32, Insets)] = &[
        (1088, 1920, Insets { top: 117, right: 0, bottom: 135, left: 0, hinge: None }),
        (1088, 1920, Insets::ZERO),
        (800, 600, Insets { top: 44, right: 0, bottom: 44, left: 0, hinge: None }),
        (800, 600, Insets::ZERO),
    ];
    let themes = [Theme::Light, Theme::Dark];
    let items = [
        NavItem { icon: icons::HOME, label: b"Home" },
        NavItem { icon: icons::GRID, label: b"Apps" },
        NavItem { icon: icons::SETTINGS, label: b"Set" },
    ];

    for &(vw, vh, insets) in cases {
        for theme in themes {
            let mut ui = UiMain::new(vw, vh);
            ui.set_insets(insets);
            let root = ui.root();
            let t = Tokens::pick(theme);
            let spec = PageSpec {
                title: Some((b"Page", true)),
                bottom_items: Some(&items),
                bottom_style: BottomBarStyle::Full,
                fab: Some((icons::ADD, 101)),
                bottom_bg: None,
            };
            let pg = pattern::page(&mut ui, root, &t, &spec).unwrap();
            ui.layout();

            let top_total = insets.top + TOPBAR_H;
            let bot_total = insets.bottom + BOTTOMTABS_H;
            let want_content_h = vh - top_total - bot_total;

            // 根骨架与页面底色铺满整视口（含四边安全区）。
            assert_eq!(ui.bounds(pg.frame).unwrap(), RectI::new(0, 0, vw as i32, vh as i32));
            assert_eq!(ui.bounds(pg.bg).unwrap(), RectI::new(0, 0, vw as i32, vh as i32));

            // 顶栏：背景矩形 y == 0 且 h == insets.top + TOPBAR_H；内容行 y == insets.top。
            let top = pg.top.expect("top bar present");
            let top_bg = ui.bounds(top.bg).unwrap();
            let top_frame = ui.bounds(top.frame).unwrap();
            let top_bar = ui.bounds(top.bar).unwrap();
            assert_eq!(top_bg, RectI::new(0, 0, vw as i32, top_total as i32), "top bg rect");
            assert_eq!(top_frame, RectI::new(0, 0, vw as i32, top_total as i32), "top frame");
            assert_eq!((top_bar.x, top_bar.y, top_bar.h), (0, insets.top as i32, TOPBAR_H as i32), "top content row");
            let back = ui.bounds(top.back.unwrap()).unwrap();
            let title = ui.bounds(top.title).unwrap();
            assert_eq!(back.y, (insets.top + 48) as i32, "back icon shifts down by insets.top");
            assert_eq!(title.y, (insets.top + 60) as i32, "title shifts down by insets.top");

            // 底栏：背景矩形下沿 == vh 且 h == insets.bottom + BOTTOMTABS_H；内容行下沿 == vh - insets.bottom。
            let bot = pg.bottom.expect("bottom bar present");
            let bot_bg = ui.bounds(bot.bg.expect("page bottom bar has bg rect")).unwrap();
            let bot_frame = ui.bounds(bot.frame).unwrap();
            let bot_bar = ui.bounds(bot.bar).unwrap();
            assert_eq!(bot_bg.y + bot_bg.h, vh as i32, "bottom bg reaches viewport bottom");
            assert_eq!(bot_bg.h, bot_total as i32, "bottom bg height = insets.bottom + BOTTOMTABS_H");
            assert_eq!(bot_bg.x, 0);
            assert_eq!(bot_bg.w, vw as i32);
            assert_eq!(bot_frame, bot_bg);
            assert_eq!(bot_bar.y + bot_bar.h, (vh - insets.bottom) as i32, "bottom content row sits above insets.bottom");
            assert_eq!(bot_bar.h, BOTTOMTABS_H as i32);
            assert_eq!(bot_bar.x, 0);
            assert_eq!(bot_bar.w, vw as i32);
            for i in 0..items.len() {
                let ic = ui.bounds(bot.cell_icon(i).unwrap()).unwrap();
                let lb = ui.bounds(bot.cell_label(i).unwrap()).unwrap();
                assert!(ic.y >= bot_bar.y && ic.y + ic.h <= bot_bar.y + bot_bar.h, "tab icon inside bottom bar");
                assert!(lb.y >= bot_bar.y && lb.y + lb.h <= bot_bar.y + bot_bar.h, "tab label inside bottom bar");
            }

            // 内容区：夹在两栏之间且吃满余量。
            let content = ui.bounds(pg.content).unwrap();
            assert_eq!(content.x, 0);
            assert_eq!(content.w, vw as i32);
            assert_eq!(content.y, top_total as i32, "content starts right below top bar");
            assert_eq!(content.h, want_content_h as i32, "content fills remaining vertical space");
            assert_eq!(content.y + content.h, bot_bg.y, "content meets bottom bar top");

            // Fab：落在底栏之上右下角（距底栏顶与视口右沿各 FAB_MARGIN）。
            let fab = ui.bounds(pg.fab.expect("fab present")).unwrap();
            assert_eq!(fab.x + fab.w, (vw - FAB_MARGIN) as i32, "fab right margin");
            assert_eq!(fab.y + fab.h, bot_bg.y - FAB_MARGIN as i32, "fab sits above bottom bar");

            // 系统栏着墨：浅色令牌下深墨（false），暗色令牌下浅墨（true）。
            match theme {
                Theme::Light => {
                    assert!(!pg.ink.status_light_ink, "light theme status bar uses dark ink");
                    assert!(!pg.ink.nav_light_ink, "light theme nav bar uses dark ink");
                }
                Theme::Dark => {
                    assert!(pg.ink.status_light_ink, "dark theme status bar uses light ink");
                    assert!(pg.ink.nav_light_ink, "dark theme nav bar uses light ink");
                }
            }
        }
    }
}

// ---------- 4. 全零安全区与旧 scaffold 几何零漂移 ----------

#[test]
fn page_zero_insets_matches_scaffold_geometry_zero_drift() {
    let items = [
        NavItem { icon: icons::HOME, label: b"Home" },
        NavItem { icon: icons::SETTINGS, label: b"Set" },
    ];
    let t = Tokens::pick(Theme::Light);

    for &(vw, vh) in &[(1088u32, 1920u32), (800u32, 600u32)] {
        // 旧 scaffold（配同高内容占位以占满视口——scaffold 自身无 flex，由宿主内容撑高）。
        let mut ui_sc = UiMain::new(vw, vh);
        let root_sc = ui_sc.root();
        let sc = pattern::scaffold(&mut ui_sc, root_sc, &t, Some((b"App", true)), Some(&items)).unwrap();
        pattern::spacer(&mut ui_sc, sc.content, 1, vh - TOPBAR_H - BOTTOMTABS_H).unwrap();
        ui_sc.layout();

        // 新 page（Insets::ZERO，不带 Fab）。
        let mut ui_pg = UiMain::new(vw, vh);
        let root_pg = ui_pg.root();
        let pg = pattern::page(
            &mut ui_pg,
            root_pg,
            &t,
            &PageSpec {
                title: Some((b"App", true)),
                bottom_items: Some(&items),
                ..Default::default()
            },
        )
        .unwrap();
        ui_pg.layout();

        let sc_top = sc.top.unwrap();
        let pg_top = pg.top.unwrap();
        assert_eq!(ui_pg.bounds(pg_top.frame).unwrap(), ui_sc.bounds(sc_top.frame).unwrap(), "top.frame");
        assert_eq!(ui_pg.bounds(pg_top.bg).unwrap(), ui_sc.bounds(sc_top.bg).unwrap(), "top.bg");
        assert_eq!(ui_pg.bounds(pg_top.bar).unwrap(), ui_sc.bounds(sc_top.bar).unwrap(), "top.bar");
        assert_eq!(ui_pg.bounds(pg_top.title).unwrap(), ui_sc.bounds(sc_top.title).unwrap(), "top.title");
        assert_eq!(
            ui_pg.bounds(pg_top.back.unwrap()).unwrap(),
            ui_sc.bounds(sc_top.back.unwrap()).unwrap(),
            "top.back"
        );

        assert_eq!(ui_pg.bounds(pg.content).unwrap(), ui_sc.bounds(sc.content).unwrap(), "content");

        let sc_bot = sc.bottom.unwrap();
        let pg_bot = pg.bottom.unwrap();
        assert_eq!(ui_pg.bounds(pg_bot.frame).unwrap(), ui_sc.bounds(sc_bot.frame).unwrap(), "bottom.frame");
        assert_eq!(ui_pg.bounds(pg_bot.bar).unwrap(), ui_sc.bounds(sc_bot.bar).unwrap(), "bottom.bar");
        for i in 0..items.len() {
            assert_eq!(
                ui_pg.bounds(pg_bot.cell_icon(i).unwrap()).unwrap(),
                ui_sc.bounds(sc_bot.cell_icon(i).unwrap()).unwrap(),
                "bottom tab icon"
            );
            assert_eq!(
                ui_pg.bounds(pg_bot.cell_label(i).unwrap()).unwrap(),
                ui_sc.bounds(sc_bot.cell_label(i).unwrap()).unwrap(),
                "bottom tab label"
            );
        }
    }
}

// ---------- 5. 左右安全区、无底栏 Fab、命中穿透与动态视口 ----------

#[test]
fn page_left_right_insets_apply_to_content_only() {
    let mut ui = UiMain::new(1088, 1920);
    let insets = Insets { top: 117, right: 32, bottom: 135, left: 24, hinge: None };
    ui.set_insets(insets);
    let root = ui.root();
    let t = Tokens::pick(Theme::Light);
    let items = [
        NavItem { icon: icons::HOME, label: b"Home" },
        NavItem { icon: icons::GRID, label: b"Apps" },
    ];
    let pg = pattern::page(
        &mut ui,
        root,
        &t,
        &PageSpec {
            title: Some((b"Side", false)),
            bottom_items: Some(&items),
            bottom_style: BottomBarStyle::Full,
            fab: Some((icons::ADD, 7)),
            bottom_bg: None,
        },
    )
    .unwrap();
    ui.layout();

    // 顶栏与底栏满宽（不受左右安全区缩窄）。
    let top_bg = ui.bounds(pg.top.unwrap().bg).unwrap();
    let bot_bg = ui.bounds(pg.bottom.unwrap().bg.unwrap()).unwrap();
    assert_eq!((top_bg.x, top_bg.w), (0, 1088), "top bar stays full width");
    assert_eq!((bot_bg.x, bot_bg.w), (0, 1088), "bottom bar stays full width");

    // 内容区左右内缩 insets.left / insets.right。
    let c = ui.bounds(pg.content).unwrap();
    assert_eq!(c.x, 24);
    assert_eq!(c.w, 1088 - 24 - 32);
    assert_eq!(c.y, (117 + TOPBAR_H) as i32);
    assert_eq!(c.h, (1920 - (117 + TOPBAR_H) - (135 + BOTTOMTABS_H)) as i32);

    // Fab 距右沿计入 insets.right + FAB_MARGIN。
    let f = ui.bounds(pg.fab.unwrap()).unwrap();
    assert_eq!(f.x + f.w, (1088 - 32 - FAB_MARGIN) as i32);
}

#[test]
fn page_fab_without_bottom_bar_and_overlay_hit_passthrough() {
    let items = [
        NavItem { icon: icons::HOME, label: b"Home" },
        NavItem { icon: icons::SETTINGS, label: b"Set" },
    ];
    let t = Tokens::pick(Theme::Light);

    // 无底栏形态（BottomBarStyle::None）：Fab 落在 insets.bottom 之上右下角。
    {
        let mut ui = UiMain::new(1088, 1920);
        let insets = Insets { top: 117, right: 0, bottom: 135, left: 0, hinge: None };
        ui.set_insets(insets);
        let root = ui.root();
        let pg = pattern::page(
            &mut ui,
            root,
            &t,
            &PageSpec {
                title: Some((b"NoBot", false)),
                bottom_items: Some(&items),
                bottom_style: BottomBarStyle::None,
                fab: Some((icons::ADD, 88)),
                bottom_bg: None,
            },
        )
        .unwrap();
        ui.layout();

        assert!(pg.bottom.is_none(), "BottomBarStyle::None must omit bottom bar");
        let c = ui.bounds(pg.content).unwrap();
        assert_eq!(c.y, (117 + TOPBAR_H) as i32);
        assert_eq!(c.h, (1920 - (117 + TOPBAR_H) - 135) as i32);
        let f = ui.bounds(pg.fab.unwrap()).unwrap();
        assert_eq!(f.y + f.h, (1920 - 135 - FAB_MARGIN) as i32, "fab sits above insets.bottom");
        assert_eq!(f.x + f.w, (1088 - FAB_MARGIN) as i32);
    }

    // 带底栏 + 滚动内容 + Fab：Fab 承载层命中透明，点击穿透到滚动内容与底栏，点 Fab 自身触发事件。
    let mut ui = UiMain::new(800, 600);
    ui.set_insets(Insets { top: 44, right: 0, bottom: 44, left: 0, hinge: None });
    let root = ui.root();
    let pg = pattern::page(
        &mut ui,
        root,
        &t,
        &PageSpec {
            title: Some((b"Hit", true)),
            bottom_items: Some(&items),
            bottom_style: BottomBarStyle::Full,
            fab: Some((icons::ADD, 99)),
            bottom_bg: None,
        },
    )
    .unwrap();
    let sc = ui
        .add(pg.content, vspec(ViewKind::Scroll, Props::Scroll(ScrollProps { content_height: 200, offset_y: 0 })))
        .unwrap();
    let item = ui.add(sc, rect_spec(BG_PAGE_DARK, None, Some(200))).unwrap();
    ui.layout();

    let fab_node = pg.fab.unwrap();
    let fb = ui.bounds(fab_node).unwrap();
    let ib = ui.bounds(item).unwrap();
    let bot = pg.bottom.unwrap();
    let tab0_ic = ui.bounds(bot.cell_icon(0).unwrap()).unwrap();

    // 1) 点在 Fab 自身：命中 Fab 并触发 on_tap=99。
    let fx = (fb.x + fb.w / 2) as u32;
    let fy = (fb.y + fb.h / 2) as u32;
    assert_eq!(ui.node_at(fx, fy), Some(fab_node));
    assert_eq!(click_at(&mut ui, fx, fy), (Some(fab_node), Some(fab_node)));
    let evs = ui.take_events();
    assert_eq!(evs.len(), 1);
    assert_eq!(evs.iter().next().unwrap().event, 99);

    // 2) 点在内容区（同 Fab 横带左侧，以及 Fab 右侧边距 right_pad 处）：穿透 Fab 承载层，命中滚动区 item。
    let cx = (ib.x + 20) as u32;
    let cy = (fb.y + fb.h / 2) as u32;
    assert_eq!(ui.node_at(cx, cy), Some(item), "fab row must not swallow hits to its left");
    assert_eq!(click_at(&mut ui, cx, cy), (Some(item), Some(item)));
    let rx = (fb.x + fb.w + 10) as u32;
    assert_eq!(ui.node_at(rx, cy), Some(item), "fab right_pad must not swallow hits");

    // 3) 点在底栏页签图标处（位于 Fab bottom_pad 之下）：穿透底垫与承载层，命中页签 0 的图标锚。
    let tx = (tab0_ic.x + tab0_ic.w / 2) as u32;
    let ty = (tab0_ic.y + tab0_ic.h / 2) as u32;
    let hit_tab = ui.node_at(tx, ty).expect("bottom tab must be hittable under fab overlay");
    assert_eq!(bot.hit(hit_tab), Some(0), "hit reaches bottom tab 0");

    // 点在页签格左缘 x=0（bottom_pad 之下、图标之外的格内空白）：穿透到底栏——
    // 命中的是页签 0 格的内容 Col（既有 bottom_tabs 结构：cell 内容 Col 全幅叠放，
    // Cell::hit 只认 bg/icon/label 三锚，格内空白处报的是该 Col）。断言它落在底栏
    // 内容行内、且属于页签 0 的格子（x < 页签宽 / 2），证明没有被 Fab 承载层吞掉。
    let bot_bar_b = ui.bounds(bot.bar).unwrap();
    let cell_w = bot_bar_b.w / 2;
    let hit_edge = ui.node_at(0, ty).expect("bottom tab edge under bottom_pad must be hittable");
    assert_eq!(ui.kind_of(hit_edge).unwrap(), ViewKind::Col, "cell content col is what reports at cell edge");
    let he = ui.bounds(hit_edge).unwrap();
    assert_eq!(he, RectI::new(bot_bar_b.x, bot_bar_b.y, cell_w, bot_bar_b.h), "hit lands on tab 0 cell col, not bottom_pad");
    assert_ne!(hit_edge, pg.fab.unwrap());
}

#[test]
fn page_no_top_bar_bottom_bg_override_ink_and_resize() {
    // ink_style_for 纯函数边界钉板。
    assert!(pattern::ink_style_for(Color { r: 0, g: 0, b: 0 }));
    assert!(!pattern::ink_style_for(Color { r: 255, g: 255, b: 255 }));
    assert!(pattern::ink_style_for(Color { r: 127, g: 127, b: 127 }));
    assert!(!pattern::ink_style_for(Color { r: 128, g: 128, b: 128 }));
    assert!(pattern::ink_style_for(BRAND));
    assert!(!pattern::ink_style_for(BG_PAGE));
    assert!(pattern::ink_style_for(BG_PAGE_DARK));

    let items = [NavItem { icon: icons::HOME, label: b"Home" }];
    let light = Tokens::pick(Theme::Light);

    // 浅主题 + 自定义深底栏：状态栏深墨（false）、导航带浅墨（true）；无顶栏内容从 insets.top 起。
    let mut ui = UiMain::new(1088, 1920);
    ui.set_insets(Insets { top: 117, right: 16, bottom: 135, left: 20, hinge: None });
    let root = ui.root();
    let pg = pattern::page(
        &mut ui,
        root,
        &light,
        &PageSpec {
            title: None,
            bottom_items: Some(&items),
            bottom_style: BottomBarStyle::Full,
            fab: None,
            bottom_bg: Some(BG_PAGE_DARK),
        },
    )
    .unwrap();
    ui.layout();

    assert!(pg.top.is_none());
    assert!(!pg.ink.status_light_ink, "light page bg -> dark status ink");
    assert!(pg.ink.nav_light_ink, "dark bottom_bg override -> light nav ink");
    let c = ui.bounds(pg.content).unwrap();
    assert_eq!(c.y, 117);
    assert_eq!(c.x, 20);
    assert_eq!(c.w, 1088 - 20 - 16);
    assert_eq!(c.h, (1920 - 117 - (135 + BOTTOMTABS_H)) as i32);

    // 无底栏时即使传了 bottom_bg，nav_light_ink 也沿用页面底色。
    let mut ui2 = UiMain::new(800, 600);
    let r2 = ui2.root();
    let pg2 = pattern::page(
        &mut ui2,
        r2,
        &light,
        &PageSpec {
            title: None,
            bottom_items: None,
            bottom_style: BottomBarStyle::Full,
            fab: None,
            bottom_bg: Some(BG_PAGE_DARK),
        },
    )
    .unwrap();
    assert!(!pg2.ink.nav_light_ink, "absent bottom bar falls back to page bg for nav ink");

    // 视口变更（set_viewport）后不重建树即自动重算内容区余量与底栏贴底。
    ui.set_viewport(800, 600);
    ui.layout();
    let c2 = ui.bounds(pg.content).unwrap();
    let bot2 = ui.bounds(pg.bottom.unwrap().bg.unwrap()).unwrap();
    assert_eq!(c2.x, 20);
    assert_eq!(c2.w, 800 - 20 - 16);
    assert_eq!(c2.y, 117);
    assert_eq!(c2.h, (600 - 117 - (135 + BOTTOMTABS_H)) as i32);
    assert_eq!(bot2.y + bot2.h, 600);
}

#[test]
fn paint_scope_emits_only_selected_subtrees_on_alpha_target() {
    use berry_gfx::cmd::{CommandEncoder, GlyphPos};
    use berry_gfx::color::{TextureDesc, TextureFormat};
    use berry_gfx::queue::Queue;

    // 模拟启动器树：Stack[不透明壁纸 Rect, Col[状态栏, 桌面内容, 导航带]]。
    // 设作用域 = &[status_bar, nav_bar] 后，壁纸与桌面内容均不发射、不计遮挡源，
    // 在透明目标面上只有状态栏与导航带像素有非零 alpha。
    let mut ui = UiMain::new(100, 100);
    let root = ui.root();
    let st = pattern::stack(&mut ui, root).unwrap();
    let _wallpaper = ui.add(st, rect_spec(Color { r: 10, g: 80, b: 160 }, None, None)).unwrap();
    let col = ui
        .add(
            st,
            vspec(
                ViewKind::Col,
                Props::Col(ColProps { gap: 0, w: Some(100), h: Some(100), cross: CrossAlign::Stretch }),
            ),
        )
        .unwrap();
    let status = ui.add(col, rect_spec(Color { r: 240, g: 240, b: 244 }, Some(40), Some(20))).unwrap();
    let middle = ui.add(col, rect_spec(Color { r: 200, g: 40, b: 40 }, Some(100), Some(60))).unwrap();
    let nav = ui.add(col, rect_spec(Color { r: 240, g: 240, b: 244 }, Some(30), Some(20))).unwrap();
    ui.layout();

    // 坏句柄拒且不改作用域（移除后的悬空句柄）。
    let stale = ui.add(col, rect_spec(Color { r: 1, g: 2, b: 3 }, Some(4), Some(4))).unwrap();
    ui.remove(stale).unwrap();
    assert_eq!(ui.set_paint_scope(&[stale]), Err(UiError::NodeBad));
    assert!(!ui.paint_scoped());

    ui.set_paint_scope(&[status, nav]).unwrap();
    assert!(ui.paint_scoped());
    ui.wake(1_000_000);
    let mut scratch = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    let mut enc = CommandEncoder::new();
    let out = ui.render_frame(1_000_000, &mut scratch, &mut enc);
    assert!(out.drew);
    let dl = enc.finish();

    let desc = TextureDesc::new_alpha(100, 100, 400, TextureFormat::Rgbx).unwrap();
    let mut fb = vec![0xAAu8; desc.need_bytes()];
    Queue::new().submit_clear_transparent(&dl, &mut fb, &desc, None).unwrap();

    let px_at = |x: usize, y: usize| -> u32 {
        let o = y * 400 + x * 4;
        u32::from_le_bytes([fb[o], fb[o + 1], fb[o + 2], fb[o + 3]])
    };
    // 状态栏(0..40, 0..20) 与导航带(0..30, 80..100) 有不透明墨；
    assert_eq!(px_at(10, 10) >> 24, 0xFF, "status subtree emitted");
    assert_eq!(px_at(10, 90) >> 24, 0xFF, "nav subtree emitted");
    // 状态栏右侧壁纸露出的空白(60, 10) 与桌面内容(50, 50) 必须是全透明零像素。
    assert_eq!(px_at(60, 10), 0, "wallpaper skipped in top band");
    assert_eq!(px_at(50, 50), 0, "middle desktop content skipped");
    assert_eq!(px_at(60, 90), 0, "wallpaper skipped in bottom band");

    // 移除作用域外节点不影响作用域；移除作用域内节点清除作用域。
    ui.remove(middle).unwrap();
    assert!(ui.paint_scoped());
    ui.remove(nav).unwrap();
    assert!(!ui.paint_scoped());
}

#[test]
fn page_floating_bottom_bar_capsule_and_hit_passthrough() {
    let items = [
        NavItem { icon: icons::HOME, label: b"Home" },
        NavItem { icon: icons::GRID, label: b"Apps" },
        NavItem { icon: icons::SETTINGS, label: b"Set" },
    ];
    let light = Tokens::pick(Theme::Light);
    let mut ui = UiMain::new(1088, 1920);
    let insets = Insets { top: 117, right: 0, bottom: 135, left: 0, hinge: None };
    ui.set_insets(insets);
    let root = ui.root();
    let pg = pattern::page(
        &mut ui,
        root,
        &light,
        &PageSpec {
            title: Some((b"Float", false)),
            bottom_items: Some(&items),
            bottom_style: BottomBarStyle::Floating,
            fab: Some((icons::ADD, 77)),
            bottom_bg: Some(BG_PAGE_DARK),
        },
    )
    .unwrap();
    let sc = ui
        .add(pg.content, vspec(ViewKind::Scroll, Props::Scroll(ScrollProps { content_height: 2000, offset_y: 0 })))
        .unwrap();
    ui.set_flex(sc, 1).unwrap();
    let body = ui.add(sc, rect_spec(BG_PAGE, None, Some(2000))).unwrap();
    ui.layout();

    // 1) 内容区一直铺到物理底沿（在悬浮胶囊与导航带背后）。
    let cb = ui.bounds(pg.content).unwrap();
    let top_h = insets.top + TOPBAR_H;
    assert_eq!(cb, RectI::new(0, top_h as i32, 1088, (1920 - top_h) as i32));

    // 2) 悬浮胶囊底栏左右留白 FLOATING_BAR_MARGIN_X、下沿位于 1920 - insets.bottom - FLOATING_BAR_MARGIN_BOT。
    let mut bot = pg.bottom.unwrap();
    let bg_b = ui.bounds(bot.bg.unwrap()).unwrap();
    let mx = pattern::FLOATING_BAR_MARGIN_X as i32;
    let mb = pattern::FLOATING_BAR_MARGIN_BOT as i32;
    assert_eq!(bg_b.x, mx);
    assert_eq!(bg_b.w, 1088 - 2 * mx);
    assert_eq!(bg_b.h, BOTTOMTABS_H as i32);
    assert_eq!(bg_b.y + bg_b.h, 1920 - insets.bottom as i32 - mb);

    // 3) Fab 位于悬浮胶囊上方 FAB_MARGIN。
    let fb = ui.bounds(pg.fab.unwrap()).unwrap();
    assert_eq!(fb.y + fb.h, bg_b.y - pattern::FAB_MARGIN as i32);

    // 4) 命中穿透：胶囊上方、胶囊左侧边距、胶囊下方均穿透到底层内容；点胶囊内图标命中页签。
    assert_eq!(ui.node_at(540, (bg_b.y - 20) as u32), Some(body), "above capsule hits content");
    assert_eq!(ui.node_at(10, (bg_b.y + 40) as u32), Some(body), "left margin hits content");
    assert_eq!(ui.node_at(540, (bg_b.y + bg_b.h + 10) as u32), Some(body), "below capsule hits content");
    let ic1 = ui.bounds(bot.cell_icon(1).unwrap()).unwrap();
    let hit_tab = ui.node_at((ic1.x + ic1.w / 2) as u32, (ic1.y + ic1.h / 2) as u32).unwrap();
    assert_eq!(bot.hit(hit_tab), Some(1));
    assert!(bot.set_active(&mut ui, 1));

    // 5) 导航带背后是浅色页面底（不是深色胶囊），故 nav_light_ink 为 false（深墨）。
    assert!(!pg.ink.status_light_ink);
    assert!(!pg.ink.nav_light_ink);
}


