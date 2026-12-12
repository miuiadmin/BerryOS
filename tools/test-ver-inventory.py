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

    def test_beta_match_and_wrong_tag(self):
        for tag, rc in [("v0.2.1-beta.1", 0), ("v0.2.1-beta.2", 1), ("v1.0.0", 1)]:
            with self.subTest(tag=tag):
                result = self.run_inventory("--expect-beta-tag", tag)
                self.assertEqual(result.returncode, rc, result.stderr)
                if rc:
                    self.assertEqual(result.stdout, "")


if __name__ == "__main__":
    unittest.main()
