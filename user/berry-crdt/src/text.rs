//! 文本序列 CRDT：RGA（Replicated Growable Array）。

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::{ReplicaId, Stamp};

/// 文本序列（RGA，Replicated Growable Array）：每个字符是一枚原子，记着「插在哪个
/// 原子之后」（前驱）与自己的戳；删除只打墓碑。
///
/// 次序由前驱关系与戳定：原子紧跟它的前驱；同一个前驱下的几笔插入按戳从大到小排
/// （时间戳大者在前；时间戳相同即并发时，副本号大者在前），连各自的后代一起。所以
/// 时间戳要满足因果——一笔操作的时间戳大于发起副本当时见过的所有时间戳，取
/// [`Clock`](crate::Clock)。只在本副本内递增也能收敛，但并进来的字符可能落到意料
/// 之外的位置。
///
/// 取 RGA 而没取 Yata：RGA 只记左前驱，插入点是沿次序的一遍扫描（靠每个原子的深度
/// 判断有没有走出前驱的子树），收敛性是现成的结论；Yata 要左右两个前驱，外加几条防
/// 并发交错错位的规则，首刀没有参考实现可对拍，验证不起。
#[derive(Clone, Debug)]
pub struct TextSeq {
    nodes: Vec<Node>,
    /// 戳 → 原子下标（原子只增不删，下标稳定）。
    index: BTreeMap<Stamp, u32>,
    /// 原子的次序（前序遍历，墓碑留在原位）。
    order: Vec<u32>,
}

#[derive(Clone, Debug)]
struct Node {
    id: Stamp,
    origin: Option<Stamp>,
    ch: char,
    deleted: bool,
    /// 在前驱树里的深度：根下的原子是 1。
    depth: u32,
}

impl Default for TextSeq {
    fn default() -> Self {
        Self { nodes: Vec::new(), index: BTreeMap::new(), order: Vec::new() }
    }
}

/// 可见位置越界。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutOfRange;

impl PartialEq for TextSeq {
    /// 两份状态逐字相等：按次序比每个原子的戳、字符与墓碑。
    fn eq(&self, other: &Self) -> bool {
        self.order.len() == other.order.len()
            && self.order.iter().zip(&other.order).all(|(&a, &b)| {
                let (a, b) = (&self.nodes[a as usize], &other.nodes[b as usize]);
                a.id == b.id && a.ch == b.ch && a.deleted == b.deleted
            })
    }
}

impl Eq for TextSeq {}

impl TextSeq {
    /// 空序列。
    pub fn new() -> Self {
        Self::default()
    }

    /// 可见字符数（墓碑不计）。
    pub fn len(&self) -> usize {
        self.order.iter().filter(|&&n| !self.nodes[n as usize].deleted).count()
    }

    /// 是否没有可见字符。
    pub fn is_empty(&self) -> bool {
        self.order.iter().all(|&n| self.nodes[n as usize].deleted)
    }

    /// 在可见位置 `pos`（0 到 [`Self::len`]，含两端）插入一个字符，带本次操作的戳。
    ///
    /// 越界或这枚戳已经用过时拒：返回 false、状态不变。要把这笔插入记进操作日志，
    /// 先用 [`Self::origin_at`] 取前驱，再走 [`Self::insert_id`]。
    pub fn insert(&mut self, pos: usize, ch: char, stamp: Stamp) -> bool {
        match self.origin_at(pos) {
            Ok(origin) => self.attach(origin, ch, stamp, false),
            Err(OutOfRange) => false,
        }
    }

    /// 在可见位置 `pos` 插入时的前驱（次序上紧前的那个原子，墓碑也算；`pos` 是 0
    /// 则没有前驱）。越界返回 [`OutOfRange`]。
    pub fn origin_at(&self, pos: usize) -> Result<Option<Stamp>, OutOfRange> {
        self.visible_anchor(pos).map(|j| self.before(j)).ok_or(OutOfRange)
    }

    /// 有没有这枚戳的原子（墓碑也算有）。
    pub fn has_atom(&self, id: Stamp) -> bool {
        self.index.contains_key(&id)
    }

    /// 删可见位置 `pos` 上的字符（打墓碑）。返回它的戳（删除操作日志带走）；越界时
    /// 返回 None。
    pub fn remove(&mut self, pos: usize) -> Option<Stamp> {
        let j = self.visible_anchor(pos)?;
        let n = *self.order.get(j)?;
        let node = &mut self.nodes[n as usize];
        if node.deleted {
            return None;
        }
        node.deleted = true;
        Some(node.id)
    }

    /// 删指定戳的原子——别的副本发来的删除操作。返回状态是否变了。
    pub fn remove_id(&mut self, id: Stamp) -> bool {
        match self.index.get(&id) {
            Some(&n) if !self.nodes[n as usize].deleted => {
                self.nodes[n as usize].deleted = true;
                true
            }
            _ => false,
        }
    }

    /// 重放别的副本发来的插入操作：字符 `ch`、戳 `stamp` 的一枚原子插在 `origin`
    /// 之后（`None` 是开头）。前驱还没到、前驱不存在或这枚戳已经用过时拒：返回
    /// false、状态不变——前驱到了再重放一次即可。
    pub fn insert_id(&mut self, origin: Option<Stamp>, ch: char, stamp: Stamp) -> bool {
        self.attach(origin, ch, stamp, false)
    }

    /// 并入另一副本的状态：它有而这里没有的原子按前驱次序放进来，它的墓碑照记。
    /// 返回状态是否变了。
    pub fn merge(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for &n in &other.order {
            let node = &other.nodes[n as usize];
            changed |= self.attach(node.origin, node.ch, node.id, node.deleted);
        }
        changed
    }

    /// 可见文本。
    pub fn text(&self) -> String {
        self.chars().collect()
    }

    /// 可见字符，按次序。
    pub fn chars(&self) -> impl Iterator<Item = char> + '_ {
        self.order.iter().filter_map(|&n| {
            let node = &self.nodes[n as usize];
            (!node.deleted).then_some(node.ch)
        })
    }

    /// 状态里最大的时间戳——并入别的副本的状态之后，拿它喂
    /// [`Clock::see`](crate::Clock::see)，下一笔本地操作的戳才大于并进来的一切。
    /// 空序列返回 None。
    pub fn max_ts(&self) -> Option<u64> {
        self.nodes.iter().map(|n| n.id.ts).max()
    }

    /// 整段导入现成文本：每个字符作一枚原子，前驱是它的前一个字符（接在现有内容
    /// 之后），戳取给定副本、时间戳从 0 起顺次加一。这些戳已有被用过的时拒：返回
    /// false、状态不变。两份副本拿同一段文本与同一个副本号导入，得到逐字相同的状态。
    pub fn load(&mut self, s: &str, replica: ReplicaId) -> bool {
        let chars: Vec<char> = s.chars().collect();
        for ts in 0..chars.len() {
            if self.index.contains_key(&Stamp::new(replica, ts as u64)) {
                return false;
            }
        }
        let mut origin = self.order.last().map(|&n| self.nodes[n as usize].id);
        for (ts, &ch) in chars.iter().enumerate() {
            let id = Stamp::new(replica, ts as u64);
            let base = match origin {
                Some(o) => self.nodes[self.index[&o] as usize].depth,
                None => 0,
            };
            let n = self.nodes.len() as u32;
            self.nodes.push(Node { id, origin, ch, deleted: false, depth: base + 1 });
            self.index.insert(id, n);
            self.order.push(n);
            origin = Some(id);
        }
        true
    }

    /// 可见位置 `pos` 对应的次序下标：第 `pos` 个可见原子的位置；`pos` 等于长度时是
    /// 末尾。越界返回 None。
    fn visible_anchor(&self, pos: usize) -> Option<usize> {
        let mut seen = 0usize;
        for (j, &n) in self.order.iter().enumerate() {
            if !self.nodes[n as usize].deleted {
                if seen == pos {
                    return Some(j);
                }
                seen += 1;
            }
        }
        (seen == pos).then_some(self.order.len())
    }

    /// 次序下标 `j` 紧前的那个原子（墓碑也算）的戳；`j` 是 0 则没有前驱。
    fn before(&self, j: usize) -> Option<Stamp> {
        j.checked_sub(1).map(|p| self.nodes[self.order[p] as usize].id)
    }

    fn order_index(&self, n: u32) -> usize {
        self.order.iter().position(|&m| m == n).expect("索引里的原子都在次序里")
    }

    /// 放一枚原子进来：已有同一枚时只并墓碑。
    fn attach(&mut self, origin: Option<Stamp>, ch: char, id: Stamp, deleted: bool) -> bool {
        if self.index.contains_key(&id) {
            return deleted && self.remove_id(id);
        }
        let (after, base) = match origin {
            Some(o) => match self.index.get(&o) {
                Some(&n) => (self.order_index(n) + 1, self.nodes[n as usize].depth),
                None => return false,
            },
            None => (0, 0),
        };
        let n = self.nodes.len() as u32;
        self.nodes.push(Node { id, origin, ch, deleted, depth: base + 1 });
        self.index.insert(id, n);
        // 插入点：前驱之后、晚于自己（按戳从大到小）的兄姊及其后代之后
        let mut j = after;
        while j < self.order.len() {
            let a = &self.nodes[self.order[j] as usize];
            if a.depth <= base || (a.depth == base + 1 && a.id <= id) {
                break;
            }
            j += 1;
        }
        self.order.insert(j, n);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(replica: u32, ts: u64) -> Stamp {
        Stamp::new(ReplicaId(replica), ts)
    }

    fn typed(text: &str, replica: u32) -> TextSeq {
        let mut x = TextSeq::new();
        for (ts, ch) in text.chars().enumerate() {
            assert!(x.insert(x.len(), ch, s(replica, ts as u64)));
        }
        x
    }

    #[test]
    fn insert_remove_text() {
        let mut x = TextSeq::new();
        assert!(x.is_empty());
        assert_eq!(x.len(), 0);
        assert!(x.insert(0, 'a', s(0, 1)));
        assert!(x.insert(1, 'b', s(0, 2)));
        assert!(x.insert(2, 'c', s(0, 3)));
        assert_eq!(x.text(), "abc");
        assert_eq!(x.chars().collect::<Vec<_>>(), ['a', 'b', 'c']);
        assert_eq!(x.len(), 3);
        assert!(!x.is_empty());
        assert_eq!(x.remove(1), Some(s(0, 2)), "删带走被删原子的戳");
        assert_eq!(x.text(), "ac", "墓碑不进可见文本");
        assert_eq!(x.len(), 2);
        assert_eq!(x.remove(2), None, "越界删返回 None");
        assert!(!x.insert(3, 'z', s(0, 4)), "越界插拒");
        assert!(!x.insert(0, 'z', s(0, 1)), "用过的戳拒，状态不变");
        assert_eq!(x.text(), "ac");
        // 给操作日志用的两个口子：插入位置的前驱、原子在不在
        // 可见文本是 ac（b 是墓碑）：位置 1 是 c 本身，它的前驱是次序上紧前的 b（戳 s(0, 2)）
        assert_eq!(x.origin_at(0), Ok(None), "位置 0 没有前驱");
        assert_eq!(x.origin_at(1), Ok(Some(s(0, 2))), "位置 1 的前驱是墓碑 b");
        assert_eq!(x.origin_at(2), Ok(Some(s(0, 3))), "末尾的前驱是 c");
        assert_eq!(x.origin_at(3), Err(OutOfRange));
        assert!(x.has_atom(s(0, 1)) && !x.has_atom(s(7, 7)));
    }

    #[test]
    fn insert_into_a_tombstone_gap_stays_there() {
        // "AB" 删掉 A 之后在开头插 X：X 要落在 B 前面——前驱取次序上紧前的原子（哪怕它是墓碑）
        let mut x = typed("AB", 0);
        assert_eq!(x.remove(0), Some(s(0, 0)));
        assert_eq!(x.text(), "B");
        assert!(x.insert(0, 'X', s(0, 5)));
        assert_eq!(x.text(), "XB");
        // 中间全是墓碑的缺口同理
        let mut y = typed("abcd", 1);
        for pos in (1..3).rev() {
            y.remove(pos);
        }
        assert_eq!(y.text(), "ad");
        assert!(y.insert(1, 'Y', s(1, 9)));
        assert_eq!(y.text(), "aYd");
    }

    #[test]
    fn concurrent_inserts_at_same_position_follow_replica_order() {
        let mut a = typed("ab", 0);
        let mut b = a.clone();
        // 两边见过同样的历史（最大戳 1），各在位置 1 插一个字符：戳相同即并发，副本号大者在前
        assert!(a.insert(1, 'X', s(0, 2)));
        assert!(b.insert(1, 'Y', s(1, 2)));
        assert!(a.merge(&b));
        assert!(b.merge(&a));
        assert_eq!(a.text(), "aYXb");
        assert_eq!(b.text(), "aYXb");
        assert_eq!(a, b, "两份状态逐字相等");
        assert!(!a.merge(&b) && !b.merge(&a), "再并一次：幂等");
        // 并发而时间戳不同：时间戳大者在前
        let mut c = typed("ab", 0);
        let mut e = typed("ab", 0);
        c.insert(1, 'P', s(3, 7));
        e.insert(1, 'Q', s(2, 4));
        c.merge(&e);
        e.merge(&c);
        assert_eq!(c.text(), "aPQb");
        assert_eq!(e.text(), "aPQb");
    }

    #[test]
    fn insert_before_known_text_goes_first() {
        // 副本 1 见过整段文本之后在开头插字：要落在最前，哪怕它的副本号小
        let mut a = TextSeq::new();
        assert!(a.load("hello", ReplicaId(2)));
        let mut b = a.clone();
        b.insert(0, 'X', s(1, 5));
        assert_eq!(b.text(), "Xhello");
        assert!(a.merge(&b));
        assert_eq!(a.text(), "Xhello", "另一边并进来落在同一个位置");
        assert_eq!(a, b);
    }

    #[test]
    fn later_sibling_subtree_is_skipped() {
        // 根下三笔插入：X（戳 10）、N（戳 5）、h（戳 0，底下挂着整条链）——N 要落在 X 之后、h 的整棵子树之前
        let mut a = TextSeq::new();
        assert!(a.load("hello", ReplicaId(2)));
        let mut b = a.clone();
        let mut c = a.clone();
        assert!(b.insert(0, 'X', s(0, 10)));
        assert!(c.insert(0, 'N', s(1, 5)));
        a.merge(&b);
        a.merge(&c);
        b.merge(&c);
        c.merge(&b);
        for x in [&a, &b, &c] {
            assert_eq!(x.text(), "XNhello");
        }
        assert!(a == b && b == c, "三种到达次序落成同一份状态");
    }

    #[test]
    fn concurrent_deletes_of_the_same_range_lose_nothing_else() {
        let mut a = TextSeq::new();
        assert!(a.load("abcdef", ReplicaId(0)));
        let mut b = a.clone();
        for _ in 0..3 {
            assert!(a.remove(2).is_some());
            assert!(b.remove(2).is_some());
        }
        assert_eq!(a.text(), "abf");
        assert_eq!(b.text(), "abf");
        assert!(a.insert(1, 'P', s(1, 7)));
        assert!(b.insert(3, 'Q', s(2, 8)));
        assert!(a.merge(&b));
        assert!(b.merge(&a));
        // 同一段删两遍不重复扣；两笔并发插入各在原位（位置 1 是 b 本身，P 落在 b 前；Q 接在末尾的 f 后）
        assert_eq!(a.text(), "aPbfQ");
        assert_eq!(b.text(), "aPbfQ");
        assert_eq!(a, b);
        assert!(!a.merge(&b) && !b.merge(&a));
    }

    #[test]
    fn replay_waits_for_its_origin() {
        let mut x = TextSeq::new();
        assert!(x.load("ab", ReplicaId(0)));
        // 别的副本在 b 之后加了一个字符，它的操作先于 b 的导入到达：前驱未到，拒
        let mut y = TextSeq::new();
        assert!(!y.insert_id(Some(s(0, 1)), 'c', s(1, 3)));
        assert_eq!(y.text(), "");
        assert!(y.load("ab", ReplicaId(0)));
        assert!(y.insert_id(Some(s(0, 1)), 'c', s(1, 3)));
        assert_eq!(y.text(), "abc");
        assert!(!y.insert_id(Some(s(9, 9)), 'z', s(1, 4)), "前驱不存在：拒");
        assert!(y.insert_id(None, 'z', s(1, 4)), "没有前驱就是开头");
        assert_eq!(y.text(), "zabc");
        assert!(y.remove_id(s(1, 3)));
        assert_eq!(y.text(), "zab");
        assert!(!y.remove_id(s(1, 3)), "再删一次不改状态");
        assert!(!y.remove_id(s(7, 7)), "没有这枚原子");
    }

    #[test]
    fn insert_after_a_shallow_atom_stops_before_the_next_subtree() {
        // 根下先是一个孤字符 X，再是整条链 hello：插在 X 之后要落在 X 与 h 之间，不钻进链里
        let mut x = TextSeq::new();
        assert!(x.load("hello", ReplicaId(2)));
        assert!(x.insert(0, 'X', s(0, 10)));
        assert_eq!(x.text(), "Xhello");
        assert!(x.insert(1, 'M', s(1, 6)));
        assert_eq!(x.text(), "XMhello");
        // 并到只有底稿的副本上：落在同一个位置
        let mut y = TextSeq::new();
        assert!(y.load("hello", ReplicaId(2)));
        assert!(y.merge(&x));
        assert_eq!(y, x);
        assert_eq!(y.text(), "XMhello");
    }

    #[test]
    fn tombstones_travel_with_merge() {
        let mut a = TextSeq::new();
        assert!(a.load("abc", ReplicaId(0)));
        let mut b = a.clone();
        assert_eq!(a.remove(1), Some(s(0, 1)));
        assert_eq!(a.text(), "ac");
        assert_eq!(b.text(), "abc", "没合并之前另一边看不见这次删除");
        assert!(b.merge(&a));
        assert_eq!(b.text(), "ac", "墓碑跟着合并走");
        assert_eq!(a, b);
        assert!(!b.merge(&a));
    }

    #[test]
    fn load_is_all_or_nothing_and_replays_identically() {
        let mut x = TextSeq::new();
        assert!(x.load("", ReplicaId(0)));
        assert_eq!(x.text(), "");
        assert_eq!(x.max_ts(), None);
        assert!(x.load("cdef", ReplicaId(0)));
        assert!(!x.load("ab", ReplicaId(0)), "戳 (0,0) 与 (0,1) 已用过：整段拒");
        assert_eq!(x.text(), "cdef", "拒了就一个字符都不进");
        assert_eq!(x.len(), 4);
        assert!(x.load("ab", ReplicaId(1)), "换一个副本号：接在现有内容之后");
        assert_eq!(x.text(), "cdefab");
        assert_eq!(x.max_ts(), Some(3), "最大的时间戳不在最后一个字符上");
        // 另一份副本分同样的两段、用同样的副本号导入：状态逐字相等
        let mut y = TextSeq::new();
        assert!(y.load("cdef", ReplicaId(0)));
        assert!(y.load("ab", ReplicaId(1)));
        assert_eq!(x, y);
        // 分法不同（整段由一个副本导入）：文本相同，原子的戳与前驱不同
        let mut z = TextSeq::new();
        assert!(z.load("cdefab", ReplicaId(0)));
        assert_eq!(z.text(), x.text());
        assert_ne!(z, x);
    }
}
