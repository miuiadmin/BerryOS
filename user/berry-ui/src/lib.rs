//! berry-ui：声明式 UI 引擎内核——保留树 arena + 布局 + 脏区合并 +
//! 遮挡剔除渲染 + 输入手势 referee + 动画表 + 三态停帧帧循环 + 双轨遥测
//! （GUI-3，`docs/GUI-3实施设计草案-v1.0.md` §6 冻结契约；ADR #52 自研
//! berry-ui 声明式框架 / ADR #53 三态停帧 RUN-SETTLE-IDLE）。
//!
//! # 拓扑（§2）
//!
//! 引擎**只产出** damage 与 DisplayList、**只消费** typed 事件——双依赖：
//! `berry-gfx`（渲染消费面：CommandEncoder/GlyphPos/Color/FontSize——
//! DisplayList 的 `'a` 钉在**调用方 scratch 与 `'static` 图集**上，不钉
//! 引擎，树与列表解耦无自引用，gfx 坑 1/2 对策）+ `berry-guiproto`
//! （常量/类型单源非收发：Rect(u32)/DAMAGE_MAX/RESAMPLE_*/Intent 六档
//! （GUI-8 §4 段①起票面 scene 位携 intent 值；SCENE_* 退役 deprecated）；
//! wire 编解码/channel/VMO 全在 embedder——引擎不假设直摸 vblank/hdi
//! 域，对齐条 19）。**embedder = GUI-5 留位**（guest 侧 gui-wm/gfxdemo
//! 接驳挂账不在本刀；host 侧 embedder = tests/ 离屏 [u8] 纹理对拍）。
//!
//! # 组件件（Phase 2——Button/Toggle/Slider/Progress 首批 + Check/Radio/Step/Seg/Stack/Spacer/Divider 第二批 + Badge/Sbar/Tip/Collapse/Chip/Fab/Card 第三批）
//!
//! 从数据壳接通四面：渲染（paint 固定色板 + 已有原语组合）、布局（固
//! 定内在——「组件 v1 几何常量」块单源）、交互（pump 期
//! `widget_react`：Button 派 on_tap / Toggle·Check 翻转 + on_change /
//! Slider 拖跟 + on_change / Radio 置位 + on_change / Step·Seg 击点
//! 分段 + on_change——产物经 `Ui::take_events` 值面携出；ADR #52
//! Msg-only 零闭包不动、desc.rs 冻结不加 Msg 变体）、命令面（add/
//! set_props 开口 + 值域先验）。固定值起步（主题/样式系统落地后迁
//! 出）。布局三件无交互：Stack = 子聚合 max 叠层容器（`_` 臂全幅叠
//! 放）、Spacer = 弹性占位（Row/Col 里按 flex 权重吃主轴余量，Stack
//! 里吃满 avail）、Divider = 厚度线随父宽。第三
//! 批七件：显示三件无交互（Badge 角标 / Sbar 滚动条 / Tip 工具提
//! 示）、组合四件（Collapse 折叠组容器——Click 翻转 expanded 派
//! on_toggle、Chip 胶囊标签——Click 翻转 selected 派 on_tap、Fab 圆
//! 钮——Click 派 on_tap、Card 卡片容器——双 fill_rect 阴影无交互）。
//!
//! # 组件密度（2026-12-02）
//!
//! 组件 kind 的 v1 几何常量是**密度 1 的像素**（vp 口径）；[`Ui::set_density`]
//! 按显示档位设倍率（大档 3 / 紧凑档 1，缺省 1 = 老行为零漂移）——固定几何叶
//! 的内在宽高、Tabs 页签条高 / Collapse header 高 / Divider 厚度、落笔里写死的
//! 像素（描边厚、滑块径、留白、行高、符号蒙版、阴影步长……）一律乘密度，标签字
//! 号随密度取档（S8x16 / S16x32 / S24x48）。应用排版要组件尺寸时经
//! [`Ui::geom`]（[`KindGeom`]）取乘过密度的值。调用方给的像素（Rect 的
//! w/h/radius、Text 字号、容器 gap、Icon/Image 尺寸、Divider inset、Card 圆角）
//! 不随密度——那是应用的 vp 换算（[`vp`]）的事。
//!
//! # 纪律铁律（§0）
//!
//! - 全库零 alloc、零 panic：定容数组满 → loud `Err` 绝不静默丢；敌意
//!   几何防御采样/checked/饱和。
//! - **坐标三套显式换算**（gfx 坑 10）：内部几何 i32（`damage::RectI`）/
//!   damage 与输入面 u32（guiproto `Rect` 同口径）/容量 usize——跨界
//!   一律显式转换 + checked，禁裸 `as`（u32→i32 负侧饱和、i64→u32
//!   clamp 收口）。
//! - 单线程语境立法：`Ui` 一律 `&mut self` 方法，无 Cell 无 Sync。
//! - request-driven 落法：引擎不持定时器——`next_wakeup() -> Option<u64>`
//!   交 embedder 睡/等事件；`None` = IDLE（撤软 vsync 定时器，R3 反面
//!   清单对策）。
#![cfg_attr(not(test), no_std)]
// 矢量文字引擎的实现（feature `vector`）要排面与字形缓存的堆：alloc 只为它开。
#[cfg(feature = "vector")]
extern crate alloc;

pub mod anim;
pub mod components;
pub mod damage;
pub mod dep;
pub mod desc;
mod display_area;
pub mod diagnostic;
/// 逐行装页：没有滚动容器的页面按量出来的行高分页。
pub mod flow;
pub mod frame;
pub mod hit;
mod interaction;
pub use interaction::InteractionState;
pub mod layout;
#[cfg(feature = "s7")]
pub mod mask;
pub mod metrics;
pub use motion::MotionBudget;
mod navigation;
pub mod paint;
#[cfg(feature = "vector")]
pub mod vector;
mod widget_masks;
// 波2 控件底座（六波方案步骤 3）：模式件 + 主题 token 两个新模块。
pub mod pattern;
pub mod shell;
pub mod sdk;
pub mod sem;
pub mod theme;
pub mod tokens;
pub mod resample;
pub mod symbols;
/// 系统符号覆盖面的库内钉板：要读节点的内部槽位，所以不放 `tests/`（见文件头注）。
#[cfg(test)]
#[path = "symbol_sweep.rs"]
mod symbol_sweep;
pub mod step;
pub mod scroll;
pub mod swipe;
pub mod telemetry;
pub mod text_edit;
pub mod time;
pub mod motion;
// arena 内嵌本文件（Node/槽表私有——§6）；NodeId 在 desc.rs 公开。

// 扁平面 re-export：门面签名里不限定模块路径的名字（§6 用法对齐）。
pub use desc::{AstError, Axis, Insets, Msg, MsgBuf, NodeId, Props, TextBuf, ViewKind, ViewSpec};
pub use metrics::{
    Coverage, EmptyIconSource, GlyphBox, GlyphGeom, GlyphKey, IconSource, MonospaceTextMetrics, Placed, ProportionalTextMetrics, Shaped,
    TextEngine, TextMetrics, TextProbe, TextScratch,
};
pub use paint::TextTally;
pub use symbols::{PackError, SymbolPack};

use berry_gfx::cmd::{Color, CommandEncoder, GlyphPos};
use berry_gfx::font::FontSize;
use berry_guiproto::{FRAME_DISCARDED, FRAME_PRESENTED, PHASE_MOVE};
use resample::Sample;

// ---------- 常量族（§6 冻结） ----------

/// 走查/位图/序缓冲容量单源（D10：layout::CAP 与 paint::ORDER_CAP =
/// `2 * MAX_NODES` 常量表达式；CAP 注释五处耦合同步）。
pub const MAX_NODES: usize = 512;
pub const TEXT_INLINE: usize = 64;
pub const MSG_MAX: usize = 8;
pub const ANIM_MAX: usize = 16;

/// 运行期动画策略：由 launcher/host 根据 RuntimePressure、Reduce Motion、刷新率和
/// tier receipt 注入；UI 核心只消费这份无分配、可复制的策略，不依赖内核 crate。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotionPolicy {
    /// 总开关：false = 动效整体关停（动画入表即置完成态）。"全禁动效"走这里，不走 `max_active=0`。
    pub enabled: bool,
    /// 整体压到直切（a11y）。
    pub reduce_motion: bool,
    /// 时长缩放（‰，1000 = 原速）。**0 是非法值**，`normalized` 钳到 1‰——不把 0 当"零时长直切"，
    /// 那是 `enabled=false` / `reduce_motion` 的职责；上限 2000‰。
    pub duration_permille: u16,
    /// 同时在飞动效上限（policy ∩ tier 帽）。**0 是非法值**，`normalized` 钳到 1——不把 0 当"全禁"。
    pub max_active: u8,
}
impl MotionPolicy {
    pub const fn adaptive() -> Self {
        Self { enabled: true, reduce_motion: false, duration_permille: 1000, max_active: MOTION_MAX as u8 }
    }

    pub const fn normalized(self) -> Self {
        let duration_permille = match self.duration_permille {
            0 => 1,
            1..=2000 => self.duration_permille,
            _ => 2000,
        };
        let max_active = match self.max_active {
            0 => 1,
            n if n as usize > MOTION_MAX => MOTION_MAX as u8,
            n => n,
        };
        Self { duration_permille, max_active, ..self }
    }
}
/// 时间线和弹簧各有 ANIM_MAX 个独立槽；同帧最坏情况会一起进入布局暂存表。
pub const MOTION_MAX: usize = ANIM_MAX * 2;
#[cfg(feature = "s7")]
pub const ANIM_STAGING_MAX: usize = MOTION_MAX;
pub const INPUT_BUF_MAX: usize = 8;
/// 同时维护重采样滑窗的指针数（超出抢槽 0）。
pub const INPUT_PTRS: usize = 2;
pub const DEP_EDGES_MAX: usize = 64;
/// 手指闲散（按下点到判定为拖拽的欧氏距离阈，px）：紧凑档 8 像素
/// （800×600 一类调试档，@1 密度）。引擎的 [`Ui::new`] 按视口档位取缺省
/// （[`big_tier_by_viewport`]），消费面可经 [`Ui::set_drag_slop_px`] 改。
pub const DRAG_SLOP_PX: i32 = 8;
/// 大档闲散：8vp × 3（1080×1920 档的密度）= 24 像素——手指稍滑仍算点击，
/// 不再「点了没反应」。
pub const DRAG_SLOP_BIG_PX: i32 = 24;

/// 按档位取闲散：大档 [`DRAG_SLOP_BIG_PX`]、紧凑档 [`DRAG_SLOP_PX`]。
pub const fn drag_slop_px_for(big: bool) -> i32 {
    if big { DRAG_SLOP_BIG_PX } else { DRAG_SLOP_PX }
}

/// 按有理数密度取手指闲散（8vp 乘密度：1× → 8、5/3× → 13、2× → 16、3× → 24、4× → 32）。
pub const fn drag_slop_px_for_density(d: Density) -> i32 {
    d.vp(DRAG_SLOP_PX as u32) as i32
}

/// 按档位取组件密度（[`Ui::set_density`] 的实参）：大档 `Density::THREE`
/// （1080×1920 = 360×640vp @3x）、紧凑档 `Density::ONE`。与 [`drag_slop_px_for`] 同一个
/// 档位判据——应用建树前一行设齐：
/// `ui.set_density(density_for(win.big_tier()))`。
pub const fn density_for(big: bool) -> Density {
    if big { Density::THREE } else { Density::ONE }
}

/// 视口是不是大档（判据取单源 [`berry_guiproto::big_tier`]——1080×1920 是、
/// 800×600 与 720×1600 不是）。只对「视口 = 显示尺寸」的消费者成立：应用的
/// 视口是内容带（竖屏只有 1668 行），拿它判会把大档手机误判成紧凑档——应用按
/// 显示尺寸判档（berry-appwin `big_tier`）后经 [`Ui::set_drag_slop_px`] 设进来。
pub const fn big_tier_by_viewport(w: u32, h: u32) -> bool {
    berry_guiproto::big_tier(w, h)
}

/// 档位判据与有理数密度单源的界面侧出口（LAYOUT-L5 §7）：界面代码调它，不另写字面量。
pub use berry_guiproto::big_tier;
/// 有理数显示密度（单源 [`berry_guiproto::Density`] 的界面侧类型别名）。
pub type Density = berry_guiproto::Density;
pub const OVERDRAW_BUDGET_X256: u32 = 640; // 2.5×256（GUI-10 反清单 7）
pub const IDLE_AFTER_MS: u64 = 2000; // OH 常量：静默强降 IDLE
pub type UiMain = Ui<MAX_NODES>;

/// 界面树的记号发号器：每个界面树一个号，写进它用的字形存储区的头部（见
/// `paint::GlyphStore`）。
static TEXT_STORE_SERIALS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);

fn next_text_store_serial() -> u64 {
    use core::sync::atomic::Ordering;
    TEXT_STORE_SERIALS.fetch_add(1, Ordering::Relaxed)
}

// ---------- density/vp 换算单点（03-1080P §3.2 层二） ----------
//
// vp 体系已立法（应用规范 :138 基准画布 360×640vp @3x = 1080×1920；一切
// 几何经 GETINFO 协商）——本函数是其换算单点：宿主侧（launcher/settings
// 族）一切 vp 口径布局常量经此落 px，禁散选手乘（「手乘清零」）。px→vp
// 用除法取整，仅供断点判断（消费面 = berry-launcher desktop.rs 断点 vp 化，
// density 由档表推 v0 过渡；info VMO density 域 = v1 与 02 号动态分辨率
// 合刀）。44px 触控下限保持 px 口径不随 density 缩（应用规范 :147 是 px
// 下限，「命中区不缩」语义）。整数 density 简化（OH 手机 1080/360 = 3
// 同值实证；Android `px = dp × dpi/160` 同构）。

/// vp→px：有理数密度换算并四舍五入（饱和 u32；整数密度下与手乘逐值相同）。
pub fn vp(v: u32, density: Density) -> u32 {
    density.vp(v)
}

#[cfg(test)]
mod vp_tests {
    // vp() 单点换算钉板（03-1080P §3.2 层二 + 显示适配底座第 2 步有理数密度）。
    use super::{vp, Density};

    #[test]
    fn vp_multiplies_rational_density() {
        assert_eq!(vp(39, Density::THREE), 117); // OH phone 状态栏 39vp @3 = 117px
        assert_eq!(vp(360, Density::THREE), 1080); // 基准画布逻辑宽 → 物理宽
        assert_eq!(vp(44, Density::ONE), 44); // @1 档零缩放
        assert_eq!(vp(0, Density::THREE), 0);
        assert_eq!(vp(24, Density::FIVE_THIRDS), 40); // 800×600 @5/3 状态栏 24vp = 40px
        assert_eq!(vp(40, Density::FIVE_THIRDS), 67); // 导航带 40vp @5/3 = 67px
        assert_eq!(vp(39, Density::FOUR), 156); // 1440P @4
    }

    #[test]
    fn vp_saturates_instead_of_wrapping() {
        assert_eq!(vp(u32::MAX, Density::THREE), u32::MAX);
    }
}

// ---------- 组件四件 v1 几何常量（Phase 2 首批——Button/Toggle/Slider/Progress） ----------
//
// 布局 intrinsic（layout.rs）与渲染/命中映射（paint.rs / 本文件
// slider_permille_at）的单源；固定值起步（主题/样式系统落地后迁出——
// 文档化豁免同 PRESSED_BG 先例）。pub(crate)：非契约面，随视觉迭代
// 可调。
//
// **密度口径**（2026-12-02）：本块与下面几块的数值都是 **密度 1 的像素**，
// 即 vp（[`vp`] 换算单点）：引擎按 [`Ui::density`] 把它们乘上去——固定几何
// 叶的内在宽高、容器里带的常量（Tabs 页签条高、Collapse header 高）、落笔
// 里写死的像素（描边厚、滑块径、留白、行高……）一律 `常量 × 密度`，组件
// 标签字号随密度取档（[`label_font`]：1→S8x16、2→S16x32、3→S24x48）。
// 密度 1 = 老行为逐值零漂移；应用要组件尺寸时经 [`Ui::geom`] 取乘过密度的值，
// 别再手抄本块常量。调用方给的像素（Rect 的 radius、Divider 的 inset、Card
// 的 corner_radius）**不**随密度。

/// 旧整数密度上限常量（兼容既有测试参考；现行密度 [`Density`] 上限为 `Density::MAX` = 6/1）。
pub const DENSITY_MAX: u32 = 3;

/// 组件标签的连续像素字号（em 像素高）：基准 14dp 乘有理数密度并夹在 8..=256。
/// 整数密度 1/2/3 恰得 14/28/42，与三档老值完全一致；5/3 得 23、4 得 56。
pub(crate) const fn label_em_px(d: Density) -> u16 {
    let px = d.vp(14);
    if px < 8 {
        8
    } else if px > 256 {
        256
    } else {
        px as u16
    }
}

/// 若密度为非整数或超出 3×，返回连续像素字号（让矢量引擎直接按任意像素高排版）；
/// 整数 1×/2×/3× 返回 0（走既有四档路径，保老金样逐像素零漂移）。
pub(crate) const fn label_px_opt(d: Density) -> u16 {
    if d.den == 1 && (d.num == 1 || d.num == 2 || d.num == 3) {
        0
    } else {
        label_em_px(d)
    }
}

/// 组件标签字号档（无矢量引擎时的四档兜底，以及 1×/2×/3× 精确档）：
/// ≤1.5× → S8x16，≤2.5× → S16x32，其余 → S24x48。
pub(crate) const fn label_font(d: Density) -> FontSize {
    let lhs = (d.num as u32) * 2;
    let rhs = d.den as u32;
    if lhs <= rhs * 3 {
        FontSize::S8x16
    } else if lhs <= rhs * 5 {
        FontSize::S16x32
    } else {
        FontSize::S24x48
    }
}

/// 组件标签的字号档位 id（[`label_font`] 的度量面形态，0..=2）。
pub(crate) const fn label_tier(d: Density) -> u8 {
    match label_font(d) {
        FontSize::S8x16 => 0,
        FontSize::S16x32 => 1,
        _ => 2,
    }
}

/// 组件标签的行框高（像素）：整数 1/2/3 走 `FontSize::cell_h()`，其余按连续 em 推出。
pub(crate) const fn label_cell_h(d: Density) -> i32 {
    let em = label_px_opt(d);
    if em > 0 {
        crate::metrics::line_height_for_em(em) as i32
    } else {
        label_font(d).cell_h() as i32
    }
}

/// 组件标签在给定字号比例下的有效字号与行框（[`metrics::TextEm`]）——标签的量宽、行框与落笔同吃这一份。
///
/// 默认比例下就是改前的取值：em 是 [`label_px_opt`]（0 = 整数密度走档位旧路径），行框高是
/// [`label_cell_h`]。比例不是 1000 时标签当作一个（em、行框高、基线）三元组，三样同乘比例：
/// 整数密度取标签档位的字格高与基线，非整数密度取 em 推出的行框与基线。
pub(crate) const fn label_text_em(d: Density, font_scale: u16) -> metrics::TextEm {
    let em0 = label_px_opt(d);
    let font = label_font(d);
    let (em, line_h, baseline) = if em0 > 0 {
        (em0 as u32, metrics::line_height_for_em(em0), metrics::baseline_for_em(em0))
    } else {
        ((font.em26() / 64) as u32, font.cell_h() as u32, font.baseline_px())
    };
    if font_scale == tokens::FONT_SCALE_DEFAULT {
        metrics::TextEm { em: em0, line_h, baseline }
    } else {
        metrics::TextEm {
            em: metrics::scale_permille_px(em, font_scale) as u16,
            line_h: metrics::scale_permille_px(line_h, font_scale),
            baseline: metrics::scale_permille_px(baseline as u32, font_scale) as i32,
        }
    }
}

/// Text 节点乘上全局字号比例 `font_scale` 后的有效连续像素字号（0 = 仍走 `scale` 四档旧路径）。
pub(crate) const fn text_px_scaled(scale: FontSize, px_size: u16, font_scale: u16) -> u16 {
    if font_scale == tokens::FONT_SCALE_DEFAULT {
        return px_size;
    }
    let base = if px_size > 0 { px_size as u64 } else { (scale.em26() / 64) as u64 };
    let scaled = (base * (font_scale as u64) + 500) / 1000;
    if scaled < 8 {
        8
    } else if scaled > metrics::MAX_TEXT_PX as u64 {
        metrics::MAX_TEXT_PX
    } else {
        scaled as u16
    }
}

/// Button 水平留白（左右合计——标签两侧各 16vp：间距令牌 `spacing::XL` 的两倍）。
pub(crate) const BUTTON_PAD_X: u32 = 2 * crate::tokens::spacing::XL;
/// Button 最小宽（短标签的下限）。
pub(crate) const BUTTON_MIN_W: u32 = 64;
/// Button 恒高（触摸最小可点区 48px）。
pub(crate) const BUTTON_H: u32 = 48;
/// Toggle 固定内在宽（标准开关）。
pub(crate) const TOGGLE_W: u32 = 52;
/// Toggle 固定内在高。
pub(crate) const TOGGLE_H: u32 = 32;
/// Slider 固定内在宽（最小可拖区）。
pub(crate) const SLIDER_W: u32 = 200;
/// Slider 固定内在高。
pub(crate) const SLIDER_H: u32 = 44;
/// Slider 拖动圆直径（行程映射 inset = D/2——渲染与命中单源）。
pub(crate) const SLIDER_KNOB_D: u32 = 20;
/// Progress 固定内在宽（线性进度条）。
pub(crate) const PROGRESS_W: u32 = 200;
/// Progress 固定内在高。
pub(crate) const PROGRESS_H: u32 = 8;
/// Slider/Progress value 上域（desc.rs SliderProps/ProgressProps 契约
/// 「0..=1000 permille」的命令面执法值——AST/builder 面 BadValue 同律）。
pub(crate) const PERMILLE_MAX: u32 = 1000;

// ---------- 组件七件 v1 几何常量（Phase 2 第二批——Check/Radio/Step/Seg + Stack/Spacer/Divider） ----------
//
// 同首批块纪律：布局 intrinsic（layout.rs）与渲染分段（paint.rs）/命中
// 分段（本文件 widget_react）的单源；固定值起步（主题/样式系统落地后
// 迁出——文档化豁免同 PRESSED_BG 先例）。

/// Check 固定内在宽（标准复选方框）——等于控件符号蒙版的边长（环与勾的蒙版
/// 只有这一档，[`widget_masks::WIDGET_MASK_PX`] 是单源）。
pub(crate) const CHECK_W: u32 = widget_masks::WIDGET_MASK_PX;
/// Check 固定内在高。
pub(crate) const CHECK_H: u32 = widget_masks::WIDGET_MASK_PX;
/// Radio 固定内在宽（标准单选圆）——同上，取蒙版边长。
pub(crate) const RADIO_W: u32 = widget_masks::WIDGET_MASK_PX;
/// Radio 固定内在高。
pub(crate) const RADIO_H: u32 = widget_masks::WIDGET_MASK_PX;
/// Step 固定内在宽（左减号 + 值 + 右加号三段）。
pub(crate) const STEP_W: u32 = 120;
/// Step 固定内在高。
pub(crate) const STEP_H: u32 = 36;
/// Seg 单段宽（段数 = segment_count）。
pub(crate) const SEG_SEG_W: u32 = 80;
/// Seg 固定内在高。
pub(crate) const SEG_H: u32 = 36;
/// Tabs 页签条高（波2 批 A——paint TABS_BAR_H 同值 i32 面）。
pub(crate) const TABS_BAR_H: i32 = 48;
/// Tabs 最小内在宽（单页签下限）。
pub(crate) const TABS_MIN_W: u32 = 96;
/// Sbar 固定内在长（横轨长/竖轨长——第三批定稿 200：竖 4×200 / 横
/// 200×4，批 A 的 100 为半成品遗留值）。
pub(crate) const SBAR_LONG: u32 = 200;
/// Sbar 固定内在厚（轨厚）。
pub(crate) const SBAR_THICK: u32 = 4;
/// Badge 圆点直径（show_dot 档；= 数字档高 16——双档同直径单源）。
pub(crate) const BADGE_DOT_D: u32 = 16;
/// Badge 数字档水平留白（左右合计——数字两侧各 4；宽随位档 = 位档×8
/// + 此值）。
pub(crate) const BADGE_PAD_X: u32 = 2 * crate::tokens::spacing::SM;
/// Select 固定内在宽（下拉标准行——批 C）。
pub(crate) const SELECT_W: u32 = 200;
/// Input 固定内在宽（单行输入——批 D）。
pub(crate) const INPUT_W: u32 = 200;
/// Input 固定内在高（= 按钮行高 48）。
pub(crate) const INPUT_H: u32 = 48;
/// Edit 固定内在宽（多行编辑——三行档）。
pub(crate) const EDIT_W: u32 = 200;
/// Edit 固定内在高（三行 48×2 + 行距）。
pub(crate) const EDIT_H: u32 = 96;
/// Canvas 固定内在边长（自绘面占位——批 D 视觉底）。
pub(crate) const CANVAS_D: u32 = 200;
/// 输入内容侧表容量（批 D：Input/Edit 实际文本不走 props——引擎侧
/// 定容表 keyed by NodeId；满 = NodeFull loud 同族）。
pub const INPUT_TEXT_MAX: usize = 8;
/// Tip 高（= S8x16 cell_h——Tip 文本与 Button 标签同档）。
pub(crate) const TIP_H: u32 = 16;
/// Collapse header 高（内在高恒定基 + expanded 子摆放纵向偏移——布
/// 局/渲染单源）。
pub(crate) const COLLAPSE_HEADER_H: u32 = 32;
/// Chip 高（胶囊标签标准高）。
pub(crate) const CHIP_H: u32 = 32;
/// Chip 水平留白（左右合计——标签两侧各 8vp：间距令牌 `spacing::MD` 的两倍）。
pub(crate) const CHIP_PAD_X: u32 = 2 * crate::tokens::spacing::MD;
/// Fab 圆形直径（触摸最小可点区同 Button 48 上调至 Material 56）。
pub(crate) const FAB_D: u32 = 56;
/// Fab 圆里的图标边长（像素）：图标是系统符号包里的 24 像素档，在圆心居中。
pub(crate) const FAB_ICON_PX: u32 = 24;
/// Fab 扩展标签与圆的间隙。
pub(crate) const FAB_LABEL_GAP: u32 = crate::tokens::spacing::MD;
/// Gauge 固定内在边长（批 F：表盘方格——值条 + 值文本两带）。
pub(crate) const GAUGE_D: u32 = 64;
/// Qr 每模块像素边长（批 F：21 模块 → 84×84；内在 = module_count × 此值）。
pub(crate) const QR_MODULE_PX: u32 = 4;
/// DragReorder 固定内在宽（批 F：拖拽手柄列）。
pub(crate) const DRAG_W: u32 = 24;
/// DragReorder 固定内在高（= 行高 36 档）。
pub(crate) const DRAG_H: u32 = 36;

// ---------- 组件几何的公开面（给应用排版的单源——2026-12-02 密度刀） ----------

/// 组件 kind 的几何快照（**乘过密度**的像素）：应用排版要用组件尺寸时从这里取
/// （[`Ui::geom`]），别再手抄 lib.rs 的 v1 常量——信息页镜像的 `CHIP_H=32 /
/// INPUT_H=48 / BUTTON_H=48`、浏览器与设置各自的行高常量，都是密度 1 的口径，
/// 换到手机档就对不上。字段全是「密度 1 常量 × [`Ui::density`]」（饱和乘），
/// `label` 是随密度的标签字号（[`label_font`]——应用给 Text 节点选与组件标签同
/// 大小的字时用）。
///
/// 不在这里的：Rect 的 `radius`、Divider 的 `inset_*`、Card 的 `corner_radius`
/// ——它们是调用方给的像素，不随密度，应用自己按档位算（[`vp`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindGeom {
    /// Button 最小宽（短标签的下限）。
    pub button_min_w: u32,
    /// Button 恒高。
    pub button_h: u32,
    /// Button 水平留白（左右合计）。
    pub button_pad_x: u32,
    pub toggle_w: u32,
    pub toggle_h: u32,
    pub slider_w: u32,
    pub slider_h: u32,
    pub progress_w: u32,
    pub progress_h: u32,
    /// Check 的边长（= Radio 的边长）。
    pub check: u32,
    pub radio: u32,
    pub step_w: u32,
    pub step_h: u32,
    /// Seg 单段宽（总宽 = 段数 × 此值）。
    pub seg_w: u32,
    pub seg_h: u32,
    /// Tabs 页签条高（内容区在它下面）。
    pub tabs_bar_h: u32,
    /// Sbar 的轨长。
    pub sbar_long: u32,
    /// Sbar 的轨厚。
    pub sbar_thick: u32,
    /// Badge 圆点径（= 数字档的高）。
    pub badge_d: u32,
    pub select_w: u32,
    pub input_w: u32,
    pub input_h: u32,
    pub edit_w: u32,
    pub edit_h: u32,
    pub chip_h: u32,
    /// Chip 水平留白（左右合计）。
    pub chip_pad_x: u32,
    pub fab_d: u32,
    pub tip_h: u32,
    /// Collapse header 高（展开时子在它下面）。
    pub collapse_header_h: u32,
    /// 组件标签的字号（随密度的四档投影：S8x16 / S16x32 / S24x48）。
    pub label: FontSize,
    /// 组件标签的连续像素字号（em 像素高，14dp 乘有理数密度；1×/2×/3× = 14/28/42）。
    pub label_em_px: u16,
}

impl KindGeom {
    /// 密度 `d` 下的组件几何（常量函数——零运行期开销；有理数密度四舍五入）。
    pub const fn at(density: Density) -> KindGeom {
        let d = Density::new(density.num, density.den);
        KindGeom {
            button_min_w: d.vp(BUTTON_MIN_W),
            button_h: d.vp(BUTTON_H),
            button_pad_x: d.vp(BUTTON_PAD_X),
            toggle_w: d.vp(TOGGLE_W),
            toggle_h: d.vp(TOGGLE_H),
            slider_w: d.vp(SLIDER_W),
            slider_h: d.vp(SLIDER_H),
            progress_w: d.vp(PROGRESS_W),
            progress_h: d.vp(PROGRESS_H),
            check: d.vp(CHECK_W),
            radio: d.vp(RADIO_W),
            step_w: d.vp(STEP_W),
            step_h: d.vp(STEP_H),
            seg_w: d.vp(SEG_SEG_W),
            seg_h: d.vp(SEG_H),
            tabs_bar_h: d.vp(TABS_BAR_H as u32),
            sbar_long: d.vp(SBAR_LONG),
            sbar_thick: d.vp(SBAR_THICK),
            badge_d: d.vp(BADGE_DOT_D),
            select_w: d.vp(SELECT_W),
            input_w: d.vp(INPUT_W),
            input_h: d.vp(INPUT_H),
            edit_w: d.vp(EDIT_W),
            edit_h: d.vp(EDIT_H),
            chip_h: d.vp(CHIP_H),
            chip_pad_x: d.vp(CHIP_PAD_X),
            fab_d: d.vp(FAB_D),
            tip_h: d.vp(TIP_H),
            collapse_header_h: d.vp(COLLAPSE_HEADER_H),
            label: label_font(d),
            label_em_px: label_em_px(d),
        }
    }
}

/// arena 运行期树深帽（GUI-6 D29）：add() 执法（超深 → NodeBad loud）
/// ——递归面（measure/place/cull/emit）未迭代化，深链 × ~200B/帧穿
/// 32KB guest 栈；96×~200B + 数组面 < 32KB 安全。与 D11 builder 帽
/// DESC_DEPTH_MAX=64 分工（构建期 vs 运行期——64 < 96 自洽）。
pub const TREE_DEPTH_MAX: u32 = 96;

// ---------- a11y 侧表（GUI-6 D12 段B 最小落位） ----------

/// a11y 侧表容量（D12：a11y 条目数帽——超 → apply 面 TooSmall loud）。
pub const A11Y_MAX: usize = 40; // 北极星审计：桌面树 a11y 实需 34（4状态+4dock+5键+1页+20格），01bb3e37a 同款

/// a11y 角色常量域（wire u8；§6 冻结——枚举外的开放值域，host 可扩）。
pub const ROLE_NONE: u8 = 0;
pub const ROLE_BUTTON: u8 = 1;
pub const ROLE_TEXT: u8 = 2;
pub const ROLE_IMAGE: u8 = 3;
pub const ROLE_TOGGLE: u8 = 4;
pub const ROLE_LIST_ITEM: u8 = 5;

/// a11y 条目（D12：Node 冻结 19 字段无 a11y 位——侧表存 NodeId + 角色
/// + 内联标签）。`node` 的 gen 位与 arena 三重对拍（发射面防悬空残项）。
/// 完整生命周期（增删查 pub API）= 段D；段B 只落 apply/encode 数据面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct A11yEntry {
    pub node: NodeId,
    pub role: u8,
    pub label: TextBuf,
}

// ---------- 组件事件面（Phase 2 首批——Button/Toggle/Slider 派发） ----------

/// 组件事件缓冲容量（MsgBuf 同形定容 8；满 = loud 计数不静默丢——
/// [`Ui::lost_widget_events`]）。
pub const WIDGET_EVENT_MAX: usize = 8;

/// 组件事件（widget_react 派发产物——引擎产、app 消费，ADR #52 零闭
/// 包同律：不新增 Msg 变体（desc.rs 冻结），事件 ID 面（props 的
/// on_tap/on_change）经本值面携出）。
///
/// `value` 语义随 kind：Button = 恒 0；Toggle = 翻转后 checked（0/1）；
/// Slider = 新 permille 值（0..=1000）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WidgetEvent {
    pub node: NodeId,
    /// 事件 ID（props 携载：on_tap / on_change）。
    pub event: u32,
    pub value: u32,
}

/// 定容组件事件缓冲（MsgBuf 同形：`iter`/`len`/`is_empty` 公共面；
/// push 为 crate 内派发面，满 → `UiError::MsgFull` loud）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventBuf {
    slots: [Option<WidgetEvent>; WIDGET_EVENT_MAX],
    n: usize,
}

impl EventBuf {
    pub(crate) fn new() -> Self {
        EventBuf { slots: [None; WIDGET_EVENT_MAX], n: 0 }
    }

    pub(crate) fn push(&mut self, e: WidgetEvent) -> Result<(), UiError> {
        if self.n >= WIDGET_EVENT_MAX {
            return Err(UiError::MsgFull);
        }
        self.slots[self.n] = Some(e);
        self.n += 1;
        Ok(())
    }

    /// 顺序迭代（产出序即手势时序）。
    pub fn iter(&self) -> impl Iterator<Item = &WidgetEvent> {
        self.slots[..self.n].iter().filter_map(|s| s.as_ref())
    }

    /// 已收事件数。
    pub fn len(&self) -> usize {
        self.n
    }

    /// 空谓词。
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }
}

// ---------- press_map 侧表（GUI-6 D18——段D） ----------

/// press_map 容量（D18：声明式 pressed-state 映射帽；超 = NodeFull loud
/// ——D30 容量族单源立法：UiError 无侧表满变体，NodeFull 兼任「Ui 容量
/// 域满」，与 a11y 满 32 / arena 满同族。波2 批 A 扩 16→28：launcher
/// 建树尾全量登记（图标格 + Dock + 返回/导航键）。
pub const PRESS_MAP_MAX: usize = 28;

/// 命中透明侧表容量（运行期登记不参与自身命中的节点，子树照常下钻；
/// 满 → [`UiError::NodeFull`] loud，与 press_map / a11y 容量域同族）。
pub const HIT_TRANSPARENT_MAX: usize = 64;

/// 节点不透明度侧表容量（运行期为节点登记整层不透明度，[`Ui::set_opacity`]）；
/// 满 → [`UiError::NodeFull`] loud，与命中透明表同族。
pub const OPACITY_MAX: usize = 64;
/// G4 刀 2a'：投影侧表容量（稀疏——同 OPACITY_MAX 的设计：多数节点无投影）。
/// G4 刀 2a'：投影羽化半径上限（px）——再大软渲染的 `draw_shadow` 代价非线性涨；要更大的走图层模糊。
pub const SHADOW_BLUR_MAX: u8 = 24;

/// 主轴弹性权重侧表容量（运行期为 Col/Row 非 Spacer 子节点附弹性权重；
/// 满 → [`UiError::NodeFull`] loud）。
pub const FLEX_MAP_MAX: usize = 64;
/// 「铺到边」侧表的帽：根的子里登记了铺到边的那一类（页面骨架、整幅背景）。
pub const BLEED_MAX: usize = 16;

/// pressed 视觉底色（D18：RGB u32 打包 `r<<16|g<<8|b`）。设计意图 =
/// 「bg 亮度减半」——v1 无样式系统，硬编码常量单源（文档化豁免；样式
/// 系统落地后由此常量迁出）。
pub const PRESSED_BG: u32 = 0x40_40_40;

/// press_map 单条（D18）：`trigger` = Press/Release/Cancel 锚定节点，
/// `visual` = 视觉换底节点（Rect/Text——bg 承载面），`saved_bg` = Press
/// 时刻原底色（`None` = Text 原透明底——还原 = 移除 bg），`active` =
/// 已换底未还原（防二次 Press 覆写 saved_bg 断还原链）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PressEntry {
    trigger: NodeId,
    visual: NodeId,
    saved_bg: Option<u32>,
    active: bool,
}

/// Color → RGB u32 打包（`r<<16|g<<8|b`——D18 saved_bg 存储形）。
fn pack_color(c: Color) -> u32 {
    ((c.r as u32) << 16) | ((c.g as u32) << 8) | (c.b as u32)
}

/// RGB u32 打包 → Color（unpack 逆函数）。
fn unpack_color(v: u32) -> Color {
    Color { r: (v >> 16) as u8, g: (v >> 8) as u8, b: v as u8 }
}

/// 组件值域先验（Phase 2 两批）：Slider value ≤ 1000 且 min ≤ max、
/// Progress value ≤ 1000、Step step>0 且 min ≤ max 且 value ∈ [min,max]、
/// Seg segment_count>0 且 active < segment_count——desc.rs props 契约
/// （BadValue 域）的命令面执法（add/set_props 两口共用；AST/builder 面
/// 已同律拒）。UiError 族冻结——违者 NodeBad loud（Grid 零维先验同形
/// 兼任）。
fn widget_value_ok(p: &Props) -> bool {
    match p {
        Props::Slider(s) => s.value <= PERMILLE_MAX && s.min <= s.max,
        Props::Progress(v) => v.value <= PERMILLE_MAX,
        Props::Step(s) => {
            s.step > 0 && s.min <= s.max && s.value >= s.min && s.value <= s.max
        }
        Props::Seg(s) => s.segment_count > 0 && s.segment_count <= crate::desc::SEGMENT_COUNT_MAX && s.active < s.segment_count,
        // 波2 批 A：Tabs 零页/active 越页（AST BadValue 同律）、Sbar
        // thumb 两端 permille 域 + start≤end、Scroll offset ≤ content。
        Props::Tabs(t) => t.tab_count > 0 && t.tab_count <= crate::desc::TAB_COUNT_MAX && t.active < t.tab_count,
        Props::Sbar(s) => {
            s.thumb_start <= PERMILLE_MAX
                && s.thumb_end <= PERMILLE_MAX
                && s.thumb_start <= s.thumb_end
        }
        Props::Scroll(s) => s.offset_y <= s.content_height,
        // 组件第三批：Card elevation 0..=3（AST BadValue 同律——
        // desc::CARD_ELEVATION_MAX 单源；corner_radius 无域）。
        Props::Card(c) => c.elevation <= desc::CARD_ELEVATION_MAX,
        // 波2 批 C：Select 选中索引域（option_count == 0 空选择器合法
        // ——selected 恒 0）。
        Props::Select(sl) => sl.option_count == 0 || sl.selected < sl.option_count,
        // 波2 批 E：Refresh offset / SwipeItem reveal 两端 permille 域、
        // DatePick 月日域（AST BadValue 同律）、TimePick 时分域。
        Props::Refresh(r) => r.offset <= PERMILLE_MAX,
        Props::SwipeItem(w) => {
            w.reveal_start <= PERMILLE_MAX && w.reveal_end <= PERMILLE_MAX
        }
        Props::DatePick(d) => {
            (1..=12).contains(&d.month)
                && (1..=31).contains(&d.day)
                && d.min_year <= d.max_year
                && d.year >= d.min_year
                && d.year <= d.max_year
        }
        Props::TimePick(t) => t.hour <= 23 && t.minute <= 59,
        // 批 F（末刀三件）：Gauge value 越千分域、Qr module_count 不在
        // QR 版本域 {21,25,29,...,177}、DragReorder item_index 越项
        //（total_items > 0 时；total_items == 0 空表合法——Select 零项
        // 同律）。AST BadValue 面同律。
        Props::Gauge(g) => g.value <= PERMILLE_MAX,
        Props::Qr(q) => desc::qr_module_count_valid(q.module_count),
        Props::DragReorder(d) => d.total_items == 0 || d.item_index < d.total_items,
        _ => true,
    }
}

// ---------- const 断言族（D10——冻结形态编译期钉死） ----------

/// Node 冻结 19 字段 = 144B（GUI-3 §2.2——字段一字不改的执法面）。
const _: () = assert!(core::mem::size_of::<Node>() == 144, "Node 20 字段 = 144B（fill_w 落填充位，§2.2 尺寸不变）");

/// builder 深帽 < arena 深帽（D11/D29 自洽——构建期帽先行收敛，运行期
/// 帽兜底；倒挂即两帽分工破坏）。
const _: () = assert!(
    (desc::DESC_DEPTH_MAX as u32) < TREE_DEPTH_MAX,
    "DESC_DEPTH_MAX < TREE_DEPTH_MAX 自洽（D11/D29）"
);

/// CAP = 2*MAX_NODES 常量表达式联动（D10 单源——MAX_NODES 动则 CAP 走）。
const _: () = assert!(layout::CAP == 2 * MAX_NODES, "layout::CAP = 2*MAX_NODES（D10 单源）");
const _: () = assert!(paint::ORDER_CAP == 2 * MAX_NODES, "paint::ORDER_CAP = 2*MAX_NODES（D10 单源）");

/// 回退缺省 vsync 周期（60Hz 档表值）——**仅无服务端信息时**的兜底
///（`set_vsync` 前的 rate_hint/expected 轨确定值）。周期真值单源在
/// guifbd 软面板档位表（刷新率体系规范 §3.4/§4-5——R1 率通路单源）；
/// embedder 应在连接后以 PANEL_CAPS 应答注入 `set_vsync`，本值只服务
/// 注入前的过渡帧与旧服务端（launcher 刀1 起已注入；值 = 表内 60Hz 档
/// 16_666_667，与旧 16_666_666 差 1ns 无感知迁移）。
const DEFAULT_VSYNC_PERIOD_NS: u64 = 16_666_667;

/// 槽索引空值（§3.1——`u32::MAX`；pub(crate) 供各子模组树走查共用）。
pub(crate) const NONE: u32 = u32::MAX;

// ---------- 错误族（§6 冻结） ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiError {
    /// arena 定容满——loud。
    NodeFull,
    /// 代数不匹配（悬空 NodeId）/坏槽。
    NodeBad,
    /// 容器位传叶子 / Root 不能为子、也不能被 [`Ui::remove`] 移除（树没有无根态）。
    BadParent,
    /// > `TEXT_INLINE`。
    TextTooLong { len: usize },
    /// 定容族。
    AnimFull,
    DepFull,
    /// inset 绑定 spacer 表满（[`Ui::bind_inset_spacer`]，`INSET_SPACER_MAX`）。
    InsetSpacerFull,
    MsgFull,
    /// 需先 `root()`。
    NoRoot,
}

// ---------- 节点内部形态（§6 冻结字段——impl 三方共享） ----------

/// 保留树节点（lib.rs 私有 arena 的槽内容；layout/paint/anim 子模组经
/// `pub(crate)` 共享——冻结字段，一字不改）。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Node {
    pub gen: u16,
    pub alive: bool,
    pub kind: desc::ViewKind,
    /// 交叉轴拉伸 opt-in（`set_fill_width`）：落 kind 后的对齐填充位，Node 仍 144B。
    pub fill_w: bool,
    pub key: u64,
    pub props: desc::Props,
    pub parent: u32,
    pub first_child: u32,
    pub next_sib: u32,
    pub prev_sib: u32, // 槽索引；NONE = u32::MAX
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32, // 父相对摆位 + 尺寸（layout 产物）
    pub meas_w: u32,
    pub meas_h: u32, // 内在尺寸缓存（Measure 保留）
    pub layout_dirty: bool,
    pub paint_dirty: bool,
    pub ox: i32,
    pub oy: i32, // paint 偏移（Transform 动画）
    /// G4 刀 2a'：投影羽化半径（px；0 = 无）。paint 的 Rect 分支读——见 [`Ui::set_shadow`]。
    pub shadow_blur: u8,
}

// ---------- Ui 门面 ----------

/// 引擎门面：保留树 arena（显式 free 链——防「分配器线性扫骰子」K-1
/// 雷同型）+ 布局 + 脏区 + 输入缓冲/手势态 + 动画表 + 三态帧循环 +
/// 遥测环 + 依赖边 + vsync 协商倒数 + credits 簿记。全 `&mut self`
/// 单线程语境（§2 立法）。
pub struct Ui<const N: usize> {
    nodes: [Option<Node>; N],
    gens: [u16; N], // 每槽代数（free 时 +1——悬空 id 判据单源）
    /// 节点级字体脸覆写侧表（`metrics::FACE_INHERIT` = 继承 `Ui` 默认字体族；不增大 `Node` 144B 冻结体积）。
    node_faces: [u8; N],
    free_stack: [u32; N],
    free_count: usize,
    root_slot: u32,
    vp_w: u32,
    vp_h: u32,
    /// 四边安全区（像素；[`Ui::set_insets`] 设，默认 [`Insets::ZERO`]；运行期侧值，
    /// 不进 AST/wire，随视口/密度同级，不随 `reset_arena` 清零）。
    insets: Insets,
    // 分区只改变有效边距，WM 原始值独立保存，IME 收起可恢复此前分区。
    system_insets: Insets,
    /// 拓扑 panel0 的 inset 原值（[`Ui::set_topology`] 设）。有效边距 = system_insets
    /// 与它的合成（[`Insets::with_panel`]）——此前 set_topology 把合成值写回
    /// system_insets，换一块无铰链/窄边距的面板时旧面板的铰链与边距被 `.or`/`max`
    /// 遗留下来。
    panel_insets: Insets,
    /// 多行 Edit 的命中几何（paint 每帧经 `PaintSide` 拷回；[`Ui::place_input_caret`] 按
    /// Release 的 (x, y) 选行）。见 [`text_edit::EditGeo`]。
    edit_geo: [Option<text_edit::EditGeo>; text_edit::EDIT_GEO_SLOTS],
    /// inset 绑定的留白（见 [`Ui::bind_inset_spacer`]）：构造期把 `insets()` 烧进定尺寸
    /// spacer 的地方（骨架顶/底/侧留白、浮动栏四边、FAB 基线）改登记到这里，有效 inset
    /// 变化（键盘弹出、横屏侧 cutout、面板合成）时统一改尺寸——此前只在构造时读一次。
    inset_spacers: [Option<InsetSpacer>; INSET_SPACER_MAX],
    /// 换行 Text 的计划表（[`Ui::set_text_wrap`]，L5 首刀）：layout 按父容器内宽重测、paint 按行发射。
    text_wrap: [Option<layout::WrapEntry>; layout::TEXT_WRAP_MAX],
    display_area: layout::DisplayArea,
    // 记录明确写入，而非仅变化。各分量分开，重建失败后可区分旧值和新确认。
    display_updates: [u32; 3],
    /// 显示顺时针旋转步数（0..4 环，[`Ui::rotate_display_cw`] 每次 +1）。UI 核全程在逻辑
    /// 坐标系工作；`push_pointer` 据此把物理采样反旋转成逻辑坐标再入输入环。与
    /// `display_updates`（写入戳，`set_display_area` 也递增）**不是一回事**——首版误读戳当步数。
    display_rotation: u32,
    /// 组件密度（有理数 [`Density`]，`Density::MIN..=Density::MAX`；[`Ui::set_density`] 设——
    /// 组件 kind 的内在尺寸、内部像素与标签字号都按它换算；`Density::ONE` = 老行为零漂移）。
    density: Density,
    /// 全局字号比例（千分比，1000 = 100%，夹在 800..=2000；变了触发全树重排与整帧重画）。
    font_scale: u16,
    /// 全局主题圆角系数（千分比，1000 = 100%，0 = 全直角，1500 = 150% 大圆角；变了触发整帧重画）。
    radius_scale: u16,
    /// 主题档运行态（维八暗色刀）：paint 双档取色单源——
    /// [`Ui::set_theme_mode`] 换档并置 FULL damage（`set_viewport` 同形）。
    theme: theme::Theme,
    damage: damage::DamageSet,
    /// [`Self::wake_deferred`] 在空 damage 上记下的 FULL 兜底，延迟到 render 前才落：
    /// 同一拍稍后由输入分发/应用 Msg 处理标出的精确脏区优先，不再被拆成整屏。
    wake_full_pending: bool,
    input_buf: [Option<hit::PtrEvent>; INPUT_BUF_MAX],
    input_n: usize,
    gesture: hit::Gesture,
    /// 手指闲散（px；[`crate::DRAG_SLOP_PX`] 与 [`crate::DRAG_SLOP_BIG_PX`] 域）：
    /// `new` 按视口档位取缺省，[`Ui::set_drag_slop_px`] 改。
    drag_slop_px: i64,
    // 活跃 MOVE 滑窗（重采样消费），**按指针分窗**（最多 2 指）。此前单窗混采所有
    // 指针的 MOVE：两指各静止移动一次，重采样把第二指插值到第一指的位置上（110px
    // 跳变）误发 DragStart。指针 id 绑定到槽；第三指到来时抢槽 0。
    move_hist: [[Sample; INPUT_BUF_MAX]; INPUT_PTRS],
    hist_len: [usize; INPUT_PTRS],
    hist_ptr: [u16; INPUT_PTRS],
    anims: [Option<anim::Anim>; ANIM_MAX],
    /// 弹簧表（维三最小刀）：与 anims 平行的第二动画面——SpringProp
    /// 定点弹簧；定容零分配，帽/错位与 anims 同源（满 = AnimFull）。
    springs: [Option<anim::SpringProp>; ANIM_MAX],
    /// G1 刀 1：应用自定义动效槽——`next_wakeup` 链上 active sink 的 deadline，
    /// 帧推进对每个 active sink 调 `apply`。静态定容，帽/错位与 anims 同源。
    motion_sinks: [Option<&'static mut dyn motion::MotionSink>; motion::MOTION_SINKS_MAX],
    motion_policy: MotionPolicy,
    motion_limits: motion::Limits,
    motion_feedback: bool,
    /// G1：设备档 + 系统动效帽——`motion_budget()` 四方投影的两个输入（None = 未设）。
    render_plan: Option<berry_gfx::caps::TierRenderPlan>,
    system_motion_ceiling: Option<berry_gfx::tier::MotionCeiling>,
    /// G6：当前面板拓扑（`set_topology`/`set_topology_dual` 存）——`display_topology()` 投影给
    /// 应用读（几块面板、铰链角度、形态）。`None` = 宿主没装过 = 单屏。
    topology: Option<crate::display_area::DisplayTopology>,
    phase: frame::FramePhase,
    last_work_ns: u64,
    last_now_ns: u64, // next_wakeup 的「当前时刻」锚（引擎无钟——最近帧时刻）
    vsync_period_ns: u64,
    vsync_phase_ns: u64,
    credits: frame::Credits, // 背压簿记单源 frame.rs（outstanding 口径）
    inflight: [(u32, u64, u64); 2], // (seq, expected_ns, render_ns)——CREDITS_MAX=2 在途位
    inflight_n: usize,
    seq: u32,
    last_input_ts_ns: u64,
    submission: Option<u32>, // 最近一次实际绘制的未记账序号；每帧最多消费一次。
    last_expected_ns: u64,
    spinup_anchor: Option<u64>, // wake 时刻的下一 tick（起振延迟遥测锚）
    deps: dep::DepTable, // 依赖边表单源 dep.rs（幂等去重 + unbind/clear）
    telem: telemetry::Telemetry,
    tm: &'static dyn metrics::TextMetrics, // D28 供给槽（默认 Monospace）
    icons: &'static dyn metrics::IconSource, // D28 供给槽（默认 Empty）
    /// 系统符号包槽（`None` = 没装包：约定图标号不画、悬浮按钮照旧画文字的加号）。
    symbols: Option<SymbolPack<'static>>,
    /// 矢量文字引擎槽（`None` = 文字走点阵）。作画暂存区不放在这里：命令表
    /// 对它的借用与 encoder 同寿命，只能由宿主每帧递进来（见
    /// [`Ui::render_text_frame`]）。
    te: Option<&'static mut dyn TextEngine>,
    /// 字形存储区的已用位置（上一帧过后）与这个界面树的记号——见 `paint::GlyphStore`。
    text_store_used: usize,
    text_store_serial: u64,
    /// 文字落笔的累计账（观测面，[`Ui::text_tally`]）。
    text_tally: paint::TextTally,
    a11y: [Option<A11yEntry>; A11Y_MAX], // a11y 侧表（D12——apply 落/encode 读）
    press_map: [PressEntry; PRESS_MAP_MAX], // pressed 短路径表（D18——pump 期消费）
    press_map_n: usize,
    hit_transparent: [NodeId; HIT_TRANSPARENT_MAX], // 命中透明侧表（hit_walk 消费）
    hit_transparent_n: usize,
    opacity: [(NodeId, u8); OPACITY_MAX], // 节点不透明度侧表（paint 走查消费）
    opacity_n: usize,
    flex_map: [(NodeId, u32); FLEX_MAP_MAX], // 容器主轴弹性权重侧表（layout::FlexSplit 消费）
    flex_map_n: usize,
    paint_scope: Option<paint::PaintScope>, // 绘制作用域（仅画指定子树，墨面帧用；None = 整棵树）
    bleed: [NodeId; BLEED_MAX], // 铺到边侧表：根的子里拿整幅的那一类（layout::RootGuide 消费）
    bleed_n: usize,
    focus: Option<NodeId>, // 输入焦点窗（批 D——Input/Edit 焦点环/caret 单源）
    input_bufs: [Option<InputSlot>; INPUT_TEXT_MAX], // 输入内容侧表（批 D——文本、光标、键序列态）
    input_buf_n: usize,
    widget_events: EventBuf, // 组件事件缓冲（widget_react 期产——take_events 消费）
    lost_widget_events: u32, // 缓冲满被丢的事件计数（loud 诊断面——Gesture::lost_msgs 同形）
}

/// D28 默认供件（host 测试与 v1 guest 的开箱面——Monospace 逐位复刻
/// 现状 Text 测量 / 图标资源未注册恒 None）。
static DEFAULT_TEXT_METRICS: MonospaceTextMetrics = MonospaceTextMetrics;
static DEFAULT_ICON_SOURCE: EmptyIconSource = EmptyIconSource;

/// 文字引擎同时是度量供件（[`TextEngine`] 继承 [`TextMetrics`]）——这里是
/// trait 对象的上转，写在函数里让转换发生在返回位。
fn engine_as_metrics(engine: &dyn TextEngine) -> &dyn TextMetrics {
    engine
}

/// 当前生效的度量（按字段借，不整借 `self`——调用方还要可变地借节点表与脏区）。
fn metrics_of<'a>(engine: &'a Option<&'static mut dyn TextEngine>, tm: &'static dyn TextMetrics) -> &'a dyn TextMetrics {
    match engine.as_deref() {
        Some(engine) => engine_as_metrics(engine),
        None => tm,
    }
}

// —— 内部小工具（零 panic：全 checked/饱和/先验界内） ——

/// inset 绑定留白的表容量（每个骨架最多 7 个：顶/底/左/右 + 浮动栏 3 + FAB 2）。
pub const INSET_SPACER_MAX: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct InsetSpacer {
    node: NodeId,
    edge: pattern::InsetEdge,
    pad: u32,
    vertical: bool,
}

/// 子树高度（节点自身 = 1；叶子空槽 = 0）。递归深度 ≤ TREE_DEPTH_MAX、访问数受 `budget`
/// 钳制（环/结构异常时保守停，已计高度为准）。
fn subtree_height(nodes: &[Option<Node>], slot: u32, depth: u32, budget: &mut usize) -> u32 {
    if slot == NONE || *budget == 0 || depth > TREE_DEPTH_MAX {
        return 0;
    }
    *budget -= 1;
    let Some(Some(n)) = nodes.get(slot as usize) else { return 0 };
    if !n.alive {
        return 0;
    }
    let mut best = depth;
    let mut c = n.first_child;
    while c != NONE {
        let h = subtree_height(nodes, c, depth + 1, budget);
        if h > best {
            best = h;
        }
        let Some(Some(ch)) = nodes.get(c as usize) else { break };
        c = ch.next_sib;
    }
    best
}

fn pack_id(idx: usize, gen: u16) -> NodeId {
    NodeId(((gen as u32) << 16) | ((idx as u32) & 0xFFFF))
}

/// 只借 arena，供删除和事务恢复在压实各张侧表时按完整代际判活。
fn live_slot(nodes: &[Option<Node>], id: NodeId) -> Result<usize, UiError> {
    let idx = (id.0 & 0xFFFF) as usize;
    match nodes.get(idx) {
        Some(Some(n)) if n.alive && n.gen == (id.0 >> 16) as u16 => Ok(idx),
        _ => Err(UiError::NodeBad),
    }
}

/// 校验 `ViewKind` 与 `Props` 变体一一配对（全 41 种穷举，`add`、`set_props` 与 `DescBuilder` 共用单源）。
pub(crate) fn kind_matches_props(kind: ViewKind, props: &desc::Props) -> bool {
    match kind {
        ViewKind::Root => matches!(props, Props::Root),
        ViewKind::Rect => matches!(props, Props::Rect(_)),
        ViewKind::Text => matches!(props, Props::Text(_)),
        ViewKind::Col => matches!(props, Props::Col(_)),
        ViewKind::Row => matches!(props, Props::Row(_)),
        ViewKind::Pad => matches!(props, Props::Pad(_)),
        ViewKind::Image => matches!(props, Props::Image(_)),
        ViewKind::Icon => matches!(props, Props::Icon(_)),
        ViewKind::Grid => matches!(props, Props::Grid(_)),
        ViewKind::Button => matches!(props, Props::Button(_)),
        ViewKind::Toggle => matches!(props, Props::Toggle(_)),
        ViewKind::Slider => matches!(props, Props::Slider(_)),
        ViewKind::Progress => matches!(props, Props::Progress(_)),
        ViewKind::Scroll => matches!(props, Props::Scroll(_)),
        ViewKind::List => matches!(props, Props::List(_)),
        ViewKind::Tabs => matches!(props, Props::Tabs(_)),
        ViewKind::Stack => matches!(props, Props::Stack(_)),
        ViewKind::Spacer => matches!(props, Props::Spacer(_)),
        ViewKind::Divider => matches!(props, Props::Divider(_)),
        ViewKind::Check => matches!(props, Props::Check(_)),
        ViewKind::Radio => matches!(props, Props::Radio(_)),
        ViewKind::Step => matches!(props, Props::Step(_)),
        ViewKind::Seg => matches!(props, Props::Seg(_)),
        ViewKind::Badge => matches!(props, Props::Badge(_)),
        ViewKind::Sbar => matches!(props, Props::Sbar(_)),
        ViewKind::Select => matches!(props, Props::Select(_)),
        ViewKind::Input => matches!(props, Props::Input(_)),
        ViewKind::Edit => matches!(props, Props::Edit(_)),
        ViewKind::Canvas => matches!(props, Props::Canvas(_)),
        ViewKind::Tip => matches!(props, Props::Tip(_)),
        ViewKind::Refresh => matches!(props, Props::Refresh(_)),
        ViewKind::SwipeItem => matches!(props, Props::SwipeItem(_)),
        ViewKind::DatePick => matches!(props, Props::DatePick(_)),
        ViewKind::TimePick => matches!(props, Props::TimePick(_)),
        ViewKind::Collapse => matches!(props, Props::Collapse(_)),
        ViewKind::Chip => matches!(props, Props::Chip(_)),
        ViewKind::Fab => matches!(props, Props::Fab(_)),
        ViewKind::Card => matches!(props, Props::Card(_)),
        ViewKind::Gauge => matches!(props, Props::Gauge(_)),
        ViewKind::Qr => matches!(props, Props::Qr(_)),
        ViewKind::DragReorder => matches!(props, Props::DragReorder(_)),
    }
}

fn clamp_u32(v: i64) -> u32 {
    if v < 0 {
        0
    } else if v > u32::MAX as i64 {
        u32::MAX
    } else {
        v as u32
    }
}

/// Badge 数字宽档（第三批几何面）：0 = 隐藏（0×0）、1 = 单位（16 宽）、
/// 2 = 两位（24 宽）、3 = 99+ 封顶档（32 宽——>99 三字节文案）——同档
/// 变值纯绘不重排（layout.rs Badge 臂与 paint 文案同律单源）。
fn badge_width_class(c: u32) -> u32 {
    if c == 0 {
        0
    } else if c < 10 {
        1
    } else if c < 100 {
        2
    } else {
        3
    }
}

/// props 几何等价判定（纯着色变 → 0 重排——Measure/Render 保留的执法点）。
/// 段B 新面：Col/Row/Grid 的 w/h/cross 入几何（块字段全比）；Image res/
/// w/h、Icon id/w/h 全比；Icon fg 不比（纯着色——paint 位换色不动布局）。
/// S7 B 面无消费者（props_diff 位映射接管）——A 面（cfg not s7）独占。
#[cfg_attr(feature = "s7", allow(dead_code))]
fn props_geom_equal(a: &Props, b: &Props) -> bool {
    match (a, b) {
        (Props::Root, Props::Root) => true,
        (Props::Rect(x), Props::Rect(y)) => x.w == y.w && x.h == y.h,
        (Props::Text(x), Props::Text(y)) => {
            x.style.scale == y.style.scale
                && x.style.px_size == y.style.px_size
                && x.text.as_bytes() == y.text.as_bytes()
        }
        (Props::Col(x), Props::Col(y)) => {
            x.gap == y.gap && x.w == y.w && x.h == y.h && x.cross == y.cross
        }
        (Props::Row(x), Props::Row(y)) => {
            x.gap == y.gap && x.w == y.w && x.h == y.h && x.cross == y.cross
        }
        (Props::Pad(x), Props::Pad(y)) => x.all == y.all,
        (Props::Grid(x), Props::Grid(y)) => {
            x.cols == y.cols
                && x.rows == y.rows
                && x.gap == y.gap
                && x.cross == y.cross
                && x.w == y.w
                && x.h == y.h
        }
        (Props::Image(x), Props::Image(y)) => x.res == y.res && x.w == y.w && x.h == y.h,
        (Props::Icon(x), Props::Icon(y)) => x.id == y.id && x.w == y.w && x.h == y.h,
        // 组件四件（Phase 2 首批）：Button label/style 入几何（标签宽/
        // 底形变），on_tap 纯事件面不比；Toggle/Slider/Progress 内在恒
        // 定尺寸（几何常量单源）——checked/value/min/max/style 全纯绘
        // 面（滑块/填充位置与颜色），几何等价恒真。
        (Props::Button(x), Props::Button(y)) => {
            x.style == y.style && x.label.as_bytes() == y.label.as_bytes()
        }
        (Props::Toggle(_), Props::Toggle(_)) => true, // checked 纯绘、on_change 纯事件——全不比
        (Props::Slider(_), Props::Slider(_)) => true, // value/min/max 纯绘/纯语义——全不比
        (Props::Progress(_), Props::Progress(_)) => true, // value/style 纯绘——全不比
        // 组件七件（Phase 2 第二批）：Check/Radio/Step 内在恒定尺寸
        //（几何常量单源）——checked/selected/group/value/min/max/step
        // 全纯绘/纯语义面；Seg 段数入几何（段数变 → 内在宽变）、active/
        // on_change 不比；Divider 厚度入几何（内在高）、inset 两端纯绘
        //（分隔线长随父——起点/终点留白不动布局）。
        (Props::Check(_), Props::Check(_)) => true,
        (Props::Radio(_), Props::Radio(_)) => true,
        (Props::Step(_), Props::Step(_)) => true,
        (Props::Seg(x), Props::Seg(y)) => x.segment_count == y.segment_count,
        (Props::Divider(x), Props::Divider(y)) => x.thickness == y.thickness,
        // 波2 批 A + 第三批：Tabs/Sbar/Badge/Scroll/List + Tip/Collapse/
        // Chip/Fab/Card。Tabs 段数入几何（段宽变 → 指示条/分隔线变）、
        // active/on_switch 不比；Sbar **orientation 入几何**（第三批内
        // 在随走向互转 4×200↔200×4——批 A 恒几何的半成品遗留已修）、
        // thumb 区间纯绘；Badge 圆点位 + 数字宽档入几何（count 同档变
        // 值纯绘——第三批宽随位档 16/24/32）；Scroll content_height 入
        // 几何、offset 纯绘（子上移）；List item_count×item_height 入
        // 几何；Tip 文本入几何（宽随文）、placement 数据携载不比；
        // Collapse expanded 入几何（内在高折叠/展开）；Chip label 入几
        // 何、selected 纯绘；Fab 扩展标签入几何（圆↔扩展互转）、icon
        // 纯绘（v1 文本占位）；Card elevation/corner_radius 纯绘（阴
        // 影条在界内——视觉足迹不越界）。
        (Props::Tabs(x), Props::Tabs(y)) => x.tab_count == y.tab_count,
        (Props::Sbar(x), Props::Sbar(y)) => x.orientation == y.orientation,
        (Props::Badge(x), Props::Badge(y)) => {
            x.show_dot == y.show_dot
                && badge_width_class(x.count) == badge_width_class(y.count)
        }
        // Scroll content_height 入几何；offset_y 入几何（子整体上移 =
        // 摆位面，非纯绘——geom_same 误判会让子钉在旧 offset）。
        (Props::Scroll(x), Props::Scroll(y)) => {
            x.content_height == y.content_height && x.offset_y == y.offset_y
        }
        (Props::List(x), Props::List(y)) => {
            x.item_count == y.item_count && x.item_height == y.item_height
        }
        // 波2 批 C：Select 内在恒定（几何常量单源）——selected/
        // option_count 全纯绘面。
        (Props::Select(_), Props::Select(_)) => true,
        (Props::Tip(x), Props::Tip(y)) => x.text.as_bytes() == y.text.as_bytes(),
        (Props::Collapse(x), Props::Collapse(y)) => x.expanded == y.expanded,
        (Props::Chip(x), Props::Chip(y)) => x.label.as_bytes() == y.label.as_bytes(),
        (Props::Fab(x), Props::Fab(y)) => {
            x.extended_label.as_bytes() == y.extended_label.as_bytes()
        }
        (Props::Card(_), Props::Card(_)) => true,
        // 批 F：Gauge/DragReorder 内在恒定（几何常量单源）——value/
        // style/item_index/total_items 全纯绘面；Qr module_count 入几何
        //（内在 = module_count×4 方阵）——dark/light 双色纯绘。
        (Props::Gauge(_), Props::Gauge(_)) => true,
        (Props::Qr(x), Props::Qr(y)) => x.module_count == y.module_count,
        (Props::DragReorder(_), Props::DragReorder(_)) => true,
        _ => false, // 变体切换按几何变处理（保守重排）
    }
}

/// 活输入侧表的只读借用；光标按 UTF-8 字节计，不是屏幕坐标或码点数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextInputState<'a> {
    pub text: &'a [u8],
    pub caret: usize,
    pub focused: bool,
}

/// 输入内容侧表的一条：输入框的文本、光标（文本里的字节偏移，落在码点边界上）与它
/// 自己的键序列重组态（导航键的 ESC 序列会分几帧到，各输入框各记各的）。
#[derive(Debug, Clone, Copy)]
struct InputSlot {
    node: NodeId,
    text: desc::TextBuf,
    caret: u8,
    seq: text_edit::KeySeq,
}

impl InputSlot {
    /// 新条目：光标在内容尾。
    fn new(node: NodeId, text: desc::TextBuf) -> Self {
        let caret = text.len;
        InputSlot { node, text, caret, seq: text_edit::KeySeq::new() }
    }
}

/// G1 刀 1：`Ui` 作为 sink 的写目标——只开动画写回用的三个面。
impl<const N: usize> motion::MotionTarget for Ui<N> {
    fn set_offset(&mut self, node: NodeId, ox: i32, oy: i32) {
        let _ = Ui::set_offset(self, node, ox, oy);
    }
    fn set_opacity(&mut self, node: NodeId, alpha: u8) {
        let _ = Ui::set_opacity(self, node, alpha);
    }
    fn now_ns(&self) -> u64 {
        self.last_now_ns
    }
}

impl<const N: usize> Ui<N> {
    /// 原地初始化 `Ui<N>`（零大栈帧构造）：直接向 `MaybeUninit<Self>` 逐字段写入，
    /// 避免 `Box::new(UiMain::new(...))` 在调用方（`main()`）栈上保留整份 >200 KiB 的
    /// `UiMain` 临时槽从而把 256 KiB（`stack_pages = 64`）用户栈撑爆（`exit -14`）。
    #[inline(never)]
    pub fn init_in_place(slot: &mut core::mem::MaybeUninit<Self>, viewport_w: u32, viewport_h: u32) {
        use core::ptr::{addr_of_mut, write};
        let p = slot.as_mut_ptr();
        // SAFETY: `p` 指向有效且对齐的 `MaybeUninit<Self>`；以下覆盖全部字段恰好一次，
        // 不读未初始化内存；完成全部字段写入后调用方可安全 `assume_init()`。
        unsafe {
            let nodes_ptr = addr_of_mut!((*p).nodes) as *mut Option<Node>;
            let gens_ptr = addr_of_mut!((*p).gens) as *mut u16;
            let faces_ptr = addr_of_mut!((*p).node_faces) as *mut u8;
            let free_ptr = addr_of_mut!((*p).free_stack) as *mut u32;
            let mut i = 0usize;
            while i < N {
                write(nodes_ptr.add(i), None);
                write(gens_ptr.add(i), 0);
                write(faces_ptr.add(i), metrics::FACE_INHERIT);
                write(free_ptr.add(i), N as u32 - 1 - i as u32);
                i += 1;
            }
            write(addr_of_mut!((*p).free_count), N);
            write(addr_of_mut!((*p).root_slot), NONE);
            write(addr_of_mut!((*p).vp_w), viewport_w);
            write(addr_of_mut!((*p).vp_h), viewport_h);
            write(addr_of_mut!((*p).insets), Insets::ZERO);
            write(addr_of_mut!((*p).system_insets), Insets::ZERO);
            write(addr_of_mut!((*p).panel_insets), Insets::ZERO);
            write(addr_of_mut!((*p).edit_geo), [None; text_edit::EDIT_GEO_SLOTS]);
            write(addr_of_mut!((*p).inset_spacers), [None; INSET_SPACER_MAX]);
            let wrap_ptr = addr_of_mut!((*p).text_wrap) as *mut Option<layout::WrapEntry>;
            let mut w = 0usize;
            while w < layout::TEXT_WRAP_MAX {
                write(wrap_ptr.add(w), None);
                w += 1;
            }
            write(addr_of_mut!((*p).display_area), layout::DisplayArea::default());
            write(addr_of_mut!((*p).display_updates), [0; 3]);
            write(addr_of_mut!((*p).display_rotation), 0);
            write(addr_of_mut!((*p).density), Density::ONE);
            write(addr_of_mut!((*p).font_scale), tokens::FONT_SCALE_DEFAULT);
            write(addr_of_mut!((*p).radius_scale), tokens::RADIUS_SCALE_DEFAULT);
            write(addr_of_mut!((*p).theme), theme::Theme::Light);
            write(addr_of_mut!((*p).damage), damage::DamageSet::new());
            write(addr_of_mut!((*p).wake_full_pending), false);
            write(addr_of_mut!((*p).input_buf), [None; INPUT_BUF_MAX]);
            write(addr_of_mut!((*p).input_n), 0);
            write(addr_of_mut!((*p).gesture), hit::Gesture::new());
            write(
                addr_of_mut!((*p).drag_slop_px),
                drag_slop_px_for(big_tier_by_viewport(viewport_w, viewport_h)) as i64,
            );
            write(
                addr_of_mut!((*p).move_hist),
                [[Sample { ts_ns: 0, x: 0, y: 0 }; INPUT_BUF_MAX]; INPUT_PTRS],
            );
            write(addr_of_mut!((*p).hist_len), [0; INPUT_PTRS]);
            write(addr_of_mut!((*p).hist_ptr), [u16::MAX; INPUT_PTRS]);
            write(addr_of_mut!((*p).anims), [None; ANIM_MAX]);
            write(addr_of_mut!((*p).springs), [None; ANIM_MAX]);
            write(addr_of_mut!((*p).motion_sinks), [const { None }; motion::MOTION_SINKS_MAX]);
            write(addr_of_mut!((*p).motion_policy), MotionPolicy::adaptive());
            write(addr_of_mut!((*p).motion_limits), motion::Limits::new());
            write(addr_of_mut!((*p).motion_feedback), false);
            write(addr_of_mut!((*p).render_plan), None);
            write(addr_of_mut!((*p).system_motion_ceiling), None);
            write(addr_of_mut!((*p).topology), None);
            write(addr_of_mut!((*p).phase), frame::FramePhase::Idle);
            write(addr_of_mut!((*p).last_work_ns), 0);
            write(addr_of_mut!((*p).last_now_ns), 0);
            write(addr_of_mut!((*p).vsync_period_ns), DEFAULT_VSYNC_PERIOD_NS);
            write(addr_of_mut!((*p).vsync_phase_ns), 0);
            write(addr_of_mut!((*p).credits), frame::Credits::new());
            write(addr_of_mut!((*p).inflight), [(0, 0, 0); 2]);
            write(addr_of_mut!((*p).inflight_n), 0);
            write(addr_of_mut!((*p).seq), 0);
            write(addr_of_mut!((*p).last_input_ts_ns), 0);
            write(addr_of_mut!((*p).submission), None);
            write(addr_of_mut!((*p).last_expected_ns), 0);
            write(addr_of_mut!((*p).spinup_anchor), None);
            write(addr_of_mut!((*p).deps), dep::DepTable::new());
            write(addr_of_mut!((*p).telem), telemetry::Telemetry::new());
            write(addr_of_mut!((*p).tm), &DEFAULT_TEXT_METRICS);
            write(addr_of_mut!((*p).icons), &DEFAULT_ICON_SOURCE);
            write(addr_of_mut!((*p).symbols), None);
            write(addr_of_mut!((*p).te), None);
            write(addr_of_mut!((*p).text_store_used), 0);
            write(addr_of_mut!((*p).text_store_serial), next_text_store_serial());
            write(addr_of_mut!((*p).text_tally), paint::TextTally::default());
            write(addr_of_mut!((*p).a11y), [None; A11Y_MAX]);
            write(
                addr_of_mut!((*p).press_map),
                [PressEntry {
                    trigger: NodeId(0),
                    visual: NodeId(0),
                    saved_bg: None,
                    active: false,
                }; PRESS_MAP_MAX],
            );
            write(addr_of_mut!((*p).press_map_n), 0);
            write(addr_of_mut!((*p).hit_transparent), [NodeId(0); HIT_TRANSPARENT_MAX]);
            write(addr_of_mut!((*p).hit_transparent_n), 0);
            write(addr_of_mut!((*p).opacity), [(NodeId(0), 0); OPACITY_MAX]);
            write(addr_of_mut!((*p).opacity_n), 0);
            write(addr_of_mut!((*p).flex_map), [(NodeId(0), 0); FLEX_MAP_MAX]);
            write(addr_of_mut!((*p).flex_map_n), 0);
            write(addr_of_mut!((*p).paint_scope), None);
            write(addr_of_mut!((*p).bleed), [NodeId(0); BLEED_MAX]);
            write(addr_of_mut!((*p).bleed_n), 0);
            write(addr_of_mut!((*p).focus), None);
            let ib_ptr = addr_of_mut!((*p).input_bufs) as *mut Option<InputSlot>;
            let mut b = 0usize;
            while b < INPUT_TEXT_MAX {
                write(ib_ptr.add(b), None);
                b += 1;
            }
            write(addr_of_mut!((*p).input_buf_n), 0);
            write(addr_of_mut!((*p).widget_events), EventBuf::new());
            write(addr_of_mut!((*p).lost_widget_events), 0);
        }
    }

    pub fn new(viewport_w: u32, viewport_h: u32) -> Self {
        let mut free_stack = [0u32; N];
        let mut i = 0usize;
        while i < N {
            free_stack[i] = N as u32 - 1 - i as u32; // 栈顶 = 槽 0
            i += 1;
        }
        Ui {
            nodes: [None; N],
            gens: [0; N],
            node_faces: [metrics::FACE_INHERIT; N],
            free_stack,
            free_count: N,
            root_slot: NONE,
            vp_w: viewport_w,
            vp_h: viewport_h,
            insets: Insets::ZERO,
            system_insets: Insets::ZERO,
            panel_insets: Insets::ZERO,
            edit_geo: [None; text_edit::EDIT_GEO_SLOTS],
            inset_spacers: [None; INSET_SPACER_MAX],
            text_wrap: [None; layout::TEXT_WRAP_MAX],
            display_area: layout::DisplayArea::default(),
            display_updates: [0; 3],
            display_rotation: 0,
            density: Density::ONE,
            font_scale: tokens::FONT_SCALE_DEFAULT,
            radius_scale: tokens::RADIUS_SCALE_DEFAULT,
            theme: theme::Theme::Light, // 默认 light 档（旧行为零漂移）
            damage: damage::DamageSet::new(),
            wake_full_pending: false,
            input_buf: [None; INPUT_BUF_MAX],
            input_n: 0,
            gesture: hit::Gesture::new(),
            drag_slop_px: drag_slop_px_for(big_tier_by_viewport(viewport_w, viewport_h)) as i64,
            move_hist: [[Sample { ts_ns: 0, x: 0, y: 0 }; INPUT_BUF_MAX]; INPUT_PTRS],
            hist_len: [0; INPUT_PTRS],
            hist_ptr: [u16::MAX; INPUT_PTRS],
            anims: [None; ANIM_MAX],
            springs: [None; ANIM_MAX],
            motion_sinks: [const { None }; motion::MOTION_SINKS_MAX],
            motion_policy: MotionPolicy::adaptive(),
            motion_limits: motion::Limits::new(),
            motion_feedback: false,
            render_plan: None,
            system_motion_ceiling: None,
            topology: None,
            phase: frame::FramePhase::Idle,
            last_work_ns: 0,
            last_now_ns: 0,
            vsync_period_ns: DEFAULT_VSYNC_PERIOD_NS,
            vsync_phase_ns: 0,
            credits: frame::Credits::new(),
            inflight: [(0, 0, 0); 2],
            inflight_n: 0,
            seq: 0,
            last_input_ts_ns: 0,
            submission: None,
            last_expected_ns: 0,
            spinup_anchor: None,
            deps: dep::DepTable::new(),
            telem: telemetry::Telemetry::new(),
            tm: &DEFAULT_TEXT_METRICS,
            icons: &DEFAULT_ICON_SOURCE,
            symbols: None,
            te: None,
            text_store_used: 0,
            text_store_serial: next_text_store_serial(),
            text_tally: paint::TextTally::default(),
            a11y: [None; A11Y_MAX],
            press_map: [PressEntry {
                trigger: NodeId(0),
                visual: NodeId(0),
                saved_bg: None,
                active: false,
            }; PRESS_MAP_MAX],
            press_map_n: 0,
            hit_transparent: [NodeId(0); HIT_TRANSPARENT_MAX],
            hit_transparent_n: 0,
            opacity: [(NodeId(0), 0); OPACITY_MAX],
            opacity_n: 0,
            flex_map: [(NodeId(0), 0); FLEX_MAP_MAX],
            flex_map_n: 0,
            paint_scope: None,
            bleed: [NodeId(0); BLEED_MAX],
            bleed_n: 0,
            focus: None,
            input_bufs: [None; INPUT_TEXT_MAX],
            input_buf_n: 0,
            widget_events: EventBuf::new(),
            lost_widget_events: 0,
        }
    }

    // —— arena 内部（显式 free 链 + 代数） ——

    fn alloc_slot(&mut self) -> Option<usize> {
        if self.free_count == 0 {
            return None;
        }
        self.free_count -= 1;
        let idx = self.free_stack[self.free_count] as usize;
        if idx >= N {
            return None;
        }
        Some(idx)
    }

    fn free_slot(&mut self, idx: usize) {
        if idx >= N {
            return;
        }
        self.nodes[idx] = None;
        self.gens[idx] = self.gens[idx].wrapping_add(1); // 旧 id 全悬空
        if self.free_count < N {
            self.free_stack[self.free_count] = idx as u32;
            self.free_count += 1;
        }
    }

    fn slot_of(&self, id: NodeId) -> Result<usize, UiError> {
        live_slot(&self.nodes, id)
    }

    fn child_tail(&self, parent_idx: usize) -> u32 {
        let Some(p) = self.nodes[parent_idx].as_ref() else { return NONE };
        let mut c = p.first_child;
        while c != NONE {
            let Some(n) = self.nodes.get(c as usize).and_then(|o| o.as_ref()) else { return NONE };
            if n.next_sib == NONE {
                return c;
            }
            c = n.next_sib;
        }
        NONE
    }

    fn link_child(&mut self, parent_idx: usize, child: u32) {
        let tail = self.child_tail(parent_idx);
        if tail == NONE {
            if let Some(p) = self.nodes[parent_idx].as_mut() {
                p.first_child = child;
            }
        } else if let Some(t) = self.nodes[tail as usize].as_mut() {
            t.next_sib = child;
        }
        if let Some(c) = self.nodes[child as usize].as_mut() {
            c.prev_sib = tail;
        }
    }

    fn unlink(&mut self, idx: usize) {
        let (parent, prev, next) = match self.nodes[idx].as_ref() {
            Some(n) => (n.parent, n.prev_sib, n.next_sib),
            None => return,
        };
        if parent != NONE {
            if let Some(p) = self.nodes[parent as usize].as_mut() {
                if p.first_child == idx as u32 {
                    p.first_child = next;
                }
            }
        }
        if prev != NONE {
            if let Some(p) = self.nodes[prev as usize].as_mut() {
                p.next_sib = next;
            }
        }
        if next != NONE {
            if let Some(n) = self.nodes[next as usize].as_mut() {
                n.prev_sib = prev;
            }
        }
    }

    /// 兄弟链递归收集（子树槽清单；容量帽 = 清单长，满即止——活树 ≤ N 恒不触）。
    fn collect_sibs(&self, head: u32, out: &mut [u32], n: &mut usize) {
        let mut c = head;
        while c != NONE {
            let Some(node) = self.nodes.get(c as usize).and_then(|o| o.as_ref()) else { return };
            let (fc, ns) = (node.first_child, node.next_sib);
            if *n < out.len() {
                out[*n] = c;
                *n += 1;
            }
            self.collect_sibs(fc, out, n);
            c = ns;
        }
    }

    fn mark_ancestors_dirty(&mut self, mut slot: u32) {
        let mut hops = 0usize;
        while slot != NONE && hops <= N {
            let idx = slot as usize;
            let Some(n) = self.nodes.get_mut(idx).and_then(|o| o.as_mut()) else { return };
            n.layout_dirty = true;
            slot = n.parent;
            hops += 1;
        }
    }

    /// 绝对原点（含沿途 ox/oy paint 偏移——命中随视觉走，§3.6）。
    fn abs_origin(&self, idx: usize) -> (i32, i32) {
        let mut ax = 0i32;
        let mut ay = 0i32;
        let mut cur = idx as u32;
        let mut hops = 0usize;
        while hops <= N {
            let Some(n) = self.nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
            ax = ax.saturating_add(n.x).saturating_add(n.ox);
            ay = ay.saturating_add(n.y).saturating_add(n.oy);
            if n.parent == NONE {
                break;
            }
            cur = n.parent;
            hops += 1;
        }
        (ax, ay)
    }

    fn abs_rect_of(&self, idx: usize) -> damage::RectI {
        let (ax, ay) = self.abs_origin(idx);
        match self.nodes[idx].as_ref() {
            Some(n) => damage::RectI::new(ax, ay, n.w, n.h),
            None => damage::RectI::new(0, 0, 0, 0),
        }
    }

    fn damage_rect(&mut self, r: damage::RectI) {
        // §3.4 add 流程：先 clip 到 viewport（负界/越界折界内残片；零面
        // 积 no-op 丢弃——gfx 坑 5 收口在此，wire 化后恒 ≥0）。GUI-6
        // D17：与 layout/anim 三调用点收敛单源 `layout::dmg_clip_add`。
        let vp = damage::RectI::new(
            0,
            0,
            damage::u32_to_i32_sat(self.vp_w),
            damage::u32_to_i32_sat(self.vp_h),
        );
        layout::dmg_clip_add(&mut self.damage, &r, &vp);
    }

    fn reset_arena(&mut self) {
        let mut i = 0usize;
        while i < N {
            self.nodes[i] = None;
            self.gens[i] = self.gens[i].wrapping_add(1);
            self.free_stack[i] = N as u32 - 1 - i as u32;
            i += 1;
        }
        self.free_count = N;
        self.root_slot = NONE;
        let mut i = 0usize;
        while i < ANIM_MAX {
            self.anims[i] = None;
            self.springs[i] = None;
            i += 1;
        }
        self.deps.clear(); // 旧树 NodeId 全悬空——边表整清（dep 表侧单源）
        self.a11y = [None; A11Y_MAX]; // 同理整清（D12 侧表随树生命周期）
        self.press_map_n = 0; // 同理整清（D18 表随树生命周期——悬空 id 无还原义）
        self.hit_transparent_n = 0; // 同理整清（命中透明表随树生命周期——悬空 id 无义）
        self.opacity_n = 0; // 同理整清（不透明度表随树生命周期——悬空 id 无义）
        self.flex_map_n = 0; // 同理整清（弹性侧表随树生命周期）
        self.paint_scope = None; // 同理整清（旧树槽位全作废）
        self.bleed_n = 0; // 同理整清（铺到边表随树生命周期）
        self.focus = None; // 焦点随树清（批 D——悬空 id 无义）
        self.input_bufs = [None; INPUT_TEXT_MAX]; // 内容侧表同理整清
        self.input_buf_n = 0;
        self.widget_events = EventBuf::new(); // 同理整清（组件事件随树生命周期——旧 NodeId 悬空无义）
        self.lost_widget_events = 0;
        self.input_n = 0;
        self.hist_len = [0; INPUT_PTRS];
        self.hist_ptr = [u16::MAX; INPUT_PTRS];
        self.gesture = hit::Gesture::new(); // 旧树 NodeId 全悬空——手势态随之归零
        self.node_faces = [metrics::FACE_INHERIT; N];
    }

    // —— 视口 ——

    pub fn set_viewport(&mut self, w: u32, h: u32) {
        // 尺寸真变（旋转/分屏/自由窗）时旧坐标系作废：按 cancel_display_contacts 的
        // 合同撤销活动指针与按压视觉——否则按下后旋转，MOVE/UP 仍按旧坐标命中。
        // 同尺寸重设（inset 更新等）不打断进行中的触摸。
        if w != self.vp_w || h != self.vp_h {
            self.cancel_display_contacts();
        }
        self.display_updates[0] = self.display_updates[0].wrapping_add(1);
        self.vp_w = w;
        self.vp_h = h;
        self.insets = self.display_area.effective_insets(w, h, self.system_insets);
        let mut i = 0usize;
        while i < N {
            if let Some(n) = self.nodes[i].as_mut() {
                n.layout_dirty = true;
            }
            i += 1;
        }
        self.damage.add_full();
    }

    /// 内容视口：根的子默认落在安全区之内，这里给的是让开四边安全区之后的宽高——
    /// 应用拿它排版、算滚动范围与点击判据。安全区全零时等于整幅。整幅见 [`Ui::frame_size`]。
    pub fn viewport(&self) -> (u32, u32) {
        let r = self.display_rect().to_wire();
        (r.w, r.h)
    }

    /// 整幅（显示面的宽高）：铺到边的页面骨架、栏的背景与浮层定位用它。
    pub fn frame_size(&self) -> (u32, u32) {
        (self.vp_w, self.vp_h)
    }

    /// 登记或取消节点的「铺到边」：登记了的根的子拿整幅，不让开安全区（页面骨架、整幅背景、
    /// 栏的背景那一类）；只在根的直接子上有意义。`node` 须活；表满（[`BLEED_MAX`]）且是
    /// 新登记 → `NodeFull`；重复登记幂等、取消未登记幂等。值变了就重排并全量重画。
    pub fn set_bleed(&mut self, node: NodeId, on: bool) -> Result<(), UiError> {
        let idx = self.slot_of(node)?;
        let k = self.bleed[..self.bleed_n].iter().position(|n| *n == node);
        let changed = match (on, k) {
            (true, None) => {
                if self.bleed_n >= BLEED_MAX {
                    return Err(UiError::NodeFull);
                }
                self.bleed[self.bleed_n] = node;
                self.bleed_n += 1;
                true
            }
            (false, Some(k)) => {
                self.bleed.copy_within(k + 1..self.bleed_n, k);
                self.bleed_n -= 1;
                true
            }
            _ => false,
        };
        if changed {
            self.damage.add_full();
            self.mark_ancestors_dirty(idx as u32);
        }
        Ok(())
    }

    /// 节点是否登记了铺到边（观测面；悬空句柄恒假）。
    /// 交叉轴拉伸 opt-in：叶子（Button/Text）在父容器给的交叉轴可用宽上**吃满**
    /// （默认只夹不拉——Col/Stack 里的按钮是内在尺寸设计，9 个既有测试钉住）。
    /// 竖排按钮等宽等场景用。落 Node 填充位，尺寸不变。
    pub fn set_fill_width(&mut self, node: NodeId, on: bool) -> Result<(), UiError> {
        let idx = self.slot_of(node)?;
        if let Some(n) = self.nodes[idx].as_mut() {
            if n.fill_w != on {
                n.fill_w = on;
                self.damage.add_full();
                self.mark_ancestors_dirty(idx as u32);
            }
        }
        Ok(())
    }

    pub fn fill_width(&self, node: NodeId) -> bool {
        self.slot_of(node).ok().and_then(|i| self.nodes[i].as_ref()).is_some_and(|n| n.fill_w)
    }

    pub fn bleeds(&self, node: NodeId) -> bool {
        self.slot_of(node).is_ok() && self.bleed[..self.bleed_n].contains(&node)
    }

    // —— 安全区（系统栏让位——2026-12-03） ——

    /// 设系统四边安全区（像素），返旧系统值。语义对齐 [`Self::set_viewport`]：有效边距变了
    /// 才把全树置 `layout_dirty` 并置 FULL damage（下一帧整帧重排重画——
    /// 认安全区的配方如 [`pattern::page`] 读 [`Self::insets`] 算几何，重排
    /// 即跟随）；值没变是空操作（零脏帧）。不进 AST/wire、不随 `reset_arena`
    /// 清零——它是环境值不是树的属性。
    pub fn set_insets(&mut self, insets: Insets) -> Insets {
        let old = self.system_insets;
        self.display_updates[2] = self.display_updates[2].wrapping_add(1);
        self.system_insets = insets;
        self.refresh_display_insets();
        old
    }

    fn refresh_display_insets(&mut self) {
        let insets = self.system_insets.with_panel(&self.panel_insets);
        let effective = self.display_area.effective_insets(self.vp_w, self.vp_h, insets);
        if effective != self.insets {
            let old = self.insets;
            self.insets = effective;
            // 连续角度采样只更新元数据，分区不动时由实际动效节点自己提交 damage。
            if (old.top, old.right, old.bottom, old.left)
                == (effective.top, effective.right, effective.bottom, effective.left)
            { return; }
            self.sync_inset_spacers();
            let mut i = 0usize;
            while i < N {
                if let Some(n) = self.nodes[i].as_mut() {
                    n.layout_dirty = true;
                }
                i += 1;
            }
            self.damage.add_full();
        }
    }

    /// 把一个定尺寸 Col（[`pattern::spacer`] 形态）登记为**跟随 inset** 的留白：`edge` 侧的
    /// 有效 inset + `pad` 就是它沿 `vertical` 轴的尺寸（横向留白 `vertical = false`：
    /// w = inset + pad、h = 1；纵向反之）。有效 inset 变化时自动改尺寸并标脏；节点被删
    /// 后登记自动失效。同一节点重复登记 = 覆盖。
    pub fn bind_inset_spacer(&mut self, node: NodeId, edge: pattern::InsetEdge, pad: u32, vertical: bool) -> Result<(), UiError> {
        let idx = self.slot_of(node)? as usize;
        if !matches!(self.nodes[idx].as_ref().map(|n| &n.props), Some(desc::Props::Col(_))) {
            return Err(UiError::BadParent);
        }
        let entry = InsetSpacer { node, edge, pad, vertical };
        let mut free = None;
        let mut i = 0usize;
        while i < INSET_SPACER_MAX {
            match self.inset_spacers[i] {
                Some(e) if e.node == node => {
                    self.inset_spacers[i] = Some(entry);
                    return Ok(());
                }
                None if free.is_none() => free = Some(i),
                _ => {}
            }
            i += 1;
        }
        let i = free.ok_or(UiError::InsetSpacerFull)?;
        self.inset_spacers[i] = Some(entry);
        Ok(())
    }

    fn sync_inset_spacers(&mut self) {
        let ins = self.insets;
        let mut i = 0usize;
        while i < INSET_SPACER_MAX {
            if let Some(e) = self.inset_spacers[i] {
                let size = match e.edge {
                    pattern::InsetEdge::Top => ins.top,
                    pattern::InsetEdge::Right => ins.right,
                    pattern::InsetEdge::Bottom => ins.bottom,
                    pattern::InsetEdge::Left => ins.left,
                }
                .saturating_add(e.pad);
                let (w, h) = if e.vertical { (1, size) } else { (size, 1) };
                let props = desc::Props::Col(desc::ColProps { gap: 0, w: Some(w), h: Some(h), cross: layout::CrossAlign::Stretch });
                if self.set_props(e.node, props).is_err() {
                    self.inset_spacers[i] = None; // 节点已删：登记失效
                }
            }
            i += 1;
        }
    }

    /// 当前有效安全区（包含所选分区之外的区域）；默认无特征时等于系统四边。
    /// G6 刀 1：当前面板拓扑——`None` = 未装（单屏）。应用据此决定双栏/单栏、避铰链带。
    pub fn display_topology(&self) -> Option<crate::display_area::DisplayTopology> {
        self.topology
    }

    /// 当前形态（G6/G5 共用——从拓扑推）：有铰链 = 折叠屏（再按角度分 Open/Half/Closed）；
    /// 无拓扑或无铰链 = 单屏。`FormFactor` 本体是 G5 刀 2 的产物——这里先给 `FoldState`，
    /// 不造空壳枚举。
    pub fn fold_state(&self) -> Option<crate::display_area::FoldState> {
        self.topology.map(|t| t.fold_state())
    }

    pub fn insets(&self) -> Insets {
        self.insets
    }

    // —— 绘制作用域（墨面帧用——2026-12-03） ——

    /// 设定绘制作用域：只绘制 `roots` 指定的子树（空切片 = 清除作用域、恢复整棵树）。
    /// 任一句柄悬空或失效返 `Err(UiError::NodeBad)` 且不改现有作用域。不触布局与命中、
    /// 不新增 damage——调用方夹在同一帧渲染的前后使用，典型用途是启动器墨面帧只画
    /// 状态栏与导航带两棵子树、跳过整屏壁纸。
    pub fn set_paint_scope(&mut self, roots: &[NodeId]) -> Result<(), UiError> {
        if roots.is_empty() {
            self.paint_scope = None;
            return Ok(());
        }
        let mut slots = [0u32; 16];
        if roots.len() > slots.len() {
            return Err(UiError::NodeFull);
        }
        for (i, &id) in roots.iter().enumerate() {
            slots[i] = self.slot_of(id)? as u32;
        }
        self.paint_scope = Some(paint::scope_from_roots(&self.nodes, &slots[..roots.len()]));
        Ok(())
    }

    /// 清除绘制作用域（恢复整棵树绘制）。
    pub fn clear_paint_scope(&mut self) {
        self.paint_scope = None;
    }

    /// 当前是否处于受限绘制作用域内。
    pub fn paint_scoped(&self) -> bool {
        self.paint_scope.is_some()
    }

    // —— 命中透明（运行期侧表——2026-12-03） ——

    /// 标记/取消节点「命中透明」：被标记的节点自己不参与命中（像 Spacer），
    /// **子树照常下钻**——点在它的空白处穿到它底下的节点，点在它的子节点上
    /// 仍命中子节点。典型用法是悬浮按钮的承载层：盖在滚动区上但不吞触摸。
    /// `node` 须活（悬空 → `NodeBad`）；表满（[`HIT_TRANSPARENT_MAX`]）且是
    /// 新登记 → `NodeFull` loud；重复标记幂等、取消未标记幂等。
    pub fn set_hit_transparent(&mut self, node: NodeId, on: bool) -> Result<(), UiError> {
        self.slot_of(node)?;
        let k = self.hit_transparent[..self.hit_transparent_n].iter().position(|n| *n == node);
        match (on, k) {
            (true, None) => {
                if self.hit_transparent_n >= HIT_TRANSPARENT_MAX {
                    return Err(UiError::NodeFull);
                }
                self.hit_transparent[self.hit_transparent_n] = node;
                self.hit_transparent_n += 1;
            }
            (false, Some(k)) => {
                // 紧凑表就地压实（[..n] 无洞不变量——input_bufs 同律）
                self.hit_transparent.copy_within(k + 1..self.hit_transparent_n, k);
                self.hit_transparent_n -= 1;
            }
            _ => {}
        }
        Ok(())
    }

    /// 节点是否命中透明（观测面；悬空句柄恒 false）。
    pub fn hit_transparent(&self, node: NodeId) -> bool {
        self.slot_of(node).is_ok()
            && self.hit_transparent[..self.hit_transparent_n].contains(&node)
    }

    // —— 节点不透明度（运行期侧表——2026-12-06） ——

    /// 登记节点的整层不透明度（0..=255）：该节点**子树里**发出的每一条落笔命令按
    /// 「沿祖链连乘」后的有效值合成（`round(父 × 自己 / 255)`，落到图形库的
    /// [`berry_gfx::cmd::Cmd::SetAlpha`]）。`255` 即取消登记（缺省）；`0` 时整枝不画、
    /// 不计遮挡；整层不透明度不到 255 的实心 Rect 不计遮挡源——底下的东西透得出来，
    /// 不被遮挡剔除。
    ///
    /// 它是逐条命令的，不是成组压平的：同一个节点子树里互相叠压的两件各按有效值合成
    /// （上面的那件盖不严下面的那件），不是「先画成一张再整体淡出」。
    /// `node` 须活（悬空 → `NodeBad`）；表满（[`OPACITY_MAX`]）且是新登记 → `NodeFull`
    /// loud；重复登记幂等。改了就把整棵子树标脏。不透明度只管画：0 的子树照常可点，
    /// 要它不可点另用 [`Ui::set_hit_transparent`] 或把节点移走。
    pub fn set_opacity(&mut self, node: NodeId, alpha: u8) -> Result<(), UiError> {
        let idx = self.slot_of(node)? as usize;
        let k = self.opacity[..self.opacity_n].iter().position(|(n, _)| *n == node);
        match (k, alpha) {
            (None, 255) => return Ok(()),
            (None, _) => {
                if self.opacity_n >= OPACITY_MAX {
                    return Err(UiError::NodeFull);
                }
                self.opacity[self.opacity_n] = (node, alpha);
                self.opacity_n += 1;
            }
            (Some(k), 255) => {
                // 紧凑表就地压实（[..n] 无洞不变量——命中透明表同律）
                self.opacity.copy_within(k + 1..self.opacity_n, k);
                self.opacity_n -= 1;
            }
            (Some(k), _) => {
                if self.opacity[k].1 == alpha {
                    return Ok(());
                }
                self.opacity[k].1 = alpha;
            }
        }
        // 标脏整棵子树：不透明度作用在子树里的每一条命令上，孩子可以画在节点自己的界之外
        //（与 `set_offset`、`remove` 同律——只标自己的界会留下孩子没重画的旧像素）。
        let r = anim::subtree_abs_rect(&self.nodes, idx, 0);
        self.damage_rect(r);
        if let Some(n) = self.nodes[idx].as_mut() {
            n.paint_dirty = true;
        }
        Ok(())
    }

    /// 节点登记的不透明度（观测面；没登记与悬空句柄都是 255）。
    pub fn opacity(&self, node: NodeId) -> u8 {
        if self.slot_of(node).is_err() {
            return 255;
        }
        self.opacity[..self.opacity_n].iter().find(|(n, _)| *n == node).map_or(255, |(_, a)| *a)
    }

    /// G4 刀 2a'：给节点加投影（`blur` = 羽化半径 px，≤ [`SHADOW_BLUR_MAX`]；0 = 清除）。
    /// 存在 `Node.shadow_blur`（像 `ox/oy`——Transform 时代的先例：视觉修饰是节点属性不是
    /// props，不动 `RectProps` 的 ~100 构造点和 wire golden）。只对 `Rect` 有视觉效果——
    /// `paint::emit_node` 的 Rect 分支读它先发 `Cmd::DrawShadow`（gfx 刀 1a）；其他 kind 设了无害。
    pub fn set_shadow(&mut self, node: NodeId, blur: u8) -> Result<(), UiError> {
        let idx = self.slot_of(node)? as usize;
        let blur = blur.min(SHADOW_BLUR_MAX);
        let Some(n) = self.nodes[idx].as_mut() else { return Err(UiError::NodeBad) };
        if n.shadow_blur == blur {
            return Ok(());
        }
        let old = n.shadow_blur;
        n.shadow_blur = blur;
        n.paint_dirty = true;
        // 投影外扩——damage 要覆盖前后两次的 blur 带宽（gfx 的 DrawShadow 右下偏移 + 羽化）
        // subtree_abs_rect 已按新旧 blur 中较大者含视觉外界？——不：它按**当前** blur 扩界，
        // 这里补旧 blur 的外界（去掉投影时要把旧阴影区也标脏）。
        let r = anim::subtree_abs_rect(&self.nodes, idx, 0);
        let pad = i32::from(old.max(blur)) * 2;
        self.damage_rect(anim::visual_rect(damage::RectI::new(r.x - pad, r.y - pad, r.w + pad * 2, r.h + pad * 2), old.max(blur)));
        Ok(())
    }

    pub fn shadow(&self, node: NodeId) -> u8 {
        self.slot_of(node).ok().and_then(|i| self.nodes[i as usize].as_ref()).map_or(0, |n| n.shadow_blur)
    }

    /// G4 刀 2a''：垂直渐变（顶 → 底）。`None` = 清除（回 `bg` 纯色）。只对 `Rect` 且 `radius == 0`
    /// 生效——圆角矩形走 `fill_rounded`（单色）；要圆角渐变的用 `Stack` 叠两层。同值幂等。
    // —— 主轴弹性权重（运行期侧表——2026-12-03） ——

    /// 给 Col/Row 的任意子节点附主轴弹性权重（`weight` > 0 吃余量；0 = 取消，
    /// 与 `Spacer` 的 `flex` 同一套规则，见 `layout::FlexSplit` 头注）。骨架的
    /// 内容区靠它吃掉顶栏/底栏之间的余量，不必是 Spacer。弹性子的主轴尺寸就是
    /// 分到的余量——内在型叶（输入框、滑杆、图标、文字……）与容器同律：沿所在
    /// Row/Col 的主轴撑开，另一轴保持自身内在尺寸（`shell::search_bar` 的输入框
    /// 靠它铺满栏宽）。`node` 须活（悬空 →
    /// `NodeBad`）；表满（[`FLEX_MAP_MAX`]）且是新登记 → `NodeFull` loud。
    /// 值变了就重排（本节点 + 祖先链 `layout_dirty`，本界与父界 damage）；
    /// 同值重设为空操作。
    pub fn set_flex(&mut self, node: NodeId, weight: u32) -> Result<(), UiError> {
        let idx = self.slot_of(node)?;
        let k = self.flex_map[..self.flex_map_n].iter().position(|(n, _)| *n == node);
        match (weight, k) {
            (0, Some(k)) => {
                self.flex_map.copy_within(k + 1..self.flex_map_n, k);
                self.flex_map_n -= 1;
            }
            (0, None) => return Ok(()),
            (w, Some(k)) => {
                if self.flex_map[k].1 == w {
                    return Ok(());
                }
                self.flex_map[k].1 = w;
            }
            (w, None) => {
                if self.flex_map_n >= FLEX_MAP_MAX {
                    return Err(UiError::NodeFull);
                }
                self.flex_map[self.flex_map_n] = (node, w);
                self.flex_map_n += 1;
            }
        }
        let old_r = self.abs_rect_of(idx);
        self.damage_rect(old_r);
        let parent = self.nodes[idx].as_ref().map(|n| n.parent).unwrap_or(NONE);
        if parent != NONE {
            let pr = self.abs_rect_of(parent as usize);
            self.damage_rect(pr);
        }
        self.mark_ancestors_dirty(idx as u32);
        Ok(())
    }

    /// 节点的运行期弹性权重（未登记或悬空句柄 0）。
    pub fn flex_of(&self, node: NodeId) -> u32 {
        if self.slot_of(node).is_err() {
            return 0;
        }
        self.flex_map[..self.flex_map_n]
            .iter()
            .find(|(n, _)| *n == node)
            .map_or(0, |(_, w)| *w)
    }

    // —— 组件密度（组件 kind 的尺寸倍率——2026-12-02） ——

    /// 设组件密度，返生效值（夹到 1..=[`DENSITY_MAX`]）。
    ///
    /// **谁该设**：嵌入方按**显示档位**设——大档（1080×1920 = 360×640vp @3x，判档用
    /// [`big_tier`] / [`big_tier_by_viewport`]，与应用规范「一切几何经 GETINFO 协商」
    /// 同一口径）设 3，紧凑档（800×600 一类）设 1。不设就是 1 倍：组件的 v1 几何
    /// 常量（按钮高 48、输入框高 48、标签 S8x16……）原样生效，老行为零漂移。
    ///
    /// **管什么**：组件 kind（Button/Toggle/Slider/…/Fab/Qr/DragReorder）的内在尺寸
    /// 与内部像素（描边厚、滑块径、留白、行高、蒙版、阴影步长……）乘密度，标签字号
    /// 随密度取档（[`label_font`]）；Tabs 页签条高、Collapse header 高、Divider 厚度同律。
    /// **不管**：Rect 的 w/h/radius、Text 的字号档、Col/Row/Pad 的 gap、Icon/Image 的
    /// 尺寸、Divider 的 inset、Card 的 corner_radius——这些是应用给的像素，应用自己按
    /// 档位算（[`vp`]）；pattern.rs 的配方常量是 3 倍口径（应用栏高 168、列表行高
    /// 144），本刀不动它——它配的就是密度 3。
    ///
    /// **代价**：变了就把全树节点置 `layout_dirty` 并置 FULL damage（[`Ui::set_viewport`]
    /// 同形）——下一帧整帧重排重画；同值重设零动静。手指闲散（[`Ui::set_drag_slop_px`]）
    /// 不随本函数变——它按档位另设。
    pub fn set_density(&mut self, d: Density) -> Density {
        let d = Density::new(d.num, d.den);
        if d != self.density {
            self.density = d;
            let mut i = 0usize;
            while i < N {
                if let Some(n) = self.nodes[i].as_mut() {
                    n.layout_dirty = true;
                }
                i += 1;
            }
            self.damage.add_full();
        }
        d
    }

    /// 当前组件密度（缺省 `Density::ONE`）。
    /// 按钮固有宽（与布局 `final_size` 的 Button 公式同源）：标签宽 + 横向内边距，取最小宽。
    /// 调用方据此在构造期决定横排/竖排（如 dialog 按钮放不下时竖排，Material 同律）。
    pub fn button_width(&self, label: &[u8]) -> u32 {
        let d = self.density;
        let tier = label_tier(d);
        let em = label_text_em(d, self.font_scale).em;
        let w = if em > 0 { self.tm.measure_px(label, em).0 } else { self.tm.measure(label, tier).0 };
        (u64::from(w) + u64::from(crate::vp(BUTTON_PAD_X, d))).max(u64::from(crate::vp(BUTTON_MIN_W, d))) as u32
    }

    pub fn density(&self) -> Density {
        self.density
    }

    /// 当前密度下的组件几何（乘过密度的像素 + 标签字号）：应用排版要用组件尺寸时
    /// 从这里取，别再手抄常量。等价 [`KindGeom::at`]`(self.density())`。
    pub fn geom(&self) -> KindGeom {
        KindGeom::at(self.density)
    }

    /// 设全局字号比例（千分比，夹到 `800..=2000`，默认 1000 = 100%）。变了置全树重排加 FULL damage。
    pub fn set_font_scale(&mut self, permille: u16) -> u16 {
        let s = permille.clamp(tokens::FONT_SCALE_MIN, tokens::FONT_SCALE_MAX);
        if s != self.font_scale {
            self.font_scale = s;
            let mut i = 0usize;
            while i < N {
                if let Some(n) = self.nodes[i].as_mut() {
                    n.layout_dirty = true;
                }
                i += 1;
            }
            self.damage.add_full();
        }
        s
    }

    /// 当前全局字号比例（千分比，默认 1000）。
    pub fn font_scale(&self) -> u16 {
        self.font_scale
    }

    /// 设全局主题圆角系数（千分比，夹到 `0..=1500`，0 = 全直角，默认 1000 = 100%）。
    /// 圆角只影响落笔、不动布局，变了置 FULL damage，下一帧整帧按新圆角重画。
    pub fn set_radius_scale(&mut self, permille: u16) -> u16 {
        let s = permille.min(tokens::RADIUS_SCALE_MAX);
        if s != self.radius_scale {
            self.radius_scale = s;
            self.damage.add_full();
        }
        s
    }

    /// 当前全局主题圆角系数（千分比，默认 1000）。
    pub fn radius_scale(&self) -> u16 {
        self.radius_scale
    }

    /// 当前设计比例快照（密度、字号比例、圆角系数单源合一）。
    pub fn design_scale(&self) -> tokens::DesignScale {
        tokens::DesignScale::new(self.density, self.font_scale, self.radius_scale)
    }

    /// 按当前密度把间距令牌（vp）换成像素。
    pub fn spacing_px(&self, vp: u32) -> u32 {
        self.design_scale().spacing_px(vp)
    }

    /// 按当前密度与主题圆角系数把圆角令牌（vp）换成生效像素。
    pub fn radius_px(&self, vp: u32) -> u16 {
        self.design_scale().radius_px(vp)
    }

    /// 按当前密度取指定排印角色的连续像素字号样式。`px_size` 是设计像素；用户的字号比例由
    /// 界面库在量宽与落笔时恰好乘一次（生效 em 见 [`Ui::design_scale`] 的 `text_em_px`）。
    pub fn type_style(&self, role: tokens::TypeRole, fg: berry_gfx::cmd::Color) -> desc::TextStyle {
        self.design_scale().text_style(role, fg)
    }

    /// 切换当前矢量文字引擎的活动字体脸（0 起，多脸由宿主装入）；成功且换了脸时全树重排加 FULL damage。
    pub fn set_font_face(&mut self, face: u16) -> bool {
        let Some(te) = self.te.as_deref_mut() else {
            return false;
        };
        let prev = te.font_face();
        if !te.set_font_face(face) {
            return false;
        }
        if prev != face {
            let mut i = 0usize;
            while i < N {
                if let Some(n) = self.nodes[i].as_mut() {
                    n.layout_dirty = true;
                }
                i += 1;
            }
            self.damage.add_full();
        }
        true
    }

    /// 当前矢量文字引擎的活动字体脸号（无引擎或单脸恒 0）。
    pub fn font_face(&self) -> u16 {
        self.te.as_deref().map_or(0, |te| te.font_face())
    }

    /// 按语义字体族（[`tokens::FontFamily`]）切换整个 `Ui` 的默认字体脸（Sans=0 / Mono=1 / Serif=2）；
    /// 目标槽位未装载时返 `false`（保持原脸不变）。
    pub fn set_font_family(&mut self, family: tokens::FontFamily) -> bool {
        self.set_font_face(metrics::face_for_family(family))
    }

    /// 当前 `Ui` 默认活动字体族。
    pub fn font_family(&self) -> tokens::FontFamily {
        metrics::family_for_face(self.font_face())
    }

    /// 为单个节点覆写字体族（同一棵树里可自由混排 Sans 标题、Mono 终端/代码块与自定义字体）。
    pub fn set_node_font_family(&mut self, node: NodeId, family: tokens::FontFamily) -> Result<(), UiError> {
        self.set_node_font_face(node, metrics::face_for_family(family) as u8)
    }

    /// 为单个节点覆写字体脸槽位（传 [`metrics::FACE_INHERIT`] 恢复继承 `Ui` 默认脸）。
    pub fn set_node_font_face(&mut self, node: NodeId, face: u8) -> Result<(), UiError> {
        let idx = self.slot_of(node)? as usize;
        if self.node_faces[idx] == face {
            return Ok(());
        }
        let p = {
            let Some(n) = self.nodes[idx].as_mut() else {
                return Err(UiError::NodeBad);
            };
            n.layout_dirty = true;
            n.paint_dirty = true;
            n.parent
        };
        self.node_faces[idx] = face;
        let r = self.abs_rect_of(idx);
        self.damage_rect(r);
        if p != NONE {
            let pr = self.abs_rect_of(p as usize);
            self.damage_rect(pr);
            self.mark_ancestors_dirty(p);
        }
        Ok(())
    }

    /// 查询单个节点的字体脸覆写（`metrics::FACE_INHERIT` = 继承 `Ui` 默认脸）。
    pub fn node_font_face(&self, node: NodeId) -> u8 {
        self.slot_of(node)
            .ok()
            .map_or(metrics::FACE_INHERIT, |i| self.node_faces[i as usize])
    }

    // —— 手指闲散档（按下点多少像素之内的 MOVE 仍算点击）——

    /// 当前闲散（px）。
    pub fn drag_slop_px(&self) -> i32 {
        self.drag_slop_px as i32
    }

    /// 改闲散：`new` 按视口档位取的缺省只在「视口 = 显示尺寸」的消费面
    /// （启动器）上准；应用的视口是内容带，按显示尺寸判档后取
    /// [`drag_slop_px_for`] 设进来。`set_viewport` 不重判——换档由消费面
    /// 自己再设一次。负值当 0（任意位移即拖）。
    pub fn set_drag_slop_px(&mut self, px: i32) {
        self.drag_slop_px = px.max(0) as i64;
    }

    // —— 主题档（维八暗色刀——paint 双档取色的运行态单源） ——

    /// 换主题档：色板随档换 → 全帧重画（FULL damage，`set_viewport`
    /// 同形）；幂等（同档重设零脏帧）。即时生效语义 = 调用方随后
    /// `wake` + 渲染一帧即换肤（settings 暗色开关消费面）。
    pub fn set_theme_mode(&mut self, mode: theme::Theme) {
        if self.theme != mode {
            self.theme = mode;
            self.damage.add_full();
        }
    }

    /// 当前主题档。
    pub fn theme_mode(&self) -> theme::Theme {
        self.theme
    }

    // —— 树构造（builder 入口①） ——

    pub fn root(&mut self) -> NodeId {
        // 单根幂等。
        if self.root_slot != NONE {
            if let Some(n) = self.nodes[self.root_slot as usize].as_ref() {
                return pack_id(self.root_slot as usize, n.gen);
            }
        }
        // 冻结签名非 Result：容量哨兵 = NodeId(u32::MAX)（N=0/满场——
        // builder 面不可达，loud 哨兵供调用方 kind_of 验证）。
        let Some(idx) = self.alloc_slot() else { return NodeId(NONE) };
        let gen = self.gens[idx];
        self.nodes[idx] = Some(Node {
            gen,
            alive: true,
            fill_w: false,
            kind: ViewKind::Root,
                        key: 0,
            props: Props::Root,
            parent: NONE,
            first_child: NONE,
            next_sib: NONE,
            prev_sib: NONE,
            x: 0,
            y: 0,
            w: self.vp_w as i32,
            h: self.vp_h as i32,
            meas_w: self.vp_w,
            meas_h: self.vp_h,
            layout_dirty: true,
            paint_dirty: true,
            ox: 0,
            oy: 0,
            shadow_blur: 0,
        });
        self.node_faces[idx] = metrics::FACE_INHERIT;
        self.root_slot = idx as u32;
        pack_id(idx, gen)
    }

    pub fn add(&mut self, parent: NodeId, spec: desc::ViewSpec) -> Result<NodeId, UiError> {
        let pidx = self.slot_of(parent)?;
        match self.nodes[pidx].as_ref().map(|n| n.kind) {
            // 容器白名单（Grid 入列——D24；Stack 入列——Phase 2 第二批：
            // 叠层容器，子经 place_children `_` 臂 Root 型全幅叠放；波2
            // 批 A：Tabs（内容区面板子）/Scroll（滚动视口子）/List（行
            // 子）入列——place_children 各自臂已落；第三批：Collapse
            //（折叠内容子——place_children Collapse 臂）/Card（卡片内容
            // 子——`_` 臂全幅给子）入列；批 E 补漏：Refresh（包裹内容子
            // ——desc.rs AST/builder 面本就按容器受理，此处白名单漏收是
            // 两面漂移，tlv6「Refresh = 容器正例对照」同源）。
            Some(ViewKind::Root) | Some(ViewKind::Col) | Some(ViewKind::Row) | Some(ViewKind::Pad)
            | Some(ViewKind::Grid) | Some(ViewKind::Stack) | Some(ViewKind::Tabs)
            | Some(ViewKind::Scroll) | Some(ViewKind::List) | Some(ViewKind::Collapse)
            | Some(ViewKind::Card) | Some(ViewKind::Refresh) => {}
            // 叶带子显式列名（Rect/Text 原有 + Image/Icon 新叶 + 组件七
            // 件第二批的六叶——desc.rs AST 面「叶带子拒面」同律）：容器位
            // 传叶子 → BadParent。Grid 格满/零维先验在 Root-子检后（段C
            // 已落——AST/builder/add/set_props 三面同律齐）。
            Some(ViewKind::Rect) | Some(ViewKind::Text) | Some(ViewKind::Image)
            | Some(ViewKind::Icon)
            | Some(ViewKind::Spacer)
            | Some(ViewKind::Divider)
            | Some(ViewKind::Check)
            | Some(ViewKind::Radio)
            | Some(ViewKind::Step)
            | Some(ViewKind::Seg)
            // 第三批五新叶（Badge/Sbar 已随批 A 建档；Tip/Chip/Fab 补列
            // ——desc.rs AST 面「叶带子拒面」同律）。
            | Some(ViewKind::Badge)
            | Some(ViewKind::Sbar)
            | Some(ViewKind::Tip)
            | Some(ViewKind::Chip)
            | Some(ViewKind::Fab) => return Err(UiError::BadParent),
            _ => return Err(UiError::BadParent), // 死槽防御
        }
        if spec.kind == ViewKind::Root {
            return Err(UiError::BadParent); // Root 不能为子
        }
        // kind 与 props 变体配对校验（与 set_props 同源）：拒收「Col kind 携 Rect props」之类错配。
        if !kind_matches_props(spec.kind, &spec.props) {
            return Err(UiError::NodeBad);
        }
        // Grid spec 先验（§4.2 拒面 add 侧；AST/builder 面在 desc.rs 双
        // 拒）：零维 spec 拒——UiError 族冻结（D21），NodeBad 兼任。
        if let Props::Grid(g) = &spec.props {
            if g.cols == 0 || g.rows == 0 {
                return Err(UiError::NodeBad);
            }
        }
        // 组件值域先验（Phase 2 两批）：Slider/Progress permille 域、
        // Step 刻度域、Seg 段域——AST/builder 面 BadValue 同律，命令面
        // add/set_props 两口齐。
        if !widget_value_ok(&spec.props) {
            return Err(UiError::NodeBad);
        }
        // Grid 父位格满拒（GUI-6 段C——D24/add 面）：子数 ≥ cols×rows
        // 再 add = BadParent（「父位不容再子」族；AST 面 GridNotFit 同
        // 律）。父零维 = 状态漂移（add/set_props 两面已拦新值）——
        // NodeBad loud 防静默错格。
        if let Some(Props::Grid(g)) = self.nodes[pidx].as_ref().map(|n| &n.props) {
            if g.cols == 0 || g.rows == 0 {
                return Err(UiError::NodeBad);
            }
            let cap = g.cols as u32 * g.rows as u32;
            let mut cnt = 0u32;
            let mut cur = self.nodes[pidx].as_ref().map(|n| n.first_child).unwrap_or(NONE);
            let mut hops = 0usize;
            while cur != NONE && hops <= N {
                hops += 1;
                match self.nodes.get(cur as usize) {
                    Some(Some(c)) if c.alive => {
                        cnt += 1;
                        cur = c.next_sib;
                    }
                    _ => break,
                }
            }
            if cnt >= cap {
                return Err(UiError::BadParent);
            }
        }
        // D29 arena 树深帽：新节点深度 = 父链节点数 + 1（根 = 深度 1）
        // ——超 TREE_DEPTH_MAX 拒（递归面 measure/place/cull/emit 未迭
        // 代化，深链穿 32KB guest 栈）。链走查带环防御（hops 帽 = N）。
        let mut chain: u32 = 0;
        let mut cur = pidx as u32;
        let mut hops = 0usize;
        while hops <= N {
            hops += 1;
            let Some(n) = self.nodes.get(cur as usize).and_then(|o| o.as_ref()) else {
                break; // 链断（结构异常）：以已计深度为准保守放行
            };
            chain += 1;
            if n.parent == NONE {
                break;
            }
            cur = n.parent;
        }
        if chain.saturating_add(1) > TREE_DEPTH_MAX {
            return Err(UiError::NodeBad); // 超深 loud（§6 UiError 族无深帽变体——NodeBad 兼任）
        }
        let Some(idx) = self.alloc_slot() else { return Err(UiError::NodeFull) };
        let gen = self.gens[idx];
        self.nodes[idx] = Some(Node {
            gen,
            alive: true,
            fill_w: false,
            kind: spec.kind,
                        key: spec.key,
            props: spec.props,
            parent: pidx as u32,
            first_child: NONE,
            next_sib: NONE,
            prev_sib: NONE,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            meas_w: 0,
            meas_h: 0,
            layout_dirty: true,
            paint_dirty: true,
            ox: 0,
            oy: 0,
            shadow_blur: 0,
        });
        self.node_faces[idx] = metrics::FACE_INHERIT;
        self.link_child(pidx, idx as u32);
        // 容器重排 + 既有兄弟位移面 damage（超集覆盖——正确性优先）。
        let pr = self.abs_rect_of(pidx);
        self.damage_rect(pr);
        self.mark_ancestors_dirty(idx as u32);
        Ok(pack_id(idx, gen))
    }

    /// G3 刀 3：把 `node` 连子树一起挂到 `new_parent` 尾部——节点身份（`NodeId`/gen/key）、
    /// 子树、动画槽位全保留，只换父链。跨屏拖拽的底：窗口从面板 a 容器拖到 b 容器，
    /// 不重建节点、不丢动画、不丢 a11y。
    ///
    /// 拒：`node` 是 root、`new_parent == node`、`new_parent` 是 `node` 的后代（成环——沿
    /// new_parent 的 parent 链上溯碰 node 即拒）。同父幂等 OK（移到尾部——Z 序最后 = 最上）。
    /// damage：旧父绝对矩形 + 新父绝对矩形；`layout_dirty` 向新旧两条祖先链。
    /// 容器白名单不重查——`link_child` 不查 kind，非容器当父的后果由下次 `layout` 的
    /// 容器 match 兜（它 never 产合法 rect）；若要严格复用 `add` 的白名单，另开 `check_parent`。
    pub fn reparent(&mut self, node: NodeId, new_parent: NodeId) -> Result<(), UiError> {
        let idx = self.slot_of(node)? as usize;
        let npidx = self.slot_of(new_parent)? as usize;
        if idx as u32 == self.root_slot || npidx == idx {
            return Err(UiError::BadParent);
        }
        let mut cur = self.nodes[npidx].as_ref().map(|n| n.parent).unwrap_or(NONE);
        while cur != NONE {
            if cur == idx as u32 {
                return Err(UiError::BadParent);
            }
            cur = self.nodes[cur as usize].as_ref().map(|n| n.parent).unwrap_or(NONE);
        }
        // 挂入约束与 `add` 同源（此前 reparent 绕过：第二个节点可移进已满的 1×1 Grid——下次
        // layout 撞 debug_assert；也可把子树挂到 TREE_DEPTH_MAX 之下）。
        if let Some(Props::Grid(g)) = self.nodes[npidx].as_ref().map(|n| &n.props) {
            let cap = u32::from(g.cols) * u32::from(g.rows);
            let mut cnt = 0u32;
            let mut cur = self.nodes[npidx].as_ref().map(|n| n.first_child).unwrap_or(NONE);
            let mut hops = 0usize;
            while cur != NONE && hops <= N {
                hops += 1;
                match self.nodes.get(cur as usize) {
                    Some(Some(c)) if c.alive => {
                        cnt += 1;
                        cur = c.next_sib;
                    }
                    _ => break,
                }
            }
            if cap == 0 || cnt >= cap {
                return Err(UiError::BadParent);
            }
        }
        let subtree_h = subtree_height(&self.nodes, idx as u32, 1, &mut (N + 1));
        let mut chain = 0u32;
        let mut cur = npidx as u32;
        let mut hops = 0usize;
        while hops <= N {
            hops += 1;
            let Some(n) = self.nodes.get(cur as usize).and_then(|o| o.as_ref()) else {
                break; // 链断（结构异常）：以已计深度为准保守放行
            };
            chain += 1;
            if n.parent == NONE {
                break;
            }
            cur = n.parent;
        }
        if chain.saturating_add(subtree_h) > TREE_DEPTH_MAX {
            return Err(UiError::NodeBad); // 超深 loud（同 add：NodeBad 兼任）
        }
        let old_parent = self.nodes[idx].as_ref().map(|n| n.parent).unwrap_or(NONE);
        self.damage_rect(self.abs_rect_of(idx));
        if old_parent != NONE {
            self.damage_rect(self.abs_rect_of(old_parent as usize));
            self.mark_ancestors_dirty(old_parent);
        }
        self.unlink(idx);
        if let Some(n) = self.nodes[idx].as_mut() {
            n.parent = npidx as u32;
            n.prev_sib = NONE;
            n.next_sib = NONE;
            n.layout_dirty = true;
            n.paint_dirty = true;
        }
        self.link_child(npidx, idx as u32);
        self.damage_rect(self.abs_rect_of(npidx));
        self.mark_ancestors_dirty(idx as u32);
        Ok(())
    }

    pub fn remove(&mut self, node: NodeId) -> Result<(), UiError> {
        // 根守卫：根节点不移除，回 `BadParent`、树分毫不动。根一走整棵树连根丢
        // （root_slot 置空、其后 add/layout 全是 NodeBad/NoRoot），而最常踩的形是
        // 调用方拿 `root()` 当「无外部可造的占位 NodeId」放进数组、再对数组逐个
        // remove——第一下就把树连根拆了，第二下起全是 NodeBad（MMS 初建即此雷）。
        // 要清场就逐个移除根的子节点，根留着。
        let idx = self.slot_of(node)? as usize;
        if idx as u32 == self.root_slot {
            return Err(UiError::BadParent);
        }
        // 连子树；先收旧绝对界进 damage 再整族释放（§3.1）。
        let mut list = [NONE; N];
        list[0] = idx as u32;
        let mut cnt = 1usize;
        let fc = self.nodes[idx].as_ref().map(|n| n.first_child).unwrap_or(NONE);
        self.collect_sibs(fc, &mut list, &mut cnt);
        let parent = self.nodes[idx].as_ref().map(|n| n.parent).unwrap_or(NONE);
        let mut i = 0usize;
        while i < cnt {
            let s = list[i] as usize;
            let r = self.abs_rect_of(s);
            self.damage_rect(r);
            i += 1;
        }
        if parent != NONE {
            let pr = self.abs_rect_of(parent as usize);
            self.damage_rect(pr);
        }
        self.unlink(idx);
        for &s in &list[..cnt] {
            let slot = s as usize;
            if let Some(n) = &self.nodes[slot] {
                self.deps.unbind_node(pack_id(slot, n.gen));
            }
            self.free_slot(slot);
        }
        if parent != NONE {
            self.mark_ancestors_dirty(parent);
        }
        // 代数已经推进。统一按活性保序压实，避免每一项再线性搜索整棵被删子树。
        self.prune_interaction();
        let live = |id| live_slot(&self.nodes, id).is_ok();
        self.hit_transparent_n = interaction::compact(&mut self.hit_transparent[..self.hit_transparent_n], |id| live(*id));
        self.opacity_n = interaction::compact(&mut self.opacity[..self.opacity_n], |e| live(e.0));
        self.bleed_n = interaction::compact(&mut self.bleed[..self.bleed_n], |id| live(*id));
        self.flex_map_n = interaction::compact(&mut self.flex_map[..self.flex_map_n], |e| live(e.0));
        if let Some(sc) = self.paint_scope {
            if sc.touches_any(&list[..cnt]) {
                self.paint_scope = None;
            }
        }
        Ok(())
    }

    /// S7 单源分派（§5/D2——B 面，cfg s7）：mask=0 零操作直返；GEOM 位
    /// → 节点重排脏 + 旧界与父链各界 damage（经 dmg_clip_add 交
    /// viewport——D17 单源）；PAINT 位 → paint 脏保位 + 本界 damage。
    ///
    /// 与 §5 伪码的一处有据差异（§11-6 钦定钉板反推）：**不预标脏祖
    /// 先**——上行传播改由 D4 截断承担（measure 返 changed：内在不变
    /// 的祖先不重测/不重摆）；父链在此只读收集 damage。预标脏即全测，
    /// 「孙 GEOM 变、中间聚合内在吸收 → 顶层 measured==0」不可能成立。
    #[cfg(feature = "s7")]
    fn apply_change(&mut self, idx: usize, mask: mask::ChangeMask) {
        if mask.is_empty() {
            return; // D2：mask=0 零操作（同 props/同文直返）
        }
        if mask.intersects(mask::ChangeMask::GEOM) {
            let old_r = self.abs_rect_of(idx);
            self.damage_rect(old_r); // 旧界
            let mut p = self.nodes.get(idx).and_then(|o| o.as_ref()).map(|n| n.parent).unwrap_or(NONE);
            let mut hops = 0usize;
            while p != NONE && hops <= N {
                let pr = self.abs_rect_of(p as usize);
                self.damage_rect(pr); // 父链各界（只读收集——不标脏，见函数注）
                p = self.nodes.get(p as usize).and_then(|o| o.as_ref()).map(|n| n.parent).unwrap_or(NONE);
                hops += 1;
            }
            if let Some(n) = self.nodes.get_mut(idx).and_then(|o| o.as_mut()) {
                n.layout_dirty = true;
                n.paint_dirty = true;
            }
        }
        if mask.intersects(mask::ChangeMask::PAINT) {
            if let Some(n) = self.nodes.get_mut(idx).and_then(|o| o.as_mut()) {
                n.paint_dirty = true; // 保位（v1 写侧簿记——§1.2 保持不消费）
            }
            let r = self.abs_rect_of(idx);
            self.damage_rect(r); // 纯绘：同界重绘
        }
    }

    /// 内在宽比对的核（B 面；`set_text` / `set_props` 两漏斗共用）：`em` 非 0 走连续
    /// 像素量宽，0 走档位量宽——与布局量宽同一条分叉。比例供件下等长不蕴含等宽
    /// （"ii" 18 ≠ "WW" 60）：等宽才是纯 PAINT；等宽供件下两侧恒等，判据退化为 v1 行为。
    #[cfg(feature = "s7")]
    fn same_intrinsic_width(&self, em: u16, tier: u8, face: u8, a: &[u8], b: &[u8]) -> bool {
        let tm = self.metrics();
        if em > 0 {
            if face != metrics::FACE_INHERIT {
                tm.measure_px_face(a, em, u16::from(face)) == tm.measure_px_face(b, em, u16::from(face))
            } else {
                tm.measure_px(a, em) == tm.measure_px(b, em)
            }
        } else if face != metrics::FACE_INHERIT {
            tm.measure_face(a, tier, u16::from(face)) == tm.measure_face(b, tier, u16::from(face))
        } else {
            tm.measure(a, tier) == tm.measure(b, tier)
        }
    }

    /// Text 等长换文的内在宽比对：em 取「连续像素字号 × 全局字号比例」，0 = 仍走
    /// `scale` 档位。
    #[cfg(feature = "s7")]
    fn text_same_intrinsic_width(&self, scale: FontSize, px_size: u16, face: u8, a: &[u8], b: &[u8]) -> bool {
        let em = text_px_scaled(scale, px_size, self.font_scale);
        self.same_intrinsic_width(em, crate::desc::scale_to_u8(scale), face, a, b)
    }

    /// 带标签件（Chip）等长换文的内在宽比对：em 与行框取 [`label_text_em`]——标签的
    /// 量宽、行框与落笔同吃这一份；整数密度默认比例下 em = 0，走 [`label_tier`] 档位。
    #[cfg(feature = "s7")]
    fn label_same_intrinsic_width(&self, a: &[u8], b: &[u8]) -> bool {
        self.same_intrinsic_width(
            label_text_em(self.density, self.font_scale).em,
            label_tier(self.density),
            metrics::FACE_INHERIT,
            a,
            b,
        )
    }

    pub fn set_props(&mut self, node: NodeId, props: desc::Props) -> Result<(), UiError> {
        // 几何变→重排脏+damage 新旧界；纯色变→paint 脏（§6 注记）。
        let idx = self.slot_of(node)? as usize;
        // kind 失配拒面（set_text 同型）：冻结 UiError 族无 kind 失配变体——NodeBad 兼任 loud；
        // Stack/Spacer 建树后不开放 set_props（align 不改；Spacer 权重换就删了重建）。
        let kind_ok = self.nodes[idx].as_ref().is_some_and(|n| {
            !matches!(n.kind, ViewKind::Stack | ViewKind::Spacer)
                && kind_matches_props(n.kind, &props)
        });
        if !kind_ok {
            return Err(UiError::NodeBad);
        }
        // Grid props 先验（§4.2 拒面 set_props 侧——三面齐律）：零维 /
        // 缩格不容现有子 → NodeBad（先验后写，状态保持——kind 失配测
        // 同型纪律）。
        if let Props::Grid(g) = &props {
            if g.cols == 0 || g.rows == 0 {
                return Err(UiError::NodeBad);
            }
            let mut cnt = 0u32;
            let mut cur = self.nodes[idx].as_ref().map(|n| n.first_child).unwrap_or(NONE);
            let mut hops = 0usize;
            while cur != NONE && hops <= N {
                hops += 1;
                match self.nodes.get(cur as usize) {
                    Some(Some(c)) if c.alive => {
                        cnt += 1;
                        cur = c.next_sib;
                    }
                    _ => break,
                }
            }
            if (g.cols as u32 * g.rows as u32) < cnt {
                return Err(UiError::NodeBad);
            }
        }
        // 组件值域先验（Phase 2 两批）：Slider/Progress permille 域、
        // Step 刻度域、Seg 段域——add 面同律（widget_value_ok 单源）；
        // 违者 NodeBad loud。
        if !widget_value_ok(&props) {
            return Err(UiError::NodeBad);
        }
        let Some(old) = self.nodes[idx].as_ref().map(|n| n.props) else { return Err(UiError::NodeBad) };
        // B 面（S7 段E）：props_diff 位映射（§5 表单源）→ apply_change
        // 单源分派（GEOM/PAINT/mask=0 三路——D2）；A 面现状体下方
        // cfg(not) 块逐字保持（§10：同文/同 props 的现状浪费保留）。
        #[cfg(feature = "s7")]
        {
            let mut m = mask::props_diff(&old, &props);
            if let (Props::Text(a), Props::Text(b)) = (&old, &props) {
                let face = self.node_faces[idx];
                // 等长换文（D3 同型）：props_diff 只看字节长度，把等长判成纯
                // PAINT——前提是度量等宽。比例供件下等长不等宽，宽变即内在变，
                // 补 W|H 走重排；漏了就是不重测：界滞留旧宽、兄弟不让位，而
                // 字形已画到新宽。掩码无几何位 = 长度、字号档都没变；比宽用的
                // em 与布局量宽同一份。
                if a.text.as_bytes() != b.text.as_bytes()
                    && !m.intersects(mask::ChangeMask::GEOM)
                    && !self.text_same_intrinsic_width(a.style.scale, a.style.px_size, face, a.text.as_bytes(), b.text.as_bytes())
                {
                    m = m.union(mask::ChangeMask::W).union(mask::ChangeMask::H);
                }
            }
            // Chip 的标签同律：标签是胶囊的内在宽，等长换文在 props_diff 里只记 TEXT
            // ——比宽走标签自己的量宽路，不等宽同样补 W|H。
            if let (Props::Chip(a), Props::Chip(b)) = (&old, &props) {
                if a.label.as_bytes() != b.label.as_bytes()
                    && !m.intersects(mask::ChangeMask::GEOM)
                    && !self.label_same_intrinsic_width(a.label.as_bytes(), b.label.as_bytes())
                {
                    m = m.union(mask::ChangeMask::W).union(mask::ChangeMask::H);
                }
            }
            if let Some(n) = self.nodes[idx].as_mut() {
                n.props = props;
            }
            self.apply_change(idx, m);
            Ok(())
        }
        #[cfg(not(feature = "s7"))]
        {
            let geom_same = props_geom_equal(&old, &props);
            let old_r = self.abs_rect_of(idx);
            if let Some(n) = self.nodes[idx].as_mut() {
                n.props = props;
                n.paint_dirty = true;
            }
            if geom_same {
                self.damage_rect(old_r); // 纯着色：同界重绘
            } else {
                self.damage_rect(old_r); // 旧界
                let p = self.nodes[idx].as_ref().map(|n| n.parent).unwrap_or(NONE);
                if p != NONE {
                    let pr = self.abs_rect_of(p as usize);
                    self.damage_rect(pr); // 兄弟位移面（新界由 layout 收）
                    self.mark_ancestors_dirty(p);
                }
                if let Some(n) = self.nodes[idx].as_mut() {
                    n.layout_dirty = true;
                }
            }
            Ok(())
        }
    }

    pub fn set_text(&mut self, node: NodeId, bytes: &[u8]) -> Result<(), UiError> {
        let idx = self.slot_of(node)? as usize;
        let buf = desc::TextBuf::new(bytes)?;
        // 冻结 UiError 族无 kind 失配变体——NodeBad 兼任 wrong-kind loud。
        let is_text = matches!(
            self.nodes[idx].as_ref().map(|n| (&n.kind, &n.props)),
            Some((ViewKind::Text, Props::Text(_)))
        );
        if !is_text {
            return Err(UiError::NodeBad);
        }
        // B 面（S7 段E）：D3 三态（§11 术语）——同文（字节相等）→ 零操
        // 作直返；等长换文（len 与 scale 均同；set_text 面恒同 scale）
        // → TEXT|BG 纯 PAINT；变长 → TEXT|BG|W|H（内在变 = GEOM 追加）
        // → apply_change 单源分派。A 面现状体下方 cfg(not) 块逐字保持
        // （无旧值比较——同文全量 relayout 浪费保留，§10 诚实基线）。
        // 比例供件改造（痛点⑥ 03 号 §1.2-4 架构注记收口）：等长不再
        // 蕴含等宽（"iii"≠"WWW"）——等长分支经度量缝比对内在宽，等宽才
        // 走纯 PAINT；Monospace/三档点阵下等长 ⇒ 宽恒等（advance 缺省 =
        // cell_w），判据退化为 v1 行为零漂移（R2-8 钉板不松）。
        #[cfg(feature = "s7")]
        {
            let face = self.node_faces[idx];
            let old = match self.nodes[idx].as_ref().map(|n| &n.props) {
                Some(Props::Text(tp)) => (tp.text, tp.style.scale, tp.style.px_size, face),
                _ => return Err(UiError::NodeBad), // unreachable（is_text 已验）——loud 防御
            };
            let m = if old.0.as_bytes() == buf.as_bytes() {
                mask::ChangeMask::NONE // 同文：零操作（D2）
            } else if old.0.len == buf.len {
                // 等长换文：内在宽比对（比例供件下等长可不等宽——宽变
                // 即 GEOM 追加重测；等宽供件下恒等 = v1 纯 PAINT 原状）。
                // 比对单源 [`Self::text_same_intrinsic_width`]（set_props 同用）。
                if self.text_same_intrinsic_width(old.1, old.2, old.3, old.0.as_bytes(), buf.as_bytes()) {
                    mask::ChangeMask::TEXT.union(mask::ChangeMask::BG) // 等长等宽：纯 PAINT
                } else {
                    mask::ChangeMask::TEXT
                        .union(mask::ChangeMask::BG)
                        .union(mask::ChangeMask::W)
                        .union(mask::ChangeMask::H) // 等长不等宽：内在变 → GEOM
                }
            } else {
                mask::ChangeMask::TEXT
                    .union(mask::ChangeMask::BG)
                    .union(mask::ChangeMask::W)
                    .union(mask::ChangeMask::H) // 变长：内在变 → GEOM 追加
            };
            if !m.is_empty() {
                if let Some(n) = self.nodes[idx].as_mut() {
                    if let Props::Text(tp) = &mut n.props {
                        tp.text = buf;
                    }
                }
                self.apply_change(idx, m);
            }
            Ok(())
        }
        #[cfg(not(feature = "s7"))]
        {
            let old_r = self.abs_rect_of(idx);
            self.damage_rect(old_r); // 旧界（内在尺寸变）
            let p = self.nodes[idx].as_ref().map(|n| n.parent).unwrap_or(NONE);
            if p != NONE {
                let pr = self.abs_rect_of(p as usize);
                self.damage_rect(pr);
                self.mark_ancestors_dirty(p);
            }
            if let Some(n) = self.nodes[idx].as_mut() {
                if let Props::Text(tp) = &mut n.props {
                    tp.text = buf;
                }
                n.layout_dirty = true;
            }
            Ok(())
        }
    }

    pub fn invalidate(&mut self, node: NodeId) -> Result<(), UiError> {
        // 视图级重绘（old+new 界进 damage——bounds 含 ox/oy，当前界即两者锚）。
        let idx = self.slot_of(node)? as usize;
        let r = self.abs_rect_of(idx);
        let blur = self.nodes[idx].as_ref().map_or(0, |n| n.shadow_blur);
        self.damage_rect(anim::visual_rect(r, blur));
        if let Some(n) = self.nodes[idx].as_mut() {
            n.paint_dirty = true;
        }
        Ok(())
    }

    /// 显式矩形标脏（供宿主带内帧重画满宽带区，如从切换器切入非铺到边应用时恢复被压暗的两条带）。
    pub fn invalidate_rect(&mut self, r: damage::RectI) {
        self.damage_rect(r);
    }

    /// 同一帧一次提交最多 16 条绝对偏移。先验证全部代际，任一无效返回
    /// NodeBad，超长返回 NodeFull，失败不改偏移和损伤。重复句柄最后一条生效。
    /// 返回实际修改的节点数。只记录整批提交前后的子树范围，不提交中间位置。
    pub fn set_offsets(&mut self, changes: &[(NodeId, i32, i32)]) -> Result<usize, UiError> {
        const MAX: usize = 16;
        if changes.len() > MAX { return Err(UiError::NodeFull); }
        let mut slots = [0usize; MAX];
        let mut changed = 0u16;
        for (i, &(id, x, y)) in changes.iter().enumerate() {
            let slot = self.slot_of(id)?;
            slots[i] = slot;
            if changes[i+1..].iter().any(|entry| entry.0 == id) { continue; }
            if self.nodes[slot].as_ref().is_some_and(|n| (n.ox, n.oy) != (x, y)) {
                changed |= 1 << i;
            }
        }
        if changed == 0 { return Ok(0); }
        // 被覆盖位：批次中存在严格祖先也在变化集里。祖先的子树包络已含
        // 本节点，单独再算一遍只是重复遍历同一棵子树；写偏移仍须执行。
        let mut covered = 0u16;
        let mut probe = changed;
        while probe != 0 {
            let i = probe.trailing_zeros() as usize;
            probe &= probe - 1;
            let mut cur = self.nodes[slots[i]].as_ref().map(|n| n.parent);
            let mut hops = 0;
            while let Some(p) = cur {
                if p == NONE { break; }
                hops += 1;
                if hops > self.nodes.len() { break; }
                let mut j = changed;
                let mut hit = false;
                while j != 0 {
                    let k = j.trailing_zeros() as usize;
                    j &= j - 1;
                    if k != i && slots[k] == p as usize { hit = true; break; }
                }
                if hit { covered |= 1 << i; break; }
                cur = self.nodes[p as usize].as_ref().map(|n| n.parent);
            }
        }
        let damage_set = changed & !covered;
        // 所有旧界必须在首个写入前读取；父子同时移动也不会产生虚假的途经区域。
        let mut before = [damage::RectI::new(0, 0, 0, 0); MAX];
        let mut mask = damage_set;
        while mask != 0 {
            let i = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            before[i] = anim::subtree_abs_rect(&self.nodes, slots[i], 0);
        }
        mask = changed;
        while mask != 0 {
            let i = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            if let Some(node) = self.nodes[slots[i]].as_mut() {
                (_, node.ox, node.oy) = changes[i];
                node.paint_dirty = true;
            }
        }
        mask = damage_set;
        while mask != 0 {
            let i = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let after = anim::subtree_abs_rect(&self.nodes, slots[i], 0);
            self.damage_rect(before[i].envelope(&after));
        }
        Ok(changed.count_ones() as usize)
    }

    /// offset 公开面（GUI-6 D31）：内部走 anim Transform 同路径——直写
    /// ox/oy 不重排 + 新旧**子树包络** damage（经 D17 clip helper 收口）
    /// ——SwipePager 跟手与 app 直控共用，无第三套 dirty 语义。
    pub fn set_offset(&mut self, node: NodeId, ox: i32, oy: i32) -> Result<(), UiError> {
        let idx = self.slot_of(node)? as usize;
        // 起拍、慢速尾段、重复触摸采样可能落在同一个像素；其它来源的脏区保持不变。
        if self.nodes[idx].as_ref().is_some_and(|n| (n.ox, n.oy) == (ox, oy)) {
            return Ok(());
        }
        let before = anim::subtree_abs_rect(&self.nodes, idx, 0);
        if let Some(n) = self.nodes[idx].as_mut() {
            n.ox = ox;
            n.oy = oy;
            n.paint_dirty = true;
        }
        let after = anim::subtree_abs_rect(&self.nodes, idx, 0);
        self.damage_rect(before.envelope(&after));
        Ok(())
    }

    // —— a11y 运行期 API（GUI-6 D12 段D 生命周期②③——§7.1 D12 三面：apply 落表（段B）+ 本运行期面 + remove 连带清（上文）） ——

    /// a11y 条目登记（D12）：`node` 须活（slot_of 拒悬空/坏槽）；同节点
    /// 重复 set = 原槽覆写（in-place 更新，不占新槽）；表满 32 →
    /// [`UiError::NodeFull`] loud（D30 容量族——侧表满兼任「Ui 容量域满」）。
    /// 标签 > `TEXT_INLINE` → `TextTooLong` loud。
    pub fn set_a11y(&mut self, node: NodeId, role: u8, label: &[u8]) -> Result<(), UiError> {
        self.slot_of(node)?;
        interaction::upsert(&mut self.a11y, node, role, label)
    }

    /// a11y 条目摘除（D12）：命中返 true；未登记/已摘返 false（幂等面）。
    pub fn take_a11y(&mut self, node: NodeId) -> bool {
        if let Some(e) = self.a11y.iter_mut().find(|e| e.as_ref().is_some_and(|e| e.node == node)) {
            *e = None;
            true
        } else {
            false
        }
    }

    /// a11y 活条目迭代（D12）：**活性过滤**——条目节点已死/代数不匹配的
    /// 残项跳过不吐（remove 连带清为尽力面，本过滤为发射面前卫：读侧
    /// 永不见悬空 id）。
    pub fn a11y_iter(&self) -> impl Iterator<Item = &A11yEntry> {
        self.a11y
            .iter()
            .filter_map(|e| e.as_ref())
            .filter(|e| self.slot_of(e.node).is_ok())
    }

    /// 导出保留树前序布局快照（供 AI 测试 / `berry inspect` 确定性对拍）。
    pub fn dump_layout(&self, out: &mut [diagnostic::LayoutDumpEntry]) -> Result<usize, UiError> {
        diagnostic::layout(&self.nodes, self.root_slot, out)
    }

    /// 批量命中探针快照（复用 `hit::node_at` 单源判定）。
    pub fn dump_hits(
        &self,
        points: &[(u32, u32)],
        out: &mut [diagnostic::HitDumpEntry],
    ) -> Result<usize, UiError> {
        let len = diagnostic::hit_test(&self.nodes, self.root_slot, points, out)?;
        for entry in &mut out[..len] {
            if !self.accepts_display_point(entry.x, entry.y) {
                entry.node = None;
                entry.kind = None;
                entry.bounds = None;
            }
        }
        Ok(len)
    }

    /// 按需导出调用方缓冲装得下的 52B P0 记录，不额外分配。
    /// 所选标签超出 P0 上限或不是 UTF-8 时拒绝，保持 `out` 原值。
    pub fn dump_a11y_regions(&self, out: &mut [sem::A11yRegion]) -> Result<usize, UiError> {
        for entry in self.a11y_iter().take(out.len()) {
            let label = entry.label.as_bytes();
            if label.len() > sem::A11Y_LABEL_MAX {
                return Err(UiError::TextTooLong { len: label.len() });
            }
            if core::str::from_utf8(label).is_err() {
                return Err(UiError::NodeBad);
            }
        }
        let mut written = 0usize;
        for entry in self.a11y_iter() {
            if written >= out.len() {
                break;
            }
            let Ok(slot) = self.slot_of(entry.node) else {
                continue;
            };
            let Some(node) = self.nodes[slot as usize].as_ref() else {
                continue;
            };
            let mut abs_x = 0i32;
            let mut abs_y = 0i32;
            let mut cur = slot as u32;
            let mut hops = 0usize;
            while let Some(Some(walk)) = self.nodes.get(cur as usize).map(|o| o.as_ref()) {
                abs_x = abs_x.saturating_add(walk.x).saturating_add(walk.ox);
                abs_y = abs_y.saturating_add(walk.y).saturating_add(walk.oy);
                if walk.parent == NONE || hops > N {
                    break;
                }
                cur = walk.parent;
                hops += 1;
            }
            let parent_id = if node.parent != NONE {
                self.nodes
                    .get(node.parent as usize)
                    .and_then(|o| o.as_ref())
                    .map_or(0, |p| ((p.gen as u32) << 16) | (node.parent & 0xFFFF))
            } else {
                0
            };
            let w = node.w.clamp(1, u16::MAX as i32) as u16;
            let h = node.h.clamp(1, u16::MAX as i32) as u16;
            let mut label = [0u8; sem::A11Y_LABEL_MAX];
            let src = entry.label.as_bytes();
            let copy_len = src.len();
            label[..copy_len].copy_from_slice(src);
            let role = entry.role.min(sem::A11Y_ROLE_GAME_REGION);
            out[written] = sem::A11yRegion {
                node_id: entry.node.0.max(1),
                parent_id,
                x: abs_x.clamp(0, u16::MAX as i32) as u16,
                y: abs_y.clamp(0, u16::MAX as i32) as u16,
                w,
                h,
                role,
                actions: sem::A11Y_ACTION_ACTIVATE,
                state: sem::A11Y_STATE_VISIBLE,
                label_len: copy_len as u8,
                label,
            };
            written += 1;
        }
        Ok(written)
    }

    /// 按需编码当前全部活语义条目，返回有效字节数。
    /// `scratch` 与 `out` 由调用方提供；失败时 `out` 不变。容量不足时不截断。
    /// 此入口只导出静态快照，不传输数据、不派发输入、也不保证帧已呈现。
    pub fn dump_a11y_snapshot(
        &self,
        scratch: &mut [sem::A11yRegion],
        out: &mut [u8],
    ) -> Result<usize, sem::SnapshotError> {
        let records = self.a11y_iter().count();
        let bytes = records * sem::A11Y_REGION_LEN;
        if scratch.len() < records || out.len() < bytes {
            return Err(sem::SnapshotError::Capacity { records, bytes });
        }
        let count = self
            .dump_a11y_regions(&mut scratch[..records])
            .map_err(sem::SnapshotError::Projection)?;
        if count != records {
            return Err(sem::SnapshotError::InvalidRecord);
        }
        sem::encode_snapshot(out, &scratch[..count]).ok_or(sem::SnapshotError::InvalidRecord)
    }

    // —— press_map 声明式 pressed 短路径（GUI-6 D18——§7.1） ——

    /// pressed 视觉映射登记（D18）：`entries` = `(trigger, visual)` 对；
    /// **整表替换**语义（幂等重建面）。帽 [`PRESS_MAP_MAX`] = 16，超 →
    /// [`UiError::NodeFull`] loud（D30 容量族单源——§6 冻结注释「帽 16，
    /// 超 = NodeFull」；冻结 UiError 族无侧表变体，NodeFull 兼任）。
    /// trigger/visual 均须活节点；visual 须 Rect/Text（bg 承载面）——违
    /// 者 `NodeBad` loud（先验后写，半落拒绝不污染现表）。
    pub fn set_press_map(&mut self, entries: &[(NodeId, NodeId)]) -> Result<(), UiError> {
        if entries.len() > PRESS_MAP_MAX {
            return Err(UiError::NodeFull);
        }
        // 先验后写：全对子过验再落表（任一拒 = 原表原样）。
        for &(trig, vis) in entries {
            self.slot_of(trig)?;
            let idx = self.slot_of(vis)? as usize;
            let visual_ok = matches!(
                self.nodes[idx].as_ref().map(|n| n.kind),
                // 波2 批 A：Button 入 visual 白名单——Filled 底的 press
                // 暗化走 PressedVis 查表（paint 面），saved_bg 换底臂
                // 对 Button 不动作（视觉单源在 paint，非 props）。
                Some(ViewKind::Rect)
                    | Some(ViewKind::Text)
                    | Some(ViewKind::Button)
                    | Some(ViewKind::Check)
                    | Some(ViewKind::Radio)
                    | Some(ViewKind::Tabs)
                    | Some(ViewKind::Seg)
                    | Some(ViewKind::Step)
            );
            if !visual_ok {
                return Err(UiError::NodeBad);
            }
        }
        // 先把旧表里仍在按压中的面还原，再整表替换（避免按住途中翻页/换表把旧面晾在按压底色上）。
        for i in 0..self.press_map_n {
            let e = self.press_map[i];
            if e.active {
                self.restore_press_visual(e.visual, e.saved_bg);
            }
        }
        for (i, &(trig, vis)) in entries.iter().enumerate() {
            // active=false 起步：登记面不预换底（Press 事件才换）；
            // saved_bg 于首次 Press 时记。
            self.press_map[i] = PressEntry {
                trigger: trig,
                visual: vis,
                saved_bg: None,
                active: false,
            };
        }
        self.press_map_n = entries.len();
        Ok(())
    }

    /// 还原一条已激活按压条目的视觉面（Rect/Text 写回 saved_bg；组件件标本界 damage 由
    /// 下一帧 paint 拾取）。visual 已死或 kind 已变时跳过。
    fn restore_press_visual(&mut self, vis: NodeId, saved: Option<u32>) {
        let Ok(idx) = self.slot_of(vis) else {
            return;
        };
        let new_props = match self.nodes[idx as usize].as_ref().map(|n| n.props) {
            Some(Props::Rect(mut rp)) => {
                rp.bg = unpack_color(saved.unwrap_or(PRESSED_BG));
                Props::Rect(rp)
            }
            Some(Props::Text(mut tp)) => {
                // None = 原透明底——还原 = 移除 bg
                tp.style.bg = saved.map(unpack_color);
                Props::Text(tp)
            }
            // 波2 批 A：组件件视觉在 paint（PressedVis）——还原只需标本界 damage。
            Some(Props::Button(_))
            | Some(Props::Check(_))
            | Some(Props::Radio(_))
            | Some(Props::Tabs(_))
            | Some(Props::Seg(_))
            | Some(Props::Step(_)) => {
                let r = self.abs_rect_of(idx as usize);
                self.damage_rect(r);
                return;
            }
            _ => return, // 登记后 kind 被换（异常）：跳过
        };
        let _ = self.set_props(vis, new_props);
    }

    /// pump 期 pressed 反应（D18）：Press → visual 换 [`PRESSED_BG`] 底
    /// （记原底色）；Release/Cancel → 还原（Text 透明底 = 移除 bg）。走
    /// 现状 `set_props` 语义（同帧 damage/dirty 生效——主线零依赖 B 面
    /// mask）。零闭包（ADR #52）：表驱动直查，无回调。
    fn press_react(&mut self, m: Msg) {
        match m {
            Msg::Press { node, .. } => {
                let Some(e) = Self::press_entry_of(&self.press_map[..self.press_map_n], node) else {
                    return;
                };
                if e.active {
                    return; // 二次 Press：保首 Press 的 saved_bg（还原链不断）
                }
                let vis = e.visual;
                let idx = match self.slot_of(vis) {
                    Ok(i) => i as usize,
                    Err(_) => return, // visual 已死：跳过（还原义务随节点消亡解除）
                };
                // 读现 bg → 记 saved_bg → 换 PRESSED_BG（set_props 同帧生效）。
                // 波2 批 A：组件件（Button 等）视觉单源在 paint（PressedVis
                // 查表换 ACCENT_PRESSED）——此处不换 props，只置 active +
                // 本界 damage（下一帧 paint 拾取暗化）。
                let is_widget = matches!(
                    self.nodes[idx].as_ref().map(|n| n.kind),
                    Some(ViewKind::Button)
                        | Some(ViewKind::Check)
                        | Some(ViewKind::Radio)
                        | Some(ViewKind::Tabs)
                        | Some(ViewKind::Seg)
                        | Some(ViewKind::Step)
                );
                if is_widget {
                    let r = self.abs_rect_of(idx);
                    self.damage_rect(r);
                    if let Some(e) = Self::press_entry_of_mut(
                        &mut self.press_map[..self.press_map_n],
                        node,
                    ) {
                        e.saved_bg = None;
                        e.active = true;
                    }
                    return;
                }
                let saved = match self.nodes[idx].as_ref().map(|n| n.props) {
                    Some(Props::Rect(rp)) => Some(pack_color(rp.bg)),
                    Some(Props::Text(tp)) => tp.style.bg.map(pack_color),
                    _ => return, // 登记后 kind 被换（异常）：跳过不动
                };
                let new_props = match self.nodes[idx].as_ref().map(|n| n.props) {
                    Some(Props::Rect(mut rp)) => {
                        rp.bg = unpack_color(PRESSED_BG);
                        Props::Rect(rp)
                    }
                    Some(Props::Text(mut tp)) => {
                        tp.style.bg = Some(unpack_color(PRESSED_BG));
                        Props::Text(tp)
                    }
                    _ => return,
                };
                if self.set_props(vis, new_props).is_ok() {
                    if let Some(e) = Self::press_entry_of_mut(
                        &mut self.press_map[..self.press_map_n],
                        node,
                    ) {
                        e.saved_bg = saved;
                        e.active = true;
                    }
                }
            }
            Msg::Release { node, .. } | Msg::Cancel { node } | Msg::DragStart { node, .. } => {
                let Some(e) = Self::press_entry_of(&self.press_map[..self.press_map_n], node)
                else {
                    return;
                };
                if !e.active {
                    return; // 未换底（登记后未 Press）：还原面无动作
                }
                if let Some(slot) = Self::press_entry_of_mut(
                    &mut self.press_map[..self.press_map_n],
                    node,
                ) {
                    slot.active = false;
                    slot.saved_bg = None;
                }
                self.restore_press_visual(e.visual, e.saved_bg);
            }
            Msg::Click { .. } | Msg::DragMove { .. }
            | Msg::DragEnd { .. } | Msg::DoubleClick { .. } | Msg::LongPress { .. } => {}
            // 双击/长按（总攻批 2）：按压视觉面无反应——DoubleClick/
            // LongPress 是附加语义（Click/Release 照产，还原链不断）。
        }
    }

    /// 表查（immutable 面）：首个 trigger 命中的条目副本。
    // —— 波2 批 D：输入焦点 + 文本内容面 ——

    /// 设置输入焦点（None = 清焦点）。目标须 Input/Edit（他 kind NodeBad
    /// loud——焦点域立法）；置焦同帧 damage 本界（焦点环视觉）。
    pub fn set_focus(&mut self, node: Option<NodeId>) -> Result<(), UiError> {
        match node {
            None => {
                if let Some(old) = self.focus {
                    if let Ok(i) = self.slot_of(old) {
                        self.damage_rect(self.abs_rect_of(i));
                    }
                }
                self.focus = None;
                Ok(())
            }
            Some(id) => {
                let idx = self.slot_of(id)? as usize;
                let ok = matches!(
                    self.nodes[idx].as_ref().map(|n| n.kind),
                    Some(ViewKind::Input) | Some(ViewKind::Edit)
                );
                if !ok {
                    return Err(UiError::NodeBad);
                }
                if let Some(old) = self.focus {
                    if old != id {
                        if let Ok(i) = self.slot_of(old) {
                            self.damage_rect(self.abs_rect_of(i));
                        }
                    }
                }
                // 换了焦点：新焦点自己的键序列从头收（别处收到一半的导航键序列不带进来）。
                if self.focus != Some(id) {
                    if let Some(k) = self.input_slot_of(id) {
                        if let Some(slot) = self.input_bufs[k].as_mut() {
                            slot.seq = text_edit::KeySeq::new();
                        }
                    }
                }
                self.focus = Some(id);
                self.damage_rect(self.abs_rect_of(idx));
                Ok(())
            }
        }
    }

    /// 当前焦点节点（无焦点 None）。
    pub fn focus(&self) -> Option<NodeId> {
        self.focus
    }

    /// 读取活树文本属性；非文本节点或失效节点返回 None。
    pub fn text_content(&self, node: NodeId) -> Option<&[u8]> {
        let idx = self.slot_of(node).ok()? as usize;
        match self.nodes[idx].as_ref().map(|n| &n.props) {
            Some(Props::Text(p)) => Some(p.text.as_bytes()),
            _ => None,
        }
    }

    /// 同一槽读取文本、光标与焦点；不物化空槽，不把静态文本冒充输入框。
    pub fn text_input_state(&self, node: NodeId) -> Option<TextInputState<'_>> {
        self.input_node(node).ok()?;
        let slot = self.input_bufs[self.input_slot_of(node)?].as_ref()?;
        Some(TextInputState {
            text: slot.text.as_bytes(),
            caret: slot.caret.into(),
            focused: self.focus() == Some(node),
        })
    }

    /// 读输入内容（侧表——props 只载约束）。没写过内容的输入框返回 None。
    pub fn input_text(&self, node: NodeId) -> Option<&[u8]> {
        let k = self.input_slot_of(node)?;
        Some(self.input_bufs[k].as_ref().map_or(&[], |s| s.text.as_bytes()))
    }

    /// 输入框的光标：文本里的字节偏移，落在码点边界上。没写过内容的输入框返回 None。
    pub fn input_caret(&self, node: NodeId) -> Option<usize> {
        let k = self.input_slot_of(node)?;
        Some(self.input_bufs[k].as_ref().map_or(0, |s| usize::from(s.caret)))
    }

    /// 输入内容侧表里这个节点的条目下标。
    fn input_slot_of(&self, node: NodeId) -> Option<usize> {
        self.input_bufs[..self.input_buf_n]
            .iter()
            .position(|s| s.as_ref().is_some_and(|s| s.node == node))
    }

    /// Input/Edit 节点的槽与字节数帽（别的 kind → NodeBad loud）。
    fn input_node(&self, node: NodeId) -> Result<(usize, u32), UiError> {
        let idx = self.slot_of(node)? as usize;
        match self.nodes[idx].as_ref().map(|n| &n.props) {
            Some(Props::Input(p)) => Ok((idx, p.max_len)),
            Some(Props::Edit(p)) => Ok((idx, p.max_len)),
            _ => Err(UiError::NodeBad),
        }
    }

    /// 侧表落一条（upsert）并记 damage。表满新键 → NodeFull loud。
    fn input_put(&mut self, idx: usize, slot: InputSlot) -> Result<(), UiError> {
        self.input_store(slot)?;
        let r = self.abs_rect_of(idx);
        self.damage_rect(r);
        Ok(())
    }

    /// 侧表落一条（upsert），不记 damage。表满新键 → NodeFull loud。
    fn input_store(&mut self, slot: InputSlot) -> Result<(), UiError> {
        match self.input_slot_of(slot.node) {
            Some(k) => self.input_bufs[k] = Some(slot),
            None => {
                if self.input_buf_n >= INPUT_TEXT_MAX {
                    return Err(UiError::NodeFull);
                }
                self.input_bufs[self.input_buf_n] = Some(slot);
                self.input_buf_n += 1;
            }
        }
        Ok(())
    }

    /// 写输入内容（侧表 upsert——add/update；max_len 域执法在此；光标落到内容尾，
    /// 键序列从头收）。非 Input/Edit kind → NodeBad loud；表满新键 → NodeFull loud。
    pub fn set_input_text(&mut self, node: NodeId, bytes: &[u8]) -> Result<(), UiError> {
        let (idx, max) = self.input_node(node)?;
        if bytes.len() as u32 > max || bytes.len() > TEXT_INLINE {
            return Err(UiError::NodeBad); // 帽越域 loud（max_len 与 TextBuf 内联帽取小）
        }
        let tb = desc::TextBuf::new(bytes)?;
        self.input_put(idx, InputSlot::new(node, tb))
    }

    /// 把输入框的光标挪到 `caret`（字节偏移）。落在码点中间就退到那个码点的开头，越界夹到
    /// 两头；没写过内容的输入框先落一条空的（光标只能在 0）。非 Input/Edit kind → NodeBad。
    pub fn set_input_caret(&mut self, node: NodeId, caret: usize) -> Result<(), UiError> {
        let (idx, _) = self.input_node(node)?;
        if self.input_slot_of(node).is_none() {
            let empty = desc::TextBuf::new(&[])?;
            self.input_put(idx, InputSlot::new(node, empty))?;
        }
        let k = self.input_slot_of(node).ok_or(UiError::NodeBad)?;
        let len = usize::from(self.input_bufs[k].as_ref().map_or(0, |s| s.text.len));
        let mut c = caret.min(len);
        {
            let slot = self.input_bufs[k].as_ref().ok_or(UiError::NodeBad)?;
            while c > 0 && c < len && (slot.text.bytes[c] & 0xC0) == 0x80 {
                c -= 1;
            }
        }
        let slot = self.input_bufs[k].as_mut().ok_or(UiError::NodeBad)?;
        if usize::from(slot.caret) != c {
            slot.caret = u8::try_from(c).map_err(|_| UiError::NodeBad)?;
            let r = self.abs_rect_of(idx);
            self.damage_rect(r);
        }
        Ok(())
    }

    /// 一个键落进焦点输入框。`code` 是键盘字节流里的一个字节（可打印的 ASCII、控制码、
    /// 导航键 ESC 序列的一节——见 [`text_edit`]）：可打印的字符插在光标处，退格、删除、
    /// 方向键、行首行尾、Ctrl 组合照常；约束取自属性（字节数帽、数字框、多行编辑框的
    /// 行数帽与只读位——只读的框什么键都不落）。回车在多行编辑框里换行，在单行输入框上返
    /// [`text_edit::KeyAct::Submitted`]、文本不动——应用决定提交什么。没有焦点输入框、
    /// 或这个键无事可做返 [`text_edit::KeyAct::Ignored`]。内容或光标变了时本界已记
    /// damage，调用方照常 `wake`。
    pub fn key_input(&mut self, code: u8, _ts_ns: u64) -> text_edit::KeyAct {
        let Some(f) = self.focus else {
            return text_edit::KeyAct::Ignored;
        };
        let Ok((idx, _)) = self.input_node(f) else {
            return text_edit::KeyAct::Ignored;
        };
        // 约束取自属性：单行输入框回车是提交；多行编辑框换行，认行数帽与只读位。
        let limits = match self.nodes[idx].as_ref().map(|n| &n.props) {
            Some(Props::Input(p)) => text_edit::Limits {
                cap: (p.max_len as usize).min(TEXT_INLINE),
                kind: p.input_kind,
                                max_lines: 1,
                readonly: false,
            },
            Some(Props::Edit(p)) => text_edit::Limits {
                cap: (p.max_len as usize).min(TEXT_INLINE),
                kind: desc::InputKind::Text,
                                max_lines: p.max_lines,
                readonly: p.readonly,
            },
            _ => return text_edit::KeyAct::Ignored,
        };
        let had = self.input_slot_of(f).is_some();
        let mut slot = match self.input_slot_of(f) {
            Some(k) => match self.input_bufs[k] {
                Some(slot) => slot,
                None => return text_edit::KeyAct::Ignored,
            },
            None => {
                let Ok(empty) = desc::TextBuf::new(&[]) else {
                    return text_edit::KeyAct::Ignored;
                };
                InputSlot::new(f, empty)
            }
        };
        let mut mid = false;
        let act = match slot.seq.push(code) {
            Some(key) => {
                let mut len = usize::from(slot.text.len);
                let mut caret = usize::from(slot.caret);
                let act = text_edit::edit(&mut slot.text.bytes, &mut len, &mut caret, limits, key);
                slot.text.len = u8::try_from(len).unwrap_or(u8::MAX);
                slot.caret = u8::try_from(caret).unwrap_or(u8::MAX);
                act
            }
            None => {
                // 序列的一节，还不到一个键。重组态要留在条目里（下几帧接着收）——没内容的
                // 输入框也在这一节落一条空的，不然下一节从头收，序列的最后一节会被当成字符。
                mid = true;
                text_edit::KeyAct::Ignored
            }
        };
        // 还没内容的输入框，头一个键是个整键又无事可做（方向键、退格之类）才不落条目。
        if had || mid || act == text_edit::KeyAct::Changed {
            if self.input_store(slot).is_err() {
                return text_edit::KeyAct::Ignored;
            }
            if act == text_edit::KeyAct::Changed {
                self.damage_rect(self.abs_rect_of(idx));
            }
        }
        act
    }

    /// 点一下输入框：光标落到离击点最近的字界上（每个字界的横坐标按落笔同一套量宽算；
    /// 密码框按星号算）。没写过内容的输入框光标本来就在 0，无事可做。
    fn place_input_caret(&mut self, node: NodeId, x: u32, y: u32) {
        let Ok((idx, _)) = self.input_node(node) else { return };
        let Some(k) = self.input_slot_of(node) else { return };
        // 多行 Edit：按 paint 记录的行几何选行（y），再在行内按 x 选字节。此前只传 x，
        // 点第二行左端会选中首行 0。没有几何记录（尚未绘过）时退回单行逻辑。
        if matches!(self.nodes[idx].as_ref().map(|n| &n.props), Some(Props::Edit(p)) if p.max_lines != 1) {
            let geo = self.edit_geo.iter().copied().flatten().find(|g| g.node == node);
            if let Some((_, s, e)) = geo.and_then(|g| g.row_at(y as i32)) {
                let zone_x = geo.map_or(0, |g| g.zone_x);
                let local = i32::try_from(x).unwrap_or(i32::MAX).saturating_sub(zone_x).max(0);
                let mut best = s;
                let mut best_d = i32::MAX;
                {
                    let Some(slot) = self.input_bufs[k].as_ref() else { return };
                    let text = slot.text.as_bytes();
                    let (s, e) = (s.min(text.len()), e.min(text.len()));
                    let mut i = s;
                    while i <= e {
                        let d = i32::try_from(self.label_text_width(&text[s..i])).unwrap_or(i32::MAX).saturating_sub(local).abs();
                        if d < best_d {
                            best_d = d;
                            best = i;
                        }
                        if i >= e {
                            break;
                        }
                        i = (i + text_edit::cp_step(text[i])).min(e);
                    }
                    best = best.min(text.len());
                }
                if let Some(slot) = self.input_bufs[k].as_mut() {
                    if usize::from(slot.caret) != best {
                        slot.caret = u8::try_from(best).unwrap_or(u8::MAX);
                        let _ = self.invalidate(node);
                    }
                }
                return;
            }
        }
        let password = matches!(self.nodes[idx].as_ref().map(|n| n.props), Some(Props::Input(p)) if p.input_kind == desc::InputKind::Password);
        let mask = [b'*'; TEXT_INLINE];
        let (shown, shown_caret, cp_offsets) = {
            let Some(slot) = self.input_bufs[k].as_ref() else { return };
            let text = slot.text.as_bytes();
            let caret = (usize::from(slot.caret)).min(text.len());
            if password {
                let mut stars = [0usize; TEXT_INLINE + 1]; // 第 i 个码点的字节偏移
                let mut i = 0;
                let mut n = 0;
                while i < text.len() {
                    stars[n] = i;
                    n += 1;
                    i += text_edit::cp_step(text[i]);
                }
                stars[n] = text.len();
                let sc = stars.iter().position(|&b| b == caret).unwrap_or(n);
                (&mask[..n], sc, stars)
            } else {
                (text, caret, [0usize; TEXT_INLINE + 1])
            }
        };
        let r = self.abs_rect_of(idx);
        // 区带留白与量宽档位跟 paint 落笔同源：左右各让 6×密度（paint `text_zone`），
        // 字宽按标签字号档（`label_tier`——密度 1 即 S8x16，老行为零漂移）。
        let dens = self.density;
        let (zone_x, zone_w) = (
            r.x.saturating_add(damage::u32_to_i32_sat(crate::vp(6, dens))),
            r.w.saturating_sub(damage::u32_to_i32_sat(crate::vp(12, dens))),
        );
        let room = zone_w.max(0);
        let w_all = i32::try_from(self.label_text_width(shown)).unwrap_or(i32::MAX);
        let w_caret = i32::try_from(self.label_text_width(&shown[..shown_caret])).unwrap_or(i32::MAX);
        // 视窗与落笔同一条规则（paint::text_line 同款 room = zone_w.max(0)）：光标之前的部分露出多少。
        let hidden = if w_all > room {
            (w_caret.saturating_sub(room)).clamp(0, w_all.saturating_sub(room))
        } else {
            0
        };
        let local = i32::try_from(x).unwrap_or(i32::MAX).saturating_sub(zone_x.saturating_sub(hidden));
        let mut best = 0usize;
        let mut best_d = i32::MAX;
        let mut i = 0usize;
        while i <= shown.len() {
            let d = (i32::try_from(self.label_text_width(&shown[..i])).unwrap_or(i32::MAX)).saturating_sub(local).abs();
            if d < best_d {
                best_d = d;
                best = i;
            }
            if i >= shown.len() {
                break;
            }
            i = (i + text_edit::cp_step(shown[i])).min(shown.len());
        }
        let to = if password { cp_offsets[best] } else { best };
        let Some(slot) = self.input_bufs[k].as_mut() else { return };
        if usize::from(slot.caret) != to {
            slot.caret = u8::try_from(to).unwrap_or(u8::MAX);
            let r = self.abs_rect_of(idx);
            self.damage_rect(r);
        }
    }

    /// 焦点在输入框上：软键盘该不该升起（宿主拿它置、撤 ime_wanted）。
    pub fn ime_wanted(&self) -> bool {
        self.focus.is_some()
    }

    /// 焦点槽值（paint 焦点环查表单源——None = u32::MAX）。
    fn focus_slot(&self) -> u32 {
        match self.focus {
            Some(id) => id.0 & 0xFFFF,
            None => u32::MAX,
        }
    }

    /// 输入内容快照（批 D：侧表 → paint 消费面）。
    fn input_texts_snapshot(&self) -> paint::InputTexts {
        let mut t = paint::InputTexts::empty();
        for e in self.input_bufs[..self.input_buf_n].iter().flatten() {
            if t.n < t.entries.len() {
                t.entries[t.n] = Some((e.node.0 & 0xFFFF, e.text, e.caret));
                t.n += 1;
            }
        }
        t
    }

    /// pressed 视觉活动集快照（波2 批 A：press_map active 条目的 visual
    /// 槽值——paint 期 Button 等 Filled 底换 ACCENT_PRESSED 的查表面；
    /// 复制进 paint::PressedVis 定容小表，n ≤ PRESS_MAP_MAX 结构保证）。
    fn pressed_snapshot(&self) -> paint::PressedVis {
        let mut pv = paint::PressedVis::empty();
        for e in &self.press_map[..self.press_map_n] {
            if e.active {
                let slot = e.visual.0 & 0xFFFF;
                if pv.n < pv.slots.len() {
                    pv.slots[pv.n] = slot;
                    pv.n += 1;
                }
            }
        }
        pv
    }

    fn press_entry_of(map: &[PressEntry], node: NodeId) -> Option<PressEntry> {
        map.iter().find(|e| e.trigger == node).copied()
    }

    /// 表查（mutable 面）。
    fn press_entry_of_mut(map: &mut [PressEntry], node: NodeId) -> Option<&mut PressEntry> {
        map.iter_mut().find(|e| e.trigger == node)
    }

    // —— 组件四件交互反应（Phase 2 首批——pump 期消费，D18 press_react 同形） ——

    /// 组件事件派发收口：满帽计 [`Self::lost_widget_events`] loud
    /// （MsgBuf::push → Gesture::lost_msgs 同形——不自陷不静默丢）。
    fn fire_widget_event(&mut self, node: NodeId, event: u32, value: u32) {
        if self
            .widget_events
            .push(WidgetEvent { node, event, value })
            .is_err()
        {
            self.lost_widget_events = self.lost_widget_events.saturating_add(1);
        }
    }

    /// 组件事件消费面（app update 侧）：**take 语义**——取走即清（与
    /// drain_damage 同形；未取事件留存至下帧，pump 期继续追加）。
    pub fn take_events(&mut self) -> EventBuf {
        core::mem::replace(&mut self.widget_events, EventBuf::new())
    }

    /// 事件缓冲满被丢的组件事件计数（loud 诊断面——宿主/测试读取）。
    pub fn lost_widget_events(&self) -> u32 {
        self.lost_widget_events
    }

    /// 拖动横坐标 → Slider permille（行程映射）：行程 = [x+圆半径,
    /// x+w−圆半径]（圆半径 = [`SLIDER_KNOB_D`]×密度/2——与 paint 渲染同式
    /// 单源；密度 3 即 30 像素），界外钳 0/1000；i64 中间量防链加法溢出，
    /// 商域 0..=1000。布局前（w=0 防御）恒 0。
    fn slider_permille_at(&self, idx: usize, x: u32) -> u32 {
        let r = self.abs_rect_of(idx);
        let inset = (vp(SLIDER_KNOB_D, self.density) / 2) as i64;
        let usable = (r.w as i64 - 2 * inset).max(1);
        let rel = (x as i64 - r.x as i64 - inset).clamp(0, usable);
        // rel ≤ usable ≤ 2^31 → rel×1000 不溢 i64；钳域保证 0..=1000。
        (rel * PERMILLE_MAX as i64 / usable) as u32
    }

    /// 组件交互反应（Phase 2 两批——pump_input 期逐 Msg 即时消费——
    /// D18 press_react 同形同拍，Msg: Copy 副本出借不持 buf 引用）：
    /// - Click 落 **Button** → 派发 on_tap（value=0）；
    /// - Click 落 **Toggle** → 翻转 checked（经 set_props 单漏斗——
    ///   damage/dirty 同帧生效，视觉滑块随下次 paint 换位）+ 派发
    ///   on_change（value = 翻转后 0/1）；
    /// - Click 落 **Check** → 翻转 checked + 派发 on_change（Toggle
    ///   同形，value = 翻转后 0/1）；
    /// - Click 落 **Radio** → 置 selected + 派发 on_change（value 恒
    ///   1 置位语义；组互斥执法在 app 面——group 仅数据携载）；
    /// - Click 落 **Collapse** → 翻转 expanded + 派发 on_toggle（第三
    ///   批；value = 翻转后 0/1——收起折叠/展开经 set_props 单漏斗同
    ///   帧生效，子摆位随下次 layout 增减）；
    /// - Click 落 **Chip** → 翻转 selected + 派发 on_tap（第三批；
    ///   Toggle 同形）；
    /// - Click 落 **Fab** → 派发 on_tap（第三批；Button 同形 value=0
    ///   ——无状态件）；
    /// - DragStart/DragMove 落 **Slider** → 跳跟/跟手按压横坐标（行程
    ///   映射 [`Self::slider_permille_at`]，值变才写才派发 on_change）；
    /// - DragStart/DragMove 落 **DragReorder** → 派发 on_reorder（批 F；
    ///   value = 拖拽纵坐标 wire 原值——v1 记录 drag 位置，落位/交换语
    ///   义挂波3/波4 消费面）；
    /// - Release 落 **Step** → 击点横坐标定半区（左半减/右半加 step，
    ///   clamp min/max）+ 值变才派发 on_change（Slider 同形）；
    /// - Release 落 **Seg** → 击点横坐标折段索引 + 值变（≠ active）
    ///   才写才派发 on_change。
    ///
    /// Step/Seg 挂 **Release** 臂而非 Click：分段命中需要击点坐标，
    /// 而 `Msg::Click` 无坐标面（desc.rs 冻结不加字段）——Release 与
    /// Click 在非拖 up 路径同拍成对双发且携 x/y，坐标消费面挂此臂零
    /// 新面。
    ///
    /// 零闭包（ADR #52）：表驱动直查无回调；**不劫持 Msg 面**——
    /// Click/Drag 原样交 app（app 亦可自管状态双消费，幂等面文档化）。
    fn widget_react(&mut self, m: Msg) {
        match m {
            Msg::Click { node } => {
                let idx = match self.slot_of(node) {
                    Ok(i) => i as usize,
                    Err(_) => return,
                };
                match self.nodes[idx].as_ref().map(|n| n.props) {
                    Some(Props::Button(p)) => {
                        let on_tap = p.on_tap;
                        self.fire_widget_event(node, on_tap, 0);
                    }
                    Some(Props::Input(_)) | Some(Props::Edit(_)) => {
                        // 波2 批 D：点击置焦（焦点环/caret 随焦）——值面
                        // 无事件（on_* props 未载）；再击幂等。
                        let _ = self.set_focus(Some(node));
                    }
                    Some(Props::Select(p)) => {
                        // 波2 批 C：Select 点击循环下一项（末项回 0；
                        // 空选择器零操作）。展开面板挂波3/波4 消费面。
                        if p.option_count == 0 {
                            return;
                        }
                        let next = if p.selected + 1 >= p.option_count {
                            0
                        } else {
                            p.selected + 1
                        };
                        let on_change = p.on_change;
                        let np = Props::Select(desc::SelectProps { selected: next, ..p });
                        if self.set_props(node, np).is_ok() {
                            self.fire_widget_event(node, on_change, next);
                        }
                    }
                    Some(Props::Toggle(p)) => {
                        let checked = !p.checked;
                        let on_change = p.on_change;
                        let np = Props::Toggle(desc::ToggleProps { checked, on_change });
                        if self.set_props(node, np).is_ok() {
                            self.fire_widget_event(node, on_change, checked as u32);
                        }
                    }
                    Some(Props::Check(p)) => {
                        let checked = !p.checked;
                        let on_change = p.on_change;
                        let np = Props::Check(desc::CheckProps { checked, on_change });
                        if self.set_props(node, np).is_ok() {
                            self.fire_widget_event(node, on_change, checked as u32);
                        }
                    }
                    Some(Props::Radio(p)) => {
                        let on_change = p.on_change;
                        let np = Props::Radio(desc::RadioProps {
                            selected: true,
                            group: p.group,
                            on_change,
                        });
                        // 恒派发（置位语义）：已选再击仍是合法 on_change
                        // ——组互斥的「选谁」裁决在 app。
                        if self.set_props(node, np).is_ok() {
                            self.fire_widget_event(node, on_change, 1);
                        }
                    }
                    // 组件第三批（组合交互三件）：Collapse 翻转 expanded +
                    // on_toggle（value = 翻转后 0/1——几何面收起折叠/展开
                    // 经 set_props 单漏斗同帧生效）；Chip 翻转 selected +
                    // on_tap（Toggle 同形）；Fab 纯动作 on_tap（Button 同
                    // 形，value=0——无状态件）。
                    Some(Props::Collapse(p)) => {
                        let expanded = !p.expanded;
                        let on_toggle = p.on_toggle;
                        let np = Props::Collapse(desc::CollapseProps { expanded, on_toggle });
                        if self.set_props(node, np).is_ok() {
                            self.fire_widget_event(node, on_toggle, expanded as u32);
                        }
                    }
                    Some(Props::Chip(p)) => {
                        let selected = !p.selected;
                        let on_tap = p.on_tap;
                        let np =
                            Props::Chip(desc::ChipProps { label: p.label, selected, on_tap });
                        if self.set_props(node, np).is_ok() {
                            self.fire_widget_event(node, on_tap, selected as u32);
                        }
                    }
                    Some(Props::Fab(p)) => {
                        self.fire_widget_event(node, p.on_tap, 0);
                    }
                    _ => {}
                }
            }
            Msg::Release { node, x, y, .. } => {
                let idx = match self.slot_of(node) {
                    Ok(i) => i as usize,
                    Err(_) => return,
                };
                match self.nodes[idx].as_ref().map(|n| n.props) {
                    Some(Props::Input(_)) | Some(Props::Edit(_)) => {
                        // 点一下输入框：光标落到离击点最近的字界上（Click 臂随后置焦）；
                        // 多行 Edit 先按 y 选行（paint 记录的行几何）。
                        self.place_input_caret(node, x, y);
                    }
                    Some(Props::Step(p)) => {
                        let r = self.abs_rect_of(idx);
                        // 半区判据 = 击点与节点水平中线（i64 中间量同
                        // slider_permille_at 纪律）。
                        let left = (x as i64) < r.x as i64 + r.w as i64 / 2;
                        let nv = if left {
                            p.value.saturating_sub(p.step).max(p.min)
                        } else {
                            p.value.saturating_add(p.step).min(p.max)
                        };
                        if nv == p.value {
                            return; // clamp 贴边：值未变零操作（Slider 同形）
                        }
                        let on_change = p.on_change;
                        let np = Props::Step(desc::StepProps { value: nv, ..p });
                        if self.set_props(node, np).is_ok() {
                            self.fire_widget_event(node, on_change, nv);
                        }
                    }
                    Some(Props::Tabs(p)) => {
                        // 波2 批 A：Tabs 点击切页——击点横坐标折段索引
                        //（Seg 同形）；active 未变零操作。on_switch 派发
                        //（value = 新 active）。
                        let r = self.abs_rect_of(idx);
                        let cnt = p.tab_count as i64;
                        let tw = (r.w as i64 / cnt).max(1);
                        let rel = (x as i64 - r.x as i64).max(0);
                        let tab = (rel / tw).min(cnt - 1) as u32;
                        if tab == p.active {
                            return;
                        }
                        let on_switch = p.on_switch;
                        let np = Props::Tabs(desc::TabsProps { active: tab, ..p });
                        if self.set_props(node, np).is_ok() {
                            self.fire_widget_event(node, on_switch, tab);
                        }
                    }
                    Some(Props::Seg(p)) => {
                        let r = self.abs_rect_of(idx);
                        let cnt = p.segment_count as i64;
                        // 段宽 = w/段数（整除向下）；段索引 = 相对横坐标
                        // 折段 + 越界钳尾段（sw=0 防御折 0 段——widget_
                        // value_ok 保证 count>0，w=0 布局前面）。
                        let sw = (r.w as i64 / cnt).max(1);
                        let rel = (x as i64 - r.x as i64).max(0);
                        let seg = (rel / sw).min(cnt - 1) as u32;
                        if seg == p.active {
                            return; // 值未变：零操作（Slider 同形）
                        }
                        let on_change = p.on_change;
                        let np = Props::Seg(desc::SegProps { active: seg, ..p });
                        if self.set_props(node, np).is_ok() {
                            self.fire_widget_event(node, on_change, seg);
                        }
                    }
                    _ => {}
                }
            }
            Msg::DragStart { node, x, y, .. } | Msg::DragMove { node, x, y, .. } => {
                let idx = match self.slot_of(node) {
                    Ok(i) => i as usize,
                    Err(_) => return,
                };
                match self.nodes[idx].as_ref().map(|n| n.props) {
                    Some(Props::Slider(p)) => {
                        let v = self.slider_permille_at(idx, x);
                        if v == p.value {
                            return; // 值未变：零操作（不重排不派发）
                        }
                        let on_change = p.on_change;
                        let np = Props::Slider(desc::SliderProps { value: v, ..p });
                        if self.set_props(node, np).is_ok() {
                            self.fire_widget_event(node, on_change, v);
                        }
                    }
                    // 批 F：DragReorder 拖拽记录——on_reorder(value = 拖拽
                    // 纵坐标 wire 原值)逐样本派发；无 props 写面（item_
                    // index 不随手势变——落位裁决在 app，重排挂消费面）。
                    Some(Props::DragReorder(p)) => {
                        if p.total_items == 0 {
                            return; // 空表手柄：零操作（Select 零项同律）
                        }
                        self.fire_widget_event(node, p.on_reorder, y);
                    }
                    _ => {}
                }
            }
            Msg::Press { .. } | Msg::DragEnd { .. } | Msg::Cancel { .. }
            | Msg::DoubleClick { .. } | Msg::LongPress { .. } => {}
            // 双击/长按（总攻批 2）：组件反应面不劫持——语义 Msg 原样交
            // app 消费（Click/Release 各自臂照走）。
        }
    }

    // —— 供给槽（D28：门面 layout/render_frame 签名不变——槽取传下） ——

    /// 文本内在宽（刀 2 状态栏对齐缝）：走当前度量供件（换装
    /// ProportionalTextMetrics 后 = 真实 advance）——供件侧单源，消费面
    /// 与排布/渲染同轨（免「等宽估算 vs 真测」两套口径漂移）。
    pub fn text_width(&self, text: &[u8], scale: u8) -> u32 {
        if self.font_scale == tokens::FONT_SCALE_DEFAULT {
            self.metrics().measure(text, scale).0
        } else {
            // 用户调过字号比例：这档文字按乘过比例的 em 量宽——与布局、落笔是同一次折算，
            // 应用据此定宽的列不会比落笔窄。
            let em = crate::metrics::TextEm::tier(crate::metrics::tier(scale), self.font_scale);
            self.metrics().measure_em(text, em).0
        }
    }

    /// 文本内在宽，字号按 [`berry_gfx::font::FontSize`] 给（同 [`Ui::text_width`]，档位号
    /// 在这里换算）。应用给定宽列定宽时用它：矢量文字引擎在位时量出来的就是落笔的宽，
    /// 不在位时退回点阵度量——不必再按「字格宽 × 字节数」另估一套（矢量字在 24 与 32
    /// 像素档比字格宽，估值会窄，文字溢出定宽列落进缝里）。
    pub fn text_width_px(&self, text: &[u8], scale: berry_gfx::font::FontSize) -> u32 {
        self.text_width(text, crate::desc::scale_to_u8(scale))
    }

    /// 应用窗口管理器下发的界面样式（`WmStyle`）：显示密度、字号比例、圆角系数与主题档一次设齐。
    /// 返回有没有变——任一项变了即真（界面树已按新值标脏：密度或字号变了全树重排，圆角或主题变了
    /// 整帧重画），调用方随后重算版面、重建当前页。同值重设返假、零动静。
    pub fn apply_style(&mut self, style: &berry_guiproto::WmStyle) -> bool {
        let mode = if style.dark { theme::Theme::Dark } else { theme::Theme::Light };
        let before = (self.density, self.font_scale, self.radius_scale, self.theme);
        self.set_density(style.density());
        self.set_font_scale(style.font_permille);
        self.set_radius_scale(style.radius_permille);
        self.set_theme_mode(mode);
        (self.density, self.font_scale, self.radius_scale, self.theme) != before
    }

    /// 文本内在宽（按连续像素字号 em 像素高，1..=[`metrics::MAX_TEXT_PX`]）。`em_px` 是设计像素——
    /// 用户调过字号比例时与布局、落笔同乘一次（[`Ui::text_width`] 的四档形同律）。
    pub fn text_width_em(&self, text: &[u8], em_px: u16) -> u32 {
        self.metrics().measure_px(text, crate::text_px_scaled(FontSize::S8x16, em_px, self.font_scale)).0
    }

    /// 指定字体脸、四档字号的一段文字量宽（layout 同源口径：用户字号比例同乘一次；
    /// 无矢量引擎或该脸缺席时按现役度量/主脸回落）。终端按等宽脸实测 64 列宽即用此面。
    pub fn text_width_face(&self, text: &[u8], scale: FontSize, face: u16) -> u32 {
        let tm = self.metrics();
        if self.font_scale == tokens::FONT_SCALE_DEFAULT {
            tm.measure_face(text, crate::desc::scale_to_u8(scale), face).0
        } else {
            tm.measure_em_face(text, metrics::TextEm::tier(scale, self.font_scale), face).0
        }
    }

    /// 指定字体脸、连续像素 em（设计像素）的一段文字量宽：用户字号比例同乘一次，
    /// 与 `TextStyle::px` 的布局量宽同源。
    pub fn text_width_px_face(&self, text: &[u8], em_px: u16, face: u16) -> u32 {
        let scaled = crate::text_px_scaled(FontSize::S8x16, em_px, self.font_scale);
        self.metrics().measure_px_face(text, scaled, face).0
    }

    fn label_text_width(&self, text: &[u8]) -> u32 {
        let em = label_text_em(self.density, self.font_scale).em;
        if em > 0 {
            self.metrics().measure_px(text, em).0
        } else {
            self.metrics().measure(text, label_tier(self.density)).0
        }
    }

    /// 当前生效的文字度量：矢量文字引擎在位时就是它（量与画同源——布局量出
    /// 的宽就是落笔的宽），否则是 [`Ui::set_text_metrics`] 装的供件。
    fn metrics(&self) -> &dyn TextMetrics {
        match self.te.as_deref() {
            Some(engine) => engine_as_metrics(engine),
            None => self.tm,
        }
    }
    /// 矢量文字引擎在不在位：在位时文字经引擎量与画，不在位时走点阵。
    pub fn text_engine_present(&self) -> bool {
        self.te.is_some()
    }

    /// 文字落笔的累计账（进程开工以来）：字形存储那一路画成的段数、整段并图那一路
    /// 画成的段数、文字引擎在位却退回点阵的段数。递了字形存储区的进程里最后一项
    /// 恒为零——宿主拿它出声（不为零即有文字没走矢量）。
    pub fn text_tally(&self) -> TextTally {
        self.text_tally
    }

    /// 字形存储区的已用位置（字节；含十六字节的头部）。没走那一路时是零。
    pub fn text_store_used(&self) -> usize {
        self.text_store_used
    }

    /// 一段文字经文字引擎排一遍，数三样（[`TextProbe`]）：字形数、落到零号字形
    /// （缺字符）的个数、光栅出来没有墨的个数。只排不画——不写字形存储区、不登记，
    /// 帧循环里随时能调。引擎不在位、文字不是合法 UTF-8、排不出来时返 `None`。
    pub fn text_probe(&mut self, text: &[u8], scale: u8) -> Option<TextProbe> {
        let engine = self.te.as_deref_mut()?;
        let glyphs = engine.plan(text, scale, 0)?;
        let mut probe = TextProbe { glyphs, missing: 0, blank: 0 };
        // 最大档 S24x48 每 em 42 像素：一个字形的位图三 KiB 上下，8 KiB 的板放得下；真放不下时
        // 光栅返 None，这里跟着返 None（fail closed）。
        let mut mask = [0u8; 8 * 1024];
        for i in 0..glyphs {
            let key = engine.placed(i)?.key;
            if key.gid == 0 {
                probe.missing += 1;
                continue;
            }
            let b = engine.raster(key, &mut mask)?;
            let n = usize::from(b.w) * usize::from(b.h);
            if n == 0 || mask[..n].iter().all(|&c| c == 0) {
                probe.blank += 1;
            }
        }
        Some(probe)
    }


    /// 装矢量文字引擎（卸不掉）：之后文字的量与画都走它，布局与字形都是
    /// 真字体面的——度量供件槽与字号档的几何（[`berry_gfx::font::FontSize`]
    /// 的每 em 像素数、基线位）继续管行框。换装后全量重排（`set_viewport` 同形）。
    pub fn set_text_engine(&mut self, engine: &'static mut dyn TextEngine) {
        self.te = Some(engine);
        let mut i = 0usize;
        while i < N {
            if let Some(n) = self.nodes[i].as_mut() {
                n.layout_dirty = true;
            }
            i += 1;
        }
        self.damage.add_full();
    }

    /// 文本度量供件换装（默认 [`MonospaceTextMetrics`]；换件后脏位重测
    /// 生效——set_viewport 触发全量重测）。
    pub fn set_text_metrics(&mut self, tm: &'static dyn TextMetrics) {
        self.tm = tm;
    }

    /// 图标/图片资源供件换装（默认 [`EmptyIconSource`]——dims 恒 None）。
    pub fn set_icon_source(&mut self, src: &'static dyn IconSource) {
        self.icons = src;
    }

    /// 装系统符号包：字节是 `tools/gensymbols.py` 的产物（服务管理器映进本进程的那一份，
    /// 进程终身有效）。逐项校验，合格才装；不合格返原因、原槽不动。装上之后约定图标号
    /// （[`pattern::icons`]）在图标节点与悬浮按钮里画得出符号；换装后重测生效（图标节点的
    /// 内在尺寸可能变了——宿主接着调一次 [`Ui::layout`]）。
    pub fn set_symbol_pack(&mut self, bytes: &'static [u8]) -> Result<(), PackError> {
        let pack = SymbolPack::parse(bytes)?;
        self.symbols = Some(pack);
        // 不写宽高的图标节点取包里最大一档当内在尺寸：装包（换装）后全树置重测并整帧
        // 重画——下一次 `layout()` 才真的重测（否则没有脏位，布局是空操作，图标停在
        // 装包前的尺寸上）。`set_text_engine` 同形。
        let mut i = 0usize;
        while i < N {
            if let Some(n) = self.nodes[i].as_mut() {
                n.layout_dirty = true;
            }
            i += 1;
        }
        self.damage.add_full();
        Ok(())
    }

    /// 系统符号包在不在位（观测面）。
    pub fn symbol_pack(&self) -> Option<SymbolPack<'static>> {
        self.symbols
    }

    pub fn bounds(&self, node: NodeId) -> Result<damage::RectI, UiError> {
        // 绝对界（含 ox/oy）。
        let idx = self.slot_of(node)? as usize;
        Ok(self.abs_rect_of(idx))
    }

    pub fn kind_of(&self, node: NodeId) -> Result<desc::ViewKind, UiError> {
        let idx = self.slot_of(node)? as usize;
        match self.nodes[idx].as_ref() {
            Some(n) => Ok(n.kind),
            None => Err(UiError::NodeBad),
        }
    }

    // —— 布局 / 脏区 ——

    /// 让一个 Text 节点按**父容器内宽**贪心断行（L5 首刀，显式 opt-in）：拉丁在空格后断、
    /// CJK 码点前可断、单词超宽时紧急断；节点 w = min(最宽行, 可用宽)、h = 行数 × 行高，
    /// paint 逐行发射。父是 Row/Flow（横向容器）时不重测。文本或父宽变化自动重测。
    pub fn set_text_wrap(&mut self, node: NodeId, enabled: bool) -> Result<(), UiError> {
        let idx = self.slot_of(node)? as usize;
        if !matches!(self.nodes[idx].as_ref(), Some(n) if n.alive && n.kind == ViewKind::Text) {
            return Err(UiError::BadParent);
        }
        if !enabled {
            if let Some(i) = self.text_wrap.iter().position(|e| e.as_ref().is_some_and(|e| e.node == node)) {
                self.text_wrap[i] = None;
                if let Some(n) = self.nodes[idx].as_mut() {
                    n.layout_dirty = true;
                }
                let p = self.nodes[idx].as_ref().map(|n| n.parent).unwrap_or(u32::MAX);
                if p != u32::MAX {
                    self.mark_ancestors_dirty(p);
                }
                self.damage_rect(self.abs_rect_of(idx));
            }
            return Ok(());
        }
        let entry = layout::WrapEntry::empty(node);
        match self.text_wrap.iter().position(|e| e.is_none() || e.as_ref().is_some_and(|e| e.node == node)) {
            Some(i) => self.text_wrap[i] = Some(entry),
            None => return Err(UiError::AnimFull), // 表满：复用 AnimFull 族（侧表满）
        }
        if let Some(n) = self.nodes[idx].as_mut() {
            n.layout_dirty = true;
        }
        let p = self.nodes[idx].as_ref().map(|n| n.parent).unwrap_or(u32::MAX);
        if p != u32::MAX {
            self.mark_ancestors_dirty(p);
        }
        self.damage_rect(self.abs_rect_of(idx));
        Ok(())
    }

    /// 该 Text 是否登记了换行。
    pub fn text_wrap(&self, node: NodeId) -> bool {
        self.text_wrap.iter().flatten().any(|e| e.node == node)
    }

    /// 换行计划当前行数（未登记或尚未重测 → None）。
    pub fn text_rows(&self, node: NodeId) -> Option<u8> {
        self.text_wrap.iter().flatten().find(|e| e.node == node && e.fp != 0).map(|e| e.rows_n)
    }

    pub fn layout(&mut self) -> layout::LayoutStat {
        // 脏子树重排；新界进 damage（freed = 当前空闲槽清单——removal 面
        // 的陈旧缓存跳过依据）。GUI-6 D28：tm/icons 从供给槽取传（门面
        // 签名不变）；D9：v1 只接 Viewport 档。度量取当前生效的那个
        //（矢量文字引擎在位时就是它）。
        let metrics = metrics_of(&self.te, self.tm);
        layout::relayout(
            &mut self.nodes,
            &self.node_faces,
            self.vp_w,
            self.vp_h,
            &mut self.damage,
            &self.free_stack[..self.free_count],
            metrics,
            self.icons,
            self.symbols,
            layout::Constraints::Viewport,
            self.density,
            self.font_scale,
            &self.flex_map[..self.flex_map_n],
            &layout::RootGuide {
                insets: self.insets,
                bleed: &self.bleed[..self.bleed_n],
            },
            &mut self.text_wrap,
        )
    }

    pub fn damage(&self) -> &damage::DamageSet {
        &self.damage
    }

    pub fn drain_damage(&mut self) -> damage::DamageSet {
        core::mem::replace(&mut self.damage, damage::DamageSet::new())
    }

    // —— 渲染（DisplayList 'a 钉调用方 scratch，不钉引擎） ——

    pub fn paint<'a>(
        &self,
        scratch: &'a mut [GlyphPos],
        enc: &mut CommandEncoder<'a>,
    ) -> paint::PaintReport {
        if self.root_slot == NONE {
            return paint::PaintReport { cmds: 0, drawn_px: 0, culled: 0, overdraw_x256: 0 };
        }
        let (pressed, texts) = (self.pressed_snapshot(), self.input_texts_snapshot());
        paint::paint(
            &self.nodes,
            &self.node_faces,
            self.root_slot,
            self.paint_scope.as_ref(),
            &self.opacity[..self.opacity_n],
            (self.vp_w, self.vp_h),
            &self.damage,
            paint::Scratch::new(scratch, TextScratch::none(), None, 0, 0, self.density, self.font_scale, self.radius_scale, [None; layout::TEXT_WRAP_MAX]),
            enc,
            self.icons, // D28 槽取传（门面签名不变）
            self.symbols,
            &pressed,
            self.focus_slot(),
            &texts,
            &theme::Tokens::pick(self.theme), // 双档取色（维八暗色刀）
        ).0
    }

    /// [`Ui::paint`] 的矢量文字形：文字经文字引擎落笔（[`Ui::set_text_engine`]
    /// 装的那个），`text` 是宿主递进来的作画暂存区。引擎不在位时文字照点阵画。
    pub fn paint_text<'a>(
        &mut self,
        scratch: &'a mut [GlyphPos],
        text: TextScratch<'a>,
        enc: &mut CommandEncoder<'a>,
    ) -> paint::PaintReport {
        if self.root_slot == NONE {
            return paint::PaintReport { cmds: 0, drawn_px: 0, culled: 0, overdraw_x256: 0 };
        }
        self.take_pending_wake_full();
        // 快照都先取齐再借引擎：引擎槽的可变借用要一直活到调用结束。
        let (pressed, texts, focus_slot) =
            (self.pressed_snapshot(), self.input_texts_snapshot(), self.focus_slot());
        let engine = self.te.as_deref_mut();
        let (rep, side) = paint::paint(
            &self.nodes,
            &self.node_faces,
            self.root_slot,
            self.paint_scope.as_ref(),
            &self.opacity[..self.opacity_n],
            (self.vp_w, self.vp_h),
            &self.damage,
            paint::Scratch::new(
                scratch,
                text,
                engine,
                self.text_store_used,
                self.text_store_serial,
                self.density,
                self.font_scale,
                self.radius_scale,
                self.text_wrap,
            ),
            enc,
            self.icons,
            self.symbols,
            &pressed,
            focus_slot,
            &texts,
            &theme::Tokens::pick(self.theme),
        );
        self.edit_geo = side.edit_geo;
        self.text_store_used = side.store_used;
        self.text_tally.runs += side.tally.runs;
        self.text_tally.merged += side.tally.merged;
        self.text_tally.fallbacks += side.tally.fallbacks;
        rep
    }

    // —— 输入 ——

    /// 喂一个指针事件（坐标 = 当前显示方向的逻辑坐标 = 触摸 IC 按当前方向报的采样）。
    ///
    /// **旋转模型（勘误前两轮）**：`rotate_display_cw` 是"物理屏转了 90°、内容按新方向**重排**"
    /// （launcher 测试的用法：转后 `default_layout` 重建横屏桌面），不是"画布转、内容整幅贴"。
    /// 触摸 IC 报的坐标已是新方向（硬件随设备转向），输入**直通**，无反旋转。
    /// [`Self::physical_to_logical`] 保留给"内容不重排、整幅转贴"的合成器场景（如取景器），
    /// 与本入口无关。
    pub fn push_pointer(&mut self, ev: hit::PtrEvent) -> Result<(), UiError> {
        // 缓冲 ≤INPUT_BUF_MAX（满 → MsgFull loud——不自陷不静默丢）。
        if self.input_n >= INPUT_BUF_MAX {
            return Err(UiError::MsgFull);
        }
        self.input_buf[self.input_n] = Some(ev);
        self.input_n += 1;
        Ok(())
    }

    /// 输入泵裸面：`expected_present_ns` = 调用方**显式给定**的重采样
    /// 目标轨（host 测试确定性缝——合成场景手工钉 target 值级断言）。
    /// 生产消费面（embedder 帧循环）一律走 [`Self::pump_input_at`]——
    /// C′ 目标新鲜推导 + A′ pump→wake 内建时序，本面不自动起振。
    /// 指针 id → 滑窗槽：已绑定则复用，否则取空槽，都满则抢槽 0（清窗）。
    fn hist_slot_for(&mut self, pointer_id: u16) -> usize {
        if let Some(k) = (0..INPUT_PTRS).find(|&k| self.hist_ptr[k] == pointer_id) {
            return k;
        }
        let k = (0..INPUT_PTRS).find(|&k| self.hist_ptr[k] == u16::MAX).unwrap_or(0);
        if self.hist_ptr[k] != pointer_id {
            self.hist_ptr[k] = pointer_id;
            self.hist_len[k] = 0;
        }
        k
    }

    pub fn pump_input(&mut self, expected_present_ns: u64) -> desc::MsgBuf {
        // 帧头：referee + 重采样 + 消费（P7 输入同拍）。
        let mut out = desc::MsgBuf::new();
        let lost_before = self.gesture.lost_msgs;
        let target = resample::target_from_expected(expected_present_ns);
        let n = self.input_n;
        let mut i = 0usize;
        while i < n {
            let Some(mut ev) = self.input_buf[i].take() else {
                i += 1;
                continue;
            };
            if ev.ts_ns > self.last_input_ts_ns {
                self.last_input_ts_ns = ev.ts_ns;
            }
            // 跨过分区边界必须收尾已有按压，直接丢 UP 会留下活手势。
            if !self.accepts_display_point(ev.x, ev.y) {
                ev.phase = berry_guiproto::PHASE_CANCEL;
            }
            let mut did_resample = false;
            if ev.phase == PHASE_MOVE {
                // 活跃 MOVE 滑窗维护（非单调/跨度断裂由 resample 内部拒）。
                let k = self.hist_slot_for(ev.pointer_id);
                let win = &mut self.move_hist[k];
                if self.hist_len[k] >= INPUT_BUF_MAX {
                    win.copy_within(1..INPUT_BUF_MAX, 0);
                    self.hist_len[k] = INPUT_BUF_MAX - 1;
                }
                win[self.hist_len[k]] = Sample { ts_ns: ev.ts_ns, x: ev.x as i64, y: ev.y as i64 };
                self.hist_len[k] += 1;
                self.gesture.note_sample(
                    ev.pointer_id,
                    ev.ts_ns,
                    hit::u32_to_i32_sat(ev.x),
                    hit::u32_to_i32_sat(ev.y),
                );
                let s = {
                    let h: &[Sample] = &self.move_hist[k][..self.hist_len[k]];
                    resample::resample_to_target(h, target)
                };
                if let Some(smp) = s.filter(|p| self.accepts_display_point(clamp_u32(p.x), clamp_u32(p.y))) {
                    ev.x = clamp_u32(smp.x);
                    ev.y = clamp_u32(smp.y);
                    did_resample = true;
                }
            } else {
                // 流断裂（DOWN/UP/CANCEL）——只清该指针自己的窗，另一指的滑窗不受影响。
                let k = self.hist_slot_for(ev.pointer_id);
                self.hist_len[k] = 0;
            }
            if self.root_slot != NONE {
                let n_before = out.len();
                hit::dispatch(
                    &mut self.gesture,
                    self.drag_slop_px,
                    &self.nodes,
                    self.root_slot,
                    &self.hit_transparent[..self.hit_transparent_n],
                    ev,
                    &mut out,
                );
                // `resampled` 位标注（§3.9 引擎侧义务——PE_FL_RESAMPLED
                // 的引擎内对应面）：重采样路径产物 DragMove 置 true。本
                // 事件恰产一条 Msg（MOVE 至多一条）且满帽拒收（lost_msgs）
                // 时 n 无增——漏标无害：Msg 未产出。
                if did_resample && out.len() == n_before + 1 {
                    if let Some(Msg::DragMove { resampled, .. }) = out.last_mut() {
                        *resampled = true;
                    }
                }
                // D18 pressed 短路径 + 组件交互反应（Phase 2 两批）：
                // 本事件产出的 Msg 即时消费（Press 换底 / Release·Cancel
                // 还原；Button on_tap / Toggle·Check 翻转 / Radio 置位 /
                // Slider 跳跟 / Step·Seg 击点分段——走现状 set_props 语
                // 义同帧生效，主线零依赖 B 面 mask）。
                let mut k = n_before;
                while k < out.len() {
                    if let Some(m) = out.at(k) {
                        self.press_react(m);
                        self.widget_react(m);
                    }
                    k += 1;
                }
            }
            i += 1;
        }
        self.input_n = 0;
        if self.gesture.lost_msgs != lost_before {
            self.reconcile_press_after_loss();
        }
        out
    }

    /// 消息缓冲溢出（`MSG_MAX`）后对账按压视觉：被丢的可能是 Release/Cancel/DragStart——
    /// 手势槽已释放但 `press_react` 没见到消息，按压底色会一直残留（300 ms 内三连点
    /// 的第三组即可复现）。凡是手势里已无按下指针的活动按压项，一律还原。
    fn reconcile_press_after_loss(&mut self) {
        let mut i = 0usize;
        while i < self.press_map_n {
            let e = self.press_map[i];
            if e.active && !self.gesture.node_is_down(e.trigger.0) {
                self.press_map[i].active = false;
                self.press_map[i].saved_bg = None;
                self.restore_press_visual(e.visual, e.saved_bg);
            }
            i += 1;
        }
    }

    /// 触摸响应设计 v1.0 **C′ + A′**：以**当前时刻**推导重采样目标的
    /// 输入泵——生产消费面（embedder 帧循环）唯一入口。
    ///
    /// - **C′ 目标新鲜（规则 15 铁律 5）**：`expected =
    ///   next_vsync_tick(now)`（与 render_frame 内部自算 expected 同式
    ///   同拍——pump 与 render 同迭代 µs 级相邻，含沿不欠拍语义同源
    ///   frame.rs），再经 [`resample::target_from_expected`] 单源减
    ///   `RESAMPLE_LATENCY_MS`。**禁止消费方传入上一帧 expected**——
    ///   稳态陈旧一个 period、idle 长睡后是远古值：跨度帽 >20ms 直接
    ///   拒采、外推帽失义，拖跟预测整体静默失效。
    /// - **A′ 内建时序（规则 15 铁律 3）**：pump 先行（press_react/
    ///   widget_react 标精确 damage）→ **有输入事件才 wake**（damage
    ///   非空保矩形，空集才兜底 FULL）——消费方不可能把 wake 排到
    ///   pump 之前放大首触 damage。零事件泵不 wake（Idle 稳态睡事件
    ///   的非燃 CPU 契约不破）。
    pub fn pump_input_at(&mut self, now_ns: u64) -> desc::MsgBuf {
        let expected = frame::next_vsync_tick(now_ns, self.vsync_period_ns, self.vsync_phase_ns);
        let had_input = self.input_n > 0;
        let out = self.pump_input(expected);
        if had_input {
            self.wake_deferred(now_ns);
        }
        out
    }

    pub fn node_at(&self, x: u32, y: u32) -> Option<NodeId> {
        if !self.accepts_display_point(x, y) {
            return None;
        }
        // topmost 优先——单源委托 hit::node_at（z 序逆走 = 兄弟链尾侧先
        // 探；公共查询与 pump 消费两入口单一结论；环/死槽防御同源）。
        hit::node_at(
            &self.nodes,
            self.root_slot,
            &self.hit_transparent[..self.hit_transparent_n],
            hit::u32_to_i32_sat(x),
            hit::u32_to_i32_sat(y),
        )
    }

    // —— 动画 ——

    pub fn motion_policy(&self) -> MotionPolicy {
        self.motion_policy
    }

    pub fn set_motion_policy(&mut self, policy: MotionPolicy) -> MotionPolicy {
        let old = self.motion_policy;
        self.motion_policy = policy.normalized();
        self.tighten_spring_budgets();
        // 动效被整体关掉（Reduce Motion / enabled=false）时，在飞的 sink 立刻交终态并
        // 释放——否则它们继续 active，`next_wakeup` 以"立刻交付终态"返回 last_now，
        // 只按截止驱动而不渲染的宿主会在同一时戳上空转。
        if !self.motion_budget().enabled {
            self.step_motion_sinks(u64::MAX);
        }
        old
    }

    fn motion_active_count(&self) -> usize {
        self.anims.iter().filter(|a| a.is_some()).count()
            + self.springs.iter().filter(|s| s.is_some()).count()
    }

    fn admit_motion(&mut self, node: NodeId, spring: bool) -> Result<MotionBudget, UiError> {
        let budget = self.motion_budget();
        let limit = budget.max_active as usize;
        let table_full = if spring { self.springs.iter().all(Option::is_some) }
                         else { self.anims.iter().all(Option::is_some) };
        if table_full || (limit < MOTION_MAX && self.motion_active_count() >= limit) {
            // 旧树迟到的回调仍可按原接口入表，但不应挤掉同帧的新树交互。
            // 只为有效请求在背压时回收，活条目之间仍严格执行两表总帽。
            if self.slot_of(node).is_err() { return Err(UiError::AnimFull); }
            self.prune_motion();
            if self.motion_active_count() >= limit { return Err(UiError::AnimFull); }
        }
        Ok(budget)
    }

    /// 补间入场（契约不变）：只找空槽插入，同一 (node, prop) 上已有的补间**共存**（每帧按槽序
    /// 后者覆盖，容量测试/Reduce Motion 两表测试以此为契约）。要"同属性新动画顶掉旧动画"
    ///（对标 iOS UIView 动画 / Android Animator）用 `anim_replace`（跳到调用方的 from）或
    /// `anim_add_from_current`（从呈现值无跳变改目标）。
    pub fn anim_add(&mut self, mut a: anim::Anim) -> Result<(), UiError> {
        let budget = self.admit_motion(a.node, false)?;
        if !budget.enabled {
            a.start_ns = 0;
        }
        a.dur_ns = budget.duration(a.dur_ns);
        let slot = self.anims.iter_mut().find(|s| s.is_none()).ok_or(UiError::AnimFull)?;
        *slot = Some(a);
        Ok(())
    }
    /// 补间替换：移除同一 (node, prop) 上在跑的补间后入场，`from` 按调用方显式值
    ///（跳到 from 是契约）。替换不吃并发帽（同键不算并发）。
    pub fn anim_replace(&mut self, mut a: anim::Anim) -> Result<(), UiError> {
        self.anim_drop_same(a.node, a.prop, None);
        let budget = self.admit_motion(a.node, false)?;
        if !budget.enabled {
            a.start_ns = 0;
        }
        a.dur_ns = budget.duration(a.dur_ns);
        let slot = self.anims.iter_mut().find(|s| s.is_none()).ok_or(UiError::AnimFull)?;
        *slot = Some(a);
        Ok(())
    }
    /// 补间改目标（无跳变）：以同一 (node, prop) 上旧补间在 `now_ns` 的**呈现值**为新动画的
    /// `from`（旧动画未起跑则取其 from），再替换之；没有旧补间时等同 `anim_add`。
    /// 返回是否发生了"从呈现值起跑"。
    pub fn anim_add_from_current(&mut self, mut a: anim::Anim, now_ns: u64) -> Result<bool, UiError> {
        let present = self.anim_drop_same(a.node, a.prop, Some(now_ns));
        let retargeted = present.is_some();
        if let Some(v) = present {
            a.from = v;
        }
        let budget = self.admit_motion(a.node, false)?;
        if !budget.enabled {
            a.start_ns = 0;
        }
        a.dur_ns = budget.duration(a.dur_ns);
        let slot = self.anims.iter_mut().find(|s| s.is_none()).ok_or(UiError::AnimFull)?;
        *slot = Some(a);
        Ok(retargeted)
    }
    /// 移除同一 (node, prop) 上的补间；给了 `now_ns` 则返回旧补间在该时刻的呈现值
    ///（未起跑取 from，已过期取 to，中间按缓动插值；多条同键时取最后一条——它是上一帧的赢家）。
    fn anim_drop_same(&mut self, node: NodeId, prop: anim::AnimProp, now_ns: Option<u64>) -> Option<i32> {
        let mut present = None;
        for s in self.anims.iter_mut() {
            if let Some(old) = s.as_ref() {
                if old.node == node && old.prop == prop {
                    if let Some(now) = now_ns {
                        let elapsed = now.saturating_sub(old.start_ns);
                        let v = if elapsed >= old.dur_ns {
                            old.to
                        } else {
                            anim::interp(old.easing, old.from, old.to, elapsed, old.dur_ns)
                        };
                        present = Some(v);
                    }
                    *s = None;
                }
            }
        }
        present
    }

    /// 关闭弹簧时仍用独立槽提交终点，避免占用已满的普通动画表。
    pub fn spring_add(&mut self, mut sp: anim::SpringProp) -> Result<(), UiError> {
        sp.tighten(self.admit_motion(sp.node, true)?);
        let slot = self.springs.iter_mut().find(|s| s.is_none()).ok_or(UiError::AnimFull)?;
        *slot = Some(sp);
        Ok(())
    }
    /// 弹簧替换：移除同一 (node, prop) 上在跑的弹簧后入场（`spring_add` 本身仍是共存契约，
    /// 两条同键弹簧会互相拉扯——与补间侧 `anim_replace` 对称）。
    pub fn spring_replace(&mut self, mut sp: anim::SpringProp) -> Result<(), UiError> {
        for s in self.springs.iter_mut() {
            if let Some(old) = s.as_ref() {
                if old.node == sp.node && old.prop == sp.prop {
                    *s = None;
                }
            }
        }
        sp.tighten(self.admit_motion(sp.node, true)?);
        let slot = self.springs.iter_mut().find(|s| s.is_none()).ok_or(UiError::AnimFull)?;
        *slot = Some(sp);
        Ok(())
    }
    /// 弹簧改目标（iOS 式，保留当前速度与位置）：同一 (node, prop) 上有在跑的弹簧则就地
    /// `retarget`，返回 true；没有则 false（调用方决定是否 `spring_add`）。不占新槽、不吃并发帽。
    pub fn spring_retarget(&mut self, node: NodeId, prop: anim::AnimProp, target: i32) -> bool {
        let mut hit = false;
        for s in self.springs.iter_mut() {
            if let Some(sp) = s.as_mut() {
                if sp.node == node && sp.prop == prop {
                    sp.retarget(target);
                    hit = true;
                }
            }
        }
        hit
    }

    pub fn anim_clear(&mut self) {
        let mut i = 0usize;
        while i < ANIM_MAX {
            self.anims[i] = None;
            self.springs[i] = None; // 弹簧同撤（「全撤」口径——两面一体）
            i += 1;
        }
    }

    /// 直接子项的**内容延展** (w, h)：max(child.x + child.w)，同 y——子项的 x/y 本就是父相对摆位；
    /// 子项溢出父盒时（Row 盒被 Scroll 夹到视口宽、格却排到 300）用它算真实滚动边界。
    pub fn content_extent(&self, node: NodeId) -> Result<(i32, i32), UiError> {
        let n = self.slot_of(node).ok().and_then(|i| self.nodes[i].as_ref()).ok_or(UiError::NodeBad)?;
        let (mut w, mut h) = (0i32, 0i32);
        let mut cur = n.first_child;
        let mut guard = 0usize;
        while cur != NONE && guard <= self.nodes.len() {
            guard += 1;
            let Some(c) = self.nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
            w = w.max(c.x.saturating_add(c.w));
            h = h.max(c.y.saturating_add(c.h));
            cur = c.next_sib;
        }
        Ok((w, h))
    }
    /// `node` 是否在 `ancestor` 的子树内（含自身）。ScrollController 判定"按下点在内容里"用。
    pub fn is_within(&self, node: NodeId, ancestor: NodeId) -> bool {
        let mut cur = node;
        for _ in 0..=self.nodes.len() {
            if cur == ancestor {
                return true;
            }
            let Some(n) = self.slot_of(cur).ok().and_then(|i| self.nodes[i].as_ref()) else {
                return false;
            };
            if n.parent == u32::MAX || NodeId(n.parent) == cur {
                return false;
            }
            cur = NodeId(n.parent);
        }
        false
    }
    /// 节点当前 paint 偏移 (ox, oy)——含动画/弹簧写到此刻的值（ScrollView 惯性跟读用）。
    pub fn paint_offset(&self, node: NodeId) -> Result<(i32, i32), UiError> {
        match self.slot_of(node).ok().and_then(|i| self.nodes[i].as_ref()) {
            Some(n) => Ok((n.ox, n.oy)),
            None => Err(UiError::NodeBad),
        }
    }
    /// 取消同一 (node, prop) 上的全部补间与弹簧，返回取消条数（新触摸停下惯性用）。
    pub fn cancel_motion_of(&mut self, node: NodeId, prop: anim::AnimProp) -> usize {
        let mut n = 0;
        for a in self.anims.iter_mut() {
            if a.as_ref().is_some_and(|a| a.node == node && a.prop == prop) {
                *a = None;
                n += 1;
            }
        }
        for sp in self.springs.iter_mut() {
            if sp.as_ref().is_some_and(|sp| sp.node == node && sp.prop == prop) {
                *sp = None;
                n += 1;
            }
        }
        n
    }
    /// 在跑的 (补间, 弹簧) 条数——测试/诊断读面（槽占用与背压判断）。
    /// 引擎无钟——最近一帧的时刻（render/tick 写入）。需要 `start_ns` 的补间兜底（如无弹簧档
    /// 下的列表惯性）以它为锚；从未渲染过 = 0。
    pub fn now_ns(&self) -> u64 {
        self.last_now_ns
    }
    /// 该节点该属性上是否有在途运动（补间或弹簧）——组件判断"我的运动还在跑"用，不看全局计数
    /// （全局弹簧数为 0 不等于本节点没在动：无弹簧档下组件可能已换成补间）。
    pub fn motion_active_on(&self, node: NodeId, prop: anim::AnimProp) -> bool {
        self.anims.iter().any(|a| a.as_ref().is_some_and(|a| a.node == node && a.prop == prop))
            || self.springs.iter().any(|s| s.as_ref().is_some_and(|s| s.node == node && s.prop == prop))
    }
    pub fn motion_counts(&self) -> (usize, usize) {
        (
            self.anims.iter().filter(|a| a.is_some()).count(),
            self.springs.iter().filter(|s| s.is_some()).count(),
        )
    }
    pub fn anim_active(&self) -> bool {
        // 两表任一在飞 = 动画占用帧（弹簧在飞不得落 Idle——同 anims
        // 语义；空表零动静，现状路径逐字保持）。G1：active sink 同算在飞。
        self.anims.iter().any(|a| a.is_some())
            || self.springs.iter().any(|s| s.is_some())
            || self.motion_sinks.iter().filter_map(|s| s.as_deref()).any(|s| s.active())
    }

    /// G1 刀 1：注册应用自定义动效。`sink` 是 `'static mut`——`no_std` 无堆，应用侧
    /// 放 `static mut`（独占移交：注册后只有 `Ui` 推进它）。满槽返 `AnimFull`（与
    /// `anims[]` 同错误码——同一个"动画面满"语义）。
    pub fn register_motion(&mut self, sink: &'static mut dyn motion::MotionSink) -> Result<(), UiError> {
        // 已完成/0 时长的 sink 不占槽：此前 4 个 0 时长 LinearTween 就能把槽占满，
        // 之后的动效 `AnimFull` 永远注册不进来。
        if !sink.active() {
            return Ok(());
        }
        let slot = self.motion_sinks.iter_mut().find(|s| s.is_none()).ok_or(UiError::AnimFull)?;
        *slot = Some(sink);
        Ok(())
    }

    /// 帧提交前的折叠线：从当前拓扑取得带的 x/y/w，向首个铰链 sink 请求当前
    /// 插值角度。返回 9B `OP_WM_HINGE`（含 opcode）；无拓扑、无铰链 sink 或
    /// 非铰链动效时返回 None。调用方可把结果直接发给 WM，不需要知道 sink 的
    /// 具体类型；同一 `now_ns` 也会被随后 `render_text_frame` 的 sink tick 使用。
    pub fn wm_hinge_req(&self, now_ns: u64, out: &mut [u8; 9]) -> Option<usize> {
        let band = self.display_topology()?.hinge;
        for sink in self.motion_sinks.iter().filter_map(|s| s.as_deref()) {
            if let Some(wire) = sink.wm_hinge_req(&band, now_ns) {
                out.copy_from_slice(&wire);
                return Some(out.len());
            }
        }
        None
    }

    /// 从 WM/传感器回灌当前折叠角；返回实际 retarget 的 sink 数量。
    pub fn retarget_hinge(&mut self, angle_deg: u16, now_ns: u64) -> usize {
        let mut n = 0;
        for sink in self.motion_sinks.iter_mut().filter_map(|s| s.as_deref_mut()) {
            if sink.retarget_hinge(angle_deg, now_ns) {
                n += 1;
            }
        }
        n
    }

    /// G1 刀 1：帧推进——对每个 active sink 调 `apply`，完成的 sink `finish` 后出槽。
    /// 返回是否有 sink 在飞（参与 `anim_on`——有 sink 时帧算"动效占用"）。
    /// `take` 出槽再 `apply(&mut *self)`——sink 指向应用侧 static，不与 self 别名；
    /// 取出后 `self` 的 `&mut` 不与 `motion_sinks[i]` 冲突。
    pub(crate) fn step_motion_sinks(&mut self, now_ns: u64) -> bool {
        let mut any = false;
        for i in 0..motion::MOTION_SINKS_MAX {
            let Some(sink) = self.motion_sinks[i].take() else { continue };
            if !sink.active() {
                continue; // 已死的 sink 直接释放槽（不再放回）
            }
            let target: &mut dyn motion::MotionTarget = self;
            sink.apply(target, now_ns);
            if sink.active() {
                self.motion_sinks[i] = Some(sink);
                any = true;
            } else {
                sink.finish();
            }
        }
        any
    }

    // —— 帧循环 ——

    pub fn set_vsync(&mut self, period_ns: u64, phase_ns: u64) {
        // 周期 = 协商倒数；phase = UI/合成错相注入位（对齐条 12）。
        self.vsync_period_ns = period_ns;
        self.vsync_phase_ns = phase_ns;
    }

    pub fn vsync(&self) -> (u64, u64) {
        (self.vsync_period_ns, self.vsync_phase_ns)
    }

    fn rate_hz(&self) -> u8 {
        if self.vsync_period_ns == 0 {
            return 0;
        }
        let hz = (1_000_000_000u64 + self.vsync_period_ns / 2) / self.vsync_period_ns;
        let b = self.motion_budget();
        let cap = u64::from(b.fps_cap);
        let cap = if !b.enabled { 0 } else if cap == 0 { u64::MAX } else { cap };
        hz.min(cap).min(u64::from(u8::MAX)) as u8
    }

    pub fn render_frame<'a>(
        &mut self,
        now_ns: u64,
        scratch: &'a mut [GlyphPos],
        enc: &mut CommandEncoder<'a>,
    ) -> frame::FrameOutcome {
        self.render_frame_impl(now_ns, scratch, None, enc)
    }

    /// [`Ui::render_frame`] 的矢量文字形：文字经文字引擎（[`Ui::set_text_engine`]
    /// 装的那个）量与画，`text` 是宿主递进来的作画暂存区——它的 `'a` 与
    /// `enc` 同寿命，命令表里的字形蒙版引用钉在它的字节片上，提交完这一帧
    /// 才能再动。引擎不在位时文字照点阵画。
    ///
    /// `text.bytes` 同时是字形存储区：递了落笔清单（`text.glyphs` 非空）且字节片
    /// 够大时文字走字形存储那一路——字形蒙版跨帧留在这片字节里，宿主每帧递
    /// 同一片、不清它；文字再多也不退点阵（见 `paint::GlyphStore`）。
    pub fn render_text_frame<'a>(
        &mut self,
        now_ns: u64,
        scratch: &'a mut [GlyphPos],
        text: TextScratch<'a>,
        enc: &mut CommandEncoder<'a>,
    ) -> frame::FrameOutcome {
        self.render_frame_impl(now_ns, scratch, Some(text), enc)
    }

    fn render_frame_impl<'a>(
        &mut self,
        now_ns: u64,
        scratch: &'a mut [GlyphPos],
        text: Option<TextScratch<'a>>,
        enc: &mut CommandEncoder<'a>,
    ) -> frame::FrameOutcome {
        // 输入与回执可跨队列抵达；过时采样不倒放时间线，不让下拍重复积分。
        let now_ns = now_ns.max(self.last_now_ns);
        // 逐槽终止失联回执，不依赖真正进过 Idle：持续动画或新输入也可能跨过截止。
        // 只收回遥测匹配槽，不虚构服务端信用。交换删除后复核换来的槽。
        let mut i = 0;
        while i < self.inflight_n {
            if now_ns.saturating_sub(self.inflight[i].2) / 1_000_000 > IDLE_AFTER_MS {
                self.inflight_n -= 1;
                self.inflight[i] = self.inflight[self.inflight_n];
            } else { i += 1; }
        }
        // doFrame 序列（§3.8）：anim tick → layout → paint → 遥测 → 相位推进。
        // D17：anim damage 经 viewport clip——tick 收 vp_w/vp_h。
        // B 面（S7 段E D1）：Layout 型动画产 (slot, mask) 入 staging——
        // tick 后、relayout 前统一 apply_change 分派（帧内时序锚），三
        // 漏斗 dirty/damage 无第三套语义；A 面 tick 直写现状保持。
        #[cfg(feature = "s7")]
        let mut staging = anim::AnimStaging::new();
        let budget = self.motion_budget();
        let anim_on = anim::tick(
            &mut self.anims,
            &mut self.nodes,
            &mut self.damage,
            now_ns,
            self.vp_w,
            self.vp_h,
            budget,
            #[cfg(feature = "s7")]
            &mut staging,
            &mut self.opacity,
            &mut self.opacity_n,
        );
        let spring_on = anim::spring_tick(
            &mut self.springs,
            &mut self.nodes,
            &mut self.damage,
            now_ns,
            self.vp_w,
            self.vp_h,
            budget,
            #[cfg(feature = "s7")]
            &mut staging,
            &mut self.opacity,
            &mut self.opacity_n,
        );
        // G1 刀 1：应用动效 sink 与 anim/spring 同帧推进——在 tick 之后、damage 判定之前。
        let sink_on = self.step_motion_sinks(now_ns);
        let anim_on = anim_on || spring_on || sink_on;
        #[cfg(feature = "s7")]
        for k in 0..staging.n {
            let (slot, m) = staging.items[k];
            self.apply_change(slot as usize, m);
        }
        // 空集 wake 的 FULL 兜底在 layout 之前落：同拍输入/on_msgs/动画已
        // 标出精确 damage 时保精确矩形（空集才整屏）；首靴/纯 wake 仍 FULL。
        self.take_pending_wake_full();
        let metrics = metrics_of(&self.te, self.tm);
        let _stat = layout::relayout(
            &mut self.nodes,
            &self.node_faces,
            self.vp_w,
            self.vp_h,
            &mut self.damage,
            &self.free_stack[..self.free_count],
            metrics,
            self.icons,
            self.symbols,
            layout::Constraints::Viewport,
            self.density,
            self.font_scale,
            &self.flex_map[..self.flex_map_n],
            &layout::RootGuide {
                insets: self.insets,
                bleed: &self.bleed[..self.bleed_n],
            },
            &mut self.text_wrap,
        );
        let drew = !self.damage.is_empty(); // 无 damage 不提交（对齐条 6）
        let report = if drew && self.root_slot != NONE {
            // 快照都先取齐再借引擎：引擎槽的可变借用要一直活到调用结束。
            let (pressed, texts, focus_slot) =
                (self.pressed_snapshot(), self.input_texts_snapshot(), self.focus_slot());
            let engine = if text.is_some() { self.te.as_deref_mut() } else { None };
            let text = text.unwrap_or(TextScratch::none());
            let (report, side) = paint::paint(
                &self.nodes,
                &self.node_faces,
                self.root_slot,
                self.paint_scope.as_ref(),
                &self.opacity[..self.opacity_n],
                (self.vp_w, self.vp_h),
                &self.damage,
                paint::Scratch::new(
                    scratch,
                    text,
                    engine,
                    self.text_store_used,
                    self.text_store_serial,
                    self.density,
                    self.font_scale,
                    self.radius_scale,
                    self.text_wrap,
                ),
                enc,
                self.icons, // D28 槽取传
                self.symbols,
                &pressed,
                focus_slot,
                &texts,
                &theme::Tokens::pick(self.theme), // 双档取色（维八暗色刀）
            );
            self.text_store_used = side.store_used;
            self.edit_geo = side.edit_geo;
            self.text_tally.runs += side.tally.runs;
            self.text_tally.merged += side.tally.merged;
            self.text_tally.fallbacks += side.tally.fallbacks;
            report
        } else {
            paint::PaintReport { cmds: 0, drawn_px: 0, culled: 0, overdraw_x256: 0 }
        };
        let dmg = core::mem::replace(&mut self.damage, damage::DamageSet::new());
        // expected 轨单源 frame.rs（拍沿含沿不欠拍；phase mod 归一容忍
        // 敌意 phase ≥ period）。
        let expected = frame::next_vsync_tick(now_ns, self.vsync_period_ns, self.vsync_phase_ns);
        // 起振延迟遥测（增件②——Weston「extra vblank」可观测）：
        // 首帧晚过 wake 锚 tick 即迟到。
        if let Some(anchor) = self.spinup_anchor.take() {
            if now_ns > anchor {
                self.telem.bump_spinup_late();
            }
        }
        let rec = telemetry::FrameRec {
            seq: self.seq,
            input_ts_ns: self.last_input_ts_ns,
            frame_begin_ns: now_ns,
            frame_end_ns: now_ns, // 引擎无钟——单时刻帧；真耗时 embedder 双打点（GUI-9）
            expected_ns: expected,
            actual_ns: 0, // actual 轨 note_presented 回填
            presented: false,
            discarded: false,
            damage_full: dmg.full,
            damage_rects: dmg.count,
            damage_adds: dmg.adds,
            relayout_ns: 0, // 引擎无钟——host bench 双打点（见字段注）
            overdraw_x256: report.overdraw_x256,
            jank: false,
        };
        self.telem.record(rec);
        self.submission = drew.then_some(self.seq);
        self.last_expected_ns = expected;
        self.seq = self.seq.wrapping_add(1);
        if drew || anim_on || self.input_n > 0 {
            self.last_work_ns = now_ns;
        }
        let idle_ms = if now_ns >= self.last_work_ns {
            (now_ns - self.last_work_ns) / 1_000_000
        } else {
            0
        };
        let sig = frame::FrameSignals {
            damage: drew,
            anim: anim_on,
            input: self.input_n > 0,
            present_pending: self.inflight_n > 0, // 在途帧回调未清 → SETTLE
        };
        self.phase = frame::next_phase(self.phase, sig, idle_ms);
        self.last_now_ns = now_ns;
        if !drew {
            // 跳过帧（damage 空）不提交（对齐条 6）——rate_hint 诚实填
            // 0：无提交的帧无帧率话语权（frame.rs 字段注/对齐条 12）。
            return frame::FrameOutcome::skipped(expected);
        }
        frame::FrameOutcome {
            drew,
            damage: dmg,
            expected_present_ns: expected,
            deadline_ns: expected,
            rate_hint_hz: self.rate_hz(),
        }
    }

    pub fn frame_phase(&self) -> frame::FramePhase {
        self.phase
    }

    // 延迟和整数平台期仅持有下一变化闹钟；近两拍保留起振提前量，
    // 避免短序列切换 sticky 票。任何一个需要逐拍采样的轨道都可否决休眠。
    fn deferred_motion(&self) -> Option<u64> {
        if self.phase != frame::FramePhase::Run || self.input_n != 0 || self.spinup_anchor.is_some()
            || !self.damage.is_empty() || self.gesture.any_dragging() || !self.anim_active() { return None; }
        let budget = self.motion_budget();
        if !budget.enabled { return None; }
        let now = self.last_now_ns;
        // lead = 2×vsync——"距下一变化 ≤ lead 就该醒，否则睡到那个变化"。**不用**
        // `motion_interval_ns()`（含 30Hz 落画门 33.3ms——lead 会变 66ms 吞掉慢弹簧的
        // 50ms 首像素）。`slow_spring_defers_until_a_real_pixel`：50ms > 33ms → 睡到 50ms；
        // `run_wakeup_min`：anim 期限 ≤ lead → 让位给主路径。
        let lead = self.vsync_period_ns.saturating_mul(2);
        // None = 没有轨道给出期限；Some(MAX) = 真实的饱和时间线终点。
        // 两者混用会让极慢动画每帧空醒，或让没有期限的 sink 永远不再推进。
        let mut next: Option<u64> = None;
        for a in self.anims.iter().flatten() {
            let due = anim::quiet_until(a, &self.nodes, now, lead)?;
            next = Some(next.map_or(due, |t| t.min(due)));
        }
        for sp in self.springs.iter().flatten() {
            let due = sp.quiet_until(&self.nodes, now, budget)?;
            if due.saturating_sub(now) <= lead { return None; }
            next = Some(next.map_or(due, |t| t.min(due)));
        }
        // 活跃自定义 sink 没有明确的静默承诺时，不能只跟随另一条慢动画睡眠。
        for s in self.motion_sinks.iter().filter_map(|s| s.as_deref()).filter(|s| s.active()) {
            let due = s.next_change_ns(now)?;
            next = Some(next.map_or(due, |t| t.min(due)));
        }
        next.filter(|t| t.saturating_sub(now) > lead)
    }

    /// 帧泵的自动采样门。未到期且无新输入、无脏区时不让其它事件提前消费动效帧。
    /// 显式 render_frame 始终按调用者给定的时刻求值。
    pub fn can_defer_motion_frame(&self, now_ns: u64) -> bool {
        self.phase == frame::FramePhase::Run && self.input_n == 0 && self.spinup_anchor.is_none()
            && self.damage.is_empty() && !self.gesture.any_dragging() && self.anim_active()
            && self.next_wakeup().is_some_and(|deadline| now_ns < deadline)
    }

    pub fn next_wakeup(&self) -> Option<u64> {
        // None = IDLE（撤软 vsync 定时器、睡事件——R3 对策）。单源委托
        // frame::next_wakeup：Run = min(vsync 拍点, 动画期限, 强降闹钟)、
        // Settle = 强降闹钟（在途回调迟到的兜底醒——§3.8）。
        if let Some(start) = self.deferred_motion() { return Some(start); }
        let budget = self.motion_budget();
        let anim_deadline = self.anims.iter().flatten().map(|a| {
            // 混合时间线不让低频采样越过临近的首帧；同一时刻已采样则等终点。
            if a.start_ns > self.last_now_ns { a.start_ns } else { a.start_ns.saturating_add(a.dur_ns) }
        }).chain(self.springs.iter().flatten().filter_map(|sp| sp.deadline(budget)))
            .chain(self.motion_sinks.iter().filter_map(|s| s.as_deref()).filter(|s| s.active()).filter_map(|s| s.next_change_ns(self.last_now_ns)))
            .min();
        // 单改投票不会减少软件时钟唤醒。降帧仅约束自动动画，输入和主动 wake 仍即时响应。
        let sampled_motion = self.phase == frame::FramePhase::Run && self.input_n == 0
            && self.spinup_anchor.is_none() && self.damage.is_empty() && self.anim_active();
        if sampled_motion {
            let b = budget;
            if anim_deadline.is_some_and(|end| end <= self.last_now_ns) { return Some(self.last_now_ns); }
            if !b.enabled || (!b.springs && self.springs.iter().any(Option::is_some)) {
                return Some(self.last_now_ns); // 降级收口：立刻交付终态
            }
            if b.fps_cap != 0 && b.fps_cap != u16::MAX {
                let min_interval = 1_000_000_000 / u64::from(b.fps_cap);
                if min_interval > self.vsync_period_ns {
                    let due = self.last_now_ns.saturating_add(min_interval);
                    return Some(due.min(anim_deadline.unwrap_or(u64::MAX)).max(self.last_now_ns));
                }
            }
        }
        // next_vsync_tick 含沿，适合起振；已采过的动画须从拍沿后再找下一拍。
        let mut now = self.last_now_ns;
        if sampled_motion {
            if self.vsync_period_ns == 0 {
                let due = now.saturating_add(DEFAULT_VSYNC_PERIOD_NS);
                return Some(due.min(anim_deadline.unwrap_or(u64::MAX)).max(now));
            }
            now = now.saturating_add(1);
        }
        frame::next_wakeup(
            self.phase,
            now,
            self.last_work_ns,
            self.vsync_period_ns,
            self.vsync_phase_ns,
            anim_deadline,
        )
    }

    /// Idle→Run 起振（立即渲不欠拍）+ 起振遥测。
    ///
    /// **damage 契约（触摸响应设计 v1.0 A′/规则 15 铁律 3）**：输入驱动
    /// 的 wake **不放大 damage**——调用序必须让 press_react/widget_react
    /// 先标出精确矩形再 wake（生产面 = [`Self::pump_input_at`] 内建
    /// pump→wake 时序；手工起振面同样先 pump 后 wake）。已有脏区时保
    /// 既有矩形集，**确无任何 damage 才兜底 FULL**（「不欠拍」节奏契约
    /// ——点壁纸等无视觉变化面仍出一帧，起振遥测口径不漂）。
    pub fn wake(&mut self, now_ns: u64) {
        let now_ns = now_ns.max(self.last_now_ns);
        // IDLE→Run 立即渲不欠拍 + 起振遥测。
        if self.phase == frame::FramePhase::Idle {
            self.telem.bump_idle_exits();
        }
        self.telem.bump_wakes();
        self.phase = frame::FramePhase::Run;
        self.last_work_ns = now_ns;
        self.last_now_ns = now_ns;
        // 下一帧必有产出（不欠拍）——**条件化 FULL**：已有脏区时保留既有
        // 矩形集（增量 wake 不把局部脏放大成整屏；空集才置 FULL——修
        // 复轮 finding 9：无条件 FULL 会吞掉先前 invalidate 的精确脏区）。
        self.wake_full_pending = false;
        if self.damage.is_empty() {
            self.damage.add_full();
        }
        self.spinup_anchor =
            Some(frame::next_vsync_tick(now_ns, self.vsync_period_ns, self.vsync_phase_ns));
    }

    /// 输入泵/应用输入事件用：起振与 [`Self::wake`] 同，但空 damage 的 FULL
    /// 兜底推迟到下一次 render 前落盘——同一拍稍后的 Msg 处理（翻页跟手、
    /// 列表滚动、点击扩散）若标出精确脏区，就保精确矩形而不是整屏重画。
    pub fn wake_deferred(&mut self, now_ns: u64) {
        let now_ns = now_ns.max(self.last_now_ns);
        if self.phase == frame::FramePhase::Idle {
            self.telem.bump_idle_exits();
        }
        self.telem.bump_wakes();
        self.phase = frame::FramePhase::Run;
        self.last_work_ns = now_ns;
        self.last_now_ns = now_ns;
        if self.damage.is_empty() {
            self.wake_full_pending = true;
        } else {
            self.wake_full_pending = false;
        }
        self.spinup_anchor =
            Some(frame::next_vsync_tick(now_ns, self.vsync_period_ns, self.vsync_phase_ns));
    }

    fn take_pending_wake_full(&mut self) {
        if self.wake_full_pending {
            self.wake_full_pending = false;
            if self.damage.is_empty() {
                self.damage.add_full();
            }
        }
    }

    pub fn note_submitted(&mut self) {
        // credits 簿记单源 frame.rs（≤CREDITS_MAX——不轰炸，对齐条 8）。
        // 门返回值丢弃：note_submitted 是「已提交」事后记账（提交与否的
        // 门由 embedder 提交前自查——backpressure 是义务不是建议）；帽
        // 满时 outstanding 不再增，漂移由 note_presented 应答重同步收口
        // （显示服务报的剩余信用是真值源）。
        let Some(seq) = self.submission.take() else { return };
        if self.inflight[..self.inflight_n].iter().any(|&(s, _, _)| s == seq) { return; }
        let _ = self.credits.submit();
        if self.inflight_n < self.inflight.len() {
            self.inflight[self.inflight_n] = (seq, self.last_expected_ns, self.last_now_ns);
            self.inflight_n += 1;
        }
    }

    pub fn note_presented(&mut self, seq: u32, presented_ns: u64, status: u8, credits_remaining: u8) {
        // actual 轨 + SETTLE→IDLE 确认 + jank 判定（超半周期 deadline_miss）。
        let mut found = None;
        let mut i = 0usize;
        while i < self.inflight_n {
            if self.inflight[i].0 == seq {
                found = Some(i);
                break;
            }
            i += 1;
        }
        if let Some(i) = found {
            let expected = self.inflight[i].1;
            let deadline = expected.checked_add(self.vsync_period_ns / 2);
            let jank = match deadline {
                Some(d) => presented_ns > d,
                None => false,
            };
            if status == FRAME_PRESENTED {
                self.motion_limits.presented(presented_ns, expected, jank);
            }
            self.telem.fill_presented(
                seq,
                presented_ns,
                status == FRAME_PRESENTED,
                status == FRAME_DISCARDED,
                jank,
            );
            self.inflight_n -= 1;
            self.inflight[i] = self.inflight[self.inflight_n]; // swap-remove（序无义）
        }
        // 背压重同步：显示服务报的**剩余信用**是真值源（outstanding =
        // MAX − remaining；未知应答不猜测——对齐条 8）。
        self.credits.on_presented(credits_remaining);
    }

    pub fn note_frame_timing(
        &mut self,
        seq: u32,
        presented_ns: u64,
        refresh_ns: u32,
        status: u8,
        credits_remaining: u8,
    ) {
        // P3 呈现回执消费（刀4——遥测第一个读者）：回执周期 = 呈现服务
        // 单源真相，先纠本地 vsync 基再走 note_presented 同轨回填。
        // 采纳面：LTPO 切档后 embedder 的静态 estimate 过期是 jank 误判
        // 主源（60↔120 切档 deadline 差一倍）；actual 轨用回执拍点而非
        // embedder 本地读钟——呈现时刻单源化。refresh_ns=0 = 服务端无
        // 真相值（防御面）——不采纳，仅回填。
        if refresh_ns != 0 && status == FRAME_PRESENTED
            && self.motion_limits.newer(presented_ns)
            && self.inflight[..self.inflight_n].iter().any(|&(s, _, _)| s == seq)
        {
            self.vsync_period_ns = refresh_ns as u64;
        }
        self.note_presented(seq, presented_ns, status, credits_remaining);
    }

    pub fn vote_hint(&self) -> frame::VoteBallot {
        // 票面单源 frame::ballot_for（场景定值表 §3.8；仲裁在显示服务
        // ——对齐条 12，产票不仲裁）。三信号：动画表活跃 / 手势拖拽进
        // 行中（interacting 第三信号——非拖按住不算）/ 帧循环 Idle；随票
        // 携渲染域像素数（B2b——高像素域 ballot_for 内 preferred/max 钳
        // 60，120 档在软渲染下结构性不可达）。
        let mut vote = frame::ballot_for(
            self.anim_active(),
            self.gesture.any_dragging(),
            self.phase == frame::FramePhase::Idle || self.deferred_motion().is_some(),
            self.vp_w as u64 * self.vp_h as u64,
        );
        // 两个 0 要分：`enabled=false` 的 0（E0 熄屏/Reduce Motion）= 刷 0 帧；
        // `enabled=true` 的 0（未设 plan）= 不帽。
        let b = self.motion_budget();
        let (cap, capped) = if !b.enabled { (0u16, true) } else if b.fps_cap == 0 { (0, false) } else { (b.fps_cap, true) };
        if capped {
            vote.max_hz = vote.max_hz.min(cap);
            vote.preferred_hz = vote.preferred_hz.min(cap);
            vote.min_hz = vote.min_hz.min(cap);
        }
        vote
    }

    // —— AST 双入口（入口②） ——

    pub fn encode_desc(&self, out: &mut [u8]) -> Result<usize, desc::AstError> {
        // 无根树 → Ok(0)（空流；apply 空流 Truncated 拒——空树不可重建根）。
        // a11y 表透传（D12——A11Y 块唯一发射源）。
        desc::encode_tree(&self.nodes, self.root_slot, &self.a11y, out)
    }

    pub fn apply_desc(&mut self, src: &[u8]) -> Result<(), desc::AstError> {
        // 整树重建 + FULL damage；拒面零半执行（失败重建空场）。
        // reset_arena 已清 a11y 表（满帽拒绝的半落条目随重建归零）。
        self.reset_arena();
        match desc::apply_tree(src, &mut self.nodes, &mut self.gens, &mut self.root_slot, &mut self.a11y)
        {
            Ok(()) => {
                // desc::apply_tree 绕过 alloc_slot 直接往 nodes 填槽；重筑空闲栈只收空槽，
                // 避免后续 add() 弹出槽 0 把根节点或已建子树覆写毁树。
                self.free_count = 0;
                let mut i = N;
                while i > 0 {
                    i -= 1;
                    if self.nodes[i].is_none() {
                        self.free_stack[self.free_count] = i as u32;
                        self.free_count += 1;
                    }
                }
                self.damage.add_full();
                Ok(())
            }
            Err(e) => {
                self.reset_arena();
                Err(e)
            }
        }
    }

    // —— 依赖骨架（v1 记录不消费——失效仍视图级 Invalidate，裁决不跳步） ——

    pub fn dep_bind(&mut self, node: NodeId, dep: dep::DepId) -> Result<(), UiError> {
        // 单源委托 dep::DepTable：同边重复 bind 幂等 Ok（不重复占槽）、
        // 满帽 DepFull loud（§3.10）；liveness 校验在本入口。
        self.slot_of(node)?; // 悬空 id loud
        self.deps.bind(node, dep)
    }

    pub fn dep_dependents(&self, dep: dep::DepId, out: &mut [NodeId]) -> usize {
        // 表侧查询 + liveness 过滤；返回**存活依赖总数**（可 > out.len()
        // ——调用方以返回值判截断，零分配哨兵面不静默缩水）。
        let mut tmp = [NodeId(0); DEP_EDGES_MAX];
        let total = self.deps.dependents(dep, &mut tmp);
        let mut n = 0usize;
        for k in 0..total {
            let nid = tmp[k];
            if self.slot_of(nid).is_ok() {
                if n < out.len() {
                    out[n] = nid;
                }
                n += 1;
            }
        }
        n
    }

    pub fn telemetry(&self) -> &telemetry::Telemetry {
        &self.telem
    }
}

#[cfg(test)]
mod opacity_tests {
    //! 节点不透明度侧表的内部面（集成测试 `tests/opacity.rs` 只能用公共 API，看不到槽位与表长）。
    use super::{NodeId, Ui};
    use crate::desc::{Props, RectProps, ViewKind, ViewSpec};
    use berry_gfx::cmd::Color;

    fn rect(r: u8, g: u8, b: u8) -> ViewSpec {
        ViewSpec {
            kind: ViewKind::Rect,
                        key: 0,
            props: Props::Rect(RectProps { bg: Color { r, g, b }, w: Some(8), h: Some(8), radius: 0 }),
        }
    }

    fn slot(n: NodeId) -> u32 {
        n.0 & 0xFFFF
    }

    const INK: Color = Color { r: 1, g: 2, b: 3 };

    fn flat_rect() -> ViewSpec {
        rect(INK.r, INK.g, INK.b)
    }

    // —— 表的形：登记顺序、更新原位、取消压实、悬空与满表不占位 ——
    #[test]
    fn table_keeps_registration_order_and_compacts_in_place() {
        let mut ui = Ui::<16>::new(64, 64);
        let root = ui.root();
        let a = ui.add(root, flat_rect()).unwrap();
        let b = ui.add(root, flat_rect()).unwrap();
        assert_eq!(ui.opacity_n, 0, "starts empty");
        ui.set_opacity(b, 200).unwrap();
        ui.set_opacity(a, 100).unwrap();
        assert_eq!(ui.opacity_n, 2);
        assert_eq!([ui.opacity[0], ui.opacity[1]], [(b, 200), (a, 100)], "registration order");
        ui.set_opacity(b, 210).unwrap();
        assert_eq!(ui.opacity_n, 2, "an update takes no new slot");
        assert_eq!(ui.opacity[0], (b, 210));
        ui.set_opacity(a, 255).unwrap();
        assert_eq!(ui.opacity_n, 1, "cancelling drops the entry");
        assert_eq!(ui.opacity[0], (b, 210), "the rest is compacted in place");
        ui.set_opacity(a, 255).unwrap();
        assert_eq!(ui.opacity_n, 1, "cancelling an unregistered node is a no-op");
    }

    // —— 满表 loud；被拒不占位 ——
    #[test]
    fn full_table_refuses_new_registrations_only() {
        let mut ui = Ui::<96>::new(64, 64);
        let root = ui.root();
        let nodes: Vec<NodeId> = (0..70).map(|_| ui.add(root, flat_rect()).unwrap()).collect();
        for n in nodes.iter().take(super::OPACITY_MAX) {
            ui.set_opacity(*n, 7).unwrap();
        }
        assert_eq!(ui.opacity_n, super::OPACITY_MAX);
        assert_eq!(ui.set_opacity(nodes[super::OPACITY_MAX], 7), Err(super::UiError::NodeFull));
        assert_eq!(ui.opacity_n, super::OPACITY_MAX, "the refusal leaves no half entry");
        ui.set_opacity(nodes[0], 9).unwrap();
        assert_eq!(ui.opacity_n, super::OPACITY_MAX, "updates still fit");
        ui.set_opacity(nodes[0], 255).unwrap();
        ui.set_opacity(nodes[super::OPACITY_MAX], 7).unwrap();
        assert_eq!(ui.opacity_n, super::OPACITY_MAX);
    }

    // —— 子树清：条目跟着走、帽位回收；复用槽位的新节点不继承；整树重建清表 ——
    #[test]
    fn removing_a_subtree_drops_entries_and_frees_slots() {
        let mut ui = Ui::<64>::new(64, 64);
        let root = ui.root();
        let a = ui.add(root, flat_rect()).unwrap();
        let _b = ui.add(root, flat_rect()).unwrap();
        let c = ui.add(root, flat_rect()).unwrap();
        ui.set_opacity(a, 128).unwrap();
        ui.set_opacity(c, 64).unwrap();
        assert_eq!(ui.opacity_n, 2);
        ui.remove(c).unwrap();
        assert_eq!(ui.opacity_n, 1, "the removed node's entry is gone");
        assert_eq!(ui.opacity[0], (a, 128), "the rest is compacted in place");
        assert_eq!(ui.opacity(c), 255, "a dangling handle reads as opaque");
        let d = ui.add(root, flat_rect()).unwrap();
        assert_eq!(slot(d), slot(c), "the freed slot is reused (precondition of this test)");
        assert_ne!(d, c, "with a new generation");
        assert_eq!(ui.opacity(d), 255, "a node reusing a slot inherits nothing");
        // 整树重建清表。
        let mut buf = [0u8; 2048];
        let n = ui.encode_desc(&mut buf).unwrap();
        ui.apply_desc(&buf[..n]).unwrap();
        assert_eq!(ui.opacity_n, 0, "rebuilding the tree clears the table");
    }

    // —— 同值 set_opacity 是空操作（零新增 damage）；apply_desc 重建整树同时清空弹簧表 ——
    #[test]
    fn set_opacity_same_value_is_noop_and_apply_desc_clears_springs() {
        let mut ui = Ui::<32>::new(64, 64);
        let root = ui.root();
        let a = ui.add(root, flat_rect()).unwrap();
        ui.layout();
        let _ = ui.drain_damage();
        // 未登记节点设 255：无变化，零 damage。
        ui.set_opacity(a, 255).unwrap();
        assert!(ui.drain_damage().is_empty(), "unregistered -> 255 must produce zero damage");
        // 改为 128：有变化，标脏；再设同一个 128：零 damage。
        ui.set_opacity(a, 128).unwrap();
        assert!(!ui.drain_damage().is_empty(), "255 -> 128 must damage subtree");
        ui.set_opacity(a, 128).unwrap();
        assert!(ui.drain_damage().is_empty(), "128 -> 128 must produce zero damage");

        // 装满 ANIM_MAX 条弹簧，经 apply_desc 重建整树后弹簧表须随之整清（不再 AnimFull）。
        for _ in 0..super::ANIM_MAX {
            ui.spring_add(crate::anim::SpringProp::new(
                a,
                crate::anim::AnimProp::OffsetX,
                0,
                20,
                0,
                crate::anim::SpringPreset::Smooth,
            ))
            .unwrap();
        }
        let mut buf = [0u8; 2048];
        let n = ui.encode_desc(&mut buf).unwrap();
        ui.apply_desc(&buf[..n]).unwrap();
        assert!(ui.springs.iter().all(Option::is_none), "apply_desc must clear springs table");
        let r2 = ui.root();
        let b = ui.add(r2, flat_rect()).unwrap();
        ui.spring_add(crate::anim::SpringProp::new(
            b,
            crate::anim::AnimProp::OffsetX,
            0,
            10,
            0,
            crate::anim::SpringPreset::Smooth,
        ))
        .expect("spring_add must succeed after apply_desc rebuild");
    }

    fn fill_colors(dl: &berry_gfx::cmd::DisplayList<'_>) -> Vec<(berry_gfx::cmd::Rect, berry_gfx::cmd::Color)> {
        dl.iter()
            .filter_map(|c| match c {
                berry_gfx::cmd::Cmd::FillRect { rect, paint } => Some((*rect, paint.color)),
                _ => None,
            })
            .collect()
    }

    fn sole_rect_color(ui: &mut Ui<32>, now_ns: u64) -> berry_gfx::cmd::Color {
        let mut enc = berry_gfx::cmd::CommandEncoder::new();
        let mut scratch = [berry_gfx::cmd::GlyphPos { ch: 0, x: 0, y: 0 }; 16];
        let _ = ui.render_frame(now_ns, &mut scratch, &mut enc);
        let fills = fill_colors(&enc.finish());
        assert_eq!(fills.len(), 1, "exactly one FillRect: {fills:?}");
        fills[0].1
    }

    fn pump(ui: &mut Ui<32>, phase: u8, x: u32, y: u32, ts: u64) -> Vec<crate::desc::Msg> {
        ui.push_pointer(crate::hit::PtrEvent::from_wire(phase, 0, x, y, ts, 0, 0)).unwrap();
        ui.pump_input(0).iter().copied().collect()
    }

    const PRESSED_COLOR: berry_gfx::cmd::Color = berry_gfx::cmd::Color { r: 0x40, g: 0x40, b: 0x40 };

    /// Press followed by drag (DragStart -> DragEnd without Release) must restore the pressed face.
    #[test]
    fn drag_end_and_cancel_restore_the_pressed_face() {
        // DragStart / DragEnd: press -> drag past slop -> lift.
        let mut ui = Ui::<32>::new(100, 100);
        let root = ui.root();
        let a = ui.add(root, flat_rect()).unwrap();
        ui.layout();
        let _ = ui.drain_damage();
        ui.set_press_map(&[(a, a)]).unwrap();
        assert!(matches!(pump(&mut ui, berry_guiproto::PHASE_DOWN, 5, 5, 1)[0], crate::desc::Msg::Press { .. }));
        assert_eq!(sole_rect_color(&mut ui, 100), PRESSED_COLOR, "press swaps bg");
        let m = pump(&mut ui, berry_guiproto::PHASE_MOVE, 40, 5, 2);
        assert!(matches!(m[0], crate::desc::Msg::DragStart { .. }), "drag starts");
        let m = pump(&mut ui, berry_guiproto::PHASE_UP, 40, 5, 3);
        assert!(matches!(m[0], crate::desc::Msg::DragEnd { .. }) && m.len() == 1, "lift emits DragEnd only: {m:?}");
        ui.wake(200);
        assert_eq!(sole_rect_color(&mut ui, 200), INK, "drag must restore original bg");
        // Subsequent press/release still restores original bg (not PRESSED_COLOR).
        pump(&mut ui, berry_guiproto::PHASE_DOWN, 5, 5, 4);
        assert_eq!(sole_rect_color(&mut ui, 300), PRESSED_COLOR);
        pump(&mut ui, berry_guiproto::PHASE_UP, 6, 5, 5);
        assert_eq!(sole_rect_color(&mut ui, 400), INK, "second tap restores original bg");

        // Cancel during drag: DragEnd + Cancel in same pump.
        let mut ui = Ui::<32>::new(100, 100);
        let root = ui.root();
        let a = ui.add(root, flat_rect()).unwrap();
        ui.layout();
        let _ = ui.drain_damage();
        ui.set_press_map(&[(a, a)]).unwrap();
        pump(&mut ui, berry_guiproto::PHASE_DOWN, 5, 5, 1);
        pump(&mut ui, berry_guiproto::PHASE_MOVE, 40, 5, 2);
        let m = pump(&mut ui, berry_guiproto::PHASE_CANCEL, 40, 5, 3);
        assert_eq!(m.len(), 2, "cancel while dragging emits DragEnd + Cancel");
        ui.wake(500);
        assert_eq!(sole_rect_color(&mut ui, 500), INK, "cancel restores original bg");
    }

    /// Replacing press_map while an entry is pressed must restore its visual first.
    #[test]
    fn press_map_replacement_while_pressed_restores_the_face() {
        let mut ui = Ui::<32>::new(100, 100);
        let root = ui.root();
        let a = ui.add(root, flat_rect()).unwrap();
        ui.layout();
        let _ = ui.drain_damage();
        ui.set_press_map(&[(a, a)]).unwrap();
        pump(&mut ui, berry_guiproto::PHASE_DOWN, 5, 5, 1);
        assert_eq!(sole_rect_color(&mut ui, 100), PRESSED_COLOR, "press swaps bg");
        // Replace press_map while finger is still down.
        ui.set_press_map(&[(a, a)]).unwrap();
        assert!(!ui.drain_damage().is_empty(), "replacement must damage restored visual");
        ui.wake(200);
        assert_eq!(sole_rect_color(&mut ui, 200), INK, "replacement restores bg immediately");
        pump(&mut ui, berry_guiproto::PHASE_UP, 5, 5, 2);
        ui.wake(300);
        assert_eq!(sole_rect_color(&mut ui, 300), INK);
        // Subsequent press/release still restores original bg.
        pump(&mut ui, berry_guiproto::PHASE_DOWN, 5, 5, 3);
        assert_eq!(sole_rect_color(&mut ui, 400), PRESSED_COLOR);
        pump(&mut ui, berry_guiproto::PHASE_UP, 5, 5, 4);
        assert_eq!(sole_rect_color(&mut ui, 500), INK, "subsequent tap restores original bg");
    }

    /// Viewport size change (rotation / split / free-form window) invalidates the pointer
    /// coordinate space: an active press must be restored and the orphaned finger must
    /// not produce Release/Click on lift. Same-size set_viewport (inset-only update)
    /// must not disturb an in-flight press.
    #[test]
    fn viewport_resize_cancels_active_contacts() {
        let mut ui = Ui::<32>::new(100, 100);
        let root = ui.root();
        let a = ui.add(root, flat_rect()).unwrap();
        ui.layout();
        let _ = ui.drain_damage();
        ui.set_press_map(&[(a, a)]).unwrap();
        pump(&mut ui, berry_guiproto::PHASE_DOWN, 5, 5, 1);
        assert_eq!(sole_rect_color(&mut ui, 100), PRESSED_COLOR);
        ui.set_viewport(100, 100);
        assert_eq!(sole_rect_color(&mut ui, 150), PRESSED_COLOR, "same-size set_viewport keeps the press");
        ui.set_viewport(160, 100);
        ui.wake(200);
        assert_eq!(sole_rect_color(&mut ui, 200), INK, "resize restores the pressed face");
        let m = pump(&mut ui, berry_guiproto::PHASE_UP, 5, 5, 2);
        assert!(m.is_empty(), "no Release/Click for a contact cancelled by resize: {m:?}");
        // A fresh press in the new coordinate space works normally.
        pump(&mut ui, berry_guiproto::PHASE_DOWN, 5, 5, 3);
        assert_eq!(sole_rect_color(&mut ui, 300), PRESSED_COLOR);
        pump(&mut ui, berry_guiproto::PHASE_UP, 5, 5, 4);
        ui.wake(400);
        assert_eq!(sole_rect_color(&mut ui, 400), INK);
    }

    /// One pump buffers at most MSG_MAX messages. Three quick taps on one node emit
    /// Press/Release/Click ×2 + Press + Release + Click = 9, so the third Release/Click
    /// overflow; the gesture slot is released but press_react never saw the Release —
    /// the face stayed pressed forever. Lost messages now reconcile press visuals
    /// against the gesture's live contacts.
    #[test]
    fn triple_click_in_one_pump_restores_the_pressed_face() {
        let mut ui = Ui::<32>::new(100, 100);
        let root = ui.root();
        let a = ui.add(root, flat_rect()).unwrap();
        ui.layout();
        let _ = ui.drain_damage();
        ui.set_press_map(&[(a, a)]).unwrap();
        let mut ts = 1u64;
        for _ in 0..3 {
            ui.push_pointer(crate::hit::PtrEvent::from_wire(berry_guiproto::PHASE_DOWN, 0, 5, 5, ts, 0, 0)).unwrap();
            ts += 1;
            ui.push_pointer(crate::hit::PtrEvent::from_wire(berry_guiproto::PHASE_UP, 0, 5, 5, ts, 0, 0)).unwrap();
            ts += 1;
        }
        let msgs = ui.pump_input(0);
        assert_eq!(msgs.len(), crate::MSG_MAX, "buffer saturated by the triple tap");
        ui.wake(100);
        assert_eq!(sole_rect_color(&mut ui, 100), INK, "overflowed Release must not leave the face pressed");
        // A later plain tap still presses and restores.
        pump(&mut ui, berry_guiproto::PHASE_DOWN, 5, 5, 10);
        assert_eq!(sole_rect_color(&mut ui, 200), PRESSED_COLOR);
        pump(&mut ui, berry_guiproto::PHASE_UP, 5, 5, 11);
        ui.wake(300);
        assert_eq!(sole_rect_color(&mut ui, 300), INK);
    }

    /// Two fingers never share a resampling window: while pointer B drags right (214 → 260),
    /// a static MOVE from pointer A at x=10 lands between B's samples; with one shared
    /// window the resampler interpolated B's MOVE towards A (x < 214 — the drag jumped
    /// backwards) and polluted the DragMove coordinates.
    #[test]
    fn two_pointers_keep_separate_resampling_windows() {
        let mut ui = Ui::<32>::new(400, 400);
        let root = ui.root();
        // Fill the viewport (flat_rect is 8x8): both fingers must land on the node.
        let a = ui
            .add(
                root,
                ViewSpec { kind: ViewKind::Rect, key: 0, props: Props::Rect(RectProps { bg: INK, w: None, h: None, radius: 0 }) },
            )
            .unwrap();
        ui.layout();
        let _ = ui.drain_damage();
        ui.set_press_map(&[(a, a)]).unwrap();
        let ms = 1_000_000u64;
        let t0 = 1_000_000_000u64;
        let mut all: Vec<crate::desc::Msg> = Vec::new();
        let ev = |ui: &mut Ui<32>, phase: u8, ptr: u16, x: u32, ts: u64| {
            ui.push_pointer(crate::hit::PtrEvent::from_wire(phase, ptr, x, 5, ts, 0, 0)).unwrap();
        };
        ev(&mut ui, berry_guiproto::PHASE_DOWN, 0, 10, t0);
        ev(&mut ui, berry_guiproto::PHASE_DOWN, 1, 210, t0);
        let m1: Vec<crate::desc::Msg> = ui.pump_input(0).iter().copied().collect();
        assert!(m1.len() == 2, "two DOWNs -> two Press: {m1:?}");
        all.extend(m1);
        ev(&mut ui, berry_guiproto::PHASE_MOVE, 1, 214, t0 + 10 * ms);
        ev(&mut ui, berry_guiproto::PHASE_MOVE, 1, 230, t0 + 11 * ms);
        let m2: Vec<crate::desc::Msg> = ui.pump_input(0).iter().copied().collect();
        all.extend(m2);
        // Strictly increasing timestamps (a non-monotonic window is refused wholesale
        // by the resampler, which would mask the bug): B moves back, A is static in
        // between, B moves on.
        ev(&mut ui, berry_guiproto::PHASE_MOVE, 1, 214, t0 + 12 * ms);
        ev(&mut ui, berry_guiproto::PHASE_MOVE, 0, 10, t0 + 13 * ms);
        ev(&mut ui, berry_guiproto::PHASE_MOVE, 1, 260, t0 + 14 * ms);
        // target = expected_present - RESAMPLE_LATENCY_MS = t0 + 13.5 ms: between A's and B's last samples.
        let m3: Vec<crate::desc::Msg> = ui.pump_input(t0 + 18 * ms + 500_000).iter().copied().collect();
        all.extend(m3);
        let moves: Vec<u32> = all
            .iter()
            .filter_map(|m| match m {
                crate::desc::Msg::DragMove { x, .. } => Some(*x),
                _ => None,
            })
            .collect();
        assert!(all.iter().any(|m| matches!(m, crate::desc::Msg::DragStart { .. })), "B must be dragging: {all:?}");
        assert!(moves.len() >= 2, "drag emits moves: {all:?}");
        // B's last MOVE (214 -> 260) must interpolate between B's own samples (~248);
        // a shared window would pull it towards A's x=10 (~135).
        assert!(*moves.last().unwrap() >= 214, "B's drag must never be pulled towards A's position: {moves:?} (all: {all:?})");
        let _ = a;
    }

    /// Removing a pressed widget must clean press_map so a new widget reusing the slot is not painted pressed.
    #[test]
    fn remove_cleans_press_map_before_slot_reuse() {
        let mut ui = Ui::<32>::new(100, 100);
        let root = ui.root();
        let btn_spec = || ViewSpec {
            kind: ViewKind::Button,
                        key: 0,
            props: Props::Button(crate::desc::ButtonProps {
                label: crate::desc::TextBuf::new(b"OK").unwrap(),
                style: crate::desc::ButtonStyle::Filled,
                on_tap: 1,
            }),
        };
        let b1 = ui.add(root, btn_spec()).unwrap();
        ui.layout();
        let _ = ui.drain_damage();
        ui.set_press_map(&[(b1, b1)]).unwrap();
        pump(&mut ui, berry_guiproto::PHASE_DOWN, 10, 10, 1);
        assert!(ui.pressed_snapshot().contains(slot(b1)), "b1 is pressed before remove");

        ui.remove(b1).unwrap();
        let b2 = ui.add(root, btn_spec()).unwrap();
        assert_eq!(slot(b2), slot(b1), "b2 reuses freed slot");
        assert_ne!(b2, b1, "b2 has a newer generation");
        assert!(!ui.pressed_snapshot().contains(slot(b2)), "new button reusing slot must not inherit pressed state");

        // Also: removing trigger while visual stays alive restores the visual's saved bg.
        let mut ui2 = Ui::<32>::new(100, 100);
        let r2 = ui2.root();
        let vis = ui2.add(r2, flat_rect()).unwrap();
        let trig = ui2.add(r2, flat_rect()).unwrap();
        ui2.layout();
        let _ = ui2.drain_damage();
        ui2.set_press_map(&[(trig, vis)]).unwrap();
        pump(&mut ui2, berry_guiproto::PHASE_DOWN, 5, 5, 1);
        ui2.remove(trig).unwrap();
        ui2.wake(200);
        assert_eq!(sole_rect_color(&mut ui2, 200), INK, "removing active trigger restores live visual bg");
    }

    /// apply_style must compare post-clamp effective state so repeated out-of-range styles return false.
    #[test]
    fn apply_style_clamped_repeat_reports_unchanged() {
        let mut ui = Ui::<16>::new(100, 100);
        let wild = berry_guiproto::WmStyle {
            dark: true,
            density_num: 10,
            density_den: 1,
            font_permille: 2500,
            radius_permille: 3000,
        };
        assert!(ui.apply_style(&wild), "first apply changes state");
        assert!(!ui.apply_style(&wild), "second identical apply must report false after clamping");
    }

    /// place_input_caret must clamp negative zone_w to 0 and still reach shown.len() on truncated UTF-8.
    #[test]
    fn place_input_caret_clamps_negative_zone_and_reaches_truncated_utf8_end() {
        // Case A: zero-width (pre-layout) input has zone_w = -12; clicking at zone_x (6) must land at caret 0.
        let mut ui = Ui::<16>::new(240, 100);
        let root = ui.root();
        let inp = ui
            .add(
                root,
                ViewSpec {
                    kind: ViewKind::Input,
                                        key: 0,
                    props: Props::Input(crate::desc::InputProps {
                        placeholder: crate::desc::TextBuf::new(b"").unwrap(),
                        max_len: 32,
                        input_kind: crate::desc::InputKind::Text,
                    }),
                },
            )
            .unwrap();
        ui.set_input_text(inp, b"abcd").unwrap();
        ui.set_input_caret(inp, 0).unwrap();
        ui.place_input_caret(inp, 6, 0); // 单行 Input 忽略 y
        assert_eq!(ui.input_caret(inp), Some(0), "negative zone_w must not shift caret past 0");

        // Case B: truncated UTF-8 tail byte [b'a', 0xE5] in laid-out input: clicking far right reaches len=2.
        ui.layout();
        ui.set_input_text(inp, &[b'a', 0xE5]).unwrap();
        ui.set_input_caret(inp, 0).unwrap();
        ui.place_input_caret(inp, 180, 0);
        assert_eq!(ui.input_caret(inp), Some(2), "truncated UTF-8 tail must still allow caret at end");
    }

    /// 大档页签条（pattern::bottom_tabs_slots）：选中与未选中的页位里，图标与标签落在同一条基线上
    /// （原先只有选中页位有指示条，图标与标签被顶下去一格，相邻页位上下错位）。
    #[test]
    fn bottom_tabs_slots_keep_icon_and_label_on_one_baseline() {
        use crate::pattern::{self, TabSlot};
        let mut ui = crate::UiMain::new(1080, 1920);
        let root = ui.root();
        let slots = [
            TabSlot { icon: pattern::icons::HOME, label: b"Home", selected: true },
            TabSlot { icon: pattern::icons::GRID, label: b"Apps", selected: false },
        ];
        let cells = pattern::bottom_tabs_slots(&mut ui, root, &slots).unwrap();
        ui.layout();
        let mut icon_y = [0i32; 2];
        let mut text_y = [0i32; 2];
        for (i, &c) in cells[..2].iter().enumerate() {
            let mut cur = ui.nodes[c.0 as usize & 0xFFFF].as_ref().unwrap().first_child;
            let mut seen_icon = false;
            let mut seen_text = false;
            while cur != super::NONE {
                let n = ui.nodes[cur as usize].as_ref().unwrap();
                let r = ui.abs_rect_of(cur as usize);
                match n.kind {
                    ViewKind::Icon => {
                        icon_y[i] = r.y;
                        seen_icon = true;
                    }
                    ViewKind::Text => {
                        text_y[i] = r.y;
                        seen_text = true;
                    }
                    _ => {}
                }
                cur = n.next_sib;
            }
            assert!(seen_icon && seen_text, "tab {i} must contain icon and text");
        }
        assert_eq!(icon_y[0], icon_y[1], "selected and unselected icons must share y baseline");
        assert_eq!(text_y[0], text_y[1], "selected and unselected labels must share y baseline");
    }

    /// apply_desc 重建树后必须重筑空闲槽栈，避免后续 add 弹出槽 0 覆写根节点毁树，
    /// 以及满容树重建后再 add 不报 NodeFull 反把在册槽逐个覆写。
    #[test]
    fn apply_desc_rebuilds_free_stack_so_subsequent_add_does_not_overwrite_root() {
        let mut src = Ui::<8>::new(200, 200);
        let r0 = src.root();
        let col = src
            .add(
                r0,
                ViewSpec {
                    kind: ViewKind::Col,
                                        key: 0,
                    props: Props::Col(crate::desc::ColProps {
                        gap: 0,
                        w: Some(200),
                        h: Some(200),
                        cross: crate::layout::CrossAlign::Start,
                    }),
                },
            )
            .unwrap();
        let _child = src.add(col, flat_rect()).unwrap();
        let mut wire = [0u8; 256];
        let n = src.encode_desc(&mut wire).unwrap();

        // Case A: Ui<8> applies a 3-node tree (slots 0..3 occupied), then adds another child.
        let mut dst = Ui::<8>::new(200, 200);
        dst.apply_desc(&wire[..n]).unwrap();
        assert_eq!(dst.free_count, 5, "3 occupied slots leave 5 free in Ui<8>");
        let root = dst.root();
        let extra = dst.add(root, flat_rect()).unwrap();
        assert_ne!(extra, root, "new child must not reuse root slot 0");
        assert_eq!(dst.kind_of(root), Ok(ViewKind::Root), "root must stay ViewKind::Root");
        assert_eq!(dst.kind_of(extra), Ok(ViewKind::Rect), "extra child must stay ViewKind::Rect");
        let stat = dst.layout();
        assert_eq!(stat.measured, 4, "all 4 nodes must lay out after apply_desc + add");
        // Removing and re-adding reuses a free slot cleanly without touching root/col/child.
        dst.remove(extra).unwrap();
        let extra2 = dst.add(root, flat_rect()).unwrap();
        assert_eq!(dst.kind_of(root), Ok(ViewKind::Root));
        assert_eq!(dst.kind_of(extra2), Ok(ViewKind::Rect));

        // Case B: Ui<3> applies the exact 3-node tree -> arena is full, add must return NodeFull.
        let mut full = Ui::<3>::new(200, 200);
        full.apply_desc(&wire[..n]).unwrap();
        assert_eq!(full.free_count, 0, "exact-fit apply_desc leaves 0 free slots");
        let froot = full.root();
        assert_eq!(full.add(froot, flat_rect()), Err(crate::UiError::NodeFull), "full arena must reject add");
        assert_eq!(full.kind_of(froot), Ok(ViewKind::Root), "failed add must leave root intact");
    }

    /// add 必须像 set_props 一样校验 ViewKind 与 Props 变体配对，拒收错配 spec 且不占槽。
    #[test]
    fn add_rejects_kind_and_props_mismatch() {
        let mut ui = Ui::<8>::new(200, 200);
        let root = ui.root();
        let free_before = ui.free_count;
        let bad_col = ViewSpec {
            kind: ViewKind::Col,
                        key: 0,
            props: Props::Rect(RectProps { bg: INK, w: Some(10), h: Some(10), radius: 0 }),
        };
        assert_eq!(ui.add(root, bad_col), Err(crate::UiError::NodeBad), "Col kind with Rect props rejected");
        let bad_rect = ViewSpec {
            kind: ViewKind::Rect,
                        key: 0,
            props: Props::Col(crate::desc::ColProps {
                gap: 0,
                w: None,
                h: None,
                cross: crate::layout::CrossAlign::Start,
            }),
        };
        assert_eq!(ui.add(root, bad_rect), Err(crate::UiError::NodeBad), "Rect kind with Col props rejected");
        assert_eq!(ui.free_count, free_before, "rejected add must not leak arena slots");
    }

    #[test]
    fn dump_layout_hits_and_a11y_regions_export() {
        use crate::{damage, diagnostic, sem, TextBuf};
        let mut ui = Ui::<16>::new(320, 240);
        let root = ui.root();
        let btn = ui
            .add(
                root,
                ViewSpec {
                    kind: ViewKind::Button,
                                        key: 42,
                    props: Props::Button(crate::desc::ButtonProps {
                        label: TextBuf::new(b"Run").unwrap(),
                        style: crate::desc::ButtonStyle::Filled,
                        on_tap: 7,
                    }),
                },
            )
            .unwrap();
        ui.set_a11y(root, 0, b"Root").unwrap();
        let too_long = "界界界界界界界界界界界";
        ui.set_a11y(btn, 1, too_long.as_bytes()).unwrap();
        ui.layout();

        let mut layout_out = [diagnostic::LayoutDumpEntry {
            id: NodeId(0),
            parent: None,
            first_child: None,
            next_sibling: None,
            kind: ViewKind::Col,
                        key: 0,
            depth: 0,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            bounds: damage::RectI { x: 0, y: 0, w: 0, h: 0 },
            measured_w: 0,
            measured_h: 0,
            layout_dirty: false,
            paint_dirty: false,
        }; 8];
        let n_layout = ui.dump_layout(&mut layout_out).unwrap();
        assert_eq!(n_layout, 2);

        let mut hits_out = [diagnostic::HitDumpEntry {
            x: 0,
            y: 0,
            node: None,
            kind: None,
                        bounds: None,
        }; 2];
        let n_hits = ui.dump_hits(&[(10, 10), (300, 220)], &mut hits_out).unwrap();
        assert_eq!(n_hits, 2);
        assert_eq!(hits_out[0].node, Some(btn));
        assert_eq!(hits_out[1].node, None);

        let mut regs = [sem::A11yRegion {
            node_id: 1,
            parent_id: 0,
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            role: 0,
            actions: 0,
            state: 0,
            label_len: 0,
            label: [0; sem::A11Y_LABEL_MAX],
        }; 4];
        let untouched = regs;
        assert_eq!(ui.dump_a11y_regions(&mut regs), Err(crate::UiError::TextTooLong { len: 33 }));
        assert_eq!(regs, untouched, "a rejected snapshot must not contain a partial prefix");

        let mut wire = [0xa5; 2 * sem::A11Y_REGION_LEN + 1];
        assert_eq!(
            ui.dump_a11y_snapshot(&mut regs, &mut wire),
            Err(sem::SnapshotError::Projection(crate::UiError::TextTooLong { len: 33 })),
        );
        assert_eq!(wire, [0xa5; 2 * sem::A11Y_REGION_LEN + 1]);
        ui.set_a11y(btn, 1, "开始".as_bytes()).unwrap();
        let needed = 2 * sem::A11Y_REGION_LEN;
        let capacity = Err(sem::SnapshotError::Capacity { records: 2, bytes: needed });
        assert_eq!(ui.dump_a11y_snapshot(&mut regs[..1], &mut wire), capacity);
        assert_eq!(ui.dump_a11y_snapshot(&mut regs, &mut wire[..needed - 1]), capacity);
        assert_eq!(wire, [0xa5; 2 * sem::A11Y_REGION_LEN + 1]);
        assert_eq!(ui.dump_a11y_snapshot(&mut regs, &mut wire), Ok(needed));
        for (bytes, expected) in wire[..needed].chunks_exact(sem::A11Y_REGION_LEN).zip(&regs[..2]) {
            assert_eq!(sem::parse_a11y_region(bytes).as_ref(), Some(expected));
        }
        assert_eq!(wire[needed], 0xa5);

        assert!(ui.take_a11y(root));
        let exact_label = [b'R'; sem::A11Y_LABEL_MAX];
        ui.set_a11y(btn, 1, &exact_label).unwrap();
        assert_eq!(ui.dump_a11y_regions(&mut regs), Ok(1));
        assert!(regs[0].w > 0 && regs[0].h > 0);
        assert_eq!(regs[0].label_len as usize, sem::A11Y_LABEL_MAX);
        assert_eq!(regs[0].label, exact_label);
        assert!(sem::a11y_region_roundtrip(&regs[0]));
    }
}

#[cfg(test)]
mod motion_policy_tests {
    use super::{anim, MotionPolicy, NodeId, Ui};

    #[test]
    fn policy_scales_duration_and_folds_reduce_motion() {
        let mut ui = Ui::<16>::new(320, 640);
        let a = anim::Anim {
            node: NodeId(0),
            prop: anim::AnimProp::OffsetX,
            from: 0,
            to: 100,
            start_ns: 10,
            dur_ns: 1_000_000,
            easing: anim::Easing::Linear,
        };
        ui.set_motion_policy(MotionPolicy { enabled: true, reduce_motion: false, duration_permille: 500, max_active: 2 });
        ui.anim_add(a).unwrap();
        assert_eq!(ui.anims[0].unwrap().dur_ns, 500_000);
        ui.anim_clear();
        ui.set_motion_policy(MotionPolicy { enabled: true, reduce_motion: true, duration_permille: 2000, max_active: 2 });
        ui.anim_add(a).unwrap();
        assert_eq!(ui.anims[0].unwrap().dur_ns, 0, "Reduce Motion 必须折叠到终点帧");
    }

    #[test]
    fn policy_caps_active_animation_backpressure() {
        let mut ui = Ui::<16>::new(320, 640);
        ui.set_motion_policy(MotionPolicy { enabled: true, reduce_motion: false, duration_permille: 1000, max_active: 1 });
        let a = anim::Anim {
            node: NodeId(0),
            prop: anim::AnimProp::OffsetY,
            from: 0,
            to: 10,
            start_ns: 0,
            dur_ns: 100,
            easing: anim::Easing::Linear,
        };
        ui.anim_add(a).unwrap();
        assert!(ui.anim_add(a).is_err(), "动画并发帽必须形成背压");
        // 同键替换（anim_replace）不吃并发帽：替换后仍只有一条在跑。
        ui.anim_replace(a).unwrap();
        assert_eq!(ui.anims.iter().filter(|s| s.is_some()).count(), 1, "同键替换：只剩一条");
    }

    #[test]
    fn init_in_place_matches_new() {
        let mut slot = Box::<Ui<32>>::new_uninit();
        Ui::<32>::init_in_place(&mut slot, 1088, 1920);
        // SAFETY: `init_in_place` 已写入全部字段。
        let in_place = unsafe { slot.assume_init() };
        let direct = Ui::<32>::new(1088, 1920);
        assert_eq!(in_place.free_count, direct.free_count);
        assert_eq!(in_place.free_stack, direct.free_stack);
        assert_eq!(in_place.gens, direct.gens);
        assert_eq!(in_place.root_slot, direct.root_slot);
        assert_eq!((in_place.vp_w, in_place.vp_h), (direct.vp_w, direct.vp_h));
        assert_eq!(in_place.drag_slop_px, direct.drag_slop_px);
        assert_eq!(in_place.font_scale, direct.font_scale);
        assert_eq!(in_place.radius_scale, direct.radius_scale);
        assert_eq!(in_place.density, direct.density);
        assert_eq!(in_place.text_store_used, direct.text_store_used);
        assert_eq!(in_place.hist_ptr, direct.hist_ptr);
        assert_eq!(in_place.nodes.iter().filter(|n| n.is_some()).count(), 0);
    }
}
