#!/usr/bin/env python3
"""Zero-residue receipt gate for the desktop online uninstall transaction.

Usage::

    python3 -B tools/check-desktop-residue.py --self-test
    python3 -B tools/check-desktop-residue.py RECEIPT.json

The gate is intentionally host-only: it checks the explicit receipt emitted by
svcmgr and never treats a status copy as evidence of file/mount/font cleanup.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path

SCHEMA = "berry.desktop-residue.v1"
FIELDS = (
    "layer_files",
    "mounts",
    "font_cache_entries",
    "font_cache_bytes",
    "gui_processes",
    "slots",
    "handles",
    "gifts",
)


def _zero() -> dict[str, int]:
    return {name: 0 for name in FIELDS}


def verify_receipt(receipt: dict) -> dict:
    if receipt.get("schema") != SCHEMA:
        raise ValueError("schema mismatch")
    if receipt.get("receipt_line") != "DESKTOP-UNINSTALL residue=0":
        raise ValueError("missing explicit residue line")
    baseline = receipt.get("baseline")
    after = receipt.get("after")
    if not isinstance(baseline, dict) or not isinstance(after, dict):
        raise ValueError("baseline/after must be objects")
    if any(not isinstance(baseline.get(k), int) for k in FIELDS):
        raise ValueError("baseline fields missing")
    if any(not isinstance(after.get(k), int) for k in FIELDS):
        raise ValueError("after fields missing")
    if baseline != _zero() or after != baseline:
        raise ValueError("receipt is not zero and baseline-identical")
    if receipt.get("residue_zero") is not True:
        raise ValueError("residue_zero must be true")
    return {
        "schema": SCHEMA,
        "residue_zero": True,
        "fields": list(FIELDS),
        "runtime_guest": receipt.get("runtime_guest", "NOT_PROVEN"),
    }


def sample() -> dict:
    return {
        "schema": SCHEMA,
        "baseline": _zero(),
        "after": _zero(),
        "residue_zero": True,
        "receipt_line": "DESKTOP-UNINSTALL residue=0",
        "runtime_guest": "NOT_PROVEN",
    }


def self_test() -> dict:
    good = sample()
    verify_receipt(good)
    rejected = 0
    for field in FIELDS:
        bad = json.loads(json.dumps(good))
        bad["after"][field] = 1
        try:
            verify_receipt(bad)
        except ValueError:
            rejected += 1
        else:
            raise AssertionError(f"leaked {field} was accepted")
    for key, value in (
        ("schema", "wrong"),
        ("receipt_line", "DESKTOP-UNINSTALL residue=1"),
    ):
        bad = json.loads(json.dumps(good))
        bad[key] = value
        try:
            verify_receipt(bad)
        except ValueError:
            rejected += 1
        else:
            raise AssertionError(f"mutation {key} was accepted")
    return {"schema": SCHEMA, "mutations_rejected": rejected, "residue_zero": True}


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("receipt", nargs="?", type=Path)
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()
    if args.self_test:
        print(json.dumps(self_test(), sort_keys=True))
        return
    if args.receipt is None:
        ap.error("receipt path is required unless --self-test is used")
    result = verify_receipt(json.loads(args.receipt.read_text(encoding="utf-8")))
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
