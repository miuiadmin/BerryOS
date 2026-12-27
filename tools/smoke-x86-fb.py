#!/usr/bin/env python3
"""Prove the x86 exec GOP face on the ordinary product disk, not a GUI boot."""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import runpy
import select
import subprocess
import tempfile
import time

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
IMAGE = ROOT / 'out/products/x86-headless/berryos-x86-headless.img'
TD = ROOT / 'cargo-target/x86-headless'
SCHEMA = 'berry.x86-fb.v1'
STUB = '__berry_x86_guest_fb'
SPAWN = '__berry_x86_guest_spawn_capture'
RGB = bytes.fromhex('20c878')
TEST = b'fbtest: kernel bottom-right 16x16 rgb=#20c878 readback=ok\n'
PROMPT = b'bsh> '


def geometry(line: bytes) -> dict:
    match = re.fullmatch(rb'fbinfo: gop width=(\d+) height=(\d+) stride=(\d+) '
                         rb'format=(RGBX|BGRX) size=(\d+) access=ro\n', line)
    if not match:
        raise ValueError(f'missing read-only GOP geometry: {line!r}')
    width, height, stride, fmt, size = match.groups()
    w, h, s, n = map(int, (width, height, stride, size))
    if not (640 <= w <= s <= 4096 and 200 <= h <= 2160 and
            (s * h * 4 + 4095) // 4096 * 4096 <= n < 1 << 64):
        raise ValueError('GOP bounds/stride/aperture mismatch')
    return dict(width=w, height=h, stride=s, format=fmt.decode(), size=n)


def check_pixels(info: dict, before: bytes, after: bytes) -> None:
    """QMP P6 is tightly packed RGB even when the guest scanout has padding."""
    w, h = info['width'], info['height']
    header = f'P6\n{w} {h}\n255\n'.encode()
    for image in (before, after):
        if not image.startswith(header) or len(image) != len(header) + 3 * w * h:
            raise ValueError('invalid P6 geometry or length')
    for y in range(h - 16, h):
        i = len(header) + 3 * (y * w + w - 16)
        if after[i:i+48] != RGB * 16 or any(before[j:j+3] == RGB for j in range(i, i+48, 3)):
            raise ValueError('not all 256 corner pixels changed to #20c878')
        if after[i-3:i] != before[i-3:i]:
            raise ValueError('swatch changed its left neighbour')
    i = len(header) + 3 * ((h - 16) * w - 16)
    if after[i:i+48] != before[i:i+48]:
        raise ValueError('swatch changed its upper neighbour')


def page_address(word: int, leaf: bool) -> int:
    # Every level must be present, user, RO and NX. No huge leaf or WB alias.
    flags = (1 << 63) | (0x1d if leaf else 5)
    if word & ((1 << 63) | 0xfff) & ~0x20 != flags:  # hardware Accessed varies
        raise ValueError('wrong GOP page permissions or device attributes')
    return word & 0x000ffffffffff000


def inspect_mapping(request, info: dict | None) -> None:
    """Observe the active page tables via QMP, independently of bsh's RO claim."""
    def hmp(cmd):
        return request('human-monitor-command', {'command-line': cmd})

    def entry(table, index):
        dump = hmp(f'xp /1gx {table + 8 * index:#x}')
        match = re.fullmatch(r'\s*[\da-fA-F]+:\s*0x([\da-fA-F]+)\s*', dump)
        if not match:
            raise ValueError(f'bad QMP page entry: {dump!r}')
        return int(match[1], 16)

    cr3 = re.search(r'\bCR3=([\da-fA-F]+)', hmp('info registers'))
    if not cr3:
        raise ValueError('no guest CR3')
    root = entry(int(cr3[1], 16) & ~4095, 255)
    if info is None:
        if root & 4:
            raise ValueError('unexpected user grant outside framebuffer session')
        return
    pdpt = page_address(root, False)
    pd = page_address(entry(pdpt, 0), False)
    last = (info['stride'] * info['height'] * 4 - 1) // 4096

    def page(index):
        pt = page_address(entry(pd, index // 512), False)
        return page_address(entry(pt, index % 512), True)

    if page(last) != page(0) + 4096 * last:
        raise ValueError('scanout endpoints not linear')
    table, offset = divmod(last + 1, 512)
    next_word = entry(pd, table)
    if offset:
        next_word = entry(page_address(next_word, False), offset)
    if next_word & 1:
        raise ValueError('user alias extends past the scanout')


def exercise(B, P, vm, log, qmp, screen):
    window = screen is not None
    deadline = time.monotonic() + 150
    data = b''

    def respond(cmd=b''):
        nonlocal data
        previous = B['body'](data)
        if cmd:
            if window:
                B['GOP']['send_keyboard'](qmp, cmd)
            else:
                vm.stdin.write(cmd + b'\n')
                vm.stdin.flush()
        while True:
            left = deadline - time.monotonic()
            if left <= 0 or not select.select([vm.stdout], [], [], left)[0]:
                raise RuntimeError(f'timeout waiting for prompt after {cmd!r}: {data[-200:]!r}')
            chunk = os.read(vm.stdout.fileno(), 8192)
            log.write(chunk)
            data += chunk
            if not chunk or len(data) > 262144:
                raise RuntimeError('truncated or oversized boot')
            response = B['body'](data)[len(previous):]
            if response.endswith(PROMPT):
                B['require_halt'](qmp)
                prefix = cmd + b'\n' if cmd else b''
                if not response.startswith(prefix):
                    raise ValueError(f'wrong command echo: {response!r}')
                return response[len(prefix):-len(PROMPT)]

    def inspect(info=None):
        B['GOP']['qmp_session'](qmp, lambda req: inspect_mapping(req, info))

    def capture(name):
        path = screen.with_name(name)
        B['GOP']['qmp_session'](qmp, lambda req: req('screendump', {'filename': str(path.absolute())}))
        return B['pixels'](path)

    if respond() != B['dialogue']([], window).removesuffix(PROMPT) + P['MOTD']:
        raise ValueError('unexpected product boot transcript')
    inspect()
    if not window:
        for cmd in (b'fbinfo', b'fbtest'):
            if respond(cmd) != b'bsh: ' + cmd + b': GOP framebuffer unavailable (-6)\n':
                raise ValueError('no-GOP command failed open')
        inspect()
        return None
    info = geometry(respond(b'fbinfo'))
    inspect(info)
    if respond(b'true'):
        raise ValueError('unexpected manifest child response')
    inspect(info)  # restored after a window swap
    before = capture('before.ppm')
    if respond(b'fbtest') != TEST:
        raise ValueError('missing kernel diagnostic or CPL3 readback')
    after = capture('after.ppm')
    check_pixels(info, before, after)
    inspect(info)
    if respond(b'exit 7') != P['SESSION_TAIL'] + P['MOTD']:
        raise ValueError('failed session teardown')
    inspect()  # no alias in a fresh session
    return info


def smoke(output: Path) -> None:
    B = runpy.run_path(str(TOOLS / 'smoke-bsh-input.py'))
    P = runpy.run_path(str(TOOLS / 'smoke-x86-headless-product.py'))
    code, variables = runpy.run_path(str(TOOLS / 'smoke-dev-loop.py'))['ovmf']()
    if not IMAGE.is_file():
        subprocess.run(['just', 'image-product', 'x86-headless'], cwd=ROOT, check=True,
                       env={**os.environ, 'CARGO_TARGET_DIR': str(TD.parent)})
    subprocess.run(['just', 'verify-product-image', 'x86-headless'], cwd=ROOT, check=True)
    children, _ = P['archive_children'](IMAGE, None)
    if children['bsh'] != P['sha256_file'](TD / 'x86_64-unknown-linux-musl/release/bsh'):
        raise ValueError('bsh source differs from product')
    symbols = P['load_symbols'](TD / 'bsh.map', (*B['SYMBOLS'], STUB, SPAWN))

    def validate(symbols, pcs):
        fb, spawn = symbols[STUB], symbols[SPAWN]
        expected = [fb, spawn, fb] if window else [fb, fb]
        if [pc for pc in pcs if pc in (fb, spawn)] != expected:
            raise ValueError('wrong framebuffer request/window-swap trace')

    output.mkdir(parents=True)
    for window, name in [(False, 'headless.log'), (True, 'console.log')]:
        with tempfile.TemporaryDirectory(prefix='berry-fb-', dir='/tmp') as work:
            info, _ = B['boot'](Path(work), code, variables, IMAGE, output / name, symbols, window,
                                drive_guest=lambda *args: exercise(B, P, *args), validate=validate)
    files = ('headless.log', 'console.log', 'before.ppm', 'after.ppm')
    receipt = dict(schema=SCHEMA, status='PASS', evidence='sim', topology='OVMF/q35/TCG',
                   image_sha256=P['sha256_file'](IMAGE), gop_present=True, **info,
                   stride_unit='pixels', user_mapping='read-only NX', writer='kernel',
                   no_gop='ENXIO', revoked_on_exit=True, corner='bottom-right',
                   rgb='#20c878', changed_pixels=256, readback='CPL3',
                   sha256={f: P['sha256_file'](output / f) for f in files},
                   NOT_PROVEN=['x86_input', 'x86_gui_services', 'desktop_form', 'real_hardware'])
    record = json.dumps(receipt, sort_keys=True, indent=2)
    (output / 'receipt.json').write_text(record + '\n', encoding='utf-8')
    print(record)


def self_test() -> None:
    def reject(fn, *args):
        try:
            fn(*args)
        except ValueError:
            return
        raise AssertionError(f'{fn.__name__} accepted a mutation')

    line = b'fbinfo: gop width=640 height=200 stride=768 format=BGRX size=614400 access=ro\n'
    info = geometry(line)
    geometry(line.replace(b'BGRX', b'RGBX'))
    for bad in (b'', line * 2, line.replace(b'BGRX', b'BLT'), line.replace(b'ro', b'rw'),
                line.replace(b'768', b'639'), line.replace(b'614400', b'614399')):
        reject(geometry, bad)
    before = b'P6\n640 200\n255\n' + bytes(640 * 200 * 3)
    after = bytearray(before)
    for y in range(16):
        i = len(after) - (640 * y + 16) * 3
        after[i:i+48] = RGB * 16
    check_pixels(info, before, after)
    for bad in (before, after[:-1], after + b'x', after.replace(b'640', b'641'),
                after.replace(RGB, RGB[::-1], 1)):
        reject(check_pixels, info, before, bad)
    reject(check_pixels, info, after, after)
    after[-49] = 1
    reject(check_pixels, info, before, after)
    leaf = (1 << 63) | 0x4000001d
    page_address(leaf | 0x20, True)
    for bit in (0, 1, 2, 3, 4, 7, 63):
        reject(page_address, leaf ^ (1 << bit), True)
    print('x86-fb self-test: PASS (geometry, padded stride, P6 changes, RO/NX/MMIO)')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument('--self-test', action='store_true')
    group.add_argument('--output', type=Path, help='new evidence directory')
    args = parser.parse_args()
    if args.self_test:
        self_test()
    else:
        smoke(args.output)
