//! berry-repro-diff——releng §2.1「确定性可复现构建验证流水线」的位对位比对核
//! （`.agents/plans/releng/design.md` 流程图里「diffoscope 位对位哈希比对」那个判点）。
//!
//! 两个纯函数：[`compare_bytes`] 逐字节比对两个产物，[`manifest::compare_manifests`] 对拍
//! 两份 `tools/mkimage` 产出的 `manifest.txt` v1。纯 std、零外部依赖、零 unsafe；输出确定——
//! 不读时钟、不读环境、不设放行阈值：两侧字节全等就是相等，否则报告差在哪。
//!
//! 报告不另算哈希：仓内 `sha256_hex` 已有 `tools/mkimage`、`tools/mkapp` 两份，这里不添
//! 第三份；两侧字节全等是 SHA-256 相等的充分条件。
//!
//! 同节第二条的出口在 [`cli`]：[`parse_args`] 读参数、[`judge`] 判两侧的内容——相等退 0、不等退 1 并带报告；
//! 报告另有 JSON 写法（[`ByteReport::to_json`]、[`manifest::ManifestReport::to_json`]）。读文件、印字、退出去只在
//! bin（`src/main.rs`），lib 保持纯函数。
//!
//! 独立小工作区（`tools/sbom` 同形），host 测试经 justfile test-host 显式行跑。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod cli;
pub mod json;
pub mod manifest;

pub use cli::{judge, parse_args, Exit, Options, Verdict, USAGE};

use std::fmt;

/// 差异区间表最多列几段。段数再多也只留头几段，总段数另计。
pub const RANGE_CAP: usize = 64;

/// 逐字节比对时一次比几个字节：整组相同就整组跳过。
const WORD: usize = 8;

/// 一段相邻的差异字节：半开区间 `[start, end)`，按字节偏移计。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Range {
    /// 头一个差异字节的偏移。
    pub start: usize,
    /// 末一个差异字节的下一个偏移。
    pub end: usize,
}

impl Range {
    /// 这一段有几个字节。
    pub fn len(&self) -> usize {
        self.end - self.start
    }
}

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#010x}-{:#010x}", self.start, self.end)
    }
}

/// [`compare_bytes`] 的报告。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ByteReport {
    /// 甲侧的字节数。
    pub len_a: usize,
    /// 乙侧的字节数。
    pub len_b: usize,
    /// 差异字节总数：位置相同而字节不同的，加上只有一侧有的。
    pub differing: u64,
    /// 差异区间一共几段——区间表封顶之前的总数。
    pub range_count: u64,
    /// 首差偏移；全等是 `None`。
    pub first_diff: Option<usize>,
    /// 差异区间表：相邻的差异字节并成一段，至多 [`RANGE_CAP`] 段。
    pub ranges: Vec<Range>,
}

impl ByteReport {
    /// 两侧字节全等。
    pub fn equal(&self) -> bool {
        self.differing == 0
    }

    /// 区间表被截断过：还有段没列出来。
    pub fn ranges_truncated(&self) -> bool {
        self.range_count > self.ranges.len() as u64
    }

    /// 报告的 JSON：一个对象，键的次序固定、没有多余的空白。首差没有是 `null`；区间表里只有列出来的那几段。
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"equal\":");
        json::boolean(&mut out, self.equal());
        out.push_str(",\"len_a\":");
        json::number(&mut out, self.len_a as u64);
        out.push_str(",\"len_b\":");
        json::number(&mut out, self.len_b as u64);
        out.push_str(",\"differing\":");
        json::number(&mut out, self.differing);
        out.push_str(",\"first_diff\":");
        json::opt_number(&mut out, self.first_diff.map(|i| i as u64));
        out.push_str(",\"ranges_total\":");
        json::number(&mut out, self.range_count);
        out.push_str(",\"ranges_truncated\":");
        json::boolean(&mut out, self.ranges_truncated());
        out.push_str(",\"ranges\":[");
        for (i, r) in self.ranges.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"start\":");
            json::number(&mut out, r.start as u64);
            out.push_str(",\"end\":");
            json::number(&mut out, r.end as u64);
            out.push('}');
        }
        out.push_str("]}");
        out
    }
}

impl fmt::Display for ByteReport {
    /// 确定性的文本：每行一个 `键=值`，区间一段一行。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "bytes: {}", if self.equal() { "EQUAL" } else { "DIFFER" })?;
        write!(f, "len_a={} len_b={} differing={}", self.len_a, self.len_b, self.differing)?;
        if self.equal() {
            return Ok(());
        }
        writeln!(f)?;
        writeln!(
            f,
            "first_diff={}",
            self.first_diff.map(|i| format!("{i:#010x}")).unwrap_or_else(|| "none".to_string())
        )?;
        writeln!(f, "ranges={} listed={} truncated={}", self.range_count, self.ranges.len(), self.ranges_truncated())?;
        for r in &self.ranges {
            writeln!(f, "{r} ({})", r.len())?;
        }
        Ok(())
    }
}

/// 逐字节比对 `a` 与 `b`。位置相同而字节不同的算差异，只有一侧有的字节每一个都算差异；
/// 相邻的差异字节并成一段区间，区间表至多列 [`RANGE_CAP`] 段。
pub fn compare_bytes(a: &[u8], b: &[u8]) -> ByteReport {
    let mut report = ByteReport {
        len_a: a.len(),
        len_b: b.len(),
        differing: 0,
        range_count: 0,
        first_diff: None,
        ranges: Vec::new(),
    };
    let short = a.len().min(b.len());
    let long = a.len().max(b.len());
    let mut run: Option<Range> = None;
    let mut i = 0;
    while i < short {
        if i + WORD <= short && word(a, i) == word(b, i) {
            close(&mut report, &mut run);
            i += WORD;
        } else {
            if a[i] == b[i] {
                close(&mut report, &mut run);
            } else {
                mark(&mut report, &mut run, i);
            }
            i += 1;
        }
    }
    // 只有一侧有的尾巴：每一个字节都算差异，自成一段（或者接上前一段）
    if short < long {
        report.differing += (long - short) as u64;
        if report.first_diff.is_none() {
            report.first_diff = Some(short);
        }
        match &mut run {
            Some(r) => r.end = long,
            None => run = Some(Range { start: short, end: long }),
        }
    }
    close(&mut report, &mut run);
    report
}

/// 自 `at` 起取八个字节当一个整数比。
fn word(buf: &[u8], at: usize) -> u64 {
    let mut w = [0u8; WORD];
    w.copy_from_slice(&buf[at..at + WORD]);
    u64::from_ne_bytes(w)
}

/// 记一个差异字节：接上当前这一段，或者开一段新的。
fn mark(report: &mut ByteReport, run: &mut Option<Range>, i: usize) {
    if report.first_diff.is_none() {
        report.first_diff = Some(i);
    }
    report.differing += 1;
    match run {
        Some(r) => r.end = i + 1,
        None => *run = Some(Range { start: i, end: i + 1 }),
    }
}

/// 当前这一段到此为止：记进总段数，区间表没满就留一份。
fn close(report: &mut ByteReport, run: &mut Option<Range>) {
    if let Some(r) = run.take() {
        report.range_count += 1;
        if report.ranges.len() < RANGE_CAP {
            report.ranges.push(r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;
    use std::string::String;
    use std::vec;
    use std::vec::Vec;

    fn range(start: usize, end: usize) -> Range {
        Range { start, end }
    }

    fn differ(a: &[u8], b: &[u8]) -> (u64, Option<usize>, Vec<Range>) {
        let r = compare_bytes(a, b);
        (r.differing, r.first_diff, r.ranges)
    }

    fn text(r: &ByteReport) -> String {
        format!("{r}")
    }

    #[test]
    fn equal_bytes_report_no_difference() {
        for (a, b) in [
            (&b""[..], &b""[..]),
            (&b"a"[..], &b"a"[..]),
            (&b"hello world"[..], &b"hello world"[..]),
            (&b"01234567"[..], &b"01234567"[..]),
            (&b"0123456789"[..], &b"0123456789"[..]),
            (&vec![0u8; 1000][..], &vec![0u8; 1000][..]),
            (&vec![0xffu8; 4096][..], &vec![0xffu8; 4096][..]),
        ] {
            let r = compare_bytes(a, b);
            assert!(r.equal(), "{a:?}");
            assert_eq!((r.len_a, r.len_b, r.differing, r.first_diff, r.range_count, r.ranges.len()), (a.len(), b.len(), 0, None, 0, 0));
            assert!(!r.ranges_truncated());
            assert_eq!(text(&r), format!("bytes: EQUAL\nlen_a={} len_b={} differing=0", a.len(), b.len()));
        }
    }

    #[test]
    fn a_length_mismatch_counts_every_extra_byte() {
        let r = compare_bytes(b"", b"abc");
        assert_eq!((r.len_a, r.len_b, r.differing, r.first_diff, r.range_count), (0, 3, 3, Some(0), 1));
        assert_eq!(r.ranges, vec![range(0, 3)]);
        let r = compare_bytes(b"abc", b"");
        assert_eq!((r.len_a, r.len_b, r.differing, r.first_diff), (3, 0, 3, Some(0)));
        assert_eq!(r.ranges, vec![range(0, 3)]);
        // 共有的前缀相同、乙侧多出一截
        let r = compare_bytes(b"abcdef", b"abcdefghi");
        assert_eq!((r.differing, r.first_diff, r.range_count), (3, Some(6), 1));
        assert_eq!(r.ranges, vec![range(6, 9)]);
        // 共有的部分本就有差、中间隔着相同的字节：尾巴自成一段
        let r = compare_bytes(b"axcdef", b"abcdefghi");
        assert_eq!((r.differing, r.first_diff, r.range_count), (4, Some(1), 2));
        assert_eq!(r.ranges, vec![range(1, 2), range(6, 9)]);
        // 最后一个共有的字节就不同：尾巴接在同一段里
        let r = compare_bytes(b"abcdef", b"abcdeXghi");
        assert_eq!((r.differing, r.first_diff, r.range_count), (4, Some(5), 1));
        assert_eq!(r.ranges, vec![range(5, 9)]);
        // 末尾多出的那截很长：也只算一段
        let long = vec![7u8; 5000];
        let r = compare_bytes(&long[..3000], &long);
        assert_eq!((r.differing, r.first_diff, r.range_count), (2000, Some(3000), 1));
        assert_eq!(r.ranges, vec![range(3000, 5000)]);
        assert!(!r.equal());
    }

    #[test]
    fn a_single_flipped_byte_is_one_range_wherever_it_lands() {
        let base: Vec<u8> = (0..40u8).collect();
        // 每一个位置单独翻一位：差异恰好一个字节、一段区间，首差就是它——八个字节一组的边界（8、16、24、32）前后都对
        for i in 0..base.len() {
            for bit in [1u8, 0x80] {
                let mut other = base.clone();
                other[i] ^= bit;
                let r = compare_bytes(&base, &other);
                assert_eq!((r.differing, r.first_diff, r.range_count), (1, Some(i), 1), "下标 {i} 翻 {bit:#x}");
                assert_eq!(r.ranges, vec![range(i, i + 1)]);
            }
        }
        let r = compare_bytes(b"hello world", b"hellp world");
        assert_eq!((r.differing, r.first_diff), (1, Some(4)));
        assert_eq!(r.ranges, vec![range(4, 5)]);
        assert_eq!(range(4, 5).len(), 1);
        assert_eq!(r.ranges[0].to_string(), "0x00000004-0x00000005");
        assert_eq!(
            text(&r),
            "bytes: DIFFER\nlen_a=11 len_b=11 differing=1\nfirst_diff=0x00000004\nranges=1 listed=1 truncated=false\n0x00000004-0x00000005 (1)\n"
        );
    }

    #[test]
    fn adjacent_differences_merge_into_one_range() {
        // 四个字节全不同：一段
        assert_eq!(differ(b"aaaa", b"bbbb"), (4, Some(0), vec![range(0, 4)]));
        assert_eq!(differ(b"xxxxaaaa", b"xxxxbbbb"), (4, Some(4), vec![range(4, 8)]));
        // 中间隔着相同的字节就断开
        let (mut a, mut b) = (vec![0u8; 16], vec![0u8; 16]);
        for i in [2, 3, 4, 5, 9, 10] {
            b[i] = 1;
        }
        assert_eq!(differ(&a, &b), (6, Some(2), vec![range(2, 6), range(9, 11)]));
        // 首尾各一段
        a[0] = 9;
        a[15] = 9;
        b[0] = 1;
        b[15] = 1;
        let r = compare_bytes(&a, &b);
        assert_eq!(r.ranges, vec![range(0, 1), range(2, 6), range(9, 11), range(15, 16)]);
        assert_eq!((r.differing, r.first_diff, r.range_count), (8, Some(0), 4));
        assert!(!r.ranges_truncated());
    }

    #[test]
    fn the_range_table_is_capped_but_the_count_is_not() {
        // 隔一个字节差一个：300 个字节里有 150 段
        let a = vec![0u8; 300];
        let b: Vec<u8> = (0..300).map(|i| if i % 2 == 1 { 1 } else { 0 }).collect();
        let r = compare_bytes(&a, &b);
        assert_eq!((r.differing, r.first_diff), (150, Some(1)));
        assert_eq!(r.range_count, 150);
        assert_eq!(r.ranges.len(), RANGE_CAP);
        assert!(r.ranges_truncated());
        assert_eq!(r.ranges[0], range(1, 2));
        assert_eq!(r.ranges[RANGE_CAP - 1], range(2 * RANGE_CAP - 1, 2 * RANGE_CAP));
        // 恰好到帽：不截断
        let b: Vec<u8> = (0..2 * RANGE_CAP).map(|i| if i % 2 == 1 { 1 } else { 0 }).collect();
        let r = compare_bytes(&a[..2 * RANGE_CAP], &b);
        assert_eq!((r.range_count, r.ranges.len()), (RANGE_CAP as u64, RANGE_CAP));
        assert!(!r.ranges_truncated());
        assert!(text(&r).contains("ranges=64 listed=64 truncated=false\n"));
        // 截断的那一份：总数照报，表里只有帽内那几段
        let b: Vec<u8> = (0..300).map(|i| if i % 2 == 1 { 1 } else { 0 }).collect();
        let t = text(&compare_bytes(&a, &b));
        assert!(t.contains("ranges=150 listed=64 truncated=true\n"));
        assert_eq!(t.lines().count(), 4 + RANGE_CAP);
    }

    #[test]
    fn the_report_does_not_depend_on_which_side_is_which() {
        let (a, b) = (b"the quick brown fox".to_vec(), b"the quick green fox".to_vec());
        let (x, y) = (compare_bytes(&a, &b), compare_bytes(&b, &a));
        assert_eq!((x.differing, x.first_diff, &x.ranges), (y.differing, y.first_diff, &y.ranges));
        assert_eq!((x.len_a, x.len_b), (y.len_b, y.len_a));
        assert_eq!(x.equal(), y.equal());
    }
}
