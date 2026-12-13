"""Version inventory checks against a disposable Git history."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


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


if __name__ == "__main__":
    unittest.main()
