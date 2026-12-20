#!/usr/bin/env python3
"""Host contract for handle duplicate rights, SAME and anti-escalation ordering.

回执：berry.handle-rights.v1；scope=host-static-contract；只读源码合同+纯函数
表驱动测试，不启动内核、不冒充运行期 capability 隔离。
"""
from __future__ import annotations

import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
HANDLE = ROOT / "kernel/src/handle.rs"

RIGHT_READ = 1 << 0
RIGHT_WRITE = 1 << 1
RIGHT_EXECUTE = 1 << 2
RIGHT_MAP = 1 << 3
RIGHT_DUPLICATE = 1 << 4
RIGHT_TRANSFER = 1 << 5
RIGHT_INSPECT = 1 << 6
RIGHT_MANAGE = 1 << 10
RIGHT_SET_POLICY = 1 << 11
RIGHTS_SAME = (1 << 64) - 1
DUP_SENSITIVE_RIGHTS = (
    RIGHT_MAP
    | RIGHT_EXECUTE
    | RIGHT_TRANSFER
    | RIGHT_INSPECT
    | RIGHT_MANAGE
    | RIGHT_SET_POLICY
    | (1 << 63)
)


def _blank_comments_strings(text: str) -> str:
    """Replace comments/string bodies with spaces, preserving newlines/offsets."""
    out = list(text)
    i = 0
    n = len(text)
    state = "code"
    while i < n:
        c = text[i]
        nxt = text[i + 1] if i + 1 < n else ""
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
        # string/char: retain newlines only; escaped quote consumes both bytes.
        if c == "\\" and i + 1 < n:
            out[i] = " "
            if text[i + 1] != "\n":
                out[i + 1] = " "
            i += 2
            continue
        if (state == "string" and c == '"') or (state == "char" and c == "'"):
            out[i] = " "
            i += 1
            state = "code"
            continue
        if c != "\n":
            out[i] = " "
        i += 1
    return "".join(out)


def duplicate_body(source: str) -> str:
    clean = _blank_comments_strings(source)
    match = re.search(r"\bpub\s+fn\s+duplicate\s*\(", clean)
    if not match:
        raise AssertionError("HandleTable::duplicate function missing")
    open_brace = clean.find("{", match.end())
    if open_brace < 0:
        raise AssertionError("duplicate body opening brace missing")
    depth = 0
    for i in range(open_brace, len(clean)):
        if clean[i] == "{":
            depth += 1
        elif clean[i] == "}":
            depth -= 1
            if depth == 0:
                return clean[open_brace + 1 : i]
    raise AssertionError("duplicate body closing brace missing")


def source_contract(source: str) -> dict[str, int | bool]:
    body = duplicate_body(source)
    compact = " ".join(body.split())
    required = {
        "lookup": "let (obj, orig_rights) = self.lookup(h)?",
        "same": "rights == RIGHTS_SAME",
        "zero": "new_rights == 0",
        "subset": "new_rights & !orig_rights != 0",
        "alloc": "let slot = self.alloc_slot()",
        "retain": "r.retain()",
        "write": "self.slots[slot] = SlotState::Used",
        "write_rights": "rights: new_rights",
    }
    missing = [name for name, token in required.items() if token not in compact]
    if missing:
        raise AssertionError("duplicate contract missing: " + ",".join(missing))
    same = re.search(
        r"let new_rights = if rights == RIGHTS_SAME \{ orig_rights \} else \{ rights \}",
        compact,
    )
    if not same:
        raise AssertionError("SAME must expand exactly to orig_rights")
    if "RIGHT_DUPLICATE" in compact:
        raise AssertionError("internal HandleTable::duplicate must not add syscall DUP gate")
    if re.search(r"\b(?:rights|new_rights|orig_rights)\s+as\s+u(?:32|16|8)\b", compact):
        raise AssertionError("duplicate rights must not truncate u64 to u32/u16/u8")
    order_tokens = [
        required["lookup"],
        "rights == RIGHTS_SAME",
        required["zero"],
        required["subset"],
        required["alloc"],
        required["retain"],
        required["write"],
        required["write_rights"],
    ]
    positions = [compact.find(t) for t in order_tokens]
    if positions != sorted(positions):
        raise AssertionError(f"duplicate order invalid: {positions}")
    return {"same": True, "subset": True, "escalation_rejected": True, "order": positions[-1]}


def duplicate_rights(held: int, requested: int, same: int = RIGHTS_SAME) -> int | None:
    """Pure host mirror of HandleTable::duplicate rights transformation."""
    new_rights = held if requested == same else requested
    added = new_rights & ~held
    if new_rights == 0 or added != 0 or (added & DUP_SENSITIVE_RIGHTS) != 0:
        return None
    return new_rights


def table_contract() -> None:
    held = RIGHT_READ | RIGHT_WRITE | RIGHT_DUPLICATE | RIGHT_TRANSFER
    assert duplicate_rights(held, RIGHTS_SAME) == held
    assert duplicate_rights(held, RIGHT_READ) == RIGHT_READ
    assert duplicate_rights(held, 0) is None
    assert duplicate_rights(held, held | RIGHT_MANAGE) is None
    assert duplicate_rights(held, held | (1 << 63)) is None
    assert duplicate_rights(held, RIGHT_DUPLICATE) == RIGHT_DUPLICATE
    assert duplicate_rights(RIGHT_READ, RIGHT_DUPLICATE) is None
    child = duplicate_rights(held, RIGHT_READ)
    assert child == RIGHT_READ
    assert duplicate_rights(child, RIGHTS_SAME) == RIGHT_READ
    assert duplicate_rights(child, RIGHT_READ | RIGHT_WRITE) is None
    assert duplicate_rights(child, RIGHT_READ | RIGHT_MAP) is None
    assert duplicate_rights(child, RIGHT_READ | RIGHT_EXECUTE) is None
    custom_same = 0xA5A5_A5A5_A5A5_A5A5
    assert duplicate_rights(held, custom_same, custom_same) == held


def self_test() -> int:
    baseline = HANDLE.read_text(encoding="utf-8")
    table_contract()
    def mutate(old: str, new: str) -> str:
        marker = re.search(r"\bpub\s+fn\s+duplicate\s*\(", baseline)
        if not marker:
            raise AssertionError("duplicate marker missing in self-test")
        prefix, tail = baseline[: marker.start()], baseline[marker.start() :]
        if old not in tail:
            raise AssertionError(f"mutation anchor missing: {old}")
        return prefix + tail.replace(old, new, 1)

    def move_before(first: str, second: str) -> str:
        marker = re.search(r"\bpub\s+fn\s+duplicate\s*\(", baseline)
        if not marker:
            raise AssertionError("duplicate marker missing in self-test")
        prefix, tail = baseline[: marker.start()], baseline[marker.start() :]
        i, j = tail.find(first), tail.find(second)
        if i < 0 or j < 0 or i < j:
            raise AssertionError("reorder anchors missing or already ordered")
        moved = tail[i : i + len(first)]
        tail = tail[:i] + tail[i + len(first) :]
        j = tail.find(second)
        tail = tail[:j] + moved + tail[j:]
        return prefix + tail

    mutations: list[tuple[str, str]] = []
    mutations.append(("remove-same", mutate("rights == RIGHTS_SAME", "rights == 0")))
    mutations.append(("force-same", mutate("if rights == RIGHTS_SAME { orig_rights } else { rights }", "orig_rights")))
    mutations.append(("u32-truncation", mutate("else { rights }", "else { rights as u32 }")))
    mutations.append(("bypass-subset", mutate("new_rights == 0 || new_rights & !orig_rights != 0", "new_rights == 0")))
    mutations.append(("bypass-zero", mutate("new_rights == 0 || ", "")))
    mutations.append(("wrong-sentinel", mutate("if rights == RIGHTS_SAME", "if rights == u64::MAX")))
    mutations.append(("missing-lookup", mutate("self.lookup(h)?", "self.get_raw(h)?")))
    mutations.append(("missing-alloc", mutate("self.alloc_slot()?", "self.alloc_slot_unchecked()?")))
    mutations.append(("missing-retain", mutate("r.retain();", "r.retain_unchecked();")))
    mutations.append(("write-original", mutate("rights: new_rights", "rights: orig_rights")))
    mutations.append(("add-internal-dup-gate", mutate("let new_rights", "if orig_rights & RIGHT_DUPLICATE == 0 { return Err(ERR_ACCESS_DENIED); } let new_rights")))
    mutations.append(("reorder-alloc-before-check", move_before("        let slot = self.alloc_slot()?;", "        let new_rights = if rights == RIGHTS_SAME { orig_rights } else { rights };")))
    mutations.append(("reorder-retain-before-alloc", move_before("            r.retain();", "        let slot = self.alloc_slot()?;")))
    mutations.append(("writeback-orig-rights", mutate("rights: new_rights", "rights: orig_rights")))
    mutations.append(("drop-same-branch", mutate("if rights == RIGHTS_SAME { orig_rights } else { rights }", "rights")))
    mutations.append(("missing-writeback", mutate("self.slots[slot] = SlotState::Used", "self.slot[slot] = SlotState::Used")))
    rejected = 0
    for name, mutated in mutations:
        try:
            source_contract(mutated)
        except AssertionError:
            rejected += 1
        else:
            raise AssertionError(f"mutation accepted: {name}")
    if rejected != len(mutations):
        raise AssertionError(f"mutation count {rejected}/{len(mutations)}")
    print(f"handle-rights self-test: {rejected} mutations rejected, baseline green")
    return rejected


def main() -> None:
    import argparse

    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return
    source = HANDLE.read_text(encoding="utf-8")
    facts = source_contract(source)
    table_contract()
    print(json.dumps({
        "schema": "berry.handle-rights.v1",
        "scope": "host-static-contract",
        "runtime_isolation": "NOT_PROVEN",
        "same": bool(facts["same"]),
        "subset": bool(facts["subset"]),
        "escalation_rejected": bool(facts["escalation_rejected"]),
    }, sort_keys=True))


if __name__ == "__main__":
    main()
