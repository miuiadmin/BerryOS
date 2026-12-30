//! Minimal FAT16 read/write driver for the x86 data disk.
//!
//! The kernel deliberately exposes only one-sector `BLK_RW`.  This module is
//! the user-side driver: it discovers the FAT16 volume, reads the first FAT
//! copy and the root directory, follows short cluster chains, and commits a
//! small file by updating both FAT copies, its data sectors, and one root
//! directory entry.  The shell-facing commands are `fatls`, `fatread`, and
//! `fatwrite`; the existing raw-sector `blk*` commands remain unchanged.
//!
//! All volume logic goes through the [`SectorIo`] trait so the host tests can
//! drive the same code over an in-memory disk; the guest wrapper binds the
//! trait to `BLK_RW`.  Scope: root directory only, 8.3 names, one file at a
//! time, no sub-directories, no LFN, no power-loss atomicity.

use berry_fatfs::{
    dir_entry, dir_find, dir_free_slot, dir_put_entry, encode_file_entry, fat11_display, fat_entry,
    fat_set, fat_table_covers_clusters, find_free_cluster, name_to_fat11, parse_bpb, Bpb, DirKind,
    DirSlot, FatBits, FatEntry, FAT16_EOC, SECTOR,
};

#[cfg(any(test, all(feature = "x86-guest-verify", feature = "x86-guest-blk", target_arch = "x86_64", target_env = "musl")))]
#[path = "x86layer.rs"]
pub mod layer;

/// Maximum file payload accepted by the small shell writer.  The serial line
/// cap keeps real command payloads far below this; the bound only stops a
/// single write from walking an unbounded cluster chain.
pub const MAX_WRITE: usize = 8 * 1024;

/// Highest LBA probed for a FAT16 boot sector (the product disk keeps the
/// #380 raw-sector prefix in LBA 0..15 and puts the volume at LBA 16).
pub const SCAN_SECTORS: u64 = 64;

/// 8.3 name conversion is shared with the FAT parser.  The parser's contract
/// intentionally accepts only the uppercase `[A-Z0-9]` namespace.
pub fn name11(name: &str) -> Option<[u8; 11]> {
    name_to_fat11(name.as_bytes())
}

/// Render an on-disk 8.3 name without introducing a second formatting rule.
pub fn display_name(name: &[u8; 11]) -> Option<String> {
    let mut buf = [0u8; 13];
    let n = fat11_display(name, &mut buf)?;
    Some(String::from_utf8_lossy(&buf[..n]).into_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NoDataDisk,
    NotFat16,
    Io,
    BadName,
    NotFound,
    IsDirectory,
    NoSpace,
    Corrupt,
    TooLarge,
}

impl Error {
    /// Shell-facing text (single source for every `fat*` diagnostic).
    pub fn text(self) -> &'static str {
        match self {
            Error::NoDataDisk => "no data disk",
            Error::NotFat16 => "FAT16 volume not found",
            Error::Io => "device error",
            Error::BadName => "bad 8.3 name",
            Error::NotFound => "not found",
            Error::IsDirectory => "is a directory",
            Error::NoSpace => "no space",
            Error::Corrupt => "corrupt FAT16 volume",
            Error::TooLarge => "file too large",
        }
    }
}

/// One 512-byte sector at a time, exactly the granularity the kernel ABI
/// offers.  Implementations must reject out-of-range LBAs with [`Error::Io`].
pub trait SectorIo {
    fn read_sector(&mut self, lba: u64, out: &mut [u8; SECTOR]) -> Result<(), Error>;
    fn write_sector(&mut self, lba: u64, data: &[u8; SECTOR]) -> Result<(), Error>;
}

/// An opened FAT16 volume: geometry plus cached FAT #0 and root directory.
pub struct Volume {
    sectors: u64,
    base: u64,
    bpb: Bpb,
    fat: Vec<u8>,
    root: Vec<u8>,
}

/// Locate a well-formed FAT16 volume whose boot sector lies in
/// `0..min(SCAN_SECTORS, sectors)`.  The BPB `hidden` field must equal the
/// boot LBA so a stray signature inside the raw prefix cannot be mistaken
/// for a volume; the whole volume must fit inside the disk.
pub fn find_volume(io: &mut impl SectorIo, sectors: u64) -> Result<(Bpb, u64), Error> {
    let scan = sectors.min(SCAN_SECTORS);
    for lba in 0..scan {
        let mut boot = [0u8; SECTOR];
        if io.read_sector(lba, &mut boot).is_err() {
            continue;
        }
        let Some(bpb) = parse_bpb(&boot) else {
            continue;
        };
        let fits = lba
            .checked_add(bpb.total as u64)
            .is_some_and(|end| end <= sectors);
        if !fits
            || !matches!(bpb.fat_bits, FatBits::Fat16)
            || bpb.bps as usize != SECTOR
            || bpb.hidden as u64 != lba
            || bpb.root_secs == 0
            || !fat_table_covers_clusters(&bpb)
        {
            continue;
        }
        return Ok((bpb, lba));
    }
    Err(Error::NotFat16)
}

impl Volume {
    pub fn open(io: &mut impl SectorIo, sectors: u64) -> Result<Self, Error> {
        if sectors == 0 {
            return Err(Error::NoDataDisk);
        }
        let (bpb, base) = find_volume(io, sectors)?;
        let fat_len = (bpb.fat_sz as usize)
            .checked_mul(SECTOR)
            .ok_or(Error::Corrupt)?;
        let root_len = (bpb.root_secs as usize)
            .checked_mul(SECTOR)
            .ok_or(Error::Corrupt)?;
        let mut fat = vec![0u8; fat_len];
        for i in 0..bpb.fat_sz as u64 {
            let mut sec = [0u8; SECTOR];
            io.read_sector(base + bpb.fat_sector as u64 + i, &mut sec)?;
            fat[i as usize * SECTOR..(i as usize + 1) * SECTOR].copy_from_slice(&sec);
        }
        let mut root = vec![0u8; root_len];
        for i in 0..bpb.root_secs as u64 {
            let mut sec = [0u8; SECTOR];
            io.read_sector(base + bpb.root_sector as u64 + i, &mut sec)?;
            root[i as usize * SECTOR..(i as usize + 1) * SECTOR].copy_from_slice(&sec);
        }
        // Reserved entries 0/1 carry the media byte and the EOC marker (mkfat
        // writes 0xFFF0 / 0xFFFF); `fat_entry` refuses them by design, so the
        // raw words are checked here.
        let fat0 = u16::from_le_bytes([fat[0], fat[1]]);
        let fat1 = u16::from_le_bytes([fat[2], fat[3]]);
        if fat0 & 0xFF00 != 0xFF00 || fat1 != FAT16_EOC as u16 {
            return Err(Error::Corrupt);
        }
        Ok(Self {
            sectors,
            base,
            bpb,
            fat,
            root,
        })
    }

    /// Root directory file names in on-disk order (volume label, deleted and
    /// LFN entries skipped; the first end marker stops the walk).
    pub fn list(&self) -> Vec<String> {
        let mut out = Vec::new();
        for i in 0..self.root.len() / 32 {
            let e = &self.root[i * 32..i * 32 + 32];
            match dir_entry(e) {
                Some(DirKind::End) => break,
                Some(DirKind::File(file)) | Some(DirKind::Dir(file)) => {
                    if let Some(name) = display_name(&file.name) {
                        out.push(name);
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn lookup(&self, name: &[u8; 11]) -> Result<(usize, u32, u32), Error> {
        match dir_find(&self.root, name) {
            Some((idx, DirKind::File(f))) => Ok((idx, f.first_clus, f.size)),
            Some((_, DirKind::Dir(_))) => Err(Error::IsDirectory),
            _ => Err(Error::NotFound),
        }
    }

    fn cluster_lba(&self, cluster: u32, sector: u64) -> Result<u64, Error> {
        let rel = self.bpb.data_sector as u64 + (cluster as u64 - 2) * self.bpb.spc as u64 + sector;
        self.base
            .checked_add(rel)
            .filter(|lba| *lba < self.sectors)
            .ok_or(Error::Corrupt)
    }

    /// Read a root file by 8.3 name; the walk stops at the recorded size and
    /// refuses chains that run past the cluster heap or end early.
    pub fn read(&self, io: &mut impl SectorIo, name: &str) -> Result<Vec<u8>, Error> {
        let name = name11(name).ok_or(Error::BadName)?;
        let (_, mut cluster, size) = self.lookup(&name)?;
        let wanted = size as usize;
        if wanted == 0 {
            return Ok(Vec::new());
        }
        if self.bpb.spc == 0 || cluster < 2 || cluster > 0xFFF6 {
            return Err(Error::Corrupt);
        }
        let mut out = Vec::with_capacity(wanted.min(MAX_WRITE * 4));
        let mut visited = 0u32;
        while out.len() < wanted {
            if visited >= self.bpb.cluster_count {
                return Err(Error::Corrupt);
            }
            visited += 1;
            for s in 0..self.bpb.spc as u64 {
                let mut sec = [0u8; SECTOR];
                io.read_sector(self.cluster_lba(cluster, s)?, &mut sec)?;
                let take = (wanted - out.len()).min(SECTOR);
                out.extend_from_slice(&sec[..take]);
                if out.len() == wanted {
                    break;
                }
            }
            if out.len() == wanted {
                break;
            }
            cluster = match fat_entry(&self.fat, cluster, FatBits::Fat16) {
                Some(FatEntry::Next(next)) if next >= 2 && next <= 0xFFF6 => next,
                _ => return Err(Error::Corrupt),
            };
        }
        Ok(out)
    }

    /// Create or overwrite a root file with `data` (≤ [`MAX_WRITE`]).  The
    /// write order is data clusters → both FAT copies → root directory, so a
    /// torn write leaves at most an unreferenced cluster chain, never a
    /// directory entry pointing past the FAT.
    pub fn write(&mut self, io: &mut impl SectorIo, name: &str, data: &[u8]) -> Result<(), Error> {
        if data.len() > MAX_WRITE {
            return Err(Error::TooLarge);
        }
        let name = name11(name).ok_or(Error::BadName)?;
        let old = match dir_find(&self.root, &name) {
            Some((idx, DirKind::File(f))) => Some((idx, f.first_clus)),
            Some((_, DirKind::Dir(_))) => return Err(Error::IsDirectory),
            _ => None,
        };
        let slot = match old {
            Some((idx, _)) => idx,
            None => match dir_free_slot(&self.root) {
                DirSlot::Reuse(i) | DirSlot::Fresh(i) => i,
                DirSlot::Full => return Err(Error::NoSpace),
            },
        };
        let cluster_bytes = self.bpb.spc as usize * SECTOR;
        if cluster_bytes == 0 {
            return Err(Error::Corrupt);
        }
        let count = data.len().max(1).div_ceil(cluster_bytes);
        if count > self.bpb.cluster_count as usize {
            return Err(Error::TooLarge);
        }
        // Release the old chain in the in-memory table first so its clusters
        // are reusable; nothing reaches the disk until allocation succeeds.
        if let Some((_, first)) = old {
            let mut c = first;
            let mut guard = 0u32;
            while (2..=0xFFF6).contains(&c) && guard < self.bpb.cluster_count {
                guard += 1;
                let next = fat_entry(&self.fat, c, FatBits::Fat16);
                fat_set(&mut self.fat, c, 0, FatBits::Fat16).ok_or(Error::Corrupt)?;
                c = match next {
                    Some(FatEntry::Next(n)) => n,
                    _ => break,
                };
            }
        }
        let mut chain = Vec::with_capacity(count);
        let mut start = 2u32;
        for _ in 0..count {
            let c = find_free_cluster(&self.fat, start, self.bpb.cluster_count, FatBits::Fat16)
                .ok_or(Error::NoSpace)?;
            chain.push(c);
            // Reserve in-memory before searching again so the same cluster is
            // never handed out twice; the final link is fixed up below.
            fat_set(&mut self.fat, c, FAT16_EOC, FatBits::Fat16).ok_or(Error::Corrupt)?;
            start = c.saturating_add(1);
        }
        for i in 0..chain.len() {
            let next = chain.get(i + 1).copied().unwrap_or(FAT16_EOC);
            fat_set(&mut self.fat, chain[i], next, FatBits::Fat16).ok_or(Error::Corrupt)?;
        }
        for (i, &cluster) in chain.iter().enumerate() {
            let mut cluster_buf = vec![0u8; cluster_bytes];
            let begin = i * cluster_bytes;
            let end = (begin + cluster_bytes).min(data.len());
            if begin < end {
                cluster_buf[..end - begin].copy_from_slice(&data[begin..end]);
            }
            for s in 0..self.bpb.spc as u64 {
                let mut sec = [0u8; SECTOR];
                sec.copy_from_slice(&cluster_buf[s as usize * SECTOR..(s as usize + 1) * SECTOR]);
                io.write_sector(self.cluster_lba(cluster, s)?, &sec)?;
            }
        }
        let mut entry = [0u8; 32];
        encode_file_entry(
            &name,
            chain[0],
            data.len() as u32,
            &mut entry,
            FatBits::Fat16,
        )
        .ok_or(Error::Corrupt)?;
        if !dir_put_entry(&mut self.root, slot, &entry) {
            return Err(Error::Corrupt);
        }
        // Mirror every FAT copy so a reader consulting FAT #1 sees the same
        // chains as one consulting FAT #0.
        for copy in 0..self.bpb.nfats as u64 {
            for i in 0..self.bpb.fat_sz as u64 {
                let mut sec = [0u8; SECTOR];
                sec.copy_from_slice(&self.fat[i as usize * SECTOR..(i as usize + 1) * SECTOR]);
                let lba =
                    self.base + self.bpb.fat_sector as u64 + copy * self.bpb.fat_sz as u64 + i;
                io.write_sector(lba, &sec)?;
            }
        }
        for i in 0..self.bpb.root_secs as u64 {
            let mut sec = [0u8; SECTOR];
            sec.copy_from_slice(&self.root[i as usize * SECTOR..(i as usize + 1) * SECTOR]);
            io.write_sector(self.base + self.bpb.root_sector as u64 + i, &sec)?;
        }
        Ok(())
    }
}

/// Guest binding: the kernel's single-sector `BLK_RW`.
#[cfg(all(feature = "x86-guest-blk", target_arch = "x86_64", target_env = "musl"))]
struct BlkIo;

#[cfg(all(feature = "x86-guest-blk", target_arch = "x86_64", target_env = "musl"))]
impl SectorIo for BlkIo {
    fn read_sector(&mut self, lba: u64, out: &mut [u8; SECTOR]) -> Result<(), Error> {
        match berry_sys::x86_blk_rw(lba, out, 0) {
            0 => Ok(()),
            _ => Err(Error::Io),
        }
    }

    fn write_sector(&mut self, lba: u64, data: &[u8; SECTOR]) -> Result<(), Error> {
        let mut copy = *data;
        match berry_sys::x86_blk_rw(lba, &mut copy, 1) {
            0 => Ok(()),
            _ => Err(Error::Io),
        }
    }
}

#[cfg(all(feature = "x86-guest-blk", target_arch = "x86_64", target_env = "musl"))]
fn open_guest() -> Result<(Volume, BlkIo), Error> {
    let mut sectors = 0u64;
    let status = berry_sys::x86_blk_info(&mut sectors);
    if status != 0 || sectors == 0 {
        return Err(Error::NoDataDisk);
    }
    let mut io = BlkIo;
    let volume = Volume::open(&mut io, sectors)?;
    Ok((volume, io))
}

#[cfg(all(feature = "x86-guest-blk", target_arch = "x86_64", target_env = "musl"))]
pub fn list() -> Result<Vec<String>, Error> {
    open_guest().map(|(v, _)| v.list())
}

#[cfg(all(feature = "x86-guest-blk", target_arch = "x86_64", target_env = "musl"))]
pub fn read(name: &str) -> Result<Vec<u8>, Error> {
    let (v, mut io) = open_guest()?;
    v.read(&mut io, name)
}

#[cfg(all(feature = "x86-guest-blk", target_arch = "x86_64", target_env = "musl"))]
pub fn write(name: &str, data: &[u8]) -> Result<(), Error> {
    let (mut v, mut io) = open_guest()?;
    v.write(&mut io, name, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In-memory disk for the host tests.
    struct MemIo(Vec<u8>);

    impl SectorIo for MemIo {
        fn read_sector(&mut self, lba: u64, out: &mut [u8; SECTOR]) -> Result<(), Error> {
            let at = usize::try_from(lba * SECTOR as u64).map_err(|_| Error::Io)?;
            let end = at.checked_add(SECTOR).ok_or(Error::Io)?;
            if end > self.0.len() {
                return Err(Error::Io);
            }
            out.copy_from_slice(&self.0[at..end]);
            Ok(())
        }

        fn write_sector(&mut self, lba: u64, data: &[u8; SECTOR]) -> Result<(), Error> {
            let at = usize::try_from(lba * SECTOR as u64).map_err(|_| Error::Io)?;
            let end = at.checked_add(SECTOR).ok_or(Error::Io)?;
            if end > self.0.len() {
                return Err(Error::Io);
            }
            self.0[at..end].copy_from_slice(data);
            Ok(())
        }
    }

    /// Independent minimal FAT16 builder for the tests (the `pack16` discipline
    /// in berry-fatfs: a second implementation, not the mkfat output).
    fn u16le(v: u16) -> [u8; 2] {
        v.to_le_bytes()
    }

    /// 4200 sectors: reserved 1, FAT×2 of 17 sectors, root 1, data 4164
    /// sectors / 1 spc = 4164 clusters → FAT16 domain, and 17×512 B is
    /// enough table for 4166 entries (the parser enforces that bound).
    const FAT_SZ: usize = 17;
    const CLUSTERS: u32 = 4164;

    fn set_fat(disk: &mut [u8], n: usize, v: u16) {
        for copy in 0..2 {
            let at = (1 + copy * FAT_SZ) * SECTOR + n * 2;
            disk[at..at + 2].copy_from_slice(&v.to_le_bytes());
        }
    }

    fn put_entry(disk: &mut [u8], slot: usize, name: &[u8; 11], clus: u16, size: u32) {
        let at = (1 + 2 * FAT_SZ) * SECTOR + slot * 32;
        disk[at..at + 11].copy_from_slice(name);
        disk[at + 11] = 0x20;
        disk[at + 26..at + 28].copy_from_slice(&u16le(clus));
        disk[at + 28..at + 32].copy_from_slice(&size.to_le_bytes());
    }

    fn fat16_disk() -> MemIo {
        let total = 4200u32;
        let fat_sz = FAT_SZ as u32;
        let mut disk = vec![0u8; total as usize * SECTOR];
        disk[0..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
        disk[11..13].copy_from_slice(&u16le(512));
        disk[13] = 1;
        disk[14..16].copy_from_slice(&u16le(1));
        disk[16] = 2;
        disk[17..19].copy_from_slice(&u16le(16));
        disk[19..21].copy_from_slice(&u16le(total as u16));
        disk[21] = 0xF0;
        disk[22..24].copy_from_slice(&u16le(fat_sz as u16));
        disk[24..26].copy_from_slice(&u16le(63));
        disk[26..28].copy_from_slice(&u16le(255));
        disk[38] = 0x29;
        disk[54..62].copy_from_slice(b"FAT16   ");
        disk[510..512].copy_from_slice(&[0x55, 0xAA]);
        set_fat(&mut disk, 0, 0xFFF0);
        set_fat(&mut disk, 1, 0xFFFF);
        // Volume label in slot 0, HOSTPAT.TXT (16 B, cluster 2) in slot 1.
        let root = (1 + 2 * FAT_SZ) * SECTOR;
        disk[root..root + 11].copy_from_slice(b"BERRYBOOT  ");
        disk[root + 11] = 0x08;
        set_fat(&mut disk, 2, 0xFFFF);
        put_entry(&mut disk, 1, b"HOSTPAT TXT", 2, 16);
        let data = (1 + 2 * FAT_SZ + 1) * SECTOR;
        disk[data..data + 16].copy_from_slice(b"HOSTPATTERN0001\n");
        MemIo(disk)
    }

    fn sectors(io: &MemIo) -> u64 {
        (io.0.len() / SECTOR) as u64
    }

    fn open_vol(io: &mut MemIo) -> Volume {
        let n = sectors(io);
        Volume::open(io, n).unwrap()
    }

    fn find_vol(io: &mut MemIo) -> Result<(Bpb, u64), Error> {
        let n = sectors(io);
        find_volume(io, n)
    }

    #[test]
    fn names_are_strict_83() {
        assert_eq!(name11("HOSTPAT.TXT"), Some(*b"HOSTPAT TXT"));
        assert_eq!(name11("GUEST.TXT"), Some(*b"GUEST   TXT"));
        assert!(name11("NOEXT").is_some());
        assert!(name11("hostpat.txt").is_none());
        assert!(name11("TOO-LONG.TXT").is_none());
        assert!(name11("A.B.C").is_none());
        assert!(name11("").is_none());
    }

    #[test]
    fn display_roundtrip() {
        let n = name11("HOSTPAT.TXT").unwrap();
        assert_eq!(display_name(&n).as_deref(), Some("HOSTPAT.TXT"));
        assert_eq!(display_name(b"NOEXT      ").as_deref(), Some("NOEXT"));
    }

    #[test]
    fn error_texts_are_stable() {
        assert_eq!(Error::NotFat16.text(), "FAT16 volume not found");
        assert_eq!(Error::BadName.text(), "bad 8.3 name");
        assert_eq!(Error::NoSpace.text(), "no space");
    }

    #[test]
    fn list_skips_label_and_reads_seed_file() {
        let mut io = fat16_disk();
        let v = open_vol(&mut io);
        assert_eq!(v.base, 0);
        assert_eq!(v.bpb.cluster_count, CLUSTERS);
        assert_eq!(v.list(), ["HOSTPAT.TXT"]);
        assert_eq!(
            v.read(&mut io, "HOSTPAT.TXT").unwrap(),
            b"HOSTPATTERN0001\n"
        );
    }

    #[test]
    fn write_then_read_back_and_overwrite_reuses_the_chain() {
        let mut io = fat16_disk();
        let mut v = open_vol(&mut io);
        v.write(&mut io, "GUEST.TXT", b"BERRYFAT16").unwrap();
        // A fresh open reads everything back from the disk bytes alone.
        let mut again = open_vol(&mut io);
        assert_eq!(again.list(), ["HOSTPAT.TXT", "GUEST.TXT"]);
        assert_eq!(again.read(&mut io, "GUEST.TXT").unwrap(), b"BERRYFAT16");
        // Both FAT copies agree on the new chain.
        for copy in 0..2 {
            let at = (1 + copy * FAT_SZ) * SECTOR + 3 * 2;
            assert_eq!(&io.0[at..at + 2], &0xFFFFu16.to_le_bytes());
        }
        // Overwrite with a two-cluster payload: the old cluster is released
        // and the new chain is contiguous from the first free cluster.
        let big: Vec<u8> = (0..(1024 + 100)).map(|i| (i % 251) as u8).collect();
        again.write(&mut io, "GUEST.TXT", &big).unwrap();
        let third = open_vol(&mut io);
        assert_eq!(third.read(&mut io, "GUEST.TXT").unwrap(), big);
        assert_eq!(third.list(), ["HOSTPAT.TXT", "GUEST.TXT"]);
        // Cluster 3 (the first write's single cluster) was freed and reused
        // as the head of the new chain; 4 continues it.
        let at = 1 * SECTOR + 3 * 2;
        assert_eq!(u16::from_le_bytes([io.0[at], io.0[at + 1]]), 4);
    }

    #[test]
    fn write_refusals_leave_the_disk_untouched() {
        let mut io = fat16_disk();
        let mut v = open_vol(&mut io);
        let before = io.0.clone();
        assert_eq!(v.write(&mut io, "guest.txt", b"x"), Err(Error::BadName));
        assert_eq!(v.read(&mut io, "guest.txt"), Err(Error::BadName));
        assert_eq!(v.read(&mut io, "NOPE.TXT"), Err(Error::NotFound));
        assert_eq!(
            v.write(&mut io, "BIG.BIN", &vec![0u8; MAX_WRITE + 1]),
            Err(Error::TooLarge)
        );
        assert_eq!(io.0, before, "a refused write must not touch the disk");
    }

    #[test]
    fn full_disk_and_full_root_report_no_space() {
        let mut io = fat16_disk();
        let mut v = open_vol(&mut io);
        // MAX_WRITE caps a single write, so exhaust the heap through the FAT
        // directly (the writer only needs the table to look full).
        for c in 2..=v.bpb.cluster_count + 1 {
            fat_set(&mut v.fat, c, FAT16_EOC, FatBits::Fat16).unwrap();
        }
        assert_eq!(v.write(&mut io, "NEW.TXT", b"x"), Err(Error::NoSpace));
        // Root directory full: every slot occupied by a file entry.
        let mut io2 = fat16_disk();
        let mut v2 = open_vol(&mut io2);
        for slot in 0..16 {
            let at = slot * 32;
            v2.root[at..at + 11].copy_from_slice(b"FILE       ");
            v2.root[at + 11] = 0x20;
        }
        assert_eq!(v2.write(&mut io2, "NEW.TXT", b"x"), Err(Error::NoSpace));
    }

    #[test]
    fn volume_is_found_after_a_raw_prefix_and_rejected_when_misplaced() {
        // Product layout: 16 raw sectors, then the volume; BPB hidden = 16.
        let MemIo(vol) = fat16_disk();
        let mut disk = vec![0u8; (16 * SECTOR) + vol.len()];
        disk[..16].copy_from_slice(b"HOSTPATTERN0001\n");
        disk[16 * SECTOR..].copy_from_slice(&vol);
        disk[16 * SECTOR + 28..16 * SECTOR + 32].copy_from_slice(&16u32.to_le_bytes());
        let mut io = MemIo(disk);
        let (bpb, base) = find_vol(&mut io).unwrap();
        assert_eq!((base, bpb.hidden), (16, 16));
        let mut v = open_vol(&mut io);
        assert_eq!(
            v.read(&mut io, "HOSTPAT.TXT").unwrap(),
            b"HOSTPATTERN0001\n"
        );
        v.write(&mut io, "GUEST.TXT", b"BERRYFAT16").unwrap();
        // The raw prefix is untouched by the FAT16 write.
        assert_eq!(&io.0[..16], b"HOSTPATTERN0001\n");
        // hidden ≠ boot LBA → not accepted as the volume.
        io.0[16 * SECTOR + 28..16 * SECTOR + 32].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(find_vol(&mut io), Err(Error::NotFat16));
        // Volume that claims more sectors than the disk has → refused.
        io.0[16 * SECTOR + 28..16 * SECTOR + 32].copy_from_slice(&16u32.to_le_bytes());
        io.0[16 * SECTOR + 19..16 * SECTOR + 21].copy_from_slice(&65535u16.to_le_bytes());
        assert_eq!(find_vol(&mut io), Err(Error::NotFat16));
    }

    #[test]
    fn empty_disk_and_broken_fat_are_refused() {
        assert_eq!(
            Volume::open(&mut MemIo(Vec::new()), 0).err(),
            Some(Error::NoDataDisk)
        );
        let mut io = fat16_disk();
        io.0[1 * SECTOR + 3] = 0x00; // FAT[1] no longer 0xFFFF
        let n = sectors(&io);
        assert_eq!(Volume::open(&mut io, n).err(), Some(Error::Corrupt));
    }
}
