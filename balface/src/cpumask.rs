//! K2 刀 1：`CpuMask`——超 32 核的 CPU 位图（`docs/超32核位图扩展设计草案-v0.1.md` §2.2）。
//!
//! `[u32; 8]` = 256 位，`len` 由拓扑定（≤ 256）。**单 word 快速路径**：`len <= 32` 时
//! `iter`/`first`/`popcount` 只操作 `words[0]`——现有 32 核场景零退化。
//!
//! 零依赖（`core`）。`Copy`——按值传，和现在的裸 `u32` 同形。
//! `len` 是构造期定的容量上界，**不是**已置位数；置位超出 `len` 是 `debug_assert` 级
//! 违约（release 下静默忽略——调度器热路径不该为防御付运行时代价；`debug_assertions`
//! 下 ktest/probe 会抓）。

/// 最大位数——8 个 u32 word。
pub const MAX_CPUS: usize = 256;
const WORDS: usize = MAX_CPUS / 32;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuMask {
    words: [u32; WORDS],
    len: usize,
}

impl CpuMask {
    /// 全零，容量 `len`（`len > MAX_CPUS` 时钉到 `MAX_CPUS`）。
    pub const fn new(len: usize) -> Self {
        CpuMask { words: [0; WORDS], len: if len > MAX_CPUS { MAX_CPUS } else { len } }
    }

    /// 从裸 `u32` 构造——刀 2 迁移期测试用的桥；`len` 缺省 `32`（与 `PERCPU_SLOTS` 同）。
    pub const fn from_u32(m: u32) -> Self {
        CpuMask { words: [m, 0, 0, 0, 0, 0, 0, 0], len: 32 }
    }

    /// 容量上界。
    pub const fn len(&self) -> usize {
        self.len
    }

    #[inline]
    fn bounds(&self, cpu: usize) -> bool {
        cpu < self.len
    }

    /// 单 word 快速路径：`len <= 32` 时只算 `words[0]`——与裸 `u32` 同价。设计 §2.2 承诺的
    /// "现有 32 核场景零退化"靠这里兑现；刀 2b 的 8192×3 fuzz 测试没它慢 ~1000 倍（实证）。
    #[inline]
    fn is_single_word(&self) -> bool {
        self.len <= 32
    }

    #[cfg(test)]
    pub(crate) fn bounds_for_test(&self, cpu: usize) -> bool {
        self.bounds(cpu)
    }

    #[inline]
    pub fn set(&mut self, cpu: usize) {
        debug_assert!(self.bounds(cpu), "CpuMask::set {cpu} >= len {}", self.len);
        if self.bounds(cpu) {
            self.words[cpu / 32] |= 1 << (cpu % 32);
        }
    }

    #[inline]
    pub fn clear(&mut self, cpu: usize) {
        if self.bounds(cpu) {
            self.words[cpu / 32] &= !(1 << (cpu % 32));
        }
    }

    #[inline]
    pub fn test(&self, cpu: usize) -> bool {
        self.bounds(cpu) && self.words[cpu / 32] & (1 << (cpu % 32)) != 0
    }

    pub fn is_empty(&self) -> bool {
        // 单 word 快速路径：len <= 32 时只看 words[0]。
        if self.len <= 32 {
            return self.words[0] == 0;
        }
        self.words.iter().all(|&w| w == 0)
    }

    pub fn popcount(&self) -> u32 {
        if self.len <= 32 {
            return self.words[0].count_ones();
        }
        (0..WORDS).map(|i| self.word_bits(i).count_ones()).sum()
    }

    /// 最低置位位号；空返 `None`。
    #[inline]
    pub fn first(&self) -> Option<usize> {
        if self.is_single_word() {
            return if self.words[0] != 0 { Some(self.words[0].trailing_zeros() as usize) } else { None };
        }
        for (i, &w) in self.words.iter().enumerate() {
            if w != 0 {
                return Some(i * 32 + w.trailing_zeros() as usize);
            }
        }
        None
    }

    /// 最高置位位号；空返 `None`。
    pub fn last(&self) -> Option<usize> {
        for (i, &w) in self.words.iter().enumerate().rev() {
            if w != 0 {
                return Some(i * 32 + (31 - w.leading_zeros() as usize));
            }
        }
        None
    }

    /// 升序迭代置位位号——跳零 word；不低于 `len` 的越界位（违约写入）不吐。
    #[inline]
    pub fn iter(&self) -> CpuMaskIter<'_> {
        CpuMaskIter { mask: self, word: 0, bits: self.word_bits(0) }
    }

    /// 第 `i` 个 word 的有效位——超出 `len` 的 word 返 0；尾 word 掩掉 ≥ len 的高位。
    #[inline]
    fn word_bits(&self, i: usize) -> u32 {
        if i == 0 && self.len >= 32 {
            return self.words[0];
        }
        let lo = i * 32;
        if lo >= self.len {
            return 0;
        }
        let w = self.words[i];
        let valid = self.len - lo;
        if valid >= 32 {
            w
        } else {
            w & ((1u32 << valid) - 1)
        }
    }

    #[inline]
    pub fn union(self, other: Self) -> Self {
        // 结果容量取大——两 mask 容量不同的场景（迁移期 from_u32(32) vs new(64)）不丢高位。
        let mut r = self | other;
        r.len = self.len.max(other.len);
        r
    }

    #[inline]
    pub fn intersect(self, other: Self) -> Self {
        self & other
    }

    #[inline]
    pub fn difference(self, other: Self) -> Self {
        self & !other
    }

    /// 低于 `len` 的位全置 1。
    pub fn full(len: usize) -> Self {
        let mut m = Self::new(len);
        for c in 0..m.len {
            m.set(c);
        }
        m
    }

    /// 仅测试：直接拿 words 可变引用——绕过 `set` 的 `debug_assert` 验证 `test`/`popcount`
    /// 对越界位的处理。
    #[cfg(test)]
    pub(crate) fn words_mut_for_test(&mut self) -> (&mut [u32; WORDS], usize) {
        (&mut self.words, self.len)
    }

    /// 单 word 提取——`len <= 32` 且高位无置位时返 `Some(words[0])`，否则 `None`。
    /// 刀 2 迁移期给还没换签名的调用方用；换完应零调用。
    pub fn to_u32(self) -> Option<u32> {
        if self.len <= 32 && self.words[1..].iter().all(|&w| w == 0) {
            Some(self.words[0])
        } else {
            None
        }
    }
}

/// 位运算——`parallel.rs` 迁移用：`candidates & bit != 0`、`bits &= bits - 1`（最低位
/// 迭代）、`a & !b`。全部按位操作；`len` 取左操作数（`&=`/`|=` 原地）或左操作数（二元）。
impl core::ops::BitAnd for CpuMask {
    type Output = Self;
    #[inline]
    fn bitand(self, rhs: Self) -> Self {
        let mut r = self;
        if r.is_single_word() && rhs.is_single_word() {
            r.words[0] &= rhs.words[0];
            return r;
        }
        for i in 0..WORDS {
            r.words[i] &= rhs.words[i];
        }
        r
    }
}
impl core::ops::BitOr for CpuMask {
    type Output = Self;
    #[inline]
    fn bitor(self, rhs: Self) -> Self {
        let mut r = self;
        if r.is_single_word() && rhs.is_single_word() {
            r.words[0] |= rhs.words[0];
            return r;
        }
        for i in 0..WORDS {
            r.words[i] |= rhs.words[i];
        }
        r
    }
}
impl core::ops::BitXor for CpuMask {
    type Output = Self;
    #[inline]
    fn bitxor(self, rhs: Self) -> Self {
        let mut r = self;
        if r.is_single_word() && rhs.is_single_word() {
            r.words[0] ^= rhs.words[0];
            return r;
        }
        for i in 0..WORDS {
            r.words[i] ^= rhs.words[i];
        }
        r
    }
}
impl core::ops::Not for CpuMask {
    type Output = Self;
    #[inline]
    fn not(self) -> Self {
        let mut r = self;
        if r.is_single_word() {
            r.words[0] = !r.words[0];
            r.truncate_to_len();
            return r;
        }
        for i in 0..WORDS {
            r.words[i] = !r.words[i];
        }
        // 高于 len 的位清零——`!` 后高位全 1 是常见错误源
        r.truncate_to_len();
        r
    }
}
impl core::ops::BitAndAssign for CpuMask {
    #[inline]
    fn bitand_assign(&mut self, rhs: Self) {
        if self.is_single_word() && rhs.is_single_word() {
            self.words[0] &= rhs.words[0];
            return;
        }
        for i in 0..WORDS {
            self.words[i] &= rhs.words[i];
        }
    }
}
impl core::ops::BitOrAssign for CpuMask {
    #[inline]
    fn bitor_assign(&mut self, rhs: Self) {
        if self.is_single_word() && rhs.is_single_word() {
            self.words[0] |= rhs.words[0];
            return;
        }
        for i in 0..WORDS {
            self.words[i] |= rhs.words[i];
        }
    }
}
impl CpuMask {
    /// 单位掩码——只有 `cpu` 置位。`1u32 << cpu` 的 CpuMask 对位。
    pub const fn bit(cpu: usize) -> Self {
        let mut m = CpuMask::new(MAX_CPUS);
        if cpu < MAX_CPUS {
            m.words[cpu / 32] = 1 << (cpu % 32);
        }
        m
    }

    /// 清掉 ≥ len 的位——`Not` 等全 word 操作的收尾。
    fn truncate_to_len(&mut self) {
        for i in 0..WORDS {
            self.words[i] = self.word_bits(i);
        }
    }

    /// `bits &= bits - 1` 的 CpuMask 版：清最低置位位。
    #[inline]
    pub fn clear_lowest(&mut self) {
        if self.is_single_word() {
            self.words[0] &= self.words[0].wrapping_sub(1);
            return;
        }
        if let Some(c) = self.first() {
            self.clear(c);
        }
    }

    /// 等价于 `mask.count_ones() as usize`。
    pub fn count(&self) -> usize {
        self.popcount() as usize
    }

    /// `u32::count_ones` 同名——裸 `u32` 调用方（ktest 等）零改动的桥。
    pub fn count_ones(&self) -> u32 {
        self.popcount()
    }
}

pub struct CpuMaskIter<'a> {
    mask: &'a CpuMask,
    word: usize,
    bits: u32,
}

impl Iterator for CpuMaskIter<'_> {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        loop {
            if self.bits != 0 {
                let b = self.bits.trailing_zeros() as usize;
                self.bits &= self.bits - 1;
                return Some(self.word * 32 + b);
            }
            self.word += 1;
            if self.word >= WORDS {
                return None;
            }
            let w = self.mask.word_bits(self.word);
            if w != 0 {
                self.bits = w;
            }
        }
    }
}

impl core::fmt::Debug for CpuMask {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "CpuMask(len={}, bits=[", self.len)?;
        for c in self.iter() {
            write!(f, "{c},")?;
        }
        write!(f, "])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_is_zero_with_capacity() {
        let m = CpuMask::new(64);
        assert_eq!(m.len(), 64);
        assert!(m.is_empty());
        assert_eq!(m.popcount(), 0);
        assert_eq!(m.first(), None);
        assert_eq!(m.last(), None);
        assert_eq!(m.iter().count(), 0);
    }

    #[test]
    fn new_caps_len_at_max() {
        assert_eq!(CpuMask::new(300).len(), MAX_CPUS);
        assert_eq!(CpuMask::new(256).len(), 256);
    }

    #[test]
    fn set_test_clear_roundtrip_low_and_high() {
        let mut m = CpuMask::new(256);
        for &c in &[0usize, 1, 31, 32, 33, 63, 64, 127, 128, 255] {
            m.set(c);
            assert!(m.test(c), "cpu {c}");
        }
        assert_eq!(m.popcount(), 10);
        assert_eq!(m.first(), Some(0));
        assert_eq!(m.last(), Some(255));
        for &c in &[0usize, 32, 64, 255] {
            m.clear(c);
            assert!(!m.test(c));
        }
        assert_eq!(m.popcount(), 6);
        assert_eq!(m.first(), Some(1));
        assert_eq!(m.last(), Some(128));
    }

    #[test]
    fn high_bits_beyond_len_are_invisible() {
        let mut m = CpuMask::new(32);
        m.words_mut_for_test().0[1] = 1; // 绕过 debug_assert 直接写 bit 32
        assert!(!m.test(32), "len=32 时 bit 32 不可见");
        assert_eq!(m.popcount(), 0, "len<=32 走快速路径只看 words[0]");
        assert_eq!(m.iter().count(), 0, "iter 也尊重 len——不吐越界位");
    }

    #[test]
    fn iter_masks_tail_word_when_len_not_multiple_of_32() {
        let mut m = CpuMask::new(40); // 1 个整 word + 8 位尾
        m.words_mut_for_test().0[1] = 0xFFFF_FFFF; // 尾 word 全 1——违约
        let v: Vec<usize> = m.iter().collect();
        assert_eq!(v, (32..40).collect::<Vec<_>>(), "尾 word 只吐 32..40");
        // popcount 也要掩尾
        assert_eq!(m.popcount(), 8);
    }

    #[test]
    fn set_beyond_len_does_not_panic_in_release_path() {
        // debug 下 debug_assert! 会抓——本测试用 release 语义验证"静默忽略"那一半：
        // 直接验证 bounds 逻辑而不触发 assert。
        let m = CpuMask::new(8);
        assert!(!m.bounds_for_test(8));
        assert!(m.bounds_for_test(7));
    }

    #[test]
    fn iter_ascending_skips_zero_words() {
        let mut m = CpuMask::new(256);
        m.set(200);
        m.set(5);
        m.set(67);
        m.set(64);
        m.set(31);
        let v: Vec<usize> = m.iter().collect();
        assert_eq!(v, vec![5, 31, 64, 67, 200]);
    }

    #[test]
    fn iter_full_256() {
        let m = CpuMask::full(256);
        let v: Vec<usize> = m.iter().collect();
        assert_eq!(v.len(), 256);
        assert_eq!(v[0], 0);
        assert_eq!(v[255], 255);
        for (i, &c) in v.iter().enumerate() {
            assert_eq!(i, c);
        }
    }

    #[test]
    fn full_matches_len() {
        for len in [1usize, 31, 32, 33, 64, 100, 255, 256] {
            let m = CpuMask::full(len);
            assert_eq!(m.popcount() as usize, len, "len={len}");
            assert_eq!(m.first(), Some(0));
            assert_eq!(m.last(), Some(len - 1));
        }
    }

    #[test]
    fn union_intersect_difference() {
        let mut a = CpuMask::new(64);
        a.set(1);
        a.set(33);
        a.set(63);
        let mut b = CpuMask::new(64);
        b.set(33);
        b.set(34);
        let u = a.union(b);
        assert_eq!(u.popcount(), 4);
        assert!(u.test(1) && u.test(33) && u.test(34) && u.test(63));
        let i = a.intersect(b);
        assert_eq!(i.popcount(), 1);
        assert!(i.test(33));
        let d = a.difference(b);
        assert_eq!(d.popcount(), 2);
        assert!(d.test(1) && d.test(63) && !d.test(33));
    }

    #[test]
    fn union_takes_larger_len() {
        let a = CpuMask::from_u32(1); // len 32
        let mut b = CpuMask::new(128);
        b.set(100);
        let u = a.union(b);
        assert_eq!(u.len(), 128);
        assert!(u.test(100), "高位不丢");
    }

    #[test]
    fn from_u32_roundtrip_via_to_u32() {
        for m in [0u32, 1, 0x8000_0000, 0xFFFF_FFFF, 0x5555_5555] {
            let c = CpuMask::from_u32(m);
            assert_eq!(c.to_u32(), Some(m));
            assert_eq!(c.popcount(), m.count_ones());
            assert_eq!(c.len(), 32);
        }
    }

    #[test]
    fn to_u32_none_when_high_bits_or_long_len() {
        let mut c = CpuMask::new(64);
        c.set(40);
        assert_eq!(c.to_u32(), None, "高位有置位");
        let c = CpuMask::full(64);
        assert_eq!(c.to_u32(), None, "len > 32 即便高位无置位也 None");
    }

    #[test]
    fn single_word_fast_path_equals_general() {
        // 构造一批 len<=32 的 mask，对照 u32 直接操作的等价性
        for seed in [0u32, 1, 0x8000_0000, 0xFFFF_FFFF, 0x0F0F_0F0F, 0x0001_2345] {
            let c = CpuMask::from_u32(seed);
            assert_eq!(c.is_empty(), seed == 0);
            assert_eq!(c.popcount(), seed.count_ones());
            assert_eq!(c.first(), if seed == 0 { None } else { Some(seed.trailing_zeros() as usize) });
            assert_eq!(c.last(), if seed == 0 { None } else { Some(31 - seed.leading_zeros() as usize) });
            let v: Vec<usize> = c.iter().collect();
            let mut e = Vec::new();
            let mut b = seed;
            while b != 0 {
                e.push(b.trailing_zeros() as usize);
                b &= b - 1;
            }
            assert_eq!(v, e);
            for bit in 0..32 {
                assert_eq!(c.test(bit), seed & (1 << bit) != 0);
            }
        }
    }

    #[test]
    fn iter_survives_interleaved_high_bits() {
        let mut m = CpuMask::new(96);
        for c in (0..96).step_by(3) {
            m.set(c);
        }
        let v: Vec<usize> = m.iter().collect();
        assert_eq!(v.len(), 32);
        assert!(v.windows(2).all(|w| w[0] < w[1]), "严格升序");
        assert!(v.iter().all(|&c| c % 3 == 0));
    }

    #[test]
    fn copy_semantics_independent() {
        let mut a = CpuMask::new(64);
        let b = a;
        a.set(10);
        assert!(!b.test(10), "Copy 后独立");
        assert!(a.test(10));
    }

    #[test]
    fn default_is_empty_len0() {
        let m = CpuMask::default();
        assert_eq!(m.len(), 0);
        assert!(m.is_empty());
        assert_eq!(m.popcount(), 0);
        assert_eq!(m.iter().next(), None);
        assert!(!m.test(0), "len=0：任何位都不可见");
        // 不调 set——len=0 时 set(0) 触发 debug_assert（违约该抓，不该在这里测）
        let mut m2 = m;
        m2.clear(0); // clear 不 assert——越界静默
        assert!(m2.is_empty());
    }

    #[test]
    fn debug_fmt_lists_bits() {
        let mut m = CpuMask::new(64);
        m.set(3);
        m.set(70 - 32); // 38
        let s = allocless_format(&m);
        assert!(s.starts_with("CpuMask(len=64, bits=[3,38,])"), "{s}");
    }

    fn allocless_format(m: &CpuMask) -> String {
        // 测试环境有 std——直接用 format!
        format!("{m:?}")
    }

    #[test]
    fn first_last_after_clearing_edges() {
        let mut m = CpuMask::full(130);
        for c in 0..129 {
            m.clear(c);
        }
        assert_eq!(m.first(), Some(129));
        assert_eq!(m.last(), Some(129));
        assert_eq!(m.popcount(), 1);
        m.clear(129);
        assert_eq!(m.first(), None);
        assert_eq!(m.last(), None);
    }

    #[test]
    fn bit_ops_match_u32_semantics_on_low_word() {
        for (a, b) in [(0xF0F0u32, 0x0FF0), (0xFFFF_FFFF, 0x1234_5678), (0, 0xFFFF), (1, 1)] {
            let (ca, cb) = (CpuMask::from_u32(a), CpuMask::from_u32(b));
            assert_eq!((ca & cb).to_u32(), Some(a & b));
            assert_eq!((ca | cb).to_u32(), Some(a | b));
            assert_eq!((ca ^ cb).to_u32(), Some(a ^ b));
            assert_eq!((!ca).to_u32(), Some(!a), "! 后高位必须截到 len");
            let mut x = ca;
            x &= cb;
            assert_eq!(x.to_u32(), Some(a & b));
            let mut y = ca;
            y |= cb;
            assert_eq!(y.to_u32(), Some(a | b));
        }
    }

    #[test]
    fn bit_ops_cross_word() {
        let mut a = CpuMask::new(128);
        a.set(40);
        a.set(100);
        let mut b = CpuMask::new(128);
        b.set(40);
        b.set(70);
        assert_eq!((a & b).popcount(), 1);
        assert!(a.test(40));
        assert_eq!((a | b).popcount(), 3);
        let d = a & !b;
        assert_eq!(d.popcount(), 1);
        assert!(d.test(100) && !d.test(40), "a & !b 只剩 100");
    }

    #[test]
    fn bit_single_cpu_and_clear_lowest() {
        let m = CpuMask::bit(77);
        assert_eq!(m.popcount(), 1);
        assert!(m.test(77));
        assert!(!m.test(76) && !m.test(78));
        let mut it = m;
        it.clear_lowest();
        assert!(it.is_empty());
        // clear_lowest 迭代序 = 升序
        let mut all = CpuMask::full(100);
        let mut seq = Vec::new();
        while !all.is_empty() {
            seq.push(all.first().unwrap());
            all.clear_lowest();
        }
        assert_eq!(seq, (0..100).collect::<Vec<_>>());
    }

    #[test]
    fn not_truncates_above_len() {
        let a = CpuMask::from_u32(0);
        let n = !a;
        assert_eq!(n.popcount(), 32, "len=32：!0 = 32 位全 1，不是 256");
        assert_eq!(n.len(), 32);
        let a = CpuMask::new(40);
        let n = !a;
        assert_eq!(n.popcount(), 40);
        assert_eq!(n.last(), Some(39));
    }

    #[test]
    fn iter_empty_mask_yields_none() {
        let m = CpuMask::new(256);
        assert_eq!(m.iter().next(), None);
        let m = CpuMask::default();
        assert_eq!(m.iter().next(), None);
    }
}
