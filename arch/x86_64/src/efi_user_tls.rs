//! Fixed EFI main-thread image: one RX LOAD with an eight-byte TLS suffix.
//! No dynamic linker, DTV, or generic ELF template admission.
use berry_loader::{elf_head_x86_user_strict, TlsSeg};

pub const PAGE: usize = 0x202000;
pub const TP: usize = PAGE + 16;
const ENTRY: usize = 0x200080;

pub struct Image<'a> {
    pub entry: usize,
    pub rx: &'a [u8],
    pub template: &'a [u8; 8],
}

pub fn parse<'a>(elf: &'a [u8], pinned: &[u8]) -> Option<Image<'a>> {
    let plan = elf_head_x86_user_strict(elf, elf.len() as u64).ok()?;
    let [load] = plan.segments() else { return None };
    let entry = usize::try_from(plan.entry).ok()?;
    let len = usize::try_from(load.filesz).ok()?;
    if entry != ENTRY || plan.entry != load.vaddr || load.flags != 5
        || load.filesz != load.memsz || len <= 8 || entry.checked_add(len)? > 0x201000 {
        return None;
    }
    let offset = usize::try_from(load.file_off).ok()?;
    let rx = elf.get(offset..offset.checked_add(len)?)?;
    if rx != pinned { return None; }

    // The shared parser takes the first PT_TLS and does not retain p_offset.
    // Require exactly [LOAD, TLS], then bind both the file and virtual views to
    // the *same* verified suffix. Never follow a template pointer into metadata.
    let tls = elf.get(64 + 56..64 + 112)?;
    let start = len - 8;
    if elf[32..40] != 64u64.to_le_bytes() || elf[56..58] != 2u16.to_le_bytes()
        || tls[..4] != 7u32.to_le_bytes() || tls[4..8] != 4u32.to_le_bytes()
        || tls[8..16] != ((offset + start) as u64).to_le_bytes()
        || (offset | start) & 7 != 0
        || plan.tls? != (TlsSeg { vaddr: (entry + start) as u64, filesz: 8, memsz: 16, align: 8 }) {
        return None;
    }
    Some(Image { entry, rx, template: rx[start..].try_into().ok()? })
}

/// Variant II: static block below the aligned TP, self pointer at FS:0.
pub fn init(page: &mut [u8; 4096], template: &[u8; 8]) {
    page.fill(0);
    page[..8].copy_from_slice(template);
    page[16..24].copy_from_slice(&TP.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    const PIN: &[u8; 16] = b"12345678ABCDEFGH";
    const TLS: usize = 64 + 56;
    const OFF: usize = 0x1080;

    fn fixture() -> Vec<u8> {
        let mut elf = vec![0; OFF + PIN.len()];
        elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        elf[16..24].copy_from_slice(&[2, 0, 62, 0, 1, 0, 0, 0]);
        elf[52..58].copy_from_slice(&[64, 0, 56, 0, 2, 0]);
        for (at, value) in [
            (24, ENTRY), (32, 64), (64, 1 | (5 << 32)), (72, OFF), (80, ENTRY),
            (96, 16), (104, 16), (112, 4096), (TLS, 7 | (4 << 32)), (TLS + 8, OFF + 8),
            (TLS + 16, ENTRY + 8), (TLS + 32, 8), (TLS + 40, 16), (TLS + 48, 8),
        ] {
            elf[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }
        elf[OFF..].copy_from_slice(PIN);
        elf
    }

    #[test]
    fn variant_ii_initializes_dirty_page() {
        let elf = fixture();
        let image = parse(&elf, PIN).unwrap();
        assert_eq!(image.entry, ENTRY);
        assert_eq!(image.rx, PIN);
        let mut page = [0xa5; 4096];
        init(&mut page, image.template);
        assert_eq!(&page[..8], b"ABCDEFGH");
        assert_eq!(&page[8..16], &[0; 8]);
        assert_eq!(&page[16..24], &0x202010u64.to_le_bytes());
        assert!(page[24..].iter().all(|&b| b == 0));
    }

    #[test]
    fn rejects_duplicate_missing_redirected_or_tampered_template() {
        let mut elf = fixture();
        elf.copy_within(TLS..TLS + 56, TLS + 56);
        elf[56] = 3;
        assert!(parse(&elf, PIN).is_none());
        elf[56] = 1;
        assert!(parse(&elf, PIN).is_none());
        for at in [24, 68, TLS, TLS + 4, TLS + 8, TLS + 16, TLS + 32, TLS + 40, TLS + 48, OFF, OFF + 8] {
            let mut elf = fixture();
            elf[at] ^= 8;
            assert!(parse(&elf, PIN).is_none(), "offset {at}");
        }
        let mut elf = fixture();
        elf[TLS + 8..TLS + 16].copy_from_slice(&256u64.to_le_bytes());
        elf[256..264].copy_from_slice(&PIN[8..]);
        assert!(parse(&elf, PIN).is_none());
        assert!(parse(&fixture()[..OFF + 15], PIN).is_none());
    }
}
