#!/usr/bin/env python3
"""Report committed BerryOS version sources, without writing tags or building packages."""

import argparse
import hashlib
import io
import json
import os
import posixpath
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tarfile
import tomllib

from mainline_gate import require_mainline


BETA = re.compile(r"0\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)-beta\.[1-9][0-9]*")


def git(*args):
    return subprocess.check_output(["git", *args])


def read_sources(commit):
    paths = [p for p in git("ls-tree", "-rz", "--name-only", commit).decode().split("\0")
             if PurePosixPath(p).name in {"Cargo.toml", "manifest.toml"} or p == "tools/abi.toml"]
    data = git("archive", "--format=tar", commit, "--", *paths)
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as archive:
        files = {m.name: tomllib.loads(archive.extractfile(m).read().decode())
                 for m in archive if m.isfile() and m.name in paths}
    if files.keys() != set(paths):
        raise ValueError("one or more version sources are absent from the committed archive")
    return files


def nonempty(value, source):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"expected a nonempty version field in {source}")
    return value


def package_version(path, package, files):
    value = package.get("version")
    if value is None:
        return "0.0.0", "cargo-default"
    if value != {"workspace": True}:
        return nonempty(value, path), path
    if "workspace" in package:
        root = posixpath.normpath(posixpath.join(posixpath.dirname(path), package["workspace"], "Cargo.toml"))
    else:
        root = next((str(parent / "Cargo.toml") for parent in PurePosixPath(path).parents
                     if "workspace" in files.get(str(parent / "Cargo.toml"), {})), None)
    value = files.get(root, {}).get("workspace", {}).get("package", {}).get("version")
    return nonempty(value, root or path), root


def inventory(commit):
    files = read_sources(commit)
    system = nonempty(files["Cargo.toml"]["workspace"]["package"]["version"], "Cargo.toml")
    level = files["tools/abi.toml"]["platform"]["level"]
    if type(level) is not int or level < 1:
        raise ValueError("platform level must be a positive integer")
    cargo, apps = [], []
    for path, data in sorted(files.items()):
        if PurePosixPath(path).name == "Cargo.toml" and "package" in data:
            package = data["package"]
            version, source = package_version(path, package, files)
            cargo.append({"name": package["name"], "version": version, "path": path, "version_source": source})
        if PurePosixPath(path).name == "manifest.toml" and "app" in data:
            app = data["app"]
            apps.append({"id": app["id"], "version": nonempty(app.get("version"), path), "path": path})
    return {"schema": 1, "commit": commit, "system_version": system, "platform_level": level,
            "cargo_packages": cargo, "app_manifests": apps}


def resolve_revision(revision):
    return git("rev-parse", "--verify", "--end-of-options", f"{revision}^{{commit}}").decode().strip()


def inventory_delta(before, after):
    def changed(field):
        old = {item["path"]: item for item in before[field]}
        new = {item["path"]: item for item in after[field]}
        return [{"path": path, "before": old.get(path), "after": new.get(path)}
                for path in sorted(old.keys() | new.keys()) if old.get(path) != new.get(path)]

    tracks = ("commit", "system_version", "platform_level")
    return {"schema": 1, "kind": "component-version-delta",
            "before": {key: before[key] for key in tracks},
            "after": {key: after[key] for key in tracks},
            "cargo_packages": changed("cargo_packages"), "app_manifests": changed("app_manifests")}


def release_fingerprint(report, record_path, env):
    commit = report["commit"]
    if not re.fullmatch(r"[0-9a-f]{40}", env["GITHUB_SHA"]) or commit != resolve_revision("HEAD"):
        raise ValueError("release requires a full GITHUB_SHA and matching checkout")
    ref, version = env["GITHUB_REF"], report["system_version"]
    if ref.startswith("refs/tags/") and ref != f"refs/tags/v{version}":
        raise ValueError("release tag does not match committed system version")
    expected = {"schema": 1, "commit": commit, "version": version, "ref": ref,
                "repository": env["GITHUB_REPOSITORY"], "event": env["GITHUB_EVENT_NAME"],
                "run_id": env["GITHUB_RUN_ID"]}
    # image-build-record.py emits deterministic JSON. Reject duplicate keys too.
    if record_path.read_bytes() != render(expected):
        raise ValueError("build record differs from the release run or system version")
    cargo, apps = len(report["cargo_packages"]), len(report["app_manifests"])
    if not cargo or not apps:
        raise ValueError("release inventory must include Cargo packages and app manifests")
    digest = hashlib.sha256(render(report)).hexdigest()
    return f"SHA256={digest} Cargo={cargo} Apps={apps}"


def render(report):
    return (json.dumps(report, indent=2, sort_keys=True) + "\n").encode("utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", default="HEAD", help="Git revision to inventory (default: HEAD)")
    parser.add_argument("--expect-beta-tag", help="require a matching v0.x.y-beta.N name; does not create a tag")
    parser.add_argument("--require-mainline-jobs", action="store_true",
                        help="require the four mainline CI jobs to have passed at the revision on "
                             "public main before tagging (same-SHA gate; queries the GitHub API)")
    parser.add_argument("--compare-from", metavar="REV", help="report only version metadata changes since a Git revision")
    parser.add_argument("--check-inventory", type=Path, help="compare canonical JSON with the complete committed inventory")
    parser.add_argument("--release-record", type=Path, help="check Actions build identity and print inventory SHA-256 and counts")
    args = parser.parse_args()
    if args.compare_from is not None and (args.check_inventory or args.release_record):
        parser.error("inventory checks require a full report, not a delta")
    try:
        if args.release_record and args.revision != os.environ["GITHUB_SHA"]:
            raise ValueError("release revision must be GITHUB_SHA")
        commit = resolve_revision(args.revision)
        report = inventory(commit)
        if args.expect_beta_tag is not None:
            version = report["system_version"]
            if not BETA.fullmatch(version) or args.expect_beta_tag != f"v{version}":
                raise ValueError(f"expected a v0.x.y-beta.N tag matching committed system version {version}")
        if args.require_mainline_jobs:
            # 打标前置：同 SHA 主线四作业（public-ci arm64/x86_64/supply-chain + Host
            # tests）须在公仓 main 上绿（总纲轮 11）。摘要走 stderr，stdout 报告面不变。
            rows = require_mainline(commit)
            print(f"mainline gate: all {len(rows)} mainline jobs green at {commit}",
                  file=sys.stderr)
        if args.check_inventory and args.check_inventory.read_bytes() != render(report):
            raise ValueError("inventory differs from committed version sources")
        if args.release_record:
            print(release_fingerprint(report, args.release_record, os.environ))
            return
        if args.compare_from is not None:
            report = inventory_delta(inventory(resolve_revision(args.compare_from)), report)
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as exc:
        parser.exit(1, f"version inventory: {exc}\n")
    print(render(report).decode("utf-8"), end="")


if __name__ == "__main__":
    main()
