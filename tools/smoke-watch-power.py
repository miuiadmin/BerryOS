#!/usr/bin/env python3
"""Check Watch display→PM event-only sleep, separately from whole-device power.

After `just image-product qemu-virt-watch` and `just verify-product-image
qemu-virt-watch`, boot the untouched product, then an isolated OFF fixture and
a derived cycle probe. No change to the released face, firmware or data disk.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys
import tempfile
import time

import arm64_accel
from cpio_filter import MODE_REG, parse_entries_typed
from imgledger import BOOT_ENTRIES, fat_files, image_mismatches
from mkcpio import build_archive_with_modes

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
PRODUCT = ROOT / 'out/products/qemu-virt-watch'
FACE = b'bin/berry-watch-shell'
FLAG = b'etc/watch-screen-off'
OFF = b'watch-shell: power off committed'
ON = b'watch-shell: cycle wake committed'
SLEEP = rb'PWRT watch off at=([1-9]\d*) tick=(\d+) votes=0'
WAKE = rb'PWRT watch on at=([1-9]\d*) since=([1-9]\d*) tick=(\d+) waits=1'
DISPLAY = rb'BDS watch resumed start=([1-9]\d*) end=([1-9]\d*) timeouts=(\d+)'
MIN_NS = 60_000_000_000
FAULTS = (b'PANIC', b'EXCEPTION', b'EXC panic', b'panicked at', b'PWRT watch wait failed',
          b'PWRT watch withdrawal failed', b'eco: guifbd died', b'eco: wmd died')


def require(ok, why):
    if not ok:
        raise ValueError(why)


def once(data, pattern):
    matches = list(re.finditer(b'^' + pattern + b'\n', data, re.M))
    require(len(matches) == 1, f'expected exactly one {pattern!r}')
    return matches[0]


def verify_cycle(data):
    """Bound the quiet interval by two PM observations, not host elapsed time."""
    data = data.replace(b'\r\n', b'\n')
    require(not any(bad in data for bad in FAULTS), 'guest fault')
    stop, resume = once(data, SLEEP), once(data, WAKE)
    off, on = once(data, OFF), once(data, ON)
    display = once(data, DISPLAY)
    require(max(stop.start(), off.start()) < min(resume.start(), on.start(), display.start()), 'reordered edges')
    require(data.count(b'PWRT watch ') == 2 and data.count(b'BDS watch ') == 1,
            'unknown or partial display or PM transition')
    require(stop[1] == resume[2] and stop[2] == resume[3], 'different epoch or tick advanced')
    duration = int(resume[1]) - int(stop[1])
    display_ns = int(display[2]) - int(display[1])
    require(int(display[1]) <= int(stop[1]) < int(display[2]) <= int(resume[1]), 'display/PM clocks disagree')
    require(int(display[2]) - int(stop[1]) >= MIN_NS, 'less than 60 shared guest seconds')
    require(display[3] == b'0', 'display timed out during OFF')
    quiet = data[stop.end():resume.start()]
    require(not any(s in quiet for s in (b'PWRT tick', b'watch-shell: presented', b'PWRT watch ')),
            'unexpected PM sample or redraw during OFF')
    return dict(guest_ns=duration, display_ns=display_ns, shared_ns=int(display[2]) - int(stop[1]),
                tick=int(stop[2]), waits=1, timed_pm_wakes=0, display_timeouts=int(display[3]))


def self_test():
    stop = b'PWRT watch off at=125 tick=9 votes=0\n'
    wake = b'PWRT watch on at=60000000125 since=125 tick=9 waits=1\n'
    edge = b'BDS watch resumed start=120 end=60000000125 timeouts=0\n'
    data = OFF + b'\n' + stop + edge + wake + ON + b'\n'
    require(verify_cycle(data)['guest_ns'] == MIN_NS, 'boundary')
    verify_cycle(data.replace(b'\n', b'\r\n'))
    bad = [data.replace(b'60000000125', b'60000000124'), data.replace(b'since=125', b'since=126'),
           data.replace(b'waits=1', b'waits=2'), data.replace(b'tick=9 waits', b'tick=10 waits'),
           data.replace(stop, stop * 2), data.replace(wake, b''), data.replace(OFF, b''),
           data.replace(stop, stop + b'PWRT tick n=9\n'), data.replace(b'votes=0', b'votes=1'),
           data + b'KERNEL PANIC\n', data.replace(stop, stop + b'watch-shell: presented seq=2\n'),
           data[:-1], data + b'PWRT watch on', wake + stop + OFF + b'\n' + edge + ON + b'\n',
           data.replace(edge, b''), data.replace(edge, edge + edge), data.replace(b'timeouts=0', b'timeouts=1'),
           data.replace(b'start=120', b'start=126'), data.replace(b'end=60000000125', b'end=60000000124')]
    for index, sample in enumerate(bad):
        try:
            verify_cycle(sample)
        except ValueError:
            continue
        raise ValueError(f'accepted mutation {index}')
    print(f'watch-power: {len(bad)} mutations rejected, host parser only')


def sha(path):
    with path.open('rb') as src:
        return hashlib.file_digest(src, 'sha256').hexdigest()


def probe_face(work):
    target = 'aarch64-unknown-linux-musl'
    env = dict(os.environ, CARGO_TARGET_DIR=str(work / 'target'),
               RUSTFLAGS=f'-C linker={TOOLS / "berry-ld"} -C linker-flavor=ld.lld -C link-arg=-zmax-page-size=4096')
    subprocess.run(['cargo', 'build', '--locked', '--offline', '--release', '--target', target,
                    '--manifest-path', 'bins/bsh/Cargo.toml', '--bin', 'berry-watch-shell',
                    '--no-default-features', '--features', 'watch-cycle-probe'],
                   cwd=ROOT / 'user', env=env, check=True)
    face = (work / 'target' / target / 'release/berry-watch-shell').read_bytes()
    require(ON in face, 'missing cycle probe')
    return face


def derive(work, files, items, face):
    """Change exactly the OFF marker and, for the cycle, the diagnostic face."""
    expected = [(n, face if n == FACE else b, m) for n, b, m in items] + [(FLAG, b'1\n', MODE_REG)]
    initrd = work / 'watch.cpio'
    initrd.write_bytes(build_archive_with_modes(expected))
    host = subprocess.check_output(['rustc', '--print', 'host-tuple'], text=True).strip()
    tool = TOOLS / 'mkimage/cargo-target' / host / 'release/mkimage'
    image = work / 'watch.img'
    cmd = [str(tool), str(image), '--initrd', str(initrd), '--size-mib', '96']
    for index, opt in enumerate(('--efi', '--hello', '--kernel')):
        obj = work / opt[2:]
        obj.write_bytes(files[BOOT_ENTRIES[index]])
        cmd.extend((opt, str(obj)))
    subprocess.run(cmd, cwd=work, check=True, stdout=subprocess.DEVNULL)
    packed = fat_files(image, BOOT_ENTRIES)
    require(all(packed[n] == files[n] for n in BOOT_ENTRIES[:-1]), 'derived boot files changed')
    require(parse_entries_typed(packed['/INITRD.BIN']) == expected, 'derived INITRD drift')
    return image


def boot(args, work, image, leg, product, version):
    ready = runpy.run_path(str(TOOLS / 'smoke-product-ready.py'))
    gui = runpy.run_path(str(TOOLS / 'gui8-smoke.py'))
    nvram, disk, log = (work / name for name in ('vars.fd', 'data.img', 'serial.log'))
    shutil.copyfile(args.vars, nvram)
    gui['create_data_disk'](disk, with_smoke=False)
    options = argparse.Namespace(qemu=args.qemu, code=args.code, image=image, demo_off=True)
    cmd = gui['qemu_command'](options, disk, nvram, work / 'qmp', log)
    del cmd[cmd.index('-qmp'):cmd.index('-qmp') + 2]
    cmd[cmd.index('-serial') + 1] = 'stdio'
    cmd[cmd.index('-m') + 1] = '192M'
    cmd += ['-net', 'none', '-fw_cfg', 'name=opt/berry/noktest,string=1']
    cmd = arm64_accel.configure(cmd, args.accel)
    deadline = time.monotonic() + args.timeout
    with log.open('xb') as stream, subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.PIPE,
                                                   stdout=stream, stderr=subprocess.STDOUT) as vm:
        def wait(offset, *tokens):
            while True:
                require(log.stat().st_size <= 4 * 1024 * 1024, 'excessive serial output')
                data = log.read_bytes()
                require(not any(b in data for b in FAULTS + ready['FAIL']), 'guest fault')
                arm64_accel.require_running(vm, log)
                if all(token in data[offset:] for token in tokens):
                    # Offset only qualifies a fresh response. Preserve the full
                    # prefix for the boot-identity and OFF-window verifiers.
                    return data
                if time.monotonic() >= deadline:
                    error = arm64_accel.BootTimeout if offset == 0 and b'bsh> ' not in data else TimeoutError
                    raise error(f'{leg}: waiting for {tokens!r}')
                time.sleep(.1)

        def send(command):
            start = log.stat().st_size
            for i in range(0, len(command), 12):
                chunk = command[i:i + 12]
                require(vm.stdin.write(chunk) == len(chunk), 'short serial write')
                vm.stdin.flush()
                if i + 12 < len(command):
                    time.sleep(.08)
            return wait(start, b'bsh> ')

        try:
            wait(0, b'bsh> ')
            send(b'sysinfo\n')
            raw = send(b'berryctl ready\n')
            diag = ready['verify'](raw, product, b'watch', version)
            proof = dict(product_state=diag['state'], optional=diag['target'])
            if leg == 'cycle':
                raw = wait(0, ON, b'PWRT watch on ', b'BDS watch resumed ')
                proof.update(verify_cycle(raw))
            if leg == 'off':
                wait(0, OFF, b'PWRT watch off ')
            before = log.stat().st_size
            raw = send(b'berryctl tree-query 3 208\n').replace(b'\r', b'')
            query = log.read_bytes()[before:].replace(b'\r', b'')
            if leg == 'off':
                once(raw, SLEEP)
                once(raw, OFF)
                once(query, rb'watch-shell: tq seq=1 cap=208 status=1')
                require(b'berryctl: tree-query failed' in query and b'PWRT watch on' not in raw
                        and b'status=0' not in query and b'entries=' not in query, 'OFF query succeeded')
            else:
                for seq in (1, 2, 3):
                    once(query, f'watch-shell: tq seq={seq} cap=208 status=0'.encode())
                require(query.count(b'entries=4') == 3 and b'tree-query done rounds=3 probe=208' in query,
                        'missing bounded snapshot')
                if leg == 'base':
                    require(OFF not in raw and ON not in raw and b'PWRT watch off' not in raw, 'not the product face')
            proof.update(leg=leg, image_sha256=sha(image), accel=args.accel, tree='denied' if leg == 'off' else '4x52')
        except BaseException:
            print(log.read_bytes()[-1800:].decode('utf-8', 'replace'), file=sys.stderr)
            raise
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    data = log.read_bytes()
    require(not any(b in data for b in FAULTS + ready['FAIL']), 'late guest fault')
    if leg == 'cycle':
        verify_cycle(data)
    print('watch-power:', json.dumps(dict(proof, serial_sha256=sha(log)), sort_keys=True), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--leg', choices=['base', 'off', 'cycle', 'all'], default='all')
    parser.add_argument('--code', default=os.getenv('AAVMF_CODE', '/opt/homebrew/share/qemu/edk2-aarch64-code.fd'))
    parser.add_argument('--vars', default=os.getenv('AAVMF_VARS'))
    parser.add_argument('--accel', choices=arm64_accel.ACCELS, default='auto')
    parser.add_argument('--qemu', default='qemu-system-aarch64')
    parser.add_argument('--timeout', type=int, default=240)
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if not args.vars:
        base = Path(args.code).parent
        args.vars = next((base / name for name in ('edk2-aarch64-vars.fd', 'edk2-arm-vars.fd', 'AAVMF_VARS.fd')
                          if (base / name).is_file()), None)
        require(args.vars is not None, 'specify matching AAVMF_VARS or --vars')
    image = PRODUCT / 'berryos-qemu-virt-watch.img'
    manifest = (PRODUCT / 'qemu-virt-watch.manifest.txt').read_text()
    plan = json.loads((PRODUCT / 'resolved-plan.json').read_bytes())
    require(plan['product']['form'] == 'watch', 'not a Watch product')
    require(not image_mismatches(image, manifest, BOOT_ENTRIES), 'product ledger mismatch')
    original = sha(image)
    files = fat_files(image, BOOT_ENTRIES)
    items = parse_entries_typed(files['/INITRD.BIN'])
    entries = {n: b for n, b, _ in items}
    require(len(entries) == len(items) and entries[b'etc/product-form'] == b'watch' and FLAG not in entries,
            'not a unique, unmodified Watch root')
    require(ON not in entries[FACE] and b'PWRT watch off' in entries[b'bin/berry-power'], 'PM or face mismatch')
    version = runpy.run_path(str(TOOLS / 'smoke-product-ready.py'))['boot_version'](items)
    for leg in ('base', 'off', 'cycle') if args.leg == 'all' else (args.leg,):
        with tempfile.TemporaryDirectory(prefix='watch-pm-') as td:
            work = Path(td)
            face = probe_face(work) if leg == 'cycle' else entries[FACE]
            source = image if leg == 'base' else derive(work, files, items, face)
            def attempt(accel):
                current = argparse.Namespace(**vars(args))
                current.accel = accel
                # Give each attempt new writable media and a new serial log.
                for item in ('data.img', 'vars.fd'):
                    (work / item).unlink(missing_ok=True)
                boot(current, work, source, leg, plan['product'], version)
            arm64_accel.with_fallback(args.accel, attempt, serial_log=work / 'serial.log')
        require(sha(image) == original, 'product disk changed')


if __name__ == '__main__':
    main()
