//! berry-termio —— berry-term 哑终端显示核纯函数面（T7，2026-11-17 命令行
//! 终端与shell完善刀——berry-term 运行时零机器执法 + 零 host 单测是 T 域
//! 最大回归面，本 crate 以脱离 QEMU 的 host 回归网对冲，berry-complete
//! 「纯面外迁」先例同款纪律）。
//!
//! **职责边界**：行环 / 尾段 / 回显字节解释器 / 软换行 / 视图计算 / 子
//! 监督分诊决策面（triage——只产决策不触 IO）——全部纯面（定长数组零
//! alloc，无 syscall 依赖）；ui.wake / child_send / wait_many 等通道与
//! 进程 IO 胶水（send/recv/wait/terminate/reap 调用）留在 berry-term
//! main.rs 不进本 crate。显示单源 = 子 bsh 回显字节——本模块只解释不
//! 生成。
//!
//! **字节解释器（feed）覆盖集 = bsh 回显词汇表**（bsh editor.rs 逐臂核实
//! 封闭）：纯文本＋`\n`（行定稿）＋BS-空格-BS 三连（退格/Ctrl-U/历史召回
//! 的 erase_line ×n——逐字节解释 `\b` 删尾、空格入尾、`\b` 再删，净删一格）
//! ＋`ESC[2J`/`ESC[H`（bsh clear 的 7B 序列）＋`^C\n`（Ctrl-C 作废行回显
//! ——`^`/`C` 照常可见字节入尾）＋PROMPT 重显（可见字节照常入尾段）。
//! 语义：
//! - `\n`：尾段整段成完成行入环（软换行切块）；
//! - `\b`（0x08）：删尾段末字节（空尾无操作）；
//! - `\r`：丢弃（bsh 回显词汇表无 `\r`，记面）；
//! - ESC 状态机跨 feed 批次持久（bsh editor.rs :84-110 同形，先于一切
//!   常规字节处理）：`ESC [ 2 J`＝清行环＋清尾段（参数恰为 `2` 才清——
//!   `ESC[J`/`ESC[3J` 等不认）；`ESC[H` 与其它 finals＝吞（无操作复位）；
//!   裸 ESC 后非 `[` 复位落下（本字节按常规字节处理）；参数字节
//!   0x30..=0x3f 留态等 final；非 final 乱序字节 unclosed CSI 复位落下；
//! - 其余未识别控制字节维持现状（进尾段渲染缺省字形面）；
//! - ESC 态中再收 ESC（esc=1/2 两态）＝复位＋丢字节（bsh editor 同形
//!   ——其 <0x20 控制码静默忽略；审查轮对齐，病态流防御面）；
//! - 尾段满 TAIL_MAX 丢后续字节（审查轮纠偏：bsh 常规词汇表上限
//!   prompt 5B＋LINE_CAP 256B＝261 ≪ 320，但 Tab 多候选列示的单行
//!   候选平铺（render_matches 一行内空格连排全部候选名）与超长完成
//!   输出行可超 320B——溢出是**可达的正常用户路径**，可见降级 = 该行
//!   尾段显示截断，下个 `\n` 后恢复）。
//!
//! **不做**通用 ANSI 屏模型（cell grid 重写已砍单——最小解释器覆盖词汇表
//! 全集即够）。
//!
//! **软换行（视图数学）**：完成行超 LINE_MAX 按 64B 切多物理行入环；尾段
//! 缓冲 TAIL_MAX=320 全容输入行回显（输入行不再截 64B）。视图 = 环行居上
//! ＋尾段前 K-1 块＋末块（K = ceil((tail_len+1)/64)，bsh 词汇表下
//! ≤5——prompt 5B＋行 256B；病态满容 320B 时 K=6，视图数学同律收缩），
//! 末块由 UI 层追加光标字节作输入行；环满时可见历史随 K 收缩（顶掉最老行
//! 保尾段可见——prompt 恒在屏）。视图行自视口顶起排：行环未满时输入行
//! （[`TermCore::input_index`]）紧跟最后一行历史、随输出下移，满环后停在
//! 视图末行。**行环容量随视口**：[`TermCore::with_rows`]（berry-term 按内容
//! 带高算可见行数，环容量 = 可见行数 − 1，满环恰占满视口）；

#![cfg_attr(not(test), no_std)]

/// 子监督分诊决策与键路仲裁纯面（2026-11-20 超时会流分诊刀 P1——死
/// 信号层级表／SendFeed 三态镜像／Backlog 键路背压状态机）。
pub mod triage;

/// 行环缺省容量（`TermCore::new()` 的行数；host 测试与 term_selftest 口径）。
/// berry-term 按视口高算行数后走 [`TermCore::with_rows`]。
pub const TERM_ROWS: usize = 24;

/// 行环容量上限（`with_rows` 夹取；物理槽按此开——定长数组零分配）。
pub const TERM_ROWS_MAX: usize = 128;

/// 行环容量下限（`with_rows` 夹取）：尾段最坏 K=6 块（TAIL_MAX=320 切 64B）须
/// 全落在可见行内，cap+1 ≥ K。
pub const TERM_ROWS_MIN: usize = 7;

/// 单物理行字节帽 = berry-ui `TEXT_INLINE` 现行值 64（TextBuf loud 拒面）。
pub const LINE_MAX: usize = 64;

/// 尾段收容帽：prompt 5B ＋ bsh LINE_CAP 256B 全容（＝320）——输入行
/// 回显不再截 64B；软换行块宽仍 LINE_MAX。
pub const TAIL_MAX: usize = 320;

/// 终端显示核：行环 + 尾段 + 回显字节解释器 + 视图计算（纯面状态机）。
///
/// 生命周期归 berry-term 帧循环独占；`new()` 全零初始化（const fn 可入
/// 静态段）。
pub struct TermCore {
    /// 行环内容（`head` 起逻辑序；满环后 head 推进顶掉最老行）。物理槽按
    /// [`TERM_ROWS_MAX`] 开，逻辑容量是 `cap`（[`TermCore::with_rows`]）。
    rows: [[u8; LINE_MAX]; TERM_ROWS_MAX],
    /// 各行有效长。
    lens: [usize; TERM_ROWS_MAX],
    /// 最老行物理下标。
    head: usize,
    /// 行环容量（在册行数上限，[`TERM_ROWS_MIN`]..=[`TERM_ROWS_MAX`]）。
    cap: usize,
    /// 在册行数（0..=cap）。
    used: usize,
    /// 无 `\n` 尾段（活动行——子 prompt 与回显输入的驻留位，软换行多块
    /// 视图的末块即输入行）。
    tail: [u8; TAIL_MAX],
    tail_len: usize,
    /// ESC 序列状态机（跨 feed 批次持久——序列字节可能分批到达）：
    /// 0 = 常态 / 1 = 见 ESC / 2 = 见 ESC '['（收参数或 final）。
    esc: u8,
    /// CSI 参数累积判别：参数序列恰为 "2"（`ESC[2J` 消费面）。
    csi_two: bool,
    /// CSI 已见任意参数字节（"恰为首参 '2'" 的排他位）。
    csi_any: bool,
}

impl TermCore {
    /// 全零初始化（容量 [`TERM_ROWS`]）。
    pub const fn new() -> TermCore {
        TermCore {
            rows: [[0u8; LINE_MAX]; TERM_ROWS_MAX],
            lens: [0usize; TERM_ROWS_MAX],
            head: 0,
            cap: TERM_ROWS,
            used: 0,
            tail: [0u8; TAIL_MAX],
            tail_len: 0,
            esc: 0,
            csi_two: false,
            csi_any: false,
        }
    }

    /// 指定容量初始化：`rows` 夹在 [`TERM_ROWS_MIN`]..=[`TERM_ROWS_MAX`]
    /// （越界取界值——视口极矮/极高时不炸）。
    pub fn with_rows(rows: usize) -> TermCore {
        let mut t = TermCore::new();
        if rows < TERM_ROWS_MIN {
            t.cap = TERM_ROWS_MIN;
        } else if rows > TERM_ROWS_MAX {
            t.cap = TERM_ROWS_MAX;
        } else {
            t.cap = rows;
        }
        t
    }

    /// 行环容量。
    pub fn rows(&self) -> usize {
        self.cap
    }

    /// 子回显喂流：逐字节过解释器（ESC 状态机先于常规字节——序列字节
    /// 不进尾段）。
    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.feed_byte(b);
        }
    }

    /// 单字节解释（feed 的核——独立于批量边界）。
    fn feed_byte(&mut self, b: u8) {
        // ESC 序列状态机（先于一切常规字节处理——ESC/参数/final 都不该
        // 进尾段；语义照 bsh editor.rs 同形）。
        match self.esc {
            1 => {
                if b == b'[' {
                    self.esc = 2;
                    self.csi_two = false;
                    self.csi_any = false;
                    return;
                }
                self.esc = 0; // 裸 ESC 后非 '['：复位，本字节按常规字节落下
                if b == 0x1b {
                    return; // 双 ESC：复位＋丢字节（bsh editor 同形——<0x20 静默忽略）
                }
            }
            2 => {
                if (0x30..=0x3f).contains(&b) {
                    // 参数字节：留态等 final；恰为首参 '2' 且无后续才记
                    // csi_two（"2" 之外任何参数形态失配）。
                    if !self.csi_any && b == b'2' {
                        self.csi_two = true;
                    } else {
                        self.csi_two = false;
                    }
                    self.csi_any = true;
                    return;
                }
                if (0x40..=0x7e).contains(&b) {
                    self.esc = 0;
                    if self.csi_two && b == b'J' {
                        // ESC[2J：清行环＋清尾段（bsh clear 消费面）。
                        self.used = 0;
                        self.head = 0;
                        self.tail_len = 0;
                    }
                    // ESC[H 与其它 finals：吞（无操作复位）。
                    return;
                }
                self.esc = 0; // unclosed CSI 复位，本字节按常规字节落下
                if b == 0x1b {
                    return; // 同双 ESC：复位＋丢字节（bsh editor 同形）
                }
            }
            _ => {
                if b == 0x1b {
                    self.esc = 1;
                    return;
                }
            }
        }
        // 常规字节解释。
        match b {
            b'\n' => {
                // The tail becomes the completed line: its chunks are copied
                // straight from the tail into the row ring — disjoint fields,
                // so no temporary full-line buffer (empty tail still files
                // one empty row; long tails soft-wrap exactly like push_line).
                let n = self.tail_len;
                let cap = self.cap;
                Self::push_line_at(
                    &mut self.rows,
                    &mut self.lens,
                    &mut self.head,
                    &mut self.used,
                    cap,
                    &self.tail[..n],
                );
                self.tail_len = 0;
            }
            b'\r' => {} // 丢弃（bsh 回显词汇表无 \r）
            0x08 => {
                // \b：删尾段末字节（空尾无操作；BS-空格-BS 三连逐字节
                // 解释净删一格）。
                if self.tail_len > 0 {
                    self.tail_len -= 1;
                }
            }
            _ => {
                if self.tail_len < TAIL_MAX {
                    self.tail[self.tail_len] = b;
                    self.tail_len += 1;
                } // 满容：丢字节（截断——见模块头注）
            }
        }
    }

    /// 完成行入环（软换行）：超 LINE_MAX 按 64B 切多物理行；空行入一条
    /// 空行（bsh 空命令的回显行形态）。
    pub fn push_line(&mut self, bytes: &[u8]) {
        let cap = self.cap;
        Self::push_line_at(&mut self.rows, &mut self.lens, &mut self.head, &mut self.used, cap, bytes);
    }

    /// Ring-field split-borrow form of [`Self::push_line`]: the `\n` arm
    /// pushes straight from `tail` while the ring fields are borrowed
    /// mutably — tail and ring are disjoint fields, so no temporary line
    /// buffer is needed.
    fn push_line_at(
        rows: &mut [[u8; LINE_MAX]; TERM_ROWS_MAX],
        lens: &mut [usize; TERM_ROWS_MAX],
        head: &mut usize,
        used: &mut usize,
        cap: usize,
        bytes: &[u8],
    ) {
        if bytes.is_empty() {
            Self::push_row_at(rows, lens, head, used, cap, &[]);
            return;
        }
        for c in bytes.chunks(LINE_MAX) {
            Self::push_row_at(rows, lens, head, used, cap, c);
        }
    }

    /// Push one physical row into the ring (len ≤ LINE_MAX; a full ring
    /// overwrites the oldest row and advances head). Ring fields are
    /// explicit parameters so a caller holding a borrow of `tail` can push
    /// straight from it (disjoint fields, no temporary line buffer).
    fn push_row_at(
        rows: &mut [[u8; LINE_MAX]; TERM_ROWS_MAX],
        lens: &mut [usize; TERM_ROWS_MAX],
        head: &mut usize,
        used: &mut usize,
        cap: usize,
        bytes: &[u8],
    ) {
        let n = bytes.len();
        if *used < cap {
            let idx = (*head + *used) % cap;
            rows[idx][..n].copy_from_slice(bytes);
            lens[idx] = n;
            *used += 1;
        } else {
            // Full ring: the head slot is the oldest row being displaced
            // (overwrite + advance).
            rows[*head][..n].copy_from_slice(bytes);
            lens[*head] = n;
            *head = (*head + 1) % cap;
        }
    }

    /// 环内可见行数（尾段前 K-1 块占掉余位后留给完成行的行数）。
    fn ring_visible(&self) -> usize {
        let k = self.tail_blocks();
        let ring_cap = self.cap.saturating_sub(k - 1);
        self.used.min(ring_cap)
    }

    /// 输入行在视图里的行下标 = 环可见行数 + 尾段前 K-1 块；视图总行数 =
    /// 本值 + 1（输入行之上是历史、之下无行）。行环未满时输入行紧跟最后一
    /// 行历史（提示符从视口顶起、随输出下移），满环后停在视图末行。
    pub fn input_index(&self) -> usize {
        self.ring_visible() + (self.tail_blocks() - 1)
    }

    /// 尾段只读视图（T6 探针面：prompt 收尾断言等）。
    pub fn tail(&self) -> &[u8] {
        &self.tail[..self.tail_len]
    }

    /// 视图输入行内容 = 尾段末块（UI 层追加光标字节——纯面不持光标字形）。
    /// 末块 + 光标 ≤ LINE_MAX 恒成立（K 的构造律）。
    pub fn input_block(&self) -> &[u8] {
        let k = self.tail_blocks();
        &self.tail[(k - 1) * LINE_MAX..self.tail_len]
    }

    /// 尾段块数 K（含光标位计：K = ceil((tail_len+1)/LINE_MAX)——末块给
    /// 输入行留光标位；tail_len=0 → K=1 空块）。
    fn tail_blocks(&self) -> usize {
        (self.tail_len + 1 + LINE_MAX - 1) / LINE_MAX
    }

    /// 可见行内容（屏顶起第 vi 行，0..cap——cap = [`TermCore::rows`]）：逻辑行序 = 环行居上
    /// ＋尾段前 K-1 块居下（末块归输入行节点，不出现在本视图）；环满时
    /// 顶掉最老行保尾段可见（prompt 恒在屏）。越界/空位返回空切片。
    pub fn view_row(&self, vi: usize) -> &[u8] {
        if vi >= self.cap {
            return &[];
        }
        let k = self.tail_blocks();
        let ring_cap = self.cap.saturating_sub(k - 1);
        let skip = self.used.saturating_sub(ring_cap);
        let ring_vis = self.used - skip;
        if vi < ring_vis {
            let idx = (self.head + skip + vi) % self.cap;
            &self.rows[idx][..self.lens[idx]]
        } else if vi - ring_vis < k - 1 {
            // 尾段前 K-1 块（全满块——末块才是输入行）。
            let bi = vi - ring_vis;
            let s = bi * LINE_MAX;
            let e = (s + LINE_MAX).min(self.tail_len);
            &self.tail[s..e]
        } else {
            &[]
        }
    }
}

/// 一帧的重画范围（berry-term 帧决策的纯面）：行是透明底 Text、页无底色
/// 节点，增量帧（Load 不清底）会把被换掉的旧行形留在新行形下面——行环
/// 滚动后首行两条叠印、末行半截。文字变了的行要先清底（整行宽）再重画：
/// 本类型只回答「这一帧清哪里、重画哪里」，画在 UI 胶水层。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramePlan {
    /// 没有文字变化（不因文字出帧；引擎自己的 damage 另走兜底）。
    None,
    /// 第 `first..=last` 行变了：清这几行（整行宽）再重画。
    Rows { first: usize, last: usize },
    /// 全部可见行都变了（行环滚动的那一帧）：整帧重画。
    Full,
}

impl FramePlan {
    /// 由「变了的首行、末行」定方案：`n_rows` = 页的可见行数；`first`/`last`
    /// = 文字变了的行的最小、最大下标（`None` = 没有行变）。首末行都变且
    /// 张满全部可见行 = [`FramePlan::Full`]；否则 = [`FramePlan::Rows`]（夹到
    /// `0..n_rows`，`first > last` 视为没变）。
    pub fn from_dirty_rows(n_rows: usize, first: Option<usize>, last: Option<usize>) -> FramePlan {
        let (Some(first), Some(last)) = (first, last) else {
            return FramePlan::None;
        };
        if n_rows == 0 || first > last || first >= n_rows {
            return FramePlan::None;
        }
        let last = last.min(n_rows - 1);
        if first == 0 && last + 1 == n_rows {
            FramePlan::Full
        } else {
            FramePlan::Rows { first, last }
        }
    }

    /// 行环滚动的那一帧是整帧：可见行全部变了。
    pub fn is_full(self) -> bool {
        matches!(self, FramePlan::Full)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 行环推进序：三行按序入环、尾段清空。
    #[test]
    fn ring_advances_in_order() {
        let mut t = TermCore::new();
        t.feed(b"a\nb\nc\n");
        assert_eq!(t.view_row(0), b"a");
        assert_eq!(t.view_row(1), b"b");
        assert_eq!(t.view_row(2), b"c");
        assert_eq!(t.view_row(3), b"");
        assert_eq!(t.tail(), b"");
    }

    /// 满环覆写：30 行后可见 = 最新 24 行。
    #[test]
    fn ring_full_overwrites_oldest() {
        let mut t = TermCore::new();
        let mut s = Vec::new();
        for i in 0..30 {
            s.extend_from_slice(format!("L{i:02}\n").as_bytes());
        }
        t.feed(&s);
        assert_eq!(t.view_row(0), b"L06");
        assert_eq!(t.view_row(23), b"L29");
    }

    /// `\n` 前尾段驻留、`\n` 后成行。
    #[test]
    fn newline_pushes_tail_as_line() {
        let mut t = TermCore::new();
        t.feed(b"hello");
        assert_eq!(t.view_row(0), b"");
        assert_eq!(t.tail(), b"hello");
        t.feed(b"\n");
        assert_eq!(t.view_row(0), b"hello");
        assert_eq!(t.tail(), b"");
    }

    /// `\b` 删尾段末字节；空尾无操作。
    #[test]
    fn backspace_deletes_tail_byte() {
        let mut t = TermCore::new();
        t.feed(b"abc\x08");
        assert_eq!(t.tail(), b"ab");
        t.feed(b"\x08\x08\x08");
        assert_eq!(t.tail(), b"");
    }

    /// BS-空格-BS 三连逐字节解释净删一格（bsh erase_line 词汇）。
    #[test]
    fn bs_space_bs_net_deletes_one() {
        let mut t = TermCore::new();
        t.feed(b"abc");
        t.feed(b"\x08 \x08");
        assert_eq!(t.tail(), b"ab");
        // erase_line ×3（Ctrl-U 擦三字行）：
        t.feed(b"\x08 \x08\x08 \x08\x08 \x08");
        assert_eq!(t.tail(), b"");
    }

    /// ESC[2J 清行环＋清尾段（bsh clear 7B 的首半）。
    #[test]
    fn esc_2j_clears_screen() {
        let mut t = TermCore::new();
        t.feed(b"old line\n\x1b[2J");
        assert_eq!(t.view_row(0), b"");
        assert_eq!(t.tail(), b"");
        // clear 7B 全序列（含 ESC[H）后 prompt 驻尾段：
        t.feed(b"\x1b[2J\x1b[Hbsh> ");
        assert_eq!(t.view_row(0), b"");
        assert_eq!(t.tail(), b"bsh> ");
    }

    /// ESC[H 与其它 finals 吞（序列字节零入尾，尾段跨序列续写）；参数非
    /// 恰 "2" 的 J 序列不清屏。
    #[test]
    fn esc_h_and_unknown_csi_swallowed() {
        let mut t = TermCore::new();
        t.feed(b"x\x1b[Hy");
        assert_eq!(t.tail(), b"xy"); // 序列字节零入尾
        t.feed(b"keep\n");
        assert_eq!(t.view_row(0), b"xykeep"); // 尾段续写同行成线
        t.feed(b"\x1b[3J"); // 3 ≠ 2：吞且不清
        assert_eq!(t.view_row(0), b"xykeep");
        t.feed(b"\x1b[J"); // 空参数：吞且不清
        assert_eq!(t.view_row(0), b"xykeep");
        t.feed(b"\x1b[1;2H"); // 多参数：吞且不清
        assert_eq!(t.view_row(0), b"xykeep");
        t.feed(b"\x1b[Kz");
        assert_eq!(t.tail(), b"z");
    }

    /// 裸 ESC 后非 `[`：复位，本字节按常规字节落下。
    #[test]
    fn bare_esc_resets_and_falls_through() {
        let mut t = TermCore::new();
        t.feed(b"a\x1bx");
        assert_eq!(t.tail(), b"ax");
        // ESC 后 `\n`：落下成行定稿。
        t.feed(b"\x1b\n");
        assert_eq!(t.view_row(0), b"ax");
    }

    /// `\r` 丢弃。
    #[test]
    fn cr_discarded() {
        let mut t = TermCore::new();
        t.feed(b"a\rb\r");
        assert_eq!(t.tail(), b"ab");
    }

    /// unclosed CSI 乱序字节（非参数非 final）：复位，本字节按常规字节落下
    ///（未识别控制字节照常入尾段——缺省字形面）。
    #[test]
    fn unclosed_csi_falls_through() {
        let mut t = TermCore::new();
        t.feed(b"\x1b[\x01z"); // 0x01 非参数非 final：复位落下入尾，z 照常
        assert_eq!(t.tail(), b"\x01z");
    }

    /// ESC 态中再收 ESC：复位＋丢字节（bsh editor 同形对齐——审查轮补；
    /// esc=1 态与 unclosed CSI（esc=2）态两形）。
    #[test]
    fn esc_in_esc_state_dropped() {
        let mut t = TermCore::new();
        t.feed(b"a\x1b\x1bx"); // esc=1 态收 0x1b：丢，x 照常入尾
        assert_eq!(t.tail(), b"ax");
        let mut t2 = TermCore::new();
        t2.feed(b"b\x1b[1\x1by"); // esc=2 态（参数区）收 0x1b：复位丢弃，y 照常
        assert_eq!(t2.tail(), b"by");
    }

    /// 完成行超 64B 软换行：按 64B 切多物理行入环。
    #[test]
    fn long_line_soft_wraps() {
        let mut t = TermCore::new();
        let mut line = [b'A'; 150];
        line[0] = b'x';
        t.feed(&line);
        t.feed(b"\n");
        let r0 = t.view_row(0);
        assert_eq!(r0.len(), LINE_MAX);
        assert_eq!(&r0[..3], b"xAA");
        assert_eq!(t.view_row(1).len(), LINE_MAX);
        assert!(t.view_row(1).iter().all(|&b| b == b'A'));
        assert_eq!(t.view_row(2).len(), 150 - 2 * LINE_MAX);
        assert_eq!(t.view_row(3), b"");
    }

    /// 尾段多块视图：长尾段前 K-1 块居下、末块归输入行（+光标 ≤64B）。
    #[test]
    fn tail_multiblock_view() {
        let mut t = TermCore::new();
        t.feed(b"hist\n");
        t.feed(&[b'T'; 100]); // 无换行长尾段
        // K = ceil((100+1)/64) = 2：环 1 行 + 尾块 1 行 + 输入行。
        assert_eq!(t.view_row(0), b"hist");
        assert_eq!(t.view_row(1).len(), LINE_MAX);
        assert!(t.view_row(1).iter().all(|&b| b == b'T'));
        let ib = t.input_block();
        assert_eq!(ib.len(), 100 - LINE_MAX); // 末块 36B，UI 追加光标 37B ≤ 64
        assert!(ib.iter().all(|&b| b == b'T'));
        assert!(ib.len() + 1 <= LINE_MAX);
    }

    /// 可见历史随 K 收缩 + prompt 恒在屏：满环 + 长尾段时顶掉最老行。
    #[test]
    fn prompt_always_visible_when_full() {
        let mut t = TermCore::new();
        for i in 0..24 {
            t.feed(format!("row{i:02}\n").as_bytes());
        }
        t.feed(b"bsh> echo "); // 10B 尾段（K=1：零收缩）
        assert_eq!(t.view_row(0), b"row00");
        assert_eq!(t.view_row(23), b"row23");
        assert_eq!(t.input_block(), b"bsh> echo ");
        // 尾段过 64B（K=2）：可见历史收缩一行，尾块占末位行。
        t.feed(&[b'c'; 64]);
        assert_eq!(t.view_row(0), b"row01"); // 最老行被顶掉
        assert_eq!(t.view_row(22), b"row23");
        assert_eq!(t.view_row(23).len(), LINE_MAX); // 尾段前块
        assert!(t.input_block().len() + 1 <= LINE_MAX); // 末块 + 光标
    }

    /// 清屏后状态归零：视图/尾段/输入块全空。
    #[test]
    fn clear_resets_state() {
        let mut t = TermCore::new();
        t.feed(b"fill\nmore\x1b[2J");
        for vi in 0..TERM_ROWS {
            assert_eq!(t.view_row(vi), b"");
        }
        assert_eq!(t.tail(), b"");
        assert_eq!(t.input_block(), b"");
    }

    /// ESC 状态机跨 feed 批次持久（序列字节分批到达）。
    #[test]
    fn esc_state_persists_across_batches() {
        let mut t = TermCore::new();
        t.feed(b"gone\n");
        t.feed(b"\x1b");
        t.feed(b"[2");
        t.feed(b"J");
        assert_eq!(t.view_row(0), b"");
        // 分批的 ESC[H 也不漏字节进尾段：
        t.feed(b"\x1b[");
        t.feed(b"Hok");
        assert_eq!(t.tail(), b"ok");
    }

    /// `^C\n` 回显（Ctrl-C 作废行）：`^C` 追加在被中断行尾成行（真终端
    /// 同形——`bsh> draft^C` 一行）、prompt 重显驻尾段（喂流 = 子回显字节
    /// ——0x03 本身不被子回显，词汇表只有 "^C\n"）。
    #[test]
    fn caret_c_line_recorded() {
        let mut t = TermCore::new();
        t.feed(b"bsh> draft");
        // Interrupt 回显 "^C\n" + prompt 重显 "bsh> "。
        t.feed(b"^C\nbsh> ");
        assert_eq!(t.view_row(0), b"bsh> draft^C"); // ^C 收尾的中断行
        assert_eq!(t.view_row(1), b"");
        assert_eq!(t.tail(), b"bsh> ");
    }

    // —— 行环容量随视口（行数按内容带的高算）——

    /// 最快节奏下回显与输出逐字节交错（bsh 每键一次 1 字节写、命令输出与提示符各
    /// 一次写——与 berry-term 每次 out_s 收割喂一批同形）：80 条 `echo sNN⏎` 连发
    /// 再 `echo tail⏎`，满环滚动后屏上必须恰是最后 24 条命令的回显行与输出行加尾条
    /// 与输入行，不许有任何两行并成一行。字节流对则屏对——并行只能来自字节流本身
    /// （丢键），不是解释器或行环（2026-11-29 集成镜像上「echo s72cho s73」的定因
    /// 钉板）。
    #[test]
    fn fast_interleaved_echo_and_output_never_merge_rows() {
        let mut t = TermCore::with_rows(49);
        let one = |t: &mut TermCore, s: &str| {
            // 回显：每键一字节一批；输出与提示符各一批。
            for b in s.as_bytes() {
                t.feed(&[*b]);
            }
        };
        for i in 0..80u32 {
            one(&mut t, &format!("echo s{i:02}\n"));
            t.feed(format!("s{i:02}\n").as_bytes());
            t.feed(b"bsh> ");
        }
        one(&mut t, "echo tail\n");
        t.feed(b"tail\n");
        t.feed(b"bsh> ");
        // 满环：49 行在册，输入行停在视图末行；可见 = s56 的输出行起（最后 47 行）
        // 加尾条两行。
        let mut expect: Vec<Vec<u8>> = Vec::new();
        for i in 56..80u32 {
            if i != 56 {
                expect.push(format!("bsh> echo s{i:02}").into_bytes());
            }
            expect.push(format!("s{i:02}").into_bytes());
        }
        expect.push(b"bsh> echo tail".to_vec());
        expect.push(b"tail".to_vec());
        assert_eq!(t.input_index(), 49);
        for (vi, want) in expect.iter().enumerate() {
            assert_eq!(t.view_row(vi), want.as_slice(), "第 {vi} 行");
        }
        assert_eq!(t.input_block(), b"bsh> ");
    }

    /// with_rows 夹取：下限 TERM_ROWS_MIN、上限 TERM_ROWS_MAX、界内原值。
    #[test]
    fn with_rows_clamps_to_bounds() {
        assert_eq!(TermCore::with_rows(0).rows(), TERM_ROWS_MIN);
        assert_eq!(TermCore::with_rows(1).rows(), TERM_ROWS_MIN);
        assert_eq!(TermCore::with_rows(30).rows(), 30);
        assert_eq!(TermCore::with_rows(TERM_ROWS_MAX).rows(), TERM_ROWS_MAX);
        assert_eq!(TermCore::with_rows(1000).rows(), TERM_ROWS_MAX);
        assert_eq!(TermCore::new().rows(), TERM_ROWS);
    }

    /// 小容量环：容量 7——7 行历史恰好占满、第 8 行顶掉最老行；输入行自顶起
    /// 跟在最后一行历史之后，满环后停在末行。
    #[test]
    fn small_ring_scrolls_at_capacity_and_input_follows_history() {
        let mut t = TermCore::with_rows(7);
        assert_eq!(t.input_index(), 0, "空终端：输入行在视口顶行");
        for i in 0..7 {
            t.feed(format!("L{i}\n").as_bytes());
            assert_eq!(t.input_index(), i + 1, "输入行紧跟最后一行历史");
        }
        assert_eq!(t.view_row(0), b"L0");
        assert_eq!(t.view_row(6), b"L6");
        t.feed(b"bsh> ");
        assert_eq!(t.input_index(), 7, "满环：输入行在视图末行");
        assert_eq!(t.input_block(), b"bsh> ");
        t.feed(b"run\nbsh> ");
        assert_eq!(t.view_row(0), b"L1", "最老行被顶掉");
        assert_eq!(t.view_row(6), b"bsh> run");
        assert_eq!(t.input_index(), 7);
        assert_eq!(t.view_row(7), b"", "容量之外无行");
    }

    /// 小环滚过两整圈：满环推进的 head 必须按本环容量取模——容量 7 推 21 行
    /// （7 填满 + 14 两圈）后可见的恰是最后 7 行、行序不乱。
    #[test]
    fn small_ring_two_full_cycles_keep_last_rows_in_order() {
        let mut t = TermCore::with_rows(7);
        for i in 0..21 {
            t.feed(format!("L{i:02}\n").as_bytes());
        }
        for vi in 0..7 {
            let want = format!("L{:02}", 14 + vi);
            assert_eq!(t.view_row(vi), want.as_bytes(), "行 {vi} 应为 {want}");
        }
        assert_eq!(t.view_row(7), b"", "容量之外无行");
        assert_eq!(t.input_index(), 7, "满环：输入行停在视图末行");
    }

    /// 大容量环（竖屏生产形 49）：缺省 24 行之外的第 24、40、48 行必须可见
    /// （越界判据按本环容量 cap，不按缺省 TERM_ROWS）。
    #[test]
    fn large_cap_rows_beyond_default_are_visible() {
        let mut t = TermCore::with_rows(49);
        for i in 0..49 {
            t.feed(format!("R{i:02}\n").as_bytes());
        }
        assert_eq!(t.input_index(), 49, "满环：输入行在视图末行（下标 = 容量）");
        assert_eq!(t.view_row(24), b"R24");
        assert_eq!(t.view_row(40), b"R40");
        assert_eq!(t.view_row(48), b"R48");
        assert_eq!(t.view_row(49), b"", "容量之外无行");
        t.feed(b"L49\n");
        assert_eq!(t.view_row(0), b"R01", "满环后推进：最老行被顶掉");
        assert_eq!(t.view_row(48), b"L49");
    }

    /// 行环滚动那一帧：每一行历史的可见内容都变（整帧重画的依据——行是透明底
    /// Text，增量帧不清底会把旧行形留在新行形下面）。
    #[test]
    fn scroll_rewrites_every_history_row() {
        let mut t = TermCore::with_rows(7);
        for i in 0..7 {
            t.feed(format!("L{i:02}\n").as_bytes());
        }
        let before: Vec<Vec<u8>> = (0..7).map(|i| t.view_row(i).to_vec()).collect();
        t.feed(b"bsh> cmd\nbsh> ");
        let after: Vec<Vec<u8>> = (0..7).map(|i| t.view_row(i).to_vec()).collect();
        for i in 0..7 {
            assert_ne!(before[i], after[i], "滚动后第 {i} 行内容必须变");
        }
        assert_eq!(after[0], b"L01");
        assert_eq!(after[5], b"L06");
        assert_eq!(after[6], b"bsh> cmd");
    }

    // —— 帧决策纯面（文字变了的行先清底再重画；行环滚动那一帧是整帧）——

    /// 视图快照（UI 胶水层 sync 的同款拼法）：历史行 = view_row，输入行 = 尾段
    /// 末块 + 自绘光标 `_`，其余空行。
    fn snap_rows(t: &TermCore, rows: usize) -> Vec<Vec<u8>> {
        let inp = t.input_index().min(rows - 1);
        (0..rows)
            .map(|i| {
                if i < inp {
                    t.view_row(i).to_vec()
                } else if i == inp {
                    [t.input_block(), b"_"].concat()
                } else {
                    Vec::new()
                }
            })
            .collect()
    }

    /// 两张快照间变了的首末行。
    fn dirty_span(a: &[Vec<u8>], b: &[Vec<u8>]) -> (Option<usize>, Option<usize>) {
        let mut first = None;
        let mut last = None;
        for i in 0..a.len().min(b.len()) {
            if a[i] != b[i] {
                first.get_or_insert(i);
                last = Some(i);
            }
        }
        (first, last)
    }

    /// 行环滚动的那一帧：每一行历史的可见内容都变（增量帧不清底，旧行形会留
    /// 在新行形下面——首行两条叠印、末行半截）——变了的是首行到输入行之上的
    /// 全部历史行；输入行文字没变（同一 prompt）时不必清它。
    #[test]
    fn scroll_frame_clears_every_history_row() {
        let rows = 8usize;
        let mut t = TermCore::with_rows(rows - 1);
        for i in 0..(rows - 1) {
            t.feed(format!("L{i}\n").as_bytes());
        }
        t.feed(b"bsh> ");
        // 满环：历史占前 rows-1 行、输入行在末行——全部可见行都有字。
        assert_eq!(t.input_index(), rows - 1);
        let before = snap_rows(&t, rows);
        t.feed(b"run\nbsh> ");
        let after = snap_rows(&t, rows);
        let (first, last) = dirty_span(&before, &after);
        assert_eq!((first, last), (Some(0), Some(rows - 2)), "滚动后每一行历史都变、输入行文字不变");
        assert_eq!(FramePlan::from_dirty_rows(rows, first, last), FramePlan::Rows { first: 0, last: rows - 2 });
        assert_eq!(after[0], b"L1");
        assert_eq!(after[rows - 2], b"bsh> run");
        assert_eq!(after[rows - 1], b"bsh> _");
    }

    /// 滚动连带输入行也变（子换了 prompt）的那一帧：可见行全变 → 整帧重画。
    #[test]
    fn scroll_frame_with_changed_prompt_is_full() {
        let rows = 8usize;
        let mut t = TermCore::with_rows(rows - 1);
        for i in 0..(rows - 1) {
            t.feed(format!("L{i}\n").as_bytes());
        }
        t.feed(b"bsh> ");
        let before = snap_rows(&t, rows);
        t.feed(b"run\nsh-1$ ");
        let after = snap_rows(&t, rows);
        let (first, last) = dirty_span(&before, &after);
        assert_eq!((first, last), (Some(0), Some(rows - 1)), "可见行全变");
        assert_eq!(FramePlan::from_dirty_rows(rows, first, last), FramePlan::Full, "这一帧的 damage 是整帧");
    }

    /// 只动一行的帧（键入一个字符：输入行变长）只清那一行。
    #[test]
    fn typing_frame_clears_only_the_input_row() {
        let rows = 8usize;
        let mut t = TermCore::with_rows(rows - 1);
        for i in 0..3 {
            t.feed(format!("L{i}\n").as_bytes());
        }
        t.feed(b"bsh> ");
        assert_eq!(t.input_index(), 3, "未满环：输入行紧跟最后一行历史");
        let before = snap_rows(&t, rows);
        t.feed(b"x");
        let after = snap_rows(&t, rows);
        let (first, last) = dirty_span(&before, &after);
        assert_eq!((first, last), (Some(3), Some(3)));
        assert_eq!(FramePlan::from_dirty_rows(rows, first, last), FramePlan::Rows { first: 3, last: 3 });
        // 没有新输出（同一快照）→ 不出帧。
        assert_eq!(FramePlan::from_dirty_rows(rows, dirty_span(&after, &after).0, dirty_span(&after, &after).1), FramePlan::None);
    }

    /// from_dirty_rows 的边界：没变 → None；首行变 → Rows 从 0；末行变 → Rows 到
    /// 末；越界夹取；first > last 当没变；零行页当没变。
    #[test]
    fn frame_plan_from_dirty_rows_bounds() {
        assert_eq!(FramePlan::from_dirty_rows(8, None, None), FramePlan::None);
        assert_eq!(FramePlan::from_dirty_rows(8, Some(3), None), FramePlan::None);
        assert_eq!(FramePlan::from_dirty_rows(8, None, Some(3)), FramePlan::None);
        assert_eq!(FramePlan::from_dirty_rows(8, Some(0), Some(6)), FramePlan::Rows { first: 0, last: 6 });
        assert_eq!(FramePlan::from_dirty_rows(8, Some(2), Some(7)), FramePlan::Rows { first: 2, last: 7 });
        assert_eq!(FramePlan::from_dirty_rows(8, Some(0), Some(7)), FramePlan::Full);
        assert_eq!(FramePlan::from_dirty_rows(8, Some(0), Some(99)), FramePlan::Full, "末行越界夹到末行即张满");
        assert_eq!(FramePlan::from_dirty_rows(8, Some(5), Some(3)), FramePlan::None, "first > last 视为没变");
        assert_eq!(FramePlan::from_dirty_rows(8, Some(9), Some(9)), FramePlan::None, "首行越界当没变");
        assert_eq!(FramePlan::from_dirty_rows(0, Some(0), Some(0)), FramePlan::None);
        assert_eq!(FramePlan::from_dirty_rows(1, Some(0), Some(0)), FramePlan::Full, "单行页：那一行变就是整帧");
        assert!(FramePlan::Full.is_full());
        assert!(!FramePlan::Rows { first: 0, last: 0 }.is_full());
        assert!(!FramePlan::None.is_full());
    }

    /// 小容量环 + 长尾段：K 块占位后可见历史按 K 收缩，输入行仍在视图末行。
    #[test]
    fn small_ring_long_tail_shrinks_history() {
        let mut t = TermCore::with_rows(7);
        for i in 0..7 {
            t.feed(format!("L{i}\n").as_bytes());
        }
        t.feed(&[b'T'; 130]); // K = ceil(131/64) = 3：尾段前 2 块占 2 行
        assert_eq!(t.view_row(0), b"L2", "可见历史收缩两行");
        assert_eq!(t.view_row(4), b"L6");
        assert_eq!(t.view_row(5).len(), LINE_MAX);
        assert_eq!(t.view_row(6).len(), LINE_MAX);
        assert_eq!(t.input_index(), 7);
        assert_eq!(t.input_block().len(), 2);
    }

    /// 小容量环 + 尾段两块（满环后键入 64 字节以上未换行）：最老一行让位
    /// 给尾段首块、最新历史行仍在视图里、输入行停在视图末行、末块只剩
    /// 光标前的余字节——环可见行数按尾段块数收缩的判定在 K=2 形上成立。
    #[test]
    fn small_ring_two_block_tail_pushes_out_oldest_row_only() {
        let mut t = TermCore::with_rows(7);
        for i in 0..7 {
            t.feed(format!("L{i}\n").as_bytes());
        }
        let mut tail = [b'T'; 70];
        tail[64..].copy_from_slice(b"tail67");
        t.feed(&tail); // K = ceil(71/64) = 2：尾段首块占 1 行
        assert_eq!(t.view_row(0), b"L1", "最老一行 L0 让位，其余历史行顺序不变");
        assert_eq!(t.view_row(4), b"L5");
        assert_eq!(t.view_row(5), b"L6", "最新历史行仍在视图里");
        assert_eq!(t.view_row(6), &tail[..64], "尾段首块整块占一行");
        assert_eq!(t.input_index(), 7, "输入行仍在视图末行");
        assert_eq!(t.input_block(), b"tail67");
        assert_eq!(t.tail().len(), 70);
    }

    // —— triage 纯面（2026-11-20 超时会流分诊刀 P4 测试族：九键回归/
    // 溢出丢新/保序负证/忙段提示/排空全链/子死清零/死判收敛表）——

    use crate::triage::{
        Backlog, DeathEntry, DeathVerdict, KeyAct, Liveness, SendFeed, CHILD_BUSY_HINT_NS,
        KEYPEND_CAP,
    };

    /// ① 九键回归（病灶一钉板）：通道深 8——8 键 Sent 直达、第 9 键
    /// Full 转缓**不判死**；零 Dropped；busy_since 置位（hint_at 在席）；
    /// 排空毕 episode 回报零丢键、忙段复位。
    #[test]
    fn backlog_nine_keys_full_turns_to_buffer() {
        let mut bl = Backlog::new();
        let t = 1_000u64;
        for i in 0..8u8 {
            assert_eq!(bl.on_key(SendFeed::Sent, b'a' + i, t), KeyAct::Delivered);
        }
        assert_eq!(bl.pending_len(), 0);
        assert_eq!(bl.hint_at(), None); // 未开忙段
        // 第 9 键：满队（CHAN_DEPTH=8 已积压）→ 入缓开忙段——EBUSY 非
        // 死信号（G5），本状态机无任何死判出口。
        assert_eq!(bl.on_key(SendFeed::Full, b'z', t), KeyAct::Buffered);
        assert_eq!(bl.pending_len(), 1);
        assert_eq!(bl.hint_at(), Some(t + CHILD_BUSY_HINT_NS)); // busy_since 置位
        // 排空：单键送达、episode 回报零丢键、忙段复位。
        assert_eq!(bl.next_pending(), Some(b'z'));
        assert_eq!(bl.on_sent(), Some(0));
        assert_eq!(bl.next_pending(), None);
        assert_eq!(bl.hint_at(), None);
    }

    /// ② 溢出丢新不丢旧：CAP+5 键全 Full → 前 CAP 入缓、后 5
    /// DroppedNew；排空 FIFO 序断言（0..=255 逐字节＝入缓序）＋排空毕
    /// episode 回报 dropped=5（④ 的丢键>0 面）。
    #[test]
    fn backlog_overflow_drops_new_keeps_fifo() {
        let mut bl = Backlog::new();
        for i in 0..KEYPEND_CAP {
            assert_eq!(bl.on_key(SendFeed::Full, i as u8, 0), KeyAct::Buffered);
        }
        for k in 0..5u8 {
            assert_eq!(bl.on_key(SendFeed::Full, 0xF0 | k, 0), KeyAct::DroppedNew);
        }
        assert_eq!(bl.pending_len(), KEYPEND_CAP);
        // 排空全链：FIFO 序＝入缓序（丢新不丢旧——旧键 0..=255 全在）；
        // 末键送达后回报本忙段丢新总数 5。
        for i in 0..KEYPEND_CAP {
            assert_eq!(bl.next_pending(), Some(i as u8));
            let last = i + 1 == KEYPEND_CAP;
            assert_eq!(bl.on_sent(), if last { Some(5) } else { None });
        }
        assert_eq!(bl.next_pending(), None);
        assert_eq!(bl.hint_at(), None); // 忙段复位
    }

    /// ②′ 保序不变量负证：pending 非空时 Sent 不旁路（误喂 Sent 也入缓
    /// ——模型无旁路口）；LinkErr 不进 Backlog（防御＝丢新键、零状态
    /// 污染——不开忙段不动计数）。
    #[test]
    fn backlog_no_bypass_when_pending_and_linkerr_rejected() {
        let mut bl = Backlog::new();
        assert_eq!(bl.on_key(SendFeed::Full, b'x', 7), KeyAct::Buffered);
        // pending 非空时误喂 Sent（调用方违约形态）：不 Delivered、入缓
        // ——排空序 x 先 y 后（不靠时序假设的结构性保序）。
        assert_eq!(bl.on_key(SendFeed::Sent, b'y', 7), KeyAct::Buffered);
        assert_eq!(bl.pending_len(), 2);
        assert_eq!(bl.next_pending(), Some(b'x'));
        assert_eq!(bl.on_sent(), None);
        assert_eq!(bl.next_pending(), Some(b'y'));
        assert_eq!(bl.on_sent(), Some(0));
        // LinkErr 防御：丢新键、零状态污染（随后键流全新态起算）。
        let mut bl2 = Backlog::new();
        assert_eq!(bl2.on_key(SendFeed::LinkErr, b'e', 7), KeyAct::DroppedNew);
        assert_eq!(bl2.pending_len(), 0);
        assert_eq!(bl2.hint_at(), None);
        assert_eq!(bl2.on_key(SendFeed::Sent, b'k', 7), KeyAct::Delivered);
    }

    /// ③ 忙段提示恰一次：阈值前不出、到点出行附在缓键数、出行后不再出
    ///（hint_at 同步熄灭）；排空复位后再忙段再提示（新忙段新起点）。
    #[test]
    fn backlog_hint_once_per_episode_rearms_after_drain() {
        let mut bl = Backlog::new();
        let t0 = 100u64;
        assert_eq!(bl.on_key(SendFeed::Full, b'1', t0), KeyAct::Buffered);
        assert_eq!(bl.on_key(SendFeed::Full, b'2', t0), KeyAct::Buffered);
        assert_eq!(bl.hint_due(t0 + CHILD_BUSY_HINT_NS - 1), None);
        assert_eq!(bl.hint_due(t0 + CHILD_BUSY_HINT_NS), Some(2)); // 附 pending 数
        assert_eq!(bl.hint_due(t0 + CHILD_BUSY_HINT_NS + 1), None); // 恰一次
        assert_eq!(bl.hint_at(), None); // 已出行不再给 deadline
        // 排空复位（末键送达＝忙段毕）。
        assert_eq!(bl.next_pending(), Some(b'1'));
        assert_eq!(bl.on_sent(), None);
        assert_eq!(bl.next_pending(), Some(b'2'));
        assert_eq!(bl.on_sent(), Some(0));
        // 再忙段（新起点 t1）：再提示。
        let t1 = t0 + 60 * 1_000_000_000;
        assert_eq!(bl.on_key(SendFeed::Full, b'3', t1), KeyAct::Buffered);
        assert_eq!(bl.hint_due(t1 + CHILD_BUSY_HINT_NS - 1), None);
        assert_eq!(bl.hint_due(t1 + CHILD_BUSY_HINT_NS), Some(1));
    }

    /// ④ 排空全链（中段续键对账）：300 键溢出 44 后排空半程、中途续入
    /// 10 键（pending 非空一律入缓 FIFO 尾接——Sent 亦不旁路）、续排空
    /// ——episode 回报＝本忙段丢新总数 44，到达序＝入缓序全链一致。
    #[test]
    fn backlog_drain_chain_reports_episode_drops_with_mid_arrivals() {
        let mut bl = Backlog::new();
        for i in 0..300usize {
            let act = bl.on_key(SendFeed::Full, (i % 256) as u8, 0);
            if i < KEYPEND_CAP {
                assert_eq!(act, KeyAct::Buffered);
            } else {
                assert_eq!(act, KeyAct::DroppedNew);
            }
        }
        let mut received = Vec::new();
        for _ in 0..128 {
            received.push(bl.next_pending().unwrap());
            assert_eq!(bl.on_sent(), None); // 半程无 episode 回报
        }
        // 中途续键 10 枚：pending 非空——Sent 亦入缓（尾接不插队）。
        for k in 0..10u8 {
            assert_eq!(bl.on_key(SendFeed::Sent, b'0' + k, 0), KeyAct::Buffered);
        }
        while let Some(b) = bl.next_pending() {
            received.push(b);
            let report = bl.on_sent();
            if bl.pending_len() == 0 {
                assert_eq!(report, Some(44)); // 排空毕＝本忙段丢新总数
            } else {
                assert_eq!(report, None);
            }
        }
        let mut expect: Vec<u8> = (0..KEYPEND_CAP).map(|i| i as u8).collect();
        expect.extend((0..10u8).map(|k| b'0' + k));
        assert_eq!(received, expect); // 到达序＝入缓序（续键尾接）
        assert_eq!(bl.on_sent(), None); // 空缓无操作
    }

    /// ⑤ 子死清零：on_child_dead 回报在缓键数并全态复位（respawn 整体
    /// 替换的显式面——新会话不继承旧键）；清零后新键从零态起。
    #[test]
    fn backlog_child_dead_reports_pending_and_wipes() {
        let mut bl = Backlog::new();
        for k in 0..5u8 {
            assert_eq!(bl.on_key(SendFeed::Full, b'a' + k, 0), KeyAct::Buffered);
        }
        assert_eq!(bl.on_child_dead().0, 5);
        assert_eq!(bl.pending_len(), 0);
        assert_eq!(bl.next_pending(), None);
        assert_eq!(bl.hint_at(), None);
        assert_eq!(bl.hint_due(u64::MAX), None);
        // 清零后：Sent 直达（零残留）、新忙段全新起算。
        assert_eq!(bl.on_key(SendFeed::Sent, b'z', 0), KeyAct::Delivered);
        assert_eq!(bl.on_key(SendFeed::Full, b'w', 9), KeyAct::Buffered);
        assert_eq!(bl.hint_at(), Some(9 + CHILD_BUSY_HINT_NS));
    }

    /// ⑥ 死判收敛表（四入口全 TerminateThenReap 单路）：L1 EOF／L3
    /// stdout 臂／L3 键路臂×死询两标——Liveness 仅诊断不改变收敛
    ///（G5／裁决 5 表测执法）。
    #[test]
    fn death_entry_table_all_converge_terminate_then_reap() {
        let table = [
            DeathEntry::StdoutEof,
            DeathEntry::StdoutErr,
            DeathEntry::SendLinkErr(Liveness::Terminated),
            DeathEntry::SendLinkErr(Liveness::Alive),
        ];
        for e in &table {
            assert_eq!(e.converge(), DeathVerdict::TerminateThenReap);
        }
    }
}

#[cfg(test)]
mod newline_equivalence {
    use super::*;

    #[test]
    fn committing_a_batched_tail_matches_pushing_the_line() {
        for cap in [TERM_ROWS_MIN, 12, TERM_ROWS_MAX] {
            let mut fed = TermCore::with_rows(cap);
            let mut direct = TermCore::with_rows(cap);
            for n in 0..=TAIL_MAX {
                let line = vec![b'a' + (n % 26) as u8; n];
                for part in line.chunks(17) {
                    fed.feed(part);
                }
                fed.feed(&[10]);
                direct.push_line(&line);
                assert!(fed.tail().is_empty());
                assert_eq!(fed.input_index(), direct.input_index());
                let first = fed.input_index() - n.div_ceil(LINE_MAX).max(1);
                for (i, chunk) in line.chunks(LINE_MAX).enumerate() {
                    assert_eq!(fed.view_row(first + i), chunk);
                }
                if n == 0 {
                    assert_eq!(fed.view_row(first), b"");
                }
                for y in 0..=fed.input_index() {
                    assert_eq!(fed.view_row(y), direct.view_row(y));
                }
            }
        }
    }
}
