//! berry-term —— GUI 终端应用（TERMINAL；GUI 终端首件）。
//!
//! **架构（统一 SDK 开箱会话）**：建窗、系统共享矢量字库（默认 `FontFamily::Mono` 等宽——
//! ASCII / 制表符 / 块元素严格等宽，汉字等缺字自动回落系统主字库）、符号包、安全区与样式
//! 同步、字形存储区、整帧/行带清底栅格化、SUBMIT / RELEASE 与帧率投票全部由
//! [`UiSession`] 承载；本文件只保留**终端显示核**与**子 bsh 监督**两件事。
//!
//! **使命**：黑底终端页 + 持久子 bsh 的**哑终端**宿主。显示单源 = 子 bsh 回显字节，
//! 用户键盘任意字节经 GUI 输入面抵达后一视同仁透传子 stdin 通道；子 stdout 私有对端
//! 回流经 berry-termio `TermCore` 回显字节解释器（`\n` 切行、`\b` 删尾、`\r` 丢弃、
//! `ESC[2J` 清屏等）进行环（容量按内容带的高算），滚动 = 行环推进 + 变化行 set_text 重排。
//! 每键一往返的通道延迟诚实文档化（本机异步消息，子输出即醒即收）。
//!
//! **终端四件**：
//! 1. 渲染：页 = Pad（四向边距：大档 32、紧凑档 16）→ Col（顶起左起）→ 可见行数个
//!    Text 节点（每行 ≤ `LINE_MAX` = 64B）。**行数按内容带的高算**；视图行自视口顶起排，
//!    输入行 = 尾段末块 + 自绘光标 `_`，紧跟最后一行历史、满环后停在末行。滚动 = 变化行
//!    set_text；**文字变了的行带先清底再重画**（`berry-termio` `FramePlan` 纯面定范围，
//!    经 [`FramePass::ClearBand`] 交给 SDK 行带清底）——行是透明底 Text，Load 不清底的
//!    增量帧会把旧行形留在新行形下面。**软换行**：完成行超 64B 按 64B 切多物理行入环；
//!    尾段缓冲 `TAIL_MAX=320` 全容 prompt + bsh 行帽，输入行不再截 64B。
//! 2. 尾段字节解释器（T2/T3 纯面 = berry-termio `TermCore`）：本文件只持 drawn 渲染副本
//!    与通道/进程 IO 胶水；键路背压状态机在 berry-termio `triage` 纯面。
//! 3. 持久子 bsh + 自动 respawn：首帧呈现后 spawn 一次（`--no-selftest`）；boot 拉子失败 =
//!    `bsh spawn failed: <原因>` 行进终端 + Dead 态自动 respawn，**不退出**。stdin =
//!    `stdin_handle` 通道端直传；stdout = 私有对端；stack_pages=16；extra_gifts = rootfs/fs
//!    双 dup（`proc::dup_child_fs_gifts`）。**键路满队非死信号**：`EBUSY` 转本地保序 FIFO
//!    （triage `Backlog`——`KEYPEND_CAP=256B`，溢出丢新键计数）；子腾位即醒续发。子退出四
//!    入口全收敛收口漏斗单路：排空 out_s 残留 → 行环加 `bsh exited` 行 + pending 键陪葬
//!    计数 → 无条件 `terminate(130)` → reap → **Dead 态 2s 冷却后自动 respawn**（存活 <2s
//!    即死记一击，**三击熔断**，Enter 手动重启）。
//! 4. 窗口与输入：`UiSession::poll_window` 自动同步安全区 / 样式 / 收起露出；`pump_input`
//!    把指针帧推进界面库、键盘字节转交终端透传子 stdin。
//!
//! **输出面**：manifest console=false → stdout 走 svcmgr 私有对；诊断行一律经 [`diagln!`]
//! （整行拼进栈缓冲再一次写出）。首帧呈现回执打一行 `berry-term: first frame`；
//! 矢量字库安装由 SDK 打 `terminal: vector font ok bytes=<n>`（svcmgr 稳态转发给串口门禁）。
//!
//! **稳态等待**：`UiSession::wait_with` 在内部 WM / 输入 / 窗事件通道之外，把子 `out_s`
//! READABLE、`in_s` WRITABLE（背压臂）与 `hp` TERMINATED（死讯臂）并入同一轮等待；
//! 等 `FRAME_CALLBACK` 回执期间同样经 `poll_frame_done` + `wait_with` 交错收割键与子输出。

use berry_sdk::gui::session::{
    self, exit, now, AppConfig, BandRect, FramePass, FramePoll, Poll, UiSession, WaitArm,
    WaitSource, EXIT_FAIL, EXIT_WINDOW_GONE, RPC_CAP_NS,
};
use berry_sdk::gui::InputItem;
use berry_sdk::process as proc;
use berry_sdk::ui::{
    ColProps, Color, CrossAlign, FontFamily, FontSize, NodeId, PadProps, Props, ROLE_TEXT, TextBuf,
    TextEm, TextProps, TextStyle, UiError, UiMain, ViewKind, ViewSpec, FACE_MONO, MAX_TEXT_PX,
};
use berry_termio::triage::{Backlog, DeathEntry, DeathVerdict, Liveness, SendFeed};
use berry_termio::{FramePlan, TermCore, LINE_MAX, TERM_ROWS_MAX, TERM_ROWS_MIN};

/// IDLE 稳态等待帽（10s 周期兜底醒）。
const IDLE_CAP_NS: u64 = 10 * 1_000_000_000;

/// glyph scratch 容量（堆置）：按「每一可见行都写满 LINE_MAX 字」的上界开——
/// `(TERM_ROWS_MAX + 1) × LINE_MAX`。不足会让排不进的行整行空白。
const SCRATCH_GLYPHS: usize = (TERM_ROWS_MAX + 1) * LINE_MAX;

/// 终端整帧清屏底色（黑底）。
const CLEAR_BG: (u8, u8, u8) = (0x00, 0x00, 0x00);

/// 行环文本前景（近白微绿；对 CLEAR_BG 高对比）。
const ROW_FG: Color = Color { r: 0xD8, g: 0xE6, b: 0xDA };
/// 输入行前景（终端绿；与行环文本视觉分档）。
const INPUT_FG: Color = Color { r: 0x5E, g: 0xE8, b: 0x7A };
/// 自绘光标字符（下划线——经典终端形）。
const CURSOR: u8 = b'_';

/// 子 bsh 栈页数（musl std 大程序口径）。
const CHILD_STACK_PAGES: u64 = 16;
/// 子死自动 respawn 冷却（2s）。
const RESPAWN_COOLDOWN_NS: u64 = 2 * 1_000_000_000;
/// 子「存活 <2s 即死」判定窗（三击熔断的击数口径）。
const CHILD_MIN_LIFE_NS: u64 = 2 * 1_000_000_000;
/// 熔断击数（三击——停自动重启，Enter 手动恢复）。
const RESPAWN_BREAK_STRIKES: u32 = 3;

/// 诊断行内容帽（字节，不含换行）：svcmgr 在应用失败时把 stderr 末 4 行各加
/// `app TERMINAL: `（14 字节）前缀后**一次** `channel_send` 发出，通道上限 256 字节——
/// 4 × (14 + 45 + 1) = 240。本进程每一行诊断（含 panic）都钉在此帽内（超长截尾）。
const DIAG_CONTENT_MAX: usize = 45;
/// 诊断行上限（内容帽 + 换行；整行拼进栈缓冲）。
const DIAG_LINE_MAX: usize = DIAG_CONTENT_MAX + 1;
/// 尾部转储字节预算（编译期钉）。
const _: () = assert!(4 * (b"app TERMINAL: ".len() + DIAG_CONTENT_MAX + 1) <= 240);

/// 诊断行的栈缓冲写入器（[`diagln!`] 的拼装面；写到内容帽即止）。
struct LineBuf {
    buf: [u8; DIAG_LINE_MAX],
    len: usize,
}

impl core::fmt::Write for LineBuf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let b = s.as_bytes();
        let take = b.len().min(DIAG_CONTENT_MAX.saturating_sub(self.len));
        self.buf[self.len..self.len + take].copy_from_slice(&b[..take]);
        self.len += take;
        Ok(())
    }
}

/// 诊断行：整行先拼进栈缓冲，再**一次** `write_all` 到 stderr（避免逐片段写触发缺页拒读）。
fn diag(args: core::fmt::Arguments<'_>) {
    let mut lb = LineBuf { buf: [0u8; DIAG_LINE_MAX], len: 0 };
    let _ = core::fmt::write(&mut lb, args);
    if lb.len < lb.buf.len() {
        lb.buf[lb.len] = b'\n';
        lb.len += 1;
    }
    let _ = std::io::Write::write_all(&mut std::io::stderr(), &lb.buf[..lb.len]);
}

/// 诊断行宏（[`diag`] 的 `format_args!` 入口）。
macro_rules! diagln {
    ($($arg:tt)*) => { diag(format_args!($($arg)*)) };
}

/// 诊断 + 非零退出收口。
fn fail(what: &str) -> ! {
    diagln!("berry-term: {what}");
    exit(EXIT_FAIL)
}

/// 诊断文案里写 `what` 的超帽重试：走 SDK 的 100ms 步进 + 8s 总帽。
fn busy_retry(what: &'static str, cap_dl: &mut u64) {
    match session::busy_step(what, cap_dl) {
        Ok(()) => {}
        Err(session::GuiError::Sleep) => fail("busy retry sleep"),
        Err(_) => fail(&format!("{what}: 帽到点")),
    }
}

// —— 建树小件 ——

/// Text 叶 spec 模板（超 `LINE_MAX` loud Err——行环内容已按帽截）。
fn text_tp(text: &[u8], style: TextStyle) -> Result<ViewSpec, UiError> {
    let tp = TextProps { style, text: TextBuf::new(text)? };
    Ok(ViewSpec { kind: ViewKind::Text, key: 0, props: Props::Text(tp) })
}

/// 终端页几何（按档位与视口算）：边距、字号（四档或连续 em）、可见行数（含输入行）。
#[derive(Clone, Copy)]
struct TermGeom {
    /// 四向边距（像素）。
    pad: u32,
    /// 字号档（无矢量引擎/点阵兜底档；`px_size == 0` 时也是现役字号）。
    scale: FontSize,
    /// 连续像素 em（设计像素；0 = 用 `scale` 四档）。矢量 Mono 的推进量按
    /// 0.6 em 实测收窄到 64 列恰好塞进可用宽（1088 宽屏：em 26 而非 28）。
    px_size: u16,
    /// 可见行数（含输入行；行环容量 = 本值 − 1）。
    rows: usize,
}

impl TermGeom {
    /// 该几何下的 Text 样式（连续 em 走 `TextStyle::px`，否则四档）。
    fn text_style(&self, fg: Color) -> TextStyle {
        if self.px_size > 0 {
            TextStyle::px(fg, self.px_size)
        } else {
            TextStyle::new(fg, self.scale)
        }
    }
}

/// 页几何：字号按档位取（大档 S16x32、紧凑档 S8x16）；边距大档 32、紧凑档 16；
/// 行数按内容带的高算，夹在 berry-termio 的行环容量界内。
///
/// **宽度按实际等宽推进量量**：矢量 Mono 一字 0.6 em（S16x32 = 16.8px/字），比点阵格宽
/// 16 略宽——64 列在 1088 宽屏 + 边距 32 下放不下（1075 > 1024）。放不下时不硬切字：
/// 把连续 em 向下收窄到 64 列恰好满行（1088 屏得 em 26，行高 30），四档只作点阵兜底。
fn term_geom(ui: &UiMain, big: bool, vp_w: u32, vp_h: u32) -> TermGeom {
    let probe = [b'M'; LINE_MAX];
    let fs = ui.font_scale();
    // 现役默认族是否真的是等宽矢量脸（SDK 会话装好了 Mono）：否则走点阵格宽口径。
    let vector_mono = ui.font_family() == FontFamily::Mono;
    let build = |scale: FontSize, pad: u32, px_size: u16, line_h: u32| -> TermGeom {
        let fit = vp_h.saturating_sub(2 * pad) / line_h.max(1);
        TermGeom {
            pad,
            scale,
            px_size,
            rows: (fit as usize).clamp(TERM_ROWS_MIN + 1, TERM_ROWS_MAX + 1),
        }
    };
    let tier_geom = |scale: FontSize, pad: u32| -> TermGeom {
        build(scale, pad, 0, TextEm::tier(scale, fs).line_h)
    };
    let shrink_geom = |scale: FontSize, pad: u32, min_em: u16| -> Option<TermGeom> {
        let avail = vp_w.checked_sub(2 * pad)?;
        let base_em = (scale.em26() / 64) as u32;
        let line_px = ui.text_width_face(&probe, scale, FACE_MONO) as u64;
        let mut em = ((avail as u64 * base_em as u64) / line_px.max(1)) as u16;
        while em > min_em && ui.text_width_px_face(&probe, em, FACE_MONO) > avail {
            em -= 1;
        }
        if em < min_em || ui.text_width_px_face(&probe, em, FACE_MONO) > avail {
            return None;
        }
        Some(build(scale, pad, em, TextEm::px(scaled_em(em, fs)).line_h))
    };
    let bitmask_fits = |scale: FontSize, pad: u32| {
        LINE_MAX as u32 * scale.cell_w() as u32 + 2 * pad <= vp_w
    };
    if big {
        if vector_mono {
            let avail = vp_w.saturating_sub(64);
            if ui.text_width_face(&probe, FontSize::S16x32, FACE_MONO) <= avail {
                return tier_geom(FontSize::S16x32, 32);
            }
            if let Some(g) = shrink_geom(FontSize::S16x32, 32, 22) {
                return g;
            }
        } else if bitmask_fits(FontSize::S16x32, 32) {
            return tier_geom(FontSize::S16x32, 32);
        }
    }
    if vector_mono {
        let avail = vp_w.saturating_sub(32);
        if ui.text_width_face(&probe, FontSize::S8x16, FACE_MONO) <= avail {
            return tier_geom(FontSize::S8x16, 16);
        }
        if let Some(g) = shrink_geom(FontSize::S8x16, 16, 10) {
            return g;
        }
    } else if bitmask_fits(FontSize::S8x16, 16) {
        return tier_geom(FontSize::S8x16, 16);
    }
    tier_geom(FontSize::S8x16, 16)
}

/// 设计 em × 用户字号比例 → 有效 em 像素（与界面库 `text_px_scaled` 同式，至少 8、至多帽）。
fn scaled_em(em_px: u16, font_permille: u16) -> u16 {
    let q = (em_px as u32 * font_permille as u32 + 500) / 1000;
    q.clamp(8, MAX_TEXT_PX as u32) as u16
}

/// 终端页运行期句柄（建树一次落定；帧循环只 set_text 换行 + 消费事件）。
struct Page {
    /// 可见行数的 Text 节点（row 0 = 视口顶行；输入行随行环推进而下移）。
    rows: Vec<NodeId>,
    /// a11y 登记在册的输入行下标（None = 尚未登记）。
    input_row: Option<usize>,
    /// 页几何（行带矩形的算料）。
    geom: TermGeom,
}

impl Page {
    /// 第 `first..=last` 行的行带（窗内坐标；整窗宽 × 首末行实际界的高）——变化行清底
    /// 与重画的写区。整窗宽保证矢量等宽字（逐字推进量舍入、抗锯齿边）不会留旧字残影；
    /// 纵坐标与行高取首末行节点自己的界（含顶部安全区与用户字号比例，不能按边距/档位硬算）。
    fn row_band(&self, ui: &UiMain, first: usize, last: usize) -> Option<BandRect> {
        let top = ui.bounds(self.rows[first]).ok()?;
        let bot = ui.bounds(self.rows[last]).ok()?;
        let h = (bot.y.saturating_add(bot.h).saturating_sub(top.y)).max(0);
        Some(BandRect::new(0, top.y, ui.viewport().0 as i32, h))
    }
}

/// 建终端页树：Pad（四向边距）→ Col（顶起、左起、零行距）→ 可见行数个空 Text。
fn build(ui: &mut UiMain, big: bool) -> Result<(Page, TermGeom), UiError> {
    let (vp_w, vp_h) = ui.viewport();
    let g = term_geom(ui, big, vp_w, vp_h);
    let root = ui.root();
    let pad = ui.add(
        root,
        ViewSpec { kind: ViewKind::Pad, key: 0, props: Props::Pad(PadProps { all: g.pad }) },
    )?;
    let col = ui.add(
        pad,
        ViewSpec {
            kind: ViewKind::Col,
            key: 0,
            props: Props::Col(ColProps { gap: 0, w: None, h: None, cross: CrossAlign::Start }),
        },
    )?;
    let mut rows = Vec::with_capacity(g.rows);
    for _ in 0..g.rows {
        rows.push(ui.add(col, text_tp(b"", g.text_style(ROW_FG))?)?);
    }
    Ok((Page { rows, input_row: None, geom: g }, g))
}

/// 终端状态（显示核纯面 + 上帧渲染副本）。
struct Term {
    /// 行环/尾段/feed 解释器/视图计算（哑终端显示核）。
    core: TermCore,
    /// 上帧渲染副本（可见行数——同文跳过 set_text，零冗余脏帧）。
    drawn: Vec<[u8; LINE_MAX]>,
    drawn_len: Vec<usize>,
}

impl Term {
    /// `vis_rows` = 页的可见行数（含输入行）；行环容量 = vis_rows − 1。
    fn with_rows(vis_rows: usize) -> Term {
        Term {
            core: TermCore::with_rows(vis_rows.saturating_sub(1)),
            drawn: vec![[0u8; LINE_MAX]; vis_rows],
            drawn_len: vec![0usize; vis_rows],
        }
    }

    /// 完成行入环（诊断行直入；软换行切块在纯面）。
    fn push_line(&mut self, bytes: &[u8]) {
        self.core.push_line(bytes);
    }

    /// 子输出喂流（回显字节解释器——`\n`/`\b`/`\r`/ESC 状态机全在纯面）。
    fn feed(&mut self, bytes: &[u8]) {
        self.core.feed(bytes);
    }

    /// 视图 → 树同步：第 vi 行（vi < 输入行下标）= `TermCore::view_row`，输入行 = 尾段末块 +
    /// 自绘光标，其下各行清空；变化行 set_text（drawn 副本去重），a11y 输入行随下标走。
    /// 返回这一帧的重画范围 [`FramePlan`]。
    fn sync(&mut self, ui: &mut UiMain, page: &mut Page) -> FramePlan {
        let n_rows = page.rows.len();
        if n_rows == 0 {
            return FramePlan::None;
        }
        let mut first = None;
        let mut last = None;
        let input_idx = self.core.input_index().min(n_rows - 1);
        let mut tmp = [0u8; LINE_MAX];
        for vi in 0..n_rows {
            let n = if vi < input_idx {
                let b = self.core.view_row(vi);
                tmp[..b.len()].copy_from_slice(b);
                b.len()
            } else if vi == input_idx {
                let blk = self.core.input_block();
                tmp[..blk.len()].copy_from_slice(blk);
                tmp[blk.len()] = CURSOR;
                blk.len() + 1
            } else {
                0
            };
            if tmp[..n] != self.drawn[vi][..self.drawn_len[vi]] {
                if let Err(e) = ui.set_text(page.rows[vi], &tmp[..n]) {
                    fail(&format!("row set_text err={e:?}"));
                }
                self.drawn[vi][..n].copy_from_slice(&tmp[..n]);
                self.drawn_len[vi] = n;
                first.get_or_insert(vi);
                last = Some(vi);
            }
        }
        if page.input_row != Some(input_idx) {
            let paint = |ui: &mut UiMain, row: usize, fg: Color| {
                let props = match text_tp(&self.drawn[row][..self.drawn_len[row]], page.geom.text_style(fg)) {
                    Ok(spec) => spec.props,
                    Err(e) => fail(&format!("input recolor err={e:?}")),
                };
                if let Err(e) = ui.set_props(page.rows[row], props) {
                    fail(&format!("input recolor err={e:?}"));
                }
            };
            if let Some(old) = page.input_row {
                ui.take_a11y(page.rows[old]);
                paint(ui, old, ROW_FG);
            }
            paint(ui, input_idx, INPUT_FG);
            if let Err(e) = ui.set_a11y(page.rows[input_idx], ROLE_TEXT, b"terminal input") {
                fail(&format!("input a11y err={e:?}"));
            }
            page.input_row = Some(input_idx);
        }
        FramePlan::from_dirty_rows(n_rows, first, last)
    }
}

/// 持久子 bsh 句柄（帧循环的通道面）。
struct Child {
    /// 子 stdin 通道本端（发送面；0 = 子死收口后）。
    in_s: proc::Handle,
    /// 子 stdout 私有收端（0 = 子已死/面失效）。
    out_s: proc::Handle,
    /// spawn 产物。
    proc: Option<proc::ChildHandles>,
    /// 子死标记（收口漏斗置位——幂等门面；置位即发送路静默丢弃）。
    dead: bool,
    /// 键路背压状态机（本地保序 FIFO + 溢出丢新计数 + 忙段追踪）。
    backlog: Backlog,
}

/// 持久子 bsh spawn：stdin_handle 通道端直传；stdout 私有对端；`--no-selftest` +
/// fs 双礼物 + stack 16 页。Err 文案 = `bsh not found` / `fs gift dup failed` / `bsh spawn failed`。
fn try_spawn_child() -> Result<Child, &'static str> {
    let full = b"bin/bsh";
    let rootfs = proc::rootfs_handle();
    let Some((data_off, data_len)) = proc::cpio_find(rootfs, full) else {
        return Err("bsh not found");
    };
    let Some((rootfs_dup, fs_dup)) = proc::dup_child_fs_gifts() else {
        return Err("fs gift dup failed");
    };
    let (in_s, in_c) = proc::channel_pair();
    let (out_s, out_c) = proc::channel_pair();
    let args: [&[u8]; 1] = [b"--no-selftest"];
    let spec = proc::SpawnSpec {
        name: full,
        data_off,
        data_len,
        stdout: out_c,
        stack_pages: CHILD_STACK_PAGES,
        stdin_feed: None,
        stdin_handle: Some(in_c),
        args: &args,
        extra_gifts: &[rootfs_dup, fs_dup],
        mmio_vmo: None,
        mmio_va: 0,
        intent: 0,
        force_eager: false,
        env: &[],
        boot_role: false,
    };
    let child = match proc::spawn_rootfs_elf(rootfs, &spec) {
        Ok(c) => c,
        Err(_) => {
            let _ = proc::close(rootfs_dup);
            let _ = proc::close(fs_dup);
            let _ = proc::close(in_s);
            let _ = proc::close(in_c);
            let _ = proc::close(out_c);
            let _ = proc::close(out_s);
            return Err("bsh spawn failed");
        }
    };
    let _ = proc::close(out_c);
    Ok(Child { in_s, out_s, proc: Some(child), dead: false, backlog: Backlog::new() })
}

/// 子监督态（T5：自动 respawn + 三击熔断）。
struct Super {
    /// 上次 spawn 时点（存活 <CHILD_MIN_LIFE_NS 即死记一击）。
    spawned_at: u64,
    /// 待重启死亡时点（None = 子活 / 熔断态）。
    pending: Option<u64>,
    /// 快速死亡连击。
    strikes: u32,
    /// 熔断态（停自动重启；Enter 手动重启清零恢复）。
    broken: bool,
}

/// respawn 尝试：成功打 `berry-term: respawn`、刷新 spawned_at、清 pending；失败打失败行续退避。
fn try_respawn(term: &mut Term, sup: &mut Super) -> Option<Child> {
    match try_spawn_child() {
        Ok(c) => {
            term.push_line(b"berry-term: respawn");
            sup.spawned_at = now();
            sup.pending = None;
            Some(c)
        }
        Err(why) => {
            let msg = format!("berry-term: respawn failed: {why}");
            term.push_line(msg.as_bytes());
            sup.pending = Some(now());
            None
        }
    }
}

/// 子 stdin 单发非阻塞探测（Sent / Full / LinkErr——满队是正常背压，不是死信号）。
fn child_probe(h: proc::Handle, bytes: &[u8]) -> SendFeed {
    match proc::probe_send(h, bytes) {
        proc::SendProbe::Sent => SendFeed::Sent,
        proc::SendProbe::Full => SendFeed::Full,
        proc::SendProbe::LinkErr => SendFeed::LinkErr,
    }
}

/// L3 键路死分诊（LinkErr）：非阻塞查子 TERMINATED → triage 收敛表 → 收口漏斗。
fn child_link_dead(term: &mut Term, child: &mut Child, sup: &mut Super) {
    let live = match child.proc.as_ref() {
        Some(c) => {
            if proc::poll_signal(c.hp, proc::SIGNAL_TERMINATED) {
                Liveness::Terminated
            } else {
                Liveness::Alive
            }
        }
        None => Liveness::Terminated,
    };
    let entry = DeathEntry::SendLinkErr(live);
    diagln!("berry-term: child stdin link err {entry:?}");
    match entry.converge() {
        DeathVerdict::TerminateThenReap => mark_child_dead(term, child, sup),
    }
}

/// 单个键盘字节的哑终端处理：子死时仅熔断态 Enter 手动重启；子活时按背压 FIFO 透传。
fn handle_key(term: &mut Term, child: &mut Child, sup: &mut Super, code: u32, t_now: u64) {
    let b = code as u8;
    if child.dead {
        if sup.broken && b == b'\n' {
            sup.strikes = 0;
            sup.broken = false;
            if child.proc.is_none() {
                if let Some(c) = try_respawn(term, sup) {
                    *child = c;
                }
            } else {
                diagln!("berry-term: respawn gate: proc present");
            }
        }
    } else if child.backlog.pending_len() > 0 {
        child.backlog.on_key(SendFeed::Full, b, t_now);
    } else {
        match child_probe(child.in_s, &[b]) {
            SendFeed::LinkErr => child_link_dead(term, child, sup),
            feed => {
                child.backlog.on_key(feed, b, t_now);
            }
        }
    }
}

/// 子 stdout 收割：排空队列喂行环；零长消息 = 子退出（EOF）。
fn drain_out(term: &mut Term, child: &mut Child, sup: &mut Super) {
    if child.out_s == 0 {
        return;
    }
    let mut msg = [0u8; 256];
    loop {
        match proc::recv_once(child.out_s, &mut msg) {
            proc::RecvOutcome::Message { len } => {
                if len == 0 {
                    mark_child_dead(term, child, sup);
                    break;
                }
                term.feed(&msg[..len]);
                continue;
            }
            proc::RecvOutcome::Again => break,
            proc::RecvOutcome::Err(s) => {
                diagln!("berry-term: child stdout err={s}");
                mark_child_dead(term, child, sup);
                break;
            }
        }
    }
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        let msg = match info.payload().downcast_ref::<&str>() {
            Some(s) => *s,
            None => match info.payload().downcast_ref::<String>() {
                Some(s) => s.as_str(),
                None => "?",
            },
        };
        let (file, line) = match info.location() {
            Some(l) => (l.file().rsplit('/').next().unwrap_or("?"), l.line()),
            None => ("?", 0),
        };
        diagln!("berry-term: panic {file}:{line} {msg}");
    }));

    // —— 开箱会话：建窗 + 系统等宽矢量字库（Sans/Mono/Serif + 自动回落）+ 符号包 +
    //    安全区/样式 + 字形存储区 + 暂存区一次落定。
    let mut session = match UiSession::open(
        AppConfig::new("terminal")
            .with_font_family(FontFamily::Mono)
            .with_clear_color(CLEAR_BG.0, CLEAR_BG.1, CLEAR_BG.2)
            .with_light_bar_ink(true)
            .with_glyph_scratch(SCRATCH_GLYPHS),
    ) {
        Ok(s) => s,
        Err(e) => fail(&format!("open {}", e.as_str())),
    };
    diagln!(
        "berry-term: wm v={} {}x{} input={} fs={}",
        session.gui_ref().wm_version(),
        session.gui_ref().disp().0,
        session.gui_ref().disp().1,
        session.gui_ref().input_alive() as u8,
        if proc::fs_handle() == 0 { 0 } else { 1 }
    );
    {
        let g = session.gui_ref();
        let (ex, ey, ew, eh) = g.eff();
        diagln!("berry-term: window wid={} eff={}x{}+{}+{}", g.wid(), ew, eh, ex, ey);
    }

    let big = session.big_tier();
    let (page, g) = match build(session.ui(), big) {
        Ok(p) => p,
        Err(e) => fail(&format!("page build err={e:?}")),
    };
    diagln!(
        "berry-term: page rows={} cell={}x{} pad={}",
        g.rows,
        g.scale.cell_w(),
        g.scale.cell_h(),
        g.pad
    );
    run(session, page);
}

/// 帧循环（常驻义务——永不返回）：窗事件 + 子监督 + 输入/输出收割 + 行带呈现 + 可扩展等待。
fn run(mut session: UiSession, mut page: Page) -> ! {
    // 终端状态常驻（行环与 drawn 副本随可见行数开——放堆，不占帧循环栈）。
    let mut term = Box::new(Term::with_rows(page.rows.len()));
    // 启动态：子 bsh 在首帧呈现之后才拉——首帧先于一切可能失败的事；拉子失败 = 错误行进终端
    // + Dead 态（2s 冷却后走 T5 自动 respawn），窗保留、应用不退。
    let mut child = Child { in_s: 0, out_s: 0, proc: None, dead: true, backlog: Backlog::new() };
    let mut sup = Super { spawned_at: now(), pending: None, strikes: 0, broken: false };

    loop {
        let t_now = now();

        // —— 窗事件（安全区 / 样式 / 收起露出由 UiSession::poll_window 自动同步） ——
        match session.poll_window(t_now) {
            Ok(Poll::Alive) | Ok(Poll::Hidden) | Ok(Poll::Shown) | Ok(Poll::Style(_)) | Ok(Poll::ScrollTop) => {}
            Ok(Poll::Back) => {
                diagln!("berry-term: back, closing");
                shutdown_child(&mut child, b"berry-term: back, closing");
                session.gui().destroy();
                exit(EXIT_WINDOW_GONE);
            }
            Ok(Poll::Gone) => {
                diagln!("berry-term: window gone (destroyed by system), exiting");
                shutdown_child(&mut child, b"berry-term: window gone (destroyed by system), exiting");
                exit(EXIT_WINDOW_GONE);
            }
            Ok(Poll::Moved(g)) => {
                diagln!(
                    "berry-term: geom moved {x},{y}+{w}x{h}",
                    x = g.0,
                    y = g.1,
                    w = g.2,
                    h = g.3
                );
                shutdown_child(&mut child, b"berry-term: geometry moved");
                session.gui().destroy();
                exit(EXIT_FAIL);
            }
            Err(e) => fail(&format!("poll {}", e.as_str())),
        }

        // —— T5 自动 respawn：Dead 态 2s 冷却到（熔断态除外——Enter 手动恢复） ——
        if child.dead && !sup.broken && child.proc.is_none() {
            if let Some(died_at) = sup.pending {
                if t_now >= died_at.saturating_add(RESPAWN_COOLDOWN_NS) {
                    if let Some(c) = try_respawn(&mut term, &mut sup) {
                        child = c;
                    }
                }
            }
        }

        // —— 键 FIFO 排空步（满队期唯一发送者） ——
        if !child.dead && child.in_s != 0 {
            while let Some(b) = child.backlog.next_pending() {
                match child_probe(child.in_s, &[b]) {
                    SendFeed::Sent => {
                        if let Some(dropped) = child.backlog.on_sent() {
                            if dropped > 0 {
                                let msg = format!("berry-term: dropped {dropped} keys");
                                term.push_line(msg.as_bytes());
                            }
                        }
                    }
                    SendFeed::Full => break,
                    SendFeed::LinkErr => {
                        child_link_dead(&mut term, &mut child, &mut sup);
                        break;
                    }
                }
            }
            if let Some(n) = child.backlog.hint_due(t_now) {
                let msg = format!("berry-term: child busy, {n} keys buffered");
                term.push_line(msg.as_bytes());
            }
        }

        // —— 输入：指针帧自动推进界面库；键盘字节透传子 stdin ——
        let _ = session.pump_input(|_ui, item| {
            if let InputItem::Key { code, .. } = item {
                handle_key(&mut term, &mut child, &mut sup, code, t_now);
            }
        });
        {
            let ui = session.ui();
            let _ = ui.pump_input_at(t_now);
            let _ = ui.take_events();
        }

        // —— 子 stdout 收割 ——
        drain_out(&mut term, &mut child, &mut sup);

        // —— 行环 + 输入行 → 树同步（变化行 set_text；去重零冗余脏帧） ——
        let (plan, pass) = {
            let ui = session.ui();
            let plan = term.sync(ui, &mut page);
            let pass = match plan {
                FramePlan::Full => FramePass::Full,
                FramePlan::Rows { first, last } => match page.row_band(ui, first, last) {
                    Some(band) => FramePass::ClearBand(band),
                    None => FramePass::Auto,
                },
                FramePlan::None => FramePass::Auto,
            };
            (plan, pass)
        };
        if !matches!(plan, FramePlan::None) {
            session.wake(now());
        }

        // —— 呈现：渲染 + 栅格化 + SUBMIT；等回执期间经可扩展等待继续收割键与子输出 ——
        match session.begin_present(t_now, pass) {
            Ok(Some(begun)) => {
                let mut cb_wait_dl = now() + RPC_CAP_NS;
                let mut busy_dl = 0u64;
                let done = loop {
                    match session.poll_frame_done() {
                        Ok(FramePoll::Done(d)) => break d,
                        Ok(FramePoll::Busy) => {
                            busy_retry("frame callback busy（present 单飞让位重试）", &mut busy_dl);
                            if let Err(e) = session.begin_frame_callback(begun.token) {
                                fail(&format!("frame callback encode {}", e.as_str()));
                            }
                            cb_wait_dl = now() + RPC_CAP_NS;
                            continue;
                        }
                        Ok(FramePoll::Bad(st)) => fail(&format!("frame done bad st={st}")),
                        Ok(FramePoll::Pending) => {}
                        Err(e) => fail(&format!("frame done {}", e.as_str())),
                    }
                    let mut arms = [WaitArm::new(0, 0); 2];
                    let mut n_arms = 0usize;
                    let mut out_arm = None;
                    if child.out_s != 0 {
                        out_arm = Some(n_arms);
                        arms[n_arms] = WaitArm::readable(child.out_s);
                        n_arms += 1;
                    }
                    let src = match session.wait_with(cb_wait_dl, &arms[..n_arms]) {
                        Ok(s) => s,
                        Err(e) => fail(&format!("frame callback wait {}", e.as_str())),
                    };
                    match src {
                        WaitSource::Timeout => fail("rpc reply timeout"),
                        WaitSource::Input => {
                            let _ = session.pump_input(|_ui, item| {
                                if let InputItem::Key { code, .. } = item {
                                    handle_key(&mut term, &mut child, &mut sup, code, now());
                                }
                            });
                        }
                        WaitSource::External(i) if Some(i) == out_arm => {
                            drain_out(&mut term, &mut child, &mut sup);
                        }
                        _ => {}
                    }
                };
                if let Err(e) = session.finish_present(done) {
                    fail(&format!("present finish {}", e.as_str()));
                }
                if session.presented_count() == 1 {
                    // 首帧呈现回执过链（诊断面——console=false 走私有对）。
                    diagln!("berry-term: first frame");
                    // 首帧已在屏上：拉持久子 bsh。失败不退——错误行进终端窗，Dead 态自动 respawn。
                    match try_spawn_child() {
                        Ok(c) => {
                            child = c;
                            sup.spawned_at = now();
                        }
                        Err(why) => {
                            let msg = format!("berry-term: bsh spawn failed: {why}");
                            term.push_line(msg.as_bytes());
                            sup.pending = Some(now());
                        }
                    }
                }
            }
            Ok(None) => {
                if let Err(e) = session.vote_if_due() {
                    fail(&format!("vote {}", e.as_str()));
                }
            }
            Err(e) => fail(&format!("present {}", e.as_str())),
        }

        // —— 稳态等待：SDK 自带 WM / 输入 / 窗事件通道，这里并上子 stdout / 背压 / 死讯臂；
        //    deadline = min(next_wakeup, IDLE 帽, respawn 到期点, 忙段提示点)。 ——
        let mut deadline = session.next_deadline(IDLE_CAP_NS);
        if !sup.broken {
            if let Some(died_at) = sup.pending {
                deadline = deadline.min(died_at.saturating_add(RESPAWN_COOLDOWN_NS));
            }
        }
        if let Some(hint_at) = child.backlog.hint_at() {
            deadline = deadline.min(hint_at);
        }
        let mut arms = [WaitArm::new(0, 0); 4];
        let mut n_arms = 0usize;
        let mut death_arm = None;
        // EOF 臂在前（L1 优先）；接着背压写臂；最后死讯臂（L2 非配合死唯一权威窗）。
        if child.out_s != 0 {
            arms[n_arms] = WaitArm::readable(child.out_s);
            n_arms += 1;
        }
        if !child.dead && child.in_s != 0 && child.backlog.pending_len() > 0 {
            arms[n_arms] = WaitArm::writable(child.in_s);
            n_arms += 1;
        }
        if !child.dead {
            if let Some(proc) = child.proc.as_ref() {
                death_arm = Some(n_arms);
                arms[n_arms] = WaitArm::terminated(proc.hp);
                n_arms += 1;
            }
        }
        match session.wait_with(deadline, &arms[..n_arms]) {
            Ok(WaitSource::External(i)) if Some(i) == death_arm => {
                diagln!("berry-term: child terminated (death arm)");
                mark_child_dead(&mut term, &mut child, &mut sup);
            }
            Ok(_) => {}
            Err(e) => fail(&format!("wait {}", e.as_str())),
        }
    }
}

/// 退出前收子：terminate 先行（0 已杀、-37 已退皆死证）→ reap（Err 仅记有界泄漏，应用照退）。
fn shutdown_child(child: &mut Child, why: &[u8]) {
    if child.dead && child.proc.is_none() {
        return;
    }
    if let Some(proc) = child.proc.take() {
        let ts = proc::terminate(proc.hp, 130);
        diagln!(
            "berry-term: exit: child terminate rc={ts} ({})",
            core::str::from_utf8(why).unwrap_or("?")
        );
        match proc.reap() {
            Ok(_) => {}
            Err(()) => diagln!("berry-term: exit: child reap failed (bounded leak)"),
        }
    }
    if child.out_s != 0 {
        let _ = proc::close(child.out_s);
        child.out_s = 0;
    }
    if child.in_s != 0 {
        let _ = proc::close(child.in_s);
        child.in_s = 0;
    }
    child.dead = true;
}

/// 子死收口漏斗（EOF／stdout 错／键路 LinkErr／死讯臂四入口共用）：
/// 排空 out_s 残留 → dead 置位 + 退出行 → pending 键陪葬计数 → 关双端 →
/// terminate(130) 先行 → reap → T5 记账（<2s 记击 / 三击熔断）。
fn mark_child_dead(term: &mut Term, child: &mut Child, sup: &mut Super) {
    if child.dead {
        return;
    }
    if child.out_s != 0 {
        let mut msg = [0u8; 256];
        loop {
            match proc::recv_once(child.out_s, &mut msg) {
                proc::RecvOutcome::Message { len } if len > 0 => {
                    term.feed(&msg[..len]);
                    continue;
                }
                _ => break,
            }
        }
    }
    child.dead = true;
    let t = now();
    term.push_line(b"berry-term: bsh exited");
    let (pending, dropped) = child.backlog.on_child_dead();
    let total = pending + dropped;
    if total > 0 {
        let msg = format!("berry-term: dropped {total} keys");
        term.push_line(msg.as_bytes());
    }
    let _ = proc::close(child.out_s);
    child.out_s = 0;
    let _ = proc::close(child.in_s);
    child.in_s = 0;
    if let Some(proc) = child.proc.take() {
        let ts = proc::terminate(proc.hp, 130);
        diagln!("berry-term: child terminate rc={ts}");
        match proc.reap() {
            Ok(_) => {}
            Err(()) => {
                diagln!("berry-term: child reap failed (bounded leak)");
                sup.broken = true;
                sup.pending = None;
                term.push_line(b"berry-term: respawn circuit broken (enter to restart)");
            }
        }
    }
    if !sup.broken {
        if t.saturating_sub(sup.spawned_at) < CHILD_MIN_LIFE_NS {
            sup.strikes += 1;
        } else {
            sup.strikes = 0;
        }
        if sup.strikes >= RESPAWN_BREAK_STRIKES {
            sup.broken = true;
            sup.pending = None;
            term.push_line(b"berry-term: respawn circuit broken (enter to restart)");
        } else {
            sup.pending = Some(t);
        }
    }
}
