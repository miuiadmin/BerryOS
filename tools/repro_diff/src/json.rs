//! 报告的 JSON 写法：自写的最小一套——字符串转义与几个标量，不引外部件。只写不读；输出确定（键的次序
//! 固定、没有多余的空白）。

use std::fmt::Write;
use std::string::String;

/// 把 `s` 写成 JSON 字符串（连引号）接在 `out` 后面：转义引号、反斜杠与控制字符，其余字符原样写出。
pub fn string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// 写一个字符串；没有值写 `null`。
pub fn opt_string(out: &mut String, s: Option<&str>) {
    match s {
        Some(s) => string(out, s),
        None => out.push_str("null"),
    }
}

/// 写一个非负整数。
pub fn number(out: &mut String, n: u64) {
    let _ = write!(out, "{n}");
}

/// 写一个非负整数；没有值写 `null`。
pub fn opt_number(out: &mut String, n: Option<u64>) {
    match n {
        Some(n) => number(out, n),
        None => out.push_str("null"),
    }
}

/// 写 `true` 或 `false`。
pub fn boolean(out: &mut String, b: bool) {
    out.push_str(if b { "true" } else { "false" });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_escaped_and_everything_else_passes_through() {
        let mut out = String::new();
        string(&mut out, "plain");
        assert_eq!(out, "\"plain\"");
        out.clear();
        string(&mut out, "a\"b\\c\n\r\t\u{08}\u{0c}\u{01}\u{1f}");
        assert_eq!(out, "\"a\\\"b\\\\c\\n\\r\\t\\b\\f\\u0001\\u001f\"");
        out.clear();
        string(&mut out, "中文 /路径/é 😀");
        assert_eq!(out, "\"中文 /路径/é 😀\"", "非 ASCII 原样写出，不转义");
        out.clear();
        string(&mut out, "");
        assert_eq!(out, "\"\"");
    }

    #[test]
    fn scalars_have_one_spelling() {
        let mut out = String::new();
        number(&mut out, 0);
        number(&mut out, 4294967296);
        assert_eq!(out, "04294967296");
        out.clear();
        opt_number(&mut out, Some(7));
        opt_number(&mut out, None);
        assert_eq!(out, "7null");
        out.clear();
        boolean(&mut out, true);
        boolean(&mut out, false);
        assert_eq!(out, "truefalse");
        out.clear();
        opt_string(&mut out, Some("x\"y"));
        opt_string(&mut out, None);
        assert_eq!(out, "\"x\\\"y\"null");
    }
}
