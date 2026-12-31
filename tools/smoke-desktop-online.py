#!/usr/bin/env python3
"""Steady-endpoint online desktop layer install/uninstall smoke.

The production online claim is intentionally absent.  This script only opens
an explicit non-production `etc/desktop-steady` + `etc/desktop-online` fixture,
checks the signed `desktop-env` package envelope, and verifies the bounded
install/uninstall receipt.  Use ``--self-test`` for the host mutation gate.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import runpy
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import arm64_accel

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
SCHEMA = "berry.desktop-online.v1"
UP = b"desktop: status installed=1 mask=0x0f refs=0 assets=3"
IN_USE_UP = b"desktop: status installed=1 mask=0x0f refs=1 assets=3"
DOWN = b"desktop: status installed=0 mask=0x00 refs=0 assets=0"
INSTALL_OK = b"desktop: install ok"
UNINSTALL_OK = b"desktop: uninstall ok"
RESIDUE = b"DESKTOP-UNINSTALL residue=0"
DONE = b"berryctl: desktop-online done"
FAIL = (b"KERNEL PANIC", b"EXC panic", b"dp: ", b"steady: online-stop")


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def synthetic_log(fault: str | None = None) -> bytes:
    lines = [
        b"eco: steady: armed",
        DOWN,
        b"desktop: install accepted",
    ]
    if fault == "mid-install":
        lines += [b"desktop: install refused st=4", DOWN, DONE]
        return b"\n".join(lines) + b"\n"
    lines += [INSTALL_OK, UP]
    if fault == "in-use":
        lines += [b"desktop: uninstall refused st=6", UP, DONE]
        return b"\n".join(lines) + b"\n"
    lines += [UNINSTALL_OK, RESIDUE, DOWN, b"desktop: install accepted", INSTALL_OK, UP,
              UNINSTALL_OK, RESIDUE, DOWN, DONE]
    return b"\n".join(lines) + b"\n"


def verify(data: bytes, log: Path, scenario: str, fault: str | None = None) -> dict:
    lines = [line.strip() for line in data.replace(b"\r", b"").splitlines() if line.strip()]
    def hits(token: bytes) -> int:
        return sum(token in line for line in lines)
    require(not any(any(bad in line for bad in FAIL) for line in lines), f"{log}: failure line")
    # UEFI/EFI and scheduler bytes precede/follow user console frames.  Match
    # the stable tokens rather than assuming the first/last physical line is a
    # BerryOS frame.
    require(any(b"eco: steady: armed" in line for line in lines), f"{log}: missing steady arm")
    require(any(DONE in line for line in lines), f"{log}: missing online done")
    if fault == "mid-install":
        require(hits(DOWN) > 0, f"{log}: failed install must preserve DOWN state")
        require(hits(b"desktop: install refused st=4") > 0, f"{log}: missing verification refusal")
        return {"schema": SCHEMA, "scenario": scenario, "fault": fault,
                "rollback": "pre-transaction", "residue": "NOT_RUN",
                "runtime_guest": "NOT_PROVEN"}
    if fault == "in-use":
        require(hits(b"desktop: uninstall refused st=6") > 0, f"{log}: missing ST_IN_USE")
        require(hits(UP) + hits(IN_USE_UP) >= 2, f"{log}: active client must leave layer up")
        return {"schema": SCHEMA, "scenario": scenario, "fault": fault,
                "rollback": "untorn", "residue": "NOT_RUN",
                "runtime_guest": "NOT_PROVEN"}
    require(hits(INSTALL_OK) == 2, f"{log}: install must work twice")
    require(hits(UNINSTALL_OK) == 2, f"{log}: uninstall must work twice")
    require(hits(RESIDUE) == 2, f"{log}: explicit zero receipt count")
    require(hits(UP) >= 2 and hits(DOWN) >= 3, f"{log}: status observations incomplete")
    return {
        "schema": SCHEMA,
        "scenario": scenario,
        "fault": None,
        "install_uninstall_rounds": 2,
        "same_boot_reinstall": True,
        "residue": "zero-receipt",
        "runtime_guest": "NOT_PROVEN",
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def self_test() -> dict:
    rejected = 0
    for fault in (None, "in-use", "mid-install"):
        blob = synthetic_log(fault)
        verify(blob, Path("synthetic-desktop-online.log"), "online-install", fault)
        if fault is None:
            for mutation in (
                blob.replace(RESIDUE + b"\n", b"", 1),
                blob.replace(UP + b"\n", DOWN + b"\n", 1),
                blob.replace(INSTALL_OK + b"\n", b"", 1),
            ):
                try:
                    verify(mutation, Path("mutation.log"), "online-install")
                except (AssertionError, ValueError):
                    rejected += 1
                else:
                    raise AssertionError("online receipt mutation was accepted")
    # Static source hooks: no production online claim and package verifier call
    # remain visible to the host gate.
    main = (ROOT / "user/bins/svcmgr/src/main.rs").read_text(encoding="utf-8")
    ctl = (ROOT / "user/bins/berryctl/src/main.rs").read_text(encoding="utf-8")
    pkgtx = (ROOT / "user/berry-pkgtx/src/desktop.rs").read_text(encoding="utf-8")
    for needle in (
        "desktop_online_install",
        "desktop_online_uninstall",
        "desktop_layer_package",
        "verify_desktop_layer_package",
        "DESKTOP-UNINSTALL residue=0",
        "desktop-online",
        'const RECEIPT: &[u8] = b"DESKTOP-UNINSTALL residue=0\\n";',
    ):
        require(needle in main + ctl + pkgtx, f"missing source hook: {needle}")
    # eco_line owns a 24-byte stack frame: `eco: ` + payload + `\n` means the
    # payload must stay <=18 bytes.  Longer contract receipts use send_retry
    # directly, preventing the uninstall panic caught by the QEMU trace.
    for payload in re.findall(r'eco_line\(console, b"([^"\\]*(?:\\.[^"\\]*)*)"', main):
        require(len(bytes(payload, "utf-8").decode("unicode_escape").encode("utf-8")) <= 18,
                f"eco_line payload exceeds 18 bytes: {payload!r}")
    return {"schema": SCHEMA, "mutations_rejected": rejected,
            "steady_endpoint": True, "production_online": "NOT_CLAIMED",
            "runtime_guest": "NOT_PROVEN"}


def boot(args, tmp: Path, log: Path, accelerator: str | None = None) -> None:
    gui = runpy.run_path(str(TOOLS / "gui8-smoke.py"))
    steady = tmp / "steady"
    online = tmp / "online"
    package = tmp / "package"
    fault = tmp / "fault"
    # 4.3's one-shot `etc/desktop-fault` is left untouched; the online fixture
    # uses its own markers: `etc/desktop-online` (mode), `etc/desktop-package`
    # (signed proof) and `etc/desktop-online-fault` = in-use (fault row).
    steady.write_bytes(b"1")
    online.write_bytes(b"1")
    package.write_bytes(
        b"desktop-env:signed:verified:assets=6"
        if args.fault != "mid-install" else b"desktop-env:unsigned"
    )
    adds = [
        "--add", f"etc/desktop-steady={steady}",
        "--add", f"etc/desktop-online={online}",
        "--add", f"etc/desktop-package={package}",
    ]
    if args.fault == "in-use":
        fault.write_bytes(b"in-use")
        adds += ["--add", f"etc/desktop-online-fault={fault}"]
    cpio = tmp / "rootfs.cpio"
    subprocess.run([
        sys.executable, "-B", str(TOOLS / "cpio_filter.py"), "rootfs.cpio", str(cpio),
        "--remove", "bin/gfxdemo", *adds,
    ], cwd=ROOT, check=True)
    host = subprocess.check_output(["just", "--evaluate", "host"], cwd=ROOT, text=True).strip()
    # The slice discipline keeps all cargo output in the worktree-level
    # `cargo-target`; retain the older nested path as a compatibility fallback
    # for prebuilt artifacts from the 4.3 smoke.
    mkimage = ROOT / "cargo-target" / host / "release/mkimage"
    if not mkimage.exists():
        mkimage = TOOLS / "mkimage/cargo-target" / host / "release/mkimage"
    args.image = tmp / "online.img"
    build_env = os.environ.copy()
    build_env["CARGO_TARGET_DIR"] = str(ROOT / "cargo-target")
    subprocess.run([
        str(mkimage), str(args.image), "--gpt", "--efi", "bootloader/berryboot/out/BERRYBOOT.EFI",
        "--hello", "bootloader/berryboot/hello.txt", "--kernel",
         subprocess.check_output(
             ["bash", "tools/paths.sh", "kernel"], cwd=ROOT, text=True,
             env=build_env,
         ).strip(),
        "--initrd", str(cpio), "--size-mib", "96",
    ], cwd=ROOT, check=True)
    disk = tmp / "data.img"
    gui["create_data_disk"](disk, with_smoke=False)
    vars_path = tmp / "vars.fd"
    shutil.copyfile(args.vars, vars_path)
    cmd = gui["qemu_command"](args, disk, vars_path, tmp / "qmp", log)
    cmd = arm64_accel.configure(cmd, accelerator or args.accel)
    log.write_bytes(b"")
    vm = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + args.timeout
        while time.monotonic() < deadline:
            data = log.read_bytes()
            if DONE + b"\n" in data or any(x in data for x in FAIL):
                break
            # QEMU's exit status classifies the failure: only a host-side exit
            # may retry TCG; a guest reset/off (rc=0) is this leg's own verdict.
            arm64_accel.require_running(vm, log)
            time.sleep(0.25)
        else:
            raise arm64_accel.BootTimeout(f"online smoke timeout: {log}")
    finally:
        if vm.poll() is None:
            vm.terminate()
            try:
                vm.wait(timeout=10)
            except subprocess.TimeoutExpired:
                vm.kill()
                vm.wait()


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--scenario", choices=("online-install", "online-uninstall"), default="online-install")
    ap.add_argument("--fault", choices=("in-use", "mid-install"))
    ap.add_argument("--output", type=Path)
    ap.add_argument("--timeout", type=float, default=300)
    ap.add_argument("--accel", choices=("auto", "tcg", "hvf"), default="auto")
    ap.add_argument("--qemu", default="qemu-system-aarch64")
    ap.add_argument("--code", default=os.environ.get("AAVMF_CODE", "/opt/homebrew/share/qemu/edk2-aarch64-code.fd"))
    ap.add_argument("--vars", default=os.environ.get("AAVMF_VARS", "/opt/homebrew/share/qemu/edk2-aarch64-vars.fd"))
    args = ap.parse_args()
    if args.self_test:
        print(json.dumps(self_test(), sort_keys=True))
        return
    if args.output is None:
        ap.error("--output is required unless --self-test is used")
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    log = out / "desktop-online.log"
    report = out / "desktop-online.json"
    report.unlink(missing_ok=True)
    def attempt(accelerator):
        attempt_args = argparse.Namespace(**vars(args))
        attempt_args.accel = accelerator
        with tempfile.TemporaryDirectory(prefix="d-online-", dir="/tmp") as tmp_name:
            boot(attempt_args, Path(tmp_name), log, accelerator)
        return verify(log.read_bytes(), log, args.scenario, args.fault)

    result, accel_receipt = arm64_accel.with_fallback(args.accel, attempt, serial_log=log)
    result.update(accel_receipt)
    result["commit"] = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    report.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print("PASS desktop-online", result)


if __name__ == "__main__":
    for sig in (signal.SIGHUP, signal.SIGTERM):
        signal.signal(sig, lambda s, _f: (_ for _ in ()).throw(SystemExit(128 + s)))
    main()
