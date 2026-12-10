//! `manifest.txt` v1 的对拍：`tools/mkimage` 的 `build_manifest` 产出的侧产物。
//!
//! 格式（2026-11-10 冻结，逐字节）：头行 `berryos-manifest v1 format_frozen=<日> entries=NN`；
//! 条目行 `item path=<24 宽，左对齐补空格> sha256=<64 位小写十六进制> size=<12 位零垫>
//! rollback_index=<20 位零垫> platform_revision=<10 位零垫>`；尾行 `key_hash=none` 或
//! `key_hash=<64 位十六进制>`；行序是 FAT 路径字节序。
//!
//! 对拍的办法：条目按路径配对——顺序错开也不会配错；报哈希不等、大小不等与单侧缺席；头行与尾行
//! 各自整行比；配对得上的条目在两侧的相对次序也要求相同（次序是冻结格式的一部分）。读不出条目的
//! `item` 行、夹在中间的别的行、同一侧重复的路径都计数，都是不相等。

use crate::json;
use std::fmt;
use std::str;

/// 条目行的开头。
pub const ITEM_PREFIX: &[u8] = b"item path=";

/// 尾行的开头。
pub const TRAILER_PREFIX: &[u8] = b"key_hash=";

/// 从一行条目里读出来的字段，借用原文本。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item<'a> {
    /// 路径，右边的补位空格去掉了。
    pub path: &'a str,
    /// 64 位小写十六进制。
    pub sha256: &'a str,
    /// 十进制数字（连补位的零一起）。
    pub size: &'a str,
    /// 第几行，从 1 数；[`parse_item`] 不填，由 [`compare_manifests`] 填。
    pub line: usize,
}

/// 读一行条目：`item path=<路径> sha256=<64 位小写十六进制> size=<十进制> …`。
/// 不是这个形返回 `None`——开头不对、路径是空的、哈希不是 64 位小写十六进制、大小不是数字、不是 UTF-8。
pub fn parse_item(line: &[u8]) -> Option<Item<'_>> {
    let rest = line.strip_prefix(ITEM_PREFIX)?;
    let k = rest.windows(8).position(|w| w == b" sha256=")?;
    let path = str::from_utf8(&rest[..k]).ok()?.trim_end();
    if path.is_empty() {
        return None;
    }
    let tail = str::from_utf8(&rest[k + 1..]).ok()?;
    let mut fields = tail.split(' ');
    let sha256 = fields.next()?.strip_prefix("sha256=")?;
    let size = fields.next()?.strip_prefix("size=")?;
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    if size.is_empty() || !size.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(Item { path, sha256, size, line: 0 })
}

/// 配对上了、却不一样的条目：甲乙两侧的值都列出来。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemDiff {
    /// 路径。
    pub path: String,
    /// 甲侧的哈希。
    pub sha256_a: String,
    /// 乙侧的哈希。
    pub sha256_b: String,
    /// 甲侧的大小。
    pub size_a: String,
    /// 乙侧的大小。
    pub size_b: String,
    /// 哈希与大小都相同、行里其余的字段不同（回滚序号、平台修订号之类）。
    pub rest_differs: bool,
}

/// [`compare_manifests`] 的报告。列出来的路径都按各自一侧的行序。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestReport {
    /// 甲侧的头行；一个行都没有是 `None`。
    pub header_a: Option<String>,
    /// 乙侧的头行。
    pub header_b: Option<String>,
    /// 甲侧的尾行；没有以 `key_hash=` 开头的尾行是 `None`。
    pub trailer_a: Option<String>,
    /// 乙侧的尾行。
    pub trailer_b: Option<String>,
    /// 两侧各读出几个条目（同一侧重复的路径只算头一个）。
    pub items_a: usize,
    /// 乙侧的条目数。
    pub items_b: usize,
    /// 两侧各有多少行 `item` 读不出来。
    pub malformed_a: usize,
    /// 乙侧读不出来的行数。
    pub malformed_b: usize,
    /// 两侧各有多少行夹在头尾之间、既不是条目也不是尾行。
    pub stray_a: usize,
    /// 乙侧的这种行数。
    pub stray_b: usize,
    /// 两侧各有多少行条目的路径在前面出现过。
    pub duplicate_a: usize,
    /// 乙侧的重复行数。
    pub duplicate_b: usize,
    /// 只在甲侧有的路径。
    pub only_a: Vec<String>,
    /// 只在乙侧有的路径。
    pub only_b: Vec<String>,
    /// 配对上了却不一样的条目。
    pub mismatch: Vec<ItemDiff>,
    /// 配对得上的条目里，两侧相对次序对不上的个数。
    pub reordered: usize,
    /// 甲侧有内容、末行却没有换行（冻结格式：末行有换行）。
    pub unterminated_a: bool,
    /// 乙侧的末行没有换行。
    pub unterminated_b: bool,
}

impl ManifestReport {
    /// 两份 manifest 逐项相同：头行、尾行、条目、次序都相同，末行都有换行，没有读不出的、夹生的、重复的行。
    pub fn equal(&self) -> bool {
        self.header_a == self.header_b
            && self.trailer_a == self.trailer_b
            && self.only_a.is_empty()
            && self.only_b.is_empty()
            && self.mismatch.is_empty()
            && self.reordered == 0
            && !self.unterminated_a
            && !self.unterminated_b
            && (self.malformed_a, self.malformed_b, self.stray_a, self.stray_b, self.duplicate_a, self.duplicate_b)
                == (0, 0, 0, 0, 0, 0)
    }
}

impl ManifestReport {
    /// 报告的 JSON：一个对象，键的次序固定、没有多余的空白。没有的头行、尾行是 `null`。
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"equal\":");
        json::boolean(&mut out, self.equal());
        for (key, value) in [
            ("header_a", self.header_a.as_deref()),
            ("header_b", self.header_b.as_deref()),
            ("trailer_a", self.trailer_a.as_deref()),
            ("trailer_b", self.trailer_b.as_deref()),
        ] {
            out.push_str(",\"");
            out.push_str(key);
            out.push_str("\":");
            json::opt_string(&mut out, value);
        }
        for (key, value) in [
            ("items_a", self.items_a),
            ("items_b", self.items_b),
            ("reordered", self.reordered),
            ("malformed_a", self.malformed_a),
            ("malformed_b", self.malformed_b),
            ("stray_a", self.stray_a),
            ("stray_b", self.stray_b),
            ("duplicate_a", self.duplicate_a),
            ("duplicate_b", self.duplicate_b),
        ] {
            out.push_str(",\"");
            out.push_str(key);
            out.push_str("\":");
            json::number(&mut out, value as u64);
        }
        for (key, list) in [("only_a", &self.only_a), ("only_b", &self.only_b)] {
            out.push_str(",\"");
            out.push_str(key);
            out.push_str("\":[");
            for (i, p) in list.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                json::string(&mut out, p);
            }
            out.push(']');
        }
        out.push_str(",\"mismatch\":[");
        for (i, d) in self.mismatch.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"path\":");
            json::string(&mut out, &d.path);
            for (key, value) in [("sha256_a", &d.sha256_a), ("sha256_b", &d.sha256_b), ("size_a", &d.size_a), ("size_b", &d.size_b)] {
                out.push_str(",\"");
                out.push_str(key);
                out.push_str("\":");
                json::string(&mut out, value);
            }
            out.push_str(",\"rest_differs\":");
            json::boolean(&mut out, d.rest_differs);
            out.push('}');
        }
        out.push(']');
        for (key, value) in [("unterminated_a", self.unterminated_a), ("unterminated_b", self.unterminated_b)] {
            out.push_str(",\"");
            out.push_str(key);
            out.push_str("\":");
            json::boolean(&mut out, value);
        }
        out.push('}');
        out
    }
}

/// 没有值时报告里写的占位。
const NONE: &str = "<none>";

impl fmt::Display for ManifestReport {
    /// 确定性的文本：每行一个 `键=值`，一个路径或一个条目一行。头行、尾行相同时不列原文。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "manifest: {}", if self.equal() { "EQUAL" } else { "DIFFER" })?;
        write!(f, "items_a={} items_b={}", self.items_a, self.items_b)?;
        if self.equal() {
            return Ok(());
        }
        writeln!(f)?;
        writeln!(f, "header_equal={} trailer_equal={}", self.header_a == self.header_b, self.trailer_a == self.trailer_b)?;
        writeln!(
            f,
            "malformed_a={} malformed_b={} stray_a={} stray_b={} duplicate_a={} duplicate_b={}",
            self.malformed_a, self.malformed_b, self.stray_a, self.stray_b, self.duplicate_a, self.duplicate_b
        )?;
        writeln!(
            f,
            "unterminated_a={} unterminated_b={}",
            self.unterminated_a, self.unterminated_b
        )?;
        writeln!(f, "reordered={}", self.reordered)?;
        writeln!(f, "only_a={}", self.only_a.len())?;
        for p in &self.only_a {
            writeln!(f, "path={p}")?;
        }
        writeln!(f, "only_b={}", self.only_b.len())?;
        for p in &self.only_b {
            writeln!(f, "path={p}")?;
        }
        writeln!(f, "mismatch={}", self.mismatch.len())?;
        for d in &self.mismatch {
            writeln!(
                f,
                "path={} sha256_a={} sha256_b={} size_a={} size_b={} rest_differs={}",
                d.path, d.sha256_a, d.sha256_b, d.size_a, d.size_b, d.rest_differs
            )?;
        }
        if self.header_a != self.header_b {
            writeln!(f, "header_a={}", self.header_a.as_deref().unwrap_or(NONE))?;
            writeln!(f, "header_b={}", self.header_b.as_deref().unwrap_or(NONE))?;
        }
        if self.trailer_a != self.trailer_b {
            writeln!(f, "trailer_a={}", self.trailer_a.as_deref().unwrap_or(NONE))?;
            writeln!(f, "trailer_b={}", self.trailer_b.as_deref().unwrap_or(NONE))?;
        }
        Ok(())
    }
}

/// 一侧读出来的样子。
#[derive(Default)]
struct Side<'a> {
    header: Option<&'a [u8]>,
    trailer: Option<&'a [u8]>,
    items: Vec<Item<'a>>,
    malformed: usize,
    stray: usize,
    duplicates: usize,
    unterminated: bool,
}

/// 按换行切行；末尾有换行不多出一个空行。
fn lines(text: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        match rest.iter().position(|&c| c == b'\n') {
            Some(i) => {
                out.push(&rest[..i]);
                rest = &rest[i + 1..];
            }
            None => {
                out.push(rest);
                break;
            }
        }
    }
    out
}

fn side(text: &[u8]) -> Side<'_> {
    let ls = lines(text);
    let trailer = match ls.len() {
        0 | 1 => None,
        n if ls[n - 1].starts_with(TRAILER_PREFIX) => Some(ls[n - 1]),
        _ => None,
    };
    let mut s = Side {
        header: ls.first().copied(),
        trailer,
        items: Vec::new(),
        malformed: 0,
        stray: 0,
        duplicates: 0,
        unterminated: !text.is_empty() && text.last() != Some(&b'\n'),
    };
    for (n, line) in ls.iter().enumerate().skip(1) {
        if s.trailer.is_some() && n + 1 == ls.len() {
            break;
        }
        if line.starts_with(ITEM_PREFIX) {
            match parse_item(line) {
                Some(mut item) => {
                    item.line = n + 1;
                    if s.items.iter().any(|x| x.path == item.path) {
                        s.duplicates += 1;
                    } else {
                        s.items.push(item);
                    }
                }
                None => s.malformed += 1,
            }
        } else {
            s.stray += 1;
        }
    }
    s
}

fn show(line: Option<&[u8]>) -> Option<String> {
    line.map(|l| String::from_utf8_lossy(l).into_owned())
}

/// 对拍两份 `manifest.txt` v1（`tools/mkimage` 的 `build_manifest` 产出的字节）。
pub fn compare_manifests(a: &[u8], b: &[u8]) -> ManifestReport {
    let (x, y) = (side(a), side(b));
    let mut report = ManifestReport {
        header_a: show(x.header),
        header_b: show(y.header),
        trailer_a: show(x.trailer),
        trailer_b: show(y.trailer),
        items_a: x.items.len(),
        items_b: y.items.len(),
        malformed_a: x.malformed,
        malformed_b: y.malformed,
        stray_a: x.stray,
        stray_b: y.stray,
        duplicate_a: x.duplicates,
        duplicate_b: y.duplicates,
        unterminated_a: x.unterminated,
        unterminated_b: y.unterminated,
        ..ManifestReport::default()
    };
    // 条目按路径配对：顺序错开也配不错
    let mut common_a: Vec<&str> = Vec::new();
    for item in &x.items {
        match y.items.iter().find(|o| o.path == item.path) {
            None => report.only_a.push(item.path.to_string()),
            Some(other) => {
                common_a.push(item.path);
                // 哈希与大小之外的字段（回滚序号、平台修订号、行尾的空白）不同
                let rest_differs = line_at(a, item.line) != line_at(b, other.line)
                    && after_size(line_at(a, item.line)) != after_size(line_at(b, other.line));
                if item.sha256 != other.sha256 || item.size != other.size || rest_differs {
                    report.mismatch.push(ItemDiff {
                        path: item.path.to_string(),
                        sha256_a: item.sha256.to_string(),
                        sha256_b: other.sha256.to_string(),
                        size_a: item.size.to_string(),
                        size_b: other.size.to_string(),
                        rest_differs,
                    });
                }
            }
        }
    }
    let mut common_b: Vec<&str> = Vec::new();
    for item in &y.items {
        if x.items.iter().any(|o| o.path == item.path) {
            common_b.push(item.path);
        } else {
            report.only_b.push(item.path.to_string());
        }
    }
    // 两串公共路径是同一个集合：逐位比，对不上的个数就是错位的条目数
    report.reordered = common_a.iter().zip(&common_b).filter(|(p, q)| p != q).count();
    report
}

/// 取第 `line` 行（从 1 数）；没有这一行是空的。
fn line_at(text: &[u8], line: usize) -> &[u8] {
    lines(text).get(line.wrapping_sub(1)).copied().unwrap_or(&[])
}

/// 一行条目里 `size=` 的数字之后的那截：回滚序号、平台修订号与行尾的空白都在这里。
fn after_size(line: &[u8]) -> &[u8] {
    let Some(at) = line.windows(6).position(|w| w == b" size=") else { return line };
    let digits = line[at + 6..].iter().take_while(|b| b.is_ascii_digit()).count();
    &line[at + 6 + digits..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;
    use std::string::String;
    use std::vec;
    use std::vec::Vec;

    const H1: &str = "f541874101876255b4baf3a739778d04cb9cba25ffa38b30bc1fb8b0701f2a45";
    const H2: &str = "785594f64f783cfaac356d9f75ba42d369e414e316ad1e8649b41090e6787526";
    const H3: &str = "6c150fd292a1c404285bddf840b1a77cd9d479555b4e50c3dd98030779de29ba";
    const H4: &str = "1e92fd98f113aba0a78e0830ca06e2775912370feab112dfc57bf3258b810595";
    const HEADER: &str = "berryos-manifest v1 format_frozen=2026-11-10 entries=04";
    const EFI_LINE: &[u8] =
        b"item path=/EFI/BOOT/BOOTAA64.EFI   sha256=f541874101876255b4baf3a739778d04cb9cba25ffa38b30bc1fb8b0701f2a45 size=000000003000 rollback_index=00000000000000000000 platform_revision=0000000001";

    /// 照 `tools/mkimage` 的 `build_manifest` 的冻结列宽拼一份。
    fn manifest(items: &[(&str, &str, usize)], entries: usize, key_hash: &str) -> String {
        let mut s = format!("berryos-manifest v1 format_frozen=2026-11-10 entries={entries:02}\n");
        for (p, sha, size) in items {
            s.push_str(&format!(
                "item path={p:<24} sha256={sha} size={size:012} rollback_index={:020} platform_revision={:010}\n",
                0, 1
            ));
        }
        s.push_str(&format!("key_hash={key_hash}\n"));
        s
    }

    /// 与 `tools/mkimage` 的 selftest 里 `manifest_v1_golden` 的黄金字节同一组条目与大小。
    fn entries() -> Vec<(&'static str, &'static str, usize)> {
        vec![
            ("/EFI/BOOT/BOOTAA64.EFI", H1, 3000),
            ("/HELLO.TXT", H2, 20),
            ("/INITRD.BIN", H3, 20),
            ("/KERNEL.ELF", H4, 5000),
        ]
    }

    fn golden() -> String {
        manifest(&entries(), 4, "none")
    }

    fn cmp(a: &str, b: &str) -> ManifestReport {
        compare_manifests(a.as_bytes(), b.as_bytes())
    }

    fn text(r: &ManifestReport) -> String {
        format!("{r}")
    }

    #[test]
    fn the_mkimage_golden_manifest_is_equal_to_itself() {
        let g = golden();
        // 拼法与 mkimage 的黄金字节同形：头行、第一条、尾行逐字对上
        assert!(g.starts_with(&format!("{HEADER}\n")));
        assert!(g[HEADER.len() + 1..].starts_with(std::str::from_utf8(EFI_LINE).unwrap()));
        assert!(g.ends_with("key_hash=none\n"));
        let r = cmp(&g, &g);
        assert!(r.equal());
        assert_eq!((r.items_a, r.items_b), (4, 4));
        assert_eq!((r.header_a.as_deref(), r.trailer_a.as_deref()), (Some(HEADER), Some("key_hash=none")));
        assert_eq!(text(&r), "manifest: EQUAL\nitems_a=4 items_b=4");
        // 带签名的那一种也自等
        let signed = manifest(&entries(), 4, H1);
        assert!(cmp(&signed, &signed).equal());
        assert_eq!(cmp(&signed, &signed).trailer_a.as_deref(), Some(format!("key_hash={H1}").as_str()));
    }

    #[test]
    fn parse_item_reads_the_frozen_columns() {
        assert_eq!(
            parse_item(EFI_LINE),
            Some(Item { path: "/EFI/BOOT/BOOTAA64.EFI", sha256: H1, size: "000000003000", line: 0 })
        );
        let short = b"item path=/HELLO.TXT               sha256=785594f64f783cfaac356d9f75ba42d369e414e316ad1e8649b41090e6787526 size=000000000020 rollback_index=00000000000000000000 platform_revision=0000000001";
        assert_eq!(parse_item(short).map(|i| (i.path, i.size)), Some(("/HELLO.TXT", "000000000020")));
        let good = format!("item path=/A sha256={H1} size=1 rollback_index=0 platform_revision=1");
        assert!(parse_item(good.as_bytes()).is_some(), "列宽不凑也读得出：按字段读，不数格子");
        // 读不出的形：每一样只坏一处——守卫各有各的腿，别的校验替不了
        // 十六进制里有一个大写字母
        let upper = format!("item path=/A sha256=F{} size=1", &H1[1..]);
        // 哈希少一位
        let short_hash = format!("item path=/A sha256={} size=1", &H1[..63]);
        let no_size = format!("item path=/A sha256={H1}");
        let empty_size = format!("item path=/A sha256={H1} size=");
        let size_not_digits = format!("item path=/A sha256={H1} size=12x");
        let size_negative = format!("item path=/A sha256={H1} size=-1");
        let empty_path = format!("item path= sha256={H1} size=1");
        let wrong_field = format!("item path=/A hash={H1} size=1");
        let bad_utf8 = [b"item path=/\xff sha256=".as_slice(), H1.as_bytes(), b" size=1"].concat();
        for bad in [
            &b""[..],
            b"berryos-manifest v1",
            b"key_hash=none",
            b"Item path=/A sha256=x size=1",
            no_size.as_bytes(),
            empty_path.as_bytes(),
            wrong_field.as_bytes(),
            empty_size.as_bytes(),
            size_not_digits.as_bytes(),
            size_negative.as_bytes(),
            upper.as_bytes(),
            short_hash.as_bytes(),
            bad_utf8.as_slice(),
        ] {
            assert_eq!(parse_item(bad), None, "{bad:?}");
        }
        // 大小的前导零留着：报告里照原样列
        let padded = format!("item path=/A sha256={H1} size=000000000001 x");
        assert_eq!(parse_item(padded.as_bytes()).map(|i| i.size), Some("000000000001"));
    }

    #[test]
    fn header_and_trailer_lines_are_compared_whole() {
        let g = golden();
        // 头行：条目数、冻结日期
        let r = cmp(&g, &manifest(&entries(), 5, "none"));
        assert!(!r.equal());
        assert_eq!((r.items_a, r.items_b, r.mismatch.len(), r.only_a.len()), (4, 4, 0, 0));
        assert_eq!(
            (r.header_a.as_deref(), r.header_b.as_deref()),
            (Some(HEADER), Some("berryos-manifest v1 format_frozen=2026-11-10 entries=05"))
        );
        let r = cmp(&g, &g.replace("format_frozen=2026-11-10", "format_frozen=2026-11-11"));
        assert!(!r.equal());
        assert!(r.mismatch.is_empty() && r.header_a != r.header_b);
        // 尾行：有没有签名
        let r = cmp(&g, &manifest(&entries(), 4, H1));
        assert!(!r.equal());
        assert_eq!(
            (r.trailer_a.as_deref(), r.trailer_b.as_deref()),
            (Some("key_hash=none"), Some(format!("key_hash={H1}").as_str()))
        );
        assert!(r.mismatch.is_empty() && r.only_a.is_empty());
        // 尾行丢了
        let r = cmp(&g, g.trim_end_matches("key_hash=none\n"));
        assert!(!r.equal());
        assert_eq!((r.trailer_b.is_none(), r.stray_b, r.items_b), (true, 0, 4));
        // 末行少了换行：冻结格式写明末行有换行
        let r = cmp(&g, g.trim_end_matches('\n'));
        assert!(!r.equal());
        assert_eq!((r.unterminated_a, r.unterminated_b), (false, true));
        assert!(r.mismatch.is_empty() && r.only_a.is_empty() && r.trailer_a == r.trailer_b);
        let r = cmp(g.trim_end_matches('\n'), g.trim_end_matches('\n'));
        assert!(!r.equal(), "两侧都少换行也不算相等");
        assert_eq!((r.unterminated_a, r.unterminated_b), (true, true));
    }

    #[test]
    fn items_pair_by_path_so_a_missing_entry_does_not_shift_the_rest() {
        let g = golden();
        let e = entries();
        // 乙侧少了第二条：其余三条照样按路径配上，不因为行号错开而错配
        let three = manifest(&[e[0], e[2], e[3]], 3, "none");
        let r = cmp(&g, &three);
        assert!(!r.equal());
        assert_eq!(
            (r.only_a, r.only_b, r.mismatch.len(), r.reordered, r.items_b),
            (vec!["/HELLO.TXT".to_string()], vec![], 0, 0, 3)
        );
        let r = cmp(&three, &g);
        assert_eq!((r.only_a, r.only_b), (vec![], vec!["/HELLO.TXT".to_string()]));
        // 两侧各缺一条、又各多一条
        let other = manifest(&[e[1], e[2], ("/NEW.BIN", H4, 7)], 3, "none");
        let r = cmp(&g, &other);
        assert_eq!(r.only_a, vec!["/EFI/BOOT/BOOTAA64.EFI".to_string(), "/KERNEL.ELF".to_string()]);
        assert_eq!(r.only_b, vec!["/NEW.BIN".to_string()]);
        assert!(r.mismatch.is_empty());
        assert!(!r.equal());
        // 只差一处、其余全同：头行与尾行照旧，只因为一侧多一条就不相等
        let new_line = format!("item path=/NEW.BIN{} sha256={H4} size=000000000007 rollback_index={:020} platform_revision={:010}\n", " ".repeat(16), 0, 1);
        let r = cmp(&g, &g.replace("key_hash=none\n", &format!("{new_line}key_hash=none\n")));
        assert_eq!((r.only_a.clone(), r.only_b.clone(), r.mismatch.len(), r.reordered), (vec![], vec!["/NEW.BIN".to_string()], 0, 0));
        assert!(r.header_a == r.header_b && r.trailer_a == r.trailer_b);
        assert!(!r.equal(), "只有乙侧多一条也不相等");
        let r = cmp(&g.replace("key_hash=none\n", &format!("{new_line}key_hash=none\n")), &g);
        assert_eq!((r.only_a.clone(), r.only_b.clone()), (vec!["/NEW.BIN".to_string()], vec![]));
        assert!(!r.equal());
        // 只多一行读不出的条目：其余全同，也不相等
        let bad_line = format!("item path=/Z.BIN{} sha256={} size=000000000001\n", " ".repeat(18), &H1[..63]);
        let r = cmp(&g, &g.replace("key_hash=none\n", &format!("{bad_line}key_hash=none\n")));
        assert_eq!(
            (r.malformed_a, r.malformed_b, r.only_a.clone(), r.only_b.clone(), r.mismatch.len(), r.stray_a, r.stray_b),
            (0, 1, vec![], vec![], 0, 0, 0)
        );
        assert!(r.header_a == r.header_b && r.trailer_a == r.trailer_b && r.reordered == 0);
        assert!(!r.equal(), "只多一行读不出的条目也不相等");
    }

    #[test]
    fn hash_size_and_rest_differences_are_reported_with_both_values() {
        let g = golden();
        // 哈希换了
        let mut e = entries();
        e[1].1 = H4;
        let r = cmp(&g, &manifest(&e, 4, "none"));
        assert_eq!(
            r.mismatch,
            vec![ItemDiff {
                path: "/HELLO.TXT".to_string(),
                sha256_a: H2.to_string(),
                sha256_b: H4.to_string(),
                size_a: "000000000020".to_string(),
                size_b: "000000000020".to_string(),
                rest_differs: false,
            }]
        );
        assert!(!r.equal());
        // 大小变了
        let mut e = entries();
        e[2].2 = 21;
        let r = cmp(&g, &manifest(&e, 4, "none"));
        assert_eq!(r.mismatch.len(), 1);
        assert_eq!((r.mismatch[0].path.as_str(), r.mismatch[0].size_a.as_str(), r.mismatch[0].size_b.as_str()), ("/INITRD.BIN", "000000000020", "000000000021"));
        assert!(!r.mismatch[0].rest_differs && r.mismatch[0].sha256_a == r.mismatch[0].sha256_b);
        // 哈希与大小都相同、平台修订号不同
        let r = cmp(&g, &g.replace("platform_revision=0000000001", "platform_revision=0000000002"));
        assert_eq!(r.mismatch.len(), 4);
        assert!(r.mismatch.iter().all(|d| d.rest_differs && d.sha256_a == d.sha256_b && d.size_a == d.size_b));
        // 行尾多一个空格也算其余的字段不同
        let r = cmp(&g, &g.replace("platform_revision=0000000001\nitem path=/HELLO", "platform_revision=0000000001 \nitem path=/HELLO"));
        assert_eq!(r.mismatch.len(), 1);
        assert_eq!((r.mismatch[0].path.as_str(), r.mismatch[0].rest_differs), ("/EFI/BOOT/BOOTAA64.EFI", true));
    }

    #[test]
    fn order_is_part_of_the_format() {
        let g = golden();
        let e = entries();
        let swapped = manifest(&[e[0], e[2], e[1], e[3]], 4, "none");
        let r = cmp(&g, &swapped);
        assert!(!r.equal());
        assert_eq!((r.reordered, r.mismatch.len(), r.only_a.len(), r.only_b.len()), (2, 0, 0, 0));
        assert!(r.header_a == r.header_b && r.trailer_a == r.trailer_b);
        assert!(cmp(&swapped, &swapped).equal());
        // 整个倒过来：四条全错位
        let reversed = manifest(&[e[3], e[2], e[1], e[0]], 4, "none");
        assert_eq!(cmp(&g, &reversed).reordered, 4);
    }

    #[test]
    fn malformed_stray_and_duplicate_lines_are_counted() {
        let g = golden();
        // 读不出的条目行：哈希少一位——那一条在乙侧等于缺席
        let bad = g.replace(&format!("sha256={H2}"), &format!("sha256={}", &H2[..63]));
        let r = cmp(&g, &bad);
        assert!(!r.equal());
        assert_eq!((r.malformed_b, r.items_b, r.only_a.len()), (1, 3, 1));
        assert_eq!(r.only_a, vec!["/HELLO.TXT".to_string()]);
        // 夹在中间的空行
        let r = cmp(&g, &g.replace("key_hash=none\n", "\nkey_hash=none\n"));
        assert_eq!((r.stray_b, r.equal()), (1, false));
        // 同一侧重复的路径：只算头一个
        let line = g.lines().nth(2).unwrap().to_string();
        let dup = g.replace("key_hash=none\n", &format!("{line}\nkey_hash=none\n"));
        let r = cmp(&g, &dup);
        assert_eq!((r.duplicate_b, r.items_b, r.equal()), (1, 4, false));
        assert!(r.mismatch.is_empty() && r.only_a.is_empty());
        // 末行不是 key_hash 开头：尾行没了，它算夹生的行
        let r = cmp(&g, &g.replace("key_hash=none\n", "signer=none\n"));
        assert_eq!((r.trailer_b.is_none(), r.stray_b, r.equal()), (true, 1, false));
    }

    #[test]
    fn empty_and_tiny_manifests() {
        assert!(cmp("", "").equal());
        assert_eq!(text(&cmp("", "")), "manifest: EQUAL\nitems_a=0 items_b=0");
        let r = cmp("", &golden());
        assert!(!r.equal());
        assert_eq!((r.header_a, r.items_a, r.items_b, r.only_b.len()), (None, 0, 4, 4));
        // 只有一行：它是头行，没有尾行
        assert!(cmp("berryos-manifest v1 entries=00\n", "berryos-manifest v1 entries=00\n").equal());
        let r = cmp("berryos-manifest v1 entries=00\n", "berryos-manifest v1 entries=01\n");
        assert!(!r.equal() && r.header_a != r.header_b);
        // 两行：头行加尾行
        let two = "berryos-manifest v1 format_frozen=2026-11-10 entries=00\nkey_hash=none\n";
        assert!(cmp(two, two).equal());
        let r = cmp(two, "berryos-manifest v1 format_frozen=2026-11-10 entries=00\n");
        assert!(!r.equal());
        assert_eq!((r.trailer_b.is_none(), r.stray_b), (true, 0));
        // 第二行是条目、没有尾行
        let one_item = "berryos-manifest v1 format_frozen=2026-11-10 entries=01\n";
        let with_item = format!("{one_item}item path=/A{} sha256={H1} size=000000000001 x\n", " ".repeat(23));
        let r = cmp(&one_item, &with_item);
        assert_eq!((r.items_a, r.items_b, r.only_b), (0, 1, vec!["/A".to_string()]));
    }

    #[test]
    fn the_text_report_is_stable() {
        let g = golden();
        let other = manifest(&[("/EFI/BOOT/BOOTAA64.EFI", H1, 3000), ("/KERNEL.ELF", H4, 5001)], 2, H2);
        let want = format!(
            concat!(
                "manifest: DIFFER\n",
                "items_a=4 items_b=2\n",
                "header_equal=false trailer_equal=false\n",
                "malformed_a=0 malformed_b=0 stray_a=0 stray_b=0 duplicate_a=0 duplicate_b=0\n",
                "unterminated_a=false unterminated_b=false\n",
                "reordered=0\n",
                "only_a=2\n",
                "path=/HELLO.TXT\n",
                "path=/INITRD.BIN\n",
                "only_b=0\n",
                "mismatch=1\n",
                "path=/KERNEL.ELF sha256_a={h4} sha256_b={h4} size_a=000000005000 size_b=000000005001 rest_differs=false\n",
                "header_a=berryos-manifest v1 format_frozen=2026-11-10 entries=04\n",
                "header_b=berryos-manifest v1 format_frozen=2026-11-10 entries=02\n",
                "trailer_a=key_hash=none\n",
                "trailer_b=key_hash={h2}\n",
            ),
            h4 = H4,
            h2 = H2
        );
        assert_eq!(text(&cmp(&g, &other)), want);
        // 谁当甲谁当乙，条目与缺席对调，文本的形不变
        let r = cmp(&other, &g);
        assert_eq!((r.only_a.len(), r.only_b.len(), r.mismatch[0].size_a.as_str(), r.mismatch[0].size_b.as_str()), (0, 2, "000000005001", "000000005000"));
        assert!(!r.equal());
    }
}
