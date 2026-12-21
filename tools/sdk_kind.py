#!/usr/bin/env python3
"""Shared source-kind inference for SDK governance ledgers.

The parser intentionally reads only public Rust declarations and public re-exports.
It is a source contract, not a compiler or runtime proof.
"""
from __future__ import annotations

import re
from pathlib import Path


def direct_kind(source: str, name: str) -> str | None:
    """Return fn/type/const for a public declaration in *source*."""
    escaped = re.escape(name)
    if re.search(rf"^\s*pub\s+const\s+{escaped}\b", source, re.M):
        return "const"
    if re.search(rf"^\s*pub\s+(?:const\s+)?fn\s+{escaped}\b", source, re.M):
        return "fn"
    if re.search(
        rf"^\s*pub\s+(?:struct|enum|type|trait)\s+{escaped}\b", source, re.M
    ):
        return "type"
    return None


def source_kind(src_dir: Path, name: str, module: str | None = None) -> str:
    """Infer an exported SDK name's kind from a Rust source tree.

    Module-local declarations are preferred, then nested module declarations.  A
    public external re-export has no declaration available in this crate; current
    SDK contracts classify those re-exports as types, which is itself checked by
    the ledger and catches a later local declaration drift.
    """
    files = []
    if module:
        candidate = src_dir / ("lib.rs" if module == "crate" else f"{module}.rs")
        if candidate.is_file():
            files.append(candidate)
        nested = src_dir / module
        if nested.is_dir():
            files.extend(sorted(nested.rglob("*.rs")))
    for path in sorted(src_dir.rglob("*.rs")):
        if path not in files:
            files.append(path)

    for path in files:
        text = path.read_text(encoding="utf-8")
        kind = direct_kind(text, name)
        if kind:
            return kind

    # External `pub use` declarations are part of the public source contract.
    # Their defining crate is intentionally outside this repository; the L4
    # ledger currently records these as type faces (Rect/FsErr/CRT0_ANCHOR's
    # const is locally declared in app.rs and is found above).
    pattern = re.compile(rf"^\s*pub\s+use\s+[^;]*\b{re.escape(name)}\b", re.M)
    for path in files:
        if pattern.search(path.read_text(encoding="utf-8")):
            return "type"
    raise ValueError(f"cannot infer source kind for {name} (module {module})")


__all__ = ["direct_kind", "source_kind"]
