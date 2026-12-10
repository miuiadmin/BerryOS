//! Op-Log 的收敛性质：先全量后差量两条路径落到同一份状态；只靠差量互相同步的多副本
//! 收敛；重复收同一条差量幂等。

mod common;

use std::vec::Vec;

use berry_crdt::{Clock, Op, OpLog, ReplicaId, Stamp, State, Tokens};

use common::Rng;

const SEEDS: u64 = 16;

/// 底稿：各副本用同一个副本号整段导入，不进日志。
const BASE: &str = "the quick brown fox jumps over the lazy dog\n";

/// 一份副本：状态、日志与时钟。
struct Node {
    state: State,
    log: OpLog,
    clock: Clock,
    replica: ReplicaId,
    /// 自己的日志里已经落进状态的条数。
    applied: usize,
}

impl Node {
    fn new(replica: u32) -> Self {
        let mut state = State::default();
        assert!(state.text.load(BASE, ReplicaId(0)));
        let mut clock = Clock::new();
        clock.see(state.text.max_ts().expect("底稿非空"));
        Self { state, log: OpLog::new(), clock, replica: ReplicaId(replica), applied: 0 }
    }

    fn stamp(&mut self) -> Stamp {
        Stamp::new(self.replica, self.clock.tick())
    }

    /// 一笔随机本地操作：落进自己的状态，记进自己的日志。
    fn local(&mut self, rng: &mut Rng) {
        let mut bytes = [0u8; 3];
        let n = rng.below(4) as usize;
        for b in &mut bytes[..n] {
            *b = b'a' + rng.below(4) as u8;
        }
        let e = bytes[..n].to_vec();
        // 这一笔的戳先取好：序号只要在同一副本内递增，不必连号
        let stamp = self.stamp();
        match rng.below(6) {
            0 => self.commit(&Op::LwwInsert { stamp, elem: &e }),
            1 => self.commit(&Op::LwwRemove { stamp, elem: &e }),
            2 => self.commit(&Op::OrInsert { stamp, elem: &e }),
            3 => {
                let removed = self.state.or_set.remove(&e);
                let mut buf = Vec::new();
                let tokens = Tokens::pack(&removed, &mut buf);
                self.commit(&Op::OrRemove { stamp, elem: &e, tokens });
            }
            4 => {
                let pos = rng.below(self.state.text.len() as u64 + 1) as usize;
                let origin = self.state.text.origin_at(pos).expect("位置合法");
                let ch = char::from(b'a' + rng.below(8) as u8);
                self.commit(&Op::TextInsert { stamp, origin, ch });
            }
            _ => {
                let len = self.state.text.len();
                if len == 0 {
                    return;
                }
                let pos = rng.below(len as u64) as usize;
                let target = self.state.text.remove(pos).expect("位置合法");
                self.commit(&Op::TextRemove { stamp, target });
            }
        }
    }

    /// 落进状态并记进日志。
    fn commit(&mut self, op: &Op<'_>) {
        self.state.apply(op);
        assert_eq!(self.log.record(op), Ok(true));
        self.applied += 1;
    }

    /// 按自己的水位向对方的日志要差量，收下并把新的落进状态。返回新记下的条数。
    fn pull(&mut self, from: &OpLog) -> usize {
        let msg = from.delta(self.log.watermark());
        let n = self.log.ingest(&msg).expect("对方编的消息是好的");
        for op in self.log.iter().skip(self.applied) {
            self.state.apply(&op);
        }
        self.applied = self.log.len();
        for &ts in self.log.watermark().values() {
            self.clock.see(ts);
        }
        n
    }
}

#[test]
fn full_then_delta_paths_reach_the_same_state() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        // 两份副本各自改，只靠差量互相同步
        let mut a = Node::new(1);
        let mut b = Node::new(2);
        let mut snaps: Vec<OpLog> = Vec::new();
        for _ in 0..4 {
            for _ in 0..25 {
                a.local(&mut rng);
            }
            for _ in 0..25 {
                b.local(&mut rng);
            }
            let snap = b.log.clone();
            a.pull(&snap);
            let snap = a.log.clone();
            b.pull(&snap);
            snaps.push(a.log.clone());
        }
        assert_eq!(a.state, b.state, "种子 {seed}：互相同步之后两份状态逐字相等");
        // 路径一：最后一次性要全量
        let mut c = Node::new(9);
        assert_eq!(c.pull(&a.log), a.log.len());
        // 路径二：每个检查点要一次差量
        let mut d = Node::new(10);
        for snap in &snaps {
            d.pull(snap);
        }
        assert_eq!((d.log.len(), d.state.pending(), c.state.pending()), (a.log.len(), 0, 0));
        assert_eq!(c.state, a.state, "种子 {seed}：全量路径落到同一份状态");
        assert_eq!(d.state, a.state, "种子 {seed}：差量路径落到同一份状态");
        assert_eq!(d.log, a.log, "两条路径记下同一批操作、同一个次序");
        // 重复收同一条差量：幂等
        let before = d.state.clone();
        assert_eq!(d.pull(&snaps[3]), 0, "对端已有的操作不再送");
        assert_eq!(d.pull(&a.log), 0);
        assert_eq!(d.state, before);
    }
}

#[test]
fn delta_gossip_converges() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed + 1000);
        let mut nodes: Vec<Node> = (0..5).map(|r| Node::new(r + 1)).collect();
        for _ in 0..300 {
            if rng.below(100) < 55 {
                let p = rng.below(nodes.len() as u64) as usize;
                nodes[p].local(&mut rng);
            } else {
                let i = rng.below(nodes.len() as u64) as usize;
                let mut j = rng.below(nodes.len() as u64 - 1) as usize;
                if j >= i {
                    j += 1;
                }
                let snap = nodes[j].log.clone();
                nodes[i].pull(&snap);
            }
        }
        // 泛洪：直到一整轮谁的日志都没长
        let mut converged = false;
        for _ in 0..10 {
            let before: Vec<usize> = nodes.iter().map(|n| n.log.len()).collect();
            for i in 0..nodes.len() {
                for j in 0..nodes.len() {
                    if i != j {
                        let snap = nodes[j].log.clone();
                        nodes[i].pull(&snap);
                    }
                }
            }
            if nodes.iter().map(|n| n.log.len()).eq(before.iter().copied()) {
                converged = true;
                break;
            }
        }
        assert!(converged, "种子 {seed}：泛洪十轮应收敛到一整轮零变化");
        let mut want: Vec<Stamp> = nodes[0].log.iter().map(|op| op.stamp()).collect();
        want.sort();
        for n in &nodes[1..] {
            assert_eq!(n.state, nodes[0].state, "种子 {seed}：各副本状态逐字相等");
            assert_eq!(n.state.pending(), 0, "种子 {seed}：操作齐了就没有挂起的");
            let mut got: Vec<Stamp> = n.log.iter().map(|op| op.stamp()).collect();
            got.sort();
            assert_eq!(got, want, "种子 {seed}：各副本记下同一批操作");
        }
        assert!(!want.is_empty());
    }
}
