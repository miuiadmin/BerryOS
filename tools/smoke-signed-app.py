#!/usr/bin/env python3
"""验签冒烟：默认冷启动策略/P3 变异矩阵，显式 --policy 只跑原正签与坏签双腿。

沿用 berry.signed-app.v1。-kernel 直靴没有 EFI launcher，APPDEMO 过门是
gui deferred，不是 up。等批后 FROZEN 再核对，避免在第一条验签行就收靴。
"""
import argparse
import re
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

from cpio_filter import parse_entries_typed
from mkcpio import MODE_REG, build_archive_with_modes

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
smoke = runpy.run_path(str(TOOLS / 'smoke-app-grants.py'))
require = smoke['require']
boot = runpy.run_path(str(TOOLS / 'smoke-forms.py'))['boot']
matrix = runpy.run_path(str(TOOLS / 'test-locked-policy.py'))

SIG_OK_MARK = b'eco: app APPDEMO sig ok'
SIG_BAD_MARK = b'eco: app APPDEMO sig bad'
SIG_REFUSED_MARK = b'eco: app APPDEMO sig-refused'
SIG = b'app/APPDEMO.bap.sig'
PK = b'etc/trust-pk'
HELPER = b'bin/berry-verify'
POLICY = b'etc/load-policy.toml'
DEFAULT_PK = ROOT / 'tools/testkeys/dev/dev.pk'
DEFAULT_SIG = ROOT / 'user/userbins/app/APPDEMO.bap.sig'


def policy_bytes(policy):
    if policy == 'absent':
        return None
    if policy == 'empty':
        return b''
    if policy == 'malformed':
        return b'schema = 1\ntier = dev\n'
    if policy == 'oversize':
        # A permissive prefix must not survive truncation (POLICY_SRC_MAX=256).
        return (policy_bytes('dev') + b'#').ljust(257, b'x')
    if policy == 'unknown':
        return b'schema = 1\ntier = "unknown"\n'
    require(policy in ('dev', 'product-open', 'product-locked'), f'unknown policy: {policy}')
    return f'schema = 1\ntier = "{policy}"\n'.encode()


def fixture(stock, sig, pk, case):
    """Only change the detached signature, anchor, helper or policy. Keep the pinned .bap."""
    additions = {SIG: sig, PK: pk, POLICY: policy_bytes(case.policy)}
    helper, _ = stock[HELPER]
    m = case.mutation
    if m == 'bad-sig':
        additions[SIG] = sig[:-1] + bytes([sig[-1] ^ 1])
    elif m == 'missing-sig':
        additions[SIG] = None
    elif m == 'missing-verify':
        helper = None
    elif m == 'missing-pk':
        additions[PK] = None
    elif m in ('pk-0', 'pk-31', 'pk-33'):
        additions[PK] = (pk + b'\0')[:int(m[3:])]
    elif m == 'invalid-elf':
        helper = b'not an ELF'  # present but rejected by spawn_rootfs_elf
    elif m == 'sigchild':
        # Stock sigchild sleeps until killed. Exercise the real child.reap()
        # deadline, not the host boot timeout (which is always a test failure).
        helper, _ = stock[b'bin/sigchild']
    else:
        require(m == 'signed', f'unhandled mutation: {m}')
    items = [(name, helper if name == HELPER else data, mode)
             for name, (data, mode) in stock.items() if name != HELPER or helper is not None]
    items.extend((name, data, MODE_REG) for name, data in additions.items() if data is not None)
    return build_archive_with_modes(items)


def ensure_signed(sig, bap, pk, tmp):
    """Sign a private copy so neither the stock cpio nor the next build sees a new .sig."""
    if sig.is_file() or sig != DEFAULT_SIG or pk != DEFAULT_PK:
        require(sig.is_file() and pk.is_file(), 'provide both --sig and --pk')
        return sig.read_bytes(), pk.read_bytes()
    triple = smoke['command']('rustc', '--print', 'host-tuple')
    target = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'cargo-target')).resolve()
    signer = next((p for folder in (target, ROOT / 'target-cargo', ROOT / 'tools/gensourceindex/cargo-target')
                   for prof in ('release', 'debug') if (p := folder / triple / prof / 'berry-sign').is_file()), None)
    if not signer:
        subprocess.run(['cargo', 'build', '--locked', '--manifest-path', 'user/Cargo.toml',
                        '-p', 'berry-crypto', '--bin', 'berry-sign', '--target', triple],
                       check=True, env=dict(os.environ, CARGO_TARGET_DIR=str(target)), cwd=ROOT)
        signer = target / triple / 'debug/berry-sign'
    sk = ROOT / 'tools/testkeys/dev/dev.sk'
    if not (sk.is_file() and pk.is_file()):
        sk, pk = tmp / 'dev.sk', tmp / 'dev.pk'
        subprocess.run([signer, 'keygen', sk, pk], check=True, cwd=ROOT)
    copy = tmp / 'APPDEMO.bap'
    shutil.copyfile(bap, copy)
    subprocess.run([signer, 'sign', sk, copy], check=True, cwd=ROOT)
    return (tmp / 'APPDEMO.bap.sig').read_bytes(), pk.read_bytes()


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--output', type=Path, required=True)
    ap.add_argument('--stock', type=Path, default=ROOT / 'rootfs.cpio')
    ap.add_argument('--sig', type=Path, default=DEFAULT_SIG)
    ap.add_argument('--pk', type=Path, default=DEFAULT_PK)
    ap.add_argument('--bap', type=Path, default=ROOT / 'user/userbins/app/APPDEMO.bap')
    ap.add_argument('--policy', choices=('dev', 'product-locked'), help='only run the original pair')
    ap.add_argument('--shard', help='run only shard I/N (1-based) of the selected case list')
    ap.add_argument('--timeout', type=float, default=420.0)
    args = ap.parse_args()
    shard = None
    if args.shard:
        sm = re.fullmatch(r'(\d+)/(\d+)', args.shard)
        require(sm is not None, f'invalid --shard {args.shard!r} (want I/N)')
        index, count = int(sm.group(1)) - 1, int(sm.group(2))
        require(count >= 1 and 0 <= index < count, f'invalid --shard {args.shard!r}')
        shard = (index, count)
    kernel = smoke['command']('bash', 'tools/paths.sh', 'kernel')
    entries = parse_entries_typed(args.stock.read_bytes())
    stock = {name: (data, mode) for name, data, mode in entries}
    require(len(entries) == len(stock) and not ({SIG, PK, POLICY} & stock.keys()),
            'expected stock rootfs without duplicate entries, signature, anchor or policy')
    require(stock[b'app/APPDEMO.bap'][0] == args.bap.read_bytes(), 'APPDEMO differs from stock')
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=True)
    receipt = {'schema': 'berry.signed-app.v1', 'commit': smoke['command']('git', 'rev-parse', 'HEAD'),
               'legs': {}, 'tamper': 'APPDEMO.bap.sig envelope last byte XOR 0x01',
               'runtime_efi': 'NOT_PROVEN', 'app_spawn': 'NOT_RUN', 'hardware': 'NOT_PROVEN'}
    with tempfile.TemporaryDirectory(dir=args.output) as d:
        tmp = Path(d)
        # Keep newly generated key material only for the duration of signing.
        with tempfile.TemporaryDirectory(dir=tmp) as keys:
            sig, pk = ensure_signed(args.sig, args.bap, args.pk, Path(keys))
        require(len(sig) >= 64 and len(pk) == 32, 'invalid signature or anchor length')
        image = tmp / 'fixture.cpio'
        selected = matrix['cases'](args.policy)
        if shard is not None:
            selected = [c for i, c in enumerate(selected) if i % shard[1] == shard[0]]
        require(selected, f'shard {args.shard} selected no cases')
        for case in selected:
            if case.skip:
                receipt['legs'][case.name] = matrix['skipped'](case)
                print(f'NOT_RUN {case.name} ({case.skip})', flush=True)
                continue
            image.write_bytes(fixture(stock, sig, pk, case))
            log = args.output / f'signed-{case.name}.log'
            data = boot(kernel, image, log, args.timeout, rb'FROZEN ok n=1\n')
            row = matrix['observe'](case, log.read_bytes())
            for mark, key in ((SIG_OK_MARK, 'sig_ok_count'), (SIG_BAD_MARK, 'sig_bad_count'),
                              (SIG_REFUSED_MARK, 'sig_refused_count')):
                require(data.count(mark) == row[key], f'{log}: signature counts changed')
            receipt['legs'][case.name] = row
            print('PASS', case.name, *row['evidence'][4:], flush=True)
    matrix['verify'](receipt, lambda name: (args.output / name).read_bytes(), args.policy, shard=shard)
    (args.output / 'signed-app.json').write_text(json.dumps(receipt, indent=2) + '\n', encoding='utf-8')
    print('Signed app checks passed')


if __name__ == '__main__':
    main()
