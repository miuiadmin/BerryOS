#!/usr/bin/env python3
"""Archive-manifest multi-program window-swap gate for the x86 bsh disk.

Drives three manifest children (xhello, xtrue, xcount) through two out-of-order
rounds with a rejection in between, asserting per-program output, exit codes,
window attribution in the QEMU execution trace, and the teardown tail. The
kernel embeds no child metadata: the archive carries etc/x86-exec.manifest
(tools/x86-exec-manifest.py) and `pinned()` builds the window table from it, so
the gate also cold-boots broken manifests (missing, unlisted program, length or
entry drift, duplicate name, over the window cap) and requires the kernel to
reject each one before any user instruction. The receipt (berry.bsh-multiapp.v2)
binds commit, disk, every child digest and the rejection transcripts.
"""
import argparse
import base64
import json
import os
import select
import secrets
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import runpy

sys.path.insert(0, str(Path(__file__).resolve().parent))
S = runpy.run_path(str(Path(__file__).with_name('smoke-bsh-exec.py')))
MANIFEST = S['MANIFEST']
B, H, READ = S['B'], S['H'], S['READ']
PROMPT = S['S']['PROMPT']
SCHEMA = 'berry.bsh-multiapp.v2'
REJECTS = 'manifest-rejects.json'
REJECTED = b'X86 bsh archive rejected\n'
REJECT_LABELS = ('missing-manifest', 'unlisted-program', 'length-drift', 'entry-drift',
                 'duplicate-name', 'over-cap')
PROGRAMS = [
    (b'xhello', b'xhello: external ELF executed\n', 42),
    (b'xtrue', b'true: window swap ok\n', 43),
    (b'xcount', b'count: first line\ncount: second line\n', 44),
]
NOT_FOUND = b'bsh: run: nosuch: not found\n'
TAIL = (b'X86 bsh output EOF\nX86 bsh CRT argv + TLS ok, user mappings revoked\n'
        b'X86 bsh exit=7\nX86 bsh interactive ok\n')
CHILD_SYMBOLS = ('_start', '__berry_x86_channel_recv', '__berry_x86_channel_send',
                 '__berry_x86_process_exit')
# Two out-of-order rounds (neither matches the manifest order, and they differ
# from each other): every program runs exactly twice.
ORDER = [2, 0, 1, 1, 2, 0]
# The single unknown-name rejection sits between the rounds (after six plan
# entries: three programs, each with its echo).
REJECT_AT = 6


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def load_child_symbols(maps):
    children = []
    for path in maps:
        symbols = S['load_symbols'](path, CHILD_SYMBOLS, 'child_')
        children.append(symbols)
    return children


def steps(token):
    value = token.encode('ascii')
    plan = []
    for round_index, program_index in enumerate(ORDER):
        name, out, code = PROGRAMS[program_index]
        plan.append((name, name + b'\n' + out))
        plan.append((b'echo $?', b'echo $?\n' + str(code).encode() + b'\n'))
        if len(plan) == REJECT_AT:
            plan.append((b'run nosuch', b'run nosuch\n' + NOT_FOUND))
            plan.append((b'echo $?', b'echo $?\n127\n'))
    plan.append((b'echo ' + value, b'echo ' + value + b'\n' + value + b'\n'))
    plan.append((b'exit 7', None))
    for cmd, reply in plan:
        require(len(cmd) < 16, 'command exceeds UART FIFO')
        if reply is None:
            yield cmd, cmd + b'\n' + TAIL
        else:
            yield cmd, reply + PROMPT


def dialogue(token):
    head = B['dialogue']([], False)
    return head + b''.join(reply for _, reply in steps(token))


def check_path(symbols, children, pcs):
    require(isinstance(pcs, list) and all(type(i) is int for i in pcs), 'invalid execution trace')
    entry, interactive = symbols['_start'], symbols['bsh::interactive']
    line, wait, leave = (symbols['bsh::run_line'], symbols['__berry_x86_object_wait_one'],
                         symbols['__berry_x86_process_exit'])
    spawn = symbols['spawn']
    child_sets = [set(c.values()) for c in children]
    all_child = set().union(*child_sets)
    require(pcs[:2] == [entry, interactive] and pcs[-2:] == [line, leave], 'parent bookends missing')
    starts = [i for i, pc in enumerate(pcs) if pc == spawn]
    # Six live windows plus one rejection window.
    require(len(starts) == len(ORDER) + 1, 'spawn count drift')
    windows = []
    for begin in starts:
        require(begin >= 3 and pcs[begin - 1] == line and pcs[begin - 2] == wait,
                'spawn outside a command')
        end = begin
        while end < len(pcs) and pcs[end] not in (line, wait, leave):
            end += 1
        windows.append((begin, end))
    live = [(b, e) for b, e in windows if any(pc in all_child for pc in pcs[b:e])]
    require(len(live) == len(ORDER), 'live window count drift')
    observed = []
    for begin, end in live:
        window = pcs[begin:end]
        owners = [i for i, cs in enumerate(child_sets) if any(pc in cs for pc in window)]
        require(len(owners) == 1, 'crossed child windows')
        owner = owners[0]
        cs = child_sets[owner]
        require(all(pc == spawn or pc in cs for pc in window), 'unexpected point in the child window')
        first = sorted(window.index(pc) for pc in cs if pc in window)
        require(len(first) == len(cs) and first == sorted(set(first)),
                'child symbols missing or out of order')
        observed.append(owner)
    require(observed == ORDER, 'window order drift')
    for other in windows:
        if other not in live:
            require(not any(pc in all_child for pc in pcs[other[0]:other[1]]),
                    'child symbols in a rejected window')
    require(len(windows) - len(live) == 1, 'rejection window count drift')
    require(all(any(b <= i < e for b, e in live)
                for i, pc in enumerate(pcs) if pc in all_child),
            'child symbols outside the live windows')
    parent = [pc for pc in pcs if pc != spawn and pc not in all_child and pc != wait]
    # Six program runs + six echo steps + rejection pair + token + exit.
    line_count = 2 * len(ORDER) + 4
    require([pc for pc in parent if pc != line] == [entry, interactive, leave]
            and parent.count(line) == line_count, 'parent command count drift')
    require(all(i and pcs[i - 1] == wait for i, pc in enumerate(pcs) if pc == line),
            'command without a keyboard wait')


def check_dialogue(log, token):
    require(B['body'](log) == dialogue(token), 'wrong multiapp transcript')


def check_rejects(raw):
    """Every broken manifest must have stopped the kernel before `bsh> `."""
    obj = json.loads(raw, object_pairs_hook=B['start']['unique'])
    require(isinstance(obj, dict) and len(obj) == len(REJECT_LABELS) and set(obj) == set(REJECT_LABELS),
            'wrong rejects record')
    for label, item in obj.items():
        require(isinstance(item, dict) and set(item) == {'log', 'disk'}
                and isinstance(item['disk'], str) and len(item['disk']) == 64, f'{label}: wrong reject entry')
        log = base64.b64decode(item['log'], validate=True)
        require(REJECTED in log and b'bsh> ' not in log and b'ELF pinned' not in log,
                f'{label}: kernel did not reject the broken manifest')


def verify(disk, output, commit, pin, symbols, children):
    require(not disk.is_symlink() and disk.is_file() and disk.stat().st_size == 4 * 1024 * 1024,
            'wrong raw disk')
    require(not output.is_symlink() and {p.name for p in output.iterdir()} == {'multiapp.json', 'console.log', REJECTS},
            'wrong evidence set')
    check_rejects(READ(output / REJECTS))
    raw = READ(output / 'multiapp.json')
    obj = json.loads(raw, object_pairs_hook=B['start']['unique'])
    require(isinstance(obj, dict) and set(obj) == {'schema', 'commit', 'token', 'executed',
                                                   'disk', 'elf', 'kernel', 'efi', 'children'}
            and obj['schema'] == SCHEMA and obj['commit'] == commit
            and obj['disk'] == H(disk.read_bytes()), 'wrong multiapp record')
    require(isinstance(obj['children'], list) and len(obj['children']) == len(PROGRAMS)
            and all(len(c) == 64 for c in obj['children']), 'wrong children field')
    check_path(symbols, children, obj['executed'])
    check_dialogue(READ(output / 'console.log'), obj['token'])
    digest = H((H(raw) + H(READ(output / 'console.log'))).encode())
    require(pin is None or digest == pin, 'multiapp pin differs')
    return dict(schema=SCHEMA, commit=commit, disk=obj['disk'], sha256=digest)


def exercise(vm, out, qmp, screen):
    require(screen is None, 'serial guest expected')
    deadline = time.monotonic() + 240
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
                    'unexpected multiapp transcript')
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


def merged_symbols_multi(bsh_map, child_maps):
    symbols = S['load_symbols'](bsh_map, B['SYMBOLS'])
    symbols['spawn'] = S['load_symbols'](bsh_map, ['__berry_x86_guest_spawn'])['__berry_x86_guest_spawn']
    children = load_child_symbols(child_maps)
    every = list(symbols.values()) + [v for c in children for v in c.values()]
    require(len(set(every)) == len(every), 'aliased multiapp evidence')
    return symbols, children


def boot(code, variables, logs, elf, kernel, efi, bsh_map, child_pairs):
    commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    logs.mkdir(parents=True)
    symbols, children = merged_symbols_multi(bsh_map, [m for _, m in child_pairs])
    with tempfile.TemporaryDirectory(prefix='bx-', dir='/tmp') as tmp:
        work = Path(tmp)
        root, disk = work / 'root.cpi', work / 'multiapp.img'
        puts = [f'bin/bsh={elf}']
        puts += [f'bin/{Path(e).stem}={e}' for e, _ in child_pairs]
        # Archive manifest: window order = manifest order = image-base order.
        manifest = work / 'x86-exec.manifest'
        manifest.write_text(MANIFEST['generate']([f'{Path(e).stem}={e}:{m}' for e, m in child_pairs]),
                            encoding='utf-8')
        puts.append(f'etc/x86-exec.manifest={manifest}')
        subprocess.run([sys.executable, 'tools/mkcpio.py', root, *puts], check=True)
        subprocess.run([sys.executable, 'tools/mkfat.py', disk, '--size-mib', '4',
                        '--put', f'{efi}:/EFI/BOOT/BOOTX64.EFI', '--put', f'{kernel}:/KERNEL.ELF',
                        '--put', f'{root}:/ROOTFS.CPI'], check=True)
        record = dict(schema=SCHEMA, commit=commit, elf=H(elf.read_bytes()),
                      kernel=H(kernel.read_bytes()), efi=H(efi.read_bytes()),
                      children=[H(Path(e).read_bytes()) for e, _ in child_pairs],
                      disk=H(disk.read_bytes()))
        trace_symbols = dict(symbols)
        for i, c in enumerate(children):
            for k, v in c.items():
                trace_symbols[f'p{i}_{k}'] = v
        token, pcs = B['boot'](work, code, variables, disk, logs / 'console.log', trace_symbols,
                               drive_guest=exercise, validate=check_path_wrap(children))
        require(H(disk.read_bytes()) == record['disk'], 'disk changed')
        record.update(token=token, executed=pcs)
        rejects = negatives(work, code, variables, elf, kernel, efi, bsh_map, child_pairs, symbols)
        with (logs / REJECTS).open('x') as stream:
            json.dump(rejects, stream, sort_keys=True)
        with (logs / 'multiapp.json').open('x') as stream:
            json.dump(record, stream, sort_keys=True)
        return verify(disk, logs, commit, None, symbols, children)
    raise AssertionError('unreachable')


def check_path_wrap(children):
    def validate(symbols, pcs):
        check_path(symbols, children, pcs)
    return validate


def drive_rejected(vm, out, qmp, screen):
    """Read the serial console until the kernel rejects the archive; a prompt
    or a pinned ELF means the broken manifest was accepted."""
    require(screen is None, 'serial guest expected')
    deadline = time.monotonic() + 90
    data = b''
    while REJECTED not in data:
        left = deadline - time.monotonic()
        require(left > 0 and select.select([vm.stdout], [], [], left)[0], 'rejection timeout')
        chunk = os.read(vm.stdout.fileno(), 8192)
        out.write(chunk)
        data += chunk
        require(chunk and len(data) <= 262144, 'truncated rejection transcript')
        require(b'ELF pinned' not in data and b'bsh> ' not in data, 'broken manifest accepted')
    return None


def reject_manifests(good, pairs):
    """Six broken manifests; `None` = no manifest entry at all."""
    rows = good.splitlines()
    name, length, *rest = rows[0].split(' ')
    name1, length1, entry1, *stubs1 = rows[1].split(' ')
    return {
        'missing-manifest': None,
        'length-drift': '\n'.join([' '.join([name, str(int(length) + 1), *rest])] + rows[1:]) + '\n',
        'entry-drift': '\n'.join([rows[0], ' '.join([name1, length1, f'{int(entry1, 16) + 16:x}', *stubs1])]
                                  + rows[2:]) + '\n',
        'duplicate-name': '\n'.join([rows[0], rows[0], rows[2]]) + '\n',
        # Window table holds six programs: a seventh row is over the cap.
        'over-cap': good + ''.join(f'{name} {length} {rest[0]} {rest[1]} {rest[2]} {rest[3]}\n'
                                   for name in ('xfourth', 'xfifth', 'xsixth', 'xseventh')),
    }


def negatives(work, code, variables, elf, kernel, efi, bsh_map, child_pairs, symbols):
    good = MANIFEST['generate']([f'{Path(e).stem}={e}:{m}' for e, m in child_pairs])
    plans = {label: (None if m is None else m.encode('ascii'))
             for label, m in reject_manifests(good, child_pairs).items()}
    # An archive program that no manifest row lists must not ride along.
    plans['unlisted-program'] = good.encode('ascii')
    record = {}
    for label in REJECT_LABELS:
        case = work / f'reject-{label}'
        case.mkdir()
        root, disk = case / 'root.cpi', case / 'reject.img'
        puts = [f'bin/bsh={elf}'] + [f'bin/{Path(e).stem}={e}' for e, _ in child_pairs]
        if label == 'unlisted-program':
            puts.append(f'bin/xextra={child_pairs[0][0]}')
        if plans[label] is not None:
            manifest = case / 'x86-exec.manifest'
            manifest.write_bytes(plans[label])
            puts.append(f'etc/x86-exec.manifest={manifest}')
        subprocess.run([sys.executable, 'tools/mkcpio.py', root, *puts], check=True)
        subprocess.run([sys.executable, 'tools/mkfat.py', disk, '--size-mib', '4',
                        '--put', f'{efi}:/EFI/BOOT/BOOTX64.EFI', '--put', f'{kernel}:/KERNEL.ELF',
                        '--put', f'{root}:/ROOTFS.CPI'], check=True)
        digest = H(disk.read_bytes())
        log = case / 'console.log'
        B['boot'](case, code, variables, disk, log, symbols, False,
                  drive_guest=drive_rejected, validate=lambda sym, pcs: None)
        require(H(disk.read_bytes()) == digest, 'reject disk changed')
        record[label] = dict(disk=digest, log=base64.b64encode(log.read_bytes()).decode('ascii'))
    return record


def stop(sig, _frame):
    raise SystemExit(128 + sig)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--verify', metavar=('COMMIT', 'SHA256'), nargs=2)
    parser.add_argument('paths', type=Path, nargs='+')
    args = parser.parse_args()
    if args.verify and len(args.paths) == 6:
        symbols, children = merged_symbols_multi(args.paths[2], args.paths[3:6])
        result = verify(args.paths[0], args.paths[1], args.verify[0], args.verify[1],
                        symbols, children)
    elif not args.verify and len(args.paths) == 13:
        for sig in (signal.SIGTERM, signal.SIGHUP):
            signal.signal(sig, stop)
        pairs = list(zip(args.paths[7::2], args.paths[8::2]))
        result = boot(*args.paths[:7], pairs)
    else:
        parser.error('expected CODE VARS LOGS ELF KERNEL EFI BSH_MAP '
                     '(ELF MAP)x3 (13 paths) or --verify COMMIT SHA256 DISK LOGS BSH_MAP '
                     'MAP MAP MAP (6 paths)')
    print(json.dumps(result, sort_keys=True))
