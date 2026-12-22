#!/usr/bin/env python3
"""berry-sdk public module inventory gate (source-only, no sync)."""
from __future__ import annotations

import argparse
import copy
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEDGER = ROOT / "tools/sdk_modules.toml"
LIB = ROOT / "user/berry-sdk/src/lib.rs"
GUI = ROOT / "user/berry-sdk/src/gui.rs"
APP = ROOT / "user/berry-sdk/src/app.rs"
SPEC = "user/berry-sdk/README.md"

class ModuleError(Exception):
    pass


def source_files() -> dict[str, str]:
    return {
        "lib": LIB.read_text(encoding="utf-8"),
        "gui": GUI.read_text(encoding="utf-8"),
        "app": APP.read_text(encoding="utf-8"),
    }


def line_for(text: str, needle: str) -> int:
    try:
        pos = text.index(needle)
    except ValueError as exc:
        raise ModuleError(f"source declaration missing: {needle}") from exc
    return text[:pos].count("\n") + 1


def cfg_for(text: str, needle: str) -> str:
    """Return the cfg attribute directly governing a declaration, or always."""
    lines = text.splitlines()
    for index, line in enumerate(lines):
        if needle not in line:
            continue
        for previous in reversed(lines[:index]):
            s = previous.strip()
            if not s or s.startswith("//"):
                continue
            if s.startswith("#[cfg(") and s.endswith(")]"):
                return s[6:-2]
            if s.startswith("#["):
                continue
            break
        return "always"
    raise ModuleError(f"source declaration missing: {needle}")


def combine_cfg(*conditions: str) -> str:
    active = [condition for condition in conditions if condition != "always"]
    if not active:
        return "always"
    if len(active) == 1:
        return active[0]
    return f"all({', '.join(active)})"


def wiring_path(wiring: str) -> str | None:
    if not wiring.startswith("external:"):
        return None
    return wiring.removeprefix("external:").split(";", 1)[0]


def source_inventory(files: dict[str, str]) -> list[dict[str, str]]:
    lib = files["lib"]
    out: list[dict[str, str]] = []
    roots = [
        ("app", "external:user/berry-sdk/src/app.rs"),
        ("gui", "external:user/berry-sdk/src/gui.rs"),
        ("metrics", "external:user/berry-sdk/src/metrics.rs"),
        ("window_migration", "external:user/berry-sdk/src/window_migration.rs"),
        ("storage", "external:user/berry-sdk/src/storage.rs"),
        ("window", "external:user/berry-sdk/src/window.rs"),
    ]
    root_cfg: dict[str, str] = {}
    for name, wiring in roots:
        needle = f"pub mod {name};"
        line = line_for(lib, needle)
        cfg = cfg_for(lib, needle)
        root_cfg[name] = cfg
        out.append({"public_path": f"berry_sdk::{name}", "kind": "module",
                    "source": f"user/berry-sdk/src/lib.rs:{line}", "cfg": cfg,
                    "wiring": wiring})
    lifecycle_needle = "pub mod lifecycle {"
    lifecycle_line = line_for(lib, lifecycle_needle)
    out.append({"public_path":"berry_sdk::lifecycle", "kind":"module",
                "source":f"user/berry-sdk/src/lib.rs:{lifecycle_line}",
                "cfg":cfg_for(lib, lifecycle_needle),
                "wiring":"inline:berry_libc::lifecycle::*"})
    ui_needle = "pub mod ui {"
    ui_line = line_for(lib, ui_needle)
    out.append({"public_path":"berry_sdk::ui", "kind":"module",
                "source":f"user/berry-sdk/src/lib.rs:{ui_line}",
                "cfg":cfg_for(lib, ui_needle), "wiring":"inline:berry_ui::sdk::*"})
    gui = files["gui"]
    session_needle = "pub mod session;"
    session_line = line_for(gui, session_needle)
    out.insert(2, {"public_path":"berry_sdk::gui::session", "kind":"module",
                   "source":f"user/berry-sdk/src/gui.rs:{session_line}",
                   "cfg":combine_cfg(root_cfg["gui"], cfg_for(gui, session_needle)),
                   "wiring":"external:user/berry-sdk/src/gui/session.rs;parent=gui"})
    return out


def macro_inventory(files: dict[str, str]) -> list[dict[str, str]]:
    app = files["app"]
    m = re.search(r"#\[macro_export\]\s*\n\s*macro_rules!\s+(\w+)", app)
    if not m:
        raise ModuleError("app_entry macro missing")
    line = app[:m.start(1)].count("\n") + 1
    return [{"public_path":f"berry_sdk::{m.group(1)}!", "kind":"macro",
             "source":f"user/berry-sdk/src/app.rs:{line}", "cfg":"always",
             "wiring":"macro_export"}]


def load_ledger(path: Path = LEDGER) -> dict:
    return tomllib.loads(path.read_text(encoding="utf-8"))


def check(data: dict, files: dict[str, str] | None = None) -> dict:
    files = source_files() if files is None else files
    meta = data.get("meta")
    if not isinstance(meta, dict) or meta.get("format") != 1 or meta.get("owner") != "berry-sdk":
        raise ModuleError("meta format/owner invalid")
    if meta.get("spec") != SPEC:
        raise ModuleError("meta spec drift")
    modules = data.get("module")
    macros = data.get("macro")
    if not isinstance(modules, list) or not isinstance(macros, list):
        raise ModuleError("module/macro arrays required")
    expected = source_inventory(files)
    expected_macros = macro_inventory(files)
    got = [{k: row.get(k, "") for k in ("public_path","kind","source","cfg","wiring")} for row in modules]
    got_macros = [{k: row.get(k, "") for k in ("public_path","kind","source","cfg","wiring")} for row in macros]
    exp = [{k: row[k] for k in ("public_path","kind","source","cfg","wiring")} for row in expected]
    exp_macros = [{k: row[k] for k in ("public_path","kind","source","cfg","wiring")} for row in expected_macros]
    if len({r["public_path"] for r in got}) != len(got):
        raise ModuleError("duplicate module path")
    if got != exp:
        raise ModuleError(f"module inventory drift: expected={exp!r} actual={got!r}")
    if got_macros != exp_macros:
        raise ModuleError(f"macro inventory drift: expected={exp_macros!r} actual={got_macros!r}")
    for row in expected:
        if row["source"].startswith("user/berry-sdk/src/"):
            p = ROOT / row["source"].split(":",1)[0]
            if not p.is_file():
                raise ModuleError(f"source missing: {p}")
        target = wiring_path(row["wiring"])
        if target is not None and not (ROOT / target).is_file():
            raise ModuleError(f"wiring target missing: {ROOT / target}")
    return {"schema":"berry.sdk-modules.v1", "modules":len(got), "macros":len(got_macros),
            "scope":"source-public-modules", "cfg":"textual-gates", "ledger_write":"disabled"}


def self_test() -> None:
    base = load_ledger()
    files = source_files()
    mutations: list[tuple[str, object]] = []
    mutations.append(("missing-storage", lambda d,f: d["module"].pop(5)))
    mutations.append(("rogue-module", lambda d,f: d["module"].append({"public_path":"berry_sdk::rogue","kind":"module","source":"user/berry-sdk/src/rogue.rs:1","cfg":"always","wiring":"external:user/berry-sdk/src/rogue.rs"})))
    mutations.append(("nested-rooted", lambda d,f: d["module"][2].update(public_path="berry_sdk::session")))
    mutations.append(("private-gui", lambda d,f: f.__setitem__("lib", f["lib"].replace('pub mod gui;', 'mod gui;', 1))))
    mutations.append(("cfg-drift", lambda d,f: d["module"][1].update(cfg="target_env = \"musl\"")))
    mutations.append(("source-cfg-drift", lambda d,f: f.__setitem__("lib", f["lib"].replace('#[cfg(feature = "ui")]\npub mod gui;', '#[cfg(feature = "other")]\npub mod gui;', 1))))
    mutations.append(("nested-source-cfg-drift", lambda d,f: f.__setitem__("gui", f["gui"].replace('#[cfg(target_env = "musl")]\npub mod session;', '#[cfg(target_env = "gnu")]\npub mod session;', 1))))
    mutations.append(("duplicate-app", lambda d,f: d["module"].append(copy.deepcopy(d["module"][0]))))
    mutations.append(("source-missing", lambda d,f: f.__setitem__("lib", f["lib"].replace('pub mod storage;', 'pub mod storage_missing;', 1))))
    mutations.append(("wiring-drift", lambda d,f: d["module"][0].update(wiring="inline:wrong")))
    mutations.append(("macro-removed", lambda d,f: f.__setitem__("app", re.sub(r"#\[macro_export\]", "", f["app"], count=1))))
    mutations.append(("macro-renamed", lambda d,f: f.__setitem__("app", f["app"].replace("macro_rules! app_entry", "macro_rules! app_other", 1))))
    mutations.append(("macro-extra", lambda d,f: d["macro"].append({"public_path":"berry_sdk::other!","kind":"macro","source":"user/berry-sdk/src/app.rs:1","cfg":"always","wiring":"macro_export"})))
    mutations.append(("wrong-kind", lambda d,f: d["module"][0].update(kind="macro")))
    mutations.append(("source-line-drift", lambda d,f: d["module"][0].update(source="user/berry-sdk/src/lib.rs:99")))
    mutations.append(("ledger-no-spec", lambda d,f: d["meta"].update(spec="wrong.md")))
    failures = 0
    for name, mutate in mutations:
        d, f = copy.deepcopy(base), dict(files)
        mutate(d, f)
        try:
            check(d, f)
        except ModuleError:
            failures += 1
        else:
            raise SystemExit(f"mutation {name} was not rejected")
    check(base, files)
    print(f"sdk modules self-test: {failures} mutations rejected; baseline clean")


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--check", action="store_true")
    p.add_argument("--selftest", action="store_true")
    args = p.parse_args()
    if not (args.check or args.selftest) or (args.check and args.selftest):
        p.error("choose exactly one of --check/--selftest")
    if args.selftest:
        self_test()
    else:
        print(check(load_ledger()))
    return 0

if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (ModuleError, OSError, tomllib.TOMLDecodeError) as e:
        print(f"sdk modules: FAIL: {e}", file=sys.stderr)
        raise SystemExit(1)
