//! The only accepted native volumes are the dedicated FAT16 profile disks.
//! Do not infer writability from a generic FAT signature or an empty disk.
pub const START: u64 = 2048;
// The 2 GiB ceiling includes the 1 MiB pre-partition area. A full 2048
// MiB partition at 64 sectors/cluster would exceed FAT16's cluster range.
pub const MAX_END: u64 = 2048 * 2048;

/// Capacity is derived from ATA first, never from untrusted partition bytes.
/// FAT16 root has 512 entries = 32 sectors. Choose the smallest supported
/// power-of-two cluster size which keeps a FAT within 256 sectors (128 KiB).
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub end: u64,
    pub fat: u64,
    spc: u8,
    write_end: u64,
}

impl Layout {
    pub fn new(end: u64) -> Option<Self> {
        if !(START + 16 * 2048..=MAX_END).contains(&end) || end % 2048 != 0 {
            return None;
        }
        let sectors = end - START;
        let mut spc = 4u64;
        while sectors > spc * 65536 {
            spc *= 2;
        }
        let fat = sectors.div_ceil(spc * 256);
        let data = 1 + 2 * fat + 32;
        let clusters = (sectors - data) / spc;
        if !(4085..=65524).contains(&clusters) || clusters + 2 > fat * 256 || spc > 64 {
            return None;
        }
        Some(Self {
            end,
            fat,
            spc: spc as u8,
            write_end: START + data + clusters * spc,
        })
    }

    pub fn identify(id: &[u8; 512]) -> Option<Self> {
        let word = |n: usize| u16::from_le_bytes([id[n * 2], id[n * 2 + 1]]);
        let capacity = u64::from_le_bytes(id[200..208].try_into().unwrap());
        if word(0) & 0x8000 == 0
            && word(49) & 0x300 == 0x300
            && word(83) & (1 << 10) != 0
            && (word(106) & 0xd000 != 0x5000 || (word(117) == 256 && word(118) == 0))
        {
            Self::new(capacity)
        } else {
            None
        }
    }

    pub fn mbr(self, data: &[u8; 512], desktop: bool) -> bool {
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
            && data[458..462] == ((self.end - START) as u32).to_le_bytes()
            && data[462..510].iter().all(|&x| x == 0)
            && data[510..] == [85, 170]
    }

    pub fn bpb(self, data: &[u8; 512]) -> bool {
        let total = (self.end - START) as u32;
        let u16_at = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
        u16_at(11) == 512
            && data[13] == self.spc
            && u16_at(14) == 1
            && data[16] == 2
            && u16_at(17) == 512
            && u16_at(19) == u16::try_from(total).unwrap_or(0)
            && data[21] == 0xf8
            && u16_at(22) == self.fat as u16
            && data[28..32] == (START as u32).to_le_bytes()
            && data[32..36] == (if total > 65535 { total } else { 0 }).to_le_bytes()
            && &data[43..54] == b"BERRYDATA  "
            && &data[54..62] == b"FAT16   "
            && data[510..] == [85, 170]
    }

    pub fn writable(self, lba: u64) -> bool {
        // MBR, reserved area, BPB and the unused tail are immutable.
        (START + 1..self.write_end).contains(&lba)
    }
}
