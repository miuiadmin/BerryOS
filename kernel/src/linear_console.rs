//! Console-task mirror on the measured linear GOP aperture. No GUI server,
//! firmware calls, or polling of a virtual GPU after ExitBootServices.
//!
//! 统一控制台字体面（wip/x86-shell-font）：字形源 = `berry-confont`
//! （BerrySansSC 点阵，与 x86 EFI 窗口同表）——ASCII 窄形/CJK 宽形/Latin
//! 窄形 + UTF-8 增量解码。cell 模型 `Vec<u32>`（0 = 空白；宽形头格存码
//! 点、尾格存 0，头格渲染覆盖两格）。宽形行尾剩一格先折行。
use alloc::{vec, vec::Vec};
use berry_confont::{ascii, decode_step, narrow, placeholder, wide, GLYPH_H, GLYPH_W};
use berry_hal_aarch64::{gop_base, ALT_GOP_LEN, KERNEL_VA_BASE};
use core::sync::atomic::{AtomicU64, Ordering};

// Published once before scheduling; only the console task may take the surface.
static MODE: AtomicU64 = AtomicU64::new(0);

pub fn usable(gop: &crate::handoff::GopInfo) -> bool {
    let (w, h, stride) = (gop.width as u64, gop.height as u64, gop.stride as u64);
    if !berry_hal_aarch64::alt_board()
        || gop.fb_pa != gop_base() as u64
        || gop.format > 1
        || !(320..=4096).contains(&w)
        || !(192..=2160).contains(&h)
        || stride < w * 4
        || stride % 4 != 0
        || stride > 0xffff
        || stride * h > ALT_GOP_LEN as u64
    {
        return false;
    }
    true
}

pub fn configure(gop: crate::handoff::GopInfo) {
    if !usable(&gop) { return; }
    let (w, h, stride) = (gop.width as u64, gop.height as u64, gop.stride as u64);
    MODE.store(w | (h << 16) | (stride << 32), Ordering::Release);
}

pub struct Mirror {
    width: usize,
    height: usize,
    pitch: usize,
    cols: usize,
    /// 码点 cell（0 = 空白；宽形头格码点 + 尾格 0）。滚动重绘以 cell 差
    /// 异为据（从不读设备内存）。
    cells: Vec<u32>,
    pos: usize,
    escape: u8,
    /// UTF-8 增量解码态（berry_confont::decode_step 的打包）。
    decode: u64,
}

impl Mirror {
    pub fn take() -> Option<Self> {
        let mode = MODE.swap(0, Ordering::AcqRel);
        if mode == 0 {
            return None;
        }
        let width = (mode & 0xffff) as usize;
        let height = ((mode >> 16) & 0xffff) as usize;
        let pitch = (mode >> 32) as usize / 4;
        let cols = width / GLYPH_W;
        let mut m = Self {
            width,
            height,
            pitch,
            cols,
            cells: vec![b' ' as u32; cols * (height / GLYPH_H)],
            pos: 0,
            escape: 0,
            decode: 0,
        };
        m.clear();
        Some(m)
    }

    fn pixel(&self, x: usize, y: usize, color: u32) {
        debug_assert!(x < self.width && y < self.height);
        let base = (KERNEL_VA_BASE + (gop_base() & 0x3fff_ffff)) as *mut u32;
        // SAFETY: configure checked the handoff extent against the two mapped
        // device blocks. All callers clip to full cells or to the visible rect.
        unsafe { base.add(y * self.pitch + x).write_volatile(color) };
    }

    fn clear(&mut self) {
        self.pos = 0;
        self.decode = 0;
        self.cells.fill(b' ' as u32);
        for y in 0..self.height {
            for x in 0..self.width {
                self.pixel(x, y, 0);
            }
        }
    }

    /// 单格渲染：码点按类 blit（ASCII/CJK 宽/Latin 窄/占位框）。宽形跨
    /// 两格（尾格存 0，由头格覆盖）。
    fn paint(&self, i: usize, cp: u32) {
        let x = i % self.cols * GLYPH_W;
        let y = i / self.cols * GLYPH_H;
        let lit = |bit: bool| if bit { 0x00eeeeee } else { 0 };
        if cp == 0 {
            for dy in 0..GLYPH_H {
                for dx in 0..GLYPH_W {
                    self.pixel(x + dx, y + dy, 0);
                }
            }
            return;
        }
        if let Some(g) = wide(cp) {
            for dy in 0..GLYPH_H {
                let (hi, lo) = (g[dy * 2], g[dy * 2 + 1]);
                for dx in 0..8 {
                    self.pixel(x + dx, y + dy, lit(hi & (0x80 >> dx) != 0));
                }
                for dx in 0..8 {
                    self.pixel(x + 8 + dx, y + dy, lit(lo & (0x80 >> dx) != 0));
                }
            }
            return;
        }
        let g: &[u8; 16] = if cp < 0x80 {
            match ascii(cp as u8) {
                Some(g) => g,
                None => return,
            }
        } else if let Some(g) = narrow(cp) {
            g
        } else {
            placeholder()
        };
        for (dy, &row) in g.iter().enumerate() {
            for dx in 0..GLYPH_W {
                self.pixel(x + dx, y + dy, lit(row & (0x80 >> dx) != 0));
            }
        }
    }

    fn scroll(&mut self) {
        if self.pos < self.cells.len() {
            return;
        }
        // Never read from device memory to scroll. Repaint only changed cells.
        for i in 0..self.cells.len() {
            let ch = self.cells.get(i + self.cols).copied().unwrap_or(b' ' as u32);
            if self.cells[i] != ch {
                self.cells[i] = ch;
                self.paint(i, ch);
            }
        }
        self.pos -= self.cols;
    }

    /// 码点落格（含宽形两格占位与行尾折行）。控制字节在 write 里先于
    /// 解码器处理并复位半途序列。
    fn put_codepoint(&mut self, cp: u32) {
        if cp < 0x20 || cp == 0x7F {
            return;
        }
        let width = berry_confont::width_of(cp);
        // 宽形行尾仅剩一格：先折到下一行首。
        if width == 2 && self.pos % self.cols == self.cols - 1 {
            self.pos += 1;
            self.scroll();
        }
        if self.pos >= self.cells.len() {
            return;
        }
        self.cells[self.pos] = cp;
        self.paint(self.pos, cp);
        if width == 2 && self.pos + 1 < self.cells.len() {
            self.cells[self.pos + 1] = 0;
            self.paint(self.pos + 1, 0);
        }
        self.pos += width;
        self.scroll();
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.paint(self.pos, self.cells[self.pos]);
        for &b in bytes {
            // bsh clear and editor control sequences may span channel messages.
            if self.escape != 0 {
                self.escape = match (self.escape, b) {
                    (1, b'[') => 2,
                    (2, b'2') => 3,
                    (3, b'J') => {
                        self.clear();
                        0
                    }
                    (2, b'H') => {
                        self.pos = 0;
                        0
                    }
                    _ => 0,
                };
                continue;
            }
            match b {
                0x1b => {
                    self.escape = 1;
                    self.decode = 0;
                }
                b'\n' => {
                    self.pos += self.cols - self.pos % self.cols;
                    self.decode = 0;
                }
                b'\r' => {
                    self.pos -= self.pos % self.cols;
                    self.decode = 0;
                }
                8 | 127 => {
                    self.pos = self.pos.saturating_sub(1);
                    self.decode = 0;
                }
                _ => {
                    let (state, cp) = decode_step(self.decode, b);
                    self.decode = state;
                    if let Some(cp) = cp {
                        self.put_codepoint(cp);
                    }
                }
            }
            self.scroll();
        }
        self.paint(self.pos, b'_' as u32);
    }
}
