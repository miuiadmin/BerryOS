#!/usr/bin/env python3
"""Offline internal bundle, public release and single-edition FAT16 checks."""
import json
from pathlib import Path
import runpy
import shutil
import sys
import tempfile
import unittest

import mkfat
from release_assets import (BUNDLE, DATA_DISK, RECORD, SUMS, digest, editions_for,
                            public_names, stage, x86_bundle)

verify = runpy.run_path(str(Path(__file__).with_name('verify-release-set.py')))['verify']
TAG, COMMIT, RUN = 'v0.2.1-beta.18', 'a' * 40, '42'


def checksums(folder, names, sums=SUMS):
    (folder / sums).write_text(''.join(f'{digest(folder / n)}  {n}\n' for n in names), encoding='ascii')


class ReleaseDataTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.bundle = self.root / 'bundle-x86-headless'
        self.public = self.root / 'public'
        record = dict(schema=1, version=TAG[1:], ref='refs/tags/' + TAG, event='push',
                      repository='miuiadmin/BerryOS', commit=COMMIT, run_id=RUN)
        for key, _, _, files in editions_for(TAG).values():
            folder = self.root / ('bundle-' + key)
            folder.mkdir()
            (folder / RECORD).write_text(json.dumps(record))
            for name in files:
                if name not in (BUNDLE, DATA_DISK):
                    (folder / name).write_bytes(name.encode('ascii'))
            if folder == self.bundle:
                (folder / DATA_DISK).write_bytes(mkfat.build_data_disk()[0])
                x86_bundle(folder, seal=True)
            else:
                checksums(folder, (*files, RECORD))
        self.names, self.sums = public_names('x86-headless', TAG[1:])

    def test_complete_deterministic_bundle_and_public_names(self):
        hashes = x86_bundle(self.bundle)
        self.assertEqual((self.bundle / DATA_DISK).read_bytes(), mkfat.build_data_disk()[0])
        stage(self.root, self.public, TAG)
        self.assertEqual(len(list(self.public.iterdir())), 23)
        result = verify(self.public, TAG, COMMIT, RUN)
        self.assertEqual(self.names[DATA_DISK], 'berryos-0.2.1-beta.18-core-x86_64.data.img')
        self.assertEqual(result['images'][self.names[DATA_DISK]], hashes[DATA_DISK])
        for folder, names in ((self.bundle, {n: n for n in self.names}), (self.public, self.names)):
            doc = json.loads((folder / names[BUNDLE]).read_bytes())
            self.assertEqual(doc['edition'], 'core-x86_64')
            self.assertEqual(doc['items'], [dict(path=name, size=(folder / name).stat().st_size,
                                                  sha256=hashes[old])
                                           for old, name in names.items() if old != BUNDLE])

    def test_version_gate_and_standalone_editions(self):
        for tag in ('v0.2.1-beta.16', 'v0.2.1-beta.17'):
            self.assertEqual(sum(len(row[3]) + 1 for row in editions_for(tag).values()) + 1, 21)
            self.assertNotIn(DATA_DISK, public_names('x86-headless', tag[1:])[0])
        self.assertIn(DATA_DISK, editions_for('v0.2.2-beta.1')['x86-headless'][3])
        stage(self.root, self.public, TAG)
        for variant in ('full', 'shell', 'x86-headless'):
            names, sums = public_names(variant, TAG[1:])
            folder = self.root / variant
            folder.mkdir()
            for name in (*names.values(), sums):
                shutil.copyfile(self.public / name, folder / name)
            result = verify(folder, TAG, COMMIT, RUN, edition=variant)
            self.assertEqual(len(result['images']), 2 if variant == 'x86-headless' else 1)
            if variant == 'x86-headless':
                (folder / names[DATA_DISK]).unlink()
                with self.assertRaisesRegex(ValueError, 'missing'):
                    verify(folder, TAG, COMMIT, RUN, edition=variant)

    def test_seal_rejects_bad_version_and_truncated_seed_without_partial_output(self):
        for member in (BUNDLE, SUMS):
            (self.bundle / member).unlink()
        record = self.bundle / RECORD
        original = record.read_bytes()
        record.write_text(json.dumps({'version': '0.2.1-beta.018'}))
        with self.assertRaisesRegex(ValueError, 'version'):
            x86_bundle(self.bundle, seal=True)
        record.write_bytes(original)
        (self.bundle / DATA_DISK).write_bytes(b'short')
        with self.assertRaisesRegex(ValueError, 'FAT16 geometry'):
            x86_bundle(self.bundle, seal=True)
        for member in (BUNDLE, SUMS):
            self.assertFalse((self.bundle / member).exists())

    def test_missing_extra_or_linked_disk_rejected_before_publication(self):
        disk = self.bundle / DATA_DISK
        backup = disk.rename(self.root / 'copy.img')
        with self.assertRaisesRegex(ValueError, 'missing'):
            x86_bundle(self.bundle)
        with self.assertRaisesRegex(ValueError, 'missing'):
            stage(self.root, self.public, TAG)
        self.assertFalse(self.public.exists())
        disk.symlink_to(backup)
        with self.assertRaisesRegex(ValueError, 'regular file'):
            x86_bundle(self.bundle)
        disk.unlink()
        backup.rename(disk)
        (self.bundle / 'extra.vmdk').touch()
        with self.assertRaisesRegex(ValueError, 'unexpected'):
            x86_bundle(self.bundle)

    def test_manifest_path_size_and_digest_even_with_new_checksums(self):
        path = self.bundle / BUNDLE
        original = path.read_bytes()
        for key, bad in (('size', 1), ('sha256', '0' * 64), ('path', '../' + DATA_DISK)):
            with self.subTest(key=key):
                doc = json.loads(original)
                next(i for i in doc['items'] if i['path'] == DATA_DISK)[key] = bad
                path.write_text(json.dumps(doc, indent=2, sort_keys=True) + '\n')
                checksums(self.bundle, self.names)
                with self.assertRaisesRegex(ValueError, 'bundle manifest'):
                    x86_bundle(self.bundle)
                with self.assertRaisesRegex(ValueError, 'bundle manifest'):
                    stage(self.root, self.public, TAG)
                self.assertFalse(self.public.exists())

    def test_bad_geometry_even_with_matching_manifest_and_checksums(self):
        stage(self.root, self.public, TAG)
        disk = self.public / self.names[DATA_DISK]
        with disk.open('r+b') as stream:
            stream.seek(mkfat.DATA_DISK_HIDDEN * mkfat.SECTOR + 13)  # BPB sectors per cluster
            stream.write(b'\0')
        with self.assertRaisesRegex(ValueError, 'checksum mismatch'):
            verify(self.public, TAG, COMMIT, RUN)
        manifest = self.public / self.names[BUNDLE]
        doc = json.loads(manifest.read_bytes())
        next(i for i in doc['items'] if i['path'] == disk.name)['sha256'] = digest(disk)
        manifest.write_text(json.dumps(doc, indent=2, sort_keys=True) + '\n')
        checksums(self.public, self.names.values(), self.sums)
        with self.assertRaisesRegex(ValueError, 'FAT16 geometry'):
            verify(self.public, TAG, COMMIT, RUN)


if __name__ == '__main__':
    if sys.argv[1:] == ['--self-test']:
        sys.argv.pop()
    unittest.main()
