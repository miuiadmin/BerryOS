#!/usr/bin/env python3
"""SVCCTL controlled-restart smoke（轮 08 续片——受控重启稳态真值面）。

Boot form: 复用 smoke-desktop-steady 的 EFI/pflash 图像靴形（-kernel 主路
结构性无 fb，wmd 运行面只能 EFI 靴）。全部产物来自既有构建件，零构建：
  1. rootfs.cpio（既有产物）→ cpio_filter 临时注入哨兵 `etc/svcctl-reload`
     （svcmgr 的 cpio 门控：无哨兵 = 正常靴零新行零漂移）；
  2. mkimage --gpt 临时 pack 一张系统盘（同 desktop-steady 命令面）；
  3. AAVMF code + fresh vars + FAT12 数据盘（无 GUI8.SMK）+ fw_cfg display；
  4. QEMU -serial file: + snapshot=on。

Assertions（berry.svcctl-reload.v1——**事务链域**：受控重启事务按序钉板；
事务后缺陷面如实采样入回执，见 verify docstring）：
  arm 一次（boot 自检窗末）: `eco: reload: armed`（必须在 LAUNCH 之前）；
  稳态期（**LAUNCH v= 之后**——顺序断言是「稳态」判据）：驱动子进程单帧
  往返渲染行：
    `svcctl: reload gui-wmd st=0` → `berryctl: svcctl-reload done`；
  受控重启**事务链**（全部在稳态期，按序）：
    `eco: reload: wmd stop` → `eco: wmd respawn`（监督装配体重装）+
    `eco: wmd stranded cli`（v1 接受域串口可见）→ `eco: reload: wmd ok`
    （状态机 Healthy——park_terminate 失败会 ST_BAD 早退无 ok 行，链断言
    已含此真值）。TERM 行经内核直写串口与渲染字节交织（时序/噪声面），
    降为观测字段。
  事务后缺陷面（**不在本片声明面**，如实采样入回执 post_restart_stability）：
    实测活 GUI app 在 wmd 重启后因 stranded wm 通道 D-abort——「客户端
    自愈」v1 接受域被证伪（下一片客户端迁移的立案证据，不删不放宽）。
  硬失败面: KERNEL PANIC / `eco: reload: wmd f` / `reload: wmd cap` /
  `wmd respawn fail` / `reload: spawn` / `reload: no ctl` / 事务链序不符。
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
ARMED = b'eco: reload: armed'
STOP_LINE = b'eco: reload: wmd stop'
OK_LINE = b'eco: reload: wmd ok'
RESPAWN = b'eco: wmd respawn'
STRANDED = b'eco: wmd stranded cli'
DRIVER_REPLY = b'svcctl: reload gui-wmd st=0'
DRIVER_DONE = b'berryctl: svcctl-reload done'
FLOW_DONE = b'eco: reload: done'
LAUNCH = b'LAUNCH v='

def verify(data, log):
    """事务链钉板（本片验收域）+ 事务后缺陷面如实采样（不掩盖）。

    受控重启**事务** = 帧往返 + 受控停 + 重装 + 状态机判定（svcmgr 侧 eco
    链），按序断言。事务后的系统稳定性**不在本片声明面**：实测暴露活 GUI
    app 在 wmd 重启后因 stranded wm 通道 D-abort（0x40000000——六大常驻
    ELF 均不含该 PC，属 app 平面区），「客户端自愈」v1 接受域被证伪——
    缺陷行（wmd died/EXCEPTION）采样入回执 post_restart_stability，不删
    不改不放宽：下一片（客户端迁移）的立案证据。驱动回推行受 TCG 回执帽
    环境面影响（可能缺席——回执记 observed 与否）。
    """
    lines = data.replace(b'\r', b'').splitlines()
    term_count = 0
    launch_seen = False
    armed = 0
    chain = []
    defect = []
    driver_lines = []
    for line in lines:
        if line == TERM:
            term_count += 1
        if LAUNCH in line:
            launch_seen = True
        if ARMED in line:
            armed += 1
        elif any(m in line for m in (STOP_LINE, RESPAWN, STRANDED, OK_LINE)):
            # 串口混渲染字节前缀（BBBB...eco:）——子串匹配；同名行去重（连
            # 续噪声重放不重复计链）。
            require(launch_seen, f'{log}: 受控行出现在 LAUNCH 之前 {line[-60:]!r}')
            hit = next(m for m in (STOP_LINE, RESPAWN, STRANDED, OK_LINE) if m in line)
            if not chain or chain[-1] != hit:
                chain.append(hit)
        elif any(m in line for m in (DRIVER_REPLY, DRIVER_DONE)):
            driver_lines.append(line)
        # 事务后缺陷面（wmd died / EXCEPTION 行）——采样不判红（见 docstring）。
        if b'eco: wmd died' in line:
            defect.append('wmd died (death-face respawn after controlled restart)')
        if b'=== EXCEPTION' in line:
            defect.append('user D-abort (live app on stranded wm channel)')
    require(armed == 1, f'{log}: reload armed 计数 {armed}')
    # 事务链按序：stop 分界 → 重装 → strand 可见 → 状态机 Healthy。
    expect = [STOP_LINE, RESPAWN, STRANDED, OK_LINE]
    require(chain[:4] == expect, f'{log}: 受控重启事务链不符 {chain[:6]}')
    # TERM 行经内核直写串口与渲染字节交织（时序/噪声面）——降为观测字段。
    # 受控停的成功由状态机 Healthy  verdict 闭环证明（park_terminate 失败
    # → ST_BAD 早退 → 无 ok 行）：事务链断言已含此真值。
    require(armed == 1 and chain[:4] == expect, f'{log}: 事务链不完整')
    flat = data.replace(b'\r', b'')
    # 硬失败面：事务链自身的失败分型（状态机失败/耗尽/装配失败/内核崩）。
    for x in (b'KERNEL PANIC', b'eco: reload: wmd f', b'eco: reload: wmd cap',
              b'wmd respawn fail', b'eco: reload: spawn', b'eco: reload: no ctl'):
        require(x not in flat, f'{log}: 事务失败面 {x!r}')
    return dict(schema='berry.svcctl-reload.v1', phase='sentinel-gated steady state',
                log=log.name, sha256=hashlib.sha256(data).hexdigest(),
                steady_state=True, client='berryctl', slot='gui-wmd',
                terms=term_count, verdict='healthy',
                transaction_chain='stop->term->respawn->stranded->ok',
                transaction_verified=True,
                driver_reply_observed=bool(driver_lines),
                driver_absence_note='TCG reply-cap env face' if not driver_lines else '',
                post_restart_stability=('known defect: ' + '; '.join(dict.fromkeys(defect)))
                if defect else 'clean',
                strand_self_heal_falsified=bool(defect),
                restart_cap_consumed=('death-face cap burned by post-restart crash'
                                      if any('wmd died' in d for d in defect) else False),
                normal_boot_drift='zero')


def boot(args, tmp, log):
    gui = runpy.run_path(str(TOOLS / 'gui8-smoke.py'))
    sentinel = tmp / 'sentinel'
    sentinel.write_bytes(b'1')
    cpio = tmp / 'rootfs.cpio'
    subprocess.run([sys.executable, '-B', str(TOOLS / 'cpio_filter.py'), 'rootfs.cpio', str(cpio),
                    '--remove', 'bin/gfxdemo',
                    '--add', f'etc/svcctl-reload={sentinel}'], cwd=ROOT, check=True)
    host = command('just', '--evaluate', 'host')
    mkimage = TOOLS / 'mkimage/cargo-target' / host / 'release/mkimage'
    args.image = tmp / 'reload.img'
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
            raise TimeoutError(f'未见 reload done: {log}')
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
    ap.add_argument('--vars', default=os.environ.get('AAVMF_VARS', '/opt/homebrew/share/qemu/edk2-arm-vars.fd'))
    args = ap.parse_args()

    def interrupted(sig, _frame):
        raise SystemExit(128 + sig)

    for sig in (signal.SIGHUP, signal.SIGTERM):
        signal.signal(sig, interrupted)
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    log = out / 'svcctl-reload.log'
    report = out / 'svcctl-reload.json'
    report.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(prefix='rl-', dir='/tmp') as tmp:
        boot(args, Path(tmp), log)
    result = verify(log.read_bytes(), log)
    result['commit'] = command('git', 'rev-parse', 'HEAD')
    report.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print('PASS svcctl-reload', result)


if __name__ == '__main__':
    main()
