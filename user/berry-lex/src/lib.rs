//! berry-lex —— bsh 词法单源纯函数面（bsh v2.5 引号与统一分词器刀，刀谱
//! .agents/plans/2026-11-21-bsh引号与统一分词器v2.5刀实施设计.md 契约 L；
//! `;`/词首 `#`/`$0` 三面承
//! .agents/plans/2026-11-22-bsh脚本执行与分号注释刀实施设计.md 域1）。
//! 单遍零回溯扫描产扁平 Item 流：Word〔Piece 段列——字面/引号/变量
//! provenance 逐段携带，混合词 `"$V"x`/`a"b c"d 的 POSIX 逐段语义免二次
//! 改造〕＋Op〔`&&`/`||`/`|`/`>`/`>>`/`;`，**仅未引号区识别**〕＋Sep〔未
//! 引号空白原字节保留——render 保距的载体〕＋词首 `#` 注释至行尾（XCU
//! 2.3 规则 8——仅词首起注释，词中/闭引号续词 `#` 是字面）；配三视图纯
//! 函数与 strip_bg 引号/注释感知版。bsh（musl 独立小工作区 path 依赖）
//! 与 3.0 bsh-syntax 共用的词法层单源——本扫描核即 3.0 Lexer 词法层子集
//! （同核两层消费，禁平行第二套扫描器）。
//!
//! `cfg_attr(not(test), no_std)` + `extern crate alloc`（berry-jobs/
//! berry-complete/berry-poll 镜像形态）：库本体 no_std（workspace
//! none-target 全量构建可编），test 构建放开 std 仅为测试挂具；std 消费侧
//! （bsh，musl target）alloc 由 std 提供。零 syscall/零 IO/零 unsafe。
//! host 测试经 justfile test-host 显式行跑。
//!
//! 反注入纪律（脊，docs/shell设计 操作符识别纪律的引号外化保持法）：六族
//! 操作符只在未引号区成 token；展开产物永为数据——fields 的无引号展开只
//! 分裂字段、永不产 Op（`P=a|b` 后 `echo $P` 的 items 零 Op）。
//!
//! 五件原语：
//! - [`lex`]：单遍扫描 → Item 流（词首 `#` 注释丢弃至行尾；未闭合引号
//!   `Err(UnclosedQuote)`）；
//! - [`strip_bg`]：行尾独立 `&` 剥离（引号/注释感知——引号区内与词首
//!   `#` 注释内尾 `&` 不剥；`&` 在词首注释之前照剥：`a & # c` 返回
//!   `("a", true)`；零引号且零词首 `#` 输入与 berry-jobs 原盲版逐字节同——
//!   盲版本体已于 2026-11-24 随 bsh 全栈遗漏清偿刀删除，剥离律单源在此）；
//! - [`render`]：剥引号＋`$NAME`/`$?`/`$!`/`$0` 展开**不分词**保距（bsh
//!   expand 扫描律字节级移植——无引号输入下逐字节恒等，恒等契约执法点）；
//! - [`fields`]：argv 视图（无引号展开按空白分裂＋邻接粘连＋Op 融合字面
//!   并入——`a>|b` 段名 `a>`、`a | b > c` 段参 `>,c` 保距）；
//! - [`word_texts`]：剥引号不展开（Var/Status/Bang/Arg0 还源文本
//!   `$NAME`/`$?`/`$!`/`$0` 字面——unset 名域/赋值名检测消费）。
//!
//! 简单命令头助手：[`assignment_of`]、[`is_assignment_word`]、
//! [`assignment_of_word`]、[`split_assignments`]、[`unsupported_redirect`]、
//! [`command_head`]——bsh 的赋值前缀切分、内建身份与余文、不受支持重定向
//! 形的单源（Item 流上的零展开或单点展开纯函数；bsh 是 bin-only crate 无
//! host 测，故落本 crate 机测）。

#![cfg_attr(not(test), no_std)]
extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::string::ToString;
use alloc::vec::Vec;

/// 链（含顺序 `;`）/管道/重定向操作符（仅未引号区识别——引号内字节全是数据）。
/// 字面文本由 [`Op::text`] 派生（render/fields 融合的单源）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// `&&`：前段成功才执行。
    And,
    /// `||`：前段失败才执行。
    Or,
    /// `|`：管道。
    Pipe,
    /// `>`：重定向（覆盖写）。
    Redirect,
    /// `>>`：重定向（追加写）。
    Append,
    /// `;`：顺序执行（无条件闸——POSIX 2.9.3 顺序表；`;;`＝两枚，case
    /// 语法挂 3.0）。
    Semicolon,
}

impl Op {
    /// 源文本字面（maximal munch 识别的逆派生）。
    pub fn text(self) -> &'static str {
        match self {
            Op::And => "&&",
            Op::Or => "||",
            Op::Pipe => "|",
            Op::Redirect => ">",
            Op::Append => ">>",
            Op::Semicolon => ";",
        }
    }
}

/// 引号 provenance（词内逐段携带——`Piece` 的属主字段）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quote {
    /// 未引号（展开拆词、操作符/空白语法位生效）。
    None,
    /// 单引号（一切字面——含 `$` 与操作符字节）。
    Single,
    /// 双引号（`$NAME`/`$?`/`$!` 展开禁分词＋仅 `\$` `\"` `\\` 三转义）。
    Double,
}

/// 词内一段（provenance 逐段携带）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    /// 字面段。`text` 为剥引号后的字节（双引号转义已还原）；空引号 `""`/
    /// `''` 落 `text: ""`＋quote 非 None——fields 空字段保留的标记载体。
    Lit {
        /// 字面字节。
        text: String,
        /// 段的引号 provenance。
        quote: Quote,
    },
    /// `$NAME`（Single 区不产此形——那里 `$` 是字面）。
    Var {
        /// 变量名（`[A-Za-z_][A-Za-z0-9_]*` 贪名扫描产物）。
        name: String,
        /// 段的引号 provenance。
        quote: Quote,
    },
    /// `$?`（上一命令状态码）。
    Status {
        /// 段的引号 provenance。
        quote: Quote,
    },
    /// `$!`（最后一次后台作业号；未设＝<0 → 展开空串，镜像 bg_last 语义）。
    Bang {
        /// 段的引号 provenance。
        quote: Quote,
    },
    /// `$0`（shell 名——交互="bsh"、脚本=脚本名；$1..$n 位置参数挂
    /// 3.0，余数字维持 `$` 字面。Single 区不产此形——那里 `$` 是字面）。
    Arg0 {
        /// 段的引号 provenance。
        quote: Quote,
    },
}

/// 词（相邻无 Sep 的 Piece 并入同 Word——POSIX 相邻拼接）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    /// 段列（源序）。
    pub pieces: Vec<Piece>,
}

/// Item 流元素（扁平——嵌套结构属 3.0 Parser 域，本层不前渗）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// 词。
    Word(Word),
    /// 操作符（仅未引号区产出）。
    Op(Op),
    /// 未引号空白（原字节保留——render 保距的载体）。
    Sep(String),
}

/// 词法产物（扁平 Item 流）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lexed {
    /// Item 流（源序）。
    pub items: Vec<Item>,
}

/// 词法错误（单行拒——bsh 打 `bsh: unclosed quote`＋status 2；续行 3.0
/// berry-line）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LexError {
    /// 行尾仍在引号区内（单/双引号未闭合）。
    UnclosedQuote,
}

/// 三态机内部态（Single/Double 内一切字节字面化或产展开段；Double 内
/// `\` 有转义旗语义）。
#[derive(Clone, Copy, PartialEq)]
enum State {
    Normal,
    Single,
    Double,
}

/// 词法输出积攒器。落序纪律：Sep 先于其后词内首段（源序）；Op/空白断词；
/// 字面游程按引号态切段（provenance 逐段）。引号区内容旗：空引号 `""`/`''`
/// 闭区时补 `Lit{"",q}` 空段标记（fields 空字段保留的载体），有内容则不补
/// ——`"$V"` 单 Var 段干净形态。
#[derive(Default)]
struct Out {
    items: Vec<Item>,
    pieces: Vec<Piece>,
    lit: String,
    lit_q: Option<Quote>,
    sep: String,
    region_content: bool,
}

impl Out {
    /// 物化当前字面游程为 Lit 段（空游程且开着也物化）。
    fn lit_flush(&mut self) {
        if let Some(q) = self.lit_q.take() {
            self.pieces.push(Piece::Lit {
                text: core::mem::take(&mut self.lit),
                quote: q,
            });
        }
    }
    /// 引号开区：落 pending Sep＋清内容旗（不开字面游程——首段由内容 lazy 开）。
    fn region_open(&mut self) {
        self.sep_flush();
        self.region_content = false;
    }
    /// 引号闭区：物化字面游程；区内零内容补 `Lit{"",q}` 空段（空引号语义）。
    fn region_close(&mut self, q: Quote) {
        self.lit_flush();
        if !self.region_content {
            self.pieces.push(Piece::Lit {
                text: String::new(),
                quote: q,
            });
        }
    }
    /// 开一段字面游程。词内容到达先落 pending Sep（源序：Sep 先于其后词内
    /// 首段）。
    fn lit_begin(&mut self, q: Quote) {
        self.sep_flush();
        self.region_content = true;
        if self.lit_q != Some(q) {
            self.lit_flush();
            self.lit_q = Some(q);
        }
    }
    /// 追加字面字节（同引号态续游程、异态/闭态切段——provenance 逐段）。
    fn lit_push(&mut self, s: &str, q: Quote) {
        self.lit_begin(q);
        self.lit.push_str(s);
    }
    fn sep_flush(&mut self) {
        if !self.sep.is_empty() {
            self.items
                .push(Item::Sep(core::mem::take(&mut self.sep)));
        }
    }
    /// 断词（物化字面游程＋落 Word；Sep 不动——空白游程续积）。
    fn word_end(&mut self) {
        self.lit_flush();
        if !self.pieces.is_empty() {
            self.items.push(Item::Word(Word {
                pieces: core::mem::take(&mut self.pieces),
            }));
        }
    }
    /// 空白（Normal 态）：断词＋积累 Sep 原字节。
    fn ws(&mut self, s: &str) {
        self.word_end();
        self.sep.push_str(s);
    }
    /// 操作符（Normal 态）：断词断 Sep，Op 自成 Item。
    fn op(&mut self, op: Op) {
        self.word_end();
        self.sep_flush();
        self.items.push(Item::Op(op));
    }
    /// 词首谓词（Normal 态 `#` 注释判）：无开字面游程且无已积词段——
    /// `#` 仅词首起注释（XCU 2.3 规则 8）。ws()/op() 断词清段（`a ;
    /// # c` 操作符后注释、`a # c` 空白后注释）；词中字面（`a#b`）/闭
    /// 引号续词（`"x"#y`）/展开段后（`$A#b`）游程或段在——`#` 落词中
    /// 为字面。
    fn at_word_start(&self) -> bool {
        self.lit_q.is_none() && self.pieces.is_empty()
    }
    /// 展开段（Var/Status/Bang）：断 Sep 断字面游程，Piece 入当前词；区内
    /// 产段计为引号区内容（`"$V"` 不补空段）。
    fn piece(&mut self, p: Piece) {
        self.sep_flush();
        self.lit_flush();
        self.region_content = true;
        self.pieces.push(p);
    }
    fn finish(mut self) -> Vec<Item> {
        self.word_end();
        self.sep_flush();
        self.items
    }
}

/// ASCII 空白字节集（`char::is_whitespace` 的 ASCII 子集；多字节空白走
/// 解 char 支路——Sep 集冻结 `char::is_whitespace`，与现 split_whitespace/
/// trim 同集，零漂优先）。
fn is_ascii_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | 0x0B | 0x0C | b'\r' | b'\n')
}

/// `$` 四形扫描（Normal/Double 共用——bsh expand 扫描律同形：`$NAME` 贪名、
/// `$?`/`$!`/`$0` 单点、`$` 后非上述字符（或行尾）字面一字节）。返回消费
/// 后的下标。
fn scan_dollar(line: &str, b: &[u8], i: usize, quote: Quote, out: &mut Out) -> usize {
    if i + 1 < b.len() {
        let c = b[i + 1];
        if c == b'?' {
            out.piece(Piece::Status { quote });
            return i + 2;
        }
        if c == b'!' {
            out.piece(Piece::Bang { quote });
            return i + 2;
        }
        if c == b'0' {
            // 数字零臂（$0 shell 名）；$1..$n 挂 3.0——余数字落 `$` 字面臂。
            out.piece(Piece::Arg0 { quote });
            return i + 2;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            // 贪名扫描：[A-Za-z_][A-Za-z0-9_]*（替换产物不重扫——纯数据）。
            let st = i + 1;
            let mut j = i + 2;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            out.piece(Piece::Var {
                name: line[st..j].to_string(),
                quote,
            });
            return j;
        }
    }
    out.lit_push("$", quote);
    i + 1
}

/// 单遍零回溯词法扫描：`line` → 扁平 Item 流。三态状态机：
/// - 单引号区内一切字节字面（含 `"`、`\`、`$` 与操作符字节——Op 永不在
///   区内产出）；
/// - 双引号区内 `$NAME`/`$?`/`$!` 四形产 Piece（含 $0） 携 Double（展开禁分词——
///   fields 视图执法）、仅 `\$` `\"` `\\` 三转义（其余 `\x` 双字节字面）、
///   `'` 与空白字面（引号内空白不是 Sep——`"a b"` 单词）；
/// - 未引号 `\` ＝字面字节（v2.5 裁决 4——恒等契约优先，今日 `echo a\b`
///   输出 `a\b` 零漂；行尾孤立 `\` 亦字面；POSIX 转义挂 3.0）；
/// - 空白积累 Sep；maximal munch 算符：`&&`→And、`||`→Or、`>>`→Append、
///   单 `>`→Redirect、单 `|`→Pipe、单 `;`→Semicolon（`;;`＝两枚——case
///   挂 3.0）；单 `&` 非尾缀＝词内字面字节（尾缀剥离归 strip_bg 上游）；
/// - 词首 `#`（[`Out`] 词首谓词——行首/未引号空白/操作符后）起注释丢弃
///   至行尾（XCU 2.3 规则 8 先于规则 9）；词中 `a#b`/闭引号续词 `"x"#y`/
///   展开段后 `$A#b` 的 `#` 是字面；单行输入与 3.0 State::Comment 第四态
///   零差（多行注释挂 3.0）；
/// - 多字节 UTF-8 解 char 归类（连续字节 ≥0x80 不撞 ASCII 语法位；Normal
///   态 Unicode 空白如 U+3000 同入 Sep）；
/// - 相邻无 Sep 的 Piece 并入同 Word（POSIX 相邻拼接）。
/// EOL 处 Single/Double 未闭 → `Err(UnclosedQuote)`。
pub fn lex(line: &str) -> Result<Lexed, LexError> {
    let b = line.as_bytes();
    let mut out = Out::default();
    let mut state = State::Normal;
    let mut i = 0usize;
    while i < b.len() {
        // 多字节 UTF-8：解 char 后按态归类。
        if b[i] >= 0x80 {
            let ch = line[i..].chars().next().unwrap();
            let end = i + ch.len_utf8();
            if state == State::Normal && ch.is_whitespace() {
                out.ws(&line[i..end]);
            } else {
                out.lit_push(&line[i..end], quote_of(state));
            }
            i = end;
            continue;
        }
        let c = b[i];
        match state {
            State::Single => {
                if c == b'\'' {
                    out.region_close(Quote::Single);
                    state = State::Normal;
                } else {
                    out.lit_push(&line[i..i + 1], Quote::Single);
                }
                i += 1;
            }
            State::Double => {
                if c == b'\\' {
                    // 仅 \$ \" \\ 三转义；其余 \x 双字节字面（本字节先行，
                    // 下一字节走常态并入同游程）。
                    if i + 1 < b.len() && matches!(b[i + 1], b'$' | b'"' | b'\\') {
                        out.lit_push(&line[i + 1..i + 2], Quote::Double);
                        i += 2;
                    } else {
                        out.lit_push("\\", Quote::Double);
                        i += 1;
                    }
                } else if c == b'"' {
                    out.region_close(Quote::Double);
                    state = State::Normal;
                    i += 1;
                } else if c == b'$' {
                    i = scan_dollar(line, b, i, Quote::Double, &mut out);
                } else {
                    // 其余一切（含 ' 与空白）字面。
                    out.lit_push(&line[i..i + 1], Quote::Double);
                    i += 1;
                }
            }
            State::Normal => {
                if is_ascii_ws(c) {
                    out.ws(&line[i..i + 1]);
                    i += 1;
                } else if c == b'\'' {
                    out.region_open();
                    state = State::Single;
                    i += 1;
                } else if c == b'"' {
                    out.region_open();
                    state = State::Double;
                    i += 1;
                } else if c == b'$' {
                    i = scan_dollar(line, b, i, Quote::None, &mut out);
                } else if c == b'&' {
                    if i + 1 < b.len() && b[i + 1] == b'&' {
                        out.op(Op::And);
                        i += 2;
                    } else {
                        // 单 & 词内字面（尾缀归 strip_bg 上游）。
                        out.lit_push("&", Quote::None);
                        i += 1;
                    }
                } else if c == b'|' {
                    if i + 1 < b.len() && b[i + 1] == b'|' {
                        out.op(Op::Or);
                        i += 2;
                    } else {
                        out.op(Op::Pipe);
                        i += 1;
                    }
                } else if c == b'>' {
                    if i + 1 < b.len() && b[i + 1] == b'>' {
                        out.op(Op::Append);
                        i += 2;
                    } else {
                        out.op(Op::Redirect);
                        i += 1;
                    }
                } else if c == b';' {
                    // 顺序执行算符（无条件闸——与 &&/|| 短路族相对）。
                    out.op(Op::Semicolon);
                    i += 1;
                } else if c == b'#' && out.at_word_start() {
                    // 词首注释至行尾：丢弃余字节（break 只出 Normal 态
                    // ——EOL 未闭错检零改；单行输入与 3.0 第四态零差）。
                    break;
                } else {
                    out.lit_push(&line[i..i + 1], Quote::None);
                    i += 1;
                }
            }
        }
    }
    if state != State::Normal {
        return Err(LexError::UnclosedQuote);
    }
    Ok(Lexed {
        items: out.finish(),
    })
}

fn quote_of(state: State) -> Quote {
    match state {
        State::Normal => Quote::None,
        State::Single => Quote::Single,
        State::Double => Quote::Double,
    }
}

/// 行尾独立单 `&` 剥离（引号/注释感知版——语料自 berry-jobs 盲版整迁；盲版
/// 本体已于 2026-11-24 删除，本函数是剥离律单源）。返回契约与原盲版逐字节
/// 同：false 返**原文切片**（零漂）、true 返
/// 剥后 trim 口径、循环剥、len 1 裸 `&` 停、前字符 `&` 停。差别仅在引号
/// 区与词首注释区——尾 `&` 在引号区内/注释内不剥。零引号且零词首 `#` 输入
/// 下盲/感知版等价（良构引号区尾恒是闭引号字节非 `&`；唯未闭合引号行尾
/// `&` 落区内——该行随后 lex 亦 `UnclosedQuote` 拒，错误面零契约）。
///
/// 引号三形：`echo "a" &`→(`echo "a"`, true)、`echo "&"`→原文 false、
/// `echo "a&`→原文 false（未闭合区内尾 `&` 不剥）。
/// 注释形（2026-11-22 刀）：`# … &`→原文 false（整行注释＝前台无操作
/// POSIX 形——注释内尾 `&` 不剥）；`a#b &`/`"x"#y &` 照剥（词中/闭引号
/// 续词 `#` 非注释）。`&` 在词首注释之前照剥：`a & # c`→(`a`, true)、
/// `run x & # y`→(`run x`, true)——先按 lex 同律的词首判截掉词首注释，再走
/// 剥离环。
pub fn strip_bg(line: &str) -> (&str, bool) {
    // `#` 是 ASCII——`line[..cut]` 的切点恒为字符边界。整行注释与注释内尾
    // `&`（`# … &`、`run x # y &`）截后无尾 `&`，照旧不剥。
    let cut = comment_start(line).unwrap_or(line.len());
    let mut rest = line[..cut].trim();
    let mut bg = false;
    loop {
        let b = rest.as_bytes();
        // len 1 裸 `&` 不剥；前字符为 `&` 即停（`&&` 尾形交链分组）；尾 `&`
        // 须在引号区外（三态扫描——与 lex 状态机同律：未引号 `\` 是字面、
        // 不转义引号）。
        if b.len() >= 2
            && b[b.len() - 1] == b'&'
            && b[b.len() - 2] != b'&'
            && ends_outside_quotes(rest)
        {
            // `&` 是 ASCII——字节切位即字符边界，安全。
            rest = rest[..b.len() - 1].trim_end();
            bg = true;
        } else {
            break;
        }
    }
    if bg {
        (rest, true)
    } else {
        (line, false)
    }
}

/// 词首判口径（[`scan`] 用）：Conservative 是 [`ends_outside_quotes`] 的原判
/// ——单 `&` 亦作算符字节、多字节不断词，逐字节保持；LexAligned 与 lex 状态
/// 机同律——单 `&` 是词内字面、`&&` 才断词，Unicode 空白断词。
#[derive(Clone, Copy, PartialEq)]
enum WordRule {
    Conservative,
    LexAligned,
}

/// 三态扫描：返回 (首个词首 `#` 的字节下标或 None, 末字节是否在引号区外)。
/// 遇词首 `#` 即停并返区外 false（其后视同区内）；未闭合引号末字节视为区内。
fn scan(s: &str, rule: WordRule) -> (Option<usize>, bool) {
    let b = s.as_bytes();
    let mut state = State::Normal;
    let mut word_start = true;
    let mut i = 0usize;
    while i < b.len() {
        match state {
            State::Normal if rule == WordRule::LexAligned && b[i] >= 0x80 => {
                // 多字节解 char（字节级取长——不切片，无字符边界 panic 面）。
                let mut end = i + 1;
                while end < b.len() && (b[end] & 0xC0) == 0x80 {
                    end += 1;
                }
                match core::str::from_utf8(&b[i..end]) {
                    Ok(w) => match w.chars().next() {
                        Some(ch) => {
                            word_start = ch.is_whitespace();
                            i += ch.len_utf8();
                        }
                        None => i += 1,
                    },
                    Err(_) => {
                        word_start = false;
                        i += 1;
                    }
                }
                continue;
            }
            State::Normal => match b[i] {
                b'\'' => {
                    state = State::Single;
                    word_start = false;
                }
                b'"' => {
                    state = State::Double;
                    word_start = false;
                }
                b'#' if word_start => return (Some(i), false),
                c if is_ascii_ws(c) => word_start = true,
                b'&' if rule == WordRule::Conservative => word_start = true,
                b'&' => {
                    if i + 1 < b.len() && b[i + 1] == b'&' {
                        word_start = true;
                        i += 1;
                    } else {
                        word_start = false;
                    }
                }
                b'|' | b'>' | b';' => word_start = true,
                _ => word_start = false,
            },
            State::Single => {
                if b[i] == b'\'' {
                    state = State::Normal;
                    // 闭引号续词——# 落词中为字面。
                    word_start = false;
                }
            }
            State::Double => {
                if b[i] == b'\\' {
                    i += 1; // 转义吃下一字节
                } else if b[i] == b'"' {
                    state = State::Normal;
                    word_start = false; // 闭引号续词
                }
            }
        }
        i += 1;
    }
    (None, state == State::Normal)
}

/// 行末字节是否在引号区外（三态扫描的 Conservative 口径；双引号内 `\` 跳下
/// 一字节；未闭合引号 → 末字节视为区内 → false；词首 `#` 后余文视同区内
/// → false——注释截停，注释内尾 `&` 不剥）。词首旗是 strip_bg 侧近似判：
/// 行首/未引号空白/`&|>;` 字节后为词首，引号开闭与其余词内容字节续词——
/// 单 `&` 在 lex 律是词内字面，此处并入算符字节集（保守偏差：`a&#b &` 判
/// 注释不剥——少剥不误剥，注释误启只余前台无操作面）。
fn ends_outside_quotes(s: &str) -> bool {
    scan(s, WordRule::Conservative).1
}

/// 首个词首注释 `#` 的字节下标（lex 同律词首判——与 [`lex`] 的 `#` 注释
/// 判同口径；引号区内与词中 `#` 不算）。
fn comment_start(s: &str) -> Option<usize> {
    scan(s, WordRule::LexAligned).0
}

/// 三视图渲染注入：变量表（**后见者胜**——镜像 bsh get_var rev-find）、
/// `$?` 值、`$!` 值（<0＝未设 → 展开空串，镜像 bg_last 语义）、`$0` shell 名（交互="bsh"/脚本=脚本名——ARG0 装配）。
pub struct Vars<'a> {
    /// 变量表（同名取最后一次出现）。
    pub table: &'a [(String, String)],
    /// `$?` 状态码。
    pub status: i32,
    /// `$!` 后台作业号（未设传负值）。
    pub bang: i32,
    /// `$0` shell 名（交互="bsh"、脚本=脚本名——bsh ARG0 static 装配；
    /// vars 表不注入 "0" 名——防 env/export 面污染，2026-11-22 刀 D9）。
    pub arg0: &'a str,
}

fn lookup<'a>(table: &'a [(String, String)], name: &str) -> Option<&'a str> {
    table.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// 视图一 render：剥引号＋`$NAME`/`$?`/`$!`/`$0` 按 Piece 展开且**不分词**
/// 保距——Sep 原字节、Op 字面文本、引号剥除、双引号转义已还原。bsh
/// expand 扫描律字节级移植（未定义空串、贪名扫描、`$` 后非上述字符字面、
/// UTF-8 透传、替换产物不重扫）。**无引号输入下与 bsh expand 逐字节恒等**
/// （恒等契约执法点——echo/赋值/export 值域/not-found 消息消费）。
pub fn render(items: &[Item], vars: &Vars) -> String {
    let mut out = String::new();
    for item in items {
        match item {
            Item::Sep(s) => out.push_str(s),
            Item::Op(op) => out.push_str(op.text()),
            Item::Word(w) => {
                for p in &w.pieces {
                    match p {
                        Piece::Lit { text, .. } => out.push_str(text),
                        Piece::Var { name, .. } => {
                            if let Some(v) = lookup(vars.table, name) {
                                out.push_str(v);
                            }
                        }
                        Piece::Status { .. } => {
                            out.push_str(&vars.status.to_string());
                        }
                        Piece::Bang { .. } => {
                            // 未设（<0）展开空串——镜像 bg_last 语义。
                            if vars.bang >= 0 {
                                out.push_str(&vars.bang.to_string());
                            }
                        }
                        Piece::Arg0 { .. } => {
                            out.push_str(vars.arg0);
                        }
                    }
                }
            }
        }
    }
    out
}

/// 字段积攒器（fields/word_texts 共用骨架——Sep 断字段、Op 融合、无引号
/// 展开分裂、空字段保留四律同源；两视图只差贡献段）。
#[derive(Default)]
struct Fields {
    out: Vec<String>,
    cur: Option<String>,
    cur_quoted: bool,
}

impl Fields {
    /// 贡献一段文本：quoted 段必落字段（空引号保空字段）；未引号空段不
    /// 开字段（lex 不产未引号空 Lit，防御性保留）。
    fn seg(&mut self, s: &str, quoted: bool) {
        if quoted {
            self.cur_quoted = true;
        }
        if s.is_empty() && !quoted {
            return;
        }
        self.cur.get_or_insert_with(String::new).push_str(s);
    }
    /// 无引号展开值的字段分裂：空白游程断字段、非空白游程并入/起字段
    /// （内部分裂断字段、边界片与相邻字面段粘连——POSIX §2.6.5 邻接律）。
    fn split_val(&mut self, val: &str) {
        let mut run = String::new();
        for ch in val.chars() {
            if ch.is_whitespace() {
                if !run.is_empty() {
                    let r = core::mem::take(&mut run);
                    self.seg(&r, false);
                }
                self.close();
            } else {
                run.push(ch);
            }
        }
        if !run.is_empty() {
            let r = run;
            self.seg(&r, false);
        }
    }
    /// 展开段贡献（按 provenance 分道：quoted 不分词整段并入）。
    fn push_expansion(&mut self, val: &str, quote: Quote) {
        if quote == Quote::None {
            self.split_val(val);
        } else {
            self.seg(val, true);
        }
    }
    fn close(&mut self) {
        if let Some(f) = self.cur.take() {
            // 空字段保留：含 quoted 段的空字段保留（空引号语义）；纯无引号
            // 展开致空的字段丢弃（`$空` 消词）。
            if !f.is_empty() || self.cur_quoted {
                self.out.push(f);
            }
        }
        self.cur_quoted = false;
    }
    fn finish(mut self) -> Vec<String> {
        self.close();
        self.out
    }
}

/// 视图二 fields：argv 产位——Sep 断字段；字段内 Piece 串接（Lit 逐字、
/// Var/Status/Bang/Arg0 展开值），仅 quote==None 的展开值按空白分裂；Op 融合
/// 为字面文本并入无 Sep 邻接字段（无开字段则起字段——`a>|b` 管道组一段名
/// `a>`、`a | b > c` 二段参 `[>,c]` 保距）。纯无引号展开致空的字段丢弃、
/// 含 quoted Piece 的空字段保留（空引号——argv 收空串）。
pub fn fields(items: &[Item], vars: &Vars) -> Vec<String> {
    let mut fb = Fields::default();
    for item in items {
        match item {
            Item::Sep(_) => fb.close(),
            Item::Op(op) => {
                let t = op.text();
                fb.seg(t, false);
            }
            Item::Word(w) => {
                for p in &w.pieces {
                    match p {
                        Piece::Lit { text, quote } => {
                            fb.seg(text, *quote != Quote::None);
                        }
                        Piece::Var { name, quote } => {
                            let v = lookup(vars.table, name).unwrap_or("");
                            fb.push_expansion(v, *quote);
                        }
                        Piece::Status { quote } => {
                            let v = vars.status.to_string();
                            fb.push_expansion(&v, *quote);
                        }
                        Piece::Bang { quote } => {
                            let v = if vars.bang >= 0 {
                                vars.bang.to_string()
                            } else {
                                String::new()
                            };
                            fb.push_expansion(&v, *quote);
                        }
                        Piece::Arg0 { quote } => {
                            fb.push_expansion(vars.arg0, *quote);
                        }
                    }
                }
            }
        }
    }
    fb.finish()
}

/// 视图三 word_texts：剥引号、Var/Status/Bang/Arg0 **还原源文本**（`$NAME`/
/// `$?`/`$!`/`$0` 字面）不展开。字段切分/Op 融合/空字段保留三律与 fields 同
/// 源（unset 名列/export 分类/赋值名检测消费——`unset $A` 字面名 `$A`
/// 零漂、`unset 'A'` 剥引号新增可用）。
pub fn word_texts(items: &[Item]) -> Vec<String> {
    let mut fb = Fields::default();
    for item in items {
        match item {
            Item::Sep(_) => fb.close(),
            Item::Op(op) => {
                let t = op.text();
                fb.seg(t, false);
            }
            Item::Word(w) => {
                for p in &w.pieces {
                    match p {
                        Piece::Lit { text, quote } => {
                            fb.seg(text, *quote != Quote::None);
                        }
                        Piece::Var { name, quote } => {
                            let mut s = String::from("$");
                            s.push_str(name);
                            fb.seg(&s, *quote != Quote::None);
                        }
                        Piece::Status { quote } => {
                            fb.seg("$?", *quote != Quote::None);
                        }
                        Piece::Bang { quote } => {
                            fb.seg("$!", *quote != Quote::None);
                        }
                        Piece::Arg0 { quote } => {
                            fb.seg("$0", *quote != Quote::None);
                        }
                    }
                }
            }
        }
    }
    fb.finish()
}

/// `NAME=VALUE` 赋值形检测：`[A-Za-z_][A-Za-z0-9_]*=` 前缀 → Some((名, 名后
/// 余文))。`echo X=1` 不匹配（名后非 `=`——扫描停在空格）。纯字节扫描。
pub fn assignment_of(s: &str) -> Option<(&str, &str)> {
    let b = s.as_bytes();
    if b.is_empty() || !(b[0].is_ascii_alphabetic() || b[0] == b'_') {
        return None;
    }
    let mut j = 1;
    while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
        j += 1;
    }
    if j < b.len() && b[j] == b'=' {
        Some((&s[..j], &s[j + 1..]))
    } else {
        None
    }
}

/// 赋值词判（POSIX 2.9.1：仅由未引号 `name=` 起头的词）。
pub fn is_assignment_word(w: &Word) -> bool {
    match w.pieces.first() {
        Some(Piece::Lit { text, quote }) if *quote == Quote::None => assignment_of(text).is_some(),
        _ => false,
    }
}

/// 赋值词取值：名取首段前缀，值是首段余文加首词余段经 render 的单次展开。
pub fn assignment_of_word(w: &Word, vars: &Vars) -> Option<(String, String)> {
    let Piece::Lit { text, quote } = w.pieces.first()? else {
        return None;
    };
    if *quote != Quote::None {
        return None;
    }
    let (name, lit_rest) = assignment_of(text)?;
    let mut pieces: Vec<Piece> = Vec::with_capacity(w.pieces.len());
    if !lit_rest.is_empty() {
        pieces.push(Piece::Lit {
            text: lit_rest.to_string(),
            quote: Quote::None,
        });
    }
    pieces.extend(w.pieces[1..].iter().cloned());
    Some((
        name.to_string(),
        render(&[Item::Word(Word { pieces })], vars),
    ))
}

/// 简单命令的赋值前缀切分（纯语法，零展开）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignSplit<'a> {
    /// 首词非赋值形（或组空）。
    None,
    /// 赋值词后紧跟操作符（紧邻或隔一个空白）：值域吃整段余文的旧语义保持。
    Legacy,
    /// 赋值词组直到组尾：纯赋值，全部落表。
    Bare,
    /// count 个赋值词（下标 0、2、4……）之后是命令词；tail 自命令词起。
    Prefix { count: usize, tail: &'a [Item] },
}

/// 赋值前缀四分类（输入约定：两端 Sep 剥离过的组，首项是词或操作符）。
/// `echo hi` 是 None；`A=1`、`A=1 B=2` 是 Bare；`P=a|b`、`A=1 > f`、
/// `A=1 | cat` 是 Legacy；`A=1 cmd`、`A=1 B=2 cmd x y`、`A=1 cmd > f` 是
/// Prefix。
pub fn split_assignments(items: &[Item]) -> AssignSplit<'_> {
    let mut i = 0usize;
    loop {
        match items.get(i) {
            Some(Item::Word(w)) if is_assignment_word(w) => match items.get(i + 1) {
                None => return AssignSplit::Bare,
                Some(Item::Op(_)) => return AssignSplit::Legacy,
                Some(Item::Sep(_)) => match items.get(i + 2) {
                    None => return AssignSplit::Bare,
                    Some(Item::Op(_)) => return AssignSplit::Legacy,
                    Some(Item::Word(_)) => i += 2,
                    // 空白后紧邻空白：lex 结构性不产（游程并入同一 Sep），防御按前缀处理。
                    Some(_) => {
                        return AssignSplit::Prefix { count: i / 2 + 1, tail: &items[i + 2..] }
                    }
                },
                // 词后紧邻词：lex 结构性不产（相邻 Piece 并入同词），防御按前缀处理。
                Some(Item::Word(_)) => {
                    return AssignSplit::Prefix { count: i / 2 + 1, tail: &items[i + 1..] }
                }
            },
            _ => {
                return if i == 0 {
                    AssignSplit::None
                } else {
                    AssignSplit::Prefix { count: i / 2, tail: &items[i..] }
                }
            }
        }
    }
}

/// 不受支持的重定向形（纯语法，只看未引号区），左起首命中：重定向族 Op 的
/// 紧邻前词是全 ASCII 数字的未引号字面词（POSIX io_number，如 `2>`、`2>>`）
/// 或恰为未引号字面 `&`（bash 合流形 `&>`、`&>>`）→ 返回该形原文；未引号
/// Lit 段含 `<` → 返回 "<"。展开产物与引号内字节是数据，不报。
pub fn unsupported_redirect(items: &[Item]) -> Option<String> {
    let literal_word = |w: &Word| -> Option<String> {
        let mut s = String::new();
        for p in &w.pieces {
            let Piece::Lit { text, quote } = p else {
                return None;
            };
            if *quote != Quote::None {
                return None;
            }
            s.push_str(text);
        }
        Some(s)
    };
    for (i, it) in items.iter().enumerate() {
        if let Item::Word(w) = it {
            if w.pieces.iter().any(|p| {
                matches!(p, Piece::Lit { text, quote } if *quote == Quote::None && text.contains('<'))
            }) {
                return Some("<".to_string());
            }
        }
        if let Item::Op(op) = it {
            if !matches!(op, Op::Redirect | Op::Append) {
                continue;
            }
            if i == 0 {
                continue;
            }
            if let Item::Word(prev) = &items[i - 1] {
                if let Some(t) = literal_word(prev) {
                    if !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit()) {
                        return Some(format!("{}{}", t, op.text()));
                    }
                    if t == "&" {
                        return Some(format!("&{}", op.text()));
                    }
                }
            }
        }
    }
    None
}

/// 视图 head：命令词、实参、是否带参、余文与命令词下标——四视图同取
/// [`fields`]（POSIX 正形：命令名与实参是展开分词后的字段，不是源文本的
/// 首词与其后原文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// 命令词——fields 首字段（展开后）。
    pub name: String,
    /// 实参——命令词之外的其余字段（fields[1..]）。展开致空的参数不成
    /// 字段，不在此列；空引号 `""` 的空字段保留。
    pub args: Vec<String>,
    /// 是否带参——`args` 非空。
    pub has_args: bool,
    /// 余文——`args` 以单空格拼接。bsh 全部取余文的内建（echo、exit、单参
    /// 族）与 export/source 拦截臂都取此串，命令词自身多产的字段也在其中
    /// （`C="cd /etc"` 后 `$C` 的余文是 `/etc`）。与已退役的「命令词之后
    /// 各项 render 再 trim」只在命令词恰产一个字段、实参之间的空白（含无
    /// 引号展开值内部的空白）恰是一个空格、且无展开致空的词与空引号字段
    /// 时逐字节同；多空格、tab、展开致空的词与 `""` 使两式分叉（render 式
    /// 保距、空字段被 trim 或邻接吞掉；本式归一为单空格、空字段占一位）
    /// ——分叉面由 `command_head_rest_join_vs_render_trim` 留档。
    pub rest: String,
    /// 产出 fields 首字段的那个 Word 项的下标——自左向右第一个使
    /// `fields(&items[..=i])` 非空的 Word 项。行首展开致空的词
    /// （`$E pwd`，E 未设）不占位：下标指向 `pwd` 那一项。
    pub cmd_idx: usize,
}

/// 命令头视图（内建身份单源）：fields 空（无词或展开致空）或组内无词
/// （`>` 单独——Op 融合字段不算命令词）→ None。四视图对两端的 Sep 不敏
/// 感（fields 断字段、trim 无关）；调用方约定送两端 Sep 剥离过的组。
pub fn command_head(items: &[Item], vars: &Vars) -> Option<Head> {
    let f = fields(items, vars);
    let name = f.first()?.clone();
    // 命令词下标：逐前缀重算 fields（组内项数个位数、行长帽 256B——开销
    // 可忽略）；限定 Word 项，`>` 一类纯操作符组无命令词。
    let mut cmd_idx = None;
    for i in 0..items.len() {
        if matches!(items[i], Item::Word(_)) && !fields(&items[..=i], vars).is_empty() {
            cmd_idx = Some(i);
            break;
        }
    }
    let cmd_idx = cmd_idx?;
    let args = f[1..].to_vec();
    let has_args = !args.is_empty();
    let rest = args.join(" ");
    Some(Head { name, args, has_args, rest, cmd_idx })
}

#[cfg(test)]
mod tests {
    use super::*;

    // —— 期望值构造小件 ——
    fn lit(t: &str, q: Quote) -> Piece {
        Piece::Lit {
            text: t.into(),
            quote: q,
        }
    }
    fn lw(t: &str) -> Item {
        Item::Word(Word {
            pieces: vec![lit(t, Quote::None)],
        })
    }
    fn word(pieces: Vec<Piece>) -> Item {
        Item::Word(Word { pieces })
    }
    fn sep(t: &str) -> Item {
        Item::Sep(t.into())
    }
    fn op(o: Op) -> Item {
        Item::Op(o)
    }
    fn var(n: &str, q: Quote) -> Piece {
        Piece::Var {
            name: n.into(),
            quote: q,
        }
    }
    fn st(q: Quote) -> Piece {
        Piece::Status { quote: q }
    }
    fn bg(q: Quote) -> Piece {
        Piece::Bang { quote: q }
    }
    fn a0(q: Quote) -> Piece {
        Piece::Arg0 { quote: q }
    }
    fn lx(s: &str) -> Vec<Item> {
        lex(s).expect("lex 不应报错").items
    }
    /// 按 Op 切组（链分组/管道分组的 bsh 消费面形状——测试侧镜像）。
    fn groups_at(items: &[Item], o: Op) -> Vec<&[Item]> {
        let mut out = Vec::new();
        let mut start = 0;
        for (i, it) in items.iter().enumerate() {
            if let Item::Op(x) = it {
                if *x == o {
                    out.push(&items[start..i]);
                    start = i + 1;
                }
            }
        }
        out.push(&items[start..]);
        out
    }
    /// 首个重定向族 Op 之前的组（do_redirect cmd 侧——空命令探针消费面）。
    fn before_redirect(items: &[Item]) -> &[Item] {
        let idx = items
            .iter()
            .position(|it| matches!(it, Item::Op(Op::Redirect) | Item::Op(Op::Append)))
            .expect("应含重定向族 Op");
        &items[..idx]
    }
    fn table() -> Vec<(String, String)> {
        vec![
            ("A".to_string(), "va".to_string()),
            ("V".to_string(), "a b".to_string()),
            ("W".to_string(), "  b  ".to_string()),
            ("EMPTY".to_string(), String::new()),
            ("PIPE".to_string(), "a|b".to_string()),
            // F194 分层安全律对抗值：值含 ; / # / && / > 字节（与 bsh cli ㉑
            // 同语料——既有消费者只按键查值，加键不改任何既有断言）。
            ("SEMI".to_string(), "true;__SX=1".to_string()),
            ("HASH".to_string(), "# __HX=1".to_string()),
            ("AND".to_string(), "true && __AX=1".to_string()),
            ("RDIR".to_string(), "__inj>y".to_string()),
        ]
    }
    fn vs<'a>(t: &'a [(String, String)]) -> Vars<'a> {
        Vars {
            table: t,
            status: 7,
            bang: 3,
            arg0: "bsh",
        }
    }

    /// bsh expand（main.rs :3500 扫描律）测试侧镜像——恒等律对拍基线（`$!`
    /// 参数化为 bang；get_var rev-find 同律）。无引号输入下 render 必须与之
    /// 逐字节同。
    fn expand_ref(s: &str, table: &[(String, String)], status: i32, bang: i32) -> String {
        let b = s.as_bytes();
        let mut out: Vec<u8> = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'$' && i + 1 < b.len() {
                let c = b[i + 1];
                if c == b'?' {
                    out.extend_from_slice(status.to_string().as_bytes());
                    i += 2;
                    continue;
                }
                if c == b'!' {
                    if bang >= 0 {
                        out.extend_from_slice(bang.to_string().as_bytes());
                    }
                    i += 2;
                    continue;
                }
                if c.is_ascii_alphabetic() || c == b'_' {
                    let (st, mut j) = (i + 1, i + 2);
                    while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                        j += 1;
                    }
                    if let Some((_, v)) = table.iter().rev().find(|(k, _)| k.as_str() == &s[st..j])
                    {
                        out.extend_from_slice(v.as_bytes());
                    }
                    i = j;
                    continue;
                }
            }
            out.push(b[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    // ======================== lex：三态机全边缘 ========================

    #[test]
    fn lex_two_words() {
        assert_eq!(lx("echo hi"), vec![lw("echo"), sep(" "), lw("hi")]);
        assert_eq!(lx("a"), vec![lw("a")]);
    }

    #[test]
    fn lex_ws_run_raw_preserved() {
        // Sep 持原空白字节——render 保距（`foo   bar` not-found 消息距前置）。
        assert_eq!(lx("foo   bar"), vec![lw("foo"), sep("   "), lw("bar")]);
        assert_eq!(lx("a\tb"), vec![lw("a"), sep("\t"), lw("b")]);
    }

    #[test]
    fn lex_leading_trailing_sep() {
        assert_eq!(lx(" a "), vec![sep(" "), lw("a"), sep(" ")]);
        assert_eq!(lx(""), Vec::<Item>::new());
        assert_eq!(lx("  "), vec![sep("  ")]);
    }

    #[test]
    fn lex_ops_chain() {
        assert_eq!(
            lx("a && b"),
            vec![lw("a"), sep(" "), op(Op::And), sep(" "), lw("b")]
        );
        assert_eq!(lx("a||b"), vec![lw("a"), op(Op::Or), lw("b")]);
    }

    #[test]
    fn lex_ops_redirect() {
        assert_eq!(
            lx("a | b"),
            vec![lw("a"), sep(" "), op(Op::Pipe), sep(" "), lw("b")]
        );
        assert_eq!(lx("a>b"), vec![lw("a"), op(Op::Redirect), lw("b")]);
        assert_eq!(lx("a>>b"), vec![lw("a"), op(Op::Append), lw("b")]);
        assert_eq!(
            lx("a >> b"),
            vec![lw("a"), sep(" "), op(Op::Append), sep(" "), lw("b")]
        );
    }

    #[test]
    fn lex_semicolon_forms() {
        // D5：单 `;`→Op(Semicolon)（`>` 臂后无 maximal munch 冲突）；`;;`＝
        // 两枚（case 语法挂 3.0——空组静默跳过族）；前导/尾随分号同产 Op。
        assert_eq!(lx("a;b"), vec![lw("a"), op(Op::Semicolon), lw("b")]);
        assert_eq!(
            lx("a ; b"),
            vec![lw("a"), sep(" "), op(Op::Semicolon), sep(" "), lw("b")]
        );
        assert_eq!(
            lx("a; b"),
            vec![lw("a"), op(Op::Semicolon), sep(" "), lw("b")]
        );
        assert_eq!(
            lx("a ;b"),
            vec![lw("a"), sep(" "), op(Op::Semicolon), lw("b")]
        );
        assert_eq!(lx(";a"), vec![op(Op::Semicolon), lw("a")]);
        assert_eq!(lx("a;"), vec![lw("a"), op(Op::Semicolon)]);
        assert_eq!(lx(";;"), vec![op(Op::Semicolon), op(Op::Semicolon)]);
        assert_eq!(
            lx("a;;b"),
            vec![lw("a"), op(Op::Semicolon), op(Op::Semicolon), lw("b")]
        );
    }

    #[test]
    fn lex_semicolon_quoted_data() {
        // 引号内 `;` 是数据——永不产 Op（反注入纪律）。
        assert_eq!(lx("';'"), vec![word(vec![lit(";", Quote::Single)])]);
        assert_eq!(lx("\";\""), vec![word(vec![lit(";", Quote::Double)])]);
        assert_eq!(
            lx("a';'b"),
            vec![word(vec![
                lit("a", Quote::None),
                lit(";", Quote::Single),
                lit("b", Quote::None)
            ])]
        );
    }


    #[test]
    fn lex_maximal_munch_triples() {
        // `>>>`＝Append+Redirect（消费层重定向族 ≥2 → usage 2 同观测）；
        // `a|||b` 余段 `|b`（今日 split_chains/split 同形）；`a&&&b` 余段 `&b`。
        assert_eq!(
            lx("a>>>b"),
            vec![lw("a"), op(Op::Append), op(Op::Redirect), lw("b")]
        );
        assert_eq!(
            lx("a|||b"),
            vec![lw("a"), op(Op::Or), op(Op::Pipe), lw("b")]
        );
        assert_eq!(
            lx("a&&&b"),
            vec![lw("a"), op(Op::And), word(vec![lit("&b", Quote::None)])]
        );
    }

    #[test]
    fn lex_single_amp_word_literal() {
        // 单 & 非尾缀＝词内字面（`a&b`/`run a&b` 零漂——strip_bg 上游不剥尾）。
        assert_eq!(lx("a&b"), vec![word(vec![lit("a&b", Quote::None)])]);
        assert_eq!(
            lx("run a&b"),
            vec![lw("run"), sep(" "), word(vec![lit("a&b", Quote::None)])]
        );
    }

    #[test]
    fn lex_bare_amp_between_words() {
        // `a & b` 今日 & 字面进裸名参数——保持（三词）。
        assert_eq!(
            lx("a & b"),
            vec![
                lw("a"),
                sep(" "),
                word(vec![lit("&", Quote::None)]),
                sep(" "),
                lw("b")
            ]
        );
    }

    #[test]
    fn lex_comment_word_initial() {
        // D6：词首 `#` 注释至行尾（XCU 2.3 规则 8）——行首/未引号空白后
        // （空白含 Unicode 空白——Sep 集冻结 char::is_whitespace）。
        assert_eq!(lx("# c"), Vec::<Item>::new());
        assert_eq!(lx("#"), Vec::<Item>::new());
        assert_eq!(lx("  # c"), vec![sep("  ")]);
        assert_eq!(lx("a # c"), vec![lw("a"), sep(" ")]);
        assert_eq!(lx("a\u{3000}# c"), vec![lw("a"), sep("\u{3000}")]);
        // 注释内引号字节惰性——不开区；EOL 错检零改的注释侧。
        assert_eq!(lex("# 'unclosed"), Ok(Lexed { items: Vec::new() }));
        assert_eq!(
            lex("a # '\""),
            Ok(Lexed {
                items: vec![lw("a"), sep(" ")]
            })
        );
    }

    #[test]
    fn lex_comment_after_operator() {
        // 操作符后即词首（op() 断词清段）：`;`/`&&`/`|`/`>` 后注释四形。
        assert_eq!(
            lx("a ; # c"),
            vec![lw("a"), sep(" "), op(Op::Semicolon), sep(" ")]
        );
        assert_eq!(
            lx("a && # c"),
            vec![lw("a"), sep(" "), op(Op::And), sep(" ")]
        );
        assert_eq!(lx("a| #c"), vec![lw("a"), op(Op::Pipe), sep(" ")]);
        assert_eq!(lx("a> #f"), vec![lw("a"), op(Op::Redirect), sep(" ")]);
        assert_eq!(lx("a;#b"), vec![lw("a"), op(Op::Semicolon)]);
    }

    #[test]
    fn lex_comment_word_middle_and_quote_continue() {
        // 非词首 `#` 一律字面：词中 `a#b`、闭引号续词 `"x"#y`/`'x'#y`、
        // 空引号续段 `""#y`、展开段后 `$A#b`、`$` 字面臂 `$#`、单 `&` 词内
        // `a&#b`（单 & 非 Op 不清段——与 `&&` 后注释形对照）。
        assert_eq!(lx("a#b"), vec![word(vec![lit("a#b", Quote::None)])]);
        assert_eq!(
            lx("echo a#b"),
            vec![lw("echo"), sep(" "), word(vec![lit("a#b", Quote::None)])]
        );
        assert_eq!(
            lx("\"x\"#y"),
            vec![word(vec![lit("x", Quote::Double), lit("#y", Quote::None)])]
        );
        assert_eq!(
            lx("'x'#y"),
            vec![word(vec![lit("x", Quote::Single), lit("#y", Quote::None)])]
        );
        assert_eq!(
            lx("\"\"#y"),
            vec![word(vec![lit("", Quote::Double), lit("#y", Quote::None)])]
        );
        assert_eq!(
            lx("$A#b"),
            vec![word(vec![var("A", Quote::None), lit("#b", Quote::None)])]
        );
        assert_eq!(lx("$#"), vec![word(vec![lit("$#", Quote::None)])]);
        assert_eq!(lx("a&#b"), vec![word(vec![lit("a&#b", Quote::None)])]);
        // `&&` 是 Op——其后 `#` 起注释（对照形）。
        assert_eq!(lx("a&&#b"), vec![lw("a"), op(Op::And)]);
    }


    #[test]
    fn lex_single_quote_literal_all() {
        // 单引号字面一切：操作符字节、$、双引号、反斜杠、空白全字面；零 Op 零 Sep。
        assert_eq!(
            lx(r#"'a|b$"\ &'"#),
            vec![word(vec![lit(r#"a|b$"\ &"#, Quote::Single)])]
        );
    }

    #[test]
    fn lex_single_quote_space_one_word() {
        // 引号内空白不是 Sep——`'a b'` 单词。
        assert_eq!(lx("'a b'"), vec![word(vec![lit("a b", Quote::Single)])]);
        assert_eq!(
            lx("echo 'a b'"),
            vec![lw("echo"), sep(" "), word(vec![lit("a b", Quote::Single)])]
        );
    }

    #[test]
    fn lex_double_quote_expansion_pieces() {
        // 双引号内 $NAME/$?/$! 三形产 Piece 携 Double；字面段与展开段分 Piece。
        assert_eq!(lx(r#""$V""#), vec![word(vec![var("V", Quote::Double)])]);
        assert_eq!(
            lx(r#""a$V b""#),
            vec![word(vec![
                lit("a", Quote::Double),
                var("V", Quote::Double),
                lit(" b", Quote::Double)
            ])]
        );
        assert_eq!(lx(r#""$?""#), vec![word(vec![st(Quote::Double)])]);
        assert_eq!(lx(r#""$!""#), vec![word(vec![bg(Quote::Double)])]);
        assert_eq!(
            lx(r#""RC=$? x""#),
            vec![word(vec![
                lit("RC=", Quote::Double),
                st(Quote::Double),
                lit(" x", Quote::Double)
            ])]
        );
    }

    #[test]
    fn lex_double_quote_dollar_literal() {
        // $ 后非名/$?/$! → 字面（expand 扫描律同形）；区内外一致。
        assert_eq!(lx(r#""$5 x""#), vec![word(vec![lit("$5 x", Quote::Double)])]);
        assert_eq!(lx(r#""$$""#), vec![word(vec![lit("$$", Quote::Double)])]);
        assert_eq!(lx(r#""end$""#), vec![word(vec![lit("end$", Quote::Double)])]);
        assert_eq!(lx("$5"), vec![word(vec![lit("$5", Quote::None)])]);
    }

    #[test]
    fn lex_double_quote_three_escapes() {
        // 仅 \$ \" \\ 三转义（还原为单字节、携 Double）。
        assert_eq!(lx(r#""\$""#), vec![word(vec![lit("$", Quote::Double)])]);
        assert_eq!(lx(r#""\"""#), vec![word(vec![lit("\"", Quote::Double)])]);
        assert_eq!(lx(r#""\\""#), vec![word(vec![lit("\\", Quote::Double)])]);
        assert_eq!(
            lx(r#""a\$b\"c\\d""#),
            vec![word(vec![lit("a$b\"c\\d", Quote::Double)])]
        );
    }

    #[test]
    fn lex_double_quote_other_backslash_two_bytes() {
        // 其余 \x 双字节字面（\n 非换行——\a/\n/\'/\空格 四形钉板）。
        assert_eq!(lx(r#""\a""#), vec![word(vec![lit("\\a", Quote::Double)])]);
        assert_eq!(lx(r#""\n""#), vec![word(vec![lit("\\n", Quote::Double)])]);
        assert_eq!(lx(r#""\'""#), vec![word(vec![lit("\\'", Quote::Double)])]);
        assert_eq!(
            lx(r#""\ ""#),
            vec![word(vec![lit("\\ ", Quote::Double)])]
        );
    }

    #[test]
    fn lex_mixed_word_piece_provenance() {
        // 相邻无 Sep 并入同 Word——混合词逐段 provenance（POSIX 相邻拼接）。
        assert_eq!(
            lx("a\"b c\"d"),
            vec![word(vec![
                lit("a", Quote::None),
                lit("b c", Quote::Double),
                lit("d", Quote::None)
            ])]
        );
        assert_eq!(
            lx("\"$V\"x"),
            vec![word(vec![var("V", Quote::Double), lit("x", Quote::None)])]
        );
        assert_eq!(
            lx("'a'$V"),
            vec![word(vec![lit("a", Quote::Single), var("V", Quote::None)])]
        );
    }

    #[test]
    fn lex_empty_quotes() {
        // 空引号产 Lit{"",q} 空段——fields 空字段保留的标记载体。
        assert_eq!(lx("\"\""), vec![word(vec![lit("", Quote::Double)])]);
        assert_eq!(lx("''"), vec![word(vec![lit("", Quote::Single)])]);
        assert_eq!(
            lx("a\"\"b"),
            vec![word(vec![
                lit("a", Quote::None),
                lit("", Quote::Double),
                lit("b", Quote::None)
            ])]
        );
        assert_eq!(
            lx("\"\" ''"),
            vec![
                word(vec![lit("", Quote::Double)]),
                sep(" "),
                word(vec![lit("", Quote::Single)])
            ]
        );
    }

    #[test]
    fn lex_unclosed_double() {
        assert_eq!(lex("echo \"abc"), Err(LexError::UnclosedQuote));
        assert_eq!(lex("\""), Err(LexError::UnclosedQuote));
        assert_eq!(lex("a\"b c"), Err(LexError::UnclosedQuote));
    }

    #[test]
    fn lex_unclosed_single() {
        assert_eq!(lex("echo 'abc"), Err(LexError::UnclosedQuote));
        assert_eq!(lex("'"), Err(LexError::UnclosedQuote));
    }

    #[test]
    fn lex_unclosed_escape_at_eol() {
        // 转义吃掉闭引号后仍未闭合；单引号内 \ 是字面、EOL 未闭照拒。
        assert_eq!(lex("\"a\\"), Err(LexError::UnclosedQuote));
        assert_eq!(lex("\"a\\\""), Err(LexError::UnclosedQuote));
        assert_eq!(lex("'a\\"), Err(LexError::UnclosedQuote));
    }

    #[test]
    fn lex_unquoted_backslash_literal() {
        // v2.5 裁决 4：未引号 \ ＝字面字节（恒等契约——`echo a\b` 输出 `a\b`
        // 零漂；行尾孤立 \ 亦字面、不报错）。
        assert_eq!(lx("a\\b"), vec![word(vec![lit("a\\b", Quote::None)])]);
        assert_eq!(lx("a\\"), vec![word(vec![lit("a\\", Quote::None)])]);
        assert_eq!(
            lx("echo a\\b"),
            vec![lw("echo"), sep(" "), word(vec![lit("a\\b", Quote::None)])]
        );
    }

    #[test]
    fn lex_dollar_greedy_name() {
        // 贪名扫描 [A-Za-z_][A-Za-z0-9_]*。
        assert_eq!(lx("$A_1b"), vec![word(vec![var("A_1b", Quote::None)])]);
        assert_eq!(lx("$_x9 y"), vec![word(vec![var("_x9", Quote::None)]), sep(" "), lw("y")]);
        assert_eq!(
            lx("$A x"),
            vec![word(vec![var("A", Quote::None)]), sep(" "), lw("x")]
        );
    }

    #[test]
    fn lex_dollar_non_name_literal() {
        assert_eq!(lx("$"), vec![word(vec![lit("$", Quote::None)])]);
        assert_eq!(lx("$$"), vec![word(vec![lit("$$", Quote::None)])]);
        // $ 后多字节字符：$ 字面（连续字节不撞 ASCII 语法位）。
        assert_eq!(lx("$中"), vec![word(vec![lit("$中", Quote::None)])]);
    }

    #[test]
    fn lex_dollar_zero_piece() {
        // D9：`$0` 数字零臂 → Piece::Arg0（携 provenance）；单引号内 `$`
        // 是字面不产段；邻接字节续词；`$00`＝Arg0＋字面 0。
        assert_eq!(lx("$0"), vec![word(vec![a0(Quote::None)])]);
        assert_eq!(
            lx("x$0y"),
            vec![word(vec![
                lit("x", Quote::None),
                a0(Quote::None),
                lit("y", Quote::None)
            ])]
        );
        assert_eq!(lx("\"$0\""), vec![word(vec![a0(Quote::Double)])]);
        assert_eq!(lx("'$0'"), vec![word(vec![lit("$0", Quote::Single)])]);
        assert_eq!(
            lx("$0x"),
            vec![word(vec![a0(Quote::None), lit("x", Quote::None)])]
        );
        assert_eq!(
            lx("$00"),
            vec![word(vec![a0(Quote::None), lit("0", Quote::None)])]
        );
        assert_eq!(
            lx("A=$0"),
            vec![word(vec![lit("A=", Quote::None), a0(Quote::None)])]
        );
    }

    #[test]
    fn lex_dollar_other_digits_literal() {
        // 余数字维持 `$` 字面（$1..$n/$#/shift/set -- 挂 3.0）。
        assert_eq!(lx("$1"), vec![word(vec![lit("$1", Quote::None)])]);
        assert_eq!(lx("$10"), vec![word(vec![lit("$10", Quote::None)])]);
        assert_eq!(lx("\"$1\""), vec![word(vec![lit("$1", Quote::Double)])]);
        assert_eq!(lx("a$2b"), vec![word(vec![lit("a$2b", Quote::None)])]);
    }


    #[test]
    fn lex_utf8_words() {
        assert_eq!(
            lx("echo 中文 测试"),
            vec![lw("echo"), sep(" "), lw("中文"), sep(" "), lw("测试")]
        );
    }

    #[test]
    fn lex_utf8_ws_sep() {
        // Sep 集冻结 char::is_whitespace：Unicode 空白（U+3000/U+00A0）同入
        // Sep——与现 split_whitespace 同集零漂。
        assert_eq!(lx("a\u{3000}b"), vec![lw("a"), sep("\u{3000}"), lw("b")]);
        assert_eq!(lx("a\u{00a0}b"), vec![lw("a"), sep("\u{00a0}"), lw("b")]);
        // 引号区内 Unicode 空白是字面（禁分词）。
        assert_eq!(
            lx("\"a\u{3000}b\""),
            vec![word(vec![lit("a\u{3000}b", Quote::Double)])]
        );
    }

    #[test]
    fn lex_quote_interleave() {
        // 三区互嵌：双引号内 '、单引号内 "、多区相邻拼接。
        assert_eq!(lx("\"it's\""), vec![word(vec![lit("it's", Quote::Double)])]);
        assert_eq!(lx("'\"'"), vec![word(vec![lit("\"", Quote::Single)])]);
        assert_eq!(
            lx("'a'\"b\"c'd'"),
            vec![word(vec![
                lit("a", Quote::Single),
                lit("b", Quote::Double),
                lit("c", Quote::None),
                lit("d", Quote::Single)
            ])]
        );
    }

    // ==================== render：恒等律（对拍 expand 语义） ====================

    #[test]
    fn render_identity_plain() {
        let t = table();
        let v = vs(&t);
        for l in [
            "", " ", "a", "echo hi", "a | b > c", "a>>b", "a&&&b", "a & b", "a\tb",
            "foo   bar", "A=1 > f", "> f", ">> f", "run a&b",
        ] {
            assert_eq!(render(&lx(l), &v), expand_ref(l, &t, 7, 3), "恒等破:{l:?}");
        }
    }

    #[test]
    fn render_identity_expansions() {
        let t = table();
        let v = vs(&t);
        for l in [
            "$A", "$A x", "x$A", "$A$A", "$V", "x$V", "$V x", "$W", "a$V c$? d",
            "$A_", "$_x9 y", "x$A$V y", "RC=$?", "B=$!", "$EMPTY", "echo $EMPTY",
        ] {
            assert_eq!(render(&lx(l), &v), expand_ref(l, &t, 7, 3), "恒等破:{l:?}");
        }
    }

    #[test]
    fn render_identity_edge_dollars() {
        let t = table();
        let v = vs(&t);
        for l in ["$", "$$", "$5", "$5x", "$中", "a$b" /* 未定义 */, "echo a\\b", "a\\"] {
            assert_eq!(render(&lx(l), &v), expand_ref(l, &t, 7, 3), "恒等破:{l:?}");
        }
    }

    #[test]
    fn render_identity_bang_variants() {
        // $! 已设/未设（<0 → 空串——bg_last 镜像）与引用律。
        let t = table();
        for bang in [3, 0, -1] {
            for l in ["$!", "x$!y", "echo $!"] {
                let v = Vars {
                    table: &t,
                    status: 7,
                    bang,
                    arg0: "bsh",
                };
                assert_eq!(
                    render(&lx(l), &v),
                    expand_ref(l, &t, 7, bang),
                    "恒等破:{l:?} bang={bang}"
                );
            }
        }
    }

    #[test]
    fn render_identity_status_negative() {
        let t = table();
        for status in [0, 2, 127, -1] {
            let v = Vars {
                table: &t,
                status,
                bang: -1,
                arg0: "bsh",
            };
            assert_eq!(render(&lx("$?"), &v), expand_ref("$?", &t, status, -1));
            assert_eq!(render(&lx("a$?b"), &v), expand_ref("a$?b", &t, status, -1));
        }
    }

    #[test]
    fn render_roundtrip_quote_free() {
        // 无 $ 无引号输入：render(lex(l)) == l 逐字节（Sep/Op/Lit 保距）。
        let t = table();
        let v = vs(&t);
        for l in ["a | b > c", "foo   bar", "a&&&b", "a & b", "A=1 > f", "> f", "a\tb", ""] {
            assert_eq!(render(&lx(l), &v), l, "回环破:{l:?}");
        }
    }

    #[test]
    fn render_identity_rescope_three_free() {
        // 恒等契约重划界（2026-11-22 刀 D10）：无 `;`/无词首 `#`/无 `$0`
        // 输入零漂移。三零语料抽样对拍（含 `#` 非词首不渗漏探针——`a#b`/
        // `$A#b` 词中字面恒等；`;` render 面亦保距——见分号回环测）。
        let t = table();
        let v = vs(&t);
        for l in [
            "echo hi", "a && b || c", "a | b > c", "P=a&b", "run a&b", "x=$?",
            "echo $V", "a & b", "a#b", "$A#b",
        ] {
            assert_eq!(render(&lx(l), &v), expand_ref(l, &t, 7, 3), "恒等破:{l:?}");
        }
    }

    #[test]
    fn render_semicolon_roundtrip() {
        // `;` Op 字面还原——render 全类回环逐字节（恒等新增量：分号输入
        // render 面仍保距；执行面切多命令属 bsh 消费——恒等契约界外）。
        let t = table();
        let v = vs(&t);
        for l in [
            "a;b", "a ; b", "a; b", "a ;b", ";a", "a;", ";;", "a;;b", "a && b ; c",
        ] {
            assert_eq!(render(&lx(l), &v), l, "回环破:{l:?}");
            assert_eq!(render(&lx(l), &v), expand_ref(l, &t, 7, 3), "镜像破:{l:?}");
        }
    }

    #[test]
    fn render_comment_drop_forms() {
        // 词首注释丢弃至行尾——render 面注释文消失（注释输入在恒等契约
        // 界外——钉板新观测）；词中 `#` 字面不丢。
        let t = table();
        let v = vs(&t);
        assert_eq!(render(&lx("# c"), &v), "");
        assert_eq!(render(&lx("a # c"), &v), "a ");
        assert_eq!(render(&lx("a ; # c"), &v), "a ; ");
        assert_eq!(render(&lx("echo hi # tail"), &v), "echo hi ");
        assert_eq!(render(&lx("a#b"), &v), "a#b");
    }

    #[test]
    fn render_arg0_expansion() {
        // $0 展开：交互默认 "bsh"／脚本名（bsh ARG0 装配——域 3 消费）。
        let t = table();
        let vi = vs(&t);
        assert_eq!(render(&lx("$0"), &vi), "bsh");
        assert_eq!(render(&lx("echo $0"), &vi), "echo bsh");
        let v_script = Vars {
            table: &t,
            status: 7,
            bang: 3,
            arg0: "/RAM/T.SH",
        };
        assert_eq!(render(&lx("$0"), &v_script), "/RAM/T.SH");
        assert_eq!(render(&lx("\"$0\""), &v_script), "/RAM/T.SH");
        assert_eq!(render(&lx("x$0y"), &v_script), "x/RAM/T.SHy");
        // 单引号内 $0 字面。
        assert_eq!(render(&lx("'$0'"), &vi), "$0");
    }


    #[test]
    fn render_strips_quotes() {
        let t = table();
        let v = vs(&t);
        assert_eq!(render(&lx("echo \"hello world\""), &v), "echo hello world");
        assert_eq!(render(&lx("echo 'a b'"), &v), "echo a b");
        assert_eq!(render(&lx("A=\"a b\""), &v), "A=a b");
        assert_eq!(render(&lx("'a'b\"c\""), &v), "abc");
    }

    #[test]
    fn render_escapes_resolved() {
        let t = table();
        let v = vs(&t);
        assert_eq!(render(&lx(r#""a\"b""#), &v), "a\"b");
        assert_eq!(render(&lx(r#""\$X""#), &v), "$X"); // 转义还原——不展开
        assert_eq!(render(&lx(r#""a\\b""#), &v), "a\\b");
        assert_eq!(render(&lx(r#""a\nb""#), &v), "a\\nb"); // \n 双字节字面
    }

    #[test]
    fn fields_semicolon_groups() {
        // 消费面形状：Semicolon 切组（chain_groups 三元扩展的 berry-lex 侧
        // 锚）；整流无 Sep 全融合（`a;b`→"a;b"——分组前置条件钉板）；空组
        // 族（前导/尾随/`;;` 中空——宽容偏差家族）。
        let t = table();
        let v = vs(&t);
        let items = lx("a ; b");
        let gs = groups_at(&items, Op::Semicolon);
        assert_eq!(gs.len(), 2);
        assert_eq!(fields(gs[0], &v), vec!["a"]);
        assert_eq!(fields(gs[1], &v), vec!["b"]);
        assert_eq!(fields(&items, &v), vec!["a", ";", "b"]);
        assert_eq!(fields(&lx("a;b"), &v), vec!["a;b"]);
        let items = lx("a;");
        let gs = groups_at(&items, Op::Semicolon);
        assert_eq!(gs.len(), 2);
        assert!(gs[1].is_empty());
        let items = lx(";a");
        let gs = groups_at(&items, Op::Semicolon);
        assert_eq!(gs.len(), 2);
        assert!(gs[0].is_empty());
        let items = lx("a;;b");
        let gs = groups_at(&items, Op::Semicolon);
        assert_eq!(gs.len(), 3);
        assert!(gs[1].is_empty());
    }

    #[test]
    fn fields_comment_noop_shape() {
        // 注释行 argv 空——消费层 no-op（bsh 空命令跳过同观测）。
        let t = table();
        let v = vs(&t);
        assert_eq!(fields(&lx("# c"), &v), Vec::<String>::new());
        assert_eq!(fields(&lx("  # c"), &v), Vec::<String>::new());
        assert_eq!(fields(&lx("echo a # c"), &v), vec!["echo", "a"]);
    }

    #[test]
    fn fields_arg0_split_and_quoted() {
        // provenance 律：无引号 $0 展开按空白分裂、双引号禁分词；空 arg0
        // 无引号消词、quoted 保空字段。
        let t = table();
        let v = Vars {
            table: &t,
            status: 7,
            bang: 3,
            arg0: "my script",
        };
        assert_eq!(fields(&lx("echo $0"), &v), vec!["echo", "my", "script"]);
        assert_eq!(fields(&lx("echo \"$0\""), &v), vec!["echo", "my script"]);
        let ve = Vars {
            table: &t,
            status: 7,
            bang: 3,
            arg0: "",
        };
        assert_eq!(fields(&lx("$0"), &ve), Vec::<String>::new());
        assert_eq!(fields(&lx("\"$0\""), &ve), vec![""]);
        assert_eq!(fields(&lx("$0"), &vs(&t)), vec!["bsh"]);
    }


    // ======================== fields：argv 视图三律 ========================

    #[test]
    fn fields_basic_words() {
        let t = table();
        let v = vs(&t);
        assert_eq!(fields(&lx("echo hi"), &v), vec!["echo", "hi"]);
        assert_eq!(fields(&lx("a   b"), &v), vec!["a", "b"]);
        assert_eq!(fields(&lx(" a"), &v), vec!["a"]); // 首 Sep 不产空字段
        assert_eq!(fields(&lx("a "), &v), vec!["a"]);
    }

    #[test]
    fn fields_var_splits() {
        // 无引号 $var 展开拆词（POSIX 同形——裁决 10 记面）。
        let t = table();
        let v = vs(&t);
        assert_eq!(fields(&lx("echo $V"), &v), vec!["echo", "a", "b"]);
        assert_eq!(fields(&lx("$V"), &v), vec!["a", "b"]);
    }

    #[test]
    fn fields_adjacent_glue() {
        // 邻接律：边界片与相邻字面段粘连、内部分裂断字段。
        let t = table();
        let v = vs(&t);
        assert_eq!(fields(&lx("x$V"), &v), vec!["xa", "b"]);
        assert_eq!(fields(&lx("$V\"x\""), &v), vec!["a", "bx"]);
        assert_eq!(fields(&lx("x\"$V\""), &v), vec!["xa b"]);
        assert_eq!(fields(&lx("\"$V\"x"), &v), vec!["a bx"]);
    }

    #[test]
    fn fields_value_ws_edges() {
        // 值含首尾空白：首尾空白片断字段不产空字段、内部片粘连（W="  b  "）。
        let t = table();
        let v = vs(&t);
        assert_eq!(fields(&lx("$W"), &v), vec!["b"]);
        assert_eq!(fields(&lx("a$W"), &v), vec!["a", "b"]);
        assert_eq!(fields(&lx("$W\"a\""), &v), vec!["b", "a"]);
    }

    #[test]
    fn fields_empty_expansion_swallow() {
        // 纯无引号展开致空字段丢弃（`$空` 消词——今日同观测）。
        let t = table();
        let v = vs(&t);
        assert_eq!(fields(&lx("$EMPTY"), &v), Vec::<String>::new());
        assert_eq!(fields(&lx("echo $EMPTY"), &v), vec!["echo"]);
        assert_eq!(fields(&lx("$EMPTY x"), &v), vec!["x"]);
        assert_eq!(fields(&lx("a$EMPTY"), &v), vec!["a"]);
        assert_eq!(fields(&lx("$UNDEF99"), &v), Vec::<String>::new());
    }

    #[test]
    fn fields_empty_quotes_kept() {
        // 空引号＝空字段保留（argv 收空串——裁决 12）。
        let t = table();
        let v = vs(&t);
        assert_eq!(fields(&lx("\"\""), &v), vec![""]);
        assert_eq!(fields(&lx("''"), &v), vec![""]);
        assert_eq!(fields(&lx("a \"\" b"), &v), vec!["a", "", "b"]);
        assert_eq!(fields(&lx("$EMPTY\"\""), &v), vec![""]);
        assert_eq!(fields(&lx("\"\"$EMPTY"), &v), vec![""]);
    }

    #[test]
    fn fields_quoted_undefined_kept() {
        // 双引号内未定义变量 → 空字段保留（quoted Piece 载体）。
        let t = table();
        let v = vs(&t);
        assert_eq!(fields(&lx("\"$UNDEF99\""), &v), vec![""]);
        assert_eq!(fields(&lx("\"$UNDEF99\"x"), &v), vec!["x"]);
        assert_eq!(fields(&lx("x\"$UNDEF99\""), &v), vec!["x"]);
    }

    #[test]
    fn fields_double_no_split() {
        // 双引号 $var 展开禁分词——owner 例 1 的词面基础。
        let t = table();
        let v = vs(&t);
        assert_eq!(fields(&lx("\"$V\""), &v), vec!["a b"]);
        assert_eq!(fields(&lx("echo \"a b\""), &v), vec!["echo", "a b"]);
        assert_eq!(fields(&lx("\"$W\""), &v), vec!["  b  "]); // 首尾空白保真
    }

    #[test]
    fn fields_status_bang() {
        let t = table();
        let v = Vars {
            table: &t,
            status: 7,
            arg0: "bsh",
            bang: 3,
        };
        assert_eq!(fields(&lx("$?"), &v), vec!["7"]);
        assert_eq!(fields(&lx("x$?y"), &v), vec!["x7y"]);
        assert_eq!(fields(&lx("$!"), &v), vec!["3"]);
        let vn = Vars {
            table: &t,
            status: 0,
            bang: -1,
            arg0: "bsh",
        };
        assert_eq!(fields(&lx("$!"), &vn), Vec::<String>::new()); // 未设消词
        assert_eq!(fields(&lx("\"$!\""), &vn), vec![""]); // quoted 保空
    }

    #[test]
    fn fields_op_fusion_adjacent() {
        // Op 融合字面并入无 Sep 邻接字段：`a>|b` 管道一段名 "a>"（B4 保距）。
        let t = table();
        let v = vs(&t);
        let items = lx("a>|b");
        let gs = groups_at(&items, Op::Pipe);
        assert_eq!(gs.len(), 2);
        assert_eq!(fields(gs[0], &v), vec!["a>"]);
        assert_eq!(fields(gs[1], &v), vec!["b"]);
        // 整流（链分组前）无 Sep 全融合。
        assert_eq!(fields(&items, &v), vec!["a>|b"]);
    }

    #[test]
    fn fields_op_fusion_spaced() {
        // `a | b > c`：段参 [>,c] 保距（今日 split_pipe_seg 同观测）。
        let t = table();
        let v = vs(&t);
        let items = lx("a | b > c");
        let gs = groups_at(&items, Op::Pipe);
        assert_eq!(gs.len(), 2);
        assert_eq!(fields(gs[0], &v), vec!["a"]);
        assert_eq!(fields(gs[1], &v), vec!["b", ">", "c"]);
    }

    #[test]
    fn fields_op_fusion_chain_group() {
        // `a|||b` 链二组 = [Op(Pipe), Word(b)]——fields 融合 "|b"（消费层
        // 管道臂段空校验 usage 2 同观测）。
        let t = table();
        let v = vs(&t);
        let items = lx("a|||b");
        let cg = groups_at(&items, Op::Or);
        assert_eq!(cg.len(), 2);
        assert_eq!(fields(cg[0], &v), vec!["a"]);
        assert_eq!(fields(cg[1], &v), vec!["|b"]);
    }

    #[test]
    fn word_texts_semicolon_and_arg0_restore() {
        // `;` 融合与 fields 同律；Arg0 还源 `$0` 字面（unset 名域零渗漏）。
        assert_eq!(word_texts(&lx("a ; b")), vec!["a", ";", "b"]);
        assert_eq!(word_texts(&lx("a;b")), vec!["a;b"]);
        assert_eq!(word_texts(&lx("$0")), vec!["$0"]);
        assert_eq!(word_texts(&lx("x$0y")), vec!["x$0y"]);
        assert_eq!(word_texts(&lx("\"$0\"")), vec!["$0"]);
        assert_eq!(word_texts(&lx("'$0'")), vec!["$0"]);
    }


    // ======================== word_texts：剥引号不展开 ========================

    #[test]
    fn word_texts_basic() {
        assert_eq!(word_texts(&lx("unset A B_2")), vec!["unset", "A", "B_2"]);
        assert_eq!(word_texts(&lx("unset 'A'")), vec!["unset", "A"]);
        assert_eq!(word_texts(&lx("unset \"A B\"")), vec!["unset", "A B"]);
        // 引号内空白不是 Sep——单词。
        assert_eq!(word_texts(&lx("'a b'")), vec!["a b"]);
    }

    #[test]
    fn word_texts_dollar_restore() {
        // Var/Status/Bang 还源文本（不展开）——`unset $A` 字面名 `$A` 零漂。
        assert_eq!(word_texts(&lx("unset $A")), vec!["unset", "$A"]);
        assert_eq!(word_texts(&lx("x=$?")), vec!["x=$?"]);
        assert_eq!(word_texts(&lx("$!")), vec!["$!"]);
        assert_eq!(word_texts(&lx("\"$A\"")), vec!["$A"]);
    }

    #[test]
    fn word_texts_op_fusion() {
        // Op 融合与 fields 同律：无 Sep 邻接整流融合、Sep 断字段。
        assert_eq!(word_texts(&lx("a>|b")), vec!["a>|b"]);
        assert_eq!(word_texts(&lx("a | b")), vec!["a", "|", "b"]);
        assert_eq!(word_texts(&lx("a b")), vec!["a", "b"]);
    }

    // ============= strip_bg：berry-jobs 语料整迁＋引号感知三形 =============

    #[test]
    fn strip_basic_amp_tail() {
        assert_eq!(strip_bg("a &"), ("a", true));
        assert_eq!(strip_bg("a&"), ("a", true));
        assert_eq!(strip_bg("a && b &"), ("a && b", true));
        assert_eq!(strip_bg("A=1 &"), ("A=1", true));
        assert_eq!(strip_bg("run hello &"), ("run hello", true));
        // 检测基座＝trim 后文本：首尾空白不碍剥离，true 路径回 trim 口径。
        assert_eq!(strip_bg("  run hello &  "), ("run hello", true));
        assert_eq!(strip_bg("a\t&"), ("a", true));
    }

    #[test]
    fn strip_loop_multiple_tails() {
        assert_eq!(strip_bg("a& &"), ("a", true));
        // 审查 note 钉板：剥后余裸 & 的角落形（循环剥至 len 1 即停）。
        assert_eq!(strip_bg("& &"), ("&", true));
        assert_eq!(strip_bg("a & &"), ("a", true));
        assert_eq!(strip_bg("run hello& &"), ("run hello", true));
    }

    #[test]
    fn strip_double_amp_tail_stops() {
        assert_eq!(strip_bg("a &&"), ("a &&", false));
        assert_eq!(strip_bg("run hello &&"), ("run hello &&", false));
        assert_eq!(strip_bg("a && "), ("a && ", false));
        assert_eq!(strip_bg("&&"), ("&&", false));
    }

    #[test]
    fn strip_never_when_tail_not_amp() {
        assert_eq!(strip_bg("a&&&b"), ("a&&&b", false));
        assert_eq!(strip_bg("P=a&b"), ("P=a&b", false));
        assert_eq!(strip_bg("run a&b"), ("run a&b", false));
        assert_eq!(strip_bg("a & b"), ("a & b", false));
        assert_eq!(strip_bg("hello"), ("hello", false));
        assert_eq!(strip_bg(""), ("", false));
    }

    #[test]
    fn strip_bare_amp_not_stripped() {
        assert_eq!(strip_bg("&"), ("&", false));
        assert_eq!(strip_bg("  &  "), ("  &  ", false));
        assert_eq!(strip_bg("   "), ("   ", false));
    }

    #[test]
    fn strip_false_path_returns_original_slice() {
        for line in ["P=a&b", "a &&", "a&&&b", "&", "a & b", ""] {
            let (rest, bg) = strip_bg(line);
            assert!(!bg);
            assert!(std::ptr::eq(rest, line));
        }
    }

    #[test]
    fn strip_quote_aware_forms() {
        // 引号三形（L4）：良构闭区尾是闭引号字节非 &——唯未闭合行尾 & 落区内。
        let (r, bg) = strip_bg("echo \"a\" &");
        assert!(bg);
        assert_eq!(r, "echo \"a\"");
        let (r, bg) = strip_bg("echo \"&\"");
        assert!(!bg);
        assert_eq!(r, "echo \"&\"");
        let (r, bg) = strip_bg("echo \"a&");
        assert!(!bg);
        assert_eq!(r, "echo \"a&");
        let (r, bg) = strip_bg("echo 'a&");
        assert!(!bg);
        assert_eq!(r, "echo 'a&");
        let (r, bg) = strip_bg("echo 'a' &");
        assert!(bg);
        assert_eq!(r, "echo 'a'");
        let (r, bg) = strip_bg("run \"a b\" &");
        assert!(bg);
        assert_eq!(r, "run \"a b\"");
        // 循环剥与引号感知共存。
        let (r, bg) = strip_bg("echo 'x' & &");
        assert!(bg);
        assert_eq!(r, "echo 'x'");
    }

    #[test]
    fn strip_quote_escapes_consistency() {
        // 双引号内 \" 不闭区——尾 & 在区内不剥（与 lex 状态机同律）。
        let line = "echo \"a\\\" &"; // echo "a\" &
        let (r, bg) = strip_bg(line);
        assert!(!bg);
        assert_eq!(r, line);
        // 未引号 \ 是字面（裁决 4）——不转义其后引号：\" & 开区后尾 & 区内不剥。
        let line = r#"echo \" &"#;
        let (r, bg) = strip_bg(line);
        assert!(!bg);
        assert_eq!(r, line);
        // 双引号内 \\ 转义——区闭，尾 & 区外照剥。
        let (r, bg) = strip_bg(r#"echo "a\\" &"#);
        assert!(bg);
        assert_eq!(r, r#"echo "a\\""#);
    }

    #[test]
    fn strip_comment_tail_amp_not_stripped() {
        // D7：注释内尾 `&` 不剥（`# … &`＝前台＋整行注释 POSIX 形）——
        // 词首 `#` 截停使 ends_outside_quotes 视同区内。
        for line in [
            "# c &",
            "# &",
            "run x # y &",
            "a ; # b &",
            "a #b &",
            "  # z &  ",
        ] {
            let (r, bg) = strip_bg(line);
            assert!(!bg, "误剥:{line:?}");
            assert_eq!(r, line);
        }
    }

    #[test]
    fn strip_comment_word_start_edges() {
        // 非词首 `#` 不截停——照常剥：词中 `a#b`、闭引号续词 `"x"#y`、
        // 引号区内 `#`（数据）；词首判含空白后与引号闭区后续词两向钉板。
        let (r, bg) = strip_bg("a#b &");
        assert!(bg);
        assert_eq!(r, "a#b");
        let (r, bg) = strip_bg("\"x\"#y &");
        assert!(bg);
        assert_eq!(r, "\"x\"#y");
        let (r, bg) = strip_bg("echo \"#x\" &");
        assert!(bg);
        assert_eq!(r, "echo \"#x\"");
        let (r, bg) = strip_bg("run \"a\" # b &");
        assert!(!bg);
        assert_eq!(r, "run \"a\" # b &");
        let (r, bg) = strip_bg("'a' # b &");
        assert!(!bg);
        assert_eq!(r, "'a' # b &");
    }

    #[test]
    fn strip_comment_after_amp_conservative() {
        // 词首判把单 `&` 并入算符字节集（保守近似）：`a&#b &` 的 `&` 后
        // `#` 判词首 → 不剥（lex 律此处 `#` 是词中字面——两函数分歧记面；
        // 少剥不误剥：整行前台跑 `a&#b`＋字面 `&` 参，同 `a & b` 形）。
        let (r, bg) = strip_bg("a&#b &");
        assert!(!bg);
        assert_eq!(r, "a&#b &");
        // `&&` 是算符——其后 `#` 词首注释，lex/strip_bg 同判。
        let (r, bg) = strip_bg("a&&#b &");
        assert!(!bg);
        assert_eq!(r, "a&&#b &");
    }

    #[test]
    fn strip_bg_amp_before_comment_is_bg() {
        // F209：`&` 在词首注释之前——先按 lex 同律截注释再走剥离环，照剥。
        assert_eq!(strip_bg("a & # c"), ("a", true));
        assert_eq!(strip_bg("run hello & # y"), ("run hello", true));
        assert_eq!(strip_bg("a& # b"), ("a", true));
        assert_eq!(strip_bg("a\t& # c"), ("a", true));
        assert_eq!(strip_bg("a & & # c"), ("a", true));
        assert_eq!(strip_bg("echo \"a\" & # c"), ("echo \"a\"", true));
        // U+3000 是 Sep：两枚都紧邻被剥的 `&`，随 trim/trim_end 一并剥掉（与
        // 无注释形 `a<U+3000>&` 同果）；词间那枚保留。
        assert_eq!(strip_bg("a\u{3000}&\u{3000}# c"), ("a", true));
        assert_eq!(strip_bg("a\u{3000}b & # c"), ("a\u{3000}b", true));
        // 注释后的引号落在注释内，不构成未闭合。
        assert_eq!(strip_bg("echo \"a\" & # \""), ("echo \"a\"", true));
    }

    #[test]
    fn strip_bg_comment_forms_still_fg_after_cut() {
        // 末行是行为翻正：保守扫描不认 Unicode 空白后的注释，旧判把注释内
        // 的 `&` 当后台符；lex 同律截注释后按前台处理（与 D7 原意一致）。
        for line in [
            "# c &", "# &", "run x # y &", "a ; # b &", "a #b &", "  # z &  ", "a&#b &",
            "a&&#b &", "x &#c", "echo \"a&", "a\u{3000}# c &",
        ] {
            let (r, bg) = strip_bg(line);
            assert!(!bg, "误剥:{line:?}");
            assert_eq!(r, line);
            assert!(std::ptr::eq(r, line));
        }
    }


    /// berry-jobs 原盲版的镜像（L4 等价证明的对拍基线——零引号字节语料逐条
    /// 同果；盲版本体已于 2026-11-24 删除，镜像留作基线）。
    fn strip_bg_blind(line: &str) -> (&str, bool) {
        let mut rest = line.trim();
        let mut bg = false;
        loop {
            let b = rest.as_bytes();
            if b.len() >= 2 && b[b.len() - 1] == b'&' && b[b.len() - 2] != b'&' {
                rest = rest[..b.len() - 1].trim_end();
                bg = true;
            } else {
                break;
            }
        }
        if bg {
            (rest, true)
        } else {
            (line, false)
        }
    }

    #[test]
    fn strip_blind_aware_equivalence() {
        // 良构（零引号字节）输入盲/感知逐条对拍——L4 等价证明的语料执法。
        for line in [
            "a &", "a&", "a &&", "a& &", "a&&&b", "P=a&b", "run a&b", "&", "   ", "",
            "a & b", "  run hello &  ", "a\t&", "& &", "a && ", "run hello& &",
        ] {
            assert_eq!(strip_bg(line), strip_bg_blind(line), "盲/感知分歧:{line:?}");
        }
    }

    // ================ 恒等金样族（背景 12 全表逐条手算钉板） ================

    #[test]
    fn golden_pipe_redirect_args() {
        // `a | b > c` 二段参 [>,c]——今日 split_pipe_seg(" b > c ") 同观测。
        let t = table();
        let v = vs(&t);
        let items = lx("a | b > c");
        let gs = groups_at(&items, Op::Pipe);
        assert_eq!(fields(gs[1], &v), vec!["b", ">", "c"]);
    }

    #[test]
    fn golden_pipe_name_fusion() {
        // `a>|b` 段名 "a>"——今日段参同观测（B4 保距）。
        let t = table();
        let v = vs(&t);
        let items = lx("a>|b");
        let gs = groups_at(&items, Op::Pipe);
        assert_eq!(fields(gs[0], &v), vec!["a>"]);
        assert_eq!(fields(gs[1], &v), vec!["b"]);
    }

    #[test]
    fn golden_message_distance() {
        // `foo   bar` 消息距：not-found 文案用 render 全组文本保内距空格。
        let t = table();
        let v = vs(&t);
        assert_eq!(render(&lx("foo   bar"), &v), "foo   bar");
    }

    #[test]
    fn golden_chain_amp_triplex() {
        // `a&&&b` 今日＝段 ["a","&b"]——token 模型同形。
        let t = table();
        let v = vs(&t);
        let items = lx("a&&&b");
        let cg = groups_at(&items, Op::And);
        assert_eq!(cg.len(), 2);
        assert_eq!(fields(cg[0], &v), vec!["a"]);
        assert_eq!(fields(cg[1], &v), vec!["&b"]);
    }

    #[test]
    fn golden_assignment_value_domain() {
        // 赋值值域吃整段余文：`A=1 > f` 值 "1 > f" 不落重定向（保持）。仅限赋值
        // 词后无命令词的形（Legacy 与 Bare）；后跟命令词时见 `split_assignments`。
        let t = table();
        let v = vs(&t);
        let items = lx("A=1 > f");
        // 首词首段 unquoted Lit "A=1"（赋值形检测锚——bsh P3 消费）。
        match &items[0] {
            Item::Word(w) => assert_eq!(w.pieces[0], lit("A=1", Quote::None)),
            other => panic!("首 Item 应为 Word: {other:?}"),
        }
        assert_eq!(render(&items, &v), "A=1 > f");
        // `RC=$?` 进时 status 保形。
        assert_eq!(render(&lx("RC=$?"), &v), "RC=7");
        // `A="a b"` 值 a b（新增引号面）。
        assert_eq!(render(&lx("A=\"a b\""), &v), "A=a b");
    }

    #[test]
    fn golden_bare_amp_literal() {
        // `a & b` 今日 & 字面进裸名参数——fields 三词保持。
        let t = table();
        let v = vs(&t);
        assert_eq!(fields(&lx("a & b"), &v), vec!["a", "&", "b"]);
    }

    #[test]
    fn golden_empty_chain_segment() {
        // 空段跳过：`a &&` 尾组空、`&& a` 首组空（前导操作符承袭 status 闸）。
        let items = lx("a &&");
        let cg = groups_at(&items, Op::And);
        assert_eq!(cg.len(), 2);
        assert!(cg[1].is_empty());
        let items = lx("&& a");
        let cg = groups_at(&items, Op::And);
        assert_eq!(cg.len(), 2);
        assert!(cg[0].is_empty());
    }

    #[test]
    fn golden_chain_short_circuit_shape() {
        // 链短路（跳过段不求值不碰 status——bsh 消费层）的 Item 锚面。
        assert_eq!(
            lx("a && b || c"),
            vec![
                lw("a"),
                sep(" "),
                op(Op::And),
                sep(" "),
                lw("b"),
                sep(" "),
                op(Op::Or),
                sep(" "),
                lw("c")
            ]
        );
    }

    #[test]
    fn golden_empty_command_redirect() {
        // `> f` 空命令返 0 不建目标——探针空判（fields 空）的 berry-lex 侧锚。
        let t = table();
        let v = vs(&t);
        assert_eq!(fields(before_redirect(&lx("> f")), &v), Vec::<String>::new());
        assert_eq!(
            fields(before_redirect(&lx(">> f")), &v),
            Vec::<String>::new()
        );
    }

    #[test]
    fn golden_empty_expansion_redirect() {
        // `$空 > f` 同落空判（展开空吞词——do_redirect 探针勘误的观测等价面）。
        let t = table();
        let v = vs(&t);
        assert_eq!(
            fields(before_redirect(&lx("$EMPTY > f")), &v),
            Vec::<String>::new()
        );
    }

    #[test]
    fn golden_no_op_from_expansion() {
        // G2 反注入：`P=a|b` 后 `echo $P`——items 零 Op（展开产物永为数据）。
        let items = lx("echo $PIPE");
        assert!(items.iter().all(|it| !matches!(it, Item::Op(_))));
    }

    #[test]
    fn golden_pipe_name_from_var() {
        // `$P | cat`（P=a|b）首管道组 fields ["a|b"]——段名终值校验（拒 '|'）
        // 保留在消费层（⑨ 钉板前置锚）。
        let t = table();
        let v = vs(&t);
        let items = lx("$PIPE | cat");
        let gs = groups_at(&items, Op::Pipe);
        assert_eq!(gs.len(), 2);
        assert_eq!(fields(gs[0], &v), vec!["a|b"]);
        assert_eq!(fields(gs[1], &v), vec!["cat"]);
    }

    #[test]
    fn golden_owner_examples() {
        // owner 令三例的词面/argv/echo 面（路径端到端挂三镜墙专刀）。
        let t = table();
        let v = vs(&t);
        assert_eq!(render(&lx("echo \"hello world\""), &v), "echo hello world");
        assert_eq!(
            fields(&lx("echo \"hello world\""), &v),
            vec!["echo", "hello world"]
        );
        assert_eq!(fields(&lx("grep \"a|b\" f"), &v), vec!["grep", "a|b", "f"]);
        assert_eq!(
            fields(&lx("cat \"file with spaces\""), &v),
            vec!["cat", "file with spaces"]
        );
        assert_eq!(fields(&lx("echo \"x>y\""), &v), vec!["echo", "x>y"]);
        assert_eq!(fields(&lx("hexyl \"a b\""), &v), vec!["hexyl", "a b"]);
        // `echo 'a && b'` 无链切——引号内 && 是数据。
        assert_eq!(fields(&lx("echo 'a && b'"), &v), vec!["echo", "a && b"]);
    }

    #[test]
    fn golden_echo_backslash_literal() {
        // `echo a\b` 输出 `a\b`（今日观测）——恒等契约裁决 4 钉板。
        let t = table();
        let v = vs(&t);
        assert_eq!(render(&lx("echo a\\b"), &v), "echo a\\b");
    }

    #[test]
    fn golden_echo_double_space_distance() {
        // `echo a  b` 双空格保距——render 保距（echo 自 F186 起走 fields 拼接，
        // 多空格不再保距）。
        let t = table();
        let v = vs(&t);
        assert_eq!(render(&lx("echo a  b"), &v), "echo a  b");
    }

    // ============ 简单命令头助手：赋值前缀/不受支持重定向/命令头 ============

    #[test]
    fn assignment_of_name_scan() {
        assert_eq!(assignment_of("A=1"), Some(("A", "1")));
        assert_eq!(assignment_of("_x9="), Some(("_x9", "")));
        assert_eq!(assignment_of("A=a=b"), Some(("A", "a=b")));
        for s in ["", "A", "1A=1", "echo X=1", "A-B=1", "=x", "a b=1"] {
            assert_eq!(assignment_of(s), None, "{s:?}");
        }
    }

    #[test]
    fn is_assignment_word_forms() {
        // 仅未引号字面 `name=` 起头的词是赋值词：引号名、展开名、裸名、
        // 数字起头、带连字符的名都不是。
        let is_a = |s: &str| match lex(s).ok().and_then(|l| l.items.into_iter().next()) {
            Some(Item::Word(w)) => is_assignment_word(&w),
            _ => false,
        };
        for s in ["A=1", "A=", "A=$?", "A=\"a b\"", "_x=1 y"] {
            assert!(is_a(s), "{s:?}");
        }
        for s in ["\"A\"=x", "'A'=x", "$A=1", "echo", "A", "1A=1", "A-B=1", "=x"] {
            assert!(!is_a(s), "{s:?}");
        }
    }

    #[test]
    fn assignment_of_word_value_domain() {
        let t = table();
        let v = vs(&t);
        let aw = |s: &str| {
            lex(s).ok().and_then(|l| match l.items.first() {
                Some(Item::Word(w)) => assignment_of_word(w, &v),
                _ => None,
            })
        };
        let p = |n: &str, x: &str| Some((n.to_string(), x.to_string()));
        assert_eq!(aw("A=1"), p("A", "1"));
        assert_eq!(aw("A=\"a b\""), p("A", "a b"));
        assert_eq!(aw("RC=$?"), p("RC", "7"));
        assert_eq!(aw("A=$V"), p("A", "a b"));
        assert_eq!(aw("A=x$V\"y\""), p("A", "xa by"));
        assert_eq!(aw("\"A\"=x"), None);
        assert_eq!(aw("$A=1"), None);
        assert_eq!(aw("echo"), None);
    }

    #[test]
    fn split_assignments_none_forms() {
        for s in [
            "", "echo hi", "A", "A B=1", "$A=1 x", "\"A\"=x", "|B=1", ">x=1", "1A=1",
            "export K=V", "unset A",
        ] {
            assert_eq!(split_assignments(&lx(s)), AssignSplit::None, "{s:?}");
        }
    }

    #[test]
    fn split_assignments_bare_and_legacy_forms() {
        for s in ["A=1", "A=1 ", "A=1 B=2", "A=\"x y\"", "A=$?", "A=1 B=$A"] {
            assert_eq!(split_assignments(&lx(s)), AssignSplit::Bare, "{s:?}");
        }
        // 链操作符形在 bsh 侧先被 chain_groups 切走，此处只钉函数层口径。
        for s in [
            "P=a|b", "A=1 > f", "A=1 | cat", "A=1 >> f", "A=1>f", "A=1 B=2 > f", "P=a>b",
            "A=1 ; x",
        ] {
            assert_eq!(split_assignments(&lx(s)), AssignSplit::Legacy, "{s:?}");
        }
    }

    #[test]
    fn split_assignments_prefix_forms() {
        // tail 借自 lx(s) 的临时 Item 流——比对在闭包内完成，不外带借用。
        let p = |s: &str, count: usize, tail: &str| {
            match split_assignments(&lx(s)) {
                AssignSplit::Prefix { count: c, tail: t } => {
                    assert_eq!(c, count, "{s:?}");
                    assert_eq!(t, lx(tail).as_slice(), "{s:?}");
                }
                other => panic!("应 Prefix: {other:?}"),
            }
        };
        p("A=1 cmd", 1, "cmd");
        p("A=1 B=2 cmd x y", 2, "cmd x y");
        p("A=$? echo $A", 1, "echo $A");
        p("A=1\techo\tx", 1, "echo\tx");
        p("A=1 cmd > f", 1, "cmd > f");
        p("A=1 cmd | cat", 1, "cmd | cat");
        p("A=1 \"$V\"", 1, "\"$V\"");
        p("A=1 $E", 1, "$E");
    }

    #[test]
    fn unsupported_redirect_io_number_and_amp_forms() {
        assert_eq!(unsupported_redirect(&lx("echo hi 2> F")).as_deref(), Some("2>"));
        assert_eq!(unsupported_redirect(&lx("echo hi 2>>F")).as_deref(), Some("2>>"));
        assert_eq!(unsupported_redirect(&lx("cat 33> a")).as_deref(), Some("33>"));
        assert_eq!(unsupported_redirect(&lx("echo hi &> F")).as_deref(), Some("&>"));
        assert_eq!(unsupported_redirect(&lx("echo hi &>> F")).as_deref(), Some("&>>"));
        // 左起首命中：`<` 在 `2>` 之前先报。
        assert_eq!(unsupported_redirect(&lx("cat < 2> F")).as_deref(), Some("<"));
    }

    #[test]
    fn unsupported_redirect_input_lt_forms() {
        for s in ["cat < F", "cat <F", "sort <<EOF", "echo a<b", "echo hi > a<b"] {
            assert_eq!(unsupported_redirect(&lx(s)).as_deref(), Some("<"), "{s:?}");
        }
    }

    #[test]
    fn unsupported_redirect_data_not_flagged() {
        for s in [
            "a > b", "echo hi 2 > F", "echo a2>b", "echo hi > 2f", "echo hi & > F", "cat 2",
            "echo 'a<b'", "echo \"a<b\"", "echo $P", "a >> b",
        ] {
            assert_eq!(unsupported_redirect(&lx(s)), None, "{s:?}");
        }
    }

    #[test]
    fn command_head_identity_and_rest() {
        let t = table();
        let v = vs(&t);
        let h = |s: &str| command_head(&lx(s), &v);
        let want = |name: &str, args: &[&str], cmd_idx: usize| {
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            let has = !args.is_empty();
            let rest = args.join(" ");
            Some(Head { name: name.into(), has_args: has, rest, args, cmd_idx })
        };
        assert_eq!(h("echo hi"), want("echo", &["hi"], 0));
        assert_eq!(h("echo"), want("echo", &[], 0));
        // 余文是 args 的单空格拼接（不保距）。
        assert_eq!(h("echo  a  b "), want("echo", &["a", "b"], 0));
        assert_eq!(h("cat\ta b"), want("cat", &["a", "b"], 0));
        assert_eq!(h("cd\u{3000}RAM"), want("cd", &["RAM"], 0));
        assert_eq!(h("export  -p"), want("export", &["-p"], 0));
        assert_eq!(h("\"echo\" hi"), want("echo", &["hi"], 0));
        // 展开致空的参数不成字段——不算带参（`uname $EMPTY` 是裸 uname）。
        assert_eq!(h("uname $EMPTY"), want("uname", &[], 0));
        assert_eq!(h(""), None);
        assert_eq!(h("$EMPTY"), None);
        // W="  b  "：无引号展开按空白分裂，首字段是 b（非展开致空）。
        assert_eq!(h("$W"), want("b", &[], 0));
        // 首项是操作符：纯操作符组无命令词 → None；Op 融合字面并入相邻词。
        assert_eq!(h(">"), None);
        assert_eq!(h("|B=1"), want("|B=1", &[], 1));
        // 空引号的空字段保留：命令名是空串、无实参。
        assert_eq!(h("\"\""), want("", &[], 0));
    }

    #[test]
    fn command_head_expansion_first_word() {
        let t = vec![
            ("E".to_string(), "echo".to_string()),
            ("SP".to_string(), " ".to_string()),
        ];
        let v = Vars { table: &t, status: 0, bang: -1, arg0: "bsh" };
        let h = |s: &str| command_head(&lx(s), &v);
        assert_eq!(h("$E hi"), want_head("echo", &["hi"], 0));
        assert_eq!(h("$E"), want_head("echo", &[], 0));
        assert_eq!(h("$SP"), None);
    }

    /// 测试侧的 Head 构造（四视图自洽：has 取 args 非空、rest 取单空格拼接）。
    fn want_head(name: &str, args: &[&str], cmd_idx: usize) -> Option<Head> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let has_args = !args.is_empty();
        let rest = args.join(" ");
        Some(Head { name: name.into(), has_args, rest, args, cmd_idx })
    }

    // 行首展开致空：命令名、实参、余文与命令词下标同锚到产出首字段的词项。
    // 身份取 fields 首字段而余文按源文本首个词项起算，会把命令名混进余文、
    // 把无参内建判成带参——四视图必须同锚。
    #[test]
    fn command_head_vanished_leading_word() {
        let t = vec![
            ("E".to_string(), String::new()),
            ("C".to_string(), "cd /etc".to_string()),
            ("V".to_string(), "7".to_string()),
        ];
        let v = Vars { table: &t, status: 0, bang: -1, arg0: "bsh" };
        let h = |s: &str| command_head(&lx(s), &v);
        assert_eq!(h("$E pwd"), want_head("pwd", &[], 2));
        assert_eq!(h("$E cat f"), want_head("cat", &["f"], 2));
        assert_eq!(h("$E uname"), want_head("uname", &[], 2));
        // E 未设（表里没有）与设为空同形。
        let v0 = Vars { table: &[], status: 0, bang: -1, arg0: "bsh" };
        assert_eq!(command_head(&lx("$E pwd"), &v0), want_head("pwd", &[], 2));
        // 命令词自身产出多个字段：首字段是命令名，其余是实参。
        assert_eq!(h("$C"), want_head("cd", &["/etc"], 0));
        // 行首纯空白展开同样不占位；连排多个致空词逐个跳过。
        let t2 = vec![
            ("E".to_string(), String::new()),
            ("SP".to_string(), " ".to_string()),
            ("V".to_string(), "7".to_string()),
        ];
        let v2 = Vars { table: &t2, status: 0, bang: -1, arg0: "bsh" };
        assert_eq!(command_head(&lx("$SP echo x"), &v2), want_head("echo", &["x"], 2));
        assert_eq!(command_head(&lx("$E $SP echo $V"), &v2), want_head("echo", &["7"], 4));
        // 致空词夹在实参之间：不占位，余文按字段拼接。
        assert_eq!(command_head(&lx("echo a $E b"), &v2), want_head("echo", &["a", "b"], 0));
    }

    // 余文的字段拼接式（bsh 现行口径）与已退役的「命令词之后各项 render 再
    // trim」的分叉面留档——两式只在单空格、无空字段、无致空词时逐字节同。
    #[test]
    fn command_head_rest_join_vs_render_trim() {
        let t = vec![("E".to_string(), String::new()), ("V".to_string(), "a  b".to_string())];
        let v = Vars { table: &t, status: 0, bang: -1, arg0: "bsh" };
        let pair = |s: &str| {
            let items = lx(s);
            let h = command_head(&items, &v).expect("应有命令头");
            let old = render(&items[h.cmd_idx + 1..], &v);
            (old.trim().to_string(), h.rest, h.args)
        };
        // 逐字节同：单空格分隔、无空字段。
        for s in ["cat f", "cat /etc/mtab", "cat \"a b\"", "cat $E f", "kill %1", "sleep 1 "] {
            let (old, new, _) = pair(s);
            assert_eq!(old, new, "{s:?}");
        }
        // 分叉：多空格 / tab / 展开值内部多空格 / 空引号字段 / 致空词夹实参。
        assert_eq!(pair("type a  b"), ("a  b".into(), "a b".into(), vec!["a".into(), "b".into()]));
        assert_eq!(pair("type a\tb"), ("a\tb".into(), "a b".into(), vec!["a".into(), "b".into()]));
        assert_eq!(pair("cat $V"), ("a  b".into(), "a b".into(), vec!["a".into(), "b".into()]));
        assert_eq!(pair("kill \"\" %1"), ("%1".into(), " %1".into(), vec![String::new(), "%1".into()]));
        assert_eq!(pair("cat \"\" f"), ("f".into(), " f".into(), vec![String::new(), "f".into()]));
        assert_eq!(pair("sleep \"\" 1"), ("1".into(), " 1".into(), vec![String::new(), "1".into()]));
        assert_eq!(pair("cat a $E b"), ("a  b".into(), "a b".into(), vec!["a".into(), "b".into()]));
    }

    #[test]
    fn golden_injection_adversarial() {
        // F194：变量值含操作符字节——命令位（裸 `$X`）展开后 items 零 Op
        // （值里的 `;`/`#`/`&&`/`|` 不成语法）；fields 只按空白分裂、不产
        // Op；重定向目标位（`echo hi > $RDIR`）唯一 Op 是字面 `>`，目标词
        // 整体是数据。bsh cli ㉑ 消费同一语料断言码、vars 表、status 不变。
        let t = table();
        let v = vs(&t);
        for src in ["$PIPE", "$SEMI", "$HASH", "$AND", "$RDIR"] {
            let items = lx(src);
            assert!(
                items.iter().all(|it| !matches!(it, Item::Op(_))),
                "展开产物生 Op:{src}"
            );
        }
        assert_eq!(fields(&lx("$SEMI"), &v), vec!["true;__SX=1"]);
        assert_eq!(fields(&lx("$HASH"), &v), vec!["#", "__HX=1"]);
        assert_eq!(fields(&lx("$AND"), &v), vec!["true", "&&", "__AX=1"]);
        assert_eq!(render(&lx("$AND"), &v), "true && __AX=1");
        let items = lx("echo hi > $RDIR");
        assert_eq!(items.iter().filter(|it| matches!(it, Item::Op(_))).count(), 1);
        assert_eq!(fields(&items, &v), vec!["echo", "hi", ">", "__inj>y"]);
    }
}
