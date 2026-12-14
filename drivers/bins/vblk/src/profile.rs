//! The only accepted native volumes are the dedicated 17 MiB profile disks.
//! Do not infer writability from a generic FAT signature or an empty disk.
pub const START: u64 = 2048;
pub const END: u64 = START + 32768;

pub fn identify(id: &[u8; 512]) -> bool {
    let word = |n: usize| u16::from_le_bytes([id[n * 2], id[n * 2 + 1]]);
    let capacity = u64::from_le_bytes(id[200..208].try_into().unwrap());
    word(0) & 0x8000 == 0
        && word(49) & 0x300 == 0x300
        && word(83) & (1 << 10) != 0
        && capacity == END
        && (word(106) & 0xd000 != 0x5000 || (word(117) == 256 && word(118) == 0))
}

pub fn mbr(data: &[u8; 512], desktop: bool) -> bool {
    let marker = if desktop {
        b"BerryOS Desk v1!"
    } else {
        b"BerryOS Core v1!"
    };
    &data[..16] == marker
        && data[16..450].iter().all(|&x| x == 0)
        && data[450] == 6
        && data[451..454] == [0; 3]
        && data[454..458] == (START as u32).to_le_bytes()
        && data[458..462] == ((END - START) as u32).to_le_bytes()
        && data[462..510].iter().all(|&x| x == 0)
        && data[510..] == [85, 170]
}

pub fn bpb(data: &[u8; 512]) -> bool {
    let u16_at = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
    u16_at(11) == 512
        && data[13] == 4
        && u16_at(14) == 1
        && data[16] == 2
        && u16_at(17) == 512
        && u16_at(19) == 32768
        && data[21] == 0xf8
        && u16_at(22) == 32
        && data[28..32] == (START as u32).to_le_bytes()
        && data[32..36] == [0; 4]
        && &data[43..54] == b"BERRYDATA  "
        && &data[54..62] == b"FAT16   "
        && data[510..] == [85, 170]
}

pub fn writable(lba: u64) -> bool {
    // MBR, reserved area, BPB and the unused tail are immutable.
    (START + 1..END - 3).contains(&lba)
}
