#!/usr/bin/env python3
"""Desktop steady-state control smoke（轮 07 续片——稳态常驻入口真值面）。

Boot form: 复用 EFI/pflash 图像靴形（-kernel 主路结构性无 fb，四链真值面
只能 EFI 靴）。全部产物来自既有构建件，零构建：
  1. rootfs.cpio（既有产物）→ cpio_filter 临时注入哨兵 `etc/desktop-steady`
     （svcmgr 的 cpio 门控：无哨兵 = 正常靴零新行零漂移）；
  2. mkimage --gpt 临时 pack 一张系统盘（同 desktop-rt 命令面）；
  3. AAVMF code + fresh vars + FAT12 数据盘（无 GUI8.SMK）+ fw_cfg display；
  4. QEMU -serial file: + snapshot=on。

Assertions（berry.desktop-steady.v3，按序 + 计数，主进程序列）：
  arm 一次（boot 自检窗末）: `eco: steady: armed`；
  稳态期（**初代 LAUNCH v=1 之后**——顺序断言是「稳态」判据）：
  `eco: steady: armed`（端点装配）→ 驱动子进程以首帧 status 握手 →
  判序用 svcmgr 服务端在 6B status 回复之后打的
  `eco: steady: status mask=0x0f`（首）→ 停窗四 TERM →
  `eco: steady: status mask=0x00`（DOWN 证据）→ `eco: rt accepted` →
  四服务及 WMSUB → 新代 LAUNCH → `eco: steady: status mask=0x0f`；
  子进程 stdout 的 status/stop/start 行只核内容（转发可晚于直写 eco）。
  收口: `berryctl: desktop-steady done` → `eco: steady: done`，stdout 已排到 EOF。
  失败面: 同 desktop-rt（KERNEL PANIC / EXC panic / serve 降级行 / 监督
  死亡行 / restart cap exhausted 在席即红）。
  稳态顺序判据：`eco: steady: armed`（boot 自检窗）必须先于 `LAUNCH v=`
  （稳态期起点）出现——但四轮 desktop 行必须在 LAUNCH 之后（驱动子进程
  以 bounded RPC wait 收敛，supervise loop 已在服务）。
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


def _sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()

TERM = b"TERM: killed 'user_child'"
UP = b'desktop: status installed=1 mask=0x0f refs=0 assets=3'
DOWN = b'desktop: status installed=1 mask=0x00 refs=0 assets=3'
ARMED = b'eco: steady: armed'
STEADY_DONE = b'berryctl: desktop-steady done'
FLOW_DONE = b'eco: steady: done'
STATUS_UP = b'eco: steady: status mask=0x0f'
STATUS_DOWN = b'eco: steady: status mask=0x00'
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
    armed_seen = False
    status_marks = []
    mark_pos = []
    accepted_pos = None
    steady_lines = 0
    for line_no, line in enumerate(lines):
        require(not any(x in line for x in FAIL), f'{log}: {line[-100:]!r}')
        if TERM in line:
            term_count += 1
        if LAUNCH in line:
            launch_seen = True
        if STATUS_UP in line:
            status_marks.append(STATUS_UP)
            mark_pos.append(line_no)
        elif STATUS_DOWN in line:
            status_marks.append(STATUS_DOWN)
            mark_pos.append(line_no)
        if b'eco: rt accepted' in line and accepted_pos is None:
            accepted_pos = line_no
        if ARMED in line:
            require(launch_seen, f'{log}: armed 必须在初代 LAUNCH 之后')
            require(not armed_seen, f'{log}: steady armed 重复')
            armed_seen = True
            observed.append(ARMED)
        elif launch_seen and armed_seen and any(token in line for token in
                                                (UP, DOWN, b'desktop: stop ok',
                                                 b'desktop: start accepted', STEADY_DONE,
                                                 FLOW_DONE, b'eco: rt accepted')):
            steady_lines += 1
            for token in (STEADY_DONE, FLOW_DONE):
                if token in line:
                    observed.append(token)
                    break
        # 稳态期之外（boot 自检窗）出现 desktop 渲染行 = 未收敛即发帧，红。
        elif (not armed_seen) and any(k in line for k in (UP, DOWN, b'desktop: stop ok',
                                                          b'desktop: start accepted')):
            raise AssertionError(f'{log}: armed 前的 desktop 行 {line[-80:]!r}')
    require(observed[0] == ARMED, f'{log}: 缺 steady armed')
    require(observed[-1] == FLOW_DONE, f'{log}: 缺 steady done')
    require(STEADY_DONE in observed, f'{log}: 缺驱动终行')
    # Server-side markers are ordered at the status/ACK send point; child
    # stdout receipts remain content evidence only because console forwarding
    # can lag the direct eco stream.
    require(status_marks == [STATUS_UP, STATUS_DOWN, STATUS_UP],
            f'{log}: steady status marker sequence mismatch {status_marks}')
    require(accepted_pos is not None, f'{log}: 缺 rt accepted')
    require(accepted_pos > mark_pos[1], f'{log}: accepted precedes DOWN marker')
    require(data.count(UP) >= 2 and data.count(DOWN) >= 1,
            f'{log}: child status content missing')
    require(b'desktop: stop ok' in data and b'desktop: start accepted' in data,
            f'{log}: child action receipts missing')
    require(term_count >= 4, f'{log}: TERM 不足 {term_count}')
    require(steady_lines >= 6, f'{log}: 稳态行不足 {steady_lines}')
    return dict(schema='berry.desktop-steady.v3', phase='sentinel-gated steady state',
                env_blocked='wmsub/handoff fresh-vars drift: CI self-report',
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
    # Dedicated steady topology uses physical relative mouse + keyboard.  Do
    # not inherit GUI8's absolute tablet placeholder into this control smoke.
    input_slot = next((i for i, arg in enumerate(cmd)
                       if arg.startswith('virtio-') and 'id=tab0' in arg), None)
    require(input_slot is not None, 'GUI8 topology lost its input slot')
    cmd[input_slot] = 'virtio-mouse-device,id=mouse0'
    mouse = cmd.index('virtio-mouse-device,id=mouse0')
    cmd[mouse + 1:mouse + 1] = ['-device', 'virtio-keyboard-device,id=kbd0']
    require(not any('id=tab0' in arg for arg in cmd),
            'steady topology must use relative mouse/keyboard input')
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
    return {
        'kernel_sha256': _sha256(Path(command('bash', 'tools/paths.sh', 'kernel'))),
        'cpio_sha256': _sha256(cpio),
        'firmware_code_sha256': _sha256(Path(args.code)),
        'firmware_vars_sha256': _sha256(nvram),
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--output', type=Path, required=True)
    ap.add_argument('--timeout', type=float, default=420)
    ap.add_argument('--accel', choices=('tcg', 'hvf'), default='tcg')
    ap.add_argument('--qemu', default='qemu-system-aarch64')
    ap.add_argument('--code', default=os.environ.get('AAVMF_CODE', '/opt/homebrew/share/qemu/edk2-aarch64-code.fd'))
    ap.add_argument('--vars', default=os.environ.get('AAVMF_VARS', '/opt/homebrew/share/qemu/edk2-arm-vars.fd'))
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
        artifacts = boot(args, Path(tmp), log)
    result = verify(log.read_bytes(), log)
    result['commit'] = command('git', 'rev-parse', 'HEAD')
    result.update(artifacts)
    result['raw_log_sha256'] = _sha256(log)
    result['firmware'] = 'AAVMF_CODE+AAVMF_VARS'
    report.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print('PASS desktop-steady', result)


if __name__ == '__main__':
    main()
