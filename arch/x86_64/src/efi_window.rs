//! EFI diagnostic window output, kept independent of the serial input path.

use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

#[path = "efi_gop.rs"]
mod gop;
pub(super) use gop::Window;

impl Window {
    pub(super) fn start(self) {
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
        for &byte in b"BerryOS x86 EFI console\n\n" {
            put(byte);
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

pub(super) fn put(byte: u8) {
    let Some(window) = Window::decode(BASE.load(Relaxed), GEOMETRY.load(Relaxed)) else {
        return;
    };
    let columns = (window.width / 8) as usize;
    let mut cursor = CURSOR.load(Relaxed);
    if byte == 12 {
        for y in 0..window.height {
            for x in 0..window.width {
                window.pixel(x, y, 0);
            }
        }
        CURSOR.store(0, Relaxed);
        return;
    }
    if byte == 8 {
        CURSOR.store(cursor.saturating_sub(1), Relaxed);
        return;
    }
    if byte == b'\n' && cursor < columns * (window.height / 16) as usize {
        cursor += columns - cursor % columns;
    }
    let rows = (window.height / 16) as usize;
    if cursor >= rows * columns {
        // Copy top-down by complete aligned pixels. The stride padding belongs
        // to the firmware and must not be touched or used as console storage.
        let end = (rows * 16) as u64;
        for y in 0..end {
            for x in 0..columns as u64 * 8 {
                let color = if y + 16 < end {
                    let src = window.base + ((y + 16) * window.stride + x) * 4;
                    unsafe { core::ptr::read_volatile(src as *const u32) }
                } else {
                    0
                };
                window.pixel(x, y, color);
            }
        }
        cursor -= columns;
    }
    CURSOR.store(cursor, Relaxed);
    if byte == b'\n' {
        return;
    }
    let (x, y) = (cursor % columns, cursor / columns);
    if let Some(glyph) = berry_fbcon::font::glyph(byte) {
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..8 {
                let white = bits & (0x80 >> col) != 0;
                window.pixel(
                    (x * 8 + col) as u64,
                    (y * 16 + row) as u64,
                    if white { 0x00ff_ffff } else { 0 },
                );
            }
        }
        CURSOR.store(cursor + 1, Relaxed);
    }
}
