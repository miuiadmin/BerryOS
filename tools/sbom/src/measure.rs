//! SBOM 的两把量尺（releng §5.2：G-REL-2「依赖节点与开源协议覆盖率」与 G-REL-4「GPL/AGPL 污染率」的
//! 分子分母）。只量不判——阈值在 `tools/releng_gates`。
//!
//! 覆盖率：带 `purl` 的节点数、带协议的节点数、节点总数。「带 `purl`」与 CycloneDX 发射同一个规矩
//! （[`DepEntry::has_purl`]）：条目带 `source` 才写得出 `purl`。
//!
//! 污染：GPL/AGPL 家族只认 `GPL-`、`AGPL-` 起头的 SPDX 标识（`LGPL-` 起头的不进分子，契约只点名
//! GPL/AGPL）。表达式按 SPDX 的结合规矩读：`AND` 比 `OR` 结合得紧，括号可以套；顶层 `OR` 的任何一支
//! 不含家族就不算污染，`AND` 的任何一支含家族就算，`WITH` 例外不改家族。表达式里压根没有家族起头的
//! 词就不用解析、直接判干净；有而读不懂的，保守地算污染——不让看不懂的许可证静默过关。没有协议标注的
//! 条目进不了污染的分子，却照数进范围内的总数。核心范围由调用方给判据，范围外的命中不计。

use crate::DepEntry;

/// 覆盖率的量尺结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    /// 带 `purl` 的节点数。
    pub with_purl: usize,
    /// 带协议的节点数（协议字段有、且不是空白）。
    pub with_license: usize,
    /// 节点总数。
    pub total: usize,
}

/// 依赖清单的覆盖率。
pub fn coverage(deps: &[DepEntry]) -> Coverage {
    deps.iter().fold(Coverage::default(), |mut c, d| {
        c.total += 1;
        c.with_purl += usize::from(d.has_purl());
        c.with_license += usize::from(d.license.as_deref().is_some_and(|l| !l.trim().is_empty()));
        c
    })
}

/// 污染的量尺结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pollution {
    /// 范围内被 GPL/AGPL 家族污染的节点数。
    pub polluted: usize,
    /// 范围内的节点总数。
    pub in_scope: usize,
}

/// 核心分发包里的 GPL/AGPL 污染：只数 `core` 认下的条目，范围外的不计。
pub fn pollution(deps: &[DepEntry], core: impl Fn(&DepEntry) -> bool) -> Pollution {
    deps.iter().filter(|d| core(d)).fold(Pollution::default(), |mut p, d| {
        p.in_scope += 1;
        if d.license.as_deref().is_some_and(in_family) {
            p.polluted += 1;
        }
        p
    })
}

/// 一个 SPDX 标识是不是 GPL/AGPL 家族：只认 `GPL-`、`AGPL-` 起头的；`LGPL-` 起头的不算。
pub fn is_family_id(id: &str) -> bool {
    id.starts_with("GPL-") || id.starts_with("AGPL-")
}

/// 一条许可证表达式是不是 GPL/AGPL 家族。读不懂、或没读完，而里面又有家族起头的词时算污染。
pub fn in_family(expr: &str) -> bool {
    let tokens = tokenize(expr);
    if !tokens.iter().any(|t| is_family_id(t)) {
        return false;
    }
    let mut pos = 0;
    match parse_or(&tokens, &mut pos) {
        Err(()) => true,
        // 读得出但没读完（多出来的词读不懂）：同样算污染
        Ok(family) => family || pos != tokens.len(),
    }
}

/// 把表达式切成词：括号各成一词，空白分开其余。
fn tokenize(expr: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, b) in expr.bytes().enumerate() {
        match b {
            b'(' | b')' => {
                if let Some(s) = start.take() {
                    out.push(&expr[s..i]);
                }
                out.push(&expr[i..i + 1]);
            }
            b' ' | b'\t' | b'\n' => {
                if let Some(s) = start.take() {
                    out.push(&expr[s..i]);
                }
            }
            _ => start = Some(start.unwrap_or(i)),
        }
    }
    if let Some(s) = start {
        out.push(&expr[s..]);
    }
    out
}

/// `a OR b OR …`：任何一支不含家族就不算。
fn parse_or(tokens: &[&str], pos: &mut usize) -> Result<bool, ()> {
    let mut family = parse_and(tokens, pos)?;
    while tokens.get(*pos) == Some(&"OR") {
        *pos += 1;
        // 每一支都要读到底再合并：短路会让后面的词剩下，被当成读不懂
        let rhs = parse_and(tokens, pos)?;
        family = family && rhs;
    }
    Ok(family)
}

/// `a AND b AND …`：任何一支含家族就算。
fn parse_and(tokens: &[&str], pos: &mut usize) -> Result<bool, ()> {
    let mut family = parse_atom(tokens, pos)?;
    while tokens.get(*pos) == Some(&"AND") {
        *pos += 1;
        let rhs = parse_atom(tokens, pos)?;
        family = family || rhs;
    }
    Ok(family)
}

/// `(…)`，或者一个标识符（后面可以跟 `WITH 例外`，例外不改家族）。
fn parse_atom(tokens: &[&str], pos: &mut usize) -> Result<bool, ()> {
    match tokens.get(*pos) {
        Some(&"(") => {
            *pos += 1;
            let family = parse_or(tokens, pos)?;
            if tokens.get(*pos) != Some(&")") {
                return Err(());
            }
            *pos += 1;
            Ok(family)
        }
        Some(id) if is_id(id) => {
            *pos += 1;
            if tokens.get(*pos) == Some(&"WITH") {
                match tokens.get(*pos + 1) {
                    Some(exc) if is_id(exc) => *pos += 2,
                    _ => return Err(()),
                }
            }
            Ok(is_family_id(id))
        }
        _ => Err(()),
    }
}

/// 标识符：不是括号、不是 `AND`/`OR`/`WITH`，也不空。
fn is_id(t: &str) -> bool {
    !t.is_empty() && !matches!(t, "(" | ")" | "AND" | "OR" | "WITH")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;
    use std::string::String;
    use std::vec::Vec;

    fn dep(name: &str, source: Option<&str>, license: Option<&str>) -> DepEntry {
        DepEntry {
            name: name.to_string(),
            version: "1.0.0".to_string(),
            source: source.map(str::to_string),
            license: license.map(str::to_string),
        }
    }

    fn deps(list: &[(&str, Option<&str>, Option<&str>)]) -> Vec<DepEntry> {
        list.iter().map(|(n, s, l)| dep(n, *s, *l)).collect()
    }

    #[test]
    fn coverage_counts_purls_licenses_and_the_total() {
        let all = deps(&[
            ("serde", Some("registry"), Some("MIT OR Apache-2.0")),
            ("libc", Some("registry"), Some("MIT")),
            ("local", None, Some("Apache-2.0")),
        ]);
        assert_eq!(coverage(&all), Coverage { with_purl: 2, with_license: 3, total: 3 });
        assert_eq!(all[0].has_purl() && all[1].has_purl() && !all[2].has_purl(), true);
        // 缺 purl、缺协议各扣各的；空白协议算没有
        let mixed = deps(&[
            ("a", Some("registry"), Some("MIT")),
            ("b", Some("registry"), None),
            ("c", None, Some("MIT")),
            ("d", Some("registry"), Some("  ")),
            ("e", None, None),
        ]);
        assert_eq!(coverage(&mixed), Coverage { with_purl: 3, with_license: 2, total: 5 });
        assert_eq!(coverage(&[]), Coverage::default());
        assert_eq!(Coverage::default(), Coverage { with_purl: 0, with_license: 0, total: 0 });
    }

    #[test]
    fn every_family_spelling_counts_and_the_copyleft_lesser_one_does_not() {
        for bad in [
            "GPL-2.0", "GPL-3.0-only", "GPL-3.0-or-later", "AGPL-3.0-or-later", "AGPL-1.0-only", "GPL-3.0+", "GPL-2.0 WITH Classpath-exception-2.0",
            "MIT AND GPL-3.0", "Apache-2.0 AND AGPL-3.0", "(MIT OR Apache-2.0) AND GPL-3.0", "GPL-2.0 AND MIT", "MIT AND Apache-2.0 AND GPL-3.0",
            "GPL-2.0 OR GPL-3.0", "(GPL-2.0)", "((GPL-2.0))", "GPL-2.0 AND (MIT OR Apache-2.0)", "GPL-2.0 OR (MIT AND GPL-3.0)",
        ] {
            assert!(in_family(bad), "{bad}");
        }
        for ok in [
            "MIT", "Apache-2.0", "MIT OR GPL-3.0", "GPL-3.0 OR MIT", "Apache-2.0 OR AGPL-3.0", "LGPL-2.1", "LGPL-3.0-only", "LGPL-2.1 OR MIT",
            "MIT OR (Apache-2.0 AND GPL-3.0)", "GPL-3.0 OR (MIT AND Apache-2.0)", "(MIT OR GPL-3.0) AND Apache-2.0", "Apache-2.0 WITH LLVM-exception",
            "MPL-2.0 OR Apache-2.0", "", "   ", "Unicode-3.0", "LicenseRef-scansen-proprietary", "0BSD",
            "MIT WITH Siemens-exception-1.2 OR GPL-3.0", "GPL-2.0 WITH Classpath-exception-2.0 OR MIT", "MIT AND Apache-2.0 WITH LLVM-exception OR GPL-3.0",
        ] {
            assert!(!in_family(ok), "{ok:?}");
        }
        // AND 比 OR 结合得紧：这一条等于 MIT OR (Apache-2.0 AND GPL-3.0)，顶层有一支干净，不算
        assert!(!in_family("MIT OR Apache-2.0 AND GPL-3.0"));
        assert!(!in_family("GPL-3.0 OR MIT AND Apache-2.0"));
        // 这一条等于 (GPL-2.0 AND MIT) OR AGPL-3.0：顶层级级含家族，算
        assert!(in_family("GPL-2.0 AND MIT OR AGPL-3.0"));
        // 括号改写同一个式子，结论跟着括号走
        assert!(in_family("(MIT OR Apache-2.0) AND GPL-3.0"));
        assert!(!in_family("MIT AND Apache-2.0 OR GPL-3.0"));
        assert_eq!(is_family_id("GPL-3.0"), true);
        assert_eq!(is_family_id("AGPL-1.0"), true);
        for id in ["LGPL-3.0", "lgpl-3.0", "MIT", "GPL", "AGPL", "AGPLIC"] {
            assert_eq!(is_family_id(id), false, "{id}");
        }
    }

    #[test]
    fn an_expression_with_family_words_that_cannot_be_read_counts_as_polluted() {
        for broken in [
            "GPL-2.0 GPL-3.0", "GPL-2.0 OR", "AND GPL-2.0", "GPL-2.0 WITH", "GPL-2.0 WITH AND", "(GPL-2.0", "GPL-2.0)", "GPL-2.0 (MIT OR Apache-2.0)",
            "GPL-2.0 AND OR MIT", "Apache 2.0 and GPL-3.0", "(GPL-2.0 OR MIT", "(GPL-2.0 OR MIT junk", "MIT OR (GPL-3.0 AND Apache-2.0", "GPL-2.0 OR MIT WITH",
        ] {
            assert!(in_family(broken), "{broken:?}：读不懂就保守地算污染");
        }
        // 读不懂但里面压根没有家族起头的词：干净；不带横线的旧写法（GPL License 2.0、光秃秃的 GPL）契约没点名，也不认
        for broken_but_clean in ["Apache License 2.0", "(MIT", "MIT OR", "LicenseRef with spaces", "GPL License 2.0", "GNU General Public License v2.0"] {
            assert!(!in_family(broken_but_clean), "{broken_but_clean:?}");
        }
    }

    #[test]
    fn pollution_counts_only_what_is_in_scope() {
        let all = deps(&[
            ("kernel", None, Some("GPL-3.0")),
            ("driver", None, Some("LGPL-2.1")),
            ("init", None, Some("MIT")),
            ("libgpl", Some("registry"), Some("GPL-3.0")),
            ("libagg", Some("registry"), Some("Apache-2.0 AND AGPL-3.0")),
            ("nolicense", None, None),
            ("unknown", None, Some("GPL-2.0")),
        ]);
        let core = |d: &DepEntry| d.source.is_none();
        assert_eq!(pollution(&all, core), Pollution { polluted: 2, in_scope: 5 }, "内核 GPL、未知 GPL 算；LGPL、MIT、没协议的不算");
        let remote = |d: &DepEntry| d.source.is_some();
        assert_eq!(pollution(&all, remote), Pollution { polluted: 2, in_scope: 2 });
        let by_name = |d: &DepEntry| d.name == "driver" || d.name == "libgpl";
        assert_eq!(pollution(&all, by_name), Pollution { polluted: 1, in_scope: 2 }, "范围外的命中不计");
        assert_eq!(pollution(&all, |_| false), Pollution::default());
        assert_eq!(pollution(&[], |_| true), Pollution::default());
        assert_eq!(pollution(&all, |_| true), Pollution { polluted: 4, in_scope: 7 }, "内核、libgpl、libagg、unknown");
    }

    #[test]
    fn the_two_measures_feel_the_same_list() {
        let list = deps(&[
            ("a", Some("registry"), Some("MIT")),
            ("b", Some("registry"), None),
            ("c", None, Some("GPL-3.0 OR MIT")),
        ]);
        let c = coverage(&list);
        let p = pollution(&list, |_| true);
        assert_eq!((c.total, p.in_scope), (3, 3), "两个分母是同一张清单的长度");
        assert_eq!(format!("{c:?}"), "Coverage { with_purl: 2, with_license: 2, total: 3 }");
        let _: String = format!("{:?}", p);
    }
}
