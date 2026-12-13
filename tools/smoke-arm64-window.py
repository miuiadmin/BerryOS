#!/usr/bin/env python3
"""Opt-in Apple Silicon Parallels test of a raw ARM64 Shell disk.

Uses a fresh, isolated VM and a byte-identical preallocated copy. No serial
input or guest agent. With --no-serial, inspect after.png manually; this mode
is NOT an automated pass. Needs prlctl and prl_disk_tool on PATH.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import time


KEYS = {key: n for start, row in ((2, '1234567890-='), (16, 'qwertyuiop'),
                                (30, 'asdfghjkl'), (44, 'zxcvbnm'),
                                (57, ' '), (28, '\n'), (14, '\b'))
        for n, key in enumerate(row, start)}


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def run(*argv):
    return subprocess.run(list(map(str, argv)), check=True, text=True,
                          stdout=subprocess.PIPE, timeout=60).stdout.strip()


def verify(log, token):
    trace = log.replace(b'\r', b'')
    if trace.count(b'BerryOS boot ') != 1 or any(marker in trace for marker in (
            b'=== EXCEPTION', b'VER mix', b'PWRT tick', b'kernel panic', b'xhci: poll status')):
        raise ValueError('boot count, guest exception, mixed build or noisy console')
    for marker in (b'boot variant=shell', b'xhci: HID console ready', b'eco: VER ok',
                   b'bsh> ', b'\nbsh is /bin/bsh\nbsh> ', b'\nguifbd not found\nbsh> ',
                   b'\n' + token.encode('ascii') + b'\nbsh> ', b'\nmem: total=', b'\nbsh> '):
        _, found, trace = trace.partition(marker)
        if not found:
            raise ValueError(f'missing ordered output: {marker!r}')


def smoke(source, output, no_serial, ring_wrap):
    name = 'berry-kbd-' + secrets.token_hex(8)
    lab = output.resolve() / name
    lab.mkdir(parents=True, mode=0o700)
    print('Evidence:', lab, flush=True)
    disk = lab / 'copy.hdd'
    vm = lab / (name + '.pvm')
    log = lab / 'serial.log'
    token = 'win-' + secrets.token_hex(4)
    size = source.stat().st_size
    sha = digest(source)
    if not source.is_file() or size != 81 * 1024**2:
        raise ValueError('expected the 81 MiB ARM64 GPT Shell raw disk')
    (lab / 'input.json').write_text(json.dumps({
        'sha256': sha, 'bytes': size, 'token': token, 'serial': 'none' if no_serial else 'output-file',
    }, indent=2))
    run('prl_disk_tool', 'create', '--hdd', disk, '--size', '81M', '--alloc-policy', 'prealloc')
    part, = disk.glob('*.hds')
    if not part.is_file() or part.is_symlink() or part.stat().st_size != size:
        raise ValueError('not a flat preallocated Parallels extent')
    with source.open('rb') as src, part.open('r+b') as dst:
        shutil.copyfileobj(src, dst)

    def ctl(action, *args):
        return run('prlctl', action, name, *args)

    ctl('create', '--ostype', 'linux', '--no-hdd', '--dst', lab)
    if not vm.is_dir() or vm.is_symlink():
        raise ValueError(f'unexpected VM path; inspect {name}')
    try:
        ctl('set', '--cpus', '1', '--memsize', '1024', '--isolate-vm', 'on')
        ctl('set', '--device-set', 'net0', '--disable')
        ctl('set', '--device-add', 'hdd', '--image', disk, '--type', 'plain', '--iface', 'sata')
        ctl('set', '--device-bootorder', 'hdd0')
        if not no_serial:
            log.touch()
            ctl('set', '--device-set', 'serial0', '--output', log, '--enable', '--connect')
        if digest(part) != sha:
            raise ValueError('raw bytes changed during disk attachment')
        ctl('start')
        if no_serial:
            time.sleep(6)
        else:
            end = time.monotonic() + 40
            while b'bsh> ' not in log.read_bytes():
                if time.monotonic() > end:
                    raise TimeoutError('waiting for the guest prompt')
                time.sleep(0.2)
        ctl('capture', '--file', lab / 'before.png')

        def type_command(line):
            # A fresh prlctl per key can lose events even at the firmware's
            # pre-EBS ConIn. Submit one batch of the same scan codes per line.
            # This is a virtual keyboard endpoint, never a serial write.
            events = [{'scancode': KEYS[key], 'delay': 45} for key in line + '\n']
            subprocess.run(['prlctl', 'send-key-event', name, '--json'],
                           input=json.dumps(events), text=True, check=True, timeout=30)
            time.sleep(0.2)

        if ring_wrap:
            # 9 * 25 keystrokes plus releases traverse the 255-TRB input ring
            # and 256-entry event ring. Require each random result separately.
            tests = []
            for i in range(9):
                value = 'loop-' + str(i) + '-' + secrets.token_hex(4)
                tests.append(('run echo ' + value, value))
            tests.append(('run echo tezz\b\bst', 'test'))
            for cmd, value in tests:
                start = log.stat().st_size
                type_command(cmd)
                end = time.monotonic() + 5
                while b'\n' + value.encode('ascii') + b'\nbsh> ' not in log.read_bytes()[start:].replace(b'\r', b''):
                    if time.monotonic() > end:
                        raise ValueError('missing keyboard loop output: ' + value)
                    time.sleep(0.1)
            ctl('capture', '--file', lab / 'wrap.png')
        for line in ('clear', 'type bsh', 'type guifbd', 'run echo ' + token, 'free'):
            type_command(line)
        time.sleep(0.5)
        ctl('capture', '--file', lab / 'after.png')
        print('Expected standalone output:', token, 'SHA256:', sha)
        if no_serial:
            print('Manual check only: open after.png and verify the challenge, free and prompt.')
        else:
            verify(log.read_bytes(), token)
            print('PASS: window keyboard commands, output-only serial witness. Inspect after.png.')
    finally:
        if re.search(r'\b(running|paused)\b', ctl('status'), re.I):
            ctl('stop', '--kill')
        if not re.search(r'\bstopped\b', ctl('status'), re.I):
            raise RuntimeError(f'check state of test VM {name} before removing it')
        ctl('delete')
        if disk.is_dir() and not disk.is_symlink():
            shutil.rmtree(disk)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('image', type=Path)
    parser.add_argument('--out', type=Path, default=Path('out/keyboard'))
    parser.add_argument('--no-serial', action='store_true', help='manual screenshot-only check')
    parser.add_argument('--ring-wrap', action='store_true', help='exercise two ring boundaries and backspace')
    args = parser.parse_args()
    if args.ring_wrap and args.no_serial:
        parser.error('--ring-wrap needs the output-only serial witness')
    smoke(args.image.resolve(strict=True), args.out, args.no_serial, args.ring_wrap)
