//! berry-tzdb —— 时区规则表：按 UTC 时刻查一个时区的偏移与是否夏令时（i18n-a11y 总体设计第一节
//! 条款 2 的共享时区表读面首刀：`.agents/plans/i18n-a11y/design.md`）。
//!
//! ## 做什么
//!
//! - [`Tzdb`]：一张烘好的表。表里每个时区是一条「按时刻升序的跳变表」加一段「末次跳变之后的
//!   规则串」；跳变表只收 1970 年起的（时刻是 8 字节，2038 年之后数据里排着的跳变照留——
//!   规则写不成一行 POSIX 串的时区，IANA 数据会把跳变一直排到 2086 年，脚部规则串只是更
//!   往后的近似），1970 年之前的时刻取第一条跳变之前的那个类型。
//! - [`ZoneRef::offset_at`]：二分出最后一个不晚于所问时刻的跳变，取它之后的偏移；跳变时刻本身
//!   已经是新偏移。跳变全部走完就按规则串推当年的夏令时起止，没有规则串就停在最后一条跳变上。
//! - [`Tzdb::baked`]：随 crate 入库的那张表（`tables/tzdb.bin`，IANA 时区数据 2026f 的快照烘出）。
//!
//! ## 表的布局（v1，全部小端）
//!
//! ```text
//! 偏移   长度  内容
//! 0      4     魔数 "BTZD"
//! 4      2     版本 = 1
//! 6      2     旗标 = 0
//! 8      4     时区数 zone_count
//! 12     4     目录偏移 dir_off（恒等于 64：目录紧跟头部）
//! 16     4+4  跳变时刻段 times_off / times_len（每条 8 字节 i64：距 1970-01-01T00:00:00Z 的秒）
//! 24     4+4  类型下标段 idx_off / idx_len（每条 1 字节：跳变之后取本时区的第几个类型）
//! 32     4+4  类型段 types_off / types_len（每项 6 字节：i32 偏移秒、u8 是否夏令时、u8 保留）
//! 40     4+4  字符串段 strs_off / strs_len（NUL 结尾：时区名、规则串、tzdata 版本）
//! 48     4     used_len：页填充之前的字节数
//! 52     4     版本串在字符串段里的偏移（0xFFFF_FFFF = 没有）
//! 56     8     保留
//! ```
//!
//! 目录一项 24 字节：`name_off u32`、`times_off u32`、`idx_off u32`、`cnt u16`、`types_off u32`、
//! `types_cnt u8`、`pre_type u8`（第一条跳变之前的类型）、`rule_off u32`（指向空串 = 没有规则）。
//! 段偏移都是整张表里的绝对偏移。时区按名字的字节序严格升序，查名字走二分。跳变、类型下标与
//! 类型三个段是全表共用的池，规则相同的时区共用同一段（别名只多一项目录与一个名字）。整张表
//! 的字节数是 [`PAGE`] 的整倍数，尾部的零是页填充。
//!
//! 读面在 [`Tzdb::parse`] 里把全部界检做完——越界的段、交错重叠的偏移、不升序的名字与跳变时刻、
//! 越界的类型下标、解析不了的规则串，一律拒；过了这一关之后每一次查询都不再失败。读在字节上
//! 就地做，不借对齐，零 unsafe、零分配、零 IO、零依赖。
//!
//! ## 怎么用
//!
//! ```
//! let db = berry_tzdb::Tzdb::baked().unwrap();
//! let shanghai = db.zone(b"Asia/Shanghai").expect("zone in table");
//! // 2026-01-15T00:00:00Z：东八区，没有夏令时。
//! assert_eq!(shanghai.offset_at(1_768_435_200).utoff, 8 * 3600);
//! let new_york = db.zone(b"America/New_York").unwrap();
//! // 2026-03-08T07:00:00Z 恰是拨快的时刻：已经是夏令时（UTC-4）；前一秒还是 UTC-5。
//! let (before, after) = (1_772_953_199, 1_772_953_200);
//! assert_eq!(new_york.offset_at(before).utoff, -5 * 3600);
//! assert_eq!(new_york.offset_at(after).utoff, -4 * 3600);
//! ```
//!
//! ## 出表
//!
//! 构建器在特性 `bake` 后面（[`bake`]）：`cargo run -p berry-tzdb --features bake --bin tzdb-bake --
//! user/berry-tzdb/tzdata-2026f.tar user/berry-tzdb/tables/tzdb.bin`。数据源是入库的快照
//! `tzdata-2026f.tar`（`tools/snap-tzdb.py` 从一份 IANA 时区数据定格：全部 TZif 文件加
//! `+VERSION`、`iso3166.tab`、`zone.tab`），不读宿主的系统数据。生成物随源入册；漂移守卫在
//! `tests/bake.rs`：快照重烘一遍，与入库的 `tables/tzdb.bin` 逐字节相同。IANA 向量门也在
//! 那里：`tests/fixtures/vectors.txt` 由 `tests/gen_vectors.py` 用 Python 标准库的 `zoneinfo`
//! 读同一份快照算出，恰好 500 组（快照的 sha256 记在它的头注里）。
//!
//! ## 形态
//!
//! 「解析器即产品」家族（berry-aiproto 同款）：客机那一侧 `no_std`，`forbid(unsafe_code)`。
//! host 测试经 justfile `test-host` 显式行跑：不开特性跑读面，开 `bake` 再跑构建器、向量门与
//! 漂移守卫；另 `cargo check --target aarch64-unknown-none` 钉客机那一侧编得过。

// 客机那一侧（不开 bake、不是测试）是 no_std；开 bake 或跑测试时放开 std——构建器与测试挂具要用。
#![cfg_attr(not(any(test, feature = "bake")), no_std)]
#![forbid(unsafe_code)]

#[cfg(feature = "bake")]
pub mod bake;

mod civil;
mod locate;
mod rule;

/// 表的页粒度：整张表的字节数是它的整倍数。
pub const PAGE: usize = 4096;

/// 目录里一项的定长（字节）。
pub const ZONE_ENTRY: usize = 24;
/// 类型段里一项的定长（字节）。
pub const TYPE_ENTRY: usize = 6;
/// 跳变时刻段里一条的定长（字节）：i64。
pub const TIME_ENTRY: usize = 8;

/// 时区数的帽（解析期拒绝更大的目录，查询期的循环以它为界）。
pub const ZONES_MAX: usize = 4096;
/// 全表跳变总数的帽。
pub const TRANSITIONS_MAX: usize = 1 << 20;

const MAGIC: [u8; 4] = *b"BTZD";
const VERSION: u16 = 1;
const HEADER: usize = 64;
const NO_VERSION: u32 = u32::MAX;

/// 一次查询的结论：相对 UTC 的偏移（秒，东正西负）与是否夏令时。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offset {
    pub utoff: i32,
    pub isdst: bool,
}

/// 表解析不了。哪一种都是整张表拒收——没有「将就着读」的形态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// 魔数不是 `BTZD`。
    BadMagic,
    /// 版本号不是 1，或旗标不是 0。
    BadVersion,
    /// 长度不是 [`PAGE`] 的整倍数，或短于头部。
    BadLength,
    /// 头部或目录里的段界不合法：越界、越过 `used_len`、目录不在头部之后、段的长度不是项长的
    /// 整倍数、超出时区数或跳变数的帽。
    BadLayout,
    /// 时区项不合法：名字空、名字不按字节序严格升序、段不在自己的池里、没有类型、首前类型或
    /// 跳变的类型下标越界、跳变时刻不升序。
    BadZone,
    /// 规则串解析不了。
    BadRule,
}

#[inline]
fn rd_u16(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([d[o], d[o + 1]])
}

#[inline]
fn rd_u32(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}

#[inline]
fn rd_i32(d: &[u8], o: usize) -> i32 {
    rd_u32(d, o) as i32
}

#[inline]
fn rd_i64(d: &[u8], o: usize) -> i64 {
    i64::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3], d[o + 4], d[o + 5], d[o + 6], d[o + 7]])
}

/// 字符串段里从 `off` 起到第一个 NUL 的那一段；越界或没有 NUL 得 `None`。
fn cstr<'a>(strs: &'a [u8], off: usize) -> Option<&'a [u8]> {
    let rest = strs.get(off..)?;
    let end = rest.iter().position(|&b| b == 0)?;
    Some(&rest[..end])
}

/// 一个段：它在整张表里的起点与内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Section<'a> {
    start: usize,
    data: &'a [u8],
}

impl<'a> Section<'a> {
    /// 段内 `[off, off + len)` 这一段；任何一端出了本段就得 `None`。
    fn sub(&self, off: usize, len: usize) -> Option<&'a [u8]> {
        let rel = off.checked_sub(self.start)?;
        let end = rel.checked_add(len)?;
        if end > self.data.len() {
            return None;
        }
        Some(&self.data[rel..end])
    }
}

/// 目录一项的原样读数（未验）。
#[derive(Clone, Copy)]
struct Entry {
    name_off: usize,
    times_off: usize,
    idx_off: usize,
    cnt: usize,
    types_off: usize,
    types_cnt: usize,
    pre_type: u8,
    rule_off: usize,
}

fn entry_at(dir: &[u8], i: usize) -> Entry {
    let e = &dir[i * ZONE_ENTRY..];
    Entry {
        name_off: rd_u32(e, 0) as usize,
        times_off: rd_u32(e, 4) as usize,
        idx_off: rd_u32(e, 8) as usize,
        cnt: rd_u16(e, 12) as usize,
        types_off: rd_u32(e, 14) as usize,
        types_cnt: e[18] as usize,
        pre_type: e[19],
        rule_off: rd_u32(e, 20) as usize,
    }
}

/// 一张烘好的时区规则表。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tzdb<'a> {
    dir: &'a [u8],
    times: Section<'a>,
    idxs: Section<'a>,
    types: Section<'a>,
    strs: Section<'a>,
    version: Option<&'a [u8]>,
    /// 页填充之前与整张表的字节数。
    used: usize,
    total: usize,
}

impl<'a> Tzdb<'a> {
    /// 解析一张表：全部界检在这里做完。
    pub fn parse(data: &'a [u8]) -> Result<Tzdb<'a>, Error> {
        if data.len() < HEADER || data.len() % PAGE != 0 {
            return Err(Error::BadLength);
        }
        if data[..4] != MAGIC {
            return Err(Error::BadMagic);
        }
        if rd_u16(data, 4) != VERSION {
            return Err(Error::BadVersion);
        }
        if rd_u16(data, 6) != 0 {
            return Err(Error::BadVersion);
        }
        let zone_count = rd_u32(data, 8) as usize;
        let used = rd_u32(data, 48) as usize;
        if zone_count > ZONES_MAX || used > data.len() || used < HEADER {
            return Err(Error::BadLayout);
        }
        let section = |off: u32, len: u32| -> Result<Section<'a>, Error> {
            let (off, len) = (off as usize, len as usize);
            if off < HEADER || off > used || len > used - off {
                return Err(Error::BadLayout);
            }
            Ok(Section { start: off, data: &data[off..off + len] })
        };
        if rd_u32(data, 12) as usize != HEADER {
            return Err(Error::BadLayout);
        }
        let dir = section(rd_u32(data, 12), (zone_count * ZONE_ENTRY) as u32)?.data;
        let times = section(rd_u32(data, 16), rd_u32(data, 20))?;
        let idxs = section(rd_u32(data, 24), rd_u32(data, 28))?;
        let types = section(rd_u32(data, 32), rd_u32(data, 36))?;
        let strs = section(rd_u32(data, 40), rd_u32(data, 44))?;
        if times.data.len() % TIME_ENTRY != 0 || times.data.len() / TIME_ENTRY > TRANSITIONS_MAX {
            return Err(Error::BadLayout);
        }
        if types.data.len() % TYPE_ENTRY != 0 {
            return Err(Error::BadLayout);
        }
        let version = match rd_u32(data, 52) {
            NO_VERSION => None,
            off => {
                let v = cstr(strs.data, off as usize).filter(|v| !v.is_empty()).ok_or(Error::BadLayout)?;
                Some(v)
            }
        };
        let db = Tzdb { dir, times, idxs, types, strs, version, used, total: data.len() };
        db.validate()?;
        Ok(db)
    }

    /// 逐项验目录：名字、各段落在自己的池里、类型下标、跳变时刻的升序、规则串。
    fn validate(&self) -> Result<(), Error> {
        let mut prev: Option<&[u8]> = None;
        for i in 0..self.zone_count() {
            let e = entry_at(self.dir, i);
            let name = cstr(self.strs.data, e.name_off).filter(|n| !n.is_empty()).ok_or(Error::BadZone)?;
            if prev.map_or(false, |p| name <= p) {
                return Err(Error::BadZone);
            }
            prev = Some(name);
            let times = self.times.sub(e.times_off, e.cnt * TIME_ENTRY).ok_or(Error::BadZone)?;
            let idxs = self.idxs.sub(e.idx_off, e.cnt).ok_or(Error::BadZone)?;
            if e.types_cnt == 0 {
                return Err(Error::BadZone);
            }
            self.types.sub(e.types_off, e.types_cnt * TYPE_ENTRY).ok_or(Error::BadZone)?;
            if e.pre_type as usize >= e.types_cnt {
                return Err(Error::BadZone);
            }
            let mut last: Option<i64> = None;
            for k in 0..e.cnt {
                if idxs[k] as usize >= e.types_cnt {
                    return Err(Error::BadZone);
                }
                let at = rd_i64(times, k * TIME_ENTRY);
                if last.map_or(false, |l| at < l) {
                    return Err(Error::BadZone);
                }
                last = Some(at);
            }
            let r = cstr(self.strs.data, e.rule_off).ok_or(Error::BadZone)?;
            if !r.is_empty() && rule::parse(r).is_err() {
                return Err(Error::BadRule);
            }
        }
        Ok(())
    }

    /// 随 crate 入库的那张表（`tables/tzdb.bin`）。
    pub fn baked() -> Result<Tzdb<'static>, Error> {
        Tzdb::parse(include_bytes!("../tables/tzdb.bin"))
    }

    /// 表里的时区数。
    pub fn zone_count(&self) -> usize {
        self.dir.len() / ZONE_ENTRY
    }

    /// 页填充之前的字节数（头部 `used_len`）。
    pub fn used_bytes(&self) -> usize {
        self.used
    }

    /// 整张表的字节数（含页填充，是 [`PAGE`] 的整倍数）。
    pub fn table_bytes(&self) -> usize {
        self.total
    }

    /// 烘表用的 tzdata 版本（如 `2026f`）；表里没记就是 `None`。
    pub fn version(&self) -> Option<&'a [u8]> {
        self.version
    }

    fn zone_name(&self, i: usize) -> &'a [u8] {
        cstr(self.strs.data, entry_at(self.dir, i).name_off).unwrap_or(&[])
    }

    /// 按名字取时区（IANA 名，如 `Asia/Shanghai`）。
    pub fn zone(&self, name: &[u8]) -> Option<ZoneRef<'a>> {
        let (mut lo, mut hi) = (0usize, self.zone_count());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.zone_name(mid).cmp(name) {
                core::cmp::Ordering::Less => lo = mid + 1,
                core::cmp::Ordering::Greater => hi = mid,
                core::cmp::Ordering::Equal => return self.zone_at(mid),
            }
        }
        None
    }

    /// 按目录下标取时区（名字的字节序）。
    pub fn zone_at(&self, i: usize) -> Option<ZoneRef<'a>> {
        if i >= self.zone_count() {
            return None;
        }
        let e = entry_at(self.dir, i);
        Some(ZoneRef {
            name: self.zone_name(i),
            times: self.times.sub(e.times_off, e.cnt * TIME_ENTRY).unwrap_or(&[]),
            idxs: self.idxs.sub(e.idx_off, e.cnt).unwrap_or(&[]),
            types: self.types.sub(e.types_off, e.types_cnt * TYPE_ENTRY).unwrap_or(&[]),
            pre_type: e.pre_type,
            rule: cstr(self.strs.data, e.rule_off).unwrap_or(&[]),
        })
    }

    /// 全部时区，按名字的字节序。
    pub fn zones(&self) -> impl Iterator<Item = ZoneRef<'a>> + 'a {
        let this = *self;
        (0..self.zone_count()).map(move |i| this.zone_at(i).unwrap_or(ZoneRef::EMPTY))
    }
}

/// 表里的一个时区。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoneRef<'a> {
    name: &'a [u8],
    times: &'a [u8],
    idxs: &'a [u8],
    types: &'a [u8],
    pre_type: u8,
    rule: &'a [u8],
}

impl ZoneRef<'static> {
    const EMPTY: ZoneRef<'static> = ZoneRef {
        name: &[],
        times: &[],
        idxs: &[],
        types: &[],
        pre_type: 0,
        rule: &[],
    };
}

impl<'a> ZoneRef<'a> {
    /// IANA 名。
    pub fn name(&self) -> &'a [u8] {
        self.name
    }

    /// 跳变条数。
    pub fn transitions(&self) -> usize {
        self.times.len() / TIME_ENTRY
    }

    /// 末次跳变之后的规则串；空串 = 没有（停在最后一条跳变上）。
    pub fn rule(&self) -> &'a [u8] {
        self.rule
    }

    /// 第一条跳变之前的偏移。
    pub fn offset_before_first(&self) -> Offset {
        self.type_at(self.pre_type as usize)
    }

    /// 第 `i` 条跳变：发生的 UTC 时刻（距 1970-01-01T00:00:00Z 的秒）与它之后的偏移。
    pub fn transition(&self, i: usize) -> Option<(i64, Offset)> {
        if i >= self.transitions() {
            return None;
        }
        Some((rd_i64(self.times, i * TIME_ENTRY), self.type_at(self.idxs[i] as usize)))
    }

    /// `unix` 这一刻（距 1970-01-01T00:00:00Z 的秒）的偏移。
    pub fn offset_at(&self, unix: i64) -> Offset {
        let n = self.transitions();
        let slot = locate::slot(self.times, unix);
        if slot < n {
            let ty = if slot == 0 { self.pre_type } else { self.idxs[slot - 1] };
            return self.type_at(ty as usize);
        }
        // 跳变全部走完：有规则串按规则推，没有就停在最后一条跳变上。
        if !self.rule.is_empty() {
            if let Ok(r) = rule::parse(self.rule) {
                return rule::offset_at(&r, unix);
            }
        }
        if n > 0 {
            self.type_at(self.idxs[n - 1] as usize)
        } else {
            self.type_at(self.pre_type as usize)
        }
    }

    fn type_at(&self, i: usize) -> Offset {
        let t = &self.types[i * TYPE_ENTRY..];
        Offset { utoff: rd_i32(t, 0), isdst: t[4] != 0 }
    }
}

/// 读面在 `n` 条跳变的表里定位到槽 `slot`（「不晚于所问时刻」的跳变条数，0..=n）做的比较
/// 次数——量具面，与读面的二分是同一个循环（隐式的表：第 i 项的时刻就是 i）。读面的时延不在
/// 宿主测试里计时，以这条上界钉板：不超过「跳变数以 2 为底的对数加一」。
pub fn search_comparisons(n: usize, slot: usize) -> usize {
    let (mut lo, mut hi) = (0usize, n);
    let mut cmp = 0usize;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        cmp += 1;
        if mid < slot {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    cmp
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floor_log2(n: usize) -> u32 {
        usize::BITS - 1 - n.leading_zeros()
    }

    /// 量具面与真二分同一个循环：比较次数对每个 n 与每个槽都不超过 floor(log2 n) + 1；空表零次。
    #[test]
    fn search_cost_is_logarithmic() {
        assert_eq!(search_comparisons(0, 0), 0);
        assert_eq!(search_comparisons(1, 0), 1);
        assert_eq!(search_comparisons(1, 1), 1);
        let mut worst = 0usize;
        for n in 1..=1024usize {
            for slot in 0..=n {
                let cmp = search_comparisons(n, slot);
                assert!(cmp as u32 <= floor_log2(n) + 1, "n={n} slot={slot} cmp={cmp}");
                worst = worst.max(cmp);
            }
        }
        assert_eq!(worst, 11, "n = 1024 takes floor(log2 1024) + 1 comparisons at the worst slot");
        // 恰是 2 的幂的几张大表：每个槽都验。
        for n in [4096usize, 65536] {
            for slot in 0..=n {
                assert!(search_comparisons(n, slot) as u32 <= floor_log2(n) + 1, "n={n} slot={slot}");
            }
        }
    }

    /// 头部读数与字符串段的小件各自的行为。
    #[test]
    fn cstr_reads_to_nul() {
        let s = b"ab\0cd\0";
        assert_eq!(cstr(s, 0), Some(&b"ab"[..]));
        assert_eq!(cstr(s, 3), Some(&b"cd"[..]));
        assert_eq!(cstr(s, 2), Some(&b""[..]));
        assert_eq!(cstr(s, 5), Some(&b""[..]));
        assert_eq!(cstr(s, 6), None);
        assert_eq!(cstr(b"abc", 0), None);
    }

    /// 空表、短表、坏魔数、坏版本、非整页一律拒，且不 panic。
    #[test]
    fn parse_rejects_broken_headers() {
        assert_eq!(Tzdb::parse(&[]).err(), Some(Error::BadLength));
        assert_eq!(Tzdb::parse(&[0u8; 63]).err(), Some(Error::BadLength));
        assert_eq!(Tzdb::parse(&[0u8; PAGE]).err(), Some(Error::BadMagic));
        let mut bad = vec![0u8; PAGE];
        bad[..4].copy_from_slice(b"BTZD");
        bad[4] = 2;
        assert_eq!(Tzdb::parse(&bad).err(), Some(Error::BadVersion));
        bad[4] = 1;
        bad[6] = 1;
        assert_eq!(Tzdb::parse(&bad).err(), Some(Error::BadVersion));
        bad[6] = 0;
        // used_len 越过表尾。
        bad[48..52].copy_from_slice(&(PAGE as u32 + 1).to_le_bytes());
        assert_eq!(Tzdb::parse(&bad).err(), Some(Error::BadLayout));
    }
}
