"""Cold-boot the same raw bsh disk with root archives beyond the legacy ceiling."""
import argparse
import json
from pathlib import Path
import re
import runpy
import signal
import subprocess
import tempfile

S = runpy.run_path(str(Path(__file__).with_name('smoke-bsh-session.py')))
B, H, READ = S['B'], S['H'], S['READ']
SCHEMA = 'berry.bsh-memory.v1'
RAM = (512, 2048)
MIB = 1 << 20


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def address(raw, mib):
    data = raw.replace(b'\r\n', b'\n')
    prefix, mark, _ = data.partition(B['start']['PREFIX'][0])
    hits = re.findall(rb'X86 EFI archive pa=([a-f0-9]{8})\n', prefix)
    require(mark and len(hits) == 1 and data.count(b'X86 EFI archive pa=') == 1, 'missing or duplicated placement')
    pa = int(hits[0], 16)
    require(pa % 4096 == 0 and 256*MIB <= pa and pa + MIB + 4096 <= min(mib, 1024)*MIB,
            'archive outside extended supervisor aperture')
    return pa


def archive(disk, ref):
    import imgledger
    require(not disk.is_symlink() and disk.is_file() and disk.stat().st_size == 4*MIB
            and H(disk.read_bytes()) == ref['disk'], 'wrong raw disk')
    root = imgledger.unpartitioned_files(disk, ('/EFI/BOOT/BOOTX64.EFI', '/KERNEL.ELF', '/ROOTFS.CPI'))['/ROOTFS.CPI']
    require(0 < len(root) <= MIB, 'bad CPIO size')
    return root


def verify(disk, base, output, commit, pin):
    ref = S['verify'](base, commit, None)
    root = archive(disk, ref)
    sessions = json.loads(READ(base/'session.json'))
    used = set(sessions['serial']['tokens'] + sessions['window']['tokens'])
    names = {'memory.json', *(f'{m}.log' for m in RAM)}
    require(not output.is_symlink() and {p.name for p in output.iterdir()} == names, 'wrong evidence set')
    raw = READ(output/'memory.json')
    obj = json.loads(raw, object_pairs_hook=B['start']['unique'])
    require(isinstance(obj, dict) and set(obj) == {'ref', 'schema', 'boots'} and obj['ref'] == ref
            and obj['schema'] == SCHEMA and isinstance(obj['boots'], list) and len(obj['boots']) == len(RAM),
            'invalid memory record')
    hashes = [H(raw)]
    placements = []
    for mib, row in zip(RAM, obj['boots'], strict=True):
        data = READ(output/f'{mib}.log')
        pa = address(data, mib)
        placements.append(pa)
        require(isinstance(row, dict) and set(row) == {'ram', 'pa', 'cpio', 'tokens', 'executed'}
                and type(row['ram']) is int and row['ram'] == mib*MIB and type(row['pa']) is int
                and row['pa'] == pa and row['cpio'] == H(root), 'wrong memory, address or archive')
        S['path'](sessions['symbols'], row['executed'])
        tokens = row['tokens']
        require(isinstance(tokens, list) and len(tokens) == 3 and all(isinstance(t, str)
                and re.fullmatch('[a-f0-9]{8}', t) for t in tokens) and len(set(tokens)-used) == 3,
                'invalid or replayed challenges')
        used.update(tokens)
        expected = B['dialogue']([], False)
        for i, token in enumerate([tokens[0], tokens[1], None, None, tokens[2], None]):
            expected += S['step'](i, token)[1]
        require(B['body'](data) == expected, 'wrong shell transcript')
        hashes.append(H(data))
    require(placements[1] >= 512*MIB, 'large guest did not exercise upper half')
    fingerprint = H(''.join(hashes).encode())
    require(pin is None or fingerprint == pin, 'external evidence digest mismatch')
    return dict(schema=SCHEMA, sha256=fingerprint, disk=ref['disk'], commit=commit, addresses=placements)


def boot(code, variables, disk, base, output, commit):
    ref = S['verify'](base, commit, None)
    root = archive(disk, ref)
    sessions = json.loads(READ(base/'session.json'))
    output.mkdir(parents=True)
    rows = []
    for mib in RAM:
        row = {}
        with tempfile.TemporaryDirectory(prefix='bsh-mem-', dir='/tmp') as tmp:
            work = Path(tmp)

            def inspect(qmp, data):
                pa = address(data, mib)
                sample = work/'archive.bin'

                def capture(req):
                    summary = req('query-memory-size-summary', {})
                    require(summary['base-memory'] == mib*MIB, 'unexpected guest RAM')
                    req('pmemsave', dict(val=pa, size=len(root), filename=str(sample)))
                    require(sample.read_bytes() == root, 'physical CPIO differs from source image')
                    sample.unlink()
                    row.update(ram=summary['base-memory'], pa=pa, cpio=H(root))

                B['GOP']['qmp_session'](qmp, capture)

            def exercise(*args):
                return S['exercise'](*args, inspect_first=inspect)

            tokens, pcs = B['boot'](work, code, variables, disk, output/f'{mib}.log', sessions['symbols'],
                                     drive_guest=exercise, validate=S['path'], memory_mib=mib)
            require(H(disk.read_bytes()) == ref['disk'], 'disk changed during boot')
            rows.append(dict(row, tokens=tokens, executed=pcs))
    with (output/'memory.json').open('x') as stream:
        json.dump(dict(schema=SCHEMA, ref=ref, boots=rows), stream, sort_keys=True)
    return verify(disk, base, output, commit, None)


def interrupt(sig, _frame):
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
            signal.signal(sig, interrupt)
        head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
        result = boot(*args.paths, head)
    else:
        parser.error('expected CODE VARS IMG SESSION OUTPUT or --verify COMMIT SHA256 IMG SESSION OUTPUT')
    print(json.dumps(result, sort_keys=True))
