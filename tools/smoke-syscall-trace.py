#!/usr/bin/env python3
"""ARM64 self trace: real shell/gift, bounded dump, host #393 decoder only."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / 'cargo-target'
KERNEL = TARGET / 'aarch64-unknown-none/release/berry-kernel'
ROOTFS = ROOT / 'rootfs-server-headless.cpio'
CAP = 64
PROMPT = b'bsh> '
FAIL = (b'KERNEL PANIC', b'EXC panic', b'=== EXCEPTION', b'kill user task',
        b'content denied', b'spawn failed', b'no EOF', b'B dropped]')


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sample(i):
    """Independent expected SVC sequence, not a binary receipt decoder."""
    k = i + 1
    # #393 digest of a fixed redacted(0) in slot 1, never of guest memory.
    hidden = {'redacted_hash': '8aa984d6299805c2'}
    nr, family, args, ret = (
        (0x63, 4, [k, k + 2, 0], 0), (0x52, 3, [0, hidden, 13], -9),
        (0x3f, 7, [], 0), (0x12, 2, [0, k * 4096, 4096], -9),
        (0x01, 6, [0], -9), (0x37, 4, [k], 0),
    )[i % 6]
    return {'seq': i, 'syscall_nr': nr, 'class': family, 'args': args, 'ret': ret, 'errno': -ret}


def verify(doc, n):
    count, lost = min(n, CAP), max(n - CAP, 0)
    require(doc['schema'] == 'berry.syscall-trace.v1' and doc['trace'] == 'on', 'wrong schema/mode')
    require(doc['dropped'] == doc['seq_gap'] == lost, 'wrong dropped/gap')
    rows = doc['records']
    require(len(rows) == doc['events'] == count and count > 0, 'wrong retained count')
    task, pid = rows[0]['task_id'], rows[0]['pid']
    require(0 < task < 1 << 63 and 0 < pid < 1 << 32, 'missing or pointer identity')
    last = 1
    for i, row in enumerate(rows, lost):
        require((row['task_id'], row['pid']) == (task, pid), f'foreign event at {i}')
        require(row['vct'] >= last and row['duration'] > 0, f'bad VCT at {i}')
        last = row['vct'] + row['duration']
        require(all(row[key] == value for key, value in sample(i).items()), f'bad event {i}: {row}')
    return dict(calls=n, retained=count, dropped=lost, seq_gap=lost, task_id=task, pid=pid)


def frame(data, n):
    """Strip only UART transport. Never parse or repair a wire record here."""
    lines = [line for line in data.splitlines() if b'BTRC' in line]
    count = min(n, CAP)
    require(len(lines) == count + 2, 'unexpected transport line count')
    chunks = []
    for i, line in enumerate(lines[:-1]):
        match = re.fullmatch(rb'BTRC (\d+) ([0-9a-f]{192})', line)
        require(match and int(match[1]) == i, f'bad transport index {i}')
        chunks.append(bytes.fromhex(match[2].decode('ascii')))
    blob = b''.join(chunks)
    require(lines[-1] == f'BTRC end calls={n} retained={count} bytes={len(blob)}'.encode(), 'wrong footer')
    require(b'private-probe' not in blob, 'user bytes in receipt')
    return blob


def denied(data, code):
    require(b'BTRC' not in data, 'unexpected trace output')
    line = f'berryctl: denied enable={code} read={code}'.encode()
    require(data.splitlines().count(line) == 1, 'missing explicit enable + read refusal')


def transcript(data, n, positive):
    require(data.count(b'BerryOS boot ') == 1 and data.count(b'ROOTFS ok src=fwcfg') == 1, 'wrong boot')
    require(not any(bad in data for bad in FAIL), 'guest fault')
    # -icount can insert periodic SCHED/switches lines between echoed keys.
    # Delimit by real prompt transitions, never by (possibly split) echo.
    replies = data.split(PROMPT)
    require(len(replies) == (4 if positive else 3), 'unexpected prompt count')
    require(b'BTRC' not in replies[0] + replies[-1], 'unsolicited trace output')
    if not positive:
        denied(replies[1], -95)
        return None
    denied(replies[2], -13)  # a fresh process cannot reuse this boot's gift
    return frame(replies[1], n)


def boot(log, build, gift, n, positive, timeout):
    command = f'berryctl trace --syscalls --dump {n}'.encode()
    cmd = ['qemu-system-aarch64', '-machine', 'virt', '-cpu', 'cortex-a72', '-m', '128M',
           '-accel', 'tcg', '-icount', 'shift=1,sleep=off', '-smp', '1', '-display', 'none',
           '-monitor', 'none', '-serial', 'stdio', '-net', 'none', '-no-reboot', '-kernel', str(KERNEL),
           '-fw_cfg', 'name=opt/berry/rootfs0,file=' + str(ROOTFS).replace(',', ',,'),
           '-fw_cfg', 'name=opt/berry/noktest,string=1', '-fw_cfg', 'name=opt/berry/demo-face,string=off']
    if build:
        cmd += ['-fw_cfg', 'name=opt/berry/build-type,string=' + build]
    if gift:
        cmd += ['-fw_cfg', 'name=opt/berry/debug-gift,file=' + str(gift).replace(',', ',,')]
    deadline = time.monotonic() + timeout
    with log.open('wb') as stream, subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.PIPE,
                                                    stdout=stream, stderr=subprocess.STDOUT) as vm:
        try:
            start = 0
            for action in [command] * (2 if positive else 1) + [None]:
                while True:
                    data = log.read_bytes().replace(b'\r', b'')
                    require(vm.poll() is None and not any(bad in data for bad in FAIL), f'boot fault: {log}')
                    match = data.find(PROMPT, start)
                    if match >= 0:
                        start = match + len(PROMPT)
                        break
                    if time.monotonic() >= deadline:
                        raise TimeoutError(f'missing prompt: {log}')
                    time.sleep(.05)
                if action:
                    for byte in action + b'\r':
                        vm.stdin.write(bytes([byte]))
                        vm.stdin.flush()
                        time.sleep(.015)
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    return transcript(log.read_bytes().replace(b'\r', b''), n, positive)


def decode(berry, path, blob):
    path.write_bytes(blob)
    cmd = [berry, 'syscall-trace', '--json', path]
    result = subprocess.run(cmd, cwd=ROOT, check=True, stdout=subprocess.PIPE)
    path.with_suffix('.json').write_bytes(result.stdout)
    # Mutate the actual dump; require the CLI to reject the complete frame.
    with tempfile.TemporaryDirectory(dir=path.parent) as temp:
        bad = Path(temp) / 'bad.bin'
        for i in (44, 96 + 41, len(blob)):
            bad.write_bytes(blob[:i] + b'\xff' + blob[i + 1:])
            run = subprocess.run([*cmd[:-1], bad], cwd=ROOT, capture_output=True)
            require(run.returncode > 0 and b'"records"' not in run.stdout, 'mutation accepted')
    return json.loads(result.stdout)


def self_test():
    n = CAP + 9
    rows = [dict(sample(i), task_id=13, pid=7, vct=i * 3, duration=1) for i in range(9, n)]
    doc = dict(schema='berry.syscall-trace.v1', trace='on', events=CAP, records=rows, dropped=9, seq_gap=9)
    verify(doc, n)
    refusal = b'berryctl: denied enable=-95 read=-95\n'
    denied(refusal, -95)
    lines = [f'BTRC {i} '.encode() + b'aa' * 96 for i in range(2)]
    good = b'\n'.join(lines + [b'BTRC end calls=1 retained=1 bytes=192'])
    require(frame(good, 1) == b'\xaa' * 192, 'hex transport')
    interleaved = b'BerryOS boot test\nROOTFS ok src=fwcfg\nbsh> bSCHED picks\nerryctl\n'
    transcript(interleaved + refusal + PROMPT, 1, False)
    trace = interleaved + good + b'\nbsh> again\n' + refusal.replace(b'-95', b'-13') + PROMPT
    require(transcript(trace, 1, True) == b'\xaa' * 192, 'prompt boundaries')
    cases = [(verify, dict(doc, dropped=0), n), (verify, dict(doc, seq_gap=0), n),
             (verify, dict(doc, records=rows[::-1]), n), (denied, refusal + b'BTRC', -95),
             (denied, b'', -95), (frame, good.replace(b'BTRC 1', b'BTRC 0'), 1), (frame, good[:-1], 1)]
    for field in ('task_id', 'pid', 'seq', 'syscall_nr', 'class', 'args', 'ret', 'errno', 'vct', 'duration'):
        changed = rows.copy()
        changed[4] = dict(changed[4], **{field: -1})
        cases.append((verify, dict(doc, records=changed), n))
    for check, data, arg in cases:
        try:
            check(data, arg)
        except ValueError:
            continue
        raise AssertionError(f'{check.__name__} accepted mutation')
    print(f'PASS syscall-trace host evidence checks: {len(cases)} mutations rejected')


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--output', type=Path)
    parser.add_argument('--timeout', type=float, default=120)
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return 0
    if not args.output:
        parser.error('--output required for QEMU')
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    summary = out / 'syscall-trace.json'
    summary.unlink(missing_ok=True)
    host = subprocess.check_output(['rustc', '--print', 'host-tuple'], text=True, cwd=ROOT).strip()
    env = dict(os.environ, CARGO_TARGET_DIR=str(TARGET))
    subprocess.run(['cargo', 'build', '--locked', '--offline', '--target', host,
                    '--manifest-path', 'tools/berry/Cargo.toml'], cwd=ROOT, env=env, check=True)
    subprocess.run(['just', 'build-release', 'build-user-server-headless'], cwd=ROOT, env=env, check=True)
    berry = TARGET / host / 'debug/berry'
    require(ROOTFS.stat().st_size <= 32 * 1024**2, 'expected one fw_cfg volume')
    legs = {}
    with tempfile.TemporaryDirectory(dir=out) as temp:
        gift = Path(temp) / 'gift'
        gift.write_bytes(b'1')
        for name, build, token, calls in [('sample', 'userdebug', gift, 12), ('wrap', 'userdebug', gift, 73),
                                          ('eng', 'eng', gift, 6), ('no-gift', 'userdebug', None, 0),
                                          ('user-gift', 'user', gift, 0), ('production', 'user', None, 0)]:
            log = out / (name + '.log')
            blob = boot(log, build, token, calls or 6, bool(calls), args.timeout)
            leg = verify(decode(berry, log.with_suffix('.bin'), blob), calls) if calls else dict(
                markers=0, enable=-95, read=-95)
            legs[name] = dict(leg, serial_sha256=hashlib.sha256(log.read_bytes()).hexdigest())
            print('PASS', name, leg, flush=True)
    result = dict(schema='berry.syscall-trace.smoke.v1', status='PASS', icount='shift=1,sleep=off',
                  kernel_sha256=hashlib.sha256(KERNEL.read_bytes()).hexdigest(),
                  rootfs_sha256=hashlib.sha256(ROOTFS.read_bytes()).hexdigest(), legs=legs,
                  NOT_PROVEN=['hardware overhead', 'production tracing'])
    summary.write_text(json.dumps(result, indent=2) + '\n')
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
