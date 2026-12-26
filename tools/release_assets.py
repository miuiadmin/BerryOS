#!/usr/bin/env python3
"""Stage versioned public assets without changing build artifacts or disk bytes."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

RECORD = 'build-record.json'
DATA_DISK = 'x86-headless-data.img'
BUNDLE = 'x86-headless.bundle.json'
SUMS = 'SHA256SUMS.txt'
# Stable internal artifact identifiers -> public edition, guest ISA, sidecars.
EDITIONS = {
    'full': ('image', 'desktop', 'arm64', {
        'berryos.img': '.img', 'manifest.txt': '.manifest.txt', 'boot-serial.log': '.boot.log'}),
    'shell': ('shell', 'core', 'arm64', {
        'berryos-shell.img': '.img', 'berryos-cli.manifest.txt': '.manifest.txt',
        'cli-boot-serial.log': '.boot.log'}),
    'diagnostic': ('x86', 'diagnostics', 'x86_64', {
        'berryos-x86_64.img': '.img', 'berrydump-x86.log': '.boot.log'}),
    'preview': ('x86-shell', 'core-preview', 'x86_64', {
        'berryos-x86_64-shell-preview.img': '.img', 'x86-shell-receipt.json': '.receipt.json',
        'x86-shell-evidence.zip': '.evidence.zip'}),
    # The x86 pure-Shell product disk (GPT + FAT32, EFI boot to bsh with the
    # manifest commands, pipes and RAM files): the x86_64 peer of `shell`.
    'x86-headless': ('x86-headless', 'core', 'x86_64', {
        'berryos-x86-headless.img': '.img', 'x86-headless.manifest.txt': '.manifest.txt',
        'x86-headless-receipt.json': '.receipt.json', 'x86-headless-boot.log': '.boot.log',
        DATA_DISK: '.data.img', BUNDLE: '.bundle.json'}),
}


# The x86 pure-Shell edition (fifth disk) attaches from this version on; every
# earlier public release carries the four-edition catalog and must verify as
# complete, never as "incomplete" against the current tree.
FIFTH_EDITION_FROM = (0, 2, 1, 16)
# beta.16 and .17 shipped the system disk only. Never infer a catalog from
# whichever files survived a download. New internal bundles always use EDITIONS.
DATA_DISK_FROM = (0, 2, 1, 18)


def version_key(version):
    # `x.y.z-beta.N` -> (x, y, z, N): the only release form before 1.0.
    if not isinstance(version, str):
        raise ValueError('expected a version string')
    m = re.fullmatch(r'v?(0)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)-beta\.([1-9][0-9]*)', version)
    if not m:
        raise ValueError('expected a 0.x.y-beta.N version')
    return tuple(int(part) for part in m.groups())


def _edition(variant, key):
    artifact, edition, arch, files = EDITIONS[variant]
    if variant == 'x86-headless' and key < DATA_DISK_FROM:
        files = {n: ext for n, ext in files.items() if n not in (DATA_DISK, BUNDLE)}
    return artifact, edition, arch, files


def editions_for(version):
    """The public catalog of a release: five editions from FIFTH_EDITION_FROM,
    the four before it. Keyed by variant, in EDITIONS order."""
    key = version_key(version)
    return {v: _edition(v, key) for v in EDITIONS
            if key >= FIFTH_EDITION_FROM or v != 'x86-headless'}


def public_names(variant, version):
    if not isinstance(version, str) or version.startswith('v'):
        raise ValueError('invalid release version')
    _, edition, arch, files = _edition(variant, version_key(version))
    stem = f'berryos-{version}-{edition}-{arch}'
    return {**{old: stem + ext for old, ext in files.items()}, RECORD: RECORD}, stem + '.sha256'


def resolve(directory, variant):
    """Bind edition names to the shared record, never mix old and new files."""
    key, edition, arch, files = EDITIONS[variant]
    legacy = {n: n for n in (*files, RECORD)}
    old_sums = f'SHA256SUMS-{key}.txt'
    candidates = [p.name for p in directory.glob(f'berryos-*-{edition}-{arch}.*')]
    if not candidates:
        return legacy, old_sums
    record = directory / RECORD
    if record.is_symlink() or not record.is_file():
        raise ValueError('missing release record')
    data = json.loads(record.read_text())
    names, sums = public_names(variant, data.get('version') if isinstance(data, dict) else None)
    if any((directory / n).exists() for n in (*files, old_sums)) or not set(candidates) <= set(names.values()) | {sums}:
        raise ValueError('mixed versions or legacy and edition assets; use a fresh directory')
    return names, sums


def regular(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f'not a regular file: {path}')
    return path


def digest(path):
    with regular(path).open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def _manifest(folder, names, hashes):
    """Canonical bytes for the six x86 payloads, never including the manifest itself.

    Use only catalog paths and verified hashes, not paths supplied by JSON.
    The existing .manifest.txt remains the system disk's unmodified imgledger.
    """
    import mkfat
    record = regular(folder / RECORD)
    if record.stat().st_size > 65536:
        raise ValueError('oversized build record')
    build = json.loads(record.read_bytes())
    version = build.get('version') if isinstance(build, dict) else None
    if not isinstance(version, str) or version.startswith('v'):
        raise ValueError('invalid build record version')
    version_key(version)
    disk = names[DATA_DISK]
    seed, _ = mkfat.build_data_disk()
    # Pin the entire deterministic raw disk, including BPB/geometry, both FATs,
    # reserved sectors and HOSTPAT.TXT, even if someone re-hashed a broken disk.
    if (regular(folder / disk).stat().st_size != len(seed)
            or hashes[disk] != hashlib.sha256(seed).hexdigest()):
        raise ValueError(f'FAT16 geometry or seed mismatch: {disk}')
    items = [dict(path=name, size=regular(folder / name).stat().st_size, sha256=hashes[name])
             for key, name in names.items() if key != BUNDLE]
    doc = dict(schema='berry.release-bundle.v1', edition='core-x86_64', items=items)
    return (json.dumps(doc, sort_keys=True, indent=2) + '\n').encode('ascii')


def verify_bundle_manifest(folder, names, hashes):
    if BUNDLE in names:
        expected = _manifest(folder, names, hashes)
        path = regular(folder / names[BUNDLE])
        if path.stat().st_size != len(expected) or path.read_bytes() != expected:
            raise ValueError(f'bundle manifest mismatch: {path.name}')


def _members(folder, expected):
    if (folder.is_symlink() or not folder.is_dir()
            or {p.name for p in folder.iterdir()} != expected):
        raise ValueError('missing or unexpected bundle members')


def _write_sums(path, hashes):
    with path.open('x', encoding='ascii') as stream:
        for name, sha in hashes.items():
            stream.write(f'{sha}  {name}\n')


def _checksums(path, names):
    if regular(path).stat().st_size > 65536:
        raise ValueError('oversized checksum list')
    checked = {}
    for line in path.read_text(encoding='ascii').splitlines():
        m = re.fullmatch(r'([0-9a-f]{64}) [ *]([A-Za-z0-9._-]+)', line)
        if not m or m[2] not in names or m[2] in checked:
            raise ValueError(f'bad checksum entry in {path}')
        checked[m[2]] = m[1]
    if checked.keys() != names.keys():
        raise ValueError(f'incomplete bundle: {path}')
    return checked


def x86_bundle(folder, *, seal=False):
    """Seal or verify a current build artifact, independent of historical tags."""
    names = {n: n for n in (*EDITIONS['x86-headless'][3], RECORD)}
    if seal:
        _members(folder, names.keys() - {BUNDLE})
        hashes = {n: digest(folder / n) for n in names if n != BUNDLE}
        manifest = _manifest(folder, names, hashes)
        with (folder / BUNDLE).open('xb') as stream:
            stream.write(manifest)
        hashes[BUNDLE] = digest(folder / BUNDLE)
        _write_sums(folder / SUMS, hashes)
    else:
        _members(folder, names.keys() | {SUMS})
        hashes = _checksums(folder / SUMS, names)
        for name, sha in hashes.items():
            if digest(folder / name) != sha:
                raise ValueError(f'checksum mismatch: {name}')
        verify_bundle_manifest(folder, names, hashes)
    return hashes


def stage(source, output, tag, flat=False):
    if output.exists() or output.is_symlink():
        raise ValueError('output directory already exists')
    if not tag.startswith('v'):
        raise ValueError('expected v-prefixed tag')
    version = tag[1:]
    catalog = editions_for(tag)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        dest = Path(tmp) / 'assets'
        dest.mkdir()
        for variant, (key, _, _, _) in catalog.items():
            names, sums = public_names(variant, version)
            folder = source if flat else source / ('bundle-' + key)
            if not flat and variant == 'x86-headless':
                _members(folder, names.keys() | {SUMS})
            checked = _checksums(folder / (f'SHA256SUMS-{key}.txt' if flat else SUMS), names)
            public = {}
            for old, new in names.items():
                src = regular(folder / old)
                dst = dest / new
                if dst.exists():
                    if old != RECORD or src.read_bytes() != dst.read_bytes():
                        raise ValueError('inconsistent build records or filename collision')
                else:
                    shutil.copyfile(src, dst)
                public[new] = digest(dst)
                if public[new] != checked[old]:
                    raise ValueError(f'checksum mismatch: {old}')
            if BUNDLE in names:
                # Verify the original before rebinding paths to the public names.
                verify_bundle_manifest(folder, {n: n for n in names}, checked)
                manifest = dest / names[BUNDLE]
                manifest.write_bytes(_manifest(dest, names, public))
                public[manifest.name] = digest(manifest)
            _write_sums(dest / sums, public)
        record = json.loads((dest / RECORD).read_text())
        if (record['version'] != version or record['ref'] != 'refs/tags/' + tag
                or record['event'] != 'push' or record['repository'] != 'miuiadmin/BerryOS'):
            raise ValueError('release tag and build record disagree')
        expected = sum(len(files) + 1 for _, _, _, files in catalog.values()) + 1
        if len(list(dest.iterdir())) != expected:
            raise ValueError('unexpected asset count')
        dest.rename(output)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('source', type=Path, nargs='?')
    cli.add_argument('output', type=Path, nargs='?')
    mode = cli.add_mutually_exclusive_group(required=True)
    mode.add_argument('--tag')
    mode.add_argument('--seal', type=Path, help='write current core-x86_64 bundle manifest and checksums')
    mode.add_argument('--verify', type=Path, help='verify a current core-x86_64 build bundle')
    mode.add_argument('--self-test', action='store_true')
    cli.add_argument('--flat', action='store_true', help='read legacy GitHub release downloads')
    args = cli.parse_args()
    if args.tag is None and (args.source or args.output or args.flat):
        cli.error('source, output and --flat require --tag')
    try:
        if args.self_test:
            for test in ('test-release-assets.py', 'test-verify-image-bundle.py', 'test-image-build-record.py'):
                subprocess.run([sys.executable, '-B', Path(__file__).with_name(test)], check=True)
        elif args.seal or args.verify:
            print(json.dumps(x86_bundle(args.seal or args.verify, seal=bool(args.seal)), sort_keys=True))
        elif args.source and args.output:
            stage(args.source, args.output, args.tag, args.flat)
        else:
            cli.error('--tag requires source and output')
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        cli.exit(1, f'release assets: {error}\n')
