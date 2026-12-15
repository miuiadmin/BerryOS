"""Offline fixtures for smoke-bsh-input.py; no firmware, QEMU or build needed."""
import io
import json
import os
import runpy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch


SCRIPT = Path(__file__).with_name('smoke-bsh-input.py')
gate = SimpleNamespace(**runpy.run_path(str(SCRIPT)))
COMMIT = 'a' * 40
TOKENS = ['ab123456', '96f0d7ab']
BOOT = (b'OVMF\r\nX86 EFI kernel staged\nX86 EFI EBS ok\nX86 EFI kernel tables ok\n'
        b'BERRY x86 EFI kernel ok\nX86 bsh ELF pinned\nX86 bsh pages ready\nbsh> ')
FIRST = b'echo ab123456\nab123456\nbsh> '
SECOND = b'echo 96f0d7ab\n96f0d7ab\nbsh> '
EXIT = (b'exit 7\nX86 bsh output EOF\nX86 bsh CRT argv + TLS ok, user mappings revoked\n'
        b'X86 bsh exit=7\nX86 bsh interactive ok\n')
LOG = BOOT + FIRST + SECOND + EXIT
ENTRY, INTERACTIVE, MISSING, LINE, WAIT, LEAVE = range(0x210000, 0x210060, 16)
PCS = [ENTRY, INTERACTIVE, WAIT, LINE, WAIT, LINE, WAIT, LINE, LEAVE]


class InputTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.logs = self.root / 'logs'
        self.logs.mkdir()
        self.symbols = dict(zip(gate.SYMBOLS, [ENTRY, INTERACTIVE, MISSING, LINE, WAIT, LEAVE]))
        self.raw = self.logs / gate.RECORD
        self.write()

    def write(self, log=LOG, **changes):
        record = {key: gate.digest(key.encode()) for key in ('elf', 'kernel', 'disk', 'run', 'efi')}
        record.update(schema='berry.bsh-input.v1', commit=COMMIT, log=gate.digest(log),
                      tokens=TOKENS, symbols=self.symbols, executed=PCS)
        record.update(changes)
        (self.logs / gate.LOG).write_bytes(log)
        self.raw.write_text(json.dumps(record))

    def reject(self):
        # Even with a freshly recomputed inner log hash and no external pin.
        with self.assertRaises(ValueError):
            gate.verify(self.logs, COMMIT, None)

    def test_summary_and_pin(self):
        result = gate.verify(self.logs, COMMIT, None)
        self.assertEqual((result['pcs'], result['run_line'], result['wait']), (9, 3, 3))
        cmd = [sys.executable, str(SCRIPT), '--verify', str(self.logs), COMMIT, result['sha256']]
        self.assertEqual(json.loads(subprocess.check_output(cmd)), result)
        with self.assertRaises(ValueError):
            gate.verify(self.logs, 'b' * 40, result['sha256'])
        self.write(elf='0' * 64)
        self.assertEqual(subprocess.run(cmd, capture_output=True).returncode, 1)

    def test_forged_dialogue(self):
        for log in (LOG.replace(b'\nab123456\n', b'\n'), LOG.replace(b'echo 96f0d7ab\n', b''),
                    BOOT + SECOND + FIRST + EXIT, BOOT + FIRST + FIRST + EXIT,
                    b'bsh> ' + LOG, LOG.replace(b'bsh> exit', b'exit'), LOG + b'panic\n',
                    LOG.replace(b'exit=7', b'exit=1'), LOG.replace(b'X86 bsh output EOF\n', b''),
                    LOG.replace(b'user mappings revoked', b'user mappings retained')):
            with self.subTest(log=log):
                self.write(log)
                self.reject()
        self.write(BOOT + FIRST + FIRST + EXIT, tokens=[TOKENS[0]] * 2)
        self.reject()

    def test_forged_trace(self):
        for pcs in (PCS[:2] + [MISSING] + PCS[2:], [pc for pc in PCS if pc != WAIT],
                    PCS[:3] + PCS[4:], PCS[:4] + PCS[5:], PCS[:-1] + [LINE, LEAVE], [WAIT] + PCS,
                    PCS[:-1] + [WAIT, LEAVE], PCS + [LEAVE], [float(ENTRY)] + PCS[1:]):
            with self.subTest(pcs=pcs):
                self.write(executed=pcs)
                self.reject()
        self.write(symbols={**self.symbols, 'bsh::missing_stdin': WAIT})
        self.reject()

    def test_map(self):
        path = self.root / 'input.map'
        rows = ''.join(f' {pc:x} 0 0 0 {name}\n' for name, pc in self.symbols.items())
        path.write_text(rows)
        self.assertEqual(gate.load_symbols(path), self.symbols)
        for bad in (rows + rows, rows.replace('bsh::run_line', 'bsh::run_line_alt')):
            path.write_text(bad)
            with self.assertRaises(ValueError):
                gate.load_symbols(path)

    def test_record_set(self):
        self.raw.write_text('{"commit":"' + COMMIT + '",' + self.raw.read_text()[1:])
        self.reject()
        self.write()
        (self.logs / 'unexpected').touch()
        self.reject()

    def test_window_requires_identical_image_and_distinct_challenges(self):
        other = gate.screen_dir(self.logs)
        other.mkdir()
        log = gate.dialogue(['a1234567', 'e7654321'], True) + gate.TAIL
        record = json.loads(self.raw.read_bytes())
        record.update(schema=gate.WINDOW, tokens=['a1234567', 'e7654321'], log=gate.digest(log))
        (other / gate.LOG).write_bytes(log)
        (other / gate.RECORD).write_text(json.dumps(record))
        (other / gate.SCREEN).write_bytes(b'invalid pixels')
        with self.assertRaises(ValueError):
            gate.verify(other, COMMIT, None, True)
        # Isolate the pair-identity checks from pixel comparison (which has
        # its own real GOP boot gate and the malformed screenshot case above).
        with patch.dict(gate.GOP, verify_text_pixels=lambda data, lines: None):
            pin = gate.verify(other, COMMIT, None, True)['sha256']
            for key in ('disk', 'kernel', 'efi', 'elf', 'run'):
                (other / gate.RECORD).write_text(json.dumps({**record, key: 'f'*64}))
                with self.subTest(key=key), self.assertRaises(ValueError):
                    gate.verify(other, COMMIT, None, True)
            (other / gate.RECORD).write_text(json.dumps(record))
            (other / gate.SCREEN).write_bytes(b'changed pixels')
            with self.assertRaises(ValueError):
                gate.verify(other, COMMIT, pin, True)
            same = gate.dialogue(TOKENS, True) + gate.TAIL
            (other / gate.LOG).write_bytes(same)
            (other / gate.RECORD).write_text(json.dumps({**record, 'tokens': TOKENS, 'log': gate.digest(same)}))
            with self.assertRaises(ValueError):
                gate.verify(other, COMMIT, None, True)

    def test_prompt_gated_pipe(self):
        # Supply the next response only after the exact command, and check
        # that randomness is drawn after each prompt, not at startup.
        read, write = os.pipe()
        out = io.BytesIO()
        with os.fdopen(read, 'rb') as stdout, os.fdopen(write, 'wb', buffering=0) as serial:
            rounds = iter([(b'echo ab123456\n', FIRST), (b'echo 96f0d7ab\n', SECOND), (b'exit 7\n', EXIT)])
            challenges = iter([(BOOT, TOKENS[0]), (BOOT + FIRST, TOKENS[1])])

            def draw(size):
                prefix, token = next(challenges)
                self.assertEqual(size, 4)
                self.assertEqual(out.getvalue(), prefix)
                return token

            def send(command):
                expected, reply = next(rounds)
                self.assertEqual(command, expected)
                serial.write(reply)

            vm = SimpleNamespace(stdout=stdout, stdin=SimpleNamespace(write=send, flush=lambda: None),
                                 poll=lambda: None)
            serial.write(BOOT)
            halted = []
            with patch.object(gate.secrets, 'token_hex', draw), patch.dict(gate.interact.__globals__, require_halt=halted.append):
                self.assertEqual(gate.interact(vm, out, 'mock-qmp'), TOKENS)
                self.assertEqual(halted, ['mock-qmp'] * 3)
            self.assertEqual(out.getvalue(), LOG)



class TraceLines(unittest.TestCase):
    def line(self, pc, host='0x70013f4a80'):
        return f'Trace 0: {host} [00000000/{pc:016x}/0040c2b3/ff020200] \n'.encode()

    def test_complete_lines_only(self):
        raw = (b'OVMF output\n' + self.line(0x210000)
               + b'Trace 0: 0x7001 [00000000/000000000021\n' + self.line(0x210020)
               + b'\r\n' + self.line(0x210030).rstrip()[:-8])
        self.assertEqual(gate.trace_pcs(raw), [0x210000, 0x210020])

    def test_adjacent_reentry_collapsed(self):
        for twice in (1, 3):
            raw = self.line(0x210000) * twice + self.line(0x210040) + self.line(0x210000)
            self.assertEqual(gate.trace_pcs(raw), [0x210000, 0x210040, 0x210000])

    def test_repeated_waits_and_ragged_tail_survive(self):
        raw = self.line(0x210040) * 5 + self.line(0x210030) + b'Trace 0: 0x7001 [00000000/0000000000210030/'
        self.assertEqual(gate.trace_pcs(raw), [0x210040, 0x210030])



class StartRuns(unittest.TestCase):
    start = runpy.run_path(str(SCRIPT.with_name('smoke-bsh-start.py')))
    CORE = [0x210000, 0x210010, 0x210020, 0x210030]
    CHANNEL = [0x210040, 0x210050, 0x210060]

    def test_artifact_double_is_tolerated_real_double_required(self):
        target = self.CORE
        events = [self.CORE[0]] * 2 + self.CORE[1:]
        self.assertTrue(gate.trace_runs_match(events, target))
        stdio = [self.CORE[0], self.CHANNEL[0], self.CHANNEL[1], self.CHANNEL[1],
                 self.CORE[1], self.CORE[2], self.CHANNEL[2], self.CHANNEL[2], self.CORE[3]]
        self.assertTrue(gate.trace_runs_match(stdio, stdio))
        self.assertTrue(gate.trace_runs_match([stdio[0]]*3 + stdio[1:], stdio))
        for bad in (stdio[:-1] + [self.CORE[2]], stdio[:2] + [self.CHANNEL[2]] + stdio[3:],
                    stdio + [self.CORE[0]], stdio[:-1], stdio[1:],
                    [stdio[0], self.CORE[0], self.CHANNEL[0]] + stdio[3:]):
            self.assertFalse(gate.trace_runs_match(bad, stdio))

    def test_raw_lines_keep_real_repeats(self):
        line = self.start['trace_lines']
        mk = lambda pc: f'Trace 0: 0x7001 [00000000/{pc:016x}/a/ff0] \n'.encode()
        raw = mk(0x210000)*2 + mk(0x210010) + b'Trace 0: 0x7001 [00000000/0000000000210' + mk(0x210030)
        self.assertEqual(line(raw), [0x210000, 0x210000, 0x210010, 0x210030])


if __name__ == '__main__':
    unittest.main()
