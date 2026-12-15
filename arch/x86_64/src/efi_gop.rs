//! Validated EFI linear framebuffer geometry and supervisor-only mappings.

#[derive(Clone, Copy)]
pub(crate) struct Window {
    pub(crate) base: u64,
    pub(crate) stride: u64,
    pub(crate) height: u64,
    pub(crate) width: u64,
}

impl Window {
    pub(crate) fn decode(base: u64, geometry: u64) -> Option<Self> {
        let (width, height, stride) =
            (geometry & 0xffff, (geometry >> 16) & 0xffff, geometry >> 32);
        if !((1 << 30)..(1 << 39)).contains(&base)
            || base & 3 != 0
            || !(640..=4096).contains(&width)
            || !(200..=2160).contains(&height)
            || stride < width
            || stride > 4096
        {
            return None;
        }
        let last = base.checked_add(stride * height * 4 - 1)?;
        if last >= 1 << 39 {
            return None;
        }
        Some(Self {
            base,
            stride,
            height,
            width,
        })
    }

    /// CPU reports physical address bits via CPUID. Unknown widths never
    /// expand the old 32-bit aperture. Called only once before installing CR3.
    pub(crate) fn fits(self, bits: u8) -> bool {
        let bits = if (32..=52).contains(&bits) {
            bits.min(39)
        } else {
            32
        };
        self.last() < (1u64 << bits)
    }

    fn last(self) -> u64 {
        self.base + self.stride * self.height * 4 - 1
    }

    /// Safety: pdpt and tables must be disjoint, page-aligned, identity-mapped
    /// arrays of 512 and 1024 words respectively. The PDPT has only slot 0 live.
    pub(crate) unsafe fn map(self, pdpt: *mut u64, tables: *mut u64, nx: bool) {
        // At most 4096 * 2160 * 4 bytes, hence at most two adjacent directories.
        let first = (self.base >> 30) as usize;
        let last = self.last();
        let flags = 0x9b | if nx { 1u64 << 63 } else { 0 }; // P RW PWT PCD PS, never US
        core::ptr::write_bytes(tables, 0, 1024);
        for page in (self.base >> 21)..=(last >> 21) {
            let index = page as usize - first * 512;
            tables.add(index).write((page << 21) | flags);
        }
        for slot in first..=(last >> 30) as usize {
            let table = tables.add((slot - first) * 512);
            pdpt.add(slot).write(table as u64 | 3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODE: u64 = (1024 << 32) | (600 << 16) | 800;
    const SIZE: u64 = 1024 * 600 * 4;
    const GIB: u64 = 1 << 30;

    #[repr(align(4096))]
    struct Pages<const N: usize>([u64; N]);

    #[test]
    fn reject_invalid_geometry_and_low_or_wrapped_ranges() {
        for base in [0, GIB - 4, GIB + 1, 512 * GIB - SIZE + 4, u64::MAX - 3] {
            assert!(Window::decode(base, MODE).is_none());
        }
        for mode in [
            0,
            (799 << 32) | (600 << 16) | 800,
            (4097 << 32) | (600 << 16) | 800,
            (1024 << 32) | (2161 << 16) | 800,
            (1024 << 32) | (600 << 16) | 639,
        ] {
            assert!(Window::decode(GIB, mode).is_none());
        }
    }

    #[test]
    fn last_byte_must_fit_cpu_even_with_stride_padding() {
        for bits in 32..=39 {
            let end = 1u64 << bits;
            let w = Window::decode(end - SIZE, MODE).unwrap();
            assert_eq!(w.width, 800);
            assert!(w.fits(bits));
            assert!(!Window::decode(end - SIZE + 4, MODE).is_some_and(|w| w.fits(bits)));
        }
        let high = Window::decode(4 * GIB, MODE).unwrap();
        for bits in [0, 31, 32, 53, 255] {
            assert!(!high.fits(bits));
        }
        assert!(high.fits(36));
    }

    #[test]
    fn every_boundary_maps_only_intersecting_supervisor_leaves() {
        let max = (4096 << 32) | (2160 << 16) | 4096;
        for (base, mode) in [
            (GIB, MODE),
            (2 * GIB - SIZE, MODE),
            (2 * GIB - 4, MODE),
            (4 * GIB - 4, max),
            (4 * GIB, MODE),
            (511 * GIB - 4, max),
            (512 * GIB - SIZE, MODE),
        ] {
            for nx in [false, true] {
                let mut pdpt = Pages([0; 512]);
                pdpt.0[0] = 0x12345007;
                let mut tables = Pages([u64::MAX; 1024]);
                let w = Window::decode(base, mode).unwrap();
                let first = (base / GIB) as usize;
                let last = base + (mode >> 32) * ((mode >> 16) & 0xffff) * 4 - 1;
                unsafe { w.map(pdpt.0.as_mut_ptr(), tables.0.as_mut_ptr(), nx) };
                assert_eq!(pdpt.0[0], 0x12345007);
                for slot in 1..512 {
                    let expected = if (first..=last as usize / GIB as usize).contains(&slot) {
                        (tables.0.as_ptr() as u64 + (slot - first) as u64 * 4096) | 3
                    } else {
                        0
                    };
                    assert_eq!(pdpt.0[slot], expected);
                }
                for (i, word) in tables.0.iter().enumerate() {
                    let addr = first as u64 * GIB + i as u64 * 0x200000;
                    let expected = if addr <= last && addr + 0x1fffff >= base {
                        addr | 0x9b | ((nx as u64) << 63)
                    } else {
                        0
                    };
                    assert_eq!(*word, expected);
                }
            }
        }
    }
}
