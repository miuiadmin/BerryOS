//! Console-task mirror on the measured linear GOP aperture. No GUI server,
//! firmware calls, or polling of a virtual GPU after ExitBootServices.
use alloc::{vec, vec::Vec};
use berry_fbcon::font::{glyph, GLYPH_H, GLYPH_W};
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
    cells: Vec<u8>,
    pos: usize,
    escape: u8,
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
            cells: vec![b' '; cols * (height / GLYPH_H)],
            pos: 0,
            escape: 0,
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
        self.cells.fill(b' ');
        for y in 0..self.height {
            for x in 0..self.width {
                self.pixel(x, y, 0);
            }
        }
    }

    fn paint(&self, i: usize, ch: u8) {
        let x = i % self.cols * GLYPH_W;
        let y = i / self.cols * GLYPH_H;
        let Some(g) = glyph(ch) else { return };
        for (dy, &row) in g.iter().enumerate() {
            for dx in 0..GLYPH_W {
                let lit = row & (0x80 >> dx) != 0;
                self.pixel(x + dx, y + dy, if lit { 0x00eeeeee } else { 0 });
            }
        }
    }

    fn scroll(&mut self) {
        if self.pos < self.cells.len() {
            return;
        }
        // Never read from device memory to scroll. Repaint only changed cells.
        for i in 0..self.cells.len() {
            let ch = self.cells.get(i + self.cols).copied().unwrap_or(b' ');
            if self.cells[i] != ch {
                self.cells[i] = ch;
                self.paint(i, ch);
            }
        }
        self.pos -= self.cols;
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
                0x1b => self.escape = 1,
                b'\n' => self.pos += self.cols - self.pos % self.cols,
                b'\r' => self.pos -= self.pos % self.cols,
                8 | 127 => self.pos = self.pos.saturating_sub(1),
                32..=126 => {
                    self.cells[self.pos] = b;
                    self.paint(self.pos, b);
                    self.pos += 1;
                }
                _ => continue,
            }
            self.scroll();
        }
        self.paint(self.pos, b'_');
    }
}
