#!/usr/bin/env python3
"""Desktop plug smoke (round 07 of the governance master plan): the
DesktopEnvOverlay protocol served on the guest, driven headless.

Boot form: the stock ARM64 smoke image (kernel + fw_cfg rootfs0) with two
injected cpio entries — `etc/boot-params.toml` (gui = false, the headless
gate) and the sentinel `etc/desktop-plug` (svcmgr's cpio-gated selftest: no
sentinel = zero new boot-log lines, so every existing smoke stays
byte-stable). The selftest drives `berryctl desktop status/install/
uninstall` over the svcctl wire protocol through svcmgr's serve face and
relays the single-line receipts to the serial log.

Assertions (berry.desktop-plug.v1):
- headless baseline: `bootparams gui=off` + the first
  status reports installed=0 mask=0x00 refs=0 assets=0;
- two plug rounds: install ok → status installed=1 assets=3 → uninstall ok,
  twice; assets=3 counts protocol model entries only, not rootfs files;
- zero-refs gate: while a slot runs and a ref is held, uninstall is refused
  (st=6) and after draining it succeeds; runtime rollback is deferred;
- no GUI chain markers (the headless form never spawns them).
"""
import argparse
import hashlib
import json
import re
import subprocess
import sys
import time
from pathlib import Path
import runpy

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
smoke = runpy.run_path(str(TOOLS / 'smoke-app-grants.py'))
require = smoke['require']


def boot(kernel, rootfs, log, timeout):
    args = ['qemu-system-aarch64', '-machine', 'virt', '-cpu', 'cortex-a72', '-m', '128M',
            '-accel', 'tcg', '-nographic', '-monitor', 'none', '-serial', 'stdio', '-net', 'none',
            '-kernel', kernel,
            '-fw_cfg', 'name=opt/berry/rootfs0,file=' + str(rootfs).replace(',', ',,'),
            '-global', 'virtio-mmio.force-legacy=false', '-device', 'virtio-tablet-device,id=tab0',
            '-no-reboot']
    deadline = time.monotonic() + timeout
    with log.open('xb') as stream:
        vm = subprocess.Popen(args, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=stream,
                              stderr=subprocess.STDOUT)
        try:
            while time.monotonic() < deadline:
                data = log.read_bytes().replace(b'\r', b'')
                require(b"kill user task 'user_svcmgr'" not in data, f'supervisor died: {log}')
                require(b'KERNEL PANIC' not in data, f'kernel panic: {log}')
                if b'desktop: uninstall refused st=6' in data:
                    # 负例回执出现后再等收口轮的 ok（终态断言在日志全量上做）。
                    if data.count(b'desktop: uninstall ok') >= 2:
                        break
                require(vm.poll() is None and b'EXC panic' not in data, f'boot failed: {log}')
                time.sleep(0.25)
            else:
                raise TimeoutError(f'missing desktop plug receipts: {log}')
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    return log.read_bytes().replace(b'\r', b'')


def verify(data, log):
    require(b'bootparams gui=off' in data, f'kernel did not read gui=false: {log}')
    lines = data.splitlines(keepends=True)
    base = b'desktop: status installed=0 mask=0x00 refs=0 assets=0\n'
    installed = b'desktop: status installed=1 mask=0x00 refs=0 assets=3\n'
    install = b'desktop: install ok\n'
    uninstall = b'desktop: uninstall ok\n'
    refused = b'desktop: uninstall refused st=6\n'
    expected = [base, install, installed, uninstall, base, install, installed, refused, uninstall, base]
    require(lines.count(base) == 3, f'headless baseline status x3 expected: {log}')
    require(lines == [line for line in lines if line not in (b'',)] and all(
        line in (base, install, installed, uninstall, refused) or
        not line.startswith(b'desktop:') for line in lines), f'unknown desktop receipt: {log}')
    desktop_lines = [line for line in lines if line.startswith(b'desktop:')]
    require(desktop_lines == expected, f'desktop receipt order/terminal mismatch: {log}')
    require(desktop_lines.count(install) == 2 and desktop_lines.count(installed) == 2,
            f'install/status rounds mismatch: {log}')
    require(desktop_lines.count(uninstall) == 2 and desktop_lines.count(refused) == 1,
            f'uninstall/refusal counts mismatch: {log}')
    for absent in (b'FBW ok', b'FBSERVE ok', b'LAUNCH ok', b'APPUI ok'):
        require(absent not in data, f'headless form must not spawn GUI chain ({absent!r}): {log}')
    return {
        'schema': 'berry.desktop-plug.v1',
        'commit': subprocess.run(['git', 'rev-parse', 'HEAD'], cwd=ROOT,
                                 capture_output=True, text=True, check=True).stdout.strip(),
        'log': log.name,
        'sha256': hashlib.sha256(data).hexdigest(),
        'rounds': 2,
        'chain': 'status0>install>status1>uninstall>status0>install>status1>busy6>uninstall>status0',
        'terminal_status': 'installed=0 mask=0x00 refs=0 assets=0',
        'baseline_status': 3,
        'install_ok': 2,
        'uninstall_ok': 2,
        'uninstall_refused_st6': 1,
        'headless': True,
        'serve': 'svcmgr OP_DESKTOP_PLUG (svcctl wire) via berryctl desktop',
        'runtime_chain': False,
        'assets_semantics': 'protocol-model-only',
        'rollback': 'deferred',
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--output', type=Path, required=True)
    ap.add_argument('--timeout', type=float, default=240.0)
    args = ap.parse_args()
    kernel = smoke['command']('bash', 'tools/paths.sh', 'kernel')
    stock = ROOT / 'rootfs.cpio'
    require(stock.is_file(), 'rootfs.cpio missing; run just build first')
    args.output.mkdir(parents=True, exist_ok=True)

    # 注入两件：无头开关 + 哨兵（测试形专递——正常靴零新行）。
    run_dir = args.output
    (run_dir / 'boot-params.toml').write_text('schema = 1\ngui = false\n', encoding='utf-8')
    (run_dir / 'sentinel').write_bytes(b'1')
    injected = run_dir / 'rootfs-desktop-plug.cpio'
    p = subprocess.run(
        [sys.executable, '-B', str(TOOLS / 'cpio_filter.py'), str(stock), str(injected),
         '--add', f'etc/boot-params.toml={run_dir}/boot-params.toml',
         '--add', f'etc/desktop-plug={run_dir}/sentinel'],
        cwd=ROOT, capture_output=True, text=True,
    )
    require(p.returncode == 0, f'cpio_filter failed: {p.stderr or p.stdout}')

    log = run_dir / 'desktop-plug.log'
    data = boot(kernel, injected, log, args.timeout)

    receipt = verify(data, log)
    (run_dir / 'desktop-plug.json').write_text(json.dumps(receipt, indent=2) + '\n',
                                               encoding='utf-8')
    print('PASS desktop-plug.log headless+protocol-model-only+refgate')
    print('Desktop plug checks passed')
    return 0


if __name__ == '__main__':
    sys.exit(main())
