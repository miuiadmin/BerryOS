#!/usr/bin/env python3
"""Offline copy of a flat beta.11 FAT16 profile to a new, larger raw disk."""
import argparse
import os
from pathlib import Path
import struct
import tempfile

from core_data import OFFSET, LABEL, create, geometry, sha, validate


def entries(path, desktop):
    mib = validate(path, desktop=desktop)
    sectors, spc, fat_size = geometry(mib)
    unit = spc * 512
    start = 1 + 2 * fat_size + 32
    clusters = (sectors - start) // spc
    result, seen = {}, set()
    with path.open('rb') as stream:
        stream.seek(OFFSET + 512)
        fat = stream.read(fat_size * 512)
        stream.seek(OFFSET + (1 + 2 * fat_size) * 512)
        root = stream.read(16384)
        if root[:12] != LABEL + b'\x08':
            raise ValueError('unexpected volume label')
        for n in range(32, len(root), 32):
            entry = root[n:n+32]
            if entry[0] == 0:
                if any(root[i] not in (0, 0xe5) for i in range(n + 32, len(root), 32)):
                    raise ValueError('unexpected entries beyond directory terminator')
                break
            if entry[0] == 0xe5:
                continue
            name = entry[:11]
            if (entry[11] & ~0x27 or entry[20:22] != b'\0\0' or name in result or name.upper() != name
                    or name[:1] in (b'.', b' ') or any(c < 32 or c > 126 for c in name)):
                raise ValueError('expected unique regular root files; refusing a partial migration')
            first, size = struct.unpack_from('<HI', entry, 26)
            cluster = first
            content = bytearray()
            while cluster:
                if cluster in seen or not 2 <= cluster < clusters + 2 or len(content) > size:
                    raise ValueError('invalid, shared or circular cluster chain')
                seen.add(cluster)
                stream.seek(OFFSET + start * 512 + (cluster - 2) * unit)
                block = stream.read(unit)
                if len(block) != unit:
                    raise ValueError('short cluster read')
                content.extend(block)
                cluster = struct.unpack_from('<H', fat, cluster * 2)[0]
                if cluster >= 0xfff8:
                    break
                if not 2 <= cluster < 0xfff0 or len(content) >= size:
                    raise ValueError('invalid FAT link')
            if len(content) < size:
                raise ValueError('short file')
            result[name] = (entry[:26], bytes(content[:size]))
        for c in range(2, clusters + 2):
            if c not in seen and fat[2*c:2*c+2] != b'\0\0':
                raise ValueError('orphaned or reserved clusters; inspect the old profile first')
    return result


def migrate(source, destination, *, desktop, mib):
    if validate(source, desktop=desktop) != 16 or mib <= 16:
        raise ValueError('expected a 16 MiB source and a larger destination')
    if destination.exists() or destination.is_symlink():
        raise FileExistsError(destination)
    sectors, spc, fat_size = geometry(mib)
    before = sha(source)
    files = entries(source, desktop)
    unit = spc * 512
    start = 1 + 2 * fat_size + 32
    clusters = (sectors - start) // spc
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as td:
        stage = Path(td) / 'profile.raw'
        create(stage, desktop=desktop, mib=mib)
        with stage.open('r+b') as stream:
            stream.seek(OFFSET + 512)
            fat = bytearray(stream.read(fat_size * 512))
            next_cluster = 2
            for slot, (metadata, data) in enumerate(files.values(), 1):
                count = (len(data) + unit - 1) // unit
                end = next_cluster + count
                if end > clusters + 2:
                    raise ValueError('insufficient capacity after cluster rounding')
                for c in range(next_cluster, end):
                    struct.pack_into('<H', fat, c * 2, c + 1 if c + 1 < end else 0xffff)
                stream.seek(OFFSET + start * 512 + (next_cluster - 2) * unit)
                stream.write(data)
                stream.seek(OFFSET + (start - 32) * 512 + slot * 32)
                stream.write(metadata + struct.pack('<HI', next_cluster if count else 0, len(data)))
                next_cluster = end
            stream.seek(OFFSET + 512)
            stream.write(fat)
            stream.write(fat)
            stream.flush()
            os.fsync(stream.fileno())
        if entries(stage, desktop) != files or sha(source) != before:
            raise ValueError('readback mismatch or source changed')
        os.link(stage, destination)
    return len(files)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('edition', choices=('core', 'desktop'))
    cli.add_argument('source', type=Path)
    cli.add_argument('destination', type=Path)
    cli.add_argument('--size-mib', type=int, required=True)
    args = cli.parse_args()
    try:
        count = migrate(args.source, args.destination, desktop=args.edition == 'desktop', mib=args.size_mib)
        print(f'Copied and verified {count} files. Original disk unchanged: {args.source}')
    except (OSError, ValueError) as exc:
        cli.exit(1, f'profile migration: {exc}\n')
