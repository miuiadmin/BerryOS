//! 内容定义分块器（backup-sync 契约二流程图的分块级——FastCDC 分块首刀）。
//!
//! 滚动哈希加归一化切点（FastCDC 一族的形）：
//!
//! - **滚动哈希** = Gear：每进一个字节 `h = (h << 1) + GEAR[b]`（64 位回绕）。
//!   64 位移位加法天然只看最近 64 个字节——不需要窗口缓冲。
//! - **切点**：当前块凑满 [`MIN_SIZE`]（16KiB）之后逐字节看 `h & mask == 0`；
//!   块长到 [`MAX_SIZE`]（256KiB）强制切。
//! - **归一化切点**：从 [`MIN_SIZE`] 到 [`MAX_SIZE`] 分三段——小段不到
//!   72KiB、中段不到 128KiB、其余是大段；段越靠后掩码位数越少（16 / 15 / 10
//!   位），越容易切。三张掩码逐级嵌套：大段的位集是中段的子集、中段的是
//!   小段的子集。
//! - 掩码只取哈希的高 32 位：Gear 哈希低位上的每一位只混了很少几个字节，
//!   高位才看满了窗口。
//!
//! 流式形（本刀定，落决策行）：推送式状态机——[`FastCdc::push`] 喂一段字节，
//! 按序交出若干**片**（[`Piece`]）：片的字节是当前块的一段，`end` 说明片尾
//! 是不是切点。分块器自己不存数据（状态只有哈希与计数），已切的块与待切
//! 的块都不缓存——零拷贝、零分配，块由调用方自己拼。流结束时最后一个切点
//! 之后的尾巴由调用方收尾（可能短于 [`MIN_SIZE`]）。
//!
//! 抗插入移位：切点只取决于「窗口里的字节 + 它在本块里的位置」，与块在流里
//! 的起点无关。头部插入字节后，新流的第一个切点至多在 [`MAX_SIZE`] 处（强制
//! 切）；此后在至多一个最大块长度内与原流的切点重新对齐——对齐之后两边
//! 逐块相同。

/// 平均块长（契约钉值）：64KiB。
pub const AVG_SIZE: usize = 64 * 1024;

/// 最小块长（契约未写，本刀定：均值的四分之一）。
pub const MIN_SIZE: usize = AVG_SIZE / 4;

/// 最大块长（契约未写，本刀定：均值的四倍）。
pub const MAX_SIZE: usize = AVG_SIZE * 4;

/// 小段的终点（不含）：块长到了这里换中段掩码。
const SMALL_END: usize = 72 * 1024;

/// 中段的终点（不含）：块长到了这里换大段掩码。
const AVG_END: usize = 128 * 1024;

/// 三张掩码的位数：小段最多（最难切）、大段最少。
const BITS_SMALL: u32 = 16;
const BITS_AVG: u32 = 15;
const BITS_LARGE: u32 = 10;

const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Gear 表：256 个定种子的伪随机 64 位数（编译期生成，不占源码行）。
const fn gear_table() -> [u64; 256] {
    let mut t = [0u64; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = splitmix64(0x0DDB_1A5E_5BAD_5EED ^ (i as u64));
        i += 1;
    }
    t
}

const GEAR: [u64; 256] = gear_table();

/// 取哈希高 32 位里的前 `bits` 个位（按位反转序摊开）。位序固定，所以位数少
/// 的掩码是位数多的掩码的子集。
const fn mask(bits: u32) -> u64 {
    let mut m = 0u64;
    let mut i = 0u32;
    while i < bits {
        m |= 1u64 << (32 + (i.reverse_bits() >> 27));
        i += 1;
    }
    m
}

/// 小段掩码：块长刚过 [`MIN_SIZE`]，最难切。
pub const MASK_SMALL: u64 = mask(BITS_SMALL);

/// 中段掩码。
pub const MASK_AVG: u64 = mask(BITS_AVG);

/// 大段掩码：块长偏大，最容易切。
pub const MASK_LARGE: u64 = mask(BITS_LARGE);

/// 片尾是不是切点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkEnd {
    /// 片尾是切点：当前块到此为止，下一片属于新块。
    Boundary,
    /// 片尾只是本段的末尾：当前块还没切完。
    More,
}

/// 交出来的一片：当前块里连续的一段字节，借自喂进去的那一段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece<'a> {
    /// 这一片的字节（非空）。
    pub data: &'a [u8],
    /// 片尾是不是切点。
    pub end: ChunkEnd,
}

impl Piece<'_> {
    /// 片尾是不是切点。
    pub fn is_boundary(&self) -> bool {
        self.end == ChunkEnd::Boundary
    }

    /// 这一片的字节数。
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// 这一片是否为空（按契约不会出现空片）。
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
}

/// 内容定义分块器：状态只有滚动哈希与块内计数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FastCdc {
    /// 滚动哈希（每块从头起算）。
    hash: u64,
    /// 当前块已经喂进的字节数。
    pos: usize,
}

impl FastCdc {
    /// 新的分块器（空块起手）。
    pub const fn new() -> Self {
        FastCdc { hash: 0, pos: 0 }
    }

    /// 喂一段字节，按序交出若干片。每片都是当前块里连续的一段；`end` 是
    /// [`ChunkEnd::Boundary`] 的片以切点收尾。空段不交片。
    pub fn push<'a>(&mut self, data: &'a [u8], mut out: impl FnMut(Piece<'a>)) {
        let mut start = 0;
        while start < data.len() {
            match self.scan(&data[start..]) {
                Some(len) => {
                    out(Piece {
                        data: &data[start..start + len],
                        end: ChunkEnd::Boundary,
                    });
                    start += len;
                }
                None => {
                    out(Piece {
                        data: &data[start..],
                        end: ChunkEnd::More,
                    });
                    start = data.len();
                }
            }
        }
    }

    /// 当前块已经喂进、还没切出的字节数。
    pub fn in_progress(&self) -> usize {
        self.pos
    }

    /// 从段头扫到第一个切点（含），返回这段里属于切点及之前的字节数，并把
    /// 状态复位成新块。段里没有切点就把哈希与计数推进到段尾，返回 None。
    fn scan(&mut self, data: &[u8]) -> Option<usize> {
        let mut h = self.hash;
        let mut n = self.pos;
        for (i, &b) in data.iter().enumerate() {
            h = (h << 1).wrapping_add(GEAR[b as usize]);
            n += 1;
            if cut_here(h, n) {
                self.hash = 0;
                self.pos = 0;
                return Some(i + 1);
            }
        }
        self.hash = h;
        self.pos = n;
        None
    }
}

impl Default for FastCdc {
    fn default() -> Self {
        Self::new()
    }
}

/// 块内第 `n` 个字节（从 1 数）进来之后滚动哈希是 `h`：这一位是不是切点。
/// 不足最小块永不是；到了最大块恒是；其间看所在段的掩码。
fn cut_here(h: u64, n: usize) -> bool {
    if n < MIN_SIZE {
        return false;
    }
    if n >= MAX_SIZE {
        return true;
    }
    let m = if n < SMALL_END {
        MASK_SMALL
    } else if n < AVG_END {
        MASK_AVG
    } else {
        MASK_LARGE
    };
    h & m == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 定种子伪随机字节（xorshift64，每步出 8 字节）。
    fn sample(len: usize, seed: u64) -> Vec<u8> {
        let mut r = seed | 1;
        let mut v = Vec::with_capacity(len);
        while v.len() < len {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            v.extend_from_slice(&r.to_le_bytes());
        }
        v.truncate(len);
        v
    }

    fn next(r: &mut u64) -> u64 {
        *r ^= *r << 13;
        *r ^= *r >> 7;
        *r ^= *r << 17;
        *r
    }

    /// 参照用的 Gear 表项：u128 乘法独立实现 splitmix64（不借被测的
    /// `wrapping_mul` 版）。
    fn ref_gear(i: usize) -> u64 {
        const C: u128 = 0x9E37_79B9_7F4A_7C15;
        const M1: u128 = 0xBF58_476D_1CE4_E5B9;
        const M2: u128 = 0x94D0_49BB_1331_11EB;
        let all = u64::MAX as u128;
        let mut z = 0x0DDB_1A5E_5BAD_5EEDu128 ^ (i as u128);
        z = (z + C) & all;
        z = ((z ^ (z >> 30)) * M1) & all;
        z = ((z ^ (z >> 27)) * M2) & all;
        let z = z as u64;
        z ^ (z >> 31)
    }

    /// 滚动哈希的直接定义：最近至多 64 个字节的 `GEAR[b] << 滞后` 之和。
    fn slow_hash(window: &[u8], gear: &[u64; 256]) -> u64 {
        let mut h = 0u64;
        for (lag, &b) in window.iter().rev().enumerate().take(64) {
            h = h.wrapping_add(gear[b as usize] << lag);
        }
        h
    }

    /// 参照分块器——与被测不同的代数形：把 64 位窗口劈成两条 32 位车道。
    /// 低车道是带移出的 64 位递推 `A = (A << 1) + G[b] − (G[b₋₃₂] << 32)`，
    /// 高车道是它 32 步前的值再左移 32 位。切点判据与三张掩码都用字面量
    /// 写死。返回每个切点的绝对位置（不含，即块的终点）。
    fn ref_boundaries(data: &[u8]) -> Vec<usize> {
        const MIN: usize = 16 * 1024;
        const S_END: usize = 72 * 1024;
        const A_END: usize = 128 * 1024;
        const MAX: usize = 256 * 1024;
        const MS: u64 = 0x5555_5555_0000_0000;
        const MA: u64 = 0x1555_5555_0000_0000;
        const ML: u64 = 0x1115_1115_0000_0000;
        let mut gear = [0u64; 256];
        for (i, g) in gear.iter_mut().enumerate() {
            *g = ref_gear(i);
        }
        let mut out = Vec::new();
        let mut k = 0usize; // 本块里这个字节的序号（从 0 数）
        let mut lane = 0u64;
        let mut bytes = [0u8; 32];
        let mut lanes = [0u64; 32];
        for (p, &b) in data.iter().enumerate() {
            let leaving = bytes[k % 32];
            let low = if k >= 32 { lanes[k % 32] } else { 0 };
            lane = (lane << 1).wrapping_add(gear[b as usize]);
            if k >= 32 {
                lane = lane.wrapping_sub(gear[leaving as usize] << 32);
            }
            bytes[k % 32] = b;
            lanes[k % 32] = lane;
            let n = k + 1;
            let h = lane.wrapping_add(low << 32);
            let cut = n >= MAX
                || (n >= MIN
                    && h & (if n < S_END {
                        MS
                    } else if n < A_END {
                        MA
                    } else {
                        ML
                    }) == 0);
            k += 1;
            if cut {
                out.push(p + 1);
                k = 0;
                lane = 0;
            }
        }
        out
    }

    /// 整段一次喂进去，返回每个块的长度（最后那个切点之后的尾巴不算块）。
    fn chunk_lens(data: &[u8]) -> Vec<usize> {
        let mut lens = Vec::new();
        let mut acc = 0usize;
        FastCdc::new().push(data, |p| {
            acc += p.data.len();
            if p.is_boundary() {
                lens.push(acc);
                acc = 0;
            }
        });
        assert!(acc < MAX_SIZE, "尾段 {acc} 不该留着不切");
        lens
    }

    /// 按给定的段长循环切片喂一整条流，逐片核账，返回每个切点的绝对位置。
    fn feed_checked(data: &[u8], mut slice_len: impl FnMut() -> usize) -> Vec<usize> {
        let mut c = FastCdc::new();
        let mut cuts = Vec::new();
        let mut acc = 0usize; // 当前块累计
        let mut at = 0usize;
        while at < data.len() {
            let end = (at + slice_len().max(1)).min(data.len());
            let mut delivered = 0usize;
            let mut last_was_boundary = false;
            c.push(&data[at..end], |p| {
                assert!(!p.is_empty(), "不交空片");
                delivered += p.data.len();
                acc += p.data.len();
                last_was_boundary = p.is_boundary();
                if p.is_boundary() {
                    assert!(
                        (MIN_SIZE..=MAX_SIZE).contains(&acc),
                        "块长 {acc} 不在 [{MIN_SIZE}, {MAX_SIZE}]"
                    );
                    cuts.push(at + delivered);
                    acc = 0;
                }
            });
            assert_eq!(delivered, end - at, "片拼起来必须就是喂进去的那一段");
            assert_eq!(c.in_progress(), acc);
            // 切点恰好落在段尾时这一段以切点片收尾，后面不拖空片。
            if let Some(&last) = cuts.last() {
                if last == end {
                    assert!(last_was_boundary);
                }
            }
            at = end;
        }
        assert!(acc < MAX_SIZE, "尾段 {acc} 不该留着不切");
        cuts
    }

    fn abs_positions(lens: &[usize]) -> Vec<usize> {
        let mut at = 0usize;
        lens.iter()
            .map(|l| {
                at += l;
                at
            })
            .collect()
    }

    #[test]
    fn constants_and_table_are_as_documented() {
        // 契约钉值与本刀定的两个帽。
        assert_eq!(AVG_SIZE, 65536);
        assert_eq!(MIN_SIZE, 16384);
        assert_eq!(MAX_SIZE, 262144);
        assert_eq!(MIN_SIZE, AVG_SIZE / 4);
        assert_eq!(MAX_SIZE, AVG_SIZE * 4);
        // 伪随机数发生器对得上 splitmix64 的公开参考值（种子 0 的首个输出）。
        assert_eq!(splitmix64(0), 0xE220_A839_7B1D_CDAF);
        // Gear 表：与独立实现逐项相等、互不相同、没有零。
        let mut seen = std::collections::HashSet::new();
        for i in 0..256 {
            assert_eq!(GEAR[i], ref_gear(i), "GEAR[{i}]");
            assert_ne!(GEAR[i], 0);
            assert!(seen.insert(GEAR[i]), "GEAR[{i}] 与别的项撞了");
        }
        // 三张掩码：字面值、位数、嵌套、只占高 32 位。
        assert_eq!(MASK_SMALL, 0x5555_5555_0000_0000);
        assert_eq!(MASK_AVG, 0x1555_5555_0000_0000);
        assert_eq!(MASK_LARGE, 0x1115_1115_0000_0000);
        assert_eq!(MASK_SMALL.count_ones(), 16);
        assert_eq!(MASK_AVG.count_ones(), 15);
        assert_eq!(MASK_LARGE.count_ones(), 10);
        assert_eq!(MASK_LARGE & !MASK_AVG, 0, "大段的位集是中段的子集");
        assert_eq!(MASK_AVG & !MASK_SMALL, 0, "中段的位集是小段的子集");
        for m in [MASK_SMALL, MASK_AVG, MASK_LARGE] {
            assert_eq!(m & 0xFFFF_FFFF, 0, "掩码不取低 32 位");
        }
    }

    #[test]
    fn cut_decision_follows_zones() {
        // 不足最小块：哈希全零也不是切点。
        for n in [0, 1, MIN_SIZE / 2, MIN_SIZE - 1] {
            assert!(!cut_here(0, n));
            assert!(!cut_here(u64::MAX, n));
        }
        // 到了最大块：恒是切点。
        for n in [MAX_SIZE, MAX_SIZE + 1, 2 * MAX_SIZE] {
            assert!(cut_here(u64::MAX, n));
            assert!(cut_here(0, n));
        }
        // 其间：哈希在掩码位上全零恒切、全一恒不切。
        for n in [
            MIN_SIZE,
            MIN_SIZE + 1,
            SMALL_END - 1,
            SMALL_END,
            AVG_END - 1,
            AVG_END,
            MAX_SIZE - 1,
        ] {
            assert!(cut_here(0, n), "n {n}");
            assert!(!cut_here(u64::MAX, n), "n {n}");
        }
        // 小段掩码上有位、中段掩码上没有的哈希：小段不切、到了段界就切。
        let only_small = MASK_SMALL & !MASK_AVG;
        assert_ne!(only_small, 0);
        assert!(!cut_here(only_small, MIN_SIZE));
        assert!(!cut_here(only_small, SMALL_END - 1));
        assert!(cut_here(only_small, SMALL_END));
        assert!(cut_here(only_small, AVG_END));
        assert!(cut_here(only_small, MAX_SIZE - 1));
        // 中段掩码上有位、大段掩码上没有的哈希：小段中段不切、到了段界就切。
        let only_avg = MASK_AVG & !MASK_LARGE;
        assert_ne!(only_avg, 0);
        assert!(!cut_here(only_avg, SMALL_END - 1));
        assert!(!cut_here(only_avg, AVG_END - 1));
        assert!(cut_here(only_avg, AVG_END));
        assert!(cut_here(only_avg, MAX_SIZE - 1));
        // 低 32 位不参与判定。
        for n in [MIN_SIZE, SMALL_END, AVG_END, MAX_SIZE - 1] {
            assert!(cut_here(0xFFFF_FFFF, n));
            assert_eq!(
                cut_here(0xFFFF_FFFF_0000_0123, n),
                cut_here(0xFFFF_FFFF_0000_0000, n)
            );
        }
    }

    /// 滚动哈希对得上直接定义：逐字节喂，每一步都拿「最近至多 64 字节的
    /// 窗口和」重算一遍。
    #[test]
    fn rolling_hash_matches_direct_definition() {
        let data = sample(1 << 20, 0x5101_0001);
        let mut gear = [0u64; 256];
        for (i, g) in gear.iter_mut().enumerate() {
            *g = ref_gear(i);
        }
        let mut c = FastCdc::new();
        let mut start = 0usize; // 当前块起点
        let mut boundaries = 0usize;
        for (p, &b) in data.iter().enumerate() {
            let mut boundary = false;
            c.push(&data[p..p + 1], |piece| {
                assert_eq!(piece.data, &[b]);
                boundary = piece.is_boundary();
            });
            if boundary {
                boundaries += 1;
                assert_eq!((c.hash, c.pos), (0, 0), "切点之后状态复位成新块");
                start = p + 1;
            } else {
                assert_eq!(c.hash, slow_hash(&data[start..=p], &gear), "位置 {p}");
                assert_eq!(c.pos, p + 1 - start);
            }
        }
        // 这段样本里确实切过刀（上面的复位分支不是空转）。
        assert!(boundaries >= 6, "只切了 {boundaries} 刀");
    }

    /// 切点与独立参照逐刀相等——整段喂、各种定长切片、随机长切片都一样；
    /// 逐片核账：没有空片、片拼起来就是喂进去的那段、块长恒在最小最大之间。
    #[test]
    fn boundaries_match_independent_reference_under_any_slicing() {
        let data = sample(4 << 20, 0xCDC_2026);
        let want = ref_boundaries(&data);
        assert!(want.len() > 50, "参照只切出 {} 刀", want.len());
        // 整段一次喂。
        assert_eq!(feed_checked(&data, || usize::MAX), want);
        assert_eq!(abs_positions(&chunk_lens(&data)), want);
        for l in &chunk_lens(&data) {
            assert!((MIN_SIZE..=MAX_SIZE).contains(l));
        }
        // 定长切片：窗口、最小块、最大块的两侧。
        for len in [
            3usize,
            7,
            63,
            64,
            65,
            4095,
            MIN_SIZE - 1,
            MIN_SIZE,
            MIN_SIZE + 1,
            MAX_SIZE - 1,
            MAX_SIZE,
            MAX_SIZE + 1,
        ] {
            assert_eq!(feed_checked(&data, || len), want, "段长 {len}");
        }
        // 随机长切片。
        let mut r = 0x5EED_0001u64;
        assert_eq!(feed_checked(&data, || (next(&mut r) % 3000 + 1) as usize), want);
        let mut r = 0x5EED_0002u64;
        assert_eq!(feed_checked(&data, || (next(&mut r) % 200_000 + 1) as usize), want);
        // 一字节一段（前 1MiB）。
        let head = &data[..1 << 20];
        assert_eq!(feed_checked(head, || 1), ref_boundaries(head));
        // 三段都切到过刀：小段、中段、大段各占一席。
        let (mut s, mut a, mut l) = (0usize, 0usize, 0usize);
        let mut prev = 0usize;
        for &x in &want {
            let len = x - prev;
            prev = x;
            if len < 72 * 1024 {
                s += 1;
            } else if len < 128 * 1024 {
                a += 1;
            } else {
                l += 1;
            }
        }
        assert!(s > 10 && a > 10 && l > 0, "小段 {s} 中段 {a} 大段 {l}");
    }

    #[test]
    fn empty_and_tiny_inputs_do_not_panic() {
        // 空段不交片。
        let mut c = FastCdc::new();
        let mut calls = 0usize;
        c.push(&[], |_| calls += 1);
        assert_eq!(calls, 0);
        assert_eq!(c.in_progress(), 0);
        // 小于最小块的输入：原样一片交回，状态只记账。
        for len in [1usize, 2, 100, MIN_SIZE / 2, MIN_SIZE - 1] {
            let mut c = FastCdc::new();
            let data = sample(len, len as u64);
            let mut got = Vec::new();
            c.push(&data, |p| {
                assert!(!p.is_boundary());
                got.extend_from_slice(p.data);
            });
            assert_eq!(got, data, "长 {len}");
            assert_eq!(c.in_progress(), len);
            assert_eq!(c, FastCdc { hash: c.hash, pos: len });
        }
        // 零字节输入再喂空段还是零片。
        let mut c = FastCdc::new();
        let mut calls = 0usize;
        c.push(&[], |_| calls += 1);
        c.push(&[], |_| calls += 1);
        assert_eq!((calls, c.in_progress()), (0, 0));
        assert_eq!(FastCdc::default(), FastCdc::new());
    }

    #[test]
    fn cut_at_slice_end_ends_the_slice_with_a_boundary_piece() {
        let data = sample(1 << 20, 0xC0FF_EE01);
        let want = ref_boundaries(&data);
        let first = want[0];
        // 恰好喂到切点：交出一片、以切点收尾，状态归零。
        let mut c = FastCdc::new();
        let mut shape = Vec::new();
        c.push(&data[..first], |p| shape.push((p.data.len(), p.end)));
        assert_eq!(shape, vec![(first, ChunkEnd::Boundary)]);
        assert_eq!((c.hash, c.pos, c.in_progress()), (0, 0, 0));
        // 切点之后再接着喂：与整段喂的后续切点一致。
        let mut rest = Vec::new();
        let mut at = first;
        c.push(&data[first..], |p| {
            at += p.data.len();
            if p.is_boundary() {
                rest.push(at);
            }
        });
        assert_eq!(rest, want[1..]);
        // 切点后只多一个字节：一片切点片、一片 1 字节的续片。
        let mut c = FastCdc::new();
        let mut shape = Vec::new();
        c.push(&data[..first + 1], |p| shape.push((p.data.len(), p.end)));
        assert_eq!(
            shape,
            vec![(first, ChunkEnd::Boundary), (1, ChunkEnd::More)]
        );
        assert_eq!(c.in_progress(), 1);
    }

    /// 恒定字节流：滚动哈希在 64 字节之后是个定值，三张掩码都对不上，只在
    /// 最大块处强制切——期望值按直接定义独立算。
    #[test]
    fn constant_input_cuts_only_at_the_maximum() {
        let mut gear = [0u64; 256];
        for (i, g) in gear.iter_mut().enumerate() {
            *g = ref_gear(i);
        }
        const SLICE: usize = 1000;
        let slices = MAX_SIZE / SLICE + 1;
        let tail = slices * SLICE - MAX_SIZE;
        assert_eq!(tail, 856);
        for b in 0u8..=255 {
            let h = slow_hash(&[b; 64], &gear);
            assert_ne!(h & 0x5555_5555_0000_0000, 0, "字节 {b}");
            assert_ne!(h & 0x1555_5555_0000_0000, 0, "字节 {b}");
            assert_ne!(h & 0x1115_1115_0000_0000, 0, "字节 {b}");
            let mut c = FastCdc::new();
            let mut acc = 0usize;
            let mut boundaries = 0usize;
            for _ in 0..slices {
                c.push(&[b; SLICE], |p| {
                    acc += p.data.len();
                    if p.is_boundary() {
                        assert_eq!(acc, MAX_SIZE, "字节 {b}");
                        boundaries += 1;
                        acc = 0;
                    }
                });
            }
            assert_eq!((boundaries, acc), (1, tail), "字节 {b}");
            assert_eq!(c.in_progress(), tail);
        }
    }

    /// 结构化数据（全零、周期图案、文本、长短行、稀疏翻转）也不会切出界
    /// 外的块，且与参照逐刀相等。
    #[test]
    fn structured_inputs_stay_within_bounds_and_match_reference() {
        let pat = sample(1024, 0xA11CE_0001);
        let text = b"BerryFS CoW B+Tree generation snapshot; backupd traverses the read-only tree. ";
        let mut periodic = Vec::new();
        while periodic.len() < (4 << 20) {
            periodic.extend_from_slice(&pat);
        }
        let mut prose = Vec::new();
        while prose.len() < (4 << 20) {
            prose.extend_from_slice(text);
        }
        let mut runs = Vec::new();
        let mut r = 0xA11CE_0002u64;
        while runs.len() < (4 << 20) {
            let len = (next(&mut r) % 300_000) as usize;
            let fill = (next(&mut r) & 0xFF) as u8;
            if next(&mut r) % 3 == 0 {
                runs.extend(std::iter::repeat_n(fill, len));
            } else {
                runs.extend(sample(len, next(&mut r)));
            }
        }
        runs.truncate(4 << 20);
        let mut sparse = vec![0u8; 4 << 20];
        let mut r = 0xA11CE_0003u64;
        let n = sparse.len();
        for _ in 0..6000 {
            let at = (next(&mut r) as usize) % n;
            let bit = 1u8 << (next(&mut r) % 8);
            sparse[at] ^= bit;
        }
        let mut all = Vec::new();
        for (name, data) in [
            ("zeros", vec![0u8; 4 << 20]),
            ("periodic", periodic),
            ("prose", prose),
            ("runs", runs),
            ("sparse", sparse),
        ] {
            let lens = chunk_lens(&data);
            assert_eq!(abs_positions(&lens), ref_boundaries(&data), "{name}");
            let mut distinct = std::collections::BTreeSet::new();
            for l in &lens {
                assert!((MIN_SIZE..=MAX_SIZE).contains(l), "{name} 块长 {l}");
                distinct.insert(*l);
            }
            assert!(lens.len() >= 15, "{name} 只切出 {} 块", lens.len());
            if name == "zeros" {
                assert_eq!(distinct.iter().collect::<Vec<_>>(), vec![&MAX_SIZE]);
            }
            all.push((name, lens.len(), distinct.len()));
        }
        // 不是空转：五种数据至少切出两种不同的块长轮廓。
        assert!(all.iter().map(|x| (x.1, x.2)).collect::<std::collections::HashSet<_>>().len() >= 3);
    }

    /// 定种子伪随机样本的平均块长落在 64KiB 的 ±10% 之内。
    #[test]
    fn mean_chunk_size_on_pseudo_random_sample_is_near_64kib() {
        let data = sample(32 << 20, 0xCDC_2026);
        let lens = chunk_lens(&data);
        let total: usize = lens.iter().sum();
        let mean = total as f64 / lens.len() as f64;
        println!("平均块长 {:.2} KiB（{} 块 / {} MiB）", mean / 1024.0, lens.len(), data.len() >> 20);
        assert!(mean >= AVG_SIZE as f64 * 0.9 && mean <= AVG_SIZE as f64 * 1.1, "平均块长 {mean}");
    }

    /// 抗插入移位：头部插入 k 个字节后，新流的第一个切点至多在最大块处；
    /// 此后在至多一个最大块长度内与原流的切点重新对齐；对齐之后两边逐块
    /// 相同。
    #[test]
    fn head_insertion_realigns_within_one_max_chunk() {
        let s = sample(4 << 20, 0x5A1F_0001);
        let base = abs_positions(&chunk_lens(&s));
        let base_set: std::collections::HashSet<usize> = base.iter().copied().collect();
        let mut realigned_at_once = 0usize;
        for k in [1usize, 2, 63, 64, 65, 100, 1000, 4096, 8192, 15000] {
            let mut t = sample(k, 0x1A5E_0000 + k as u64);
            t.extend_from_slice(&s);
            let got = abs_positions(&chunk_lens(&t));
            // 受影响的只有头部：第一个切点至多在最大块处。
            assert!(got[0] <= MAX_SIZE, "k {k} 首切点 {}", got[0]);
            // 重新对齐：第一个落在「原流切点 + k」上的新切点。
            let i = got
                .iter()
                .position(|&x| x >= k && base_set.contains(&(x - k)))
                .unwrap_or_else(|| panic!("k {k} 没有重新对齐"));
            // 至多一个最大块长度之内。
            assert!(
                i == 0 || got[i] - got[0] <= MAX_SIZE,
                "k {k} 对齐点 {} 距首切点 {}",
                got[i],
                got[0]
            );
            if i == 0 {
                realigned_at_once += 1;
            }
            // 对齐之后两边逐块相同。
            let j = base.iter().position(|&x| x == got[i] - k).unwrap();
            assert_eq!(
                &got[i..],
                base[j..].iter().map(|x| x + k).collect::<Vec<_>>().as_slice(),
                "k {k}"
            );
        }
        // 这份定种子样本上十种插入长度都是一次对齐（首切点就是原流首切点挪
        // k 个字节）。上面钉的是契约——至多一个最大块长度内对齐；一次对齐
        // 是概率性质（最小块之前的 k 个位置是新查的），不钉死。
        assert!(realigned_at_once >= 7, "一次对齐的插入长度数 {realigned_at_once}");
    }

    /// 插在流的中段：插入点之前的切点一个不动；之后同样重新对齐。
    #[test]
    fn middle_insertion_keeps_earlier_boundaries_and_realigns_after() {
        let s = sample(4 << 20, 0x5A1F_0002);
        let base = abs_positions(&chunk_lens(&s));
        let at = 1_500_003usize;
        let k = 777usize;
        let mut t = s[..at].to_vec();
        t.extend(sample(k, 0x1A5E_7777));
        t.extend_from_slice(&s[at..]);
        let got = abs_positions(&chunk_lens(&t));
        // 插入点之前的切点一个不动。
        let before = base.iter().copied().filter(|&x| x <= at).count();
        assert!(before >= 10);
        assert_eq!(&got[..before], &base[..before]);
        assert!(got[before] > at);
        // 之后重新对齐，对齐之后两边逐块相同。
        let base_set: std::collections::HashSet<usize> = base.iter().copied().collect();
        let i = got
            .iter()
            .position(|&x| x >= k && base_set.contains(&(x - k)))
            .unwrap();
        let j = base.iter().position(|&x| x == got[i] - k).unwrap();
        assert!(i >= before);
        assert_eq!(
            &got[i..],
            base[j..].iter().map(|x| x + k).collect::<Vec<_>>().as_slice()
        );
    }

    /// 复制出去的分块器接着喂，切点与一路喂下来的相同。
    /// 喂一段、收集这一段里切点的相对位置。
    fn cut_positions(c: &mut FastCdc, data: &[u8]) -> Vec<usize> {
        let mut cuts = Vec::new();
        let mut at = 0usize;
        c.push(data, |p| {
            at += p.data.len();
            if p.is_boundary() {
                cuts.push(at);
            }
        });
        cuts
    }

    /// 复制出去的分块器接着喂，切点与一路喂下来的相同，也与整段喂的相同。
    #[test]
    fn copied_chunker_continues_identically() {
        let data = sample(2 << 20, 0x5A1F_0003);
        let split = 700_003usize;
        let want = ref_boundaries(&data);
        let done = want.iter().copied().filter(|&x| x <= split).count();
        assert!(done >= 5);
        // 一路喂到底。
        let mut a = FastCdc::new();
        let head = cut_positions(&mut a, &data[..split]);
        assert_eq!(head, want[..done]);
        let carried = a.in_progress();
        assert_eq!(carried, split - want[done - 1]);
        let tail = cut_positions(&mut a, &data[split..]);
        // 在同一点复制出去的那一份，接着喂出同样的切点。
        let mut copied = FastCdc::new();
        cut_positions(&mut copied, &data[..split]);
        assert_eq!(copied.in_progress(), carried);
        let tail_copied = cut_positions(&mut copied, &data[split..]);
        assert_eq!(tail_copied, tail);
        // 拼回绝对位置就是整段喂的结果。
        let all: Vec<usize> = head
            .iter()
            .copied()
            .chain(tail.iter().map(|x| x + split))
            .collect();
        assert_eq!(all, want);
    }
}
