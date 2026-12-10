//! 读表器：四种种类的表共用的头与查法。表的格式写在 `tools/genucd.py` 的头注里。
//!
//! 头、长度与结构在编译期校验（[`Table::new`] 是常量函数，用在静态量上，表坏了编译就不过）：
//! 长度与头相符；两级表的平面索引指得到块索引、块索引指得到叶子块；区间集与记录数组的键严格升序；
//! 码点池里都是合法的标量值。每张表另经 [`Table::two_level`]、[`Table::ranges`]、[`Table::records`]、
//! [`Table::pool`] 声明自己的种类，记录数组还声明记录长——查表接口按固定的字节偏移读记录，记录短了
//! 同样编译不过。所以查表不再查边界。

/// 头的字节数。
const HEADER: usize = 16;
/// 格式版本。
const FORMAT: u16 = 1;
/// 平面索引里表示「整面都是缺省值」的记号。
const NO_PLANE: u16 = 0xFFFF;
const KIND_TWO_LEVEL: u8 = 1;
const KIND_RANGES: u8 = 2;
const KIND_RECORDS: u8 = 3;
const KIND_POOL: u8 = 4;

/// 一张表：头解析过，查法按种类分。
#[derive(Clone, Copy, Debug)]
pub(crate) struct Table {
    bytes: &'static [u8],
    kind: u8,
    /// 两级表：每个值占的位数；记录数组：一条记录的字节数。
    bits: u8,
    /// 两级表：块长以 2 为底的对数；记录数组：键的字节数（4 或 8）。
    shift: u8,
    /// 两级表：叶子块的个数；区间集：区间条数；记录数组：记录条数；码点池：码点个数。
    count: usize,
    /// 两级表：叶子位流的起始字节。
    leaf: usize,
}

/// 小端 u16；越界的字节当 0。
#[inline]
const fn u16_at(bytes: &[u8], at: usize) -> u16 {
    (peek(bytes, at) as u16) | ((peek(bytes, at + 1) as u16) << 8)
}

/// 小端 u32；越界的字节当 0——叶子位流的末尾读 u32 时会多读三个字节，靠这个不用补齐。
#[inline]
const fn u32_at(bytes: &[u8], at: usize) -> u32 {
    peek(bytes, at) as u32
        | (peek(bytes, at + 1) as u32) << 8
        | (peek(bytes, at + 2) as u32) << 16
        | (peek(bytes, at + 3) as u32) << 24
}

#[inline]
const fn peek(bytes: &[u8], at: usize) -> u8 {
    if at < bytes.len() {
        bytes[at]
    } else {
        0
    }
}

/// 记录数组里字节偏移 `at` 处的键：`key_len` 是 4 或 8 个字节的小端整数（8 字节的低 32 位在前）。
#[inline]
const fn key_at(bytes: &[u8], key_len: usize, at: usize) -> u64 {
    let mut key = 0u64;
    let mut i = key_len;
    while i > 0 {
        i -= 1;
        key = (key << 8) | peek(bytes, at + i) as u64;
    }
    key
}

impl Table {
    /// 解析头并校验长度与结构。表来自生成器，坏了在这里就炸——用在静态量上就是编译期炸。
    pub(crate) const fn new(bytes: &'static [u8]) -> Table {
        assert!(bytes.len() >= HEADER, "ucd 表比头还短");
        assert!(bytes[0] == b'B' && bytes[1] == b'U' && bytes[2] == b'C' && bytes[3] == b'D', "ucd 表的魔数不对");
        assert!(u16_at(bytes, 4) == FORMAT, "ucd 表的格式版本不认识");
        let kind = bytes[6];
        let bits = bytes[7];
        let shift = bytes[8];
        let count = u32_at(bytes, 12) as usize;
        let leaf;
        let payload;
        if kind == KIND_TWO_LEVEL {
            assert!(bits >= 1 && bits <= 24, "ucd 两级表的值位数不对");
            assert!(shift >= 5 && shift <= 8, "ucd 两级表的块长不对");
            let per_plane = 0x10000usize >> shift;
            let mut mid_words = 0;
            let mut plane = 0;
            while plane < 17 {
                if u16_at(bytes, HEADER + 2 * plane) != NO_PLANE {
                    mid_words += per_plane;
                }
                plane += 1;
            }
            leaf = HEADER + 34 + 2 * mid_words;
            payload = leaf - HEADER + ((count << shift) * bits as usize + 7) / 8;
            // 平面索引须落在块索引数组之内，块索引须指得到叶子块。
            plane = 0;
            while plane < 17 {
                let mid = u16_at(bytes, HEADER + 2 * plane) as usize;
                if mid != NO_PLANE as usize {
                    assert!(mid + per_plane <= mid_words, "ucd 两级表的平面索引越过了块索引数组");
                    let mut i = 0;
                    while i < per_plane {
                        let block = u16_at(bytes, HEADER + 34 + 2 * (mid + i)) as usize;
                        assert!(block < count, "ucd 两级表的块索引指不到叶子块");
                        i += 1;
                    }
                }
                plane += 1;
            }
        } else if kind == KIND_RANGES {
            leaf = HEADER;
            payload = 8 * count;
            // 区间须严格升序、不交叠，落在标量值的范围里。
            let mut i = 0;
            while i < count {
                let at = HEADER + 8 * i;
                let (start, end) = (u32_at(bytes, at), u32_at(bytes, at + 4));
                assert!(start <= end && end < 0x11_0000, "ucd 区间集的区间须不倒置、不越过标量值的范围");
                if i > 0 {
                    assert!(u32_at(bytes, at - 4) < start, "ucd 区间集须严格升序");
                }
                i += 1;
            }
        } else if kind == KIND_RECORDS {
            assert!((shift == 4 || shift == 8) && bits >= shift, "ucd 记录数组的键须是 4 或 8 个字节、记录不短于键");
            leaf = HEADER;
            payload = bits as usize * count;
            // 键须严格升序，二分才成立。
            let (rec, key_len) = (bits as usize, shift as usize);
            let mut i = 1;
            while i < count {
                assert!(key_at(bytes, key_len, HEADER + rec * (i - 1)) < key_at(bytes, key_len, HEADER + rec * i), "ucd 记录数组的键须严格升序");
                i += 1;
            }
        } else if kind == KIND_POOL {
            leaf = HEADER;
            payload = 4 * count;
            // 池里只能有标量值。
            let mut i = 0;
            while i < count {
                let cp = u32_at(bytes, HEADER + 4 * i);
                assert!(cp <= 0x10_FFFF && !(cp >= 0xD800 && cp <= 0xDFFF), "ucd 码点池里只能是标量值");
                i += 1;
            }
        } else {
            panic!("ucd 表的种类不认识");
        }
        assert!(bytes.len() == HEADER + payload, "ucd 表的长度与头不符");
        Table { bytes, kind, bits, shift, count, leaf }
    }

    /// 两级表；别的种类在这里就炸。每张静态表声明自己该是哪种表，文件被换错了编译期就拦。
    pub(crate) const fn two_level(self) -> Table {
        assert!(self.kind == KIND_TWO_LEVEL, "ucd 表该是两级表");
        self
    }

    /// 区间集；别的种类在这里就炸。
    pub(crate) const fn ranges(self) -> Table {
        assert!(self.kind == KIND_RANGES, "ucd 表该是区间集");
        self
    }

    /// 记录数组，记录长 `rec_len` 字节；种类或记录长不对在这里就炸——查表接口按固定的字节偏移读记录。
    pub(crate) const fn records(self, rec_len: usize) -> Table {
        assert!(self.kind == KIND_RECORDS && self.bits as usize == rec_len, "ucd 表该是记录数组，记录长不对");
        self
    }

    /// 码点池；别的种类在这里就炸。
    pub(crate) const fn pool(self) -> Table {
        assert!(self.kind == KIND_POOL, "ucd 表该是码点池");
        self
    }

    /// 两级表：码点的值序号；整面都是缺省值的平面直接给 0。
    #[inline]
    pub(crate) fn get(self, cp: u32) -> u32 {
        debug_assert!(self.kind == KIND_TWO_LEVEL && cp < 0x110000);
        let mid_at = u16_at(self.bytes, HEADER + 2 * (cp >> 16) as usize);
        if mid_at == NO_PLANE {
            return 0;
        }
        let in_plane = (cp >> self.shift) & ((1 << (16 - self.shift)) - 1);
        let block = u16_at(self.bytes, HEADER + 34 + 2 * (mid_at as usize + in_plane as usize)) as usize;
        let bit = ((block << self.shift) | (cp as usize & ((1 << self.shift) - 1))) * self.bits as usize;
        (u32_at(self.bytes, self.leaf + (bit >> 3)) >> (bit & 7)) & ((1 << self.bits) - 1)
    }

    /// 区间集：码点在不在集合里。
    #[inline]
    pub(crate) fn has(self, cp: u32) -> bool {
        debug_assert!(self.kind == KIND_RANGES && cp < 0x110000);
        let (mut lo, mut hi) = (0usize, self.count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let at = HEADER + 8 * mid;
            let (start, end) = (u32_at(self.bytes, at), u32_at(self.bytes, at + 4));
            if cp < start {
                hi = mid;
            } else if cp > end {
                lo = mid + 1;
            } else {
                return true;
            }
        }
        false
    }

    /// 记录数组：按键二分查（键是记录开头 4 个或 8 个字节的小端整数），找到给整条记录。
    #[inline]
    pub(crate) fn record(self, key: u64) -> Option<&'static [u8]> {
        debug_assert!(self.kind == KIND_RECORDS);
        let rec = self.bits as usize;
        let (mut lo, mut hi) = (0usize, self.count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let at = HEADER + rec * mid;
            let found = key_at(self.bytes, self.shift as usize, at);
            if found < key {
                lo = mid + 1;
            } else if found > key {
                hi = mid;
            } else {
                return Some(&self.bytes[at..at + rec]);
            }
        }
        None
    }

    /// 码点池：第 `i` 个码点。
    #[inline]
    pub(crate) fn pool_cp(self, i: usize) -> char {
        debug_assert!(self.kind == KIND_POOL && i < self.count);
        match char::from_u32(u32_at(self.bytes, HEADER + 4 * i)) {
            Some(c) => c,
            None => '\u{FFFD}',
        }
    }
}

/// 记录里的第 `field` 个 u32（从 0 数，第 0 个是键）。
#[inline]
pub(crate) fn r32(rec: &[u8], field: usize) -> u32 {
    u32_at(rec, 4 * field)
}

/// 记录里字节偏移 `at` 上的 u16。
#[inline]
pub(crate) fn r16(rec: &[u8], at: usize) -> u16 {
    u16_at(rec, at)
}

/// 记录里字节偏移 `at` 上的 u8。
#[inline]
pub(crate) fn r8(rec: &[u8], at: usize) -> u8 {
    rec[at]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(kind: u8, a: u8, b: u8, default: u8, nvalues: u16, count: u32) -> Vec<u8> {
        let mut bytes = b"BUCD".to_vec();
        bytes.extend_from_slice(&FORMAT.to_le_bytes());
        bytes.extend_from_slice(&[kind, a, b, default]);
        bytes.extend_from_slice(&nvalues.to_le_bytes());
        bytes.extend_from_slice(&count.to_le_bytes());
        bytes
    }

    /// 手拼一张区间集。
    fn ranges_bytes(pairs: &[(u32, u32)]) -> Vec<u8> {
        let mut bytes = header(KIND_RANGES, 0, 0, 0, 0, pairs.len() as u32);
        for &(lo, hi) in pairs {
            bytes.extend_from_slice(&lo.to_le_bytes());
            bytes.extend_from_slice(&hi.to_le_bytes());
        }
        bytes
    }

    /// 照生成器的格式手拼一张两级表：只有平面 0 的头一块（码点 0 到 31）有数据，值是 0 到 31；值 5 位，块长 32。
    fn two_level_fixture() -> &'static [u8] {
        let (bits, shift) = (5usize, 5usize);
        let mut bytes = header(KIND_TWO_LEVEL, bits as u8, shift as u8, 0, 32, 2);
        let mut top = [NO_PLANE; 17];
        top[0] = 0;
        bytes.extend(top.iter().flat_map(|v| v.to_le_bytes()));
        let mut mid = vec![0u16; 0x10000 >> shift];
        mid[0] = 1;
        bytes.extend(mid.iter().flat_map(|v| v.to_le_bytes()));
        // 两块各 32 个值、每个 5 位：0 号块全 0，1 号块是 0 到 31；位流按字节的低位在前。
        let mut leaf = vec![0u8; (2 * 32 * bits + 7) / 8];
        for v in 0..32usize {
            let bit = (32 + v) * bits;
            leaf[bit >> 3] |= (v as u8) << (bit & 7);
            if (bit & 7) + bits > 8 {
                leaf[(bit >> 3) + 1] |= (v as u8) >> (8 - (bit & 7));
            }
        }
        bytes.extend_from_slice(&leaf);
        Box::leak(bytes.into_boxed_slice())
    }

    #[test]
    fn two_level_fixture_looks_up() {
        let table = Table::new(two_level_fixture());
        assert_eq!((0..32).map(|cp| table.get(cp)).collect::<Vec<_>>(), (0..32).collect::<Vec<_>>());
        assert_eq!(table.get(32), 0, "平面 0 的其余块指到缺省块");
        assert_eq!(table.get(0xFFFF), 0);
        assert_eq!(table.get(0x10000), 0, "别的平面整面缺省");
        assert_eq!(table.get(0x10FFFF), 0);
        assert_eq!(table.bytes.len(), HEADER + 34 + 2 * (0x10000 >> 5) + 40);
    }

    #[test]
    fn every_table_parses_and_sizes_add_up() {
        let mut total = 0;
        for entry in crate::tables::TABLES.iter() {
            total += entry.bytes.len();
        }
        assert_eq!(total, crate::tables::TABLE_BYTES);
        assert_eq!(crate::tables::TABLES.len(), 22);
    }

    #[test]
    fn ranges_fixture() {
        let mut bytes = header(KIND_RANGES, 0, 0, 0, 0, 2);
        bytes.extend_from_slice(&5u32.to_le_bytes());
        bytes.extend_from_slice(&7u32.to_le_bytes());
        bytes.extend_from_slice(&100u32.to_le_bytes());
        bytes.extend_from_slice(&100u32.to_le_bytes());
        let table = Table::new(Box::leak(bytes.into_boxed_slice()));
        let hits: Vec<u32> = (0..102).filter(|&cp| table.has(cp)).collect();
        assert_eq!(hits, [5, 6, 7, 100]);
    }

    #[test]
    fn records_and_pool_fixture() {
        let mut bytes = header(KIND_RECORDS, 8, 4, 0, 0, 2);
        bytes.extend_from_slice(&10u32.to_le_bytes());
        bytes.extend_from_slice(&0xAAAAu32.to_le_bytes());
        bytes.extend_from_slice(&20u32.to_le_bytes());
        bytes.extend_from_slice(&0xBBBBu32.to_le_bytes());
        let table = Table::new(Box::leak(bytes.into_boxed_slice()));
        assert!(table.record(9).is_none());
        assert_eq!(table.record(20).map(|rec| r32(rec, 1)), Some(0xBBBB));
        assert_eq!(table.record(10).map(|rec| r32(rec, 1)), Some(0xAAAA));
        assert!(table.record(21).is_none());

        // 键是 8 个字节的记录数组（规范合成对）：键是 u64，乙占低 32 位、甲占高 32 位，内存里低 32 位在前。
        let mut bytes = header(KIND_RECORDS, 12, 8, 0, 0, 3);
        for (a, b, x) in [(10u32, 1u32, 100u32), (10, 2, 101), (20, 1, 200)] {
            bytes.extend_from_slice(&b.to_le_bytes());
            bytes.extend_from_slice(&a.to_le_bytes());
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        let pairs = Table::new(Box::leak(bytes.into_boxed_slice()));
        assert!(pairs.record((5 << 32) | 1).is_none());
        assert!(pairs.record((10 << 32) | 3).is_none());
        assert_eq!(pairs.record((10 << 32) | 2).map(|rec| r32(rec, 2)), Some(101));
        assert_eq!(pairs.record((20 << 32) | 1).map(|rec| r32(rec, 2)), Some(200));

        let mut bytes = header(KIND_POOL, 0, 0, 0, 0, 2);
        bytes.extend_from_slice(&0x41u32.to_le_bytes());
        bytes.extend_from_slice(&0x1F600u32.to_le_bytes());
        let pool = Table::new(Box::leak(bytes.into_boxed_slice()));
        assert_eq!(pool.pool_cp(0), 'A');
        assert_eq!(pool.pool_cp(1), '\u{1F600}');
    }

    /// 结构坏了也要拒：块索引指不到叶子块、平面索引越过块索引数组、区间乱序或倒置或越界、记录键不升序、
    /// 池里有代理码点或越界的值。
    #[test]
    fn broken_structure_is_rejected() {
        fn leaks(bytes: Vec<u8>) -> &'static [u8] {
            Box::leak(bytes.into_boxed_slice())
        }
        fn rejected(bytes: Vec<u8>) -> bool {
            std::panic::catch_unwind(|| Table::new(leaks(bytes))).is_err()
        }
        // 夹具里块长是 32，平面 0 占满 2048 个字的块索引数组；第 0 块指向 0 号叶子块，第 1 块指向 1 号，叶子块共两个。
        let good = two_level_fixture();
        let mid_at = HEADER + 34;
        assert!(!rejected(good.to_vec()), "没改过的夹具该过");
        let mut block_out = good.to_vec();
        block_out[mid_at + 2] = 2;
        assert!(rejected(block_out), "块索引指到不存在的叶子块");
        let mut plane_out = good.to_vec();
        plane_out[HEADER + 2] = 1;
        assert!(rejected(plane_out), "平面 1 的索引越过块索引数组");
        // 两个平面都有数据、长度对得上的一份，叶子全零（值都是 0）：平面 1 的索引指到块索引数组刚过去的那个字。
        // 越界读到的块索引于是都是 0，别的断言不会先咬住，量得出平面索引这一条。
        let (bits, shift) = (5usize, 5usize);
        let per_plane = 0x10000usize >> shift;
        let mut two_planes = header(KIND_TWO_LEVEL, bits as u8, shift as u8, 0, 32, 2);
        two_planes.extend([0u16, per_plane as u16].iter().chain([0xFFFF; 15].iter()).flat_map(|v| v.to_le_bytes()));
        two_planes.extend(std::iter::once(1u16).chain(std::iter::repeat_n(0u16, 2 * per_plane - 1)).flat_map(u16::to_le_bytes));
        two_planes.extend_from_slice(&[0u8; 40]);
        assert!(!rejected(two_planes.clone()), "两个平面都在的夹具该过");
        let mut plane_just_past = two_planes.clone();
        plane_just_past[HEADER + 2] = (2 * per_plane) as u8;
        plane_just_past[HEADER + 3] = ((2 * per_plane) >> 8) as u8;
        assert!(rejected(plane_just_past), "平面 1 的索引指到块索引数组之外一格");
        let mut plane_aliased = good.to_vec();
        plane_aliased[HEADER + 2] = 0;
        // 平面 1 指到平面 0 的那段：长度算出来少 4096 字节，与头不符，同样拒。
        assert!(rejected(plane_aliased), "两个平面指到同一段，长度对不上");

        fn ranges(pairs: &[(u32, u32)]) -> Vec<u8> {
            let mut bytes = header(KIND_RANGES, 0, 0, 0, 0, pairs.len() as u32);
            for &(lo, hi) in pairs {
                bytes.extend_from_slice(&lo.to_le_bytes());
                bytes.extend_from_slice(&hi.to_le_bytes());
            }
            bytes
        }
        assert!(!rejected(ranges(&[(5, 7), (100, 100)])), "升序的区间该过");
        assert!(rejected(ranges(&[(100, 100), (5, 7)])), "区间乱序");
        assert!(rejected(ranges(&[(5, 7), (7, 9)])), "区间交叠");
        assert!(rejected(ranges(&[(7, 5)])), "区间倒置");
        assert!(rejected(ranges(&[(5, 0x11_0000)])), "区间越过标量值的范围");

        fn records(key_len: usize, keys: &[(u32, u32)]) -> Vec<u8> {
            let mut bytes = header(KIND_RECORDS, (key_len + 4) as u8, key_len as u8, 0, 0, keys.len() as u32);
            for &(lo, hi) in keys {
                if key_len == 8 {
                    bytes.extend_from_slice(&lo.to_le_bytes());
                    bytes.extend_from_slice(&hi.to_le_bytes());
                } else {
                    bytes.extend_from_slice(&lo.to_le_bytes());
                }
                bytes.extend_from_slice(&0xEEEE_EEEEu32.to_le_bytes());
            }
            bytes
        }
        assert!(!rejected(records(4, &[(10, 0), (20, 0)])), "升序的键该过");
        assert!(rejected(records(4, &[(20, 0), (10, 0)])), "键乱序");
        assert!(rejected(records(4, &[(10, 0), (10, 0)])), "键重复");
        // 键是 8 个字节：低 32 位在前。高 32 位升、低 32 位降是升序——比较必须看满 8 个字节。
        assert!(!rejected(records(8, &[(5, 10), (1, 11)])), "八字节的键按整个 u64 升序");
        assert!(rejected(records(8, &[(1, 11), (5, 10)])), "八字节的键乱序");
        assert!(rejected(records(8, &[(1, 10), (1, 10)])), "八字节的键重复");

        fn pool(cps: &[u32]) -> Vec<u8> {
            let mut bytes = header(KIND_POOL, 0, 0, 0, 0, cps.len() as u32);
            for &cp in cps {
                bytes.extend_from_slice(&cp.to_le_bytes());
            }
            bytes
        }
        assert!(!rejected(pool(&[0x41, 0x10_FFFF])), "标量值该过");
        assert!(rejected(pool(&[0xD800])), "高代理码点不是标量值");
        assert!(rejected(pool(&[0xDFFF])), "低代理码点不是标量值");
        assert!(rejected(pool(&[0x11_0000])), "越过标量值的范围");
    }

    /// 每张表声明的种类与记录长：不对就在这里炸。
    #[test]
    fn shape_declarations_are_checked() {
        fn leaks(bytes: Vec<u8>) -> &'static [u8] {
            Box::leak(bytes.into_boxed_slice())
        }
        let mut pairs = header(KIND_RECORDS, 12, 8, 0, 0, 1);
        pairs.extend_from_slice(&1u32.to_le_bytes());
        pairs.extend_from_slice(&10u32.to_le_bytes());
        pairs.extend_from_slice(&100u32.to_le_bytes());
        let pairs = Table::new(leaks(pairs));
        assert!(std::panic::catch_unwind(|| pairs.records(12)).is_ok());
        assert!(std::panic::catch_unwind(|| pairs.records(8)).is_err(), "记录长声明短了要炸");
        assert!(std::panic::catch_unwind(|| pairs.two_level()).is_err(), "种类声明错了要炸");
        assert!(std::panic::catch_unwind(|| pairs.pool()).is_err());
        let set = Table::new(leaks(ranges_bytes(&[(5, 7)])));
        assert!(std::panic::catch_unwind(|| set.ranges()).is_ok());
        assert!(std::panic::catch_unwind(|| set.records(8)).is_err());
        assert!(std::panic::catch_unwind(|| Table::new(two_level_fixture()).two_level()).is_ok());
        assert!(std::panic::catch_unwind(|| Table::new(two_level_fixture()).ranges()).is_err());
        assert!(std::panic::catch_unwind(|| Table::new(two_level_fixture()).records(8)).is_err());
        assert!(std::panic::catch_unwind(|| Table::new(two_level_fixture()).pool()).is_err());
    }

    #[test]
    fn malformed_tables_are_rejected() {
        fn leaks(bytes: Vec<u8>) -> &'static [u8] {
            Box::leak(bytes.into_boxed_slice())
        }
        let good = two_level_fixture();
        let mut short = good.to_vec();
        short.pop();
        let mut bad_magic = good.to_vec();
        bad_magic[0] = b'X';
        let mut bad_version = good.to_vec();
        bad_version[4] = 2;
        let mut bad_kind = good.to_vec();
        bad_kind[6] = 9;
        let mut bad_bits = good.to_vec();
        bad_bits[7] = 0;
        let mut bad_shift = good.to_vec();
        bad_shift[8] = 4;
        let too_short = leaks(b"BUCD".to_vec());
        for bad in [short, bad_magic, bad_version, bad_kind, bad_bits, bad_shift] {
            assert!(std::panic::catch_unwind(|| Table::new(leaks(bad))).is_err());
        }
        assert!(std::panic::catch_unwind(|| Table::new(too_short)).is_err());
    }
}
