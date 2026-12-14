#!/usr/bin/env python3
"""Create or attach an independent persistent FAT16 volume to BerryOS Core on QEMU virt."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

from image_arch import verify_image_arch
from mkfat import VOLUME_ID, dir_entry

HERE = Path(__file__).resolve().parent
START = 2048
SECTORS = 32768
OFFSET = START * 512
SIZE = OFFSET + SECTORS * 512
LABEL = b'BERRYDATA  '


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def geometry(mib):
    if type(mib) is not int or not 16 <= mib <= 2047:
        raise ValueError('data partition must be an integer from 16 to 2047 MiB')
    sectors = mib * 2048
    spc = 4
    while sectors > spc * 65536:
        spc *= 2
    fat = (sectors + spc * 256 - 1) // (spc * 256)
    clusters = (sectors - 33 - 2 * fat) // spc
    if not (4085 <= clusters <= 65524 and clusters + 2 <= fat * 256 and fat <= 256):
        raise ValueError('inconsistent FAT16 geometry')
    return sectors, spc, fat


def header(mib, desktop):
    sectors, spc, fat = geometry(mib)
    data = bytearray(OFFSET + 512)
    data[:16] = b'BerryOS Desk v1!' if desktop else b'BerryOS Core v1!'
    data[450] = 0x06
    struct.pack_into('<II', data, 454, START, sectors)
    data[510:512] = b'\x55\xaa'
    boot = memoryview(data)[OFFSET:]
    boot[:11] = b'\xeb\x3c\x90BERRYOS '
    struct.pack_into('<HBHBHHBHHHII', boot, 11, 512, spc, 1, 2, 512,
                     sectors if sectors < 65536 else 0, 0xf8, fat, 63, 255, START,
                     sectors if sectors >= 65536 else 0)
    boot[38] = 0x29
    struct.pack_into('<I', boot, 39, VOLUME_ID)
    boot[43:54] = LABEL
    boot[54:62] = b'FAT16   '
    boot[510:] = b'\x55\xaa'
    return data


def create(path, *, desktop=False, mib=16):
    sectors, _, fat = geometry(mib)
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        staged = Path(tmp) / 'new.raw'
        with staged.open('xb') as f:
            f.write(header(mib, desktop))
            for i in (0, 1):
                f.seek(OFFSET + (1 + i * fat) * 512)
                f.write(b'\xf8\xff\xff\xff')
            f.seek(OFFSET + (1 + 2 * fat) * 512)
            f.write(dir_entry(LABEL, 0x08, 0, 0))
            f.truncate(OFFSET + sectors * 512)
            f.flush()
            os.fsync(f.fileno())
        validate(staged, desktop=desktop)
        os.link(staged, path)  # exclusive publication, never replace an existing disk


def validate(data, *, desktop=False):
    if data.is_symlink() or not data.is_file():
        raise ValueError('expected a dedicated data disk; run create once')
    with data.open('rb') as f:
        mib, remainder = divmod(os.fstat(f.fileno()).st_size - OFFSET, 1024**2)
        _, _, fat = geometry(mib)
        if remainder or f.read(OFFSET + 512) != header(mib, desktop):
            raise ValueError('wrong data disk header or partition layout')
        first, second = f.read(fat * 512), f.read(fat * 512)
        if first != second or first[:4] != b'\xf8\xff\xff\xff' or f.read(11) != LABEL:
            raise ValueError('FAT copies or label disagree; keep the disk for recovery')
    return mib


def firmware(path):
    options = [path] if path else []
    if not path:
        exe = shutil.which('qemu-system-aarch64')
        if exe:
            options.append(Path(exe).resolve().parents[1] / 'share/qemu/edk2-aarch64-code.fd')
        options.extend(Path(p) for p in ('/opt/homebrew/share/qemu/edk2-aarch64-code.fd',
                       '/usr/local/share/qemu/edk2-aarch64-code.fd', '/usr/share/AAVMF/AAVMF_CODE.fd',
                       '/usr/share/qemu/edk2-aarch64-code.fd'))
    for p in options:
        if p.is_file():
            return p.resolve()
    raise ValueError('supply --code with the AAVMF ARM64 firmware path')


def command(image, data, code, variables, interactive=False):
    verify_image_arch(image, 'aarch64', 'shell')
    if data is not None:
        validate(data)
        if data.samefile(image) or data.samefile(code):
            raise ValueError('data disk must be independent')
    def escaped(p):
        return str(p.resolve(strict=True)).replace(',', ',,')
    subprocess.run([sys.executable, HERE / 'mkvars.py', variables], check=True)
    args = ['qemu-system-aarch64', '-machine', 'virt', '-cpu', 'cortex-a72', '-m', '256M',
            '-display', 'none', '-nic', 'none', '-no-reboot', '-monitor', 'none',
            '-serial', 'mon:stdio' if interactive else 'stdio',
            '-drive', f'if=pflash,unit=0,format=raw,readonly=on,file={escaped(code)}',
            '-drive', f'if=pflash,unit=1,format=raw,file={escaped(variables)}',
            '-drive', f'if=none,file={escaped(image)},format=raw,id=os,snapshot=on',
            '-device', 'qemu-xhci', '-device', 'usb-storage,drive=os,bootindex=1']
    if data is not None:
        args += ['-global', 'virtio-mmio.force-legacy=false',
                 '-drive', f'if=none,format=raw,id=data,cache=directsync,file={escaped(data)}',
                 '-device', 'virtio-blk-device,drive=data']
    return args


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest='mode', required=True)
    for mode in ('create', 'check', 'run'):
        sub = modes.add_parser(mode)
        if mode == 'create':
            sub.add_argument('--size-mib', type=int, default=16)
        if mode == 'run':
            sub.add_argument('image', type=Path)
            sub.add_argument('--code', type=Path)
        sub.add_argument('data', type=Path)
    args = parser.parse_args()
    try:
        if args.mode == 'create':
            create(args.data, mib=args.size_mib)
        size = validate(args.data)
        print(f'Core Data · {size} MiB FAT16 ·', args.data, flush=True)
        if args.mode == 'run':
            print('Use uppercase 8.3 names such as NOTE.TXT. Wait for the guest prompt before Ctrl+A then x.', flush=True)
            with tempfile.TemporaryDirectory() as tmp:
                cmd = command(args.image, args.data, firmware(args.code), Path(tmp) / 'vars.fd', True)
                subprocess.run(cmd, check=True)
            validate(args.data)
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        parser.exit(1, f'core-data: {exc}\n')


if __name__ == '__main__':
    main()
