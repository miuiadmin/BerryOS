#!/usr/bin/env python3
"""Boot an isolated ARM64 EFI diagnostics disk. Never patch the stock artifacts."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
from contextlib import contextmanager
import subprocess as sp
import sys
import tempfile
import time
from typing import NamedTuple

import arm64_accel

ROOT = Path(__file__).resolve().parents[1]
USER = ROOT / 'user'
TARGET = 'aarch64-unknown-linux-musl'
TX = re.compile(rb'BFR TX target=(\d+) period=(\d+) done=(\d+) misses=([1-4]) sent=1\n')
PM = re.compile(rb'BFR PM stamp=(\d+) at=(\d+) floor=(\d+) status=0 fr=(\d+)/(\d+)/(\d+)'
                rb'(?: rx=(\d{1,20}))?\n')
SAMPLE = re.compile(
    rb'BFR SAMPLE stamp=(\d+) sample=(\d+) age_ns=(\d+) margin_ns=(\d+)'
    rb' rx_age_ns=(\d+) phase=commit\n'
)
SAMPLE_RETRY = re.compile(
    rb'BFR SAMPLE RETRY retry=(\d+) stamp=(\d+) sample=(\d+) age_ns=(\d+)'
    rb' margin_ns=(\d+) phase=guest-clock\n'
)
REJECT = re.compile(rb'BFR REJECT first=(handles|oversize|malformed|replay|future|expired)'
                    rb'(?: stamp=(\d{1,20}) at=(\d{1,20})(?: sample=(\d{1,20}))?)?\n')
TTL = 250_000_000
# The debug EFI kernel deliberately executes two fault isolation tests.
BOOT_TESTS = (
    b'[exc] inject brk #0x42', b'=== EXCEPTION: sync (current-EL SPx) ===',
    b'EC=0x000000000000003c (BRK)  ISS=0x0000000000000042',
    b'[exc] brk recovered (eret ok)', b'=== EXCEPTION: sync (from EL0, user) ===',
    b'EC=0x0000000000000024 (D-abort(lower))', b'PC  =0x0000000000001004',
    b'FAR=0x0000000040000000', b"G1.5: kill user task 'user_rogue_ptr'",
    b'G1.5 ok (rogue dead, abuser alive, canaries alive)',
)


def require(ok, message):
    if not ok:
        raise ValueError(message)


class Commit(NamedTuple):
    pos: int
    stamp: int
    at: int
    floor: int
    accepted: int
    rejected: int
    applied: int
    rx: int | None

    @property
    def fr(self):
        return [self.accepted, self.rejected, self.applied]


def verify(raw, *, live=False, legacy_rx=False):
    data = raw.replace(b'\r', b'')
    require(data.count(b'BerryOS boot ') == 1 and data.count(b'BFR link ready') == 1,
            'expected one boot and one private link')
    require(data.count(b'=== EXCEPTION') == 2 and not any(x in data.lower() for x in
            (b'kernel panic', b'ver mix', b'guifbd died', b'berry-power died')),
            'guest fault, restart or mismatched build')
    boot = data.index(b'BerryOS boot ')
    ready = data.index(b'BFR link ready')
    boundary = data.find(b'FBW ok', boot)
    cursor = boot
    for marker in BOOT_TESTS:
        found = data.find(marker, cursor, boundary)
        require(found >= 0, f'missing ordered boot self-test: {marker!r}')
        cursor = found + len(marker)
    end = data.find(b'BFR workload complete', ready)
    require(boot < data.find(b'FBW ok', boot) < ready < end, 'missing framebuffer or gfxdemo evidence')
    clients = [tuple(map(int, row)) for row in re.findall(
        rb'BFR CLIENT target=(\d+) done=(\d+) token=(\d+)\n', data[ready:end])]
    require(len(clients) == 3 and len({c[2] for c in clients}) == 3
            and all(0 < t <= d and token for t, d, token in clients)
            and all(a[1] < b[0] for a, b in zip(clients, clients[1:])), 'bad client callback sequence')
    require(data.count(b'BFR workload complete') == 1 and data.count(b'FBW ok') == 1
            and data.count(b'[exc] brk recovered (eret ok)') == 1, 'duplicate boot or completion')
    senders = [tuple(map(int, m.groups())) for m in TX.finditer(data, ready, end)]
    require(len(senders) == data.count(b'BFR TX ') == data.count(b'BFR CLIENT ') == 3,
            'expected three sends and callbacks')
    for (target, period, done, misses), client in zip(senders, clients, strict=True):
        require((target, done) == client[:2] and period > 0 and done - target >= 60_000_000
                and done - target > period // 2 and misses == 1, 'unmatched or unbudgeted frame')
    rows = [Commit(m.start(), *map(int, m.groups()[:6]), int(m[7]) if m[7] else None)
            for m in PM.finditer(data, ready, end)]
    window = data[ready:end]
    require(len(rows) == window.count(b'BFR PM') and
            all(a.at < b.at and a.stamp <= b.stamp for a, b in zip(rows, rows[1:])),
            'invalid or duplicate PM receipt')
    timed = sum(row.rx is not None for row in rows)
    require(timed in (0, len(rows)), 'mixed frame receive timestamps')
    samples = list(SAMPLE.finditer(data, ready, end))
    retries = list(SAMPLE_RETRY.finditer(data, ready, end))
    rejects = list(REJECT.finditer(data, ready, end))
    require(len(samples) + len(retries) == window.count(b'BFR SAMPLE'), 'malformed guest sample')
    require(len(rejects) == window.count(b'BFR REJECT'), 'malformed or additional rejection')

    # A private send may wake PM before TX is printed. Correlate by completion
    # time and FIFO order, not by the interleaving of different writers.
    order = {done: i for i, (_, _, done, _) in enumerate(senders, 1)}
    rejected = max((row.rejected for row in rows), default=0)
    if not rows or rejected > 1 or len(retries) != rejected or len(rejects) != rejected:
        correlation_error(senders, rows, rejects)
    retry_receipts = []
    expired = rejected_at = retry_stamp = retry_rx = None
    if rejected:
        reject, retry = rejects[0], retries[0]
        require(reject[1] == b'expired' and reject[4] and reject.start() < retry.start(),
                'retry without a timed first expiry')
        expired, rejected_at, util = map(int, reject.groups()[1:])
        ordinal, retry_stamp, retry_rx, age, margin = map(int, retry.groups())
        require(ordinal == 1 and expired in order and order.get(retry_stamp) == order[expired] + 1
                and rejected_at > expired + TTL and 0 < util <= rejected_at <= retry_rx
                and 0 <= age == retry_rx - retry_stamp <= TTL and margin == TTL - age,
                'unrelated or invalid sampling retry')
        retry_receipts.append(dict(retry=ordinal, stamp_ns=retry_stamp, sample_ns=retry_rx,
                                   age_ns=age, margin_ns=margin))

    # Validate *every* PM write before selecting a pair. The counters are
    # cumulative; one expired packet cannot excuse an unrelated rejection.
    received = {}
    applied = 0
    boosts = []
    for row in rows:
        applied += int(row.floor != 0)
        if (row.stamp not in order or row.stamp == expired
                or row.accepted != order[row.stamp] - int(expired is not None and row.stamp > expired)
                or row.rejected != int(rejected_at is not None and row.at >= rejected_at)
                or row.applied != applied or row.applied > row.accepted):
            correlation_error(senders, rows, rejects)
        if row.rx is not None:
            require(row.stamp <= row.rx <= min(row.at, row.stamp + TTL), 'invalid frame receive time')
            require(received.setdefault(row.stamp, row.rx) == row.rx, 'inconsistent frame receive time')
        if row.floor:
            if not (0 <= row.at - row.stamp <= TTL and row.floor == senders[order[row.stamp] - 1][3] * 128):
                correlation_error(senders, rows, rejects)
            boosts.append(row)

    # A later zero reassertion must not replace the actual withdrawal.
    pair = next(((b, w) for b, w in zip(rows, rows[1:])
                 if b.floor and not w.floor and w.stamp == b.stamp and w.fr == b.fr
                 and w.at > b.stamp + TTL
                 and (not rejected or (b.stamp == retry_stamp and b.rejected == 1
                                       and b.rx == retry_rx and retries[0].start() < w.pos))), None)
    if not pair:
        correlation_error(senders, rows, rejects)
    boost, withdrawal = pair
    target, period, done, misses = senders[order[boost.stamp] - 1]
    receipt = dict(target=target, period=period, done=done, misses=misses,
                   applied_at=boost.at, floor=boost.floor, released_at=withdrawal.at,
                   fr=boost.fr, log_sha256=hashlib.sha256(raw).hexdigest())
    if timed:
        receipt.update(received_at=boost.rx, receive_age_ns=boost.rx - done,
                       commit_lag_ns=boost.at - boost.rx)
    if not live and not samples and not rejected and (not timed or legacy_rx):
        return receipt  # Pre-SAMPLE archives only; never the live smoke gate.

    require(timed and len(samples) == len(rows), 'missing or extra PM sample')
    guest_samples = []
    for i, (row, match) in enumerate(zip(rows, samples, strict=True)):
        stamp, sample, age, margin, rx_age = map(int, match.groups())
        next_pm = rows[i + 1].pos if i + 1 < len(rows) else end
        require(row.pos < match.start() < next_pm and (stamp, sample) == (row.stamp, row.at)
                and age == sample - stamp and margin == max(0, TTL - age)
                and rx_age == row.rx - stamp, 'guest sample does not match PM receipt')
        if stamp == done:
            guest_samples.append(dict(sample_ns=sample, age_ns=age, margin_ns=margin, rx_age_ns=rx_age))

    # Only successful, timely boosts measure rx -> ACK lag. A withdrawal
    # intentionally retains the old rx and is not another jitter observation.
    jitter = max(b.at - b.rx for b in boosts)
    require(not live or jitter > 0, 'no measurable guest receive-to-commit interval')
    require(all(b.stamp + TTL - b.rx >= jitter for b in boosts),
            'guest sample margin below measured jitter')
    deadline = done + TTL
    receipt['sampling'] = dict(
        clock='guest', ttl_ns=TTL, deadline_ns=deadline,
        before_ns=boost.at, after_ns=withdrawal.at,
        accepted_margin_ns=deadline - boost.rx, release_over_ttl_ns=withdrawal.at - deadline,
        measured_jitter_ns=jitter, guest_samples=guest_samples,
        retry_count=len(retry_receipts), retry_receipts=retry_receipts,
    )
    return receipt


def correlation_error(senders, rows, rejects):
    stamps = {done: misses for _, _, done, misses in senders}
    matched = [row for row in rows if row.stamp in stamps]
    timely = [row for row in matched if 0 <= row.at - row.stamp <= TTL]
    boosts = [row for row in timely if row.floor == stamps[row.stamp] * 128
              and row.accepted >= row.applied >= 1 and row.rejected == 0]
    rejected = max((row.rejected for row in matched), default=0)
    detail = ''
    if rejects:
        reason, stamp, at, sample = rejects[0].groups()
        detail = f' first_reject={reason.decode()}'
        if reason == b'expired' and stamp is not None and int(stamp) in stamps:
            age = int(at) - int(stamp)
            if age > TTL:
                detail += f' stamp={int(stamp)} age_ns={age} over_ttl_ns={age - TTL}'
                # The existing util sample precedes drain. Only split the age
                # if the sample lies inside this frame's measured interval.
                if sample is not None and int(stamp) <= int(sample) <= int(at):
                    detail += (f' to_sample_ns={int(sample) - int(stamp)}'
                               f' sample_to_rx_ns={int(at) - int(sample)}')
    raise ValueError('no correlated successful boost and expired withdrawal: '
                     f'sends={len(senders)} pm={len(rows)} matched={len(matched)} '
                     f'timely={len(timely)} boosts={len(boosts)} max_rejected={rejected}{detail}')


def self_test():
    commit = '0123456789' * 4
    good = (b'BerryOS boot x (012345678901 test)\n' + b'\n'.join(BOOT_TESTS) + b'\nFBW ok\nBFR link ready\n'
            b'BFR TX target=100000000 period=16000000 done=160000000 misses=1 sent=1\n'
            b'BFR PM stamp=160000000 at=180000000 floor=128 status=0 fr=1/0/1\n'
            b'BFR PM stamp=160000000 at=410000001 floor=0 status=0 fr=1/0/1\n'
            b'BFR CLIENT target=100000000 done=160000000 token=1\n'
            b'BFR TX target=500000000 period=16000000 done=560000000 misses=1 sent=1\n'
            b'BFR TX target=900000000 period=16000000 done=960000000 misses=1 sent=1\n'
            b'BFR CLIENT target=500000000 done=560000000 token=2\n'
            b'BFR CLIENT target=900000000 done=960000000 token=3\nBFR workload complete\n')
    def pair(stamp, rx, ack, release, fr, marker=b''):
        def write(at, floor):
            age = at - stamp
            return (f'BFR PM stamp={stamp} at={at} floor={floor} status=0 fr={fr} rx={rx}\n'
                    f'BFR SAMPLE stamp={stamp} sample={at} age_ns={age} margin_ns={max(0, TTL-age)} '
                    f'rx_age_ns={rx-stamp} phase=commit\n').encode()
        return write(ack, 128) + marker + write(release, 0)

    negative = 0

    def deny(raw, message='', *, facts=None):
        nonlocal negative
        try:
            if facts is None:
                verify(raw, live=True)
            else:
                verify_archive(raw, facts, commit)
        except ValueError as exc:
            require(message in str(exc), f'wrong frame-link diagnostic: {exc}')
            negative += 1
        else:
            raise AssertionError(f'accepted mutation: {raw!r}')

    legacy_pair = b''.join(m[0] for m in PM.finditer(good))
    first = pair(160000000, 175000000, 180000000, 410000001, '1/0/1')
    timed = good.replace(legacy_pair, first)
    receipt = verify(timed, live=True)
    sampling = receipt['sampling']
    require((receipt['receive_age_ns'], receipt['commit_lag_ns'], sampling['measured_jitter_ns'])
            == (15_000_000, 5_000_000, 5_000_000), 'wrong receive/commit split')
    require((sampling['before_ns'], sampling['deadline_ns'], sampling['after_ns'])
            == (180000000, 410000000, 410000001) and sampling['retry_count'] == 0,
            'expected observed samples on either side of the TTL boundary')
    require(verify(timed.replace(b'\n', b'\r\n'), live=True)['floor'] == 128, 'valid receipt rejected')
    edge = pair(160000000, 409999999, 410000000, 410000001, '1/0/1')
    require(verify(timed.replace(first, edge), live=True)['applied_at'] == 410000000,
            'an ACK exactly at TTL must remain valid')

    # Validate pre-rx, rx-only and original same-deadline archives, including
    # the digest. Missing all samples must not downgrade a live invocation.
    require('received_at' not in verify_archive(good, dict(commit=commit, receipt=verify(good)), commit),
            'legacy receipt changed')
    rx_only = SAMPLE.sub(b'', timed)
    old = receipt.copy()
    del old['sampling']
    old['log_sha256'] = hashlib.sha256(rx_only).hexdigest()
    require(verify_archive(rx_only, dict(commit=commit, receipt=old), commit) == old, 'rx-only archive')
    zero_lag = timed.replace(first, pair(160000000, 410000000, 410000000, 410000001, '1/0/1'))
    old = verify(zero_lag)
    require(old['receive_age_ns'] == TTL, 'exact TTL must remain valid')
    del old['sampling']['deadline_ns']
    old['sampling'].update(before_ns=410000000, after_ns=410000000)
    archive = dict(commit=commit, receipt=old, guest_clock='icount-shift=0,sleep=off')
    require(verify_archive(zero_lag, archive, commit)['sampling']['after_ns'] == 410000001,
            'historical deadline fields lost the actual ACK times')
    deny(zero_lag + b'\n', 'digest', facts=archive)
    deny(zero_lag, 'no measurable')
    deny(good)
    deny(rx_only)
    require(verify_archive(timed, dict(commit=commit, receipt=receipt), commit) == receipt,
            'current archive recheck failed')

    tx3 = b'BFR TX target=900000000'
    second = pair(560000000, 570000000, 586000000, 810000001, '2/0/2')
    two = timed.replace(tx3, second + tx3)
    require(verify(two, live=True)['sampling']['measured_jitter_ns'] == 16000000,
            'guest jitter must include other boosts but not withdrawals')
    deny(two.replace(first, edge), 'below measured jitter')
    deny(two.replace(b'fr=2/0/2', b'fr=2/1/2'))  # an earlier clean pair cannot mask this
    deny(two.replace(b'at=586000000 floor=128 status=0', b'at=586000000 floor=128 status=-1'))
    deny(two.replace(tx3, b'BFR PM skipped=stale stamp=960000000\n' + tx3))
    early = pair(160000000, 175000000, 180000000, 410000000, '1/0/1')
    deny(timed.replace(first, early + first[first.index(b'BFR PM', 1):]))

    reject = b'BFR REJECT first=expired stamp=160000000 at=410000001 sample=410000000\n'
    retry = (b'BFR SAMPLE RETRY retry=1 stamp=560000000 sample=570000000 age_ns=10000000 '
             b'margin_ns=240000000 phase=guest-clock\n')
    retried = pair(560000000, 570000000, 586000000, 810000001, '1/1/1', retry)
    recovered = timed.replace(first, reject).replace(tx3, retried + tx3)
    result = verify(recovered, live=True)
    require(result['done'] == 560000000 and result['fr'] == [1, 1, 1]
            and result['sampling']['retry_count'] == 1
            and result['sampling']['retry_receipts'][0]['sample_ns'] == result['received_at'],
            'retry must name the next actual receive and successful pair')
    third = pair(960000000, 970000000, 979000000, 1210000001, '2/1/2')
    require(verify(recovered.replace(b'BFR workload', third + b'BFR workload'), live=True)['done']
            == 560000000, 'later cumulative counters lost the actual retry')
    # The rejection can be logged before TX, or after PM if in the same drain.
    require(verify(recovered.replace(reject, b'').replace(retry, reject + retry), live=True)['fr']
            == [1, 1, 1], 'same-drain retry was lost')
    deny(timed.replace(tx3, retry + tx3))  # previous orphan-retry fixture
    for bad in [
        recovered.replace(reject, b''), recovered.replace(retry, b''),
        recovered.replace(retry, retry * 2), recovered.replace(reject, reject * 2),
        recovered.replace(tx3, b'BFR REJECT total=2\n' + tx3),
        recovered.replace(b'first=expired', b'first=replay'),
        recovered.replace(b'first=expired stamp=160000000', b'first=expired stamp=159999999'),
        recovered.replace(b'at=410000001', b'at=410000000'),
        recovered.replace(b'at=410000001', b'at=570000001'),
        recovered.replace(b' sample=410000000', b''),
        recovered.replace(b' sample=410000000', b' sample=410000002'),
        recovered.replace(b'retry=1', b'retry=2'),
        recovered.replace(b'phase=guest-clock', b'phase=wrong'),
        recovered.replace(b'retry=1 stamp=560000000', b'retry=1 stamp=960000000'),
        recovered.replace(b'sample=570000000 age_ns=10000000 margin_ns=240000000',
                          b'sample=571000000 age_ns=11000000 margin_ns=239000000'),
        recovered.replace(b'fr=1/1/1', b'fr=1/2/1'),
        recovered.replace(b'fr=1/1/1', b'fr=1/0/1'),
        recovered.replace(b'fr=1/1/1', b'fr=2/1/1'),
        recovered.replace(retry, b'').replace(tx3, retry + tx3),
        recovered.replace(reject, b'').replace(retry, retry + reject),
    ]:
        deny(bad)

    sample = SAMPLE.search(timed)[0]
    for bad in [
        timed.replace(sample, b''), timed.replace(sample, sample * 2),
        timed.replace(b'phase=commit', b'phase=bad', 1),
        timed.replace(b'rx_age_ns=15000000', b'rx_age_ns=14000000'),
        timed.replace(b'age_ns=20000000', b'age_ns=19999999'),
        timed.replace(b'margin_ns=230000000', b'margin_ns=230000001'),
        timed.replace(b'sample=180000000 age_ns=20000000 margin_ns=230000000',
                      b'sample=181000000 age_ns=21000000 margin_ns=229000000'),
        timed.replace(b'SAMPLE stamp=160000000', b'SAMPLE stamp=560000000', 1),
        timed.replace(sample, b'').replace(first.splitlines()[0], sample + first.splitlines()[0]),
        timed.replace(b' rx=175000000', b''),
    ]:
        deny(bad)
    for rx in (b'159999999', b'180000001', b'175000001'):
        deny(timed.replace(b'rx=175000000', b'rx=' + rx, 1))
    for old, new in [(b'brk recovered', b'brk failed'), (b'user_rogue_ptr', b'guifbd'),
                     (b'FBW ok', b'FBW ok\n=== EXCEPTION'), (b'FBW ok', b'FBW ok\nKERNEL PANIC'),
                     (b'BerryOS boot ', b'BerryOS boot x\nBerryOS boot '), (b'BFR link ready', b''),
                     (b'sent=1', b'sent=0'), (b'floor=128', b'floor=256'), (b'floor=0', b'floor=128'),
                     (b'status=0', b'status=-1'), (b'410000001', b'410000000'), (b'fr=1/0/1', b'fr=0/0/0'),
                     (b'stamp=160000000', b'stamp=160000001'), (b'BFR workload', b'kernel panic'), (b'token=3', b'token=1'),
                     (b'CLIENT target=100000000', b'CLIENT target=100000001'),
                     (b'180000000', b'420000000'), (b'target=100000000', b'target=159999999')]:
        deny(timed.replace(old, new, 1))
    for prefix in (b'BFR TX ', b'BFR PM ', b'BFR workload', b'[exc] brk recovered', b'BFR CLIENT '):
        line = next(row for row in timed.splitlines(keepends=True) if row.startswith(prefix))
        deny(timed.replace(line, line * 2))
    no_pm = b''.join(line for line in good.splitlines(keepends=True) if not line.startswith(b'BFR PM '))
    # A rejection can be traced before the producer prints TX. Old archives
    # have no timestamps and must still produce a useful failure message.
    def rejected_before_tx(line):
        return no_pm.replace(b'BFR TX ', line + b'\nBFR TX ', 1)

    for sample, expected in [
        (rejected_before_tx(b'BFR REJECT first=expired stamp=160000000 at=410000001'),
         'first_reject=expired stamp=160000000 age_ns=250000001 over_ttl_ns=1'),
        (rejected_before_tx(b'BFR REJECT first=expired stamp=160000000 at=410000001 sample=400000000'),
         'to_sample_ns=240000000 sample_to_rx_ns=10000001'),
        (rejected_before_tx(b'BFR REJECT first=expired'), 'first_reject=expired'),
        (rejected_before_tx(b'BFR REJECT first=replay'), 'first_reject=replay'),
        (timed.replace(b' rx=175000000', b'', 1), 'mixed frame receive timestamps'),
        (no_pm, 'sends=3 pm=0 matched=0 timely=0 boosts=0 max_rejected=0'),
        (good.replace(b'fr=1/0/1', b'fr=1/2/1'), 'timely=1 boosts=0 max_rejected=2'),
        (good.replace(b'at=180000000', b'at=410000001').replace(
            b'at=410000001 floor=0', b'at=410000002 floor=0'), 'matched=2 timely=0 boosts=0'),
        (good.replace(b'floor=0', b'floor=128'), 'timely=1 boosts=1 max_rejected=0'),
    ]:
        deny(sample, expected)
    stale = ['qemu-system-aarch64', '-cpu', 'host', '-accel', 'hvf', '-icount', 'shift=1',
             '-fw_cfg', 'name=opt/berry/accel,string=hvf']
    tcg_args = configure_qemu_accel(stale, 'tcg')
    require(tcg_args == ['qemu-system-aarch64', '-cpu', 'cortex-a72', '-accel', 'tcg',
                         '-icount', 'shift=0,sleep=off'], 'invalid TCG clock or fw_cfg')
    for hardware in ('hvf', 'kvm'):
        require(configure_qemu_accel(tcg_args, hardware) == [
            'qemu-system-aarch64', '-cpu', 'host', '-accel', hardware,
            '-fw_cfg', f'name=opt/berry/accel,string={hardware}',
        ], f'invalid {hardware} native-clock or fw_cfg')
    test_cleanup()
    print(f'frame-link verifier: positive, {negative} negative fixtures (including 9 diagnostics), '
          'guest-clock schedule, retry correlation, archives, TCG/HVF/KVM and cleanup passed')


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def verify_archive(raw, facts, commit):
    require(re.fullmatch('[0-9a-f]{40}', commit) and facts['commit'] == commit,
            'checkout differs from receipt')
    banner = re.search(rb'BerryOS boot [^\r\n]*?\(([0-9a-f]{12}) ', raw)
    require(banner and banner[1] == commit[:12].encode(), 'wrong guest banner')
    expected = facts['receipt']
    # Older signed-off logs either predate SAMPLE or used the TTL deadline
    # twice. Compare the exact historical shape, never skip raw verification.
    legacy_rx = 'sampling' not in expected and 'guest_clock' not in facts
    legacy_bounds = 'sampling' in expected and 'deadline_ns' not in expected['sampling']
    result = verify(raw, live=not (legacy_rx or legacy_bounds), legacy_rx=legacy_rx)
    comparable = result
    if legacy_bounds and 'sampling' in result:
        sampling = result['sampling'].copy()
        deadline = sampling.pop('deadline_ns')
        sampling.update(before_ns=deadline, after_ns=deadline)
        comparable = dict(result, sampling=sampling)
    require(comparable == expected, 'log digest or receipt mismatch')
    return result


@contextmanager
def child(cmd, **kwargs):
    # Only signal the process group we started, never other QEMU/Cargo jobs.
    proc = sp.Popen(cmd, start_new_session=True, **kwargs)
    try:
        yield proc
    finally:
        if proc.poll() is None:
            try:
                os.killpg(proc.pid, signal.SIGTERM)
                proc.wait(timeout=8)
            except ProcessLookupError:
                proc.wait()
            except sp.TimeoutExpired:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                proc.wait()


def checked(cmd, **kwargs):
    with child(cmd, **kwargs) as proc:
        status = proc.wait()
        if status:
            raise sp.CalledProcessError(status, cmd)


def interrupted(signum, _frame):
    for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(sig, signal.SIG_IGN)
    raise SystemExit(128 + signum)


def test_cleanup():
    saved = {sig: signal.getsignal(sig) for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT)}
    try:
        with tempfile.TemporaryDirectory() as td:
            with child([sys.executable, '-c', 'import signal; signal.pause()']) as proc:
                signal.signal(signal.SIGTERM, interrupted)
                signal.raise_signal(signal.SIGTERM)
                raise AssertionError('SIGTERM was ignored')
    except SystemExit as exc:
        require(exc.code == 143 and proc.poll() is not None and not Path(td).exists(),
                'interrupted probe left a child or directory')
    finally:
        for sig, handler in saved.items():
            signal.signal(sig, handler)


def build(tmp):
    from mkapp import _cpio_entries_typed
    host = sp.check_output(['rustc', '--print', 'host-tuple'], text=True).strip()
    kernel = Path(sp.check_output(['bash', 'tools/paths.sh', 'kernel'], text=True).strip()).resolve()
    recipe = (ROOT / 'tools/rootfs-manifest.toml').read_text()
    base = ROOT / 'rootfs.cpio'
    expected = {}
    flags = f'-C linker={ROOT}/tools/berry-ld -C linker-flavor=ld.lld -C link-arg=-zmax-page-size=4096'
    # The regular host suite omits the probe-only receive timestamps. Reuse the
    # disposable target that is removed before starting QEMU.
    checked(['cargo', 'test', '--locked', '--lib', '--target', host, '--features', 'frame-probe',
             '--manifest-path', 'bins/berry-power/Cargo.toml', 'feedback::tests'], cwd=USER,
            env=dict(os.environ, CARGO_TARGET_DIR=str(tmp/'target')))
    for name in ('guifbd', 'berry-power', 'gfxdemo'):
        checked(['cargo', 'build', '--locked', '--release', '--target', TARGET, '--features', 'frame-probe',
                '--manifest-path', f'bins/{name}/Cargo.toml'], cwd=USER,
               env=dict(os.environ, CARGO_TARGET_DIR=str(tmp/'target'), RUSTFLAGS=flags))
        slot = f'cargo-target/{TARGET}/release/{name}'
        elf = tmp/'target'/TARGET/'release'/name
        require(recipe.count(slot) == 1, 'unexpected manifest slot')
        recipe = recipe.replace(slot, elf.relative_to(USER).as_posix())
        expected['bin/'+name] = digest(elf)
    manifest = tmp/'manifest.toml'
    manifest.write_text(recipe)
    initrd = tmp/'probe.cpio'
    checked([ROOT/'tools/mkcpio/cargo-target'/host/'release/mkcpio', initrd, '--manifest', manifest],
           cwd=USER)

    def catalog(path):
        entries = list(_cpio_entries_typed(path.read_bytes()))
        out = {k.decode(): (mode, hashlib.sha256(data).hexdigest()) for k, mode, data in entries}
        require(len(entries) == len(out), 'duplicate cpio entry')
        return out

    before, after = catalog(base), catalog(initrd)
    require(before.keys() == after.keys() and {k for k in before if before[k] != after[k]} == set(expected),
            'diagnostic archive must change exactly two services and the diagnostic client')
    for k, sha in expected.items():
        require(after[k] == (before[k][0], sha), 'wrong probe or file mode')
    checked(['cargo', 'build', '--release', '--manifest-path', 'tools/mkimage/Cargo.toml', '--target', host],
           env=dict(os.environ, CARGO_TARGET_DIR=str(tmp/'mkimage')))
    disk = tmp/'diagnostic.img'
    checked([tmp/'mkimage'/host/'release/mkimage', disk, '--efi', 'bootloader/berryboot/out/BERRYBOOT.EFI',
            '--hello', 'bootloader/berryboot/hello.txt', '--kernel', kernel, '--initrd', initrd,
            '--size-mib', '96'])
    return disk, dict(kernel=digest(kernel), base=digest(base), initrd=digest(initrd),
                      disk=digest(disk), services=expected)


def configure_qemu_accel(args, accelerator):
    """Apply one ARM64 accelerator and guest-clock policy to a QEMU argv."""
    actual = (accelerator or 'tcg').strip().lower()
    require(actual in {'tcg', 'hvf', 'kvm'}, f'unsupported accelerator {actual}')
    command = arm64_accel.configure(args, actual)
    while '-icount' in command:
        index = command.index('-icount')
        del command[index:index + 2]
    if actual == 'tcg':
        # TCG guest time is instruction-driven; host load no longer changes the
        # 250ms verdict.  HVF/KVM do not accept -icount and stay NOT_RUN for
        # this deterministic leg unless explicitly requested by the operator.
        command.extend(('-icount', 'shift=0,sleep=off'))
    return command


def run(out, accelerator='tcg'):
    for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(sig, interrupted)
    qemu = shutil.which('qemu-system-aarch64')
    require(qemu, 'missing QEMU')
    default = Path(qemu).resolve().parents[1]/'share/qemu/edk2-aarch64-code.fd'
    firmware = Path(os.environ.get('AAVMF_CODE', default))
    require(firmware.is_file(), f'missing {firmware}')
    out.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(prefix='frame-probe-', dir=USER/'userbins') as td:
        tmp = Path(td)
        disk, facts = build(tmp)
        # Release compiler outputs before allocating the firmware variable store.
        for generated in ('target', 'mkimage'):
            shutil.rmtree(tmp/generated)
        (tmp/'probe.cpio').unlink()
        facts.update(commit=sp.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip(), firmware=digest(firmware))
        checked([sys.executable, 'tools/mkvars.py', tmp/'vars.fd'])
        log = out/'serial.log'
        args = [qemu, '-machine', 'virt', '-cpu', 'cortex-a72', '-m', '256M', '-display', 'none',
                '-monitor', 'none', '-serial', 'stdio', '-no-reboot', '-pflash', firmware,
                '-pflash', tmp/'vars.fd', '-drive', f'if=none,file={disk},format=raw,id=bb,snapshot=on',
                '-device', 'qemu-xhci', '-device', 'usb-storage,drive=bb', '-device', 'ramfb']
        args = configure_qemu_accel(args, accelerator)
        with log.open('xb') as stream, child(args, stdin=sp.DEVNULL, stdout=stream, stderr=sp.STDOUT) as proc:
            deadline = time.monotonic() + 360
            while True:
                require(proc.poll() is None, 'guest exited before controlled shutdown')
                require(time.monotonic() < deadline, 'frame probe timeout')
                require(log.stat().st_size <= 8 * 1024**2, 'serial trace exceeds 8 MiB')
                if b'BFR workload complete\n' in log.read_bytes().replace(b'\r', b''):
                    require(proc.poll() is None, 'guest died at completion')
                    break
                time.sleep(0.5)
        raw = log.read_bytes()
        facts['receipt'] = verify(raw, live=True)
        facts['accel'] = accelerator
        facts['guest_clock'] = 'icount-shift=0,sleep=off' if accelerator == 'tcg' else 'native'
        require('received_at' in facts['receipt'], 'missing frame receive timestamp')
        verify_archive(raw, facts, facts['commit'])
        (out/'receipt.json').write_text(json.dumps(facts, sort_keys=True, indent=2)+'\n')
        print(json.dumps(facts, sort_keys=True))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument('--self-test', action='store_true')
    group.add_argument('--verify', type=Path)
    parser.add_argument('--output', type=Path, default=ROOT/'out/logs/frame-link')
    parser.add_argument('--accel', choices=('tcg', 'hvf', 'kvm'), default='tcg')
    parser.add_argument('--receipt', type=Path)
    parser.add_argument('--commit')
    args = parser.parse_args()
    if (args.receipt or args.commit) and not (args.verify and args.receipt and args.commit):
        parser.error('--receipt and --commit require each other and --verify')
    if args.self_test:
        self_test()
    elif args.verify:
        raw = args.verify.read_bytes()
        result = verify_archive(raw, json.loads(args.receipt.read_bytes()), args.commit) if args.receipt else verify(raw)
        print(json.dumps(result, sort_keys=True))
    else:
        run(args.output, args.accel)
