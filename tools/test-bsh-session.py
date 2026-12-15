"""Reject cross-session contamination even before checking an external pin."""
from pathlib import Path
import json
import runpy
import tempfile
import unittest
from unittest.mock import patch

S = runpy.run_path(str(Path(__file__).with_name('smoke-bsh-session.py')))
COMMIT = 'd' * 40
ENTRY, INTERACTIVE, MISSING, LINE, WAIT, EXIT = range(0x210000, 0x210060, 16)
ONCE = [ENTRY, INTERACTIVE, WAIT, LINE, WAIT, LINE, WAIT, LINE, EXIT]
TRACE = ONCE * 2 + [ENTRY, INTERACTIVE, WAIT]


class Sessions(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.data = {k: S['H'](k.encode()) for k in ('run', 'elf', 'kernel', 'disk', 'efi')}
        self.data.update(schema='berry.bsh-session.v1', commit=COMMIT,
                         symbols=dict(zip(S['B']['SYMBOLS'], range(0x210000, 0x210060, 16))))
        for j, mode in enumerate(('serial', 'window')):
            d = self.root / mode
            d.mkdir()
            tokens = [f'{i+3*j:08x}' for i in range(3)]
            self.data[mode] = dict(tokens=tokens, executed=TRACE)
            self.transcript(mode, tokens)
        for i in range(7):
            (self.root / 'window' / f'prompt-{i}.ppm').write_bytes(bytes([i]))
        # Real pixels are evaluated during the dual boot. Isolate transcript,
        # trace, and image binding checks from the renderer here.
        fake = patch.dict(S['B']['GOP'], verify_text_pixels=lambda image, lines: None)
        fake.start()
        self.addCleanup(fake.stop)
        self.pin = self.verify()['sha256']

    def transcript(self, mode, tokens):
        def close(code):
            return (f'exit {code}\nX86 bsh output EOF\nX86 bsh CRT argv + TLS ok, user mappings revoked\n'
                    f'X86 bsh exit={code}\nX86 bsh session closed\nX86 bsh pages ready\nbsh> ').encode()
        text = S['B']['dialogue'](tokens[:2], mode == 'window') + close(7)
        text += f'history\n1  history\nbsh> echo {tokens[2]}\n{tokens[2]}\nbsh> '.encode() + close(3)
        (self.root / mode / 'console.log').write_bytes(text)

    def verify(self, pin=None):
        (self.root / 'session.json').write_text(json.dumps(self.data))
        return S['verify'](self.root, COMMIT, pin)

    def test_history_exit_and_reboot(self):
        file = self.root / 'serial' / 'console.log'
        original = file.read_bytes()
        for old, new in [(b'1  history', b'1  history\n2  echo 00000001'), (b'exit=3', b'exit=7'),
                         (b'session closed', b'EFI kernel staged'), (b'output EOF\n', b''),
                         (b'user mappings revoked', b'not revoked')]:
            file.write_bytes(original.replace(old, new, 1))
            with self.assertRaises(ValueError):
                self.verify()

    def test_third_shell_and_boundaries(self):
        for bad in [TRACE[:-1], TRACE + [EXIT], ONCE + TRACE, TRACE[1:], TRACE[:9] + [MISSING] + TRACE[9:],
                    TRACE[:3] + TRACE[4:], ONCE[:-1] + TRACE[9:], ONCE + ONCE + [ENTRY, INTERACTIVE]]:
            self.data['window']['executed'] = bad
            with self.assertRaises(ValueError):
                self.verify()

    def test_repeated_challenges(self):
        tokens = self.data['serial']['tokens']
        self.data['window']['tokens'] = tokens
        self.transcript('window', tokens)
        with self.assertRaises(ValueError):
            self.verify()

    def test_screenshot_and_pin(self):
        self.verify(self.pin)
        shot = self.root / 'window/prompt-3.ppm'
        shot.write_bytes(b'old session')
        with self.assertRaises(ValueError):
            self.verify(self.pin)
        shot.unlink()
        with self.assertRaises(ValueError):
            self.verify()


class Conditions(unittest.TestCase):
    module = runpy.run_path(str(Path(__file__).with_name('smoke-bsh-condition.py')))

    def test_bare_exit_and_status(self):
        token = 'fa7100ab'
        good = S['B']['dialogue']([], False) + b''.join(r for _, r in self.module['steps'](token))
        check = self.module['check_dialogue']
        check(good, token)
        for old, new in [(b'exit=1', b'exit=0'), (b'exit=2', b'exit=1'),
                         (b'echo $?\n2', b'echo $?\n1'), (b'echo $?\n0', b'echo $?\n1'),
                         (b'echo $?\n1', b'echo $?\n0'), (b'\nok\n', b'\n'),
                         (b'echo X\n', b'echo X\nX\n'), (b'1  history', b'2  history'),
                         (b'test: fs not available', b'test: not found'),
                         (b'[ ! -f note ]', b'[ -f note ]'),
                         (b'usage: test', b'not found'), (b'\nfa7100ab\n', b'\nold\n')]:
            self.assertIn(old, good)
            with self.assertRaises(ValueError):
                check(good.replace(old, new, 1), token)

    def test_execution_boundaries(self):
        symbols = dict(zip(S['B']['SYMBOLS'], range(0x210000, 0x210060, 16)))
        trace = []
        for i, count in enumerate([10, 12, 1]):
            trace.extend([ENTRY, INTERACTIVE] + [WAIT, LINE]*count + [EXIT if i < 2 else WAIT])
        check = self.module['check_path']
        check(symbols, trace)
        for bad in [trace[:-1], trace[1:], trace[:2] + trace[3:], trace + [EXIT],
                    trace[:4] + [MISSING] + trace[4:], trace[:4] + [WAIT, LINE] + trace[4:]]:
            with self.assertRaises(ValueError):
                check(symbols, bad)


if __name__ == '__main__':
    unittest.main()
