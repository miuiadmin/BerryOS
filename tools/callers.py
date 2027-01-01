#!/usr/bin/env python3
"""List production vs. test callers of Rust functions before optimizing them.

A function that is only reached from ``#[cfg(test)]`` modules is not on any
runtime hot path; optimizing it yields no measurable system change. Run this
before spending effort on a scheduler or UI "hot path" to confirm it is one.

This is a textual scan (definition/call sites by identifier), not a call graph.
It is deliberately conservative: comment lines are skipped, ``#[cfg(test)]``
module bodies are tracked by brace depth, and ``fn`` definitions are excluded
from their own caller list. False positives (same identifier in an unrelated
module) are possible; read the reported file:line before drawing conclusions.
"""

import argparse
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
SCAN_DIRS = ("arch", "balface", "dtbface", "kernel", "sched", "user")
# Files that are entirely test-only at runtime (invoked from the kernel's ktest
# mode, not from any production path). Calls here never count as production.
TEST_ONLY_FILES = ("kernel/src/ktest.rs",)


def strip_comment(line: str) -> str:
    """Drop ``//`` comments; block comments are rare in this tree and left as-is."""
    idx = line.find("//")
    return line if idx < 0 else line[:idx]


def test_region_lines(path: Path) -> set[int]:
    """Line numbers inside any ``#[cfg(test)] mod name { ... }`` body."""
    try:
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return set()
    inside: set[int] = set()
    depth = -1  # -1 = not tracking; >= 0 = brace depth inside a cfg(test) region
    for i, raw in enumerate(lines, 1):
        code = strip_comment(raw)
        if depth < 0:
            if not re.search(r"#\[cfg\(test\)\]", code):
                continue
            depth = 0  # start tracking from this line
        inside.add(i)  # every line from the attribute to the closing brace / ';'
        depth += code.count("{") - code.count("}")
        # Close on a brace-balanced block OR a ';' at depth 0 (out-of-line `mod x;`,
        # `const X: T = ...;`, `use ...;`). Without this a brace-less item would
        # swallow the whole file up to the next unrelated '{'.
        if depth <= 0 and ("{" in code or ";" in code):
            depth = -1
    return inside


def in_use_statement(path: Path, lineno: int) -> bool:
    """True if the identifier sits inside a (possibly multi-line) ``use`` statement."""
    try:
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return False
    # Walk back to the last line ending a statement (';' or '}' at depth 0) or file start.
    for i in range(lineno - 1, max(-1, lineno - 40), -1):
        code = strip_comment(lines[i]).strip()
        if not code:
            continue
        if re.match(r"(pub(\([^)]*\))?\s+)?use\s+", code):
            return True
        if code.endswith(";") or code == "}":
            return False
    return False


def find(name: str) -> list[tuple[Path, int, str, bool]]:
    out = subprocess.run(
        ["rg", "-n", "--no-heading", "--color", "never", "-t", "rust", r"\b" + re.escape(name) + r"\b", *SCAN_DIRS],
        cwd=ROOT, text=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
    )
    hits = []
    for row in out.stdout.splitlines():
        try:
            file, lineno, text = row.split(":", 2)
        except ValueError:
            continue
        path = ROOT / file
        hits.append((path, int(lineno), text, False))
    return hits


def classify(name: str) -> dict:
    hits = find(name)
    test_lines: dict[Path, set[int]] = {}
    defs, prod, test = [], [], []
    for path, lineno, text, _ in hits:
        code = strip_comment(text)
        if not re.search(r"\b" + re.escape(name) + r"\b", code):
            continue  # identifier only appeared inside a comment
        if re.search(r"\bfn\s+" + re.escape(name) + r"\b", code):
            defs.append((path, lineno, code.strip()))
            continue
        if re.match(r"\s*(pub(\([^)]*\))?\s+)?use\s+", code) or in_use_statement(path, lineno):
            continue  # import / re-export, not a call site
        if path not in test_lines:
            test_lines[path] = test_region_lines(path)
        rel = path.relative_to(ROOT).as_posix()
        is_test = lineno in test_lines[path] or rel in TEST_ONLY_FILES
        (test if is_test else prod).append((path, lineno, code.strip()))
    return {"defs": defs, "prod": prod, "test": test}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("functions", nargs="+", help="Rust function names to check")
    parser.add_argument("--all", action="store_true", help="also list test callers (default: summary only)")
    args = parser.parse_args()

    status = 0
    for name in args.functions:
        r = classify(name)
        if not r["defs"]:
            print(f"{name}: no definition found in {', '.join(SCAN_DIRS)}")
            status = 2
            continue
        tag = "TEST-ONLY" if r["prod"] == [] and r["test"] else ("UNUSED" if r["prod"] == [] else "production")
        print(f"{name}: {tag}  (prod={len(r['prod'])} test={len(r['test'])})")
        for path, lineno, text in r["defs"]:
            print(f"  def   {path.relative_to(ROOT)}:{lineno}  {text[:70]}")
        for path, lineno, text in r["prod"]:
            print(f"  prod  {path.relative_to(ROOT)}:{lineno}  {text[:70]}")
        if args.all:
            for path, lineno, text in r["test"]:
                print(f"  test  {path.relative_to(ROOT)}:{lineno}  {text[:70]}")
        if tag == "TEST-ONLY":
            status = max(status, 1)
    return status


if __name__ == "__main__":
    sys.exit(main())
