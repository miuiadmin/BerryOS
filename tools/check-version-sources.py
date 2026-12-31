#!/usr/bin/env python3
"""Check BerryOS's system and independent host-tool version sources agree.

The release candidate policy is deliberately strict: the root workspace, the
independent user workspace, and the packaged uname snapshot are one version
source.  Independent host tools keep their own SemVer track; their manifest
and required lock entry must agree, and the reported tool version must still
come from Cargo's package version.  This check validates source files only; it
does not inspect a built image or claim that the running kernel reports the
value.
"""
from __future__ import annotations

import argparse
import json
import re
import sys
import tomllib
from pathlib import Path
from typing import Iterable

from beta_release import BETA_RE
from unsafe_audit import mask_rust

ROOT = Path(__file__).resolve().parents[1]
ROOT_CARGO = ROOT / "Cargo.toml"
USER_CARGO = ROOT / "user" / "Cargo.toml"
UNAME_RELEASE = ROOT / "user" / "berry-libc" / "uname-release.txt"
HOST_TOOL_NAME = "berry"
HOST_TOOL_ECHO_MARKER = 'version: env!("CARGO_PKG_VERSION").to_string()'

# SemVer 2.0 with optional prerelease/build metadata.  BerryOS beta versions
# (for example 0.2.1-beta.13) are intentionally accepted; arbitrary prose is
# rejected so comments cannot masquerade as a source value.
PRERELEASE_ID = r"(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
SEMVER_RE = re.compile(
    r"^(0|[1-9][0-9]*)\."
    r"(0|[1-9][0-9]*)\."
    r"(0|[1-9][0-9]*)"
    rf"(?:-{PRERELEASE_ID}(?:\.{PRERELEASE_ID})*)?"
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


def _package_from_cargo(path: Path, label: str) -> tuple[str, str]:
    try:
        with path.open("rb") as fh:
            data = tomllib.load(fh)
        package = data["package"]
        name = package["name"]
        version = package["version"]
    except (OSError, KeyError, TypeError, tomllib.TOMLDecodeError) as exc:
        raise AssertionError(f"{label} package source unreadable: {exc}") from exc
    if not isinstance(name, str) or not name:
        raise AssertionError(f"{label} package name is invalid: {name!r}")
    if not isinstance(version, str) or not SEMVER_RE.fullmatch(version):
        raise AssertionError(f"{label} package version is not strict SemVer: {version!r}")
    return name, version


def _package_from_lock(path: Path, expected_name: str, label: str) -> tuple[str, str]:
    try:
        with path.open("rb") as fh:
            data = tomllib.load(fh)
        packages = data["package"]
    except (OSError, KeyError, TypeError, tomllib.TOMLDecodeError) as exc:
        raise AssertionError(f"{label} lock source unreadable: {exc}") from exc
    if not isinstance(packages, list):
        raise AssertionError(f"{label} lock package table is invalid")
    matches = [
        package for package in packages
        if isinstance(package, dict) and package.get("name") == expected_name
    ]
    if len(matches) != 1:
        raise AssertionError(
            f"{label} lock must contain exactly one package named {expected_name!r}"
        )
    if 'source' in matches[0] or 'checksum' in matches[0]:
        raise AssertionError(f'{label} lock entry is not the local tool')
    version = matches[0].get("version")
    if not isinstance(version, str) or not SEMVER_RE.fullmatch(version):
        raise AssertionError(f"{label} lock version is not strict SemVer: {version!r}")
    return expected_name, version


def has_tool_echo(source: str) -> bool:
    """Check the real field in collect(), not a comment, string or test report."""
    masked = mask_rust(source)
    body = re.search(r'(?ms)^pub fn collect\(\) -> Report \{(.*?)^\}', masked)
    if not body:
        return False
    fields = list(re.finditer(r'(?m)^[ \t]*(version\s*:)\s*', body[1]))
    if len(fields) != 1:
        return False
    start = body.start(1) + fields[0].start(1)
    return re.match(r'version\s*:\s*env!\("CARGO_PKG_VERSION"\)\.to_string\(\)\s*,', source[start:]) is not None


def validate_independent_tool(
    package_name: str | None,
    package_version: str | None,
    lock_name: str | None,
    lock_version: str | None,
    echo_source: str | None,
) -> dict[str, object]:
    """Validate one independent host tool without coupling it to system SemVer."""
    if package_name != HOST_TOOL_NAME:
        raise AssertionError(
            f"host tool package identity drift: expected {HOST_TOOL_NAME!r}, got {package_name!r}"
        )
    if not isinstance(package_version, str) or not SEMVER_RE.fullmatch(package_version):
        raise AssertionError(
            f"host tool package version is not strict SemVer: {package_version!r}"
        )
    if lock_name != package_name:
        raise AssertionError(
            f"host tool lock identity drift: source={package_name!r} lock={lock_name!r}"
        )
    if not isinstance(lock_version, str) or not SEMVER_RE.fullmatch(lock_version):
        raise AssertionError(f"host tool lock version is not strict SemVer: {lock_version!r}")
    if lock_version != package_version:
        raise AssertionError(
            f"host tool lock version drift: source={package_version!r} lock={lock_version!r}"
        )
    if not isinstance(echo_source, str) or not has_tool_echo(echo_source):
        raise AssertionError(
            "host tool version echo is not sourced from CARGO_PKG_VERSION"
        )
    return {
        "name": package_name,
        "version": package_version,
        "version_kind": "independent-semver",
        "lock_name": lock_name,
        "lock_version": lock_version,
        "lock_match": True,
        "host_version_echo": "CARGO_PKG_VERSION",
    }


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
    # The current public development track is narrower than component SemVer.
    if not BETA_RE.fullmatch(root_version):
        raise AssertionError('system version must match the current 0.MINOR.PATCH-beta.N release policy')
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
    root = root.resolve()
    user = (user or root / "user").resolve()
    uname = (uname or user / "berry-libc" / "uname-release.txt").resolve()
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
    tool_cargo = root / "tools" / "berry" / "Cargo.toml"
    tool_lock = root / "tools" / "berry" / "Cargo.lock"
    tool_echo = root / "tools" / "berry" / "src" / "doctor.rs"
    tool_name, tool_version = _package_from_cargo(tool_cargo, "berry host tool")
    lock_name, lock_version = _package_from_lock(tool_lock, tool_name, "berry host tool")
    try:
        echo_source = tool_echo.read_text(encoding="utf-8")
    except (OSError, UnicodeError) as exc:
        raise AssertionError(f"berry host tool echo source unreadable: {exc}") from exc
    result["independent_tool"] = validate_independent_tool(
        tool_name, tool_version, lock_name, lock_version, echo_source
    )
    result["independent_tool"]["source_files"] = [
        str(tool_cargo.relative_to(root)),
        str(tool_lock.relative_to(root)),
        str(tool_echo.relative_to(root)),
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
    tool_baseline = (
        HOST_TOOL_NAME,
        "0.1.0",
        HOST_TOOL_NAME,
        "0.1.0",
        'pub fn collect() -> Report {\n    Report {\n        ' + HOST_TOOL_ECHO_MARKER + ',\n    }\n}',
    )
    tool_mutations = [
        ("tool name drift", ("berry-cli", *tool_baseline[1:])),
        ("tool bad semver", (HOST_TOOL_NAME, "0.1", *tool_baseline[2:])),
        (
            "tool lock name drift",
            (HOST_TOOL_NAME, tool_baseline[1], "berry-cli", tool_baseline[3], tool_baseline[4]),
        ),
        (
            "tool lock version drift",
            (HOST_TOOL_NAME, tool_baseline[1], HOST_TOOL_NAME, "0.1.1", tool_baseline[4]),
        ),
        ("tool echo drift", (*tool_baseline[:4], "println!(\"berry 0.1.0\");")),
        ("comment-only echo", (*tool_baseline[:4], tool_baseline[4].replace('version:', '// version:'))),
        ("dead echo", (*tool_baseline[:4], tool_baseline[4].replace('collect()', 'fixture()'))),
        ("numeric prerelease with leading zero", ('berry', '0.1.0-rc.01', 'berry', '0.1.0-rc.01', tool_baseline[4])),
    ]
    for invalid in ('1.0.0', '0.2.1', '0.2.1-beta.0', '0.2.1-beta.02', '0.2.1-beta.2+test'):
        mutations.append((f'system track {invalid}', (invalid,) * 3, ('root', 'user', 'uname')))
    rejected = 0
    for name, values, present in mutations:
        try:
            validate_values(*values, present=present)
        except AssertionError:
            rejected += 1
        else:
            raise AssertionError(f"mutation was accepted: {name}")
    validate_values(*baseline)
    validate_independent_tool(*tool_baseline)
    validate_independent_tool('berry', '1.2.3-00alpha+01', 'berry', '1.2.3-00alpha+01', tool_baseline[4])
    if tool_baseline[1] == baseline[0]:
        raise AssertionError("self-test must keep independent tool SemVer independent")
    for name, values in tool_mutations:
        try:
            validate_independent_tool(*values)
        except AssertionError:
            rejected += 1
        else:
            raise AssertionError(f"mutation was accepted: {name}")
    expected = len(mutations) + len(tool_mutations)
    if rejected != expected:
        raise AssertionError(f"version source self-test rejected {rejected}/{expected}")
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
