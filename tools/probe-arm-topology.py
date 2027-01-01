#!/usr/bin/env python3
"""Bounded, diskless AArch64 boot probe. Not a replacement for rootfs/SMP soak.

Usage: python3 tools/probe-arm-topology.py /path/to/berry-kernel [1 2 4 8]
       python3 tools/probe-arm-topology.py /path/to/lockdep-elf 16 32 --gic 3 --lockdep --observe 35
At 35 s or longer we require two increasing 15 s switch counters after the boot markers.
The caller supplies the ELF. Use only the serial pipe, no temporary disk or logs.
"""
import argparse
from collections import deque
import os
from pathlib import Path
import re
import selectors
import signal
import subprocess
import sys
import time


def bare_markers():
    source = Path(__file__).resolve().with_name('markers.sh')
    raw = subprocess.check_output(['bash', '-c', 'source "$1" || exit; printf "%s\\0" "${MARKERS[@]}"',
                                   'probe', str(source)])
    names = set(raw.decode('ascii').strip('\0').split('\0'))
    if 'ktest done' not in names or 'BerryOS boot' not in names:
        raise RuntimeError('missing canonical bare boot markers')
    return names


def marked(marker, text):
    if marker == 'DEMO ok':
        # Busy-loop letters may prefix serial lines. The other demo names are not this marker.
        return re.search(r'(?<!AI)(?<!M3)DEMO ok', text) is not None
    if marker.endswith('='):
        return re.search(re.escape(marker) + r'[0-9]+', text) is not None
    if marker[-1].isdigit():
        return re.search(re.escape(marker) + r'(?![0-9])', text) is not None
    return marker in text


def verify(stream, cpus, timeout, lockdep, observe=0, capture=None):
    need = bare_markers()
    if lockdep:
        need.add('LOCKDEP selftest ok')
    need.update(['EAS-RAW ok', 'EASPROD-SMP ok n=3', 'AIDEMO ok',
                 'HOTPLUG alarm ok cpu=31/1 timed=2 event=1', 'WAKE capacity ok floor=700 exact/short/cooldown'])
    if cpus > 1:
        need.add('PAR gate on')
    expected = {} if cpus == 1 else {'SMP ok ncores': cpus, 'SGI ok n': cpus - 1, 'SGI2 ok n': cpus - 1}
    seen = {}
    recent = deque(maxlen=16)
    reason = ''
    pending = b''
    deadline = time.monotonic() + timeout
    observing = False
    switches = deque(maxlen=2)
    with selectors.DefaultSelector() as selector:
        selector.register(stream, selectors.EVENT_READ)
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not selector.select(remaining):
                if observing and not reason and time.monotonic() >= deadline:
                    if any(w in pending for w in (b'KERNEL PANIC', b'LOCKDEP VIOLATION', b'FATAL', b'-> fatal')):
                        raise RuntimeError('failure at end of observation window')
                    if observe >= 35:
                        if len(switches) < 2:
                            raise RuntimeError(f'missing scheduler progress: {list(switches)}')
                        print(f'live switches={switches[0]} -> {switches[1]}', flush=True)
                    return seen
                break
            batch = os.read(stream.fileno(), 8192)
            if capture is not None and len(capture) < 512 * 1024:
                capture.extend(batch)
            if not batch:
                reason = reason or 'serial closed before completion'
                break
            rows = (pending + batch).split(b'\n')
            pending = rows.pop()
            if len(pending) > 65536:
                raise RuntimeError('unbounded serial line')
            for row in rows:
                text = row.decode(errors='replace').strip()
                if not reason or len(recent) < recent.maxlen:
                    recent.append(text)
                if not reason and any(word in text for word in ('KERNEL PANIC', 'SMP: FAIL', 'ktest FAIL',
                                                               'LOCKDEP VIOLATION', 'LOCKDEP selftest FAIL', 'FATAL', '-> fatal')):
                    reason = text
                    recent = deque(list(recent)[-8:], maxlen=24)
                    deadline = min(deadline, time.monotonic() + 1)  # freeze the first failure
                if reason:
                    continue
                if observing:
                    sample = re.search(r'switches=(\d+) kl=\d+', text)
                    if sample:
                        count = int(sample[1])
                        if switches and count <= switches[-1]:
                            raise RuntimeError(f'switches did not advance: {switches[-1]} -> {count}')
                        switches.append(count)
                match = re.fullmatch(r'(SMP ok ncores|SGI2? ok n)=(\d+)', text)
                if match:
                    key, count = match.groups()
                    if key in seen or int(count) != expected.get(key):
                        raise RuntimeError(f'unexpected topology/receipt: {text}, expected {expected}, seen {seen}')
                    seen[key] = int(count)
                if 'AIDEMO ok' in text:
                    result = re.search(r'AIDEMO ok: rt1=(\d+) rt2=(\d+) min1=(\d+) min2=(\d+) clamp=64$', text)
                    if not result:
                        raise RuntimeError(f'invalid advisor benchmark or missing policy proof: {text}')
                    rt1, rt2, lo1, lo2 = map(int, result.groups())
                    if not (0 < lo1 <= rt1 and 0 < lo2 <= rt2 and lo2 <= 2 * lo1):
                        raise RuntimeError(f'advisor overhead outside original bound: {text}')
                    print(f'AI floor={lo1}/{lo2} mean={rt1}/{rt2} ticks', flush=True)
                if cpus == 1 and 'PAR gate on' in text:
                    raise RuntimeError('single CPU opted into parallel dispatch')
                need.difference_update([marker for marker in need if marked(marker, text)])
            if not reason and not observing and not need and seen == expected:
                if not observe:
                    return seen
                observing = True
                deadline = time.monotonic() + observe
    print(*recent, sep='\n', file=sys.stderr)
    raise RuntimeError(reason or f'missing markers {sorted(need)}, expected {expected}, got {seen}')


def probe(kernel, cpus, timeout, gic, lockdep, observe=0):
    start = time.monotonic()
    print(f'ARM bare: GICv{gic}, {cpus} CPU(s) lockdep={lockdep} observe={observe}s', flush=True)
    with subprocess.Popen([os.environ.get('QEMU_ARM', 'qemu-system-aarch64'), '-machine', f'virt,gic-version={gic}',
                           '-cpu', 'cortex-a72', '-m', '128M', '-display', 'none', '-monitor', 'none',
                           '-serial', 'stdio', '-smp', str(cpus), '-kernel', str(kernel)],
                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as vm:
        try:
            captured = bytearray()
            evidence = verify(vm.stdout, cpus, timeout, lockdep, observe, capture=captured)
            attempts = [int(cpu) for cpu in re.findall(rb'SMP: cpu_on cpu=(\d+) entry=', captured)]
            if attempts != list(range(1, cpus)):
                raise RuntimeError(f'unexpected CPU_ON requests: {attempts} for {cpus} CPUs')
            evidence['CPU_ON'] = len(attempts)
            started = [int(cpu) for cpu in re.findall(rb'SMP: sec up cpu=(\d+) el=', captured)]
            if sorted(started) != attempts:
                raise RuntimeError(f'secondary entry mismatch: {started} for {attempts}')
            evidence['AP_UP'] = len(started)
            policy = re.findall(rb'(?m)^PERF policy base=\d+ empty=\d+ full=\d+ delta=[\d.]+%', captured)
            for line in policy:
                print(line.decode('ascii'), flush=True)
            if vm.poll() is not None:
                raise RuntimeError('QEMU exited before teardown')
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    print(f'PASS cpus={cpus} markers=bare+EAS {evidence} wall={time.monotonic()-start:.1f}s', flush=True)


def stop(signum, _frame):
    raise SystemExit(128 + signum)


if __name__ == '__main__':
    signal.signal(signal.SIGHUP, stop)
    signal.signal(signal.SIGTERM, stop)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('kernel', type=Path)
    parser.add_argument('cpus', type=int, nargs='*', default=[1, 2, 4])
    parser.add_argument('--timeout', type=int, default=120, help='seconds per boot')
    parser.add_argument('--gic', type=int, choices=(2, 3), default=2, help='virt interrupt controller')
    parser.add_argument('--lockdep', action='store_true', help='require the lockdep self-test marker')
    parser.add_argument('--observe', type=int, default=0, help='continue monitoring serial after markers, in seconds')
    args = parser.parse_args()
    if args.observe < 0:
        parser.error('--observe must be nonnegative')
    limit = 8 if args.gic == 2 else 32
    if not args.kernel.is_file() or min(args.cpus) < 1 or max(args.cpus) > limit or args.timeout < 1:
        parser.error(f'supply a kernel ELF, 1..{limit} GICv{args.gic} CPUs and a positive timeout')
    for count in args.cpus:
        try:
            probe(args.kernel, count, args.timeout, args.gic, args.lockdep, args.observe)
        except RuntimeError as error:
            raise SystemExit(f'FAIL cpus={count}: {error}') from error
