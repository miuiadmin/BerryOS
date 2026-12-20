#!/usr/bin/env python3
"""Pure host checks for the x86_64 shell image release contract.

This module deliberately has no QEMU, font, runpy, or subprocess dependency.  It
checks the bytes extracted from an image and a release record; callers that have
a disk may feed the three FAT files returned by ``imgledger.fat_files``.
"""
from __future__ import annotations

import hashlib
import json
import re
from pathlib import Path
from typing import Mapping

from image_arch import efi_machine, elf_machine

EFI = "/EFI/BOOT/BOOTX64.EFI"
KERNEL = "/KERNEL.ELF"
ROOTFS = "/ROOTFS.CPI"
PARTS = (EFI, KERNEL, ROOTFS)
RECORD_KEYS = {"schema", "commit", "version", "ref", "event", "repository", "run_id"}
# Strict 0.x.y SemVer: numeric prerelease identifiers cannot have leading zeroes;
# empty/dotted/trailing prerelease identifiers are rejected. Build metadata is
# intentionally out of the x86 release-record contract (the record is a tag key).
_PRERELEASE_ID = r"(?:0|[1-9][0-9]*|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*)"
SEMVER = re.compile(
    r"^0\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)"
    rf"(?:-{_PRERELEASE_ID}(?:\.{_PRERELEASE_ID})*)?$"
)
HEX40 = re.compile(r"[0-9a-f]{40}")
SHA256 = re.compile(r"[0-9a-f]{64}")
PATH_RE = re.compile(r"^/[A-Za-z0-9._/-]+$")


class StaticGateError(ValueError):
    """A release-static contract violation."""


def _reject(message: str) -> None:
    raise StaticGateError(message)


def load_build_record(source) -> dict:
    """Load a build record while rejecting duplicate JSON object keys."""
    raw = source.read_bytes() if hasattr(source, "read_bytes") else bytes(source)
    def pairs(items):
        out = {}
        for key, value in items:
            if key in out:
                _reject("build record contains duplicate JSON key")
            out[key] = value
        return out
    try:
        record = json.loads(raw.decode("utf-8"), object_pairs_hook=pairs)
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        _reject(f"invalid build record JSON: {exc}")
    validate_build_record(record)
    return record


def validate_build_record(record: Mapping, expected_repo=None, expected_ref=None,
                          expected_event=None, expected_tag=None) -> dict:
    """Validate the strict image-build-record schema and return it unchanged."""
    if not isinstance(record, dict):
        _reject("build record must be an object")
    if set(record) != RECORD_KEYS:
        _reject("build record has missing or unknown fields")
    if record["schema"] != 1:
        _reject("unsupported build record schema")
    for key in ("commit", "version", "ref", "event", "repository", "run_id"):
        if not isinstance(record[key], str) or not record[key]:
            _reject(f"build record {key} must be a nonempty string")
    if not HEX40.fullmatch(record["commit"]):
        _reject("malformed build commit")
    if not SEMVER.fullmatch(record["version"]):
        _reject("build record version is not a strict 0.x.y SemVer")
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", record["repository"]):
        _reject("malformed build repository")
    if not re.fullmatch(r"[1-9][0-9]*", record["run_id"]):
        _reject("build run_id must be positive")
    if not (record["ref"] == "refs/heads/main"
            or re.fullmatch(r"refs/tags/v" + re.escape(record["version"]), record["ref"])):
        _reject("build ref is not main or the matching release tag")
    if record["event"] not in {"push", "workflow_dispatch", "release"}:
        _reject("unsupported build event")
    checks = ((expected_repo, record["repository"], "repository"),
              (expected_ref, record["ref"], "ref"),
              (expected_event, record["event"], "event"))
    for expected, got, name in checks:
        if expected is not None and expected != got:
            _reject(f"build record {name} differs from expected")
    if expected_tag is not None and record["ref"] != f"refs/tags/v{expected_tag}":
        _reject("build record tag differs from expected")
    return dict(record)


def _strict_cpio(blob: bytes) -> list[tuple[bytes, int, bytes]]:
    """Parse BerryOS's page-aligned newc archive and reject hidden tail data."""
    entries = []
    names = set()
    off = 0
    trailer_end = None
    while True:
        if off + 110 > len(blob) or blob[off:off + 6] != b"070701":
            _reject(f"ROOTFS.CPI bad newc header at {off}")
        fields = []
        for i in range(13):
            raw = blob[off + 6 + i * 8:off + 14 + i * 8]
            try:
                fields.append(int(raw, 16))
            except ValueError:
                _reject(f"ROOTFS.CPI bad hex field at {off}")
        mode, size, namesize = fields[1], fields[6], fields[11]
        if namesize < 1:
            _reject("ROOTFS.CPI invalid name size")
        name_off = off + 110
        name_end = name_off + namesize
        if name_end > len(blob) or blob[name_end - 1:name_end] != b"\0":
            _reject("ROOTFS.CPI name is not NUL terminated")
        name = blob[name_off:name_end - 1]
        if not name or b"\0" in name:
            _reject("ROOTFS.CPI invalid name")
        data_off = (name_end + 4095) & ~4095
        if any(blob[name_end:data_off]):
            _reject("ROOTFS.CPI non-zero name padding")
        data_end = data_off + size
        if data_end > len(blob):
            _reject("ROOTFS.CPI data exceeds archive")
        next_off = (data_end + 4095) & ~4095
        if any(blob[data_end:next_off]):
            _reject("ROOTFS.CPI non-zero data padding")
        if name == b"TRAILER!!!":
            trailer_end = next_off
            break
        if name in names:
            _reject(f"ROOTFS.CPI duplicate entry {name!r}")
        names.add(name)
        entries.append((name, mode, blob[data_off:data_end]))
        off = next_off
    if trailer_end is None or any(blob[trailer_end:]):
        _reject("ROOTFS.CPI has non-zero data after TRAILER!!!")
    return entries


def _one(entries, name: bytes, label: str):
    found = [(mode, data) for path, mode, data in entries if path == name]
    if len(found) != 1:
        _reject(f"{label}: expected one {name!r}")
    return found[0]


def check_x86_parts(parts: Mapping[str, bytes], record: Mapping, manifest=None) -> dict:
    """Check exactly EFI/KERNEL/ROOTFS bytes and their version identity."""
    validate_build_record(record)
    if set(parts) != set(PARTS):
        _reject("x86 image must expose exactly EFI/KERNEL/ROOTFS.CPI")
    if not all(isinstance(data, (bytes, bytearray)) for data in parts.values()):
        _reject("x86 parts must be byte strings")
    efi_machine(bytes(parts[EFI]), 0x8664, EFI)
    elf_machine(bytes(parts[KERNEL]), 62, KERNEL)
    entries = _strict_cpio(bytes(parts[ROOTFS]))
    expected = {
        b".berryver": f"{record['commit'][:12]}|level 1|v{record['version']}".encode("ascii"),
        b"etc/version": (record["version"] + "\n").encode("ascii"),
    }
    for name, body in expected.items():
        mode, data = _one(entries, name, "version identity")
        if mode & 0o170000 != 0o100000 or data != body:
            _reject(f"{name!r}: version differs from build record")
    for name in (b"bin/mini", b"bin/echo", b"bin/upper"):
        mode, data = _one(entries, name, "shell program")
        if mode & 0o170000 != 0o100000 or not mode & 0o111:
            _reject(f"{name!r}: not a regular executable")
        elf_machine(data, 62, name.decode())
    if manifest is not None:
        verify_manifest(parts, {"schema": 1, "components": manifest.get("components")})
    return {"efi": len(parts[EFI]), "kernel": len(parts[KERNEL]),
            "rootfs": len(parts[ROOTFS]), "version": record["version"]}


def _declared_path(path: str) -> None:
    if not isinstance(path, str) or not PATH_RE.fullmatch(path) or ".." in path.split("/"):
        _reject("manifest path is not canonical")


def _digest_entry(data: bytes, declaration: Mapping, label: str) -> None:
    if set(declaration) != {"size", "sha256"}:
        _reject(f"{label}: malformed digest declaration")
    if not isinstance(declaration["size"], int) or declaration["size"] < 0:
        _reject(f"{label}: malformed size")
    if not isinstance(declaration["sha256"], str) or not SHA256.fullmatch(declaration["sha256"]):
        _reject(f"{label}: malformed sha256")
    if len(data) != declaration["size"] or hashlib.sha256(data).hexdigest() != declaration["sha256"]:
        _reject(f"{label}: size or sha256 mismatch")


def verify_manifest(files: Mapping[str, bytes], manifest: Mapping) -> dict:
    """Verify exact component/image/record summaries without touching a disk."""
    if not isinstance(manifest, dict) or manifest.get("schema") != 1:
        _reject("unsupported x86 static manifest schema")
    components = manifest.get("components")
    if not isinstance(components, dict) or set(components) != set(PARTS):
        _reject("manifest components must exactly match EFI/KERNEL/ROOTFS.CPI")
    for path, declaration in components.items():
        _declared_path(path)
        if path not in files:
            _reject(f"manifest component missing: {path}")
        _digest_entry(bytes(files[path]), declaration, path)
    image = manifest.get("image")
    if image is not None:
        if not isinstance(image, dict) or set(image) != {"path", "size", "sha256"}:
            _reject("malformed image digest declaration")
        _declared_path(image["path"])
        if image["path"] not in files:
            _reject("manifest image missing")
        _digest_entry(bytes(files[image["path"]]), {"size": image["size"], "sha256": image["sha256"]}, "image")
    record = manifest.get("build_record")
    if record is not None:
        if not isinstance(record, dict) or set(record) != {"path", "sha256"}:
            _reject("malformed build-record digest declaration")
        _declared_path(record["path"])
        if record["path"] not in files:
            _reject("manifest build record missing")
        data = bytes(files[record["path"]])
        if not SHA256.fullmatch(record["sha256"]) or hashlib.sha256(data).hexdigest() != record["sha256"]:
            _reject("build-record sha256 mismatch")
    allowed = set(PARTS)
    if image is not None:
        allowed.add(image["path"])
    if record is not None:
        allowed.add(record["path"])
    if set(files) != allowed:
        _reject("manifest files contain extra or omitted artifacts")
    return {"components": len(components), "image": image is not None, "record": record is not None}


def check_image(image, record: Mapping, manifest=None) -> dict:
    """Production adapter: extract FAT parts, then use the pure byte checker."""
    from imgledger import fat_files
    files = fat_files(image, PARTS)
    return check_x86_parts(files, record, manifest)


def receipt(record: Mapping, parts: Mapping[str, bytes], manifest=None) -> dict:
    """Stable host receipt; it deliberately declares runtime evidence absent."""
    facts = check_x86_parts(parts, record, manifest)
    return {"schema": "berry.x86-static-gate.v1", "static": facts,
            "runtime_boot": "NOT_PROVEN", "qemu_input": "NOT_RUN",
            "persistence": "NOT_PROVEN"}


if __name__ == "__main__":
    raise SystemExit("import x86_static_gate from a host test or release adapter")
