#!/usr/bin/env python3
"""Exercise the real CLI and offline verifier on a disposable Unix console."""
import argparse
import json
from pathlib import Path
import re
import runpy
import socket
import subprocess
import tempfile


def self_test():
    smoke = runpy.run_path(str(Path(__file__).with_name('smoke-test-plan.py')))
    cli = smoke['build_cli']()
    with tempfile.TemporaryDirectory(prefix='berry-plan-', dir='/tmp') as tmp:
        run = Path(tmp)
        plan = run / 'host.yaml'
        receipt = run / 'receipt.json'
        log = run / 'serial.log'
        fixture = (smoke['PLANS'] / 'desktop-fail.v1.yaml').read_text()
        command = [cli, 'test', 'plan']
        live = [*command, plan, '--console', run]
        verify = [*command, '--verify', receipt]

        def check(args, expected):
            result = subprocess.run(args, capture_output=True, timeout=12)
            assert result.returncode == expected, (args, result)
            return result.stdout

        # Invalid plans must fail before even trying to open a serial socket.
        stable = (smoke['PLANS'] / 'desktop-smoke.v1.yaml').read_text()
        for budget in (1, 119, 120):
            plan.write_text(stable.replace('stable: true}\n    timeout_ms: 10000',
                                           'stable: true}\n    timeout_ms: ' + str(budget)))
            check(live, 7)
            assert not (run / 'console.lock').exists()
        for old, new in [('v1', 'v2'), ('kind: shell', 'kind: exec'),
                         ('must-not-run', 'wrong-architecture'), ('assert:', 'expect:'),
                         ('target: uname', 'target: uname;echo'), ('timeout_ms: 15000', 'timeout_ms: 0')]:
            plan.write_text(fixture.replace(old, new))
            check(live, 7)
            assert not (run / 'console.lock').exists()
        check(verify, 6)  # missing receipt
        plan.write_text(fixture)
        log.write_text('bsh> ')
        check(live, 7)  # ordinary guest, no debug gift
        log.write_text('bsh: berry.test-plan.v1 ready\n')
        with socket.socket(socket.AF_UNIX) as listener:
            listener.bind(str(run / 'serial.sock'))
            listener.listen()
            listener.settimeout(5)
            for mode in ('stale-gate', 'missing-exit', 'fail', 'pass'):
                if mode == 'pass':
                    plan.write_text(fixture.replace('x86_64', 'aarch64').split('  - id: must-not-run')[0])
                with subprocess.Popen(live, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
                    conn, _ = listener.accept()
                    with conn, conn.makefile('rb') as uart:
                        conn.settimeout(5)
                        probe = uart.readline()
                        nonce = re.fullmatch(rb'#test-plan ([0-9a-f]{16})\n', probe)[1]
                        ack = nonce if mode != 'stale-gate' else b'old'
                        conn.sendall(probe + b'bsh: berry.test-plan.v1 debug ' + ack + b'\n')
                        if mode != 'stale-gate':
                            sent = uart.readline()
                            matched = re.fullmatch(rb'echo (start-[\w-]+);uname *;echo (end-[\w-]+)\$\?\n', sent)
                            assert matched, (mode, 'unexpected console command', sent)
                            start, end = matched.groups()
                            conn.sendall(sent + start + b'\nBerryOS aarch64 0.2.1\n')
                            if mode != 'missing-exit':
                                conn.sendall(end + b'0\n')
                                # Neither the failure nor the one-step pass may issue another command.
                                assert not uart.readline()
                    out, err = proc.communicate(timeout=5)
                    if mode == 'stale-gate':
                        assert proc.returncode != 0 and not out, (out, err)
                        continue
                    code = 0 if mode == 'pass' else 8
                    result = json.loads(out)
                    assert proc.returncode == code and len(result['steps']) == 1, (result, err)
                    assert result['failed_step'] == (None if not code else 'wrong-architecture')
                    receipt.write_bytes(out)
                    assert json.loads(check(verify, code)) == result
                    result['steps'][0]['evidence']['lines'] = ['forged']
                    receipt.write_text(json.dumps(result))
                    check(verify, 7)
    print('PASS test-plan: YAML mutations, debug gate, bsh, fail-fast, missing and modified receipts')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true', required=True)
    parser.parse_args()
    self_test()
