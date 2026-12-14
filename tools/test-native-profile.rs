//! Standalone host tests: rustc --edition=2021 --test tools/test-native-profile.rs
#[path = "../drivers/bins/vblk/src/profile.rs"]
mod profile;

#[test]
fn exact_ata_capacity_and_sector_width() {
    let mut id = [0u8; 512];
    id[99] = 3;
    id[167] = 4;
    id[200..208].copy_from_slice(&34816u64.to_le_bytes());
    assert!(profile::Layout::identify(&id).is_some());
    for byte in [99, 167, 200, 207] {
        let mut bad = id;
        bad[byte] ^= if byte == 167 { 4 } else { 1 };
        assert!(!profile::Layout::identify(&bad).is_some());
    }
    id[213] = 0x50;
    id[235] = 8; // 4096-byte logical sectors
    assert!(!profile::Layout::identify(&id).is_some());
    id[235] = 1;
    assert!(profile::Layout::identify(&id).is_some());
}

#[test]
fn every_byte_of_mbr_is_bound() {
    for desktop in [true, false] {
        let mut sector = [0u8; 512];
        let magic = if desktop {
            b"BerryOS Desk v1!"
        } else {
            b"BerryOS Core v1!"
        };
        sector[..16].copy_from_slice(magic);
        sector[450] = 6;
        sector[455] = 8;
        sector[459] = 128;
        sector[510..].copy_from_slice(&[85, 170]);
        assert!(profile::Layout::new(34816).unwrap().mbr(&sector, desktop));
        assert!(!profile::Layout::new(34816).unwrap().mbr(&sector, !desktop));
        for n in 0..512 {
            sector[n] ^= 1;
            assert!(!profile::Layout::new(34816).unwrap().mbr(&sector, desktop));
            sector[n] ^= 1;
        }
    }
}

#[test]
fn exact_fat16_geometry() {
    let mut sector = [0u8; 512];
    sector[11..24].copy_from_slice(&[0, 2, 4, 1, 0, 2, 0, 2, 0, 128, 248, 32, 0]);
    sector[29] = 8;
    sector[43..62].copy_from_slice(b"BERRYDATA  FAT16   ");
    sector[510..].copy_from_slice(&[85, 170]);
    assert!(profile::Layout::new(34816).unwrap().bpb(&sector));
    for i in (11..24).chain(28..36).chain(43..62).chain(510..512) {
        sector[i] ^= 1;
        assert!(!profile::Layout::new(34816).unwrap().bpb(&sector));
        sector[i] ^= 1;
    }
}

#[test]
fn metadata_and_tail_are_never_writable() {
    for lba in 0..=34816 {
        assert_eq!(
            profile::Layout::new(34816).unwrap().writable(lba),
            (2049..=34812).contains(&lba)
        );
    }
    assert!(!profile::Layout::new(34816).unwrap().writable(u64::MAX));
}

#[test]
fn every_supported_size_binds_all_three_sources() {
    for mib in 16u64..=2047 {
        let sectors = mib * 2048;
        let end = 2048 + sectors;
        let g = profile::Layout::new(end).unwrap();
        let mut spc = 4;
        while sectors > 65536 * spc {
            spc *= 2;
        }
        let fat = sectors.div_ceil(spc * 256);
        assert_eq!(g.fat, fat);
        let start = 2048 + 1 + 2 * fat + 32;
        let last = start + (end - start) / spc * spc;
        assert!(g.writable(last - 1));
        assert!(!g.writable(last));
        assert!(!g.writable(end));
        assert!(!g.writable(2048));
        assert!(g.writable(2049));
        let mut b = [0u8; 512];
        b[11..24].copy_from_slice(&[0, 2, spc as u8, 1, 0, 2, 0, 2, 0, 0, 248, 0, 0]);
        b[22..24].copy_from_slice(&(fat as u16).to_le_bytes());
        if sectors < 65536 {
            b[19..21].copy_from_slice(&(sectors as u16).to_le_bytes());
        } else {
            b[32..36].copy_from_slice(&(sectors as u32).to_le_bytes());
        }
        b[29] = 8;
        b[43..62].copy_from_slice(b"BERRYDATA  FAT16   ");
        b[510..].copy_from_slice(&[85, 170]);
        assert!(g.bpb(&b));
        let mut m = [0u8; 512];
        m[..16].copy_from_slice(b"BerryOS Core v1!");
        m[450] = 6;
        m[455] = 8;
        m[458..462].copy_from_slice(&(sectors as u32).to_le_bytes());
        m[510..].copy_from_slice(&[85, 170]);
        assert!(g.mbr(&m, false));
        assert!(!g.mbr(&m, true));
        let other = profile::Layout::new(if mib == 16 { end + 2048 } else { end - 2048 }).unwrap();
        assert!(!other.bpb(&b));
        assert!(!other.mbr(&m, false));
        assert!(profile::Layout::new(end - 1).is_none());
    }
    for end in [0, 2048, 16 * 2048, 2049 * 2048, 2050 * 2048, u64::MAX] {
        assert!(profile::Layout::new(end).is_none());
    }
}
