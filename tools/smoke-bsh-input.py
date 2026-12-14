"""Independent COM1 challenge/response gate for the input-enabled original bsh."""
import json
import os
import re
import runpy
import secrets
import select
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path


start = runpy.run_path(str(Path(__file__).with_name('smoke-bsh-start.py')))
digest, drive, read_record = (start[k] for k in ('digest', 'drive', 'read_record'))
SCHEMA = 'berry.bsh-input.v1'
LOG, RECORD = 'bsh-input.log', 'bsh-input.json'
SYMBOLS = ('_start', 'bsh::interactive', 'bsh::missing_stdin', 'bsh::run_line',
           '__berry_x86_object_wait_one', '__berry_x86_process_exit')
READY = b'\n'.join((*start['PREFIX'], *start['SUCCESS'][:2], b'bsh> '))
TAIL = (b'exit 7\nX86 bsh output EOF\nX86 bsh CRT argv + TLS ok, user mappings revoked\n'
        b'X86 bsh exit=7\nX86 bsh interactive ok\n')


def check_symbols(symbols):
    if (not isinstance(symbols, dict) or set(symbols) != set(SYMBOLS)
            or any(type(pc) is not int or not 0x200000 <= pc < 0x800000 for pc in symbols.values())
            or len(set(symbols.values())) != len(SYMBOLS)):
        raise ValueError('invalid or aliased input symbols')


def load_symbols(link_map):
    rows = [r.split() for r in link_map.read_text().splitlines() if r.strip()]
    symbols = {}
    for name in SYMBOLS:
        row, = [r for r in rows if r[-1] == name]
        symbols[name] = int(row[0], 16)
    check_symbols(symbols)
    return symbols


def check_path(symbols, pcs):
    check_symbols(symbols)
    entry, interactive, _, line, wait, leave = (symbols[k] for k in SYMBOLS)
    # UART scheduling can add waits within a line, but not before interactive
    # or after dispatching exit. No missing_stdin or untracked PC is allowed.
    if (not isinstance(pcs, list) or any(type(pc) is not int for pc in pcs)
            or pcs[:2] != [entry, interactive] or pcs[-2:] != [line, leave]
            or any(i == 0 or pcs[i-1] != wait for i, pc in enumerate(pcs) if pc == line)
            or [pc for pc in pcs if pc != wait] != [entry, interactive, line, line, line, leave]):
        raise ValueError('wrong input execution path')
    return {'pcs': len(pcs), 'run_line': pcs.count(line), 'wait': pcs.count(wait)}


def dialogue(tokens):
    expected = READY
    for token in tokens:
        value = token.encode('ascii')
        expected += b'echo ' + value + b'\n' + value + b'\nbsh> '
    return expected


def body(data):
    data = data.replace(b'\r\n', b'\n')
    prefix, mark, rest = data.partition(start['PREFIX'][0])
    if any(word in prefix for word in (b'X86 bsh ', b'bsh> ', b'bsh: ', b'panic')):
        raise ValueError('unexpected pre-boot output')
    if mark and prefix and not prefix.endswith(b'\n'):
        raise ValueError('bad EFI boundary')
    return mark + rest


def verify(directory, commit, pin):
    if (not re.fullmatch('[0-9a-f]{40}', commit) or directory.is_symlink()
            or {p.name for p in directory.iterdir()} != {LOG, RECORD}):
        raise ValueError('bad commit or input record set')
    log, raw = read_record(directory / LOG), read_record(directory / RECORD)
    r = json.loads(raw, object_pairs_hook=start['unique'])
    hashes = ('run', 'elf', 'kernel', 'efi', 'disk')
    fields = {'schema', 'commit', 'log', 'tokens', 'symbols', 'executed', *hashes}
    if (not isinstance(r, dict) or set(r) != fields or r['schema'] != SCHEMA
            or r['commit'] != commit or r['log'] != digest(log)
            or any(not isinstance(r[k], str) or not re.fullmatch('[0-9a-f]{64}', r[k]) for k in hashes)):
        raise ValueError('invalid input record')
    tokens = r['tokens']
    if (not isinstance(tokens, list) or len(tokens) != 2 or tokens[0] == tokens[1]
            or any(not isinstance(t, str) or not re.fullmatch('[0-9a-f]{8}', t) for t in tokens)
            or body(log) != dialogue(tokens) + TAIL):
        raise ValueError('invalid input transcript')
    counts = check_path(r['symbols'], r['executed'])
    fingerprint = digest(json.dumps({LOG: digest(log), RECORD: digest(raw)}, sort_keys=True,
                                    separators=(',', ':')).encode())
    if pin is not None and pin != fingerprint:
        raise ValueError('external input receipt digest mismatch')
    return {'schema': SCHEMA, 'commit': commit, 'sha256': fingerprint, 'elf': r['elf'], **counts}


def require_halt(qmp):
    # Do not race the guest by sending a line as soon as it flushes the prompt.
    # Observe a sleeping CPU externally; never inject data through the monitor.
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(5)
        conn.connect(str(qmp))
        with conn.makefile('rwb') as wire:
            if 'QMP' not in json.loads(wire.readline()):
                raise ValueError('missing QMP greeting')

            def request(command, **args):
                wire.write(json.dumps({'execute': command, 'arguments': args, 'id': 1}).encode() + b'\n')
                wire.flush()
                while True:
                    response = json.loads(wire.readline())
                    if response.get('id') == 1:
                        if 'return' not in response:
                            raise RuntimeError('QMP observation failed')
                        return response['return']

            request('qmp_capabilities')
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                state = request('human-monitor-command', **{'command-line': 'info registers'})
                if 'HLT=1' in state and 'CPL=0' in state:
                    return
                time.sleep(0.05)
            raise RuntimeError('guest did not sleep in kernel wait')


def interact(vm, out, qmp):
    deadline = time.monotonic() + 150
    data, expected, tokens = b'', READY, []
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([vm.stdout], [], [], remaining)[0]:
            raise RuntimeError('input receipt timeout')
        chunk = os.read(vm.stdout.fileno(), 8192)
        out.write(chunk)
        data += chunk
        if not chunk or len(data) > 262144:
            raise RuntimeError('truncated or oversized input receipt')
        seen = body(data)
        if not expected.startswith(seen.removesuffix(b'\r')):
            raise RuntimeError('unexpected COM1 output')
        if seen != expected:
            continue
        if expected.endswith(TAIL):
            if select.select([vm.stdout], [], [], 0.25)[0] or vm.poll() is not None:
                raise RuntimeError('unstable terminal receipt')
            return tokens
        require_halt(qmp)
        # Generate only after the complete prompt, including the previous
        # editor echo AND result. Each line fits a 16-byte UART FIFO.
        if len(tokens) < 2:
            token = secrets.token_hex(4)
            if token in tokens:
                raise RuntimeError('duplicate challenge')
            tokens.append(token)
            command = b'echo ' + token.encode() + b'\n'
            expected = dialogue(tokens)
        else:
            command = b'exit 7\n'
            expected += TAIL
        vm.stdin.write(command)
        vm.stdin.flush()


def boot(work, code, variables, disk, log, symbols):
    var, trace = work / 'vars.fd', work / 'exec.log'
    shutil.copyfile(variables, var)
    ranges = ','.join(f'{va:#x}..{va:#x}' for va in symbols.values())
    qmp = work / 'qmp.sock'
    cmd = ['qemu-system-x86_64', '-qmp', f'unix:{qmp},server=on,wait=off', '-machine', 'q35', '-accel', 'tcg', '-m', '256',
           '-display', 'none', '-vga', 'none', '-monitor', 'none', '-serial', 'stdio',
           '-nic', 'none', '-no-reboot',
           '-drive', f'if=pflash,format=raw,readonly=on,file={drive(code)}',
           '-drive', f'if=pflash,format=raw,file={drive(var)}',
           '-drive', f'if=none,id=os,format=raw,snapshot=on,file={drive(disk)}',
           '-device', 'qemu-xhci', '-device', 'usb-storage,drive=os,bootindex=0',
           '-d', 'exec,nochain', '-dfilter', ranges, '-D', str(trace)]
    with log.open('xb') as out, subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as vm:
        try:
            tokens = interact(vm, out, qmp)
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    pcs = [int(v, 16) for v in re.findall(rb'\[[^/\n]+/([a-fA-F0-9]+)/', trace.read_bytes())]
    check_path(symbols, pcs)
    return tokens, pcs


def main(code, variables, logs, elf, kernel, efi, link_map):
    symbols = load_symbols(link_map)
    logs.mkdir(parents=True)
    commit = os.environ['BERRY_BSH_COMMIT']
    with tempfile.TemporaryDirectory(dir='/tmp') as tmp:
        work = Path(tmp)
        root, disk = work / 'bsh-input.cpi', work / 'bsh-input.img'
        subprocess.run([sys.executable, 'tools/mkcpio.py', root, f'bin/bsh={elf}'], check=True)
        subprocess.run([sys.executable, 'tools/mkfat.py', disk, '--size-mib', '4',
                        '--put', f'{efi}:/EFI/BOOT/BOOTX64.EFI', '--put', f'{kernel}:/KERNEL.ELF',
                        '--put', f'{root}:/ROOTFS.CPI'], check=True)
        record = {'schema': SCHEMA, 'commit': commit, 'run': os.environ['BERRY_BSH_CAPTURE'],
                  'elf': digest(elf.read_bytes()), 'kernel': digest(kernel.read_bytes()),
                  'efi': digest(efi.read_bytes()), 'disk': digest(disk.read_bytes()), 'symbols': symbols}
        tokens, pcs = boot(work, code, variables, disk, logs / LOG, symbols)
        record.update(tokens=tokens, executed=pcs, log=digest(read_record(logs / LOG)))
        with (logs / RECORD).open('x', encoding='utf-8') as out:
            json.dump(record, out, indent=2)
    return verify(logs, commit, None)


if __name__ == '__main__':
    try:
        if sys.argv[1:2] == ['--verify']:
            if len(sys.argv) != 5:
                raise ValueError('usage: --verify LOG_DIR COMMIT SHA256')
            result = verify(Path(sys.argv[2]), sys.argv[3], sys.argv[4])
        else:
            result = main(*map(Path, sys.argv[1:]))
        print(json.dumps(result, sort_keys=True))
    except (OSError, ValueError, RuntimeError, RecursionError) as exc:
        print(json.dumps({'schema': SCHEMA, 'error': str(exc)}), file=sys.stderr)
        sys.exit(1)
