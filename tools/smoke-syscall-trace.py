#!/usr/bin/env python3
"""QEMU follow-up leg for syscall trace v1 (intentionally NOT_RUN here).

Planned assertions for the kernel-side slice:

* boot a kernel with the independent syscall-trace ring enabled and collect a
  receipt through the future `/svc/trace`/traced export;
* issue a fixed syscall sequence under QEMU ``-icount`` and assert record
  sequence order, stable task/pid, scalar fields, redacted hash fields, and
  return/errno/vct/duration values;
* repeat with ``trace=off`` and assert an exact zero-event receipt;
* overfill the bounded ring and assert ``dropped > 0`` and an explicit
  ``seq_gap``; mutate a predicate, record, and trailing byte and assert the
  host verifier rejects each complete frame.

Guest kernel producer/ring, export service, and QEMU timing are outside slice
5.2's host half.  Running this placeholder therefore reports ``NOT_RUN``
rather than pretending to have produced guest evidence.
"""
from __future__ import annotations

import json


def main() -> int:
    print(json.dumps({
        "schema": "berry.syscall-trace.smoke.v1",
        "status": "NOT_RUN",
        "reason": "kernel ring and QEMU leg are follow-up work for slice 5.2",
        "assertions": [
            "icount receipt ordering",
            "trace=off zero events",
            "overflow dropped and seq_gap",
            "predicate/record/trailing rejection",
        ],
    }, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
