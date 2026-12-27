#!/usr/bin/env python3
"""Host gate for the real berry fixture CLI, independent of guest and firmware."""

import argparse
import json
from pathlib import Path
import re
import runpy
import subprocess
import tempfile


def self_test():
    smoke = runpy.run_path(str(Path(__file__).with_name('smoke-fixture-gen.py')))
    cli = smoke['PLAN']['build_cli']()
    kinds = tuple(smoke['KINDS'])
    verify = smoke['verify_bundle']
    require = smoke['require']

    def run(*args, code=0):
        result = subprocess.run([cli, *args], capture_output=True, timeout=15)
        require(result.returncode == code, f'{args}: unexpected exit: {result}')
        return result.stdout

    def generate(path, seed=7, selected=kinds, *extra, code=0):
        return run('fixture', 'gen', '--json', '--seed', str(seed), '--kind', ','.join(selected),
                   '--out', path, *extra, code=code)

    def reject(fn, *args):
        try:
            fn(*args)
        except (AssertionError, ValueError):
            return
        raise AssertionError(f'{fn.__name__} accepted mutation')

    # Pure pixel counter, not boot evidence. Cover indistinguishable stacked
    # columns, mixed palettes, solid fills and geometry drift.
    def screen(*tiles):
        rgb = bytearray(800 * 600 * 3)
        for x, y, size, palette in tiles:
            for row in range(y, y + size):
                offset = (row * 800 + x) * 3
                rgb[offset:offset + size * 3] = smoke['ACCENTS'][palette] * size
        return 800, 600, rgb

    grid = smoke['grid']
    tile = (339, 415, 9, 0)
    require(grid(screen()) == [] and grid(screen(tile, (392, 415, 9, 1))) == [0, 1], 'grid count')
    reject(grid, screen(tile, (339, 450, 9, 0)))
    reject(grid, screen(tile, (340, 416, 2, 1)))
    reject(grid, screen((339, 415, 15, 0)))
    reject(grid, (800, 601, b''))

    with tempfile.TemporaryDirectory(prefix='berry-fixture-') as tmp:
        root = Path(tmp)
        a, b, c = root / 'a', root / 'b', root / 'c'
        first = generate(a)
        require(first == generate(b, 7, reversed(kinds)), 'same seed/order drift')
        require(first != generate(c, 8), 'different seeds identical')
        doc = verify(a, 7, kinds)
        verify(b, 7, kinds)
        verify(c, 8, kinds)
        manifest = a / 'manifest.json'
        require(first == manifest.read_bytes() + b'\n', 'wrong JSON output')
        for f in doc['files']:
            path = f['path']
            data = (a / path).read_bytes()
            require(data == (b / path).read_bytes() and data != (c / path).read_bytes(), path)
            obj = json.loads(data)
            kind, count = f['kind'], f['count']
            if kind == 'photos':
                require(smoke['photo_slots'](data, count) == [0, 4], 'wrong seeded album')
                reject(smoke['photo_slots'], data + b'\n', count)
                reject(smoke['photo_slots'], data, count + 1)
            elif kind == 'tree':
                wire = root / 'offline.p0'
                run('semantic-fixture', '--input', a / path, '--output', wire)
                run('semantic-tree', '--input', wire, '--whole-tree', '--json')
                require(wire.stat().st_size == 52 * count, 'wrong tree size')
            else:
                require(obj['schema'] == 1 and len(obj['records']) == count, 'bad record schema')
                for i, row in enumerate(obj['records'], 1):
                    phone = f'555-01{i:02}'
                    if kind == 'contacts':
                        require(re.fullmatch('Test[0-9A-F]{4}', row['name']) and row['phone'] == phone
                                and type(row['star']) is bool, 'bad contact')
                    elif kind == 'sms':
                        require(row['thread'] == i and row['peer'] == phone
                                and re.fullmatch('Test SMS [0-9a-f]{16}', row['text']), 'bad SMS')
                    else:
                        require(row['title'] == f'Note {i}' and re.fullmatch('Test note [0-9a-f]{16}', row['text']),
                                'bad note')

        generate(a, code=6)
        link = root / 'link'
        link.symlink_to(a, target_is_directory=True)
        generate(link, code=6)
        require(verify(a, 7, kinds) == doc, 'existing bundle replaced')
        bad = root / 'bad'
        for seed, selected, extra, code in (
                (-1, kinds, [], 2), (2**64, kinds, [], 2), (7, ['contacts', 'contacts'], [], 7),
                (7, ['sms', ''], [], 2), (7, ['../MMS'], [], 2), (7, ['photos'], ['--count', '13'], 7),
                (7, kinds, ['--count', '0'], 7), (7, kinds, ['--count', '4'], 7)):
            generate(bad, seed, selected, *extra, code=code)
            require(not bad.exists(), 'failed request published a partial bundle')

        file = doc['files'][0]
        for patch in ({'path': 'DATA/MMS/CONTACTS.JSN'}, {'path': 'DATA/../PHOTOS.JSN'},
                      {'app_id': 'MMS'}, {'sha256': '0' * 64}, {'admission': 'allowed'}, {'fs': '$appdata'},
                      {'count': True}, {'count': 11}, {'unexpected': True}):
            manifest.write_text(json.dumps({**doc, 'files': [{**file, **patch}, *doc['files'][1:]]}))
            reject(verify, a, 7, kinds)
        for patch in ({'schema': 'berry.fixture.v2'}, {'seed': 8}, {'files': doc['files'] * 2}):
            manifest.write_text(json.dumps({**doc, **patch}))
            reject(verify, a, 7, kinds)
        manifest.write_bytes(first.replace(b'"seed":7', b'"seed":8,"seed":7'))
        reject(verify, a, 7, kinds)
        manifest.write_bytes(first.rstrip())
        unlisted = a / 'DATA' / 'EXTRA.JSN'
        unlisted.write_bytes(b'{}')
        reject(verify, a, 7, kinds)
        unlisted.unlink()
        (a / file['path']).write_bytes(b'corrupt')
        reject(verify, a, 7, kinds)
    print('PASS fixture-gen: five schemas, CLI determinism, caps, grants, paths, digests and P0')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true', required=True)
    parser.parse_args()
    self_test()
