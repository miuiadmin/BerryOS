"""Reject forged exec evidence before an external pin is ever consulted."""
from pathlib import Path
import json
import runpy
import tempfile
import unittest

S = runpy.run_path(str(Path(__file__).with_name('smoke-bsh-exec.py')))
COMMIT = 'e' * 40
TOKEN = '4cd90249'
ENTRY, INTERACTIVE, MISSING, LINE, WAIT, EXIT = range(0x210000, 0x210060, 16)
SPAWN = 0x230000
CHILD = list(range(0x800000, 0x800040, 16))
# One live window (xhello) plus one name-rejection window (run nosuch).
LIVE = [SPAWN] + CHILD
TRACE = [ENTRY, INTERACTIVE, WAIT, LINE] + LIVE + \
    [WAIT, LINE, WAIT, LINE, SPAWN, WAIT, LINE, WAIT, LINE, WAIT, LINE, EXIT]
DISK = b'r' * (4 * 1024 * 1024)


class Exec(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.disk = self.root / 'exec.img'
        self.disk.write_bytes(DISK)
        self.logs = self.root / 'logs'
        self.logs.mkdir()
        self.symbols = dict(zip(S['B']['SYMBOLS'], (ENTRY, INTERACTIVE, MISSING, LINE, WAIT, EXIT)))
        self.symbols['spawn'] = SPAWN
        self.symbols.update((f'child_{name}', addr) for name, addr in zip(S['CHILD_SYMBOLS'], CHILD))
        self.data = dict(schema=S['SCHEMA'], commit=COMMIT, token=TOKEN, executed=TRACE,
                         disk=S['H'](DISK), elf=S['H'](b'elf'), kernel=S['H'](b'kernel'),
                         efi=S['H'](b'efi'), xhello=S['H'](b'xhello'))
        self.transcript()
        self.pin = self.verify()['sha256']

    def transcript(self, token=TOKEN, child_out=b'xhello: external ELF executed\n'):
        head = S['B']['dialogue']([], False)
        text = head + (
            b'xhello\n' + child_out +
            b'bsh> echo $?\n42\n'
            b'bsh> run nosuch\nbsh: run: nosuch: not found\n'
            b'bsh> echo $?\n127\n'
            b'bsh> echo ' + token.encode() + b'\n' + token.encode() + b'\n' +
            b'bsh> exit 7\nX86 bsh output EOF\nX86 bsh CRT argv + TLS ok, user mappings revoked\n'
            b'X86 bsh exit=7\nX86 bsh interactive ok\n')
        (self.logs / 'console.log').write_bytes(text)

    def verify(self, pin=None, override=None):
        self.data['disk'] = S['H'](self.disk.read_bytes())
        if override:
            self.data.update(override)
        (self.logs / 'exec.json').write_text(json.dumps(self.data, sort_keys=True))
        return S['verify'](self.disk, self.logs, COMMIT, pin, self.symbols)

    def test_pin_round_trip(self):
        self.verify(self.pin)

    def test_forged_disk_and_record(self):
        self.disk.write_bytes(DISK + b'x')
        with self.assertRaises(ValueError):
            self.verify()
        self.disk.write_bytes(DISK)
        for key, value in [('schema', 'berry.bsh-exec.v0'), ('commit', 'f' * 40),
                           ('token', '00000000')]:
            keep = self.data[key]
            self.data[key] = value
            with self.assertRaises(ValueError):
                self.verify()
            self.data[key] = keep
        with self.assertRaises(ValueError):
            self.verify(override={'disk': S['H'](b'other')})
        (self.logs / 'extra').write_bytes(b'')
        with self.assertRaises(ValueError):
            self.verify()
        (self.logs / 'extra').unlink()

    def test_dialogue_drift(self):
        for old, new in [(b'executed\n', b'executed twice\n'), (b'\n42\n', b'\n43\n'),
                         (b'\n127\n', b'\n126\n'), (b'not found\n', b'found\n'),
                         (b'exit=7', b'exit=0'), (b'interactive ok', b'interactive bad')]:
            file = self.logs / 'console.log'
            original = file.read_bytes()
            file.write_bytes(original.replace(old, new, 1))
            with self.assertRaises(ValueError):
                self.verify()
            file.write_bytes(original)

    def test_trace_violations(self):
        original = list(self.data['executed'])
        cases = [TRACE[:-1], TRACE + [EXIT], TRACE[:2] + TRACE[3:],
                 [ENTRY, INTERACTIVE, WAIT] + LIVE + TRACE[4:],
                 [ENTRY, INTERACTIVE, WAIT, LINE] + CHILD + [SPAWN] + TRACE[4:],
                 TRACE[:4] + LIVE + TRACE[4:] + [SPAWN],
                 TRACE[:4] + [SPAWN] + CHILD[1:] + TRACE[4:],
                 TRACE[:4] + [SPAWN, CHILD[1], CHILD[0], CHILD[2], CHILD[3]] + TRACE[9:],
                 TRACE[:4] + [SPAWN, CHILD[1], CHILD[2], CHILD[3]] + TRACE[9:],
                 TRACE[:10] + CHILD[:2] + TRACE[10:]]
        for bad in cases:
            self.data['executed'] = bad
            with self.assertRaises(ValueError):
                self.verify()
        self.data['executed'] = original


if __name__ == '__main__':
    unittest.main()
