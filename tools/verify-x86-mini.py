#!/usr/bin/env python3
"""Verify a mini-shell evidence set against a raw x86 disk. No QEMU needed."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import runpy
import zipfile


def verify(image, receipt, evidence, record=None):
    info = json.loads(receipt.read_text())
    if info.get('schema') != 1 or info.get('arch') != 'x86_64' or info.get('variant') != 'mini-shell-preview':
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
    with zipfile.ZipFile(evidence) as z:
        if (len(z.namelist()) != len(required) or set(z.namelist()) != required
                or set(info['evidence']) != required):
            raise ValueError('incomplete or duplicate evidence')
        for item in z.infolist():
            if item.file_size > 32 * 1024**2:
                raise ValueError('oversized evidence item')
            if hashlib.sha256(z.read(item)).hexdigest() != info['evidence'][item.filename]:
                raise ValueError(f'bad evidence digest: {item.filename}')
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


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    parser.add_argument('--release-record', type=Path)
    args = parser.parse_args()
    root = args.directory
    verify(root / 'berryos-x86_64-shell-preview.img', root / 'x86-shell-receipt.json',
           root / 'x86-shell-evidence.zip',
           json.loads(args.release_record.read_text()) if args.release_record else None)
