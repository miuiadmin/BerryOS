#!/usr/bin/env python3
"""Exact static package contract for the Watch CPIO variant.

This module intentionally checks package names and file types only.  It does
not claim GUI readiness, power behavior, or device execution.
"""
from __future__ import annotations

from collections.abc import Mapping
from typing import Any

CORE_ANCHORS = (
    b"bin/devmgr",
    b"bin/fsmgr",
    b"bin/vblk",
    b"bin/berry-verify",
    b"bin/berry-power",
    b"bin/berry-thermal",
    b"bin/bsh",
    b"bin/berryctl",
    b"bin/ps",
    b"bin/uubox",
)

# Exact path prefixes are intentional: a suffixed look-alike must not satisfy
# or evade the product package denylist.
FORBIDDEN_PREFIXES = (
    b"bin/berry-launcher",
    b"font/NotoSans-Fallback-Regular.ttf",
    b"font/NotoSansArabic-Regular.ttf",
    b"font/NotoSansHebrew-Regular.ttf",
    b"app/",
)

REGULAR = 0o100000
TYPE_MASK = 0o170000


def _items(entries: Any) -> list[tuple[bytes, int]]:
    """Normalize catalog mappings or typed CPIO tuples while retaining duplicates."""
    if isinstance(entries, Mapping):
        raw = ((name, value[0]) for name, value in entries.items())
    else:
        raw = ((item[0], item[1]) for item in entries)
    out: list[tuple[bytes, int]] = []
    for name, mode in raw:
        if isinstance(name, str):
            name = name.encode()
        if not isinstance(name, bytes) or not isinstance(mode, int):
            raise ValueError("catalog member must be (bytes name, integer mode)")
        out.append((name, mode))
    return out


def check_watch_cpio_package(entries: Any) -> dict[str, Any]:
    """Validate exact Watch package anchors and forbidden members.

    ``entries`` may be the mapping returned by ``smoke-app-grants.catalog`` or
    the raw ``_cpio_entries_typed`` sequence.  Core anchors must be regular
    files; non-core aliases may remain symlinks but cannot satisfy a core name.
    """
    items = _items(entries)
    names = [name for name, _mode in items]
    if len(names) != len(set(names)):
        raise ValueError("duplicate Watch CPIO member")

    for name in names:
        if any(name.startswith(prefix) for prefix in FORBIDDEN_PREFIXES):
            raise ValueError(f"forbidden Watch CPIO member: {name!r}")

    by_name = {name: mode for name, mode in items}
    missing = [name for name in CORE_ANCHORS if name not in by_name]
    if missing:
        raise ValueError(f"missing Watch core anchors: {missing!r}")

    nonregular = [
        name for name in CORE_ANCHORS
        if by_name[name] & TYPE_MASK != REGULAR
    ]
    if nonregular:
        raise ValueError(f"Watch core anchors must be regular files: {nonregular!r}")

    return {
        "schema": "berry.watch-cpio.v1",
        "scope": "package-static",
        "core_anchors": [name.decode("ascii") for name in CORE_ANCHORS],
        "forbidden_absent": True,
        "gui_ready": "NOT_PROVEN",
        "off_wakeups": "NOT_MEASURED",
    }


__all__ = ["CORE_ANCHORS", "FORBIDDEN_PREFIXES", "check_watch_cpio_package"]
