#!/usr/bin/env python3
"""Stage versioned public assets without changing build artifacts or disk bytes."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import tempfile

RECORD = 'build-record.json'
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
        'x86-headless-receipt.json': '.receipt.json', 'x86-headless-boot.log': '.boot.log'}),
}


# The x86 pure-Shell edition (fifth disk) attaches from this version on; every
# earlier public release carries the four-edition catalog and must verify as
# complete, never as "incomplete" against the current tree.
FIFTH_EDITION_FROM = (0, 2, 1, 16)


def version_key(version):
    # `x.y.z-beta.N` -> (x, y, z, N): the only release form before 1.0.
    m = re.fullmatch(r'v?([0-9]+)\.([0-9]+)\.([0-9]+)-beta\.([1-9][0-9]*)', version or '')
    if not m:
        raise ValueError('expected an x.y.z-beta.N version')
    return tuple(int(part) for part in m.groups())


def editions_for(version):
    """The public catalog of a release: five editions from FIFTH_EDITION_FROM,
    the four before it. Keyed by variant, in EDITIONS order."""
    return {v: row for v, row in EDITIONS.items()
            if version_key(version) >= FIFTH_EDITION_FROM or v != 'x86-headless'}


def public_names(variant, version):
    if not isinstance(version, str) or not re.fullmatch(
            r'[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9]+(?:[.-][A-Za-z0-9]+)*)?', version):
        raise ValueError('invalid release version')
    _, edition, arch, files = EDITIONS[variant]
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


def stage(source, output, tag, flat=False):
    if output.exists() or output.is_symlink():
        raise ValueError('output directory already exists')
    if not tag.startswith('v'):
        raise ValueError('expected v-prefixed tag')
    version = tag[1:]
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        dest = Path(tmp) / 'assets'
        dest.mkdir()
        for variant, (key, _, _, _) in EDITIONS.items():
            names, sums = public_names(variant, version)
            folder = source if flat else source / ('bundle-' + key)
            manifest = folder / (f'SHA256SUMS-{key}.txt' if flat else 'SHA256SUMS.txt')
            checked = {}
            for line in regular(manifest).read_text(encoding='ascii').splitlines():
                m = re.fullmatch(r'([0-9a-f]{64}) [ *]([A-Za-z0-9._-]+)', line)
                if not m or m[2] not in names or m[2] in checked:
                    raise ValueError(f'bad checksum entry in {manifest}')
                checked[m[2]] = m[1]
            if checked.keys() != names.keys():
                raise ValueError(f'incomplete bundle: {key}')
            lines = []
            for old, new in names.items():
                src = regular(folder / old)
                dst = dest / new
                if dst.exists():
                    if old != RECORD or src.read_bytes() != dst.read_bytes():
                        raise ValueError('inconsistent build records or filename collision')
                else:
                    shutil.copyfile(src, dst)
                if digest(dst) != checked[old]:
                    raise ValueError(f'checksum mismatch: {old}')
                lines.append(f'{checked[old]}  {new}\n')
            (dest / sums).write_text(''.join(lines), encoding='ascii')
        record = json.loads((dest / RECORD).read_text())
        if (record['version'] != version or record['ref'] != 'refs/tags/' + tag
                or record['event'] != 'push' or record['repository'] != 'miuiadmin/BerryOS'):
            raise ValueError('release tag and build record disagree')
        expected = sum(len(files) + 1 for _, _, _, files in EDITIONS.values()) + 1
        if len(list(dest.iterdir())) != expected:
            raise ValueError('unexpected asset count')
        dest.rename(output)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('source', type=Path)
    cli.add_argument('output', type=Path)
    cli.add_argument('--tag', required=True)
    cli.add_argument('--flat', action='store_true', help='read legacy GitHub release downloads')
    args = cli.parse_args()
    stage(args.source, args.output, args.tag, args.flat)
