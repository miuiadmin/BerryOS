#!/usr/bin/env python3
"""AArch64/QEMU leg for the gated BerryOS RSP target (slice 6.2 kernel/QEMU leg).

Four cold TCG boots share one topology (``-kernel`` + fw_cfg rootfs0 +
``noktest=1`` + ``demo-face=off``, serial on a Unix-socket chardev with a log
file).  The only difference is the debug gift pair:

* ``gift_userdebug`` — ``opt/berry/debug-gift`` (1 byte ``1``) +
  ``opt/berry/build-type=userdebug``: the kernel registers the EL0 debug trap
  callback, spawns the debug target (attach BRK at its entry, kernel-chosen
  breakpoint address published on serial) and ``berry rsp`` drives the real
  host session: stop cue, ``Z0`` at the kernel-chosen address, continue, BRK
  hit (pc/sp/x0..x7/cpsr), N single-steps with strictly increasing pc,
  ``z0``, continue; the boot then proceeds to the stock userspace markers.
* ``gift_user`` — gift + ``build-type=user``: ``DEBUG gift refused build=user``,
  no ``DEBUG ready``/``DEBUG stop``, host session refused.
* ``gift_no_build`` — gift without build-type: refused the same way
  (``build=absent``).
* ``no_gift`` — production: zero ``DEBUG`` markers and no RSP frame on the
  wire; the host session's breakpoint request is refused (BRK without gift).

Every leg refuses a guest fault (``KERNEL PANIC`` / ``=== EXCEPTION`` / task
kill) and requires the post-scheduler userspace marker, so "continues to
normal boot" is evidence, not narration.  ``--self-test`` runs the serial
judge on synthetic logs (positive, each negative, and mutations) without QEMU.

Receipt schema: ``berry.rsp-target-tcg.v1``.  NOT_PROVEN: hardware
breakpoints/watchpoints, real board, VMware/VirtualBox.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = 'berry.rsp-target-tcg.v1'
# The debug target template's kernel-chosen breakpoint (user.rs DBG_TARGET_BP_OFF).
BREAKPOINT = 0x1004
ATTACH = 0x1000
# Kernel uart_put_hex64: fixed 16 lowercase hex digits, no prefix.
STOP_LINE_RE = re.compile(
    rb'DEBUG stop kind=(swbreak|step) pc=0x[0-9a-f]{16} sp=0x[0-9a-f]{16} '
    rb'cpsr=0x[0-9a-f]{16}(?: x\d{1,2}=0x[0-9a-f]{16}){31}\n')
STOP_PC_RE = re.compile(rb'DEBUG stop kind=(swbreak|step) pc=0x([0-9a-f]{16}) ')
TARGET_LINE_RE = re.compile(
    rb'DEBUG target entry=0x([0-9a-f]{16}) addr=0x([0-9a-f]{16}) asid=0x([0-9a-f]{16})\n')
STOP_FRAME_RE = re.compile(rb'\$T05thread:([0-9a-f]+);(swbreak:;)?#[0-9a-f]{2}')
REG_RE = re.compile(rb' (x\d{1,2})=0x([0-9a-f]{16})')
FAULT_MARKERS = (b'KERNEL PANIC', b'=== EXCEPTION', b'EXC panic', b'kill user task')
# Printed by svcmgr once the scheduler runs userspace (no framebuffer here).
BOOT_DONE = b'eco: fb absent\n'
# Periodic userspace/kernel heartbeat lines of the stock noktest boot; seeing one
# *after* the host session (on a freshly connected client) proves the boot kept
# running instead of silently hanging behind the stopped debug target.
HEARTBEAT_RE = re.compile(rb'(?:PWRT tick n=\d+|SCHED picks i:|switches=\d+ kl=|bsh> )')


def hx(v: int) -> bytes:
    return f'0x{v:016x}'.encode()


class Leg:
    def __init__(self, name: str, gift: bool, build: str | None, session: bool):
        self.name = name
        self.gift = gift
        self.build = build
        self.session = session


LEGS = (
    Leg('gift_userdebug', True, 'userdebug', True),
    Leg('gift_user', True, 'user', False),
    Leg('gift_no_build', True, None, False),
    Leg('no_gift', False, None, False),
)


def decode_g_block(hex_text: str) -> dict[str, int]:
    """Decode the 268-byte AArch64 `g` block: x0..x30 (LE u64), sp, pc, cpsr (LE u32)."""
    raw = bytes.fromhex(hex_text)
    regs = {f'x{i}': int.from_bytes(raw[8 * i:8 * i + 8], 'little') for i in range(31)}
    regs['sp'] = int.from_bytes(raw[8 * 31:8 * 32], 'little')
    regs['pc'] = int.from_bytes(raw[8 * 32:8 * 33], 'little')
    regs['cpsr'] = int.from_bytes(raw[8 * 33:8 * 33 + 4], 'little')
    return regs


def judge(leg: Leg, serial: bytes, host: dict | None, steps: int) -> list[str]:
    """Pure serial/host-receipt judge; returns a list of failures (empty = pass)."""
    errs: list[str] = []
    for marker in FAULT_MARKERS:
        if marker in serial:
            errs.append(f'guest fault marker {marker!r}')
    debug_lines = [line for line in serial.split(b'\n') if line.startswith(b'DEBUG ')]
    stops = [(m.group(1), int(m.group(2), 16)) for m in STOP_PC_RE.finditer(serial)]
    complete = STOP_LINE_RE.findall(serial)
    if len(complete) != len(stops):
        errs.append(f'{len(stops) - len(complete)} stop lines are incomplete (pc/sp/regs)')
    if BOOT_DONE not in serial:
        errs.append('boot never reached the userspace marker')
    if leg.name == 'gift_userdebug':
        want = [b'DEBUG gate on build=userdebug', b'DEBUG ready',
                b'DEBUG target entry=' + hx(ATTACH) + b' addr=' + hx(BREAKPOINT) + b' asid=']
        for line in want[:-1]:
            if debug_lines.count(line) != 1:
                errs.append(f'expected exactly one {line!r}, got {debug_lines.count(line)}')
        targets = TARGET_LINE_RE.findall(serial)
        if len(targets) != 1 or int(targets[0][0], 16) != ATTACH or int(targets[0][1], 16) != BREAKPOINT:
            errs.append(f'debug target publication mismatch: {targets}')
        asid = int(targets[0][2], 16) if targets else 0
        if asid == 0:
            errs.append('debug target asid must be a real nonzero process ASID')
        wire = STOP_FRAME_RE.findall(serial)
        if not wire or any(int(t, 16) != asid for t, _ in wire):
            errs.append(f'stop frames do not carry the target asid {asid:#x}: {[t for t, _ in wire]}')
        if sum(1 for _, reason in wire if reason) < 1 or sum(1 for _, reason in wire if not reason) < steps:
            errs.append(f'stop frame kinds wrong (swbreak/step): {[(t, bool(r)) for t, r in wire]}')
        if any(line.startswith(b'DEBUG gift refused') for line in debug_lines):
            errs.append('gift refused in the positive leg')
        attach = [pc for kind, pc in stops if kind == b'swbreak' and pc == ATTACH]
        hits = [pc for kind, pc in stops if kind == b'swbreak' and pc == BREAKPOINT]
        step_pcs = [pc for kind, pc in stops if kind == b'step']
        if not attach:
            errs.append('no attach stop at the debug target entry')
        if not hits:
            errs.append('no BRK hit stop at the kernel-chosen address')
        if len(step_pcs) < steps:
            errs.append(f'{len(step_pcs)} step stops < {steps}')
        if any(b <= a for a, b in zip(step_pcs, step_pcs[1:])):
            errs.append('kernel step pcs are not strictly increasing')
        if host is None:
            errs.append('host session receipt missing')
        else:
            if host.get('schema') != 'berry.rsp-host-session.v1' or host.get('status') != 'PASS':
                errs.append(f'host session did not pass: {host.get("status")} {host.get("error")}')
            hit = host.get('hit') or {}
            if hit.get('pc') != BREAKPOINT:
                errs.append(f'host hit pc {hit.get("pc")} != {BREAKPOINT:#x}')
            if hit.get('thread') != asid:
                errs.append(f'host hit thread {hit.get("thread")} != target asid {asid:#x}')
            if hit.get('reason') != 'SwBreak' and 'swbreak' not in str(hit.get('reason', '')).lower():
                errs.append(f'host hit reason {hit.get("reason")!r} is not a software breakpoint')
            host_steps = [s.get('pc') for s in host.get('steps', [])]
            if len(host_steps) != steps or any(b <= a for a, b in zip(host_steps, host_steps[1:])):
                errs.append(f'host step pcs not {steps} strictly increasing: {host_steps}')
            if any(s.get('thread') != asid for s in host.get('steps', [])):
                errs.append('host step thread ids do not match the target asid')
            if host_steps != step_pcs:
                errs.append(f'host/kernel step pcs disagree: {host_steps} vs {step_pcs}')
            regs = host.get('registers') or {}
            if not {'x0', 'x7', 'cpsr'} <= regs.keys():
                errs.append('host registers incomplete')
            wire_regs = None
            try:
                wire_regs = decode_g_block(regs.get('g_block_hex', ''))
                if len(regs.get('g_block_hex', '')) != 2 * 268 or len(regs.get('x8_x30', [])) != 23:
                    errs.append('host g block / x8..x30 projection incomplete')
            except ValueError:
                errs.append('host g block is not hexadecimal')
            kernel_line = None
            for m in STOP_LINE_RE.finditer(serial):
                if STOP_PC_RE.match(m.group(0)) and int(STOP_PC_RE.match(m.group(0)).group(2), 16) == BREAKPOINT:
                    kernel_line = m.group(0)
            if wire_regs is None or kernel_line is None:
                errs.append('cannot cross-check kernel stop line against the wire register block')
            else:
                kernel_regs = {k.decode(): int(v, 16) for k, v in REG_RE.findall(kernel_line)}
                if len(kernel_regs) != 31:
                    errs.append('kernel stop line does not list x0..x30')
                for name, value in kernel_regs.items():
                    if wire_regs.get(name) != value:
                        errs.append(f'{name}: kernel line {value:#x} != wire {wire_regs.get(name)}')
                if wire_regs.get('pc') != BREAKPOINT or wire_regs.get('sp') != hit.get('sp'):
                    errs.append('wire pc/sp disagree with the hit stop')
            if host.get('pc_monotonic') is not True or host.get('removed') is not True or host.get('continued') is not True:
                errs.append('host session did not remove the BRK and continue')
    else:
        expected = [b'DEBUG gift refused build=' + (leg.build or 'absent').encode()] if leg.gift else []
        if debug_lines != expected:
            errs.append(f'debug lines {debug_lines} != {expected}')
        if stops or b'DEBUG stop' in serial or b'DEBUG ready' in serial:
            errs.append('refused/production boot exposed a stop or ready marker')
        if b'$' in serial:
            errs.append('refused/production boot emitted an RSP frame')
        if host is None:
            errs.append('host probe receipt missing')
        elif host.get('status') != 'FAIL':
            errs.append(f'host session must be refused, got {host.get("status")}')
        if BOOT_DONE not in serial:
            errs.append('boot never reached the userspace marker')
    return errs


def judge_heartbeat(captured: bytes) -> list[str]:
    """Post-session liveness judge for the bytes read on the settle client."""
    errs = [f'guest fault marker {m!r}' for m in FAULT_MARKERS if m in captured]
    if not HEARTBEAT_RE.search(captured):
        errs.append('no heartbeat after the host session (boot did not continue)')
    return errs


def _run_logged(cmd: list[str], out: Path, timeout: float | None = None) -> tuple[int, bytes, bytes]:
    try:
        p = subprocess.run(cmd, cwd=ROOT, capture_output=True, timeout=timeout)
        return p.returncode, p.stdout, p.stderr
    except subprocess.TimeoutExpired as exc:
        (out.parent / (out.name + '.timeout')).write_text('timed out\n', encoding='utf-8')
        return 124, exc.stdout or b'', exc.stderr or b''


def locate(what: str, explicit: Path | None, candidates: list[Path], env: str | None = None) -> Path:
    if explicit is not None:
        return explicit
    if env and os.environ.get(env):
        return Path(os.environ[env])
    for c in candidates:
        if c.is_file():
            return c
    raise SystemExit(f'NOT_RUN: {what} not found (tried {", ".join(str(c) for c in candidates)})')


def find_artifacts(args: argparse.Namespace) -> tuple[Path, Path, Path]:
    host = subprocess.check_output(['rustc', '-vV'], text=True)
    host = re.search(r'^host: (.*)$', host, re.M).group(1)
    target_dir = subprocess.run(['bash', 'tools/paths.sh', 'target-dir'], cwd=ROOT, capture_output=True, text=True)
    td = Path(target_dir.stdout.strip()) if target_dir.returncode == 0 else ROOT / 'cargo-target'
    kernel = locate('kernel ELF', args.kernel, [td / 'aarch64-unknown-none/debug/berry-kernel'])
    rootfs = locate('rootfs (run just build-user first)', args.rootfs,
                    [ROOT / 'rootfs0.cpio', ROOT / 'rootfs.cpio'])
    berry = locate('berry host tool', args.berry, [td / host / 'debug/berry', td / host / 'release/berry'])
    return kernel, rootfs, berry


def qemu_cmd(qemu: str, kernel: Path, rootfs: Path, sock: Path, log: Path, fw: list[str]) -> list[str]:
    return [qemu, '-machine', 'virt', '-cpu', 'cortex-a72', '-accel', 'tcg', '-m', '128M',
            '-display', 'none', '-monitor', 'none', '-net', 'none', '-no-reboot',
            '-kernel', str(kernel),
            '-fw_cfg', 'name=opt/berry/rootfs0,file=' + str(rootfs).replace(',', ',,'),
            '-fw_cfg', 'name=opt/berry/noktest,string=1',
            '-fw_cfg', 'name=opt/berry/demo-face,string=off',
            *fw,
            '-chardev', f'socket,id=ser0,path={sock},server=on,wait=off,logfile={log}',
            '-serial', 'chardev:ser0']


def run_leg(leg: Leg, args: argparse.Namespace, kernel: Path, rootfs: Path, berry: Path,
            out: Path, tmp: Path) -> dict:
    sock = tmp / f'{leg.name}.sock'
    serial = out / f'{leg.name}.serial.log'
    gift = tmp / 'gift'
    gift.write_bytes(b'1')
    fw: list[str] = []
    if leg.gift:
        fw += ['-fw_cfg', f'name=opt/berry/debug-gift,file={gift}']
    if leg.build is not None:
        fw += ['-fw_cfg', f'name=opt/berry/build-type,string={leg.build}']
    qemu = shutil.which(args.qemu or 'qemu-system-aarch64')
    if qemu is None:
        raise SystemExit('NOT_RUN: qemu-system-aarch64 not found')
    host: dict | None = None
    host_rc = None
    vm_out = (out / f'{leg.name}.qemu.log').open('wb')
    vm = subprocess.Popen(qemu_cmd(qemu, kernel, rootfs, sock, serial, fw), cwd=ROOT,
                          stdin=subprocess.DEVNULL, stdout=vm_out, stderr=subprocess.STDOUT)
    try:
        deadline = time.monotonic() + 15
        while not sock.exists() and time.monotonic() < deadline and vm.poll() is None:
            time.sleep(0.05)
        # The host session attaches before the kernel reaches the debug target,
        # so it sees the attach stop cue; it then drives the scripted flow.
        host_cmd = [str(berry), '--json', 'rsp', '--unix', str(sock),
                    '--breakpoint', hex(BREAKPOINT), '--steps', str(args.steps),
                    '--timeout-ms', str(args.host_timeout_ms if leg.session else args.refused_timeout_ms)]
        host_rc, host_out, host_err = _run_logged(host_cmd, out / f'{leg.name}.host.json',
                                                  timeout=args.host_total_s)
        (out / f'{leg.name}.host.stderr').write_bytes(host_err)
        text = host_out.decode('utf-8', 'replace').strip().splitlines()
        for line in reversed(text):
            if line.startswith('{'):
                try:
                    host = json.loads(line)
                except json.JSONDecodeError:
                    host = None
                break
        if host is not None and host.get('t') == 'error':
            # The CLI reports a refused session as its error envelope (no
            # receipt was produced); keep it as a FAIL receipt for the judge.
            host = {'schema': 'berry.rsp-host-session.v1', 'status': 'FAIL',
                    'error': host.get('message')}
        if host is None:
            (out / f'{leg.name}.host.stdout').write_bytes(host_out)
            host = {'schema': 'berry.rsp-host-session.v1', 'status': 'FAIL',
                    'error': f'no host receipt (rc={host_rc})'}
        (out / f'{leg.name}.host.json').write_text(json.dumps(host, sort_keys=True, indent=1) + '\n',
                                                  encoding='utf-8')
        # Let the boot continue after the session.  Guest bytes are observed on
        # a live connection: attach our own reader and wait for a heartbeat —
        # the system must keep running once the target resumed (or, in the
        # refused legs, after the host probe was refused).
        captured = bytearray()
        deadline = time.monotonic() + args.settle_s
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as reader:
                reader.settimeout(1.0)
                reader.connect(str(sock))
                while time.monotonic() < deadline and vm.poll() is None:
                    try:
                        chunk = reader.recv(4096)
                    except socket.timeout:
                        continue
                    if not chunk:
                        break
                    captured.extend(chunk)
                    text = bytes(captured).replace(b'\r', b'')
                    if HEARTBEAT_RE.search(text) or any(m in text for m in FAULT_MARKERS):
                        break
        except OSError as exc:
            captured.extend(f'\nsettle reader error: {exc}\n'.encode())
        (out / f'{leg.name}.settle.log').write_bytes(bytes(captured))
    finally:
        if vm.poll() is None:
            vm.terminate()
            try:
                vm.wait(timeout=10)
            except subprocess.TimeoutExpired:
                vm.kill()
                vm.wait()
        vm_out.close()
    data = serial.read_bytes().replace(b'\r', b'') if serial.exists() else b''
    errs = judge(leg, data, host, args.steps)
    errs += judge_heartbeat(bytes(captured).replace(b'\r', b''))
    receipt = {
        'schema': SCHEMA,
        'leg': leg.name,
        'gift': leg.gift,
        'build_type': leg.build or 'absent',
        'status': 'PASS' if not errs else 'FAIL',
        'failures': errs,
        'host_rc': host_rc,
        'host_status': host.get('status'),
        'stop_lines': len(STOP_LINE_RE.findall(data)),
        'heartbeat_after_session': bool(HEARTBEAT_RE.search(bytes(captured))),
        'debug_lines': [l.decode('ascii', 'replace') for l in data.split(b'\n') if l.startswith(b'DEBUG ')],
        'serial': os.path.relpath(serial, ROOT) if serial.exists() else None,
        'hardware_breakpoint': 'NOT_PROVEN',
        'watchpoint': 'NOT_PROVEN',
    }
    (out / f'{leg.name}.receipt.json').write_text(json.dumps(receipt, sort_keys=True, indent=1) + '\n',
                                                 encoding='utf-8')
    return receipt


def self_test() -> dict:
    steps = 3
    step_pcs = [0x1008, 0x100c, 0x1010]
    asid = 7

    def stop(kind: bytes, pc: int) -> bytes:
        return (f'DEBUG stop kind={kind.decode()} pc=0x{pc:016x} sp=0x000000000003b000 cpsr=0x00000000000003c5'
                + ''.join(f' x{i}=0x{i:016x}' for i in range(31)) + '\n').encode()

    def frame(body: bytes) -> bytes:
        return b'$' + body + f'#{sum(body) & 0xFF:02x}'.encode()

    def stop_frame(reason: bytes = b'') -> bytes:
        return frame(b'T05thread:' + f'{asid:x}'.encode() + b';' + reason)

    def g_hex(x_regs) -> str:
        return (''.join(v.to_bytes(8, 'little').hex() for v in x_regs) + (0x3b000).to_bytes(8, 'little').hex()
                + BREAKPOINT.to_bytes(8, 'little').hex() + (0x3c5).to_bytes(4, 'little').hex())

    g_block = g_hex(range(31))
    good = (b'BerryOS boot\nDEBUG gate on build=userdebug\nDEBUG ready\n'
            b'DEBUG target entry=0x0000000000001000 addr=0x0000000000001004 asid=0x0000000000000007\n'
            + stop(b'swbreak', ATTACH) + b'+' + stop_frame(b'swbreak:;')
            + stop(b'swbreak', BREAKPOINT) + b'+' + stop_frame(b'swbreak:;')
            + b''.join(stop(b'step', pc) + b'+' + stop_frame() for pc in step_pcs) + BOOT_DONE)
    host = {'schema': 'berry.rsp-host-session.v1', 'status': 'PASS',
            'hit': {'pc': BREAKPOINT, 'sp': 0x3b000, 'reason': 'SwBreak', 'thread': asid},
            'registers': {'x0': 0, 'x7': 7, 'cpsr': 0x3c5, 'sp': 0x3b000, 'pc': BREAKPOINT,
                          'x8_x30': list(range(8, 31)), 'g_block_hex': g_block},
            'steps': [{'pc': pc, 'thread': asid} for pc in step_pcs], 'pc_monotonic': True,
            'removed': True, 'continued': True}
    refused = {'schema': 'berry.rsp-host-session.v1', 'status': 'FAIL', 'error': 'no stop cue'}
    bad_g = g_hex(range(1, 32))
    mutations = {
        'positive': (LEGS[0], good, host, []),
        'missing userspace marker': (LEGS[0], good.replace(BOOT_DONE, b''), host, ['boot never reached']),
        'truncated stop line': (LEGS[0], good.replace(b' x30=0x000000000000001e\n', b'\n', 1), host,
                                ['stop lines are incomplete']),
        'host/kernel step disagreement': (LEGS[0], good, {**host, 'steps': [{'pc': 0x2000}] * steps}, ['disagree']),
        'host hit at wrong pc': (LEGS[0], good, {**host, 'hit': {**host['hit'], 'pc': 0x1008}}, ['hit pc']),
        'host hit thread mismatch': (LEGS[0], good, {**host, 'hit': {**host['hit'], 'thread': 8}}, ['hit thread']),
        'wire thread mismatch': (LEGS[0], good.replace(b'T05thread:7;', b'T05thread:8;'), host,
                                ['target asid']),
        'asid zero': (LEGS[0], good.replace(b'asid=0x0000000000000007', b'asid=0x0000000000000000')
                      .replace(b'T05thread:7;', b'T05thread:0;'), host, ['nonzero']),
        'wire registers disagree with kernel line': (LEGS[0], good,
                                                     {**host, 'registers': {**host['registers'], 'g_block_hex': bad_g}},
                                                     ['x0: kernel line']),
        'short g block': (LEGS[0], good,
                          {**host, 'registers': {**host['registers'], 'g_block_hex': g_block[:-2]}},
                          ['projection incomplete']),
        'guest fault': (LEGS[0], good + b'KERNEL PANIC\n', host, ['KERNEL PANIC']),
        'gift without userdebug': (LEGS[1], b'DEBUG gift refused build=user\n' + BOOT_DONE, refused, []),
        'gift without userdebug exposing stop': (LEGS[1], b'DEBUG gift refused build=user\n' + stop(b'swbreak', ATTACH) + BOOT_DONE,
                                                 refused, ['stop or ready marker']),
        'gift without build-type': (LEGS[2], b'DEBUG gift refused build=absent\n' + BOOT_DONE, refused, []),
        'production zero markers': (LEGS[3], b'BerryOS boot\n' + BOOT_DONE, refused, []),
        'production leaking ready': (LEGS[3], b'DEBUG ready\n' + BOOT_DONE, refused, ['debug lines']),
        'production answering RSP': (LEGS[3], b'$T05thread:1;#b3\n' + BOOT_DONE, refused, ['RSP frame']),
        'negative with host pass': (LEGS[1], b'DEBUG gift refused build=user\n' + BOOT_DONE,
                                    {**refused, 'status': 'PASS'}, ['must be refused']),
    }
    for name, (leg, serial, receipt, needles) in mutations.items():
        errs = judge(leg, serial, receipt, steps)
        for needle in needles:
            if not any(needle in e for e in errs):
                raise AssertionError(f'self-test {name}: expected a failure containing {needle!r}, got {errs}')
        if not needles and errs:
            raise AssertionError(f'self-test {name}: unexpected failures {errs}')
    for name, captured, want_err in (
            ('heartbeat present', b'PWRT tick n=100 util=2\n', False),
            ('heartbeat silent', b'eco: quiet\n', True),
            ('heartbeat with fault', b'SCHED picks i:KERNEL PANIC\n', True)):
        got = judge_heartbeat(captured)
        if bool(got) != want_err:
            raise AssertionError(f'self-test {name}: heartbeat judge said {got}')
    return {'schema': SCHEMA, 'status': 'PASS', 'mutations': len(mutations) + 3, 'qemu': 'NOT_RUN'}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--output', type=Path, default=ROOT / 'out/logs/rsp-target')
    ap.add_argument('--self-test', action='store_true')
    ap.add_argument('--kernel', type=Path)
    ap.add_argument('--rootfs', type=Path)
    ap.add_argument('--berry', type=Path)
    ap.add_argument('--qemu')
    ap.add_argument('--steps', type=int, default=4)
    ap.add_argument('--host-timeout-ms', type=int, default=60000)
    ap.add_argument('--refused-timeout-ms', type=int, default=30000,
                    help='stop-cue window for the refused/production legs (the serial judge '
                         'still scans the whole leg for stop markers)')
    ap.add_argument('--host-total-s', type=float, default=240.0)
    ap.add_argument('--settle-s', type=float, default=240.0)
    args = ap.parse_args()
    if args.self_test:
        print(json.dumps(self_test(), sort_keys=True))
        return 0
    if not 1 <= args.steps <= 10:
        raise SystemExit('--steps must be 1..10 (the template keeps a straight-line window)')
    kernel, rootfs, berry = find_artifacts(args)
    args.output = args.output.resolve()
    if rootfs.stat().st_size > 32 * 1024 ** 2:
        raise SystemExit('NOT_RUN: rootfs must fit one fw_cfg volume')
    args.output.mkdir(parents=True, exist_ok=True)
    receipts = []
    with tempfile.TemporaryDirectory(prefix='berry-rsp-smoke-', dir=os.environ.get('TMPDIR', '/tmp')) as td:
        tmp = Path(td)
        for leg in LEGS:
            print(f'rsp-target: boot {leg.name} (gift={leg.gift} build={leg.build or "absent"})', flush=True)
            r = run_leg(leg, args, kernel, rootfs, berry, args.output, tmp)
            receipts.append(r)
            print(json.dumps(r, sort_keys=True), flush=True)
    status = 'PASS' if all(r['status'] == 'PASS' for r in receipts) else 'FAIL'
    summary = {'schema': SCHEMA, 'status': status, 'legs': receipts,
               'kernel': str(kernel),
               'hardware_breakpoint': 'NOT_PROVEN', 'watchpoint': 'NOT_PROVEN'}
    (args.output / 'receipt.json').write_text(json.dumps(summary, sort_keys=True, indent=1) + '\n', encoding='utf-8')
    print(json.dumps({'schema': SCHEMA, 'status': status,
                      'legs': {r['leg']: r['status'] for r in receipts}}, sort_keys=True))
    return 0 if status == 'PASS' else 1


if __name__ == '__main__':
    sys.exit(main())
