"""Negative tests on the actual three-boot evidence and disk, never a fake image."""
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest
from unittest.mock import patch

import bsh_artifact as A


class Artifact(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.bundle = Path(tmp.name) / 'bundle'
        shutil.copytree(BUNDLE, self.bundle)
        self.image, = self.bundle.glob('*.img')

    def reject(self, pin=None, identity=None):
        with self.assertRaises(ValueError):
            A.verify(self.bundle, LOGS, COMMIT, pin or PIN, identity or IDENTITY)

    def test_one_byte_and_truncation(self):
        data = self.image.read_bytes()
        self.image.write_bytes(data[:-1] + bytes([data[-1] ^ 1]))
        self.reject()
        self.image.write_bytes(data[:-512])
        self.reject()

    def test_identity_and_packages(self):
        level, version, packages = IDENTITY
        self.reject(identity=(level + 1, version, packages))
        self.reject(identity=(level, '0.0.0-beta.9999', packages))
        self.reject(identity=(level, version, {**packages, 'bsh': '99.0.0'}))
        self.reject(pin='0' * 64)

    def test_promotion_and_extra_media(self):
        manifest = self.bundle / 'manifest.json'
        original = manifest.read_bytes()
        obj = json.loads(original)
        obj['release'] = True
        manifest.write_text(json.dumps(obj))
        self.reject(pin=A.H(manifest.read_bytes()))
        manifest.write_bytes(original)
        (self.bundle / 'duplicate.vdi').touch()
        self.reject()

    def test_ledger_and_symlink(self):
        checks = self.bundle / 'SHA256SUMS.txt'
        checks.write_bytes(b'')
        self.reject()
        checks.unlink()
        checks.symlink_to((BUNDLE / checks.name).resolve())
        self.reject()

    def test_archive_membership(self):
        original = A.mkapp._cpio_entries_typed
        def extra(data):
            yield from original(data)
            yield (b'bin/other', 0o100755, b'')
        with patch.object(A.mkapp, '_cpio_entries_typed', extra):
            self.reject()


if __name__ == '__main__':
    BUNDLE, LOGS = map(Path, sys.argv[1:3])
    COMMIT = sys.argv[3]
    IDENTITY = A.source(COMMIT)
    PIN = A.H((BUNDLE / 'manifest.json').read_bytes())
    A.verify(BUNDLE, LOGS, COMMIT, PIN, IDENTITY)
    unittest.main(argv=sys.argv[:1])
