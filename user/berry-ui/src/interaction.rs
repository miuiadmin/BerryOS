//! 同一 Ui、同一宿主事务内的交互快照及整表替换。树的生命周期由 arena 管，
//! 侧表恢复只认当前仍存活的完整 NodeId，不按槽号猜测节点身份。
use super::{
    anim, dep, hit, live_slot, A11yEntry, EventBuf, InputSlot, NodeId, PressEntry, Sample, TextBuf,
    Ui, UiError, A11Y_MAX, ANIM_MAX, INPUT_BUF_MAX, INPUT_TEXT_MAX, PRESSED_BG, PRESS_MAP_MAX,
};

/// 交互数据的有界副本，不含节点树。用于帧内重挂失败回滚，不跨输入泵、提交或呈现。
/// 设备策略、实际时钟、已发出的帧序号与显示服务信用始终保留最新值。
#[derive(Clone, Copy)]
pub struct InteractionState {
    pub focus: Option<NodeId>,
    a11y: [Option<A11yEntry>; A11Y_MAX],
    press_map: [PressEntry; PRESS_MAP_MAX],
    press_map_n: usize,
    input_bufs: [Option<InputSlot>; INPUT_TEXT_MAX],
    input_buf_n: usize,
    gesture: hit::Gesture,
    move_hist: [[Sample; INPUT_BUF_MAX]; crate::INPUT_PTRS],
    hist_len: [usize; crate::INPUT_PTRS],
    hist_ptr: [u16; crate::INPUT_PTRS],
    input_buf: [Option<hit::PtrEvent>; INPUT_BUF_MAX],
    input_n: usize,
    anims: [Option<anim::Anim>; ANIM_MAX],
    springs: [Option<anim::SpringProp>; ANIM_MAX],
    deps: dep::DepTable,
    widget_events: EventBuf,
    lost_widget_events: u32,
}

/// 定长侧表的有效前缀原地保序压实。有效长度与清尾游标分开。
pub(super) fn compact<T: Copy>(prefix: &mut [T], keep: impl Fn(&T) -> bool) -> usize {
    let mut kept = 0;
    for i in 0..prefix.len() {
        if keep(&prefix[i]) {
            if kept != i {
                prefix[kept] = prefix[i];
            }
            kept += 1;
        }
    }
    kept
}

fn retain_slots<T>(slots: &mut [Option<T>], keep: impl Fn(&T) -> bool) -> usize {
    let mut kept = 0;
    for i in 0..slots.len() {
        if let Some(item) = slots[i].take().filter(&keep) {
            slots[kept] = Some(item);
            kept += 1;
        }
    }
    kept
}

/// 已验活；优先复用同一节点的槽，避免前面有空洞时为同一节点重复占位。
pub(super) fn upsert(
    table: &mut [Option<A11yEntry>],
    node: NodeId,
    role: u8,
    label: &[u8],
) -> Result<(), UiError> {
    let label = TextBuf::new(label)?;
    let i = table
        .iter()
        .position(|s| s.is_some_and(|e| e.node == node))
        .or_else(|| table.iter().position(Option::is_none))
        .ok_or(UiError::NodeFull)?;
    table[i] = Some(A11yEntry { node, role, label });
    Ok(())
}

impl<const N: usize> Ui<N> {
    fn stage_a11y(
        &self,
        remove: &[NodeId],
        add: &[(NodeId, u8, &[u8])],
    ) -> Result<[Option<A11yEntry>; A11Y_MAX], UiError> {
        let mut next = self.a11y;
        for slot in &mut next {
            if slot.is_some_and(|e| remove.contains(&e.node)) {
                *slot = None;
            }
        }
        for &(node, role, label) in add {
            self.slot_of(node)?;
            upsert(&mut next, node, role, label)?;
        }
        Ok(next)
    }

    /// 先移除指定句柄，再按顺序写入，重复节点最后一次生效；任一错误保留原表。
    pub fn replace_a11y(
        &mut self,
        remove: &[NodeId],
        add: &[(NodeId, u8, &[u8])],
    ) -> Result<(), UiError> {
        self.a11y = self.stage_a11y(remove, add)?;
        Ok(())
    }

    /// 整表替换，失败时保留在按视觉和原映射。
    pub fn replace_press_map(&mut self, entries: &[(NodeId, NodeId)]) -> Result<(), UiError> {
        self.set_press_map(entries)
    }

    /// 先在临时表构造语义候选。按压整表在全部验证通过后才还原旧面；之后无失败点。
    pub fn replace_interaction_tables(
        &mut self,
        remove: &[NodeId],
        add: &[(NodeId, u8, &[u8])],
        press: &[(NodeId, NodeId)],
    ) -> Result<(), UiError> {
        let next = self.stage_a11y(remove, add)?;
        self.replace_press_map(press)?;
        self.a11y = next;
        Ok(())
    }

    /// 按注册顺序读取映射，返回实际写入的对数。
    pub fn press_map_entries(&self, out: &mut [(NodeId, NodeId)]) -> usize {
        let n = out.len().min(self.press_map_n);
        for (dst, src) in out[..n].iter_mut().zip(&self.press_map[..n]) {
            *dst = (src.trigger, src.visual);
        }
        n
    }

    /// 删除和回滚共享同一活性收口。动画表允许空洞，事件和输入表必须紧凑。
    pub(super) fn prune_motion(&mut self) {
        let live = |id| live_slot(&self.nodes, id).is_ok();
        for slot in &mut self.anims {
            if slot.is_some_and(|a| !live(a.node)) {
                *slot = None;
            }
        }
        for slot in &mut self.springs {
            if slot.is_some_and(|a| !live(a.node)) {
                *slot = None;
            }
        }
    }

    pub(super) fn prune_interaction(&mut self) {
        self.prune_motion();
        self.gesture.cancel_stale(&self.nodes);
        let live = |id| live_slot(&self.nodes, id).is_ok();
        let events = &mut self.widget_events;
        events.n = retain_slots(&mut events.slots[..events.n], |e| live(e.node));
        self.input_buf_n = retain_slots(&mut self.input_bufs[..self.input_buf_n], |s| live(s.node));
        self.focus = self.focus.filter(|id| live(*id));
        for slot in &mut self.a11y {
            if slot.is_some_and(|e| !live(e.node)) {
                *slot = None;
            }
        }
        let mut kept = 0;
        for i in 0..self.press_map_n {
            let e = self.press_map[i];
            if self.slot_of(e.trigger).is_ok() && self.slot_of(e.visual).is_ok() {
                self.press_map[kept] = e;
                kept += 1;
            } else if e.active {
                // 触发器可能消失在子树中，而视觉节点仍在另一棵子树。
                self.restore_press_visual(e.visual, e.saved_bg);
            }
        }
        self.press_map_n = kept;
    }

    pub fn interaction_state(&self) -> InteractionState {
        InteractionState {
            focus: self.focus,
            a11y: self.a11y,
            press_map: self.press_map,
            press_map_n: self.press_map_n,
            input_bufs: self.input_bufs,
            input_buf_n: self.input_buf_n,
            gesture: self.gesture,
            move_hist: self.move_hist,
            hist_len: self.hist_len,
            hist_ptr: self.hist_ptr,
            input_buf: self.input_buf,
            input_n: self.input_n,
            anims: self.anims,
            springs: self.springs,
            deps: self.deps,
            widget_events: self.widget_events,
            lost_widget_events: self.lost_widget_events,
        }
    }

    /// 恢复本次重挂前的交互。按压的背景色写在节点属性中，须先撤现状再重放旧视觉。
    pub fn restore_interaction_state(&mut self, state: InteractionState) {
        for i in 0..self.press_map_n {
            let e = self.press_map[i];
            if e.active {
                self.restore_press_visual(e.visual, e.saved_bg);
            }
        }
        for i in 0..self.input_buf_n {
            if let Some(slot) = self.input_bufs[i] {
                let _ = self.invalidate(slot.node);
            }
        }
        let _ = self.set_focus(None);
        self.focus = state.focus.filter(|&id| self.input_node(id).is_ok());
        self.a11y = state.a11y;
        self.press_map = state.press_map;
        self.press_map_n = state.press_map_n;
        self.input_bufs = state.input_bufs;
        self.input_buf_n = state.input_buf_n;
        self.gesture = state.gesture;
        self.move_hist = state.move_hist;
        self.hist_len = state.hist_len;
        self.hist_ptr = state.hist_ptr;
        self.input_buf = state.input_buf;
        self.input_n = state.input_n;
        self.anims = state.anims;
        self.springs = state.springs;
        self.deps = state.deps;
        self.deps.retain_live(&self.nodes);
        self.widget_events = state.widget_events;
        self.lost_widget_events = state.lost_widget_events;
        self.prune_interaction();
        if let Some(id) = self.focus {
            let _ = self.invalidate(id);
        }
        for i in 0..self.input_buf_n {
            if let Some(slot) = self.input_bufs[i] {
                let _ = self.invalidate(slot.node);
            }
        }
        for i in 0..self.press_map_n {
            let e = self.press_map[i];
            if e.active {
                self.restore_press_visual(e.visual, Some(PRESSED_BG));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desc::{InputKind, InputProps, Props, ViewKind, ViewSpec};

    #[test]
    fn remove_compacts_full_input_table_in_order() {
        let mut ui = Ui::<32>::new(240, 480);
        let root = ui.root();
        let group = crate::pattern::stack(&mut ui, root).unwrap();
        let spec = ViewSpec {
            key: 0,
            kind: ViewKind::Input,
            props: Props::Input(InputProps {
                placeholder: TextBuf::new(b"").unwrap(),
                max_len: 16,
                input_kind: InputKind::Text,
            }),
        };
        let mut kept = Vec::new();
        for i in 0..INPUT_TEXT_MAX {
            let node = ui.add(if i % 2 == 0 { group } else { root }, spec).unwrap();
            ui.set_input_text(node, b"text").unwrap();
            ui.set_input_caret(node, 2).unwrap();
            if i % 2 != 0 {
                kept.push(node);
            }
        }
        let extra = ui.add(root, spec).unwrap();
        assert_eq!(ui.set_input_text(extra, b"extra"), Err(UiError::NodeFull));
        ui.set_focus(Some(kept[0])).unwrap();
        let snapshot = ui.interaction_state();
        ui.remove(group).unwrap();
        ui.restore_interaction_state(snapshot);
        assert_eq!(ui.input_buf_n, kept.len());
        assert!(ui.input_bufs[kept.len()..].iter().all(Option::is_none));
        assert!(ui.input_bufs.iter().flatten().map(|s| s.node).eq(kept.iter().copied()));
        assert_eq!(ui.focus(), Some(kept[0]));
        for &node in &kept {
            assert_eq!(ui.input_text(node), Some(&b"text"[..]));
            assert_eq!(ui.input_caret(node), Some(2));
        }
        for _ in kept.len()..INPUT_TEXT_MAX {
            let id = ui.add(root, spec).unwrap();
            ui.set_input_text(id, b"new").unwrap();
        }
        assert_eq!(ui.set_input_text(extra, b"extra"), Err(UiError::NodeFull));
    }
}
