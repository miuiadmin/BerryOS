"""Version inventory checks against a disposable Git history."""

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import ver_inventory


SCRIPT = Path(__file__).with_name("ver_inventory.py").resolve()


class InventoryTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.git("init", "-q")
        self.write("Cargo.toml", '[workspace.package]\nversion="0.2.1-beta.1"\n')
        self.write("tools/abi.toml", '[other]\nlevel=99\n[platform]\nlevel=2\n')
        self.write("kernel/Cargo.toml", '[package]\nname="kernel"\nversion.workspace=true\n')
        self.write("user/Cargo.toml", '[workspace.package]\nversion="0.4.0"\n')
        self.write("user/ui/Cargo.toml", '[package]\nname="ui"\nversion.workspace=true\n')
        self.write("user/bridge/Cargo.toml", '[package]\nname="bridge"\nworkspace="../.."\nversion.workspace=true\n')
        self.write("tool/Cargo.toml", '[dependencies.demo]\nversion="9.0.0"\n[package]\nname="tool"\nversion="0.7.0"\n')
        self.write("user/apps/demo/manifest.toml", '[app]\nid="demo"\nversion="0.1.0"\n')
        self.git("add", ".")
        self.git("-c", "user.name=Test", "-c", "user.email=fixture@example.invalid", "-c",
                 "commit.gpgsign=false", "commit", "-qm", "fixture")

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.root, text=True).strip()

    def write(self, path, text):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text, encoding="utf-8")

    def run_inventory(self, *args):
        return subprocess.run([sys.executable, SCRIPT, *args], cwd=self.root, text=True, capture_output=True)

    def test_sources_use_committed_sections_and_workspace(self):
        self.write("Cargo.toml", '[workspace.package]\nversion="1.0.0"\n')
        result = self.run_inventory()
        self.assertEqual(result.returncode, 0, result.stderr)
        data = json.loads(result.stdout)
        self.assertEqual((data["commit"], data["system_version"], data["platform_level"]),
                         (self.git("rev-parse", "HEAD"), "0.2.1-beta.1", 2))
        self.assertEqual({c["name"]: (c["version"], c["version_source"]) for c in data["cargo_packages"]}, {
            "kernel": ("0.2.1-beta.1", "Cargo.toml"), "ui": ("0.4.0", "user/Cargo.toml"),
            "bridge": ("0.2.1-beta.1", "Cargo.toml"), "tool": ("0.7.0", "tool/Cargo.toml"),
        })
        self.assertEqual(data["app_manifests"][0]["version"], "0.1.0")

    def test_delta_keeps_system_app_and_component_versions_separate(self):
        before = self.git("rev-parse", "HEAD")
        self.write("Cargo.toml", '[workspace.package]\nversion="0.2.1-beta.2"\n')
        self.write("user/ui/Cargo.toml", '[package]\nname="ui"\nversion="0.4.0"\n')
        self.write("user/apps/demo/manifest.toml", '[app]\nid="demo"\nversion="0.2.0"\n')
        self.write("extra/Cargo.toml", '[package]\nname="extra"\nversion="0.1.0"\n')
        self.git("rm", "tool/Cargo.toml")
        self.git("add", ".")
        self.git("-c", "user.name=Test", "-c", "user.email=fixture@example.invalid", "-c",
                 "commit.gpgsign=false", "commit", "-qm", "version changes")
        after = self.git("rev-parse", "HEAD")
        self.write("Cargo.toml", '[workspace.package]\nversion="9.9.9"\n')
        historical = self.run_inventory("--revision", before)
        self.assertEqual(historical.returncode, 0, historical.stderr)
        old = json.loads(historical.stdout)
        self.assertEqual((old["schema"], old["commit"], old["system_version"]), (1, before, "0.2.1-beta.1"))
        self.assertEqual(old["app_manifests"][0]["version"], "0.1.0")
        out = self.run_inventory("--compare-from", before, "--expect-beta-tag", "v0.2.1-beta.2")
        self.assertEqual(out.returncode, 0, out.stderr)
        delta = json.loads(out.stdout)
        self.assertEqual(delta["kind"], "component-version-delta")
        self.assertEqual(delta["before"], {"commit": before, "system_version": "0.2.1-beta.1", "platform_level": 2})
        self.assertEqual(delta["after"], {"commit": after, "system_version": "0.2.1-beta.2", "platform_level": 2})
        cargo = {row["path"]: row for row in delta["cargo_packages"]}
        self.assertEqual(list(cargo), sorted(cargo))
        self.assertIsNone(cargo["extra/Cargo.toml"]["before"])
        self.assertIsNone(cargo["tool/Cargo.toml"]["after"])
        self.assertEqual(cargo["kernel/Cargo.toml"]["after"]["version"], "0.2.1-beta.2")
        self.assertEqual(cargo["user/bridge/Cargo.toml"]["after"]["version_source"], "Cargo.toml")
        ui = cargo["user/ui/Cargo.toml"]
        self.assertEqual(ui["before"]["version"], ui["after"]["version"])
        self.assertNotEqual(ui["before"]["version_source"], ui["after"]["version_source"])
        self.assertEqual(delta["app_manifests"][0]["after"]["version"], "0.2.0")

    def test_delta_same_revision_and_invalid_base(self):
        same = self.run_inventory("--compare-from", "HEAD")
        self.assertEqual(same.returncode, 0, same.stderr)
        data = json.loads(same.stdout)
        self.assertEqual((data["cargo_packages"], data["app_manifests"]), ([], []))
        bad = self.run_inventory("--compare-from", "no-such-ref")
        self.assertEqual(bad.returncode, 1)
        self.assertEqual(bad.stdout, "")

    def test_beta_match_and_wrong_tag(self):
        for tag, rc in [("v0.2.1-beta.1", 0), ("v0.2.1-beta.2", 1), ("v1.0.0", 1)]:
            with self.subTest(tag=tag):
                result = self.run_inventory("--expect-beta-tag", tag)
                self.assertEqual(result.returncode, rc, result.stderr)
                if rc:
                    self.assertEqual(result.stdout, "")


class MainlineFlagTest(unittest.TestCase):
    """--require-mainline-jobs gates tagging on the same-SHA mainline jobs (offline)."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.git("init", "-q")
        self.write("Cargo.toml", '[workspace.package]\nversion="0.2.1-beta.1"\n')
        self.write("tools/abi.toml", '[platform]\nlevel=2\n')
        self.git("add", ".")
        self.git("-c", "user.name=Test", "-c", "user.email=fixture@example.invalid", "-c",
                 "commit.gpgsign=false", "commit", "-qm", "fixture")
        self.sha = self.git("rev-parse", "HEAD")

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.root, text=True).strip()

    def write(self, path, text):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text, encoding="utf-8")

    def run_main(self, *flags, gate):
        stdout, stderr = io.StringIO(), io.StringIO()
        with contextlib.chdir(self.root), \
                patch("sys.argv", ["ver_inventory.py", *flags]), \
                patch.object(ver_inventory, "require_mainline", **gate):
            with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
                try:
                    code = ver_inventory.main()
                except SystemExit as exit_code:
                    code = exit_code.code
        return code, stdout.getvalue(), stderr.getvalue()

    def test_flag_green_prints_report_and_summary(self):
        rows = [{"workflow": ".github/workflows/public-ci.yml",
                 "job": "ARM64 · build + boot smoke", "run_id": 11,
                 "run_url": "u", "job_url": "u"}]
        code, stdout, stderr = self.run_main(
            "--revision", self.sha, "--require-mainline-jobs",
            gate=dict(return_value=rows))
        self.assertIsNone(code)
        self.assertEqual(json.loads(stdout)["commit"], self.sha)
        self.assertIn(f"mainline gate: all {len(rows)} mainline jobs green at {self.sha}", stderr)

    def test_flag_red_exits_without_report(self):
        code, stdout, stderr = self.run_main(
            "--revision", self.sha, "--require-mainline-jobs",
            gate=dict(side_effect=ValueError("mainline job 'ARM64 · build + boot smoke' in run 11 is completed/failure")))
        self.assertEqual((code, stdout), (1, ""))
        self.assertIn("version inventory: mainline job", stderr)

    def test_flag_absent_stays_offline(self):
        with patch.object(ver_inventory, "require_mainline") as gate:
            with contextlib.chdir(self.root), \
                    patch("sys.argv", ["ver_inventory.py"]), \
                    contextlib.redirect_stdout(io.StringIO()):
                ver_inventory.main()
            gate.assert_not_called()


class ReleaseInventoryTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.inventory = Path(temp.name) / "inventory.json"
        self.record = Path(temp.name) / "build-record.json"
        self.root = SCRIPT.parents[1]
        self.sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=self.root, text=True).strip()
        self.env = dict(os.environ, GITHUB_SHA=self.sha, GITHUB_REF="refs/heads/main",
                        GITHUB_EVENT_NAME="push", GITHUB_REPOSITORY="example/BerryOS", GITHUB_RUN_ID="123")
        self.inventory.write_bytes(subprocess.check_output(
            [sys.executable, SCRIPT, "--revision", self.sha], cwd=self.root))
        self.record.write_bytes(subprocess.check_output(
            [sys.executable, SCRIPT.with_name("image-build-record.py")], cwd=self.root, env=self.env))
        self.data = json.loads(self.inventory.read_bytes())
        self.build = json.loads(self.record.read_bytes())

    def check(self, ok, *, attach=False, revision=None):
        cmd = [sys.executable, SCRIPT, "--revision", revision or self.sha, "--release-record", self.record]
        if not attach:
            cmd.extend(["--check-inventory", self.inventory])
        result = subprocess.run(cmd, env=self.env, cwd=self.root, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0 if ok else 1, result.stderr)
        if not ok:
            self.assertEqual(result.stdout, "")
        return result.stdout.strip()

    def save(self, path, data):
        path.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")

    def test_main_and_tag_fingerprint(self):
        digest = hashlib.sha256(self.inventory.read_bytes()).hexdigest()
        expected = (f"SHA256={digest} Cargo={len(self.data['cargo_packages'])} "
                    f"Apps={len(self.data['app_manifests'])}")
        self.assertEqual(self.check(True), expected)
        for suffix in ("", "-wrong"):
            ref = f"refs/tags/v{self.data['system_version']}{suffix}"
            self.env["GITHUB_REF"] = ref
            self.save(self.record, dict(self.build, ref=ref))
            if not suffix:
                self.assertEqual(self.check(True, attach=True), expected)
            else:
                self.check(False, attach=True)

    def test_missing_or_replaced_component(self):
        for field in ("cargo_packages", "app_manifests"):
            rows = self.data[field]
            identity = "name" if field == "cargo_packages" else "id"
            replacement = dict(rows[0], **{identity: "replacement"})
            for altered in (rows[1:], [replacement, *rows[1:]]):
                with self.subTest(field=field, count=len(altered)):
                    self.save(self.inventory, dict(self.data, **{field: altered}))
                    self.check(False)

    def test_build_identity(self):
        self.check(False, revision="HEAD")
        for field in ("commit", "version", "ref", "event", "repository", "run_id"):
            with self.subTest(field=field):
                self.save(self.record, dict(self.build, **{field: "other"}))
                self.check(False, attach=True)


if __name__ == "__main__":
    unittest.main()
