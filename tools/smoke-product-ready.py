#!/usr/bin/env python3
"""Boot the three assembled ARM products and compare the supervisor and shell receipts.

Prerequisite: just build-product-ready. The Watch kernel is built separately
after staging the Watch-only svcmgr. --product selects a diagnostic subset.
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


def kernel_identity(kernel, form, watch_flat):
    """Prove the actual ELF/flat pair, not merely a product stamp in INITRD."""
    require(kernel.is_file(), f'missing {form} release kernel: just build-product-ready')
    payload = kernel.read_bytes()
    require(payload.startswith(b'\x7fELF'), 'expected an ELF kernel')
    result = dict(kernel_sha256=hashlib.sha256(payload).hexdigest(), watch_flat_sha256=None)
    if form == 'watch':
        errors, sha = VERIFY['watch_svcmgr_mismatches'](kernel, watch_flat)
        require(not errors and sha, 'Watch kernel mismatch: ' + '; '.join(errors))
        result['watch_flat_sha256'] = sha
    else:
        require(VERIFY['WATCH_SVCMGR_MARKER'] not in payload, 'Watch svcmgr in a non-Watch kernel')
    return result


def boot_version(entries):
    # Developer images can carry -dirty; this is not the clean-tree release gate.
    versions = [(v, mode) for k, v, mode in entries if k == b'.berryver']
    require(len(versions) == 1 and versions[0][1] == MODE_REG, 'expected one regular .berryver')
    match = re.fullmatch(rb'(?:[0-9a-f]{12}(?:-dirty)?|nogit)\|level [1-9][0-9]*\|v([^\s|]+)', versions[0][0])
    require(match, 'malformed .berryver')
    return match[1]


# sched/src/stats.rs emits the full intent vector and optional per-band counters
# under the print lock. Only a complete line may interrupt a typed command.
SCHED_LINE = re.compile(
    rb'SCHED picks i:UNSPEC=\d+ LATCRIT=\d+ INTERACTIVE=\d+ UTILITY=\d+ BACKGROUND=\d+ MAINT=\d+'
    rb'(?: \|(?: band\d+ picks=\d+ rt=\d+cy(?: ovr=\d+)?)+)?\n')


# berry-power/src/main.rs emits this heartbeat on the desktop UART too.
# Match its entire line, not a prefix that could swallow command bytes.
POWER_LINE = re.compile(
    rb'PWRT tick n=\d+ util=\d+ cap=(?:none|\d+@\d+) freq=\d+/\d+/\d+/\d+ dsu=\d+'
    rb' jank=\d+ p4=\d+ gn=\d+ pcc=\d+/\d+ puc=(?:skip|-?\d+) sample=(?:Fresh|Hold|Expired)'
    rb'(?: fr=\d+/\d+/\d+)?\n')


def command_reply(window, command, *, desktop=False):
    """Consume one exact, prompted command. Never edit its reply or the raw log.

    The kernel writes bounded intent diagnostics to the same UART while bsh
    echoes input a byte at a time. Only known, complete diagnostics can intervene.
    """
    prompt = b'bsh> '
    require(window.count(prompt) == 1, f'expected one prompt for {command!r}')
    tail = window.partition(prompt)[2]
    diagnostics = (b'intent: hop budget cap (send)\n', b'intent: hop cap (recv)\n',
                   b'intent: chain budget cap (recv)\n')
    for byte in command + b'\n':
        while tail.startswith(diagnostics) or SCHED_LINE.match(tail) or (desktop and POWER_LINE.match(tail)):
            tail = tail.partition(b'\n')[2]
        require(tail[:1] == bytes([byte]), f'broken echo for {command!r}')
        tail = tail[1:]
    return tail


def verify(data, product, stamp, version, *, preset=()):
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
    def one_before(pattern):
        matches = list(re.finditer(pattern, data, flags=re.M))
        require(len(matches) == 1 and matches[0].end() <= diag.start(), f'missing, repeated or late: {pattern!r}')
        return matches[0]

    def optional(target, cap):
        caps = product['capabilities']
        require(caps['optional'] == [cap] and cap not in caps['required'], 'unexpected optional capability set')
        require((fields['state'], fields['reason'], fields['policy'], fields['detail'], fields['target'], fields['cap']) ==
                ('DEGRADED', 'OPTIONAL_DEGRADED', 'optional', 'unavailable', target, cap),
                f'expected only {cap} to be degraded; got {fields["state"]} {fields["target"]}')

    if form == 'server-headless':
        optional('mgmt-net', 'mgmt:net')
        require({'mgmt:serial', 'net:stack'} <= set(product['capabilities']['required'])
                and 'mgmt-net' in product['services']['optional'], 'wrong headless contract')
        tcp = one_before(rb'^TCP ok echo=64$')
        listener = one_before(rb'^LSN ok n=7$')
        require(tcp.start() < listener.start(), 'listener proof before TCP')
        require([fields[k] for k in ('screen', 'gpu', 'appd', 'launcher')] == ['absent', 'none', 'absent', 'absent']
                and fields['net'] == 'ok', 'headless topology')
    elif form == 'watch':
        # The Watch consumer must present a real frame before reporting the
        # product contract's one optional missing capability. A generic kernel
        # that reports a missing watch-shell is not a successful Watch boot.
        optional('crown', 'input:crown')
        require('watch-shell' in product['services']['required'], 'wrong Watch contract')
        one_before(rb'^watch-shell: presented seq=[1-9][0-9]* split=0$')
        require(fields['screen'] == 'present' and fields['gpu'] == 'ok'
                and fields['appd'] == fields['launcher'] == fields['net'] == 'absent', 'wrong Watch topology')
    elif form == 'desktop':
        optional('touch', 'input:touch')
        require({'input:keyboard', 'input:pointer', 'display:primary'} <= set(product['capabilities']['required'])
                and {'desktop-shell', 'berry-launcher'} <= set(product['services']['required']), 'wrong desktop contract')
        require(preset and len(set(preset)) == len(preset), 'empty or duplicated app preset')
        devices = one_before(rb'^gui-inputd: up slot=\d+ q=\d+x\d+B rel kb=slot \d+$')
        launch = one_before(rb'^LAUNCH v=1 wmax=\d+ \d+x\d+ input=([1-9]\d*)$')
        armed = one_before(rb'^launcher: input poll armed h=([1-9]\d*)$')
        shown = one_before(rb'^LAUNCH ok$')
        frame = one_before(rb'^launcher: shell=([^ ]+) presented=([0-9]+) apps=([0-9]+) ack=(true|false)$')
        require(devices.start() < launch.start() < armed.start() < shown.start() < frame.start()
                and launch[1] == armed[1], 'desktop input subscription or presentation order')
        require(frame.groups() == (b'desktop-shell', b'1', str(len(preset)).encode(), b'true'),
                'desktop shell did not acknowledge the complete catalog and first frame')
        require(fields['screen'] == fields['appd'] == fields['launcher'] == 'present'
                and fields['gpu'] == 'ok' and fields['net'] == 'pending', 'desktop GUI chain missing')
    else:
        raise ValueError('unexpected form')
    rest = data[diag.end():]
    identities = list(re.finditer(rb'(?m)^os      BerryOS ([^\s]+)\nmachine aarch64\nboard   ([^\s]+)\nform    ([^\s]+)\n', rest))
    require(len(identities) == 1, 'expected one complete bsh sysinfo block')
    identity = identities[0]
    require(not command_reply(rest[:identity.start()], b'sysinfo', desktop=form == 'desktop').strip(),
            'unexpected data before sysinfo reply')
    require(identity.groups() == (version, product['board'].encode(), stamp),
            f'bsh sysinfo differs from version/plan/stamp: observed {identity.groups()!r}')
    rest = rest[identity.end():]
    require(len(re.findall(rb'(?m)^state=', rest)) == 1 and rest.count(b'bsh> ') == 2, 'berryctl reply count')
    reply = command_reply(rest.rsplit(b'bsh> ', 1)[0], b'berryctl ready', desktop=form == 'desktop')
    require(reply == diag[1] + b'\n', 'berryctl verdict mismatch')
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
                    # Each command fits in one PL011 FIFO. Under -icount a
                    # wall-time delay after each byte can inject entire guest
                    # heartbeat periods in the middle of an echoed command.
                    require(len(command) <= 16 and vm.stdin.write(command) == len(command),
                            'incomplete console command')
                    vm.stdin.flush()
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()


def run(args, gui, kernel, product_id, form, identity, accelerator=None):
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
        entries = list(parse_entries_typed(initrd.read_bytes()))
        stamps = [value for name, value, mode in entries
                  if name == b'etc/product-form' and mode == MODE_REG]
        require(stamps == [form.encode()], 'expected one exact product stamp')
        version = boot_version(entries)
        require(version == (ROOT / 'user/berry-libc/uname-release.txt').read_bytes().strip(),
                'INITRD .berryver differs from the uname release snapshot')
        identity.update(form_stamp=stamps[0].decode(), version=version.decode('ascii'),
                        rootfs_sha256=digest(rootfs), initrd_sha256=digest(initrd))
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
        require(doc['kernel']['measured_sha'] == identity['kernel_sha256'] == digest(kernel), 'plan/kernel drift')
        identity.update(image_sha256=digest(args.image), plan_sha256=digest(plan))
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
            if form == 'watch':
                cmd[cmd.index('-m') + 1] = '192M'
            if form == 'desktop':
                at = cmd.index('virtio-tablet-device,id=tab0')
                cmd[at:at + 1] = ['virtio-mouse-device,id=mouse0', '-device', 'virtio-keyboard-device,id=kbd0']
                # Preserve the product's interactive intent and FAST assertions.
                # Keep the guest clock instruction-driven through the
                # pre-svcmgr ping/pong benchmark, independent of host load.
                cmd += ['-icount', 'shift=1,sleep=off']
        # Keep the product's existing noktest/demo gates, while the shared
        # helper owns CPU, accelerator, and opt/berry/accel injection.
        cmd = arm64_accel.configure(cmd, accelerator or args.accel)
        cmd += ['-fw_cfg', 'name=opt/berry/noktest,string=1',
                '-fw_cfg', 'name=opt/berry/demo-face,string=off']
        with network_fixture() if form == 'server-headless' else nullcontext():
            boot(cmd, log, args.timeout)
        fields = verify(log.read_bytes(), doc['product'], stamps[0], version, preset=doc['apps']['preset'])
        print(f'PASS {product_id}: {fields}', flush=True)
        return dict(fields=fields, **identity, serial_sha256=digest(log),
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
        # The P2 digest covers the declared product identity as well as the
        # masks. A product-name swap therefore cannot reuse this contract;
        # same-bit shell aliases remain a runtime receipt concern, so the
        # exact shell line mutations below are kept as a separate gate.
        swapped = assembler.product_files(p.form, p.name + '-swap', p.board, p.services,
                                          p.capabilities)[assembler.CONTRACT_ENTRY]
        require(swapped[:32] != contract[:32], f'product identity not bound: {name}')
        for entry in (contract, swapped):
            require(hashlib.sha256(p.form.encode() + b'\n' + entry[32:]).digest() == entry[:32],
                    f'P2 form/body digest mismatch: {name}')
    product = dict(form='server-headless', board='qemu-virt', name='test', services=dict(optional=['mgmt-net']),
                   capabilities=dict(optional=['mgmt:net'], required=['mgmt:serial', 'net:stack']))
    line = (b'state=DEGRADED product=test board=qemu-virt reason=OPTIONAL_DEGRADED target=mgmt-net '
            b'cap=mgmt:net policy=optional detail=unavailable form=server-headless screen=absent gpu=none '
            b'appd=absent launcher=absent net=ok\n')
    network = b'TCP ok echo=64\nLSN ok n=7\n'
    log = (b'BerryOS boot fixture\n' + network + b'READY_DIAG ' + line + b'bsh> sysinfo\nos      BerryOS 1\nmachine aarch64\n'
           b'board   qemu-virt\nform    server-headless\nbsh> berryctl ready\n' + line + b'bsh> ')
    stamp = b'server-headless'
    verify(log, product, stamp, b'1')
    sched = (b'SCHED picks i:UNSPEC=0 LATCRIT=0 INTERACTIVE=2 UTILITY=3 BACKGROUND=5160 MAINT=0'
             b' | band2 picks=2 rt=9471cy band3 picks=3 rt=14185cy band4 picks=5160 rt=2642141cy\n')
    split = log.replace(b'berryctl ready', b'berryctl r' + sched + b'eady')
    verify(split, product, stamp, b'1')
    mutations = [(log, b'watch'), (log + b'READY_DIAG ' + line, stamp), (log[:-3], stamp)]
    mutations.extend((data, stamp) for data in (
        split.replace(b'9471cy', b'9471junk'), split.replace(b'eady\n', b'edy\n'),
        log.replace(b'machine aarch64', b'mach' + sched + b'ine aarch64'),
        log.replace(b'berryctl ready\nstate=', b'berryctl ready\nsta' + sched + b'te=')))
    for key, bad in [(b'os      BerryOS 1', b'os      BerryOS 2'), (b'sysinfo\n', b'sysinfo\nsysinfo\n'),
                     (b'board   qemu-virt', b'board   unknown'),
                     (b'form    server-headless', b'form    desktop'), (b'form=server-headless', b'form=watch'),
                     (b'screen=absent', b'screen=present'), (b'state=DEGRADED', b'state=READY'),
                     (b'net=ok', b'net=pending'), (b'gpu=none', b'gpu=none gpu=none'),
                     (network, b''), (network, network * 2), (network, b'LSN ok n=7\nTCP ok echo=64\n')]:
        mutations.append((log.replace(key, bad, 1), stamp))
    for data, marker in mutations:
        try:
            verify(data, product, marker, b'1')
        except ValueError:
            continue
        raise AssertionError('mutant accepted')
    desktop = dict(form='desktop', board='qemu-virt', name='test',
                   services=dict(required=['desktop-shell', 'berry-launcher']),
                   capabilities=dict(optional=['input:touch'], required=['input:keyboard', 'input:pointer', 'display:primary']))
    gui = (b'gui-inputd: up slot=30 q=64x8B rel kb=slot 29\nLAUNCH v=1 wmax=15 800x600 input=65545\n'
           b'launcher: input poll armed h=65545\nLAUNCH ok\nlauncher: shell=desktop-shell presented=1 apps=2 ack=true\n')
    desktop_line = (b'state=DEGRADED product=test board=qemu-virt reason=OPTIONAL_DEGRADED target=touch '
                    b'cap=input:touch policy=optional detail=unavailable form=desktop screen=present gpu=ok '
                    b'appd=present launcher=present net=pending\n')
    screen = log.replace(network, gui).replace(line, desktop_line).replace(b'form    server-headless', b'form    desktop')
    def check_screen(data):
        return verify(data, desktop, b'desktop', b'1', preset=['app/A.bap', 'app/B.bap'])
    check_screen(screen)
    heartbeat = (b'PWRT tick n=100 util=15 cap=none freq=0/0/0/250000 dsu=250000 jank=0 p4=0 gn=0 '
                 b'pcc=0/0 puc=skip sample=Fresh fr=0/0/0\n')
    echo = b'berryctl ready'
    check_screen(screen.replace(echo, sched + heartbeat + echo))
    for bad in (heartbeat[:-1], heartbeat.replace(b'Fresh', b'Unknown'), heartbeat.replace(b'0/0/0\n', b'0/0\n')):
        try:
            check_screen(screen.replace(echo, bad + echo))
        except ValueError:
            continue
        raise AssertionError('malformed power heartbeat accepted')
    try:
        verify(log.replace(echo, heartbeat + echo), product, stamp, b'1')
    except ValueError:
        pass
    else:
        raise AssertionError('headless echo accepted a desktop-only heartbeat')
    desktop_mutants = [(b'ack=true', b'ack=false'), (b'input=65545', b'input=0'), (b'h=65545', b'h=65546'),
                       (b'apps=2', b'apps=1'), (b'presented=1', b'presented=0'), (gui, gui * 2),
                       (b'desktop-shell', b'phone-shell'), (b'LAUNCH ok\n', b''), (b'gpu=ok', b'gpu=pending'),
                       (b'input:touch', b'input:pointer'), (b'state=DEGRADED', b'state=UNREADY'),
                       (b'rel kb=slot 29', b'abs'), (b'target=touch', b'target=screen'),
                       (b'ready\nstate=', b'ready\n' + heartbeat + b'state='),
                       (b'machine aarch64', b'machine ' + heartbeat + b'aarch64')]
    for old, new in desktop_mutants:
        try:
            check_screen(screen.replace(old, new))
        except ValueError:
            continue
        raise AssertionError(f'desktop mutation accepted: {old!r}')
    # Real UART interleaving: the first echo byte can precede both messages.
    watch = dict(form='watch', board='qemu-virt', name='test', services=dict(required=['watch-shell']),
                 capabilities=dict(optional=['input:crown'], required=['input:touch']))
    verdict = (b'state=DEGRADED product=test board=qemu-virt reason=OPTIONAL_DEGRADED target=crown '
               b'cap=input:crown policy=optional detail=unavailable form=watch screen=present gpu=ok '
               b'appd=absent launcher=absent net=absent\n')
    frame = b'watch-shell: presented seq=34 split=0\n'
    trace = (log.replace(network, b'').replace(line, verdict).replace(b'READY_DIAG ', frame + b'READY_DIAG ')
             .replace(b'form    server-headless', b'form    watch')
             .replace(b'sysinfo\n', b'sintent: hop budget cap (send)\nintent: chain budget cap (recv)\nysinfo\n'))
    verify(trace, watch, b'watch', b'1')
    watch_mutations = [(frame, b''), (frame, frame * 2), (frame, frame.replace(b'watch-shell', b'desktop-shell')),
                       (b'split=0', b'split=1'),
                       (b'ysinfo', b'ysinf'), (b'hop budget cap', b'other'), (b'optional', b'required'),
                       (b'input:crown', b'input:touch'), (b'gpu=ok', b'gpu=pending'),
                       (b'target=crown', b'target=watch-shell'), (b'launcher=absent', b'launcher=present'),
                       (b'state=DEGRADED', b'state=READY'), (b'form    watch', b'form    unknown')]
    for old, bad in watch_mutations:
        try:
            verify(trace.replace(old, bad), watch, b'watch', b'1')
        except ValueError:
            continue
        raise AssertionError(f'Watch mutation accepted: {old!r}')
    # An actual mutated emitter output must not yield a publishable initrd.
    from mkcpio import build_archive
    with tempfile.TemporaryDirectory() as d:
        tmp = Path(d)
        elf, flat = tmp / 'kernel', tmp / 'svcmgr.bin'
        flat.write_bytes(b'test' + VERIFY['WATCH_SVCMGR_MARKER'])
        elf.write_bytes(b'\x7fELF' + flat.read_bytes())
        assert kernel_identity(elf, 'watch', flat)['watch_flat_sha256'] == digest(flat)
        for form, payload in [('desktop', elf.read_bytes()), ('watch', b'not ELF'),
                              ('watch', b'\x7fELF' + VERIFY['WATCH_SVCMGR_MARKER']), ('watch', b'\x7fELFgeneric')]:
            elf.write_bytes(payload)
            try:
                kernel_identity(elf, form, flat)
            except ValueError:
                continue
            raise AssertionError('mismatched kernel accepted')
        assert kernel_identity(elf, 'desktop', flat)['watch_flat_sha256'] is None
        entry = (b'.berryver', b'abcdef012345-dirty|level 1|v0.2.1-beta.9', MODE_REG)
        assert boot_version([entry]) == b'0.2.1-beta.9'
        for entries in ([], [entry, entry], [entry, (entry[0], entry[1], 0)], [(entry[0], b'bad', MODE_REG)]):
            try:
                boot_version(entries)
            except ValueError:
                continue
            raise AssertionError('invalid build stamp accepted')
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
    print(f'product-ready self-test PASS: {len(mutations)} receipt + {len(desktop_mutants)} desktop + {len(watch_mutations)} Watch + 4 kernel + 4 version + assembly mismatch')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--product', choices=tuple(PRODUCTS), help='diagnose one product; never claims the full matrix')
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
    generic = Path(subprocess.check_output(['bash', 'tools/paths.sh', 'kernel-release'], cwd=ROOT, text=True).strip())
    watch_dir = ROOT / 'cargo-target/ready-watch'
    gui = runpy.run_path(str(TOOLS / 'gui8-smoke.py'))
    legs = {}
    receipt = dict(schema='berry.product-ready.v1',
                   evidence='QEMU ARM64 accelerator boot snapshot (CI remains TCG)',
                   accelerator_policy='auto=HVF on Darwin arm64, TCG fallback; CI=TCG',
                   scope=args.product or 'matrix', legs=legs, product_ready='NOT_PROVEN', hardware='NOT_PROVEN')
    for key, value in PRODUCTS.items():
        if args.product and key != args.product:
            continue
        tried = []
        identity = {}
        try:
            kernel = watch_dir / 'aarch64-unknown-none/release/berry-kernel' if value == 'watch' else generic
            identity = kernel_identity(kernel, value, watch_dir / 'svcmgr.bin')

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
                return run(attempt_args, gui, kernel, key, value, identity, accelerator)

            result, accel_receipt = arm64_accel.with_fallback(
                args.accel, attempt, needs_icount=(value == 'desktop'),
                serial_log=args.output / key / 'serial.log', keep_directory=True)
            legs[key] = dict(result='PASS', **result, **accel_receipt)
        except Exception as exc:
            log = args.output / key / 'serial.log'
            legs[key] = dict(result='FAIL', reason=str(exc), attempted_accels=tried, **identity,
                             serial_sha256=digest(log) if log.is_file() else None)
            raise
        finally:
            (args.output / 'receipt.json').write_text(json.dumps(receipt, indent=2) + '\n')


if __name__ == '__main__':
    main()
