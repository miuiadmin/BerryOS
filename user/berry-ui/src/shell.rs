//! `shell` —— 页面骨架与栏类组件的参数化组件包（界面 SDK 阶段三，2026-12-03）。
//!
//! 给应用开发者的调用面：每件组件一个参数结构（`…Spec`，带 `Default` 与链式改参），
//! 建树函数返回句柄（节点号加运行期换态方法）。组件只组参数：零新状态、零新 wire 面。
//!
//! 四条纪律：
//!
//! - **尺寸一律 vp 乘密度**：紧凑档与大档走同一份代码（[`crate::vp`]，密度取
//!   [`Ui::density`]）；旧 [`crate::pattern`] 配方是 3 倍密度下的定像素，留给没迁的旧调用面。
//! - **取色一律 [`Tokens`]**：按 [`Ui::theme_mode`] 取整套，组件里不写死颜色。
//! - **可交互节点一律登记无障碍角色**（表满或超长时跳过，不阻断建树）。
//! - **系统栏安全区只在骨架与两条栏里读一次**（[`Ui::insets`]）：栏的背景铺进安全区，
//!   栏里的按钮与标题落在安全区之内，内容区的组件不再读安全区。

use berry_gfx::cmd::Color;
use berry_gfx::font::FontSize;
use crate::desc::{
    BadgeProps, ButtonProps, ButtonStyle, CardProps, ColProps, DividerProps, GridProps, IconProps,
    InputKind, InputProps, PadProps, ProgressProps, ProgressStyle, Props, RectProps, RowProps,
    StackAlign, StackProps, TextBuf, TextProps, TextStyle, ToggleProps, ViewKind, ViewSpec,
};
use crate::layout::CrossAlign;
use crate::pattern::{self, icons, a11y, icon_spec, vspec, InkStyle, NavItem};

/// 页签项（图标号加小字），与旧配方 [`crate::pattern::NavItem`] 同一个类型。
pub use crate::pattern::NavItem as TabItem;
use crate::theme::Tokens;
use crate::{NodeId, Ui, UiError, ROLE_BUTTON, ROLE_LIST_ITEM, ROLE_TEXT, ROLE_TOGGLE};

// ---------- 尺寸（vp）与字体 ----------

/// 顶栏内容行高。
pub const TOP_APP_BAR_VP: u32 = 56;
/// 间距与圆角令牌的组件包内别名（数值单源在 `tools/design_tokens.toml`，`tools/gen_tokens.py` 生成）。
use crate::tokens::spacing::{
    BAR_GAP as TOKEN_BAR_GAP, BAR_PAD as TOKEN_BAR_PAD, DIALOG_PAD as TOKEN_DIALOG_PAD,
    FAB_MARGIN as TOKEN_FAB_MARGIN, FLOATING_MARGIN_BOT as TOKEN_FLOATING_BAR_MARGIN_BOT,
    FLOATING_MARGIN_X as TOKEN_FLOATING_BAR_MARGIN_X, SNACKBAR_MARGIN as TOKEN_SNACKBAR_MARGIN,
    SUBTITLE_GAP as TOKEN_SUBTITLE_GAP, TAB_GAP as TOKEN_TAB_GAP,
};
use crate::tokens::shape::PANEL as TOKEN_PANEL_RADIUS;
/// 带副标题时顶栏加高的量。
pub const SUBTITLE_EXTRA_VP: u32 = 20;
/// 底栏内容行高。
pub const BOTTOM_BAR_VP: u32 = 48;
/// 栏里图标按钮的边长。
pub const BAR_ICON_VP: u32 = 24;
/// 栏两端的留白。
pub const BAR_PAD_VP: u32 = TOKEN_BAR_PAD as u32;
/// 栏里按钮之间的缝。
pub const BAR_GAP_VP: u32 = TOKEN_BAR_GAP as u32;
/// 标题与副标题之间的缝。
pub const SUBTITLE_GAP_VP: u32 = TOKEN_SUBTITLE_GAP as u32;
/// 页签格里图标与小字之间的缝。
pub const TAB_GAP_VP: u32 = TOKEN_TAB_GAP as u32;
/// 悬浮底栏离左右屏边的留白。
pub const FLOATING_BAR_MARGIN_X_VP: u32 = TOKEN_FLOATING_BAR_MARGIN_X as u32;
/// 悬浮底栏离底部安全区顶沿的留白。
pub const FLOATING_BAR_MARGIN_BOT_VP: u32 = TOKEN_FLOATING_BAR_MARGIN_BOT as u32;
/// 悬浮按钮离屏边与底栏的留白。
pub const FAB_MARGIN_VP: u16 = TOKEN_FAB_MARGIN as u16;
/// 页签栏最多几项。
pub const TABS_MAX: usize = 8;
/// 一条栏最多几个动作位。
pub const ACTIONS_MAX: usize = 3;
/// 列表行的行高。
pub const LIST_ITEM_VP: u32 = 48;
/// 对话框面板的宽（不超过视口减去两侧 24vp）。
pub const DIALOG_VP: u32 = 300;
/// 对话框面板内距。
pub const DIALOG_PAD_VP: u32 = TOKEN_DIALOG_PAD as u32;
/// 面板圆角。
pub const PANEL_RADIUS_VP: u32 = TOKEN_PANEL_RADIUS as u32;
/// 提示条离它下方那条线（底栏顶沿或底部安全区顶沿）的留白。
pub const SNACKBAR_MARGIN_VP: u32 = TOKEN_SNACKBAR_MARGIN as u32;
/// 提示条常驻时长。
pub const SNACKBAR_TTL_NS: u64 = 2_000_000_000;
/// 提示条底色（两种主题同形：中性深灰）。
pub const SNACKBAR_BG: Color = Color { r: 0x2c, g: 0x2c, b: 0x2c };
/// 提示条字色。
pub const SNACKBAR_FG: Color = Color { r: 0xff, g: 0xff, b: 0xff };

/// 栏里的标题字号：密度 ≥ 2× 用 24×48，其余用 16×32。
pub const fn title_font(density: crate::Density) -> FontSize {
    if density.num as u32 >= density.den as u32 * 2 {
        FontSize::S24x48
    } else {
        FontSize::S16x32
    }
}

/// 栏与页签里的正文字号：密度 ≥ 2× 用 16×32，其余用 8×16。
pub const fn body_font(density: crate::Density) -> FontSize {
    if density.num as u32 >= density.den as u32 * 2 {
        FontSize::S16x32
    } else {
        FontSize::S8x16
    }
}

/// 组件包里的一档字号：四档 `scale` 加建树时的全局字号比例（`Ui::font_scale`，千分比）。
/// 比例是默认 1000 时交出的就是档位样式，逐像素等于改前；比例不是 1000 时文字节点仍走档位，
/// em、字格高与基线三样由界面库同乘比例——`style`、`line_h` 与 `width` 同源于这一份
/// （[`Type::text_em`]），布局量出的行框、落笔的摆位与组件自己算的行高是同一个数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Type {
    pub scale: FontSize,
    /// 建树时的全局字号比例（千分比）。
    pub font_scale: u16,
}

impl Type {
    /// 四档字号在给定界面比例下的取值（建树时取一次）。
    pub fn of<const N: usize>(ui: &Ui<N>, scale: FontSize) -> Type {
        Type { scale, font_scale: ui.font_scale() }
    }

    /// 这档字号的 `TextStyle`（档位样式；用户比例由界面库恰好乘一次）。
    pub fn style(self, fg: Color) -> TextStyle {
        TextStyle { fg, bg: None, scale: self.scale, px_size: 0 }
    }

    /// 生效的连续像素 em（0 = 走四档旧路径）。
    pub fn em(self) -> u16 {
        self.text_em().em
    }

    /// 有效字号与行框：默认比例是档位原值（`em` 为 0，走四档旧路径），否则 em、字格高与基线同乘比例。
    pub fn text_em(self) -> crate::metrics::TextEm {
        if self.font_scale == crate::tokens::FONT_SCALE_DEFAULT {
            crate::metrics::TextEm { em: 0, line_h: self.scale.cell_h() as u32, baseline: self.scale.baseline_px() }
        } else {
            crate::metrics::TextEm::tier(self.scale, self.font_scale)
        }
    }

    /// 行框高（像素）：与布局量出的文字节点行框、落笔的摆位同一份（见 [`Type::text_em`]）。
    pub fn line_h(self) -> u32 {
        self.text_em().line_h
    }

    /// 一段字的宽（像素）：走界面树当前生效的度量（矢量引擎在位时就是它）。
    pub fn width<const N: usize>(self, ui: &Ui<N>, bytes: &[u8]) -> u32 {
        let em = self.em();
        if em > 0 {
            ui.text_width_em(bytes, em)
        } else {
            ui.text_width_px(bytes, self.scale)
        }
    }
}

/// 选中页签的底色：品牌色向页底色预混 12%（与旧配方的选中档同式）。
pub fn tint(t: &Tokens) -> Color {
    const A: u32 = 120;
    let mix = |fg: u8, under: u8| ((fg as u32 * (1000 - A) + under as u32 * A) / 1000) as u8;
    Color { r: mix(t.brand.r, t.bg_page.r), g: mix(t.brand.g, t.bg_page.g), b: mix(t.brand.b, t.bg_page.b) }
}

/// 遮罩色：页面底色压暗 40%（整数预混 `c * 3 / 5`）。
pub fn scrim(t: &Tokens) -> Color {
    let p = t.bg_page;
    Color { r: p.r / 5 * 3, g: p.g / 5 * 3, b: p.b / 5 * 3 }
}

/// 圆角令牌（vp）→ 像素：**只乘密度**。`RectProps.radius` 是基准像素，paint 的
/// `scaled_r` 在绘制时再乘全局主题圆角系数（`Ui::radius_scale`）。此前这里多乘一次
/// radius_scale 再交给 Rect：@1、500‰ 下搜索框半径 24→12→6（应 12），初始 0 后改回
/// 1000 也保持方角（基准被乘成 0 存进 props）。`radius_px_scaled` 因此删除——它只被
/// 这三处（浮动底栏/Snackbar/搜索框）用错。
pub fn radius_px(vp_r: u32, density: crate::Density) -> u16 {
    let px = density.vp(vp_r);
    if px > u16::MAX as u32 { u16::MAX } else { px as u16 }
}

fn rect(bg: Color, radius: u16) -> ViewSpec {
    vspec(ViewKind::Rect, Props::Rect(RectProps { bg, radius, w: None, h: None }))
}

fn col(gap: u32, w: Option<u32>, h: Option<u32>, cross: CrossAlign) -> ViewSpec {
    vspec(ViewKind::Col, Props::Col(ColProps { gap, w, h, cross }))
}

fn row(gap: u32, w: Option<u32>, h: Option<u32>, cross: CrossAlign) -> ViewSpec {
    vspec(ViewKind::Row, Props::Row(RowProps { gap, w, h, cross }))
}

fn text(fg: Color, ty: Type, bytes: &[u8]) -> Result<ViewSpec, UiError> {
    Ok(vspec(ViewKind::Text, Props::Text(TextProps { style: ty.style(fg), text: TextBuf::new(bytes)? })))
}

// ---------- 顶栏 ----------

/// 标题在栏里的落位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TitleAlign {
    /// 标题紧跟导航按钮（Material 3 缺省、iOS 大标题页）。
    #[default]
    Leading,
    /// 标题在栏的正中（iOS 标准标题栏）。
    Center,
}

/// 导航按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavButton {
    /// 没有导航按钮。
    #[default]
    None,
    /// 返回箭头（点击发 [`NavButton::Back` 所带的事件号）。
    Back,
}

/// 栏上的一个动作位：图标、无障碍标签与点击事件号。
#[derive(Debug, Clone, Copy)]
pub struct Action<'a> {
    pub icon: u16,
    pub label: &'a [u8],
    pub on_tap: u32,
}

/// [`TopAppBar`] 的参数。
#[derive(Debug, Clone, Copy)]
pub struct TopAppBarSpec<'a> {
    pub title: &'a [u8],
    pub subtitle: Option<&'a [u8]>,
    pub navigation: NavButton,
    /// 返回箭头点击时发的事件号（`navigation` 为 [`NavButton::Back`] 时用）。
    pub on_back: u32,
    /// 尾随动作位，至多 [`ACTIONS_MAX`] 个（越帽建树返 `NodeBad`）。
    pub actions: &'a [Action<'a>],
    pub align: TitleAlign,
    /// 栏背景色（`None` = 页底色）。
    pub bg: Option<Color>,
    /// 栏底是否画分隔线。
    pub divider: bool,
}

impl Default for TopAppBarSpec<'_> {
    fn default() -> Self {
        TopAppBarSpec {
            title: b"",
            subtitle: None,
            navigation: NavButton::None,
            on_back: 0,
            actions: &[],
            align: TitleAlign::Leading,
            bg: None,
            divider: false,
        }
    }
}

impl<'a> TopAppBarSpec<'a> {
    pub fn new(title: &'a [u8]) -> Self {
        TopAppBarSpec { title, ..Default::default() }
    }

    /// 带返回箭头，点击发 `on_back`。
    pub fn back(mut self, on_back: u32) -> Self {
        self.navigation = NavButton::Back;
        self.on_back = on_back;
        self
    }

    pub fn subtitle(mut self, subtitle: &'a [u8]) -> Self {
        self.subtitle = Some(subtitle);
        self
    }

    pub fn actions(mut self, actions: &'a [Action<'a>]) -> Self {
        self.actions = actions;
        self
    }

    /// 标题居中。
    pub fn centered(mut self) -> Self {
        self.align = TitleAlign::Center;
        self
    }

    pub fn bg(mut self, bg: Color) -> Self {
        self.bg = Some(bg);
        self
    }

    /// 栏底画分隔线。
    pub fn divided(mut self) -> Self {
        self.divider = true;
        self
    }

    /// 栏内容行的设计高（不含顶部安全区）。字号比例变大时顶栏按内容长，实际高见
    /// [`TopAppBar::bar_height`]。
    pub fn bar_height(&self, density: crate::Density) -> u32 {
        let extra = if self.subtitle.is_some() { SUBTITLE_EXTRA_VP } else { 0 };
        crate::vp(TOP_APP_BAR_VP + extra, density)
    }
}

/// 顶栏句柄。背景自屏幕最上沿铺到栏底（含状态栏安全区），标题与按钮落在安全区之下。
#[derive(Debug, Clone, Copy)]
pub struct TopAppBar {
    /// 声明高容器（高 = 顶部安全区 + 栏内容行）。
    pub frame: NodeId,
    /// 背景矩形。
    pub bg: NodeId,
    /// 栏内容行。
    pub bar: NodeId,
    /// 标题文本节点（换字用 [`TopAppBar::set_title`]）。
    pub title: NodeId,
    /// 副标题文本节点。
    pub subtitle: Option<NodeId>,
    /// 返回箭头（没有时 `None`）。
    pub back: Option<NodeId>,
    /// 尾随动作位的图标节点（没有的位置是 `None`）。
    pub actions: [Option<NodeId>; ACTIONS_MAX],
    /// 栏背景色（换主题时整条栏重着色用）。
    pub bg_color: Color,
    /// 栏底分隔线（没画时 `None`）。
    pub divider: Option<NodeId>,
    /// 整条栏的高（含顶部安全区）。
    pub height: u32,
    /// 栏内容行的高（不含顶部安全区）。
    pub bar_height: u32,
    pub align: TitleAlign,
    title_y: u32,
    subtitle_y: u32,
}

impl TopAppBar {
    /// 这一下点击是不是点在返回箭头上。
    pub fn hit_back(&self, node: NodeId) -> bool {
        self.back == Some(node)
    }

    /// 这一下点击落在第几个动作位上。
    pub fn action_index(&self, node: NodeId) -> Option<usize> {
        self.actions.iter().position(|a| *a == Some(node))
    }

    /// 换标题文字；居中形态顺手按新文字的实宽重新居中。
    pub fn set_title<const N: usize>(&self, ui: &mut Ui<N>, bytes: &[u8]) -> Result<(), UiError> {
        ui.set_text(self.title, bytes)?;
        let _ = ui.set_a11y(self.title, ROLE_TEXT, bytes);
        if self.align == TitleAlign::Center {
            self.center_title(ui)?;
        }
        Ok(())
    }

    /// 按标题当前实宽把它放回栏的水平正中（居中形态；视口宽度变了之后调一次）。
    pub fn center_title<const N: usize>(&self, ui: &mut Ui<N>) -> Result<(), UiError> {
        ui.layout();
        let f = ui.bounds(self.frame)?;
        let t = ui.bounds(self.title)?;
        let x = (f.w.saturating_sub(t.w) / 2).max(0);
        ui.set_offset(self.title, x, self.title_y as i32)?;
        if let Some(s) = self.subtitle {
            let b = ui.bounds(s)?;
            let sx = (f.w.saturating_sub(b.w) / 2).max(0);
            ui.set_offset(s, sx, self.subtitle_y as i32)?;
        }
        Ok(())
    }
}

/// 建顶栏：读一次 [`Ui::insets`] 的顶与 [`Ui::density`]。返回箭头与动作位是图标节点，
/// 点击由引擎发 `Msg::Click { node }`，用 [`TopAppBar::hit_back`] 与
/// [`TopAppBar::action_index`] 判归属（事件号记在参数里，应用自己对应）。
pub fn top_app_bar<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    t: &Tokens,
    spec: &TopAppBarSpec<'_>,
) -> Result<TopAppBar, UiError> {
    if spec.actions.len() > ACTIONS_MAX {
        return Err(UiError::NodeBad);
    }
    let d = ui.density();
    let top_inset = ui.insets().top;
    let (t_font, s_font) = bar_fonts(ui, d);
    let pad = crate::vp(BAR_PAD_VP, d);
    let gap = crate::vp(BAR_GAP_VP, d);
    let icon = crate::vp(BAR_ICON_VP, d);
    let sub_gap = crate::vp(SUBTITLE_GAP_VP, d);
    // 栏内容行的设计高是 56vp（带副标题 76vp）；字号比例变大后标题块更高时栏跟着长。
    let title_block = match spec.subtitle {
        Some(_) => t_font.line_h().saturating_add(sub_gap).saturating_add(s_font.line_h()),
        None => t_font.line_h(),
    };
    let bar_h = fit_h(ui, spec.bar_height(d), title_block);
    let total_h = bar_h.saturating_add(top_inset);
    let bg_color = spec.bg.unwrap_or(t.bg_page);
    // 栏高 = 内容 + 状态栏 inset，inset 部分**绑定**（键盘/旋转跟随；背景铺满整栏含 inset）。
    let frame = ui.add(parent, col(0, None, None, CrossAlign::Stretch))?;
    let layers = pattern::stack(ui, frame)?;
    let bg = ui.add(layers, rect(bg_color, 0))?;
    let inner = ui.add(layers, col(0, None, None, CrossAlign::Stretch))?;
    pattern::inset_spacer(ui, inner, pattern::InsetEdge::Top, 0, true)?;
    let bar = ui.add(inner, row(0, None, Some(bar_h), CrossAlign::Center))?;
    pattern::spacer(ui, bar, pad, 1)?;
    let mut back = None;
    if spec.navigation == NavButton::Back {
        let b = ui.add(bar, icon_spec(icons::BACK, t.font_primary, icon, icon))?;
        a11y(ui, b, ROLE_BUTTON, b"back");
        back = Some(b);
        pattern::spacer(ui, bar, gap, 1)?;
    }
    let (title, subtitle, title_y, subtitle_y) = match spec.align {
        TitleAlign::Leading => {
            let tc = ui.add(bar, col(sub_gap, None, None, CrossAlign::Start))?;
            let title = ui.add(tc, text(t.font_primary, t_font, spec.title)?)?;
            let subtitle = match spec.subtitle {
                Some(s) => Some(ui.add(tc, text(t.font_secondary, s_font, s)?)?),
                None => None,
            };
            (title, subtitle, 0, 0)
        }
        TitleAlign::Center => {
            // 标题（与副标题）另起一层盖在栏行之上，按文本实宽落在栏的水平正中；
            // 栏行里只留导航按钮与动作位。
            let title = ui.add(layers, text(t.font_primary, t_font, spec.title)?)?;
            let t_h = t_font.line_h();
            let s_h = s_font.line_h();
            let block = match spec.subtitle {
                Some(_) => t_h + sub_gap + s_h,
                None => t_h,
            };
            let y0 = top_inset + (bar_h.saturating_sub(block)) / 2;
            ui.set_offset(title, 0, y0 as i32)?;
            let subtitle = match spec.subtitle {
                Some(s) => {
                    let n = ui.add(layers, text(t.font_secondary, s_font, s)?)?;
                    ui.set_offset(n, 0, (y0 + t_h + sub_gap) as i32)?;
                    Some(n)
                }
                None => None,
            };
            (title, subtitle, y0, y0 + t_h + sub_gap)
        }
    };
    a11y(ui, title, ROLE_TEXT, spec.title);
    let mut actions = [None; ACTIONS_MAX];
    if !spec.actions.is_empty() {
        pattern::flex(ui, bar, 1)?;
    }
    for (i, a) in spec.actions.iter().enumerate() {
        if i > 0 {
            pattern::spacer(ui, bar, gap, 1)?;
        }
        let n = ui.add(bar, icon_spec(a.icon, t.font_primary, icon, icon))?;
        a11y(ui, n, ROLE_BUTTON, a.label);
        actions[i] = Some(n);
    }
    pattern::spacer(ui, bar, pad, 1)?;
    let divider = if spec.divider {
        let dv = ui.add(
            layers,
            vspec(ViewKind::Divider, Props::Divider(DividerProps { thickness: 1, inset_start: 0, inset_end: 0 })),
        )?;
        ui.set_offset(dv, 0, total_h.saturating_sub(crate::vp(1, d)) as i32)?;
        Some(dv)
    } else {
        None
    };
    let out = TopAppBar {
        frame,
        bg,
        bar,
        title,
        subtitle,
        back,
        actions,
        bg_color,
        divider,
        height: total_h,
        bar_height: bar_h,
        align: spec.align,
        title_y,
        subtitle_y,
    };
    if spec.align == TitleAlign::Center {
        out.center_title(ui)?;
    }
    Ok(out)
}

fn bar_fonts<const N: usize>(ui: &Ui<N>, density: crate::Density) -> (Type, Type) {
    (Type::of(ui, title_font(density)), Type::of(ui, body_font(density)))
}

/// 容器的实际高（像素）。字号比例是默认 1000 时就是设计高 `base_px`——逐值同改前，不受
/// 取整影响；比例变大后，随字号变的内容（`content_px`：文字行框高之和）加上下各 2vp
/// 的呼吸超过设计高时容器跟着长，内容不溢出。图标、开关这类不随字号变的件不算进内容高。
fn fit_h<const N: usize>(ui: &Ui<N>, base_px: u32, content_px: u32) -> u32 {
    if ui.font_scale() == crate::tokens::FONT_SCALE_DEFAULT {
        base_px
    } else {
        let breath = crate::vp(crate::tokens::spacing::XS, ui.density()).saturating_mul(2);
        base_px.max(content_px.saturating_add(breath))
    }
}

// ---------- 底栏：页签栏、工具条 ----------

/// 页签格里随选中态换色的三个节点（换态时重建 props 的字节与字号一并记在这里）。
#[derive(Debug, Clone, Copy)]
struct TabCell {
    bg: NodeId,
    col: NodeId,
    icon: NodeId,
    icon_id: u16,
    icon_sz: u32,
    label: NodeId,
    text: TextBuf,
    font: Type,
}

/// 贴底页签栏与悬浮胶囊共用的句柄：3 到 5 个目的地，每格一枚图标加一行小字。
#[derive(Debug, Clone, Copy)]
pub struct NavigationBar {
    /// 声明高容器。贴底形态的高含底部安全区，背景铺到视口底沿，内容行在安全区之上。
    pub frame: NodeId,
    /// 背景矩形（悬浮形态是圆角胶囊底）。
    pub bg: NodeId,
    /// 内容行（Grid）。
    pub bar: NodeId,
    cells: [Option<TabCell>; TABS_MAX],
    /// 项数。
    pub n: usize,
    /// 选中项的下标。
    pub active: usize,
    tokens: Tokens,
    idle_bg: Color,
    radius: u16,
    /// 是不是悬浮胶囊形态。
    pub floating: bool,
    /// 整条栏的高。
    pub height: u32,
    /// 挂在哪个容器上。
    parent: NodeId,
}

/// 悬浮胶囊形态的页签栏（与 [`NavigationBar`] 同一个句柄）。
pub type FloatingTabBar = NavigationBar;

impl NavigationBar {
    /// 换选中项：换底换色，返回是否变了（同档或下标越界返回假）。
    pub fn set_active<const N: usize>(&mut self, ui: &mut Ui<N>, i: usize) -> bool {
        if i >= self.n || i == self.active {
            return false;
        }
        for (idx, on) in [(self.active, false), (i, true)] {
            if let Some(c) = self.cells[idx] {
                self.restyle(ui, &c, on);
            }
        }
        self.active = i;
        true
    }

    fn restyle<const N: usize>(&self, ui: &mut Ui<N>, c: &TabCell, on: bool) {
        let t = self.tokens;
        let bg = if on { tint(&t) } else { self.idle_bg };
        let _ = ui.set_props(c.bg, Props::Rect(RectProps { bg, radius: self.radius, w: None, h: None }));
        let fg = if on { t.brand } else { t.font_secondary };
        let _ = ui.set_props(
            c.icon,
            Props::Icon(IconProps { id: c.icon_id, fg, w: Some(c.icon_sz), h: Some(c.icon_sz) }),
        );
        let _ = ui.set_props(
            c.label,
            Props::Text(TextProps { style: c.font.style(fg), text: c.text }),
        );
    }

    /// 这一下点击落在第几个页签上（格底、容器列、图标、小字任一命中都算）。
    pub fn hit(&self, node: NodeId) -> Option<usize> {
        self.cells.iter().position(|c| {
            c.is_some_and(|c| c.bg == node || c.col == node || c.icon == node || c.label == node)
        })
    }

    /// 第 `i` 个页签的图标节点。
    pub fn cell_icon(&self, i: usize) -> Option<NodeId> {
        self.cells.get(i).and_then(|c| c.as_ref()).map(|c| c.icon)
    }

    /// 第 `i` 个页签的小字节点。
    pub fn cell_label(&self, i: usize) -> Option<NodeId> {
        self.cells.get(i).and_then(|c| c.as_ref()).map(|c| c.label)
    }

    /// 底栏挂在叠层或根上时挪到父容器的底沿——贴底形态背景压着底部安全区，悬浮形态离左右与底边各留
    /// 边距。建树时已经做过一次，父容器的高或安全区之后变了再调一次。挂在纵向列或行里时由那个
    /// 容器按顺序摆，这里不挪。返回有没有挪。
    pub fn anchor_bottom<const N: usize>(&self, ui: &mut Ui<N>) -> Result<bool, UiError> {
        if !matches!(ui.kind_of(self.parent)?, ViewKind::Stack | ViewKind::Root) {
            return Ok(false);
        }
        ui.layout();
        let pb = ui.bounds(self.parent)?;
        let ins = ui.insets();
        let d = ui.density();
        let (x, y) = if self.floating {
            let side = crate::vp(FLOATING_BAR_MARGIN_X_VP, d);
            let w = (pb.w as u32).saturating_sub(ins.left + ins.right).saturating_sub(2 * side).max(1);
            let h = self.height;
            ui.set_props(self.frame, col(0, Some(w), Some(h), CrossAlign::Stretch).props)?;
            (
                ins.left.saturating_add(side),
                (pb.h as u32)
                    .saturating_sub(ins.bottom)
                    .saturating_sub(crate::vp(FLOATING_BAR_MARGIN_BOT_VP, d))
                    .saturating_sub(h),
            )
        } else {
            (0, (pb.h as u32).saturating_sub(self.height))
        };
        ui.set_offset(self.frame, x as i32, y as i32)?;
        Ok(true)
    }
}

/// 贴底满宽的页签栏：背景向下铺进底部安全区，图标与小字落在安全区之上。
/// 项数须在 1 到 [`TABS_MAX`] 之间、`active` 在域内，否则建树返 `NodeBad`。
pub fn navigation_bar<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    t: &Tokens,
    items: &[NavItem<'_>],
    active: usize,
    bg: Option<Color>,
) -> Result<NavigationBar, UiError> {
    tab_bar_build(ui, parent, t, items, active, bg, false)
}

/// 离底悬浮的胶囊页签栏：圆角胶囊，不吃安全区。挂在叠层或根上时自己落在底部安全区之上、离左右
/// 各留边距；挂在纵向列或行里时由那个容器摆（[`scaffold`] 把它放进一层命中透明的承载层）。
pub fn floating_tab_bar<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    t: &Tokens,
    items: &[NavItem<'_>],
    active: usize,
    bg: Option<Color>,
) -> Result<NavigationBar, UiError> {
    tab_bar_build(ui, parent, t, items, active, bg, true)
}

#[allow(clippy::too_many_arguments)]
fn tab_bar_build<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    t: &Tokens,
    items: &[NavItem<'_>],
    active: usize,
    bg_override: Option<Color>,
    floating: bool,
) -> Result<NavigationBar, UiError> {
    let n = items.len();
    if n == 0 || n > TABS_MAX || active >= n {
        return Err(UiError::NodeBad);
    }
    let d = ui.density();
    let icon = crate::vp(BAR_ICON_VP, d);
    let gap = crate::vp(TAB_GAP_VP, d);
    // 栏内容行的设计高是 48vp（图标 24vp、缝、小字）；字号比例变大后小字更高时栏跟着长。
    let font = Type::of(ui, body_font(d));
    let bar_h = fit_h(ui, crate::vp(BOTTOM_BAR_VP, d), icon.saturating_add(gap).saturating_add(font.line_h()));
    let idle_bg = bg_override.unwrap_or(if floating { t.bg_comp } else { t.bg_page });
    let radius = if floating { radius_px(BOTTOM_BAR_VP / 2, d) } else { 0 };
    let bottom_pad = if floating { 0 } else { ui.insets().bottom };
    let total_h = bar_h.saturating_add(bottom_pad);
    // 底部 inset 部分绑定留白（非浮动栏；浮动栏的边距由骨架的绑定留白负责）。
    let frame = ui.add(parent, col(0, None, None, CrossAlign::Stretch))?;
    let layers = pattern::stack(ui, frame)?;
    let bg = ui.add(layers, rect(idle_bg, radius))?;
    let inner = ui.add(layers, col(0, None, None, CrossAlign::Stretch))?;
    let bar = ui.add(
        inner,
        vspec(
            ViewKind::Grid,
            Props::Grid(GridProps { cols: n as u8, rows: 1, gap: 0, cross: CrossAlign::Stretch, w: None, h: Some(bar_h) }),
        ),
    )?;
    let top_pad = bar_h.saturating_sub(icon + gap + font.line_h()) / 2;
    let mut cells = [None; TABS_MAX];
    for (i, it) in items.iter().enumerate() {
        let on = i == active;
        let fg = if on { t.brand } else { t.font_secondary };
        let cell = pattern::stack(ui, bar)?;
        let cell_bg = ui.add(cell, rect(if on { tint(t) } else { idle_bg }, radius))?;
        let c = ui.add(cell, col(0, None, Some(bar_h), CrossAlign::Center))?;
        pattern::spacer(ui, c, 1, top_pad)?;
        let ic = ui.add(c, icon_spec(it.icon, fg, icon, icon))?;
        pattern::spacer(ui, c, 1, gap)?;
        let label = ui.add(c, text(fg, font, it.label)?)?;
        a11y(ui, label, ROLE_BUTTON, it.label);
        cells[i] = Some(TabCell {
            bg: cell_bg,
            col: c,
            icon: ic,
            icon_id: it.icon,
            icon_sz: icon,
            label,
            text: TextBuf::new(it.label)?,
            font,
        });
    }
    if !floating {
        pattern::inset_spacer(ui, inner, pattern::InsetEdge::Bottom, 0, true)?;
    }
    let out =
        NavigationBar { frame, bg, bar, cells, n, active, tokens: *t, idle_bg, radius, floating, height: total_h, parent };
    // 叠层（或根）里的缺省位是左上角：底栏自己贴到父容器的底沿；挂在纵向列或行里时由那个容器摆。
    out.anchor_bottom(ui)?;
    Ok(out)
}

/// 贴底工具条的句柄：一排动作位，背景向下铺进底部安全区。
#[derive(Debug, Clone, Copy)]
pub struct BottomAppBar {
    pub frame: NodeId,
    pub bg: NodeId,
    pub bar: NodeId,
    /// 动作位的图标节点（没有的位置是 `None`）。
    pub actions: [Option<NodeId>; ACTIONS_MAX],
    pub bg_color: Color,
    /// 整条栏的高（含底部安全区）。
    pub height: u32,
    /// 挂在哪个容器上。
    parent: NodeId,
}

impl BottomAppBar {
    /// 这一下点击落在第几个动作位上。
    pub fn action_index(&self, node: NodeId) -> Option<usize> {
        self.actions.iter().position(|a| *a == Some(node))
    }

    /// 贴底工具条挂在叠层或根上时挪到父容器的底沿（背景压着底部安全区）。建树时已经做过一次，
    /// 父容器的高或安全区之后变了再调一次。挂在纵向列或行里时由那个容器按顺序摆，这里不挪。
    /// 返回有没有挪。
    pub fn anchor_bottom<const N: usize>(&self, ui: &mut Ui<N>) -> Result<bool, UiError> {
        if !matches!(ui.kind_of(self.parent)?, ViewKind::Stack | ViewKind::Root) {
            return Ok(false);
        }
        ui.layout();
        let pb = ui.bounds(self.parent)?;
        ui.set_offset(self.frame, 0, pb.h.saturating_sub(self.height as i32))?;
        Ok(true)
    }
}

/// 贴底工具条：动作位靠左排。至多 [`ACTIONS_MAX`] 个（越帽建树返 `NodeBad`）。
pub fn bottom_app_bar<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    t: &Tokens,
    actions: &[Action<'_>],
    bg: Option<Color>,
) -> Result<BottomAppBar, UiError> {
    if actions.len() > ACTIONS_MAX {
        return Err(UiError::NodeBad);
    }
    let d = ui.density();
    let bottom_inset = ui.insets().bottom;
    let bar_h = crate::vp(BOTTOM_BAR_VP, d);
    let pad = crate::vp(BAR_PAD_VP, d);
    let gap = crate::vp(BAR_GAP_VP, d);
    let icon = crate::vp(BAR_ICON_VP, d);
    let bg_color = bg.unwrap_or(t.bg_page);
    let total_h = bar_h.saturating_add(bottom_inset);
    // 底部 inset 部分绑定留白（背景铺满整栏含 inset）。
    let frame = ui.add(parent, col(0, None, None, CrossAlign::Stretch))?;
    let layers = pattern::stack(ui, frame)?;
    let bg_node = ui.add(layers, rect(bg_color, 0))?;
    let bar = ui.add(layers, col(0, None, None, CrossAlign::Stretch))?;
    let line = ui.add(bar, row(0, None, Some(bar_h), CrossAlign::Center))?;
    pattern::spacer(ui, line, pad, 1)?;
    let mut nodes = [None; ACTIONS_MAX];
    for (i, a) in actions.iter().enumerate() {
        if i > 0 {
            pattern::spacer(ui, line, gap, 1)?;
        }
        let n = ui.add(line, icon_spec(a.icon, t.font_primary, icon, icon))?;
        a11y(ui, n, ROLE_BUTTON, a.label);
        nodes[i] = Some(n);
    }
    pattern::flex(ui, line, 1)?;
    pattern::spacer(ui, line, pad, 1)?;
    pattern::inset_spacer(ui, bar, pattern::InsetEdge::Bottom, 0, true)?;
    let out = BottomAppBar { frame, bg: bg_node, bar: line, actions: nodes, bg_color, height: total_h, parent };
    // 叠层（或根）里的缺省位是左上角：贴底栏自己贴到父容器的底沿；挂在纵向列或行里时由那个容器摆。
    out.anchor_bottom(ui)?;
    Ok(out)
}

// ---------- 页面骨架 ----------

/// 骨架底部的栏。
#[derive(Debug, Clone, Copy, Default)]
pub enum BottomBarSpec<'a> {
    /// 没有底栏：内容一直铺到底部安全区顶沿。
    #[default]
    None,
    /// 页签栏（3 到 5 个目的地）。`floating` 为假贴底满宽、背景铺进底部安全区；
    /// 为真离底悬浮成胶囊，内容从它下面穿过。
    Tabs { items: &'a [NavItem<'a>], active: usize, floating: bool, bg: Option<Color> },
    /// 贴底工具条。
    Actions { actions: &'a [Action<'a>], bg: Option<Color> },
}

/// 悬浮动作钮。
#[derive(Debug, Clone, Copy)]
pub struct FabSpec<'a> {
    pub icon: u16,
    /// 扩展标签（空串 = 纯圆形）。
    pub label: &'a [u8],
    pub on_tap: u32,
}

/// [`Scaffold`] 的参数。
#[derive(Debug, Clone, Copy, Default)]
pub struct ScaffoldSpec<'a> {
    /// 顶栏（`None` = 没有顶栏，顶部安全区留白）。
    pub top: Option<TopAppBarSpec<'a>>,
    pub bottom: BottomBarSpec<'a>,
    /// 右下角的悬浮动作钮。
    pub fab: Option<FabSpec<'a>>,
    /// 页面底色（`None` = 页底色令牌）。
    pub bg: Option<Color>,
}

/// 骨架底栏的句柄。
#[derive(Debug, Clone, Copy)]
pub enum BottomBar {
    /// 没有底栏（内容下方只留了底部安全区）。
    None,
    Tabs(NavigationBar),
    Actions(BottomAppBar),
}

impl BottomBar {
    /// 底栏连底部安全区在内占了多高。
    pub fn height(&self) -> u32 {
        match self {
            BottomBar::None => 0,
            BottomBar::Tabs(b) => b.height,
            BottomBar::Actions(b) => b.height,
        }
    }

    /// 背景色（系统栏着墨建议按它算）。
    pub fn bg_color(&self) -> Option<Color> {
        match self {
            BottomBar::None => None,
            BottomBar::Tabs(b) => Some(b.idle_bg),
            BottomBar::Actions(b) => Some(b.bg_color),
        }
    }
}

/// 页面骨架的句柄。
#[derive(Debug, Clone, Copy)]
pub struct Scaffold {
    /// 占满视口的根叠层（挂在它下面的还有对话框与提示条）。
    pub frame: NodeId,
    /// 铺满整视口（含四边安全区）的背景矩形。
    pub bg: NodeId,
    pub top: Option<TopAppBar>,
    /// 内容锚：夹在两条栏之间、让开四边安全区的列，应用往里加内容。
    pub content: NodeId,
    pub bottom: BottomBar,
    /// 悬浮动作钮。
    pub fab: Option<NodeId>,
    /// 底栏是不是悬浮形态（是则内容铺到它下面）。
    pub floating: bool,
    /// 顶栏与导航带背后各铺的是什么底色，系统栏符号该用深墨还是浅墨。
    pub ink: InkStyle,
}

/// 页面骨架：根视口是整屏，页面底色铺到物理四边；顶栏的背景向上铺进顶部安全区，
/// 底栏的背景向下铺进底部安全区（悬浮形态除外），两条栏里的按钮与标题落在安全区之内；
/// 内容锚夹在两栏之间并让开左右安全区，主轴吃满余量；悬浮动作钮落在底栏（或底部安全区）
/// 之上。安全区在这里读一次，内容区的组件不再读。
pub fn scaffold<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    t: &Tokens,
    spec: &ScaffoldSpec<'_>,
) -> Result<Scaffold, UiError> {
    let d = ui.density();
    let ins = ui.insets();
    let page_bg = spec.bg.unwrap_or(t.bg_page);
    let frame = pattern::stack(ui, parent)?;
    // 骨架拿整幅（根的子默认让开安全区；两条栏的背景要铺进安全区，所以登记铺到边）。
    ui.set_bleed(frame, true)?;
    let bg = ui.add(frame, rect(page_bg, 0))?;
    let main_col = ui.add(frame, col(0, None, None, CrossAlign::Stretch))?;
    // 主列吃满骨架的高，内容锚才分得到两条栏之间的余量。
    ui.set_flex(main_col, 1)?;

    let top = match &spec.top {
        Some(ts) => Some(top_app_bar(ui, main_col, t, ts)?),
        None => {
            // 顶/底/侧留白一律 inset 绑定：键盘弹出、旋转出侧 cutout 时跟随，不是构造期定死。
            pattern::inset_spacer(ui, main_col, pattern::InsetEdge::Top, 0, true)?;
            None
        }
    };

    let content = {
        let band = ui.add(main_col, row(0, None, None, CrossAlign::Stretch))?;
        ui.set_flex(band, 1)?;
        pattern::inset_spacer(ui, band, pattern::InsetEdge::Left, 0, false)?;
        let c = ui.add(band, col(0, None, None, CrossAlign::Stretch))?;
        ui.set_flex(c, 1)?;
        pattern::inset_spacer(ui, band, pattern::InsetEdge::Right, 0, false)?;
        c
    };

    let floating = matches!(spec.bottom, BottomBarSpec::Tabs { floating: true, .. });
    let bottom = match spec.bottom {
        BottomBarSpec::Tabs { items, active, floating: true, bg } => {
            // 悬浮胶囊承载层：叠在主列之上；承载容器与四周留白全部命中透明，只有胶囊里的页签可点。
            let layer = ui.add(frame, col(0, None, None, CrossAlign::Stretch))?;
            ui.set_hit_transparent(layer, true)?;
            pattern::flex(ui, layer, 1)?;
            let line = ui.add(
                layer,
                row(0, None, Some(crate::vp(BOTTOM_BAR_VP, d)), CrossAlign::Center),
            )?;
            ui.set_hit_transparent(line, true)?;
            let side = crate::vp(FLOATING_BAR_MARGIN_X_VP, d);
            let lp = pattern::inset_spacer(ui, line, pattern::InsetEdge::Left, side, false)?;
            ui.set_hit_transparent(lp, true)?;
            let pill = floating_tab_bar(ui, line, t, items, active, bg)?;
            ui.set_props(line, row(0, None, Some(pill.height), CrossAlign::Center).props)?;
            ui.set_flex(pill.frame, 1)?;
            let rp = pattern::inset_spacer(ui, line, pattern::InsetEdge::Right, side, false)?;
            ui.set_hit_transparent(rp, true)?;
            let bp = pattern::inset_spacer(
                ui,
                layer,
                pattern::InsetEdge::Bottom,
                crate::vp(FLOATING_BAR_MARGIN_BOT_VP, d),
                true,
            )?;
            ui.set_hit_transparent(bp, true)?;
            BottomBar::Tabs(pill)
        }
        BottomBarSpec::Tabs { items, active, floating: false, bg } => {
            BottomBar::Tabs(navigation_bar(ui, main_col, t, items, active, bg)?)
        }
        BottomBarSpec::Actions { actions, bg } => {
            BottomBar::Actions(bottom_app_bar(ui, main_col, t, actions, bg)?)
        }
        BottomBarSpec::None => {
            pattern::inset_spacer(ui, main_col, pattern::InsetEdge::Bottom, 0, true)?;
            BottomBar::None
        }
    };

    let fab = match spec.fab {
        Some(f) => {
            let bottom_base = if floating {
                ins.bottom
                    .saturating_add(crate::vp(FLOATING_BAR_MARGIN_BOT_VP, d))
                    .saturating_add(bottom.height())
            } else if !matches!(bottom, BottomBar::None) {
                bottom.height()
            } else {
                ins.bottom
            };
            let margin = crate::vp(FAB_MARGIN_VP as u32, d);
            let fab_layer = ui.add(frame, col(0, None, None, CrossAlign::Stretch))?;
            ui.set_hit_transparent(fab_layer, true)?;
            pattern::flex(ui, fab_layer, 1)?;
            let fab_row = ui.add(fab_layer, row(0, None, None, CrossAlign::Center))?;
            ui.set_hit_transparent(fab_row, true)?;
            pattern::flex(ui, fab_row, 1)?;
            let node = ui.add(
                fab_row,
                vspec(
                    ViewKind::Fab,
                    Props::Fab(crate::desc::FabProps {
                        icon: u32::from(f.icon),
                        extended_label: TextBuf::new(f.label)?,
                        on_tap: f.on_tap,
                    }),
                ),
            )?;
            a11y(ui, node, ROLE_BUTTON, if f.label.is_empty() { b"fab" } else { f.label });
            // FAB 基线 = 底部 inset + (栏高或浮动栏边距) + FAB 边距：inset 部分绑定，其余进 pad。
            let rp = pattern::inset_spacer(ui, fab_row, pattern::InsetEdge::Right, margin, false)?;
            ui.set_hit_transparent(rp, true)?;
            let bp = pattern::inset_spacer(
                ui,
                fab_layer,
                pattern::InsetEdge::Bottom,
                bottom_base.saturating_sub(ins.bottom).saturating_add(margin),
                true,
            )?;
            ui.set_hit_transparent(bp, true)?;
            Some(node)
        }
        None => None,
    };

    let status_bg = top.map(|b| b.bg_color).unwrap_or(page_bg);
    let nav_bg = match (&bottom, floating) {
        (BottomBar::Tabs(b), false) => b.idle_bg,
        (BottomBar::Actions(b), false) => b.bg_color,
        _ => page_bg,
    };
    let ink = InkStyle {
        status_light_ink: pattern::ink_style_for(status_bg),
        nav_light_ink: pattern::ink_style_for(nav_bg),
    };
    Ok(Scaffold { frame, bg, top, content, bottom, fab, floating, ink })
}

// ---------- 列表与表单小件 ----------

/// 列表行尾随的那一件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trailing<'a> {
    /// 行尾不放东西。
    None,
    /// 一枚可点的图标。
    Icon { icon: u16, label: &'a [u8], on_tap: u32 },
    /// 一个开关。
    Switch { checked: bool, on_change: u32 },
    /// 一枚角标（`count` 为 0 时不显示）。
    Badge(u32),
}

/// [`ListItem`] 的参数。
#[derive(Debug, Clone, Copy)]
pub struct ListItemSpec<'a> {
    pub leading: Option<u16>,
    pub title: &'a [u8],
    pub subtitle: Option<&'a [u8]>,
    pub trailing: Trailing<'a>,
    /// 读屏标签（`None` = 用标题）。
    pub a11y: Option<&'a [u8]>,
}

impl Default for ListItemSpec<'_> {
    fn default() -> Self {
        ListItemSpec { leading: None, title: b"", subtitle: None, trailing: Trailing::None, a11y: None }
    }
}

impl<'a> ListItemSpec<'a> {
    pub fn new(title: &'a [u8]) -> Self {
        ListItemSpec { title, ..Default::default() }
    }

    pub fn subtitle(mut self, subtitle: &'a [u8]) -> Self {
        self.subtitle = Some(subtitle);
        self
    }

    pub fn leading(mut self, icon: u16) -> Self {
        self.leading = Some(icon);
        self
    }

    pub fn trailing(mut self, trailing: Trailing<'a>) -> Self {
        self.trailing = trailing;
        self
    }
}

/// 列表行句柄。
#[derive(Debug, Clone, Copy)]
pub struct ListItem {
    /// 行卡容器。
    pub node: NodeId,
    pub leading: Option<NodeId>,
    pub title: NodeId,
    pub subtitle: Option<NodeId>,
    /// 行尾那一件的节点（开关或图标），没有时 `None`。
    pub trailing: Option<NodeId>,
    pub badge: Option<NodeId>,
    parts: [Option<NodeId>; 6],
}

impl ListItem {
    /// 这一下点击是不是落在本行上（行卡自身或行里任何一个节点都算）。
    pub fn contains(&self, node: NodeId) -> bool {
        self.node == node || self.parts.iter().any(|p| *p == Some(node))
    }

    pub fn set_title<const N: usize>(&self, ui: &mut Ui<N>, bytes: &[u8]) -> Result<(), UiError> {
        ui.set_text(self.title, bytes)
    }

    pub fn set_subtitle<const N: usize>(&self, ui: &mut Ui<N>, bytes: &[u8]) -> Result<(), UiError> {
        match self.subtitle {
            Some(s) => ui.set_text(s, bytes),
            None => Err(UiError::NodeBad),
        }
    }
}

/// 列表行：一行或两行字，可选前导图标与行尾件。行高的设计值是 [`LIST_ITEM_VP`]；字号
/// 比例变大、字比它高时行按内容长（规则见本模块的 `fit_h`）。
/// 行本身不是按钮，整行的点击用 [`ListItem::contains`] 判归属。
pub fn list_item<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    t: &Tokens,
    spec: &ListItemSpec<'_>,
) -> Result<ListItem, UiError> {
    let d = ui.density();
    let (t_font, s_font) = bar_fonts(ui, d);
    let pad = crate::vp(BAR_PAD_VP, d);
    let icon = crate::vp(BAR_ICON_VP, d);
    let text_gap = crate::vp(2, d);
    let text_block = match spec.subtitle {
        Some(_) => t_font.line_h().saturating_add(text_gap).saturating_add(s_font.line_h()),
        None => t_font.line_h(),
    };
    let row_h = fit_h(ui, crate::vp(LIST_ITEM_VP, d), text_block);
    let node = ui.add(
        parent,
        vspec(
            ViewKind::Card,
            Props::Card(CardProps { elevation: 0, corner_radius: radius_px(crate::tokens::shape::CARD, d) as u32 }),
        ),
    )?;
    let line = ui.add(node, row(0, None, Some(row_h), CrossAlign::Center))?;
    let mut parts = [None; 6];
    let gap = crate::vp(BAR_GAP_VP, d);
    parts[0] = Some(line);
    let mut k = 1;
    pattern::spacer(ui, line, pad, 1)?;
    let mut leading = None;
    if let Some(id) = spec.leading {
        let l = ui.add(line, icon_spec(id, t.font_secondary, icon, icon))?;
        leading = Some(l);
        parts[k] = Some(l);
        k += 1;
    }
    pattern::spacer(ui, line, gap, 1)?;
    let tc = ui.add(line, col(text_gap, None, None, CrossAlign::Start))?;
    ui.set_flex(tc, 1)?;
    parts[k] = Some(tc);
    k += 1;
    pattern::spacer(ui, line, gap, 1)?;
    let title = ui.add(tc, text(t.font_primary, t_font, spec.title)?)?;
    parts[k] = Some(title);
    k += 1;
    let subtitle = match spec.subtitle {
        Some(s) => {
            let n = ui.add(tc, text(t.font_secondary, s_font, s)?)?;
            parts[k] = Some(n);
            k += 1;
            Some(n)
        }
        None => None,
    };
    let (trailing, badge) = match spec.trailing {
        Trailing::None => (None, None),
        Trailing::Icon { icon: id, label, .. } => {
            let n = ui.add(line, icon_spec(id, t.font_primary, icon, icon))?;
            a11y(ui, n, ROLE_BUTTON, label);
            parts[k] = Some(n);
            (Some(n), None)
        }
        Trailing::Switch { checked, on_change } => {
            let n = ui.add(line, vspec(ViewKind::Toggle, Props::Toggle(ToggleProps { checked, on_change })))?;
            a11y(ui, n, ROLE_TOGGLE, spec.title);
            parts[k] = Some(n);
            (Some(n), None)
        }
        Trailing::Badge(count) => {
            let n = ui.add(line, vspec(ViewKind::Badge, Props::Badge(BadgeProps { count, show_dot: false })))?;
            a11y(ui, n, ROLE_TEXT, b"badge");
            parts[k] = Some(n);
            (None, Some(n))
        }
    };
    pattern::spacer(ui, line, pad, 1)?;
    a11y(ui, node, ROLE_LIST_ITEM, spec.a11y.unwrap_or(spec.title));
    Ok(ListItem { node, leading, title, subtitle, trailing, badge, parts })
}

/// 开关：`label` 是读屏标签；拨动时发 `on_change`。
pub fn switch<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    label: &[u8],
    checked: bool,
    on_change: u32,
) -> Result<NodeId, UiError> {
    let node = ui.add(parent, vspec(ViewKind::Toggle, Props::Toggle(ToggleProps { checked, on_change })))?;
    a11y(ui, node, ROLE_TOGGLE, label);
    Ok(node)
}

/// 页签条句柄（顶部的页签，只有文字）。
#[derive(Debug, Clone, Copy)]
pub struct Tabs {
    pub frame: NodeId,
    cells: [Option<TabCell>; TABS_MAX],
    pub n: usize,
    pub active: usize,
    tokens: Tokens,
}

impl Tabs {
    /// 换选中页签，返回是否变了。
    pub fn set_active<const N: usize>(&mut self, ui: &mut Ui<N>, i: usize) -> bool {
        if i >= self.n || i == self.active {
            return false;
        }
        let t = self.tokens;
        for (idx, on) in [(self.active, false), (i, true)] {
            if let Some(c) = self.cells[idx] {
                let fg = if on { t.brand } else { t.font_secondary };
                let bg = if on { tint(&t) } else { t.bg_page };
                let _ = ui.set_props(c.bg, Props::Rect(RectProps { bg, radius: 0, w: None, h: None }));
                let _ = ui.set_props(
                    c.label,
                    Props::Text(TextProps { style: c.font.style(fg), text: c.text }),
                );
            }
        }
        self.active = i;
        true
    }

    /// 这一下点击落在第几个页签上。
    pub fn hit(&self, node: NodeId) -> Option<usize> {
        self.cells.iter().position(|c| c.is_some_and(|c| c.bg == node || c.col == node || c.label == node))
    }

    /// 第 `i` 个页签的文字节点。
    pub fn cell_label(&self, i: usize) -> Option<NodeId> {
        self.cells.get(i).and_then(|c| c.as_ref()).map(|c| c.label)
    }
}

/// 顶部的页签条：只有文字，高 [`BOTTOM_BAR_VP`]，换页发应用自己记的事件（点击用 [`Tabs::hit`] 判）。
pub fn tabs<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    t: &Tokens,
    labels: &[&[u8]],
    active: usize,
) -> Result<Tabs, UiError> {
    let n = labels.len();
    if n == 0 || n > TABS_MAX || active >= n {
        return Err(UiError::NodeBad);
    }
    let d = ui.density();
    let bar_h = crate::vp(BOTTOM_BAR_VP, d);
    let font = Type::of(ui, body_font(d));
    let frame = ui.add(
        parent,
        vspec(
            ViewKind::Grid,
            Props::Grid(GridProps { cols: n as u8, rows: 1, gap: 0, cross: CrossAlign::Stretch, w: None, h: Some(bar_h) }),
        ),
    )?;
    let mut cells = [None; TABS_MAX];
    for (i, label) in labels.iter().enumerate() {
        let on = i == active;
        let cell = pattern::stack(ui, frame)?;
        let bg = ui.add(cell, rect(if on { tint(t) } else { t.bg_page }, 0))?;
        let c = ui.add(cell, col(0, None, Some(bar_h), CrossAlign::Center))?;
        let node = ui.add(c, text(if on { t.brand } else { t.font_secondary }, font, label)?)?;
        a11y(ui, node, ROLE_BUTTON, label);
        cells[i] = Some(TabCell {
            bg,
            col: c,
            icon: node,
            icon_id: 0,
            icon_sz: 0,
            label: node,
            text: TextBuf::new(label)?,
            font,
        });
    }
    Ok(Tabs { frame, cells, n, active, tokens: *t })
}

/// 筛选片：`selected` 是选中态，点击发 `on_tap`。
pub fn chip<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    label: &[u8],
    selected: bool,
    on_tap: u32,
) -> Result<NodeId, UiError> {
    let node = ui.add(
        parent,
        vspec(ViewKind::Chip, Props::Chip(crate::desc::ChipProps { label: TextBuf::new(label)?, selected, on_tap })),
    )?;
    a11y(ui, node, ROLE_BUTTON, label);
    Ok(node)
}

/// 角标：`count` 为 0 时不显示，超过 99 显示「99+」。
pub fn badge<const N: usize>(ui: &mut Ui<N>, parent: NodeId, count: u32) -> Result<NodeId, UiError> {
    let node = ui.add(parent, vspec(ViewKind::Badge, Props::Badge(BadgeProps { count, show_dot: false })))?;
    a11y(ui, node, ROLE_TEXT, b"badge");
    Ok(node)
}

/// 进度指示：`value` 是千分比（0 到 1000）。
pub fn progress<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    value: u32,
    style: ProgressStyle,
) -> Result<NodeId, UiError> {
    let node = ui.add(parent, vspec(ViewKind::Progress, Props::Progress(ProgressProps { value, style })))?;
    a11y(ui, node, ROLE_TEXT, b"progress");
    Ok(node)
}

/// 分隔线：厚 1vp，宽随父。
pub fn divider<const N: usize>(ui: &mut Ui<N>, parent: NodeId) -> Result<NodeId, UiError> {
    let node = ui.add(
        parent,
        vspec(ViewKind::Divider, Props::Divider(DividerProps { thickness: 1, inset_start: 0, inset_end: 0 })),
    )?;
    Ok(node)
}

// ---------- 浮层：对话框、底部抽屉、提示条、搜索框 ----------

/// [`Dialog`] 的参数。
#[derive(Debug, Clone, Copy)]
pub struct DialogSpec<'a> {
    pub title: &'a [u8],
    pub body: &'a [u8],
    /// 确认钮的文字（`None` = 没有确认钮）。
    pub confirm: Option<&'a [u8]>,
    /// 取消钮的文字（`None` = 没有取消钮）。
    pub cancel: Option<&'a [u8]>,
    pub on_confirm: u32,
    pub on_cancel: u32,
}

impl Default for DialogSpec<'_> {
    fn default() -> Self {
        DialogSpec { title: b"", body: b"", confirm: None, cancel: None, on_confirm: 0, on_cancel: 0 }
    }
}

/// 对话框句柄。关掉它就是把 `root` 从树上摘掉。
#[derive(Debug, Clone, Copy)]
pub struct Dialog {
    /// 浮层根（叠层：遮罩在下、面板在上）。
    pub root: NodeId,
    /// 遮罩（盖满它所在的叠层）。
    pub scrim: NodeId,
    /// 面板（圆角底）。
    pub panel: NodeId,
    /// 标题（登记了换行：长标题按面板内宽断行）。
    pub title: NodeId,
    /// 正文（登记了换行；无正文为 None）。
    pub body: Option<NodeId>,
    /// 确认钮。
    pub confirm: Option<NodeId>,
    pub cancel: Option<NodeId>,
}

impl Dialog {
    /// 这一下点击是不是落在面板之外的遮罩上（调用方据此决定关不关）。
    pub fn hit_outside(&self, node: NodeId) -> bool {
        node == self.scrim
    }
}

/// 模态对话框：压暗的遮罩盖满所在的叠层，面板按内容的实尺寸**在安全区内**居中。
/// `parent` 传页面骨架的根叠层（[`Scaffold::frame`]）就会盖住整页并铺到物理四边；遮罩
/// 可以压到 cutout 上，面板的宽度上限与中心取自 [`Ui::display_rect`]——此前按整幅
/// frame_size/host 居中，刘海、状态栏、底部导航带或左右 cutout 下面板会压进系统区。
/// 点遮罩本身不关，关闭走取消钮、确认钮或返回键。面板是圆角底加内容（没有投影——
/// 绘图核的阴影留给后续刀）。
pub fn dialog<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    t: &Tokens,
    spec: &DialogSpec<'_>,
) -> Result<Dialog, UiError> {
    let d = ui.density();
    let safe = ui.display_rect();
    let pad = crate::vp(DIALOG_PAD_VP, d);
    let side = crate::vp(BAR_PAD_VP, d) * 2;
    let room = (safe.w.max(0) as u32).saturating_sub(side);
    let panel_w = crate::vp(DIALOG_VP, d).min(room).max(1);
    let radius = radius_px(PANEL_RADIUS_VP, d);
    let root = ui.add(parent, vspec(ViewKind::Stack, Props::Stack(StackProps { align: StackAlign::Start })))?;
    let scrim = ui.add(root, rect(scrim(t), 0))?;
    // 先立底再立内容（后画的盖在前画的上面），量到内容的高之后才给底定尺寸、再把两者挪到正中。
    let panel = ui.add(
        root,
        vspec(
            ViewKind::Rect,
            Props::Rect(RectProps { bg: t.w.card_bg, w: Some(panel_w), h: Some(1), radius }),
        ),
    )?;
    let c = ui.add(root, col(0, Some(panel_w), None, CrossAlign::Stretch))?;
    let padded = ui.add(c, vspec(ViewKind::Pad, Props::Pad(PadProps { all: pad })))?;
    let inner_w = panel_w.saturating_sub(pad.saturating_mul(2)).max(1);
    let inner = ui.add(padded, col(crate::vp(12, d), Some(inner_w), None, CrossAlign::Start))?;
    let title = ui.add(inner, text(t.font_primary, Type::of(ui, title_font(d)), spec.title)?)?;
    // 长标题/正文按面板内宽换行（L5 首刀；此前单行溢出面板被裁）。
    ui.set_text_wrap(title, true)?;
    a11y(ui, title, ROLE_TEXT, spec.title);
    let body = if !spec.body.is_empty() {
        let b = ui.add(inner, text(t.font_secondary, Type::of(ui, body_font(d)), spec.body)?)?;
        ui.set_text_wrap(b, true)?;
        a11y(ui, b, ROLE_TEXT, spec.body);
        Some(b)
    } else {
        None
    };
    // 按钮放不下就竖排（Material 同律）：两标签固有宽 + 缝 > 面板内宽 → 改为纵向 Stretch
    // 列、各按钮满内宽；放得下照旧横排居中。
    let gap = crate::vp(BAR_GAP_VP, d);
    let labels = [spec.cancel, spec.confirm];
    let n_labels = labels.iter().flatten().count() as u32;
    let need: u32 = labels.iter().flatten().map(|l| ui.button_width(l)).sum::<u32>()
        + gap.saturating_mul(n_labels.saturating_sub(1));
    let stacked = n_labels == 2 && need > inner_w;
    let buttons = if stacked {
        ui.add(inner, col(gap, Some(inner_w), None, CrossAlign::Stretch))?
    } else {
        ui.add(inner, row(gap, Some(inner_w), None, CrossAlign::Center))?
    };
    pattern::flex(ui, buttons, 1)?;
    let mut cancel = None;
    if let Some(label) = spec.cancel {
        let n = ui.add(
            buttons,
            vspec(
                ViewKind::Button,
                Props::Button(ButtonProps { label: TextBuf::new(label)?, style: ButtonStyle::Text, on_tap: spec.on_cancel }),
            ),
        )?;
        if stacked {
            ui.set_fill_width(n, true)?; // 竖排：等宽满内宽（Material 同律）
        }
        a11y(ui, n, ROLE_BUTTON, label);
        cancel = Some(n);
    }
    let mut confirm = None;
    if let Some(label) = spec.confirm {
        let cn = ui.add(
            buttons,
            vspec(
                ViewKind::Button,
                Props::Button(ButtonProps { label: TextBuf::new(label)?, style: ButtonStyle::Filled, on_tap: spec.on_confirm }),
            ),
        )?;
        if stacked {
            ui.set_fill_width(cn, true)?;
        }
        a11y(ui, cn, ROLE_BUTTON, label);
        confirm = Some(cn);
    }
    ui.layout();
    let content = ui.bounds(c)?;
    let panel_h = content.h.max(1) as u32;
    ui.set_props(panel, Props::Rect(RectProps { bg: t.w.card_bg, w: Some(panel_w), h: Some(panel_h), radius }))?;
    ui.layout();
    let x = safe.x.saturating_add((safe.w.saturating_sub(panel_w as i32) / 2).max(0));
    let y = safe.y.saturating_add((safe.h.saturating_sub(panel_h as i32) / 2).max(0));
    ui.set_offset(panel, x, y)?;
    ui.set_offset(c, x, y)?;
    Ok(Dialog { root, scrim, panel, title, body, confirm, cancel })
}

/// 底部抽屉（与 [`pattern::Sheet`] 同一个句柄：跟手拖拽开合，没有遮罩）。
pub type BottomSheet = pattern::Sheet;

/// 底部抽屉：面板宽 = **安全区宽**（不铺到左右 cutout 上），高是面板内容的高加底部
/// 安全区，`frame` 自动锚在安全区底沿——closed 时面板顶 = 安全区底，open 时占安全区
/// 底部 `panel_h + bottom` 那一段。此前取整屏宽、不锚底，调用方漏锚就从父容器顶部出现，
/// 横屏侧刘海下面板铺进 cutout。往 `content` 里加内容时自己给底部留出安全区那么高。
pub fn bottom_sheet<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    t: &Tokens,
    panel_h: u32,
) -> Result<BottomSheet, UiError> {
    let safe = ui.display_rect();
    let w = safe.w.max(0) as u32;
    let h = panel_h.saturating_add(ui.insets().bottom).min(safe.h.max(0) as u32).max(1);
    let sh = pattern::Sheet::attach(ui, parent, t, w, h)?;
    // 锚定按**实际布局位置**算差值：parent 是 root 时 RootGuide 已把 frame 内缩进安全区，
    // parent 是 bleed 的骨架 frame 时 frame 在 (0,0)——两种挂法都落到同一绝对位置。
    ui.layout();
    let fb = ui.bounds(sh.frame)?;
    let target_y = safe.y.saturating_add(safe.h).saturating_sub(h as i32);
    ui.set_offset(sh.frame, safe.x.saturating_sub(fb.x), target_y.saturating_sub(fb.y))?;
    Ok(sh)
}

/// 提示条句柄（帧拍轮询 [`snackbar_expired`]，到期把 `node` 摘掉）。
#[derive(Debug, Clone, Copy)]
pub struct Snackbar {
    /// 提示条根（卡片）。
    pub node: NodeId,
    pub text: NodeId,
    /// 出现的时刻（纳秒）。
    pub born_ns: u64,
}

/// 底部提示条：中性深底白字，水平居中，下沿离 `bottom_lift` 之上再留 [`SNACKBAR_MARGIN_VP`]。
/// `parent` 传页面骨架的根叠层（[`Scaffold::frame`]）；`bottom_lift` 是它下方那条线离视口底沿
/// 的高（底栏连安全区的高，或只有安全区时安全区的高）。条的尺寸按文字实宽与字格高算出来，
/// 不依赖布局遍历。
pub fn snackbar<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    msg: &[u8],
    now_ns: u64,
    bottom_lift: u32,
) -> Result<Snackbar, UiError> {
    let d = ui.density();
    let font = Type::of(ui, body_font(d));
    let pad = crate::vp(DIALOG_PAD_VP / 2, d);
    let radius = radius_px(crate::tokens::shape::SNACKBAR, d);
    let w = font.width(ui, msg).saturating_add(pad * 2);
    let h = font.line_h().saturating_add(pad * 2);
    let (vw, vh) = ui.frame_size();
    let node = ui.add(parent, row(0, Some(w), Some(h), CrossAlign::Stretch))?;
    let layers = pattern::stack(ui, node)?;
    ui.add(layers, rect(SNACKBAR_BG, radius))?;
    let c = ui.add(layers, col(0, None, Some(h), CrossAlign::Center))?;
    let padded = ui.add(c, vspec(ViewKind::Pad, Props::Pad(PadProps { all: pad })))?;
    let text_node = ui.add(padded, text(SNACKBAR_FG, font, msg)?)?;
    a11y(ui, text_node, ROLE_TEXT, msg);
    let x = (vw.saturating_sub(w) / 2) as i32;
    let y = (vh.saturating_sub(bottom_lift).saturating_sub(crate::vp(SNACKBAR_MARGIN_VP, d)).saturating_sub(h)) as i32;
    ui.set_offset(node, x, y)?;
    Ok(Snackbar { node, text: text_node, born_ns: now_ns })
}

/// 提示条到没到期。
pub fn snackbar_expired(s: &Snackbar, now_ns: u64) -> bool {
    now_ns.saturating_sub(s.born_ns) >= SNACKBAR_TTL_NS
}

/// [`SearchBar`] 的参数。
#[derive(Debug, Clone, Copy)]
pub struct SearchBarSpec<'a> {
    pub placeholder: &'a [u8],
    pub max_len: u32,
}

/// 搜索框句柄：文字在引擎的输入框里，读用 [`Ui::input_text`]，键盘走 [`Ui::key_input`]。
pub struct SearchBar {
    /// 声明高容器。
    pub frame: NodeId,
    /// 圆角底。
    pub bg: NodeId,
    /// 输入框节点。
    pub input: NodeId,
}

/// 搜索框：圆角的输入面。它不读安全区（放进顶栏或内容区都行）。
pub fn search_bar<const N: usize>(
    ui: &mut Ui<N>,
    parent: NodeId,
    t: &Tokens,
    spec: &SearchBarSpec<'_>,
) -> Result<SearchBar, UiError> {
    let d = ui.density();
    let h = crate::vp(BOTTOM_BAR_VP, d);
    let pad = crate::vp(BAR_PAD_VP, d);
    let frame = ui.add(parent, col(0, None, Some(h), CrossAlign::Stretch))?;
    let layers = pattern::stack(ui, frame)?;
    let bg = ui.add(layers, rect(t.w.input_bg, radius_px(BOTTOM_BAR_VP / 2, d)))?;
    let inner = ui.add(layers, col(0, None, Some(h), CrossAlign::Stretch))?;
    let band = ui.add(inner, row(0, None, Some(h), CrossAlign::Center))?;
    pattern::spacer(ui, band, pad, 1)?;
    let input = ui.add(
        band,
        vspec(
            ViewKind::Input,
            Props::Input(InputProps {
                placeholder: TextBuf::new(spec.placeholder)?,
                max_len: spec.max_len,
                input_kind: InputKind::Text,
            }),
        ),
    )?;
    ui.set_flex(input, 1)?;
    pattern::spacer(ui, band, pad, 1)?;
    Ok(SearchBar { frame, bg, input })
}
