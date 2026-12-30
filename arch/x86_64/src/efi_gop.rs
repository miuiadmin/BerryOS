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
    // Ordinary RAM, never a writable alias of the shell's device VMO.
    frames: [[u64; 1024]; 2],
    backing: [usize; 2],
    created: usize,
    bytes: usize,
}

#[cfg(any(all(feature = "bsh-ipc", feature = "bsh-archive"), test))]
impl ServiceFb {
    pub(crate) const EMPTY: Self = Self {
        pd: [0; 512], pt: [0; 1024], frames: [[0; 1024]; 2],
        backing: [0; 2], created: 0, bytes: 0,
    };
    const VA: usize = 0x7100_0000;
    pub(crate) const SLOT: usize = Self::VA >> 30;
    pub(crate) const VMAR: u32 = 0x1_6000;
    const RW_NX: u64 = FbTables::RO | 2;

    pub(crate) fn prepare(&mut self, ro: &FbTables) -> Option<u64> {
        if self.bytes != 0 || ro.pt[0] == 0 || ro.pt[self.pt.len()] != 0 { return None; }
        for (dst, &src) in self.pt.iter_mut().zip(&ro.pt) {
            if src != 0 {
                *dst = src | 2;
                self.bytes += 4096;
            }
        }
        for i in 0..2 {
            if self.pt[i * 512] != 0 {
                self.pd[((Self::VA >> 21) & 511) + i] =
                    core::ptr::addr_of!(self.pt[i * 512]) as u64 | FbTables::RO | 2;
            }
        }
        Some(self.pd.as_ptr() as u64 | FbTables::RO | 2)
    }

    pub(crate) fn size(&self) -> usize {
        self.bytes
    }

    /// Synthetic frame handles are confined to the service-frame VMAR range.
    /// They identify supervisor-owned RAM leases, not generic user-created
    /// VMOs, and are never accepted as a creation authority.
    pub(crate) fn frame_handle(&self, h: u32) -> Option<usize> {
        let i = h.wrapping_sub(Self::VMAR + 1) as usize;
        (i < self.created && self.backing[i] != 0).then_some(i)
    }

    pub(crate) fn mapped_at(&self, h: u32, va: u64) -> bool {
        let Some(i) = self.frame_handle(h) else { return false };
        va == (Self::VA + ((i + 1) << 22)) as u64
            && self.pd[(va as usize >> 21) & 511] != 0
    }

    /// Read a leased frame through the existing VMO_READ request-block op.
    /// This observes the supervisor-owned backing and does not create, resize,
    /// or remap it.
    pub(crate) unsafe fn read(&self, h: u32, dst: *mut u8, offset: usize, len: usize) -> Result<(), i32> {
        let Some(i) = self.frame_handle(h) else { return Err(-9) };
        let end = offset.checked_add(len).ok_or(-22)?;
        if end > self.bytes || len == 0 || dst.is_null() {
            return Err(-22);
        }
        core::ptr::copy_nonoverlapping((self.backing[i] + offset) as *const u8, dst, len);
        Ok(())
    }

    // The fixed-window loader zeroes each whole window once. Borrow only the
    // unused tail BELOW its guard, never text, stack, TLS or a live user page.
    // The caller supplies already staged, distinct, non-display windows. Their
    // PTEs are immutable until the cohort is destroyed; no restaging or reuse.
    // Like the shell's IPC_VMO_CREATE, commit eagerly before publishing a
    // handle. Failure consumes no slot. No partial commits or resizing.
    pub(crate) fn create<'a>(&mut self, len: usize,
        mut holes: impl Iterator<Item = (usize, &'a [u64])>) -> Result<u32, i32> {
        if len == 0 || len != self.bytes { return Err(-22); }
        if self.created == self.backing.len() { return Err(-12); }
        let pa = holes.find_map(|(base, pt)| {
            let start = pt.len().checked_sub(self.bytes / 4096)?;
            let pa = base.checked_add(start * 4096)?;
            (pa != 0 && pa % 4096 == 0 && pa.checked_add(len).is_some()
                && self.backing.iter().all(|&other| other == 0 || other.abs_diff(pa) >= len)
                && pt[start..].iter().all(|&pte| pte == 0)).then_some(pa)
        }).ok_or(-12)?;
        self.backing[self.created] = pa;
        self.created += 1;
        Ok(Self::VMAR + self.created as u32)
    }

    pub(crate) fn map(&mut self, root: u32, h: u32, va: u64, rights: u64) -> Result<(), i32> {
        let i = h.wrapping_sub(Self::VMAR + 1) as usize;
        if root != Self::VMAR || i >= self.created { return Err(-9); }
        let pa = self.backing[i];
        // A dedicated 4 MiB aperture per object, not a caller-selected VA.
        if rights != 3 || va != (Self::VA + ((i + 1) << 22)) as u64 { return Err(-22); }
        let pde = (va as usize >> 21) & 511;
        if self.pd[pde] != 0 || self.pd[pde + 1] != 0 { return Err(-22); }
        for p in 0..self.bytes / 4096 {
            self.frames[i][p] = (pa + p * 4096) as u64 | Self::RW_NX;
        }
        for n in 0..self.bytes.div_ceil(1 << 21) {
            self.pd[pde + n] = core::ptr::addr_of!(self.frames[i][512 * n]) as u64 | Self::RW_NX;
        }
        Ok(())
    }

    /// SAFETY: all child windows and this PDPT entry have been withdrawn and
    /// CR3 reloaded; the supervisor identity map covers both borrowed tails.
    pub(crate) unsafe fn revoke(&mut self) {
        for pa in self.backing {
            if pa != 0 { core::ptr::write_bytes(pa as *mut u8, 0, self.bytes); }
        }
        *self = Self::EMPTY;
    }

    /// Retire the lease pair while the cohort lives on (slice 4.13 hot stop):
    /// both borrowed tails are scrubbed, both lease names die and the two
    /// frame apertures leave the service directory. The GOP scanout mapping
    /// from `prepare` stays; a later guifbd generation may `create` again.
    ///
    /// SAFETY: same as `revoke` — no child window or service slot is live.
    pub(crate) unsafe fn release(&mut self) {
        for i in 0..self.backing.len() {
            if self.backing[i] != 0 {
                core::ptr::write_bytes(self.backing[i] as *mut u8, 0, self.bytes);
            }
            // Same directory slots `map` published for this object.
            let pde = ((Self::VA >> 21) & 511) + ((i + 1) << 1);
            self.pd[pde..pde + 2].fill(0);
            self.frames[i].fill(0);
        }
        self.backing = [0; 2];
        self.created = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_pair_requires_disjoint_holes_whole_commit_and_fixed_rw_nx() {
        let mut ro = FbTables::EMPTY;
        let mut fb = ServiceFb::EMPTY;
        let win = Window { base: 0xc000_0000, width: 1280, height: 800, stride: 1280 };
        ro.prepare(win, 4096000).unwrap();
        fb.prepare(&ro).unwrap();
        let root = ServiceFb::VMAR;
        let va = 0x7140_0000;
        assert_eq!(fb.size(), 4096000);
        assert_eq!(fb.map(root, root + 1, va, 3), Err(-9));
        let mut pt = [0; 1000];
        pt[999] = 5;
        assert_eq!(fb.create(4096000, [(0x1000000, &pt[..])].into_iter()), Err(-12));
        pt[999] = 0;
        let holes = [(0x1000000, &pt[..]), (0x1800000, &pt[..])];
        assert_eq!(fb.create(4096, holes.into_iter()), Err(-22));
        let a = fb.create(4096000, holes.into_iter()).unwrap();
        assert_eq!(fb.create(4096000, holes[..1].iter().copied()), Err(-12));
        assert_eq!(fb.create(4096000, [(0x1001000, &pt[..])].into_iter()), Err(-12));
        let b = fb.create(4096000, holes.into_iter()).unwrap();
        assert_eq!(fb.create(4096000, holes.into_iter()), Err(-12));
        assert_eq!(fb.map(0, a, va, 3), Err(-9));
        assert_eq!(fb.map(root, b, va, 3), Err(-22));
        for (bad, rights) in [(0x7100_0000, 3), (va + 1, 3), (u64::MAX, 3), (va, 2), (va, 7)] {
            assert_eq!(fb.map(root, a, bad, rights), Err(-22));
        }
        fb.map(root, a, va, 3).unwrap();
        assert_eq!(fb.map(root, a, va, 3), Err(-22));
        fb.map(root, b, 0x7180_0000, 3).unwrap();
        for (i, (pa, _)) in holes.into_iter().enumerate() {
            for p in 0..1000 {
                assert_eq!(fb.frames[i][p], (pa + p * 4096) as u64 | (1 << 63) | 7);
            }
            assert!(fb.frames[i][1000..].iter().all(|&p| p == 0));
        }
    }

    #[test]
    fn teardown_scrubs_pages_and_revokes_frame_handles() {
        let mut fb = ServiceFb::EMPTY;
        let mut ram = Pages([u64::MAX; 1024]);
        let base = ram.0.as_mut_ptr() as usize;
        fb.bytes = 4096;
        let h = fb.create(4096, [(base, &[0u64, 0][..])].into_iter()).unwrap();
        fb.map(ServiceFb::VMAR, h, 0x7140_0000, 3).unwrap();
        // SAFETY: the aligned storage is exclusively owned by this test.
        unsafe { fb.revoke() };
        assert!(ram.0[..512].iter().all(|&v| v == u64::MAX));
        assert!(ram.0[512..].iter().all(|&v| v == 0));
        assert!(fb.pd.iter().all(|&x| x == 0));
        assert_eq!(fb.map(ServiceFb::VMAR, h, 0x7140_0000, 3), Err(-9));
        assert_eq!(fb.frame_handle(h), None, "the lease name dies with the cohort");
    }

    #[test]
    fn release_retires_the_pair_and_keeps_the_scanout() {
        // Directory slots: the scanout owns (VA >> 21) & 511 + {0, 1}; each
        // frame aperture (i + 1) * 4 MiB above VA owns the next two.
        const SCANOUT: usize = ((ServiceFb::VA >> 21) & 511) + 0;
        const FRAME0: usize = SCANOUT + 2;
        let mut fb = ServiceFb::EMPTY;
        let mut ram = Pages([u64::MAX; 1024]);
        let base = ram.0.as_mut_ptr() as usize;
        fb.bytes = 4096;
        fb.pd[SCANOUT] = 7; // stand-ins for the directory entries prepare() published
        fb.pd[SCANOUT + 1] = 9;
        let h = fb.create(4096, [(base, &[0u64, 0][..])].into_iter()).unwrap();
        fb.map(ServiceFb::VMAR, h, 0x7140_0000, 3).unwrap();
        assert_ne!(fb.pd[FRAME0], 0);
        // SAFETY: the aligned storage is exclusively owned by this test.
        unsafe { fb.release() };
        assert!(ram.0[..512].iter().all(|&v| v == u64::MAX));
        assert!(ram.0[512..].iter().all(|&v| v == 0), "the borrowed tail is scrubbed");
        assert_eq!((fb.pd[SCANOUT], fb.pd[SCANOUT + 1]), (7, 9), "the scanout directory survives");
        assert_eq!((fb.pd[FRAME0], fb.pd[FRAME0 + 1]), (0, 0));
        assert!(fb.frames.iter().all(|p| p.iter().all(|&x| x == 0)));
        assert_eq!(fb.frame_handle(h), None, "lease names die at hot stop");
        assert_eq!(fb.map(ServiceFb::VMAR, h, 0x7140_0000, 3), Err(-9));
        // A fresh guifbd generation borrows again: same names, new backing.
        let mut ram2 = Pages([u64::MAX; 1024]);
        let base2 = ram2.0.as_mut_ptr() as usize;
        let h2 = fb.create(4096, [(base2, &[0u64, 0][..])].into_iter()).unwrap();
        assert_eq!(h2, h);
        fb.map(ServiceFb::VMAR, h2, 0x7140_0000, 3).unwrap();
        assert_ne!(fb.pd[FRAME0], 0);
    }

    #[test]
    fn lease_names_are_bounded_backing_observations() {
        let mut ro = FbTables::EMPTY;
        let mut fb = ServiceFb::EMPTY;
        ro.prepare(Window { base: 0xc000_0000, width: 1280, height: 800, stride: 1280 }, 4096000).unwrap();
        fb.prepare(&ro).unwrap();
        let mut ram = Pages([0u64; 1024]);
        let base = ram.0.as_mut_ptr() as usize;
        // One hole only: the second lease name must stay absent.
        let a = fb.create(4096000, [(base, &[0u64; 1000][..])].into_iter()).unwrap();
        assert_eq!(a, ServiceFb::VMAR + 1);
        assert_eq!(fb.frame_handle(a), Some(0));
        assert_eq!(fb.frame_handle(ServiceFb::VMAR), None, "the VMAR is not a lease");
        assert_eq!(fb.frame_handle(ServiceFb::VMAR + 2), None, "no backing, no lease");
        assert_eq!(fb.frame_handle(0), None);
        assert!(!fb.mapped_at(a, 0x7140_0000), "mapping not published yet");
        fb.map(ServiceFb::VMAR, a, 0x7140_0000, 3).unwrap();
        assert!(fb.mapped_at(a, 0x7140_0000));
        assert!(!fb.mapped_at(a, 0x7180_0000), "fixed 4 MiB slot per object");
        let mut out = [0u8; 8];
        // SAFETY: dst is a live 8-byte caller buffer; the backing hole is
        // this test's own aligned storage.
        unsafe {
            assert_eq!(fb.read(ServiceFb::VMAR + 2, out.as_mut_ptr(), 0, 8), Err(-9));
            assert_eq!(fb.read(a, out.as_mut_ptr(), 4096000, 1), Err(-22));
            assert_eq!(fb.read(a, out.as_mut_ptr(), 0, 0), Err(-22));
            assert_eq!(fb.read(a, core::ptr::null_mut(), 0, 8), Err(-22));
            ram.0[0] = u64::from_le_bytes(*b"lease123");
            assert_eq!(fb.read(a, out.as_mut_ptr(), 0, 8), Ok(()));
        }
        assert_eq!(&out, b"lease123");
    }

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
