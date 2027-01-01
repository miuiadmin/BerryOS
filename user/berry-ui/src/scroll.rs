//! 纵向滚动控制器（Scroll 版 SwipePager，刀 UI 第十九/二十轮落地）。
//!
//! 挂在一个 [`ViewKind::Scroll`] 节点下：Scroll 自身盒高 = 视口（`ScrollProps.content_height`
//! 在本引擎里就是 Scroll 的测量高，子溢出由 paint/hit 裁剪罩住——见 tests/scroll_hit.rs），
//! 内容是一个子 Col。**跟手与惯性都走内容节点的 paint 偏移**（[`Ui::set_offset`] /
//! 弹簧 `OffsetY`）——Transform 型不重排，每帧零重布局；命中面按 ox/oy 平移（hit.rs），
//! 所以视觉与命中一致。`ScrollProps.offset_y` 保持 0（声明式静态偏移与控制器混用由调用方
//! 自负）。
//!
//! 手感参数（对标 iOS UIScrollView 的 deceleration 正常档，偏"稳"）：释放速度低于
//! [`FLING_MIN_PX_S`] 不起惯性；目标 = 按指数衰减时间常数 [`FLING_TAU_MS`] 投影行程，
//! 夹到 `[0, max_offset]`；弹簧保留释放速度起跑（无跳变）。新触摸 / 显式 `scroll_by` /
//! `scroll_to` 都会停下惯性（iOS 同）。
//!
//! 用法：`attach` → 往 `content()` 里装行 → `sync_bounds` → 每帧 `tick`；`on_msg` 接
//! `Msg::Drag*`（按下点在内容子树内即接管）。

use crate::anim::{Anim, AnimProp, Easing, SpringPreset, SpringProp};
use crate::desc::{ColProps, Msg, NodeId, Props, RectProps, RowProps, ScrollProps, ViewKind, ViewSpec};
use crate::layout::CrossAlign;
use crate::Ui;
use crate::UiError;

/// 释放速度（px/s）低于此不起惯性。
pub const FLING_MIN_PX_S: i32 = 120;
/// 惯性投影时间常数（ms）：行程 ≈ v × τ。
/// 无弹簧档下惯性/回弹降级补间的时长（3τ / 240ms）。
pub const FLING_TWEEN_NS: u64 = FLING_TAU_MS as u64 * 3 * 1_000_000;
pub const BACK_TWEEN_NS: u64 = 240 * 1_000_000;
pub const FLING_TAU_MS: i32 = 250;
/// 边缘回弹阻力（‰）：拖过边界的位移按此比例跟手（500 = 一半），松手弹回边界。
pub const OVERSCROLL_RESISTANCE_PERMILLE: i32 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollAxis {
    Vertical,
    Horizontal,
}

pub struct ScrollController {
    frame: NodeId,
    scroll: NodeId,
    content: NodeId,
    axis: ScrollAxis,
    /// 视口沿滚动轴的长度（Vertical = 高，Horizontal = 宽）。
    viewport_len: i32,
    /// 逻辑偏移（始终夹在 [0, max_offset]）。
    offset: i32,
    /// 未夹的拖拽/弹簧偏移（回弹时越界）；非回弹态与 offset 相同。
    raw: i32,
    max_offset: i32,
    /// 上一采样点沿滚动轴的坐标。
    last: Option<i32>,
    /// 当前拖拽流的起始命中节点。referee 的 DragMove/DragEnd/Cancel 必须回到同一节点；
    /// 否则嵌套列表/多指交错会把另一条手势串进本列表。
    gesture_node: Option<NodeId>,
    flinging: bool,
}
/// 回弹阻尼：越界部分按比例收缩。
fn rubber(raw: i32, max: i32) -> i32 {
    if raw < 0 {
        (raw as i64 * OVERSCROLL_RESISTANCE_PERMILLE as i64 / 1000) as i32
    } else if raw > max {
        max + ((raw - max) as i64 * OVERSCROLL_RESISTANCE_PERMILLE as i64 / 1000) as i32
    } else {
        raw
    }
}

/// `rubber` 的逆映射：把视觉位置还原成会呈现到该位置的 raw（越界段 ×2）。
fn unrubber(visual: i32, max: i32) -> i32 {
    if visual < 0 {
        (visual as i64 * 1000 / OVERSCROLL_RESISTANCE_PERMILLE as i64) as i32
    } else if visual > max {
        (max as i64 + (visual - max) as i64 * 1000 / OVERSCROLL_RESISTANCE_PERMILLE as i64) as i32
    } else {
        visual
    }
}

impl ScrollController {
    /// 在 `parent` 下挂一个视口高 `viewport_h` 的纵向 Scroll + 内容 Col。
    pub fn attach<const N: usize>(
        ui: &mut Ui<N>,
        parent: NodeId,
        viewport_h: u32,
    ) -> Result<Self, UiError> {
        Self::attach_axis(ui, parent, viewport_h, ScrollAxis::Vertical)
    }
    /// 按轴挂：横向 = 框架定宽 + 内容 Row，沿 OffsetX 滚动。
    pub fn attach_axis<const N: usize>(
        ui: &mut Ui<N>,
        parent: NodeId,
        viewport_len: u32,
        axis: ScrollAxis,
    ) -> Result<Self, UiError> {
        if viewport_len == 0 {
            return Err(UiError::NodeBad);
        }
        // Scroll/List 是"随父填充"的容器——视口高由父分配决定（`ScrollProps.content_height` 只是
        // 测量回退值，不是盒高）。要固定视口就给它套一个定高 Col 当框架。
        let (fw, fh) = match axis {
            ScrollAxis::Vertical => (None, Some(viewport_len)),
            ScrollAxis::Horizontal => (Some(viewport_len), None),
        };
        let frame = ui.add(
            parent,
            ViewSpec {
                kind: ViewKind::Col,
                key: 0,
                props: Props::Col(ColProps { gap: 0, w: fw, h: fh, cross: CrossAlign::Stretch }),
            },
        )?;
        let scroll = ui.add(
            frame,
            ViewSpec {
                kind: ViewKind::Scroll,
                key: 0,
                // `content_height` 是 Scroll 的测量高：横向时也用它定视口高（框架只定宽）；给 0 会把
                // 子 Row 的测量约束成 0 高（首跑实测盒高 0），所以两轴都用 viewport_len 起步。
                props: Props::Scroll(ScrollProps { content_height: viewport_len, offset_y: 0 }),
            },
        )?;
        let content = match axis {
            ScrollAxis::Vertical => ui.add(
                scroll,
                ViewSpec {
                    kind: ViewKind::Col,
                    key: 0,
                    props: Props::Col(ColProps { gap: 0, w: None, h: None, cross: CrossAlign::Stretch }),
                },
            )?,
            ScrollAxis::Horizontal => ui.add(
                scroll,
                ViewSpec {
                    kind: ViewKind::Row,
                    key: 0,
                    props: Props::Row(RowProps { gap: 0, w: None, h: None, cross: CrossAlign::Stretch }),
                },
            )?,
        };
        Ok(Self {
            frame,
            scroll,
            content,
            axis,
            viewport_len: viewport_len as i32,
            offset: 0,
            raw: 0,
            max_offset: 0,
            last: None,
            gesture_node: None,
            flinging: false,
        })
    }
    pub fn axis(&self) -> ScrollAxis {
        self.axis
    }
    fn prop(&self) -> AnimProp {
        match self.axis {
            ScrollAxis::Vertical => AnimProp::OffsetY,
            ScrollAxis::Horizontal => AnimProp::OffsetX,
        }
    }
    /// 内容沿轴的长度：取盒与直接子项延展的较大者——横向时内容 Row 的盒被 Scroll 夹到视口宽，
    /// 格却排到更远（首跑实测：盒 100、第三格 x=200），只看盒会把边界算成 0。
    fn content_len<const N: usize>(&self, ui: &Ui<N>) -> Result<i32, UiError> {
        let b = ui.bounds(self.content)?;
        let (ew, eh) = ui.content_extent(self.content)?;
        Ok(match self.axis {
            ScrollAxis::Vertical => b.h.max(eh),
            ScrollAxis::Horizontal => b.w.max(ew),
        })
    }
    /// 此刻写到内容上的沿轴偏移（含回弹越界）。
    fn paint_axis_offset<const N: usize>(&self, ui: &Ui<N>) -> Result<i32, UiError> {
        let (ox, oy) = ui.paint_offset(self.content)?;
        Ok(match self.axis {
            ScrollAxis::Vertical => -oy,
            ScrollAxis::Horizontal => -ox,
        })
    }
    /// 定高/定宽框架（视口的直接父）——需要把它当布局子项引用时用。
    pub fn frame(&self) -> NodeId {
        self.frame
    }
    pub fn scroll(&self) -> NodeId {
        self.scroll
    }
    /// 内容容器——行节点加到这里。
    pub fn content(&self) -> NodeId {
        self.content
    }
    pub fn offset(&self) -> i32 {
        self.offset
    }
    /// 此刻写到内容上的视觉偏移（含回弹越界）。
    pub fn visual_offset(&self) -> i32 {
        rubber(self.raw, self.max_offset)
    }
    /// 未夹偏移（回弹越界时超出 [0, max]；应用画越界指示器/发光时用）。
    pub fn raw_offset(&self) -> i32 {
        self.raw
    }
    /// 是否在顶（逻辑偏移 0 且无向上惯性）——下拉刷新仲裁用：在顶才把纵拖交给 Refresh。
    /// 静止在顶：raw 恰 0 且不在惯性中。下拉中/按住越界段（原地停住后 raw<0）、刚起步的惯性都不算
    /// ——pager/Refresh 用它裁决新手势的路由，必须看"此刻是否真的停在顶"。
    pub fn at_top(&self) -> bool {
        self.raw == 0 && !self.flinging
    }
    /// 此刻是否处于回弹越界（拖过边界或弹回途中）。
    pub fn overscrolled(&self) -> bool {
        self.raw < 0 || self.raw > self.max_offset
    }
    pub fn max_offset(&self) -> i32 {
        self.max_offset
    }
    pub fn flinging(&self) -> bool {
        self.flinging
    }
    /// 内容装好/变动后调用：按 Scroll 实际盒高（父可能改写视口）与内容实际高重算边界并夹住
    /// 当前偏移（会触发一次 layout）。
    pub fn sync_bounds<const N: usize>(&mut self, ui: &mut Ui<N>) -> Result<(), UiError> {
        // 数据集动态变更时，旧 fling/spring 的终点可能已经越过新边界；先撤掉在途运动，
        // 再按新几何夹紧，避免下一帧 tick 又从旧动画把 raw 拉回已删除内容区。
        ui.cancel_motion_of(self.content, self.prop());
        self.flinging = false;
        ui.layout();
        let sb = ui.bounds(self.scroll)?;
        self.viewport_len = match self.axis {
            ScrollAxis::Vertical => sb.h,
            ScrollAxis::Horizontal => sb.w,
        };
        let len = self.content_len(ui)?;
        self.max_offset = (len - self.viewport_len).max(0);
        self.offset = self.offset.clamp(0, self.max_offset);
        self.raw = self.offset;
        self.apply(ui)
    }
    fn apply<const N: usize>(&self, ui: &mut Ui<N>) -> Result<(), UiError> {
        let v = -self.visual_offset();
        match self.axis {
            ScrollAxis::Vertical => ui.set_offset(self.content, 0, v),
            ScrollAxis::Horizontal => ui.set_offset(self.content, v, 0),
        }
    }
    /// 相对滚动（停惯性）。
    pub fn scroll_by<const N: usize>(&mut self, ui: &mut Ui<N>, delta: i32) -> Result<(), UiError> {
        self.stop_fling(ui)?;
        self.offset = self.offset.saturating_add(delta).clamp(0, self.max_offset);
        self.raw = self.offset;
        self.apply(ui)
    }
    /// 绝对滚动（停惯性）。
    pub fn scroll_to<const N: usize>(&mut self, ui: &mut Ui<N>, offset: i32) -> Result<(), UiError> {
        self.stop_fling(ui)?;
        self.offset = offset.clamp(0, self.max_offset);
        self.raw = self.offset;
        self.apply(ui)
    }
    /// 以释放速度起惯性；速度太小或已在边界返回 false。
    pub fn fling_from<const N: usize>(
        &mut self,
        ui: &mut Ui<N>,
        v_px_s: i32,
    ) -> Result<bool, UiError> {
        if v_px_s.abs() < FLING_MIN_PX_S || self.max_offset == 0 {
            return Ok(false);
        }
        // 手指向下（y 增大）→ 内容上移 → offset 减小（scroll_by 用 old - position）。
        let travel = (v_px_s as i64 * FLING_TAU_MS as i64 / 1000) as i32;
        let target = self.offset.saturating_sub(travel).clamp(0, self.max_offset);
        if target == self.offset {
            return Ok(false);
        }
        // 轴偏移 = -offset；offset' = -v ⇒ 轴偏移' = +v：弹簧初速直接用释放速度。
        if ui.motion_budget().springs {
            let sp = SpringProp::new(self.content, self.prop(), -self.offset, -target, v_px_s, SpringPreset::Smooth);
            if ui.spring_replace(sp).is_err() {
                // 动效表满（低档设备 max_active 收紧时快速滑动撞上）→ 直切到目标：比"甩了没反应"
                // （内容卡在起点）好——与 E1InstantCut 档同语义。flinging 不置（已到位）。
                return self.fling_cut_to(ui, target);
            }
        } else {
            // 无弹簧档：降级为补间而不是瞬移——弹簧在该档会被 tighten 到 0。
            // 一次几百像素的跳变比短补间更伤眼。时长按 3τ（750ms），QuadOut。
            // 时长显式按该档 transition_cap 夹（anim_replace 内部也会夹；显式写出让读码者一眼看到帽）。
            let dur_ns = FLING_TWEEN_NS.min(ui.motion_budget().transition_cap_ns);
            if ui.anim_replace(Anim {
                node: self.content,
                prop: self.prop(),
                from: -self.offset,
                to: -target,
                start_ns: ui.now_ns(),
                dur_ns,
                easing: Easing::QuadOut,
            }).is_err() {
                return self.fling_cut_to(ui, target);
            }
        }
        self.flinging = true;
        Ok(true)
    }
    /// 甩动被拒（动效表满）时的直切：offset 直接到目标、paint 跟上、`flinging=false`。
    /// `Ok(true)` 告诉调用方"甩动已处理"（不是没接管）。
    fn fling_cut_to<const N: usize>(&mut self, ui: &mut Ui<N>, target: i32) -> Result<bool, UiError> {
        self.offset = target;
        self.raw = target;
        self.flinging = false;
        self.apply(ui)?;
        Ok(true)
    }

    /// 从回弹越界弹回边界（松手时调用；速度减半带一点"甩"感）。返回是否起了弹回。
    pub fn spring_back<const N: usize>(
        &mut self,
        ui: &mut Ui<N>,
        v_px_s: i32,
    ) -> Result<bool, UiError> {
        if !self.overscrolled() {
            return Ok(false);
        }
        let from = -self.visual_offset();
        let to = -self.offset;
        // 动效表满（低档 max_active 收紧）→ 直切回边界：越界回弹被拒时内容若停在越界位置会
        // 露出空白——比甩动卡住更糟。直切后 raw 回 offset、flinging 不置。
        if ui.motion_budget().springs {
            let sp = SpringProp::new(self.content, self.prop(), from, to, v_px_s / 2, SpringPreset::Smooth);
            if ui.spring_replace(sp).is_err() {
                return self.back_cut_to(ui);
            }
        } else {
            let dur_ns = BACK_TWEEN_NS.min(ui.motion_budget().transition_cap_ns);
            if ui.anim_replace(Anim {
                node: self.content,
                prop: self.prop(),
                from,
                to,
                start_ns: ui.now_ns(),
                dur_ns,
                easing: Easing::QuadOut,
            }).is_err() {
                return self.back_cut_to(ui);
            }
        }
        self.flinging = true;
        Ok(true)
    }
    /// 越界回弹被拒时的直切：raw 回到 offset（已夹在边界）、paint 跟上、flinging 不置。
    fn back_cut_to<const N: usize>(&mut self, ui: &mut Ui<N>) -> Result<bool, UiError> {
        self.raw = self.offset;
        self.flinging = false;
        self.apply(ui)?;
        Ok(true)
    }
    /// 停下惯性：以弹簧此刻写到的那一格为准对齐 offset，撤弹簧。
    /// 停惯性并**原地停住**：视觉位置不变（越界回弹途中被抓住不跳变——iOS 手感），raw 取 rubber
    /// 的逆映射；回弹留给松手（DragEnd）或抬手（Release）/ 取消（Cancel）。
    pub fn stop_fling<const N: usize>(&mut self, ui: &mut Ui<N>) -> Result<(), UiError> {
        if !self.flinging {
            return Ok(());
        }
        let cur = self.paint_axis_offset(ui)?;
        ui.cancel_motion_of(self.content, self.prop());
        self.raw = unrubber(cur, self.max_offset);
        self.offset = cur.clamp(0, self.max_offset);
        self.flinging = false;
        self.apply(ui)
    }
    /// 每帧调用：惯性中把弹簧写到的偏移读回 `offset`；弹簧结束即停。返回此刻是否仍在惯性。
    pub fn tick<const N: usize>(&mut self, ui: &mut Ui<N>) -> Result<bool, UiError> {
        if !self.flinging {
            return Ok(false);
        }
        self.raw = self.paint_axis_offset(ui)?;
        self.offset = self.raw.clamp(0, self.max_offset);
        if !ui.motion_active_on(self.content, self.prop()) {
            self.flinging = false;
            self.raw = self.offset;
            self.apply(ui)?;
        }
        Ok(self.flinging)
    }
    /// 接管内容子树内、与滚动轴一致的拖拽：跟手；释放起惯性（越界先回弹）；惯性/回弹中再按即停。
    /// 返回是否已处理。
    pub fn on_msg<const N: usize>(&mut self, ui: &mut Ui<N>, msg: &Msg) -> Result<bool, UiError> {
        // 任何落在列表里的触摸都先停掉惯性（iOS 同：点一下就停下列车的减速），不论随后拖拽锁哪个轴
        // ——pager 接管横拖期间列表不该继续滑。不消费 Press（行的点击照常）。
        match msg {
            // 按下：停惯性、原地停住（越界段像 iOS 一样被手指"按住"），抬手才回弹。
            Msg::Press { node, .. } => {
                if self.flinging && ui.is_within(*node, self.scroll) {
                    self.stop_fling(ui)?;
                }
                return Ok(false);
            }
            // 抬手（没拖起来）：按住期间的越界段此刻回弹。
            Msg::Release { node, .. } => {
                if !self.flinging && self.last.is_none() && ui.is_within(*node, self.scroll) && self.overscrolled() {
                    self.spring_back(ui, 0)?;
                    return Ok(true);
                }
                return Ok(false);
            }
            // 取消（referee 判系统手势/多指等）：清追踪、越界段回弹——不能把内容卡在橡皮筋位置。
            Msg::Cancel { node } => {
                if self.gesture_node != Some(*node) || self.last.is_none() {
                    return Ok(false);
                }
                self.last = None;
                self.gesture_node = None;
                if self.overscrolled() {
                    self.spring_back(ui, 0)?;
                }
                return Ok(true);
            }
            _ => {}
        }
        let (node, coord, v_axis, is_end) = match msg {
            Msg::DragStart { node, axis, x, y, .. } => {
                if let Some(owner) = self.gesture_node {
                    if owner != *node {
                        return Ok(false);
                    }
                }
                let want = match self.axis {
                    ScrollAxis::Vertical => crate::desc::Axis::Y,
                    ScrollAxis::Horizontal => crate::desc::Axis::X,
                };
                let inside = ui.is_within(*node, self.scroll);
                if inside && self.flinging {
                    self.stop_fling(ui)?; // 另一轴的拖拽也要停惯性，再让给父容器
                }
                // 只接管与滚动轴一致的拖拽（referee 已锁轴）；另一轴留给父容器（如 SwipePager）。
                if *axis != want || !inside {
                    return Ok(false);
                }
                let c = match self.axis {
                    ScrollAxis::Vertical => *y,
                    ScrollAxis::Horizontal => *x,
                };
                (*node, crate::hit::u32_to_i32_sat(c), 0, false)
            }
            Msg::DragMove { node, x, y, .. } => {
                if self.last.is_none() || self.gesture_node != Some(*node) {
                    return Ok(false);
                }
                let c = match self.axis {
                    ScrollAxis::Vertical => *y,
                    ScrollAxis::Horizontal => *x,
                };
                (*node, crate::hit::u32_to_i32_sat(c), 0, false)
            }
            Msg::DragEnd { node, vx, vy, .. } => {
                if self.last.is_none() || self.gesture_node != Some(*node) {
                    return Ok(false);
                }
                let v = match self.axis {
                    ScrollAxis::Vertical => *vy,
                    ScrollAxis::Horizontal => *vx,
                };
                (*node, 0, v, true)
            }
            _ => return Ok(false),
        };
        if is_end {
            self.last = None;
            self.gesture_node = None;
            if !self.spring_back(ui, v_axis)? {
                self.fling_from(ui, v_axis)?;
            }
            return Ok(true);
        }
        if let Some(old) = self.last {
            // 跟手走未夹的 raw：越过边界按阻力回弹（rubber-band）。
            if self.flinging {
                self.stop_fling(ui)?;
            }
            let delta = old.saturating_sub(coord);
            self.raw = self.raw.saturating_add(delta);
            self.offset = self.raw.clamp(0, self.max_offset);
            self.apply(ui)?;
        } else {
            self.stop_fling(ui)?; // DragStart 落在惯性/回弹中：先停
            self.gesture_node = Some(node);
        }
        self.last = Some(coord);
        Ok(true)
    }
}

/// 滚动条指示器厚度（px）。
pub const SCROLL_INDICATOR_THICKNESS: i32 = 3;
/// 拇指最短长度（px）。
pub const SCROLL_INDICATOR_MIN_THUMB: i32 = 24;
/// 隐藏动画时长（ns）：淡出。
pub const SCROLL_INDICATOR_HIDE_NS: u64 = 240_000_000;

/// 滚动条指示器（Scroll 的第二个子节点，叠在内容之上）：滚动时拇指随 offset 跟手，静止后
/// 淡出（`AnimProp::Opacity` 255→0，240ms QuadOut；触摸/滚动时立即回到不透明）。命中透明，
/// 不拦按压。
#[derive(Debug, Clone, Copy)]
pub struct ScrollIndicator {
    thumb: NodeId,
    track_len: i32,
    thumb_len: i32,
    shown: bool,
}

impl ScrollIndicator {
    /// 挂到 `sc` 的 Scroll 上（在 `sync_bounds` 之后调用一次）。`color` 为拇指色。
    pub fn attach<const N: usize>(
        ui: &mut Ui<N>,
        sc: &ScrollController,
        color: berry_gfx::cmd::Color,
    ) -> Result<Self, UiError> {
        let sb = ui.bounds(sc.scroll())?;
        let track_len = match sc.axis {
            ScrollAxis::Vertical => sb.h,
            ScrollAxis::Horizontal => sb.w,
        };
        let (w, h) = match sc.axis {
            ScrollAxis::Vertical => (SCROLL_INDICATOR_THICKNESS as u32, SCROLL_INDICATOR_MIN_THUMB as u32),
            ScrollAxis::Horizontal => (SCROLL_INDICATOR_MIN_THUMB as u32, SCROLL_INDICATOR_THICKNESS as u32),
        };
        let thumb = ui.add(
            sc.scroll(),
            ViewSpec {
                kind: ViewKind::Rect,
                key: 0,
                props: Props::Rect(RectProps { bg: color, w: Some(w), h: Some(h), radius: 1 }),
            },
        )?;
        ui.set_hit_transparent(thumb, true)?;
        let mut ind = Self { thumb, track_len, thumb_len: SCROLL_INDICATOR_MIN_THUMB, shown: false };
        ind.remeasure(sc);
        ui.set_opacity(thumb, 0)?; // 起始完全透明
        ind.place(ui, sc, ind.thumb_pos(sc))?;
        Ok(ind)
    }
    pub fn thumb(&self) -> NodeId {
        self.thumb
    }
    /// 拇指长 = 轨道² / 内容长（夹 [MIN, 轨道]）。
    fn remeasure(&mut self, sc: &ScrollController) {
        let content = sc.max_offset() + self.track_len.max(0);
        let t = if content <= 0 {
            self.track_len
        } else {
            (self.track_len as i64 * self.track_len as i64 / content as i64) as i32
        };
        self.thumb_len = t.max(SCROLL_INDICATOR_MIN_THUMB).min(self.track_len);
    }
    /// 把拇指摆到沿轴 `pos`（另一轴贴边内缩 1px）。
    fn place<const N: usize>(&self, ui: &mut Ui<N>, sc: &ScrollController, pos: i32) -> Result<(), UiError> {
        let sb = ui.bounds(sc.scroll())?;
        let (ox, oy) = match sc.axis {
            ScrollAxis::Vertical => (sb.w - SCROLL_INDICATOR_THICKNESS - 1, pos),
            ScrollAxis::Horizontal => (pos, sb.h - SCROLL_INDICATOR_THICKNESS - 1),
        };
        ui.set_offset(self.thumb, ox, oy)
    }
    /// 拇指沿轴位置 = offset / max × (轨道 − 拇指)。
    fn thumb_pos(&self, sc: &ScrollController) -> i32 {
        let max = sc.max_offset();
        if max <= 0 {
            return 0;
        }
        let travel = self.track_len - self.thumb_len;
        (sc.offset() as i64 * travel as i64 / max as i64) as i32
    }
    /// 每帧调用：`visible=true` 时拇指立即不透明并跟手；`false` 时淡出（一次动画，重复调用
    /// 不重启）。内容不超过视口时什么都不画。
    pub fn update<const N: usize>(
        &mut self,
        ui: &mut Ui<N>,
        sc: &ScrollController,
        visible: bool,
        now_ns: u64,
    ) -> Result<(), UiError> {
        if sc.max_offset() == 0 {
            // 内容从可滚动动态收缩到适配视口时，旧的 thumb 不能留在画面上：取消淡出/跟手动画，
            // 立即清零透明度并重置 shown，否则列表已不可滚动但滚动条仍残留。
            if self.shown || ui.opacity(self.thumb) != 0 {
                ui.cancel_motion_of(self.thumb, AnimProp::Opacity);
                ui.set_opacity(self.thumb, 0)?;
                self.shown = false;
            }
            return Ok(());
        }
        if visible {
            if !self.shown {
                ui.cancel_motion_of(self.thumb, AnimProp::Opacity);
                ui.set_opacity(self.thumb, 255)?;
                self.shown = true;
            }
            self.remeasure(sc);
            return self.place(ui, sc, self.thumb_pos(sc));
        }
        if self.shown {
            self.shown = false;
            // 淡出被拒（动效表满）→ 立即隐藏：shown 已置 false，若 opacity 留在 255 指示器
            // 会永久停在屏上（后续 update 不再碰它）。
            if ui.anim_replace(Anim {
                node: self.thumb,
                prop: AnimProp::Opacity,
                from: 255,
                to: 0,
                start_ns: now_ns,
                dur_ns: SCROLL_INDICATOR_HIDE_NS,
                easing: Easing::QuadOut,
            }).is_err() {
                ui.cancel_motion_of(self.thumb, AnimProp::Opacity);
                ui.set_opacity(self.thumb, 0)?;
            }
        }
        Ok(())
    }
    /// 此刻是否处于显示态（滑出动画途中算隐藏）。
    pub fn shown(&self) -> bool {
        self.shown
    }
    /// 测试读面：拇指长。
    pub fn thumb_len(&self) -> i32 {
        self.thumb_len
    }
}

/// 可滚动列表 + 下拉刷新（iOS 式：**列表独占拖拽**，Refresh 只是列表在顶越界拉出量的视图）。
/// 首版在 DragStart 时按 `at_top()` 把整次拖拽交给 [`pattern::Refresh`]——在顶手指上滑会被
/// Refresh 吞掉（列表不滚），与 iOS 不符。现在：Drag* 全部由 [`ScrollController`] 处理（回弹
/// 让 raw 在顶越界为负）；每次 DragMove 把 `pull = max(0, -raw)` 镜像成 Refresh 的合成拖动
/// （指示器随拉出量露出）；DragEnd 同时交给两者——Refresh 按自己的阈值/速度判定触发。任何
/// 落在列表里的按下先经过列表（停惯性），不被消费。
pub struct PullToScroll {
    pub refresh: crate::pattern::Refresh,
    pub scroll: ScrollController,
    /// 本次拖拽起点（镜像 Refresh 的 y0）。
    y0: u32,
}

impl PullToScroll {
    pub fn attach<const N: usize>(
        ui: &mut Ui<N>,
        parent: NodeId,
        viewport_h: u32,
        t: &crate::theme::Tokens,
        on_refresh: u32,
    ) -> Result<Self, UiError> {
        let refresh = crate::pattern::Refresh::attach(ui, parent, t, on_refresh)?;
        let scroll = ScrollController::attach(ui, refresh.content, viewport_h)?;
        Ok(Self { refresh, scroll, y0: 0 })
    }
    /// 行节点加到这里。
    pub fn content(&self) -> NodeId {
        self.scroll.content()
    }
    /// 把列表在顶的越界拉出量镜像给 Refresh（它的指示器/阈值逻辑照常工作）。
    fn mirror_pull<const N: usize>(&mut self, ui: &mut Ui<N>) -> Result<(), UiError> {
        // 用阻尼后的**视觉**越界量：内容只被拉动了一半（回弹阻力），指示器要与内容同步。
        let pull = (-self.scroll.visual_offset()).max(0);
        if pull <= 0 {
            return Ok(());
        }
        let m = Msg::DragMove { node: self.scroll.scroll(), x: 0, y: self.y0.saturating_add(pull as u32), resampled: false };
        let _ = self.refresh.on_msg(ui, &m);
        Ok(())
    }
    /// 列表处理一切拖拽；Refresh 只接收镜像的拉出量与 DragEnd。返回是否有人处理（Refresh 的
    /// DragEnd 返回"是否触发"，也算处理）。
    pub fn on_msg<const N: usize>(&mut self, ui: &mut Ui<N>, msg: &Msg) -> Result<bool, UiError> {
        match msg {
            Msg::Press { .. } => {
                let _ = self.scroll.on_msg(ui, msg)?; // 只停惯性（原地按住），不消费
                Ok(false)
            }
            // 抬手必须转发：Press 把越界回弹按住在原地后，是 Release 让列表把越界段弹回去——
            // 不转发 = 点按一次内容就永远卡在橡皮筋位置。
            Msg::Release { .. } => self.scroll.on_msg(ui, msg),
            Msg::DragStart { axis, y, .. } => {
                if *axis != crate::desc::Axis::Y {
                    return Ok(false);
                }
                // ScrollController 是拖拽 owner 的裁决源；只有它真正接管，Refresh 才能建立
                // pulling/y0。foreign DragStart 不得污染 Refresh 的状态。
                let took = self.scroll.on_msg(ui, msg)?;
                if took {
                    self.y0 = *y;
                    let _ = self.refresh.on_msg(ui, msg);
                }
                Ok(took)
            }
            Msg::DragMove { .. } => {
                let took = self.scroll.on_msg(ui, msg)?;
                if took {
                    self.mirror_pull(ui)?;
                }
                Ok(took)
            }
            Msg::DragEnd { .. } => {
                let took = self.scroll.on_msg(ui, msg)?;
                if !took {
                    return Ok(false);
                }
                self.mirror_pull(ui)?;
                let fired = self.refresh.on_msg(ui, msg);
                Ok(fired || took)
            }
            Msg::Cancel { .. } => {
                let took = self.scroll.on_msg(ui, msg)?;
                if took {
                    let _ = self.refresh.on_msg(ui, msg);
                }
                Ok(took)
            }
            _ => Ok(false),
        }
    }
    /// 每帧：惯性跟随。返回列表是否仍在惯性中。
    pub fn tick<const N: usize>(&mut self, ui: &mut Ui<N>) -> Result<bool, UiError> {
        self.scroll.tick(ui)
    }
    /// 刷新完结（宿主拉取完成后调）。
    pub fn settle<const N: usize>(&mut self, ui: &mut Ui<N>) {
        self.refresh.settle(ui)
    }
}
