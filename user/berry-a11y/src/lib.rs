//! berry-a11y —— 读屏的纯函数核（i18n-a11y 总体设计契约三条款 1 首刀：
//! `.agents/plans/i18n-a11y/design.md`「AI 赋能系统级无障碍辅助引擎」）。本 crate
//! 钉两面：**读屏焦点遍历**与**盲操启闭手势**。
//!
//! - **读屏焦点遍历**（[`Reader`]）：应用的语义树取抽象形——一张扁平的节点表
//!   （[`Node`]），每个节点带角色、不超过 64 字节的标签、状态位、动作号与两个
//!   链接（首孩子、下一个兄弟）。读屏开始前把整张表验一遍、排出阅读序（文档序、
//!   深度优先）；之后单指后滑与前滑移焦点，双击触发焦点节点的动作，播报
//!   （[`Speech`]）给出角色、标签与状态。文案的本地化归 `berry-i18n`；无标签的
//!   图片不播空标签，报给端侧视觉模型补全图标的语义描述。
//! - **盲操启闭手势**（[`Gesture`]）：两枚音量键同时按住满 3 秒触发一次切换。
//!   事件与时间全由调用方给。
//!
//! 合成器（触摸探索模式、无障碍焦点框）、输入管线、`airtd` 的播报与 `a11yd`
//! 守护进程归后续刀；本 crate 不读时钟、不碰设备。
//!
//! 家族纪律（berry-aiproto 同款）：零 unsafe、零依赖、零分配、零 IO；
//! `cfg_attr(not(test), no_std)`（库本体 no_std，workspace none-target 全量构建
//! 可编），test 构建放开 std 仅为测试挂具。host 测试经 justfile test-host 显式行跑。
//!
//! ## 节点的取值
//!
//! 角色与状态位照 `berry-ui` 的 a11y 块与它的线面记录（`berry_guiproto::surface`
//! 的 `A11Y_ROLE_*`、`A11Y_STATE_*`）同号。本 crate 零依赖、引不到那份，常量在
//! 这里另写一遍。值域是开放的：本核只认得出图片，状态位原样进播报、不解释。
//! 动作号是一个字节，0 是没有动作，其余由调用方解释。
//!
//! ```
//! use berry_a11y::{Event, Gesture, Key, Node, Reader, ROLE_BUTTON, ROLE_IMAGE, ROLE_NONE, Speech};
//!
//! let mut nodes = [
//!     Node::new(ROLE_NONE, "设置".as_bytes(), 0, 0).unwrap(),
//!     Node::new(ROLE_BUTTON, b"Wi-Fi", 0, 7).unwrap(),
//!     Node::new(ROLE_IMAGE, b"", 0, 0).unwrap(),
//! ];
//! nodes[0].child = 1; // 根的首孩子
//! nodes[1].sibling = 2; // 它的下一个兄弟
//! let mut order = [0u32; 3];
//! let mut reader = Reader::new(&nodes, 0, &mut order).unwrap();
//! // 开局焦点在阅读序的第一个节点；后滑一次到 Wi-Fi。
//! assert_eq!(reader.position(), 1);
//! assert_eq!(reader.next(), Some(Speech::Node { role: ROLE_BUTTON, label: b"Wi-Fi", state: 0 }));
//! assert_eq!(reader.activate(), Some(7)); // 双击：触发焦点节点的动作
//! reader.next();
//! assert_eq!(reader.current(), Some(Speech::DescriptionNeeded { node: 2 })); // 无标签的图片
//! assert_eq!(reader.activate(), None); // 这张图没有动作
//! assert_eq!(reader.next(), None); // 到头：焦点不动
//!
//! // 长按双音量键 3 秒：每按满一次触发一次。
//! let mut gesture = Gesture::new();
//! assert!(!gesture.on_event(0, Event::Down(Key::Up)));
//! assert!(!gesture.on_event(900_000_000, Event::Down(Key::Down)));
//! assert!(!gesture.on_event(3_899_999_999, Event::Tick));
//! assert!(gesture.on_event(3_900_000_000, Event::Tick));
//! assert!(!gesture.on_event(9_000_000_000, Event::Tick)); // 继续按着不再触发
//! ```

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod gesture;
mod reader;

pub use gesture::{Event, Gesture, Key, HOLD_NS};
pub use reader::{Error, Node, Reader, Speech};

/// 标签帽（字节）。照 `berry-ui` a11y 块的上限（与内联文本同帽的 64 字节）。
pub const LABEL_MAX: usize = 64;

/// 「没有」：没有孩子、没有兄弟。
pub const NONE: u32 = u32::MAX;

/// 动作号：没有动作，双击不触发。
pub const ACTION_NONE: u8 = 0;

// 角色：与 `berry_guiproto::surface` 的 `A11Y_ROLE_*` 同号。

/// 角色：容器，或没有特别的语义。
pub const ROLE_NONE: u8 = 0;
/// 角色：按钮。
pub const ROLE_BUTTON: u8 = 1;
/// 角色：文本。
pub const ROLE_TEXT: u8 = 2;
/// 角色：图像。
pub const ROLE_IMAGE: u8 = 3;
/// 角色：开关。
pub const ROLE_TOGGLE: u8 = 4;
/// 角色：列表项。
pub const ROLE_LIST_ITEM: u8 = 5;
/// 角色：专业文档的页块。
pub const ROLE_DOCUMENT: u8 = 6;
/// 角色：游戏的语义区域或控件。
pub const ROLE_GAME_REGION: u8 = 7;

// 状态位：与 `berry_guiproto::surface` 的 `A11Y_STATE_*` 同号。

/// 状态位：看得见。
pub const STATE_VISIBLE: u8 = 1 << 0;
/// 状态位：带着输入焦点。
pub const STATE_FOCUSED: u8 = 1 << 1;
/// 状态位：已停用。
pub const STATE_DISABLED: u8 = 1 << 2;
/// 状态位：已勾选。
pub const STATE_CHECKED: u8 = 1 << 3;
/// 状态位：已选中。
pub const STATE_SELECTED: u8 = 1 << 4;
/// 已经定义的状态位全集。
pub const STATE_KNOWN: u8 = STATE_VISIBLE | STATE_FOCUSED | STATE_DISABLED | STATE_CHECKED | STATE_SELECTED;
