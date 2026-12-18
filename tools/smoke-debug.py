#!/usr/bin/env python3
"""ARM64 ktest 串口调试：同核双靴，另验断连恢复与生产形强制禁入。"""
import argparse
import binascii
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
READY = b'DEBUG ready'
REJECT = b'DEBUG rejected'
RECOVER = b'DEBUG recovered result=3'


def line(seq, payload):
    data = bytes([seq]) + payload
    return (data + binascii.crc_hqx(data, 0xffff).to_bytes(2, 'big')).hex().encode()


def request(seq, body):
    return line(seq, b'$' + body + b'#%02x' % (sum(body) & 255))


def stop(pc, kind, ec):
    # 独立构造整个 DSTP（含保留/空寄存器位），不以宿主回显充当执行结果。
    return struct.pack('<4sBBHQQQQ8Q', b'DSTP', kind, 0, 0, pc, 0, ec << 26, 0, *([0] * 8))


def boot(kernel, gate, log, timeout, mode):
    production = mode == 'production'
    active = mode in ('present', 'disconnect')
    cmd = ['qemu-system-aarch64', '-machine', 'virt', '-cpu', 'cortex-a72',
           '-m', '128M', '-accel', 'tcg', '-nographic', '-monitor', 'none',
           '-serial', 'stdio', '-net', 'none', '-no-reboot', '-kernel', kernel]
    if mode != 'absent':
        cmd += ['-fw_cfg', 'name=opt/berry/debug-stub,file=' + str(gate).replace(',', ',,')]
    if production:
        cmd += ['-fw_cfg', 'name=opt/berry/noktest,string=1']
    deadline = time.monotonic() + timeout
    expected = []
    done = b'ROOTFS vmo=none' if production else b'ktest done'

    def wait(want):
        while time.monotonic() < deadline:
            raw = log.read_bytes()
            if vm.poll() is not None or b'panic' in raw.lower():
                raise RuntimeError(f'boot failed: {log}')
            lines = raw.replace(b'\r', b'').split(b'\n')[:-1]
            debug = [v for v in lines if b'DEBUG' in v]
            if debug != expected[:len(debug)]:
                raise ValueError(f'{log}: unexpected sequence {debug!r}, expected {expected!r}')
            if debug == expected and want in lines:
                return
            if done in lines:
                raise ValueError(f'{log}: early return before {want!r}')
            time.sleep(.01)
        raise TimeoutError(f'{log}: missing {want!r}')

    def exchange(data, reply):
        expected.append(reply)
        vm.stdin.write(data + b'\n')
        vm.stdin.flush()
        wait(reply)

    def rpc(seq, body, payload):
        exchange(request(seq, body), b'DEBUG reply ' + line(seq, payload))

    with log.open('xb') as stream:
        vm = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.PIPE, stdout=stream,
                              stderr=subprocess.STDOUT)
        try:
            if active:
                expected.append(READY)
                wait(READY)
                rpc(0, b'Z0,1004,4', b'OK')
                bp = stop(0x1004, 1, 0x3c)
                rpc(1, b'c', bp)
                if mode == 'disconnect':
                    # 留半包后关闭输入，必须从断点继续，不能等完整帧才能退出。
                    vm.stdin.write(b'02aa')
                    vm.stdin.close()
                    expected.append(RECOVER)
                else:
                    exchange(request(1, b'c'), REJECT)  # 重放
                    exchange(request(2, b's')[:-2] + b'zz', REJECT)  # 非法十六进制
                    exchange(line(2, b'$s#00'), REJECT)  # 内层错、外层对
                    bad = request(2, b's')
                    exchange(bad[:-1] + (b'0' if bad[-1:] != b'0' else b'1'), REJECT)
                    rpc(2, b'?', bp)
                    rpc(3, b'z0,1004,4', b'OK')
                    rpc(4, b's', stop(0x1008, 3, 0x33))
                    rpc(5, b'c', b'W03')
            wait(done)
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    raw = log.read_bytes()
    lines = raw.splitlines()
    if (lines.count(done) != 1 or b'panic' in raw.lower()
            or [v for v in lines if b'DEBUG' in v] != expected
            or (active and lines.index(expected[-1]) >= lines.index(done))
            or (production and b'ktest done' in raw)):
        raise ValueError(f'{log}: invalid final transcript')
    print(f'PASS {mode}: {len(expected)} DEBUG lines')
    return {'log': log.name, 'sha256': hashlib.sha256(raw).hexdigest(),
            'markers': [v.decode() for v in expected]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--timeout', type=float, default=120)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    kernel = Path(subprocess.check_output(['bash', 'tools/paths.sh', 'kernel'], cwd=ROOT, text=True).strip())
    digest = hashlib.sha256(kernel.read_bytes()).hexdigest()
    with tempfile.TemporaryDirectory(prefix='berry-debug-') as tmp:
        gate = Path(tmp) / 'gate'
        gate.write_bytes(b'1')
        legs = {mode: boot(kernel, gate, args.output / (mode + '.log'), args.timeout, mode)
                for mode in ('absent', 'present', 'disconnect', 'production')}
    if hashlib.sha256(kernel.read_bytes()).hexdigest() != digest:
        raise ValueError('kernel changed during test')
    report = {'schema': 'berry.debug-stub.v1', 'kernel_sha256': digest, 'legs': legs,
              'commit': subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()}
    (args.output / 'debug-stub.json').write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
