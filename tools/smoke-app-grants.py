#!/usr/bin/env python3
"""After just build: exercise svcmgr's filesystem admission on ARM64, not a mock.

Repack MMS requesting rootfs instead of its private tree, then replace a privileged
executable without changing the ID, entry or manifest. No original is edited.
"""
import argparse
import hashlib
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile
import time

from mkapp import _cpio_entries_typed

ROOT = Path(__file__).resolve().parents[1]
USER = ROOT / 'user'
APPS = {b'APPDEMO', b'BROWSER', b'CAMERA', b'CONTACTS', b'FILES', b'MMS',
        b'PHOTOS', b'SETTINGS', b'TERMINAL'}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def command(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True).strip()


def catalog(archive):
    items = _cpio_entries_typed(archive.read_bytes())
    members = {name: (mode, hashlib.sha256(data).digest()) for name, mode, data in items}
    require(len(items) == len(members), 'duplicate cpio member')
    return members


def prepare(tmp):
    host = command('rustc', '--print', 'host-tuple')
    mkapp = ROOT / 'tools/mkapp/cargo-target' / host / 'release/mkapp'
    mkcpio = ROOT / 'tools/mkcpio/cargo-target' / host / 'release/mkcpio'
    base = ROOT / 'rootfs.cpio'
    stage = USER / 'userbins/app-stage'
    source = (ROOT / 'tools/rootfs-manifest.toml').read_text(encoding='utf-8')
    before = catalog(base)
    private = 'fs = ["$appdata"]\n'
    for app in ('MMS', 'CONTACTS'):
        text = (stage / app / 'manifest.toml').read_text(encoding='utf-8')
        require(text.count('[capabilities]\nconsole = false\n' + private) == 1
                and text.count('fs =') == 1, f'unexpected {app} capabilities')
    yield base, None
    for app, reason in [('MMS', b'fs'), ('TERMINAL', b'content')]:
        src = tmp / app
        shutil.copytree(stage / app, src)
        manifest = src / 'manifest.toml'
        if app == 'MMS':
            text = manifest.read_text(encoding='utf-8')
            manifest.write_text(text.replace(private, 'fs = ["rootfs"]\n'), encoding='utf-8')
        else:
            # Keep a valid architecture and entry name. mkapp rebuilds the inner
            # checksums, so a self-consistent but different executable is tested.
            target = src / 'bin/berry-term'
            shutil.copyfile(stage / 'MMS/bin/messages', target)
            require(manifest.read_bytes() == (stage / app / 'manifest.toml').read_bytes(),
                    'terminal manifest changed')
        candidate = tmp / f'{app}.bap'
        subprocess.run([mkapp, candidate, src], check=True, cwd=USER)
        slot = f'userbins/app/{app}.bap'
        require(source.count(slot) == 1, f'expected one {slot} in platform image')
        recipe = tmp / f'{app}.toml'
        recipe.write_text(source.replace(slot, candidate.relative_to(USER).as_posix()), encoding='utf-8')
        rejected = tmp / f'{app}.cpio'
        subprocess.run([mkcpio, rejected, '--manifest', recipe], check=True, cwd=USER)
        after = catalog(rejected)
        changed = {k for k in before.keys() | after.keys() if before.get(k) != after.get(k)}
        require(changed == {f'app/{app}.bap'.encode()}, f'unexpected rootfs delta: {changed}')
        yield rejected, (app.encode(), reason)


def verify(log, denied, *, efi=False):
    source = b'handoff' if efi else b'fwcfg'
    require(log.count(b'BerryOS boot ') == 1 and log.count(b'ROOTFS ok src=' + source) == 1,
            'missing or repeated boot')
    if efi:
        require(log.count(b'BERRYBOOT ok') == 1, 'missing or repeated EFI boot')
    require(b'panic' not in log and b'X86 FAIL' not in log, 'unexpected fault')
    expect = APPS - {denied[0]} if denied else APPS
    # Early UART trace characters may precede a line; check full receipt suffixes.
    apps = re.findall(rb'app ([A-Z0-9]+) gui deferred\n', log)
    require(len(apps) == len(expect) and set(apps) == expect, f'wrong deferred set {apps}')
    refused = re.findall(rb'eco: app ([A-Z0-9]+) (fs|content) denied\n', log)
    require(refused == ([denied] if denied else []), f'wrong refused set {refused}')
    require(re.findall(rb'APPUI ok n=(\d+)\n', log) == [str(len(expect)).encode()], 'UI count')
    require(re.findall(rb'APP ok n=(\d+)\n', log) == ([] if denied else [b'10']), 'batch count')


def boot(kernel, rootfs, log, timeout, denied, *, disk=None):
    require(rootfs.stat().st_size <= 32 * 1024**2, 'fixture needs a single fw_cfg volume')
    args = ['qemu-system-aarch64', '-machine', 'virt', '-cpu', 'cortex-a72', '-m', '128M',
            '-accel', 'tcg', '-nographic', '-monitor', 'none', '-serial', 'stdio', '-net', 'none',
            '-kernel', kernel, '-fw_cfg', 'name=opt/berry/rootfs0,file=' + str(rootfs).replace(',', ',,'),
            '-global', 'virtio-mmio.force-legacy=false', '-device', 'virtio-tablet-device,id=tab0',
            '-no-reboot']
    if disk is not None:
        args += ['-drive', 'if=none,id=drv0,format=raw,cache.writeback=off,file=' +
                 str(disk).replace(',', ',,'), '-device', 'virtio-blk-device,drive=drv0']
    deadline = time.monotonic() + timeout
    with log.open('xb') as stream:
        vm = subprocess.Popen(args, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=stream,
                              stderr=subprocess.STDOUT)
        try:
            while time.monotonic() < deadline:
                data = log.read_bytes().replace(b'\r', b'')
                require(b"kill user task 'user_svcmgr'" not in data, f'supervisor died: {log}')
                require(b'KERNEL PANIC' not in data, f'kernel panic: {log}')
                if re.search(rb'APPUI ok n=\d+\n', data):
                    break
                require(vm.poll() is None and b'EXC panic' not in data, f'boot failed: {log}')
                time.sleep(0.25)
            else:
                raise TimeoutError(f'missing APPUI receipt: {log}')
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    verify(log.read_bytes().replace(b'\r', b''), denied)
    print(f'PASS {log.name}: denied={denied}, '
          f'rootfs SHA256={hashlib.sha256(rootfs.read_bytes()).hexdigest()}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True, help='new directory for serial receipts')
    parser.add_argument('--timeout', type=int, default=900, help='seconds per cold boot')
    parser.add_argument('--efi', action='store_true', help='boot the three archives via EFI/pflash')
    args = parser.parse_args()
    kernel = command('bash', 'tools/paths.sh', 'kernel')
    if args.efi:
        tier = runpy.run_path(str(ROOT / 'tools/smoke-tier-consume.py'))
        args.kernel = Path(kernel)
        args.qemu = os.environ.get('QEMU', 'qemu-system-aarch64')
        args.code = Path(os.environ.get('AAVMF_CODE', '/opt/homebrew/share/qemu/edk2-aarch64-code.fd'))
    args.output.mkdir(parents=True, exist_ok=False)
    # Keep both paths reproducible and avoid changing tracked files or build IDs.
    with tempfile.TemporaryDirectory(prefix='admission-', dir=USER / 'userbins') as tmp:
        for image, name in zip(prepare(Path(tmp)), ('base', 'denied', 'replaced'), strict=True):
            rootfs, denied = image
            log = args.output / f'{name}.log'
            if args.efi:
                tier['boot'](args, rootfs, log, desktop=False, markers=('APPUI ok n=8' if denied else 'APPUI ok n=9',))
                verify(log.read_bytes().replace(b'\r', b''), denied, efi=True)
                print(f'PASS {log.name}: EFI denied={denied}, rootfs SHA256={hashlib.sha256(rootfs.read_bytes()).hexdigest()}')
            else:
                boot(kernel, rootfs, log, args.timeout, denied)


if __name__ == '__main__':
    main()
