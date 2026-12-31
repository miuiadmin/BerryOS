#!/usr/bin/env python3
"""Boot the three assembled ARM products and compare the supervisor and shell receipts.

Prerequisites: just build-release build-user-server-headless build-user-watch build-boot.
This is a boot-snapshot test, not proof of product READY, GUI usability or hardware.
"""
from __future__ import annotations

import argparse
from contextlib import contextmanager, nullcontext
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

import berry_assemble as assembler
from cpio_filter import MODE_REG, parse_entries_typed
from imgledger import BOOT_ENTRIES, image_mismatches, manifest_sha256

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
VERIFY = runpy.run_path(str(TOOLS / 'verify-product-image.py'))
PRODUCTS = {'qemu-virt-headless': 'server-headless', 'qemu-virt-watch': 'watch', 'qemu-virt-rich': 'desktop'}
FAIL = (b'KERNEL PANIC', b'EXC panic', b'=== EXCEPTION', b"kill user task 'user_svcmgr'",
        b'content denied', b'eco: VER mix', b'eco: launcher died', b'eco: wmd died', b'eco: guifbd died')
FIELDS = 'state product board reason target cap policy detail form screen gpu appd launcher net'.split()


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify(data, product, stamp):
    """Verify order and cardinality, including the complete reply after each real command."""
    data = data.replace(b'\r', b'')
    require(not any(bad in data for bad in FAIL), 'fault in boot log')
    require(data.count(b'BerryOS boot ') == 1 and data.count(b'READY_DIAG') == 1, 'boot/diagnostic count')
    diag = re.search(rb'READY_DIAG ([^\n]+)\n', data)
    require(diag, 'missing complete READY_DIAG')
    pairs = [item.partition('=') for item in diag[1].decode('ascii').split(' ')]
    require([key for key, _, _ in pairs] == FIELDS and all(sep and re.fullmatch(r'[A-Za-z0-9_.:-]+', value)
            for _, sep, value in pairs), 'malformed or duplicate diagnostic field')
    fields = {key: value for key, _, value in pairs}
    form = product['form']
    require(stamp == form.encode() and fields['form'] == form and fields['product'] == product['name']
            and fields['board'] == product['board'], 'plan/stamp/kernel identity mismatch')
    # At the pre-bsh boundary none of these products has all required handshakes.
    require(fields['state'] == 'UNREADY' and fields['policy'] == 'required', 'premature readiness')
    require(fields['reason'] in ('MISSING_REQUIRED_SVC', 'MISSING_REQUIRED_DEV', 'MISSING_MGMT_NET',
            'MISSING_MGMT_SERIAL', 'PROBE_FAILED') and fields['detail'] in ('absent', 'pending'), 'wrong reason')
    if form == 'server-headless':
        require([fields[k] for k in ('screen', 'gpu', 'appd', 'launcher')] == ['absent', 'none', 'absent', 'absent']
                and fields['net'] in ('pending', 'ok'), 'headless topology')
    elif form == 'watch':
        require(fields['screen'] == 'present' and fields['appd'] == fields['launcher'] == 'absent'
                and fields['target'] == 'watch-shell', 'watch must not impersonate a graphical shell')
    elif form == 'desktop':
        require(fields['screen'] == fields['appd'] == fields['launcher'] == 'present'
                and fields['gpu'] != 'none', 'desktop GUI chain missing')
    else:
        raise ValueError('unexpected form')
    rest = data[diag.end():]
    identity = re.search(rb'os      BerryOS [^\s]+\nmachine aarch64\nboard   ([^\s]+)\nform    ([^\s]+)\n', rest)
    require(identity and b'sysinfo\n' in rest[:identity.start()] and identity.groups() ==
            (product['board'].encode(), stamp), 'bsh sysinfo differs from plan/stamp')
    rest = rest[identity.end():]
    require(rest.count(b'berryctl ready\n') == 1 and len(re.findall(rb'(?m)^state=', rest)) == 1,
            'berryctl reply count')
    reply = rest.split(b'berryctl ready\n', 1)[1]
    require(diag[1] + b'\n' in reply and b'bsh> ' in reply.split(diag[1], 1)[1], 'berryctl verdict mismatch')
    return fields


@contextmanager
def network_fixture():
    # vnet always self-checks the TCP peer and inbound loopback before serving.
    # Share the regular smoke mutex. Never remove somebody else's lock.
    lock = Path('/tmp/berryos-smoke.lock')
    lock.mkdir()
    try:
        (lock / 'pid').write_text(str(os.getpid()))
        with subprocess.Popen([sys.executable, '-B', 'tools/echod.py'], cwd=ROOT, stdout=subprocess.PIPE) as peer:
            try:
                require(b'listening on' in peer.stdout.readline(), 'vnet echo fixture not ready')
                yield
            finally:
                peer.terminate()
    finally:
        (lock / 'pid').unlink(missing_ok=True)
        lock.rmdir()


def boot(cmd, log, timeout):
    """Send only after a prompt and stop only after the final prompt, not at the first marker."""
    deadline = time.monotonic() + timeout
    with log.open('xb') as stream, subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.PIPE,
                                                    stdout=stream, stderr=subprocess.STDOUT) as vm:
        try:
            start = 0
            for command in (b'sysinfo\n', b'berryctl ready\n', None):
                while True:
                    data = log.read_bytes()
                    require(not any(bad in data for bad in FAIL), f'boot failed: {log}')
                    # QEMU's exit status classifies the failure: only a
                    # host-side exit may retry TCG; a guest reset/off (rc=0)
                    # is this leg's own verdict.
                    arm64_accel.require_running(vm, log)
                    if b'bsh> ' in data[start:]:
                        break
                    if time.monotonic() >= deadline:
                        error = TimeoutError if start else arm64_accel.BootTimeout
                        raise error(f'missing bsh prompt before {command!r}: {log}')
                    time.sleep(0.1)
                start = len(data)
                if command:
                    for byte in command:
                        vm.stdin.write(bytes([byte]))
                        vm.stdin.flush()
                        time.sleep(.02)
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()


def run(args, gui, kernel, product_id, form, accelerator=None):
    out = args.output / product_id
    out.mkdir()
    plan = Path(assembler.do_product(product_id, str(out)))
    doc = json.loads(plan.read_text())
    require(doc['product']['form'] == form, 'wrong product route')
    rootfs = ROOT / VERIFY['FORM_ROOTFS'][form]
    log = out / 'serial.log'
    with tempfile.TemporaryDirectory(dir=out) as folder:
        tmp = Path(folder)
        initrd, _ = VERIFY['derive_initrd'](ROOT / 'products' / product_id / 'product.toml', rootfs, tmp, plan)
        stamps = [value for name, value, mode in parse_entries_typed(initrd.read_bytes())
                  if name == b'etc/product-form' and mode == MODE_REG]
        require(stamps == [form.encode()], 'expected one exact product stamp')
        args.image = tmp / 'system.img'
        subprocess.run([sys.executable, '-B', 'tools/mkimage.py', str(args.image), '--efi',
                        'bootloader/berryboot/out/BERRYBOOT.EFI', '--hello', 'bootloader/berryboot/hello.txt',
                        '--kernel', str(kernel), '--initrd', str(initrd), '--size-mib',
                        str(doc['storage']['image_size_mib'])], cwd=ROOT, check=True)
        # Match the production finalization rule: bind to the packed release
        # kernel, not a debug artifact that may have predated this build.
        manifest = tmp / 'manifest.txt'
        text = manifest.read_text(encoding='ascii')
        require(not image_mismatches(args.image, text, BOOT_ENTRIES), 'packed image does not match manifest')
        require(manifest_sha256(text, '/INITRD.BIN') == digest(initrd), 'packed INITRD drift')
        assembler.finalize_packed_plan(plan, manifest)
        doc = json.loads(plan.read_text())
        require(doc['kernel']['measured_sha'] == digest(kernel), 'plan/kernel drift')
        disk = tmp / 'data.img'
        gui['create_data_disk'](disk, with_smoke=False)
        if form == 'server-headless':
            # No framebuffer, emulated input or default graphics device.
            cmd = [args.qemu, '-machine', 'virt', '-cpu', 'cortex-a72', '-m', '128M', '-display', 'none',
                   '-monitor', 'none', '-serial', 'stdio', '-no-reboot', '-kernel', str(kernel),
                   '-fw_cfg', f'name=opt/berry/rootfs0,file={initrd}', '-global', 'virtio-mmio.force-legacy=false',
                   '-drive', f'if=none,id=drv0,format=raw,file={disk}', '-device', 'virtio-blk-device,drive=drv0',
                   '-netdev', 'user,id=net0,hostfwd=tcp:127.0.0.1:18081-:18081',
                   '-device', 'virtio-net-device,netdev=net0']
        else:
            # -kernel lacks a GOP handoff. Boot the real product INITRD via AAVMF instead.
            nvram = tmp / 'vars.fd'
            shutil.copyfile(args.vars, nvram)
            cmd = gui['qemu_command'](args, disk, nvram, tmp / 'qmp', log)
            cmd += ['-net', 'none']
            cmd[cmd.index('-serial') + 1] = 'stdio'
            at = cmd.index('-qmp')
            del cmd[at:at + 2]
            if form == 'desktop':
                at = cmd.index('virtio-tablet-device,id=tab0')
                cmd[at:at + 1] = ['virtio-mouse-device,id=mouse0', '-device', 'virtio-keyboard-device,id=kbd0']
                # Preserve the product's interactive intent and FAST assertions.
                # Host scheduling jitter must not consume the guest's 25 ms band
                # in the middle of the pre-svcmgr ping/pong benchmark.
                cmd += ['-icount', 'shift=1,sleep=off']
        # Keep the product's existing noktest/demo gates, while the shared
        # helper owns CPU, accelerator, and opt/berry/accel injection.
        cmd = arm64_accel.configure(cmd, accelerator or args.accel)
        cmd += ['-fw_cfg', 'name=opt/berry/noktest,string=1',
                '-fw_cfg', 'name=opt/berry/demo-face,string=off']
        with network_fixture() if form == 'server-headless' else nullcontext():
            boot(cmd, log, args.timeout)
        fields = verify(log.read_bytes(), doc['product'], stamps[0])
        print(f'PASS {product_id}: {fields}', flush=True)
        return dict(fields=fields, kernel_sha256=digest(kernel), rootfs_sha256=digest(rootfs),
                    image_sha256=digest(args.image), initrd_sha256=digest(initrd),
                    plan_sha256=digest(plan), serial_sha256=digest(log),
                    boot='fw_cfg' if form == 'server-headless' else 'AAVMF',
                    icount='shift=1,sleep=off' if '-icount' in cmd else None,
                    accelerator=accelerator or args.accel)


def self_test():
    # Cross-language P2 vectors: see svcmgr::product_ready's mask fixtures.
    for name, want in [('qemu-virt-headless', (0x406d, 0x2)), ('qemu-virt-watch', (0x367f1, 0x40000)),
                       ('qemu-virt-rich', (0x197bf1, 0x20000)),
                       ('qemu-virt-phone', (0x37bf9, 0x180000)), ('qemu-virt-tablet', (0x37bf9, 0x180000))]:
        p, _, _ = assembler.resolve_product(name)
        contract = assembler.product_files(p.form, p.name, p.board, p.services, p.capabilities)[assembler.CONTRACT_ENTRY]
        require(contract[32:34] == b'P2' and tuple(int.from_bytes(contract[i:i+4], 'little') for i in (34, 38)) == want,
                f'probe mask drift: {name}')
    product = dict(form='server-headless', board='qemu-virt', name='test')
    line = (b'state=UNREADY product=test board=qemu-virt reason=MISSING_REQUIRED_SVC target=devmgr '
            b'cap=svc:devmgr policy=required detail=absent form=server-headless screen=absent gpu=none '
            b'appd=absent launcher=absent net=pending\n')
    log = (b'BerryOS boot fixture\nREADY_DIAG ' + line + b'bsh> sysinfo\nos      BerryOS 1\nmachine aarch64\n'
           b'board   qemu-virt\nform    server-headless\nbsh> berryctl ready\n' + line + b'bsh> ')
    stamp = b'server-headless'
    verify(log, product, stamp)
    mutations = [(log, b'watch'), (log + b'READY_DIAG ' + line, stamp), (log[:-3], stamp)]
    for key, bad in [(b'form    server-headless', b'form    desktop'), (b'form=server-headless', b'form=watch'),
                     (b'screen=absent', b'screen=present'), (b'state=UNREADY', b'state=READY'),
                     (b'net=pending', b'net=ok'), (b'gpu=none', b'gpu=none gpu=none')]:
        mutations.append((log.replace(key, bad, 1), stamp))
    for data, marker in mutations:
        try:
            verify(data, product, marker)
        except ValueError:
            continue
        raise AssertionError('mutant accepted')
    # An actual mutated emitter output must not yield a publishable initrd.
    from mkcpio import build_archive
    with tempfile.TemporaryDirectory() as d:
        tmp = Path(d)
        plan = Path(assembler.do_product('qemu-virt-watch', str(tmp)))
        p = json.loads(plan.read_text())['product']
        (tmp / 'etc').mkdir()
        for name, value in assembler.product_files(p['form'], p['name'], p['board'], p['services'], p['capabilities']).items():
            (tmp / name).write_bytes(value)
        (tmp / assembler.FORM_ENTRY).write_bytes(stamp)
        (tmp / 'base').write_bytes(build_archive([(b'bin/bsh', b'fixture')]))
        try:
            assembler.inject_product(plan, tmp, tmp / 'base', tmp / 'output')
        except assembler.Reject as exc:
            require('etc/product-form mismatch' in str(exc) and not (tmp / 'output').exists(), 'wrong rejection')
        else:
            raise AssertionError('bad stamp accepted')
    print(f'product-ready self-test PASS: {len(mutations)} receipt mutations + assembly mismatch')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--timeout', type=float, default=240)
    parser.add_argument('--accel', choices=('auto', 'tcg', 'hvf'), default='auto')
    parser.add_argument('--qemu', default='qemu-system-aarch64')
    parser.add_argument('--code', default=os.getenv('AAVMF_CODE', '/opt/homebrew/share/qemu/edk2-aarch64-code.fd'))
    parser.add_argument('--vars', default=os.getenv('AAVMF_VARS', '/opt/homebrew/share/qemu/edk2-aarch64-vars.fd'))
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if not args.output:
        parser.error('--output is required outside --self-test')
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=False)
    kernel = Path(subprocess.check_output(['bash', 'tools/paths.sh', 'kernel-release'], cwd=ROOT, text=True).strip())
    require(kernel.is_file(), 'missing release kernel: just build-release')
    gui = runpy.run_path(str(TOOLS / 'gui8-smoke.py'))
    legs = {}
    receipt = dict(schema='berry.product-ready.v1',
                   evidence='QEMU ARM64 accelerator boot snapshot (CI remains TCG)',
                   accelerator_policy='auto=HVF on Darwin arm64, TCG fallback; CI=TCG',
                   legs=legs, product_ready='NOT_PROVEN', hardware='NOT_PROVEN')
    for key, value in PRODUCTS.items():
        tried = []
        try:
            def attempt(accelerator):
                out = args.output / key
                if out.exists():
                    # Keep the failed attempt's serial.log under its accelerator
                    # instead of deleting it; only this run's fresh --output
                    # tree is ever renamed, never anything outside it.
                    out.rename(args.output / f'{key}.failed-{tried[-1]}')
                tried.append(accelerator)
                attempt_args = argparse.Namespace(**vars(args))
                attempt_args.accel = accelerator
                return run(attempt_args, gui, kernel, key, value, accelerator)

            result, accel_receipt = arm64_accel.with_fallback(
                args.accel, attempt, needs_icount=(value == 'desktop'),
                serial_log=args.output / key / 'serial.log', keep_directory=True)
            legs[key] = dict(result='PASS', **result, **accel_receipt)
        except Exception as exc:
            log = args.output / key / 'serial.log'
            legs[key] = dict(result='FAIL', reason=str(exc), attempted_accels=tried,
                             serial_sha256=digest(log) if log.is_file() else None)
            raise
        finally:
            (args.output / 'receipt.json').write_text(json.dumps(receipt, indent=2) + '\n')


if __name__ == '__main__':
    main()
