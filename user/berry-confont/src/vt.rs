//! Stateless VT helpers shared with x86 EFI. The stream/screen below works entirely
//! on caller-owned cells: no allocator, hardware access or global decoder state.

/// A continuation belongs to the preceding glyph. It is never a blank cell.
pub const WIDE_TAIL: u32 = u32::MAX;

/// Linux VT 缺省 16 色板（0x00RRGGBB，BGRX 内存序直写）。
pub const PALETTE: [u32; 16] = [
    0x0000_0000,
    0x00AA_0000,
    0x0000_AA00,
    0x00AA_5500,
    0x0000_00AA,
    0x00AA_00AA,
    0x0000_AAAA,
    0x00AA_AAAA,
    0x0055_5555,
    0x00FF_5555,
    0x0055_FF55,
    0x00FF_FF55,
    0x0055_55FF,
    0x00FF_55FF,
    0x0055_FFFF,
    0x00FF_FFFF,
];

/// 属性标记位。
const BOLD: u8 = 1;
const DIM: u8 = 2;
pub const UNDERLINE: u8 = 4;
const REVERSE: u8 = 8;

/// 颜色编码：`0x01..` = 基本色板下标（0..=15，值 = 0x0100_0000|idx，
/// 粗体在解析时促亮）；`0x02..` = 精确 RGB（值 = 0x0200_0000|rgb）。
pub const BASIC: u32 = 0x0100_0000;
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
pub type Cell = [u32; 3];

/// 解析后的有效前景色（粗体促亮、暗淡压暗）。
pub fn effective(kind: u32, flags: u8) -> u32 {
    let base = kind & 0x00FF_FFFF;
    if kind & 0xFF00_0000 == BASIC {
        let idx = if flags & BOLD != 0 && base < 8 {
            base + 8
        } else {
            base
        };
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

/// CSI 参数解析：'?' 前缀 + 分号/冒号数值表（空段 = 0；越界段饱和 u32；
/// ':' 冒号子参并作分隔——SGR 38:5:N 罕见形态折到 38;5;N）。
pub fn csi_params(buf: &[u8]) -> (bool, [u32; 8], usize) {
    let mut private = false;
    let mut vals = [0u32; 8];
    let mut n = 0;
    let mut cur: u32 = 0;
    let mut any = false;
    for (i, &b) in buf.iter().enumerate() {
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

#[derive(Clone, Copy)]
pub struct Pen {
    pub fg: u32,
    pub bg: u32,
    pub flags: u8,
}

impl Default for Pen {
    fn default() -> Self {
        Self {
            fg: BASIC | 7,
            bg: BASIC,
            flags: 0,
        }
    }
}

impl Pen {
    pub fn rgb(fg: u32, bg: u32) -> Self {
        Self {
            fg: EXACT | fg,
            bg: EXACT | bg,
            flags: 0,
        }
    }

    pub fn cell(self, cp: u32) -> Cell {
        let (mut fg, mut bg) = (effective(self.fg, self.flags), effective(self.bg, 0));
        if self.flags & REVERSE != 0 {
            core::mem::swap(&mut fg, &mut bg);
        }
        [cp, fg, bg | (((self.flags & UNDERLINE) as u32) << 24)]
    }

    pub fn sgr(&mut self, mut args: &[u32], reset: Pen) {
        while let Some((&p, rest)) = args.split_first() {
            args = rest;
            match p {
                0 => *self = reset,
                1 => self.flags |= BOLD,
                2 => self.flags |= DIM,
                4 => self.flags |= UNDERLINE,
                7 => self.flags |= REVERSE,
                22 => self.flags &= !(BOLD | DIM),
                24 => self.flags &= !UNDERLINE,
                27 => self.flags &= !REVERSE,
                30..=37 => self.fg = BASIC | (p - 30),
                40..=47 => self.bg = BASIC | (p - 40),
                90..=97 => self.fg = BASIC | (p - 90 + 8),
                100..=107 => self.bg = BASIC | (p - 100 + 8),
                39 => self.fg = reset.fg,
                49 => self.bg = reset.bg,
                38 | 48 => {
                    let (color, used) = match *args {
                        [5, n, ..] => (color_256(n), 2),
                        [2, r, g, b, ..] => {
                            ((r.min(255) << 16) | (g.min(255) << 8) | b.min(255), 4)
                        }
                        _ => break,
                    };
                    args = &args[used..];
                    if p == 38 {
                        self.fg = EXACT | color;
                    } else {
                        self.bg = EXACT | color;
                    }
                }
                _ => {}
            }
        }
    }
}

/// Recover a complete glyph, never an independent blank for a wide tail.
/// The caller chooses byte order for the RGB colors (high byte of bg is flags).
pub fn bitmap(cell: Cell, scratch: &mut [u8; 32]) -> Option<&[u8]> {
    let [cp, _, bg] = cell;
    let bits: &[u8] = match cp {
        WIDE_TAIL => return None,
        0 => &[0; 16],
        1..=127 => crate::ascii(cp as u8).unwrap_or(crate::placeholder()),
        _ => match crate::wide(cp) {
            Some(w) => w,
            None => crate::narrow(cp).unwrap_or(crate::placeholder()),
        },
    };
    if cp == 0 || (bg >> 24) & UNDERLINE as u32 == 0 {
        return Some(bits);
    }
    let stride = bits.len() / 16;
    scratch[..bits.len()].copy_from_slice(bits);
    scratch[14 * stride..15 * stride].fill(0xff);
    Some(&scratch[..bits.len()])
}

#[derive(Default)]
enum Escape {
    #[default]
    Text,
    Esc,
    Csi(usize),
    Discard,
}

/// Incremental non-desktop console. The screen is supplied by the consumer: only
/// ordinary RAM is read, never the device aperture. All positions are cell indices.
pub struct Terminal {
    cols: usize,
    rows: usize,
    pos: usize,
    saved: Option<usize>,
    top: usize,
    bottom: usize,
    pending: bool,
    cursor: bool,
    decode: u64,
    phase: Escape,
    args: [u8; 24],
    pen: Pen,
    reset: Pen,
}

impl Terminal {
    pub fn new(cols: usize, rows: usize, reset: Pen, cursor: bool) -> Option<Self> {
        if cols.checked_mul(rows)? == 0 {
            return None;
        }
        Some(Self {
            cols,
            rows,
            pos: 0,
            saved: None,
            top: 0,
            bottom: rows - 1,
            pending: false,
            cursor,
            decode: 0,
            phase: Escape::Text,
            args: [0; 24],
            pen: reset,
            reset,
        })
    }

    pub fn geometry(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    pub fn write(&mut self, cells: &mut [Cell], input: &[u8], mut paint: impl FnMut(usize, Cell)) {
        if cells.len() != self.cols * self.rows {
            return;
        }
        if self.cursor && !self.pending {
            let i = if cells[self.pos][0] == WIDE_TAIL {
                self.pos.saturating_sub(1)
            } else {
                self.pos
            };
            paint(i, cells[i]);
        }
        let mut grid = Grid {
            cells,
            cols: self.cols,
            paint: &mut paint,
        };
        for &b in input {
            self.step(&mut grid, b);
        }
        if self.cursor && !self.pending {
            paint(self.pos, self.pen.cell(b'_' as u32));
        }
    }

    fn place(&mut self, row: usize, col: usize) {
        self.pos = row.min(self.rows - 1) * self.cols + col.min(self.cols - 1);
        self.pending = false;
    }

    fn newline(&mut self, g: &mut Grid<'_>, col: usize) {
        let row = self.pos / self.cols;
        if row == self.bottom || row == self.rows - 1 {
            g.shift(
                if row == self.bottom { self.top } else { 0 },
                row,
                1,
                false,
                self.pen.cell(0),
            );
            self.place(row, col);
        } else {
            self.place(row + 1, col);
        }
    }

    fn put(&mut self, g: &mut Grid<'_>, mut cp: u32) {
        if self.cols == 1 && crate::width_of(cp) == 2 {
            cp = 0xfffd;
        }
        let width = crate::width_of(cp);
        if self.pending || self.pos % self.cols + width > self.cols {
            self.newline(g, 0);
        }
        let i = self.pos;
        // Overwriting either half invalidates the entire old glyph. Handle
        // both edges: the new wide glyph can straddle two old ones.
        let blank = self.pen.cell(0);
        if i % self.cols > 0 && g.cells[i][0] == WIDE_TAIL {
            g.set(i - 1, blank);
        }
        if i % self.cols + width < self.cols && g.cells[i + width][0] == WIDE_TAIL {
            g.set(i + width, blank);
        }
        if width == 2 {
            g.cells[i + 1] = self.pen.cell(WIDE_TAIL);
        }
        g.set(i, self.pen.cell(cp));
        self.pending = i % self.cols + width == self.cols;
        self.pos += width - usize::from(self.pending);
    }

    fn restore(&mut self) {
        if let Some(i) = self.saved {
            self.pos = i;
            self.pending = false;
        }
    }

    fn step(&mut self, g: &mut Grid<'_>, b: u8) {
        if b == 0x1b {
            self.phase = Escape::Esc;
            self.decode = 0;
            return;
        }
        let (row, col) = (self.pos / self.cols, self.pos % self.cols);
        if b < 32 || b == 127 {
            self.phase = Escape::Text;
            self.decode = 0;
            match b {
                b'\r' => self.place(row, 0),
                b'\n' => self.newline(g, 0),
                b'\t' => self.place(row, (col / 8 + 1).saturating_mul(8)),
                8 | 127 => {
                    if !self.pending {
                        self.pos = self.pos.saturating_sub(1);
                    }
                    self.pending = false;
                }
                12 => {
                    g.erase(0, g.cells.len() - 1, self.pen.cell(0));
                    self.place(0, 0);
                }
                _ => {}
            }
            return;
        }
        match core::mem::take(&mut self.phase) {
            Escape::Esc => match b {
                b'[' => self.phase = Escape::Csi(0),
                b'7' => self.saved = Some(self.pos),
                b'8' => self.restore(),
                b'D' => self.newline(g, col),
                b'M' if row == self.top => {
                    g.shift(row, self.bottom, 1, true, self.pen.cell(0));
                    self.pending = false;
                }
                b'M' => self.place(row.saturating_sub(1), col),
                _ => {}
            },
            Escape::Csi(n) if (0x40..=0x7e).contains(&b) => self.csi(g, b, n),
            Escape::Csi(n)
                if n < self.args.len() && matches!(b, b'0'..=b'9' | b';' | b':' | b'?') =>
            {
                self.args[n] = b;
                self.phase = Escape::Csi(n + 1);
            }
            Escape::Csi(_) | Escape::Discard => {
                if !(0x40..=0x7e).contains(&b) {
                    self.phase = Escape::Discard;
                }
            }
            Escape::Text => {
                if self.decode != 0 && b & 0xc0 != 0x80 {
                    self.put(g, 0xfffd);
                    self.decode = 0;
                }
                let (next, cp) = crate::decode_step(self.decode, b);
                self.decode = next;
                if let Some(c) = cp {
                    self.put(g, c);
                } else if next == 0 {
                    self.put(g, 0xfffd);
                }
            }
        }
    }

    fn csi(&mut self, g: &mut Grid<'_>, fin: u8, n: usize) {
        let (private, v, len) = csi_params(&self.args[..n]);
        if private {
            if v[0] == 25 && matches!(fin, b'h' | b'l') {
                self.cursor = fin == b'h';
            }
            return;
        }
        let p = v[0].max(1) as usize;
        let (row, col) = (self.pos / self.cols, self.pos % self.cols);
        let last = row * self.cols + self.cols - 1;
        let blank = self.pen.cell(0);
        match fin {
            b'm' => self.pen.sgr(&v[..len], self.reset),
            b'H' | b'f' => self.place(p - 1, (v[1] as usize).saturating_sub(1)),
            b'A' => self.place(row.saturating_sub(p), col),
            b'B' | b'e' => self.place(row.saturating_add(p), col),
            b'C' | b'a' => self.place(row, col.saturating_add(p)),
            b'D' => self.place(row, col.saturating_sub(p)),
            b'E' => self.place(row.saturating_add(p), 0),
            b'F' => self.place(row.saturating_sub(p), 0),
            b'G' | b'`' => self.place(row, p - 1),
            b'd' => self.place(p - 1, col),
            b'J' | b'K' => {
                let (start, end) = if fin == b'J' {
                    (0, g.cells.len() - 1)
                } else {
                    (row * self.cols, last)
                };
                match v[0] {
                    0 => g.erase(self.pos, end, blank),
                    1 => g.erase(start, self.pos, blank),
                    _ => g.erase(start, end, blank),
                }
            }
            b'X' => g.erase(self.pos, self.pos.saturating_add(p - 1).min(last), blank),
            b's' => self.saved = Some(self.pos),
            b'u' => self.restore(),
            b'r' => {
                let bottom = if v[1] == 0 {
                    self.rows - 1
                } else {
                    v[1] as usize - 1
                };
                (self.top, self.bottom) = if p - 1 < bottom && bottom < self.rows {
                    (p - 1, bottom)
                } else {
                    (0, self.rows - 1)
                };
                self.place(0, 0);
            }
            b'S' | b'T' => g.shift(self.top, self.bottom, p, fin == b'T', blank),
            b'L' | b'M' if (self.top..=self.bottom).contains(&row) => {
                g.shift(row, self.bottom, p, fin == b'L', blank)
            }
            _ => {}
        }
    }
}

struct Grid<'a> {
    cells: &'a mut [Cell],
    cols: usize,
    paint: &'a mut dyn FnMut(usize, Cell),
}
impl Grid<'_> {
    fn set(&mut self, i: usize, cell: Cell) {
        self.cells[i] = cell;
        if cell[0] != WIDE_TAIL {
            (self.paint)(i, cell);
        }
    }
    fn erase(&mut self, mut a: usize, mut b: usize, blank: Cell) {
        if a % self.cols != 0 && self.cells[a][0] == WIDE_TAIL {
            a -= 1;
        }
        if b % self.cols + 1 < self.cols && self.cells[b + 1][0] == WIDE_TAIL {
            b += 1;
        }
        for i in a..=b {
            self.set(i, blank);
        }
    }
    fn shift(&mut self, top: usize, bottom: usize, n: usize, down: bool, blank: Cell) {
        let start = top * self.cols;
        let end = (bottom + 1) * self.cols;
        let delta = n.min(bottom + 1 - top) * self.cols;
        for offset in 0..end - start {
            let i = if down {
                end - 1 - offset
            } else {
                start + offset
            };
            let cell = if down && i >= start + delta {
                self.cells[i - delta]
            } else if !down && i < end - delta {
                self.cells[i + delta]
            } else {
                blank
            };
            if self.cells[i] != cell {
                self.set(i, cell);
            }
        }
    }
}
