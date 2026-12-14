#!/usr/bin/env python3
"""Host-only regression tests for the dedicated QEMU Core data disk."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import core_data as core


class CoreDataTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.disk = self.root / 'folder with spaces' / 'data,img.raw'
        core.create(self.disk)

    def test_valid_and_exclusive(self):
        core.validate(self.disk)
        self.assertEqual(self.disk.stat().st_size, 17 * 1024 * 1024)
        before = core.sha(self.disk)
        with self.assertRaises(FileExistsError):
            core.create(self.disk)
        self.assertEqual(core.sha(self.disk), before)

    def test_wrong_disk_or_invalid_fat_is_not_recreated(self):
        original = self.disk.read_bytes()
        for pos in (0, 450, 510, core.OFFSET + 11, core.OFFSET + 512 + 65, core.OFFSET + 512 * 65):
            damaged = bytearray(original)
            damaged[pos] ^= 1
            self.disk.write_bytes(damaged)
            with self.subTest(offset=pos), self.assertRaises(ValueError):
                core.validate(self.disk)
            self.assertEqual(self.disk.read_bytes(), damaged)
        self.disk.write_bytes(original[:-1])
        with self.assertRaises(ValueError):
            core.validate(self.disk)

    def test_desktop_and_core_are_not_interchangeable(self):
        desktop = self.root / 'desktop.img'
        core.create(desktop, desktop=True)
        core.validate(desktop, desktop=True)
        before = core.sha(desktop)
        with self.assertRaises(ValueError):
            core.validate(desktop)
        with self.assertRaises(ValueError):
            core.validate(self.disk, desktop=True)
        with self.assertRaises(FileExistsError):
            core.create(desktop, desktop=True)
        self.assertEqual(core.sha(desktop), before)

    def test_desktop_has_private_profile_and_no_monitor_by_default(self):
        import desktop_data
        image = self.root / 'Desktop,full.img'
        profile = self.root / 'data,persistent.img'
        code = self.root / 'uefi.fd'
        image.touch()
        code.touch()
        core.create(profile, desktop=True)
        with patch.object(desktop_data, 'inspect') as verify:
            args = desktop_data.command(image, profile, code, self.root)
            verify.assert_called_once_with(image, 'full', None)
        self.assertNotIn('-qmp', args)
        self.assertNotIn('-display', args)
        self.assertEqual(args[args.index('-serial') + 1], 'none')
        self.assertIn('virtio-tablet-device', args)
        self.assertIn('virtio-keyboard-device', args)
        self.assertTrue(any('Desktop,,full.img' in a and 'snapshot=on' in a for a in args))
        self.assertTrue(any('data,,persistent.img' in a and 'cache=directsync' in a for a in args))

    def test_no_symlink(self):
        alias = self.root / 'alias.img'
        alias.symlink_to(self.disk)
        with self.assertRaises(ValueError):
            core.validate(alias)
        with self.assertRaises(FileExistsError):
            core.create(alias)

    def test_only_data_is_writable(self):
        image = self.root / 'test,core.img'
        code = self.root / 'code.fd'
        for f in (image, code):
            f.touch()
        with patch.object(core, 'verify_image_arch') as verify:
            cmd = core.command(image, self.disk, code, self.root / 'vars.fd', True)
            verify.assert_called_once_with(image, 'aarch64', 'shell')
        self.assertIn('mon:stdio', cmd)
        self.assertTrue(any('test,,core.img' in item and 'snapshot=on' in item for item in cmd))
        self.assertTrue(any('data,,img.raw' in item and 'cache=directsync' in item for item in cmd))
        self.assertTrue(any('code.fd' in item and 'readonly=on' in item for item in cmd))


if __name__ == '__main__':
    unittest.main()
