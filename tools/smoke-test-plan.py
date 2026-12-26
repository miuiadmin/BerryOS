#!/usr/bin/env python3
"""ARM64 test plans on one disposable server-with-desktop EFI/pflash boot."""
import argparse
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import time

from cpio_filter import add_entries
from mkvars import write_store

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
PLANS = TOOLS / 'fixtures/test-plans'
TIER = runpy.run_path(str(TOOLS / 'smoke-tier-consume.py'))
FORM = TIER['FORM']
GUI = runpy.run_path(str(TOOLS / 'gui8-smoke.py'))
require = TIER['require']


def build_cli():
    host = subprocess.check_output(['rustc', '--print', 'host-tuple'], text=True).strip()
    target = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'cargo-target')).resolve()
    subprocess.run(['cargo', 'build', '--locked', '--offline', '--manifest-path',
                    TOOLS / 'berry/Cargo.toml', '--target', host], cwd=ROOT, check=True,
                   env=dict(os.environ, CARGO_TARGET_DIR=str(target)))
    return target / host / 'debug/berry'


def test_volume(work):
    """No product manifest changes or replacement of the regular bsh artifact."""
    FORM['_check_user_artifacts']()
    _, base, names = FORM['_emit_variant']('server-with-desktop', work)
    require('etc/test-plan' not in names and 'app/APPDEMO.bap' not in names, 'dirty base volume')
    target = 'aarch64-unknown-linux-musl'
    out = work / 'cargo-target'
    env = dict(os.environ, CARGO_TARGET_DIR=str(out), CARGO_ENCODED_RUSTFLAGS='\x1f'.join([
        '-C', f'linker={TOOLS / "berry-ld"}', '-C', 'linker-flavor=ld.lld', '-C', 'link-arg=-zmax-page-size=4096']))
    subprocess.run(['cargo', 'build', '--locked', '--offline', '--release', '--target', target,
                    '--features', 'test-plan', '--manifest-path', ROOT / 'user/bins/bsh/Cargo.toml'],
                   check=True, cwd=ROOT / 'user', env=env)
    bsh = out / target / 'release/bsh'
    marker = b'bsh: berry.test-plan.v1 ready'
    require(marker not in base.read_bytes() and marker in bsh.read_bytes(), 'test bsh marker isolation')
    debug = TIER['replace_archive_entry'](base.read_bytes(), b'bin/bsh', bsh)
    gift = work / 'gift'
    gift.write_bytes(b'berry.test-plan.v1')
    archive = work / 'test-plan.cpio'
    archive.write_bytes(add_entries(debug, [(b'etc/test-plan', gift),
                                            (b'app/APPDEMO.bap', ROOT / 'user/userbins/app/APPDEMO.bap')])[0])
    return archive


def check_guest(log):
    text = log.read_text(errors='replace')
    TIER['check_boot'](text)
    frames = GUI['verify_presented_semantics'](text)
    target = GUI['verify_semantic_target'](text, 800, 600, frames)
    # This one-app server layer is not GUI8's full 30..40-node product.
    # Pin its exact projection independently; berry validates every P0 record.
    before, _, after = text.partition('launcher: click ready')
    entries = GUI['RE_SEMTREE'].findall(before)
    require([int(i) for i, _ in entries] == list(range(11)) and before.count('SEMTREE') == 12
            and 'SEMTREE' not in after, 'unexpected desktop tree entries')
    require(GUI['RE_SEMTREE_END'].findall(before) == [('11', str(frames[-1]))], 'wrong desktop frame')
    require(target['label'] == 'Gallery' and entries[-1][1] == target['record'].hex(),
            'Gallery target absent from server tree')
    return target['node_id']


def execute(cli, run, output, name, code):
    receipt = output / f'{name}.json'
    command = [cli, 'test', 'plan']
    result = subprocess.run([*command, PLANS / f'{name}.v1.yaml', '--console', run],
                            capture_output=True, timeout=135, cwd=ROOT)
    receipt.write_bytes(result.stdout)
    require(result.returncode == code and result.stdout, f'{name}: {result.stderr!r}, see {receipt}')
    data = json.loads(result.stdout)
    require(data['schema'] == 'berry.test-plan.v1' and data['plan']['id'] == name, f'wrong receipt: {name}')
    require(all(s['evidence']['lines'] for s in data['steps']), f'missing evidence: {name}')
    if code:
        require(data['status'] == 'FAIL' and data['failed_step'] == 'wrong-architecture'
                and len(data['steps']) == 1 and data['steps'][0]['reason'] == 'output assertion failed'
                and data['steps'][0]['evidence']['exit_code'] == 0, 'unexpected failure reason/order')
    else:
        require(data['status'] == 'PASS' and [s['kind'] for s in data['steps']] ==
                ['tree', 'snapshot', 'tap', 'snapshot', 'shell', 'shell'], 'missing positive steps')
    return data


def boot(args, cli, work, run):
    image = work / 'system.img'
    variables, disk = work / 'vars.fd', work / 'data.img'
    FORM['_mkimage'](image, FORM['_kernel_path'](), test_volume(work))
    write_store(variables, 64, True)
    GUI['create_data_disk'](disk, with_smoke=True)
    (run / 'meta.json').write_text(json.dumps({'display_mode': '800x600@60'}))
    log = args.output / 'serial.log'
    (run / 'serial.log').symlink_to(log)
    qmp = run / 'qmp.sock'
    # Same ramfb/tablet, pflash, fresh vars and isolated media as GUI8 Boot A;
    # substitute berry's duplex console chardev for the file-only serial sink.
    cfg = argparse.Namespace(image=image, code=args.code, qemu=args.qemu, input_path='vnc')
    cmd = GUI['qemu_command'](cfg, disk, variables, qmp, log)
    # Keep ktest (no noktest); suppress only the character-printing demo fleet.
    cmd.extend(['-fw_cfg', 'name=opt/berry/demo-face,string=off'])
    serial = cmd.index('-serial')
    cmd[serial:serial+2] = ['-chardev', f'socket,id=ser0,path={run}/serial.sock,server=on,wait=off,logfile={log}',
                            '-serial', 'chardev:ser0', '-accel', 'tcg', '-net', 'none']
    with (args.output / 'qemu.log').open('wb') as stream, subprocess.Popen(
            cmd, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=stream, stderr=subprocess.STDOUT) as vm:
        try:
            monitor = GUI['QmpClient'](qmp)
            try:
                (run / 'vnc.port').write_text(str(GUI['vnc_port_from_qmp'](monitor)))
            finally:
                monitor.close()
            deadline = time.monotonic() + args.timeout
            while time.monotonic() < deadline:
                require(vm.poll() is None, 'QEMU exited before desktop readiness')
                text = log.read_text(errors='replace') if log.exists() else ''
                TIER['check_boot'](text)
                if all(s in text for s in ('launcher: click ready\n', 'bsh: berry.test-plan.v1 ready', 'bsh> ')):
                    break
                time.sleep(0.2)
            else:
                raise TimeoutError(f'test desktop not ready: {log}')
            node_id = check_guest(log)
            positive = execute(cli, run, args.output, 'desktop-smoke', 0)
            require(positive['steps'][2]['evidence']['target_id'] == node_id, 'did not tap exported button')
            execute(cli, run, args.output, 'desktop-fail', 8)
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
    require(check_guest(log) == node_id, 'launcher export drift')
    text = log.read_text(errors='replace')
    for marker in ('CLICK ok n=1', 'app APPDEMO up', 'appdemo: first frame'):
        require(text.count(marker) == 1, f'expected one {marker}')
    require('UNREACHABLE' not in text, 'executed after failing step')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--timeout', type=float, default=240)
    parser.add_argument('--qemu', default=os.environ.get('QEMU', 'qemu-system-aarch64'))
    parser.add_argument('--code', type=Path, default=Path(os.environ.get(
        'AAVMF_CODE', '/opt/homebrew/share/qemu/edk2-aarch64-code.fd')))
    args = parser.parse_args()
    require(shutil.which(args.qemu) and args.code.is_file(), 'NOT_RUN: missing QEMU/EFI firmware')
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=True)
    # A failed rebuild or early boot must not leave a previous PASS looking current.
    for artifact in ('desktop-smoke.json', 'desktop-fail.json', 'serial.log', 'qemu.log'):
        (args.output / artifact).unlink(missing_ok=True)
    cli = build_cli()
    with tempfile.TemporaryDirectory(dir=args.output) as work, tempfile.TemporaryDirectory(dir='/tmp') as run:
        boot(args, cli, Path(work), Path(run))
    # VM and endpoints are gone: verify both receipts strictly offline.
    for name, code in [('desktop-smoke', 0), ('desktop-fail', 8)]:
        path = args.output / f'{name}.json'
        verified = subprocess.run([cli, 'test', 'plan', '--verify', path], capture_output=True, timeout=15)
        require(verified.returncode == code and json.loads(verified.stdout) == json.loads(path.read_bytes()),
                f'{path}: offline verification failed')
    print('PASS test-plan: desktop-smoke PASS; desktop-fail FAIL at wrong-architecture; offline replay OK')


if __name__ == '__main__':
    main()
