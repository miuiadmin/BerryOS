#!/usr/bin/env python3
"""Derive a standalone VM disk from a pinned raw image and verify its virtual sectors."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


FORMATS = {".vmdk": "vmdk", ".vdi": "vdi"}


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def qemu_img(*args):
    return subprocess.run(["qemu-img", *map(str, args)], check=True, capture_output=True, text=True).stdout


def derive(raw, output, expected):
    if raw.is_symlink() or not raw.is_file():
        raise ValueError("source must be a regular raw image")
    if output.exists() or output.is_symlink():
        raise ValueError("destination already exists")
    fmt = FORMATS.get(output.suffix)
    if fmt is None:
        raise ValueError("destination must end in .vmdk or .vdi")
    if not re.fullmatch(r"[0-9a-f]{64}", expected) or sha256(raw) != expected:
        raise ValueError("raw image SHA-256 does not match the expected digest")
    size = raw.stat().st_size
    if size == 0 or size % 512:
        raise ValueError("raw image must contain complete 512-byte sectors")
    raw, output = raw.absolute(), output.absolute()
    with tempfile.TemporaryDirectory(prefix=".berry-vm-disk-", dir=output.parent) as scratch:
        candidate = Path(scratch) / output.name
        options = ("-o", "subformat=monolithicSparse") if fmt == "vmdk" else ()
        qemu_img("convert", "-f", "raw", "-O", fmt, *options, raw, candidate)
        info = json.loads(qemu_img("info", "--output=json", candidate))
        if info.get("format") != fmt or info.get("virtual-size") != size or "backing-filename" in info:
            raise ValueError("derived disk has an unexpected format, size or backing file")
        qemu_img("compare", "-f", "raw", "-F", fmt, raw, candidate)
        if sha256(raw) != expected:
            raise ValueError("raw image changed during derivation")
        digest = sha256(candidate)
        # The staging directory is on the destination filesystem. Publish without
        # replacing an existing disk, including one created after preflight.
        os.link(candidate, output)
    return {"schema": 1, "acceptance": "sector-equivalent-only", "format": fmt,
            "raw_sha256": expected, "disk_sha256": digest, "virtual_size": size}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("raw", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--raw-sha256", required=True, help="independently verified raw image SHA-256")
    args = parser.parse_args()
    try:
        receipt = derive(args.raw, args.output, args.raw_sha256)
    except subprocess.CalledProcessError as exc:
        parser.exit(1, f"VM disk: qemu-img failed: {exc.stderr.strip()}\n")
    except (ValueError, OSError) as exc:
        parser.exit(1, f"VM disk: {exc}\n")
    print(json.dumps(receipt, sort_keys=True))


if __name__ == "__main__":
    main()
