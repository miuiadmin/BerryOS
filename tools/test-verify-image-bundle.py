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

    def test_disk_architecture_and_mixed_components(self):
        from mkcpio import build_archive
        from mkimage import build_image

        def elf(machine):
            data = bytearray(64)
            data[:7] = b"\x7fELF\x02\x01\x01"
            data[18:20] = machine.to_bytes(2, "little")
            return bytes(data)

        def efi(machine):
            data = bytearray(158)
            data[:2] = b"MZ"
            data[60:64] = (64).to_bytes(4, "little")
            data[64:68] = b"PE\0\0"
            data[68:70] = machine.to_bytes(2, "little")
            data[84:86] = (70).to_bytes(2, "little")
            data[88:90] = b"\x0b\x02"
            data[156:158] = (10).to_bytes(2, "little")
            return bytes(data)

        def pack(loader, kernel, shell, path="/EFI/BOOT/BOOTAA64.EFI", extra=()):
            archive = build_archive([(b"bin/bsh", elf(shell)), *extra])
            image, _ = build_image([
                (path, efi(loader)),
                ("/KERNEL.ELF", elf(kernel)), ("/INITRD.BIN", archive),
            ], 9)
            (self.root / self.names[0]).write_bytes(image)
            self.write_record()

        pack(0xAA64, 183, 183)
        result = self.run_verify("--require-arch", "aarch64")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_rejected("BOOTX64.EFI", "--require-arch", "x86_64")
        for loader, kernel, shell, diagnostic in [
            (0x8664, 183, 183, "expected COFF machine"),
            (0xAA64, 62, 183, "/KERNEL.ELF: expected"),
            (0xAA64, 183, 62, "/INITRD.BIN:bin/bsh: expected"),
        ]:
            with self.subTest(diagnostic=diagnostic):
                pack(loader, kernel, shell)
                self.assert_rejected(diagnostic, "--require-arch", "aarch64")

        pack(0x8664, 62, 62, "/EFI/BOOT/BOOTX64.EFI")
        result = self.run_verify("--require-arch", "x86_64")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_rejected("BOOTAA64.EFI", "--require-arch", "aarch64")

        # A flat Release keeps both images beside one another. Never check the
        # full disk when the Shell checksum table was selected (or vice versa).
        stamp = (b"etc/berry-variant", b"shell\n")
        strict = ("--require-arch", "aarch64", "--require-variant-stamp")
        pack(0xAA64, 183, 183, extra=[stamp])
        self.assert_rejected("unexpected etc/berry-variant", *strict)
        pack(0xAA64, 183, 183)
        self.manifest.rename(self.root / "SHA256SUMS-image.txt")
        self.shell_fixture(
            b"bsh> type guifbd\nguifbd not found\n"
            b"bsh is /bin/bsh\ncli-efi-ok\n"
            b"mem: total=128K reserved=16K alloc=32K free=80K committed=48K\n"
            b"bsh> "
        )
        for extra, reason in [([], "etc/berry-variant"),
                              ([(stamp[0], b"shell")], "etc/berry-variant"),
                              ([stamp, (b"bin/gui-wmd", b"unexpected")], "desktop entry")]:
            pack(0xAA64, 183, 183, extra=extra)
            self.assert_rejected(reason, "--variant", "shell", *strict)
        pack(0xAA64, 183, 62, extra=[stamp])
        self.assert_rejected("/INITRD.BIN:bin/bsh", "--variant", "shell", *strict)
        pack(0xAA64, 183, 183, extra=[stamp])
        self.manifest.rename(self.root / "SHA256SUMS-shell.txt")
        for variant in ("full", "shell"):
            result = self.run_verify("--layout", "release", "--variant", variant, *strict)
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_variant_stamp_is_a_single_regular_file(self):
        from image_arch import verify_variant
        regular = (b"etc/berry-variant", 0o100644, b"shell\n")
        for entries in ([regular, regular], [(regular[0], 0o120777, regular[2])]):
            with self.assertRaisesRegex(ValueError, "unique regular"):
                verify_variant(entries, "shell")
        for executable in (b"berry-launcher", b"guifbd", b"gui-wmd", b"gui-inputd"):
            with self.assertRaisesRegex(ValueError, "desktop entry"):
                verify_variant([regular, (b"bin/" + executable, 0o100755, b"")], "shell")

    def test_variant_stamp_requires_arch(self):
        result = self.run_verify("--require-variant-stamp")
        self.assertEqual(result.returncode, 2)
        self.assertIn("requires --require-arch", result.stderr)

    def test_bundle_matches_run(self):
        result = self.run_verify()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), self.record)
        # Legacy mode remains byte-for-byte stable when the opt-in identity
        # flags are absent.
        self.assertEqual(result.stdout, json.dumps(self.record, sort_keys=True) + "\n")

    def identity_pack(self, *, stamp_ident=None, banner_ident=None, level=1,
                      manifest_level=None, duplicate_stamp=False):
        """Build a real ARM64 FAT fixture with a manifest and .berryver."""
        from mkcpio import build_archive
        from mkimage import build_image, build_manifest

        def elf(machine):
            data = bytearray(64)
            data[:7] = b"\x7fELF\x02\x01\x01"
            data[18:20] = machine.to_bytes(2, "little")
            return bytes(data)

        def efi(machine):
            data = bytearray(158)
            data[:2] = b"MZ"
            data[60:64] = (64).to_bytes(4, "little")
            data[64:68] = b"PE\0\0"
            data[68:70] = machine.to_bytes(2, "little")
            data[84:86] = (70).to_bytes(2, "little")
            data[88:90] = b"\x0b\x02"
            data[156:158] = (10).to_bytes(2, "little")
            return bytes(data)

        ident = stamp_ident or SHA[:12]
        banner = banner_ident or SHA[:12]
        stamp = f"{ident}|level {level}|v{self.record['version']}".encode("ascii")
        archive_items = [(b".berryver", stamp)]
        if duplicate_stamp:
            archive_items.append((b".berryver", stamp))
        archive_items.append((b"bin/bsh", elf(183)))
        rootfs = build_archive(archive_items)
        puts = [
            ("/EFI/BOOT/BOOTAA64.EFI", efi(0xAA64)),
            ("/HELLO.TXT", b"hello"),
            ("/KERNEL.ELF", elf(183)),
            ("/INITRD.BIN", rootfs),
        ]
        image, _ = build_image(puts, 9)
        (self.root / "berryos.img").write_bytes(image)
        (self.root / "manifest.txt").write_bytes(
            build_manifest(puts, platform_revision=(level if manifest_level is None
                                                     else manifest_level)))
        (self.root / "boot-serial.log").write_bytes(
            f"EFI fixture\r\n1BerryOS boot {self.record['version']} "
            f"({banner} rustc1.97.0 dbg)\r\n".encode("ascii"))
        self.write_record()

    def identity_args(self, level=1):
        return ("--require-build-identity", "--expected-level", str(level),
                "--require-arch", "aarch64")

    def test_build_identity_binds_banner_berryver_and_manifest(self):
        self.identity_pack()
        result = self.run_verify(*self.identity_args())
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_build_identity_rejects_wrong_sha12_dirty_and_nogit(self):
        self.identity_pack(banner_ident="b" * 12)
        self.assert_rejected("SHA12", *self.identity_args())
        self.identity_pack(stamp_ident="b" * 12)
        self.assert_rejected(".berryver SHA12", *self.identity_args())
        for ident in (SHA[:12] + "-dirty", "nogit"):
            self.identity_pack(stamp_ident=ident, banner_ident=ident)
            self.assert_rejected("complete BerryOS boot banner", *self.identity_args())

    def test_build_identity_rejects_wrong_level_duplicate_stamp_and_crlf(self):
        self.identity_pack()
        self.assert_rejected(".berryver level", *self.identity_args(level=2))

        self.identity_pack(manifest_level=2)
        self.assert_rejected("build identity manifest", *self.identity_args())

        self.identity_pack(duplicate_stamp=True)
        self.assert_rejected("exactly one .berryver", *self.identity_args())

        self.identity_pack()
        manifest = self.root / "manifest.txt"
        manifest.write_bytes(manifest.read_bytes().replace(b"\n", b"\r\n"))
        self.write_record()
        self.assert_rejected("build identity manifest", *self.identity_args())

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

    def shell_ok(self):
        return (
            b"bsh> type guifbd\nguifbd not found\n"
            b"bsh is /bin/bsh\ncli-efi-ok\n"
            b"mem: total=128K reserved=16K alloc=32K free=80K committed=48K\n"
            b"bsh> "
        )

    def test_shell_artifact_uses_own_files_and_command_evidence(self):
        self.shell_fixture(self.shell_ok())
        self.assertEqual(self.run_verify("--variant", "shell").returncode, 0)
        self.assert_rejected("unexpected, invalid, or duplicate checksum entry")

    def test_shell_requires_bsh_identity_memory_and_return_prompt(self):
        good = self.shell_ok()
        for bad, reason in [
            (good.replace(b"bsh is /bin/bsh", b"bsh is /bin/sh"), "no complete CLI EFI command evidence"),
            (good.replace(b"mem: total=128K reserved=16K alloc=32K free=80K committed=48K", b"free: 80K"), "no complete CLI EFI command evidence"),
            (good[:-5], "no complete CLI EFI command evidence"),
            (good.replace(b"bsh> ", b"bsh>", 1), "no complete CLI EFI command evidence"),
        ]:
            with self.subTest(bad=bad):
                self.shell_fixture(bad)
                self.assert_rejected(reason, "--variant", "shell")

    def test_shell_rejects_transcript_without_same_boot_command_result(self):
        for tail in (
            b"bsh> run echo cli-efi-ok\n",
            b"bsh> type guifbd\nguifbd not found\nBerryOS boot 0.2.1-beta.1 (next)\ncli-efi-ok\n",
        ):
            with self.subTest(tail=tail):
                self.shell_fixture(tail)
                self.assert_rejected("no complete CLI EFI command evidence", "--variant", "shell")

    def test_flat_release_selects_each_checksum_table(self):
        self.manifest.rename(self.root / "SHA256SUMS-image.txt")
        self.shell_fixture(self.shell_ok())
        self.manifest.rename(self.root / "SHA256SUMS-shell.txt")
        for variant in ("full", "shell"):
            with self.subTest(variant=variant):
                res = self.run_verify("--variant", variant, "--layout", "release")
                self.assertEqual(res.returncode, 0, res.stderr)
        self.assert_rejected("missing or non-regular bundle file: SHA256SUMS.txt", "--variant", "shell")

    def shell_identity_pack(self, *, manifest_level=None):
        """Local Shell artifact bundle with a complete build-identity stamp."""
        from mkcpio import build_archive
        from mkimage import build_image, build_manifest

        def elf(machine):
            data = bytearray(64)
            data[:7] = b"\x7fELF\x02\x01\x01"
            data[18:20] = machine.to_bytes(2, "little")
            return bytes(data)

        def efi(machine):
            data = bytearray(158)
            data[:2] = b"MZ"
            data[60:64] = (64).to_bytes(4, "little")
            data[64:68] = b"PE\0\0"
            data[68:70] = machine.to_bytes(2, "little")
            data[84:86] = (70).to_bytes(2, "little")
            data[88:90] = b"\x0b\x02"
            data[156:158] = (10).to_bytes(2, "little")
            return bytes(data)

        ident, level = SHA[:12], 1
        rootfs = build_archive([
            (b".berryver", f"{ident}|level {level}|v{self.record['version']}".encode("ascii")),
            (b"etc/berry-variant", b"shell\n"),
            (b"bin/bsh", elf(183)),
        ])
        puts = [
            ("/EFI/BOOT/BOOTAA64.EFI", efi(0xAA64)),
            ("/HELLO.TXT", b"hello"),
            ("/KERNEL.ELF", elf(183)),
            ("/INITRD.BIN", rootfs),
        ]
        image, _ = build_image(puts, 9)
        for stale in ("berryos.img", "manifest.txt", "boot-serial.log"):
            (self.root / stale).unlink(missing_ok=True)
        self.names = ("berryos-shell.img", "berryos-cli.manifest.txt",
                      "cli-boot-serial.log", "build-record.json")
        (self.root / "berryos-shell.img").write_bytes(image)
        (self.root / "berryos-cli.manifest.txt").write_bytes(
            build_manifest(puts, platform_revision=(level if manifest_level is None
                                                     else manifest_level)))
        (self.root / "cli-boot-serial.log").write_bytes(
            f"EFI fixture\r\nBerryOS boot {self.record['version']} "
            f"({ident} rustc1.97.0 dbg)\r\n".encode("ascii") + self.shell_ok())
        self.write_record()

    def test_shell_build_identity_reads_its_own_local_manifest(self):
        args = ("--variant", "shell", "--require-arch", "aarch64",
                "--require-variant-stamp", "--require-build-identity",
                "--expected-level", "1")
        self.shell_identity_pack()
        result = self.run_verify(*args)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.shell_identity_pack(manifest_level=2)
        self.assert_rejected("build identity manifest", *args)

    def test_tag_mismatch_with_valid_checksums(self):
        self.record["ref"] = "refs/tags/v0.2.1-beta.2"
        self.write_record()
        self.assert_rejected("tag/version mismatch")


if __name__ == "__main__":
    unittest.main()
