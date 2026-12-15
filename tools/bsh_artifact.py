"""Bind the tested, non-shipping x86 bsh disk to its session evidence and source versions."""
import argparse
import json
from pathlib import Path
import re
import runpy
import stat
import subprocess
import sys
import tempfile
import tomllib

import imgledger
import mkapp
import mkcpio

ROOT = Path(__file__).resolve().parents[1]
SATA = runpy.run_path(str(ROOT / 'tools/smoke-bsh-sata.py'))
H = SATA['H']
SCHEMA = 'berry.bsh-artifact.v1'
PACKAGES = {'berrydump': 'bootloader/berrydump/app', 'berry-x86': 'arch/x86_64', 'bsh': 'user/bins/bsh'}
SIZE = 4 * 1024 * 1024


def source(commit):
    if not re.fullmatch('[a-f0-9]{40}', commit):
        raise ValueError('expected full checkout SHA')
    head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    level, version = mkcpio._berryver_sources()
    if not re.fullmatch(r'0\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)-beta\.[1-9][0-9]*', version):
        raise ValueError('expected pre-1.0 OS beta')
    if head != commit or mkcpio.berryver_bytes() != stamp(commit, level, version):
        raise ValueError('wrong source identity or dirty build')
    versions = {}
    for name, directory in PACKAGES.items():
        with (ROOT / directory / 'Cargo.toml').open('rb') as stream:
            pkg = tomllib.load(stream)['package']
        if pkg['name'] != name or not isinstance(pkg['version'], str) or not pkg['version']:
            raise ValueError(f'wrong source package: {name}')
        versions[name] = pkg['version']
    return level, version, versions


def stamp(commit, level, version):
    return f'{commit[:12]}|level {level}|v{version}'.encode('ascii')


def inspect(image, logs, commit, identity):
    level, version, versions = identity
    if not stat.S_ISREG(image.lstat().st_mode) or image.stat().st_size != SIZE:
        raise ValueError('expected 4 MiB raw disk')
    data = image.read_bytes()
    base = logs / 'bsh-session'
    receipt = SATA['verify'](base, logs / 'bsh-sata', commit, None)
    if H(data) != receipt['disk']:
        raise ValueError('not the disk tested on all three transports')
    session = json.loads(SATA['READ'](base / 'session.json'), object_pairs_hook=SATA['B']['start']['unique'])
    # Read from a private snapshot so the FAT parser sees the exact hashed bytes.
    with tempfile.TemporaryDirectory() as tmp:
        snapshot = Path(tmp) / 'disk.img'
        snapshot.write_bytes(data)
        files = imgledger.unpartitioned_files(snapshot, ('/EFI/BOOT/BOOTX64.EFI', '/KERNEL.ELF', '/ROOTFS.CPI'))
    entries = list(mkapp._cpio_entries_typed(files['/ROOTFS.CPI']))
    if (len(entries) != 2 or {name for name, _, _ in entries} != {b'.berryver', b'bin/bsh'}
            or any(not stat.S_ISREG(mode) for _, mode, _ in entries)):
        raise ValueError('unexpected root archive')
    root = {name: blob for name, _, blob in entries}
    if root[b'.berryver'] != stamp(commit, level, version):
        raise ValueError('embedded build identity mismatch')
    blobs = {'berrydump': ('efi', files['/EFI/BOOT/BOOTX64.EFI']),
             'berry-x86': ('kernel', files['/KERNEL.ELF']), 'bsh': ('elf', root[b'bin/bsh'])}
    components = {}
    for name, (key, blob) in blobs.items():
        if H(blob) != session[key]:
            raise ValueError(f'wrong embedded component: {name}')
        components[name] = dict(version=versions[name], sha256=H(blob), bytes=len(blob))
    filename = f'berryos-{version}-experimental-bsh-x86_64-{commit[:12]}.img'
    obj = dict(schema=SCHEMA, commit=commit, os_version=version, abi_level=level,
               architecture='x86_64', variant='experimental-bsh', format='raw', firmware='UEFI',
               release=False, filename=filename, sha256=H(data), bytes=len(data), components=components,
               evidence=dict(session=receipt['session'], sata=receipt['sha256']))
    raw = (json.dumps(obj, sort_keys=True, indent=2) + '\n').encode()
    checks = f'{H(data)}  {filename}\n{H(raw)}  manifest.json\n'.encode()
    return {filename: data, 'manifest.json': raw, 'SHA256SUMS.txt': checks}


def verify(bundle, logs, commit, pin, identity):
    if bundle.is_symlink() or not bundle.is_dir():
        raise ValueError('invalid bundle directory')
    images = list(bundle.glob('*.img'))
    if len(images) != 1:
        raise ValueError('expected exactly one raw image')
    expected = inspect(images[0], logs, commit, identity)
    if {p.name for p in bundle.iterdir()} != set(expected) or pin != H(expected['manifest.json']):
        raise ValueError('wrong bundle membership or external manifest pin')
    for name, content in expected.items():
        p = bundle / name
        if not stat.S_ISREG(p.lstat().st_mode) or p.stat().st_size != len(content) or p.read_bytes() != content:
            raise ValueError(f'incorrect artifact: {name}')
    return dict(schema=SCHEMA, commit=commit, manifest_sha256=pin, disk=H(expected[images[0].name]))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=['pack', 'verify'])
    parser.add_argument('bundle', type=Path)
    parser.add_argument('logs', type=Path)
    parser.add_argument('commit')
    parser.add_argument('image_or_pin')
    a = parser.parse_args()
    identity = source(a.commit)
    pin = a.image_or_pin
    if a.mode == 'pack':
        contents = inspect(Path(a.image_or_pin), a.logs, a.commit, identity)
        a.bundle.mkdir(parents=True)
        for name, content in contents.items():
            with (a.bundle / name).open('xb') as out:
                out.write(content)
        pin = H(contents['manifest.json'])
    print(json.dumps(verify(a.bundle, a.logs, a.commit, pin, identity), sort_keys=True))


if __name__ == '__main__':
    try:
        main()
    except (ValueError, OSError, KeyError, RuntimeError, imgledger.LedgerError) as exc:
        sys.exit(f'bsh artifact: {exc}')
