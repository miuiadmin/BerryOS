//! Layout of the fixed x86 EFI probe's initial userspace stack.

const PAGE: usize = 4096;
#[cfg(not(feature = "mini-shell"))]
const ARG: &[u8] = b"berry-x86-probe\0";
#[cfg(feature = "mini-shell")]
const ARG: &[u8] = b"/bin/mini\0";
const ENV: &[u8] = b"BERRY_CONSOLE=efi\0";

/// A minimal SysV-shaped entry frame, not a complete Linux/musl auxv.
/// All pointers are virtual addresses within this single stack page.
pub(crate) fn build(page: &mut [u8], base: usize, entry: usize) -> Option<usize> {
    if page.len() != PAGE || base == 0 || base % PAGE != 0 || entry == 0 {
        return None;
    }
    let top = base.checked_add(PAGE)?;
    let arg = PAGE - ARG.len();
    let env = arg - ENV.len();
    let frame = [
        1,
        (top - ARG.len()) as u64,
        0,
        (base + env) as u64,
        0,
        6,
        PAGE as u64,
        9,
        entry as u64,
        0,
        0,
    ]; // AT_PAGESZ, AT_ENTRY, AT_NULL
    let start = env.checked_sub(frame.len() * 8)? & !15;
    let sp = base.checked_add(start)?;
    page.fill(0);
    page[arg..].copy_from_slice(ARG);
    page[env..arg].copy_from_slice(ENV);
    for (slot, value) in page[start..].chunks_exact_mut(8).zip(frame) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
    Some(sp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_frame_has_aligned_argv_environment_and_terminators() {
        let mut p = [0xff; PAGE];
        let base = 0x3ff000;
        let rsp = build(&mut p, base, 0x200080).unwrap();
        assert_eq!(rsp & 15, 0);
        let words: Vec<_> = p[rsp - base..]
            .chunks_exact(8)
            .take(11)
            .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
            .collect();
        assert_eq!(
            words,
            [1, 0x3ffff0, 0, 0x3fffde, 0, 6, 4096, 9, 0x200080, 0, 0]
        );
        assert_eq!(&p[4096 - ARG.len()..], ARG);
        assert_eq!(&p[4096 - ARG.len() - ENV.len()..4096 - ARG.len()], ENV);
        assert!(p[..rsp - base].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn invalid_geometry_leaves_output_untouched() {
        let mut p = [0xaa; PAGE];
        assert_eq!(build(&mut p, usize::MAX & !(PAGE - 1), 1), None);
        assert_eq!(build(&mut p, 0x3ff001, 1), None);
        assert_eq!(build(&mut p, 0x3ff000, 0), None);
        assert_eq!(build(&mut p[..PAGE - 1], 0x3ff000, 1), None);
        assert_eq!(p, [0xaa; PAGE]);
    }
}
