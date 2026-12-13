"""Test publication and failure boundaries without a qemu-img dependency."""

import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch


CODE = runpy.run_path(str(Path(__file__).with_name("derive-vm-disk.py")))
derive = CODE["derive"]


class DiskTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.raw = self.root / "input.img"
        self.raw.write_bytes(b"A" * 512)
        self.digest = hashlib.sha256(self.raw.read_bytes()).hexdigest()
        self.output = self.root / "candidate.vdi"

    def fake(self, *, compare_error=False, size=512):
        def command(*args):
            if args[0] == "convert":
                args[-1].write_bytes(b"converted")
            elif args[0] == "info":
                return json.dumps({"format": "vdi", "virtual-size": size})
            elif args[0] == "compare" and compare_error:
                raise subprocess.CalledProcessError(1, args)
        return patch.dict(derive.__globals__, qemu_img=command)

    def test_publishes_only_after_equivalence(self):
        with self.fake():
            r = derive(self.raw, self.output, self.digest)
        self.assertEqual(r["acceptance"], "sector-equivalent-only")
        self.assertEqual(r["disk_sha256"], hashlib.sha256(b"converted").hexdigest())
        self.assertEqual(self.output.read_bytes(), b"converted")
        with self.assertRaisesRegex(ValueError, "already exists"):
            derive(self.raw, self.output, self.digest)
        self.assertEqual(self.output.read_bytes(), b"converted")

    def test_equivalence_or_size_failure_leaves_nothing(self):
        for options, error in [({"compare_error": True}, subprocess.CalledProcessError),
                               ({"size": 1024}, ValueError)]:
            with self.subTest(options=options), self.fake(**options), self.assertRaises(error):
                derive(self.raw, self.output, self.digest)
            self.assertEqual(list(self.root.iterdir()), [self.raw])

    def test_concurrent_destination_is_not_replaced(self):
        def command(*args):
            if args[0] == "convert":
                args[-1].write_bytes(b"candidate")
            elif args[0] == "info":
                return json.dumps({"format": "vdi", "virtual-size": 512})
            elif args[0] == "compare":
                self.output.write_bytes(b"other writer")
        with patch.dict(derive.__globals__, qemu_img=command), self.assertRaises(FileExistsError):
            derive(self.raw, self.output, self.digest)
        self.assertEqual(self.output.read_bytes(), b"other writer")
        self.assertCountEqual(self.root.iterdir(), [self.raw, self.output])

    def test_wrong_source_digest_precedes_conversion(self):
        with patch.dict(derive.__globals__, qemu_img=lambda *args: self.fail("premature conversion")):
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                derive(self.raw, self.output, "0" * 64)
        self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()
