//! 文本编辑纯核：键盘字节流 → 焦点输入框里的编辑动作。
//!
//! 输入守护进程把键盘事件译成字节流交给应用：可打印的 ASCII 原样，控制键是
//! 约定码（0x08 退格、0x0A 回车、0x09 Tab、Ctrl 组合 `c & 0x1F`），导航键是
//! xterm 同形的三到四字节 ESC 序列（上、下、右、左 `ESC [ A/B/C/D`，行首、行尾
//! `ESC [ H/F`，删除 `ESC [ 3~`，翻页 `ESC [ 5~`、`ESC [ 6~`）。这里先把字节流
//! 重组成「键」，再把键落成对（文本、光标）的编辑。界面库拿它改焦点输入框的
//! 内容，应用只管「提交」。光标是文本里的字节偏移，永远落在码点边界上。
//!
//! v1 的边界：没有选区（修饰键不上行向序列，Shift 加方向键分不出来）；没有
//! 输入法（非 ASCII 的字进不来这条字节流）。

use crate::desc::InputKind;

/// 重组之后的一个键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// 一个字节：可打印的 ASCII，或是控制码（退格、回车、Tab、Ctrl 组合）。
    Byte(u8),
    Up,
    Down,
    Right,
    Left,
    Home,
    End,
    Delete,
    PageUp,
    PageDown,
}

/// ESC 序列重组器：逐字节喂，返 `None` = 这一字节是序列的一部分、还不到一个键。
/// 光秃秃的一个 Esc（后面跟的不是序列）不成为一个键，下一个字节照常处理。认不出的
/// 序列（带参数的也在内）吃到收尾字节整段丢，不把里面的字节当成字符。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeySeq {
    st: u8,
}

const ST_IDLE: u8 = 0;
const ST_ESC: u8 = 1;
const ST_CSI: u8 = 2; // ESC [ 之后
const ST_TILDE: u8 = 3; // ESC [ 3 之后，等 ~
const ST_PGUP: u8 = 5; // ESC [ 5 之后，等 ~
const ST_PGDN: u8 = 6; // ESC [ 6 之后，等 ~
const ST_SS3: u8 = 7; // ESC O 之后
const ST_PARAMS: u8 = 8; // 序列里见了参数或中间字节：认不出，吃到收尾字节整段丢

impl KeySeq {
    pub const fn new() -> Self {
        KeySeq { st: ST_IDLE }
    }

    /// 喂一个字节。
    pub fn push(&mut self, c: u8) -> Option<Key> {
        use Key::*;
        let (st, out) = match (self.st, c) {
            (ST_IDLE, 0x1B) => (ST_ESC, None),
            (ST_IDLE, _) => (ST_IDLE, Some(Byte(c))),
            // Esc 后面不是序列：Esc 不成键，这一字节照常。
            (ST_ESC, b'[') => (ST_CSI, None),
            (ST_ESC, b'O') => (ST_SS3, None),
            (ST_ESC, _) => (ST_IDLE, Some(Byte(c))),
            (ST_CSI, b'A') => (ST_IDLE, Some(Up)),
            (ST_CSI, b'B') => (ST_IDLE, Some(Down)),
            (ST_CSI, b'C') => (ST_IDLE, Some(Right)),
            (ST_CSI, b'D') => (ST_IDLE, Some(Left)),
            (ST_CSI, b'H') => (ST_IDLE, Some(Home)),
            (ST_CSI, b'F') => (ST_IDLE, Some(End)),
            (ST_CSI, b'3') => (ST_TILDE, None),
            (ST_CSI, b'5') => (ST_PGUP, None),
            (ST_CSI, b'6') => (ST_PGDN, None),
            // 序列里见了参数或中间字节（0x20 到 0x3F：别的数字、分号一类，`ESC [ 2~`、
            // `ESC [ 1 ; 5 D` 都是）：认不出，吃到收尾字节为止整段丢。
            (ST_CSI | ST_SS3 | ST_TILDE | ST_PGUP | ST_PGDN, 0x20..=0x3F) => (ST_PARAMS, None),
            (ST_SS3, b'H') => (ST_IDLE, Some(Home)),
            (ST_SS3, b'F') => (ST_IDLE, Some(End)),
            (ST_TILDE, b'~') => (ST_IDLE, Some(Delete)),
            (ST_PGUP, b'~') => (ST_IDLE, Some(PageUp)),
            (ST_PGDN, b'~') => (ST_IDLE, Some(PageDown)),
            // 带参数的浪线序列（`ESC [ 3 ; 5 ~`）到浪线：整段丢。
            (ST_PARAMS, b'~') => (ST_IDLE, None),
            // 收尾字节（0x40 到 0x7E）：整段丢；参数还没完就接着吃。
            (ST_PARAMS, 0x20..=0x3F) => (ST_PARAMS, None),
            (ST_PARAMS, 0x40..=0x7E) => (ST_IDLE, None),
            // 半截序列里又来一个 Esc：那一截丢掉，从新序列起收。
            (_, 0x1B) => (ST_ESC, None),
            // 序列里来了别的字节（控制码一类）：这一截丢掉，这一字节也不当键。
            (_, _) => (ST_IDLE, None),
        };
        self.st = st;
        out
    }
}

/// 一个键落过之后的样子。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAct {
    /// 没有焦点输入框，或这个键在这里无事可做。
    Ignored,
    /// 文本或光标变了，要重画。
    Changed,
    /// 单行输入框上按了回车：文本没动，由应用决定提交什么。
    Submitted,
}

const BS: u8 = 0x08;
const LF: u8 = 0x0A;
const CR: u8 = 0x0D;

/// 输入框给编辑的约束（界面库从 Input、Edit 的属性取）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// 字节数帽：写满不再收。
    pub cap: usize,
    /// 输入类型：数字框只收数字与小数点。
    pub kind: InputKind,
    /// 行数帽：1 = 单行（回车是提交）；0 = 多行、不限行数；别的数 = 多行、至多这么多行。
    pub max_lines: u32,
    /// 只读：什么键都不落。
    pub readonly: bool,
}

/// 把一个键落进文本。`buf[..*len]` 是文本（UTF-8），`*caret` 是光标的字节偏移，
/// `lim` 是这个输入框的约束。
///
/// ```text
/// 可打印字符   插在光标处（数字框只收数字与小数点；满了不收）
/// 退格 / 删除  抹掉光标前 / 后的一个码点
/// 左 / 右      光标挪一个码点；行首 / 行尾键挪到本行的两头
/// 上 / 下      多行：挪到上一行 / 下一行的同一列；单行：等同行首 / 行尾
/// 回车         多行：换行（行数到了帽不换）；单行：提交
/// Ctrl+A / E   行首 / 行尾；Ctrl+D 删后；Ctrl+U 抹到行首；Ctrl+K 抹到行尾
/// ```
/// 多行 Edit 的命中几何（paint 记录、输入侧消费）。行模型（`plan_lines`/行高/滚动）
/// 依赖文本引擎测量，输入侧无法独立复现——paint 每帧把可视行的 y 区间与字节范围写进
/// 这里，`Release` 的 (x, y) 据此选行、再在行内按 x 选字节。此前只传 x：点第二行左端
/// 会选中首行 0。
pub const EDIT_GEO_SLOTS: usize = 4;
pub const EDIT_GEO_ROWS: usize = crate::TEXT_INLINE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditGeoRow {
    /// 行顶/行底（绝对像素，含 EDIT_ROW0 与滚动后的行偏移）。
    pub y0: i32,
    pub y1: i32,
    /// 该行在文本里的字节范围 [start, end)。
    pub start: u16,
    pub end: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditGeo {
    pub node: crate::desc::NodeId,
    /// 文本区左边与宽度（绝对像素）——行内 x→字节的换算基准。
    pub zone_x: i32,
    pub zone_w: i32,
    pub rows: [EditGeoRow; EDIT_GEO_ROWS],
    pub rows_n: u8,
}

impl EditGeo {
    /// y 落在哪一行：返 (行号, start, end)。
    pub fn row_at(&self, y: i32) -> Option<(usize, usize, usize)> {
        let mut i = 0usize;
        while i < self.rows_n as usize {
            let r = self.rows[i];
            if y >= r.y0 && y < r.y1 {
                return Some((i, r.start as usize, r.end as usize));
            }
            i += 1;
        }
        None
    }
}

pub fn edit(buf: &mut [u8], len: &mut usize, caret: &mut usize, lim: Limits, key: Key) -> KeyAct {
    if lim.readonly {
        return KeyAct::Ignored;
    }
    let cap = lim.cap.min(buf.len());
    let single = lim.max_lines == 1;
    // 字节帽截断必须落在 UTF-8 边界：此前 `*len.min(cap)` 把 3 字节的"中"硬截成 2，
    // 容量没变却回写了残缺序列且不标脏（后续键返回 Ignored）。截断真改了内容 → 按
    // Changed 交付，让调用方重存并标脏。帽本身仍按字节计（与 TEXT_INLINE 同单位）。
    let len_before = *len;
    if *len > cap {
        *len = cap;
        while *len > 0 && *len < buf.len() && (buf[*len] & 0xC0) == 0x80 {
            *len -= 1;
        }
    }
    let truncated = *len < len_before;
    *caret = snap(*caret, buf, *len);
    let act = match key {
        Key::Byte(c) if (0x20..=0x7E).contains(&c) => {
            if lim.kind == InputKind::Number && !c.is_ascii_digit() && c != b'.' {
                return KeyAct::Ignored;
            }
            insert(buf, len, caret, cap, &[c])
        }
        Key::Byte(BS) => erase(buf, len, caret, prev_start(buf, *caret), *caret),
        Key::Delete | Key::Byte(0x04) => erase(buf, len, caret, *caret, next_end(buf, *caret, *len)),
        Key::Byte(LF | CR) => {
            if single {
                KeyAct::Submitted
            } else if lim.max_lines != 0 && line_count(buf, *len) >= lim.max_lines as usize {
                KeyAct::Ignored
            } else {
                insert(buf, len, caret, cap, &[LF])
            }
        }
        Key::Left => {
            let to = prev_start(buf, *caret);
            moved(caret, to)
        }
        Key::Right => {
            let to = next_end(buf, *caret, *len);
            moved(caret, to)
        }
        Key::Home | Key::Byte(0x01) => {
            let to = line_start(buf, *caret);
            moved(caret, to)
        }
        Key::End | Key::Byte(0x05) => {
            let to = line_end(buf, *caret, *len);
            moved(caret, to)
        }
        Key::Up | Key::Down => {
            if !single {
                vertical(buf, *len, caret, key == Key::Up)
            } else if key == Key::Up {
                let to = line_start(buf, *caret);
                moved(caret, to)
            } else {
                let to = line_end(buf, *caret, *len);
                moved(caret, to)
            }
        }
        Key::Byte(0x15) => {
            let to = line_start(buf, *caret);
            erase(buf, len, caret, to, *caret)
        }
        Key::Byte(0x0B) => {
            let to = line_end(buf, *caret, *len);
            erase(buf, len, caret, *caret, to)
        }
        // Tab（0x09）、别的控制码、翻页：输入框里无事可做。
        Key::Byte(_) | Key::PageUp | Key::PageDown => KeyAct::Ignored,
    };
    if truncated && act == KeyAct::Ignored {
        KeyAct::Changed
    } else {
        act
    }
}

/// 光标落到码点边界上（落在续字节上就退到那个码点的开头），并夹进文本范围。
fn snap(caret: usize, buf: &[u8], len: usize) -> usize {
    let mut c = caret.min(len);
    while c > 0 && c < len && (buf[c] & 0xC0) == 0x80 {
        c -= 1;
    }
    c
}

/// 一个码点的字节数（按首字节的前几位数；续字节当单字节）。
pub fn cp_step(b: u8) -> usize {
    match b {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 1,
    }
}

/// 光标前一个码点的开头。
fn prev_start(buf: &[u8], caret: usize) -> usize {
    let mut i = caret.saturating_sub(1);
    while i > 0 && (buf[i] & 0xC0) == 0x80 {
        i -= 1;
    }
    i
}

/// 光标后一个码点的末尾（上限不含）。
fn next_end(buf: &[u8], caret: usize, len: usize) -> usize {
    if caret >= len {
        return len;
    }
    caret.saturating_add(cp_step(buf[caret])).min(len)
}

/// 光标所在那一行的开头。
fn line_start(buf: &[u8], caret: usize) -> usize {
    let mut i = caret;
    while i > 0 && buf[i - 1] != LF {
        i -= 1;
    }
    i
}

/// 光标所在那一行的末尾（换行符之前）。
fn line_end(buf: &[u8], caret: usize, len: usize) -> usize {
    let mut i = caret;
    while i < len && buf[i] != LF {
        i += 1;
    }
    i
}

fn moved(caret: &mut usize, to: usize) -> KeyAct {
    if to == *caret {
        KeyAct::Ignored
    } else {
        *caret = to;
        KeyAct::Changed
    }
}

/// 把 `bytes` 插在光标处；满了不收（`cap` 已在入口夹到 `buf.len()`）。
fn insert(buf: &mut [u8], len: &mut usize, caret: &mut usize, cap: usize, bytes: &[u8]) -> KeyAct {
    if bytes.len() > cap.saturating_sub(*len) {
        return KeyAct::Ignored;
    }
    buf.copy_within(*caret..*len, *caret + bytes.len());
    buf[*caret..*caret + bytes.len()].copy_from_slice(bytes);
    *caret += bytes.len();
    *len += bytes.len();
    KeyAct::Changed
}

/// 抹掉 `[a, b)`；光标在 `b` 之后跟着前移，否则落到 `a`。
fn erase(buf: &mut [u8], len: &mut usize, caret: &mut usize, a: usize, b: usize) -> KeyAct {
    if a >= b {
        return KeyAct::Ignored;
    }
    buf.copy_within(b..*len, a);
    *len -= b - a;
    *caret = if *caret > b { *caret - (b - a) } else { a };
    KeyAct::Changed
}

/// 多行：挪到上一行 / 下一行的同一列（列按码点数；那一行短就停在它的行尾）。
fn vertical(buf: &[u8], len: usize, caret: &mut usize, up: bool) -> KeyAct {
    let cur = line_start(buf, *caret);
    if up {
        if cur == 0 {
            return KeyAct::Ignored;
        }
        let target = line_start(buf, cur - 1);
        *caret = advance_column(buf, target, line_end(buf, target, len), count_cps(&buf[cur..*caret]));
    } else {
        let end = line_end(buf, *caret, len);
        if end >= len {
            return KeyAct::Ignored;
        }
        let target = end + 1;
        *caret = advance_column(buf, target, line_end(buf, target, len), count_cps(&buf[cur..*caret]));
    }
    KeyAct::Changed
}

/// 文本的行数（末行没有换行符也算一行）。
fn line_count(buf: &[u8], len: usize) -> usize {
    1 + buf[..len].iter().filter(|&&b| b == LF).count()
}

fn count_cps(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&b| (b & 0xC0) != 0x80).count()
}

/// 从 `from` 起数 `col` 个码点，停在行尾 `end` 之前。
fn advance_column(buf: &[u8], from: usize, end: usize, col: usize) -> usize {
    let mut i = from;
    let mut n = 0;
    while i < end && n < col {
        i = next_end(buf, i, end);
        n += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个带光标的文本：`|` 的位置是光标。缓冲区 64 字节，文本之外是空位。
    fn t(s: &str) -> (Vec<u8>, usize, usize) {
        let (a, b) = s.split_once('|').unwrap();
        let text = format!("{a}{b}").into_bytes();
        let mut buf = vec![0u8; 64];
        buf[..text.len()].copy_from_slice(&text);
        (buf, text.len(), a.len())
    }

    fn run(s: &str, keys: &[Key], multiline: bool) -> (String, KeyAct) {
        let (mut buf, mut len, mut caret) = t(s);
        let mut last = KeyAct::Ignored;
        for k in keys {
            last = edit(&mut buf, &mut len, &mut caret, lim(InputKind::Text, multiline), *k);
        }
        (format!("{}|{}", String::from_utf8_lossy(&buf[..caret]), String::from_utf8_lossy(&buf[caret..len])), last)
    }

    /// 约束：64 字节，多行不限行数（`multiline` 为假 = 单行）。
    fn lim(kind: InputKind, multiline: bool) -> Limits {
        Limits { cap: 64, kind, max_lines: if multiline { 0 } else { 1 }, readonly: false }
    }

    fn keys(s: &[u8]) -> Vec<Key> {
        let mut seq = KeySeq::new();
        s.iter().filter_map(|&c| seq.push(c)).collect()
    }

    /// 容量收紧到字节中间不得截出残缺 UTF-8："中"(3B) 在 cap=2 下整码点退出，
    /// 截断按 Changed 交付（调用方重存并标脏），且原文仍能无损解码。
    #[test]
    fn cap_truncation_lands_on_utf8_boundary_and_reports_change() {
        let mut buf = vec![0u8; 64];
        let text = "中".as_bytes();
        buf[..text.len()].copy_from_slice(text);
        let mut len = text.len();
        let mut caret = len;
        let tight = Limits { cap: 2, kind: InputKind::Text, max_lines: 1, readonly: false };
        let act = edit(&mut buf, &mut len, &mut caret, tight, Key::Right);
        assert_eq!(act, KeyAct::Changed, "truncation changed the content even though the key did nothing");
        assert_eq!(len, 0, "a 3-byte code point never survives a 2-byte cap as a fragment");
        assert_eq!(caret, 0);
        assert!(std::str::from_utf8(&buf[..len]).is_ok());
        // Already within the cap: no spurious Changed.
        let (mut buf, mut len, mut caret) = t("ab|");
        let act = edit(&mut buf, &mut len, &mut caret, Limits { cap: 2, ..lim(InputKind::Text, false) }, Key::Right);
        assert_eq!(act, KeyAct::Ignored, "no truncation, no change");
    }

    #[test]
    fn sequence_reassembly() {
        assert_eq!(keys(b"ab"), vec![Key::Byte(b'a'), Key::Byte(b'b')]);
        assert_eq!(keys(b"\x1b[D\x1b[C"), vec![Key::Left, Key::Right]);
        assert_eq!(keys(b"\x1b[A\x1b[B\x1b[H\x1b[F"), vec![Key::Up, Key::Down, Key::Home, Key::End]);
        assert_eq!(keys(b"\x1b[3~\x1b[5~\x1b[6~"), vec![Key::Delete, Key::PageUp, Key::PageDown]);
        assert_eq!(keys(b"\x1bOH\x1bOF"), vec![Key::Home, Key::End]);
        // 光秃秃的 Esc 不成键，下一个字节照常；连按两下 Esc 第二下是一个不成事的字节。
        assert_eq!(keys(b"\x1bx"), vec![Key::Byte(b'x')]);
        assert_eq!(keys(b"\x1b\x1b"), vec![Key::Byte(0x1B)]);
        // 认不出的序列整段丢掉：插入键、别的收尾字母。
        assert_eq!(keys(b"\x1b[2~q"), vec![Key::Byte(b'q')]);
        assert_eq!(keys(b"\x1b[Zw"), vec![Key::Byte(b'w')]);
        // 带参数的序列（别的终端里 Ctrl 加方向键、Ctrl 加删除键的样子）：分号前后都不当成字符。
        assert_eq!(keys(b"\x1b[1;5Dq"), vec![Key::Byte(b'q')]);
        assert_eq!(keys(b"\x1b[3;5~q"), vec![Key::Byte(b'q')]);
        assert_eq!(keys(b"\x1b[15~2"), vec![Key::Byte(b'2')]);
        // 半截序列里又来一个 Esc：那一截丢掉，新序列照常。
        assert_eq!(keys(b"\x1b[\x1b[D"), vec![Key::Left]);
        // 半截序列里来了控制码：这一截丢掉，控制码也不当键。
        assert_eq!(keys(b"\x1b[\nb"), vec![Key::Byte(b'b')]);
        // 半截序列来了别的字节：丢掉，不把浪线当字符。
        assert_eq!(keys(b"\x1b[3x"), vec![]);
        // 半截序列跨喂也认得。
        let mut seq = KeySeq::new();
        assert_eq!(seq.push(0x1B), None);
        assert_eq!(seq.push(b'['), None);
        assert_eq!(seq.push(b'D'), Some(Key::Left));
    }

    #[test]
    fn typing_inserts_at_the_caret() {
        assert_eq!(run("hel|lo", &[Key::Byte(b'X')], false), ("helX|lo".into(), KeyAct::Changed));
        assert_eq!(run("|", &[Key::Byte(b'a'), Key::Byte(b'b')], false), ("ab|".into(), KeyAct::Changed));
        // 满了不收。
        let (mut buf, _, mut caret) = t("|");
        let mut len = 64usize;
        assert_eq!(edit(&mut buf, &mut len, &mut caret, lim(InputKind::Text, false), Key::Byte(b'a')), KeyAct::Ignored);
        assert_eq!(len, 64);
    }

    #[test]
    fn number_field_only_takes_digits() {
        let (mut buf, mut len, mut caret) = t("|");
        for c in b"1a2.5x" {
            edit(&mut buf, &mut len, &mut caret, lim(InputKind::Number, false), Key::Byte(*c));
        }
        assert_eq!(&buf[..len], b"12.5");
    }

    #[test]
    fn erase_moves_caret() {
        assert_eq!(run("hel|lo", &[Key::Byte(BS)], false), ("he|lo".into(), KeyAct::Changed));
        assert_eq!(run("hel|lo", &[Key::Delete], false), ("hel|o".into(), KeyAct::Changed));
        assert_eq!(run("|abc", &[Key::Byte(BS)], false), ("|abc".into(), KeyAct::Ignored));
        assert_eq!(run("abc|", &[Key::Delete], false), ("abc|".into(), KeyAct::Ignored));
        // 删掉的光标后面一段，光标跟着前移。
        let (mut buf, mut len, mut caret) = t("ab|cdef");
        assert_eq!(edit(&mut buf, &mut len, &mut caret, lim(InputKind::Text, false), Key::Byte(0x0B)), KeyAct::Changed);
        assert_eq!((String::from_utf8_lossy(&buf[..len]).into_owned(), caret), ("ab".into(), 2));
    }

    #[test]
    fn arrows_and_line_ends() {
        assert_eq!(run("ab|cd", &[Key::Left, Key::Left, Key::Left], false), ("|abcd".into(), KeyAct::Ignored));
        assert_eq!(run("ab|cd", &[Key::Right, Key::Right, Key::Right], false), ("abcd|".into(), KeyAct::Ignored));
        assert_eq!(run("ab|cd", &[Key::Home], false), ("|abcd".into(), KeyAct::Changed));
        assert_eq!(run("ab|cd", &[Key::End], false), ("abcd|".into(), KeyAct::Changed));
        // 单行：上、下等同行首、行尾。
        assert_eq!(run("ab|cd", &[Key::Up], false), ("|abcd".into(), KeyAct::Changed));
        assert_eq!(run("ab|cd", &[Key::Down], false), ("abcd|".into(), KeyAct::Changed));
        // Ctrl 组合。
        assert_eq!(run("ab|cd", &[Key::Byte(0x01)], false), ("|abcd".into(), KeyAct::Changed));
        assert_eq!(run("ab|cd", &[Key::Byte(0x05)], false), ("abcd|".into(), KeyAct::Changed));
        assert_eq!(run("ab|cd", &[Key::Byte(0x15)], false), ("|cd".into(), KeyAct::Changed));
    }

    #[test]
    fn enter_submits_or_breaks_the_line() {
        assert_eq!(run("ab|", &[Key::Byte(LF)], false), ("ab|".into(), KeyAct::Submitted));
        assert_eq!(run("ab|", &[Key::Byte(CR)], false), ("ab|".into(), KeyAct::Submitted));
        assert_eq!(run("ab|cd", &[Key::Byte(LF)], true), ("ab\n|cd".into(), KeyAct::Changed));
        // 多行里的行首、行尾、上下。
        assert_eq!(run("ab\ncd|ef\ngh", &[Key::Home], true), ("ab\n|cdef\ngh".into(), KeyAct::Changed));
        assert_eq!(run("ab\ncd|ef\ngh", &[Key::End], true), ("ab\ncdef|\ngh".into(), KeyAct::Changed));
        assert_eq!(run("ab\ncd|ef\ngh", &[Key::Up], true), ("ab|\ncdef\ngh".into(), KeyAct::Changed));
        assert_eq!(run("ab\nc|def", &[Key::Up], true), ("a|b\ncdef".into(), KeyAct::Changed));
        assert_eq!(run("ab|\ncdef", &[Key::Down], true), ("ab\ncd|ef".into(), KeyAct::Changed));
        // 上一行短：停在他的行尾。
        assert_eq!(run("a\nlong|er", &[Key::Up], true), ("a|\nlonger".into(), KeyAct::Changed));
        assert_eq!(run("ab|", &[Key::Up], true), ("ab|".into(), KeyAct::Ignored));
        assert_eq!(run("ab|", &[Key::Down], true), ("ab|".into(), KeyAct::Ignored));
    }

    #[test]
    fn caret_steps_by_codepoint() {
        // 「汉」占三个字节：左右键一步跨过整个字，退格抹掉整个字。
        let (mut buf, mut len, mut caret) = t("a汉|字");
        assert_eq!(edit(&mut buf, &mut len, &mut caret, lim(InputKind::Text, false), Key::Left), KeyAct::Changed);
        assert_eq!(caret, 1);
        assert_eq!(edit(&mut buf, &mut len, &mut caret, lim(InputKind::Text, false), Key::Right), KeyAct::Changed);
        assert_eq!(caret, 4);
        assert_eq!(edit(&mut buf, &mut len, &mut caret, lim(InputKind::Text, false), Key::Byte(BS)), KeyAct::Changed);
        assert_eq!((String::from_utf8_lossy(&buf[..len]).into_owned(), caret), ("a字".into(), 1));
        // 光标落在续字节上（外面写进来的）：退到那个码点的开头。
        let (mut buf, mut len, _) = t("汉|字");
        let mut caret = 2usize;
        assert_eq!(edit(&mut buf, &mut len, &mut caret, lim(InputKind::Text, false), Key::Byte(b'x')), KeyAct::Changed);
        assert_eq!(String::from_utf8_lossy(&buf[..len]), "x汉字");
    }

    #[test]
    fn readonly_and_line_cap_are_honoured() {
        // 只读：什么键都不落。
        let (mut buf, mut len, mut caret) = t("ab|");
        let ro = Limits { readonly: true, ..lim(InputKind::Text, true) };
        for k in [Key::Byte(b'x'), Key::Byte(BS), Key::Byte(LF), Key::Left, Key::Home, Key::Byte(0x15)] {
            assert_eq!(edit(&mut buf, &mut len, &mut caret, ro, k), KeyAct::Ignored, "{k:?}");
        }
        assert_eq!((&buf[..len], caret), (&b"ab"[..], 2));
        // 行数帽：两行的编辑框，第三行换不出来；字照常插。
        let two = Limits { max_lines: 2, ..lim(InputKind::Text, true) };
        let (mut buf, mut len, mut caret) = t("|");
        assert_eq!(edit(&mut buf, &mut len, &mut caret, two, Key::Byte(LF)), KeyAct::Changed);
        assert_eq!(edit(&mut buf, &mut len, &mut caret, two, Key::Byte(LF)), KeyAct::Ignored, "already two lines");
        assert_eq!(edit(&mut buf, &mut len, &mut caret, two, Key::Byte(b'a')), KeyAct::Changed);
        // 行首退格抹掉换行、回到一行之后又能换行。
        assert_eq!(edit(&mut buf, &mut len, &mut caret, two, Key::Byte(0x01)), KeyAct::Changed);
        assert_eq!(edit(&mut buf, &mut len, &mut caret, two, Key::Byte(BS)), KeyAct::Changed);
        assert_eq!(edit(&mut buf, &mut len, &mut caret, two, Key::Byte(LF)), KeyAct::Changed);
        // 行数帽是 1 的编辑框与单行输入框同律：回车是提交。
        let (mut buf, mut len, mut caret) = t("ab|");
        assert_eq!(edit(&mut buf, &mut len, &mut caret, lim(InputKind::Text, false), Key::Byte(LF)), KeyAct::Submitted);
        assert_eq!(edit(&mut buf, &mut len, &mut caret, Limits { max_lines: 1, ..lim(InputKind::Text, true) }, Key::Byte(LF)), KeyAct::Submitted);
    }

    #[test]
    fn tab_and_pages_do_nothing() {
        assert_eq!(run("ab|", &[Key::Byte(0x09), Key::PageUp, Key::PageDown, Key::Byte(0x1B)], false), ("ab|".into(), KeyAct::Ignored));
    }

    /// 约束里的 `cap` 大于调用方 `buf.len()` 时，光标停在文本中间插入仍须按 `buf.len()` 封顶，
    /// 不能因为 `caret + 1 <= buf.len()` 放行而在 `copy_within` 里越界 panic。
    #[test]
    fn insert_in_middle_respects_buf_len_when_cap_exceeds_buf() {
        let big_cap = Limits { cap: 64, kind: InputKind::Text, max_lines: 0, readonly: false };
        let mut buf = *b"abcd";
        let (mut len, mut caret) = (4usize, 2usize);
        assert_eq!(edit(&mut buf, &mut len, &mut caret, big_cap, Key::Byte(b'x')), KeyAct::Ignored);
        assert_eq!(edit(&mut buf, &mut len, &mut caret, big_cap, Key::Byte(LF)), KeyAct::Ignored);
        assert_eq!((&buf[..len], caret), (&b"abcd"[..], 2));
        // 尚余 1 字节时可插一次，满后第二次在中间再插须拒。
        let mut buf2 = *b"abc\0";
        let (mut len2, mut caret2) = (3usize, 1usize);
        assert_eq!(edit(&mut buf2, &mut len2, &mut caret2, big_cap, Key::Byte(b'x')), KeyAct::Changed);
        assert_eq!((&buf2[..len2], caret2), (&b"axbc"[..], 2));
        assert_eq!(edit(&mut buf2, &mut len2, &mut caret2, big_cap, Key::Byte(b'y')), KeyAct::Ignored);
        assert_eq!((&buf2[..len2], caret2), (&b"axbc"[..], 2));
    }
}
