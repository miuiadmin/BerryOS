//! berry-cas —— 内容寻址块池的纯核 crate（pkgmgr 总体设计契约一：
//! `.agents/plans/pkgmgr/design.md`「流式 Merkle 验签安装与全局内容寻址去重」）。两个模块：
//! [`merkle`] 是流式 Merkle 验证核——「零整包临时副本」的算法面；[`registry`] 是引用登记簿与路径
//! 拼装。家族形态照 berry-aiproto：零 unsafe、零 IO、零堆分配；唯一的依赖是仓内的 berry-crypto（哈希）。
//! `cfg_attr(not(test), no_std)`：库本体 no_std（workspace none-target 全量构建可编），test 构建放开 std
//! 仅为测试挂具。host 测试经 justfile test-host 显式行跑。
//!
//! ## 钉值（v1）
//!
//! - 单块 [`BLOCK`]，64KiB。
//! - `.sig` 信封小于 [`SIG_MAX`]，64KiB；判断用 [`envelope_fits`]。
//!
//! ## 树形（v1）
//!
//! - 二叉树，叶序即块号序：第 i 块是第 i 片叶。
//! - 叶哈希是 `digest256(块体)`，不加前缀——叶哈希就是块在块池里的键（契约一条款 2 以它
//!   为键）。
//! - 内节点哈希是 `digest256(0x01 ‖ 左 ‖ 右)`。一字节的域分隔前缀让叶与内节点不会混：
//!   叶的前像是 32 字节，内节点的前像是 65 字节、首字节是 `0x01`。
//! - 叶数不是 2 的幂时不补叶、不复制，奇数节点原样上提。折法与 Certificate Transparency
//!   的树哈希定义（RFC 6962 第 2.1 节）同形：n 大于 1 时取小于 n 的最大的 2 的幂 k，根是
//!   节点（前 k 片叶的根，其余叶的根）。与它的两处不同：叶不加 `0x00` 前缀；空树的根是
//!   `digest256(空)`。
//! - 状态只留峰：已接受 k 块时留 k 的二进制里置位个数那么多的节点哈希，各是一棵满子树的
//!   根；每接受一块只动其中 O(log n) 个。验证器比一块还小，不留块体。
//! - 追加一片叶不改已有的峰的含义，所以已接受的前缀不用重算——坏块重拉之后接着喂就行。
//!
//! ## 登记簿（v1）
//!
//! - 契约一条款 2 的引用登记簿在 [`registry`]：以 32 字节块哈希为键，一个键一个物理条目，带引用计数。
//! - 安装与卸载都按一组键走，整笔生效：先全核一遍，有一个键不行就整笔拒、什么都不动；同一组里重复的键只算一次。
//! - 引用归零的条目留在表里、列进可回收清单；再装同一块时条目复活，不会开出第二个物理条目。块池回收了之后
//!   调 `remove` 把条目摘掉。
//! - 递减不认识的键、递减引用已是零的键都拒：计数永不为负。
//! - 多用户的安装位是另一张表（用户号加应用号），不动物理条目。
//! - 三条路径在这里拼、别处不拼：块池 `/data/pkg/cas/<哈希>`、版本视图 `/app/pkg/<应用号>@<版本号>/`、
//!   安装位 `/data/user/<用户号>/app/<应用号>`。名字只许字母、数字、点、下划线与连字符，不许有 `@` 与 `/`。
//! - 定长、不分配：容量由类型参数给，查找是线性扫。
//!
//! ## 分工
//!
//! - `.sig` 信封与树头表的验签走 `berry-crypto::admit::verify_signed`；本 crate 只收已经验过
//!   的根。
//! - 树头表（每块的叶哈希）本身的可信度由根担保：喂进来的叶哈希逐片折进树里，块齐之后折出
//!   的根等于已签名的根，表才是真的。表被动过时单块可能当场通过，最后一定对不上根。
//! - 块体的大小、有没有压缩，本 crate 不判断：哈希取材随调用方所喂。
//! - 压缩算法与 `.bap` v2 块格式的定版归 owner。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod merkle;
pub mod registry;

pub use merkle::{Outcome, Peaks, Status, Verifier};
pub use registry::{cas_path, name_ok, user_app, version_view, Block, Error, Registry, UserRef};

/// 单块的大小：64KiB。
pub const BLOCK: usize = 64 * 1024;

/// `.sig` 信封必须小于这个数：64KiB。
pub const SIG_MAX: usize = 64 * 1024;

/// `.sig` 信封够不够小：长度必须小于 [`SIG_MAX`]。
pub const fn envelope_fits(len: usize) -> bool {
    len < SIG_MAX
}
