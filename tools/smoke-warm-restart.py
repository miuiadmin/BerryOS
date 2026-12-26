#!/usr/bin/env python3
"""After just image: boot an isolated static counter, never modify the normal archive.

The supervisor records lifecycle phases. An independent guest client prints only
decoded svcctl receipts. Both streams and actual process terminations are required.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import signal
import subprocess
import sys
import tempfile
import time

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
TARGET = 'aarch64-unknown-linux-musl'
BIN = 'berry-warm-count'
DONE = b'eco: warm done\n'
FAIL = (b'KERNEL PANIC', b'eco: warm failed', b'eco: warm early exit', b'eco: reload: domain')
TERM = b"TERM: killed 'user_child'"
REASONS = ('AbiMismatch', 'SchemaDrift', 'Corrupt', 'RestoreTimeout', 'ProbeTimeout', 'SaveTimeout')
EXPECTED = ['warm: gen=1 Healthy saved=1 restored=2 probed=2'] + [
    f'warm: gen={gen} cold_reset {why}' for gen, why in enumerate(REASONS, 2)
]
RESTORE = ['pause', 'verified', 'stopped', 'spawned']
COLD = ['pause', 'stopped', 'cold up']
CASES = (RESTORE + ['restored', 'probed'], COLD, COLD, COLD,
         RESTORE + ['cold up'], RESTORE + ['restored', 'cold up'], COLD)
TRACE = ['eco: warm armed']
for steps, receipt in zip(CASES, EXPECTED, strict=True):
    TRACE.extend('eco: warm ' + phase for phase in steps)
    TRACE.append(receipt)
TRACE.append('eco: warm done')


def require(ok, message):
    if not ok:
        raise ValueError(message)


def verify(data):
    digest = hashlib.sha256(data).hexdigest()
    data = data.replace(b'\r', b'')
    require(not any(marker in data for marker in FAIL), 'guest failure or desktop restart')
    start = data.find(b'eco: warm armed\n')
    require(start >= 0 and DONE in data[start:], 'incomplete transaction')
    # Boot ktests legitimately exercise exceptions before the opt-in transaction.
    window = data[start:]
    require(b'=== EXCEPTION' not in window and b'panic' not in window, 'transaction exception')
    require(window.count(TERM) == 10, 'expected seven stops, two failed candidates and final teardown')
    trace = []
    for line in data.decode('utf-8', 'replace').splitlines():
        # UART can carry unrelated bytes before a console message.
        for prefix in ('eco: warm ', 'warm: '):
            if prefix in line:
                trace.append(line[line.index(prefix):])
    require(trace == TRACE, f'lifecycle phases or client receipts out of order: {trace}')
    require(window.count(b'Healthy') == 1 and window.count(b'cold_reset') == len(REASONS),
            'spurious Healthy or cold_reset')
    return dict(schema='berry.warm-restart.v1', slot='warm-count',
                receipts=[line for line in trace if line.startswith('warm: ')],
                trace=trace, terminations=window.count(TERM), sha256=digest,
                third_party_migration='NOT_PROVEN', hardware='NOT_PROVEN')


def selftest():
    # Parser only. This transcript never generates a guest evidence file.
    good = ('noise ' + '\r\n'.join(TRACE[:-1]) + '\r\n').encode() + (TERM + b'\n') * 10 + DONE
    verify(good)
    bad = [good.replace(b'eco: warm ' + phase, b'', 1) for phase in
           (b'armed', b'pause', b'verified', b'stopped', b'spawned', b'restored', b'probed', b'cold up', b'done')]
    bad += [good.replace(reason.encode(), b'Healthy') for reason in REASONS]
    bad += [good.replace(b'gen=2', b'gen=1'), good.replace(b'probed=2', b'probed=1'),
            good.replace(b'restored=2', b'restored=0'), good.replace(TERM, b'', 1),
            good.replace(b'eco: warm probed', b'eco: warm restored'), good + b'=== EXCEPTION',
            good + b'warm: gen=8 Healthy\n', good + b'eco: reload: domain',
            good.replace(b'eco: warm probed\r\n' + EXPECTED[0].encode(),
                         EXPECTED[0].encode() + b'\r\neco: warm probed')]
    for i, sample in enumerate(bad):
        try:
            verify(sample)
        except ValueError:
            continue
        raise AssertionError(f'accepted mutation {i}')
    print(f'PASS warm restart host: {len(bad)} mutations rejected')


def boot(args, tmp, log):
    gui = runpy.run_path(str(TOOLS / 'gui8-smoke.py'))
    command = runpy.run_path(str(TOOLS / 'smoke-app-grants.py'))['command']
    env = dict(os.environ, CARGO_TARGET_DIR='cargo-target',
               RUSTFLAGS=f'-C linker={TOOLS}/berry-ld -C linker-flavor=ld.lld -C link-arg=-zmax-page-size=4096')
    subprocess.run(['cargo', 'build', '--locked', '--offline', '--release', '--target', TARGET,
                    '--manifest-path', f'user/bins/{BIN}/Cargo.toml'], cwd=ROOT, check=True, env=env)
    counter = ROOT / 'cargo-target' / TARGET / 'release' / BIN
    sentinel = tmp / 'sentinel'
    sentinel.write_bytes(b'warm-count')
    cpio = tmp / 'rootfs.cpio'
    subprocess.run([sys.executable, '-B', str(TOOLS / 'cpio_filter.py'), 'rootfs.cpio', str(cpio),
                    '--remove', 'bin/gfxdemo', '--add', f'etc/warm-restart={sentinel}',
                    '--add', f'selftest/{BIN}={counter}'], cwd=ROOT, check=True)
    host = command('just', '--evaluate', 'host')
    args.image = tmp / 'warm.img'
    subprocess.run([TOOLS / 'mkimage/cargo-target' / host / 'release/mkimage', args.image,
                    '--gpt', '--efi', 'bootloader/berryboot/out/BERRYBOOT.EFI',
                    '--hello', 'bootloader/berryboot/hello.txt', '--kernel', command('bash', 'tools/paths.sh', 'kernel'),
                    '--initrd', cpio, '--size-mib', '96'], cwd=ROOT, check=True)
    disk = tmp / 'data.img'
    gui['create_data_disk'](disk, with_smoke=False)
    nvram = tmp / 'vars.fd'
    shutil.copyfile(args.vars, nvram)
    cmd = gui['qemu_command'](args, disk, nvram, tmp / 'qmp', log)
    log.write_bytes(b'')
    vm = subprocess.Popen(cmd + ['-accel', 'tcg'], cwd=ROOT, stdin=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + args.timeout
        while time.monotonic() < deadline:
            data = log.read_bytes().replace(b'\r', b'')
            if DONE in data or any(x in data for x in FAIL):
                return
            require(vm.poll() is None, f'QEMU exited early: {log}')
            time.sleep(.25)
        raise TimeoutError(f'warm restart incomplete: {log}')
    finally:
        if vm.poll() is None:
            vm.terminate()
            try:
                vm.wait(timeout=10)
            except subprocess.TimeoutExpired:
                vm.kill()
                vm.wait()


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    mode = ap.add_mutually_exclusive_group(required=True)
    mode.add_argument('--output', type=Path)
    mode.add_argument('--selftest', action='store_true')
    ap.add_argument('--timeout', type=float, default=480)
    ap.add_argument('--qemu', default='qemu-system-aarch64')
    ap.add_argument('--code', default=os.environ.get('AAVMF_CODE', '/opt/homebrew/share/qemu/edk2-aarch64-code.fd'))
    nvram = Path('/opt/homebrew/share/qemu/edk2-aarch64-vars.fd')
    if not nvram.is_file():
        nvram = nvram.with_name('edk2-arm-vars.fd')
    ap.add_argument('--vars', default=os.environ.get('AAVMF_VARS', str(nvram)))
    args = ap.parse_args()
    if args.selftest:
        return selftest()

    def interrupted(sig, _frame):
        raise SystemExit(128 + sig)

    for sig in (signal.SIGHUP, signal.SIGTERM):
        signal.signal(sig, interrupted)
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    log, report = out / 'warm-restart.log', out / 'warm-restart.json'
    report.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(prefix='warm-', dir='/tmp') as tmp:
        boot(args, Path(tmp), log)
    result = verify(log.read_bytes())
    result['commit'] = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    report.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print('PASS warm restart', result)


if __name__ == '__main__':
    main()
