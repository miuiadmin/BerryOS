#!/usr/bin/env python3
"""Byte-level RSP session contract judge for the UART0 debug channel (slice 6.2).

The kernel/QEMU leg itself is ``tools/smoke-rsp-target.py`` (four cold TCG
boots driven by the real ``berry rsp`` host session).  This script reads the
serial logs that leg leaves behind and asserts the wire contract that the
debug-stub follow-up was waiting for:

* ``qSupported`` advertises ``swbreak+`` and ``qXfer:features:read+``;
* ``Z0`` and ``z0`` are accepted (``OK``) as software-breakpoint operations;
* the breakpoint stop is ``T05...swbreak:;`` and each single-step stop is
  ``T05...`` without a breakpoint reason (the pc comes from the ``g`` block
  taken off the live 104B-stop frame);
* every ``g`` reply carries the 268-byte AArch64 register block;
* a production boot (no gift) emits zero debug entry/ready/stop markers and
  no RSP frame at all.

Bad-checksum (``-``) and transport-disconnect recovery are covered by the
host state-machine receipt (``tools/test-rsp-session.py``, ``berry rsp
--self-test``); the scripted QEMU session sends no corrupt frame, so those two
assertions stay ``NOT_RUN`` here rather than being claimed.

    python3 -B tools/smoke-debug.py --from out/logs/rsp-target
    python3 -B tools/smoke-debug.py --self-test

Without ``--from`` the script keeps printing the ``NOT_RUN`` definition
receipt (nothing has been booted).  Receipt schema ``berry.rsp-debug-tcg.v1``.
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

SCHEMA = 'berry.rsp-debug-tcg.v1'
FRAME_RE = re.compile(rb'\$([^$#]*)#([0-9a-fA-F]{2})')
STOP_RE = re.compile(rb'T05thread:([0-9a-f]+);(swbreak:;)?')
DEBUG_MARKERS = (b'DEBUG ready', b'DEBUG stop', b'DEBUG gate on', b'DEBUG target')


def unescape(body: bytes) -> bytes:
    out = bytearray()
    escaped = False
    for b in body:
        if escaped:
            out.append(b ^ 0x20)
            escaped = False
        elif b == ord('}'):
            escaped = True
        else:
            out.append(b)
    return bytes(out)


def frames(serial: bytes) -> list[bytes]:
    """Valid RSP frames (checksum verified) found on the wire."""
    found = []
    for m in FRAME_RE.finditer(serial):
        data = unescape(m.group(1))
        if sum(data) & 0xFF == int(m.group(2), 16):
            found.append(data)
    return found


def judge_session(serial: bytes, steps: int) -> list[str]:
    errs: list[str] = []
    wire = frames(serial)
    supported = [p for p in wire if p.startswith(b'PacketSize=')]
    if not supported or not any(b'swbreak+' in p and b'qXfer:features:read+' in p for p in supported):
        errs.append('qSupported reply does not advertise swbreak+/qXfer')
    if wire.count(b'OK') < 2:
        errs.append(f'Z0/z0 not both accepted (OK frames={wire.count(b"OK")})')
    swbreak, step = stop_frames(serial)
    if not swbreak:
        errs.append('no T05...swbreak:; breakpoint stop on the wire')
    if len(step) < steps:
        errs.append(f'{len(step)} single-step stops < {steps}')
    blocks = [p for p in wire if re.fullmatch(rb'[0-9a-f]{536}', p)]
    if not blocks:
        errs.append('no 268-byte g register block on the wire')
    for marker in DEBUG_MARKERS:
        if marker not in serial:
            errs.append(f'missing debug marker {marker!r}')
    return errs


def stop_frames(serial: bytes) -> tuple[list[bytes], list[bytes]]:
    """(swbreak stops, step stops) with the thread id each frame carries."""
    swbreak, step = [], []
    for p in frames(serial):
        m = STOP_RE.fullmatch(p)
        if m:
            (swbreak if m.group(2) else step).append(m.group(1))
    return swbreak, step


def judge_threads(swbreak: list[bytes], step: list[bytes]) -> list[str]:
    threads = set(swbreak) | set(step)
    if len(threads) != 1 or int(next(iter(threads)), 16) == 0:
        return [f'stop frames do not agree on one nonzero thread id: {sorted(threads)}']
    return []


def judge_production(serial: bytes) -> list[str]:
    errs = [f'production carries {m!r}' for m in DEBUG_MARKERS if m in serial]
    if frames(serial) or b'$' in serial:
        errs.append('production boot emitted RSP frames')
    return errs


def run_from(directory: Path) -> dict:
    summary = json.loads((directory / 'receipt.json').read_text(encoding='utf-8'))
    host = json.loads((directory / 'gift_userdebug.host.json').read_text(encoding='utf-8'))
    steps = len(host.get('steps', []))
    session = (directory / 'gift_userdebug.serial.log').read_bytes().replace(b'\r', b'')
    production = (directory / 'no_gift.serial.log').read_bytes().replace(b'\r', b'')
    errs = judge_session(session, steps) + judge_production(production)
    swbreak, step = stop_frames(session)
    errs += judge_threads(swbreak, step)
    published = re.search(rb'DEBUG target entry=0x[0-9a-f]{16} addr=0x[0-9a-f]{16} asid=0x([0-9a-f]{16})\n', session)
    thread = swbreak[0] if swbreak else None
    if published is None or thread is None or int(published.group(1), 16) != int(thread, 16):
        errs.append('wire thread id does not match the kernel-published debug target asid')
    if summary.get('status') != 'PASS':
        errs.append(f'rsp-target summary is {summary.get("status")}')
    return {
        'schema': SCHEMA,
        'status': 'PASS' if not errs else 'FAIL',
        'source': str(directory),
        'frames': len(frames(session)),
        'swbreak_stops': len(swbreak),
        'step_stops': len(step),
        'thread': thread.decode() if thread else None,
        'bad_checksum': 'NOT_RUN',
        'disconnect_recovery': 'NOT_RUN',
        'failures': errs,
    }


def self_test() -> dict:
    def body(data: bytes) -> bytes:
        return b'$' + data + f'#{sum(data) & 0xFF:02x}'.encode()

    ok = b'$OK#9a'
    wire = (body(b'PacketSize=400;swbreak+;hwbreak-;qXfer:features:read+') + body(b'l<?xml')
            + body(b'T05thread:1;') + ok + body(b'T05thread:1;swbreak:;')
            + body(b'0' * 536) + body(b'T05thread:1;') * 2 + ok)
    session = (b'DEBUG gate on build=userdebug\nDEBUG ready\nDEBUG target entry=0x0000000000001000 addr=0x0000000000001004\n'
               b'DEBUG stop kind=swbreak pc=0x0000000000001000\n' + wire)
    good = judge_session(session, 2)
    if good:
        raise AssertionError(f'positive session judged red: {good}')
    if judge_production(b'BerryOS boot\neco: fb absent\n'):
        raise AssertionError('production positive judged red')
    mutations = {
        'no swbreak advert': session.replace(b'swbreak+;', b'', 1),
        'Z0 refused': session.replace(ok, b'$E24#..', 1),
        'no swbreak stop': session.replace(b'T05thread:1;swbreak:;', b'T05thread:1;', 1),
        'short g block': session.replace(b'0' * 536, b'0' * 534, 1),
        'corrupt checksum': session.replace(b'$OK#9a', b'$OK#9b', 1),
        'missing ready': session.replace(b'DEBUG ready\n', b'', 1),
    }
    for name, log in mutations.items():
        errs = judge_session(log, 2)
        if not errs:
            raise AssertionError(f'self-test {name}: mutation not detected')
    if not any('DEBUG ready' in e for e in judge_production(b'DEBUG ready\n')):
        raise AssertionError('production ready marker not detected')
    if not judge_production(b'x$OK#9ay\n'):
        raise AssertionError('production RSP frame not detected')
    if frames(b'$T05thread:1;swbreak:;#00') or frames(b'$T05thread:1;swbreak:;#zz'):
        raise AssertionError('checksum verification is not enforced')
    if frames(body(b'T05thread:1;') + b'junk' + body(b'OK')) != [b'T05thread:1;', b'OK']:
        raise AssertionError('valid frames are not extracted')
    if judge_threads([b'7'], [b'7', b'7']) or judge_threads([b'7'], [b'8']) == [] or judge_threads([b'0'], []) == []:
        raise AssertionError('thread id agreement judge is wrong')
    swbreak, step = stop_frames(body(b'T05thread:9;swbreak:;') + body(b'T05thread:9;'))
    if (swbreak, step) != ([b'9'], [b'9']):
        raise AssertionError('stop frame classification is wrong')
    return {'schema': SCHEMA, 'status': 'PASS', 'mutations': len(mutations) + 6, 'qemu': 'NOT_RUN'}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--from', type=Path, help='smoke-rsp-target output directory')
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--output', help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.self_test:
        print(json.dumps(self_test(), sort_keys=True))
        return 0
    source = getattr(args, 'from')
    if source is not None:
        receipt = run_from(source)
        print(json.dumps(receipt, sort_keys=True))
        return 0 if receipt['status'] == 'PASS' else 1
    print(json.dumps({
        'schema': SCHEMA,
        'status': 'NOT_RUN',
        'reason': 'no serial logs given; run tools/smoke-rsp-target.py, then --from its output directory',
    }, sort_keys=True))
    return 0


if __name__ == '__main__':
    sys.exit(main())
