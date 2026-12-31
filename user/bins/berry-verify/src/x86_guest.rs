//! x86-headless desktop-layer verifier.
//!
//! The key is pinned at build time in both the shell and the verifier. The
//! mutable FAT16 volume supplies only the package, manifest and signature,
//! never its own authority. Verify before streaming the six CPIO members.

use berry_crypto::sha256::Sha256;
use berry_fatfs::{dir_find, fat16_entry, name_to_fat11, parse_bpb, DirKind, FatBits, FatEntry, Bpb, SECTOR};
use berry_loader::{cpio_step, StepOutcome, CPIO_MODE_REG, CPIO_MODE_TYPE_MASK};
use berry_sys::{x86_blk_info, x86_blk_rw};

const PREFIX: &[u8] = b"desktop-env:signed:verified:assets=6\n";
const DOMAIN: &[u8] = b"BerryOS/x86-headless/desktop-env/manifest/v1\0";
const ASSETS: [&str; 6] = [
    "bin/guifbd",
    "bin/gui-wmd",
    "bin/gui-inputd",
    "bin/berry-launcher",
    "font/BerrySansSC-Regular.otf",
    "symbols/BerrySymbols-Regular.bin",
];
const PROOF_NAME: &str = "DESKTOP.SIG";
const MANIFEST_NAME: &str = "DESKMAN.JSN";
// The inbox and published files have identical contents and verification
// rules. No fallback from a missing inbox sidecar to an installed one.
pub const INBOX: [&str; 3] = ["BMAN.JSN", "BUNDLE.BAP", "BUNDLE.SIG"];
const SCAN_SECTORS: u64 = 64;
const MAX_MANIFEST: usize = 8192;

#[derive(Debug, Clone, Copy)]
enum VerifyError {
    NoDisk,
    Fat,
    Io,
    NotFound,
    Corrupt,
    Proof,
    Signature,
    Manifest,
    Package,
    Hash,
}

impl VerifyError {
    fn text(self) -> &'static str {
        match self {
            Self::NoDisk => "no data disk",
            Self::Fat => "FAT16 volume not found",
            Self::Io => "data disk read failed",
            Self::NotFound => "layer file not found",
            Self::Corrupt => "FAT16 volume corrupt",
            Self::Proof => "desktop layer proof rejected",
            Self::Signature => "desktop layer signature rejected",
            Self::Manifest => "desktop layer manifest rejected",
            Self::Package => "desktop layer CPIO rejected",
            Self::Hash => "desktop layer package SHA-256 differs from manifest",
        }
    }
}

struct GuestIo;

impl GuestIo {
    fn read(lba: u64, out: &mut [u8; SECTOR]) -> Result<(), VerifyError> {
        (x86_blk_rw(lba, out, 0) == 0).then_some(()).ok_or(VerifyError::Io)
    }
}

#[derive(Clone, Copy)]
struct FatFile {
    first_cluster: u32,
    size: u32,
}

struct Volume {
    sectors: u64,
    base: u64,
    bpb: Bpb,
    fat: Vec<u8>,
    root: Vec<u8>,
}

impl Volume {
    fn open() -> Result<Self, VerifyError> {
        let mut sectors = 0u64;
        let status = x86_blk_info(&mut sectors);
        if status != 0 || sectors == 0 {
            return Err(VerifyError::NoDisk);
        }
        for base in 0..sectors.min(SCAN_SECTORS) {
            let mut boot = [0u8; SECTOR];
            if GuestIo::read(base, &mut boot).is_err() {
                continue;
            }
            let Some(bpb) = parse_bpb(&boot) else { continue };
            if bpb.bps as usize != SECTOR
                || !matches!(bpb.fat_bits, FatBits::Fat16)
                || bpb.hidden as u64 != base
                || base.checked_add(bpb.total as u64).is_none_or(|end| end > sectors)
            {
                continue;
            }
            let fat_len = (bpb.fat_sz as usize)
                .checked_mul(SECTOR)
                .ok_or(VerifyError::Corrupt)?;
            let root_len = (bpb.root_secs as usize)
                .checked_mul(SECTOR)
                .ok_or(VerifyError::Corrupt)?;
            let mut fat = vec![0u8; fat_len];
            for i in 0..bpb.fat_sz as u64 {
                let mut sec = [0u8; SECTOR];
                GuestIo::read(base + bpb.fat_sector as u64 + i, &mut sec)?;
                fat[i as usize * SECTOR..(i as usize + 1) * SECTOR].copy_from_slice(&sec);
            }
            let mut root = vec![0u8; root_len];
            for i in 0..bpb.root_secs as u64 {
                let mut sec = [0u8; SECTOR];
                GuestIo::read(base + bpb.root_sector as u64 + i, &mut sec)?;
                root[i as usize * SECTOR..(i as usize + 1) * SECTOR].copy_from_slice(&sec);
            }
            if fat.len() < 4 || u16::from_le_bytes([fat[0], fat[1]]) & 0xff00 == 0
                || u16::from_le_bytes([fat[2], fat[3]]) != 0xffff
            {
                return Err(VerifyError::Corrupt);
            }
            return Ok(Self { sectors, base, bpb, fat, root });
        }
        Err(VerifyError::Fat)
    }

    fn file(&self, name: &str) -> Result<FatFile, VerifyError> {
        let n11 = name_to_fat11(name.as_bytes()).ok_or(VerifyError::NotFound)?;
        match dir_find(&self.root, &n11) {
            Some((_, DirKind::File(f))) => Ok(FatFile { first_cluster: f.first_clus, size: f.size }),
            _ => Err(VerifyError::NotFound),
        }
    }

    fn cluster_lba(&self, cluster: u32, sector: u64) -> Result<u64, VerifyError> {
        if cluster < 2 || cluster >= 2 + self.bpb.cluster_count as u32 {
            return Err(VerifyError::Corrupt);
        }
        self.base
            .checked_add(self.bpb.data_sector as u64)
            .and_then(|v| v.checked_add((cluster as u64 - 2) * self.bpb.spc as u64))
            .and_then(|v| v.checked_add(sector))
            .filter(|&lba| lba < self.sectors)
            .ok_or(VerifyError::Corrupt)
    }

    fn read_at(&self, file: FatFile, offset: u64, dst: &mut [u8]) -> Result<(), VerifyError> {
        let end = offset.checked_add(dst.len() as u64).ok_or(VerifyError::Corrupt)?;
        if end > file.size as u64 {
            return Err(VerifyError::Io);
        }
        if dst.is_empty() {
            return Ok(());
        }
        let cluster_bytes = self.bpb.spc as u64 * SECTOR as u64;
        if cluster_bytes == 0 || file.first_cluster < 2 {
            return Err(VerifyError::Corrupt);
        }
        let mut cluster = file.first_cluster;
        let mut cluster_index = offset / cluster_bytes;
        while cluster_index > 0 {
            cluster = match fat16_entry(&self.fat, cluster) {
                Some(FatEntry::Next(next)) => next,
                _ => return Err(VerifyError::Corrupt),
            };
            cluster_index -= 1;
        }
        let mut at = 0usize;
        let mut in_cluster = offset % cluster_bytes;
        while at < dst.len() {
            let sector_in_cluster = in_cluster / SECTOR as u64;
            let in_sector = (in_cluster % SECTOR as u64) as usize;
            let mut sec = [0u8; SECTOR];
            GuestIo::read(self.cluster_lba(cluster, sector_in_cluster)?, &mut sec)?;
            let take = (SECTOR - in_sector).min(dst.len() - at);
            dst[at..at + take].copy_from_slice(&sec[in_sector..in_sector + take]);
            at += take;
            in_cluster += take as u64;
            if in_cluster == cluster_bytes && at < dst.len() {
                cluster = match fat16_entry(&self.fat, cluster) {
                    Some(FatEntry::Next(next)) => next,
                    _ => return Err(VerifyError::Corrupt),
                };
                in_cluster = 0;
            }
        }
        Ok(())
    }

    fn read_small(&self, file: FatFile) -> Result<Vec<u8>, VerifyError> {
        if file.size as usize > MAX_MANIFEST {
            return Err(VerifyError::Manifest);
        }
        let mut out = vec![0u8; file.size as usize];
        self.read_at(file, 0, &mut out)?;
        Ok(out)
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct ManifestSpec {
    package_sha256: [u8; 32],
    asset_sha256: [[u8; 32]; ASSETS.len()],
    asset_size: [u64; ASSETS.len()],
}

fn hex32_at(data: &[u8], start: usize) -> Option<[u8; 32]> {
    if data.get(start + 64) != Some(&b'"') {
        return None;
    }
    decode32(data.get(start..start + 64)?)
}

fn decode32(hex: &[u8]) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = (hex_nibble(hex[i * 2])? << 4) | hex_nibble(hex[i * 2 + 1])?;
    }
    Some(out)
}

fn manifest_spec(manifest: &[u8]) -> Option<ManifestSpec> {
    // Consume the exact 4.14 render_manifest output in order, not substrings
    // of JSON that could contain duplicate keys, extra assets or junk.
    let mut rest = manifest.strip_prefix(b"{\"asset_count\":6,\"assets\":[")?;
    let mut asset_sha256 = [[0u8; 32]; ASSETS.len()];
    let mut asset_size = [0u64; ASSETS.len()];
    for (index, name) in ASSETS.iter().enumerate() {
        if index != 0 { rest = rest.strip_prefix(b",")?; }
        let key = format!("{{\"path\":\"{name}\",\"sha256\":\"");
        rest = rest.strip_prefix(key.as_bytes())?;
        asset_sha256[index] = hex32_at(rest, 0)?;
        rest = rest.get(64..)?.strip_prefix(b"\",\"size\":")?;
        let end = rest.iter().position(|&b| b == b'}')?;
        if rest.starts_with(b"0") || !rest[..end].iter().all(u8::is_ascii_digit) { return None; }
        asset_size[index] = core::str::from_utf8(&rest[..end]).ok()?.parse().ok()?;
        rest = &rest[end + 1..];
    }
    rest = rest.strip_prefix(b"],\"package_id\":\"desktop-env\",\"package_sha256\":\"")?;
    let package_sha256 = hex32_at(rest, 0)?;
    if rest.get(64..)? != b"\",\"schema\":\"berry.x86-desktop-layer.manifest.v1\"}\n" { return None; }
    Some(ManifestSpec { package_sha256, asset_sha256, asset_size })
}

fn verify_package(volume: &Volume, package: FatFile, proof: FatFile, manifest: FatFile) -> Result<[u8; 32], VerifyError> {
    let mut proof_bytes = [0u8; PREFIX.len() + 64];
    if proof.size as usize != proof_bytes.len() {
        return Err(VerifyError::Proof);
    }
    volume.read_at(proof, 0, &mut proof_bytes)?;
    let sig: &[u8; 64] = proof_bytes.strip_prefix(PREFIX).ok_or(VerifyError::Proof)?
        .try_into().map_err(|_| VerifyError::Proof)?;
    let pk = option_env!("BERRY_X86_LAYER_VERIFY_PK")
        .and_then(|hex| decode32(hex.as_bytes())).ok_or(VerifyError::Signature)?;
    let manifest_bytes = volume.read_small(manifest)?;
    let mut message = Vec::with_capacity(DOMAIN.len() + manifest_bytes.len());
    message.extend_from_slice(DOMAIN);
    message.extend_from_slice(&manifest_bytes);
    if !berry_crypto::ed25519::verify(&pk, sig, &message) {
        return Err(VerifyError::Signature);
    }
    let manifest = manifest_spec(&manifest_bytes).ok_or(VerifyError::Manifest)?;
    let mut sha = Sha256::new();
    let mut chunk = [0u8; 1024];
    let mut pos = 0u64;
    while pos < package.size as u64 {
        let take = (package.size as u64 - pos).min(chunk.len() as u64) as usize;
        volume.read_at(package, pos, &mut chunk[..take])?;
        sha.update(&chunk[..take]);
        pos += take as u64;
    }
    let got = sha.finalize();
    if got != manifest.package_sha256 {
        return Err(VerifyError::Hash);
    }

    let mut header = [0u8; 4096];
    let mut offset = 0u64;
    let mut asset = 0usize;
    loop {
        let remain = package.size as u64 - offset;
        if remain == 0 {
            return Err(VerifyError::Package);
        }
        let take = remain.min(header.len() as u64) as usize;
        volume.read_at(package, offset, &mut header[..take])?;
        match cpio_step(&header[..take], offset, package.size as u64).map_err(|_| VerifyError::Package)? {
            StepOutcome::End => break,
            StepOutcome::Entry(entry) => {
                if asset >= ASSETS.len()
                    || entry.name != ASSETS[asset]
                    || entry.mode & CPIO_MODE_TYPE_MASK != CPIO_MODE_REG
                    || entry.data_len == 0
                    || entry.data_len != manifest.asset_size[asset]
                {
                    return Err(VerifyError::Package);
                }
                let mut asset_sha = Sha256::new();
                let mut asset_pos = 0u64;
                while asset_pos < entry.data_len {
                    let take = (entry.data_len - asset_pos).min(chunk.len() as u64) as usize;
                    volume.read_at(package, entry.data_off + asset_pos, &mut chunk[..take])?;
                    asset_sha.update(&chunk[..take]);
                    asset_pos += take as u64;
                }
                if asset_sha.finalize() != manifest.asset_sha256[asset] {
                    return Err(VerifyError::Hash);
                }
                asset += 1;
                offset = entry.next_off;
            }
        }
    }
    if asset != ASSETS.len() {
        return Err(VerifyError::Package);
    }
    Ok(got)
}

fn hex32(digest: [u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}

pub fn verified_digest(package_name: &str) -> Result<String, &'static str> {
    if package_name.is_empty() {
        return Err("usage: berry-verify <DESKTOP.BAP>");
    }
    let package_name = package_name.rsplit('/').next().unwrap_or(package_name).to_ascii_uppercase();
    let result = (|| {
        let volume = Volume::open()?;
        let package = volume.file(&package_name)?;
        let staged = package_name == INBOX[1];
        let proof = volume.file(if staged { INBOX[2] } else { PROOF_NAME })?;
        let manifest = volume.file(if staged { INBOX[0] } else { MANIFEST_NAME })?;
        if package.size as u64 > volume.bpb.cluster_count as u64 * volume.bpb.spc as u64 * SECTOR as u64 {
            return Err(VerifyError::Corrupt);
        }
        verify_package(&volume, package, proof, manifest)
    })();
    result.map(hex32).map_err(VerifyError::text)
}

pub fn verify_layer(package_name: &str) -> Result<String, &'static str> {
    let digest = verified_digest(package_name)?;
    Ok(format!("berry-verify: desktop layer PASS id=desktop-env assets=6 sha256={digest}\n"))
}

pub fn main() -> ! {
    let mut args = std::env::args().skip(1);
    let package_name = args.next().unwrap_or_default();
    if package_name.is_empty() || args.next().is_some() {
        berry_libc::io::console_write(b"berry-verify: usage: berry-verify <DESKTOP.BAP>\n");
        berry_libc::io::exit(2)
    }
    match verify_layer(&package_name) {
        Ok(line) => {
            berry_libc::io::console_write(line.as_bytes());
            berry_libc::io::exit(0)
        }
        Err(reason) => {
            let mut line = String::from("berry-verify: desktop layer REJECTED reason=");
            line.push_str(reason);
            line.push('\n');
            berry_libc::io::console_write(line.as_bytes());
            berry_libc::io::exit(1)
        }
    }
}
