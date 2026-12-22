//! Console-task mirror on the measured linear GOP aperture. No GUI server,
//! firmware calls, or polling of a virtual GPU after ExitBootServices.
//!
//! Shared VT cells are the source of truth. Only the head draws a wide glyph;
//! scrolling replays cell changes without ever reading the device aperture.
use alloc::vec::Vec;
use berry_confont::{
    vt::{self, Cell, Pen, Terminal},
    GLYPH_H, GLYPH_W,
};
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
    if !usable(&gop) {
        return;
    }
    let (w, h, stride) = (gop.width as u64, gop.height as u64, gop.stride as u64);
    MODE.store(
        w | (h << 16) | (stride << 32) | ((gop.format as u64) << 48),
        Ordering::Release,
    );
}

pub struct Mirror {
    surface: Surface,
    cells: Vec<Cell>,
    terminal: Terminal,
}

struct Surface {
    width: usize,
    height: usize,
    pitch: usize,
    bgr: bool,
}

impl Mirror {
    pub fn take() -> Option<Self> {
        let mode = MODE.swap(0, Ordering::AcqRel);
        if mode == 0 {
            return None;
        }
        let surface = Surface {
            width: (mode & 0xffff) as usize,
            height: ((mode >> 16) & 0xffff) as usize,
            pitch: ((mode >> 32) & 0xffff) as usize / 4,
            bgr: mode >> 48 == 1,
        };
        let (cols, rows) = (surface.width / GLYPH_W, surface.height / GLYPH_H);
        let pen = Pen::rgb(0xeeeeee, 0);
        let terminal = Terminal::new(cols, rows, pen, true)?;
        let mut cells = Vec::new();
        cells.try_reserve_exact(cols * rows).ok()?;
        cells.resize(cols * rows, pen.cell(0));
        for y in 0..surface.height {
            for x in 0..surface.width {
                surface.pixel(x, y, 0);
            }
        }
        Some(Self {
            surface,
            cells,
            terminal,
        })
    }

    pub fn write(&mut self, bytes: &[u8]) {
        let surface = &self.surface;
        self.terminal
            .write(&mut self.cells, bytes, |i, cell| surface.paint(i, cell));
    }
}

impl Surface {
    fn pixel(&self, x: usize, y: usize, color: u32) {
        debug_assert!(x < self.width && y < self.height);
        let base = (KERNEL_VA_BASE + (gop_base() & 0x3fff_ffff)) as *mut u32;
        // SAFETY: configure checked the handoff extent against the two mapped
        // device blocks. All callers clip to full cells or to the visible rect.
        unsafe { base.add(y * self.pitch + x).write_volatile(color) };
    }

    fn pack(&self, rgb: u32) -> u32 {
        let rgb = rgb & 0xffffff;
        if self.bgr {
            rgb
        } else {
            rgb.swap_bytes() >> 8
        }
    }

    fn paint(&self, i: usize, cell: Cell) {
        let mut scratch = [0; 32];
        let Some(bits) = vt::bitmap(cell, &mut scratch) else {
            return;
        };
        let (fg, bg) = (self.pack(cell[1]), self.pack(cell[2]));
        let cols = self.width / GLYPH_W;
        let (x, y) = (i % cols * GLYPH_W, i / cols * GLYPH_H);
        for (dy, row) in bits.chunks_exact(bits.len() / GLYPH_H).enumerate() {
            for (n, &byte) in row.iter().enumerate() {
                for bit in 0..8 {
                    self.pixel(
                        x + n * 8 + bit,
                        y + dy,
                        if byte & (128 >> bit) != 0 { fg } else { bg },
                    );
                }
            }
        }
    }
}
