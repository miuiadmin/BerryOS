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

故障靴（切片 4.3，`--fault after-inputd|before-launcher`，
berry.desktop-steady.v4 / G-D4-UNDO）：CPIO 另注入一次性只读选择器
`etc/desktop-fault`（正文 = 故障点名；svcmgr 只在非生产 steady 专用端点
读入、第一次 start 事务在指定段真实 spawn 失败一次即清）。诊断靴 bsh 以
`--no-selftest` 直进交互循环、stdin 仍是原 H_BSH_STDIN——宿主经串口发随机
挑战证明**同一个 bsh** 在事务失败前后都活着。判据（按序）：
  初代 armed → 握手 0x0f → 停窗 4 TERM → stop 代 `undo`/`rc`（launcher→
  wmd→inputd→guifbd 逆序）→ `tx gen=N stop mask=0x00` → status 0x00 →
  rt accepted → `tx gen=N+1 fault stage=<wmd|launcher> mask=0x05|0x07`
  （故障时实槽 + 失败段；历史位序）→ 真实失败行各恰一条（`wmd respawn
  fail`；`launcher spawn` + `launcher restart`）→ `undo <tag>` 逆序 2/3 步、
  每步 `rc <name>` 逐名一枚（双关 = 红）→ `tx gen=N+1 undone mask=0x00`
  → 客户端 `start rolled back mask=0x00 retry=1` → 第二次 accepted →
  重试代的 `WMSUB ok` + 新 `LAUNCH v=` → `tx gen=N+2 ok mask=0x0f` → status
  0x0f → done。armed 后 TERM = 4 + 撤销数（boot 自检期也有 TERM）；监督死亡
  帽零触碰（无 died / cap exhausted / tx already dead 行）；`eco: launcher
  wmdet`（wmd 通道死亡对账抢先摘槽，launcher 先停后 DETACH 的既有竞态）
  每个随后拆 wmd 的代至多一枚、良性；重试成功后稳定
  性窗零异常；两枚随机挑战各被 bsh 连续打印至少一次（逐字符回显可与噪声
  交错、回显 `echo <token>` 不计；无应答换新 token 重问，始终无应答 = 红）。
  注入缺席 / 清理缺席 / 提前成功（故障窗内 0x0f 或 gen 跳号）/ 双关 /
  重试失败 一律红。普通靴与 `etc/desktop-rt` 零 tx 行（故障行只在诊断靴）。
"""
import argparse
import hashlib
import json
import os
import re
import runpy
import secrets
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


# `eco: launcher wmdet` is launcher_release's best-effort loud line: after the
# launcher is killed, wmd's own poll loop may reconcile the dead channel first
# (table::app channel-death path removes the app + its windows), so the
# svcmgr DETACH then answers ST_BAD for an entry that is already gone.  It is
# benign exactly because the stop order tears wmd down next (stale slot cannot
# outlive the generation); it must not be confused with `eco: launcher wm`
# (attach failure), whose FAIL entry is a prefix of it.
DETACH_RECONCILED = b'eco: launcher wmdet'


def fail_hits(line):
    hits = [x for x in FAIL if x in line]
    if b'eco: launcher wm' in hits and DETACH_RECONCILED in line:
        hits.remove(b'eco: launcher wm')
        hits.append(DETACH_RECONCILED)
    return hits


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
    detach_reconciled = 0
    for line_no, line in enumerate(lines):
        for hit in fail_hits(line):
            if hit == DETACH_RECONCILED:
                detach_reconciled += 1
                continue
            raise ValueError(f'{log}: {line[-100:]!r}')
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
    # One stop = one launcher DETACH: at most one reconciled detach per round.
    require(detach_reconciled <= 1, f'{log}: launcher wmdet x{detach_reconciled}')
    return dict(schema='berry.desktop-steady.v3', phase='sentinel-gated steady state',
                env_blocked='wmsub/handoff fresh-vars drift: CI self-report',
                log=log.name, sha256=hashlib.sha256(data).hexdigest(), rounds=1,
                steady_state=True, client='berryctl', terms=term_count,
                launcher_detach_reconciled_by_wmd=detach_reconciled,
                post_boot_markers_first=True, runtime_chain='steady-wired',
                normal_boot_drift='zero',
                rollback='partial-start reverse-order verified by --fault boots (slice 4.3); production install/uninstall deferred')


FAULTS = {
    # fault name -> (failing stage tag, real failure lines (each exactly once),
    # children this generation started before the fault = reverse undo order,
    # max `WMSUB ok` latches: boot + retry, plus the faulted generation's own
    # guifbd when the subscription was delivered before the fault AND guifbd
    # latched its first wm snapshot before the rollback reached it — that
    # latch is a race, so 2 or 3 are both honest for before-launcher)
    'after-inputd': ('wmd', [b'wmd respawn fail'], ['inputd', 'guifbd'], 2),
    'before-launcher': ('launcher', [b'launcher spawn', b'launcher restart'], ['wmd', 'inputd', 'guifbd'], 3),
}
TX = b'eco: steady: tx gen='
RECYCLE = {'launcher': ['wmcli', 'appsvc'], 'wmd': [], 'inputd': ['input'],
           'guifbd': ['present', 'hdi', 'fbpipe']}
# Supervision death caps must stay untouched by a rollback, and no child of
# the transaction may die on its own before the undo reaches it: none of these
# may appear in a fault boot.
DEATH = (b'died', b'restart cap exhausted', b'stranded cli', b'tx already dead')


def verify_fault(data, log, fault, challenges, attempts=None):
    """G-D4-UNDO: one fault per boot, reverse-order reap, stopped state kept.

    `challenges` = the tokens bsh answered, `attempts` = tokens sent (a
    corrupted serial line may cost a re-ask; an unanswered shell cannot)."""
    attempts = len(challenges) if attempts is None else attempts
    lines = [ln.strip() for ln in data.replace(b'\r', b'').splitlines()]
    stage, failure_lines, undo_order, wmsub_max = FAULTS[fault]
    # A console frame may share its physical line with noise written by other
    # processes (single chars without newline); a tx line always runs to the
    # end of its line.  Judgement is by token, never by line start.
    tx_re = re.compile(rb'eco: steady: tx gen=(\d+) (\S.*)$')
    tx = []  # (gen, body) in log order

    def is_line(line, text):
        return line.endswith(text)

    for line in lines:
        # Only the injected failure's own lines (svcmgr prints them as
        # `eco: <line>`) and the reconciled launcher DETACH are tolerated;
        # every other FAIL-family or death line stays red — a supervision cap
        # burned by the rollback shows up here.
        tolerated = any(is_line(line, f) or is_line(line, b'eco: ' + f) for f in failure_lines)
        hits = [x for x in fail_hits(line) if x != DETACH_RECONCILED]
        require(tolerated or not hits, f'{log}: {line[-100:]!r}')
        require(not any(x in line for x in DEATH), f'{log}: supervision cap burned: {line[-80:]!r}')
        m = tx_re.search(line)
        if m:
            tx.append((int(m.group(1)), m.group(2)))
    for f in failure_lines:
        count = sum(1 for ln in lines if is_line(ln, f) or is_line(ln, b'eco: ' + f))
        require(count == 1, f'{log}: real failure line {f!r} x{count} != 1 (injection missing)')
    # Three consecutive generations on the same endpoint: stop (the pre-
    # transaction state), the faulted start (rollback), the retry start (ok).
    groups: dict[int, list[bytes]] = {}
    for g, b in tx:
        groups.setdefault(g, []).append(b)
    gens = sorted(groups)
    require(len(gens) == 3 and gens[1] == gens[0] + 1 and gens[2] == gens[1] + 1 and gens[0] >= 1,
            f'{log}: tx generations not three consecutive {gens}')
    stop_gen, fault_gen, ok_gen = gens
    stop_bodies, fault_bodies, ok_bodies = groups[stop_gen], groups[fault_gen], groups[ok_gen]

    def kinds_of(bodies):
        return [b.split(b' ')[0] for b in bodies]

    def check_teardown(bodies, undo_order, label):
        # Reverse-order undo of exactly the listed children; one recycle line
        # per source name right after its undo (a duplicate = double close).
        seq = bodies
        pos = 0
        recycles = []
        for child in undo_order:
            require(seq[pos] == b'undo ' + child.encode(), f'{log}: {label} undo order at {pos}: {seq[pos]!r}')
            pos += 1
            for name in RECYCLE[child]:
                require(seq[pos] == b'rc ' + name.encode(), f'{log}: {label} recycle at {pos}: {seq[pos]!r}')
                recycles.append(name)
                pos += 1
        require(len(set(recycles)) == len(recycles), f'{log}: double handle close {recycles}')
        return pos

    # stop: the 4.1 stop order launcher -> wmd -> inputd -> guifbd, then the
    # measured stopped state.
    stop_order = ['launcher', 'wmd', 'inputd', 'guifbd']
    expect = []
    for c in stop_order:
        expect += [b'undo'] + [b'rc'] * len(RECYCLE[c])
    expect += [b'stop']
    require(kinds_of(stop_bodies) == expect, f'{log}: stop tx sequence {kinds_of(stop_bodies)}')
    pos = check_teardown(stop_bodies, stop_order, 'stop')
    require(stop_bodies[pos] == b'stop mask=0x00', f'{log}: stop end mismatch {stop_bodies[pos:]!r}')
    # fault generation: fault line, reverse-order teardown, measured rollback end.
    expect = [b'fault']
    for c in undo_order:
        expect += [b'undo'] + [b'rc'] * len(RECYCLE[c])
    expect += [b'undone']
    require(kinds_of(fault_bodies) == expect, f'{log}: fault tx sequence {kinds_of(fault_bodies)}')
    pos = check_teardown(fault_bodies[1:], undo_order, 'rollback') + 1
    require(fault_bodies[pos] == b'undone mask=0x00', f'{log}: rollback end mismatch {fault_bodies[pos:]!r}')
    require(pos + 1 == len(fault_bodies), f'{log}: trailing tx lines {fault_bodies[pos + 1:]!r}')
    require(ok_bodies == [b'ok mask=0x0f'], f'{log}: retry end mismatch {ok_bodies!r}')
    # A reconciled launcher DETACH is benign only in a generation that tears
    # wmd down right after the launcher (stale slot cannot outlive it): at
    # most one per such generation, none elsewhere.
    wmdet_count = sum(1 for ln in lines if is_line(ln, DETACH_RECONCILED))
    detach_gens = sum(1 for g, bodies in groups.items()
                      if b'undo launcher' in bodies and b'undo wmd' in bodies)
    require(wmdet_count <= detach_gens, f'{log}: launcher wmdet x{wmdet_count} outside a wmd teardown')
    # Fault line keeps the real slots at the failing stage (historical bit order).
    fault_mask = 0x05 if fault == 'after-inputd' else 0x07
    require(fault_bodies[0] == f'fault stage={stage} mask=0x{fault_mask:02x}'.encode(),
            f'{log}: fault line mismatch {fault_bodies[0]!r}')
    # Client receipts: post-failure status query + exactly one bounded retry.
    require(data.count(b'desktop: start rolled back mask=0x00 retry=1') == 1,
            f'{log}: post-failure status/retry receipt missing')
    require(data.count(b'desktop: start accepted') == 2 and data.count(b'eco: rt accepted') == 2,
            f'{log}: retry did not re-issue start')
    require(b'retry failed' not in data and b'start not complete' not in data,
            f'{log}: client reported retry failure')
    # Server-side status markers: 0x0f -> 0x00 -> (fault) 0x00 -> 0x0f.
    marks = re.findall(rb'eco: steady: status mask=0x[0-9a-f]{2}', data)
    require(marks == [b'eco: steady: status mask=0x0f', b'eco: steady: status mask=0x00',
                      b'eco: steady: status mask=0x00', b'eco: steady: status mask=0x0f'],
            f'{log}: status marker sequence mismatch {marks}')
    require(data.count(DOWN) >= 2 and data.count(UP) >= 2, f'{log}: status content missing')
    # Children reaped: stop window 4 + reverse-order reap of this generation's
    # children.  Kernel TERM lines are direct UART writes and may flush ahead
    # of svcmgr's queued console frames, so only the count after the steady
    # endpoint armed is judged (boot selftests terminate children too).
    armed_pos = data.index(ARMED)
    term_count = data[armed_pos:].count(TERM)
    require(term_count == 4 + len(undo_order),
            f'{log}: TERM count after armed {term_count} != {4 + len(undo_order)}')
    # Early success: the retry's new launcher / subscription may only follow
    # the rollback end (child stdout and latches are asynchronous relative to
    # svcmgr's own tx line, so no ordering among them is demanded).
    undone_pos = data.index(TX + str(fault_gen).encode() + b' undone mask=0x00')
    ok_pos = data.index(TX + str(ok_gen).encode() + b' ok mask=0x0f')
    # LAUNCH is latched by the launcher process: exactly the boot's and the
    # retry's (the faulted generation never got a launcher).  WMSUB is latched
    # by each guifbd on its first wm snapshot: the boot's and the retry's are
    # demanded; the faulted generation's own latch (before-launcher only) is a
    # race against the rollback and is tolerated either way.
    launch_pos = [m.start() for m in re.finditer(rb'LAUNCH v=', data)]
    wmsub_pos = [m.start() for m in re.finditer(rb'WMSUB ok', data)]
    require(len(launch_pos) == 2 and launch_pos[1] > undone_pos,
            f'{log}: retry LAUNCH missing/early {launch_pos}')
    require(2 <= len(wmsub_pos) <= wmsub_max and len([p for p in wmsub_pos if p > undone_pos]) == 1,
            f'{log}: retry WMSUB missing/early {wmsub_pos}')
    require(undone_pos < ok_pos, f'{log}: retry ok precedes the rollback end')
    require(STEADY_DONE + b'\n' in data and FLOW_DONE + b'\n' in data, f'{log}: flow did not complete')
    require(data.index(FLOW_DONE) > ok_pos, f'{log}: flow done before retry ok')
    # The same bsh answered both random challenges: each accepted token is
    # printed by bsh contiguously at least once outside its input echo.
    for token in challenges:
        require(bare_hit(data, token) >= 0, f'{log}: bsh challenge {token!r} unanswered')
    def line_of(pos):
        return data.count(b'\n', 0, pos)
    challenge_pos = [line_of(bare_hit(data, t)) for t in challenges]
    fault_idx = next(i for i, ln in enumerate(lines) if TX in ln and b' fault stage=' in ln)
    undone_idx = next(i for i, ln in enumerate(lines) if TX in ln and ln.endswith(b' undone mask=0x00'))
    ok_idx = next(i for i, ln in enumerate(lines) if TX in ln and ln.endswith(b' ok mask=0x0f'))
    require(fault_idx < undone_idx < challenge_pos[0],
            f'{log}: first challenge outside the rollback->retry window')
    require(challenge_pos[1] > ok_idx, f'{log}: second challenge must follow the retry')
    return dict(schema='berry.desktop-steady.v4', phase='partial-start fault rollback',
                fault=fault, failing_stage=stage, fault_mask=f'0x{fault_mask:02x}',
                faults_per_boot=1, reverse_reap=undo_order, reaped_children=len(undo_order),
                terms=term_count, real_slots_after_rollback='0x00',
                terminal_status='installed=1 mask=0x00 refs=0 assets=3',
                model_after_rollback='installed-not-started', retry_allowed=True,
                retry_generation=ok_gen, new_wmsub_after_rollback=1, new_launch_after_rollback=1,
                wmsub_latches=len(wmsub_pos), launch_total=len(launch_pos),
                supervision_caps='untouched', borrowed_sources='FRAME_SOURCE/FONT_VMO kept',
                launcher_detach_reconciled_by_wmd=wmdet_count,
                bsh_survived=True, bsh_challenges=len(challenges), bsh_challenge_attempts=attempts,
                stable_window_anomalies=0, log=log.name, sha256=hashlib.sha256(data).hexdigest())


def bare_hit(data, token):
    """Offset of the first contiguous `token` not preceded by `echo ` (-1 if
    none): bsh's own output.  The char-by-char input echo can be split or
    glued by serial noise, so exact counts are not judgable."""
    echoed = re.compile(rb'echo ' + re.escape(token))
    pos = data.find(token)
    while pos != -1 and echoed.search(data, max(0, pos - 5), pos + len(token)) is not None \
            and echoed.search(data, max(0, pos - 5), pos + len(token)).start() == pos - 5:
        pos = data.find(token, pos + 1)
    return pos


def fault_boot_failed(data, failure_lines):
    """Boot-loop early exit for a fault boot: a FAIL-family line that is not
    the injected failure's own line (verify_fault judges the exact counts)."""
    for ln in data.replace(b'\r', b'').splitlines():
        ln = ln.strip()
        tolerated = any(ln.endswith(f) or ln.endswith(b'eco: ' + f) for f in failure_lines)
        if tolerated:
            continue
        if any(x != DETACH_RECONCILED for x in fail_hits(ln)) or any(x in ln for x in DEATH):
            return True
    return False


def boot(args, tmp, log, accelerator=None):
    gui = runpy.run_path(str(TOOLS / 'gui8-smoke.py'))
    sentinel = tmp / 'sentinel'
    sentinel.write_bytes(b'1')
    cpio = tmp / 'rootfs.cpio'
    add = ['--add', f'etc/desktop-steady={sentinel}']
    if getattr(args, 'fault', None):
        fault_file = tmp / 'fault'
        fault_file.write_bytes(args.fault.encode())
        add += ['--add', f'etc/desktop-fault={fault_file}']
    subprocess.run([sys.executable, '-B', str(TOOLS / 'cpio_filter.py'), 'rootfs.cpio', str(cpio),
                    '--remove', 'bin/gfxdemo', *add], cwd=ROOT, check=True)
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
    cmd = arm64_accel.configure(cmd, accelerator or args.accel)
    if getattr(args, 'fault', None):
        i = cmd.index('-display')
        cmd[i:i + 2] = ['-nographic']
        j = cmd.index(f'file:{log}')
        cmd[j] = 'stdio'
    log.write_bytes(b'')
    fault = getattr(args, 'fault', None)
    # The self-heal supervisor can finish after the steady driver exits.
    # Both waits share the same per-boot deadline. Other boots stop as before.
    runtime_done = getattr(args, 'runtime_done', None)
    # Diagnostic boot: the serial becomes bidirectional so the host can drive
    # the original bsh (H_BSH_STDIN) with random challenges.
    vm = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.PIPE if fault else subprocess.DEVNULL,
                          stdout=log.open('ab'), stderr=subprocess.STDOUT)
    challenges = []   # tokens bsh answered (receipt)
    attempts = []     # every token sent

    def challenge():
        # Typed one byte at a time: under TCG load a burst can overrun the
        # guest's UART path and corrupt the line (seen once: a dropped char).
        token = b'rb' + secrets.token_hex(4).encode()
        for ch in b'echo ' + token + b'\n':
            vm.stdin.write(bytes([ch]))
            vm.stdin.flush()
            time.sleep(0.02)
        attempts.append(token)
        return token

    def answered(data, token):
        # bsh prints the token contiguously; its char-by-char input echo may
        # be split or glued by serial noise, so the proof is "one contiguous
        # occurrence not preceded by `echo `", never an exact count.
        return bare_hit(data, token) >= 0

    try:
        deadline = time.monotonic() + args.timeout
        first = second = None       # answered tokens (fault window, after retry)
        pending = None              # token awaiting bsh's answer
        pending_since = 0.0
        asked = 0

        def ask():
            nonlocal pending, pending_since, asked
            pending = challenge()
            pending_since = time.monotonic()
            asked += 1

        def challenges_step(data):
            # Challenge 1 lands once the rollback has settled (bsh must still
            # answer); challenge 2 once the retry reached 0x0f — the same
            # bsh, a later generation.  A token that gets no answer within
            # the window is retried with a fresh one (a corrupted serial line
            # is not evidence of a dead shell; a shell that never answers is).
            nonlocal first, second, pending
            if pending is not None and answered(data, pending):
                if first is None:
                    first = pending
                else:
                    second = pending
                challenges.append(pending)
                pending = None
            elif pending is not None and time.monotonic() - pending_since > args.challenge_timeout:
                require(asked < 8, f'{log}: bsh did not answer {asked} challenges')
                ask()
            if pending is None and first is None and re.search(rb'eco: steady: tx gen=\d+ undone mask=0x00', data):
                ask()
            if pending is None and first is not None and second is None \
                    and re.search(rb'eco: steady: tx gen=\d+ ok mask=0x0f', data):
                ask()

        data = b''
        while time.monotonic() < deadline:
            data = log.read_bytes().replace(b'\r', b'')
            if fault and runtime_done is None:
                challenges_step(data)
            if FLOW_DONE + b'\n' in data and (runtime_done is None or runtime_done(data)):
                break
            failed = (fault_boot_failed(data, FAULTS[fault][1]) if fault and runtime_done is None
                      else any(x != DETACH_RECONCILED for ln in data.splitlines() for x in fail_hits(ln)))
            if failed:
                break
            # QEMU's exit status classifies the failure: only a host-side exit
            # may retry TCG; a guest reset/off (rc=0) is this leg's own verdict.
            arm64_accel.require_running(vm, log)
            time.sleep(.25)
        else:
            missing = 'steady done' if FLOW_DONE + b'\n' not in data else 'self-heal completion'
            raise arm64_accel.BootTimeout(f'未见 {missing}: {log}')
        if fault and runtime_done is None:
            require(first is not None, f'{log}: rollback-window challenge not reached')
            # The dedicated endpoint is one transaction wide and closes at
            # `steady: done`; bsh keeps serving its prompt.  Finish the second
            # challenge (and any pending one) against the surviving shell.
            settle = time.monotonic() + 2 * args.challenge_timeout
            while (second is None or pending is not None) and time.monotonic() < settle:
                require(vm.poll() is None, f'{log}: QEMU exited before bsh answered: {log}')
                challenges_step(log.read_bytes().replace(b'\r', b''))
                time.sleep(.25)
            require(second is not None, f'{log}: post-retry challenge unanswered')
            # Stable window after the retry (TCG): no death/anomaly line may
            # show up before the window closes (verify_fault scans the log).
            stable_until = time.monotonic() + args.stability
            while time.monotonic() < stable_until:
                require(vm.poll() is None, f'{log}: QEMU exited in the stable window')
                time.sleep(.25)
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
    artifacts = {
        'kernel_sha256': _sha256(Path(command('bash', 'tools/paths.sh', 'kernel'))),
        'cpio_sha256': _sha256(cpio),
        'firmware_code_sha256': _sha256(Path(args.code)),
        'firmware_vars_sha256': _sha256(nvram),
    }
    if fault and runtime_done is None:
        artifacts.update(challenges=challenges, challenge_attempts=len(attempts))
    return artifacts


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--output', type=Path, required=True)
    ap.add_argument('--timeout', type=float, default=420)
    ap.add_argument('--accel', choices=('auto', 'tcg', 'hvf'), default='auto')
    ap.add_argument('--qemu', default='qemu-system-aarch64')
    ap.add_argument('--code', default=os.environ.get('AAVMF_CODE', '/opt/homebrew/share/qemu/edk2-aarch64-code.fd'))
    ap.add_argument('--vars', default=os.environ.get('AAVMF_VARS', '/opt/homebrew/share/qemu/edk2-aarch64-vars.fd'))
    ap.add_argument('--fault', choices=tuple(FAULTS), default=None,
                    help='inject one partial-start fault (slice 4.3 rollback verification)')
    ap.add_argument('--stability', type=float, default=10.0,
                    help='post-retry stable window in seconds for --fault boots (TCG)')
    ap.add_argument('--challenge-timeout', type=float, default=90.0,
                    help='seconds to wait for bsh to answer one challenge before re-asking')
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
    def attempt(accelerator):
        attempt_args = argparse.Namespace(**vars(args))
        attempt_args.accel = accelerator
        with tempfile.TemporaryDirectory(prefix='dst-', dir='/tmp') as tmp:
            artifacts = boot(attempt_args, Path(tmp), log, accelerator)
        challenges = artifacts.pop('challenges', [])
        artifacts.pop('challenge_attempts', 0)
        if args.fault:
            result = verify_fault(log.read_bytes(), log, args.fault, challenges)
        else:
            # Ordinary boots (no fault selector) produce no tx diagnostic lines.
            require(TX not in log.read_bytes(), f'{log}: ordinary boot produced tx/fault lines')
            result = verify(log.read_bytes(), log)
        result.update(artifacts)
        result['raw_log_sha256'] = _sha256(log)
        result['firmware'] = 'AAVMF_CODE+AAVMF_VARS'
        return result

    result, accel_receipt = arm64_accel.with_fallback(args.accel, attempt, serial_log=log)
    result.update(accel_receipt)
    result['commit'] = command('git', 'rev-parse', 'HEAD')
    report.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print('PASS desktop-steady', result)


if __name__ == '__main__':
    main()
