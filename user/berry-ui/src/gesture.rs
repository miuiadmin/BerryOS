// 未编译存档件（历史基线参考；Wave 10 显式归档登记）
// 孤儿文件（不参与编译）——保留供历史参考，待归档
// 地基线（BerryUI TriPlatformControls 那一条）的件：lib.rs 没有它的 `mod` 声明，全仓
// 没有引用，也没有 `#[path]` 把它挂进任何目标（2026-12-08 核过）。11-16 到 11-19 跨根
// 合龙把文件并了进来，模块表取的是产品线的（pattern / components / shell）。12-03
// 「参数化组件包 shell」笔记对 widgets.rs 的裁决是不接进编译面；其余同族的件要不要
// 接回归 owner。勿当现役代码引用或审计。

//! LongPress 纯手势 helper。
//!
//! Msg wire 没有时间戳；与 SwipePager 吸附相同，长按起拍锚定在 Press 后
//! 首次 `tick(now_ns)`。app 帧循环负责传入唯一时刻源，本模块不建 timer、
//! 不读 wall-clock、不接触 Ui。

use crate::desc::{Msg, NodeId};

/// 长按阈：取引擎 referee 的单源 `hit::LONG_PRESS_NS`——本 helper 与
/// `Msg::LongPress` 是同一手势、同一阈值。
pub use crate::hit::LONG_PRESS_NS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LongPressOutcome {
    None,
    Fired { node: NodeId, x: u32, y: u32 },
    ClickSuppressed { node: NodeId },
}

#[derive(Debug, Clone, Copy)]
struct Armed {
    node: NodeId,
    x: u32,
    y: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct LongPressGesture {
    duration_ns: u64,
    armed: Option<Armed>,
    start_ns: Option<u64>,
    fired: Option<NodeId>,
}

impl LongPressGesture {
    pub fn new(duration_ns: u64) -> Self {
        assert!(duration_ns > 0, "LongPressGesture duration must be non-zero");
        Self {
            duration_ns,
            armed: None,
            start_ns: None,
            fired: None,
        }
    }

    pub fn pending(&self) -> bool {
        self.armed.is_some()
    }

    pub fn reset(&mut self) {
        self.armed = None;
        self.start_ns = None;
        self.fired = None;
    }

    pub fn on_msg(&mut self, msg: &Msg) -> LongPressOutcome {
        match *msg {
            Msg::Press { node, x, y } => {
                self.armed = Some(Armed { node, x, y });
                self.start_ns = None;
                self.fired = None;
                LongPressOutcome::None
            }
            Msg::DragStart { node, .. } | Msg::DragMove { node, .. } => {
                if self.armed.is_some_and(|armed| armed.node == node) {
                    self.armed = None;
                    self.start_ns = None;
                }
                LongPressOutcome::None
            }
            Msg::Release { node, .. } | Msg::Cancel { node } => {
                if self.fired.is_none() {
                    self.armed = None;
                    self.start_ns = None;
                }
                let _ = node;
                LongPressOutcome::None
            }
            Msg::Click { node } => match self.fired {
                Some(fired) if fired == node => {
                    self.fired = None;
                    LongPressOutcome::ClickSuppressed { node }
                }
                _ => {
                    self.armed = None;
                    self.start_ns = None;
                    LongPressOutcome::None
                }
            },
            _ => LongPressOutcome::None,
        }
    }

    pub fn tick(&mut self, now_ns: u64) -> LongPressOutcome {
        let Some(armed) = self.armed else {
            return LongPressOutcome::None;
        };
        let start = *self.start_ns.get_or_insert(now_ns);
        if now_ns.saturating_sub(start) < self.duration_ns {
            return LongPressOutcome::None;
        }
        self.armed = None;
        self.start_ns = None;
        self.fired = Some(armed.node);
        LongPressOutcome::Fired {
            node: armed.node,
            x: armed.x,
            y: armed.y,
        }
    }
}
