#!/usr/bin/env python3
"""Validate the tracked lock of every explicit Cargo workspace before building."""

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tomllib


def workspace_manifests(root):
    names = subprocess.check_output(
        ["git", "ls-files", "-z", "--", "Cargo.toml", "*/Cargo.toml", "Cargo.lock", "*/Cargo.lock"], cwd=root
    )
    tracked = {Path(os.fsdecode(name)) for name in names.split(b"\0") if name}
    manifests = []
    for path in sorted(tracked):
        if path.name != "Cargo.toml":
            continue
        with (root / path).open("rb") as source:
            if "workspace" not in tomllib.load(source):
                continue  # A member may still have a historical, unused lock next to its manifest.
        lock = path.with_suffix(".lock")
        if lock not in tracked or not (root / lock).is_file() or (root / lock).is_symlink():
            raise ValueError(f"expected tracked regular file: {lock}")
        manifests.append(path)
    if Path("Cargo.toml") not in manifests:
        raise ValueError("missing root Cargo workspace")
    return manifests


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true", help="require a populated Cargo cache")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    command = ["cargo", "metadata", "--locked", "--all-features", "--format-version", "1"]
    if args.offline:
        command.append("--offline")
    try:
        manifests = workspace_manifests(root)
        failed = []
        for path in manifests:
            # --no-deps skips lock resolution. Let Cargo resolve even optional path dependencies.
            result = subprocess.run([*command, "--manifest-path", path], cwd=root, stdout=subprocess.DEVNULL)
            if result.returncode:
                failed.append(str(path))
        if failed:
            raise ValueError(f"locked resolution failed for {len(failed)} workspace(s): " + ", ".join(failed))
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        print(f"workspace locks: {exc}", file=sys.stderr)
        return 1
    print(f"workspace locks: {len(manifests)} workspaces verified")
    return 0


if __name__ == "__main__":
    sys.exit(main())
