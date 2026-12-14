#!/usr/bin/env python3
"""Persistent ARM64 Desktop profiles for QEMU virt. Never format an existing file."""
import argparse
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from core_data import create, firmware, validate, sha
from local_editions import inspect
from imgledger import LedgerError
from mkapp import Reject

TOOLS = Path(__file__).resolve().parent


def command(image, data, code, tmp, *, capture=None):
    inspect(image, 'full', None)
    validate(data, desktop=True)
    if data.samefile(image) or data.samefile(code):
        raise ValueError('data volume must be independent')
    variables = tmp / 'vars.fd'
    subprocess.run([sys.executable, TOOLS / 'mkvars.py', variables], check=True)

    def esc(p):
        return str(p.resolve(strict=True)).replace(',', ',,')

    args = ['qemu-system-aarch64', '-machine', 'virt', '-accel', 'tcg', '-cpu', 'cortex-a72',
            '-m', '256M', '-nic', 'none', '-monitor', 'none', '-no-reboot',
            '-drive', f'if=pflash,format=raw,unit=0,readonly=on,file={esc(code)}',
            '-drive', f'if=pflash,format=raw,unit=1,file={esc(variables)}',
            '-drive', f'if=none,id=os,format=raw,snapshot=on,file={esc(image)}',
            '-device', 'qemu-xhci', '-device', 'usb-storage,drive=os,bootindex=1',
            '-global', 'virtio-mmio.force-legacy=false',
            '-drive', f'if=none,id=profile,format=raw,cache=directsync,file={esc(data)}',
            '-device', 'virtio-blk-device,drive=profile', '-device', 'virtio-tablet-device',
            '-device', 'virtio-keyboard-device', '-device', 'virtio-gpu-device', '-device', 'ramfb']
    for k, v in [('display', '800x600@60'), ('noktest', '1'), ('demo-face', 'off'), ('rtc', int(time.time()))]:
        args.extend(['-fw_cfg', f'name=opt/berry/{k},string={v}'])
    if capture is None:
        args.extend(['-serial', 'none'])
    else:
        args.extend(['-display', 'none', '-serial', 'file:' + str(capture),
                     '-qmp', 'unix:' + str(tmp / 'qmp').replace(',', ',,') + ',server=on,wait=off'])
    return args


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='op', required=True)
    for op in ('create', 'check', 'run'):
        mode = sub.add_parser(op)
        if op == 'create':
            mode.add_argument('--size-mib', type=int, default=16)
        if op == 'run':
            mode.add_argument('image', type=Path)
            mode.add_argument('--code', type=Path)
        mode.add_argument('data', type=Path)
    args = parser.parse_args()
    try:
        if args.op == 'create':
            create(args.data, desktop=True, mib=args.size_mib)
        size = validate(args.data, desktop=True)
        print(f'Desktop profile · {size} MiB FAT16 ·', args.data, flush=True)
        if args.op == 'run':
            before = sha(args.image)
            with tempfile.TemporaryDirectory() as tmp:
                cmd = command(args.image, args.data, firmware(args.code), Path(tmp))
                subprocess.run(cmd, check=True)
            if sha(args.image) != before:
                raise ValueError('boot image changed')
            validate(args.data, desktop=True)
    except (OSError, ValueError, LedgerError, Reject, subprocess.CalledProcessError) as exc:
        parser.exit(1, f'desktop-data: {exc}\n')


if __name__ == '__main__':
    main()
