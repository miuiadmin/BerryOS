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

    def test_strict_storage_receipts(self):
        for boot in (1, 2):
            rows = [b'TREEA prior=absent' if boot == 1 else b'TREEA prior=survived',
                    b'TREEA storage roundtrip ok', b'TREEA tmp volatile-write ok',
                    b'TREEB cross-invisible ok' if boot == 1 else b'TREEB prior=survived',
                     b'TREEB cross-write=InvalidPath', b'TREEB cross-ipc=ST_BAD',
                     b'TREEB storage roundtrip ok',
                    b'TREEB tmp shared ok', b'APP ok n=10']
            sample = b'\r\n'.join(rows) + b'\r\n'
            check = layout['check_receipts']
            check(sample, boot)
            mutations = [sample[:-2], sample.replace(rows[4], b''),
                         sample.replace(rows[4], b'TREEB cross-write=NotGranted'),
                         sample.replace(rows[4], b'TREEB cross-write=Ok'),
                         sample.replace(rows[5], b'TREEB cross-ipc=ST_NOENT'),
                         sample.replace(rows[5], b'TREEB cross-ipc=ST_BAD\nTREEB cross-ipc=ST_BAD'),
                         rows[4] + b'\n' + sample, sample + b'TREEB error cross-write=Ok(())\n',
                         sample.replace(rows[3], b'TREEB prior=survived' if boot == 1
                                        else b'TREEB cross-invisible ok')]
            for app in (b'TREEA', b'TREEB'):
                for err in (b'Io(Rpc)', b'TooLarge', b'InvalidPath', b'NotGranted'):
                    # 即使随后成功重试、读写回环全部通过，也必须拒收。
                    mutations.append(app + b' error prior=' + err + b'\n' + sample)
            for i, data in enumerate(mutations):
                with self.subTest(boot=boot, case=i), self.assertRaisesRegex(ValueError, 'receipts'):
                    check(data, boot)

    def test_cross_write_detects_changed_target_bytes(self):
        check = layout['check_volume']
        files = {'/DATA/NOTE.TXT': b'user', '/SBX/APPQUIET/NOTE.TXT': b'tree-a-boot-payload',
                 '/SBX/CONTACTS/NOTE.TXT': b'tree-b-boot-payload'}
        with patch.dict(check.__globals__, volume_files=lambda *_: files):
            check(Path('disk'), b'user')
            files['/SBX/APPQUIET/NOTE.TXT'] = files['/SBX/CONTACTS/NOTE.TXT']
            with self.assertRaisesRegex(ValueError, 'app A bytes'):
                check(Path('disk'), b'user')

    def test_split_receipts(self):
        self.replay(str(len(layout['DEFERRED'])).encode() + b'\n')

    def test_wrong_or_duplicate_ui_count_still_fails(self):
        count = str(len(layout['DEFERRED'])).encode()
        for tail in [b'0\n', count + b'\nAPPUI ok n=' + count + b'\n']:
            with self.assertRaisesRegex(ValueError, 'UI count'):
                self.replay(tail)


if __name__ == '__main__':
    unittest.main()
