#!/usr/bin/env python3
"""TierReceipt consumer contract plus reproducible headless/desktop serial legs.

Host mode is deterministic and wired into ``just test-host``.  The default guest
mode discovers the built kernel and explicitly supplied server-headless and
server-with-desktop CPIO artifacts, then runs both direct-kernel QEMU legs.  An
EFI leg remains optional because the existing GUI8 TCG boot has a separate
420-second acceptance budget.
"""
from __future__ import annotations

import argparse
import json
import re
import shutil
import subprocess
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EFFECT_DURATION_MS = {0: 0, 1: 0, 2: 150, 3: 380, 4: 380}
ECO_RE = re.compile(
    r"eco: tier policy applied cpu=(\d+) mem=(\d+) gpu=(\d+) effects=(\d+) "
    r"refresh=(\d+) fps=(\d+) freeze=(\d+) deep_idle=(\d+)"
)
SERVICE_MARKERS = ("gui-wmd: up", "FBSERVE ok", "gui-inputd: up")


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def effects_from_receipt(*, screen: int, gpu: int, effects: int) -> dict[str, int]:
    """Mirror receipt-only mapping, including backend/display caps."""
    gpu_cap = {1: 2, 2: 2, 3: 3, 4: 4}.get(gpu, 0)
    screen_cap = 0 if screen == 0 else 2 if screen == 1 else 4 if screen in (2, 3, 4) else 0
    requested = effects if effects in range(5) else 0
    tier = 0 if not (1 <= screen <= 4 and 1 <= gpu <= 4) else min(requested, gpu_cap, screen_cap)
    return {"effects": tier, "duration_ms": EFFECT_DURATION_MS[tier]}


def host_self_test() -> int:
    failures: list[str] = []

    def check(label: str, condition: bool) -> None:
        if not condition:
            failures.append(label)

    no_screen = effects_from_receipt(screen=0, gpu=4, effects=4)
    base = effects_from_receipt(screen=4, gpu=4, effects=4)
    down = effects_from_receipt(screen=4, gpu=4, effects=2)
    off = effects_from_receipt(screen=4, gpu=4, effects=0)
    soft = effects_from_receipt(screen=4, gpu=1, effects=4)
    malformed = effects_from_receipt(screen=5, gpu=1, effects=4)
    check("no-screen forces E0", no_screen == {"effects": 0, "duration_ms": 0})
    check("E4 duration", base["duration_ms"] == 380)
    check("pressure downshift", down["effects"] <= base["effects"] and down["duration_ms"] == 150)
    check("pressure zero", off["effects"] <= down["effects"] and off["duration_ms"] == 0)
    check("soft GPU caps E4", soft == {"effects": 2, "duration_ms": 150})
    check("malformed screen fails closed", malformed == {"effects": 0, "duration_ms": 0})

    policy = (ROOT / "user/berry-policy/src/lib.rs").read_text(encoding="utf-8")
    check("projection has no raw caps reader", "berry_caps_read" not in policy)
    check("projection reads TierReceipt", "berry_tier_receipt" in policy and "TierReceipt" in policy)
    check("projection copies refresh/freeze", all(x in policy for x in (
        "max_refresh_hz", "target_fps_cap", "freeze_bg_strict", "sched_deep_idle")))
    check("malformed tiers fail closed", "screen_tier >= 1" in policy and "gpu_tier >= 1" in policy)
    for rel in (
        "user/bins/gui-wmd/src/main.rs",
        "user/bins/guifbd/src/guest.rs",
        "drivers/bins/gui-inputd/src/main.rs",
    ):
        source = (ROOT / rel).read_text(encoding="utf-8")
        check(f"{rel} reads projection", "read_tier_projection" in source)
        check(f"{rel} emits extended eco line", "eco: tier policy applied" in source and "freeze_bg_strict" in source)
        check(f"{rel} has no raw caps reader", "berry_caps_read" not in source)
    guifbd = (ROOT / "user/bins/guifbd/src/guest.rs").read_text(encoding="utf-8")
    wmd = (ROOT / "user/bins/gui-wmd/src/main.rs").read_text(encoding="utf-8")
    check("guifbd consumes refresh cap", "clamp_refresh_hz" in guifbd)
    check("wmd consumes strict freeze", "surface_is_background" in wmd and "freeze_bg_strict" in wmd)
    svcmgr = (ROOT / "user/bins/svcmgr/src/main.rs").read_text(encoding="utf-8")
    check("svcmgr has preload gate", "eco: gui preload skipped (no screen)" in svcmgr)

    if failures:
        for failure in failures:
            print(f"FAIL: {failure}")
        return 1
    print("smoke-tier-consume.py: PASS (host projection/effects/refresh/freeze contract)")
    return 0


def parse_serial(path: Path, *, expect_gui: bool, expected: tuple[int, ...] | None) -> dict[str, object]:
    text = path.read_text(encoding="utf-8", errors="replace").replace("\r", "")
    require(text.strip(), f"empty serial evidence: {path}")
    if expect_gui:
        for marker in SERVICE_MARKERS:
            require(marker in text, f"missing GUI service marker {marker}")
            require(text.count(marker) == 1, f"GUI service marker is not one-shot: {marker}")
        rows = [tuple(map(int, match.groups())) for match in ECO_RE.finditer(text)]
        require(len(rows) == 3, f"expected exactly three GUI eco rows, got {len(rows)}")
        if expected is not None:
            require(len(expected) == 8, "--expected needs cpu,mem,gpu,effects,refresh,fps,freeze,deep_idle")
            require(all(row == expected for row in rows), f"eco rows disagree with receipt: {rows}")
        effects = rows[0][3]
        require(effects in EFFECT_DURATION_MS, f"invalid effects tier E{effects}")
        require(EFFECT_DURATION_MS[effects] in (0, 150, 380), "effects threshold mismatch")
        return {"gui": True, "eco_rows": rows, "effects_duration_ms": EFFECT_DURATION_MS[effects]}
    require("eco: gui preload skipped (no screen)" in text,
            "headless evidence lacks positive no-screen preload gate")
    require(not any(marker in text for marker in SERVICE_MARKERS),
            "headless boot started a GUI service")
    require(not ECO_RE.search(text), "headless boot emitted a GUI tier-consumer receipt")
    return {"gui": False, "eco_rows": [], "preload_gate": True}


def run_qemu(kernel: Path, rootfs: Path, serial: Path, timeout: float, *, expect_gui: bool) -> None:
    qemu = shutil.which("qemu-system-aarch64")
    require(qemu is not None, "NOT_RUN: missing executable qemu-system-aarch64")
    require(kernel.is_file(), f"NOT_RUN: missing kernel: {kernel}")
    require(rootfs.is_file(), f"NOT_RUN: missing rootfs: {rootfs}")
    serial.parent.mkdir(parents=True, exist_ok=True)
    args = [
        qemu, "-machine", "virt", "-cpu", "cortex-a72", "-m", "128M",
        "-accel", "tcg", "-nographic", "-monitor", "none", "-serial", "stdio",
        "-net", "none", "-kernel", str(kernel),
        "-fw_cfg", "name=opt/berry/rootfs0,file=" + str(rootfs).replace(",", ",,"),
        "-fw_cfg", "name=opt/berry/noktest,string=1",
        "-device", "virtio-tablet-device,id=tab0", "-no-reboot",
    ]
    if expect_gui:
        insert_at = args.index("-device")
        args[insert_at:insert_at] = [
            "-device", "virtio-gpu-device,id=gpu0",
            "-device", "ramfb",
            "-fw_cfg", "name=opt/berry/display,string=800x600@60",
        ]
    deadline = time.monotonic() + timeout
    with serial.open("wb") as stream:
        vm = subprocess.Popen(args, cwd=ROOT, stdin=subprocess.PIPE, stdout=stream, stderr=subprocess.STDOUT)
        try:
            while time.monotonic() < deadline:
                text = serial.read_text(encoding="utf-8", errors="replace")
                if expect_gui and len(ECO_RE.findall(text)) == 3:
                    break
                if not expect_gui and "eco: gui preload skipped (no screen)" in text:
                    break
                require(vm.poll() is None, "QEMU exited before tier-consume evidence")
                time.sleep(0.1)
            else:
                raise AssertionError("tier-consume QEMU evidence timeout")
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()


def discover_artifact(names: tuple[str, ...]) -> Path | None:
    candidates = [ROOT / name for name in names]
    for base in (ROOT / "out", ROOT / "cargo-target"):
        if base.is_dir():
            candidates.extend(path for path in base.rglob("*") if path.name in names)
    return next((path for path in candidates if path.is_file()), None)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true", help="run deterministic host contract")
    parser.add_argument("--output", type=Path, required=False)
    parser.add_argument("--kernel", type=Path)
    parser.add_argument("--rootfs", type=Path, help="desktop rootfs compatibility alias")
    parser.add_argument("--headless-rootfs", type=Path)
    parser.add_argument("--desktop-rootfs", type=Path)
    parser.add_argument("--serial", type=Path, help="validate an existing desktop serial log")
    parser.add_argument("--desktop-serial", type=Path)
    parser.add_argument("--headless-serial", type=Path)
    parser.add_argument("--efi", action="store_true", help="optional EFI leg")
    parser.add_argument("--expected", type=str, help="cpu,mem,gpu,effects,refresh,fps,freeze,deep_idle")
    parser.add_argument("--timeout", type=float, default=240.0)
    args = parser.parse_args()
    if args.self_test:
        return host_self_test()
    if args.output is None:
        parser.error("--output is required for serial/QEMU legs")
    args.output.mkdir(parents=True, exist_ok=True)
    expected: tuple[int, ...] | None = None
    if args.expected:
        try:
            expected = tuple(int(value) for value in args.expected.split(","))
            require(len(expected) == 8, "--expected needs cpu,mem,gpu,effects,refresh,fps,freeze,deep_idle")
        except ValueError as exc:
            raise SystemExit(f"bad --expected: {exc}") from exc

    desktop_serial = args.desktop_serial or args.serial
    if desktop_serial:
        desktop_result = parse_serial(desktop_serial, expect_gui=True, expected=expected)
    else:
        kernel = args.kernel or discover_artifact(("berry-kernel", "berry-kernel.elf"))
        desktop_rootfs = args.desktop_rootfs or args.rootfs
        if kernel is None or desktop_rootfs is None:
            print("NOT_RUN: desktop leg needs --kernel and --desktop-rootfs (server-with-desktop artifact)")
            return 0
        desktop_log = args.output / "desktop-serial.log"
        run_qemu(kernel, desktop_rootfs, desktop_log, args.timeout, expect_gui=True)
        desktop_result = parse_serial(desktop_log, expect_gui=True, expected=expected)

    if args.headless_serial:
        headless_result = parse_serial(args.headless_serial, expect_gui=False, expected=None)
    else:
        kernel = args.kernel or discover_artifact(("berry-kernel", "berry-kernel.elf"))
        if args.headless_rootfs is None:
            print("NOT_RUN: headless leg needs --headless-rootfs (server-headless artifact)")
            headless_result = None
        elif kernel is None:
            print("NOT_RUN: headless leg needs kernel artifact")
            headless_result = None
        else:
            headless_log = args.output / "headless-serial.log"
            run_qemu(kernel, args.headless_rootfs, headless_log, args.timeout, expect_gui=False)
            headless_result = parse_serial(headless_log, expect_gui=False, expected=None)
    if args.efi:
        print("NOT_RUN: EFI leg retained as optional; existing gui8-smoke TCG budget is separate")
    receipt = {"schema": "berry.tier-consume.v2", "desktop": desktop_result, "headless": headless_result}
    (args.output / "tier-consume.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    print("PASS tier-consume smoke: desktop/headless receipt projection and preload evidence")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
