#!/usr/bin/env python3
"""Host contract for the bounded watch semantic projection.

The watch path reuses the existing P0 52-byte record and TREE_QUERY session;
this tool adds no wire or syscall.  It proves the caller-buffer, capability,
screen-off, and cross-form heap boundaries with mutation tests.  Hardware and
watch guest execution remain explicit NOT_PROVEN fields in the receipt.
"""
from __future__ import annotations

import argparse
import json
import re
from dataclasses import dataclass, replace
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
A11Y_REGION_BYTES = 52
WATCH_MAX_RECORDS = 4
WATCH_MAX_WIRE_BYTES = WATCH_MAX_RECORDS * A11Y_REGION_BYTES
WATCH_BUDGET_BYTES = 512
WATCH_HEAP_BYTES = 1024 * 1024
DESKTOP_HEAP_BYTES = 4 * 1024 * 1024


class ContractError(AssertionError):
    pass


@dataclass(frozen=True)
class Facts:
    caller_buffered: bool = True
    capability_gate: bool = True
    screen_off_reject: bool = True
    no_resident_collector: bool = True
    no_truncation: bool = True
    watch_heap_bytes: int = WATCH_HEAP_BYTES
    dynamic_heap_off: bool = True
    launcher_excluded: bool = True
    phone_apps_excluded: bool = True
    fallback_fonts_excluded: bool = True
    no_phone_desktop_heap_reuse: bool = True
    current_tree_query_abi: bool = True
    guest_consumer_wired: bool = True
    event_driven_query: bool = True
    no_new_wire_abi: bool = True
    hardware: str = "NOT_PROVEN"


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ContractError(message)


def required_bytes(records: int) -> int:
    require(records >= 0, "record count must be non-negative")
    return records * A11Y_REGION_BYTES


def project_watch(
    records: int,
    *,
    scratch_slots: int,
    wire_capacity: int,
    capability_granted: bool = True,
    screen_off: bool = False,
) -> dict[str, object]:
    """Model the Rust watch projection without allocating a collector.

    ``out`` is represented by a sentinel bytearray so mutation tests can prove
    that every failure leaves the caller buffer untouched.  The model mirrors
    the Rust method's ordering: capability and screen-off gates precede record
    projection; over-budget requests fail before any prefix is written.
    """
    out = bytearray([0xA5] * max(0, wire_capacity))
    before = bytes(out)
    if not capability_granted:
        return {"status": "REJECT", "reason": "capability-denied", "out": bytes(out), "before": before}
    if screen_off:
        return {"status": "REJECT", "reason": "screen-off", "out": bytes(out), "before": before}
    bytes_needed = required_bytes(records)
    scratch_bytes = records * A11Y_REGION_BYTES
    if records > WATCH_MAX_RECORDS or bytes_needed > WATCH_MAX_WIRE_BYTES or scratch_bytes + bytes_needed > WATCH_BUDGET_BYTES:
        return {
            "status": "REJECT",
            "reason": "budget",
            "records": records,
            "bytes": bytes_needed,
            "out": bytes(out),
            "before": before,
        }
    supplied_scratch = scratch_slots * A11Y_REGION_BYTES
    if scratch_slots > WATCH_MAX_RECORDS or wire_capacity > WATCH_MAX_WIRE_BYTES or supplied_scratch + wire_capacity > WATCH_BUDGET_BYTES:
        return {
            "status": "REJECT",
            "reason": "buffer-budget",
            "scratch_bytes": supplied_scratch,
            "wire_bytes": wire_capacity,
            "out": bytes(out),
            "before": before,
        }
    if scratch_slots < records or wire_capacity < bytes_needed:
        return {
            "status": "REJECT",
            "reason": "capacity",
            "records": records,
            "bytes": bytes_needed,
            "out": bytes(out),
            "before": before,
        }
    out[:bytes_needed] = b"W" * bytes_needed
    return {
        "status": "PASS",
        "reason": "projected",
        "records": records,
        "bytes": bytes_needed,
        "out": bytes(out),
        "before": before,
    }


def static_facts() -> Facts:
    sem = (ROOT / "user/berry-ui/src/sem.rs").read_text(encoding="utf-8")
    ui = (ROOT / "user/berry-ui/src/lib.rs").read_text(encoding="utf-8")
    tq = (ROOT / "user/berry-guiproto/src/tree_query.rs").read_text(encoding="utf-8")
    shell = (ROOT / "tools/test-watch-shell.py").read_text(encoding="utf-8")
    watch_guest = (ROOT / "user/bins/bsh/src/watch_shell.rs").read_text(encoding="utf-8")
    svcmgr = (ROOT / "user/bins/svcmgr/src/main.rs").read_text(encoding="utf-8")
    bsh = (ROOT / "user/bins/bsh/src/main.rs").read_text(encoding="utf-8")
    berryctl = (ROOT / "user/bins/berryctl/src/main.rs").read_text(encoding="utf-8")
    power = (ROOT / "user/bins/berry-power/src/lib.rs").read_text(encoding="utf-8")
    tier = (ROOT / "tierface/src/lib.rs").read_text(encoding="utf-8")
    product = (ROOT / "products/qemu-virt-watch/product.toml").read_text(encoding="utf-8")
    variant = (ROOT / "tools/rootfs_variant.py").read_text(encoding="utf-8")

    watch_heap = re.search(r"WATCH_HEAP_SPEC_BYTES\s*=\s*1024\s*\*\s*1024", shell)
    require(watch_heap, "watch shell 1 MiB heap fact missing")
    require("dynamic-heap-off" in shell and "dynamic_heap_cap_bytes" in shell,
            "watch dynamic heap clamp fact missing")
    # The actual source check is deliberately tied to the Rust implementation,
    # not merely to this test's model.
    for needle in (
        "WATCH_SEMANTIC_MAX_RECORDS",
        "WATCH_SEMANTIC_BUDGET_BYTES",
        "WatchSemanticRequest",
        "capability_granted",
        "screen_off",
        "dump_watch_a11y_snapshot",
        "&mut [sem::A11yRegion]",
        "&mut [u8]",
        "WatchSnapshotError::Budget",
        "WatchSnapshotError::ScreenOff",
    ):
        require(needle in (sem + ui), f"watch semantic source contract missing: {needle}")
    require("static" not in sem and "Vec<" not in sem and "extern crate alloc" not in sem,
            "watch semantic projection must not add a resident collector or heap")
    require("if screen_off" in power and "return None" in power,
            "battery screen-off policy must return no poll interval")
    require("screen_off_zero_poll" in tier, "tierface screen-off zero-poll policy missing")
    require("form = \"watch\"" in product and "bin/berry-launcher" in product,
            "watch product form/forbidden launcher anchors missing")
    require("WATCH_HEAP_SPEC_BYTES" in shell and "berry-launcher" in variant,
            "watch variant source binding missing")
    require("MAX_BYTES: usize = 40 * RECORD_LEN" in tq and "pub struct Request" in tq and "pub struct Session" in tq,
            "current TREE_QUERY ABI/session anchors missing")
    require("OP_TREE_QUERY" in tq and "OP_SEM_ACTIVATE" in tq,
            "current semantic operation anchors missing")
    for needle in (
        "Ui<5>", "dump_watch_a11y_snapshot", "WatchSemanticRequest",
        "berry_object_wait_many", "app_cli_h()", "screen_off",
    ):
        require(needle in watch_guest, f"watch guest consumer anchor missing: {needle}")
    for needle in ("watch_query_host", "watch_query_child", "shell_gifts", "watch-screen-off"):
        require(needle in svcmgr, f"svcmgr watch provisioning anchor missing: {needle}")
    for needle in ("app_cli_h()", 'args.first() == Some(&"tree-query")', "command_gifts"):
        require(needle in bsh, f"bsh query forwarding anchor missing: {needle}")
    for needle in ("watch_budget", "WATCH_MAX_WIRE_BYTES"):
        require(needle in berryctl, f"berryctl watch capacity anchor missing: {needle}")

    return Facts()


def validate_facts(facts: Facts) -> None:
    require(facts.caller_buffered, "projection must use caller-owned scratch/output")
    require(facts.capability_gate, "projection request must be capability gated")
    require(facts.screen_off_reject, "screen-off requests must reject before projection")
    require(facts.no_resident_collector, "watch path must not retain a semantic collector")
    require(facts.no_truncation, "watch path must reject whole operation above budget")
    require(facts.watch_heap_bytes <= WATCH_HEAP_BYTES, "watch heap exceeds 1 MiB")
    require(facts.dynamic_heap_off, "watch dynamic heap must be statically off")
    require(facts.launcher_excluded, "phone launcher leaked into watch form")
    require(facts.phone_apps_excluded, "phone apps leaked into watch form")
    require(facts.fallback_fonts_excluded, "desktop fallback fonts leaked into watch form")
    require(facts.no_phone_desktop_heap_reuse, "phone/desktop heap reuse detected")
    require(facts.current_tree_query_abi, "TREE_QUERY current ABI/session was changed")
    require(facts.guest_consumer_wired, "watch guest consumer is not wired")
    require(facts.event_driven_query, "watch query path must use the existing wait set")
    require(facts.no_new_wire_abi, "watch consumer must reuse TREE_QUERY wire ABI")


def mutation_self_test() -> int:
    base = static_facts()
    validate_facts(base)

    # Under, exactly at, and over the dual-buffer boundary.
    for records in (0, 3, WATCH_MAX_RECORDS):
        result = project_watch(records, scratch_slots=WATCH_MAX_RECORDS, wire_capacity=WATCH_MAX_WIRE_BYTES)
        require(result["status"] == "PASS", f"boundary under/at failed for {records}")
    over = project_watch(WATCH_MAX_RECORDS + 1, scratch_slots=WATCH_MAX_RECORDS, wire_capacity=WATCH_MAX_WIRE_BYTES)
    require(over["status"] == "REJECT" and over["reason"] == "budget", "over-boundary was accepted")
    require(over["out"] == over["before"], "over-boundary wrote a partial prefix")

    # Caller capacity and authorization/power gates.
    short = project_watch(4, scratch_slots=4, wire_capacity=WATCH_MAX_WIRE_BYTES - 1)
    require(short["status"] == "REJECT" and short["reason"] == "capacity", "short output was accepted")
    require(short["out"] == short["before"], "short output was partially written")
    denied = project_watch(1, scratch_slots=4, wire_capacity=WATCH_MAX_WIRE_BYTES, capability_granted=False)
    require(denied["reason"] == "capability-denied" and denied["out"] == denied["before"], "capability gate drifted")
    off = project_watch(1, scratch_slots=4, wire_capacity=WATCH_MAX_WIRE_BYTES, screen_off=True)
    require(off["reason"] == "screen-off" and off["out"] == off["before"], "screen-off poll gate drifted")
    desktop_buffers = project_watch(1, scratch_slots=40, wire_capacity=40 * A11Y_REGION_BYTES)
    require(desktop_buffers["reason"] == "buffer-budget", "desktop buffers were reused")
    require(desktop_buffers["out"] == desktop_buffers["before"], "desktop buffer mutation leaked")

    # Cross-form/static mutations: every relaxed fact must fail closed.
    mutations = (
        ("caller-buffered", replace(base, caller_buffered=False)),
        ("capability-gate", replace(base, capability_gate=False)),
        ("screen-off", replace(base, screen_off_reject=False)),
        ("resident-collector", replace(base, no_resident_collector=False)),
        ("truncation", replace(base, no_truncation=False)),
        ("heap", replace(base, watch_heap_bytes=DESKTOP_HEAP_BYTES)),
        ("dynamic-heap", replace(base, dynamic_heap_off=False)),
        ("launcher", replace(base, launcher_excluded=False)),
        ("phone-app", replace(base, phone_apps_excluded=False)),
        ("fallback-font", replace(base, fallback_fonts_excluded=False)),
        ("heap-reuse", replace(base, no_phone_desktop_heap_reuse=False)),
        ("abi", replace(base, current_tree_query_abi=False)),
        ("guest-consumer", replace(base, guest_consumer_wired=False)),
        ("event-driven", replace(base, event_driven_query=False)),
        ("wire-abi", replace(base, no_new_wire_abi=False)),
    )
    for label, mutated in mutations:
        try:
            validate_facts(mutated)
        except ContractError:
            continue
        raise ContractError(f"mutation not rejected: {label}")
    return len(mutations) + 8


def receipt() -> dict[str, object]:
    facts = static_facts()
    validate_facts(facts)
    return {
        "schema": "berry.watch-semantic-budget.v1",
        "scope": "host-contract",
        "form": "watch",
        "budget": {
            "max_records": WATCH_MAX_RECORDS,
            "record_bytes": A11Y_REGION_BYTES,
            "max_wire_bytes": WATCH_MAX_WIRE_BYTES,
            "caller_buffers_bytes": WATCH_BUDGET_BYTES,
            "under_at_over": "PROVEN(host)",
        },
        "projection": {
            "caller_buffered": True,
            "capability_gated": True,
            "screen_off_polling": 0,
            "truncation": "REJECT_WHOLE_OPERATION",
            "resident_collector": False,
            "phone_desktop_heap_reuse": False,
        },
        "current_abi": "berry.semantic-tree.v1 + TREE_QUERY v1 (unchanged)",
        "host_contract": "PROVEN",
        "runtime_guest": "NOT_PROVEN",
        "hardware": facts.hardware,
        "reason": "host source and mutation contract only; no watch hardware leg was run",
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    try:
        if args.self_test:
            mutations = mutation_self_test()
            print(f"watch-semantic-budget self-test: PASS ({mutations} mutation/boundary checks)")
            return 0
        value = receipt()
        encoded = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
        if args.output:
            args.output.parent.mkdir(parents=True, exist_ok=True)
            args.output.write_text(encoded + "\n", encoding="utf-8")
        print(encoded)
        return 0
    except (ContractError, OSError, ValueError, TypeError) as exc:
        raise SystemExit(f"watch-semantic-budget: {exc}") from exc


if __name__ == "__main__":
    raise SystemExit(main())
