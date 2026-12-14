#!/usr/bin/env python3
"""Opt-in ARM64 VirtualBox window witness; no serial, guest agent or network.

Requires Oracle VirtualBox 7.2 on an ARM64 host and qemu-img. Provide a fresh
output directory. Inspect the screenshots; different PNG bytes alone are not a
pass. An isolated VBOX_USER_HOME is required to avoid touching existing VMs.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import time
import uuid


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def witness(args):
    image = args.image.resolve(strict=True)
    if not image.is_file() or image.stat().st_size != (81 if args.shell else 113) * 1024**2:
        raise ValueError('wrong raw ARM64 size or variant')
    root = args.output.resolve()
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    env = dict(os.environ, VBOX_USER_HOME=str(root / 'state'))
    (root / 'state').mkdir(mode=0o700)
    ident = str(uuid.uuid4())
    name = 'berry-' + ident
    disk = root / 'copy.vdi'
    sha = digest(image)
    token = 'window-' + secrets.token_hex(4)

    def run(*cmd):
        return subprocess.check_output(list(map(str, cmd)), env=env, timeout=90, text=True).strip()

    def vm(op, *rest):
        return run(args.vbox, op, ident, *rest)

    def snap(label):
        vm('controlvm', 'screenshotpng', root / (label + '.png'))

    def compare():
        run('qemu-img', 'compare', '-f', 'raw', '-F', 'vdi', image, disk)

    def state():
        data = vm('showvminfo', '--machinereadable')
        if str(root / name) not in data:
            raise ValueError('unexpected VM path')
        return re.search(r'^VMState="([^"]+)"', data, re.M).group(1)

    version = run(args.vbox, '--version')
    run('qemu-img', 'convert', '-f', 'raw', '-O', 'vdi', image, disk)
    compare()
    run(args.vbox, 'createvm', '--platform-architecture', 'arm', '--ostype', 'Other_arm64',
        '--uuid', ident, '--name', name, '--basefolder', root, '--register')
    try:
        if state() != 'poweroff':
            raise ValueError('expected a newly created VM')
        vm('modifyvm', '--cpus', 1, '--memory', 2048, '--nic1', 'none', '--boot1', 'disk',
           '--boot2', 'none', '--boot3', 'none', '--boot4', 'none', '--graphicscontroller',
           'vmsvga', '--vram', 32, '--usb-xhci', 'on', '--keyboard', 'usb', '--mouse',
           'usbtablet', '--uart1', 'off')
        vm('storagectl', '--name', 'SATA', '--add', 'sata', '--controller', 'IntelAhci',
           '--portcount', 1, '--bootable', 'on')
        vm('storageattach', '--storagectl', 'SATA', '--port', 0, '--device', 0,
           '--type', 'hdd', '--medium', disk)
        vm('startvm', '--type', 'headless')
        time.sleep(args.boot_seconds)
        snap('before')
        if args.tablet:
            env['VBOX_APP_HOME'] = str(Path(shutil.which(args.vbox)).resolve().parent)
            for label, x, y in [('sweep', 400, 300), ('files', 400, 128), ('data', 90, 360),
                                ('up', 64, 245), ('home', 400, 565)]:
                action = 'sweep' if label == 'sweep' else 'click'
                print(run(args.tablet, ident, x, y, action), flush=True)
                time.sleep(2.5)
                snap('pointer-' + label)
            for a, b in [('before', 'pointer-sweep'), ('before', 'pointer-home')]:
                if digest(root / (a+'.png')) != digest(root / (b+'.png')):
                    raise ValueError('unexpected desktop change: '+b)
            if len({digest(root / (name+'.png')) for name in
                    ['before', 'pointer-files', 'pointer-data']}) != 3:
                raise ValueError('expected three different windows')
            print('Inspect Files, data, Up, Home; no keyboard events yet')
        if args.shell:
            for command in ['clear', 'type bsh', 'type guifbd', 'run echo '+token, 'free']:
                for char in command:
                    vm('controlvm', 'keyboardputstring', char)
                    time.sleep(.07)
                vm('controlvm', 'keyboardputscancode', '1c', '9c')
                time.sleep(.65)
            snap('after')
            print('Inspect after.png for standalone output:', token, 'memory and bsh prompt')
        else:
            for i, code in enumerate([0x50, 0x50, 0x48, 0x48]):
                vm('controlvm', 'keyboardputscancode', 'e0', f'{code:02x}', 'e0', f'{code+128:02x}')
                time.sleep(1.5)
                snap('page-'+str(i))
            for key in '23160':
                vm('controlvm', 'keyboardputstring', key)
                time.sleep(3)
                snap('key-'+key)
            print('Inspect pages and keys: Apps, Settings, Home, Files, Home')
    finally:
        if state() in ('running', 'paused'):
            vm('controlvm', 'poweroff')
        if state() in ('poweroff', 'aborted'):
            vm('storageattach', '--storagectl', 'SATA', '--port', 0, '--device', 0,
               '--type', 'hdd', '--medium', 'none')
            run(args.vbox, 'closemedium', 'disk', disk)
            vm('unregistervm', '--delete')
    compare()
    if digest(image) != sha:
        raise ValueError('raw image changed')
    disk.unlink()
    info = dict(virtualbox=version, raw_sha256=sha, serial=False, variant='shell' if args.shell else 'full',
                token=token if args.shell else None, tablet=bool(args.tablet), manual_review_required=True,
                screenshots={p.name: digest(p) for p in sorted(root.glob('*.png'))})
    (root / 'receipt.json').write_text(json.dumps(info, indent=2)+'\n')
    print('Evidence:', root)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('image', type=Path)
    variants = parser.add_mutually_exclusive_group()
    variants.add_argument('--shell', action='store_true')
    variants.add_argument('--tablet', type=Path, help='path to compiled tools/vbox-tablet.c; full disk only')
    parser.add_argument('--vbox', default='VBoxManage')
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--boot-seconds', type=int, default=15)
    witness(parser.parse_args())
