"""One disk, two transport boots, three consecutive original bsh executions per boot."""
import json
import os
from pathlib import Path
import re
import runpy
import secrets
import select
import subprocess
import sys
import tempfile
import time

B = runpy.run_path(str(Path(__file__).with_name('smoke-bsh-input.py')))
SCHEMA = 'berry.bsh-session.v1'
H = B['digest']
READ = B['read_record']
PROMPT = b'bsh> '
MODES = ('serial', 'window')


def path(symbols, pcs):
    B['check_symbols'](symbols)
    if not isinstance(pcs, list) or any(type(i) is not int for i in pcs):
        raise ValueError('bad execution trace')
    entry, interactive, _, _, wait, leave = [symbols[k] for k in B['SYMBOLS']]
    for _ in range(2):
        end = pcs.index(leave) + 1
        B['check_path'](symbols, pcs[:end])
        pcs = pcs[end:]
    if pcs != [entry, interactive, wait]:
        raise ValueError('third shell not waiting')


def step(i, token=None):
    if i in (2, 5):
        code = b'7' if i == 2 else b'3'
        command = b'exit ' + code
        tail = (b'X86 bsh output EOF\nX86 bsh CRT argv + TLS ok, user mappings revoked\n'
                b'X86 bsh exit=' + code + b'\nX86 bsh session closed\nX86 bsh pages ready\n')
        return command, command + b'\n' + tail + PROMPT
    if i == 3:
        return b'history', b'history\n1  history\n' + PROMPT
    value = token.encode('ascii')
    return b'echo ' + value, b'echo ' + value + b'\n' + value + b'\n' + PROMPT


def lines(i, tokens):
    if i < 3:
        return B['display_lines'](tokens[:i])
    text = []
    if i in (4, 5):
        text.extend([b'bsh> history', b'1  history'])
    if i == 5:
        value = tokens[2].encode('ascii')
        text.extend([b'bsh> echo ' + value, value])
    # Verify the old session is erased, including the previous result rows.
    # 终态提示符 = 等待输入处：段形式带块状光标实心格（行 0 起的换窗新面）。
    ink = B['GOP']['DEFAULT_INK']
    return ([row.ljust(24) for row in text]
            + [[(PROMPT, ink), (None, ink)]]
            + [b''] * (6 - len(text)))


def exercise(vm, out, qmp, screen, *, inspect_first=None):
    window = screen is not None
    deadline = time.monotonic() + 150
    data, expected, tokens = b'', B['dialogue']([], window), []
    for i in range(7):
        while B['body'](data) != expected:
            left = deadline - time.monotonic()
            if left <= 0 or not select.select([vm.stdout], [], [], left)[0]:
                raise RuntimeError(f'prompt {i} timeout')
            chunk = os.read(vm.stdout.fileno(), 8192)
            out.write(chunk)
            data += chunk
            if not chunk or len(data) > 262144 or not expected.startswith(B['body'](data).removesuffix(b'\r')):
                raise ValueError(f'prompt {i}: unexpected transcript')
        B['require_halt'](qmp)
        if i == 0 and inspect_first is not None:
            inspect_first(qmp, data)
        if window:
            shot = screen.parent / f'prompt-{i}.ppm'
            B['GOP']['qmp_session'](qmp, lambda req: req('screendump', {'filename': str(shot.absolute())}))
            B['GOP']['verify_text_pixels'](B['pixels'](shot), lines(i, tokens))
        if i == 6:
            if select.select([vm.stdout], [], [], 0.25)[0] or vm.poll() is not None:
                raise ValueError('third prompt unstable')
            return tokens
        if i in (0, 1, 4):
            tokens.append(secrets.token_hex(4))
        cmd, reply = step(i, tokens[-1])
        expected += reply
        if window:
            B['GOP']['send_keyboard'](qmp, cmd)
        else:
            vm.stdin.write(cmd + b'\n')
            vm.stdin.flush()


def verify(root, commit, pin):
    names = {'session.json', 'serial', 'window'}
    if not re.fullmatch('[0-9a-f]{40}', commit) or root.is_symlink() or {p.name for p in root.iterdir()} != names:
        raise ValueError('bad session set')
    raw = READ(root / 'session.json')
    obj = json.loads(raw, object_pairs_hook=B['start']['unique'])
    keys = {'disk', 'kernel', 'efi', 'elf', 'run'}
    if (not isinstance(obj, dict) or set(obj) != keys | {'schema', 'commit', 'symbols', *MODES}
            or obj['schema'] != SCHEMA or obj['commit'] != commit
            or any(not isinstance(obj[k], str) or not re.fullmatch('[0-9a-f]{64}', obj[k]) for k in keys)):
        raise ValueError('incorrect session metadata')
    hashes = {'session.json': H(raw)}
    used = set()
    for mode in MODES:
        window = mode == 'window'
        directory = root / mode
        files = {'console.log'} | ({f'prompt-{i}.ppm' for i in range(7)} if window else set())
        if directory.is_symlink() or {p.name for p in directory.iterdir()} != files:
            raise ValueError('wrong transport files')
        r = obj[mode]
        if not isinstance(r, dict) or set(r) != {'tokens', 'executed'}:
            raise ValueError('incorrect transport metadata')
        path(obj['symbols'], r['executed'])
        tokens = r['tokens']
        if (not isinstance(tokens, list) or len(tokens) != 3 or any(not isinstance(t, str)
                or not re.fullmatch('[0-9a-f]{8}', t) for t in tokens)):
            raise ValueError('bad challenge')
        used.update(tokens)
        expected = B['dialogue']([], window)
        for i, token in enumerate([tokens[0], tokens[1], None, None, tokens[2], None]):
            expected += step(i, token)[1]
        data = READ(directory / 'console.log')
        if B['body'](data) != expected:
            raise ValueError('wrong session history or exit')
        hashes[mode] = H(data)
        if window:
            for i in range(7):
                name = f'prompt-{i}.ppm'
                image = B['pixels'](directory / name)
                B['GOP']['verify_text_pixels'](image, lines(i, tokens))
                hashes[name] = H(image)
    fingerprint = H(json.dumps(hashes, sort_keys=True).encode())
    if len(used) != 6 or (pin is not None and pin != fingerprint):
        raise ValueError('replayed challenge or wrong external digest')
    return dict(schema=SCHEMA, commit=commit, sha256=fingerprint, disk=obj['disk'])


def main(code, variables, logs, elf, kernel, efi, link_map):
    logs.mkdir(parents=True)
    symbols = B['load_symbols'](link_map)
    commit = os.environ['BERRY_BSH_COMMIT']
    with tempfile.TemporaryDirectory(dir='/tmp') as temp:
        work = Path(temp)
        root, disk = work / 'root.cpi', work / 'bsh.img'
        subprocess.run([sys.executable, 'tools/mkcpio.py', root, f'bin/bsh={elf}'], check=True)
        subprocess.run([sys.executable, 'tools/mkfat.py', disk, '--size-mib', '4', '--put',
                        f'{efi}:/EFI/BOOT/BOOTX64.EFI', '--put', f'{kernel}:/KERNEL.ELF', '--put',
                        f'{root}:/ROOTFS.CPI'], check=True)
        record = dict(schema=SCHEMA, commit=commit, run=os.environ['BERRY_BSH_CAPTURE'], symbols=symbols,
                      elf=H(elf.read_bytes()), kernel=H(kernel.read_bytes()), disk=H(disk.read_bytes()), efi=H(efi.read_bytes()))
        for mode in MODES:
            (logs / mode).mkdir()
            (work / mode).mkdir()
            tokens, pcs = B['boot'](work / mode, code, variables, disk, logs / mode / 'console.log', symbols,
                                    mode == 'window', drive_guest=exercise, validate=path)
            if record['disk'] != H(disk.read_bytes()):
                raise ValueError('disk changed')
            record[mode] = dict(tokens=tokens, executed=pcs)
        with (logs / 'session.json').open('x') as out:
            json.dump(record, out, indent=2)
        result = verify(logs, commit, None)
        if 'BERRY_BSH_SESSION_IMG' in os.environ:
            with Path(os.environ['BERRY_BSH_SESSION_IMG']).open('xb') as out:
                out.write(disk.read_bytes())
        return result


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
        print(json.dumps(dict(schema=SCHEMA, error=str(exc))), file=sys.stderr)
        sys.exit(1)
