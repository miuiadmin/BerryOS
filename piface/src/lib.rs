//! berry-piface —— 优先级继承（PI）捐赠图纯函数面（W3-Q5）。
//!
//! **动机**：v1 PI（`IPC设计.md` §2.1「QNX 发送者语义」的全图重推形）此前
//! 只活在 `kernel/src/pi.rs` 的 raw 指针 SLEEPQ 扫描里——host 测不可达
//! （kernel 依赖 HAL global_asm，只 aarch64-unknown-none 可编），ktest 只
//! 覆盖 boot 相。PI 语义的回归面（donor 资格三拒、peer/right 解锁配对律、
//! 链式传播/轮帽、持有环单调有界）需要一张 host 可测的**钉板**：本 crate
//! 把捐赠图按值域抽成纯函数 + 表驱动测试；`kernel/src/pi.rs` 的
//! [`donor_edge`] 资格判**消费同一函数**（零第二实现——抽离即唯一事实源，
//! 非镜像），传播循环因零分配纪律留在 kernel（IRQ 屏蔽热路径不可建快照
//! Vec——本面以同构钉板钉其语义，见 [`propagate`] 注释）。
//!
//! 抽离面（与 kernel 侧逐字对齐，改这里的语义 = 改内核行为）：
//! - [`donor_edge`]：donor 资格判——等 channel 派生位的单一对象等待者 →
//!   `(peer 端点, 解锁所需 right 集)`。三拒：纯睡 / WAIT_ANY 哨兵 / 只等
//!   用户位；非 channel 对象（Event 等，无 peer 结构）拒；peer 缺失拒。
//! - [`PI_MAX_HOPS`]：阻塞链深上限（§2.1「链式传播有界，如 8 层」）——
//!   不动点迭代轮帽，到帽按已达 boost 处理（不 panic，syscall 边界纪律）。
//!   kernel 侧 re-export 本常量（单源）。
//! - [`HolderFace`]：受捐判定的持有面抽象（值域表驱动：`(对象, rights)`
//!   槽集）——kernel 侧 `HandleTable::holder_has` 指针反查的纯投影。
//! - [`propagate`]：不动点传播核心的值域钉板（每轮沿边一跳、同轮实时
//!   可见、环单调有界）——语义对拍面，非 kernel 消费面（零分配纪律）。
//!
//! 值域常量（SIGNAL_/RIGHT_）是 `tools/abi.toml` ABI §8.2 冻结值的镜像
//! 声明（本 crate 不依赖 kernel——依赖方向单向 kernel → piface），测试
//! [`test_abi_mirror_frozen_values`] 钉死字面值；改值先改 abi.toml。
//!
//! 与冻结面的关系：syscall ABI 零触碰（纯内核内部语义）；SLEEPQ 物理结构、
//! KL/SQ 锁窗、retain 钉住纪律不在此 crate——本面只钉「谁捐给谁、捐多少、
//! 何时停」的判定律，不钉锁窗机械。

#![cfg_attr(not(test), no_std)]
#![allow(clippy::result_unit_err)]

// host 测试主消费面用 Vec（同 berry-wqmatch 形态）；kernel 消费面
// （donor_edge/PI_MAX_HOPS）零分配不触 Vec。
#[cfg(not(test))]
extern crate alloc;
#[cfg(not(test))]
use alloc::vec::Vec;

// Lock Model #62 Wave 2B：无锁每端点反向持者索引（破除 SQ → RQ → HandleTable 锁序倒挂）。
pub mod holder_index;
pub use holder_index::{HolderIndex, HolderQuery, HOLDER_INLINE_SLOTS};

use berry_wqmatch::WaitKey;

// ---- ABI §8.2 冻结值镜像（kernel/src/abi_gen.rs 同值；测试钉死）----
pub const SIGNAL_READABLE: u64 = 1 << 0;
pub const SIGNAL_WRITABLE: u64 = 1 << 1;
pub const RIGHT_SEND: u64 = 1 << 8;
pub const RIGHT_RECV: u64 = 1 << 9;

/// 阻塞链深上限（§2.1「链式传播有界，如 8 层」）：不动点迭代轮帽——每轮沿
/// 捐赠边传播一跳，轮数即跳数；到帽按已达 boost 处理（**不 panic**，syscall
/// 边界纪律）。持有环在 max 语义下单调有界不发散，轮帽兜底。
///
/// W3-Q5 起单源在此（kernel/src/pi.rs re-export；值不变 = 8）。
pub const PI_MAX_HOPS: usize = 8;

/// 对象标识（值域）：kernel 侧为 ObjRef 指针地址；本面只做相等比较，语义
/// 由构造方保证。
pub type ObjId = usize;
/// rights 位集（值域；kernel 侧 `Rights = u64` 同型）。
pub type Rights = u64;

/// 等待对象的类型（值域）：v1 只有 channel 端点构成捐赠边（Event 无 peer
/// 结构、signal 方多方——v2 再议）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjKind {
    /// channel 端点（有 peer 结构——候选捐赠边）。
    Channel,
    /// Event 等无 peer 对象（kernel 侧归并为本形/`Other` 均拒）。
    Event,
    /// 其余对象（线程键等）。
    Other,
}

/// donor 的捐赠边（纯值域形；kernel/src/pi.rs 消费的单一事实源）：
/// 等 channel 派生位的单一对象等待者 → `(peer 端点, 解锁所需 right 集)`。
///
/// 拒面（五拒，与 kernel 侧逐字对齐）：
/// 1. 纯睡（`wait_obj == 0`）→ 无解锁语义，只能超时自醒；
/// 2. WAIT_ANY 哨兵 → 无单一键（v2 收口）；
/// 3. 只等用户位（`wait_signals` 与 READABLE|WRITABLE 不交）→ channel 上
///    永不置用户位（4-2a）；
/// 4. 非 channel 对象（Event 等）→ 无 peer 结构，v1 不构成边；
/// 5. channel 但 peer 缺失（对端已 close 的极端态）→ 无受捐面。
///
/// 配对律：等 WRITABLE（对端满，等腾位）→ 解锁动作 = 有人 **recv peer**
/// （RIGHT_RECV）；等 READABLE（本端空，等消息）→ **send peer**
/// （RIGHT_SEND）。两位都等 → 并集（任一动作可解锁——持有面「含任一位」
/// 语义）。
pub fn donor_edge(
    key: WaitKey,
    wait_signals: u64,
    obj_kind: ObjKind,
    peer: Option<ObjId>,
) -> Option<(ObjId, Rights)> {
    let WaitKey::Obj(_) = key else {
        return None; // 纯睡 / WAIT_ANY：无单一对象键（拒 1/2）
    };
    let derived = wait_signals & (SIGNAL_READABLE | SIGNAL_WRITABLE);
    if derived == 0 {
        return None; // 只等用户位（拒 3）
    }
    if obj_kind != ObjKind::Channel {
        return None; // Event 等：无 peer 结构（拒 4）
    }
    let peer = peer?; // peer 缺失（拒 5）
    let mut need: Rights = 0;
    if derived & SIGNAL_WRITABLE != 0 {
        need |= RIGHT_RECV; // 等 WRITABLE → recv peer 腾位
    }
    if derived & SIGNAL_READABLE != 0 {
        need |= RIGHT_SEND; // 等 READABLE → send peer 灌入
    }
    Some((peer, need))
}

/// 受捐判定的持有面（值域表驱动）：一任务 handle 表的 `(对象, rights)` 投影。
///
/// kernel 侧投影 = `HandleTable::holder_has(obj, any)`（ObjRef 指针相等 +
/// rights 任一位相交）；本面把「持有面」钉成纯数据——构造时同对象别名槽
/// rights 并集（表内多槽共对象的语义抹平），查询与 holder_has 逐字同义：
/// 存在槽 `(o, r)` 使 `o == obj && r & any != 0`；`any == 0` 先拒。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HolderFace {
    slots: Vec<(ObjId, Rights)>,
}

impl HolderFace {
    /// 空持有面。
    pub fn new() -> Self {
        Self { slots: Vec::new() }
    }

    /// 从 `(对象, rights)` 对构造（同对象别名并集成一槽）。
    pub fn from_pairs(pairs: &[(ObjId, Rights)]) -> Self {
        let mut slots = Vec::new();
        for (obj, rights) in pairs {
            match slots.iter_mut().find(|(o, _)| o == obj) {
                Some((_, r)) => *r |= rights, // 别名槽并集
                None => slots.push((*obj, *rights)),
            }
        }
        Self { slots }
    }

    /// 持有 `obj` 的 rights 并集；未持有 → `None`。
    pub fn get(&self, obj: ObjId) -> Option<Rights> {
        self.slots
            .iter()
            .filter(|(o, _)| *o == obj)
            .fold(None, |acc, (_, r)| Some(acc.unwrap_or(0) | r))
    }

    /// 是否持有 `obj` 且 rights 与 `any` 任一位相交（kernel 侧
    /// `HandleTable::holder_has` 的纯投影，逐字同义）。
    pub fn holder_has(&self, obj: ObjId, any: Rights) -> bool {
        if any == 0 {
            return false; // 无需求位先拒（holder_has 同款守卫）
        }
        self.get(obj).map_or(false, |r| r & any != 0)
    }
}

/// 传播输入：sleeper 的值域快照（下标即身份——kernel 侧对应 SLEEPQ 在队者）。
#[derive(Debug, Clone)]
pub struct Sleeper {
    pub key: WaitKey,
    pub wait_signals: u64,
    pub obj_kind: ObjKind,
    pub peer: Option<ObjId>,
    /// 尾趟才刷的有效优先级快照（`prio_base + 策略权重`——kernel 侧
    /// `Task::prio_effective`）。
    pub prio_effective: i32,
    /// 受捐额快照（kernel 侧重推第一趟清零在队者后才进传播——冻结语义：
    /// 输入不清零，已离队 runnable 者根本不在 sleepers 内）。
    pub pi_inherited: i32,
}

/// 不动点传播核心（值域钉板）：`sleepers`/`holders` 下标一一对应；返回各
/// sleeper 终态 `pi_inherited`。
///
/// **语义对拍面，非 kernel 消费面**：kernel 的 `recompute_locked` 中段在
/// IRQ 屏蔽热路径上跑（零分配纪律——不可建快照 Vec），循环体留在
/// kernel/src/pi.rs 并逐字对齐本函数（同轮实时可见/轮帽/环有界三律在这
/// 里钉板；改本函数语义 = 改内核行为，须双侧同步）。
///
/// 三律（kernel 侧注释的值域化）：
/// 1. **同轮实时可见**：donor 有效值 = `max(prio_effective, pi_inherited)`
///    实时读——上游本轮更新，同轮/下轮下游立即可见（只读 prio_effective
///    会把传播截死在一跳）；
/// 2. **每轮一跳、轮帽兜底**：`PI_MAX_HOPS` 轮后仍有变化即按已达 boost
///    处理返回（不 panic）；
/// 3. **不动点早停**：一轮无变化即停。
pub fn propagate(sleepers: &[Sleeper], holders: &[HolderFace]) -> Vec<i32> {
    assert_eq!(sleepers.len(), holders.len(), "下标一一对应契约");
    let mut pi: Vec<i32> = sleepers.iter().map(|s| s.pi_inherited).collect();
    for _ in 0..PI_MAX_HOPS {
        let mut changed = false;
        for (di, donor) in sleepers.iter().enumerate() {
            let Some((peer, need)) =
                donor_edge(donor.key, donor.wait_signals, donor.obj_kind, donor.peer)
            else {
                continue;
            };
            // 三律之 1：donor 有效值实时读（max(尾趟快照, 本轮实时 pi)）。
            let d_eff = donor.prio_effective.max(pi[di]);
            for (ci, _) in sleepers.iter().enumerate() {
                // kernel 侧不特判 cand == donor（真实拓扑下等待者不可能持
                // 有解锁自身的 peer——值域面同构不添判）。
                if holders[ci].holder_has(peer, need) && d_eff > pi[ci] {
                    pi[ci] = d_eff;
                    changed = true;
                }
            }
        }
        if !changed {
            break; // 三律之 3：不动点
        }
    }
    pi // 三律之 2：轮帽外按已达值返回
}

/// 传播相静态边缓存形（W3-Q99——02 号机会二刀 b 的值域钉板）：与
/// [`propagate`] 输入输出同契约，内芯换「首跳建边缓存 + 余跳只迭代边
/// 对」——与 kernel 侧 `pi.rs` 缓存形逐律对齐（对拍面：**两形终态须逐位
/// 一致**，改任一侧语义 = 改内核行为，须双侧同步）。
///
/// 结构镜像 kernel 侧 [`PI_EDGE_CAP`] 溢出回退语义：本值域面以 `cap`
/// 参数暴露（kernel 侧 = 64 const；host 钉板可注小 cap 触发回退路径
/// 对拍）。溢出时**整趟**回退 [`propagate`] 原路径——与 kernel 侧
/// `cached = false` 分支同构。
pub fn propagate_cached(
    sleepers: &[Sleeper],
    holders: &[HolderFace],
    cap: usize,
) -> Vec<i32> {
    assert_eq!(sleepers.len(), holders.len(), "下标一一对应契约");
    // 建相趟：收集真边 (donor 下标, cand 下标)——判据与原路径内层逐字
    // 同源（donor_edge 判 donor + holder_has 判 cand），纯收集零应用。
    let mut edges: Vec<(usize, usize)> = Vec::new();
    let mut overflow = false;
    'collect: for (di, donor) in sleepers.iter().enumerate() {
        let Some((peer, need)) =
            donor_edge(donor.key, donor.wait_signals, donor.obj_kind, donor.peer)
        else {
            continue;
        };
        for (ci, _) in sleepers.iter().enumerate() {
            if holders[ci].holder_has(peer, need) {
                if edges.len() == cap {
                    overflow = true; // 溢出：弃缓存整趟回退
                    break 'collect;
                }
                edges.push((di, ci));
            }
        }
    }
    if overflow || cap == 0 {
        // 溢出 / cap==0 恒回退原路径（kernel 侧 cached=false 分支同构；
        // host 钉板 cap==0 = 强制走回退分支的对拍专设）。
        return propagate(sleepers, holders);
    }
    if edges.is_empty() {
        // 无真边：零跳即不动点，两形终态 = 输入原值。
        return sleepers.iter().map(|s| s.pi_inherited).collect();
    }
    let mut pi: Vec<i32> = sleepers.iter().map(|s| s.pi_inherited).collect();
    for _ in 0..PI_MAX_HOPS {
        let mut changed = false;
        for &(di, ci) in &edges {
            let d_eff = sleepers[di].prio_effective.max(pi[di]);
            if d_eff > pi[ci] {
                pi[ci] = d_eff;
                changed = true;
            }
        }
        if !changed {
            break; // 不动点：再无传播
        }
    }
    pi
}

// ---- 建相趟表主序一遍扫（2026-11-25）----

/// 持有判定一遍扫的判定单源：`slots` = 某持有面的 `(对象, rights)` 槽流，
/// 返回位掩码——第 i 位 = 存在槽 `(o, r)` 使 `o == keys[i].0 && r & keys[i].1 != 0`
/// （逐键语义同 [`HolderFace::holder_has`]：需求位为零的键恒不中）。
///
/// 动机：kernel 侧建相趟原为「每个捐赠者 × 每个候选者 × 该候选者整张表」的
/// 嵌套扫描，代价是 捐赠者 × 候选者 × 槽数；同一张表对全部键只扫一遍槽即
/// 得同解——候选者共享表时（内核任务的内核侧共享表、同进程线程的进程表）
/// 降幅是数量级的。
///
/// 预筛位图：键对象地址经 [`obj_bit`] 落 64 位图，槽对象的位不在图里即免逐键
/// 比较。位图只由键集决定——假阳性（位号撞车）只多比较、不改结果。键数超过
/// 64（位图容量）时返回 0：调用方契约外（kernel 侧捐赠者帽 = 64，超帽整趟
/// 回退原路径），不静默截断成部分解。
pub fn holder_hits_scan<'a>(
    slots: impl Iterator<Item = (ObjId, Rights)>,
    keys: &[(ObjId, Rights)],
) -> u64 {
    let n = keys.len();
    if n == 0 || n > 64 {
        return 0;
    }
    let mut bloom = 0u64;
    for (o, _) in keys {
        bloom |= 1 << obj_bit(*o);
    }
    let full = if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
    let mut hits = 0u64;
    for (o, r) in slots {
        if bloom & (1 << obj_bit(o)) == 0 {
            continue; // 位图未中：本槽对象不是任何键
        }
        for (i, (p, need)) in keys.iter().enumerate() {
            if hits >> i & 1 == 0 && o == *p && r & need != 0 {
                hits |= 1 << i;
            }
        }
        if hits == full {
            break; // 全键已中——余槽无关
        }
    }
    hits
}

/// 预筛位图的位号：对象地址右移 3 位后乘黄金比例常数、取积的高 6 位
/// （Fibonacci hashing——与调度侧等待键桶 `berry_wqmatch::keyroute::wait_bucket`
/// 同式）。
///
/// 位号必须吃进地址的高位。内核对象至少 256 字节对齐，地址第 4 到 9 位里只有
/// 第 8、9 两位在变——全体对象只落 4 个位号，同一批分配的对象同位。曾按这
/// 两位取号：实测开机后候选表的已用槽七成以上被位图放行（真命中只占其中
/// 一成不到），逐键比较几乎每槽都要走一遍，预筛形同虚设；换成乘移散列后
/// 同一批对象的放行率回到键数除以 64 的量级。
///
/// 位号取 64 位积的高 6 位，编译期钉死位宽。
pub fn obj_bit(o: ObjId) -> u32 {
    ((o >> 3).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58) as u32
}

const _: () = assert!(usize::BITS == 64, "obj_bit：位号取 64 位积的高 6 位");

/// 表主序建相的边序列（kernel 侧建相趟消费的单一事实源）。
///
/// 输入：`cand_tables[i]` = 候选者 i 的持有表下标；`hits[t]` = 表 t 对捐赠者
/// 键集的命中位图（第 d 位 = 表 t 持有第 d 个捐赠者的 peer 且带其所需
/// right——[`holder_hits_scan`] 的产物）；`out` = 边输出槽，长度即边帽。
///
/// 边序 = 「外捐赠者升序、内候选者升序」，与原嵌套扫描（外捐赠者、内候选
/// 者）逐条同序——传播的「同轮实时可见」中间态因此不随实现形变（反序链
/// 每轮恰一跳的帽语义靠它，见 `test_propagate_cached_deep_chain_hop_cap_parity`）。
/// 边数达帽即 `Err`（整趟回退原路径——kernel 侧 `cached = false` 分支同构）。
/// 返回 `Ok(边数)`；`Err` 携带达帽前已写的边数。
pub fn edge_build_table_major(
    cand_tables: &[u8],
    hits: &[u64],
    n_donors: usize,
    out: &mut [(u8, u16)],
) -> Result<usize, usize> {
    let mut n = 0usize;
    for d in 0..n_donors.min(64) {
        let bit = 1u64 << d;
        for (c, &t) in cand_tables.iter().enumerate() {
            if hits.get(t as usize).copied().unwrap_or(0) & bit != 0 {
                if n == out.len() || c > u16::MAX as usize {
                    return Err(n); // 溢出：弃缓存整趟回退
                }
                out[n] = (d as u8, c as u16);
                n += 1;
            }
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_wqmatch::WAIT_ANY;

    // ---- donor_edge：五拒 + 配对律 ----

    #[test]
    fn test_donor_edge_pure_sleep_rejected() {
        // 拒 1：纯睡（wait_obj == 0）只能超时自醒，无解锁语义。
        assert_eq!(
            donor_edge(WaitKey::PureSleep, SIGNAL_WRITABLE, ObjKind::Channel, Some(9)),
            None
        );
    }

    #[test]
    fn test_donor_edge_wait_any_rejected() {
        // 拒 2：WAIT_ANY 哨兵无单一键（v2 收口）。
        assert_eq!(
            donor_edge(WaitKey::Any, SIGNAL_READABLE, ObjKind::Channel, Some(9)),
            None
        );
    }

    #[test]
    fn test_donor_edge_user_signals_only_rejected() {
        // 拒 3：只等用户位（与派生位不交）——channel 永不置用户位（4-2a）。
        // 用户位域任一位（含与 TERMINATED 等其它位混合但不交派生位）皆拒。
        assert_eq!(
            donor_edge(WaitKey::Obj(7), 1 << 20, ObjKind::Channel, Some(9)),
            None
        );
        assert_eq!(
            donor_edge(
                WaitKey::Obj(7),
                (1 << 20) | (1 << 21),
                ObjKind::Channel,
                Some(9)
            ),
            None
        );
    }

    #[test]
    fn test_donor_edge_non_channel_rejected() {
        // 拒 4：Event / 其它对象无 peer 结构，v1 不构成捐赠边。
        assert_eq!(
            donor_edge(WaitKey::Obj(7), SIGNAL_READABLE, ObjKind::Event, Some(9)),
            None
        );
        assert_eq!(
            donor_edge(WaitKey::Obj(7), SIGNAL_WRITABLE, ObjKind::Other, Some(9)),
            None
        );
    }

    #[test]
    fn test_donor_edge_no_peer_rejected() {
        // 拒 5：channel 但 peer 缺失（对端已 close 的极端态）。
        assert_eq!(
            donor_edge(WaitKey::Obj(7), SIGNAL_READABLE, ObjKind::Channel, None),
            None
        );
    }

    #[test]
    fn test_donor_edge_pairing_law() {
        // 配对律：等 WRITABLE → RECV peer（recv 腾位）；等 READABLE →
        // SEND peer（send 灌入）。
        let e = donor_edge(WaitKey::Obj(7), SIGNAL_WRITABLE, ObjKind::Channel, Some(9));
        assert_eq!(e, Some((9, RIGHT_RECV)));
        let e = donor_edge(WaitKey::Obj(7), SIGNAL_READABLE, ObjKind::Channel, Some(9));
        assert_eq!(e, Some((9, RIGHT_SEND)));
    }

    #[test]
    fn test_donor_edge_both_bits_union() {
        // 双派生位都等 → RECV|SEND 并集（任一动作可解锁——「含任一位」语义）。
        let e = donor_edge(
            WaitKey::Obj(7),
            SIGNAL_READABLE | SIGNAL_WRITABLE,
            ObjKind::Channel,
            Some(9),
        );
        assert_eq!(e, Some((9, RIGHT_RECV | RIGHT_SEND)));
    }

    #[test]
    fn test_donor_edge_user_plus_derived_passes() {
        // 派生位 + 用户位混合：派生位相交即过（掩码语义不是「仅派生位」）。
        let e = donor_edge(
            WaitKey::Obj(7),
            SIGNAL_READABLE | (1 << 20),
            ObjKind::Channel,
            Some(9),
        );
        assert_eq!(e, Some((9, RIGHT_SEND)));
    }

    #[test]
    fn test_abi_mirror_frozen_values() {
        // ABI §8.2 冻结值镜像钉死（与 kernel/src/abi_gen.rs / tools/abi.toml
        // 一致；改值先改 abi.toml 再双侧同步）。
        assert_eq!(SIGNAL_READABLE, 1 << 0);
        assert_eq!(SIGNAL_WRITABLE, 1 << 1);
        assert_eq!(RIGHT_SEND, 1 << 8);
        assert_eq!(RIGHT_RECV, 1 << 9);
        assert_eq!(PI_MAX_HOPS, 8);
    }

    // ---- HolderFace：持有面纯投影 ----

    #[test]
    fn test_holder_face_alias_union() {
        // 同对象别名槽（多 handle 共对象）rights 并集。
        let ht = HolderFace::from_pairs(&[(5, RIGHT_SEND), (5, RIGHT_RECV)]);
        assert_eq!(ht.get(5), Some(RIGHT_SEND | RIGHT_RECV));
        assert_eq!(ht.get(6), None);
        // 并集后任一位相交即持。
        assert!(ht.holder_has(5, RIGHT_RECV));
        assert!(ht.holder_has(5, RIGHT_SEND));
    }

    #[test]
    fn test_holder_face_any_bit_semantics() {
        // 「含任一位」语义：rights 与 any 相交即持（holder_has 逐字同义）。
        let ht = HolderFace::from_pairs(&[(5, RIGHT_SEND)]);
        assert!(ht.holder_has(5, RIGHT_SEND));
        assert!(ht.holder_has(5, RIGHT_SEND | RIGHT_RECV));
        assert!(!ht.holder_has(5, RIGHT_RECV));
        assert!(!ht.holder_has(6, RIGHT_SEND)); // 未持有
        assert!(!ht.holder_has(5, 0)); // any == 0 先拒
    }

    #[test]
    fn test_holder_face_empty() {
        let ht = HolderFace::new();
        assert!(!ht.holder_has(5, RIGHT_SEND));
        assert_eq!(ht.get(5), None);
    }

    // ---- propagate：传播三律 ----

    /// 构链工具：`waiter`（高优，等 `end` 满）→ `holder`（持 `peer` 端点
    /// 带 `right`）的经典反转二元组。
    fn inversion_pair(end: ObjId, peer: ObjId, right: Rights, hi: i32, lo: i32) -> (Vec<Sleeper>, Vec<HolderFace>) {
        let sleepers = vec![
            Sleeper {
                key: WaitKey::Obj(end),
                wait_signals: SIGNAL_WRITABLE, // 对端满 → 等 RECV peer
                obj_kind: ObjKind::Channel,
                peer: Some(peer),
                prio_effective: hi,
                pi_inherited: 0,
            },
            Sleeper {
                key: WaitKey::PureSleep,
                wait_signals: 0,
                obj_kind: ObjKind::Other,
                peer: None,
                prio_effective: lo,
                pi_inherited: 0,
            },
        ];
        let holders = vec![HolderFace::new(), HolderFace::from_pairs(&[(peer, right)])];
        (sleepers, holders)
    }

    #[test]
    fn test_propagate_single_hop_inversion() {
        // 经典反转（Mars Pathfinder 形）：高优 C 等 channel 满对端、低优
        // server P 持 peer 的 RECV → C 捐给 P（单跳 pi = C 的有效值）。
        let (sleepers, holders) = inversion_pair(7, 9, RIGHT_RECV, 9, 3);
        let out = propagate(&sleepers, &holders);
        assert_eq!(out, vec![0, 9]);
    }

    #[test]
    fn test_propagate_no_edge_no_donation() {
        // 持有面无解锁 right（只有 SEND 不含 RECV）→ 不构成边，零传播。
        let (sleepers, holders) = inversion_pair(7, 9, RIGHT_SEND, 9, 3);
        let out = propagate(&sleepers, &holders);
        assert_eq!(out, vec![0, 0]);
    }

    #[test]
    fn test_propagate_chain_two_hops() {
        // 链式两跳：C（9）等 e2 满 → B 持 e2-peer(RECV) 且 B 等 e1 满 →
        // A 持 e1-peer(RECV)。C→B→A 两跳，B/A 终态 = 9。
        let e1 = 0x11;
        let e1_peer = 0x21;
        let e2 = 0x12;
        let e2_peer = 0x22;
        let sleepers = vec![
            // 0: C——等 e2 满（对端 = e2_peer）
            Sleeper {
                key: WaitKey::Obj(e2),
                wait_signals: SIGNAL_WRITABLE,
                obj_kind: ObjKind::Channel,
                peer: Some(e2_peer),
                prio_effective: 9,
                pi_inherited: 0,
            },
            // 1: B——持 e2_peer(RECV)、自身等 e1 满（对端 = e1_peer）
            Sleeper {
                key: WaitKey::Obj(e1),
                wait_signals: SIGNAL_WRITABLE,
                obj_kind: ObjKind::Channel,
                peer: Some(e1_peer),
                prio_effective: 5,
                pi_inherited: 0,
            },
            // 2: A——持 e1_peer(RECV)，纯睡
            Sleeper {
                key: WaitKey::PureSleep,
                wait_signals: 0,
                obj_kind: ObjKind::Other,
                peer: None,
                prio_effective: 3,
                pi_inherited: 0,
            },
        ];
        let holders = vec![
            HolderFace::new(),
            HolderFace::from_pairs(&[(e2_peer, RIGHT_RECV)]),
            HolderFace::from_pairs(&[(e1_peer, RIGHT_RECV)]),
        ];
        let out = propagate(&sleepers, &holders);
        assert_eq!(out, vec![0, 9, 9]); // C→B→A 两跳全达
    }

    #[test]
    fn test_propagate_same_round_visibility() {
        // 三律之 1（同轮实时可见）：上表中即使把 C 排在队首、下游在同轮
        // 后扫，一轮回合内链尾已达标——「每轮一跳」是按扫描序的下界语义，
        // 同轮下游立即可见是命门（截死一跳 = 只看 prio_effective 的错）。
        // 链两跳（上测拓扑）单轮即达 ⇒ 与轮帽语义（下测）联合钉死。
        let (mut sleepers, holders) = {
            let (s, h) = test_propagate_chain_two_hops_inputs();
            (s, h)
        };
        sleepers[0].pi_inherited = 0;
        let out = propagate(&sleepers, &holders);
        assert_eq!(out, vec![0, 9, 9]);
    }

    fn test_propagate_chain_two_hops_inputs() -> (Vec<Sleeper>, Vec<HolderFace>) {
        let e1 = 0x11;
        let e1_peer = 0x21;
        let e2 = 0x12;
        let e2_peer = 0x22;
        let sleepers = vec![
            Sleeper {
                key: WaitKey::Obj(e2),
                wait_signals: SIGNAL_WRITABLE,
                obj_kind: ObjKind::Channel,
                peer: Some(e2_peer),
                prio_effective: 9,
                pi_inherited: 0,
            },
            Sleeper {
                key: WaitKey::Obj(e1),
                wait_signals: SIGNAL_WRITABLE,
                obj_kind: ObjKind::Channel,
                peer: Some(e1_peer),
                prio_effective: 5,
                pi_inherited: 0,
            },
            Sleeper {
                key: WaitKey::PureSleep,
                wait_signals: 0,
                obj_kind: ObjKind::Other,
                peer: None,
                prio_effective: 3,
                pi_inherited: 0,
            },
        ];
        let holders = vec![
            HolderFace::new(),
            HolderFace::from_pairs(&[(e2_peer, RIGHT_RECV)]),
            HolderFace::from_pairs(&[(e1_peer, RIGHT_RECV)]),
        ];
        (sleepers, holders)
    }

    #[test]
    fn test_propagate_hops_cap_bounded_no_panic() {
        // 三律之 2（轮帽）：长链（源 H prio 9 在队尾，L0..L8 逐级持有
        // 下游 peer）最坏扫描序下每轮至多推进一跳——9 跳需求 > 轮帽 8 ⇒
        // 链尾 L8 按已达值（0）返回，其余全达 9；不 panic（syscall 边界
        // 纪律）。基数全 0 → 传播值只携带源的 9，断言面纯净。
        let n = 10usize; // 索引 0..8 = L8..L0（反序），索引 9 = H（源）
        let mut sleepers = Vec::new();
        let mut holders = vec![HolderFace::new(); n];
        // L_i（i=0..8）等 end_i 满；peer(end_i) 由 L_{i+1} 持有（L8 的
        // 持有者在集外——链终于此）。H 纯睡（源不是 donor，只被 L0 的
        // 边指向？否——H 等自己的 end_H，peer(end_H) 由 L0 持有）。
        let end = |i: usize| 0x100 + i;
        let peer_of = |i: usize| 0x200 + i;
        // L8..L0 反序入队（索引 0 = L8 最先扫、H 最后扫 = 最坏序）。
        for i in (0..9).rev() {
            sleepers.push(Sleeper {
                key: WaitKey::Obj(end(i)),
                wait_signals: SIGNAL_WRITABLE,
                obj_kind: ObjKind::Channel,
                peer: Some(peer_of(i)),
                prio_effective: 0,
                pi_inherited: 0,
            });
        }
        // H：等 end_H 满，prio 9；peer(end_H) = peer_of(9) 由 L0 持有。
        sleepers.push(Sleeper {
            key: WaitKey::Obj(end(9)),
            wait_signals: SIGNAL_WRITABLE,
            obj_kind: ObjKind::Channel,
            peer: Some(peer_of(9)),
            prio_effective: 9,
            pi_inherited: 0,
        });
        // 持有面：L_{i+1} 持 peer_of(i)（i=0..7 ⇒ L1..L8；反序数组中
        // L_i 的下标 = 8 - i）；L0（下标 8）持 peer_of(9)（H 的 peer）。
        for i in 0..8 {
            let holder_idx = 8 - (i + 1); // L_{i+1} 的下标（i≤7 → ≥0）
            holders[holder_idx] = HolderFace::from_pairs(&[(peer_of(i), RIGHT_RECV)]);
        }
        holders[8] = HolderFace::from_pairs(&[(peer_of(9), RIGHT_RECV)]); // L0 持 H 的 peer
        let out = propagate(&sleepers, &holders);
        // 不 panic + 单调有界：全员 ≤ 9。轮帽 8 内可达 L0..L7（下标 8..1），
        // 链尾 L8（下标 0）差一跳 → 保持 0（「到帽按已达 boost 处理」）。
        assert!(out.iter().all(|&v| v <= 9));
        assert_eq!(out[9], 0); // H：无人向其捐赠（集外持有者），且基数 0
        assert_eq!(out[8], 9); // L0：首跳（H 在同轮最后扫到，轮 1 即达）
        assert_eq!(out[1], 9); // L7：第 8 轮达（帽内最后一跳）
        assert_eq!(out[0], 0); // L8：需第 9 轮 > 帽 → 按已达值（0）
    }

    #[test]
    fn test_propagate_same_round_visibility_long_chain() {
        // 三律之 1（同轮实时可见）的极端对照：同上长链，但 H 排在队首
        // （最优扫描序）——H→L0 后 L0 在同轮稍后被扫，d_eff 立即含 9，
        // 一轮内整链到尾（对照上测：最坏序需 9 轮、帽内差一跳）。
        let n = 10usize; // 索引 0 = H，索引 1..9 = L0..L8（正序）
        let end = |i: usize| 0x100 + i;
        let peer_of = |i: usize| 0x200 + i;
        let mut sleepers = vec![Sleeper {
            key: WaitKey::Obj(end(9)),
            wait_signals: SIGNAL_WRITABLE,
            obj_kind: ObjKind::Channel,
            peer: Some(peer_of(9)),
            prio_effective: 9,
            pi_inherited: 0,
        }];
        for i in 0..9 {
            sleepers.push(Sleeper {
                key: WaitKey::Obj(end(i)),
                wait_signals: SIGNAL_WRITABLE,
                obj_kind: ObjKind::Channel,
                peer: Some(peer_of(i)),
                prio_effective: 0,
                pi_inherited: 0,
            });
        }
        let mut holders = vec![HolderFace::new(); n];
        holders[1] = HolderFace::from_pairs(&[(peer_of(9), RIGHT_RECV)]); // L0 持 H 的 peer
        for i in 0..8 {
            holders[i + 2] = HolderFace::from_pairs(&[(peer_of(i), RIGHT_RECV)]); // L_{i+1}
        }
        let out = propagate(&sleepers, &holders);
        // 一轮全达（H 首扫、链上各环同轮续传）——「每轮一跳」是按扫描序
        // 的下界，同轮下游立即可见是命门。
        assert_eq!(out, vec![0, 9, 9, 9, 9, 9, 9, 9, 9, 9]);
    }

    #[test]
    fn test_propagate_ring_monotone_bounded() {
        // 持有环（A 持 e1 睡 e2、B 持 e2 睡 e1）：max 语义下单调不发散，
        // 不动点 = 双方都抬到环上最大有效值；轮帽兜底不 panic。
        let e1 = 0x31;
        let e2 = 0x32;
        let e1_peer = 0x41;
        let e2_peer = 0x42;
        let sleepers = vec![
            // A：持 e1_peer(RECV)、等 e2 满（peer = e2_peer 由 B 持）
            Sleeper {
                key: WaitKey::Obj(e2),
                wait_signals: SIGNAL_WRITABLE,
                obj_kind: ObjKind::Channel,
                peer: Some(e2_peer),
                prio_effective: 7,
                pi_inherited: 0,
            },
            // B：持 e2_peer(RECV)、等 e1 满（peer = e1_peer 由 A 持）
            Sleeper {
                key: WaitKey::Obj(e1),
                wait_signals: SIGNAL_WRITABLE,
                obj_kind: ObjKind::Channel,
                peer: Some(e1_peer),
                prio_effective: 4,
                pi_inherited: 0,
            },
        ];
        let holders = vec![
            HolderFace::from_pairs(&[(e1_peer, RIGHT_RECV)]),
            HolderFace::from_pairs(&[(e2_peer, RIGHT_RECV)]),
        ];
        let out = propagate(&sleepers, &holders);
        // 环上 max = 7 且双向可达：A(7)→B 边 + B(受捐 7 后 d_eff=7)→A 边
        // （A 原 7 不小于 7 → A 保持 7，输出 pi=7）；max 单调有界不发散。
        assert_eq!(out, vec![7, 7]);
        assert!(out.iter().all(|&v| v <= 7));
    }

    #[test]
    fn test_propagate_freeze_snapshot_not_reset() {
        // 冻结语义钉板：propagate 不清零输入快照（kernel 侧重推第一趟清
        // 在队者后才进传播；已离队 runnable 者不在 sleepers 内）——预置
        // 受捐额 5 的高优 donor 把下游抬到 max(5, d_eff) 而非覆盖。
        let (mut sleepers, holders) = inversion_pair(7, 9, RIGHT_RECV, 6, 3);
        sleepers[1].pi_inherited = 5; // 预置冻结值（< 即将到来的 6）
        let out = propagate(&sleepers, &holders);
        assert_eq!(out, vec![0, 6]); // 6 > 5 抬升；若 5 > d_eff 则保持 5
        sleepers[0].prio_effective = 4; // d_eff = 4 < 预置 5
        let out = propagate(&sleepers, &holders);
        assert_eq!(out, vec![0, 5]); // 不回落——单调 max，无重置
    }

    #[test]
    fn test_propagate_empty_and_no_donors() {
        // 空面 / 全拒面：零传播、返回快照、不动点即刻。
        assert_eq!(propagate(&[], &[]), Vec::<i32>::new());
        let sleepers = vec![Sleeper {
            key: WaitKey::PureSleep,
            wait_signals: 0,
            obj_kind: ObjKind::Other,
            peer: None,
            prio_effective: 9,
            pi_inherited: 0,
        }];
        let holders = vec![HolderFace::from_pairs(&[(1, RIGHT_RECV)])];
        assert_eq!(propagate(&sleepers, &holders), vec![0]);
    }

    #[test]
    fn test_wait_key_domain_reuse() {
        // 值域复用钉板：WaitKey 单源在 berry_wqmatch（W3-Q2）——三形与
        // WAIT_ANY 哨兵值经 re-export 恒一致（防两 crate 值域漂移）。
        assert_eq!(WaitKey::from_raw(0), WaitKey::PureSleep);
        assert_eq!(WaitKey::from_raw(WAIT_ANY), WaitKey::Any);
        assert_eq!(WaitKey::from_raw(0xdeadbeef), WaitKey::Obj(0xdeadbeef));
    }

    // ---- W3-Q99（02 号机会二刀 b）：propagate_cached 缓存形对拍钉板 ----
    // 铁律：缓存形与原形（propagate）终态在全部拓扑族上逐位一致；溢出
    // 回退分支（cap 触发）与原形亦逐位一致——kernel 侧 PI_EDGE_CACHE
    // 的语义对拍面。

    #[test]
    fn test_propagate_cached_parity_inversion() {
        // 经典反转：缓存形（宽 cap）与原形逐位一致。
        let (sleepers, holders) = inversion_pair(7, 9, RIGHT_RECV, 9, 3);
        assert_eq!(
            propagate_cached(&sleepers, &holders, 64),
            propagate(&sleepers, &holders)
        );
        assert_eq!(propagate_cached(&sleepers, &holders, 64), vec![0, 9]);
    }

    #[test]
    fn test_propagate_cached_parity_chain_two_hops() {
        // 链式两跳（C→B→A）：两形一致。
        let e1 = 0x11;
        let e1_peer = 0x21;
        let e2 = 0x12;
        let e2_peer = 0x22;
        let sleepers = vec![
            Sleeper { key: WaitKey::Obj(e2), wait_signals: SIGNAL_WRITABLE, obj_kind: ObjKind::Channel, peer: Some(e2_peer), prio_effective: 9, pi_inherited: 0 },
            Sleeper { key: WaitKey::Obj(e1), wait_signals: SIGNAL_WRITABLE, obj_kind: ObjKind::Channel, peer: Some(e1_peer), prio_effective: 4, pi_inherited: 0 },
            Sleeper { key: WaitKey::PureSleep, wait_signals: 0, obj_kind: ObjKind::Other, peer: None, prio_effective: 2, pi_inherited: 0 },
        ];
        let holders = vec![
            HolderFace::new(), // C：无持有面
            HolderFace::from_pairs(&[(e2_peer, RIGHT_RECV)]), // B 持 C 所等 peer
            HolderFace::from_pairs(&[(e1_peer, RIGHT_RECV)]), // A 持 B 所等 peer
        ];
        assert_eq!(
            propagate_cached(&sleepers, &holders, 64),
            propagate(&sleepers, &holders)
        );
        assert_eq!(propagate_cached(&sleepers, &holders, 64), vec![0, 9, 9]);
    }

    #[test]
    fn test_propagate_cached_parity_no_edge() {
        // 无真边（right 不配对）：两形一致（零传播——缓存形零跳即不动点）。
        let (sleepers, holders) = inversion_pair(7, 9, RIGHT_SEND, 9, 3);
        assert_eq!(
            propagate_cached(&sleepers, &holders, 64),
            propagate(&sleepers, &holders)
        );
    }

    #[test]
    fn test_propagate_cached_overflow_fallback_parity() {
        // 溢出回退：cap=1 装不下两条真边 → 回退原路径，终态与原形一致
        //（kernel 侧 cached=false 分支同构）。
        let end = 0x31;
        let peer = 0x41;
        let sleepers = vec![
            Sleeper { key: WaitKey::Obj(end), wait_signals: SIGNAL_WRITABLE, obj_kind: ObjKind::Channel, peer: Some(peer), prio_effective: 9, pi_inherited: 0 },
            Sleeper { key: WaitKey::PureSleep, wait_signals: 0, obj_kind: ObjKind::Other, peer: None, prio_effective: 3, pi_inherited: 0 },
            Sleeper { key: WaitKey::PureSleep, wait_signals: 0, obj_kind: ObjKind::Other, peer: None, prio_effective: 5, pi_inherited: 0 },
        ];
        let holders = vec![
            HolderFace::new(),
            HolderFace::from_pairs(&[(peer, RIGHT_RECV)]),
            HolderFace::from_pairs(&[(peer, RIGHT_RECV)]),
        ];
        // cap=64 缓存形：两受捐者都收 9。
        assert_eq!(propagate_cached(&sleepers, &holders, 64), vec![0, 9, 9]);
        // cap=1 溢出：回退原路径，终态不变。
        assert_eq!(
            propagate_cached(&sleepers, &holders, 1),
            propagate(&sleepers, &holders)
        );
        // cap=0 恒回退分支（对拍专设）。
        assert_eq!(
            propagate_cached(&sleepers, &holders, 0),
            propagate(&sleepers, &holders)
        );
    }

    #[test]
    fn test_propagate_cached_parity_self_donation_ring() {
        // 持有环（A 持 e1 睡 e2、B 持 e2 睡 e1）：max 单调有界、轮帽兜底
        // ——两形一致（含环中间态同序：边应用序 = 建相发现序 = 原内层序）。
        let e1 = 0x51;
        let e1_peer = 0x61;
        let e2 = 0x52;
        let e2_peer = 0x62;
        let sleepers = vec![
            Sleeper { key: WaitKey::Obj(e1), wait_signals: SIGNAL_WRITABLE, obj_kind: ObjKind::Channel, peer: Some(e1_peer), prio_effective: 6, pi_inherited: 0 },
            Sleeper { key: WaitKey::Obj(e2), wait_signals: SIGNAL_WRITABLE, obj_kind: ObjKind::Channel, peer: Some(e2_peer), prio_effective: 8, pi_inherited: 0 },
        ];
        let holders = vec![
            HolderFace::from_pairs(&[(e2_peer, RIGHT_RECV)]),
            HolderFace::from_pairs(&[(e1_peer, RIGHT_RECV)]),
        ];
        assert_eq!(
            propagate_cached(&sleepers, &holders, 64),
            propagate(&sleepers, &holders)
        );
        assert_eq!(propagate_cached(&sleepers, &holders, 64), vec![8, 8]);
    }

    #[test]
    fn test_propagate_cached_deep_chain_hop_cap_parity() {
        // 深链 9 跳 > 轮帽 8：到帽按已达值——两形一致（含「链尾差一跳保
        // 持 0」的帽语义）。
        let mut sleepers = Vec::new();
        let mut holders = Vec::new();
        let peer_of = |i: usize| 0x100 + i * 0x10;
        // **反序链**（帽语义钉板前提）：数组序 = [L9..L0, H]——donor 扫描
        // 序与链传播方向（H→L0→…→L9）相反，每轮恰推进一跳（同轮实时
        // 可见律的正序链会单轮穿全链，钉不到轮帽）。L_i 等 peer_of(i+1)
        //（边 → 持有者 L_{i+1}）、持 peer_of(i) 的 RECV；L9 纯睡持
        // peer_of(9)；H 等 peer_of(0)。基数：H=9、L 全 0。
        for k in 0..10u32 {
            let i = 9 - k as usize; // 数组序 k = L_{9-k}
            if k == 0 {
                sleepers.push(Sleeper { key: WaitKey::PureSleep, wait_signals: 0, obj_kind: ObjKind::Other, peer: None, prio_effective: 0, pi_inherited: 0 });
            } else {
                sleepers.push(Sleeper { key: WaitKey::Obj(peer_of(i + 1)), wait_signals: SIGNAL_WRITABLE, obj_kind: ObjKind::Channel, peer: Some(peer_of(i + 1)), prio_effective: 0, pi_inherited: 0 });
            }
            holders.push(HolderFace::from_pairs(&[(peer_of(i), RIGHT_RECV)]));
        }
        sleepers.push(Sleeper { key: WaitKey::Obj(peer_of(0)), wait_signals: SIGNAL_WRITABLE, obj_kind: ObjKind::Channel, peer: Some(peer_of(0)), prio_effective: 9, pi_inherited: 0 });
        holders.push(HolderFace::new()); // H（下标 10）：无持有面
        let a = propagate(&sleepers, &holders);
        let b = propagate_cached(&sleepers, &holders, 64);
        assert_eq!(a, b);
        // 帽语义锚点：第 k 轮达 L_{k-1}；轮帽 8 ⇒ L7（下标 2）恰达、
        // L8（下标 1）/L9（下标 0）差一/两跳按已达值 0。
        assert_eq!(a[10], 0); // H：无人向其捐赠
        assert_eq!(a[9], 9); // L0：第 1 轮即达
        assert_eq!(a[2], 9); // L7：第 8 轮恰达帽内末位
        assert_eq!(a[1], 0); // L8：需第 9 轮 > 帽 → 按已达值（0）
        assert_eq!(a[0], 0); // L9：链尾
    }

    // ---- 建相趟表主序一遍扫（2026-11-25）：一遍扫判定与边序列展开 ----

    /// 定数伪随机（xorshift64*）——不引外部依赖。
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// 对象地址：步长 0x30（非 2 的幂——地址第 4 到 9 位在下标模 64 上取遍
    /// 位图 64 位，下标差 64 的两个对象即地址低位撞车）。
    fn pool_obj(i: u64) -> ObjId {
        0x4000 + (i * 0x30) as ObjId
    }

    #[test]
    fn test_holder_hits_scan_matches_holder_has() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for trial in 0..4000usize {
            let pool = 1 + rng.below(80); // 对象池大小
            let slots: Vec<(ObjId, Rights)> = (0..rng.below(60))
                .map(|_| (pool_obj(rng.below(pool)), rng.below(8) << 8))
                .collect();
            let face = HolderFace::from_pairs(&slots);
            let keys: Vec<(ObjId, Rights)> = (0..rng.below(20))
                .map(|_| {
                    // 八成取池内对象、两成取池外（必不持有）；两成需求位为零。
                    let o = if rng.below(5) < 4 {
                        pool_obj(rng.below(pool))
                    } else {
                        pool_obj(pool + rng.below(50))
                    };
                    let need = if rng.below(5) == 0 { 0 } else { rng.below(8) << 8 };
                    (o, need)
                })
                .collect();
            let got = holder_hits_scan(slots.iter().copied(), &keys);
            let want: u64 = keys
                .iter()
                .enumerate()
                .map(|(i, (o, n))| if face.holder_has(*o, *n) { 1u64 << i } else { 0 })
                .sum();
            assert_eq!(got, want, "trial {}：slots={:?} keys={:?}", trial, slots, keys);
        }
    }

    #[test]
    fn test_holder_hits_scan_boundaries() {
        // 空键集 / 空槽集：恒 0。
        let slots = [(pool_obj(1), RIGHT_RECV), (pool_obj(2), RIGHT_SEND)];
        assert_eq!(holder_hits_scan(slots.iter().copied(), &[]), 0);
        let none: [(ObjId, Rights); 0] = [];
        assert_eq!(holder_hits_scan(none.iter().copied(), &[(pool_obj(1), RIGHT_RECV)]), 0);

        // 64 键（位图满）：全中 = 全 1；65 键（超位图容量）= 0，不截断成部分解。
        let slots64: Vec<(ObjId, Rights)> = (0..64).map(|i| (pool_obj(i), RIGHT_RECV)).collect();
        let keys64: Vec<(ObjId, Rights)> = (0..64).map(|i| (pool_obj(i), RIGHT_RECV)).collect();
        assert_eq!(holder_hits_scan(slots64.iter().copied(), &keys64), u64::MAX);
        let keys65: Vec<(ObjId, Rights)> = (0..65).map(|i| (pool_obj(i), RIGHT_RECV)).collect();
        assert_eq!(holder_hits_scan(slots64.iter().copied(), &keys65), 0);

        // 需求位为零的键：对象在表也不中（holder_has 同款先拒）；错向 right 不中。
        let keys = [(pool_obj(1), 0), (pool_obj(1), RIGHT_SEND), (pool_obj(2), RIGHT_SEND)];
        assert_eq!(holder_hits_scan(slots.iter().copied(), &keys), 1 << 2);
    }

    #[test]
    fn test_holder_hits_scan_bloom_false_positive_is_only_a_cost() {
        // 位图假阳性：表里是 pool_obj(3)，键里的 pool_obj(miss) 与它位号相同但
        // 不在表——位图放行后逐键比较须判不中；同表同位的真键照中。撞车对象
        // 按位号搜出来（不写死下标：散列常量调整时测试自随）。
        let miss = (1..512u64)
            .map(|i| pool_obj(i))
            .find(|&o| obj_bit(o) == obj_bit(pool_obj(3)) && o != pool_obj(3))
            .expect("撞车前提：512 个对象里必有同位号的");
        let slots = [(pool_obj(3), RIGHT_RECV)];
        let keys = [(miss, RIGHT_RECV), (pool_obj(3), RIGHT_RECV)];
        assert_eq!(holder_hits_scan(slots.iter().copied(), &keys), 1 << 1);
    }

    #[test]
    fn test_obj_bit_spreads_aligned_neighbors() {
        // 位号必须吃进高位：对齐的相邻地址（内核对象形态——256 字节步进；再
        // 压到 32 字节步进）落不少于 56 个位号。按地址低位取号时 256 字节步进的
        // 全部对象只有 4 个位号，本测试红。
        for (base, stride) in [(0x4000_0000usize, 0x100usize), (0x4000_0100usize, 0x100usize), (0x8000usize, 0x20usize)] {
            let mut seen = [false; 64];
            for i in 0..256usize {
                seen[obj_bit(base + i * stride) as usize] = true;
            }
            let distinct = seen.iter().filter(|b| **b).count();
            assert!(distinct >= 56, "步进 {stride:#x}：256 个相邻对象只落 {distinct} 个位号");
        }
        // 相邻对象不全同位：连续 16 个 256 字节步进的对象至少占 9 个位号（乘移
        // 散列下这一列实测 11 个；按地址低位取号只有 4 个）。
        let mut seen = [false; 64];
        for i in 0..16usize {
            seen[obj_bit(0x4000_0000usize + i * 0x100) as usize] = true;
        }
        assert!(seen.iter().filter(|b| **b).count() >= 9, "16 个相邻对象同位过多");
    }

    #[test]
    fn test_holder_hits_scan_clustered_heap_rejects_most() {
        // 成簇堆上的预筛：表持有 200 个 32 字节步进的相邻对象，键是另一段
        // 成簇地址里的 8 个相邻对象（都不在表里）。结果须为 0（与逐键判定
        // 一致）；键集的位号须两两不同——位图只有 64 位，键挤在少数位上等于
        // 把表里大半的槽放行。
        let slots: Vec<(ObjId, Rights)> = (0..200).map(|i| (0x5000_0000usize + i * 0x20, RIGHT_RECV)).collect();
        let keys: Vec<(ObjId, Rights)> = (0..8).map(|i| (0x6000_0000usize + i * 0x20, RIGHT_RECV)).collect();
        assert_eq!(holder_hits_scan(slots.iter().copied(), &keys), 0);
        let mut bits = [false; 64];
        for (o, _) in &keys {
            bits[obj_bit(*o) as usize] = true;
        }
        assert_eq!(bits.iter().filter(|b| **b).count(), keys.len(), "8 个相邻键的位号须两两不同");
    }

    #[test]
    fn test_edge_build_table_major_matches_nested_scan() {
        let mut rng = Rng(0x1234_5678_8765_4321);
        let (mut saw_overflow, mut saw_empty, mut saw_uncapped) = (0usize, 0usize, 0usize);
        for trial in 0..4000usize {
            let n_tables = 1 + rng.below(5) as usize;
            let tables: Vec<HolderFace> = (0..n_tables)
                .map(|_| {
                    let pairs: Vec<(ObjId, Rights)> = (0..rng.below(14))
                        .map(|_| (pool_obj(rng.below(40)), rng.below(4) << 8))
                        .collect();
                    HolderFace::from_pairs(&pairs)
                })
                .collect();
            let cand_tables: Vec<u8> = (0..rng.below(30))
                .map(|_| rng.below(n_tables as u64) as u8)
                .collect();
            let donors: Vec<(ObjId, Rights)> = (0..rng.below(12))
                .map(|_| {
                    let need = match rng.below(3) {
                        0 => RIGHT_RECV,
                        1 => RIGHT_SEND,
                        _ => RIGHT_RECV | RIGHT_SEND,
                    };
                    (pool_obj(rng.below(40)), need)
                })
                .collect();
            let hits: Vec<u64> = tables
                .iter()
                .map(|t| holder_hits_scan(t.slots.iter().copied(), &donors))
                .collect();
            // 参照：原嵌套扫描（外捐赠者、内候选者、逐候选者整表 holder_has）。
            let mut want: Vec<(u8, u16)> = Vec::new();
            for (d, (peer, need)) in donors.iter().enumerate() {
                for (c, &t) in cand_tables.iter().enumerate() {
                    if tables[t as usize].holder_has(*peer, *need) {
                        want.push((d as u8, c as u16));
                    }
                }
            }
            // 帽取 0 到 边数+2：恒含「恰溢出」「恰不溢出」两沿与帽零。
            let cap = rng.below(want.len() as u64 + 3) as usize;
            let mut out = vec![(0u8, 0u16); cap];
            match edge_build_table_major(&cand_tables, &hits, donors.len(), &mut out) {
                Ok(n) => {
                    assert!(n <= cap, "trial {}", trial);
                    assert_eq!(&out[..n], &want[..], "trial {}：边序列须逐条同序", trial);
                    if !want.is_empty() && want.len() < cap {
                        saw_uncapped += 1;
                    }
                }
                Err(n) => {
                    assert_eq!(n, cap, "trial {}：达帽前已写边数须恰为帽", trial);
                    assert!(want.len() > cap, "trial {}：未溢出却报溢出", trial);
                    assert_eq!(&out[..n], &want[..n], "trial {}", trial);
                    saw_overflow += 1;
                }
            }
            if want.is_empty() {
                saw_empty += 1;
            }
        }
        assert!(
            saw_overflow > 500 && saw_empty > 200 && saw_uncapped > 300,
            "样本覆盖不足：溢出 {} 空 {} 不溢出 {}",
            saw_overflow,
            saw_empty,
            saw_uncapped
        );
    }

    #[test]
    fn test_edge_build_table_major_shape() {
        // 零捐赠者 / 零候选者：零边、不溢出（帽零也照常 Ok(0)）。
        let mut out = [(0u8, 0u16); 2];
        assert_eq!(edge_build_table_major(&[], &[0], 0, &mut out), Ok(0));
        assert_eq!(edge_build_table_major(&[], &[], 3, &mut out), Ok(0));
        assert_eq!(edge_build_table_major(&[0, 1], &[u64::MAX, 1], 64, &mut out), Err(2));

        // 候选者表下标越界（调用方违约面）：按不持有处理，不 panic。
        let mut out = [(0u8, 0u16); 4];
        assert_eq!(edge_build_table_major(&[0, 9, 1], &[1, 1], 1, &mut out), Ok(2));
        assert_eq!(out, [(0, 0), (0, 2), (0, 0), (0, 0)]);
    }
}
