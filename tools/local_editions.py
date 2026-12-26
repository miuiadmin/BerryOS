#!/usr/bin/env python3
"""Name local editions using the public contract. No VM-specific guest builds."""
import argparse
import json
from pathlib import Path
import re
import runpy
import shutil
import tempfile
import tomllib

from image_arch import efi_machine, elf_machine, verify_image_arch
from imgledger import LedgerError, fat_files, unpartitioned_files
from mkapp import Reject, _cpio_entries_typed
from release_assets import EDITIONS, digest, public_names, regular

ROOT = Path(__file__).resolve().parents[1]
SOURCES = {
    'full': 'gpt/berryos.img', 'shell': 'gpt/berryos-shell.img',
    'preview': 'berryos-x86_64-shell-preview.img', 'diagnostic': 'berrydump-x86_64.img',
    'x86-headless': 'products/x86-headless/berryos-x86-headless.img',
}


def image_name(variant, version):
    names, _ = public_names(variant, version)
    return next(f for f in names.values() if f.endswith('.img'))


TOOLS = Path(__file__).resolve().parent


def verify_public_receipt(path, version, commit=None, bind_disk=True):
    # The x86 pure-Shell edition ships its boot evidence (the v16 serial dialogue
    # receipt and the console log) under public names next to the disk. When
    # either file sits beside `path`, both must be there and must verify against
    # the disk (when `bind_disk`) and against the release commit when one is
    # given. Local builds carry no such pair and return False.
    names, _ = public_names('x86-headless', version)
    receipt = path.parent / names['x86-headless-receipt.json']
    boot = path.parent / names['x86-headless-boot.log']
    if not receipt.exists() and not boot.exists():
        return False
    for proof in (receipt, boot):
        regular(proof)
    expected = commit or json.loads(receipt.read_text(encoding='utf-8'))['commit']
    with tempfile.TemporaryDirectory() as tmp:
        evidence = Path(tmp) / 'evidence'
        evidence.mkdir()
        shutil.copyfile(boot, evidence / 'console.log')
        shutil.copyfile(receipt, evidence / 'receipt.json')
        verify = runpy.run_path(str(TOOLS / 'smoke-x86-headless-product.py'))['verify']
        verify(evidence, expected, path if bind_disk else None)
    return True


def inspect(path, variant, version, commit=None):
    regular(path)
    if variant in ('full', 'shell'):
        verify_image_arch(path, 'aarch64', variant)
        files = fat_files(path, ('/EFI/BOOT/BOOTAA64.EFI', '/KERNEL.ELF', '/INITRD.BIN'))
        if version and (version.encode() not in files['/KERNEL.ELF'] or
                        b'|v' + version.encode() + b'\0' not in files['/INITRD.BIN']):
            raise ValueError(f'{path}: stale kernel or rootfs; rebuild both ARM64 editions')
        if variant == 'full':
            entries = {n for n, mode, _ in _cpio_entries_typed(files['/INITRD.BIN']) if mode & 0o111}
            if not {b'bin/berry-launcher', b'bin/guifbd', b'bin/gui-wmd'} <= entries:
                raise ValueError(f'{path}: missing desktop programs')
        return files
    efi = '/EFI/BOOT/BOOTX64.EFI'
    if variant == 'diagnostic':
        files = unpartitioned_files(path, (efi, '/VOLPROOF.TXT'))
        if files['/VOLPROOF.TXT'] != b'BerryOS x86 EFI volume v1\n':
            raise ValueError('wrong diagnostic volume')
    elif variant == 'preview':
        files = fat_files(path, (efi, '/KERNEL.ELF', '/ROOTFS.CPI'))
        elf_machine(files['/KERNEL.ELF'], 62, '/KERNEL.ELF')
        entries = {n: body for n, _, body in _cpio_entries_typed(files['/ROOTFS.CPI'])}
        elf_machine(entries.get(b'bin/mini', b''), 62, 'bin/mini')
        if version and entries.get(b'etc/version', b'').strip() != version.encode():
            raise ValueError('stale Core Preview version')
    elif variant == 'x86-headless':
        # Product disk: bsh plus the manifest commands, the manifest itself and
        # the version stamp travel inside ROOTFS.CPI (tools/verify-product-image.py
        # binds the on-disk bytes to the build sources at build time).
        files = fat_files(path, (efi, '/KERNEL.ELF', '/ROOTFS.CPI'))
        elf_machine(files['/KERNEL.ELF'], 62, '/KERNEL.ELF')
        entries = {n: (mode, body) for n, mode, body in _cpio_entries_typed(files['/ROOTFS.CPI'])}
        bsh = entries.get(b'bin/bsh')
        if bsh is None or bsh[0] & 0o170000 != 0o100000 or not bsh[0] & 0o111:
            raise ValueError(f'{path}: missing executable bin/bsh')
        manifest_text = entries.get(b'etc/x86-exec.manifest', (0, b''))[1].decode('ascii', 'replace')
        rows = [line.split() for line in manifest_text.splitlines() if line.strip()]
        # Row shape = tools/x86-exec-manifest.py: name, decimal length, four hex words.
        if not rows or any(len(r) != 6 or not r[1].isdigit() for r in rows) or any(
                b'bin/' + r[0].encode() not in entries for r in rows):
            raise ValueError(f'{path}: manifest rows do not match the archive')
        if version and b'|v' + version.encode() not in entries.get(b'.berryver', (0, b''))[1]:
            raise ValueError(f'{path}: stale x86 pure-Shell version')
        verify_public_receipt(path, version, commit)
    else:
        raise ValueError('unknown edition')
    efi_machine(files[efi], 0x8664, efi)
    return files


def stage_local(source, output, version):
    output.parent.mkdir(parents=True, exist_ok=True)
    if output.exists() or output.is_symlink():
        raise ValueError(f'{output} already exists; choose a fresh output directory')
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        dest = Path(tmp) / 'images'
        dest.mkdir()
        lines = []
        for variant, rel in SOURCES.items():
            src = regular(source / rel)
            dst = dest / image_name(variant, version)
            shutil.copyfile(src, dst)
            files = inspect(dst, variant, version)
            if variant == 'full':
                full = files
            if variant == 'shell' and (files['/INITRD.BIN'] == full['/INITRD.BIN'] or any(
                    files[n] != full[n] for n in ('/EFI/BOOT/BOOTAA64.EFI', '/KERNEL.ELF'))):
                raise ValueError('Desktop and Core must share EFI and kernel, not the rootfs')
            sha = digest(dst)
            if digest(src) != sha:
                raise ValueError('raw source changed while staging')
            lines.append(f'{sha}  {dst.name}\n')
        (dest / 'SHA256SUMS.txt').write_text(''.join(lines), encoding='ascii')
        dest.rename(output)
    print('Local builds, not GitHub release assets:', output)
    print(''.join(lines), end='')


def export_identity(path, version, commit=None):
    """Keep a downloaded version; never infer its version from our checkout."""
    regular(path)
    for variant, (_, edition, arch, _) in EDITIONS.items():
        match = re.fullmatch(r'berryos-(.+)-' + re.escape(edition + '-' + arch) + r'\.img', path.name)
        if match:
            requested = match[1]
            name = image_name(variant, requested)
            inspect(path, variant, requested, commit)
            return name[:-4], arch
        if path.resolve() == (ROOT / 'out' / SOURCES[variant]).resolve():
            inspect(path, variant, version)
            return image_name(variant, version)[:-4], arch
    # User-supplied names and legacy disks retain their own basename. Do not
    # guess a guest ISA for VM templates or attach a guessed release number.
    return path.stem, 'unknown'


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--output', type=Path)
    mode.add_argument('--identify', type=Path)
    parser.add_argument('--commit', help='release commit the shipped boot receipt must bind to')
    args = parser.parse_args()
    version = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['package']['version']
    try:
        if args.identify:
            name, arch = export_identity(args.identify, version, args.commit)
            if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]*', name):
                raise ValueError('invalid image filename')
            print(name, arch)
        else:
            stage_local(ROOT / 'out', args.output, version)
    except (OSError, ValueError, LedgerError, Reject) as exc:
        parser.exit(1, f'edition images: {exc}\n')
