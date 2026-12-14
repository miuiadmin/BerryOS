#!/usr/bin/env python3
"""Cold-boot real bsh and retire only a temporary fsmgr after an acknowledged mkdir."""
import argparse
import hashlib
import os
from pathlib import Path
import runpy
import secrets
import shutil
import subprocess
import tempfile
import time

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
USER = ROOT / 'user'
TARGET = 'aarch64-unknown-linux-musl'
smoke = runpy.run_path(str(TOOLS / 'smoke-app-grants.py'))
require = smoke['require']
EXIT = b'eco: fsmgr exited\n'
PROMPT = b'bsh> '


def fixture(tmp):
    # Build the actual service in a disposable sibling, with a test-only
    # normal return AFTER sending one reply. No exit hook in shipping code.
    source = USER / 'bins/fsmgr'
    for name in ['Cargo.toml', 'Cargo.lock']:
        shutil.copyfile(source / name, tmp / name)
    shutil.copytree(source / 'src', tmp / 'src')
    path = tmp / 'src/main.rs'
    text = path.read_text(encoding='utf-8')
    site = '        send_reply(rep_h, &rep, rep_len);'
    require(text.count(site) == 1, 'public reply site changed')
    path.write_text(text.replace(site, site + '''
        if matches!(parse_request(&msg[..nb]), Some(Req::Mkdir { path: b"exitprobe" })) {
            assert_eq!(rep[0], berry_fsproto::ST_OK);
            println!("FSMGR fixture replied");
            return;
        }'''), encoding='utf-8')
    env = dict(os.environ, CARGO_TARGET_DIR=str(tmp / 'target'), RUSTFLAGS='',
               CARGO_ENCODED_RUSTFLAGS='\x1f'.join([
                   '-C', f'linker={TOOLS / "berry-ld"}', '-C', 'linker-flavor=ld.lld',
                   '-C', 'link-arg=-zmax-page-size=4096']))
    subprocess.run(['cargo', 'build', '--release', '--offline', '--locked', '--target', TARGET],
                   cwd=tmp, env=env, check=True)
    recipe = tmp / 'fixture.toml'
    original = (TOOLS / 'rootfs-manifest.toml').read_text(encoding='utf-8')
    member = f'cargo-target/{TARGET}/release/fsmgr'
    require(original.count(member) == 1, 'expected a single fsmgr')
    binary = tmp / 'target' / TARGET / 'release/fsmgr'
    recipe.write_text(original.replace(member, binary.relative_to(USER).as_posix()), encoding='utf-8')
    archive = tmp / 'fixture.cpio'
    host = smoke['command']('rustc', '--print', 'host-tuple')
    mkcpio = TOOLS / 'mkcpio/cargo-target' / host / 'release/mkcpio'
    subprocess.run([mkcpio, archive, '--manifest', recipe], cwd=USER, check=True)
    before = smoke['catalog'](ROOT / 'rootfs.cpio')
    after = smoke['catalog'](archive)
    require(before.keys() == after.keys() and {k for k in before if before[k] != after[k]} == {b'bin/fsmgr'},
            'unexpected test catalog delta')
    require(archive.stat().st_size <= 32 * 1024**2, 'fixture needs one fw_cfg volume')
    return archive


def boot(archive, log, timeout, fault):
    kernel = smoke['command']('bash', 'tools/paths.sh', 'kernel')
    cmd = ['qemu-system-aarch64', '-machine', 'virt', '-cpu', 'cortex-a72', '-accel', 'tcg',
           '-m', '128M', '-nographic', '-monitor', 'none', '-serial', 'stdio', '-net', 'none',
           '-no-reboot', '-kernel', kernel, '-global', 'virtio-mmio.force-legacy=false',
           '-fw_cfg', 'name=opt/berry/noktest,string=1', '-fw_cfg', 'name=opt/berry/demo-face,string=off',
           '-fw_cfg', 'name=opt/berry/rootfs0,file=' + str(archive).replace(',', ',,')]
    deadline = time.monotonic() + timeout
    with log.open('xb') as output, subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.PIPE,
                                                   stdout=output, stderr=subprocess.STDOUT) as vm:
        def wait(marker, start=0):
            while time.monotonic() < deadline:
                data = log.read_bytes().replace(b'\r', b'')
                require(vm.poll() is None and b'panic' not in data and b'KERNEL PANIC' not in data,
                        f'guest fault: {log}')
                pos = data.find(marker, start)
                if pos >= 0:
                    return pos + len(marker)
                time.sleep(.05)
            raise TimeoutError(f'missing {marker!r}: {log}')

        def send(line):
            for byte in line + b'\r':
                vm.stdin.write(bytes([byte]))
                vm.stdin.flush()
                time.sleep(.02)

        try:
            pos = wait(PROMPT)
            send(b'cat /etc/mtab')
            pos = wait(PROMPT, wait(b'/dev/root / fat rw 0 0\n', pos))
            send(b'mkdir exitprobe')
            if fault:
                pos = wait(EXIT, wait(b'FSMGR fixture replied\n', pos))
            else:
                pos = wait(PROMPT, pos)
                send(b'cat /etc/mtab')
                pos = wait(PROMPT, wait(b'/dev/root / fat rw 0 0\n', pos))
            for _ in range(2):
                token = secrets.token_hex(6).encode()
                send(b'echo ' + token)
                pos = wait(PROMPT, wait(b'\n' + token + b'\n', pos))
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    data = log.read_bytes().replace(b'\r', b'')
    require(data.count(EXIT) == data.count(b'FSMGR fixture replied\n') == int(fault), 'wrong exit count')
    require(data.count(b'BerryOS boot ') == 1 and data.count(b'ROOTFS ok src=fwcfg') == 1, 'wrong boot')
    print('PASS', log.name, 'rootfs', hashlib.sha256(archive.read_bytes()).hexdigest(), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--timeout', type=int, default=180)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(prefix='berry-fs-watch-', dir=USER / 'userbins') as tmp:
        test = fixture(Path(tmp))
        boot(ROOT / 'rootfs.cpio', args.output / 'stock.log', args.timeout, False)
        boot(test, args.output / 'exit.log', args.timeout, True)


if __name__ == '__main__':
    main()
