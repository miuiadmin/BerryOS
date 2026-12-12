#!/usr/bin/env python3
"""Write a build record for the image produced by the current GitHub Actions run."""

import json
import os
import re
import subprocess
import sys
import tomllib


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def build_record(env):
    event_sha = env["GITHUB_SHA"]
    if not re.fullmatch(r"[0-9a-f]{40}", event_sha):
        raise ValueError("GITHUB_SHA must be a full Git object ID")
    commit = git("rev-parse", "HEAD")
    if git("rev-parse", f"{event_sha}^{{commit}}") != commit:
        raise ValueError("checked-out commit differs from the workflow event")
    version = tomllib.loads(git("show", "HEAD:Cargo.toml"))["workspace"]["package"]["version"]
    if not isinstance(version, str) or not version:
        raise ValueError("workspace version must be a nonempty string")
    ref = env["GITHUB_REF"]
    if ref.startswith("refs/tags/"):
        if ref != f"refs/tags/v{version}":
            raise ValueError(f"tag {ref} does not match workspace version {version}")
        main = git("rev-parse", "--verify", "refs/remotes/origin/main^{commit}")
        result = subprocess.run(["git", "merge-base", "--is-ancestor", commit, main], check=False)
        if result.returncode == 1:
            raise ValueError("tagged commit is not reachable from origin/main")
        result.check_returncode()
    return {
        "schema": 1,
        "commit": commit,
        "version": version,
        "ref": ref,
        "event": env["GITHUB_EVENT_NAME"],
        "repository": env["GITHUB_REPOSITORY"],
        "run_id": env["GITHUB_RUN_ID"],
    }


if __name__ == "__main__":
    try:
        print(json.dumps(build_record(os.environ), indent=2, sort_keys=True))
    except (KeyError, ValueError, subprocess.CalledProcessError) as exc:
        sys.exit(f"image build record: {exc}")
