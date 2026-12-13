#!/usr/bin/env python3
"""Report committed BerryOS version sources, without writing tags or building packages."""

import argparse
import io
import json
import posixpath
from pathlib import PurePosixPath
import re
import subprocess
import tarfile
import tomllib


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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", default="HEAD", help="Git revision to inventory (default: HEAD)")
    parser.add_argument("--expect-beta-tag", help="require a matching v0.x.y-beta.N name; does not create a tag")
    parser.add_argument("--compare-from", metavar="REV", help="report only version metadata changes since a Git revision")
    args = parser.parse_args()
    try:
        commit = resolve_revision(args.revision)
        report = inventory(commit)
        if args.expect_beta_tag is not None:
            version = report["system_version"]
            if not BETA.fullmatch(version) or args.expect_beta_tag != f"v{version}":
                raise ValueError(f"expected a v0.x.y-beta.N tag matching committed system version {version}")
        if args.compare_from is not None:
            report = inventory_delta(inventory(resolve_revision(args.compare_from)), report)
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as exc:
        parser.exit(1, f"version inventory: {exc}\n")
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
