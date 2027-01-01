//! desktop —— 桌面静态面（GUI-8 段③ W1，docs/GUI-8实施设计草案-v1.0.md §4
//! 段③「布局桩」；波3-件⑦ 起状态栏底座/scrim/文本叶抽入
//! appshell::scene——本模块只留桌面特化）。
//!
//! 责任：一次性建桌面保留树——OH 官方壁纸 + phone 状态栏（appshell::scene
//! 整条装配）+ SwipePager 四页 × Grid 5×4 槽板 + 常驻 Dock + a11y 骨架
//!（32/32）。数据源 = berry-layout 布局 ×
//! icons 注册表（注册表空 → 布局 0 cell → 全占位格 label "-"，W1 冻结
//! 相常态形态）。**帧循环/翻页/点击全无**——`frameloop`（W2）经本模块
//! 公开面驱动：`pager`（on_msg/tick）+ `slots` 槽表（命中映射/spawn）+
//! `rehang_a11y`（翻页重挂当前页）。
//!
//! 裁决出处（草案 §3）：
//!
//! - **裁决六（壁纸形态）**：OH 官方壁纸 Icon 全幅（`wallpaper.rs` 预采样
//!   静态源，SmoothArgb 放大——2026-11-06 ccc80954 起替旧三 Rect 带状
//!   形态）；Root 直接子插入序 = 自底向上 z 序（paint.rs 前序头先发 =
//!   先插者在底）：壁纸 → 状态栏 scrim 衬底 → 内容列。
//! - **裁决四-e（归属）**：状态栏/壁纸 = launcher 窗口内容层（非 wmd
//!   系统窗）——D3 单 wm 客户端不变量保持，gfxdemo `WM ok` 零连带。
//! - **裁决八（a11y OH phone 形 32/32）**：状态栏 4 件 ROLE_TEXT + 4 页
//!   Grid 容器 ROLE_LIST + 当前页 20 格 ROLE_BUTTON + 4 个 Dock 位
//!   ROLE_BUTTON = 32/32；翻页 take/set 重挂当前页（`rehang_a11y`）。
//!   press_map v1 不做（视觉反馈归 W2 spawn 回执标记行）。波一刀 B 的
//!   加载/呼吸灯**不占 a11y 槽**（32 帽满；时区只进时钟标签、2026-12-03 起不上屏）；屏上的 SIM 小字
//!   2026-12-02 随顶栏改主流排布撤出（见下）。
//!   **波一刀 D 修订**：页容器 ROLE_LIST 4 页全挂改**当前页单挂**
//!   （`rehang_a11y` 同批 take/set）——腾 3 槽给三键导航 ROLE_BUTTON，
//!   常态恰满 32（4 状态 + 1 页容器 + 20 格 + 4 dock + 3 键；非当前页
//!   本就非可见页，不出 a11y 树是三系常规形态）。
//! - **裁决 D（几何）**：屏幕几何全经 wm GETINFO 动态（`ui.viewport()`
//!   ——Root/带高/Grid 高全派生），禁硬编 800×600；字号档/图标 px 等
//!   字体面常量不属屏幕参数，不在此列。
//!
//! 波一刀 B（状态栏可信化，`research/桌面UX审计/02` §6.1 M1）：①状态栏
//! scrim 衬底（Rect 无 alpha——50% 黑预混壁纸顶色，§3.2 对比达标）；
//! ②真时钟——`clock: Option<[u8;5]>` 建树参数（main 经
//! `berry_clock_read(CLOCK_REALTIME)` 单次取值；None = 注入缺席回退
//! 12:00 静态占位），frameloop 每分钟 set_text 续摆；③模拟
//! 态标注——原先左组挂 SIM 小字（QEMU 无真值源：信号/电池恒满格为模拟
//! 值）；2026-12-02 顶栏改主流排布（owner：时间最左，右边从右往左电池、
//! 蜂窝信号、WiFi）后不在屏上，建树后打一行诊断
//! （`scene::STATUS_ICONS_SIMULATED`）。排布的装配在 appshell::scene。
//!
//! 波一刀 D（三键导航，`research/桌面UX审计/02` §6.1 M2）：底部三键
//! 返回/桌面/关机——返回 v1 = 翻页语义（上一页，page 0 无操作；应用内
//! 返回随 wmd 系统键语义刀 I2）；桌面 = 回首页 page 0（已在 = 无操作）；
//! 关机 = 二击 3s 窗确认（armed 态换暗红警示面，frameloop set_props
//! 换 id）→ 内核 `power_off`（0x88，PSCI SYSTEM_OFF——失败 eprintln
//! 诊断降级不 fail）。命中区 = 键 Icon 节点整体：big 132px（44vp×3）/
//! 紧凑 44px（应用规范 §3.2 硬指标下限）；视觉边界对比 = 键深底对壁纸
//! ≥3:1（底色 CLEAR_BG 同族）。三键只在桌面态有效（应用全屏独占时
//! 随 launcher 内容层整层被盖——02 号 §2.3 边界，SYSTEM 窗随 I1）。
//!
//! 树规模（最坏满图标）：1 Root + 壁纸 1 + scrim 1 + 内容列 1 + 状态栏
//! 13（时钟/加载/呼吸三文本 + 三图标 + 状态栏整条、那一行、左右两组、三段留白）+ grid top 1 + pager 10 + 4×(Grid+20
//! Pad+20 内 Col+20 Icon+20 Text) + filler 1 + Dock 17（Row + 4×(叠层 +
//! + 段面 + 内缩容器 + 命中面)）+ 导航条 4（Row + 3 键 Icon）+ 带区底图槽 1 = **374 节点**
//! < MAX_NODES=512。

use berry_appshell as appshell;
use berry_guiproto as gp;
use berry_gfx::cmd::Color;
use berry_gfx::font::FontSize;
use berry_ui::desc::{ColProps, GridProps, IconProps, PadProps, RectProps, RowProps, StackAlign, StackProps};
use berry_ui::layout::CrossAlign;
use berry_ui::swipe::SwipePager;
use berry_ui::{NodeId, Props, TextBuf, UiError, UiMain, ViewKind, ViewSpec, ROLE_BUTTON};

use appshell::launchlayout::{PAGES, SLOTS_PER_PAGE};
use appshell::scene::{self, text_spec_px};

use crate::icons;
use crate::icons::{AppEntry, NO_ICON};
use crate::layout_io::OwnedLayout;
use crate::settings_io::{BootMode, Settings};
use crate::syspages;

// —— 派生几何（字体档单源派生，非屏幕参数硬编——裁决 D 注记）——

/// Dock 常驻图标数（PhoneSmartDock max=4）。
pub(crate) const DOCK_SLOTS: usize = 4;

/// ROLE_LIST —— berry-ui 角色常量域（wire u8 0..=5 在册）之外的**开放
/// 值域 host 扩展**（lib.rs 角色常量族头注明文「host 可扩」）：6 =
/// launcher 扩 LIST（页 Grid 容器）。
pub(crate) const ROLE_LIST: u8 = 6;

/// 桌面格按压面初始底色（刀 B）：OH 壁纸网格区深青黑近似（伪装透明）。
/// 退役（owner 2026-11-17 沉浸裁定）：桌面格底块撤——保留常量供回退参考。
// const CELL_FACE_BG_RETIRED: Color = Color { r: 0x04, g: 0x2E, b: 0x33 };
// 导航键按压面底色已退役（P0-① 裁决 2026-11-17：撤 Rect 底块，白符号
// 直浮壁纸——.agents/plans/2026-11-17-图标透明与系统栏跟随综合裁决.md）。


/// 波3-件⑤：桌面页有主格的 a11y 挂载帽（预算 = A11Y_MAX 32 − 底座 16
///（状态栏 4 + dock 4 + 五键 5 + tab 三页位 3）− 页容器 1；满注册表
/// 20 格超帽时行主序截断——帽内诚实收口面）。
const A11Y_CELL_CAP: usize = 15;

/// 导航带/桌面 taskbar 高（像素；Phone/Tablet/Watch 取协议导航带，Desktop 取 Launcher-owned 40/44vp 底栏，经 [`berry_appshell::display`]；放大动画和桌面建树共用）。
pub fn nav_bar_h(w: u32, h: u32) -> u32 {
    berry_appshell::display::bottom_bar_h(berry_appshell::display::spec_for(w, h))
}

/// 关机二击确认窗（防误触——两次点击 3s 内才生效；过期回常态）。
pub const POWER_ARM_WINDOW_NS: u64 = 3 * 1_000_000_000;
/// a11y 页容器 label。
const PAGE_LABELS: [&[u8]; PAGES] = [b"page 0", b"page 1", b"page 2", b"page 3"];
/// 空槽占位 label。
const PLACEHOLDER: &[u8] = b"";
/// 常驻 Dock app（OH PhonePresetDockItem 官方四件；big 档从网格去重，紧凑档进网格）。
/// GUI 验收双 app（官方桌面常态隐藏，只保留后台/spawn 面）。
const TEST_IDS: [&[u8]; 2] = [b"APPDEMO", b"APPQUIET"];
/// OH PhonePresetDockItem 官方顺序。
pub(crate) const DOCK_IDS: [&[u8]; DOCK_SLOTS] = [b"CONTACTS", b"PHOTOS", b"SETTINGS", b"TERMINAL"];

/// 格 label 配色（ICON_FG 同族弱一档；文本白 TEXT_FG 单源 =
/// appshell::scene）。
const LABEL_FG: Color = Color { r: 228, g: 228, b: 232 };
/// 图标 tint 色（Icon Argb 源不消费 fg——`paint.rs emit_image` 直写
/// 像素；仅 mono/Bits 源着墨。刀 D：frameloop `set_power_face` 复用）。
pub(crate) const ICON_FG: Color = Color { r: 230, g: 230, b: 235 };

/// 导航符号的着色（符号蒙版没有颜色——前景色在这里给）。
pub(crate) fn nav_glyph_color() -> Color {
    let [r, g, b] = icons::NAV_GLYPH_RGB;
    Color { r, g, b }
}

/// 一格桌面的建树产物（W2 帧循环消费面）。四面皆归：格里的 cell、item、icon、label 四类节点
/// 都归本格（命中映射单源 [`Slot::owns`]）；dock 槽的命中面是一枚显式尺寸的空容器，四类节点
/// 同指它。
#[derive(Clone, Copy)]
pub struct Slot {
    /// 格容器（网格格 = Pad；a11y ROLE_BUTTON 锚 + hit 容器）。
    pub cell: NodeId,
    /// 装着图标与标签的 item Col（网格格专有；图标左右两侧的空带、图标与标签之间的缝都
    /// 落在它上面——它不登记，这些部位点下去就开不了应用）。dock 槽同指 cell。
    pub item: NodeId,
    /// 按压视觉面（cell 下内衬 Rect——press_map 承载，刀 B）。
    pub press_face: Option<NodeId>,
    /// label Text 节点（Click 命中可能是它——最深叶命中面）。
    pub label_node: NodeId,
    /// 图标节点（占位/无图标格 = None；命中映射同上）。
    pub icon: Option<NodeId>,
    /// 格主注册表索引（占位/幽灵格 = None——不可 spawn）。
    pub app: Option<usize>,
    /// a11y label 字节（rehang 重挂单源——建树时定格）。
    label_buf: TextBuf,
    /// 空槽（横屏每页 12 格之外的槽位）：不归任何节点、不进按压表、不挂读屏。
    blank: bool,
}

impl Slot {
    /// 节点归不归本格（槽命中映射单源——frameloop 的点击路与幂等窗查询面都只认它）：格容器、
    /// item 容器、按压面、标签、图标五个节点字段里任一与 `node` 相同即归本格；格子之间的缝
    /// 落在 Grid 容器上，不归任何格。
    pub fn owns(&self, node: NodeId) -> bool {
        !self.blank
            && (node == self.cell
            || node == self.item
            || self.press_face == Some(node)
            || node == self.label_node
            || self.icon == Some(node))
    }
}

/// 桌面静态面句柄（`build` 产物——W2 frameloop 消费）。
pub struct Desktop {
    /// 普通屏为根节点；分区屏为带有绘制与命中裁剪的滚动容器。
    pub pane_host: NodeId,
    /// 分页控制器（翻页状态机 + track offset 唯一写者）。
    pub pager: SwipePager,
    /// 槽表 `[页][行×GRID_COLS+列]`。
    pub slots: [[Slot; SLOTS_PER_PAGE]; PAGES],
    /// 常驻 dock 槽（PhoneSmartDock max=4；点击与网格同映射）。
    pub dock: [Slot; DOCK_SLOTS],
    /// 状态栏时钟文本节点（波一刀 B：REALTIME 摆字——frameloop 每分钟
    /// set_text 等长换文 = 纯 PAINT；a11y label 同步 in-place 覆写、带时区）。
    pub clock: NodeId,
    /// 状态栏加载指示灯（塞班式——frameloop spawn 链驱动：点击置字
    /// "*" 点亮、ack 归来清空熄灭；空文本零宽 = 视觉缺席）。
    pub busy: NodeId,
    /// 状态栏运行呼吸灯（塞班式——frameloop 1Hz 翻字脉动：活应用窗在
    /// 场期间 "o"↔"" 交替；表查无活窗即熄）。
    pub breath: NodeId,
    /// 状态栏整套句柄（时钟、两枚指示灯、左组与右组——前台态下左组里的改动标左组整组，
    /// 见 `appshell::scene::StatusNodes`）。
    pub status: scene::StatusNodes,
    /// 三键导航（波一刀 D）：返回/桌面/关机 Icon 节点（frameloop
    /// `Msg::Click` 命中面 + 关机 armed 态 set_props 换 id 的锚）。
    pub nav: NavNodes,
    /// 导航带整行容器节点（透明墨面作用域根之一，覆盖三枚导航键）。
    pub nav_bar: NodeId,
    pub pins: crate::taskbar::Pins,
    /// 多任务切换器的带区底图槽（壁纸之上、内容列之下的空容器，见 `build` 与 `switcher::open`）。
    pub band_slot: NodeId,
    /// 页容器节点（刀 D 修订裁决八：ROLE_LIST 单挂当前页——rehang 同批
    /// take/set，32 帽腾 3 槽给导航键）。
    page_nodes: [NodeId; PAGES],
    /// a11y 当前挂载页（`u8::MAX` 哨兵 = 未挂——build 尾经 rehang(0) 初挂）。
    a11y_page: u8,
    /// 波3-件⑤：系统页三件套（0=桌面 1=应用列表 2=设置）。
    pub tabs: SysTabs,
    /// 波3-件⑤：系统页框（pages 宿主 + 两 sys 页在树态 + 设置真值镜像）。
    pub sys: SysFrame,
    /// 状态栏高与导航带高（px，供卡片多任务切换器对齐内容带 `[status_h, vp_h - nav_h)`）。
    pub status_h: u32,
    pub nav_h: u32,
    /// sys 页 a11y 挂载位（`u8::MAX` = 桌面态——sys 页 a11y 全摘）。
    a11y_sys: u8,
}

/// 波3-件⑤：BottomTabs 三页位句柄（pattern 冻结名消费——条实例整条
/// 重建换选，节点 id 随实例换，命中面读当帧值）。
pub struct SysTabs {
    /// 条宿主：导航带上方的零高锚点，子实例不挤占导航行。
    pub bar_host: NodeId,
    /// 当前条实例（摘除锚——换选时整树 remove）。
    pub bar_inst: NodeId,
    /// 三页位节点（命中面——frameloop Click 路由）。
    pub tab_nodes: [NodeId; 3],
    /// 当前系统页（0=桌面 1=应用列表 2=设置）。
    pub cur: u8,
}

/// 波3-件⑤：系统页框（宿主几何 + 在树 sys 页 + 设置/过滤真值镜像——
/// frameloop 事件回写单源）。
pub struct SysFrame {
    /// pages 宿主 Stack（桌面页 + sys 页 z 叠——sys 页不透明底盖桌面）。
    pub host: NodeId,
    /// 页几何（w/h——sys 页建树参数）。
    pub w: u32,
    pub h: u32,
    /// big 档（建树档位——sys 页重建时沿用）。
    pub big: bool,
    /// 应用列表页在树态（桌面态/设置页态 = None——离树即摘）。
    pub apps: Option<syspages::AppPage>,
    /// 设置页在树态。
    pub setpg: Option<syspages::SettingsPage>,
    /// 应用列表过滤位（AppPage 离树重建间保留——FILTER_WORDS 域）。
    pub filter: u8,
    /// boot 模式真值镜像（设置页 Toggle 初值 + 事件回写）。
    pub boot: BootMode,
    /// 设置项真值镜像（控件初值 + 事件回写）。
    pub settings: Settings,
}

/// 五键导航节点句柄（owner 2026-11-13——frameloop 消费面）。
#[derive(Clone, Copy)]
pub struct NavNodes {
    /// 返回键（v1 语义 = 翻页上一页，如实注：应用内返回随 wmd 系统键
    /// 语义刀 I2）。
    pub back: NodeId,
    /// 多任务键（v1 语义 = 重新拉起最近 spawn 的应用——真重拉非死键）。
    pub recents: NodeId,
    /// 桌面键（回首页 page 0；已在 = 无操作）。
    pub home: NodeId,
    /// 旋转键（v1 语义 = 打 `ROTATE` 串口标记——宿主 berry 窗口监听
    /// 并换几何重启；屏幕方向键）。
    pub rotate: NodeId,
    /// 关机键（二击 3s 窗确认 → 内核 power_off 0x88 PSCI SYSTEM_OFF）。
    pub power: NodeId,
    /// 键命中区边长（px，建树档位定格——frameloop `set_power_face`
    /// 换 id 时 set_props 须携同 w/h，防回落源内在尺寸）。
    pub key_px: u32,
    /// 返回、多任务、主页三枚键（符号节点、按压面节点、资源号、键面边长——按压反馈见
    /// `appshell::navkeys`）。
    pub press: [appshell::navkeys::NavKey; 3],
}

/// 建树单源槽计划（布局格主三态折算：注册表在册 App/幽灵 Ghost——
/// 布局在册但注册表缺席，label 显示 id、不可 spawn/空占位；label 借自
/// `&OwnedLayout`/`&[AppEntry]`——建树即消费，不越 `build` 生命周期）。
#[derive(Clone, Copy)]
struct SlotPlan<'a> {
    label: &'a [u8],
    icon: Option<u16>,
    app: Option<usize>,
}

/// dock 格画的面（纯函数，host 测试面）：内建分段面 `DOCK_FACE_IDS`——四格一律是「半透明圆角底板 + 原尺寸图标」烘在一起的那一枚（引擎 v1
/// 没有 alpha 混合，底板只能来自按 dock 屏幕位置与壁纸预合成的位图；`tools/genohstatus.py`
/// 产）。不取应用自己的注册表图标：那是 108×108 的裸图标、没有底板，拉到整段就是四个大方块
/// 顶到屏幕两边（`e98ca8a30` 带进来的回归，2026-11-29 修回）。第四段面里烘的是终端的图标
/// （本仓原创，见 `user/bins/appstub/ohassets/README.md`），不再是 MMS 的（探索车道 D01）。
fn dock_face(slot: usize) -> u16 {
    icons::DOCK_FACE_IDS[slot]
}

/// 条目图标三态：`NO_ICON` → None（不建节点）；域内 id → Some。
fn icon_of(e: &AppEntry) -> Option<u16> {
    if e.icon == NO_ICON {
        None
    } else {
        Some(e.icon)
    }
}

/// 是否 dock 常驻 app（PhoneSmartDock max=4）。
fn is_dock_app(id: &[u8]) -> bool {
    DOCK_IDS.iter().any(|d| *d == id)
}

fn is_test_app(id: &[u8]) -> bool {
    TEST_IDS.iter().any(|d| *d == id)
}

/// 设置页只改变用户开关，不覆盖系统减动效或设备投影。
pub fn apply_motion_setting(ui: &mut UiMain, enabled: bool) {
    ui.set_motion_policy(berry_ui::MotionPolicy { enabled, ..ui.motion_policy() });
}

/// 桌面建树（main 单次调用；几何全 `ui.viewport()` 动态——裁决 D）。
/// Err = 容量/文本域违例（NodeFull/NodeBad/TextTooLong 族）——调用方
/// `fail` 收口（eprintln + park；监督重启归 svcmgr 域，本进程不自救）。
/// `clock`（波一刀 B）= main 经 `berry_clock_read(CLOCK_REALTIME)` 单次
/// 取值换算的 "HH:MM"（appshell::scene::hhmm_utc 单源）——`None` = 注入
/// 缺席（冒烟拓扑/-kernel 相）回退 12:00 静态占位（scene::STATUS_CLOCK）。
pub fn build(
    ui: &mut UiMain,
    layout: &OwnedLayout,
    reg: &[AppEntry],
    clock_text: &[u8],
    lang: berry_locale::Lang,
    boot: BootMode,
    settings: Settings,
) -> Result<Desktop, UiError> {
    let d = build_tree(ui, layout, reg, clock_text, lang, boot, settings)?;
    apply_motion_setting(ui, d.sys.settings.anim);
    ui.set_motion_feedback(true);
    Ok(d)
}

/// 用已加载的布局和当前状态重挂，不再访问 fs、修改偏好或重置呈现反馈。
pub(crate) fn rebuild(
    ui: &mut UiMain, layout: &OwnedLayout, old: &Desktop, clock: &[u8], lang: berry_locale::Lang,
) -> Result<Desktop, UiError> {
    let mut next = build_tree(ui, layout, icons::registry(), clock, lang, old.sys.boot, old.sys.settings)?;
    next.sys.filter = old.sys.filter;
    next.pager.snap_to(ui, old.pager.page());
    if old.tabs.cur == 0 {
        rehang_view_inner(ui, &mut next)?;
    } else {
        switch_sys_page(ui, &mut next, old.tabs.cur)?;
    }
    ui.set_drag_slop_px(berry_ui::drag_slop_px_for(next.sys.big));
    Ok(next)
}

#[inline(never)]
fn build_tree(
    ui: &mut UiMain, layout: &OwnedLayout, reg: &[AppEntry], clock_text: &[u8],
    lang: berry_locale::Lang, boot: BootMode, settings: Settings,
) -> Result<Desktop, UiError> {
    let (w, h) = ui.viewport();
    build_for_spec(ui, layout, reg, clock_text, lang, boot, settings, appshell::display::spec_for(w, h))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_for_spec(
    ui: &mut UiMain, layout: &OwnedLayout, reg: &[AppEntry], clock_text: &[u8],
    lang: berry_locale::Lang, boot: BootMode, settings: Settings, spec: gp::DisplaySpec,
) -> Result<Desktop, UiError> {
    // SDK 已在物理帧上求出一次选区。全树（包括 pager、系统键与动画）共用这个原点。
    let (vp_w, vp_h) = (spec.w, spec.h);
    debug_assert_eq!(ui.viewport(), (vp_w, vp_h));
    let big = berry_guiproto::big_tier(vp_w, vp_h);
    let geom = scene::desktop_geometry(spec).ok_or(UiError::NodeBad)?;

    let sizes = scene::status_sizes_at(spec);
    let status_h = sizes.h;
    let label_size = if big { FontSize::S32x48 } else { FontSize::S16x32 };
    let icon_px = geom.icon_px;
    let grid_gap = geom.grid_gap;
    let cell_gap = geom.cell_gap;
    // 无遮挡时仍是原树。选区比物理帧小时，页带的相邻页会落在另一侧分区；
    // 用同一个视口裁掉绘制和命中，子节点只继承一次物理原点偏移。
    let root = if ui.insets().is_zero() { ui.root() } else { ui.add_display_root()? };

    // OpenHarmony phone 默认壁纸：官方 JPEG 宿主预采样成 135×240
    // 静态源，SmoothArgb 双线性放大到 1080×1920；rodata 直供零堆。
    // 800×600 compact 调试档会拉伸该 9:16 源（非 OH phone 精确面）。
    // 横屏真机档（2026-12-04）：9:16 的源直接铺到 16:9 上会把画面压扁——壁纸缓存烘焙时按
    // 「盖住」取源的中段（wallcache 的 `cover_crop`），这里的节点照旧是整幅视口。
    ui.add(
        root,
        ViewSpec {
            kind: ViewKind::Icon,
            key: 0,
            props: Props::Icon(IconProps {
                id: icons::WALLPAPER,
                fg: ICON_FG,
                w: Some(vp_w),
                h: Some(vp_h),
            }),
        },
    )?;

    // 多任务切换器的带区底图槽（2026-12-04）：壁纸之上、内容列之下的常驻空容器。切换器开着时
    // 往里挂状态栏带与导航带的压暗虚化底图（`switcher::open`）——两条带的字与三枚导航键在
    // 内容列里、后插，画在它上面、照旧可点；它压不到图标与坞（那两样由切换器挂在根下的内容带
    // 叠层盖）。平时空着不画，命中面被后插的满屏 `content` 盖住。
    let band_slot = berry_ui::pattern::stack(ui, root)?;

    // 波一刀 B → 刀 2（OH 形）：状态栏 scrim 衬底——壁纸之上、内容列之下的
    // 整宽暗化带，色值 = 壁纸顶区动态采样预混（50% 黑，随壁纸跟随）。
    // 插入序 = z 序（paint 前序先发 = 先插者底）：壁纸 → 本 Rect → 内容列
    // ——**必须在 content 之前插入**（后插者盖上：尾插会把状态内容整条
    // 压在 scrim 之下，boot 实证 2026-11-13）。
    // 沉浸（owner 2026-11-16）：scrim 撤除——壁纸直通顶部。（ux-replay 侧
    // 的 scrim Rect 不回填——owner 沉浸裁决晚于重放基线，以 HEAD 为准。）

    // 内容列满屏：cross=Center 让固定宽 Grid/Dock 在页内水平居中。
    let content = ui.add(
        root,
        ViewSpec {
            kind: ViewKind::Col,
            key: 0,
            props: Props::Col(ColProps {
                gap: 0,
                w: Some(vp_w),
                h: Some(vp_h),
                cross: CrossAlign::Center,
            }),
        },
    )?;

    // 状态栏整条装配（appshell::scene——owner 2026-12-02 定的主流手机排布、12-03 收口：
    // 只显时刻在最左，时区不上屏；左 = 时钟 + 加载/呼吸两枚指示灯空槽，右 = WiFi、
    // 蜂窝信号、电池（电池贴右沿））。首摆时钟文本 = scene::clock_text（真值或 12:00
    // 占位回退）；返回时钟、两灯、两组与三枚图标的句柄。
    let status_nodes = scene::build_status_bar(
        ui,
        content,
        &scene::StatusBarArgs {
            vp_w,
            status_h,
            density: sizes.density,
            status_size: sizes.main,
            lamp_size: sizes.lamp,
            status_px: sizes.main_px,
            lamp_px: sizes.lamp_px,
            clock_text,
        },
    )?;
    // 模拟态如实标注（波一刀 B 第③条）：信号/WiFi/电池三面没有真值源，恒满格是
    // 模拟值。屏上的 SIM 小字 2026-12-02 随顶栏改主流排布撤出，这一行诊断接手。
    if scene::STATUS_ICONS_SIMULATED {
        elog!("launcher: statusbar icons simulated (signal/wifi/battery: no data source)");
    }

    // 首行留白：全分辨率统一取自应用壳桌面几何（竖屏 54vp−状态栏；横屏 24vp）。
    let grid_top = geom.grid_top;
    ui.add(
        content,
        ViewSpec {
            kind: ViewKind::Col,
            key: 0,
            props: Props::Col(ColProps {
                gap: 0,
                w: Some(1),
                h: Some(grid_top),
                cross: CrossAlign::Center,
            }),
        },
    )?;

    // —— 波3-件⑤：pages 宿主 Stack + 桌面页——内容列自「状态栏 + 桌面」
    //    改「状态栏 + pages 区 + BottomTabs 条 + 五键条」四段。桌面页 =
    //    原 SwipePager 四页 + filler + Dock **原样内嵌**（pager 状态机与
    //    建树面零改动，只换父位）；sys 页（应用列表/设置）按需建入本
    //    Stack 顶层——不透明底整面盖住桌面（v1 无 clip/隐藏原语，覆盖
    //    即隐藏——子树保活，pager 翻页态零损），离树 = remove 整页。
    let tabs_h = 0; // 沉浸裁定（owner）：BottomTabs 不占桌面页高度
    let nav_h = berry_appshell::display::bottom_bar_h(spec);
    let host_h = vp_h.saturating_sub(status_h + grid_top + tabs_h + nav_h);
    let pages_host = ui.add(
        content,
        ViewSpec {
            kind: ViewKind::Stack,
            key: 0,
            props: Props::Stack(StackProps { align: StackAlign::Start }),
        },
    )?;
    let desktop_page = ui.add(
        pages_host,
        ViewSpec {
            kind: ViewKind::Col,
            key: 0,
            props: Props::Col(ColProps {
                gap: 0,
                w: Some(vp_w),
                h: Some(host_h),
                cross: CrossAlign::Center,
            }),
        },
    )?;

    let mut pager = SwipePager::new(PAGES as u8);
    // 只声明偏好：松手时由当拍预算判断是否能承接速度；低档回落 QuadOut。
    pager.set_snap_mode(berry_ui::swipe::SnapMode::VelocitySpring);
    pager.attach(ui, desktop_page)?;

    // 网格形状与宽高全部分辨率统一取自 `scene::desktop_geometry`：竖屏最多 4 列 × 5 行，行数随页区的高
    // （显示比例调大后少一行）；横屏列数随逻辑宽、行数随页区的高。每页的格数决定一页装得下几个应用、四页
    // 装得下多少——槽计划的游标按它走，装不下的应用不进桌面（它们在「应用」页的清单里）。
    let (grid_cols, grid_rows) = (geom.grid_cols as usize, geom.grid_rows as usize);
    let cells = grid_cols * grid_rows;
    // 布局 → 槽计划；dock 常驻 app 不重复进网格（OH SmartDock 语义）——只在 big 档（dock 在屏）：紧凑档 dock 高为 0、不建 dock 面，dock app 照常进网格，否则 CONTACTS/PHOTOS/SETTINGS/TERMINAL 四个应用在横屏 800×600 下没有任何入口。剔除 dock 后非 dock app 按原相对序**紧致重排**——否则默认布局会在网格里留下 dock 取走的洞。
    let mut plan: [[SlotPlan<'_>; SLOTS_PER_PAGE]; PAGES] =
        [[SlotPlan { label: PLACEHOLDER, icon: None, app: None }; SLOTS_PER_PAGE]; PAGES];
    let mut cursor = 0usize;
    // 常态布局若含官方系统 app，则验收 APPDEMO/APPQUIET 不进官方桌面；
    // GUI8 canonical 双 app 布局仍全显示（冒烟/常态隔离点击面不变）。
    let official_present = layout
        .cells()
        .iter()
        .any(|c| !is_test_app(c.app_bytes()) && !is_dock_app(c.app_bytes()));
    for c in layout.cells() {
        if cursor >= PAGES * cells || is_dock_app(c.app_bytes()) || (official_present && is_test_app(c.app_bytes())) {
            continue;
        }
        let page = cursor / cells;
        let slot = cursor % cells;
        cursor += 1;
        plan[page][slot] = match reg.iter().position(|e| e.id_bytes() == c.app_bytes()) {
            Some(i) => SlotPlan {
                label: berry_locale::app_name(lang, reg[i].id_bytes()).unwrap_or_else(|| reg[i].label_bytes()),
                icon: icon_of(&reg[i]),
                app: Some(i),
            },
            None => SlotPlan { label: c.app_bytes(), icon: None, app: None },
        };
    }

    let (grid_w, grid_h) = (geom.grid_w, geom.grid_h);
    let cell_h = geom.item_h;
    let mut slots: [[Option<Slot>; SLOTS_PER_PAGE]; PAGES] = [[None; SLOTS_PER_PAGE]; PAGES];
    // 页容器收集（刀 D 修订裁决八：ROLE_LIST 单挂当前页——a11y 表尾由
    // rehang_a11y 统一挂/摘，建树期不挂）。
    let mut page_nodes: [Option<NodeId>; PAGES] = [None; PAGES];
    for p in 0..PAGES {
        let page = pager.page_node(p as u8).ok_or(UiError::NodeBad)?;
        page_nodes[p] = Some(page);
        let grid = ui.add(
            page,
            ViewSpec {
                kind: ViewKind::Grid,
                key: 0,
                props: Props::Grid(GridProps {
                    cols: grid_cols as u8,
                    rows: grid_rows as u8,
                    gap: grid_gap,
                    cross: CrossAlign::Stretch,
                    w: Some(grid_w),
                    h: Some(grid_h),
                }),
            },
        )?;
        // 刀 D 修订裁决八：页容器 ROLE_LIST 改 rehang_a11y 单挂当前页
        //（原 4 页全挂 = 32 帽满员，导航三键无槽——非当前页本就非可见页）。
        for s in 0..cells {
            let pn = plan[p][s];
            // OH app item 内边距 3vp×3：240 = 9 + icon162 + gap12 +
            // label48 + 9。Pad 直接作 Grid 子。命中面整格 = Pad（cell）、其下
            // 的 item Col、icon、label 四面皆归本格（Slot::owns）——图标左右
            // 的空带与图标和标签之间的缝落在 item Col 上，同样是这一格。
            let item_pad = geom.item_pad;
            let cell = ui.add(
                grid,
                ViewSpec {
                    kind: ViewKind::Pad,
                    key: 0,
                    props: Props::Pad(PadProps { all: item_pad }),
                },
            )?;
            // 刀 B：按压视觉面——cell 下内衬 Rect（press_map 承载；
            // Press 换底 PRESSED_BG 即时反馈，Release 还原）。初始 bg =
            // 壁纸网格区近似色（青黑系——v1 Rect 无 alpha，近色伪装透明；
            // 样式系统落地后迁出）。
            // 刀 B 结构修正（BadParent 修复 2026-11-15）：Rect 是叶子不
            // 容子——原 item Col 挂 press_face 下必炸（boot 实证 BadParent
            // park）。改 cell(Pad) 双子叠加：Pad 对所有子同位 (inset,inset)
            // 全幅分配 = 叠加语义。Rect 先插 = 底层；Col 后插 = 盖上。
            // 沉浸裁定（owner 2026-11-17）：桌面格底块撤——图标直接浮在
            // 壁纸上（与导航键透明化同理，Rect 不透明覆写盖壁纸）。
            let item = ui.add(
                cell,
                ViewSpec {
                    kind: ViewKind::Col,
                    key: 0,
                    props: Props::Col(ColProps {
                        gap: cell_gap,
                        w: None,
                        h: Some(cell_h.saturating_sub(item_pad * 2)),
                        cross: CrossAlign::Center,
                    }),
                },
            )?;
            let icon_node = match pn.icon {
                Some(id) => Some(
                    ui.add(
                        item,
                        ViewSpec {
                            kind: ViewKind::Icon,
                            key: 0,
                            props: Props::Icon(IconProps {
                                id,
                                fg: ICON_FG,
                                w: Some(icon_px),
                                h: Some(icon_px),
                            }),
                        },
                    )?,
                ),
                None => None,
            };
            let label_node = ui.add(item, text_spec_px(pn.label, LABEL_FG, label_size, geom.label_px)?)?;
            slots[p][s] = Some(Slot {
                cell,
                item,
                press_face: None, // 沉浸：底块撤，无按压面
                label_node,
                icon: icon_node,
                app: pn.app,
                label_buf: TextBuf::new(pn.label)?,
                blank: false,
            });
        }
    }
    // 横屏每页只有 12 个网格格：槽表余下的位置填空槽（指向那一页的页容器、无主、不可点）——
    // 槽表的形状不变，命中映射、读屏重挂与按压表都跳过它。
    for p in 0..PAGES {
        let blank_cell = page_nodes[p].expect("页容器收集不变量破缺");
        for s in cells..SLOTS_PER_PAGE {
            slots[p][s] = Some(Slot {
                cell: blank_cell,
                item: blank_cell,
                press_face: None,
                label_node: blank_cell,
                icon: None,
                app: None,
                label_buf: TextBuf::new(b"").expect("empty label"),
                blank: true,
            });
        }
    }
    let slots = slots.map(|page| page.map(|s| s.expect("slot 填满不变量破缺")));
    let page_nodes: [NodeId; PAGES] =
        page_nodes.map(|n| n.expect("页容器收集不变量破缺"));

    // OH SmartDock：全分辨率常驻（owner 裁定横屏与各档 dock 不撤），四段按 `scene::desktop_geometry`
    // 随密度等比缩放。
    let dock_w = geom.dock_w;
    let dock_h = geom.dock_h;
    let dock_inset = geom.dock_inset;
    let filler = geom.filler;
    ui.add(
        desktop_page,
        ViewSpec {
            kind: ViewKind::Col,
            key: 0,
            props: Props::Col(ColProps {
                gap: 0,
                w: Some(1),
                h: Some(filler),
                cross: CrossAlign::Center,
            }),
        },
    )?;
    let dock_row = ui.add(
        desktop_page,
        ViewSpec {
            kind: ViewKind::Row,
            key: 0,
            props: Props::Row(RowProps {
                gap: 0,
                w: Some(dock_w),
                h: Some(dock_h),
                cross: CrossAlign::Center,
            }),
        },
    )?;
    let mut dock = [slots[0][0]; DOCK_SLOTS];
    for (i, id) in DOCK_IDS.iter().enumerate() {
        let entry_idx = reg.iter().position(|e| e.id_bytes() == *id);
        let (seg_w, seg_h) = (geom.dock_seg_w[i], dock_h);
        let seg = ui.add(
            dock_row,
            ViewSpec {
                kind: ViewKind::Stack,
                key: 0,
                props: Props::Stack(StackProps { align: StackAlign::Start }),
            },
        )?;
        let _face = ui.add(
            seg,
            ViewSpec {
                kind: ViewKind::Icon,
                key: 0,
                props: Props::Icon(IconProps {
                    // DOCK_FACE_IDS 分段面（条底 + 图形烘在一起，几何不变）——见 [`dock_face`]。
                    // 不取注册表里的裸图标。
                    id: dock_face(i),
                    fg: ICON_FG,
                    w: Some(seg_w),
                    h: Some(seg_h),
                }),
            },
        )?;
        let inset = ui.add(
            seg,
            ViewSpec {
                kind: ViewKind::Pad,
                key: 0,
                props: Props::Pad(PadProps { all: dock_inset }),
            },
        )?;
        let hit = ui.add(
            inset,
            ViewSpec {
                kind: ViewKind::Col,
                key: 0,
                props: Props::Col(ColProps {
                    gap: 0,
                    w: Some(seg_w.saturating_sub(2 * dock_inset)),
                    h: Some(seg_h.saturating_sub(2 * dock_inset)),
                    cross: CrossAlign::Start,
                }),
            },
        )?;
        let label = entry_idx.map(|idx| reg[idx].label_bytes()).unwrap_or(b"");
        ui.set_a11y(hit, ROLE_BUTTON, label)?;
        dock[i] = Slot {
            cell: hit,
            item: hit,
            press_face: None,
            label_node: hit,
            icon: None,
            app: entry_idx,
            label_buf: TextBuf::new(label)?,
            blank: false,
        };
    }

    // 桌面页已经吃满到导航带上沿。标签栏向上叠在系统页底部，不再把导航键推出分区。
    // 宿主是零高定位锚；实例自己有定高，换选时仍由原事务一次替换。
    let bar_host = ui.add(
        content,
        ViewSpec {
            kind: ViewKind::Col,
            key: 0,
            props: Props::Col(ColProps { gap: 0, w: Some(vp_w), h: Some(0), cross: CrossAlign::Stretch }),
        },
    )?;
    ui.set_offset(bar_host, 0, -(syspages::tab_bar_h(vp_w) as i32))?;
    // 沉浸裁定（owner 2026-11-16）：桌面页不建 BottomTabs 实例——
    // 切 sys 页时 rebuild_tab_bar 在 bar_host 上按需建。
    let (bar_inst, tab_nodes) = (bar_host, [bar_host; 3]);
    // 桌面态没有BottomTabs实例；bar_host只是宿主容器，不登记tab语义。

    // —— 五键导航条（owner 2026-11-13：返回/多任务/桌面/旋转/关机）：
    //    content 列尾行。键 = Icon 节点整体（符号蒙版，前景色着墨——
    //    `icons::SYMBOL_MASKS` 按键面尺寸出蒙版）即命中区。
    // 键面、键间与带高都从显示模型取（真机档两个朝向同尺寸的键：96 像素键面、176 像素键间；
    // 横屏带高 120）。键在带里垂直居中——带高减键面除二就是上下留白。
    // 窄桌面或半屏先压间隔，最后才缩键面，三键始终完整落在同一选区。
    let nav_key = spec.nav_key_px().min(vp_w / 3);
    let nav_gap = spec.nav_gap_px().min((vp_w - nav_key * 3) / 2);
    let nav_bar_w = nav_key * 3 + nav_gap * 2;
    let mut pins = crate::taskbar::Pins::default();
    let (nav_bar, nav_parent) = if spec.shell == 4 {
        // WM 通过既有 SYSTEM 底窗保留相同高度，键与固定入口都在本绘制作用域内。
        let host = ui.add(
            content,
            ViewSpec {
                kind: ViewKind::Stack,
                key: 0,
                props: Props::Stack(StackProps { align: StackAlign::Start }),
            },
        )?;
        ui.add(
            host,
            ViewSpec {
                kind: ViewKind::Rect,
                key: 0,
                props: Props::Rect(RectProps {
                    bg: crate::taskbar::BACKGROUND,
                    w: Some(vp_w),
                    h: Some(nav_h),
                    radius: spec.density.vp(10).min(u16::MAX as u32) as u16,
                }),
            },
        )?;
        let row = ui.add(
            host,
            ViewSpec {
                kind: ViewKind::Row,
                key: 0,
                props: Props::Row(RowProps {
                    gap: nav_gap,
                    w: Some(nav_bar_w),
                    h: Some(nav_h),
                    cross: CrossAlign::Center,
                }),
            },
        )?;
        let margin = (vp_w - nav_bar_w) / 2;
        ui.set_offset(row, margin as i32, 0)?;
        pins = crate::taskbar::Pins::build(ui, host, spec, margin, reg, lang)?;
        (host, row)
    } else {
        let row = ui.add(
            content,
            ViewSpec {
                kind: ViewKind::Row,
                key: 0,
                props: Props::Row(RowProps {
                    gap: nav_gap,
                    w: Some(nav_bar_w),
                    h: Some(nav_h),
                    cross: CrossAlign::Center,
                }),
            },
        )?;
        (row, row)
    };
    // P0-① 裁决（2026-11-17）：nav 键撤按压 Rect 底块——Icon 即全键
    //（蒙版没有底色块——白符号直浮壁纸，蒙版为 0 的像素不写即穿透）。
    // Pad 承载位形保留（后续按压反馈迭代 = glyph 亮度变化的挂载位）；
    // 返回 icon 触发节点。历史：刀 B 曾以 Pad 叠双子 {Rect 底, Icon 符}
    //（Rect 换底即时反馈）——BadParent 修复 2026-11-15 实证 Rect 须挂
    // 容器为父，故 Pad 承载。
    // 按压反馈（2026-12-05）：每枚键是叠层格里的两枚同位同大的 Icon——下面是按压面（平时是空符号、
    // 什么都不画；按下换成四分之一墨的圆、符号翻深色，抬起撤回），上面是符号。格是 Stack、两枚节点
    // 尺寸不变：见 `appshell::navkeys` 的头注（上机实抓的两条规矩）。返回这枚键。
    let mut nav_key_of = |id: u16, label: &[u8]| appshell::navkeys::build(ui, nav_parent, id, nav_key, label);
    let back_key = nav_key_of(icons::NAV_BACK, b"back")?;
    let home_key = nav_key_of(icons::NAV_HOME, b"home")?;
    let recents_key = nav_key_of(icons::NAV_RECENTS, b"recents")?;
    let (back, home, recents) = (back_key.glyph, home_key.glyph, recents_key.glyph);
    // 三键裁定（owner 2026-11-16）：旋转/关机撤出屏条；别名保 NavNodes。
    let (rotate, power) = (back, back);
    drop(nav_key_of);
    // 初始页按压映射与 a11y 由建树尾 rehang_view 一次提交。

    let mut d = Desktop {
        pane_host: root,
        pager,
        slots,
        dock,
        clock: status_nodes.clock,
        busy: status_nodes.busy,
        breath: status_nodes.breath,
        status: status_nodes,
        nav: NavNodes {
            back,
            recents,
            home,
            rotate,
            power,
            key_px: nav_key,
            press: [back_key, recents_key, home_key],
        },
        nav_bar,
        pins,
        band_slot,
        page_nodes,
        a11y_page: u8::MAX,
        tabs: SysTabs { bar_host, bar_inst, tab_nodes, cur: 0 },
        sys: SysFrame {
            host: pages_host,
            w: vp_w,
            h: host_h,
            big,
            apps: None,
            setpg: None,
            filter: syspages::FILTER_ALL,
            boot,
            settings,
        },
        status_h,
        nav_h,
        a11y_sys: u8::MAX,
    };
    rehang_view(ui, &mut d)?;
    ui.layout();
    Ok(d)
}

/// 切换语言时原地刷新桌面网格各应用格的标签与读屏名。
pub fn relabel_apps(ui: &mut UiMain, d: &mut Desktop, reg: &[AppEntry], lang: berry_locale::Lang) {
    d.pins.relabel(ui, reg, lang);
    for page in &mut d.slots {
        for slot in page {
            if let Some(i) = slot.app {
                if let Some(e) = reg.get(i) {
                    let name = berry_locale::app_name(lang, e.id_bytes()).unwrap_or_else(|| e.label_bytes());
                    if ui.set_text(slot.label_node, name).is_ok() {
                        if let Ok(tb) = TextBuf::new(name) {
                            slot.label_buf = tb;
                        }
                    }
                }
            }
        }
    }
    let cur_page = d.a11y_page;
    if cur_page < PAGES as u8 {
        d.a11y_page = u8::MAX;
        let _ = rehang_a11y(ui, d, cur_page);
    }
}

/// 波3-件⑤：系统页切换（整树装配面）。
pub fn switch_sys_page(ui: &mut UiMain, d: &mut Desktop, target: u8) -> Result<u8, UiError> {
    if target > 2 || target == d.tabs.cur {
        return Ok(d.tabs.cur);
    }
    let old_cur = d.tabs.cur;
    // 框架构造过程中就会登记 a11y；要在第一笔候选登记之前截取事务原像。
    let old_interaction = ui.interaction_state();
    let old_apps = d.sys.apps.take();
    let old_setpg = d.sys.setpg.take();
    let candidate = match target {
        1 => syspages::build_apps(
            ui,
            d.sys.host,
            d.sys.w,
            d.sys.h,
            d.sys.big,
            d.sys.filter,
        )
        .map(|page| {
            d.sys.apps = Some(page);
            ()
        }),
        2 => syspages::build_settings(
            ui,
            d.sys.host,
            d.sys.w,
            d.sys.h,
            d.sys.big,
            d.sys.boot,
            &d.sys.settings,
        )
        .map(|page| {
            d.sys.setpg = Some(page);
            ()
        }),
        _ => Ok(()),
    };
    if let Err(err) = candidate {
        if let Some(page) = d.sys.apps.take() {
            let _ = ui.remove(page.node);
        }
        if let Some(page) = d.sys.setpg.take() {
            let _ = ui.remove(page.node);
        }
        d.sys.apps = old_apps;
        d.sys.setpg = old_setpg;
        d.tabs.cur = old_cur;
        ui.restore_interaction_state(old_interaction);
        return Err(err);
    }
    let old_bar = d.tabs.bar_inst;
    let old_nodes = d.tabs.tab_nodes;
    let old_a11y = d.a11y_sys;
    let old_a11y_page = d.a11y_page;
    d.tabs.cur = target;
    if let Err(err) = rebuild_tab_bar(ui, d, target).and_then(|_| rehang_view_inner(ui, d)) {
        let failed_bar = d.tabs.bar_inst;
        if failed_bar != old_bar && failed_bar != d.tabs.bar_host {
            let _ = ui.remove(failed_bar);
        }
        d.tabs.bar_inst = old_bar;
        d.tabs.tab_nodes = old_nodes;
        d.a11y_sys = old_a11y;
        d.a11y_page = old_a11y_page;
        if let Some(page) = d.sys.apps.take() {
            let _ = ui.remove(page.node);
        }
        if let Some(page) = d.sys.setpg.take() {
            let _ = ui.remove(page.node);
        }
        d.sys.apps = old_apps;
        d.sys.setpg = old_setpg;
        d.tabs.cur = old_cur;
        if let Some(page) = d.sys.apps.as_ref() {
            if ui.kind_of(page.node).is_err() {
                d.sys.apps = None;
                if d.a11y_sys == 1 { d.a11y_sys = u8::MAX; }
            }
        }
        if let Some(page) = d.sys.setpg.as_ref() {
            if ui.kind_of(page.node).is_err() {
                d.sys.setpg = None;
                if d.a11y_sys == 2 { d.a11y_sys = u8::MAX; }
            }
        }
        if d.tabs.bar_inst != d.tabs.bar_host && ui.kind_of(d.tabs.bar_inst).is_err() {
            d.tabs.bar_inst = d.tabs.bar_host;
            d.tabs.tab_nodes = [d.tabs.bar_host; 3];
        }
        // 重跑 rehang_view 会把旧条目迁到候选树留下的空槽，并丢掉正在按压的状态。
        ui.restore_interaction_state(old_interaction);
        return Err(err);
    }
    if let Some(page) = old_apps {
        let _ = ui.remove(page.node);
    }
    if let Some(page) = old_setpg {
        let _ = ui.remove(page.node);
    }
    let old_bar_to_remove = old_bar;
    if old_bar_to_remove != d.tabs.bar_host && old_bar_to_remove != d.tabs.bar_inst {
        let _ = ui.remove(old_bar_to_remove);
    }
    Ok(target)
}

/// BottomTabs 实例整条重建（换选面——旧实例摘除 + 新实例入宿主顶层 +
/// a11y 三页位重挂）。
fn rebuild_tab_bar(ui: &mut UiMain, d: &mut Desktop, selected: u8) -> Result<(), UiError> {
    // 先完整建立候选实例；旧实例在候选成功前保持可见且可回滚。
    if selected == 0 {
        d.tabs.bar_inst = d.tabs.bar_host;
        d.tabs.tab_nodes = [d.tabs.bar_host; 3];
        return Ok(());
    }
    let (inst, nodes) = syspages::build_tab_bar(ui, d.tabs.bar_host, selected)?;
    let labels: [&[u8]; 3] = [b"home tab", b"apps tab", b"settings tab"];
    for (i, &tn) in nodes.iter().enumerate() {
        if let Err(err) = ui.set_a11y(tn, ROLE_BUTTON, labels[i]) {
            let _ = ui.remove(inst);
            return Err(err);
        }
    }
    // 旧实例由 switch_sys_page 在整套 rehang 成功后统一删除；这里保留以支持失败回滚。
    d.tabs.bar_inst = inst;
    d.tabs.tab_nodes = nodes;
    Ok(())
}

/// 可见面重挂单源（a11y + press_map 整表）——sys 页切换/桌面翻页/建树尾
/// 三拍共用。幂等（同态零动作）。
///
/// - **a11y（帽 32 的预算重立法）**：底座常驻 = 状态栏 4 + dock 4 +
///   五键 5 + tab 三页位 3 = 16；页集随可见真相挂/摘——桌面页 = 页容器
///   + **有主格**（占位格 label 空、无 spawn 面——不占 a11y 槽；满页
///   超预算时确定性截断，帽内诚实收口，记 W3A-IMPL-SC）；应用列表页 =
///   List 容器 + 有主行；设置页 = 控件五件。
/// - **press_map（帽 28）**：桌面页 = 当前页 20 格 (cell→label)（波 2
///   批 A 落地形原样——翻页重登记即本面）；应用列表页 = 有主行
///   (pad/text→label) 双触发面 + 过滤词自映；设置页 = 控件→行标签
///   （控件不在 visual 白名单——反馈落标签 Text 换底）。整表替换语义。
pub fn rehang_view(ui: &mut UiMain, d: &mut Desktop) -> Result<(), UiError> {
    if d.tabs.cur == 0 && d.a11y_sys == 0 && d.a11y_page == d.pager.page() {
        return Ok(());
    }
    let old_a11y = d.a11y_sys;
    let old_page = d.a11y_page;
    let old_interaction = ui.interaction_state();
    if let Err(err) = rehang_view_inner(ui, d) {
        d.a11y_sys = old_a11y;
        d.a11y_page = old_page;
        ui.restore_interaction_state(old_interaction);
        return Err(err);
    }
    Ok(())
}

fn rehang_view_inner(ui: &mut UiMain, d: &mut Desktop) -> Result<(), UiError> {
    // Apps 页过滤会原地改 rows.app/text；即使系统页marker未变，也必须
    // 重建当前列表的a11y+press联合表，保证读屏标签与视觉/命中面同源。
    let sys_refresh = d.a11y_sys != d.tabs.cur || d.tabs.cur == 1;
    // —— a11y：sys 页集换挂 ——
    if sys_refresh {
        let dummy = d.page_nodes[0];
        let mut remove = [dummy; syspages::APP_ROWS_MAX + 1];
        let mut rn = 0usize;
        match d.a11y_sys {
            1 => {
                if let Some(p) = d.sys.apps.as_ref() {
                    remove[rn] = p.list;
                    rn += 1;
                    for r in p.rows.iter().take(p.rows_n) {
                        remove[rn] = r.text;
                        rn += 1;
                    }
                }
            }
            2 => {
                if let Some(p) = d.sys.setpg.as_ref() {
                    for node in [p.boot_toggle, p.theme_light, p.theme_dark, p.anim_seg, p.vol_slider] {
                        remove[rn] = node;
                        rn += 1;
                    }
                }
            }
            _ => {}
        }
        let mut add = [(dummy, 0u8, b"" as &[u8]); syspages::APP_ROWS_MAX + 2];
        let mut an = 0usize;
        match d.tabs.cur {
            1 => {
                if let Some(p) = d.sys.apps.as_ref() {
                    add[an] = (p.list, ROLE_LIST, b"apps");
                    an += 1;
                    // 注记（"有 N 个应用被藏"）的读屏标签随筛选同步。
                    add[an] = (p.note, berry_ui::ROLE_TEXT, &p.note_text[..p.note_len as usize]);
                    an += 1;
                    for r in p.rows.iter().take(p.rows_n) {
                        if let Some(idx) = r.app {
                            let label = icons::registry().get(idx).map(|e| e.label_bytes()).unwrap_or(b"");
                            add[an] = (r.text, berry_ui::ROLE_LIST_ITEM, label);
                            an += 1;
                        }
                    }
                }
            }
            2 => {
                if let Some(p) = d.sys.setpg.as_ref() {
                    add[an] = (p.boot_toggle, berry_ui::ROLE_TOGGLE, b"verbose boot"); an += 1;
                    add[an] = (p.theme_light, ROLE_BUTTON, b"theme light"); an += 1;
                    add[an] = (p.theme_dark, ROLE_BUTTON, b"theme dark"); an += 1;
                    add[an] = (p.anim_seg, ROLE_BUTTON, b"animation"); an += 1;
                    add[an] = (p.vol_slider, ROLE_BUTTON, b"volume"); an += 1;
                }
            }
            _ => {}
        }
        // 当前系统页的 press 候选与 sys a11y 同批提交，避免侧表分裂。
        let mut press = [(dummy, dummy); berry_ui::PRESS_MAP_MAX];
        let pn = match d.tabs.cur {
            1 => {
                let mut n = 0usize;
                if let Some(p) = d.sys.apps.as_ref() {
                    n = syspages::row_press_entries(p, &mut press);
                    for &wn in p.words.iter() {
                        if n >= press.len() { break; }
                        press[n] = (wn, wn);
                        n += 1;
                    }
                }
                n
            }
            2 => {
                let mut n = 0usize;
                if let Some(p) = d.sys.setpg.as_ref() {
                    for pair in [(p.boot_toggle, p.boot_label), (p.theme_light, p.theme_label),
                                  (p.theme_dark, p.theme_label), (p.anim_seg, p.anim_label),
                                  (p.vol_slider, p.vol_label)] {
                        if n >= press.len() { break; }
                        press[n] = pair;
                        n += 1;
                    }
                }
                n
            }
            _ => 0,
        };
        ui.replace_interaction_tables(&remove[..rn], &add[..an], &press[..pn])?;
        d.a11y_sys = d.tabs.cur;
    }
    // —— a11y：桌面页集（sys!=0 时整集摘除——不可见即不挂）——
    let page = d.pager.page();
    if d.tabs.cur == 0 {
        rehang_a11y(ui, d, page)?;
    } else if (d.a11y_page as usize) < PAGES {
        ui.take_a11y(d.page_nodes[d.a11y_page as usize]);
        for s in &d.slots[d.a11y_page as usize] {
            ui.take_a11y(s.cell);
        }
        d.a11y_page = u8::MAX;
    }
    // 桌面页的a11y重挂已含press事务；系统页需把当前可见press与a11y一起提交。
    if !sys_refresh && d.tabs.cur != 0 {
        rehang_press(ui, d)?;
    }
    Ok(())
}

/// press_map 整表重挂（当前可见页的按压反馈面——帽 28 内）。
fn rehang_press(ui: &mut UiMain, d: &mut Desktop) -> Result<(), UiError> {
    // 占位对（NodeId 无公开构造——页容器 0 号作哑元，全部槽位在写入
    // 前不读）。
    let dummy = d.page_nodes[0];
    let mut entries = [(dummy, dummy); berry_ui::PRESS_MAP_MAX];
    let n = match d.tabs.cur {
        1 => {
            let mut n = 0usize;
            if let Some(p) = d.sys.apps.as_ref() {
                n = syspages::row_press_entries(p, &mut entries);
                for &wn in p.words.iter() {
                    if n >= entries.len() {
                        break;
                    }
                    entries[n] = (wn, wn);
                    n += 1;
                }
            }
            n
        }
        2 => {
            let mut n = 0usize;
            if let Some(p) = d.sys.setpg.as_ref() {
                let pairs = [
                    (p.boot_toggle, p.boot_label),
                    (p.theme_light, p.theme_label),
                    (p.theme_dark, p.theme_label),
                    (p.anim_seg, p.anim_label),
                    (p.vol_slider, p.vol_label),
                ];
                for (trig, vis) in pairs {
                    if n >= entries.len() {
                        break;
                    }
                    entries[n] = (trig, vis);
                    n += 1;
                }
            }
            n
        }
        _ => {
            // 桌面页：当前页 20 格 (cell→label)——波 2 批 A 建树尾登记形
            // 原样（trigger = 格容器 Pad；Icon/Text 直击不换底 = 原面）。
            let page = d.pager.page() as usize;
            let mut n = 0usize;
            for s in d.slots[page].iter() {
                if s.blank {
                    continue; // 横屏每页 12 格之外的空槽
                }
                if n >= entries.len() {
                    break;
                }
                entries[n] = (s.cell, s.label_node);
                n += 1;
            }
            n
        }
    };
    ui.replace_press_map(&entries[..n])?;
    Ok(())
}

/// a11y 翻页重挂（裁决八：当前页 12 格 ROLE_BUTTON take/set 重挂）。
/// W2 帧循环在 `pager.on_msg` 返 true 且页值变化时调用；幂等（同页直返）。
/// 刀 D 修订：页容器 ROLE_LIST 同批 take/set（4 页全挂 → 当前页单挂——
/// 32 帽腾 3 槽给三键导航，常态恰满：4 状态 + 1 页容器 + 20 格 +
/// 4 dock + 3 键）。
/// a11y 桌面页集重挂（裁决八形——`rehang_view` 的桌面页半程）。
/// W2 帧循环在 `pager.on_msg` 返 true 且页值变化时经 `rehang_view` 调
/// 用；幂等（同页直返）。
/// 刀 D 修订 + **波3-件⑤ 预算重立法**：页容器 ROLE_LIST + **有主格**
/// ROLE_BUTTON（占位格无 spawn 面、label 空——不占槽）；有主格超
/// [`A11Y_CELL_CAP`] 时确定性截断（底座 16 + 容器 1 + 帽 32 的差值
/// ——满注册表下帽内诚实收口，截断面记 W3A-IMPL-SC）。
pub fn rehang_a11y(ui: &mut UiMain, d: &mut Desktop, page: u8) -> Result<(), UiError> {
    if page as usize >= PAGES || page == d.a11y_page {
        return Ok(());
    }
    let dummy = d.page_nodes[0];
    let mut remove = [dummy; SLOTS_PER_PAGE + 1];
    let mut rn = 0usize;
    if (d.a11y_page as usize) < PAGES {
        remove[rn] = d.page_nodes[d.a11y_page as usize];
        rn += 1;
        for s in &d.slots[d.a11y_page as usize] {
            if !s.blank && s.app.is_some() && rn < remove.len() {
                remove[rn] = s.cell;
                rn += 1;
            }
        }
    }
    let mut add = [(dummy, 0u8, b"" as &[u8]); A11Y_CELL_CAP + 1];
    let mut an = 0usize;
    add[an] = (d.page_nodes[page as usize], ROLE_LIST, PAGE_LABELS[page as usize]);
    an += 1;
    for s in &d.slots[page as usize] {
        if s.app.is_none() || an >= add.len() {
            continue;
        }
        add[an] = (s.cell, ROLE_BUTTON, s.label_buf.as_bytes());
        an += 1;
    }
    // 刀 B 补面：press_map 候选与 a11y 候选同一事务提交，失败时两表都保持旧态。
    let mut pm = [(dummy, dummy); SLOTS_PER_PAGE];
    let mut count = 0;
    for s in &d.slots[page as usize] {
        if let Some(pf) = s.press_face {
            pm[count] = (s.cell, pf);
            count += 1;
        }
    }
    ui.replace_interaction_tables(&remove[..rn], &add[..an], &pm[..count])?;
    d.a11y_page = page;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_uses_selected_pane_for_pages_dock_and_navigation() {
        use berry_ui::sdk::{DisplayArea, DisplayFeature, PanePreference, RectI};
        let mut ui = UiMain::new(2184, 1920);
        let hinge = DisplayFeature::Hinge(RectI::new(1080, 0, 24, 1920));
        ui.set_display_area(DisplayArea::new(&[hinge], PanePreference::At { x: 1200, y: 100 }).unwrap());
        let layout = crate::layout_io::default_layout(&[]);
        let d = build(&mut ui, &layout, &[], b"12:00", berry_locale::Lang::En,
                      BootMode::Splash, Settings::default()).unwrap();
        ui.layout();
        let pane = RectI::new(1104, 0, 1080, 1920);
        assert_eq!(ui.display_rect(), pane);
        assert_eq!(d.sys.w, 1080);
        assert_eq!(ui.bounds(d.page_nodes[0]).unwrap().x, pane.x);
        for id in [d.clock, d.page_nodes[0], d.dock[3].cell, d.nav.home] {
            let r = ui.bounds(id).unwrap();
            assert_eq!(r.intersect(&pane), r);
        }
        let home = ui.bounds(d.nav.home).unwrap();
        let (x, y) = ((home.x + home.w / 2) as u32, (home.y + home.h / 2) as u32);
        assert_eq!(ui.node_at(x, y), Some(d.nav.home));
        assert_eq!(ui.node_at(1103, y), None);
        assert_eq!(ui.node_at(x - 1104, y), None);
    }

    #[test]
    fn desktop_geometry_consumes_half_open_hinge_insets() {
        let ins = berry_ui::Insets {
            hinge: Some(gp::Hinge { x: 530, y: 0, w: 20, h: 0, angle_deg: 90 }),
            ..berry_ui::Insets::ZERO
        };
        let mut ui = UiMain::new(1080, 1920);
        ui.set_insets(ins);
        assert_eq!(ui.viewport(), (530, 1920));
        let layout = crate::layout_io::default_layout(&[]);
        let d = build(&mut ui, &layout, &[], b"12:00", berry_locale::Lang::En,
            BootMode::Splash, Settings::default()).unwrap();
        for node in [d.slots[0][3].cell, d.dock[3].cell, d.nav.back, d.nav.recents, d.nav.home] {
            let r = ui.bounds(node).unwrap();
            assert!(!r.is_empty() && r.x >= 0 && r.right() <= 530, "{r:?}");
            assert_eq!(ui.node_at(535, (r.y + r.h / 2) as u32), None);
        }

        let closed = berry_ui::Insets {
            hinge: Some(gp::Hinge { x: 530, y: 0, w: 20, h: 0, angle_deg: 0 }),
            ..berry_ui::Insets::ZERO
        };
        ui.set_insets(closed);
        assert!(ui.display_rect().is_empty());
        assert!(matches!(build(&mut ui, &layout, &[], b"12:00", berry_locale::Lang::En,
            BootMode::Splash, Settings::default()), Err(UiError::NodeBad)));
    }

    #[test]
    fn desktop_quiet_edge_keeps_its_deadline_across_unrelated_samples() {
        use berry_ui::{Axis, Msg};
        let mut ui = UiMain::new(1080, 1920);
        let layout = crate::layout_io::default_layout(&[]);
        let mut d = build(&mut ui, &layout, &[], b"12:00", berry_locale::Lang::En,
                          BootMode::Splash, Settings { anim: true, ..Settings::default() }).unwrap();
        ui.layout();
        ui.set_vsync(0, 0);
        let node = d.page_nodes[0];
        let y = ui.bounds(node).unwrap().y.max(0) as u32 + 1;
        assert!(d.pager.on_msg(&mut ui, &Msg::DragStart { node, axis: Axis::X, x: 500, y }));
        assert!(d.pager.on_msg(&mut ui, &Msg::DragMove { node, x: 499, y, resampled: false }));
        assert!(d.pager.on_msg(&mut ui, &Msg::DragEnd { node, vx: 0, vy: 0 }));
        d.pager.tick(&mut ui, 0);
        let due = d.pager.next_wakeup().unwrap();
        assert!(due > 230_000_000 && due < 240_000_000);
        ui.drain_damage();
        d.pager.tick(&mut ui, due - 1);
        assert!(ui.damage().is_empty());
        assert_eq!(d.pager.next_wakeup(), Some(due));
        d.pager.tick(&mut ui, due);
        assert_eq!(ui.bounds(node).unwrap().x, 0);
        assert!(!ui.damage().is_empty());
        ui.drain_damage();
        d.pager.tick(&mut ui, 240_000_000);
        assert!(ui.damage().is_empty());
        assert_eq!(d.pager.next_wakeup(), None);
    }

    #[test]
    fn desktop_swipe_uses_release_time_budget_on_the_same_layout() {
        use berry_ui::{Axis, Msg};
        use berry_gfx::tier::{EffectsTier, MotionCeiling};
        let mut ui = UiMain::new(1080, 1920);
        let layout = crate::layout_io::default_layout(&[]);
        let mut d = build(&mut ui, &layout, &[], b"12:00", berry_locale::Lang::En,
                          BootMode::Splash, Settings { anim: true, ..Settings::default() }).unwrap();
        ui.layout();
        let node = d.page_nodes[0];
        let y = ui.bounds(node).unwrap().y.max(0) as u32 + 1;
        for (tier, cap) in [(EffectsTier::E3SpringFluid, 380_000_000), (EffectsTier::E2SimpleFadeSlide, 150_000_000)] {
            d.pager.snap_to(&mut ui, 0);
            assert!(d.pager.on_msg(&mut ui, &Msg::DragStart { node, axis: Axis::X, x: 500, y }));
            assert!(d.pager.on_msg(&mut ui, &Msg::DragMove { node, x: 300, y, resampled: false }));
            ui.set_system_motion_ceiling(Some(MotionCeiling { tier, fps_cap: 30, blur: false }));
            assert!(d.pager.on_msg(&mut ui, &Msg::DragEnd { node, vx: -900, vy: 0 }));
            d.pager.tick(&mut ui, 0);
            if tier == EffectsTier::E3SpringFluid {
                d.pager.tick(&mut ui, 260_000_000);
                assert!(d.pager.next_wakeup().is_some());
            }
            d.pager.tick(&mut ui, cap);
            assert_eq!(d.pager.next_wakeup(), None);
            assert_eq!(ui.bounds(d.page_nodes[1]).unwrap().x, 0);
        }
    }

    #[test]
    fn desktop_animation_switch_keeps_user_accessibility_and_ends_active_snap() {
        use berry_ui::{Axis, Msg, MotionPolicy};
        let mut ui = UiMain::new(1080, 1920);
        let layout = crate::layout_io::default_layout(&[]);
        let settings = Settings { anim: false, ..Settings::default() };
        let mut d = build(&mut ui, &layout, &[], b"12:00", berry_locale::Lang::En,
                          BootMode::Splash, settings).unwrap();
        assert!(!ui.motion_budget().enabled);
        apply_motion_setting(&mut ui, true);
        ui.layout();
        let node = d.page_nodes[0];
        let y = ui.bounds(node).unwrap().y.max(0) as u32 + 1;
        assert!(d.pager.on_msg(&mut ui, &Msg::DragStart { node, axis: Axis::X, x: 500, y }));
        assert!(d.pager.on_msg(&mut ui, &Msg::DragMove { node, x: 300, y, resampled: false }));
        assert!(d.pager.on_msg(&mut ui, &Msg::DragEnd { node, vx: -900, vy: 0 }));
        assert!(d.pager.tick(&mut ui, 1));
        assert!(d.pager.next_wakeup().is_some());
        apply_motion_setting(&mut ui, false);
        assert!(d.pager.tick(&mut ui, 2));
        assert_eq!(d.pager.next_wakeup(), None);
        assert_eq!(d.pager.page(), 1);
        assert_eq!(ui.bounds(d.page_nodes[1]).unwrap().x, 0);
        ui.set_motion_policy(MotionPolicy { reduce_motion: true, ..ui.motion_policy() });
        apply_motion_setting(&mut ui, true);
        assert!(!ui.motion_budget().enabled);
    }

    #[test]
    fn sys_page_node_full_preserves_page_and_tabs_until_retry() {
        use berry_ui::pattern::stack;

        let mut ui = UiMain::new(1080, 1920);
        let layout = crate::layout_io::default_layout(&[]);
        let mut d = build(&mut ui, &layout, &[], b"12:00", berry_locale::Lang::En,
                          BootMode::Splash, Settings::default()).unwrap();
        assert_eq!(switch_sys_page(&mut ui, &mut d, 1), Ok(1));
        for target in [2, 1] {
            let state = |d: &Desktop| (
                d.tabs.cur, d.tabs.bar_inst, d.tabs.tab_nodes, d.a11y_sys, d.a11y_page,
                d.sys.apps.as_ref().map(|p| p.node), d.sys.setpg.as_ref().map(|p| p.node),
            );
            let old = state(&d);
            let page = old.5.or(old.6).unwrap();
            let labels: Vec<_> = ui.a11y_iter().copied().collect();
            let root = ui.root();
            let filler = stack(&mut ui, root).unwrap();
            let mut pads = Vec::new();
            // 从零空槽逐个放宽，覆盖页骨架、Apps/Settings 内容和 BottomTabs 的每个分配点。
            for free in 0.. {
                while let Ok(id) = stack(&mut ui, filler) {
                    pads.push(id);
                }
                let full = pads.len();
                for _ in 0..free {
                    ui.remove(pads.pop().expect("应有足够空间重试")).unwrap();
                }
                match switch_sys_page(&mut ui, &mut d, target) {
                    Ok(cur) => {
                        assert_eq!(cur, target);
                        assert!(free > 0);
                        break;
                    }
                    Err(e) => assert_eq!(e, UiError::NodeFull),
                }
                assert_eq!(state(&d), old, "target={target}, free={free}");
                assert!(ui.kind_of(page).is_ok() && ui.kind_of(d.tabs.bar_inst).is_ok());
                assert!(d.tabs.tab_nodes.iter().all(|&id| ui.kind_of(id).is_ok()));
                assert!(ui.a11y_iter().copied().eq(labels.iter().copied()));
                while let Ok(id) = stack(&mut ui, filler) {
                    pads.push(id);
                }
                assert_eq!(pads.len(), full, "候选树泄漏: target={target}, free={free}");
            }
            assert_eq!(ui.kind_of(page), Err(UiError::NodeBad));
            assert_eq!(ui.kind_of(old.1), Err(UiError::NodeBad));
            ui.remove(filler).unwrap();
        }
    }

    /// Apps 页"不可达应用"注记端到端：12 个 'A' 开头的合成应用、800×512 放不下——ALL 桶与 A-F 桶
    /// 都藏 `12 − rows_n` 个（注记 `+N more - narrow with filters`），G-M 桶 0 匹配 → 注记回原文。
    #[test]
    fn apps_note_reports_hidden_apps_end_to_end() {
        const N: usize = 12;
        let mut v: Vec<crate::icons::AppEntry> = Vec::new();
        for i in 0..N {
            let id = format!("App{i:02}"); // 首字母桶按 id 首字节：大写 A 落 A-F 桶
            let label = format!("App{i:02}");
            let mut e = crate::icons::AppEntry {
                id: [0; berry_layout::ID_MAX],
                id_len: 0,
                label: [0; 64],
                label_len: 0,
                icon: crate::icons::NO_ICON,
            };
            e.id[..id.len()].copy_from_slice(id.as_bytes());
            e.id_len = id.len() as u8;
            e.label[..label.len()].copy_from_slice(label.as_bytes());
            e.label_len = label.len() as u8;
            v.push(e);
        }
        crate::icons::install_registry_for_tests(Box::leak(v.into_boxed_slice()));
        let mut ui = UiMain::new(800, 512);
        let layout = crate::layout_io::default_layout(&[]);
        let mut d = build(&mut ui, &layout, &[], b"12:00", berry_locale::Lang::En,
                          BootMode::Splash, Settings::default()).unwrap();
        assert_eq!(switch_sys_page(&mut ui, &mut d, 1), Ok(1));
        // a11y 标签由 rehang_view 从文本属性同步（与 apps_filter_refreshes_a11y_and_press_rows 同序）。
        rehang_view(&mut ui, &mut d).unwrap();
        let note_label = |ui: &UiMain, page: &syspages::AppPage| -> String {
            ui.a11y_iter().find(|e| e.node == page.note).map(|e| e.label.as_bytes().to_vec()).unwrap_or_default()
                .into_iter().map(|b| b as char).collect()
        };
        // 800×512 紧凑档：按 item_geometry(48+8) 与固定头部算出的行数（算术复刻 ≈5），12 个应用必有藏。
        let rows_n = d.sys.apps.as_ref().unwrap().rows_n;
        assert!((1..12).contains(&rows_n), "800×512 放不下 12 行（rows_n={rows_n}）");
        // a11y 侧表帽（A11Y_MAX=40，桌面树实需 34）：Apps 页加注记后仍要留余量给 8 行满配。
        let used = ui.a11y_iter().count();
        assert!(berry_ui::A11Y_MAX - used >= 4, "a11y 表余量不足：used={used}/{}", berry_ui::A11Y_MAX);
        let hidden = 12 - rows_n;
        let full = format!("+{hidden} more - narrow with filters");
        assert_eq!(note_label(&ui, d.sys.apps.as_ref().unwrap()), full);
        for (f, expect) in [(1u8, full.as_str()), (2u8, "fixed filters"), (0u8, full.as_str())] {
            let page = d.sys.apps.as_mut().unwrap();
            syspages::set_filter(&mut ui, page, f, d.sys.big).unwrap();
            d.sys.filter = f;
            rehang_view(&mut ui, &mut d).unwrap();
            let page = d.sys.apps.as_ref().unwrap();
            assert_eq!(note_label(&ui, page), expect, "filter={f}");
        }
        // 满配：1080×1920 大档放满 8 行 + 4 筛选词 + 列表 + 注记，a11y 表仍须留余量。
        let mut ui = UiMain::new(1080, 1920);
        let mut d = build(&mut ui, &layout, &[], b"12:00", berry_locale::Lang::En,
                          BootMode::Splash, Settings::default()).unwrap();
        assert_eq!(switch_sys_page(&mut ui, &mut d, 1), Ok(1));
        rehang_view(&mut ui, &mut d).unwrap();
        let page = d.sys.apps.as_ref().unwrap();
        assert!(page.rows_n >= 6, "1080×1920 接近满配（rows_n={}）", page.rows_n);
        let hidden = 12 - page.rows_n;
        assert_eq!(note_label(&ui, page), format!("+{hidden} more - narrow with filters"));
        let used = ui.a11y_iter().count();
        assert!(used <= berry_ui::A11Y_MAX, "a11y 表满配也须装得下：used={used}");
        eprintln!("a11y used at full Apps page = {used}/{}", berry_ui::A11Y_MAX);
    }
    #[test]
    fn apps_filter_refreshes_a11y_and_press_rows() {
        let mut ui = UiMain::new(1080, 1920);
        let layout = crate::layout_io::default_layout(&[]);
        let mut d = build(&mut ui, &layout, &[], b"12:00", berry_locale::Lang::En,
                          BootMode::Splash, Settings::default()).unwrap();
        assert_eq!(switch_sys_page(&mut ui, &mut d, 1), Ok(1));
        {
            let page = d.sys.apps.as_mut().unwrap();
            syspages::set_filter(&mut ui, page, 1, d.sys.big).unwrap();
        }
        d.sys.filter = 1;
        rehang_view(&mut ui, &mut d).unwrap();
        let page = d.sys.apps.as_ref().unwrap();
        for row in page.rows.iter().take(page.rows_n) {
            let matches: Vec<_> = ui.a11y_iter().filter(|e| e.node == row.text).collect();
            assert_eq!(matches.len(), usize::from(row.app.is_some()));
            if let Some(idx) = row.app {
                assert_eq!(matches[0].label.as_bytes(), icons::registry().get(idx).unwrap().label_bytes());
            }
        }
        let mut entries = [(d.page_nodes[0], d.page_nodes[0]); berry_ui::PRESS_MAP_MAX];
        let n = ui.press_map_entries(&mut entries);
        for row in page.rows.iter().take(page.rows_n).filter(|r| r.app.is_some()) {
            assert!(entries[..n].iter().any(|&(trigger, _)| trigger == row.text));
        }
    }

    /// 底板、撑满整段；第四段面里烘的是终端的图标，不是 MMS 的（探索车道 D01）。
    #[test]
    fn dock_face_is_always_the_baked_segment_face() {
        // 四格都是分段面 id（dock 位不取位图库，直接取 DOCK_FACE_IDS）；与注册表里有没有图标无关。
        for (i, id) in DOCK_IDS.iter().enumerate() {
            assert_eq!(dock_face(i), icons::DOCK_FACE_IDS[i], "dock 第 {i} 格（{id:?}）不是分段面");
            assert_ne!(dock_face(i), icons::NAV_RECENTS, "dock 第 {i} 格落到占位面");
        }
        // 四段面两两不同——第四格不可能是设置的面（终端格曾与设置同形）。
        for a in 0..DOCK_SLOTS {
            for b in (a + 1)..DOCK_SLOTS {
                assert_ne!(dock_face(a), dock_face(b), "dock 第 {a} 格与第 {b} 格同面");
            }
        }
        // 四段面都带着底板：源尺寸是整段 167×156，不是裸图标的 108×108。
        for dim in icons::DOCK_DIMS.iter() {
            assert_eq!(*dim, (167, 156));
        }
    }

    /// 屏条三键请求的两个尺寸（大档与紧凑档）都有符号蒙版——建树换了键面尺寸要
    /// 同步生成器（`tools/genohstatus.py` 的 NAV_SIZES）。
    #[test]
    fn nav_keys_request_sizes_with_symbol_masks() {
        for id in [icons::NAV_BACK, icons::NAV_HOME, icons::NAV_RECENTS] {
            for px in [icons::NAV_KEY_BIG_PX, icons::NAV_KEY_SMALL_PX] {
                assert!(icons::symbol_mask(id, px, px).is_some(), "{id} 没有 {px}×{px} 的蒙版");
            }
        }
    }
}
