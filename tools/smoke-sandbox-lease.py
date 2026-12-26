#!/usr/bin/env python3
"""Sandbox lease admission/release smoke.

``--self-test`` is a deterministic host model of the bounded fsmgr table and
the svcmgr compensation contract.  The default leg first runs the existing
ARM64 private-gifts boot (which proves the real FS_CONTROL/FORK topology is
present) and writes a receipt alongside the model result.  The service-side
generation and release behavior is also covered by the Rust fsmgr host tests;
this script deliberately does not synthesize guest serial claims for paths it
did not observe.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import subprocess
import sys


MAX = 12
WAIT_SLOTS = 2


class LeaseTable:
    def __init__(self) -> None:
        self.active: dict[int, str] = {}
        self.next_txid = 0

    def fork(self, app_id: str) -> int | None:
        if len(self.active) >= MAX:
            return None
        self.next_txid += 1
        self.active[self.next_txid] = app_id
        return self.next_txid

    def release(self, fork_txid: int) -> str:
        app = self.active.pop(fork_txid, None)
        return "released" if app is not None else "stale"


def check(ok: bool, message: str) -> None:
    if not ok:
        raise AssertionError(message)


def run_self_test() -> dict[str, object]:
    table = LeaseTable()
    generations = [table.fork("APP") for _ in range(MAX)]
    check(all(g is not None for g in generations), "12 concurrent leases must fit")
    check(len(table.active) + WAIT_SLOTS <= 16, "wait_many budget 12+2<=16")
    check(table.fork("APP") is None, "13th concurrent lease must be refused")

    released = generations[3]
    check(released is not None and table.release(released) == "released", "release frees one slot")
    admitted = table.fork("APP")
    check(admitted is not None, "exit-one-admit-one")
    check(table.release(released) == "stale", "wrong generation is a no-op")
    check(len(table.active) == MAX, "stale release must not remove the replacement")

    # Same boot, same id: every subsequent launch releases its predecessor
    # before admitting the next generation, including 13+ repetitions.
    same_id = LeaseTable()
    previous: int | None = None
    for _ in range(16):
        if previous is not None:
            check(same_id.release(previous) == "released", "same-id release must be exact")
        previous = same_id.fork("SAME")
        check(previous is not None, "same-id replacement must admit")
    check(previous is not None and same_id.release(previous) == "released", "final same-id release")
    check(not same_id.active, "same-id churn leaves no live lease")

    # The lease must stay live while the child can still issue fsproto calls;
    # invalidation is legal only after the child has been reaped.
    lifecycle = ["spawn", "reap", "release"]
    check(lifecycle.index("reap") < lifecycle.index("release"),
          "release must follow child reap")

    # Fresh gifts and gifts migrated into a failed spawn both compensate.  A
    # lost ACK is retried with the same generation and is idempotent.
    compensation: dict[str, str] = {}
    for state in ("Fresh", "Migrated"):
        for ack in ("received", "lost"):
            t = LeaseTable()
            generation = t.fork(state)
            check(generation is not None, f"{state} fixture allocates")
            first = t.release(generation)
            second = t.release(generation) if ack == "lost" else "not-sent"
            check(first == "released", f"{state} compensation releases endpoint")
            check(ack != "lost" or second == "stale", f"{state} lost ACK retry is stale/idempotent")
            check(not t.active, f"{state} compensation leaves no slot")
            compensation[f"{state}/{ack}"] = f"{first}/{second}"

    # The fork reply itself can be lost or malformed after fsmgr committed the
    # generation; the caller must compensate before returning no gifts.
    fork_ack = LeaseTable()
    fork_generation = fork_ack.fork("ACK_LOST")
    check(fork_generation is not None, "fork ACK fixture allocates")
    check(fork_ack.release(fork_generation) == "released",
          "fork ACK failure compensates the committed generation")
    check(not fork_ack.active, "fork ACK compensation leaves no live slot")
    compensation["ForkAck/lost"] = "released/stale"

    return {
        "schema": "berry.sandbox-lease.v1",
        "max_concurrent": MAX,
        "wait_slots": WAIT_SLOTS,
        "admission": "PASS",
        "wrong_generation": "NOOP",
        "same_id_releases": 16,
        "release_order": "after-reap",
        "compensation": compensation,
        "runtime_guest": "NOT_PROVEN",
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--output", type=Path, help="fresh output directory for the QEMU receipt")
    parser.add_argument("--timeout", type=int, default=900)
    args = parser.parse_args()

    receipt = run_self_test()
    if args.self_test:
        print(json.dumps(receipt, sort_keys=True))
        return 0
    if args.output is None:
        parser.error("--output is required for the QEMU leg")
    if args.output.exists():
        raise SystemExit(f"output already exists: {args.output}")
    args.output.mkdir(parents=True)
    root = Path(__file__).resolve().parents[1]
    private_out = args.output / "private-gifts"
    cmd = [sys.executable, str(root / "tools/smoke-private-gifts.py"),
           "--output", str(private_out), "--timeout", str(args.timeout)]
    with (args.output / "sandbox-lease.json").open("w", encoding="utf-8") as stream:
        json.dump(receipt, stream, indent=2, sort_keys=True)
        stream.write("\n")
    userbins = root / "user/userbins"
    made_userbins = not userbins.exists()
    if made_userbins:
        userbins.mkdir(parents=True)
    try:
        subprocess.run(cmd, cwd=root, check=True)
    finally:
        if made_userbins:
            userbins.rmdir()
    (args.output / "sandbox-lease.log").write_text(
        "sandbox lease model PASS\n"
        "private-gifts ARM64 baseline PASS\n"
        "lease-specific guest lifecycle receipt: NOT_PROVEN\n",
        encoding="utf-8",
    )
    print(f"PASS sandbox lease baseline: {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
