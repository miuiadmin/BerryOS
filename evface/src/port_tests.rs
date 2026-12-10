//! berry-evface port 模块 host 钉板（W1-3）。
//!
//! 覆盖：包布局冻结、环形队列机械（先进先出、环绕、满拒、回滚律、槽句柄
//! 过期、作废空洞、队首空洞回收、清空）、绑定生命周期（重挂/冲突/表满/
//! 退役）、五条律逐条（单赢家、入环即定局、边沿合并、满队列背压、先看后
//! 取）、取消收敛、关闭清场、身份哈希，以及 Vec 参考模型的随机逐步对拍
//! （参考实现用 Vec 另写一遍同样的律，不调被测代码的合并与闩逻辑）。
//!
//! 断言话一律 ASCII：字面量里的新码点会红开机日志字形门（evface 不在
//! 扫描面内，这里只是同律先守住）。

use super::*;

const READABLE: u64 = crate::SIGNAL_READABLE;
const WRITABLE: u64 = crate::SIGNAL_WRITABLE;
const TERMINATED: u64 = crate::SIGNAL_TERMINATED;
const PEER_CLOSED: u64 = crate::SIGNAL_PEER_CLOSED;
const USER0: u64 = 1 << 40;

// ---- helpers ----

/// 确定性 xorshift64（零依赖、可复现；chanface ring 钉板同款）。
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        // SplitMix-style start: neighbouring seeds give unrelated streams,
        // and the state is never zero.
        let mut x = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        Rng((x ^ (x >> 31)) | 1)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
}

fn arm<const Q: usize, const B: usize>(
    port: &mut Port<Q, B>,
    obj: u64,
    key: u64,
    signals: u64,
    mode: WaitMode,
) -> BindingId {
    port.bind(obj, key, signals, mode).expect("arm must succeed").id()
}

fn drain<const Q: usize, const B: usize>(port: &mut Port<Q, B>) -> Vec<PortPacket> {
    let mut out = Vec::new();
    while let Some(p) = port.pop() {
        out.push(p);
    }
    out
}

fn keys<const Q: usize, const B: usize>(port: &mut Port<Q, B>) -> Vec<u64> {
    drain(port).into_iter().map(|p| p.key).collect()
}

fn user(payload: u64) -> PortPacket {
    PortPacket::user(0, payload)
}

fn once(key: u64, signals: u64) -> PortPacket {
    PortPacket { key, signals, kind: PACKET_KIND_SIGNAL_ONE, status: 0, payload: 0 }
}

fn edge(key: u64, signals: u64, status: i32, payload: u64) -> PortPacket {
    PortPacket { key, signals, kind: PACKET_KIND_SIGNAL_EDGE, status, payload }
}

// ---- packet layout and frozen values ----

#[test]
fn packet_layout_is_frozen() {
    assert_eq!(core::mem::size_of::<PortPacket>(), PORT_PACKET_SIZE);
    assert_eq!(PORT_PACKET_SIZE, 32);
    assert_eq!(core::mem::align_of::<PortPacket>(), 8);
    assert_eq!(offset_of!(PortPacket, key), 0);
    assert_eq!(offset_of!(PortPacket, signals), 8);
    assert_eq!(offset_of!(PortPacket, kind), 16);
    assert_eq!(offset_of!(PortPacket, status), 20);
    assert_eq!(offset_of!(PortPacket, payload), 24);
    // The empty placeholder is not a deliverable kind.
    assert_eq!(PortPacket::EMPTY.kind, 0);
    assert_eq!(
        PortPacket::user(7, 9),
        PortPacket { key: 7, signals: 0, kind: PACKET_KIND_USER, status: 0, payload: 9 }
    );
    // A negative status fits the i32 field verbatim (the dead-channel code shape).
    let mut p = PortPacket::user(1, 2);
    p.status = -52;
    assert_eq!(p.status, -52);
}

#[test]
fn kinds_and_modes_are_frozen() {
    assert_eq!(
        (PACKET_KIND_SIGNAL_ONE, PACKET_KIND_SIGNAL_EDGE, PACKET_KIND_USER, PACKET_KIND_INTERRUPT),
        (1, 2, 3, 4)
    );
    assert_eq!((WAIT_ASYNC_ONCE, WAIT_ASYNC_EDGE), (0, 1));
    assert_eq!(WaitMode::from_option(WAIT_ASYNC_ONCE), Some(WaitMode::Once));
    assert_eq!(WaitMode::from_option(WAIT_ASYNC_EDGE), Some(WaitMode::Edge));
    for bad in [2u32, 3, 0x8000_0000, u32::MAX] {
        assert_eq!(WaitMode::from_option(bad), None, "options {bad} must be rejected");
    }
    assert_eq!(WaitMode::Once.packet_kind(), PACKET_KIND_SIGNAL_ONE);
    assert_eq!(WaitMode::Edge.packet_kind(), PACKET_KIND_SIGNAL_EDGE);
    assert_eq!(PORT_QUEUE_DEPTH, 1024);
    assert!(PORT_QUEUE_DEPTH.is_power_of_two());
    assert_eq!(BINDING_GEN_MAX, u32::MAX - 1);
}

#[test]
fn binding_id_validity() {
    assert!(!BindingId::INVALID.is_valid());
    assert_eq!((BindingId::INVALID.slot(), BindingId::INVALID.gen()), (0, 0));
    let id = BindingId { slot: 3, gen: 1 };
    assert!(id.is_valid());
    assert_eq!((id.slot(), id.gen()), (3, 1));
    assert_ne!(id, BindingId { slot: 3, gen: 2 });
    assert_ne!(id, BindingId { slot: 4, gen: 1 });
    // The outcome carries the id through both arms.
    assert_eq!(BindOutcome::New(id).id(), id);
    assert_eq!(BindOutcome::Reused(id).id(), id);
}

// ---- ring queue: mechanics ----

#[test]
fn queue_fifo_and_wraparound_all_phases() {
    const CAP: usize = 4;
    for phase in 0..CAP {
        let mut q = PortQueue::<CAP>::new();
        let mut model: Vec<PortPacket> = Vec::new();
        // Land the head on `phase`.
        for i in 0..phase as u64 {
            q.push(user(i)).unwrap();
            model.push(user(i));
        }
        for _ in 0..phase {
            q.pop().unwrap();
            model.remove(0);
        }
        // Three rounds of fill, then drain across the wrap point.
        let mut n = 100u64;
        for _ in 0..3 {
            while q.push(user(n)).is_ok() {
                model.push(user(n));
                n += 1;
            }
            assert!(q.is_full());
            for _ in 0..(CAP - 1) {
                assert_eq!(q.front(), model.first(), "front at phase {phase}");
                assert_eq!(q.pop().map(|(p, _)| p), Some(model.remove(0)));
            }
            assert_eq!(q.len(), 1);
        }
        assert_eq!(q.pop().map(|(p, _)| p), Some(model.remove(0)));
        assert!(model.is_empty());
        assert!(q.is_empty());
        assert!(q.invariants_hold());
    }
}

#[test]
fn queue_full_rejects_without_touching_state() {
    let mut q = PortQueue::<2>::new();
    assert!(q.is_empty());
    assert!(!q.is_full());
    let a = q.push(user(1)).unwrap();
    let b = q.push(user(2)).unwrap();
    assert!(q.is_full());
    assert_eq!(q.len(), 2);
    assert_ne!(a, b);
    let before = q.clone();
    assert_eq!(q.push(user(3)), Err(QueueFull));
    assert_eq!(q.front(), before.front());
    assert_eq!(q.front_slot(), before.front_slot());
    assert_eq!(q.len(), 2);
    assert_eq!(q.pop().unwrap().0, user(1));
    assert_eq!(q.pop().unwrap().0, user(2));
    assert_eq!(q.pop(), None);
}

#[test]
fn queue_peek_then_pop_rollback_law() {
    let mut q = PortQueue::<4>::new();
    q.push(user(1)).unwrap();
    q.push(user(2)).unwrap();
    let seen = *q.front().unwrap();
    let slot = q.front_slot().unwrap();
    // A failed step between look and take: nothing moved.
    assert_eq!(*q.front().unwrap(), seen);
    assert_eq!(q.front_slot(), Some(slot));
    assert_eq!(q.len(), 2);
    assert_eq!(q.pop().unwrap().0, seen);
    assert_eq!(q.front().copied(), Some(user(2)));
    // Looking at an empty queue keeps it empty.
    while q.pop().is_some() {}
    assert!(q.front().is_none());
    assert!(q.front_slot().is_none());
    assert!(q.is_empty());
    assert_eq!(q.pop(), None);
    assert!(q.invariants_hold());
}

#[test]
fn queue_slot_handles_expire_and_never_alias() {
    let mut q = PortQueue::<1>::new();
    let a = q.push(user(1)).unwrap();
    let (p, a_dead) = q.pop().unwrap();
    assert_eq!(p, user(1));
    // The index is reused at once; the old handle must not follow it.
    let b = q.push(user(2)).unwrap();
    assert_eq!(a.index, b.index);
    assert_ne!(a, b);
    assert!(!q.holds(a_dead));
    assert!(q.get(a_dead).is_none());
    assert!(q.get_mut(a_dead).is_none());
    assert!(!q.void(a_dead));
    assert_eq!(q.front(), Some(&user(2)));
    assert_eq!(q.len(), 1);
    assert!(q.holds(b));
    assert_eq!(*q.get(b).unwrap(), user(2));
    q.get_mut(b).unwrap().payload = 99;
    assert_eq!(*q.get(b).unwrap(), PortPacket::user(0, 99));
    // A handle forged out of range is refused too.
    let forged = PortSlot { index: u32::MAX, seq: 1 };
    assert!(!q.holds(forged));
    assert!(!q.void(forged));
    assert!(q.get(forged).is_none());
}

#[test]
fn queue_void_leaves_hole_and_pop_skips_in_order() {
    let mut q = PortQueue::<8>::new();
    let slots: Vec<PortSlot> = (1..=5).map(|i| q.push(user(i)).unwrap()).collect();
    // Void head, middle and tail.
    assert!(q.void(slots[0]));
    assert!(q.void(slots[2]));
    assert!(q.void(slots[4]));
    assert_eq!(q.len(), 2);
    assert_eq!(q.holes(), 3);
    assert_eq!(q.front(), Some(&user(2)));
    assert_eq!(q.front_slot(), Some(slots[1]));
    // Voiding the same handle again is refused and changes nothing.
    assert!(!q.void(slots[2]));
    assert_eq!(q.holes(), 3);
    assert_eq!(q.pop().unwrap().0, user(2));
    assert_eq!(q.pop().unwrap().0, user(4));
    assert_eq!(q.pop(), None);
    assert_eq!(q.holes(), 0);
    assert!(q.is_empty());
    assert!(q.invariants_hold());
}

#[test]
fn queue_reclaims_leading_holes_when_full() {
    let mut q = PortQueue::<4>::new();
    let slots: Vec<PortSlot> = (1..=4).map(|i| q.push(user(i)).unwrap()).collect();
    assert!(q.is_full());
    assert_eq!(q.push(user(9)), Err(QueueFull));
    // The head is live and the holes sit behind it: still no room.
    assert!(q.void(slots[1]));
    assert!(q.void(slots[3]));
    assert_eq!(q.len(), 2);
    assert_eq!(q.push(user(9)), Err(QueueFull));
    assert_eq!(q.front(), Some(&user(1)));
    // Void the head: the next push reclaims the leading hole run first.
    assert!(q.void(slots[0]));
    let s = q.push(user(9)).unwrap();
    assert!(q.holds(s));
    assert_eq!(q.len(), 2);
    assert_eq!(q.pop().unwrap().0, user(3));
    assert_eq!(q.pop().unwrap().0, user(9));
    assert_eq!(q.pop(), None);
    assert_eq!(q.holes(), 0);
}

#[test]
fn queue_all_holes_is_both_empty_and_full_until_reclaimed() {
    let mut q = PortQueue::<2>::new();
    let a = q.push(user(1)).unwrap();
    let b = q.push(user(2)).unwrap();
    assert!(q.void(a));
    assert!(q.void(b));
    assert!(q.is_empty());
    assert!(q.is_full());
    assert!(q.front().is_none());
    // A push reclaims the whole leading hole run.
    let c = q.push(user(3)).unwrap();
    assert_eq!(q.len(), 1);
    assert_eq!(q.holes(), 0);
    assert!(!q.is_full());
    assert_eq!(q.pop().unwrap(), (user(3), c));
}

#[test]
fn queue_clear_discards_and_expires_every_handle() {
    let mut q = PortQueue::<4>::new();
    let s: Vec<PortSlot> = (1..=3).map(|i| q.push(user(i)).unwrap()).collect();
    assert!(q.void(s[1]));
    assert_eq!(q.clear(), 2);
    assert!(q.is_empty());
    assert_eq!(q.holes(), 0);
    assert!(!q.is_full());
    for h in &s {
        assert!(!q.holds(*h));
        assert!(q.get(*h).is_none());
        assert!(q.get_mut(*h).is_none());
        assert!(!q.void(*h));
    }
    assert!(q.front().is_none());
    assert!(q.front_slot().is_none());
    // Same physical index, new generation: the old handle stays expired.
    let n = q.push(user(7)).unwrap();
    assert_eq!(n.index, s[0].index);
    assert!(!q.holds(s[0]));
    assert!(q.holds(n));
    assert_eq!(q.slot_at(n.index), Some(n));
    assert_eq!(q.clear(), 1);
    assert_eq!(q.clear(), 0);
}

#[test]
fn queue_capacity_one_round_trips() {
    let mut q = PortQueue::<1>::new();
    assert!(q.is_empty());
    for i in 0..10u64 {
        assert_eq!(q.push(user(i)).unwrap().index, 0);
        assert!(q.is_full());
        assert_eq!(q.push(user(i)), Err(QueueFull));
        assert_eq!(q.pop().unwrap().0, user(i));
        assert!(q.is_empty());
    }
    // Void, then refill the same slot.
    let s = q.push(user(1)).unwrap();
    assert!(q.void(s));
    assert!(q.is_empty() && q.is_full());
    assert_eq!(q.pop(), None);
    assert!(q.is_empty());
    assert!(q.push(user(2)).is_ok());
    assert!(q.invariants_hold());
}

#[test]
fn default_queue_capacity_is_the_design_limit() {
    let mut q = PortQueue::<PORT_QUEUE_DEPTH>::new();
    assert_eq!(q.capacity(), 1024);
    assert_eq!(PortQueue::<PORT_QUEUE_DEPTH>::CAPACITY, 1024);
    for i in 0..PORT_QUEUE_DEPTH as u64 {
        assert!(q.push(user(i)).is_ok());
    }
    assert_eq!(q.push(user(2048)), Err(QueueFull));
    assert_eq!(q.len(), 1024);
    assert_eq!(q.pop().unwrap().0, user(0));
    assert!(q.push(user(2048)).is_ok());
    assert!(q.is_full());
    assert_eq!(q.front(), Some(&user(1)));
}

/// Vec 参考模型：`None` 是作废留下的空洞。
#[derive(Default)]
struct RingModel {
    slots: Vec<Option<(u32, PortPacket)>>,
    next_uid: u32,
}

impl RingModel {
    /// 入队的 Vec 写法：物理占满时先把队首连续的空洞删掉。
    fn push(&mut self, packet: PortPacket, cap: usize) -> Option<u32> {
        if self.slots.len() == cap {
            while self.slots.first() == Some(&None) {
                self.slots.remove(0);
            }
        }
        if self.slots.len() == cap {
            return None;
        }
        let uid = self.next_uid;
        self.next_uid += 1;
        self.slots.push(Some((uid, packet)));
        Some(uid)
    }

    fn pop(&mut self) -> Option<(u32, PortPacket)> {
        loop {
            self.slots.first().copied()?; // empty ring: nothing to pop
            if let Some(live) = self.slots.remove(0) {
                return Some(live);
            }
        }
    }

    fn front(&self) -> Option<&PortPacket> {
        self.slots.iter().flatten().map(|(_, p)| p).next()
    }

    fn live(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    fn position(&self, uid: u32) -> Option<usize> {
        self.slots.iter().position(|x| matches!(x, Some((u, _)) if *u == uid))
    }
}

#[test]
fn queue_random_parity_lcg() {
    const CAP: usize = 8;
    let mut q = PortQueue::<CAP>::new();
    let mut m = RingModel::default();
    let mut rng = Rng::new(0x5EED_1234);
    let mut live: Vec<(u32, PortSlot)> = Vec::new(); // uid → handle, packet still queued
    let mut dead: Vec<PortSlot> = Vec::new(); // handles known to be expired
    let mut counter = 0u64;
    for step in 0..4000u64 {
        match rng.below(100) {
            0..=39 => {
                counter += 1;
                let packet = PortPacket {
                    key: counter,
                    signals: step,
                    kind: PACKET_KIND_USER,
                    status: 0,
                    payload: rng.next_u64(),
                };
                match (q.push(packet), m.push(packet, CAP)) {
                    (Ok(slot), Some(uid)) => live.push((uid, slot)),
                    (Err(QueueFull), None) => {}
                    (got, want) => panic!("push mismatch at step {step}: got {got:?} want {want:?}"),
                }
            }
            40..=69 => match (q.pop(), m.pop()) {
                (Some((p, slot)), Some((uid, want))) => {
                    assert_eq!(p, want, "pop content at step {step}");
                    live.retain(|(u, _)| *u != uid);
                    dead.push(slot);
                }
                (None, None) => {}
                (got, want) => panic!("pop mismatch at step {step}: got {got:?} want {want:?}"),
            },
            70..=84 => {
                if !live.is_empty() {
                    let i = rng.below(live.len() as u64) as usize;
                    let (uid, slot) = live.remove(i);
                    let pos = m.position(uid).unwrap();
                    m.slots[pos] = None;
                    assert!(q.void(slot), "void of a live handle at step {step}");
                    assert!(!q.void(slot), "second void of the same handle at step {step}");
                    dead.push(slot);
                }
            }
            85..=94 => {
                if let Some(&(uid, slot)) = live.first() {
                    let extra = rng.next_u64();
                    let pos = m.position(uid).unwrap();
                    m.slots[pos].as_mut().unwrap().1.signals ^= extra;
                    q.get_mut(slot).unwrap().signals ^= extra;
                }
            }
            95..=97 => {
                for &d in &dead {
                    assert!(!q.holds(d), "expired handle holds at step {step}");
                    assert!(q.get(d).is_none());
                    assert!(q.get_mut(d).is_none());
                    assert!(!q.void(d));
                }
            }
            _ => {
                let n = m.live();
                assert_eq!(q.clear(), n, "clear count at step {step}");
                for (_, slot) in live.drain(..) {
                    dead.push(slot);
                }
                m.slots.clear();
            }
        }
        assert_eq!(q.len(), m.live(), "len at step {step}");
        assert_eq!(q.front(), m.front(), "front at step {step}");
        // The front handle is the handle of the model's first live packet.
        let want_front = m
            .slots
            .iter()
            .flatten()
            .next()
            .and_then(|(uid, _)| live.iter().find(|(u, _)| u == uid))
            .map(|(_, slot)| *slot);
        assert_eq!(q.front_slot(), want_front, "front slot at step {step}");
        assert!(q.invariants_hold());
    }
}

// ---- port: binding lifecycle ----

#[test]
fn bind_new_reuse_and_conflict() {
    let mut p = Port::<8, 4>::new();
    assert_eq!(p.bindings_len(), 0);
    let a = match p.bind(0x1000, 7, READABLE, WaitMode::Once) {
        Ok(BindOutcome::New(id)) => id,
        other => panic!("first bind must be new, got {other:?}"),
    };
    assert!(p.is_live(a));
    assert_eq!(p.find(0x1000, 7), Some(a));
    // Same identity, same mode: re-armed in place, id unchanged.
    assert_eq!(p.bind(0x1000, 7, WRITABLE, WaitMode::Once), Ok(BindOutcome::Reused(a)));
    assert_eq!(p.bindings_len(), 1);
    let info = p.live_bindings().find(|i| i.id == a).expect("binding a is live");
    assert_eq!(info.signals, WRITABLE);
    // Same identity, other mode: refused, nothing changed.
    assert_eq!(p.bind(0x1000, 7, READABLE, WaitMode::Edge), Err(BindError::ModeConflict));
    let info = p.live_bindings().find(|i| i.id == a).expect("binding a is live");
    assert_eq!((info.signals, info.mode), (WRITABLE, WaitMode::Once));
    // Same key on another object, other key on the same object: both new.
    let b = arm(&mut p, 0x2000, 7, READABLE, WaitMode::Edge);
    let c = arm(&mut p, 0x1000, 8, TERMINATED, WaitMode::Edge);
    assert_ne!(a, b);
    assert_ne!(a, c);
    assert_ne!(b, c);
    assert_eq!(p.bindings_len(), 3);
    assert_eq!(p.find(0x2000, 7), Some(b));
    assert_eq!(p.find(0x1000, 8), Some(c));
    assert_eq!(p.find(0x1000, 9), None);
    assert!(p.audit().is_ok());
    // An edge binding re-armed in place keeps its id as well.
    assert_eq!(p.bind(0x2000, 7, READABLE | USER0, WaitMode::Edge), Ok(BindOutcome::Reused(b)));
    assert_eq!(p.bindings_len(), 3);
}

#[test]
fn bind_rejects_invalid_and_closed() {
    let mut p = Port::<4, 2>::new();
    assert_eq!(p.bind(0, 1, READABLE, WaitMode::Once), Err(BindError::Invalid));
    assert_eq!(p.bind(0x1000, 1, 0, WaitMode::Edge), Err(BindError::Invalid));
    assert_eq!(p.bind(0, 1, 0, WaitMode::Once), Err(BindError::Invalid));
    assert_eq!(p.bindings_len(), 0);
    assert!(p.audit().is_ok());
    p.close();
    // Closed outranks invalid.
    assert_eq!(p.bind(0x1000, 1, READABLE, WaitMode::Once), Err(BindError::Closed));
    assert_eq!(p.bind(0, 1, 0, WaitMode::Once), Err(BindError::Closed));
}

#[test]
fn binding_table_exhausts_then_frees() {
    let mut p = Port::<8, 2>::new();
    let a = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Once);
    let b = arm(&mut p, 0x2000, 2, READABLE, WaitMode::Once);
    assert_eq!(p.bind(0x3000, 3, READABLE, WaitMode::Once), Err(BindError::NoFreeBinding));
    // A re-arm of an existing identity needs no slot.
    assert_eq!(p.bind(0x1000, 1, WRITABLE, WaitMode::Once), Ok(BindOutcome::Reused(a)));
    assert_eq!(p.cancel(b), CancelOutcome::Cancelled);
    let c = arm(&mut p, 0x3000, 3, READABLE, WaitMode::Once);
    assert_eq!(c.slot(), b.slot(), "the freed slot is reused");
    assert_eq!(c.gen(), b.gen() + 1, "with a fresh generation");
    assert_eq!(p.bindings_len(), 2);
    // The old id on the reused slot is dead.
    assert_eq!(p.fire(b, Trigger::new(READABLE)), FireOutcome::Stale);
    assert_eq!(p.fire(c, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.front().map(|x| x.key), Some(3));
    assert!(p.audit().is_ok());
}

#[test]
fn generation_exhaustion_retires_the_slot() {
    let mut p = Port::<4, 1>::new();
    let a = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Once);
    // Fast-forward the generation to the last issuable one (test-only reach).
    let id = BindingId { slot: a.slot(), gen: BINDING_GEN_MAX };
    p.bindings[a.slot() as usize].gen = BINDING_GEN_MAX;
    assert!(p.is_live(id));
    assert_eq!(p.cancel(id), CancelOutcome::Cancelled);
    // The exhausted slot is retired: the table stays full for new bindings.
    assert_eq!(p.bind(0x2000, 2, READABLE, WaitMode::Once), Err(BindError::NoFreeBinding));
    assert_eq!(p.bindings_len(), 0);
    assert_eq!(p.retired_count, 1);
    // Nothing aliases the retired generation, including the value past it.
    assert_eq!(p.fire(id, Trigger::new(READABLE)), FireOutcome::Stale);
    let past = BindingId { slot: a.slot(), gen: BINDING_GEN_MAX + 1 };
    assert_eq!(p.fire(past, Trigger::new(READABLE)), FireOutcome::Stale);
    assert_eq!(p.cancel(past), CancelOutcome::NotFound);
    assert!(p.front().is_none());
    assert!(p.audit().is_ok());
}

// ---- port: law 1 (single winner) and law 2 (in the ring, settled) ----

#[test]
fn once_delivery_is_single_shot() {
    let mut p = Port::<8, 4>::new();
    let id = arm(&mut p, 0x1000, 42, READABLE, WaitMode::Once);
    let trig = Trigger::with(READABLE | USER0, 0, 7);
    assert_eq!(p.fire(id, trig), FireOutcome::Delivered);
    // Packet fields: caller key, the full observed mask, the once kind, the diagnostics.
    let want = PortPacket {
        key: 42,
        signals: READABLE | USER0,
        kind: PACKET_KIND_SIGNAL_ONE,
        status: 0,
        payload: 7,
    };
    assert_eq!(p.front(), Some(&want));
    assert_eq!((p.queue_len(), p.latched_len()), (1, 0));
    // The binding is spent the moment its packet is in the ring.
    assert!(!p.is_live(id));
    assert_eq!(p.bindings_len(), 0);
    assert_eq!(p.find(0x1000, 42), None);
    assert_eq!(p.fire(id, trig), FireOutcome::Stale);
    assert_eq!(p.cancel(id), CancelOutcome::NotFound);
    // Peeking changes nothing; taking hands out the same packet.
    assert_eq!(p.front().map(|x| x.payload), Some(7));
    assert_eq!(p.front().map(|x| x.payload), Some(7));
    assert_eq!(p.pop(), Some(want));
    assert_eq!(p.pop(), None);
    assert_eq!(p.front(), None);
    let s = p.stats();
    assert_eq!((s.fired, s.popped, s.merged, s.latched, s.voided), (1, 1, 0, 0, 0));
    // The same identity arms again as a new binding.
    let again = arm(&mut p, 0x1000, 42, READABLE, WaitMode::Once);
    assert_ne!(again, id);
    assert_eq!(p.fire(again, Trigger::with(READABLE, -52, 8)), FireOutcome::Delivered);
    assert_eq!(p.pop().map(|x| x.status), Some(-52));
}

#[test]
fn once_fire_wins_cancel_loses() {
    let mut p = Port::<4, 2>::new();
    let a = arm(&mut p, 0x1000, 11, READABLE, WaitMode::Once);
    assert_eq!(p.fire(a, Trigger::new(READABLE)), FireOutcome::Delivered);
    // The packet is in the ring: it belongs to the harvester now.
    assert_eq!(p.cancel(a), CancelOutcome::NotFound);
    assert_eq!(p.cancel_key(0x1000, 11), CancelOutcome::NotFound);
    assert_eq!(p.queue_len(), 1);
    assert_eq!(p.pop(), Some(once(11, READABLE)));
    assert_eq!(p.pop(), None);
    assert_eq!(p.stats().voided, 0);
}

#[test]
fn once_cancel_wins_fire_loses() {
    let mut p = Port::<4, 2>::new();
    let a = arm(&mut p, 0x1000, 11, READABLE, WaitMode::Once);
    assert_eq!(p.cancel(a), CancelOutcome::Cancelled);
    // A delivery that loaded the id before the cancel loses.
    assert_eq!(p.fire(a, Trigger::new(READABLE)), FireOutcome::Stale);
    assert_eq!(p.cancel(a), CancelOutcome::NotFound);
    assert!(p.front().is_none());
    assert_eq!(p.bindings_len(), 0);
    assert_eq!(p.stats().fired, 0);
    // The same identity arms again as a fresh binding.
    let b = arm(&mut p, 0x1000, 11, READABLE, WaitMode::Once);
    assert_ne!(a, b);
    assert_eq!(p.fire(b, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.pop(), Some(once(11, READABLE)));
}

#[test]
fn stale_id_never_aliases_the_rearmed_slot() {
    // One slot: every re-arm lands on it.
    let mut p = Port::<8, 1>::new();
    let a1 = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Once);
    assert_eq!(p.cancel(a1), CancelOutcome::Cancelled);
    let a2 = arm(&mut p, 0x2000, 2, READABLE, WaitMode::Once);
    assert_eq!(a1.slot(), a2.slot());
    assert_ne!(a1, a2);
    assert_eq!(p.fire(a1, Trigger::new(READABLE)), FireOutcome::Stale);
    assert!(p.front().is_none());
    assert!(p.is_live(a2));
    assert_eq!(p.fire(a2, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.front().map(|x| x.key), Some(2));
    // And a cancel that loaded the old id loses as well.
    assert_eq!(p.cancel(a1), CancelOutcome::NotFound);
    assert_eq!(p.queue_len(), 1);
    // The consumed slot is reused by a third arm; the second id is dead.
    let a3 = arm(&mut p, 0x3000, 3, READABLE, WaitMode::Edge);
    assert_eq!(p.fire(a2, Trigger::new(READABLE)), FireOutcome::Stale);
    assert_eq!(p.fire(a3, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(keys(&mut p), vec![2, 3]);
    assert!(p.audit().is_ok());
}

#[test]
fn garbage_ids_never_panic() {
    let mut p = Port::<4, 4>::new();
    let a = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Edge);
    assert_eq!(p.fire(a, Trigger::new(READABLE)), FireOutcome::Delivered);
    let before = p.stats();
    for raw in [
        BindingId::INVALID,
        BindingId { slot: 0, gen: 2 },
        BindingId { slot: 1, gen: 0 },
        BindingId { slot: 4, gen: 1 },
        BindingId { slot: u32::MAX, gen: 7 },
        BindingId { slot: u32::MAX - 1, gen: u32::MAX },
        BindingId { slot: 1, gen: BINDING_GEN_MAX },
    ] {
        assert!(!raw.is_valid() || !p.is_live(raw));
        assert_eq!(p.fire(raw, Trigger::new(READABLE)), FireOutcome::Stale, "{raw:?}");
        assert_eq!(p.cancel(raw), CancelOutcome::NotFound, "{raw:?}");
    }
    assert_eq!(p.stats(), before);
    assert_eq!(p.queue_len(), 1);
    assert!(p.is_live(a));
    assert!(p.audit().is_ok());
}

// ---- port: law 3 (edge merge) and cancel convergence ----

#[test]
fn edge_binding_merges_until_popped() {
    let mut p = Port::<8, 2>::new();
    let e = arm(&mut p, 0x1000, 5, READABLE | PEER_CLOSED | USER0, WaitMode::Edge);
    assert_eq!(p.fire(e, Trigger::with(READABLE, 0, 10)), FireOutcome::Delivered);
    let first = edge(5, READABLE, 0, 10);
    assert_eq!(p.front(), Some(&first));
    assert!(p.is_live(e));
    // Another edge before the harvester came: merged, still one packet.
    assert_eq!(p.fire(e, Trigger::with(PEER_CLOSED, -37, 20)), FireOutcome::Merged);
    assert_eq!(p.front(), Some(&edge(5, READABLE | PEER_CLOSED, -37, 20)));
    assert_eq!(p.queue_len(), 1);
    // A benign later edge does not wipe the sticky error, but brings its payload.
    assert_eq!(p.fire(e, Trigger::with(READABLE, 0, 30)), FireOutcome::Merged);
    assert_eq!(p.front(), Some(&edge(5, READABLE | PEER_CLOSED, -37, 30)));
    // ... and a later error never overwrites the error already in the packet.
    assert_eq!(p.fire(e, Trigger::with(PEER_CLOSED, -52, 40)), FireOutcome::Merged);
    assert_eq!(p.front(), Some(&edge(5, READABLE | PEER_CLOSED, -37, 40)));
    let s = p.stats();
    assert_eq!((s.merged, s.fired), (3, 1));
    // Harvest: the binding stays armed and loses its in-flight packet.
    assert_eq!(p.pop(), Some(edge(5, READABLE | PEER_CLOSED, -37, 40)));
    assert!(p.is_live(e));
    let info = p.live_bindings().next().expect("edge binding survives the harvest");
    assert_eq!((info.id, info.queued, info.latched), (e, false, false));
    assert_eq!(p.pop(), None);
    // The next edge is a fresh packet, not a merge into a harvested one.
    assert_eq!(p.fire(e, Trigger::with(USER0, -52, 40)), FireOutcome::Delivered);
    assert_eq!(p.front(), Some(&edge(5, USER0, -52, 40)));
    assert_eq!(p.stats().fired, 2);
    // An error arriving after a benign packet does stick.
    assert_eq!(p.fire(e, Trigger::with(READABLE, -9, 50)), FireOutcome::Merged);
    assert_eq!(p.pop(), Some(edge(5, USER0 | READABLE, -52, 50)));
}

#[test]
fn edge_cancel_voids_the_queued_packet() {
    let mut p = Port::<8, 4>::new();
    let e = arm(&mut p, 0x1000, 5, READABLE, WaitMode::Edge);
    let o = arm(&mut p, 0x2000, 6, READABLE, WaitMode::Once);
    assert_eq!(p.fire(e, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(o, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.queue_len(), 2);
    assert_eq!(p.cancel(e), CancelOutcome::Cancelled);
    // Cancel convergence: the voided edge packet never shows up.
    assert_eq!(p.queue_len(), 1);
    assert_eq!(p.front().map(|x| x.key), Some(6));
    assert_eq!(keys(&mut p), vec![6]);
    assert_eq!(p.pop(), None);
    assert_eq!(p.stats().voided, 1);
    // A fresh edge binding on the same identity works from scratch.
    let e2 = arm(&mut p, 0x1000, 5, READABLE, WaitMode::Edge);
    assert_ne!(e, e2);
    assert_eq!(p.fire(e2, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.pop(), Some(edge(5, READABLE, 0, 0)));
    assert!(p.audit().is_ok());
}

#[test]
fn edge_cancel_at_a_full_ring_lets_a_latched_packet_in() {
    // Ring full, one edge packet in it, one latched behind. Cancelling the
    // edge binding voids the head; the latched packet takes the place.
    let mut p = Port::<2, 4>::new();
    let e = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Edge);
    let mid = arm(&mut p, 0x2000, 2, READABLE, WaitMode::Once);
    let late = arm(&mut p, 0x3000, 3, READABLE, WaitMode::Once);
    assert_eq!(p.fire(e, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(mid, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(late, Trigger::new(READABLE)), FireOutcome::Latched);
    assert_eq!(p.cancel(e), CancelOutcome::Cancelled);
    assert_eq!(p.latched_len(), 0);
    assert_eq!(keys(&mut p), vec![2, 3]);
    assert!(!p.is_live(late));
    let s = p.stats();
    assert_eq!((s.fired, s.latched, s.voided, s.popped), (3, 1, 1, 2));
}

#[test]
fn cancel_by_key() {
    let mut p = Port::<2, 4>::new();
    let a = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Edge);
    assert_eq!(p.cancel_key(0x1000, 1), CancelOutcome::Cancelled);
    assert_eq!(p.cancel_key(0x1000, 1), CancelOutcome::NotFound);
    assert_eq!(p.cancel_key(0x1000, 2), CancelOutcome::NotFound);
    assert_eq!(p.cancel_key(0x2000, 1), CancelOutcome::NotFound);
    assert!(!p.is_live(a));
    assert_eq!(p.bindings_len(), 0);
    // By key catches a latched once binding just like by id.
    let b = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Once);
    let c = arm(&mut p, 0x2000, 2, READABLE, WaitMode::Once);
    let d = arm(&mut p, 0x3000, 3, READABLE, WaitMode::Once);
    assert_eq!(p.fire(b, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(c, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(d, Trigger::new(READABLE)), FireOutcome::Latched);
    assert_eq!(p.cancel_key(0x3000, 3), CancelOutcome::Cancelled);
    assert_eq!(p.latched_len(), 0);
    assert_eq!(keys(&mut p), vec![1, 2]);
    p.close();
    assert_eq!(p.cancel_key(0x1000, 1), CancelOutcome::Closed);
}

#[test]
fn rearm_changes_the_interest_in_place() {
    let mut p = Port::<4, 2>::new();
    let a = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Once);
    assert_eq!(p.fire(a, Trigger::new(WRITABLE)), FireOutcome::NoHit);
    assert_eq!(p.bind(0x1000, 1, WRITABLE, WaitMode::Once), Ok(BindOutcome::Reused(a)));
    assert_eq!(p.fire(a, Trigger::new(READABLE)), FireOutcome::NoHit);
    assert_eq!(p.fire(a, Trigger::new(WRITABLE)), FireOutcome::Delivered);
    assert_eq!(p.pop(), Some(once(1, WRITABLE)));
    // An edge binding re-armed while its packet sits in the ring keeps the packet.
    let e = arm(&mut p, 0x2000, 2, READABLE, WaitMode::Edge);
    assert_eq!(p.fire(e, Trigger::with(READABLE, 0, 1)), FireOutcome::Delivered);
    assert_eq!(p.bind(0x2000, 2, WRITABLE, WaitMode::Edge), Ok(BindOutcome::Reused(e)));
    assert_eq!(p.fire(e, Trigger::new(READABLE)), FireOutcome::NoHit);
    assert_eq!(p.fire(e, Trigger::with(WRITABLE, 0, 2)), FireOutcome::Merged);
    assert_eq!(p.pop(), Some(edge(2, READABLE | WRITABLE, 0, 2)));
}

// ---- port: law 4 (full-queue backpressure) ----

#[test]
fn backpressure_latches_then_flushes_in_order() {
    let mut p = Port::<4, 8>::new();
    let ids: Vec<BindingId> = (0..5u64).map(|i| arm(&mut p, 0x1000 + i, 10 + i, READABLE | WRITABLE, WaitMode::Once)).collect();
    for &id in &ids[..4] {
        assert_eq!(p.fire(id, Trigger::new(READABLE)), FireOutcome::Delivered);
    }
    assert_eq!(p.queue_len(), 4);
    // Ring full: the fifth trigger latches on its own binding, nothing is lost.
    let fifth = ids[4];
    assert_eq!(p.fire(fifth, Trigger::with(READABLE, -52, 5)), FireOutcome::Latched);
    assert_eq!(p.queue_len(), 4);
    assert_eq!(p.latched_len(), 1);
    assert_eq!(p.front().map(|x| x.key), Some(10));
    assert!(p.is_live(fifth));
    // While latched, another trigger merges into it instead of taking a second latch.
    assert_eq!(p.fire(fifth, Trigger::with(WRITABLE, 0, 6)), FireOutcome::Merged);
    assert_eq!(p.latched_len(), 1);
    // One harvest frees one place: the latched packet flows in behind the older three.
    assert_eq!(p.pop().map(|x| x.key), Some(10));
    assert_eq!(p.queue_len(), 4);
    assert_eq!(p.front().map(|x| x.key), Some(11));
    assert_eq!(p.latched_len(), 0);
    // In the ring: the binding is spent, so a cancel loses and a fire is stale.
    assert!(!p.is_live(fifth));
    assert_eq!(p.cancel(fifth), CancelOutcome::NotFound);
    assert_eq!(p.fire(fifth, Trigger::new(READABLE)), FireOutcome::Stale);
    let rest = drain(&mut p);
    let rest_keys: Vec<u64> = rest.iter().map(|x| x.key).collect();
    assert_eq!(rest_keys, vec![11, 12, 13, 14]);
    let want = PortPacket { key: 14, signals: READABLE | WRITABLE, kind: PACKET_KIND_SIGNAL_ONE, status: -52, payload: 6 };
    assert_eq!(rest.last(), Some(&want));
    assert_eq!(p.pop(), None);
    let s = p.stats();
    assert_eq!((s.fired, s.latched, s.merged, s.popped, s.voided), (5, 1, 1, 5, 0));
}

#[test]
fn latched_once_cancel_wins() {
    let mut p = Port::<2, 4>::new();
    let ids: Vec<BindingId> = (0..3u64).map(|i| arm(&mut p, 0x1000 + i, i, READABLE, WaitMode::Once)).collect();
    assert_eq!(p.fire(ids[0], Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(ids[1], Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(ids[2], Trigger::new(READABLE)), FireOutcome::Latched);
    // Not in the ring yet: the cancel catches it.
    assert_eq!(p.cancel(ids[2]), CancelOutcome::Cancelled);
    assert_eq!(p.latched_len(), 0);
    assert_eq!(p.fire(ids[2], Trigger::new(READABLE)), FireOutcome::Stale);
    // The stale latch entry is skipped on refill: only two packets ever come out.
    assert_eq!(keys(&mut p), vec![0, 1]);
    assert_eq!(p.pop(), None);
    let s = p.stats();
    assert_eq!((s.fired, s.latched, s.latched_dropped, s.popped), (2, 1, 1, 2));
}

#[test]
fn backpressure_keeps_one_global_order() {
    // The ring fills, every further trigger latches; a brand-new trigger can
    // never jump over a latched one.
    let mut p = Port::<4, 16>::new();
    let ids: Vec<BindingId> = (0..9u64).map(|i| arm(&mut p, 0x1000 + i, i, READABLE, WaitMode::Once)).collect();
    for (i, &id) in ids.iter().enumerate() {
        let want = if i < 4 { FireOutcome::Delivered } else { FireOutcome::Latched };
        assert_eq!(p.fire(id, Trigger::new(READABLE)), want, "trigger {i}");
    }
    assert_eq!((p.queue_len(), p.latched_len()), (4, 5));
    // Harvest two: two latched packets flow in behind the older ones.
    assert_eq!(p.pop().map(|x| x.key), Some(0));
    assert_eq!(p.pop().map(|x| x.key), Some(1));
    assert_eq!((p.queue_len(), p.latched_len()), (4, 3));
    let late = arm(&mut p, 0x9999, 100, READABLE, WaitMode::Once);
    assert_eq!(p.fire(late, Trigger::new(READABLE)), FireOutcome::Latched);
    assert_eq!(keys(&mut p), vec![2, 3, 4, 5, 6, 7, 8, 100]);
    assert_eq!(p.pop(), None);
    assert_eq!(p.bindings_len(), 0);
    let s = p.stats();
    assert_eq!((s.fired, s.latched, s.popped), (10, 6, 10));
}

#[test]
fn edge_latched_merges_then_owns_its_flushed_packet() {
    let mut p = Port::<2, 4>::new();
    let o1 = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Once);
    let o2 = arm(&mut p, 0x2000, 2, READABLE, WaitMode::Once);
    let e = arm(&mut p, 0x3000, 3, READABLE | USER0 | TERMINATED, WaitMode::Edge);
    assert_eq!(p.fire(o1, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(o2, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(e, Trigger::with(READABLE, 0, 1)), FireOutcome::Latched);
    assert_eq!(p.fire(e, Trigger::with(USER0, -9, 2)), FireOutcome::Merged);
    // Flush: the edge binding must now own the packet that entered the ring.
    assert_eq!(p.pop().map(|x| x.key), Some(1));
    assert_eq!(p.latched_len(), 0);
    assert_eq!(p.queue_len(), 2);
    let info = p.live_bindings().find(|i| i.id == e).expect("edge binding is live");
    assert_eq!((info.queued, info.latched), (true, false));
    assert_eq!(p.front().map(|x| x.key), Some(2));
    // So a further edge merges into the ring copy.
    assert_eq!(p.fire(e, Trigger::with(TERMINATED, 0, 3)), FireOutcome::Merged);
    assert_eq!(p.pop().map(|x| x.key), Some(2));
    assert_eq!(p.pop(), Some(edge(3, READABLE | USER0 | TERMINATED, -9, 3)));
    assert_eq!(p.pop(), None);
    // After the harvest the edge binding is still armed with no packet.
    assert_eq!(p.fire(e, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert!(p.audit().is_ok());
}

#[test]
fn stale_inflight_handle_falls_back_to_a_new_packet() {
    let mut p = Port::<8, 2>::new();
    let e = arm(&mut p, 0x1000, 5, READABLE, WaitMode::Edge);
    assert_eq!(p.fire(e, Trigger::new(READABLE)), FireOutcome::Delivered);
    // Simulate a bookkeeping bug: the binding remembers a handle that no
    // longer matches the ring slot. The state machine must not write through
    // it; it delivers a fresh packet instead and stays self-consistent.
    let stale = PortSlot { index: 0, seq: p.queue.seq[0] + 1 };
    p.bindings[e.slot() as usize].inflight = Some(stale);
    assert_eq!(p.fire(e, Trigger::with(READABLE, 0, 1)), FireOutcome::Delivered);
    assert_eq!(p.queue_len(), 2);
    assert_eq!(p.pop(), Some(edge(5, READABLE, 0, 0)));
    assert_eq!(p.pop(), Some(edge(5, READABLE, 0, 1)));
    assert_eq!(p.pop(), None);
    assert!(p.audit().is_ok());
}

#[test]
fn inject_user_packet_and_refuse_when_full() {
    let mut p = Port::<2, 2>::new();
    assert_eq!(p.inject(7, 0xDEAD), Ok(()));
    assert_eq!(p.front(), Some(&PortPacket::user(7, 0xDEAD)));
    // The same key twice gives two packets: user packets never merge.
    assert_eq!(p.inject(7, 1), Ok(()));
    assert_eq!(p.inject(8, 2), Err(InjectError::Full));
    assert_eq!(p.queue_len(), 2);
    // A latched binding outranks injection: latched packets are older.
    let a = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Once);
    assert_eq!(p.fire(a, Trigger::new(READABLE)), FireOutcome::Latched);
    assert_eq!(p.pop(), Some(PortPacket::user(7, 0xDEAD)));
    // ... at the tail, behind the second user packet.
    assert_eq!(p.front().map(|x| x.key), Some(7));
    assert_eq!(p.inject(9, 9), Err(InjectError::Full));
    assert_eq!(keys(&mut p), vec![7, 1]);
    assert_eq!(p.inject(9, 9), Ok(()));
    p.close();
    assert_eq!(p.inject(1, 1), Err(InjectError::Closed));
}

// ---- port: law 5 (look before take), close, enumeration ----

#[test]
fn peek_never_moves_the_queue_or_its_owner_link() {
    let mut p = Port::<4, 4>::new();
    let e = arm(&mut p, 0x1000, 1, READABLE | WRITABLE, WaitMode::Edge);
    let o = arm(&mut p, 0x2000, 2, READABLE, WaitMode::Once);
    assert_eq!(p.fire(e, Trigger::with(READABLE, 0, 1)), FireOutcome::Delivered);
    assert_eq!(p.fire(o, Trigger::new(READABLE)), FireOutcome::Delivered);
    let before = p.stats();
    // A failed copy-out step: the kernel only looked. Nothing changed.
    for _ in 0..5 {
        assert_eq!(p.front(), Some(&edge(1, READABLE, 0, 1)));
    }
    assert_eq!(p.stats(), before);
    assert_eq!(p.queue_len(), 2);
    let info = p.live_bindings().find(|i| i.id == e).expect("edge binding is live");
    assert!(info.queued);
    // So a merge after the failed look still lands on the queued packet.
    assert_eq!(p.fire(e, Trigger::with(WRITABLE, 0, 2)), FireOutcome::Merged);
    assert_eq!(p.pop(), Some(edge(1, READABLE | WRITABLE, 0, 2)));
    assert_eq!(p.pop(), Some(once(2, READABLE)));
    assert_eq!(p.pop(), None);
}

#[test]
fn close_detaches_discards_and_goes_quiet() {
    let mut p = Port::<4, 8>::new();
    let o = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Once);
    let e1 = arm(&mut p, 0x2000, 2, READABLE, WaitMode::Edge);
    let e2 = arm(&mut p, 0x3000, 3, READABLE, WaitMode::Edge);
    let fill = arm(&mut p, 0x6000, 6, READABLE, WaitMode::Once);
    let late = arm(&mut p, 0x4000, 4, READABLE, WaitMode::Once);
    arm(&mut p, 0x5000, 5, READABLE, WaitMode::Edge); // armed, never fired
    assert_eq!(p.fire(o, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(e1, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(e2, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(fill, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(late, Trigger::new(READABLE)), FireOutcome::Latched);
    assert_eq!(p.live_bindings().count(), 4);
    let report = p.close();
    assert_eq!(report, CloseReport { bindings_detached: 4, latched_dropped: 1, packets_discarded: 2 });
    assert!(p.is_closed());
    assert_eq!((p.queue_len(), p.latched_len(), p.bindings_len()), (0, 0, 0));
    assert!(p.front().is_none());
    assert_eq!(p.live_bindings().next(), None);
    // Every id armed before the close is dead to the state machine.
    for id in [o, e1, e2, late] {
        assert_eq!(p.fire(id, Trigger::new(READABLE)), FireOutcome::Closed, "{id:?}");
        assert_eq!(p.cancel(id), CancelOutcome::Closed, "{id:?}");
        assert!(!p.is_live(id));
    }
    assert_eq!(p.cancel_key(0x1000, 1), CancelOutcome::Closed);
    assert_eq!(p.bind(0x6000, 6, READABLE, WaitMode::Once), Err(BindError::Closed));
    assert_eq!(p.pop(), None);
    assert!(p.audit().is_ok());
    let s = p.stats();
    assert_eq!(
        (s.fired, s.injected, s.popped, s.voided, s.discarded, s.latched, s.latched_dropped),
        (4, 0, 0, 2, 2, 1, 1)
    );
}

#[test]
fn close_is_idempotent() {
    let mut p = Port::<4, 2>::new();
    let a = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Once);
    assert_eq!(p.fire(a, Trigger::new(READABLE)), FireOutcome::Delivered);
    let first = p.close();
    assert_eq!(first, CloseReport { bindings_detached: 0, latched_dropped: 0, packets_discarded: 1 });
    assert_eq!(p.close(), CloseReport::default());
    assert_eq!(p.close(), CloseReport::default());
    assert_eq!(p.stats().discarded, 1);
    // Closing a fresh port reports nothing.
    assert_eq!(Port::<4, 2>::new().close(), CloseReport::default());
}

#[test]
fn live_bindings_enumeration() {
    let mut p = Port::<2, 8>::new();
    assert_eq!(p.live_bindings().count(), 0);
    let a = arm(&mut p, 0x1000, 10, READABLE, WaitMode::Edge);
    let b = arm(&mut p, 0x2000, 20, WRITABLE, WaitMode::Once);
    let c = arm(&mut p, 0x3000, 30, TERMINATED, WaitMode::Edge);
    assert_eq!(p.fire(a, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.fire(c, Trigger::new(TERMINATED)), FireOutcome::Delivered);
    assert_eq!(p.fire(b, Trigger::new(WRITABLE)), FireOutcome::Latched);
    let infos: Vec<BindingInfo> = p.live_bindings().collect();
    assert_eq!(
        infos,
        vec![
            BindingInfo { id: a, obj: 0x1000, key: 10, signals: READABLE, mode: WaitMode::Edge, latched: false, queued: true },
            BindingInfo { id: b, obj: 0x2000, key: 20, signals: WRITABLE, mode: WaitMode::Once, latched: true, queued: false },
            BindingInfo { id: c, obj: 0x3000, key: 30, signals: TERMINATED, mode: WaitMode::Edge, latched: false, queued: true },
        ]
    );
    assert_eq!((p.queue_len(), p.latched_len(), p.bindings_len()), (2, 1, 3));
    assert!(p.audit().is_ok());
}

#[test]
fn one_object_fans_out_to_many_bindings() {
    let mut p = Port::<8, 8>::new();
    let ids: Vec<BindingId> =
        (0..4u64).map(|i| arm(&mut p, 0x1000, 100 + i, READABLE, WaitMode::Once)).collect();
    // A binding on another object is not touched by this object's trigger.
    let other = arm(&mut p, 0x2000, 200, READABLE, WaitMode::Once);
    for &id in &ids {
        assert_eq!(p.fire(id, Trigger::new(READABLE)), FireOutcome::Delivered);
    }
    assert_eq!(keys(&mut p), vec![100, 101, 102, 103]);
    assert!(p.is_live(other));
    assert_eq!(p.fire(other, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(keys(&mut p), vec![200]);
}

#[test]
fn fire_no_hit_when_disjoint() {
    let mut p = Port::<4, 2>::new();
    let a = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Once);
    for obs in [0u64, WRITABLE, TERMINATED, USER0, u64::MAX & !READABLE] {
        assert_eq!(p.fire(a, Trigger::new(obs)), FireOutcome::NoHit, "observed {obs:#x}");
    }
    assert!(p.front().is_none());
    assert!(p.is_live(a));
    assert_eq!(p.stats().fired, 0);
    // Partial intersection is a hit, and the packet carries the whole mask.
    assert_eq!(p.fire(a, Trigger::new(READABLE | USER0)), FireOutcome::Delivered);
    assert_eq!(p.front().map(|x| x.signals), Some(READABLE | USER0));
}

// ---- identity hash and bucket chains ----

#[test]
fn identity_bucket_laws() {
    for buckets in [1usize, 2, 4, 64, 1024] {
        for obj in [0u64, 1, 0x1000, u64::MAX] {
            for key in [0u64, 7, u64::MAX] {
                assert!(identity_bucket(obj, key, buckets) < buckets);
            }
        }
        assert_eq!(identity_bucket(0x1000, 5, buckets), identity_bucket(0x1000, 5, buckets));
    }
    // Different identities spread: 4000 identities over 256 buckets.
    let mut hit = [false; 256];
    for i in 0..4000u64 {
        hit[identity_bucket(0x4000_0000 + i * 4096, i.wrapping_mul(3), 256)] = true;
    }
    let touched = hit.iter().filter(|h| **h).count();
    assert!(touched >= 200, "only {touched} of 256 buckets touched");
    // Sequential keys on one object do not pile into a few buckets either.
    let mut hit = [false; 64];
    for key in 0..256u64 {
        hit[identity_bucket(0x1000, key, 64)] = true;
    }
    let touched = hit.iter().filter(|h| **h).count();
    assert!(touched >= 40, "only {touched} of 64 buckets touched for sequential keys");
    // Sequential objects under one key.
    let mut hit = [false; 64];
    for obj in 0..256u64 {
        hit[identity_bucket(obj, 0, 64)] = true;
    }
    let touched = hit.iter().filter(|h| **h).count();
    assert!(touched >= 40, "only {touched} of 64 buckets touched for sequential objects");
}

#[test]
fn colliding_identities_share_one_bucket_chain() {
    let mut p = Port::<4, 4>::new();
    let target = identity_bucket(0x1000, 0, 4);
    let mut idents: Vec<(u64, BindingId)> = Vec::new();
    let mut key = 0u64;
    while idents.len() < 4 {
        if identity_bucket(0x1000, key, 4) == target {
            let id = arm(&mut p, 0x1000, key, READABLE, WaitMode::Once);
            idents.push((key, id));
        }
        key += 1;
    }
    assert!(key >= 4, "four colliding identities need more than one key each");
    assert!(p.audit().is_ok());
    // Unlink from the middle, both ends and the last node.
    for pos in [1usize, 3, 0, 2] {
        let (key, id) = idents[pos];
        assert_eq!(p.find(0x1000, key), Some(id));
        assert_eq!(p.cancel(id), CancelOutcome::Cancelled);
        assert_eq!(p.find(0x1000, key), None);
        assert!(p.audit().is_ok(), "audit after cancelling position {pos}");
        for (k, other) in &idents {
            if *other != id && p.is_live(*other) {
                assert_eq!(p.find(0x1000, *k), Some(*other));
            }
        }
    }
    assert_eq!(p.bindings_len(), 0);
}

// ---- Vec reference model and random step-by-step parity ----

#[derive(Clone, Copy, Debug)]
struct ModelArm {
    obj: u64,
    key: u64,
    signals: u64,
    mode: WaitMode,
    /// This binding's unread packet, wherever it is.
    uid: Option<u32>,
}

/// The same laws written over `Vec`: no ring arithmetic, no slot handle, no
/// generation bookkeeping. Binding ids are taken from the implementation
/// under test (the model does not allocate slots), so every staleness check
/// is an id comparison.
#[derive(Clone, Debug)]
struct Model {
    ring: Vec<Option<(u32, PortPacket)>>,
    latched: Vec<(BindingId, u32, PortPacket)>,
    arms: Vec<(BindingId, ModelArm)>,
    closed: bool,
    next_uid: u32,
    discarded: u64,
}

/// uid of user packets: no arm ever holds it.
const USER_UID: u32 = u32::MAX;

impl Model {
    fn new() -> Self {
        Model { ring: Vec::new(), latched: Vec::new(), arms: Vec::new(), closed: false, next_uid: 0, discarded: 0 }
    }

    fn arm(&self, id: BindingId) -> Option<&ModelArm> {
        self.arms.iter().find(|(i, _)| *i == id).map(|(_, a)| a)
    }

    fn arm_mut(&mut self, id: BindingId) -> Option<&mut ModelArm> {
        self.arms.iter_mut().find(|(i, _)| *i == id).map(|(_, a)| a)
    }

    fn position_of_identity(&self, obj: u64, key: u64) -> Option<usize> {
        self.arms.iter().position(|(_, a)| a.obj == obj && a.key == key)
    }

    fn bind(
        &mut self,
        real: Result<BindOutcome, BindError>,
        obj: u64,
        key: u64,
        signals: u64,
        mode: WaitMode,
    ) -> Result<BindOutcome, BindError> {
        if self.closed {
            return Err(BindError::Closed);
        }
        if obj == 0 || signals == 0 {
            return Err(BindError::Invalid);
        }
        if let Some(pos) = self.position_of_identity(obj, key) {
            if self.arms[pos].1.mode != mode {
                return Err(BindError::ModeConflict);
            }
            self.arms[pos].1.signals = signals;
            return Ok(BindOutcome::Reused(self.arms[pos].0));
        }
        match real {
            Ok(BindOutcome::New(id)) => {
                self.arms.push((id, ModelArm { obj, key, signals, mode, uid: None }));
                Ok(BindOutcome::New(id))
            }
            other => panic!("model expects a new binding, the implementation returned {other:?}"),
        }
    }

    /// Ring push, the Vec way: reclaim the leading holes when physically full.
    fn push(&mut self, q: usize, uid: u32, packet: PortPacket) -> bool {
        if self.ring.len() == q {
            while self.ring.first() == Some(&None) {
                self.ring.remove(0);
            }
        }
        if self.ring.len() == q {
            return false;
        }
        self.ring.push(Some((uid, packet)));
        true
    }

    fn refill(&mut self, q: usize) {
        while let Some(&(id, uid, packet)) = self.latched.first() {
            if self.arm(id).map(|a| a.uid) != Some(Some(uid)) {
                self.latched.remove(0);
                continue;
            }
            if !self.push(q, uid, packet) {
                return;
            }
            self.latched.remove(0);
            if self.arm(id).map(|a| a.mode) == Some(WaitMode::Once) {
                self.arms.retain(|(i, _)| *i != id);
            }
        }
    }

    fn pop(&mut self, q: usize) -> Option<PortPacket> {
        loop {
            match self.ring.first().copied() {
                None => return None,
                Some(None) => {
                    self.ring.remove(0);
                }
                Some(Some((uid, packet))) => {
                    self.ring.remove(0);
                    if let Some(a) = self.arm_mut_for_uid(uid) {
                        a.uid = None;
                    }
                    self.refill(q);
                    return Some(packet);
                }
            }
        }
    }

    fn arm_mut_for_uid(&mut self, uid: u32) -> Option<&mut ModelArm> {
        self.arms.iter_mut().map(|(_, a)| a).find(|a| a.uid == Some(uid))
    }

    fn fire(&mut self, q: usize, id: BindingId, trig: Trigger) -> FireOutcome {
        if self.closed {
            return FireOutcome::Closed;
        }
        let Some(arm) = self.arm(id) else {
            return FireOutcome::Stale;
        };
        if trig.observed & arm.signals == 0 {
            return FireOutcome::NoHit;
        }
        let (mode, key, uid) = (arm.mode, arm.key, arm.uid);
        if let Some(uid) = uid {
            if let Some(k) = self.latched.iter().position(|(_, u, _)| *u == uid) {
                merge_ref(&mut self.latched[k].2, trig);
            } else {
                let k = self
                    .ring
                    .iter()
                    .position(|x| matches!(x, Some((u, _)) if *u == uid))
                    .expect("model: the unread packet of a live binding");
                merge_ref(&mut self.ring[k].as_mut().unwrap().1, trig);
            }
            return FireOutcome::Merged;
        }
        self.refill(q);
        let uid = self.next_uid;
        self.next_uid += 1;
        let packet = PortPacket {
            key,
            signals: trig.observed,
            kind: mode.packet_kind(),
            status: trig.status,
            payload: trig.payload,
        };
        self.arm_mut(id).expect("model: live binding").uid = Some(uid);
        if self.push(q, uid, packet) {
            if mode == WaitMode::Once {
                self.arms.retain(|(i, _)| *i != id);
            }
            FireOutcome::Delivered
        } else {
            self.latched.push((id, uid, packet));
            FireOutcome::Latched
        }
    }

    fn cancel(&mut self, q: usize, id: BindingId) -> CancelOutcome {
        if self.closed {
            return CancelOutcome::Closed;
        }
        let Some(pos) = self.arms.iter().position(|(i, _)| *i == id) else {
            return CancelOutcome::NotFound;
        };
        let (_, arm) = self.arms.remove(pos);
        if let Some(uid) = arm.uid {
            if let Some(k) = self.latched.iter().position(|(_, u, _)| *u == uid) {
                self.latched.remove(k);
            } else if let Some(k) = self.ring.iter().position(|x| matches!(x, Some((u, _)) if *u == uid)) {
                self.ring[k] = None;
            }
        }
        self.refill(q);
        CancelOutcome::Cancelled
    }

    fn cancel_key(&mut self, q: usize, obj: u64, key: u64) -> CancelOutcome {
        if self.closed {
            return CancelOutcome::Closed;
        }
        match self.position_of_identity(obj, key) {
            Some(pos) => {
                let id = self.arms[pos].0;
                self.cancel(q, id)
            }
            None => CancelOutcome::NotFound,
        }
    }

    fn inject(&mut self, q: usize, key: u64, payload: u64) -> Result<(), InjectError> {
        if self.closed {
            return Err(InjectError::Closed);
        }
        self.refill(q);
        if self.push(q, USER_UID, PortPacket::user(key, payload)) {
            Ok(())
        } else {
            Err(InjectError::Full)
        }
    }

    fn close(&mut self) -> CloseReport {
        let mut report = CloseReport::default();
        if self.closed {
            return report;
        }
        report.bindings_detached = self.arms.len() as u32;
        report.latched_dropped = self.latched.len() as u32;
        // In-flight packets of the detached bindings are voided (counted
        // under `voided` by the implementation); only ownerless packets
        // count as discarded.
        let owned = |uid: u32| self.arms.iter().any(|(_, a)| a.uid == Some(uid));
        report.packets_discarded = self.ring.iter().flatten().filter(|(u, _)| !owned(*u)).count() as u32;
        self.discarded += report.packets_discarded as u64;
        self.ring.clear();
        self.latched.clear();
        self.arms.clear();
        self.closed = true;
        report
    }
}

/// The merge law, written separately from `merge_into` on purpose.
fn merge_ref(packet: &mut PortPacket, trig: Trigger) {
    packet.signals = packet.signals | trig.observed;
    packet.status = if packet.status != 0 { packet.status } else { trig.status };
    packet.payload = trig.payload;
}

fn assert_same<const Q: usize, const B: usize>(port: &mut Port<Q, B>, model: &Model, step: usize, what: &str) {
    assert!(port.audit().is_ok(), "audit after step {step} ({what}): {:?}", port.audit());
    // Ring: same front, same count of live packets.
    let model_front = model.ring.iter().flatten().map(|(_, p)| *p).next();
    assert_eq!(port.front().copied(), model_front, "front after step {step} ({what})");
    let model_ring_len = model.ring.iter().flatten().count();
    assert_eq!(port.queue_len(), model_ring_len, "ring len after step {step} ({what})");
    assert_eq!(port.latched_len(), model.latched.len(), "latched len after step {step} ({what})");
    // Total order across ring and latch: draining a clone yields ring then latch.
    let drained = drain(&mut port.clone());
    let expected: Vec<PortPacket> = model
        .ring
        .iter()
        .flatten()
        .map(|(_, p)| *p)
        .chain(model.latched.iter().map(|(_, _, p)| *p))
        .collect();
    assert_eq!(drained, expected, "total order after step {step} ({what})");
    // Live bindings, in slot order.
    let mut expect: Vec<BindingInfo> = model
        .arms
        .iter()
        .map(|(id, a)| BindingInfo {
            id: *id,
            obj: a.obj,
            key: a.key,
            signals: a.signals,
            mode: a.mode,
            latched: a.uid.is_some_and(|u| model.latched.iter().any(|(_, x, _)| *x == u)),
            queued: a.uid.is_some_and(|u| model.ring.iter().flatten().any(|(x, _)| *x == u)),
        })
        .collect();
    // Both sides in slot order (the model keeps its arms in insertion order).
    expect.sort_by_key(|i| i.id.slot());
    let mut infos: Vec<BindingInfo> = port.live_bindings().collect();
    infos.sort_by_key(|i| i.id.slot());
    assert_eq!(infos, expect, "live bindings after step {step} ({what})");
    assert_eq!(port.bindings_len() as usize, model.arms.len(), "binding count after step {step} ({what})");
    assert_eq!(port.is_closed(), model.closed, "closed after step {step} ({what})");
    assert_eq!(port.stats().discarded, model.discarded, "discarded after step {step} ({what})");
}

fn pick_signals(rng: &mut Rng) -> u64 {
    // Requested bits from the low seven; never zero (zero is the invalid shape).
    match rng.below(128) {
        0 => 1,
        s => s,
    }
}

fn pick_trigger(rng: &mut Rng) -> Trigger {
    let status = [0i32, 0, 0, 0, -37, -52][rng.below(6) as usize];
    Trigger::with(rng.below(256), status, rng.below(1000))
}

fn pick_id(rng: &mut Rng, model: &Model, seen: &[BindingId]) -> BindingId {
    if !model.arms.is_empty() && rng.below(4) != 0 {
        // Mostly an armed binding, with or without an unread packet.
        model.arms[rng.below(model.arms.len() as u64) as usize].0
    } else if !seen.is_empty() && rng.below(8) != 0 {
        // Otherwise any id ever issued: armed, spent or cancelled.
        seen[rng.below(seen.len() as u64) as usize]
    } else {
        BindingId::INVALID
    }
}

/// How often a run met the losing side of each law (single-winner staleness,
/// re-arm in place, mode conflict, injection refused).
#[derive(Clone, Copy, Debug, Default)]
struct Tally {
    stale: u32,
    not_found: u32,
    reused: u32,
    conflict: u32,
    refused: u32,
}

/// Random operation sequence against the Vec model, compared after every
/// step. Identities come from a universe of `B`, so the table never runs out
/// (table exhaustion has its own test). Returns the counters and the tally
/// read just before the closing step.
fn run_model<const Q: usize, const B: usize>(
    seed: u64,
    steps: usize,
    close_at: Option<usize>,
) -> (PortStats, Tally) {
    let mut rng = Rng::new(seed);
    let mut tally = Tally::default();
    let mut port = Port::<Q, B>::new();
    let mut model = Model::new();
    let mut seen: Vec<BindingId> = Vec::new();
    for step in 0..steps {
        if !model.closed && close_at.is_some_and(|c| step >= c) && port.queue_len() > 0 {
            assert_eq!(port.close(), model.close(), "close report at step {step}");
            assert_same(&mut port, &model, step, "close");
            continue;
        }
        let what = match rng.below(100) {
            0..=24 => {
                let ident = rng.below(B as u64);
                let (mut obj, key) = (1 + ident % 3, ident / 3);
                let mut signals = pick_signals(&mut rng);
                match rng.below(12) {
                    0 => obj = 0,
                    1 => signals = 0,
                    _ => {}
                }
                let mode = if rng.below(2) == 0 { WaitMode::Once } else { WaitMode::Edge };
                let real = port.bind(obj, key, signals, mode);
                let want = model.bind(real, obj, key, signals, mode);
                assert_eq!(real, want, "bind ({obj:#x}, {key}) at step {step}");
                match real {
                    Ok(BindOutcome::New(id)) => seen.push(id),
                    Ok(BindOutcome::Reused(_)) => tally.reused += 1,
                    Err(BindError::ModeConflict) => tally.conflict += 1,
                    _ => {}
                }
                "bind"
            }
            25..=59 => {
                let id = pick_id(&mut rng, &model, &seen);
                let trig = pick_trigger(&mut rng);
                let real = port.fire(id, trig);
                let want = model.fire(Q, id, trig);
                assert_eq!(real, want, "fire {id:?} {trig:?} at step {step}");
                tally.stale += (real == FireOutcome::Stale) as u32;
                "fire"
            }
            60..=63 => {
                let id = pick_id(&mut rng, &model, &seen);
                let real = port.cancel(id);
                let want = model.cancel(Q, id);
                assert_eq!(real, want, "cancel {id:?} at step {step}");
                tally.not_found += (real == CancelOutcome::NotFound) as u32;
                "cancel"
            }
            64..=69 => {
                let ident = rng.below(B as u64 + 2);
                let (obj, key) = (1 + ident % 3, ident / 3);
                let real = port.cancel_key(obj, key);
                let want = model.cancel_key(Q, obj, key);
                assert_eq!(real, want, "cancel_key ({obj:#x}, {key}) at step {step}");
                "cancel_key"
            }
            70..=89 => {
                let real = port.pop();
                let want = model.pop(Q);
                assert_eq!(real, want, "pop at step {step}");
                "pop"
            }
            _ => {
                let (key, payload) = (rng.below(4), rng.next_u64());
                let real = port.inject(key, payload);
                let want = model.inject(Q, key, payload);
                assert_eq!(real, want, "inject at step {step}");
                tally.refused += (real == Err(InjectError::Full)) as u32;
                "inject"
            }
        };
        assert_same(&mut port, &model, step, what);
    }
    let before_close = port.stats();
    if close_at.is_none() {
        assert_eq!(port.close(), model.close(), "final close");
        assert_same(&mut port, &model, steps, "final close");
    }
    (before_close, tally)
}

/// Coverage floor: a random run only earns its steps if it walked every
/// branch and met the losing side of the single-winner law.
fn assert_walked_every_branch(stats: &PortStats, tally: &Tally, what: &str) {
    assert!(
        stats.fired > 0
            && stats.injected > 0
            && stats.popped > 0
            && stats.voided > 0
            && stats.merged > 0
            && stats.latched > 0,
        "{what}: a branch was never walked: {stats:?}"
    );
    assert!(
        tally.stale > 0 && tally.not_found > 0 && tally.reused > 0 && tally.conflict > 0 && tally.refused > 0,
        "{what}: a losing side was never met: {tally:?}"
    );
}

#[test]
fn model_parity_small_ring() {
    let mut latched_dropped = 0;
    for seed in 1..=4u64 {
        let (stats, tally) = run_model::<4, 8>(seed, 1500, None);
        assert_walked_every_branch(&stats, &tally, "small ring");
        latched_dropped += stats.latched_dropped;
    }
    // Cancelling a latched binding did happen somewhere in the runs.
    assert!(latched_dropped > 0);
}

#[test]
fn model_parity_tiny_capacities() {
    for seed in 1..=3u64 {
        let (stats, tally) = run_model::<1, 2>(seed, 1200, None);
        assert_walked_every_branch(&stats, &tally, "ring of one");
        let (stats, tally) = run_model::<2, 1>(seed, 1200, None);
        assert_walked_every_branch(&stats, &tally, "table of one");
        let (stats, tally) = run_model::<2, 2>(seed, 1200, None);
        assert_walked_every_branch(&stats, &tally, "ring of two, table of two");
    }
}

#[test]
fn model_parity_wider_table() {
    for seed in 1..=3u64 {
        let (stats, tally) = run_model::<8, 16>(seed, 1500, None);
        assert_walked_every_branch(&stats, &tally, "wider table");
    }
}

#[test]
fn model_parity_with_close_midway() {
    for seed in 1..=3u64 {
        // The driver closes on the first busy ring at or after the mark and
        // then keeps driving; every further operation has to meet the closed
        // side identically on both sides of the model.
        let _ = run_model::<8, 16>(seed, 1500, Some(700 + seed as usize * 100));
    }
}

#[test]
fn cancel_behind_a_blocked_latch_head_leaves_no_stale_entry() {
    // Regression (first caught by the random model run): cancelling a
    // latched binding behind a blocked head used to leave a dead entry in
    // the latch queue; the slot was re-armed and latched again, the queue
    // overflowed and its head was overwritten: a latched packet lost for
    // good. Cancelling must take the binding off the latch queue at once.
    let mut p = Port::<1, 2>::new();
    let first = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Once);
    assert_eq!(p.fire(first, Trigger::new(READABLE)), FireOutcome::Delivered);
    let head = arm(&mut p, 0x2000, 2, READABLE, WaitMode::Once);
    assert_eq!(p.fire(head, Trigger::new(READABLE)), FireOutcome::Latched);
    let mut gone = Vec::new();
    for round in 0..6u64 {
        let tail = arm(&mut p, 0x3000, 3 + round, READABLE, WaitMode::Once);
        assert_eq!(p.fire(tail, Trigger::new(READABLE)), FireOutcome::Latched);
        assert_eq!(p.latched_len(), 2, "round {round}");
        assert_eq!(p.cancel(tail), CancelOutcome::Cancelled);
        assert_eq!(p.latched_len(), 1, "round {round}");
        assert!(p.audit().is_ok(), "round {round}");
        gone.push(tail);
    }
    let tail = arm(&mut p, 0x9000, 99, READABLE, WaitMode::Once);
    assert_eq!(p.fire(tail, Trigger::new(READABLE)), FireOutcome::Latched);
    assert_eq!(p.latched_len(), 2);
    // Every latched packet comes out, in trigger order; none was overwritten.
    assert_eq!(keys(&mut p), vec![1, 2, 99]);
    for id in gone {
        assert_eq!(p.fire(id, Trigger::new(READABLE)), FireOutcome::Stale);
    }
    let s = p.stats();
    assert_eq!((s.fired, s.latched, s.latched_dropped, s.popped), (3, 8, 6, 3));
    assert_eq!(p.bindings_len(), 0);
}

#[test]
fn kernel_depth_backpressure() {
    let mut p = Port::<PORT_QUEUE_DEPTH, 4>::new();
    for i in 0..PORT_QUEUE_DEPTH as u64 {
        assert_eq!(p.inject(i, i), Ok(()));
    }
    let a = arm(&mut p, 0x1000, 1, READABLE, WaitMode::Once);
    assert_eq!(p.fire(a, Trigger::new(READABLE)), FireOutcome::Latched);
    assert_eq!(p.inject(2048, 0), Err(InjectError::Full));
    assert_eq!(p.pop(), Some(PortPacket::user(0, 0)));
    assert_eq!(p.latched_len(), 0);
    assert_eq!(p.queue_len(), PORT_QUEUE_DEPTH);
    assert_eq!(p.front().map(|x| x.key), Some(1));
    let out = drain(&mut p);
    assert_eq!(out.len(), PORT_QUEUE_DEPTH);
    assert_eq!(out.first(), Some(&PortPacket::user(1, 1)));
    assert_eq!(out.last(), Some(&once(1, READABLE)));
    assert_eq!(p.pop(), None);
    let s = p.stats();
    assert_eq!((s.injected, s.fired, s.latched, s.popped), (1024, 1, 1, 1025));
    assert!(p.audit().is_ok());
}

// 槽句柄的世代号从 1 起、同一物理下标逐次占用递增：旧句柄拿着旧世代号，
// `holds` 必假（世代 0 不发行——全零号恒别名不到任何包）。
#[test]
fn queue_slot_generation_starts_nonzero_and_advances() {
    let mut q = PortQueue::<2>::new();
    let first = q.push(PortPacket::user(1, 1)).unwrap();
    assert_eq!(first.index, 0);
    assert_ne!(first.seq, 0, "generation zero is never issued");
    assert!(q.holds(first));
    let (_, popped) = q.pop().unwrap();
    assert_eq!(popped, first);
    assert!(!q.holds(first), "a popped handle is expired");
    // 环绕一圈后同一物理下标再占：世代号恰加一
    q.push(PortPacket::user(2, 2)).unwrap();
    q.pop().unwrap();
    let third = q.push(PortPacket::user(3, 3)).unwrap();
    assert_eq!(third.index, 0);
    assert_eq!(third.seq, first.seq + 1);
    assert!(!q.holds(first), "stale handle must not hit the new packet");
    assert!(q.holds(third));
    assert_eq!(q.get(first), None);
    // 清空后旧句柄全部过期；清空不清世代号
    q.clear();
    assert!(!q.holds(third));
    let fourth = q.push(PortPacket::user(4, 4)).unwrap();
    assert_eq!((fourth.index, fourth.seq), (0, third.seq + 1));
    // 回绕：同一物理下标上一次的世代号是 u32::MAX 时，下一次是 1 而不是 0
    // （世代 0 恒别名不到任何包——回绕点也不例外）。
    q.clear();
    q.seq[0] = u32::MAX;
    let wrapped = q.push(PortPacket::user(5, 5)).unwrap();
    assert_eq!((wrapped.index, wrapped.seq), (0, 1), "generation wraps to one, never zero");
    assert!(!q.holds(PortSlot { index: 0, seq: 0 }));
    assert!(q.holds(wrapped));
}

// 守恒式自检有牙：计数面被弄坏一个，常数项不变量必须立刻报假
// （它是每次写操作后的 debug_assert，恒真就形同虚设）。
#[test]
fn cheap_invariants_have_teeth() {
    let mut p = Port::<8, 8>::new();
    let a = p.bind(0x1000, 1, READABLE, WaitMode::Once).unwrap().id();
    assert_eq!(p.fire(a, Trigger::new(READABLE)), FireOutcome::Delivered);
    assert_eq!(p.inject(7, 7), Ok(()));
    assert!(p.cheap_invariants_hold());
    p.stats.popped += 1;
    assert!(!p.cheap_invariants_hold(), "conservation must see a phantom pop");
    p.stats.popped -= 1;
    p.stats.fired += 1;
    assert!(!p.cheap_invariants_hold(), "conservation must see a phantom fire");
    p.stats.fired -= 1;
    assert!(p.cheap_invariants_hold());
    p.live_count += 1;
    assert!(!p.cheap_invariants_hold(), "slot accounting must see a phantom binding");
    p.live_count -= 1;
    assert!(p.cheap_invariants_hold());
}
