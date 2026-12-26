#!/usr/bin/env python3
"""Replay the signed-app QEMU matrix, or test the oracle with in-memory mutations."""
import argparse
import hashlib
import json
from pathlib import Path
import runpy
from typing import NamedTuple


class Case(NamedTuple):
    name: str
    policy: str
    mutation: str
    diagnostic: str
    locked: bool
    skip: str = ''

    @property
    def refused(self):
        return self.locked and self.diagnostic != 'ok'


def cases(policy=None):
    """Explicit --policy preserves the original two CI legs. No flag runs the matrix."""
    pair = [Case('ok', policy or 'dev', 'signed', 'ok', policy == 'product-locked'),
            Case('bad', policy or 'dev', 'bad-sig', 'bad', policy == 'product-locked')]
    if policy:
        return pair
    locked = 'product-locked'
    return pair + [
        Case('absent', 'absent', 'bad-sig', 'bad', False),
        Case('open', 'product-open', 'bad-sig', 'bad', False),
        Case('dev-unsigned', 'dev', 'missing-sig', '', False),
        Case('open-unsigned', 'product-open', 'missing-sig', '', False),
        *(Case(p, p, 'bad-sig', 'bad', True)
          for p in ('malformed', 'empty', 'oversize', 'unknown')),
        Case('locked-ok', locked, 'signed', 'ok', True),
        Case('locked-bad', locked, 'bad-sig', 'bad', True),
        Case('missing-sig', locked, 'missing-sig', '', True),
        Case('missing-verify', locked, 'missing-verify', 'nosvc', True),
        *(Case(m, locked, m, 'nopk', True) for m in ('missing-pk', 'pk-0', 'pk-31', 'pk-33')),
        Case('spawn', locked, 'invalid-elf', 'spawn', True),
        Case('timeout', locked, 'sigchild', 'hang', True),
        Case('dup', locked, 'dup-failure', 'dup', True,
             'cpio cannot force H_ROOTFS handle duplication failure'),
        Case('read-failure', 'dev', 'policy-read-failure', '', True,
             'cpio cannot force a VMO read error after successful lookup'),
        Case('short-read', 'dev', 'policy-short-read', '', True,
             'VMO read is all-or-error; length mismatch is a svcmgr --lib case'),
    ]


def expect(case):
    return {'policy': case.policy, 'mutation': case.mutation, 'target': 'APPDEMO',
            'expected_locked': case.locked, 'expected_sig': case.diagnostic or None,
            'expected_verdict': 'sig-refused' if case.refused else 'gui deferred'}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def observe(case, raw):
    """APPDEMO is a UI slot: at boot, admission means deferral, not an up line."""
    log = f'signed-{case.name}.log'
    data = raw.replace(b'\r', b'')
    faults = (b'KERNEL PANIC', b'EXC panic', b"kill user task 'user_svcmgr'",
              b'eco: app APPDEMO content denied')
    require(not case.skip and not any(x in data for x in faults),
            f'{log}: fault or content gate instead of P3')
    # Early serial trace characters can prefix a record. Require its complete
    # suffix and count fragments too, so one good line cannot hide a duplicate.
    evidence = []
    cursor = -1

    def once(token, suffix=b'\n'):
        nonlocal cursor
        pos = data.find(token + suffix)
        require(data.count(token) == 1 and pos > cursor, f'{log}: missing, duplicate or late {token!r}')
        cursor = pos
        line = data.count(b'\n', 0, pos) + 1
        evidence.append(f'{log}:{line} {token.decode()}')

    once(b'BerryOS boot ', b'')
    once(b'ROOTFS ok src=fwcfg ', b'')
    once(b'STD ok', b':')
    once(b'ECO ok')
    sig = b'eco: app APPDEMO sig'
    refused = sig + b'-refused'
    deferred = b'app APPDEMO gui deferred'
    if case.diagnostic:
        once(sig + b' ' + case.diagnostic.encode())
    once(refused if case.refused else deferred)
    require(data.count(sig) == int(bool(case.diagnostic)) + int(case.refused),
            f'{log}: unexpected P3 result')
    require(data.count(deferred) == int(not case.refused), f'{log}: unexpected deferral')
    # Only APPDEMO has a companion. Locked never completes the entire batch,
    # even on the valid leg: other, unsigned applications are refused.
    if not case.locked:
        once(b'APP ok n=10')
    require(data.count(b'APP ok n=') == int(not case.locked), f'{log}: wrong batch count')
    if not case.refused:
        once(b'APPUI ok n=1' if case.locked else b'APPUI ok n=9')
    require(data.count(b'APPUI ok n=') == int(not case.refused), f'{log}: wrong UI count')
    once(b'FROZEN ok n=1')  # post-batch witness, never stop at the first sig line
    counts = {'sig_ok_count': data.count(sig + b' ok'), 'sig_bad_count': data.count(sig + b' bad'),
              'sig_refused_count': data.count(refused), 'appdemo_deferred': data.count(deferred),
              'appdemo_selftest': data.count(b'eco: app APPDEMO it '),
              'app_up_count': data.count(b'app APPDEMO up'), 'click_count': data.count(b'CLICK ok'),
              'app_batch_ok': data.count(b'APP ok n='), 'std_ok': data.count(b'STD ok'),
              'eco_ok': data.count(b'ECO ok')}
    require(not (counts['app_up_count'] or counts['appdemo_selftest'] or counts['click_count']),
            f'{log}: unexpected launch/CLICK')
    return {**expect(case), 'status': 'PASS', 'log': log, 'sha256': hashlib.sha256(raw).hexdigest(),
            'verdict': 'sig-refused' if counts['sig_refused_count'] else 'gui deferred',
            'evidence': evidence, **counts}


def skipped(case):
    return {**expect(case), 'status': 'NOT_RUN', 'reason': case.skip}


def verify(receipt, read_log, policy=None, shard=None):
    rows = cases(policy)
    if shard is not None:
        index, count = shard
        require(count >= 1 and 0 <= index < count, f'invalid shard: {shard!r}')
        rows = [c for i, c in enumerate(rows) if i % count == index]
    require(receipt['schema'] == 'berry.signed-app.v1' and receipt['runtime_efi'] == 'NOT_PROVEN'
            and receipt['app_spawn'] == 'NOT_RUN' and receipt['hardware'] == 'NOT_PROVEN',
            'wrong scope for -kernel evidence')
    require(set(receipt['legs']) == {c.name for c in rows}, 'missing or extra matrix rows')
    for c in rows:
        # Derive the path, expectations, counts, order and citations independently
        # of all fields in the supplied JSON. A missing log is not a skip.
        actual = skipped(c) if c.skip else observe(c, read_log(f'signed-{c.name}.log'))
        require(actual == receipt['legs'][c.name], f'{c.name}: receipt does not match evidence')
    return len(rows) - sum(bool(c.skip) for c in rows)


def check_fixtures():
    """Also exercise the real newc mutation code: equal verdicts must not mask a missing delta."""
    from cpio_filter import MODE_REG, MODE_SYMLINK, parse_entries_typed
    smoke = runpy.run_path(str(Path(__file__).with_name('smoke-signed-app.py')))
    helper = b'bin/berry-verify'
    stock = {helper: (b'verify', MODE_REG), b'bin/sigchild': (b'sleeper', MODE_REG),
             b'app/APPDEMO.bap': (b'pinned', MODE_REG), b'bin/link': (b'sigchild', MODE_SYMLINK)}
    pk, sig = bytes(range(32)), b'\xaa' * 64
    fixtures = {}
    for case in cases():
        if case.skip:
            continue
        blob = smoke['fixture'](stock, sig, pk, case)
        items = parse_entries_typed(blob)
        got = {name: (data, mode) for name, data, mode in items}
        require(len(items) == len(got) and all(got.get(name) == item for name, item in stock.items()
                                              if name != helper),
                f'{case.name}: changed unrelated entries')
        fixtures[case.name] = {name: data for name, (data, _) in got.items()}
    require(len({frozenset(d.items()) for d in fixtures.values()}) == len(fixtures), 'duplicate fixture')
    policy = b'etc/load-policy.toml'
    require(policy not in fixtures['absent'] and fixtures['empty'][policy] == b''
            and len(fixtures['oversize'][policy]) == 257
            and fixtures['oversize'][policy].startswith(fixtures['ok'][policy])
            and b'tier = "unknown"' in fixtures['unknown'][policy], 'wrong policy fixture')
    anchor = b'etc/trust-pk'
    for size in (0, 31, 33):
        require(len(fixtures[f'pk-{size}'][anchor]) == size, f'wrong trust-pk length: {size}')
    companion = b'app/APPDEMO.bap.sig'
    require(companion not in fixtures['missing-sig'] and anchor not in fixtures['missing-pk']
            and helper not in fixtures['missing-verify'] and fixtures['timeout'][helper] == b'sleeper'
            and fixtures['locked-ok'][companion] == sig
            and fixtures['locked-bad'][companion] == sig[:-1] + b'\xab',
            'wrong P3 fixture')


def self_test():
    check_fixtures()
    # These bytes never leave memory and do not constitute boot evidence.
    logs, legs = {}, {}
    for c in cases():
        if c.skip:
            legs[c.name] = skipped(c)
            continue
        lines = ['1BerryOS boot test', 'ROOTFS ok src=fwcfg bytes=1', 'STD ok: test', 'ECO ok',
                 'eco: app MMS sig-refused', 'app OTHER up']
        if c.diagnostic:
            lines.append(f'eco: app APPDEMO sig {c.diagnostic}')
        if c.refused:
            lines.append('eco: app APPDEMO sig-refused')
        else:
            lines.append('app APPDEMO gui deferred')
            lines.extend(['APPUI ok n=1'] if c.locked else ['APP ok n=10', 'APPUI ok n=9'])
        raw = ('\r\n'.join(lines + ['FROZEN ok n=1', ''])).encode()
        logs[f'signed-{c.name}.log'] = raw
        legs[c.name] = observe(c, raw)
    base = {'schema': 'berry.signed-app.v1', 'runtime_efi': 'NOT_PROVEN', 'legs': legs,
            'hardware': 'NOT_PROVEN', 'app_spawn': 'NOT_RUN'}
    n = verify(base, logs.__getitem__)
    rejected = 0

    def reject(fn, *args):
        nonlocal rejected
        try:
            fn(*args)
        except ValueError:
            rejected += 1
        else:
            raise AssertionError('mutation passed')

    bad = next(c for c in cases() if c.name == 'locked-bad')
    raw = logs['signed-locked-bad.log']
    diag = b'eco: app APPDEMO sig bad\r\n'
    stop = b'eco: app APPDEMO sig-refused\r\n'
    for old, new in [(diag, b''), (diag, diag * 2), (stop, stop * 2), (stop, b''),
                     (diag + stop, stop + diag), (stop, stop.replace(b'APPDEMO', b'MMS')),
                     (diag, diag.replace(b'bad', b'nopk')), (stop, stop[:-2] + b'X\r\n'),
                     (b'FROZEN ok', b''), (b'ECO ok', b'')]:
        reject(observe, bad, raw.replace(old, new))
    for extra in (b'app APPDEMO up', b'CLICK ok n=1', b'eco: app APPDEMO it 03',
                  b'app APPDEMO gui deferred', b'APP ok n=10', b'eco: app APPDEMO sig ok',
                  b'eco: app APPDEMO content denied', b'KERNEL PANIC'):
        reject(observe, bad, raw + extra + b'\n')
    for c in cases():
        if not c.skip and not c.refused:
            reject(observe, c, logs[f'signed-{c.name}.log'].replace(b'gui deferred', b'sig-refused'))
    for key in ('status', 'policy', 'verdict', 'sig_refused_count', 'sha256', 'log', 'evidence'):
        changed = {**legs, bad.name: {**legs[bad.name], key: 'wrong'}}
        reject(verify, {**base, 'legs': changed}, logs.__getitem__)
    changed = {**logs, 'signed-locked-bad.log': raw + b'other serial output\n'}
    reject(verify, base, changed.__getitem__)
    reject(verify, {**base, 'legs': {**legs, 'dup': legs[bad.name]}}, logs.__getitem__)
    reject(verify, {**base, 'legs': {**legs, bad.name: legs['dup']}}, logs.__getitem__)
    reject(verify, {**base, 'legs': {k: v for k, v in legs.items() if k != 'dup'}}, logs.__getitem__)
    for key in ('runtime_efi', 'app_spawn', 'hardware'):
        reject(verify, {**base, key: 'PASS'}, logs.__getitem__)
    print(f'locked-policy host self-test: {n} synthetic rows, {rejected} mutations rejected; QEMU=NOT_RUN')


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--self-test', action='store_true')
    ap.add_argument('--output', type=Path, default=Path('out/logs/signed-app'))
    ap.add_argument('--policy', choices=('dev', 'product-locked'), help='replay only an explicit CI pair')
    args = ap.parse_args()
    if args.self_test:
        self_test()
        return
    try:
        receipt = json.loads((args.output / 'signed-app.json').read_text(encoding='utf-8'))
        n = verify(receipt, lambda name: (args.output / name).read_bytes(), args.policy)
    except (OSError, KeyError, TypeError, ValueError) as e:
        ap.exit(1, f'locked-policy: {e}\n')
    print(f'locked-policy: {n} QEMU logs verified, {len(receipt["legs"])-n} NOT_RUN; runtime_efi=NOT_PROVEN')


if __name__ == '__main__':
    main()
