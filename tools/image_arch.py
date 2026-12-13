"""Check the machine headers of the loader, kernel and Shell actually in an EFI disk."""

from imgledger import LedgerError, fat_files
from mkapp import Reject, _cpio_entries_typed

# label -> (UEFI removable-media path, COFF Machine, ELF e_machine)
ARCHITECTURES = {
    "aarch64": ("/EFI/BOOT/BOOTAA64.EFI", 0xAA64, 183),
    "x86_64": ("/EFI/BOOT/BOOTX64.EFI", 0x8664, 62),
}


def elf_machine(data, machine, name):
    if (len(data) < 64 or data[:7] != b"\x7fELF\x02\x01\x01"
            or int.from_bytes(data[18:20], "little") != machine):
        raise ValueError(f"{name}: expected little-endian ELF64 machine {machine}")


def efi_machine(data, machine, name):
    if len(data) < 64 or data[:2] != b"MZ":
        raise ValueError(f"{name}: missing PE DOS header")
    offset = int.from_bytes(data[60:64], "little")
    if offset < 64 or offset + 24 + 70 > len(data) or data[offset:offset+4] != b"PE\0\0":
        raise ValueError(f"{name}: missing or truncated PE header")
    if int.from_bytes(data[offset+4:offset+6], "little") != machine:
        raise ValueError(f"{name}: expected COFF machine 0x{machine:04x}")
    size = int.from_bytes(data[offset+20:offset+22], "little")
    optional = offset + 24
    if (size < 70 or optional + size > len(data) or data[optional:optional+2] != b"\x0b\x02"
            or int.from_bytes(data[optional+68:optional+70], "little") != 10):
        raise ValueError(f"{name}: expected a PE32+ EFI application")


def verify_image_arch(image, arch):
    efi, coff, elf = ARCHITECTURES[arch]
    try:
        files = fat_files(image, (efi, "/KERNEL.ELF", "/INITRD.BIN"))
        efi_machine(files[efi], coff, efi)
        elf_machine(files["/KERNEL.ELF"], elf, "/KERNEL.ELF")
        shells = [(mode, body) for name, mode, body in _cpio_entries_typed(files["/INITRD.BIN"])
                  if name == b"bin/bsh"]
    except (LedgerError, Reject) as exc:
        raise ValueError(f"{arch} image structure: {exc}") from exc
    if len(shells) != 1 or shells[0][0] & 0o170000 != 0o100000 or not shells[0][0] & 0o111:
        raise ValueError("/INITRD.BIN: expected exactly one regular executable bin/bsh")
    elf_machine(shells[0][1], elf, "/INITRD.BIN:bin/bsh")
