//! Build the x86_64 mini-shell preview with the same GPT/FAT32 writer as ARM64.
//! The experimental EFI handoff loader requires ROOTFS.CPI instead of INITRD.BIN.
use std::{env, fs, io};

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [efi, kernel, rootfs, output] = args.as_slice() else {
        return Err(io::Error::other("expected EFI KERNEL ROOTFS OUTPUT"));
    };
    let entries = [
        (b"/EFI/BOOT/BOOTX64.EFI".to_vec(), fs::read(efi)?),
        (b"/KERNEL.ELF".to_vec(), fs::read(kernel)?),
        (b"/ROOTFS.CPI".to_vec(), fs::read(rootfs)?),
    ];
    let (raw, _) = mkimage::build_gpt_image(&entries, 40)
        .map_err(|err| io::Error::other(err.to_string()))?;
    fs::write(output, raw)
}
