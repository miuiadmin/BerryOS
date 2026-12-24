"""Reject forged multiapp evidence before an external pin is ever consulted."""
import base64
from pathlib import Path
import json
import runpy
import tempfile
import unittest

S = runpy.run_path(str(Path(__file__).with_name('test-x86-multiapp.py')))
COMMIT = 'f' * 40
TOKEN = '4cd90249'
ENTRY, INTERACTIVE, MISSING, LINE, WAIT, EXIT = range(0x210000, 0x210060, 16)
SPAWN = 0x230000
CHILDREN = [list(range(0x800000, 0x800040, 16)),
            list(range(0x1000000, 0x1000040, 16)),
            list(range(0x1800000, 0x1800040, 16))]
LIVE = [[SPAWN] + c for c in CHILDREN]
ORDER = S['ORDER']
DISK = b'm' * (4 * 1024 * 1024)


def base_trace():
    pcs = [ENTRY, INTERACTIVE]
    for n, program in enumerate(ORDER):
        pcs += [WAIT, LINE] + LIVE[program]
        pcs += [WAIT, LINE]
        if n == 2:
            pcs += [WAIT, LINE, SPAWN, WAIT, LINE]
    pcs += [WAIT, LINE, WAIT, LINE, EXIT]
    return pcs


TRACE = base_trace()


class Multiapp(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.disk = self.root / 'multiapp.img'
        self.disk.write_bytes(DISK)
        self.logs = self.root / 'logs'
        self.logs.mkdir()
        self.symbols = dict(zip(S['B']['SYMBOLS'], (ENTRY, INTERACTIVE, MISSING, LINE, WAIT, EXIT)))
        self.symbols['spawn'] = SPAWN
        self.children = [dict(zip(S['CHILD_SYMBOLS'], c)) for c in CHILDREN]
        self.data = dict(schema=S['SCHEMA'], commit=COMMIT, token=TOKEN, executed=TRACE,
                         disk=S['H'](DISK), elf=S['H'](b'elf'), kernel=S['H'](b'kernel'),
                         efi=S['H'](b'efi'), children=[S['H'](b'a'), S['H'](b'b'), S['H'](b'c')])
        self.transcript()
        self.rejects()
        self.pin = self.verify()['sha256']

    def rejects(self, **override):
        """The six broken-manifest cold boots: each transcript stops at the kernel's rejection."""
        rejects = {label: dict(disk=S['H'](b'reject-' + label.encode()),
                               log=base64.b64encode(b'BdsDxe: boot\r\n' + S['REJECTED']).decode())
                   for label in S['REJECT_LABELS']}
        rejects.update(override)
        (self.logs / S['REJECTS']).write_text(json.dumps(rejects, sort_keys=True))
        return rejects

    def test_reject_record(self):
        for label in S['REJECT_LABELS']:
            good = base64.b64encode(b'BdsDxe: boot\r\n' + S['REJECTED']).decode()
            for log in (base64.b64encode(b'BdsDxe: boot\r\nbsh> ').decode(),      # accepted
                        base64.b64encode(b'ELF pinned\r\n' + S['REJECTED']).decode(),  # ran first
                        base64.b64encode(b'quiet').decode(),                        # no verdict
                        'not base64!'):
                with self.subTest(label=label, log=log):
                    self.rejects(**{label: dict(disk=S['H'](b'x'), log=log)})
                    with self.assertRaises(ValueError):
                        self.verify()
        self.rejects()
        keep = (self.logs / S['REJECTS']).read_text()
        for text in (json.dumps({k: v for k, v in json.loads(keep).items() if k != 'over-cap'}),
                     json.dumps({**json.loads(keep), 'seventh': next(iter(json.loads(keep).values()))}),
                     json.dumps({**json.loads(keep), 'over-cap': dict(disk='short', log='')}),
                     json.dumps({**json.loads(keep), 'over-cap': dict(next(iter(json.loads(keep).values())), extra=1)})):
            with self.subTest(text=text[:40]):
                (self.logs / S['REJECTS']).write_text(text)
                with self.assertRaises(ValueError):
                    self.verify()
        (self.logs / S['REJECTS']).write_text(keep)
        (self.logs / S['REJECTS']).unlink()
        with self.assertRaises(ValueError):
            self.verify()
        self.rejects()
        self.verify(self.pin)

    def transcript(self, token=TOKEN):
        def child(name, out):
            return name + b'\n' + out
        rounds = []
        for program in ORDER:
            name, out, code = S['PROGRAMS'][program]
            rounds.append((child(name, out), str(code).encode()))
        prompt = b'bsh> '
        parts = []
        for i, (reply, code) in enumerate(rounds):
            parts.append(reply)
            parts.append(b'echo $?\n' + code + b'\n')
            if i == 2:
                parts.append(b'run nosuch\n' + S['NOT_FOUND'])
                parts.append(b'echo $?\n127\n')
        parts.append(b'echo ' + token.encode() + b'\n' + token.encode() + b'\n')
        parts.append(b'exit 7\n' + S['TAIL'])
        text = S['S']['B']['dialogue']([], False) + b''.join(p + prompt for p in parts[:-1]) + parts[-1]
        (self.logs / 'console.log').write_bytes(text)

    def verify(self, pin=None, override=None):
        self.data['disk'] = S['H'](self.disk.read_bytes())
        if override:
            self.data.update(override)
        (self.logs / 'multiapp.json').write_text(json.dumps(self.data, sort_keys=True))
        return S['verify'](self.disk, self.logs, COMMIT, pin, self.symbols, self.children)

    def test_pin_round_trip(self):
        self.verify(self.pin)

    def test_forged_record(self):
        self.disk.write_bytes(DISK + b'x')
        with self.assertRaises(ValueError):
            self.verify()
        self.disk.write_bytes(DISK)
        for key, value in [('schema', 'berry.bsh-exec.v1'), ('commit', 'e' * 40),
                           ('token', '00000000')]:
            keep = self.data[key]
            self.data[key] = value
            with self.assertRaises(ValueError):
                self.verify()
            self.data[key] = keep
        for bad_children in [[S['H'](b'a')] * 2, [S['H'](b'a')] * 4, ['short'] * 3]:
            with self.assertRaises(ValueError):
                self.verify(override={'children': bad_children})
        (self.logs / 'extra').write_bytes(b'')
        with self.assertRaises(ValueError):
            self.verify()
        (self.logs / 'extra').unlink()

    def test_dialogue_drift(self):
        file = self.logs / 'console.log'
        original = file.read_bytes()
        mutations = [
            (b'xhello: external ELF executed\n', b'xhello: wrong output\n'),
            (b'true: window swap ok\n', b'true: other\n'),
            (b'count: first line\n', b'count: first\n'),
            (b'\n42\n', b'\n43\n'), (b'\n43\n', b'\n44\n'), (b'\n44\n', b'\n45\n'),
            (b'\n127\n', b'\n126\n'), (b'not found\n', b'found\n'),
            (b'exit=7', b'exit=0'), (b'interactive ok', b'interactive bad'),
        ]
        for old, new in mutations:
            file.write_bytes(original.replace(old, new, 1))
            with self.assertRaises(ValueError):
                self.verify()
            file.write_bytes(original)

    def test_trace_violations(self):
        original = list(self.data['executed'])

        def window_at(index):
            starts = [i for i, pc in enumerate(original) if pc == SPAWN]
            return starts[index]

        # Wrong window attribution: swap the first two live programs.
        swapped = list(original)
        a = window_at(0)
        b = window_at(1)
        swapped[a:a + 5] = original[b:b + 5]
        swapped[b:b + 5] = original[a:a + 5]
        cases = [
            original[:-1],
            original + [EXIT],
            [ENTRY, INTERACTIVE, WAIT] + original[4:],
            # Crossed window: second child symbols spliced into the first.
            list(original[:window_at(0) + 1])
            + CHILDREN[1][:2] + original[window_at(0) + 3:],
            # Missing stub: drop the entry symbol of the first live window
            # (ORDER[0] picks the program actually running there).
            list(original[:window_at(0) + 1])
            + [pc for pc in original[window_at(0) + 1:window_at(0) + 5]
               if pc != CHILDREN[ORDER[0]][0]]
            + original[window_at(0) + 5:],
            # Ghost child symbols in the rejection window.
            list(original[:window_at(3)])
            + [CHILDREN[2][1]]
            + original[window_at(3) + 1:],
            # A second rejection window.
            list(original[:window_at(3)])
            + [WAIT, LINE, SPAWN] + original[window_at(3):],
        ]
        for bad in [swapped] + cases:
            self.data['executed'] = bad
            with self.assertRaises(ValueError):
                self.verify()
        self.data['executed'] = original

    def test_token_replay(self):
        self.transcript(token='deadbeef')
        with self.assertRaises(ValueError):
            self.verify()
        self.transcript()


if __name__ == '__main__':
    unittest.main()
