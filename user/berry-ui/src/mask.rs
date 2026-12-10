//! ChangeMask 位面单源（GUI-6 段E S7——`docs/GUI-6实施设计草案-v1.0.md` §6
//! 冻结契约 + §5 字段映射表；ADR #60 实验轨道 B 面，cfg(feature = "s7")
//! 编译——A 面（默认构建）不编入本模块，三漏斗现状语义逐字保持）。
//!
//! - 属性级生死门：`set_props`/`set_text`/anim Layout 三漏斗统一产
//!   `ChangeMask` → [`apply_change`]（lib.rs）单源分派——GEOM 位走
//!   重排脏 + 旧界/父链 damage，PAINT 位走纯重绘脏 + 本界 damage，
//!   mask=0 零操作直返（D2）。
//! - 位面（§6 表逐位冻结）：W/H/GAP/BG/FG/TEXT/SCALE/CROSS 一位一义；
//!   GEOM = W|H|GAP|SCALE|CROSS（0b1100_0111 = 199——§6.5 代码块字面量
//!   0b1110_0111 系草案笔误，以 D2 冻结表 W|H|GAP|SCALE|CROSS 实算为准；
//!   231 含 bit5=TEXT 会破「分组不叠」）、PAINT = BG|FG|TEXT
//!   （0b0011_1000）两组不叠——分组即分派，无第三义。
//! - [`props_diff`] = §5 字段映射表单源（Props → mask）：供
//!   `set_props` B 面；变体失配臂保守返 GEOM ∪ PAINT 全置（禁静默
//!   吞——kind 门在 set_props 先验，失配到此处 = 状态已异常）。
//!
//! 零 panic / 零分配 / 禁浮点（同 crate 纪律）。

use crate::desc::Props;
use crate::layout::CrossAlign;

/// 线性容器（Col/Row）字段差单源（§5 表）：gap→GAP、cross→CROSS、
/// w→W、h→H。两型字段面同构但型别名不共享——值参直提绕（型安全面
/// 由 kind 门先验保证 Col 对 Col / Row 对 Row）。
fn linear_diff(
    a: (u32, Option<u32>, Option<u32>, CrossAlign),
    b: (u32, Option<u32>, Option<u32>, CrossAlign),
) -> ChangeMask {
    let mut m = ChangeMask::NONE;
    if a.0 != b.0 {
        m = m.union(ChangeMask::GAP);
    }
    if a.3 != b.3 {
        m = m.union(ChangeMask::CROSS);
    }
    if a.1 != b.1 {
        m = m.union(ChangeMask::W);
    }
    if a.2 != b.2 {
        m = m.union(ChangeMask::H);
    }
    m
}

/// 属性级变更位面（§6 冻结）：u8 八位一位一义，pub 元组结构（测试直
/// 钉位值——契约面公开）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChangeMask(pub u8);

impl ChangeMask {
    /// 空 mask（D2 零操作判据）。
    pub const NONE: ChangeMask = ChangeMask(0);
    /// 宽度位：内在宽可能变（w 字段 / 变长换文 / 格列）。
    pub const W: ChangeMask = ChangeMask(1 << 0);
    /// 高度位：内在高可能变（h 字段 / scale 档 / 变长换文）。
    pub const H: ChangeMask = ChangeMask(1 << 1);
    /// 间距位：Col/Row/Pad/Grid gap 族（Pad all 兼任）。
    pub const GAP: ChangeMask = ChangeMask(1 << 2);
    /// 背景位：纯重绘（Rect bg / Text style bg）。
    pub const BG: ChangeMask = ChangeMask(1 << 3);
    /// 前景位：纯重绘（Text fg / Icon fg）。
    pub const FG: ChangeMask = ChangeMask(1 << 4);
    /// 文本位：内容变（等长换文 = 纯 PAINT；变长由 W|H 追加）。
    pub const TEXT: ChangeMask = ChangeMask(1 << 5);
    /// 缩放位：字号档变（内在 w/h 双轴变——属 GEOM 组）。
    pub const SCALE: ChangeMask = ChangeMask(1 << 6);
    /// 十字轴位：对齐变（重摆子位——属 GEOM 组）。
    pub const CROSS: ChangeMask = ChangeMask(1 << 7);

    /// 几何组（§6 冻结 0b1100_0111——§6.5 字面量 0b1110_0111 系草案
    /// 笔误，以 D2 冻结表实算为准）：命中即重排路径。
    pub const GEOM: ChangeMask =
        ChangeMask(Self::W.0 | Self::H.0 | Self::GAP.0 | Self::SCALE.0 | Self::CROSS.0);
    /// 纯绘组（§6 冻结 0b0011_1000）：命中即重绘路径。
    pub const PAINT: ChangeMask = ChangeMask(Self::BG.0 | Self::FG.0 | Self::TEXT.0);

    /// 空判（D2：mask=0 → apply_change 零操作直返）。
    pub const fn is_empty(&self) -> bool {
        self.0 == 0
    }

    /// 交集判（分组分派：GEOM/PAINT 命中判）。
    pub const fn intersects(&self, other: ChangeMask) -> bool {
        self.0 & other.0 != 0
    }

    /// 并集（位累积）。
    pub const fn union(&self, other: ChangeMask) -> ChangeMask {
        ChangeMask(self.0 | other.0)
    }
}

/// §5 字段映射表单源：Props 新旧差 → 位集。kind 门在 set_props 先验
/// （失配 NodeBad），失配臂到此处不可达——保守返全置（GEOM ∪ PAINT）
/// loud 于静默吞。Col/Row/Grid 的 w/h 字段 → W/H（§5 表 Image 行同型
/// 补全——显式定尺寸变即内在变）。
///
/// 表外的两个后加件按同一条律补进来（2026-12-09）：`Rect.radius`（刀 3 的
/// 圆角，纯绘）与 `Qr`（模块数是内在、颜色是纯绘）。带标签的 `Chip` 次日补进：
/// 标签 → TEXT（变长补 W|H；等长换文在此只记 TEXT，比宽在 `set_props`——同 Text 行），
/// `selected` → BG|FG，`on_tap` 不置位。同日再补五行——测试里以「保守臂（文档化）」
/// 钉着的最后五处：`Progress`（内在恒定：`value` / `style` → BG）、`Check`
///（`checked` → BG|FG，`on_change` 不置位）、`Divider`（`thickness` → H，两端
/// `inset` → BG）、`Badge`（圆点 ↔ 数字与数字位档变 → W|H，同档变值 → TEXT）、
/// `Card`（`elevation` / `corner_radius` → BG）。其余未列的变体仍走兜底全置——保守，
/// 不会漏画，只是多排一遍。
pub fn props_diff(old: &Props, new: &Props) -> ChangeMask {
    match (old, new) {
        (Props::Root, Props::Root) => ChangeMask::NONE, // 根无字段面
        (Props::Rect(a), Props::Rect(b)) => {
            let mut m = ChangeMask::NONE;
            if a.w != b.w {
                m = m.union(ChangeMask::W);
            }
            if a.h != b.h {
                m = m.union(ChangeMask::H);
            }
            if a.bg != b.bg {
                m = m.union(ChangeMask::BG);
            }
            if a.radius != b.radius {
                // 圆角是刀 3（OH 形）后加的字段——只改画不改内在，与 A 面
                // `props_geom_equal`（Rect 只比 w/h）同律。漏了这一位，纯换圆角的
                // set_props 得空掩码、零操作直返，旧角一直留在屏上。
                m = m.union(ChangeMask::BG);
            }
            m
        }
        (Props::Text(a), Props::Text(b)) => {
            let mut m = ChangeMask::NONE;
            if a.text.as_bytes() != b.text.as_bytes() {
                m = m.union(ChangeMask::TEXT);
                if a.text.len != b.text.len {
                    // 变长（§11 术语）：内在宽变 → W|H 追加（D3 同型）
                    m = m.union(ChangeMask::W).union(ChangeMask::H);
                }
                // 等长换文在此只记 TEXT：纯 PAINT 的前提是度量等宽——比例供件下
                // 等长不等宽，`set_props`（lib.rs）经度量缝比宽后再补 W|H；本函数
                // 是 Props 的纯函数，量不了宽。
            }
            if a.style.scale != b.style.scale || a.style.px_size != b.style.px_size {
                m = m.union(ChangeMask::SCALE); // 档位或连续像素字号变 = 内在双轴变（GEOM 组）
            }
            if a.style.fg != b.style.fg {
                m = m.union(ChangeMask::FG);
            }
            if a.style.bg != b.style.bg {
                m = m.union(ChangeMask::BG);
            }
            m
        }
        (Props::Col(a), Props::Col(b)) => linear_diff(
            (a.gap, a.w, a.h, a.cross),
            (b.gap, b.w, b.h, b.cross),
        ),
        (Props::Row(a), Props::Row(b)) => linear_diff(
            (a.gap, a.w, a.h, a.cross),
            (b.gap, b.w, b.h, b.cross),
        ),
        (Props::Pad(a), Props::Pad(b)) => {
            if a.all != b.all {
                ChangeMask::GAP // 兼任间距位（§5 表）
            } else {
                ChangeMask::NONE
            }
        }
        (Props::Grid(a), Props::Grid(b)) => {
            let mut m = ChangeMask::NONE;
            if a.cols != b.cols || a.rows != b.rows {
                // 轨格重排保守面（§5 表）：内在/间距皆可能变
                m = m.union(ChangeMask::W)
                    .union(ChangeMask::H)
                    .union(ChangeMask::GAP);
            }
            if a.gap != b.gap {
                m = m.union(ChangeMask::GAP);
            }
            if a.cross != b.cross {
                m = m.union(ChangeMask::CROSS);
            }
            if a.w != b.w {
                m = m.union(ChangeMask::W);
            }
            if a.h != b.h {
                m = m.union(ChangeMask::H);
            }
            m
        }
        (Props::Image(a), Props::Image(b)) => {
            let mut m = ChangeMask::NONE;
            if a.res != b.res {
                m = m.union(ChangeMask::W).union(ChangeMask::H); // 保守（§5 表）
            }
            if a.w != b.w {
                m = m.union(ChangeMask::W);
            }
            if a.h != b.h {
                m = m.union(ChangeMask::H);
            }
            m
        }
        (Props::Icon(a), Props::Icon(b)) => {
            let mut m = ChangeMask::NONE;
            if a.id != b.id {
                m = m.union(ChangeMask::W).union(ChangeMask::H); // 保守（§5 表）
            }
            if a.fg != b.fg {
                m = m.union(ChangeMask::FG);
            }
            if a.w != b.w {
                m = m.union(ChangeMask::W);
            }
            if a.h != b.h {
                m = m.union(ChangeMask::H);
            }
            m
        }
        (Props::Qr(a), Props::Qr(b)) => {
            let mut m = ChangeMask::NONE;
            if a.module_count != b.module_count {
                // 点阵边长 = 模块数 × 4（`tests/widgets7.rs` 钉着 21 → 84、25 → 100）：
                // 内在双轴变。落到下面的兜底全置会让「纯换色」也重排——那正是 s7 面
                // 上 `batch_f_set_props_reflects_paint` 一直红着的那一条。
                m = m.union(ChangeMask::W).union(ChangeMask::H);
            }
            if a.dark_color != b.dark_color || a.light_color != b.light_color {
                m = m.union(ChangeMask::BG); // 纯换色：只改画不改几何
            }
            m
        }
        (Props::Chip(a), Props::Chip(b)) => {
            let mut m = ChangeMask::NONE;
            if a.label.as_bytes() != b.label.as_bytes() {
                m = m.union(ChangeMask::TEXT);
                if a.label.len != b.label.len {
                    m = m.union(ChangeMask::W).union(ChangeMask::H); // 标签是内在宽：变长即双轴变（D3 同型）
                }
                // 等长换文在此只记 TEXT，比宽在 `set_props`（lib.rs）——同 Text 行。
            }
            if a.selected != b.selected {
                // 选中态换的是底色与字色，两样都画在自己的界内：纯绘。落到兜底全置，
                // 「点一下切选中态」每次都重排并沿父链标脏——s7 面 `damage_multi`
                // 两条因此一直红着。
                m = m.union(ChangeMask::BG).union(ChangeMask::FG);
            }
            // on_tap 是动作 id（hit 层派发时才读）：不进几何也不进落笔，不置位。
            m
        }
        (Props::Progress(a), Props::Progress(b)) => {
            // 内在恒定（PROGRESS_W×PROGRESS_H）：value 换的是填充宽（界内），style 是
            // 画法位（现落笔不读）——两样都是画法，纯绘。
            if a.value != b.value || a.style != b.style {
                ChangeMask::BG
            } else {
                ChangeMask::NONE
            }
        }
        (Props::Check(a), Props::Check(b)) => {
            let mut m = ChangeMask::NONE;
            if a.checked != b.checked {
                // 勾选换的是底与勾两样（主色圆角底 + 底上的勾）：都画在自己的界内。
                m = m.union(ChangeMask::BG).union(ChangeMask::FG);
            }
            // on_change 是动作 id：不置位（同 Chip 行）。
            m
        }
        (Props::Divider(a), Props::Divider(b)) => {
            let mut m = ChangeMask::NONE;
            if a.thickness != b.thickness {
                m = m.union(ChangeMask::H); // 厚度是内在高；宽恒随父（布局取 avail_w）
            }
            if a.inset_start != b.inset_start || a.inset_end != b.inset_end {
                m = m.union(ChangeMask::BG); // 两端留白只挪线的起止：纯绘
            }
            m
        }
        (Props::Badge(a), Props::Badge(b)) => {
            let mut m = ChangeMask::NONE;
            if a.show_dot != b.show_dot {
                // 圆点（DOT×DOT）↔ 数字胶囊（位档宽 × max(DOT, 行高)）：内在双轴变。
                m = m.union(ChangeMask::W).union(ChangeMask::H);
            } else if !a.show_dot {
                // 数字档：位档变 = 内在变（0 档 = 隐藏，0×0）——与 A 面 props_geom_equal
                // 同一个 badge_width_class 单源。
                if crate::badge_width_class(a.count) != crate::badge_width_class(b.count) {
                    m = m.union(ChangeMask::W).union(ChangeMask::H);
                }
                if a.count != b.count {
                    m = m.union(ChangeMask::TEXT); // 同档变值：只换字形，红底不动
                }
            }
            // 圆点模式下 count 不进落笔（不画数字）：不置位。
            m
        }
        (Props::Card(a), Props::Card(b)) => {
            // 阴影条与圆角都画在自己的界内（视觉足迹恒在界内）：纯绘。
            if a.elevation != b.elevation || a.corner_radius != b.corner_radius {
                ChangeMask::BG
            } else {
                ChangeMask::NONE
            }
        }
        // kind 门先验后不可达（失配 = 状态异常）：保守全置，禁静默吞。
        _ => ChangeMask::GEOM.union(ChangeMask::PAINT),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desc::{
        BadgeProps, CardProps, CheckProps, ChipProps, DividerProps, IconProps, ImageProps, PadProps,
        ProgressProps, ProgressStyle, QrProps, RectProps, TextBuf, TextProps, TextStyle,
    };
    use crate::layout::CrossAlign;
    use berry_gfx::cmd::Color;
    use berry_gfx::font::FontSize;

    const C0: Color = Color { r: 0, g: 0, b: 0 };
    const C1: Color = Color { r: 1, g: 2, b: 3 };

    fn rect(bg: Color, w: Option<u32>, h: Option<u32>, radius: u16) -> Props {
        Props::Rect(RectProps { bg, w, h, radius })
    }

    fn qr(module_count: u32, dark_color: u32, light_color: u32) -> Props {
        Props::Qr(QrProps { module_count, dark_color, light_color })
    }

    fn text(text: &[u8], fg: Color, bg: Option<Color>, scale: FontSize, px_size: u16) -> Props {
        Props::Text(TextProps {
            style: TextStyle { fg, bg, scale, px_size },
            text: TextBuf::new(text).expect("text fits"),
        })
    }

    /// 位面分组钉板：W|H|GAP|SCALE|CROSS 是几何组、BG|FG|TEXT 是纯绘组，两组不叠、合起来恰是八位。
    #[test]
    fn groups_are_disjoint_and_cover_all_eight_bits() {
        assert_eq!(ChangeMask::GEOM.0, 0b1100_0111);
        assert_eq!(ChangeMask::PAINT.0, 0b0011_1000);
        assert!(!ChangeMask::GEOM.intersects(ChangeMask::PAINT));
        assert_eq!(ChangeMask::GEOM.union(ChangeMask::PAINT).0, 0xFF);
        assert!(ChangeMask::NONE.is_empty());
        assert!(!ChangeMask::NONE.intersects(ChangeMask::W));
        assert!(ChangeMask::W.intersects(ChangeMask::GEOM) && !ChangeMask::W.intersects(ChangeMask::PAINT));
        assert!(ChangeMask::BG.intersects(ChangeMask::PAINT) && !ChangeMask::BG.intersects(ChangeMask::GEOM));
    }

    /// §5 表 Rect 行逐字段：同 props 零位；w→W、h→H、bg→BG、圆角→BG。圆角只改画不改内在，
    /// 不进几何组。
    #[test]
    fn rect_diff_maps_every_field_and_radius_is_a_repaint() {
        let base = rect(C0, Some(10), Some(20), 0);
        assert_eq!(props_diff(&base, &base), ChangeMask::NONE);
        assert_eq!(props_diff(&base, &rect(C0, Some(11), Some(20), 0)), ChangeMask::W);
        assert_eq!(props_diff(&base, &rect(C0, Some(10), Some(21), 0)), ChangeMask::H);
        assert_eq!(props_diff(&base, &rect(C1, Some(10), Some(20), 0)), ChangeMask::BG);
        let r = props_diff(&base, &rect(C0, Some(10), Some(20), 12));
        assert_eq!(r, ChangeMask::BG, "radius change is a pure repaint");
        assert!(!r.intersects(ChangeMask::GEOM), "radius never triggers a relayout");
        assert_eq!(
            props_diff(&base, &rect(C1, Some(11), Some(21), 12)),
            ChangeMask::W.union(ChangeMask::H).union(ChangeMask::BG)
        );
    }

    /// Qr 行：模块数是内在（W|H），两个颜色是纯绘（BG）；纯换色零几何位。
    #[test]
    fn qr_diff_splits_geometry_from_paint() {
        let base = qr(21, 0, 0xFF_FF_FF);
        assert_eq!(props_diff(&base, &base), ChangeMask::NONE);
        assert_eq!(props_diff(&base, &qr(25, 0, 0xFF_FF_FF)), ChangeMask::W.union(ChangeMask::H));
        assert_eq!(props_diff(&base, &qr(21, 0x19_76_D2, 0xFF_FF_FF)), ChangeMask::BG, "dark colour");
        assert_eq!(props_diff(&base, &qr(21, 0, 0)), ChangeMask::BG, "light colour");
        assert_eq!(
            props_diff(&base, &qr(25, 0x19_76_D2, 0)),
            ChangeMask::W.union(ChangeMask::H).union(ChangeMask::BG)
        );
    }

    fn chip(label: &[u8], selected: bool, on_tap: u32) -> Props {
        Props::Chip(ChipProps { label: TextBuf::new(label).expect("label fits"), selected, on_tap })
    }

    /// Chip 行逐字段：同 props 零位；标签换文 → TEXT（变长另补 W|H；等长在此只记 TEXT，
    /// 比宽在 `set_props`，同 Text 行）；selected → BG|FG（选中态换底色与字色，纯绘、
    /// 不进几何组）；on_tap → 零位（动作 id，不进几何也不进落笔）。落到兜底全置会让
    /// 「点一下切选中态」每次重排并沿父链标脏——s7 面 `damage_multi` 两条因此一直红着。
    #[test]
    fn chip_diff_splits_label_paint_from_action() {
        let base = chip(b"Sounds good", false, 101);
        assert_eq!(props_diff(&base, &base), ChangeMask::NONE);
        assert_eq!(props_diff(&base, &chip(b"sounds good", false, 101)), ChangeMask::TEXT, "equal-length label change is paint-only here");
        assert_eq!(
            props_diff(&base, &chip(b"OK", false, 101)),
            ChangeMask::TEXT.union(ChangeMask::W).union(ChangeMask::H),
            "label length is intrinsic width"
        );
        let sel = props_diff(&base, &chip(b"Sounds good", true, 101));
        assert_eq!(sel, ChangeMask::BG.union(ChangeMask::FG), "selected flips fill and label colour");
        assert!(!sel.intersects(ChangeMask::GEOM), "selection never triggers a relayout");
        assert_eq!(props_diff(&base, &chip(b"Sounds good", false, 202)), ChangeMask::NONE, "on_tap is an action id");
        assert_eq!(
            props_diff(&base, &chip(b"sounds good", true, 202)),
            ChangeMask::TEXT.union(ChangeMask::BG).union(ChangeMask::FG)
        );
    }

    fn progress(value: u32, style: ProgressStyle) -> Props {
        Props::Progress(ProgressProps { value, style })
    }

    /// Progress / Check / Card 三行：字段全是画法——纯绘、不进几何组；动作 id 不置位。
    /// 这三件内在恒定（或只聚子），落到兜底全置会让「拨一下进度、勾一下、换个阴影」
    /// 每次都重排并沿父链标脏。
    #[test]
    fn progress_check_card_rows_are_paint_only() {
        // Progress：value 换填充宽、style 是画法位——都画在自己的界内（内在恒 PROGRESS_W×H）。
        let p = progress(300, ProgressStyle::Linear);
        assert_eq!(props_diff(&p, &p), ChangeMask::NONE);
        assert_eq!(props_diff(&p, &progress(900, ProgressStyle::Linear)), ChangeMask::BG, "value is a fill within bounds");
        assert_eq!(props_diff(&p, &progress(300, ProgressStyle::Circular)), ChangeMask::BG, "style is a paint-only variant");
        // Check：checked 换底与勾两样（主色圆角底 + 底上的勾）；on_change 是动作 id。
        let c = |checked, on_change| Props::Check(CheckProps { checked, on_change });
        let chk = c(false, 21);
        assert_eq!(props_diff(&chk, &chk), ChangeMask::NONE);
        let ck = props_diff(&chk, &c(true, 21));
        assert_eq!(ck, ChangeMask::BG.union(ChangeMask::FG), "checked flips the fill and the mark");
        assert!(!ck.intersects(ChangeMask::GEOM), "checking never triggers a relayout");
        assert_eq!(props_diff(&chk, &c(false, 22)), ChangeMask::NONE, "on_change is an action id");
        // Card：elevation 换阴影条、corner_radius 换圆角——足迹恒在界内。
        let card = |elevation, corner_radius| Props::Card(CardProps { elevation, corner_radius });
        let c0 = card(2, 8);
        assert_eq!(props_diff(&c0, &c0), ChangeMask::NONE);
        assert_eq!(props_diff(&c0, &card(0, 8)), ChangeMask::BG, "elevation is the shadow band");
        assert_eq!(props_diff(&c0, &card(2, 12)), ChangeMask::BG, "corner radius is a repaint");
        assert_eq!(props_diff(&c0, &card(0, 12)), ChangeMask::BG);
    }

    /// Divider 行：thickness 是内在高（H——宽恒随父）；两端 inset 只挪线的起止（BG）。
    #[test]
    fn divider_row_splits_thickness_from_insets() {
        let d = |thickness, inset_start, inset_end| Props::Divider(DividerProps { thickness, inset_start, inset_end });
        let base = d(4, 0, 0);
        assert_eq!(props_diff(&base, &base), ChangeMask::NONE);
        assert_eq!(props_diff(&base, &d(6, 0, 0)), ChangeMask::H, "thickness is intrinsic height");
        assert_eq!(props_diff(&base, &d(4, 30, 0)), ChangeMask::BG, "start inset only moves the line start");
        assert_eq!(props_diff(&base, &d(4, 0, 30)), ChangeMask::BG, "end inset only shortens the line");
        let ins = props_diff(&base, &d(4, 30, 30));
        assert_eq!(ins, ChangeMask::BG);
        assert!(!ins.intersects(ChangeMask::GEOM), "insets never trigger a relayout");
        assert_eq!(props_diff(&base, &d(6, 30, 30)), ChangeMask::H.union(ChangeMask::BG));
    }

    /// Badge 行：圆点 ↔ 数字胶囊、数字位档变都是内在变（W|H）；同档变值只换字形
    /// （TEXT）；圆点模式下 count 不进落笔。
    #[test]
    fn badge_row_splits_width_class_from_digits() {
        let b = |count, show_dot| Props::Badge(BadgeProps { count, show_dot });
        let five = b(5, false);
        assert_eq!(props_diff(&five, &five), ChangeMask::NONE);
        assert_eq!(props_diff(&five, &b(9, false)), ChangeMask::TEXT, "same width class only redraws the digits");
        assert_eq!(
            props_diff(&five, &b(10, false)),
            ChangeMask::W.union(ChangeMask::H).union(ChangeMask::TEXT),
            "two digits cross the width class"
        );
        assert_eq!(props_diff(&b(10, false), &b(99, false)), ChangeMask::TEXT);
        assert_eq!(
            props_diff(&b(99, false), &b(100, false)),
            ChangeMask::W.union(ChangeMask::H).union(ChangeMask::TEXT),
            "99+ cap is the three-digit class"
        );
        assert_eq!(props_diff(&b(100, false), &b(1000, false)), ChangeMask::TEXT, "cap class holds");
        assert_eq!(
            props_diff(&five, &b(0, false)),
            ChangeMask::W.union(ChangeMask::H).union(ChangeMask::TEXT),
            "count 0 hides the badge (0×0)"
        );
        assert_eq!(props_diff(&five, &b(5, true)), ChangeMask::W.union(ChangeMask::H), "dot mode is another intrinsic size");
        assert_eq!(props_diff(&b(5, true), &b(90, true)), ChangeMask::NONE, "dot mode does not draw the count");
    }

    /// 表内其余各行逐字段钉板（防再漏字段）：Text / Col / Row / Pad / Grid / Image / Icon。
    #[test]
    fn table_rows_map_every_field() {
        // Text：变长换文 → TEXT|W|H；换色 → FG / BG；字号档与连续像素字号 → SCALE。
        let t = text(b"ab", C0, None, FontSize::S16x32, 0);
        assert_eq!(props_diff(&t, &t), ChangeMask::NONE);
        assert_eq!(props_diff(&t, &text(b"abc", C0, None, FontSize::S16x32, 0)), ChangeMask::TEXT.union(ChangeMask::W).union(ChangeMask::H));
        assert_eq!(props_diff(&t, &text(b"ab", C1, None, FontSize::S16x32, 0)), ChangeMask::FG);
        assert_eq!(props_diff(&t, &text(b"ab", C0, Some(C1), FontSize::S16x32, 0)), ChangeMask::BG);
        assert_eq!(props_diff(&t, &text(b"ab", C0, None, FontSize::S24x48, 0)), ChangeMask::SCALE);
        assert_eq!(props_diff(&t, &text(b"ab", C0, None, FontSize::S16x32, 20)), ChangeMask::SCALE);
        // Col / Row：gap→GAP、cross→CROSS、w→W、h→H。
        let linears: [fn(u32, Option<u32>, Option<u32>, CrossAlign) -> Props; 2] = [
            |gap, w, h, cross| Props::Col(crate::desc::ColProps { gap, w, h, cross }),
            |gap, w, h, cross| Props::Row(crate::desc::RowProps { gap, w, h, cross }),
        ];
        for linear in linears {
            let base = linear(4, Some(10), Some(20), CrossAlign::Start);
            assert_eq!(props_diff(&base, &base), ChangeMask::NONE);
            assert_eq!(props_diff(&base, &linear(5, Some(10), Some(20), CrossAlign::Start)), ChangeMask::GAP);
            assert_eq!(props_diff(&base, &linear(4, Some(10), Some(20), CrossAlign::Center)), ChangeMask::CROSS);
            assert_eq!(props_diff(&base, &linear(4, Some(11), Some(20), CrossAlign::Start)), ChangeMask::W);
            assert_eq!(props_diff(&base, &linear(4, Some(10), Some(21), CrossAlign::Start)), ChangeMask::H);
        }
        // Pad：all → GAP。
        let p = Props::Pad(PadProps { all: 8 });
        assert_eq!(props_diff(&p, &p), ChangeMask::NONE);
        assert_eq!(props_diff(&p, &Props::Pad(PadProps { all: 9 })), ChangeMask::GAP);
        // Grid：列/行数 → W|H|GAP；gap → GAP；cross → CROSS；w/h → W/H。
        let g = |cols, rows, gap, cross, w, h| {
            Props::Grid(crate::desc::GridProps { cols, rows, gap, cross, w, h })
        };
        let g0 = g(2, 3, 4, CrossAlign::Start, Some(10), Some(20));
        assert_eq!(props_diff(&g0, &g0), ChangeMask::NONE);
        assert_eq!(props_diff(&g0, &g(3, 3, 4, CrossAlign::Start, Some(10), Some(20))), ChangeMask::W.union(ChangeMask::H).union(ChangeMask::GAP));
        assert_eq!(props_diff(&g0, &g(2, 4, 4, CrossAlign::Start, Some(10), Some(20))), ChangeMask::W.union(ChangeMask::H).union(ChangeMask::GAP));
        assert_eq!(props_diff(&g0, &g(2, 3, 5, CrossAlign::Start, Some(10), Some(20))), ChangeMask::GAP);
        assert_eq!(props_diff(&g0, &g(2, 3, 4, CrossAlign::Center, Some(10), Some(20))), ChangeMask::CROSS);
        assert_eq!(props_diff(&g0, &g(2, 3, 4, CrossAlign::Start, Some(11), Some(20))), ChangeMask::W);
        assert_eq!(props_diff(&g0, &g(2, 3, 4, CrossAlign::Start, Some(10), Some(21))), ChangeMask::H);
        // Image：资源 → W|H（保守）；w/h → W/H。
        let i = |res, w, h| Props::Image(ImageProps { res, w, h });
        let i0 = i(3, Some(10), Some(20));
        assert_eq!(props_diff(&i0, &i0), ChangeMask::NONE);
        assert_eq!(props_diff(&i0, &i(4, Some(10), Some(20))), ChangeMask::W.union(ChangeMask::H));
        assert_eq!(props_diff(&i0, &i(3, Some(11), Some(20))), ChangeMask::W);
        assert_eq!(props_diff(&i0, &i(3, Some(10), Some(21))), ChangeMask::H);
        // Icon：符号 → W|H（保守）；fg → FG；w/h → W/H。
        let k = |id, fg, w, h| Props::Icon(IconProps { id, fg, w, h });
        let k0 = k(3, C0, Some(10), Some(20));
        assert_eq!(props_diff(&k0, &k0), ChangeMask::NONE);
        assert_eq!(props_diff(&k0, &k(4, C0, Some(10), Some(20))), ChangeMask::W.union(ChangeMask::H));
        assert_eq!(props_diff(&k0, &k(3, C1, Some(10), Some(20))), ChangeMask::FG);
        assert_eq!(props_diff(&k0, &k(3, C0, Some(11), Some(20))), ChangeMask::W);
        assert_eq!(props_diff(&k0, &k(3, C0, Some(10), Some(21))), ChangeMask::H);
    }

    /// Root 同款零位；失配（kind 门后不可达）与表外变体走兜底全置——宁多排不漏画。
    #[test]
    fn root_is_none_and_fallback_is_full_set() {
        assert_eq!(props_diff(&Props::Root, &Props::Root), ChangeMask::NONE);
        assert_eq!(props_diff(&Props::Root, &rect(C0, None, None, 0)), ChangeMask::GEOM.union(ChangeMask::PAINT));
        assert_eq!(props_diff(&rect(C0, None, None, 0), &Props::Root), ChangeMask::GEOM.union(ChangeMask::PAINT));
    }
}
