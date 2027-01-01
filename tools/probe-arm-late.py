#!/usr/bin/env python3
"""Boot an isolated instrumented HAL: CPU1 late before HB1, CPU2 late before HB2."""
import os
from pathlib import Path
import selectors
import shutil
import signal
import subprocess as sp
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]


def instrument(tmp):
    shutil.copytree(ROOT / 'arch/aarch64/src', tmp / 'src')
    path = tmp / 'src/smp.rs'
    text = path.read_text()

    def before(anchor, body):
        nonlocal text
        if text.count(anchor) != 1:
            raise RuntimeError('HAL injection site changed: ' + anchor)
        text = text.replace(anchor, body + anchor)

    # Delay the first secondary until CPU3 has frozen its report. Its writes must
    # not change the report the boot CPU is about to read for CPU3.
    before('    "    ldr x26, =SMP_SEC_REPORT",\n', r'''    "    cmp x23, #1",
    "    b.ne .Lfault_skip",
    "    ldr x9, =SMP_HB1",
    "    sub x9, x9, x27",
    ".Lfault_wait:",
    "    ldr x10, [x9, #24]",
    "    cbz x10, .Lfault_wait",
    ".Lfault_skip:",
''')
    before('    SMP_HB2[cpu].store(1, Ordering::Release);', '''    if cpu == 2 {
        while SMP_RELEASE[cpu].load(Ordering::Acquire) != SEC_REJECTED { core::hint::spin_loop(); }
    }
''')
    parked = '            _ => loop { crate::wfi(); },'
    if text.count(parked) != 1:
        raise RuntimeError('missing terminal park')
    text = text.replace(parked, '            _ => { SMP_HB2[cpu].store(77, Ordering::Release); loop { crate::wfi(); } },')
    before('    let r = unsafe { (&raw const SMP_SEC_REPORT[cpu]).read_volatile() };', r'''    if cpu == 3 {
        assert!(wait_secs(3, || SMP_HB1[1].load(Ordering::Acquire) == 1 && SMP_HB2[2].load(Ordering::Acquire) == 77));
        assert_eq!(SMP_HB2[1].load(Ordering::Acquire), 0);
        assert_eq!(online_cpu_mask(), 1);
        assert_eq!(unsafe { (&raw const SMP_SEC_REPORT[1]).read_volatile() }.x0, SEC_COOKIE | 1);
        uart_puts(b"LATE isolated ok\n");
    }
''')
    before('    let secondary_mask = online & !1u32;', r'''    assert_eq!(online, 0b11001);
    for i in 0..5 {
        assert_eq!(unsafe { (&raw const SMP_CPUS[i].present).read() }, ((online >> i) & 1) as u64);
    }
    uart_puts(b"LATE present mask=25\n");
''')
    path.write_text(text)
    wrapper = tmp / 'wrap'
    wrapper.write_text('''#!/usr/bin/env python3
import os, sys
args = sys.argv[1:]
if 'berry_hal_aarch64' in args:
    for i, a in enumerate(args):
        if a.endswith('arch/aarch64/src/lib.rs'):
            args[i] = os.environ['TMPDIR'] + '/src/lib.rs'
os.execvp(args[0], args)
''')
    wrapper.chmod(0o700)
    return wrapper


def probe(kernel, gic):
    args = [os.environ.get('QEMU_ARM', 'qemu-system-aarch64'), '-machine', f'virt,gic-version={gic}',
            '-cpu', 'cortex-a72', '-m', '128M', '-display', 'none', '-monitor', 'none',
            '-serial', 'stdio', '-smp', '5', '-kernel', str(kernel)]
    expected = [b'SMP: FAIL hb timeout cpu=1 ', b'SMP: FAIL hb2 timeout cpu=2',
                b'LATE isolated ok', b'SMP: sec up cpu=3 ', b'SMP: sec up cpu=4 ',
                b'LATE present mask=25', b'SMP ok ncores=3', b'SGI ok n=2', b'SGI2 ok n=2']
    with sp.Popen(args, stdin=sp.DEVNULL, stdout=sp.PIPE, stderr=sp.STDOUT) as vm:
        try:
            log = bytearray()
            end = time.monotonic() + 48
            with selectors.DefaultSelector() as sel:
                sel.register(vm.stdout, selectors.EVENT_READ)
                while len(log) < 512 * 1024 and sel.select(max(0, end - time.monotonic())):
                    data = os.read(vm.stdout.fileno(), 8192)
                    if not data:
                        break
                    log.extend(data)
                    if expected[-1] in log or log.partition(b'KERNEL PANIC')[2].count(b'\n') >= 4:
                        break
            if (not all(log.count(m) == 1 for m in expected) or log.count(b'SMP: FAIL') != 2
                    or b'KERNEL PANIC' in log or b'LOCKDEP VIOLATION' in log):
                raise RuntimeError(log[-1600:].decode(errors='replace'))
            print(f'PASS GICv{gic} delayed HB1=1 HB2=2 online=0,3,4 SGI=2 SGI2=2', flush=True)
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=3)
                except sp.TimeoutExpired:
                    vm.kill()
                    vm.wait()


def stop(sig, _frame):
    raise SystemExit(128 + sig)


if __name__ == '__main__':
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, stop)
    with tempfile.TemporaryDirectory(prefix='bo-late-test.') as name:
        tmp = Path(name).resolve()
        print(tmp, flush=True)
        env = dict(os.environ, TMPDIR=str(tmp), CARGO_TARGET_DIR=str(tmp / 'target'),
                   RUSTC_WRAPPER=str(instrument(tmp)), CARGO_INCREMENTAL='0', CARGO_PROFILE_RELEASE_DEBUG='0')
        sp.run(['cargo', 'build', '-p', 'berry-kernel', '--target', 'aarch64-unknown-none',
                '--release', '--offline', '--locked', '-j2', '-q', '--message-format', 'short', '--features', 'lockdep'],
               cwd=ROOT, env=env, check=True)
        for version in (2, 3):
            probe(tmp / 'target/aarch64-unknown-none/release/berry-kernel', version)
