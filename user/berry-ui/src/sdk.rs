//! BerryUI SDK 门面：现役编译面的公开名，应用开发者从这里引（2026-12-03 界面 SDK 阶段三）。
//!
//! 门面只做再导出：名字都来自编进 `berry-ui` 的模块，写错名字编译不过。公开项登记在
//! `tools/sdk_api.toml`，由 `tools/sdk_ledger.py --sync` 对着本文件重算、`--check` 在 CI 里对账。
//!
//! 进门面前先满足三件事：参数或句柄是纯数据或 `&mut self` 门面、有宿主测试、`no_std`
//! 零分配。要改这里的名字或签名，先改对应的规格（组件包见
//! `docs/BerryUI-Shell组件包-v1.0.md`，核心面见 `docs/BerryUI-F2核心盘点-v1.0.md`）。
//!
//! 名字冲突的取舍：新旧同名时门面只出新件。`shell::chip`、`shell::list_item`、`shell::divider`
//! 盖过旧配方里的同名函数；旧配方仍可经 `berry_ui::pattern::` 引到，留给没迁的调用面。

// —— 核心面：描述、布局、度量、主题、引擎门面 ——

pub use berry_gfx::cmd::{BlendMode, Color, BLEND_MODES};
pub use berry_gfx::font::FontSize;
/// G5 刀 3：形态（`ShellKind::infer(&HardwareCaps)`——规格里的 `FormFactor`）。
pub use berry_gfx::tier::ShellKind;
pub use berry_gfx::tier::MotionCeiling;
/// G6 刀 1：G3/G5 刀 1 的门面投影——铰链带与布局形态。
pub use berry_guiproto::{
    split_edge_hint, Hinge, HINGE_NONE, WmLayout, SPLIT_EDGE_FRAC_DEN, SPLIT_EDGE_FRAC_NUM, WM_SYS_F_TITLEBAR,
    WM_TITLEBAR_H,
};
pub use crate::damage::{DamageSet, RectI};
pub use crate::desc::{
    Axis, ButtonProps, ButtonStyle, CardProps, CheckProps, ChipProps, ColProps, DividerProps, GridProps,
    IconProps, ImageProps, Insets, InputKind, InputProps, Msg, MsgBuf, NodeId, Orientation, PERMILLE_MAX,
    PadProps, ProgressProps, ProgressStyle, Props, RectProps, RowProps, ScrollProps, StackAlign,
    StackProps, TextBuf, TextProps, TextStyle, ToggleProps, ViewKind, ViewSpec,
};
pub use crate::flow::Pager;
pub use crate::frame::{VoteBallot, SOFT_RENDER_HEAVY_PX};
pub use crate::hit::PtrEvent;
pub use crate::layout::{CrossAlign, DisplayArea, DisplayFeature, DisplayTreeSlot, PanePreference};
/// G3 刀 2a：面板拓扑——与 `DisplayArea`（一块屏内的分区选择器）是两层。
pub use crate::display_area::{
    DisplayTopology, FoldState, Panel, FOLD_CLOSED_MAX_DEG, FOLD_OPEN_MIN_DEG, TOPOLOGY_FEATURES_MAX,
};
pub use crate::metrics::TextEm;
pub use crate::metrics::{
    FACE_CUSTOM_BASE, FACE_INHERIT, FACE_MONO, FACE_SANS, FACE_SERIF, MAX_TEXT_PX,
};
pub use crate::step::FixedStep;
pub use crate::swipe::{SwipePager, SNAP_PAINT_MIN_NS};
pub use crate::text_edit::KeyAct;
pub use crate::theme::{Theme, Tokens};
pub use crate::tokens::{
    DesignScale, FontFamily, TypeRole, TypeToken, FONT_SCALE_DEFAULT, FONT_SCALE_MAX, FONT_SCALE_MIN,
    RADIUS_SCALE_DEFAULT, RADIUS_SCALE_MAX, RADIUS_SCALE_MIN,
};
#[cfg(feature = "vector")]
pub use crate::vector::{install, install_system, records, scratch};
pub use crate::{
    Coverage, Density, IconSource, MotionBudget, MotionPolicy, ProportionalTextMetrics, ROLE_BUTTON, ROLE_IMAGE, ROLE_LIST_ITEM,
    ROLE_TEXT, ROLE_TOGGLE, TextMetrics, TextProbe, TextScratch, Ui, UiError, UiMain, density_for, SHADOW_BLUR_MAX,
    drag_slop_px_for, vp, MSG_MAX, PRESS_MAP_MAX, HIT_TRANSPARENT_MAX, FLEX_MAP_MAX, BLEED_MAX,
    MAX_NODES, TEXT_INLINE,
};

// —— 旧配方里没有后继者的件：结构小工具、页栈、手势件、分段与步进 ——

pub use crate::pattern::{
    flex, spacer, stack, ItemState, NavHost, NavPage, NavStack, Refresh, Seg, Sheet, SwipeItem,
    DragReorder, Drawer, TabBar, TabSlot, APP_BAR_BACK, ICON_SZ, LISTITEM_H, LISTITEM_PAD_X,
    LISTITEM_RADIUS, TOPBAR_H,
};

// —— 组件包：页面骨架、两条栏、列表与表单小件、浮层 ——

pub use crate::shell::{
    badge, bottom_app_bar, bottom_sheet, dialog, divider, floating_tab_bar, list_item, navigation_bar,
    progress, scaffold, search_bar, snackbar, snackbar_expired, switch, tabs, tint, title_font, body_font, Type,
    scrim, top_app_bar, Action, BottomAppBar, BottomBar, BottomBarSpec, Dialog, DialogSpec, FabSpec,
    FloatingTabBar, ListItem, ListItemSpec, NavButton, NavigationBar, Scaffold, ScaffoldSpec, SearchBar,
    SearchBarSpec, Snackbar, TabItem, Tabs, TitleAlign, TopAppBar, TopAppBarSpec, Trailing, ACTIONS_MAX,
    BAR_GAP_VP, BAR_ICON_VP, BAR_PAD_VP, BOTTOM_BAR_VP, DIALOG_PAD_VP, DIALOG_VP, FAB_MARGIN_VP,
    FLOATING_BAR_MARGIN_BOT_VP, FLOATING_BAR_MARGIN_X_VP, LIST_ITEM_VP, PANEL_RADIUS_VP, SNACKBAR_BG,
    SNACKBAR_FG, SNACKBAR_MARGIN_VP, SNACKBAR_TTL_NS, SUBTITLE_EXTRA_VP, SUBTITLE_GAP_VP, TAB_GAP_VP,
    TABS_MAX, TOP_APP_BAR_VP,
};
