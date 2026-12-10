//! GUI-6 段A D28 供给槽制：TextMetrics/IconSource 缝 + Monospace 逐位
//! 复刻（既有 layout 测零漂的生命线）+ 槽注入随行 + 默认空图标件。
//! 痛点⑥根修（03 号 §1.3-3）：ProportionalTextMetrics 比例供件——三档
//! 恒等等宽、HD 档真实比例宽 + set_text 等长换文判据改经内在宽比对。
//!
//! 确定性：全值级断言（cell 档位 FontSize 单源对拍、bounds 值级）。

use berry_gfx::cmd::Color;
use berry_gfx::font::FontSize;
use berry_ui::damage::RectI;
use berry_ui::desc::{ChipProps, ColProps, Props, RectProps, RowProps, TextProps, TextStyle, ViewKind, ViewSpec};
use berry_ui::layout::CrossAlign;
use berry_ui::metrics::{
    EmptyIconSource, IconSource, MonospaceTextMetrics, ProportionalTextMetrics, TextMetrics,
};
use berry_ui::{Density, KindGeom, NodeId, TextBuf, UiMain};

fn text_spec(bytes: &[u8], scale: FontSize) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Text,
        key: 0,
        props: Props::Text(TextProps {
            style: TextStyle { fg: Color { r: 9, g: 9, b: 9 }, bg: None, scale, px_size: 0 },
            text: TextBuf::new(bytes).unwrap(),
        }),
    }
}

#[test]
fn monospace_replicates_len_times_cell_all_tiers() {
    // MonospaceTextMetrics 逐位复刻现状 Text 内在测量（宽 = len × cell_w、
    // 高 = cell_h；scale id = 档位序号 0/1/2——与 desc wire 域同序）。
    let tm = MonospaceTextMetrics;
    for (id, fs) in [(0u8, FontSize::S8x16), (1, FontSize::S16x32), (2, FontSize::S24x48), (3, FontSize::S32x48)] {
        let (w, h) = tm.measure(b"berry", id);
        assert_eq!(w, (5 * fs.cell_w()) as u32, "宽 = len × cell_w（档 {id}）");
        assert_eq!(h, fs.cell_h() as u32, "高 = cell_h（档 {id}）");
    }
}

/// cell 宽 ×2 供件——自定义度量经槽随行。
struct Wide2(MonospaceTextMetrics);

impl TextMetrics for Wide2 {
    fn measure(&self, text: &[u8], scale: u8) -> (u32, u32) {
        let (w, h) = self.0.measure(text, scale);
        (w.saturating_mul(2), h)
    }
}

static WIDE2: Wide2 = Wide2(MonospaceTextMetrics);

#[test]
fn text_metrics_slot_swaps_intrinsic_measurement() {
    let mut ui = UiMain::new(100, 100);
    let root = ui.root();
    let col = ui
        .add(root, ViewSpec { kind: ViewKind::Col, key: 0, props: Props::Col(ColProps { gap: 0, w: None, h: None, cross: berry_ui::layout::CrossAlign::Stretch }) })
        .unwrap();
    let t = ui.add(col, text_spec(b"hi", FontSize::S8x16)).unwrap();
    ui.layout();
    assert_eq!(ui.bounds(t).unwrap(), RectI::new(0, 0, 16, 16), "默认 Monospace：2×8=16 宽");

    // 换 ×2 供件 + 触发重测（set_viewport 全量置脏）→ 内在宽随供件变
    ui.set_text_metrics(&WIDE2);
    ui.set_viewport(100, 100);
    ui.drain_damage();
    ui.layout();
    assert_eq!(ui.bounds(t).unwrap(), RectI::new(0, 0, 32, 16), "×2 供件经槽生效（D28）");
}

#[test]
fn empty_icon_source_defaults_none() {
    // 默认供件：dims/pixels 恒 None（资源未注册 = 空绘不炸的供给面）；
    // 槽注入 + 未注册 Icon 走 layout → 零几何不炸（R3-5：原尾断言
    // viewport==(8,8) 与供件无因果恒真——改钉 layout 行为面，与
    // offscreen 的 paint 面互补成两半）。
    let src = EmptyIconSource;
    assert_eq!(src.dims(0), None);
    assert_eq!(src.pixels(0), None);
    static E: EmptyIconSource = EmptyIconSource;
    let mut ui = UiMain::new(8, 8);
    ui.set_icon_source(&E);
    let root = ui.root();
    let icon = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Icon,
                key: 0,
                props: Props::Icon(berry_ui::desc::IconProps {
                    id: 5, // 未注册（EmptyIconSource 恒 None）
                    fg: Color { r: 1, g: 2, b: 3 },
                    w: None,
                    h: None,
                }),
            },
        )
        .unwrap();
    ui.layout();
    assert_eq!(ui.bounds(icon).unwrap(), RectI::new(0, 0, 0, 0), "dims 缺 → 零几何（空供件静默档——不炸不 assert）");
}

// ---------- 痛点⑥：ProportionalTextMetrics 比例供件（03 号 §1.3-3） ----------

static PROP: ProportionalTextMetrics = ProportionalTextMetrics;

/// 等宽供件句柄（判据对照面）。
static MONO: MonospaceTextMetrics = MonospaceTextMetrics;

#[test]
fn proportional_equals_monospace_on_bitmap_tiers() {
    // 三档点阵（advance 缺省 = cell_w）：比例供件与等宽供件**逐值恒等**
    // ——换装无三档回归面（零漂移钉板；全域字节含域外/控制字节）。
    let texts: [&[u8]; 5] = [b"", b"hi", b"Browser Settings", b"\x00\x7f\xff", b"~~~~~~~~~~"];
    for (id, fs) in [(0u8, FontSize::S8x16), (1, FontSize::S16x32), (2, FontSize::S24x48)] {
        for t in texts {
            assert_eq!(
                PROP.measure(t, id),
                MONO.measure(t, id),
                "三档恒等（档 {id}，{t:?}）"
            );
            assert_eq!(PROP.measure(t, id).1, fs.cell_h() as u32);
        }
    }
}

#[test]
fn proportional_hd_true_advance_width() {
    // HD 档（Noto Sans CJK 比例源）：真实比例宽——03 号 §1.1 实测重实
    // 现（等宽 16×32=512px vs 比例 269px；'i'×3 = 27px vs 96px）。
    let (w, h) = PROP.measure(b"Browser Settings", 3);
    assert_eq!((w, h), (269, 48), "'Browser Settings' HD 比例宽 = 269×48");
    assert_eq!(MONO.measure(b"Browser Settings", 3).0, 512, "等宽对照 = 512");
    assert_eq!(PROP.measure(b"iii", 3).0, 27, "'i'×3 = 3×9");
    // 空串零宽（两供件同律）。
    assert_eq!(PROP.measure(b"", 3), (0, 48));
}

#[test]
fn proportional_slot_swaps_hd_bounds() {
    // 槽换装生效（D28 同款）：HD 文本内在宽 512（默认 Monospace）→
    // 换比例供件 + 全量置脏重测 → 269。
    let mut ui = UiMain::new(640, 64);
    let root = ui.root();
    let t = ui.add(root, text_spec(b"Browser Settings", FontSize::S32x48)).unwrap();
    ui.layout();
    assert_eq!(ui.bounds(t).unwrap(), RectI::new(0, 0, 512, 48), "默认等宽 512");
    ui.set_text_metrics(&PROP);
    ui.set_viewport(640, 64);
    ui.drain_damage();
    ui.layout();
    assert_eq!(ui.bounds(t).unwrap(), RectI::new(0, 0, 269, 48), "比例供件 269");
}

#[test]
fn set_text_equal_len_wide_change_remeasures_under_proportional() {
    // R2-8 演化面（03 号 §1.2-4 架构注记收口）：比例供件下等长换文不再
    // 蕴含等宽——"ii"（2×9=18）→ "WW"（2×30=60）等长但宽变，set_text
    // 须走 GEOM 重测分支（bounds 随之变）；等宽供件下同长换文 bounds
    // 零漂移（v1 三态判据行为保留）。
    let mut ui = UiMain::new(640, 64);
    let root = ui.root();
    let t = ui.add(root, text_spec(b"ii", FontSize::S32x48)).unwrap();
    ui.set_text_metrics(&PROP);
    ui.set_viewport(640, 64);
    ui.drain_damage();
    ui.layout();
    assert_eq!(ui.bounds(t).unwrap(), RectI::new(0, 0, 18, 48), "ii = 2×9");

    // 等长换文宽变（ii→WW）：内在宽 18→60——GEOM 分支重测（若判据仍
    // 假设等长即等宽，此处 bounds 将滞留 18 = 漂移咬点）。
    ui.set_text(t, b"WW").unwrap();
    ui.layout();
    assert_eq!(ui.bounds(t).unwrap(), RectI::new(0, 0, 60, 48), "WW = 2×30 → 重测生效");

    // 等宽供件 + 等宽档对照：等长换文 bounds 零漂移（v1 三态判据行为
    // 保留——bench_s7 项 5 纯 PAINT 面的同值对照）。
    ui.set_text_metrics(&MONO);
    ui.set_viewport(640, 64);
    ui.drain_damage();
    ui.layout();
    let t2 = ui.add(root, text_spec(b"hi", FontSize::S8x16)).unwrap();
    ui.layout();
    let before = ui.bounds(t2).unwrap();
    ui.set_text(t2, b"oy").unwrap(); // 等长换文（S8x16 等宽档）
    ui.layout();
    assert_eq!(ui.bounds(t2).unwrap(), before, "等宽供件等长换文 bounds 零漂移（v1 判据保留）");
}

/// 带连续像素字号的 Text 规格（`px` 0 = 走档位量宽；非 0 = 走像素量宽）。
fn sized_text(bytes: &[u8], scale: FontSize, px: u16) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Text,
        key: 0,
        props: Props::Text(TextProps {
            style: TextStyle { fg: Color { r: 9, g: 9, b: 9 }, bg: None, scale, px_size: px },
            text: TextBuf::new(bytes).unwrap(),
        }),
    }
}

/// `set_props` 面同律：B 面（s7）的 `props_diff` Text 行把「等长换文」判成纯 PAINT，
/// 前提是度量等宽——比例供件下等长不等宽（"ii" 18 → "WW" 60），不比宽就不重测：
/// 文字的界滞留在 18、后面的兄弟不让位，而字形已经画到 60。A 面 `props_geom_equal`
/// 对 Text 比字节，本来就重排——两面同绿。
#[test]
fn set_props_equal_len_wide_change_remeasures_under_proportional() {
    // 三条量宽路各钉一遍：档位路（px_size 0 → 档位量宽）、连续像素路（px_size 34 →
    // 像素量宽，比例供件折到 HD 档）、带全局字号比例的连续像素路（24 × 1500‰ = 36 →
    // 同样折到 HD 档；不乘比例则 24 折到等宽档，宽不变——比宽须与布局量宽同一份 em）。
    for (scale, px, permille) in
        [(FontSize::S32x48, 0u16, 1000u16), (FontSize::S32x48, 34u16, 1000u16), (FontSize::S16x32, 24u16, 1500u16)]
    {
        let mut ui = UiMain::new(640, 64);
        let _ = ui.set_font_scale(permille);
        let root = ui.root();
        let row = ui
            .add(
                root,
                ViewSpec {
                    kind: ViewKind::Row,
                    key: 0,
                    props: Props::Row(RowProps { gap: 0, w: None, h: None, cross: CrossAlign::Start }),
                },
            )
            .unwrap();
        let t = ui.add(row, sized_text(b"ii", scale, px)).unwrap();
        let tail = ui
            .add(
                row,
                ViewSpec {
                    kind: ViewKind::Rect,
                    key: 0,
                    props: Props::Rect(RectProps { bg: Color { r: 1, g: 2, b: 3 }, w: Some(8), h: Some(8), radius: 0 }),
                },
            )
            .unwrap();
        ui.set_text_metrics(&PROP);
        ui.set_viewport(640, 64);
        ui.drain_damage();
        ui.layout();
        assert_eq!(ui.bounds(t).unwrap().w, 18, "ii = 2×9（px_size {px}）");
        assert_eq!(ui.bounds(tail).unwrap().x, 18, "兄弟贴在文字右侧");

        // 等长换文宽变（ii→WW）：内在宽 18→60——须重测，兄弟让位到 60。
        ui.set_props(t, sized_text(b"WW", scale, px).props).unwrap();
        let st = ui.layout();
        assert!(st.measured > 0, "宽变须重测（px_size {px}）");
        assert_eq!(ui.bounds(t).unwrap().w, 60, "WW = 2×30 → 重测生效（px_size {px}）");
        assert_eq!(ui.bounds(tail).unwrap().x, 60, "兄弟让位（px_size {px}）");

        // 等宽供件对照：等长换文 bounds 零漂移（v1 判据保留）。B 面另钉「等长等宽 =
        // 纯 PAINT 零重测」；A 面对换文照旧全量重排（现状保留）。
        ui.set_text_metrics(&MONO);
        ui.set_viewport(640, 64);
        ui.drain_damage();
        ui.layout();
        let t2 = ui.add(root, sized_text(b"hi", scale, px)).unwrap();
        ui.layout();
        let before = ui.bounds(t2).unwrap();
        ui.set_props(t2, sized_text(b"oy", scale, px).props).unwrap(); // 等长换文（等宽供件）
        let st = ui.layout();
        assert_eq!(ui.bounds(t2).unwrap(), before, "等宽供件等长换文 bounds 零漂移（v1 判据保留，px_size {px}）");
        #[cfg(feature = "s7")]
        assert_eq!(st.measured, 0, "等长等宽：纯 PAINT 零重测（px_size {px}）");
    }
}

/// 带标签的 Chip 规格。
fn chip_spec(label: &[u8], selected: bool, on_tap: u32) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Chip,
        key: 0,
        props: Props::Chip(ChipProps { label: TextBuf::new(label).unwrap(), selected, on_tap }),
    }
}

/// 一枚 Chip（标签 `label`）带一个贴右侧的兄弟：密度 `d`、字号比例 `permille`、比例供件下排好。
fn chip_row(d: Density, permille: u16, label: &[u8]) -> (UiMain, NodeId, NodeId) {
    let mut ui = UiMain::new(640, 200);
    let _ = ui.set_density(d);
    let _ = ui.set_font_scale(permille);
    let root = ui.root();
    let row = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Row,
                key: 0,
                props: Props::Row(RowProps { gap: 0, w: None, h: None, cross: CrossAlign::Start }),
            },
        )
        .unwrap();
    let chip = ui.add(row, chip_spec(label, false, 7)).unwrap();
    let tail = ui
        .add(
            row,
            ViewSpec {
                kind: ViewKind::Rect,
                key: 0,
                props: Props::Rect(RectProps { bg: Color { r: 1, g: 2, b: 3 }, w: Some(8), h: Some(8), radius: 0 }),
            },
        )
        .unwrap();
    ui.set_text_metrics(&PROP);
    ui.set_viewport(640, 200);
    ui.drain_damage();
    ui.layout();
    (ui, chip, tail)
}

/// Chip 行同律（s7 面 `props_diff` 新补的 Chip 行；A 面 `props_geom_equal` 对照）：标签是
/// Chip 的内在宽，等长换文与 Text 同律——比例供件下等长不等宽（"ii" 18 → "WW" 60），
/// 不比宽就不重测：胶囊滞留旧宽、兄弟不让位。另钉 selected 是纯绘（不重排、只标脏自己
/// 的界）、on_tap 是动作 id（B 面不置位；A 面照旧同界重绘，现状浪费保留）。
#[test]
fn chip_set_props_label_width_selection_and_action() {
    let d = Density::new(5, 2);
    let pad = KindGeom::at(d).chip_pad_x as i32;

    // (1) 连续像素路：密度 5/2 的标签 em = 14 × 5/2 = 35 → 比例供件折到 HD 档（比例宽）。
    //     等长换文宽变（ii→WW）：内在宽 18→60——须重测，兄弟让位。
    let (mut ui, chip, tail) = chip_row(d, 1000, b"ii");
    assert_eq!(ui.bounds(chip).unwrap().w, 18 + pad, "ii 标签宽 18 + 两侧留白");
    assert_eq!(ui.bounds(tail).unwrap().x, 18 + pad, "兄弟贴在 Chip 右侧");
    ui.set_props(chip, chip_spec(b"WW", false, 7).props).unwrap();
    let _m = ui.layout().measured;
    assert_eq!(ui.bounds(chip).unwrap().w, 60 + pad, "WW = 2×30 → 重测生效");
    assert_eq!(ui.bounds(tail).unwrap().x, 60 + pad, "兄弟让位");
    #[cfg(feature = "s7")]
    assert!(_m > 0, "宽变须重测");

    // (2) 带全局字号比例的连续像素路：35 × 1200‰ = 42 → 比例供件折到点阵档（等宽）。
    //     等长等宽 = 纯 PAINT：界不动、零重测。比宽若不乘比例（仍按 35 折到 HD 档），
    //     这里会被误判成宽变——比宽用的 em 须与布局量宽同一份。
    let (mut ui, chip, tail) = chip_row(d, 1200, b"ii");
    let (before, tail_before) = (ui.bounds(chip).unwrap(), ui.bounds(tail).unwrap());
    ui.set_props(chip, chip_spec(b"WW", false, 7).props).unwrap();
    let _m = ui.layout().measured;
    assert_eq!(ui.bounds(chip).unwrap(), before, "等长等宽 bounds 零漂移（字号比例 1200‰）");
    assert_eq!(ui.bounds(tail).unwrap(), tail_before, "兄弟不动（字号比例 1200‰）");
    #[cfg(feature = "s7")]
    assert_eq!(_m, 0, "等长等宽：纯 PAINT 零重测（字号比例 1200‰）");

    // (3) 档位路：整数密度 1× 的标签走 S8x16 档（等宽）——同上，纯 PAINT。
    let (mut ui, chip, tail) = chip_row(Density::ONE, 1000, b"ii");
    let (before, tail_before) = (ui.bounds(chip).unwrap(), ui.bounds(tail).unwrap());
    ui.set_props(chip, chip_spec(b"WW", false, 7).props).unwrap();
    let _m = ui.layout().measured;
    assert_eq!(ui.bounds(chip).unwrap(), before, "等长等宽 bounds 零漂移（档位路）");
    assert_eq!(ui.bounds(tail).unwrap(), tail_before, "兄弟不动（档位路）");
    #[cfg(feature = "s7")]
    assert_eq!(_m, 0, "等长等宽：纯 PAINT 零重测（档位路）");

    // (4) 选中态：底色与字色都在自己的界内换——不重排、只标脏自己这一块（不沿父链）。
    ui.drain_damage();
    let before = ui.bounds(chip).unwrap();
    ui.set_props(chip, chip_spec(b"WW", true, 7).props).unwrap();
    assert_eq!(ui.layout().measured, 0, "选中态不重排");
    assert_eq!(ui.bounds(chip).unwrap(), before, "选中态不改界");
    let dmg = ui.drain_damage();
    let rects: Vec<_> = dmg.rects[..usize::from(dmg.count)]
        .iter()
        .filter(|r| r.w > 0 && r.h > 0)
        .map(|r| (r.x as i32, r.y as i32, r.w as i32, r.h as i32))
        .collect();
    assert_eq!(rects, vec![(before.x, before.y, before.w, before.h)], "只标脏 Chip 自己的界");

    // (5) on_tap：动作 id，不进几何也不进落笔——B 面零位置位、零标脏。
    ui.set_props(chip, chip_spec(b"WW", true, 9).props).unwrap();
    assert_eq!(ui.layout().measured, 0, "on_tap 不重排");
    assert_eq!(ui.bounds(chip).unwrap(), before, "on_tap 不改界");
    #[cfg(feature = "s7")]
    assert_eq!(ui.drain_damage().count, 0, "on_tap 零标脏");
}

/// 五行同律（s7 面 `props_diff` 的 Progress / Check / Divider / Badge / Card 行）：结账后的
/// 帧上，纯绘变只标脏自己的界、不沿父链、零重测；同值 `set_props` 零操作（损伤面空）。
/// `tests/widgets*.rs` 里那五处只钉了「零重测」——那些测试中途不清损伤面，父链的大矩形
/// 一直留在里面，少记一位纯绘也照样画得出来（把 Progress 的 value 位摘掉，那三件测试全绿）；
/// 这里把损伤面钉死。
#[cfg(feature = "s7")]
#[test]
fn five_rows_paint_only_set_props_dirty_own_rect_only() {
    use berry_ui::desc::{BadgeProps, CardProps, CheckProps, DividerProps, ProgressProps, ProgressStyle};

    fn spec(kind: ViewKind, props: Props) -> ViewSpec {
        ViewSpec { kind, key: 0, props }
    }
    /// 节点自己的界（损伤矩形同型：i32 四元组）。
    fn own(ui: &UiMain, n: NodeId) -> (i32, i32, i32, i32) {
        let b = ui.bounds(n).unwrap();
        (b.x, b.y, b.w, b.h)
    }
    /// 取走损伤面里的非空矩形。
    fn dmg(ui: &mut UiMain) -> Vec<(i32, i32, i32, i32)> {
        let d = ui.drain_damage();
        d.rects[..usize::from(d.count)]
            .iter()
            .filter(|r| r.w > 0 && r.h > 0)
            .map(|r| (r.x as i32, r.y as i32, r.w as i32, r.h as i32))
            .collect()
    }
    let progress = |value, style| Props::Progress(ProgressProps { value, style });
    let check = |checked| Props::Check(CheckProps { checked, on_change: 21 });
    let divider = |inset_start, inset_end| {
        Props::Divider(DividerProps { thickness: 4, inset_start, inset_end })
    };
    let badge = |count| Props::Badge(BadgeProps { count, show_dot: false });
    let card = |elevation| Props::Card(CardProps { elevation, corner_radius: 8 });

    // Stretch：Divider 没有内在宽（宽恒随父），Start 对齐下它是零宽、界空。
    let mut ui = UiMain::new(320, 240);
    let root = ui.root();
    let col = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Col,
                key: 0,
                props: Props::Col(ColProps { gap: 8, w: None, h: None, cross: CrossAlign::Stretch }),
            },
        )
        .unwrap();
    let prg = ui.add(col, spec(ViewKind::Progress, progress(300, ProgressStyle::Linear))).unwrap();
    let chk = ui.add(col, spec(ViewKind::Check, check(false))).unwrap();
    let dv = ui.add(col, spec(ViewKind::Divider, divider(0, 0))).unwrap();
    let bdg = ui.add(col, spec(ViewKind::Badge, badge(5))).unwrap();
    let crd = ui.add(col, spec(ViewKind::Card, card(2))).unwrap();
    // Card 只聚子：给它一个 8×16 的子，界才非空。
    let _ = ui
        .add(
            crd,
            spec(
                ViewKind::Rect,
                Props::Rect(RectProps { bg: Color { r: 1, g: 2, b: 3 }, w: Some(8), h: Some(16), radius: 0 }),
            ),
        )
        .unwrap();
    ui.layout();
    ui.drain_damage(); // 结账：损伤面清空

    // (1) 同值五连：零操作——零重测、损伤面空。
    let same = [(prg, progress(300, ProgressStyle::Linear)), (chk, check(false)), (dv, divider(0, 0)), (bdg, badge(5)), (crd, card(2))];
    for (n, p) in same {
        ui.set_props(n, p).unwrap();
    }
    assert_eq!(ui.layout().measured, 0, "同值不重排");
    assert_eq!(ui.drain_damage().count, 0, "同值零标脏");

    // (2) 纯绘五连：各只标脏自己的界——界不动、零重测。
    let steps = [
        (prg, progress(900, ProgressStyle::Linear), "Progress value"),
        (chk, check(true), "Check checked"),
        (dv, divider(30, 30), "Divider inset"),
        (bdg, badge(9), "Badge 同档变值"),
        (crd, card(0), "Card elevation"),
    ];
    for (n, p, what) in steps {
        let before = own(&ui, n);
        assert!(before.2 > 0 && before.3 > 0, "{what}: 界非空");
        ui.set_props(n, p).unwrap();
        assert_eq!(ui.layout().measured, 0, "{what}: 纯绘零重测");
        assert_eq!(own(&ui, n), before, "{what}: 界不动");
        assert_eq!(dmg(&mut ui), vec![before], "{what}: 只标脏自己的界");
    }
}
