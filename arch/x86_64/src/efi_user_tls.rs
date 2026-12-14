//! Fixed EFI main-thread image: one pinned RX LOAD, bsh-sized Variant II TLS.
//! No dynamic linker, DTV, or generic ELF template admission.
use berry_loader::{elf_head_x86_user_strict, x86_tls, TlsSeg};

pub const PAGE: usize = 0x202000;
const DATA: usize = 32;
const BLOCK: usize = 80;
const ZERO: usize = BLOCK - DATA;
pub const TP: usize = PAGE + BLOCK;
const ENTRY: usize = 0x200080;

pub struct Image<'a> {
    pub entry: usize,
    pub tls: x86_tls::TlsPlan<'a>,
}

pub fn parse<'a>(elf: &'a [u8], pinned: &[u8]) -> Option<Image<'a>> {
    let plan = elf_head_x86_user_strict(elf, elf.len() as u64).ok()?;
    let [load] = plan.segments() else { return None };
    let entry = usize::try_from(plan.entry).ok()?;
    let len = usize::try_from(load.filesz).ok()?;
    if entry != ENTRY || plan.entry != load.vaddr || load.flags != 5
        || load.filesz.checked_add(ZERO as u64)? != load.memsz || len <= DATA
        || entry.checked_add(len)?.checked_add(ZERO)? > 0x201000 {
        return None;
    }
    let offset = usize::try_from(load.file_off).ok()?;
    let rx = elf.get(offset..offset.checked_add(len)?)?;
    if rx != pinned { return None; }

    // Admission remains probe-only. The shared plan separately checks the
    // unique TLS offset and its complete coverage by the pinned LOAD.
    let tls = elf.get(64 + 56..64 + 112)?;
    let start = len - DATA;
    if elf[32..40] != 64u64.to_le_bytes() || elf[56..58] != 2u16.to_le_bytes()
        || tls[..4] != 7u32.to_le_bytes() || tls[4..8] != 4u32.to_le_bytes()
        || plan.tls? != (TlsSeg { vaddr: (entry + start) as u64,
            filesz: DATA as u64, memsz: BLOCK as u64, align: 8 }) {
        return None;
    }
    Some(Image { entry, tls: x86_tls::plan(elf).ok()? })
}

pub fn init(page: &mut [u8; x86_tls::PAGE], plan: &x86_tls::TlsPlan<'_>) -> bool {
    x86_tls::init(plan, page, PAGE as u64) == Ok(TP as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    const PIN: &[u8; 40] = b"12345678ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef";
    const TLS: usize = 64 + 56;
    const OFF: usize = 0x1080;

    fn fixture() -> Vec<u8> {
        let mut elf = vec![0; OFF + PIN.len()];
        elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        elf[16..24].copy_from_slice(&[2, 0, 62, 0, 1, 0, 0, 0]);
        elf[52..58].copy_from_slice(&[64, 0, 56, 0, 2, 0]);
        for (at, value) in [
            (24, ENTRY), (32, 64), (64, 1 | (5 << 32)), (72, OFF), (80, ENTRY),
            (96, 40), (104, 88), (112, 4096), (TLS, 7 | (4 << 32)), (TLS + 8, OFF + 8),
            (TLS + 16, ENTRY + 8), (TLS + 32, 32), (TLS + 40, 80), (TLS + 48, 8),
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
        let loads = berry_loader::x86_image::Image::plan(&elf, 0x200000, 0x201000).unwrap();
        let mut code = [0xa5; 4096];
        loads.page(0x200000).unwrap().fill(&mut code);
        assert!(code[..128].iter().all(|&v| v == 0));
        assert_eq!(&code[128..128+PIN.len()], PIN);
        assert!(code[128+PIN.len()..].iter().all(|&v| v == 0));
        let mut page = [0xa5; 4096];
        assert!(init(&mut page, &image.tls));
        assert_eq!(&page[..32], &PIN[8..]);
        assert_eq!(&page[32..80], &[0; 48]);
        assert_eq!(&page[80..88], &0x202050u64.to_le_bytes());
        assert!(page[88..].iter().all(|&b| b == 0));
    }

    #[test]
    fn rejects_legacy_and_incomplete_load_coverage() {
        for (file, mem, load) in [(8u64, 16u64, 40u64), (32, 80, 87), (32, 80, 89), (32, 72, 80)] {
            let mut elf = fixture();
            for (at, value) in [(TLS + 32, file), (TLS + 40, mem), (104, load)] {
                elf[at..at + 8].copy_from_slice(&value.to_le_bytes());
            }
            assert!(parse(&elf, PIN).is_none());
        }
    }

    #[test]
    fn rejects_duplicate_missing_redirected_or_tampered_template() {
        let mut elf = fixture();
        elf.copy_within(TLS..TLS + 56, TLS + 56);
        elf[56] = 3;
        assert!(parse(&elf, PIN).is_none());
        elf[56] = 1;
        assert!(parse(&elf, PIN).is_none());
        for at in [24, 68, 96, 104, TLS, TLS + 4, TLS + 8, TLS + 16, TLS + 32, TLS + 40, TLS + 48, OFF, OFF + 8, OFF + 39] {
            let mut elf = fixture();
            elf[at] ^= 8;
            assert!(parse(&elf, PIN).is_none(), "offset {at}");
        }
        let mut elf = fixture();
        elf[TLS + 8..TLS + 16].copy_from_slice(&256u64.to_le_bytes());
        elf[256..288].copy_from_slice(&PIN[8..]);
        assert!(parse(&elf, PIN).is_none());
        assert!(parse(&fixture()[..OFF + 39], PIN).is_none());
    }
}
