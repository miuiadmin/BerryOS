#!/usr/bin/env python3
"""Tier-loop smoke (round 04 of the governance master plan): the six-end
capability distribution with execution receipts.

After `just build`: one boot of the stock ARM64 image with the
`opt/berry/tier-loop-echo` fw_cfg file present. The kernel selftest runs the
receipt-loop test (degrade -> recovery -> boundary stability, assert-only);
the echo file makes it print the TIERLOOP marker line, which this smoke
greps and records alongside the boot log digest in a machine receipt.

The receipt loop lives in-kernel (ktest asserts never pass silently); this
smoke adds the host-side leg: the marker line must appear exactly once,
must carry the base generation number, and the boot must still complete the
full application batch (APP ok) so a degraded-pressure leak that broke user
space would turn red here.
"""
import argparse
import hashlib
import json
import re
import time
from pathlib import Path
import runpy
import subprocess
import sys

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
smoke = runpy.run_path(str(TOOLS / 'smoke-app-grants.py'))
require = smoke['require']


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def boot(kernel, rootfs, log, timeout):
    """Boot the stock image plus the tier-loop echo fw_cfg file.

    Same shape as the shared smoke-app-grants boot (single fw_cfg rootfs
    volume, serial stdio, no reboot) with one extra -fw_cfg entry carrying
    the echo flag as a string item.
    """
    require(rootfs.stat().st_size <= 32 * 1024**2, 'stock image must fit one fw_cfg volume')
    args = ['qemu-system-aarch64', '-machine', 'virt', '-cpu', 'cortex-a72', '-m', '128M',
            '-accel', 'tcg', '-nographic', '-monitor', 'none', '-serial', 'stdio', '-net', 'none',
            '-kernel', kernel,
            '-fw_cfg', 'name=opt/berry/rootfs0,file=' + str(rootfs).replace(',', ',,'),
            '-fw_cfg', 'name=opt/berry/tier-loop-echo,string=1',
            '-global', 'virtio-mmio.force-legacy=false', '-device', 'virtio-tablet-device,id=tab0',
            '-no-reboot']
    deadline = time.monotonic() + timeout
    with log.open('xb') as stream:
        vm = subprocess.Popen(args, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=stream,
                              stderr=subprocess.STDOUT)
        try:
            while time.monotonic() < deadline:
                data = log.read_bytes().replace(b'\r\n', b'\n')
                require(b"kill user task 'user_svcmgr'" not in data, f'supervisor died: {log}')
                require(b'KERNEL PANIC' not in data, f'kernel panic: {log}')
                if re.search(rb'APP ok n=\d+\n', data):
                    break
                require(vm.poll() is None and b'EXC panic' not in data, f'boot failed: {log}')
                time.sleep(0.25)
            else:
                raise TimeoutError(f'missing batch receipt: {log}')
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    data = log.read_bytes()
    require(b'panic' not in data.lower() and b"kill user task 'user_svcmgr'" not in data,
            'unexpected fault')
    # The receipt digest must describe the file, not its normalized view.
    return data


def parse_base_generation(data: bytes) -> int:
    # One regex group gives bytes, not a tuple. Indexing twice previously
    # recorded the first character's ASCII value instead of the generation.
    data = data.replace(b'\r\n', b'\n')
    marker = re.findall(rb'^TIERLOOP base gen=(0|[1-9][0-9]{0,9}) drop ok recover ok stable ok mm ok\n',
                        data, re.M)
    require(len(marker) == data.count(b'TIERLOOP base gen=') == 1,
            'tier-loop requires a single complete generation marker')
    generation = int(marker[0])
    require(generation <= 0xffffffff, 'tier-loop generation outside u32')
    return generation


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--output', type=Path, required=True)
    ap.add_argument('--timeout', type=float, default=240.0)
    args = ap.parse_args()
    kernel = smoke['command']('bash', 'tools/paths.sh', 'kernel')
    rootfs = ROOT / 'rootfs.cpio'
    require(rootfs.is_file(), 'rootfs.cpio missing; run just build first')

    args.output.mkdir(parents=True, exist_ok=True)
    log = args.output / 'tier-loop.log'
    data = boot(kernel, rootfs, log, args.timeout)

    generation = parse_base_generation(data)

    receipt = {
        'schema': 'berry.tier-loop.v1',
        'commit': subprocess.run(['git', 'rev-parse', 'HEAD'], cwd=ROOT,
                                 capture_output=True, text=True, check=True).stdout.strip(),
        'boot': {'log': log.name, 'sha256': sha256(data)},
        'base_gen': generation,
        'phases': ['drop', 'recover', 'stable', 'mm'],
    }
    (args.output / 'tier-loop.json').write_text(json.dumps(receipt, indent=2) + '\n',
                                                encoding='utf-8')
    print('PASS tier-loop.log: base_gen=' + str(receipt['base_gen']))
    print('Tier loop checks passed')
    return 0


if __name__ == '__main__':
    sys.exit(main())
