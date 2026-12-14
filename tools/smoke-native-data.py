#!/usr/bin/env python3
"""Opt-in high-MMIO ARM64 SATA test. No host serial, no existing VM, no personal data."""
import argparse
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import time
import uuid

from core_data import create, validate, sha, OFFSET
from imgledger import fat_files, LedgerError
from local_editions import inspect


def boot(args, image, source, label, commands=(), clicks=()):
    root = args.output / label
    root.mkdir(mode=0o700)
    state = root / 'state'
    state.mkdir(mode=0o700)
    env = dict(os.environ, VBOX_USER_HOME=str(state),
               VBOX_APP_HOME=str(Path(shutil.which(args.vbox)).resolve().parent))
    ident = str(uuid.uuid4())
    name = 'berry-profile-' + ident
    system = root / 'system.vdi'
    data = root / 'data.vdi'
    after = root / 'after.img'
    initial = sha(image)
    before = sha(source) if source else None

    def run(*cmd):
        return subprocess.check_output(list(map(str, cmd)), env=env, text=True, timeout=90).strip()

    def vm(op, *cmd):
        return run(args.vbox, op, ident, *cmd)

    def status():
        report = vm('showvminfo', '--machinereadable')
        if str(root / name) not in report:
            raise ValueError('unexpected machine path')
        return next(line for line in report.splitlines() if line.startswith('VMState='))

    def snap(title):
        vm('controlvm', 'screenshotpng', root / (title + '.png'))

    disks = [(image, system)]
    if source:
        disks.append((source, data))
    for raw, disk in disks:
        run('qemu-img', 'convert', '-f', 'raw', '-O', 'vdi', raw, disk)
        run('qemu-img', 'compare', '-f', 'raw', '-F', 'vdi', raw, disk)
    run(args.vbox, 'createvm', '--platform-architecture', 'arm', '--ostype', 'Other_arm64',
        '--uuid', ident, '--name', name, '--basefolder', root, '--register')
    attached = []
    try:
        if status() != 'VMState="poweroff"':
            raise RuntimeError('expected fresh machine')
        vm('modifyvm', '--cpus', 1, '--memory', 2048, '--nic1', 'none', '--boot1', 'disk',
           '--boot2', 'none', '--boot3', 'none', '--boot4', 'none', '--graphicscontroller',
           'vmsvga', '--vram', 32, '--usb-xhci', 'on', '--keyboard', 'usb', '--mouse',
           'usbtablet', '--uart1', 'off')
        vm('storagectl', '--name', 'SATA', '--add', 'sata', '--controller', 'IntelAhci',
           '--portcount', 2, '--bootable', 'on')
        for port, (_, disk) in enumerate(disks):
            vm('storageattach', '--storagectl', 'SATA', '--port', port, '--device', 0,
               '--type', 'hdd', '--medium', disk)
            attached.append((port, disk))
        vm('startvm', '--type', 'headless')
        time.sleep(args.boot_seconds)
        snap('before')
        for command in commands:
            for char in command:
                if char.isupper() or char == '>':
                    code = {'N':49, 'O':24, 'T':20, 'E':18, 'X':45, '>':52}[char]
                    for scan in (42, code, code + 128, 170):
                        vm('controlvm', 'keyboardputscancode', f'{scan:02x}')
                        time.sleep(.045)
                else:
                    vm('controlvm', 'keyboardputstring', char)
                    time.sleep(.07)
            vm('controlvm', 'keyboardputscancode', '1c', '9c')
            time.sleep(1)
        if commands:
            snap('console')
        for title, x, y in clicks:
            run(args.tablet, ident, x, y, 'click')
            time.sleep(3)
            snap(title)
    finally:
        if status() in ('VMState="running"', 'VMState="paused"'):
            vm('controlvm', 'poweroff')
        if status() not in ('VMState="poweroff"', 'VMState="aborted"'):
            raise RuntimeError('inspect the isolated test machine before cleanup')
        for port, disk in reversed(attached):
            vm('storageattach', '--storagectl', 'SATA', '--port', port, '--device', 0,
               '--type', 'hdd', '--medium', 'none')
            run(args.vbox, 'closemedium', 'disk', disk)
        vm('unregistervm', '--delete')
    run('qemu-img', 'compare', '-f', 'raw', '-F', 'vdi', image, system)
    if sha(image) != initial or (source and sha(source) != before):
        raise ValueError('unexpected mutation of source')
    system.unlink()
    if source:
        run('qemu-img', 'convert', '-f', 'vdi', '-O', 'raw', data, after)
        data.unlink()
        with source.open('rb') as old, after.open('rb') as new:
            if old.read(OFFSET + 512) != new.read(OFFSET + 512):
                raise ValueError('MBR, reserved area or BPB changed')
    result = dict(machine=ident, runtime=run(args.vbox, '--version'), serial=False,
                  os_sha256=initial, os_equal_after=True, input_data_sha256=before,
                  output_data_sha256=sha(after) if source else None,
                  screenshots={f.name: sha(f) for f in root.glob('*.png')})
    (root / 'boot.json').write_text(json.dumps(result, indent=2) + '\n')
    print('Captured', label, flush=True)
    return after if source else None


def check_note(disk, expected):
    validate(disk)
    try:
        content = fat_files(disk, ('/NOTE.TXT',))['/NOTE.TXT']
    except LedgerError as exc:
        if '镜像内无文件 /NOTE.TXT' not in str(exc):
            raise
        content = None
    if content != expected:
        raise ValueError(f'{disk}: FAT readback {content!r}, expected {expected!r}')


def smoke(args):
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, mode=0o700)
    root = args.output
    core, desktop = root / 'core.img', root / 'desktop.img'
    create(core, mib=args.size_mib)
    create(desktop, desktop=True, mib=args.size_mib)
    if args.tablet:
        inspect(args.image, 'full', None)
        settings = [('settings', 469, 468)]
        changes = [('page2', 416, 385), ('page3', 480, 390), ('dark', 699, 226),
                   ('language', 690, 314), ('english', 690, 286), ('home', 399, 566)]
        a = boot(args, args.image, desktop, 'change', clicks=settings + changes)
        validate(a, desktop=True)
        values = json.loads(fat_files(a, ('/SETTINGS.CFG',))['/SETTINGS.CFG'])
        if (values.get('lang'), values.get('dark')) != ('en', 1):
            raise ValueError('settings were not committed')
        for name, src, modified in [('restore', a, True), ('clean', desktop, False), ('again', a, True)]:
            disk = boot(args, args.image, src, name, clicks=settings)
            validate(disk, desktop=True)
            if modified and sha(disk) != sha(src):
                raise ValueError('unexpected profile mutation on restore')
            for shot, ref in [('before', 'home' if modified else 'before'), ('settings', 'settings')]:
                capture = sha(root / name / (shot + '.png'))
                original = sha(root / 'change' / (ref + '.png'))
                if (capture == original) != (shot == 'before' or not modified):
                    raise ValueError(f'{name} {shot}: unexpected visual state')
        if sha(root / 'restore/settings.png') != sha(root / 'again/settings.png'):
            raise ValueError('restored settings UI differs on repeated cold boots')
        print('PASS: desktop settings on A/A/B/A; inspect screenshots')
    else:
        inspect(args.image, 'shell', None)
        token = secrets.token_hex(6)
        first = (token + '\n').encode()
        print('Check standalone token:', token, flush=True)
        def one(name, source, *commands):
            return boot(args, args.image, source, name, commands=['clear', 'df', *commands])
        a = one('write', core, 'run echo '+token+' > NOTE.TXT', 'cat NOTE.TXT')
        check_note(a, first)
        b = one('append', a, 'cat NOTE.TXT', 'run echo extra >> NOTE.TXT', 'cat NOTE.TXT')
        check_note(b, first + b'extra\n')
        c = one('delete', b, 'cat NOTE.TXT', 'rm NOTE.TXT', 'cat NOTE.TXT')
        check_note(c, None)
        d = one('reopen', c, 'cat NOTE.TXT')
        check_note(d, None)
        bad = root / 'bad.img'
        create(bad, mib=args.size_mib)
        with bad.open('r+b') as stream:
            stream.seek(OFFSET + 512 + 30)
            stream.write(b'\x01')
        for name, src in [('wrong-profile', desktop), ('bad-fat', bad)]:
            rejected = one(name, src, 'run echo transient > NOTE.TXT', 'cat NOTE.TXT')
            if sha(rejected) != sha(src):
                raise ValueError(f'{name}: altered rejected volume')
        one('no-disk', None, 'cat NOTE.TXT', 'run echo ram')
        (root / 'token.txt').write_text(token + '\n')
        print('PASS: host FAT write, append, delete, reopen and rejected-disk integrity; inspect console frames')


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('image', type=Path)
    cli.add_argument('--tablet', type=Path, help='Desktop only: compiled tools/vbox-tablet.c')
    cli.add_argument('--vbox', default='VBoxManage')
    cli.add_argument('--output', type=Path, required=True)
    cli.add_argument('--boot-seconds', type=int, default=12)
    cli.add_argument('--size-mib', type=int, default=16)
    smoke(cli.parse_args())
