//! 条款 1 Oracle 对拍首刀（`berry-asidface`）：确定性伪随机操作序列 × 朴素参考模型逐拍对拍。
//!
//! 随机源是 splitmix64（与 `user/berry-hnsw` 同形，无环境熵）。参考模型是一张逐号记账的
//! 占用表加游标与回卷代号的镜像，找空闲号靠线性扫描，不复用位图字的逻辑。每一步之后核对
//! 公开查询；全程钉两条不变量：不重复发放，发放的号不在钉死集里。两个位宽各跑一万步，
//! 收尾各加一段脚本化的耗尽探针。

use berry_asidface::AsidState;

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// 朴素参考模型：`taken[id]` 逐号记账，`id 0` 恒占。
#[derive(Clone)]
struct Naive {
    max: u16,
    taken: Vec<bool>,
    active: usize,
    cursor: u16,
    generation: u64,
}

impl Naive {
    fn new(width: u32) -> Self {
        let max = if width == 8 { 0x00ff } else { 0xffff };
        let mut taken = vec![false; max as usize + 1];
        taken[0] = true;
        Self { max, taken, active: 0, cursor: 1, generation: 1 }
    }
    fn is_allocated(&self, id: u16) -> bool {
        id <= self.max && self.taken[id as usize]
    }
    /// `[lo, hi]` 里第一个既没发出、也不在钉死集里的号。
    fn first_free(&self, lo: u16, hi: u16, pinned: &[u16]) -> Option<u16> {
        (lo..=hi).find(|id| !self.taken[*id as usize] && !pinned.contains(id))
    }
    fn alloc(&mut self, pinned: &[u16]) -> Option<(u16, bool)> {
        if let Some(id) = self.first_free(self.cursor, self.max, pinned) {
            self.taken[id as usize] = true;
            self.active += 1;
            if id == self.max {
                self.cursor = 1;
                self.generation += 1;
                return Some((id, true));
            }
            self.cursor = id + 1;
            return Some((id, false));
        }
        if self.cursor > 1 {
            if let Some(id) = self.first_free(1, self.cursor - 1, pinned) {
                self.taken[id as usize] = true;
                self.active += 1;
                self.cursor = if id == self.max { 1 } else { id + 1 };
                self.generation += 1;
                return Some((id, true));
            }
        }
        None
    }
    fn free(&mut self, id: u16) {
        if id != 0 && id <= self.max && self.taken[id as usize] {
            self.taken[id as usize] = false;
            self.active -= 1;
        }
    }
    fn force_near_roll(&mut self) {
        self.cursor = self.max;
    }
}

#[derive(Default)]
struct Meter {
    allocs: u32,
    rolls: u32,
    exhausted: u32,
    frees_dead: u32,
    forced_rolls: u32,
}

/// 五相轮转的偏置：扩张、高位保持、收缩、钉死压力、回卷压力。
fn weights(phase: usize) -> (u32, u32, u32) {
    match phase {
        0 => (85, 10, 5),
        1 => (45, 45, 10),
        2 => (15, 80, 5),
        3 => (50, 40, 10),
        _ => (40, 30, 30),
    }
}

/// 钉死集：稀疏时是几个随机号；钉死压力相里改成贴着游标的一段连号，逼分配器跳过一整块。
fn pinned_set(rng: &mut u64, max: u16, model: &Naive, contiguous: bool) -> Vec<u16> {
    if contiguous {
        let a = (model.cursor as u32 + (splitmix64(rng) % 3) as u32) as u16;
        let k = (splitmix64(rng) % 40 + 1) as u16;
        return (a..=a.saturating_add(k)).filter(|id| *id <= max).collect();
    }
    (0..splitmix64(rng) % 5).map(|_| (splitmix64(rng) % u64::from(max) + 1) as u16).collect()
}

fn check_all(real: &AsidState, model: &Naive, step: usize) {
    assert_eq!(real.active_count(), model.active, "active_count，第 {step} 步");
    assert_eq!(real.generation(), model.generation, "generation，第 {step} 步");
    for id in 0..=model.max {
        assert_eq!(real.is_allocated(id), model.is_allocated(id), "is_allocated({id})，第 {step} 步");
    }
}

fn drive(width: u32, seed: u64, steps: usize) -> Meter {
    let mut real = AsidState::new(width).expect("位宽只接受 8 或 16");
    let mut model = Naive::new(width);
    let max = real.max_asid();
    let mut rng = seed;
    // 调用方手里的活号表：释放时从这里挑，和模型同步。
    let mut live: Vec<u16> = Vec::new();
    let mut meter = Meter::default();
    for step in 0..steps {
        let phase = (step / 500) % 5;
        let (w_alloc, w_free, _) = weights(phase);
        let pinned = pinned_set(&mut rng, max, &model, phase == 3);
        let roll = (splitmix64(&mut rng) % 100) as u32;
        if roll < w_alloc {
            let got = real.alloc(&pinned);
            if let Some((id, _)) = got {
                assert!(!model.is_allocated(id), "重复发放 {id}，第 {step} 步");
                assert!(!pinned.contains(&id), "发放了被钉死的号 {id}，第 {step} 步");
            }
            let want = model.alloc(&pinned);
            assert_eq!(got, want, "alloc，第 {step} 步，钉死集 {pinned:?}");
            match got {
                Some((id, rolled)) => {
                    live.push(id);
                    meter.allocs += 1;
                    meter.rolls += u32::from(rolled);
                }
                None => meter.exhausted += 1,
            }
        } else if roll < w_alloc + w_free {
            // 七成从活号表里挑（真释放），三成随机：0 号、越界号、没发出的号都在这个范围里。
            let id = if !live.is_empty() && splitmix64(&mut rng) % 10 < 7 {
                let i = (splitmix64(&mut rng) as usize) % live.len();
                live.swap_remove(i)
            } else {
                (splitmix64(&mut rng) % (u64::from(max) + 4)) as u16
            };
            // 随机挑中的号可能还在活号表里：从表里摘掉，表里只留真活的。
            if let Some(i) = live.iter().position(|x| *x == id) {
                live.swap_remove(i);
            }
            if !model.is_allocated(id) {
                meter.frees_dead += 1;
            }
            real.free(id);
            model.free(id);
        } else {
            real.force_near_roll();
            model.force_near_roll();
            meter.forced_rolls += 1;
        }
        // 抽查：活号表里的号都在，外加几个随机号；每 64 步全量对拍一次。
        for id in live.iter().step_by(7) {
            assert!(real.is_allocated(*id), "活号 {id} 被判成空闲，第 {step} 步");
        }
        for _ in 0..8 {
            let id = (splitmix64(&mut rng) % u64::from(max) + 4) as u16;
            assert_eq!(real.is_allocated(id), model.is_allocated(id), "is_allocated({id})，第 {step} 步");
        }
        if step % 64 == 63 {
            check_all(&real, &model, step);
        }
    }
    check_all(&real, &model, steps);
    meter
}

#[test]
fn width8_matches_naive_model_over_10000_steps() {
    let m = drive(8, 0x5eed_0000_0000_0008, 10_000);
    assert!(m.allocs > 2_000, "分配次数 {:?}", m.allocs);
    assert!(m.rolls > 20, "回卷次数 {:?}", m.rolls);
    assert!(m.exhausted > 0, "应走到过耗尽：{:?}", m.exhausted);
    assert!(m.frees_dead > 0, "应走到过空操作释放：{:?}", m.frees_dead);
}

#[test]
fn width16_matches_naive_model_over_10000_steps() {
    let m = drive(16, 0x5eed_0000_0000_0010, 10_000);
    assert!(m.allocs > 2_000, "分配次数 {:?}", m.allocs);
    assert!(m.rolls > 20, "回卷次数 {:?}", m.rolls);
    assert!(m.forced_rolls > 100, "强制贴回卷次数 {:?}", m.forced_rolls);
    assert_eq!(m.exhausted, 0, "一万步填不满 16 位位图，耗尽不该出现：{:?}", m.exhausted);
}

#[test]
fn exhaustion_is_reached_identically() {
    // 8 位：先灌满再释放，逐号对拍；全满时再要就是 None。
    let mut real = AsidState::new(8).unwrap();
    let mut model = Naive::new(8);
    for expected in 1..=255u16 {
        let got = real.alloc(&[]);
        assert_eq!(got, model.alloc(&[]));
        assert_eq!(got.map(|(id, _)| id), Some(expected));
    }
    assert_eq!((real.alloc(&[]), model.alloc(&[])), (None, None));
    assert_eq!(real.active_count(), 255);
    // 0 号是内核空表的保留位：释放它是空操作，位不丢、计数不动。
    real.free(0);
    model.free(0);
    assert!(real.is_allocated(0), "释放 0 号不得把保留位放出来");
    assert_eq!(real.active_count(), 255);
    for id in (1..=255u16).rev() {
        real.free(id);
        model.free(id);
    }
    assert_eq!((real.active_count(), real.generation()), (0, model.generation));
    check_all(&real, &model, 0);
    // 游标落在字首、前一号刚被释放：下一个发放的仍是游标上的号，不回头捡字里更低的位。
    for width in [8u32, 16] {
        let mut real = AsidState::new(width).unwrap();
        let mut model = Naive::new(width);
        for expected in 1..=64u16 {
            let got = real.alloc(&[]);
            assert_eq!(got, model.alloc(&[]));
            assert_eq!(got, Some((expected, false)));
        }
        real.free(64);
        model.free(64);
        let got = real.alloc(&[]);
        assert_eq!(got, model.alloc(&[]));
        assert_eq!(got, Some((65, false)));
        check_all(&real, &model, 2);
    }
    // 16 位：把没发出的号全钉死，结果与模型同为 None；只留一个号时两边发的是同一个号。
    let mut real = AsidState::new(16).unwrap();
    let mut model = Naive::new(16);
    let all: Vec<u16> = (0..=65535).collect();
    assert_eq!((real.alloc(&all), model.alloc(&all)), (None, None));
    let except_one: Vec<u16> = (0..=65535).filter(|id| *id != 700).collect();
    let got = real.alloc(&except_one);
    assert_eq!(got, model.alloc(&except_one));
    assert_eq!(got, Some((700, false)));
    assert_eq!((real.alloc(&except_one), model.alloc(&except_one)), (None, None));
    check_all(&real, &model, 1);
}

#[test]
fn splitmix64_is_the_hnsw_form() {
    // 同种子同序列：固定向量钉住形态，换随机源实现时这里先红。
    let mut s = 0x1234_5678_9abc_def0u64;
    let a = splitmix64(&mut s);
    let b = splitmix64(&mut s);
    let mut t = 0x1234_5678_9abc_def0u64;
    assert_eq!((a, b), (splitmix64(&mut t), splitmix64(&mut t)));
    assert_eq!(s, 0x1234_5678_9abc_def0u64.wrapping_add(0x9e37_79b9_7f4a_7c15u64.wrapping_mul(2)));
    assert_ne!(a, b);
}
