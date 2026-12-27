#!/usr/bin/env python3
"""Host-side wiring ledger for manifest capabilities.

This is deliberately a source contract, not a guest boot test.  It inventories
the app manifests that the current rootfs catalog actually ships, then follows
each declaration to the one supervisor/launcher grant path and its consumer.
The self-test mutates only in-memory copies of those texts; the checkout is
never rewritten.

Receipt schema: ``berry.capability-grants.v1``.
``runtime_guest`` and ``hardware`` are kept as separate ``NOT_PROVEN`` facts;
static wiring must not be presented as runtime authorization evidence.
"""
from __future__ import annotations

import argparse
import json
import re
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path
from typing import Iterable


ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "tools"
USER = ROOT / "user"
ROOTFS_MANIFEST = TOOLS / "rootfs-manifest.toml"
MKAPP = TOOLS / "mkapp.py"
MANIFEST_RS = USER / "berry-manifest/src/lib.rs"
SVCMGR_RS = USER / "bins/svcmgr/src/main.rs"
PRELOADS_RS = USER / "bins/svcmgr/src/preloads.rs"
EXEC_RS = USER / "berry-exec/src/lib.rs"
ABI_TOML = TOOLS / "abi.toml"

CAPABILITY_KEYS = {"console", "fs", "net"}
FS_SCOPES = {"rootfs", "$appdata"}
NET_SCOPES = {"client"}
PRIVATE_APP_IDS = {"CONTACTS", "MMS"}


class ContractError(AssertionError):
    """A fail-closed wiring or inventory violation."""


@dataclass(frozen=True)
class ManifestRecord:
    path: Path
    app_id: str
    entry: str
    console: bool
    fs: str | None
    net: str | None
    ui: bool


def _fail(message: str) -> None:
    raise ContractError(message)


def _read(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8")
    except OSError as exc:  # pragma: no cover - exercised by caller failures
        _fail(f"read failed: {path}: {exc}")


def _source_texts(overrides: dict[str, str] | None = None) -> dict[str, str]:
    """Read the four source anchors; overlays are used only by self-test."""
    paths = {
        "mkapp": MKAPP,
        "manifest": MANIFEST_RS,
        "svcmgr": SVCMGR_RS,
        "preloads": PRELOADS_RS,
        "exec": EXEC_RS,
    }
    out = {key: _read(path) for key, path in paths.items()}
    if overrides:
        for key, value in overrides.items():
            if key not in out:
                _fail(f"unknown source overlay {key}")
            out[key] = value
    return out


def _blank_comments_strings(text: str) -> str:
    """Blank Rust/Python comments and quoted strings while preserving offsets."""
    out = list(text)
    i = 0
    state = "code"
    while i < len(text):
        c = text[i]
        nxt = text[i + 1] if i + 1 < len(text) else ""
        if state == "code":
            if c == "/" and nxt == "/":
                out[i] = out[i + 1] = " "
                i += 2
                state = "line"
                continue
            if c == "/" and nxt == "*":
                out[i] = out[i + 1] = " "
                i += 2
                state = "block"
                continue
            if c == '"':
                out[i] = " "
                i += 1
                state = "string"
                continue
            i += 1
            continue
        if state == "line":
            if c == "\n":
                state = "code"
            else:
                out[i] = " "
            i += 1
            continue
        if state == "block":
            if c == "*" and nxt == "/":
                out[i] = out[i + 1] = " "
                i += 2
                state = "code"
            else:
                if c != "\n":
                    out[i] = " "
                i += 1
            continue
        # Quoted strings can contain braces and comment-looking bytes.
        if c == "\\" and i + 1 < len(text):
            out[i] = " "
            if text[i + 1] != "\n":
                out[i + 1] = " "
            i += 2
            continue
        if c == '"':
            out[i] = " "
            i += 1
            state = "code"
            continue
        if c != "\n":
            out[i] = " "
        i += 1
    return "".join(out)


def _brace_body(text: str, start: int) -> str:
    """Return the balanced Rust block beginning at the opening brace."""
    clean = _blank_comments_strings(text)
    if start < 0 or start >= len(clean) or clean[start] != "{":
        _fail("function body opening brace missing")
    depth = 0
    for pos in range(start, len(clean)):
        if clean[pos] == "{":
            depth += 1
        elif clean[pos] == "}":
            depth -= 1
            if depth == 0:
                return text[start + 1 : pos]
    _fail("function body closing brace missing")


def _function_body(text: str, name: str) -> str:
    clean = _blank_comments_strings(text)
    match = re.search(rf"\bfn\s+{re.escape(name)}\b", clean)
    if not match:
        _fail(f"function anchor missing: {name}")
    opening = clean.find("{", match.end())
    if opening < 0:
        _fail(f"function opening brace missing: {name}")
    return _brace_body(text, opening)


def _compact(text: str) -> str:
    return " ".join(_blank_comments_strings(text).split())


def _flat(text: str) -> str:
    """Whitespace-normalized source retaining literals for parser mirrors."""
    return " ".join(text.split())


def _need(text: str, token: str, label: str) -> None:
    if token not in text:
        _fail(f"{label}: missing {token!r}")


def _need_order(text: str, tokens: Iterable[str], label: str) -> None:
    positions = [text.find(token) for token in tokens]
    if any(pos < 0 for pos in positions):
        _fail(f"{label}: missing order anchor {positions}")
    if positions != sorted(positions):
        _fail(f"{label}: order changed {positions}")


def _rootfs_ids(text: str) -> list[str]:
    ids = re.findall(r'^\s*"app/([A-Z0-9]+)\.bap"\s*=\s*"', text, re.MULTILINE)
    if not ids:
        _fail("rootfs catalog contains no app/*.bap entries")
    if len(ids) != len(set(ids)):
        _fail("rootfs catalog contains duplicate app IDs")
    return ids


def _manifest_candidates() -> dict[str, list[Path]]:
    found: dict[str, list[Path]] = {}
    for path in sorted((USER / "bins").rglob("manifest.toml")):
        try:
            doc = tomllib.loads(_read(path))
            app_id = doc.get("app", {}).get("id")
        except (tomllib.TOMLDecodeError, AttributeError):
            continue
        if isinstance(app_id, str):
            found.setdefault(app_id, []).append(path)
    return found


def _manifest_record(path: Path, text: str) -> ManifestRecord:
    try:
        doc = tomllib.loads(text)
    except tomllib.TOMLDecodeError as exc:
        _fail(f"{path}: invalid TOML: {exc}")
    app = doc.get("app")
    caps = doc.get("capabilities")
    if not isinstance(app, dict) or not isinstance(caps, dict):
        _fail(f"{path}: [app] and [capabilities] are required")
    if set(caps) - CAPABILITY_KEYS or set(caps) != set(caps) & CAPABILITY_KEYS:
        _fail(f"{path}: undeclared capability key(s) {sorted(set(caps) - CAPABILITY_KEYS)}")
    if "console" not in caps or type(caps["console"]) is not bool:
        _fail(f"{path}: console must be declared as bool")
    app_id = app.get("id")
    entry = app.get("entry")
    if not isinstance(app_id, str) or not isinstance(entry, str):
        _fail(f"{path}: app.id/entry missing")

    def scope(key: str, vocab: set[str]) -> str | None:
        value = caps.get(key)
        if value is None:
            return None
        if not isinstance(value, list) or len(value) != 1 or not isinstance(value[0], str):
            _fail(f"{path}: {key} must be a single-element array")
        if value[0] not in vocab:
            _fail(f"{path}: {key} value {value[0]!r} outside {sorted(vocab)}")
        return value[0]

    return ManifestRecord(
        path=path,
        app_id=app_id,
        entry=entry,
        console=caps["console"],
        fs=scope("fs", FS_SCOPES),
        net=scope("net", NET_SCOPES),
        ui=isinstance(doc.get("ui"), dict),
    )


def inventory_manifests(
    sources: dict[str, str], manifest_overrides: dict[str, str] | None = None
) -> list[ManifestRecord]:
    """Inventory only manifests whose .bap is in the current rootfs catalog."""
    candidates = _manifest_candidates()
    overrides = manifest_overrides or {}
    records: list[ManifestRecord] = []
    for app_id in _rootfs_ids(_read(ROOTFS_MANIFEST)):
        choices = candidates.get(app_id, [])
        # appstub contains design fallback copies; prefer the real build crate.
        real = [p for p in choices if "appstub" not in p.parts]
        if len(real) == 1:
            path = real[0]
        elif len(choices) == 1:
            path = choices[0]
        else:
            _fail(f"{app_id}: current manifest is missing or ambiguous")
        text = overrides.get(str(path), _read(path))
        record = _manifest_record(path, text)
        if record.app_id != app_id:
            _fail(f"{path}: catalog ID {app_id} != manifest ID {record.app_id}")
        records.append(record)

    if len({r.app_id for r in records}) != len(records):
        _fail("current manifest inventory contains duplicate IDs")
    return records


def _preload_map(text: str) -> dict[str, tuple[str, str]]:
    rows = re.findall(
        r'\("([A-Z0-9]+)",\s*"([^"]+)",\s*FsGrant::(\w+)\)', text
    )
    if not rows:
        _fail("PRELOADS grant table missing")
    return {app_id: (entry, grant) for app_id, entry, grant in rows}


def _check_inventory(records: list[ManifestRecord], sources: dict[str, str]) -> None:
    grants = _preload_map(sources["preloads"])
    by_id = {r.app_id: r for r in records}
    for record in records:
        preload = grants.get(record.app_id)
        if record.app_id in PRIVATE_APP_IDS and record.fs != "$appdata":
            _fail(f"{record.app_id}: private-data app must declare fs = [\"$appdata\"]")
        if record.fs == "rootfs":
            if preload is None:
                _fail(f"{record.app_id}: rootfs declared without FsGrant preload")
            expected_entry, expected_grant = preload
            if record.entry != expected_entry:
                _fail(f"{record.app_id}: rootfs entry differs from PRELOADS")
            wanted = "TerminalMain" if record.app_id == "TERMINAL" else "Main"
            if expected_grant != wanted:
                _fail(f"{record.app_id}: unexpected FsGrant::{expected_grant}")
        elif record.fs == "$appdata":
            if preload is not None:
                _fail(f"{record.app_id}: appdata declaration has a rootfs preload")
        elif preload is not None:
            _fail(f"{record.app_id}: preload exists without fs declaration")

    for app_id in grants:
        if app_id not in by_id:
            _fail(f"PRELOADS entry {app_id} is not in current manifest inventory")


def _check_parser(sources: dict[str, str]) -> None:
    # These anchors intentionally include literal vocabulary strings, so do
    # not blank quoted strings as the Rust control-flow contracts do.
    mkapp = _flat(sources["mkapp"])
    manifest = _flat(sources["manifest"])
    _need(mkapp, 'caps = doc["capabilities"]', "mkapp capability gate")
    _need(mkapp, '{"console"} <= set(caps)', "mkapp capability gate")
    _need(mkapp, 'set(caps) - {"console", "fs", "net"}', "mkapp capability vocabulary")
    _need(mkapp, 'for key, vocab in (("fs", FS_SCOPES), ("net", NET_SCOPES))', "mkapp scope gate")
    _need(manifest, "const FS_SCOPES: &[&[u8]] = &[b\"rootfs\", b\"$appdata\"]", "parser fs vocabulary")
    _need(manifest, 'const NET_SCOPES: &[&[u8]] = &[b"client"]', "parser net vocabulary")
    _need(manifest, '(Sec::Caps, b"console")', "parser console vocabulary")
    _need(manifest, '(Sec::Caps, b"fs")', "parser fs vocabulary")
    _need(manifest, '(Sec::Caps, b"net")', "parser net vocabulary")
    # UI is metadata, never a fourth [capabilities] key.
    _need(mkapp, 'set(caps) - {"console", "fs", "net"}', "ui is not a capability key")


def _check_guards(sources: dict[str, str]) -> None:
    body = _function_body(sources["svcmgr"], "app_read_guards")
    compact = _compact(body)
    _need(compact, "berry_manifest::parse", "app_read_guards parser")
    _need(compact, "if man.ty != AppType::App", "app_read_guards type gate")
    _need(compact, "boot_fs(man.id, man.entry, man.fs)", "app_read_guards FsGrant")
    _need(compact, "Some((sc, man, grant, uface))", "app_read_guards grant tuple")
    _need(compact, "ui_face(", "app_read_guards static UI pass")
    net = re.search(r"if\s+man\.net\.is_some\(\)\s*\{", body)
    if not net:
        _fail("app_read_guards: net declaration gate missing")
    net_block = _brace_body(body, body.find("{", net.end() - 1))
    # Keep the diagnostic literal in this small block: the exact ``net
    # unserved`` wording is the no-fallback contract.
    net_compact = _flat(net_block)
    _need(net_compact, "eco_app(console, id, b\"net unserved\")", "net unserved")
    _need(net_compact, "return None", "net must stop without fallback")


def _check_mask(sources: dict[str, str]) -> None:
    body = _function_body(sources["svcmgr"], "app_syscall_mask")
    compact = _compact(body)
    for token in ("let mut w0 = u64::MAX", "let mut w1 = u64::MAX", "let mut w2 = u64::MAX"):
        _need(compact, token, "app_syscall_mask baseline")
    _need(compact, "grant.denied_process_calls()", "app_syscall_mask FsGrant projection")
    _need(compact, "[w0, w1, w2, 0]", "app_syscall_mask result")


def _check_launch(sources: dict[str, str]) -> None:
    body = _function_body(sources["svcmgr"], "app_launch")
    compact = _compact(body)
    _need(compact, "app_read_guards(console, id, bap_off, bap_len, step, mf, icons, views)", "app_launch guard consumer")
    _need(compact, "svcmgr::fs_gifts::prepare(grant, H_ROOTFS, source, id, fs_fork_sandbox_rpc)", "app_launch fs grant")
    _need(compact, "let wants_fs = files.is_some();", "app_launch fs declaration gate")
    _need(compact, "let ([rootfs_dup, fs_dup], sandbox_txid) = files.unwrap_or(([0, 0], 0));", "app_launch fs pair + sandbox lease txid")
    _need(compact, "let wants_gui = man.ui.is_some();", "app_launch UI declaration gate")
    _need(compact, "let wmd_src = WMD_CLI_DUP.load(Ordering::Relaxed);", "app_launch WMD source")
    _need(compact, "if wants_gui && wmd_src != 0", "private WM dependency gate")
    _need(compact, "channel_pair_try()", "private WM channel")
    _need(compact, "wm_attach_rpc", "private WM attach")
    _need(compact, "wm_cli = cli;", "private WM gift")
    _need(compact, "if wm_cli != 0 && has_input", "private input dependency gate")
    _need(compact, "app_input_pair(console, id)", "private input channel")
    _need(compact, "gifts[2] = wm_cli;", "WM gift slot")
    _need(compact, "gifts[3] = in_cli;", "input gift slot")
    _need(compact, "extra_gifts: gifts", "gift consumer")
    _need(compact, "syscall_mask: Some(app_syscall_mask(grant))", "all-or-nothing mask consumer")
    if "SpawnOpts::default()" in compact:
        _fail("app_launch: mask failure may not retry with SpawnOpts::default")

    # The raw/shared service handles may be observed only to decide whether a
    # private pair can be created.  They must not occur in the gift assembly.
    gifts_start = compact.find("let mut gifts =")
    gifts_end = compact.find("let font =", gifts_start)
    if gifts_start < 0 or gifts_end < 0:
        _fail("app_launch: gifts assembly bounds missing")
    gift_block = compact[gifts_start:gifts_end]
    if "INPUT_A" in gift_block or "DESKTOP_KEYS" in gift_block or "WMD_CLI_DUP" in gift_block:
        _fail("app_launch: raw/shared GUI handle appears in gifts")


def _check_exec(sources: dict[str, str]) -> None:
    body = _function_body(sources["exec"], "restrict_fresh_child")
    compact = _compact(body)
    _need(compact, "if let Some(words) = mask", "berry-exec mask option")
    _need(compact, "for (op, word) in words.into_iter().enumerate()", "berry-exec mask loop")
    _need(compact, "if pledge(hp, op as u32, word, 0) != 0", "berry-exec pledge loop")
    _need(compact, "close(hv)", "berry-exec failure cleanup")
    _need(compact, "close(hp)", "berry-exec failure cleanup")
    _need(compact, "return Err(())", "berry-exec all-or-nothing failure")
    _need_order(
        compact,
        ("if pledge(hp, op as u32, word, 0) != 0", "close(hv)", "close(hp)", "return Err(())"),
        "berry-exec mask cleanup order",
    )
    # Existing unit tests are the detailed behavior oracle; this ledger only
    # records that the tests remain in place and does not reimplement them.
    for test in ("requested_mask_is_all_or_nothing_before_start", "successful_or_unrequested_mask_preserves_both_handles"):
        if test not in sources["exec"]:
            _fail(f"berry-exec unit-test anchor missing: {test}")


def _validate(sources: dict[str, str], manifest_overrides: dict[str, str] | None = None) -> list[ManifestRecord]:
    _check_parser(sources)
    records = inventory_manifests(sources, manifest_overrides)
    _check_inventory(records, sources)
    _check_guards(sources)
    _check_mask(sources)
    _check_launch(sources)
    _check_exec(sources)
    return records


def _rel(path: Path) -> str:
    return path.relative_to(ROOT).as_posix()


def _anchor(path: Path, text: str, token: str) -> str:
    pos = text.find(token)
    if pos < 0:
        return f"{_rel(path)}:? {token}"
    return f"{_rel(path)}:{text.count(chr(10), 0, pos) + 1} {token}"


def _abi_syscalls() -> list[tuple[int, str]]:
    data = tomllib.loads(_read(ABI_TOML))
    rows: list[tuple[int, str]] = []
    for group in data.get("group", []):
        for syscall in group.get("syscall", []):
            num = syscall.get("num")
            name = syscall.get("name")
            if isinstance(num, int) and isinstance(name, str):
                rows.append((num, name))
    return sorted(set(rows))


def _mask_items(grant: str) -> list[dict[str, object]]:
    denied_common = {
        0x21, 0x23, 0x24, 0x3E,
        0x42, 0x43, 0x4A, 0x4B,
        0x71, 0x72, 0x73, 0x77, 0x78, 0x79,
        0x83, 0x84, 0x85, 0x88,
    }
    if grant != "TerminalMain":
        denied_common |= {0x31, 0x32, 0x3B}
    items = []
    for num, name in _abi_syscalls():
        allowed = num < 0xC0 and num not in denied_common
        items.append({"nr": f"0x{num:02x}", "name": name, "allowed": allowed})
    return items


def _receipt(records: list[ManifestRecord], sources: dict[str, str]) -> dict[str, object]:
    manifest_path = USER / "berry-manifest/src/lib.rs"
    svc_path = USER / "bins/svcmgr/src/main.rs"
    exec_path = USER / "berry-exec/src/lib.rs"
    manifest_text = sources["manifest"]
    svc_text = sources["svcmgr"]
    exec_text = sources["exec"]
    declared = [
        {
            "id": r.app_id,
            "manifest": _rel(r.path),
            "capabilities": {
                "console": r.console,
                **({"fs": r.fs} if r.fs is not None else {}),
                **({"net": r.net} if r.net is not None else {}),
            },
            "ui_metadata": r.ui,
        }
        for r in records
    ]
    paths = [
        {
            "capability": "console",
            "declaration": "[capabilities].console",
            "grant": "console handle when true; private output pair when false",
            "anchor": _anchor(svc_path, svc_text, "let stdout: Handle = if man.console"),
            "consumer": "SpawnSpec.stdout -> berry-libc fd1/fd2",
        },
        {
            "capability": "fs[rootfs]",
            "declaration": "[capabilities].fs = [\"rootfs\"]",
            "grant": "FsGrant::Main / FsGrant::TerminalMain",
            "anchor": _anchor(svc_path, svc_text, "boot_fs(man.id, man.entry, man.fs)"),
            "consumer": "fs_gifts::prepare -> gifts[0]=rootfs VMO, gifts[1]=fsmgr endpoint",
            "rights": [
                "rootfs VMO: READ|TRANSFER|DUPLICATE",
                "fsmgr endpoint: SEND|RECV|TRANSFER|DUPLICATE",
            ],
        },
        {
            "capability": "fs[$appdata]",
            "declaration": "[capabilities].fs = [\"$appdata\"]",
            "grant": "FsGrant::Sandbox",
            "anchor": _anchor(svc_path, svc_text, "svcmgr::fs_gifts::prepare(grant"),
            "consumer": "fs_gifts::prepare -> fresh zero VMO + OP_FORK_SANDBOX private endpoint",
            "rights": [
                "fresh VMO: READ|TRANSFER",
                "private endpoint: service fork, no rootfs fallback",
            ],
        },
        {
            "capability": "net[client]",
            "declaration": "[capabilities].net = [\"client\"]",
            "grant": "none (explicit net unserved)",
            "anchor": _anchor(svc_path, svc_text, 'eco_app(console, id, b"net unserved")'),
            "consumer": "none; startup returns before gift assembly",
        },
        {
            "capability": "ui.wm",
            "declaration": "[ui] metadata (not a capability key)",
            "grant": "private WM channel only when man.ui.is_some() && WMD_CLI_DUP != 0",
            "anchor": _anchor(svc_path, svc_text, "if wants_gui && wmd_src != 0"),
            "consumer": "gifts[2] -> berry-libc wm_present_h -> gui-wmd",
            "rights": ["private channel pair: SEND|RECV", "WM_ROLE_APP attach"],
        },
        {
            "capability": "ui.input",
            "declaration": "[ui] metadata (not a capability key)",
            "grant": "private input pair only when wm_cli != 0 && input service is present",
            "anchor": _anchor(svc_path, svc_text, "if wm_cli != 0 && has_input"),
            "consumer": "gifts[3] -> berry-libc input_h -> gui-inputd/private desktop source",
            "rights": ["private channel pair: SEND|RECV", "raw/shared INPUT_A is never gifted"],
        },
        {
            "capability": "syscall-mask",
            "declaration": "derived from FsGrant after app_read_guards",
            "grant": "process_pledge words 0..3 before image mapping or gifts",
            "anchor": _anchor(svc_path, svc_text, "syscall_mask: Some(app_syscall_mask(grant))"),
            "consumer": "berry-exec::restrict_fresh_child; failure closes VMAR+Process and returns Err",
            "masks": {
                "FsGrant::Absent/Main/Sandbox": _mask_items("Main"),
                "FsGrant::TerminalMain": _mask_items("TerminalMain"),
            },
            "exec_anchor": _anchor(exec_path, exec_text, "fn restrict_fresh_child("),
        },
    ]
    return {
        "schema": "berry.capability-grants.v1",
        "scope": "host-static-wiring",
        "status": "PASS",
        "parser_vocabulary": ["console", "fs", "net"],
        "declared_manifests": declared,
        "private_data_apps": sorted(PRIVATE_APP_IDS),
        "grant_paths": paths,
        "reused_contracts": [
            "tools/test-handle-rights-contract.py",
            "berry-exec requested_mask_is_all_or_nothing_before_start",
            "berry-exec successful_or_unrequested_mask_preserves_both_handles",
        ],
        "runtime_guest": "NOT_PROVEN",
        "hardware": "NOT_PROVEN",
    }


def _replace_once(text: str, old: str, new: str) -> str:
    if text.count(old) != 1:
        _fail(f"self-test mutation anchor count for {old!r} != 1")
    return text.replace(old, new, 1)


def self_test() -> int:
    baseline = _source_texts()
    records = _validate(baseline)
    _receipt(records, baseline)
    mutations: list[tuple[str, dict[str, str] | None, dict[str, str] | None]] = []

    def source_mutation(name: str, key: str, old: str, new: str) -> None:
        altered = dict(baseline)
        altered[key] = _replace_once(altered[key], old, new)
        mutations.append((name, altered, None))

    source_mutation(
        "delete-fs-prepare",
        "svcmgr",
        "svcmgr::fs_gifts::prepare(grant, H_ROOTFS, source, id, fs_fork_sandbox_rpc)",
        "svcmgr::fs_gifts::prepare(FsGrant::Absent, H_ROOTFS, source, id, fs_fork_sandbox_rpc)",
    )
    source_mutation(
        "undeclared-fs-gift",
        "svcmgr",
        "let wants_fs = files.is_some();",
        "let wants_fs = true;",
    )
    source_mutation(
        "ui-without-declaration",
        "svcmgr",
        "let wants_gui = man.ui.is_some();",
        "let wants_gui = true;",
    )
    source_mutation(
        "wmd-condition-removed",
        "svcmgr",
        "if wants_gui && wmd_src != 0 {",
        "if wants_gui {",
    )
    source_mutation(
        "net-fallback",
        "svcmgr",
        "if man.net.is_some() {",
        "if false {",
    )
    source_mutation(
        "mask-none-retry",
        "svcmgr",
        "syscall_mask: Some(app_syscall_mask(grant))",
        "syscall_mask: None",
    )
    altered = dict(baseline)
    if altered["svcmgr"].count("gifts[3] = in_cli;") != 2:
        _fail("self-test mutation anchor count for input gift slots != 2")
    altered["svcmgr"] = altered["svcmgr"].replace("gifts[3] = in_cli;", "gifts[3] = INPUT_A;")
    mutations.append(("raw-input-fallback", altered, None))
    source_mutation(
        "missing-grant-anchor",
        "svcmgr",
        "let Some(grant) = boot_fs(man.id, man.entry, man.fs) else {",
        "let Some(grant) = boot_fs(man.id, man.entry, None) else {",
    )

    current = next(r for r in records if r.app_id == "APPDEMO")
    original_manifest = _read(current.path)
    mutations.append((
        "missing-rootfs-declaration",
        None,
        {str(current.path): _replace_once(original_manifest, 'fs = ["rootfs"]\n', "")},
    ))
    mutations.append((
        "multi-fs-grant",
        None,
        {str(current.path): _replace_once(original_manifest, 'fs = ["rootfs"]', 'fs = ["rootfs", "$appdata"]')},
    ))
    mutations.append((
        "undeclared-capability-key",
        None,
        {str(current.path): _replace_once(original_manifest, 'console = true', 'console = true\nui = true')},
    ))

    rejected = 0
    failures: list[str] = []
    for name, altered_sources, altered_manifests in mutations:
        try:
            _validate(altered_sources or baseline, altered_manifests)
        except ContractError:
            rejected += 1
        else:
            failures.append(name)
    if failures:
        _fail(f"self-test mutations accepted: {', '.join(failures)}")
    print(f"capability-grants self-test: {rejected} mutations rejected, baseline green")
    return rejected


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args(argv)
    try:
        if args.self_test:
            self_test()
            return 0
        sources = _source_texts()
        records = _validate(sources)
        print(json.dumps(_receipt(records, sources), ensure_ascii=False, sort_keys=True))
        return 0
    except ContractError as exc:
        print(f"capability-grants: FAIL: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
