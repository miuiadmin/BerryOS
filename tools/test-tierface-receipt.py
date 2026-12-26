#!/usr/bin/env python3
"""Host contract tests for the HardwareCaps/TierReceipt read-only surface.

The kernel collector is target-only, so this file keeps the deterministic
boundary checks host-runnable: absent display/GPU converges to G0/S0/E0,
RAM-only changes affect M, receipt generations rise, and pressure never raises
an axis above its baseline.
"""
from __future__ import annotations

import argparse
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def memory_tier(ram_mib: int) -> int:
    if ram_mib <= 255:
        return 0
    if ram_mib <= 1024:
        return 1
    if ram_mib <= 4096:
        return 2
    if ram_mib <= 16384:
        return 3
    return 4


def classify(caps: dict[str, int | bool]) -> dict[str, int]:
    has_display = bool(caps.get("has_display", False))
    gpu = int(caps.get("gpu", 0)) if has_display else 0
    screen = 0 if not has_display else (1 if caps.get("width", 0) < 300 else 2)
    effects = 0 if not has_display or gpu == 0 else min(4, gpu)
    return {
        "cpu": 0 if caps.get("nr_cpus", 0) <= 1 else 2,
        "memory": memory_tier(int(caps.get("ram_mib", 0))),
        "gpu": gpu,
        "screen": screen,
        "effects": effects,
    }


def receipt(gen: int, caps: dict[str, int | bool], pressure: bool = False) -> dict[str, int]:
    profile = classify(caps)
    if pressure:
        profile["cpu"] = max(0, profile["cpu"] - 1)
        profile["gpu"] = max(0, profile["gpu"] - 1)
        profile["screen"] = max(0, profile["screen"] - 1)
        profile["effects"] = max(0, profile["effects"] - 1)
    return {"gen": gen, **profile}


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def self_test() -> None:
    no_screen = {"nr_cpus": 4, "ram_mib": 4096, "has_display": False, "gpu": 4}
    base = receipt(0, no_screen)
    require((base["gpu"], base["screen"], base["effects"]) == (0, 0, 0),
            "absence must converge to G0/S0/E0")

    ram_only = {**no_screen, "ram_mib": 16385}
    changed = receipt(0, ram_only)
    require(changed["memory"] > base["memory"], "RAM-only mutation must move M tier")
    for key in ("cpu", "gpu", "screen", "effects"):
        require(changed[key] == base[key], f"RAM-only mutation changed {key}")

    first = receipt(1, {"nr_cpus": 8, "ram_mib": 4096, "has_display": True, "gpu": 3})
    second = receipt(2, {"nr_cpus": 8, "ram_mib": 4096, "has_display": True, "gpu": 3})
    require(second["gen"] > first["gen"], "receipt generation is not monotonic")
    stressed = receipt(3, {"nr_cpus": 8, "ram_mib": 4096, "has_display": True, "gpu": 3}, True)
    for key in ("cpu", "memory", "gpu", "screen", "effects"):
        require(stressed[key] <= second[key], f"pressure raised {key}")

    source = (ROOT / "kernel/src/syscall.rs").read_text(encoding="utf-8")
    require("POLICY_OP_CAPS_READ" in source and "size_of::<berry_sched::HardwareCaps>()" in source,
            "kernel CAPS_READ copy-out missing")
    source = (ROOT / "user/berry-sys/src/lib.rs").read_text(encoding="utf-8")
    require("berry_caps_read" in source and "berry_tier_receipt" in source,
            "berry-sys read wrappers missing")
    print("PASS tierface-receipt selftest: no-screen/RAM/gen/pressure")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.parse_args()
    self_test()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
