//! Berry x86-64 EFI entry descriptor in an ELF program note; no fallback to PVH.

use crate::{rd_u16 as le16, rd_u32 as le32, rd_u64 as le64, LoadError};

const NOTE_TYPE: u32 = 0x4546_4901;
const OWNER: &[u8] = b"BERRY\0";

/// Additive EFI64 v3 register extension: R8/R9 still carry base/geometry.
/// R10 is FrameBufferSize in bytes only when R11 has this tag and a low
/// byte containing GOP PixelFormat. Old loaders leave both registers unspecified.
pub const GOP_FORMAT_TAG: u64 = u64::from_be_bytes(*b"BERRGOP\0");

/// Read the unique version-1 EFI entry descriptor. Geometry, ownership and
/// authenticity are separate checks; a note never authorizes a jump by itself.
pub fn entry(elf: &[u8]) -> Result<u64, LoadError> {
    entry_for_version(elf, 1)
}

/// Require the caller’s exact register handoff contract version.
pub fn entry_for_version(elf: &[u8], version: u32) -> Result<u64, LoadError> {
    if elf.len() < 64 {
        return Err(LoadError::Truncated);
    }
    if &elf[..7] != b"\x7fELF\x02\x01\x01"
        || le16(elf, 16) != 2
        || le16(elf, 18) != 62
        || le32(elf, 20) != 1
        || le16(elf, 52) != 64
        || le16(elf, 54) != 56
    {
        return Err(LoadError::NotSupported);
    }
    let phoff = usize::try_from(le64(elf, 32)).map_err(|_| LoadError::BadField)?;
    let phnum = le16(elf, 56) as usize;
    if phoff < 64 || phnum == 0 || phnum > 64 {
        return Err(LoadError::BadField);
    }
    let end = phoff.checked_add(phnum * 56).ok_or(LoadError::BadField)?;
    let headers = elf.get(phoff..end).ok_or(LoadError::Truncated)?;
    let mut found = None;
    for ph in headers.chunks_exact(56).filter(|ph| le32(ph, 0) == 4) {
        let offset = usize::try_from(le64(ph, 8)).map_err(|_| LoadError::BadField)?;
        let size = usize::try_from(le64(ph, 32)).map_err(|_| LoadError::BadField)?;
        if size > 64 * 1024 {
            return Err(LoadError::BadField);
        }
        let end = offset.checked_add(size).ok_or(LoadError::BadField)?;
        let mut notes = elf.get(offset..end).ok_or(LoadError::Truncated)?;
        while !notes.is_empty() {
            if notes.len() < 12 {
                return Err(LoadError::Truncated);
            }
            let name_len = le32(notes, 0) as usize;
            let desc_len = le32(notes, 4) as usize;
            let kind = le32(notes, 8);
            let align = |n: usize| n.checked_add(3).map(|p| p & !3);
            let desc = align(name_len)
                .and_then(|n| n.checked_add(12))
                .ok_or(LoadError::BadField)?;
            let next = align(desc_len)
                .and_then(|n| desc.checked_add(n))
                .ok_or(LoadError::BadField)?;
            if next > notes.len() {
                return Err(LoadError::Truncated);
            }
            if kind == NOTE_TYPE && &notes[12..12 + name_len] == OWNER {
                if desc_len != 16 || found.is_some() {
                    return Err(LoadError::BadField);
                }
                if le32(notes, desc) != version || le32(notes, desc + 4) != 0 {
                    return Err(LoadError::NotSupported);
                }
                let address = le64(notes, desc + 8);
                if address == 0 || address == le64(elf, 24) {
                    return Err(LoadError::BadField);
                }
                found = Some(address);
            }
            notes = &notes[next..];
        }
    }
    found.ok_or(LoadError::BadField)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(n: u64, version: u32) -> Vec<u8> {
        let mut elf = vec![0; 120];
        elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        elf[16..20].copy_from_slice(&[2, 0, 62, 0]);
        elf[20] = 1;
        elf[24..32].copy_from_slice(&0x100000u64.to_le_bytes());
        elf[32] = 64;
        elf[52..58].copy_from_slice(&[64, 0, 56, 0, 1, 0]);
        elf[64] = 4;
        elf[72] = 120;
        elf.extend_from_slice(&[
            4, 0, 0, 0, 4, 0, 0, 0, 18, 0, 0, 0, b'X', b'e', b'n', 0, 0, 0, 16, 0,
        ]);
        for _ in 0..n {
            for field in [6u32, 16, NOTE_TYPE] {
                elf.extend_from_slice(&field.to_le_bytes());
            }
            elf.extend_from_slice(b"BERRY\0\0\0");
            elf.extend_from_slice(&version.to_le_bytes());
            elf.extend_from_slice(&[0; 4]);
            elf.extend_from_slice(&0x100080u64.to_le_bytes());
        }
        let size = (elf.len() - 120) as u64;
        elf[96..104].copy_from_slice(&size.to_le_bytes());
        elf
    }

    #[test]
    fn requires_exactly_one_versioned_non_pvh_note() {
        assert_eq!(entry(&fixture(1, 1)), Ok(0x100080));
        assert_eq!(entry(&fixture(0, 1)), Err(LoadError::BadField));
        assert_eq!(entry(&fixture(2, 1)), Err(LoadError::BadField));
        assert_eq!(entry(&fixture(1, 2)), Err(LoadError::NotSupported));
        assert_eq!(entry_for_version(&fixture(1, 2), 2), Ok(0x100080));
    }

    #[test]
    fn rejects_truncation_reserved_and_legacy_entry() {
        let mut elf = fixture(1, 1);
        assert_eq!(entry(&elf[..elf.len() - 1]), Err(LoadError::Truncated));
        elf[164] = 1;
        assert_eq!(entry(&elf), Err(LoadError::NotSupported));
        elf[164] = 0;
        elf[168..176].copy_from_slice(&0x100000u64.to_le_bytes());
        assert_eq!(entry(&elf), Err(LoadError::BadField));
    }
}
