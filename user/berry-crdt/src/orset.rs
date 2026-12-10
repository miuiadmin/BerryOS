//! OR-Set：加胜的观察删除集。

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use crate::Stamp;

/// OR-Set（Observed-Remove Set，加胜）：每次加立一枚新令牌——就是那笔操作的戳；
/// 删只针对令牌，被删的令牌进墓碑。并发的「一加一删」之后元素仍在（删掉的只是
/// 删的那一刻观察到的令牌），删后再加不丢元素。
///
/// 状态是操作集合的并：两张表（在席令牌与墓碑令牌）都不存空集，同一批操作以任意
/// 次序到达，落成的状态逐字相等。删除操作带上它删掉的令牌（[`Self::remove`] 的
/// 返回值），在别的副本经 [`Self::remove_tokens`] 重放。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrSet<T> {
    live: BTreeMap<T, BTreeSet<Stamp>>,
    dead: BTreeMap<T, BTreeSet<Stamp>>,
}

impl<T> Default for OrSet<T> {
    fn default() -> Self {
        Self { live: BTreeMap::new(), dead: BTreeMap::new() }
    }
}

impl<T: Ord + Clone> OrSet<T> {
    /// 空集。
    pub fn new() -> Self {
        Self::default()
    }

    /// 加一个元素，立一枚新令牌（本次操作的戳）。
    ///
    /// 令牌已在墓碑里（它的加迟到于删它的操作）或已在席时状态不变、返回 false。
    pub fn insert(&mut self, elem: T, stamp: Stamp) -> bool {
        if self.tombstoned(&elem, &stamp) {
            return false;
        }
        self.live.entry(elem).or_default().insert(stamp)
    }

    /// 删一个元素：本副本当下观察到的它的全部令牌进墓碑。
    ///
    /// 返回进墓碑的令牌（删除操作日志带走它）；元素不在席时为空、状态不变。
    pub fn remove(&mut self, elem: &T) -> Vec<Stamp> {
        let tokens: Vec<Stamp> = self.tokens(elem).collect();
        self.remove_tokens(elem, tokens.iter().copied());
        tokens
    }

    /// 删指定的令牌——别的副本发来的删除操作带着它当时观察到的令牌。
    ///
    /// 令牌一律进墓碑，哪怕这里还没见到它的加（所以重放不依赖到达次序）；在席
    /// 的同步摘掉。返回新进墓碑的令牌数。
    pub fn remove_tokens(&mut self, elem: &T, tokens: impl IntoIterator<Item = Stamp>) -> usize {
        let mut fresh = 0;
        for t in tokens {
            if self.dead.entry(elem.clone()).or_default().insert(t) {
                fresh += 1;
            }
        }
        if fresh > 0 {
            if let Some(live) = self.live.get_mut(elem) {
                live.retain(|t| self.dead.get(elem).map_or(false, |d| !d.contains(t)));
                if live.is_empty() {
                    self.live.remove(elem);
                }
            }
        }
        fresh
    }

    /// 并入另一副本的状态：墓碑取并，在席令牌取并再去掉墓碑里的。返回状态是否变了。
    pub fn merge(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (k, d) in &other.dead {
            changed |= self.remove_tokens(k, d.iter().copied()) > 0;
        }
        for (k, l) in &other.live {
            for t in l {
                changed |= self.insert(k.clone(), *t);
            }
        }
        changed
    }

    /// 元素在席与否：至少有一枚令牌没被删。
    pub fn contains(&self, elem: &T) -> bool {
        self.live.contains_key(elem)
    }

    /// 在席元素，按元素序（一个元素的多枚令牌算一个）。
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.live.keys()
    }

    /// 在席元素的个数（按元素计，不按令牌计）。
    pub fn len(&self) -> usize {
        self.live.len()
    }

    /// 是否没有在席元素。
    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    /// 元素在席的令牌，按戳序。
    pub fn tokens(&self, elem: &T) -> impl Iterator<Item = Stamp> + '_ {
        self.live.get(elem).into_iter().flatten().copied()
    }

    fn tombstoned(&self, elem: &T, stamp: &Stamp) -> bool {
        self.dead.get(elem).map_or(false, |d| d.contains(stamp))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ReplicaId;
    use alloc::vec;

    fn s(replica: u32, ts: u64) -> Stamp {
        Stamp::new(ReplicaId(replica), ts)
    }

    fn members(x: &OrSet<u8>) -> Vec<u8> {
        x.iter().copied().collect()
    }

    #[test]
    fn add_then_query() {
        let mut x = OrSet::new();
        assert!(x.is_empty());
        assert!(x.insert(3, s(0, 1)));
        assert!(x.insert(1, s(0, 2)));
        assert!(x.insert(2, s(0, 3)));
        assert_eq!(members(&x), [1, 2, 3], "iter 按元素序，不按加的先后");
        assert_eq!(x.len(), 3);
        assert!(x.contains(&1) && x.contains(&2) && x.contains(&3));
        assert!(!x.contains(&4));
        assert!(!x.insert(3, s(0, 1)), "同一笔加重放是同一个令牌，不改状态");
        assert_eq!(x.len(), 3);
        assert!(x.insert(3, s(1, 1)), "另一个副本加同一元素：多一枚令牌");
        assert_eq!(x.len(), 3, "令牌数不进元素数");
        assert_eq!(x.tokens(&3).collect::<Vec<_>>(), [s(0, 1), s(1, 1)], "令牌按戳序");
        assert_eq!(x.tokens(&4).count(), 0);
    }

    #[test]
    fn remove_takes_every_live_token() {
        let mut x = OrSet::new();
        x.insert(5, s(0, 1));
        x.insert(5, s(1, 1));
        assert_eq!(x.remove(&5), vec![s(0, 1), s(1, 1)], "删带走它观察到的全部令牌");
        assert!(!x.contains(&5));
        assert!(x.is_empty());
        let before = x.clone();
        assert!(x.remove(&5).is_empty(), "不在席的元素删出空集、状态不变");
        assert_eq!(x, before);
    }

    #[test]
    fn readd_after_remove_survives() {
        let mut x = OrSet::new();
        x.insert(5, s(0, 1));
        x.remove(&5);
        assert!(!x.contains(&5));
        assert!(x.insert(5, s(0, 2)), "删后再加立新令牌");
        assert!(x.contains(&5), "删后再增不丢元素");
        assert_eq!(x.tokens(&5).collect::<Vec<_>>(), [s(0, 2)]);
        assert!(!x.insert(5, s(0, 1)), "被删的令牌不能复活");
        assert_eq!(x.tokens(&5).collect::<Vec<_>>(), [s(0, 2)]);
    }

    #[test]
    fn concurrent_add_and_remove_add_wins() {
        // 两个副本都见过令牌 (0,1)；副本 0 删，副本 1 同时再加一枚
        let mut a = OrSet::new();
        let mut b = OrSet::new();
        a.insert(5, s(0, 1));
        b.merge(&a);
        let gone = a.remove(&5);
        assert!(!a.contains(&5));
        b.insert(5, s(1, 7));
        // 互相同步：a 收到 b 的状态（含 b 那笔并发加），b 收到 a 那笔删（带它观察到的令牌）
        a.merge(&b);
        b.remove_tokens(&5, gone.iter().copied());
        assert_eq!(a, b, "两边收敛到同一个状态");
        assert!(a.contains(&5), "并发的一加一删：加胜");
        assert_eq!(a.tokens(&5).collect::<Vec<_>>(), [s(1, 7)]);
    }

    #[test]
    fn late_add_of_a_tombstoned_token_is_ignored() {
        let mut x = OrSet::new();
        // 删先到、被它删的加后到：令牌进墓碑之后，迟到的加不改状态
        assert_eq!(x.remove_tokens(&5, [s(0, 1)]), 1);
        assert!(!x.contains(&5));
        assert!(!x.insert(5, s(0, 1)));
        assert_eq!(x.remove_tokens(&5, [s(0, 1), s(0, 1)]), 0, "墓碑里的令牌重放不重复计");
        assert!(x.insert(5, s(0, 2)));
        assert_eq!(members(&x), [5]);
    }

    #[test]
    fn remove_replays_in_any_order() {
        // 三笔加、一笔删（带走它观察到的两枚令牌）：删先到与删后到落成同一个状态
        let adds = [(5, s(0, 1)), (5, s(1, 1)), (6, s(0, 2))];
        let mut want = OrSet::new();
        for (e, st) in adds {
            want.insert(e, st);
        }
        let gone = want.remove(&5);
        assert_eq!(gone, [s(0, 1), s(1, 1)]);
        assert_eq!(members(&want), [6]);
        let replay = |remove_first: bool| {
            let mut x = OrSet::new();
            if remove_first {
                x.remove_tokens(&5, gone.iter().copied());
            }
            for (e, st) in adds {
                x.insert(e, st);
            }
            if !remove_first {
                x.remove_tokens(&5, gone.iter().copied());
            }
            x
        };
        assert_eq!(replay(true), want);
        assert_eq!(replay(false), want);
    }

    #[test]
    fn merge_is_union_minus_tombstones() {
        let mut a = OrSet::new();
        let mut b = OrSet::new();
        a.insert(1, s(0, 1));
        a.insert(2, s(0, 2));
        b.insert(2, s(1, 1));
        b.insert(3, s(1, 2));
        a.remove(&2);
        let before_a = a.clone();
        assert!(a.merge(&b));
        assert_eq!(members(&a), [1, 2, 3], "2 靠副本 1 的并发加回来，3 并进来");
        assert_eq!(a.tokens(&2).collect::<Vec<_>>(), [s(1, 1)]);
        assert!(!a.merge(&b), "再并一次：幂等");
        assert_eq!(members(&before_a), [1], "被并的一方不动");
        assert_eq!(members(&b), [2, 3]);
    }

    #[test]
    fn laws_commutative_associative_idempotent() {
        let mut a = OrSet::new();
        a.insert(1, s(0, 1));
        a.insert(2, s(0, 5));
        a.remove(&2);
        a.insert(3, s(0, 2));
        let mut b = OrSet::new();
        b.insert(1, s(1, 4));
        b.remove(&1);
        b.insert(4, s(1, 1));
        b.insert(2, s(1, 9));
        let mut c = OrSet::new();
        c.insert(1, s(2, 7));
        c.insert(2, s(2, 3));
        c.insert(5, s(2, 1));
        c.remove(&5);
        let mut ab = a.clone();
        ab.merge(&b);
        let mut ba = b.clone();
        ba.merge(&a);
        assert_eq!(ab, ba, "交换律");
        let mut ab_c = ab.clone();
        ab_c.merge(&c);
        let mut bc = b.clone();
        bc.merge(&c);
        let mut a_bc = a.clone();
        a_bc.merge(&bc);
        assert_eq!(ab_c, a_bc, "结合律");
        let mut aa = a.clone();
        assert!(!aa.merge(&a) && aa == a, "幂等律");
    }

    #[test]
    fn state_is_canonical() {
        // 同一组加与删换个来历：在席表与墓碑表逐字相等，表里不留空集
        let mut a = OrSet::new();
        a.insert(2, s(0, 2));
        a.insert(1, s(0, 1));
        a.insert(2, s(0, 3));
        a.remove(&2);
        let mut b = OrSet::new();
        b.insert(1, s(0, 1));
        b.insert(2, s(0, 3));
        b.remove_tokens(&2, [s(0, 3)]);
        b.insert(2, s(0, 2));
        b.remove(&2);
        assert_eq!(a, b);
        // 只剩墓碑的元素：不进 iter，删它也是空操作
        assert_eq!(members(&a), [1]);
        let before = a.clone();
        assert!(a.remove(&2).is_empty());
        assert_eq!(a, before);
    }
}
