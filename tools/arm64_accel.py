#!/usr/bin/env python3
"""One accelerator policy for local ARM64 QEMU legs.

The local policy is deliberately small and shared by the Python smoke tools and
the just recipes:

* ``auto`` selects HVF on Darwin/arm64, KVM on Linux/arm64 when ``/dev/kvm`` is
  present, and TCG everywhere else.
* CI keeps its existing deterministic TCG leg (``CI=true`` makes ``auto`` pick
  TCG).  ``--accel tcg`` and ``BERRY_ACCEL=tcg`` always remain explicit.
* A default HVF attempt may retry once with TCG.  The retry reason and per-leg
  wall time are returned as receipt fields; an explicit ``--accel hvf`` stays
  strict and surfaces its failure.
* The existing ``opt/berry/accel`` fw_cfg key is injected for hardware
  accelerators.  TCG intentionally keeps the key absent: the guest uses key
  presence to distinguish hardware acceleration and runs the full FPSR test.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import os
import platform
import subprocess
import sys
import time
from typing import Callable, Generic, Iterable, TypeVar


ACCELS = ("auto", "hvf", "tcg", "kvm")
ACCEL_KEY = "opt/berry/accel"
T = TypeVar("T")


def _truthy(value: str | None) -> bool:
    return (value or "").strip().lower() in {"1", "true", "yes", "on"}


def _env_request(requested: str | None) -> tuple[str, str]:
    value = (requested or "auto").strip().lower()
    if value == "auto":
        for name in ("BERRY_ACCEL", "ACCEL"):
            candidate = os.environ.get(name)
            if candidate:
                return candidate.strip().lower(), f"{name}={candidate}"
    return value, "cli"


def _host_default() -> str:
    system = platform.system()
    machine = platform.machine().lower()
    if _truthy(os.environ.get("CI")):
        return "tcg"
    if system == "Darwin" and machine in {"arm64", "aarch64"}:
        return "hvf"
    if system == "Linux" and machine in {"arm64", "aarch64"} and os.path.exists("/dev/kvm"):
        return "kvm"
    return "tcg"


@dataclass(frozen=True)
class AccelPlan:
    requested: str
    source: str
    selected: str
    candidates: tuple[str, ...]
    fallback_allowed: bool
    reason: str = ""

    def receipt(self) -> dict[str, object]:
        receipt = {
            "accel_requested": self.requested,
            "accel_source": self.source,
            "accel_default": self.selected,
            "accel_candidates": list(self.candidates),
        }
        if self.reason:
            receipt["accel_reason"] = self.reason
        return receipt


def plan(requested: str | None = None, *, needs_icount: bool = False) -> AccelPlan:
    value, source = _env_request(requested)
    if value not in ACCELS:
        raise ValueError(f"unknown ARM64 accelerator {value!r}; choose auto, hvf, tcg, or kvm")
    if needs_icount:
        # QEMU rejects -icount together with HVF/KVM.  Select TCG before the
        # attempt callback runs so an auto leg never launches a doomed HVF VM.
        return AccelPlan(value, source, "tcg", ("tcg",), False, "icount")
    selected = _host_default() if value == "auto" else value
    # A literal --accel hvf is a diagnostic request and must stay strict.  Auto
    # and an environment-selected default can recover to TCG when HVF is absent
    # or the first boot fails.
    literal_hvf = (requested or "auto").strip().lower() == "hvf"
    fallback_allowed = selected == "hvf" and not literal_hvf
    candidates = (selected, "tcg") if fallback_allowed else (selected,)
    return AccelPlan(value, source, selected, candidates, fallback_allowed)


def resolve(requested: str | None = None, *, needs_icount: bool = False) -> str:
    """Resolve the actual first accelerator without spawning QEMU."""

    return plan(requested, needs_icount=needs_icount).selected


def _remove_pair(argv: list[str], option: str) -> None:
    while option in argv:
        index = argv.index(option)
        del argv[index : min(index + 2, len(argv))]


def _remove_accel_fwcfg(argv: list[str]) -> None:
    index = 0
    while index < len(argv):
        if argv[index] == "-fw_cfg" and index + 1 < len(argv):
            if argv[index + 1].startswith(f"name={ACCEL_KEY},"):
                del argv[index : index + 2]
                continue
        index += 1


def configure(argv: Iterable[str], accelerator: str) -> list[str]:
    """Return an argv with one CPU/accelerator pair and the shared fw_cfg key.

    This is safe to call on a command produced by ``gui8-smoke.py`` or on a
    direct ``-kernel`` command: any prior ``-cpu``/``-accel`` pair and stale
    accel fw_cfg entry are removed before the canonical pair is appended.
    """

    actual = accelerator.strip().lower()
    if actual not in {"hvf", "tcg", "kvm", "whpx"}:
        raise ValueError(f"invalid resolved accelerator {accelerator!r}")
    command = list(argv)
    _remove_pair(command, "-accel")
    _remove_pair(command, "-cpu")
    _remove_accel_fwcfg(command)
    command.extend(("-cpu", "host" if actual != "tcg" else "cortex-a72"))
    command.extend(("-accel", actual))
    if actual != "tcg":
        command.extend(("-fw_cfg", f"name={ACCEL_KEY},string={actual}"))
    return command


def accel_fwcfg(accelerator: str) -> list[str]:
    """Return the exact shared fw_cfg argv fragment for one accelerator."""

    actual = accelerator.strip().lower()
    return [] if actual == "tcg" else ["-fw_cfg", f"name={ACCEL_KEY},string={actual}"]


@dataclass
class Attempt:
    accelerator: str
    status: str
    wall_seconds: float
    reason: str = ""

    def json(self) -> dict[str, object]:
        result: dict[str, object] = {
            "accelerator": self.accelerator,
            "status": self.status,
            "wall_seconds": round(self.wall_seconds, 3),
        }
        if self.reason:
            result["reason"] = self.reason
        return result


def _reason(exc: BaseException) -> str:
    text = str(exc).strip().replace("\n", " ")
    if len(text) > 400:
        text = text[-400:]
    return f"{type(exc).__name__}: {text}" if text else type(exc).__name__


def with_fallback(
    requested: str | None,
    attempt: Callable[[str], T],
    *,
    needs_icount: bool = False,
) -> tuple[T, dict[str, object]]:
    """Run an ARM64 leg, retrying the default HVF attempt with TCG once.

    ``attempt`` owns process cleanup and log capture.  It receives the actual
    accelerator, so a retry rebuilds the full command and can clear a failed
    serial log before booting.  The returned receipt is suitable for merging
    into an existing JSON receipt.
    """

    selected = plan(requested, needs_icount=needs_icount)
    attempts: list[Attempt] = []
    started_all = time.monotonic()
    for index, accelerator in enumerate(selected.candidates):
        started = time.monotonic()
        try:
            value = attempt(accelerator)
        except Exception as exc:
            elapsed = time.monotonic() - started
            reason = _reason(exc)
            attempts.append(Attempt(accelerator, "FAIL", elapsed, reason))
            if index + 1 >= len(selected.candidates):
                raise
            print(
                f"arm64-accel: {accelerator} boot failed; retrying tcg ({reason})",
                file=sys.stderr,
            )
            continue
        elapsed = time.monotonic() - started
        attempts.append(Attempt(accelerator, "PASS", elapsed))
        receipt = selected.receipt()
        receipt.update(
            {
                "accel": accelerator,
                "accel_attempts": [entry.json() for entry in attempts],
                "accel_fallback": len(attempts) > 1,
                "accel_wall_seconds": round(time.monotonic() - started_all, 3),
            }
        )
        if len(attempts) > 1:
            receipt["accel_fallback_reason"] = attempts[0].reason
        return value, receipt
    raise AssertionError("accelerator candidate list was empty")


def _self_test() -> None:
    assert configure(["qemu-system-aarch64", "-cpu", "cortex-a72", "-accel", "tcg"], "hvf")[-6:] == [
        "-cpu", "host", "-accel", "hvf", "-fw_cfg", "name=opt/berry/accel,string=hvf"
    ]
    assert configure(
        ["qemu-system-aarch64", "-cpu", "host", "-accel", "hvf", "-fw_cfg", "name=opt/berry/accel,string=hvf"],
        "tcg",
    )[-4:] == ["-cpu", "cortex-a72", "-accel", "tcg"]
    assert accel_fwcfg("tcg") == []
    assert accel_fwcfg("hvf") == ["-fw_cfg", "name=opt/berry/accel,string=hvf"]
    original = os.environ.get("CI")
    os.environ["CI"] = "true"
    try:
        assert plan("auto").selected == "tcg"
    finally:
        if original is None:
            os.environ.pop("CI", None)
        else:
            os.environ["CI"] = original
    result, receipt = with_fallback("tcg", lambda actual: actual)
    assert result == "tcg" and receipt["accel"] == "tcg"
    previous = os.environ.get("BERRY_ACCEL")
    os.environ["BERRY_ACCEL"] = "hvf"
    try:
        def synthetic_boot(actual: str) -> str:
            if actual == "hvf":
                raise RuntimeError("synthetic HVF unavailable")
            return actual

        result, receipt = with_fallback("auto", synthetic_boot)
        assert result == "tcg"
        assert receipt["accel_fallback"] is True
        assert receipt["accel"] == "tcg"
        assert len(receipt["accel_attempts"]) == 2
    finally:
        if previous is None:
            os.environ.pop("BERRY_ACCEL", None)
        else:
            os.environ["BERRY_ACCEL"] = previous
    result, receipt = with_fallback("auto", lambda actual: actual, needs_icount=True)
    assert result == "tcg"
    assert receipt["accel"] == "tcg"
    assert receipt["accel_reason"] == "icount"
    assert receipt["accel_attempts"] == [{"accelerator": "tcg", "status": "PASS", "wall_seconds": 0.0}]
    print("arm64_accel self-test PASS")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--resolve", choices=ACCELS)
    args = parser.parse_args()
    if args.self_test:
        _self_test()
        return 0
    if args.resolve:
        print(resolve(args.resolve))
        return 0
    parser.error("choose --self-test or --resolve")
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
