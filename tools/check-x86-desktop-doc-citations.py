#!/usr/bin/env python3
"""Validate the living x86 desktop standard's local links and file:line citations.

The checker is intentionally small and host-only.  It resolves Markdown links
relative to the document, then verifies every backtick citation of the form
``path/to/file:START-END`` against the current worktree.  ``--self-test``
mutates an in-memory copy and must reject a missing file and an out-of-range
line without touching the repository.
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOC = ROOT / "docs/x86桌面运行链与可插拔桌面-v1.0.md"
CITATION_RE = re.compile(r"`([^`\s]+):(\d+)(?:-(\d+))?`")
LINK_RE = re.compile(r"\[[^\]]+\]\(([^)]+)\)")


def _local_path(raw: str, base: Path) -> Path | None:
    target = raw.split("#", 1)[0].strip()
    if not target or target.startswith(("http://", "https://", "mailto:")):
        return None
    return (base / target).resolve()


def check_text(text: str, *, root: Path, doc: Path) -> list[str]:
    errors: list[str] = []
    base = doc.parent
    for raw in LINK_RE.findall(text):
        path = _local_path(raw, base)
        if path is not None and not path.is_file():
            errors.append(f"link missing: {raw}")
    for match in CITATION_RE.finditer(text):
        raw, first, last = match.group(1), int(match.group(2)), int(match.group(3) or match.group(2))
        path = (root / raw).resolve()
        if not path.is_file():
            errors.append(f"citation file missing: {raw}")
            continue
        if first < 1 or last < first:
            errors.append(f"citation range invalid: {raw}:{first}-{last}")
            continue
        count = len(path.read_text(encoding="utf-8").splitlines())
        if last > count:
            errors.append(f"citation out of range: {raw}:{first}-{last} (lines={count})")
    return errors


def check() -> int:
    if not DOC.is_file():
        print(f"x86-doc-citations: missing {DOC}", file=sys.stderr)
        return 1
    errors = check_text(DOC.read_text(encoding="utf-8"), root=ROOT, doc=DOC)
    if errors:
        print("x86-doc-citations: FAIL")
        for error in errors:
            print(f"- {error}")
        return 1
    print(json.dumps({"schema": "berry.x86-desktop-doc-citations.v1", "status": "PASS",
                      "document": str(DOC.relative_to(ROOT)), "citations": "resolved"},
                     ensure_ascii=False))
    return 0


def self_test() -> int:
    baseline = DOC.read_text(encoding="utf-8")
    if check_text(baseline, root=ROOT, doc=DOC):
        raise AssertionError("baseline citations are not green")
    mutated = baseline.replace("products/x86-headless/product.toml:30-67",
                              "products/x86-headless/product.toml:30-99999", 1)
    if not any("out of range" in error for error in check_text(mutated, root=ROOT, doc=DOC)):
        raise AssertionError("out-of-range citation mutation was accepted")
    broken = baseline + "\n[broken](missing/x86-desktop-doc.md)\n"
    if not any("link missing" in error for error in check_text(broken, root=ROOT, doc=DOC)):
        raise AssertionError("missing-link mutation was accepted")
    print("x86-doc-citations self-test: PASS (2 mutation legs + baseline)")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    return self_test() if args.self_test else check()


if __name__ == "__main__":
    raise SystemExit(main())
