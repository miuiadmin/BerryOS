"""Offline bundle checks use fixtures and never contact GitHub."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("verify-image-bundle.py").resolve()
SHA = "a" * 40


class BundleTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.record = {
            "schema": 1, "version": "0.2.1-beta.1", "repository": "miuiadmin/BerryOS",
            "commit": SHA, "run_id": "123", "event": "push", "ref": "refs/heads/main",
        }
        self.names = ("berryos.img", "manifest.txt", "boot-serial.log", "build-record.json")
        for name in self.names[:-1]:
            (self.root / name).write_bytes(b"fixture")
        (self.root / "boot-serial.log").write_bytes(
            b"EFI fixture\r\n1BerryOS boot 0.2.1-beta.1 (abc123 rustc1.97.0 dbg)\r\n"
        )
        self.write_record()

    def write_record(self):
        (self.root / "build-record.json").write_text(json.dumps(self.record), encoding="utf-8")
        self.manifest = self.root / "SHA256SUMS.txt"
        self.manifest.write_text("".join(
            f"{hashlib.sha256((self.root / name).read_bytes()).hexdigest()}  {name}\n"
            for name in self.names
        ), encoding="ascii")

    def run_verify(self, *args):
        return subprocess.run([sys.executable, SCRIPT, self.root, "--commit", SHA,
                               "--run-id", "123", *args], capture_output=True, text=True)

    def assert_rejected(self, diagnostic, *args):
        result = self.run_verify(*args)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn(diagnostic, result.stderr)

    def test_bundle_matches_run(self):
        result = self.run_verify()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), self.record)

    def test_other_run_with_valid_checksums(self):
        self.record["run_id"] = "124"
        self.write_record()
        self.assert_rejected("does not match expected run_id")

    def test_serial_log_changed(self):
        (self.root / "boot-serial.log").write_bytes(b"different")
        self.assert_rejected("SHA-256 mismatch: boot-serial.log")

    def test_checksum_names_are_closed(self):
        for name in ("../berryos.img", "unknown", "manifest.txt"):
            with self.subTest(name=name):
                self.write_record()
                with self.manifest.open("a", encoding="ascii") as stream:
                    stream.write(f"{'0' * 64}  {name}\n")
                self.assert_rejected("unexpected, invalid, or duplicate checksum entry")

    def test_omitted_file(self):
        lines = self.manifest.read_text(encoding="ascii").splitlines()
        self.manifest.write_text("\n".join(lines[:-1]), encoding="ascii")
        self.assert_rejected("does not cover the four expected files")

    def test_dispatch_requires_explicit_event_and_ref(self):
        self.record.update(event="workflow_dispatch", ref="refs/heads/test")
        self.write_record()
        self.assert_rejected("does not match expected event/ref")
        result = self.run_verify("--event", "workflow_dispatch", "--ref", "refs/heads/test")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_empty_log_with_valid_checksums(self):
        (self.root / "boot-serial.log").write_bytes(b"")
        self.write_record()
        self.assert_rejected("boot serial log is empty")

    def test_boot_version_matches_with_serial_prefix(self):
        result = self.run_verify("--require-boot-version")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_first_banner_version_mismatch_with_valid_checksums(self):
        path = self.root / "boot-serial.log"
        correct = path.read_bytes()
        path.write_bytes(b"1BerryOS boot 0.2.1-beta.2 (abc123)\n" + correct)
        self.write_record()
        self.assert_rejected("first boot banner version does not match build record", "--require-boot-version")

    def test_nonempty_log_without_banner_with_valid_checksums(self):
        (self.root / "boot-serial.log").write_bytes(b"EFI started, no kernel banner\n")
        self.write_record()
        self.assertEqual(self.run_verify().returncode, 0)
        self.assert_rejected("boot serial log has no BerryOS boot banner", "--require-boot-version")

    def shell_fixture(self, serial):
        self.names = ("berryos-shell.img", "berryos-cli.manifest.txt", "cli-boot-serial.log", "build-record.json")
        for name in self.names[:2]:
            (self.root / name).write_bytes(b"raw fixture")
        (self.root / self.names[2]).write_bytes(b"BerryOS boot 0.2.1-beta.1 (fixture)\r\n" + serial)
        self.write_record()

    def test_shell_artifact_uses_own_files_and_command_evidence(self):
        self.shell_fixture(b"bsh> type guifbd\n\nguifbd not found\ncli-efi-ok\n")
        self.assertEqual(self.run_verify("--variant", "shell").returncode, 0)
        self.assert_rejected("unexpected, invalid, or duplicate checksum entry")

    def test_shell_rejects_transcript_without_same_boot_command_result(self):
        for tail in (b"bsh> run echo cli-efi-ok\n", b"bsh>\nguifbd not found\nBerryOS boot 0.2.1-beta.1 (next)\ncli-efi-ok\n"):
            with self.subTest(tail=tail):
                self.shell_fixture(tail)
                self.assert_rejected("no complete CLI EFI command evidence", "--variant", "shell")

    def test_flat_release_selects_each_checksum_table(self):
        self.manifest.rename(self.root / "SHA256SUMS-image.txt")
        self.shell_fixture(b"bsh>\nguifbd not found\ncli-efi-ok\n")
        self.manifest.rename(self.root / "SHA256SUMS-shell.txt")
        for variant in ("full", "shell"):
            with self.subTest(variant=variant):
                res = self.run_verify("--variant", variant, "--layout", "release")
                self.assertEqual(res.returncode, 0, res.stderr)
        self.assert_rejected("missing or non-regular bundle file: SHA256SUMS.txt", "--variant", "shell")

    def test_tag_mismatch_with_valid_checksums(self):
        self.record["ref"] = "refs/tags/v0.2.1-beta.2"
        self.write_record()
        self.assert_rejected("tag/version mismatch")


if __name__ == "__main__":
    unittest.main()
