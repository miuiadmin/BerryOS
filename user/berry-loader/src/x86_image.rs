//! Eager x86 user LOADs. A virtual address selects file bytes; it never
//! selects a physical destination. Mapping and admission belong to the caller.
use crate::{
    elf_head_x86_user_strict, page_ceil, page_floor, rd_u16, rd_u32, rd_u64, ElfHead, LoadError,
    PAGE_SIZE, PF_R, PF_W, PF_X, USER_TOP,
};

const GNU_STACK: u32 = 0x6474_e551;
const GNU_RELRO: u32 = 0x6474_e552;
const RW: u32 = PF_R | PF_W;
const RX: u32 = PF_R | PF_X;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Permission {
    Read,
    ReadExecute,
    ReadWrite,
}

pub struct Image<'a> {
    file: &'a [u8],
    head: ElfHead,
    relro: Option<(u64, u64)>,
}

/// A checked copy recipe for one leaf. Never copy padding from another segment.
pub struct Page<'a> {
    source: &'a [u8],
    offset: usize,
    permission: Permission,
}

impl Page<'_> {
    pub fn permission(&self) -> Permission {
        self.permission
    }

    pub fn fill(&self, backing: &mut [u8; PAGE_SIZE as usize]) {
        backing.fill(0);
        backing[self.offset..self.offset + self.source.len()].copy_from_slice(self.source);
    }
}

impl<'a> Image<'a> {
    /// The entire rounded image must fit [low, high), excluding stack and TLS.
    pub fn plan(file: &'a [u8], low: u64, high: u64) -> Result<Self, LoadError> {
        if low == 0
            || low >= high
            || high > USER_TOP
            || low != page_floor(low)
            || high != page_floor(high)
        {
            return Err(LoadError::BadField);
        }
        let head = elf_head_x86_user_strict(file, file.len() as u64)?;
        for seg in head.segments() {
            if !matches!(seg.flags, PF_R | RW | RX)
                || page_floor(seg.vaddr) < low
                || page_ceil(seg.vaddr + seg.memsz) > high
            {
                return Err(LoadError::BadSegment);
            }
        }
        // Strict parsing already checked the table bounds and 56-byte stride.
        let mut relro = None;
        for i in 0..rd_u16(file, 56) as usize {
            let off = rd_u64(file, 32) as usize + i * 56;
            let p = &file[off..off + 56];
            match rd_u32(p, 0) {
                GNU_STACK if rd_u32(p, 4) & PF_X != 0 => return Err(LoadError::NotSupported),
                GNU_RELRO => {
                    let start = rd_u64(p, 16);
                    let size = rd_u64(p, 40);
                    let end = start.checked_add(size).ok_or(LoadError::BadSegment)?;
                    // Support only whole static RW segments. Rounded edge bytes
                    // must be empty padding, never another writable object.
                    if relro.is_some()
                        || size == 0
                        || !head.segments().iter().any(|s| {
                            s.flags == RW
                                && s.vaddr == start
                                && s.memsz == size
                                && s.file_off == rd_u64(p, 8)
                                && s.filesz == rd_u64(p, 32)
                        })
                    {
                        return Err(LoadError::BadSegment);
                    }
                    relro = Some((page_floor(start), page_ceil(end)));
                }
                _ => (),
            }
        }
        Ok(Self { file, head, relro })
    }

    pub fn entry(&self) -> u64 {
        self.head.entry
    }

    /// Return None for a hole, an unaligned address or a non-image page.
    pub fn page(&self, va: u64) -> Option<Page<'a>> {
        if va != page_floor(va) {
            return None;
        }
        let seg = self
            .head
            .segments()
            .iter()
            .find(|s| page_floor(s.vaddr) <= va && va < page_ceil(s.vaddr + s.memsz))?;
        let permission = match seg.flags {
            RX => Permission::ReadExecute,
            RW if !self.relro.is_some_and(|(lo, hi)| lo <= va && va < hi) => Permission::ReadWrite,
            _ => Permission::Read,
        };
        let begin = va.max(seg.vaddr);
        let end = (va + PAGE_SIZE).min(seg.vaddr + seg.filesz);
        let source = if end > begin {
            let start = usize::try_from(seg.file_off + (begin - seg.vaddr)).ok()?;
            self.file
                .get(start..start.checked_add((end - begin) as usize)?)?
        } else {
            &[]
        };
        Some(Page {
            source,
            offset: (begin - va) as usize,
            permission,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const CODE: u64 = 0x200000;
    const DATA: u64 = CODE + 0x3000;
    const END: u64 = DATA + 0x3000;
    const META: usize = 64 + 112;
    fn fixture() -> Vec<u8> {
        let mut b = vec![0; 0x4000];
        b[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        b[16..24].copy_from_slice(&[2, 0, 62, 0, 1, 0, 0, 0]);
        b[52..58].copy_from_slice(&[64, 0, 56, 0, 3, 0]);
        for (off, val) in [
            (24, CODE + 32),
            (32, 64),
            (64, 1 | (5 << 32)),
            (72, 0x1020),
            (80, CODE + 32),
            (96, 0x1008),
            (104, 0x1010),
            (112, 4096),
            (120, 1 | (6 << 32)),
            (128, 0x3020),
            (136, DATA + 32),
            (152, 3),
            (160, 0x2fe0),
            (168, 4096),
        ] {
            b[off..off + 8].copy_from_slice(&val.to_le_bytes());
        }
        b[0x1000..].fill(0xcc);
        b[0x3020..0x3023].copy_from_slice(b"abc");
        b
    }

    #[test]
    fn unaligned_load_hole_and_bss() {
        let file = fixture();
        let plan = Image::plan(&file, CODE, END).unwrap();
        let mut page = [0xa5; 4096];
        for bad in [CODE - 4096, CODE + 1, CODE + 8192, END, u64::MAX] {
            assert!(plan.page(bad).is_none());
        }
        let text = plan.page(CODE).unwrap();
        assert_eq!(text.permission(), Permission::ReadExecute);
        text.fill(&mut page);
        assert_eq!(page[..32], [0; 32]);
        assert!(page[32..].iter().all(|&x| x == 0xcc));
        plan.page(CODE + 4096).unwrap().fill(&mut page);
        assert_eq!(page[..40], [0xcc; 40]);
        assert!(page[40..].iter().all(|&x| x == 0));
        let data = plan.page(DATA).unwrap();
        assert_eq!(data.permission(), Permission::ReadWrite);
        data.fill(&mut page);
        assert_eq!(&page[32..35], b"abc");
        assert!(page[..32].iter().chain(&page[35..]).all(|&x| x == 0));
        page.fill(0xa5);
        plan.page(END - 4096).unwrap().fill(&mut page);
        assert_eq!(page, [0; 4096]);
    }

    #[test]
    fn refuses_truncation_bad_flags_and_partial_window() {
        let mut f = fixture();
        for (lo, hi) in [
            (CODE + 1, END),
            (CODE, END - 4096),
            (CODE + 4096, END),
            (0, END),
            (CODE, USER_TOP + 4096),
        ] {
            assert!(Image::plan(&f, lo, hi).is_err());
        }
        assert!(Image::plan(&f[..0x3022], CODE, END).is_err());
        for flags in [0, 1, 2, 7, 0x84] {
            f[124] = flags;
            assert!(Image::plan(&f, CODE, END).is_err());
        }
        f[124] = 6;
        f[META..META + 4].copy_from_slice(&GNU_STACK.to_le_bytes());
        f[META + 4] = 7;
        assert!(Image::plan(&f, CODE, END).is_err());
    }

    #[test]
    fn relro_never_freezes_unrelated_bytes() {
        let mut f = fixture();
        f.copy_within(120..176, META);
        f[META..META + 4].copy_from_slice(&GNU_RELRO.to_le_bytes());
        f[META + 4] = 4;
        let plan = Image::plan(&f, CODE, END).unwrap();
        assert_eq!(plan.page(DATA).unwrap().permission(), Permission::Read);
        for at in [8, 16, 32, 40] {
            let mut corrupt = f.clone();
            corrupt[META + at] ^= 1;
            assert!(Image::plan(&corrupt, CODE, END).is_err());
        }
        f.copy_within(META..META + 56, META + 56);
        f[56] = 4;
        assert!(Image::plan(&f, CODE, END).is_err());
    }
}
