//! Cross-check the real CLI and the independent Python disk reader. A matching
//! manifest alone must not accept a truncated disk, damaged backup, or broken FAT.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn gpt_invalid_sizes_fail_before_allocation() {
    for mib in [0, 1, 2, 32, usize::MAX] {
        assert!(mkimage::build_gpt_image(&[], mib).is_err());
    }
}

#[test]
fn cli_gpt_and_independent_ledger() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("berry-gpt-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let guard = Temp(dir);
    let dir = &guard.0;
    let img = dir.join("arm64-shell.img");
    let ledger = dir.join("boot.txt");
    let file = dir.join("piece");
    let root = dir.join("root");
    fs::write(&file, b"EFI test payload\n").unwrap();
    fs::write(&root, vec![0x5a; 32 * 1024 * 1024]).unwrap();
    let emit = || {
        let run = Command::new(env!("CARGO_BIN_EXE_mkimage"))
            .current_dir(&repo)
            .arg(&img)
            .args(["--gpt", "--size-mib", "40", "--manifest-name", "boot.txt"])
            .arg("--efi")
            .arg(&file)
            .arg("--hello")
            .arg(&file)
            .arg("--kernel")
            .arg(&file)
            .arg("--initrd")
            .arg(&root)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        fs::read(&img).unwrap()
    };
    let mut bytes = emit();
    // Verify the full byte stream, not just a hash printed by the builder.
    assert!(emit() == bytes);
    assert_eq!(bytes.len(), 57 * 1024 * 1024);
    let last = bytes.len() - 512;
    assert_eq!(bytes[450], 0xee);
    assert_eq!(&bytes[512..520], b"EFI PART");
    assert_eq!(&bytes[last..last + 8], b"EFI PART");
    assert_eq!(&bytes[1024..1024 + 16384], &bytes[last - 16384..last]);
    assert!(bytes[40 << 20..56 << 20].iter().all(|&b| b == 0));
    let check = |valid: bool, offset: usize| {
        let run = Command::new("python3")
            .current_dir(&repo)
            .args(["tools/imgledger.py", "verify"])
            .arg(&img)
            .arg(&ledger)
            .output()
            .unwrap();
        assert_eq!(
            run.status.code(),
            Some(if valid { 0 } else { 1 }),
            "offset={offset}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        if !valid {
            assert!(String::from_utf8_lossy(&run.stderr).contains("imgledger:"));
        }
    };
    check(true, 0);
    let esp = 1 << 20;
    let fat = esp + 32 * 512;
    let fat_len = u32::from_le_bytes(bytes[esp + 36..esp + 40].try_into().unwrap()) as usize * 512;
    for offset in [
        450,
        512 + 16,
        1024 + 32,
        last - 16384,
        last + 16,
        esp + 6 * 512,
        esp + 7 * 512,
        fat + fat_len + 8,
        fat + 2 * fat_len + 32 + 20,
    ] {
        bytes[offset] ^= 1;
        fs::write(&img, &bytes).unwrap();
        check(false, offset);
        bytes[offset] ^= 1;
    }
    fs::write(&img, &bytes[..last]).unwrap();
    check(false, last);
}
