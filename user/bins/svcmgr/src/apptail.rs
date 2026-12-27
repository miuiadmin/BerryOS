//! apptail —— console=false 应用输出尾部的环形缓冲、按帧切分与诊断路发送的
//! 纯逻辑（I/O 经 [`DiagPort`] 抽象，本模块零系统调用）。
//!
//! GUI 根修契约 C7「失败可见」：应用非零退出或启动后没建窗时，svcmgr 把它
//! stdout/stderr 的最后几行带 `app <ID>: ` 前缀打到串口。串口是通道，单帧
//! inline 载荷有上限（[`CHAN_FRAME_MAX`]）。旧形把四行拼成一帧发出：应用末
//! 四行各不短于 50 字节就超限（四行各 96 列的形是 440 字节），内核 -EINVAL
//! 拒收、发送路自陷、G1.5 杀 init，全桌面连灭（GUI 根修第二轮后半 SX-3）。
//! 现行形一行一帧：帧长 = 前缀 + 行帽 + 换行 = [`APP_TAIL_FRAME_SZ`]，编译期
//! 钉在上限内；发送不自陷（丢了只少一行线索），**整次转储共用一份等待预算**
//! （console 卡住时最坏阻塞一份预算，不是每帧各一份——补刀轮复核 P2）。

/// 尾部环形缓冲帽（字节）：够装最后 4 行 × 96 列再加一段 Rust panic 的三行
/// （file:line:col、消息、note——常超 256 字节）；四槽共 2 KiB 静态，平像距
/// `.pager_entry` 的余量见车道报告。行界表长随之为 APP_TAIL_SZ + 1。
pub const APP_TAIL_SZ: usize = 512;
/// 失败时打到串口的尾部行数帽。
pub const APP_TAIL_LINES: usize = 4;
/// 单行打印帽（超出截断——串口是慢设备，长行刷屏）。
pub const APP_TAIL_LINE_MAX: usize = 96;
/// `app <ID>: ` 前缀里的 id 帽（超出截断）。
pub const APP_TAIL_ID_MAX: usize = 24;
/// 通道单帧 inline 载荷上限——kernel chanface `CHAN_MSG_MAX` 的镜像值（ABI
/// 常量，改值 = ABI 事故；netdproto、ksproto 各有一份同值镜像）。send 超过它
/// 内核不排直接 -EINVAL（`send_args_legal`）。
pub const CHAN_FRAME_MAX: usize = 256;
/// 单帧输出窗：`app `（4）+ id（≤ [`APP_TAIL_ID_MAX`]）+ `: `（2）+ 行帽 + 换行。
pub const APP_TAIL_FRAME_SZ: usize = 4 + APP_TAIL_ID_MAX + 2 + APP_TAIL_LINE_MAX + 1;

/// 一帧恒在通道上限内（SX-3 的结构性保证——改行帽或 id 帽撞上限时编译期红）。
const _: () = assert!(APP_TAIL_FRAME_SZ <= CHAN_FRAME_MAX);

/// 环形尾部追加：新数据覆盖最旧的字节，恒保留最后 [`APP_TAIL_SZ`] 字节
/// （`tail_len` 继续累加——读侧按模展开）。
pub fn app_tail_push(tail: &mut [u8; APP_TAIL_SZ], tail_len: &mut usize, data: &[u8]) {
    for &b in data {
        tail[*tail_len % APP_TAIL_SZ] = b;
        *tail_len += 1;
    }
}

/// `app <ID>: ` 前缀写入（返回写入后的偏移；调用方保证 out 余量 ≥ 6 + 24）。
pub fn app_line_prefix(out: &mut [u8], mut n: usize, id: &[u8]) -> usize {
    out[n..n + 4].copy_from_slice(b"app ");
    n += 4;
    let id = &id[..id.len().min(APP_TAIL_ID_MAX)];
    out[n..n + id.len()].copy_from_slice(id);
    n += id.len();
    out[n] = b':';
    out[n + 1] = b' ';
    n + 2
}

/// 十进制无符号数写入（返回写入后的偏移；调用方保证 out 余量 ≥ 20）。
pub fn app_dec(out: &mut [u8], mut n: usize, mut v: u64) -> usize {
    let mut digits = [0u8; 20];
    let mut d = 0usize;
    loop {
        digits[d] = b'0' + (v % 10) as u8;
        d += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    while d > 0 {
        d -= 1;
        out[n] = digits[d];
        n += 1;
    }
    n
}

/// 行界表：环形缓冲按时序展开后按 '\n' 切行。`lines[k]` = 第 k 行起点
/// （k ≤ n，n = 行数，末行无换行也算一行）；`first` = 末尾 `max_lines` 行里
/// 第一行的序号（整段若首行是被环形截断的半行也照收——它是最旧的）。
struct LineTable {
    start: usize,
    len: usize,
    first: usize,
    n: usize,
    lines: [u16; APP_TAIL_SZ + 1],
}

fn scan_lines(tail: &[u8; APP_TAIL_SZ], tail_len: usize, max_lines: usize) -> LineTable {
    let full = tail_len >= APP_TAIL_SZ;
    let start = if full { tail_len % APP_TAIL_SZ } else { 0 };
    let len = tail_len.min(APP_TAIL_SZ);
    let at = |k: usize| tail[(start + k) % APP_TAIL_SZ];
    // 表长 +1：缓冲里至多 APP_TAIL_SZ 个换行，行数至多 APP_TAIL_SZ + 1（起点
    // 值 ≤ APP_TAIL_SZ，u16 装得下——表落在栈上，按 u16 省一半）。
    let mut lines = [0u16; APP_TAIL_SZ + 1];
    let mut n = 0usize;
    for k in 0..len {
        if at(k) == b'\n' {
            n += 1;
            lines[n] = (k + 1) as u16;
        }
    }
    // 末行无换行才算第 n 行（以换行收尾的输出末尾不是一行——否则它会白占
    // 一个行额，把真正的末行挤出窗口）。
    if len > 0 && at(len - 1) != b'\n' {
        n += 1;
    }
    LineTable { start, len, first: n.saturating_sub(max_lines), n, lines }
}

impl LineTable {
    /// 第 `l` 行的字节范围 [s, e)（行尾的 '\r' 与 '\n' 剥掉）；e == s = 空行。
    fn span(&self, tail: &[u8; APP_TAIL_SZ], l: usize) -> (usize, usize) {
        let s = self.lines[l] as usize;
        let mut e = if l + 1 < self.n { self.lines[l + 1] as usize - 1 } else { self.len };
        let at = |k: usize| tail[(self.start + k) % APP_TAIL_SZ];
        while e > s && (at(e - 1) == b'\r' || at(e - 1) == b'\n') {
            e -= 1;
        }
        (s, e)
    }
}

/// 尾部第 `li` 帧（纯函数，0 起）：取末尾 `max_lines` 行、去掉其中的空行后的
/// 第 `li` 行，带 `app <ID>: ` 前缀写入 `out`（每行截到 `line_max` 列、不可打印
/// 字节换成 '.'、以换行收尾），返回写入字节数；`li` 超出可打行数 → 0（调用方
/// 据此收尾）。一行恒一帧：写入长 ≤ 4 + id 帽 + 2 + `line_max` + 1——调用方
/// 以 [`APP_TAIL_LINES`]、[`APP_TAIL_LINE_MAX`] 调用时即 [`APP_TAIL_FRAME_SZ`]，
/// 在 [`CHAN_FRAME_MAX`] 之内。`out` 须有那么多余量。
pub fn app_tail_frame(
    tail: &[u8; APP_TAIL_SZ],
    tail_len: usize,
    id: &[u8],
    li: usize,
    max_lines: usize,
    line_max: usize,
    out: &mut [u8],
) -> usize {
    let lt = scan_lines(tail, tail_len, max_lines);
    let mut k = 0usize; // 已越过的可打行数
    for l in lt.first..lt.n {
        let (s, e) = lt.span(tail, l);
        if e == s {
            continue;
        }
        if k < li {
            k += 1;
            continue;
        }
        let at = |i: usize| tail[(lt.start + i) % APP_TAIL_SZ];
        let mut w = app_line_prefix(out, 0, id);
        for i in s..e {
            if i - s >= line_max {
                break;
            }
            let c = at(i);
            out[w] = if (0x20..0x7F).contains(&c) { c } else { b'.' };
            w += 1;
        }
        out[w] = b'\n';
        return w + 1;
    }
    0
}

/// 诊断帧一次非阻塞试发的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagSend {
    /// 发出。
    Sent,
    /// 通道满（内核 -EBUSY）：等到 WRITABLE 后可重试。
    Busy,
    /// 其它错（参数错、柄已关一类的——重试无意义）：丢这一帧。
    Rejected,
}

/// 诊断路的 I/O 面：[`diag_send_budgeted`] 的纯逻辑经它发帧——bin 侧以 console
/// 柄实现，host 单测以假端口实现。时刻与帽同坐标系（绝对纳秒）。
pub trait DiagPort {
    /// 非阻塞试发一帧。
    fn try_send(&mut self, frame: &[u8]) -> DiagSend;
    /// 现在时刻。
    fn now_ns(&mut self) -> u64;
    /// 等 WRITABLE 到绝对时刻 `deadline`：等到 = true；帽到点或错码 = false。
    fn wait_writable(&mut self, deadline: u64) -> bool;
}

/// 诊断路发送（不自陷——GUI 根修第二轮后半 SX-3）：先非阻塞试发，满了才等，
/// 等待帽是调用方给的绝对时刻 `deadline`——**一次转储的全部帧传同一个**（见
/// [`diag_exit_send`]）。三处失败都只丢这一帧、返回 false：①帧长 0 或超过
/// [`CHAN_FRAME_MAX`]（根本不发）；②非 BUSY 的错；③预算已用完（现在不早于
/// `deadline`，不再等）或等待帽到点、错码。诊断帧丢了只是少一行线索；自陷是
/// G1.5 杀 init、全桌面连灭。
pub fn diag_send_budgeted(port: &mut impl DiagPort, frame: &[u8], deadline: u64) -> bool {
    if frame.is_empty() || frame.len() > CHAN_FRAME_MAX {
        return false;
    }
    loop {
        match port.try_send(frame) {
            DiagSend::Sent => return true,
            DiagSend::Rejected => return false,
            DiagSend::Busy => {}
        }
        if port.now_ns() >= deadline {
            return false; // 预算用完：这一帧与余帧都不再等
        }
        if !port.wait_writable(deadline) {
            return false;
        }
    }
}

/// 尾部转储：逐帧经 [`diag_send_budgeted`] 发出（帧序 = 时序），`deadline` 是
/// 整次转储共用的等待帽。一帧丢了就停（预算用完或通道拒收——余帧不必再试）。
/// 返回发出的帧数；零有效行 = 0。
pub fn app_tail_send(
    port: &mut impl DiagPort,
    id: &[u8],
    tail: &[u8; APP_TAIL_SZ],
    tail_len: usize,
    deadline: u64,
) -> usize {
    let mut out = [0u8; APP_TAIL_FRAME_SZ];
    let mut li = 0;
    while li < APP_TAIL_LINES {
        let n = app_tail_frame(tail, tail_len, id, li, APP_TAIL_LINES, APP_TAIL_LINE_MAX, &mut out);
        if n == 0 {
            return li; // 没有可打的行了
        }
        if !diag_send_budgeted(port, &out[..n], deadline) {
            return li;
        }
        li += 1;
    }
    li
}

/// 一次失败转储的产出（头部行有没有发出、尾部发出几帧）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagDump {
    pub head_sent: bool,
    pub frames_sent: usize,
}

/// 真异常退出的细节（契约 C7）：`app <ID> exit <code>`（十进制真码——内核
/// G1.5 击杀与 abort 码同形可见：内核行 + 本行数值对得上是哪个应用）+ 输出
/// 尾部。
///
/// **整次共用一份等待预算**（补刀轮复核 P2）：`budget_ns` 从现在起算一次，
/// 头部行与每一帧尾部都传同一个到期时刻。旧形每帧各等一个帽：console 卡住
/// 时 1 行头部 + 4 帧尾部 = 5 次发送在 svcmgr 的 serve 环里最坏阻塞 50 秒
/// （全桌面无响应），比它替掉的自陷形（10 秒后 init 被杀）还长。现行最坏
/// 阻塞 = 一份预算。头部行丢了就不再试尾部（通道拒收或预算用完，余帧同命）。
pub fn diag_exit_send(
    port: &mut impl DiagPort,
    id: &[u8],
    code: i32,
    tail: &[u8; APP_TAIL_SZ],
    tail_len: usize,
    budget_ns: u64,
) -> DiagDump {
    let mut line = [0u8; 4 + APP_TAIL_ID_MAX + 2 + 5 + 1 + 20 + 1];
    let mut n = app_line_prefix(&mut line, 0, id);
    line[n..n + 5].copy_from_slice(b"exit ");
    n += 5;
    if code < 0 {
        line[n] = b'-';
        n += 1;
    }
    n = app_dec(&mut line, n, code.unsigned_abs() as u64);
    line[n] = b'\n';
    diag_head_tail_send(port, &line[..n + 1], id, tail, tail_len, budget_ns)
}

/// 「启动后没建窗」细节（契约 C7）：`app <ID> no win <N>s` + 输出尾部——用户
/// 点了图标、应用进程活着、窗表里却没有它的窗 = 点不动的桌面，原因多在应用
/// 自己启动期的那几行输出里。预算同 [`diag_exit_send`]：整次一份。
pub fn diag_nowin_send(
    port: &mut impl DiagPort,
    id: &[u8],
    secs: u64,
    tail: &[u8; APP_TAIL_SZ],
    tail_len: usize,
    budget_ns: u64,
) -> DiagDump {
    let mut line = [0u8; 4 + APP_TAIL_ID_MAX + 2 + 7 + 20 + 1 + 1];
    let mut n = app_line_prefix(&mut line, 0, id);
    line[n..n + 7].copy_from_slice(b"no win ");
    n += 7;
    n = app_dec(&mut line, n, secs);
    line[n] = b's';
    line[n + 1] = b'\n';
    diag_head_tail_send(port, &line[..n + 2], id, tail, tail_len, budget_ns)
}

/// 头部行 + 尾部帧，整次一份预算：到期时刻在起点算一次，两段传同一个。
fn diag_head_tail_send(
    port: &mut impl DiagPort,
    head: &[u8],
    id: &[u8],
    tail: &[u8; APP_TAIL_SZ],
    tail_len: usize,
    budget_ns: u64,
) -> DiagDump {
    let deadline = port.now_ns().saturating_add(budget_ns);
    if !diag_send_budgeted(port, head, deadline) {
        return DiagDump { head_sent: false, frames_sent: 0 };
    }
    DiagDump { head_sent: true, frames_sent: app_tail_send(port, id, tail, tail_len, deadline) }
}

// ---- 稳态诊断转发（2026-11-30 字体图标线：生产形下「文字退回点阵」的观测面） ----

/// 稳态转发的标记：`console=false` 的应用在稳态打的输出只进尾环、不进串口（失败时才
/// 转储）。含下面任一串的行例外——整行一到就带 `app <ID>: ` 前缀非阻塞转给串口。前两
/// 个是「屏上看得见、日志里看不见」的退化（文字退回点阵、字库装不上）：生产形的门要
/// 有东西可断。第三个是正向标记——门据此断言每个图形应用都装上了字库，而不是只断言
/// 没出事。
pub const STEADY_DIAG_MARKERS: [&[u8]; 3] = [b"text bitmap fallback", b"vector font bad", b"vector font ok"];

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.len() >= needle.len() && hay.windows(needle.len()).any(|w| w == needle)
}

/// 稳态诊断行组装器（每个应用一份，见 [`STEADY_DIAG_MARKERS`]）。只攒当前一行（至多
/// [`APP_TAIL_LINE_MAX`] 字节，超长的整行丢弃）；带标记的整行非阻塞试发一帧（恒在
/// [`APP_TAIL_FRAME_SZ`] 之内）。**不等通道**——应用还在写、svcmgr 还在服务：通道满时
/// 这一行进待发位（只有一个：又来一条带标记的行时旧的丢、留新的——应用只在计数变化时
/// 再打，新的那行读数更新；不带标记的行碰不到待发位）。待发位靠 [`SteadyDiag::flush`]
/// 补发：每帧输出之前补一次，bin 侧每一轮探活也补一次（应用启动时打一行「字库装上
/// 了」之后可能再也不写，不能等它的下一段输出来触发），并把串口通道的可写信号挂进
/// 主循环的并等集——通道一有空位就醒。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SteadyDiag {
    /// 在攒的半行。
    line: [u8; APP_TAIL_LINE_MAX],
    len: usize,
    /// 在攒的这一行带标记：收尾后要发。
    marked: bool,
    /// 在攒的这一行过长：丢弃到收尾为止。
    over: bool,
    /// 待发位：等通道的那一条带标记的行（`pend_len` = 0 = 空）。
    pend: [u8; APP_TAIL_LINE_MAX],
    pend_len: usize,
    /// 丢掉的带标记行数（待发位被新的带标记行顶掉、通道拒收）。
    pub dropped: u32,
}

impl SteadyDiag {
    pub const fn new() -> Self {
        Self {
            line: [0; APP_TAIL_LINE_MAX],
            len: 0,
            marked: false,
            over: false,
            pend: [0; APP_TAIL_LINE_MAX],
            pend_len: 0,
            dropped: 0,
        }
    }

    /// 待发位里有行（bin 侧据此把串口通道的可写信号挂进并等集）。
    pub const fn pending(&self) -> bool {
        self.pend_len != 0
    }

    /// 补发待发位里的那一行，不等通道：发出 = true；通道还满 = 留着，false；通道拒收 =
    /// 丢（计一笔），false。待发位空时什么都不做。
    pub fn flush(&mut self, id: &[u8], port: &mut impl DiagPort) -> bool {
        if self.pend_len == 0 {
            return false;
        }
        match send_line(id, &self.pend[..self.pend_len], port) {
            DiagSend::Sent => {
                self.pend_len = 0;
                true
            }
            DiagSend::Busy => false,
            DiagSend::Rejected => {
                self.pend_len = 0;
                self.dropped += 1;
                false
            }
        }
    }

    /// 喂一帧应用输出（`id` 进 `app <ID>: ` 前缀）。先补发待发位里的那一行。
    /// 返回这一次发出的行数（补发的那一行，加这一帧里收尾的带标记行）。
    pub fn push(&mut self, id: &[u8], data: &[u8], port: &mut impl DiagPort) -> usize {
        self.push_with_storage(id, data, port, false)
    }

    /// Only the debug boot reports storage counts, isolation and presentation.
    /// Never relay individual contact names, peers or message bodies.
    pub fn push_with_storage(
        &mut self, id: &[u8], data: &[u8], port: &mut impl DiagPort, debug: bool,
    ) -> usize {
        let mut sent = usize::from(self.flush(id, port));
        for &b in data {
            if b == b'\n' {
                if self.marked || (debug && self.line[..self.len].ends_with(b" [appdata]")) {
                    sent += usize::from(self.emit(id, port));
                }
                self.reset();
            } else if b == b'\r' {
                // 行尾的回车不存。
            } else if self.over {
                // 过长的行：丢弃到收尾。
            } else {
                self.append(b);
            }
        }
        sent
    }

    fn append(&mut self, b: u8) {
        if self.len == APP_TAIL_LINE_MAX {
            self.over = true;
            self.len = 0;
            self.marked = false;
            return;
        }
        self.line[self.len] = b;
        self.len += 1;
        if !self.marked && STEADY_DIAG_MARKERS.iter().any(|m| contains(&self.line[..self.len], m)) {
            self.marked = true;
        }
    }

    fn reset(&mut self) {
        self.len = 0;
        self.marked = false;
        self.over = false;
    }

    /// 一行攒完、带标记：非阻塞试发。通道满 → 进待发位（位里已有的那条丢，计一笔）；
    /// 通道拒收 → 丢，计一笔。返回是否发出。
    fn emit(&mut self, id: &[u8], port: &mut impl DiagPort) -> bool {
        match send_line(id, &self.line[..self.len], port) {
            DiagSend::Sent => true,
            DiagSend::Busy => {
                self.dropped += u32::from(self.pend_len != 0);
                self.pend[..self.len].copy_from_slice(&self.line[..self.len]);
                self.pend_len = self.len;
                false
            }
            DiagSend::Rejected => {
                self.dropped += 1;
                false
            }
        }
    }
}

/// 一行带 `app <ID>: ` 前缀发给串口：不可打印的字节换成句点（与失败转储同一口径）。
/// 按行帽写入不会越界；万一行超帽（调用方的不变量破了）只写前半段、不索引越界——
/// 诊断路上不许自陷。
fn send_line(id: &[u8], line: &[u8], port: &mut impl DiagPort) -> DiagSend {
    let mut out = [0u8; APP_TAIL_FRAME_SZ];
    let mut n = app_line_prefix(&mut out, 0, id).min(out.len() - 1);
    for &c in line {
        if n + 2 > out.len() {
            break;
        }
        out[n] = if (0x20..0x7F).contains(&c) { c } else { b'.' };
        n += 1;
    }
    out[n] = b'\n';
    port.try_send(&out[..n + 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 把尾部所有帧按序拼起来（测试侧的「整段输出」——与旧 app_tail_format 的
    /// 产出逐字节同形）；顺带断言每帧都在上限内、帧数不超行帽。
    fn all_frames(tail: &[u8; APP_TAIL_SZ], tail_len: usize, id: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = [0u8; APP_TAIL_FRAME_SZ];
        let mut li = 0;
        loop {
            let n = app_tail_frame(tail, tail_len, id, li, APP_TAIL_LINES, APP_TAIL_LINE_MAX, &mut buf);
            assert!(n <= APP_TAIL_FRAME_SZ && n <= CHAN_FRAME_MAX, "单帧超上限：{}", n);
            if n == 0 {
                return out;
            }
            out.extend_from_slice(&buf[..n]);
            li += 1;
            assert!(li <= APP_TAIL_LINES, "帧数超过行帽");
        }
    }

    fn tail_of(data: &[u8]) -> ([u8; APP_TAIL_SZ], usize) {
        let mut t = [0u8; APP_TAIL_SZ];
        let mut n = 0;
        app_tail_push(&mut t, &mut n, data);
        (t, n)
    }

    /// SX-3 的形：应用退出前打四行各 120 字节（远超行帽）。旧形一帧
    /// 4 × (13 + 96 + 1) = 440 字节超上限；现行四帧、每帧恰 110 字节
    /// （前缀 13 + 96 列 + 换行），都在通道上限内，内容是各行前 96 列。
    #[test]
    fn sx3_four_long_lines_go_out_as_four_frames_under_limit() {
        let mut data = Vec::new();
        for i in 0..4 {
            let line = format!("DIAG-SX3 line {} {}\n", i, "x".repeat(103));
            assert_eq!(line.len(), 120, "诊断行须 120 字节");
            data.extend_from_slice(line.as_bytes());
        }
        let (tail, len) = tail_of(&data);
        assert_eq!(len, 480);
        let mut buf = [0u8; APP_TAIL_FRAME_SZ];
        for li in 0..4 {
            let want = format!("app BROWSER: DIAG-SX3 line {} {}\n", li, "x".repeat(80));
            assert_eq!(want.len(), 110);
            let n = app_tail_frame(&tail, len, b"BROWSER", li, APP_TAIL_LINES, APP_TAIL_LINE_MAX, &mut buf);
            assert_eq!(n, 110, "第 {} 帧", li);
            assert!(n <= CHAN_FRAME_MAX);
            assert_eq!(&buf[..n], want.as_bytes());
        }
        assert_eq!(app_tail_frame(&tail, len, b"BROWSER", 4, APP_TAIL_LINES, APP_TAIL_LINE_MAX, &mut buf), 0, "第五帧没有");
    }

    /// 单帧恒不超上限，且帧长与 id 长度无关地钉死在 APP_TAIL_FRAME_SZ 之内：
    /// 最长 id（24 字节）加最长行（96 列）恰满窗。
    #[test]
    fn frame_bound_holds_for_longest_id_and_line() {
        let (tail, len) = tail_of(&vec![b'y'; 300]);
        let long_id = [b'I'; 40];
        let mut buf = [0u8; APP_TAIL_FRAME_SZ];
        let n = app_tail_frame(&tail, len, &long_id, 0, APP_TAIL_LINES, APP_TAIL_LINE_MAX, &mut buf);
        assert_eq!(n, APP_TAIL_FRAME_SZ);
        assert!(n <= CHAN_FRAME_MAX);
        assert_eq!(&buf[..4 + 24 + 2], b"app IIIIIIIIIIIIIIIIIIIIIIII: ");
        assert_eq!(&buf[4 + 24 + 2..n - 1], &[b'y'; 96][..]);
        assert_eq!(buf[n - 1], b'\n');
    }

    /// 拼起来的整段与行序：时序输出、末尾四行、空行不占帧。
    #[test]
    fn frames_in_order_last_four_lines_empty_dropped() {
        let (tail, len) = tail_of(b"one\ntwo\n\nthree\nfour\nfive\nsix\n");
        let all = all_frames(&tail, len, b"CAM");
        assert_eq!(all, b"app CAM: three\napp CAM: four\napp CAM: five\napp CAM: six\n".to_vec());
    }

    /// 窗口里夹着空行时空行不占帧号（补刀轮复核的存活突变体 A13）：末四行
    /// 按全部行数取 = [bbb, 空, ccc, ddd]，空行计入窗口再被丢——三帧恰是
    /// bbb、ccc、ddd，前行不重复、末行不丢；空行占帧号的形会在这里错位。
    #[test]
    fn empty_line_inside_window_does_not_consume_a_frame_index() {
        let (tail, len) = tail_of(b"aaa\n\nbbb\n\nccc\nddd");
        let all = all_frames(&tail, len, b"X");
        assert_eq!(all, b"app X: bbb\napp X: ccc\napp X: ddd\n".to_vec());
        let mut buf = [0u8; APP_TAIL_FRAME_SZ];
        for (li, want) in [b"app X: bbb\n".as_slice(), b"app X: ccc\n", b"app X: ddd\n"].iter().enumerate() {
            let n = app_tail_frame(&tail, len, b"X", li, APP_TAIL_LINES, APP_TAIL_LINE_MAX, &mut buf);
            assert_eq!(&buf[..n], *want, "第 {} 帧", li);
        }
        assert_eq!(app_tail_frame(&tail, len, b"X", 3, APP_TAIL_LINES, APP_TAIL_LINE_MAX, &mut buf), 0, "第四帧没有");
        // 窗首与窗尾都是空行：[空, ccc, ddd, 空] → 两帧；连续两个空行同理。
        let (tail, len) = tail_of(b"aaa\nbbb\n\nccc\nddd\n\n");
        assert_eq!(all_frames(&tail, len, b"X"), b"app X: ccc\napp X: ddd\n".to_vec());
    }

    /// 末行无换行也算一行（崩溃前的最后一行常无换行）；行尾 '\r' 剥掉；
    /// 不可打印字节（含 ESC、DEL、NUL）换成 '.'。
    #[test]
    fn last_line_without_newline_counts_and_bytes_sanitized() {
        let (tail, len) = tail_of(b"alpha\r\nbeta\x1b[31m\x7f\x00\nomega");
        let all = all_frames(&tail, len, b"T");
        assert_eq!(all, b"app T: alpha\napp T: beta.[31m..\napp T: omega\n".to_vec());
    }

    /// 环形回绕：缓冲写满后继续写，只留最后 APP_TAIL_SZ 字节；窗口取回绕
    /// 之后时序上的末四行。
    #[test]
    fn ring_wrap_keeps_last_four_lines_in_time_order() {
        let mut data = Vec::new();
        for i in 0..40 {
            data.extend_from_slice(format!("row {:02} {}\n", i, "z".repeat(9)).as_bytes());
        }
        let (tail, len) = tail_of(&data);
        assert!(len > APP_TAIL_SZ, "已回绕");
        let all = all_frames(&tail, len, b"X");
        let text = String::from_utf8(all).unwrap();
        let rows: Vec<&str> = text
            .lines()
            .map(|l| l.strip_prefix("app X: ").unwrap().strip_suffix(" zzzzzzzzz").unwrap())
            .collect();
        assert_eq!(rows, vec!["row 36", "row 37", "row 38", "row 39"]);
    }

    /// 回绕点上的半行（最旧）在窗口内时照收：三行各 200 字节写进 512 字节
    /// 缓冲，缓冲起点落在第一行中间，窗口 = 半行 + 后两行。
    #[test]
    fn half_line_at_ring_start_is_kept_when_in_window() {
        let mut data = Vec::new();
        for i in 0..3 {
            let line = format!("{:03} {}", i, "q".repeat(196));
            assert_eq!(line.len(), 200);
            data.extend_from_slice(line.as_bytes());
            data.push(b'\n');
        }
        let (tail, len) = tail_of(&data);
        assert_eq!(len, 603);
        let all = all_frames(&tail, len, b"H");
        let text = String::from_utf8(all).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        // 半行：第一行从第 91 字节起（603 - 512 = 91），剩 109 个字节 + 换行 → 截到 96 列。
        assert!(lines[0].starts_with("app H: ") && lines[0][7..].chars().all(|c| c == 'q'));
        assert_eq!(lines[0].len(), 7 + 96);
        assert!(lines[1].starts_with("app H: 001 "));
        assert!(lines[2].starts_with("app H: 002 "));
    }

    /// 空尾部零帧；只有换行的尾部零帧。
    #[test]
    fn empty_tail_yields_no_frame() {
        let mut buf = [0u8; APP_TAIL_FRAME_SZ];
        let t = [0u8; APP_TAIL_SZ];
        assert_eq!(app_tail_frame(&t, 0, b"A", 0, APP_TAIL_LINES, APP_TAIL_LINE_MAX, &mut buf), 0);
        let (tail, len) = tail_of(b"\n\n\n");
        assert_eq!(app_tail_frame(&tail, len, b"A", 0, APP_TAIL_LINES, APP_TAIL_LINE_MAX, &mut buf), 0);
    }

    /// 前缀与十进制：id 截到 24、十进制满 20 位。
    #[test]
    fn prefix_and_decimal_helpers() {
        let mut out = [0u8; 64];
        let mut n = app_line_prefix(&mut out, 0, b"TERMINAL");
        n = app_dec(&mut out, n, 70);
        out[n] = b'\n';
        assert_eq!(&out[..n + 1], b"app TERMINAL: 70\n");
        let n = app_line_prefix(&mut out, 0, &[b'a'; 30]);
        assert_eq!(n, 4 + 24 + 2);
        let n = app_dec(&mut out, 0, u64::MAX);
        assert_eq!(&out[..n], b"18446744073709551615");
    }

    // ---- 一次转储共用一份等待预算（补刀轮复核 P2）----

    const T0: u64 = 7_000_000_000;
    const BUDGET: u64 = 10_000_000_000;

    /// 假 console：容量 1——发出一帧后要过 `drain_ns` 才腾出位，起点起就忙着
    /// 到 `busy_until`；`drain_ns` 取 `u64::MAX` = 永不排空（卡死）。记下每帧、
    /// 每次等待（起、帽）与试发次数。`forbid_wait` 置位后 `wait_writable` 一被调
    /// 就 panic：给「拒收之后不许等」那条用例用——端口有空位时 `wait_writable`
    /// 返回 true 却不推进时钟（真端口本就可写时也是立即返回），把拒收当成忙的
    /// 回归会让 `diag_send_budgeted` 无限循环，而 `cargo test` 没有缺省超时，回归
    /// 成了挂死而不是红。
    struct FakeConsole {
        now: u64,
        drain_ns: u64,
        free_at: u64,
        reject: bool,
        forbid_wait: bool,
        sent: Vec<Vec<u8>>,
        waits: Vec<(u64, u64)>,
        tries: usize,
    }

    impl FakeConsole {
        fn new(now: u64, drain_ns: u64, busy_until: u64) -> Self {
            Self {
                now,
                drain_ns,
                free_at: busy_until,
                reject: false,
                forbid_wait: false,
                sent: Vec::new(),
                waits: Vec::new(),
                tries: 0,
            }
        }
        fn elapsed(&self) -> u64 {
            self.now - T0
        }
    }

    impl DiagPort for FakeConsole {
        fn try_send(&mut self, frame: &[u8]) -> DiagSend {
            self.tries += 1;
            if self.reject {
                return DiagSend::Rejected;
            }
            if self.now < self.free_at {
                return DiagSend::Busy;
            }
            self.sent.push(frame.to_vec());
            self.free_at = self.now.saturating_add(self.drain_ns);
            DiagSend::Sent
        }
        fn now_ns(&mut self) -> u64 {
            self.now
        }
        fn wait_writable(&mut self, deadline: u64) -> bool {
            assert!(!self.forbid_wait, "拒收之后不许等 WRITABLE——把拒收当成忙的回归形");
            self.waits.push((self.now, deadline));
            if self.free_at <= deadline {
                self.now = self.free_at;
                true
            } else {
                self.now = deadline;
                false
            }
        }
    }

    fn four_line_tail() -> ([u8; APP_TAIL_SZ], usize) {
        tail_of(b"l0\nl1\nl2\nl3\n")
    }

    /// console 卡死：一次失败转储（头部行 + 四帧尾部 = 五次发送）的总等待恰
    /// 一份预算——只有头部行等了一次，预算用完后不再试余帧。旧形每帧各等
    /// 一份 = 5 × 预算。
    #[test]
    fn stuck_console_one_dump_waits_at_most_one_budget() {
        let (tail, len) = four_line_tail();
        let mut c = FakeConsole::new(T0, u64::MAX, u64::MAX);
        let d = diag_exit_send(&mut c, b"BROWSER", 70, &tail, len, BUDGET);
        assert_eq!(d, DiagDump { head_sent: false, frames_sent: 0 }, "一帧都没发出");
        assert_eq!(c.elapsed(), BUDGET, "总等待恰一份预算");
        assert_eq!(c.waits, vec![(T0, T0 + BUDGET)], "只有头部行等了一次");
        assert_eq!(c.tries, 1, "头部行丢了就不再试尾部");
        assert!(c.sent.is_empty());
        // no win 形同款。
        let mut c = FakeConsole::new(T0, u64::MAX, u64::MAX);
        let d = diag_nowin_send(&mut c, b"BROWSER", 10, &tail, len, BUDGET);
        assert_eq!(d, DiagDump { head_sent: false, frames_sent: 0 });
        assert_eq!((c.elapsed(), c.waits.len(), c.tries), (BUDGET, 1, 1));
    }

    /// console 慢（每 4 秒腾一格、起点就忙着）：头部行与尾部帧共用同一到期
    /// 时刻，预算在第三帧等到点就用完——只发出头部与第一帧，总等待仍是
    /// 一份预算。每帧各算一份的形会把第二、三帧也等到（总 14 秒）。
    #[test]
    fn slow_console_shares_one_deadline_across_head_and_frames() {
        let (tail, len) = four_line_tail();
        let mut c = FakeConsole::new(T0, 4_000_000_000, T0 + 4_000_000_000);
        let d = diag_exit_send(&mut c, b"BROWSER", 70, &tail, len, BUDGET);
        assert_eq!(d, DiagDump { head_sent: true, frames_sent: 1 });
        assert_eq!(c.elapsed(), BUDGET, "总等待恰一份预算");
        assert_eq!(c.sent, vec![b"app BROWSER: exit 70\n".to_vec(), b"app BROWSER: l0\n".to_vec()]);
        assert_eq!(
            c.waits,
            vec![(T0, T0 + BUDGET), (T0 + 4_000_000_000, T0 + BUDGET), (T0 + 8_000_000_000, T0 + BUDGET)],
            "三次等待同一个到期时刻"
        );
        assert_eq!(c.tries, 5, "头部行两次（满、发出）、第一帧两次（满、发出）、第二帧一次（满即丢）；之后的帧不再试");
    }

    /// console 正常（每秒腾一格）：头部与四帧全部按序发出，预算用不完。
    #[test]
    fn healthy_console_sends_head_and_all_frames_in_order() {
        let (tail, len) = four_line_tail();
        let mut c = FakeConsole::new(T0, 1_000_000_000, T0);
        let d = diag_exit_send(&mut c, b"T", -16, &tail, len, BUDGET);
        assert_eq!(d, DiagDump { head_sent: true, frames_sent: 4 });
        assert_eq!(
            c.sent,
            vec![
                b"app T: exit -16\n".to_vec(),
                b"app T: l0\n".to_vec(),
                b"app T: l1\n".to_vec(),
                b"app T: l2\n".to_vec(),
                b"app T: l3\n".to_vec()
            ]
        );
        assert_eq!(c.elapsed(), 4_000_000_000, "四帧各等一格");
        assert!(c.waits.iter().all(|(_, dl)| *dl == T0 + BUDGET), "帽都是整次的那一个");
        // no win 形的头部行。
        let mut c = FakeConsole::new(T0, 0, T0);
        let d = diag_nowin_send(&mut c, b"FILES", 10, &tail, len, BUDGET);
        assert_eq!(d, DiagDump { head_sent: true, frames_sent: 4 });
        assert_eq!(c.sent[0], b"app FILES: no win 10s\n".to_vec());
    }

    /// 通道拒收（非 BUSY 错）：丢头部行、不等、不再试尾部。假端口置 `forbid_wait`：
    /// 这条用例里 `wait_writable` 一被调就 panic——端口有空位时它返回 true 却不推进
    /// 时钟，把拒收当成忙的回归（`Rejected` 分支落到等待）会在这里无限循环，回归
    /// 要红、不要挂死。
    #[test]
    fn rejected_head_drops_without_waiting() {
        let (tail, len) = four_line_tail();
        let mut c = FakeConsole::new(T0, 0, T0);
        c.reject = true;
        c.forbid_wait = true;
        let d = diag_exit_send(&mut c, b"B", 1, &tail, len, BUDGET);
        assert_eq!(d, DiagDump { head_sent: false, frames_sent: 0 });
        assert_eq!((c.elapsed(), c.waits.len(), c.tries), (0, 0, 1));
    }

    /// 帧长守卫与预算用完不再等：超上限或空的帧根本不发；已经不早于到期
    /// 时刻时满帧直接丢、不进等待。
    #[test]
    fn budgeted_send_guards_length_and_skips_wait_once_budget_spent() {
        let mut c = FakeConsole::new(T0, u64::MAX, u64::MAX);
        assert!(!diag_send_budgeted(&mut c, &vec![b'x'; CHAN_FRAME_MAX + 1], T0 + BUDGET));
        assert!(!diag_send_budgeted(&mut c, b"", T0 + BUDGET));
        assert_eq!(c.tries, 0, "超上限或空的帧不试发");
        // 恰在到期时刻上：满帧直接丢，不进等待。
        c.now = T0 + BUDGET;
        assert!(!diag_send_budgeted(&mut c, b"app X: l0\n", T0 + BUDGET));
        assert_eq!((c.tries, c.waits.len()), (1, 0));
        // 到期前一刻还满：等到点即丢，不再循环。
        c.now = T0 + BUDGET - 1;
        assert!(!diag_send_budgeted(&mut c, b"app X: l0\n", T0 + BUDGET));
        assert_eq!(c.waits, vec![(T0 + BUDGET - 1, T0 + BUDGET)]);
        assert_eq!(c.now, T0 + BUDGET);
    }

    // —— 稳态诊断转发 ——

    /// 只记发出的帧；`busy`、`reject` 由测试拨动。稳态转发不许等 WRITABLE。
    struct SteadyPort {
        sent: Vec<Vec<u8>>,
        busy: bool,
        reject: bool,
    }

    impl SteadyPort {
        fn new() -> Self {
            Self { sent: Vec::new(), busy: false, reject: false }
        }
    }

    impl DiagPort for SteadyPort {
        fn try_send(&mut self, frame: &[u8]) -> DiagSend {
            if self.reject {
                return DiagSend::Rejected;
            }
            if self.busy {
                return DiagSend::Busy;
            }
            self.sent.push(frame.to_vec());
            DiagSend::Sent
        }
        fn now_ns(&mut self) -> u64 {
            0
        }
        fn wait_writable(&mut self, _deadline: u64) -> bool {
            panic!("稳态转发不许等 WRITABLE——应用还在写、svcmgr 还在服务")
        }
    }

    const OK_LINE: &[u8] = b"app SETTINGS: settings: vector font ok bytes=1668756\n";
    const FB_LINE: &[u8] = b"app SETTINGS: settings: text bitmap fallback n=3\n";

    #[test]
    fn storage_summary_is_debug_only_and_preserves_frame_boundaries() {
        let mut d = SteadyDiag::new();
        let mut p = SteadyPort::new();
        let line = b"contacts: records n=3 [appdata]\n";
        assert_eq!(d.push_with_storage(b"CONTACTS", line, &mut p, false), 0);
        assert_eq!(d.push_with_storage(b"CONTACTS", b"contacts: record 1 name=private\n", &mut p, true), 0);
        assert_eq!(d.push_with_storage(b"CONTACTS", &line[..26], &mut p, true), 0);
        assert_eq!(d.push_with_storage(b"CONTACTS", &line[26..], &mut p, true), 1);
        assert_eq!(p.sent, vec![b"app CONTACTS: contacts: records n=3 [appdata]\n".to_vec()]);
    }

    /// 带标记的行（字库装上、文字退回点阵）各转一帧，带 `app <ID>: ` 前缀；其余的输出不转。
    #[test]
    fn steady_diag_forwards_marked_lines_with_the_app_prefix() {
        let mut d = SteadyDiag::new();
        let mut p = SteadyPort::new();
        let n = d.push(
            b"SETTINGS",
            b"settings: window wid=6 eff=1080x1668+0+117\nsettings: vector font ok bytes=1668756\nmore chatter\nsettings: text bitmap fallback n=3\n",
            &mut p,
        );
        assert_eq!(n, 2);
        assert_eq!(p.sent, vec![OK_LINE.to_vec(), FB_LINE.to_vec()]);
        // 通道满、拒收都没碰上：不丢。
        assert_eq!(d.dropped, 0);
    }

    /// 不带标记的输出一行也不转（尾环照收——那是另一条路）。
    #[test]
    fn steady_diag_ignores_unmarked_output() {
        let mut d = SteadyDiag::new();
        let mut p = SteadyPort::new();
        assert_eq!(d.push(b"FILES", b"files: window wid=9\nopen /a/b\ntext bitmap fallbac\nvector fo nt ok\n", &mut p), 0);
        assert!(p.sent.is_empty());
    }

    /// 一行跨几帧到、标记正跨在接缝上，照样认出来，收到换行才发，而且只发一次。
    #[test]
    fn steady_diag_joins_lines_split_across_frames() {
        let mut d = SteadyDiag::new();
        let mut p = SteadyPort::new();
        assert_eq!(d.push(b"SETTINGS", b"settings: text bitmap fa", &mut p), 0);
        assert_eq!(d.push(b"SETTINGS", b"ll", &mut p), 0);
        assert_eq!(d.push(b"SETTINGS", b"back n=7", &mut p), 0);
        assert!(p.sent.is_empty(), "nothing goes out before the newline");
        assert_eq!(d.push(b"SETTINGS", b"\nsettings: vector fo", &mut p), 1);
        assert_eq!(p.sent, vec![b"app SETTINGS: settings: text bitmap fallback n=7\n".to_vec()]);
        assert_eq!(d.push(b"SETTINGS", b"nt bad\n", &mut p), 1);
        assert_eq!(p.sent[1], b"app SETTINGS: settings: vector font bad\n");
    }

    /// 行长帽：恰好 96 字节的带标记行照发（帧长 = 上限之内）；97 字节的整行丢弃，之后
    /// 的行照常。
    #[test]
    fn steady_diag_caps_the_line_length() {
        let mut d = SteadyDiag::new();
        let mut p = SteadyPort::new();
        let mut exact = Vec::new();
        exact.extend_from_slice(b"settings: vector font ok ");
        exact.extend(std::iter::repeat(b'x').take(APP_TAIL_LINE_MAX - 25));
        assert_eq!(exact.len(), APP_TAIL_LINE_MAX);
        let mut data = exact.clone();
        data.push(b'\n');
        assert_eq!(d.push(b"SETTINGS", &data, &mut p), 1);
        let frame = p.sent.pop().unwrap();
        assert_eq!(frame.len(), 4 + 8 + 2 + APP_TAIL_LINE_MAX + 1);
        assert!(frame.len() <= APP_TAIL_FRAME_SZ && frame.len() <= CHAN_FRAME_MAX);

        let mut long = exact.clone();
        long.push(b'y');
        long.push(b'\n');
        assert_eq!(d.push(b"SETTINGS", &long, &mut p), 0, "a 97-byte line is dropped even though it carries a marker");
        assert!(p.sent.is_empty());
        // 过长的行整行丢弃到收尾：第九十七个字节之后的那一截带着标记，也不是一行（突变台的「过长不丢」抓出来的盲区）。
        let mut long_tail = vec![b'x'; APP_TAIL_LINE_MAX];
        long_tail.extend_from_slice(b" vector font bad\n");
        assert_eq!(d.push(b"SETTINGS", &long_tail, &mut p), 0, "the tail of an over-long line is not a line of its own");
        assert!(p.sent.is_empty());
        assert_eq!(d.push(b"SETTINGS", b"settings: text bitmap fallback n=3\n", &mut p), 1, "the long line's leftover must not poison the next one");
        assert_eq!(p.sent, vec![FB_LINE.to_vec()]);
    }

    /// 最长的 id（帽 24 字节，超出截断）配最长的行：帧长恰是 [`APP_TAIL_FRAME_SZ`]，
    /// 在通道上限内。
    #[test]
    fn steady_diag_frame_bound_holds_for_the_longest_id_and_line() {
        let mut d = SteadyDiag::new();
        let mut p = SteadyPort::new();
        let id = [b'I'; APP_TAIL_ID_MAX + 9];
        let mut line = b"vector font bad ".to_vec();
        line.extend(std::iter::repeat(b'z').take(APP_TAIL_LINE_MAX - 16));
        line.push(b'\n');
        assert_eq!(d.push(&id, &line, &mut p), 1);
        let frame = &p.sent[0];
        assert_eq!(frame.len(), APP_TAIL_FRAME_SZ);
        assert!(APP_TAIL_FRAME_SZ <= CHAN_FRAME_MAX);
        let mut want = [0u8; 4 + APP_TAIL_ID_MAX + 2];
        let n = app_line_prefix(&mut want, 0, &id);
        assert_eq!(n, want.len());
        assert_eq!(&frame[..n], &want);
        assert_eq!(want[4], b'I');
    }

    /// 通道满：这一行进待发位；之后的不带标记的输出碰不到它（应用启动时打的「字库装上
    /// 了」常紧跟一行普通输出——普通输出把它顶掉，门就瞎了）；通道空了 [`SteadyDiag::flush`]
    /// 补发一次、只一次；整段时间不许等 WRITABLE。
    #[test]
    fn steady_diag_pending_line_survives_unmarked_output_and_goes_out_on_flush() {
        let mut d = SteadyDiag::new();
        let mut p = SteadyPort::new();
        assert!(!d.pending(), "nothing is pending on a fresh assembler");
        p.busy = true;
        assert_eq!(d.push(b"SETTINGS", b"settings: vector font ok bytes=1668756\n", &mut p), 0);
        assert!(p.sent.is_empty());
        assert!(d.pending());
        assert_eq!(d.push(b"SETTINGS", b"settings: window wid=6 eff=1080x1668+0+117\nfirst frame\n", &mut p), 0);
        assert!(d.pending(), "unmarked output must not displace the pending line");
        assert!(!d.flush(b"SETTINGS", &mut p), "still busy");
        assert!(d.pending(), "still busy: the line stays");
        assert_eq!(d.dropped, 0);
        p.busy = false;
        assert!(d.flush(b"SETTINGS", &mut p));
        assert!(!d.pending());
        assert!(!d.flush(b"SETTINGS", &mut p), "sent once");
        assert_eq!(p.sent, vec![OK_LINE.to_vec()]);
        // 之后的带标记行照常当场发。
        assert_eq!(d.push(b"SETTINGS", b"settings: text bitmap fallback n=5\n", &mut p), 1);
        assert_eq!(p.sent[1], b"app SETTINGS: settings: text bitmap fallback n=5\n");
    }

    /// 待发位里的那一行补发时通道拒收：丢（计一笔）、待发位清空。
    #[test]
    fn steady_diag_flush_drops_on_rejection() {
        let mut d = SteadyDiag::new();
        let mut p = SteadyPort::new();
        p.busy = true;
        assert_eq!(d.push(b"SETTINGS", b"settings: vector font ok\n", &mut p), 0);
        assert!(d.pending());
        p.busy = false;
        p.reject = true;
        assert!(!d.flush(b"SETTINGS", &mut p));
        assert!(!d.pending());
        assert_eq!(d.dropped, 1);
        assert!(p.sent.is_empty());
    }

    /// 一帧开头先补发待发位的那一行，帧里又收尾两条带标记的行：发出三行，计数也是三。
    #[test]
    fn steady_diag_counts_the_flushed_line_and_the_new_ones() {
        let mut d = SteadyDiag::new();
        let mut p = SteadyPort::new();
        p.busy = true;
        assert_eq!(d.push(b"SETTINGS", b"settings: vector font bad\n", &mut p), 0);
        p.busy = false;
        assert_eq!(
            d.push(
                b"SETTINGS",
                b"settings: vector font ok bytes=1668756\nsettings: text bitmap fallback n=1\n",
                &mut p
            ),
            3
        );
        assert_eq!(
            p.sent,
            vec![
                b"app SETTINGS: settings: vector font bad\n".to_vec(),
                OK_LINE.to_vec(),
                b"app SETTINGS: settings: text bitmap fallback n=1\n".to_vec(),
            ]
        );
        assert_eq!(d.dropped, 0);
    }

    /// 通道一直满、带标记的行又来了一条：旧的丢、留新的（新的读数更新）；通道空了补发新的。
    #[test]
    fn steady_diag_keeps_the_newest_line_while_the_console_stays_busy() {
        let mut d = SteadyDiag::new();
        let mut p = SteadyPort::new();
        p.busy = true;
        assert_eq!(d.push(b"SETTINGS", b"settings: text bitmap fallback n=1\nsettings: text bitmap fallback n=2\n", &mut p), 0);
        assert_eq!(d.dropped, 1);
        p.busy = false;
        assert_eq!(d.push(b"SETTINGS", b"", &mut p), 1);
        assert_eq!(p.sent, vec![b"app SETTINGS: settings: text bitmap fallback n=2\n".to_vec()]);
        assert_eq!(d.push(b"SETTINGS", b"", &mut p), 0, "sent once");
        assert_eq!(p.sent.len(), 1);
    }

    /// 通道拒收（参数错、柄已关一类）：这一行丢，计一笔；不重试、不等待。
    #[test]
    fn steady_diag_drops_on_rejection() {
        let mut d = SteadyDiag::new();
        let mut p = SteadyPort::new();
        p.reject = true;
        assert_eq!(d.push(b"SETTINGS", b"settings: vector font bad\n", &mut p), 0);
        assert_eq!(d.dropped, 1);
        p.reject = false;
        assert_eq!(d.push(b"SETTINGS", b"", &mut p), 0);
        assert!(p.sent.is_empty());
    }

    /// 行尾的回车不存；不可打印的字节换成句点（与失败转储同一口径）。
    #[test]
    fn steady_diag_strips_cr_and_sanitizes_unprintables() {
        let mut d = SteadyDiag::new();
        let mut p = SteadyPort::new();
        assert_eq!(d.push(b"SETTINGS", b"settings: vector font ok\r\n", &mut p), 1);
        assert_eq!(p.sent, vec![b"app SETTINGS: settings: vector font ok\n".to_vec()]);
        assert_eq!(d.push(b"SETTINGS", b"settings: vector font bad \x1b[0m\n", &mut p), 1);
        assert_eq!(p.sent[1], b"app SETTINGS: settings: vector font bad .[0m\n");
    }
}
