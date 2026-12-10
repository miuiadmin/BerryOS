//! berry-timestamp-lint——时间戳泄漏的静态检测器（releng 总体设计 §4.1 第 1 条：「使用静态代码检测工具
//! 阻断此类用法」，`.agents/plans/releng/design.md`）。可复现构建的大敌之一是源码里编进了构建时刻：
//! C 的 `__DATE__`、`__TIME__` 宏与 Rust 的 `built` 库都会把「什么时候编的」写进产物。
//!
//! 判法：先按语言把注释与字符串字面量遮掉，再在剩下的活代码里找整词的 `__DATE__`、`__TIME__`；
//! `Cargo.toml` 里找活代码中的 `built =` 与 `[…dependencies.built]`。注释行与字符串字面量里的提及不算，
//! 前缀相同的更长标识符（`__TIMEOUT__`、`MY__DATE__` 之类）也不算。
//!
//! 认的语言按扩展名：Rust（`.rs`）、C（`.c`、`.h`、`.cc`、`.cpp`、`.cxx`、`.hpp`、`.hh`、`.inc`）、
//! 汇编（`.s`、`.S`、`.asm`）、`Cargo.toml`。别的扩展名不扫。
//!
//! 纯 std、零外部依赖、零 unsafe；只读扫描，不改任何文件。输出确定（按路径与位置的次序）。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use std::fmt;
use std::path::{Path, PathBuf};

/// 源文件的语言。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    /// Rust。
    Rust,
    /// C 与 C++。
    C,
    /// 汇编（GAS）。
    Asm,
    /// `Cargo.toml`。
    Toml,
}

impl Lang {
    /// 按文件名认语言：认不出返回 `None`。
    pub fn of(path: &Path) -> Option<Lang> {
        let name = path.file_name()?.to_str()?;
        if name == "Cargo.toml" {
            return Some(Lang::Toml);
        }
        match path.extension()?.to_str()? {
            "rs" => Some(Lang::Rust),
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "inc" => Some(Lang::C),
            "s" | "S" | "asm" => Some(Lang::Asm),
            _ => None,
        }
    }
}

/// 命中的是哪一种。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `__DATE__` 宏。
    DateMacro,
    /// `__TIME__` 宏。
    TimeMacro,
    /// `built` 库依赖。
    BuiltDep,
}

impl Kind {
    /// 命中的写法。
    pub const fn text(self) -> &'static str {
        match self {
            Kind::DateMacro => "__DATE__",
            Kind::TimeMacro => "__TIME__",
            Kind::BuiltDep => "built =",
        }
    }

    /// 一句话说明。
    pub const fn why(self) -> &'static str {
        match self {
            Kind::DateMacro | Kind::TimeMacro => "把编译日期编进了产物——可复现构建的大敌",
            Kind::BuiltDep => "built 库会把编译时刻写进产物",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.text())
    }
}

/// 一处命中。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// 文件路径（相对于被扫的根）。
    pub path: String,
    /// 第几行，从 1 数。
    pub line: usize,
    /// 第几列，从 1 数、按字节计。
    pub col: usize,
    /// 哪一种。
    pub kind: Kind,
}

impl Hit {
    /// `路径:行:列` 的位置写法。
    pub fn at(&self) -> String {
        format!("{}:{}:{}", self.path, self.line, self.col)
    }
}

impl fmt::Display for Hit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}（{}）", self.at(), self.kind.text(), self.kind.why())
    }
}

const BUILT: &[u8] = b"built";
const DATE: &[u8] = b"__DATE__";
const TIME: &[u8] = b"__TIME__";

fn ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// 从 `from` 起找 `needle` 整段的出现位置。
fn find(s: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.len() > s.len() {
        return None;
    }
    (from..=s.len() - needle.len()).find(|&at| s[at..at + needle.len()] == *needle)
}

/// 行注释到哪儿为止：返回行尾（换行之前）的下标。`continuation` 是 C 的规矩——反斜杠接换行，注释接着往下走。
fn line_end(s: &[u8], mut i: usize, continuation: bool) -> usize {
    while i < s.len() {
        if continuation && s[i] == b'\\' && s.get(i + 1) == Some(&b'\n') {
            i += 2;
            continue;
        }
        if s[i] == b'\n' {
            break;
        }
        i += 1;
    }
    i
}

/// 块注释到哪儿为止：`i` 在开头的 `/*` 之后。`nested` 是 Rust 的规矩——块注释可以套着写。
fn block_end(s: &[u8], mut i: usize, nested: bool) -> usize {
    let mut depth = 1usize;
    while i < s.len() {
        if nested && s[i] == b'/' && s.get(i + 1) == Some(&b'*') {
            depth += 1;
            i += 2;
            continue;
        }
        if s[i] == b'*' && s.get(i + 1) == Some(&b'/') {
            depth -= 1;
            i += 2;
            if depth == 0 {
                break;
            }
            continue;
        }
        i += 1;
    }
    i
}

/// 带转义的字符串到哪儿为止：`i` 在开引号之后。
fn str_end(s: &[u8], mut i: usize, quote: u8) -> usize {
    while i < s.len() {
        if s[i] == b'\\' && i + 1 < s.len() {
            i += 2;
            continue;
        }
        if s[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    i
}

/// 不带转义的字符串（TOML 的字面量字符串）到哪儿为止。
fn plain_end(s: &[u8], mut i: usize, quote: u8) -> usize {
    while i < s.len() && s[i] != quote {
        i += 1;
    }
    (i + 1).min(s.len())
}

/// 多行字符串到哪儿为止：`i` 在开头三个引号之后，`q` 是引号或撇号。
fn multi_end(s: &[u8], mut i: usize, q: u8) -> usize {
    while i + 2 < s.len() {
        if s[i] == q && s[i + 1] == q && s[i + 2] == q {
            return i + 3;
        }
        i += 1;
    }
    s.len()
}

const SQ: u8 = b'\'';

/// Rust 的字符字面量到哪儿为止；是生命周期或标签（不是字面量）返回 `None`。`s[i]` 是撇号。
fn char_end(s: &[u8], i: usize) -> Option<usize> {
    match s.get(i + 1)? {
        b'\\' => {
            let mut j = i + 2;
            while j < s.len() {
                if s[j] == b'\\' && j + 1 < s.len() {
                    j += 2;
                    continue;
                }
                if s[j] == SQ {
                    return Some(j + 1);
                }
                j += 1;
            }
            Some(s.len())
        }
        _ if s.get(i + 2) == Some(&SQ) => Some(i + 3),
        _ => None,
    }
}

/// Rust 的原生字符串（`r"…"`、`r#"…"#`、`br"…"`、`cr#"…"#`）到哪儿为止；不是原生字符串返回 `None`。
fn raw_end(s: &[u8], i: usize) -> Option<usize> {
    if i > 0 && ident(s[i - 1]) {
        return None;
    }
    let at = if s[i] == b'r' {
        i + 1
    } else if (s[i] == b'b' || s[i] == b'c') && s.get(i + 1) == Some(&b'r') {
        i + 2
    } else {
        return None;
    };
    let mut hashes = 0usize;
    while s.get(at + hashes) == Some(&b'#') {
        hashes += 1;
    }
    if s.get(at + hashes) != Some(&b'"') {
        return None;
    }
    let mut j = at + hashes + 1;
    while j < s.len() {
        if s[j] == b'"' {
            let mut k = 0usize;
            while k < hashes && s.get(j + 1 + k) == Some(&b'#') {
                k += 1;
            }
            if k == hashes {
                return Some(j + 1 + k);
            }
        }
        j += 1;
    }
    Some(s.len())
}

/// 汇编里 `#` 之后跟着的词：预处理指令（`#include`、`#define` 之类）不是注释。
fn directive(s: &[u8], mut i: usize) -> bool {
    const DIRECTIVES: [&[u8]; 13] = [
        b"include", b"define", b"ifdef", b"ifndef", b"endif", b"else", b"elif", b"undef", b"pragma", b"error", b"warning",
        b"if", b"line",
    ];
    while s.get(i) == Some(&b' ') || s.get(i) == Some(&b'\t') {
        i += 1;
    }
    let rest = &s[i..s.len().min(i + 8)];
    DIRECTIVES.iter().any(|d| rest.starts_with(*d) && !rest.get(d.len()).is_some_and(|b| ident(*b)))
}

/// 哪些字节是活代码：注释与字符串字面量里的字节能是 `false`，其余是 `true`。没写完的注释或字符串遮到底。
pub fn live_mask(lang: Lang, text: &[u8]) -> Vec<bool> {
    let s = text;
    let mut live = vec![true; s.len()];
    let mut i = 0;
    while i < s.len() {
        let b = s[i];
        let n = s.get(i + 1).copied();
        let end = if lang != Lang::Toml && b == b'/' && n == Some(b'/') {
            line_end(s, i + 2, lang == Lang::C)
        } else if lang != Lang::Toml && b == b'/' && n == Some(b'*') {
            block_end(s, i + 2, lang == Lang::Rust)
        } else if lang == Lang::Asm && b == b'@' {
            line_end(s, i + 1, false)
        } else if lang == Lang::Asm && b == b'#' && !directive(s, i + 1) {
            line_end(s, i + 1, true)
        } else if lang == Lang::Toml && b == b'#' {
            line_end(s, i + 1, false)
        } else if b == b'"' {
            if lang == Lang::Toml && s[i..].starts_with(b"\"\"\"") {
                multi_end(s, i + 3, b'"')
            } else {
                str_end(s, i + 1, b'"')
            }
        } else if b == SQ {
            match lang {
                Lang::Toml if s[i..].starts_with(b"'''") => multi_end(s, i + 3, SQ),
                Lang::Toml => plain_end(s, i + 1, SQ),
                Lang::C => str_end(s, i + 1, SQ),
                Lang::Rust => char_end(s, i).unwrap_or(i),
                Lang::Asm => i,
            }
        } else if lang == Lang::Rust {
            raw_end(s, i).unwrap_or(i)
        } else {
            i
        };
        if end > i {
            for l in &mut live[i..end] {
                *l = false;
            }
            i = end;
        } else {
            i += 1;
        }
    }
    live
}

/// 第 `at` 个字节在第几行第几列（都从 1 数；列按字节计）。
fn position(s: &[u8], at: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col = 1;
    for &b in &s[..at] {
        if b == b'\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

fn hit(path: &str, s: &[u8], at: usize, kind: Kind) -> Hit {
    let (line, col) = position(s, at);
    Hit { path: path.to_string(), line, col, kind }
}

/// 活代码里整词的 `needle`：前一个字节与后一个字节都不是标识符字符。
fn word_hits(path: &str, s: &[u8], live: &[bool], needle: &[u8], kind: Kind, out: &mut Vec<Hit>) {
    let mut from = 0;
    while let Some(at) = find(s, from, needle) {
        from = at + 1;
        let live_all = live[at..at + needle.len()].iter().all(|l| *l);
        let before = at == 0 || !ident(s[at - 1]);
        let after = s.get(at + needle.len()).map_or(true, |b| !ident(*b));
        if live_all && before && after {
            out.push(hit(path, s, at, kind));
        }
    }
}

fn toml_hits(path: &str, s: &[u8], live: &[bool], out: &mut Vec<Hit>) {
    let mut from = 0;
    while let Some(at) = find(s, from, BUILT) {
        from = at + 1;
        let end = at + BUILT.len();
        let live_all = live[at..end].iter().all(|l| *l);
        let before = at == 0 || !ident(s[at - 1]);
        if !live_all || !before {
            continue;
        }
        let mut j = end;
        while s.get(j) == Some(&b' ') || s.get(j) == Some(&b'\t') {
            j += 1;
        }
        // built = "…"；或者 […dependencies.built] 这样的表头
        let table = s.get(j) == Some(&b']')
            && s[..at].iter().rposition(|&c| c == b'[').is_some_and(|k| s[k + 1..at].ends_with(b"dependencies."));
        if s.get(j) == Some(&b'=') || table {
            out.push(hit(path, s, at, Kind::BuiltDep));
        }
    }
}

/// 扫一段源码。`path` 只用来写进命中里。
pub fn scan(path: &str, lang: Lang, text: &[u8]) -> Vec<Hit> {
    let live = live_mask(lang, text);
    let mut out = Vec::new();
    if lang == Lang::Toml {
        toml_hits(path, text, &live, &mut out);
    } else {
        word_hits(path, text, &live, DATE, Kind::DateMacro, &mut out);
        word_hits(path, text, &live, TIME, Kind::TimeMacro, &mut out);
        out.sort_by_key(|h| (h.line, h.col));
    }
    out
}

/// 扫目录时要跳过的目录名：版本库、`reference/`、各 target 目录、本 crate 自己。
pub fn skip_dir(name: &str) -> bool {
    name == ".git"
        || name == "reference"
        || name == "timestamp_lint"
        || name == "target"
        || name.ends_with("-target")
        || name.ends_with("_target")
        || name.ends_with(".target")
}

/// 扫一棵目录树的结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// 命中，按路径与位置的次序。
    pub hits: Vec<Hit>,
    /// 扫过多少个认得的源文件。
    pub files: usize,
}

/// 只读地扫一棵目录树：认得的语言才扫，[`skip_dir`] 的目录不进，符号链接不跟。
pub fn scan_tree(root: &Path) -> std::io::Result<Report> {
    let mut report = Report::default();
    walk(root, root, &mut report)?;
    report.hits.sort_by(|a, b| (&a.path, a.line, a.col).cmp(&(&b.path, b.line, b.col)));
    Ok(report)
}

fn walk(root: &Path, dir: &Path, report: &mut Report) -> std::io::Result<()> {
    let mut entries: Vec<PathBuf> = Vec::new();
    for e in std::fs::read_dir(dir)? {
        entries.push(e?.path());
    }
    entries.sort();
    for path in entries {
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.is_symlink() {
            continue;
        }
        if meta.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !skip_dir(name) {
                walk(root, &path, report)?;
            }
        } else if let Some(lang) = Lang::of(&path) {
            if let Ok(bytes) = std::fs::read(&path) {
                let shown = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
                report.files += 1;
                report.hits.extend(scan(&shown, lang, &bytes));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::String;
    use std::vec;
    use std::vec::Vec;

    fn kinds(lang: Lang, text: &str) -> Vec<(usize, usize, Kind)> {
        scan("f", lang, text.as_bytes()).iter().map(|h| (h.line, h.col, h.kind)).collect()
    }

    /// `text` 里第 `nth` 次出现的 `needle` 在第几行第几列（都从 1 数）。期望值从输入文本里现算，不手数。
    fn at(text: &str, needle: &str, nth: usize, kind: Kind) -> (usize, usize, Kind) {
        let mut from = 0;
        let mut found = 0;
        let idx = loop {
            let i = text[from..].find(needle).expect("样张里有这一处");
            found += 1;
            if found == nth {
                break from + i;
            }
            from += i + needle.len();
        };
        let line = text[..idx].matches('\n').count() + 1;
        let col = idx - text[..idx].rfind('\n').map_or(0, |p| p + 1) + 1;
        (line, col, kind)
    }

    #[test]
    fn macros_in_live_code_are_hits_in_all_three_languages() {
        let t = "const D: &str = __DATE__;\n";
        assert_eq!(kinds(Lang::Rust, t), vec![at(t, "__DATE__", 1, Kind::DateMacro)]);
        let t = "fn t() {\n    println!(\"{} {}\", __DATE__, __TIME__);\n}\n";
        assert_eq!(kinds(Lang::Rust, t), vec![at(t, "__DATE__", 1, Kind::DateMacro), at(t, "__TIME__", 1, Kind::TimeMacro)]);
        let t = "const char *stamp = __DATE__ \" \" __TIME__;\n#define BUILD_TIME __TIME__\n";
        assert_eq!(
            kinds(Lang::C, t),
            vec![at(t, "__DATE__", 1, Kind::DateMacro), at(t, "__TIME__", 1, Kind::TimeMacro), at(t, "__TIME__", 2, Kind::TimeMacro)]
        );
        let t = "    if (strcmp(__DATE__, \"Jan  1 2026\") == 0)";
        assert_eq!(kinds(Lang::C, t), vec![at(t, "__DATE__", 1, Kind::DateMacro)]);
        let t = ".ascii __DATE__\n.word __TIME__\n";
        assert_eq!(kinds(Lang::Asm, t), vec![at(t, "__DATE__", 1, Kind::DateMacro), at(t, "__TIME__", 1, Kind::TimeMacro)]);
        // 没有结尾换行也算；列按字节数，不按字符
        let t = "x=__DATE__";
        assert_eq!(kinds(Lang::C, t), vec![at(t, "__DATE__", 1, Kind::DateMacro)]);
        let t = "/* 中文 */ __DATE__";
        let want = at(t, "__DATE__", 1, Kind::DateMacro);
        assert_eq!(want.1, "/* 中文 */ ".len() + 1);
        assert_eq!(kinds(Lang::C, t), vec![want]);
        let t = "a\nbb\n   __DATE__ __TIME__";
        assert_eq!(kinds(Lang::Rust, t), vec![at(t, "__DATE__", 1, Kind::DateMacro), at(t, "__TIME__", 1, Kind::TimeMacro)]);
        assert_eq!(at(t, "__TIME__", 1, Kind::TimeMacro).0, 3);
    }

    #[test]
    fn the_built_crate_dependency_is_a_hit_in_every_spelling() {
        for text in [
            "[dependencies]\nbuilt = \"0.7\"\n",
            "[dependencies]\nbuilt = { path = \"../built\", version = \"0.7\" }\n",
            "[dependencies]\nbuilt   =  { version = \"0.7\" }\n",
            "[dev-dependencies.built]\nversion = \"0.7\"\n",
            "[target.'cfg(unix)'.dependencies.built]\nversion = \"0.7\"\n",
            "dependencies = { serde = \"1\", built = \"0.7\" }\n",
            "[build-dependencies]\nbuilt = \"0.7\"\n",
            "built = \"0.7\"\n",
        ] {
            let hits = scan("Cargo.toml", Lang::Toml, text.as_bytes());
            assert_eq!(hits.len(), 1, "{text:?}：{hits:?}");
            assert_eq!(hits[0].kind, Kind::BuiltDep);
            let (line, col, _) = at(text, "built", 1, Kind::BuiltDep);
            assert_eq!((hits[0].line, hits[0].col), (line, col), "{text:?}");
        }
        assert_eq!(scan("Cargo.toml", Lang::Toml, b"[dependencies]\nbuilt = \"0.7\"\nbuilt = \"0.8\"\n").len(), 2);
    }

    #[test]
    fn mentions_in_comments_do_not_count() {
        assert_eq!(kinds(Lang::Rust, "// __DATE__ here\n/* __TIME__ */\n/// doc says __DATE__\n//! inner __TIME__\n"), vec![]);
        assert_eq!(kinds(Lang::Rust, "/* outer __DATE__ /* inner __TIME__ */ still __DATE__ */\nfn f() {}\n"), vec![]);
        assert_eq!(kinds(Lang::C, "// __DATE__\n/* __TIME__\n   __DATE__ again */\nint x;\n"), vec![]);
        assert_eq!(kinds(Lang::C, "// comment __DATE__ \\\ncontinues __TIME__\nint x;\n"), vec![], "C 的行注释可以续行");
        assert_eq!(kinds(Lang::Rust, "// rust comment __DATE__ \\\n__TIME__\n"), vec![(2, 1, Kind::TimeMacro)], "Rust 的行注释不续行");
        assert_eq!(kinds(Lang::Asm, "@ __DATE__\n# __TIME__\n/* __DATE__ */\n"), vec![]);
        let t = "#include <stdint.h>\n#define X __DATE__\n";
        assert_eq!(kinds(Lang::Asm, t), vec![at(t, "__DATE__", 1, Kind::DateMacro)], "预处理指令不是注释");
        let t = "#  if defined(__TIME__)\n#  endif\n";
        assert_eq!(kinds(Lang::Asm, t), vec![at(t, "__TIME__", 1, Kind::TimeMacro)]);
        assert_eq!(kinds(Lang::Toml, "# built = \"0.7\"\n# [dependencies.built]\n[dependencies]\n"), vec![]);
        assert_eq!(kinds(Lang::C, "int x; // tail __DATE__"), vec![]);
        assert_eq!(kinds(Lang::Rust, "int x; /* tail __DATE__"), vec![]);
    }

    #[test]
    fn mentions_in_string_literals_do_not_count() {
        assert_eq!(kinds(Lang::Rust, "const A: &str = \"__DATE__\";\nconst B: &[u8] = b\"__TIME__\";\n"), vec![]);
        assert_eq!(kinds(Lang::Rust, "const C: &str = r#\"__DATE__ \" __TIME__\"#;\nconst D: &[u8] = br\"__TIME__\";\nconst E: &str = cr##\"__DATE__\"##;\n"), vec![]);
        let t = "let q = '\"';\nlet s = \"it's \\\" __DATE__\";\n__DATE__\n";
        assert_eq!(kinds(Lang::Rust, t), vec![at(t, "__DATE__", 2, Kind::DateMacro)], "字符串里的引号与转义不搅乱后面的判断");
        let t = "let c = '\\'';\nlet nl = '\\n';\nlet u = '\\u{1F600}';\nfn f<'a>(x: &'a str) { let _ = x; }\n__TIME__\n";
        assert_eq!(kinds(Lang::Rust, t), vec![at(t, "__TIME__", 1, Kind::TimeMacro)]);
        let t = "let s = \"http://x/* y */\";\n__DATE__\n";
        assert_eq!(kinds(Lang::Rust, t), vec![at(t, "__DATE__", 1, Kind::DateMacro)], "字符串里的伪注释不搅乱");
        assert_eq!(kinds(Lang::C, "const char *s = \"__DATE__ \\\" __TIME__\";\nchar c = '\\'';\n"), vec![]);
        // C 的字符字面量里有个双引号：不当字符串的开头
        assert_eq!(kinds(Lang::C, "char q = '\"'; char *s = \"__DATE__\";\n"), vec![]);
        // 标识符末尾的 r、b 不是原生字符串的开头：后面那个普通字符串里的转义照普通字符串的规矩算
        let t = "bar\"a\\\" __DATE__\" ; __TIME__";
        assert_eq!(kinds(Lang::Rust, t), vec![at(t, "__TIME__", 1, Kind::TimeMacro)]);
        let t = "br#\"a\\\"b\"# __DATE__";
        assert_eq!(kinds(Lang::Rust, t), vec![at(t, "__DATE__", 1, Kind::DateMacro)]);
        assert_eq!(kinds(Lang::Asm, ".asciz \"__DATE__\"\nmsg: .string \"__TIME__\"\n"), vec![]);
        // 多行字符串里夹着一个双引号：按多行字符串算，不当成三个普通字符串
        assert_eq!(
            kinds(Lang::Toml, "x = \"built = 1\"\ny = 'built = 2'\nz = \"\"\"x \" y\nbuilt = 3\n\"\"\"\nw = '''x ' y\nbuilt = 4\n'''\n"),
            vec![]
        );
    }

    #[test]
    fn longer_identifiers_with_the_same_prefix_do_not_count() {
        for text in [
            "__DATE_X__\n", "MY__DATE__\n", "__DATE__X\n", "x__DATE__\n", "__DATE2__\n", "__TIMEOUT__\n", "__TIMES__\n", "__TIMESTAMP__\n",
            "a__TIME__b\n", "struct __DATE__S;\n", "fn my__DATE__x() {}\n", "0x__DATE__\n",
        ] {
            assert_eq!(kinds(Lang::Rust, text), vec![], "{text:?}");
            assert_eq!(kinds(Lang::C, text), vec![], "{text:?}");
            assert_eq!(kinds(Lang::Asm, text), vec![], "{text:?}");
        }
        for text in ["_ __DATE__ \n", "(__DATE__)\n", "[__DATE__]\n", "->__DATE__\n", "$__DATE__\n"] {
            let want = vec![at(text, "__DATE__", 1, Kind::DateMacro)];
            assert_eq!(kinds(Lang::C, text), want, "{text:?}");
        }
        for text in [
            "rebuilt = \"1\"\n",
            "builtins = \"x\"\n",
            "built_x = 1\n",
            "x_built = 1\n",
            "[dependencies]\nmybuilt = \"1\"\n",
            "[package.metadata]\nbuilt_tools = 1\n",
            "key = \"value\" # built = 1\n",
            "[package.metadata.built]\nx = 1\n",
        ] {
            assert_eq!(kinds(Lang::Toml, text), vec![], "{text:?}");
        }
    }

    #[test]
    fn unfinished_comments_and_strings_mask_to_the_end_without_panicking() {
        assert_eq!(kinds(Lang::Rust, "/* never closed __DATE__"), vec![]);
        assert_eq!(kinds(Lang::Rust, "let s = \"never closed __TIME__"), vec![]);
        assert_eq!(kinds(Lang::Rust, "let s = r###\"never __DATE__"), vec![]);
        assert_eq!(kinds(Lang::C, "/* never __DATE__"), vec![]);
        assert_eq!(kinds(Lang::Asm, "/* __DATE__"), vec![]);
        assert_eq!(kinds(Lang::Toml, "x = \"\"\"never __DATE__"), vec![]);
        assert_eq!(kinds(Lang::Rust, ""), vec![]);
        assert_eq!(live_mask(Lang::Rust, b"").len(), 0);
        assert_eq!(live_mask(Lang::C, b"\\\n").iter().filter(|l| **l).count(), 2);
        assert_eq!(kinds(Lang::Rust, "let x = 1; __DATE_"), vec![], "文本以半个标识符结尾不出事");
        assert_eq!(kinds(Lang::Toml, "[dependencies]\nbuil"), vec![]);
    }

    #[test]
    fn the_live_mask_covers_quotes_raw_strings_and_continuations() {
        let text = &br##"let s = "a/*b*/c//d"; r#"x"y"#; __DATE__"##[..];
        let live_text: String = live_mask(Lang::Rust, text).iter().zip(text).filter(|(l, _)| **l).map(|(_, b)| *b as char).collect();
        assert_eq!(live_text, "let s = ; ; __DATE__", "字符串与原生字符串里的东西都遮掉，伪注释也不搅乱");
        let text = &br##"br#"__DATE__"# x br"__TIME__" y for r in z {} b"__DATE__" __DATE__"##[..];
        let live_text: String = live_mask(Lang::Rust, text).iter().zip(text).filter(|(l, _)| **l).map(|(_, b)| *b as char).collect();
        assert_eq!(live_text, " x  y for r in z {} b __DATE__", "原生字符串整个遮掉；标识符末尾的 r、b 不是它的开头");
        let text = &b"// one \\\n two __DATE__\nint x;"[..];
        assert_eq!(live_mask(Lang::C, text).iter().filter(|l| **l).count(), "int x;".len() + 1);
        let text = &b"@ arm comment\n# gas comment\n#include <x.h>\n#  define A 1\n"[..];
        let live: String = live_mask(Lang::Asm, text).iter().zip(text).filter(|(l, _)| **l).map(|(_, b)| *b as char).collect();
        assert_eq!(live, "\n\n#include <x.h>\n#  define A 1\n");
    }

    #[test]
    fn languages_are_recognised_by_file_name() {
        for (p, want) in [
            ("a.rs", Some(Lang::Rust)),
            ("x/y.rs", Some(Lang::Rust)),
            ("a.c", Some(Lang::C)),
            ("a.h", Some(Lang::C)),
            ("a.cpp", Some(Lang::C)),
            ("a.S", Some(Lang::Asm)),
            ("a.s", Some(Lang::Asm)),
            ("Cargo.toml", Some(Lang::Toml)),
            ("x/Cargo.toml", Some(Lang::Toml)),
            ("a.txt", None),
            ("a", None),
            ("a.rs.bak", None),
            ("Cargo.lock", None),
            ("other.toml", None),
        ] {
            assert_eq!(Lang::of(Path::new(p)), want, "{p}");
        }
    }

    #[test]
    fn the_tree_scan_is_read_only_sorted_and_skips_what_it_must() {
        let root = std::env::temp_dir().join(format!("timestamp-lint-selftest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |rel: &str, body: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, body).unwrap();
        };
        put("b.rs", "const R: &str = __DATE__;\n");
        put("b/z.rs", "__TIME__\n");
        put("a/a.rs", "const A: &str = __DATE__;\n");
        put("a/c.c", "char *s = __DATE__ \" \" __TIME__;\n");
        put("a/x.S", ".ascii __TIME__\n");
        put("a/Cargo.toml", "[dependencies]\nbuilt = \"0.7\"\n");
        put("a/target/build/out.rs", "const B: &str = __DATE__;\n");
        put("a/cargo-target/debug/x.c", "char *d = __DATE__;\n");
        put("a/.build-target/x.rs", "__DATE__\n");
        put("reference/ref.rs", "__DATE__\n");
        put("a/reference/r.c", "__DATE__\n");
        put("timestamp_lint/src/lib.rs", "const N: &str = \"__DATE__\";\n__DATE__\n");
        put("a/notes.md", "__DATE__ built = 1\n");
        put("a/other.toml", "built = \"0.7\"\n");
        put(".git/x.rs", "__DATE__\n");
        std::os::unix::fs::symlink(root.join("a/a.rs"), root.join("a/link.rs")).expect("建符号链接");
        let a_rs = "const A: &str = __DATE__;\n";
        let c_c = "char *s = __DATE__ \" \" __TIME__;\n";
        let x_s = ".ascii __TIME__\n";
        let toml = "[dependencies]\nbuilt = \"0.7\"\n";
        let (al, ac, _) = at(a_rs, "__DATE__", 1, Kind::DateMacro);
        let (cl1, cc1, _) = at(c_c, "__DATE__", 1, Kind::DateMacro);
        let (cl2, cc2, _) = at(c_c, "__TIME__", 1, Kind::TimeMacro);
        let (xl, xc, _) = at(x_s, "__TIME__", 1, Kind::TimeMacro);
        let (tl, tc, _) = at(toml, "built", 1, Kind::BuiltDep);
        let b_rs = "const R: &str = __DATE__;\n";
        let z_rs = "__TIME__\n";
        let report = scan_tree(&root).unwrap();
        assert_eq!(
            report,
            Report {
                hits: vec![
                    Hit { path: "a/Cargo.toml".into(), line: tl, col: tc, kind: Kind::BuiltDep },
                    Hit { path: "a/a.rs".into(), line: al, col: ac, kind: Kind::DateMacro },
                    Hit { path: "a/c.c".into(), line: cl1, col: cc1, kind: Kind::DateMacro },
                    Hit { path: "a/c.c".into(), line: cl2, col: cc2, kind: Kind::TimeMacro },
                    Hit { path: "a/x.S".into(), line: xl, col: xc, kind: Kind::TimeMacro },
                    Hit { path: "b.rs".into(), ..hit("b.rs", b_rs.as_bytes(), b_rs.find("__DATE__").unwrap(), Kind::DateMacro) },
                    Hit { path: "b/z.rs".into(), ..hit("b/z.rs", z_rs.as_bytes(), 0, Kind::TimeMacro) },
                ],
                // a 下四个、b 下一个、根下一个；符号链接不跟
                files: 6,
            }
        );
        let h = &report.hits[1];
        assert_eq!(h.to_string(), format!("a/a.rs:{al}:{ac}: __DATE__（把编译日期编进了产物——可复现构建的大敌）"));
        assert_eq!(h.at(), format!("a/a.rs:{al}:{ac}"));
        assert_eq!(std::fs::read_to_string(root.join("a/a.rs")).unwrap(), a_rs, "只读");
        let _ = std::fs::remove_dir_all(&root);
        assert!(scan_tree(Path::new("/definitely/not/here")).is_err());
        assert!(skip_dir("target") && skip_dir("cargo-target") && skip_dir("build_target") && skip_dir("x.target"));
        assert!(skip_dir("reference") && skip_dir(".git") && skip_dir("timestamp_lint"));
        assert!(!skip_dir("targets") && !skip_dir("mytarget") && !skip_dir("src"));
        assert_eq!(Kind::BuiltDep.to_string(), "built =");
    }

    #[test]
    fn random_bytes_never_panic_and_the_mask_always_has_the_right_length() {
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let alphabet: &[u8] = b"\"'`\\/#*@[](){}=rbc_ \n\tDEXI_builtul";
        for round in 0..3000 {
            let mut bytes = Vec::new();
            for _ in 0..(round % 60) {
                x ^= x >> 12;
                x ^= x << 25;
                x ^= x >> 27;
                bytes.push(alphabet[(x.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % alphabet.len()]);
            }
            bytes.extend_from_slice(b" __DATE__ built = ");
            for lang in [Lang::Rust, Lang::C, Lang::Asm, Lang::Toml] {
                let mask = live_mask(lang, &bytes);
                assert_eq!(mask.len(), bytes.len(), "{lang:?} {bytes:?}");
                let _ = scan("r", lang, &bytes);
            }
        }
    }
}
