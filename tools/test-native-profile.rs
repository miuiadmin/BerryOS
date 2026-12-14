//! Standalone host tests: rustc --edition=2021 --test tools/test-native-profile.rs
#[path = "../drivers/bins/vblk/src/profile.rs"]
mod profile;

#[test]
fn exact_ata_capacity_and_sector_width() {
    let mut id = [0u8; 512];
    id[99] = 3;
    id[167] = 4;
    id[200..208].copy_from_slice(&34816u64.to_le_bytes());
    assert!(profile::identify(&id));
    for byte in [99, 167, 200, 207] {
        let mut bad = id;
        bad[byte] ^= if byte == 167 { 4 } else { 1 };
        assert!(!profile::identify(&bad));
    }
    id[213] = 0x50;
    id[235] = 8; // 4096-byte logical sectors
    assert!(!profile::identify(&id));
    id[235] = 1;
    assert!(profile::identify(&id));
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
        assert!(profile::mbr(&sector, desktop));
        assert!(!profile::mbr(&sector, !desktop));
        for n in 0..512 {
            sector[n] ^= 1;
            assert!(!profile::mbr(&sector, desktop));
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
    assert!(profile::bpb(&sector));
    for i in (11..24).chain(28..36).chain(43..62).chain(510..512) {
        sector[i] ^= 1;
        assert!(!profile::bpb(&sector));
        sector[i] ^= 1;
    }
}

#[test]
fn metadata_and_tail_are_never_writable() {
    for lba in 0..=34816 {
        assert_eq!(profile::writable(lba), (2049..=34812).contains(&lba));
    }
    assert!(!profile::writable(u64::MAX));
}
