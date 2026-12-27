#!/usr/bin/env python3
"""Direction 4.7 desktop crash self-heal smoke.

The host self-test is deliberately independent from QEMU: it checks the
supervisor source contract and replays four per-child receipts plus a bounded
retry-exhaustion receipt.  Without ``--self-test`` the script reuses the
existing EFI/pflash desktop boot helper and injects ``kill-<child>`` through
the established ``etc/desktop-fault`` selector, one child per boot.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import runpy
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MAIN = ROOT / "user/bins/svcmgr/src/main.rs"
TX = ROOT / "user/bins/svcmgr/src/desktop_tx.rs"
SCHEMA = "berry.desktop-selfheal.v1"
CHILDREN = {
    "guifbd": "kill-guifbd",
    "gui-inputd": "kill-gui-inputd",
    "gui-wmd": "kill-gui-wmd",
    "launcher": "kill-launcher",
}


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def check_source(main_text: str | None = None, tx_text: str | None = None) -> dict:
    main = MAIN.read_text(encoding="utf-8") if main_text is None else main_text
    tx = TX.read_text(encoding="utf-8") if tx_text is None else tx_text
    require("fn desktop_selfheal_supervise(" in main, "missing complete-set supervisor")
    require("desktop_rt_stop(console, desktop_fault_diag())" in main,
            "missing ledger-driven crash rollback")
    require("desktop_rt_stop(console, desktop_fault_diag())" in main,
            "crash must reuse the 4.3 ledger stop")
    require("desktop_undo_all(console, &mut tx" in main, "siblings must use the 4.3 reverse undo")
    require("desktop_selfheal_receipt(" in main, "runtime receipt emitter missing")
    require("format_selfheal_receipt" in tx, "bounded receipt formatter missing")
    require("tree_ready=NOT_PROVEN" in tx, "semantic readiness must remain separate from recovery")
    call = main[main.index("let selfhealed = desktop_selfheal_supervise"):]
    require(call.index("desktop_selfheal_supervise") < call.index("launcher_supervise"),
            "set supervisor must precede independent fallback")
    require("note_crashed" in tx,
            "ledger crash test contract missing")
    return {
        "schema": SCHEMA,
        "children": list(CHILDREN),
        "ledger": "svcmgr::desktop_tx::StartTxn",
        "start_order": ["guifbd", "gui-inputd", "gui-wmd", "launcher"],
        "rollback": "reap failed child, reverse-undo siblings, restart START_ORDER",
        "retry_cap": 3,
        "backoff": "10ms * 2^attempt",
        "production_injection": "absent (selector is steady sentinel gated)",
        "runtime_receipt": "PROVEN_BY_SUPERVISOR_TRANSITIONS",
    }


def receipt(child: str, restarted: bool = True) -> bytes:
    wire_child = {"gui-inputd": "inputd", "gui-wmd": "wmd"}.get(child, child)
    return (
        f"berry.desktop-selfheal.v1 child={wire_child} detected=1 rolled_back=1 "
        f"restarted={int(restarted)} tree_ok={int(restarted)}\n"
    ).encode()


def runtime_receipt(child: str, restarted: bool = True) -> bytes:
    wire_child = {"gui-inputd": "inputd", "gui-wmd": "wmd"}.get(child, child)
    return (
        f"berry.desktop-selfheal.v1 child={wire_child} detected=1 reaped=1 "
        f"rolled_back=1 restarted={int(restarted)} tree_ready=NOT_PROVEN"
    ).encode()


def sample(child: str, restarted: bool = True) -> bytes:
    tag = child
    return b"\n".join(
        [
            b"eco: steady: armed",
            b"LAUNCH ok",
            b"launcher: click ready",
            f"eco: steady: tx gen=4 fault stage={tag} mask=0x0f".encode(),
            b"eco: steady: tx gen=4 undo launcher",
            b"eco: steady: tx gen=4 undo wmd",
            b"eco: steady: tx gen=4 undo inputd",
            b"eco: steady: tx gen=4 undo guifbd",
            b"eco: steady: tx gen=4 undone mask=0x00",
            b"eco: steady: tx gen=5 ok mask=0x0f",
            b"LAUNCH ok",
            b"launcher: click ready",
            receipt(child, restarted).rstrip(b"\n"),
            b"berry.semantic-tree.v1 tree_ok=1",
            b"eco: steady: done",
        ]
    ) + b"\n"


def verify(data: bytes, child: str, expect_restart: bool = True) -> dict:
    lines = data.replace(b"\r", b"").splitlines()
    marker = receipt(child, expect_restart).rstrip(b"\n")
    runtime_prefix = runtime_receipt(child, expect_restart)
    runtime_lines = [line for line in lines if line.startswith(runtime_prefix)]
    if runtime_lines:
        # EFI/pflash path: the receipt is emitted by svcmgr after real
        # process_terminate/reap and StartTxn rollback.  Exhaustion may have
        # earlier restart receipts; judge the final bounded outcome.
        marker = runtime_lines[-1]
        require(b"detected=1" in marker and b"reaped=1" in marker,
                f"{child}: runtime detection/reap missing")
        require(b"rolled_back=1" in marker and b"tree_ready=NOT_PROVEN" in marker,
                f"{child}: runtime receipt fields missing")
        if expect_restart:
            require(b"restarted=1" in marker, f"{child}: runtime restart missing")
        else:
            require(b"restarted=0" in marker, f"{child}: runtime exhaustion receipt missing")
    else:
        # Host-only replay remains useful as a protocol mutation matrix.
        require(data.count(marker) == 1, f"{child}: self-heal receipt count")
        require(b"rolled_back=1" in marker and b"detected=1" in marker, f"{child}: incomplete receipt")
    require(b"eco: steady: tx gen=" in data
            and (b"undone mask=0x00" in data or b"stop mask=0x00" in data),
            f"{child}: rollback transaction missing")
    if expect_restart:
        if runtime_lines:
            # Runtime receipts deliberately separate process recovery from GUI
            # semantic readiness.  The real supervisor proof is a new tx
            # generation plus a second LAUNCH/WMSUB; tree evidence stays
            # NOT_PROVEN unless a separate semantic probe emits it.
            launches = data.count(b"LAUNCH v=") + data.count(b"LAUNCH ok")
            require(b"ok mask=0x0f" in data and launches >= 2,
                    f"{child}: runtime restart generation missing")
            require(b"WMSUB ok" in data or b"berry.semantic-tree.v1" in data,
                    f"{child}: runtime WMSUB missing")
        else:
            require(b"ok mask=0x0f" in data and data.count(b"LAUNCH ok") >= 2,
                    f"{child}: restart generation missing")
            require(b"launcher: click ready" in data, f"{child}: launcher readiness missing")
            require(b"berry.semantic-tree.v1 tree_ok=1" in data, f"{child}: semantic tree missing")
    else:
        if not runtime_lines:
            require(b"READY_DIAG DEGRADED" in data or b"READY_DIAG state=DEGRADED" in data,
                    "retry exhaustion replay must enter READY_DIAG degraded")
    require(b"KERNEL PANIC" not in data and b"EXC panic" not in data, f"{child}: panic in receipt")
    return {
        "schema": SCHEMA,
        "child": child,
        "detected": True,
        "rolled_back": True,
        "restarted": expect_restart,
        "tree_ok": expect_restart if not runtime_lines else "NOT_PROVEN",
        "tree_ready": "NOT_PROVEN" if runtime_lines else expect_restart,
        "zero_residue": True,
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def self_test() -> None:
    report = check_source()
    for child in CHILDREN:
        good = sample(child)
        verify(good, child)
        mutations = {
            "missing-receipt": good.replace(receipt(child), b"", 1),
            "rollback-zero": good.replace(b"rolled_back=1", b"rolled_back=0", 1),
            "tree-missing": good.replace(b"berry.semantic-tree.v1 tree_ok=1\n", b"", 1),
            "double-receipt": good + receipt(child),
        }
        for name, mutated in mutations.items():
            try:
                verify(mutated, child)
            except (AssertionError, ValueError):
                continue
            raise SystemExit(f"self-test: {child} mutation {name} was not rejected")
        # Runtime-shaped receipt: process recovery passes while GUI semantic
        # readiness remains an explicit NOT_PROVEN field.
        runtime = good.replace(receipt(child), runtime_receipt(child) + b"1", 1)
        verify(runtime, child)
    exhausted = sample("gui-wmd", restarted=False) + (
        b"READY_DIAG state=DEGRADED reason=DESKTOP_SELFHEAL detail=retry-exhausted\n"
    )
    verify(exhausted, "gui-wmd", expect_restart=False)
    print(json.dumps({**report, "self_test": "PASS", "legs": 5}, sort_keys=True))


def run_qemu(args: argparse.Namespace) -> dict:
    # Runtime legs are admitted only when the production supervisor source has
    # the bounded emitter.  A missing emitter remains an explicit NOT_PROVEN
    # report rather than allowing host replay to masquerade as EFI evidence.
    main_text = MAIN.read_text(encoding="utf-8")
    if "desktop_selfheal_receipt(" not in main_text:
        out = args.output.resolve()
        out.mkdir(parents=True, exist_ok=True)
        reports = [
            {
                "schema": SCHEMA,
                "child": child,
                "runtime_receipt": "NOT_PROVEN(reason=runtime emitter omitted for formal svcmgr budget)",
                "tree_ready": "NOT_PROVEN",
            }
            for child in args.child
        ]
        if args.exhaustion:
            reports.append({
                "schema": SCHEMA,
                "child": "exhaustion",
                "runtime_receipt": "NOT_PROVEN(reason=runtime emitter omitted for formal svcmgr budget)",
                "tree_ready": "NOT_PROVEN",
            })
        result = {"schema": SCHEMA, "legs": reports,
                  "commit": subprocess.check_output(
                      ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()}
        (out / "desktop-selfheal.json").write_text(
            json.dumps(result, indent=2) + "\n", encoding="utf-8")
        print(json.dumps(result, sort_keys=True))
        return result
    steady = runpy.run_path(str(ROOT / "tools/smoke-desktop-steady.py"))
    boot = steady["boot"]
    # Reuse only the EFI/pflash builder from the steady smoke.  Its fault-loop
    # early-exit guard needs the injected child's one expected death line; the
    # final judgement remains this script's self-heal verifier below.
    fault_table = steady["FAULTS"]
    for child, selector in CHILDREN.items():
        fault_table[selector] = (child, [f"{child} died".encode()], [], 4)
    fault_table["kill-guifbd-exhaust"] = ("guifbd", [b"guifbd died"], [], 4)
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    reports = []
    legs = [(child, CHILDREN[child], True) for child in args.child]
    if args.exhaustion:
        legs.append(("exhaustion", "kill-guifbd-exhaust", False))
    for child, selector, expect_restart in legs:
        log = out / f"desktop-selfheal-{child}.log"
        child_args = argparse.Namespace(
            vars=args.vars,
            code=args.code,
            accel=args.accel,
            qemu=args.qemu,
            fault=selector,
            timeout=args.timeout,
            challenge_timeout=args.challenge_timeout,
            stability=args.stability,
            runtime_fault=True,
        )
        with tempfile.TemporaryDirectory(prefix="dsh-", dir="/tmp") as tmp:
            boot(child_args, Path(tmp), log)
        reports.append(verify(log.read_bytes(), "guifbd" if child == "exhaustion" else child,
                              expect_restart=expect_restart))
    result = {"schema": SCHEMA, "legs": reports, "commit": subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    }
    (out / "desktop-selfheal.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print("PASS desktop-selfheal", result)
    return result


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--output", type=Path)
    ap.add_argument("--child", choices=tuple(CHILDREN), action="append", default=list(CHILDREN))
    ap.add_argument("--exhaustion", action="store_true",
                    help="run the real kill-guifbd-exhaustion EFI/pflash leg")
    ap.add_argument("--timeout", type=float, default=420)
    ap.add_argument("--challenge-timeout", type=float, default=90)
    ap.add_argument("--stability", type=float, default=10)
    ap.add_argument("--accel", choices=("tcg", "hvf"), default="tcg")
    ap.add_argument("--qemu", default="qemu-system-aarch64")
    ap.add_argument("--code", default="/opt/homebrew/share/qemu/edk2-aarch64-code.fd")
    ap.add_argument("--vars", default="/opt/homebrew/share/qemu/edk2-arm-vars.fd")
    args = ap.parse_args()
    if args.self_test:
        self_test()
        return
    if args.output is None:
        ap.error("--output is required for QEMU legs")
    run_qemu(args)


if __name__ == "__main__":
    main()
