"""Reproduce split UART receipts without running QEMU."""
import runpy
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

layout = runpy.run_path(str(Path(__file__).with_name('smoke-tree-layout.py')))


class BootReceipts(unittest.TestCase):
    def replay(self, ui_tail):
        with tempfile.TemporaryDirectory() as tmp:
            rootfs = Path(tmp) / 'rootfs'
            rootfs.touch()
            log = Path(tmp) / 'serial.log'
            apps = b''.join(b'app ' + app + b' gui deferred\n' for app in sorted(layout['DEFERRED']))
            chunks = iter([apps + b'APP ok n=10\n', b'APPUI ok n=', ui_tail])

            def deliver(*_):
                with log.open('ab') as serial:
                    serial.write(next(chunks))

            with patch('subprocess.Popen') as launch, patch('time.sleep', side_effect=deliver):
                def start(*args, **kwargs):
                    deliver()
                    return launch.return_value

                launch.side_effect = start
                launch.return_value.poll.return_value = None
                try:
                    layout['boot']('kernel', rootfs, log, 5)
                finally:
                    launch.return_value.terminate.assert_called_once()
                    launch.return_value.wait.assert_called_once()

    def test_split_receipts(self):
        self.replay(str(len(layout['DEFERRED'])).encode() + b'\n')

    def test_wrong_or_duplicate_ui_count_still_fails(self):
        count = str(len(layout['DEFERRED'])).encode()
        for tail in [b'0\n', count + b'\nAPPUI ok n=' + count + b'\n']:
            with self.assertRaisesRegex(ValueError, 'UI count'):
                self.replay(tail)


if __name__ == '__main__':
    unittest.main()
