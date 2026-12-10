//! Zero-allocation O(log n) indexed binary min-heap for Deadline & SleepQ queues.
//!
//! Designed for `#![no_std]` kernel runqueues (`dl_runnable_heap`,
//! `dl_throttled_heap`, and `SleepQ` timer wheel) with zero heap allocation and
//! zero `unsafe` code.
//!
//! # Complexity
//! - `peek_min()` / `contains()` / `key_of()` / `len()`: **O(1)**
//! - `push(slot_id, key)` / `pop_min()` / `pop_if_due(now)`: **O(log n)**
//! - `remove(slot_id)` / `update_key(slot_id, new_key)`: **O(log n)** via the
//!   inverse position map `pos: [u16; N]`.
//!
//! # Ordering
//! Entries are ordered by `(key, slot_id)` ascending — smaller `key` always pops
//! first, with ties broken deterministically by smaller `slot_id`.

/// Sentinel position indicating that a slot is not currently in the heap.
pub const NONE: u16 = u16::MAX;

/// Fixed-capacity `u16`-indexed binary min-heap with O(log n) arbitrary removal
/// and key update via an inverse position map `pos: [u16; N]`.
#[derive(Debug, Clone)]
pub struct IndexedMinHeap<const N: usize> {
    /// Heap-ordered keys (valid indices `0..len`).
    keys: [u64; N],
    /// Heap-ordered slot IDs (valid indices `0..len`).
    slots: [u16; N],
    /// Inverse map: `pos[slot_id] = heap_index` (or [`NONE`] if absent).
    pos: [u16; N],
    /// Current number of elements in the heap.
    len: usize,
}

impl<const N: usize> Default for IndexedMinHeap<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> IndexedMinHeap<N> {
    /// Creates an empty indexed min-heap with fixed capacity `N`.
    ///
    /// # Panics
    /// Panics if `N >= u16::MAX as usize` (`u16::MAX` is reserved for [`NONE`]).
    pub const fn new() -> Self {
        assert!(
            N < u16::MAX as usize,
            "IndexedMinHeap capacity must be < u16::MAX"
        );
        IndexedMinHeap {
            keys: [0; N],
            slots: [NONE; N],
            pos: [NONE; N],
            len: 0,
        }
    }

    /// Fixed capacity `N`.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Current number of elements in the heap.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if the heap is empty.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns `true` if the heap is completely full.
    #[inline]
    pub const fn is_full(&self) -> bool {
        self.len == N
    }

    /// Returns `true` if `slot_id` is currently in the heap (O(1)).
    #[inline]
    pub fn contains(&self, slot_id: u16) -> bool {
        let idx = slot_id as usize;
        idx < N && self.pos[idx] != NONE
    }

    /// Returns the current key of `slot_id` if present in the heap (O(1)).
    #[inline]
    pub fn key_of(&self, slot_id: u16) -> Option<u64> {
        let idx = slot_id as usize;
        if idx >= N {
            return None;
        }
        let p = self.pos[idx];
        if p == NONE {
            None
        } else {
            Some(self.keys[p as usize])
        }
    }

    /// Returns `(slot_id, key)` of the minimum element without removing it (O(1)).
    #[inline]
    pub fn peek_min(&self) -> Option<(u16, u64)> {
        if self.len == 0 {
            None
        } else {
            Some((self.slots[0], self.keys[0]))
        }
    }

    /// Inserts `(slot_id, key)` into the heap in O(log n).
    ///
    /// Returns `false` if `slot_id as usize >= N` or `slot_id` is already present.
    pub fn push(&mut self, slot_id: u16, key: u64) -> bool {
        let idx = slot_id as usize;
        if idx >= N || self.pos[idx] != NONE {
            return false;
        }
        let p = self.len;
        debug_assert!(p < N);
        self.keys[p] = key;
        self.slots[p] = slot_id;
        self.pos[idx] = p as u16;
        self.len = p + 1;
        self.sift_up(p);
        true
    }

    /// Inserts `(slot_id, key)` if absent, or updates its key if already present (O(log n)).
    ///
    /// Returns `false` iff `slot_id as usize >= N`.
    pub fn upsert(&mut self, slot_id: u16, key: u64) -> bool {
        let idx = slot_id as usize;
        if idx >= N {
            return false;
        }
        if self.pos[idx] != NONE {
            self.update_key(slot_id, key)
        } else {
            self.push(slot_id, key)
        }
    }

    /// Pops and returns `(slot_id, key)` of the minimum element in O(log n).
    pub fn pop_min(&mut self) -> Option<(u16, u64)> {
        if self.len == 0 {
            return None;
        }
        let slot_id = self.slots[0];
        let key = self.keys[0];
        let _removed = self.remove(slot_id);
        debug_assert_eq!(_removed, Some(key));
        Some((slot_id, key))
    }

    /// Pops the minimum element iff its key is `<= now` (O(1) when not due, O(log n) when due).
    ///
    /// Ideal for draining expired entries from `dl_throttled_heap` or `SleepQ`.
    #[inline]
    pub fn pop_if_due(&mut self, now: u64) -> Option<(u16, u64)> {
        if self.len > 0 && self.keys[0] <= now {
            self.pop_min()
        } else {
            None
        }
    }

    /// Removes `slot_id` from the heap in O(log n), returning its old key if present.
    pub fn remove(&mut self, slot_id: u16) -> Option<u64> {
        let idx = slot_id as usize;
        if idx >= N {
            return None;
        }
        let p = self.pos[idx];
        if p == NONE {
            return None;
        }
        let p = p as usize;
        let old_key = self.keys[p];
        self.len -= 1;
        let last = self.len;
        self.pos[idx] = NONE;

        if p != last {
            let moved_slot = self.slots[last];
            self.keys[p] = self.keys[last];
            self.slots[p] = moved_slot;
            self.pos[moved_slot as usize] = p as u16;
            self.sift_up(p);
            let cur_pos = self.pos[moved_slot as usize] as usize;
            self.sift_down(cur_pos);
        }

        self.slots[last] = NONE;
        self.keys[last] = 0;
        Some(old_key)
    }

    /// Updates the key of an existing `slot_id` in O(log n).
    ///
    /// Returns `false` if `slot_id` is out of bounds or not currently in the heap.
    pub fn update_key(&mut self, slot_id: u16, new_key: u64) -> bool {
        let idx = slot_id as usize;
        if idx >= N {
            return false;
        }
        let p = self.pos[idx];
        if p == NONE {
            return false;
        }
        let p = p as usize;
        let old_key = self.keys[p];
        if new_key == old_key {
            return true;
        }
        self.keys[p] = new_key;
        if new_key < old_key {
            self.sift_up(p);
        } else {
            self.sift_down(p);
        }
        true
    }

    /// Clears all active entries in O(len).
    pub fn clear(&mut self) {
        for i in 0..self.len {
            let s = self.slots[i];
            if (s as usize) < N {
                self.pos[s as usize] = NONE;
            }
            self.slots[i] = NONE;
            self.keys[i] = 0;
        }
        self.len = 0;
    }

    /// Verifies both the binary min-heap ordering invariant and the bijection
    /// between `slots[0..len]` and `pos[0..N]`.
    pub fn verify_invariants(&self) -> Result<(), &'static str> {
        if self.len > N {
            return Err("len exceeds capacity");
        }
        // Check bijection from heap -> pos.
        for i in 0..self.len {
            let s = self.slots[i];
            if (s as usize) >= N {
                return Err("slot id out of bounds");
            }
            if self.pos[s as usize] != i as u16 {
                return Err("pos inverse map mismatch");
            }
            if i > 0 {
                let parent = (i - 1) >> 1;
                if self.less(i, parent) {
                    return Err("heap order property violated");
                }
            }
        }
        // Check bijection from pos -> heap.
        let mut mapped_count = 0usize;
        for s in 0..N {
            let p = self.pos[s];
            if p != NONE {
                if (p as usize) >= self.len {
                    return Err("pos points outside active heap");
                }
                if self.slots[p as usize] != s as u16 {
                    return Err("pos->slots round-trip mismatch");
                }
                mapped_count += 1;
            }
        }
        if mapped_count != self.len {
            return Err("mapped slot count does not match len");
        }
        Ok(())
    }

    // ---- Internal heap helpers ----

    #[inline]
    fn less(&self, i: usize, j: usize) -> bool {
        let ki = self.keys[i];
        let kj = self.keys[j];
        ki < kj || (ki == kj && self.slots[i] < self.slots[j])
    }

    #[inline]
    fn swap(&mut self, i: usize, j: usize) {
        self.keys.swap(i, j);
        self.slots.swap(i, j);
        let si = self.slots[i];
        let sj = self.slots[j];
        self.pos[si as usize] = i as u16;
        self.pos[sj as usize] = j as u16;
    }

    fn sift_up(&mut self, mut i: usize) {
        while i > 0 {
            let parent = (i - 1) >> 1;
            if self.less(i, parent) {
                self.swap(i, parent);
                i = parent;
            } else {
                break;
            }
        }
    }

    fn sift_down(&mut self, mut i: usize) {
        loop {
            let left = (i << 1) + 1;
            if left >= self.len {
                break;
            }
            let right = left + 1;
            let smallest = if right < self.len && self.less(right, left) {
                right
            } else {
                left
            };
            if self.less(smallest, i) {
                self.swap(i, smallest);
                i = smallest;
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    struct XorShift64(u64);
    impl XorShift64 {
        fn new(seed: u64) -> Self {
            Self(seed)
        }
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
    }

    fn oracle_min(map: &BTreeMap<u16, u64>) -> Option<(u16, u64)> {
        map.iter()
            .min_by_key(|&(&slot, &key)| (key, slot))
            .map(|(&slot, &key)| (slot, key))
    }

    #[test]
    fn basic_push_peek_pop_remove_update() {
        let mut h = IndexedMinHeap::<16>::new();
        assert!(h.is_empty());
        assert_eq!(h.peek_min(), None);
        assert_eq!(h.pop_min(), None);
        assert_eq!(h.remove(0), None);
        assert!(!h.update_key(0, 10));
        assert!(!h.push(16, 10)); // out of bounds

        assert!(h.push(3, 300));
        assert!(!h.push(3, 100)); // duplicate rejected
        assert!(h.push(1, 100));
        assert!(h.push(2, 100)); // tie broken by slot_id (1 < 2)
        assert!(h.push(5, 50));
        assert_eq!(h.len(), 4);
        assert_eq!(h.peek_min(), Some((5, 50)));
        assert_eq!(h.key_of(3), Some(300));
        assert!(h.verify_invariants().is_ok());

        // Decrease key of slot 3 to 10 -> becomes new min.
        assert!(h.update_key(3, 10));
        assert_eq!(h.peek_min(), Some((3, 10)));
        assert!(h.verify_invariants().is_ok());

        // Increase key of slot 3 to 500 -> slot 5 becomes min again.
        assert!(h.update_key(3, 500));
        assert_eq!(h.peek_min(), Some((5, 50)));
        assert!(h.verify_invariants().is_ok());

        // Remove middle element (slot 1).
        assert_eq!(h.remove(1), Some(100));
        assert!(!h.contains(1));
        assert_eq!(h.key_of(1), None);
        assert!(h.verify_invariants().is_ok());

        // pop_if_due tests (SleepQ / throttled heap semantics).
        assert_eq!(h.pop_if_due(49), None);
        assert_eq!(h.pop_if_due(50), Some((5, 50)));
        assert_eq!(h.pop_if_due(100), Some((2, 100)));
        assert_eq!(h.pop_if_due(499), None);
        assert_eq!(h.pop_min(), Some((3, 500)));
        assert!(h.is_empty());
        assert!(h.verify_invariants().is_ok());
    }

    #[test]
    fn clear_and_upsert_semantics() {
        let mut h = IndexedMinHeap::<8>::new();
        assert!(h.upsert(0, 50));
        assert!(h.upsert(1, 20));
        assert!(h.upsert(0, 10)); // updates existing slot 0
        assert_eq!(h.len(), 2);
        assert_eq!(h.peek_min(), Some((0, 10)));
        assert!(!h.upsert(8, 1)); // out of bounds

        h.clear();
        assert!(h.is_empty());
        assert!(!h.contains(0));
        assert!(!h.contains(1));
        assert!(h.verify_invariants().is_ok());
        // Slots can be pushed cleanly after clear.
        assert!(h.push(0, 99));
        assert_eq!(h.peek_min(), Some((0, 99)));
    }

    #[test]
    fn randomized_20k_ops_oracle_stress() {
        const CAP: usize = 128;
        let mut heap = IndexedMinHeap::<CAP>::new();
        let mut oracle: BTreeMap<u16, u64> = BTreeMap::new();
        let mut rng = XorShift64::new(0x1234_5678_9ABC_DEF0);

        for op_idx in 0..20_000usize {
            let roll = rng.next() % 100;
            let slot = (rng.next() % CAP as u64) as u16;
            let key = match rng.next() % 10 {
                0 => 0,
                1 => u64::MAX,
                2..=4 => (rng.next() % 16) * 100, // frequent key ties
                _ => rng.next() % 100_000,
            };

            if roll < 30 {
                // push
                let got = heap.push(slot, key);
                let exp = if oracle.contains_key(&slot) {
                    false
                } else {
                    oracle.insert(slot, key);
                    true
                };
                assert_eq!(got, exp, "push mismatch at op {op_idx}");
            } else if roll < 50 {
                // pop_min
                let got = heap.pop_min();
                let exp = oracle_min(&oracle);
                if let Some((s, _)) = exp {
                    oracle.remove(&s);
                }
                assert_eq!(got, exp, "pop_min mismatch at op {op_idx}");
            } else if roll < 70 {
                // remove arbitrary slot
                let target = if !oracle.is_empty() && rng.next() % 4 != 0 {
                    // pick an existing slot most of the time
                    let nth = (rng.next() as usize) % oracle.len();
                    *oracle.keys().nth(nth).unwrap()
                } else {
                    slot
                };
                let got = heap.remove(target);
                let exp = oracle.remove(&target);
                assert_eq!(got, exp, "remove mismatch at op {op_idx}");
            } else if roll < 90 {
                // update_key
                let target = if !oracle.is_empty() && rng.next() % 4 != 0 {
                    let nth = (rng.next() as usize) % oracle.len();
                    *oracle.keys().nth(nth).unwrap()
                } else {
                    slot
                };
                let got = heap.update_key(target, key);
                let exp = if let Some(v) = oracle.get_mut(&target) {
                    *v = key;
                    true
                } else {
                    false
                };
                assert_eq!(got, exp, "update_key mismatch at op {op_idx}");
            } else {
                // pop_if_due
                let now = rng.next() % 100_000;
                let got = heap.pop_if_due(now);
                let exp = match oracle_min(&oracle) {
                    Some((s, k)) if k <= now => {
                        oracle.remove(&s);
                        Some((s, k))
                    }
                    _ => None,
                };
                assert_eq!(got, exp, "pop_if_due mismatch at op {op_idx}");
            }

            // Verify peek_min and len on every op!
            assert_eq!(heap.len(), oracle.len(), "len mismatch at op {op_idx}");
            assert_eq!(
                heap.peek_min(),
                oracle_min(&oracle),
                "peek_min mismatch at op {op_idx}"
            );

            // Full invariant verification every 50 ops.
            if op_idx % 50 == 0 {
                heap.verify_invariants()
                    .unwrap_or_else(|e| panic!("invariant failed at op {op_idx}: {e}"));
            }
        }

        // Full drain verification.
        heap.verify_invariants().unwrap();
        while let Some(exp) = oracle_min(&oracle) {
            oracle.remove(&exp.0);
            assert_eq!(heap.pop_min(), Some(exp));
        }
        assert!(heap.is_empty());
        assert!(heap.verify_invariants().is_ok());
    }
}
