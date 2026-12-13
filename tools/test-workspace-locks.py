"""Exercise the lock gate with real Cargo and a disposable, network-free Git tree."""

from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


class WorkspaceLocksTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.gate = self.root / "tools/check-workspace-locks.py"
        self.gate.parent.mkdir()
        shutil.copyfile(Path(__file__).with_name(self.gate.name), self.gate)
        self.run_tool("git", "init", "-q")
        self.write("Cargo.toml", '[workspace]\nmembers=["core"]\nresolver="2"\n'
                   '[workspace.package]\nversion="0.2.1-beta.3"\n')
        self.write("core/Cargo.toml", '[package]\nname="berry-core"\nversion.workspace=true\nedition="2021"\n')
        self.write("core/src/lib.rs", "")
        self.write("cli/Cargo.toml", '[workspace]\n[package]\nname="berry-cli"\nversion="0.4.0"\nedition="2021"\n'
                   '[dependencies]\nberry-core={path="../core",optional=true}\n')
        self.write("cli/src/lib.rs", "")
        for path in ("Cargo.toml", "cli/Cargo.toml"):
            self.run_tool("cargo", "generate-lockfile", "--offline", "--manifest-path", path)
        self.write("core/Cargo.lock", "historical member lock, deliberately invalid")
        self.run_tool("git", "add", ".")

    def write(self, path, text):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text, encoding="utf-8")

    def run_tool(self, *args):
        return subprocess.run(args, check=True, cwd=self.root, capture_output=True)

    def check(self, expected):
        result = subprocess.run([sys.executable, self.gate, "--offline"], cwd=self.root / "cli",
                                text=True, capture_output=True)
        self.assertEqual(result.returncode, expected, result.stderr)
        if expected:
            self.assertEqual(result.stdout, "")
        return result

    def test_active_roots_only_and_independent_package_version(self):
        self.assertIn("2 workspaces verified", self.check(0).stdout)
        self.assertIn('version = "0.4.0"', (self.root / "cli/Cargo.lock").read_text())

    def test_bumping_only_the_root_lock_leaves_a_detectable_stale_consumer(self):
        path = self.root / "Cargo.toml"
        path.write_text(path.read_text().replace("beta.3", "beta.4"))
        self.run_tool("cargo", "generate-lockfile", "--offline")
        lock = self.root / "cli/Cargo.lock"
        before = lock.read_bytes()
        self.assertIn("cli/Cargo.toml", self.check(1).stderr)
        self.assertEqual(lock.read_bytes(), before)
        self.run_tool("cargo", "metadata", "--offline", "--format-version", "1", "--manifest-path", "cli/Cargo.toml")
        self.check(0)

    def test_missing_and_untracked_locks_do_not_pass(self):
        lock = self.root / "cli/Cargo.lock"
        before = lock.read_bytes()
        lock.unlink()
        self.assertIn("cli/Cargo.lock", self.check(1).stderr)
        self.assertFalse(lock.exists())
        lock.write_bytes(before)
        self.run_tool("git", "rm", "--cached", "cli/Cargo.lock")
        self.assertIn("cli/Cargo.lock", self.check(1).stderr)


if __name__ == "__main__":
    unittest.main()
