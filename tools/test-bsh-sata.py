"""Verify pairing without firmware, including rejects for stale sessions."""
import runpy
from pathlib import Path
import unittest

M = runpy.run_path(str(Path(__file__).with_name('smoke-bsh-sata.py')))
ENTRY, INTERACTIVE, MISSING, LINE, WAIT, EXIT = range(0x210000, 0x210060, 16)
TRACE = [ENTRY, INTERACTIVE, WAIT, LINE, WAIT, LINE, WAIT, LINE, EXIT] * 2 + [ENTRY, INTERACTIVE, WAIT]


class Sata(unittest.TestCase):
    def setUp(self):
        self.ref = dict(sha256='a'*64, disk='b'*64)
        self.peer = dict(serial=dict(tokens=['00000001', '00000002', '00000003']),
                         window=dict(tokens=['00000004', '00000005', '00000006']),
                         symbols=dict(zip(M['B']['SYMBOLS'], range(0x210000, 0x210060, 16))))
        self.valid = dict(schema='berry.bsh-sata.v1', tokens=['00000007', '00000008', '00000009'],
                          session=self.ref['sha256'], disk=self.ref['disk'], executed=TRACE)
        M['check_record'](self.valid, self.ref, self.peer)

    def reject(self, **changes):
        with self.assertRaises(ValueError):
            M['check_record']({**self.valid, **changes}, self.ref, self.peer)

    def test_disk_binding(self):
        self.reject(disk='0'*64)
        self.reject(session='c'*64)
        self.reject(schema='berry.bsh-session.v1')
        self.reject(extra='ok')

    def test_challenge_reuse(self):
        for token in ('00000001', '00000006', '00000007', 'invalid!'):
            self.reject(tokens=['00000007', '00000008', token])

    def test_reboot_and_missing_halt(self):
        self.reject(executed=TRACE[:-1])
        self.reject(executed=TRACE[:9] + [ENTRY] + TRACE[9:])
        self.reject(executed=TRACE + [MISSING])


class MemoryPlacement(unittest.TestCase):
    def test_full_reserved_span_and_unique_handoff(self):
        m = runpy.run_path(str(Path(__file__).with_name('smoke-bsh-memory.py')))
        prefix = m['B']['start']['PREFIX'][0]
        def line(pa):
            return f'X86 EFI archive pa={pa:08x}\r\n'.encode()
        for mib, ceiling in [(512, 512), (2048, 1024)]:
            top = (ceiling - 1) * 1024**2 - 4096
            for pa in [256 << 20, top]:
                self.assertEqual(m['address'](line(pa) + prefix, mib), pa)
            for raw in [prefix, line(top), prefix + line(top), line(top)*2 + prefix,
                        line(top + 4096) + prefix, line(top - 1) + prefix, line(0xffff000) + prefix]:
                with self.assertRaises(ValueError):
                    m['address'](raw, mib)


if __name__ == '__main__':
    unittest.main()
