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
from mkfat import build_volume_puts

HERE = Path(__file__).resolve().parent
START = 2048
SECTORS = 32768
OFFSET = START * 512
SIZE = OFFSET + SECTORS * 512
LABEL = b'BERRYDATA  '


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def empty_volume(*, desktop=False):
    # Keep the boot disk completely separate. A real MBR also tells vblk not
    # to perform its legacy write/read self-test in the reserved sectors.
    vol, geo = build_volume_puts([], SECTORS, fat16=True, hidden=START)
    root = (1 + 2 * geo['fat_sz']) * 512
    # Only resize the root of a newly created empty volume; no data to move.
    if geo['next_clus'] != 2 or geo['fat_sz'] != 32 or geo['spc'] != 4:
        raise ValueError('unexpected mkfat geometry')
    struct.pack_into('<H', vol, 17, 512)
    vol[43:54] = vol[root:root+11] = LABEL
    vol[21] = 0xf8
    for sector in (1, 1 + geo['fat_sz']):
        vol[sector * 512] = 0xf8
    mbr = bytearray(OFFSET)
    mbr[:16] = b'BerryOS Desk v1!' if desktop else b'BerryOS Core v1!'
    mbr[450] = 0x06
    struct.pack_into('<II', mbr, 454, START, SECTORS)
    mbr[510:512] = b'\x55\xaa'
    return mbr + vol


def create(path, *, desktop=False):
    raw = empty_volume(desktop=desktop)
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        staged = Path(tmp) / 'new.raw'
        with staged.open('xb') as f:
            f.write(raw)
            f.flush()
            os.fsync(f.fileno())
        os.link(staged, path)  # exclusive publication, never replace an existing disk


def validate(data, *, desktop=False):
    if data.is_symlink() or not data.is_file() or data.stat().st_size != SIZE:
        raise ValueError('expected a dedicated 17 MiB data disk; run create once')
    with data.open('rb') as f:
        if f.read(OFFSET + 512) != empty_volume(desktop=desktop)[:OFFSET + 512]:
            raise ValueError('wrong data disk header or partition layout')
        first, second = f.read(32 * 512), f.read(32 * 512)
        if first != second or first[:4] != b'\xf8\xff\xff\xff' or f.read(11) != LABEL:
            raise ValueError('FAT copies or label disagree; keep the disk for recovery')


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
        if mode == 'run':
            sub.add_argument('image', type=Path)
            sub.add_argument('--code', type=Path)
        sub.add_argument('data', type=Path)
    args = parser.parse_args()
    try:
        if args.mode == 'create':
            create(args.data)
        validate(args.data)
        print('Core Data · 16 MiB FAT16 ·', args.data, flush=True)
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
