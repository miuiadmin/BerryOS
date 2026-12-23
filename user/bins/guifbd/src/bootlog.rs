//! bootlog —— 开机文字面（verbose 形）的纯逻辑与 guest 侧胶水（设计稿
//! `design-verbose-plumbing-v2.md` §3.2 到 §3.4；契约 §8；车道 guifbd）。
//!
//! 两层：
//!
//! - **纯面**（host `cargo test --lib` 可测；零 syscall、零分配）：停绘条件
//!   [`first_stop`]（`LAUNCH ok` 行或第一张整幅 present，先到者停）、心跳判据
//!   [`heartbeat_due`]、行文本判等 [`row_is_marker`]、像素画家 [`paint_row`]
//!   （标准格 8×16，大字格使用共享 16×32 覆盖率窄字和 28×28 居中宽字；
//!   宽字占两格，倍数见 [`pick_scale`]）、
//!   整幅滚动 [`scroll_up`]（屏满后每轮至多一次）、
//!   脏区推导 [`dirty_rect`]（滚动了整幅、否则只画新增行带）、自证行前缀常量。
//! - **guest 胶水**（`cfg(target_env = "musl")`）：[`BootLog`]——`Face`
//!   （`Box`，分配次序在 band_cache 之后）、op=8 跟随读缓冲（堆上）、
//!   跟随节流、心跳、停绘记账与 `max_ms` 量具。读不到、认不出、做不了的输入
//!   一律降级（不喂、不画、照旧跟随），不 panic。
//!
//! 首读游标 0 跳到环尾，故以 1 取历史。首轮借用已有缓冲先取 op=0 快照前缀，
//! 和 op=8 首段核对后才补回第一个字节。

use berry_bootlog::{Delta, Layout, Row};
use berry_confont as confont;
use berry_guiproto as gp;

/// 自证行前缀（只在 verbose 形打；小写 kebab、不带 ` ok`、与 `tools/markers.sh`
/// 五表互非子串——宿主测试钉板）。形态：`bootlog face on rows=N`。
pub const LINE_ON: &str = "bootlog face on rows=";
/// 停绘行前缀。形态：`bootlog face off why=launch|present rows=N scrolls=S max_ms=M`。
pub const LINE_OFF: &str = "bootlog face off why=";
/// 停绘原因标签。
pub const WHY_LAUNCH: &str = "launch";
pub const WHY_PRESENT: &str = "present";

/// op=8 实际数据缓冲（128 KiB——8 核一轮；16 环满载 256 KiB 的稳妥截档）。
///
/// 4 MiB 静态堆的 256 KiB 保留额内，行环 98 KiB + 本缓冲 128 KiB + Face 杂项
/// 仍留余量；内核按 `len` 逐 CPU 写到装不下为止，头里的 `n[i]` 与 `pos[i]`
/// 如实回填，装不下的 CPU 本轮 `n=0`、游标不动，下一轮续读。
pub const KLOG_BUF_DATA: usize = 128 * 1024;

/// 停绘原因。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StopWhy {
    /// 环里出现 `LAUNCH ok` 行。
    Launch,
    /// 收到第一张整幅 present。
    Present,
}

impl StopWhy {
    pub const fn label(self) -> &'static str {
        match self {
            StopWhy::Launch => WHY_LAUNCH,
            StopWhy::Present => WHY_PRESENT,
        }
    }
}

/// 先到者停绘。两个条件同拍都真时取 `Present`（确定性裁决；实际时序上
/// `LAUNCH ok` 在首帧呈现之后才打，present 先到）。
pub const fn first_stop(saw_launch_ok: bool, presented: bool) -> Option<StopWhy> {
    if presented {
        Some(StopWhy::Present)
    } else if saw_launch_ok {
        Some(StopWhy::Launch)
    } else {
        None
    }
}

/// 距上一新行超过 1 秒画心跳。
pub const HEARTBEAT_AFTER_NS: u64 = 1_000_000_000;

/// 心跳到点（从未有新行 → 不到点）。
#[inline]
pub const fn heartbeat_due(last_line_ns: u64, now_ns: u64) -> bool {
    last_line_ns != 0 && now_ns.saturating_sub(last_line_ns) >= HEARTBEAT_AFTER_NS
}

/// 心跳秒数（整秒，向下取整）。
#[inline]
pub const fn heartbeat_secs(last_line_ns: u64, now_ns: u64) -> u32 {
    (now_ns.saturating_sub(last_line_ns) / 1_000_000_000) as u32
}

/// 放大后仍要排得下的最少列数（[`pick_scale`]）。
pub const SCALE_MIN_COLS: u16 = 60;
/// 放大后仍要排得下的最少行数（[`pick_scale`]）。
pub const SCALE_MIN_ROWS: u16 = 20;

/// 文字放大倍数：屏够大时字与格元放大一倍（一格 16×32 像素）。判据是把屏折半之后
/// 仍排得下 60 列 20 行——宽不小于 992、高不小于 672 像素。8×16 的字在手机那一路竖屏
/// （1088×1920、四百多像素每英寸）上只有一毫米上下高，肉眼偏小；放大一倍的代价是列数减半。
pub fn pick_scale(w: u16, h: u16) -> usize {
    let half = Layout::for_screen(w / 2, h / 2);
    if half.cols >= SCALE_MIN_COLS && half.rows >= SCALE_MIN_ROWS {
        2
    } else {
        1
    }
}

/// 一行的格元是否恰等于 `pat`（ASCII 字节逐格比）。
pub fn row_is_marker(row: &Row, pat: &[u8]) -> bool {
    if pat.is_empty() || row.n as usize != pat.len() {
        return false;
    }
    row.cells()[..pat.len()].iter().zip(pat).all(|(a, b)| a == b)
}

/// 像素画家：把一行格元画进 `fb`（u32 像素、跨距 `stride_px` 像素、屏
/// `w_px × h_px`）的 `(x0, y0)` 起、`cols × 8 × scale` 宽 × `16 × scale` 高的格子：
/// 先铺底，再按格落笔。2 倍时优先用共享原生大字；缺字与专用符号保留原位图放大。
pub fn paint_row(
    fb: &mut [u32],
    stride_px: usize,
    w_px: usize,
    h_px: usize,
    x0: usize,
    y0: usize,
    row: &Row,
    fg: u32,
    bg: u32,
    cols: usize,
    scale: usize,
) {
    if scale == 0 || w_px > stride_px || y0 >= h_px {
        return;
    }
    let cw = confont::GLYPH_W.saturating_mul(scale);
    let width = cols.saturating_mul(cw);
    let height = confont::GLYPH_H.saturating_mul(scale);
    fill_rect_px(fb, stride_px, w_px, h_px, x0, y0, width, height, bg);
    let w_px = x0.saturating_add(width).min(w_px);
    let palette = (scale == 2).then(|| core::array::from_fn(|a| blend4(fg, bg, a as u32)));
    for (col, g, cells, cp) in row.glyphs().with_codepoints() {
        let x = x0.saturating_add(col.saturating_mul(cw));
        if x >= w_px { break; }
        if let (Some(colors), Some(cp)) = (&palette, cp) {
            if paint_large(fb, stride_px, w_px, h_px, x, y0, cp, cells, fg, Some(colors)) {
                continue;
            }
        }
        match g {
            berry_bootlog::glyph::CellGlyph::Ascii(ch) => {
                if let Some(bits) = confont::ascii(ch) {
                    paint_bits(fb, stride_px, w_px, h_px, x, y0, bits, 1, fg, scale);
                }
            }
            berry_bootlog::glyph::CellGlyph::Narrow(bits) => paint_bits(fb, stride_px, w_px, h_px, x, y0, bits, 1, fg, scale),
            berry_bootlog::glyph::CellGlyph::Wide(bits) => paint_bits(fb, stride_px, w_px, h_px, x, y0, bits, 2, fg, scale),
        }
    }
}

/// 心跳文字覆盖已有行，不铺底；半透明边缘与原来的像素混合。
pub fn paint_ascii(
    fb: &mut [u32],
    stride_px: usize,
    w_px: usize,
    h_px: usize,
    x0: usize,
    y0: usize,
    bytes: &[u8],
    fg: u32,
    scale: usize,
) {
    if scale == 0 {
        return;
    }
    let step = confont::GLYPH_W.saturating_mul(scale);
    for (i, &ch) in bytes.iter().enumerate() {
        let x = x0.saturating_add(i.saturating_mul(step));
        if x >= w_px {
            break;
        }
        let Some(bits) = confont::ascii(ch) else { continue };
        if scale == 2 && paint_large(fb, stride_px, w_px, h_px, x, y0, ch as u32, 1, fg, None) {
            continue;
        }
        paint_bits(fb, stride_px, w_px, h_px, x, y0, bits, 1, fg, scale);
    }
}

/// 与 x86 EFI 相同的 4 位覆盖率和舍入；按通道运算兼容 RGBX 与 BGRX。
fn blend4(fg: u32, bg: u32, a: u32) -> u32 {
    if a == 15 { return fg; }
    let mut rgb = bg & 0xff00_0000;
    for shift in [0, 8, 16] {
        let f = (fg >> shift) & 255u32;
        let b = (bg >> shift) & 255u32;
        rgb |= ((f * a + b * (15 - a) + 7) / 15) << shift;
    }
    rgb
}

/// 仅在缺少原生字形时返回 false。按原有格数选宽窄，单格符号不跨列。
fn paint_large(
    fb: &mut [u32], stride: usize, w: usize, h: usize, x: usize, y: usize,
    cp: u32, cells: usize, fg: u32, palette: Option<&[u32; 16]>,
) -> bool {
    if x >= w || y >= h || w > stride { return true; }
    let width = if cells == 2 { 32 } else { 16 };
    let end = x + width.min(w - x);
    let rows = fb.chunks_mut(stride).skip(y).take(32.min(h - y)).enumerate();
    if cells == 2 {
        let Some(ink) = confont::large_wide(cp) else { return false };
        // 28×28 连续位流：四周各留两像素，奇数行从半字节开始。
        for (dy, row) in rows.skip(2).take(28) {
            let Some(dst) = row.get_mut(x..end) else { break };
            for (dx, pixel) in dst.iter_mut().skip(2).take(28).enumerate() {
                let i = (dy - 2) * 28 + dx;
                if ink[i / 8] & (0x80 >> (i % 8)) != 0 { *pixel = fg; }
            }
        }
    } else {
        let Some(coverage) = confont::large_narrow(cp) else { return false };
        for (dy, row) in rows {
            let Some(dst) = row.get_mut(x..end) else { break };
            for (dx, pixel) in dst.iter_mut().enumerate() {
                let pair = coverage[dy * 8 + dx / 2];
                let a = if dx % 2 == 0 { pair >> 4 } else { pair & 15 };
                if a != 0 {
                    *pixel = match palette {
                        Some(colors) => colors[a as usize],
                        None => blend4(fg, *pixel, a as u32),
                    };
                }
            }
        }
    }
    true
}

/// 1bpp 位图落笔：每行 `bytes_per_row` 字节、MSB = 最左列；一个点画成 `scale × scale` 方块。
/// 越界像素跳过；切片短于 `h_px × stride_px` 时够不着的像素也跳过（与 [`fill_rect_px`]
/// 的「短切片不画」同律，不 panic）。
fn paint_bits(
    fb: &mut [u32],
    stride_px: usize,
    w_px: usize,
    h_px: usize,
    x0: usize,
    y0: usize,
    bits: &[u8],
    bytes_per_row: usize,
    fg: u32,
    scale: usize,
) {
    if scale == 0 || w_px > stride_px {
        return;
    }
    if scale == 1 {
        for (gy, rowbits) in bits.chunks_exact(bytes_per_row).enumerate() {
            let y = y0.saturating_add(gy);
            if y >= h_px {
                break;
            }
            for (bx, b) in rowbits.iter().enumerate() {
                for bit in 0..8 {
                    if b & (0x80 >> bit) == 0 {
                        continue;
                    }
                    let x = x0.saturating_add(bx.saturating_mul(8).saturating_add(bit));
                    if x < w_px {
                        let idx = y.checked_mul(stride_px).and_then(|base| base.checked_add(x));
                        if let Some(slot) = idx.and_then(|idx| fb.get_mut(idx)) {
                            *slot = fg;
                        }
                    }
                }
            }
        }
        return;
    }
    for (gy, rowbits) in bits.chunks_exact(bytes_per_row).enumerate() {
        for (bx, b) in rowbits.iter().enumerate() {
            for bit in 0..8 {
                if b & (0x80 >> bit) == 0 {
                    continue;
                }
                let x = x0.saturating_add(bx.saturating_mul(8).saturating_add(bit).saturating_mul(scale));
                let y = y0.saturating_add(gy.saturating_mul(scale));
                fill_rect_px(fb, stride_px, w_px, h_px, x, y, scale, scale, fg);
            }
        }
    }
}

/// 矩形填色（像素域；越界部分跳过；切片不够长整段不画）。起点已在屏外（`x0 >= w_px` 或
/// `y0 >= h_px`）是空操作——裁到屏界后区间两头反转，不早退就是切片 panic。
pub fn fill_rect_px(fb: &mut [u32], stride_px: usize, w_px: usize, h_px: usize, x0: usize, y0: usize, rw: usize, rh: usize, color: u32) {
    let y1 = y0.saturating_add(rh).min(h_px);
    let x1 = x0.saturating_add(rw).min(w_px);
    if w_px > stride_px || x0 >= x1 || y0 >= y1 {
        return;
    }
    for y in y0..y1 {
        let Some(base) = y.checked_mul(stride_px) else { return };
        let Some(end) = base.checked_add(x1) else { return };
        if end > fb.len() {
            return;
        }
        fb[base + x0..end].fill(color);
    }
}

/// 文本区上滚 `lines` 行（每行 `16 × scale` 像素），保留 `[0, top_px)` 顶边距不动：
/// 把 `[top_px + dy, h_px)` 一次 memmove 搬到 `top_px` 起，底部 `dy` 行铺 `bg`。
/// `dy` 达到文本区高度时直接把 `[top_px, h_px)` 铺 `bg`；`top_px >= h_px` 或切片短了不动。
pub fn scroll_up_from(
    fb: &mut [u32],
    stride_px: usize,
    h_px: usize,
    top_px: usize,
    lines: usize,
    bg: u32,
    scale: usize,
) {
    if top_px >= h_px {
        return;
    }
    let region_h = h_px - top_px;
    let dy = lines.saturating_mul(confont::GLYPH_H.saturating_mul(scale)).min(region_h);
    if dy == 0 {
        return;
    }
    let Some(total) = stride_px.checked_mul(h_px) else { return };
    if fb.len() < total {
        return;
    }
    if dy < region_h {
        fb.copy_within((top_px + dy) * stride_px..total, top_px * stride_px);
    }
    fill_rect_px(fb, stride_px, stride_px, h_px, 0, h_px - dy, stride_px, dy, bg);
}

/// 整幅上滚 `lines` 行（每行 `16 × scale` 像素）：一次 memmove 搬其余行，底部 `lines`
/// 行铺 `bg`。屏满后每轮至多调一次。
pub fn scroll_up(fb: &mut [u32], stride_px: usize, h_px: usize, lines: usize, bg: u32, scale: usize) {
    scroll_up_from(fb, stride_px, h_px, 0, lines, bg, scale);
}

/// 版式矩形落到屏上：`lay` 是按「屏 ÷ 放大倍数」算的格子版式，四个量各乘回放大倍数。
fn scaled_rect(x: u16, y: u16, w: u16, h: u32, scale: usize) -> gp::Rect {
    let s = |v: u32| (v as usize).saturating_mul(scale);
    let f = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    gp::Rect { x: f(s(x.into())), y: f(s(y.into())), w: f(s(w.into())), h: f(s(h)) }
}

/// 脏区：滚动了 → 整幅（屏矩形）；否则脏行带（含两端）与 `extra`（擦旧心跳
/// 的那一行）取并集；都没有 → `None`。行带矩形按文字区给（x0 起、宽
/// cols×8，各乘放大倍数）——右边距与底边永远黑，不必重传。
pub fn dirty_rect(delta: &Delta, lay: &Layout, extra: Option<u16>, scale: usize) -> Option<(gp::Rect, u16, u16)> {
    if scale == 0 || lay.rows == 0 {
        return None;
    }
    if delta.scrolled > 0 {
        return Some((scaled_rect(0, 0, lay.w, lay.h.into(), scale), 0, lay.rows - 1));
    }
    let (y0, y1) = match (delta.dirty(), extra) {
        (Some((a, b)), Some(e)) => (a.min(e), b.max(e)),
        (Some((a, b)), None) => (a, b),
        (None, Some(e)) => (e, e),
        (None, None) => return None,
    };
    if y1 < y0 || y1 >= lay.rows {
        return None;
    }
    let (rx, ry, rw, rh) = lay.row_rect(y0);
    let h = (u32::from(y1) - u32::from(y0) + 1) * u32::from(rh);
    Some((scaled_rect(rx, ry, rw, h, scale), y0, y1))
}

// ================================================================================================
// guest 胶水（musl 侧）：verbose 文字面
// ================================================================================================

#[cfg(any(target_env = "musl", test))]
mod glue {
    use super::*;
    use alloc::boxed::Box;
    use berry_bootlog::follow_v2::{feed_with_prefix, PREFIX_BYTES};
    use berry_bootlog::{Face, FollowHdrV2, FOLLOW_V2_CPUS, FOLLOW_V2_HDR_BYTES};
    use berry_fbcon::render::PixelFormat;
    use berry_sys::{berry_clock_read, berry_telemetry_klog_follow_v2, CLOCK_MONOTONIC};
    use crate::bootface::{due, ns_to_ms, POLL_PERIOD_NS};

    /// 首读游标（见模块头「首读游标」注）。
    pub const KLOG_FIRST_CURSOR: u64 = 1;
    /// op=8 一次的数据上限：16 核 × 16 KiB = 256 KiB（内核满载面）。
    pub const KLOG_DATA_MAX: usize = 16 * 16 * 1024;
    /// op=8 缓冲长：头加数据。
    pub const KLOG_BUF_LEN: usize = FOLLOW_V2_HDR_BYTES + KLOG_BUF_DATA;
    const RING_BYTES: usize = berry_sys::KLOG_FOLLOW_V2_MAX / FOLLOW_V2_CPUS;
    const _: () = {
        assert!(FOLLOW_V2_CPUS == berry_sys::KLOG_FOLLOW_CPUS_V2);
        assert!(FOLLOW_V2_HDR_BYTES == berry_sys::KLOG_FOLLOW_V2_HDR);
        assert!(RING_BYTES <= KLOG_BUF_LEN);
    };
    /// `LAUNCH ok` 行（停绘判据一）。
    const LAUNCH_OK: &[u8] = b"LAUNCH ok";

    /// 文字面状态体（`Box` 常驻，分配次序在 band_cache 之后）。
    pub struct BootLog {
        face: Box<Face>,
        /// 格子版式：按「屏 ÷ 放大倍数」算（[`Layout::for_screen`]），像素量乘回 `scale` 才是屏上的位置。
        lay: Layout,
        /// 文字放大倍数（[`pick_scale`]）。
        scale: usize,
        stride_px: usize,
        w: usize,
        h: usize,
        fg: u32,
        bg: u32,
        buf: Box<[u8]>,
        cur: [u64; FOLLOW_V2_CPUS],
        last_poll_ns: u64,
        last_line_ns: u64,
        /// 心跳已画的秒数（u32::MAX = 未画）。
        hb_secs: u32,
        /// 心跳画过的屏幕行（u16::MAX = 无）。
        hb_row: u16,
        active: bool,
        saw_launch: bool,
        stop_why: Option<StopWhy>,
        /// 自证读数：首帧上屏行数、累计滚动行数、单次滚动或单轮最大耗时（毫秒）。
        pub rows_on: u16,
        pub scrolls: u32,
        pub max_ms: u32,
        /// 读口记账：调用次数 / 出错次数（出错只计数，照旧跟随）。
        pub polls: u32,
        pub poll_errs: u32,
        /// 首读 op=0 前缀（cur=1 的补首字节证据）；CPU0 首段进展前跨失败和忙回包保留。
        first_prefix: Option<[u8; PREFIX_BYTES]>,
    }

    impl BootLog {
        /// 起面：版式 → `Face::for_layout`（`Box`）→ op=8 缓冲（堆）→
        /// 先 `feed` 装载器日志，再首次 op=8（游标 [`KLOG_FIRST_CURSOR`]）→
        /// `feed_follow`。版式或面构造不成立、或堆不够 → `None`（不起面、照今天走）。
        pub fn new(w: usize, h: usize, stride_px: usize, fmt: PixelFormat, loader_log: &[u8], now_ns: u64) -> Option<BootLog> {
            let mut bl = Self::prepare(w, h, stride_px, fmt, loader_log, now_ns)?;
            let _ = bl.follow(now_ns);
            bl.rows_on = bl.face.shown();
            Some(bl)
        }

        // 与取样分开：宿主对同一条渲染路径重放 op=8 回包，不执行来宾系统调用。
        fn prepare(w: usize, h: usize, stride_px: usize, fmt: PixelFormat, loader_log: &[u8], now_ns: u64) -> Option<BootLog> {
            if w == 0 || h == 0 || w > u16::MAX as usize || h > u16::MAX as usize {
                return None;
            }
            let scale = pick_scale(w as u16, h as u16);
            let lay = Layout::for_screen((w / scale) as u16, (h / scale) as u16);
            let face = Box::new(Face::for_layout(&lay)?);
            // 显示服务只有 4 MiB 静态堆，宽幅帧缓存的带缓存先占
            // （门 = 堆 − 保留额，lib `BAND_CACHE_RESERVE` 给本面留了位置；2026-12-01
            // 前门等于整堆，1920 宽上这里分不到）——堆不够仍返回 `None`（不起
            // 文字面），不中止。
            let mut vbuf: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
            vbuf.try_reserve_exact(KLOG_BUF_LEN).ok()?;
            vbuf.resize(KLOG_BUF_LEN, 0);
            let buf = vbuf.into_boxed_slice();
            let mut bl = BootLog {
                face,
                lay,
                scale,
                stride_px,
                w,
                h,
                fg: fmt.pack(0xFF, 0xFF, 0xFF),
                bg: fmt.pack(0x00, 0x00, 0x00),
                buf,
                cur: [KLOG_FIRST_CURSOR; FOLLOW_V2_CPUS],
                last_poll_ns: now_ns,
                last_line_ns: 0,
                hb_secs: u32::MAX,
                hb_row: u16::MAX,
                active: true,
                saw_launch: false,
                stop_why: None,
                rows_on: 0,
                scrolls: 0,
                max_ms: 0,
                polls: 0,
                poll_errs: 0,
                first_prefix: None,
            };
            // 装载器日志（fbinfo 页内 +512；行尾在 BerryBoot 侧已规范成 LF）。
            if !loader_log.is_empty() {
                let d = bl.face.feed(loader_log);
                bl.note_delta(&d, now_ns);
            }
            Some(bl)
        }

        /// 一次 op=8 → `feed_follow_v2`；返回脏增量（出错 → `None`、计数）。
        fn follow(&mut self, now_ns: u64) -> Option<Delta> {
            self.last_poll_ns = now_ns;
            // 短请求给的是环尾；借用跟读缓冲取整环快照，只保存前缀。
            // 只在首轮取前缀；失败重试或 CPU0 忙回包时沿用同一份证据，
            // 直到 CPU0 消费数据或证据失效后清掉（cur=1 的首字节只在此时可补）。
            if self.first_prefix.is_none() && self.polls == 0 {
                let mut prefix = [0u8; PREFIX_BYTES];
                if berry_sys::berry_telemetry_klog_snapshot(
                    self.buf.as_mut_ptr(), RING_BYTES,
                ) >= PREFIX_BYTES as i32 {
                    prefix.copy_from_slice(&self.buf[..PREFIX_BYTES]);
                    self.first_prefix = Some(prefix);
                }
            }
            let hdr = FollowHdrV2::request(self.cur);
            self.buf[..FOLLOW_V2_HDR_BYTES].copy_from_slice(&hdr.to_bytes());
            let r = berry_telemetry_klog_follow_v2(self.buf.as_mut_ptr(), self.buf.len());
            self.consume(r, now_ns)
        }

        fn consume(&mut self, r: i32, now_ns: u64) -> Option<Delta> {
            let first = self.first_prefix.as_ref();
            self.polls += 1;
            if r < FOLLOW_V2_HDR_BYTES as i32 || r as usize > self.buf.len() {
                self.poll_errs += 1;
                return None;
            }
            let got = r as usize;
            let Some((d, rh)) = feed_with_prefix(&mut self.face, &self.buf[..got], first) else {
                self.poll_errs += 1;
                return None;
            };
            // 写者忙时 op=8 可以只返回头（甚至其他核的数据）。只有 CPU0
            // 仍在起点且证据有效才继续等；进展、回卷或 gap 都永久作废。
            if rh.n[0] != 0 || rh.cur[0] != KLOG_FIRST_CURSOR || rh.gap & 1 != 0
                || !(KLOG_FIRST_CURSOR..=RING_BYTES as u64).contains(&rh.pos[0])
            {
                self.first_prefix = None;
            }
            self.cur = rh.next_cursors();
            self.note_delta(&d, now_ns);
            Some(d)
        }

        /// 增量记账：新行时刻、滚动计数、`LAUNCH ok` 行（只看环尾新推入的行）。
        fn note_delta(&mut self, d: &Delta, now_ns: u64) {
            if d.has_new() {
                self.last_line_ns = now_ns;
            }
            self.scrolls = self.scrolls.saturating_add(d.scrolled);
            if d.has_new() && !self.saw_launch {
                let n = self.face.ring_len();
                let k = (d.new_rows as usize).min(n).min(64);
                for i in 1..=k {
                    let row = self.face.ring_row(n - i);
                    if row_is_marker(&row, LAUNCH_OK) {
                        self.saw_launch = true;
                        break;
                    }
                }
            }
        }

        fn note_ms(&mut self, elapsed_ns: u64) {
            let ms = ns_to_ms(elapsed_ns);
            if ms > self.max_ms {
                self.max_ms = ms;
            }
        }

        /// 画屏幕行 `[y0, y1]`（含两端；越 `shown` 的行是空行、只铺底）。
        fn paint_rows(&mut self, fb: &mut [u32], y0: u16, y1: u16) {
            let lay = self.lay;
            let (scale, stride_px, w, h, fg, bg) = (self.scale, self.stride_px, self.w, self.h, self.fg, self.bg);
            for y in y0..=y1 {
                let row = self.face.row(y);
                let (_, ry, _, _) = lay.row_rect(y);
                paint_row(fb, stride_px, w, h, lay.x0 as usize * scale, ry as usize * scale, &row, fg, bg, lay.cols as usize, scale);
            }
        }

        /// 首帧：整屏铺黑，再把可见窗口的行画进去；返回整幅矩形。
        pub fn first_frame(&mut self, fb: &mut [u32]) -> gp::Rect {
            fill_rect_px(fb, self.stride_px, self.w, self.h, 0, 0, self.w, self.h, self.bg);
            let shown = self.face.shown();
            if shown > 0 {
                self.paint_rows(fb, 0, shown - 1);
            }
            self.hb_row = u16::MAX;
            self.hb_secs = u32::MAX;
            gp::Rect { x: 0, y: 0, w: self.w as u32, h: self.h as u32 }
        }

        /// 跟随一拍（环顶 16 毫秒节流）：读口 → `feed_follow` 得脏行区间；滚动了
        /// 就整幅搬一次（memmove）再画新增行带（旧心跳那一行随之重画），没滚动
        /// 就只画脏行；返回本轮要推的矩形（`None` = 未到点、无新字节或读口出错）。
        pub fn poll(&mut self, now_ns: u64, fb: &mut [u32]) -> Option<gp::Rect> {
            if !self.active || !due(self.last_poll_ns, now_ns, POLL_PERIOD_NS) {
                return None;
            }
            let t0 = now_ns;
            let d = self.follow(now_ns)?;
            let rect = self.repaint(fb, d)?;
            let mut end = 0u64;
            if berry_clock_read(CLOCK_MONOTONIC, &mut end) == 0 {
                self.note_ms(end.saturating_sub(t0));
            }
            Some(rect)
        }

        fn repaint(&mut self, fb: &mut [u32], d: Delta) -> Option<gp::Rect> {
            let scrolled = d.scrolled > 0;
            // 没有新行上屏（只有被过滤的行或半行）：不画、心跳原样留着
            // （心跳的秒数推进归 `heartbeat`）。
            if !scrolled && d.dirty().is_none() {
                return None;
            }
            let hb = if self.hb_row != u16::MAX { Some(self.hb_row) } else { None };
            let (rect, y0, y1) = dirty_rect(&d, &self.lay, hb, self.scale)?;
            let hb_cleared = self.hb_row != u16::MAX || scrolled;
            let s = u16::try_from(d.scrolled).unwrap_or(u16::MAX);
            if scrolled {
                scroll_up_from(
                    fb,
                    self.stride_px,
                    self.h,
                    self.lay.y0 as usize * self.scale,
                    s as usize,
                    self.bg,
                    self.scale,
                );
            }
            let (a, b) = if scrolled {
                // 搬完后，新增行可能多于实际滚动行数：底部空行和本轮新行都要
                // 重画；旧心跳上移后的位置也必须并入脏带。
                let shown = self.face.shown();
                if shown == 0 {
                    return None;
                }
                let added = d.new_rows.min(u32::from(shown)) as u16;
                let mut lo = shown - added;
                if self.hb_row != u16::MAX {
                    lo = lo.min(self.hb_row.saturating_sub(s));
                }
                (lo, shown - 1)
            } else {
                (y0, y1)
            };
            self.paint_rows(fb, a, b);
            if hb_cleared {
                self.hb_row = u16::MAX;
                self.hb_secs = u32::MAX;
            }
            Some(rect)
        }

        /// 心跳：距上一新行超过 1 秒时在末行或下一空行右端画 `waiting <最近服务> <秒>s`
        /// （文字形态的等待指示；不进串口）；秒数变了才重画。返回要推的行带。
        pub fn heartbeat(&mut self, now_ns: u64, fb: &mut [u32]) -> Option<gp::Rect> {
            if !self.active || !heartbeat_due(self.last_line_ns, now_ns) {
                return None;
            }
            if self.face.last_svc().is_empty() {
                return None;
            }
            let secs = heartbeat_secs(self.last_line_ns, now_ns);
            if secs == self.hb_secs {
                return None;
            }
            let shown = self.face.shown();
            if shown == 0 {
                return None;
            }
            let last = shown - 1;
            let mut tmp = [0u8; 40];
            let n = self.face.heartbeat(&mut tmp, secs)?;
            let lay = self.lay;
            let scale = self.scale;
            // 格数包含宽字尾格。先按格判空，再转换到像素；不能把 x 像素当列号。
            let target = if n > usize::from(lay.cols) {
                None
            } else if self.face.row(last).n() <= lay.cols - n as u16 {
                Some(last)
            } else {
                (shown < lay.rows).then_some(shown)
            };
            let old = (self.hb_row != u16::MAX).then_some(self.hb_row);
            self.hb_secs = secs;
            self.hb_row = target.unwrap_or(u16::MAX);
            // 秒数增加了一位时可能放不下；仍要传输擦除旧心跳的脏行。
            let (a, b) = match (old, target) {
                (None, None) => return None,
                (Some(i), None) | (None, Some(i)) => (i, i),
                (Some(i), Some(j)) => (i.min(j), i.max(j)),
            };
            self.paint_rows(fb, a, b);
            if let Some(y) = target {
                let x = lay.right_align_x(n as u16) as usize * scale;
                let (_, ry, _, _) = lay.row_rect(y);
                paint_ascii(fb, self.stride_px, self.w, self.h, x, ry as usize * scale, &tmp[..n], self.fg, scale);
            }
            let (rx, ry0, rw, rh) = lay.row_rect(a);
            let height = (u32::from(b) - u32::from(a) + 1) * u32::from(rh);
            Some(scaled_rect(rx, ry0, rw, height, scale))
        }

        /// 停绘（`LAUNCH ok` 行或第一张整幅 present，先到者）。
        pub fn stop(&mut self, why: StopWhy) {
            self.active = false;
            if self.stop_why.is_none() {
                self.stop_why = Some(why);
            }
        }

        /// 按两个停绘条件裁决并执行；返回本次停绘的原因（已停或未停 → `None`）。
        pub fn stop_if_due(&mut self, presented: bool) -> Option<StopWhy> {
            let why = first_stop(self.saw_launch, presented)?;
            if !self.active {
                return None;
            }
            self.stop(why);
            Some(why)
        }

        pub fn active(&self) -> bool {
            self.active
        }

        pub fn saw_launch(&self) -> bool {
            self.saw_launch
        }

        pub fn stop_why(&self) -> Option<StopWhy> {
            self.stop_why
        }

        /// 下次该醒的时刻（服务环 deadline 臂）：距上次读口一个节流周期。
        pub fn next_poll_ns(&self) -> u64 {
            self.last_poll_ns.saturating_add(POLL_PERIOD_NS)
        }

        /// 自证行 `rows=N` 的 N（可见窗口行数）。
        pub fn rows(&self) -> u16 {
            self.face.shown()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn incremental_crossing_matches_full_repaint() {
            for (w, h, rows) in [(1920, 1080, 32), (1088, 1920, 59), (800, 600, 36)] {
                for (before, add) in [(rows - 2, 4), (rows - 2, 2), (rows, 4), (1, rows + 5)] {
                    let lines = "row\n".repeat(before);
                    let mut b = BootLog::prepare(w, h, w, PixelFormat::Rgbx, lines.as_bytes(), 1).unwrap();
                    let mut inc = vec![0; w * h];
                    b.first_frame(&mut inc);
                    let d = b.face.feed("A中B\n".repeat(add).as_bytes());
                    assert_eq!(d.new_rows, add as u32);
                    assert_eq!(d.scrolled as usize, (before + add).saturating_sub(rows));
                    b.repaint(&mut inc, d).unwrap();
                    let mut full = vec![0; inc.len()];
                    b.first_frame(&mut full);
                    assert_eq!(
                        inc.iter().zip(&full).position(|(a, b)| a != b),
                        None,
                        "{w}x{h} {before}+{add}"
                    );
                }
            }
        }

        #[test]
        fn heartbeat_respects_text_and_clears_stale_overlay() {
            // 66 columns: the 15-column heartbeat fits at 9s but not at 10s.
            let (w, h) = (1088, 672);
            let lines = format!("{}vblk: {}中\n", "row\n".repeat(19), "x".repeat(43));
            let mut b = BootLog::prepare(w, h, w, PixelFormat::Rgbx, lines.as_bytes(), 1).unwrap();
            let mut fb = vec![0; w * h];
            b.first_frame(&mut fb);
            let text = fb.clone();
            b.heartbeat(9_000_000_001, &mut fb).unwrap();
            assert!(fb != text);
            b.heartbeat(10_000_000_001, &mut fb).unwrap();
            assert!(
                fb == text,
                "old heartbeat must disappear without covering the final wide cell"
            );
            assert!(b.heartbeat(11_000_000_001, &mut fb).is_none());
            let line = format!("vblk: {}\n", "x".repeat(60));
            let mut b = BootLog::prepare(w, h, w, PixelFormat::Rgbx, line.as_bytes(), 1).unwrap();
            b.first_frame(&mut fb);
            let original = fb.clone();
            let rect = b.heartbeat(1_000_000_001, &mut fb).unwrap();
            assert_eq!(rect.y, 48);
            assert_eq!(&fb[..w * 48], &original[..w * 48]);
            let d = b.face.feed(b"next\n");
            b.repaint(&mut fb, d).unwrap();
            let mut full = vec![0; fb.len()];
            b.first_frame(&mut full);
            assert!(fb == full);
        }

        #[test]
        fn cpu0_prefix_waits_for_progress_not_just_success() {
            let title = b"BerryOS boot line with a long enough overlapping snapshot\n";
            for case in 0..4 {
                let mut b = BootLog::prepare(800, 600, 800, PixelFormat::Rgbx, &[], 1).unwrap();
                b.first_prefix = Some(title[..PREFIX_BYTES].try_into().unwrap());
                assert!(b.consume(-1, 2).is_none());
                assert!(b.first_prefix.is_some());
                let mut hdr = FollowHdrV2::request(b.cur);
                hdr.pos[0] = title.len() as u64;
                match case {
                    1 => hdr.gap = 1,
                    2 => hdr.pos[0] = RING_BYTES as u64 + 1,
                    3 => hdr.cur[0] = 2,
                    _ => {}
                }
                b.buf[..FOLLOW_V2_HDR_BYTES].copy_from_slice(&hdr.to_bytes());
                b.consume(FOLLOW_V2_HDR_BYTES as i32, 3).unwrap();
                assert_eq!(b.first_prefix.is_some(), case == 0);
                if case != 0 {
                    continue;
                }
                hdr.n[0] = (title.len() - 1) as u32;
                hdr.cur[0] = hdr.pos[0];
                let len = FOLLOW_V2_HDR_BYTES + title.len() - 1;
                b.buf[..FOLLOW_V2_HDR_BYTES].copy_from_slice(&hdr.to_bytes());
                b.buf[FOLLOW_V2_HDR_BYTES..len].copy_from_slice(&title[1..]);
                b.consume(len as i32, 4).unwrap();
                assert!(b.first_prefix.is_none());
                assert_eq!(b.face.row(0).cells(), &title[..title.len() - 1]);
            }
        }
    }
}

#[cfg(any(target_env = "musl", test))]
pub use glue::{BootLog, KLOG_BUF_LEN, KLOG_DATA_MAX, KLOG_FIRST_CURSOR};

#[cfg(test)]
mod tests {
    use super::*;
    use berry_bootlog::Face;

    /// 停绘条件：都没发生不停；两个同时发生时优先 present。
    #[test]
    fn first_stop_prefers_present_and_handles_none() {
        assert_eq!(first_stop(false, false), None);
        assert_eq!(first_stop(true, false), Some(StopWhy::Launch));
        assert_eq!(first_stop(false, true), Some(StopWhy::Present));
        assert_eq!(first_stop(true, true), Some(StopWhy::Present));
        assert_eq!(StopWhy::Launch.label(), "launch");
        assert_eq!(StopWhy::Present.label(), "present");
    }

    /// 心跳：从未有新行不到点；1 秒整到点；秒数向下取整。
    #[test]
    fn heartbeat_due_and_secs() {
        assert!(!heartbeat_due(0, 99_999_999_999));
        assert!(!heartbeat_due(5_000_000_000, 5_999_999_999));
        assert!(heartbeat_due(5_000_000_000, 6_000_000_000));
        assert_eq!(heartbeat_secs(5_000_000_000, 6_199_999_999), 1);
        assert_eq!(heartbeat_secs(5_000_000_000, 14_999_999_999), 9);
        assert_eq!(HEARTBEAT_AFTER_NS, 1_000_000_000);
    }

    /// 行文本判等：面里喂三行，`LAUNCH ok` 恰等于模式；带前后缀、大小写不同
    /// 都不等；空模式不等。
    #[test]
    fn row_is_marker_matches_exact_line() {
        let mut f = Face::new(40, 10, 16).unwrap();
        f.feed(b"launcher: up\nLAUNCH ok\nLAUNCH ok2\nlaunch ok\n");
        assert_eq!(f.ring_len(), 4);
        assert!(row_is_marker(&f.ring_row(1), b"LAUNCH ok"));
        assert!(!row_is_marker(&f.ring_row(0), b"LAUNCH ok"));
        assert!(!row_is_marker(&f.ring_row(2), b"LAUNCH ok"));
        assert!(!row_is_marker(&f.ring_row(3), b"LAUNCH ok"));
        assert!(!row_is_marker(&f.ring_row(1), b""));
        assert!(!row_is_marker(&f.ring_row(1), b"LAUNCH"));
    }

    fn px(fb: &[u32], stride: usize, x: usize, y: usize) -> u32 {
        fb[y * stride + x]
    }

    /// 像素画家 ASCII：一行 `AB` 画出来逐像素等于 berry-fbcon 字形位图（MSB =
    /// 最左列），格外是底色，右边距不写。
    #[test]
    fn paint_row_ascii_matches_fbcon_font() {
        let (w, h, stride) = (64usize, 16usize, 64usize);
        let mut fb = vec![0xDEAD_BEEFu32; stride * h];
        let mut f = Face::new(8, 1, 4).unwrap();
        f.feed(b"AB\n");
        let row = f.row(0);
        assert_eq!(row.n, 2);
        paint_row(&mut fb, stride, w, h, 0, 0, &row, 0xFF00_FFFF, 0xFF00_0000, 4, 1);
        let ga = confont::ascii(b'A').unwrap();
        let gb = confont::ascii(b'B').unwrap();
        let mut ink = 0usize;
        for y in 0..16 {
            for x in 0..8 {
                let want = if ga[y] & (0x80 >> x) != 0 { 0xFF00_FFFF } else { 0xFF00_0000 };
                assert_eq!(px(&fb, stride, x, y), want, "A @{},{}", x, y);
                let want = if gb[y] & (0x80 >> x) != 0 { 0xFF00_FFFF } else { 0xFF00_0000 };
                assert_eq!(px(&fb, stride, 8 + x, y), want, "B @{},{}", x, y);
            }
        }
        // 第 3、4 格（cols=4）铺底；第 5 格起（边距外）原样。
        for y in 0..16 {
            for x in 16..32 {
                assert_eq!(px(&fb, stride, x, y), 0xFF00_0000);
            }
            for x in 32..64 {
                assert_eq!(px(&fb, stride, x, y), 0xDEAD_BEEF);
            }
        }
        // 行数与字形置位数一致性：墨迹像素数 = 两字形置位数之和。
        for y in 0..16 {
            for x in 0..16 {
                if px(&fb, stride, x, y) == 0xFF00_FFFF {
                    ink += 1;
                }
            }
        }
        let bits = |g: &[u8; 16]| g.iter().map(|b| b.count_ones() as usize).sum::<usize>();
        assert_eq!(ink, bits(ga) + bits(gb));
        let _ = confont::GLYPH_H;
    }

    /// 像素画家宽字：CJK 一字占两格（16 像素），墨迹全落在前 16 列内、第二格
    /// 没有被当成独立格再画一遍；窄非 ASCII 走 bootlog 窄位图。
    #[test]
    fn paint_row_wide_glyph_occupies_two_cells() {
        let (w, h, stride) = (64usize, 16usize, 64usize);
        let mut fb = vec![0u32; stride * h];
        let mut f = Face::new(8, 1, 4).unwrap();
        f.feed("分\n".as_bytes());
        let row = f.row(0);
        assert_eq!(row.n, 2, "宽字占两格");
        assert!(row.is_wide_at(0));
        paint_row(&mut fb, stride, w, h, 0, 0, &row, 1, 0, 4, 1);
        let mut xs = (0..64).filter(|&x| (0..16).any(|y| px(&fb, stride, x, y) == 1)).collect::<Vec<_>>();
        assert!(!xs.is_empty(), "宽字应有墨");
        assert!(xs.iter().all(|&x| x < 16), "墨迹须在前 16 列：max={:?}", xs.iter().max());
        xs.clear();
        let _ = &mut xs;
        // 窄非 ASCII：`•`（bootlog 合成的 8×16 窄形）占一格。
        let mut f2 = Face::new(8, 1, 4).unwrap();
        f2.feed("\u{2022}\n".as_bytes());
        let r2 = f2.row(0);
        assert_eq!(r2.n, 1);
        assert!(!r2.is_wide_at(0));
        let mut fb2 = vec![0u32; stride * h];
        paint_row(&mut fb2, stride, w, h, 0, 0, &r2, 7, 0, 4, 1);
        let ink2 = (0..64 * 16).filter(|&i| fb2[i] == 7).count();
        assert!(ink2 > 0);
        assert!((0..stride * 16).all(|i| fb2[i] != 7 || i % stride < 8), "窄形墨迹须在前 8 列");
    }

    /// 整幅滚动：像素行 y 带值 y+1；滚一行（16 像素）后像素行 y 带 y+17、底部
    /// 16 像素行铺底；零行不动；切片短了不动。
    #[test]
    fn scroll_up_moves_and_clears_bottom() {
        let (stride, h) = (8usize, 32usize);
        let mut fb: Vec<u32> = (0..stride * h).map(|i| (i / stride) as u32 + 1).collect();
        scroll_up(&mut fb, stride, h, 1, 0xFF, 1);
        for y in 0..16 {
            assert!(fb[y * stride..(y + 1) * stride].iter().all(|&v| v == (y + 17) as u32), "y={y}");
        }
        for y in 16..32 {
            assert!(fb[y * stride..(y + 1) * stride].iter().all(|&v| v == 0xFF), "y={y}");
        }
        // 两行一滚 = 32 像素 = 整屏：全铺底。
        let mut fb: Vec<u32> = (0..stride * h).map(|i| (i / stride) as u32 + 1).collect();
        scroll_up(&mut fb, stride, h, 2, 0xFF, 1);
        assert!(fb.iter().all(|&v| v == 0xFF));
        // 行数超过屏高：夹到整屏，全铺底、不越界。
        let mut fb: Vec<u32> = (0..stride * h).map(|i| (i / stride) as u32 + 1).collect();
        scroll_up(&mut fb, stride, h, 9, 0xFF, 1);
        assert!(fb.iter().all(|&v| v == 0xFF));
        let snap = fb.clone();
        scroll_up(&mut fb, stride, h, 0, 0xFF, 1);
        assert_eq!(fb, snap);
        let mut short = vec![1u32; 10];
        scroll_up(&mut short, stride, h, 1, 0xFF, 1);
        assert_eq!(short, vec![1u32; 10]);
        // 放大一倍：一行 32 像素——滚一行后像素行 y 带值 y+33，底部 32 行铺底。
        let h2 = 64usize;
        let mut fb: Vec<u32> = (0..stride * h2).map(|i| (i / stride) as u32 + 1).collect();
        scroll_up(&mut fb, stride, h2, 1, 0xFF, 2);
        for y in 0..32 {
            assert!(fb[y * stride..(y + 1) * stride].iter().all(|&v| v == (y + 33) as u32), "y={y}");
        }
        for y in 32..64 {
            assert!(fb[y * stride..(y + 1) * stride].iter().all(|&v| v == 0xFF), "y={y}");
        }
    }

    /// 脏区：滚动了整幅（并给整窗行带）；没滚动取脏行带（行带几何 = 版式
    /// row_rect）；擦旧心跳的行并进去；无脏 → None。
    #[test]
    fn dirty_rect_full_on_scroll_else_band() {
        let lay = Layout::for_screen(1088, 1920);
        assert_eq!((lay.cols, lay.rows), (134, 119));
        let d = Delta { new_rows: 3, scrolled: 2, dirty_y0: 0, dirty_y1: 118, hidden: 0, lines: 3 };
        let (r, y0, y1) = dirty_rect(&d, &lay, None, 1).unwrap();
        assert_eq!((r.x, r.y, r.w, r.h), (0, 0, 1088, 1920));
        assert_eq!((y0, y1), (0, 118));
        let d = Delta { new_rows: 2, scrolled: 0, dirty_y0: 40, dirty_y1: 41, hidden: 1, lines: 3 };
        let (r, y0, y1) = dirty_rect(&d, &lay, None, 1).unwrap();
        let (_, ry, rw, rh) = lay.row_rect(40);
        assert_eq!((r.x, r.y, r.w, r.h), (8, ry as u32, rw as u32, (2 * rh) as u32));
        assert_eq!((y0, y1), (40, 41));
        // 旧心跳在第 10 行 → 并成 10..=41。
        let (r, y0, y1) = dirty_rect(&d, &lay, Some(10), 1).unwrap();
        let (_, ry10, _, _) = lay.row_rect(10);
        assert_eq!((r.y, r.h), (ry10 as u32, (32 * 16) as u32));
        assert_eq!((y0, y1), (10, 41));
        assert_eq!(dirty_rect(&Delta::default(), &lay, None, 1), None);
        let (_, _, y1) = dirty_rect(&Delta::default(), &lay, Some(5), 1).unwrap();
        assert_eq!(y1, 5);
        // 放大一倍：同一份增量在折半版式上，矩形各量乘二。
        let lay2 = Layout::for_screen(544, 960);
        assert_eq!((lay2.cols, lay2.rows), (66, 59));
        let (r, y0, y1) = dirty_rect(&d, &lay2, None, 2).unwrap();
        let (_, ry, rw, rh) = lay2.row_rect(40);
        assert_eq!((r.x, r.y, r.w, r.h), (16, ry as u32 * 2, rw as u32 * 2, (2 * rh) as u32 * 2));
        assert_eq!((y0, y1), (40, 41));
        let (r, _, _) = dirty_rect(&Delta { new_rows: 3, scrolled: 2, dirty_y0: 0, dirty_y1: 58, hidden: 0, lines: 3 }, &lay2, None, 2).unwrap();
        assert_eq!((r.x, r.y, r.w, r.h), (0, 0, 1088, 1920));
    }

    /// 放大倍数：手机那一路竖屏（1088×1920）、平板（1536×2048）、全高清横屏（1920×1080）、
    /// 1280×800 放大一倍；800×600、960×640、640×480 与小窗口不放大。
    #[test]
    fn pick_scale_doubles_on_large_screens_only() {
        for (w, h) in [(1088u16, 1920u16), (1080, 1920), (1536, 2048), (1920, 1080), (1280, 800), (992, 672), (1440, 2560)] {
            assert_eq!(pick_scale(w, h), 2, "{}×{}", w, h);
        }
        for (w, h) in [(800u16, 600u16), (640, 480), (960, 640), (1024, 600), (991, 1920), (1088, 671), (320, 240)] {
            assert_eq!(pick_scale(w, h), 1, "{}×{}", w, h);
        }
        // 放大一倍的屏上折半版式排得下 60 列 20 行。
        let half = Layout::for_screen(992 / 2, 672 / 2);
        assert_eq!((half.cols, half.rows), (60, 20));
    }

    #[test]
    fn native_large_mixed_row_matches_coverage_and_centered_cjk() {
        let mut f = Face::new(8, 1, 4).unwrap();
        // 按字节分段，确保 ï 通过扩展表命中而非依靠启动日志的旧子集。
        for &b in b"A\xc3\xa9\xe4\xb8\xad\xc3\xaf\n" { f.feed(&[b]); }
        assert_eq!(f.row(0).n(), 5);
        let (stride, sentinel) = (91usize, 0xdead_beef);
        let mut fb = vec![sentinel; stride * 34];
        paint_row(&mut fb, stride, 87, 34, 3, 1, &f.row(0), 0xffffff, 0, 5, 2);
        let ink = confont::large_wide('中' as u32).unwrap();
        let mut partial = false;
        for y in 0..34 {
            for x in 0..stride {
                let actual = fb[y * stride + x];
                if !(3..83).contains(&x) || !(1..33).contains(&y) {
                    assert_eq!(actual, sentinel);
                    continue;
                }
                let (x, y) = (x - 3, y - 1);
                let expected = if (32..64).contains(&x) {
                    if (34..62).contains(&x) && (2..30).contains(&y) {
                        let bit = (y - 2) * 28 + (x - 34);
                        if ink[bit / 8] & (128 >> (bit % 8)) != 0 { 0xffffff } else { 0 }
                    } else { 0 }
                } else {
                    let cp = match x / 16 { 0 => 0x41, 1 => 0xe9, _ => 0xef };
                    let bits = confont::large_narrow(cp).unwrap();
                    let a = (bits[y * 8 + x % 16 / 2] >> (4 * (1 - x % 2))) & 15;
                    partial |= a > 0 && a < 15;
                    a as u32 * 0x111111
                };
                assert_eq!(actual, expected, "pixel ({x}, {y})");
            }
        }
        assert!(partial);
    }

    #[test]
    fn large_heartbeat_blends_over_existing_pixels_for_all_ascii() {
        let fg = 0x00eb_5123u32;
        let mut touched = [false; 16];
        for ch in b' '..=b'~' {
            let mut fb = [0u32; 512];
            for (i, dst) in fb.iter_mut().enumerate() { *dst = 0x0024_739c ^ i as u32; }
            let before = fb;
            paint_ascii(&mut fb, 16, 16, 32, 0, 0, &[ch], fg, 2);
            let glyph = confont::large_narrow(ch as u32).unwrap();
            for (i, p) in fb.iter().enumerate() {
                let a = (glyph[i / 2] >> (4 * (1 - i % 2))) & 15;
                touched[a as usize] = true;
                let mut want = 0;
                for shift in [0, 8, 16] {
                    let delta = ((fg >> shift) & 255u32) as i32 - ((before[i] >> shift) & 255u32) as i32;
                    let value = ((before[i] >> shift) & 255u32) as i32 * 15 + delta * a as i32;
                    want |= (((value + 7) / 15) as u32) << shift;
                }
                assert_eq!(*p, want, "ASCII {ch} pixel {i}");
            }
        }
        assert!(touched.iter().all(|seen| *seen));
    }

    #[test]
    fn ascii_overlay_ignores_control_and_non_ascii_bytes() {
        for scale in [1, 2] {
            let mut fb = [0x123456; 64 * 32];
            paint_ascii(&mut fb, 64, 64, 32, 0, 0, b"\x1b\x7f\xe9\xff", 0xffffff, scale);
            assert!(fb.iter().all(|&p| p == 0x123456));
        }
    }

    #[test]
    fn missing_native_glyphs_keep_their_single_cell_double() {
        let mut f = Face::new(4, 1, 4).unwrap();
        f.feed(b"\xe2\x80\xa2\xe2\x8b\x84\xe2\x96\xa1\xf0\x9f\xab\x90\n");
        assert_eq!(f.row(0).n(), 4);
        let mut small = [0u32; 32 * 16];
        let mut big = [0u32; 64 * 32];
        paint_row(&mut small, 32, 32, 16, 0, 0, &f.row(0), 9, 0, 4, 1);
        paint_row(&mut big, 64, 64, 32, 0, 0, &f.row(0), 9, 0, 4, 2);
        for y in 0..32 {
            for x in 0..64 { assert_eq!(big[y * 64 + x], small[y / 2 * 32 + x / 2]); }
        }
    }

    #[test]
    fn large_rows_clip_to_dirty_band_and_short_stride() {
        let mut f = Face::new(4, 1, 4).unwrap();
        f.feed("中文\n".as_bytes());
        let mut fb = vec![0xabc; 72 * 32];
        paint_row(&mut fb, 72, 64, 32, 5, 0, &f.row(0), 1, 0, 1, 2);
        for row in fb.chunks_exact(72) {
            assert!(row[..5].iter().chain(&row[21..]).all(|&p| p == 0xabc));
        }
        let mut short = [0x1234; 67];
        paint_row(&mut short, 0, 0, 32, 0, 0, &f.row(0), 9, 0, 2, 2);
        paint_ascii(&mut short, 15, 16, 32, 0, 0, b"A", 9, 2);
        paint_ascii(&mut short, 16, 16, usize::MAX, 0, usize::MAX - 1, b"A", 9, 2);
        assert_eq!(short, [0x1234; 67]);
        paint_row(&mut short, 32, 32, 32, 0, 0, &f.row(0), 9, 0, 2, 2);
        assert_eq!(&short[64..], &[0x1234; 3]);
    }

    /// 自证行前缀：小写 ASCII、空格与等号、不带 ` ok`；拼接后的整行同样。
    #[test]
    fn cert_lines_are_lowercase_kebab_without_ok() {
        let lines = [
            format!("{LINE_ON}{}", 119),
            format!("{LINE_OFF}{} rows={} scrolls={} max_ms={}", WHY_LAUNCH, 119, 13, 8),
            format!("{LINE_OFF}{} rows={} scrolls={} max_ms={}", WHY_PRESENT, 60, 0, 0),
        ];
        for l in &lines {
            assert!(l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b' ' || b == b'=' || b == b'_'), "{l}");
            assert!(!l.contains(" ok"), "{l}");
            assert!(l.starts_with("bootlog face "), "{l}");
        }
        assert_eq!(lines[0], "bootlog face on rows=119");
        assert_eq!(lines[1], "bootlog face off why=launch rows=119 scrolls=13 max_ms=8");
    }

    /// 矩形填色越界与短切片守卫：x0/y0 超屏界、宽高加法溢出、切片短于整帧都不 panic。
    #[test]
    fn fill_rect_px_skips_out_of_bounds_and_short_slice() {
        let mut fb = vec![0xA5A5_A5A5u32; 16 * 16];
        let snap = fb.clone();
        // x0 > w_px：旧实现 x1 = w_px < x0，切片反转 panic。
        fill_rect_px(&mut fb, 16, 16, 16, 18, 0, 4, 4, 0x1111_1111);
        assert_eq!(fb, snap, "x0 out of w_px must be a no-op");
        // x0 == w_px 与 y0 >= h_px：同样不动。
        fill_rect_px(&mut fb, 16, 16, 16, 16, 0, 4, 4, 0x1111_1111);
        fill_rect_px(&mut fb, 16, 16, 16, 0, 16, 4, 4, 0x1111_1111);
        assert_eq!(fb, snap, "boundary x0/y0 must be a no-op");
        // 宽高加法接近 usize::MAX：饱和裁到屏界，不溢出 panic。
        fill_rect_px(&mut fb, 16, 16, 16, 12, 12, usize::MAX, usize::MAX, 0x2222_2222);
        for y in 0..16 {
            for x in 0..16 {
                let want = if x >= 12 && y >= 12 { 0x2222_2222 } else { 0xA5A5_A5A5 };
                assert_eq!(fb[y * 16 + x], want, "clamp ({x},{y})");
            }
        }
        // 短切片：不 panic。
        let mut short = vec![0x3333_3333u32; 10];
        fill_rect_px(&mut short, 16, 16, 16, 0, 0, 16, 16, 0x4444_4444);
    }

    /// 像素画家两处不 panic：2 倍放大下字形跨过右缘（每个墨点经 `fill_rect_px`，起点可落在
    /// 屏外）；1 倍下切片短于整帧（`paint_bits` 直写够不着的像素跳过）。
    #[test]
    fn paint_row_and_ascii_clip_right_edge_and_guard_short_fb() {
        // 2 倍放大：'A' 画在 x=8 跨 8..24，屏宽只有 20——右缘外的墨点起点 ≥ w_px。
        let (w, h, stride) = (20usize, 32usize, 20usize);
        let mut fb = vec![0x5555_5555u32; stride * h];
        let mut f = Face::new(4, 1, 4).unwrap();
        f.feed(b"AB\n");
        let row = f.row(0);
        paint_row(&mut fb, stride, w, h, 8, 0, &row, 0xFFFF_FFFF, 0x0000_0000, 2, 2);
        // 左边距（调用的铺底矩形之外）原样；可见的 8..20 一带铺了底色也有墨。
        assert!((0..h).all(|y| (0..8).all(|x| fb[y * stride + x] == 0x5555_5555)), "left margin untouched");
        assert!((0..h).any(|y| (8..20).any(|x| fb[y * stride + x] == 0xFFFF_FFFF)), "visible ink drawn");
        assert!((0..h).all(|y| (8..20).all(|x| fb[y * stride + x] != 0x5555_5555)), "row band filled with bg or ink");
        // paint_ascii 2 倍跨右缘：'H' 在 0..16、'I' 在 16..32，只画得下 0..20。
        let mut fb2 = vec![0u32; stride * h];
        paint_ascii(&mut fb2, stride, w, h, 0, 0, b"HI", 0xAAAA_AAAA, 2);
        assert!(fb2.iter().any(|&p| p == 0xAAAA_AAAA), "ascii visible ink drawn");
        // 1 倍短切片：只有 10 个像素，'B' 的墨点全在切片之外——跳过，不 panic、不写越界。
        let mut short = vec![0x7777_7777u32; 10];
        paint_ascii(&mut short, 64, 64, 16, 0, 0, b"AB", 0xFFFF_FFFF, 1);
        assert_eq!(short.len(), 10, "short slice untouched in length");
        assert!(short.iter().any(|&p| p == 0x7777_7777), "short slice still addressable");
    }

    #[test]
    fn zero_scale_never_draws_or_reports_damage() {
        let mut face = Face::new(4, 1, 4).unwrap();
        let delta = face.feed(b"A\n");
        let mut fb = [3; 16 * 16];
        paint_ascii(&mut fb, 16, 16, 16, 0, 0, b"A", 7, 0);
        paint_row(&mut fb, 16, 16, 16, 0, 0, &face.row(0), 7, 0, 2, 0);
        assert_eq!(fb, [3; 16 * 16]);
        assert!(dirty_rect(&delta, &Layout::for_screen(128, 96), Some(0), 0).is_none());
    }

    #[test]
    fn rectangle_fill_preserves_padding_and_rejects_invalid_stride() {
        let mut fb = [3; 12];
        fill_rect_px(&mut fb, 4, 3, 3, 1, 0, 2, 2, 7);
        assert_eq!(fb, [3, 7, 7, 3, 3, 7, 7, 3, 3, 3, 3, 3]);
        let before = fb;
        fill_rect_px(&mut fb, 4, 5, 3, 0, 0, 5, 2, 9);
        assert_eq!(fb, before);
    }

    /// 文本区上滚保留顶边距：第 0 行起在 y0=MARGIN_Y*scale，上滚时不能把旧第 0 行下半截
    /// 搬进 [0, top_px) 的顶边距里。
    #[test]
    fn scroll_up_from_preserves_top_margin_and_shifts_text_region() {
        let (stride, h, top_px, bg) = (16usize, 64usize, 8usize, 0x0000_0000u32);
        let mut fb = vec![bg; stride * h];
        // 顶边距 0..8 为 bg；第 0/1/2 行分别在 8..24 / 24..40 / 40..56；底边距 56..64 为 bg。
        fb[8 * stride..24 * stride].fill(0x1111_1111);
        fb[24 * stride..40 * stride].fill(0x2222_2222);
        fb[40 * stride..56 * stride].fill(0x3333_3333);
        scroll_up_from(&mut fb, stride, h, top_px, 1, bg, 1);
        // 顶边距 0..8 保持 bg（旧整幅 scroll_up 会把 16..24 的 0x1111_1111 搬进 0..8）。
        assert!(fb[0..8 * stride].iter().all(|&v| v == bg), "top margin stays clean");
        assert!(fb[8 * stride..24 * stride].iter().all(|&v| v == 0x2222_2222), "row 1 -> row 0");
        assert!(fb[24 * stride..40 * stride].iter().all(|&v| v == 0x3333_3333), "row 2 -> row 1");
        assert!(fb[40 * stride..64 * stride].iter().all(|&v| v == bg), "bottom cleared");

        // 2 倍放大：top_px=16，行高 32，总高 128（3 行 + 上下各 16 边距）。
        let (h2, top2) = (128usize, 16usize);
        let mut fb2 = vec![bg; stride * h2];
        fb2[16 * stride..48 * stride].fill(0xAAAA_AAAA);
        fb2[48 * stride..80 * stride].fill(0xBBBB_BBBB);
        fb2[80 * stride..112 * stride].fill(0xCCCC_CCCC);
        scroll_up_from(&mut fb2, stride, h2, top2, 1, bg, 2);
        assert!(fb2[0..16 * stride].iter().all(|&v| v == bg), "scale 2 top margin stays clean");
        assert!(fb2[16 * stride..48 * stride].iter().all(|&v| v == 0xBBBB_BBBB), "scale 2 row 1 -> row 0");
        assert!(fb2[48 * stride..80 * stride].iter().all(|&v| v == 0xCCCC_CCCC), "scale 2 row 2 -> row 1");
        assert!(fb2[80 * stride..128 * stride].iter().all(|&v| v == bg), "scale 2 bottom cleared");

        // 超出文本区高度的大滚动：顶边距哨兵纹丝不动，[top_px, h) 全铺 bg。
        let mut fb3 = vec![0x9999_9999u32; stride * h];
        fb3[0..top_px * stride].fill(0x5555_5555);
        scroll_up_from(&mut fb3, stride, h, top_px, 9, bg, 1);
        assert!(fb3[0..top_px * stride].iter().all(|&v| v == 0x5555_5555), "top sentinel preserved on full scroll");
        assert!(fb3[top_px * stride..].iter().all(|&v| v == bg), "text region cleared on full scroll");

        // top_px >= h：空操作、不 panic。
        let snap = fb3.clone();
        scroll_up_from(&mut fb3, stride, h, h, 1, 0xFF, 1);
        scroll_up_from(&mut fb3, stride, h, h + 10, 1, 0xFF, 1);
        assert_eq!(fb3, snap);
    }
}
