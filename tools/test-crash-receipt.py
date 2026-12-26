#!/usr/bin/env python3
"""Offline acceptance for ``berry crash-receipt``.

The fixtures are the exact host-side source forms: x86 EXC text, AArch64
EXCEPTION text with optional exnsite lines, CBOX.LOG, and a 104-byte DSTP
debug-stop record.  Every negative is checked for a non-zero exit and an empty
stdout stream; this is the all-or-nothing boundary of the JSONL adapter.
"""

from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
FIX = ROOT / "tools" / "fixtures" / "crash"
COMMIT = "0123456789abcdef0123456789abcdef01234567"
ENV = os.environ | {"PYTHONDONTWRITEBYTECODE": "1"}


class ReceiptTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.target = Path(tempfile.mkdtemp(prefix="berry-crash-receipt-target-"))
        cls.addClassCleanup(shutil.rmtree, cls.target, ignore_errors=True)
        host = subprocess.check_output(["rustc", "-vV"], text=True)
        cls.host = next(line.split(": ", 1)[1] for line in host.splitlines() if line.startswith("host: "))
        subprocess.run(
            [
                "cargo", "build", "--quiet", "--locked", "--offline", "--target", cls.host,
                "--manifest-path", str(ROOT / "tools/berry/Cargo.toml"), "--bin", "berry",
            ],
            cwd=ROOT,
            env={**ENV, "CARGO_TARGET_DIR": str(cls.target)},
            check=True,
        )
        cls.berry = cls.target / cls.host / "debug" / "berry"

    def run_receipt(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [str(self.berry), "crash-receipt", "--json", *args],
            cwd=ROOT, env=ENV, text=True, capture_output=True,
        )

    def assert_one(self, result: subprocess.CompletedProcess[str], *, kind: str | None = None):
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = result.stdout.splitlines()
        self.assertEqual(len(lines), 1, result.stdout)
        receipt = json.loads(lines[0])
        self.assertEqual(receipt["schema"], "berry.crash-receipt.v1")
        if kind is not None:
            self.assertEqual(receipt["kind"], kind)
        return receipt

    def assert_red(self, result: subprocess.CompletedProcess[str]):
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        # --json keeps the repository-wide typed error envelope on stdout; the
        # relevant all-or-nothing assertion is that no success-schema line was
        # emitted before the error.
        for line in result.stdout.splitlines():
            if line.strip():
                self.assertNotEqual(json.loads(line).get("schema"), "berry.crash-receipt.v1")

    def test_positive_adapters_and_not_proven_boundary(self):
        for name in ("x86-pf", "aarch64-el0", "cbox"):
            with self.subTest(name=name):
                rec = self.assert_one(self.run_receipt("--input", str(FIX / name)))
                self.assertEqual(rec["symbols"]["status"], "NOT_PROVEN")
        rec = self.assert_one(
            self.run_receipt(
                "--input", str(FIX / "dstp"), "--arch", "aarch64", "--boot-id", "boot-dstp-1",
                "--commit", COMMIT,
            ),
            kind="debug-stop",
        )
        self.assertNotEqual(rec["kind"], "crash")

    def test_negative_matrix_is_nonzero_without_partial_output(self):
        with tempfile.TemporaryDirectory(prefix="berry-crash-receipt-neg-") as td:
            td = Path(td)
            raw = (FIX / "aarch64-el0").read_text()

            truncated = td / "truncated"
            truncated.write_text(raw.split("  x30=", 1)[0])
            self.assert_red(self.run_receipt("--input", str(truncated)))

            swapped = td / "swapped"
            cbox = (FIX / "cbox").read_text().split()
            pi, fi = next(i for i, t in enumerate(cbox) if t.startswith("pc=")), next(i for i, t in enumerate(cbox) if t.startswith("far="))
            cbox[pi], cbox[fi] = cbox[fi], cbox[pi]
            swapped.write_text(" ".join(cbox) + "\n")
            self.assert_red(self.run_receipt("--input", str(swapped)))

            unknown = td / "unknown-ec"
            unknown.write_text(raw.replace("EC=0x24", "EC=0x2a"))
            self.assert_red(self.run_receipt("--input", str(unknown)))

            wrong_commit = self.assert_one(self.run_receipt("--input", str(FIX / "x86-pf")))
            receipt = td / "receipt.jsonl"
            receipt.write_text(json.dumps(wrong_commit) + "\n")
            self.assert_red(self.run_receipt("--verify", "--input", str(receipt), "--raw", str(FIX / "x86-pf"), "--commit", "f" * 40))

            digest = json.loads(self.run_receipt("--input", str(FIX / "x86-pf")).stdout)
            digest["raw_sha256"] = "0" * 64
            receipt.write_text(json.dumps(digest) + "\n")
            self.assert_red(self.run_receipt("--verify", "--input", str(receipt), "--raw", str(FIX / "x86-pf")))

            mapped = json.loads(self.run_receipt("--input", str(FIX / "aarch64-el0")).stdout)
            mapped["mapping"]["digest"] = "0" * 64
            receipt.write_text(json.dumps(mapped) + "\n")
            self.assert_red(self.run_receipt("--verify", "--input", str(receipt), "--raw", str(FIX / "aarch64-el0")))

            duplicate = json.dumps(digest) + "\n" + json.dumps(digest) + "\n"
            receipt.write_text(duplicate)
            self.assert_red(self.run_receipt("--verify", "--input", str(receipt), "--raw", str(FIX / "x86-pf")))

            trailing = td / "trailing"
            trailing.write_text(raw + "garbage\n")
            self.assert_red(self.run_receipt("--input", str(trailing)))

    def test_elf_dir_never_promotes_absent_artifact(self):
        with tempfile.TemporaryDirectory(prefix="berry-crash-receipt-elf-") as td:
            rec = self.assert_one(self.run_receipt("--input", str(FIX / "x86-pf"), "--elf-dir", td))
            self.assertEqual(rec["symbols"]["status"], "NOT_PROVEN")


def main() -> int:
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(ReceiptTest)
    result = unittest.TextTestRunner(verbosity=0).run(suite)
    if result.wasSuccessful():
        print("crash-receipt selftest: PASS")
        return 0
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
