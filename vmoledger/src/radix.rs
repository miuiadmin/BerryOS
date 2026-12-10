//! 稀疏基数树（XArray 同形）索引：`usize` 键 → 定长槽 `V`。
//!
//! **动机**（W1-4 / 架构审计 C3）：[`crate::PageLedger`] 的记账面是稠密
//! `Vec<u64>`，建账即按页数整段预留——8B/页，1TiB 的 VMO 一建就要 2GiB
//! 元数据，大而稀疏的 VMO 根本建不出来。本模块把「页号 → 槽」换成按需
//! 长节点的基数树：内存正比于**在册的页**，与 VMO 容量无关。
//!
//! 形状（Linux XArray 的 64 位形同律）：
//! - 每层 64 叉（[`FANOUT_BITS`] = 6）：叶 = `[V; 64]`（`V` 为 8 字节槽时恰
//!   512B，落内核 slab 的 512 档），枝 = `[Option<Node>; 64]`（1KiB，1024
//!   档）。每个节点恰一次堆分配，零 `unsafe`、零标签指针。
//! - **动态高度**（[`Radix::height`]）：空树零节点；只用到低页号就只有矮
//!   树。键抬高才长根，高键清空后根随之下沉（XArray `radix_tree_extend` /
//!   `radix_tree_shrink` 同律）。满高 [`MAX_HEIGHT`] = ⌈64/6⌉ = 11 层，覆盖
//!   整个 `usize` 键域。
//! - 每层跨度：1 层 = 64 键（页粒度即 256KiB）、2 层 = 4096 键（16MiB）、
//!   3 层 = 2^18 键（1GiB）。2MiB 区间不跨 2 层枝、1GiB 区间不跨 3 层枝，
//!   大页切分（W1-4 下一刀）按叶块对齐即可。
//!
//! 规范形不变量（随机对拍逐步核对，见 `tests/sparse_oracle_sparse.rs`）：
//! - **I1** `height == 0 ⇔ 根空 ⇔ 零项`；`height == 1` 根即叶，`≥ 2` 根是枝。
//! - **I2** 项清空即回收节点：树上没有空枝，也没有「填过又清空」的空叶
//!   （[`Radix::reserve`] 刚落下、等调用方填的空叶除外）。
//! - **I3** 根枝至少有一个非 0 号槽的子（只剩 0 号槽即下沉）⇔ 高度等于
//!   恰容下最大键的最小层数。
//! - **I4** `len()` 等于升序遍历的项数。
//!
//! 失败面纪律（「先查后动——不留半截副作用」）：会分配的只有 [`Radix::set`]
//! 与两个预留入口，三者**失败零副作用**（离线建好链再一次接上；区间预留
//! 失败即回收本次落下的空叶、下沉偏高的根）。[`Radix::update`] 零分配：
//! 键的叶不在就返 `None`，不隐式长树。调用方据此保住「预留之后落账不可
//! 失败」的契约——kernel 臂的次序是资格判、预留、出物理页、落账，落账
//! 这一步不许再冒出内存分配失败把已出的页漏掉。

#[cfg(not(test))]
use alloc::boxed::Box;
#[cfg(not(test))]
use alloc::vec::Vec;

use crate::VmoError;

/// 每层槽数的以 2 为底对数：64 叉。
pub const FANOUT_BITS: u32 = 6;
/// 每层槽数。
pub const FANOUT: usize = 1 << FANOUT_BITS;
const MASK: usize = FANOUT - 1;
/// 覆盖整个 `usize` 键域所需的层数：⌈64/6⌉ = 11。
pub const MAX_HEIGHT: u8 = ((usize::BITS + FANOUT_BITS - 1) / FANOUT_BITS) as u8;
const DEPTH: usize = MAX_HEIGHT as usize;

/// 树里存的槽：`Copy` 定长值，`Default` 即「空」。
pub trait Entry: Copy + Default + PartialEq {
    /// 是否空槽（= `default()`）。
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl<T: Copy + Default + PartialEq> Entry for T {}

/// 叶：64 个槽。
type Leaf<V> = [V; FANOUT];
/// 枝：64 个子节点位。
type Branch<V> = [Option<Node<V>>; FANOUT];

#[derive(Debug)]
enum Node<V> {
    Leaf(Box<Leaf<V>>),
    Branch(Box<Branch<V>>),
}

#[inline]
fn leaf_is_empty<V: Entry>(leaf: &Leaf<V>) -> bool {
    leaf.iter().all(|s| s.is_empty())
}

#[inline]
fn branch_is_empty<V>(branch: &Branch<V>) -> bool {
    branch.iter().all(Option::is_none)
}

/// 树的节点统计（内存占用的自证面）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TreeStats {
    /// 叶节点数。
    pub leaves: usize,
    /// 枝节点数。
    pub branches: usize,
}

/// `level` 层上键 `idx` 落的槽号。
#[inline]
fn slot_of(idx: usize, level: u8) -> usize {
    (idx >> (FANOUT_BITS * (level - 1) as u32)) & MASK
}

/// `level` 层节点里每个槽覆盖的键跨度：64^(level−1)。
#[inline]
fn stride(level: u8) -> usize {
    1usize << (FANOUT_BITS * (level - 1) as u32)
}

/// 恰容下键 `idx` 的最小层数（键 0 起至少 1 层）。
#[inline]
pub fn height_for(idx: usize) -> u8 {
    let bits = usize::BITS - idx.leading_zeros();
    ((bits + FANOUT_BITS - 1) / FANOUT_BITS).max(1) as u8
}

/// 键 `idx` 是否落在 `height` 层树覆盖的范围内（`idx < 64^height`）。范围外
/// 的键一律读空、写要先长树——根是叶的时候尤其要查，否则 `idx & 63` 会串到
/// 别的键上。
#[inline]
fn covers(height: u8, idx: usize) -> bool {
    height >= MAX_HEIGHT || idx >> (FANOUT_BITS * height as u32) == 0
}

/// 故障注入钩子（仅测试构建）：让接下来第 n 次节点分配失败。
#[cfg(test)]
pub(crate) mod fail {
    use core::cell::Cell;

    thread_local! {
        static FAIL_NEXT: Cell<usize> = const { Cell::new(0) };
    }

    /// 接下来第 `n` 次节点分配返回 `NoMem`（1 = 下一次）。
    pub(crate) fn schedule(n: usize) {
        FAIL_NEXT.with(|c| c.set(n));
    }

    /// 本次分配是否该失败；倒计数到 1 的那一次失败。
    pub(crate) fn take_scheduled() -> bool {
        FAIL_NEXT.with(|c| {
            let n = c.get();
            if n > 0 {
                c.set(n - 1);
            }
            n == 1
        })
    }
}

/// 单次分配的定长节点（`Box::try_new` 尚未稳定）：先 try 预留恰 `N` 个元素
/// 再装箱，装箱不再分配。任何一步失败都零副作用。
fn alloc_array<T, const N: usize>(fill: impl FnMut() -> T) -> Result<Box<[T; N]>, VmoError> {
    #[cfg(test)]
    if fail::take_scheduled() {
        return Err(VmoError::NoMem);
    }
    let mut v = Vec::new();
    v.try_reserve_exact(N).map_err(|_| VmoError::NoMem)?;
    v.extend(core::iter::repeat_with(fill).take(N));
    // 长度恰为 N：定长转换实际到不了失败臂，留作防御。
    v.into_boxed_slice().try_into().map_err(|_| VmoError::NoMem)
}

fn alloc_leaf<V: Entry>() -> Result<Box<Leaf<V>>, VmoError> {
    alloc_array(V::default)
}

fn alloc_branch<V>() -> Result<Box<Branch<V>>, VmoError> {
    alloc_array(|| None)
}

/// 离线建一条沿 `idx` 路径的节点链，顶层在 `level` 层，底层是叶。任何一次
/// 分配失败都整链丢弃——调用方的树不被触碰。
fn alloc_chain<V: Entry>(idx: usize, level: u8) -> Result<Node<V>, VmoError> {
    if level <= 1 {
        return Ok(Node::Leaf(alloc_leaf::<V>()?));
    }
    let mut branch = alloc_branch::<V>()?;
    branch[slot_of(idx, level)] = Some(alloc_chain::<V>(idx, level - 1)?);
    Ok(Node::Branch(branch))
}

/// 摘掉 `slot` 里沿 `idx` 路径变空的节点；返回该槽的子树是否已空（由上
/// 一层摘）。递归深度 ≤ [`MAX_HEIGHT`]。
fn prune_in<V: Entry>(slot: &mut Option<Node<V>>, idx: usize, level: u8) -> bool {
    let Some(node) = slot.as_mut() else { return true };
    if level > 1 {
        let Node::Branch(b) = node else { return false };
        let child = &mut b[slot_of(idx, level)];
        let child_gone = prune_in(child, idx, level - 1);
        if child_gone {
            *child = None;
        }
        return match slot.as_mut() {
            Some(Node::Branch(b)) => branch_is_empty(b),
            _ => false,
        };
    }
    match node {
        Node::Leaf(l) => leaf_is_empty(l),
        Node::Branch(_) => false,
    }
}

/// 把 `node` 挂到 `branch` 沿 0 号槽的最底一层的 0 号槽上（新包出来的各层
/// 只有 0 号槽相连，最底层的 0 号槽空着等旧根）。递归深度 ≤ [`MAX_HEIGHT`]。
fn hang_lowest<V>(branch: &mut Branch<V>, node: Option<Node<V>>) {
    match branch[0].as_mut() {
        Some(Node::Branch(child)) => hang_lowest(child, node),
        _ => branch[0] = node,
    }
}

/// 迭代器栈的一格：沿路径下行时某一层的节点位置。
#[derive(Clone, Copy)]
struct Frame<'a, V> {
    node: &'a Node<V>,
    /// 本节点覆盖的键区间起点（按跨度对齐）。
    base: usize,
    /// 游标：下一个要看的槽。
    slot: usize,
}

/// 升序遍历非空项 `(键, &槽)`；按节点结构跳空子树——键相隔再远，代价也
/// 只正比于实际走过的节点加交出的项。
pub struct Iter<'a, V: 'a> {
    stack: [Option<Frame<'a, V>>; DEPTH],
    depth: usize,
    height: u8,
    first: usize,
    last: usize,
    done: bool,
}

impl<'a, V: Entry> Iter<'a, V> {
    fn new(tree: &'a Radix<V>, first: usize, last: usize) -> Self {
        let mut it = Self {
            stack: [const { None }; DEPTH],
            depth: 0,
            height: tree.height,
            first,
            last,
            done: true,
        };
        if first > last || tree.height == 0 || !covers(tree.height, first) {
            return it;
        }
        let Some(root) = tree.root.as_ref() else { return it };
        it.stack[0] = Some(Frame { node: root, base: 0, slot: slot_of(first, it.height) });
        it.depth = 1;
        // 沿 first 的路径下钻；路径上没有子节点就停在那层（空槽由 next 推进）。
        while it.depth < it.height as usize {
            let Some(f) = it.stack[it.depth - 1] else { break };
            let Node::Branch(b) = f.node else { break };
            let Some(child) = b[f.slot].as_ref() else { break };
            // 子节点在 `level` 层；父层每个槽跨 64^level 个键。
            let level = it.height - it.depth as u8;
            it.stack[it.depth] = Some(Frame {
                node: child,
                base: f.base + f.slot * stride(level + 1),
                slot: slot_of(first, level),
            });
            it.depth += 1;
        }
        it.done = false;
        it
    }

    /// 回溯到最近一个还有后继槽的祖先。
    fn advance(&mut self) {
        while self.depth > 0 {
            let top = self.depth - 1;
            let f = self.stack[top].as_mut().expect("stack depth matches pushed frames");
            f.slot += 1;
            if f.slot < FANOUT {
                return;
            }
            self.stack[top] = None;
            self.depth -= 1;
        }
        self.done = true;
    }
}

impl<'a, V: Entry> Iterator for Iter<'a, V> {
    type Item = (usize, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        while !self.done {
            let f = match self.stack[self.depth - 1] {
                Some(f) => f,
                None => {
                    self.done = true;
                    break;
                },
            };
            match f.node {
                Node::Branch(b) => match b[f.slot].as_ref() {
                    Some(child) => {
                        let level = self.height - self.depth as u8;
                        self.stack[self.depth] = Some(Frame {
                            node: child,
                            base: f.base + f.slot * stride(level + 1),
                            slot: 0,
                        });
                        self.depth += 1;
                    },
                    None => self.advance(),
                },
                Node::Leaf(l) => {
                    // `f` 是栈格的拷贝：游标用局部量推进，并同步写回栈格。
                    let mut i = f.slot;
                    while i < FANOUT {
                        let idx = f.base + i;
                        if idx > self.last {
                            self.done = true;
                            return None;
                        }
                        self.stack[self.depth - 1]
                            .as_mut()
                            .expect("current frame is pushed")
                            .slot = i + 1;
                        if idx >= self.first && !l[i].is_empty() {
                            return Some((idx, &l[i]));
                        }
                        i += 1;
                    }
                    self.advance();
                },
            }
        }
        None
    }
}

fn count_nodes<V>(node: &Node<V>) -> (usize, usize) {
    match node {
        Node::Leaf(_) => (1, 0),
        Node::Branch(b) => b.iter().flatten().fold((0, 1), |(l, n), c| {
            let (cl, cn) = count_nodes(c);
            (l + cl, n + cn)
        }),
    }
}

/// 闭区间 `[first, last]` 覆盖的叶块起点（64 的倍数），末块可越过 `last`。
fn chunk_bases(first: usize, last: usize) -> impl Iterator<Item = usize> {
    let mut base = first & !MASK;
    let mut done = false;
    core::iter::from_fn(move || {
        if done || base > last {
            return None;
        }
        let cur = base;
        match base.checked_add(FANOUT) {
            Some(next) => base = next,
            None => done = true,
        }
        Some(cur)
    })
}

/// 稀疏基数树：`usize` 键 → `V`。
pub struct Radix<V> {
    /// 0 = 空树；1 = 根是叶；≥ 2 = 根是第 `height` 层的枝。
    height: u8,
    root: Option<Node<V>>,
    /// 非空项数。
    entries: usize,
}

impl<V: Entry> Default for Radix<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V: Entry> Radix<V> {
    /// 空树（零分配）。
    pub const fn new() -> Self {
        Self { height: 0, root: None, entries: 0 }
    }

    /// 非空项数。
    pub fn len(&self) -> usize {
        self.entries
    }

    /// 是否零项。
    pub fn is_empty(&self) -> bool {
        self.entries == 0
    }

    /// 当前层数（0 = 空树）。规范形下等于「恰容下最大键的最小层数」。
    pub fn height(&self) -> u8 {
        self.height
    }

    fn leaf_of(&self, idx: usize) -> Option<&Leaf<V>> {
        if !covers(self.height, idx) {
            return None;
        }
        let mut node = self.root.as_ref()?;
        let mut level = self.height;
        while level > 1 {
            let Node::Branch(b) = node else {
                debug_assert!(false, "radix structure: branch expected at level {level}");
                return None;
            };
            node = b[slot_of(idx, level)].as_ref()?;
            level -= 1;
        }
        match node {
            Node::Leaf(l) => Some(l),
            Node::Branch(_) => {
                debug_assert!(false, "radix structure: leaf expected at level 1");
                None
            },
        }
    }

    /// 读键 `idx`；没登记过 = `V::default()`。零分配。
    pub fn get(&self, idx: usize) -> V {
        self.leaf_of(idx).map_or_else(V::default, |l| l[idx & MASK])
    }

    /// 键上是否有非空项。
    pub fn contains(&self, idx: usize) -> bool {
        !self.get(idx).is_empty()
    }

    /// 改写已占位键的槽（零分配）：键的叶不在 → `None`、闭包不跑。闭包把
    /// 槽写成空 = 项注销，随之变空的叶与枝立即回收。
    pub fn update<R>(&mut self, idx: usize, f: impl FnOnce(&mut V) -> R) -> Option<R> {
        if !covers(self.height, idx) {
            return None;
        }
        let mut node = self.root.as_mut()?;
        let mut level = self.height;
        while level > 1 {
            let Node::Branch(b) = node else {
                debug_assert!(false, "radix structure: branch expected at level {level}");
                return None;
            };
            node = b[slot_of(idx, level)].as_mut()?;
            level -= 1;
        }
        let Node::Leaf(leaf) = node else {
            debug_assert!(false, "radix structure: leaf expected at level 1");
            return None;
        };
        let slot = &mut leaf[idx & MASK];
        let was_empty = slot.is_empty();
        let out = f(slot);
        if was_empty == slot.is_empty() {
            return Some(out);
        }
        if was_empty {
            self.entries += 1;
        } else {
            self.entries -= 1;
            self.prune(idx);
        }
        Some(out)
    }

    /// 写键 `idx`，返回旧值。键的叶不在时长树——可失败（`NoMem`），**失败
    /// 零副作用**；已预留或已占位的键走这条不分配。写空值等于 [`Self::take`]。
    pub fn set(&mut self, idx: usize, v: V) -> Result<V, VmoError> {
        if v.is_empty() {
            return Ok(self.take(idx));
        }
        let mut new = Some(v);
        if let Some(old) =
            self.update(idx, |s| core::mem::replace(s, new.take().expect("closure runs once")))
        {
            return Ok(old);
        }
        let leaf = self.ensure_leaf(idx)?;
        let old = core::mem::replace(
            &mut leaf[idx & MASK],
            new.take().expect("update did not run, value still held"),
        );
        debug_assert!(old.is_empty(), "a freshly created leaf holds no entry");
        self.entries += 1;
        Ok(old)
    }

    /// 注销键 `idx`，返回旧值。零分配；随之变空的叶与枝回收、偏高的根下沉。
    pub fn take(&mut self, idx: usize) -> V {
        let mut old = V::default();
        self.update(idx, |s| old = core::mem::replace(s, V::default()));
        old
    }

    /// 清空整棵树。
    pub fn clear(&mut self) {
        self.root = None;
        self.height = 0;
        self.entries = 0;
    }

    /// 保证之后对 `idx` 的 [`Self::update`] / [`Self::set`] 不再分配。
    /// 可失败，失败零副作用。
    pub fn reserve_one(&mut self, idx: usize) -> Result<(), VmoError> {
        self.ensure_leaf(idx).map(|_| ())
    }

    /// 保证闭区间 `[first, last]` 内每个键之后都能零分配地写。可失败；失败
    /// 时本次落下的空叶全部回收（树回到调用前的规范形）。
    ///
    /// 注意：回收认的是「区间里的空叶」，不是「本次落下的叶」。区间内若有此前
    /// 预留而未填的空叶（规范形 I2 允许的那种），失败时会被一并回收，先前的
    /// 预留随之失效（2026-12-08 巡检实测：先 `reserve(0, 63)`、再让
    /// `reserve(0, 300)` 半途失败，第一份预留就没了）。照「预留 → 立即填」
    /// 落账、不跨调用攒预留的使用方碰不到；要跨调用攒预留，得自己保证后一次
    /// 预留不失败。只回收本次落下的叶要另加一份记账，归设计裁。
    pub fn reserve(&mut self, first: usize, last: usize) -> Result<(), VmoError> {
        if first > last {
            return Ok(());
        }
        for base in chunk_bases(first, last) {
            if let Err(e) = self.ensure_leaf(base) {
                for b in chunk_bases(first, last) {
                    if self.leaf_of(b).is_some_and(leaf_is_empty) {
                        self.prune(b);
                    }
                }
                return Err(e);
            }
        }
        Ok(())
    }

    /// 长到能放下 `idx` 的叶并返回它。根的加高与路径的补齐都要分配；任何
    /// 一步失败，偏高的根当场下沉——树回到调用前的规范形。
    fn ensure_leaf(&mut self, idx: usize) -> Result<&mut Leaf<V>, VmoError> {
        if let Err(e) = self.fill_path(idx) {
            self.shrink();
            return Err(e);
        }
        let mut node = self.root.as_mut().expect("root exists after fill_path");
        let mut level = self.height;
        while level > 1 {
            let Node::Branch(b) = node else { return Err(VmoError::NoMem) };
            node = b[slot_of(idx, level)].as_mut().expect("path was just filled");
            level -= 1;
        }
        match node {
            Node::Leaf(l) => Ok(l),
            Node::Branch(_) => Err(VmoError::NoMem),
        }
    }

    /// 把 `idx` 路径上缺的节点补齐（可失败；与取叶分两段，借用在失败臂前
    /// 已全部结束）。
    fn fill_path(&mut self, idx: usize) -> Result<(), VmoError> {
        self.grow(idx)?;
        let mut node = self.root.as_mut().expect("root exists after grow");
        let mut level = self.height;
        while level > 1 {
            let Node::Branch(b) = node else { return Err(VmoError::NoMem) };
            if b[slot_of(idx, level)].is_none() {
                b[slot_of(idx, level)] = Some(alloc_chain(idx, level - 1)?);
            }
            node = b[slot_of(idx, level)].as_mut().expect("child just placed");
            level -= 1;
        }
        Ok(())
    }

    /// 根加高到恰容下 `idx`：新层离线串成链后一次接上。
    fn grow(&mut self, idx: usize) -> Result<(), VmoError> {
        let need = height_for(idx);
        if need <= self.height {
            return Ok(());
        }
        if self.height == 0 {
            self.root = Some(alloc_chain(idx, need)?);
            self.height = need;
            return Ok(());
        }
        let mut chain: Option<Node<V>> = None;
        for _ in self.height..need {
            let mut b = alloc_branch::<V>()?;
            b[0] = chain.take();
            chain = Some(Node::Branch(b));
        }
        let Some(Node::Branch(mut top)) = chain else { return Err(VmoError::NoMem) };
        // 旧根挂到新链的最底层：沿 0 号槽走到底才是它的去处。挂到顶层会把
        // 中间各层顶掉——树高标签与实际结构不符，白分配的层当场被丢。
        hang_lowest(&mut top, self.root.take());
        self.root = Some(Node::Branch(top));
        self.height = need;
        Ok(())
    }

    /// `idx` 的项刚被清空：回收因此变空的叶/枝，根随之下沉。
    fn prune(&mut self, idx: usize) {
        if self.height == 0 {
            return;
        }
        if prune_in(&mut self.root, idx, self.height) {
            self.root = None;
            self.height = 0;
            return;
        }
        self.shrink();
    }

    /// 根枝只剩 0 号槽有子（或已空）→ 根下沉，直到规范形。
    fn shrink(&mut self) {
        while self.height >= 2 {
            let only_slot0 = match self.root.as_ref() {
                Some(Node::Branch(b)) => b[1..].iter().all(Option::is_none),
                _ => false,
            };
            if !only_slot0 {
                return;
            }
            let next = match self.root.as_mut() {
                Some(Node::Branch(b)) => b[0].take(),
                _ => return,
            };
            match next {
                Some(child) => self.root = Some(child),
                None => {
                    self.root = None;
                    self.height = 0;
                },
            }
            self.height -= 1;
        }
    }

    /// 升序遍历全部非空项。
    pub fn iter(&self) -> Iter<'_, V> {
        Iter::new(self, 0, usize::MAX)
    }

    /// 升序遍历闭区间 `[first, last]` 内的非空项（`first > last` = 空）。
    pub fn range(&self, first: usize, last: usize) -> Iter<'_, V> {
        Iter::new(self, first, last)
    }

    /// 节点数（遍历整棵树，O(节点数)）。
    pub fn stats(&self) -> TreeStats {
        let (leaves, branches) = match self.root.as_ref() {
            Some(n) => count_nodes(n),
            None => (0, 0),
        };
        TreeStats { leaves, branches }
    }

    /// 节点占用的堆字节数（不含树头）。
    pub fn bytes(&self) -> usize {
        let s = self.stats();
        s.leaves * core::mem::size_of::<Leaf<V>>()
            + s.branches * core::mem::size_of::<Branch<V>>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::fmt::Debug;
    use std::collections::BTreeMap;

    fn splitmix64(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// 规范形审计：返回 `(空节点数, 层型错位数)`。
    fn audit<V: Entry>(node: &Node<V>, level: u8) -> (usize, usize) {
        match (node, level) {
            (Node::Leaf(l), 1) => (usize::from(leaf_is_empty(l)), 0),
            (Node::Branch(b), n) if n >= 2 => b.iter().flatten().fold(
                (usize::from(branch_is_empty(b)), 0),
                |(e, m), c| {
                    let (ce, cm) = audit(c, n - 1);
                    (e + ce, m + cm)
                },
            ),
            _ => (0, 1),
        }
    }

    /// 规范形四律 + 与模型逐键对拍。
    fn check<V: Entry + Debug>(tree: &Radix<V>, model: &BTreeMap<usize, V>, step: usize) {
        assert_eq!(tree.len(), model.len(), "I4 len, step {step}");
        let want_h = model.keys().next_back().map_or(0, |k| height_for(*k));
        assert_eq!(tree.height(), want_h, "I3 height, step {step}");
        match tree.root.as_ref() {
            None => assert_eq!(tree.height(), 0, "I1, step {step}"),
            Some(Node::Leaf(_)) => assert_eq!(tree.height(), 1, "I1, step {step}"),
            Some(Node::Branch(b)) => {
                assert!(tree.height() >= 2, "I1, step {step}");
                assert!(
                    b[1..].iter().any(Option::is_some),
                    "I3 root branch keeps a non-zero slot, step {step}"
                );
            },
        }
        let (empty, misfit) = tree.root.as_ref().map_or((0, 0), |n| audit(n, tree.height));
        assert_eq!((empty, misfit), (0, 0), "I1/I2 canonical form, step {step}");
        // 覆盖范围外的第一个键：读空（不串位到叶内别的槽）。
        let h = tree.height() as u32;
        if h < MAX_HEIGHT as u32 {
            assert_eq!(tree.get(64usize.pow(h)), V::default(), "first uncovered key reads empty, step {step}");
        }
        let got: Vec<(usize, V)> = tree.iter().map(|(k, v)| (k, *v)).collect();
        let want: Vec<(usize, V)> = model.iter().map(|(k, v)| (*k, *v)).collect();
        assert_eq!(got, want, "iteration order, step {step}");
        for (k, v) in model {
            assert_eq!(tree.get(*k), *v, "get({k}), step {step}");
        }
    }

    #[test]
    fn layout_is_pinned() {
        assert_eq!(core::mem::size_of::<Leaf<u64>>(), 512, "leaf sits in the 512 slab class");
        assert_eq!(core::mem::size_of::<Branch<u64>>(), 1024, "branch sits in the 1024 class");
        assert_eq!(core::mem::size_of::<Node<u64>>(), 16, "child slot = tag + pointer");
        assert_eq!(core::mem::size_of::<Leaf<u32>>(), 256);
        assert_eq!(MAX_HEIGHT, 11, "64^11 covers the whole usize key domain");
        assert_eq!((height_for(0), height_for(63), height_for(64)), (1, 1, 2));
        assert_eq!(height_for(64usize.pow(10)), 11);
        assert_eq!(height_for(64usize.pow(10) - 1), 10);
        assert_eq!(height_for(usize::MAX), 11);
        assert_eq!((stride(1), stride(2), stride(3)), (1, 64, 4096));
    }

    #[test]
    fn empty_tree_allocates_nothing() {
        let mut tree: Radix<u64> = Radix::new();
        assert!(tree.is_empty());
        assert_eq!(tree.height(), 0);
        assert_eq!(tree.stats(), TreeStats::default());
        assert_eq!(tree.bytes(), 0);
        assert_eq!(tree.get(1 << 50), 0);
        assert_eq!(tree.iter().count(), 0);
        assert_eq!(tree.take(7), 0);
        check(&tree, &BTreeMap::new(), 0);
    }

    #[test]
    fn sparse_far_keys_stay_tiny_and_collapse_back() {
        let mut tree = Radix::new();
        tree.set(0, 1).unwrap();
        tree.set(63, 2).unwrap();
        assert_eq!(tree.height(), 1);
        // 根是叶时，范围外的键不许串位到 `idx & 63`：读空、update 不跑。
        assert_eq!(tree.update(64, |_s: &mut u64| panic!("update beyond coverage must not run")), None);
        assert_eq!(tree.update(1 << 36, |_s: &mut u64| panic!("update beyond coverage must not run")), None);
        assert_eq!((tree.get(64), tree.get(63)), (0, 2));
        tree.set(64, 3).unwrap();
        assert_eq!(tree.height(), 2);
        // 256TiB 处的一页：升高到 7 层。节点数恰等于在册键的各级前缀去重数
        // 之和——3 个叶块，枝 = 根 1 个 + 2 到 6 层各 2 个。
        tree.set(1 << 36, 4).unwrap();
        assert_eq!(tree.height(), 7);
        assert_eq!(tree.len(), 4);
        assert_eq!(tree.stats(), TreeStats { leaves: 3, branches: 11 }, "nodes track live keys only");
        assert_eq!(tree.bytes(), 11 * 1024 + 3 * 512);
        assert_eq!(tree.get(1 << 36), 4);
        assert_eq!(tree.get(1 << 36 + 1), 0);
        assert_eq!(tree.range(0, 63).map(|(k, _)| k).collect::<Vec<_>>(), vec![0, 63]);
        // 高键清空 → 根逐层下沉回 2 层；全部清空 → 零节点。
        assert_eq!(tree.take(1 << 36), 4);
        assert_eq!(tree.height(), 2);
        for k in [0, 63, 64] {
            tree.take(k);
        }
        assert!(tree.is_empty());
        assert_eq!(tree.height(), 0);
        assert_eq!(tree.stats(), TreeStats::default());
        // 同一棵树逐步过规范形核对：高键落下、根加高、根下沉各查一遍。
        let mut tree = Radix::new();
        let mut model = BTreeMap::new();
        for k in [0usize, 63, 64, 1 << 36, (1 << 40) + 5, 1 << 60] {
            tree.set(k, k as u64 + 1).unwrap();
            model.insert(k, k as u64 + 1);
            check(&tree, &model, k % 7);
        }
        // 节点数 = 在册键的各级前缀去重数之和：5 个叶块；枝 = 根 1 个 +
        // 2 到 6 层各 4 个 + 7 到 10 层各 2 个 = 29。
        assert_eq!(tree.stats(), TreeStats { leaves: 5, branches: 29 });
        for k in [1usize << 36, 64, 1 << 60, (1 << 40) + 5, 0, 63] {
            tree.take(k);
            model.remove(&k);
            check(&tree, &model, 99);
        }
        check(&tree, &model, 100);
    }

    #[test]
    fn update_never_grows_and_take_prunes_empty_leaves() {
        let mut tree = Radix::new();
        // update 只认已占位的键：空树上任何键都返 None、不分配。
        assert_eq!(tree.update(5, |s: &mut u64| *s = 9), None);
        assert_eq!(tree.stats(), TreeStats::default());
        tree.reserve(128, 191).unwrap();
        assert_eq!(tree.stats().leaves, 1, "range reserve drops a single leaf chunk");
        assert_eq!(tree.update(130, |s| *s = 7), Some(()));
        assert_eq!(tree.get(130), 7);
        // 预留落下的叶，其中的项清空后即回收。
        assert_eq!(tree.take(130), 7);
        assert_eq!(tree.stats(), TreeStats::default());
        // 预留空区间是空操作。
        tree.reserve(9, 3).unwrap();
        assert_eq!(tree.stats(), TreeStats::default());
    }

    #[test]
    fn matches_btree_model_over_6000_steps() {
        const STEPS: usize = 6_000;
        let mut tree: Radix<u64> = Radix::new();
        let mut model: BTreeMap<usize, u64> = BTreeMap::new();
        let mut rng = 0x5eed_0000_0000_0042u64;
        let mut max_height = 0;
        let (mut sets, mut takes, mut far) = (0, 0, 0);
        for step in 0..STEPS {
            let roll = splitmix64(&mut rng) % 100;
            // 键的取法与操作种类无关：七成落在低 4K（逼出叶内密集与跨叶），
            // 三成撒到全域高位（逼出根加高、多层下沉）。
            let key = if splitmix64(&mut rng) % 10 < 7 {
                (splitmix64(&mut rng) % 4_096) as usize
            } else {
                ((splitmix64(&mut rng) >> 4) as usize & !MASK) | (splitmix64(&mut rng) as usize & MASK)
            };
            if roll < 55 {
                let v = splitmix64(&mut rng) | 1;
                assert_eq!(tree.set(key, v).unwrap(), model.insert(key, v).unwrap_or(0), "set, step {step}");
                sets += 1;
                far += usize::from(key >= 4_096);
            } else if roll < 90 {
                assert_eq!(tree.take(key), model.remove(&key).unwrap_or(0), "take, step {step}");
                takes += 1;
            } else if let Some(v) = model.get_mut(&key) {
                *v = v.wrapping_add(1);
                assert_eq!(tree.update(key, |s| *s = s.wrapping_add(1)), Some(()));
            }
            max_height = max_height.max(tree.height());
            // 每步轻核（项数、树高、刚碰过的键）；全量规范形核对每 64 步一次
            // ——本包在 Miri 门名单里，逐步全核的代价吃不消。
            assert_eq!(tree.len(), model.len(), "I4 len, step {step}");
            assert_eq!(
                tree.height(),
                model.keys().next_back().map_or(0, |k| height_for(*k)),
                "I3 height, step {step}"
            );
            assert_eq!(tree.get(key), model.get(&key).copied().unwrap_or(0), "get({key}), step {step}");
            if step % 64 == 63 {
                check(&tree, &model, step);
            }
        }
        // 序列真的走遍了高键与清空路径，才有对拍的意义。远键最高 60 位，
        // 树高到过 10 层。
        assert!(
            far > 500 && takes > 1_500 && max_height >= 10,
            "far keys {far}, takes {takes}, max height {max_height}, sets {sets}"
        );
        // 清空到底：节点一个不剩。
        for (n, k) in model.keys().copied().collect::<Vec<_>>().into_iter().enumerate() {
            tree.take(k);
            model.remove(&k);
            if n % 97 == 96 {
                check(&tree, &model, STEPS + n);
            }
        }
        check(&tree, &model, STEPS);
        assert_eq!(tree.stats(), TreeStats::default());
    }

    #[test]
    fn range_iteration_is_inclusive_and_ordered() {
        let mut tree = Radix::new();
        // 值取「键 + 7」：0 是空槽哨兵，不能拿来当键 0 的值。
        for k in [0usize, 5, 63, 64, 100, 4_095, 4_096, 1 << 40, usize::MAX] {
            tree.set(k, (k as u64).wrapping_add(7)).unwrap();
        }
        let model: BTreeMap<usize, u64> =
            [0usize, 5, 63, 64, 100, 4_095, 4_096, 1 << 40, usize::MAX].iter().map(|k| (*k, (*k as u64).wrapping_add(7))).collect();
        check(&tree, &model, 0);
        let keys = |a: usize, b: usize| tree.range(a, b).map(|(k, _)| k).collect::<Vec<_>>();
        assert_eq!(keys(0, usize::MAX).len(), 9);
        assert_eq!(keys(5, 100), vec![5, 63, 64, 100]);
        assert_eq!(keys(65, 4_096), vec![100, 4_095, 4_096]);
        assert_eq!(keys(101, 4_094), vec![]);
        assert_eq!(keys(4_097, (1 << 40) - 1), vec![]);
        assert_eq!(keys(1 << 40, usize::MAX), vec![1 << 40, usize::MAX]);
        assert_eq!(keys(9, 3), vec![]);
    }

    #[test]
    fn allocation_failure_leaves_tree_untouched() {
        // 空树写入远键：11 次分配（10 枝 + 1 叶），任何一次失败树都仍是空的。
        let mut tree = Radix::new();
        for n in 1..=11 {
            fail::schedule(n);
            assert_eq!(tree.set(1 << 60, 1), Err(VmoError::NoMem), "fail at alloc {n}");
            assert_eq!(tree.stats(), TreeStats::default(), "empty after failure {n}");
            check(&tree, &BTreeMap::new(), n);
        }
        tree.set(1 << 60, 1).unwrap();
        assert_eq!(tree.height(), 11);

        // 非空树：长根 6 次（2 到 7 层各一枝）+ 补路径 6 次（6 到 2 层各一枝
        // 加一叶），共 12 次分配。
        let mut tree = Radix::new();
        tree.set(5, 55).unwrap();
        let snap = |t: &Radix<u64>| (t.height(), t.stats(), t.iter().map(|(k, v)| (k, *v)).collect::<Vec<_>>());
        let before = snap(&tree);
        for n in 1..=12 {
            fail::schedule(n);
            assert_eq!(tree.set(1 << 40, 2), Err(VmoError::NoMem), "fail at alloc {n}");
            assert_eq!(snap(&tree), before, "tree unchanged after failure {n}");
        }
        tree.set(1 << 40, 2).unwrap();
        assert_eq!((tree.height(), tree.len()), (7, 2));

        // 区间预留半途失败：已落下的空叶全部回收。
        let mut tree = Radix::new();
        tree.set(1, 1).unwrap();
        fail::schedule(2);
        assert_eq!(tree.reserve(4_096, 4_096 + 300), Err(VmoError::NoMem));
        assert_eq!(tree.stats(), TreeStats { leaves: 1, branches: 0 }, "swept back");
        assert_eq!(tree.height(), 1);
        check(&tree, &BTreeMap::from([(1, 1)]), 0);
    }

    // ---- 2026-12-08 Wave 3 巡检补钉板（32 个突变体里 7 个存活中的两个非等价者）----

    // 区间预留半途失败、且失败发生在**后面的块**：本次已落下的空叶要全部回收——上面那条
    // 用例失败在第一块（一次叶子都没落下），回收环根本没跑到，「失败不回收空叶」的突变体
    // 没人咬。区间里原有的非空叶不动。
    #[test]
    fn range_reserve_failure_midway_sweeps_only_the_leaves_it_dropped() {
        // 空树、三块：第一块要一枝一叶（两次分配），之后每块一叶。
        for (fail_at, chunks) in [(3u32, 2u32), (4, 3)] {
            let mut tree = Radix::<u64>::new();
            fail::schedule(fail_at as usize);
            let last = 4_096 + 64 * (chunks - 1) as usize + 10;
            assert_eq!(tree.reserve(4_096, last), Err(VmoError::NoMem), "fail at alloc {fail_at}");
            assert_eq!(tree.stats(), TreeStats::default(), "alloc {fail_at}：已落下的空叶全部回收");
            assert_eq!((tree.height(), tree.len()), (0, 0));
            check(&tree, &BTreeMap::new(), fail_at as usize);
            // 注入已消耗：同一区间再预留一次成功——每块一叶；键 4096 起要三层（两层只到 4095）
            tree.reserve(4_096, last).unwrap();
            let stats = tree.stats();
            assert_eq!(stats.leaves, chunks as usize, "每块一叶");
            assert_eq!((stats.branches, tree.height()), (2, 3));
        }
        // 区间里原有非空叶：失败后原样保留，只有本次落下的空叶被回收
        let mut tree = Radix::<u64>::new();
        tree.set(4_100, 7).unwrap();
        let before = tree.stats();
        fail::schedule(2);
        assert_eq!(tree.reserve(4_096, 4_096 + 600), Err(VmoError::NoMem));
        assert_eq!(tree.stats(), before, "原有的非空叶不动");
        assert_eq!((tree.height(), tree.get(4_100)), (3, 7));
        check(&tree, &BTreeMap::from([(4_100, 7)]), 0);
    }

    // 写空值等于注销：键不在册时是一次零分配的空操作——不得为它长叶、不得把项数加一。
    // 「空值不当注销」的突变体此前没有用例咬（在册键写空值两条路殊途同归，看不出差别）。
    #[test]
    fn set_empty_on_an_absent_key_is_a_no_op() {
        let mut tree = Radix::<u64>::new();
        assert_eq!(tree.set(1 << 40, 0), Ok(0), "返回旧值（空）");
        assert!(tree.is_empty());
        assert_eq!(tree.height(), 0);
        assert_eq!(tree.stats(), TreeStats::default(), "没有为空值长叶");
        // 在册键写空值 = 注销
        tree.set(5, 55).unwrap();
        assert_eq!(tree.set(5, 0), Ok(55));
        assert!(tree.is_empty());
        assert_eq!(tree.stats(), TreeStats::default());
        // 没有分配可失败：故障注入不被这一步消耗
        fail::schedule(1);
        assert_eq!(tree.set(1 << 40, 0), Ok(0));
        assert_eq!(tree.set(9, 9), Err(VmoError::NoMem), "注入仍挂着，落在下一次真分配上");
        tree.set(9, 9).unwrap();
        assert_eq!(tree.get(9), 9);
    }
}
