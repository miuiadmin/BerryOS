#!/usr/bin/env python3
"""Boot an isolated ARM64 EFI diagnostics disk. Never patch the stock artifacts."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess as sp
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
USER = ROOT / 'user'
TARGET = 'aarch64-unknown-linux-musl'
TX = re.compile(rb'BFR TX target=(\d+) period=(\d+) done=(\d+) misses=([1-4]) sent=1\n')
PM = re.compile(rb'BFR PM stamp=(\d+) at=(\d+) floor=(\d+) status=0 fr=(\d+)/(\d+)/(\d+)\n')
TTL = 250_000_000
# The debug EFI kernel deliberately executes two fault isolation tests.
BOOT_TESTS = (
    b'[exc] inject brk #0x42', b'=== EXCEPTION: sync (current-EL SPx) ===',
    b'EC=0x000000000000003c (BRK)  ISS=0x0000000000000042',
    b'[exc] brk recovered (eret ok)', b'=== EXCEPTION: sync (from EL0, user) ===',
    b'EC=0x0000000000000024 (D-abort(lower))', b'PC  =0x0000000000001004',
    b'FAR=0x0000000040000000', b"G1.5: kill user task 'user_rogue_ptr'",
    b'G1.5 ok (rogue dead, abuser alive, canaries alive)',
)


def require(ok, message):
    if not ok:
        raise ValueError(message)


def verify(raw):
    data = raw.replace(b'\r', b'')
    require(data.count(b'BerryOS boot ') == 1 and data.count(b'BFR link ready') == 1,
            'expected one boot and one private link')
    require(data.count(b'=== EXCEPTION') == 2 and not any(x in data.lower() for x in
            (b'kernel panic', b'ver mix', b'guifbd died', b'berry-power died')),
            'guest fault, restart or mismatched build')
    boot = data.index(b'BerryOS boot ')
    ready = data.index(b'BFR link ready')
    boundary = data.find(b'FBW ok', boot)
    cursor = boot
    for marker in BOOT_TESTS:
        found = data.find(marker, cursor, boundary)
        require(found >= 0, f'missing ordered boot self-test: {marker!r}')
        cursor = found + len(marker)
    end = data.find(b'BFR workload complete', ready)
    require(boot < data.find(b'FBW ok', boot) < ready < end, 'missing framebuffer or gfxdemo evidence')
    clients = [tuple(map(int, row)) for row in re.findall(
        rb'BFR CLIENT target=(\d+) done=(\d+) token=(\d+)\n', data[ready:end])]
    require(len(clients) == 3 and len({c[2] for c in clients}) == 3
            and all(0 < t <= d and token for t, d, token in clients)
            and all(a[1] < b[0] for a, b in zip(clients, clients[1:])), 'bad client callback sequence')
    rows = [(m.start(), *map(int, m.groups())) for m in PM.finditer(data, ready, end)]
    # Delivery may preempt the sender before its printf. Join on the actual
    # completion timestamp, not an assumed ordering of two console writers.
    for tx in TX.finditer(data, ready, end):
        target, period, done, misses = map(int, tx.groups())
        if not any(c[:2] == (target, done) for c in clients):
            continue
        if not (target > 0 and period > 0 and done - target >= 60_000_000
                and done - target > period // 2):
            continue
        for pos, stamp, at, floor, accepted, rejected, applied in rows:
            if not (stamp == done and 0 <= at - done <= TTL and floor == misses * 128
                    and accepted >= applied >= 1 and rejected == 0):
                continue
            for pos2, stamp2, release, value, a, r, p in rows:
                if (pos2 > pos and stamp2 == stamp and release > done + TTL and value == 0
                        and (a, r, p) == (accepted, rejected, applied)):
                    return dict(target=target, period=period, done=done, misses=misses,
                                applied_at=at, floor=floor, released_at=release,
                                fr=[a, r, p], log_sha256=hashlib.sha256(raw).hexdigest())
    raise ValueError('no correlated successful boost and expired withdrawal')


def self_test():
    good = (b'BerryOS boot x\n' + b'\n'.join(BOOT_TESTS) + b'\nFBW ok\nBFR link ready\n'
            b'BFR TX target=100000000 period=16000000 done=160000000 misses=1 sent=1\n'
            b'BFR PM stamp=160000000 at=180000000 floor=128 status=0 fr=1/0/1\n'
            b'BFR PM stamp=160000000 at=410000001 floor=0 status=0 fr=1/0/1\n'
            b'BFR CLIENT target=100000000 done=160000000 token=1\n'
            b'BFR CLIENT target=500000000 done=560000000 token=2\n'
            b'BFR CLIENT target=900000000 done=960000000 token=3\nBFR workload complete\n')
    require(verify(good.replace(b'\n', b'\r\n'))['floor'] == 128, 'valid receipt rejected')
    for old, new in [(b'brk recovered', b'brk failed'), (b'user_rogue_ptr', b'guifbd'),
                     (b'FBW ok', b'FBW ok\n=== EXCEPTION'), (b'FBW ok', b'FBW ok\nKERNEL PANIC'),
                     (b'BerryOS boot ', b'BerryOS boot x\nBerryOS boot '), (b'BFR link ready', b''),
                     (b'sent=1', b'sent=0'), (b'floor=128', b'floor=256'), (b'floor=0', b'floor=128'),
                     (b'status=0', b'status=-1'), (b'410000001', b'410000000'), (b'fr=1/0/1', b'fr=0/0/0'),
                     (b'stamp=160000000', b'stamp=160000001'), (b'BFR workload', b'kernel panic'), (b'token=3', b'token=1'),
                     (b'CLIENT target=100000000', b'CLIENT target=100000001'),
                     (b'180000000', b'420000000'), (b'target=100000000', b'target=159999999')]:
        try:
            verify(good.replace(old, new, 1))
        except ValueError:
            continue
        raise AssertionError(old)
    print('frame-link verifier: positive and 18 negative fixtures passed')


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def build(tmp):
    from mkapp import _cpio_entries_typed
    host = sp.check_output(['rustc', '--print', 'host-tuple'], text=True).strip()
    kernel = Path(sp.check_output(['bash', 'tools/paths.sh', 'kernel'], text=True).strip()).resolve()
    recipe = (ROOT / 'tools/rootfs-manifest.toml').read_text()
    base = ROOT / 'rootfs.cpio'
    expected = {}
    flags = f'-C linker={ROOT}/tools/berry-ld -C linker-flavor=ld.lld -C link-arg=-zmax-page-size=4096'
    for name in ('guifbd', 'berry-power', 'gfxdemo'):
        sp.run(['cargo', 'build', '--locked', '--release', '--target', TARGET, '--features', 'frame-probe',
                '--manifest-path', f'bins/{name}/Cargo.toml'], cwd=USER, check=True,
               env=dict(os.environ, CARGO_TARGET_DIR=str(tmp/'target'), RUSTFLAGS=flags))
        slot = f'cargo-target/{TARGET}/release/{name}'
        elf = tmp/'target'/TARGET/'release'/name
        require(recipe.count(slot) == 1, 'unexpected manifest slot')
        recipe = recipe.replace(slot, elf.relative_to(USER).as_posix())
        expected['bin/'+name] = digest(elf)
    manifest = tmp/'manifest.toml'
    manifest.write_text(recipe)
    initrd = tmp/'probe.cpio'
    sp.run([ROOT/'tools/mkcpio/cargo-target'/host/'release/mkcpio', initrd, '--manifest', manifest],
           cwd=USER, check=True)

    def catalog(path):
        entries = list(_cpio_entries_typed(path.read_bytes()))
        out = {k.decode(): (mode, hashlib.sha256(data).hexdigest()) for k, mode, data in entries}
        require(len(entries) == len(out), 'duplicate cpio entry')
        return out

    before, after = catalog(base), catalog(initrd)
    require(before.keys() == after.keys() and {k for k in before if before[k] != after[k]} == set(expected),
            'diagnostic archive must change exactly two services and the diagnostic client')
    for k, sha in expected.items():
        require(after[k] == (before[k][0], sha), 'wrong probe or file mode')
    sp.run(['cargo', 'build', '--release', '--manifest-path', 'tools/mkimage/Cargo.toml', '--target', host],
           env=dict(os.environ, CARGO_TARGET_DIR=str(tmp/'mkimage')), check=True)
    disk = tmp/'diagnostic.img'
    sp.run([tmp/'mkimage'/host/'release/mkimage', disk, '--efi', 'bootloader/berryboot/out/BERRYBOOT.EFI',
            '--hello', 'bootloader/berryboot/hello.txt', '--kernel', kernel, '--initrd', initrd,
            '--size-mib', '96'], check=True)
    return disk, dict(kernel=digest(kernel), base=digest(base), initrd=digest(initrd),
                      disk=digest(disk), services=expected)


def run():
    out = ROOT/'out/logs/frame-link'
    out.mkdir(parents=True, exist_ok=False)
    qemu = shutil.which('qemu-system-aarch64')
    require(qemu, 'missing QEMU')
    default = Path(qemu).resolve().parents[1]/'share/qemu/edk2-aarch64-code.fd'
    firmware = Path(os.environ.get('AAVMF_CODE', default))
    require(firmware.is_file(), f'missing {firmware}')
    with tempfile.TemporaryDirectory(dir=USER/'userbins') as td:
        tmp = Path(td)
        disk, facts = build(tmp)
        facts.update(commit=sp.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip(), firmware=digest(firmware))
        sp.run([sys.executable, 'tools/mkvars.py', tmp/'vars.fd'], check=True)
        log = out/'serial.log'
        args = [qemu, '-machine', 'virt', '-cpu', 'cortex-a72', '-m', '256M', '-display', 'none',
                '-monitor', 'none', '-serial', 'stdio', '-no-reboot', '-pflash', firmware,
                '-pflash', tmp/'vars.fd', '-drive', f'if=none,file={disk},format=raw,id=bb,snapshot=on',
                '-device', 'qemu-xhci', '-device', 'usb-storage,drive=bb', '-device', 'ramfb']
        with log.open('xb') as stream, sp.Popen(args, stdin=sp.DEVNULL, stdout=stream, stderr=sp.STDOUT) as proc:
            deadline = time.monotonic() + 360
            try:
                while proc.poll() is None and time.monotonic() < deadline:
                    if b'BFR workload complete' in log.read_bytes():
                        break
                    time.sleep(0.5)
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(8)
                    except sp.TimeoutExpired:
                        proc.kill()
                        proc.wait()
        require(facts['commit'][:12].encode() in log.read_bytes(), 'guest checkout mismatch')
        facts['receipt'] = verify(log.read_bytes())
        (out/'receipt.json').write_text(json.dumps(facts, sort_keys=True, indent=2)+'\n')
        print(json.dumps(facts, sort_keys=True))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument('--self-test', action='store_true')
    group.add_argument('--verify', type=Path)
    args = parser.parse_args()
    if args.self_test:
        self_test()
    elif args.verify:
        print(json.dumps(verify(args.verify.read_bytes()), sort_keys=True))
    else:
        run()
