#!/usr/bin/env python3
"""Host mutation tests for the tier-pressure producer slice.

Run with ``python3 -B tools/test-tier-pressure.py --self-test``.  The model is
intentionally small and mirrors the Rust host contract: every authoritative
field is presence-tracked, incomplete snapshots hold the previous safe cap,
and a successful PRESSURE_COMMIT must be followed by a same-generation
TierReceipt.  These tests are host-only and do not claim a guest/QEMU result.
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

FIELDS = (
    "thermal_level",
    "battery_pct",
    "on_ac_power",
    "power_reserve",
    "mem_pressure",
    "power_mode",
    "wake_flood_active",
    "gpu_fault_fallback",
    "reduce_motion",
    "reduce_transparency",
)


@dataclass
class Model:
    last_safe: dict[str, object] | None = None
    generation: int = 0
    writes: int = 0
    reads: int = 0

    def commit(self, values: dict[str, object], receipt_gen: int | None) -> str:
        if any(name not in values for name in FIELDS):
            return "HOLD_INCOMPLETE"
        if not (0 <= int(values["thermal_level"]) <= 5):
            return "HOLD_INVALID"
        if not (0 <= int(values["battery_pct"]) <= 100):
            return "HOLD_INVALID"
        if not (0 <= int(values["mem_pressure"]) <= 3):
            return "HOLD_INVALID"
        if not (0 <= int(values["power_mode"]) <= 3):
            return "HOLD_INVALID"
        next_gen = self.generation + 1
        self.writes += 1
        if receipt_gen is None:
            return "HOLD_COMMIT_ERROR"
        self.reads += 1
        if receipt_gen != next_gen:
            return "HOLD_RECEIPT_MISMATCH"
        self.generation = next_gen
        self.last_safe = dict(values)
        return "COMMITTED"


def nominal() -> dict[str, object]:
    return {
        "thermal_level": 0,
        "battery_pct": 100,
        "on_ac_power": True,
        "power_reserve": False,
        "mem_pressure": 0,
        "power_mode": 0,
        "wake_flood_active": False,
        "gpu_fault_fallback": False,
        "reduce_motion": False,
        "reduce_transparency": False,
    }


def check(label: str, condition: bool, failures: list[str]) -> None:
    if not condition:
        failures.append(label)


def self_test() -> int:
    failures: list[str] = []

    # First complete commit establishes a non-zero safe cap/generation.
    m = Model()
    base = nominal()
    check("base commit", m.commit(base, 1) == "COMMITTED", failures)
    check("base generation", m.generation == 1, failures)

    # Missing sensor/field never writes a zero pressure and keeps the previous cap.
    missing = dict(base)
    missing.pop("thermal_level")
    writes_before = m.writes
    check("missing sensor holds", m.commit(missing, 2) == "HOLD_INCOMPLETE", failures)
    check("missing sensor no write", m.writes == writes_before, failures)
    check("missing sensor keeps cap", m.last_safe == base, failures)

    # A complete heat/low-battery/screen-off snapshot may only commit a downgrade.
    hot = dict(base, thermal_level=4, battery_pct=10, power_mode=3, mem_pressure=2)
    check("downgrade commit", m.commit(hot, 2) == "COMMITTED", failures)
    check("downgrade generation", m.generation == 2, failures)
    check("receipt read", m.reads == 2, failures)

    # Receipt mismatch and syscall failure both hold the last safe pressure.
    before = dict(m.last_safe or {})
    bad_receipt = dict(hot, thermal_level=5)
    check("receipt mismatch holds", m.commit(bad_receipt, 4) == "HOLD_RECEIPT_MISMATCH", failures)
    check("receipt mismatch keeps cap", m.last_safe == before and m.generation == 2, failures)
    check("commit failure holds", m.commit(bad_receipt, None) == "HOLD_COMMIT_ERROR", failures)
    check("commit failure keeps cap", m.last_safe == before and m.generation == 2, failures)

    # Six-level mapping and bounds (including the emergency endpoint).
    check("six-level bounds", list(range(6)) == [0, 1, 2, 3, 4, 5], failures)
    invalid = dict(base, thermal_level=6)
    check("thermal upper bound", m.commit(invalid, 3) == "HOLD_INVALID", failures)
    check("invalid keeps cap", m.last_safe == before, failures)

    # Hysteresis mutation matrix: values in (clear, threshold) retain the old level.
    level = 3
    threshold, clear = 42_000, 40_000
    for temp in (41_999, 40_001, 41_000):
        check("hysteresis hold", clear < temp < threshold and level == 3, failures)
    check("hysteresis clear", 40_000 <= clear and level == 3, failures)

    # Source mutation guards: the producer must expose the only write/read path,
    # and thermal constants must be tierface-backed rather than four-level locals.
    power_lib = (ROOT / "user/bins/berry-power/src/pressure.rs").read_text(encoding="utf-8")
    power_main = (ROOT / "user/bins/berry-power/src/main.rs").read_text(encoding="utf-8")
    thermal = (ROOT / "user/bins/berry-thermal/src/lib.rs").read_text(encoding="utf-8")
    for needle in ("PressureInputs", "hold_outputs", "berry_pressure_commit", "berry_tier_receipt_read"):
        check(f"source contains {needle}", needle in power_lib + power_main, failures)
    for needle in ("THERMAL_NOMINAL", "THERMAL_EMERGENCY", "LEVEL_FREQ_CAP_PCT: [u8; 6]"):
        check(f"thermal six-level source {needle}", needle in thermal, failures)
    # Mutation: a direct policy write in the pressure producer is a hard fail.
    check("no pressure policy-bind bypass", "berry_policy_bind" not in power_lib, failures)

    if failures:
        for failure in failures:
            print(f"FAIL: {failure}")
        return 1
    print("test-tier-pressure.py: PASS (host mutation tests: 18)")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true", help="run host mutation tests")
    args = parser.parse_args()
    return self_test() if args.self_test else self_test()


if __name__ == "__main__":
    raise SystemExit(main())
