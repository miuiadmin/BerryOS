#!/usr/bin/env python3
"""Desktop crash self-heal: one independent EFI/pflash boot per fault.

The host self-test is deliberately independent from QEMU: it checks the
supervisor source contract and replays four per-child receipts plus a bounded
retry-exhaustion receipt.  Without ``--self-test`` the script reuses the
existing EFI/pflash desktop boot helper and injects ``kill-<child>`` through
the established ``etc/desktop-fault`` selector. ``--child`` restricts the
default four boots; ``--exhaustion`` adds the cap leg, ``--exhaustion-only``
runs it alone. Each boot has its own log and JSON, even on failure.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import re
import runpy
import signal
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MAIN = ROOT / "user/bins/svcmgr/src/main.rs"
TX = ROOT / "user/bins/svcmgr/src/desktop_tx.rs"
READY = ROOT / "user/bins/svcmgr/src/product_ready.rs"
SCHEMA = "berry.desktop-selfheal.v1"
CHILDREN = {
    "guifbd": "kill-guifbd",
    "gui-inputd": "kill-gui-inputd",
    "gui-wmd": "kill-gui-wmd",
    "launcher": "kill-launcher",
}
STEADY = runpy.run_path(str(ROOT / "tools/smoke-desktop-steady.py"))
RETRY_CAP = 3


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def check_source(main_text: str | None = None, tx_text: str | None = None) -> dict:
    main = MAIN.read_text(encoding="utf-8") if main_text is None else main_text
    tx = TX.read_text(encoding="utf-8") if tx_text is None else tx_text
    require("fn desktop_selfheal_supervise(" in main, "missing complete-set supervisor")
    arm = main.split("fn desktop_steady_arm(", 1)[1].split("\n}", 1)[0]
    require("FaultPoint::KILL_GUIFBD_EXHAUST.len()" in arm, "exhaustion selector truncated")
    take = main.split("fn desktop_runtime_fault_take(", 1)[1].split("\n}", 1)[0]
    require(take.index("!desktop_fault_diag()") < take.index("FaultPoint::KillGuifbdExhaust"),
            "exhaustion must require the steady diagnostic gate")
    require("desktop_rt_stop(console, desktop_fault_diag())" in main,
            "crash must reuse the 4.3 ledger stop")
    require("desktop_undo_all(console, &mut tx" in main, "siblings must use the 4.3 reverse undo")
    require("DESKTOP_SELFHEAL_RETRIES" in main and "compare_exchange(3, 4" in main,
            "runtime verdict must have a one-shot sticky latch")
    ready = READY.read_text(encoding="utf-8")
    require("selfheal_unready" in main and "DESKTOP_SELFHEAL" in ready,
            "runtime verdict must reuse the READY_DIAG product renderer")
    require("retry-exhausted" in ready,
            "runtime verdict reason must be stable")
    supervise = main.split("fn desktop_selfheal_supervise(", 1)[1].split("\n}", 1)[0]
    require(f"DESKTOP_SELFHEAL_RETRIES.load(Ordering::Relaxed) < {RETRY_CAP}" in supervise,
            "runtime retry cap drifted")
    require(supervise.index("SIGNAL_TERMINATED") < supervise.index("desktop_rt_stop(")
            < supervise.index("desktop_rt_start(") < supervise.index("desktop_selfheal_receipt(console, child, true)")
            < supervise.index("desktop_selfheal_receipt(console, child, false)"), "supervisor order drifted")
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
        "retry_cap": RETRY_CAP,
        "production_injection": "absent (selector is steady sentinel gated)",
        "runtime_receipt": "NOT_RUN",
        "tree_ready": "NOT_PROVEN", "tree_ok": "NOT_PROVEN",
    }


def runtime_receipt(child: str, restarted: bool = True) -> bytes:
    wire_child = {"gui-inputd": "inputd", "gui-wmd": "wmd"}.get(child, child)
    return (
        f"berry.desktop-selfheal.v1 child={wire_child} detected=1 reaped=1 "
        f"rolled_back=1 restarted={int(restarted)} tree_ready=NOT_PROVEN"
    ).encode()


def teardown(gen: int) -> list[bytes]:
    prefix = STEADY["TX"] + str(gen).encode() + b" "
    frames = []
    for tag in ("launcher", "wmd", "inputd", "guifbd"):
        frames.append(prefix + b"undo " + tag.encode())
        frames.extend(prefix + b"rc " + name.encode() for name in STEADY["RECYCLE"][tag])
    return frames + [prefix + b"stop mask=0x00"]


def sample(child: str, restarted: bool = True) -> bytes:
    """Host-only log to mutate. Never accepted as an alternative wire format."""
    lines = [
        b"READY_DIAG state=READY product=berryos-qemu-rich board=qemu-virt reason=OK "
        b"target=svcmgr cap=svc:base policy=required detail=ok form=desktop "
        b"screen=present gpu=ok appd=present launcher=present net=ok",
        b"WMSUB ok", b"LAUNCH v=1", STEADY["ARMED"]
    ]
    for i, success in enumerate([True] if restarted else [True, True, True, False]):
        lines.extend(teardown(2 * i + 1))
        if success:
            lines.extend([b"WMSUB ok", b"LAUNCH v=1", f"eco: steady: tx gen={2*i+2} ok mask=0x0f".encode()])
        lines.append(runtime_receipt(child, success))
    if not restarted:
        lines.append(
            b"READY_DIAG state=UNREADY product=berryos-qemu-rich board=qemu-virt "
            b"reason=DESKTOP_SELFHEAL target=desktop cap=display:primary "
            b"policy=required detail=retry-exhausted form=desktop screen=absent "
            b"gpu=none appd=absent launcher=absent net=absent"
        )
    return b"\n".join(lines + [STEADY["FLOW_DONE"], b""])


def verify(data: bytes, child: str, expect_restart: bool = True) -> dict:
    require(child in CHILDREN and (expect_restart or child == "guifbd"), "unknown self-heal leg")
    raw = data.replace(b"\r\n", b"\n")
    lines = raw.split(b"\n")
    require(raw.count(STEADY["ARMED"]) == raw.count(STEADY["FLOW_DONE"]) == 1,
            f"{child}: missing or duplicate steady boot boundary")
    armed = raw.index(STEADY["ARMED"])
    require(STEADY["LAUNCH"] in raw[:armed] and STEADY["FLOW_DONE"] in raw[armed:],
            f"{child}: initial launch/steady boundary order")
    # A bare restarted=0 also covers a failed start. Only three distinct,
    # committed restarts followed by a fourth teardown prove retry exhaustion.
    expected = [True] if expect_restart else [True] * RETRY_CAP + [False]
    # UART output from other tasks can prefix a complete receipt line with
    # single-character debug output; the schema tag is the line anchor.
    receipts = [line[line.index(SCHEMA.encode()):] for line in lines if SCHEMA.encode() in line]
    require(receipts == [runtime_receipt(child, ok) for ok in expected],
            f"{child}: unexpected runtime receipts {receipts!r}")
    ready = [line[line.index(b"READY_DIAG state=READY "):] for line in lines
             if b"READY_DIAG state=READY " in line]
    unready = [line[line.index(b"READY_DIAG state=UNREADY "):] for line in lines
               if b"READY_DIAG state=UNREADY " in line]
    # The steady sentinel boot is a wire-receipt smoke shape; boot READY_DIAG
    # is optional there. Exhaustion alone must add exactly one UNREADY verdict.
    require((not expect_restart and len(unready) == 1 or expect_restart and not unready),
            f"{child}: READY/UNREADY verdict count drifted")
    if not expect_restart:
        require(b"reason=DESKTOP_SELFHEAL" in unready[0]
                and b"cap=display:primary" in unready[0]
                and b"policy=required" in unready[0]
                and b"detail=retry-exhausted" in unready[0],
                f"{child}: missing stable exhaustion READY_DIAG reason")
    require(SCHEMA.encode() not in lines[-1], f"{child}: truncated runtime receipt")
    tx = []
    stops = []
    restarts = []
    for n, line in enumerate(lines):
        require(not any(hit != STEADY["DETACH_RECONCILED"] for hit in STEADY["fail_hits"](line)),
                f"{child}: {line[-100:]!r}")
        # UART can prefix a complete tx line with single-character output.
        if STEADY["TX"] in line:
            tx.append((n, line[line.index(STEADY["TX"]):]))
        if SCHEMA.encode() not in line:
            continue
        restarted = expected[len(stops)]
        require(tx, f"{child}: no rollback before receipt")
        last = re.fullmatch(rb"eco: steady: tx gen=(\d+) (.*)", tx[-1][1])
        require(last is not None, f"{child}: malformed tx line")
        gen = int(last[1]) - int(restarted)
        frames = teardown(gen)
        if restarted:
            frames.append(f"eco: steady: tx gen={gen + 1} ok mask=0x0f".encode())
            restarts.append(gen + 1)
        require(gen >= 1 and (not stops or gen > stops[-1] + 1), f"{child}: stale tx gen={gen}")
        require([body for _, body in tx[-len(frames):]] == frames, f"{child}: tx gen={gen} rollback/restart")
        stops.append(gen)
        if expect_restart:
            start = tx[-2][0] + 1
            end = next((i for i in range(n + 1, len(lines)) if STEADY["TX"] in lines[i]), len(lines))
            window = b"\n".join(lines[start:end])
            require(STEADY["LAUNCH"] in window and b"WMSUB ok" in window, f"{child}: new LAUNCH/WMSUB missing")
        tx.clear()
    require(expect_restart or not tx, "unexpected transaction after exhaustion")
    return {
        "schema": SCHEMA,
        "child": child,
        "detected": True,
        "reaped": True,
        "rolled_back": True,
        "restarted": expect_restart,
        "stop_generations": stops, "restart_generations": restarts,
        "receipts": [line.decode() for line in receipts],
        "tree_ok": "NOT_PROVEN", "tree_ready": "NOT_PROVEN",
        "stop_mask": "0x00",
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def self_test() -> None:
    report = check_source()
    rejected = 0
    for leg in [*CHILDREN, "exhaustion"]:
        restart = leg != "exhaustion"
        child = leg if restart else "guifbd"
        good = sample(child, restart)
        verified = verify(good, child, restart)
        require(verified["tree_ready"] == verified["tree_ok"] == "NOT_PROVEN", "semantic overclaim")
        marker = runtime_receipt(child, restart)
        mutations = {
            "missing-receipt": good.replace(marker, b"", 1),
            "suffix": good.replace(marker, marker + b"1", 1),
            "wrong-child": good.replace(b"child=", b"child=wrong-", 1),
            "not-reaped": good.replace(b"reaped=1", b"reaped=0", 1),
            "rollback-zero": good.replace(b"rolled_back=1", b"rolled_back=0", 1),
            "double-receipt": good + marker + b"\n",
            "stale": good.replace(b"gen=2 ok", b"gen=1 ok", 1),
            "live-slot": good.replace(b"stop mask=0x00", b"stop mask=0x01", 1),
            "double-close": good.replace(b"rc input", b"rc wmcli", 1),
            "panic": good + b"KERNEL PANIC\n",
        }
        if restart:
            mutations["only-initial-latch"] = good.replace(b"WMSUB ok\nLAUNCH v=1\neco: steady: tx gen=2", b"eco: steady: tx gen=2")
        else:
            mutations["short-budget"] = good.replace(runtime_receipt(child), b"", 1)
            mutations["post-cap-start"] = good + b"eco: steady: tx gen=8 ok mask=0x0f\n"
            mutations["unready-missing"] = good.replace(
                b"READY_DIAG state=UNREADY", b"READY_DIAG state=READY", 1)
            mutations["unready-duplicate"] = good + good[good.index(b"READY_DIAG state=UNREADY"):good.index(b"READY_DIAG state=UNREADY") + 180]
            mutations["unready-reason"] = good.replace(b"reason=DESKTOP_SELFHEAL", b"reason=PROBE_FAILED", 1)
        for name, mutated in mutations.items():
            try:
                verify(mutated, child, restart)
            except (AssertionError, ValueError):
                rejected += 1
                continue
            raise SystemExit(f"self-test: {leg} mutation {name} was not rejected")
    print(json.dumps({**report, "self_test": "PASS", "legs": 5, "rejected": rejected}, sort_keys=True))


def run_qemu(args: argparse.Namespace) -> dict:
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    summary = out / "desktop-selfheal.json"
    summary.unlink(missing_ok=True)
    result = {"schema": SCHEMA, "legs": [], "commit": STEADY["command"]("git", "rev-parse", "HEAD")}
    legs = [] if args.exhaustion_only else list(args.child or CHILDREN)
    if args.exhaustion or args.exhaustion_only:
        legs.append("exhaustion")
    for leg in legs:
        (out / f"desktop-selfheal-{leg}.json").unlink(missing_ok=True)
        (out / f"desktop-selfheal-{leg}.log").unlink(missing_ok=True)
    for leg in legs:
        restart = leg != "exhaustion"
        child = leg if restart else "guifbd"
        selector = CHILDREN[child] if restart else "kill-guifbd-exhaust"
        log = out / f"desktop-selfheal-{leg}.log"
        report = dict(schema=SCHEMA, leg=leg, child=child, selector=selector, log=log.name,
                      commit=result["commit"], accel=args.accel, timeout=args.timeout,
                      tree_ready="NOT_PROVEN", tree_ok="NOT_PROVEN")
        try:
            check_source()
            boot_args = argparse.Namespace(**vars(args), fault=selector,
                                           runtime_done=lambda data: runtime_receipt(child, restart) + b"\n" in data)
            with tempfile.TemporaryDirectory(prefix="dsh-", dir="/tmp") as tmp:
                report.update(STEADY["boot"](boot_args, Path(tmp), log))
            report.update(verify(log.read_bytes(), child, expect_restart=restart))
            report["runtime_receipt"] = "PASS"
        except (AssertionError, OSError, ValueError, subprocess.CalledProcessError) as exc:
            report.update(runtime_receipt="NOT_PROVEN" if log.exists() else "NOT_RUN",
                          reason=f"{type(exc).__name__}: {exc}")
            if log.exists():
                report["sha256"] = hashlib.sha256(log.read_bytes()).hexdigest()
        log.with_suffix(".json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        result["legs"].append(report)
        print(json.dumps(report, sort_keys=True), flush=True)
    summary.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    return result


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--output", type=Path)
    ap.add_argument("--child", choices=tuple(CHILDREN), action="append")
    cap = ap.add_mutually_exclusive_group()
    cap.add_argument("--exhaustion", action="store_true", help="also run kill-guifbd-exhaust")
    cap.add_argument("--exhaustion-only", action="store_true", help="run only kill-guifbd-exhaust")
    ap.add_argument("--timeout", type=float, default=420)
    ap.add_argument("--challenge-timeout", type=float, default=90)
    ap.add_argument("--stability", type=float, default=10)
    ap.add_argument("--accel", choices=("tcg", "hvf"), default="tcg")
    ap.add_argument("--qemu", default="qemu-system-aarch64")
    ap.add_argument("--code", help="pflash code (default: just AAVMF_CODE)")
    ap.add_argument("--vars", help="pflash vars (default: just AAVMF_VARS)")
    args = ap.parse_args()
    if args.self_test:
        self_test()
        return
    if args.output is None:
        ap.error("--output is required for QEMU legs")
    if args.child and (args.exhaustion_only or len(set(args.child)) != len(args.child)):
        ap.error("use distinct --child values or --exhaustion-only")
    if not math.isfinite(args.timeout) or args.timeout <= 0:
        ap.error("--timeout must be finite and positive")
    for name in ("code", "vars"):
        if getattr(args, name) is None:
            setattr(args, name, subprocess.check_output(
                ["just", "--evaluate", "AAVMF_" + name.upper()], cwd=ROOT, text=True).strip())

    def interrupted(sig, _frame):
        raise SystemExit(128 + sig)  # unwind boot() and terminate QEMU

    for sig in (signal.SIGHUP, signal.SIGTERM):
        signal.signal(sig, interrupted)
    result = run_qemu(args)
    if any(leg["runtime_receipt"] != "PASS" for leg in result["legs"]):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
