//! berry-ptyface——终端计划 刀 5：Termios 行规纯核。
//!
//! Raw/Cooked/Echo/ISIG 四模式 + 行缓冲 + 特殊字符处理。
//!
//! 纯面纪律：行规状态机/输入变换 = 零 I/O 纯函数。
//!
//! 几条口径（2026-12-09 巡检后写明）：退格、删行、EOF 只在规范模式（`icanon`）下是特殊字符；
//! 信号字符只看 `isig`；流控（Ctrl-S、Ctrl-Q）没有开关，非 raw 下一律拦；raw 与非规范都是
//! 一字节一取，不往缓冲里攒；规范模式下缓冲满了，字节丢掉并回 [`InputResult::Overflow`]。
//! `echo` 这一位本核不消费——回显归调用方。
#![cfg_attr(not(test), no_std)]

/// 终端模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Termios {
    /// 输入模式旗。
    pub raw: bool,        // raw 模式：输入直通（无行缓冲/无回显/无信号）
    pub echo: bool,      // 回显
    pub isig: bool,      // 信号生成（Ctrl-C=SIGINT/Ctrl-Z=SIGTSTP）
    pub icanon: bool,    // 规范模式（行缓冲）
    pub icrnl: bool,     // CR→NL
}

impl Termios {
    pub fn cooked() -> Termios {
        Termios { raw: false, echo: true, isig: true, icanon: true, icrnl: true }
    }

    pub fn raw_mode() -> Termios {
        Termios { raw: true, echo: false, isig: false, icanon: false, icrnl: false }
    }
}

/// 特殊控制字符（cc 数组的语义位）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialChar {
    Intr,  // Ctrl-C (0x03)
    Quit,  // Ctrl-\ (0x1C)
    Erase, // Backspace/Del (0x7F)
    Kill,  // Ctrl-U (0x15)
    Eof,   // Ctrl-D (0x04)
    Start, // Ctrl-Q (0x11)
    Stop,  // Ctrl-S (0x13)
    Susp,  // Ctrl-Z (0x1A)
}

impl SpecialChar {
    pub fn from_byte(b: u8) -> Option<SpecialChar> {
        match b {
            0x03 => Some(SpecialChar::Intr),
            0x1C => Some(SpecialChar::Quit),
            0x7F | 0x08 => Some(SpecialChar::Erase),
            0x15 => Some(SpecialChar::Kill),
            0x04 => Some(SpecialChar::Eof),
            0x11 => Some(SpecialChar::Start),
            0x13 => Some(SpecialChar::Stop),
            0x1A => Some(SpecialChar::Susp),
            _ => None,
        }
    }

    /// 信号编号（如有）。
    pub fn signal(&self) -> Option<u8> {
        match self {
            SpecialChar::Intr => Some(2),  // SIGINT
            SpecialChar::Quit => Some(3),  // SIGQUIT
            SpecialChar::Susp => Some(20), // SIGTSTP
            _ => None,
        }
    }
}

/// 行缓冲状态。
pub struct LineBuffer {
    pub buf: [u8; 256],
    pub len: usize,
    pub term: Termios,
}

/// 输入处理结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputResult {
    /// 字节加入缓冲（未换行——尚不可读）。
    Buffered,
    /// 行完成（NL 或 EOF——缓冲内容可读）。
    Line,
    /// 行被擦除字符回退。
    Erased,
    /// 行被 Kill 清空。
    Killed,
    /// 信号生成（信号编号）。
    Signal(u8),
    /// 流停止（Ctrl-S）。
    Stopped,
    /// 流恢复（Ctrl-Q）。
    Started,
    /// 规范模式下缓冲已满，这个字节没进来（丢了——调用方可以据此响铃或提示）。
    Overflow,
}

impl LineBuffer {
    pub fn new(term: Termios) -> LineBuffer {
        LineBuffer { buf: [0; 256], len: 0, term }
    }

    /// 处理单字节输入。
    ///
    /// 三种形态：
    /// - **规范模式**（`icanon`）：字节攒进行缓冲，换行或 EOF 把这一行交出去。退格、删行、
    ///   EOF 只在这一形态下是特殊字符。缓冲满了之后的字节丢掉，回 [`InputResult::Overflow`]
    ///   ——丢要说出来；满行上的换行照常把这一行交出去（换行自己进不来）。
    /// - **非规范、非 raw**：一字节一取，回 [`InputResult::Line`]，`line()` 里只有这一个字节。
    ///   信号字符与 XON/XOFF 照旧拦。
    /// - **raw**：一切直通，同样一字节一取。
    ///
    /// 一字节一取的两种形态不往缓冲里攒：原先攒到 256 字节就满，满了之后字节丢掉却不说。
    pub fn input(&mut self, b: u8) -> InputResult {
        // CR→NL
        let b = if self.term.icrnl && b == b'\r' { b'\n' } else { b };

        if self.term.raw {
            self.buf[0] = b;
            self.len = 1;
            return InputResult::Line;
        }

        // 非raw：先查特殊字符。
        if let Some(sc) = SpecialChar::from_byte(b) {
            if self.term.isig {
                if let Some(sig) = sc.signal() {
                    return InputResult::Signal(sig);
                }
            }
            // 退格、删行、EOF 只在规范模式下是特殊字符（POSIX：ICANON 关掉后它们就是普通输入）。
            if self.term.icanon {
                match sc {
                    SpecialChar::Erase => {
                        if self.len > 0 { self.len -= 1; }
                        return InputResult::Erased;
                    }
                    SpecialChar::Kill => {
                        self.len = 0;
                        return InputResult::Killed;
                    }
                    SpecialChar::Eof => return InputResult::Line,
                    _ => {}
                }
            }
            // 流控没有开关：非 raw 下一律拦下 Ctrl-S 与 Ctrl-Q。
            match sc {
                SpecialChar::Stop => return InputResult::Stopped,
                SpecialChar::Start => return InputResult::Started,
                _ => {}
            }
        }

        if !self.term.icanon {
            self.buf[0] = b;
            self.len = 1;
            return InputResult::Line; // 非规范：即入即出
        }

        // 规范模式：普通字节入缓冲；满了丢掉，但说出来。
        if self.len >= self.buf.len() {
            return if b == b'\n' { InputResult::Line } else { InputResult::Overflow };
        }
        self.buf[self.len] = b;
        self.len += 1;
        if b == b'\n' {
            return InputResult::Line;
        }
        InputResult::Buffered
    }

    /// 取当前行（不清空）。
    pub fn line(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// 清空行。
    pub fn clear(&mut self) {
        self.len = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cooked_line_builds() {
        let mut lb = LineBuffer::new(Termios::cooked());
        assert_eq!(lb.input(b'H'), InputResult::Buffered);
        assert_eq!(lb.input(b'i'), InputResult::Buffered);
        assert_eq!(lb.input(b'\n'), InputResult::Line);
        assert_eq!(lb.line(), b"Hi\n");
        lb.clear();
        assert_eq!(lb.line(), b"");
    }

    #[test]
    fn erase_backspace() {
        let mut lb = LineBuffer::new(Termios::cooked());
        lb.input(b'A');
        lb.input(b'B');
        assert_eq!(lb.input(0x7F), InputResult::Erased);
        assert_eq!(lb.line(), b"A");
    }

    #[test]
    fn kill_clears() {
        let mut lb = LineBuffer::new(Termios::cooked());
        lb.input(b'A');
        lb.input(b'B');
        lb.input(b'C');
        assert_eq!(lb.input(0x15), InputResult::Killed);
        assert_eq!(lb.len, 0);
    }

    #[test]
    fn ctrl_c_signal() {
        let mut lb = LineBuffer::new(Termios::cooked());
        assert_eq!(lb.input(0x03), InputResult::Signal(2)); // SIGINT
    }

    #[test]
    fn raw_passthrough() {
        let mut lb = LineBuffer::new(Termios::raw_mode());
        assert_eq!(lb.input(b'X'), InputResult::Line); // Raw 即入即出
        assert_eq!(lb.input(0x03), InputResult::Line); // Ctrl-C 直通
    }

    #[test]
    fn isig_off_no_signal() {
        let mut t = Termios::cooked();
        t.isig = false;
        let mut lb = LineBuffer::new(t);
        assert_eq!(lb.input(0x03), InputResult::Buffered); // Ctrl-C 入缓冲
    }

    #[test]
    fn cr_to_nl() {
        let mut lb = LineBuffer::new(Termios::cooked());
        assert_eq!(lb.input(b'\r'), InputResult::Line); // CR→NL→行完成
        assert_eq!(lb.line(), b"\n");
    }

    #[test]
    fn erase_kill_eof_are_ordinary_bytes_outside_canonical_mode() {
        // 退格、删行、EOF 只在规范模式下是特殊字符；规范模式关掉，它们就是普通输入。
        let mut t = Termios::cooked();
        t.icanon = false;
        let mut lb = LineBuffer::new(t);
        for b in [0x7Fu8, 0x08, 0x15, 0x04] {
            assert_eq!(lb.input(b), InputResult::Line, "字节 {b:#x}");
            assert_eq!(lb.line(), &[b], "字节 {b:#x} 原样交出");
        }
        // 规范模式下同样四个字节：两个退格、一个删行、一个 EOF，一个也不入缓冲。
        let mut lb = LineBuffer::new(Termios::cooked());
        assert_eq!(lb.input(0x7F), InputResult::Erased);
        assert_eq!(lb.input(0x08), InputResult::Erased);
        assert_eq!(lb.input(0x15), InputResult::Killed);
        assert_eq!(lb.input(0x04), InputResult::Line);
        assert_eq!(lb.line(), b"");
    }

    #[test]
    fn signals_still_fire_outside_canonical_mode() {
        let mut t = Termios::cooked();
        t.icanon = false;
        let mut lb = LineBuffer::new(t);
        assert_eq!(lb.input(0x03), InputResult::Signal(2));
        assert_eq!(lb.input(0x1A), InputResult::Signal(20));
        assert_eq!(lb.input(0x13), InputResult::Stopped);
        assert_eq!(lb.input(0x11), InputResult::Started);
    }

    #[test]
    fn byte_at_a_time_modes_do_not_stall_at_the_buffer_end() {
        // raw：256 个字节值轮四圈，不调 clear()——每个字节都照常交出，行缓冲里只有它自己。
        let mut lb = LineBuffer::new(Termios::raw_mode());
        for i in 0..1024u32 {
            let b = (i & 0xFF) as u8;
            assert_eq!(lb.input(b), InputResult::Line, "第 {i} 个字节");
            assert_eq!(lb.line(), &[b], "第 {i} 个字节");
            assert_eq!(lb.len, 1);
        }
        // 非规范（非 raw）：小写字母轮着送，同样一字节一取。
        let mut t = Termios::cooked();
        t.icanon = false;
        let mut lb = LineBuffer::new(t);
        for i in 0..1024u32 {
            let b = b'a' + (i % 26) as u8;
            assert_eq!(lb.input(b), InputResult::Line, "第 {i} 个字节");
            assert_eq!(lb.line(), &[b], "第 {i} 个字节");
            assert_eq!(lb.len, 1);
        }
    }

    #[test]
    fn a_full_canonical_line_says_what_it_drops() {
        let mut lb = LineBuffer::new(Termios::cooked());
        for _ in 0..256 {
            assert_eq!(lb.input(b'a'), InputResult::Buffered);
        }
        assert_eq!(lb.len, 256);
        // 缓冲满了：字节丢掉，回执要说，不能装作收下了。
        assert_eq!(lb.input(b'b'), InputResult::Overflow);
        assert_eq!(lb.input(b'b'), InputResult::Overflow);
        assert_eq!(lb.len, 256);
        // 满行上的换行照常把这一行交出去；换行自己进不来。
        assert_eq!(lb.input(b'\n'), InputResult::Line);
        assert_eq!(lb.line(), &[b'a'; 256]);
        // 调用方清空之后照常收。
        lb.clear();
        assert_eq!(lb.input(b'o'), InputResult::Buffered);
        assert_eq!(lb.input(b'k'), InputResult::Buffered);
        assert_eq!(lb.input(b'\n'), InputResult::Line);
        assert_eq!(lb.line(), b"ok\n");
        // 满行上退格腾出一格，后面的字节又收得进。
        let mut lb = LineBuffer::new(Termios::cooked());
        for _ in 0..256 {
            lb.input(b'a');
        }
        assert_eq!(lb.input(0x7F), InputResult::Erased);
        assert_eq!(lb.input(b'z'), InputResult::Buffered);
        assert_eq!(lb.line().len(), 256);
        assert_eq!(lb.line()[255], b'z');
    }
}
