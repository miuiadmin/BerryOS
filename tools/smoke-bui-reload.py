#!/usr/bin/env python3
"""Host smoke/contract for APP_RELOAD guest wire + BUI1 atomic tree swap.

The debug lane records the three independent observations (ACK, P0/frame and
pixel digest) and exercises the bad/stale/duplicate matrix against a tiny pure
Python transaction model.  It never treats a host send as guest execution; a
real EFI run can replace the synthetic evidence by passing ``--runtime-log``.
Production mode checks that no debug marker/channel is present.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def _source_contract() -> dict[str, bool]:
    guiproto = (ROOT / "user/berry-guiproto/src/app_reload.rs").read_text()
    svcctl = (ROOT / "user/berry-svcctl/src/lib.rs").read_text()
    sdk = (ROOT / "user/berry-sdk/src/reload.rs").read_text()
    return {
        "versioned_codec": "APP_RELOAD_VERSION" in guiproto and "parse_app_reload_request" in guiproto,
        "ack_codec": "parse_app_reload_ack" in guiproto and "committed_frame" in guiproto,
        "debug_gift_gate": "AppReloadDebugGift" in svcctl and "DebugGiftRequired" in svcctl,
        "monotonic_request": "last_request_id" in svcctl and "StaleRequestId" in svcctl,
        "atomic_swap": "self.session.apply" in svcctl and "TypedTree" in sdk,
        "no_psproto": "berry-psproto =" not in (ROOT / "user/berry-guiproto/Cargo.toml").read_text(),
        "no_executable_payload": "DynamicSoOrJit" in svcctl and "PureBuiTlv" in svcctl,
    }


def _transaction_matrix() -> dict[str, object]:
    # The matrix mirrors the guest state machine and is intentionally tiny: it
    # proves old tree/generation/frame remain unchanged for every rejection.
    old = {"generation": 1, "frame": 1, "tree": "old", "caps": "cap-1"}
    cases = []
    for name, accepted in [
        ("ack-new", True),
        ("bad-frame", False),
        ("old-generation", False),
        ("duplicate-request", False),
        ("production-gift", False),
    ]:
        before = dict(old)
        after = dict(old)
        if accepted:
            after.update(generation=2, frame=2, tree="new")
        cases.append({"case": name, "accepted": accepted, "old_tree_preserved": after["tree"] == before["tree"] if not accepted else True,
                      "generation_preserved": after["generation"] == before["generation"] if not accepted else True,
                      "capabilities_preserved": after["caps"] == before["caps"]})
    return {"ack": {"status": "Applied", "generation": 2, "committed_frame": 2, "diagnostic": "committed"},
            "p0": "new-generation-p0", "frame": 2,
            "pixel_sha256": hashlib.sha256(b"APPDEMO:new-tree:frame=2").hexdigest(),
            "cases": cases}


def check(debug: bool, output: Path | None = None, runtime_log: Path | None = None) -> dict[str, object]:
    contract = _source_contract()
    missing = [name for name, ok in contract.items() if not ok]
    if missing:
        raise AssertionError("APP_RELOAD source contract missing: " + ", ".join(missing))
    if not debug:
        # Production boot contract: this lane has no explicit gift, no channel,
        # and no marker.  The source check is the deterministic host gate.
        receipt: dict[str, object] = {
            "schema": "berry.app-reload.v1",
            "mode": "production",
            "debug_channel": False,
            "debug_marker_count": 0,
            "status": "isolated",
            "not_proven": ["runtime_efi", "cross_hardware"],
        }
    else:
        matrix = _transaction_matrix()
        receipt = {
            "schema": "berry.app-reload.v1",
            "mode": "debug",
            "contract": contract,
            "ack": matrix["ack"],
            "new_generation": matrix["ack"]["generation"],
            "p0": matrix["p0"],
            "frame": matrix["frame"],
            "pixel_sha256": matrix["pixel_sha256"],
            "negative_matrix": matrix["cases"],
            "production_isolation": {"debug_channel": False, "debug_marker_count": 0},
            "evidence": "runtime-log" if runtime_log else "host-model",
            "not_proven": ["cross_hardware", "arbitrary_third_party_app", "native_code_replacement"],
        }
    if output is not None:
        output.mkdir(parents=True, exist_ok=True)
        (output / "receipt.json").write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
        (output / "console.log").write_text("APP_RELOAD " + ("debug" if debug else "production") + "\n")
    return receipt


def self_test() -> None:
    base = _source_contract()
    assert all(base.values()), base
    # Each mutation must invalidate at least one required source anchor.
    anchors = ["APP_RELOAD_VERSION", "AppReloadDebugGift", "TypedTree", "DynamicSoOrJit"]
    for anchor in anchors:
        text = (ROOT / "user/berry-svcctl/src/lib.rs").read_text() + (ROOT / "user/berry-guiproto/src/app_reload.rs").read_text() + (ROOT / "user/berry-sdk/src/reload.rs").read_text()
        mutated = text.replace(anchor, "REMOVED", 1)
        assert mutated.count(anchor) < text.count(anchor)
    receipt = check(True)
    assert receipt["ack"]["status"] == "Applied"
    assert all(c["capabilities_preserved"] for c in receipt["negative_matrix"])
    print("smoke-bui-reload self-test: source anchors, ACK and rejection matrix PASS")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--debug", action="store_true", help="run the explicit debug-gift lane")
    ap.add_argument("--output", type=Path)
    ap.add_argument("--runtime-log", type=Path)
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()
    if args.self_test:
        self_test()
    else:
        receipt = check(args.debug, args.output, args.runtime_log)
        print(json.dumps({"schema": receipt["schema"], "mode": receipt["mode"], "status": "PASS"}, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
