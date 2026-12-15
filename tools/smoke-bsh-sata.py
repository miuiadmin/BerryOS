"""Third boot of the verified session disk: SATA, PS/2, and no serial device."""
import json
from pathlib import Path
import re
import runpy
import secrets
import subprocess
import sys
import tempfile
import time

S = runpy.run_path(str(Path(__file__).with_name('smoke-bsh-session.py')))
B, H, READ = S['B'], S['H'], S['READ']
SCHEMA = 'berry.bsh-sata.v1'
FRAMES = [f'prompt-{i}.ppm' for i in range(7)]


def exercise(vm, out, qmp, screen):
    if vm.stdin is not None:
        raise ValueError('unexpected stdin pipe')
    tokens = []
    deadline = time.monotonic() + 150
    for i, name in enumerate(FRAMES):
        shot = screen.parent / name
        while vm.poll() is None and time.monotonic() < deadline:
            try:
                B['GOP']['qmp_session'](qmp, lambda req: req('screendump', {'filename': str(shot.absolute())}))
                B['GOP']['verify_text_pixels'](B['pixels'](shot), S['lines'](i, tokens))
                break
            except (ValueError, FileNotFoundError, ConnectionRefusedError):
                time.sleep(0.1)  # Bound host-side screenshot refresh, not guest input timing.
        else:
            raise RuntimeError(f'missing SATA prompt {i}')
        B['require_halt'](qmp)
        if i == 6:
            return tokens
        if i in (0, 1, 4):
            tokens.append(secrets.token_hex(4))
        cmd, _ = S['step'](i, tokens[-1])
        B['GOP']['send_keyboard'](qmp, cmd)


def check_record(r, ref, sessions):
    if (not isinstance(r, dict) or set(r) != {'schema', 'session', 'disk', 'tokens', 'executed'}
            or r['schema'] != SCHEMA or r['session'] != ref['sha256'] or r['disk'] != ref['disk']):
        raise ValueError('wrong SATA session or disk')
    tokens = r['tokens']
    if (not isinstance(tokens, list) or len(tokens) != 3
            or any(not isinstance(t, str) or not re.fullmatch('[0-9a-f]{8}', t) for t in tokens)
            or len(set(tokens + sessions['serial']['tokens'] + sessions['window']['tokens'])) != 9):
        raise ValueError('invalid or reused challenge')
    S['path'](sessions['symbols'], r['executed'])


def verify(base, directory, commit, pin):
    ref = S['verify'](base, commit, None)
    sessions = json.loads(READ(base / 'session.json'), object_pairs_hook=B['start']['unique'])
    if (directory.is_symlink() or {p.name for p in directory.iterdir()} != {'sata.json', 'console.log', *FRAMES}
            or READ(directory / 'console.log')):
        raise ValueError('unexpected serial data or wrong files')
    raw = READ(directory / 'sata.json')
    r = json.loads(raw, object_pairs_hook=B['start']['unique'])
    check_record(r, ref, sessions)
    hashes = {'sata.json': H(raw)}
    for i, name in enumerate(FRAMES):
        frame = B['pixels'](directory / name)
        B['GOP']['verify_text_pixels'](frame, S['lines'](i, r['tokens']))
        hashes[name] = H(frame)
    fingerprint = H(json.dumps(hashes, sort_keys=True).encode())
    if pin is not None and fingerprint != pin:
        raise ValueError('external SATA digest mismatch')
    return dict(schema=SCHEMA, commit=commit, sha256=fingerprint, disk=ref['disk'], session=ref['sha256'])


def main(code, variables, disk, base, directory):
    commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    ref = S['verify'](base, commit, None)
    sessions = json.loads(READ(base / 'session.json'))
    if disk.is_symlink() or not disk.is_file() or H(disk.read_bytes()) != ref['disk']:
        raise ValueError('not the verified session disk')
    directory.mkdir(parents=True)
    with tempfile.TemporaryDirectory(dir='/tmp') as tmp:
        tokens, pcs = B['boot'](Path(tmp), code, variables, disk, directory / 'console.log',
                                sessions['symbols'], True, drive_guest=exercise, validate=S['path'], sata=True)
    if H(disk.read_bytes()) != ref['disk']:
        raise ValueError('source disk changed')
    with (directory / 'sata.json').open('x') as out:
        json.dump(dict(schema=SCHEMA, session=ref['sha256'], disk=ref['disk'], tokens=tokens, executed=pcs), out, indent=2)
    return verify(base, directory, commit, None)


if __name__ == '__main__':
    try:
        if len(sys.argv) != 6:
            raise ValueError('expected CODE VARS IMG SESSION SATA or --verify SESSION SATA COMMIT SHA256')
        if sys.argv[1] == '--verify':
            result = verify(Path(sys.argv[2]), Path(sys.argv[3]), *sys.argv[4:])
        else:
            result = main(*map(Path, sys.argv[1:]))
        print(json.dumps(result, sort_keys=True))
    except (OSError, ValueError, RuntimeError, RecursionError) as exc:
        print(json.dumps(dict(schema=SCHEMA, error=str(exc))), file=sys.stderr)
        sys.exit(1)
