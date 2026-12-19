#!/usr/bin/env python3
"""Cold boot one mini-shell image twice: SATA/GOP with no COM1, then USB/serial."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import runpy
import secrets
import shutil
import subprocess
import tempfile
import time

from image_arch import efi_machine, elf_machine
from imgledger import fat_files
from mkapp import _cpio_entries_typed

ROOT = Path(__file__).resolve().parents[1]
GOP = runpy.run_path(str(ROOT / 'tools/smoke-berrydump-x86.py'))
qmp = GOP['qmp_session']


def check_disk(image, record=None):
    # Separate from the product verifier, which must still require /bin/bsh.
    path = '/EFI/BOOT/BOOTX64.EFI'
    parts = fat_files(image, (path, '/KERNEL.ELF', '/ROOTFS.CPI'))
    efi_machine(parts[path], 0x8664, path)
    elf_machine(parts['/KERNEL.ELF'], 62, 'kernel')
    entries = _cpio_entries_typed(parts['/ROOTFS.CPI'])
    if record is not None:
        commit = record['commit']
        if not re.fullmatch(r'[0-9a-f]{40}', commit):
            raise ValueError('malformed build commit')
        expected = {
            b'.berryver': f"{commit[:12]}|level 1|v{record['version']}".encode('ascii'),
            b'etc/version': (record['version'] + '\n').encode('ascii'),
        }
        for name, body in expected.items():
            values = [(mode, data) for path, mode, data in entries if path == name]
            if len(values) != 1 or values[0][0] & 0o170000 != 0o100000 or values[0][1] != body:
                raise ValueError(f'{name!r}: version differs from the release record')
    for name in (b'bin/mini', b'bin/echo', b'bin/upper'):
        programs = [(mode,data) for path, mode, data in entries if path == name]
        if len(programs) != 1 or programs[0][0] & 0o170000 != 0o100000 or not programs[0][0] & 0o111:
            raise ValueError(f'expected one executable {name!r}')
        elf_machine(programs[0][1], 62, name.decode())


def large_rows(segments, font):
    # Decode the checked-in coverage independently of the guest blitter.
    root = ROOT / 'user/berry-confont/src'
    wide = (root / 'wide28.bin').read_bytes()
    narrow = (root / 'narrow16x32.bin').read_bytes()
    widths = {cp: i for i, cp in enumerate(font['cjk'])}
    indices = {cp: i for i, cp in enumerate([*range(32, 127), *font['latin']])}
    rows = [bytearray() for _ in range(32)]
    for text, ink in segments:
        rgb = ink.to_bytes(3, 'big')
        if text is None:
            for row in rows:
                row.extend(rgb * 16)
            continue
        palette = [bytes(round(c * a / 15) for c in rgb) for a in range(16)]
        for cp in map(ord, text.decode()):
            if cp in widths:
                start = widths[cp] * 98
                bits = f"{int.from_bytes(wide[start:start + 98], 'big'):0784b}"
                for y, row in enumerate(rows):
                    line = bits[(y - 2)*28:(y - 1)*28] if 2 <= y < 30 else ''
                    row.extend(b''.join(rgb if b == '1' else bytes(3) for b in line.center(32)))
            else:
                start = indices[cp] * 256
                for y, row in enumerate(rows):
                    for pair in narrow[start + y*8:start + y*8 + 8]:
                        row.extend(palette[pair >> 4] + palette[pair & 15])
    return rows


def pixels(path, lines, large=False):
    # Check every pixel of the expected text rows, including inter-glyph spacing.
    # 统一控制台字体面（wip/x86-shell-font）：字源 = berry-confont；横幅行 =
    # 分段着色（GOP['BANNER_SEGMENTS']）；终态提示符行可带实心光标格段
    # （(None, ink)）。
    raw = path if isinstance(path, bytes) else path.read_bytes()
    magic, size, limit, data = raw.split(b'\n', 3)
    width, height = map(int, size.split())
    if magic != b'P6' or limit != b'255' or len(data) != width * height * 3:
        raise ValueError('bad QMP screenshot')
    font = GOP['load_confont']()
    ink = GOP['DEFAULT_INK']
    row_bytes = width * 3
    for i, line in enumerate(lines):
        if isinstance(line, list):
            segments = line
        else:
            text = line if isinstance(line, bytes) else line.encode('ascii')
            segments = [(text, ink)]
        render = large_rows if large else GOP['render_line_rows']
        for y, row in enumerate(render(segments, font)):
            start = ((32 if large else 16) * i + y) * row_bytes
            want = row.ljust(row_bytes, b'\0') if len(row) < row_bytes else row
            if data[start:start + row_bytes] != want:
                return False
    return True


def send(sock, text):
    def keys(request):
        for c in [*text, '\n']:
            name = {' ': 'spc', '\n': 'ret', '/': 'slash', '\b': 'backspace', '-': 'minus', '>': 'dot'}.get(c, c)
            if c in ('>', '\x03'):
                modifier, key = ('shift', 'dot') if c == '>' else ('ctrl', 'c')
                events = [(modifier, True), (key, True), (key, False), (modifier, False)]
            else:
                events = [(name, True), (name, False)]
            request('input-send-event', {'events': [
                {'type': 'key', 'data': {'down': down, 'key': {'type': 'qcode', 'data': key}}}
                for key, down in events]})
            time.sleep(.035)
    qmp(sock, keys)


def boot(args, window, damaged=False, container=None):
    with tempfile.TemporaryDirectory(prefix='mini-', dir='/tmp') as td:
        tmp = Path(td)
        sock = tmp / 'qmp'
        nvram = tmp / 'vars.fd'
        shutil.copyfile(args.vars, nvram)
        image = args.image
        fmt = 'raw'
        if container:
            fmt = container
            image = tmp / ('guest.' + fmt)
            subprocess.run(['qemu-img', 'convert', '-f', 'raw', '-O', fmt, args.image, image], check=True)
            subprocess.run(['qemu-img', 'check', '-q', image], check=True)
            subprocess.run(['qemu-img', 'compare', '-f', 'raw', '-F', fmt, args.image, image], check=True)
        log = args.output / ('window.log' if window else 'serial.log')
        if damaged:
            # Alter only the archived executable, not the kernel's reference.
            # Our deterministic GPT writer lays the archive in consecutive clusters.
            raw = args.image.read_bytes()
            archive = fat_files(args.image, ('/ROOTFS.CPI',))['/ROOTFS.CPI']
            upper, = [d for n, _, d in _cpio_entries_typed(archive) if n == b'bin/upper']
            if raw.count(archive) != 1 or archive.count(upper) != 1:
                raise ValueError('no unique contiguous program')
            at = raw.index(archive) + archive.index(upper) + len(upper) - 1
            image = tmp / 'changed.img'
            image.write_bytes(raw[:at] + bytes([raw[at] ^ 1]) + raw[at+1:])
            check_disk(image)  # PE/ELF machine types alone must not suffice.
            log = args.output / 'changed.log'
        cmd = ['qemu-system-x86_64', '-machine', 'q35', '-accel', 'tcg', '-m', '256',
               '-display', 'none', '-monitor', 'none', '-nic', 'none', '-no-reboot',
               '-drive', f'if=pflash,format=raw,readonly=on,file={str(args.code.resolve()).replace(",", ",,")}',
               '-drive', f'if=pflash,format=raw,file={nvram}',
               '-drive', f'if=none,format={fmt},snapshot=on,id=os,file={str(image.resolve()).replace(",", ",,")}']
        if window:
            cmd += ['-serial', 'none', '-device', 'ide-hd,drive=os,bus=ide.0,bootindex=0',
                    '-qmp', f'unix:{sock},server=on,wait=off']
        else:
            cmd += ['-vga', 'none', '-serial', 'stdio', '-device', 'qemu-xhci',
                    '-device', 'usb-storage,drive=os,bootindex=0']
        token = secrets.token_hex(5)
        version = (ROOT / 'user/berry-libc/uname-release.txt').read_text().strip()
        with log.open('xb') as out, subprocess.Popen(cmd, stdout=out, stderr=subprocess.STDOUT,
                stdin=subprocess.DEVNULL if window else subprocess.PIPE) as vm:
            def wait_for(predicate, what, seconds=15):
                end = time.monotonic() + seconds
                while time.monotonic() < end:
                    if vm.poll() is not None:
                        raise RuntimeError(f'guest stopped: {log}')
                    if predicate():
                        return
                    time.sleep(.2)
                raise TimeoutError(f'{what}: {log}')

            def screen(name, lines):
                if not sock.exists():
                    return False
                # Transient edit checks must not change the release evidence schema.
                path = (tmp if name == 'edit.ppm' else args.output) / name
                qmp(sock, lambda request: request('screendump', {'filename': str(path.resolve())}))
                return pixels(path, lines, args.large)

            try:
                if window:
                    ink = GOP['DEFAULT_INK']
                    boot_lines = [GOP['BANNER_SEGMENTS'], '', 'BerryOS x86_64 | mini shell | type help',
                                  [(b'mini> ', ink), (None, ink)]]
                    wait_for(lambda: screen('boot.ppm', boot_lines), 'window boot', 90)
                    # Correct xuname and upper brryos using physical edit keys.
                    send(sock, 'clear')
                    send(sock, [*'xuname', 'home', 'delete', 'right', 'end'])
                    send(sock, [*'upper brry', 'left', 'left', 'left', 'e', 'end', 'o', 's'])
                    # Cancel from Home; pwd must run at a fresh prompt with Ctrl released.
                    send(sock, [*'echo stale', 'home', '\x03', *'pwd'])
                    edited = ['mini> uname', 'BerryOS x86_64', 'mini> upper berryos', 'BERRYOS',
                              'mini> echo stale^C', 'mini> pwd', '/',
                              [(b'mini> ', ink), (None, ink)]]
                    wait_for(lambda: screen('edit.ppm', edited), 'inline edit and cursor restore')
                    send(sock, 'clear')
                    send(sock, 'uname')
                    send(sock, 'ls')
                    send(sock, 'cat /etc/version')
                    send(sock, 'echo ' + token + 'x\b')
                    send(sock, 'upper hello-' + token)
                    send(sock, 'status')
                    lines = ['mini> uname', 'BerryOS x86_64', 'mini> ls', '/.berryver', '/bin/echo', '/bin/mini', '/bin/upper',
                             '/etc/issue', '/etc/version', 'mini> cat /etc/version', version,
                             'mini> echo ' + token, token, 'mini> upper hello-' + token,
                             'HELLO-' + token.upper(), 'mini> status', '0',
                             [(b'mini> ', ink), (None, ink)]]
                    wait_for(lambda: screen('shell.ppm', lines), 'keyboard pixel comparison')
                    if args.storage:
                        commands = ['storage', 'echo '+token+' > /data/n', 'upper test >> /data/n', 'cat /data/n']
                        for cmdline in commands:
                            send(sock, cmdline)
                        lines = lines[:-1] + ['mini> storage', '/data: RAM only'] + [
                            'mini> '+c for c in commands[1:]] + [token, 'TEST',
                            [(b'mini> ', ink), (None, ink)]]
                        wait_for(lambda: screen('data.ppm', lines), 'RAM redirect pixel check')
                    # Fill the entire screen with short ls calls, then require
                    # a fresh challenge on the last rows without clearing it.
                    rows = int((args.output / 'shell.ppm').read_bytes().split(b'\n', 2)[1].split()[1]) // (32 if args.large else 16)
                    history = lines[:-1]
                    for _ in range(rows // 7 + 2):
                        send(sock, 'ls')
                        history.extend(lines[2:9])
                    tail = secrets.token_hex(4)
                    send(sock, 'echo ' + tail)
                    history.extend(['mini> echo ' + tail, tail, [(b'mini> ', ink), (None, ink)]])
                    wait_for(lambda: screen('scroll.ppm', history[-rows:]), 'scroll and new prompt', 30)
                    print('PASS SATA/GOP/PS2, serial disabled, pixel-verified token:', token)
                else:
                    wait_for(lambda: log.read_bytes().endswith(b'mini> '), 'serial boot', 90)
                    if b'X86 EFI user pages RX+RW-NX ok' not in log.read_bytes():
                        raise ValueError('missing page receipt')
                    cases = [('cat /etc/issue', 'Read-only initramfs. Use help or ls.'),
                                            ('cat /bin/mini', 'cat: not a text file'),
                                            ('cat /missing', 'cat: no such file'),
                                            ('x'*129, 'line too long'), ('upper', 'usage: upper TEXT'), ('status','2'),
                                            ('/bin/upper abc'+token, 'ABC'+token.upper()), ('status','0'),
                                            ('/bin/echo '+token, token), ('pwd','/')]
                    if damaged:
                        cases = [('upper ' + token, 'program missing or invalid'), ('status','127'),
                                 ('echo '+token,token), ('status','0')]
                    else:
                        # Full 128-byte line, alternating children and exit codes.
                        cases += [('echo ' + 'a'*123, 'a'*123)]
                        for _ in range(8):
                            value = secrets.token_hex(4)
                            cases.extend([('upper '+value,value.upper()), ('echo '+value,value)])
                    for command, result in cases:
                        start = log.stat().st_size
                        for b in (command+'\r').encode('ascii'):
                            vm.stdin.write(bytes([b]))
                            vm.stdin.flush()
                            time.sleep(.01)
                        expected = b'\n' + result.encode('ascii') + b'\nmini> '
                        wait_for(lambda: log.read_bytes()[start:].endswith(expected), command)
                    vm.stdin.write(b'exit\r')
                    vm.stdin.flush()
                    wait_for(lambda: b'X86 EFI mini shell exited' in log.read_bytes(), 'exit')
                    print('PASS USB/serial, no VGA, modified archive:' , damaged, 'token:', token)
                return {'format': fmt, 'transport': 'sata' if window else 'usb',
                        'input': 'ps2' if window else 'serial', 'token': token,
                        'modified_copy': damaged}
            finally:
                if vm.poll() is None:
                    vm.terminate()
                    try:
                        vm.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        vm.kill()
                        vm.wait()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('image', type=Path)
    parser.add_argument('--large', action='store_true', help='verify native 16x32 / 32x32 cells')
    parser.add_argument('--storage', action='store_true', help='also verify RAM and persistent data, using fresh disks')
    parser.add_argument('--containers', action='store_true', help='also boot temporary VMDK and VDI copies under QEMU')
    for key in ('code', 'vars', 'output'):
        parser.add_argument('--' + key, required=True, type=Path)
    parser.add_argument('--release-record', type=Path,
                        help='require clean on-disk version and commit from image-build-record.py')
    args = parser.parse_args()
    record = json.loads(args.release_record.read_text()) if args.release_record else None
    digest = hashlib.sha256(args.image.read_bytes()).hexdigest()
    check_disk(args.image, record)
    args.output.mkdir(parents=True, exist_ok=False)
    root = args.output
    results = []
    for mode, damaged in ((True, False), (False, False), (False, True)):
        results.append(boot(args, mode, damaged))
        if hashlib.sha256(args.image.read_bytes()).hexdigest() != digest:
            raise ValueError('disk modified')
    if args.containers:
        for kind in ('vmdk', 'vdi'):
            args.output = root / kind
            args.output.mkdir()
            print('QEMU with', kind)
            results.append(boot(args, True, container=kind))
        if hashlib.sha256(args.image.read_bytes()).hexdigest() != digest:
            raise ValueError('disk modified')
    storage_token = None
    if args.storage:
        from types import SimpleNamespace
        test = runpy.run_path(str(Path(__file__).with_name('smoke-mini-data.py')))['smoke']
        storage_token = test(SimpleNamespace(image=args.image, code=args.code, vars=args.vars, output=root / 'data'))
    receipt = {'schema': 2 if args.storage else 1, 'storage_token': storage_token, 'arch': 'x86_64', 'variant': 'mini-shell-preview',
               'image_sha256': digest, 'build': record, 'qemu_boots': results,
               'evidence': {str(p.relative_to(root)): hashlib.sha256(p.read_bytes()).hexdigest()
                            for p in sorted(root.rglob('*')) if p.is_file()}}
    (root / 'x86-shell-receipt.json').write_text(json.dumps(receipt, indent=2, sort_keys=True) + '\n')
    print('unchanged raw SHA256:', digest)
