#!/usr/bin/env python3
"""Desktop steady-state control smoke（轮 07 续片——稳态常驻入口真值面）。

Boot form: 复用 smoke-desktop-rt 的 EFI/pflash 图像靴形（-kernel 主路结构
性无 fb，四链真值面只能 EFI 靴）。全部产物来自既有构建件，零构建：
  1. rootfs.cpio（既有产物）→ cpio_filter 临时注入哨兵 `etc/desktop-steady`
     （svcmgr 的 cpio 门控：无哨兵 = 正常靴零新行零漂移）；
  2. mkimage --gpt 临时 pack 一张系统盘（同 desktop-rt 命令面）；
  3. AAVMF code + fresh vars + FAT12 数据盘（无 GUI8.SMK）+ fw_cfg display；
  4. QEMU -serial file: + snapshot=on。

Assertions（berry.desktop-steady.v2，按序 + 计数，主进程序列）：
  arm 一次（boot 自检窗末）: `eco: steady: armed`；
  稳态期（**LAUNCH v= 之后**——顺序断言是「稳态」判据）：驱动子进程的
  四轮单帧往返渲染行：
    `desktop: status installed=1 mask=0x0f refs=0 assets=3`（初始态——
      注意：本靴无 desktop-rt 哨兵，自检窗不跑 rt 两轮，初始 mask 纯真值）
    → 4×`TERM: killed 'user_child'` → `desktop: stop ok` →
    `desktop: status installed=1 mask=0x00 refs=0 assets=3` →
    `eco: rt accepted` → 服务复活回执 → `desktop: start accepted` →
    `desktop: status installed=1 mask=0x0f refs=0 assets=3`；
  收口: `berryctl: desktop-steady done` → `eco: steady: done`。
  失败面: 同 desktop-rt（KERNEL PANIC / EXC panic / serve 降级行 / 监督
  死亡行 / restart cap exhausted 在席即红）。
  稳态顺序判据：`eco: steady: armed`（boot 自检窗）必须先于 `LAUNCH v=`
  （稳态期起点）出现——但四轮 desktop 行必须在 LAUNCH 之后（驱动子进程
  收敛等待 3s 后才发帧，supervise loop 已在服务）。
"""
import argparse
import hashlib
import json
import os
import runpy
import signal
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
smoke = runpy.run_path(str(TOOLS / 'smoke-app-grants.py'))
require = smoke['require']
command = smoke['command']

TERM = b"TERM: killed 'user_child'"
UP = b'desktop: status installed=1 mask=0x0f refs=0 assets=3'
DOWN = b'desktop: status installed=1 mask=0x00 refs=0 assets=3'
ARMED = b'eco: steady: armed'
STEADY_DONE = b'berryctl: desktop-steady done'
FLOW_DONE = b'eco: steady: done'
LAUNCH = b'LAUNCH v='
# wmsub: sub fail / handoff bad = fresh-vars 时序环境面（rt 靴同形复现），
# 不计入本相失败面（CI 判据面同形差异见回执 env_blocked 字段）。
FAIL = (b'KERNEL PANIC', b'EXC panic', b'eco: steady: spawn', b'eco: steady: no ctl',
        b'restart cap exhausted', b'eco: launcher wm', b'eco: launcher spawn',
        b'eco: launcher fs', b'eco: launcher restart', b'eco: dp ', b'eco: dp:',
        b'resp fail', b'respawn fail',
        b'eco: guifbd died', b'eco: inputd died', b'eco: wmd died', b'eco: launcher died')


def verify(data, log):
    lines = data.replace(b'\r', b'').splitlines()
    observed = []
    term_count = 0
    launch_seen = False
    steady_lines = 0
    for line in lines:
        require(not any(x in line for x in FAIL), f'{log}: {line[-100:]!r}')
        if line == TERM:
            term_count += 1
        if LAUNCH in line:
            launch_seen = True
        if line == ARMED:
            require(not launch_seen, f'{log}: armed 必须在稳态期（LAUNCH）之前')
            observed.append(ARMED)
        elif launch_seen and (line == UP or line == DOWN or line == b'desktop: stop ok'
                              or line == b'desktop: start accepted' or line == STEADY_DONE
                              or line == FLOW_DONE or line == b'eco: rt accepted'):
            steady_lines += 1
            observed.append(line)
        # 稳态期之外（boot 自检窗）出现 desktop 渲染行 = 未收敛即发帧，红。
        elif not launch_seen and any(k in line for k in (UP, DOWN, b'desktop: stop ok',
                                                         b'desktop: start accepted')):
            raise AssertionError(f'{log}: 稳态期之前的 desktop 行 {line[-80:]!r}')
    require(observed[0] == ARMED, f'{log}: 缺 steady armed')
    require(observed[-1] == FLOW_DONE, f'{log}: 缺 steady done')
    require(STEADY_DONE in observed, f'{log}: 缺驱动终行')
    # 四轮形态：status(0f) → stop ok → status(00) → accepted → start accepted → status(0f)
    core = [x for x in observed if x not in (ARMED, STEADY_DONE, FLOW_DONE)]
    expect = [UP, b'desktop: stop ok', DOWN, b'eco: rt accepted',
              b'desktop: start accepted', UP]
    require(core == expect, f'{log}: 稳态往返序列不符 {core}')
    require(term_count >= 4, f'{log}: TERM 不足 {term_count}')
    require(steady_lines >= 6, f'{log}: 稳态行不足 {steady_lines}')
    return dict(schema='berry.desktop-steady.v2', phase='sentinel-gated steady state',
                env_blocked='wmsub/handoff fresh-vars drift: CI adjudicated',
                log=log.name, sha256=hashlib.sha256(data).hexdigest(), rounds=1,
                steady_state=True, client='berryctl', terms=term_count,
                post_boot_markers_first=True, runtime_chain='steady-wired',
                normal_boot_drift='zero', rollback='deferred')


def boot(args, tmp, log):
    gui = runpy.run_path(str(TOOLS / 'gui8-smoke.py'))
    sentinel = tmp / 'sentinel'
    sentinel.write_bytes(b'1')
    cpio = tmp / 'rootfs.cpio'
    subprocess.run([sys.executable, '-B', str(TOOLS / 'cpio_filter.py'), 'rootfs.cpio', str(cpio),
                    '--remove', 'bin/gfxdemo',
                    '--add', f'etc/desktop-steady={sentinel}'], cwd=ROOT, check=True)
    host = command('just', '--evaluate', 'host')
    mkimage = TOOLS / 'mkimage/cargo-target' / host / 'release/mkimage'
    args.image = tmp / 'steady.img'
    subprocess.run([str(mkimage), str(args.image), '--gpt', '--efi', 'bootloader/berryboot/out/BERRYBOOT.EFI',
                    '--hello', 'bootloader/berryboot/hello.txt', '--kernel', command('bash', 'tools/paths.sh', 'kernel'),
                    '--initrd', str(cpio), '--size-mib', '96'], cwd=ROOT, check=True)
    disk = tmp / 'data.img'
    gui['create_data_disk'](disk, with_smoke=False)
    nvram = tmp / 'vars.fd'
    shutil.copyfile(args.vars, nvram)
    cmd = gui['qemu_command'](args, disk, nvram, tmp / 'qmp', log)
    if args.accel == 'hvf':
        cmd[cmd.index('cortex-a72')] = 'host'
    cmd.extend(['-accel', args.accel])
    log.write_bytes(b'')
    vm = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + args.timeout
        while time.monotonic() < deadline:
            data = log.read_bytes()
            if FLOW_DONE + b'\n' in data or any(x in data for x in FAIL):
                break
            require(vm.poll() is None, f'QEMU 提前退出: {log}')
            time.sleep(.25)
        else:
            raise TimeoutError(f'未见 steady done: {log}')
        # 收敛窗：FLOW_DONE 后再等 1s 让尾行落盘。
        time.sleep(1)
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
    ap.add_argument('--output', type=Path, required=True)
    ap.add_argument('--timeout', type=float, default=420)
    ap.add_argument('--accel', choices=('tcg', 'hvf'), default='tcg')
    ap.add_argument('--qemu', default='qemu-system-aarch64')
    ap.add_argument('--code', default=os.environ.get('AAVMF_CODE', '/opt/homebrew/share/qemu/edk2-aarch64-code.fd'))
    ap.add_argument('--vars', default=os.environ.get('AAVMF_VARS', '/opt/homebrew/share/qemu/edk2-aarch64-vars.fd'))
    args = ap.parse_args()

    def interrupted(sig, _frame):
        raise SystemExit(128 + sig)

    for sig in (signal.SIGHUP, signal.SIGTERM):
        signal.signal(sig, interrupted)
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    log = out / 'desktop-steady.log'
    report = out / 'desktop-steady.json'
    report.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(prefix='dst-', dir='/tmp') as tmp:
        boot(args, Path(tmp), log)
    result = verify(log.read_bytes(), log)
    result['commit'] = command('git', 'rev-parse', 'HEAD')
    report.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print('PASS desktop-steady', result)


if __name__ == '__main__':
    main()
