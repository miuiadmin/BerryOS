#!/usr/bin/env python3
"""berry-sdk public module inventory gate (source-driven, comment-aware, no sync)."""
from __future__ import annotations

import argparse
import ast
import copy
import posixpath
import re
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEDGER = ROOT / "tools/sdk_modules.toml"
SRC = "user/berry-sdk/src"
SPEC = "user/berry-sdk/README.md"

FIELDS = ("public_path", "kind", "source", "cfg", "wiring")


class ModuleError(Exception):
    pass


@dataclass(frozen=True)
class ModuleDecl:
    key: str
    label: str
    start: int
    name: str
    visibility: str
    form: str
    body_start: int | None
    body_end: int | None
    own_cfg: str
    path: str | None


@dataclass(frozen=True)
class MacroDecl:
    key: str
    label: str
    start: int
    name: str
    cfg: str


def source_files() -> dict[str, str]:
    # Keys are paths relative to src without .rs (e.g. gui/session). Never
    # open a path derived from an attribute; resolve only inside this map.
    root = ROOT / SRC
    return {
        path.relative_to(root).as_posix().removesuffix(".rs"): path.read_text(encoding="utf-8")
        for path in root.rglob("*.rs") if not path.is_symlink() and path.is_file()
    }


def _blank_spans(text: str, spans: list[tuple[int, int]]) -> str:
    out = list(text)
    for start, end in spans:
        for index in range(start, end):
            if out[index] not in "\r\n":
                out[index] = " "
    return "".join(out)


def _raw_string_open(text: str, start: int) -> tuple[int, int] | None:
    """Return (quote index, hash count) for a Rust raw string at *start*."""
    n = len(text)
    index = start
    if index < n and text[index] == "b":
        index += 1
        if index >= n or text[index] != "r":
            return None
    elif index >= n or text[index] != "r":
        return None
    index += 1
    hashes = 0
    while index < n and text[index] == "#":
        hashes += 1
        index += 1
    if index >= n or text[index] != '"':
        return None
    return index, hashes


def _raw_string_end(text: str, start: int, quote: int, hashes: int) -> int:
    close = '"' + ("#" * hashes)
    end = text.find(close, quote + 1)
    return len(text) if end < 0 else end + len(close)


def _char_literal_end(text: str, start: int) -> int | None:
    index = start + 1
    if index >= len(text) or text[index] in "\r\n":
        return None
    if text[index] == "\\":
        index += 1
        # Rust escapes are short; stop at the first closing quote on this line.
        while index < len(text) and text[index] not in "\r\n":
            if text[index] == "'":
                return index + 1
            index += 1
        return None
    if index + 1 < len(text) and text[index + 1] == "'":
        return index + 2
    return None


def _quoted_end(text: str, start: int, quote: str, *, allow_newline: bool) -> int | None:
    escaped = False
    index = start + 1
    while index < len(text):
        char = text[index]
        if char == "\n" and not allow_newline:
            return None
        if escaped:
            escaped = False
        elif char == "\\":
            escaped = True
        elif char == quote:
            return index + 1
        index += 1
    return None


def strip_comments(text: str) -> str:
    """Replace Rust comments with spaces while preserving strings and line count."""
    out = list(text)
    n = len(text)
    index = 0
    while index < n:
        raw = _raw_string_open(text, index)
        if raw is not None:
            quote, hashes = raw
            index = _raw_string_end(text, index, quote, hashes)
            continue
        if text[index] == '"':
            end = _quoted_end(text, index, '"', allow_newline=True)
            index = n if end is None else end
            continue
        if text[index] == "'":
            # A lifetime (for example 'a) has no closing quote; leave it alone.
            end = _char_literal_end(text, index)
            index = index + 1 if end is None else end
            continue
        if text.startswith("//", index):
            end = text.find("\n", index)
            end = n if end < 0 else end
            for pos in range(index, end):
                if out[pos] not in "\r\n":
                    out[pos] = " "
            index = end
            continue
        if text.startswith("/*", index):
            start = index
            index += 2
            depth = 1
            while index < n and depth:
                if text.startswith("/*", index):
                    depth += 1
                    index += 2
                elif text.startswith("*/", index):
                    depth -= 1
                    index += 2
                else:
                    index += 1
            for pos in range(start, index):
                if out[pos] not in "\r\n":
                    out[pos] = " "
            continue
        index += 1
    return "".join(out)


def mask_literals(text: str) -> str:
    """Mask string/char literals after comments have been stripped."""
    spans: list[tuple[int, int]] = []
    index = 0
    n = len(text)
    while index < n:
        raw = _raw_string_open(text, index)
        if raw is not None:
            quote, hashes = raw
            end = _raw_string_end(text, index, quote, hashes)
            spans.append((index, end))
            index = end
            continue
        char = text[index]
        if char == '"':
            end = _quoted_end(text, index, '"', allow_newline=True)
            if end is not None:
                spans.append((index, end))
                index = end
                continue
        elif char == "'":
            end = _char_literal_end(text, index)
            # Keep lifetimes intact; char literals are short and have a close quote.
            if end is not None:
                spans.append((index, end))
                index = end
                continue
        index += 1
    return _blank_spans(text, spans)


def _brace_pairs(code: str) -> dict[int, int]:
    pairs: dict[int, int] = {}
    stack: list[int] = []
    for index, char in enumerate(code):
        if char == "{":
            stack.append(index)
        elif char == "}":
            if not stack:
                raise ModuleError("unbalanced Rust braces")
            start = stack.pop()
            pairs[start] = index
    if stack:
        raise ModuleError("unbalanced Rust braces")
    return pairs


def _attribute_spans(code: str, position: int) -> list[tuple[int, int]]:
    """Find outer attributes immediately preceding a declaration/macro."""
    spans: list[tuple[int, int]] = []
    end = position
    while True:
        cursor = end
        while cursor > 0 and code[cursor - 1].isspace():
            cursor -= 1
        if cursor == 0 or code[cursor - 1] != "]":
            break
        attr_end = cursor
        depth = 0
        cursor -= 1
        while cursor >= 0:
            if code[cursor] == "]":
                depth += 1
            elif code[cursor] == "[":
                depth -= 1
                if depth == 0:
                    break
            cursor -= 1
        while cursor > 0 and code[cursor - 1].isspace():
            cursor -= 1
        if cursor < 1 or code[cursor - 1] != "#":
            break
        start = cursor - 1
        spans.append((start, attr_end))
        end = start
    spans.reverse()
    return spans


def _attribute_parts(raw: str) -> tuple[str, str | None] | None:
    match = re.fullmatch(r"#\s*\[\s*([A-Za-z_]\w*)\s*(.*?)\s*\]", raw, re.S)
    if not match:
        return None
    body = match.group(2).strip()
    if body.startswith("(") and body.endswith(")"):
        body = body[1:-1].strip()
    return match.group(1), body or None


def _attrs(source: str, code: str, position: int) -> list[tuple[str, str | None]]:
    out: list[tuple[str, str | None]] = []
    for start, end in _attribute_spans(code, position):
        parsed = _attribute_parts(source[start:end])
        if parsed is not None:
            if parsed[0] == "cfg_attr":
                raise ModuleError("cfg_attr on a module or macro requires explicit inventory support")
            out.append(parsed)
    return out


def _normalise_expr(value: str) -> str:
    return re.sub(r"\s+", " ", value.strip())


def _cfg_from_attrs(attrs: list[tuple[str, str | None]]) -> str:
    expressions = [
        _normalise_expr(body)
        for name, body in attrs
        if name == "cfg" and body is not None
    ]
    if not expressions:
        return "always"
    if len(expressions) == 1:
        return expressions[0]
    return f"all({', '.join(expressions)})"


def _combine_cfg(parent: str, child: str) -> str:
    if parent == "always":
        return child
    if child == "always":
        return parent
    return f"all({parent}, {child})"


def _path_from_attrs(attrs: list[tuple[str, str | None]]) -> str | None:
    for name, body in attrs:
        if name != "path" or body is None:
            continue
        match = re.fullmatch(r"=\s*\"((?:\\.|[^\"\\])*)\"", body, re.S)
        if match is None:
            raise ModuleError("#[path] must contain a string literal")
        try:
            return str(ast.literal_eval('"' + match.group(1) + '"'))
        except (SyntaxError, ValueError) as exc:
            raise ModuleError("invalid #[path] string") from exc
    return None


def _parse_modules(key: str, source: str) -> list[ModuleDecl]:
    stripped = strip_comments(source)
    code = mask_literals(stripped)
    pairs = _brace_pairs(code)
    pattern = re.compile(
        r"(?<![\w$])(?:(?P<vis>pub(?:\s*\([^)]*\))?)\s+)?"
        r"mod\s+(?:r#)?(?P<name>[^\W\d]\w*)\s*(?P<tail>;|\{)"
    )
    out: list[ModuleDecl] = []
    label = f"{SRC}/{key}.rs"
    for match in pattern.finditer(code):
        attrs = _attrs(stripped, code, match.start())
        if match.group("tail") == "{":
            body_start = match.end() - 1
            body_end = pairs.get(body_start)
            if body_end is None:
                raise ModuleError(f"inline module body missing: {match.group('name')}")
            form = "inline"
        else:
            body_start = body_end = None
            form = "external"
        out.append(ModuleDecl(
            key=key,
            label=label,
            start=match.start(),
            name=match.group("name"),
            visibility=match.group("vis") or "private",
            form=form,
            body_start=body_start,
            body_end=body_end,
            own_cfg=_cfg_from_attrs(attrs),
            path=_path_from_attrs(attrs),
        ))
    return out


def _resolve_external(module: ModuleDecl, directory: str, path_base: str,
                      files: dict[str, str]) -> str:
    if module.path is not None:
        # An explicit path outside inline modules is relative to the file,
        # not to the directory used by `mod name;` in name.rs.
        if not module.path.endswith(".rs") or posixpath.isabs(module.path):
            raise ModuleError(f"unsupported module path: {module.path!r}")
        key = posixpath.normpath(posixpath.join(path_base, module.path)).removesuffix(".rs")
        if key.startswith("../") or key not in files:
            raise ModuleError(f"external source missing or outside SDK: {module.path!r}")
        return key
    stem = posixpath.join(directory, module.name)
    candidates = [key for key in (stem, stem + "/mod") if key in files]
    if len(candidates) != 1:
        raise ModuleError(f"missing or ambiguous external module: {stem}")
    return candidates[0]


def _inline_wiring(source: str, module: ModuleDecl) -> str:
    assert module.body_start is not None and module.body_end is not None
    stripped = strip_comments(source)
    code = mask_literals(stripped)
    body = code[module.body_start + 1:module.body_end]
    uses = [
        _normalise_expr(match.group(1))
        for match in re.finditer(r"\bpub\s+use\s+([^;]+);", body)
    ]
    if not uses:
        raise ModuleError(f"inline module pub use missing: {module.name}")
    return "inline:" + ";".join(uses)


def _line_at(source: str, position: int) -> int:
    return source.count("\n", 0, position) + 1


def _inventory(files: dict[str, str]) -> tuple[list[dict[str, str]], list[dict[str, str]]]:
    """Walk declarations once. Visibility gates module rows, not macro exports."""
    modules: list[dict[str, str]] = []
    macros: list[dict[str, str]] = []
    seen: set[str] = set()

    def visit(key: str, prefix: str, public: bool, cfg: str, directory: str) -> None:
        if key in seen:
            raise ModuleError(f"cyclic or repeated SDK source: {key}.rs")
        seen.add(key)
        source = files[key]
        items = [*_parse_modules(key, source), *_parse_macros(key, source)]
        # A scope lasts until the closing brace of its inline module. The
        # file's own scope resolves #[path] relative to its containing folder.
        scopes = [(len(source), prefix, public, cfg, directory, posixpath.dirname(key))]
        for item in sorted(items, key=lambda decl: decl.start):
            while item.start > scopes[-1][0]:
                scopes.pop()
            _, parent, visible, inherited, folder, path_base = scopes[-1]
            location = f"{item.label}:{_line_at(source, item.start)}"
            if isinstance(item, MacroDecl):
                macros.append({"public_path": f"berry_sdk::{item.name}!", "kind": "macro",
                               "source": location, "cfg": _combine_cfg(inherited, item.cfg),
                               "wiring": "macro_export"})
                continue

            path = f"{parent}::{item.name}"
            visible = visible and item.visibility == "pub"
            effective = _combine_cfg(inherited, item.own_cfg)
            if item.form == "inline":
                if item.path is not None:
                    raise ModuleError(f"unsupported #[path] on inline module: {path}")
                assert item.body_end is not None
                subdir = posixpath.join(folder, item.name)
                scopes.append((item.body_end, path, visible, effective, subdir, subdir))
                if not visible:
                    continue
                wiring = _inline_wiring(source, item)
            else:
                target = _resolve_external(item, folder, path_base, files)
                wiring = f"external:{SRC}/{target}.rs"
                if parent != "berry_sdk":
                    wiring += ";parent=" + parent.rsplit("::", 1)[-1]
            if visible:
                modules.append({"public_path": path, "kind": "module", "source": location,
                                "cfg": effective, "wiring": wiring})
            if item.form == "external":
                # A non-mod-rs file owns the directory named after itself.
                subdir = posixpath.dirname(target) if target.endswith("/mod") else target
                visit(target, path, visible, effective, subdir)

    if "lib" not in files:
        raise ModuleError("SDK crate root missing")
    visit("lib", "berry_sdk", True, "always", "")
    return modules, macros


def source_inventory(files: dict[str, str]) -> list[dict[str, str]]:
    return _inventory(files)[0]


def _parse_macros(key: str, source: str) -> list[MacroDecl]:
    stripped = strip_comments(source)
    code = mask_literals(stripped)
    pattern = re.compile(r"\bmacro_rules\s*!\s*(?:r#)?([^\W\d]\w*)")
    out: list[MacroDecl] = []
    for match in pattern.finditer(code):
        attrs = _attrs(stripped, code, match.start())
        if not any(name == "macro_export" for name, _ in attrs):
            continue
        out.append(MacroDecl(
            key=key,
            label=f"{SRC}/{key}.rs",
            start=match.start(1),
            name=match.group(1),
            cfg=_cfg_from_attrs(attrs),
        ))
    return out


def macro_inventory(files: dict[str, str]) -> list[dict[str, str]]:
    return _inventory(files)[1]


def load_ledger(path: Path = LEDGER) -> dict:
    return tomllib.loads(path.read_text(encoding="utf-8"))


def _project_rows(rows: object, label: str) -> list[dict[str, str]]:
    if not isinstance(rows, list):
        raise ModuleError(f"{label} array required")
    out: list[dict[str, str]] = []
    for row in rows:
        if not isinstance(row, dict):
            raise ModuleError(f"{label} rows must be tables")
        out.append({field: row.get(field, "") for field in FIELDS})
    return out


def _check_external_targets(rows: list[dict[str, str]]) -> None:
    for row in rows:
        wiring = row["wiring"]
        if not wiring.startswith("external:"):
            continue
        target = wiring.removeprefix("external:").split(";", 1)[0]
        path = ROOT / target
        if not path.is_file():
            raise ModuleError(f"external source missing: {target}")


def check(data: dict, files: dict[str, str] | None = None) -> dict:
    files = source_files() if files is None else files
    meta = data.get("meta")
    if not isinstance(meta, dict) or meta.get("format") != 1 or meta.get("owner") != "berry-sdk":
        raise ModuleError("meta format/owner invalid")
    if meta.get("spec") != SPEC:
        raise ModuleError("meta spec drift")
    if not (ROOT / SPEC).is_file():
        raise ModuleError(f"spec missing: {SPEC}")

    got = _project_rows(data.get("module"), "module")
    got_macros = _project_rows(data.get("macro"), "macro")
    expected, expected_macros = _inventory(files)
    exp = [{field: row[field] for field in FIELDS} for row in expected]
    exp_macros = [{field: row[field] for field in FIELDS} for row in expected_macros]
    if len({row["public_path"] for row in got}) != len(got):
        raise ModuleError("duplicate module path")
    if len({row["public_path"] for row in got_macros}) != len(got_macros):
        raise ModuleError("duplicate macro path")
    if got != exp:
        raise ModuleError(f"module inventory drift: expected={exp!r} actual={got!r}")
    if got_macros != exp_macros:
        raise ModuleError(f"macro inventory drift: expected={exp_macros!r} actual={got_macros!r}")
    _check_external_targets(expected)
    return {
        "schema": "berry.sdk-modules.v1",
        "modules": len(got),
        "macros": len(got_macros),
        "scope": "source-public-modules",
        "cfg": "source-attributes",
        "ledger_write": "disabled",
    }


def self_test() -> None:
    base = load_ledger()
    files = source_files()
    mutations: list[tuple[str, object]] = []
    # Keep the original ledger mutations: each one must remain a red path.
    mutations.append(("missing-storage", lambda d, f: d["module"].pop(5)))
    mutations.append(("rogue-module", lambda d, f: d["module"].append({
        "public_path": "berry_sdk::rogue", "kind": "module",
        "source": "user/berry-sdk/src/rogue.rs:1", "cfg": "always",
        "wiring": "external:user/berry-sdk/src/rogue.rs",
    })))
    mutations.append(("nested-rooted", lambda d, f: d["module"][2].update(public_path="berry_sdk::session")))
    mutations.append(("private-gui", lambda d, f: f.__setitem__("lib", f["lib"].replace("pub mod gui;", "mod gui;", 1))))
    mutations.append(("cfg-drift", lambda d, f: d["module"][1].update(cfg='target_env = "musl"')))
    mutations.append(("duplicate-app", lambda d, f: d["module"].append(copy.deepcopy(d["module"][0]))))
    mutations.append(("source-missing", lambda d, f: f.__setitem__("lib", f["lib"].replace("pub mod storage;", "pub mod storage_missing;", 1))))
    mutations.append(("wiring-drift", lambda d, f: d["module"][0].update(wiring="inline:wrong")))
    mutations.append(("macro-removed", lambda d, f: f.__setitem__("app", re.sub(r"#\[macro_export\]", "", f["app"], count=1))))
    mutations.append(("macro-renamed", lambda d, f: f.__setitem__("app", f["app"].replace("macro_rules! app_entry", "macro_rules! app_other", 1))))
    mutations.append(("macro-extra", lambda d, f: d["macro"].append({
        "public_path": "berry_sdk::other!", "kind": "macro",
        "source": "user/berry-sdk/src/app.rs:1", "cfg": "always", "wiring": "macro_export",
    })))
    mutations.append(("wrong-kind", lambda d, f: d["module"][0].update(kind="macro")))
    mutations.append(("source-line-drift", lambda d, f: d["module"][0].update(source="user/berry-sdk/src/lib.rs:99")))
    mutations.append(("ledger-no-spec", lambda d, f: d["meta"].update(spec="wrong.md")))

    # Source mutations specifically exercise comment/string masking and wiring discovery.
    mutations.append(("source-rogue-module", lambda d, f: f.__setitem__("lib", f["lib"] + "\npub mod rogue;\n")))
    mutations.append(("nested-source-rogue", lambda d, f: f.__setitem__(
        "gui/session", f["gui/session"] + "\npub mod rogue;\n")))
    exported = "#[macro_export]\nmacro_rules! hidden_entry { () => {}; }\n"
    for declaration in ("mod hidden;", "pub(crate) mod hidden;", "mod r#hidden;", "mod hidden_alias;"):
        attr = '#[path = "hidden.rs"] ' if "alias" in declaration else ""
        mutations.append(("private-export:" + declaration, lambda d, f, decl=attr + declaration:
                          f.update(lib=f["lib"] + "\n" + decl, hidden=exported)))
    mutations.append(("private-missing", lambda d, f: f.update(lib=f["lib"] + "\nmod absent;")))
    mutations.append(("private-ambiguous", lambda d, f: f.update({
        "lib": f["lib"] + "\nmod hidden;", "hidden": "", "hidden/mod": "",
    })))
    mutations.append(("private-cycle", lambda d, f: f.update(
        lib=f["lib"] + '\n#[path = "lib.rs"] mod back;')))
    mutations.append(("conditional-export", lambda d, f: f.update(
        app=f["app"] + '\n#[cfg_attr(test, macro_export)] macro_rules! maybe { () => {}; }')))
    # Mere presence of a private or unreferenced file is not a violation.
    # Pin the positive case so rejecting all private modules cannot pass.
    fixture = dict(files, unused=exported, hidden='// mod fake;\nconst S: &str = "mod ghost;";')
    fixture["lib"] += '\n#[cfg(feature = "ui")] mod hidden;\n'
    check(base, fixture)
    fixture["hidden"] += '\n#[cfg(target_env = "musl")] pub(crate) mod branch { pub mod leaf; }'
    fixture["hidden/branch/leaf/mod"] = '#[cfg(test)]\n' + exported
    registered = copy.deepcopy(base)
    registered["macro"].append({
        "public_path": "berry_sdk::hidden_entry!", "kind": "macro",
        "source": f"{SRC}/hidden/branch/leaf/mod.rs:3",
        "cfg": 'all(all(feature = "ui", target_env = "musl"), test)', "wiring": "macro_export",
    })
    check(registered, fixture)
    mutations.append(("nested-private-export", lambda d, f: f.update(fixture)))
    mutations.append(("source-cfg-drift", lambda d, f: f.__setitem__(
        "lib", f["lib"].replace('#[cfg(feature = "ui")]\npub mod gui;', '#[cfg(feature = "other")]\npub mod gui;', 1))))
    mutations.append(("commented-declaration", lambda d, f: (
        f.__setitem__("lib", f["lib"] + "\n// pub mod ghost;\n/* pub mod phantom; */\n"),
        d["module"].append({
            "public_path": "berry_sdk::ghost", "kind": "module",
            "source": "user/berry-sdk/src/lib.rs:49", "cfg": "always",
            "wiring": "external:user/berry-sdk/src/ghost.rs",
        }),
    )))
    mutations.append(("string-pseudo-declaration", lambda d, f: (
        f.__setitem__("lib", f["lib"] + '\nconst _PSEUDO: &str = "pub mod ghost;";\n'),
        d["module"].append({
            "public_path": "berry_sdk::ghost", "kind": "module",
            "source": "user/berry-sdk/src/lib.rs:49", "cfg": "always",
            "wiring": "external:user/berry-sdk/src/ghost.rs",
        }),
    )))
    mutations.append(("external-path-change", lambda d, f: f.__setitem__(
        "lib", f["lib"].replace("pub mod storage;", '#[path = "alt_storage.rs"]\npub mod storage;', 1))))
    mutations.append(("external-path-missing", lambda d, f: (
        f.__setitem__("lib", f["lib"].replace("pub mod storage;", '#[path = "missing_storage.rs"]\npub mod storage;', 1)),
        d["module"][5].update(source="user/berry-sdk/src/lib.rs:19", wiring="external:user/berry-sdk/src/missing_storage.rs"),
    )))
    mutations.append(("inline-wiring-body-change", lambda d, f: f.__setitem__(
        "lib", f["lib"].replace("pub use berry_libc::lifecycle::*;", "pub use berry_libc::other::*;", 1))))
    mutations.append(("nested-session-move", lambda d, f: f.__setitem__(
        "gui", f["gui"].replace("pub mod session;", "pub mod session_moved;", 1))))
    mutations.append(("nested-session-remove", lambda d, f: f.__setitem__(
        "gui", f["gui"].replace("\n#[cfg(target_env = \"musl\")]\npub mod session;", "", 1))))
    mutations.append(("macro-fake", lambda d, f: f.__setitem__(
        "app", f["app"] + "\n#[macro_export]\nmacro_rules! fake { () => {}; }\n")))
    mutations.append(("commented-macro", lambda d, f: (
        f.__setitem__("app", f["app"] + "\n// #[macro_export] macro_rules! fake { () => {}; }\n"),
        d["macro"].append({
            "public_path": "berry_sdk::fake!", "kind": "macro",
            "source": "user/berry-sdk/src/app.rs:143", "cfg": "always", "wiring": "macro_export",
        }),
    )))
    mutations.append(("inline-body-removed", lambda d, f: f.__setitem__(
        "lib", f["lib"].replace("pub use berry_ui::sdk::*;", "", 1))))
    mutations.append(("spec-file-drift", lambda d, f: d["meta"].update(spec="user/berry-sdk/MISSING.md")))

    failures = 0
    for name, mutate in mutations:
        data, fixture_files = copy.deepcopy(base), dict(files)
        mutate(data, fixture_files)
        try:
            check(data, fixture_files)
        except ModuleError:
            failures += 1
        else:
            raise SystemExit(f"mutation {name} was not rejected")
    check(base, files)
    if failures < 20:
        raise SystemExit(f"self-test mutation floor not met: {failures}")
    print(f"sdk modules self-test: {failures} mutations rejected; baseline clean")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args()
    if not (args.check or args.selftest) or (args.check and args.selftest):
        parser.error("choose exactly one of --check/--selftest")
    if args.selftest:
        self_test()
    else:
        print(check(load_ledger()))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (ModuleError, OSError, tomllib.TOMLDecodeError) as exc:
        print(f"sdk modules: FAIL: {exc}", file=sys.stderr)
        raise SystemExit(1)
