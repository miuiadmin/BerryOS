#!/usr/bin/env python3
"""6.6: preflight distinct ELF edits, then prove both in one isolated ARM64 boot.

The companion negative boot replaces only edit 2 with a child that answers the
health probe correctly but computes the wrong value. It cannot start fresh.
The unmodified seven-case 6.3 fault matrix lives in smoke-warm-restart.py.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import runpy
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
sys.path.insert(0, str(TOOLS))
from cpio_filter import add_entries, filter_archive, parse_entries_typed
from imgledger import fat_files
from mkcpio import MODE_REG, build_archive_with_modes

SCHEMA = 'berry.dev-loop-e2e.v1'
TARGET = 'aarch64-unknown-linux-musl'
SENTINEL = b'etc/warm-restart'
DRIVER = b'selftest/berry-warm-count'
SLOTS = (b'selftest/berry-warm-one', b'selftest/berry-warm-two')
TERM = b"TERM: killed 'user_child'"
PHASES = [f'eco: warm {step}' for step in ('pause', 'verified', 'stopped', 'spawned', 'restored', 'probed')]
FIRST = ['eco: warm armed', *PHASES, 'eco: warm value=4',
         'warm: gen=1 Healthy saved=1 restored=2 probed=2']
SECOND = ['eco: warm value=9', 'warm: gen=2 Healthy saved=2 restored=3 probed=3']
FALLBACK = ['eco: warm cold up', 'warm: gen=2 cold_reset InvalidAck']


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def identity(data: bytes) -> dict:
    return {'sha256': digest(data), 'bytes': len(data)}


def bound_archive(blob: bytes, driver: bytes, candidates: list[dict]) -> None:
    """Check both presence and the bytes the immutable test slot will use."""
    require(len(candidates) == 2 and len({digest(driver), *(c['sha256'] for c in candidates)}) == 3,
            'expected a driver and two distinct service binaries')
    expected = {SENTINEL: identity(b'warm-count'), DRIVER: identity(driver),
                **dict(zip(SLOTS, candidates, strict=True))}
    seen = set()
    for name, data, mode in parse_entries_typed(blob):
        require(name != b'etc/svcctl-reload', 'conflicting restart route')
        if name in expected:
            require(name not in seen and mode == MODE_REG and identity(data) == expected[name],
                    f'duplicate, wrong mode or wrong bytes for {name!r}')
            seen.add(name)
    require(seen == expected.keys(), 'incomplete service archive')


def verify_guest(data: bytes, rollback: bool = False) -> dict:
    """Health, child output, decoded driver receipts and supervised stops agree."""
    raw = data.replace(b'\r\n', b'\n')
    require(not any(fault in raw for fault in (b'KERNEL PANIC', b'EXC panic', b'eco: warm failed',
            b'eco: warm early exit', b'eco: reload: domain')), 'guest fault or unexpected restart')
    start = raw.find(b'eco: warm armed\n')
    require(start >= 0 and b'eco: warm done\n' in raw[start:], 'missing warm transaction')
    window = raw[start:raw.index(b'eco: warm done\n', start)]
    require(b'=== EXCEPTION' not in raw[start:] and b'panic' not in raw[start:].lower(), 'fault in warm transaction')
    require(window.count(TERM) == (4 if rollback else 3), 'missing stop, failed candidate or teardown')
    expected = [*FIRST, *PHASES, *(FALLBACK if rollback else SECOND), 'eco: warm done']
    trace = [line for line in raw.split(b'\n') if b'eco: warm ' in line or b'warm: ' in line]
    require(trace == [line.encode() for line in expected], f'unexpected lifecycle or service output: {trace!r}')
    require(window.count(b'Healthy') == (1 if rollback else 2) and window.count(b'cold_reset') == int(rollback),
            'extra health verdict')
    return {'health': 'cold_reset InvalidAck' if rollback else 'Healthy',
            'values': [4] if rollback else [4, 9], 'stops': window.count(TERM),
            'log_sha256': digest(data), 'trace': expected}


def model_selftest() -> dict:
    def transcript(rollback):
        lines = [*FIRST, *PHASES, *(FALLBACK if rollback else SECOND), 'eco: warm done']
        return ('\r\n'.join(lines) + '\r\n').encode().replace(
            b'eco: warm done', (TERM + b'\r\n') * (4 if rollback else 3) + b'eco: warm done')

    good, cold = transcript(False), transcript(True)
    verify_guest(good)
    verify_guest(cold, True)
    bad = [cold, good + good, good + b'KERNEL PANIC', good + b'=== EXCEPTION',
           good.replace(TERM, b'', 1), good.replace(b'probed=3', b'probed=2'),
           good.replace(TERM, b'', 1) + TERM + b'\n',
           good.replace(b'value=9', b'value=4'), good.replace(b'gen=2', b'gen=1'),
           good.replace(b'Healthy', b'cold_reset Corrupt'), good.replace(b'gen=1', b'gen=\r1'),
           good.replace(b'eco: warm stopped', b'eco: warm spawned'), good.replace(b'eco: warm done', b''),
           good.replace(b'eco: warm value=4\r\n', b''), good.replace(b'eco: warm probed', b'eco: warm restored'),
           good.replace(b'eco: warm armed', b'eco: warm armed\neco: warm armed')]
    mutations = 0
    for data, fallback in [(v, False) for v in bad] + [(good, True), (cold.replace(b'InvalidAck', b'SaveTimeout'), True)]:
        try:
            verify_guest(data, fallback)
        except ValueError:
            mutations += 1
        else:
            raise AssertionError('accepted invalid service transaction')
    entries = [(SENTINEL, b'warm-count', MODE_REG), (DRIVER, b'driver', MODE_REG),
               (SLOTS[0], b'one', MODE_REG), (SLOTS[1], b'two', MODE_REG)]
    pair = [identity(b'one'), identity(b'two')]
    bound_archive(build_archive_with_modes(entries), b'driver', pair)
    for items, expected in [(entries[:-1], pair), (entries, pair[::-1]), (entries + entries[-1:], pair),
                            (entries, [pair[0], pair[0]]), (entries[:-1] + [(SLOTS[1], b'two', 0o120777)], pair),
                            (entries + [(b'etc/svcctl-reload', b'1', MODE_REG)], pair)]:
        try:
            bound_archive(build_archive_with_modes(items), b'driver', expected)
        except ValueError:
            mutations += 1
        else:
            raise AssertionError('accepted invalid archive binding')
    return {'schema': 'berry.dev-loop-service-selftest.v1', 'status': 'PASS',
            'mutations': mutations, 'guest_confirmed': False, 'health': 'NOT_RUN'}


def build_variant(work: Path, role: str) -> Path:
    # Reuse one disposable target; archive each actual result before building
    # the next role. No source rewriting or copying of workspace lockfiles.
    target = work / 'target'
    flags = ['-C', f'linker={TOOLS / "berry-ld"}', '-C', 'linker-flavor=ld.lld',
             '-C', 'link-arg=-zmax-page-size=4096']
    subprocess.run(['cargo', 'build', '--quiet', '--locked', '--offline', '--release', '--target', TARGET,
                    '--manifest-path', 'user/bins/berry-warm-count/Cargo.toml', '--features', 'dev-' + role],
                   cwd=ROOT, check=True, env=dict(os.environ, CARGO_TARGET_DIR=str(target),
                                                 CARGO_ENCODED_RUSTFLAGS='\x1f'.join(flags)))
    return Path(shutil.copyfile(target / TARGET / 'release/berry-warm-count', work / role))


def preflight(cli: Path, first: Path, second: Path) -> list[dict]:
    command = [cli, 'dev-loop', '--service', first, '--service', second]
    record = json.loads(subprocess.check_output(command, cwd=ROOT))
    expected = [identity(first.read_bytes()), identity(second.read_bytes())]
    require(record['schema'] == 'berry.dev-loop-service-preflight.v1' and record['status'] == 'PREFLIGHT'
            and record['guest_confirmed'] is False and record['health'] == 'NOT_RUN'
            and record['behaviour_asserted'] is False and record['behavior_asserted'] is False
            and record['candidates'] == expected and record['service'] == 'warm-count'
            and record['arch'] == 'aarch64', 'candidate preflight mismatch')
    return expected


def boot(image: Path, args, log: Path, work: Path) -> bytes:
    gui = runpy.run_path(str(TOOLS / 'gui8-smoke.py'))
    disk = work / 'data.img'
    gui['create_data_disk'](disk, with_smoke=False)
    nvram = work / 'vars.fd'
    shutil.copyfile(args.vars, nvram)
    cfg = SimpleNamespace(qemu=args.qemu, code=args.code, image=image, input_path='qmp', demo_off=True)
    cmd = gui['qemu_command'](cfg, disk, nvram, work / 'qmp', log)
    log.write_bytes(b'')
    with subprocess.Popen(cmd + ['-accel', 'tcg'], cwd=ROOT, stdin=subprocess.DEVNULL) as vm:
        try:
            deadline = time.monotonic() + args.timeout
            while time.monotonic() < deadline:
                data = log.read_bytes().replace(b'\r\n', b'\n')
                if b'eco: warm done\n' in data:
                    break
                require(not any(mark in data for mark in (b'KERNEL PANIC', b'eco: warm failed', b'EXC panic')),
                        f'guest failed: {log}')
                require(vm.poll() is None, 'QEMU exited before native-service completion')
                time.sleep(.25)
            else:
                raise TimeoutError('native-service QEMU marker timeout')
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    return log.read_bytes()  # final bytes, after QEMU closes the serial log


def exercise(args, work, kernel, driver, first, second, rollback):
    pair = preflight(args.berry, first, second)
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        td = Path(tmp)
        sentinel = td / 'sentinel'
        sentinel.write_bytes(b'warm-count')
        base, _ = filter_archive((ROOT / 'rootfs.cpio').read_bytes(), b'bin/gfxdemo')
        data, _ = add_entries(base, [(SENTINEL, sentinel), (DRIVER, driver), (SLOTS[0], first), (SLOTS[1], second)])
        bound_archive(data, driver.read_bytes(), pair)
        cpio = td / 'service.cpio'
        cpio.write_bytes(data)
        image = td / 'system.img'
        form = runpy.run_path(str(TOOLS / 'smoke-form-projection.py'))
        form['_mkimage'](image, kernel, cpio)
        files = fat_files(image, ('/KERNEL.ELF', '/INITRD.BIN'))
        require(files['/INITRD.BIN'] == data and files['/KERNEL.ELF'] == kernel.read_bytes(), 'EFI payload mismatch')
        log = args.output / ('rollback.log' if rollback else 'console.log')
        guest = verify_guest(boot(image, args, log, td), rollback)
        return dict(guest, candidates=pair, log=log.name, archive_sha256=digest(data), image_sha256=digest(image.read_bytes()))


def default_firmware(name: str, linux: str) -> str:
    path = Path('/opt/homebrew/share/qemu') / name
    return str(path) if path.is_file() else '/usr/share/AAVMF/' + linux


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    mode = ap.add_mutually_exclusive_group(required=True)
    mode.add_argument('--output', type=Path)
    mode.add_argument('--self-test', action='store_true')
    ap.add_argument('--timeout', type=float, default=480)
    ap.add_argument('--code', type=Path, default=os.environ.get('AAVMF_CODE', default_firmware('edk2-aarch64-code.fd', 'AAVMF_CODE.fd')))
    ap.add_argument('--vars', type=Path, default=os.environ.get('AAVMF_VARS', default_firmware('edk2-aarch64-vars.fd', 'AAVMF_VARS.fd')))
    ap.add_argument('--qemu', default=os.environ.get('QEMU', 'qemu-system-aarch64'))
    ap.add_argument('--berry', type=Path, help='prebuilt host berry executable (default: build offline)')
    args = ap.parse_args()
    if args.self_test:
        print(json.dumps(model_selftest(), sort_keys=True))
        return 0
    require(0 < args.timeout and math.isfinite(args.timeout), 'finite positive timeout required')
    args.code, args.vars = args.code.resolve(), args.vars.resolve()
    require(args.code.is_file() and args.vars.is_file(), 'missing firmware or NVRAM template')
    args.output = args.output.resolve()
    args.output.mkdir(parents=True)  # never inherit a stale pass
    kernel = runpy.run_path(str(TOOLS / 'smoke-form-projection.py'))['_kernel_path']()

    def interrupt(sig, _frame):
        raise SystemExit(128 + sig)

    for sig in (signal.SIGHUP, signal.SIGTERM):
        signal.signal(sig, interrupt)
    with tempfile.TemporaryDirectory(prefix='bsvc-') as tmp:
        work = Path(tmp)
        if args.berry is None:
            host = subprocess.check_output(['rustc', '--print', 'host-tuple'], text=True).strip()
            subprocess.run(['cargo', 'build', '--offline', '--locked', '--manifest-path', 'tools/berry/Cargo.toml',
                            '--target', host, '--bin', 'berry'], check=True, cwd=ROOT,
                           env=dict(os.environ, CARGO_TARGET_DIR=str(work / 'host')))
            args.berry = work / 'host' / host / 'debug/berry'
        args.berry = args.berry.resolve()
        driver, first, second, wrong = [build_variant(work, tag) for tag in ('driver', 'double', 'triple', 'wrong')]
        require(len({digest(child.read_bytes()) for child in (driver, first, second, wrong)}) == 4,
                'fixture builds must be distinct')
        bad = work / 'truncated'
        bad.write_bytes(second.read_bytes()[:20])
        for other, why in [(bad, b'malformed RustStaticElf'), (first, b'unchanged service candidate')]:
            p = subprocess.run([args.berry, 'dev-loop', '--service', first, '--service', other],
                               cwd=ROOT, capture_output=True, timeout=30)
            require(p.returncode != 0 and why in p.stderr + p.stdout, 'wrong candidate refusal')
        guest = exercise(args, work, kernel, driver, first, second, False)
        rollback = exercise(args, work, kernel, driver, first, wrong, True)
        receipt = dict(schema=SCHEMA, status='PASS', layer='native-service', transport='rootfs-reemit',
                       iterations=2, health=guest['health'], guest_confirmed=True, behavior_asserted=True,
                       behaviour_asserted=True, kernel_sha256=digest(kernel.read_bytes()),
                       driver_sha256=digest(driver.read_bytes()), guest=guest, rollback=rollback,
                       bad_elf=dict(status='refused', scope='host-preflight'),
                       not_proven=['real_device', 'post_boot_upload', 'arbitrary_third_party_service'])
    (args.output / 'receipt.json').write_text(json.dumps(receipt, sort_keys=True, indent=2) + '\n')
    print(json.dumps(receipt, sort_keys=True))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
