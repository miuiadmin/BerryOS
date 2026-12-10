//! berry-pack —— 内容定义分块去重加密库的纯核（backup-sync 总体设计契约二：
//! `.agents/plans/backup-sync/design.md`「客户端零知识端到端加密增量备份
//! 契约」）。
//!
//! `backupd` 备份流的四个纯核，本 crate 只做判定与布局，不做执行：
//!
//! - [`cdc`]（流程图的分块级）：内容定义分块器——滚动哈希加归一化切点
//!   （FastCDC 一族），均值 64KiB 为契约钉值；流式喂入、不缓存已切块；抗
//!   插入移位。
//! - [`treediff`]（条款 1）：代数差量剪枝核——自水位沿抽象树下钻，子树最
//!   大代数不大于水位的整枝剪掉，只收改动 Extent；「不扫全盘」以访问节点
//!   计数钉板。
//! - [`envelope`]（条款 2）：零知识信封布局与文件名长度填充——**草案 v1、
//!   非冻结面**；认证加密以注入的 `Aead`（`seal`、`open` 两口）出现，本
//!   crate 不含密码原语。
//! - [`triage`]（条款 3）：沙箱排除与重封装分诊核——可再生缓存与硬件绑定
//!   私钥排除，带策略的密钥只产重封装迁出请求，其余纳入。
//!
//! 家族形态照 berry-aiproto：纯函数、零 unsafe、零依赖、零 IO、零分配。
//! 时间无关、不读钟；不碰内核、ABI、外部依赖、`BerryFS`、`keystored` 与哈
//! 密加密原语本体。`cfg_attr(not(test), no_std)`：库本体 no_std（workspace
//! none-target 全量构建可编），test 构建放开 std 仅为测试挂具。消费 =
//! backupd 备份流（后续刀；首刀纯新增不动消费面）。

#![cfg_attr(not(test), no_std)]

pub mod cdc;
pub mod envelope;
pub mod treediff;
pub mod triage;
