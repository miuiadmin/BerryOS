//! 主轴弹性分配钉板（Spacer kind 的 flex 权重）。
//!
//! 钉的是四条规则：
//!
//! 1. Row/Col 里非弹性子的主轴内在与 gap 先占，余量为正时按 flex 权重分给
//!    弹性子（Spacer），累计取整——各弹性子之和恰等于余量；
//! 2. 余量不为正时弹性子主轴为 0（尾件照旧顺排、溢出不变）；
//! 3. 行/列自己的主轴尺寸不定（`w`/`h` 为 None）而链上有弹性子时，它吃满
//!    分配域；内在尺寸不计弹性子（祖先的内在不随它涨）；
//! 4. 弹性占位无视觉、不参与命中：点在它的余量上穿到它底下的节点。
//!
//! 字体走点阵供件（一字节 8 像素），尺寸全部可手算。

use berry_gfx::cmd::{Cmd, Color, CommandEncoder, DisplayList, GlyphPos};
use berry_ui::damage::RectI;
use berry_ui::desc::{ColProps, Props, RectProps, RowProps, SpacerProps, TextBuf, TextProps, TextStyle};
use berry_ui::layout::CrossAlign;
use berry_ui::theme::{ACCENT, WARNING};
use berry_gfx::font::FontSize;
use berry_ui::{NodeId, UiMain, ViewKind, ViewSpec};

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn row(gap: u32, w: Option<u32>, h: Option<u32>, cross: CrossAlign) -> ViewSpec {
    vspec(ViewKind::Row, Props::Row(RowProps { gap, w, h, cross }))
}

fn col(gap: u32, w: Option<u32>, h: Option<u32>, cross: CrossAlign) -> ViewSpec {
    vspec(ViewKind::Col, Props::Col(ColProps { gap, w, h, cross }))
}

fn flex(weight: u32) -> ViewSpec {
    vspec(ViewKind::Spacer, Props::Spacer(SpacerProps { flex: weight }))
}

/// 不透明色块（给定宽高——不随父）。
fn block(w: u32, h: u32, c: Color) -> ViewSpec {
    vspec(ViewKind::Rect, Props::Rect(RectProps { bg: c, w: Some(w), h: Some(h), radius: 0 }))
}

fn text(bytes: &[u8]) -> ViewSpec {
    vspec(
        ViewKind::Text,
        Props::Text(TextProps { style: TextStyle { fg: ACCENT, bg: None, scale: FontSize::S8x16, px_size: 0 }, text: TextBuf::new(bytes).unwrap() }),
    )
}

fn b(r: Result<RectI, berry_ui::UiError>) -> RectI {
    r.unwrap_or_else(|e| panic!("bounds 失败：{e:?}"))
}

/// 一行：[色块 50×20, 弹性占位, 色块 50×20]。返回 (行, 前件, 占位, 尾件)。
fn row_scene(w: u32, gap: u32, weight: u32) -> (UiMain, NodeId, NodeId, NodeId, NodeId) {
    let mut ui = UiMain::new(400, 100);
    let root = ui.root();
    let r = ui.add(root, row(gap, Some(w), Some(20), CrossAlign::Stretch)).unwrap();
    let head = ui.add(r, block(50, 20, ACCENT)).unwrap();
    let sp = ui.add(r, flex(weight)).unwrap();
    let tail = ui.add(r, block(50, 20, WARNING)).unwrap();
    ui.layout();
    (ui, r, head, sp, tail)
}

// ---------- ① 余量按权重分 ----------

/// 单枚弹性占位吃掉全部余量：尾件钉在行尾。
#[test]
fn single_flex_takes_all_free_space() {
    let (ui, _, head, sp, tail) = row_scene(300, 10, 1);
    assert_eq!(b(ui.bounds(head)), RectI::new(0, 0, 50, 20));
    // 余量 = 300 − 50 − 50 − 2×10 = 180；占位从 50 + 10 起。
    assert_eq!(b(ui.bounds(sp)), RectI::new(60, 0, 180, 20), "弹性占位 = 余量，十字轴拉满");
    assert_eq!(b(ui.bounds(tail)), RectI::new(250, 0, 50, 20), "尾件钉在行尾（300 − 50）");
}

/// 余量不被权重整除：累计取整，各份之和恰等于余量。
#[test]
fn weights_split_free_space_exactly() {
    let mut ui = UiMain::new(400, 100);
    let root = ui.root();
    // 余量 299 分三份（权重 1:1:1）→ 99 + 100 + 100。
    let r1 = ui.add(root, row(0, Some(301), Some(10), CrossAlign::Stretch)).unwrap();
    let a = ui.add(r1, block(1, 10, ACCENT)).unwrap();
    let s = [ui.add(r1, flex(1)).unwrap(), ui.add(r1, flex(1)).unwrap(), ui.add(r1, flex(1)).unwrap()];
    let z = ui.add(r1, block(1, 10, WARNING)).unwrap();
    // 余量 102 分两份（权重 1:3）→ 25 + 77。
    let r2 = ui.add(root, row(0, Some(102), Some(10), CrossAlign::Stretch)).unwrap();
    let s13 = [ui.add(r2, flex(1)).unwrap(), ui.add(r2, flex(3)).unwrap()];
    // 余量 100 分两份（权重 3:1）→ 75 + 25。
    // 权重和远大于余量（101 分给 1 与 1000）→ 0 + 101：细权重拿 0，不出负数、不丢像素。
    let r3 = ui.add(root, row(0, Some(100), Some(10), CrossAlign::Stretch)).unwrap();
    let s31 = [ui.add(r3, flex(3)).unwrap(), ui.add(r3, flex(1)).unwrap()];
    let r4 = ui.add(root, row(0, Some(101), Some(10), CrossAlign::Stretch)).unwrap();
    let s_big = [ui.add(r4, flex(1)).unwrap(), ui.add(r4, flex(1_000)).unwrap()];
    ui.layout();
    assert_eq!(b(ui.bounds(a)).w, 1);
    let w = |ui: &UiMain, n: NodeId| b(ui.bounds(n)).w;
    assert_eq!([w(&ui, s[0]), w(&ui, s[1]), w(&ui, s[2])], [99, 100, 100], "299 分三份");
    assert_eq!(b(ui.bounds(z)).x, 300, "尾件仍在行尾（301 − 1）");
    assert_eq!([w(&ui, s13[0]), w(&ui, s13[1])], [25, 77], "1:3");
    assert_eq!([w(&ui, s31[0]), w(&ui, s31[1])], [75, 25], "3:1");
    assert_eq!([w(&ui, s_big[0]), w(&ui, s_big[1])], [0, 101], "细权重拿 0");
}

/// 纵向同律：Col 里弹性占位吃掉纵向余量。
#[test]
fn column_flex_is_vertical() {
    let mut ui = UiMain::new(100, 400);
    let root = ui.root();
    let c = ui.add(root, col(0, Some(50), Some(200), CrossAlign::Stretch)).unwrap();
    let head = ui.add(c, block(50, 20, ACCENT)).unwrap();
    let sp = ui.add(c, flex(1)).unwrap();
    let tail = ui.add(c, block(50, 20, WARNING)).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(sp)), RectI::new(0, 20, 50, 160), "余量 200 − 20 − 20 = 160");
    assert_eq!(b(ui.bounds(tail)).y, 180, "尾件钉在列尾");
    assert_eq!(b(ui.bounds(head)).h, 20);
}

// ---------- ② 没有余量 ----------

/// 行装满时弹性占位是 0 宽：尾件照旧顺排出去（溢出行为不变）。
#[test]
fn no_free_space_gives_zero_width() {
    let mut ui = UiMain::new(400, 100);
    let root = ui.root();
    let r = ui.add(root, row(10, Some(100), Some(20), CrossAlign::Stretch)).unwrap();
    let head = ui.add(r, block(100, 20, ACCENT)).unwrap();
    let sp = ui.add(r, flex(1)).unwrap();
    let tail = ui.add(r, block(40, 20, WARNING)).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(sp)), RectI::new(110, 0, 0, 20), "余量为负 → 0 宽");
    assert_eq!(b(ui.bounds(head)), RectI::new(0, 0, 100, 20));
    assert_eq!(b(ui.bounds(tail)), RectI::new(120, 0, 40, 20), "尾件顺排（x = 100 + 2×gap）");
}

/// 权重 0 不是弹性子：仍是 0×0 占位，也不让所在行吃满分配域。
#[test]
fn zero_weight_is_not_flexible() {
    let mut ui = UiMain::new(400, 100);
    let root = ui.root();
    let outer = ui.add(root, col(0, Some(400), None, CrossAlign::Stretch)).unwrap();
    let r = ui.add(outer, row(8, None, Some(20), CrossAlign::Center)).unwrap();
    let head = ui.add(r, block(50, 20, ACCENT)).unwrap();
    let sp = ui.add(r, flex(0)).unwrap();
    let tail = ui.add(r, block(50, 20, WARNING)).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(r)), RectI::new(0, 0, 50 + 50 + 2 * 8, 20), "行宽 = 子内在之和（不吃满 400）");
    assert_eq!(b(ui.bounds(head)), RectI::new(0, 0, 50, 20));
    assert_eq!(b(ui.bounds(sp)), RectI::new(58, 10, 0, 0), "0×0 占位（十字轴 Center 折 y=10）");
    assert_eq!(b(ui.bounds(tail)).x, 66);
}

// ---------- ③ 主轴尺寸不定的行/列 ----------

/// 带弹性子的行自己不定宽时吃满分配域：尾件钉在父给的全宽的右缘。
#[test]
fn intrinsic_row_with_flex_fills_its_allocation() {
    let mut ui = UiMain::new(320, 64);
    let root = ui.root();
    let body = ui.add(root, col(0, Some(320), None, CrossAlign::Stretch)).unwrap();
    let r = ui.add(body, row(8, None, Some(32), CrossAlign::Center)).unwrap();
    let head = ui.add(r, text(b"Wi-Fi")).unwrap();
    let sp = ui.add(r, flex(1)).unwrap();
    let tail = ui.add(r, block(52, 32, WARNING)).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(r)), RectI::new(0, 0, 320, 32), "行吃满父给的 320");
    assert_eq!(b(ui.bounds(head)), RectI::new(0, 8, 40, 16), "十字轴 Center：5 字节 × 8 宽、32 行里竖直居中");
    assert_eq!(b(ui.bounds(sp)), RectI::new(48, 16, 212, 0), "余量 = 320 − 40 − 52 − 2×8 = 212");
    assert_eq!(b(ui.bounds(tail)).x, 268, "尾件钉右缘（320 − 52）");
}

/// 定尺寸照旧优先于弹性：行宽就是声明的值，弹性只在它里面分。
#[test]
fn declared_size_wins_over_flex() {
    let mut ui = UiMain::new(320, 64);
    let root = ui.root();
    let r = ui.add(root, row(0, Some(200), Some(20), CrossAlign::Stretch)).unwrap();
    let head = ui.add(r, block(20, 20, ACCENT)).unwrap();
    let sp = ui.add(r, flex(1)).unwrap();
    let tail = ui.add(r, block(20, 20, WARNING)).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(r)), RectI::new(0, 0, 200, 20), "行宽 = 声明的 200（不是视口 320）");
    assert_eq!(b(ui.bounds(head)).w, 20);
    assert_eq!(b(ui.bounds(sp)).w, 160);
    assert_eq!(b(ui.bounds(tail)).x, 180);
}

/// 内在不计弹性：父按「子内在」给高时，带弹性子的列拿不到余量——它的高度
/// 就是非弹性子之和，弹性占位 0 高。祖先的内在不随弹性子涨。
#[test]
fn intrinsic_size_ignores_flex() {
    let mut ui = UiMain::new(400, 300);
    let root = ui.root();
    // 外层 Row 十字轴 Start：内层列拿到的可用高 = 它自己的内在高。
    let outer = ui.add(root, row(0, Some(400), Some(300), CrossAlign::Start)).unwrap();
    let c = ui.add(outer, col(0, Some(30), None, CrossAlign::Stretch)).unwrap();
    let head = ui.add(c, block(30, 10, ACCENT)).unwrap();
    let sp = ui.add(c, flex(1)).unwrap();
    let tail = ui.add(c, block(30, 10, WARNING)).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(c)), RectI::new(0, 0, 30, 20), "列高 = 子内在之和 20");
    assert_eq!(b(ui.bounds(head)).y, 0);
    assert_eq!(b(ui.bounds(sp)), RectI::new(0, 10, 30, 0), "没有余量 → 0 高");
    assert_eq!(b(ui.bounds(tail)).y, 10);
}

// ---------- ④ 重排 ----------

/// 前件变宽：余量重算，占位变窄，尾件仍钉在行尾。
#[test]
fn relayout_recomputes_free_space() {
    let mut ui = UiMain::new(320, 64);
    let root = ui.root();
    let r = ui.add(root, row(8, Some(320), Some(32), CrossAlign::Stretch)).unwrap();
    let head = ui.add(r, text(b"Hi")).unwrap();
    let sp = ui.add(r, flex(1)).unwrap();
    let tail = ui.add(r, block(52, 32, WARNING)).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(sp)).w, 320 - 16 - 52 - 16);
    let longer = text(b"Sound");
    ui.set_props(head, longer.props).unwrap();
    let st = ui.layout();
    assert!(st.placed > 0, "前件换文触发重排");
    assert_eq!(b(ui.bounds(head)).w, 40, "5 字节 × 8");
    assert_eq!(b(ui.bounds(sp)).w, 320 - 40 - 52 - 16, "占位变窄 24");
    assert_eq!(b(ui.bounds(tail)), RectI::new(268, 0, 52, 32), "尾件不动，仍钉右缘");
}

/// 行宽不同：余量跟着变，尾件始终钉行尾。
#[test]
fn wider_row_gives_wider_spacer() {
    let (ui300, _, _, sp300, tail300) = row_scene(300, 10, 1);
    let (ui360, _, _, sp360, tail360) = row_scene(360, 10, 1);
    assert_eq!(b(ui300.bounds(sp300)).w, 180);
    assert_eq!(b(ui300.bounds(tail300)).x, 250);
    assert_eq!(b(ui360.bounds(sp360)).w, 240);
    assert_eq!(b(ui360.bounds(tail360)).x, 310);
}

// ---------- ⑤ 无视觉、不参与命中 ----------

/// 弹性占位不发射任何命令：命令流里只有两个色块与 Present。
#[test]
fn spacer_emits_no_commands() {
    let (mut ui, _, _, _, _) = row_scene(300, 10, 1);
    ui.drain_damage();
    ui.wake(0);
    let scr: &'static mut [GlyphPos] = Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 4].into_boxed_slice());
    let mut enc = CommandEncoder::new();
    ui.paint(scr, &mut enc);
    let dl: DisplayList<'static> = enc.finish();
    let cmds: Vec<&Cmd> = dl.iter().collect();
    assert_eq!(cmds.len(), 3, "两个色块 + Present（占位无视觉）");
    assert!(matches!(cmds.last(), Some(Cmd::Present { .. })));
}

/// 点在占位的余量上：命中的是它底下的行，不是占位自己。
#[test]
fn spacer_is_transparent_to_hits() {
    let (ui, r, head, sp, tail) = row_scene(300, 10, 1);
    assert_eq!(ui.node_at(150, 10), Some(r), "占位余量上的点穿到行");
    assert_ne!(ui.node_at(150, 10), Some(sp));
    assert_eq!(ui.node_at(10, 10), Some(head), "前件照常命中");
    assert_eq!(ui.node_at(260, 10), Some(tail), "尾件照常命中");
}

/// Stack 里的占位不走弹性：整幅铺满叠层（叠层语义不变），叠层的内在也不随它涨。
#[test]
fn spacer_in_stack_still_fills() {
    let mut ui = UiMain::new(100, 80);
    let root = ui.root();
    // 十字轴 Start 的列：叠层拿到的是它自己的内在（非占位子的 max）。
    let c = ui.add(root, col(0, Some(100), None, CrossAlign::Start)).unwrap();
    let st = ui
        .add(c, vspec(ViewKind::Stack, Props::Stack(berry_ui::desc::StackProps { align: berry_ui::desc::StackAlign::Start })))
        .unwrap();
    let a = ui.add(st, block(30, 20, ACCENT)).unwrap();
    let sp = ui.add(st, flex(1)).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(st)), RectI::new(0, 0, 30, 20), "叠层内在 = 非占位子的 max");
    assert_eq!(b(ui.bounds(a)), RectI::new(0, 0, 30, 20));
    assert_eq!(b(ui.bounds(sp)), RectI::new(0, 0, 30, 20), "占位整幅铺满叠层");
}

// ---------- ⑥ 运行期 set_flex 作用于内在型叶 / 容器十字轴内在 ----------

/// `set_flex` 承诺「任意 kind 都可弹性」：内在型叶（Input/Slider/Edit/文字）与 Grid 在 Row/Col 里
/// 设了弹性权重后，沿父容器主轴吃满所分余量、另一轴保持自身内在尺寸（不误触发十字轴拉伸）；
/// 不在 Row/Col 里时没有余量可分，保持内在尺寸。
#[test]
fn set_flex_stretches_leaf_widgets_along_main_axis_only() {
    use berry_ui::desc::{
        CollapseProps, EditProps, GridProps, InputKind, InputProps, ListProps, PadProps, ScrollProps, SliderProps, TabsProps,
    };
    // 1. 水平 Row(400×100, Stretch)：[20px, Input(flex=1), Slider(flex=1), 20px]
    //    余量 = 360，各得 180 宽；两叶保持各自内在高（48 与 44），不被拉满 100。
    let mut ui = UiMain::new(400, 400);
    let root = ui.root();
    let r = ui.add(root, row(0, Some(400), Some(100), CrossAlign::Stretch)).unwrap();
    let h0 = ui.add(r, block(20, 20, ACCENT)).unwrap();
    let inp = ui
        .add(
            r,
            vspec(
                ViewKind::Input,
                Props::Input(InputProps {
                    placeholder: TextBuf::new(b"x").unwrap(),
                    max_len: 16,
                    input_kind: InputKind::Text,
                }),
            ),
        )
        .unwrap();
    let sld = ui
        .add(
            r,
            vspec(
                ViewKind::Slider,
                Props::Slider(SliderProps { value: 500, min: 0, max: 1000, on_change: 0 }),
            ),
        )
        .unwrap();
    let h1 = ui.add(r, block(20, 20, WARNING)).unwrap();
    ui.set_flex(inp, 1).unwrap();
    ui.set_flex(sld, 1).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(h0)), RectI::new(0, 0, 20, 20));
    assert_eq!(b(ui.bounds(inp)), RectI::new(20, 0, 180, 48), "Input 沿主轴吃余量 180，高保内在 48");
    assert_eq!(b(ui.bounds(sld)), RectI::new(200, 0, 180, 44), "Slider 沿主轴吃余量 180，高保内在 44");
    assert_eq!(b(ui.bounds(h1)), RectI::new(380, 0, 20, 20));

    // 2. 竖向 Col(300×300, Stretch)：[20px, Edit(flex=1), 20px]
    //    余量 = 260，Edit 宽保内在 200，高吃余量 260（原滞留在 96）。
    let mut ui = UiMain::new(300, 300);
    let root = ui.root();
    let c = ui.add(root, col(0, Some(300), Some(300), CrossAlign::Stretch)).unwrap();
    let _top = ui.add(c, block(50, 20, ACCENT)).unwrap();
    let ed = ui
        .add(
            c,
            vspec(
                ViewKind::Edit,
                Props::Edit(EditProps {
                    placeholder: TextBuf::new(b"").unwrap(),
                    max_len: 32,
                    max_lines: 0,
                    readonly: false,
                }),
            ),
        )
        .unwrap();
    let bot = ui.add(c, block(50, 20, WARNING)).unwrap();
    ui.set_flex(ed, 1).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(ed)), RectI::new(0, 20, 200, 260), "Edit 沿主轴吃余量 260，宽保内在 200");
    assert_eq!(b(ui.bounds(bot)), RectI::new(0, 280, 50, 20));

    // 3. 竖向 Col(200×300, Stretch) 里 Grid(h=None) 设 flex=1：吃满扣掉后面 40 高的行之后的 260；
    //    宽随 Stretch 吃满 200，后面的行从 y=260 起。
    let mut ui = UiMain::new(200, 300);
    let root = ui.root();
    let c = ui.add(root, col(0, Some(200), Some(300), CrossAlign::Stretch)).unwrap();
    let g = ui
        .add(
            c,
            vspec(
                ViewKind::Grid,
                Props::Grid(GridProps { cols: 2, rows: 2, gap: 0, cross: CrossAlign::Stretch, w: None, h: None }),
            ),
        )
        .unwrap();
    let cell = ui.add(g, block(40, 30, ACCENT)).unwrap();
    ui.set_flex(g, 1).unwrap();
    let r = ui.add(c, row(0, Some(200), Some(40), CrossAlign::Center)).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(g)), RectI::new(0, 0, 200, 260), "flex Grid 吃满剩余 260 高度");
    assert_eq!(b(ui.bounds(cell)), RectI::new(0, 0, 40, 30), "定尺寸的格子仍按自己的 40×30 摆在网格原点");
    assert_eq!(b(ui.bounds(r)), RectI::new(0, 260, 200, 40), "后面的行紧跟在吃满的 Grid 之后");

    // 4. 不在 Row/Col 里的叶设了弹性权重也不撑：Pad / Grid / Tabs / Scroll / Collapse / List / 叠层都不分
    //    主轴余量，输入框保持 200×48 的内在尺寸（逐个父容器钉）。页签条自带一块 300 宽的兄弟面板——
    //    它自己的宽取自子，只放一个 200 宽的子时分不出「撑没撑」。
    let parents: [(&str, ViewSpec, bool); 7] = [
        ("Pad", vspec(ViewKind::Pad, Props::Pad(PadProps { all: 0 })), false),
        (
            "Grid",
            vspec(ViewKind::Grid, Props::Grid(GridProps { cols: 1, rows: 1, gap: 0, cross: CrossAlign::Stretch, w: None, h: None })),
            false,
        ),
        ("Tabs", vspec(ViewKind::Tabs, Props::Tabs(TabsProps { tab_count: 1, active: 0, on_switch: 0 })), true),
        ("Scroll", vspec(ViewKind::Scroll, Props::Scroll(ScrollProps { content_height: 0, offset_y: 0 })), false),
        ("Collapse", vspec(ViewKind::Collapse, Props::Collapse(CollapseProps { expanded: true, on_toggle: 0 })), false),
        ("List", vspec(ViewKind::List, Props::List(ListProps { item_count: 1, item_height: 100 })), false),
        (
            "Stack",
            vspec(ViewKind::Stack, Props::Stack(berry_ui::desc::StackProps { align: berry_ui::desc::StackAlign::Start })),
            false,
        ),
    ];
    for (name, parent, wide_sibling) in parents {
        let mut ui = UiMain::new(400, 300);
        let root = ui.root();
        let host = ui.add(root, parent).unwrap();
        if wide_sibling {
            ui.add(host, block(300, 20, ACCENT)).unwrap();
        }
        let plain = ui
            .add(
                host,
                vspec(
                    ViewKind::Input,
                    Props::Input(InputProps { placeholder: TextBuf::new(b"x").unwrap(), max_len: 16, input_kind: InputKind::Text }),
                ),
            )
            .unwrap();
        ui.set_flex(plain, 1).unwrap();
        ui.layout();
        let r = b(ui.bounds(plain));
        assert_eq!((r.w, r.h), (200, 48), "{name} 之下没有主轴余量可分：输入框保内在尺寸，实得 {r:?}");
    }

    // 5. 水平 Row(300×40, Center)：[Text "ab"（内在 16×16，flex=1），块 24×24]。
    //    文字的框沿主轴吃掉扣掉块之后的 276，字仍从框左沿起排；高保内在 16、十字轴居中。
    let mut ui = UiMain::new(300, 40);
    let root = ui.root();
    let r = ui.add(root, row(0, Some(300), Some(40), CrossAlign::Center)).unwrap();
    let label = ui.add(r, text(b"ab")).unwrap();
    let tail = ui.add(r, block(24, 24, WARNING)).unwrap();
    ui.set_flex(label, 1).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(label)), RectI::new(0, 12, 276, 16), "flex 文字的框吃满 276 宽，高保内在 16");
    assert_eq!(b(ui.bounds(tail)), RectI::new(276, 8, 24, 24), "尾件钉在行尾");
}

/// 弹性子只跳过主轴内在累加，十字轴仍计入容器的 max：
/// - 自动高的 Row 里全是 flex 列时，行高取最高的列（不再塌成 0 致子负偏移并被下一行覆盖）；
/// - 自动宽的 Col 里有更宽的 flex 子时，列宽取到该子宽，而主轴内在高仍不计该 flex 子；
/// - 自动宽的 Row 的主轴内在仍不计 flex 子（原有规则不动）。
#[test]
fn flex_children_contribute_to_cross_axis_intrinsic_size_but_not_main_axis() {
    // 1. 外层 Col(400) 里放自动高 Row(gap=8, w=None, h=None, Center)，内含两个 flex 列（高 60 与 40），
    //    下面紧跟一个兄弟块。
    let mut ui = UiMain::new(400, 200);
    let root = ui.root();
    let outer = ui.add(root, col(0, Some(400), None, CrossAlign::Stretch)).unwrap();
    let r = ui.add(outer, row(8, None, None, CrossAlign::Center)).unwrap();
    let left = ui.add(r, col(0, None, None, CrossAlign::Start)).unwrap();
    ui.add(left, block(50, 60, ACCENT)).unwrap();
    let right = ui.add(r, col(0, None, None, CrossAlign::Start)).unwrap();
    ui.add(right, block(50, 40, WARNING)).unwrap();
    ui.set_flex(left, 1).unwrap();
    ui.set_flex(right, 1).unwrap();
    let below = ui.add(outer, block(100, 20, ACCENT)).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(r)), RectI::new(0, 0, 400, 60), "自动高 Row 必须按 flex 子十字轴最大高取 60");
    assert_eq!(b(ui.bounds(left)), RectI::new(0, 0, 196, 60));
    assert_eq!(b(ui.bounds(right)), RectI::new(204, 10, 196, 40));
    assert_eq!(b(ui.bounds(below)), RectI::new(0, 60, 100, 20), "下面的兄弟从 y=60 起，不覆盖行");

    // 2. 外层 Row(400×200, Start) 里放自动宽/自动高 Col(Start)，含一个固定子 40×25 与一个更宽的
    //    flex 子 80×30：列宽应吃下 flex 子的十字轴 80，而列高仍只计固定子的主轴 25（主轴不计弹性）。
    let mut ui = UiMain::new(400, 200);
    let root = ui.root();
    let outer = ui.add(root, row(0, Some(400), Some(200), CrossAlign::Start)).unwrap();
    let c = ui.add(outer, col(0, None, None, CrossAlign::Start)).unwrap();
    let fixed = ui.add(c, block(40, 25, ACCENT)).unwrap();
    let wide_flex = ui.add(c, block(80, 30, WARNING)).unwrap();
    ui.set_flex(wide_flex, 1).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(c)), RectI::new(0, 0, 80, 25), "Col 宽取十字轴 max=80，高保主轴内在=25（不计 flex 子 30）");
    assert_eq!(b(ui.bounds(fixed)), RectI::new(0, 0, 40, 25));

    // 3. 外层 Col(200, Start) 里放自动宽 Row(h=None)：[固定块 30×20, flex 块 50×34]。
    //    行的主轴内在（宽）仍只计固定子 30；十字轴（高）计入 flex 子取 34。
    let mut ui = UiMain::new(200, 200);
    let root = ui.root();
    let outer = ui.add(root, col(0, Some(200), None, CrossAlign::Start)).unwrap();
    let r = ui.add(outer, row(0, None, None, CrossAlign::Stretch)).unwrap();
    let fixed = ui.add(r, block(30, 20, ACCENT)).unwrap();
    let fx = ui.add(r, block(50, 34, WARNING)).unwrap();
    ui.set_flex(fx, 1).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(r)), RectI::new(0, 0, 30, 34), "自动尺寸的 Row：宽不计 flex 子（30），高计入（34）");
    assert_eq!(b(ui.bounds(fixed)), RectI::new(0, 0, 30, 20));
    assert_eq!(b(ui.bounds(fx)), RectI::new(30, 0, 50, 34), "没有余量时分到 0，定尺寸的块仍按自己的 50×34 摆");
}
