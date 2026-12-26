//! Data disk builtins for the x86 shell (`x86-guest-blk`): one 512-byte sector
//! per call through the kernel's virtio-blk driver. `blkwr` writes ASCII text padded
//! with zeros; `blkrd` renders the first 32 bytes like `hexdump -C`.

/// Sector count from the kernel; the range check keeps every LBA inside the disk.
pub fn checked_lba(lba: u64, sectors: u64) -> Result<(), &'static str> {
    if lba >= sectors { Err("out of range") } else { Ok(()) }
}

#[cfg(all(feature = "x86-guest-blk", target_arch = "x86_64", target_env = "musl"))]
pub fn read(lba: u64, sector: &mut [u8; 512], sectors: u64) -> Result<(), &'static str> {
    checked_lba(lba, sectors)?;
    match berry_sys::x86_blk_rw(lba, sector, 0) {
        0 => Ok(()),
        -6 => Err("no data disk"),
        -14 => Err("bad buffer"),
        -5 => Err("device error"),
        e => Err(if e < 0 { "device error" } else { "device error" }),
    }
}

#[cfg(all(feature = "x86-guest-blk", target_arch = "x86_64", target_env = "musl"))]
pub fn write(lba: u64, sector: &mut [u8; 512], sectors: u64) -> Result<(), &'static str> {
    checked_lba(lba, sectors)?;
    match berry_sys::x86_blk_rw(lba, sector, 1) {
        0 => Ok(()),
        -6 => Err("no data disk"),
        _ => Err("device error"),
    }
}

/// `text` (1..=64 printable ASCII, no NUL) into the head of the sector, zero padded.
pub fn encode(text: &str, sector: &mut [u8; 512]) -> Result<(), &'static str> {
    if text.is_empty() || text.len() > 64 || !text.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        return Err("text must be 1..=64 printable ASCII bytes");
    }
    sector.fill(0);
    sector[..text.len()].copy_from_slice(text.as_bytes());
    Ok(())
}

/// Two `hexdump -C` lines for the first 32 bytes.
pub fn hexdump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (row, chunk) in bytes.chunks(16).take(2).enumerate() {
        out.push_str(&format!("{:08x} ", row * 16));
        for i in 0..16 {
            out.push_str(if i < chunk.len() { format!(" {:02x}", chunk[i]) } else { "   ".to_owned() }.as_str());
        }
        out.push_str("  |");
        for &b in chunk {
            out.push(if (0x20..0x7f).contains(&b) { b as char } else { '.' });
        }
        out.push_str("|\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_pads_with_zeros_and_rejects_odd_text() {
        let mut sector = [0xffu8; 512];
        assert_eq!(encode("BERRYBLK1", &mut sector), Ok(()));
        assert_eq!(&sector[..12], b"BERRYBLK1\0\0\0");
        assert!(sector[12..].iter().all(|&b| b == 0));
        assert_eq!(encode("", &mut sector), Err("text must be 1..=64 printable ASCII bytes"));
        assert_eq!(encode(&"a".repeat(65), &mut sector), Err("text must be 1..=64 printable ASCII bytes"));
        assert_eq!(encode("bad\ntext", &mut sector), Err("text must be 1..=64 printable ASCII bytes"));
    }

    #[test]
    fn hexdump_matches_hexdump_c_shape() {
        let mut bytes = [0u8; 32];
        bytes[..9].copy_from_slice(b"BERRYBLK1");
        assert_eq!(hexdump(&bytes),
            "00000000  42 45 52 52 59 42 4c 4b 31 00 00 00 00 00 00 00  |BERRYBLK1.......|\n\
             00000010  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00  |................|\n");
        assert_eq!(hexdump(b"ab"), "00000000  61 62                                            |ab|\n");
    }

    #[test]
    fn lba_range_check_matches_the_disk() {
        assert_eq!(checked_lba(0, 2048), Ok(()));
        assert_eq!(checked_lba(2047, 2048), Ok(()));
        assert_eq!(checked_lba(2048, 2048), Err("out of range"));
    }
}
