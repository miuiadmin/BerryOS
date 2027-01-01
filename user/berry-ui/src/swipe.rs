//! SwipePager 分页控制器（GUI-6 D16——§7.4；**非新 ViewKind**：app 侧
//! 普通库代码持 `&mut Ui`，引擎零闭包零特判 = ADR #52 Msg-only 纯度）。
//!
//! - **建树**（`attach`）：parent 下两件——页行 `Row`（w=viewport 定值、
//!   h 随父）+ 页容器 `Col`×page_count（w=viewport 定值——页框 =
//!   viewport 全宽，v1 无 clip 挂账）+ 圆点行 `Row`（h=DOT_SIZE 定值）+
//!   圆点 `Rect`×page_count（w=DOT_SIZE、h 随行、radius = 边长的一半
//!   → 一条抗锯齿圆角填充，画出来是圆）。app 经 `page_node`
//!   向页容器填内容（GUI-8 launcher 接线面）。
//! - **跟手**：DragMove 期 `Ui::set_offset(track)` 直写 ox（D31 Transform
//!   路径免 relayout）；橡皮筋 ×0.5（首/末页越界侧 excess/2）。
//! - **翻页判据**（松手）：速度 |vx| ≥500px/s 按速度向翻一页；否则位移
//!   >40% 页宽按位移向；否则回弹吸附。吸附 = QuadOut 240ms（§7.2
//!   `anim::interp` 单源 Q16.16 定点）——**可配置**（[`SnapMode`]）：
//!   默认 QuadOut 零变化；`VelocitySpring` 档松手速度非零时切
//!   `SpringProp` 定点弹簧并以松手速度入参（维三最小刀第二刀——
//!   速度环 96ms 窗终跳值直入）。
//! - **时钟**：Msg 无时戳位——吸附推进走 `tick(ui, now_ns)`（帧循环调；
//!   起拍 = 首次 tick 的 now_ns，绕开引擎 anim 表的 start_ns 缺时钟缝）
//!   ——§6 冻结四方法外的最小补面（QuadOut 与 Spring 同式：首步 dt=0
//!   持初值起拍）。
//! - **圆点指示器**：自管节点组；页裁定（含吸附途中）即直摆高亮
//!   （`on_msg` 返 true 语义）——paint-only props，measured==0 面。
//! - **B2 30Hz 落画节流门**（[`SNAP_PAINT_MIN_NS`]）：高像素软渲染域
//!   （[`crate::frame::SOFT_RENDER_HEAVY_PX`] 之上）snap 步进的落画钳
//!   30Hz——节流窗内的拍只推进动画态不落画（不发 set_offset = 零
//!   damage），预算账见常量注；低像素域零扰动。
//! - 零 panic / 零分配 / 无浮点：offset 全 i32、判据阈值 i32 整数算术。

use crate::anim::{self, AnimProp, Easing, SpringPreset, SpringProp};
use crate::desc::{Axis, ColProps, Msg, NodeId, Props, RectProps, RowProps, ViewKind, ViewSpec};
use crate::layout::CrossAlign;
use crate::{Ui, UiError};

/// 页数帽（§6 冻结）：`new` 有效域 1..=8，超 = loud。
pub const SWIPE_PAGES_MAX: u8 = 8;

/// 吸附动画时长（§7.4：QuadOut 240ms——QuadOut 档时长，Spring 档无
/// 定长、双阈值收敛自决）。
pub const SNAP_DUR_NS: u64 = 240_000_000;

/// 吸附落画节流窗（B2 动画节流帽：30Hz = 33.3ms）——高像素软渲染域
/// （渲染域 w*h 超 [`crate::frame::SOFT_RENDER_HEAVY_PX`]，与 ballot_for
/// 像素封顶 B2b 同源同阈）内，snap 两次整帧落画的最小间隔。预算账：
/// 1080P（1088×1920 = 2.09M px）软渲染下 snap 单帧实需 15-18ms——每拍
/// set_offset 的 damage 是新旧子树包络 ≈ 整条页带（1.74M px，壁纸
/// SmoothArgb 全幅重双线性 ≈11.5ms + 图标/标签 + guifbd 逐行读拷贝
/// 2-4ms），60Hz 预算 16.7ms 贴线、120Hz 预算 8.3ms 恒被击穿 2×；
/// 240ms 吸附动画在 120Hz 档要 29 帧全量重画（AP3 整帧量化），把单
/// vCPU 客机钉死在渲染满载（PANELARB sw hz=120 src=vote/boost 实锤）。
/// 本窗把落画钳到 30Hz：240ms 动画 29 帧（120Hz 档）/ 15 帧（60Hz 档）
/// 降到 8-15 帧，动画期渲染 CPU 与每帧 4 连环 present 中继占空比同步
/// 减半以上。时间线不受影响：QuadOut 是纯时间函数（开窗拍按当时刻现
/// 算）、Spring 积分按 remain 全量追积——只是推迟 set_offset 落画拍。
/// 低像素域不节流（480×1000 = 0.48M px 60Hz 预算内付得起，观感不
/// 降档；亦保 host 单测小视口行为零扰动）。与 berry-appshell pump 的
/// 落画节流拍（B2 宿主侧背撑）常量同源——pump 直接导入本常量；但锚
/// 各异（swipe 锚 snap_paint_ns、pump 锚 last_draw_ns），两窗开沿可差
/// ≤一窗（非 snap 落画插入时），表现为单帧 ≤33ms 附加迟滞、自重
/// 对齐、无冻结（对抗审查 P3 勘正——原「同窗同源」表述不准）：
/// 漂移 = 动画冻结或空转，禁各自为政。
pub const SNAP_PAINT_MIN_NS: u64 = 33_300_000;

/// 翻页速度阈（§7.4：|v| ≥ 500px/s 按速度向翻页）。
pub const FLIP_VEL_PX_S: i32 = 500;

/// 圆点边长（px）+ 圆点行 gap。
const DOT_SIZE: u32 = 16;

/// 圆点半径（px）= 边长的一半：圆角填充的半径在 paint 侧再按短边一半
/// 夹取，所以这个值画出来是圆。建树与翻页换色两处同用——只写一处的话
/// 换色那一次会把点摆回方的。
const DOT_RADIUS: u16 = (DOT_SIZE / 2) as u16;

/// 当前页圆点亮色（白）。
pub const DOT_ON: berry_gfx::cmd::Color = berry_gfx::cmd::Color { r: 255, g: 255, b: 255 };

/// 非当前页圆点暗色（灰）。
pub const DOT_OFF: berry_gfx::cmd::Color = berry_gfx::cmd::Color { r: 128, g: 128, b: 128 };

/// 松手吸附档（可配置——默认 [`SnapMode::QuadOut`] 行为零变化）：
/// - `QuadOut` = 既有固定 QuadOut 240ms 定长时间线（默认档——velocity
///   不参与，历史钉板逐字保持）。
/// - `VelocitySpring` = 松手速度**非零**时切 [`SpringProp`] 定点弹簧、
///   以松手速度入参（速度续接主干——OH springMotion / iOS
///   interpolatingSpring 等价物；预设 Smooth = 近临界无过冲档）；速度
///   为零（含 Cancel）回落 QuadOut。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapMode {
    QuadOut,
    VelocitySpring,
}

/// 吸附态（一次至多一条）：QuadOut 定长时间线（起拍 = 首次 tick）或
/// SpringProp 弹簧（自持积分态）。目标页在 `begin_snap` 即裁定进
/// `self.page`/圆点——此处只余轨迹簿记。QuadOut 的 `dur_ns` = AP3
/// 整帧量化时长（首次 tick 按当前档周期定格；0 = 未定）。
enum Snap {
    QuadOut {
        from: i32,
        to: i32,
        start_ns: Option<u64>,
        dur_ns: u64,
    },
    Spring { prop: SpringProp },
}

/// 分页控制器（§6 冻结状态私有——「page 状态 + 动画簿记」）。
pub struct SwipePager {
    page_count: u8,
    page: u8,
    attached: bool,
    /// 页行节点（offset 直写对象；`NodeId(NONE)` 哨兵 = 未 attach）。
    track: NodeId,
    pages: [Option<NodeId>; SWIPE_PAGES_MAX as usize],
    dots: [Option<NodeId>; SWIPE_PAGES_MAX as usize],
    /// 最近一次挂接或 sync_viewport 时的可用内容宽度。
    vp_w: u32,
    pane: crate::damage::RectI, // 宽度相同也可能已移到铰链另一边。
    /// track 现行 ox 镜像（唯一写者 = 本控制器；`Ui` 无 ox 读面，跟手
    /// base 与页域判定取此镜像，免新增引擎 getter）。
    ox: i32,
    dragging: bool,
    /// 当前拖拽流的起始命中节点：Move/End/Cancel 必须回到同一节点（与 ScrollController
    /// 的 `gesture_node` 同律——嵌套 pager/多指交错不串流）。
    gesture_node: Option<NodeId>,
    /// 起拖时 ox（跟手 delta 基准）。
    base_ox: i32,
    /// 起拖点 x（位移判据基准；wire u32 → i32 饱和）。
    drag_x0: i32,
    /// 最近 DragMove x（DragEnd 无坐标位——位移判据用）。
    drag_last_x: i32,
    /// 吸附态（一次至多一条）。
    snap: Option<Snap>,
    /// 上次 snap 步进落画时刻（[`SNAP_PAINT_MIN_NS`] 节流窗锚——B2；
    /// None = 窗外（吸附起拍帧立即落画）。仅 tick 的落画拍更新；
    /// begin_snap/snap_to 复位——松手/直落位后的首拍不迟滞（跟手末帧
    /// 与吸附首帧无缝衔接）。跟手 DragMove 的 apply_ox 不更新本锚——
    /// 跟手是输入驱动域（响应优先），不入动画节流账。
    snap_paint_ns: Option<u64>,
    /// 控制器不在 Ui 的动画表里；节流拍即使零 damage 也能约到下一次落画。
    snap_wake_ns: u64,
    /// 松手吸附档（默认 [`SnapMode::QuadOut`]——行为零变化）。
    snap_mode: SnapMode,
}

impl SwipePager {
    /// 构造（§6 冻结签名非 Result——域外 = loud panic：0 页/超 8 页的
    /// pager 无视觉语义，属编程错）。
    pub fn new(page_count: u8) -> Self {
        assert!(
            page_count >= 1 && page_count <= SWIPE_PAGES_MAX,
            "SwipePager::new: page_count 域 1..={SWIPE_PAGES_MAX}，got {page_count}"
        );
        Self {
            page_count,
            page: 0,
            attached: false,
            track: NodeId(u32::MAX),
            pages: [None; SWIPE_PAGES_MAX as usize],
            dots: [None; SWIPE_PAGES_MAX as usize],
            vp_w: 0,
            pane: crate::damage::RECTI_ZERO,
            ox: 0,
            dragging: false,
            gesture_node: None,
            base_ox: 0,
            drag_x0: 0,
            drag_last_x: 0,
            snap: None,
            snap_paint_ns: None,
            snap_wake_ns: 0,
            snap_mode: SnapMode::QuadOut,
        }
    }

    /// 松手吸附档配置（默认 QuadOut——零变化；改档只影响后续松手，
    /// 在飞吸附不打断）。
    pub fn set_snap_mode(&mut self, mode: SnapMode) {
        self.snap_mode = mode;
    }

    /// 建树挂接（§6 冻结）：parent 下建页行 + 圆点行；页宽 = 当前
    /// `ui.viewport()` 宽。返回**页行 track 节点**（app 可对其再
    /// `set_offset` 覆写——一般无需）。重复 attach = 再建一组（旧组
    /// 节点仍活——v1 由 app 自管 remove；近帽测试口径按本方法计节点数），
    /// 按新建的处理：页回 0、拖拽与在飞的吸附清空。整组建成了才落账——
    /// 建树中途失败（NodeFull）时 pager 原样不动，仍指着原先那一组。
    pub fn attach<const N: usize>(
        &mut self,
        ui: &mut Ui<N>,
        parent: NodeId,
    ) -> Result<NodeId, UiError> {
        let mut roots = [None; 2];
        let result = self.attach_group(ui, parent, &mut roots);
        if result.is_err() {
            for id in roots.into_iter().rev().flatten() {
                let _ = ui.remove(id);
            }
        }
        result
    }

    fn attach_group<const N: usize>(
        &mut self,
        ui: &mut Ui<N>,
        parent: NodeId,
        roots: &mut [Option<NodeId>; 2],
    ) -> Result<NodeId, UiError> {
        let (vp_w, _vp_h) = ui.viewport();
        let track = ui.add(
            parent,
            ViewSpec {
                kind: ViewKind::Row,
                key: 0,
                props: Props::Row(RowProps {
                    gap: 0,
                    w: Some(vp_w), // 页框 = viewport 全宽（v1 免 clip——§3 挂账）
                    h: None,
                    cross: CrossAlign::Stretch,
                }),
            },
        )?;
        roots[0] = Some(track);
        let mut pages = [None; SWIPE_PAGES_MAX as usize];
        for i in 0..self.page_count {
            let p = ui.add(
                track,
                ViewSpec {
                    kind: ViewKind::Col,
                    key: 0,
                    props: Props::Col(ColProps {
                        gap: 0,
                        w: Some(vp_w), // 页定宽——Row 游标按 meas_w 步进
                        h: None,
                        cross: CrossAlign::Center, // 固定宽 Grid/Dock 水平居中
                    }),
                },
            )?;
            pages[i as usize] = Some(p);
        }
        let dot_row = ui.add(
            parent,
            ViewSpec {
                kind: ViewKind::Row,
                key: 0,
                props: Props::Row(RowProps {
                    gap: DOT_SIZE,
                    w: None,
                    h: Some(DOT_SIZE),
                    cross: CrossAlign::Stretch,
                }),
            },
        )?;
        roots[1] = Some(dot_row);
        let mut dots = [None; SWIPE_PAGES_MAX as usize];
        for i in 0..self.page_count {
            let d = ui.add(
                dot_row,
                ViewSpec {
                    kind: ViewKind::Rect,
                    key: 0,
                    props: Props::Rect(RectProps {
                        radius: DOT_RADIUS,
                        bg: if i == 0 { DOT_ON } else { DOT_OFF },
                        w: Some(DOT_SIZE),
                        h: None, // 随行（行 h=DOT_SIZE 定值 → 16×16）
                    }),
                },
            )?;
            dots[i as usize] = Some(d);
        }
        // 整组建成了才落账：建树中途失败（NodeFull）时 pager 原样不动——重新挂接
        // 失败的 pager 仍指着旧的一组，页号与偏移镜像不破。
        self.vp_w = vp_w;
        self.pane = ui.display_rect();
        self.track = track;
        self.pages = pages;
        self.dots = dots;
        self.ox = 0;
        // 重新挂接按新建的处理：这里建的圆点亮的是第 0 个、ox 也归 0，页号、拖拽与
        // 在飞的吸附一并清空——否则屏上是第 0 页而 `page()` 还报旧页，下一次翻页
        // 一步跳到旧页 + 1。
        self.page = 0;
        self.dragging = false;
        self.snap = None;
        self.snap_paint_ns = None;
        self.attached = true;
        Ok(track)
    }

    /// 吸附的下一次落画期限。0 表示尚未起拍；已落位或手指接管后撤销期限。
    pub fn next_wakeup(&self) -> Option<u64> {
        self.snap.as_ref().map(|_| self.snap_wake_ns)
    }

    /// 分区平移、高度或宽度变化时重新锚定到已选页；几何相同的重复通知不打断手势。
    /// 先校验所有句柄，再只改 Row/Col 的宽；旧坐标系的惯性和拖动不跨屏续跑。
    pub fn sync_viewport<const N: usize>(&mut self, ui: &mut Ui<N>) -> Result<bool, UiError> {
        let w = ui.viewport().0;
        let pane = ui.display_rect();
        if !self.attached || (w == self.vp_w && pane == self.pane) {
            return Ok(false);
        }
        let mut row = match ui.nodes[ui.slot_of(self.track)?].as_ref().map(|n| n.props) {
            Some(Props::Row(r)) => r,
            _ => return Err(UiError::NodeBad),
        };
        let pages = &self.pages[..self.page_count as usize];
        for &page in pages {
            if ui.kind_of(page.ok_or(UiError::NodeBad)?)? != ViewKind::Col {
                return Err(UiError::NodeBad);
            }
        }
        if w == self.vp_w {
            // 只换原点或高度：无需重写整排页面属性，仍需终结旧坐标下的拖动和吸附。
            self.pane = pane;
            self.snap_to(ui, self.page);
            return Ok(true);
        }
        row.w = Some(w);
        ui.set_props(self.track, Props::Row(row))?;
        for &id in pages.iter().flatten() {
            let Some(Props::Col(mut col)) = ui.nodes[ui.slot_of(id)?].as_ref().map(|n| n.props) else {
                return Err(UiError::NodeBad);
            };
            col.w = Some(w);
            ui.set_props(id, Props::Col(col))?;
        }
        self.vp_w = w;
        self.pane = pane;
        self.snap_to(ui, self.page);
        Ok(true)
    }

    /// 当前页（0 基；吸附途中 = 已裁定的目标页——`page()` 即时反映翻页
    /// 决定，不等动画收尾）。
    pub fn page(&self) -> u8 {
        self.page
    }

    /// 页容器访问（GUI-8 接线面：app 向页内 `ui.add` 内容）；域外/未
    /// attach 页 → None。
    pub fn page_node(&self, i: u8) -> Option<NodeId> {
        if i >= self.page_count {
            return None;
        }
        self.pages[i as usize]
    }

    /// 直接落位到指定页（段④ 自测收尾用：合成翻页只验状态机，验完回
    /// page 0，避免用户开机落在空页；越界/未 attach 静默拒）。
    pub fn snap_to<const N: usize>(&mut self, ui: &mut Ui<N>, page: u8) {
        if !self.attached || page >= self.page_count {
            return;
        }
        self.dragging = false;
        self.snap = None;
        // 节流窗锚复位（直落位 = 新视觉基准——后续吸附首拍不迟滞）。
        self.snap_paint_ns = None;
        self.page = page;
        self.update_dots(ui);
        self.apply_ox(ui, self.page_ofs(page));
    }

    /// Msg 消费（§6 冻结——app update 内调；true = pager 状态已变需重
    /// 摆；未 attach → false）。页域 = 起拖点落在**全页带**（base..base
    /// + page_count×页宽——由 ox 镜像重建 base，吸附途中判定仍准）；
    /// 纵拖（axis Y）不认（归 app）。
    pub fn on_msg<const N: usize>(&mut self, ui: &mut Ui<N>, msg: &Msg) -> bool {
        if !self.attached || self.sync_viewport(ui).is_err() {
            return false;
        }
        match msg {
            Msg::DragStart { node, axis, x, y, .. } => {
                if *axis != Axis::X {
                    return false; // 纵拖 = pager 域外（页带横滚）
                }
                if !self.in_page_strip(ui, *x, *y) {
                    return false;
                }
                if let Some(owner) = self.gesture_node {
                    if owner != *node {
                        return false;
                    }
                }
                // 吸附途中抓回：中断动画，跟手基准 = 现行 ox 镜像。
                self.snap = None;
                self.dragging = true;
                self.gesture_node = Some(*node);
                self.base_ox = self.ox;
                let sx = u32_sat_i32(*x);
                self.drag_x0 = sx;
                self.drag_last_x = sx;
                true
            }
            Msg::DragMove { node, x, .. } => {
                if !self.dragging || self.gesture_node != Some(*node) {
                    return false;
                }
                self.drag_last_x = u32_sat_i32(*x);
                let dx = self.drag_last_x - self.drag_x0;
                // 抓回时 base_ox 已经是施加阻尼后的屏幕位置。先映回无阻尼坐标，
                // 加上手指位移后只压缩一次。宽中间量避免极端页宽/位移溢出。
                let min = i64::from(self.page_ofs(self.page_count - 1));
                let base = i64::from(self.base_ox);
                let raw = base + (base - base.clamp(min, 0)) + i64::from(dx);
                let edge = raw.clamp(min, 0);
                let ox = edge + (raw - edge) / 2;
                self.apply_ox(ui, ox.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
                true
            }
            Msg::DragEnd { node, vx, .. } => {
                if !self.dragging || self.gesture_node != Some(*node) {
                    return false;
                }
                self.dragging = false;
                self.gesture_node = None;
                let dx = self.drag_last_x - self.drag_x0;
                // 翻页三判据（§7.4）：速度向优先 → 位移 40% → 回弹。
                let target = if vx.unsigned_abs() >= FLIP_VEL_PX_S as u32 {
                    if *vx > 0 { self.page.saturating_sub(1) } else { self.next_page() }
                } else if dx.abs() > flip_threshold(self.vp_w) {
                    if dx < 0 { self.next_page() } else { self.page.saturating_sub(1) }
                } else {
                    self.page
                };
                self.begin_snap(ui, target, *vx);
                true
            }
            Msg::Cancel { node } => {
                if !self.dragging || self.gesture_node != Some(*node) {
                    return false;
                }
                // 取消 = 回弹吸附当前页（无翻页裁定、无速度面——QuadOut）。
                self.dragging = false;
                self.gesture_node = None;
                self.begin_snap(ui, self.page, 0);
                true
            }
            Msg::Press { .. } | Msg::Release { .. } | Msg::Click { .. }
            | Msg::DoubleClick { .. } | Msg::LongPress { .. } => false,
        }
    }

    /// 吸附推进（帧循环调；无吸附 → false 零开销）。QuadOut 起拍 =
    /// 首次 tick 的 now_ns（Msg 无时戳位——§7.4 时钟缝的 tick 补面）；
    /// Spring 首步 dt=0 持初值（同式起拍）；完成帧应用精确 `to` 终点
    /// （QuadOut 定长到期 / Spring 双阈值收敛吸附——与 anim::tick 完成
    /// 语义同式）。QuadOut 时长 = AP3（§9 刀6）整帧量化：起拍按当前档
    /// 周期定格（240ms → 60Hz 档 15 帧 / 120Hz 档 29 帧），尾拍无小数
    /// 帧抖动；档未协商（period 0）退化直通 240ms。
    ///
    /// **B2 30Hz 落画节流门**：高像素软渲染域内，now 距上次落画 <
    /// [`SNAP_PAINT_MIN_NS`] 的拍**只推进动画态不落画**——不发
    /// set_offset（零 damage → embedder 跳过帧零光栅零 RPC），开窗拍
    /// 按当时刻取值一次落画；完成拍豁免（终点精确落位不迟滞）。节流
    /// 拍仍返 true——tick 契约「无吸附 → false」下吸附在飞即 true：
    /// 宿主应合并 next_wakeup 与其他期限，实际提交看 damage。不要据此
    /// 调用 Ui::wake，否则空脏区会被强制扩大成全帧。
    pub fn tick<const N: usize>(&mut self, ui: &mut Ui<N>, now_ns: u64) -> bool {
        match self.sync_viewport(ui) {
            Ok(true) => return true,
            Err(_) => {
                self.snap = None;
                self.dragging = false;
                return false;
            }
            Ok(false) => {}
        }
        if self.snap.is_none() {
            return false;
        }
        if ui.kind_of(self.track).is_err() {
            self.snap = None;
            return false;
        }
        let budget = ui.motion_budget();
        let period = ui.vsync().0;
        let interval = ui.snap_interval_ns();
        let now_ns = self.snap_paint_ns.map_or(now_ns, |last| last.max(now_ns));
        let throttled = self.snap_paint_ns.is_some_and(|t| now_ns - t < interval || now_ns == t);
        let deadline;
        let (v, done) = match &mut self.snap {
            None => return false,
            Some(Snap::QuadOut { from, to, start_ns, dur_ns }) => {
                let start = *start_ns.get_or_insert_with(|| {
                    *dur_ns = budget.transition_ns(SNAP_DUR_NS, period);
                    now_ns
                });
                // 不延长在飞时间线；降档/关闭动效时即使处于节流窗也要提交终帧。
                *dur_ns = (*dur_ns).min(budget.transition_cap_ns);
                deadline = start.saturating_add(*dur_ns);
                if !budget.enabled || now_ns >= deadline {
                    (*to, true)
                } else {
                    (anim::interp(Easing::QuadOut, *from, *to, now_ns.saturating_sub(start), *dur_ns), false)
                }
            }
            Some(Snap::Spring { prop: sp }) => {
                let v = sp.step_budgeted(now_ns, budget);
                deadline = sp.deadline(budget).unwrap_or(u64::MAX);
                (v, sp.done())
            }
        };
        // 其他事件提前叫醒宿主时，同值采样不能重新开启限帧窗，否则会推迟下一像素。
        let quiet = self.snap_paint_ns.is_some() && v == self.ox
            && matches!(self.snap, Some(Snap::QuadOut { .. }));
        if done {
            self.snap = None;
        } else {
            let anchor = if throttled || quiet { self.snap_paint_ns.unwrap_or(now_ns) } else { now_ns };
            let due = anchor.saturating_add(ui.motion_interval_ns()).max(now_ns).min(deadline);
            self.snap_wake_ns = due;
            // 以即将显示的整数位置为准。若受节流遮住了一次实际变化，仍按开窗拍补画。
            if due < deadline && (!throttled || quiet) {
                if let Some(Snap::QuadOut { from, to, start_ns: Some(start_ns), dur_ns }) = &self.snap {
                    let curve = anim::Anim {
                        node: self.track, prop: AnimProp::OffsetX, from: *from, to: *to,
                        start_ns: *start_ns, dur_ns: *dur_ns, easing: Easing::QuadOut,
                    };
                    self.snap_wake_ns = anim::eased_deadline(&curve, now_ns, due - now_ns, v, deadline)
                        .unwrap_or(due);
                }
            }
        }
        if (throttled || quiet) && !done {
            // 节流拍到此为止：动画态已推进（Spring 积分已步；QuadOut 纯
            // 时间函数无态可推），本拍不落画——ox 镜像与引擎同留在上次
            // 落画位（镜像 = 屏上真相——吸附途中抓回的跟手基准不漂），
            // 落画推迟到下一个开窗拍，轨迹零丢失。
            return true;
        }
        self.apply_ox(ui, v);
        self.snap_paint_ns = Some(now_ns);
        true
    }

    // —— 私面 ——

    /// 页 p 的静止 ox（页带左起 base：页 0 → 0，页 p → -p×页宽）。
    fn page_ofs(&self, p: u8) -> i32 {
        -u32_sat_i32(self.vp_w.saturating_mul(u32::from(p)))
    }

    /// 下一页（末页饱和）。
    fn next_page(&self) -> u8 {
        self.page.saturating_add(1).min(self.page_count - 1)
    }

    /// offset 直写 + 镜像同步（track 死亡（app 误 remove）→ 静默拒：
    /// set_props 同族防御面——后续 Msg 全 no-op，不 panic）。
    fn apply_ox<const N: usize>(&mut self, ui: &mut Ui<N>, ox: i32) {
        if ui.set_offset(self.track, ox, 0).is_ok() {
            self.ox = ox;
        }
    }

    /// 吸附启动：页即时裁定（page()/圆点不等动画——「on_msg 返 true 时
    /// pager 直摆」）；零位移免动画直接落位。档位选择（[`SnapMode`]）：
    /// 默认 QuadOut（velocity 不参与——历史行为零变化）；VelocitySpring
    /// 且松手速度非零 → SpringProp 以松手速度入参（重定目标/抓回中断
    /// 由位置-速度续接天然承接）。
    fn begin_snap<const N: usize>(&mut self, ui: &mut Ui<N>, target_page: u8, vx: i32) {
        // 节流窗锚复位（新吸附起拍帧立即落画——松手瞬间跟手末帧到吸附
        // 首帧的无缝衔接优先于节流；此后才进 30Hz 窗节奏）。
        self.snap_paint_ns = None;
        self.page = target_page;
        self.update_dots(ui);
        let to = self.page_ofs(target_page);
        self.snap_wake_ns = 0;
        let budget = ui.motion_budget();
        if self.ox == to || !budget.enabled {
            self.snap = None;
            if self.ox != to {
                self.apply_ox(ui, to);
            }
            return;
        }
        self.snap = Some(match self.snap_mode {
            SnapMode::QuadOut => Snap::QuadOut { from: self.ox, to, start_ns: None, dur_ns: 0 },
            SnapMode::VelocitySpring if vx != 0 && budget.springs => {
                // Smooth 的临界角频率为 12/s。仅承接朝向目标的速度，且不超过 ω×距离；
                // 屏幕边缘反向甩动时从静止回弹，不把反向动量继续送到屏外。
                let bound = to.saturating_sub(self.ox).saturating_mul(12);
                let velocity = vx.clamp(bound.min(0), bound.max(0));
                let mut prop = SpringProp::new(self.track, AnimProp::OffsetX, self.ox, to, velocity, SpringPreset::Smooth);
                prop.tighten(budget);
                Snap::Spring { prop }
            }
            SnapMode::VelocitySpring => {
                Snap::QuadOut { from: self.ox, to, start_ns: None, dur_ns: 0 } // 零速回落
            }
        });
    }

    /// 圆点直摆（paint-only props 变更——measured==0 面；死点静默跳过）。
    fn update_dots<const N: usize>(&mut self, ui: &mut Ui<N>) {
        for i in 0..self.page_count as usize {
            let Some(d) = self.dots[i] else { continue };
            let bg = if i == self.page as usize { DOT_ON } else { DOT_OFF };
            let wanted = Props::Rect(RectProps { bg, w: Some(DOT_SIZE), h: None, radius: DOT_RADIUS });
            let Ok(index) = ui.slot_of(d) else { continue };
            if ui.nodes[index].as_ref().is_some_and(|n| n.props != wanted) {
                let _ = ui.set_props(d, wanted);
            }
        }
    }

    /// 页域判定：点在全页带内（x ∈ [base, base+n×页宽)、y ∈ track 纵界
    /// ——base 由 bounds.x − ox 镜像重建，snap 途中亦准；含越界橡皮筋
    /// 区（宽取全页带非 viewport））。
    fn in_page_strip<const N: usize>(&self, ui: &Ui<N>, x: u32, y: u32) -> bool {
        let Ok(b) = ui.bounds(self.track) else { return false };
        let base = b.x as i64 - self.ox as i64;
        let px = x as i64;
        let py = y as i64;
        let ins = ui.insets();
        let (w, h) = ui.viewport();
        x >= ins.left && x - ins.left < w
            && y >= ins.top && y - ins.top < h
            && px >= base
            && px < base + (self.page_count as i64) * (self.vp_w as i64)
            && py >= b.y as i64
            && py < b.y as i64 + b.h.max(0) as i64
    }
}

/// 翻页位移阈：40% 页宽（i32 整数——`w*2/5`，严格 > 判定在上文）。
fn flip_threshold(vp_w: u32) -> i32 {
    (u64::from(vp_w) * 2 / 5) as i32
}

/// wire u32 → i32 饱和（§0 坐标铁律——同 `hit::u32_to_i32_sat` 口径，
/// app 侧模块自带防跨模块私有依赖）。
fn u32_sat_i32(v: u32) -> i32 {
    if v > i32::MAX as u32 {
        i32::MAX
    } else {
        v as i32
    }
}
