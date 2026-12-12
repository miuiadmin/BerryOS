#!/usr/bin/env python3
"""Synchronize the packaged uname version with the system Cargo workspace."""

import argparse
from pathlib import Path
import re
import tomllib


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="update the packaged snapshot (default: check only)")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    path = root / "user/berry-libc/uname-release.txt"
    try:
        with (root / "Cargo.toml").open("rb") as source:
            version = tomllib.load(source)["workspace"]["package"]["version"]
        if not isinstance(version, str) or not re.fullmatch(r"[0-9A-Za-z.+-]{1,64}", version):
            raise ValueError("invalid system version for the 64-byte uname snapshot")
        expected = (version + "\n").encode("ascii")
        if args.write:
            path.write_bytes(expected)
        elif path.read_bytes() != expected:
            raise ValueError("snapshot differs from the root workspace; run with --write")
    except (OSError, KeyError, ValueError) as exc:
        parser.exit(1, f"uname version snapshot: {exc}\n")
    print(f"uname version snapshot: {version}")


if __name__ == "__main__":
    main()
