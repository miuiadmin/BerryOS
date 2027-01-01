//! 可用分区是运行期环境值，不进 AST 或协议。特征由宿主显式供应，不能从宽高比猜折痕。

use core::cmp::Reverse;

use crate::damage::{i64_to_i32_sat, u32_to_i32_sat, RectI, RECTI_ZERO};
use crate::desc::{Insets, NodeId, Props, ScrollProps, ViewKind, ViewSpec};
use crate::{Ui, UiError};

/// 当前物理帧像素坐标。折痕沿整条轴分区但不吃像素；有厚度的铰链、
/// 挖孔（含圆角的保守包围盒）、其它遮挡只排除实际矩形，空矩形忽略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayFeature {
    /// 竖折痕，左区到 x 为止，右区从 x 开始。
    FoldX(i32),
    /// 横折痕，上区到 y 为止，下区从 y 开始。
    FoldY(i32),
    Hinge(RectI),
    Cutout(RectI),
    Occlusion(RectI),
}

/// 在所有无障碍矩形中取面积最大者。`At` 优先保留含锚点的矩形；
/// 锚点被遮住或越界则退回最大。并列依次取靠上、靠左、更宽者。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanePreference {
    Largest,
    At { x: i32, y: i32 },
}

/// 固定容量的分区约束，独立于系统栏和 IME。`default()` 为普通矩形屏。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayArea {
    features: [DisplayFeature; Self::MAX_FEATURES],
    len: usize,
    preference: PanePreference,
}

impl Default for DisplayArea {
    fn default() -> Self {
        Self {
            features: [DisplayFeature::Occlusion(RECTI_ZERO); Self::MAX_FEATURES],
            len: 0,
            preference: PanePreference::Largest,
        }
    }
}

impl DisplayArea {
    pub const MAX_FEATURES: usize = 8;

    /// 整批接纳；超过 [`Self::MAX_FEATURES`] 返回 `NodeFull`，绝不静默漏掉遮挡。
    pub fn new(features: &[DisplayFeature], preference: PanePreference) -> Result<Self, UiError> {
        let mut area = Self { len: features.len(), preference, ..Self::default() };
        area.features.get_mut(..area.len).ok_or(UiError::NodeFull)?.copy_from_slice(features);
        Ok(area)
    }

    /// 以旧帧高度为基准顺时针转 90°。矩形/折线转的是边界，锚点转的是像素。
    /// 系统栏和键盘由新方向的 WM 单独给出，绝不把旧键盘转成侧边栏。
    pub fn rotated_cw(mut self, frame_height: u32) -> Self {
        let mirror = |edge: i64| i64_to_i32_sat(i64::from(u32_to_i32_sat(frame_height)) - edge);
        let rotate = |r: RectI| RectI::new(mirror(i64::from(r.y) + i64::from(r.h)), r.x, r.h, r.w);
        use DisplayFeature::*;
        for feature in &mut self.features[..self.len] {
            *feature = match *feature {
                FoldX(x) => FoldY(x),
                FoldY(y) => FoldX(mirror(i64::from(y))),
                Hinge(r) => Hinge(rotate(r)),
                Cutout(r) => Cutout(rotate(r)),
                Occlusion(r) => Occlusion(rotate(r)),
            };
        }
        if let PanePreference::At { x, y } = self.preference {
            self.preference = PanePreference::At { x: mirror(i64::from(y) + 1), y: x };
        }
        self
    }

    /// 在四边内缩后选择单个可用矩形。完全遮挡返回空矩形。不会按输入顺序贪心切边：
    /// 最大矩形的左右界必贴视口或障碍，枚举边界对，再按 y 扫描障碍之间的空隙。
    /// 时间 O(n³)，8 个宿主特征另加 1 条 WM 铰链；仅在环境变化时计算。
    pub fn select(&self, width: u32, height: u32, insets: Insets) -> RectI {
        let safe = insets.content_rect(width, height);
        if safe.is_empty() || (self.len == 0 && insets.hinge.is_none()) {
            return safe;
        }
        // 铰链坐标属于物理帧，不能先减掉安全区再按局部坐标切一次。
        // 与宿主特征统一裁剪、排序和判锚；同一带同时从两个来源上报也只扣一次。
        let mut blocks = [RECTI_ZERO; Self::MAX_FEATURES + 1];
        let mut n = 0;
        if let Some(h) = insets.hinge {
            use berry_guiproto::{fold_posture, FoldPosture};
            match fold_posture(&h) {
                FoldPosture::Closed => return RECTI_ZERO,
                FoldPosture::Flat => {}
                FoldPosture::Half if u32::from(h.x) < width && u32::from(h.y) < height => {
                    let band = if h.vertical_band() {
                        RectI::new(h.x.into(), safe.y, h.w.into(), safe.h)
                    } else {
                        RectI::new(safe.x, h.y.into(), safe.w, h.h.into())
                    };
                    let clipped = band.intersect(&safe);
                    if !clipped.is_empty() { blocks[n] = clipped; n += 1; }
                }
                FoldPosture::Half => {}
            }
        }
        for &feature in &self.features[..self.len] {
            use DisplayFeature::*;
            let block = match feature {
                FoldX(x) if x > safe.x && x < safe.right() => RectI::new(x, safe.y, 0, safe.h),
                FoldY(y) if y > safe.y && y < safe.bottom() => RectI::new(safe.x, y, safe.w, 0),
                FoldX(_) | FoldY(_) => continue,
                Hinge(r) | Cutout(r) | Occlusion(r) => {
                    let clipped = r.intersect(&safe);
                    if clipped.is_empty() {
                        continue;
                    }
                    clipped
                }
            };
            blocks[n] = block;
            n += 1;
        }
        let blocks = &mut blocks[..n];
        blocks.sort_unstable_by_key(|r| r.y);
        let rank = |r: RectI| {
            let anchored = matches!(self.preference, PanePreference::At { x, y } if r.contains(x, y));
            (anchored, r.area(), Reverse(r.y), Reverse(r.x), r.w)
        };
        let mut best = RectI::new(safe.x, safe.y, 0, 0);
        for left in core::iter::once(safe.x).chain(blocks.iter().map(RectI::right)) {
            for right in core::iter::once(safe.right()).chain(blocks.iter().map(|r| r.x)) {
                if left >= right {
                    continue;
                }
                let mut top = safe.y;
                let mut consider = |y, bottom| {
                    if bottom > y {
                        let candidate = RectI::new(left, y, right - left, bottom - y);
                        if rank(candidate) > rank(best) {
                            best = candidate;
                        }
                    }
                };
                for block in blocks.iter() {
                    if block.x < right && block.right() > left {
                        consider(top, block.y);
                        top = top.max(block.bottom());
                    }
                }
                consider(top, safe.bottom());
            }
        }
        best
    }

    pub(crate) fn effective_insets(&self, w: u32, h: u32, system: Insets) -> Insets {
        if self.len == 0 && system.hinge.is_none() {
            return system;
        }
        let r = self.select(w, h, system).to_wire();
        let frame = Insets::ZERO.content_rect(w, h).to_wire();
        Insets {
            left: r.x,
            top: r.y,
            right: frame.w.saturating_sub(r.x).saturating_sub(r.w),
            bottom: frame.h.saturating_sub(r.y).saturating_sub(r.h),
            hinge: system.hinge, // 保留角度供动效读取；四边已经表达了可用分区。
        }
    }
}

/// 显示树重排的单槽备份。调用方按 arena 容量预留，内容只在重建期间有效。
#[derive(Clone, Copy, Default)]
pub struct DisplayTreeSlot {
    node: Option<crate::Node>,
    generation: u16,
    free: u32,
}

impl<const N: usize> Ui<N> {
    /// 视口、分区、系统边距的独立写入戳。只用于比较与上次观测是否相同；
    /// 相同值也表示新确认，但不要求重绘。失败的建树事务恢复原戳。
    pub fn display_updates(&self) -> [u32; 3] { self.display_updates }

    /// 旧坐标系不再有效时撤销指针及按压视觉，不清焦点、输入内容、动画或键盘事件。
    pub fn cancel_display_contacts(&mut self) {
        for i in 0..self.press_map_n {
            let entry = self.press_map[i];
            if entry.active {
                self.press_map[i].active = false;
                self.press_map[i].saved_bg = None;
                self.restore_press_visual(entry.visual, entry.saved_bg);
            }
        }
        self.gesture = crate::hit::Gesture::new();
        self.input_n = 0;
        self.hist_len = [0; crate::INPUT_PTRS];
        self.hist_ptr = [u16::MAX; crate::INPUT_PTRS];
    }

    /// 宿主提供的原始特征和系统边距，不包含选择分区产生的附加内缩。
    pub fn display_constraints(&self) -> (DisplayArea, Insets) {
        (self.display_area, self.system_insets)
    }

    /// 使用调用方的 N 个槽原地替换整棵树，不在栈上创建另一份 Ui。
    /// `build` 只构造布局、交互和显示约束，不执行呈现、系统调用或改变引擎策略。
    /// 成功时旧句柄和手势一并失效；Err 时恢复布局、输入、动画、侧表、分区和脏区。
    /// 帧信用、动效预算、字库和遥测始终属于原 Ui，不参与替换。
    #[inline(never)]
    pub fn try_rebuild_display_tree<T>(
        &mut self,
        backup: &mut [DisplayTreeSlot],
        build: impl FnOnce(&mut Self) -> Result<T, UiError>,
    ) -> Result<T, UiError> {
        let slots = backup.get_mut(..N).ok_or(UiError::NodeFull)?;
        for (i, slot) in slots.iter_mut().enumerate() {
            *slot = DisplayTreeSlot { node: self.nodes[i], generation: self.gens[i], free: self.free_stack[i] };
        }
        let arena = (self.free_count, self.root_slot, self.damage);
        let geometry = (self.vp_w, self.vp_h, self.insets, self.system_insets, self.panel_insets, self.display_area, self.drag_slop_px, self.display_updates, self.topology, self.display_rotation);
        let tables = (self.hit_transparent, self.hit_transparent_n, self.opacity, self.opacity_n,
            self.flex_map, self.flex_map_n, self.paint_scope, self.bleed, self.bleed_n);
        let interaction = self.interaction_state();
        self.reset_arena();
        match build(self) {
            Ok(value) => {
                self.damage.add_full();
                Ok(value)
            }
            Err(err) => {
                // 不让候选树的 press/focus 在复原旧句柄后再写一次。
                self.reset_arena();
                for (i, slot) in slots.iter().enumerate() {
                    self.nodes[i] = slot.node;
                    self.gens[i] = slot.generation;
                    self.free_stack[i] = slot.free;
                }
                (self.free_count, self.root_slot, _) = arena;
                (self.vp_w, self.vp_h, self.insets, self.system_insets, self.panel_insets, self.display_area, self.drag_slop_px, self.display_updates, self.topology, self.display_rotation) = geometry;
                (self.hit_transparent, self.hit_transparent_n, self.opacity, self.opacity_n,
                    self.flex_map, self.flex_map_n, self.paint_scope, self.bleed, self.bleed_n) = tables;
                self.restore_interaction_state(interaction);
                // 恢复交互可能重放按压色或标脏；槽里才是精确的原像。
                for (i, slot) in slots.iter().enumerate() {
                    self.nodes[i] = slot.node;
                }
                self.damage = arena.2;
                Err(err)
            }
        }
    }

    /// 安装当前方向的分区约束。之后 [`Ui::set_insets`] 和 [`Ui::set_viewport`]
    /// 会重新选择；普通 resize 不猜方向，转屏用 [`Ui::rotate_display_cw`] 或重传新约束。
    pub fn set_display_area(&mut self, area: DisplayArea) {
        self.display_updates[1] = self.display_updates[1].wrapping_add(1);
        self.display_area = area;
        self.refresh_display_insets();
    }

    /// 帧和特征一起顺时针转 90°，使用新方向的系统边距。
    /// G3 刀 2b-1：装面板拓扑——把面板 0 的特征（半折带 + 自己的 cutout）喂进现有
    /// `DisplayArea`，`effective_insets` 自动把带折成 bottom（选带上块）或 top（选带下块）
    /// inset——**布局引擎零改动**：`relayout` 经 `RootGuide { insets }` 已经在避。
    ///
    /// 面板 1 的子树布局是刀 2b-2（双 root）——2b-1 只保证"半折态节点不压带区"对面板 0。
    /// Closed 时面板 1 不布局（`features_for(1)` 空），整屏归面板 0。
    /// 换拓扑：分区特征、panel0 的 inset 原值、铰链。WM 原始 `system_insets` 不再被
    /// 改写——面板 inset 另存 [`Ui::panel_insets`]，由 `refresh_display_insets` 现算合成
    /// （[`Insets::with_panel`]）：新面板无铰链/边距更窄时不会把旧面板的值遗留下来；
    /// 合成变了就递增系统 inset 戳（此前面板 inset 变更不递增 [2]）。
    pub fn set_topology(&mut self, topo: &DisplayTopology) {
        self.topology = Some(*topo);
        // 不用 `features_for(0)`——它按"带与面板 rect 相交才推"，而 `Panel.rect` 是**切好后**
        // 的可用区（a 止于带上沿 → 带在 rect 外 → 不推 → select 看不见带 → 不切）。
        // 这里要让 `select` 看见带：半折态无条件推 Hinge，让它把整屏切成上/下两块选大。
        let (mut f, mut n) = topo.features_for(0);
        if topo.fold_state() == FoldState::Half {
            let band = topo.hinge_band();
            if !band.is_empty() && n < TOPOLOGY_FEATURES_MAX {
                f[n] = DisplayFeature::Hinge(band);
                n += 1;
            }
        }
        match DisplayArea::new(&f[..n], PanePreference::Largest) {
            Ok(area) => self.set_display_area(area),
            Err(_) => self.display_updates[1] = self.display_updates[1].wrapping_add(1),
        }
        // 面板 0 的四边原值另存；四边合成取 max 不叠加（系统栏和面板 cutout 若重叠，
        // 大的那个已经覆盖）；铰链以面板为准、面板无则沿用 WM 的。
        let panel = topo.panels[0].map_or(Insets::ZERO, |p| p.insets);
        if panel != self.panel_insets {
            self.panel_insets = panel;
            self.display_updates[2] = self.display_updates[2].wrapping_add(1);
            self.refresh_display_insets();
        }
    }

    /// G3 刀 2b-2：双面板模式——一棵树、两个面板容器。**不是双 root**：两个面板是同一合成
    /// 坐标上的两个区域（iOS/Android 折叠屏也是一棵 window tree、两个 display region）。
    /// 容器轴按铰链带的**几何**选（与 spacer 尺寸同源 `hinge_band()`）：带高 ≥ 带宽
    /// （竖带，书本式左右分屏）用 `Root → Row { a, spacer(w = 带宽), b }`；否则横带用
    /// `Root → Col { a, spacer(h = 带高), b }`。注意 `Hinge::vertical_band()` 把 WM 的
    /// `h == 0` 判成竖带，而 `hinge_band()` 对 `h == 0` 算出的是 y 处、按角度定厚的
    /// **横带**——两处语义矛盾，既有契约（tests/topology.rs）钉的是横带；这里不按
    /// `vertical_band()` 翻转，矛盾本身记给 WM 侧澄清。
    ///
    /// 返回 `[a, b]`——应用往里加各自的内容。带宽/高变化时（`HingeSink`）推 b 的偏移
    /// （spacer 尺寸按**初始**带建；刀 3 若要 spacer 跟随，走 `set_props`）。
    ///
    /// 前置：`set_viewport` 到整屏（a + 带 + b）——`set_topology_dual` **不折 inset**
    ///（和 2b-1 的 `set_topology` 互斥）。先校验再写拓扑；建树失败回滚拓扑
    /// （此前先写后验，缺面板返 Err 时拓扑已被污染）。
    pub fn set_topology_dual(&mut self, topo: &DisplayTopology) -> Result<[NodeId; 2], UiError> {
        let (Some(a), Some(b)) = (topo.panels[0], topo.panels[1]) else {
            return Err(UiError::NodeBad);
        };
        let root = self.root();
        let prev = self.topology;
        self.topology = Some(*topo);
        let band = topo.hinge_band();
        let (bw, bh) = (band.w.max(0) as u32, band.h.max(0) as u32);
        let vertical = bw > 0 && bh >= bw;
        let (kind, container, spacer) = if vertical {
            (
                ViewKind::Row,
                Props::Row(crate::desc::RowProps { gap: 0, w: None, h: None, cross: crate::layout::CrossAlign::Stretch }),
                Props::Rect(crate::desc::RectProps { w: Some(bw), h: None, radius: 0, bg: berry_gfx::cmd::Color { r: 0, g: 0, b: 0 } }),
            )
        } else {
            (
                ViewKind::Col,
                Props::Col(crate::desc::ColProps { gap: 0, w: None, h: None, cross: crate::layout::CrossAlign::Stretch }),
                Props::Rect(crate::desc::RectProps { w: None, h: Some(bh), radius: 0, bg: berry_gfx::cmd::Color { r: 0, g: 0, b: 0 } }),
            )
        };
        let stack = || Props::Stack(crate::desc::StackProps { align: crate::desc::StackAlign::Start });
        let built = (|| -> Result<[NodeId; 2], UiError> {
            let c = self.add(root, ViewSpec { kind, key: 0, props: container })?;
            let a_id = self.add(c, ViewSpec { kind: ViewKind::Stack, key: 0, props: stack() })?;
            // 带区 = 铰链物理色（纯黑）
            let _spacer = self.add(c, ViewSpec { kind: ViewKind::Rect, key: 0, props: spacer })?;
            let b_id = self.add(c, ViewSpec { kind: ViewKind::Stack, key: 0, props: stack() })?;
            Ok([a_id, b_id])
        })();
        // 面板容器的高由**内容**决定——空 Stack 高 0。这是对的语义：面板没内容就不占位。
        // 应用若要"空面板也占位"（如背景），往容器里放 `Rect { h: Some(panel.rect.h) }`。
        let _ = (a, b);
        if built.is_err() {
            self.topology = prev;
        }
        built
    }

    /// 当前显示顺时针旋转步数（0..4 环）——[`Self::rotate_display_cw`] 每次 +1。
    /// 合成器/输入管线据此把物理指针坐标反旋转回**逻辑坐标**（`push_pointer` 已自动做）。
    pub fn display_rotation(&self) -> u32 {
        self.display_rotation & 3
    }

    /// 物理像素点 → 逻辑坐标。`steps` = [`Self::rotate_display_cw`] 的步数；`(pw, ph)` = 物理
    /// framebuffer 尺寸（旋转不动物理屏）。
    ///
    /// 语义模型：`rotate_display_cw` 把**逻辑坐标系**顺时针转 90°（画布 160×100 → 100×160，
    /// 旧逻辑点 `(ox,oy)` 在新逻辑系里是 `(H−1−oy, ox)`——与 `rotated_cw` 的矩形律
    /// `(H−y−h, x, h, w)` 同源）。逻辑 100×160 的帧贴到物理 160×100 的屏上是**逆时针**转
    /// 90°（唯一不出界的贴法），所以**物理 → 逻辑 = 顺时针**转 90°：`(px,py) → (pw−1−py, px)`。
    /// 四步环：0 恒等；1 顺时针 `(pw−1−py, px)`；2 180°；3 逆时针 `(py, pw−1−px)`（旋转前宽 = 物理宽）。UI 核全程在逻辑坐标系工作，
    /// 布局/命中/动画不感知旋转；`push_pointer` 据此自动反旋转，横屏接线时合成器只需贴帧。
    pub fn physical_to_logical(steps: u32, pw: u32, ph: u32, px: u32, py: u32) -> (u32, u32) {
        match steps & 3 {
            0 => (px, py),
            1 => (pw.saturating_sub(1).saturating_sub(py), px),
            2 => (pw.saturating_sub(1).saturating_sub(px), ph.saturating_sub(1).saturating_sub(py)),
            _ => (py, pw.saturating_sub(1).saturating_sub(px)),
        }
    }

    pub fn rotate_display_cw(&mut self, insets: Insets) {
        self.display_rotation = self.display_rotation.wrapping_add(1);
        self.display_updates[1] = self.display_updates[1].wrapping_add(1);
        self.display_updates[2] = self.display_updates[2].wrapping_add(1);
        self.display_area = self.display_area.rotated_cw(self.vp_h);
        // 面板拓扑与 display_area 一起转：此前只转 cutout 特征，面板矩形/铰链带仍留在竖屏
        // 坐标——旋转后 `hinge_band()`/面板命中全错位。面板 inset 随边转并刷新 panel_insets。
        if let Some(t) = self.topology {
            let t = t.rotated_cw(self.vp_h);
            let panel = t.panels[0].map_or(Insets::ZERO, |p| p.insets);
            self.topology = Some(t);
            if panel != self.panel_insets {
                self.panel_insets = panel;
            }
        }
        self.system_insets = insets;
        self.set_viewport(self.vp_h, self.vp_w);
    }

    /// 当前内容矩形（绝对坐标），与根子布局和 [`Ui::viewport`] 同源。
    pub fn display_rect(&self) -> RectI {
        self.insets.content_rect(self.vp_w, self.vp_h)
    }

    /// 给可能越界的定宽内容、横向页带建立一个根子裁剪窗。复用 Scroll 的绘制与
    /// 命中裁剪，不额外滚动。铺到边的背景应单独挂在物理根下。
    pub fn add_display_root(&mut self) -> Result<NodeId, UiError> {
        let root = self.root();
        self.add(
            root,
            ViewSpec {
                kind: ViewKind::Scroll,
                key: 0,
                props: Props::Scroll(ScrollProps { content_height: 0, offset_y: 0 }),
            },
        )
    }

    // 普通整幅和显式铺边页延续原交互；否则键盘或分区边界外要结束已有手势。
    pub(crate) fn accepts_display_point(&self, x: u32, y: u32) -> bool {
        if self.display_area.len == 0 && (self.insets.is_zero() || self.bleed_n != 0) {
            return true;
        }
        self.display_rect().contains(u32_to_i32_sat(x), u32_to_i32_sat(y))
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// G3 刀 2a：DisplayTopology——"有几块屏、每块在哪、铰链在哪"（纯数据 + 纯函数）。
// 与上方 `DisplayArea`（一块屏**内**的可用分区选择器）是两层：topology 持面板，
// 从面板 + 铰链推出该屏的 `DisplayFeature` 喂给 `DisplayArea::new`。
// 刀 2a 不动布局树——刀 2b 让 `UiMain` 持 topology 对每面板独立 layout。
// ═══════════════════════════════════════════════════════════════════════════

/// 一块面板（display）的几何与环境。`rect` 是该面板在**合成坐标**里的位置——单屏
/// 恒 `(0,0,w,h)`；折叠双屏的面板 b 的 `rect.y = 面板 a 底 + 铰链带高`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Panel {
    pub rect: RectI,
    pub density: crate::Density,
    pub insets: Insets,
}

/// 折叠形态——由铰链角度分三段（设计 §2.2）。**角度约定：0 = 合上、180 = 展开**（Linux input /
/// Android 口径，与 `berry_guiproto::Hinge`/`fold_posture` 同）；阈值是产品决策——
/// `[0,15]` 全合、`(15,165)` 半折、`[165,180]` 全开（关于 90° 对称）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldState {
    /// 全开：无铰链带，单面板布局。
    Open,
    /// 半折：铰链带按角度插值，两面板各自可用。
    Half,
    /// 全合：面板 b 关闭，只布局面板 a。
    Closed,
}

pub const FOLD_CLOSED_MAX_DEG: u16 = 15;
pub const FOLD_OPEN_MIN_DEG: u16 = 165;

/// 最多两块面板——折叠屏的物理上限。外屏 + 内屏是另一回事（两个独立 display，不在
/// 同一合成坐标里）——刀 2b 用两组 topology 各自单屏表达，不塞进一个。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayTopology {
    pub panels: [Option<Panel>; 2],
    pub hinge: crate::sdk::Hinge,
}

/// 每面板最多推 2 个特征：铰链带（半折时）+ 该面板自己的 cutout。
pub const TOPOLOGY_FEATURES_MAX: usize = 2;

impl DisplayTopology {
    /// 单屏：无铰链、一块面板。
    pub const fn single(rect: RectI, density: crate::Density, insets: Insets) -> Self {
        Self { panels: [Some(Panel { rect, density, insets }), None], hinge: crate::sdk::HINGE_NONE }
    }

    /// 折叠双屏：两块面板 + 铰链。`hinge.h == 0` 时由 [`Self::hinge_band`] 按角度算；
    /// 非 0 时尊重传入值（刀 1 wire 不传 h，这里就是"消费者按屏算后回填"的那个消费者）。
    pub const fn folded(a: Panel, b: Panel, hinge: crate::sdk::Hinge) -> Self {
        Self { panels: [Some(a), Some(b)], hinge }
    }

    /// 角度 → 形态。无铰链（`HINGE_NONE`）恒 Open；角度 > 180 的畸形值按 Open（展开容错）。
    /// 0 = 合上、180 = 展开。
    pub fn fold_state(&self) -> FoldState {
        let a = self.hinge.angle_deg;
        if self.hinge == crate::sdk::HINGE_NONE || a > 180 || a >= FOLD_OPEN_MIN_DEG {
            return FoldState::Open;
        }
        if a <= FOLD_CLOSED_MAX_DEG {
            FoldState::Closed
        } else {
            FoldState::Half
        }
    }

    /// 铰链带矩形（合成坐标）。
    /// - 无铰链 / `w == 0` / Open → 空；
    /// - `hinge.h != 0` → 宿主给的原值；
    /// - Closed → 面板 b 整块（它不布局，带 = "整块不可用"——`route_panels` 这类消费者
    ///   要一个非空值）；
    /// - Half → 带高按角度线性插值：30° 时 = 面板 a 高 × 1（最折——带最宽），150° 时 = 0。
    ///   角度越大越展平，带越窄。
    /// 整幅顺时针旋转 90°（竖屏 (W, H) → 横屏 (H, W)）：矩形 (x, y, w, h) → (H − y − h, x, h, w)；
    /// 面板 inset 随边转（上→右、右→下、下→左、左→上）；密度与铰链角不变。
    pub fn rotated_cw(&self, frame_h: u32) -> Self {
        let rot = |r: RectI| RectI::new(i32::try_from(frame_h).unwrap_or(i32::MAX) - r.y - r.h, r.x, r.h, r.w);
        let rot_ins = |i: Insets| Insets { top: i.left, right: i.top, bottom: i.right, left: i.bottom, hinge: i.hinge };
        let mut panels = [None, None];
        for (dst, src) in panels.iter_mut().zip(self.panels.iter()) {
            *dst = src.map(|p| Panel { rect: rot(p.rect), density: p.density, insets: rot_ins(p.insets) });
        }
        let hg = self.hinge;
        let band = rot(RectI::new(hg.x as i32, hg.y as i32, hg.w as i32, hg.h as i32));
        let u16sat = |v: i32| u16::try_from(v.max(0)).unwrap_or(u16::MAX);
        let hinge = crate::sdk::Hinge { x: u16sat(band.x), y: u16sat(band.y), w: u16sat(band.w), h: u16sat(band.h), angle_deg: hg.angle_deg };
        DisplayTopology { panels, hinge }
    }

    pub fn hinge_band(&self) -> RectI {
        let hg = self.hinge;
        if hg == crate::sdk::HINGE_NONE || hg.w == 0 {
            return RECTI_ZERO;
        }
        if hg.h != 0 {
            return RectI::new(hg.x as i32, hg.y as i32, hg.w as i32, hg.h as i32);
        }
        let state = self.fold_state();
        if state == FoldState::Open {
            return RECTI_ZERO;
        }
        if state == FoldState::Closed {
            return match self.panels[1] {
                Some(b) => b.rect,
                None => RECTI_ZERO,
            };
        }
        let Some(a) = self.panels[0] else { return RECTI_ZERO };
        // 半折：带高随合拢线性长——展开边 0、合拢边 = a_h。
        let span = i64::from(FOLD_OPEN_MIN_DEG - FOLD_CLOSED_MAX_DEG);
        let h = (i64::from(a.rect.h) * i64::from(FOLD_OPEN_MIN_DEG - hg.angle_deg.max(FOLD_CLOSED_MAX_DEG))) / span;
        RectI::new(hg.x as i32, hg.y as i32, hg.w as i32, i64_to_i32_sat(h))
    }

    /// 该面板的 `DisplayFeature` 列表（喂 `DisplayArea::new`）。半折时两面板都推
    /// `Hinge(带)`——两边各自避开；每面板的 cutout 从自己的 `insets.right`（优先）或
    /// `insets.left` 非零推一条竖 `Cutout`。Closed 时面板 b 返空（它不布局）。
    pub fn features_for(&self, panel: usize) -> ([DisplayFeature; TOPOLOGY_FEATURES_MAX], usize) {
        let mut out = [DisplayFeature::Cutout(RECTI_ZERO); TOPOLOGY_FEATURES_MAX];
        let mut n = 0;
        let Some(p) = self.panels[panel] else { return (out, 0) };
        let state = self.fold_state();
        // Closed 时面板 b 不布局——整组特征为空（连 cutout 都不推，免得消费者误以为它可用）。
        if state == FoldState::Closed && panel == 1 {
            return (out, 0);
        }
        if state == FoldState::Half {
            let band = self.hinge_band();
            // 只在带与**该面板 rect 相交**时推——面板 a 的 rect 若已经止于带上沿（刀 2b
            // 按带切面板），带对 a 是"边界外"，推了会让 `DisplayArea::select` 在 safe 外
            // 找到一个不相交的 Hinge 白跑一趟。
            if !band.is_empty() && band.intersect(&p.rect).w > 0 && band.intersect(&p.rect).h > 0 {
                out[n] = DisplayFeature::Hinge(band);
                n += 1;
            }
        }
        let r = p.rect;
        if p.insets.right > 0 {
            out[n] = DisplayFeature::Cutout(RectI::new(
                r.x + r.w - p.insets.right as i32,
                r.y,
                p.insets.right as i32,
                r.h,
            ));
            n += 1;
        } else if p.insets.left > 0 {
            out[n] = DisplayFeature::Cutout(RectI::new(r.x, r.y, p.insets.left as i32, r.h));
            n += 1;
        }
        (out, n)
    }

    /// 当前应布局的面板数：Closed → 1；否则 = 实际存在的面板数。
    pub fn active_panels(&self) -> usize {
        if self.fold_state() == FoldState::Closed {
            return 1;
        }
        self.panels.iter().filter(|p| p.is_some()).count()
    }

    /// 合成坐标里点 `(x, y)` 落在哪块面板（`Some(idx)`）；落在铰链带或屏外 → `None`。
    pub fn panel_at(&self, x: i32, y: i32) -> Option<usize> {
        if self.hinge_band().contains(x, y) {
            return None;
        }
        let n = self.active_panels();
        self.panels[..n].iter().position(|p| p.map_or(false, |p| p.rect.contains(x, y)))
    }
}
