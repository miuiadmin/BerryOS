#!/usr/bin/env python3
"""Host-only mutation contract for the Watch CPIO package gate."""
from __future__ import annotations

import json
import sys

from watch_cpio_package import CORE_ANCHORS, check_watch_cpio_package

REG = 0o100755
LINK = 0o120777


def good_entries():
    return [(name, REG, b"payload") for name in CORE_ANCHORS] + [
        (b"bin/echo", LINK, b""),
        (b"etc/version", REG, b"0.2.1-beta.13\n"),
    ]


def reject(label, entries):
    try:
        check_watch_cpio_package(entries)
    except (AssertionError, ValueError, TypeError):
        return
    raise AssertionError(f"mutation not rejected: {label}")


def self_test():
    receipt = check_watch_cpio_package(good_entries())
    assert receipt["schema"] == "berry.watch-cpio.v1"
    assert receipt["scope"] == "package-static"
    assert receipt["forbidden_absent"] is True
    assert receipt["gui_ready"] == "NOT_PROVEN"
    assert receipt["off_wakeups"] == "NOT_MEASURED"

    mutations = []
    mutations.append(("missing-core-devmgr", [x for x in good_entries() if x[0] != b"bin/devmgr"]))
    mutations.append(("missing-core-fsmgr", [x for x in good_entries() if x[0] != b"bin/fsmgr"]))
    mutations.append(("missing-core-power", [x for x in good_entries() if x[0] != b"bin/berry-power"]))
    mutations.append(("core-symlink", [(n, LINK if n == b"bin/bsh" else m, d) for n, m, d in good_entries()]))
    mutations.append(("duplicate-member", good_entries() + [(b"bin/bsh", REG, b"duplicate")]))
    mutations.append(("launcher-exact", good_entries() + [(b"bin/berry-launcher", REG, b"x")]))
    mutations.append(("launcher-prefix", good_entries() + [(b"bin/berry-launcher.debug", REG, b"x")]))
    mutations.append(("noto-default", good_entries() + [(b"font/NotoSans-Fallback-Regular.ttf", REG, b"x")]))
    mutations.append(("noto-arabic", good_entries() + [(b"font/NotoSansArabic-Regular.ttf", REG, b"x")]))
    mutations.append(("noto-hebrew", good_entries() + [(b"font/NotoSansHebrew-Regular.ttf", REG, b"x")]))
    mutations.append(("app-bap", good_entries() + [(b"app/X.bap", REG, b"x")]))
    mutations.append(("app-prefix", good_entries() + [(b"app/.hidden", REG, b"x")]))
    mutations.append(("core-nonregular", [(n, LINK if n == b"bin/fsmgr" else m, d) for n, m, d in good_entries()]))
    mutations.append(("core-prefix-spoof", [
        (b"bin/devmgr.old", REG, b"x") if n == b"bin/devmgr" else (n, m, d)
        for n, m, d in good_entries()
    ]))

    for label, entries in mutations:
        reject(label, entries)
    print(json.dumps(receipt, sort_keys=True))
    print(f"watch-cpio-package self-test: {len(mutations)} mutations rejected, baseline green")


def main() -> int:
    self_test()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
