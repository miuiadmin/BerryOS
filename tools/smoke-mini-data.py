#!/usr/bin/env python3
"""Use fresh firmware variables per boot and carry only the explicit data disk forward."""
import argparse
import hashlib
import os
from pathlib import Path
import runpy
import secrets
import selectors
import shutil
import subprocess
import tempfile
import time

create = runpy.run_path(str(Path(__file__).with_name('mk-mini-data.py')))['create']


def drive(path):
    return str(path.resolve()).replace(',', ',,')


def boot(args, disk, label, cases, serial='BERRYDATA1', *, slow_write=False):
    with tempfile.TemporaryDirectory() as td:
        variables = Path(td) / 'vars.fd'
        shutil.copyfile(args.vars, variables)
        # Limit only the throwaway data disk. The first write may burst;
        # the second forces a delayed completion independent of CPU speed.
        limit = ',throttling.bps-write=1024' if slow_write else ''
        cmd = ['qemu-system-x86_64', '-machine', 'pc', '-accel', 'tcg', '-m', '256',
               '-display', 'none', '-monitor', 'none', '-nic', 'none', '-no-reboot',
               '-vga', 'none', '-serial', 'stdio',
               '-drive', f'if=pflash,format=raw,readonly=on,file={drive(args.code)}',
               '-drive', f'if=pflash,format=raw,file={drive(variables)}',
               '-drive', f'if=none,id=os,format=raw,snapshot=on,file={drive(args.image)}',
               '-device', 'ide-hd,bus=ide.0,unit=0,drive=os,bootindex=0',
               '-drive', f'if=none,id=data,format=raw,file={drive(disk)}{limit}',
               '-device', f'ide-hd,bus=ide.0,unit=1,drive=data,serial={serial}']
        with (args.output / (label+'.log')).open('xb') as log, subprocess.Popen(
                cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as vm:
            try:
                with selectors.DefaultSelector() as sel:
                    sel.register(vm.stdout, selectors.EVENT_READ)

                    def expect(end, timeout=10):
                        deadline = time.monotonic()+timeout
                        got = b''
                        while not got.endswith(end):
                            if not sel.select(max(0, deadline-time.monotonic())):
                                raise TimeoutError((label, end, got[-200:]))
                            data = os.read(vm.stdout.fileno(), 8192)
                            if not data:
                                raise ValueError((label, 'stopped', got[-200:]))
                            log.write(data)
                            log.flush()
                            got += data
                        return got

                    expect(b'mini> ', 90)
                    for line, result in cases:
                        for b in (line+'\r').encode('ascii'):
                            vm.stdin.write(bytes([b]))
                            vm.stdin.flush()
                            time.sleep(.01)
                        got = expect(b'mini> ')
                        want = (line+'\n'+result+'mini> ').encode('ascii')
                        if got != want:
                            raise ValueError((label, want, got))
                    print('PASS', label, len(cases), flush=True)
            finally:
                if vm.poll() is None:
                    vm.terminate()
                    try:
                        vm.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        vm.kill()
                        vm.wait()


def window_pair(args, disk, token):
    helpers = runpy.run_path(str(Path(__file__).with_name('smoke-x86-mini.py')))
    for mode in ('write', 'read'):
        with tempfile.TemporaryDirectory() as td:
            sock = Path(td) / 'qmp'
            variables = Path(td) / 'vars.fd'
            shutil.copyfile(args.vars, variables)
            cmd = ['qemu-system-x86_64', '-machine', 'pc', '-accel', 'tcg', '-m', '256',
                   '-display', 'none', '-monitor', 'none', '-nic', 'none', '-no-reboot',
                   '-serial', 'none', '-qmp', f'unix:{sock},server=on,wait=off',
                   '-drive', f'if=pflash,format=raw,readonly=on,file={drive(args.code)}',
                   '-drive', f'if=pflash,format=raw,file={drive(variables)}',
                   '-drive', f'if=none,id=os,format=raw,snapshot=on,file={drive(args.image)}',
                   '-device', 'ide-hd,bus=ide.0,unit=0,drive=os,bootindex=0',
                   '-drive', f'if=none,id=data,format=raw,file={drive(disk)}',
                   '-device', 'ide-hd,bus=ide.0,unit=1,drive=data,serial=BERRYDATA1']
            path = args.output / ('window-'+mode+'.ppm')
            with subprocess.Popen(cmd, stdin=subprocess.DEVNULL) as vm:
                def check(lines):
                    end = time.monotonic()+60
                    while time.monotonic() < end and vm.poll() is None:
                        if sock.exists():
                            helpers['qmp'](sock, lambda ask: ask('screendump', {'filename': str(path.resolve())}))
                            if helpers['pixels'](path, lines):
                                return
                        time.sleep(.25)
                    raise ValueError('missing window data receipt: '+mode)
                try:
                    # 横幅行 = 分段着色（共享 BANNER_SEGMENTS）；终态提示符 = 实心光标格。
                    check([helpers['GOP']['BANNER_SEGMENTS'], '', 'BerryOS x86_64 | mini shell | type help',
                           [(b'mini> ', helpers['GOP']['DEFAULT_INK']), (None, helpers['GOP']['DEFAULT_INK'])]])
                    commands = ['storage']
                    if mode == 'write':
                        commands.extend(['echo '+token+' > /data/n', 'upper persistent >> /data/n'])
                    commands.append('cat /data/n')
                    helpers['send'](sock, 'clear')
                    for line in commands:
                        helpers['send'](sock, line)
                    ink = helpers['GOP']['DEFAULT_INK']
                    check(['mini> storage', '/data: persistent'] + ['mini> '+c for c in commands[1:]]
                          + [token, 'PERSISTENT', [(b'mini> ', ink), (None, ink)]])
                    print('PASS no-serial window', mode, token, flush=True)
                finally:
                    if vm.poll() is None:
                        vm.terminate()
                        try:
                            vm.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            vm.kill()
                            vm.wait()


def smoke(args):
    args.output.mkdir(parents=True, exist_ok=False)
    before = hashlib.sha256(args.image.read_bytes()).hexdigest()
    token = secrets.token_hex(6)
    with tempfile.TemporaryDirectory() as td:
        disk = Path(td) / 'data.img'
        create(disk)
        blank = disk.read_bytes()
        try:
            create(disk)
        except FileExistsError:
            pass
        else:
            raise ValueError('replaced existing data file')
        stored = ('storage', '/data: persistent\n')
        boot(args, disk, 'save', [stored, ('echo '+token+' > /data/note',''),
            ('upper test >> /data/note',''), ('cat /data/note',token+'\nTEST\n'),
            ('ls /data','note\n'), ('echo x > /etc/version','data: operation failed\n'),
            ('echo x > /data/../etc','data: operation failed\n')], slow_write=True)
        saved = disk.read_bytes()
        if saved == blank or saved[:512] != blank[:512] or saved[1536:] != blank[1536:]:
            raise ValueError('unexpected changed sectors')
        boot(args, disk, 'recover', [stored, ('cat /data/note',token+'\nTEST\n'),
            ('upper > /data/note',''), ('status','2\n'), ('cat /data/note',token+'\nTEST\n')])
        if disk.read_bytes() != saved:
            raise ValueError('failed program changed disk')
        broken = bytearray(saved)
        broken[512+40] ^= 1
        disk.write_bytes(broken)
        boot(args, disk, 'fallback', [stored, ('cat /data/note', token+'\n'), ('rm /data/note','')])
        boot(args, disk, 'removed', [stored, ('ls /data',''), ('cat /data/note','data: operation failed\n')])
        broken[1024+40] ^= 1
        disk.write_bytes(broken)
        boot(args, disk, 'both-bad', [('storage','/data: I/O error\n'),
            ('echo new > /data/note','data: operation failed\n')])
        if disk.read_bytes() != broken:
            raise ValueError('wrote after both copies failed')
        ram = [('storage','/data: RAM only\n'), ('echo hi > /data/note',''), ('cat /data/note','hi\n')]
        disk.write_bytes(blank)
        # 4 * (111 printable bytes + LF) exactly fills one 448-byte record.
        block = 'a'*111
        full = [(f'echo {block} >> /data/f', '') for _ in range(4)]
        full += [('echo x >> /data/f', 'data: operation failed\n'), ('status','125\n'),
                 ('cat /data/f', (block+'\n')*4)]
        full += [(f'echo item > /data/f{i}', '') for i in range(6)]
        full += [('echo x > /data/ninth', 'data: operation failed\n'),
                 ('echo abc > /data/note',''),('cat /data/note','abc\n'),
                 ('rm /data/f',''),('echo ok > /data/ninth',''),('cat /data/ninth','ok\n')]
        boot(args, disk, 'wrong-serial', ram + full, 'NONBERRY')
        if disk.read_bytes()!=blank:
            raise ValueError('wrote to unrelated disk')
        unknown = bytes(len(blank))
        disk.write_bytes(unknown)
        boot(args, disk, 'wrong-header', ram)
        if disk.read_bytes()!=unknown:
            raise ValueError('wrote to unsigned disk')
        disk.write_bytes(blank)
        window_pair(args, disk, token)
    if hashlib.sha256(args.image.read_bytes()).hexdigest()!=before:
        raise ValueError('boot image changed')
    print('PASS: cold boots; unchanged raw SHA256:',before,'token:',token)
    return token


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('image', type=Path)
    for key in ('code','vars','output'):
        p.add_argument('--'+key, type=Path, required=True)
    smoke(p.parse_args())
