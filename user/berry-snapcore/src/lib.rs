//! berry-snapcore —— 备份快照协调纯核（backup-sync 总体设计契约一：
//! `.agents/plans/backup-sync/design.md`「零停顿 $O(1)$ 一致性快照捕获」的
//! 条款 1 与条款 2）。
//!
//! `backupd` 打快照前的两件事，本 crate 只做判定，不做执行：
//!
//! - [`quiesce`]（条款 1）：静默握手状态机。后台已冻结应用保持静止是 am
//!   侧给的前置事实；有唯一前台应用时下发检查点通知并限时 50ms 等刷空确认，
//!   确认到达或到时之后才发 `CREATE_RO_SNAPSHOT(gen_id)` 意图并转入后台
//!   遍历；无前台应用则跳过通知直接打点。
//! - [`anchor`]（条款 2）：升级锚点保留策略核。跨主版本 OTA 升级前必钉本地
//!   快照锚点，72 小时窗内恒保留并作应用沙箱数据的回指目标，满窗列后台
//!   释放候选。
//!
//! 家族形态照 berry-aiproto：纯函数、零 unsafe、零依赖、零 IO、零分配。
//! **时间与事件由调用方给**——库不读钟、不碰 BerryFS、不碰 am 的冻结机制、
//! 不碰 OTA 面；快照原语与只读树遍历的执行面归 kernel lane（同节第三条）。
//! 出界一律 loud 拒（[`Result`]），时间算术全程 `checked`（回绕出来的不是
//! 任何时刻）。`cfg_attr(not(test), no_std)`：库本体 no_std（workspace
//! none-target 全量构建可编），test 构建放开 std 仅为测试挂具。消费 =
//! backupd（后续刀；本刀纯新增 crate 不动消费面）。
//!
//! ## 不执法面（如实）
//!
//! - 超时之后要不要照样打点：取舍契约未写，状态机只如实暴露超时
//!   （[`quiesce::Phase::TimedOut`]），不替调用方定。
//! - 释放候选只是「可以释放」的许可：历史 CoW 差量块真正下放归 BerryFS 的
//!   引用计数，本库只把不再被引用的块筛出来（[`anchor::for_each_releasable_block`]）。
//! - 前台应用的标识是调用方的不透明句柄（`&str`），库不看其形态。

#![cfg_attr(not(test), no_std)]

pub mod anchor;
pub mod quiesce;
