#!/usr/bin/env python3
"""Static admission-path gate for rootfs application launches.

This is deliberately a source/AST-order check.  It does not build an image or
boot EFI.  The gate follows the frozen two-entrypoint contract in svcmgr:

* ``run_rootfs_child`` (boot batch): content gate -> P3 -> product policy ->
  ``app_launch``.
* ``app_serve_spawn`` (APP_SPAWN): ``app_read_guards`` before slot recycle,
  P3 before ``app_launch``, and the product-locked refusal before spawn.

The duplicate ``app_read_guards`` call at the head of ``app_launch`` is part of
that function's existing contract and is intentionally accepted.
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Iterable

ROOT = Path(__file__).resolve().parent.parent
SOURCE_RELS = (
    Path("user/bins/svcmgr/src/main.rs"),
    Path("user/bins/svcmgr/src/lib.rs"),
)
EXPECTED_CALLERS = {
    "run_rootfs_child": "boot-batch",
    "app_serve_spawn": "APP_SPAWN",
}
SIG_REFUSED_SYMBOL = "sigproto::ECO_SIG_REFUSED"


class AdmissionGateError(RuntimeError):
    """One or more source-order invariants are missing."""


@dataclass(frozen=True)
class Function:
    name: str
    start: int
    body_start: int
    body_end: int
    line: int


@dataclass(frozen=True)
class Call:
    name: str
    start: int
    end: int
    function: Function
    line: int


@dataclass(frozen=True)
class SourceUnit:
    path: Path
    text: str
    masked: str
    functions: tuple[Function, ...]


FN_RE = re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(")
CALL_RE = re.compile(r"\b(app_launch|spawn_rootfs_elf_with|spawn_rootfs_elf)\s*\(")
P3_RE = re.compile(r"\bp3_sig_guard\s*\(")
IDENT_RE = re.compile(r"\b(?:tree_probe::)?product_locked\s*\(")
REFUSED_RE = re.compile(r"\bsigproto::ECO_SIG_REFUSED\b")


def _blank(out: list[str], begin: int, end: int, text: str) -> None:
    """Blank a non-code region while preserving offsets and newlines."""
    for i in range(begin, end):
        if text[i] != "\n":
            out[i] = " "


def _raw_string_start(text: str, i: int) -> tuple[int, str] | None:
    """Return (quote-index, terminator) for a Rust raw string at *i*."""
    # Rust accepts r"...", r#"..."#, and byte raw strings br#"..."#.
    j = i
    if text.startswith("br", j):
        j += 2
    elif text.startswith("r", j):
        j += 1
    else:
        return None
    hashes = 0
    while j < len(text) and text[j] == "#":
        hashes += 1
        j += 1
    if j >= len(text) or text[j] != '"':
        return None
    marker = '"' + ("#" * hashes)
    return j, marker


def mask_rust(text: str) -> str:
    """Mask comments and literals, preserving source offsets/newlines.

    The checker must not accept a comment that merely mentions an anchor.  A
    small lexer is enough here and avoids making a dependency on rustc or an
    external parser in host tests.
    """
    out = list(text)
    n = len(text)
    i = 0
    while i < n:
        if text.startswith("//", i):
            j = text.find("\n", i + 2)
            if j < 0:
                j = n
            _blank(out, i, j, text)
            i = j
            continue
        if text.startswith("/*", i):
            j = i + 2
            depth = 1
            while j < n and depth:
                if text.startswith("/*", j):
                    depth += 1
                    j += 2
                elif text.startswith("*/", j):
                    depth -= 1
                    j += 2
                else:
                    j += 1
            _blank(out, i, j, text)
            i = j
            continue

        raw = _raw_string_start(text, i)
        if raw is not None and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            quote, marker = raw
            j = text.find(marker, quote + 1)
            if j < 0:
                j = n
            else:
                j += len(marker)
            _blank(out, i, j, text)
            i = j
            continue

        ch = text[i]
        # Ordinary strings and byte strings.  Prefix letters stay code, but
        # the quoted payload (including braces and fake call names) is blanked.
        if ch == '"':
            j = i + 1
            escaped = False
            while j < n:
                c = text[j]
                if c == "\n" and not escaped:
                    break
                if c == '"' and not escaped:
                    j += 1
                    break
                if c == "\\" and not escaped:
                    escaped = True
                else:
                    escaped = False
                j += 1
            _blank(out, i, j, text)
            i = j
            continue
        # Mask a character literal but leave lifetime syntax ('a) alone.
        if ch == "'" and i + 1 < n:
            if text[i + 1] == "\\":
                # Escape char literal: the closing quote sits at i+3 for a
                # two-char escape ('\n'), or right after the '}' of '\u{...}'.
                # The old i+4 probe read one past the closing quote, so escape
                # literals were never masked and '\u{...}' braces leaked into
                # brace matching.
                if i + 3 < n and text[i + 2] == "u" and text[i + 3] == "{":
                    close = text.find("}", i + 4)
                    q = close + 1 if close != -1 else -1
                else:
                    q = i + 3
                if q != -1 and q < n and text[q] == "'":
                    _blank(out, i, q + 1, text)
                    i = q + 1
                    continue
            elif i + 2 < n and text[i + 2] == "'":
                _blank(out, i, i + 3, text)
                i += 3
                continue
        i += 1
    return "".join(out)


def _matching(masked: str, opening: int, left: str, right: str) -> int:
    depth = 0
    for i in range(opening, len(masked)):
        if masked[i] == left:
            depth += 1
        elif masked[i] == right:
            depth -= 1
            if depth == 0:
                return i
    raise AdmissionGateError(f"unclosed {left}{right} at offset {opening}")


def _line(text: str, offset: int) -> int:
    return text.count("\n", 0, offset) + 1


def parse_functions(path: Path, text: str, masked: str) -> tuple[Function, ...]:
    found: list[Function] = []
    for match in FN_RE.finditer(masked):
        open_paren = masked.find("(", match.start(), match.end())
        close_paren = _matching(masked, open_paren, "(", ")")
        open_brace = masked.find("{", close_paren + 1)
        if open_brace < 0:
            raise AdmissionGateError(f"{path}: function {match.group(1)} has no body")
        close_brace = _matching(masked, open_brace, "{", "}")
        found.append(
            Function(
                name=match.group(1),
                start=match.start(),
                body_start=open_brace + 1,
                body_end=close_brace,
                line=_line(text, match.start()),
            )
        )
    return tuple(found)


def load_units(root: Path = ROOT, source_text: dict[Path, str] | None = None) -> tuple[SourceUnit, ...]:
    units: list[SourceUnit] = []
    source_text = source_text or {}
    for rel in SOURCE_RELS:
        path = root / rel
        text = source_text.get(rel)
        if text is None:
            if not path.exists():
                continue
            text = path.read_text(encoding="utf-8")
        masked = mask_rust(text)
        units.append(SourceUnit(rel, text, masked, parse_functions(rel, text, masked)))
    if not units:
        raise AdmissionGateError("svcmgr source files missing")
    return tuple(units)


def _containing_function(unit: SourceUnit, offset: int) -> Function | None:
    candidates = [f for f in unit.functions if f.body_start <= offset < f.body_end]
    if not candidates:
        return None
    return max(candidates, key=lambda f: f.body_start)


def all_calls(unit: SourceUnit) -> tuple[Call, ...]:
    calls: list[Call] = []
    for match in CALL_RE.finditer(unit.masked):
        fn = _containing_function(unit, match.start())
        if fn is None:
            continue
        # A function declaration is not inside its own body, but this guard
        # keeps the distinction explicit for malformed/inline source fixtures.
        prefix = unit.masked[max(fn.start, match.start() - 16):match.start()]
        if re.search(r"\bfn\s*$", prefix):
            continue
        open_paren = unit.masked.find("(", match.start(), match.end())
        end = _matching(unit.masked, open_paren, "(", ")") + 1
        calls.append(Call(match.group(1), match.start(), end, fn, _line(unit.text, match.start())))
    return tuple(calls)


def _regex_positions(body: str, pattern: re.Pattern[str]) -> list[int]:
    return [m.start() for m in pattern.finditer(body)]


def _body(unit: SourceUnit, fn: Function) -> str:
    return unit.masked[fn.body_start:fn.body_end]


def _calls_in(unit: SourceUnit, fn: Function, name: str) -> list[Call]:
    pattern = re.compile(r"\b" + re.escape(name) + r"\s*\(")
    out: list[Call] = []
    for match in pattern.finditer(unit.masked, fn.body_start, fn.body_end):
        opening = unit.masked.find("(", match.start(), match.end())
        end = _matching(unit.masked, opening, "(", ")") + 1
        out.append(Call(name, match.start(), end, fn, _line(unit.text, match.start())))
    return out


def _call_args(unit: SourceUnit, call: Call) -> list[str]:
    opening = unit.masked.find("(", call.start, call.end)
    raw = unit.masked[opening + 1:call.end - 1]
    parts: list[str] = []
    begin = 0
    depth = 0
    for i, ch in enumerate(raw):
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
        elif ch == "," and depth == 0:
            parts.append(raw[begin:i].strip())
            begin = i + 1
    tail = raw[begin:].strip()
    if tail:
        parts.append(tail)
    return parts


def _check_p3_shape(unit: SourceUnit, fn: Function, call: Call, errors: list[str]) -> None:
    args = _call_args(unit, call)
    if len(args) != 5 or not re.fullmatch(r"(?:&mut\s+)?step", args[-1].strip() if args else ""):
        errors.append(
            f"{unit.path}:{call.line} {fn.name}: p3_sig_guard must keep five args with final 1-page `step`"
        )
    body = _body(unit, fn)
    if not re.search(r"STEP_WIN[\s\S]{0,220}\b512\b", body):
        errors.append(f"{unit.path}:{fn.line} {fn.name}: p3 call has no 512-byte STEP_WIN stack window")


def _find_app_batch_range(unit: SourceUnit, fn: Function) -> tuple[int, int] | None:
    body = _body(unit, fn)
    match = re.search(r"\bif\s+app_n\s*>\s*0\s*&&\s*!\s*prod_form\s*\(\s*\)\s*\{", body)
    if not match:
        return None
    opening = unit.masked.find("{", fn.body_start + match.start(), fn.body_start + match.end())
    closing = _matching(unit.masked, opening, "{", "}")
    return opening, closing


def _ordered_policy_ok(
    unit: SourceUnit,
    fn: Function,
    p3: Call,
    launch: Call,
    errors: list[str],
) -> None:
    body = _body(unit, fn)
    p3_rel = p3.start - fn.body_start
    launch_rel = launch.start - fn.body_start
    policy = [p for p in _regex_positions(body, IDENT_RE) if p3_rel < p < launch_rel]
    refused = [p for p in _regex_positions(body, REFUSED_RE) if p3_rel < p < launch_rel]
    if not policy:
        errors.append(f"{unit.path}:{fn.line} {fn.name}: product_locked policy branch missing before app_launch")
    if not refused:
        errors.append(
            f"{unit.path}:{fn.line} {fn.name}: product-locked refusal `{SIG_REFUSED_SYMBOL}` missing before spawn"
        )
    if policy and refused and policy[0] > refused[0]:
        errors.append(f"{unit.path}:{fn.line} {fn.name}: refusal must follow product_locked policy check")


def _check_entrypoint(unit: SourceUnit, fn: Function, calls: list[Call], errors: list[str]) -> None:
    if fn.name not in EXPECTED_CALLERS:
        errors.append(
            f"{unit.path}:{fn.line} {fn.name}: new app_launch entrypoint is not in the frozen inventory"
        )
        return
    if len(calls) != 1:
        errors.append(f"{unit.path}:{fn.line} {fn.name}: expected one app_launch call, found {len(calls)}")
        return
    launch = calls[0]
    guards = _calls_in(unit, fn, "app_read_guards")
    p3s = _calls_in(unit, fn, "p3_sig_guard")
    recycles = _calls_in(unit, fn, "app_spawn_recycle")
    if fn.name == "app_serve_spawn":
        if not guards or (recycles and guards[0].start > recycles[0].start):
            errors.append(
                f"{unit.path}:{fn.line} app_serve_spawn: app_read_guards must precede slot recycle"
            )
        if not recycles:
            errors.append(f"{unit.path}:{fn.line} app_serve_spawn: slot recycle anchor missing")
    elif guards:
        # The boot call site intentionally relies on app_launch's duplicate
        # read guard; a guard here would be redundant but remains acceptable.
        pass
    if not p3s:
        errors.append(f"{unit.path}:{fn.line} {fn.name}: p3_sig_guard call missing")
    else:
        p3 = min(p3s, key=lambda c: c.start)
        _check_p3_shape(unit, fn, p3, errors)
        if p3.start > launch.start:
            errors.append(f"{unit.path}:{fn.line} {fn.name}: p3_sig_guard must precede app_launch")
        _ordered_policy_ok(unit, fn, p3, launch, errors)
        if fn.name == "run_rootfs_child":
            prefix = unit.masked[fn.body_start:p3.start]
            if "content_ok" not in prefix:
                errors.append(
                    f"{unit.path}:{fn.line} run_rootfs_child: content gate must precede p3_sig_guard"
                )


def _check_direct_spawns(unit: SourceUnit, calls: Iterable[Call], errors: list[str]) -> None:
    calls = tuple(calls)
    app_launch_fn = next((f for f in unit.functions if f.name == "app_launch"), None)
    if app_launch_fn is not None:
        inner = [c for c in calls if c.function == app_launch_fn and c.name.startswith("spawn_rootfs_elf")]
        guards = _calls_in(unit, app_launch_fn, "app_read_guards")
        for c in inner:
            if not guards or guards[0].start > c.start:
                errors.append(
                    f"{unit.path}:{c.line} app_launch: spawn_rootfs_elf* is not preceded by app_read_guards"
                )
    for c in calls:
        if not c.name.startswith("spawn_rootfs_elf"):
            continue
        fn = c.function
        if fn.name == "app_serve_spawn":
            errors.append(
                f"{unit.path}:{c.line} app_serve_spawn: direct {c.name} app path bypasses app_launch admission"
            )
        elif fn.name == "run_rootfs_child":
            batch = _find_app_batch_range(unit, fn)
            if batch is not None and batch[0] < c.start < batch[1]:
                errors.append(
                    f"{unit.path}:{c.line} run_rootfs_child: direct {c.name} inside boot app batch bypasses admission"
                )
        elif fn.name.startswith("app_") and fn.name != "app_launch":
            errors.append(
                f"{unit.path}:{c.line} {fn.name}: direct {c.name} app path bypasses admission"
            )


def _inventory(units: tuple[SourceUnit, ...], calls: tuple[Call, ...]) -> list[dict[str, object]]:
    out: list[dict[str, object]] = []
    for fn_name, kind in EXPECTED_CALLERS.items():
        fn_calls = [c for c in calls if c.function.name == fn_name and c.name == "app_launch"]
        if fn_calls:
            out.append(
                {
                    "function": fn_name,
                    "kind": kind,
                    "call": "app_launch",
                    "line": fn_calls[0].line,
                    "source": str(next(u.path for u in units if fn_calls[0].function in u.functions)),
                }
            )
    app_fn = next((f for u in units for f in u.functions if f.name == "app_launch"), None)
    if app_fn is not None:
        inner = [c for c in calls if c.function == app_fn and c.name.startswith("spawn_rootfs_elf")]
        if inner:
            out.append(
                {
                    "function": "app_launch",
                    "kind": "app-rootfs-spawn",
                    "call": inner[0].name,
                    "line": inner[0].line,
                    "source": str(next(u.path for u in units if app_fn in u.functions)),
                }
            )
    return sorted(out, key=lambda item: (str(item["source"]), int(item["line"])))


def check_source_text(root: Path = ROOT, source_text: dict[Path, str] | None = None) -> dict[str, object]:
    units = load_units(root, source_text)
    calls = tuple(c for unit in units for c in all_calls(unit))
    errors: list[str] = []
    # app_launch calls are the reviewed entrypoint inventory.  A new caller is
    # rejected until it is explicitly classified and documented.
    launch_calls = [c for c in calls if c.name == "app_launch"]
    for fn in [f for u in units for f in u.functions]:
        fn_calls = [c for c in launch_calls if c.function == fn]
        if fn_calls:
            _check_entrypoint(next(u for u in units if fn in u.functions), fn, fn_calls, errors)
    _check_direct_spawns_for_units(units, calls, errors)
    # Both runtime entrypoints must use one refusal symbol/word.  This check is
    # intentionally symbolic; the host gate does not claim an EFI transcript.
    for name in EXPECTED_CALLERS:
        fn = next((f for u in units for f in u.functions if f.name == name), None)
        if fn is None:
            errors.append(f"missing frozen entrypoint function {name}")
            continue
        unit = next(u for u in units if fn in u.functions)
        body = _body(unit, fn)
        if SIG_REFUSED_SYMBOL not in body:
            errors.append(f"{unit.path}:{fn.line} {name}: missing shared sig-refused word {SIG_REFUSED_SYMBOL}")
    if errors:
        raise AdmissionGateError("\n".join(errors))
    return {
        "schema": "berry.admission-path.v1",
        "source": [str(u.path) for u in units],
        "entrypoint_inventory": _inventory(units, calls),
        "sig_refused_word": SIG_REFUSED_SYMBOL,
        "runtime_efi": "NOT_PROVEN",
        "status": "PASS",
    }


def _check_direct_spawns_for_units(
    units: tuple[SourceUnit, ...], calls: tuple[Call, ...], errors: list[str]
) -> None:
    for unit in units:
        _check_direct_spawns(unit, (c for c in calls if c.function in unit.functions), errors)


def _replace_in_function(source: str, fn_name: str, edit) -> str:
    masked = mask_rust(source)
    funcs = parse_functions(Path("<memory>"), source, masked)
    fn = next(f for f in funcs if f.name == fn_name)
    body = source[fn.body_start:fn.body_end]
    new_body = edit(body)
    return source[:fn.body_start] + new_body + source[fn.body_end:]


def _remove_policy_branch(source: str) -> str:
    masked = mask_rust(source)
    funcs = parse_functions(Path("<memory>"), source, masked)
    fn = next(f for f in funcs if f.name == "app_serve_spawn")
    body = masked[fn.body_start:fn.body_end]
    match = re.search(r"if\s+tree_probe::product_locked\s*\(\s*\)\s*&&\s*!\s*sig_ok\s*\{", body)
    if not match:
        raise AssertionError("policy branch fixture anchor missing")
    opening = source.find("{", fn.body_start + match.start(), fn.body_start + match.end())
    close = _matching(masked, opening, "{", "}")
    return source[: fn.body_start + match.start()] + source[close + 1 :]


def self_test(root: Path = ROOT) -> int:
    rel = Path("user/bins/svcmgr/src/main.rs")
    source = (root / rel).read_text(encoding="utf-8")
    baseline = check_source_text(root, {rel: source})
    if baseline["runtime_efi"] != "NOT_PROVEN":
        raise AssertionError("baseline must not claim runtime EFI evidence")

    def expect_bad(label: str, mutated: str) -> None:
        try:
            check_source_text(root, {rel: mutated})
        except AdmissionGateError:
            return
        raise AssertionError(f"mutation was accepted: {label}")

    # 1) A direct spawn inserted in APP_SPAWN is a bypass.
    expect_bad(
        "direct spawn bypass",
        _replace_in_function(
            source,
            "app_serve_spawn",
            lambda body: body.replace(
                "let (_, _, tail) = app_launch(",
                "let _bypass = spawn_rootfs_elf(H_ROOTFS, &SpawnSpec { name: b\"app/bypass\" });\n"
                "                     let (_, _, tail) = app_launch(",
                1,
            ),
        ),
    )

    # 2) Move P3 after app_launch (the call-site shape still has one-page step).
    def late_p3(body: str) -> str:
        old = "let sig_ok = p3_sig_guard("
        pos = body.find(old)
        if pos < 0:
            raise AssertionError("p3 fixture anchor missing")
        # Remove the complete call through the closing `);`.
        masked = mask_rust(body)
        op = masked.find("(", pos)
        close = _matching(masked, op, "(", ")")
        replacement = "let sig_ok = true;"
        body = body[:pos] + replacement + body[close + 1 :]
        marker = "match tail {"
        idx = body.find(marker)
        if idx < 0:
            raise AssertionError("app_launch tail fixture anchor missing")
        indent = body[body.rfind("\n", 0, idx) + 1:idx]
        return body[:idx] + indent + "let _late = p3_sig_guard(console, id, off, len, step);\n" + body[idx:]

    expect_bad("p3 after app_launch", _replace_in_function(source, "app_serve_spawn", late_p3))

    # 3) Remove the product-locked refusal branch.
    expect_bad("locked branch removed", _remove_policy_branch(source))

    # 4) A comment that says the right thing is not an AST anchor.
    def decoy(body: str) -> str:
        old = "if app_read_guards("
        pos = body.find(old)
        if pos < 0:
            raise AssertionError("guard fixture anchor missing")
        return body[:pos] + "// app_read_guards(); p3_sig_guard(); product_locked();\n" + body[pos:].replace(
            "if app_read_guards(", "if app_read_guards_removed(", 1
        )

    expect_bad("decoy comment before real anchors", _replace_in_function(source, "app_serve_spawn", decoy))

    # 5) A new caller is not silently admitted into the frozen inventory.
    expect_bad(
        "new app entrypoint without guards",
        source
        + "\nfn app_new_entrypoint() {\n"
        + "    let _ = app_launch(console, fs_a, false, false, id, off, len, step, mf, icons, views);\n"
        + "}\n",
    )
    # 6) Escape char literals (incl. '\u{...}') must be masked, not left as
    #    code; lifetimes stay code. Regression for the i+4 off-by-one.
    for lit, want in (
        ("'\\n'", "    "),
        ("'\\t'", "    "),
        ("'\\\\'", "    "),
        ("'\\''", "    "),
        ("'\\u{1F600}'", " " * len("'\\u{1F600}'")),
        ("b'\\n'", "b    "),
        ("'a'", "   "),
    ):
        got = mask_rust(lit)
        if got != want:
            raise AssertionError(f"mask_rust({lit!r}) = {got!r}, want {want!r}")
    if mask_rust("'a") != "'a":
        raise AssertionError("lifetime was masked")
    body = "{ let c = '\\u{1F600}'; }"
    if _matching(mask_rust(body), 0, "{", "}") != len(body) - 1:
        raise AssertionError("unicode escape braces broke brace matching")
    return 6


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true", help="run in-memory source mutations")
    args = parser.parse_args(argv)
    try:
        if args.self_test:
            count = self_test()
            print(f"admission-path self-test: {count} mutations/mask regressions rejected, baseline green")
        else:
            print(json.dumps(check_source_text(), ensure_ascii=False, sort_keys=True))
        return 0
    except (AdmissionGateError, AssertionError) as exc:
        print(f"admission-path gate: FAIL — {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
