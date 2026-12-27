#!/usr/bin/env python3
"""6.8: exercise Berry's CPL3 INT3/TF RSP server over OVMF COM1 (not QEMU's gdbstub)."""
from __future__ import annotations

import argparse
import copy
import hashlib
import json
import os
from pathlib import Path
import re
import select
import shutil
import socket
import struct
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / 'cargo-target'
TD = TARGET / 'x86-headless'
IMAGE = ROOT / 'out/products/x86-headless/berryos-x86-headless.img'
KERNEL = TD / 'x86_64-unknown-none/release/berry-x86'
TRUE = TD / 'x86_64-unknown-linux-musl/release/true'
SCHEMA = 'berry.rsp-target-x86.v1'
# (name, debug-gift, build-type). The last disk alone contains a foreign INT3.
LEGS = [('userdebug', True, 'userdebug'), ('user', True, 'user'),
        ('absent', True, None), ('no-gift', False, 'userdebug'), ('foreign-int3', False, None)]
REGS = 'rax rbx rcx rdx rsi rdi rbp rsp r8 r9 r10 r11 r12 r13 r14 r15 rip eflags cs ss'.split()
BLOCK = struct.Struct('<17Q3I')
TARGET_LINE = re.compile(rb'DEBUG target entry=0x([\da-f]+) addr=0x([\da-f]+) cr3=0x([\da-f]+) tid=0x([\da-f]+)\n')
STOP_LINE = re.compile(rb'DEBUG stop kind=(\w+) vec=(\d+) ([^\n]+)\n')
PACKET = re.compile(rb'\$([^$#]*)#([\da-fA-F]{2})')
PROMPT = b'bsh> '


def require(condition, what):
    if not condition:
        raise ValueError(what)


def packets(stream: bytes) -> list[bytes]:
    frames = PACKET.findall(stream)
    for body, checksum in frames:
        require(sum(body) & 255 == int(checksum, 16), 'bad RSP checksum')
    return [body for body, _ in frames]


def judge(name: str, serial: bytes, sent: bytes, host: dict | None, steps: int,
          foreign: int | None = None) -> None:
    require(b'X86 bsh ELF pinned\n' in serial and PROMPT in serial, 'no product shell heartbeat')
    frames = packets(serial)
    if name == 'foreign-int3':
        # With the original DPL0 gate, INT3 from CPL3 raises #GP at the
        # offending byte. The preview's default fatal policy dumps and halts.
        require(foreign and re.search(rb'EXC dump vec=13 #GP err=0x0*1a rip=0x%016x cs=0x000000000000001b' % foreign,
                                      serial.split(PROMPT, 1)[1]) and b'EXC panic\n' in serial,
                'foreign CPL3 INT3 did not take the original fatal path')
    else:
        require(b'EXC ' not in serial and b'panic' not in serial.lower(), 'unexpected exception')
    if name != 'userdebug':
        markers = re.findall(rb'DEBUG [^\n]*', serial)
        expected = [b'DEBUG gift refused build=' + name.encode()] if name in ('user', 'absent') else []
        require(markers == expected and not frames and not sent and host is None, 'negative gate leaked RSP/markers')
        return

    require(serial.count(b'DEBUG gate on build=userdebug\n') == 1 and
            serial.count(b'DEBUG target exited\n') == 1 and
            serial.index(b'DEBUG target exited\n') < serial.index(PROMPT), 'gate or post-session boot missing')
    published = TARGET_LINE.findall(serial)
    require(len(published) == 1, 'missing or duplicate target')
    entry, bp, cr3, tid = (int(v, 16) for v in published[0])
    require(cr3 != 0 and cr3 == tid << 12 and bp == entry + 6, 'task identity or instruction layout')
    require(host and host.get('schema') == 'berry.rsp-host-session.v1' and host.get('arch') == 'x86_64'
            and host.get('status') == 'PASS' and host.get('breakpoint') == bp
            and all(host.get(k) is True for k in ('removed', 'continued', 'pc_monotonic')), 'host session')
    require(host['attach']['pc'] == entry and host['attach']['reason'] == 'swbreak'
            and host['hit']['pc'] == bp and host['hit']['reason'] == 'swbreak'
            and len(host['steps']) == steps, 'attach, hit or step count')
    requests = packets(sent)
    require(requests == [b'qSupported:swbreak+', b'?', b'qXfer:features:read:target.xml:0,3ff', b'g',
                         b'Z0,%x,1' % bp, b'c', b'g'] + [b's', b'g'] * steps + [b'z0,%x,1' % bp, b'c'],
            'wrong RSP command sequence')
    require(any(b'swbreak+;hwbreak-;qXfer:features:read+' in p for p in frames)
            and any(b'<architecture>i386:x86-64</architecture>' in p for p in frames)
            and frames.count(b'OK') == 2, 'target description or Z0/z0 ACK')
    stops = STOP_LINE.findall(serial)
    replies = [p for p in frames if p.startswith(b'T')]
    blocks = [p for p in frames if len(p) == BLOCK.size * 2 and re.fullmatch(rb'[a-fA-F\d]+', p)]
    require(len(stops) == len(replies) == len(blocks) == steps + 2, 'missing or additional stop/g block')
    for i, (kind, vector, line) in enumerate(stops):
        step = i >= 2
        require((kind, vector) == ((b'step', b'1') if step else (b'swbreak', b'3')), 'exception vector')
        require(replies[i] == b'T05thread:%x;' % tid + (b'' if step else b'swbreak:;'), 'stop packet')
        regs = dict(zip(REGS, BLOCK.unpack(bytes.fromhex(blocks[i].decode()))))
        dump = {k.decode(): int(v, 16) for k, v in re.findall(rb'(\w+)=0x([a-f\d]+)', line)}
        require(regs == dump and regs['cs'] == 0x1b and regs['ss'] == 0x23, 'g/dump or CPL mismatch')
        expected = entry if i == 0 else bp + 3 * (i - 1)  # inc rax is three bytes
        require(regs['rip'] == expected and regs['rax'] == (0 if i == 0 else 0x12345678 + i - 1)
                and regs['rsp'] == entry + 3 * 4096 and regs['eflags'] & 0x100 == 0, 'live RIP/RAX/RSP/TF')
        point = host['steps'][i - 2] if step else host['hit' if i else 'attach']
        require(point['pc'] == expected and point['thread'] == tid, 'host identity/PC')
        if not step:
            require(point['sp'] == regs['rsp'], 'host stack pointer')
        if i:
            register_receipt = point if step else host['registers']
            require(register_receipt['g_block_hex'].encode() == blocks[i], 'host g block')
            if not step:
                require(all(register_receipt[k] == v for k, v in regs.items()), 'host register decode')


def self_test() -> None:
    """Synthetic transcripts exercise the judge only, not the guest."""
    def frame(body):
        return b'$%s#%02x' % (body, sum(body) & 255)

    boot = b'X86 bsh ELF pinned\n'
    stack = 0x4000
    host = dict(schema='berry.rsp-host-session.v1', status='PASS', arch='x86_64', breakpoint=0x1006,
                removed=True, continued=True, pc_monotonic=True,
                attach=dict(pc=0x1000, sp=stack, thread=2, reason='swbreak'),
                hit=dict(pc=0x1006, sp=stack, thread=2, reason='swbreak'), steps=[])
    serial = boot + b'DEBUG gate on build=userdebug\nDEBUG target entry=0x1000 addr=0x1006 cr3=0x2000 tid=0x2\n'
    serial += frame(b'PacketSize=400;swbreak+;hwbreak-;qXfer:features:read+')
    serial += frame(b'l<target><architecture>i386:x86-64</architecture></target>')
    for i, pc in enumerate((0x1000, 0x1006, 0x1009)):
        regs = dict.fromkeys(REGS, 0)
        regs.update(rax=(0, 0x12345678, 0x12345679)[i], rip=pc, rsp=stack, cs=27, ss=35, eflags=2)
        block = BLOCK.pack(*regs.values()).hex()
        serial += b'DEBUG stop kind=' + (b'step vec=1 ' if i == 2 else b'swbreak vec=3 ')
        serial += ' '.join(f'{k}=0x{v:x}' for k, v in regs.items()).encode() + b'\n'
        serial += frame(b'T05thread:2;' + (b'' if i == 2 else b'swbreak:;')) + frame(block.encode())
        if i == 0:
            serial += frame(b'OK')
        elif i == 1:
            host['registers'] = dict(regs, g_block_hex=block)
        else:
            host['steps'].append(dict(pc=pc, thread=2, g_block_hex=block))
    serial += frame(b'OK') + b'DEBUG target exited\n' + PROMPT
    sent = b''.join(map(frame, (b'qSupported:swbreak+', b'?', b'qXfer:features:read:target.xml:0,3ff', b'g',
                                b'Z0,1006,1', b'c', b'g', b's', b'g', b'z0,1006,1', b'c')))
    judge('userdebug', serial, sent, host, 1)
    for name in ('user', 'absent'):
        judge(name, boot + b'DEBUG gift refused build=' + name.encode() + b'\n' + PROMPT, b'', None, 1)
    judge('no-gift', boot + PROMPT, b'', None, 1)
    fatal = boot + PROMPT + b'true\nEXC dump vec=13 #GP err=0x1a rip=0x0000000000800000 cs=0x000000000000001b\nEXC panic\n'
    judge('foreign-int3', fatal, b'', None, 1, 0x800000)
    bad_host = copy.deepcopy(host)
    bad_host['steps'][0]['thread'] = 1
    negatives = [
        ('userdebug', serial.replace(a, b), sent, host, 1)
        for a, b in [(b'cr3=0x2000', b'cr3=0x3000'), (b'vec=1', b'vec=3'),
                     (b'rax=0x12345679', b'rax=0x12345678'), (b'$OK#9a', b'$OK#00'),
                     (b'DEBUG target exited', b'early exit'), (PROMPT, b'')]
    ] + [
        ('userdebug', serial, sent, bad_host, 1),
        ('userdebug', serial, sent, dict(host, arch='aarch64'), 1),
        ('userdebug', serial, sent.replace(frame(b'Z0,1006,1'), frame(b'Z0,1006,4')), host, 1),
        ('user', boot + PROMPT, b'', None, 1),
        ('absent', boot + b'DEBUG gift refused build=user\n' + PROMPT, b'', None, 1),
        ('no-gift', boot + b'DEBUG stop\n' + PROMPT, b'', None, 1),
        ('no-gift', boot + frame(b'OK') + PROMPT, b'', None, 1),
        ('foreign-int3', fatal, b'', None, 1, 0x800001),
    ]
    for index, test in enumerate(negatives):
        try:
            judge(*test)
        except ValueError:
            continue
        raise AssertionError(f'accepted mutation {index}')
    print(json.dumps(dict(schema=SCHEMA, status='PASS', rejected=len(negatives), ovmf='NOT_RUN')))


def non_target(image: Path, child: Path, dst: Path) -> int:
    """Set INT3 at bin/true's entry on a temporary disk copy, never in the kernel or product."""
    disk, elf = bytearray(image.read_bytes()), child.read_bytes()
    require(disk.count(elf) == 1 and elf[:6] == b'\x7fELF\x02\x01', 'non-target ELF identity')
    entry, phoff = struct.unpack_from('<QQ', elf, 24)
    size, count = struct.unpack_from('<HH', elf, 54)
    for i in range(count):
        ty, flags, off, va, _, filesz = struct.unpack_from('<IIQQQQ', elf, phoff + size * i)
        if ty == 1 and flags & 1 and va <= entry < va + filesz:
            pos = disk.index(elf) + off + entry - va
            require(disk[pos] != 0xcc, 'non-target already has INT3')
            disk[pos] = 0xcc
            dst.write_bytes(disk)
            return entry
    raise ValueError('non-target entry not in executable LOAD')


def firmware(env: str, *names: str) -> Path:
    value = os.environ.get(env) or os.environ.get(env + '_X86')
    for path in ([value] if value else names):
        if Path(path).is_file():
            return Path(path).resolve()
    raise FileNotFoundError(f'NOT_RUN: set {env}')


def stop(proc):
    if proc is not None and proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def run_leg(leg, berry, args, code, variables, td):
    name, gift, build = leg
    out = args.output
    scratch = td / 'vars.fd'
    shutil.copyfile(variables, scratch)
    image, foreign = IMAGE, None
    if name == 'foreign-int3':
        image = td / 'foreign.img'
        foreign = non_target(IMAGE, TRUE, image)
    cmd = ['qemu-system-x86_64', '-machine', 'q35', '-accel', 'tcg', '-smp', '1', '-m', '256',
           '-display', 'none', '-monitor', 'none', '-vga', 'none', '-nic', 'none', '-no-reboot',
           '-serial', 'stdio', '-drive', f'if=pflash,format=raw,readonly=on,file={code}',
           '-drive', f'if=pflash,format=raw,file={scratch}',
           '-drive', f'if=none,id=os,format=raw,snapshot=on,file={image}',
           '-device', 'qemu-xhci', '-device', 'usb-storage,drive=os,bootindex=0']
    if gift:
        (td / 'gift').write_bytes(b'1')
        cmd += ['-fw_cfg', f'name=opt/berry/debug-gift,file={td / "gift"}']
    if build:
        cmd += ['-fw_cfg', f'name=opt/berry/build-type,string={build}']
    serial, sent = bytearray(), bytearray()
    host = peer = client = None
    path = td / 'serial.sock'
    host_path = out / f'{name}.host.json'
    with socket.socket(socket.AF_UNIX) as listener, (out / f'{name}.stderr').open('wb') as stderr:
        listener.bind(str(path))
        listener.listen(1)
        listener.settimeout(5)
        vm = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr, bufsize=0)
        try:
            deadline = time.monotonic() + args.timeout
            issued = False
            # Byte-transparent relay: retain both directions even after the CLI
            # closes, and get the breakpoint from the actual boot announcement.
            while time.monotonic() < deadline and vm.poll() is None:
                readers = [vm.stdout] + ([peer] if peer else [])
                ready, _, _ = select.select(readers, [], [], 0.2)
                if peer and peer in ready:
                    data = peer.recv(4096)
                    if data:
                        sent.extend(data)
                        vm.stdin.write(data)
                    else:
                        peer.close()
                        peer = None
                if vm.stdout not in ready:
                    continue
                data = vm.stdout.read(4096)
                if not data:
                    break
                serial.extend(data)
                require(len(serial) < 1 << 20, 'oversize serial log')
                if name == 'userdebug' and client is None and (line := TARGET_LINE.search(serial)):
                    bp = int(line[2], 16)
                    with host_path.open('wb') as output:
                        client = subprocess.Popen([str(berry), 'rsp', '--unix', str(path), '--breakpoint', hex(bp),
                                                   '--steps', str(args.steps), '--timeout-ms', '10000', '--json'],
                                                  stdout=output, stderr=stderr)
                    peer, _ = listener.accept()
                    peer.settimeout(5)
                    data = bytes(serial[line.start():])
                if peer:
                    try:
                        peer.sendall(data)
                    except BrokenPipeError:
                        peer.close()
                        peer = None
                if b'EXC panic' in serial:
                    break
                if PROMPT in serial:
                    if foreign is None:
                        break
                    if not issued:
                        vm.stdin.write(b'true\n')
                        issued = True
            if client is not None:
                require(client.wait(timeout=12) == 0, 'berry rsp failed')
                host = json.loads(host_path.read_text())
        finally:
            if peer:
                peer.close()
            stop(client)
            stop(vm)
            path.unlink(missing_ok=True)
            (out / f'{name}.serial.log').write_bytes(serial)
            (out / f'{name}.requests.log').write_bytes(sent)
    log = bytes(serial).replace(b'\r', b'')
    judge(name, log, bytes(sent), host, args.steps, foreign)
    return dict(leg=name, status='PASS', gift=gift, build_type=build, stops=len(STOP_LINE.findall(log)),
                foreign_int3=foreign, serial_sha256=hashlib.sha256(serial).hexdigest())


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--self-test', action='store_true')
    ap.add_argument('--output', type=Path, default=ROOT / 'out/logs/rsp-target-x86')
    ap.add_argument('--steps', type=int, default=4, choices=range(1, 33))
    ap.add_argument('--timeout', type=int, default=120)
    ap.add_argument('--no-build', action='store_true', help='reuse a just-built product and host berry')
    args = ap.parse_args()
    if args.self_test:
        self_test()
        return 0
    require(shutil.disk_usage('/').free > 25 << 30, 'NOT_RUN: less than 25 GiB free')
    code = firmware('OVMF_CODE', '/opt/homebrew/share/qemu/edk2-x86_64-code.fd', '/usr/share/OVMF/OVMF_CODE.fd')
    variables = firmware('OVMF_VARS', '/opt/homebrew/share/qemu/edk2-i386-vars.fd', '/usr/share/OVMF/OVMF_VARS.fd')
    args.output.mkdir(parents=True, exist_ok=True)
    triple = subprocess.check_output(['rustc', '--print', 'host-tuple'], text=True, cwd=ROOT).strip()
    if not args.no_build:
        env = dict(os.environ, CARGO_TARGET_DIR=str(TARGET), CARGO_NET_OFFLINE='true', PYTHONDONTWRITEBYTECODE='1')
        with (args.output / 'build.log').open('wb') as log:
            for command in (['just', 'image-product', 'x86-headless'], ['cargo', 'build', '--locked', '--offline',
                            '--target', triple, '--manifest-path', 'tools/berry/Cargo.toml', '--bin', 'berry']):
                subprocess.run(command, cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    kernel = KERNEL.read_bytes()
    require(0 < len(kernel) <= 4 << 20 and IMAGE.read_bytes().count(kernel) == 1, 'kernel size or disk identity')
    summary = dict(schema=SCHEMA, arch='x86_64', evidence='OVMF/TCG', status='FAIL', legs=[],
                   kernel_bytes=len(kernel), kernel_sha256=hashlib.sha256(kernel).hexdigest(),
                   hardware_breakpoints='NOT_PROVEN', watchpoints='NOT_PROVEN', real_hardware='NOT_PROVEN')
    try:
        with tempfile.TemporaryDirectory(prefix='rsp-', dir=ROOT / 'out') as td:
            for leg in LEGS:
                result = run_leg(leg, TARGET / triple / 'debug/berry', args, code, variables, Path(td))
                summary['legs'].append(result)
                print(json.dumps(result), flush=True)
        summary['status'] = 'PASS'
    finally:
        (args.output / 'receipt.json').write_text(json.dumps(summary, indent=2) + '\n')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
