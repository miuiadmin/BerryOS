//! 最小 JSON 读法：对象、数组、含转义的字符串、数字、`true`、`false`、`null`。
//! 只读不写（发射另有 [`crate::cyclonedx_json`]）。严格按 RFC 8259 的子集：
//! 尾随非空白即拒、字符串里的裸控制字符即拒、数字不许前导零与 `+`、嵌套
//! 深度超过 [`MAX_DEPTH`] 即拒——坏输入返回 [`ParseError`]，不 panic。

/// 嵌套深度帽：递归下降的读法要防深嵌套把栈打穿。
pub const MAX_DEPTH: usize = 128;

/// JSON 值。对象保序；重复键各自保留，取值取第一个。
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// `null`。
    Null,
    /// `true` 或 `false`。
    Bool(bool),
    /// 数字，留原文以便判「是不是整数」。
    Number(String),
    /// 字符串，转义已解。
    Str(String),
    /// 数组。
    Arr(Vec<Value>),
    /// 对象。
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// 对象里第一个叫 `key` 的成员；不是对象或没有这个键返回 `None`。
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(members) => members.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    /// 字符串本体；不是字符串返回 `None`。
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    /// 数组本体；不是数组返回 `None`。
    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
            _ => None,
        }
    }
    /// 是不是对象。
    pub fn is_obj(&self) -> bool {
        matches!(self, Value::Obj(_))
    }
}

/// 读不下去时的位置与原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// 出错字节在输入里的偏移。
    pub offset: usize,
    /// 原因。
    pub message: &'static str,
}

/// 读一份完整的 JSON 文本；值的后面只许跟空白。
pub fn parse(text: &str) -> Result<Value, ParseError> {
    let mut r = Reader { s: text.as_bytes(), i: 0, depth: 0 };
    r.ws();
    let v = r.value()?;
    r.ws();
    if r.i != r.s.len() {
        return Err(r.err("值的后面有非空白"));
    }
    Ok(v)
}

struct Reader<'a> {
    s: &'a [u8],
    i: usize,
    depth: usize,
}

impl<'a> Reader<'a> {
    fn err(&self, message: &'static str) -> ParseError {
        ParseError { offset: self.i, message }
    }
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }
    /// 吃掉一个字面量；不像就不动位置。
    fn lit(&mut self, word: &str) -> bool {
        if self.s[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, byte: u8) -> Result<(), ParseError> {
        if self.peek() == Some(byte) {
            self.i += 1;
            Ok(())
        } else {
            Err(self.err("缺期望的符号"))
        }
    }
    fn digits(&mut self) -> usize {
        let start = self.i;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        self.i - start
    }
    fn value(&mut self) -> Result<Value, ParseError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.err("嵌套过深"));
        }
        let v = match self.peek() {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => self.string().map(Value::Str),
            Some(b't') if self.lit("true") => Ok(Value::Bool(true)),
            Some(b'f') if self.lit("false") => Ok(Value::Bool(false)),
            Some(b'n') if self.lit("null") => Ok(Value::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.err("值的起点不合")),
            None => Err(self.err("提前到尾")),
        };
        self.depth -= 1;
        v
    }
    fn object(&mut self) -> Result<Value, ParseError> {
        self.i += 1;
        let mut members = Vec::new();
        self.ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(Value::Obj(members));
        }
        loop {
            self.ws();
            let key = self.string()?;
            self.ws();
            self.expect(b':')?;
            self.ws();
            let v = self.value()?;
            members.push((key, v));
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Value::Obj(members));
                }
                _ => return Err(self.err("对象的成员后面缺 , 或 }")),
            }
        }
    }
    fn array(&mut self) -> Result<Value, ParseError> {
        self.i += 1;
        let mut items = Vec::new();
        self.ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(Value::Arr(items));
        }
        loop {
            self.ws();
            items.push(self.value()?);
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(Value::Arr(items));
                }
                _ => return Err(self.err("数组的元素后面缺 , 或 ]")),
            }
        }
    }
    fn number(&mut self) -> Result<Value, ParseError> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        match self.peek() {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(self.err("整数部分不合")),
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            if self.digits() == 0 {
                return Err(self.err("小数部分缺数字"));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if self.digits() == 0 {
                return Err(self.err("指数缺数字"));
            }
        }
        // 起点与途中只放过 ASCII 数字与符号，这里的切片必然是合法 UTF-8。
        Ok(Value::Number(String::from_utf8_lossy(&self.s[start..self.i]).into_owned()))
    }
    fn hex4(&mut self) -> Result<u32, ParseError> {
        let mut v = 0u32;
        for _ in 0..4 {
            let byte = self.peek().ok_or_else(|| self.err("\\u 没写完"))?;
            let digit = (byte as char).to_digit(16).ok_or_else(|| self.err("\\u 里不是十六进制"))?;
            v = v * 16 + digit;
            self.i += 1;
        }
        Ok(v)
    }
    fn string(&mut self) -> Result<String, ParseError> {
        self.expect(b'"')?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let byte = self.peek().ok_or_else(|| self.err("字符串没闭合"))?;
            match byte {
                b'"' => {
                    self.i += 1;
                    break;
                }
                b'\\' => {
                    self.i += 1;
                    let esc = self.peek().ok_or_else(|| self.err("转义没写完"))?;
                    self.i += 1;
                    match esc {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let cp = if (0xd800..=0xdbff).contains(&hi) {
                                // 高代理后面必须紧跟一个 `\u` 低代理，合成一个增补平面码点。
                                if !self.lit("\\u") {
                                    return Err(self.err("高代理后面缺低代理"));
                                }
                                let lo = self.hex4()?;
                                if !(0xdc00..=0xdfff).contains(&lo) {
                                    return Err(self.err("高代理后面缺低代理"));
                                }
                                0x10000 + ((hi - 0xd800) << 10) + (lo - 0xdc00)
                            } else if (0xdc00..=0xdfff).contains(&hi) {
                                return Err(self.err("落单的低代理"));
                            } else {
                                hi
                            };
                            let c = char::from_u32(cp).ok_or_else(|| self.err("\\u 不是合法码点"))?;
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return Err(self.err("不认识的转义")),
                    }
                }
                0x00..=0x1f => return Err(self.err("字符串里有裸控制字符")),
                _ => {
                    out.push(byte);
                    self.i += 1;
                }
            }
        }
        String::from_utf8(out).map_err(|_| ParseError { offset: 0, message: "字符串不是合法的 UTF-8" })
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_DEPTH, ParseError, Value, parse};

    #[test]
    fn reads_every_value_kind_with_whitespace_and_nesting() {
        let v = parse(r#" {"a": [1, -2.5e3, "s", true, false, null], "o": {"k": []}, "dup": 1, "dup": 2} "#).unwrap();
        assert_eq!(v.get("a").unwrap().as_arr().unwrap().len(), 6);
        assert_eq!(v.get("a").unwrap().as_arr().unwrap()[1], Value::Number("-2.5e3".into()));
        assert!(v.get("o").unwrap().get("k").unwrap().as_arr().unwrap().is_empty());
        assert_eq!(v.get("dup").unwrap(), &Value::Number("1".into()), "重复键取第一个");
        assert!(v.is_obj() && v.get("没有").is_none() && v.as_str().is_none());
    }

    #[test]
    fn decodes_escapes_including_surrogate_pairs() {
        let v = parse(r#""a\"b\\\/\b\f\n\r\t\u4e2d\ud800\udc00""#).unwrap();
        assert_eq!(v.as_str().unwrap(), "a\"b\\/\u{08}\u{0c}\n\r\t\u{4e2d}\u{10000}");
        // 非 ASCII 的原样字节原样留。
        assert_eq!(parse("\"中\"").unwrap().as_str().unwrap(), "中");
    }

    #[test]
    fn number_grammar_is_strict() {
        for (text, want) in [("0", "0"), ("-0", "-0"), ("1e3", "1e3"), ("-2.5E-2", "-2.5E-2"), ("12", "12")] {
            assert_eq!(parse(text).unwrap(), Value::Number(want.into()), "{text}");
        }
        for bad in ["01", "+1", ".5", "1.", "-", "1e", "1e+", "NaN", "--1", "0x10"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn rejects_malformed_input_without_panicking() {
        for bad in [
            "", "  ", "{", "}", "[", "[1,]", "{\"a\":1,}", "{\"a\" 1}", "{\"a\"}", "{a:1}", "{'a':1}", "[1 2]", "\"abc", "\"\\x\"",
            "\"\\u12\"", "\"\\u12gz\"", "\"\\ud800\"", "\"\\udc00\"", "\"\\ud800\\u0041\"", "\"a\nb\"", "tru", "nul", "truex", "nullx",
            "{\"a\":1}x", "1 2", "1,",
        ] {
            let e = parse(bad).unwrap_err();
            assert!(e.offset <= bad.len(), "{bad:?} -> {e:?}");
        }
        assert_eq!(parse("{\"a\":1} x").unwrap_err(), ParseError { offset: 8, message: "值的后面有非空白" });
    }

    #[test]
    fn nesting_depth_is_capped() {
        // 最里层的值落在第 MAX_DEPTH 层：合法。
        let deep = format!("{}1{}", "[".repeat(MAX_DEPTH - 1), "]".repeat(MAX_DEPTH - 1));
        assert!(parse(&deep).is_ok());
        let deep_obj = format!("{}0{}", "{\"a\":".repeat(MAX_DEPTH - 1), "}".repeat(MAX_DEPTH - 1));
        assert!(parse(&deep_obj).is_ok());
        // 再深一层即拒。
        let over = format!("{}1{}", "[".repeat(MAX_DEPTH), "]".repeat(MAX_DEPTH));
        assert_eq!(parse(&over).unwrap_err().message, "嵌套过深");
        let over_obj = format!("{}0{}", "{\"a\":".repeat(MAX_DEPTH), "}".repeat(MAX_DEPTH));
        assert_eq!(parse(&over_obj).unwrap_err().message, "嵌套过深");
    }
}
