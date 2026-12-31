//! Signed headless only: publish a verified inbox by one FAT16 root-sector
//! switch. The 8 MiB disk cannot hold two copies of the ~4.8 MiB BAP. Reuse
//! its chains (as for rename), never buffer it in the 4 MiB shell heap.

use super::{name11, SectorIo};
use berry_fatfs::{dir_find, encode_file_entry, fat16_set, DirKind, FatBits, FAT16_EOC, SECTOR};

type Block = [u8; SECTOR];
type Result<T> = std::result::Result<T, &'static str>;
const ZERO: Block = [0; SECTOR];
const HOST: &[u8] = b"HOSTPATTERN0001\n";
const SEED: (&str, u32) = ("HOSTPAT.TXT", HOST.len() as u32);
const TARGET: [&str; 3] = ["DESKMAN.JSN", "DESKTOP.BAP", "DESKTOP.SIG"];
const DIRTY: &str = "unexpected data disk layout";

// Exact mkfat.build_data_disk geometry; the shared --fixture16 BPB differs
// only in the volume's hidden-sector count. No discovery of arbitrary media.
const BOOT: u64 = 16;
const SECTORS: u64 = BOOT + 16384;
const FAT_LEN: u64 = 16;
const ROOT: u64 = BOOT + 1 + 2 * FAT_LEN;
const DATA: u64 = ROOT + 1;
const SPC: u64 = 4;
const BPB: Block = {
    let fixture = include_bytes!("../../../berry-fatfs/tests/volume_fixture_fat16.bin");
    let mut sector = *fixture.first_chunk::<SECTOR>().unwrap();
    sector[28] = BOOT as u8;
    sector
};

fn read(io: &mut impl SectorIo, lba: u64) -> Result<Block> {
    let mut sector = ZERO;
    io.read_sector(lba, &mut sector).map_err(|e| e.text())?;
    Ok(sector)
}

fn expect(io: &mut impl SectorIo, lba: u64, expected: &[u8]) -> Result<()> {
    (read(io, lba)? == expected).then_some(()).ok_or(DIRTY)
}

fn padded(bytes: &[u8]) -> Block {
    let mut block = ZERO;
    block[..bytes.len()].copy_from_slice(bytes);
    block
}

fn prefix(io: &mut impl SectorIo, sectors: u64) -> Result<()> {
    if sectors != SECTORS {
        return Err(DIRTY);
    }
    expect(io, 0, &padded(HOST))?;
    for lba in 1..BOOT {
        expect(io, lba, &ZERO)?;
    }
    expect(io, BOOT, &BPB)
}

/// Reconstruct exactly the contiguous chains and sorted directory that mkfat
/// emits. Both FAT copies, the root (including unused slots), HOSTPAT, slack
/// and the entire free area must agree before a single sector can be changed.
struct Layout {
    root: Block,
    fat: Vec<u8>,
    end: u64,
}

impl Layout {
    fn new(files: &[(&str, u32)]) -> Result<Self> {
        let mut root = ZERO;
        let mut label = [0; 32];
        encode_file_entry(b"BERRYBOOT  ", 0, 0, &mut label, FatBits::Fat16).ok_or(DIRTY)?;
        label[11] = 8;
        root[..32].copy_from_slice(&label);
        let mut fat = vec![0; FAT_LEN as usize * SECTOR];
        fat[..4].copy_from_slice(&[0xf0, 0xff, 0xff, 0xff]);
        let mut next = 2;
        for ((name, size), entry) in files.iter().zip(root[32..].chunks_exact_mut(32)) {
            let first = next;
            next += size.div_ceil(SPC as u32 * SECTOR as u32);
            if *size == 0 || data_lba(next) > SECTORS {
                return Err(DIRTY);
            }
            encode_file_entry(
                &name11(name).ok_or(DIRTY)?,
                first,
                *size,
                entry.try_into().unwrap(),
                FatBits::Fat16,
            )
            .ok_or(DIRTY)?;
            for c in first..next {
                fat16_set(&mut fat, c, if c + 1 == next { FAT16_EOC } else { c + 1 })
                    .ok_or(DIRTY)?;
            }
        }
        Ok(Self {
            root,
            fat,
            end: data_lba(next),
        })
    }

    fn check(&self, io: &mut impl SectorIo, receipt: &[u8]) -> Result<()> {
        expect(io, ROOT, &self.root)?;
        for (i, block) in self.fat.chunks_exact(SECTOR).enumerate() {
            let lba = BOOT + 1 + i as u64;
            expect(io, lba, block)?;
            expect(io, lba + FAT_LEN, block)?;
        }
        for entry in self.root[32..].chunks_exact(32) {
            let Some(DirKind::File(file)) = berry_fatfs::dir_entry(entry) else {
                break;
            };
            let start = data_lba(file.first_clus);
            if &file.name == b"HOSTPAT TXT" {
                expect(io, start, &padded(HOST))?;
            } else if &file.name == b"INSTALL JSN" {
                expect(io, start, &padded(receipt)).map_err(|_| "install receipt mismatch")?;
            }
            // File bodies are covered by the shared streaming verifier. Also
            // reject nonzero bytes in partial sectors and cluster padding.
            let bytes = u64::from(file.size);
            let sectors = bytes.div_ceil(SECTOR as u64);
            let tail = bytes as usize % SECTOR;
            if tail != 0
                && read(io, start + sectors - 1)?[tail..]
                    .iter()
                    .any(|&b| b != 0)
            {
                return Err(DIRTY);
            }
            for i in sectors..sectors.next_multiple_of(SPC) {
                expect(io, start + i, &ZERO)?;
            }
        }
        for lba in self.end..SECTORS {
            expect(io, lba, &ZERO)?;
        }
        Ok(())
    }
}

fn data_lba(cluster: u32) -> u64 {
    DATA + (u64::from(cluster) - 2) * SPC
}

fn ledger(digest: &str) -> String {
    // Existing 4.14 receipt family. Whole-disk hashes belong in the external
    // receipt: the file on this very disk must not hash itself.
    format!(
        concat!(
        "{{\"archive_entries\":[\"DESKMAN.JSN\",\"DESKTOP.BAP\",\"DESKTOP.SIG\"],",
        "\"desktop_started\":false,\"files\":3,\"handles\":0,\"op\":\"install\",",
        "\"package_id\":\"desktop-env\",\"package_sha256\":\"{}\",\"processes\":0,",
        "\"product\":\"x86-headless\",\"runtime_chain\":\"NOT_STARTED\",",
        "\"schema\":\"berry.x86-desktop-layer.v1\",\"status\":\"PASS\",\"zero_residue\":false}}\n"
    ),
        digest
    )
}

fn write(io: &mut impl SectorIo, lba: u64, block: &Block) -> Result<()> {
    io.write_sector(lba, block).map_err(|e| e.text())?;
    expect(io, lba, block)
}

/// Stage only changed sectors. The root is last, and is the sole visibility
/// point for all three names and the ledger. Undo includes the failing write
/// itself (a device error does not imply that the sector stayed unchanged).
fn publish(io: &mut impl SectorIo, old: &Layout, new: &Layout, data: (u64, Block)) -> Result<()> {
    let mut undo = Vec::new();
    let mut replace = |lba, block| {
        undo.push((lba, read(io, lba)?));
        write(io, lba, block)
    };
    let commit = (|| {
        replace(data.0, &data.1)?;
        for (i, block) in new.fat.chunks_exact(SECTOR).enumerate() {
            if block != &old.fat[i * SECTOR..(i + 1) * SECTOR] {
                let lba = BOOT + 1 + i as u64;
                replace(lba, block.try_into().unwrap())?;
                replace(lba + FAT_LEN, block.try_into().unwrap())?;
            }
        }
        replace(ROOT, &new.root)
    })();
    if let Err(err) = commit {
        for (lba, bytes) in undo.into_iter().rev() {
            write(io, lba, &bytes).map_err(|_| "rollback failed; disk state unknown")?;
        }
        return Err(err);
    }
    Ok(())
}

/// A completed read-only preflight. The verifier streams the package; only
/// names, lengths, FAT geometry and the small ledger are kept here.
struct Checked<'a> {
    layout: Layout,
    files: Vec<(&'a str, u32)>,
    digest: String,
    receipt: String,
}

fn checked<'a>(
    io: &mut impl SectorIo,
    names: [&'a str; 3],
    installed: bool,
    verify: impl Fn(&str) -> Result<String>,
) -> Result<Checked<'a>> {
    let digest = verify(names[1])?;
    if digest.len() != 64 || !digest.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
        return Err("invalid package digest");
    }
    let receipt = ledger(&digest);
    if receipt.len() > SECTOR {
        return Err(DIRTY);
    }
    let root = read(io, ROOT)?;
    let mut files = Vec::new();
    for name in names {
        let Some((_, DirKind::File(file))) = dir_find(&root, &name11(name).ok_or(DIRTY)?) else {
            return Err(DIRTY);
        };
        files.push((name, file.size));
    }
    files.push(SEED);
    if installed {
        files.push(("INSTALL.JSN", receipt.len() as u32));
    }
    let layout = Layout::new(&files)?;
    layout.check(io, receipt.as_bytes())?;
    Ok(Checked { layout, files, digest, receipt })
}

#[derive(Debug, PartialEq, Eq)]
enum Media {
    Clean,
    Staged(String),
    Installed(String),
}

fn inspect(
    io: &mut impl SectorIo,
    sectors: u64,
    inbox: [&str; 3],
    verify: impl Fn(&str) -> Result<String>,
) -> Result<Media> {
    prefix(io, sectors)?;
    let root = read(io, ROOT)?;
    let clean = Layout::new(&[SEED])?;
    if root == clean.root {
        // An interrupted scrub can already have a clean-looking directory.
        clean.check(io, &[])?;
        return Ok(Media::Clean);
    }
    let present = |name: &str| -> Result<bool> {
        Ok(dir_find(&root, &name11(name).ok_or(DIRTY)?).is_some())
    };
    match (present(inbox[1])?, present(TARGET[1])?) {
        (true, false) => Ok(Media::Staged(checked(io, inbox, false, verify)?.digest)),
        (false, true) => Ok(Media::Installed(checked(io, TARGET, true, verify)?.digest)),
        _ => Err(DIRTY),
    }
}

/// Machine output contains only fixed tokens, booleans and a checked SHA-256.
/// Unknown media is not a clean disk. No display process state is inferred.
fn render_status(result: Result<Media>, gate: bool, json: bool) -> (String, i32) {
    let (state, digest) = match &result {
        Ok(Media::Clean) => ("clean", None),
        Ok(Media::Staged(hash)) => ("staged", Some(hash)),
        Ok(Media::Installed(hash)) => ("installed", Some(hash)),
        Err(_) => ("unknown", None),
    };
    let text = if json {
        let value = digest.map_or_else(|| "null".to_string(), |hash| format!("\"{hash}\""));
        format!(concat!("{{\"schema\":\"berry.x86-desktop-status.v1\",\"state\":\"{}\",",
            "\"package_sha256\":{},\"tx_gate\":{},\"runtime\":\"NOT_PROVEN\"}}\n"), state, value, gate)
    } else if let Err(reason) = &result {
        format!("desktop: status layer=unknown reason={reason}\n")
    } else {
        let hash = digest.map_or("-", String::as_str);
        format!("desktop: status layer={state} sha256={hash} tx_gate={gate} runtime=NOT_PROVEN\n")
    };
    (text, i32::from(result.is_err()))
}

fn transact(
    io: &mut impl SectorIo,
    sectors: u64,
    install: bool,
    inbox: [&str; 3],
    verify: impl Fn(&str) -> Result<String>,
) -> Result<String> {
    prefix(io, sectors)?;
    let names = if install { inbox } else { TARGET };
    let Checked { layout: old, mut files, digest, receipt } = checked(io, names, !install, verify)?;
    if install {
        for (file, name) in files.iter_mut().zip(TARGET) {
            file.0 = name;
        }
        files.push(("INSTALL.JSN", receipt.len() as u32));
        let new = Layout::new(&files)?;
        publish(io, &old, &new, (old.end, padded(receipt.as_bytes())))?;
        Ok(format!(
            "desktop-install: status=PASS files=3 started=false sha256={digest}\n"
        ))
    } else {
        // The original HOSTPAT occupies cluster 2 on the plain data disk.
        // Unpublish before scrubbing now-free bytes; never claim a clean
        // uninstall on an I/O error, and do not replay a partially erased BAP.
        let clean = Layout::new(&[SEED])?;
        publish(io, &old, &clean, (DATA, padded(HOST)))?;
        for lba in DATA + 1..old.end {
            io.write_sector(lba, &ZERO)
                .map_err(|_| "scrub failed; residue unknown")?;
        }
        prefix(io, sectors)?;
        clean.check(io, &[])?;
        Ok(format!("desktop-uninstall: status=PASS residue_zero=true files=0 handles=0 processes=0 started=false sha256={digest}\n"))
    }
}

#[cfg(not(test))]
fn tx_gate() -> bool {
    // This is the kernel's second bootstrap message, not bsh's export table.
    std::env::var("BERRY_X86_LAYER_TX").as_deref() == Ok("1")
}

#[cfg(not(test))]
fn disk_sectors() -> Result<u64> {
    let mut sectors = 0;
    if berry_sys::x86_blk_info(&mut sectors) != 0 || sectors == 0 {
        return Err("no data disk");
    }
    Ok(sectors)
}

#[cfg(not(test))]
pub fn status(json: bool, inbox: [&str; 3], verify: fn(&str) -> Result<String>) -> (String, i32) {
    let result = disk_sectors().and_then(|n| inspect(&mut super::BlkIo, n, inbox, verify));
    render_status(result, tx_gate(), json)
}

#[cfg(not(test))]
pub fn run(install: bool, inbox: [&str; 3], verify: fn(&str) -> Result<String>) -> Result<String> {
    if !tx_gate() {
        return Err("UserDebug gate closed");
    }
    transact(&mut super::BlkIo, disk_sectors()?, install, inbox, verify)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::x86fat16::Error;

    const INBOX: [&str; 3] = ["BMAN.JSN", "BUNDLE.BAP", "BUNDLE.SIG"];
    struct Disk {
        blocks: Vec<Block>,
        writes: Vec<u64>,
        fail: usize,
    }

    impl SectorIo for Disk {
        fn read_sector(&mut self, lba: u64, out: &mut Block) -> std::result::Result<(), Error> {
            *out = self.blocks[lba as usize];
            Ok(())
        }
        fn write_sector(&mut self, lba: u64, data: &Block) -> std::result::Result<(), Error> {
            self.blocks[lba as usize] = *data;
            self.writes.push(lba);
            if self.writes.len() == self.fail {
                Err(Error::Io)
            } else {
                Ok(())
            }
        }
    }

    fn disk(inbox: bool) -> Disk {
        let mut blocks = vec![ZERO; SECTORS as usize];
        blocks[0] = padded(HOST);
        blocks[BOOT as usize] = BPB;
        let mut files = vec![];
        if inbox {
            files.extend([(INBOX[0], 3), (INBOX[1], 16385), (INBOX[2], 1)]);
            blocks[DATA as usize] = padded(b"man");
            blocks[(DATA + SPC) as usize] = [1; SECTOR];
            blocks[(DATA + 10 * SPC) as usize] = padded(b"s");
        }
        files.push(("HOSTPAT.TXT", HOST.len() as u32));
        let m = Layout::new(&files).unwrap();
        blocks[(m.end - SPC) as usize] = padded(HOST);
        blocks[ROOT as usize] = m.root;
        for (i, block) in m.fat.chunks_exact(SECTOR).enumerate() {
            for start in [BOOT + 1, BOOT + 1 + FAT_LEN] {
                blocks[start as usize + i].copy_from_slice(block);
            }
        }
        Disk {
            blocks,
            writes: vec![],
            fail: 0,
        }
    }

    fn tx(d: &mut Disk, install: bool) -> Result<String> {
        transact(d, SECTORS, install, INBOX, |name| {
            assert_eq!(name, if install { "BUNDLE.BAP" } else { "DESKTOP.BAP" });
            Ok("a".repeat(64))
        })
    }

    fn observe(d: &mut Disk, package: &str) -> Result<Media> {
        let before = d.writes.len();
        let result = inspect(d, SECTORS, INBOX, |name| {
            assert_eq!(name, package);
            Ok("a".repeat(64))
        });
        assert_eq!(d.writes.len(), before, "status must never write, even on failure");
        result
    }

    #[test]
    fn status_is_read_only_and_revalidates_the_published_namespace() {
        let mut d = disk(true);
        assert_eq!(observe(&mut d, INBOX[1]), Ok(Media::Staged("a".repeat(64))));
        tx(&mut d, true).unwrap();
        assert_eq!(observe(&mut d, TARGET[1]), Ok(Media::Installed("a".repeat(64))));
        let writes = d.writes.len();
        assert_eq!(inspect(&mut d, SECTORS, INBOX, |_| Err("proof")), Err("proof"));
        assert!(inspect(&mut d, SECTORS, INBOX, |_| Ok("b".repeat(64))).is_err());
        assert_eq!(d.writes.len(), writes);
        for lba in [BOOT + 1, BOOT + 1 + FAT_LEN, DATA + 12 * SPC, SECTORS - 1] {
            d.blocks[lba as usize][0] ^= 1;
            assert!(observe(&mut d, TARGET[1]).is_err());
            d.blocks[lba as usize][0] ^= 1;
        }
        tx(&mut d, false).unwrap();
        assert_eq!(observe(&mut d, ""), Ok(Media::Clean));
        d.blocks[SECTORS as usize - 1][0] = 1;
        assert_eq!(observe(&mut d, ""), Err(DIRTY));
    }

    #[test]
    fn status_rejects_mixed_media_and_untrusted_values() {
        let mut d = disk(true);
        assert_eq!(inspect(&mut d, SECTORS - 1, INBOX, |_| unreachable!()), Err(DIRTY));
        for hash in ["a".repeat(63), "a".repeat(65), "A".repeat(64), "\"".repeat(64)] {
            assert_eq!(inspect(&mut d, SECTORS, INBOX, |_| Ok(hash.clone())), Err("invalid package digest"));
        }
        // Add a second package namespace alongside a perfectly valid inbox.
        let root = &mut d.blocks[ROOT as usize];
        root.copy_within(64..96, 160);
        root[160..171].copy_from_slice(&name11(TARGET[1]).unwrap());
        assert_eq!(inspect(&mut d, SECTORS, INBOX, |_| unreachable!()), Err(DIRTY));
        assert!(d.writes.is_empty());
        let (bad, code) = render_status(Err(DIRTY), false, true);
        assert_eq!(code, 1);
        assert!(bad.contains("\"state\":\"unknown\",\"package_sha256\":null"));
        assert!(!bad.contains("clean"));
        let (ok, code) = render_status(Ok(Media::Clean), false, true);
        assert_eq!(code, 0);
        assert!(ok.contains("\"tx_gate\":false,\"runtime\":\"NOT_PROVEN\""));
    }

    #[test]
    fn one_root_commit_and_exact_clean_restore() {
        let mut d = disk(true);
        assert!(tx(&mut d, true).unwrap().contains("files=3 started=false"));
        assert_eq!(
            d.writes,
            [DATA + 12 * SPC, BOOT + 1, BOOT + 1 + FAT_LEN, ROOT]
        );
        assert!(tx(&mut d, true).is_err());
        assert!(tx(&mut d, false).unwrap().contains("residue_zero=true"));
        assert!(d.blocks == disk(false).blocks);
    }

    #[test]
    fn verifier_layout_and_ledger_fail_before_write() {
        let mut d = disk(true);
        assert_eq!(
            transact(&mut d, SECTORS, true, INBOX, |_| Err("proof")),
            Err("proof")
        );
        for lba in [0, BOOT, ROOT, BOOT + 1 + FAT_LEN, DATA + 1, SECTORS - 1] {
            d.blocks[lba as usize][0] ^= 1;
            assert!(tx(&mut d, true).is_err());
            d.blocks[lba as usize][0] ^= 1;
        }
        assert!(d.writes.is_empty());
        tx(&mut d, true).unwrap();
        d.blocks[(DATA + 12 * SPC) as usize][15] ^= 1;
        assert_eq!(tx(&mut d, false), Err("install receipt mismatch"));
        assert_eq!(d.writes.len(), 4);
    }

    #[test]
    fn each_publish_failure_rolls_back_including_failed_sector() {
        let mut d = disk(true);
        for install in [true, false] {
            let before = d.blocks.clone();
            for fail in 1..=4 {
                d.writes.clear();
                d.fail = fail;
                assert!(tx(&mut d, install).is_err());
                assert!(d.blocks == before);
            }
            d.fail = 0;
            tx(&mut d, install).unwrap();
        }
    }

    #[test]
    fn scrub_fault_never_certifies_residue_zero() {
        let mut d = disk(true);
        tx(&mut d, true).unwrap();
        d.fail = d.writes.len() + 5;
        assert_eq!(tx(&mut d, false), Err("scrub failed; residue unknown"));
        assert_eq!(observe(&mut d, ""), Err(DIRTY));
    }
}
