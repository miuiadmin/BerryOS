#!/usr/bin/env python3
"""One accelerator policy for local ARM64 QEMU legs.

The local policy is deliberately small and shared by the Python smoke tools and
the just recipes:

* ``auto`` selects HVF on Darwin/arm64, KVM on Linux/arm64 when ``/dev/kvm`` is
  present, and TCG everywhere else.
* CI keeps its existing deterministic TCG leg (``CI=true`` makes ``auto`` pick
  TCG).  ``--accel tcg`` and ``BERRY_ACCEL=tcg`` always remain explicit.
* A default HVF attempt may retry once with TCG, and only when QEMU itself
  could not run it (``BackendUnavailable``, see ``require_running``) or the
  leg's own boot window expired (``BootTimeout``).  A guest verdict — PANIC,
  contract/sysinfo mismatch, any other exception — propagates unchanged so the
  fallback can never hide it.  The retry reason and per-leg wall time are
  returned as receipt fields; an explicit ``--accel hvf`` stays strict.
* The existing ``opt/berry/accel`` fw_cfg key is injected for hardware
  accelerators.  TCG intentionally keeps the key absent: the guest uses key
  presence to distinguish hardware acceleration and runs the full FPSR test.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import os
from pathlib import Path
import platform
import sys
import tempfile
import time
from typing import Callable, Iterable, TypeVar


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


class BootTimeout(TimeoutError):
    """Only a deliberate boot deadline, never a socket or guest-command timeout."""


class BackendUnavailable(RuntimeError):
    """QEMU itself could not run the VM on the selected accelerator.

    Raised by ``require_running`` when QEMU exits with a non-zero status; this
    and the leg's ``BootTimeout`` are the only failures ``with_fallback`` may
    retry with the next candidate.
    """


def require_running(vm, log) -> None:
    """Fail unless ``vm`` (a ``Popen``) is still running.

    The legs boot QEMU with ``-no-reboot``, so a guest reset or power-off ends
    the process with status 0: that is the guest's own verdict (``ValueError``,
    never retried).  Any other exit status is QEMU failing on its own — the
    selected backend missing, firmware or image unreadable — and is the one
    explicit ``BackendUnavailable`` signal for an auto HVF→TCG retry.
    """

    code = vm.poll()
    if code is None:
        return
    if code == 0:
        raise ValueError(f"QEMU exited by guest request (rc=0): {log}")
    raise BackendUnavailable(f"QEMU exited rc={code} on its own (no guest shutdown): {log}")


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
    serial_log: Path | None = None,
    keep_directory: bool = False,
) -> tuple[T, dict[str, object]]:
    """Run an ARM64 leg, retrying the default HVF attempt with TCG once.

    ``attempt`` owns process cleanup and log capture.  It receives the actual
    accelerator, so a retry rebuilds the full command and keeps the failed
    attempt's log beside its own.  Only ``BackendUnavailable`` (QEMU could not
    run the VM) and ``BootTimeout`` (the leg's boot window expired with no
    guest verdict on serial) move on to the next candidate; every other
    exception is re-raised from the first attempt.  The returned receipt is
    suitable for merging into an existing JSON receipt.
    """

    selected = plan(requested, needs_icount=needs_icount)
    attempts: list[Attempt] = []
    started_all = time.monotonic()
    for index, accelerator in enumerate(selected.candidates):
        started = time.monotonic()
        try:
            value = attempt(accelerator)
        except (BackendUnavailable, BootTimeout) as exc:
            elapsed = time.monotonic() - started
            reason = _reason(exc)
            attempts.append(Attempt(accelerator, "FAIL", elapsed, reason))
            if index + 1 >= len(selected.candidates):
                raise
            if serial_log is not None and serial_log.is_file():
                # Read after the caller has stopped QEMU. A timeout waiting
                # for a later test action is not an accelerator boot failure.
                serial = serial_log.read_bytes()
                if any(m in serial for m in (b'KERNEL PANIC', b'EXC panic', b'LAUNCH ok',
                                              b'READY_DIAG ', b'bsh> ')):
                    raise
                if not keep_directory:
                    # The product-ready leg moves its entire attempt directory;
                    # the other legs reuse a log path in the same directory.
                    saved = serial_log.with_suffix(f'.failed-{accelerator}.log')
                    if saved.exists() or saved.is_symlink():
                        raise FileExistsError(f'previous failed attempt retained: {saved}') from exc
                    serial_log.rename(saved)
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


class _FakeVm:
    """Minimal ``Popen`` stand-in for ``require_running``."""

    def __init__(self, returncode):
        self.returncode = returncode

    def poll(self):
        return self.returncode


class _Env:
    """Temporarily set environment variables (``None`` removes them)."""

    def __init__(self, **values):
        self.values = values
        self.saved = {}

    def __enter__(self):
        for name, value in self.values.items():
            self.saved[name] = os.environ.get(name)
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
        return self

    def __exit__(self, *_exc):
        for name, value in self.saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value


def _raises(exc_type, thunk):
    try:
        thunk()
    except exc_type as exc:
        return exc
    raise AssertionError(f"{exc_type.__name__} not raised")


def _self_test() -> None:
    keys = ("CI", "BERRY_ACCEL", "ACCEL")
    environ_before = {name: os.environ.get(name) for name in keys}
    assert configure(["qemu-system-aarch64", "-cpu", "cortex-a72", "-accel", "tcg"], "hvf")[-6:] == [
        "-cpu", "host", "-accel", "hvf", "-fw_cfg", "name=opt/berry/accel,string=hvf"
    ]
    assert configure(
        ["qemu-system-aarch64", "-cpu", "host", "-accel", "hvf", "-fw_cfg", "name=opt/berry/accel,string=hvf"],
        "tcg",
    )[-4:] == ["-cpu", "cortex-a72", "-accel", "tcg"]
    assert accel_fwcfg("tcg") == []
    assert accel_fwcfg("hvf") == ["-fw_cfg", "name=opt/berry/accel,string=hvf"]
    result, receipt = with_fallback("tcg", lambda actual: actual)
    assert result == "tcg" and receipt["accel"] == "tcg"

    # An early QEMU exit: status 0 (-no-reboot guest reset/off) is the guest's
    # own verdict; any other status is the one backend-unavailable signal.
    require_running(_FakeVm(None), "serial.log")
    assert "serial.log" in str(_raises(ValueError, lambda: require_running(_FakeVm(0), "serial.log")))
    for code in (1, -9):
        error = _raises(BackendUnavailable, lambda code=code: require_running(_FakeVm(code), "serial.log"))
        assert f"rc={code}" in str(error) and "serial.log" in str(error)

    # Only the backend or the boot window retries TCG.  A guest verdict, a
    # contract/sysinfo mismatch or any other error propagates from attempt one.
    seen = []

    def unavailable(actual):
        seen.append(actual)
        if actual == "hvf":
            raise BackendUnavailable("QEMU exited rc=1 on its own")
        return actual

    def slow(actual):
        seen.append(actual)
        if actual == "hvf":
            raise BootTimeout("missing bsh prompt before 'sysinfo'")
        return actual

    def guest_verdict(actual):
        seen.append(actual)
        raise ValueError("KERNEL PANIC / bsh sysinfo differs from plan/stamp")

    def contract(actual):
        seen.append(actual)
        raise AssertionError("sequence mismatch")

    with _Env(BERRY_ACCEL="hvf"):
        result, receipt = with_fallback("auto", unavailable)
        assert result == "tcg" and receipt["accel"] == "tcg"
        assert receipt["accel_fallback"] is True and receipt["accel_source"] == "BERRY_ACCEL=hvf"
        assert receipt["accel_fallback_reason"].startswith("BackendUnavailable: ")
        assert [(a["accelerator"], a["status"]) for a in receipt["accel_attempts"]] == [("hvf", "FAIL"), ("tcg", "PASS")]
        seen.clear()
        result, receipt = with_fallback("auto", slow)
        assert result == "tcg" and receipt["accel_fallback_reason"].startswith("BootTimeout: ")
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / 'boot.log'
            for marker in (b'KERNEL PANIC', b'EXC panic', b'LAUNCH ok', b'READY_DIAG state=UNREADY', b'bsh> '):
                seen.clear()
                log.write_bytes(marker)
                _raises(BootTimeout, lambda: with_fallback('auto', slow, serial_log=log))
                assert seen == ['hvf'] and log.read_bytes() == marker
            log.write_bytes(b'firmware')
            assert with_fallback('auto', slow, serial_log=log)[0] == 'tcg'
            assert not log.exists() and (log.parent / 'boot.failed-hvf.log').read_bytes() == b'firmware'

        def timed_socket(actual):
            seen.append(actual)
            raise TimeoutError('socket operation')

        seen.clear()
        _raises(TimeoutError, lambda: with_fallback('auto', timed_socket))
        assert seen == ['hvf']
        for thunk in (guest_verdict, contract):
            seen.clear()
            _raises((ValueError, AssertionError), lambda: with_fallback("auto", thunk))
            assert seen == ["hvf"], "a guest verdict must not start a TCG attempt"
        seen.clear()
        _raises(BackendUnavailable, lambda: with_fallback("hvf", unavailable))
        _raises(TimeoutError, lambda: with_fallback("hvf", slow))
        assert seen == ["hvf", "hvf"], "explicit --accel hvf must stay strict"

    # Environment: CI pins a pure auto to TCG with nothing to fall back from;
    # an explicit BERRY_ACCEL/ACCEL request still wins; -icount always boots TCG.
    with _Env(CI="true", BERRY_ACCEL=None, ACCEL=None):
        pinned = plan("auto")
        assert (pinned.selected, pinned.candidates, pinned.fallback_allowed) == ("tcg", ("tcg",), False)
        with _Env(BERRY_ACCEL="hvf"):
            explicit = plan("auto")
            assert (explicit.selected, explicit.source, explicit.candidates) == ("hvf", "BERRY_ACCEL=hvf", ("hvf", "tcg"))
            assert plan("hvf").fallback_allowed is False
        with _Env(ACCEL="tcg"):
            assert plan("auto").receipt()["accel_source"] == "ACCEL=tcg"
        result, receipt = with_fallback("hvf", lambda actual: actual, needs_icount=True)
    assert result == "tcg"
    assert receipt["accel"] == "tcg" and receipt["accel_reason"] == "icount"
    assert [a["accelerator"] for a in receipt["accel_attempts"]] == ["tcg"]
    wall = receipt["accel_attempts"][0]["wall_seconds"]
    assert isinstance(wall, float) and wall >= 0.0, "wall_seconds is a measured value, not a pinned 0.0"
    assert {name: os.environ.get(name) for name in keys} == environ_before, "self-test leaked environment"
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
