"""Check the machine headers of the loader, kernel and Shell actually in an EFI disk."""

import re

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


def verify_variant(entries, variant):
    """Check the direct-boot ABI; never infer Shell mode from missing programs."""
    stamps = [(mode, body) for name, mode, body in entries if name == b"etc/berry-variant"]
    if variant == "full":
        if stamps:
            raise ValueError("full image: unexpected etc/berry-variant")
    elif variant == "shell":
        if (len(stamps) != 1 or stamps[0][0] & 0o170000 != 0o100000
                or stamps[0][1] != b"shell\n"):
            raise ValueError("Shell image: expected a unique regular etc/berry-variant with shell LF")
        desktop = {b"bin/berry-launcher", b"bin/guifbd", b"bin/gui-wmd", b"bin/gui-inputd"}
        for name, _, _ in entries:
            if name in desktop:
                raise ValueError(f"Shell image: unexpected desktop entry {name.decode()}")
    else:
        raise ValueError(f"unknown image variant: {variant}")


_BERRYVER_RE = re.compile(
    rb"([0-9a-f]{12})\|level ([1-9][0-9]*)\|v"
    rb"([0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9]+(?:[.-][A-Za-z0-9]+)*)?)"
)


def verify_build_identity(entries, expected_ident, expected_level, expected_version=None):
    """Verify the unique root ``.berryver`` stamp used by release identity mode.

    The normal architecture gate deliberately does not inspect version data.  The
    stricter release gate opts in here and therefore rejects a missing, duplicate,
    symlink, dirty/nogit, or otherwise malformed stamp before comparing its three
    fields with the banner/build-record expectations.
    """
    stamps = [(mode, body) for name, mode, body in entries if name == b".berryver"]
    if len(stamps) != 1:
        raise ValueError("build identity: expected exactly one .berryver stamp")
    mode, body = stamps[0]
    if mode & 0o170000 != 0o100000:
        raise ValueError("build identity: .berryver must be a unique regular file")
    match = _BERRYVER_RE.fullmatch(body)
    if match is None:
        raise ValueError("build identity: malformed .berryver stamp")
    ident, level_text, version = match.groups()
    ident = ident.decode("ascii")
    level = int(level_text)
    version = version.decode("ascii")
    if ident != expected_ident:
        raise ValueError(f"build identity: .berryver SHA12 {ident} != expected {expected_ident}")
    if level != expected_level:
        raise ValueError(f"build identity: .berryver level={level} != expected {expected_level}")
    if expected_version is not None and version != expected_version:
        raise ValueError(f"build identity: .berryver version={version} != build record {expected_version}")
    return ident, level, version


def verify_image_arch(image, arch, variant=None, *, expected_ident=None,
                      expected_level=None, expected_version=None):
    efi, coff, elf = ARCHITECTURES[arch]
    try:
        files = fat_files(image, (efi, "/KERNEL.ELF", "/INITRD.BIN"))
        efi_machine(files[efi], coff, efi)
        elf_machine(files["/KERNEL.ELF"], elf, "/KERNEL.ELF")
        entries = _cpio_entries_typed(files["/INITRD.BIN"])
        if variant is not None:
            verify_variant(entries, variant)
        shells = [(mode, body) for name, mode, body in entries if name == b"bin/bsh"]
    except (LedgerError, Reject) as exc:
        raise ValueError(f"{arch} image structure: {exc}") from exc
    if len(shells) != 1 or shells[0][0] & 0o170000 != 0o100000 or not shells[0][0] & 0o111:
        raise ValueError("/INITRD.BIN: expected exactly one regular executable bin/bsh")
    elf_machine(shells[0][1], elf, "/INITRD.BIN:bin/bsh")
    if expected_ident is not None:
        if expected_level is None:
            raise ValueError("build identity: expected platform level is required")
        verify_build_identity(entries, expected_ident, expected_level, expected_version)
