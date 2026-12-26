#!/usr/bin/env python3
"""QEMU evidence leg for the tier-pressure producer slice.

NOT_RUN in this slice: no ARM64 image was built.  Run later with an assembled
QEMU image, for example::

    python3 -B tools/smoke-tier-pressure.py --image OUT/berryos.img --serial OUT/pressure.log

The guest leg is deliberately separate from the host mutation tests.  It must
record a monotonic receipt generation, verify that heat/low-battery/screen-off
only downgrade, verify recovery never exceeds the base profile, and verify a
missing sensor keeps the previous cap instead of writing zero pressure.
"""
from __future__ import annotations

import argparse
from pathlib import Path


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--serial", type=Path, required=True)
    args = parser.parse_args()
    # This leg is a written follow-up contract only; it is not run as part of
    # the host slice.  Refuse accidental claims when no evidence exists.
    if not args.image.is_file():
        raise SystemExit(f"NOT_RUN: image not found: {args.image}")
    raise SystemExit("NOT_RUN: QEMU pressure evidence is a follow-up leg")


if __name__ == "__main__":
    raise SystemExit(main())
