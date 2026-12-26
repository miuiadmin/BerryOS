#!/usr/bin/env python3
"""TCG debug-gate smoke definition (NOT_RUN in slice 6.2 host half).

When the AArch64 gate is wired, this script will boot the debug fixture and
assert the following byte-level session contract:

* ``qSupported`` advertises ``swbreak+`` and minimal
  ``qXfer:features:read:target.xml``;
* ``Z0`` and ``z0`` are accepted as software-breakpoint record operations;
* ``c`` resumes the stopped thread only for the matching thread+generation;
* ``s`` enables exactly one instruction and the next PC advances once;
* the breakpoint stop is ``T05...swbreak:;`` and the single-step stop is
  ``T05...`` with the PC taken from the 104B ``DebugStopRecord``;
* a bad frame checksum is answered with ``-`` and leaves the stop record;
* a transport disconnect restores ordinary execution while retaining the stop;
* a production boot emits zero debug entry/ready/stop markers.

Kernel follow-up (outside this slice): add the gated hooks in
``arch/aarch64/src/trap.rs``; replace the ktest-only path in
``kernel/src/debug_stub.rs`` with a fw_cfg/debug-gift + UserDebug/Eng gated
server; keep the 104B ``DebugStopRecord`` unchanged; validate thread and
generation on continue/step; leave hardware breakpoints/watchpoints decode-only.
The host state-machine receipt is produced by ``tools/test-rsp-session.py``;
this TCG leg remains explicitly NOT_RUN until those hooks exist.
"""
from __future__ import annotations

import argparse
import json


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output")
    args = parser.parse_args()
    receipt = {
        "schema": "berry.rsp-debug-tcg.v1",
        "status": "NOT_RUN",
        "reason": "AArch64 trap wiring and gated kernel server are follow-up work",
        "output": args.output,
    }
    print(json.dumps(receipt, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
