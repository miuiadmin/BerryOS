#!/usr/bin/env python3
"""Check BerryOS's root/user workspace and uname version sources agree.

The release candidate policy is deliberately strict: the root workspace, the
independent user workspace, and the packaged uname snapshot are one version
source.  This check validates source files only; it does not inspect a built
image or claim that the running kernel reports the value.
"""
from __future__ import annotations

import argparse
import json
import re
import sys
import tomllib
from pathlib import Path
from typing import Iterable

ROOT = Path(__file__).resolve().parents[1]
ROOT_CARGO = ROOT / "Cargo.toml"
USER_CARGO = ROOT / "user" / "Cargo.toml"
UNAME_RELEASE = ROOT / "user" / "berry-libc" / "uname-release.txt"

# SemVer 2.0 with optional prerelease/build metadata.  BerryOS beta versions
# (for example 0.2.1-beta.13) are intentionally accepted; arbitrary prose is
# rejected so comments cannot masquerade as a source value.
SEMVER_RE = re.compile(
    r"^(0|[1-9][0-9]*)\."
    r"(0|[1-9][0-9]*)\."
    r"(0|[1-9][0-9]*)"
    r"(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$"
)


def _version_from_cargo(path: Path, label: str) -> str:
    try:
        with path.open("rb") as fh:
            data = tomllib.load(fh)
        version = data["workspace"]["package"]["version"]
    except (OSError, KeyError, TypeError, tomllib.TOMLDecodeError) as exc:
        raise AssertionError(f"{label} workspace version source unreadable: {exc}") from exc
    if not isinstance(version, str) or not SEMVER_RE.fullmatch(version):
        raise AssertionError(f"{label} workspace version is not strict SemVer: {version!r}")
    return version


def _version_from_uname(path: Path) -> str:
    try:
        raw = path.read_bytes()
    except OSError as exc:
        raise AssertionError(f"uname release source unreadable: {exc}") from exc
    if not raw.endswith(b"\n") or raw.count(b"\n") != 1:
        raise AssertionError("uname release snapshot must contain exactly one newline-terminated value")
    try:
        value = raw[:-1].decode("ascii")
    except UnicodeDecodeError as exc:
        raise AssertionError(f"uname release snapshot is not ASCII: {exc}") from exc
    if not SEMVER_RE.fullmatch(value):
        raise AssertionError(f"uname release snapshot is not strict SemVer: {value!r}")
    return value


def validate_values(
    root_version: str | None,
    user_version: str | None,
    uname_version: str | None,
    present: Iterable[str] = ("root", "user", "uname"),
) -> dict[str, object]:
    """Validate already-read values; kept pure so mutation legs cannot self-approve."""
    present = set(present)
    values = {"root": root_version, "user": user_version, "uname": uname_version}
    missing = [name for name in ("root", "user", "uname") if name not in present]
    if missing:
        raise AssertionError(f"missing version source(s): {', '.join(missing)}")
    for name, value in values.items():
        if not isinstance(value, str) or not SEMVER_RE.fullmatch(value):
            raise AssertionError(f"{name} version is not strict SemVer: {value!r}")
    if not (root_version == user_version == uname_version):
        raise AssertionError(
            "version sources differ: "
            f"root={root_version!r} user={user_version!r} uname={uname_version!r}"
        )
    return {
        "schema": "berry.version-sources.v1",
        "root": root_version,
        "user": user_version,
        "uname": uname_version,
        "match": True,
        "source_files": ["Cargo.toml", "user/Cargo.toml", "user/berry-libc/uname-release.txt"],
        "image_runtime": "NOT_PROVEN",
    }


def check(root: Path = ROOT, user: Path | None = None, uname: Path | None = None) -> dict[str, object]:
    user = user or root / "user"
    uname = uname or user / "berry-libc" / "uname-release.txt"
    root_cargo = root / "Cargo.toml"
    user_cargo = user / "Cargo.toml"
    result = validate_values(
        _version_from_cargo(root_cargo, "root"),
        _version_from_cargo(user_cargo, "user"),
        _version_from_uname(uname),
    )
    result["source_files"] = [
        str(root_cargo.relative_to(root)),
        str(user_cargo.relative_to(root)),
        str(uname.relative_to(root)),
    ]
    return result


def self_test() -> int:
    baseline = ("0.2.1-beta.13", "0.2.1-beta.13", "0.2.1-beta.13")
    mutations = [
        ("root drift", ("0.2.1-beta.12", baseline[1], baseline[2]), ("root", "user", "uname")),
        ("user drift", (baseline[0], "0.2.0", baseline[2]), ("root", "user", "uname")),
        ("uname drift", (baseline[0], baseline[1], "0.2.1-beta.12"), ("root", "user", "uname")),
        ("missing user", (baseline[0], None, baseline[2]), ("root", "uname")),
        ("bad semver", ("beta-current", baseline[1], baseline[2]), ("root", "user", "uname")),
        ("comment masquerade", (baseline[0], baseline[1], "0.2.1-beta.13 # current"), ("root", "user", "uname")),
    ]
    rejected = 0
    for name, values, present in mutations:
        try:
            validate_values(*values, present=present)
        except AssertionError:
            rejected += 1
        else:
            raise AssertionError(f"mutation was accepted: {name}")
    if rejected != len(mutations):
        raise AssertionError(f"version source self-test rejected {rejected}/{len(mutations)}")
    print(f"version-sources self-test: {rejected} mutations rejected, baseline green")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true", help="run mutation legs")
    args = parser.parse_args(argv)
    try:
        if args.self_test:
            return self_test()
        print(json.dumps(check(), ensure_ascii=False, sort_keys=True))
        return 0
    except (AssertionError, OSError, ValueError) as exc:
        parser.exit(1, f"version sources: {exc}\n")


if __name__ == "__main__":
    sys.exit(main())
