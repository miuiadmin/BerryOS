//! 升级锚点保留策略核（backup-sync 契约一条款 2 首刀）——跨主版本 OTA
//! 前的本地安全网。
//!
//! 跨主版本系统 OTA 升级前必钉一个本地快照锚点。锚点保留
//! [`RETENTION_NS`]（72 小时）：窗内恒保留并作应用沙箱数据的回指目标，满窗
//! 列后台释放候选；释放只及不再引用的历史 CoW 差量块。时间由调用方给——
//! 库不读钟、不碰 BerryFS、不碰 OTA 面。
//!
//! 策略形契约（本刀定，落决策行）：
//!
//! - **是否跨主版本**只看调用方给的旧、新主号（[`cross_major`]）：不等即
//!   跨（降主版本同样算——回退前也要有安全网）。
//! - **满 72 小时** = `now − pinned >= RETENTION_NS`，边界那一纳秒算满；差
//!   1 纳秒仍是窗内。
//! - **时间倒退保守**：`now < pinned` 时年龄算不出来，锚点按窗内处理
//!   （[`AnchorState::Retained`]）——时钟回拨只会让锚点多留，绝不会提前
//!   列释放候选。
//! - **回指目标** = 最近钉入且仍在窗内的那个锚点（按钉入序取，不看时刻
//!   大小——时钟回拨后钉入序仍是序）。释放候选不再当回指目标：它的差量
//!   块可能正在被后台释放，回指上去就是悬空引用。
//! - **锚表**定容（[`ANCHORS_MAX`]）、按钉入序排。窗内的锚点永不被挤，
//!   离表只有一条路——满窗后被 [`AnchorTable::take_release_candidate`]
//!   摘走；表满再钉是 [`AnchorErr::TableFull`]（loud），库不替调用方丢
//!   锚点。
//! - 同一 `gen` 再钉是幂等的，钉入时刻不刷新：保留窗从首次钉入起算，反复
//!   调用不会把锚点无限续命。

/// 锚点保留窗（纳秒）：条款 2 的「72 小时保留」。
pub const RETENTION_NS: u64 = 72 * 60 * 60 * 1_000_000_000;

/// 锚表容量（契约未写，本刀定的帽）：72 小时窗内跨主版本升级 8 次已远超
/// 现实频度；每格 16 字节。
pub const ANCHORS_MAX: usize = 8;

/// 一个升级锚点：快照代际与钉入时刻。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Anchor {
    /// 锚住的快照代际（`CREATE_RO_SNAPSHOT(gen_id)` 的 `gen_id`，调用方的不
    /// 透明句柄）。
    pub gen: u64,
    /// 钉入时刻（调用方给的 `now_ns`；保留窗自此起算）。
    pub pinned_at_ns: u64,
}

/// 锚点在某一时刻的保留状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorState {
    /// 窗内：恒保留，可作回指目标。
    Retained,
    /// 满 72 小时：列后台释放候选。
    ReleaseCandidate,
}

/// 旧、新版本号是否跨主版本。
pub const fn cross_major(old_major: u32, new_major: u32) -> bool {
    old_major != new_major
}

/// 钉于 `pinned_at_ns` 的锚点在 `now_ns` 时刻的保留状态。时间倒退（`now_ns`
/// 早于钉入时刻）按窗内处理。
pub fn anchor_state(pinned_at_ns: u64, now_ns: u64) -> AnchorState {
    match now_ns.checked_sub(pinned_at_ns) {
        Some(age) if age >= RETENTION_NS => AnchorState::ReleaseCandidate,
        _ => AnchorState::Retained,
    }
}

/// 释放只及不再引用的历史 CoW 差量块：把一张释放候选锚点的差量块清单逐
/// 个过「还被引用吗」的问询，不再被引用的交给 `on_release`，返回放行的
/// 块数。
///
/// `still_referenced` 由调用方答（活树、任何仍在窗内的锚点是否引用着这
/// 块）。`blocks` 是调用方给的清单，库不查重：同一块出现几次就放行几次。
pub fn for_each_releasable_block(
    blocks: &[u64],
    mut still_referenced: impl FnMut(u64) -> bool,
    mut on_release: impl FnMut(u64),
) -> usize {
    let mut released = 0;
    for &block in blocks {
        if !still_referenced(block) {
            on_release(block);
            released += 1;
        }
    }
    released
}

/// 钉锚点被拒的理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorErr {
    /// 锚表已满：窗内的锚点不挤。先把满窗的候选走完释放循环再来钉；还满
    /// 就是保留窗内已经钉了一整表。
    TableFull,
}

/// 一次钉入的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pin {
    /// 新钉入。
    Fresh,
    /// 同一 `gen` 早已在表里：幂等，钉入时刻不刷新。
    AlreadyPinned,
}

/// 一次升级前核的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upgrade {
    /// 主号相同：不跨主版本，不钉。
    NotCrossMajor,
    /// 跨主版本：钉了一个新锚点。
    Pinned,
    /// 跨主版本：该 `gen` 的锚点早已在表里。
    AlreadyPinned,
}

/// 升级锚点表：定容 [`ANCHORS_MAX`] 格，按钉入序排。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnchorTable {
    /// 占用段在前（`slots[..len]`），尾段恒为空。
    slots: [Option<Anchor>; ANCHORS_MAX],
    len: usize,
}

impl AnchorTable {
    /// 空表。
    pub const fn new() -> Self {
        AnchorTable {
            slots: [None; ANCHORS_MAX],
            len: 0,
        }
    }

    /// 容量（格数）。
    pub const fn capacity(&self) -> usize {
        ANCHORS_MAX
    }

    /// 表里的锚点数。
    pub fn len(&self) -> usize {
        self.len
    }

    /// 表里是否没有锚点。
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn position(&self, gen: u64) -> Option<usize> {
        self.iter().position(|a| a.gen == gen)
    }

    /// 钉一个锚点（钉入时刻 = `now_ns`）。同一 `gen` 再钉幂等；表满拒。
    pub fn pin(&mut self, gen: u64, now_ns: u64) -> Result<Pin, AnchorErr> {
        if self.position(gen).is_some() {
            return Ok(Pin::AlreadyPinned);
        }
        if self.len == ANCHORS_MAX {
            return Err(AnchorErr::TableFull);
        }
        self.slots[self.len] = Some(Anchor {
            gen,
            pinned_at_ns: now_ns,
        });
        self.len += 1;
        Ok(Pin::Fresh)
    }

    /// 升级前核：跨主版本才钉（「必钉」——钉不上是 [`AnchorErr::TableFull`]，
    /// 由调用方定要不要带着这个结果继续升级）。
    pub fn on_upgrade(
        &mut self,
        old_major: u32,
        new_major: u32,
        gen: u64,
        now_ns: u64,
    ) -> Result<Upgrade, AnchorErr> {
        if !cross_major(old_major, new_major) {
            return Ok(Upgrade::NotCrossMajor);
        }
        Ok(match self.pin(gen, now_ns)? {
            Pin::Fresh => Upgrade::Pinned,
            Pin::AlreadyPinned => Upgrade::AlreadyPinned,
        })
    }

    /// 按 `gen` 查锚点。
    pub fn get(&self, gen: u64) -> Option<Anchor> {
        self.iter().find(|a| a.gen == gen)
    }

    /// 回指目标：最近钉入且在 `now_ns` 仍在窗内的锚点。没有就 None（窗内
    /// 没有锚点可回）。
    pub fn rollback_target(&self, now_ns: u64) -> Option<Anchor> {
        self.iter()
            .filter(|a| anchor_state(a.pinned_at_ns, now_ns) == AnchorState::Retained)
            .last()
    }

    /// 满窗的锚点（后台释放候选），按钉入序（最旧的在前）。只列不摘。
    pub fn release_candidates(&self, now_ns: u64) -> impl Iterator<Item = Anchor> + '_ {
        self.iter()
            .filter(move |a| anchor_state(a.pinned_at_ns, now_ns) == AnchorState::ReleaseCandidate)
    }

    /// 摘走最旧的那个满窗锚点并交还调用方（由它去解除钉住、释放不再被
    /// 引用的差量块）。`now_ns` 时刻没有满窗锚点就 None——窗内的锚点在这
    /// 一步恒不被摘。
    pub fn take_release_candidate(&mut self, now_ns: u64) -> Option<Anchor> {
        let i = self
            .iter()
            .position(|a| anchor_state(a.pinned_at_ns, now_ns) == AnchorState::ReleaseCandidate)?;
        let taken = self.slots[i].unwrap();
        self.slots.copy_within(i + 1..self.len, i);
        self.len -= 1;
        self.slots[self.len] = None;
        Some(taken)
    }

    /// 全部锚点，按钉入序（最旧的在前）。
    pub fn iter(&self) -> impl Iterator<Item = Anchor> + '_ {
        self.slots[..self.len].iter().map(|a| a.unwrap())
    }
}

impl Default for AnchorTable {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: u64 = 3_600 * 1_000_000_000;
    const T0: u64 = 1_700_000_000_000_000_000;

    fn anchor(gen: u64, at: u64) -> Anchor {
        Anchor {
            gen,
            pinned_at_ns: at,
        }
    }

    #[test]
    fn same_major_does_not_pin() {
        let mut t = AnchorTable::new();
        for (old, new) in [(1u32, 1u32), (0, 0), (7, 7), (u32::MAX, u32::MAX)] {
            assert!(!cross_major(old, new));
            assert_eq!(
                t.on_upgrade(old, new, 100 + u64::from(old), T0),
                Ok(Upgrade::NotCrossMajor)
            );
        }
        assert!(t.is_empty());
        assert_eq!(t.len(), 0);
        assert!(t.rollback_target(T0).is_none());
    }

    #[test]
    fn different_major_always_pins() {
        // 升与降都算跨主版本。
        for (old, new) in
            [(1u32, 2u32), (2, 1), (0, 1), (1, 0), (u32::MAX, 0), (0, u32::MAX), (3, 5)]
        {
            let mut t = AnchorTable::new();
            assert!(cross_major(old, new));
            assert_eq!(t.on_upgrade(old, new, 0, T0), Ok(Upgrade::Pinned));
            assert_eq!(t.get(0), Some(anchor(0, T0)));
            assert_eq!(t.len(), 1);
            assert_eq!(t.rollback_target(T0), Some(anchor(0, T0)));
        }
    }

    #[test]
    fn not_full_72h_is_retained_full_72h_is_candidate() {
        // 差 1 纳秒仍窗内；边界那一纳秒算满。
        for pinned in [0u64, T0, u64::MAX - RETENTION_NS] {
            assert_eq!(anchor_state(pinned, pinned), AnchorState::Retained);
            assert_eq!(anchor_state(pinned, pinned + RETENTION_NS / 2), AnchorState::Retained);
            assert_eq!(anchor_state(pinned, pinned + RETENTION_NS - 1), AnchorState::Retained);
            assert_eq!(anchor_state(pinned, pinned + RETENTION_NS), AnchorState::ReleaseCandidate);
        }
        assert_eq!(anchor_state(0, RETENTION_NS + 1), AnchorState::ReleaseCandidate);
        assert_eq!(anchor_state(0, u64::MAX), AnchorState::ReleaseCandidate);
        // 贴顶：年龄恰 72 小时，减法不出界。
        assert_eq!(anchor_state(u64::MAX - RETENTION_NS, u64::MAX), AnchorState::ReleaseCandidate);
        assert_eq!(anchor_state(u64::MAX - RETENTION_NS + 1, u64::MAX), AnchorState::Retained);
        assert_eq!(anchor_state(u64::MAX, u64::MAX), AnchorState::Retained);

        // 同一条边界落在表上：未满 72 小时不列候选、摘不走；满 72 小时列候选、摘得走。
        let mut t = AnchorTable::new();
        t.pin(5, T0).unwrap();
        assert_eq!(t.release_candidates(T0 + RETENTION_NS - 1).count(), 0);
        assert_eq!(t.take_release_candidate(T0 + RETENTION_NS - 1), None);
        assert_eq!(t.len(), 1);
        assert_eq!(
            t.release_candidates(T0 + RETENTION_NS).collect::<Vec<_>>(),
            vec![anchor(5, T0)]
        );
        assert_eq!(t.take_release_candidate(T0 + RETENTION_NS), Some(anchor(5, T0)));
        assert!(t.is_empty());
        assert_eq!(t.take_release_candidate(T0 + RETENTION_NS), None);
    }

    #[test]
    fn rollback_target_is_always_available_inside_the_window() {
        // 单锚点：窗内任一时刻都取得到，且就是它。
        for pinned in [0u64, 1, T0, u64::MAX - RETENTION_NS] {
            let mut t = AnchorTable::new();
            assert_eq!(t.pin(9, pinned), Ok(Pin::Fresh));
            for off in [
                0u64,
                1,
                RETENTION_NS / 3,
                RETENTION_NS / 2,
                RETENTION_NS - 2,
                RETENTION_NS - 1,
            ] {
                assert_eq!(
                    t.rollback_target(pinned + off),
                    Some(anchor(9, pinned)),
                    "pinned {pinned} off {off}"
                );
            }
            // 满窗之后不再当回指目标（哪怕还没被摘走）。
            assert_eq!(t.rollback_target(pinned + RETENTION_NS), None);
            assert_eq!(t.len(), 1);
        }
        // 多锚点都在窗内：目标恒可取，取最近钉入的那个。
        let mut t = AnchorTable::new();
        t.pin(1, T0).unwrap();
        t.pin(2, T0 + H).unwrap();
        t.pin(3, T0 + 2 * H).unwrap();
        for now in [T0, T0 + H, T0 + 2 * H, T0 + 71 * H] {
            let target = t.rollback_target(now).expect("窗内必有回指目标");
            assert_eq!(target.gen, 3);
        }
        // 最老的过期、次老的过期：目标仍是还留在窗内里最近的那个。
        assert_eq!(t.rollback_target(T0 + 72 * H).map(|a| a.gen), Some(3));
        assert_eq!(t.rollback_target(T0 + 73 * H).map(|a| a.gen), Some(3));
        assert_eq!(t.rollback_target(T0 + 74 * H - 1).map(|a| a.gen), Some(3));
        // 全部满窗：没有回指目标。
        assert_eq!(t.rollback_target(T0 + 74 * H), None);
    }

    #[test]
    fn anchors_pinned_in_window_never_leave_by_themselves() {
        let mut t = AnchorTable::new();
        assert_eq!(t.capacity(), ANCHORS_MAX);
        // 钉满一整表：第 g 号钉在 T0 + (g−1) 小时。
        for g in 1..=ANCHORS_MAX as u64 {
            assert_eq!(t.pin(g, T0 + (g - 1) * H), Ok(Pin::Fresh));
        }
        assert_eq!(t.len(), ANCHORS_MAX);
        // 表满：新 gen 拒；已在表里的 gen 仍幂等成功。
        let full_at = T0 + 2 * H;
        assert_eq!(t.pin(99, full_at), Err(AnchorErr::TableFull));
        assert_eq!(t.pin(1, full_at), Ok(Pin::AlreadyPinned));
        assert_eq!(t.on_upgrade(1, 2, 99, full_at), Err(AnchorErr::TableFull));
        assert_eq!(t.on_upgrade(1, 2, 2, full_at), Ok(Upgrade::AlreadyPinned));
        assert_eq!(t.get(99), None);
        // 窗内的锚点到点也摘不走；只有满窗的摘得走。
        assert_eq!(t.take_release_candidate(T0 + 71 * H), None);
        assert_eq!(t.take_release_candidate(T0 + 72 * H - 1), None);
        assert_eq!(t.len(), ANCHORS_MAX);
        assert_eq!(t.take_release_candidate(T0 + 72 * H), Some(anchor(1, T0)));
        assert_eq!(t.len(), ANCHORS_MAX - 1);
        assert_eq!(t.take_release_candidate(T0 + 72 * H), None, "2 号还差一小时才满窗");
        let want: Vec<Anchor> = (2..=ANCHORS_MAX as u64).map(|g| anchor(g, T0 + (g - 1) * H)).collect();
        assert_eq!(t.iter().collect::<Vec<_>>(), want);
        assert_eq!(t.get(1), None);
        assert_eq!(t.get(2), Some(anchor(2, T0 + H)));
        // 腾出格子之后钉得上；钉入序接在后面。
        assert_eq!(t.pin(99, T0 + 72 * H), Ok(Pin::Fresh));
        assert_eq!(t.len(), ANCHORS_MAX);
        let want: Vec<u64> = (2..=ANCHORS_MAX as u64).chain([99]).collect();
        assert_eq!(t.iter().map(|a| a.gen).collect::<Vec<_>>(), want);
    }

    #[test]
    fn repinning_same_gen_is_idempotent_and_does_not_extend_the_window() {
        let mut t = AnchorTable::new();
        assert_eq!(t.pin(4, T0), Ok(Pin::Fresh));
        // 71 小时后再钉同一 gen：不占新格、不刷新钉入时刻。
        assert_eq!(t.pin(4, T0 + 71 * H), Ok(Pin::AlreadyPinned));
        assert_eq!(t.len(), 1);
        assert_eq!(t.get(4), Some(anchor(4, T0)));
        // 保留窗从首次钉入起算：满 72 小时照样列候选（没被续命到 143 小时）。
        assert_eq!(t.release_candidates(T0 + 72 * H).count(), 1);
        assert_eq!(t.rollback_target(T0 + 72 * H), None);
    }

    #[test]
    fn time_going_backwards_is_conservative() {
        // 钉入时刻晚于当前时刻：按窗内处理（多留，不提前列候选）。
        assert_eq!(anchor_state(T0, T0 - 1), AnchorState::Retained);
        assert_eq!(anchor_state(T0, 0), AnchorState::Retained);
        let mut t = AnchorTable::new();
        t.pin(1, T0).unwrap();
        assert_eq!(t.release_candidates(0).count(), 0);
        assert_eq!(t.take_release_candidate(0), None);
        assert_eq!(t.len(), 1);
        assert_eq!(t.rollback_target(0), Some(anchor(1, T0)));
        // 时钟回拨后再钉一个：钉入序仍是序——回指目标是后钉的那个。
        t.pin(2, T0 - H).unwrap();
        assert_eq!(t.rollback_target(T0).map(|a| a.gen), Some(2));
        // 回拨后的那个先满窗：摘得走它，留下的仍是回指目标。
        assert_eq!(t.take_release_candidate(T0 - H + 72 * H).map(|a| a.gen), Some(2));
        assert_eq!(t.iter().collect::<Vec<_>>(), vec![anchor(1, T0)]);
        assert_eq!(t.rollback_target(T0 - H + 72 * H).map(|a| a.gen), Some(1));
    }

    #[test]
    fn taking_candidates_keeps_pin_order() {
        let mut t = AnchorTable::new();
        for g in 1..=ANCHORS_MAX as u64 {
            t.pin(g, T0).unwrap();
        }
        let all = T0 + RETENTION_NS;
        // 全部满窗：按钉入序逐个摘走，剩下的次序不变。
        assert_eq!(t.take_release_candidate(all), Some(anchor(1, T0)));
        let rest: Vec<u64> = (2..=ANCHORS_MAX as u64).collect();
        assert_eq!(t.iter().map(|a| a.gen).collect::<Vec<_>>(), rest);
        assert_eq!(t.release_candidates(all).map(|a| a.gen).collect::<Vec<_>>(), rest);
        for g in rest {
            assert_eq!(t.take_release_candidate(all).map(|a| a.gen), Some(g));
        }
        assert_eq!(t.take_release_candidate(all), None);
        assert!(t.is_empty());
        // 空表再钉：从第一格用起。
        t.pin(5, T0).unwrap();
        assert_eq!(t.iter().collect::<Vec<_>>(), vec![anchor(5, T0)]);
        // 摘最老的那个：后面的整体前移。
        t.pin(6, T0 + 1).unwrap();
        t.pin(7, T0 + 2).unwrap();
        assert_eq!(t.take_release_candidate(T0 + 1 + RETENTION_NS).map(|a| a.gen), Some(5));
        assert_eq!(t.take_release_candidate(T0 + 1 + RETENTION_NS).map(|a| a.gen), Some(6));
        assert_eq!(t.iter().map(|a| a.gen).collect::<Vec<_>>(), vec![7]);
    }

    #[test]
    fn release_touches_only_unreferenced_blocks() {
        // 引用着的（活树或窗内锚点还在用）一律不放行；放行的保持清单次序。
        let blocks = [10u64, 20, 30, 40, 50, 60];
        let mut asked = 0usize;
        let referenced = |b: u64| {
            asked += 1;
            matches!(b, 20 | 40 | 60)
        };
        let mut released = Vec::new();
        let n = for_each_releasable_block(&blocks, referenced, |b| released.push(b));
        assert_eq!(n, 3);
        assert_eq!(released, vec![10, 30, 50]);
        assert_eq!(asked, blocks.len(), "每块恰好问一次");
        // 清空 / 全被引用：零放行，回调不响。
        let mut calls = 0usize;
        assert_eq!(for_each_releasable_block(&[], |_| true, |_| calls += 1), 0);
        assert_eq!(for_each_releasable_block(&blocks, |_| true, |_| calls += 1), 0);
        assert_eq!(calls, 0);
        // 全不被引用：全放行。
        let mut released = Vec::new();
        assert_eq!(for_each_releasable_block(&blocks, |_| false, |b| released.push(b)), 6);
        assert_eq!(released, blocks);
        // 库不查重（契约如头注所写）：同一块出现几次就放行几次。
        let mut released = Vec::new();
        assert_eq!(for_each_releasable_block(&[7u64, 7, 8, 7], |_| false, |b| released.push(b)), 4);
        assert_eq!(released, vec![7, 7, 8, 7]);
        // 代际与块号的极值都是普通值。
        let mut released = Vec::new();
        let extremes = [0u64, u64::MAX, 1];
        assert_eq!(for_each_releasable_block(&extremes, |b| b == 0, |b| released.push(b)), 2);
        assert_eq!(released, vec![u64::MAX, 1]);
    }

    /// 模型对拍：锚表是「按钉入序的定容清单」，一张长命的表走随机操作，逐
    /// 步与 Vec 模型对照；保留状态另写一份独立参照（不借被测的分类函数）。
    #[test]
    fn storm_against_vector_model() {
        fn state_ref(pinned: u64, now: u64) -> AnchorState {
            if now < pinned || now - pinned < 72 * H {
                AnchorState::Retained
            } else {
                AnchorState::ReleaseCandidate
            }
        }
        let mut r = 0xA11C_0001u64;
        let mut next = || {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            r
        };
        let mut t = AnchorTable::new();
        let mut model: Vec<Anchor> = Vec::new();
        let mut full_hits = 0usize;
        let mut idempotent_hits = 0usize;
        let mut fresh_hits = 0usize;
        let mut takes = 0usize;
        let mut refused_takes = 0usize;
        for _ in 0..60_000 {
            let op = next() % 3;
            let gen = next() % 12;
            // 问询时刻取在三个保留窗宽的范围内，偶尔取极值——过期与窗内都成
            // 规模。钉入时刻只取普通域：钉在 u64::MAX 上的锚点永不满窗，混进来
            // 会把定容的表永久占满、风暴后半段空转。
            let now = match next() % 16 {
                0 => 0,
                1 => u64::MAX,
                _ => next() % (3 * RETENTION_NS),
            };
            let pinned_at = next() % (3 * RETENTION_NS);
            let op_now = if op == 0 { pinned_at } else { now };
            let before = t;
            // 「窗内恒保留」：此刻（这一步操作自己的时刻）仍在窗内的锚点，这
            // 一步操作之后必还在表里。
            let retained_before: Vec<u64> = t
                .iter()
                .filter(|a| state_ref(a.pinned_at_ns, op_now) == AnchorState::Retained)
                .map(|a| a.gen)
                .collect();
            match op {
                0 => {
                    let got = t.pin(gen, pinned_at);
                    let want = if model.iter().any(|a| a.gen == gen) {
                        idempotent_hits += 1;
                        Ok(Pin::AlreadyPinned)
                    } else if model.len() == ANCHORS_MAX {
                        full_hits += 1;
                        Err(AnchorErr::TableFull)
                    } else {
                        fresh_hits += 1;
                        model.push(anchor(gen, pinned_at));
                        Ok(Pin::Fresh)
                    };
                    assert_eq!(got, want, "pin gen {gen} at {pinned_at}");
                    if got != Ok(Pin::Fresh) {
                        assert_eq!(t, before, "被拒或幂等的钉入不动表");
                    }
                }
                1 => {
                    let got = t.take_release_candidate(now);
                    match model
                        .iter()
                        .position(|a| state_ref(a.pinned_at_ns, now) == AnchorState::ReleaseCandidate)
                    {
                        Some(i) => {
                            takes += 1;
                            assert_eq!(got, Some(model.remove(i)));
                        }
                        None => {
                            refused_takes += 1;
                            assert_eq!(got, None);
                            assert_eq!(t, before, "没摘走就不动表");
                        }
                    }
                }
                _ => {}
            }
            for g in retained_before {
                assert!(
                    t.get(g).is_some(),
                    "窗内锚点 {g} 在 now {now} 这一步被摘掉了"
                );
            }
            // 逐步对照：长命表与「照模型重新钉出来的新表」逐格相等（摘走之后
            // 不留残影），再看长度、按代际查、回指目标与候选清单。
            let mut rebuilt = AnchorTable::new();
            for a in &model {
                assert_eq!(rebuilt.pin(a.gen, a.pinned_at_ns), Ok(Pin::Fresh));
            }
            assert_eq!(t, rebuilt, "表内容与钉入序");
            assert_eq!(t.len(), model.len());
            assert_eq!(t.is_empty(), model.is_empty());
            assert_eq!(t.iter().collect::<Vec<_>>(), model);
            for g in 0..12u64 {
                assert_eq!(t.get(g), model.iter().copied().find(|a| a.gen == g));
            }
            let want_target = model
                .iter()
                .copied()
                .filter(|a| state_ref(a.pinned_at_ns, now) == AnchorState::Retained)
                .last();
            assert_eq!(t.rollback_target(now), want_target, "now {now}");
            let want_cands: Vec<Anchor> = model
                .iter()
                .copied()
                .filter(|a| state_ref(a.pinned_at_ns, now) == AnchorState::ReleaseCandidate)
                .collect();
            assert_eq!(t.release_candidates(now).collect::<Vec<_>>(), want_cands);
        }
        // 风暴不是空转：每条路径都成规模。
        assert!(full_hits > 1_000, "表满 {full_hits}");
        assert!(idempotent_hits > 1_000, "幂等 {idempotent_hits}");
        assert!(fresh_hits > 1_000, "新钉 {fresh_hits}");
        assert!(takes > 1_000, "摘走 {takes}");
        assert!(refused_takes > 1_000, "摘不走 {refused_takes}");
    }
}
