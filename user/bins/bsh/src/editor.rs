//! editor —— C-4 bsh 行编辑器（std 版 mini-readline + Tab 补全）。
//!
//! **归属裁定兑现**（shell设计 §2.4 留档）：console 退化为逐字节透传（内核
//! 无 rootfs/fs 知识——微内核纪律），echo/退格/历史召回/Ctrl-U/**Tab 补全**
//! 全部归 bsh。语义逐字对齐内核时代 console mini-readline（P5 v0.5）：
//! 历史环 8 条 newest-first、非空且≠newest 才入环、`usize::MAX` = live
//! 游标、浏览态编辑已载入行、下翻到 live 清草稿、ESC 状态机三分支含非
//! final 复位落下（对抗审查回归面保持）。
//!
//! Tab 补全（本刀新增）：[`TabSource`] 注入候选源——编辑器状态机对源
//! 无假设（自验用 FakeSrc 确定性喂键；真源 = 内建 ∪ rootfs bin/ + libc
//! 目录视图，见 main.rs `RealSrc`）。切分/匹配/分类/列示全在 berry-complete
//! 纯函数面（host 22 测）——本模块只管喂键与回显字节拼装。
//!
//! 回显契约：`feed` 返回 `Flow::Continue(echo)` 的 echo 由调用方统一
//! `write_all` + `flush`（编辑器不持 stdout）；`Flow::Line(line)` 时调用方
//! 自行回显 `\n`（Enter 的 echo 归调用方——行定稿与执行同拍）；
//! `Flow::Eof(echo)` 空行 Ctrl-D——调用方回显后收杀并退出。
//!
//! UTF-8 边界契约（F184）：行缓冲仍是字节（`LINE_CAP` 仍按字节计），但退格按
//! 「单元」出表、行帽按整字符收拒——多字节字符不因退格或行帽被截成非法序列
//! （定稿处 `from_utf8_lossy` 只兜上游坏字节）。回擦格数恒等于被弹字节数
//! （berry-termio 尾段字节=格自洽；ASCII 逐字节与旧形态全等）。纯函数面
//! （`Seq`/`ingest`/`pop_utf8_char`/`utf8_seq_len`）在 berry-complete（host
//! 测），本模块只持状态与回显拼装。

use berry_complete::{
    complete_from, ingest, pop_utf8_char, render_matches, token_at_eol, Completion, Ingest, Seq,
    Token,
};

/// 提示符（多候选列示后的行重显同用）。
pub const PROMPT: &[u8] = b"bsh> ";
/// 历史环容量（内核时代同值 8）。
const HIST_CAP: usize = 8;
/// 行帽（内核 96 是定长数组约束；std 版放宽到 256——bsh 命令行量级）。
const LINE_CAP: usize = 256;

/// Tab 候选源（注入面——FakeSrc 可确定性自验编辑器状态机）。
pub trait TabSource {
    /// 命令位候选全集（**全名**；双源同名由 complete_from 内部去重——
    /// 调用方不必预归并）。
    fn commands(&mut self, out: &mut Vec<Vec<u8>>);
    /// 路径位候选：dir 下**直接子项名**（不含路径前缀——编辑器只补 base
    /// 段）。dir 形态：`/etc/`（含尾 `/`）或 `.`（cwd）。Err = 源不可用
    /// （无 fs）——Tab 静默无操作（编辑会话不死）。
    fn entries(&mut self, dir: &[u8]) -> Result<Vec<Vec<u8>>, ()>;
}

/// 每键产物。
pub enum Flow {
    /// 继续编辑；echo = 需回显的字节（可为空——控制字节/零命中 Tab）。
    Continue(Vec<u8>),
    /// 行定稿（Enter）——line 不含换行；`\n` 回显归调用方。
    Line(Vec<u8>),
    /// Ctrl-C（0x03，C-4b）：作废当前行（编辑器侧已清行 + 游标回 live；
    /// 作废草稿**不入历史**——hist_push 不调）。杀前台子进程归调用方
    /// （编辑器无子进程知识——feed 循环期恒无前台子进程，等待期的 0x03
    /// 走 collect_fg 杀链不经此处）。echo = "^C\n"；prompt 重显归调用方。
    Interrupt(Vec<u8>),
    /// Ctrl-D（0x04）于**空行**：EOF 退出——调用方回显后收杀后台作业、按
    /// 当前 `$?` 退出（裸 `exit` 同义）。echo = "exit\n"（bash 本真行为）。
    /// 非空行的 0x04 不走此变体（忽略、零回显——「非空行 Ctrl-D = 提交」归
    /// 3.0 berry-line）。三种 esc 态下的 0x04 与 0x03 同路：复位落下到本臂。
    Eof(Vec<u8>),
}

/// 行编辑器（单会话——bsh 交互循环独占）。
pub struct Editor {
    line: Vec<u8>,
    /// 行尾 UTF-8 序列状态（跨 feed 批次持久——多字节字符的字节逐个到达）：
    /// Live(n) = 已收下首字节、还差 n 个续字节；Skip(n) = 行帽拒收了首字节、
    /// 其后至多 n 个续字节静默吞。改行键与定稿键一律复位 None。
    seq: Seq,
    /// 历史环 newest-first（hist[0] = 最近行；帽 HIST_CAP 满环丢最旧）。
    hist: Vec<Vec<u8>>,
    /// 浏览游标：usize::MAX = live；0..hist.len() = 已载入的历史条。
    hi: usize,
    /// ESC 序列状态机（跨 read 批次持久——序列字节可能分批到达）：
    /// 0 = 常态 / 1 = 见 ESC / 2 = 见 ESC '['（收参数或 final）。
    esc: u8,
}

impl Editor {
    pub fn new() -> Self {
        Editor { line: Vec::new(), seq: Seq::None, hist: Vec::new(), hi: usize::MAX, esc: 0 }
    }

    /// 当前编辑行只读视图（自验/诊断——行缓冲本身私有）。
    pub fn line(&self) -> &[u8] {
        &self.line
    }

    /// 历史环只读视图（命令行体验刀：`history` 内建的查询面——newest-first
    /// 与环存储序一致，渲染序同向；只读不改环，行为面零改动）。
    pub fn history(&self) -> &[Vec<u8>] {
        &self.hist
    }

    /// 喂一键（来自 stdin 的原始字节）。src 只在 Tab 键时被问。
    pub fn feed(&mut self, b: u8, src: &mut dyn TabSource) -> Flow {
        // ESC 序列状态机（先于一切常规字节处理——ESC/参数/final 都不该进
        // 行缓冲；语义照抄内核版）。
        if self.esc == 1 {
            if b == b'[' {
                self.esc = 2;
                return Flow::Continue(Vec::new());
            }
            self.esc = 0; // 裸 ESC 后非 '['：复位，本字节按普通字节落下
        } else if self.esc == 2 {
            if (0x30..=0x3f).contains(&b) {
                return Flow::Continue(Vec::new()); // 参数字节：留在 esc=2 等 final
            }
            if (0x40..=0x7e).contains(&b) {
                self.esc = 0;
                return match b {
                    b'A' => self.hist_up(),
                    b'B' => self.hist_down(),
                    // 其它 finals（左/右键、Home/End、Del 等）：吞——v1 无
                    // 光标移动语义，编辑点恒在行尾。
                    _ => Flow::Continue(Vec::new()),
                };
            }
            // 非 final（控制字节 0x7f/≥0x80 乱序等）：unclosed CSI 复位，
            // 本字节按普通字节落下（内核版对抗审查实抓面保持）。
            self.esc = 0;
        } else if b == 0x1b {
            self.esc = 1;
            return Flow::Continue(Vec::new());
        }
        match b {
            b'\n' | b'\r' => {
                self.seq = Seq::None;
                self.hist_push();
                Flow::Line(core::mem::take(&mut self.line))
            }
            0x7f | 0x08 => {
                // 退格：行尾一单元出表（UTF-8 边界——多字节整组弹、残缺序列
                // 整组弹、野续字节逐个弹），回擦格数 = 弹掉的字节数（berry-termio
                // 尾段字节=格；真 VT 宽字形列宽归 3.0 berry-line）。空行无操作。
                let mut echo = Vec::new();
                erase_line(&mut echo, pop_utf8_char(&mut self.line));
                self.seq = Seq::None;
                Flow::Continue(echo)
            }
            0x03 => {
                // Ctrl-C（C-4b）：作废当前行——清缓冲 + 游标回 live（草稿
                // 不入历史）。与 ESC 状态机共存逐一核对：三种 esc 态下
                // 0x03 都「复位落下」到本臂（esc=1 非 '[' 复位落下 /
                // esc=2 非参数 0x30..=0x3f、非 final 0x40..=0x7e 复位落下 /
                // esc=0 直达）——无一吞字节路径，CSI 中断语义与真终端
                // 一致（序列中断、行作废）。
                self.line.clear();
                self.seq = Seq::None;
                self.hi = usize::MAX;
                Flow::Interrupt(b"^C\n".to_vec())
            }
            0x04 if self.line.is_empty() => {
                // Ctrl-D 于空行：EOF 退出（F204）。空行上序列状态恒为 None
                // （非 None 态行必非空，各清行键均已复位），此处照 Ctrl-C 臂
                // 复位——「改行键一律复位」不变式不因本臂破例。非空行的 0x04
                // 不入本臂，落下方「其它控制字节忽略」。
                self.seq = Seq::None;
                Flow::Eof(b"exit\n".to_vec())
            }
            0x15 => {
                // Ctrl-U：行擦除（readline 惯例；浏览中 = 擦已载入历史行的
                // 编辑面，hi 不动）。
                let mut echo = Vec::new();
                erase_line(&mut echo, self.line.len());
                self.line.clear();
                self.seq = Seq::None;
                Flow::Continue(echo)
            }
            b'\t' => self.tab(src),
            _ if b < 0x20 => Flow::Continue(Vec::new()), // 其它控制字节忽略
            _ => {
                // 常规字节入行：ASCII 逐字节帽检（旧律不变）；大于等于 0x80 走
                // UTF-8 序列状态机——首字节按整字符长度判帽（不吞半个字符：
                // 放不下即整字符拒收、其续字节静默吞），已收字符的续字节必容。
                let mut echo = Vec::new();
                let (seq, verdict) = ingest(self.seq, self.line.len(), b, LINE_CAP);
                self.seq = seq;
                if verdict == Ingest::Echo {
                    self.line.push(b);
                    echo.push(b);
                }
                Flow::Continue(echo)
            }
        }
    }

    /// Enter 推历史：非空 && != newest（重复执行同一命令不灌环）；游标回
    /// live。空行同样回 live（否则上翻 ×N → Ctrl-U → 空行 Enter 后游标还
    /// 钉在 hist[hi+1]，再上翻召回旧条而非 newest——内核版对抗审查实抓面）。
    /// **入环拷贝不搬走**（内核版同语义）——feed 的 `Line(take)` 还要交出
    /// 本行去执行，搬走 = 交互模式每条命令都变空行（C-4 真机首跑实抓）。
    fn hist_push(&mut self) {
        self.hi = usize::MAX;
        if self.line.is_empty() {
            return;
        }
        if self.hist.first() == Some(&self.line) {
            return;
        }
        self.hist.insert(0, self.line.clone());
        self.hist.truncate(HIST_CAP);
    }

    /// 上翻：MAX→0（首翻 = newest）/ hi+1 < len → hi+1 / 否则停留（顶上
    /// 无操作）。
    fn hist_up(&mut self) -> Flow {
        if self.hist.is_empty() {
            return Flow::Continue(Vec::new());
        }
        let target = if self.hi == usize::MAX {
            0
        } else if self.hi + 1 < self.hist.len() {
            self.hi + 1
        } else {
            return Flow::Continue(Vec::new()); // 顶上停留
        };
        self.hist_load(target)
    }

    /// 下翻：hi > 0 → hi-1 / hi == 0 → 回 live（清空编辑行——草稿不保存，
    /// v1 极简）/ live 态无操作。
    fn hist_down(&mut self) -> Flow {
        if self.hi == usize::MAX {
            return Flow::Continue(Vec::new());
        }
        if self.hi == 0 {
            let mut echo = Vec::new();
            erase_line(&mut echo, self.line.len());
            self.line.clear();
            self.seq = Seq::None;
            self.hi = usize::MAX;
            Flow::Continue(echo)
        } else {
            self.hist_load(self.hi - 1)
        }
    }

    /// 载入 hist[target]：擦当前行回显 + echo 新行（编辑点恒在行尾）。
    fn hist_load(&mut self, target: usize) -> Flow {
        let mut echo = Vec::new();
        erase_line(&mut echo, self.line.len());
        let l = self.hist[target].clone();
        echo.extend_from_slice(&l);
        self.line = l;
        self.seq = Seq::None;
        self.hi = target;
        Flow::Continue(echo)
    }

    /// Tab：token 切分 → 命令位（内建 ∪ bin/，补后加空格）/ 路径位（dir
    /// 直接子项，不加空格）→ complete_from 三态消费。切分产物（prefix/
    /// dir/base）先拷出脱离行借用——apply 需 &mut self。
    fn tab(&mut self, src: &mut dyn TabSource) -> Flow {
        // 补全可能追加后缀，破坏「Live 态余量必容」不变式——先复位序列状态。
        self.seq = Seq::None;
        enum Pos {
            Cmd(Vec<u8>),
            Arg { dir: Vec<u8>, base: Vec<u8> },
        }
        let pos = match token_at_eol(&self.line) {
            Token::Command(prefix) => Pos::Cmd(prefix.to_vec()),
            Token::Arg(tok) => match tok.iter().rposition(|&c| c == b'/') {
                // 最后一个 '/' 切 dir（含尾 '/'）/ base（补全目标段）；
                // 无 '/' = cwd 相对名（dir = "."，真源折 getcwd）。
                Some(i) => Pos::Arg { dir: tok[..i + 1].to_vec(), base: tok[i + 1..].to_vec() },
                None => Pos::Arg { dir: b".".to_vec(), base: tok.to_vec() },
            },
        };
        let mut echo = Vec::new();
        match pos {
            Pos::Cmd(prefix) => {
                let mut cands = Vec::new();
                src.commands(&mut cands);
                let refs: Vec<&[u8]> = cands.iter().map(|c| c.as_slice()).collect();
                self.apply(&mut echo, &refs, &prefix, true);
            }
            Pos::Arg { dir, base } => {
                let names = match src.entries(&dir) {
                    Ok(n) => n,
                    Err(()) => return Flow::Continue(Vec::new()), // 无 fs：静默
                };
                let refs: Vec<&[u8]> = names.iter().map(|n| n.as_slice()).collect();
                self.apply(&mut echo, &refs, &base, false);
            }
        }
        Flow::Continue(echo)
    }

    /// 补全结果落行 + 回显：Unique 补后缀（+尾空格若 add_space）；Ambiguous
    /// 先补公共增量再列示 + 重显 prompt+当前行；None 无操作（零命中静默）。
    fn apply(&mut self, echo: &mut Vec<u8>, cands: &[&[u8]], prefix: &[u8], add_space: bool) {
        match complete_from(prefix, cands, add_space) {
            Completion::None => {}
            Completion::Unique { suffix, add_space } => {
                if !suffix.is_empty() && self.line.len() + suffix.len() <= LINE_CAP {
                    self.line.extend_from_slice(&suffix);
                    echo.extend_from_slice(&suffix);
                }
                if add_space && self.line.len() < LINE_CAP {
                    self.line.push(b' ');
                    echo.push(b' ');
                }
            }
            Completion::Ambiguous { common, matches } => {
                if !common.is_empty() && self.line.len() + common.len() <= LINE_CAP {
                    self.line.extend_from_slice(&common);
                    echo.extend_from_slice(&common);
                }
                render_matches(echo, &matches);
                echo.extend_from_slice(PROMPT);
                echo.extend_from_slice(&self.line);
            }
        }
    }
}

/// 擦除 n 格回显（"\b \b" ×n——退格三连同款；不触碰行缓冲本身）。
fn erase_line(echo: &mut Vec<u8>, n: usize) {
    for _ in 0..n {
        echo.extend_from_slice(b"\x08 \x08");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 假候选源（确定性喂键——壳自验 FakeSrc 同款思路）：`entries_err` 模拟无 fs；
    /// 另记被问了几次、最近一次问的目录。
    #[derive(Default)]
    struct FakeSrc {
        cmds: Vec<Vec<u8>>,
        entries: Vec<Vec<u8>>,
        entries_err: bool,
        cmds_asked: usize,
        entries_asked: usize,
        last_dir: Vec<u8>,
    }

    impl TabSource for FakeSrc {
        fn commands(&mut self, out: &mut Vec<Vec<u8>>) {
            self.cmds_asked += 1;
            out.extend(self.cmds.iter().cloned());
        }

        fn entries(&mut self, dir: &[u8]) -> Result<Vec<Vec<u8>>, ()> {
            self.entries_asked += 1;
            self.last_dir = dir.to_vec();
            if self.entries_err {
                Err(())
            } else {
                Ok(self.entries.clone())
            }
        }
    }

    /// 上翻键（ESC [ A）。
    const UP: [u8; 3] = [0x1b, b'[', b'A'];
    /// 下翻键（ESC [ B）。
    const DOWN: [u8; 3] = [0x1b, b'[', b'B'];

    /// 字符串组转字节组（期望值速写）。
    fn hist(names: &[&str]) -> Vec<Vec<u8>> {
        names.iter().map(|n| n.as_bytes().to_vec()).collect()
    }

    /// 喂一键，产物拆成 (种类, 回显或定稿行)：C = Continue、L = Line、
    /// I = Interrupt、E = Eof。
    fn step(ed: &mut Editor, src: &mut dyn TabSource, b: u8) -> (char, Vec<u8>) {
        match ed.feed(b, src) {
            Flow::Continue(e) => ('C', e),
            Flow::Line(l) => ('L', l),
            Flow::Interrupt(e) => ('I', e),
            Flow::Eof(e) => ('E', e),
        }
    }

    /// 逐字节键入常规字节：每个字节入行并回显自身。
    fn type_bytes(ed: &mut Editor, src: &mut dyn TabSource, s: &[u8]) {
        for &b in s {
            assert_eq!(step(ed, src, b), ('C', vec![b]));
        }
    }

    /// 键入一行并回车：定稿行 == 所键。
    fn enter(ed: &mut Editor, src: &mut dyn TabSource, s: &[u8]) {
        type_bytes(ed, src, s);
        assert_eq!(step(ed, src, b'\n'), ('L', s.to_vec()));
    }

    /// 喂一个三字节转义序列，返回末字节的产物（前两个字节必是零回显）。
    fn key(ed: &mut Editor, src: &mut dyn TabSource, k: &[u8; 3]) -> (char, Vec<u8>) {
        assert_eq!(step(ed, src, k[0]), ('C', Vec::new()));
        assert_eq!(step(ed, src, k[1]), ('C', Vec::new()));
        step(ed, src, k[2])
    }

    /// 擦 n 格的回显（"\b \b" ×n）——期望值自己拼，不借被测的 erase_line。
    fn erase(n: usize) -> Vec<u8> {
        let mut v = Vec::new();
        for _ in 0..n {
            v.extend_from_slice(b"\x08 \x08");
        }
        v
    }

    /// 「回擦 n 格 + 重显 s」的期望回显。
    fn rerender(n: usize, s: &[u8]) -> Vec<u8> {
        let mut v = erase(n);
        v.extend_from_slice(s);
        v
    }

    /// 回显契约与定稿：常规字节逐个回显自身；回车定稿交出所键的行、行缓冲
    /// 清空、定稿行入历史；`\r` 与 `\n` 同为回车；其它控制字节忽略。
    #[test]
    fn echo_and_line_finalize() {
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        assert_eq!(step(&mut ed, &mut s, b'l'), ('C', b"l".to_vec()));
        assert_eq!(step(&mut ed, &mut s, b's'), ('C', b"s".to_vec()));
        assert_eq!(ed.line(), b"ls");
        for b in [0x00u8, 0x01, 0x1f] {
            assert_eq!(step(&mut ed, &mut s, b), ('C', Vec::new()));
        }
        assert_eq!(ed.line(), b"ls");
        assert_eq!(step(&mut ed, &mut s, b'\n'), ('L', b"ls".to_vec()));
        assert_eq!(ed.line(), b"");
        assert_eq!(ed.history(), hist(&["ls"]).as_slice());
        type_bytes(&mut ed, &mut s, b"pwd");
        assert_eq!(step(&mut ed, &mut s, b'\r'), ('L', b"pwd".to_vec()));
        assert_eq!(ed.history(), hist(&["pwd", "ls"]).as_slice());
    }

    /// 退格：ASCII 一次一字节；多字节字符整组弹，回擦格数 = 弹掉的字节数
    /// （尾段字节 = 格）；空行退格无回显；0x08 与 0x7f 同键。
    #[test]
    fn backspace_pops_one_unit_and_erases_as_many_cells() {
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        assert_eq!(step(&mut ed, &mut s, 0x7f), ('C', Vec::new()));
        // "a" 后接一个三字节字符（0xe4 0xb8 0xad）。
        type_bytes(&mut ed, &mut s, b"a\xe4\xb8\xad");
        assert_eq!(ed.line().len(), 4);
        assert_eq!(step(&mut ed, &mut s, 0x7f), ('C', erase(3)));
        assert_eq!(ed.line(), b"a");
        assert_eq!(step(&mut ed, &mut s, 0x08), ('C', erase(1)));
        assert_eq!(ed.line(), b"");
        assert_eq!(step(&mut ed, &mut s, 0x7f), ('C', Vec::new()));
    }

    /// Ctrl-U：整行擦除，回擦格数 = 行字节数，空行无回显；Ctrl-C：作废当前
    /// 行、回显 "^C\n"、草稿不入历史；非空行的 Ctrl-D 不提交也不退出。
    #[test]
    fn ctrl_u_erases_the_line_and_ctrl_c_discards_it() {
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        assert_eq!(step(&mut ed, &mut s, 0x15), ('C', Vec::new()));
        enter(&mut ed, &mut s, b"old");
        type_bytes(&mut ed, &mut s, b"abc");
        assert_eq!(step(&mut ed, &mut s, 0x15), ('C', erase(3)));
        assert_eq!(ed.line(), b"");
        type_bytes(&mut ed, &mut s, b"dra");
        assert_eq!(step(&mut ed, &mut s, 0x03), ('I', b"^C\n".to_vec()));
        assert_eq!(ed.line(), b"");
        assert_eq!(ed.history(), hist(&["old"]).as_slice());
        type_bytes(&mut ed, &mut s, b"x");
        assert_eq!(step(&mut ed, &mut s, 0x04), ('C', Vec::new()));
        assert_eq!(ed.line(), b"x");
        assert_eq!(ed.history(), hist(&["old"]).as_slice());
    }

    /// 空行的 Ctrl-D = EOF（回显 "exit\n"）：新行、擦过的空行都算；三种 esc
    /// 态下的 Ctrl-D 同路（复位落下）。
    #[test]
    fn ctrl_d_on_an_empty_line_is_eof() {
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        type_bytes(&mut ed, &mut s, b"a");
        assert_eq!(step(&mut ed, &mut s, 0x7f), ('C', erase(1)));
        assert_eq!(step(&mut ed, &mut s, 0x04), ('E', b"exit\n".to_vec()));
        for prefix in [b"".as_slice(), b"\x1b".as_slice(), b"\x1b[".as_slice()] {
            for &b in prefix {
                assert_eq!(step(&mut ed, &mut s, b), ('C', Vec::new()));
            }
            assert_eq!(step(&mut ed, &mut s, 0x04), ('E', b"exit\n".to_vec()));
        }
    }

    /// ESC 状态机（逐字节喂——序列天然跨 feed 批次）：ESC 起头与 ESC [ 不进行；
    /// 裸 ESC 后非 '[' 复位落下、本字节按常规字节入行，其后的 '[' 也照常入行
    /// （没有滞留在「见 ESC」态）；ESC [ 后参数字节吞、'A'/'B' 归上/下翻、其余
    /// final 吞；非 final 复位落下、按本字节处理。
    #[test]
    fn esc_sequence_state_machine() {
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        // 历史为空时上/下翻无操作、不回显。
        for k in [UP, DOWN] {
            assert_eq!(key(&mut ed, &mut s, &k), ('C', Vec::new()));
        }
        assert_eq!(ed.line(), b"");
        enter(&mut ed, &mut s, b"x");
        // 其余 final（左键 ESC [ D）：吞。
        for b in [0x1b, b'[', b'D'] {
            assert_eq!(step(&mut ed, &mut s, b), ('C', Vec::new()));
        }
        assert_eq!(ed.line(), b"");
        // 参数字节留在 esc=2 等 final（ESC [ 1 2 A 仍是上翻）。
        for b in [0x1b, b'[', b'1', b'2'] {
            assert_eq!(step(&mut ed, &mut s, b), ('C', Vec::new()));
        }
        assert_eq!(step(&mut ed, &mut s, b'A'), ('C', b"x".to_vec()));
        assert_eq!(ed.line(), b"x");
        // 非 final（ESC [ 后的退格键）：unclosed CSI 复位，本字节按退格落下。
        assert_eq!(step(&mut ed, &mut s, 0x1b), ('C', Vec::new()));
        assert_eq!(step(&mut ed, &mut s, b'['), ('C', Vec::new()));
        assert_eq!(step(&mut ed, &mut s, 0x7f), ('C', erase(1)));
        assert_eq!(ed.line(), b"");
        // 复位之后回常态：后续字节照常入行。
        type_bytes(&mut ed, &mut s, b"q");
        assert_eq!(ed.line(), b"q");
        // 裸 ESC 后非 '['：复位落下。
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        assert_eq!(step(&mut ed, &mut s, 0x1b), ('C', Vec::new()));
        type_bytes(&mut ed, &mut s, b"x[y");
        assert_eq!(ed.line(), b"x[y");
    }

    /// 历史环：newest-first；非空且不等于 newest 才入环（连着重敲同一命令
    /// 不灌环，隔一条再敲会回到 newest）；帽 8 条满环丢最旧。
    #[test]
    fn history_ring_is_newest_first_dedups_the_newest_and_caps_at_eight() {
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        assert_eq!(step(&mut ed, &mut s, b'\n'), ('L', Vec::new()));
        assert_eq!(ed.history(), hist(&[]).as_slice());
        enter(&mut ed, &mut s, b"a");
        enter(&mut ed, &mut s, b"a");
        assert_eq!(ed.history(), hist(&["a"]).as_slice());
        enter(&mut ed, &mut s, b"b");
        enter(&mut ed, &mut s, b"b");
        enter(&mut ed, &mut s, b"");
        assert_eq!(ed.history(), hist(&["b", "a"]).as_slice());
        enter(&mut ed, &mut s, b"a");
        // 隔一条再敲：新的进顶，旧的同名条目留在环里（只对 newest 去重）。
        assert_eq!(ed.history(), hist(&["a", "b", "a"]).as_slice());
        for i in 0..10 {
            enter(&mut ed, &mut s, format!("c{i}").as_bytes());
        }
        let want: Vec<Vec<u8>> = (2..10).rev().map(|i| format!("c{i}").into_bytes()).collect();
        assert_eq!(ed.history(), want.as_slice());
    }

    /// 历史浏览：上翻擦草稿载入历史（首翻 = newest）、顶上停留；下翻往回走，
    /// 下翻出环回 live 时清行（草稿不保存），live 态无操作；空行回车、
    /// 去重回车、作废都把游标收回 live——之后上翻仍从 newest 起。
    #[test]
    fn history_browsing_replaces_the_draft_and_returns_to_live() {
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        enter(&mut ed, &mut s, b"one");
        enter(&mut ed, &mut s, b"two");
        type_bytes(&mut ed, &mut s, b"dr");
        assert_eq!(key(&mut ed, &mut s, &UP), ('C', rerender(2, b"two")));
        assert_eq!(ed.line(), b"two");
        assert_eq!(key(&mut ed, &mut s, &UP), ('C', rerender(3, b"one")));
        assert_eq!(ed.line(), b"one");
        assert_eq!(key(&mut ed, &mut s, &UP), ('C', Vec::new()));
        assert_eq!(ed.line(), b"one");
        assert_eq!(key(&mut ed, &mut s, &DOWN), ('C', rerender(3, b"two")));
        assert_eq!(key(&mut ed, &mut s, &DOWN), ('C', erase(3)));
        assert_eq!(ed.line(), b"");
        assert_eq!(key(&mut ed, &mut s, &DOWN), ('C', Vec::new()));
        // 上翻后 Ctrl-U 擦成空行、空行回车。
        assert_eq!(key(&mut ed, &mut s, &UP), ('C', b"two".to_vec()));
        assert_eq!(key(&mut ed, &mut s, &UP), ('C', rerender(3, b"one")));
        assert_eq!(step(&mut ed, &mut s, 0x15), ('C', erase(3)));
        assert_eq!(step(&mut ed, &mut s, b'\n'), ('L', Vec::new()));
        assert_eq!(ed.history(), hist(&["two", "one"]).as_slice());
        assert_eq!(key(&mut ed, &mut s, &UP), ('C', b"two".to_vec()));
        // 停在 newest 上回车（去重不入环）。
        assert_eq!(step(&mut ed, &mut s, b'\n'), ('L', b"two".to_vec()));
        assert_eq!(ed.history(), hist(&["two", "one"]).as_slice());
        assert_eq!(key(&mut ed, &mut s, &UP), ('C', b"two".to_vec()));
    }

    /// Ctrl-C 在三种 esc 态下都走到作废臂（esc=1 非 '[' 复位落下、esc=2 非参数
    /// 非 final 复位落下、esc=0 直达）：行清空、草稿不入历史；浏览中作废同样
    /// 把游标收回 live。
    #[test]
    fn ctrl_c_reaches_the_interrupt_arm_from_every_esc_state() {
        fn case(ed: &mut Editor, src: &mut dyn TabSource, prefix: &[u8]) {
            type_bytes(ed, src, b"ab");
            for &b in prefix {
                assert_eq!(step(ed, src, b), ('C', Vec::new()));
            }
            assert_eq!(step(ed, src, 0x03), ('I', b"^C\n".to_vec()));
            assert_eq!(ed.line(), b"");
        }
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        case(&mut ed, &mut s, b"");
        case(&mut ed, &mut s, b"\x1b");
        case(&mut ed, &mut s, b"\x1b[");
        assert_eq!(ed.history(), hist(&[]).as_slice());
        enter(&mut ed, &mut s, b"one");
        enter(&mut ed, &mut s, b"two");
        assert_eq!(key(&mut ed, &mut s, &UP), ('C', b"two".to_vec()));
        assert_eq!(step(&mut ed, &mut s, 0x03), ('I', b"^C\n".to_vec()));
        assert_eq!(ed.line(), b"");
        assert_eq!(key(&mut ed, &mut s, &UP), ('C', b"two".to_vec()));
        assert_eq!(ed.history(), hist(&["two", "one"]).as_slice());
    }

    /// 行帽 256 字节：ASCII 逐字节收拒；帽前放不下的多字节字符整字拒收、其
    /// 续字节静默吞，吞完后的 ASCII 照收；恰好放得下的整字照收。
    #[test]
    fn line_cap_counts_bytes_and_rejects_a_whole_char_at_the_boundary() {
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        for _ in 0..LINE_CAP - 1 {
            type_bytes(&mut ed, &mut s, b"a");
        }
        assert_eq!(ed.line().len(), LINE_CAP - 1);
        // 三字节字符放不下（255 + 3 > 256）：首字节拒收，后两个续字节吞。
        for b in [0xe4u8, 0xb8, 0xad] {
            assert_eq!(step(&mut ed, &mut s, b), ('C', Vec::new()));
        }
        assert_eq!(ed.line().len(), LINE_CAP - 1);
        type_bytes(&mut ed, &mut s, b"z");
        assert_eq!(ed.line().len(), LINE_CAP);
        // 满行后 ASCII 与多字节首字节都拒收。
        for b in [b'y', 0xe4] {
            assert_eq!(step(&mut ed, &mut s, b), ('C', Vec::new()));
        }
        assert_eq!((ed.line().len(), ed.line()[LINE_CAP - 1]), (LINE_CAP, b'z'));
        // 253 字节处三字节字符恰好放得下（253 + 3 = 256）：整字收，收满。
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        for _ in 0..LINE_CAP - 3 {
            type_bytes(&mut ed, &mut s, b"a");
        }
        type_bytes(&mut ed, &mut s, b"\xe4\xb8\xad");
        assert_eq!(ed.line().len(), LINE_CAP);
    }

    /// Tab 补全（命令位）：唯一命中补后缀加空格；零命中静默、行不动；候选源
    /// 只在 Tab 时被问，命令位只问命令全集。
    #[test]
    fn tab_completes_the_command_position() {
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        s.cmds = hist(&["help", "hexyl"]);
        type_bytes(&mut ed, &mut s, b"hel");
        assert_eq!((s.cmds_asked, s.entries_asked), (0, 0));
        assert_eq!(step(&mut ed, &mut s, b'\t'), ('C', b"p ".to_vec()));
        assert_eq!(ed.line(), b"help ");
        assert_eq!((s.cmds_asked, s.entries_asked), (1, 0));
        // 零命中静默、行不动。
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        s.cmds = hist(&["help", "hexyl"]);
        type_bytes(&mut ed, &mut s, b"zz");
        assert_eq!((s.cmds_asked, s.entries_asked), (0, 0));
        assert_eq!(step(&mut ed, &mut s, b'\t'), ('C', Vec::new()));
        assert_eq!(ed.line(), b"zz");
        assert_eq!((s.cmds_asked, s.entries_asked), (1, 0));
    }

    /// Tab 补全（多命中）：先补公共增量，再列示命中候选（排序去重；不以所键
    /// 开头的候选不列），重显提示符与当前行。
    #[test]
    fn tab_lists_ambiguous_matches_and_reredisplays_the_line() {
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        s.cmds = hist(&["hello", "history", "help"]);
        type_bytes(&mut ed, &mut s, b"he");
        let mut want = b"l".to_vec();
        render_matches(&mut want, &hist(&["hello", "help"]));
        want.extend_from_slice(PROMPT);
        want.extend_from_slice(b"hel");
        assert_eq!(step(&mut ed, &mut s, b'\t'), ('C', want));
        assert_eq!(ed.line(), b"hel");
    }

    /// Tab 补全（参数位）：按最后一个 '/' 切 dir/base（无 '/' 则 dir = "."），
    /// 补 base、不加空格；源不可用（Err）静默、行不动。
    #[test]
    fn tab_completes_the_argument_position_against_the_directory() {
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        s.entries = hist(&["foo", "foot"]);
        type_bytes(&mut ed, &mut s, b"cat fo");
        let mut want = b"o".to_vec();
        render_matches(&mut want, &hist(&["foo", "foot"]));
        want.extend_from_slice(PROMPT);
        want.extend_from_slice(b"cat foo");
        assert_eq!(step(&mut ed, &mut s, b'\t'), ('C', want));
        assert_eq!(ed.line(), b"cat foo");
        assert_eq!((s.last_dir.as_slice(), s.entries_asked), (b".".as_slice(), 1));
        type_bytes(&mut ed, &mut s, b"t /etc/b");
        s.entries = hist(&["bshrc"]);
        assert_eq!(step(&mut ed, &mut s, b'\t'), ('C', b"shrc".to_vec()));
        assert_eq!(ed.line(), b"cat foot /etc/bshrc");
        assert_eq!((s.last_dir.as_slice(), s.entries_asked), (b"/etc/".as_slice(), 2));
        s.entries_err = true;
        type_bytes(&mut ed, &mut s, b" x");
        assert_eq!(step(&mut ed, &mut s, b'\t'), ('C', Vec::new()));
        assert_eq!(ed.line(), b"cat foot /etc/bshrc x");
        assert_eq!(s.entries_asked, 3);
    }

    /// 补全落行也守行帽：后缀恰好补到帽就补、补满不再加空格；后缀放不下不补
    /// 后缀，命令位的尾空格却照补（照实钉住）；多命中的公共增量同律（恰好
    /// 补到帽就补、放不下不补），列示与重显照出。
    #[test]
    fn tab_completion_respects_the_line_cap() {
        let full = || vec![b'a'; LINE_CAP];
        // 后缀恰好补到帽：补后缀，不再加空格。
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        s.cmds = vec![full()];
        for _ in 0..LINE_CAP - 2 {
            type_bytes(&mut ed, &mut s, b"a");
        }
        assert_eq!(step(&mut ed, &mut s, b'\t'), ('C', b"aa".to_vec()));
        assert_eq!(ed.line(), full().as_slice());
        // 后缀放不下：后缀不补，命令位的尾空格照补（照实钉住——尾空格那一判
        // 不看后缀补没补上；现状如此，改不改归 owner）。
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        s.cmds = vec![vec![b'a'; LINE_CAP + 1]];
        for _ in 0..LINE_CAP - 2 {
            type_bytes(&mut ed, &mut s, b"a");
        }
        assert_eq!(step(&mut ed, &mut s, b'\t'), ('C', b" ".to_vec()));
        let mut want_line = vec![b'a'; LINE_CAP - 2];
        want_line.push(b' ');
        assert_eq!(ed.line(), want_line.as_slice());
        let listing = |ms: &[Vec<u8>]| {
            let mut v = Vec::new();
            render_matches(&mut v, ms);
            v
        };
        // 多命中的公共增量恰好补到帽：补，补满。
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        s.cmds = vec![vec![b'a'; LINE_CAP], vec![b'a'; LINE_CAP + 1]];
        for _ in 0..LINE_CAP - 1 {
            type_bytes(&mut ed, &mut s, b"a");
        }
        let mut want = b"a".to_vec();
        want.extend(listing(&s.cmds));
        want.extend_from_slice(PROMPT);
        want.extend_from_slice(&full());
        assert_eq!(step(&mut ed, &mut s, b'\t'), ('C', want));
        assert_eq!(ed.line(), full().as_slice());
        // 多命中的公共增量放不下：不补，列示与重显照出。
        let (mut ed, mut s) = (Editor::new(), FakeSrc::default());
        s.cmds = vec![vec![b'a'; LINE_CAP + 2], vec![b'a'; LINE_CAP + 3]];
        for _ in 0..LINE_CAP - 1 {
            type_bytes(&mut ed, &mut s, b"a");
        }
        let mut want = listing(&s.cmds);
        want.extend_from_slice(PROMPT);
        want.extend_from_slice(&vec![b'a'; LINE_CAP - 1]);
        assert_eq!(step(&mut ed, &mut s, b'\t'), ('C', want));
        assert_eq!(ed.line().len(), LINE_CAP - 1);
    }
}
