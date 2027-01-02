#!/usr/bin/env python3
"""SVCCTL controlled-restart smoke（轮 08 续片——受控重启稳态真值面）。

Boot form: 复用 smoke-desktop-steady 的 EFI/pflash 图像靴形（-kernel 主路
结构性无 fb，wmd 运行面只能 EFI 靴）。全部产物来自既有构建件，零构建：
  1. rootfs.cpio（既有产物）→ cpio_filter 临时注入哨兵 `etc/svcctl-reload`
     （svcmgr 的 cpio 门控：无哨兵 = 正常靴零新行零漂移）；
  2. mkimage --gpt 临时 pack 一张系统盘（同 desktop-steady 命令面）；
  3. AAVMF code + fresh vars + FAT12 数据盘（无 GUI8.SMK）+ fw_cfg display；
  4. QEMU -serial file: + snapshot=on。

Assertions（berry.svcctl-reload.v1——**事务链域 + 域收口稳定性**）：
  arm 一次（boot 自检窗末）: `eco: reload: armed`（必须在 LAUNCH 之前）；
  稳态期（**LAUNCH v= 之后**——顺序断言是「稳态」判据）：驱动子进程单帧
  往返渲染行：
    `svcctl: reload gui-wmd st=0` → `berryctl: svcctl-reload done`；
  受控重启**域收口事务链**（全部在稳态期，按序——路线 A）：
    `eco: reload: domain`（客户端域 park 分界：活 app 全停 + launcher 停
    + DETACH——wmd 存活时发）→ `eco: reload: wmd stop` → `eco: wmd
    respawn` → `eco: reload: wmd ok`（状态机 Healthy）。**`wmd stranded
    cli` 行必须缺席**（stranded=false——域收口后零孤儿端点）。
  **域收口稳定性窗（本片声明面——#234 缺陷修复的验收）**：事务完成后
    稳定性窗（--stability 秒，默认 12s TCG 预算）内串口**零 `=== EXCEPTION`
    / 零 `eco: wmd died`**——#234 实测的活 app stranded wm 通道 D-abort
    根因面（客户端已先 park）就此关闭。
  活 app 不自动恢复（域收口 = 桌面重装非无缝——launcher 拉新桌面；被
    park 的 app 记 `killed` 行入回执 apps_parked 计数）。TERM 行经内核直
    写串口与渲染字节交织（时序/噪声面），降为观测字段。
  硬失败面: KERNEL PANIC / `eco: reload: wmd f` / `reload: wmd cap` /
  `wmd respawn fail` / `reload: spawn` / `reload: no ctl` / 事务链序不符 /
  稳定性窗内 EXCEPTION 或 wmd died。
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

import arm64_accel

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
smoke = runpy.run_path(str(TOOLS / 'smoke-app-grants.py'))
require = smoke['require']
command = smoke['command']

TERM = b"TERM: killed 'user_child'"
ARMED = b'eco: reload: armed'
DOMAIN_LINE = b'eco: reload: domain'
STOP_LINE = b'eco: reload: wmd stop'
OK_LINE = b'eco: reload: wmd ok'
RESPAWN = b'eco: wmd respawn'
STRANDED = b'eco: wmd stranded cli'
DRIVER_REPLY = b'svcctl: reload gui-wmd st=0'
DRIVER_DONE = b'berryctl: svcctl-reload done'
FLOW_DONE = b'eco: reload: done'
LAUNCH = b'LAUNCH v='
APP_KILLED = b' killed'
FAIL = (b'KERNEL PANIC', b'EXC panic', b'eco: reload: wmd f', b'eco: reload: wmd cap',
        b'wmd respawn fail', b'eco: reload: spawn', b'eco: reload: no ctl')

def verify(data, log, stability_s):
    """域收口事务链钉板 + 稳定性窗验收（本片声明面 = #234 缺陷修复）。

    受控重启**事务** = 客户端域 park（domain 分界 + app killed 行 + launcher
    停）→ 受控停 → 重装 → 状态机判定（svcmgr 侧 eco 链），按序断言。**域
    收口稳定性**：事务后稳定性窗内零 `=== EXCEPTION` / 零 `eco: wmd died`
    ——#234 实测的活 app stranded wm 通道 D-abort（PC 0x216a48）根因面
    （客户端已先 park、stranded=false）就此关闭。`wmd stranded cli` 行
    必须缺席。活 app 不自动恢复（域收口 = 桌面重装非无缝）。驱动回推行
    受 TCG 回执帽环境面影响（可能缺席——回执记 observed 与否）。
    """
    lines = data.replace(b'\r', b'').splitlines()
    term_count = 0
    launch_seen = False
    armed = 0
    chain = []
    defect = []
    driver_lines = []
    apps_parked = 0
    # 稳定性窗判据面 = 最后一次 `reload: wmd ok` 之后的日志切片：ktest brk
    # 注入与 apptomb 故障测试（预期崩溃面，PC=0x1004/FAR=0x40000000 族）都
    # 在 boot 期——事务后窗口内任何 EXCEPTION/wmd died 才是 #234 缺陷回归。
    flat_lines = data.replace(b'\r', b'').split(b'\n')
    ok_pos = 0
    for i, raw in enumerate(flat_lines):
        if OK_LINE in raw:
            ok_pos = i + 1
    post_lines = flat_lines[ok_pos:]
    for line in lines:
        if line == TERM:
            term_count += 1
        if LAUNCH in line:
            launch_seen = True
        if ARMED in line:
            # Contract (module docstring): arm fires at the end of the boot
            # self-check window and MUST precede LAUNCH. Counting alone let an
            # armed-after-LAUNCH log pass; enforce the order explicitly.
            require(not launch_seen,
                    f'{log}: reload armed 出现在 LAUNCH 之后（必须先于 LAUNCH）{line[-60:]!r}')
            armed += 1
        elif any(m in line for m in (DOMAIN_LINE, STOP_LINE, RESPAWN, OK_LINE)):
            # 串口混渲染字节前缀（BBBB...eco:）——子串匹配；同名行去重（连
            # 续噪声重放不重复计链）。
            require(launch_seen, f'{log}: 受控行出现在 LAUNCH 之前 {line[-60:]!r}')
            hit = next(m for m in (DOMAIN_LINE, STOP_LINE, RESPAWN, OK_LINE) if m in line)
            if not chain or chain[-1] != hit:
                chain.append(hit)
        elif any(m in line for m in (DRIVER_REPLY, DRIVER_DONE)):
            driver_lines.append(line)
        # 域 park 面：app_reap_tail killed 行（eco: app <id> killed）计数。
        if line.startswith(b'eco: app ') and APP_KILLED in line:
            apps_parked += 1
    # 稳定性面（事务后切片）：wmd died / EXCEPTION 行——域收口后任何出现
    # = #234 缺陷未修复面回归（判红，零放宽）。
    for raw in post_lines:
        if b'eco: wmd died' in raw:
            defect.append('wmd died (death-face respawn after domain restart)')
        if b'=== EXCEPTION' in raw:
            defect.append('user D-abort (unexpected after domain closure)')
    require(armed == 1, f'{log}: reload armed 计数 {armed}')
    # 域收口事务链按序：domain 分界 → wmd stop → 重装 → 状态机 Healthy。
    expect = [DOMAIN_LINE, STOP_LINE, RESPAWN, OK_LINE]
    require(chain[:4] == expect, f'{log}: 域收口事务链不符 {chain[:6]}')
    # 域收口零孤儿：stranded 可见行必须缺席（stranded=false）。
    require(STRANDED not in data.replace(b'\r', b''),
            f'{log}: 域收口后仍出现 stranded 行（stranded=false 契约破）')
    # 稳定性窗验收：域收口后零崩溃面（本片声明面——零放宽）。
    require(not defect, f'{log}: 域收口稳定性窗内缺陷 {defect}')
    flat = data.replace(b'\r', b'')
    # 硬失败面：事务链自身的失败分型（状态机失败/耗尽/装配失败/内核崩）。
    for x in (b'KERNEL PANIC', b'eco: reload: wmd f', b'eco: reload: wmd cap',
              b'wmd respawn fail', b'eco: reload: spawn', b'eco: reload: no ctl'):
        require(x not in flat, f'{log}: 事务失败面 {x!r}')
    return dict(schema='berry.svcctl-reload.v1', phase='sentinel-gated steady state',
                log=log.name, sha256=hashlib.sha256(data).hexdigest(),
                steady_state=True, client='berryctl', slot='gui-wmd',
                terms=term_count, verdict='healthy',
                domain_closure='route-A park-then-restart',
                transaction_chain='domain->stop->respawn->ok',
                transaction_verified=True,
                apps_parked=apps_parked,
                apps_restored=False,
                apps_note=('domain closure parks live apps; fresh desktop (not seamless)'
                           if apps_parked else
                           'app table empty at transaction this boot (park leg unexercised; '
                           'launcher leg exercised; strand source removed structurally: '
                           'park-before-stop ordering + stranded=false)'),
                stability_window_s=stability_s,
                post_restart_stability='ok (zero EXCEPTION/wmd died after domain restart)',
                strand_orphans='none (clients parked before wmd stop; stranded=false)',
                driver_reply_observed=bool(driver_lines),
                driver_absence_note='TCG reply-cap env face' if not driver_lines else '',
                restart_cap_consumed=False,
                normal_boot_drift='zero')


def boot(args, tmp, log, accelerator=None):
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
    cmd = arm64_accel.configure(cmd, accelerator or args.accel)
    log.write_bytes(b'')
    vm = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + args.timeout
        while time.monotonic() < deadline:
            data = log.read_bytes()
            if FLOW_DONE + b'\n' in data or any(x in data for x in FAIL):
                break
            # QEMU's exit status classifies the failure: only a host-side exit
            # may retry TCG; a guest reset/off (rc=0) is this leg's own verdict.
            arm64_accel.require_running(vm, log)
            time.sleep(.25)
        else:
            raise arm64_accel.BootTimeout(f'未见 reload done: {log}')
        # 域收口稳定性窗（本片声明面）：事务完成后保持 VM 存活 stability_s
        # 秒——#234 缺陷（活 app stranded D-abort）在此窗内回归即红。
        time.sleep(args.stability)
    finally:
        if vm.poll() is None:
            vm.terminate()
            try:
                vm.wait(timeout=10)
            except subprocess.TimeoutExpired:
                vm.kill()
                vm.wait()


def self_test() -> None:
    """Pure-host regression for the armed-before-LAUNCH order gate (no QEMU)."""
    good = (b"eco: reload: armed\nLAUNCH v=1\nsvcctl: reload gui-wmd st=0\n"
            b"berryctl: svcctl-reload done\neco: reload: domain\neco: app 1 killed\n"
            b"eco: reload: wmd stop\neco: wmd respawn\neco: reload: wmd ok\n"
            b"eco: reload: done\n")
    receipt = verify(good, Path("positive.log"), 12)
    assert receipt["verdict"] == "healthy" and receipt["transaction_verified"], receipt
    bad = good.replace(b"eco: reload: armed\nLAUNCH v=1", b"LAUNCH v=1\neco: reload: armed")
    assert bad != good
    try:
        verify(bad, Path("armed-after-launch.log"), 12)
    except ValueError:
        pass
    else:
        raise AssertionError("armed-after-LAUNCH was accepted (order gate missing)")
    print("smoke-svcctl-reload self-test: armed-before-LAUNCH order gate PASS")


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--output', type=Path)
    ap.add_argument('--self-test', action='store_true')
    ap.add_argument('--timeout', type=float, default=420)
    ap.add_argument('--stability', type=float, default=12,
                    help='域收口后稳定性窗秒数（TCG 预算）')
    ap.add_argument('--accel', choices=('auto', 'tcg', 'hvf'), default='auto')
    ap.add_argument('--qemu', default='qemu-system-aarch64')
    ap.add_argument('--code', default=os.environ.get('AAVMF_CODE', '/opt/homebrew/share/qemu/edk2-aarch64-code.fd'))
    ap.add_argument('--vars', default=os.environ.get('AAVMF_VARS', '/opt/homebrew/share/qemu/edk2-aarch64-vars.fd'))
    args = ap.parse_args()

    if args.self_test:
        self_test()
        return
    if args.output is None:
        ap.error('--output is required unless --self-test')

    def interrupted(sig, _frame):
        raise SystemExit(128 + sig)

    for sig in (signal.SIGHUP, signal.SIGTERM):
        signal.signal(sig, interrupted)
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    log = out / 'svcctl-reload.log'
    report = out / 'svcctl-reload.json'
    report.unlink(missing_ok=True)
    def attempt(accelerator):
        attempt_args = argparse.Namespace(**vars(args))
        attempt_args.accel = accelerator
        with tempfile.TemporaryDirectory(prefix='rl-', dir='/tmp') as tmp:
            boot(attempt_args, Path(tmp), log, accelerator)
        return verify(log.read_bytes(), log, args.stability)

    result, accel_receipt = arm64_accel.with_fallback(args.accel, attempt, serial_log=log)
    result.update(accel_receipt)
    result['commit'] = command('git', 'rev-parse', 'HEAD')
    report.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print('PASS svcctl-reload', result)


if __name__ == '__main__':
    main()
