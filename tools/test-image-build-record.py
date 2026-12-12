"""Exercise the release build record against actual Git objects."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("image-build-record.py").resolve()


class BuildRecordTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.repo = Path(temp.name)
        self.git("init", "-q")
        (self.repo / "Cargo.toml").write_text(
            '[workspace.package]\nversion = "0.2.1-beta.1"\n', encoding="utf-8"
        )
        self.git("add", "Cargo.toml")
        self.commit()
        self.sha = self.git("rev-parse", "HEAD")
        self.git("update-ref", "refs/remotes/origin/main", self.sha)
        self.env = {
            **os.environ,
            "GITHUB_SHA": self.sha,
            "GITHUB_REF": "refs/heads/main",
            "GITHUB_EVENT_NAME": "push",
            "GITHUB_REPOSITORY": "example/BerryOS",
            "GITHUB_RUN_ID": "123",
        }

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.repo, text=True).strip()

    def commit(self, *args):
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "-c", "commit.gpgsign=false", "commit", "-qm", "fixture", *args)

    def run_record(self, **env):
        return subprocess.run([sys.executable, SCRIPT], cwd=self.repo,
                              env={**self.env, **env}, capture_output=True, text=True)

    def test_main_record_uses_committed_version(self):
        (self.repo / "Cargo.toml").write_text("[other]\n", encoding="utf-8")
        result = self.run_record()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), {
            "schema": 1, "commit": self.sha, "version": "0.2.1-beta.1",
            "ref": "refs/heads/main", "event": "push", "repository": "example/BerryOS",
            "run_id": "123",
        })

    def test_tag_version_mismatch(self):
        result = self.run_record(GITHUB_REF="refs/tags/v0.2.2-beta.1")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertIn("does not match workspace version", result.stderr)

    def test_annotated_tag_resolves_to_commit(self):
        tag = "v0.2.1-beta.1"
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "-c", "tag.gpgSign=false", "tag", "-am", "fixture", tag)
        result = self.run_record(GITHUB_REF=f"refs/tags/{tag}", GITHUB_SHA=self.git("rev-parse", tag))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["commit"], self.sha)

    def test_tag_on_older_main_commit_is_allowed(self):
        self.commit("--allow-empty")
        self.git("update-ref", "refs/remotes/origin/main", self.git("rev-parse", "HEAD"))
        self.git("checkout", "--detach", self.sha)
        result = self.run_record(GITHUB_REF="refs/tags/v0.2.1-beta.1")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["commit"], self.sha)

    def test_matching_tag_outside_main_is_rejected(self):
        self.commit("--allow-empty")
        result = self.run_record(GITHUB_REF="refs/tags/v0.2.1-beta.1", GITHUB_SHA=self.git("rev-parse", "HEAD"))
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertIn("not reachable from origin/main", result.stderr)

    def test_tag_without_main_ref_is_rejected(self):
        self.git("update-ref", "-d", "refs/remotes/origin/main")
        result = self.run_record(GITHUB_REF="refs/tags/v0.2.1-beta.1")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")

    def test_checkout_mismatch(self):
        self.commit("--allow-empty")
        result = self.run_record()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("differs from the workflow event", result.stderr)


if __name__ == "__main__":
    unittest.main()
