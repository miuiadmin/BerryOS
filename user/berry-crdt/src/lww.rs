//! LWW-Element-Set：后写者胜的集合。

use alloc::collections::BTreeMap;

use crate::Stamp;

/// LWW-Element-Set（后写者胜）：每个元素各记见过的最晚一枚加戳与最晚一枚删戳，
/// 加戳大于删戳即在席。
///
/// 状态是操作集合的并：每笔操作只把自己那枚戳并进对应的表。所以同一批操作以
/// 任意次序到达，落成的状态逐字相等；合并是逐元素取较晚的戳。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LwwSet<T> {
    adds: BTreeMap<T, Stamp>,
    removes: BTreeMap<T, Stamp>,
}

impl<T> Default for LwwSet<T> {
    fn default() -> Self {
        Self { adds: BTreeMap::new(), removes: BTreeMap::new() }
    }
}

impl<T: Ord + Clone> LwwSet<T> {
    /// 空集。
    pub fn new() -> Self {
        Self::default()
    }

    /// 加一个元素，带本次操作的戳。
    ///
    /// 戳不晚于见过的加戳或删戳时状态不变、返回 false；返回 true 只说明状态
    /// 变了，元素在席与否看 [`Self::contains`]。
    pub fn insert(&mut self, elem: T, stamp: Stamp) -> bool {
        raise(&mut self.adds, elem, stamp)
    }

    /// 删一个元素，带本次操作的戳。
    ///
    /// 戳不晚于见过的删戳时状态不变、返回 false。删戳不晚于加戳时元素照旧在席
    /// （迟到的删不盖过更新的加）。
    pub fn remove(&mut self, elem: &T, stamp: Stamp) -> bool {
        raise(&mut self.removes, elem.clone(), stamp)
    }

    /// 并入另一副本的状态：两表逐元素取较晚的戳。返回状态是否变了。
    pub fn merge(&mut self, other: &Self) -> bool {
        join(&mut self.adds, &other.adds) | join(&mut self.removes, &other.removes)
    }

    /// 元素在席与否：有加戳，且加戳大于删戳（两戳完全相同算删胜）。
    pub fn contains(&self, elem: &T) -> bool {
        self.adds.get(elem).map_or(false, |a| self.present(elem, a))
    }

    /// 在席元素，按元素序。
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.adds.iter().filter_map(|(k, a)| self.present(k, a).then_some(k))
    }

    /// 在席元素的个数。
    pub fn len(&self) -> usize {
        self.iter().count()
    }

    /// 是否没有在席元素。
    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }

    /// 见过的最晚加戳。
    pub fn add_stamp(&self, elem: &T) -> Option<Stamp> {
        self.adds.get(elem).copied()
    }

    /// 见过的最晚删戳。
    pub fn remove_stamp(&self, elem: &T) -> Option<Stamp> {
        self.removes.get(elem).copied()
    }

    fn present(&self, elem: &T, add: &Stamp) -> bool {
        self.removes.get(elem).map_or(true, |r| *add > *r)
    }
}

/// 把 `stamp` 并进 `table[elem]`：只有更晚才写。返回是否写了。
fn raise<T: Ord + Clone>(table: &mut BTreeMap<T, Stamp>, elem: T, stamp: Stamp) -> bool {
    match table.get_mut(&elem) {
        Some(cur) if *cur >= stamp => false,
        Some(cur) => {
            *cur = stamp;
            true
        }
        None => {
            table.insert(elem, stamp);
            true
        }
    }
}

/// 把 `src` 逐元素并进 `dst`（取较晚的戳）。返回 `dst` 是否变了。
fn join<T: Ord + Clone>(dst: &mut BTreeMap<T, Stamp>, src: &BTreeMap<T, Stamp>) -> bool {
    let mut changed = false;
    for (k, v) in src {
        changed |= raise(dst, k.clone(), *v);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ReplicaId;
    use alloc::vec::Vec;

    fn s(replica: u32, ts: u64) -> Stamp {
        Stamp::new(ReplicaId(replica), ts)
    }

    fn members(x: &LwwSet<u8>) -> Vec<u8> {
        x.iter().copied().collect()
    }

    /// 一串操作（元素、是否加、戳）按给定次序落成状态。
    fn from_ops(ops: &[(u8, bool, Stamp)]) -> LwwSet<u8> {
        let mut x = LwwSet::new();
        for (e, add, st) in ops {
            if *add {
                x.insert(*e, *st);
            } else {
                x.remove(e, *st);
            }
        }
        x
    }

    #[test]
    fn add_then_query() {
        let mut x = LwwSet::new();
        assert!(x.is_empty());
        assert!(x.insert(3, s(0, 1)));
        assert!(x.insert(1, s(0, 2)));
        assert!(x.insert(2, s(0, 3)));
        assert_eq!(members(&x), [1, 2, 3], "iter 按元素序，不按加的先后");
        assert_eq!(x.len(), 3);
        assert!(x.contains(&1) && x.contains(&2) && x.contains(&3));
        assert!(!x.contains(&4));
    }

    #[test]
    fn remove_after_add_hides_add_after_remove_shows() {
        let x = from_ops(&[(7, true, s(0, 1)), (7, false, s(0, 2))]);
        assert!(!x.contains(&7), "晚于加的删生效");
        assert!(x.is_empty());
        let x = from_ops(&[(7, true, s(0, 1)), (7, false, s(0, 2)), (7, true, s(0, 3))]);
        assert!(x.contains(&7), "晚于删的加重新生效");
        let x = from_ops(&[(7, false, s(0, 1)), (7, true, s(0, 2))]);
        assert!(x.contains(&7), "删先到、加更晚：加胜");
        let x = from_ops(&[(7, false, s(0, 2)), (7, true, s(0, 1))]);
        assert!(!x.contains(&7), "加早于删：删胜，与到达次序无关");
    }

    #[test]
    fn tie_breaks_by_replica_id() {
        // 时间戳相同：副本号大的那笔胜，与谁是加、谁是删无关
        let x = from_ops(&[(5, true, s(2, 9)), (5, false, s(1, 9))]);
        assert!(x.contains(&5), "平局时副本号大的加胜");
        let x = from_ops(&[(5, false, s(1, 9)), (5, true, s(2, 9))]);
        assert!(x.contains(&5), "次序反过来结论相同");
        let x = from_ops(&[(5, true, s(1, 9)), (5, false, s(2, 9))]);
        assert!(!x.contains(&5), "平局时副本号大的删胜");
        // 两枚戳完全相同（同副本同时间戳）：删胜
        let a = from_ops(&[(5, true, s(1, 9)), (5, false, s(1, 9))]);
        let b = from_ops(&[(5, false, s(1, 9)), (5, true, s(1, 9))]);
        assert!(!a.contains(&5) && !b.contains(&5));
        assert_eq!(a, b, "完全相同的两枚戳是同一对记录，次序不影响状态");
    }

    #[test]
    fn stale_operations_do_not_change_presence() {
        let mut x = from_ops(&[(7, true, s(0, 5))]);
        assert!(!x.insert(7, s(0, 4)), "早于已见加戳的加不改状态");
        assert!(!x.insert(7, s(0, 5)), "同一笔加重放不改状态");
        assert_eq!(x.add_stamp(&7), Some(s(0, 5)));
        // 早于加戳的删照样记账——状态是操作集合的并，次序才漏不进来；元素照旧在席
        assert!(x.remove(&7, s(0, 3)));
        assert!(x.contains(&7), "迟到的删不盖过更新的加");
        assert_eq!((x.add_stamp(&7), x.remove_stamp(&7)), (Some(s(0, 5)), Some(s(0, 3))));
        assert!(!x.remove(&7, s(0, 2)), "早于已见删戳的删不改状态");
        assert!(!x.remove(&7, s(0, 3)), "同一笔删重放不改状态");
        assert!(x.remove(&7, s(0, 6)));
        assert!(!x.contains(&7), "晚于加戳的删生效");
        assert!(!x.remove(&7, s(0, 1)));
        assert_eq!(x.remove_stamp(&7), Some(s(0, 6)));
        // 与加戳完全同戳的删：记账，且同戳删胜
        let mut y = from_ops(&[(8, true, s(0, 10))]);
        assert!(y.remove(&8, s(0, 10)));
        assert!(!y.contains(&8));
    }

    #[test]
    fn remove_of_unseen_element_is_remembered() {
        let x = from_ops(&[(9, false, s(0, 5)), (9, true, s(0, 3))]);
        assert!(!x.contains(&9), "先记下的删压过更早的加");
        let x = from_ops(&[(9, false, s(0, 5)), (9, true, s(0, 6))]);
        assert!(x.contains(&9));
    }

    #[test]
    fn arrival_order_does_not_matter() {
        let ops = [
            (1, true, s(0, 1)),
            (1, false, s(1, 4)),
            (1, true, s(2, 2)),
            (2, true, s(1, 1)),
            (2, true, s(0, 7)),
            (3, true, s(2, 3)),
            (3, false, s(0, 3)),
            (3, false, s(1, 3)),
            (4, false, s(0, 9)),
            (4, true, s(2, 9)),
        ];
        let want = from_ops(&ops);
        // 全部 3628800 种排列太多：取一批旋转与对折
        let n = ops.len();
        let mut seen = alloc::collections::BTreeSet::new();
        for shift in 0..n {
            for rev in [false, true] {
                let mut v: Vec<_> = (0..n).map(|i| ops[(i + shift) % n]).collect();
                if rev {
                    v.reverse();
                }
                let got = from_ops(&v);
                assert_eq!(got, want, "同一批操作换个次序到达，状态应逐字相等");
                seen.insert(members(&got));
            }
        }
        assert_eq!(seen.len(), 1);
        // 1：删（时间戳 4）晚于加（2）→ 不在席；2：只有加；3：加与删同时间戳 3，副本 2 的加胜过副本 1 的删；
        // 4：加与删同时间戳 9，副本 2 的加胜过副本 0 的删
        assert_eq!(members(&want), [2, 3, 4]);
    }

    #[test]
    fn merge_takes_the_later_stamp_per_element() {
        let a = from_ops(&[(1, true, s(0, 1)), (2, true, s(0, 2))]);
        let b = from_ops(&[(1, false, s(1, 3)), (3, true, s(1, 1))]);
        let mut m = a.clone();
        assert!(m.merge(&b));
        assert_eq!(members(&m), [2, 3], "1 被副本 1 的删拿掉，3 从副本 1 并进来");
        assert_eq!(m.add_stamp(&1), Some(s(0, 1)));
        assert_eq!(m.remove_stamp(&1), Some(s(1, 3)));
        assert_eq!(m.remove_stamp(&2), None);
        assert!(!m.merge(&b), "再并一次同一个状态：幂等");
        assert!(!m.merge(&m.clone()), "并自己：幂等");
        assert_eq!(members(&a), [1, 2], "被并的一方不动");
    }

    #[test]
    fn laws_commutative_associative_idempotent() {
        let a = from_ops(&[(1, true, s(0, 1)), (2, true, s(0, 5)), (3, false, s(0, 2))]);
        let b = from_ops(&[(1, true, s(1, 4)), (2, false, s(1, 9)), (4, true, s(1, 1))]);
        let c = from_ops(&[(1, false, s(2, 7)), (2, true, s(2, 3)), (5, true, s(2, 1))]);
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
}
