//! 对抗边界：空图、满图、束宽与出参的两头、退化距离、极端序号、插入次序。
//! 期望值由测试自己算——坐标穷举排序、规范条目手算——不从被测的图里读。

use super::*;

const SENTINEL: (usize, f32) = (usize::MAX, -1.0);

/// 间距 0.5 的一维格点坐标。
fn grid(n: usize) -> Vec<f32> {
    (0..n).map(|i| i as f32 * 0.5).collect()
}

/// 确定性乱序（xorshift64，不含 0 的状态）。
fn shuffled(n: usize, seed: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    let mut state = seed | 1;
    for i in (1..n).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        order.swap(i, (state % (i as u64 + 1)) as usize);
    }
    order
}

/// 按 `order` 的次序插点：第 k 个插入的节点号是 k、坐标是 `pos[order[k]]`。返回图与「节点号 → 坐标」。
fn build(order: &[usize], pos: &[f32]) -> (Box<Hnsw>, Vec<f32>) {
    let mut g = Box::new(Hnsw::new());
    let mut coord = vec![0f32; order.len()];
    for (k, &p) in order.iter().enumerate() {
        coord[k] = pos[p];
        let q = pos[p];
        g.insert(|j| (coord[j] - q).abs()).unwrap();
    }
    (g, coord)
}

/// 参考答案：全部节点按（到 `q` 的距离，节点号）升序的前 `k` 个。等距时节点号小者在前，与检索同一律。
fn oracle(coord: &[f32], q: f32, k: usize) -> Vec<(usize, f32)> {
    let mut all: Vec<(usize, f32)> = (0..coord.len()).map(|i| (i, (coord[i] - q).abs())).collect();
    all.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap().then(a.0.cmp(&b.0)));
    all.truncate(k);
    all
}

/// 层 0 自入口沿邻接表能走到的节点数（深度优先，不设束宽）。
fn reachable(g: &Hnsw) -> usize {
    let mut seen = [false; MAX_NODES];
    let mut stack = [0usize; MAX_NODES];
    let (mut sp, mut n) = (0usize, 0usize);
    seen[g.entry] = true;
    stack[sp] = g.entry;
    sp += 1;
    while sp > 0 {
        sp -= 1;
        n += 1;
        let nb = &g.adj[0][stack[sp]];
        for i in 0..nb.len {
            if !seen[nb.ids[i]] {
                seen[nb.ids[i]] = true;
                stack[sp] = nb.ids[i];
                sp += 1;
            }
        }
    }
    n
}

#[test]
fn empty_graph_answers_every_request_with_zero_and_measures_nothing() {
    let g = Hnsw::new();
    assert!(g.is_empty());
    assert_eq!(g.len(), 0);
    for ef in [0usize, 1, 7, MAX_NODES, MAX_NODES + 1, usize::MAX] {
        for cap in [0usize, 1, MAX_NODES + 5] {
            let mut out = vec![SENTINEL; cap];
            let n = g.search(|_| panic!("空图不该量距离"), ef, &mut out).unwrap();
            assert_eq!(n, 0, "束宽 {ef}、出参 {cap}");
            assert!(out.iter().all(|&v| v == SENTINEL), "束宽 {ef}、出参 {cap}：出参不动");
        }
    }
    for node in [0usize, 1, MAX_NODES - 1, MAX_NODES, usize::MAX] {
        assert_eq!(g.node_layer(node), Err(HnswError::BadNode), "序号 {node}");
    }
}

#[test]
fn zero_ef_and_empty_out_give_nothing_and_leave_the_graph_alone() {
    let order: Vec<usize> = (0..24).collect();
    let (g, coord) = build(&order, &grid(24));
    for ef in [0usize, 1, 8] {
        let mut none: [(usize, f32); 0] = [];
        assert_eq!(g.search(|_| panic!("出参为空不该量距离"), ef, &mut none), Ok(0), "束宽 {ef}");
    }
    let mut out = vec![SENTINEL; 6];
    assert_eq!(g.search(|_| panic!("束宽为 0 不该量距离"), 0, &mut out), Ok(0));
    assert!(out.iter().all(|&v| v == SENTINEL), "束宽为 0 时出参不动");
    // 前面那几下没伤着图：正常检索照旧给出穷举排序的前几名。
    let mut got = [SENTINEL; 4];
    let n = g.search(|j| (coord[j] - 3.6).abs(), 4, &mut got).unwrap();
    assert_eq!(n, 4);
    assert_eq!(got.to_vec(), oracle(&coord, 3.6, 4));
}

#[test]
fn ef_above_the_node_count_or_the_capacity_is_clamped() {
    // 9 个节点两两相邻（17 个以内的新点与所有已有点相连），所以答案例就是全体节点穷举排序的前几名。
    let order: Vec<usize> = (0..9).collect();
    let (g, coord) = build(&order, &grid(9));
    let want = oracle(&coord, 2.1, 9);
    for ef in [1usize, 8, 9, 10, MAX_NODES, MAX_NODES + 1, usize::MAX] {
        let mut out = vec![SENTINEL; 12];
        let n = g.search(|j| (coord[j] - 2.1).abs(), ef, &mut out).unwrap();
        assert_eq!(n, ef.min(9), "束宽 {ef}");
        assert_eq!(out[..n].to_vec(), want[..ef.min(9)], "束宽 {ef}");
        assert!(out[n..].iter().all(|&v| v == SENTINEL), "束宽 {ef}：出参后段不动");
    }
}

#[test]
fn distances_that_overflow_to_infinity_still_rank_an_exact_hit_first() {
    // 17 个节点两两相邻：每点的邻居位是 16，新点与所有已有点相连，已有点的位也够。
    // 极端维度下距离累加溢出成无穷：量出来除命中者外全是无穷。
    let order: Vec<usize> = (0..17).collect();
    let (g, _) = build(&order, &grid(17));
    for hit in [0usize, 5, 16] {
        let mut out = vec![SENTINEL; 17];
        let n = g.search(|j| if j == hit { 0.0 } else { f32::INFINITY }, 17, &mut out).unwrap();
        assert_eq!(n, 17);
        assert_eq!(out[0], (hit, 0.0), "命中者 {hit}");
        let rest: Vec<usize> = (0..17).filter(|&i| i != hit).collect();
        assert_eq!(out[1..].iter().map(|v| v.0).collect::<Vec<_>>(), rest, "其余等距（都是无穷）按节点号升序");
        assert!(out[1..].iter().all(|v| v.1 == f32::INFINITY));
    }
    // 建图时距离就全溢出（建图退化成只按节点号挑邻居）也无妨：事后量得准，命中者照样排第一。
    let mut built = Box::new(Hnsw::new());
    let coord = grid(17);
    for _ in 0..17 {
        built.insert(|_| f32::INFINITY).unwrap();
    }
    for hit in [0usize, 9, 16] {
        let q = coord[hit];
        let mut out = [SENTINEL; 3];
        let n = built.search(|j| (coord[j] - q).abs(), 3, &mut out).unwrap();
        assert_eq!(n, 3);
        assert_eq!(out[0], (hit, 0.0), "全溢出建的图：命中者 {hit}");
        assert_eq!(out.to_vec(), oracle(&coord, q, 3), "全溢出建的图：命中者 {hit}");
    }
}

#[test]
fn collapsed_distances_fall_back_to_node_order() {
    // 距离下溢或量化塌缩成同一个值：全图等距，答案例退回节点号升序。
    let order: Vec<usize> = (0..17).collect();
    let (g, _) = build(&order, &grid(17));
    for d in [1.0f32, 0.0, f32::MIN_POSITIVE] {
        let mut out = vec![SENTINEL; 20];
        let n = g.search(|_| d, 20, &mut out).unwrap();
        assert_eq!(n, 17);
        for (i, v) in out[..17].iter().enumerate() {
            assert_eq!(*v, (i, d), "距离全为 {d}：第 {i} 项");
        }
        assert!(out[17..].iter().all(|&v| v == SENTINEL));
        // 束宽 1：只要节点 0。
        let mut one = [SENTINEL; 1];
        assert_eq!(g.search(|_| d, 1, &mut one), Ok(1));
        assert_eq!(one[0], (0, d));
    }
}

#[test]
fn nan_distances_never_panic() {
    // 无穷减无穷会得到 NaN：这样的距离不许把检索带崩。带 NaN 时的次序不保证（入口点自己就是 NaN 的话它会排在
    // 结果最前），这里只钉不 panic 与条数。
    let order: Vec<usize> = (0..17).collect();
    let (g, _) = build(&order, &grid(17));
    for ef in [1usize, 6, 17] {
        let mut out = vec![SENTINEL; 17];
        let n = g.search(|j| if j % 3 == 0 { f32::NAN } else { j as f32 }, ef, &mut out).unwrap();
        assert_eq!(n, ef, "束宽 {ef}");
        assert!(out[n..].iter().all(|&v| v == SENTINEL), "束宽 {ef}：出参后段不动");
    }
}

#[test]
fn a_full_graph_refuses_inserts_without_measuring_and_still_searches() {
    let order: Vec<usize> = (0..MAX_NODES).collect();
    let (mut g, coord) = build(&order, &grid(MAX_NODES));
    assert_eq!(g.len(), MAX_NODES);
    assert!(!g.is_empty());
    for _ in 0..3 {
        assert_eq!(g.insert(|_| panic!("满了就不该量距离")), Err(HnswError::NodeFull));
    }
    assert_eq!(g.len(), MAX_NODES, "被拒不改在役节点数");
    assert_eq!(g.node_layer(MAX_NODES), Err(HnswError::BadNode));
    assert_eq!(g.node_layer(usize::MAX), Err(HnswError::BadNode));
    for node in 0..MAX_NODES {
        assert_eq!(g.node_layer(node), Ok(layer_for(node).unwrap()), "节点 {node} 的层由它的序号定");
    }
    // 被拒不伤图：每个格点上的检索把本节点排第一，前 8 项与穷举排序逐项相同。
    let mut got = [SENTINEL; 8];
    for q in 0..MAX_NODES {
        let x = coord[q];
        let n = g.search(|j| (coord[j] - x).abs(), 8, &mut got).unwrap();
        assert_eq!(n, 8);
        assert_eq!(got.to_vec(), oracle(&coord, x, 8), "节点 {q}");
    }
}

#[test]
fn layer_assignment_is_total_over_the_whole_index_range() {
    // 种子是 0x1234_5678_9abc_def0：序号加它会越过 u64 的最小序号在 0xEDCB_A987_6543_2110 一带。
    let mut probes = vec![0usize, 1, 2, MAX_NODES - 1, MAX_NODES, 1 << 32, (1 << 63) - 1, 1 << 63, usize::MAX - 1, usize::MAX];
    if usize::BITS == 64 {
        const SEED: u64 = 0x1234_5678_9abc_def0;
        let over = (u64::MAX - SEED + 1) as usize;
        probes.extend([over - 1, over, over + 1]);
    }
    for node in probes {
        let layer = layer_for(node).unwrap();
        assert!(layer < MAX_LAYERS, "序号 {node:#x} 的层 {layer} 越帽");
        assert_eq!(layer, layer_for(node).unwrap(), "序号 {node:#x}：同序号恒同层");
    }
}

#[test]
fn diverse_filter_holds_its_boundaries() {
    let never = |_: usize, _: usize| 0.0f32;
    let always = |_: usize, _: usize| f32::INFINITY;
    let cands = [(7usize, 1.0f32), (3, 2.0), (9, 3.0), (1, 4.0), (5, 5.0)];
    let mut out = [(0usize, 0f32); 4];
    // 没有候选、没有出参位：都是 0。
    assert_eq!(diverse_filter(&[], &never, &mut out), 0);
    assert_eq!(diverse_filter(&cands, &never, &mut []), 0);
    // 头一个候选没有已选邻居可比，恒保留——哪怕点对距离是 0 或 NaN；其余全被它挡住。
    assert_eq!(diverse_filter(&cands, &never, &mut out), 1);
    assert_eq!(out[0], (7, 1.0));
    assert_eq!(diverse_filter(&cands, &|_, _| f32::NAN, &mut out), 1);
    // 点对距离无穷：谁也不挡谁，照输入次序全留；出参位不够就截断。
    let n = diverse_filter(&cands, &always, &mut out);
    assert_eq!(out[..n].to_vec(), cands[..4].to_vec());
    assert_eq!(n, 4);
    assert_eq!(diverse_filter(&cands, &always, &mut []), 0);
    assert_eq!(diverse_filter(&cands, &always, &mut out[..2]), 2);
    // 相等不算更近：候选到新点的距离等于它到已选邻居的距离时弃，严格小于才留。
    let pair = [(2usize, 3.0f32), (8, 5.0)];
    assert_eq!(diverse_filter(&pair, &|_, _| 5.0, &mut out), 1, "5.0 < 5.0 不成立");
    assert_eq!(diverse_filter(&pair, &|_, _| 5.000_001, &mut out), 2, "比已选邻居更近新点：留");
}

#[test]
fn infinite_point_distances_turn_the_heuristic_build_into_the_plain_build() {
    let pos = grid(40);
    let order: Vec<usize> = (0..40).collect();
    let (plain, _) = build(&order, &pos);
    let mut heuristic = Box::new(Hnsw::new());
    let mut coord = vec![0f32; 40];
    for &p in &order {
        coord[heuristic.len()] = pos[p];
        let q = pos[p];
        heuristic.insert_heuristic(|j| (coord[j] - q).abs(), |_, _| f32::INFINITY).unwrap();
    }
    for l in 0..MAX_LAYERS {
        for node in 0..40 {
            assert_eq!(format!("{:?}", plain.adj[l][node]), format!("{:?}", heuristic.adj[l][node]), "层 {l} 节点 {node}");
        }
    }
    // 点对距离恒为 0：每个新点只留最近的那个候选——升序插入时就是前一个节点，它在新点邻居表的第一格。
    let mut chain = Box::new(Hnsw::new());
    let mut coord = vec![0f32; 40];
    for &p in &order {
        coord[chain.len()] = pos[p];
        let q = pos[p];
        chain.insert_heuristic(|j| (coord[j] - q).abs(), |_, _| 0.0).unwrap();
    }
    for node in 1..40 {
        assert_eq!(chain.adj[0][node].ids[0], node - 1, "节点 {node} 的第一格");
    }
    assert_eq!(reachable(&chain), 40);
    for (k, &x) in coord.iter().enumerate() {
        let mut got = [SENTINEL; 1];
        assert_eq!(chain.search(|j| (coord[j] - x).abs(), 4, &mut got), Ok(1));
        assert_eq!(got[0], (k, 0.0), "点对距离为 0 建的图：格点 {k}");
    }
}

#[test]
fn reverse_and_shuffled_insertion_orders_keep_every_node_reachable_and_find_every_neighbour() {
    for n in [64usize, 128] {
        let pos = grid(n);
        let orders = [(0..n).rev().collect::<Vec<_>>(), shuffled(n, 0x243F_6A88), shuffled(n, 0xB7E1_5164)];
        for (i, order) in orders.iter().enumerate() {
            let (g, coord) = build(order, &pos);
            assert_eq!(g.len(), n);
            assert_eq!(reachable(&g), n, "{n} 节点、次序 {i}：层 0 自入口全连通");
            // 每个格点与每个半格点：前 8 项与穷举排序逐项相同。半格点上两个邻点等距，节点号小者在前。
            for k in 0..2 * n - 1 {
                let q = k as f32 * 0.25;
                let want = oracle(&coord, q, 8);
                let mut got = vec![SENTINEL; 8];
                let m = g.search(|j| (coord[j] - q).abs(), 8, &mut got).unwrap();
                assert_eq!(m, 8);
                assert_eq!(got, want, "{n} 节点、次序 {i}、查询 {q}");
            }
        }
    }
}

#[test]
fn shuffled_two_dimensional_grid_finds_every_nearest_neighbour() {
    // 10×10 方格、曼哈顿距离：每个格点上的检索把本节点排第一。
    let side = 10usize;
    let n = side * side;
    let pos: Vec<(f32, f32)> = (0..n).map(|i| ((i % side) as f32, (i / side) as f32)).collect();
    let order = shuffled(n, 0x1319_8A2E);
    let mut g = Box::new(Hnsw::new());
    let mut coord = vec![(0f32, 0f32); n];
    for &p in &order {
        coord[g.len()] = pos[p];
        let (x, y) = pos[p];
        g.insert(|j| (coord[j].0 - x).abs() + (coord[j].1 - y).abs()).unwrap();
    }
    assert_eq!(reachable(&g), n);
    for (k, &(x, y)) in coord.iter().enumerate() {
        let mut got = vec![SENTINEL; 4];
        let m = g.search(|j| (coord[j].0 - x).abs() + (coord[j].1 - y).abs(), 32, &mut got).unwrap();
        assert_eq!(m, 4);
        assert_eq!(got[0], (k, 0.0), "格点 {k}");
    }
}
