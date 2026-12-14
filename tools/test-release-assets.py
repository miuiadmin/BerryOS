#!/usr/bin/env python3
"""Release naming, integrity and compatibility contract."""
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

from release_assets import EDITIONS, RECORD, digest, public_names, resolve, stage


VERIFY = Path(__file__).with_name('verify-release-set.py')
verify = runpy.run_path(str(VERIFY))['verify']


class EditionTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.dest = self.root / 'public-assets'
        self.version = '0.2.1-beta.10'
        self.tag = 'v' + self.version
        record = json.dumps(dict(repository='miuiadmin/BerryOS', version=self.version,
                                 ref='refs/tags/' + self.tag, event='push', schema=1,
                                 run_id='42', commit='a' * 40)).encode()
        for key, _, _, files in EDITIONS.values():
            directory = self.root / ('bundle-' + key)
            directory.mkdir()
            for name in files:
                (directory / name).write_bytes(name.encode())
            (directory / RECORD).write_bytes(record)
            self.sign(directory)

    def sign(self, directory):
        lines = [f'{hashlib.sha256(f.read_bytes()).hexdigest()}  {f.name}\n'
                 for f in directory.iterdir() if f.name != 'SHA256SUMS.txt']
        (directory / 'SHA256SUMS.txt').write_text(''.join(lines))

    def test_exact_names_and_contents(self):
        stage(self.root, self.dest, self.tag)
        self.assertEqual(len(list(self.dest.iterdir())), 16)
        self.assertEqual({f.name for f in self.dest.glob('*.img')}, {
            f'berryos-{self.version}-{suffix}.img' for suffix in
            ['desktop-arm64', 'core-arm64', 'core-preview-x86_64', 'diagnostics-x86_64']})
        for variant, (key, _, _, _) in EDITIONS.items():
            names, sums = resolve(self.dest, variant)
            for old, new in names.items():
                self.assertEqual((self.dest / new).read_bytes(), (self.root / ('bundle-' + key) / old).read_bytes())
            lines = (self.dest / sums).read_text().splitlines()
            self.assertEqual(lines, [digest(self.dest / f) + '  ' + f for f in names.values()])
        with self.assertRaises(ValueError):
            stage(self.root, self.dest, self.tag)

    def test_real_consumer_cli(self):
        stage(self.root, self.dest, self.tag)
        command = [sys.executable, '-B', VERIFY, self.dest, '--tag', self.tag,
                   '--commit', 'a' * 40, '--run-id', '42']
        result = json.loads(subprocess.check_output(command))
        self.assertEqual(result['images'], {p.name: digest(p) for p in self.dest.glob('*.img')})
        (self.dest / 'unrelated.vdi').touch()
        failure = subprocess.run(command, capture_output=True)
        self.assertEqual((failure.returncode, failure.stdout), (1, b''))

    def test_expected_identity_is_not_self_asserted(self):
        stage(self.root, self.dest, self.tag)
        for tag, sha, run in [(self.tag, 'b' * 40, '42'), (self.tag, 'a' * 40, '43'),
                              ('v1.0.0', 'a' * 40, '42'), ('v0.2.1-beta.9', 'a' * 40, '42')]:
            with self.subTest(tag=tag, sha=sha, run=run), self.assertRaises(ValueError):
                verify(self.dest, tag, sha, run)

    def test_edition_members_cannot_be_exchanged_or_omitted(self):
        stage(self.root, self.dest, self.tag)
        for variant in EDITIONS:
            names, sums = public_names(variant, self.version)
            path = self.dest / sums
            original = path.read_text()
            lines = original.splitlines(keepends=True)
            for bad in (lines[:-1], lines + lines[:1], [lines[0].replace('  ', '  ../')] + lines[1:],
                        lines[:-1] + [('0' * 64) + '  build-record.json\n']):
                path.write_text(''.join(bad))
                with self.assertRaises(ValueError):
                    verify(self.dest, self.tag, 'a' * 40, '42')
            path.write_text(original)
            disk = self.dest / next(n for n in names.values() if n.endswith('.img'))
            data = disk.read_bytes()
            disk.write_bytes(b'wrong')
            with self.assertRaisesRegex(ValueError, 'checksum mismatch'):
                verify(self.dest, self.tag, 'a' * 40, '42')
            disk.write_bytes(data)

    def test_reject_symlink_even_if_content_matches(self):
        stage(self.root, self.dest, self.tag)
        disk = next(self.dest.glob('*.img'))
        other = self.root / 'copy'
        disk.rename(other)
        try:
            disk.symlink_to(other)
        except OSError as error:
            self.skipTest(str(error))
        with self.assertRaisesRegex(ValueError, 'regular file'):
            verify(self.dest, self.tag, 'a' * 40, '42')

    def test_reject_corrupt_disk(self):
        (self.root / 'bundle-shell/berryos-shell.img').write_bytes(b'changed')
        with self.assertRaisesRegex(ValueError, 'checksum mismatch'):
            stage(self.root, self.dest, self.tag)
        self.assertFalse(self.dest.exists())

    def test_reject_different_record_even_if_resigned(self):
        folder = self.root / 'bundle-x86'
        (folder / RECORD).write_bytes(b'{}')
        self.sign(folder)
        with self.assertRaisesRegex(ValueError, 'inconsistent'):
            stage(self.root, self.dest, self.tag)
        self.assertFalse(self.dest.exists())

    def test_no_mixed_names(self):
        stage(self.root, self.dest, self.tag)
        (self.dest / 'berryos-shell.img').touch()
        with self.assertRaisesRegex(ValueError, 'mixed'):
            resolve(self.dest, 'shell')

    def test_tag_must_match(self):
        with self.assertRaisesRegex(ValueError, 'disagree'):
            stage(self.root, self.dest, 'v1.0.0')
        self.assertFalse(self.dest.exists())

    def test_no_untrusted_paths(self):
        for bad in ['../1.0.0', 'v1.0.0', '1.0.0/abc', '1.0.0\n', '', None]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                public_names('full', bad)
        path = self.root / 'bundle-image/SHA256SUMS.txt'
        path.write_text(path.read_text() + 'a' * 64 + '  ../bad\n')
        with self.assertRaisesRegex(ValueError, 'bad checksum'):
            stage(self.root, self.dest, self.tag)

    def test_missing_or_duplicate(self):
        path = self.root / 'bundle-image/SHA256SUMS.txt'
        lines = path.read_text().splitlines(keepends=True)
        for changed in (lines[:-1], lines + lines[:1]):
            path.write_text(''.join(changed))
            with self.assertRaises(ValueError):
                stage(self.root, self.dest, self.tag)
            self.assertFalse(self.dest.exists())


class LocalEditionTest(unittest.TestCase):
    def test_architecture_and_version_are_from_download(self):
        from imgledger import LedgerError
        from local_editions import export_identity, image_name
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as tmp:
            for variant, (_, _, arch, _) in EDITIONS.items():
                path = Path(tmp) / image_name(variant, '0.2.1-beta.10')
                path.touch()
                with patch('local_editions.inspect') as check:
                    self.assertEqual(export_identity(path, '1.2.3'), (path.stem, arch))
                    check.assert_called_once_with(path, variant, '0.2.1-beta.10')
                with self.assertRaises((ValueError, LedgerError)):
                    export_identity(path, '1.2.3')

    def test_unknown_disks_do_not_inherit_arm_templates(self):
        from local_editions import export_identity
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'custom.img'
            path.touch()
            self.assertEqual(export_identity(path, '1.2.3'), ('custom', 'unknown'))

    def test_no_overwrite_or_partial_output(self):
        from local_editions import stage_local
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            dest = root / 'images'
            with self.assertRaises(ValueError):
                stage_local(root, dest, '1.0.0')
            self.assertFalse(dest.exists())
            dest.mkdir()
            (dest / 'keep.img').write_bytes(b'keep')
            with self.assertRaisesRegex(ValueError, 'already exists'):
                stage_local(root, dest, '1.0.0')
            self.assertEqual((dest / 'keep.img').read_bytes(), b'keep')


if __name__ == '__main__':
    unittest.main()
