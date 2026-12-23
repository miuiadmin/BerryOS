//! EFI diagnostic window output, kept independent of the serial input path.
//!
//! Linux VT 对齐的控制台引擎（wip/x86-shell-font）：
//! - **cell 缓冲为真源**：屏幕 = `[Cell; 3]`（码点 + 已解析前景 + 背景|下
//!   划线位），帧缓冲只是视图（每格写时同步 blit）——滚回/整屏重绘有真源。
//! - **滚回缓冲**：`HIST_ROWS` 行历史环（仅全屏顶行出屏入环；区滚/IL/DL
//!   不污染历史）+ `PgUp/PgDn` 翻页视图（efi_set1 哨兵 → main 读拦截）。
//! - **延迟回卷**（xterm/Linux auto-wrap deferred）：满列后游标驻留行尾置
//!   pending，下一可打印先折行；紧随的 CR/LF 不再产生空行。
//! - SGR 色彩：8/16 基色 + 粗体促亮 + 256 色 + 真彩；反显/暗淡/下划线在
//!   写时解析进 cell（历史保真）；背景不受强度（Linux 语义）。
//! - 光标控制：CUP/CUU/CUD/CUF/CUB/CHA/VPA、DECSC/DECRC、CSI s/u、块状
//!   光标 `ESC[?25l/h`（IRQ-off 无定时器，闪烁结构性不可用——注释在案）。
//! - 擦除/滚动：ED/EL/ECH、DECSTBM + SU/SD/IL/DL、IND/RI。
//! - 语义：CR 回列 0、TAB 8 列制表位、LF=ONLCR、FF 清屏归零。
//! 单执行上下文（IRQ-off 串行，efi_console 契约在案）：SCREEN/HISTORY/
//! CSI 缓冲用 `static mut`，游标/属性走原子量。
//!
//! 列/行帽：`MAX_COLS=160`（1280px）/`MAX_ROWS=52`（832px）——更宽的 GOP
//! 控制台占左上角（预览目标形态 1280×800；帽值钉历史环尺寸）。

use core::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering::Relaxed};

use berry_confont as confont;

#[path = "efi_gop.rs"]
mod gop;
pub(crate) use gop::Window;

/// Linux VT 缺省 16 色板（0x00RRGGBB，BGRX 内存序直写）。
const PALETTE: [u32; 16] = [
    0x0000_0000, 0x00AA_0000, 0x0000_AA00, 0x00AA_5500, 0x0000_00AA, 0x00AA_00AA, 0x0000_AAAA, 0x00AA_AAAA,
    0x0055_5555, 0x00FF_5555, 0x0055_FF55, 0x00FF_FF55, 0x0055_55FF, 0x00FF_55FF, 0x0055_FFFF, 0x00FF_FFFF,
];

/// 属性标记位。
const BOLD: u8 = 1;
const DIM: u8 = 2;
const UNDERLINE: u8 = 4;
const REVERSE: u8 = 8;

/// 颜色编码：`0x01..` = 基本色板下标（0..=15，值 = 0x0100_0000|idx，
/// 粗体在解析时促亮）；`0x02..` = 精确 RGB（值 = 0x0200_0000|rgb）。
const BASIC: u32 = 0x0100_0000;
const EXACT: u32 = 0x0200_0000;

/// 256 色 → RGB（Linux VT 同式：16 色板 + 6×6×6 立方 + 24 级灰）。
fn color_256(n: u32) -> u32 {
    match n {
        0..=15 => PALETTE[n as usize],
        16..=231 => {
            let v = n - 16;
            let level = [0u32, 95, 135, 175, 215, 255];
            let (r, g, b) = ((v / 36) as usize, ((v % 36) / 6) as usize, (v % 6) as usize);
            (level[r] << 16) | (level[g] << 8) | level[b]
        }
        232..=255 => {
            let gray = 8 + 10 * (n - 232);
            (gray << 16) | (gray << 8) | gray
        }
        _ => 0,
    }
}

/// cell：[码点, 前景(已解析含反显交换), 背景 | 下划线<<24]。码点 0 = 空白。
type Cell = [u32; 3];

const MAX_COLS: usize = 160;
const MAX_ROWS: usize = 52;
const HIST_ROWS: usize = 64;

// SAFETY 契约（全件）：单执行上下文——put/scrollback 只从 efi_console 的
// IRQ-off 串行路径进入（见 efi_console.rs「Device access follows
// immediately in the same IRQ-off execution context」）。
static mut SCREEN: [[Cell; MAX_COLS]; MAX_ROWS] = [[[0, 0, 0]; MAX_COLS]; MAX_ROWS];
static mut HISTORY: [[Cell; MAX_COLS]; HIST_ROWS] = [[[0, 0, 0]; MAX_COLS]; HIST_ROWS];

impl Window {
    pub(crate) fn start(self) {
        for y in 0..self.height {
            for x in 0..self.width {
                self.pixel(x, y, 0);
            }
        }
        GEOMETRY.store(
            (self.stride << 32) | (self.height << 16) | self.width,
            Relaxed,
        );
        BASE.store(self.base, Relaxed);
        // 横幅带 SGR + Latin 窄形样本：开机即证色彩/中文/拉丁链路（钉板见
        // tools/smoke-berrydump-x86.py 的 BANNER_SEGMENTS——改横幅须同步重钉）。
        for &byte in b"\x1b[1;36mBerryOS\x1b[0m x86 EFI console \x1b[1;33m\xe4\xb8\xad\xe6\x96\x87\xe6\x8e\xa7\xe5\x88\xb6\xe5\x8f\xb0\x1b[0m caf\xc3\xa9 na\xc3\xafve\n\n" {
            put(byte);
        }
    }

    // Retain at least 80x25 cells when opting into the larger preview.
    fn scale(self) -> u64 {
        if cfg!(feature = "large-console") && self.width >= 1280 && self.height >= 800 { 2 } else { 1 }
    }

    fn dot(self, x: u64, y: u64, color: u32) {
        let scale = self.scale();
        for dy in 0..scale {
            for dx in 0..scale {
                self.pixel(x * scale + dx, y * scale + dy, color);
            }
        }
    }

    fn pixel(self, x: u64, y: u64, color: u32) {
        debug_assert!(x < self.width && y < self.height);
        let address = self.base + (y * self.stride + x) * 4;
        // GOP backs the mapped linear framebuffer with MMIO; avoid Rust
        // references/slices to it and require an actual pixel store.
        unsafe {
            core::ptr::write_volatile(address as *mut u32, color);
        }
    }
}

static BASE: AtomicU64 = AtomicU64::new(0);
static GEOMETRY: AtomicU64 = AtomicU64::new(0);
static CURSOR: AtomicUsize = AtomicUsize::new(0);
/// UTF-8 增量解码态（confont::decode_step 的打包；0 = 空闲）。
static DECODE: AtomicU64 = AtomicU64::new(0);
/// 前景/背景（编码见 BASIC/EXACT）。
static FG: AtomicU32 = AtomicU32::new(BASIC | 7);
static BG: AtomicU32 = AtomicU32::new(BASIC);
/// 属性标记（BOLD|DIM|UNDERLINE|REVERSE）。
static FLAGS: AtomicU8 = AtomicU8::new(0);
/// 保存的游标（DECSC/DECRC 与 CSI s/u 共用；usize::MAX = 未存）。
static SAVED: AtomicUsize = AtomicUsize::new(usize::MAX);
/// 滚动区（top<<32|bot，全屏哨兵 = u64::MAX；行号 0 基）。
static REGION: AtomicU64 = AtomicU64::new(u64::MAX);
/// 块状光标显隐。IRQ-off 控制台无定时器——闪烁结构性不可用，静态光标。
static CURSOR_ON: AtomicU8 = AtomicU8::new(1);
/// 转义解析相位：0=常态 1=ESC 2=CSI 收集。
static PHASE: AtomicU8 = AtomicU8::new(0);
/// CSI 参数缓冲（含 '?' 等私用前缀）。单执行上下文。
static mut CSI_BUF: [u8; 24] = [0; 24];
static CSI_LEN: AtomicU8 = AtomicU8::new(0);
/// 延迟回卷 pending（xterm auto-wrap deferred：满列游标驻留行尾）。
static WRAP_PEND: AtomicU8 = AtomicU8::new(0);
/// 滚回视图：0 = 实时屏；n = 向后 n 行。
static SCROLLBACK: AtomicUsize = AtomicUsize::new(0);
/// 历史环写指针 / 已填行数。
static HIST_NEXT: AtomicU8 = AtomicU8::new(0);
static HIST_COUNT: AtomicU8 = AtomicU8::new(0);

/// 解析后的有效前景色（粗体促亮、暗淡压暗）。
fn effective(kind: u32, flags: u8) -> u32 {
    let base = kind & 0x00FF_FFFF;
    if kind & 0xFF00_0000 == BASIC {
        let idx = if flags & BOLD != 0 && base < 8 { base + 8 } else { base };
        let c = PALETTE[idx as usize & 15];
        if flags & DIM != 0 {
            (c >> 1) & 0x007F_7F7F
        } else {
            c
        }
    } else if flags & DIM != 0 {
        (base >> 1) & 0x007F_7F7F
    } else {
        base
    }
}

/// 背景解析：不受粗体/暗淡（Linux VT 强度语义只作用前景）。
fn bg_color() -> u32 {
    let kind = BG.load(Relaxed);
    let base = kind & 0x00FF_FFFF;
    if kind & 0xFF00_0000 == BASIC {
        PALETTE[base as usize & 15]
    } else {
        base
    }
}

/// 写时解析的 cell 值（反显交换、下划线入位）。
fn current_cell(cp: u32) -> Cell {
    let flags = FLAGS.load(Relaxed);
    let (mut f, mut b) = (effective(FG.load(Relaxed), flags), bg_color());
    if flags & REVERSE != 0 {
        core::mem::swap(&mut f, &mut b);
    }
    [cp, f, b | ((flags & UNDERLINE) as u32) << 24]
}

fn blend(fg: u32, bg: u32, a: u32) -> u32 {
    let mut rgb = 0;
    for shift in [0, 8, 16] {
        let f = (fg >> shift) & 255u32;
        let b = (bg >> shift) & 255u32;
        rgb |= ((f * a + b * (15 - a) + 7) / 15) << shift;
    }
    rgb
}

/// 8×16 窄形 blit（MSB=最左列；下划线 row 14 前景线）。
fn blit_narrow(window: &Window, x: usize, y: usize, glyph: &[u8; 16], cell: Cell) {
    let (fg, bg_flags) = (cell[1], cell[2]);
    let bg = bg_flags & 0x00FF_FFFF;
    if window.scale() == 2 {
        if let Some(coverage) = confont::large_narrow(cell[0]) {
            let mut palette = [0; 16];
            for (a, color) in palette.iter_mut().enumerate() {
                *color = blend(fg, bg, a as u32);
            }
            for (index, &pair) in coverage.iter().enumerate() {
                let row = index / 8;
                let col = (index % 8) * 2;
                let pair = if (28..30).contains(&row) && bg_flags >> 24 & UNDERLINE as u32 != 0 {
                    0xff
                } else { pair };
                for (dx, a) in [pair >> 4, pair & 15].iter().enumerate() {
                    window.pixel((x * 16 + col + dx) as u64, (y * 32 + row) as u64, palette[*a as usize]);
                }
            }
            return;
        }
    }
    for (row, bits) in glyph.iter().enumerate() {
        for col in 0..8 {
            let white = bits & (0x80 >> col) != 0;
            window.dot(
                (x * 8 + col) as u64,
                (y * 16 + row) as u64,
                if white { fg } else { bg },
            );
        }
    }
    if bg_flags >> 24 & UNDERLINE as u32 != 0 {
        for col in 0..8 {
            window.dot((x * 8 + col) as u64, (y * 16 + 14) as u64, fg);
        }
    }
}

/// 16×16 宽形 blit（每行两字节，[0]=列 0..=7、[1]=列 8..=15）。
fn blit_wide(window: &Window, x: usize, y: usize, glyph: &[u8; 32], cell: Cell) {
    let (fg, bg_flags) = (cell[1], cell[2]);
    let bg = bg_flags & 0x00FF_FFFF;
    if window.scale() == 2 {
        if let Some(ink) = confont::large_wide(cell[0]) {
            for row in 0..32 {
                let underline = (28..30).contains(&row) && bg_flags >> 24 & UNDERLINE as u32 != 0;
                for col in 0..32 {
                    let set = if (2..30).contains(&row) && (2..30).contains(&col) {
                        let i = (row - 2) * 28 + col - 2;
                        ink[i / 8] & (0x80 >> (i % 8)) != 0
                    } else { false };
                    window.pixel((x * 16 + col) as u64, (y * 32 + row) as u64,
                                 if set || underline { fg } else { bg });
                }
            }
            return;
        }
    }
    for row in 0..16usize {
        for col in 0..16usize {
            let bits = glyph[row * 2 + col / 8];
            let white = bits & (0x80 >> (col % 8)) != 0;
            window.dot(
                (x * 8 + col) as u64,
                (y * 16 + row) as u64,
                if white { fg } else { bg },
            );
        }
    }
    if bg_flags >> 24 & UNDERLINE as u32 != 0 {
        for col in 0..16 {
            window.dot((x * 8 + col) as u64, (y * 16 + 14) as u64, fg);
        }
    }
}

// Not a Unicode scalar. Redrawing this slot as a blank would erase the right half.
const WIDE_TAIL: u32 = u32::MAX;

/// 单格渲染，宽字尾格由头格覆盖。
fn render_cell(window: &Window, _columns: usize, x: usize, y: usize, cell: Cell) {
    let cp = cell[0];
    if cp == WIDE_TAIL { return; }
    let bg = cell[2] & 0x00FF_FFFF;
    if cp == 0 {
        for row in 0..16 {
            for col in 0..8 {
                window.dot((x * 8 + col) as u64, (y * 16 + row) as u64, bg);
            }
        }
        return;
    }
    if cp < 0x80 {
        if let Some(glyph) = confont::ascii(cp as u8) {
            blit_narrow(window, x, y, glyph, cell);
        }
        return;
    }
    if confont::wide(cp).is_some() {
        if let Some(glyph) = confont::wide(cp) {
            blit_wide(window, x, y, glyph, cell);
        }
        return;
    }
    if let Some(glyph) = confont::narrow(cp) {
        blit_narrow(window, x, y, glyph, cell);
        return;
    }
    blit_narrow(window, x, y, confont::placeholder(), cell);
}

/// 整格填充（光标块 = 前景色；隐光标/擦除 = 背景）。
fn fill_cell(window: &Window, columns: usize, cursor: usize, color: u32) {
    let (x, y) = (cursor % columns, cursor / columns);
    for row in 0..16 {
        for col in 0..8 {
            window.dot((x * 8 + col) as u64, (y * 16 + row) as u64, color);
        }
    }
}

/// 光标块重绘（隐 = 背景）。
fn redraw_cursor(window: &Window, columns: usize) {
    if CURSOR_ON.load(Relaxed) == 0 || SCROLLBACK.load(Relaxed) != 0 {
        return;
    }
    fill_cell(window, columns, CURSOR.load(Relaxed), effective(FG.load(Relaxed), 0));
}

fn hide_cursor(window: &Window, columns: usize, at: usize) {
    if CURSOR_ON.load(Relaxed) != 0 && SCROLLBACK.load(Relaxed) == 0 {
        let (mut x, y) = (at % columns, at / columns);
        // SAFETY: serialized console access. Restore both halves of a covered glyph.
        let row = unsafe { &SCREEN[y] };
        if x > 0 && row[x][0] == WIDE_TAIL { x -= 1; }
        render_cell(window, columns, x, y, row[x]);
    }
}

/// 滚动区（top,bot 行号 0 基；越界/未设 = 全屏）。
fn region_of(rows: usize) -> (usize, usize) {
    let r = REGION.load(Relaxed);
    if r == u64::MAX {
        return (0, rows - 1);
    }
    let (top, bot) = ((r >> 32) as usize, (r & 0xffff_ffff) as usize);
    if top < bot && bot < rows {
        (top, bot)
    } else {
        (0, rows - 1)
    }
}

/// 顶行入历史环（仅全屏顶——区滚/IL/DL 不污染历史）。
fn history_push(row: &[Cell]) {
    let next = HIST_NEXT.load(Relaxed) as usize;
    // SAFETY：单执行上下文契约（文件头注）。
    let dst = unsafe { &mut HISTORY[next] };
    dst.copy_from_slice(row);
    HIST_NEXT.store(((next + 1) % HIST_ROWS) as u8, Relaxed);
    let count = HIST_COUNT.load(Relaxed) as usize;
    HIST_COUNT.store(count.min(HIST_ROWS - 1).saturating_add(1) as u8, Relaxed);
}

/// 流序取历史行（L = 自最旧行起 0 基）。
fn history_line(line: usize) -> [Cell; MAX_COLS] {
    let count = HIST_COUNT.load(Relaxed) as usize;
    if line >= count {
        return [[0, 0, 0]; MAX_COLS];
    }
    let next = HIST_NEXT.load(Relaxed) as usize;
    let idx = (next + HIST_ROWS - count + line) % HIST_ROWS;
    // SAFETY：单执行上下文契约。
    unsafe { HISTORY[idx] }
}

/// 仅整屏上滚入历史；局部滚动和删行即使从第 0 行开始也不入历史。
fn scroll_up(window: &Window, columns: usize, top: usize, bot: usize, n: usize, history: bool) {
    let band = 16 * window.scale() as usize;
    for _ in 0..n.min(bot - top + 1) {
        // SAFETY：单执行上下文契约。
        let screen = unsafe { &mut SCREEN };
        if history {
            history_push(&screen[0]);
        }
        for y in top..bot {
            for x in 0..MAX_COLS {
                screen[y][x] = screen[y + 1][x]; // 逐元素拷贝（借用不重叠）
            }
        }
        let blank = [current_cell(0); MAX_COLS];
        screen[bot].copy_from_slice(&blank);
        // 像素面：整 16 行带上移 + 底行重绘（blank cell 的背景）。
        for y in (top * band)..(bot * band) {
            for x in 0..columns as u64 * 8 * window.scale() {
                let src = window.base + (((y + band) as u64) * window.stride + x) * 4;
                let color = unsafe { core::ptr::read_volatile(src as *const u32) };
                window.pixel(x, y as u64, color);
            }
        }
        for x in 0..columns {
            render_cell(window, columns, x, bot, blank[x]);
        }
    }
}

/// 区内下滚 n 行（cell + 像素同步）。
fn scroll_down(window: &Window, columns: usize, top: usize, bot: usize, n: usize) {
    let band = 16 * window.scale() as usize;
    for _ in 0..n.min(bot - top + 1) {
        // SAFETY：单执行上下文契约。
        let screen = unsafe { &mut SCREEN };
        for y in (top..bot).rev() {
            for x in 0..MAX_COLS {
                screen[y + 1][x] = screen[y][x]; // 逐元素拷贝（借用不重叠）
            }
        }
        let blank = [current_cell(0); MAX_COLS];
        screen[top].copy_from_slice(&blank);
        for y in (((top + 1) * band)..((bot + 1) * band)).rev() {
            for x in 0..columns as u64 * 8 * window.scale() {
                let src = window.base + (((y - band) as u64) * window.stride + x) * 4;
                let color = unsafe { core::ptr::read_volatile(src as *const u32) };
                window.pixel(x, y as u64, color);
            }
        }
        for x in 0..columns {
            render_cell(window, columns, x, top, blank[x]);
        }
    }
}

/// 滚回视图整屏重渲染（sb=0 即实时屏）。
fn render_view(window: &Window, columns: usize, rows: usize) {
    let sb = SCROLLBACK.load(Relaxed);
    let count = HIST_COUNT.load(Relaxed) as usize;
    let start = count.saturating_sub(sb);
    for i in 0..rows {
        let line = start + i;
        // SAFETY：单执行上下文契约。
        let cells: [Cell; MAX_COLS] = if line < count {
            history_line(line)
        } else {
            let sy = line - count;
            if sy < MAX_ROWS {
                unsafe { SCREEN[sy] }
            } else {
                [[0, 0, 0]; MAX_COLS]
            }
        };
        for x in 0..columns {
            render_cell(window, columns, x, i, cells[x]);
        }
    }
}

/// 滚回翻页（PgUp/PgDn；整页步进；入界即整屏重渲染）。
pub(crate) fn scrollback_page(up: bool) {
    let Some(window) = Window::decode(BASE.load(Relaxed), GEOMETRY.load(Relaxed)) else {
        return;
    };
    let rows = ((window.height / window.scale() / 16) as usize).min(MAX_ROWS);
    let page = (rows - 1) as i32;
    scrollback(if up { page } else { -page });
}

/// 任意步进滚回（测试/内部用）。
pub(crate) fn scrollback(delta: i32) {
    let Some(window) = Window::decode(BASE.load(Relaxed), GEOMETRY.load(Relaxed)) else {
        return;
    };
    let columns = ((window.width / window.scale() / 8) as usize).min(MAX_COLS);
    let rows = ((window.height / window.scale() / 16) as usize).min(MAX_ROWS);
    let count = HIST_COUNT.load(Relaxed) as usize;
    let cur = SCROLLBACK.load(Relaxed) as i64;
    let next = (cur + delta as i64).clamp(0, count as i64);
    if next != cur {
        SCROLLBACK.store(next as usize, Relaxed);
        render_view(&window, columns, rows);
        redraw_cursor(&window, columns);
    }
}

/// 离开滚回视图回实时屏（任何非翻页键触发；main 读拦截面调用）。
pub(crate) fn scrollback_leave() {
    let Some(window) = Window::decode(BASE.load(Relaxed), GEOMETRY.load(Relaxed)) else {
        return;
    };
    let columns = ((window.width / window.scale() / 8) as usize).min(MAX_COLS);
    let rows = ((window.height / window.scale() / 16) as usize).min(MAX_ROWS);
    leave_scrollback(&window, columns, rows);
}

/// 离开滚回视图回实时屏（任何输入/输出触发）。
fn leave_scrollback(window: &Window, columns: usize, rows: usize) {
    if SCROLLBACK.load(Relaxed) != 0 {
        SCROLLBACK.store(0, Relaxed);
        render_view(window, columns, rows);
        redraw_cursor(window, columns);
    }
}

/// CSI 参数解析：'?' 前缀 + 分号/冒号数值表（空段 = 0；越界段饱和 u32；
/// ':' 冒号子参并作分隔——SGR 38:5:N 罕见形态折到 38;5;N）。
fn csi_params(buf: &[u8], len: usize) -> (bool, [u32; 8], usize) {
    let mut private = false;
    let mut vals = [0u32; 8];
    let mut n = 0;
    let mut cur: u32 = 0;
    let mut any = false;
    for i in 0..len {
        let b = buf[i];
        if b == b'?' && i == 0 {
            private = true;
            continue;
        }
        if b.is_ascii_digit() {
            cur = cur.saturating_mul(10).saturating_add((b - b'0') as u32);
            any = true;
        } else if b == b';' || b == b':' {
            if n < 8 {
                vals[n] = if any { cur } else { 0 };
                n += 1;
            }
            cur = 0;
            any = false;
        }
    }
    if n < 8 {
        vals[n] = if any { cur } else { 0 };
        n += 1;
    }
    (private, vals, n)
}

/// SGR（最终字节 'm'）。参数流逐段消费（38/48 扩展取后续段）。
fn apply_sgr(vals: &[u32; 8], n: usize) {
    let mut i = 0;
    while i < n {
        let v = vals[i];
        match v {
            0 => {
                FG.store(BASIC | 7, Relaxed);
                BG.store(BASIC, Relaxed);
                FLAGS.store(0, Relaxed);
            }
            1 => {
                FLAGS.fetch_or(BOLD, Relaxed);
            }
            2 => {
                FLAGS.fetch_or(DIM, Relaxed);
            }
            4 => {
                FLAGS.fetch_or(UNDERLINE, Relaxed);
            }
            7 => {
                FLAGS.fetch_or(REVERSE, Relaxed);
            }
            22 => {
                FLAGS.fetch_and(!(BOLD | DIM), Relaxed);
            }
            24 => {
                FLAGS.fetch_and(!UNDERLINE, Relaxed);
            }
            27 => {
                FLAGS.fetch_and(!REVERSE, Relaxed);
            }
            30..=37 => FG.store(BASIC | (v - 30), Relaxed),
            90..=97 => FG.store(BASIC | (v - 90 + 8), Relaxed),
            40..=47 => BG.store(BASIC | (v - 40), Relaxed),
            100..=107 => BG.store(BASIC | (v - 100 + 8), Relaxed),
            39 => FG.store(BASIC | 7, Relaxed),
            49 => BG.store(BASIC, Relaxed),
            38 | 48 => {
                // 38;5;N 或 38;2;R;G;B（48 同）。
                let kind = v;
                let mode = vals.get(i + 1).copied().unwrap_or(0);
                if mode == 5 {
                    if let Some(&x) = vals.get(i + 2) {
                        let c = EXACT | color_256(x);
                        if kind == 38 { FG.store(c, Relaxed) } else { BG.store(c, Relaxed) }
                    }
                    i += 2;
                } else if mode == 2 {
                    let (r, g, b) = (
                        vals.get(i + 2).copied().unwrap_or(0).min(255),
                        vals.get(i + 3).copied().unwrap_or(0).min(255),
                        vals.get(i + 4).copied().unwrap_or(0).min(255),
                    );
                    let c = EXACT | (r << 16) | (g << 8) | b;
                    if kind == 38 { FG.store(c, Relaxed) } else { BG.store(c, Relaxed) }
                    i += 4;
                }
            }
            _ => {}
        }
        i += 1;
    }
}

/// cell 置空 + 像素填背景（整格擦）。
fn erase_cells(window: &Window, columns: usize, from: usize, to: usize) {
    let blank = current_cell(0);
    // SAFETY：单执行上下文契约。
    let screen = unsafe { &mut SCREEN };
    let from = if from % columns > 0 && screen[from / columns][from % columns][0] == WIDE_TAIL {
        from - 1
    } else { from };
    let to = if to % columns + 1 < columns && screen[to / columns][to % columns + 1][0] == WIDE_TAIL {
        to + 1
    } else { to };
    for cell in from..=to {
        let (x, y) = (cell % columns, cell / columns);
        screen[y][x] = blank;
        render_cell(window, columns, x, y, blank);
    }
}

/// CSI 分发（final 字节 0x40..=0x7E）。
fn dispatch_csi(window: &Window, columns: usize, rows: usize, fin: u8, buf: &[u8], len: usize) {
    let (private, vals, n) = csi_params(buf, len);
    let cursor = CURSOR.load(Relaxed).min(rows * columns - 1); // 入口夹紧护不变量
    let (top, bot) = region_of(rows);
    hide_cursor(window, columns, cursor);
    if private {
        match fin {
            b'h' if vals[0] == 25 => CURSOR_ON.store(1, Relaxed),
            b'l' if vals[0] == 25 => CURSOR_ON.store(0, Relaxed),
            _ => {}
        }
        redraw_cursor(window, columns);
        return;
    }
    let p0 = vals[0].max(1) as usize; // 缺省参数 = 1（0 也按 1，VT 惯例）
    match fin {
        b'm' => apply_sgr(&vals, n),
        b'H' | b'f' => {
            // CUP：1 基 [行;列]，越界夹紧。
            let row = (vals[0] as usize).saturating_sub(1).min(rows - 1);
            let col = vals.get(1).copied().unwrap_or(1).saturating_sub(1) as usize;
            let col = col.min(columns - 1);
            WRAP_PEND.store(0, Relaxed);
            CURSOR.store(row * columns + col, Relaxed);
        }
        b'A' => {
            let row = cursor / columns;
            WRAP_PEND.store(0, Relaxed);
            CURSOR.store((row.saturating_sub(p0)) * columns + cursor % columns, Relaxed);
        }
        b'B' | b'e' => {
            let row = cursor / columns;
            WRAP_PEND.store(0, Relaxed);
            CURSOR.store((row + p0).min(rows - 1) * columns + cursor % columns, Relaxed);
        }
        b'C' | b'a' => {
            WRAP_PEND.store(0, Relaxed);
            let col = cursor % columns;
            CURSOR.store(cursor + (col + p0).min(columns - 1) - col, Relaxed);
        }
        b'D' => {
            WRAP_PEND.store(0, Relaxed);
            let col = cursor % columns;
            CURSOR.store(cursor - (col - col.saturating_sub(p0)), Relaxed);
        }
        b'E' | b'F' => {
            let row = cursor / columns;
            let next = if fin == b'E' { (row + p0).min(rows - 1) } else { row.saturating_sub(p0) };
            WRAP_PEND.store(0, Relaxed);
            CURSOR.store(next * columns, Relaxed);
        }
        b'G' | b'`' => {
            // CHA：列绝对（1 基）。
            WRAP_PEND.store(0, Relaxed);
            let col = (vals[0] as usize).saturating_sub(1).min(columns - 1);
            CURSOR.store((cursor / columns) * columns + col, Relaxed);
        }
        b'd' => {
            // VPA：行绝对（1 基）。
            WRAP_PEND.store(0, Relaxed);
            let row = (vals[0] as usize).saturating_sub(1).min(rows - 1);
            CURSOR.store(row * columns + cursor % columns, Relaxed);
        }
        b'J' => {
            // ED：0=游标至末 1=首至游标 2/3=全屏（3J 滚回区同 2——历史归滚回键管）。
            match vals[0] {
                0 => erase_cells(window, columns, cursor, rows * columns - 1),
                1 => erase_cells(window, columns, 0, cursor),
                _ => erase_cells(window, columns, 0, rows * columns - 1),
            }
        }
        b'K' => {
            // EL：0=游标至行末 1=行首至游标 2=整行。
            let line_start = (cursor / columns) * columns;
            match vals[0] {
                0 => erase_cells(window, columns, cursor, line_start + columns - 1),
                1 => erase_cells(window, columns, line_start, cursor),
                _ => erase_cells(window, columns, line_start, line_start + columns - 1),
            }
        }
        b'X' => {
            // ECH：游标起 n 格擦除（readline 常用）。
            erase_cells(window, columns, cursor, (cursor + p0 - 1).min(cursor / columns * columns + columns - 1));
        }
        b's' => SAVED.store(cursor, Relaxed),
        b'u' => {
            let s = SAVED.load(Relaxed);
            if s != usize::MAX && s < rows * columns {
                WRAP_PEND.store(0, Relaxed);
                CURSOR.store(s, Relaxed);
            }
        }
        b'r' => {
            // DECSTBM：1 基 [顶;底]；顶<底否则全屏。归位游标（Linux 同）。
            let t = (vals[0] as usize).saturating_sub(1);
            // The fixed parameter array is zero-filled, even for omitted fields.
            let b = if vals[1] == 0 { rows - 1 } else { vals[1] as usize - 1 };
            if t < b && b < rows {
                REGION.store(((t as u64) << 32) | b as u64, Relaxed);
            } else {
                REGION.store(u64::MAX, Relaxed);
            }
            WRAP_PEND.store(0, Relaxed);
            CURSOR.store(0, Relaxed);
        }
        b'S' => scroll_up(window, columns, top, bot, p0, top == 0 && bot == rows - 1),
        b'T' => scroll_down(window, columns, top, bot, p0),
        b'L' => {
            // IL：游标行起区内下移 n 行。
            let row = cursor / columns;
            if row >= top && row <= bot {
                scroll_down(window, columns, row, bot, p0);
            }
        }
        b'M' => {
            // DL：游标行起区内上移 n 行。
            let row = cursor / columns;
            if row >= top && row <= bot {
                scroll_up(window, columns, row, bot, p0, false);
            }
        }
        _ => {}
    }
    redraw_cursor(window, columns);
}

/// 返回下一行行首；LF 和自动折行从列 0 起，IND 另加回原列。
fn advance_line(window: &Window, columns: usize, rows: usize, cursor: usize) -> usize {
    let (top, bot) = region_of(rows);
    let row = cursor / columns;
    if row == bot {
        scroll_up(window, columns, top, bot, 1, top == 0 && bot == rows - 1);
        bot * columns
    } else {
        // Below a partial region, clamp to the screen edge without appending history.
        (row + 1).min(rows - 1) * columns
    }
}

/// 可打印前的延迟回卷消费（pending → 折行；宽形不够两格 → 折行）。
fn consume_wrap(window: &Window, columns: usize, rows: usize, cursor: usize, width: usize) -> usize {
    let mut cursor = cursor;
    if WRAP_PEND.load(Relaxed) != 0 {
        WRAP_PEND.store(0, Relaxed);
        cursor = advance_line(window, columns, rows, cursor);
    }
    if width == 2 && cursor % columns == columns - 1 {
        // 宽形行尾仅剩一格：先折（与中文排版惯例一致）。
        cursor = advance_line(window, columns, rows, cursor);
    }
    cursor
}

pub(crate) fn put(byte: u8) {
    if let Some(window) = Window::decode(BASE.load(Relaxed), GEOMETRY.load(Relaxed)) {
        put_in(window, byte);
    }
}

fn put_in(window: Window, byte: u8) {
    let columns = ((window.width / window.scale() / 8) as usize).min(MAX_COLS);
    let rows = ((window.height / window.scale() / 16) as usize).min(MAX_ROWS);
    let mut cursor = CURSOR.load(Relaxed);
    let (top, bot) = region_of(rows);
    // ---- 转义解析（先于控制/解码） ----
    if byte == 0x1B && PHASE.load(Relaxed) == 0 {
        // ESC 入口：常态下进入相位 1（相位 2 内的中止逻辑已在下方分支处理）。
        PHASE.store(1, Relaxed);
        DECODE.store(0, Relaxed);
        return;
    }
    let phase = PHASE.load(Relaxed);
    if phase == 1 {
        if byte == b'[' {
            PHASE.store(2, Relaxed);
            CSI_LEN.store(0, Relaxed);
            DECODE.store(0, Relaxed);
            return;
        }
        if byte == 0x1B {
            return; // 连续 ESC 维持相位
        }
        PHASE.store(0, Relaxed);
        leave_scrollback(&window, columns, rows);
        match byte {
            b'7' => {
                SAVED.store(cursor, Relaxed);
                return;
            }
            b'8' => {
                let s = SAVED.load(Relaxed);
                if s != usize::MAX && s < rows * columns {
                    hide_cursor(&window, columns, cursor);
                    WRAP_PEND.store(0, Relaxed); // Same position-only restore as CSI u.
                    CURSOR.store(s, Relaxed);
                    redraw_cursor(&window, columns);
                }
                return;
            }
            b'D' => {
                // IND moves vertically, unlike an ONLCR newline.
                hide_cursor(&window, columns, cursor);
                WRAP_PEND.store(0, Relaxed);
                cursor = advance_line(&window, columns, rows, cursor) + cursor % columns;
                CURSOR.store(cursor, Relaxed);
                redraw_cursor(&window, columns);
                return;
            }
            b'M' => {
                // RI：区顶上滚一行，否则上移。
                let row = cursor / columns;
                hide_cursor(&window, columns, cursor);
                WRAP_PEND.store(0, Relaxed);
                if row == top {
                    scroll_down(&window, columns, top, bot, 1);
                } else if row > 0 {
                    cursor -= columns;
                    CURSOR.store(cursor, Relaxed);
                }
                redraw_cursor(&window, columns);
                return;
            }
            _ => return, // 其余 ESC 序列 v1 静默忽略（宁缺勿猜）
        }
    }
    if phase == 2 {
        let len = CSI_LEN.load(Relaxed) as usize;
        if (0x40..=0x7E).contains(&byte) {
            PHASE.store(0, Relaxed);
            DECODE.store(0, Relaxed);
            leave_scrollback(&window, columns, rows);
            // SAFETY：单执行上下文（IRQ-off 串行，efi_console 契约）独占访问。
            let buf = unsafe { &CSI_BUF };
            dispatch_csi(&window, columns, rows, byte, buf, len);
            return;
        }
        if (byte == 0x1B) || (byte < 0x20) {
            // C0/新 ESC 中止序列：复位相位，字节按常态落回。
            PHASE.store(0, Relaxed);
            if byte == 0x1B {
                PHASE.store(1, Relaxed);
                return;
            }
        } else if matches!(byte, b'0'..=b'9' | b';' | b'?' | b':' | b'<' | b'=' | b'>')
            || (0x20..=0x2F).contains(&byte)
        {
            if len < 24 {
                // SAFETY：同上。
                unsafe { CSI_BUF[len] = byte };
                CSI_LEN.store(len as u8 + 1, Relaxed);
            } else {
                PHASE.store(0, Relaxed); // 超长序列丢弃
            }
            return;
        } else {
            PHASE.store(0, Relaxed);
            return;
        }
    }
    // ---- 控制字节（先于解码器；复位半途序列） ----
    if byte == 12 {
        leave_scrollback(&window, columns, rows);
        let blank = current_cell(0);
        // SAFETY：单执行上下文契约。
        let screen = unsafe { &mut SCREEN };
        for y in 0..rows {
            for x in 0..columns {
                screen[y][x] = blank;
            }
        }
        for y in 0..window.height {
            for x in 0..window.width {
                window.pixel(x, y, 0);
            }
        }
        CURSOR.store(0, Relaxed);
        WRAP_PEND.store(0, Relaxed);
        DECODE.store(0, Relaxed);
        return;
    }
    if byte == 8 {
        leave_scrollback(&window, columns, rows);
        hide_cursor(&window, columns, cursor);
        if WRAP_PEND.load(Relaxed) == 0 { CURSOR.store(cursor.saturating_sub(1), Relaxed); }
        WRAP_PEND.store(0, Relaxed);
        DECODE.store(0, Relaxed);
        redraw_cursor(&window, columns);
        return;
    }
    if byte == b'\r' {
        leave_scrollback(&window, columns, rows);
        hide_cursor(&window, columns, cursor);
        CURSOR.store((cursor / columns) * columns, Relaxed);
        WRAP_PEND.store(0, Relaxed);
        DECODE.store(0, Relaxed);
        redraw_cursor(&window, columns);
        return;
    }
    if byte == b'\t' {
        leave_scrollback(&window, columns, rows);
        hide_cursor(&window, columns, cursor);
        let col = cursor % columns;
        let next = ((col / 8) + 1) * 8;
        cursor += next.min(columns - 1) - col;
        CURSOR.store(cursor, Relaxed);
        WRAP_PEND.store(0, Relaxed);
        DECODE.store(0, Relaxed);
        redraw_cursor(&window, columns);
        return;
    }
    if byte < 0x20 {
        DECODE.store(0, Relaxed);
        if byte == b'\n' {
            // LF（ONLCR）：行进回列 0；pending 随之行进（满行后紧跟 LF 不
            // 产生空行——延迟回卷语义）。
            leave_scrollback(&window, columns, rows);
            hide_cursor(&window, columns, cursor);
            cursor = advance_line(&window, columns, rows, cursor);
            CURSOR.store(cursor, Relaxed);
            WRAP_PEND.store(0, Relaxed);
            redraw_cursor(&window, columns);
        }
        return;
    }
    // ---- 可打印路径：UTF-8 解码 → cell 写入 + 同步 blit ----
    leave_scrollback(&window, columns, rows);
    let (state, cp) = confont::decode_step(DECODE.load(Relaxed), byte);
    DECODE.store(state, Relaxed);
    let Some(cp) = cp else {
        return; // 序列未完成（等续字节）或非法（已复位，下字节从零起）
    };
    if cp == 0x7F {
        return;
    }
    if cp < 0x20 {
        return;
    }
    let width = if cp < 0x80 {
        1
    } else {
        confont::width_of(cp)
    };
    hide_cursor(&window, columns, cursor);
    cursor = consume_wrap(&window, columns, rows, cursor, width);
    let (x, y) = (cursor % columns, cursor / columns);
    let cell = current_cell(cp);
    // SAFETY：单执行上下文契约。
    let screen = unsafe { &mut SCREEN };
    // Overwriting either half of a wide glyph also clears its other half.
    let blank = current_cell(0);
    if x > 0 && screen[y][x][0] == WIDE_TAIL {
        screen[y][x - 1] = blank;
        render_cell(&window, columns, x - 1, y, blank);
    }
    if x + width < columns && screen[y][x + width][0] == WIDE_TAIL {
        screen[y][x + width] = blank;
        render_cell(&window, columns, x + width, y, blank);
    }
    screen[y][x] = cell;
    if width == 2 {
        if x + 1 < columns {
            screen[y][x + 1] = current_cell(WIDE_TAIL);
        }
        if let Some(glyph) = confont::wide(cp) {
            blit_wide(&window, x, y, glyph, cell);
        }
    } else if cp < 0x80 {
        if let Some(glyph) = confont::ascii(cp as u8) {
            blit_narrow(&window, x, y, glyph, cell);
        } else {
            screen[y][x] = current_cell(0);
        }
    } else if let Some(glyph) = confont::narrow(cp) {
        blit_narrow(&window, x, y, glyph, cell);
    } else {
        // 无字形码点：占位框（一格），宁缺勿猜。
        blit_narrow(&window, x, y, confont::placeholder(), cell);
    }
    // 进格：满列 → 延迟回卷 pending（游标驻留行尾）。
    let col = cursor % columns;
    if col + width >= columns {
        WRAP_PEND.store(1, Relaxed);
        CURSOR.store((cursor / columns) * columns + columns - 1, Relaxed);
    } else {
        CURSOR.store(cursor + width, Relaxed);
    }
    redraw_cursor(&window, columns);
}

#[cfg(test)]
mod tests {
    use super::*;

    // One writer, just like the IRQ-off console. The GOP tests only use local data.
    #[test]
    fn escape_motion_and_scrollback_on_padded_framebuffer() {
        const STRIDE: usize = 648;
        const PAD: u32 = 0xdead_beef;
        let mut pixels = vec![PAD; STRIDE * 200];
        let window = Window {
            base: pixels.as_mut_ptr() as u64,
            stride: STRIDE as u64,
            width: 640,
            height: 200,
        };
        let send = |bytes: &[u8]| {
            for &b in bytes {
                put_in(window, b);
            }
        };
        // SAFETY: this is the only test accessing the serialized screen state.
        let cell = |row: usize, col: usize| unsafe { SCREEN[row][col][0] };
        send(b"\x1b[?25l\x1b[1;80HA\x1b8B"); // No saved cursor: still wrap normally.
        assert_eq!(cell(1, 0), b'B' as u32);
        send(b"\x1b[2;6H\x1bD!");
        assert_eq!(cell(2, 5), b'!' as u32);
        send(b"\x1b[3;80HX\x1bDY\x1bMZ");
        assert_eq!(cell(3, 79), b'Y' as u32);
        assert_eq!(cell(2, 79), b'Z' as u32);
        send(b"\nN"); // LF still returns to column zero, without another wrap.
        assert_eq!(cell(3, 0), b'N' as u32);
        send(b"\x1b[4;3H\x1b7\x1b[5;80HX\x1b8R");
        assert_eq!(cell(3, 2), b'R' as u32);
        send("\x1b[6;79H中\x1bDW".as_bytes());
        assert_eq!(cell(6, 79), b'W' as u32);

        send(b"\x1b[1;3r\x1b[S\x1b[r\x1b[M"); // Partial SU, then DL at screen top.
        assert_eq!(HIST_COUNT.load(Relaxed), 0);
        send(b"\x1b[HA\x1b[3r\x1b[12;1H\n"); // Omitted bottom = last row.
        assert_eq!(cell(0, 0), b'A' as u32);
        assert_eq!(HIST_COUNT.load(Relaxed), 0);
        send(b"\x1b[3;0r\x1b[1;6H\x1bMT"); // Above the margin: RI stops at row zero.
        assert_eq!(cell(0, 5), b'T' as u32);
        // Below the scroll region, IND keeps the column and LF returns to column zero.
        send(b"\x1b[2;3r\x1b[12;4H\x1bDX\nZ");
        assert_eq!(cell(0, 0), b'A' as u32);
        assert_eq!(cell(11, 3), b'X' as u32);
        assert_eq!(cell(11, 0), b'Z' as u32);
        send(b"\x1b[12;80Hxy"); // Deferred wrap also stays on the last physical row.
        assert_eq!(cell(11, 79), b'x' as u32);
        assert_eq!(cell(11, 0), b'y' as u32);
        assert_eq!(HIST_COUNT.load(Relaxed), 0);
        send(b"\x1b[r\x1b[12;80HX\x1bDY"); // One full scroll, not two.
        assert_eq!(HIST_COUNT.load(Relaxed), 1);
        assert_eq!(history_line(0)[0][0], b'A' as u32);
        assert_eq!(cell(11, 79), b'Y' as u32);
        for (y, bits) in confont::ascii(b'Y').unwrap().iter().enumerate() {
            for x in 0..8 {
                let expected = if bits & (0x80 >> x) != 0 { PALETTE[7] } else { 0 };
                assert_eq!(pixels[(11 * 16 + y) * STRIDE + 79 * 8 + x], expected);
            }
        }
        assert!(pixels.chunks_exact(STRIDE).all(|row| row[640..].iter().all(|&v| v == PAD)));
    }
}
