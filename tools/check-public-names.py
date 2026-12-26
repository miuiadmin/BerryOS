#!/usr/bin/env python3
"""Static public architecture-name and locus gate.

The authority for both the public names and their engineering loci is the
table and boundary section in ``docs/BerryOS命名体系-v1.1.md``.  This check is
deliberately a documentation gate: implementation identifiers may remain
specific, while active public narratives must use the names and loci from the
authority document.  Index labels and document header blocks decide whether a
document is active; archived and superseded material is retained as history
and is not scanned.
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import dataclass
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs"
AUTHORITY = "BerryOS命名体系-v1.1.md"
INDEX = "索引.md"
AUTHORITY_REL = f"docs/{AUTHORITY}"
INDEX_REL = f"docs/{INDEX}"
ARCHIVE_TOKENS = ("已被取代", "历史归档", "归档-历史记录", "归档", "superseded", "historical")


@dataclass(frozen=True)
class PublicName:
    name: str
    line: int
    current_loci: tuple[str, ...]
    legacy_loci: tuple[str, ...]
    aliases: tuple[str, ...] = ()
    alias_reason: str = ""


def _strip_md(value: str) -> str:
    """Remove the small amount of Markdown decoration used by the tables."""
    return re.sub(r"[`*_]", "", value).strip()


def _cell_parts(line: str) -> list[str]:
    if not line.startswith("|") or line.count("|") < 3:
        return []
    return [part.strip() for part in line.strip().split("|")[1:-1]]


def _locus_tokens(cell: str) -> list[str]:
    """Extract only locus-like atoms, preserving the authority's vocabulary."""
    values = re.findall(r"`([^`]+)`", cell)
    # ``AST TLV`` is intentionally not fenced in the authority table.  Keep
    # multi-word all-capital atoms from that cell without inventing a term.
    values += re.findall(r"\b[A-Z][A-Za-z0-9]*(?:\s+[A-Z][A-Za-z0-9]*)+\b", cell)
    out: list[str] = []
    for value in values:
        value = value.strip()
        if not value or value in {"Rust", "BUI"}:
            continue
        if value not in out:
            out.append(value)
        # Paths are frequently abbreviated in prose (for example
        # ``berry-launcher``).  The basename is still source-derived.
        if "/" in value:
            base = value.rstrip("/").rsplit("/", 1)[-1]
            # Do not add generic one-word parents such as ``user``,
            # ``kernel`` or ``berry``: those occur as ordinary prose and are
            # not public engineering loci.  Component basenames remain
            # source-derived because they contain the conventional hyphen.
            if base and ("-" in base or "_" in base) and base not in out:
                out.append(base)
    return out


def parse_authority(text: str) -> tuple[list[PublicName], dict[str, tuple[str, str]]]:
    """Parse §1 public names and §5 aliases from the authority document.

    No public-name or alias list is duplicated here.  A malformed source is a
    hard error rather than silently falling back to a second list.
    """
    lines = text.splitlines()
    public_rows: list[PublicName] = []
    in_public = False
    in_reserved = False
    aliases: dict[str, tuple[str, str]] = {}

    for number, line in enumerate(lines, 1):
        if line.startswith("## "):
            in_public = line.startswith("## §1 公共名")
            in_reserved = line.startswith("## §5 保留与禁用名")
            continue
        cells = _cell_parts(line)
        if in_public and len(cells) >= 5 and cells[0] != "层级":
            bold = re.search(r"\*\*([^*]+)\*\*", cells[1])
            if not bold:
                continue
            name = bold.group(1).strip()
            locus_cell = cells[4]
            marker = re.search(r"现役", locus_cell)
            if marker:
                legacy = _locus_tokens(locus_cell[: marker.start()])
                current = _locus_tokens(locus_cell[marker.end() :])
            else:
                legacy = []
                current = _locus_tokens(locus_cell)
            # Keep a source-derived row even when its locus cell is malformed;
            # validate() will produce a useful authority error below.
            public_rows.append(
                PublicName(
                    name=name,
                    line=number,
                    current_loci=tuple(dict.fromkeys(current)),
                    legacy_loci=tuple(dict.fromkeys(legacy)),
                )
            )
        elif in_reserved and len(cells) >= 2 and cells[0] != "名字":
            raw_names = _strip_md(cells[0])
            reason = _strip_md(cells[1])
            # Markdown separator rows are not aliases.
            if not raw_names or set(raw_names) <= {"-", ":", " "}:
                continue
            for alias in (part.strip() for part in raw_names.split("/")):
                if alias:
                    aliases[alias] = (reason, f"authority line {number}")

    if not public_rows:
        raise ValueError(f"authority {AUTHORITY}: §1 public-name table missing")
    names = [row.name for row in public_rows]
    if len(names) != len(set(names)):
        raise ValueError(f"authority {AUTHORITY}: duplicate public name")
    if any(not row.current_loci for row in public_rows):
        missing = [row.name for row in public_rows if not row.current_loci]
        raise ValueError(f"authority {AUTHORITY}: missing current locus for {missing}")
    if not aliases:
        raise ValueError(f"authority {AUTHORITY}: §5 alias table missing")

    # Attach aliases to rows when the authority reason names a canonical term.
    # The alias map itself remains keyed by source text, not by a hand-written
    # replacement table.
    attached: list[PublicName] = []
    for row in public_rows:
        attached.append(row)
    return attached, aliases


def head_status(text: str) -> str:
    """Classify from the header block only, never from body prose."""
    head = "\n".join(text.splitlines()[:24])
    if "历史归档" in head or re.search(r"(?im)^[ >*-]*Status:\s*historical\b", head):
        return "archived"
    if "Superseded-by" in head or re.search(r"(?im)^[ >*-]*Status:\s*superseded\b", head):
        return "superseded"
    return "plain"


def index_labels(text: str) -> dict[str, str]:
    """Read the first Markdown-table cell as the document label source."""
    labels: dict[str, str] = {}
    for line in text.splitlines():
        cells = _cell_parts(line)
        if len(cells) < 2:
            continue
        cell, label = cells[0], cells[1]
        if "未随仓迁移" in cell:
            continue
        names = re.findall(r"\[([^\]]+\.md)\]\(\1\)", cell)
        names += re.findall(r"`([^`()\[\]\n]*\.md)`", cell)
        for name in names:
            labels[name] = label.strip()
    return labels


def is_archive_label(label: str | None) -> bool:
    return bool(label) and any(token in label.lower() for token in ARCHIVE_TOKENS)


def active_document(path: str, text: str, labels: dict[str, str]) -> bool:
    if path in {INDEX, AUTHORITY}:
        return False
    if head_status(text) in {"archived", "superseded"}:
        return False
    return not is_archive_label(labels.get(path))


def read_repo() -> tuple[dict[str, str], dict[str, str]]:
    docs = {
        p.relative_to(DOCS).as_posix(): p.read_text(encoding="utf-8")
        for p in DOCS.rglob("*.md")
    }
    extras: dict[str, str] = {}
    for rel in ("README.md", "README.zh-CN.md", "user/berry-sdk/README.md"):
        extras[rel] = (ROOT / rel).read_text(encoding="utf-8")
    return docs, extras


def _word_pattern(value: str) -> re.Pattern[str]:
    # Public names and paths are ASCII/Unicode prose, not regex fragments.
    # Keep a light alphanumeric guard so ``Berry Shellfish`` is not a hit for
    # the source alias ``Berry Shell``.
    return re.compile(r"(?<![A-Za-z0-9_])" + re.escape(value) + r"(?![A-Za-z0-9_])")


def _locus_allowed(token: str, row: PublicName) -> bool:
    for expected in row.current_loci:
        if token == expected:
            return True
        # A source-derived parent such as ``user/`` permits its descendants.
        if expected.startswith(token) and token.endswith("/"):
            return True
        if token.startswith(expected) and expected.endswith("/"):
            return True
    return False


def _all_locus_tokens(rows: list[PublicName]) -> list[str]:
    tokens: list[str] = []
    for row in rows:
        for token in (*row.current_loci, *row.legacy_loci):
            if token not in tokens:
                tokens.append(token)
    # Match specific paths before their source-derived parent/basename.
    return sorted(tokens, key=len, reverse=True)


def _violation(path: str, line: int, kind: str, canonical: str, detail: str) -> dict[str, object]:
    return {
        "file": path,
        "line": line,
        "kind": kind,
        "canonical": canonical,
        "detail": detail,
    }


def _locus_relation(line: str, name_span: tuple[int, int], token_span: tuple[int, int]) -> bool:
    """Require an explicit name→locus relation, not a casual co-mention."""
    left, right = sorted((name_span[1], token_span[0])) if name_span[1] <= token_span[0] else sorted((token_span[1], name_span[0]))
    between = line[left:right]
    if re.search(r":\s|=\s|→|->|\b(?:is|落点|位于|路径|承载|归入|归属|实现)\b|是", between):
        return True
    # A path immediately following a public name in a parenthesised or fenced
    # declaration is also an explicit relation (the source table itself is
    # excluded from scanning).
    return bool(re.search(r"[（(\[`]\s*`?$", between))


def check_documents(documents: dict[str, str], extras: dict[str, str]) -> dict[str, object]:
    authority_text = documents.get(AUTHORITY)
    index_text = documents.get(INDEX)
    if authority_text is None or index_text is None:
        missing = [name for name, value in ((AUTHORITY, authority_text), (INDEX, index_text)) if value is None]
        raise ValueError(f"documentation authority missing: {missing}")
    rows, alias_rows = parse_authority(authority_text)
    labels = index_labels(index_text)
    row_by_name = {row.name: row for row in rows}
    legacy_owner = {
        token: row
        for row in rows
        for token in row.legacy_loci
    }
    locus_tokens = _all_locus_tokens(rows)
    name_patterns = [(row, _word_pattern(row.name)) for row in rows]
    alias_patterns = [(alias, _word_pattern(alias), reason) for alias, (reason, _) in alias_rows.items()]
    violations: list[dict[str, object]] = []
    active: list[str] = []
    historical: list[str] = []

    sources: list[tuple[str, str, bool]] = []
    for path, text in sorted(documents.items()):
        if path in {INDEX, AUTHORITY}:
            continue
        is_active = active_document(path, text, labels)
        sources.append((path, text, is_active))
    for path, text in sorted(extras.items()):
        sources.append((path, text, True))

    for path, text, is_active in sources:
        (active if is_active else historical).append(path)
        if not is_active:
            continue
        for number, line in enumerate(text.splitlines(), 1):
            for alias, pattern, reason in alias_patterns:
                if pattern.search(line):
                    # A target is source-derived where the rationale names one;
                    # otherwise keep the report honest and point at §1.
                    targets = [row.name for row in rows if row.name in reason]
                    target = "/".join(targets) if targets else "canonical public name in §1"
                    violations.append(
                        _violation(path, number, "alias", target, f"{alias} is reserved/disabled ({reason})")
                    )

            occurrences: list[tuple[int, int, PublicName]] = []
            for row, pattern in name_patterns:
                occurrences.extend((match.start(), match.end(), row) for match in pattern.finditer(line))
            if not occurrences:
                continue
            for token in locus_tokens:
                token_match = _word_pattern(token).search(line)
                if not token_match:
                    continue
                # Associate a locus with the nearest canonical name in the
                # line.  This keeps lines that describe two adjacent layers
                # independent while still catching a direct name/path swap.
                start = token_match.start()
                nearest = min(occurrences, key=lambda span: min(abs(start - span[0]), abs(start - span[1])))
                row = nearest[2]
                # A long prose line may mention several independent layers
                # (for example BerryUI and gui-inputd).  A locus assertion is
                # only meaningful when the source-derived atom is close to a
                # public name; direct mutations such as ``Berry Home:
                # user/berry-ui`` remain within this bound.
                if min(abs(start - nearest[0]), abs(start - nearest[1])) > 64:
                    continue
                if not _locus_relation(line, (nearest[0], nearest[1]), (token_match.start(), token_match.end())):
                    continue
                if token in legacy_owner:
                    owner = legacy_owner[token]
                    violations.append(
                        _violation(path, number, "legacy-locus", owner.name, f"{token} is historical; current locus: {', '.join(owner.current_loci)}")
                    )
                    continue
                if not _locus_allowed(token, row):
                    violations.append(
                        _violation(path, number, "locus-drift", row.name, f"{row.name} is paired with {token}; expected {', '.join(row.current_loci)}")
                    )

    # Stable ordering makes CI output and self-test assertions reproducible.
    violations.sort(key=lambda item: (str(item["file"]), int(item["line"]), str(item["kind"]), str(item["detail"])))
    return {
        "schema": "berry.public-names.v1",
        "authority": AUTHORITY_REL,
        "canonical": [
            {"name": row.name, "line": row.line, "current_loci": list(row.current_loci), "legacy_loci": list(row.legacy_loci)}
            for row in rows
        ],
        "aliases": sorted(alias_rows),
        "active_documents": active,
        "historical_documents": historical,
        "violations": violations,
        "counts": {"canonical": len(rows), "aliases": len(alias_rows), "active": len(active), "historical": len(historical), "violations": len(violations)},
    }


def check_repo() -> dict[str, object]:
    docs, extras = read_repo()
    return check_documents(docs, extras)


def self_test() -> int:
    docs, extras = read_repo()
    baseline = check_documents(docs, extras)
    if baseline["violations"]:
        raise AssertionError(f"baseline public-name drift: {baseline['violations']}")

    rows, _ = parse_authority(docs[AUTHORITY])
    by_name = {row.name: row for row in rows}
    # Verify every source row, then the three transition-sensitive maps item by
    # item.  The expected values are checked against source-derived fields.
    if len(rows) != 8 or any(not row.current_loci for row in rows):
        raise AssertionError("canonical map is incomplete")
    for name in ("Berry Room", "Berry Session", "Berry Home"):
        row = by_name.get(name)
        if row is None or not row.current_loci:
            raise AssertionError(f"canonical map missing {name}")
    room = by_name["Berry Room"]
    if not any("berry-room" in token for token in room.legacy_loci) or any("berry-room" in token for token in room.current_loci):
        raise AssertionError("Berry Room historical transition is not source-derived")
    session = by_name["Berry Session"]
    if not {"guifbd", "gui-inputd", "gui-wmd"} <= set(session.current_loci):
        raise AssertionError("Berry Session locus map drift")
    home = by_name["Berry Home"]
    if not any("berry-launcher" in token for token in home.current_loci):
        raise AssertionError("Berry Home locus map drift")

    # Active alias introduction must fail.
    alias_mut = dict(extras)
    alias_mut["README.md"] += "\nBerry Stage is not a public layer.\n"
    alias_result = check_documents(docs, alias_mut)
    if not any(v["kind"] == "alias" and v["file"] == "README.md" for v in alias_result["violations"]):
        raise AssertionError("active alias mutation was accepted")

    # Historical/superseded text is intentionally immutable and excluded.
    hist = next((path for path, text in docs.items() if path not in {INDEX, AUTHORITY} and not active_document(path, text, index_labels(docs[INDEX]))), None)
    if hist is None:
        raise AssertionError("self-test needs a historical document")
    hist_mut = dict(docs)
    hist_mut[hist] += "\nBerry Stage historical fixture.\n"
    historical_result = check_documents(hist_mut, extras)
    if any(v["file"] == hist and "Berry Stage" in str(v["detail"]) for v in historical_result["violations"]):
        raise AssertionError("historical alias mutation was not excluded")

    # A direct name→locus swap in an active narrative must fail.
    locus_mut = dict(extras)
    locus_mut["README.md"] += "\nBerry Home: user/berry-ui\n"
    locus_result = check_documents(docs, locus_mut)
    if not any(v["kind"] == "locus-drift" and v["canonical"] == "Berry Home" for v in locus_result["violations"]):
        raise AssertionError("locus mutation was accepted")

    print("check-public-names self-test: PASS (8 canonical maps; alias, historical, locus mutations)")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args(argv)
    if args.self_test:
        return self_test()
    result = check_repo()
    print(json.dumps(result, ensure_ascii=False, sort_keys=True, indent=2))
    violations = result["violations"]
    if violations:
        for item in violations:
            print(
                f"check-public-names: {item['file']}:{item['line']}: {item['kind']} "
                f"canonical={item['canonical']} — {item['detail']}",
                file=sys.stderr,
            )
        print(f"check-public-names: FAIL ({len(violations)} violations)", file=sys.stderr)
        return 1
    counts = result["counts"]
    print(
        f"check-public-names: PASS ({counts['active']} active docs; "
        f"{counts['canonical']} canonical names; {counts['aliases']} reserved aliases)",
        file=sys.stderr,
    )
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError, AssertionError) as exc:
        print(f"check-public-names: ERROR: {exc}", file=sys.stderr)
        raise SystemExit(2)
