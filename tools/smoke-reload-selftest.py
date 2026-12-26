#!/usr/bin/env python3
"""Boot the same ARM64 kernel twice through ktest, without starting a reload.

This selftest does not start the RSP server; the host RSP state machine is
covered by ``tools/test-rsp-session.py``.  AArch64 trap wiring and the gated
TCG debug smoke remain separate follow-up work.
"""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
MARKERS = [b'RELOAD gate on', b'RELOAD ok bui auth overlay stop restart']
DONE = b'ktest done'


def verify(data, enabled):
    lines = data.splitlines()
    if lines.count(DONE) != 1 or b'panic' in data.lower():
        raise ValueError('missing/duplicate ktest completion or panic')
    expected = MARKERS if enabled else []
    if ([line for line in lines if b'RELOAD' in line] != expected
            or (enabled and lines.index(MARKERS[-1]) >= lines.index(DONE))):
        raise ValueError(f'unexpected RELOAD sequence (enabled={enabled})')


def boot(kernel, log, timeout, gate=None):
    cmd = ['qemu-system-aarch64', '-machine', 'virt', '-cpu', 'cortex-a72',
           '-m', '128M', '-accel', 'tcg', '-nographic', '-monitor', 'none',
           '-serial', 'stdio', '-net', 'none', '-no-reboot', '-kernel', kernel]
    if gate is not None:
        cmd += ['-fw_cfg', 'name=opt/berry/reload-selftest,file=' + str(gate).replace(',', ',,')]
    deadline = time.monotonic() + timeout
    with log.open('xb') as stream:
        vm = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=stream,
                              stderr=subprocess.STDOUT)
        try:
            while time.monotonic() < deadline:
                data = log.read_bytes()
                if vm.poll() is not None or b'panic' in data.lower():
                    raise RuntimeError(f'boot failed: {log}')
                if DONE + b'\n' in data.replace(b'\r', b''):
                    break
                time.sleep(0.05)
            else:
                raise TimeoutError(f'ktest timed out: {log}')
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    data = log.read_bytes()
    verify(data, gate is not None)
    print(f'PASS {log.name}: reload markers={len(MARKERS) if gate else 0}')
    return {'log': log.name, 'sha256': hashlib.sha256(data).hexdigest(),
            'markers': [line.decode() for line in MARKERS] if gate else []}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--timeout', type=float, default=120.0)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    kernel = subprocess.check_output(['bash', 'tools/paths.sh', 'kernel'], cwd=ROOT, text=True).strip()
    digest = hashlib.sha256(Path(kernel).read_bytes()).hexdigest()
    absent = boot(kernel, args.output / 'absent.log', args.timeout)
    with tempfile.TemporaryDirectory(prefix='berry-reload-') as tmp:
        gate = Path(tmp) / 'gate'
        gate.write_bytes(b'1')
        present = boot(kernel, args.output / 'present.log', args.timeout, gate)
    if hashlib.sha256(Path(kernel).read_bytes()).hexdigest() != digest:
        raise ValueError('kernel changed during paired boots')
    receipt = {'schema': 'berry.reload-selftest.v1', 'kernel_sha256': digest,
               'commit': subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip(),
               'absent': absent, 'present': present}
    (args.output / 'reload-selftest.json').write_text(json.dumps(receipt, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
