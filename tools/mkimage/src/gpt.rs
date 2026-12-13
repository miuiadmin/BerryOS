//! GPT for BerryOS boot disks. The ESP and keymeta retain the legacy start
//! LBAs and sizes. A final MiB holds padding and the secondary array/header.
use super::{crc32_ieee, sha256_hex, MkimageError, META_SECTORS, PART_LBA, SECTOR};

const ENTRIES: usize = 128;
const ENTRY_SIZE: usize = 128;
const ARRAY_BYTES: usize = ENTRIES * ENTRY_SIZE;
const ARRAY_SECTORS: usize = ARRAY_BYTES / SECTOR;
const HEADER_LEN: usize = 92;
const TRAILER: usize = 1024 * 1024 / SECTOR;

// EFI GUIDs as stored on disk (little-endian u32/u16/u16, then 8 octets).
const ESP: [u8; 16] = [
    0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b,
];
// BerryOS keymeta: 5718b5d4-933d-4a09-9442-f27499a2e8ee. Not a filesystem.
const KEYMETA: [u8; 16] = [
    0xd4, 0xb5, 0x18, 0x57, 0x3d, 0x93, 0x09, 0x4a, 0x94, 0x42, 0xf2, 0x74, 0x99, 0xa2, 0xe8, 0xee,
];

// Domain-separated UUIDv8s: rebuilding the same disk must reproduce the GUIDs;
// the full and Shell images (and the individual partitions) must not share them.
fn guid(esp_hash: &str, role: &str) -> [u8; 16] {
    let digest = sha256_hex(format!("BerryOS/GPT/v1/{role}/{esp_hash}").as_bytes());
    let mut id = [0; 16];
    for (i, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digest[i * 2..i * 2 + 2], 16).unwrap();
    }
    id[7] = (id[7] & 0x0f) | 0x80;
    id[8] = (id[8] & 0x3f) | 0x80;
    id
}

fn entry(dst: &mut [u8], kind: [u8; 16], id: [u8; 16], first: usize, size: usize, name: &str) {
    dst[..16].copy_from_slice(&kind);
    dst[16..32].copy_from_slice(&id);
    dst[32..40].copy_from_slice(&(first as u64).to_le_bytes());
    dst[40..48].copy_from_slice(&((first + size - 1) as u64).to_le_bytes());
    for (slot, ch) in dst[56..128].chunks_exact_mut(2).zip(name.encode_utf16()) {
        slot.copy_from_slice(&ch.to_le_bytes());
    }
}

fn header(last: usize, backup: bool, id: [u8; 16], table_crc: u32) -> [u8; SECTOR] {
    let (here, other, array) = if backup {
        (last, 1, last - ARRAY_SECTORS)
    } else {
        (1, last, 2)
    };
    let mut h = [0; SECTOR];
    h[..8].copy_from_slice(b"EFI PART");
    h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    h[12..16].copy_from_slice(&(HEADER_LEN as u32).to_le_bytes());
    for (offset, lba) in [
        (24, here),
        (32, other),
        (40, 2 + ARRAY_SECTORS),
        (48, last - ARRAY_SECTORS - 1),
        (72, array),
    ] {
        h[offset..offset + 8].copy_from_slice(&(lba as u64).to_le_bytes());
    }
    h[56..72].copy_from_slice(&id);
    h[80..84].copy_from_slice(&(ENTRIES as u32).to_le_bytes());
    h[84..88].copy_from_slice(&(ENTRY_SIZE as u32).to_le_bytes());
    h[88..92].copy_from_slice(&table_crc.to_le_bytes());
    let crc = crc32_ieee(&h[..HEADER_LEN]);
    h[16..20].copy_from_slice(&crc.to_le_bytes());
    h
}

/// Produce a raw disk for a 512-byte logical-sector UEFI device. No VM-specific container.
pub fn build_gpt_image(
    puts: &[(Vec<u8>, Vec<u8>)],
    size_mib: usize,
) -> Result<(Vec<u8>, mkfat::Geo), MkimageError> {
    let sectors = size_mib
        .checked_mul(1024 * 1024 / SECTOR)
        .filter(|&n| n > PART_LBA && n <= u32::MAX as usize - META_SECTORS - TRAILER)
        .ok_or_else(|| MkimageError("GPT 盘容量超出可用范围".into()))?;
    let esp_len = sectors - PART_LBA;
    let (mut disk, geo) = mkfat::build_volume_puts_fat32(puts, esp_len, PART_LBA as u32)?;
    let hash = sha256_hex(&disk);
    let disk_id = guid(&hash, "disk");
    let total = sectors + META_SECTORS + TRAILER;
    let last = total - 1;
    // Reuse the volume allocation rather than keeping a second complete image.
    let bytes = total
        .checked_mul(SECTOR)
        .ok_or_else(|| MkimageError("GPT 字节数溢出".into()))?;
    disk.resize(bytes, 0);
    disk.copy_within(..esp_len * SECTOR, PART_LBA * SECTOR);
    disk[..PART_LBA * SECTOR].fill(0);
    disk[447..450].copy_from_slice(&[0, 2, 0]);
    disk[450] = 0xee;
    disk[451..454].fill(0xff);
    disk[454..458].copy_from_slice(&1u32.to_le_bytes());
    disk[458..462].copy_from_slice(&(last as u32).to_le_bytes());
    disk[510..512].copy_from_slice(&[0x55, 0xaa]);

    let mut table = [0; ARRAY_BYTES];
    entry(
        &mut table[..ENTRY_SIZE],
        ESP,
        guid(&hash, "esp"),
        PART_LBA,
        esp_len,
        "EFI System Partition",
    );
    entry(
        &mut table[ENTRY_SIZE..2 * ENTRY_SIZE],
        KEYMETA,
        guid(&hash, "keymeta"),
        sectors,
        META_SECTORS,
        "BerryOS keymeta",
    );
    let crc = crc32_ieee(&table);
    for (backup, head, entries) in [(false, 1, 2), (true, last, last - ARRAY_SECTORS)] {
        disk[head * SECTOR..(head + 1) * SECTOR]
            .copy_from_slice(&header(last, backup, disk_id, crc));
        disk[entries * SECTOR..entries * SECTOR + ARRAY_BYTES].copy_from_slice(&table);
    }
    Ok((disk, geo))
}
