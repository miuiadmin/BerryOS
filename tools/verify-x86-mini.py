#!/usr/bin/env python3
"""Verify a mini-shell evidence set against a raw x86 disk. No QEMU needed."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import runpy
import zipfile

from x86_static_gate import check_image

def verify(image, receipt, evidence, record=None, require_storage=False):
    info = json.loads(receipt.read_text())
    if info.get('schema') not in (1, 2) or info.get('arch') != 'x86_64' or info.get('variant') != 'mini-shell-preview':
        raise ValueError('not an x86_64 mini-shell receipt')
    if info['image_sha256'] != hashlib.sha256(image.read_bytes()).hexdigest():
        raise ValueError('raw disk digest mismatch')
    if info['build'] != record:
        raise ValueError('build record differs or --release-record missing')
    helpers = runpy.run_path(str(Path(__file__).with_name('smoke-x86-mini.py')))
    helpers['check_disk'](image, record)
    boots = info['qemu_boots']
    expected = [('raw', 'sata', 'ps2', False), ('raw', 'usb', 'serial', False),
                ('raw', 'usb', 'serial', True)]
    if len(boots) == 5:
        expected += [('vmdk', 'sata', 'ps2', False), ('vdi', 'sata', 'ps2', False)]
    if [(b['format'], b['transport'], b['input'], b['modified_copy']) for b in boots] != expected:
        raise ValueError('missing or reordered boot cases')
    tokens = [b['token'] for b in boots]
    if len(set(tokens)) != len(tokens) or not all(re.fullmatch('[0-9a-f]{10}', t) for t in tokens):
        raise ValueError('invalid or repeated challenge')
    required = {'serial.log', 'changed.log'}
    for b in boots:
        if b['input'] == 'ps2':
            prefix = '' if b['format'] == 'raw' else b['format'] + '/'
            required.update(prefix + f for f in ('boot.ppm', 'shell.ppm', 'scroll.ppm', 'window.log'))
    if require_storage and info['schema'] != 2:
        raise ValueError('storage evidence required')
    if info['schema'] == 2:
        token = info['storage_token']
        if not re.fullmatch('[a-f0-9]{12}', token):
            raise ValueError('invalid data challenge')
        required.update(('' if b['format'] == 'raw' else b['format'] + '/') + 'data.ppm'
                        for b in boots if b['input'] == 'ps2')
        proof = {
            'save': [f'echo {token} > /data/note', 'upper test >> /data/note',
                     f'cat /data/note\n{token}\nTEST', 'ls /data\nnote'],
            'recover': ['storage\n/data: persistent', f'cat /data/note\n{token}\nTEST',
                        'upper > /data/note', 'status\n2', f'cat /data/note\n{token}\nTEST'],
            'fallback': [f'cat /data/note\n{token}', 'rm /data/note'],
            'removed': ['ls /data', 'cat /data/note\ndata: operation failed'],
            'both-bad': ['storage\n/data: I/O error', 'echo new > /data/note\ndata: operation failed'],
            'wrong-serial': ['storage\n/data: RAM only', 'cat /data/note\nhi'],
            'wrong-header': ['storage\n/data: RAM only', 'cat /data/note\nhi'],
        }
        required.update(f'data/{name}.log' for name in proof)
        required.update(('data/window-write.ppm','data/window-read.ppm'))
    with zipfile.ZipFile(evidence) as z:
        if (len(z.namelist()) != len(required) or set(z.namelist()) != required
                or set(info['evidence']) != required):
            raise ValueError('incomplete or duplicate evidence')
        for item in z.infolist():
            if item.file_size > 32 * 1024**2:
                raise ValueError('oversized evidence item')
            if hashlib.sha256(z.read(item)).hexdigest() != info['evidence'][item.filename]:
                raise ValueError(f'bad evidence digest: {item.filename}')
        if info['schema'] == 2:
            for phase in ('write', 'read'):
                rows = ['mini> storage', '/data: persistent']
                if phase == 'write':
                    rows += ['mini> echo '+token+' > /data/n', 'mini> upper persistent >> /data/n']
                # The live window check includes the solid cursor after the prompt.
                ink = helpers['GOP']['DEFAULT_INK']
                rows += ['mini> cat /data/n', token, 'PERSISTENT', [(b'mini> ', ink), (None, ink)]]
                if not helpers['pixels'](z.read('data/window-'+phase+'.ppm'), rows):
                    raise ValueError('persistent window challenge mismatch: '+phase)
            for case, commands in proof.items():
                log = z.read(f'data/{case}.log').replace(b'\r', b'')
                if log.count(b'X86 EFI user pages RX+RW-NX ok\n') != 1:
                    raise ValueError(f'{case}: wrong boot count')
                for command in commands:
                    marker = ('mini> ' + command + '\n').encode('ascii')
                    _, found, log = log.partition(marker)
                    if not found or not log.startswith(b'mini> '):
                        raise ValueError(f'{case}: missing storage receipt {command!r}')
        for name, index in [('serial.log', 1), ('changed.log', 2)]:
            log = z.read(name).replace(b'\r', b'')
            token = tokens[index].encode('ascii')
            markers = [b'X86 EFI user pages RX+RW-NX ok\n', b'BerryOS x86_64 | mini shell | type help\n']
            if index == 1:
                markers += [b'mini> upper\nusage: upper TEXT\nmini> status\n2\n',
                            b'mini> /bin/upper abc'+token+b'\nABC'+token.upper()+b'\nmini> status\n0\n',
                            b'mini> /bin/echo '+token+b'\n'+token+b'\nmini> ']
            else:
                markers += [b'mini> upper '+token+b'\nprogram missing or invalid\nmini> status\n127\n',
                            b'mini> echo '+token+b'\n'+token+b'\nmini> status\n0\n']
            markers.append(b'X86 EFI mini shell exited\n')
            if log.count(markers[0]) != 1:
                raise ValueError('unexpected boot count')
            for marker in markers:
                _, found, log = log.partition(marker)
                if not found:
                    raise ValueError(f'{name}: missing ordered result {marker!r}')
    print(f'PASS: {len(boots)} boot cases, {len(required)} evidence files, {info["image_sha256"]}')



def verify_static(image, record, manifest=None):
    facts = check_image(image, record, manifest)
    receipt = {
        "schema": "berry.x86-static-gate.v1",
        "static": facts,
        "runtime_boot": "NOT_PROVEN",
        "qemu_input": "NOT_RUN",
        "persistence": "NOT_PROVEN",
    }
    print(json.dumps(receipt, sort_keys=True))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    parser.add_argument('--require-storage', action='store_true')
    parser.add_argument('--release-record', type=Path)
    parser.add_argument('--manifest-only', action='store_true',
                        help='check only static x86 image bytes; never reads QEMU evidence or fonts')
    parser.add_argument('--manifest', type=Path,
                        help='optional berry.x86-static-gate.v1 component manifest JSON')
    args = parser.parse_args()
    root = args.directory
    from release_assets import resolve
    names, _ = resolve(root, 'preview')
    if args.manifest_only:
        if args.release_record is None:
            parser.error('--manifest-only requires --release-record')
        record = json.loads(args.release_record.read_text())
        manifest = json.loads(args.manifest.read_text()) if args.manifest else None
        verify_static(root / names['berryos-x86_64-shell-preview.img'], record, manifest)
    else:
        verify(root / names['berryos-x86_64-shell-preview.img'], root / names['x86-shell-receipt.json'],
               root / names['x86-shell-evidence.zip'],
               json.loads(args.release_record.read_text()) if args.release_record else None, args.require_storage)
