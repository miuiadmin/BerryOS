//! berry-crdt —— 无冲突复制数据类型（CRDT）纯函数 crate（backup-sync 总体
//! 设计契约四：`.agents/plans/backup-sync/design.md`「多端无冲突状态实时
//! 同步」——穿戴、手机与 PC 间高频同步的结构化小数据〔系统设置项、日程待办、
//! 备忘录、标签页与密码库〕离线各自编辑，交换之后在数学上保证强最终一致，
//! 不产生「冲突副本」）。本节三样：[`LwwSet`]（LWW-Element-Set，后写者胜）、
//! [`OrSet`]（OR-Set，加胜的观察删除集）与 [`TextSeq`]（文本序列，RGA），外加以
//! [`OpLog`] 把三型的操作记成日志、按对端水位出差量；另给一枚 [`Clock`]（Lamport
//! 逻辑时钟）——库不读钟，时间戳由调用方给。家族形态
//! 照 berry-aiproto〔纯函数、零 unsafe、零依赖、零 IO〕；状态天然随操作增长，
//! 故放开 `alloc`〔集合两型只用 `BTreeMap` 与 `BTreeSet`，不引哈希表——同一批操作在
//! 任意副本上落成同一棵有序树，状态逐字相等可以直接判相等；文本与日志用 `Vec`〕；
//! `cfg_attr(not(test), no_std)`：库本体 no_std（workspace none-target 全量
//! 构建可编），test 构建放开 std 仅为测试挂具。host 测试经 justfile test-host
//! 显式行跑。
//!
//! ## 戳与裁决序
//!
//! - 每次操作带一枚 [`Stamp`]：调用方给的时间戳，加发起副本的副本号。库不读
//!   时钟。时间戳要满足因果——一笔操作的时间戳大于发起副本当时见过的所有时间
//!   （Lamport 时钟，见 [`Clock`]）：文本序列靠它保住插入位置。两个集合型只
//!   要求时间戳在本副本内单调；不满足因果时照样收敛，只是后写者胜的裁决会偏离
//!   真实先后。副本号由调用方全局唯一分配。
//! - [`Stamp`] 的全序按字段先后：时间戳大者胜，时间戳相同取副本号序（副本号
//!   大者胜）——契约没写 LWW 的平局裁决，定在这里。两枚戳完全相同（同副本同
//!   时间戳）是同一笔操作。
//! - [`LwwSet`]：每个元素各记见过的最晚一枚加戳与最晚一枚删戳，加戳大于删戳
//!   即在席；两戳完全相同时删胜。迟到的旧操作（戳不晚于已见过的记录）不改
//!   状态；迟到的删（删戳不晚于加戳）不盖过更新的加。
//! - [`OrSet`]：每次加立一枚新令牌（就是那笔操作的戳）；删只针对令牌——删掉
//!   本副本当下观察到的令牌，它们进墓碑。并发的「一加一删」之后元素仍在（加
//!   胜），删后再加不丢元素。删除操作带上它删掉的令牌，在别的副本经
//!   [`OrSet::remove_tokens`] 重放：令牌一律进墓碑，哪怕那里的加还没到——所以
//!   重放不依赖到达次序。
//! - [`TextSeq`]：每个字符是一枚原子，记前驱与戳；原子紧跟前驱，同一个前驱下
//!   的插入按戳从大到小排，连各自的后代一起；删除只打墓碑，墓碑留在原位。
//!
//! ## 不执法面
//!
//! - 库不查时间戳是否满足因果，也不比较不同副本的真实时序，只按戳的全序裁决。
//! - 墓碑与被压过的旧记录不回收（留戳才有收敛保证）；压缩与快照归后续刀。
//! - 传输与加密归 `berry-link`；本节的三条到此齐了，Op-Log 的布局见下。
//!
//! ## Op-Log 的二进制布局（草案 v1、非冻结面）
//!
//! 消费方（`backupd`）还没立，布局在接线之前仍可以改；一改就升 [`VERSION`]，旧版本
//! 的消息按消息头拒。多字节整数一律小端。
//!
//! - 消息：魔数 `BO` 两字节、版本一字节（现为 1），其后零条或多条记录首尾相接。
//!   差量消息与全量消息同一个形，只是记录少一些。
//! - 记录：类型一字节、副本号四字节、序号八字节（合起来是这枚操作的戳），其后按
//!   类型：
//!   - LWW 加（`0x01`）、LWW 删（`0x02`）、OR-Set 加（`0x03`）：元素长度两字节、元素。
//!   - OR-Set 删（`0x04`）：元素长度两字节、元素、令牌数两字节、令牌（每枚是副本号
//!     四字节加序号八字节）。
//!   - 文本插入（`0x05`）：有没有前驱一字节（0 或 1）、有则前驱十二字节、字符的
//!     Unicode 码点四字节。
//!   - 文本删（`0x06`）：被删原子十二字节。
//! - 上限：元素 [`MAX_ELEM`] 字节、一条删除 [`MAX_TOKENS`] 枚令牌；越界算畸形。
//! - 畸形见 [`Malformed`]：消息头不对、记录截断、类型不认识、越界、码点不合法、
//!   前驱标志不是 0 或 1。
//! - 水位按戳的序号算：对端水位是「每个副本已见的最大序号」，差量只带序号更大的
//!   操作。同一副本的序号因此要递增着记进日志——Lamport 时间戳在同一副本内严格
//!   递增，正好合用。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

extern crate alloc;

mod clock;
mod lww;
mod oplog;
mod orset;
mod text;

pub use clock::Clock;
pub use lww::LwwSet;
pub use oplog::{
    encode_op, header, parse, Malformed, Op, OpLog, Records, State, TokenIter, Tokens, Watermark, MAGIC, MAX_ELEM,
    MAX_TOKENS, VERSION,
};
pub use orset::OrSet;
pub use text::TextSeq;

/// 副本号：调用方全局唯一分配（从 0 起），兼作时间戳平局时的裁决序。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReplicaId(pub u32);

/// 一次操作的戳：调用方给的时间戳，加发起本笔操作的副本的副本号。库不读时钟。
///
/// 全序按字段先后：时间戳大者胜，时间戳相同取副本号序。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Stamp {
    /// 调用方给的时间戳。文本序列要求它满足因果（大于发起副本见过的所有戳，取
    /// Lamport 时钟）；两个集合型只要求在本副本内单调。
    pub ts: u64,
    /// 发起本笔操作的副本。
    pub replica: ReplicaId,
}

impl Stamp {
    /// 组一枚戳。
    pub const fn new(replica: ReplicaId, ts: u64) -> Self {
        Self { ts, replica }
    }
}
