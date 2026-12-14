#!/usr/bin/env python3
"""Release naming, integrity and compatibility contract."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from release_assets import EDITIONS, RECORD, digest, public_names, resolve, stage


class EditionTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.dest = self.root / 'public-assets'
        self.version = '0.2.1-beta.10'
        self.tag = 'v' + self.version
        record = json.dumps(dict(repository='miuiadmin/BerryOS', version=self.version,
                                 ref='refs/tags/' + self.tag, event='push')).encode()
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


if __name__ == '__main__':
    unittest.main()
