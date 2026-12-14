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

    def test_legacy_and_all_capacity_boundaries(self):
        self.assertEqual(core.sha(self.disk), 'b7a6ef6ae44d9f50df642f111715564ea52040e3749d0611e328db92aafff87e')
        desktop = self.root / 'old.img'
        core.create(desktop, desktop=True)
        self.assertEqual(core.sha(desktop), '18dba9f41a5058e1f4f6092d8d8f2976e5d1c30e303717b1b0172e4798ac7541')
        for mib in range(16, 2048):
            sectors, spc, fat = core.geometry(mib)
            self.assertEqual(sectors, 2048 * mib)
            self.assertIn(spc, (4, 8, 16, 32, 64))
            self.assertLessEqual(fat, 256)
        for mib in (0, -1, 15, 2048, 10**15, 16.5, True):
            with self.assertRaises(ValueError):
                core.geometry(mib)
        for mib in (31, 32, 73, 128, 129, 256, 257, 512, 513, 1024, 1025, 2047):
            path = self.root / 'capacity.img'
            core.create(path, mib=mib)
            self.assertEqual(core.validate(path), mib)
            with path.open('r+b') as f:
                f.truncate((mib + 2) * 1024**2)
            with self.assertRaises(ValueError):
                core.validate(path)
            path.unlink()

    def test_migrate_multicluster_and_refuse_bad_chain(self):
        from migrate_profile import migrate
        from imgledger import fat_files
        from mkfat import dir_entry
        payload = bytes(range(256)) * 13
        with self.disk.open('r+b') as f:
            for sector in (1, 33):
                f.seek(core.OFFSET + sector * 512 + 4)
                f.write(bytes([3, 0, 255, 255]))
            f.seek(core.OFFSET + 65 * 512 + 32)
            f.write(dir_entry(b'NOTE    TXT', 32, 2, len(payload)))
            f.seek(core.OFFSET + 97 * 512)
            f.write(payload)
        orig = core.sha(self.disk)
        out = self.root / 'migrated.img'
        self.assertEqual(migrate(self.disk, out, desktop=False, mib=257), 1)
        self.assertEqual(fat_files(out, ('/NOTE.TXT',))['/NOTE.TXT'], payload)
        self.assertEqual(core.sha(self.disk), orig)
        with self.assertRaises(FileExistsError):
            migrate(self.disk, out, desktop=False, mib=32)
        out.unlink()
        with self.disk.open('r+b') as f:
            for sector in (1, 33):
                f.seek(core.OFFSET + sector * 512 + 4)
                f.write(bytes([2, 0]))
        with self.assertRaises(ValueError):
            migrate(self.disk, out, desktop=False, mib=64)
        self.assertFalse(out.exists())

    def test_migration_rejects_ambiguous_or_incomplete_entries(self):
        from migrate_profile import migrate
        from mkfat import dir_entry
        note = dir_entry(b'NOTE    TXT', 32, 0, 0)
        target = self.root / 'new.img'
        for entries in (note + note, bytes(32) + note, dir_entry(b'FOLDER     ', 16, 2, 0),
                        dir_entry(b'NOTE    TXT', 32, 0, 1024), dir_entry(b'LONG    TXT', 15, 0, 0)):
            with self.disk.open('r+b') as f:
                f.seek(core.OFFSET + 65 * 512 + 32)
                f.write(entries.ljust(64, bytes(1)))
            before = core.sha(self.disk)
            with self.assertRaises(ValueError):
                migrate(self.disk, target, desktop=False, mib=64)
            self.assertFalse(target.exists())
            self.assertEqual(core.sha(self.disk), before)

    def test_prompt_noise_never_fabricates_a_command(self):
        import runpy
        echo = runpy.run_path(str(core.HERE / 'smoke-core-data.py'))['command_echo']
        self.assertTrue(echo(b'cat NOTEintent: hop budget cap (send)\n.TXT\nbsh> ', 'cat NOTE.TXT'))
        self.assertFalse(echo(b'cat NOTEunrelated\n.TXT\nbsh> ', 'cat NOTE.TXT'))
        self.assertFalse(echo(b'cat NOTE.XT\n', 'cat NOTE.TXT'))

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
