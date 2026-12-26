#!/usr/bin/env python3
"""Verify an extracted BerryOS image bundle against an independently selected run."""

import argparse
import hashlib
import json
from pathlib import Path
import re


from release_assets import resolve
from image_arch import ARCHITECTURES, verify_image_arch
from imgledger import BOOT_ENTRIES, image_mismatches

FILES = frozenset({"berryos.img", "manifest.txt", "boot-serial.log", "build-record.json"})
SHELL_FILES = frozenset({"berryos-shell.img", "berryos-cli.manifest.txt", "cli-boot-serial.log", "build-record.json"})
SERIAL_LOG = {"full": "boot-serial.log", "shell": "cli-boot-serial.log"}
RELEASE_SUMS = {"full": "SHA256SUMS-image.txt", "shell": "SHA256SUMS-shell.txt"}


def file_at(directory, name):
    path = directory / name
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or non-regular bundle file: {name}")
    return path


def unique_fields(pairs):
    fields = {}
    for key, value in pairs:
        if key in fields:
            raise ValueError(f"duplicate build-record key: {key}")
        fields[key] = value
    return fields


def verify(directory, repository, commit, run_id, ref, event, variant="full", layout="artifact"):
    wanted = SHELL_FILES if variant == "shell" else FILES
    names = {name: name for name in wanted}
    sums_name = "SHA256SUMS.txt"
    if layout == "release":
        names, sums_name = resolve(directory, variant)
        wanted = frozenset(names.values())
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository):
        raise ValueError("expected repository must have the owner/name form")
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("expected commit must be a full Git commit ID")
    if not re.fullmatch(r"[1-9][0-9]*", run_id):
        raise ValueError("expected run ID must be a positive decimal integer")
    sums = {}
    for line in file_at(directory, sums_name).read_text(encoding="ascii").splitlines():
        entry = re.fullmatch(r"([0-9a-f]{64}) [ *]([a-zA-Z0-9._-]+)", line)
        if not entry or entry[2] not in wanted or entry[2] in sums:
            raise ValueError("unexpected, invalid, or duplicate checksum entry")
        sums[entry[2]] = entry[1]
    if sums.keys() != wanted:
        raise ValueError("checksum list does not cover the four expected files")

    for name, expected in sums.items():
        with file_at(directory, name).open("rb") as stream:
            actual = hashlib.file_digest(stream, "sha256").hexdigest()
        if actual != expected:
            raise ValueError(f"SHA-256 mismatch: {name}")

    record = json.loads(file_at(directory, "build-record.json").read_text(encoding="utf-8"),
                        object_pairs_hook=unique_fields)
    if not isinstance(record, dict) or type(record.get("schema")) is not int or record["schema"] != 1:
        raise ValueError("unsupported build-record schema")
    if record.keys() != {"schema", "repository", "commit", "run_id", "version", "ref", "event"}:
        raise ValueError("unexpected build-record fields")
    for key, expected in {"repository": repository, "commit": commit, "run_id": run_id}.items():
        if record[key] != expected:
            raise ValueError(f"build record does not match expected {key}")
    version = record["version"]
    if not isinstance(version, str) or not version.strip():
        raise ValueError("build record has no workspace version")
    recorded_ref, recorded_event = record["ref"], record["event"]
    if recorded_event not in ("push", "workflow_dispatch") or not isinstance(recorded_ref, str):
        raise ValueError("invalid build event or ref")
    if recorded_ref != f"refs/tags/v{version}" and not re.fullmatch(r"refs/heads/[^\s]+", recorded_ref):
        raise ValueError("invalid branch ref or tag/version mismatch")
    if recorded_ref != ref or recorded_event != event:
        raise ValueError("build record does not match expected event/ref")
    if file_at(directory, names[SERIAL_LOG[variant]]).stat().st_size == 0:
        raise ValueError("boot serial log is empty")
    return record


_IDENTITY_BANNER_RE = re.compile(
    rb"BerryOS boot (?P<version>[0-9]+\.[0-9]+\.[0-9]+"
    rb"(?:-beta\.[1-9][0-9]*)?) \((?P<ident>[0-9a-f]{12}) rustc"
)


def verify_boot_version(directory, version, variant="full", *, log_name=None,
                        expected_ident=None):
    """Check the first banner; identity mode waits for its complete SHA12 form.

    Legacy calls retain the original first-line/version-only behavior.  With
    ``expected_ident`` the gate uses gate20's complete-banner shape (identity
    followed by `` rustc``), so a partial serial write cannot be mistaken for a
    build identity.
    """
    with file_at(directory, log_name or SERIAL_LOG[variant]).open("rb") as stream:
        if expected_ident is None:
            for line in stream:
                _, marker, tail = line.partition(b"BerryOS boot ")
                if not marker:
                    continue
                banner = re.match(rb"([A-Za-z0-9.+-]+) \(", tail)
                if not banner or banner[1].decode("ascii") != version:
                    raise ValueError("first boot banner version does not match build record")
                break
            else:
                raise ValueError("boot serial log has no BerryOS boot banner")
            tail_lines = stream
        else:
            raw = stream.read()
            match = _IDENTITY_BANNER_RE.search(raw)
            if match is None:
                raise ValueError("boot serial log has no complete BerryOS boot banner")
            if match.group("version").decode("ascii") != version:
                raise ValueError("first boot banner version does not match build record")
            got_ident = match.group("ident").decode("ascii")
            if got_ident != expected_ident:
                raise ValueError(
                    f"first boot banner SHA12 {got_ident} != expected {expected_ident}"
                )
            # Match from the complete banner onward.  Shell command evidence
            # starts on the following serial lines, just as in legacy mode.
            line_end = raw.find(b"\n", match.end())
            tail_lines = raw[line_end + 1 if line_end >= 0 else len(raw):].splitlines(
                keepends=True)
        if variant == "shell":
            stage = 0
            for raw_line in tail_lines:
                if b"BerryOS boot " in raw_line:
                    break  # Do not stitch the command result across boots.
                line = raw_line.rstrip(b"\r\n")
                if stage == 0 and b"bsh> " in line:
                    stage = 1
                elif stage == 1 and line == b"guifbd not found":
                    stage = 2
                elif stage == 2 and line == b"bsh is /bin/bsh":
                    stage = 3
                elif stage == 3 and line == b"cli-efi-ok":
                    stage = 4
                elif stage == 4 and re.fullmatch(
                    rb"mem: total=[0-9]+K reserved=[0-9]+K alloc=[0-9]+K free=[0-9]+K committed=[0-9]+K",
                    line,
                ):
                    stage = 5
                elif stage == 5 and b"bsh> " in line:
                    return
            raise ValueError(
                "Shell log has no complete CLI EFI command evidence and returned prompt"
            )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--repository", default="miuiadmin/BerryOS")
    parser.add_argument("--commit", required=True)
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--ref", default="refs/heads/main")
    parser.add_argument("--event", choices=("push", "workflow_dispatch"), default="push")
    parser.add_argument("--variant", choices=("full", "shell"), default="full")
    parser.add_argument("--layout", choices=("artifact", "release"), default="artifact")
    parser.add_argument("--require-boot-version", action="store_true",
                        help="require the first serial boot banner to report the recorded version")
    parser.add_argument("--require-arch", choices=tuple(ARCHITECTURES),
                        help="check machine headers of the on-disk EFI loader, kernel and Shell")
    parser.add_argument("--require-variant-stamp", action="store_true",
                        help="with --require-arch, verify the direct-boot release variant in the rootfs")
    parser.add_argument("--require-build-identity", action="store_true",
                        help="verify the first complete banner SHA12, .berryver, and manifest identity")
    parser.add_argument("--expected-level", type=int,
                        help="platform level from this commit's tools/abi.toml")
    args = parser.parse_args()
    if args.require_variant_stamp and not args.require_arch:
        parser.error("--require-variant-stamp requires --require-arch")
    if args.require_build_identity and not args.require_arch:
        parser.error("--require-build-identity requires --require-arch")
    if args.require_build_identity and args.expected_level is None:
        parser.error("--require-build-identity requires --expected-level")
    if args.expected_level is not None and args.expected_level < 0:
        parser.error("--expected-level must be non-negative")
    if args.expected_level is not None and not args.require_build_identity:
        parser.error("--expected-level requires --require-build-identity")
    try:
        record = verify(args.directory, args.repository, args.commit, args.run_id, args.ref, args.event,
                        args.variant, args.layout)
        names = resolve(args.directory, args.variant)[0] if args.layout == "release" else {}
        expected_ident = args.commit[:12] if args.require_build_identity else None
        if args.require_boot_version or args.variant == "shell" or args.require_build_identity:
            verify_boot_version(args.directory, record["version"], args.variant,
                                log_name=names.get(SERIAL_LOG[args.variant]),
                                expected_ident=expected_ident)
        if args.require_arch:
            image = "berryos-shell.img" if args.variant == "shell" else "berryos.img"
            image_path = file_at(args.directory, names.get(image, image))
            verify_image_arch(
                image_path, args.require_arch,
                args.variant if args.require_variant_stamp else None,
                expected_ident=expected_ident,
                expected_level=args.expected_level,
                expected_version=record["version"],
            )
            if args.require_build_identity:
                # Local artifact bundles carry no public-name table; the Shell
                # bundle keeps its manifest as berryos-cli.manifest.txt.
                default_manifest = ("berryos-cli.manifest.txt" if args.variant == "shell"
                                    else "manifest.txt")
                manifest_name = names.get(default_manifest, default_manifest)
                # Preserve CR bytes: Path.read_text() uses universal-newline
                # translation and would turn a CRLF drift into a valid LF copy.
                manifest = file_at(args.directory, manifest_name).read_bytes().decode("ascii")
                bad = image_mismatches(image_path, manifest, BOOT_ENTRIES,
                                       expected_level=args.expected_level)
                if bad:
                    raise ValueError("build identity manifest: " + "; ".join(bad))
    except (OSError, ValueError) as exc:
        parser.exit(1, f"image bundle verification failed: {exc}\n")
    print(json.dumps(record, sort_keys=True))


if __name__ == "__main__":
    main()
