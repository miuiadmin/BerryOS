#!/usr/bin/env python3
"""Host-only fixture contract for the x86 shell static release gate."""
from __future__ import annotations

import copy
import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))
import x86_static_gate as gate

RECORD = {
    "schema": 1, "commit": "0123456789abcdef0123456789abcdef01234567",
    "version": "0.2.1-beta.13", "ref": "refs/tags/v0.2.1-beta.13",
    "event": "push", "repository": "miuiadmin/BerryOS", "run_id": "123",
}


def _elf():
    b = bytearray(128)
    b[:7] = b"\x7fELF\x02\x01\x01"
    b[18:20] = (62).to_bytes(2, "little")
    return bytes(b)


def _pe():
    b = bytearray(512)
    b[:2] = b"MZ"
    b[60:64] = (0x80).to_bytes(4, "little")
    b[0x80:0x84] = b"PE\0\0"
    b[0x84:0x86] = (0x8664).to_bytes(2, "little")
    b[0x94:0x96] = (0xF0).to_bytes(2, "little")
    b[0x98:0x9A] = b"\x0b\x02"
    b[0xDC:0xDE] = (10).to_bytes(2, "little")
    return bytes(b)


def _entry(name, data, mode=0o100755):
    fields = [0, mode, 0, 0, 1, 0, len(data), 0, 0, 0, 0, len(name) + 1, 0]
    header = b"070701" + b"".join(f"{x:08x}".encode() for x in fields)
    blob = header + name + b"\0"
    blob += b"\0" * ((-len(blob)) & 4095)
    blob += data
    blob += b"\0" * ((-len(blob)) & 4095)
    return blob


def _cpio(*items, trailer=True):
    out = b"".join(_entry(name, data, mode) for name, data, mode in items)
    if trailer:
        out += _entry(b"TRAILER!!!", b"", 0)
    return out


def fixture():
    version = RECORD["version"].encode() + b"\n"
    berry = f"{RECORD['commit'][:12]}|level 1|v{RECORD['version']}".encode()
    rootfs = _cpio(
        (b".berryver", berry, 0o100644),
        (b"etc/version", version, 0o100644),
        (b"bin/mini", _elf(), 0o100755),
        (b"bin/echo", _elf(), 0o100755),
        (b"bin/upper", _elf(), 0o100755),
    )
    parts = {gate.EFI: _pe(), gate.KERNEL: _elf(), gate.ROOTFS: rootfs}
    files = dict(parts)
    files["/bundle.img"] = b"raw-x86-image-fixture"
    files["/build-record.json"] = json.dumps(RECORD, sort_keys=True).encode()
    manifest = {
        "schema": 1,
        "components": {p: {"size": len(v), "sha256": hashlib.sha256(v).hexdigest()}
                       for p, v in parts.items()},
        "image": {"path": "/bundle.img", "size": len(files["/bundle.img"]),
                  "sha256": hashlib.sha256(files["/bundle.img"]).hexdigest()},
        "build_record": {"path": "/build-record.json",
                         "sha256": hashlib.sha256(files["/build-record.json"]).hexdigest()},
    }
    return parts, files, manifest


def ok():
    parts, files, manifest = fixture()
    gate.check_x86_parts(parts, RECORD, manifest)
    gate.verify_manifest(files, manifest)
    return gate.receipt(RECORD, parts, manifest)


def expect_bad(label, fn):
    try:
        fn()
    except (ValueError, gate.StaticGateError):
        return
    raise AssertionError(f"mutation was accepted: {label}")


def self_test():
    parts, files, manifest = fixture()
    mutations = []
    def part(path, edit):
        def run():
            p = dict(parts); p[path] = edit(bytes(p[path])); gate.check_x86_parts(p, RECORD)
        return run
    mutations += [
        ("efi-machine", part(gate.EFI, lambda b: b[:0x84] + b"\0\0" + b[0x86:])),
        ("efi-truncated", part(gate.EFI, lambda b: b[:63])),
        ("efi-not-pe", part(gate.EFI, lambda b: b[:0x80] + b"NOPE" + b[0x84:])),
        ("kernel-machine", part(gate.KERNEL, lambda b: b[:18] + (183).to_bytes(2, "little") + b[20:])),
        ("kernel-truncated", part(gate.KERNEL, lambda b: b[:20])),
        ("rootfs-magic", part(gate.ROOTFS, lambda b: b"xxxxxx" + b[6:])),
        ("rootfs-padding", part(gate.ROOTFS, lambda b: b[:120] + b"\x01" + b[121:])),
        ("rootfs-no-trailer", part(gate.ROOTFS, lambda b: b[:-(4096)])),
        ("rootfs-tail", part(gate.ROOTFS, lambda b: b + b"hidden")),
        ("rootfs-duplicate", part(gate.ROOTFS, lambda b: _cpio((b"bin/mini", _elf(), 0o100755),
            (b"bin/echo", _elf(), 0o100755), (b"bin/upper", _elf(), 0o100755),
            (b".berryver", b"x", 0o100644), (b".berryver", b"x", 0o100644),
            (b"etc/version", (RECORD["version"]+"\n").encode(), 0o100644)))),
        ("rootfs-missing", part(gate.ROOTFS, lambda b: _cpio((b".berryver", f"{RECORD['commit'][:12]}|level 1|v{RECORD['version']}".encode(), 0o100644),
            (b"etc/version", (RECORD["version"]+"\n").encode(), 0o100644),
            (b"bin/mini", _elf(), 0o100755), (b"bin/echo", _elf(), 0o100755)))),
        ("rootfs-mode", part(gate.ROOTFS, lambda b: _cpio((b".berryver", f"{RECORD['commit'][:12]}|level 1|v{RECORD['version']}".encode(), 0o100644),
            (b"etc/version", (RECORD["version"]+"\n").encode(), 0o100644), (b"bin/mini", _elf(), 0o100644),
            (b"bin/echo", _elf(), 0o100755), (b"bin/upper", _elf(), 0o100755)))),
        ("berryver-drift", part(gate.ROOTFS, lambda b: _cpio((b".berryver", b"wrong", 0o100644),
            (b"etc/version", (RECORD["version"]+"\n").encode(), 0o100644), (b"bin/mini", _elf(), 0o100755),
            (b"bin/echo", _elf(), 0o100755), (b"bin/upper", _elf(), 0o100755)))),
        ("etc-version-drift", part(gate.ROOTFS, lambda b: _cpio((b".berryver", f"{RECORD['commit'][:12]}|level 1|v{RECORD['version']}".encode(), 0o100644),
            (b"etc/version", b"0.0.0\n", 0o100644), (b"bin/mini", _elf(), 0o100755),
            (b"bin/echo", _elf(), 0o100755), (b"bin/upper", _elf(), 0o100755)))),
        ("program-elf-machine", part(gate.ROOTFS, lambda b: _cpio((b".berryver", f"{RECORD['commit'][:12]}|level 1|v{RECORD['version']}".encode(), 0o100644),
            (b"etc/version", (RECORD["version"]+"\n").encode(), 0o100644),
            (b"bin/mini", _elf()[:18]+(183).to_bytes(2,"little")+_elf()[20:], 0o100755),
            (b"bin/echo", _elf(), 0o100755), (b"bin/upper", _elf(), 0o100755)))),
    ]
    for key, edit in [("schema", lambda r: {**r, "schema": 2}),
                      ("unknown-record", lambda r: {**r, "extra": 1}),
                      ("missing-record", lambda r: {k:v for k,v in r.items() if k != "commit"}),
                      ("bad-commit", lambda r: {**r, "commit": "deadbeef"}),
                      ("bad-version", lambda r: {**r, "version": "1.0"}),
                      ("bad-version-leading-zero-prerelease", lambda r: {**r, "version": "0.2.1-beta.01"}),
                      ("bad-version-empty-prerelease", lambda r: {**r, "version": "0.2.1-."}),
                      ("bad-version-double-dot-prerelease", lambda r: {**r, "version": "0.2.1-beta..13"}),
                      ("bad-run", lambda r: {**r, "run_id": "0"}),
                      ("bad-ref", lambda r: {**r, "ref": "refs/tags/v0.1.0-beta.1"})]:
        mutations.append((key, lambda rfn=edit: gate.check_x86_parts(parts, rfn(RECORD))))
    mutations += [
        ("record-duplicate-json", lambda: gate.load_build_record(json.dumps(RECORD).replace('"schema": 1', '"schema": 1, "schema": 1', 1).encode())),
        ("manifest-extra", lambda: gate.verify_manifest(files, {**manifest, "components": {**manifest["components"], "/EVIL": {"size": 0, "sha256": "0"*64}}})),
        ("manifest-omitted", lambda: gate.verify_manifest(files, {**manifest, "components": {gate.EFI: manifest["components"][gate.EFI]}})),
        ("manifest-upper-hash", lambda: gate.verify_manifest(files, {**manifest, "components": {**manifest["components"], gate.EFI: {**manifest["components"][gate.EFI], "sha256": manifest["components"][gate.EFI]["sha256"].upper()}}})),
        ("manifest-size", lambda: gate.verify_manifest(files, {**manifest, "components": {**manifest["components"], gate.EFI: {**manifest["components"][gate.EFI], "size": 1}}})),
        ("manifest-digest", lambda: gate.verify_manifest(files, {**manifest, "components": {**manifest["components"], gate.EFI: {**manifest["components"][gate.EFI], "sha256": "0"*64}}})),
        ("manifest-path", lambda: gate.verify_manifest(files, {**manifest, "components": {**manifest["components"], "../EFI": manifest["components"][gate.EFI]}})),
        ("manifest-image", lambda: gate.verify_manifest(files, {**manifest, "image": {**manifest["image"], "sha256": "0"*64}})),
        ("manifest-record", lambda: gate.verify_manifest(files, {**manifest, "build_record": {**manifest["build_record"], "sha256": "0"*64}})),
        ("manifest-record-path", lambda: gate.verify_manifest(files, {**manifest, "build_record": {**manifest["build_record"], "path": "/../record.json"}})),
    ]
    for label, fn in mutations:
        expect_bad(label, fn)
    return len(mutations)


def main():
    if "--self-test" in sys.argv:
        n = self_test()
        print(f"x86-static-gate self-test: {n} mutations rejected, baseline green")
    else:
        print(json.dumps(ok(), sort_keys=True))


if __name__ == "__main__":
    main()
