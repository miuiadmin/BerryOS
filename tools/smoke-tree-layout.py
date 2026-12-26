#!/usr/bin/env python3
"""Two sandboxed apps on one FAT volume: per-app data persistence, a shared
volatile tmp root, structural cross-app invisibility, and unchanged user
bytes across a reboot.

After just build: two fixture .bap slots (APPQUIET + CONTACTS) replace the
catalog entries in a disposable ARM64 rootfs; the same data disk boots twice.
"""
import argparse
import hashlib
import json
import os
import re
import time
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import tomllib

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
USER = ROOT / 'user'
TARGET = 'aarch64-unknown-linux-musl'
smoke = runpy.run_path(str(TOOLS / 'smoke-app-grants.py'))
ledger = runpy.run_path(str(TOOLS / 'imgledger.py'))
require = smoke['require']
# The fixture turns CONTACTS into a console app, so the deferred set shrinks
# by one versus the shared smoke-app-grants verifier; boot locally and check
# the receipt here instead of reusing its hardcoded APPS set.
DEFERRED = {b'APPDEMO', b'BROWSER', b'CAMERA', b'FILES', b'MMS', b'PHOTOS',
            b'SETTINGS', b'TERMINAL'}


def volume_files(image: Path, want: tuple[str, ...]) -> dict[str, bytes]:
    """Read files from the raw fixture data disk: the vblk header occupies
    the first 16 sectors, the FAT volume starts at sector 16."""
    data = image.read_bytes()
    sectors = len(data) // 512 - 16
    return ledger['_volume_files'](image, data, want, 16 * 512, sectors, False)


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def build(tmp: Path, fixture: str, binary: str) -> Path:
    template = USER / 'bins/appquiet'
    manifest = (template / 'Cargo.toml').read_text(encoding='utf-8')
    deps = '[dependencies]\n'
    require(manifest.count(deps) == 1, 'APPQUIET dependency layout changed')
    # One level deeper than the private-gifts harness (tmp/<crate>), so the
    # dependency paths need one more up-level to reach user/.
    # One level deeper than the private-gifts harness (tmp/<crate>), so every
    # path dependency needs one more up-level to reach user/.
    manifest = manifest.replace('path = "../../', 'path = "../../../')
    (tmp / 'Cargo.toml').write_text(manifest.replace(
        deps, deps + 'berry-fsclient = { path = "../../../berry-fsclient" }\n'
        'berry-fsproto = { path = "../../../berry-fsproto" }\n'
        'berry-sys = { path = "../../../berry-sys" }\n'
        'berry-libc = { path = "../../../berry-libc" }\n'), encoding='utf-8')
    (tmp / 'src').mkdir(parents=True)
    shutil.copyfile(TOOLS / 'fixtures' / fixture, tmp / 'src/main.rs')
    if fixture == 'berry-tree-b.rs':
        shutil.copyfile(TOOLS / 'fixtures' / 'berry-fork-check.rs', tmp / 'src/fork_check.rs')
    lock = (template / 'Cargo.lock').read_text(encoding='utf-8')
    edge = 'dependencies = [\n "berry-sdk",\n]'
    require(lock.count(edge) == 1 and tomllib.loads(lock)['package'][0]['name'] == 'appquiet',
            'APPQUIET lock layout changed')
    (tmp / 'Cargo.lock').write_text(lock.replace(
        edge, 'dependencies = [\n "berry-fsclient",\n "berry-fsproto",\n "berry-libc",\n "berry-sdk",\n "berry-sys",\n]'), encoding='utf-8')
    env = dict(os.environ, CARGO_TARGET_DIR=str(tmp / 'target'), RUSTFLAGS='',
               CARGO_ENCODED_RUSTFLAGS='\x1f'.join([
                   '-C', f'linker={TOOLS / "berry-ld"}', '-C', 'linker-flavor=ld.lld',
                   '-C', 'link-arg=-zmax-page-size=4096']))
    subprocess.run(['cargo', 'build', '--release', '--locked', '--offline', '--target', TARGET],
                   cwd=tmp, env=env, check=True)
    return tmp / 'target' / TARGET / 'release' / binary


def package(stage: Path, manifest: Path, entry: str, elf: Path) -> None:
    (stage / 'bin').mkdir(parents=True)
    shutil.copyfile(elf, stage / 'bin' / entry)
    text = manifest.read_text(encoding='utf-8')
    require('console = false' in text and 'fs =' not in text,
            'unexpected template grants')
    text = text.replace('console = false', 'console = true\nfs = ["$appdata"]')
    if 'bin/appquiet' in text:
        text = text.replace('bin/appquiet', f'bin/{entry}')
    (stage / 'manifest.toml').write_text(text, encoding='utf-8')


def prepare(tmp: Path) -> Path:
    host = smoke['command']('rustc', '--print', 'host-tuple')
    (tmp / 'a').mkdir()
    (tmp / 'b').mkdir()
    elf_a = build(tmp / 'a', 'berry-tree-a.rs', 'appquiet')
    elf_b = build(tmp / 'b', 'berry-tree-b.rs', 'appquiet')
    package(tmp / 'stage-a', USER / 'bins/appquiet/manifest.toml', 'appquiet', elf_a)
    # B reuses the minimal APPQUIET manifest shape with the CONTACTS identity:
    # the shipped CONTACTS manifest references [ui] assets this fixture does
    # not stage, and mkapp's gate would rightly demand them.
    contacts = (USER / 'bins/contacts/manifest.toml').read_text(encoding='utf-8')
    contacts = contacts.replace('entry = "bin/contacts"', 'entry = "bin/contacts"')
    (tmp / 'contacts-minimal.toml').write_text(
        (USER / 'bins/appquiet/manifest.toml').read_text(encoding='utf-8')
        .replace('id = "APPQUIET"', 'id = "CONTACTS"')
        .replace('bin/appquiet', 'bin/contacts'), encoding='utf-8')
    package(tmp / 'stage-b', tmp / 'contacts-minimal.toml', 'contacts', elf_b)
    package_a = tmp / 'APPQUIET.bap'
    package_b = tmp / 'CONTACTS.bap'
    for tool, args in [('mkapp', [package_a, tmp / 'stage-a']),
                       ('mkapp', [package_b, tmp / 'stage-b'])]:
        binary = TOOLS / tool / 'cargo-target' / host / 'release' / tool
        subprocess.run([binary, *args], cwd=USER, check=True)
    source = (TOOLS / 'rootfs-manifest.toml').read_text(encoding='utf-8')
    slot_a = 'userbins/app/APPQUIET.bap'
    slot_b = 'userbins/app/CONTACTS.bap'
    require(source.count(slot_a) == 1 and source.count(slot_b) == 1,
            'expected both catalog slots')
    recipe = tmp / 'rootfs.toml'
    recipe.write_text(source
                      .replace(slot_a, package_a.relative_to(USER).as_posix())
                      .replace(slot_b, package_b.relative_to(USER).as_posix()),
                      encoding='utf-8')
    archive = tmp / 'tree.cpio'
    binary = TOOLS / 'mkcpio' / 'cargo-target' / host / 'release' / 'mkcpio'
    subprocess.run([binary, archive, '--manifest', recipe], cwd=USER, check=True)
    before = smoke['catalog'](ROOT / 'rootfs.cpio')
    after = smoke['catalog'](archive)
    changed = {k for k in before.keys() | after.keys() if before.get(k) != after.get(k)}
    require(changed == {b'app/APPQUIET.bap', b'app/CONTACTS.bap'},
            f'unexpected rootfs delta: {changed}')
    return archive


def boot(kernel, rootfs, log, timeout, *, disk=None):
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
                # svcmgr sends APP and APPUI separately. Polling can observe
                # the first line before the UI receipt has reached the UART.
                # Wait for both complete lines; validate counts below as before.
                if re.search(rb'APP ok n=\d+\n', data) and re.search(rb'APPUI ok n=\d+\n', data):
                    break
                require(vm.poll() is None and b'EXC panic' not in data, f'boot failed: {log}')
                time.sleep(0.25)
            else:
                raise TimeoutError(f'missing APP or APPUI receipt: {log}')
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    data = log.read_bytes().replace(b'\r', b'')
    require(b'panic' not in data and b'X86 FAIL' not in data, 'unexpected fault')
    apps = re.findall(rb'app ([A-Z0-9]+) gui deferred\n', data)
    require(len(apps) == len(DEFERRED) and set(apps) == DEFERRED, f'wrong deferred set {apps}')
    require(re.findall(rb'APPUI ok n=(\d+)\n', data) == [str(len(DEFERRED)).encode()],
            'UI count')
    print(f'PASS {log.name}')


def check_receipts(data: bytes, boot: int) -> None:
    # 对整份串口记录比序列：分型失败、前置重复和另一靴的互斥回执均不得混入。
    require(boot in (1, 2), 'unknown tree boot')
    expected = [
        b'TREEA prior=absent' if boot == 1 else b'TREEA prior=survived',
        b'TREEA storage roundtrip ok', b'TREEA tmp volatile-write ok',
        b'TREEB cross-invisible ok' if boot == 1 else b'TREEB prior=survived',
        b'TREEB cross-write=InvalidPath', b'TREEB cross-ipc=ST_BAD',
        b'TREEB storage roundtrip ok',
        b'TREEB tmp shared ok', b'APP ok n=10',
    ]
    # 允许串口行前缀；不接受截断行或同一行粘连多条回执。
    data = data.replace(b'\r\n', b'\n')
    actual = re.findall(rb'(?:TREE[AB] |APP ok n=)[^\n]*', data)
    require(actual == expected and b'APP ok n=10\n' in data,
            f'boot {boot}: unexpected tree receipts: {actual!r}')


def check_volume(disk: Path, user_before: bytes) -> dict[str, bytes]:
    files = volume_files(disk, ('/DATA/NOTE.TXT', '/SBX/APPQUIET/NOTE.TXT',
                                '/SBX/CONTACTS/NOTE.TXT'))
    require(files['/DATA/NOTE.TXT'] == user_before, 'user tree bytes changed')
    require(files['/SBX/APPQUIET/NOTE.TXT'] == b'tree-a-boot-payload',
            'app A bytes changed after B write probe')
    require(files['/SBX/CONTACTS/NOTE.TXT'] == b'tree-b-boot-payload',
            'app B data did not persist')
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', required=True, type=Path, help='fresh output directory')
    parser.add_argument('--timeout', type=int, default=900)
    args = parser.parse_args()
    kernel = smoke['command']('bash', 'tools/paths.sh', 'kernel')
    args.output.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(prefix='berry-tree-', dir=USER / 'userbins') as tmp:
        work = Path(tmp)
        image = prepare(work)
        disk = work / 'fat.img'
        mkfat = smoke['command']('bash', 'tools/paths.sh', 'mkfat')
        subprocess.run([mkfat, disk, '--fixture', work / 'fixture.bin'], check=True, cwd=ROOT)
        with disk.open('r+b') as volume:
            volume.write(b'BERRYOSVBLK!')
        user_before = volume_files(disk, ('/DATA/NOTE.TXT',))['/DATA/NOTE.TXT']
        log1 = args.output / 'tree-boot1.log'
        boot(kernel, image, log1, args.timeout, disk=disk)
        check_receipts(log1.read_bytes(), 1)
        files_first = check_volume(disk, user_before)
        log2 = args.output / 'tree-boot2.log'
        boot(kernel, image, log2, args.timeout, disk=disk)
        check_receipts(log2.read_bytes(), 2)
        files_after = check_volume(disk, user_before)
        record = {
            'schema': 'berry.tree-layout.v1',
            'commit': subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip(),
            'disk': sha256(disk.read_bytes()),
            'user_note_before': sha256(user_before),
            'user_note_after': sha256(files_after['/DATA/NOTE.TXT']),
            'sdk_cross_write': 'InvalidPath',
            'ipc_cross_write': 'ST_BAD',
            'app_a_after_first_boot': sha256(files_first['/SBX/APPQUIET/NOTE.TXT']),
            'appdata': {'APPQUIET': sha256(files_after['/SBX/APPQUIET/NOTE.TXT']),
                        'CONTACTS': sha256(files_after['/SBX/CONTACTS/NOTE.TXT'])},
            'boots': [{'log': log.name, 'sha256': sha256(log.read_bytes())}
                      for log in (log1, log2)],
        }
        (args.output / 'tree.json').write_text(json.dumps(record, sort_keys=True))
        print('Tree layout checks passed')


if __name__ == '__main__':
    sys.exit(main())
