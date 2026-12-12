//! 文本序列 CRDT 的收敛性质：两副本各改同一份千行文本后合并，双端字节相等；
//! 定种子随机交错下多副本收敛；合并满足三律。

mod common;

use std::time::Instant;

use berry_crdt::{Clock, ReplicaId, Stamp, TextSeq};

use common::Rng;

const REPLICAS: usize = 5;
const SEEDS: u64 = 24;

#[test]
fn local_text_edits_match_a_vector_after_every_step() {
    // 四步覆盖头、中、尾插入，以及头、中、尾删除。枚举短序列，失败可直接重放。
    const OPS: usize = 6;
    const ALPHABET: [char; 4] = ['a', '莓', '🫐', '\u{0301}'];
    for trace in 0..OPS.pow(ALPHABET.len() as u32) {
        let mut seq = TextSeq::new();
        let mut model = Vec::new();
        let mut script = trace;
        for (step, ch) in ALPHABET.into_iter().enumerate() {
            let op = script % OPS;
            script /= OPS;
            let stamp = Stamp::new(ReplicaId(1), step as u64);
            let len = model.len();
            if op < 3 {
                let pos = [0, len / 2, len][op];
                assert!(seq.insert(pos, ch, stamp), "trace {trace}, step {step}");
                model.insert(pos, (stamp, ch));
                assert!(!seq.insert(pos, ch, stamp), "duplicate stamp was accepted");
            } else {
                let pos = [0, len / 2, len.saturating_sub(1)][op - 3];
                let expected = (pos < len).then(|| model.remove(pos).0);
                assert_eq!(seq.remove(pos), expected, "trace {trace}, step {step}");
                if let Some(removed) = expected {
                    assert!(seq.has_atom(removed), "removed atom must leave a tombstone");
                }
            }
            assert!(!seq.insert(model.len() + 1, ch, stamp));
            assert_eq!(seq.remove(model.len()), None);
            assert_eq!(seq.len(), model.len(), "trace {trace}, step {step}");
            assert_eq!(seq.is_empty(), model.is_empty(), "trace {trace}, step {step}");
            let expected: String = model.iter().map(|&(_, ch)| ch).collect();
            assert_eq!(seq.text(), expected, "trace {trace}, step {step}");
        }
    }
}

/// 一份千行文本：每行 70 个字符（4 位行号、空格、64 个字母、换行）。
fn thousand_lines() -> String {
    (0..1000).map(|i| format!("{i:04} {}\n", "abcdefghij".repeat(4))).collect()
}

/// 一份副本：状态加 Lamport 时钟，外加它删过的原子。
struct Peer {
    doc: TextSeq,
    clock: Clock,
    replica: ReplicaId,
    removed: Vec<Stamp>,
}

impl Peer {
    /// 初始内容统一由副本 0 导入；两边的时钟都拨到初始内容的最大戳。
    fn from_base(base: &str, replica: u32) -> Self {
        let mut doc = TextSeq::new();
        assert!(doc.load(base, ReplicaId(0)));
        let mut clock = Clock::new();
        clock.see(doc.max_ts().expect("底稿非空"));
        Self { doc, clock, replica: ReplicaId(replica), removed: Vec::new() }
    }

    /// 一笔本地编辑：插入一个字符，或删一个字符。返回是否改了状态。
    fn edit(&mut self, insert: bool, pos: usize, ch: char) -> bool {
        if insert {
            let stamp = Stamp::new(self.replica, self.clock.tick());
            self.doc.insert(pos, ch, stamp)
        } else {
            match self.doc.remove(pos) {
                Some(id) => {
                    self.clock.tick();
                    self.removed.push(id);
                    true
                }
                None => false,
            }
        }
    }

    fn merge(&mut self, other: &TextSeq) -> bool {
        let changed = self.doc.merge(other);
        if let Some(ts) = other.max_ts() {
            self.clock.see(ts);
        }
        changed
    }
}

/// 两份副本互相同步：返回各自是否变了。
fn merge_both(peers: &mut [Peer; 2]) -> (bool, bool) {
    let (a, b) = peers.split_at_mut(1);
    let ab = a[0].merge(&b[0].doc);
    let ba = b[0].merge(&a[0].doc);
    (ab, ba)
}

/// 让 `peers` 轮着做 `rounds` 笔随机本地编辑（约六成插入）。返回每份副本插入的字符数。
fn edit_round(peers: &mut [Peer], rng: &mut Rng, rounds: usize) -> Vec<usize> {
    let mut inserted = vec![0usize; peers.len()];
    for round in 0..rounds {
        let p = round % peers.len();
        let insert = rng.below(100) < 60;
        let pos = rng.below(peers[p].doc.len() as u64 + 1) as usize;
        let ch = char::from(b'a' + rng.below(26) as u8);
        if peers[p].edit(insert, pos, ch) {
            if insert {
                inserted[p] += 1;
            }
        }
    }
    inserted
}

#[test]
fn two_replicas_edit_a_thousand_lines_and_merge_byte_equal() {
    let base = thousand_lines();
    assert_eq!(base.lines().count(), 1000);
    let n0 = base.chars().count();
    let mut rng = Rng::new(2026_1127);
    let mut peers = [Peer::from_base(&base, 1), Peer::from_base(&base, 2)];
    let inserted = edit_round(&mut peers, &mut rng, 600);
    // 合并本身计时：契约的 100ms 只记不断言
    let t0 = Instant::now();
    let (ab, ba) = merge_both(&mut peers);
    assert!(ab && ba, "两边各有对方没有的原子");
    let merge_micros = t0.elapsed().as_micros();
    assert_eq!(peers[0].doc, peers[1].doc, "两份状态逐字相等");
    let (ta, tb) = (peers[0].doc.text(), peers[1].doc.text());
    assert_eq!(ta.as_bytes(), tb.as_bytes(), "双端字节相等");
    // 长度对账：底稿加两边的插入，减掉被删的原子——同一枚删两遍只算一次
    let removed_union = peers[1].removed.len()
        + peers[0].removed.iter().filter(|id| !peers[1].removed.contains(id)).count();
    assert_eq!(ta.chars().count(), n0 + inserted[0] + inserted[1] - removed_union);
    // 合并之后接着改：新字符的戳大于并进来的一切，位置照本意；再并一次还是相等
    let inserted2 = edit_round(&mut peers, &mut rng, 300);
    let removed_union2 = peers[1].removed.len()
        + peers[0].removed.iter().filter(|id| !peers[1].removed.contains(id)).count();
    merge_both(&mut peers);
    let (ta, tb) = (peers[0].doc.text(), peers[1].doc.text());
    assert_eq!(ta.as_bytes(), tb.as_bytes(), "第二轮合并后双端字节相等");
    assert_eq!(peers[0].doc, peers[1].doc);
    assert_eq!(
        ta.chars().count(),
        n0 + inserted[0] + inserted[1] + inserted2[0] + inserted2[1] - removed_union2
    );
    eprintln!("千行文本双向合并用时 {merge_micros:?} 微秒（只记不断言）");
}

#[test]
fn state_gossip_converges() {
    let base = "the quick brown fox jumps over the lazy dog\n";
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let mut peers: Vec<Peer> = (0..REPLICAS as u32).map(|r| Peer::from_base(base, r + 1)).collect();
        for _ in 0..300 {
            if rng.below(100) < 60 {
                let p = rng.below(peers.len() as u64) as usize;
                let pos = rng.below(peers[p].doc.len() as u64 + 1) as usize;
                let ch = char::from(b'a' + rng.below(26) as u8);
                peers[p].edit(rng.below(100) < 60, pos, ch);
            } else {
                let i = rng.below(peers.len() as u64) as usize;
                let mut j = rng.below(peers.len() as u64 - 1) as usize;
                if j >= i {
                    j += 1;
                }
                let snap = peers[j].doc.clone();
                peers[i].merge(&snap);
            }
        }
        // 泛洪到一整轮零变化
        let mut converged = false;
        for _ in 0..8 {
            let mut order: Vec<(usize, usize)> = (0..peers.len())
                .flat_map(|i| (0..peers.len()).map(move |j| (i, j)))
                .filter(|&(i, j)| i != j)
                .collect();
            rng.shuffle(&mut order);
            let mut changed = false;
            for (i, j) in order {
                let snap = peers[j].doc.clone();
                changed |= peers[i].merge(&snap);
            }
            if !changed {
                converged = true;
                break;
            }
        }
        assert!(converged, "泛洪八轮应收敛到一整轮零变化");
        let want = peers[0].doc.text();
        for p in &peers[1..] {
            assert_eq!(p.doc, peers[0].doc, "种子 {seed}：泛洪之后各副本状态逐字相等");
            assert_eq!(p.doc.text(), want);
        }
    }
}

#[test]
fn merge_laws_hold_on_random_states() {
    let base = "abcdefghijklmnopqrstuvwxyz0123456789\n";
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let mut peers: Vec<Peer> = (0..3).map(|r| Peer::from_base(base, r + 1)).collect();
        edit_round(&mut peers, &mut rng, 90);
        let (a, b, c) = (peers[0].doc.clone(), peers[1].doc.clone(), peers[2].doc.clone());
        let mut ab = a.clone();
        ab.merge(&b);
        let mut ba = b.clone();
        ba.merge(&a);
        assert_eq!(ab, ba, "种子 {seed}：交换律");
        let mut ab_c = ab.clone();
        ab_c.merge(&c);
        let mut bc = b.clone();
        bc.merge(&c);
        let mut a_bc = a.clone();
        a_bc.merge(&bc);
        assert_eq!(ab_c, a_bc, "种子 {seed}：结合律");
        let mut aa = a.clone();
        assert!(!aa.merge(&a) && aa == a, "种子 {seed}：幂等律");
    }
}
