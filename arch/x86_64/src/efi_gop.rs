//! Validated EFI linear framebuffer geometry, supervisor aperture and RO alias.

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

    pub(crate) fn valid_layout(self, size: u64, format: u8) -> bool {
        format <= 1 && size >= self.stride * self.height * 4 && self.base.checked_add(size).is_some()
    }

    /// GOP byte order, not host or emulator colour order. Input is 0x00RRGGBB.
    pub(crate) fn pixel_word(format: u8, rgb: u32) -> u32 {
        if format == 0 { rgb.swap_bytes() >> 8 } else { rgb }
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

// A boot-only MMIO VMO for the fixed-window exec kernel (no dynamic VMAR).
// The supervisor 2 MiB leaves above must NEVER become user-accessible. Use
// separate 4 KiB leaves, only where the entire page lies inside GOP's grant.
#[cfg(any(feature = "bsh-exec", test))]
#[repr(C, align(4096))]
pub(crate) struct FbTables {
    pdpt: [u64; 512],
    pd: [u64; 512],
    pt: [u64; 17 * 512], // ceil(4096 * 2160 * 4 / 2 MiB)
}

#[cfg(any(feature = "bsh-exec", test))]
impl FbTables {
    pub(crate) const EMPTY: Self = Self { pdpt: [0; 512], pd: [0; 512], pt: [0; 17 * 512] };
    pub(crate) const SLOT: usize = 255; // separate canonical low-half PML4 slot
    pub(crate) const VA: u64 = (Self::SLOT as u64) << 39;
    const RO: u64 = (1 << 63) | 5; // NX, user, present; R/W clear at every level
    const MMIO: u64 = Self::RO | 0x18; // PCD/PWT identical to the supervisor alias

    /// Prepare once in pinned identity-mapped BSS before any user executes.
    /// Return the private PML4 entry; publishing it is a separate session grant.
    pub(crate) fn prepare(&mut self, w: Window, size: u64) -> Option<u64> {
        let pages = (w.stride * w.height * 4).div_ceil(4096) as usize;
        if self.pdpt[0] != 0 || w.base & 4095 != 0 || pages > self.pt.len() || pages as u64 * 4096 > size {
            return None;
        }
        for i in 0..pages {
            self.pt[i] = (w.base + i as u64 * 4096) | Self::MMIO;
        }
        for i in 0..pages.div_ceil(512) {
            self.pd[i] = core::ptr::addr_of!(self.pt[i * 512]) as u64 | Self::RO;
        }
        self.pdpt[0] = self.pd.as_ptr() as u64 | Self::RO;
        Some(self.pdpt.as_ptr() as u64 | Self::RO)
    }
}

// Distinct from the shell's read-only table. A present leaf is copied only
// from that validated aperture; no huge-page, cache-type or executable alias.
// The fixed EFI preview supports at most 4 MiB at berry_exec::FB_VA.
#[cfg(any(all(feature = "bsh-ipc", feature = "bsh-archive"), test))]
#[repr(C, align(4096))]
pub(crate) struct ServiceFb {
    pd: [u64; 512],
    pt: [u64; 1024],
}

#[cfg(any(all(feature = "bsh-ipc", feature = "bsh-archive"), test))]
impl ServiceFb {
    pub(crate) const EMPTY: Self = Self { pd: [0; 512], pt: [0; 1024] };
    const VA: usize = 0x7100_0000;
    pub(crate) const SLOT: usize = Self::VA >> 30;

    pub(crate) fn prepare(&mut self, ro: &FbTables) -> Option<u64> {
        if ro.pt[0] == 0 || ro.pt[self.pt.len()] != 0 { return None; }
        for (dst, &src) in self.pt.iter_mut().zip(&ro.pt) {
            if src != 0 { *dst = src | 2; }
        }
        for i in 0..2 {
            if self.pt[i * 512] != 0 {
                self.pd[((Self::VA >> 21) & 511) + i] =
                    core::ptr::addr_of!(self.pt[i * 512]) as u64 | FbTables::RO | 2;
            }
        }
        Some(self.pd.as_ptr() as u64 | FbTables::RO | 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_mapping_is_bounded_and_does_not_upgrade_shell() {
        let mut ro = FbTables::EMPTY;
        let mut service = ServiceFb::EMPTY;
        assert!(service.prepare(&ro).is_none());
        let win = Window { base: 0xc000_0000, width: 1280, height: 800, stride: 1280 };
        ro.prepare(win, 4096000).unwrap();
        let root = service.prepare(&ro).unwrap();
        assert_eq!(ServiceFb::SLOT, 1);
        assert_eq!(root & (FbTables::RO | 2), FbTables::RO | 2);
        assert_eq!(service.pd.iter().filter(|&&e| e != 0).count(), 2);
        for i in 0..1000 {
            assert_eq!(ro.pt[i], (win.base + i as u64 * 4096) | FbTables::MMIO);
            assert_eq!(service.pt[i], ro.pt[i] | 2);
        }
        assert!(service.pt[1000..].iter().all(|&e| e == 0));
        ro.pt[1024] = 1;
        assert!(service.prepare(&ro).is_none());
    }

    const MODE: u64 = (1024 << 32) | (600 << 16) | 800;
    const SIZE: u64 = 1024 * 600 * 4;
    const GIB: u64 = 1 << 30;

    #[repr(align(4096))]
    struct Pages<const N: usize>([u64; N]);

    #[test]
    fn format_and_aperture_are_firmware_facts() {
        let w = Window::decode(GIB, MODE).unwrap();
        assert!(w.valid_layout(SIZE, 0) && w.valid_layout(SIZE, 1));
        assert!(!w.valid_layout(SIZE - 1, 0));
        assert!(!w.valid_layout(u64::MAX, 0));
        assert!(!w.valid_layout(SIZE, 2) && !w.valid_layout(SIZE, 3));
        assert_eq!(Window::pixel_word(0, 0x20c878).to_le_bytes(), [0x20, 0xc8, 0x78, 0]);
        assert_eq!(Window::pixel_word(1, 0x20c878).to_le_bytes(), [0x78, 0xc8, 0x20, 0]);
    }

    #[test]
    fn user_alias_has_only_complete_authorized_ro_nx_device_pages() {
        let mut tables = FbTables::EMPTY;
        let odd = Window::decode(GIB, (801 << 32) | (600 << 16) | 800).unwrap();
        assert!(tables.prepare(odd, 801 * 600 * 4).is_none()); // partial last page
        let offset = Window::decode(GIB + 4, MODE).unwrap();
        assert!(tables.prepare(offset, SIZE).is_none());
        assert_eq!(FbTables::VA >> 39, FbTables::SLOT as u64);
        for mode in [MODE, (4096 << 32) | (2160 << 16) | 4096] {
            let mut tables = FbTables::EMPTY;
            let w = Window::decode(4 * GIB - 4096, mode).unwrap();
            let pages = (w.stride * w.height * 4 / 4096) as usize;
            let root = tables.prepare(w, pages as u64 * 4096 + 4096).unwrap();
            assert!(tables.prepare(w, pages as u64 * 4096).is_none()); // never retarget a live grant
            let ro = (1u64 << 63) | 5;
            assert_eq!(root, tables.pdpt.as_ptr() as u64 | ro);
            assert_eq!(tables.pdpt[0], tables.pd.as_ptr() as u64 | ro);
            assert!(tables.pdpt[1..].iter().all(|&e| e == 0));
            for (i, &entry) in tables.pd.iter().enumerate() {
                let expected = if i * 512 < pages { tables.pt[i * 512..].as_ptr() as u64 | ro } else { 0 };
                assert_eq!(entry, expected);
            }
            for (i, &entry) in tables.pt.iter().enumerate() {
                let expected = if i < pages { (w.base + i as u64 * 4096) | ro | 0x18 } else { 0 };
                assert_eq!(entry, expected);
            }
        }
    }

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
