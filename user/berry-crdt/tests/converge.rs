//! 两型集合 CRDT 的收敛性质：同一批操作以任意次序到达后各副本状态逐字相等，
//! 状态合并满足交换律、结合律与幂等律——定种子随机交错，逐种子钉板。

mod common;

use std::fmt::Debug;

use berry_crdt::{LwwSet, OrSet, ReplicaId, Stamp};

use common::Rng;

const REPLICAS: u32 = 5;
const ELEMS: u8 = 8;
const SEEDS: u64 = 32;

/// 一笔可重放的操作：加带新令牌，删带走它观察到的令牌（LWW 的令牌就是那枚删戳）。
#[derive(Clone, Debug)]
enum Op {
    Add { elem: u8, stamp: Stamp },
    Remove { elem: u8, tokens: Vec<Stamp> },
}

/// 两型集合的共同面：让同一套场景对两型各跑一遍。
trait SetCrdt: Clone + PartialEq + Debug {
    fn empty() -> Self;
    /// 在本副本上做一笔本地操作，返回可重放的形。
    fn apply_local(&mut self, add: bool, elem: u8, stamp: Stamp) -> Op;
    fn replay(&mut self, op: &Op);
    fn merge(&mut self, other: &Self) -> bool;
    fn members(&self) -> Vec<u8>;
}

impl SetCrdt for LwwSet<u8> {
    fn empty() -> Self {
        LwwSet::new()
    }

    fn apply_local(&mut self, add: bool, elem: u8, stamp: Stamp) -> Op {
        if add {
            self.insert(elem, stamp);
            Op::Add { elem, stamp }
        } else {
            self.remove(&elem, stamp);
            Op::Remove { elem, tokens: vec![stamp] }
        }
    }

    fn replay(&mut self, op: &Op) {
        match *op {
            Op::Add { elem, stamp } => {
                self.insert(elem, stamp);
            }
            Op::Remove { elem, ref tokens } => {
                self.remove(&elem, tokens[0]);
            }
        }
    }

    fn merge(&mut self, other: &Self) -> bool {
        LwwSet::merge(self, other)
    }

    fn members(&self) -> Vec<u8> {
        self.iter().copied().collect()
    }
}

impl SetCrdt for OrSet<u8> {
    fn empty() -> Self {
        OrSet::new()
    }

    fn apply_local(&mut self, add: bool, elem: u8, stamp: Stamp) -> Op {
        if add {
            self.insert(elem, stamp);
            Op::Add { elem, stamp }
        } else {
            let tokens = self.remove(&elem);
            Op::Remove { elem, tokens }
        }
    }

    fn replay(&mut self, op: &Op) {
        match *op {
            Op::Add { elem, stamp } => {
                self.insert(elem, stamp);
            }
            Op::Remove { elem, ref tokens } => {
                self.remove_tokens(&elem, tokens.iter().copied());
            }
        }
    }

    fn merge(&mut self, other: &Self) -> bool {
        OrSet::merge(self, other)
    }

    fn members(&self) -> Vec<u8> {
        self.iter().copied().collect()
    }
}

/// 随机生成一批本地操作（各副本内时间戳单调），立即落在发起副本上。
/// 返回各副本的当前状态与全部可重放的操作。
fn gen_ops<S: SetCrdt>(rng: &mut Rng, n: usize) -> (Vec<S>, Vec<Op>) {
    let mut replicas: Vec<S> = (0..REPLICAS).map(|_| S::empty()).collect();
    let mut seq = vec![0u64; REPLICAS as usize];
    let mut ops = Vec::new();
    for _ in 0..n {
        let r = rng.below(REPLICAS as u64) as usize;
        let elem = rng.below(ELEMS as u64) as u8;
        let stamp = Stamp::new(ReplicaId(r as u32), seq[r]);
        seq[r] += 1;
        ops.push(replicas[r].apply_local(rng.below(100) < 60, elem, stamp));
    }
    (replicas, ops)
}

/// 同一批操作洗出几种次序，重放给「已有自己操作的副本」与「空白副本」：全部逐字相等。
fn check_op_delivery<S: SetCrdt>(rng: &mut Rng) {
    let (mut holders, ops) = gen_ops::<S>(rng, 240);
    for _ in 0..4 {
        let mut order: Vec<usize> = (0..ops.len()).collect();
        rng.shuffle(&mut order);
        let mut blank: Vec<S> = (0..2).map(|_| S::empty()).collect();
        for i in order {
            for r in holders.iter_mut().chain(blank.iter_mut()) {
                r.replay(&ops[i]);
            }
        }
        let want = holders[0].members();
        for r in holders.iter().chain(blank.iter()) {
            assert_eq!(*r, holders[0], "同一批操作换个次序到达，状态应逐字相等");
            assert_eq!(r.members(), want);
        }
    }
}

/// 本地操作与随机的状态合并交错；随后泛洪到一整轮零变化：全部逐字相等。
fn check_gossip<S: SetCrdt>(rng: &mut Rng) {
    let mut replicas: Vec<S> = (0..REPLICAS).map(|_| S::empty()).collect();
    let mut seq = vec![0u64; REPLICAS as usize];
    for _ in 0..240 {
        if rng.below(100) < 65 {
            let r = rng.below(REPLICAS as u64) as usize;
            let elem = rng.below(ELEMS as u64) as u8;
            let stamp = Stamp::new(ReplicaId(r as u32), seq[r]);
            seq[r] += 1;
            replicas[r].apply_local(rng.below(100) < 60, elem, stamp);
        } else {
            let i = rng.below(REPLICAS as u64) as usize;
            let mut j = rng.below(REPLICAS as u64 - 1) as usize;
            if j >= i {
                j += 1;
            }
            let snap = replicas[j].clone();
            replicas[i].merge(&snap);
        }
    }
    let mut converged = false;
    for _ in 0..8 {
        let mut pairs: Vec<(usize, usize)> = (0..REPLICAS as usize)
            .flat_map(|i| (0..REPLICAS as usize).map(move |j| (i, j)))
            .filter(|&(i, j)| i != j)
            .collect();
        rng.shuffle(&mut pairs);
        let mut changed = false;
        for (i, j) in pairs {
            let snap = replicas[j].clone();
            changed |= replicas[i].merge(&snap);
        }
        if !changed {
            converged = true;
            break;
        }
    }
    assert!(converged, "泛洪八轮应收敛到一整轮零变化");
    for r in &replicas[1..] {
        assert_eq!(*r, replicas[0], "泛洪之后各副本状态逐字相等");
    }
}

/// 三个随机状态上的三条律；并入之后的双方状态相同。
fn check_laws<S: SetCrdt>(rng: &mut Rng) {
    let (states, _) = gen_ops::<S>(rng, 60);
    let (a, b, c) = (states[0].clone(), states[1].clone(), states[2].clone());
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
    let mut b_after = b.clone();
    b_after.merge(&ab);
    assert_eq!(b_after, ab, "并入之后状态只增不减，再并回去不变");
}

#[test]
fn same_ops_in_any_order_converge() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        check_op_delivery::<LwwSet<u8>>(&mut rng);
        check_op_delivery::<OrSet<u8>>(&mut rng);
    }
}

#[test]
fn state_gossip_converges() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        check_gossip::<LwwSet<u8>>(&mut rng);
        check_gossip::<OrSet<u8>>(&mut rng);
    }
}

#[test]
fn merge_laws_hold_on_random_states() {
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        check_laws::<LwwSet<u8>>(&mut rng);
        check_laws::<OrSet<u8>>(&mut rng);
    }
}
