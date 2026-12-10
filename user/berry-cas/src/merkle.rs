//! 流式 Merkle 验证核 v1：只留峰的树，与按块号序喂入的验证器。树形与钉值见 crate 头注。

use berry_crypto::sha512::digest256;

/// 哈希的长度（字节）：SHA-512/256。
pub const HASH_LEN: usize = 32;

/// 峰最多几个：块数是 64 位数，二进制里至多 64 个置位。
pub const MAX_PEAKS: usize = 64;

/// 叶哈希：`digest256(块体)`，不加前缀。
pub fn leaf_hash(block: &[u8]) -> [u8; HASH_LEN] {
    digest256(block)
}

/// 内节点哈希：`digest256(0x01 ‖ 左 ‖ 右)`。
pub fn branch_hash(left: &[u8; HASH_LEN], right: &[u8; HASH_LEN]) -> [u8; HASH_LEN] {
    let mut buf = [0u8; 1 + 2 * HASH_LEN];
    buf[0] = 0x01;
    buf[1..1 + HASH_LEN].copy_from_slice(left);
    buf[1 + HASH_LEN..].copy_from_slice(right);
    digest256(&buf)
}

/// 空树的根：`digest256(空)`。
pub fn empty_root() -> [u8; HASH_LEN] {
    digest256(&[])
}

/// 一个峰：一棵满子树的根，记着它在第几层。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Peak {
    level: u8,
    hash: [u8; HASH_LEN],
}

/// 只留峰的树：推入过多少片叶，以及此刻各个满子树的根。栈底是最大的那棵。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peaks {
    leaves: u64,
    len: u8,
    stack: [Peak; MAX_PEAKS],
}

impl Default for Peaks {
    fn default() -> Self {
        Self { leaves: 0, len: 0, stack: [Peak { level: 0, hash: [0; HASH_LEN] }; MAX_PEAKS] }
    }
}

impl Peaks {
    /// 空的树。
    pub fn new() -> Self {
        Self::default()
    }

    /// 已推入的叶数。
    pub fn len(&self) -> u64 {
        self.leaves
    }

    /// 一片叶也还没有。
    pub fn is_empty(&self) -> bool {
        self.leaves == 0
    }

    /// 此刻有几个峰：等于叶数的二进制里的置位个数。
    pub fn count(&self) -> usize {
        self.len as usize
    }

    /// 第 `i` 个峰在第几层（栈底是 0 号，层号自底向上递增）；没有这个峰返回 `None`。
    pub fn level(&self, i: usize) -> Option<u8> {
        self.stack.get(i).filter(|_| i < self.count()).map(|p| p.level)
    }

    /// 第 `i` 个峰的哈希；没有这个峰返回 `None`。
    pub fn hash(&self, i: usize) -> Option<[u8; HASH_LEN]> {
        self.stack.get(i).filter(|_| i < self.count()).map(|p| p.hash)
    }

    /// 推入下一片叶：同层的两个峰并成一个，直到栈顶与它不同层。叶数已经是 64 位数的上限时
    /// 推不进去，返回 `false`。
    pub fn push(&mut self, leaf: [u8; HASH_LEN]) -> bool {
        if self.leaves == u64::MAX {
            return false;
        }
        self.leaves += 1;
        let mut p = Peak { level: 0, hash: leaf };
        while self.len > 0 && self.stack[self.len as usize - 1].level == p.level {
            let left = self.stack[self.len as usize - 1].hash;
            self.len -= 1;
            p = Peak { level: p.level + 1, hash: branch_hash(&left, &p.hash) };
        }
        self.stack[self.len as usize] = p;
        self.len += 1;
        true
    }

    /// 折叠出此刻的根：从栈顶起自右向左，把各个峰逐个并到右边去。空树的根是 [`empty_root`]。
    pub fn root(&self) -> [u8; HASH_LEN] {
        let mut acc = empty_root();
        for i in (0..self.count()).rev() {
            acc = if i + 1 == self.count() { self.stack[i].hash } else { branch_hash(&self.stack[i].hash, &acc) };
        }
        acc
    }
}

/// 喂一块的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// 块体的哈希与树头表里的叶哈希对上，记下了这一块。
    Accepted,
    /// 块体的哈希与树头表里的叶哈希对不上。状态没动，重拉之后再喂。
    Bad,
    /// 这一块已经收过了。状态没动。
    Duplicate,
    /// 块号不在包里：不小于总块数。
    OutOfRange,
    /// 前面还有没收到的块。状态没动。
    OutOfOrder,
}

/// 整包验到哪一步。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// 还有块没收齐，不下结论。
    Feeding,
    /// 收齐了，折出的根与已签名的根对不上。
    RootMismatch,
    /// 收齐了，折出的根就是已签名的根。
    Verified,
}

/// 按块号序喂入的验证器：只留峰，不留块体。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verifier {
    root: [u8; HASH_LEN],
    blocks: u64,
    peaks: Peaks,
}

impl Verifier {
    /// 给已签名的根与包里的总块数。根要先行经 `berry-crypto::admit::verify_signed` 验过。
    pub fn new(root: [u8; HASH_LEN], blocks: u64) -> Self {
        Self { root, blocks, peaks: Peaks::new() }
    }

    /// 喂第 `index` 块：`block` 是块体，`leaf` 是树头表里这一块的叶哈希。每块当场判——
    /// 越界、跳号、重复都不动状态；坏块也不动状态，重拉之后按同一个块号再喂。
    pub fn feed(&mut self, index: u64, block: &[u8], leaf: [u8; HASH_LEN]) -> Outcome {
        if index >= self.blocks {
            return Outcome::OutOfRange;
        }
        if index < self.peaks.len() {
            return Outcome::Duplicate;
        }
        if index > self.peaks.len() {
            return Outcome::OutOfOrder;
        }
        if leaf_hash(block) != leaf {
            return Outcome::Bad;
        }
        self.peaks.push(leaf);
        Outcome::Accepted
    }

    /// 已经接受的块数，也就是收齐了的前缀长度。
    pub fn accepted(&self) -> u64 {
        self.peaks.len()
    }

    /// 整包验到哪一步。块收齐之后才拿折出的根去比。
    pub fn status(&self) -> Status {
        if self.peaks.len() < self.blocks {
            return Status::Feeding;
        }
        if self.peaks.root() == self.root {
            Status::Verified
        } else {
            Status::RootMismatch
        }
    }

    /// 此刻的峰，只读。
    pub fn peaks(&self) -> &Peaks {
        &self.peaks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BLOCK, SIG_MAX, envelope_fits};
    use std::mem;
    use std::vec;
    use std::vec::Vec;

    /// 测试自己的拼接哈希。域分隔的字节在每个用例里写死，不读被测的常量。
    fn h(parts: &[&[u8]]) -> [u8; 32] {
        let mut buf = Vec::new();
        for p in parts {
            buf.extend_from_slice(p);
        }
        digest256(&buf)
    }

    /// 第 i 块的块体，长度随调用方：每个字节都跟着块号与位置变。
    fn block(i: u64, len: usize) -> Vec<u8> {
        (0..len).map(|j| (i as usize * 131 + j * 7 + 3) as u8 ^ 0x5a).collect()
    }

    fn tree(ls: &[[u8; 32]]) -> Peaks {
        let mut p = Peaks::new();
        for &l in ls {
            assert!(p.push(l));
        }
        p
    }

    fn root(ls: &[[u8; 32]]) -> [u8; 32] {
        tree(ls).root()
    }

    /// 树哈希的递归定义，独立于被测的流式算法：n 大于 1 时取小于 n 的最大的 2 的幂 k，
    /// 根是节点（前 k 片叶的根，其余叶的根）。即 RFC 6962 第 2.1 节的 MTH，叶不加前缀。
    fn model(ls: &[[u8; 32]]) -> [u8; 32] {
        match ls.len() {
            0 => digest256(&[]),
            1 => ls[0],
            n => {
                let mut k = 1;
                while k * 2 < n {
                    k *= 2;
                }
                h(&[&[0x01], &model(&ls[..k]), &model(&ls[k..])])
            }
        }
    }

    fn pack(n: u64, len: usize) -> (Vec<Vec<u8>>, Vec<[u8; 32]>) {
        let blocks: Vec<Vec<u8>> = (0..n).map(|i| block(i, len)).collect();
        let leaves: Vec<[u8; 32]> = blocks.iter().map(|b| digest256(b)).collect();
        (blocks, leaves)
    }

    #[test]
    fn hand_vectors_pin_the_tree_shape() {
        let (_, l) = pack(8, 48);
        assert_eq!(root(&[]), digest256(&[]), "零片叶：空串的哈希");
        assert_eq!(root(&l[..1]), l[0], "一片叶：根就是叶，不加前缀");
        let n01 = h(&[&[0x01], &l[0], &l[1]]);
        assert_eq!(root(&l[..2]), n01, "两片：节点(叶 0, 叶 1)");
        assert_eq!(root(&l[..3]), h(&[&[0x01], &n01, &l[2]]), "三片：奇数节点原样上提");
        let n23 = h(&[&[0x01], &l[2], &l[3]]);
        let p4 = h(&[&[0x01], &n01, &n23]);
        assert_eq!(root(&l[..4]), p4, "四片：节点(节点(0, 1), 节点(2, 3))");
        assert_eq!(root(&l[..5]), h(&[&[0x01], &p4, &l[4]]), "五片：节点(前四片的根, 叶 4)");
        let n45 = h(&[&[0x01], &l[4], &l[5]]);
        assert_eq!(root(&l[..6]), h(&[&[0x01], &p4, &n45]), "六片：节点(前四片的根, 节点(4, 5))");
        assert_eq!(root(&l[..7]), h(&[&[0x01], &p4, &h(&[&[0x01], &n45, &l[6]])]), "七片");
        let n67 = h(&[&[0x01], &l[6], &l[7]]);
        assert_eq!(root(&l[..8]), h(&[&[0x01], &p4, &h(&[&[0x01], &n45, &n67])]), "八片：两棵满子树");
        // 左、右有序：换位不是同一个节点
        assert_ne!(branch_hash(&l[0], &l[1]), branch_hash(&l[1], &l[0]));
    }

    #[test]
    fn the_streaming_tree_matches_the_recursive_definition() {
        let (_, l) = pack(200, 48);
        for n in 0..=200usize {
            assert_eq!(root(&l[..n]), model(&l[..n]), "{n} 片叶");
        }
        // 每个前缀的根不依赖后面的叶：收多少算多少
        let mut p = Peaks::new();
        for (i, &leaf) in l.iter().enumerate() {
            assert!(p.push(leaf));
            assert_eq!(p.root(), model(&l[..=i]), "收了 {} 片叶时的根", i + 1);
        }
    }

    #[test]
    fn peaks_are_the_set_bits_of_the_leaf_count() {
        let (_, l) = pack(300, 16);
        let mut p = Peaks::new();
        assert_eq!((p.len(), p.count(), p.is_empty()), (0, 0, true));
        assert_eq!(p.root(), digest256(&[]));
        assert_eq!((p.level(0), p.hash(0)), (None, None));
        for k in 0..300usize {
            assert!(p.push(l[k]), "第 {k} 片叶推得进去");
            assert_eq!(p.len(), k as u64 + 1);
            // 峰的层号自底向上递减，依次是叶数的二进制里从高到低各个置位的位置
            let want: Vec<u8> = (0..64u8).rev().filter(|&b| ((k + 1) >> b) & 1 == 1).collect();
            let got: Vec<u8> = (0..p.count()).map(|i| p.level(i).unwrap()).collect();
            assert_eq!(got, want, "收了 {} 块", k + 1);
            assert_eq!(p.hash(p.count()), None);
            // 叶数是奇数时最后一片叶还没并出去，它自己就是栈顶
            if (k + 1) % 2 == 1 {
                assert_eq!(p.hash(p.count() - 1), Some(l[k]));
            }
        }
        assert!(!p.is_empty());
        // 状态只留峰：验证器比一块还小
        assert!(mem::size_of::<Peaks>() <= MAX_PEAKS * (1 + HASH_LEN + 3) + 16, "{}", mem::size_of::<Peaks>());
        assert!(mem::size_of::<Verifier>() < BLOCK, "{}", mem::size_of::<Verifier>());
    }

    #[test]
    fn a_flipped_bit_in_block_k_is_judged_bad_on_the_spot() {
        const N: usize = 48;
        for n in [1u64, 2, 3, 5, 8, 9, 16, 17, 33] {
            let (blocks, leaves) = pack(n, N);
            let root = model(&leaves);
            for k in 0..n {
                let mut v = Verifier::new(root, n);
                for i in 0..k {
                    assert_eq!(v.feed(i, &blocks[i as usize], leaves[i as usize]), Outcome::Accepted);
                }
                assert_eq!(v.peaks().root(), model(&leaves[..k as usize]), "前 {k} 块的根");
                let before = *v.peaks();
                // 第 k 块的每一位单独翻过去
                for bit in 0..N * 8 {
                    let mut bad = blocks[k as usize].clone();
                    bad[bit / 8] ^= 1 << (bit % 8);
                    assert_eq!(v.feed(k, &bad, leaves[k as usize]), Outcome::Bad, "{n} 块里第 {k} 块的第 {bit} 位");
                    assert_eq!(*v.peaks(), before, "判坏不动状态：前 {k} 块保持已接受");
                    assert_eq!((v.accepted(), v.status()), (k, Status::Feeding));
                }
                // 重拉到对的块：接着喂，前缀不作废
                assert_eq!(v.feed(k, &blocks[k as usize], leaves[k as usize]), Outcome::Accepted, "{n} 块里第 {k} 块重拉后");
                assert_eq!(v.accepted(), k + 1);
                for i in k + 1..n {
                    assert_eq!(v.feed(i, &blocks[i as usize], leaves[i as usize]), Outcome::Accepted);
                }
                assert_eq!(v.status(), Status::Verified, "{n} 块，第 {k} 块坏过一次");
            }
        }
        // 钉值的块：64KiB 的那一块，首、尾与正中各翻一位
        let good = block(7, BLOCK);
        let leaf = digest256(&good);
        let mut v = Verifier::new(leaf, 1);
        for at in [0usize, 1, BLOCK / 2, BLOCK - 2, BLOCK - 1] {
            let mut bad = good.clone();
            bad[at] ^= 0x80;
            assert_eq!(v.feed(0, &bad, leaf), Outcome::Bad, "下标 {at} 翻了最高位");
        }
        assert_eq!(v.feed(0, &good, leaf), Outcome::Accepted);
        assert_eq!(v.status(), Status::Verified);
    }

    #[test]
    fn out_of_range_duplicate_and_out_of_order_leave_the_state_alone() {
        let (blocks, leaves) = pack(4, 40);
        let mut v = Verifier::new(model(&leaves), 4);
        // 越界：块号不小于总块数
        assert_eq!(v.feed(4, &blocks[0], leaves[0]), Outcome::OutOfRange);
        assert_eq!(v.feed(u64::MAX, &[], [0; 32]), Outcome::OutOfRange);
        // 跳号：前面的块还没到
        assert_eq!(v.feed(1, &blocks[1], leaves[1]), Outcome::OutOfOrder);
        assert_eq!(v.feed(3, &blocks[3], leaves[3]), Outcome::OutOfOrder);
        assert_eq!((v.accepted(), v.status()), (0, Status::Feeding));
        assert_eq!(v.feed(0, &blocks[0], leaves[0]), Outcome::Accepted);
        assert_eq!(v.feed(2, &blocks[2], leaves[2]), Outcome::OutOfOrder, "第 1 块还没到");
        // 重复：已经收过的块号再喂，内容对不对都算重复，状态不动
        let before = *v.peaks();
        assert_eq!(v.feed(0, &blocks[0], leaves[0]), Outcome::Duplicate);
        assert_eq!(v.feed(0, &blocks[3], leaves[3]), Outcome::Duplicate);
        assert_eq!(*v.peaks(), before);
        assert_eq!(v.accepted(), 1);
        for i in 1..4 {
            assert_eq!(v.feed(i, &blocks[i as usize], leaves[i as usize]), Outcome::Accepted);
        }
        assert_eq!(v.status(), Status::Verified);
        assert_eq!(v.feed(1, &blocks[1], leaves[1]), Outcome::Duplicate, "收齐之后重复喂仍然幂等");
        assert_eq!(v.feed(4, &blocks[0], leaves[0]), Outcome::OutOfRange);
        assert_eq!(v.status(), Status::Verified);
        // 只有 1 块的包与 0 块的包
        let mut one = Verifier::new(leaves[0], 1);
        assert_eq!(one.feed(1, &blocks[1], leaves[1]), Outcome::OutOfRange);
        assert_eq!(one.feed(0, &blocks[0], leaves[0]), Outcome::Accepted);
        assert_eq!(one.status(), Status::Verified);
        let mut none = Verifier::new(digest256(&[]), 0);
        assert_eq!(none.feed(0, &[], [0; 32]), Outcome::OutOfRange);
        assert_eq!(none.status(), Status::Verified);
        assert_eq!(Verifier::new([0; 32], 0).status(), Status::RootMismatch);
    }

    #[test]
    fn the_root_is_judged_only_when_every_block_is_in() {
        let (blocks, leaves) = pack(6, 50);
        let good = model(&leaves);
        // 树头表被动过：第 4 块的叶哈希换成一个假块的哈希。假块当场通过，最后对不上根
        let mut forged = leaves.clone();
        forged[4] = digest256(b"forger's block");
        let mut v = Verifier::new(good, 6);
        for i in 0..4 {
            assert_eq!(v.feed(i, &blocks[i as usize], leaves[i as usize]), Outcome::Accepted);
        }
        assert_eq!(v.feed(4, b"forger's block", forged[4]), Outcome::Accepted, "树头表被动过的块单看是过的");
        assert_eq!(v.status(), Status::Feeding, "没收齐不下结论");
        assert_eq!(v.feed(5, &blocks[5], leaves[5]), Outcome::Accepted);
        assert_eq!(v.status(), Status::RootMismatch, "收齐了：折出的根对不上已签名的根");
        // 根给错了
        let mut v = Verifier::new(digest256(b"not the signed root"), 6);
        for i in 0..6 {
            assert_eq!(v.feed(i, &blocks[i as usize], leaves[i as usize]), Outcome::Accepted);
        }
        assert_eq!(v.status(), Status::RootMismatch);
        // 最后一块给的是别的块的内容：当场判坏，一直停在没收齐
        let mut v = Verifier::new(good, 6);
        for i in 0..5 {
            assert_eq!(v.feed(i, &blocks[i as usize], leaves[i as usize]), Outcome::Accepted);
        }
        assert_eq!(v.feed(5, &blocks[0], leaves[5]), Outcome::Bad);
        assert_eq!((v.accepted(), v.status()), (5, Status::Feeding));
    }

    #[test]
    fn odd_inputs_never_panic() {
        let long = vec![0xa5u8; BLOCK + 1];
        let samples: Vec<&[u8]> = vec![&[], &[0], &[0xff; 31], &[0xff; 32], &long[..BLOCK], &long[..], b"x"];
        let mut full = Peaks {
            leaves: u64::MAX,
            len: MAX_PEAKS as u8,
            stack: [Peak { level: 0, hash: [0; HASH_LEN] }; MAX_PEAKS],
        };
        // 叶数已是 64 位数的上限：再推一片推不进去，状态不动、不溢出
        assert_eq!(full.count(), MAX_PEAKS);
        assert!(!full.push([1; 32]));
        assert_eq!((full.len(), full.count()), (u64::MAX, MAX_PEAKS));
        for blocks in [0u64, 1, 2, 9, u64::MAX] {
            for index in [0u64, 1, 8, 9, 10, u64::MAX - 1, u64::MAX] {
                for block in &samples {
                    for leaf in [[0u8; 32], [0xff; 32], digest256(&[])] {
                        let mut v = Verifier::new([7; 32], blocks);
                        let out = v.feed(index, block, leaf);
                        assert_eq!(index < blocks, out != Outcome::OutOfRange, "{blocks} 块里喂第 {index} 块");
                        // 这些样本里只有 index 为 0、块体是空串的那一条对得上叶哈希
                        if out == Outcome::Accepted {
                            assert_eq!((v.accepted(), index, block.len()), (1, 0, 0));
                        }
                        let _ = v.status();
                    }
                }
            }
        }
        assert_eq!((BLOCK, SIG_MAX), (65536, 65536));
        assert!(envelope_fits(SIG_MAX - 1));
        assert!(!envelope_fits(SIG_MAX));
        assert!(envelope_fits(0));
    }
}
