//! berry-ui paint 段（GUI-3——`docs/GUI-3实施设计草案-v1.0.md` §3.5）。
//!
//! - **前到后剔除、后到前发射**（OH ui_lite 同路）：按 damage 矩形逐
//!   个走树——逆前序（尾兄先、子先于父 = 画家算法后画者先看）维护
//!   [`RectSet`] 已覆盖集；**仅 Rect 叶子（实心不透明）计遮挡源**
//!   （Text 蜂格有洞不计、Image/Icon 恒不计——§4.3，保守正确）。
//!   可见区（bounds ∩ damage − covered）空 → skip（`culled++`）。
//! - 发射序 = 收集序的逆 = 前序（画家算法背到前：后者盖前者）。逐节
//!   点：Rect → `fill_rect`；Text → GlyphPos run 组进调用方 scratch →
//!   `draw_glyph_run`（`style.bg` 衬底透传，None = 透明底——§6
//!   TextStyle 字段语义优先）；Image/Icon → `draw_image`（§4.3——
//!   Argb 像素经 D28 icons 槽，blit = 源内在尺寸 v1 无缩放）。
//! - **组件件**（Phase 2 两批：Button/Toggle/Slider/Progress 首批 +
//!   Check/Radio/Step/Seg/Divider 第二批）：入可见叶列，**主题 token
//!   取色**（维八暗色刀：原「组件 v1 固定色板」整块迁 theme.rs
//!   `WidgetColors`——`tokens` 入参按档取，light 档同值零漂移；豁免
//!   清单见下方色板迁出注）+ 已有原语组合发射——Button 底/描边 +
//!   居中标签、Toggle 胶囊轨 + 滑块、Slider 轨 + 填充 + 拖动圆、
//!   Progress 轨 + 填充条、Check 方框 + 双矩形勾、Radio 八片环 +
//!   内圆、Step 三段底 + 加减号/值字形、Seg 等分底 + active 高亮 +
//!   分隔线、Divider 单 fill_rect 带 inset；不透明度不可证（描边/
//!   透明底有洞）——恒不计遮挡源（与 Text 同列保守正确）。Stack/
//!   Spacer 无视觉面（容器/占位——子与邻件各自发射）。批 A 追加
//!   Tabs 条区/Sbar 轨 + thumb/Badge 红底角标；第三批追加（本刀）
//!   ——显示三件 Tip 实色衬底 + 文本 / Badge·Sbar 见批 A；组合四件
//!   Collapse header 带 + 箭头（收起态子被走查守卫跳过——三面同
//!   守卫）、Chip 直角胶囊底 + 标签 + 选中色变、Fab 八角圆底 + '+'
//!   占位图标 + 扩展标签带、Card 双 fill_rect 阴影 + 卡面（Collapse/
//!   Card = 视觉容器：子先画盖其上）。批 C/D/E 追加 Select 下拉框 /
//!   Input·Edit·Canvas 输入面 / Refresh·SwipeItem·DatePick·TimePick
//!   表单件；批 F（末刀）追加 Gauge 粗条 + 百分值文本、Qr 三角定位
//!   方块 + 确定性数据图案（占位）、DragReorder 三杠手柄——41 kind
//!   渲染面全收口。
//! - **波 2 移植件 XA 三面**（ui-wave2 对账第 1/2/3 项——详见
//!   `PORT-XA.md`）：①真圆角档（缺省开，[`set_true_corners`] 可关）——
//!   Chip 底/Card 阴影+卡面/带 radius 的 Rect 走 `Cmd::FillRectRounded`
//!   （抗锯齿圆角填充；关档回落 v1 直角近似）；②
//!   disabled 档——[`PressedVis`] 扩三态查表（normal/pressed/
//!   disabled，disabled 优先），首批消费 Button/Toggle/Check/Radio/
//!   Seg（色值 theme.rs 单源）；③clip 面——Scroll/List kind 即登记
//!   开裁剪（eff 有效窗 + MARK 段标记 + berry-gfx 裁剪栈回放——溢出
//!   内容不再画出视口侵入后续区；泛化 per-slot 侧表挂 lib.rs 面后
//!   续刀）。
//! - **尾部必录 `Present{damage 包络}`**（soft no-op 也录——FULL →
//!   viewport、空集 → 零矩形）。
//! - overdraw_x256 = drawn_px×256/vp 面素（发射足迹 ∩ viewport；u128
//!   中间量饱和收口）——预算 ≤ [`crate::OVERDRAW_BUDGET_X256`] 的断
//!   言面在测试侧。
//! - DisplayList `'a` 钉**调用方 scratch**（不钉引擎）：多个 Text run
//!   经 `split_at_mut` 游标取互斥子片（零 unsafe——mem::replace 借移
//!   产出与整体同寿命 'a 的独占片）；scratch 不足的 run 截断到余量。
//! - **矢量文字的两条路**：宿主递了字形存储区就走字形存储（[`GlyphStore`]）
//!   ——字形蒙版各存各的、跨帧留在存储区里，一帧先收集（缺的现光栅）再落笔，
//!   一段文字一条 `FillMasks`，文字再多也不退点阵；没递就走整段并图
//!   （[`emit_text_merged`]），全部文字共用一段作画暂存区，装不下的退点阵。
//! - 零 panic / 零分配：cmds 满帽（CmdError::Full）停录不炸；树环/死
//!   槽防御以 nodes.len() 为帽。

use crate::damage::{i64_to_i32_sat, subtract_one, DamageSet, RectI, RectSet};
use crate::desc::{ButtonStyle, Orientation, Props, ViewKind};
use crate::metrics::{Coverage, GlyphGeom, IconSource, ProportionalTextMetrics, TextEngine, TextMetrics, TextScratch};
#[cfg(feature = "vector")]
use crate::metrics::Placed;
use crate::symbols::SymbolPack;
use crate::{Node, NodeId};
use berry_gfx::cmd::{Color, CommandEncoder, GlyphPos, GlyphRun, ImageSrc, Mask, MaskBlend, MaskRef, Rect as GfxRect};
use berry_gfx::font::FontSize;
use core::sync::atomic::{AtomicBool, Ordering};

/// 槽索引空哨兵（§6 Node 注：NONE = u32::MAX——hit.rs 同值，本模块自
/// 带防跨模块未定名依赖）。
const NONE: u32 = u32::MAX;

/// clip 段标记哨兵（波 2 横向原语④）：`order` 流内嵌 PUSH/POP 段标
/// （与槽值/NONE 不撞——槽 < MAX_NODES=512 ≪ u32::MAX−2）。
const MARK_POP: u32 = u32::MAX - 1;
const MARK_PUSH: u32 = u32::MAX - 2;

// ---------- 组件 v1 色板（维八暗色刀：固定色板已整块迁 theme.rs） ----------
//
// 迁移台账：原「组件 v1 固定色板」29 色（Phase 2 起步面的过渡豁免）
// 已逐色迁 `theme.rs` 组件色板组（`WidgetColors`——light 档同值迁移
// golden 零漂移，dark 档逐色给对应值；迁移点对照旧值见 theme.rs 各
// 常量 doc）。本文件自此**零固定色**：所有组件取色走 `paint` 的
// `tokens: &theme::Tokens` 入参（`tokens.w.*` 组件面 / `tokens.*`
// 语义面）。
//
// 豁免清单（豁免数只减不能增——tests/dark.rs `paint_fixed_palette_
// exempt_gate` grep 门钉板；新增固定色必须先在 theme.rs 立双档 token；
// 每项豁免在**使用点**以半角方括号 paint-exempt 标记登记）：
// 1. emit_node Image 臂的黑色哨兵实参——Image 像素即色（ARGB 经 D28
//    icons 槽），`fg` 形参对该臂是死实参非视觉色，无 token 语义可挂
//    （Icon 臂的 p.fg 是 props 数据面，非本文件色）。

/// 密度 1 的像素（本块常量的口径）：组件 kind 的内部像素常量都是 1 倍像素，
/// 落笔时经 [`px`]（乘 [`Scratch::density`]）放大——密度 1 时逐值等于老行为。
/// 字号不在这里：组件标签的字号随密度取档（[`crate::label_font`]——密度 1 即
/// S8x16，字宽 8、字高 16 = 1 倍像素常量的口径；密度 2/3 = S16x32/S24x48）。
///
/// 描边/环厚度（Outlined 按钮的胶囊环、输入面族的圆角框共用；随密度）。
const BUTTON_BORDER: i32 = 2;
/// 输入面族（Input/Edit/Select/DatePick/TimePick）圆角框的圆角半径：形状令牌 `shape::INPUT`
/// （20vp，随密度；数值单源在 `tools/design_tokens.toml`）。
const FIELD_RADIUS: i32 = crate::tokens::shape::INPUT as i32;
/// Toggle 滑块边距（轨道内滑块四周留白；随密度）。
const TOGGLE_KNOB_MARGIN: i32 = 4;
/// Slider 轨道线厚（随密度）。
const SLIDER_TRACK_H: i32 = 4;
/// Tabs 指示条厚度（页签行底缘；随密度）。
const TABS_INDICATOR_H: i32 = 3;
/// Sbar 滑块细边（横竖向最小厚度 4；随密度）。
const SBAR_MIN_THICK: i32 = 4;
/// Input caret 竖线宽（随密度；高 = 标签字高 `label_font(d).cell_h()`）。
const INPUT_CARET_W: i32 = 2;
/// 输入框文字区带留白（左右各 6；随密度——lib.rs `place_input_caret` 同值）。
const INPUT_ZONE_PAD: i32 = 6;

/// 1 倍像素常量 × 密度（`di` = 有理数密度；整数密度下与手乘逐值相同，其余四舍五入）。
#[inline]
fn px(v: i32, di: crate::Density) -> i32 {
    di.vp_i32(v)
}
/// pressed 视觉活动集（波2 批 A：press_map active 条目的 visual 槽值
/// 快照——emit 期查表换暗色底；容量 = PRESS_MAP_MAX 同源上界，调用方
/// 保证不超）。波 2 移植件 XA 扩 disabled 档：三态查表
/// normal/pressed/disabled（[`NodeVisState`]——disabled 优先于
/// pressed，禁用件不表达按压反馈；写侧 set_disabled 挂 lib.rs 面后
/// 续刀，本面只立查表机制）。
#[derive(Clone, Copy)]
pub struct PressedVis {
    pub slots: [u32; 32],
    pub n: usize,
    /// disabled 槽集（空集 = 全 normal——`Ui::pressed_snapshot` 现行写
    /// 法只填 slots/n，本字段缺省零值即常态）。
    pub disabled: [u32; 32],
    pub n_disabled: usize,
}

/// 组件视觉三态（波 2 移植件 XA：PressedVis 查表机制的 disabled 档
/// 扩展——源实现 NodeState 验收三态的 paint 消费面）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeVisState {
    Normal,
    Pressed,
    Disabled,
}

impl PressedVis {
    /// 空集。
    pub fn empty() -> Self {
        PressedVis { slots: [0; 32], n: 0, disabled: [0; 32], n_disabled: 0 }
    }

    /// slot 是否在活动集（线性查——n ≤ PRESS_MAP_MAX 小表）。
    pub fn contains(&self, slot: u32) -> bool {
        self.slots[..self.n].contains(&slot)
    }

    /// slot 是否在禁用集（线性查——同 contains 小表纪律）。
    pub fn is_disabled(&self, slot: u32) -> bool {
        self.disabled[..self.n_disabled].contains(&slot)
    }

    /// slot 三态查表（disabled > pressed > normal——禁用锁死优先，
    /// 源实现消息机 Disabled 锁死语义的 paint 面同律）。
    pub fn state(&self, slot: u32) -> NodeVisState {
        if self.is_disabled(slot) {
            NodeVisState::Disabled
        } else if self.contains(slot) {
            NodeVisState::Pressed
        } else {
            NodeVisState::Normal
        }
    }
}

// ---------- 真圆角渲染档（波 2 移植件 XA——横向原语③ 消费开关） ----------
//
// Chip 底 / Card 阴影与卡面 / Rect 的 radius 默认走 `Cmd::FillRectRounded`
// （berry-gfx 横向原语③；2026-12-02 起圆角填充带 256 级抗锯齿，直角的 v1
// 近似不再是缺省）。进程级开关 = 无 lib.rs 样式侧表的最小消费面（per-node
// radius 数据面挂样式系统后续刀；宿主/测试面可关回直角对拍）。控件外形
// （开关、滑块、复选框、单选钮、徽标圆点、悬浮按钮、按钮）不在这个开关里
// ——恒走解析抗锯齿的圆角填充与符号蒙版。

/// 真圆角档开关（默认 true；core AtomicBool——no_std 可用）。
static TRUE_CORNERS: AtomicBool = AtomicBool::new(true);

/// 切换真圆角渲染档（宿主/测试面；返回先前值便于消费方还原）。
pub fn set_true_corners(on: bool) -> bool {
    TRUE_CORNERS.swap(on, Ordering::Relaxed)
}

/// 真圆角档当前值。
pub fn true_corners() -> bool {
    TRUE_CORNERS.load(Ordering::Relaxed)
}

/// 输入内容快照（批 D：lib 侧表 → paint 消费面；槽值 keyed）。
pub struct InputTexts {
    pub entries: [Option<(u32, crate::desc::TextBuf, u8)>; crate::INPUT_TEXT_MAX],
    pub n: usize,
}

impl InputTexts {
    /// 空表。
    pub fn empty() -> Self {
        InputTexts { entries: [None; crate::INPUT_TEXT_MAX], n: 0 }
    }

    /// slot 的内容（无则空切片）。
    pub fn text_of(&self, slot: u32) -> &[u8] {
        for e in self.entries[..self.n].iter().flatten() {
            if e.0 == slot {
                return e.1.as_bytes();
            }
        }
        &[]
    }

    /// slot 的光标（内容里的字节偏移；无则 0）。
    pub fn caret_of(&self, slot: u32) -> usize {
        for e in self.entries[..self.n].iter().flatten() {
            if e.0 == slot {
                return usize::from(e.2);
            }
        }
        0
    }
}
/// Button 压下态底色已迁 theme.rs `tokens.w.accent_pressed`（tokens.w 取——
/// 20% 遮罩律双档对应）。
/// Card 每档阴影偏移（px/档——elevation 0..=3 → 条宽 0/2/4/6；密度 1 像素，随密度）。
const CARD_SHADOW_STEP: i32 = 2;
/// Collapse 箭头边长（12×12——三带三角形逼近，随 header 高收缩；随密度）。
const COLLAPSE_ARROW: i32 = 12;
/// Collapse 箭头带数（三带：横带递减 = 朝下 / 竖带递减 = 朝右）——个数，不随密度。
const COLLAPSE_ARROW_BANDS: i32 = 3;
/// Collapse 箭头左缘留白（header 内 x 偏移；随密度）。
const COLLAPSE_ARROW_X: i32 = 8;
/// Check 方框描边厚（四边 fill_rect 组合——Outlined 按钮同形）。
/// 复选框选中底的圆角：形状令牌 `shape::CHECK`（5vp）——与环蒙版的圆角 5 同值
/// （tools/genwidgetmasks.py）；随密度（蒙版放大后圆角同倍）。
const CHECK_RADIUS: u32 = crate::tokens::shape::CHECK;
/// Step 两侧加减号区带宽（节点宽 120 的两翼 36；中段值区 = 余 48；随密度）。
const STEP_ZONE_W: i32 = 36;
/// Step 区带分隔线宽（随密度）。
const STEP_DIV_W: i32 = 2;
/// Seg 段间分隔线宽（随密度）。
const SEG_DIV_W: i32 = 2;
/// Gauge 值条厚（批 F：64×64 表盘上带粗条——Progress 8px 轨的两倍；随密度）。
const GAUGE_BAR_H: i32 = 16;
/// DragReorder 短杠长（批 F：≡ 手柄三杠，24 宽内居中；随密度）。
const DRAG_BAR_W: i32 = 12;
/// DragReorder 短杠厚（= 杠间间隙——36 高内 5×bh=10 占位居中；随密度）。
const DRAG_BAR_H: i32 = 2;

/// 遮挡覆盖集容量（damage 矩形 ≤ 8 的两倍余量；溢出保守少记覆盖 →
/// 多画不少画，见 RectSet 类型注）。
const COVERED_CAP: usize = 16;

/// 单 damage 矩形的可见发射序缓冲（>`2*MAX_NODES` 可见叶子的病态树触发
/// cull 溢出 → `emit_walk_all` 回退直发射——不丢画面；D10 单源常量
/// 表达式 = MAX_NODES=512 契约的两倍余量）。
pub(crate) const ORDER_CAP: usize = 2 * crate::MAX_NODES;

/// paint 产出统计（§6 冻结字段）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaintReport {
    /// 成功录入 display list 的命令数（含尾 Present）。
    pub cmds: usize,
    /// 发射足迹面素（节点界 ∩ viewport 之和）。
    pub drawn_px: u64,
    /// 可见区空被剔除的叶子数（含 damage 外与被盖两面）。
    pub culled: u32,
    /// overdraw 倍率×256（drawn_px×256/vp 面素）。
    pub overdraw_x256: u32,
}

/// 文字落笔的账（观测面）：矢量文字画成的段数按路分计，退回点阵的段数单计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextTally {
    /// 字形存储那一路画成的段数。
    pub runs: u64,
    /// 整段并图那一路画成的段数。
    pub merged: u64,
    /// 文字引擎在位却退回点阵的段数（引擎没画上：落笔清单不够、作画暂存区不够、
    /// 命令表满）。递了字形存储区的进程里恒为零——不为零就是有文字没走矢量。
    pub fallbacks: u64,
}

/// paint 的副产物：字形存储区这一帧过后的已用位置（没走那一路时是进来的值）
/// 与文字落笔的账。
#[derive(Debug, Clone, Copy)]
pub(crate) struct PaintSide {
    pub store_used: usize,
    pub tally: TextTally,
    /// 本帧记录的多行 Edit 命中几何（原样拷回 [`crate::Ui::edit_geo`]）。
    pub edit_geo: [Option<crate::text_edit::EditGeo>; crate::text_edit::EDIT_GEO_SLOTS],
}

/// 一帧的作画暂存区。`'a` 与 encoder 同源——命令表里的引用钉在它上面：点阵
/// 路径切字形位置片（`glyphs`，每次文字一段、流式前移），矢量文字有两条路——
/// 整段并图切作画暂存区（`bytes`，每次文字一段：引擎只写这一段，随后冻结成
/// 共享切片交给 `FillMask`）；字形存储切落笔清单（`records`，每个字形一条）
/// 并引用字形存储区里已经写定的字节。`engine` = 矢量文字引擎（`None` = 文字
/// 走点阵），它的借用 `'e` 只活到这一次作画结束——引擎不往外借字节，命令表
/// 不引用它。
/// 测量探针（仅 test 构建）：`draw_text` 三个子阶段的调用次数与累计纳秒。
/// 生产构建零开销。读法：`paint::timing_snapshot()` 返回 (plan, collect, emit)。
#[cfg(feature = "timing")]
pub mod timing {
    //! 测量探针（feature `timing`，host-only）：`draw_text` 三个子阶段的调用
    //! 次数与累计纳秒。生产构建零开销。读法：`timing::snapshot()` → (plan, collect, emit)。
    extern crate std;
    use std::cell::Cell;
    #[derive(Default, Clone, Copy, Debug)]
    pub struct Bucket {
        pub calls: u64,
        pub ns: u64,
    }
    std::thread_local! {
        static PLAN: Cell<Bucket> = Cell::new(Bucket::default());
        static COLLECT: Cell<Bucket> = Cell::new(Bucket::default());
        static EMIT: Cell<Bucket> = Cell::new(Bucket::default());
        static CULL: Cell<Bucket> = Cell::new(Bucket::default());
        static NODE: Cell<Bucket> = Cell::new(Bucket::default());
    }
    pub enum Phase { Plan, Collect, Emit, Cull, Node }
    pub struct Guard(Phase, std::time::Instant);
    fn enter(phase: Phase) -> Guard {
        Guard(phase, std::time::Instant::now())
    }
    pub fn plan() -> Guard { enter(Phase::Plan) }
    pub fn collect() -> Guard { enter(Phase::Collect) }
    pub fn emit() -> Guard { enter(Phase::Emit) }
    pub fn cull() -> Guard { enter(Phase::Cull) }
    pub fn node() -> Guard { enter(Phase::Node) }
    impl Drop for Guard {
        fn drop(&mut self) {
            let dt = self.1.elapsed().as_nanos() as u64;
            let bump = |c: &Cell<Bucket>| {
                let mut b = c.get();
                b.calls += 1;
                b.ns += dt;
                c.set(b);
            };
            match self.0 {
                Phase::Plan => PLAN.with(bump),
                Phase::Collect => COLLECT.with(bump),
                Phase::Emit => EMIT.with(bump),
                Phase::Cull => CULL.with(bump),
                Phase::Node => NODE.with(bump),
            }
        }
    }
    pub fn snapshot() -> (Bucket, Bucket, Bucket) {
        (PLAN.with(|c| c.get()), COLLECT.with(|c| c.get()), EMIT.with(|c| c.get()))
    }
    pub fn snapshot_walk() -> (Bucket, Bucket) {
        (CULL.with(|c| c.get()), NODE.with(|c| c.get()))
    }
    pub fn reset() {
        PLAN.with(|c| c.set(Bucket::default()));
        COLLECT.with(|c| c.set(Bucket::default()));
        EMIT.with(|c| c.set(Bucket::default()));
        CULL.with(|c| c.set(Bucket::default()));
        NODE.with(|c| c.set(Bucket::default()));
    }
}

pub(crate) struct Scratch<'a, 'e> {
    glyphs: &'a mut [GlyphPos],
    bytes: &'a mut [u8],
    engine: Option<&'e mut (dyn TextEngine + 'static)>,
    records: &'a mut [MaskRef],
    /// 字形存储那一路的帧内状态；`None` = 宿主没有递字形存储区（或它太小），
    /// 文字走整段并图。
    store: Option<GlyphStore<'a>>,
    tally: TextTally,
    /// 这一帧的组件密度（[`crate::Ui::density`]——组件 kind 的内部像素与标签字号
    /// 按它换算；`Density::ONE` = 老行为）。随帧递进来而不是逐层传参：发射链上每个要量的地方
    /// 都拿着 `rest`。
    density: crate::Density,
    /// 全局字号比例（千分比，1000 = 100%）：组件标签的量宽与落笔字号按它放大。
    font_scale: u16,
    /// 全局主题圆角系数（千分比，1000 = 100%；0 = 全直角）：组件外形的圆角按它缩放。
    radius_scale: u16,
    /// 帧内排位缓存：收集遍为每个文字节点排好的位留给落笔遍复用（同一 text 切片、
    /// 同一 em/x 两遍结果相同，省一次 `plan`）。key 用 text 切片地址——同一帧内
    /// `nodes[slot].text` 的地址不变。只在 store 在位（收集遍存在）时有内容。
    #[cfg(feature = "vector")]
    plan_cache: alloc::vec::Vec<((u64, usize, i32, u32), usize, alloc::vec::Vec<Placed>)>,
    /// 多行 Edit 的命中几何记录（见 [`crate::text_edit::EditGeo`]）：每帧 paint 写、
    /// render_frame 拷回 Ui，输入侧 Release(x,y) 选行用。槽内按节点复用，否则轮转。
    edit_geo: [Option<crate::text_edit::EditGeo>; crate::text_edit::EDIT_GEO_SLOTS],
    edit_geo_next: usize,
    /// 换行 Text 的计划表（[`crate::Ui::set_text_wrap`]）：Text 分支按行切片发射。
    /// 按值拷入（2.5 KB/帧）——借用 `&self.text_wrap` 活不到字形缓冲的 `'a`。
    wrap: [Option<crate::layout::WrapEntry>; crate::layout::TEXT_WRAP_MAX],
}

impl<'a, 'e> Scratch<'a, 'e> {
    /// `text` 是宿主递来的作画暂存区（字节片与落笔清单）；`store_used` 是上一帧
    /// 过后字形存储区的已用位置，`serial` 是这个界面树的记号（认存储区用）；
    /// `density` 是这一帧的组件密度（有理数，夹到 `Density::MIN..=Density::MAX`）。
    pub(crate) fn new(
        glyphs: &'a mut [GlyphPos],
        text: TextScratch<'a>,
        engine: Option<&'e mut (dyn TextEngine + 'static)>,
        store_used: usize,
        serial: u64,
        density: crate::Density,
        font_scale: u16,
        radius_scale: u16,
        wrap: [Option<crate::layout::WrapEntry>; crate::layout::TEXT_WRAP_MAX],
    ) -> Scratch<'a, 'e> {
        let TextScratch { bytes, glyphs: records } = text;
        let store = match engine {
            Some(_) if !records.is_empty() && bytes.len() >= STORE_MIN => Some(GlyphStore::new(serial, store_used)),
            _ => None,
        };
        Scratch {
            glyphs,
            bytes,
            records,
            engine,
            store,
            tally: TextTally::default(),
            density: crate::Density::new(density.num, density.den),
            font_scale,
            radius_scale,
            #[cfg(feature = "vector")]
            plan_cache: alloc::vec::Vec::new(),
            edit_geo: [None; crate::text_edit::EDIT_GEO_SLOTS],
            edit_geo_next: 0,
            wrap,
        }
    }
}

/// 字形存储区的头部：界面库的记号加这个界面树自己的号。头部对不上（换了一块
/// 缓冲、被宿主清过、第一次用）就从头用——登记表作废，不会拿旧位置去读新缓冲。
const STORE_MAGIC: [u8; 8] = *b"BYGLYPH1";
const STORE_HEAD: usize = 16;
/// 字形存储区至少要有这么大才走字形存储那一路（再小就照整段并图）。
pub(crate) const STORE_MIN: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StorePhase {
    /// 收集：这一帧的字形全部写进存储区（缺的现光栅），不落笔。
    Collect,
    /// 落笔：存储区的已用前缀冻结成只读，逐段录命令。
    Emit,
}

/// 字形存储那一路的帧内状态。字形存储区是宿主递来的字节片：字形蒙版一个接
/// 一个往后放，跨帧留着；登记表在引擎里（键 → 位置与几何）。
///
/// 一帧两遍走树：先收集——这一帧要画的字形凡是登记表里没有的就光栅后写进
/// 存储区的空尾；再把已用前缀冻结成只读、正式落笔，命令只引用这一段。收集
/// 时存储区放不下就整清（从头放、登记表作废）重来一遍；再放不下就是这一帧
/// 的字形比存储区还大，这一帧改走整段并图。
pub(crate) struct GlyphStore<'a> {
    serial: u64,
    /// 存储区里已经写定的前缀（落笔那一遍里只读；收集时是空片）。
    hot: &'a [u8],
    /// 存储区已用到的位置（含这一帧新写的）。
    used: usize,
    phase: StorePhase,
    /// 整清过一次了。
    retried: bool,
    /// 整清之后又放不下：这一帧的字形比存储区还大。
    failed: bool,
    /// 这一遍收集中途放不下。
    wall: bool,
}

impl<'a> GlyphStore<'a> {
    fn new(serial: u64, used: usize) -> GlyphStore<'a> {
        GlyphStore { serial, hot: &[], used, phase: StorePhase::Collect, retried: false, failed: false, wall: false }
    }

    /// 帧首：认存储区的戳。认不出来就从头用，把自己的戳写上。
    fn begin(&mut self, engine: &mut dyn TextEngine, bytes: &mut [u8]) {
        let known = bytes.len() >= STORE_HEAD
            && self.used >= STORE_HEAD
            && bytes[..STORE_MAGIC.len()] == STORE_MAGIC
            && bytes[STORE_MAGIC.len()..STORE_HEAD] == self.serial.to_le_bytes();
        if !known {
            self.used = STORE_HEAD;
            engine.forget();
        }
        if let Some(head) = bytes.get_mut(..STORE_HEAD) {
            head[..STORE_MAGIC.len()].copy_from_slice(&STORE_MAGIC);
            head[STORE_MAGIC.len()..].copy_from_slice(&self.serial.to_le_bytes());
        }
    }

    /// 整清：存储区从头用（登记表由调用方作废）。
    fn clear(&mut self) {
        self.used = STORE_HEAD;
        self.wall = false;
    }

    /// 收集完毕：已用前缀冻结成只读，余下的还给作画暂存区（整段并图的兜底用）。
    fn freeze(&mut self, bytes: &mut &'a mut [u8]) {
        let owned: &'a mut [u8] = core::mem::replace(bytes, &mut []);
        let (hot, tail) = owned.split_at_mut(self.used.min(owned.len()));
        self.hot = hot;
        *bytes = tail;
        self.phase = StorePhase::Emit;
    }
}

/// paint 主入口（§6 冻结内部签名 + GUI-6 D28 icons 进参）：`scratch`
/// 与 encoder 的 `'a` 同源——glyph run 与字形蒙版的引用钉调用方缓冲，
/// 引擎不持引用。
/// `icons` = D7 资源缝经 D28 槽供给（段C：Image/Icon 叶发射消费——
/// `'a` 同源让 Argb 像素借用随命令表存续）。
///
/// 文字走字形存储那一路时（`scratch.store` 在位）一帧走两遍树，见
/// [`GlyphStore`]；其余情况走一遍。
///
/// `opac` = 节点不透明度侧表（[`crate::Ui::set_opacity`]）：走查时沿祖链连乘
/// （[`node_alpha`]），每个叶子带着自己的有效值发射——见 [`paint_once`]。
pub(crate) fn paint<'a, 'e>(
    nodes: &[Option<Node>],
    node_faces: &[u8],
    root: u32,
    scope: Option<&PaintScope>,
    opac: &[(NodeId, u8)],
    vp: (u32, u32),
    damage: &DamageSet,
    mut scratch: Scratch<'a, 'e>,
    enc: &mut CommandEncoder<'a>,
    icons: &'a dyn IconSource,
    symbols: Option<SymbolPack<'static>>,
    pressed: &PressedVis,
    focus_slot: u32,
    texts: &InputTexts,
    tokens: &crate::theme::Tokens,
) -> (PaintReport, PaintSide) {
    let mut store_used = scratch.store.as_ref().map_or(0, |s| s.used);
    if root != NONE {
        if let (Some(store), Some(engine)) = (scratch.store.as_mut(), scratch.engine.as_deref_mut()) {
            store.begin(engine, &mut *scratch.bytes);
        }
        // 一、收集：缺的字形写进存储区。中途放不下就整清重来一遍；再放不下，这一帧
        // 改走整段并图（存储区余下的部分当暂存区）。
        loop {
            match scratch.store.as_mut() {
                Some(store) => store.phase = StorePhase::Collect,
                None => break,
            }
            paint_once(nodes, node_faces, root, scope, opac, vp, damage, &mut scratch, enc, icons, symbols, pressed, focus_slot, texts, tokens);
            *enc = CommandEncoder::new(); // 收集那一遍录的命令不作数
            let store = scratch.store.as_mut().unwrap();
            if !store.wall {
                break;
            }
            store.clear();
            #[cfg(feature = "vector")]
            scratch.plan_cache.clear();
            scratch.engine.as_deref_mut().map(|e| e.forget());
            if store.retried {
                store.failed = true;
                break;
            }
            store.retried = true;
        }
        // 二、冻结已用前缀，正式落笔。存不下的（整清之后又放满）改走整段并图：存储
        // 区已经整清、登记表已经作废，下一帧从头用。
        match scratch.store.as_mut() {
            Some(store) if !store.failed => store.freeze(&mut scratch.bytes),
            Some(store) => store_used = store.used,
            None => {}
        }
        if scratch.store.as_ref().is_some_and(|s| s.failed) {
            scratch.store = None;
        }
    }
    let rep = paint_once(nodes, node_faces, root, scope, opac, vp, damage, &mut scratch, enc, icons, symbols, pressed, focus_slot, texts, tokens);
    store_used = scratch.store.as_ref().map_or(store_used, |s| s.used);
    (rep, PaintSide { store_used, tally: scratch.tally, edit_geo: scratch.edit_geo })
}

/// 遍历 `r` 扣掉此前 damage 后的余片，互不相交且不扩张并集。跳过不相交的
/// 前序矩形；每次拆分递归都至少消耗一个前序矩形（最多 DAMAGE_MAX − 1 层）。
fn each_unpainted(r: RectI, mut prior: &[RectI], emit: &mut impl FnMut(&RectI)) {
    while let Some((&hole, rest)) = prior.split_first() {
        prior = rest;
        if !r.intersect(&hole).is_empty() {
            let (pieces, count) = subtract_one(r, hole);
            for &piece in &pieces[..count] {
                each_unpainted(piece, prior, emit);
            }
            return;
        }
    }
    emit(&r);
}

/// 遍历脏区片：剔除、逆序发射、尾部录 Present。`scratch` 的消耗
/// （字形位置片、作画暂存区、落笔清单）留在调用方。多矩形时先消重交叠，
/// 再逐片裁剪。`scope` = 绘制作用域（`None` = 整棵树）。
fn paint_once<'a, 'e>(
    nodes: &[Option<Node>],
    node_faces: &[u8],
    root: u32,
    scope: Option<&PaintScope>,
    opac: &[(NodeId, u8)],
    vp: (u32, u32),
    damage: &DamageSet,
    scratch: &mut Scratch<'a, 'e>,
    enc: &mut CommandEncoder<'a>,
    icons: &'a dyn IconSource,
    symbols: Option<SymbolPack<'static>>,
    pressed: &PressedVis,
    focus_slot: u32,
    texts: &InputTexts,
    tokens: &crate::theme::Tokens,
) -> PaintReport {
    let mut rep =
        PaintReport { cmds: 0, drawn_px: 0, culled: 0, overdraw_x256: 0 };
    if root == NONE {
        return rep; // 无树（lib.rs 入口已挡，防御双保险——不录 Present）
    }
    match nodes.get(root as usize) {
        Some(Some(n)) if n.alive => {}
        _ => return rep,
    }
    let vp_rect = RectI::new(
        0,
        0,
        crate::damage::u32_to_i32_sat(vp.0),
        crate::damage::u32_to_i32_sat(vp.1),
    );

    // damage 矩形族（FULL → 单一 viewport 矩形）
    let mut dmgs = [RectI::new(0, 0, 0, 0); berry_guiproto::DAMAGE_MAX];
    let mut n_dmgs = 0usize;
    if damage.full {
        dmgs[0] = vp_rect;
        n_dmgs = 1;
    } else {
        for r in damage.iter() {
            let ri = RectI::from_wire(r);
            if !ri.is_empty() && n_dmgs < dmgs.len() {
                dmgs[n_dmgs] = ri;
                n_dmgs += 1;
            }
        }
    }

    // scratch 游标（互斥子片切分——每 Text run 冻结一片）
    let rest = &mut *scratch;

    // 一个片段中的叶子仍按整界发射，必须夹到当前片段，不能写进包络内的其他位置。
    // 多矩形的输入可以相交（例如浪费帽拒并的十字形）；先消重再裁剪，避免重复 SrcOver。
    let clip_each = n_dmgs > 1;
    // 收集遍（文字引擎缺字形时）的唯一目的是让可见文字叶子经过 draw_text 收字形；
    // 非文字编码在 471 行整表丢弃。把 enc 重绑定到本地 sink，emit_node 的内部
    // 逻辑（含文字 x 的计算、alpha 状态机）一字不改，只是录进的表不同。
    let collecting = rest.store.as_ref().is_some_and(|s| s.phase == StorePhase::Collect);
    let mut sink = CommandEncoder::new();
    let mut emit = |d: &RectI| {
        let enc: &mut CommandEncoder<'_> = if collecting { &mut sink } else { enc };
        let clipped = clip_each && enc.push_clip(GfxRect::new(d.x, d.y, d.w, d.h)).is_ok();
        if clipped {
            rep.cmds += 1;
        }
        let mut covered: RectSet<COVERED_CAP> = RectSet::new();
        let mut order = [NONE; ORDER_CAP];
        let mut bnds = [RectI::new(0, 0, 0, 0); ORDER_CAP];
        // 每个入收集序的叶子在同一槽位记下它的有效整层不透明度（255 = 没登记的缺省）。
        let mut alphas = [255u8; ORDER_CAP];
        let mut n_order = 0usize;
        let mut overflow = false;
        let culled_before = rep.culled;
        {
            #[cfg(feature = "timing")]
            let _g = timing::cull();
            cull_walk(
                nodes, root, scope, opac, 255, 0, 0, d, &mut covered, &mut order, &mut bnds, &mut alphas,
                &mut n_order, &mut rep.culled, &mut overflow, 0,
            );
        }
        if overflow {
            // 病态巨树回退（>ORDER_CAP 可见叶子）：本 damage 矩形整段重走
            // ——前序直发射、无遮挡剔除、无序缓冲（painter 序由走查序
            // 自证，overdraw 偏高但**不丢画面**；主路径的 culled 计数回
            // 卷到本段前值，由回退走查按 damage 外叶子重计）。契约树
            // （N ≤ MAX_NODES=512 < ORDER_CAP/2）结构性不达此面——防御
            // 路径不设竞速断言，仅 offscreen 回归测试钉板行为。
            rep.culled = culled_before;
            // 回退走查同样带着整层不透明度（`cur` 记回放的当前值，只在变化时录）。
            let mut cur = 255u8;
            emit_walk_all(nodes, node_faces, root, scope, opac, 255, &mut cur, 0, 0, d, &vp_rect, icons, symbols, pressed, focus_slot, texts, tokens, &mut *rest, enc, &mut rep, 0);
            if cur != 255 && enc.set_alpha(255).is_ok() {
                rep.cmds += 1;
            }
        } else {
            // 发射 = 收集序之逆（前序 = 画家算法背到前）；MARK_PUSH/POP
            // 在逆序流里读作「PUSH 子树 POP」（收集序注见 cull_walk——
            // 波 2 横向原语④ clip 段标记）。
            // 整层不透明度是回放的全局态（图形库的 `Cmd::SetAlpha`）：逆序逐叶子发射时，
            // 相邻两片的有效值变了才录一条；本段末尾录回 255——它跨 damage 段、跨裁剪段都不复位。
            let mut cur_alpha = 255u8;
            for k in (0..n_order).rev() {
                match order[k] {
                    MARK_PUSH => {
                        // clip 段开：界取 bnds 槽（收集期与标记同槽落位）。
                        let r = bnds[k];
                        if enc.push_clip(GfxRect::new(r.x, r.y, r.w, r.h)).is_ok() {
                            rep.cmds += 1;
                        }
                    }
                    MARK_POP => {
                        if enc.pop_clip().is_ok() {
                            rep.cmds += 1;
                        }
                    }
                    slot => {
                        let a = alphas[k];
                        if a != cur_alpha && enc.set_alpha(a).is_ok() {
                            rep.cmds += 1;
                            cur_alpha = a;
                        }
                        #[cfg(feature = "timing")]
                        let _g = timing::node();
                        emit_node(nodes, node_faces, slot, &bnds[k], &vp_rect, icons, symbols, pressed, focus_slot, texts, tokens, &mut *rest, enc, &mut rep);
                    }
                }
            }
            if cur_alpha != 255 && enc.set_alpha(255).is_ok() {
                rep.cmds += 1;
            }
        }
        // 弹不出来只剩一种情形：命令表在这一段里满了，后面本来就一条也录不进。
        if clipped && enc.pop_clip().is_ok() {
            rep.cmds += 1;
        }
    };
    for (i, &r) in dmgs[..n_dmgs].iter().enumerate() {
        each_unpainted(r, &dmgs[..i], &mut emit);
    }

    // 尾部必录 Present{damage 包络}（FULL → viewport；空集 → 零矩形）
    let pres = present_rect(damage, &vp_rect);
    if enc.present(GfxRect::new(pres.x, pres.y, pres.w, pres.h)).is_ok() {
        rep.cmds += 1;
    }

    // overdraw 倍率（u128 中间量；零面素 viewport 折 0）
    let vp_area = vp.0 as u128 * vp.1 as u128;
    rep.overdraw_x256 = if vp_area == 0 {
        0
    } else {
        ((rep.drawn_px as u128 * 256 / vp_area).min(u32::MAX as u128)) as u32
    };
    rep
}

/// Present 载荷：FULL → viewport、有矩形 → 包络、空集 → 零矩形。
fn present_rect(damage: &DamageSet, vp_rect: &RectI) -> RectI {
    if damage.full {
        return *vp_rect;
    }
    match damage.envelope() {
        Some(r) => RectI::from_wire(&r),
        None => RectI::new(0, 0, 0, 0),
    }
}

/// 输入框里一行字的横落位（单行输入框的内容、多行编辑框的每一行同一条规则）。
///
/// 文字从区带左沿起排，光标紧跟在光标之前那段文字的右沿——内容为空时它就在左沿，
/// 敲进第一个字，文字贴着光标长出来。文字比区带宽时向左让出超出的部分、露出光标
/// 附近：光标停在区带右沿，它前头的字让到框外；`over` 为真时落笔把它裁进输入框
/// 内沿（[`emit_input_line`]），字不出框。`caret` 是光标在这段文字里的字节偏移；
/// 等于文字长时就是「露出尾段」。文字的宽与落笔同源（[`text_width`]）。
struct TextLine {
    /// 文字行首的横坐标（比区带宽时落在框外）。
    x: i32,
    /// 光标的横坐标。
    caret_x: i32,
    /// 文字比区带宽。
    over: bool,
}

/// 把一帧内组件的基准圆角像素乘上全局圆角系数（`radius_scale == 1000` 原样返回零漂移）。
#[inline]
fn scaled_r(rest: &Scratch<'_, '_>, base_px: u32) -> u32 {
    crate::tokens::DesignScale::new(rest.density, rest.font_scale, rest.radius_scale).scale_radius_px(base_px)
}

/// [`scaled_r`] 的带符号入口（[`px`] 返回 `i32`）：负值按 0（直角）处理，零 panic。
fn scaled_ri(rest: &Scratch<'_, '_>, base_px: i32) -> i32 {
    if base_px <= 0 {
        0
    } else {
        crate::damage::u32_to_i32_sat(scaled_r(rest, base_px as u32))
    }
}

/// 组件面的圆角（像素）。令牌决定设计形状：`full`（胶囊）取短边的一半 `half_min` 作设计圆角，否则
/// 取令牌的 vp 像素；两者都再乘主题圆角系数（默认 1000 零漂移，调小圆角变小，调到 0 成直角）。胶囊
/// 调大后仍由 raster 钳回短边的一半。
fn surface_radius(rest: &Scratch<'_, '_>, token_vp: u32, half_min: u32) -> u32 {
    if token_vp >= crate::tokens::shape::FULL {
        scaled_r(rest, half_min)
    } else {
        scaled_r(rest, crate::vp(token_vp, rest.density))
    }
}

/// 组件标签在一次落笔里的字号：位图档位与连续像素字号 `em`（0 = 只按档位）。
///
/// 默认比例（1000）下逐值同改前：档位随密度（[`crate::label_font`]），非整数密度时
/// `em` 是 14vp 的连续像素字号。比例不是 100% 时 `em` 按比例放大，位图档位取 `em`
/// 折到的最近档位——与布局量宽（[`crate::metrics::TextMetrics::measure_px`] 的缺省
/// 实现）是同一次折算，量出来的宽与画出来的宽对得上。
fn label_size(rest: &Scratch<'_, '_>) -> (FontSize, u16) {
    let em = crate::label_text_em(rest.density, rest.font_scale).em;
    let font = if em > 0 && rest.font_scale != crate::tokens::FONT_SCALE_DEFAULT {
        crate::metrics::tier(crate::metrics::nearest_tier_for_em(em))
    } else {
        crate::label_font(rest.density)
    };
    (font, em)
}

/// 文字行框高（像素）：默认比例同改前（[`crate::label_cell_h`]）；比例不是 100% 时
/// 引擎在位取连续字号的行高，没有引擎取位图档位的字框高（位图一行按字格高摆位）。
fn line_box_h(rest: &Scratch<'_, '_>, font: FontSize) -> i32 {
    if rest.font_scale == crate::tokens::FONT_SCALE_DEFAULT {
        crate::label_cell_h(rest.density)
    } else if rest.engine.is_some() {
        // 引擎在位：标签的行框高同乘比例（与布局的量宽高、落笔的摆位同一份有效字号）。
        crate::label_text_em(rest.density, rest.font_scale).line_h as i32
    } else {
        font.cell_h() as i32
    }
}

/// 组件标签经引擎落笔时的有效字号：默认比例返 `None`（走档位或连续 em 的旧路径），否则返三元组
/// （em、行框高、基线同乘比例）。
fn label_scaled(rest: &Scratch<'_, '_>) -> Option<crate::metrics::TextEm> {
    (rest.font_scale != crate::tokens::FONT_SCALE_DEFAULT)
        .then(|| crate::label_text_em(rest.density, rest.font_scale))
}

/// 多行编辑框的行步进（像素）：默认比例是常量 20vp；比例不是 100% 时是行框高加
/// [`EDIT_LEADING`]，跟着字号走（否则大字号下相邻两行叠在一起）。
fn edit_step_px(rest: &Scratch<'_, '_>, font: FontSize) -> i32 {
    if rest.font_scale == crate::tokens::FONT_SCALE_DEFAULT {
        px(EDIT_STEP, rest.density)
    } else {
        line_box_h(rest, font).saturating_add(px(EDIT_LEADING, rest.density))
    }
}

/// 输入框的文字区带：左右各让 6×密度 像素（`di` = 密度）。`bx`、`bw` 是输入框的横坐标
/// 与宽；返（区带左沿，区带宽）。lib.rs `place_input_caret` 同值单源。
/// 空输入框里占位字的起点：文字起排的位置；置焦时光标画在那里，占位字让在它后面。
fn placeholder_x(bx: i32, focused: bool, di: crate::Density) -> i32 {
    bx.saturating_add(px(INPUT_ZONE_PAD, di))
        .saturating_add(if focused { px(INPUT_CARET_W + PLACEHOLDER_CARET_GAP, di) } else { 0 })
}

fn text_zone(bx: i32, bw: i32, di: crate::Density) -> (i32, i32) {
    (bx.saturating_add(px(INPUT_ZONE_PAD, di)), bw.saturating_sub(px(2 * INPUT_ZONE_PAD, di)))
}

fn text_line(rest: &Scratch<'_, '_>, text: &[u8], caret: usize, bx: i32, bw: i32) -> TextLine {
    let di = rest.density;
    let (zone_x, zone_w) = text_zone(bx, bw, di);
    let room = zone_w.max(0);
    let w = text_width(rest, text);
    let w_before = text_width(rest, &text[..caret.min(text.len())]);
    if w <= room {
        TextLine { x: zone_x, caret_x: zone_x.saturating_add(w_before), over: false }
    } else {
        let hidden = w_before.saturating_sub(room).clamp(0, w.saturating_sub(room));
        TextLine {
            x: zone_x.saturating_sub(hidden),
            caret_x: zone_x.saturating_add(w_before).saturating_sub(hidden),
            over: true,
        }
    }
}

/// 这一段文字落笔的宽：文字引擎在位时是引擎量的宽，点阵路径是逐字节推进量之和
/// （与点阵落笔的推进同源）。档位见 [`label_size`]。
fn text_width(rest: &Scratch<'_, '_>, text: &[u8]) -> i32 {
    let (font, em) = label_size(rest);
    let tier = crate::desc::scale_to_u8(font);
    let (w, _) = match rest.engine.as_deref() {
        Some(engine) if em > 0 => engine.measure_px(text, em),
        Some(engine) => engine.measure(text, tier),
        None => ProportionalTextMetrics.measure(text, tier),
    };
    i32::try_from(w).unwrap_or(i32::MAX)
}

/// 多行编辑框的首行：行框（标签字高，密度 1 即 16）上沿在框上沿之下 12 像素，行步进 20
/// （都是密度 1 像素，随密度）。
const EDIT_ROW0: i32 = 12;
const EDIT_STEP: i32 = 20;
/// 行步进里行框高之外的那一段（密度 1 像素）：20 = 行框高 16 + 4。
const EDIT_LEADING: i32 = 4;

/// 多行编辑框一屏放得下的行数（框高 96 即四行——默认比例下边框 2、首行上沿 12、行步进
/// 20 乘密度、行框高是随密度的标签字高，所有量同倍，行数不随密度变）。字号比例不是
/// 100% 时行框高与行步进跟着字号走，一屏放得下的行数随之变少。
fn edit_rows_fit(bh: i32, rest: &Scratch<'_, '_>, font: FontSize) -> usize {
    let di = rest.density;
    let cell_h = line_box_h(rest, font);
    let room = (bh - px(2, di) - px(EDIT_ROW0, di) - cell_h).max(0) / edit_step_px(rest, font);
    usize::try_from(room).unwrap_or(0) + 1
}

/// 多行编辑框的换行计划：每一行的字节区间 `[start, end)`（上限不含）。行尾的
/// 空格与换行符归在上一行的区间里（空格不显、换行符不出字形），下一行从它们
/// 之后起。行数上限 = 内容的字节数帽（最坏每个字节一行）。
const EDIT_LINES_MAX: usize = crate::TEXT_INLINE;

struct LinePlan {
    lines: [(u8, u8); EDIT_LINES_MAX],
    rows: usize,
}

impl LinePlan {
    /// 有字的行数。
    fn rows(&self) -> usize {
        self.rows
    }

    /// 第 `row` 行的字节区间。
    fn line(&self, row: usize) -> (usize, usize) {
        let (s, e) = self.lines[row.min(self.rows.saturating_sub(1))];
        (usize::from(s), usize::from(e))
    }

}

/// 光标在哪一行：`caret` 是光标在 `text` 里的字节偏移。落在某一行的字里就是那一行；
/// 正好落在行尾时，硬换行（换行符之前）的行尾归这一行，软断点（行尾空格之后）归
/// 下一行的行首；文字以换行符结尾、光标在其后时，那一行没有字可画，返行数。
fn caret_row_of(plan: &LinePlan, text: &[u8], caret: usize) -> usize {
    let rows = plan.rows();
    for r in 0..rows {
        let (_, e) = plan.line(r);
        if caret < e {
            return r;
        }
        if caret == e {
            if r + 1 == rows || text[e..plan.line(r + 1).0].contains(&b'\n') {
                return r;
            }
        }
    }
    rows
}

/// UTF-8 一个码点的字节数（按首字节的前几位数；续字节当单字节）。
fn utf8_step(lead: u8) -> usize {
    match lead {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 1,
    }
}

/// UTF-8 码点个数（首字节与续字节之分；非法的续字节各算一个）。
fn codepoint_count(text: &[u8]) -> usize {
    text.iter().filter(|&&b| (b & 0xC0) != 0x80).count()
}

/// 多行编辑框的换行：贪心。显式换行（U+000A）处必断；空格之后可断；没有可断点
/// 而下一个码点放不下时在它前面硬断；行首的码点自身就比区带宽时独立成行（不丢
/// 字）。量宽走 [`text_width`]——与每一行的落笔同源。`bw` 是输入框的宽。
fn plan_lines(rest: &Scratch<'_, '_>, text: &[u8], bw: i32) -> LinePlan {
    let zone_w = text_zone(0, bw, rest.density).1;
    let len = text.len();
    let mut plan = LinePlan { lines: [(0, 0); EDIT_LINES_MAX], rows: 0 };
    let mut start = 0usize;
    while start < len && plan.rows < EDIT_LINES_MAX {
        // 逐码点装这一行：`end` 是放得下的最后一处，`brk` 是最近的可断点（行终、下行起）。
        let mut end = start;
        let mut brk = None;
        let mut cur = start;
        let mut newline = false;
        while cur < len {
            let next = cur.saturating_add(utf8_step(text[cur])).min(len);
            if text[cur] == b'\n' {
                brk = Some((cur, next));
                newline = true;
                break;
            }
            if text_width(rest, &text[start..next]) <= zone_w {
                end = next;
                if text[cur] == b' ' {
                    brk = Some((next, next));
                }
            } else {
                break;
            }
            cur = next;
        }
        let own = if cur < len { cur.saturating_add(utf8_step(text[cur])).min(len) } else { len };
        let (line_end, next_start) = if cur >= len {
            (len, len)
        } else if newline {
            brk.unwrap_or((cur, own))
        } else if let Some((e, n)) = brk.filter(|&(e, n)| e > start && n > start) {
            (e, n)
        } else if end > start {
            (end, end)
        } else {
            (own, own)
        };
        plan.lines[plan.rows] = (start as u8, line_end as u8);
        plan.rows += 1;
        start = next_start;
    }
    plan
}

/// scratch 游标切分：产出与整体同寿命 `'a` 的独占子片（mem::replace
/// 借移——零 unsafe 的流式 split）；余量不足 n → None。
fn take_scratch<'a>(rest: &mut Scratch<'a, '_>, n: usize) -> Option<&'a mut [GlyphPos]> {
    if n == 0 || rest.glyphs.len() < n {
        return None;
    }
    let owned: &'a mut [GlyphPos] = core::mem::replace(&mut rest.glyphs, &mut []);
    let (head, tail): (&'a mut [GlyphPos], &'a mut [GlyphPos]) = owned.split_at_mut(n);
    rest.glyphs = tail;
    Some(head)
}

/// 矢量文字落笔内核：`em_px > 0` 时按连续像素字号落笔（行框高与基线由 `em_px` 推出），
/// 否则按四档字号 `scale`。
#[allow(clippy::too_many_arguments)]
fn emit_vector_text_px<'a>(
    rest: &mut Scratch<'a, '_>,
    text: &[u8],
    scale: FontSize,
    em_px: u16,
    scaled: Option<crate::metrics::TextEm>,
    x: i64,
    y: i64,
    center: Option<(i64, i64, i64)>,
    fg: Color,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) -> bool {
    let tier = crate::desc::scale_to_u8(scale);
    // 先量后画：量宽只借一下引擎，画的时候再独占。量宽（一次完整排版）**只在
    // 居中时需要**——非居中文字的 x/y 由字号常量推出，不排版。
    let (x, baseline_y) = {
        let Some(engine) = rest.engine.as_deref() else { return false };
        // 三种取法，对应文字的三种来源：用户比例下的档位文字（行框三样同乘比例）、连续像素字号
        // （按 em 推）、默认比例的档位文字（档位原值）。
        let (label_h, baseline) = if let Some(te) = scaled {
            (te.line_h as i64, i64::from(te.baseline))
        } else if em_px > 0 {
            (
                i64::from(crate::metrics::line_height_for_em(em_px)),
                i64::from(crate::metrics::baseline_for_em(em_px)),
            )
        } else {
            (scale.cell_h() as i64, i64::from(scale.baseline_px()))
        };
        let (x, y) = match center {
            Some((x0, zone_w, h)) => {
                let measure_w = if let Some(te) = scaled {
                    engine.measure_px(text, te.em).0
                } else if em_px > 0 {
                    engine.measure_px(text, em_px).0
                } else {
                    engine.measure(text, tier).0
                };
                let x = x0 + (zone_w - measure_w as i64).max(0) / 2;
                let y = y + (h - label_h).max(0) / 2;
                (x, y)
            }
            None => (x, y),
        };
        (i64_to_i32_sat(x), i64_to_i32_sat(y + baseline))
    };
    // 字形按有效 em 排：用户比例下的档位文字用乘过比例的 em。
    let em_px = scaled.map_or(em_px, |te| te.em);
    // 字形存储那一路画不了的段（落笔清单不够、登记表里没有、命令表满）照整段并图画。
    if rest.store.is_some() && emit_text_stored_px(rest, text, tier, em_px, x, baseline_y, fg, enc, rep) {
        return true;
    }
    emit_text_merged_px(rest, text, tier, em_px, x, baseline_y, fg, enc, rep)
}

/// [`emit_text_merged`] 的连续像素字号形态：`em_px > 0` 走引擎的 `shape_px`。
fn emit_text_merged_px<'a>(
    rest: &mut Scratch<'a, '_>,
    text: &[u8],
    tier: u8,
    em_px: u16,
    x: i32,
    baseline_y: i32,
    fg: Color,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) -> bool {
    let drawn = emit_text_merged_px_inner(rest, text, tier, em_px, x, baseline_y, fg, enc, rep);
    if drawn {
        rest.tally.merged += 1;
    } else {
        rest.tally.fallbacks += 1;
    }
    drawn
}

/// [`emit_text_merged_px`] 的本体：返 `false` = 没画上（引擎不在位、没有墨、字节
/// 缓冲不够、命令表满了）。
fn emit_text_merged_px_inner<'a>(
    rest: &mut Scratch<'a, '_>,
    text: &[u8],
    tier: u8,
    em_px: u16,
    x: i32,
    baseline_y: i32,
    fg: Color,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) -> bool {
    let Some(engine) = rest.engine.as_deref_mut() else { return false };
    // 整段剩余字节缓冲借给引擎：用掉的前缀冻结成共享切片，余下还给后面的文字。
    let owned: &'a mut [u8] = core::mem::replace(&mut rest.bytes, &mut []);
    let shaped = if em_px > 0 {
        engine.shape_px(text, em_px, x, baseline_y, owned)
    } else {
        engine.shape(text, tier, x, baseline_y, owned)
    };
    let Some(shaped) = shaped.filter(|s| s.w > 0 && s.h > 0) else {
        rest.bytes = owned;
        return false;
    };
    let need = usize::try_from(shaped.w).unwrap_or(usize::MAX).saturating_mul(usize::try_from(shaped.h).unwrap_or(usize::MAX));
    if owned.len() < need {
        // 作画暂存区装不下这一段：整段缓冲还回去，调用方退回点阵。
        rest.bytes = owned;
        return false;
    }
    let (head, tail) = owned.split_at_mut(need);
    rest.bytes = tail;
    let rows: &'a [u8] = head;
    // 命令表满了也是没画上（用掉的前缀不再收回——同一帧里后面的文字多半也要退回）。
    match enc.fill_mask(Mask { w: shaped.w, h: shaped.h, rows }, shaped.x, shaped.y, fg, MaskBlend::Text) {
        Ok(()) => {
            rep.cmds += 1;
            true
        }
        Err(_) => false,
    }
}

/// [`emit_text_stored`] 的连续像素字号形态：`em_px > 0` 走引擎的 `plan_px`。
#[allow(clippy::too_many_arguments)]
fn emit_text_stored_px<'a>(
    rest: &mut Scratch<'a, '_>,
    text: &[u8],
    tier: u8,
    em_px: u16,
    x: i32,
    baseline_y: i32,
    fg: Color,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) -> bool {
    let collecting = rest.store.as_ref().is_some_and(|s| s.phase == StorePhase::Collect);
    // 缓存键按文本字节内容指纹（FNV-1a 64 位）而非栈指针地址建键，避免 3 个以上
    // 同类栈上格式化控件（Step/Badge/Select/Gauge 等）复用同一栈地址时经 swap_remove
    // 互换排位文本；同时使用 FIFO remove 保持相同内容节点的确定性消费顺序。
    #[cfg(feature = "vector")]
    let face_tag = rest.engine.as_deref().map_or(0u32, |e| u32::from(e.font_face()));
    #[cfg(feature = "vector")]
    let key = (crate::layout::text_fp(text), text.len(), x, (face_tag << 24) | (u32::from(em_px) << 8) | u32::from(tier));
    // 落笔遍（plan cache——vector 引擎专属：依赖 alloc 的 Vec 排位缓存；默认构建
    // 无 alloc，走下面的 plan）。
    #[cfg(feature = "vector")]
    if !collecting {
        let cached = rest.plan_cache.iter().position(|(k, _, _)| *k == key).map(|i| rest.plan_cache.remove(i));
        if let Some((_, n, line)) = cached {
            if n == 0 { return true; }
            if rest.engine.as_deref_mut().is_some_and(|e| e.restore_line(line)) {
                #[cfg(feature = "timing")]
                let _g = timing::emit();
                return emit_glyph_records(rest, n, baseline_y, fg, enc, rep);
            }
        }
    }
    let planned = {
        #[cfg(feature = "timing")]
        let _g = timing::plan();
        rest.engine.as_deref_mut().and_then(|e| {
            if em_px > 0 {
                e.plan_px(text, em_px, x)
            } else {
                e.plan(text, tier, x)
            }
        })
    };
    let Some(n) = planned else { return collecting };
    // 排位把空白字符跳过去之后，只含空白的段排出来零枚字：没有要画的，这一段就算画成了
    // （输入框里敲进一个空格就是这种段）——不算退回，不然每个渲染帧都记一笔退回点阵、
    // 还多发一条点阵命令。
    if n == 0 {
        return true;
    }
    if collecting {
        #[cfg(feature = "timing")]
        let _g = timing::collect();
        collect_glyphs(rest, n);
        // collect_glyphs 读完 placed 之后再取走排位留给落笔遍。
        #[cfg(feature = "vector")]
        if let Some(line) = rest.engine.as_deref_mut().and_then(|e| e.take_line()) {
            rest.plan_cache.push((key, n, line));
        }
        return true;
    }
    {
        #[cfg(feature = "timing")]
        let _g = timing::emit();
        emit_glyph_records(rest, n, baseline_y, fg, enc, rep)
    }
}

/// 收集那一遍：这一行的字形凡是登记表里没有的，光栅后写进存储区的空尾（从
/// `used` 起）并登记位置。写到放不下为止（`wall`），整清之后重来。
fn collect_glyphs(rest: &mut Scratch<'_, '_>, n: usize) {
    let (Some(store), Some(engine), Some(bytes)) = (rest.store.as_mut(), rest.engine.as_deref_mut(), rest.bytes.get_mut(..)) else {
        return;
    };
    for i in 0..n {
        if store.wall {
            return;
        }
        let Some(p) = engine.placed(i) else { return };
        if engine.lookup(p.key).is_some() {
            continue;
        }
        // 写进存储区空尾的开头（每一枚都从当前的 `used` 起）；放不下（或这一枚读不出
        // 来）这一遍就算到头。
        let Some(room) = bytes.get_mut(store.used..) else {
            store.wall = true;
            return;
        };
        let Some(b) = engine.raster(p.key, room) else {
            store.wall = true;
            return;
        };
        if b.w == 0 || b.h == 0 {
            engine.register(p.key, GlyphGeom::BLANK);
            continue;
        }
        let geom = GlyphGeom { left: b.left, top: b.top, w: b.w, h: b.h, off: store.used as u32 };
        store.used += geom.len();
        engine.register(p.key, geom);
    }
}

/// 落笔那一遍：这一行的每个有墨字形写一条落笔记录，再按「互不重叠的一段一批」
/// 录命令（重叠的连串见 [`merge_chain`]）。
#[allow(clippy::too_many_arguments)]
fn emit_glyph_records<'a>(
    rest: &mut Scratch<'a, '_>,
    n: usize,
    baseline_y: i32,
    fg: Color,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) -> bool {
    let Some(mut slots) = take_records(rest, n) else { return false };
    let hot: &'a [u8] = rest.store.as_ref().map_or(&[], |s| s.hot);
    // 待发区是记录的逻辑下标 `[lo, k)`；`chain` 是区里当前连串最早的那个字形。区一发
    // 出去就把它的记录从清单里切下去（切下去的片此后不再写，命令引用它到这一帧
    // 提交），`cut` 是清单可写余部对应的逻辑下标。
    let (mut k, mut lo, mut chain, mut cut) = (0usize, 0usize, 0usize, 0usize);
    let mut chained = false;
    for i in 0..n {
        let placed = rest.engine.as_deref().and_then(|e| e.placed(i));
        let geom = placed.and_then(|p| rest.engine.as_deref().and_then(|e| e.lookup(p.key)));
        let (Some(placed), Some(geom)) = (placed, geom) else { return false };
        if geom.is_blank() {
            continue;
        }
        let (gx, gy) = geom.at(placed.x, baseline_y);
        if u64::from(geom.off) + geom.len() as u64 > hot.len() as u64 {
            return false; // 登记的位置不在冻结的前缀里（存储区换过）
        }
        let cur = MaskRef { x: gx, y: gy, w: geom.w, h: geom.h, off: geom.off };
        // 同待发区里哪个字形有同一个像素都着墨，就同它（以及它所在的连串）连成一串。
        if let Some(j) = (lo..k).find(|&j| share_ink(hot, &slots[j - cut], &cur)) {
            chain = if chained { chain.min(j) } else { j };
            chained = true;
        } else {
            // 不着同一片像素：前一串到此为止——连串之前的照一批发，连串并成一张。
            if chained && k > chain + 1 {
                let region = take_span(&mut slots, cut, k);
                cut = k;
                if !emit_chain(&region[..], chain - lo, k - lo, hot, rest, fg, enc, rep) {
                    return false;
                }
                lo = k;
            }
            chained = false;
        }
        slots[k - cut] = cur;
        k += 1;
    }
    let region = take_span(&mut slots, cut, k);
    let sent = if chained && k > chain + 1 {
        emit_chain(&region[..], chain - lo, k - lo, hot, rest, fg, enc, rep)
    } else {
        flush_simple(&region[..], hot, fg, enc, rep)
    };
    if !sent {
        return false;
    }
    rest.tally.runs += 1;
    true
}

/// 从落笔清单的可写余部里把 `[from, to)` 这一段切下来（逻辑下标；`from` 是余部的
/// 起点）。切下来的片此后不再写。
fn take_span<'a>(slots: &mut &'a mut [MaskRef], from: usize, to: usize) -> &'a mut [MaskRef] {
    let owned: &'a mut [MaskRef] = core::mem::replace(slots, &mut []);
    let (head, tail) = owned.split_at_mut(to - from);
    *slots = tail;
    head
}

/// 两个蒙版（同出 `hot`）有没有同一个像素都着墨。位图框不交直接返 `false`；
/// 交的话只看交集那几列几行。
fn share_ink(hot: &[u8], a: &MaskRef, b: &MaskRef) -> bool {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = (i64::from(a.x) + i64::from(a.w), i64::from(a.y) + i64::from(a.h));
    let (bx1, by1) = (i64::from(b.x) + i64::from(b.w), i64::from(b.y) + i64::from(b.h));
    let (x1, y1) = (x1.min(bx1), y1.min(by1));
    if x1 <= i64::from(x0) || y1 <= i64::from(y0) {
        return false;
    }
    let cov = |m: &MaskRef, x: i32, y: i32| -> u8 {
        let col = usize::try_from(x - m.x).unwrap_or(usize::MAX);
        let row = usize::try_from(y - m.y).unwrap_or(usize::MAX);
        hot.get(m.off as usize + row * usize::from(m.w) + col).copied().unwrap_or(0)
    };
    for y in y0..i32::try_from(y1).unwrap_or(i32::MAX) {
        for x in x0..i32::try_from(x1).unwrap_or(i32::MAX) {
            if cov(a, x, y) != 0 && cov(b, x, y) != 0 {
                return true;
            }
        }
    }
    false
}

/// 待发区里的一串重叠字形收尾：`pending` 是待发区的记录，连串是其中的
/// `[chain, hi)`——连串之前的照一批发，连串并成一张。
#[allow(clippy::too_many_arguments)]
fn emit_chain<'a>(
    pending: &'a [MaskRef],
    chain: usize,
    hi: usize,
    hot: &'a [u8],
    rest: &mut Scratch<'a, '_>,
    fg: Color,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) -> bool {
    flush_simple(&pending[..chain], hot, fg, enc, rep)
        && (merge_chain(rest, &pending[chain..hi], hot, fg, enc, rep)
            || flush_simple(&pending[chain..hi], hot, fg, enc, rep))
}

/// 一批记录作为一条 `FillMasks` 录入。空批不录、算成功。
fn flush_simple<'a>(batch: &'a [MaskRef], hot: &'a [u8], fg: Color, enc: &mut CommandEncoder<'a>, rep: &mut PaintReport) -> bool {
    if batch.is_empty() {
        return true;
    }
    if enc.fill_masks(batch, hot, fg, MaskBlend::Text).is_err() {
        return false;
    }
    rep.cmds += 1;
    true
}

/// 位图框互相重叠的一串字形并成一张小蒙版（重叠处取大的覆盖率——与整段并图同
/// 一条规则），一条 `FillMask`。蒙版写在作画暂存区里；放不下返 `false`。
#[allow(clippy::too_many_arguments)]
fn merge_chain<'a>(
    rest: &mut Scratch<'a, '_>,
    chain: &'a [MaskRef],
    hot: &'a [u8],
    fg: Color,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) -> bool {
    let x0: i64 = chain.iter().map(|m| i64::from(m.x)).min().unwrap_or(0);
    let y0: i64 = chain.iter().map(|m| i64::from(m.y)).min().unwrap_or(0);
    let x1 = chain.iter().map(|m| i64::from(m.x) + i64::from(m.w)).max().unwrap_or(0);
    let y1 = chain.iter().map(|m| i64::from(m.y) + i64::from(m.h)).max().unwrap_or(0);
    let (Ok(w), Ok(h)) = (u32::try_from(x1 - x0), u32::try_from(y1 - y0)) else { return false };
    let (Some(wu), Some(hu)) = (usize::try_from(w).ok(), usize::try_from(h).ok()) else { return false };
    let Some(need) = wu.checked_mul(hu) else { return false };
    let owned: &'a mut [u8] = core::mem::replace(&mut rest.bytes, &mut []);
    if owned.len() < need {
        rest.bytes = owned; // 作画暂存区连这一张小蒙版都放不下
        return false;
    }
    let (head, tail) = owned.split_at_mut(need);
    rest.bytes = tail;
    head.fill(0);
    for m in chain.iter() {
        let (mw, mh) = (usize::from(m.w), usize::from(m.h));
        let (Some(src), Ok(dx), Ok(dy)) = (
            hot.get(m.off as usize..m.off as usize + mw * mh),
            usize::try_from(i64::from(m.x) - x0),
            usize::try_from(i64::from(m.y) - y0),
        ) else {
            continue;
        };
        for r in 0..mh {
            let (d0, s0) = ((dy + r) * wu + dx, r * mw);
            for (d, &c) in head[d0..d0 + mw].iter_mut().zip(&src[s0..s0 + mw]) {
                *d = (*d).max(c);
            }
        }
    }
    let (Ok(x), Ok(y)) = (i32::try_from(x0), i32::try_from(y0)) else { return false };
    if enc.fill_mask(Mask { w, h, rows: head }, x, y, fg, MaskBlend::Text).is_err() {
        return false;
    }
    rep.cmds += 1;
    true
}

/// scratch 游标切分：从落笔清单里取 `n` 条（产出与整体同寿命 `'a` 的独占片，
/// 同 [`take_scratch`] 的借移法）；余量不足返 `None`。
fn take_records<'a>(rest: &mut Scratch<'a, '_>, n: usize) -> Option<&'a mut [MaskRef]> {
    if n == 0 || rest.records.len() < n {
        return None;
    }
    let owned: &'a mut [MaskRef] = core::mem::replace(&mut rest.records, &mut []);
    let (head, tail) = owned.split_at_mut(n);
    rest.records = tail;
    Some(head)
}

/// 逆前序剔除走查（front-to-back）：子（尾兄先）→ 自身。可见叶子记
/// 入发射序（槽 + 视觉界快照免重算）；Rect 叶子界∩damage 计遮挡源。
/// `overflow` = 发射序缓冲满帽哨兵（调用方切回退走查——本走查的收集
/// 产物在溢出面被整段弃用）。
///
/// 波 2 移植件 XA 扩两面：①`d` 参语义扩为**有效窗 eff**（= damage ∩
/// 祖先 clip 界——叶子可见区按 eff 判，Scroll/List 子树溢出部分整剪）；
/// ②clip 节点子树段以 MARK_POP/`子树`/MARK_PUSH(界) 序入流——发射取
/// 逆恰成 `PUSH 子树 POP` 嵌套段（berry-gfx 裁剪栈回放）。clip 开关 =
/// kind 即登记（Scroll/List——「登记即开」的最小内嵌形态；泛化
/// per-slot 侧表挂 lib.rs 面后续刀）。
/// 绘制作用域的位图字数：每槽一位，盖满 [`crate::MAX_NODES`]。
pub(crate) const SCOPE_WORDS: usize = (crate::MAX_NODES + 63) / 64;

/// 绘制作用域（系统栏与安全区契约的墨面帧用）。`path` = 作用域根的祖先链加上
/// 作用域根子树里的每个节点——走查要经过的路径；`emit` = 作用域根子树里真正落笔
/// 的节点。设定后这一帧只画 `emit` 里的节点：祖先只借道、不发射、不计遮挡源；
/// 不在 `path` 里的子树整枝剪掉。位图按槽下标存——作用域的设定与清除由调用方
/// 夹在同一帧渲染的前后（`Ui::set_paint_scope` / `Ui::clear_paint_scope`），中间
/// 不过树变更。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct PaintScope {
    path: [u64; SCOPE_WORDS],
    emit: [u64; SCOPE_WORDS],
}

impl PaintScope {
    pub(crate) const fn new() -> Self {
        PaintScope { path: [0; SCOPE_WORDS], emit: [0; SCOPE_WORDS] }
    }

    #[inline]
    fn path_has(&self, slot: u32) -> bool {
        self.path.get(slot as usize >> 6).is_some_and(|w| w & (1u64 << (slot & 63)) != 0)
    }

    #[inline]
    fn emit_has(&self, slot: u32) -> bool {
        self.emit.get(slot as usize >> 6).is_some_and(|w| w & (1u64 << (slot & 63)) != 0)
    }

    fn path_add(&mut self, slot: u32) {
        if let Some(w) = self.path.get_mut(slot as usize >> 6) {
            *w |= 1u64 << (slot & 63);
        }
    }

    fn emit_add(&mut self, slot: u32) {
        if let Some(w) = self.emit.get_mut(slot as usize >> 6) {
            *w |= 1u64 << (slot & 63);
        }
    }

    /// 作用域里的槽是否被删（`Ui::remove` 后作用域作废用）。
    pub(crate) fn touches_any(&self, slots: &[u32]) -> bool {
        slots.iter().any(|&s| self.emit_has(s))
    }
}

/// 走查放行门：无作用域恒放行；有作用域只走 `path` 上的节点。
#[inline]
fn on_path(scope: Option<&PaintScope>, slot: u32) -> bool {
    scope.map_or(true, |s| s.path_has(slot))
}

/// 落笔门：无作用域恒落笔；有作用域只落 `emit` 里的节点。
#[inline]
fn may_emit(scope: Option<&PaintScope>, slot: u32) -> bool {
    scope.map_or(true, |s| s.emit_has(slot))
}

/// 由作用域根构造作用域：根的子树进 `emit`，根的祖先链进 `path`（`emit ⊆ path`）。
/// 零 panic：越界槽与死槽跳过，环按 `nodes.len()` 为帽放弃。
pub(crate) fn scope_from_roots(nodes: &[Option<Node>], roots: &[u32]) -> PaintScope {
    let mut s = PaintScope::new();
    'roots: for &r in roots {
        let Some(root) = nodes.get(r as usize).and_then(|o| o.as_ref()) else { continue };
        if !root.alive {
            continue;
        }
        // 子树进 emit：显式栈的前序走查（不用递归——树深可达 N）。
        let mut stack = [0u32; crate::MAX_NODES];
        let mut sp = 0usize;
        stack[sp] = r;
        sp += 1;
        let mut visited = 0usize;
        while sp > 0 {
            sp -= 1;
            let slot = stack[sp];
            let Some(n) = nodes.get(slot as usize).and_then(|o| o.as_ref()) else { continue };
            if !n.alive {
                continue;
            }
            visited += 1;
            if visited > nodes.len() {
                continue 'roots; // 环防御：这个根的作用域作废重来前先保住不变量
            }
            s.emit_add(slot);
            let mut c = n.first_child;
            let mut guard = 0usize;
            while c != NONE {
                guard += 1;
                if guard > nodes.len() || sp >= stack.len() {
                    continue 'roots;
                }
                match nodes.get(c as usize).and_then(|o| o.as_ref()) {
                    Some(ch) if ch.alive => {
                        stack[sp] = c;
                        sp += 1;
                        c = ch.next_sib;
                    }
                    _ => break,
                }
            }
        }
        // 祖先链进 path。
        let mut p = r;
        let mut guard = 0usize;
        loop {
            guard += 1;
            if guard > nodes.len() {
                break;
            }
            s.path_add(p);
            match nodes.get(p as usize).and_then(|o| o.as_ref()) {
                Some(n) if n.alive && n.parent != NONE && n.parent != p => p = n.parent,
                _ => break,
            }
        }
    }
    let mut i = 0usize;
    while i < SCOPE_WORDS {
        s.path[i] |= s.emit[i];
        i += 1;
    }
    s
}

#[allow(clippy::too_many_arguments)]
fn cull_walk(
    nodes: &[Option<Node>],
    slot: u32,
    scope: Option<&PaintScope>,
    opac: &[(NodeId, u8)],
    alpha_in: u8,
    ex: i64,
    ey: i64,
    d: &RectI,
    covered: &mut RectSet<COVERED_CAP>,
    order: &mut [u32; ORDER_CAP],
    bnds: &mut [RectI; ORDER_CAP],
    alphas: &mut [u8; ORDER_CAP],
    n_order: &mut usize,
    culled: &mut u32,
    overflow: &mut bool,
    hops: u32,
) {
    if hops as usize > nodes.len() {
        return; // 环防御
    }
    let Some(n) = nodes.get(slot as usize).and_then(|o| o.as_ref()) else { return };
    if !n.alive || !on_path(scope, slot) {
        return; // 死槽，或不在作用域路径上（整枝剪掉）
    }
    // 整层不透明度：登记了的节点把父的有效值与自己的相乘（[`node_alpha`]）；
    // 0 = 整枝不画——不收集、不计遮挡、不计 culled（它不是「被剔」，是不存在）。
    let alpha = node_alpha(opac, slot, alpha_in);
    if alpha == 0 {
        return;
    }
    let bx = ex + n.x as i64 + n.ox as i64;
    let by = ey + n.y as i64 + n.oy as i64;

    // clip 子窗：空窗 → 子树整剪（不复发不标段）。
    let clip_here = matches!(n.kind, ViewKind::Scroll | ViewKind::List);
    let child_eff = if clip_here { d.intersect(&RectI::new(i64_to_i32_sat(bx), i64_to_i32_sat(by), n.w, n.h)) } else { *d };
    let mark_clip = clip_here && !child_eff.is_empty();

    // 子先：沿 next_sib 走到链尾再 prev_sib 回走（尾兄先 = 后画者先看）。
    // clip 段开标记先入流（收集序 POP 前置——发射逆序读作 PUSH 首位；
    // 标记溢出 = 段界破缺 → overflow 切回退走查）。
    // 收起态 Collapse：子不发射（第三批三面同守卫——layout 不摆位 +
    // paint 不发射 + hit 不命中；陈旧 bounds 一致跳过）。
    if mark_clip {
        if *n_order < ORDER_CAP {
            order[*n_order] = MARK_POP;
            bnds[*n_order] = RectI::new(0, 0, 0, 0);
            *n_order += 1;
        } else {
            *overflow = true;
        }
    }
    let kids_live = !matches!(&n.props, Props::Collapse(cp) if !cp.expanded);
    if !(clip_here && child_eff.is_empty()) {
        let mut tail = if kids_live { n.first_child } else { NONE };
        let mut guard = 0usize;
        while tail != NONE {
            guard += 1;
            if guard > nodes.len() {
                return; // next_sib 环防御
            }
            match nodes.get(tail as usize) {
                Some(Some(c)) if c.alive => {
                    if c.next_sib == NONE {
                        break;
                    }
                    tail = c.next_sib;
                }
                _ => return,
            }
        }
        let mut sib = tail;
        let mut back = 0usize;
        while sib != NONE {
            back += 1;
            if back > nodes.len() {
                return; // prev_sib 环防御
            }
            cull_walk(nodes, sib, scope, opac, alpha, bx, by, &child_eff, covered, order, bnds, alphas, n_order, culled, overflow, hops + 1);
            match nodes.get(sib as usize) {
                Some(Some(c)) if c.alive => sib = c.prev_sib,
                _ => return,
            }
        }
    }
    // clip 段闭标记尾入流（发射逆序读作 POP 末位；界携 child_eff）。
    if mark_clip && *n_order < ORDER_CAP {
        order[*n_order] = MARK_PUSH;
        bnds[*n_order] = child_eff;
        *n_order += 1;
    } else if mark_clip {
        *overflow = true; // 标记溢出 = 段界破缺——整段弃用切回退走查
    }

    // 自身（子树最底 = 最后画）。容器无视觉内容不参与（Grid 同列——
    // 子格各自发射）；Image/Icon = 可见叶（§4.3——Text 同列走查，
    // 恒不计遮挡源）。组件件（Phase 2 三批 + 波2 批 C/D/E/F）入可见
    // 叶列（各自 emit_node 合成视觉）；不透明度不可证（Outlined 有
    // 洞 / Text 式无底）——与 Text 同列**恒不计遮挡源**（保守正确）。
    // Collapse/Card = 视觉容器（header 带/卡面自发射，子先画盖其
    // 上）。纯容器余员（Root/Col/Row/Pad/Grid/Scroll/List/Stack/
    // Spacer）无自身视觉面——子仍各自发射；批 F 后 41 kind 全渲染，
    // 无「渲染挂后续刀」残余。
    match n.kind {
        ViewKind::Rect
        | ViewKind::Text
        | ViewKind::Image
        | ViewKind::Icon
        | ViewKind::Button
        | ViewKind::Toggle
        | ViewKind::Slider
        | ViewKind::Progress
        | ViewKind::Check
        | ViewKind::Radio
        | ViewKind::Step
        | ViewKind::Seg
        | ViewKind::Divider
        | ViewKind::Tabs
        | ViewKind::Sbar
        | ViewKind::Badge
        | ViewKind::Tip
        | ViewKind::Collapse
        | ViewKind::Chip
        | ViewKind::Fab
        | ViewKind::Card
        | ViewKind::Select
        | ViewKind::Input
        | ViewKind::Edit
        | ViewKind::Canvas
        | ViewKind::Refresh
        | ViewKind::SwipeItem
        | ViewKind::DatePick
        | ViewKind::TimePick
        // 批 F（末刀三件）：Gauge/Qr/DragReorder 入可见叶列——41 kind
        // 渲染面收口（return 分支仅剩纯容器）。
        | ViewKind::Gauge
        | ViewKind::Qr
        | ViewKind::DragReorder => {}
        ViewKind::Root
        | ViewKind::Col
        | ViewKind::Row
        | ViewKind::Pad
        | ViewKind::Grid
        | ViewKind::Scroll
        | ViewKind::List
        | ViewKind::Stack
        | ViewKind::Spacer => return,
    }
    if !may_emit(scope, slot) {
        return; // 作用域帧里的借道祖先：子树画完了，自己不落笔、不计遮挡
    }
    let b = RectI::new(i64_to_i32_sat(bx), i64_to_i32_sat(by), n.w, n.h);
    // 剔除按视觉外界：damage 只碰到右下阴影区时本体矩形与之不相交，节点被整棵跳过，
    // 阴影不重画（gfx 阴影按 damage 裁剪，裁不到就不画）。
    let vis = crate::anim::visual_rect(b, n.shadow_blur).intersect(d);
    if vis.is_empty() || covered.is_covered(&vis) {
        *culled += 1; // §3.5：可见区空 → skip（culled++）
        return;
    }
    // 整层不透明度不到 255 或带圆角（四角有透明缺口）的 Rect 不铺满整块外接矩形，不计遮挡源。
    if matches!(&n.props, Props::Rect(p) if p.radius == 0) && alpha == 255 {
        covered.add(vis); // 实心直角不透明才计遮挡源（Text 蜂格有洞、圆角 Rect 四角透底、Image/Icon 与组件四件恒不计——§4.3 + 组件不透明度不可证，保守正确）
    }
    if *n_order < ORDER_CAP {
        order[*n_order] = slot;
        bnds[*n_order] = b;
        alphas[*n_order] = alpha;
        *n_order += 1;
    } else {
        *culled += 1; // 病态巨树缓冲收口（>512 可见叶子——契约 2x 外）
        *overflow = true; // 调用方切回退走查（可见不丢画面）
    }
}

/// 节点的有效整层不透明度：侧表里登记了的（按槽位查——侧表随树清、随子树清，登记的都是
/// 活节点），把父的有效值与自己的相乘（四舍五入，与图形库「自带透明度乘整层」同一个算式）；
/// 没登记的就是父的值。表短（几十条以内），线性查。
#[inline]
fn node_alpha(opac: &[(NodeId, u8)], slot: u32, alpha_in: u8) -> u8 {
    match opac.iter().find(|(id, _)| (id.0 & 0xFFFF) as u32 == slot) {
        Some((_, o)) => ((*o as u32 * alpha_in as u32 + 127) / 255) as u8,
        None => alpha_in,
    }
}

/// 回退走查（cull_walk 溢出面）：前序（自身先于子、头兄先）**直接发
/// 射**——无遮挡剔除、无序缓冲（画家序由走查序自证：先访问者先画、
/// 后访问者覆盖 = 与主路径前序发射同序）。damage 外叶子计 culled（与
/// 主路径语义一致）；环/死槽防御同主路径以 nodes.len() 为帽。
///
/// 波 2 移植件 XA：`d` 参语义同主路径扩为 eff 有效窗 + clip 段直接
/// Push/Pop 包夹（前序天然正确序；空窗跳整段——cull_walk 注同律）。
#[allow(clippy::too_many_arguments)]
fn emit_walk_all<'a>(
    nodes: &[Option<Node>],
    node_faces: &[u8],
    slot: u32,
    scope: Option<&PaintScope>,
    opac: &[(NodeId, u8)],
    alpha_in: u8,
    cur: &mut u8,
    ex: i64,
    ey: i64,
    d: &RectI,
    vp_rect: &RectI,
    icons: &'a dyn IconSource,
    symbols: Option<SymbolPack<'static>>,
    pressed: &PressedVis,
    focus_slot: u32,
    texts: &InputTexts,
    tokens: &crate::theme::Tokens,
    rest: &mut Scratch<'a, '_>,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
    hops: u32,
) {
    if hops as usize > nodes.len() {
        return; // 环防御
    }
    let Some(n) = nodes.get(slot as usize).and_then(|o| o.as_ref()) else { return };
    if !n.alive || !on_path(scope, slot) {
        return; // 死槽，或不在作用域路径上（整枝剪掉）
    }
    // 整层不透明度：登记了的节点把父的有效值与自己的相乘（[`node_alpha`]）；
    // 0 = 整枝不画——不收集、不计遮挡、不计 culled（它不是「被剔」，是不存在）。
    let alpha = node_alpha(opac, slot, alpha_in);
    if alpha == 0 {
        return;
    }
    let bx = ex + n.x as i64 + n.ox as i64;
    let by = ey + n.y as i64 + n.oy as i64;
    let b = RectI::new(i64_to_i32_sat(bx), i64_to_i32_sat(by), n.w, n.h);
    let clip_here = matches!(n.kind, ViewKind::Scroll | ViewKind::List);
    let child_eff = if clip_here { d.intersect(&b) } else { *d };

    // 自身先（前序 = 画家算法背到前：先画者先发射）。容器无视觉内容不
    // 参与（Grid 同列）；Image/Icon = 可见叶同主路径发射（§4.3）。
    // 组件件（Phase 2 三批）入可见叶列（emit_node 合成视觉）；余组
    // 件件同容器列——无视觉面，子仍走查（渲染挂后续刀）。作用域帧里不在
    // 落笔集的借道祖先不落笔（子树照走）。
    match n.kind {
        ViewKind::Rect
        | ViewKind::Text
        | ViewKind::Image
        | ViewKind::Icon
        | ViewKind::Button
        | ViewKind::Toggle
        | ViewKind::Slider
        | ViewKind::Progress
        | ViewKind::Check
        | ViewKind::Radio
        | ViewKind::Step
        | ViewKind::Seg
        | ViewKind::Divider
        | ViewKind::Tabs
        | ViewKind::Sbar
        | ViewKind::Badge
        | ViewKind::Tip
        | ViewKind::Collapse
        | ViewKind::Chip
        | ViewKind::Fab
        | ViewKind::Card
        | ViewKind::Select
        | ViewKind::Input
        | ViewKind::Edit
        | ViewKind::Canvas
        | ViewKind::Refresh
        | ViewKind::SwipeItem
        | ViewKind::DatePick
        | ViewKind::TimePick
        // 批 F（末刀三件）：Gauge/Qr/DragReorder 入发射列（cull_walk
        // 可见叶列同源——回退走查路径同律收口）。
        | ViewKind::Gauge
        | ViewKind::Qr
        | ViewKind::DragReorder => {
            if !may_emit(scope, slot) {
                // 作用域帧里的借道祖先：不落笔。
            } else if b.intersect(d).is_empty() {
                rep.culled += 1; // damage 外叶子
            } else {
                // 整层不透明度：只在有效值变了时录一条（`cur` 是回放的当前值）。
                if alpha != *cur && enc.set_alpha(alpha).is_ok() {
                    rep.cmds += 1;
                    *cur = alpha;
                }
                emit_node(nodes, node_faces, slot, &b, vp_rect, icons, symbols, pressed, focus_slot, texts, tokens, rest, enc, rep);
            }
        }
        ViewKind::Root
        | ViewKind::Col
        | ViewKind::Row
        | ViewKind::Pad
        | ViewKind::Grid
        | ViewKind::Scroll
        | ViewKind::List
        | ViewKind::Stack
        | ViewKind::Spacer => {}
    }

    // 子：头兄起流序（painter 序：后画者后访问 = 覆盖在前画者上）。
    // 收起态 Collapse：子不发射（主路径 kids_live 同守卫）。
    // 波 2 移植件 XA：clip 段直接包夹（前序正确序；空窗跳整段）。
    let clip_open = clip_here && !child_eff.is_empty();
    if clip_open {
        if enc.push_clip(GfxRect::new(child_eff.x, child_eff.y, child_eff.w, child_eff.h)).is_ok() {
            rep.cmds += 1;
        }
    }
    if !clip_here || !child_eff.is_empty() {
        let kids_live = !matches!(&n.props, Props::Collapse(cp) if !cp.expanded);
        let mut c = if kids_live { n.first_child } else { NONE };
        let mut guard = 0usize;
        while c != NONE {
            guard += 1;
            if guard > nodes.len() {
                return; // 子链环防御
            }
            match nodes.get(c as usize) {
                Some(Some(ch)) if ch.alive => {
                    emit_walk_all(nodes, node_faces, c, scope, opac, alpha, cur, bx, by, &child_eff, vp_rect, icons, symbols, pressed, focus_slot, texts, tokens, rest, enc, rep, hops + 1);
                    c = ch.next_sib;
                }
                _ => return, // 链上死槽 = 树结构异常，防御放弃余段
            }
        }
    }
    if clip_open {
        if enc.pop_clip().is_ok() {
            rep.cmds += 1;
        }
    }
}

/// 单节点发射（painter 序段）：Rect → fill_rect；Text → glyph run 组
/// scratch 子片；Image/Icon → `draw_image`（§4.3：源 = `pixels(id)`
/// Argb——blit 尺寸 = 源内在尺寸、v1 无缩放，`fg` Icon = 调色前景
/// （Argb 惰性——alpha 键即 tint，文档化）/ Image = 中性黑（无调色语
/// 义），`bg` 恒 None 透明底；dims 与 pixels 不一致 = 供件矛盾，loud
/// 后跳过不录——空绘不炸）。命令满帽（CmdError::Full）停录不炸；
/// drawn_px 按节点界 ∩ viewport 计（发射足迹——与录入成功无关）。
///
/// **密度**：组件 kind 臂里写死的像素（描边厚、滑块径、留白、行高、阴影步长、
/// 图标边长、符号蒙版……）都是密度 1 常量，经 [`px`] 乘 `rest.density`；文字经
/// `emit_widget_text` / `emit_text_at` 按随密度的字号档落笔。**不随密度**的：Rect
/// 的 `radius`（调用方给的像素）、Text 的字号档、Image/Icon 的尺寸、Divider 的
/// inset、Card 的 `corner_radius`、Col/Row/Pad 的分配面——它们是应用给的像素。
/// 一行文字的发射（Text 节点一行 = 一次调用）：矢量引擎路径或点阵回退，`y` = 行顶。
/// 文本行宽（px），与 [`emit_text_line`] 同源的字体选择：矢量引擎在位走引擎测量，
/// 否则点阵 atlas 步进累加。尾省略的预算计算用。
fn text_line_w_px(rest: &Scratch<'_, '_>, p: &crate::desc::TextProps, text: &[u8]) -> u32 {
    let scaled_tier = (p.style.px_size == 0 && rest.font_scale != crate::tokens::FONT_SCALE_DEFAULT)
        .then(|| crate::metrics::TextEm::tier(p.style.scale, rest.font_scale));
    let em_px = crate::text_px_scaled(p.style.scale, p.style.px_size, rest.font_scale);
    if let Some(engine) = rest.engine.as_deref() {
        let w = if let Some(te) = scaled_tier {
            engine.measure_px(text, te.em).0
        } else if em_px > 0 {
            engine.measure_px(text, em_px).0
        } else {
            engine.measure(text, crate::desc::scale_to_u8(p.style.scale)).0
        };
        return u32::try_from(w.max(0)).unwrap_or(u32::MAX);
    }
    let font = if rest.font_scale == crate::tokens::FONT_SCALE_DEFAULT || em_px == 0 {
        p.style.scale
    } else {
        crate::metrics::tier(crate::metrics::nearest_tier_for_em(em_px))
    };
    let atlas = font.atlas();
    text.iter().map(|&c| atlas.advance(c) as u32).fold(0u32, u32::saturating_add)
}

/// 在给定宽度预算内求最长可装入前缀（UTF-8 按字符边界步进，绝不把多字节汉字截断成半个
/// UTF-8 导致矢量引擎拒绝并退回点阵乱码；非 UTF-8 输入才退回逐字节步进）。
fn fit_prefix_utf8(bytes: &[u8], budget: u32, mut measure: impl FnMut(&[u8]) -> u32) -> (usize, u32) {
    let mut fit = 0usize;
    let mut fit_w = 0u32;
    if let Ok(s) = core::str::from_utf8(bytes) {
        for (idx, ch) in s.char_indices() {
            let next = idx + ch.len_utf8();
            let w = measure(&bytes[..next]);
            if w > budget {
                break;
            }
            fit = next;
            fit_w = w;
        }
    } else {
        while fit < bytes.len() {
            let w = measure(&bytes[..fit + 1]);
            if w > budget {
                break;
            }
            fit += 1;
            fit_w = w;
        }
    }
    (fit, fit_w)
}

/// 单行文本比盒子宽时的尾省略：最长前缀 + "..."（预算 = 盒宽 − 省略号宽），整段裁到盒子
/// （`PushClip`/`PopClip`，只在溢出时发生——测量取整误差也不会压过右邻）。
fn emit_text_ellipsized<'a>(
    rest: &mut Scratch<'a, '_>,
    p: &crate::desc::TextProps,
    text: &[u8],
    b: &RectI,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) {
    let box_w = b.w.max(0) as u32;
    let ell: &[u8] = b"...";
    let ell_w = text_line_w_px(rest, p, ell);
    let budget = box_w.saturating_sub(ell_w);
    let (fit, fit_w) = fit_prefix_utf8(text, budget, |prefix| text_line_w_px(rest, p, prefix));
    let clipped = enc.push_clip(GfxRect::new(b.x, b.y, b.w, b.h)).is_ok();
    if clipped {
        rep.cmds += 1;
    }
    if fit > 0 {
        emit_text_line(rest, p, &text[..fit], b.x, b.y, enc, rep);
    }
    if fit < text.len() {
        emit_text_line(rest, p, ell, b.x.saturating_add(fit_w as i32), b.y, enc, rep);
    }
    if clipped && enc.pop_clip().is_ok() {
        rep.cmds += 1;
    }
}

fn emit_text_line<'a>(
    rest: &mut Scratch<'a, '_>,
    p: &crate::desc::TextProps,
    text: &[u8],
    x: i32,
    y: i32,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) {
    let scaled_tier = (p.style.px_size == 0 && rest.font_scale != crate::tokens::FONT_SCALE_DEFAULT)
        .then(|| crate::metrics::TextEm::tier(p.style.scale, rest.font_scale));
    let em = scaled_tier.map_or_else(|| crate::text_px_scaled(p.style.scale, p.style.px_size, rest.font_scale), |te| te.em);
    if rest.engine.is_some() {
        let drawn = emit_vector_text_px(rest, text, p.style.scale, em, scaled_tier, i64::from(x), i64::from(y), None, p.style.fg, enc, rep);
        if drawn {
            return;
        }
    }
    let take = text.len().min(rest.glyphs.len());
    if take == 0 {
        return;
    }
    let Some(piece) = take_scratch(rest, take) else { return };
    let font = if rest.font_scale == crate::tokens::FONT_SCALE_DEFAULT || em == 0 {
        p.style.scale
    } else {
        crate::metrics::tier(crate::metrics::nearest_tier_for_em(em))
    };
    let atlas = font.atlas();
    let mut gx = i64::from(x);
    for i in 0..take {
        piece[i] = GlyphPos { ch: text[i], x: i64_to_i32_sat(gx), y };
        gx += atlas.advance(text[i]) as i64;
    }
    let glyphs: &'a [GlyphPos] = piece; // 冻结为共享——run 引用钉调用方缓冲
    let run = GlyphRun { atlas, glyphs, fg: p.style.fg, bg: p.style.bg };
    if enc.draw_glyph_run(run).is_ok() {
        rep.cmds += 1;
    }
}

fn emit_node<'a>(
    nodes: &[Option<Node>],
    node_faces: &[u8],
    slot: u32,
    b: &RectI,
    vp_rect: &RectI,
    icons: &'a dyn IconSource,
    symbols: Option<SymbolPack<'static>>,
    pressed: &PressedVis,
    focus_slot: u32,
    texts: &InputTexts,
    tokens: &crate::theme::Tokens,
    rest: &mut Scratch<'a, '_>,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) {
    let Some(n) = nodes.get(slot as usize).and_then(|o| o.as_ref()) else { return };
    let d = rest.density;
    let di = d;
    match &n.props {
        Props::Rect(p) => {
            // G4 刀 2a'：投影先于本体（gfx 的 DrawShadow 右下偏移——本体盖住左上角）
            if n.shadow_blur > 0 {
                if enc.draw_shadow(GfxRect::new(b.x, b.y, b.w, b.h), scaled_r(rest, n.shadow_blur as u32).max(1) as u32).is_ok() {
                    rep.cmds += 1;
                }
            }
            // radius 是调用方给的像素，不随密度（密度由应用按档位算——vp()），但乘全局主题
            // 圆角系数（`Ui::set_radius_scale`；默认 1000 即原样）。
            // radius=0 单条 fill_rect。radius>0：真圆角档（缺省）一条抗锯齿圆角
            // 填充（[`fill_rounded`]）；关档时走刀 3 的圆角带状分解——中带整宽 +
            // 上下 r 行逐行内缩，无反走样（整数像素硬边），命令耗 = 每行 1 条 +
            // 中带 1 条（r=24 就是 49 条，六张卡就把 256 的命令帽挤满）。no_std
            // 无 libm——整数牛顿 isqrt（ceil 形 = isqrt(n-1)+1）零浮点。
            let r = scaled_r(rest, p.radius as u32).min((b.w.min(b.h).max(0) as u32) / 2) as i32;
            if r <= 0 {
                // G4 刀 2a''：有渐变走 FillRectGradientV（直角矩形）；无则纯色
                let ok = enc.fill_rect(GfxRect::new(b.x, b.y, b.w, b.h), p.bg).is_ok();
                if ok {
                    rep.cmds += 1;
                }
            } else if true_corners() {
                fill_rounded(enc, b.x, b.y, b.w, b.h, r as u32, p.bg, rep);
            } else {
                // isqrt(n)（n ≥ 0）：牛顿迭代整数收敛（初值 n 保证递减到
                // 解——经典不变式 g > n/g ⇒ g 递减且不穿根）。
                let isqrt = |n: i32| -> i32 {
                    if n <= 0 {
                        return 0;
                    }
                    let mut g = n;
                    let mut t = (g + n / g) / 2;
                    while t < g {
                        g = t;
                        t = (g + n / g) / 2;
                    }
                    g
                };
                // dx(row) = r - ceil(sqrt(r² - dy²))；dy ∈ [0, r-1]。
                let corner_dx = |r: i32, dy: i32| -> i32 {
                    let n = r * r - dy * dy;
                    // ceil(sqrt(n)) = isqrt(n-1)+1（n ≥ 1）
                    let cs = if n <= 1 { n } else { isqrt(n - 1) + 1 };
                    r - cs
                };
                let mut ok = 0usize;
                for row in 0..r {
                    let dy = r - 1 - row;
                    let dx = corner_dx(r, dy).max(1);
                    if dx <= 0 || b.w - 2 * dx <= 0 {
                        continue;
                    }
                    if enc
                        .fill_rect(GfxRect::new(b.x + dx, b.y + row, b.w - 2 * dx, 1), p.bg)
                        .is_ok()
                    {
                        ok += 1;
                    }
                }
                if enc
                    .fill_rect(GfxRect::new(b.x, b.y + r, b.w, b.h - 2 * r), p.bg)
                    .is_ok()
                {
                    ok += 1;
                }
                for row in 0..r {
                    let dy = r - 1 - row;
                    let dx = corner_dx(r, dy).max(1);
                    if dx <= 0 || b.w - 2 * dx <= 0 {
                        continue;
                    }
                    if enc
                        .fill_rect(
                            GfxRect::new(b.x + dx, b.y + b.h - r + row, b.w - 2 * dx, 1),
                            p.bg,
                        )
                        .is_ok()
                    {
                        ok += 1;
                    }
                }
                rep.cmds += ok;
            }
        }
        Props::Image(p) => {
            // [paint-exempt] 黑色哨兵实参：Image 像素即色（ARGB 经 D28
            // icons 槽），fg 形参对此臂是死实参非视觉色（豁免清单 #1）。
            emit_image(
                icons, symbols, false, p.res, Color { r: 0, g: 0, b: 0 }, p.w, p.h, b.x, b.y, enc, rep,
            );
        }
        Props::Icon(p) => {
            emit_image(icons, symbols, true, p.id, p.fg, p.w, p.h, b.x, b.y, enc, rep);
        }
        Props::Text(p) => {
            // 节点级字体脸覆写：临时切到节点指定的脸（如 Mono），本节点画完恢复原默认脸。
            let node_face = node_faces.get(slot as usize).copied().unwrap_or(crate::metrics::FACE_INHERIT);
            let prev_face = if node_face != crate::metrics::FACE_INHERIT {
                rest.engine.as_deref_mut().and_then(|e| {
                    let prev = e.font_face();
                    let want = u16::from(node_face);
                    (prev != want && e.set_font_face(want)).then_some(prev)
                })
            } else {
                None
            };
            if rest.engine.is_some() {
                if let Some(bg) = p.style.bg {
                    if enc.fill_rect(GfxRect::new(b.x, b.y, b.w, b.h), bg).is_ok() {
                        rep.cmds += 1;
                    }
                }
            }
            let len = usize::from(p.text.len);
            let fp = crate::layout::text_fp(&p.text.bytes[..len]);
            let id = crate::pack_id(slot as usize, n.gen);
            let entry = rest.wrap.iter().flatten().find(|e| e.fp != 0 && e.fp == fp && e.node == id).copied();
            match entry {
                // 换行（L5 首刀）：按计划逐行切片、行距 = meas_h。
                Some(e) => {
                    let mut r = 0usize;
                    while r < usize::from(e.rows_n) {
                        let (a, z) = (usize::from(e.starts[r]), usize::from(e.starts[r + 1]).min(len));
                        if z > a {
                            emit_text_line(rest, p, &p.text.bytes[a..z], b.x, b.saturating_add_row(r, n.meas_h), enc, rep);
                        }
                        r += 1;
                    }
                }
                None => {
                    let text = &p.text.bytes[..len];
                    if text_line_w_px(rest, p, text) > b.w.max(0) as u32 {
                        emit_text_ellipsized(rest, p, text, b, enc, rep);
                    } else {
                        emit_text_line(rest, p, text, b.x, b.y, enc, rep);
                    }
                }
            }
            if let Some(prev) = prev_face {
                if let Some(e) = rest.engine.as_deref_mut() {
                    let _ = e.set_font_face(prev);
                }
            }
        }
        Props::Button(p) => {
            // 设计圆角由形状令牌 `shape::BUTTON` 定（现役 full 即胶囊——OH ButtonType.Capsule 的缺省形），
            // 走解析抗锯齿的圆角填充，圆边有过渡色；描边厚随密度。经 `surface_radius` 乘主题圆角系数：
            // 默认即胶囊；调小成普通圆角、调到 0 成直角；调大由 raster 钳在短边的一半，仍是胶囊。
            // 开关的轨与圆钮、滑杆、单选、徽标、圆形悬浮按钮是功能几何，不随圆角系数变。
            let caps_r = surface_radius(rest, crate::tokens::shape::BUTTON, (b.h.max(0) as u32) / 2);
            match p.style {
                ButtonStyle::Filled => {
                    // 波 2 移植件 XA 三态查表：disabled > pressed > normal
                    // （禁用锁死优先——禁用件不表达按压反馈；色值 theme
                    // 单源，tokens.w.accent_pressed 先例同律）。
                    let (bg, fg) = match pressed.state(slot) {
                        NodeVisState::Disabled => {
                            (tokens.bg_disabled, tokens.fg_disabled)
                        }
                        NodeVisState::Pressed => (tokens.w.accent_pressed, tokens.w.on_accent),
                        NodeVisState::Normal => (tokens.w.accent, tokens.w.on_accent),
                    };
                    fill_rounded_a(enc, b.x, b.y, b.w, b.h, caps_r, bg, rep);
                    emit_widget_text(p.label.as_bytes(), b.x, b.w, b.y, b.h, fg, rest, enc, rep);
                }
                ButtonStyle::Outlined => {
                    // 胶囊环（[`fill_ring`]：外胶囊填描边色、内胶囊填组件面色）。
                    // 引擎没有环形原语、也不知道按钮底下是什么颜色，内胶囊不
                    // 透明。三态查表（Filled 同律 disabled > pressed > normal）：
                    // disabled 描边/标签换禁用灰；pressed 描边换
                    // tokens.w.accent 暗档（描边即反馈面）。
                    let (bc, fg) = match pressed.state(slot) {
                        NodeVisState::Disabled => {
                            (tokens.fg_disabled, tokens.fg_disabled)
                        }
                        NodeVisState::Pressed => (tokens.w.accent_pressed, tokens.w.on_surface),
                        NodeVisState::Normal => (tokens.w.outline, tokens.w.on_surface),
                    };
                    let t = px(BUTTON_BORDER, di).min(b.w / 2).min(b.h / 2).max(1);
                    fill_ring(enc, b, t, caps_r as i32, bc, tokens.bg_comp, rep);
                    emit_widget_text(p.label.as_bytes(), b.x, b.w, b.y, b.h, fg, rest, enc, rep);
                }
                ButtonStyle::Text => {
                    // 三态查表同律：disabled 标签换禁用灰；pressed 标签换
                    // tokens.w.accent 暗档（无底无描边——标签即反馈面）。
                    let fg = match pressed.state(slot) {
                        NodeVisState::Disabled => tokens.fg_disabled,
                        NodeVisState::Pressed => tokens.w.accent_pressed,
                        NodeVisState::Normal => tokens.w.on_surface,
                    };
                    emit_widget_text(p.label.as_bytes(), b.x, b.w, b.y, b.h, fg, rest, enc, rep);
                }
            }
        }
        Props::Toggle(p) => {
            // 轨是真胶囊（r=h/2）、手柄是圆（r=d/2）——都走解析抗锯齿的圆角
            // 填充，圆边有过渡色。disabled 档轨换禁用灰（禁用优先于 checked
            // 表色）。
            let track = if pressed.is_disabled(slot) {
                tokens.bg_disabled
            } else if p.checked {
                tokens.w.accent
            } else {
                tokens.w.track_off
            };
            fill_rounded_a(enc, b.x, b.y, b.w, b.h, (b.h.max(0) as u32) / 2, track, rep);
            let margin = px(TOGGLE_KNOB_MARGIN, di);
            let knob = (b.h - 2 * margin).max(0); // 滑块边长（32 高 → 24；随密度）
            let kx = if p.checked { b.x + b.w - margin - knob } else { b.x + margin };
            fill_rounded_a(enc, kx, b.y + margin, knob, knob, (knob as u32) / 2, tokens.w.knob, rep);
        }
        Props::Slider(p) => {
            // 轨与已拖过的那一段是圆头条（r=轨高的一半），手柄是圆——解析抗锯齿。
            let yc = b.y + b.h / 2;
            let track_h = px(SLIDER_TRACK_H, di);
            let ty = yc - track_h / 2;
            let track_r = (track_h.max(0) as u32) / 2;
            fill_rounded_a(enc, b.x, ty, b.w, track_h, track_r, tokens.w.track_dim, rep);
            // 拖动圆行程 = [x+inset, x+w−inset]（inset = 圆半径——与
            // lib.rs slider_permille_at 命中映射同式单源
            // crate::SLIDER_KNOB_D×密度/2）；填充至圆心。
            let inset = crate::damage::u32_to_i32_sat(crate::vp(crate::SLIDER_KNOB_D, d) / 2);
            let usable = (b.w as i64 - 2 * inset as i64).max(1);
            let frac = p.value.min(crate::PERMILLE_MAX) as i64 * usable
                / crate::PERMILLE_MAX as i64;
            let thumb_cx = b.x as i64 + inset as i64 + frac;
            let fill_w = i64_to_i32_sat(thumb_cx - b.x as i64);
            fill_rounded_a(enc, b.x, ty, fill_w, track_h, track_r, tokens.w.accent, rep);
            let kd = crate::damage::u32_to_i32_sat(crate::vp(crate::SLIDER_KNOB_D, d));
            fill_rounded_a(
                enc,
                i64_to_i32_sat(thumb_cx) - kd / 2,
                yc - kd / 2,
                kd,
                kd,
                (kd.max(0) as u32) / 2,
                tokens.w.knob,
                rep,
            );
        }
        Props::Progress(p) => {
            fill(enc, b.x, b.y, b.w, b.h, tokens.w.track_dim, rep);
            let fw = p.value.min(crate::PERMILLE_MAX) as i64 * b.w as i64
                / crate::PERMILLE_MAX as i64;
            fill(enc, b.x, b.y, i64_to_i32_sat(fw), b.h, tokens.w.accent, rep);
        }
        // Check（内在恒 24×24×密度）：未选 = 圆角方环的符号蒙版（描边色着墨）；选中 =
        // 主色圆角底 + 主色底上的勾（符号蒙版）。两张蒙版由 tools/genwidgetmasks.py
        // 按纯几何超采样生成，圆边与勾的斜边都有过渡色；密度 2/3 取同一套几何放大后
        // 再超采样的档（边长 48 / 72；仍是一条 FillMask——命令数不随密度涨）。disabled
        // 档底/环/勾换禁用弱化灰（theme 单源）。
        Props::Check(p) => {
            let disabled = pressed.is_disabled(slot);
            if p.checked {
                let base = if disabled { tokens.bg_disabled } else { tokens.w.accent };
                let mark = if disabled { tokens.fg_disabled } else { tokens.w.on_accent };
                fill_rounded_a(
                    enc,
                    b.x,
                    b.y,
                    b.w,
                    b.h,
                    surface_radius(rest, CHECK_RADIUS, (b.w.min(b.h).max(0) as u32) / 2),
                    base,
                    rep,
                );
                widget_mask(enc, &CHECK_MARK_TIERS, b.x, b.y, mark, rep, d);
            } else {
                let ring = if disabled { tokens.fg_disabled } else { tokens.w.outline };
                widget_mask(enc, &CHECK_RING_TIERS, b.x, b.y, ring, rep, d);
            }
        }
        // Radio（内在恒 24×24×密度）：环是圆环的符号蒙版（描边色着墨，选中换主色）；
        // 选中态内圆是解析抗锯齿的圆（随节点界）。蒙版由 tools/genwidgetmasks.py 生成。
        // disabled 档环/内圆换禁用弱化灰。
        Props::Radio(p) => {
            let disabled = pressed.is_disabled(slot);
            let rc = if disabled {
                tokens.fg_disabled
            } else if p.selected {
                tokens.w.accent
            } else {
                tokens.w.outline
            };
            let ring_d = b.w.min(b.h);
            let ox = b.x + (b.w - ring_d) / 2;
            let oy = b.y + (b.h - ring_d) / 2;
            widget_mask(enc, &RADIO_RING_TIERS, ox, oy, rc, rep, d);
            if p.selected {
                let ic = if disabled { tokens.fg_disabled } else { tokens.w.accent };
                let inner_d = ring_d / 2;
                let ix = b.x + (b.w - inner_d) / 2;
                let iy = b.y + (b.h - inner_d) / 2;
                fill_rounded_a(enc, ix, iy, inner_d, inner_d, (inner_d.max(0) as u32) / 2, ic, rep);
            }
        }
        // Step：三段 = 底 + 两道分隔线 + 三组字形（左 '-'、中值（十
        // 进制 u32）、右 '+'——标签字号档随密度，区带内双轴居中）。
        Props::Step(p) => {
            fill(enc, b.x, b.y, b.w, b.h, tokens.w.track_dim, rep);
            let z = px(STEP_ZONE_W, di).min(b.w / 2).max(0);
            let div = px(STEP_DIV_W, di);
            fill(enc, b.x + z - div, b.y, div, b.h, tokens.w.outline, rep);
            fill(enc, b.x + b.w - z, b.y, div, b.h, tokens.w.outline, rep);
            emit_widget_text(b"-", b.x, z, b.y, b.h, tokens.w.on_surface, rest, enc, rep);
            let mut buf = [0u8; 10];
            let n = fmt_u32(p.value, &mut buf);
            emit_widget_text(&buf[..n], b.x + z, b.w - 2 * z, b.y, b.h, tokens.w.on_surface, rest, enc, rep);
            emit_widget_text(b"+", b.x + b.w - z, z, b.y, b.h, tokens.w.on_surface, rest, enc, rep);
        }
        // Seg：等分底 + active 段 tokens.w.accent 高亮 + 段间分隔线（active 后
        // 发——高亮段两界分隔线恒可见）。波 2 移植件 XA：disabled 档
        // active 段换禁用底灰（ tokens.w.track_dim 底上 washed 观感）。
        Props::Seg(p) => {
            fill(enc, b.x, b.y, b.w, b.h, tokens.w.track_dim, rep);
            // Defense in depth: props_valid/desc already bound the count; clamp
            // again so a stray value can never turn one frame into a billion-fill loop.
            let cnt = p.segment_count.clamp(1, crate::desc::SEGMENT_COUNT_MAX) as i64;
            let sw = b.w as i64 / cnt;
            if sw > 0 {
                // 末段宽吃整数余数（b.w − sw×(cnt−1)）——整除时与 sw 同
                // 值零漂移；非整除时末段补齐右缘（原先恒 sw 会在末段
                // 右留 1..cnt−1 px 缺口）。
                let act = p.active.min(p.segment_count) as i64;
                let aw = if act == cnt - 1 {
                    b.w as i64 - sw * (cnt - 1)
                } else {
                    sw
                };
                let ax = b.x as i64 + sw * act;
                let active_c = if pressed.is_disabled(slot) {
                    tokens.bg_disabled
                } else {
                    tokens.w.accent
                };
                fill(
                    enc,
                    i64_to_i32_sat(ax),
                    b.y,
                    i64_to_i32_sat(aw),
                    b.h,
                    active_c,
                    rep,
                );
                let div = px(SEG_DIV_W, di);
                let mut i = 1i64;
                while i < cnt {
                    let sx = b.x as i64 + sw * i;
                    fill(
                        enc,
                        i64_to_i32_sat(sx - div as i64 / 2),
                        b.y,
                        div,
                        b.h,
                        tokens.w.outline,
                        rep,
                    );
                    i += 1;
                }
            }
        }
        // Divider：单 fill_rect 带 inset（thickness 已入节点高——final_
        // size 臂；宽随父）。inset 和 > 宽 = 零面积空绘（fill 卫跳过）。
        Props::Divider(p) => {
            let is = crate::damage::u32_to_i32_sat(p.inset_start);
            let ie = crate::damage::u32_to_i32_sat(p.inset_end);
            let x = b.x.saturating_add(is);
            let w = b.w.saturating_sub(is).saturating_sub(ie);
            fill(enc, x, b.y, w, b.h, tokens.divider, rep);
        }
        // 波2 批 A（Tabs/Sbar/Badge）：Tabs = 页签条底 + active 段指示
        // 条 + 段间分隔线（视觉 = 自身条区，内容区子各自发射）；Sbar =
        // 细轨 + thumb 区间（permille 两端）；Badge = 红底数字胶囊（≤99
        // 直显两位档，>99 显 99+）或纯圆点（show_dot）。
        Props::Tabs(p) => {
            fill(enc, b.x, b.y, b.w, b.h, tokens.w.tabs_bg, rep);
            // 段宽 = w/tab_count（下取整）；active 段底缘指示条。末段宽
            // 吃整数余数（Seg 同式——b.w − seg_w×(n−1)，整除零漂移、非
            // 整除补齐右缘）。
            let n_tabs = p.tab_count.clamp(1, crate::desc::TAB_COUNT_MAX) as i64;
            let seg_w = b.w as i64 / n_tabs;
            let act = p.active.min(p.tab_count.saturating_sub(1)) as i64;
            let ind_w = if act == n_tabs - 1 {
                b.w as i64 - seg_w * (n_tabs - 1)
            } else {
                seg_w
            };
            let ax = b.x as i64 + seg_w * act;
            let ind = px(TABS_INDICATOR_H, di);
            let div = px(SEG_DIV_W, di);
            fill(
                enc,
                i64_to_i32_sat(ax),
                b.y + b.h - ind,
                i64_to_i32_sat(ind_w),
                ind,
                tokens.w.tabs_indicator,
                rep,
            );
            // 段间分隔线（tab_count−1 条竖线，tokens.w.outline）。
            for k in 1..n_tabs {
                let dx = b.x as i64 + seg_w * k;
                fill(
                    enc,
                    i64_to_i32_sat(dx),
                    b.y,
                    div,
                    b.h,
                    tokens.w.outline,
                    rep,
                );
            }
        }
        Props::Sbar(p) => {
            // 细轨全长 + thumb 区间（permille 两端）：Vertical → 竖轨
            //（thumb 纵向区间）；Horizontal → 横轨（镜像）。
            let st = p.thumb_start.min(crate::PERMILLE_MAX) as i64;
            let en = p.thumb_end.min(crate::PERMILLE_MAX) as i64;
            let span = en.saturating_sub(st);
            let min_thick = px(SBAR_MIN_THICK, di);
            match p.orientation {
                Orientation::Vertical => {
                    fill(enc, b.x, b.y, b.w, b.h, tokens.w.sbar_track, rep);
                    let ty = b.y as i64 + b.h as i64 * st / crate::PERMILLE_MAX as i64;
                    let th = b.h as i64 * span / crate::PERMILLE_MAX as i64;
                    fill(
                        enc,
                        b.x,
                        i64_to_i32_sat(ty),
                        b.w.max(min_thick),
                        i64_to_i32_sat(th),
                        tokens.w.sbar_thumb,
                        rep,
                    );
                }
                Orientation::Horizontal => {
                    fill(enc, b.x, b.y, b.w, b.h, tokens.w.sbar_track, rep);
                    let tx = b.x as i64 + b.w as i64 * st / crate::PERMILLE_MAX as i64;
                    let tw = b.w as i64 * span / crate::PERMILLE_MAX as i64;
                    fill(
                        enc,
                        i64_to_i32_sat(tx),
                        b.y,
                        i64_to_i32_sat(tw),
                        b.h.max(min_thick),
                        tokens.w.sbar_thumb,
                        rep,
                    );
                }
            }
        }
        Props::Badge(p) => {
            // 圆点模式：圆（解析抗锯齿，红）；count=0 隐藏（内在 0×0 → b
            // 空绘自然短路）。
            if p.show_dot {
                fill_rounded_a(enc, b.x, b.y, b.w, b.h, (b.w.min(b.h).max(0) as u32) / 2, tokens.w.badge_bg, rep);
            } else if p.count > 0 {
                // 数字角标：红底 + 白字（>99 显 99+ 三字节封顶档；≤99
                // 走 fmt_u32 十进制——Step 值字形同核）。
                fill(enc, b.x, b.y, b.w, b.h, tokens.w.badge_bg, rep);
                let mut buf = [0u8; 10];
                let n = if p.count > 99 {
                    buf[..3].copy_from_slice(b"99+");
                    3
                } else {
                    fmt_u32(p.count, &mut buf)
                };
                emit_widget_text(&buf[..n], b.x, b.w, b.y, b.h, tokens.w.on_badge, rest, enc, rep);
            }
        }
        // 组件第三批五件：Tip = 实色衬底（v1 无 alpha 的半透明近似）+
        // 文本；Collapse = header 带 + 箭头指示（展开朝下 / 收起朝右
        //——三带三角形逼近；子先画盖其上，收起态子被走查守卫跳过）；
        // Chip = 胶囊底 + 居中标签 + 选中态色变——波 2 移植件 XA：真
        // 圆角档底走 FillRectRounded(r=OH_RADIUS_PX 8vp @3x；raster 侧
        // 钳 min(w,h)/2，32 高自然折胶囊)，v1 直角 fill 为默认档（既有
        // golden 钉板零漂移）；Fab = 八角圆形 tokens.w.accent 底 + 图标位
        //（v1 文本 '+' 占位——icon 资源面挂 D28 接线刀）+ 扩展标签带；
        // Card = 双 fill_rect 阴影（整界阴影色 + 面底右下内缩 off =
        // elevation×2px——视觉足迹恒在界内，damage 正确性优先）——
        // 波 2 移植件 XA：真圆角档消费 p.corner_radius（TLV 数据已在
        // 流里跑）——阴影条与卡面同半径圆角（角区阴影随面收口，足迹
        // 仍在界内），v1 直角为默认档。
        Props::Tip(p) => {
            fill(enc, b.x, b.y, b.w, b.h, tokens.w.tip_bg, rep);
            emit_widget_text(p.text.as_bytes(), b.x, b.w, b.y, b.h, tokens.w.on_accent, rest, enc, rep);
        }
        Props::Collapse(p) => {
            let hh = crate::damage::u32_to_i32_sat(crate::vp(crate::COLLAPSE_HEADER_H, d))
                .min(b.h)
                .max(0);
            fill(enc, b.x, b.y, b.w, hh, tokens.w.track_dim, rep);
            let a = px(COLLAPSE_ARROW, di).min(hh); // 极矮界防御：箭头随 header 高收缩
            if a > 0 {
                let t = a / COLLAPSE_ARROW_BANDS; // 带厚（12 → 4；随密度同倍）
                let s = a / (2 * COLLAPSE_ARROW_BANDS); // 每带内缩步（12 → 2；随密度同倍）
                let ax = b.x + px(COLLAPSE_ARROW_X, di);
                let ay = b.y + (hh - a) / 2;
                let mut i = 0;
                while i < COLLAPSE_ARROW_BANDS {
                    if p.expanded {
                        // 朝下：三横带顶宽底窄
                        fill(enc, ax + s * i, ay + t * i, a - 2 * s * i, t, tokens.w.on_surface, rep);
                    } else {
                        // 朝右：三竖带左高右矮
                        fill(enc, ax + t * i, ay + s * i, t, a - 2 * s * i, tokens.w.on_surface, rep);
                    }
                    i += 1;
                }
            }
        }
        Props::Chip(p) => {
            let (bgc, fg) = if p.selected {
                (tokens.w.accent, tokens.w.on_accent)
            } else {
                (tokens.w.track_dim, tokens.w.on_surface)
            };
            // 标签片的设计圆角由形状令牌 `shape::CHIP` 定（现役 full 即胶囊），经 `surface_radius` 乘主题
            // 圆角系数：默认即胶囊，调小成普通圆角、调到 0 成直角，调大由 raster 钳回胶囊。
            let chip_r = surface_radius(rest, crate::tokens::shape::CHIP, (b.h.max(0) as u32) / 2);
            fill_rounded(enc, b.x, b.y, b.w, b.h, chip_r, bgc, rep);
            emit_widget_text(p.label.as_bytes(), b.x, b.w, b.y, b.h, fg, rest, enc, rep);
        }
        Props::Fab(p) => {
            let dd = crate::damage::u32_to_i32_sat(crate::vp(crate::FAB_D, d))
                .min(b.w)
                .min(b.h)
                .max(0);
            fill_rounded_a(enc, b.x, b.y, dd, dd, (dd as u32) / 2, tokens.w.accent, rep);
            if dd > 0 {
                // 图标恒 24×密度 像素（符号包的 24/48/72 三档）、在圆心居中。先取系统符号包里这个
                // 图标号的蒙版；包不在位或没有这个号，退到包里的加号（悬浮按钮的缺省形）；包里
                // 连加号都没有，照旧拿文字的加号画（文字随密度）。
                let icon = crate::vp(crate::FAB_ICON_PX, d).min(dd as u32);
                let off = ((dd as u32 - icon) / 2) as i32;
                let mut drawn = false;
                for id in [u16::try_from(p.icon).unwrap_or(0), crate::pattern::icons::ADD] {
                    if !drawn
                        && emit_coverage_nearest(
                            symbols.and_then(|s| s.coverage_nearest(id, icon, icon)),
                            icon,
                            icon,
                            b.x + off,
                            b.y + off,
                            tokens.w.on_accent,
                            enc,
                            rep,
                            id,
                            false,
                        )
                    {
                        drawn = true;
                    }
                }
                if !drawn {
                    emit_widget_text(b"+", b.x, dd, b.y, b.h, tokens.w.on_accent, rest, enc, rep);
                }
            }
            if !p.extended_label.is_empty() {
                let gap = crate::damage::u32_to_i32_sat(crate::vp(crate::FAB_LABEL_GAP, d));
                let zx = b.x.saturating_add(dd).saturating_add(gap);
                let zw = b.w.saturating_sub(dd).saturating_sub(gap);
                emit_widget_text(
                    p.extended_label.as_bytes(),
                    zx,
                    zw,
                    b.y,
                    b.h,
                    tokens.w.on_accent,
                    rest,
                    enc,
                    rep,
                );
            }
        }
        Props::Card(p) => {
            // 阴影步长随密度；`corner_radius` 是调用方给的像素，不随密度，但乘全局主题圆角系数。
            let off = crate::damage::u32_to_i32_sat(p.elevation.saturating_mul(px(CARD_SHADOW_STEP, di) as u32));
            let cr = scaled_r(rest, p.corner_radius);
            if off > 0 {
                fill_rounded(enc, b.x, b.y, b.w, b.h, cr, tokens.w.card_shadow, rep);
                fill_rounded(enc, b.x, b.y, b.w - off, b.h - off, cr, tokens.w.card_bg, rep);
            } else {
                fill_rounded(enc, b.x, b.y, b.w, b.h, cr, tokens.w.card_bg, rep);
            }
        }
        // 波2 批 C（Select）：下拉选择器 = 圆角框（[`fill_ring`]——输入面族
        // 同形）+ 右侧下拉箭头 v 形 + 选中索引十进制数字
        //（选项文本不进数据层——Seg 同律计数面；数字为索引值级可对拍）。
        Props::Select(p) => {
            let t = px(BUTTON_BORDER, di).min(b.w / 2).min(b.h / 2).max(1);
            fill_ring(enc, b, t, scaled_ri(rest, px(FIELD_RADIUS, di)), tokens.w.select_border, tokens.w.select_bg, rep);
            // 箭头 v：右端 16×密度 区带内三行递缩（fill 组合近似；每行 2 厚随密度）。
            let ax = b.x + b.w - px(16, di);
            let cy = b.y + b.h / 2;
            fill(enc, ax, cy - px(4, di), px(8, di), px(2, di), tokens.w.select_fg, rep);
            fill(enc, ax + px(2, di), cy - px(2, di), px(4, di), px(2, di), tokens.w.select_fg, rep);
            fill(enc, ax + px(3, di), cy, px(2, di), px(2, di), tokens.w.select_fg, rep);
            // 选中索引数字（1 起——人类序；0 = 空选择器/未选）。区带 =
            // 左端 12×密度 数字带：emit_widget_text 在区带内水平居中，1 位
            // 数字（密度 1）4+(12-8)/2=6 恰落 widgets4 钉板 x=6（出生版 b9788e248
            // 误传整框区带 b.w-20，数字悬于框心 90——生而红，波3a 验收
            // 修复对齐钉板）。
            if p.selected > 0 || p.option_count > 0 {
                let idx1 = p.selected.saturating_add(1); // 1 起显示
                let mut buf = [b'0'; 3];
                let n = if idx1 > 99 {
                    buf.copy_from_slice(b"99+");
                    3
                } else if idx1 >= 10 {
                    buf[0] = b'0' + (idx1 / 10) as u8;
                    buf[1] = b'0' + (idx1 % 10) as u8;
                    2
                } else {
                    buf[0] = b'0' + idx1 as u8;
                    1
                };
                emit_widget_text(&buf[..n], b.x + px(4, di), px(12, di), b.y, b.h, tokens.w.select_fg, rest, enc, rep);
            }
        }
        // 波2 批 D（Input/Edit/Canvas）：Input = 白底框（焦点 = 焦环）/占位字或
        // 内容/caret——占位字从文字起排的位置靠左（置焦时让在光标后面），内容从
        // 区带左沿起排、光标紧跟其后（`text_line`），字不出框；Edit = 多行版，按区带宽换行（`plan_lines`），
        // 光标在末行文字的右沿；Canvas = 浅底占位面（自绘协议挂后续刀——
        // paint_ops 计数面）。
        Props::Input(p) => {
            let ring = if focus_slot == slot { tokens.w.input_focus_ring } else { tokens.w.input_border };
            let t = px(BUTTON_BORDER, di).min(b.w / 2).min(b.h / 2).max(1);
            fill_ring(enc, b, t, scaled_ri(rest, px(FIELD_RADIUS, di)), ring, tokens.w.input_bg, rep);
            let focused = focus_slot == slot;
            let text: &[u8] = texts.text_of(slot);
            // 密码框显示的是星号：一个码点一枚，光标跟着星号走。
            let mask = [b'*'; crate::TEXT_INLINE];
            let caret_b = texts.caret_of(slot).min(text.len());
            let (shown, shown_caret): (&[u8], usize) = if p.input_kind == crate::desc::InputKind::Password {
                (&mask[..codepoint_count(text).min(mask.len())], codepoint_count(&text[..caret_b]))
            } else {
                (text, caret_b)
            };
            if text.is_empty() {
                if !p.placeholder.is_empty() {
                    emit_input_placeholder(
                        p.placeholder.as_bytes(),
                        placeholder_x(b.x, focused, di),
                        b.x, b.y, b.h, b.w, tokens.w.input_placeholder, rest, enc, rep,
                    );
                }
            } else {
                emit_input_line(rest, shown, shown_caret, b.x, b.y, b.w, b.h, tokens.w.select_fg, enc, rep);
            }
            if focused {
                // 光标：内容为空时在区带左沿；有内容时紧跟在光标之前那段文字的右沿
                // （与落笔同一次量宽）。行框在框里竖直居中：48 高即上沿之下 16（随密度）。
                let cell_h = line_box_h(rest, label_size(rest).0);
                let cx = text_line(rest, shown, shown_caret, b.x, b.w).caret_x;
                let cy = b.y + (b.h - cell_h).max(0) / 2;
                fill(enc, cx, cy, px(INPUT_CARET_W, di), cell_h, tokens.w.input_focus_ring, rep);
            }
        }
        Props::Edit(p) => {
            let ring = if focus_slot == slot { tokens.w.input_focus_ring } else { tokens.w.input_border };
            let t = px(BUTTON_BORDER, di).min(b.w / 2).min(b.h / 2).max(1);
            fill_ring(enc, b, t, scaled_ri(rest, px(FIELD_RADIUS, di)), ring, tokens.w.input_bg, rep);
            let focused = focus_slot == slot;
            let etext = texts.text_of(slot);
            let caret_b = texts.caret_of(slot).min(etext.len());
            let (edit_font, _) = label_size(rest);
            let cell_h = line_box_h(rest, edit_font);
            let caret_w = px(INPUT_CARET_W, di);
            if etext.is_empty() {
                if !p.placeholder.is_empty() {
                    // 占位字在首行的行带里（带高 40 → 行框上沿在框上沿之下 12；随密度）。
                    emit_input_placeholder(
                        p.placeholder.as_bytes(),
                        placeholder_x(b.x, focused, di),
                        b.x, b.y, px(40, di), b.w, tokens.w.input_placeholder, rest, enc, rep,
                    );
                }
                if focused {
                    fill(enc, text_zone(b.x, b.w, di).0, b.y + px(EDIT_ROW0, di), caret_w, cell_h, tokens.w.input_focus_ring, rep);
                }
            } else {
                // 按区带宽换行；行数比一屏多时向上卷，光标那一行留在框里。
                let plan = plan_lines(rest, etext, b.w);
                let caret_row = caret_row_of(&plan, etext, caret_b);
                let rows_fit = edit_rows_fit(b.h, rest, edit_font);
                let scroll = caret_row.saturating_sub(rows_fit - 1);
                let step = edit_step_px(rest, edit_font);
                let mut caret_x = text_zone(b.x, b.w, di).0;
                for row in scroll..plan.rows().min(scroll.saturating_add(rows_fit)) {
                    let (s, e) = plan.line(row);
                    let y = b.y + px(EDIT_ROW0, di) + (row - scroll) as i32 * step;
                    // 光标所在的行按光标落位；别的行露出尾段。
                    let at = if row == caret_row { caret_b.saturating_sub(s) } else { e - s };
                    let line = emit_input_line(rest, &etext[s..e], at, b.x, y, b.w, cell_h, tokens.w.select_fg, enc, rep);
                    if row == caret_row {
                        caret_x = line.caret_x;
                    }
                }
                // 命中几何：可视行的 y 区间 + 字节范围 + 文本区 x/w。行模型依赖引擎测量，
                // 输入侧只能消费这里记录的结果（此前 Release 只传 x，点第二行选中首行 0）。
                {
                    use crate::text_edit::{EditGeo, EditGeoRow, EDIT_GEO_ROWS};
                    let mut rows = [EditGeoRow { y0: 0, y1: 0, start: 0, end: 0 }; EDIT_GEO_ROWS];
                    let mut rows_n = 0u8;
                    for row in scroll..plan.rows().min(scroll.saturating_add(rows_fit)) {
                        if rows_n as usize >= EDIT_GEO_ROWS {
                            break;
                        }
                        let (s, e) = plan.line(row);
                        let y = b.y + px(EDIT_ROW0, di) + (row - scroll) as i32 * step;
                        rows[rows_n as usize] = EditGeoRow { y0: y, y1: y.saturating_add(step), start: s as u16, end: e as u16 };
                        rows_n += 1;
                    }
                    let (zone_x, zone_w) = text_zone(b.x, b.w, di);
                    let id = crate::pack_id(slot as usize, n.gen);
                    let geo = EditGeo { node: id, zone_x, zone_w, rows, rows_n };
                    let pos = rest.edit_geo.iter().position(|g| g.is_some_and(|g| g.node == id)).unwrap_or_else(|| {
                        let p = rest.edit_geo_next;
                        rest.edit_geo_next = (p + 1) % crate::text_edit::EDIT_GEO_SLOTS;
                        p
                    });
                    rest.edit_geo[pos] = Some(geo);
                }
                if focused {
                    let cy = b.y + px(EDIT_ROW0, di) + (caret_row - scroll) as i32 * step;
                    fill(enc, caret_x, cy, caret_w, cell_h, tokens.w.input_focus_ring, rep);
                }
            }
        }
        Props::Canvas(_) => {
            fill(enc, b.x, b.y, b.w, b.h, tokens.w.canvas_bg, rep);
        }
        // 波2 批 E（Refresh/SwipeItem/DatePick/TimePick）：Refresh = 包裹
        // 容器 + 顶缘拉动指示条（offset permille → 帽 32px 高比例；子仍
        // 各自发射）；SwipeItem = 行项 + 两端动作缘带（reveal permille →
        // 24px 帽宽比例）；DatePick/TimePick = 白底框 + 数字显示（YYYY-
        // MM-DD / HH:MM——ASCII；滚轮交互挂波3/波4 消费面）。
        Props::Refresh(p) => {
            // 指示条帽高 32（密度 1 像素，随密度）。
            let h = (b.h.min(px(32, di)) as i64 * p.offset.min(crate::PERMILLE_MAX) as i64
                / crate::PERMILLE_MAX as i64) as i32;
            if h > 0 {
                fill(enc, b.x, b.y, b.w, h, tokens.w.refresh_bar, rep);
            }
        }
        Props::SwipeItem(p) => {
            // 动作缘带帽宽 96（密度 1 像素，随密度）。
            let cap = b.w.min(px(96, di));
            let ws = (cap as i64 * p.reveal_start.min(crate::PERMILLE_MAX) as i64
                / crate::PERMILLE_MAX as i64) as i32;
            let we = (cap as i64 * p.reveal_end.min(crate::PERMILLE_MAX) as i64
                / crate::PERMILLE_MAX as i64) as i32;
            if ws > 0 {
                fill(enc, b.x, b.y, ws, b.h, tokens.w.swipe_action_bg, rep);
            }
            if we > 0 {
                fill(enc, b.x + b.w - we, b.y, we, b.h, tokens.w.swipe_action_bg, rep);
            }
        }
        Props::DatePick(p) => {
            let t = px(BUTTON_BORDER, di).max(1);
            fill_ring(enc, b, t, scaled_ri(rest, px(FIELD_RADIUS, di)), tokens.w.pick_border, tokens.w.pick_bg, rep);
            // YYYY-MM-DD 十字节定长（u32 四位，超 9999 夹到 9999 防 u8 溢出与非数字乱码 + 月日两位零垫）。
            let mut buf = [b'-'; 10];
            let y = p.year.min(9999);
            buf[0] = b'0' + (y / 1000) as u8;
            buf[1] = b'0' + (y / 100 % 10) as u8;
            buf[2] = b'0' + (y / 10 % 10) as u8;
            buf[3] = b'0' + (y % 10) as u8;
            buf[5] = b'0' + (p.month / 10) as u8;
            buf[6] = b'0' + (p.month % 10) as u8;
            buf[8] = b'0' + (p.day / 10) as u8;
            buf[9] = b'0' + (p.day % 10) as u8;
            emit_widget_text(&buf, b.x, b.w, b.y, b.h, tokens.w.select_fg, rest, enc, rep);
        }
        Props::TimePick(p) => {
            let t = px(BUTTON_BORDER, di).max(1);
            fill_ring(enc, b, t, scaled_ri(rest, px(FIELD_RADIUS, di)), tokens.w.pick_border, tokens.w.pick_bg, rep);
            // HH:MM 五字节（24 小时制原值；12 折算消费面）。
            let mut buf = [b':'; 5];
            buf[0] = b'0' + (p.hour / 10) as u8;
            buf[1] = b'0' + (p.hour % 10) as u8;
            buf[3] = b'0' + (p.minute / 10) as u8;
            buf[4] = b'0' + (p.minute % 10) as u8;
            emit_widget_text(&buf, b.x, b.w, b.y, b.h, tokens.w.select_fg, rest, enc, rep);
        }
        // 批 F（末刀三件）：
        // - Gauge = v1 简化粗水平条（原设计环形仪表 ring8 底环 + 部分
        //   弧——弧原语 v1 缺席，与 Progress 同律统一条形；style Ring/
        //   Bar/Arc 数据携载、v1 同渲染）：上带 tokens.w.track_off 底轨 + tokens.w.accent
        //   填充（×value/1000），下带值文本（permille 折百分整数 + '%'
        //   ——免 FP；750‰ → "75%"）。
        // - Qr = v1 视觉占位：三角落定位方块（TL/TR/BL 各 7×7 模块的
        //   方框套方框——外环暗/中环亮/3×3 暗心）+ 数据区确定性伪随机
        //   图案（module_count 作种子整数散列——同帧同图可对拍；真 QR
        //   编码挂后续刀）。全底亮色 1 fill + 暗模块逐格 4×4 fill；大
        //   版本 cmds 满帽（MAX_CMDS=256）停录不炸——文档化降级。
        // - DragReorder = 三条水平短杠（≡ 手柄）：三 fill_rect（12×2
        //   短杠、杠厚即间距——24×36 定格内 y+13/17/21）。
        Props::Gauge(p) => {
            let bar_h = px(GAUGE_BAR_H, di).min(b.h / 2).max(0); // 极矮界防御：条带不过半高（64 高 → 16；随密度）
            if bar_h > 0 {
                let ty = b.y + (b.h / 2 - bar_h) / 2; // 上带内居中（64 高 → y+8）
                fill(enc, b.x, ty, b.w, bar_h, tokens.w.track_off, rep);
                let fw = p.value.min(crate::PERMILLE_MAX) as i64 * b.w as i64
                    / crate::PERMILLE_MAX as i64;
                fill(enc, b.x, ty, i64_to_i32_sat(fw), bar_h, tokens.w.accent, rep);
            }
            // 值文本：下带（节点下半区）双轴居中——value/10 折百分。
            let mut buf = [0u8; 10];
            let n = fmt_u32(p.value.min(crate::PERMILLE_MAX) / 10, &mut buf);
            buf[n] = b'%';
            emit_widget_text(
                &buf[..n + 1],
                b.x,
                b.w,
                b.y + b.h / 2,
                b.h - b.h / 2,
                tokens.w.on_surface,
                rest,
                enc,
                rep,
            );
        }
        Props::Qr(p) => {
            let light = crate::unpack_color(p.light_color);
            let dark = crate::unpack_color(p.dark_color);
            fill(enc, b.x, b.y, b.w, b.h, light, rep);
            let px_m = crate::damage::u32_to_i32_sat(crate::vp(crate::QR_MODULE_PX, d)).max(1); // 每模块像素随密度（21 模块 @3 → 252）
            let m = b.w.min(b.h) / px_m; // 节点界折模块数（内在型叶恒 = module_count）
            let mut r = 0i32;
            while r < m {
                let mut c = 0i32;
                while c < m {
                    if qr_module_dark(m, r, c) {
                        fill(enc, b.x + c * px_m, b.y + r * px_m, px_m, px_m, dark, rep);
                    }
                    c += 1;
                }
                r += 1;
            }
        }
        Props::DragReorder(_) => {
            let bw = px(DRAG_BAR_W, di).min(b.w).max(0);
            // 杠厚即间隙：3 杠 + 2 隙 = 5×bh 不越界（36 高 → bh=2、y+13 起；随密度）。
            let bh = px(DRAG_BAR_H, di).min(b.h / 5).max(0);
            if bw > 0 && bh > 0 {
                let x = b.x + (b.w - bw) / 2;
                let y0 = b.y + (b.h - 5 * bh) / 2;
                let mut i = 0;
                while i < 3 {
                    fill(enc, x, y0 + 2 * bh * i, bw, bh, tokens.w.on_surface, rep);
                    i += 1;
                }
            }
        }
        // Root/Col/Row/Pad/Grid + 余容器：无视觉内容（子树各自发射）
        _ => {}
    }
    rep.drawn_px = rep.drawn_px.saturating_add(b.intersect(vp_rect).area());
}

// ---------- 组件件发射共核（原语组合小工具） ----------

/// fill_rect 收口：零面积跳过 + cmds 计数（CmdError::Full 静默停录同
/// 既有臂——满帽不炸）。
fn fill(
    enc: &mut CommandEncoder,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    c: Color,
    rep: &mut PaintReport,
) {
    if w <= 0 || h <= 0 {
        return;
    }
    if enc.fill_rect(GfxRect::new(x, y, w, h), c).is_ok() {
        rep.cmds += 1;
    }
}

/// 圆角填充收口（波 2 移植件 XA——真圆角档消费面）：开档且 radius > 0
/// → `fill_rect_rounded`（raster 行 LUT；半径钳 min(w,h)/2 在 raster 侧
/// 单源）；否则回落 [`fill`] 同义直角（默认档零漂移）。零面积跳过 +
/// cmds 计数同律。
fn fill_rounded(
    enc: &mut CommandEncoder,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    radius_px: u32,
    c: Color,
    rep: &mut PaintReport,
) {
    if w <= 0 || h <= 0 {
        return;
    }
    let ok = if true_corners() && radius_px > 0 {
        enc.fill_rect_rounded(GfxRect::new(x, y, w, h), radius_px, c)
    } else {
        enc.fill_rect(GfxRect::new(x, y, w, h), c)
    };
    if ok.is_ok() {
        rep.cmds += 1;
    }
}

/// 八角近似圆（v1 无圆原语——「不发明新绘制指令」纪律的三 fill_rect
/// 组合：上/下条内缩 d/4 厚 d/3、中条满宽）。Toggle 滑块 / Slider 拖
/// 动圆 / Radio 选中内圆共用。
/// 圆角填充（解析抗锯齿，[`Cmd::FillRectRoundedA`]，不透明）——控件外形用：开关的
/// 轨与手柄、滑块的轨与手柄、复选框的选中底、单选钮的内圆。半径在 raster 侧钳到
/// `min(w, h) / 2`，半径取边长的一半即圆。
fn fill_rounded_a(
    enc: &mut CommandEncoder,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    radius_px: u32,
    c: Color,
    rep: &mut PaintReport,
) {
    if w <= 0 || h <= 0 {
        return;
    }
    if enc.fill_rect_rounded_a(GfxRect::new(x, y, w, h), radius_px, c, 255).is_ok() {
        rep.cmds += 1;
    }
}

/// 带环圆角框（输入面族共用）：外框 = 环色的圆角填充，内缩一枚环厚的内框 =
/// 底色的圆角填充（半径同步减环厚）。半径钳到短边的一半；内框零/负尺寸时只剩
/// 外框。`t` = 环厚（调用方已按密度放大）。
fn fill_ring(enc: &mut CommandEncoder, b: &RectI, t: i32, radius_px: i32, ring: Color, bg: Color, rep: &mut PaintReport) {
    let r = (radius_px.max(0) as u32).min((b.w.min(b.h).max(0) as u32) / 2);
    fill_rounded_a(enc, b.x, b.y, b.w, b.h, r, ring, rep);
    let (iw, ih) = (b.w - 2 * t, b.h - 2 * t);
    let ir = r.saturating_sub(t.max(0) as u32).min((iw.min(ih).max(0) as u32) / 2);
    fill_rounded_a(enc, b.x + t, b.y + t, iw, ih, ir, bg, rep);
}

// ---------- 控件符号蒙版的密度档（生成器按密度出几何） ----------

/// 控件符号蒙版的边长（密度 1）。
const MASK_PX: usize = crate::widget_masks::WIDGET_MASK_PX as usize;

/// 一张控件符号蒙版的三个密度档（1/2/3 倍边长）。高档是同一套几何放大后再超采样
/// （`tools/genwidgetmasks.py` 出表，带 `_X2` / `_X3` 后缀），过渡像素是平滑的弧。
struct MaskTiers {
    x1: &'static [u8],
    x2: &'static [u8],
    x3: &'static [u8],
}

/// 三张表各三个档（CHECK_RING/CHECK_MARK/RADIO_RING × 1/2/3）：rodata 共约 22 KB
/// （576×(1+4+9)×3）。换「运行期缩放进暂存区」要 unsafe 或 alloc，不换。
static CHECK_RING_TIERS: MaskTiers = MaskTiers {
    x1: &crate::widget_masks::CHECK_RING,
    x2: &crate::widget_masks::CHECK_RING_X2,
    x3: &crate::widget_masks::CHECK_RING_X3,
};
static CHECK_MARK_TIERS: MaskTiers = MaskTiers {
    x1: &crate::widget_masks::CHECK_MARK,
    x2: &crate::widget_masks::CHECK_MARK_X2,
    x3: &crate::widget_masks::CHECK_MARK_X3,
};
static RADIO_RING_TIERS: MaskTiers = MaskTiers {
    x1: &crate::widget_masks::RADIO_RING,
    x2: &crate::widget_masks::RADIO_RING_X2,
    x3: &crate::widget_masks::RADIO_RING_X3,
};

/// 控件符号蒙版着色（复选框的环与勾、单选钮的环——[`crate::widget_masks`]，密度 1
/// 恒 24×24；密度 `d` 取同倍边长的档，边长 24×d）：一条 `FillMask`（形状混合），
/// `c` 是主题色。命令数不随密度涨。
fn widget_mask(
    enc: &mut CommandEncoder,
    tiers: &'static MaskTiers,
    x: i32,
    y: i32,
    c: Color,
    rep: &mut PaintReport,
    d: crate::Density,
) {
    let target = d.vp(MASK_PX as u32);
    let exact = match target as usize {
        p if p == MASK_PX => Some((tiers.x1, MASK_PX as u32)),
        p if p == MASK_PX * 2 => Some((tiers.x2, (MASK_PX * 2) as u32)),
        p if p == MASK_PX * 3 => Some((tiers.x3, (MASK_PX * 3) as u32)),
        _ => None,
    };
    if let Some((rows, p)) = exact {
        if enc.fill_mask(Mask { w: p, h: p, rows }, x, y, c, MaskBlend::Shape).is_ok() {
            rep.cmds += 1;
        }
        return;
    }
    let (rows, sp) = if target < MASK_PX as u32 {
        (tiers.x1, MASK_PX as u32)
    } else if target < (MASK_PX * 2) as u32 {
        (tiers.x2, (MASK_PX * 2) as u32)
    } else {
        (tiers.x3, (MASK_PX * 3) as u32)
    };
    if enc.fill_mask_scaled(Mask { w: sp, h: sp, rows }, x, y, target, target, c, MaskBlend::Shape).is_ok() {
        rep.cmds += 1;
    }
}

/// 组件件字形发射共核（Button 标签 / Step 三段字形共用）：字号档随密度
/// （[`crate::label_font`]——密度 1 即 S8x16）+ 给定区带内水平居中、节点纵界内垂直
/// 居中；与 Text 臂同走 glyph run scratch 切分——余量不足截断尾部字形同 §7 用例义务。
/// fg 随调用方定、bg 恒透明。
/// 输入框内沿（边框里 2×密度 像素）压进裁剪栈。返有没有压进去。
fn clip_inner(enc: &mut CommandEncoder, bx: i32, by: i32, bw: i32, bh: i32, rep: &mut PaintReport, di: crate::Density) -> bool {
    let t = px(2, di);
    if bw > 2 * t && bh > 2 * t && enc.push_clip(GfxRect::new(bx + t, by + t, bw - 2 * t, bh - 2 * t)).is_ok() {
        rep.cmds += 1;
        true
    } else {
        false
    }
}

/// 输入框里的一行字按 [`text_line`] 落位，比区带宽时裁进输入框内沿。返这一行的
/// 落位（光标用）。`caret` 是光标在这段文字里的字节偏移；`by`、`bh` 是这一行所在
/// 的带：行框（随密度的标签字高，密度 1 即 16）在带里竖直居中。
#[allow(clippy::too_many_arguments)]
fn emit_input_line<'a>(
    rest: &mut Scratch<'a, '_>,
    text: &[u8],
    caret: usize,
    bx: i32,
    by: i32,
    bw: i32,
    bh: i32,
    fg: Color,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) -> TextLine {
    let line = text_line(rest, text, caret, bx, bw);
    let cell_h = line_box_h(rest, label_size(rest).0);
    let y = by.saturating_add((bh - cell_h).max(0) / 2);
    let clipped = line.over && clip_inner(enc, bx, by, bw, bh, rep, rest.density);
    // 空行不落笔：空段走引擎会记成一笔退回点阵。
    if !text.is_empty() {
        emit_text_at(rest, text, line.x, y, fg, enc, rep);
    }
    if clipped && enc.pop_clip().is_ok() {
        rep.cmds += 1;
    }
    line
}

/// 占位字离光标的空当（置焦的空框里占位字让在光标后面；不置焦时光标不画，占位字就在
/// 文字起排的位置）——密度 1 像素，随密度。
const PLACEHOLDER_CARET_GAP: i32 = 6;

/// 输入框的占位字：从文字起排的位置靠左落笔（与敲进去的内容同一起点，读起来是
/// 「这里将出现这样的字」），在 `(by, bh)` 这一带里竖直居中；右端出了框就裁进输入框
/// 内沿，露出开头。`x0` 是文字起排的横坐标。
#[allow(clippy::too_many_arguments)]
fn emit_input_placeholder<'a>(
    bytes: &[u8],
    x0: i32,
    bx: i32,
    by: i32,
    bh: i32,
    bw: i32,
    fg: Color,
    rest: &mut Scratch<'a, '_>,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) {
    let clipped = x0.saturating_add(text_width(rest, bytes)) > bx.saturating_add(bw)
        && clip_inner(enc, bx, by, bw, bh, rep, rest.density);
    let cell_h = line_box_h(rest, label_size(rest).0);
    let y = by.saturating_add((bh - cell_h).max(0) / 2);
    emit_text_at(rest, bytes, x0, y, fg, enc, rep);
    if clipped && enc.pop_clip().is_ok() {
        rep.cmds += 1;
    }
}

/// 一段文字从行框左上角 `(x, y)` 起左对齐落笔：文字引擎在位时经引擎，否则点阵
/// （逐字节按字集的推进量排）。字号档随密度（密度 1 即 S8x16）。引擎没画上退点阵。
fn emit_text_at<'a>(
    rest: &mut Scratch<'a, '_>,
    bytes: &[u8],
    x: i32,
    y: i32,
    fg: Color,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) {
    let (font, label_em) = label_size(rest);
    let scaled = label_scaled(rest);
    let em = if scaled.is_some() { 0 } else { label_em };
    if rest.engine.is_some()
        && emit_vector_text_px(rest, bytes, font, em, scaled, i64::from(x), i64::from(y), None, fg, enc, rep)
    {
        return;
    }
    let take = bytes.len().min(rest.glyphs.len());
    if take == 0 {
        return;
    }
    let Some(piece) = take_scratch(rest, take) else { return };
    let atlas = font.atlas();
    let mut cx = i64::from(x);
    for i in 0..take {
        piece[i] = GlyphPos { ch: bytes[i], x: i64_to_i32_sat(cx), y };
        cx += atlas.advance(bytes[i]) as i64;
    }
    let glyphs: &'a [GlyphPos] = piece; // 冻结为共享——run 引用钉调用方缓冲
    if enc.draw_glyph_run(GlyphRun { atlas, glyphs, fg, bg: None }).is_ok() {
        rep.cmds += 1;
    }
}

/// 控件标签宽（px）：与 [`emit_widget_text`] 同源的字体选择——矢量引擎在位走引擎测量，
/// 否则按 atlas 步进累加。
fn widget_label_w(rest: &Scratch<'_, '_>, bytes: &[u8], font: FontSize, em: u16, scaled: Option<crate::metrics::TextEm>) -> u32 {
    if let Some(engine) = rest.engine.as_deref() {
        let w = if let Some(te) = scaled {
            engine.measure_px(bytes, te.em).0
        } else if em > 0 {
            engine.measure_px(bytes, em).0
        } else {
            engine.measure(bytes, crate::desc::scale_to_u8(font)).0
        };
        return u32::try_from(w.max(0)).unwrap_or(u32::MAX);
    }
    let atlas = font.atlas();
    bytes.iter().map(|&c| atlas.advance(c) as u32).fold(0u32, u32::saturating_add)
}

/// 控件标签单行左对齐发射（尾省略的前缀/省略号用）：矢量引擎在位走引擎（不居中），
/// 否则点阵 atlas 步进。
fn emit_widget_text_line<'a>(
    rest: &mut Scratch<'a, '_>,
    bytes: &[u8],
    font: FontSize,
    em: u16,
    scaled: Option<crate::metrics::TextEm>,
    x: i32,
    y: i32,
    fg: Color,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) {
    if rest.engine.is_some()
        && emit_vector_text_px(rest, bytes, font, em, scaled, i64::from(x), i64::from(y), None, fg, enc, rep)
    {
        return;
    }
    let take = bytes.len().min(rest.glyphs.len());
    if take == 0 {
        return;
    }
    let Some(piece) = take_scratch(rest, take) else { return };
    let atlas = font.atlas();
    let mut gx = x as i64;
    for i in 0..take {
        piece[i] = GlyphPos { ch: bytes[i], x: i64_to_i32_sat(gx), y };
        gx += atlas.advance(bytes[i]) as i64;
    }
    let run = GlyphRun { atlas, glyphs: piece, fg, bg: None };
    if enc.draw_glyph_run(run).is_ok() {
        rep.cmds += 1;
    }
}

fn emit_widget_text<'a>(
    bytes: &[u8],
    x0: i32,
    zone_w: i32,
    y0: i32,
    h: i32,
    fg: Color,
    rest: &mut Scratch<'a, '_>,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) {
    // 字号档随密度（密度 1 即 S8x16——老行为）；字宽/字高取同档的 cell。
    let (font, label_em) = label_size(rest);
    let scaled = label_scaled(rest);
    let em = if scaled.is_some() { 0 } else { label_em };
    let label_h = font.cell_h() as i64;
    // 标签比区域宽（按钮被挤窄 / 格子比字窄）→ 尾省略 + 裁到区域，与 Text 节点同一纪律
    //（此前从 x0 起直接压出按钮）。预算 = 区宽 − "..." 宽；省略号放不下就只剩裁剪。
    let zone = zone_w.max(0) as u32;
    if widget_label_w(rest, bytes, font, em, scaled) > zone {
        let ell: &[u8] = b"...";
        let budget = zone.saturating_sub(widget_label_w(rest, ell, font, em, scaled));
        let (fit, fit_w) = fit_prefix_utf8(bytes, budget, |prefix| widget_label_w(rest, prefix, font, em, scaled));
        let y = i64_to_i32_sat(y0 as i64 + (h as i64 - label_h).max(0) / 2);
        let clipped = enc.push_clip(GfxRect::new(x0, y0, zone_w, h)).is_ok();
        if clipped {
            rep.cmds += 1;
        }
        if fit > 0 {
            emit_widget_text_line(rest, &bytes[..fit], font, em, scaled, x0, y, fg, enc, rep);
        }
        if fit < bytes.len() {
            emit_widget_text_line(rest, ell, font, em, scaled, x0.saturating_add(fit_w as i32), y, fg, enc, rep);
        }
        if clipped && enc.pop_clip().is_ok() {
            rep.cmds += 1;
        }
        return;
    }
    if rest.engine.is_some() {
        // 矢量字体面在位：标签宽度由引擎量，经 FillMask 落笔；没画上退回点阵。
        if emit_vector_text_px(
            rest,
            bytes,
            font,
            em,
            scaled,
            i64::from(x0),
            i64::from(y0),
            Some((i64::from(x0), i64::from(zone_w), i64::from(h))),
            fg,
            enc,
            rep,
        ) {
            return;
        }
    }
    let take = bytes.len().min(rest.glyphs.len());
    if take == 0 {
        return;
    }
    let Some(piece) = take_scratch(rest, take) else { return };
    let atlas = font.atlas();
    let text_w = bytes.len() as i64 * font.cell_w() as i64;
    let mut x = x0 as i64 + (zone_w as i64 - text_w).max(0) / 2;
    let y = i64_to_i32_sat(y0 as i64 + (h as i64 - label_h).max(0) / 2);
    for i in 0..take {
        piece[i] = GlyphPos { ch: bytes[i], x: i64_to_i32_sat(x), y };
        x += atlas.advance(bytes[i]) as i64;
    }
    let glyphs: &'a [GlyphPos] = piece;
    let run = GlyphRun { atlas, glyphs, fg, bg: None };
    if enc.draw_glyph_run(run).is_ok() {
        rep.cmds += 1;
    }
}

/// QR 定位方块域判定（v1 占位图案——TL/TR/BL 三角落各 7×7 模块）：
/// 返回 Some(方块局部坐标)（原点 = 方块左上）；None = 数据区。域面
/// 不足（m < 7）无方块——值域执法保证 m ≥ 21，此为防御面。
fn qr_finder_local(m: i32, r: i32, c: i32) -> Option<(i32, i32)> {
    const F: i32 = 7;
    if m < F {
        return None;
    }
    let off = m - F;
    if r < F && c < F {
        Some((r, c)) // TL
    } else if r < F && c >= off {
        Some((r, c - off)) // TR
    } else if r >= off && c < F {
        Some((r - off, c)) // BL
    } else {
        None
    }
}

/// QR 模块明暗裁决（v1 确定性占位——真 QR 编码接入后整体退役）：
/// 定位方块内 = 方框套方框（切比雪夫半径 3 外环暗 / 2 中环亮 / ≤1
/// 3×3 暗心）；数据区 = module_count 作种子的整数散列（wrapping 乘
/// + 位移搅打——免 FP/免分配，同模块跨帧恒等可 golden 对拍），< 40%
/// 判暗。
fn qr_module_dark(m: i32, r: i32, c: i32) -> bool {
    if let Some((lr, lc)) = qr_finder_local(m, r, c) {
        let cheb = (lr - 3).abs().max((lc - 3).abs());
        cheb == 3 || cheb <= 1
    } else {
        let mut h = (m as u32).wrapping_mul(0x9E37_79B1)
            ^ (r as u32).wrapping_mul(0x85EB_CA6B)
            ^ (c as u32).wrapping_mul(0xC2B2_AE35);
        h ^= h >> 13;
        h = h.wrapping_mul(0x27D4_EB2F);
        h ^= h >> 16;
        h % 100 < 40
    }
}

/// u32 十进制 ASCII 化（no_std 无 itoa——Step 值字形专用；返字节数
/// ≤ 10，低位在后翻转写出）。
fn fmt_u32(mut v: u32, out: &mut [u8; 10]) -> usize {
    let mut tmp = [0u8; 10];
    let mut n = 0usize;
    loop {
        tmp[n] = b'0' + (v % 10) as u8;
        n += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    for i in 0..n {
        out[i] = tmp[n - 1 - i];
    }
    n
}

/// Image/Icon 叶发射共核（§4.3）。请求方框：内在尺寸（供件登记的；图标节点没登记则取系统
/// 符号包给这个号出的最大一档）与节点自带的宽高取后者；两样都没有不画。三路依次试、画成即返：
/// - 供件的覆盖率蒙版（`coverage(id, w, h)`）：前景色 `fg` 着墨，一条 `FillMask`（形状混合）；
///   蒙版按请求的尺寸出，可以只给墨迹框（偏移随蒙版走）；
/// - 系统符号包（`builtin`，图标节点才有——图片节点的资源号不进这张表）：约定图标号在
///   这个请求尺寸下的蒙版，同样一条 `FillMask`；
/// - 供件的像素面，按供件给什么分派：预乘 ARGB（`premultiplied(id)` 真）走 `PremulArgb`
///   一族（SrcOver、带透明度的缩放滤波）；其余像素走一位透明键的 `Argb` 一族。
///
/// 真供件三样都没给 = debug_assert loud（缺注册，或符号缺这个尺寸的蒙版）。恰长
/// `px.len() == w*h` 由 submit 期硬门双保险——此处先验矛盾源即跳过。默认空供件 =
/// 静默空绘（guest 未注册不炸）。
fn emit_image<'a>(
    icons: &'a dyn IconSource,
    symbols: Option<SymbolPack<'static>>,
    builtin: bool,
    id: u16,
    fg: Color,
    dw: Option<u32>,
    dh: Option<u32>,
    x: i32,
    y: i32,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
) {
    // 内在尺寸：供件登记了的取供件的；没有则图标节点取系统符号包给这个号出的最大一档（与布局
    // `icon_dims` 同一条规则——所以节点不写宽高时，这里量出来的方框就是它排出来的那个）。
    let src_dims = icons.dims(id);
    let dims = src_dims.or_else(|| if builtin { symbols.and_then(|s| s.intrinsic(id)) } else { None });
    let Some((iw, ih)) = dims else { return };
    let (tw, th) = (dw.unwrap_or(iw), dh.unwrap_or(ih));
    if tw == 0 || th == 0 {
        return; // 零目标尺寸空绘：不进蒙版也不发零目标缩放命令（否则 Queue::submit 整帧拒收）
    }
    if src_dims.is_some()
        && emit_coverage_nearest(icons.coverage_nearest(id, tw, th), tw, th, x, y, fg, enc, rep, id, true)
    {
        return;
    }
    if builtin
        && emit_coverage_nearest(
            symbols.and_then(|s| s.coverage_nearest(id, tw, th)),
            tw,
            th,
            x,
            y,
            fg,
            enc,
            rep,
            id,
            false,
        )
    {
        return;
    }
    if src_dims.is_none() {
        return;
    }
    let px = icons.pixels(id);
    if px.is_none() && !icons.is_empty() {
        debug_assert!(false, "IconSource 真供件缺注册 id={id}（pixels 与请求尺寸的蒙版都是 None）");
    }
    if let Some(px) = px {
        match src_dims {
            // 一致源：非零源尺寸且 dims × pixels 恰长 → 按目标尺寸 (tw, th) 落笔
            // （单轴只写宽或只写高时，另一轴取源尺寸，与布局 icon_dims 及蒙版路同口径）
            Some((w, h)) if w > 0 && h > 0 && px.len() as u64 == w as u64 * h as u64 => {
                let same = tw == w && th == h;
                let smooth = icons.smooth_scale(id);
                // 预乘面（icon::decode 的出口）走预乘合成臂：不透明像素与透明键
                // 逐字节同形，带透明度的边缘按真混合落下；缩放用带透明度的滤波。
                let premul = icons.premultiplied(id);
                let src = if !same && premul {
                    ImageSrc::PremulScaledArgb { sw: w, sh: h, dw: tw, dh: th, px }
                } else if !same && smooth {
                    ImageSrc::SmoothArgb { sw: w, sh: h, dw: tw, dh: th, px }
                } else if !same {
                    ImageSrc::ScaledArgb { sw: w, sh: h, dw: tw, dh: th, px }
                } else if premul {
                    ImageSrc::PremulArgb { w, h, px }
                } else {
                    ImageSrc::Argb { w, h, px }
                };
                if enc.draw_image(src, x, y, fg, None).is_ok() {
                    rep.cmds += 1;
                }
            }
            Some((0, _)) | Some((_, 0)) => {} // 空源尺寸合法空绘，不发零源缩放命令
            _ => {
                debug_assert!(
                    false,
                    "IconSource id={id} 供件矛盾（dims 与 pixels 恰长不符）——跳过不录"
                );
            }
        }
    }
}

/// 一张蒙版按请求方框 `tw`×`th` 落笔：墨迹框必须在请求方框内、字节恰长 `w·h`；对不上返
/// `false`（`loud` 时另发 debug_assert——供件给的蒙版对不上是注册错，系统符号包经装包时
/// 校验过、不会走到这里）。命令表满而没录上也返 `false`，调用方落到下一路。
/// 可缩放蒙版落笔：`sbw == tw && sbh == th` 时直走 1:1 `FillMask`（逐字节同旧路径）；
/// 否则把源墨迹框按 `tw/sbw` 与 `th/sbh` 映射到目标框内，经 `FillMaskScaled` 抗锯齿落笔。
#[allow(clippy::too_many_arguments)]
fn emit_coverage_nearest<'a>(
    hit: Option<(Coverage<'a>, u32, u32)>,
    tw: u32,
    th: u32,
    x: i32,
    y: i32,
    fg: Color,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
    id: u16,
    loud: bool,
) -> bool {
    let Some((cov, sbw, sbh)) = hit else { return false };
    if sbw == tw && sbh == th {
        return emit_coverage(Some(cov), tw, th, x, y, fg, enc, rep, id, loud);
    }
    let fits = sbw > 0
        && sbh > 0
        && tw > 0
        && th > 0
        && cov.ox.saturating_add(cov.w) <= sbw
        && cov.oy.saturating_add(cov.h) <= sbh
        && cov.rows.len() as u64 == u64::from(cov.w) * u64::from(cov.h);
    if !fits {
        if loud {
            debug_assert!(false, "IconSource id={id} bad scaled mask geometry ({sbw}x{sbh} -> {tw}x{th})");
        }
        return false;
    }
    let ox = ((cov.ox as u64 * tw as u64 + sbw as u64 / 2) / sbw as u64) as i32;
    let oy = ((cov.oy as u64 * th as u64 + sbh as u64 / 2) / sbh as u64) as i32;
    let dw = ((cov.w as u64 * tw as u64 + sbw as u64 / 2) / sbw as u64).max(1) as u32;
    let dh = ((cov.h as u64 * th as u64 + sbh as u64 / 2) / sbh as u64).max(1) as u32;
    let ok = enc
        .fill_mask_scaled(
            Mask { w: cov.w, h: cov.h, rows: cov.rows },
            x + ox,
            y + oy,
            dw,
            dh,
            fg,
            MaskBlend::Shape,
        )
        .is_ok();
    rep.cmds += ok as usize;
    ok
}

fn emit_coverage<'a>(
    cov: Option<Coverage<'a>>,
    tw: u32,
    th: u32,
    x: i32,
    y: i32,
    fg: Color,
    enc: &mut CommandEncoder<'a>,
    rep: &mut PaintReport,
    id: u16,
    loud: bool,
) -> bool {
    let Some(cov) = cov else { return false };
    let fits = cov.ox.saturating_add(cov.w) <= tw
        && cov.oy.saturating_add(cov.h) <= th
        && cov.rows.len() as u64 == u64::from(cov.w) * u64::from(cov.h);
    if !fits {
        if loud {
            debug_assert!(false, "IconSource id={id} 蒙版几何与请求不符（{tw}×{th}）");
        }
        return false;
    }
    let ok = enc
        .fill_mask(
            Mask { w: cov.w, h: cov.h, rows: cov.rows },
            x + cov.ox as i32,
            y + cov.oy as i32,
            fg,
            MaskBlend::Shape,
        )
        .is_ok();
    rep.cmds += ok as usize;
    ok
}

// ---------- 波 2 移植件 XA 单测（文件内联——不占 tests/ 面） ----------
//
// 覆盖三面：①真圆角档 Toggle/Chip/Card 发射与像素（含默认档零漂移锚）；
//②disabled 三态查表首批五 kind（Button/Toggle/Check/Radio/Seg）；③
// Scroll/List clip 溢出裁剪（eff 窗 + 裁剪栈回放）。树走查直建 Node 面
//（pub(crate) 字段全 pub——paint 入口免经 lib.rs 门面，disabled 写侧表
// 未落地前的机制级验收）。

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desc::{
        ButtonProps, CardProps, CheckProps, ChipProps, ListProps, RadioProps, RectProps,
        ScrollProps, SegProps, TextBuf, ToggleProps,
    };
    use crate::metrics::EmptyIconSource;
    use berry_gfx::cmd::{Cmd, DisplayList};
    use berry_gfx::color::{TextureDesc, TextureFormat};
    use berry_gfx::pass::PassDescriptor;
    use berry_gfx::queue::Queue;

    /// 全局档位锁（TRUE_CORNERS 进程级开关——测线程串行化；档位还原
    /// 守卫 Drop 兜底 panic 安全）。
    static CORNER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// 档位还原守卫：构造时记住旧值，Drop 时还原（含 panic 展开路径）。
    struct CornerRestore(bool);
    impl Drop for CornerRestore {
        fn drop(&mut self) {
            set_true_corners(self.0);
        }
    }

    /// 命令摘要（生命周期解耦——`Cmd` 借用调用方 scratch，摘要有值化）。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Sum {
        Fill(i32, i32, i32, i32, u32),
        Rounded(i32, i32, i32, i32, u32, u32),
        /// 解析抗锯齿圆角填充（不透明）：x、y、w、h、半径、色。
        RoundedA(i32, i32, i32, i32, u32, u32),
        /// 符号蒙版着色：宽、高、x、y、色。
        Mask(u32, u32, i32, i32, u32),
        PushClip(i32, i32, i32, i32),
        PopClip,
        /// 整层不透明度（回放态）：有效值。
        SetAlpha(u8),
        Other,
    }

    /// Color → Rgbx u32（回放面 pack 同式——断言与像素读数同域对拍）。
    fn packed(c: Color) -> u32 {
        (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32
    }

    fn summary(dl: &DisplayList<'_>) -> Vec<Sum> {
        dl.iter()
            .map(|c| match c {
                Cmd::FillRect { rect, paint } => {
                    Sum::Fill(rect.x, rect.y, rect.w, rect.h, packed(paint.color))
                }
                Cmd::FillRectRounded { rect, radius, paint } => {
                    Sum::Rounded(rect.x, rect.y, rect.w, rect.h, *radius, packed(paint.color))
                }
                Cmd::FillRectRoundedA { rect, radius, color, alpha: 255 } => {
                    Sum::RoundedA(rect.x, rect.y, rect.w, rect.h, *radius, packed(*color))
                }
                Cmd::FillMask { mask, x, y, color, .. } => {
                    Sum::Mask(mask.w, mask.h, *x, *y, packed(*color))
                }
                Cmd::PushClip { rect } => Sum::PushClip(rect.x, rect.y, rect.w, rect.h),
                Cmd::PopClip => Sum::PopClip,
                Cmd::SetAlpha { alpha } => Sum::SetAlpha(*alpha),
                _ => Sum::Other,
            })
            .collect()
    }

    /// 最小节点（paint 走查只读几何/亲缘/props 面——其余字段缺省）。
    fn mk_node(kind: ViewKind, props: Props, x: i32, y: i32, w: i32, h: i32) -> Node {
        Node {
            gen: 0,
            alive: true,
            fill_w: false,
            kind,
            key: 0,
            props,
            parent: NONE,
            first_child: NONE,
            next_sib: NONE,
            prev_sib: NONE,
            x,
            y,
            w,
            h,
            meas_w: 0,
            meas_h: 0,
            layout_dirty: false,
            paint_dirty: false,
            ox: 0,
            oy: 0,
            shadow_blur: 0,
        }
    }

    /// root（槽 0）+ 子链（槽 1..，头兄起 next_sib 顺序——layout 产物模拟）。
    fn root_with_children(children: Vec<Node>) -> Vec<Option<Node>> {
        let mut root = mk_node(ViewKind::Root, Props::Root, 0, 0, 240, 300);
        root.first_child = if children.is_empty() { NONE } else { 1 };
        let mut nodes = vec![Some(root)];
        let n = children.len() as u32;
        for (i, mut c) in children.into_iter().enumerate() {
            let slot = 1 + i as u32;
            c.parent = 0;
            c.prev_sib = if slot == 1 { NONE } else { slot - 1 };
            c.next_sib = if slot == n { NONE } else { slot + 1 };
            nodes.push(Some(c));
        }
        nodes
    }

    /// 给 parent 挂头子（测试树单子容器——链首插入即可），返子槽。
    fn attach(nodes: &mut Vec<Option<Node>>, parent: u32, child: Node) -> u32 {
        let slot = nodes.len() as u32;
        let mut child = child;
        child.parent = parent;
        nodes[parent as usize].as_mut().unwrap().first_child = slot;
        nodes.push(Some(child));
        slot
    }

    const FB_STRIDE: usize = 240 * 4;

    /// FULL damage 走查 + soft 回放（Load 保 0x11 哨兵——未写像素可辨）。
    fn render(nodes: &[Option<Node>], pressed: &PressedVis) -> (Vec<Sum>, Vec<u8>, usize) {
        render_with(nodes, pressed, &[])
    }

    /// 同 [`render`]，带节点不透明度侧表（`(NodeId, 不透明度)`——`NodeId` 的低 16 位是槽）。
    fn render_with(nodes: &[Option<Node>], pressed: &PressedVis, opac: &[(NodeId, u8)]) -> (Vec<Sum>, Vec<u8>, usize) {
        let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
        let mut enc = CommandEncoder::new();
        let icons = EmptyIconSource;
        let rep = paint(
            nodes,
            &[],
            0,
            None,
            opac,
            (240, 300),
            &DamageSet { full: true, ..DamageSet::new() },
            Scratch::new(&mut scr, TextScratch::none(), None, 0, 0, crate::Density::ONE, crate::tokens::FONT_SCALE_DEFAULT, crate::tokens::RADIUS_SCALE_DEFAULT, [None; crate::layout::TEXT_WRAP_MAX]),
            &mut enc,
            &icons,
            None,
            pressed,
            NONE,
            &InputTexts::empty(),
            // 内联测试面恒 light 档（旧固定色板行为的值级钉板——迁移后
            // light 档同值，本面即零漂移自证）。
            &crate::theme::Tokens::pick(crate::theme::Theme::Light),
        );
        let dl = enc.finish();
        let d = TextureDesc::new(240, 300, FB_STRIDE, TextureFormat::Rgbx).unwrap();
        let mut fb = vec![0x11u8; d.need_bytes()];
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        (summary(&dl), fb, rep.0.cmds)
    }

    fn px(fb: &[u8], x: usize, y: usize) -> u32 {
        let o = y * FB_STRIDE + x * 4;
        u32::from_le_bytes(fb[o..o + 4].try_into().unwrap())
    }

    /// 三件常备树：Toggle 52×32（unchecked）/ Chip 40×32（未选）/
    /// Card 30×20（elevation 2、corner_radius 8）。
    fn corner_scene() -> Vec<Option<Node>> {
        root_with_children(vec![
            mk_node(
                ViewKind::Toggle,
                Props::Toggle(ToggleProps { checked: false, on_change: 0 }),
                0,
                0,
                52,
                32,
            ),
            mk_node(
                ViewKind::Chip,
                Props::Chip(ChipProps {
                    label: TextBuf::new(b"T").unwrap(),
                    selected: false,
                    on_tap: 0,
                }),
                60,
                0,
                40,
                32,
            ),
            mk_node(
                ViewKind::Card,
                Props::Card(CardProps { elevation: 2, corner_radius: 8 }),
                0,
                50,
                30,
                20,
            ),
        ])
    }

    // —— ① 默认档：无行 LUT 的 FillRectRounded 命令（Chip/Card 直角）；控件
    //    外形不看这个开关——Toggle 恒是胶囊（r=h/2）加圆手柄两条解析抗锯齿
    //    圆角填充，没有矩形拼片 ——

    /// 测试面 light 档 token 组（旧固定色板行为的值级钉板——迁移后
    /// light 档同值，本面即零漂移自证）。
    fn tokens() -> crate::theme::Tokens {
        crate::theme::Tokens::pick(crate::theme::Theme::Light)
    }

    #[test]
    fn xa_legacy_default_no_rounded_cmds() {
        let _lock = CORNER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _restore = CornerRestore(set_true_corners(false));
        let tokens = tokens();
        let (sum, _, _) = render(&corner_scene(), &PressedVis::empty());
        assert!(
            !sum.iter().any(|s| matches!(s, Sum::Rounded(..))),
            "默认档零 FillRectRounded：{sum:?}"
        );
        // Toggle：轨是胶囊（r=h/2=16）、手柄是 24×24 的圆（r=12）。
        assert!(sum.contains(&Sum::RoundedA(0, 0, 52, 32, 16, packed(tokens.w.track_off))), "{sum:?}");
        assert!(sum.contains(&Sum::RoundedA(4, 4, 24, 24, 12, packed(tokens.w.knob))), "{sum:?}");
        assert!(!sum.iter().any(|s| matches!(s, Sum::Fill(0, 8, 10, 16, _))), "胶囊的矩形拼片退场：{sum:?}");
        assert!(!sum.iter().any(|s| matches!(s, Sum::Fill(4, 12, 16, 8, _))), "八边形手柄的拼片退场：{sum:?}");
        // Chip 直角 / Card 直角双 fill（corner_radius 数据在默认档不消费）。
        assert!(sum.contains(&Sum::Fill(60, 0, 40, 32, packed(tokens.w.track_dim))), "{sum:?}");
        assert!(sum.contains(&Sum::Fill(0, 50, 30, 20, packed(tokens.w.card_shadow))), "{sum:?}");
        assert!(sum.contains(&Sum::Fill(0, 50, 26, 16, packed(tokens.w.card_bg))), "{sum:?}");
    }

    // —— ①' 真圆角档：Chip r=8vp@3x / Card 消费 corner_radius——命令面 +
    //     像素面（角区不写、中段照铺）；Toggle 与默认档同形（不随开关）——
    #[test]
    fn xa_true_corners_rounded_toggle_chip_card() {
        let _lock = CORNER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _restore = CornerRestore(set_true_corners(true));
        let tokens = tokens();
        let (sum, fb, _) = render(&corner_scene(), &PressedVis::empty());
        // 命令面：Chip 的设计圆角由形状令牌 CHIP（full 即胶囊）定，命令里记的就是短边的一半
        //（40×32 的片是 16；旧实现记 24 再由 raster 钳到 16，画出来相同）。
        assert!(
            sum.contains(&Sum::RoundedA(0, 0, 52, 32, 16, packed(tokens.w.track_off))),
            "Toggle 胶囊 r=h/2 不随开关：{sum:?}"
        );
        assert!(
            sum.contains(&Sum::Rounded(60, 0, 40, 32, 16, packed(tokens.w.track_dim))),
            "Chip r=8vp@3x：{sum:?}"
        );
        assert!(sum.contains(&Sum::Rounded(0, 50, 30, 20, 8, packed(tokens.w.card_shadow))), "{sum:?}");
        assert!(sum.contains(&Sum::Rounded(0, 50, 26, 16, 8, packed(tokens.w.card_bg))), "{sum:?}");
        assert!(!sum.iter().any(|s| matches!(s, Sum::Fill(0, 8, 10, 16, _))), "capsule_h 退场");
        // 像素面：Toggle 的弧有过渡色（角 (0,0) 的覆盖率只有三上下，与哨兵差不出
        // 一个色阶；弧上 (4,4) 是过渡色）；Chip 钳 16 同律；Card 角 sentinel、面心
        // tokens.w.card_bg、阴影下缘带（y=68 ∈ 阴影不 ∈ 面）。
        assert_ne!(px(&fb, 4, 4), 0x1111_1111, "Toggle 弧上有墨");
        assert_ne!(px(&fb, 4, 4), packed(tokens.w.track_off), "Toggle 弧上不是满墨");
        assert_eq!(px(&fb, 26, 0), packed(tokens.w.track_off), "Toggle 顶行中段照铺");
        assert_eq!(px(&fb, 60, 0), 0x1111_1111, "Chip 角区不写");
        assert_eq!(px(&fb, 80, 16), packed(tokens.w.track_dim), "Chip 中心照铺");
        assert_eq!(px(&fb, 0, 50), 0x1111_1111, "Card 角区不写");
        assert_eq!(px(&fb, 13, 58), packed(tokens.w.card_bg), "Card 面心");
        assert_eq!(px(&fb, 10, 68), packed(tokens.w.card_shadow), "Card 阴影下缘带");
    }

    /// 像素 (px, py) 被圆心 (cx, cy)、半径 r 的圆覆盖的比例（0 到 255）——64×64
    /// 超采样独立复算，给抗锯齿的过渡色当期望值。
    fn circle_cov(cx: f32, cy: f32, r: f32, px: i32, py: i32) -> u8 {
        const N: u32 = 64;
        let mut n = 0;
        for j in 0..N {
            for i in 0..N {
                let x = px as f32 + (i as f32 + 0.5) / N as f32;
                let y = py as f32 + (j as f32 + 0.5) / N as f32;
                if (x - cx) * (x - cx) + (y - cy) * (y - cy) <= r * r {
                    n += 1;
                }
            }
        }
        ((n * 255 + (N * N) / 2) / (N * N)) as u8
    }

    /// 纯色按覆盖率合到哨兵底（与 berry-gfx 的形状混合同式）。
    fn over_sentinel(src: Color, cov: u8) -> [u32; 3] {
        let out = berry_gfx::blend::solid([0x11; 3], [src.r, src.g, src.b], cov);
        out.map(u32::from)
    }

    /// 圆的像素面逐颗对拍：窗口里每颗像素的期望 = 底色 `base(x, y)` 被圆用 `over` 按
    /// 覆盖率盖住（圆外是底色、圆内是 `over`、弧上是过渡色）；窗口里至少要有八颗
    /// 过渡像素，否则这个窗口没有咬到弧。
    fn assert_circle_edge(
        fb: &[u8],
        cx: f32,
        cy: f32,
        r: f32,
        base: &dyn Fn(i32, i32) -> [u8; 3],
        over: Color,
        window: (i32, i32, i32, i32),
        what: &str,
    ) {
        let mut transitions = 0;
        for y in window.1..window.3 {
            for x in window.0..window.2 {
                let cov = circle_cov(cx, cy, r, x, y);
                transitions += usize::from(cov > 0 && cov < 255);
                let want = berry_gfx::blend::solid(base(x, y), [over.r, over.g, over.b], cov);
                assert_close(px(fb, x as usize, y as usize), want.map(u32::from), &format!("{what} 像素 ({x},{y}) 覆盖率 {cov}"));
            }
        }
        assert!(transitions >= 8, "{what}: 窗口里只有 {transitions} 颗过渡像素——抗锯齿丢了或窗口没套住弧");
    }

    fn rgb(c: Color) -> [u8; 3] {
        [c.r, c.g, c.b]
    }

    fn assert_close(got: u32, want: [u32; 3], what: &str) {
        let ch = [got >> 16 & 0xFF, got >> 8 & 0xFF, got & 0xFF];
        for k in 0..3 {
            assert!(ch[k].abs_diff(want[k]) <= 3, "{what}: 通道 {k} 得 {ch:?}，超采样复算 {want:?}");
        }
    }

    /// 控件外形的像素面：圆与弧是过渡色（与独立超采样复算相差不超过 3/255），满覆盖处
    /// 是纯色，圆外与环内是哨兵。
    #[test]
    fn control_shapes_are_antialiased() {
        let _lock = CORNER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _restore = CornerRestore(set_true_corners(false));
        let tokens = tokens();
        let nodes = root_with_children(vec![
            mk_node(ViewKind::Toggle, Props::Toggle(ToggleProps { checked: false, on_change: 0 }), 0, 0, 52, 32),
            mk_node(ViewKind::Check, Props::Check(CheckProps { checked: false, on_change: 0 }), 0, 40, 24, 24),
            mk_node(ViewKind::Check, Props::Check(CheckProps { checked: true, on_change: 0 }), 30, 40, 24, 24),
            mk_node(ViewKind::Radio, Props::Radio(RadioProps { selected: false, group: 0, on_change: 0 }), 0, 70, 24, 24),
            mk_node(ViewKind::Slider, Props::Slider(crate::desc::SliderProps { value: 500, min: 0, max: 1000, on_change: 0 }), 0, 100, 200, 44),
        ]);
        let (sum, fb, _) = render(&nodes, &PressedVis::empty());
        assert_eq!(sum.iter().filter(|s| matches!(s, Sum::Fill(..))).count(), 0, "控件外形不再有矩形拼片：{sum:?}");
        // —— Toggle：轨的左上四分之一（圆心 (16,16)、半径 16）在哨兵底上 ——
        // （两个条带窗口套住弧、避开手柄——手柄的方框从 (4,4) 起。）
        assert_circle_edge(&fb, 16.0, 16.0, 16.0, &|_, _| [0x11; 3], tokens.w.track_off, (6, 0, 16, 4), "Toggle 轨弧（顶条）");
        assert_circle_edge(&fb, 16.0, 16.0, 16.0, &|_, _| [0x11; 3], tokens.w.track_off, (0, 6, 4, 16), "Toggle 轨弧（左条）");
        assert_eq!(px(&fb, 26, 0), packed(tokens.w.track_off), "Toggle 轨顶行中段满墨");
        // —— Toggle 手柄：24×24 的圆，圆心 (16,16)、半径 12，落在轨色上 ——
        assert_eq!(px(&fb, 16, 16), packed(tokens.w.knob), "手柄圆心");
        let track = rgb(tokens.w.track_off);
        assert_circle_edge(&fb, 16.0, 16.0, 12.0, &|_, _| track, tokens.w.knob, (5, 5, 27, 27), "Toggle 手柄弧");
        // —— Check 未选：环蒙版着描边色——上沿中点满墨、弧上有过渡、环内与角外是哨兵 ——
        assert!(sum.contains(&Sum::Mask(24, 24, 0, 40, packed(tokens.w.outline))), "{sum:?}");
        assert_eq!(px(&fb, 12, 40), packed(tokens.w.outline), "Check 环上沿中点");
        assert_close(px(&fb, 2, 40), over_sentinel(tokens.w.outline, 0x51), "Check 环左上弧");
        assert_eq!(px(&fb, 6, 46), 0x1111_1111, "Check 环内是哨兵");
        assert_eq!(px(&fb, 0, 40), 0x1111_1111, "Check 角外是哨兵");
        // —— Check 选中：主色圆角底加主色底上的勾 ——
        assert!(sum.contains(&Sum::RoundedA(30, 40, 24, 24, 5, packed(tokens.w.accent))), "{sum:?}");
        assert!(sum.contains(&Sum::Mask(24, 24, 30, 40, packed(tokens.w.on_accent))), "{sum:?}");
        assert_eq!(px(&fb, 30 + 12, 40 + 6), packed(tokens.w.accent), "Check 选中底");
        assert_eq!(px(&fb, 30 + 10, 40 + 16), packed(tokens.w.on_accent), "Check 的勾");
        // —— Radio：环蒙版着描边色、芯是哨兵 ——
        assert!(sum.contains(&Sum::Mask(24, 24, 0, 70, packed(tokens.w.outline))), "{sum:?}");
        assert_eq!(px(&fb, 12, 71), packed(tokens.w.outline), "Radio 环带正上方");
        assert_eq!(px(&fb, 12, 82), 0x1111_1111, "Radio 芯");
        assert_close(px(&fb, 8, 70), over_sentinel(tokens.w.outline, 0x7A), "Radio 环外弧");
        assert_close(px(&fb, 9, 72), over_sentinel(tokens.w.outline, 0x52), "Radio 环内弧");
        // —— Slider：轨是圆头条（两端弧上有过渡）、手柄是圆（圆心 (100,122)、半径 10）——
        assert!(sum.contains(&Sum::RoundedA(0, 120, 200, 4, 2, packed(tokens.w.track_dim))), "{sum:?}");
        assert!(sum.contains(&Sum::RoundedA(0, 120, 100, 4, 2, packed(tokens.w.accent))), "{sum:?}");
        assert!(sum.contains(&Sum::RoundedA(90, 112, 20, 20, 10, packed(tokens.w.knob))), "{sum:?}");
        // 轨右端的圆头：圆心 (198,122)、半径 2，在哨兵底上（左端被已拖过的那一段
        // 盖成了主色，是两层同样的圆，不好单层对拍）。
        // 右端 = 直段（x < 198）加圆心 (198,122)、半径 2 的半圆。
        let dim = rgb(tokens.w.track_dim);
        let mut transitions = 0;
        for y in 120..124 {
            for x in 196..200 {
                let cov = if x < 198 { 255 } else { circle_cov(198.0, 122.0, 2.0, x, y) };
                transitions += usize::from(cov > 0 && cov < 255);
                let want = berry_gfx::blend::solid([0x11; 3], dim, cov);
                assert_close(px(&fb, x as usize, y as usize), want.map(u32::from), "Slider 轨右端弧");
            }
        }
        assert_eq!(transitions, 6, "右端半圆的过渡像素：上下两行的角各两颗、左右两条边的中间各一颗");
        // 手柄：圆心 (100,122)、半径 10。它压着三种底：轨以上是哨兵，轨
        // 的那四行里已拖过的一段是主色、没拖过的是轨色。
        assert_eq!(px(&fb, 100, 122), packed(tokens.w.knob), "Slider 手柄圆心");
        let (accent, dim) = (rgb(tokens.w.accent), rgb(tokens.w.track_dim));
        assert_circle_edge(
            &fb,
            100.0,
            122.0,
            10.0,
            &|x, y| if !(120..124).contains(&y) { [0x11; 3] } else if x < 100 { accent } else { dim },
            tokens.w.knob,
            (90, 112, 111, 133),
            "Slider 手柄弧",
        );
    }

    // —— ② disabled 三态首批五 kind + disabled 优先于 pressed ——
    #[test]
    fn xa_disabled_three_state_first_batch() {
        let _lock = CORNER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _restore = CornerRestore(set_true_corners(false));
        let tokens = tokens();
        let nodes = root_with_children(vec![
            // slot1：Button disabled（BG_DISABLED 底 + FG_DISABLED 标签）。
            mk_node(
                ViewKind::Button,
                Props::Button(ButtonProps {
                    label: TextBuf::new(b"OK").unwrap(),
                    style: ButtonStyle::Filled,
                    on_tap: 0,
                }),
                0,
                0,
                64,
                48,
            ),
            // slot2：Toggle unchecked disabled（轨换 BG_DISABLED）。
            mk_node(
                ViewKind::Toggle,
                Props::Toggle(ToggleProps { checked: false, on_change: 0 }),
                0,
                48,
                52,
                32,
            ),
            // slot3：Check checked disabled（框/勾 FG_DISABLED）。
            mk_node(
                ViewKind::Check,
                Props::Check(CheckProps { checked: true, on_change: 0 }),
                0,
                80,
                24,
                24,
            ),
            // slot4：Radio selected disabled（环/内圆 FG_DISABLED）。
            mk_node(
                ViewKind::Radio,
                Props::Radio(RadioProps { selected: true, group: 0, on_change: 0 }),
                40,
                80,
                24,
                24,
            ),
            // slot5：Seg active=1 disabled（active 段 BG_DISABLED）。
            mk_node(
                ViewKind::Seg,
                Props::Seg(SegProps { segment_count: 3, active: 1, on_change: 0 }),
                0,
                104,
                90,
                32,
            ),
            // slot6：Button 仅 pressed（tokens.w.accent_pressed 对照——三态完备）。
            mk_node(
                ViewKind::Button,
                Props::Button(ButtonProps {
                    label: TextBuf::new(b"Go").unwrap(),
                    style: ButtonStyle::Filled,
                    on_tap: 0,
                }),
                0,
                136,
                64,
                48,
            ),
            // slot7：Button normal（tokens.w.accent 对照）。
            mk_node(
                ViewKind::Button,
                Props::Button(ButtonProps {
                    label: TextBuf::new(b"No").unwrap(),
                    style: ButtonStyle::Filled,
                    on_tap: 0,
                }),
                0,
                184,
                64,
                48,
            ),
        ]);
        let mut pv = PressedVis::empty();
        pv.slots[0] = 6; // pressed：slot6
        pv.n = 1;
        pv.disabled = [1, 2, 3, 4, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        pv.n_disabled = 5;
        // 查表机制值级：三态分派 + disabled 优先于 pressed。
        assert_eq!(pv.state(1), NodeVisState::Disabled);
        assert_eq!(pv.state(6), NodeVisState::Pressed);
        assert_eq!(pv.state(7), NodeVisState::Normal);
        let mut both = PressedVis::empty();
        both.slots[0] = 1;
        both.n = 1;
        both.disabled[0] = 1;
        both.n_disabled = 1;
        assert_eq!(both.state(1), NodeVisState::Disabled, "禁用锁死优先于按压");
        // 像素面：五 kind 禁用观感 + 两对照。
        let (_, fb, _) = render(&nodes, &pv);
        assert_eq!(px(&fb, 32, 24), packed(tokens.bg_disabled), "Button 禁用底");
        assert_eq!(px(&fb, 1, 64), packed(tokens.bg_disabled), "Toggle 禁用轨（左帽区——避开滑块）");
        assert_eq!(px(&fb, 0, 90), packed(tokens.bg_disabled), "Check 禁用底（选中态是主色底的圆角块——禁用换灰底）");
        assert_eq!(px(&fb, 10, 96), packed(tokens.fg_disabled), "Check 禁用勾");
        assert_eq!(px(&fb, 52, 81), packed(tokens.fg_disabled), "Radio 禁用环（环带正上方那颗像素满墨）");
        assert_eq!(px(&fb, 50, 92), packed(tokens.fg_disabled), "Radio 禁用内圆");
        assert_eq!(px(&fb, 45, 120), packed(tokens.bg_disabled), "Seg 禁用 active 段");
        assert_eq!(px(&fb, 5, 120), packed(tokens.w.track_dim), "Seg 底轨不变");
        assert_eq!(px(&fb, 32, 160), packed(tokens.w.accent_pressed), "pressed 对照暗化底");
        assert_eq!(px(&fb, 32, 208), packed(tokens.w.accent), "normal 对照主色底");
    }

    // —— ③ Scroll/List clip：溢出子裁到容器界（像素级）+ PushClip/PopClip
    //    段标记 + 段外妹妹不受影响（painter 序）——
    #[test]
    fn xa_scroll_list_clip_overflow() {
        // Scroll 视口 100×100 + 溢出子（上下皆越界 300 高）+ 界下妹妹。
        let mut nodes = root_with_children(vec![
            mk_node(
                ViewKind::Scroll,
                Props::Scroll(ScrollProps { content_height: 300, offset_y: 50 }),
                0,
                0,
                100,
                100,
            ),
            mk_node(
                ViewKind::Rect,
                Props::Rect(RectProps {
                    bg: Color { r: 4, g: 5, b: 6 },
                    w: None,
                    h: None,
                    radius: 0,
                }),
                0,
                120,
                40,
                40,
            ),
        ]);
        attach(
            &mut nodes,
            1,
            mk_node(
                ViewKind::Rect,
                Props::Rect(RectProps {
                    bg: Color { r: 1, g: 2, b: 3 },
                    w: None,
                    h: None,
                    radius: 0,
                }),
                0,
                -50,
                100,
                300,
            ),
        );
        let (sum, fb, cmds) = render(&nodes, &PressedVis::empty());
        // 命令面：clip 段标记（界 = Scroll 视口）。
        assert!(sum.contains(&Sum::PushClip(0, 0, 100, 100)), "{sum:?}");
        assert!(sum.contains(&Sum::PopClip), "{sum:?}");
        // 子 fill 原几何入命令（裁剪在回放面——记录/回放分离纪律）。
        assert!(sum.contains(&Sum::Fill(0, -50, 100, 300, 0x0001_0203)), "{sum:?}");
        // push + child + pop + sibling + present。
        assert_eq!(cmds, 5, "{sum:?}");
        // 像素面：窗内照画、窗外哨兵（溢出不再侵入后续区）、妹妹照常。
        assert_eq!(px(&fb, 50, 0), 0x0001_0203, "窗顶照画");
        assert_eq!(px(&fb, 50, 99), 0x0001_0203, "窗底行照画");
        assert_eq!(px(&fb, 50, 100), 0x1111_1111, "窗外（原溢出区）不写");
        assert_eq!(px(&fb, 50, 249), 0x1111_1111, "深溢出区不写");
        assert_eq!(px(&fb, 10, 140), 0x0004_0506, "段外妹妹不受 clip 影响");

        // List 同律：kind 即登记开裁剪。
        let mut nodes = root_with_children(vec![mk_node(
            ViewKind::List,
            Props::List(ListProps { item_count: 10, item_height: 48 }),
            0,
            0,
            240,
            100,
        )]);
        attach(
            &mut nodes,
            1,
            mk_node(
                ViewKind::Rect,
                Props::Rect(RectProps {
                    bg: Color { r: 7, g: 8, b: 9 },
                    w: None,
                    h: None,
                    radius: 0,
                }),
                0,
                0,
                240,
                120,
            ),
        );
        let (sum, fb, cmds) = render(&nodes, &PressedVis::empty());
        assert!(sum.contains(&Sum::PushClip(0, 0, 240, 100)), "{sum:?}");
        assert_eq!(px(&fb, 10, 99), 0x0007_0809, "List 窗内照画");
        assert_eq!(px(&fb, 10, 100), 0x1111_1111, "List 窗外不写");
        assert_eq!(cmds, 4, "push + child + pop + present");
    }

    // —— 节点不透明度：连乘助手；溢出回退走查同律带着整层不透明度 ——
    #[test]
    fn node_alpha_multiplies_down_the_chain() {
        let table = [(crate::NodeId(3), 128u8), (crate::NodeId(9), 200)];
        assert_eq!(node_alpha(&table, 3, 255), 128, "registered node takes its own value");
        assert_eq!(node_alpha(&table, 3, 128), 64, "child multiplies the parent's value");
        assert_eq!(node_alpha(&table, 9, 200), 157, "200 of 200 rounds to 157");
        assert_eq!(node_alpha(&table, 4, 77), 77, "unregistered node inherits");
        assert_eq!(node_alpha(&[], 3, 255), 255, "empty table is fully opaque");
        // 侧表记的是带代数的 NodeId，查按槽位（低 16 位）。
        let table = [(crate::NodeId((7 << 16) | 3), 1u8)];
        assert_eq!(node_alpha(&table, 3, 255), 1, "lookup is by slot");
        assert_eq!(node_alpha(&table, 7, 255), 255, "generation bits are not the slot");
    }

    const OPA_WHITE: Color = Color { r: 0xFF, g: 0xFF, b: 0xFF };
    const OPA_RED: Color = Color { r: 0xFF, g: 0x00, b: 0x00 };

    fn flat_node(bg: Color, x: i32, y: i32, w: i32, h: i32) -> Node {
        mk_node(ViewKind::Rect, Props::Rect(RectProps { bg, w: None, h: None, radius: 0 }), x, y, w, h)
    }

    /// 白底、一块红、一块白盖住红（槽 1、2、3）。
    fn faded_head() -> Vec<Node> {
        vec![
            flat_node(OPA_WHITE, 0, 0, 240, 300),
            flat_node(OPA_RED, 0, 0, 100, 100),
            flat_node(OPA_WHITE, 0, 0, 100, 100),
        ]
    }

    /// 摘要里 (x, y) 处 1×1 小方块的枚数。
    fn squares_at(sum: &[Sum], x: i32, y: i32) -> usize {
        sum.iter().filter(|s| matches!(s, Sum::Fill(a, b, 1, 1, _) if *a == x && *b == y)).count()
    }

    /// 第 200 行起一行一行铺过去的 `n` 枚 1×1 小方块（位置各不相同——谁也盖不住谁）。
    fn spread(n: usize) -> Vec<Node> {
        (0..n).map(|i| flat_node(OPA_RED, (i % 240) as i32, (200 + i / 240) as i32, 1, 1)).collect()
    }

    /// 溢出回退走查（收集序装不下——看得见、没被盖住的叶子多于 [`ORDER_CAP`]）带着节点不透明度：
    /// 前序直发射时叶子的有效值变了才录 `SetAlpha`，截屏就是按有效值合成的颜色。回退不做遮挡剔除：
    /// 叠在同一处的两枚小方块都发（叶子装得下时走主路径，底下那枚被剔）——这是「确实走了回退」的证。
    #[test]
    fn fallback_walk_carries_node_opacity() {
        // 对照（叶子装得下——主路径）：叠在一处的两枚小方块只发一枚，底下那枚被遮挡剔除。
        let small = {
            let mut children = faded_head();
            children.push(flat_node(OPA_RED, 239, 0, 1, 1));
            children.push(flat_node(OPA_RED, 239, 0, 1, 1));
            children.extend(spread(10));
            root_with_children(children)
        };
        let (sum, fb, _) = render(&small, &PressedVis::empty());
        assert_eq!(squares_at(&sum, 239, 0), 1, "main path culls the covered square");
        assert_eq!(squares_at(&sum, 5, 200), 1, "main path keeps the uncovered ones");
        assert_eq!(px(&fb, 10, 10), 0x00FF_FFFF, "opaque cover hides the red underneath");

        // 看得见又互不遮盖的叶子多于 ORDER_CAP：收集序装不下，走回退。
        let mut children = faded_head();
        children.push(flat_node(OPA_RED, 239, 0, 1, 1));
        children.push(flat_node(OPA_RED, 239, 0, 1, 1));
        children.extend(spread(ORDER_CAP + 8));
        let nodes = root_with_children(children);
        let table = [(crate::NodeId(3), 128u8)];
        let (sum, fb, _) = render_with(&nodes, &PressedVis::empty(), &table);
        assert_eq!(
            &sum[..7],
            &[
                Sum::Fill(0, 0, 240, 300, 0x00FF_FFFF),
                Sum::Fill(0, 0, 100, 100, 0x00FF_0000),
                Sum::SetAlpha(128),
                Sum::Fill(0, 0, 100, 100, 0x00FF_FFFF),
                Sum::SetAlpha(255),
                Sum::Fill(239, 0, 1, 1, 0x00FF_0000),
                Sum::Fill(239, 0, 1, 1, 0x00FF_0000),
            ],
            "alpha wraps exactly the registered node's own emission"
        );
        let spread_n = sum.iter().filter(|s| matches!(s, Sum::Fill(_, y, 1, 1, _) if (200..205).contains(y))).count();
        assert_eq!(squares_at(&sum, 239, 0), 2, "fallback walk emits without culling");
        assert!(spread_n > 100, "fallback walk keeps emitting until the command table is full: {spread_n}");
        assert_eq!(px(&fb, 10, 10), 0x00FF_8080, "half white over red");
        assert_eq!(px(&fb, 150, 100), 0x00FF_FFFF, "outside the faded node: untouched");
        assert_eq!(px(&fb, 5, 201), 0x00FF_0000, "the spread squares are drawn");
    }

    #[test]
    fn rounded_rect_does_not_occlude_background_corners() {
        let _lock = CORNER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _restore = CornerRestore(set_true_corners(true));
        let blue = Color { r: 0x00, g: 0x00, b: 0xFF };
        // Rounded Rect in front of a same-sized solid Rect: corners of the rounded
        // Rect are transparent so the background Rect must NOT be occlusion-culled.
        let rounded_front = root_with_children(vec![
            flat_node(OPA_RED, 0, 0, 100, 100),
            mk_node(
                ViewKind::Rect,
                Props::Rect(RectProps { bg: blue, w: None, h: None, radius: 24 }),
                0,
                0,
                100,
                100,
            ),
        ]);
        let (sum, fb, _) = render(&rounded_front, &PressedVis::empty());
        assert!(sum.contains(&Sum::Fill(0, 0, 100, 100, 0x00FF_0000)), "background kept: {sum:?}");
        assert!(sum.contains(&Sum::Rounded(0, 0, 100, 100, 24, 0x0000_00FF)), "rounded front drawn: {sum:?}");
        assert_eq!(px(&fb, 0, 0), 0x00FF_0000, "top-left corner shows red background, not sentinel");
        assert_eq!(px(&fb, 99, 99), 0x00FF_0000, "bottom-right corner shows red background");
        assert_eq!(px(&fb, 50, 50), 0x0000_00FF, "center shows blue front");

        // Control: square opaque Rect (radius == 0) still occludes the background Rect.
        let square_front = root_with_children(vec![
            flat_node(OPA_RED, 0, 0, 100, 100),
            flat_node(blue, 0, 0, 100, 100),
        ]);
        let (sum_sq, fb_sq, _) = render(&square_front, &PressedVis::empty());
        assert!(!sum_sq.contains(&Sum::Fill(0, 0, 100, 100, 0x00FF_0000)), "square opaque rect still culls: {sum_sq:?}");
        assert_eq!(px(&fb_sq, 0, 0), 0x0000_00FF, "square front covers corner");
    }

    #[test]
    fn edit_clips_rows_below_viewport_when_caret_at_top() {
        let nodes = root_with_children(vec![mk_node(
            ViewKind::Edit,
            Props::Edit(crate::desc::EditProps {
                placeholder: TextBuf::new(b"").unwrap(),
                max_len: 64,
                max_lines: 0,
                readonly: false,
            }),
            0,
            0,
            200,
            96,
        )]);
        let mut texts = InputTexts::empty();
        texts.entries[0] = Some((1, TextBuf::new(b"L1\nL2\nL3\nL4\nL5\nL6").unwrap(), 0));
        texts.n = 1;

        let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 128];
        let mut enc = CommandEncoder::new();
        let icons = EmptyIconSource;
        let _ = paint(
            &nodes,
            &[],
            0,
            None,
            &[],
            (240, 300),
            &DamageSet { full: true, ..DamageSet::new() },
            Scratch::new(
                &mut scr,
                TextScratch::none(),
                None,
                0,
                0,
                crate::Density::ONE,
                crate::tokens::FONT_SCALE_DEFAULT,
                crate::tokens::RADIUS_SCALE_DEFAULT,
                [None; crate::layout::TEXT_WRAP_MAX],
            ),
            &mut enc,
            &icons,
            None,
            &PressedVis::empty(),
            1,
            &texts,
            &tokens(),
        );
        let dl = enc.finish();
        let mut run_ys = Vec::new();
        for c in dl.iter() {
            if let Cmd::DrawGlyphRun { run } = c {
                assert!(!run.glyphs.is_empty());
                let y = run.glyphs[0].y;
                assert!(y + 16 <= 96, "glyph row at y={y} overflows edit height 96");
                run_ys.push(y);
            }
        }
        assert_eq!(run_ys, vec![12, 32, 52, 72], "only the 4 rows fitting in 96px are emitted");
        let desc = TextureDesc::new(240, 300, FB_STRIDE, TextureFormat::Rgbx).unwrap();
        let mut fb = vec![0x11u8; desc.need_bytes()];
        Queue::new().submit(&dl, &mut fb, &desc, &PassDescriptor::load()).unwrap();
        for y in 96..200 {
            for x in 0..200 {
                assert_eq!(px(&fb, x, y), 0x1111_1111, "pixel ({x},{y}) below edit box must stay untouched");
            }
        }
    }

    #[test]
    fn datepick_year_above_9999_clamps_without_overflow() {
        let nodes = root_with_children(vec![
            mk_node(
                ViewKind::DatePick,
                Props::DatePick(crate::desc::DatePickProps {
                    year: 250_000,
                    month: 3,
                    day: 9,
                    min_year: 0,
                    max_year: 300_000,
                    on_change: 0,
                }),
                0,
                0,
                160,
                40,
            ),
            mk_node(
                ViewKind::DatePick,
                Props::DatePick(crate::desc::DatePickProps {
                    year: 10_000,
                    month: 12,
                    day: 31,
                    min_year: 0,
                    max_year: 20_000,
                    on_change: 0,
                }),
                0,
                50,
                160,
                40,
            ),
            mk_node(
                ViewKind::DatePick,
                Props::DatePick(crate::desc::DatePickProps {
                    year: 2026,
                    month: 12,
                    day: 8,
                    min_year: 2000,
                    max_year: 2100,
                    on_change: 0,
                }),
                0,
                100,
                160,
                40,
            ),
        ]);
        let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
        let mut enc = CommandEncoder::new();
        let icons = EmptyIconSource;
        let _ = paint(
            &nodes,
            &[],
            0,
            None,
            &[],
            (240, 300),
            &DamageSet { full: true, ..DamageSet::new() },
            Scratch::new(
                &mut scr,
                TextScratch::none(),
                None,
                0,
                0,
                crate::Density::ONE,
                crate::tokens::FONT_SCALE_DEFAULT,
                crate::tokens::RADIUS_SCALE_DEFAULT,
                [None; crate::layout::TEXT_WRAP_MAX],
            ),
            &mut enc,
            &icons,
            None,
            &PressedVis::empty(),
            NONE,
            &InputTexts::empty(),
            &tokens(),
        );
        let dl = enc.finish();
        let runs: Vec<Vec<u8>> = dl
            .iter()
            .filter_map(|c| match c {
                Cmd::DrawGlyphRun { run } => Some(run.glyphs.iter().map(|g| g.ch).collect()),
                _ => None,
            })
            .collect();
        assert_eq!(runs, vec![b"9999-03-09".to_vec(), b"9999-12-31".to_vec(), b"2026-12-08".to_vec()]);
    }

    #[test]
    fn collect_phase_plan_none_does_not_clobber_store_or_drain_scratch() {
        use crate::metrics::{GlyphBox, GlyphKey, Placed, Shaped};

        struct HybridEngine {
            reg: Option<(GlyphKey, GlyphGeom)>,
            last: Option<Placed>,
        }
        impl TextMetrics for HybridEngine {
            fn measure(&self, text: &[u8], _scale: u8) -> (u32, u32) {
                (text.len() as u32 * 8, 16)
            }
        }
        impl TextEngine for HybridEngine {
            fn shape(&mut self, text: &[u8], _scale: u8, x: i32, baseline_y: i32, bytes: &mut [u8]) -> Option<Shaped> {
                if text == b"MERGE" && bytes.len() >= 16 {
                    bytes[..16].fill(0x55);
                    Some(Shaped { x, y: baseline_y - 4, w: 4, h: 4 })
                } else {
                    None
                }
            }
            fn plan(&mut self, text: &[u8], _scale: u8, x: i32) -> Option<usize> {
                if text == b"A" {
                    let key = GlyphKey { font: 0, gid: 1, size: 16, phase: 0 };
                    self.last = Some(Placed { x, key });
                    Some(1)
                } else {
                    None
                }
            }
            fn placed(&self, i: usize) -> Option<Placed> {
                (i == 0).then_some(self.last).flatten()
            }
            fn lookup(&self, key: GlyphKey) -> Option<GlyphGeom> {
                self.reg.and_then(|(k, g)| (k == key).then_some(g))
            }
            fn raster(&mut self, _key: GlyphKey, dst: &mut [u8]) -> Option<GlyphBox> {
                if dst.len() < 4 {
                    return None;
                }
                dst[..4].fill(0xAA);
                Some(GlyphBox { left: 0, top: -2, w: 2, h: 2 })
            }
            fn register(&mut self, key: GlyphKey, geom: GlyphGeom) {
                self.reg = Some((key, geom));
            }
            fn forget(&mut self) {
                self.reg = None;
            }
        }

        let mk_text = |bytes: &[u8], y: i32| {
            mk_node(
                ViewKind::Text,
                Props::Text(crate::desc::TextProps {
                    style: crate::desc::TextStyle {
                        fg: Color { r: 1, g: 2, b: 3 },
                        bg: None,
                        scale: FontSize::S8x16,
                        px_size: 0,
                    },
                    text: TextBuf::new(bytes).unwrap(),
                }),
                0,
                y,
                80,
                16,
            )
        };
        // Node 1: stored glyph ("A"); Node 2: plan=None, shape=Some ("MERGE");
        // Node 3: plan=None, shape=None (non-UTF-8 -> bitmap fallback, 4 bytes).
        let nodes = root_with_children(vec![
            mk_text(b"A", 0),
            mk_text(b"MERGE", 20),
            mk_text(&[0xFF, b'B', b'C', b'D'], 40),
        ]);
        let mut engine = HybridEngine { reg: None, last: None };
        let mut glyphs = [GlyphPos { ch: 0, x: 0, y: 0 }; 4];
        let mut store_bytes = vec![0u8; STORE_MIN];
        let mut records = [MaskRef { x: 0, y: 0, w: 0, h: 0, off: 0 }; 16];
        let mut enc = CommandEncoder::new();
        let icons = EmptyIconSource;
        let (_, side) = paint(
            &nodes,
            &[],
            0,
            None,
            &[],
            (240, 300),
            &DamageSet { full: true, ..DamageSet::new() },
            Scratch::new(
                &mut glyphs,
                TextScratch { bytes: &mut store_bytes, glyphs: &mut records },
                Some(&mut engine),
                0,
                42,
                crate::Density::ONE,
                crate::tokens::FONT_SCALE_DEFAULT,
                crate::tokens::RADIUS_SCALE_DEFAULT,
                [None; crate::layout::TEXT_WRAP_MAX],
            ),
            &mut enc,
            &icons,
            None,
            &PressedVis::empty(),
            NONE,
            &InputTexts::empty(),
            &tokens(),
        );
        let dl = enc.finish();
        assert_eq!(side.tally.runs, 1, "stored run emitted once");
        assert_eq!(side.tally.merged, 1, "merged run must not double-count in Collect");
        assert_eq!(side.tally.fallbacks, 1, "fallback run must not double-count in Collect");
        // Stored run bytes in hot prefix must remain intact (not overwritten by MERGE during Collect).
        let stored_ok = dl.iter().any(|c| match c {
            Cmd::FillMasks { masks, bytes, .. } => {
                masks.len() == 1
                    && &bytes[..STORE_MAGIC.len()] == &STORE_MAGIC
                    && bytes.get(masks[0].off as usize..masks[0].off as usize + 4) == Some(&[0xAA; 4])
            }
            _ => false,
        });
        assert!(stored_ok, "stored glyph prefix must remain intact with BYGLYPH1 header and 0xAA mask");
        // Bitmap fallback must receive all 4 glyph scratch slots (not drained during Collect).
        let bitmap_len = dl.iter().find_map(|c| match c {
            Cmd::DrawGlyphRun { run } => Some(run.glyphs.len()),
            _ => None,
        });
        assert_eq!(bitmap_len, Some(4), "glyph scratch must not be consumed during Collect");
    }

    #[test]
    fn fit_prefix_utf8_never_splits_multibyte_cjk() {
        // 模拟 Recents 窄标题裁窗测量语义：合法 UTF-8 每个汉字宽 42px，半截非法 UTF-8 返 0。
        // 旧版按字节 `fit + 1` 步进会在 "文件" (6B) 的 budget=22px 下把 fit 停在 2（半截 UTF-8），
        // 进而触发矢量字体引擎拒收并报 `text bitmap fallback`。
        let cjk = "文件管理".as_bytes();
        let measure = |prefix: &[u8]| -> u32 {
            match core::str::from_utf8(prefix) {
                Ok(s) => (s.chars().count() as u32) * 42,
                Err(_) => 0,
            }
        };
        for budget in [0u32, 22, 41, 42, 83, 84, 126, 200] {
            let (fit, fit_w) = fit_prefix_utf8(cjk, budget, measure);
            let s = core::str::from_utf8(&cjk[..fit]).expect("fit_prefix_utf8 must land on a UTF-8 char boundary");
            assert_eq!(fit_w, (s.chars().count() as u32) * 42);
            assert!(fit_w <= budget, "budget={budget} fit_w={fit_w}");
        }
        assert_eq!(fit_prefix_utf8(cjk, 22, measure), (0, 0));
        assert_eq!(fit_prefix_utf8(cjk, 50, measure), ("文".len(), 42));
        assert_eq!(fit_prefix_utf8(cjk, 90, measure), ("文件".len(), 84));
    }
}
