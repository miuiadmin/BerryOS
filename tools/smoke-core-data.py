#!/usr/bin/env python3
"""Cold-boot an ARM64 Core IMG with independent firmware variables on every boot."""
import argparse
import json
import os
import re
from pathlib import Path
import secrets
import select
import subprocess
import tempfile
import time

from core_data import command, create, firmware, sha, validate
from imgledger import fat_files, LedgerError


def command_echo(raw, cmd):
    # The kernel can log between two echoed input bytes. Match only the
    # documented scheduler lines here, never normalize the guest replies.
    raw = raw.replace(b'\r', b'')
    clean = re.sub(rb'intent: (?:hop(?: budget)?|chain budget) cap \((?:send|recv)\)\n', b'', raw)
    return cmd.encode('ascii') in clean.splitlines()


def cold_boot(image, data, code, log, tests):
    with tempfile.TemporaryDirectory() as tmp, log.open('xb') as output:
        args = command(image, data, code, Path(tmp) / 'vars.fd')
        proc = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT)
        try:
            for cmd, expected in [('', ['boot variant=shell']), *tests]:
                if cmd:
                    proc.stdin.write(cmd.encode('ascii') + b'\r')
                    proc.stdin.flush()
                end = time.monotonic() + 150
                buf = bytearray()
                while b'bsh> ' not in buf:
                    if time.monotonic() > end:
                        raise TimeoutError(f'{log}: waiting for {cmd!r}')
                    if not select.select([proc.stdout], [], [], 1)[0]:
                        continue
                    chunk = os.read(proc.stdout.fileno(), 8192)
                    if not chunk:
                        raise RuntimeError(f'{log}: stopped during {cmd!r}')
                    output.write(chunk)
                    output.flush()
                    buf.extend(chunk)
                lines = bytes(buf).replace(b'\r', b'').splitlines()
                if not cmd:
                    if data is not None and b'BLKD ok n=512' not in lines:
                        raise ValueError(f'{log}: no verified block device')
                    if data is None and b'BLKD ok n=512' in lines:
                        raise ValueError(f'{log}: unexpected block device')
                elif not command_echo(bytes(buf), cmd):
                    raise ValueError(f'{log}: command echo mismatch for {cmd}')
                for item in expected:
                    if item.encode() not in lines:
                        raise ValueError(f'{log}: missing standalone reply {item!r}')
                if not expected and b'bsh:' in buf:
                    raise ValueError(f'{log}: failed command {cmd}')
                if any(m in buf for m in (b'KERNEL PANIC', b'=== EXCEPTION', b'VER mix')):
                    raise ValueError(f'{log}: guest error')
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
            proc.stdin.close()
            proc.stdout.close()
    if data is not None:
        validate(data)
    print('PASS', log.name, flush=True)


def smoke(image, code, folder, mib=16):
    folder.mkdir(parents=True, exist_ok=False)
    initial = sha(image)
    data = folder / 'core-data.img'
    create(data, mib=mib)
    first, second = [secrets.token_hex(8) for _ in range(2)]
    missing = ['bsh: cat: NOTE.TXT: not found']
    cases = [
        ('write', data, [('cat NOTE.TXT', missing), ('run echo '+first+' > NOTE.TXT', []),
                         ('cat NOTE.TXT', [first])], first + '\n'),
        ('no-disk', None, [('cat NOTE.TXT', missing), ('run echo transient > NOTE.TXT', []),
                           ('cat NOTE.TXT', ['transient'])], first + '\n'),
        ('append', data, [('cat NOTE.TXT', [first]), ('run echo '+second+' >> NOTE.TXT', []),
                          ('cat NOTE.TXT', [first, second])], first + '\n' + second + '\n'),
        ('overwrite', data, [('cat NOTE.TXT', [first, second]), ('run echo replacement > NOTE.TXT', []),
                             ('cat NOTE.TXT', ['replacement'])], 'replacement\n'),
        ('remove', data, [('cat NOTE.TXT', ['replacement']), ('rm NOTE.TXT', []),
                          ('cat NOTE.TXT', missing)], None),
        ('reopen', data, [('cat NOTE.TXT', missing), ('ls', [])], None),
    ]
    history = []
    for name, attached, commands, expected in cases:
        log = folder / (name + '.log')
        before = sha(data)
        cold_boot(image, attached, code, log, commands)
        if sha(image) != initial or (attached is None and before != sha(data)):
            raise ValueError('boot disk or detached data disk was modified')
        try:
            content = fat_files(data, ('/NOTE.TXT',))['/NOTE.TXT'].decode('ascii')
        except LedgerError as exc:
            if '镜像内无文件 /NOTE.TXT' not in str(exc):
                raise
            content = None
        if content != expected:
            raise ValueError(f'{name}: host FAT readback {content!r}, expected {expected!r}')
        history.append(dict(phase=name, attached=attached is not None, log_sha256=sha(log),
                            data_sha256=sha(data), host_readback=content))
    result = dict(schema=1, raw_sha256=initial, firmware_sha256=sha(code), boots=history)
    (folder / 'receipt.json').write_text(json.dumps(result, indent=2) + '\n')
    print('PASS: six fresh QEMU processes, raw unchanged:', initial, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('image', type=Path)
    parser.add_argument('--code', type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--size-mib', type=int, default=16)
    args = parser.parse_args()
    smoke(args.image, firmware(args.code), args.output, args.size_mib)
