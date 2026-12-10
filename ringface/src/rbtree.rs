//! Zero-allocation O(log n) subtree-augmented Red-Black Tree for EEVDF scheduling.
//!
//! Designed for `#![no_std]` kernel runqueues with zero heap allocation and zero
//! `unsafe` code. Nodes live in a fixed-capacity arena indexed by `u16`
//! (`NONE = u16::MAX`, intended for capacities `N <= 4096`, valid up to
//! `u16::MAX as usize`).
//!
//! # Ordering & Augmentation
//! - Primary BST key: `(vruntime, slot_idx)` — a strict total order that handles
//!   duplicate `vruntime` values deterministically while preserving the exact
//!   EEVDF prefix property: for any node `u`, every node in `u.left` has
//!   `vruntime <= u.vruntime`, and every node in `u.right` has
//!   `vruntime >= u.vruntime`.
//! - Subtree augmentation: every node maintains
//!   `subtree_min_vd = min(self.vdeadline, left.subtree_min_vd, right.subtree_min_vd)`
//!   in O(1) per rotation and O(log n) per insert/remove/update_key.
//!
//! # Exact O(log n) Earliest-Eligible Pick
//! [`EevdfRbTree::pick_earliest_eligible`] walks from `root` toward `avg_vruntime`:
//! - Whenever `node.vruntime <= avg_vruntime`, its entire left subtree is
//!   guaranteed eligible (`vruntime <= avg_vruntime`), so we compare
//!   `left.subtree_min_vd` and `node.vdeadline` in O(1), record the best
//!   candidate, and descend right (pruning immediately if `right.subtree_min_vd`
//!   cannot beat the current best).
//! - Whenever `node.vruntime > avg_vruntime`, neither `node` nor its right
//!   subtree is eligible, so we descend left (pruning immediately if
//!   `left.subtree_min_vd` cannot beat the current best).
//! - If the winner came from a subtree, we descend in O(log n) following
//!   `subtree_min_vd` (preferring `left`, then `self`, then `right`) to locate
//!   the exact lexicographic minimum `(vdeadline, vruntime, slot_idx)`.
//! - If no node satisfies `vruntime <= avg_vruntime`, we descend from `root`
//!   following `subtree_min_vd` to return the global minimum `vdeadline`.

/// Sentinel index indicating no node (null link).
pub const NONE: u16 = u16::MAX;

/// Recommended maximum runqueue arena capacity (4096 tasks per tree).
pub const MAX_RECOMMENDED_CAPACITY: usize = 4096;

/// One node in the fixed-capacity EEVDF Red-Black Tree arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RbNode {
    /// Virtual runtime (primary BST ordering key).
    pub vruntime: u64,
    /// Virtual deadline (minimized among eligible nodes).
    pub vdeadline: u64,
    /// Augmented minimum `vdeadline` across this node's entire subtree.
    pub subtree_min_vd: u64,
    /// Caller payload (e.g., task slot / task id).
    pub payload: u32,
    /// Left child arena index (`NONE` if absent).
    pub left: u16,
    /// Right child arena index (`NONE` if absent; also links free list when `!in_use`).
    pub right: u16,
    /// Parent arena index (`NONE` if root or free).
    pub parent: u16,
    /// Red-Black color (`true` = Red, `false` = Black).
    pub red: bool,
    /// Whether this arena slot is currently occupied by a live tree node.
    pub in_use: bool,
}

impl RbNode {
    /// Empty / unused arena slot constant.
    pub const EMPTY: Self = RbNode {
        vruntime: 0,
        vdeadline: u64::MAX,
        subtree_min_vd: u64::MAX,
        payload: 0,
        left: NONE,
        right: NONE,
        parent: NONE,
        red: false,
        in_use: false,
    };
}

#[derive(Clone, Copy)]
enum BestSource {
    Node(u16),
    Subtree(u16),
}

/// Zero-allocation, `u16`-indexed, subtree-augmented Red-Black Tree for EEVDF.
#[derive(Debug, Clone)]
pub struct EevdfRbTree<const N: usize> {
    nodes: [RbNode; N],
    root: u16,
    len: usize,
    /// Head of intrusive singly-linked free list (chained via `RbNode::right`).
    free_head: u16,
    /// High-water bump index of never-yet-allocated arena slots (`0..=N`).
    next_unalloc: u16,
}

impl<const N: usize> Default for EevdfRbTree<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> EevdfRbTree<N> {
    /// Creates an empty tree with fixed capacity `N`.
    ///
    /// # Panics
    /// Panics if `N >= u16::MAX as usize` (index `u16::MAX` is reserved for [`NONE`]).
    pub const fn new() -> Self {
        assert!(
            N < u16::MAX as usize,
            "EevdfRbTree capacity must be < u16::MAX"
        );
        EevdfRbTree {
            nodes: [RbNode::EMPTY; N],
            root: NONE,
            len: 0,
            free_head: NONE,
            next_unalloc: 0,
        }
    }

    /// Fixed arena capacity `N`.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Number of nodes currently stored in the tree.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if the tree contains no nodes.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns `true` if the arena is completely full.
    #[inline]
    pub const fn is_full(&self) -> bool {
        self.len == N
    }

    /// Returns `true` if `slot` is in bounds and currently holds a live node.
    #[inline]
    pub fn contains(&self, slot: u16) -> bool {
        let idx = slot as usize;
        idx < N && self.nodes[idx].in_use
    }

    /// Returns a read-only reference to the live node at `slot`, if present.
    #[inline]
    pub fn get(&self, slot: u16) -> Option<&RbNode> {
        let idx = slot as usize;
        if idx < N && self.nodes[idx].in_use {
            Some(&self.nodes[idx])
        } else {
            None
        }
    }

    /// O(1) peek of the global minimum `vdeadline` in the tree.
    #[inline]
    pub fn peek_min_vdeadline(&self) -> Option<u64> {
        if self.root == NONE {
            None
        } else {
            Some(self.nodes[self.root as usize].subtree_min_vd)
        }
    }

    /// O(log n) lookup of the minimum `vruntime` in the tree (leftmost node).
    pub fn min_vruntime(&self) -> Option<u64> {
        if self.root == NONE {
            return None;
        }
        let m = self.subtree_minimum(self.root);
        Some(self.nodes[m as usize].vruntime)
    }

    /// Clears all nodes from the tree in O(N).
    pub fn clear(&mut self) {
        for slot in self.nodes.iter_mut() {
            *slot = RbNode::EMPTY;
        }
        self.root = NONE;
        self.len = 0;
        self.free_head = NONE;
        self.next_unalloc = 0;
    }

    /// Inserts `(vruntime, vdeadline, payload)` into the tree in O(log n).
    ///
    /// Returns `Some(slot)` with the allocated arena index, or `None` if full.
    pub fn insert(&mut self, vruntime: u64, vdeadline: u64, payload: u32) -> Option<u16> {
        let slot = self.alloc_slot()?;
        self.nodes[slot as usize] = RbNode {
            vruntime,
            vdeadline,
            subtree_min_vd: vdeadline,
            payload,
            left: NONE,
            right: NONE,
            parent: NONE,
            red: true,
            in_use: true,
        };
        self.attach_node(slot);
        self.len += 1;
        Some(slot)
    }

    /// Removes the node at `slot` from the tree in O(log n), returning its `payload`.
    ///
    /// Returns `None` if `slot` is out of bounds or not in use.
    pub fn remove(&mut self, slot: u16) -> Option<u32> {
        let idx = slot as usize;
        if idx >= N || !self.nodes[idx].in_use {
            return None;
        }
        let payload = self.nodes[idx].payload;
        self.detach_node(slot);
        self.free_slot(slot);
        self.len -= 1;
        Some(payload)
    }

    /// Updates `(vruntime, vdeadline)` of an existing node at `slot` in O(log n),
    /// preserving its `slot` index and `payload`.
    ///
    /// Returns `false` if `slot` is out of bounds or not in use.
    pub fn update_key(&mut self, slot: u16, new_vruntime: u64, new_vdeadline: u64) -> bool {
        let idx = slot as usize;
        if idx >= N || !self.nodes[idx].in_use {
            return false;
        }
        if self.nodes[idx].vruntime == new_vruntime {
            // BST order unchanged: update vdeadline and propagate subtree_min_vd upward.
            if self.nodes[idx].vdeadline != new_vdeadline {
                self.nodes[idx].vdeadline = new_vdeadline;
                self.propagate_min_vd_up_early(slot);
            }
            return true;
        }
        // Detach without freeing slot, update keys, re-attach at the same slot.
        self.detach_node(slot);
        self.nodes[idx].vruntime = new_vruntime;
        self.nodes[idx].vdeadline = new_vdeadline;
        self.nodes[idx].subtree_min_vd = new_vdeadline;
        self.nodes[idx].left = NONE;
        self.nodes[idx].right = NONE;
        self.nodes[idx].parent = NONE;
        self.nodes[idx].red = true;
        self.attach_node(slot);
        true
    }

    /// Exact O(log n) EEVDF pick: returns `(slot, payload)` of the eligible
    /// node (`vruntime <= avg_vruntime`) with minimum `(vdeadline, vruntime, slot)`.
    ///
    /// If no node has `vruntime <= avg_vruntime`, falls back to the node with
    /// global minimum `(vdeadline, vruntime, slot)`. Returns `None` iff empty.
    #[inline]
    pub fn pick_earliest_eligible(&self, avg_vruntime: u64) -> Option<(u16, u32)> {
        self.pick_with_steps(avg_vruntime).0
    }

    /// Same as [`Self::pick_earliest_eligible`], also returning the exact number
    /// of tree nodes visited during the search for O(log n) scaling verification.
    pub fn pick_with_steps(&self, avg_vruntime: u64) -> (Option<(u16, u32)>, usize) {
        if self.root == NONE {
            return (None, 0);
        }

        let mut steps: usize = 0;
        let mut cur = self.root;
        let mut best: Option<(u64, BestSource)> = None;

        while cur != NONE {
            steps += 1;
            let node = &self.nodes[cur as usize];
            if node.vruntime <= avg_vruntime {
                // Entire left subtree is guaranteed eligible (vruntime <= node.vruntime <= avg).
                // Inspect left subtree before cur to preserve strict (vruntime, slot) tie-break.
                let l = node.left;
                if l != NONE {
                    let l_node = &self.nodes[l as usize];
                    let l_vd = l_node.subtree_min_vd;
                    let better = match best {
                        None => true,
                        Some((bvd, _)) => l_vd < bvd,
                    };
                    if better {
                        let src = if l_node.left == NONE && l_node.right == NONE {
                            BestSource::Node(l)
                        } else {
                            BestSource::Subtree(l)
                        };
                        best = Some((l_vd, src));
                    }
                }
                // Inspect current node itself.
                let better_self = match best {
                    None => true,
                    Some((bvd, _)) => node.vdeadline < bvd,
                };
                if better_self {
                    best = Some((node.vdeadline, BestSource::Node(cur)));
                }
                // Descend right only if right subtree can strictly improve best_vd.
                let r = node.right;
                if r == NONE {
                    break;
                }
                if let Some((bvd, _)) = best {
                    if self.nodes[r as usize].subtree_min_vd >= bvd {
                        break;
                    }
                }
                cur = r;
            } else {
                // Neither cur nor cur.right is eligible; descend left if it can beat best_vd.
                let l = node.left;
                if l == NONE {
                    break;
                }
                if let Some((bvd, _)) = best {
                    if self.nodes[l as usize].subtree_min_vd >= bvd {
                        break;
                    }
                }
                cur = l;
            }
        }

        match best {
            Some((_, BestSource::Node(idx))) => {
                (Some((idx, self.nodes[idx as usize].payload)), steps)
            }
            Some((target_vd, BestSource::Subtree(sub))) => {
                let (idx, dsteps) = self.descend_min_vd(sub, target_vd);
                (Some((idx, self.nodes[idx as usize].payload)), steps + dsteps)
            }
            None => {
                // No node satisfied vruntime <= avg_vruntime: return global min vdeadline.
                let target_vd = self.nodes[self.root as usize].subtree_min_vd;
                let (idx, dsteps) = self.descend_min_vd(self.root, target_vd);
                (Some((idx, self.nodes[idx as usize].payload)), steps + dsteps)
            }
        }
    }

    /// Verifies all Red-Black Tree invariants, BST ordering, parent links,
    /// `subtree_min_vd` augmentation, and node count.
    ///
    /// Returns `Ok(black_height)` if valid, or `Err(reason)` on any violation.
    pub fn verify_invariants(&self) -> Result<usize, &'static str> {
        let mut live_count: usize = 0;
        for slot in self.nodes.iter() {
            if slot.in_use {
                live_count += 1;
            }
        }
        if live_count != self.len {
            return Err("live node count does not match len");
        }
        if self.root == NONE {
            if self.len != 0 {
                return Err("empty root with nonzero len");
            }
            return Ok(0);
        }
        let r = &self.nodes[self.root as usize];
        if !r.in_use {
            return Err("root is not in_use");
        }
        if r.parent != NONE {
            return Err("root parent is not NONE");
        }
        if r.red {
            return Err("root is red");
        }
        let mut visited: usize = 0;
        let bh = self.verify_subtree(self.root, NONE, None, None, 0, &mut visited)?;
        if visited != self.len {
            return Err("reachable node count does not match len");
        }
        Ok(bh)
    }

    // ---- Internal arena allocator ----

    #[inline]
    fn alloc_slot(&mut self) -> Option<u16> {
        if self.free_head != NONE {
            let idx = self.free_head;
            self.free_head = self.nodes[idx as usize].right;
            Some(idx)
        } else if (self.next_unalloc as usize) < N {
            let idx = self.next_unalloc;
            self.next_unalloc += 1;
            Some(idx)
        } else {
            None
        }
    }

    #[inline]
    fn free_slot(&mut self, slot: u16) {
        self.nodes[slot as usize] = RbNode::EMPTY;
        self.nodes[slot as usize].right = self.free_head;
        self.free_head = slot;
    }

    // ---- Internal RB-tree primitives ----

    #[inline]
    fn is_red(&self, u: u16) -> bool {
        u != NONE && self.nodes[u as usize].red
    }

    #[inline]
    fn key_less(&self, a: u16, b: u16) -> bool {
        let va = self.nodes[a as usize].vruntime;
        let vb = self.nodes[b as usize].vruntime;
        va < vb || (va == vb && a < b)
    }

    #[inline]
    fn recompute_min_vd(&mut self, u: u16) {
        let n = &self.nodes[u as usize];
        let mut m = n.vdeadline;
        let l = n.left;
        let r = n.right;
        if l != NONE {
            let lv = self.nodes[l as usize].subtree_min_vd;
            if lv < m {
                m = lv;
            }
        }
        if r != NONE {
            let rv = self.nodes[r as usize].subtree_min_vd;
            if rv < m {
                m = rv;
            }
        }
        self.nodes[u as usize].subtree_min_vd = m;
    }

    /// Recomputes `subtree_min_vd` upward from `u` to root, stopping early if unchanged.
    /// Safe when only `u` (and no ancestor independently) changed.
    #[inline]
    fn propagate_min_vd_up_early(&mut self, mut u: u16) {
        while u != NONE {
            let old = self.nodes[u as usize].subtree_min_vd;
            self.recompute_min_vd(u);
            if self.nodes[u as usize].subtree_min_vd == old {
                break;
            }
            u = self.nodes[u as usize].parent;
        }
    }

    /// Unconditionally recomputes `subtree_min_vd` from `u` all the way to `root`.
    /// Used after structural deletion/splice where both `u` and an ancestor (`y`) changed.
    #[inline]
    fn propagate_min_vd_to_root(&mut self, mut u: u16) {
        while u != NONE {
            self.recompute_min_vd(u);
            u = self.nodes[u as usize].parent;
        }
    }

    #[inline]
    fn subtree_minimum(&self, mut u: u16) -> u16 {
        while self.nodes[u as usize].left != NONE {
            u = self.nodes[u as usize].left;
        }
        u
    }

    fn descend_min_vd(&self, mut cur: u16, target_vd: u64) -> (u16, usize) {
        let mut steps: usize = 0;
        loop {
            steps += 1;
            let node = &self.nodes[cur as usize];
            let l = node.left;
            if l != NONE && self.nodes[l as usize].subtree_min_vd == target_vd {
                cur = l;
            } else if node.vdeadline == target_vd {
                return (cur, steps);
            } else {
                debug_assert!(node.right != NONE);
                cur = node.right;
            }
        }
    }

    fn rotate_left(&mut self, x: u16) {
        let y = self.nodes[x as usize].right;
        debug_assert!(y != NONE);
        let beta = self.nodes[y as usize].left;
        self.nodes[x as usize].right = beta;
        if beta != NONE {
            self.nodes[beta as usize].parent = x;
        }
        let xp = self.nodes[x as usize].parent;
        self.nodes[y as usize].parent = xp;
        if xp == NONE {
            self.root = y;
        } else if x == self.nodes[xp as usize].left {
            self.nodes[xp as usize].left = y;
        } else {
            self.nodes[xp as usize].right = y;
        }
        self.nodes[y as usize].left = x;
        self.nodes[x as usize].parent = y;
        self.recompute_min_vd(x);
        self.recompute_min_vd(y);
    }

    fn rotate_right(&mut self, y: u16) {
        let x = self.nodes[y as usize].left;
        debug_assert!(x != NONE);
        let beta = self.nodes[x as usize].right;
        self.nodes[y as usize].left = beta;
        if beta != NONE {
            self.nodes[beta as usize].parent = y;
        }
        let yp = self.nodes[y as usize].parent;
        self.nodes[x as usize].parent = yp;
        if yp == NONE {
            self.root = x;
        } else if y == self.nodes[yp as usize].left {
            self.nodes[yp as usize].left = x;
        } else {
            self.nodes[yp as usize].right = x;
        }
        self.nodes[x as usize].right = y;
        self.nodes[y as usize].parent = x;
        self.recompute_min_vd(y);
        self.recompute_min_vd(x);
    }

    #[inline]
    fn transplant(&mut self, u: u16, v: u16) {
        let up = self.nodes[u as usize].parent;
        if up == NONE {
            self.root = v;
        } else if u == self.nodes[up as usize].left {
            self.nodes[up as usize].left = v;
        } else {
            self.nodes[up as usize].right = v;
        }
        if v != NONE {
            self.nodes[v as usize].parent = up;
        }
    }

    fn attach_node(&mut self, z: u16) {
        let mut y = NONE;
        let mut x = self.root;
        while x != NONE {
            y = x;
            if self.key_less(z, x) {
                x = self.nodes[x as usize].left;
            } else {
                x = self.nodes[x as usize].right;
            }
        }
        self.nodes[z as usize].parent = y;
        if y == NONE {
            self.root = z;
        } else if self.key_less(z, y) {
            self.nodes[y as usize].left = z;
        } else {
            self.nodes[y as usize].right = z;
        }
        self.nodes[z as usize].left = NONE;
        self.nodes[z as usize].right = NONE;
        self.nodes[z as usize].red = true;
        self.nodes[z as usize].subtree_min_vd = self.nodes[z as usize].vdeadline;

        // Propagate subtree_min_vd from parent upward before rotations.
        self.propagate_min_vd_up_early(y);
        self.insert_fixup(z);
    }

    fn insert_fixup(&mut self, mut z: u16) {
        while self.nodes[z as usize].parent != NONE {
            let p = self.nodes[z as usize].parent;
            if !self.nodes[p as usize].red {
                break;
            }
            let g = self.nodes[p as usize].parent;
            debug_assert!(g != NONE);
            if p == self.nodes[g as usize].left {
                let u = self.nodes[g as usize].right;
                if self.is_red(u) {
                    self.nodes[p as usize].red = false;
                    self.nodes[u as usize].red = false;
                    self.nodes[g as usize].red = true;
                    z = g;
                } else {
                    if z == self.nodes[p as usize].right {
                        z = p;
                        self.rotate_left(z);
                    }
                    let p2 = self.nodes[z as usize].parent;
                    let g2 = self.nodes[p2 as usize].parent;
                    self.nodes[p2 as usize].red = false;
                    self.nodes[g2 as usize].red = true;
                    self.rotate_right(g2);
                }
            } else {
                let u = self.nodes[g as usize].left;
                if self.is_red(u) {
                    self.nodes[p as usize].red = false;
                    self.nodes[u as usize].red = false;
                    self.nodes[g as usize].red = true;
                    z = g;
                } else {
                    if z == self.nodes[p as usize].left {
                        z = p;
                        self.rotate_right(z);
                    }
                    let p2 = self.nodes[z as usize].parent;
                    let g2 = self.nodes[p2 as usize].parent;
                    self.nodes[p2 as usize].red = false;
                    self.nodes[g2 as usize].red = true;
                    self.rotate_left(g2);
                }
            }
        }
        if self.root != NONE {
            self.nodes[self.root as usize].red = false;
        }
    }

    fn detach_node(&mut self, z: u16) {
        let mut y_orig_red = self.nodes[z as usize].red;
        let x: u16;
        let x_parent: u16;

        if self.nodes[z as usize].left == NONE {
            x = self.nodes[z as usize].right;
            x_parent = self.nodes[z as usize].parent;
            self.transplant(z, x);
            self.propagate_min_vd_to_root(x_parent);
        } else if self.nodes[z as usize].right == NONE {
            x = self.nodes[z as usize].left;
            x_parent = self.nodes[z as usize].parent;
            self.transplant(z, x);
            self.propagate_min_vd_to_root(x_parent);
        } else {
            let y = self.subtree_minimum(self.nodes[z as usize].right);
            y_orig_red = self.nodes[y as usize].red;
            x = self.nodes[y as usize].right;
            if self.nodes[y as usize].parent == z {
                x_parent = y;
            } else {
                x_parent = self.nodes[y as usize].parent;
                self.transplant(y, x);
                let zr = self.nodes[z as usize].right;
                self.nodes[y as usize].right = zr;
                self.nodes[zr as usize].parent = y;
            }
            self.transplant(z, y);
            let zl = self.nodes[z as usize].left;
            self.nodes[y as usize].left = zl;
            self.nodes[zl as usize].parent = y;
            self.nodes[y as usize].red = self.nodes[z as usize].red;
            // Recompute from x_parent up through y all the way to root.
            self.propagate_min_vd_to_root(x_parent);
        }

        self.nodes[z as usize].left = NONE;
        self.nodes[z as usize].right = NONE;
        self.nodes[z as usize].parent = NONE;
        self.nodes[z as usize].red = false;

        if !y_orig_red {
            self.delete_fixup(x, x_parent);
        }
    }

    fn delete_fixup(&mut self, mut x: u16, mut x_parent: u16) {
        while x != self.root && !self.is_red(x) {
            if x == self.nodes[x_parent as usize].left {
                let mut w = self.nodes[x_parent as usize].right;
                if self.is_red(w) {
                    self.nodes[w as usize].red = false;
                    self.nodes[x_parent as usize].red = true;
                    self.rotate_left(x_parent);
                    w = self.nodes[x_parent as usize].right;
                }
                let wl = self.nodes[w as usize].left;
                let wr = self.nodes[w as usize].right;
                if !self.is_red(wl) && !self.is_red(wr) {
                    self.nodes[w as usize].red = true;
                    x = x_parent;
                    x_parent = self.nodes[x as usize].parent;
                } else {
                    if !self.is_red(wr) {
                        if wl != NONE {
                            self.nodes[wl as usize].red = false;
                        }
                        self.nodes[w as usize].red = true;
                        self.rotate_right(w);
                        w = self.nodes[x_parent as usize].right;
                    }
                    self.nodes[w as usize].red = self.nodes[x_parent as usize].red;
                    self.nodes[x_parent as usize].red = false;
                    let wr2 = self.nodes[w as usize].right;
                    if wr2 != NONE {
                        self.nodes[wr2 as usize].red = false;
                    }
                    self.rotate_left(x_parent);
                    x = self.root;
                    break;
                }
            } else {
                let mut w = self.nodes[x_parent as usize].left;
                if self.is_red(w) {
                    self.nodes[w as usize].red = false;
                    self.nodes[x_parent as usize].red = true;
                    self.rotate_right(x_parent);
                    w = self.nodes[x_parent as usize].left;
                }
                let wl = self.nodes[w as usize].left;
                let wr = self.nodes[w as usize].right;
                if !self.is_red(wr) && !self.is_red(wl) {
                    self.nodes[w as usize].red = true;
                    x = x_parent;
                    x_parent = self.nodes[x as usize].parent;
                } else {
                    if !self.is_red(wl) {
                        if wr != NONE {
                            self.nodes[wr as usize].red = false;
                        }
                        self.nodes[w as usize].red = true;
                        self.rotate_left(w);
                        w = self.nodes[x_parent as usize].left;
                    }
                    self.nodes[w as usize].red = self.nodes[x_parent as usize].red;
                    self.nodes[x_parent as usize].red = false;
                    let wl2 = self.nodes[w as usize].left;
                    if wl2 != NONE {
                        self.nodes[wl2 as usize].red = false;
                    }
                    self.rotate_right(x_parent);
                    x = self.root;
                    break;
                }
            }
        }
        if x != NONE {
            self.nodes[x as usize].red = false;
        }
    }

    fn verify_subtree(
        &self,
        u: u16,
        expected_parent: u16,
        min_key: Option<(u64, u16)>,
        max_key: Option<(u64, u16)>,
        depth: usize,
        visited: &mut usize,
    ) -> Result<usize, &'static str> {
        if u == NONE {
            return Ok(1);
        }
        if depth > 64 {
            return Err("tree height exceeds 64 (cycle or imbalance)");
        }
        if (u as usize) >= N {
            return Err("node index out of bounds");
        }
        let n = &self.nodes[u as usize];
        if !n.in_use {
            return Err("reachable node not in_use");
        }
        if n.parent != expected_parent {
            return Err("parent pointer mismatch");
        }
        let key = (n.vruntime, u);
        if let Some(lo) = min_key {
            if key <= lo {
                return Err("BST lower bound violated");
            }
        }
        if let Some(hi) = max_key {
            if key >= hi {
                return Err("BST upper bound violated");
            }
        }
        if n.red && (self.is_red(n.left) || self.is_red(n.right)) {
            return Err("red node has red child");
        }
        *visited += 1;
        let bh_l = self.verify_subtree(n.left, u, min_key, Some(key), depth + 1, visited)?;
        let bh_r = self.verify_subtree(n.right, u, Some(key), max_key, depth + 1, visited)?;
        if bh_l != bh_r {
            return Err("black height mismatch");
        }
        let mut expected_min_vd = n.vdeadline;
        if n.left != NONE {
            let lv = self.nodes[n.left as usize].subtree_min_vd;
            if lv < expected_min_vd {
                expected_min_vd = lv;
            }
        }
        if n.right != NONE {
            let rv = self.nodes[n.right as usize].subtree_min_vd;
            if rv < expected_min_vd {
                expected_min_vd = rv;
            }
        }
        if n.subtree_min_vd != expected_min_vd {
            return Err("subtree_min_vd augmentation mismatch");
        }
        Ok(bh_l + usize::from(!n.red))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// O(n) brute-force EEVDF oracle matching exact `(vdeadline, vruntime, slot)` tie-break.
    fn oracle_pick(
        entries: &[(u16, u64, u64, u32)],
        avg_vruntime: u64,
    ) -> Option<(u16, u32)> {
        if entries.is_empty() {
            return None;
        }
        let mut best_elig: Option<(u64, u64, u16, u32)> = None;
        let mut best_all: Option<(u64, u64, u16, u32)> = None;
        for &(slot, vrt, vd, payload) in entries {
            let cand = (vd, vrt, slot, payload);
            if vrt <= avg_vruntime {
                if match best_elig {
                    None => true,
                    Some((bvd, bvrt, bslot, _)) => (vd, vrt, slot) < (bvd, bvrt, bslot),
                } {
                    best_elig = Some(cand);
                }
            }
            if match best_all {
                None => true,
                Some((bvd, bvrt, bslot, _)) => (vd, vrt, slot) < (bvd, bvrt, bslot),
            } {
                best_all = Some(cand);
            }
        }
        best_elig
            .or(best_all)
            .map(|(_, _, slot, payload)| (slot, payload))
    }

    #[test]
    fn empty_and_single_node_operations() {
        let mut tree = EevdfRbTree::<16>::new();
        assert!(tree.is_empty());
        assert_eq!(tree.len(), 0);
        assert_eq!(tree.capacity(), 16);
        assert_eq!(tree.pick_earliest_eligible(0), None);
        assert_eq!(tree.pick_with_steps(0), (None, 0));
        assert_eq!(tree.peek_min_vdeadline(), None);
        assert_eq!(tree.min_vruntime(), None);
        assert_eq!(tree.verify_invariants(), Ok(0));

        let s0 = tree.insert(100, 500, 42).unwrap();
        assert_eq!(tree.len(), 1);
        assert!(tree.contains(s0));
        assert_eq!(tree.peek_min_vdeadline(), Some(500));
        assert_eq!(tree.min_vruntime(), Some(100));
        // Eligible (100 <= 100) and fallback (100 > 50) both return s0.
        assert_eq!(tree.pick_earliest_eligible(100), Some((s0, 42)));
        assert_eq!(tree.pick_earliest_eligible(50), Some((s0, 42)));
        assert!(tree.verify_invariants().is_ok());

        // Update key preserving slot & payload.
        assert!(tree.update_key(s0, 200, 300));
        assert_eq!(tree.get(s0).unwrap().vruntime, 200);
        assert_eq!(tree.get(s0).unwrap().vdeadline, 300);
        assert_eq!(tree.peek_min_vdeadline(), Some(300));
        assert!(tree.verify_invariants().is_ok());

        assert_eq!(tree.remove(s0), Some(42));
        assert!(tree.is_empty());
        assert!(!tree.contains(s0));
        assert_eq!(tree.remove(s0), None);
        assert_eq!(tree.remove(999), None);
        assert!(!tree.update_key(s0, 1, 1));
        assert_eq!(tree.verify_invariants(), Ok(0));
    }

    #[test]
    fn boundary_u64_max_and_duplicate_vruntimes() {
        let mut tree = EevdfRbTree::<16>::new();
        let a = tree.insert(100, u64::MAX, 1).unwrap();
        let b = tree.insert(100, u64::MAX, 2).unwrap();
        let c = tree.insert(100, 500, 3).unwrap();
        let d = tree.insert(200, 100, 4).unwrap();
        assert!(tree.verify_invariants().is_ok());

        // At avg = 100: a, b, c are eligible (vruntime == 100); c wins (vd = 500).
        assert_eq!(tree.pick_earliest_eligible(100), Some((c, 3)));
        // At avg = 200: d is also eligible and wins (vd = 100).
        assert_eq!(tree.pick_earliest_eligible(200), Some((d, 4)));
        // At avg = 50: none eligible -> global min vd = d (100).
        assert_eq!(tree.pick_earliest_eligible(50), Some((d, 4)));

        // Remove c and d; only u64::MAX vdeadline nodes remain!
        assert_eq!(tree.remove(c), Some(3));
        assert_eq!(tree.remove(d), Some(4));
        assert!(tree.verify_invariants().is_ok());
        // Must still pick a (smaller slot_idx tie-break) even though vdeadline == u64::MAX!
        assert_eq!(tree.pick_earliest_eligible(100), Some((a, 1)));
        assert_eq!(tree.pick_earliest_eligible(0), Some((a, 1)));
        assert_eq!(tree.remove(a), Some(1));
        assert_eq!(tree.pick_earliest_eligible(100), Some((b, 2)));
        assert_eq!(tree.remove(b), Some(2));
        assert!(tree.is_empty());
    }

    #[test]
    fn capacity_full_and_slot_reuse() {
        let mut tree = EevdfRbTree::<8>::new();
        let mut slots = Vec::new();
        for i in 0..8u32 {
            let s = tree
                .insert(1000 - i as u64 * 10, 2000 + i as u64, i)
                .unwrap();
            slots.push(s);
        }
        assert!(tree.is_full());
        assert_eq!(tree.insert(0, 0, 99), None);
        assert!(tree.verify_invariants().is_ok());

        // Remove half and reinsert to exercise free list recycling.
        for &s in &slots[0..4] {
            assert!(tree.remove(s).is_some());
        }
        assert_eq!(tree.len(), 4);
        for i in 10..14u32 {
            assert!(tree.insert(i as u64, i as u64 + 50, i).is_some());
        }
        assert!(tree.is_full());
        assert!(tree.verify_invariants().is_ok());
    }

    #[test]
    fn randomized_50k_ops_oracle_and_invariant_stress() {
        const CAP: usize = 128;
        let mut tree = EevdfRbTree::<CAP>::new();
        let mut oracle: Vec<(u16, u64, u64, u32)> = Vec::new();
        let mut rng = XorShift64::new(0xBEEF_CAFE_2026_0001);
        let mut next_payload: u32 = 1;

        for op_idx in 0..50_000usize {
            let roll = rng.next() % 100;
            if roll < 35 && oracle.len() < CAP {
                // Insert (mix of duplicate vruntimes, wide ranges, and boundary values).
                let vrt = match rng.next() % 10 {
                    0 => 0,
                    1 => u64::MAX - 10,
                    2..=4 => (rng.next() % 16) * 100, // frequent duplicates
                    _ => rng.next() % 10_000,
                };
                let vd = match rng.next() % 12 {
                    0 => u64::MAX,
                    1 => 0,
                    _ => vrt.saturating_add(rng.next() % 4_096),
                };
                let payload = next_payload;
                next_payload = next_payload.wrapping_add(1);
                let slot = tree.insert(vrt, vd, payload).expect("not full");
                oracle.push((slot, vrt, vd, payload));
            } else if roll < 65 && !oracle.is_empty() {
                // Remove random existing element.
                let idx = (rng.next() as usize) % oracle.len();
                let (slot, _, _, payload) = oracle.swap_remove(idx);
                assert_eq!(tree.remove(slot), Some(payload));
            } else if roll < 90 && !oracle.is_empty() {
                // Update key (both same-vruntime fast path and changed-vruntime reinsert path).
                let idx = (rng.next() as usize) % oracle.len();
                let (slot, old_vrt, _, payload) = oracle[idx];
                let new_vrt = if rng.next() % 3 == 0 {
                    old_vrt
                } else {
                    rng.next() % 10_000
                };
                let new_vd = if rng.next() % 20 == 0 {
                    u64::MAX
                } else {
                    new_vrt.saturating_add(rng.next() % 4_096)
                };
                assert!(tree.update_key(slot, new_vrt, new_vd));
                oracle[idx] = (slot, new_vrt, new_vd, payload);
            } else {
                // Pick at varied avg_vruntime (below min, middle, above max, exact existing vrt).
                let avg = match rng.next() % 5 {
                    0 => 0,
                    1 => u64::MAX,
                    2 if !oracle.is_empty() => oracle[(rng.next() as usize) % oracle.len()].1,
                    _ => rng.next() % 10_000,
                };
                let got = tree.pick_earliest_eligible(avg);
                let exp = oracle_pick(&oracle, avg);
                assert_eq!(got, exp, "pick mismatch at op {op_idx}, avg={avg}");
            }

            // Always verify pick on every 5th op and invariants on every 25th op.
            if op_idx % 5 == 0 {
                let avg = rng.next() % 10_000;
                assert_eq!(
                    tree.pick_earliest_eligible(avg),
                    oracle_pick(&oracle, avg),
                    "periodic pick mismatch at op {op_idx}"
                );
            }
            if op_idx % 25 == 0 {
                tree.verify_invariants()
                    .unwrap_or_else(|e| panic!("invariant failed at op {op_idx}: {e}"));
                assert_eq!(tree.len(), oracle.len());
            }
        }

        // Final full drain verifying invariants and oracle along the way.
        tree.verify_invariants().unwrap();
        while !oracle.is_empty() {
            let avg = rng.next() % 10_000;
            let got = tree.pick_earliest_eligible(avg);
            let exp = oracle_pick(&oracle, avg);
            assert_eq!(got, exp);
            let (slot, payload) = got.unwrap();
            let pos = oracle.iter().position(|e| e.0 == slot).unwrap();
            oracle.swap_remove(pos);
            assert_eq!(tree.remove(slot), Some(payload));
        }
        assert!(tree.is_empty());
        assert_eq!(tree.verify_invariants(), Ok(0));
    }

    #[test]
    fn scaling_gate_8_vs_2048_under_3_5x() {
        // Gate from sched-rt-gfx/design.md:
        // Growing runqueue from N=8 to N=2048 mixed-weight EEVDF tasks must grow
        // pick steps by <= 3.5x (vs 256x for linear O(n) scan).
        const WEIGHTS: [u64; 7] = [128, 256, 512, 1024, 2048, 4096, 8192];
        const BASE_VRT: u64 = 100_000;
        const LAG_SPAN: u64 = 4_000;
        const BASE_SLICE: u64 = 4_000;

        fn measure_avg_steps<const N: usize>(trials: usize) -> (u64, u64) {
            let mut rng = XorShift64::new(0x5CA1_E800_0000_0000 ^ (N as u64));
            let mut total_steps: u64 = 0;
            let mut total_picks: u64 = 0;

            for _ in 0..trials {
                let mut tree = Box::new(EevdfRbTree::<N>::new());
                let mut wsum: u128 = 0;
                let mut wvrt: u128 = 0;
                for i in 0..N {
                    let w = WEIGHTS[i % WEIGHTS.len()];
                    let vrt = BASE_VRT + (rng.next() % LAG_SPAN);
                    let vslice = (BASE_SLICE * 1024 / w).max(1);
                    let vd = vrt + vslice;
                    tree.insert(vrt, vd, i as u32).unwrap();
                    wsum += w as u128;
                    wvrt += (w as u128) * (vrt as u128);
                }
                let avg_vrt = (wvrt / wsum) as u64;
                // Verify tree invariants on first trial.
                if total_picks == 0 {
                    tree.verify_invariants().unwrap();
                }
                // Run a batch of picks around weighted avg_vruntime.
                for q in 0..8u64 {
                    let probe = avg_vrt.saturating_sub(400) + q * 100;
                    let (res, steps) = tree.pick_with_steps(probe);
                    assert!(res.is_some());
                    total_steps += steps as u64;
                    total_picks += 1;
                }
            }
            (total_steps, total_picks)
        }

        let (steps_8, picks_8) = measure_avg_steps::<8>(64);
        let (steps_2048, picks_2048) = measure_avg_steps::<2048>(16);

        // Compare integer ratio: (steps_2048 / picks_2048) <= 3.5 * (steps_8 / picks_8)
        // <=> 10 * steps_2048 * picks_8 <= 35 * steps_8 * picks_2048
        let lhs = 10u128 * (steps_2048 as u128) * (picks_8 as u128);
        let rhs = 35u128 * (steps_8 as u128) * (picks_2048 as u128);
        assert!(
            lhs <= rhs,
            "O(log n) scaling gate violated: N=8 avg={}.{:02}, N=2048 avg={}.{:02}, ratio={}.{:02}x > 3.50x",
            steps_8 / picks_8,
            (steps_8 * 100 / picks_8) % 100,
            steps_2048 / picks_2048,
            (steps_2048 * 100 / picks_2048) % 100,
            (steps_2048 * picks_8 * 100) / (steps_8 * picks_2048) / 100,
            (steps_2048 * picks_8 * 100) / (steps_8 * picks_2048) % 100,
        );
    }
}
