//! berry-polface —— policy O(1) 快照查表数学 + SchedAttr 位选律纯函数面（W3-Q20）。
//!
//! **动机**：v1.3 策略注入三槽 RCU 换表（`sched/src/policy.rs`）的查表数学
//! ——黄金比例乘移散列、开放寻址线性探测缺席判、first-wins 插入/窗满拒收、
//! EPP 两位打包——与 `kernel/src/process.rs` 的 SchedAttr 默认∪覆盖位选律，
//! 此前只活在各自模块里（sched 依赖 HAL global_asm 只 aarch64-unknown-none
//! 可编、process.rs 在 kernel crate 同样 host 不可达），host 测不可达、ktest
//! 只覆盖 boot 相。散列分布律、探测窗不变式（「键在槽 i 当且仅当其探测序列
//! 0..i 全被占」——空槽早退可靠性的根）、重复键 first-wins、TBL_MAX 截尾、
//! 位选律 FREEZE_READY 特判的回归面需要一张 host 可测的**钉板**：本 crate
//! 把这些数学按值域抽成纯函数 + 表驱动测试，`sched`/`kernel` 侧消费同一
//! 函数（零第二实现——抽离即唯一事实源，非镜像；bandface/dtbface 同款
//! 纪律，先例族第 14 件）。
//!
//! 抽离面（与消费侧逐字对齐，改这里的语义 = 改消费侧行为）：
//! - [`BUCKETS`]/[`PROBE_MAX`]/[`TBL_MAX`]/[`WEIGHT_MAX`]/[`KEY_EMPTY`]/
//!   [`EPP_HAS`]/[`EPP_VAL`]:常量族单源（自 sched/src/policy.rs 迁此，sched
//!   `pub use` re-export——既有引用路径零改动）。
//! - [`bucket_of`]:黄金比例乘移散列（乘 2^64/φ 取高 8 位 = 桶号；`>> 56`
//!   与 BUCKETS = 2^8 绑定）。
//! - [`lookup_o1`]:开放寻址线性探测查表——命中返槽、空槽早退（缺席判定
//!   可靠性根 = 插入与查表同窗同序列）、窗尽保守缺席。
//! - [`snap_insert`]:快照插槽——重复键 first-wins / 首个空槽写入 /
//!   窗满拒收；返回 [`InsertOut`] 三态 + build 点夹紧。
//! - [`epp_pack`]/[`epp_unpack`]:EPP 两位打包律（bit0 = 有无覆盖，bit1 =
//!   取值——`Option<EppHint>` 的两位表示）。
//! - [`SchedAttr`]/[`SA_FLAG_*`]:调度属性声明与 flags 位（自 kernel
//!   process.rs 单源迁此，kernel re-export——ABI §7.2 位词汇表）+ 默认∪
//!   覆盖位选律 [`SchedAttr::merge`]（FREEZE_READY 只可能来自 Thread 覆盖
//!   ——over 未置位即从 out 清除的特判）。
//! - [`HazardGate`]:多槽换表 hazard-lite 并发协议律（读者验证环/写者
//!   避让扫描/发布定序——调度终窗第一刀新增，sched policy.rs shadow 谱系
//!   消费；host 线程竞争钉板在测试面）。
//!
//! 与冻结面的关系：SNAPS/SHD `static mut` 槽静态区 + POLICY_LOCK + promote
//! 4KiB 受控拷贝留 sched（纪律不变）——本面钉「表怎么散列/怎么探测/怎么
//! 插/属性怎么合」的数定律，不钉槽存储。**换表并发协议律例外单源在此**
//! （调度终窗第一刀，SMP-01 §5.1）：[`HazardGate`]（读者 hazard 验证环 +
//! 写者避让扫描 + 发布定序——shadow 侧撕裂窗闭合件）协议判定律单源在
//! 本面、host 线程竞争可测（sched 依赖 HAL 只 aarch64 可编——先例族
//! W3-Q20 同款「抽离即唯一事实源」纪律）；槽数据静态区与裸指针 SAFETY
//! 仍留消费侧。EppHint 单源在 berry-iprofile（W3-Q1），本 crate 消费不
//! 二写。
//!
//! **测试向量钉板纪律**：散列锚点值（如 key 1 → 158、key 2 → 60）是把
//! `0x9E3779B97F4A7C15` 乘移律冻结进测试——改散列常量/移位量而不改锚点
//! = 测试必红，锚点即散列指纹。
//!
//! 钉板向量（先经独立 Python 仿真验证再落测试）：饱和窗组 = keys
//! [112,201,57,146,2,91,324,36]（桶 56..=63 每桶恰一键，八插后窗 56..=63
//! 全占）；窗满 victim = 345（桶 56，探测序列全占 → 窗尽缺席 + 插入
//! ProbeFull）；回绕组 = 233（桶 0）/144（桶 255）/377（桶 255，回绕落
//! 槽 1）；早退缺席 = 1313（桶 122，槽 126 空早退）。

#![cfg_attr(not(test), no_std)]

use berry_iprofile::EppHint;
// 换表槽门协议面（HazardGate）——core 原子族，no_std/host 双可编。
use core::sync::atomic::{fence, AtomicU8, Ordering};

// ---------------------------------------------------------------------------
// 常量族（单源迁此——sched policy.rs / kernel process.rs re-export）
// ---------------------------------------------------------------------------

/// 快照桶数（2^8——与 [`bucket_of`] 的移位量 56 绑定，改桶数须同步改散列）。
pub const BUCKETS: usize = 256;
/// 开放寻址线性探测步数上界（首桶 + 7 步；插入/查表同窗——插入必落在查表
/// 窗内，查表遇空槽早退才可靠，见 [`lookup_o1`]）。
pub const PROBE_MAX: usize = 8;
/// 单次绑定收表上限（装载因子 ≤ 50%——线性探测聚簇概率的上界控制）。
pub const TBL_MAX: usize = 128;
/// 权重微调包络（±）：注入值由内核**夹紧**到本界内（动作空间③的 min/max
/// 夹紧——包络是内核执法，不信任注入方自律）。
pub const WEIGHT_MAX: i32 = 64;

/// [`Slot::key`] 的空槽哨兵：0 = 空槽（`key == 0` 不可注入——内核任务
/// `proc_tag = 0` 本就不可注入，注入条目带 0 键直接丢弃）。
pub const KEY_EMPTY: u64 = 0;

/// [`Slot::epp_flags`] 位定义：bit0 = 带 EPP 覆盖，bit1 = EPP 取值
/// （0 = Efficiency / 1 = Perf）——`Option<EppHint>` 的两位打包。
pub const EPP_HAS: u8 = 1 << 0;
pub const EPP_VAL: u8 = 1 << 1;

/// [`Slot::band`] 的「无意见」值（M4 band 选择位——ADR #42 第二段骨架，
/// 2026-11-15）：0 = 不选带（缺省，与 placement 的 0 词汇同形）；有效域 =
/// ×4 现役带 id 0x01..=0x04（带键 = intent 编码，`berry-iprofile::
/// band_enabled`/`band_id_of_intent` 单源；0x05 冻结、0x00 无专带）。
/// **纯数据位**：本 crate 只存取不执法——词汇执法与写路径随 v3
/// `policy_bind` 协议落（v1 内核 ABI `PolicyEntryABI._rsv` 仍整 16 位保留
/// 且非零拒收，布局兼容不破：band 落偏移 14 = 旧 `_rsv` 低字节）。
pub const BAND_SEL_NONE: u8 = 0;

/// 桶数须为 2 的幂（探测用 `& (BUCKETS-1)` 回绕 + 散列取高 log2 位）。
const _: () = assert!(BUCKETS.is_power_of_two());

// ---------------------------------------------------------------------------
// 槽与快照值形（#[repr(C)]：槽内 key 落偏移 0，可按位审计）
// ---------------------------------------------------------------------------

/// 快照槽：一条指令的扁平表示（16 字节）。`key == 0` = 空槽。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Slot {
    pub key: u64,
    pub weight: i32,
    pub placement: u8,
    /// bit0 = has_epp，bit1 = epp_val（见 [`EPP_HAS`]/[`EPP_VAL`]）。
    pub epp_flags: u8,
    /// band 选择位（偏移 14；见 [`BAND_SEL_NONE`]——M4 骨架预留，v1 写
    /// 路恒 0）。
    pub band: u8,
    /// 保留（偏移 15；v3 协议扩位继续自此处取字节——band 取走旧 `_rsv`
    /// 低字节后余一字节）。
    pub _rsv: u8,
}

/// 槽尺寸钉板：band 位自旧 `_rsv: u16` 取低字节，16B 布局与既有
/// `PolicyEntryABI` 镜像（kernel syscall.rs）保持兼容——扩位不扩槽。
const _: () = assert!(core::mem::size_of::<Slot>() == 16);

impl Slot {
    /// 空槽（const 语境可用的全零字面量）。
    pub const EMPTY: Slot = Slot {
        key: KEY_EMPTY,
        weight: 0,
        placement: 0,
        epp_flags: 0,
        band: BAND_SEL_NONE,
        _rsv: 0,
    };
}

/// 快照槽数组形（固定容量 [`BUCKETS`]）——插入/查表操作的值域载体。
/// gen/count 等 meta 字段不属查表数学面，留消费侧 `Snap` 壳。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slots {
    pub slots: [Slot; BUCKETS],
}

impl Slots {
    /// 全空槽表。
    pub const fn empty() -> Slots {
        Slots { slots: [Slot::EMPTY; BUCKETS] }
    }
}

// ---------------------------------------------------------------------------
// 散列与查表数学（单源——sched policy.rs 消费）
// ---------------------------------------------------------------------------

/// 黄金比例乘移散列（乘 2^64/φ 取高 8 位 = 桶号）：键位（指针/标签）
/// 分布不均也摊平；`>> 56` 与 [`BUCKETS`] = 2^8 绑定。
#[inline]
pub fn bucket_of(key: u64) -> usize {
    (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as usize
}

/// O(1) 查表原语（切片形）：开放寻址线性探测，≤[`PROBE_MAX`] 步；`key
/// == 0`（空槽哨兵）早退。**空槽早退可靠性**：插入与查表走同一探测序列、
/// 插入落**首个**空槽 → 键在槽 i 当且仅当其探测序列 0..i 全被占——查表
/// 先遇空槽即可断缺席。返命中槽下标（消费侧零拷贝取引用/值的自由面）。
pub fn lookup_slot_idx(slots: &[Slot], key: u64) -> Option<usize> {
    if key == KEY_EMPTY {
        return None; // 哨兵键：不可注入
    }
    let mut idx = bucket_of(key);
    for _ in 0..PROBE_MAX {
        let slot = &slots[idx];
        if slot.key == key {
            return Some(idx);
        }
        if slot.key == KEY_EMPTY {
            return None; // 探测序列遇空槽 → 键必不在表内（见上不变式）
        }
        idx = (idx + 1) & (BUCKETS - 1); // 2 的幂回绕（无除法）
    }
    None // 探测窗尽（表聚簇超窗）——缺席判定的保守侧
}

/// O(1) 查表（[`Slots`] 值形包装——探测环单源 [`lookup_slot_idx`]）。
pub fn lookup_o1(t: &Slots, key: u64) -> Option<Slot> {
    lookup_slot_idx(&t.slots, key).map(|i| t.slots[i])
}

/// [`snap_insert`] 三态出（消费侧按态入账 REJECT_* 计数器）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertOut {
    /// 真插入：build 点夹紧后的权重（第一道；消费点再夹——三点执法）。
    Inserted { weight: i32 },
    /// 重复键：first-wins 拒（旧线性扫 `find` 语义保持）。
    Duplicate,
    /// 探测窗满：拒收（O(1) 查表上界的代价面）。
    ProbeFull,
}

/// 快照插槽原语（切片形）：探测窗内首个空槽写入；重复键 first-wins；窗满
/// 拒收。消费侧按 [`InsertOut`] 三态入账（REJECT_PROBE_FULL/CLAMP_WEIGHT
/// 归 sched 原子账——纯面无存储）。band 选择位原样透存（词汇执法不在本面
/// ——v1 写路恒 [`BAND_SEL_NONE`]，v3 `policy_bind` 协议开写真值）。
pub fn insert_slot(
    slots: &mut [Slot],
    key: u64,
    weight: i32,
    placement: u8,
    band: u8,
    epp: Option<EppHint>,
) -> InsertOut {
    let mut idx = bucket_of(key);
    for _ in 0..PROBE_MAX {
        let slot = &mut slots[idx];
        if slot.key == key {
            return InsertOut::Duplicate; // 重复键：先到先得
        }
        if slot.key == KEY_EMPTY {
            slot.key = key;
            // build 点夹紧（第一道；消费点 apply/weight_of 再夹——三点执法）。
            let clamped = weight.clamp(-WEIGHT_MAX, WEIGHT_MAX);
            slot.weight = clamped;
            slot.placement = placement;
            slot.band = band;
            slot.epp_flags = epp_pack(epp);
            return InsertOut::Inserted { weight: clamped };
        }
        idx = (idx + 1) & (BUCKETS - 1); // 2 的幂回绕（无除法）
    }
    InsertOut::ProbeFull // 探测窗满：拒收
}

/// [`Slots`] 值形包装（插入环单源 [`insert_slot`]）。
pub fn snap_insert(
    t: &mut Slots,
    key: u64,
    weight: i32,
    placement: u8,
    band: u8,
    epp: Option<EppHint>,
) -> InsertOut {
    insert_slot(&mut t.slots, key, weight, placement, band, epp)
}

/// EPP 两位打包律：`None` → 0 / `Some(Efficiency)` → [`EPP_HAS`] /
/// `Some(Perf)` → `EPP_HAS | EPP_VAL`。
#[inline]
pub fn epp_pack(e: Option<EppHint>) -> u8 {
    match e {
        None => 0,
        Some(EppHint::Efficiency) => EPP_HAS,
        Some(EppHint::Perf) => EPP_HAS | EPP_VAL,
    }
}

/// EPP 两位解包律（打包的逆——三位词汇 0 / EPP_HAS / EPP_HAS|EPP_VAL）。
#[inline]
pub fn epp_unpack(flags: u8) -> Option<EppHint> {
    if flags & EPP_HAS == 0 {
        None
    } else if flags & EPP_VAL != 0 {
        Some(EppHint::Perf)
    } else {
        Some(EppHint::Efficiency)
    }
}

// ---------------------------------------------------------------------------
// SchedAttr 位选律（单源迁此——kernel process.rs re-export）
// ---------------------------------------------------------------------------

/// 1.1/S1：调度属性声明（ABI `berry_sched_attr` 的内核侧浓缩——布局字段
/// 见 `调点调度-v1.1.md` §7.2；`flags=0` = 清除覆盖/回继承）。
///
/// `Process` 持有的是该进程线程的默认值；`Thread` 持有的是覆盖值。S2/S5
/// 消费侧（weight/intent/policy/deadline）从 **effective**（默认 ∪ 覆盖）
/// 读取；S1 只存不执法。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SchedAttr {
    /// 生效字段位（bit0 weight / bit1 intent / bit2 policy / bit3 freeze_clock /
    /// bit4 FREEZE_READY / bit5 reserve / bit6 deadline / bit7 budget）。
    pub flags: u16,
    pub weight: u32,
    pub policy: u8,
    pub intent: u8,
    pub freeze_clock: u8,
    /// K4 刀 1：AI 负载阶段类（wire 字节 15——原 `reserved0`，老程序恒 0 = None）。
    /// 0 None / 1 Compute / 2 MemoryBound / 3 IoBound / 4 Display。生效位 `SA_FLAG_PHASE`（bit 8）。
    /// 与 `intent`（时效意图）正交：intent 说"多急"，phase 说"在干什么"。
    pub phase: u8,
    pub min_ns: u64,
    pub max_ns: u64,
    pub deadline_ns: u64,
    pub budget_ns: u64,
    pub period_ns: u64,
    /// CPU 亲和掩码（bit i = 可在 CPU i 运行；0 = 无约束）。生效位 `SA_FLAG_AFFINITY`（bit 9）。
    /// **wire v2**：位于 v1 布局（56B）之后的字节 56..60（LE u32）；v1 程序 size=56 不带此字段。
    /// 内核语义：`place()`/唤醒选核/偷取目标三处与 online ∩ EAS 候选取交集，全空时回退 mask
    /// 内最闲核（亲和是硬约束，EAS 是偏好）。与 `spread`（可跨核）正交：spread=false 的任务
    /// 恒 CPU0，亲和位被忽略。
    pub affinity: u32,
}

/// `SchedAttr.flags` 位（ABI §7.2；与 berry-sys 侧同名位语义一致）。
pub const SA_FLAG_WEIGHT: u16 = 1 << 0;
pub const SA_FLAG_INTENT: u16 = 1 << 1;
pub const SA_FLAG_POLICY: u16 = 1 << 2;
pub const SA_FLAG_FREEZE_CLOCK: u16 = 1 << 3;
pub const SA_FLAG_FREEZE_READY: u16 = 1 << 4;
pub const SA_FLAG_RESERVE: u16 = 1 << 5;
pub const SA_FLAG_DEADLINE: u16 = 1 << 6;
pub const SA_FLAG_BUDGET: u16 = 1 << 7;
/// K4 刀 1：`phase` 字段生效位（bit 8——byte 15 的 pad 零成本激活，56B 不动）。
pub const SA_FLAG_PHASE: u16 = 1 << 8;
/// CPU 亲和生效位（wire v2：字节 56..60 = `affinity`）。
pub const SA_FLAG_AFFINITY: u16 = 1 << 9;
/// wire v1 布局长（老程序 `size`）。
pub const SCHED_ATTR_V1_SIZE: usize = 56;
/// wire v2 布局长（v1 + affinity u32 + 4B 保留恒 0）。
pub const SCHED_ATTR_V2_SIZE: usize = 64;

/// K4 刀 1：`SchedAttr.phase` 合法上界（含）。
pub const SA_PHASE_MAX: u8 = 4;
pub const SA_PHASE_NONE: u8 = 0;
pub const SA_PHASE_COMPUTE: u8 = 1;
pub const SA_PHASE_MEMORY_BOUND: u8 = 2;
pub const SA_PHASE_IO_BOUND: u8 = 3;
pub const SA_PHASE_DISPLAY: u8 = 4;

impl SchedAttr {
    /// Process 默认 ∪ Thread 覆盖：位置位取覆盖值，未置位继承默认；
    /// FREEZE_READY 只可能来自 Thread 覆盖（Process 声明该位非法）。
    pub fn merge(base: Self, over: Self) -> Self {
        let mut out = base;
        out.flags |= over.flags;
        if over.flags & SA_FLAG_WEIGHT != 0 { out.weight = over.weight; }
        if over.flags & SA_FLAG_INTENT != 0 { out.intent = over.intent; }
        if over.flags & SA_FLAG_POLICY != 0 { out.policy = over.policy; }
        if over.flags & SA_FLAG_FREEZE_CLOCK != 0 { out.freeze_clock = over.freeze_clock; }
        if over.flags & SA_FLAG_PHASE != 0 { out.phase = over.phase; }
        if over.flags & SA_FLAG_AFFINITY != 0 { out.affinity = over.affinity; }
        if over.flags & SA_FLAG_RESERVE != 0 {
            out.min_ns = over.min_ns;
            out.max_ns = over.max_ns;
        }
        if over.flags & SA_FLAG_DEADLINE != 0 { out.deadline_ns = over.deadline_ns; }
        if over.flags & SA_FLAG_BUDGET != 0 {
            out.budget_ns = over.budget_ns;
            out.period_ns = over.period_ns;
        }
        if over.flags & SA_FLAG_FREEZE_READY == 0 {
            out.flags &= !SA_FLAG_FREEZE_READY;
        }
        out
    }
}

// ---------------------------------------------------------------------------
// 换表槽门 hazard-lite 协议面（调度终窗第一刀——SMP-01 §5.1 shadow 缺口闭合）
// ---------------------------------------------------------------------------

/// hazard 位「未在读」哨兵：0xFF，远离槽号值域（0..=2）——写者扫描视同
/// 「该核未在读」。
const GATE_NONE: u8 = 0xFF;

/// 多槽 RCU 式换表的**并发协议判定律**单源（读者验证环 + 写者避让扫描 +
/// 发布定序）——槽存储本身留消费侧（`sched/src/policy.rs` 的 SNAPS/SHD
/// 静态区），本结构只持协调状态（活跃槽号 + 每核 hazard 位），全部公共
/// 方法零 `unsafe`（裸指针/槽解引用的 SAFETY 由消费侧挂——静态区纪律
/// 不越 crate 边界）。
///
/// **读者协议** [`HazardGate::reader_enter`]（hazard-lite 验证环，模板 =
/// policy.rs `active_snap` 先例）：load(Acquire) 活跃槽 → hazard[cpu]
/// store(Release) 发布在读槽号 → fence(Acquire) → 复读验证活跃槽未在
/// 发布窗内翻转；翻了 = 发布迟到（写者背靠背换表可回收该槽——撕裂窗
/// 现场），换新槽号重发再验。单（串行）写者下活跃位静默期必至，环有限
/// 步收敛。
///
/// **写者协议** [`HazardGate::pick_write`] + [`HazardGate::publish`]（避让
/// 扫描，模板 = policy.rs `publish` 先例）：扫描跳过①当前活跃槽（新读者
/// 持续进入）②各核 hazard 位（读者出窗不清的简化下含最近用——陈旧位只
/// 让写者多避让一拍，不损正确性）；满覆盖即 panic 响（wedge 优于静默
/// 跨核腐坏——协议违约当场抓住）。写者须**串行**（消费侧 POLICY_LOCK
/// 持锁窗内调用）——避让判定与槽写入无 CAS 防线。`SLOTS=3`/`CPUS=2`
/// 形态下「活跃 1 + hazard 收敛 ≤2」恒有空闲（读窗串行形态两核 hazard
/// 收敛同槽——policy.rs 三件套②同款论证）。
///
/// **定序配对**（撕裂窗闭合的根）：读者先发 hazard 后读槽数据、写者先
/// 读 hazard 后写槽——hazard 位 store(Release)/load(Acquire) 与两侧
/// fence 使在窗读者的槽永不被写者选中复用；发布侧「槽写完 →
/// fence(Release) → active.store(Release)」与读者 Acquire 载入配对——
/// 见新槽号必见新槽内容。
///
/// 消费侧：sched policy.rs shadow 谱系（SHD 三槽区 + SHD_GATE）——
/// SMP-01 §5.1「shadow 侧 hazard 未覆盖」缺口的机制闭合件。
pub struct HazardGate<const SLOTS: usize, const CPUS: usize> {
    /// 当前活跃槽号（0..SLOTS）。发布序见类型注；读取 Acquire。
    active: AtomicU8,
    /// 每核在读槽号发布位（读者 store(Release)、写者 load(Acquire)）。
    hazard: [AtomicU8; CPUS],
}

impl<const SLOTS: usize, const CPUS: usize> HazardGate<SLOTS, CPUS> {
    /// 全新门：活跃槽 0、各核 hazard 空。
    pub const fn new() -> Self {
        assert!(SLOTS <= 255, "HazardGate 槽号值域 u8");
        HazardGate {
            active: AtomicU8::new(0),
            hazard: [const { AtomicU8::new(GATE_NONE) }; CPUS],
        }
    }

    /// 读者进窗（hazard-lite 验证环）：发布本核在读槽号并验证活跃槽未在
    /// 发布窗内翻转，返回可安全解引用的活跃槽号——**调用侧持此槽号读槽
    /// 数据的整个窗内，串行写者的 [`HazardGate::pick_write`] 恒避让本槽**。
    /// `cpu` 的拓扑外防御收敛在此收口（超界核号钳到最后一位）。
    pub fn reader_enter(&self, cpu: usize) -> u8 {
        let c = cpu.min(CPUS - 1);
        let mut idx = self.active.load(Ordering::Acquire);
        loop {
            // 发布：本核在读 idx（值域即槽号——写者扫描直接比对）。
            self.hazard[c].store(idx, Ordering::Release);
            // Wave 0 W0-5：StoreLoad 全序屏障——保证 hazard 发布在弱序架构上严格
            // 先于 active 重载，关闭 hazard pointer 理论窗口。
            reader_fence(self);
            // 验证：hazard 生效前活跃槽未翻转。翻转 ⇒ 换当前槽号重发；
            // 串行写者下活跃位静默期必至，环有限步收敛。
            let recheck = self.active.load(Ordering::Acquire);
            if recheck == idx {
                return idx;
            }
            idx = recheck;
        }
    }

    /// 写者选槽（避让扫描）：返回非活跃且无 hazard 的槽号。**须在写者
    /// 串行锁窗内调用**（消费侧 POLICY_LOCK）；满覆盖 = 协议违约，当场
    /// panic 响（同 policy.rs `publish` 的 expect 执法）。
    pub fn pick_write(&self) -> u8 {
        let active = self.active.load(Ordering::Relaxed); // 锁内单写者自见
        for i in 0..SLOTS as u8 {
            if i == active {
                continue; // 活跃槽：新读者持续进入，不可覆写
            }
            let mut in_use = false;
            for h in &self.hazard {
                if h.load(Ordering::Acquire) == i {
                    in_use = true; // 他核在用（不清简化下含最近用）
                    break;
                }
            }
            if !in_use {
                return i;
            }
        }
        panic!("HazardGate 满覆盖：活跃+hazard 阻塞全部槽 = 协议违约");
    }

    /// 写者发布：**槽数据写完后**调用——fence(Release) 定序 + 活跃位翻转
    /// （Release）。与 [`HazardGate::reader_enter`] 的 Acquire 载入配对：
    /// 见新槽号必见新槽内容。
    pub fn publish(&self, w: u8) {
        fence(Ordering::Release);
        self.active.store(w, Ordering::Release);
    }

    /// 测试观察口：各核 hazard 位快照（Relaxed——诊断面，无同步语义；
    /// 竞争测试的「轮制新鲜度」自旋判据）。
    #[cfg(test)]
    pub fn hazard_probe(&self) -> [u8; CPUS] {
        let mut out = [0u8; CPUS];
        for (i, h) in self.hazard.iter().enumerate() {
            out[i] = h.load(Ordering::Relaxed);
        }
        out
    }

    /// 测试观察口：当前活跃槽号（Relaxed——诊断面）。
    #[cfg(test)]
    pub fn active_probe(&self) -> u8 {
        self.active.load(Ordering::Relaxed)
    }
}

// ---------------------------------------------------------------------------
// 16 核嵌套/IRQ 安全引用计数槽门（#62 锁模型 Wave 1——单源并发协议原语）
// ---------------------------------------------------------------------------

/// 64B 缓存行对齐的每核槽引用计数表（消除跨核伪共享）。
#[repr(C, align(64))]
struct AlignedCpuSlotRefs<const SLOTS: usize>([AtomicU8; SLOTS]);

const _: () = assert!(core::mem::align_of::<AlignedCpuSlotRefs<3>>() == 64);

impl<const SLOTS: usize> AlignedCpuSlotRefs<SLOTS> {
    const fn new() -> Self {
        AlignedCpuSlotRefs([const { AtomicU8::new(0) }; SLOTS])
    }
}

/// 多槽 RCU 式换表的 **16 核嵌套/IRQ 安全引用计数槽门**单源（#62 锁模型 Wave 1）：
/// 读者经 [`RefCountHazardGate::reader_enter`] 按 `(cpu, slot)` 递增 64B 独立缓存行上的
/// 原子引用计数并执行 `SeqCst` Dekker 屏障复检活跃槽，出窗经 [`RefCountHazardGate::reader_exit`]
/// `Release` 递减——同核嵌套读或 IRQ 抢占跨活跃槽翻转时**同时保护外层与内层槽号**，彻底
/// 消除单槽位覆盖导致的外层失保窗口；哨兵活跃值（`>= SLOTS`）零占位快路径直接返 `None`。
///
/// 写者（消费侧须在串行写锁如 `POLICY_LOCK` 窗内调用）经 [`RefCountHazardGate::try_pick_write`]
/// 或 [`RefCountHazardGate::try_pick_write_with`] 发写侧 `SeqCst` Dekker 屏障并扫描全部核的
/// 引用计数，满覆盖时优雅返回 `None`（永不 panic）；槽内容写完后经 [`RefCountHazardGate::publish`]
/// 定序发布。全部公共方法零 `unsafe`、零堆分配、严格 `#![no_std]`。
///
/// **边界**：每核每槽的引用计数是 `u8`，同核同槽的嵌套深度上限 255——第 256 层进窗
/// 视同哨兵返回 `None`。满层的判法是先加后判：那一次递增会把计数从 255 绕到 0，随即
/// 减回 255——中间一瞬别核的写者若恰在扫描，看到的是本核没持有该槽（消费侧的读窗
/// 全程屏蔽中断，到不了第 256 层；原先的裸 `fetch_add` 则会停在 0）。放锁须与
/// 进窗配平、用同一个核号：多放一次在 debug 构建与宿主测试里当场断言响，release 下
/// 计数绕到 255、该槽从此恒「在用」（保守方向的坏法——写者最终恒得 `None`，不丢保护）。
pub struct RefCountHazardGate<const SLOTS: usize, const CPUS: usize> {
    /// 当前活跃槽号（`0..SLOTS`）或调用方哨兵值（`>= SLOTS`）。
    active: AtomicU8,
    /// 64B 缓存行对齐的每核每槽原子引用计数表。
    slot_refs: [AlignedCpuSlotRefs<SLOTS>; CPUS],
}

impl<const SLOTS: usize, const CPUS: usize> RefCountHazardGate<SLOTS, CPUS> {
    /// 构造门实例：`initial_active` 可为有效槽号（`0..SLOTS`）或哨兵值（`>= SLOTS`）。
    pub const fn new(initial_active: u8) -> Self {
        assert!(SLOTS <= 255, "RefCountHazardGate 槽号值域 u8");
        assert!(CPUS >= 1, "RefCountHazardGate 核数须 ≥ 1");
        RefCountHazardGate {
            active: AtomicU8::new(initial_active),
            slot_refs: [const { AlignedCpuSlotRefs::<SLOTS>::new() }; CPUS],
        }
    }

    /// 读取当前活跃槽号（Acquire 定序；哨兵值原样返回）。
    #[inline]
    pub fn active(&self) -> u8 {
        self.active.load(Ordering::Acquire)
    }

    /// 读者进窗：哨兵活跃值（`>= SLOTS`）零引用占位快路径直接返回 `None`；
    /// 否则递增 `slot_refs[c][idx]`（Acquire）+ `fence(SeqCst)` + 复检 `active`（Acquire），
    /// 未翻转返回 `Some(idx)`，翻转则 `Release` 回退引用计数并重试。
    ///
    /// 同核同槽嵌套满层（计数已是 255）同样返回 `None`：`fetch_add` 的返回值是递增前的
    /// 计数，判满不多花一次原子操作；常规路径上那个比较恒假。
    pub fn reader_enter(&self, cpu: usize) -> Option<u8> {
        let c = cpu.min(CPUS - 1);
        let mut idx = self.active.load(Ordering::Acquire);
        loop {
            if idx >= SLOTS as u8 {
                return None;
            }
            let cnt = &self.slot_refs[c].0[idx as usize];
            if cnt.fetch_add(1, Ordering::Acquire) == u8::MAX {
                // 满层：撤销这次递增（255 + 1 在 u8 里绕回 0，减回去仍是 255），视同哨兵。
                cnt.fetch_sub(1, Ordering::Release);
                return None;
            }
            reader_fence(self);
            let recheck = self.active.load(Ordering::Acquire);
            if recheck == idx {
                return Some(idx);
            }
            cnt.fetch_sub(1, Ordering::Release);
            idx = recheck;
        }
    }

    /// 读者出窗：若 `slot < SLOTS`，递减 `slot_refs[c][slot]`（Release），保证窗内
    /// 全部快照读先于引用计数归零对写者可见；越界/哨兵槽号安全空操作。
    ///
    /// 契约：`slot` 须是本核 [`RefCountHazardGate::reader_enter`] 返回过的 `Some` 值，
    /// 每次进窗恰放一次。计数本已是 0 还放 = 不配平——debug 构建断言响。
    #[inline]
    pub fn reader_exit(&self, cpu: usize, slot: u8) {
        if (slot as usize) < SLOTS {
            let c = cpu.min(CPUS - 1);
            let prev = self.slot_refs[c].0[slot as usize].fetch_sub(1, Ordering::Release);
            debug_assert!(
                prev > 0,
                "RefCountHazardGate::reader_exit：核 {cpu} 没持有槽 {slot}（多放一次，或进出用了不同的核号）"
            );
        }
    }

    /// 写者选槽（带附加阻断谓词）：先执行写侧 `fence(SeqCst)`（Dekker 配对屏障），
    /// 扫描 `0..SLOTS`，跳过当前活跃槽、跳过 `extra_blocked(i)` 为真的槽（如兼容旧
    /// `HAZARD[cpu]`）、跳过任意核 `slot_refs[c][i] > 0` 的槽；满覆盖返回 `None`，
    /// 永不 panic。调用契约：写者串行锁窗内。
    pub fn try_pick_write_with(&self, extra_blocked: impl Fn(u8) -> bool) -> Option<u8> {
        fence(Ordering::SeqCst);
        let active_idx = self.active.load(Ordering::Acquire);
        for i in 0..SLOTS as u8 {
            if i == active_idx || extra_blocked(i) {
                continue;
            }
            let mut in_use = false;
            for c in 0..CPUS {
                if self.slot_refs[c].0[i as usize].load(Ordering::Acquire) > 0 {
                    in_use = true;
                    break;
                }
            }
            if !in_use {
                return Some(i);
            }
        }
        None
    }

    /// 写者选槽（无附加阻断）：等价于 `self.try_pick_write_with(|_| false)`。
    #[inline]
    pub fn try_pick_write(&self) -> Option<u8> {
        self.try_pick_write_with(|_| false)
    }

    /// 写者发布：槽数据写完后调用——`fence(Release)` 定序 + `active.store(slot, Release)`。
    /// 亦可用于发布哨兵值（`>= SLOTS`）切回未绑定空态。
    #[inline]
    pub fn publish(&self, slot: u8) {
        fence(Ordering::Release);
        self.active.store(slot, Ordering::Release);
    }

    /// 测试观察口：读取 `(cpu, slot)` 当前引用计数（Relaxed 诊断面）。
    #[cfg(test)]
    pub fn slot_ref_probe(&self, cpu: usize, slot: u8) -> u8 {
        let c = cpu.min(CPUS - 1);
        self.slot_refs[c].0[slot as usize].load(Ordering::Relaxed)
    }
}

// ---------------------------------------------------------------------------
// 测试钩子：读者进窗途中翻转（仅 cfg(test)——非测试构建零代码）
// ---------------------------------------------------------------------------
// 读者进窗走到「引用已记（hazard 已发布）、还没复检活跃槽」的那一刻被调用。
//
// 「进窗途中翻转」的窗口只有几条指令宽，压测只能靠调度器碰运气撞上（实测一趟三五成、
// 风暴下七八成）；而两扇门的复检（HazardGate::reader_enter /
// RefCountHazardGate::reader_enter）恰恰是这个窗口唯一的闸：背靠背的第二次写已经把
// 读者脚下的槽扫成空闲、正要覆写，读者全靠这一眼复检换槽。钩子把这个窗口撑开成确定性
// 的——测试在这里发布新槽，等价于写者恰在此刻翻了表。线程局部：装在哪个线程上就只拦
// 那个线程，别的测试各跑各的。
#[cfg(test)]
thread_local! {
    static READER_MID_WINDOW: core::cell::Cell<Option<fn(&dyn MidWindowPublish)>> =
        const { core::cell::Cell::new(None) };
}

/// 钩子在读者线程上能做的唯一一件事：发布一个槽（等价于写者此刻翻表）。
#[cfg(test)]
pub(crate) trait MidWindowPublish {
    fn mid_window_publish(&self, slot: u8);
}

/// （仅测试）本线程接下来的每次读者进窗都在复检之前调用 `hook`，直到
/// [`disarm_reader_mid_window`]。
#[cfg(test)]
pub(crate) fn arm_reader_mid_window(hook: fn(&dyn MidWindowPublish)) {
    READER_MID_WINDOW.with(|c| c.set(Some(hook)));
}

/// （仅测试）收掉本线程的钩子。
#[cfg(test)]
pub(crate) fn disarm_reader_mid_window() {
    READER_MID_WINDOW.with(|c| c.set(None));
}

/// （仅测试）取本线程当前装着的钩子（没装就是 `None`）。
#[cfg(test)]
fn reader_mid_window() -> Option<fn(&dyn MidWindowPublish)> {
    READER_MID_WINDOW.with(|c| c.get())
}

#[cfg(test)]
impl<const SLOTS: usize, const CPUS: usize> MidWindowPublish for HazardGate<SLOTS, CPUS> {
    fn mid_window_publish(&self, slot: u8) {
        self.publish(slot);
    }
}

#[cfg(test)]
impl<const SLOTS: usize, const CPUS: usize> MidWindowPublish for RefCountHazardGate<SLOTS, CPUS> {
    fn mid_window_publish(&self, slot: u8) {
        self.publish(slot);
    }
}

/// 读者进窗的 Dekker 屏障：`fence(SeqCst)`，仅此而已。两扇门的 `reader_enter` 里各一处，
/// 调用处一行换一行（原来就是 `fence(Ordering::SeqCst);`）——既有代码的行号一个不挪，
/// 非测试构建的机器码逐字节不变。
#[cfg(not(test))]
#[inline]
fn reader_fence<T>(_gate: &T) {
    fence(Ordering::SeqCst);
}

/// 读者进窗的 Dekker 屏障（测试构建）：`fence(SeqCst)` 之后、复检之前跑进窗途中翻转的钩子。
#[cfg(test)]
#[inline]
fn reader_fence<T: MidWindowPublish>(gate: &T) {
    fence(Ordering::SeqCst);
    if let Some(hook) = reader_mid_window() {
        hook(gate);
    }
}

// ---------------------------------------------------------------------------
// 表驱动测试（host 钉板——散列/探测/插入/打包/位选五面）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// 计数三态的速记断言辅助：真插入返夹紧权重。
    fn inserted(out: InsertOut) -> i32 {
        match out {
            InsertOut::Inserted { weight } => weight,
            other => panic!("期望 Inserted，实得 {:?}", other),
        }
    }

    // ---- V1：散列分布律（黄金比例乘移 + 锚点指纹）----

    /// V1-a：全域无越界 + 关键锚点值钉板——锚点 = 散列指纹，改乘数/移位量
    /// 不改锚点即红。
    #[test]
    fn hash_domain_and_anchors() {
        for k in 0u64..5000 {
            assert!(bucket_of(k) < BUCKETS, "桶号越界：key {k}");
        }
        // 锚点表（python `(k*0x9E3779B97F4A7C15 mod 2^64)>>56` 独立算得）。
        let anchors: &[(u64, usize)] = &[
            (1, 158), (2, 60), (3, 218), (7, 83), (8, 241), (42, 245),
            (0xFF, 153), (0x100, 55), (0x1000, 119), (0xDEAD_BEEF, 0),
            (0x1234_5678_9ABC_DEF, 12), (0x8000_0000_0000_0000, 128),
            (0xFFFF_FFFF_FFFF_FFFF, 97),
        ];
        for &(k, expect) in anchors {
            assert_eq!(bucket_of(k), expect, "散列锚点漂移：key {k:#x}");
        }
    }

    /// V1-b：值域均匀性抽查——256 连续键覆盖 >220 桶（黄金比例乘移的摊平
    /// 律；退化散列（如 `key & 255`）恒覆盖 1 桶——错必红）。
    #[test]
    fn hash_spread() {
        let mut seen = [false; BUCKETS];
        for k in 1u64..=256 {
            seen[bucket_of(k)] = true;
        }
        let covered = seen.iter().filter(|&&s| s).count();
        assert!(covered > 220, "256 连续键桶覆盖 {covered} < 221：散列摊平退化");
    }

    // ---- V2：探测窗查表缺席判 ----

    /// V2-a：饱和窗向量——八键 [112,201,57,146,2,91,324,36] 桶恰 56..=63
    /// 每桶一键，八插后窗全占；已插键全命中；victim 345（桶 56）探测序列
    /// 全占 → 窗尽缺席（慢缺席形）。
    #[test]
    fn lookup_probe_window_saturate() {
        let mut t = Slots::empty();
        let sat: &[(u64, usize)] = &[
            (112, 56), (201, 57), (57, 58), (146, 59),
            (2, 60), (91, 61), (324, 62), (36, 63),
        ];
        for &(k, b) in sat {
            assert_eq!(bucket_of(k), b, "饱和窗键桶号漂移：key {k}");
            assert!(matches!(snap_insert(&mut t, k, 0, 0, BAND_SEL_NONE, None), InsertOut::Inserted { .. }));
        }
        for &(k, _) in sat {
            let got = lookup_o1(&t, k).expect("已插键查表缺席");
            assert_eq!(got.key, k);
        }
        assert_eq!(bucket_of(345), 56);
        assert_eq!(lookup_o1(&t, 345), None, "victim 345 须窗尽缺席");
    }

    /// V2-b：早退缺席（快缺席）——1313（桶 122）在 121..=125 已占、126 空的
    /// 表上探测两步即遇空槽早退缺席。哨兵键 0 恒 None。空表一步早退。
    #[test]
    fn lookup_miss_early_exit() {
        let mut t = Slots::empty();
        // 桶 121..=125 的五键（每桶恰一键；槽 126 留空）。
        let fill: &[(u64, usize)] = &[(237, 121), (93, 122), (182, 123), (38, 124), (127, 125)];
        for &(k, b) in fill {
            assert_eq!(bucket_of(k), b, "早退向量键桶号漂移：key {k}");
            assert!(matches!(snap_insert(&mut t, k, 0, 0, BAND_SEL_NONE, None), InsertOut::Inserted { .. }));
        }
        assert_eq!(bucket_of(1313), 122);
        assert_eq!(lookup_o1(&t, 1313), None, "1313 须槽 126 空槽早退缺席");
        // 哨兵键恒 None（不可注入面）。
        assert_eq!(lookup_o1(&t, 0), None);
        // 空表上任意键一步早退。
        assert_eq!(lookup_o1(&Slots::empty(), 237), None);
    }

    /// V2-c：回绕——桶 255 溢出回 0：B=377（桶 255）在 A=144（桶 255，落
    /// 槽 255）与 C=233（桶 0，落槽 0）之后插入，探测序列 255→0→1 落槽 1；
    /// 三键查表全命中（回绕不丢键）。
    #[test]
    fn lookup_wraparound() {
        let mut t = Slots::empty();
        assert_eq!(bucket_of(233), 0);
        assert_eq!(bucket_of(144), 255);
        assert_eq!(bucket_of(377), 255);
        assert!(matches!(snap_insert(&mut t, 233, 0, 0, BAND_SEL_NONE, None), InsertOut::Inserted { .. }));
        assert!(matches!(snap_insert(&mut t, 144, 0, 0, BAND_SEL_NONE, None), InsertOut::Inserted { .. }));
        assert!(matches!(snap_insert(&mut t, 377, 0, 0, BAND_SEL_NONE, None), InsertOut::Inserted { .. }));
        assert_eq!(t.slots[0].key, 233);
        assert_eq!(t.slots[255].key, 144);
        assert_eq!(t.slots[1].key, 377, "B 须回绕落槽 1（序列 255→0→1）");
        for k in [233u64, 144, 377] {
            assert!(lookup_o1(&t, k).is_some(), "回绕键 {k} 查表缺席");
        }
    }

    // ---- V3：first-wins / 窗满拒收 / 夹紧 ----

    /// V3-a：first-wins——同键二插返 [`InsertOut::Duplicate`] 且首值不覆写
    /// （旧线性扫 `find` 语义保持）。
    #[test]
    fn insert_first_wins() {
        let mut t = Slots::empty();
        assert_eq!(inserted(snap_insert(&mut t, 7, 5, 0, BAND_SEL_NONE, None)), 5);
        assert_eq!(snap_insert(&mut t, 7, 99, 0, BAND_SEL_NONE, None), InsertOut::Duplicate);
        let got = lookup_o1(&t, 7).unwrap();
        assert_eq!(got.weight, 5, "first-wins：重复插入不得覆写首值");
    }

    /// V3-b：窗满拒收——饱和窗（56..=63）后第 9 键 345（桶 56）返
    /// [`InsertOut::ProbeFull`] 且不入表（拒收键不可查）。
    #[test]
    fn insert_probe_full_reject() {
        let mut t = Slots::empty();
        for &k in &[112u64, 201, 57, 146, 2, 91, 324, 36] {
            assert!(matches!(snap_insert(&mut t, k, 0, 0, BAND_SEL_NONE, None), InsertOut::Inserted { .. }));
        }
        assert_eq!(snap_insert(&mut t, 345, 0, 0, BAND_SEL_NONE, None), InsertOut::ProbeFull);
        assert_eq!(lookup_o1(&t, 345), None, "拒收键不可查");
    }

    /// V3-c：build 点夹紧——越 ±WEIGHT_MAX 的注入值 build 时夹入（第一道
    /// 夹紧）；恰上下界不夹、零注入直通；夹紧值落槽可回。
    #[test]
    fn insert_clamp_at_build() {
        let mut t = Slots::empty();
        assert_eq!(inserted(snap_insert(&mut t, 11, 100, 0, BAND_SEL_NONE, None)), 64);
        assert_eq!(inserted(snap_insert(&mut t, 12, -100, 0, BAND_SEL_NONE, None)), -64);
        assert_eq!(inserted(snap_insert(&mut t, 13, 64, 0, BAND_SEL_NONE, None)), 64);
        assert_eq!(inserted(snap_insert(&mut t, 14, -64, 0, BAND_SEL_NONE, None)), -64);
        assert_eq!(inserted(snap_insert(&mut t, 15, 0, 0, BAND_SEL_NONE, None)), 0);
        assert_eq!(lookup_o1(&t, 11).unwrap().weight, 64);
    }

    // ---- V4：EPP 两位打包律 ----

    /// V4：三值词汇往返 + 域外位语义：`pack → unpack` 恒等；bit0 缺位恒
    /// None（语义位独裁——有取值无覆盖位 = 无效形）；高位噪声被掩。
    #[test]
    fn epp_pack_roundtrip() {
        use EppHint::*;
        assert_eq!(epp_pack(None), 0);
        assert_eq!(epp_pack(Some(Efficiency)), EPP_HAS);
        assert_eq!(epp_pack(Some(Perf)), EPP_HAS | EPP_VAL);
        for v in [None, Some(Efficiency), Some(Perf)] {
            assert_eq!(epp_unpack(epp_pack(v)), v, "EPP 打包往返");
        }
        assert_eq!(epp_unpack(0b100), None);
        assert_eq!(epp_unpack(EPP_VAL), None);
        assert_eq!(epp_unpack(EPP_HAS | 0b100), Some(Efficiency));
    }

    // ---- M4：band 选择位（ADR #42 第二段骨架——纯数据位钉板）----

    /// band 位插入→查表持久化（透存律：插入给什么查表读什么——词汇执法
    /// 不在纯面）；未给（[`BAND_SEL_NONE`]）与既有插入路径缺省恒 0；空槽
    /// [`Slot::EMPTY`] band 位 0。
    #[test]
    fn band_byte_persists_through_insert_lookup() {
        let mut t = Slots::empty();
        assert!(matches!(
            snap_insert(&mut t, 42, 0, 0, 0x02, None),
            InsertOut::Inserted { .. }
        ));
        assert_eq!(lookup_o1(&t, 42).unwrap().band, 0x02);
        // 缺省位 = 无意见。
        assert!(matches!(
            snap_insert(&mut t, 43, 0, 0, BAND_SEL_NONE, None),
            InsertOut::Inserted { .. }
        ));
        assert_eq!(lookup_o1(&t, 43).unwrap().band, BAND_SEL_NONE);
        // 全字节域透存（词汇门在 iprofile band_enabled——v3 写路才执法，
        // 本面不拒任何字节）。
        for b in [0x00u8, 0x01, 0x04, 0x05, 0xFF] {
            let mut t = Slots::empty();
            assert!(matches!(
                snap_insert(&mut t, 7, 0, 0, b, Some(EppHint::Perf)),
                InsertOut::Inserted { .. }
            ));
            assert_eq!(lookup_o1(&t, 7).unwrap().band, b);
            // 其余位不受 band 位沾染（同槽共存的既有轴零扰动）。
            assert_eq!(lookup_o1(&t, 7).unwrap().epp_flags, EPP_HAS | EPP_VAL);
        }
        assert_eq!(Slot::EMPTY.band, BAND_SEL_NONE);
    }

    // ---- V5：SchedAttr 位选律 ----

    /// V5-a：默认∪覆盖位选——八位全开覆盖逐字段断言 + 未置位字段保默认。
    #[test]
    fn sched_attr_merge_bit_selection() {
        let base = SchedAttr {
            flags: 0, weight: 1, policy: 1, intent: 1, freeze_clock: 1, phase: 1,
            affinity: 0,
            min_ns: 1, max_ns: 1, deadline_ns: 1, budget_ns: 1, period_ns: 1,
        };
        let over = SchedAttr {
            flags: 0b11_1110_1111, // bit0..3+5..9 全开（bit4 FREEZE_READY 不置——特判位；bit8 PHASE）
            weight: 2, policy: 2, intent: 2, freeze_clock: 2, phase: 2,
            affinity: 0b1010,
            min_ns: 2, max_ns: 2, deadline_ns: 2, budget_ns: 2, period_ns: 2,
        };
        let eff = SchedAttr::merge(base, over);
        assert_eq!(eff.flags, 0b11_1110_1111, "含 bit8 PHASE、bit9 AFFINITY");
        assert_eq!(eff.affinity, 0b1010, "亲和刀：SA_FLAG_AFFINITY 位置位取覆盖值");
        assert_eq!(eff.weight, 2, "位置位取覆盖值");
        assert_eq!(eff.intent, 2);
        assert_eq!(eff.policy, 2);
        assert_eq!(eff.freeze_clock, 2);
        assert_eq!(eff.phase, 2, "K4 刀 1：SA_FLAG_PHASE 位置位取覆盖值");
        assert_eq!(eff.min_ns, 2);
        assert_eq!(eff.max_ns, 2);
        assert_eq!(eff.deadline_ns, 2);
        assert_eq!(eff.budget_ns, 2);
        assert_eq!(eff.period_ns, 2);
        // 未置位继承默认对照：INTENT 位关、其余开——intent 保 1。
        let over2 = SchedAttr { flags: 0b1110_1101, intent: 9, ..over };
        let eff2 = SchedAttr::merge(base, over2);
        assert_eq!(eff2.intent, 1, "未置位继承默认");
        assert_eq!(eff2.weight, 2);
    }

    /// V5-b：`flags=0` = 清除覆盖回默认（ktest ATTR-K 同款断言）。
    #[test]
    fn sched_attr_merge_phase_respects_flag() {
        let base = SchedAttr { flags: SA_FLAG_PHASE, phase: SA_PHASE_COMPUTE, ..SchedAttr::default() };
        // over 无 PHASE 位 → 保留 base 的 phase（继承语义同 intent）
        let over = SchedAttr { flags: SA_FLAG_WEIGHT, weight: 5, ..SchedAttr::default() };
        assert_eq!(SchedAttr::merge(base, over).phase, SA_PHASE_COMPUTE, "无位继承 base");
        // over 有 PHASE 位 → 取 over
        let over = SchedAttr { flags: SA_FLAG_PHASE, phase: SA_PHASE_MEMORY_BOUND, ..SchedAttr::default() };
        assert_eq!(SchedAttr::merge(base, over).phase, SA_PHASE_MEMORY_BOUND, "有位取覆盖");
        assert_eq!(SchedAttr::merge(base, over).flags & SA_FLAG_PHASE, SA_FLAG_PHASE, "位 |= 合并");
    }

    #[test]
    fn sched_attr_merge_zero_over() {
        let base = SchedAttr {
            flags: SA_FLAG_WEIGHT | SA_FLAG_POLICY, weight: 100, policy: 1, intent: 2,
            ..SchedAttr::default()
        };
        let eff = SchedAttr::merge(base, SchedAttr::default());
        assert_eq!(eff, base);
    }

    /// V5-c：FREEZE_READY 特判——base 置位 + over 未置位 → 清除（Thread
    /// 覆盖不声明 = 回 Process 默认，而 Process 不得声明该位）；over 置位
    /// → 保留（只可能来自 Thread）。
    #[test]
    fn sched_attr_merge_freeze_ready() {
        let base = SchedAttr { flags: SA_FLAG_FREEZE_READY, ..SchedAttr::default() };
        let eff = SchedAttr::merge(base, SchedAttr::default());
        assert_eq!(eff.flags & SA_FLAG_FREEZE_READY, 0, "over 未声明 FREEZE_READY 须清除");
        let over = SchedAttr { flags: SA_FLAG_FREEZE_READY, ..SchedAttr::default() };
        let eff2 = SchedAttr::merge(SchedAttr::default(), over);
        assert_ne!(eff2.flags & SA_FLAG_FREEZE_READY, 0, "over 声明 FREEZE_READY 须保留");
    }

    /// V5-d：字面量覆盖对（ktest test_sched_attr 同款向量）——merge 结果
    /// 全字段断言。
    #[test]
    fn sched_attr_merge_ktest_vector() {
        let base = SchedAttr {
            flags: SA_FLAG_WEIGHT | SA_FLAG_POLICY,
            weight: 100, policy: 1, intent: 2,
            ..SchedAttr::default()
        };
        let over = SchedAttr {
            flags: SA_FLAG_INTENT | SA_FLAG_POLICY,
            intent: 4, policy: 3,
            ..SchedAttr::default()
        };
        let eff = SchedAttr::merge(base, over);
        assert_eq!(eff.flags, SA_FLAG_WEIGHT | SA_FLAG_INTENT | SA_FLAG_POLICY);
        assert_eq!((eff.weight, eff.intent, eff.policy), (100, 4, 3));
    }

    // ---- 换表槽门协议面：确定性律 + 背靠背双写竞争钉板 ----

    use std::hint::black_box;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};
    use std::sync::Mutex;

    /// V6-a：确定性协议律——reader_enter 恒返当前活跃槽；pick_write 避让
    /// 活跃槽**与**各核 hazard 位（含读者出窗后的陈旧位——「不清简化」的
    /// 避让面）；满覆盖 panic 响（should_panic 子测试）。
    #[test]
    fn hazard_gate_avoidance_law() {
        let g: HazardGate<3, 2> = HazardGate::new();
        // 初始：活跃槽 0；两核读者进窗恒 0（hazard 双双落 0）。
        assert_eq!(g.reader_enter(0), 0);
        assert_eq!(g.reader_enter(1), 0);
        // 写者：活跃 0 + hz{0,0} → 首个空闲 = 1。
        assert_eq!(g.pick_write(), 1);
        g.publish(1);
        assert_eq!(g.reader_enter(0), 1, "翻转后读者须见新槽");
        // 写者：活跃 1 + hz{1, 0}——cpu1 的陈旧位 0 被避让 → 只剩 2。
        assert_eq!(g.pick_write(), 2, "须避让 cpu1 陈旧 hazard 位 0");
        g.publish(2);
        assert_eq!(g.reader_enter(1), 2);
        // 写者：活跃 2 + hz{1, 2}——槽 0 已无人读 → 回收 0。
        assert_eq!(g.pick_write(), 0);
        g.publish(0);
        assert_eq!(g.reader_enter(0), 0);
        // 拓扑外防御收敛：超界核号钳到最后一位，不 panic。
        assert_eq!(g.reader_enter(99), 0, "cpu 越界须钳位收口");
    }

    /// V6-b：满覆盖 canary——活跃 + 两核 hazard 三槽全阻塞时写者当场响
    /// （wedge 优于静默腐坏——policy.rs `publish` expect 执法同款）。
    #[test]
    #[should_panic(expected = "HazardGate 满覆盖")]
    fn hazard_gate_full_block_canary() {
        let g: HazardGate<3, 2> = HazardGate::new();
        assert_eq!(g.reader_enter(0), 0); // hz0 = 0
        assert_eq!(g.pick_write(), 1);
        g.publish(1);
        assert_eq!(g.reader_enter(1), 1); // hz1 = 1
        assert_eq!(g.pick_write(), 2); // 避让 {0,1}
        g.publish(2); // 活跃 2 + hz{0,1} = 三槽全阻塞
        let _ = g.pick_write(); // 须 panic 响
    }

    /// 竞争载荷几何（与 sched policy.rs SHD 消费面同形）：三槽 + 两核
    /// hazard；槽载荷 = 128×u64 全行同 tag（tag = 发布世代）——撕裂 =
    /// 同一读窗内出现两种 tag；tag 回退 = 读到被回收复写的陈旧槽。
    const R_SLOTS: usize = 3;
    const R_CPUS: usize = 2;
    const R_LEN: usize = 128;
    /// 轮数：每轮一对背靠背换表（两写者互抢串行锁各写一表）。
    const R_ROUNDS: usize = 3000;

    /// V6-c：**修复协议**下的背靠背双写竞争——两写者（Mutex 串行 =
    /// POLICY_LOCK 同形契约）+ 两读者（全程紧循环、轮间无阻塞），断言
    /// 零撕裂 + tag 单调不回退（「要么旧表要么新表」的强形式：读者按
    /// 发布序见整表）。
    ///
    /// **轮制新鲜度**（满覆盖 canary 不响的构造性保证——纯速度竞争下
    /// 读者 hazard 陈旧可跨两世代、三槽满覆盖可达〔首轮 V6-c 实测〕，
    /// 协议 canary 前置「读窗串行形态两核 hazard 收敛同槽」须由测试侧
    /// 兑现）：每轮放行前主线程自旋等两读者 hazard 均收敛到当前活跃槽
    /// ——此后 W1 阻塞集 = {活跃}（必空两槽）、W2 阻塞集 ⊆ {旧活跃,
    /// 新活跃}（必空一槽），**背靠背两写恒有空闲槽**；轮内读者自由竞速
    /// 穿过撕裂窗（负对照 V6-d 证载荷灵敏度）。
    #[test]
    fn hazard_swap_no_tear_backtoback_writers() {
        static GATE: HazardGate<R_SLOTS, R_CPUS> = HazardGate::new();
        // 槽存储（消费侧 static mut SHD 的测试同形；raw 指针纪律同内核）。
        static mut ROWS: [[u64; R_LEN]; R_SLOTS] = [[0; R_LEN]; R_SLOTS];
        static STOP: AtomicBool = AtomicBool::new(false);
        static TAG: AtomicU64 = AtomicU64::new(2);
        static TORN: AtomicUsize = AtomicUsize::new(0);
        static REGRESS: AtomicUsize = AtomicUsize::new(0);
        static SERIAL: Mutex<()> = Mutex::new(());

        // SAFETY(测试侧)：写者只写 pick_write 避让后的槽（协议保证在窗
        // 读者的槽恒被避让——这正是被测定理）；读者只读 reader_enter
        // 验证后的槽。单测原生跑（非 MIRI）——协议破防时数据竞争即
        // 撕裂观测面本身。
        unsafe {
            let init: *mut [u64; R_LEN] = &raw mut ROWS[0];
            for j in 0..R_LEN {
                (*init)[j] = 1; // 初始活跃槽 = tag 1（GATE 活跃位初值 0）
            }
        }

        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let go_rx = std::sync::Arc::new(std::sync::Mutex::new(go_rx));
        let done_tx = std::sync::Arc::new(std::sync::Mutex::new(done_tx));
        let readers: Vec<_> = (0..R_CPUS)
            .map(|cpu| {
                std::thread::spawn(move || {
                    let (mut last, mut transitions, mut reads) = (0u64, 0u64, 0u64);
                    while !STOP.load(Ordering::Relaxed) {
                        let idx = GATE.reader_enter(cpu);
                        // SAFETY：idx 源自验证环——本读窗内该槽不被写者
                        // 复用（hazard 已发布 + pick_write 避让）。
                        let row: *const [u64; R_LEN] = unsafe { &raw const ROWS[idx as usize] };
                        let first = unsafe { black_box((*row)[0]) };
                        let mut torn_at: Option<(usize, u64)> = None;
                        for j in 0..R_LEN {
                            let v = unsafe { black_box((*row)[j]) };
                            if v != first && torn_at.is_none() {
                                torn_at = Some((j, v));
                            }
                        }
                        if let Some((j, v)) = torn_at {
                            // 撕裂：同窗两种 tag——修复协议下不可达。
                            eprintln!("TEAR @cpu{cpu} slot{idx}[{j}]: {first} vs {v}");
                            TORN.fetch_add(1, Ordering::Relaxed);
                        }
                        assert_ne!(first, 0, "读到未发布槽（tag 0）——协议破防");
                        if first < last {
                            // tag 回退：读到被复写回收的陈旧槽。
                            eprintln!("REGRESS @cpu{cpu}: {first} < {last}");
                            REGRESS.fetch_add(1, Ordering::Relaxed);
                        }
                        if first != last {
                            transitions += 1;
                            last = first;
                        }
                        reads += 1;
                        if TORN.load(Ordering::Relaxed) > 0
                            || REGRESS.load(Ordering::Relaxed) > 0
                        {
                            break; // 已捕违约——及早收卷
                        }
                    }
                    (reads, transitions)
                })
            })
            .collect();
        let writers: Vec<_> = (0..2)
            .map(|_| {
                let go = go_rx.clone();
                let done = done_tx.clone();
                std::thread::spawn(move || {
                    // 每信号恰一换：两写者互抢串行锁 = 轮内背靠背对
                    // （谁先谁后随机——并发入口、串行临界区）。
                    while go.lock().unwrap().recv().is_ok() {
                        let _ser = SERIAL.lock().unwrap(); // POLICY_LOCK 同形
                        let tag = TAG.fetch_add(1, Ordering::Relaxed);
                        let w = GATE.pick_write();
                        // SAFETY：w 避让活跃 ∪ hazard——在窗读者不在该槽。
                        let dst: *mut [u64; R_LEN] = unsafe { &raw mut ROWS[w as usize] };
                        for j in 0..R_LEN {
                            unsafe { (*dst)[j] = tag };
                        }
                        GATE.publish(w);
                        drop(_ser);
                        let _ = done.lock().unwrap().send(());
                    }
                })
            })
            .collect();
        // 主循环：每轮等 hazard 新鲜（两读者位 == 当前活跃槽）→ 放两写
        // → 收双报。新鲜自旋上限 5s——读者饿死即响（不静默挂）。上限按**每轮**算：
        // 三千轮合用一只钟的话，量的是宿主的调度延迟（合龙火车宿主上整段实测 0.8～4.4
        // 秒，钟走完报的却是「读者饿死」）；一轮之内读不到新鲜才算饿死。
        for _ in 0..R_ROUNDS {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let hz = GATE.hazard_probe();
                let act = GATE.active_probe();
                if hz[0] == act && hz[1] == act {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "hazard 新鲜度等待超时——读者饿死？hz={hz:?} act={act}"
                );
            }
            let _ = go_tx.send(());
            let _ = go_tx.send(());
            let _ = done_rx.recv();
            let _ = done_rx.recv();
        }
        drop(go_tx);
        STOP.store(true, Ordering::Release);
        let mut total_reads = 0u64;
        let mut total_trans = 0u64;
        for rd in readers {
            let (reads, transitions) = rd.join().expect("读者线程异常");
            assert!(reads > 1000, "读者循环强度不足（{reads} 读）——竞争面存疑");
            assert!(transitions >= 1, "读者未观察到换表——撕裂窗未被穿过");
            total_reads += reads;
            total_trans += transitions;
        }
        for wr in writers {
            wr.join().expect("写者线程异常（canary/协议违约）");
        }
        assert_eq!(TORN.load(Ordering::Relaxed), 0, "撕裂读出现——验证环失守");
        assert_eq!(REGRESS.load(Ordering::Relaxed), 0, "tag 回退——槽回收复写陈读者");
        assert_eq!(TAG.load(Ordering::Relaxed), 2 + 2 * R_ROUNDS as u64, "写者换表计数");
        eprintln!("no-tear: {total_reads} 读 / {total_trans} 次换表观察，零撕裂零回退");
    }

    /// V6-d：**负对照**——修复前 shadow 协议形态（双槽 XOR 翻转，无
    /// hazard 避让、无验证环 = policy.rs 旧 shadow_snap/bind_gen_shadow），
    /// 同载荷下**必须**捕到撕裂：证明 V6-c 的绿是协议在承压，不是竞争
    /// 载荷强度不足（测的是缺口不是协议——SMP-01 §5.1 行动项原文）。
    /// 原生跑（非 MIRI）：双槽无避让下读者/写者对同行槽的真实数据竞争
    /// 正是被观测的撕裂窗本体。
    ///
    /// **撕裂捕到为止**：写者发完 4000 次基础配额后，如果一次撕裂都还没捕到，就按同一形态
    /// 接着写，捕到为止（上限 5 秒）。原来的写者发完就走：全套并跑时两个读者可能整段写窗
    /// 都没轮上 CPU（实测 300 趟红 10～17 趟），那是调度的事，不是载荷不够。到 5 秒还没
    /// 捕到才是真红。
    #[test]
    fn shadow_pristine_protocol_tears_under_same_load() {
        static WHERE: AtomicU8 = AtomicU8::new(0);
        static mut ROWS: [[u64; R_LEN]; 2] = [[0; R_LEN]; 2];
        static RUN: AtomicBool = AtomicBool::new(false);
        static TAG: AtomicU64 = AtomicU64::new(2);
        static TORN: AtomicUsize = AtomicUsize::new(0);
        static SERIAL: Mutex<()> = Mutex::new(());

        unsafe {
            let init: *mut [u64; R_LEN] = &raw mut ROWS[0];
            for j in 0..R_LEN {
                (*init)[j] = 1;
            }
        }

        RUN.store(true, Ordering::Release);
        let readers: Vec<_> = (0..2)
            .map(|cpu| {
                std::thread::spawn(move || {
                    // cpu 只作标记（旧协议读者无 hazard 发布位）。
                    let _ = cpu;
                    while RUN.load(Ordering::Relaxed) {
                        // 旧 shadow_snap：Acquire 读槽号即解引用——无验证环。
                        let idx = WHERE.load(Ordering::Acquire) & 1;
                        let row: *const [u64; R_LEN] = unsafe { &raw const ROWS[idx as usize] };
                        let first = unsafe { black_box((*row)[0]) };
                        let mut torn_at: Option<(usize, u64)> = None;
                        for j in 0..R_LEN {
                            let v = unsafe { black_box((*row)[j]) };
                            if v != first && torn_at.is_none() {
                                torn_at = Some((j, v));
                            }
                        }
                        if let Some((j, v)) = torn_at {
                            eprintln!("NEG-TEAR slot{idx}[{j}]: {first} vs {v}");
                            TORN.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                })
            })
            .collect();
        let writers: Vec<_> = (0..2)
            .map(|_| {
                std::thread::spawn(move || {
                    // 基础 4000 次之后：一次撕裂都还没捕到就接着写（见头注）；上限 5 秒防挂。
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                    let mut n = 0usize;
                    while n < 4000
                        || (TORN.load(Ordering::Relaxed) == 0
                            && std::time::Instant::now() < deadline)
                    {
                        let _ser = SERIAL.lock().unwrap();
                        let tag = TAG.fetch_add(1, Ordering::Relaxed);
                        // 旧 bind_gen_shadow：固定写非活跃槽再翻转——背靠背
                        // 第二写即覆写读者刚经旧槽号进入的槽（撕裂窗）。
                        let next = WHERE.load(Ordering::Relaxed) ^ 1;
                        let dst: *mut [u64; R_LEN] = unsafe { &raw mut ROWS[next as usize] };
                        for j in 0..R_LEN {
                            unsafe { (*dst)[j] = tag };
                        }
                        fence(Ordering::Release);
                        WHERE.store(next, Ordering::Release);
                        n += 1;
                    }
                })
            })
            .collect();
        for wr in writers {
            wr.join().expect("负对照写者线程异常");
        }
        RUN.store(false, Ordering::Release);
        for rd in readers {
            rd.join().expect("负对照读者线程异常");
        }
        assert!(
            TORN.load(Ordering::Relaxed) > 0,
            "负对照未捕到撕裂——写者已接着写到 5 秒上限：读者线程没被调度（宿主过载），或竞争载荷强度不足"
        );
        eprintln!("neg-ctrl: 捕到 {} 次撕裂（载荷灵敏度实证）", TORN.load(Ordering::Relaxed));
    }

    // ---- V7：RefCountHazardGate（#62 锁模型 Wave 1——16 核嵌套/IRQ 安全引用计数槽门）----

    /// V7-a：哨兵空态快路径 + 64B 对齐钉板——活跃值 `>= SLOTS` 时 `reader_enter`
    /// 直接返 `None` 且零引用计数写入；`reader_exit` 对哨兵/越界槽号安全空操作；
    /// 活跃值可在哨兵与实槽间双向切换。
    #[test]
    fn refcount_gate_sentinel_fast_path() {
        assert_eq!(core::mem::align_of::<AlignedCpuSlotRefs<3>>(), 64);
        assert_eq!(core::mem::size_of::<AlignedCpuSlotRefs<3>>(), 64);

        const SENTINEL: u8 = 3;
        let g: RefCountHazardGate<3, 16> = RefCountHazardGate::new(SENTINEL);
        assert_eq!(g.active(), SENTINEL);

        // 哨兵态快路径：各核（含越界核号）均直返 None，引用计数全 0。
        assert_eq!(g.reader_enter(0), None);
        assert_eq!(g.reader_enter(15), None);
        assert_eq!(g.reader_enter(99), None);
        for c in 0..16 {
            for s in 0..3u8 {
                assert_eq!(g.slot_ref_probe(c, s), 0, "哨兵快路径不得触碰引用计数");
            }
        }

        // 哨兵/越界槽号出窗：安全空操作（不下溢、不 panic）。
        g.reader_exit(0, SENTINEL);
        g.reader_exit(99, 255);
        for c in 0..16 {
            for s in 0..3u8 {
                assert_eq!(g.slot_ref_probe(c, s), 0);
            }
        }

        // 写者发布实槽 → 读者见实槽；再发回哨兵 → 读者复返 None。
        assert_eq!(g.try_pick_write(), Some(0));
        g.publish(0);
        assert_eq!(g.active(), 0);
        let s0 = g.reader_enter(4).expect("实槽须进窗成功");
        assert_eq!(s0, 0);
        assert_eq!(g.slot_ref_probe(4, 0), 1);
        g.reader_exit(4, s0);
        assert_eq!(g.slot_ref_probe(4, 0), 0);

        g.publish(SENTINEL);
        assert_eq!(g.active(), SENTINEL);
        assert_eq!(g.reader_enter(4), None);
    }

    /// V7-b：同核嵌套读跨活跃槽翻转——外层持 slot 0、写者翻到 slot 1 后同核内层再进窗
    /// 持 slot 1，外层与内层**同时受保护**；写者只能选 slot 2；翻到 slot 2 后三槽全占
    /// 返回 `None`；释放内层后外层槽仍受保护直至外层退出。兼测同槽嵌套引用计数 = 2。
    #[test]
    fn refcount_gate_nested_same_cpu_across_flip() {
        let g: RefCountHazardGate<3, 4> = RefCountHazardGate::new(0);

        // 外层进窗：CPU 0 持有 slot 0。
        let outer = g.reader_enter(0).unwrap();
        assert_eq!(outer, 0);
        assert_eq!(g.slot_ref_probe(0, 0), 1);

        // 写者避开 slot 0 → 写并发布 slot 1。
        let w1 = g.try_pick_write().unwrap();
        assert_eq!(w1, 1);
        g.publish(w1);
        assert_eq!(g.active(), 1);

        // 同核嵌套内层进窗（模拟嵌套读/IRQ 抢占）：CPU 0 同时持有 slot 0 与 slot 1。
        let inner = g.reader_enter(0).unwrap();
        assert_eq!(inner, 1);
        assert_eq!(g.slot_ref_probe(0, 0), 1, "外层槽引用计数须保持 1");
        assert_eq!(g.slot_ref_probe(0, 1), 1, "内层槽引用计数须为 1");

        // 写者必须同时避开外层 slot 0 与活跃+内层 slot 1，仅能选 slot 2。
        let w2 = g.try_pick_write().unwrap();
        assert_eq!(w2, 2, "嵌套读跨翻转时外层槽 0 必须受保护");
        g.publish(w2);
        assert_eq!(g.active(), 2);

        // 此时活跃 = 2、CPU 0 外层 = 0、CPU 0 内层 = 1 → 三槽全占，优雅返 None。
        assert_eq!(g.try_pick_write(), None, "三槽全覆盖必须返 None 而非 panic");

        // 释放内层 slot 1：slot 1 立即释放，但外层 slot 0 仍受保护！
        g.reader_exit(0, inner);
        assert_eq!(g.slot_ref_probe(0, 1), 0);
        assert_eq!(g.slot_ref_probe(0, 0), 1);
        assert_eq!(g.try_pick_write(), Some(1), "外层未退出前不得回收 slot 0");

        // 释放外层 slot 0：slot 0 恢复可写。
        g.reader_exit(0, outer);
        assert_eq!(g.slot_ref_probe(0, 0), 0);
        assert_eq!(g.try_pick_write(), Some(0));

        // 同槽双重嵌套：refcount 增至 2，单次 exit 后仍为 1 且受保护，二次 exit 后释放。
        let a = g.reader_enter(2).unwrap();
        let b = g.reader_enter(2).unwrap();
        assert_eq!((a, b), (2, 2));
        assert_eq!(g.slot_ref_probe(2, 2), 2);
        g.publish(0);
        g.reader_exit(2, b);
        assert_eq!(g.slot_ref_probe(2, 2), 1);
        assert_eq!(g.try_pick_write(), Some(1), "同槽嵌套未全退时不得回收 slot 2");
        g.reader_exit(2, a);
        assert_eq!(g.slot_ref_probe(2, 2), 0);
        assert_eq!(g.try_pick_write(), Some(1));
        g.publish(1);
        assert_eq!(g.try_pick_write(), Some(0));
    }

    /// V7-c：多核三槽满覆盖优雅返回 `None`——永不 panic、不修改活跃槽号，
    /// 任一阻塞核退出后立即恢复可写。
    #[test]
    fn refcount_gate_graceful_none_full_coverage() {
        let g: RefCountHazardGate<3, 16> = RefCountHazardGate::new(0);
        let r0 = g.reader_enter(0).unwrap();
        assert_eq!(r0, 0);

        let w1 = g.try_pick_write().unwrap();
        assert_eq!(w1, 1);
        g.publish(w1);

        let r5 = g.reader_enter(5).unwrap();
        assert_eq!(r5, 1);

        let w2 = g.try_pick_write().unwrap();
        assert_eq!(w2, 2);
        g.publish(w2);

        // 活跃 = 2，CPU 0 占 slot 0，CPU 5 占 slot 1 → 全覆盖。
        assert_eq!(g.try_pick_write(), None);
        assert_eq!(g.active(), 2, "满覆盖返 None 不得改动 active");

        // CPU 15 进窗活跃槽 2 → 仍满覆盖。
        let r15 = g.reader_enter(15).unwrap();
        assert_eq!(r15, 2);
        assert_eq!(g.try_pick_write(), None);

        // CPU 0 退出 slot 0 → slot 0 恢复可写。
        g.reader_exit(0, r0);
        assert_eq!(g.try_pick_write(), Some(0));

        g.reader_exit(5, r5);
        g.reader_exit(15, r15);
        for c in [0, 5, 15] {
            for s in 0..3u8 {
                assert_eq!(g.slot_ref_probe(c, s), 0);
            }
        }
    }

    /// V7-d：`try_pick_write_with` 附加阻断谓词——模拟 `policy.rs` 遗留 `HAZARD[cpu]`
    /// 兼容路径（停泊核钉住某槽），验证避让 + 与引用计数联合触发满覆盖 `None`。
    #[test]
    fn refcount_gate_extra_blocked_legacy_compat() {
        let g: RefCountHazardGate<3, 16> = RefCountHazardGate::new(0);
        let parked_slot: u8 = 0;

        // 模拟停泊核遗留 HAZARD 钉死 slot 0：写者在 slot 1 / 2 间轮转，绝不触碰 0。
        let w1 = g.try_pick_write_with(|s| s == parked_slot).unwrap();
        assert_eq!(w1, 1);
        g.publish(w1);

        let w2 = g.try_pick_write_with(|s| s == parked_slot).unwrap();
        assert_eq!(w2, 2);
        g.publish(w2);

        let w3 = g.try_pick_write_with(|s| s == parked_slot).unwrap();
        assert_eq!(w3, 1);
        g.publish(w3);

        // CPU 3 进窗读 slot 1，写者翻到 slot 2 → 0(extra_blocked) + 1(refcount) + 2(active) 满覆盖。
        let r3 = g.reader_enter(3).unwrap();
        assert_eq!(r3, 1);
        let w4 = g.try_pick_write_with(|s| s == parked_slot).unwrap();
        assert_eq!(w4, 2);
        g.publish(w4);
        assert_eq!(g.try_pick_write_with(|s| s == parked_slot), None);

        // CPU 3 退出后 slot 1 恢复可用。
        g.reader_exit(3, r3);
        assert_eq!(g.try_pick_write_with(|s| s == parked_slot), Some(1));
    }

    /// V7-e：16 核独立槽计数 + 越界核号对称钳位——`reader_enter(99)` 与
    /// `reader_exit(99, s)` 统一钳到 `CPUS - 1`，引用计数严格配平不泄漏。
    #[test]
    fn refcount_gate_cpu_clamp_and_16_core_independence() {
        let g: RefCountHazardGate<3, 16> = RefCountHazardGate::new(0);

        for c in 0..16 {
            assert_eq!(g.reader_enter(c), Some(0));
            assert_eq!(g.slot_ref_probe(c, 0), 1);
        }
        // 越界核号钳至 CPU 15，与 CPU 15 的已有计数叠加为 2。
        assert_eq!(g.reader_enter(99), Some(0));
        assert_eq!(g.slot_ref_probe(15, 0), 2);

        // 发布 slot 1 后释放 0..15（保留 CPU 15 两次中的两次），slot 0 仍受保护。
        g.publish(1);
        for c in 0..15 {
            g.reader_exit(c, 0);
            assert_eq!(g.slot_ref_probe(c, 0), 0);
        }
        assert_eq!(g.try_pick_write(), Some(2), "CPU 15 仍占 slot 0，不得回收");

        // CPU 15 退一次：尚余越界核号钳入的 1 次计数，slot 0 仍受保护。
        g.reader_exit(15, 0);
        assert_eq!(g.slot_ref_probe(15, 0), 1);
        assert_eq!(g.try_pick_write(), Some(2));

        // 越界核号退出：对称钳位清零，slot 0 释放。
        g.reader_exit(99, 0);
        assert_eq!(g.slot_ref_probe(15, 0), 0);
        assert_eq!(g.try_pick_write(), Some(0));
    }

    /// V7-f：多轮发布与哨兵往返一致性——100 次连续换槽 + 穿插哨兵回退，
    /// 读者每次准确观察到最新发布槽，且出窗后全核引用计数恒归零。
    #[test]
    fn refcount_gate_multi_round_publish_and_sentinel_toggle() {
        let g: RefCountHazardGate<3, 8> = RefCountHazardGate::new(3);
        for round in 0..100u32 {
            if round % 10 == 0 {
                g.publish(3);
                assert_eq!(g.active(), 3);
                assert_eq!(g.reader_enter((round as usize) % 8), None);
            }
            let w = g.try_pick_write().expect("无活跃读者时必有空闲槽");
            assert!(w < 3);
            g.publish(w);
            assert_eq!(g.active(), w);
            let cpu = (round as usize) % 8;
            let got = g.reader_enter(cpu).expect("实槽发布后读者须命中");
            assert_eq!(got, w);
            g.reader_exit(cpu, got);
            assert_eq!(g.slot_ref_probe(cpu, got), 0);
        }
    }

    /// V7-g：8 线程高并发嵌套压测（6 读者执行嵌套读 + 2 写者经 Mutex 串行轮换三槽，
    /// 携带逐字载荷 + 校验和验证）——断言 0 撕裂读、0 外层槽被覆写、0 世代回退、
    /// 0 panic、结束后全部引用计数归零。
    ///
    /// **六个读者都到场由写者保活兑现**：`Barrier` 只保证八个线程都到了起跑线，管不到放行
    /// 之后各自何时被调度。写者几毫秒就发完配额，被宿主压着没轮上 CPU 的读者一次嵌套读
    /// 都做不成，`reads == 0`——合龙火车 01:25 那趟 `just-test-host` 就红在这一条上，整批
    /// 作废。所以读者完成第一次嵌套读后在 `progress` 记一笔；写者配额发满后只要还有
    /// 「在跑、却一次都没读过」的读者就接着发。压测的几何（六读者 × 两写者同时在场）由
    /// 测试自己构造，不押在调度器身上。不等的两种：读者线程已经退出却没读过（panic
    /// 收卷，真因由 join 报）；等了 15 秒还没轮上 CPU（宿主过载，压测没跑成）。
    #[test]
    fn refcount_gate_8thread_nested_stress_no_tear() {
        use core::cell::UnsafeCell;
        use std::sync::{Arc, Barrier};

        const STRESS_WORDS: usize = 32;
        /// 每个写者的发布**下限**：配额发满后还得等六个读者各自完成过一次嵌套读（见头注）。
        const WRITER_PUBLISHES: usize = 2_000;
        const READERS: usize = 6;

        #[derive(Clone, Copy)]
        #[repr(C)]
        struct StressSlot {
            gen: u64,
            words: [u64; STRESS_WORDS],
            checksum: u64,
        }

        struct StressTable([UnsafeCell<StressSlot>; 3]);
        // SAFETY: 槽读写严格受 `RefCountHazardGate` 读者引用计数 + 写者 `Mutex` 串行与
        // `try_pick_write` 避让保护；测试本身即验证该并发协议零撕裂、零覆写。
        unsafe impl Sync for StressTable {}

        fn write_slot(ptr: *mut StressSlot, gen: u64) {
            let mut cs = gen ^ 0xA5A5_5A5A_1234_5678;
            // SAFETY: 调用方持有写者串行锁且 `try_pick_write` 已避让全部在窗读者。
            unsafe {
                core::ptr::write_volatile(&raw mut (*ptr).gen, gen);
                for j in 0..STRESS_WORDS {
                    let v = gen.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(j as u64);
                    core::ptr::write_volatile(&raw mut (*ptr).words[j], v);
                    cs ^= v.rotate_left((j as u32) & 31);
                }
                core::ptr::write_volatile(&raw mut (*ptr).checksum, cs);
            }
        }

        fn verify_slot(ptr: *const StressSlot) -> (u64, bool) {
            // SAFETY: 调用方已通过 `reader_enter` 递增该槽引用计数并复检活跃槽。
            unsafe {
                let g = core::ptr::read_volatile(&raw const (*ptr).gen);
                let mut cs = g ^ 0xA5A5_5A5A_1234_5678;
                let mut ok = g >= 1;
                for j in 0..STRESS_WORDS {
                    let v = core::ptr::read_volatile(&raw const (*ptr).words[j]);
                    let expect = g.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(j as u64);
                    if v != expect {
                        ok = false;
                    }
                    cs ^= v.rotate_left((j as u32) & 31);
                }
                let stored = core::ptr::read_volatile(&raw const (*ptr).checksum);
                if stored != cs {
                    ok = false;
                }
                (g, ok)
            }
        }

        let zero = StressSlot { gen: 0, words: [0; STRESS_WORDS], checksum: 0 };
        let table = Arc::new(StressTable([
            UnsafeCell::new(zero),
            UnsafeCell::new(zero),
            UnsafeCell::new(zero),
        ]));
        write_slot(table.0[0].get(), 1);

        let gate = Arc::new(RefCountHazardGate::<3, 16>::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let torn = Arc::new(AtomicUsize::new(0));
        let outer_corrupt = Arc::new(AtomicUsize::new(0));
        let order_regress = Arc::new(AtomicUsize::new(0));
        let full_retries = Arc::new(AtomicUsize::new(0));
        let writer_lock = Arc::new(Mutex::new(2u64)); // 锁内受保护的下一发布世代
        let barrier = Arc::new(Barrier::new(READERS + 2));

        /// 读者进度，写者据此判断「人都到齐了没」：0 = 在跑、一次嵌套读都还没完成；
        /// 1 = 完成过嵌套读；2 = 线程已退出却没完成过。
        type Progress = Arc<[AtomicU8; READERS]>;
        let progress: Progress = Arc::new([const { AtomicU8::new(0) }; READERS]);

        /// 写者发满配额后还要不要接着发：有「在跑、却一次都没读过」的读者就要。
        fn readers_pending(progress: &Progress) -> bool {
            progress.iter().any(|p| p.load(Ordering::Acquire) == 0)
        }

        /// 读者线程的收尾：线程体没走到「完成第一次嵌套读」就退出了（panic 收卷），把进度
        /// 记成 2——写者不去等一个已经不在的线程，真因由主线程 join 报出来。
        struct ReaderExit(Progress, usize);
        impl Drop for ReaderExit {
            fn drop(&mut self) {
                let _ = self.0[self.1].compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire);
            }
        }

        let readers: Vec<_> = (0..READERS)
            .map(|cpu| {
                let gate = Arc::clone(&gate);
                let table = Arc::clone(&table);
                let stop = Arc::clone(&stop);
                let torn = Arc::clone(&torn);
                let outer_corrupt = Arc::clone(&outer_corrupt);
                let order_regress = Arc::clone(&order_regress);
                let progress = Arc::clone(&progress);
                let exit = ReaderExit(Arc::clone(&progress), cpu);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    let mut reads = 0u64;
                    let mut nested_flips = 0u64;
                    while !stop.load(Ordering::Relaxed) {
                        let outer = gate.reader_enter(cpu).expect("活跃槽恒有效");
                        let outer_ptr = table.0[outer as usize].get() as *const StressSlot;
                        let (outer_gen_before, ok1) = verify_slot(outer_ptr);
                        if !ok1 {
                            torn.fetch_add(1, Ordering::Relaxed);
                        }

                        // 嵌套内层读：保持 outer 引用不释放，检验翻转后双槽同保。
                        let inner = gate.reader_enter(cpu).expect("活跃槽恒有效");
                        let inner_ptr = table.0[inner as usize].get() as *const StressSlot;
                        let (inner_gen, ok2) = verify_slot(inner_ptr);
                        if !ok2 {
                            torn.fetch_add(1, Ordering::Relaxed);
                        }
                        if inner_gen < outer_gen_before {
                            order_regress.fetch_add(1, Ordering::Relaxed);
                        }
                        if inner != outer {
                            nested_flips += 1;
                        }
                        gate.reader_exit(cpu, inner);

                        // 内层退出后复验外层：外层槽在嵌套期间绝不可被写者复用覆写。
                        let (outer_gen_after, ok3) = verify_slot(outer_ptr);
                        if !ok3 {
                            torn.fetch_add(1, Ordering::Relaxed);
                        }
                        if outer_gen_after != outer_gen_before {
                            outer_corrupt.fetch_add(1, Ordering::Relaxed);
                        }
                        gate.reader_exit(cpu, outer);

                        reads += 1;
                        if reads == 1 {
                            // 第一次嵌套读完成：写者配额发满后不必再为我保活。
                            progress[cpu].store(1, Ordering::Release);
                        }
                        if torn.load(Ordering::Relaxed) > 0
                            || outer_corrupt.load(Ordering::Relaxed) > 0
                        {
                            break;
                        }
                    }
                    drop(exit);
                    (reads, nested_flips)
                })
            })
            .collect();

        let writers: Vec<_> = (0..2)
            .map(|_| {
                let gate = Arc::clone(&gate);
                let table = Arc::clone(&table);
                let writer_lock = Arc::clone(&writer_lock);
                let full_retries = Arc::clone(&full_retries);
                let progress = Arc::clone(&progress);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    let deadline =
                        std::time::Instant::now() + std::time::Duration::from_secs(15);
                    let mut published = 0usize;
                    // 配额发满之后：还有读者在跑却一次嵌套读都没完成，就接着发，等它进场。
                    while published < WRITER_PUBLISHES || readers_pending(&progress) {
                        if published >= WRITER_PUBLISHES {
                            assert!(
                                std::time::Instant::now() < deadline,
                                "RefCountHazardGate 压测：写者配额已满，可还有在跑的读者 \
                                 15 秒里一次嵌套读都没完成——读者线程没被调度（宿主过载）"
                            );
                        }
                        let mut guard = writer_lock.lock().unwrap();
                        if let Some(w) = gate.try_pick_write() {
                            let gen = *guard;
                            *guard += 1;
                            write_slot(table.0[w as usize].get(), gen);
                            gate.publish(w);
                            published += 1;
                        } else {
                            drop(guard);
                            full_retries.fetch_add(1, Ordering::Relaxed);
                            assert!(
                                std::time::Instant::now() < deadline,
                                "RefCountHazardGate 写者重试超时（满覆盖未排空）"
                            );
                            std::thread::yield_now();
                        }
                    }
                    published
                })
            })
            .collect();

        let mut total_publishes = 0usize;
        for wr in writers {
            total_publishes += wr.join().expect("写者线程不得 panic");
        }
        stop.store(true, Ordering::Release);

        let mut total_reads = 0u64;
        let mut total_nested_flips = 0u64;
        for rd in readers {
            let (reads, nested_flips) = rd.join().expect("读者线程不得 panic");
            // 写者收工前等过每个读者（头注）：这里只是复核，不再是靠调度器兑现的强度门。
            assert!(reads > 0, "每个读者线程均须完成读取");
            total_reads += reads;
            total_nested_flips += nested_flips;
        }

        // 读者起步晚的那几趟写者多发了一截：只多不少。
        assert!(
            total_publishes >= 2 * WRITER_PUBLISHES,
            "每个写者至少发布 {WRITER_PUBLISHES} 次（合计 {total_publishes}）"
        );
        assert_eq!(torn.load(Ordering::Relaxed), 0, "出现撕裂读或校验和失配");
        assert_eq!(outer_corrupt.load(Ordering::Relaxed), 0, "嵌套期间外层槽被覆写");
        assert_eq!(order_regress.load(Ordering::Relaxed), 0, "内层世代低于外层世代");
        for c in 0..16 {
            for s in 0..3u8 {
                assert_eq!(gate.slot_ref_probe(c, s), 0, "结束后不得残留引用计数");
            }
        }
        eprintln!(
            "refcount-stress: {total_reads} 嵌套读 / {total_nested_flips} 跨翻转嵌套 / \
             {total_publishes} 发布 / {} 满覆盖优雅重试，0 撕裂 0 覆写 0 panic",
            full_retries.load(Ordering::Relaxed)
        );
    }

    /// V7-g′（钩子钉板）：进窗途中翻转的账。读者已经在旧槽上记下引用，复检发现活跃槽
    /// 换了——必须退掉旧槽的引用、在新槽上重新记上、返回新槽。V7-g 只能靠调度器撞进
    /// 这个窗口（把复检删掉，它一趟只有三四成杀得掉）；这里由钩子在「已记引用、未复检」
    /// 的那一刻发布新槽，确定性地把重试分支走一遍。钩子每过一次窗口数一笔：正常恰两笔
    /// （第一笔记在旧槽上时翻表，第二笔已换到新槽）；第三笔说明复检过了却没换槽号，当场响，不挂。
    #[test]
    fn refcount_gate_flip_midwindow_restakes_on_new_slot() {
        let g: RefCountHazardGate<3, 16> = RefCountHazardGate::new(0);
        struct Disarm;
        impl Drop for Disarm {
            fn drop(&mut self) {
                disarm_reader_mid_window();
            }
        }
        let _disarm = Disarm;
        static PASSES: AtomicUsize = AtomicUsize::new(0);
        arm_reader_mid_window(|gate| {
            // 第一圈：引用刚记在旧槽上——此刻翻表。第二圈：已换到新槽，复检该过了。
            // 第三圈还在窗口里 = 复检过了却没换槽号。
            let pass = PASSES.fetch_add(1, Ordering::Relaxed);
            assert!(pass < 2, "复检没过却没换槽号——验证环空转");
            if pass == 0 {
                gate.mid_window_publish(1);
            }
        });
        assert_eq!(g.reader_enter(7), Some(1), "进窗途中翻了表：须换到新槽号");
        assert_eq!(g.slot_ref_probe(7, 0), 0, "旧槽上记下的引用须退掉");
        assert_eq!(g.slot_ref_probe(7, 1), 1, "新槽上须重新记引用");
        // 退干净的旧槽立刻可写：读者在新槽 1 上，写者选中的正是旧槽 0。
        assert_eq!(
            g.try_pick_write(),
            Some(0),
            "旧槽的引用没退干净，写者会把它当成在用"
        );
        g.reader_exit(7, 1);
        for s in 0..3u8 {
            assert_eq!(g.slot_ref_probe(7, s), 0, "出窗后不得残留引用计数");
        }
    }

    /// V6-c′（钩子钉板）：轻量门 [`HazardGate`] 的同一处——hazard 已经发布在旧槽上，复检
    /// 发现换了表，须换新槽号重发再验：返回新槽，hazard 落在新的活跃槽上，写者照常避让。
    #[test]
    fn hazard_gate_flip_midwindow_republishes_on_new_slot() {
        let g: HazardGate<3, 2> = HazardGate::new();
        struct Disarm;
        impl Drop for Disarm {
            fn drop(&mut self) {
                disarm_reader_mid_window();
            }
        }
        let _disarm = Disarm;
        static PASSES: AtomicUsize = AtomicUsize::new(0);
        arm_reader_mid_window(|gate| {
            // 第一圈：引用刚记在旧槽上——此刻翻表。第二圈：已换到新槽，复检该过了。
            // 第三圈还在窗口里 = 复检过了却没换槽号。
            let pass = PASSES.fetch_add(1, Ordering::Relaxed);
            assert!(pass < 2, "复检没过却没换槽号——验证环空转");
            if pass == 0 {
                gate.mid_window_publish(1);
            }
        });
        assert_eq!(g.reader_enter(0), 1, "进窗途中翻了表：须换到新槽号");
        assert_eq!(
            g.hazard_probe(),
            [1, GATE_NONE],
            "hazard 须落在新的活跃槽上"
        );
        // 活跃槽 1 与 hazard 位 1 都不可写——写者只剩换下来的旧槽 0。
        assert_eq!(g.pick_write(), 0);
    }

    /// V7-h：同核同槽嵌套深度边界。引用计数是 `u8`：255 层嵌套全部受保护——写者翻走后
    /// 任何时候都选不回这一槽；第 256 层视同哨兵返 `None`、计数减回 255（原先的裸
    /// `fetch_add` 会停在 0，把底下 255 层在窗读者的保护一起丢掉，写者当场可选这一槽）。逐层
    /// 退出期间槽一直受保护，最后一层退出才可写。
    #[test]
    fn refcount_gate_nested_depth_boundary_no_wraparound() {
        let g: RefCountHazardGate<3, 16> = RefCountHazardGate::new(0);
        for depth in 1..=255u8 {
            assert_eq!(g.reader_enter(7), Some(0), "第 {depth} 层进窗");
            assert_eq!(g.slot_ref_probe(7, 0), depth, "第 {depth} 层后计数");
        }
        // 第 256 层：满层，视同哨兵；别的核、别的位不受影响。
        assert_eq!(g.reader_enter(7), None, "同核同槽嵌套满层不得再发引用");
        assert_eq!(g.slot_ref_probe(7, 0), 255, "满层拒绝不得动计数");
        assert_eq!(g.reader_enter(8), Some(0));
        assert_eq!(g.slot_ref_probe(8, 0), 1);

        // 写者在槽 1 / 槽 2 之间翻 100 次：槽 0（255 层在窗）一次都选不到。
        g.publish(1);
        for _ in 0..100 {
            let w = g.try_pick_write().expect("槽 1、槽 2 里有空闲");
            assert_ne!(w, 0, "255 层在窗读者的槽不得被选");
            g.publish(w);
        }
        // 逐层退出：计数归零之前槽 0 一直不可选。
        for left in (1..255u8).rev() {
            g.reader_exit(7, 0);
            assert_eq!(g.slot_ref_probe(7, 0), left);
            assert_ne!(g.try_pick_write(), Some(0), "还剩 {left} 层在窗");
        }
        g.reader_exit(7, 0);
        assert_eq!(g.slot_ref_probe(7, 0), 0);
        // 仅剩核 8 的那一层：槽 0 仍受保护；它退出后槽 0 才可写。
        assert_ne!(g.try_pick_write(), Some(0), "核 8 仍占着槽 0");
        g.reader_exit(8, 0);
        assert_eq!(g.try_pick_write(), Some(0));
    }

    /// V7-i：不配平放锁的 debug 断言。`reader_exit` 对没持有的槽递减会把计数从 0 绕到
    /// 255——槽从此永远「在用」，写者最终恒得 `None`。那是保守方向的坏法（多保护、
    /// 不丢保护），release 下留它；debug 构建与宿主测试当场响：多放一次、或进出用了
    /// 不同的核号，在这里被抓住。哨兵/越界槽号的空操作不在此列（那是合法调用）。
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "RefCountHazardGate::reader_exit")]
    fn refcount_gate_unbalanced_exit_is_debug_asserted() {
        let g: RefCountHazardGate<3, 16> = RefCountHazardGate::new(0);
        let s = g.reader_enter(2).expect("实槽进窗");
        g.reader_exit(2, s); // 配平的一次：无事
        g.reader_exit(3, 255); // 越界槽号：空操作
        g.reader_exit(2, s); // 多放一次：断言响
    }

    /// V7-j：模型对拍——嵌套、翻转、乱序退出随机混合（确定性 LCG，四万步）。模型是一张
    /// 普通整数矩阵（每核每槽持有数）加一个活跃槽号，每一步先按模型算期望再对照门：
    /// 进窗必得活跃槽（哨兵态得 `None`）、选槽必是升序第一个「非活跃且全核零引用」的槽、
    /// 放锁只减自己那一位；每一步之后门的计数矩阵与模型逐格相等。退出随机挑一个在窗
    /// 引用——引用计数是计数不是栈，退出次序不构成约束，这条测试就是在执法它。
    #[test]
    fn refcount_gate_model_parity_nesting_flips_scrambled_exits() {
        const S: usize = 3;
        const C: usize = 16;
        const STEPS: u32 = 40_000;
        let g: RefCountHazardGate<S, C> = RefCountHazardGate::new(0);
        let mut model = [[0u8; S]; C];
        let mut active: u8 = 0;
        let mut live: Vec<(usize, u8)> = Vec::new();
        let mut s: u64 = 0x5eed_cafe_f00d_0003;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        let expected_pick = |model: &[[u8; S]; C], active: u8| -> Option<u8> {
            (0..S as u8).find(|&i| {
                i != active && (0..C).all(|c| model[c][i as usize] == 0)
            })
        };
        let (mut enters, mut exits, mut picks, mut fulls, mut sentinel) = (0u32, 0u32, 0u32, 0u32, 0u32);
        for step in 0..STEPS {
            match next() % 10 {
                0..=4 if live.len() < 60 => {
                    let c = (next() % C as u64) as usize;
                    let got = g.reader_enter(c);
                    if active as usize >= S {
                        assert_eq!(got, None, "step {step}：哨兵态进窗须 None");
                    } else {
                        assert_eq!(got, Some(active), "step {step}：进窗须得活跃槽");
                        model[c][active as usize] += 1;
                        live.push((c, active));
                    }
                    enters += 1;
                }
                5..=7 if !live.is_empty() => {
                    let k = (next() % live.len() as u64) as usize;
                    let (c, slot) = live.swap_remove(k);
                    g.reader_exit(c, slot);
                    model[c][slot as usize] -= 1;
                    exits += 1;
                }
                8 => {
                    let got = g.try_pick_write();
                    assert_eq!(got, expected_pick(&model, active), "step {step}：选槽");
                    match got {
                        Some(w) => {
                            g.publish(w);
                            active = w;
                            picks += 1;
                        }
                        None => fulls += 1,
                    }
                }
                _ => {
                    if (active as usize) < S {
                        g.publish(S as u8);
                        active = S as u8;
                    }
                    sentinel += 1;
                }
            }
            for c in 0..C {
                for i in 0..S {
                    assert_eq!(
                        g.slot_ref_probe(c, i as u8),
                        model[c][i],
                        "step {step}：核 {c} 槽 {i} 计数"
                    );
                }
            }
        }
        // 四种操作都真发生过（否则这份对拍是空转）。
        assert!(enters > 4_000 && exits > 4_000 && picks > 1_000, "{enters}/{exits}/{picks}");
        assert!(fulls > 0, "满覆盖路径一次没走到");
        assert!(sentinel > 0, "哨兵往返一次没走到");
        assert_eq!(g.active(), active);
        // 收尾：乱序放掉全部在窗引用 → 模型归零、门归零、恒有空闲槽。
        while let Some((c, slot)) = live.pop() {
            g.reader_exit(c, slot);
            model[c][slot as usize] -= 1;
        }
        for c in 0..C {
            for i in 0..S {
                assert_eq!(g.slot_ref_probe(c, i as u8), 0);
                assert_eq!(model[c][i], 0);
            }
        }
        assert!(g.try_pick_write().is_some());
    }

    /// V7-k：停泊读者穿过翻转风暴（多线程）。读者线程进窗后停泊（自旋等放行），写者在
    /// 主线程全速选槽、整槽重写载荷、发布：选槽只许落在既非活跃又无人停泊的槽；两槽被
    /// 停泊加一槽活跃 = 满覆盖，写者连拿两万次 `None`、不 panic、不动活跃槽；一个停泊者
    /// 走后余下的停泊者穿过两万次翻转，槽里的载荷逐字未变；两把引用乱序释放，结束后
    /// 全核计数归零。
    #[test]
    fn refcount_gate_parked_readers_survive_flip_storm() {
        use core::cell::UnsafeCell;
        use std::sync::atomic::AtomicBool;
        use std::sync::{Arc, Mutex};

        type Gate = RefCountHazardGate<3, 16>;
        const WORDS: usize = 16;

        /// 槽载荷：全字等于该槽的世代号（写者整槽重写完才发布）。
        struct Table([UnsafeCell<[u64; WORDS]>; 3]);
        // SAFETY: 每个槽只在「非活跃且无在窗引用」时由唯一的写者重写；读者只读自己
        // 经 Gate 持引用的槽。本测试验证的正是这个协议。
        unsafe impl Sync for Table {}

        fn fill(cell: &UnsafeCell<[u64; WORDS]>, gen: u64) {
            // SAFETY: 调用方是写者，且 `try_pick_write` 刚把这个槽让给了它。
            unsafe {
                for w in (*cell.get()).iter_mut() {
                    core::ptr::write_volatile(w, gen);
                }
            }
        }
        fn intact(cell: &UnsafeCell<[u64; WORDS]>, gen: u64) -> bool {
            // SAFETY: 调用方持有该槽的读者引用，写者不会碰它。
            unsafe {
                (*cell.get())
                    .iter()
                    .all(|w| core::ptr::read_volatile(w) == gen)
            }
        }

        let gate = Arc::new(Gate::new(0));
        let table = Arc::new(Table([
            UnsafeCell::new([0; WORDS]),
            UnsafeCell::new([0; WORDS]),
            UnsafeCell::new([0; WORDS]),
        ]));
        fill(&table.0[0], 1);

        /// 起一个停泊读者：进窗 → 回报槽号 → 自旋等放行 → 复验载荷 → 出窗。
        fn park(
            cpu: usize,
            gate: &Arc<Gate>,
            table: &Arc<Table>,
        ) -> (std::sync::mpsc::Receiver<u8>, Arc<AtomicBool>, std::thread::JoinHandle<bool>) {
            let gate = Arc::clone(gate);
            let table = Arc::clone(table);
            let (tx, rx) = std::sync::mpsc::channel();
            let go = Arc::new(AtomicBool::new(false));
            let go2 = Arc::clone(&go);
            let handle = std::thread::spawn(move || {
                let slot = gate.reader_enter(cpu).expect("实槽进窗");
                let gen = unsafe { core::ptr::read_volatile(&raw const (*table.0[slot as usize].get())[0]) };
                tx.send(slot).expect("主线程在收");
                while !go2.load(Ordering::Acquire) {
                    std::thread::yield_now();
                }
                let ok = intact(&table.0[slot as usize], gen);
                gate.reader_exit(cpu, slot);
                ok
            });
            (rx, go, handle)
        }

        // 写者串行锁：本测试的写者只在主线程，锁只用来声明「写者串行」这道契约。
        let _writer = Mutex::new(());

        // 停泊者 A 落在活跃槽 0。
        let (rx_a, go_a, h_a) = park(0, &gate, &table);
        let slot_a = rx_a.recv().expect("停泊者 A 进窗");
        assert_eq!(slot_a, 0);
        // 写者避开槽 0 → 写槽 1、发布。
        let w = gate.try_pick_write().expect("槽 1、槽 2 空闲");
        assert_eq!(w, 1);
        fill(&table.0[1], 2);
        gate.publish(1);
        // 停泊者 B 落在新的活跃槽 1。
        let (rx_b, go_b, h_b) = park(1, &gate, &table);
        let slot_b = rx_b.recv().expect("停泊者 B 进窗");
        assert_eq!(slot_b, 1);
        // 写者只剩槽 2 → 写、发布 → 三槽全占。
        let w = gate.try_pick_write().expect("只剩槽 2");
        assert_eq!(w, 2);
        fill(&table.0[2], 3);
        gate.publish(2);
        for _ in 0..20_000 {
            assert_eq!(gate.try_pick_write(), None, "两槽停泊 + 一槽活跃 = 满覆盖");
            assert_eq!(gate.active(), 2, "满覆盖不得动活跃槽");
        }
        // 放走 A（先来的先走）：槽 0 这才可写。
        go_a.store(true, Ordering::Release);
        assert!(h_a.join().expect("停泊者 A 不得 panic"), "停泊期间槽 0 的载荷被改写");
        assert_eq!(gate.slot_ref_probe(0, 0), 0);
        // 释放次序不是 LIFO：先来的 A 先走，后到的 B 还停泊着。
        let w = gate.try_pick_write().expect("槽 0 已空");
        assert_eq!(w, 0);
        // 翻转风暴：写者在槽 0 / 槽 2 之间翻，槽 1（B 停泊）一次都选不到。
        let mut gen = 4u64;
        for _ in 0..20_000 {
            let w = gate.try_pick_write().expect("槽 0 / 槽 2 里有空闲");
            assert_ne!(w, 1, "停泊者 B 的槽不得被选");
            fill(&table.0[w as usize], gen);
            gen += 1;
            gate.publish(w);
        }
        go_b.store(true, Ordering::Release);
        assert!(h_b.join().expect("停泊者 B 不得 panic"), "翻转风暴期间槽 1 的载荷被改写");
        for c in 0..16 {
            for s in 0..3u8 {
                assert_eq!(gate.slot_ref_probe(c, s), 0, "结束后不得残留引用计数");
            }
        }
    }

    // ---- 突变对拍补的钉（sched-lock 车道 2026-12-08：算子级逐处上突变体之后活下来的那些）----

    /// `SchedAttr.flags` 的位是 ABI（调点调度-v1.1 §7.2；与 berry-sys 侧同名位语义一致）。
    /// 位号在这里按字面钉死——其余测试都用常量名，哪个位整体挪一位它们照样绿。
    #[test]
    fn test_sa_flag_bits_are_the_abi() {
        assert_eq!(SA_FLAG_WEIGHT, 1 << 0);
        assert_eq!(SA_FLAG_INTENT, 1 << 1);
        assert_eq!(SA_FLAG_POLICY, 1 << 2);
        assert_eq!(SA_FLAG_FREEZE_CLOCK, 1 << 3);
        assert_eq!(SA_FLAG_FREEZE_READY, 1 << 4);
        assert_eq!(SA_FLAG_RESERVE, 1 << 5);
        assert_eq!(SA_FLAG_DEADLINE, 1 << 6);
        assert_eq!(SA_FLAG_BUDGET, 1 << 7);
        let all = SA_FLAG_WEIGHT
            | SA_FLAG_INTENT
            | SA_FLAG_POLICY
            | SA_FLAG_FREEZE_CLOCK
            | SA_FLAG_FREEZE_READY
            | SA_FLAG_RESERVE
            | SA_FLAG_DEADLINE
            | SA_FLAG_BUDGET;
        assert_eq!(all, 0x00FF, "八位互不重叠、恰是低八位");
    }

    /// 槽号值域的上界：`active` / `hazard` 是 u8，哨兵 `GATE_NONE` 占 0xFF，槽号只能到
    /// 254——255 槽合法、256 槽不合法；引用计数门的核数下界是 1。原有测试只用 3 槽 /
    /// 16 核这类常用形，值域断言写成 `< 255`、核数写成 `> 1` 都照样绿。
    #[test]
    fn test_slot_range_upper_boundary_255_slots_are_legal() {
        let g: HazardGate<255, 1> = HazardGate::new();
        g.publish(254);
        assert_eq!(g.reader_enter(0), 254, "末槽号 254 可用");
        assert_eq!(g.pick_write(), 0);

        let rc: RefCountHazardGate<255, 1> = RefCountHazardGate::new(254);
        assert_eq!(rc.reader_enter(0), Some(254));
        assert_eq!(rc.try_pick_write(), Some(0));
        rc.reader_exit(0, 254);
        assert_eq!(rc.slot_ref_probe(0, 254), 0);
    }

    #[test]
    #[should_panic(expected = "HazardGate 槽号值域 u8")]
    fn test_hazard_gate_256_slots_rejected() {
        let _ = HazardGate::<256, 1>::new();
    }

    #[test]
    #[should_panic(expected = "RefCountHazardGate 槽号值域 u8")]
    fn test_refcount_gate_256_slots_rejected() {
        let _ = RefCountHazardGate::<256, 1>::new(0);
    }

    #[test]
    #[should_panic(expected = "RefCountHazardGate 核数须 ≥ 1")]
    fn test_refcount_gate_zero_cpus_rejected() {
        let _ = RefCountHazardGate::<3, 0>::new(0);
    }
}
