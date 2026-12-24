"""Boot the exec disk and run a real second ELF from bsh in a second window."""
import argparse
import json
import os
import sys
from pathlib import Path
import re
import runpy
import secrets
import select
import signal
import subprocess
import tempfile
import time

S = runpy.run_path(str(Path(__file__).with_name('smoke-bsh-session.py')))
MANIFEST = runpy.run_path(str(Path(__file__).with_name('x86-exec-manifest.py')))
B, H, READ = S['B'], S['H'], S['READ']
SCHEMA = 'berry.bsh-exec.v1'
CHILD_OUT = b'xhello: external ELF executed\n'
NOT_FOUND = b'bsh: run: nosuch: not found\n'
TAIL = (b'X86 bsh output EOF\nX86 bsh CRT argv + TLS ok, user mappings revoked\n'
        b'X86 bsh exit=7\nX86 bsh interactive ok\n')
CHILD_SYMBOLS = ('_start', '__berry_x86_channel_recv', '__berry_x86_channel_send',
                 '__berry_x86_process_exit')


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def load_symbols(link_map, names, prefix=''):
    rows = link_map.read_text().splitlines()
    out = {}
    for symbol in names:
        found = [r for r in rows if r.split() and r.split()[-1] == symbol]
        require(len(found) == 1, f'ambiguous symbol {symbol}')
        out[prefix + symbol] = int(found[0].split()[0], 16)
    return out


def merged_symbols(bsh_map, child_map):
    symbols = load_symbols(bsh_map, B['SYMBOLS'])
    symbols['spawn'] = load_symbols(bsh_map, ['__berry_x86_guest_spawn'])['__berry_x86_guest_spawn']
    symbols.update(load_symbols(child_map, CHILD_SYMBOLS, 'child_'))
    require(len(set(symbols.values())) == len(symbols), 'aliased exec evidence')
    return symbols


def steps(token):
    require(isinstance(token, str) and re.fullmatch('[0-9a-f]{8}', token), 'bad challenge')
    value = token.encode('ascii')
    plan = [
        (b'xhello', CHILD_OUT),
        (b'echo $?', b'42\n'),
        (b'run nosuch', NOT_FOUND),
        (b'echo $?', b'127\n'),
        (b'echo ' + value, value + b'\n'),
        (b'exit 7', None),
    ]
    for cmd, result in plan:
        require(len(cmd) < 16, 'command exceeds UART FIFO')
        if result is None:
            yield cmd, cmd + b'\n' + TAIL
        else:
            yield cmd, cmd + b'\n' + result + S['PROMPT']


def dialogue(token):
    return B['dialogue']([], False) + b''.join(reply for _, reply in steps(token))


def check_path(symbols, pcs):
    require(isinstance(pcs, list) and all(type(i) is int for i in pcs), 'invalid execution trace')
    entry, interactive = symbols['_start'], symbols['bsh::interactive']
    line, wait, leave = (symbols['bsh::run_line'], symbols['__berry_x86_object_wait_one'],
                         symbols['__berry_x86_process_exit'])
    spawn = symbols['spawn']
    child = [symbols['child_' + name] for name in CHILD_SYMBOLS]
    require(pcs[:2] == [entry, interactive] and pcs[-2:] == [line, leave], 'parent bookends missing')
    starts = [i for i, pc in enumerate(pcs) if pc == spawn]
    require(len(starts) >= 1, 'no spawn attempt')
    # Each attempt opens a window closing at the next parent landmark. The
    # kernel rejects unknown names without ever entering the pinned child:
    # those windows carry the stub pc and nothing else.
    windows = []
    for begin in starts:
        require(begin >= 3 and pcs[begin - 1] == line and pcs[begin - 2] == wait,
                'spawn outside a command')
        end = begin
        while end < len(pcs) and pcs[end] not in (line, wait, leave):
            end += 1
        windows.append((begin, end))
    live = [(b, e) for b, e in windows if any(pc in child for pc in pcs[b:e])]
    require(len(live) == 1, 'pinned child ran more than once')
    begin, end = live[0]
    window = pcs[begin:end]
    require(all(pc == spawn or pc in child for pc in window), 'unexpected point in the child window')
    first = [window.index(pc) for pc in child]
    require(all(window.count(pc) >= 1 for pc in child) and first == sorted(first),
            'child symbols missing or out of order')
    for other in windows:
        if other != (begin, end):
            require(not any(pc in child for pc in pcs[other[0]:other[1]]),
                    'child symbols in a rejected window')
    require(all(begin <= i < end for i, pc in enumerate(pcs) if pc in child),
            'child symbols outside the pinned window')
    # Parent landmarks: entry, interactive, six run_line commands, exit; the
    # keyboard waits are covered by the invariant below, not the bookends.
    parent = [pc for pc in pcs if pc != spawn and pc not in child and pc != wait]
    require([pc for pc in parent if pc != line] == [entry, interactive, leave] and parent.count(line) == 6,
            'parent command count drift')
    require(all(i and pcs[i - 1] == wait for i, pc in enumerate(pcs) if pc == line),
            'command without a keyboard wait')


def exercise(vm, out, qmp, screen):
    require(screen is None, 'serial guest expected')
    deadline = time.monotonic() + 150
    data, expected = b'', B['dialogue']([], False)

    def prompt():
        nonlocal data
        while B['body'](data) != expected:
            left = deadline - time.monotonic()
            require(left > 0 and select.select([vm.stdout], [], [], left)[0], 'prompt timeout')
            chunk = os.read(vm.stdout.fileno(), 8192)
            out.write(chunk)
            data += chunk
            require(chunk and len(data) <= 262144
                    and expected.startswith(B['body'](data).removesuffix(b'\r')),
                    'unexpected exec transcript')
        B['require_halt'](qmp)

    prompt()
    token = secrets.token_hex(4)
    for cmd, reply in steps(token):
        vm.stdin.write(cmd + b'\n')
        vm.stdin.flush()
        expected += reply
        prompt()
    require(not select.select([vm.stdout], [], [], 0.25)[0] and vm.poll() is None, 'unstable final prompt')
    return token


def check_dialogue(log, token):
    require(B['body'](log) == dialogue(token), 'wrong exec transcript')


def verify(disk, output, commit, pin, symbols):
    require(not disk.is_symlink() and disk.is_file() and disk.stat().st_size == 4 * 1024 * 1024,
            'wrong raw disk')
    require(not output.is_symlink() and {p.name for p in output.iterdir()} == {'exec.json', 'console.log'},
            'wrong evidence set')
    raw = READ(output / 'exec.json')
    obj = json.loads(raw, object_pairs_hook=B['start']['unique'])
    require(isinstance(obj, dict) and set(obj) == {'schema', 'commit', 'token', 'executed',
                                                   'disk', 'elf', 'kernel', 'efi', 'xhello'}
            and obj['schema'] == SCHEMA and obj['commit'] == commit
            and obj['disk'] == H(disk.read_bytes()), 'wrong exec record')
    check_path(symbols, obj['executed'])
    check_dialogue(READ(output / 'console.log'), obj['token'])
    digest = H((H(raw) + H(READ(output / 'console.log'))).encode())
    require(pin is None or digest == pin, 'exec pin differs')
    return dict(schema=SCHEMA, commit=commit, disk=obj['disk'], sha256=digest)


def boot(code, variables, logs, elf, kernel, efi, bsh_map, child_map, extra_children=()):
    commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    logs.mkdir(parents=True)
    symbols = merged_symbols(bsh_map, child_map)
    child_elf = child_map.with_name('xhello.elf')
    with tempfile.TemporaryDirectory(prefix='bx-', dir='/tmp') as tmp:
        work = Path(tmp)
        root, disk = work / 'root.cpi', work / 'exec.img'
        # The archive manifest lists every child (window order = image-base
        # order), so the archive must carry them all; this smoke's dialogue
        # still exercises only the primary one.
        pairs = [f'xhello={child_elf}:{child_map}']
        puts = [f'bin/bsh={elf}', f'bin/xhello={child_elf}']
        for c in extra_children:
            c = Path(c)
            puts.append(f'bin/{c.stem}={c}')
            pairs.append(f'{c.stem}={c}:{c.with_suffix(".map")}')
        manifest = work / 'x86-exec.manifest'
        manifest.write_text(MANIFEST['generate'](pairs), encoding='utf-8')
        puts.append(f'etc/x86-exec.manifest={manifest}')
        subprocess.run([sys.executable, 'tools/mkcpio.py', root, *puts], check=True)
        subprocess.run([sys.executable, 'tools/mkfat.py', disk, '--size-mib', '4',
                        '--put', f'{efi}:/EFI/BOOT/BOOTX64.EFI', '--put', f'{kernel}:/KERNEL.ELF',
                        '--put', f'{root}:/ROOTFS.CPI'], check=True)
        record = dict(schema=SCHEMA, commit=commit, elf=H(elf.read_bytes()),
                      kernel=H(kernel.read_bytes()), efi=H(efi.read_bytes()),
                      xhello=H(child_elf.read_bytes()), disk=H(disk.read_bytes()))
        token, pcs = B['boot'](work, code, variables, disk, logs / 'console.log', symbols,
                               drive_guest=exercise, validate=check_path)
        require(H(disk.read_bytes()) == record['disk'], 'disk changed')
        record.update(token=token, executed=pcs)
        with (logs / 'exec.json').open('x') as stream:
            json.dump(record, stream, sort_keys=True)
        return verify(disk, logs, commit, None, symbols)


def stop(sig, _frame):
    raise SystemExit(128 + sig)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--verify', metavar=('COMMIT', 'SHA256'), nargs=2)
    parser.add_argument('paths', type=Path, nargs='+')
    args = parser.parse_args()
    if args.verify and len(args.paths) == 4:
        result = verify(args.paths[0], args.paths[1], args.verify[0], args.verify[1],
                        merged_symbols(args.paths[2], args.paths[3]))
    elif not args.verify and len(args.paths) in (8, 10):
        for sig in (signal.SIGTERM, signal.SIGHUP):
            signal.signal(sig, stop)
        extra = args.paths[8:10]
        result = boot(*args.paths[:8], extra_children=extra)
    else:
        parser.error('expected CODE VARS LOGS ELF KERNEL EFI BSH_MAP CHILD_MAP '
                     'or --verify COMMIT SHA256 DISK LOGS BSH_MAP CHILD_MAP (4 paths)')
    print(json.dumps(result, sort_keys=True))
