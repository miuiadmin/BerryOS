//! 代数差量剪枝核（backup-sync 契约二条款 1——「不扫全盘的代数差量加速」）。
//!
//! 增量备份不遍历未改动的文件：树上的每个节点带事务代数 `txg_id`（最后一次
//! 写它的事务）与子树最大代数（连同它的全部后代里最大的那一个）。自
//! `last_backup_txg`（水位）起下钻——
//!
//! - 子树最大代数**不大于**水位的整枝剪掉：只读这一个节点的头，不再往下走；
//! - 过了这一关的叶子（没有孩子的节点）就是自上次备份以来的改动 Extent，
//!   经回调交出（路径 + 代数）——叶子的子树最大代数就是它自己的代数，所以
//!   它必然 `txg_id` 大于水位；
//! - 恰等于水位的不算改动。
//!
//! 树是**抽象模型**（本刀定，落决策行）：节点由调用方的取节点闭包按路径给
//! 出（[`Desc`]：本节点代数、子树最大代数、孩子数），不代表 `BerryFS` 真实
//! 盘上布局，本核不碰 `BerryFS`。路径是从根起逐层的孩子下标序列，根的路径
//! 是空序列。
//!
//! 「不扫全盘」以访问节点计数钉板（[`Stats::visited`]），不靠计时：零改动的
//! 树只访问根。
//!
//! 模型不自洽一律 loud 拒（[`DiffErr`]）：节点的代数大于它自报的子树最大
//! 代数、叶子的子树最大代数不等于它自己的代数、孩子的子树最大代数大于父
//! 亲的、声明有的孩子取不到、树深超过 [`DEPTH_MAX`]。上界一旦不可信，剪枝
//! 就不可信——交调用方去走全量。

/// 树深上限：根是第 0 层，节点最深可在第 `DEPTH_MAX` 层，且那一层只能
/// 有叶子。B+ 树的层数是个位数；再深即视为模型不自洽。
pub const DEPTH_MAX: usize = 32;

/// 抽象树上的一个节点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Desc {
    /// 最后一次写本节点的事务代数。
    pub txg_id: u64,
    /// 本节点连同全部后代里最大的事务代数（剪枝靠它）。
    pub subtree_max: u64,
    /// 孩子数（叶子为 0）。
    pub children: u32,
}

/// 下钻被拒的理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffErr {
    /// 声明有的孩子取不到。
    MissingNode,
    /// 树深超过 [`DEPTH_MAX`]。
    TooDeep,
    /// 模型不自洽：节点的代数大于它的子树最大代数、叶子的子树最大代数不
    /// 等于它自己的代数，或孩子的子树最大代数大于父亲的。
    Inconsistent,
}

/// 一趟下钻的账。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    /// 取过头的节点数（含根）。
    pub visited: u64,
    /// 被整枝剪掉的子树数（每棵记一次）。
    pub pruned: u64,
    /// 交出的改动 Extent 数。
    pub changed: u64,
}

/// 自水位 `last_backup_txg` 起下钻：`get` 按路径取节点，改动 Extent（过了
/// 剪枝那一关的叶子）连同路径与代数交给 `on_extent`，按深度优先、孩子下
/// 标升序。根取不到就是空树，返回全零的账。
pub fn diff(
    last_backup_txg: u64,
    mut get: impl FnMut(&[u32]) -> Option<Desc>,
    mut on_extent: impl FnMut(&[u32], u64),
) -> Result<Stats, DiffErr> {
    let mut stats = Stats::default();
    // 根取不到就是空树。
    let Some(root) = get(&[]) else {
        return Ok(stats);
    };
    consistent(root, u64::MAX)?;
    let mut fetch = |path: &[u32], parent_max: u64| -> Result<Desc, DiffErr> {
        let d = get(path).ok_or(DiffErr::MissingNode)?;
        consistent(d, parent_max)?;
        Ok(d)
    };
    stats.visited = 1;
    if root.subtree_max <= last_backup_txg {
        stats.pruned = 1;
        return Ok(stats);
    }
    if root.children == 0 {
        // 过了剪枝这一关的叶子必然改过：它的子树最大代数就是它自己的代数。
        stats.changed = 1;
        on_extent(&[], root.txg_id);
        return Ok(stats);
    }
    // 显式栈：第 d 项说的是第 d 层的那个节点（第 0 层是根）。
    let mut path = [0u32; DEPTH_MAX]; // path[d] = 从第 d 层走到第 d + 1 层用的孩子下标
    let mut next_child = [0u32; DEPTH_MAX];
    let mut child_count = [0u32; DEPTH_MAX];
    let mut parent_max = [0u64; DEPTH_MAX];
    let mut top = 0usize;
    child_count[0] = root.children;
    parent_max[0] = root.subtree_max;
    loop {
        if next_child[top] >= child_count[top] {
            if top == 0 {
                break;
            }
            top -= 1;
            continue;
        }
        let i = next_child[top];
        next_child[top] += 1;
        path[top] = i;
        let d = fetch(&path[..top + 1], parent_max[top])?;
        stats.visited += 1;
        if d.subtree_max <= last_backup_txg {
            stats.pruned += 1;
        } else if d.children == 0 {
            stats.changed += 1;
            on_extent(&path[..top + 1], d.txg_id);
        } else {
            top += 1;
            if top >= DEPTH_MAX {
                return Err(DiffErr::TooDeep);
            }
            next_child[top] = 0;
            child_count[top] = d.children;
            parent_max[top] = d.subtree_max;
        }
    }
    Ok(stats)
}

/// 模型自洽：上界盖得住自己的代数、不高于父亲的上界；叶子（没有孩子）的
/// 子树就是它自己，上界等于自己的代数。
fn consistent(d: Desc, parent_max: u64) -> Result<(), DiffErr> {
    if d.txg_id > d.subtree_max
        || d.subtree_max > parent_max
        || (d.children == 0 && d.subtree_max != d.txg_id)
    {
        return Err(DiffErr::Inconsistent);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试里的树。
    #[derive(Clone)]
    struct T {
        txg: u64,
        kids: Vec<T>,
    }

    fn leaf(txg: u64) -> T {
        T { txg, kids: Vec::new() }
    }

    fn node(txg: u64, kids: Vec<T>) -> T {
        T { txg, kids }
    }

    fn leaves(ts: &[u64]) -> Vec<T> {
        ts.iter().map(|&t| leaf(t)).collect()
    }

    /// 扁平化的节点表：节点 0 是根，第 k 个节点的孩子下标记在 `kids[k]`。
    struct Model {
        nodes: Vec<Desc>,
        kids: Vec<Vec<u32>>,
        get_calls: std::cell::Cell<usize>,
    }

    impl Model {
        /// 建树，子树最大代数自己算。
        fn build(root: &T) -> Self {
            let mut m = Model {
                nodes: Vec::new(),
                kids: Vec::new(),
                get_calls: std::cell::Cell::new(0),
            };
            m.put(root);
            m
        }

        fn put(&mut self, t: &T) -> u64 {
            let me = self.nodes.len();
            self.nodes.push(Desc {
                txg_id: t.txg,
                subtree_max: t.txg,
                children: t.kids.len() as u32,
            });
            self.kids.push(Vec::new());
            let mut max = t.txg;
            for c in &t.kids {
                let idx = self.nodes.len() as u32;
                max = max.max(self.put(c));
                self.kids[me].push(idx);
            }
            self.nodes[me].subtree_max = max;
            max
        }

        fn get(&self, path: &[u32]) -> Option<Desc> {
            self.get_calls.set(self.get_calls.get() + 1);
            let mut n = 0usize;
            for &i in path {
                let d = self.nodes[n];
                if i >= d.children {
                    return None;
                }
                n = self.kids[n][i as usize] as usize;
            }
            Some(self.nodes[n])
        }

        fn run(&self, last: u64) -> (Result<Stats, DiffErr>, Vec<(Vec<u32>, u64)>) {
            let mut got = Vec::new();
            let r = diff(
                last,
                |p| self.get(p),
                |p, t| got.push((p.to_vec(), t)),
            );
            (r, got)
        }

        /// 朴素参照：不剪枝，整棵树走一遍，收下代数大于水位的叶子（同序）。
        fn naive(&self, last: u64) -> Vec<(Vec<u32>, u64)> {
            fn walk(
                m: &Model,
                n: usize,
                path: &mut Vec<u32>,
                last: u64,
                out: &mut Vec<(Vec<u32>, u64)>,
            ) {
                let d = m.nodes[n];
                if d.children == 0 {
                    if d.txg_id > last {
                        out.push((path.clone(), d.txg_id));
                    }
                    return;
                }
                for i in 0..d.children {
                    path.push(i);
                    walk(m, m.kids[n][i as usize] as usize, path, last, out);
                    path.pop();
                }
            }
            let mut out = Vec::new();
            walk(self, 0, &mut Vec::new(), last, &mut out);
            out
        }
    }

    const FULL_TOTAL: usize = 1 + 16 + 256 + 4096;

    /// 四层、每节点 16 个孩子的满树：内部节点代数 1，叶子代数按
    /// `leaf_txg(叶子序号)` 给（序号按深度优先从 0 数）。
    fn full_tree(leaf_txg: impl Fn(usize) -> u64) -> T {
        let mut i = 0usize;
        let mut mids: Vec<T> = (0..256)
            .map(|_| {
                node(
                    1,
                    (0..16)
                        .map(|_| {
                            let t = leaf_txg(i);
                            i += 1;
                            leaf(t)
                        })
                        .collect(),
                )
            })
            .collect();
        let tops: Vec<T> = (0..16).map(|_| node(1, mids.drain(..16).collect())).collect();
        node(1, tops)
    }

    #[test]
    fn unchanged_tree_visits_only_the_root() {
        let t = node(5, vec![node(5, leaves(&[5, 3, 5])), node(2, leaves(&[1, 5])), leaf(5)]);
        let m = Model::build(&t);
        assert_eq!(m.nodes.len(), 9);
        for last in [5u64, 6, 100, u64::MAX] {
            m.get_calls.set(0);
            let (r, got) = m.run(last);
            assert_eq!(r, Ok(Stats { visited: 1, pruned: 1, changed: 0 }), "水位 {last}");
            assert!(got.is_empty());
            assert_eq!(m.get_calls.get(), 1, "零改动的树只取一次节点头");
        }
    }

    #[test]
    fn node_exactly_at_watermark_is_not_a_change() {
        // 单节点：代数恰等于水位，整棵（就它一个）剪掉。
        let m = Model::build(&leaf(7));
        assert_eq!(m.run(7).0, Ok(Stats { visited: 1, pruned: 1, changed: 0 }));
        // 根的代数等于水位但子树里有改动：根自己不算改动，改动在叶子上。
        let t = node(7, vec![leaf(7), leaf(9), leaf(6), node(7, leaves(&[7, 8, 7]))]);
        let m = Model::build(&t);
        let (r, got) = m.run(7);
        assert_eq!(r, Ok(Stats { visited: 8, pruned: 4, changed: 2 }));
        assert_eq!(got, vec![(vec![1], 9), (vec![3, 1], 8)]);
        assert_eq!(got, m.naive(7));
        // 水位再降一：代数等于 7 的叶子也算改动了。
        let (r, got) = m.run(6);
        assert_eq!(r, Ok(Stats { visited: 8, pruned: 1, changed: 5 }));
        assert_eq!(got, m.naive(6));
    }

    #[test]
    fn empty_tree_is_all_zeros() {
        let mut calls = 0usize;
        let mut out = 0usize;
        let r = diff(
            9,
            |_| {
                calls += 1;
                None
            },
            |_, _| out += 1,
        );
        assert_eq!(r, Ok(Stats::default()));
        assert_eq!((calls, out), (1, 0));
    }

    #[test]
    fn single_node_tree() {
        let m = Model::build(&leaf(10));
        let (r, got) = m.run(9);
        assert_eq!(r, Ok(Stats { visited: 1, pruned: 0, changed: 1 }));
        assert_eq!(got, vec![(vec![], 10)]);
        let (r, got) = m.run(10);
        assert_eq!(r, Ok(Stats { visited: 1, pruned: 1, changed: 0 }));
        assert!(got.is_empty());
        let (r, got) = m.run(0);
        assert_eq!(r, Ok(Stats { visited: 1, pruned: 0, changed: 1 }));
        assert_eq!(got, vec![(vec![], 10)]);
    }

    #[test]
    fn low_change_sample_visits_far_fewer_nodes_than_the_tree_holds() {
        // 四层满树 4369 个节点；每 100 片叶子改 1 片（叶子序号是 100 的倍数），共 41 片，
        // 分散在 41 个中层节点里。
        let t = full_tree(|i| if i % 100 == 0 { 5 } else { 1 });
        let m = Model::build(&t);
        assert_eq!(m.nodes.len(), FULL_TOTAL);
        let (r, got) = m.run(1);
        let stats = r.unwrap();
        assert_eq!(got, m.naive(1));
        // 根、16 个上层、256 个中层都要看头；名下有改动的那 41 个中层各再看 16 片
        // 叶子。剪掉的是：215 个没改动的中层，加这 41 个中层名下各 15 片没改动的叶子。
        assert_eq!(stats, Stats { visited: 1 + 16 + 256 + 41 * 16, pruned: 215 + 41 * 15, changed: 41 });
        assert!(
            stats.visited * 4 <= FULL_TOTAL as u64,
            "访问 {} / 共 {}",
            stats.visited,
            FULL_TOTAL,
        );
        // 改动聚在根的一个孩子底下（第 256 到 511 号叶子）：只走那一枝。
        let t = full_tree(|i| if (256..512).contains(&i) { 5 } else { 1 });
        let m = Model::build(&t);
        let (r, got) = m.run(1);
        let stats = r.unwrap();
        assert_eq!(got, m.naive(1));
        assert_eq!(stats, Stats { visited: 1 + 16 + 16 + 256, pruned: 15, changed: 256 });
        assert!(stats.visited * 10 <= FULL_TOTAL as u64, "访问 {}", stats.visited);
    }

    #[test]
    fn all_changed_tree_visits_every_node() {
        let t = full_tree(|_| 5);
        let m = Model::build(&t);
        let (r, got) = m.run(1);
        assert_eq!(r, Ok(Stats { visited: FULL_TOTAL as u64, pruned: 0, changed: 4096 }));
        assert_eq!(got.len(), 4096);
        assert_eq!(got, m.naive(1));
    }

    fn grow(r: &mut u64, depth: usize) -> T {
        fn next(r: &mut u64) -> u64 {
            *r ^= *r << 13;
            *r ^= *r >> 7;
            *r ^= *r << 17;
            *r
        }
        let txg = next(r) % 11;
        let kids = if depth == 0 { 0 } else { (next(r) % 6) as usize };
        node(txg, (0..kids).map(|_| grow(r, depth - 1)).collect())
    }

    /// 随机树 × 各种水位：交出的改动与朴素参照逐项相同（同序），访问的节点
    /// 数不多于总节点数；根能剪掉时恰好只访问根。
    #[test]
    fn random_trees_match_the_naive_reference() {
        let mut r = 0xD1FF_0001u64;
        let (mut compared, mut tight, mut root_only) = (0usize, 0usize, 0usize);
        for _ in 0..300 {
            let t = grow(&mut r, 4);
            let m = Model::build(&t);
            for last in [0u64, 3, 7, 10, 11, u64::MAX] {
                let (res, got) = m.run(last);
                let stats = res.unwrap();
                let want = m.naive(last);
                assert_eq!(got, want);
                assert_eq!(stats.changed as usize, want.len());
                if stats.visited == m.nodes.len() as u64 {
                    tight += 1;
                }
                assert!(stats.visited <= m.nodes.len() as u64);
                if m.nodes[0].subtree_max <= last {
                    assert_eq!(stats, Stats { visited: 1, pruned: 1, changed: 0 });
                    root_only += 1;
                }
                compared += 1;
            }
        }
        // 不是空转：三种形态都走到过。
        assert_eq!(compared, 1800);
        assert!(tight > 50 && root_only > 50, "全访问 {tight}、只访问根 {root_only}");
    }

    #[test]
    fn depth_limit_is_enforced_without_panicking() {
        // 一条链，根在第 0 层：DEPTH_MAX 个节点时最深的叶子在第 DEPTH_MAX − 1 层。
        let mut t = leaf(5);
        for _ in 1..DEPTH_MAX {
            t = node(1, vec![t]);
        }
        let m = Model::build(&t);
        assert_eq!(m.nodes.len(), DEPTH_MAX);
        let (r, got) = m.run(1);
        assert_eq!(r, Ok(Stats { visited: DEPTH_MAX as u64, pruned: 0, changed: 1 }));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0.len(), DEPTH_MAX - 1);
        // DEPTH_MAX + 1 个节点：最深的叶子恰在第 DEPTH_MAX 层，还装得下。
        let mut t = leaf(5);
        for _ in 0..DEPTH_MAX {
            t = node(1, vec![t]);
        }
        let m = Model::build(&t);
        assert_eq!(m.nodes.len(), DEPTH_MAX + 1);
        let (r, got) = m.run(1);
        assert_eq!(r, Ok(Stats { visited: (DEPTH_MAX + 1) as u64, pruned: 0, changed: 1 }));
        assert_eq!(got[0].0.len(), DEPTH_MAX);
        // 再深一层：第 DEPTH_MAX 层上还有孩子要下钻，就拒。
        let mut t = leaf(5);
        for _ in 0..=DEPTH_MAX {
            t = node(1, vec![t]);
        }
        let m = Model::build(&t);
        assert_eq!(m.nodes.len(), DEPTH_MAX + 2);
        assert_eq!(m.run(1).0, Err(DiffErr::TooDeep));
        // 水位高到根就剪掉时，不触发深度判定。
        assert_eq!(m.run(5).0, Ok(Stats { visited: 1, pruned: 1, changed: 0 }));
    }

    #[test]
    fn inconsistent_models_are_rejected_loudly() {
        // 三条自洽规则各用内部节点单测一条（叶子另有第四条规则兜着，分不出是哪条在拒）。
        // ① 根的代数大于它自报的子树最大代数。
        let r = diff(0, |_| Some(Desc { txg_id: 9, subtree_max: 3, children: 1 }), |_, _| {});
        assert_eq!(r, Err(DiffErr::Inconsistent));
        // ① 孩子的代数大于它自报的子树最大代数。
        let r = diff(
            0,
            |p: &[u32]| {
                Some(if p.is_empty() {
                    Desc { txg_id: 1, subtree_max: 9, children: 1 }
                } else {
                    Desc { txg_id: 9, subtree_max: 2, children: 1 }
                })
            },
            |_, _| {},
        );
        assert_eq!(r, Err(DiffErr::Inconsistent));
        // ② 内部孩子的子树最大代数大于父亲的。
        let r = diff(
            0,
            |p: &[u32]| {
                Some(if p.is_empty() {
                    Desc { txg_id: 1, subtree_max: 5, children: 1 }
                } else {
                    Desc { txg_id: 1, subtree_max: 9, children: 1 }
                })
            },
            |_, _| {},
        );
        assert_eq!(r, Err(DiffErr::Inconsistent));
        // ③ 叶子的子树最大代数不等于它自己的代数（根上与孩子上各一例）。
        let r = diff(0, |_| Some(Desc { txg_id: 3, subtree_max: 5, children: 0 }), |_, _| {});
        assert_eq!(r, Err(DiffErr::Inconsistent));
        let mut reported = 0usize;
        let r = diff(
            0,
            |p: &[u32]| {
                Some(if p.is_empty() {
                    Desc { txg_id: 1, subtree_max: 9, children: 1 }
                } else {
                    Desc { txg_id: 3, subtree_max: 5, children: 0 }
                })
            },
            |_, _| reported += 1,
        );
        assert_eq!(r, Err(DiffErr::Inconsistent));
        assert_eq!(reported, 0);
        // 声明有两个孩子、只取得到一个。
        let r = diff(
            0,
            |p: &[u32]| {
                Some(if p.is_empty() {
                    Desc { txg_id: 1, subtree_max: 9, children: 2 }
                } else if p == [0] {
                    Desc { txg_id: 9, subtree_max: 9, children: 0 }
                } else {
                    return None;
                })
            },
            |_, _| {},
        );
        assert_eq!(r, Err(DiffErr::MissingNode));
        // 被剪掉的子树里取不到孩子不算错——根本不去取。
        let mut asks = 0usize;
        let r = diff(
            0,
            |p: &[u32]| {
                asks += 1;
                Some(match p {
                    [] => Desc { txg_id: 1, subtree_max: 9, children: 2 },
                    [0] => Desc { txg_id: 0, subtree_max: 0, children: 7 },
                    _ => Desc { txg_id: 9, subtree_max: 9, children: 0 },
                })
            },
            |_, _| {},
        );
        assert_eq!(r, Ok(Stats { visited: 3, pruned: 1, changed: 1 }));
        assert_eq!(asks, 3);
    }

    #[test]
    fn watermark_extremes() {
        let t = node(3, vec![leaf(0), leaf(1), leaf(3), leaf(u64::MAX)]);
        let m = Model::build(&t);
        // 水位 0：凡是写过的（代数至少 1）都算改动，代数 0 不算。
        let (r, got) = m.run(0);
        assert_eq!(r, Ok(Stats { visited: 5, pruned: 1, changed: 3 }));
        assert_eq!(got, vec![(vec![1], 1), (vec![2], 3), (vec![3], u64::MAX)]);
        // 水位贴顶：整棵剪掉。
        let (r, got) = m.run(u64::MAX);
        assert_eq!(r, Ok(Stats { visited: 1, pruned: 1, changed: 0 }));
        assert!(got.is_empty());
    }

    #[test]
    fn paths_and_order_are_depth_first_by_child_index() {
        let t = node(
            1,
            vec![
                leaf(5),
                node(1, leaves(&[5, 1, 6])),
                leaf(1),
                leaf(7),
                node(1, leaves(&[1, 1])),
            ],
        );
        let m = Model::build(&t);
        let (r, got) = m.run(1);
        assert_eq!(r, Ok(Stats { visited: 9, pruned: 3, changed: 4 }));
        assert_eq!(
            got,
            vec![(vec![0], 5), (vec![1, 0], 5), (vec![1, 2], 6), (vec![3], 7)]
        );
        assert_eq!(got, m.naive(1));
    }
}
