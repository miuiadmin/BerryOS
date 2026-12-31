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


def verify(raw):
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
    rows = []
    received = {}
    timed_rows = 0
    for m in PM.finditer(data, ready, end):
        rows.append((m.start(), *map(int, m.groups()[:6])))
        # Older archives have no receiver timestamp. A withdrawal retains the
        # original receive time, not the clock at the later policy commit.
        if m[7] is not None:
            timed_rows += 1
            stamp, at, rx = int(m[1]), int(m[2]), int(m[7])
            require(stamp <= rx <= at and rx - stamp <= TTL, 'invalid frame receive time')
            require(received.setdefault(stamp, rx) == rx, 'inconsistent frame receive time')
    require(timed_rows in (0, len(rows)), 'mixed frame receive timestamps')
    samples = []
    for m in SAMPLE.finditer(data, ready, end):
        stamp, sample, age, margin, rx_age = map(int, m.groups())
        require(sample >= stamp and age == sample - stamp, 'invalid guest sample age')
        require(margin == max(0, TTL - age), 'invalid guest sample margin')
        require(rx_age <= age, 'guest receive age exceeds sample age')
        samples.append((m.start(), stamp, sample, age, margin, rx_age))
    retries = []
    for m in SAMPLE_RETRY.finditer(data, ready, end):
        retry, stamp, sample, age, margin = map(int, m.groups())
        require(sample >= stamp and age == sample - stamp, 'invalid guest retry age')
        require(margin == max(0, TTL - age), 'invalid guest retry margin')
        retries.append((m.start(), retry, stamp, sample, age, margin))
    retry_stamps = {stamp for _, _, stamp, *_ in retries}
    require(len(rows) == data[ready:end].count(b'BFR PM ') and
            all(a[2] < b[2] for a, b in zip(rows, rows[1:])), 'invalid or duplicate PM receipt')
    # A private send may wake the reader before the producer prints its trace.
    for target, period, done, misses in senders:
        for pos, stamp, at, floor, accepted, rejected, applied in rows:
            if not (stamp == done and 0 <= at - done <= TTL and floor == misses * 128
                    and accepted >= applied >= 1
                    and (rejected == 0 or stamp in retry_stamps)):
                continue
            for pos2, stamp2, release, value, a, r, p in rows:
                if (pos2 > pos and stamp2 == stamp and release > done + TTL and value == 0
                        and (a, r, p) == (accepted, rejected, applied)):
                    receipt = dict(target=target, period=period, done=done, misses=misses,
                                   applied_at=at, floor=floor, released_at=release,
                                   fr=[a, r, p], log_sha256=hashlib.sha256(raw).hexdigest())
                    if stamp in received:
                        rx = received[stamp]
                        receive_age = rx - done
                        commit_lag = at - rx
                        # A host-side schedule is derived exclusively from the
                        # guest clock.  The measured commit lag is the same-run
                        # jitter margin; no wall-clock tolerance is introduced.
                        guest_samples = [s for s in samples if s[1] == stamp]
                        measured_jitter = max(
                            (
                                max(0, row[2] - received.get(row[1], row[2]))
                                for row in rows
                                if row[2] - row[1] <= TTL
                            ),
                            default=0,
                        )
                        require(TTL - receive_age >= measured_jitter,
                                'guest sample margin below measured TCG jitter')
                        before = stamp + TTL
                        after = stamp + TTL
                        receipt.update(
                            received_at=rx,
                            receive_age_ns=receive_age,
                            commit_lag_ns=commit_lag,
                            sampling={
                                'clock': 'guest',
                                'ttl_ns': TTL,
                                'before_ns': before,
                                'after_ns': after,
                                'accepted_margin_ns': TTL - receive_age,
                                'release_over_ttl_ns': release - after,
                                'measured_jitter_ns': measured_jitter,
                                'guest_samples': [
                                    {
                                        'sample_ns': sample,
                                        'age_ns': age,
                                        'margin_ns': margin,
                                        'rx_age_ns': rx_age,
                                    }
                                    for _, _, sample, age, margin, rx_age in guest_samples
                                ],
                                'retry_count': max((retry for _, retry, *_ in retries), default=0),
                                'retry_receipts': [
                                    {
                                        'retry': retry,
                                        'stamp_ns': retry_stamp,
                                        'sample_ns': retry_sample,
                                        'age_ns': retry_age,
                                        'margin_ns': retry_margin,
                                    }
                                    for _, retry, retry_stamp, retry_sample, retry_age, retry_margin in retries
                                ],
                            },
                        )
                    return receipt

    # Report why the captured rows failed without changing the acceptance path.
    stamps = {done: misses for _, _, done, misses in senders}
    matched = [row for row in rows if row[1] in stamps]
    timely = [row for row in matched if 0 <= row[2] - row[1] <= TTL]
    boosts = [row for row in timely if row[3] == stamps[row[1]] * 128
              and row[4] >= row[6] >= 1 and row[5] == 0]
    rejected = max((row[5] for row in matched), default=0)
    detail = ''
    rejection = re.search(rb'BFR REJECT first=(handles|oversize|malformed|replay|future|expired)'
                          rb'(?: stamp=(\d{1,20}) at=(\d{1,20})(?: sample=(\d{1,20}))?)?\n', data[ready:end])
    if rejection:
        reason, stamp, at, sample = rejection.groups()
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
    good = (b'BerryOS boot x\n' + b'\n'.join(BOOT_TESTS) + b'\nFBW ok\nBFR link ready\n'
            b'BFR TX target=100000000 period=16000000 done=160000000 misses=1 sent=1\n'
            b'BFR PM stamp=160000000 at=180000000 floor=128 status=0 fr=1/0/1\n'
            b'BFR SAMPLE stamp=160000000 sample=180000000 age_ns=20000000 margin_ns=230000000 rx_age_ns=15000000 phase=commit\n'
            b'BFR PM stamp=160000000 at=410000001 floor=0 status=0 fr=1/0/1\n'
            b'BFR SAMPLE stamp=160000000 sample=410000001 age_ns=250000001 margin_ns=0 rx_age_ns=15000000 phase=commit\n'
            b'BFR CLIENT target=100000000 done=160000000 token=1\n'
            b'BFR TX target=500000000 period=16000000 done=560000000 misses=1 sent=1\n'
            b'BFR TX target=900000000 period=16000000 done=960000000 misses=1 sent=1\n'
            b'BFR CLIENT target=500000000 done=560000000 token=2\n'
            b'BFR CLIENT target=900000000 done=960000000 token=3\nBFR workload complete\n')
    require(verify(good.replace(b'\n', b'\r\n'))['floor'] == 128, 'valid receipt rejected')
    retry_fixture = good.replace(b'fr=1/0/1', b'fr=1/0/1 rx=175000000')
    retry_receipt = verify(retry_fixture.replace(
        b'BFR CLIENT target=100000000',
        b'BFR SAMPLE RETRY retry=1 stamp=560000000 sample=570000000 age_ns=10000000 '
        b'margin_ns=240000000 phase=guest-clock\nBFR CLIENT target=100000000',
        1,
    ))
    require(retry_receipt['sampling']['retry_count'] == 1,
            'sampling-only retry receipt was not retained')
    timed = good.replace(b'fr=1/0/1', b'fr=1/0/1 rx=175000000')
    receipt = verify(timed)
    require((receipt['receive_age_ns'], receipt['commit_lag_ns']) == (15_000_000, 5_000_000),
            'wrong receive/commit split')
    require('received_at' not in verify(good), 'legacy receipt changed')
    edge = timed.replace(b'rx=175000000', b'rx=410000000').replace(b'at=180000000', b'at=410000000')
    require(verify(edge)['receive_age_ns'] == TTL, 'exact TTL must remain valid')
    for rx in (b'159999999', b'180000001', b'175000001'):
        try:
            verify(timed.replace(b'rx=175000000', b'rx=' + rx, 1))
        except ValueError:
            continue
        raise AssertionError(rx)
    for old, new in [(b'brk recovered', b'brk failed'), (b'user_rogue_ptr', b'guifbd'),
                     (b'FBW ok', b'FBW ok\n=== EXCEPTION'), (b'FBW ok', b'FBW ok\nKERNEL PANIC'),
                     (b'BerryOS boot ', b'BerryOS boot x\nBerryOS boot '), (b'BFR link ready', b''),
                     (b'sent=1', b'sent=0'), (b'floor=128', b'floor=256'), (b'floor=0', b'floor=128'),
                     (b'status=0', b'status=-1'), (b'410000001', b'410000000'), (b'fr=1/0/1', b'fr=0/0/0'),
                     (b'stamp=160000000', b'stamp=160000001'), (b'BFR workload', b'kernel panic'), (b'token=3', b'token=1'),
                     (b'CLIENT target=100000000', b'CLIENT target=100000001'),
                     (b'180000000', b'420000000'), (b'target=100000000', b'target=159999999')]:
        try:
            verify(good.replace(old, new, 1))
        except ValueError:
            continue
        raise AssertionError(old)
    for prefix in (b'BFR TX ', b'BFR PM ', b'BFR workload', b'[exc] brk recovered', b'BFR CLIENT '):
        line = next(row for row in good.splitlines(keepends=True) if row.startswith(prefix))
        try:
            verify(good.replace(line, line * 2))
        except ValueError:
            continue
        raise AssertionError(prefix)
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
        try:
            verify(sample)
        except ValueError as exc:
            require(expected in str(exc), f'wrong frame-link diagnostic: {exc}')
        else:
            raise AssertionError(expected)
    tcg_args = configure_qemu_accel(['qemu-system-aarch64', '-cpu', 'cortex-a72'], 'tcg')
    require(tcg_args[-2:] == ['-icount', 'shift=0,sleep=off'], 'TCG icount missing')
    hvf_args = configure_qemu_accel(['qemu-system-aarch64', '-cpu', 'cortex-a72'], 'hvf')
    require('-icount' not in hvf_args and 'host' in hvf_args, 'HVF must stay native-clock')
    test_cleanup()
    print('frame-link verifier: positive, 26 negative fixtures, guest-clock schedule, 9 diagnostic checks and cleanup passed')


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def verify_archive(raw, facts, commit):
    require(re.fullmatch('[0-9a-f]{40}', commit) and facts['commit'] == commit,
            'checkout differs from receipt')
    banner = re.search(rb'BerryOS boot [^\r\n]*?\(([0-9a-f]{12}) ', raw)
    require(banner and banner[1] == commit[:12].encode(), 'wrong guest banner')
    result = verify(raw)
    require(result == facts['receipt'], 'log digest or receipt mismatch')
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
    try:
        from arm64_accel import configure
    except ImportError:
        command = list(args)
        for option in ('-accel',):
            while option in command:
                index = command.index(option)
                del command[index:min(index + 2, len(command))]
        if actual != 'tcg':
            command = [
                'host' if value == 'cortex-a72' else value
                for value in command
            ]
        command.extend(('-accel', actual))
    else:
        command = configure(args, actual)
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
        facts['receipt'] = verify(raw)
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
