#!/usr/bin/env python3
"""Desktop runtime stop/start smoke（轮 07 续片——四链真实启停真值面）。

Boot form: 复用 gui8 的 EFI/pflash 图像靴形（-kernel 主路结构性无 fb，
四链真值面只能 EFI 靴）。全部产物来自既有构建件，本脚本零构建：
  1. rootfs.cpio（既有产物）→ cpio_filter 临时注入哨兵 `etc/desktop-rt`
     （svcmgr 的 cpio 门控：无哨兵 = 正常靴零新行零漂移）；
  2. mkimage --gpt 临时 pack 一张系统盘（--efi BERRYBOOT.EFI --kernel
     <kernel elf> --initrd <注入 cpio>——与 justfile image-gpt 同命令面）；
  3. AAVMF code（env AAVMF_CODE 或 brew 默认）+ 每 boot fresh blank
     vars.fd（64MiB 模板副本，不继承 BootOrder）+ FAT12 数据盘（mkfat 默认盘，
     不含 GUI8.SMK——常态桌面形态）+ fw_cfg display 800x600@60；
  4. QEMU `-serial file:` + QMP unix socket（短临时目录——macOS 104B 路径帽）；
  5. 系统盘 snapshot=on（绝不改既有镜像/产物）；
  6. 临时件（注入 cpio/pack 盘/vars/数据盘/QMP sock 目录）跑完即删。

启动命令说明（联调用）：
  先产既有构建件：just build-boot build（rootfs.cpio）+ mkimage：
    CARGO_TARGET_DIR=$PWD/tools/mkimage/cargo-target cargo build --locked \\
      --release --manifest-path tools/mkimage/Cargo.toml --target <host>
  再跑本脚本：
    python3 tools/smoke-desktop-rt.py --output out/desktop-rt [--accel auto|hvf|tcg]
  实际 QEMU 命令落 <output>/desktop-rt.cmd.txt（每跑覆写）。

Assertions（berry.desktop-rt.v1，按序 + 计数，主进程序列）：
  preamble 一次: `eco: rt begin` → `desktop: install ok` →
    `desktop: status installed=1 mask=0x0f refs=0 assets=3`（真值 0f）→
    `desktop: uninstall refused st=6`；
  每轮 ×2: `eco: rt stop` → 4×`TERM: killed 'user_child'`（客机进程任务名
    恒 user_child——TERM 只作计数证据）→
    `desktop: status installed=1 mask=0x00 refs=0 assets=3` →
    `eco: rt accepted` → `eco: guifbd respawn` → `eco: inputd respawn` →
    `eco: wmd respawn` → `eco: rt launcher`（真实装配成功后打印）→
    `desktop: status installed=1 mask=0x0f refs=0 assets=3` →
    `eco: rt caps zero`；
  收口一次: `eco: rt done`。
  失败面: KERNEL PANIC / EXC panic / svcmgr 被杀 / desktop serve 降级行
  （dp: no req / dp: peer dead / dp: enc / dp spawn / dp: no EOF / dp status
  系）在席即红；不要求初代 LAUNCH ok（自检窗无 app 服务——launcher 装配
  证据 = `eco: rt launcher`）。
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

# 按单轮窗口计数，不接受其他自验进程产生的 TERM 补足。
TERM = b"TERM: killed 'user_child'"
UP = b'desktop: status installed=1 mask=0x0f refs=0 assets=3'
PRE = [b'eco: rt begin', b'desktop: install ok', UP, b'desktop: uninstall refused st=6']
CYCLE = [b'eco: rt stop', b'desktop: stop ok',
         b'desktop: status installed=1 mask=0x00 refs=0 assets=3',
         b'eco: rt accepted', b'eco: guifbd respawn', b'eco: inputd respawn',
         b'eco: wmd respawn', b'eco: rt launcher', b'desktop: start accepted',
         UP, b'eco: rt caps zero']
DONE = b'eco: rt done'
FAIL = (b'KERNEL PANIC', b'EXC panic', b'eco: rt fail', b'eco: rt already dead',
        b'restart cap exhausted', b'eco: launcher wm', b'eco: launcher spawn',
        b'eco: launcher fs', b'eco: launcher restart', b'eco: dp ', b'eco: dp:',
        b'eco: guifbd handoff', b'wmsub: ', b'resp fail', b'respawn fail',
        b'eco: guifbd died', b'eco: inputd died', b'eco: wmd died', b'eco: launcher died')


def verify(data, log):
    lines = data.replace(b'\r', b'').splitlines()
    expected = PRE + CYCLE * 2 + [DONE]
    markers = set(expected)
    observed = []
    terms = []
    services = (b'FBW ok ', b'gui-inputd: up ', b'gui-wmd: up', b'WMSUB ok', b'LAUNCH v=')
    seen = set()
    starting = False
    stopping = False
    for line in lines:
        require(not any(x in line for x in FAIL), f'{log}: {line[-100:]!r}')
        if starting:
            seen.update(x for x in services if x in line)
        if stopping and line == TERM:
            terms[-1] += 1
        # 早期演示进程的无换行输出可以紧邻整行原子回执。
        marker = next((x for x in markers if line.endswith(x)), None)
        if marker is None:
            require(b'eco: rt ' not in line and b'desktop: ' not in line, f'异常回执 {line[-120:]!r}')
            continue
        observed.append(marker)
        if marker == b'eco: rt accepted':
            starting = True
            seen.clear()
        elif marker == CYCLE[-1]:
            require(seen == set(services), f'{log}: 复活后缺服务回执 {set(services) - seen}')
            starting = False
        if marker == CYCLE[0]:
            stopping = True
            terms.append(0)
        elif marker == CYCLE[1]:
            stopping = False
    require(observed == expected, f'{log}: 序列不符 {observed}')
    require(len(terms) == 2 and min(terms) >= 4, f'{log}: 每轮终止数不足 {terms}')
    return dict(schema='berry.desktop-rt.v1', phase='desktop-rt boot selftest',
                log=log.name, sha256=hashlib.sha256(data).hexdigest(), rounds=2,
                runtime_chain=True, term_min=8, terms=terms, rollback='deferred',
                assets_semantics='protocol-model-only', steady_state=False)


def boot(args, tmp, log, accelerator=None):
    gui = runpy.run_path(str(TOOLS / 'gui8-smoke.py'))
    sentinel = tmp / 'sentinel'
    sentinel.write_bytes(b'1')
    cpio = tmp / 'rootfs.cpio'
    # 不运行与本相无关的 gfx 基准；不改变原始档案。
    subprocess.run([sys.executable, '-B', str(TOOLS / 'cpio_filter.py'), 'rootfs.cpio', str(cpio),
                    '--remove', 'bin/gfxdemo',
                    '--add', f'etc/desktop-rt={sentinel}'], cwd=ROOT, check=True)
    host = command('just', '--evaluate', 'host')
    mkimage = TOOLS / 'mkimage/cargo-target' / host / 'release/mkimage'
    args.image = tmp / 'rt.img'
    subprocess.run([str(mkimage), str(args.image), '--gpt', '--efi', 'bootloader/berryboot/out/BERRYBOOT.EFI',
                    '--hello', 'bootloader/berryboot/hello.txt', '--kernel', command('bash', 'tools/paths.sh', 'kernel'),
                    '--initrd', str(cpio), '--size-mib', '96'], cwd=ROOT, check=True)
    disk = tmp / 'data.img'
    gui['create_data_disk'](disk, with_smoke=False)
    nvram = tmp / 'vars.fd'
    shutil.copyfile(args.vars, nvram)
    cmd = gui['qemu_command'](args, disk, nvram, tmp / 'qmp', log)
    # One shared policy owns -cpu/-accel and opt/berry/accel.  TCG keeps the
    # key absent so the guest executes the complete FPSR assertion.
    cmd = arm64_accel.configure(cmd, accelerator or args.accel)
    log.write_bytes(b'')
    vm = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + args.timeout
        while time.monotonic() < deadline:
            data = log.read_bytes()
            if DONE + b'\n' in data or any(x in data for x in FAIL):
                break
            # QEMU's exit status classifies the failure: only a host-side exit
            # may retry TCG; a guest reset/off (rc=0) is this leg's own verdict.
            arm64_accel.require_running(vm, log)
            time.sleep(.25)
        else:
            raise arm64_accel.BootTimeout(f'未见 rt done: {log}')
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
    ap.add_argument('--timeout', type=float, default=300)
    ap.add_argument('--accel', choices=('auto', 'tcg', 'hvf'), default='auto')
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
    log = out / 'desktop-rt.log'
    report = out / 'desktop-rt.json'
    report.unlink(missing_ok=True)
    def attempt(accelerator):
        attempt_args = argparse.Namespace(**vars(args))
        attempt_args.accel = accelerator
        with tempfile.TemporaryDirectory(prefix='drt-', dir='/tmp') as tmp:
            boot(attempt_args, Path(tmp), log, accelerator)
        return verify(log.read_bytes(), log)

    result, accel_receipt = arm64_accel.with_fallback(args.accel, attempt, serial_log=log)
    result.update(accel_receipt)
    result['commit'] = command('git', 'rev-parse', 'HEAD')
    report.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print('PASS desktop-rt', result)


if __name__ == '__main__':
    main()
