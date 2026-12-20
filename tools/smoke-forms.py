#!/usr/bin/env python3
"""Forms smoke (round 06 of the governance master plan): form-specific
budgets and the watch services-form boot.

Three legs after `just build` (+ `just build-user-watch` for the watch image):

- Verify both archived bin/bsh hashes against their distinct build outputs.
- Standard: require STD ok and APPUI registration; no launcher peak measurement.
- Watch/prod: require the corresponding CLI bsh heap markers; GUI shell,
  GUI-ready and POWER_OFF 60s wake telemetry remain unmeasured.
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

from watch_cpio_package import check_watch_cpio_package

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
smoke = runpy.run_path(str(TOOLS / 'smoke-app-grants.py'))
require = smoke['require']
catalog = smoke['catalog']
WATCH_HEAP = rb'bsh: WATCHHEAP peak=([0-9]+) dyn=([0-9]+)\n'
WATCH_ENTER = rb'bsh: WATCHENTER peak=([0-9]+) dyn=([0-9]+)\n'
WATCH_EXIT = rb'bsh: WATCHEXIT peak=([0-9]+) dyn=([0-9]+)\n'


def watch_heap(data):
    # 演示任务会在串口行首混入字符；要求标记本体完整，且不接受重复或残片。
    match = re.search(WATCH_HEAP, data)
    require(match and data.count(b'WATCHHEAP') == 1, 'expected one complete WATCHHEAP receipt')
    peak, dynamic = map(int, match.groups())
    require(0 < peak <= 1048576, f'watch bsh heap peak outside budget: {peak}')
    require(dynamic == 0, f'watch bsh dynamic heap grew: {dynamic}')
    return peak, dynamic


def parse_watch_prod_markers(data):
    """Parse the ordered production CLI heap markers exactly once each.

    This is a serial-contract parser only: it does not claim GUI readiness or
    POWER_OFF wake telemetry.  Marker lines must be complete and ordered.
    """
    marker_counts = {
        'WATCHHEAP': data.count(b'WATCHHEAP'),
        'WATCHENTER': data.count(b'WATCHENTER'),
        'WATCHEXIT': data.count(b'WATCHEXIT'),
    }

    def one(name, pattern):
        require(marker_counts[name] == 1,
                f'expected exactly one {name} marker, got {marker_counts[name]}')
        matches = list(re.finditer(pattern, data))
        require(len(matches) == 1, f'expected one complete {name} marker line')
        match = matches[0]
        return match, tuple(map(int, match.groups()))

    enter, (enter_peak, enter_dyn) = one('WATCHENTER', WATCH_ENTER)
    leave, (exit_peak, exit_dyn) = one('WATCHEXIT', WATCH_EXIT)
    require(enter.start() < leave.start(), 'WATCHENTER must precede WATCHEXIT')
    return {
        'enter_peak': enter_peak,
        'enter_dyn': enter_dyn,
        'exit_peak': exit_peak,
        'exit_dyn': exit_dyn,
        'marker_counts': marker_counts,
        'order': 'enter-before-exit',
    }


def validate_watch_prod_markers(parsed):
    enter_peak = parsed['enter_peak']
    exit_peak = parsed['exit_peak']
    enter_dyn = parsed['enter_dyn']
    exit_dyn = parsed['exit_dyn']
    require(0 < enter_peak <= 1048576 and 0 < exit_peak <= 1048576,
            f'watch production peak outside budget: {enter_peak}/{exit_peak}')
    require(enter_dyn == 0 and exit_dyn == 0,
            f'watch production dynamic heap grew: {enter_dyn}/{exit_dyn}')
    return parsed


def validate_marker_tier(data, tier):
    """Keep standard/watch/prod marker tiers from silently crossing."""
    counts = {name: data.count(name.encode())
              for name in ('WATCHHEAP', 'WATCHENTER', 'WATCHEXIT')}
    if tier == 'standard':
        require(counts == {'WATCHHEAP': 0, 'WATCHENTER': 0, 'WATCHEXIT': 0},
                f'standard form leaked watch markers: {counts}')
    elif tier == 'watch':
        require(counts['WATCHHEAP'] == 1 and counts['WATCHENTER'] == 0
                and counts['WATCHEXIT'] == 0,
                f'watch marker tier drifted: {counts}')
    elif tier == 'prod':
        require(counts['WATCHHEAP'] == 0 and counts['WATCHENTER'] == 1
                and counts['WATCHEXIT'] == 1,
                f'production marker tier drifted: {counts}')
    else:
        raise ValueError(f'unknown marker tier: {tier}')


def receipt_status(packaged):
    return {
        'packaged': packaged,
        'packaged_scope': 'cpio_catalog+bsh_artifact',
        'cli_measured': 'PASS_HEAP_MARKERS_ONLY' if packaged == 'PASS_STATIC' else 'NOT_RUN',
        'cli_scope': 'heap_markers_only',
        'gui_ready': 'NOT_PROVEN',
        'off_wakeups': 'NOT_MEASURED',
    }


def self_test():
    """Pure serial fixtures; no QEMU, image or host artifact is used."""
    good = (b'boot\n'
            b'bsh: WATCHENTER peak=48 dyn=0\n'
            b'command\n'
            b'bsh: WATCHEXIT peak=10960 dyn=0\n')
    parsed = validate_watch_prod_markers(parse_watch_prod_markers(good))
    require(parsed['marker_counts'] == {'WATCHHEAP': 0, 'WATCHENTER': 1, 'WATCHEXIT': 1},
            'marker count receipt drift')
    require(parsed['order'] == 'enter-before-exit', 'marker order receipt drift')

    bad_cases = (
        (good.replace(b'WATCHENTER peak=48 dyn=0\n',
                      b'WATCHENTER peak=48 dyn=0\nWATCHENTER peak=48 dyn=0\n'),
         'duplicate enter'),
        (good.replace(b'WATCHEXIT peak=10960 dyn=0\n', b'WATCHEXIT peak=10960 dyn=0'),
         'truncated exit'),
        (b'bsh: WATCHEXIT peak=10960 dyn=0\n'
         b'bsh: WATCHENTER peak=48 dyn=0\n', 'reversed markers'),
    )
    for data, label in bad_cases:
        try:
            validate_watch_prod_markers(parse_watch_prod_markers(data))
        except (AssertionError, ValueError):
            continue
        raise AssertionError(f'mutation not rejected: {label}')

    for data, label in (
        (good.replace(b'peak=48 dyn=0', b'peak=0 dyn=0'), 'zero enter peak'),
        (good.replace(b'peak=10960 dyn=0', b'peak=1048577 dyn=0'), 'oversize exit peak'),
        (good.replace(b'peak=48 dyn=0', b'peak=48 dyn=1'), 'enter dynamic growth'),
        (good.replace(b'peak=10960 dyn=0', b'peak=10960 dyn=1'), 'exit dynamic growth'),
    ):
        try:
            validate_watch_prod_markers(parse_watch_prod_markers(data))
        except (AssertionError, ValueError):
            continue
        raise AssertionError(f'mutation not rejected: {label}')

    try:
        validate_marker_tier(b'bsh: WATCHHEAP peak=48 dyn=0\\n', 'standard')
    except (AssertionError, ValueError):
        pass
    else:
        raise AssertionError('marker tier mutation not rejected: standard watch marker')
    try:
        validate_marker_tier(good + b'bsh: WATCHHEAP peak=48 dyn=0\\n', 'prod')
    except (AssertionError, ValueError):
        pass
    else:
        raise AssertionError('marker tier mutation not rejected: prod watch marker')

    print(json.dumps(receipt_status('NOT_RUN'), sort_keys=True))
    print('watch-receipt self-test: PASS（marker uniqueness/order + status layering）')



def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def boot(kernel, rootfs, log, timeout, want, *, prod=False, commands=()):
    """Boot one rootfs image with the shared smoke-app-grants QEMU shape.

    Same machine/profile as the shared boot (single fw_cfg rootfs volume,
    serial stdio, no reboot) and the same failure guards; returns once the
    `want` regex appears (or a guard trips).
    """
    require(rootfs.stat().st_size <= 32 * 1024**2, 'rootfs must fit one fw_cfg volume')
    args = ['qemu-system-aarch64', '-machine', 'virt', '-cpu', 'cortex-a72', '-m', '128M',
            '-accel', 'tcg', '-nographic', '-monitor', 'none', '-serial', 'stdio', '-net', 'none',
            '-kernel', kernel,
            '-fw_cfg', 'name=opt/berry/rootfs0,file=' + str(rootfs).replace(',', ',,'),
            '-global', 'virtio-mmio.force-legacy=false', '-device', 'virtio-tablet-device,id=tab0',
            # GUI 链（guifbd 的 fb 探测门）：无 GPU 或无 display 键则
            # guifbd/wmd/启动器整链不起。声明序 = 控制台
            # 序：gpu 先于 ramfb；display 键 = gui8 同款 800x600@60。
            '-device', 'virtio-gpu-device', '-device', 'ramfb',
            '-fw_cfg', 'name=opt/berry/display,string=800x600@60',
            '-no-reboot']
    prod_file = None
    if prod:
        prod_file = log.parent / 'noktest-probe'
        prod_file.write_bytes(b'1')
        args[args.index('-no-reboot'):args.index('-no-reboot')] = ['-fw_cfg', 'name=opt/berry/noktest,file=' + str(prod_file).replace(',', ',,')]
    deadline = time.monotonic() + timeout
    with log.open('xb') as stream:
        vm = subprocess.Popen(args, cwd=ROOT, stdin=subprocess.PIPE if prod else subprocess.DEVNULL, stdout=stream,
                              stderr=subprocess.STDOUT)
        try:
            while time.monotonic() < deadline:
                data = log.read_bytes().replace(b'\r', b'')
                require(b"kill user task 'user_svcmgr'" not in data, f'supervisor died: {log}')
                require(b'KERNEL PANIC' not in data, f'kernel panic: {log}')
                if re.search(want, data):
                    break
                require(vm.poll() is None and b'EXC panic' not in data, f'boot failed: {log}')
                time.sleep(0.25)
            else:
                raise TimeoutError(f'missing {want!r}: {log}')
            if prod:
                for command in commands:
                    vm.stdin.write(command.encode() + b'\n')
                    vm.stdin.flush()
                    time.sleep(3.0)
                # 末条命令（exit）后给慢靴一个有界收敛窗：进程退出标记
                # （WATCHEXIT）与任务收尾行需要额外时间落串口；本地快靴
                # 通常 0s 即到，CI TCG 可能 >3s。最多再等 timeout/3。
                settle = time.monotonic() + max(timeout / 3, 30.0)
                while time.monotonic() < settle and vm.poll() is None:
                    time.sleep(0.5)
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    return log.read_bytes().replace(b'\r', b'')


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--output', type=Path)
    ap.add_argument('--timeout', type=float, default=240.0)
    ap.add_argument('--self-test', action='store_true',
                    help='run serial marker and receipt contract fixtures without QEMU')
    args = ap.parse_args()
    if args.self_test:
        self_test()
        return 0
    require(args.output is not None, '--output is required outside --self-test')
    kernel = smoke['command']('bash', 'tools/paths.sh', 'kernel')
    std_rootfs = ROOT / 'rootfs.cpio'
    watch_rootfs = ROOT / 'rootfs-watch.cpio'
    require(std_rootfs.is_file(), 'rootfs.cpio missing; run just build first')
    require(watch_rootfs.is_file(), 'rootfs-watch.cpio missing; run just build-user-watch first')

    args.output.mkdir(parents=True, exist_ok=True)

    # 腿一：标准形态装配——启动器/应用族在镜像里、libc 自检过（堆峰值
    # 不变量由 stdhello 在靴内执法：失败 = panic = STD ok 缺席）、批次收尾。
    log1 = args.output / 'forms-standard.log'
    std_cat = catalog(std_rootfs)
    require(any(e.endswith(b'bin/berry-launcher') for e in std_cat),
            f'standard form must carry the launcher shell: {std_rootfs}')
    require(any(e.endswith(b'app/APPDEMO.bap') for e in std_cat),
            f'standard form must carry the app fleet: {std_rootfs}')
    watch_cat = catalog(watch_rootfs)
    watch_package = check_watch_cpio_package(watch_cat)
    variants = runpy.run_path(str(TOOLS / 'rootfs_variant.py'))
    for members, key in ((std_cat, 'STANDARD_BSH'), (watch_cat, 'WATCH_BSH')):
        artifact = ROOT / 'user' / variants[key]
        elf = artifact.read_bytes()
        # 标准腿可能早于 bsh 自验结束；同时核对装包 ELF，避免仅凭日志缺席误判。
        require((b'WATCHHEAP' in elf) == (key == 'WATCH_BSH'), f'wrong marker tier: {artifact}')
        require(b'bin/bsh' in members and members[b'bin/bsh'][1].hex() == sha256(elf),
                f'bin/bsh does not match {artifact}')
    require(std_cat[b'bin/bsh'][1] != watch_cat[b'bin/bsh'][1], 'identical bsh across heap tiers')
    require(not any(e.endswith(b'bin/berry-launcher') for e in watch_cat),
            f'watch form must exclude the launcher shell: {watch_rootfs}')
    require(any(e.endswith(b'bin/guifbd') for e in watch_cat),
            f'watch form must keep the graphics service chain: {watch_rootfs}')
    data1 = boot(kernel, std_rootfs, log1, args.timeout, rb'APPUI ok n=\d+\n')
    validate_marker_tier(data1, 'standard')
    require(b'STD ok' in data1,
            f'libc selftest (incl. heap-peak invariant) missing: {log1}')
    require(b'panic' not in data1, 'unexpected fault (standard leg)')

    # 腿二：watch 服务形态——内核自检 + 服务链起，且无任何启动器标记面。
    log2 = args.output / 'forms-watch.log'
    data2 = boot(kernel, watch_rootfs, log2, args.timeout, WATCH_HEAP)
    validate_marker_tier(data2, 'watch')
    peak, dynamic = watch_heap(data2)
    require(b'ktest done' in data2, f'watch kernel selftest missing: {log2}')
    require(b'eco: berry-power up\n' in data2, f'watch service chain missing: {log2}')
    for absent in (b'LAUNCH ok', b'HEAPEAK ok', b'APPUI ok', b'launcher: telem'):
        require(absent not in data2,
                f'watch form must not run the launcher shell ({absent!r} seen): {log2}')

    # 腿三：生产交互形（noktest -> BERRY_PROD_FORM），真实命令驱动后读高水位。
    log3 = args.output / 'forms-watch-prod.log'
    data3 = boot(kernel, watch_rootfs, log3, args.timeout, rb'bsh> ', prod=True,
                 commands=('ls', 'echo WATCH_CMD', 'cat /etc/boot-params.toml', 'exit'))
    parsed_prod = validate_watch_prod_markers(parse_watch_prod_markers(data3))
    enter_peak = parsed_prod['enter_peak']
    enter_dyn = parsed_prod['enter_dyn']
    exit_peak = parsed_prod['exit_peak']
    exit_dyn = parsed_prod['exit_dyn']

    receipt = {
        'schema': 'berry.forms.v2',
        'commit': subprocess.run(['git', 'rev-parse', 'HEAD'], cwd=ROOT,
                                 capture_output=True, text=True, check=True).stdout.strip(),
        **receipt_status('PASS_STATIC'),
        'watch_package': watch_package,
        'legs': {
            'standard': {'log': log1.name, 'sha256': sha256(data1),
                         'launcher': True, 'apps': True,
                         'marker_tier': 'standard',
                         'libc_selftest': 'STD ok (heap-peak invariant enforced in-boot)'},
            'watch': {'log': log2.name, 'sha256': sha256(data2),
                      'launcher': False, 'guifbd_packaged': True,
                      'marker_tier': 'watch',
                      'shell': 'cli-bsh (watch-small heap marker path)',
                      'heap_peak_bytes': peak, 'dynamic_heap_bytes': dynamic,
                      'runtime_cap': 'dynamic-heap-off'},
            'prod_interactive': {'log': log3.name, 'sha256': sha256(data3),
                                 'marker_tier': 'prod',
                                 'enter_peak': enter_peak, 'enter_dyn': enter_dyn,
                                 'exit_peak': exit_peak, 'exit_dyn': exit_dyn,
                                 'marker_counts': parsed_prod['marker_counts'],
                                 'marker_order': parsed_prod['order'],
                                 'commands_driven': ['ls', 'echo WATCH_CMD', 'cat /etc/boot-params.toml', 'exit']},
        },
    }
    (args.output / 'forms.json').write_text(json.dumps(receipt, indent=2) + '\n',
                                             encoding='utf-8')
    print('PASS forms-standard.log launcher+apps+STD ok')
    print(f'PASS forms-watch.log bsh: WATCHHEAP peak={peak} dyn={dynamic}')
    print(f'PASS forms-watch-prod.log bsh: WATCHENTER peak={enter_peak} dyn={enter_dyn}; WATCHEXIT peak={exit_peak} dyn={exit_dyn}')
    print('Forms checks passed')
    return 0


if __name__ == '__main__':
    sys.exit(main())
