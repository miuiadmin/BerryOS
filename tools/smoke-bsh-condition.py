"""Real bsh status, conditionals and bare exit on the very same session disk."""
import argparse
import json
import os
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
B, H, READ = S['B'], S['H'], S['READ']
SCHEMA = 'berry.bsh-condition.v2'
NO_FS = b'test: fs not available\n'
USAGE = b'usage: test [!] expr | [ [!] expr ]\n'


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def cases(token):
    require(isinstance(token, str) and re.fullmatch('[0-9a-f]{8}', token), 'bad challenge')
    value = token.encode('ascii')
    return [
        [(b'V=' + value, b''), (b'echo "$V"', value + b'\n'),
         (b'test -n "$V"', b''), (b'echo $?', b'0\n'),
         (b'[ -7 -gt 8 ]', b''), (b'echo $?', b'1\n'),
         (b'test && echo X', b''), (b'[ ] || echo ok', b'ok\n'),
         (b'test a != a', b''), (b'exit', None)],
        [(b'test -z "$V"', b''), (b'echo $?', b'0\n'),
         (b'test -e /', NO_FS), (b'echo $?', b'2\n'),
         (b'[ ! -f note ]', NO_FS), (b'echo $?', b'2\n'),
         (b'test -d a//b', USAGE), (b'echo $?', b'2\n'),
         (b'[ 3 -eq x ]', USAGE), (b'echo $?', b'2\n'),
         (b'[ 3 -eq 3', USAGE), (b'exit', None)],
        [(b'history', b'1  history\n')],
    ]


def steps(token):
    for index, group in enumerate(cases(token)):
        for cmd, result in group:
            require(len(cmd) < 16, 'command exceeds UART FIFO')
            if result is None:
                result = (b'X86 bsh output EOF\nX86 bsh CRT argv + TLS ok, user mappings revoked\n'
                          b'X86 bsh exit=' + str(index+1).encode() +
                          b'\nX86 bsh session closed\nX86 bsh pages ready\n')
            yield cmd, cmd + b'\n' + result + S['PROMPT']


def check_path(symbols, pcs):
    B['check_symbols'](symbols)
    require(isinstance(pcs, list) and all(type(i) is int for i in pcs), 'invalid execution trace')
    entry, interactive, _, line, wait, leave = [symbols[k] for k in B['SYMBOLS']]
    for i, group in enumerate(cases('00000000')):
        end = pcs.index(leave) + 1 if i < 2 else len(pcs)
        segment, pcs = pcs[:end], pcs[end:]
        require(segment[:2] == [entry, interactive] and segment[-1] == (leave if i < 2 else wait)
                and all(j and segment[j-1] == wait for j, pc in enumerate(segment) if pc == line)
                and [pc for pc in segment if pc != wait] == [entry, interactive] + [line]*len(group)
                + ([leave] if i < 2 else []), 'missing wait, command or session')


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
            require(chunk and len(data) <= 262144 and expected.startswith(B['body'](data).removesuffix(b'\r')),
                    'unexpected condition transcript')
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


def verify(disk, base, output, commit, pin):
    ref = S['verify'](base, commit, None)
    require(not disk.is_symlink() and disk.is_file() and disk.stat().st_size == 4*1024*1024
            and H(disk.read_bytes()) == ref['disk'], 'different disk')
    require(not output.is_symlink() and {p.name for p in output.iterdir()} == {'condition.json', 'console.log'},
            'wrong evidence set')
    raw = READ(output/'condition.json')
    obj = json.loads(raw, object_pairs_hook=B['start']['unique'])
    require(isinstance(obj, dict) and set(obj) == {'schema', 'ref', 'token', 'executed'}
            and obj['ref'] == ref and obj['schema'] == SCHEMA, 'wrong condition record')
    session = json.loads(READ(base/'session.json'))
    check_path(session['symbols'], obj['executed'])
    token = obj['token']
    require(token not in session['serial']['tokens'] + session['window']['tokens'], 'replayed challenge')
    log = READ(output/'console.log')
    check_dialogue(log, token)
    digest = H((H(raw)+H(log)).encode())
    require(pin is None or digest == pin, 'condition pin differs')
    return dict(schema=SCHEMA, commit=commit, disk=ref['disk'], sha256=digest)


def check_dialogue(log, token):
    expected = B['dialogue']([], False) + b''.join(reply for _, reply in steps(token))
    require(B['body'](log) == expected, 'wrong condition transcript')


def boot(code, variables, disk, base, output):
    commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    ref = S['verify'](base, commit, None)
    require(not disk.is_symlink() and H(disk.read_bytes()) == ref['disk'], 'not the session disk')
    symbols = json.loads(READ(base/'session.json'))['symbols']
    output.mkdir(parents=True)
    with tempfile.TemporaryDirectory(prefix='bsh-test-', dir='/tmp') as tmp:
        token, trace = B['boot'](Path(tmp), code, variables, disk, output/'console.log', symbols,
                                 drive_guest=exercise, validate=check_path)
    with (output/'condition.json').open('x') as out:
        json.dump(dict(schema=SCHEMA, ref=ref, token=token, executed=trace), out, sort_keys=True)
    return verify(disk, base, output, commit, None)


def stop(sig, _frame):
    raise SystemExit(128 + sig)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--verify', metavar=('COMMIT', 'SHA256'), nargs=2)
    parser.add_argument('paths', type=Path, nargs='+')
    args = parser.parse_args()
    if args.verify and len(args.paths) == 3:
        result = verify(*args.paths, *args.verify)
    elif not args.verify and len(args.paths) == 5:
        for sig in (signal.SIGTERM, signal.SIGHUP):
            signal.signal(sig, stop)
        result = boot(*args.paths)
    else:
        parser.error('expected CODE VARS IMG SESSION OUTPUT or --verify COMMIT SHA256 IMG SESSION OUTPUT')
    print(json.dumps(result, sort_keys=True))
