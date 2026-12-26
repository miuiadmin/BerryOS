#!/usr/bin/env python3
"""TierReceipt host contract plus a real ARM64 QEMU readback.

The host leg exercises deterministic mutation invariants; the QEMU leg boots
BerryOS virt with the headless rootfs, runs ``berryctl caps --json`` twice over
serial, and consumes the in-kernel tier-loop marker.  The two legs are kept in
one receipt so synthetic RAM/pressure checks cannot be mistaken for hardware
boot evidence.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import runpy
import shutil
import subprocess
import time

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


def host_contract() -> dict[str, object]:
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
    return {"base": base, "ram": changed, "reads": [first, second], "pressure": stressed}


def _command(name: str) -> str:
    path = shutil.which(name)
    require(path is not None, f"missing executable: {name}")
    return path


def qemu_boot(
    kernel: Path,
    rootfs: Path,
    log: Path,
    timeout: float,
    *,
    interactive: bool,
) -> tuple[list[dict], bytes]:
    require(rootfs.is_file(), f"missing rootfs: {rootfs}")
    require(rootfs.stat().st_size <= 32 * 1024**2, "rootfs must fit one fw_cfg volume")
    args = [
        _command("qemu-system-aarch64"), "-machine", "virt", "-cpu", "cortex-a72",
        "-m", "128M", "-accel", "tcg", "-nographic", "-monitor", "none",
        "-serial", "stdio", "-net", "none", "-kernel", str(kernel),
        "-fw_cfg", "name=opt/berry/rootfs0,file=" + str(rootfs).replace(",", ",,"),
        "-global", "virtio-mmio.force-legacy=false", "-device",
        "virtio-tablet-device,id=tab0", "-no-reboot",
    ]
    if interactive:
        args += [
            "-fw_cfg", "name=opt/berry/noktest,string=1",
            "-fw_cfg", "name=opt/berry/demo-face,string=off",
        ]
    else:
        args += ["-fw_cfg", "name=opt/berry/tier-loop-echo,string=1"]
    deadline = time.monotonic() + timeout
    with log.open("xb") as stream:
        vm = subprocess.Popen(args, cwd=ROOT, stdin=subprocess.PIPE, stdout=stream,
                              stderr=subprocess.STDOUT)
        try:
            def read() -> bytes:
                return log.read_bytes().replace(b"\r", b"")

            def wait_for(marker: bytes, start: int = 0, *, allow_late_fault: bool = False) -> int:
                while time.monotonic() < deadline:
                    data = read()
                    if not allow_late_fault:
                        require(vm.poll() is None and b"KERNEL PANIC" not in data and
                                b"EXC panic" not in data, f"guest fault: {log}")
                    pos = data.find(marker, start)
                    if pos >= 0:
                        return pos + len(marker)
                    time.sleep(0.1)
                raise TimeoutError(f"missing {marker!r}: {log}")

            def send(command: bytes) -> None:
                require(vm.stdin is not None, "QEMU stdin unavailable")
                vm.stdin.write(command + b"\r")
                vm.stdin.flush()

            if interactive:
                pos = wait_for(b"bsh> ")
                send(b"berryctl caps --json")
                pos = wait_for(b"bsh> ", pos)
                send(b"berryctl caps --json")
                wait_for(b"bsh> ", pos)
            else:
                # The marker is emitted before the later ktest batch.  Stop
                # immediately after the pressure-loop proof so unrelated
                # post-marker ktests cannot contaminate this focused smoke.
                wait_for(b"drop ok recover ok stable ok mm ok\n", allow_late_fault=True)
        finally:
            if vm.poll() is None:
                vm.terminate()
                try:
                    vm.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    vm.kill()
                    vm.wait()
    data = log.read_bytes().replace(b"\r", b"")
    if not interactive:
        require(b"TIERLOOP base gen=" in data and
                b"drop ok recover ok stable ok mm ok" in data,
                "pressure loop did not prove drop/recover/stable/mm")
        return [], data
    lines = [line for line in data.splitlines() if b'"schema":"berry.caps-receipt.v1"' in line]
    require(len(lines) == 2, f"expected two berryctl caps JSON lines, got {len(lines)}")
    caps = []
    for line in lines:
        try:
            caps.append(json.loads(line.decode("utf-8")))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise AssertionError(f"bad berryctl caps JSON: {line!r}") from exc
    first, second = caps
    require(second["gen"] >= first["gen"], "QEMU receipt generation regressed")
    raw = first["caps"]
    rec = first["receipt"]
    require(raw["has_display"] == 0, f"QEMU unexpectedly has display: {raw}")
    require(raw["gpu"] <= 1 and rec["gpu"] <= 1, f"QEMU reported G3/G4: {caps}")
    require(rec["screen"] == 0 and rec["effects"] == 0,
            f"headless QEMU reported nonzero screen/effects: {rec}")
    return caps, data


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--timeout", type=float, default=240.0)
    args = parser.parse_args()

    host = host_contract()
    args.output.mkdir(parents=True, exist_ok=True)
    loop_log = args.output / "tier-receipt-tierloop.log"
    caps_log = args.output / "tier-receipt-caps.log"
    kernel = Path(runpy.run_path(str(ROOT / "tools/smoke-app-grants.py"))["command"](
        "bash", "tools/paths.sh", "kernel"))
    rootfs = ROOT / "rootfs.cpio"
    loop_caps, loop_data = qemu_boot(kernel, rootfs, loop_log, args.timeout,
                                     interactive=False)
    qemu_caps, caps_data = qemu_boot(kernel, rootfs, caps_log, args.timeout,
                                     interactive=True)
    receipt = {
        "schema": "berry.tier-receipt.v2",
        "commit": subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT,
                                  capture_output=True, text=True, check=True).stdout.strip(),
        "evidence": "qemu-aarch64-virt",
        "qemu": {
            "kernel": (str(kernel.relative_to(ROOT))
                       if kernel.is_relative_to(ROOT) else str(kernel)),
            "rootfs": str(rootfs.relative_to(ROOT)),
            "logs": [
                {"name": loop_log.name, "sha256": hashlib.sha256(loop_data).hexdigest(),
                 "tierloop": "drop/recover/stable/mm"},
                {"name": caps_log.name, "sha256": hashlib.sha256(caps_data).hexdigest(),
                 "berryctl": "caps --json x2"},
            ],
            "caps_reads": qemu_caps,
            "tierloop": "drop/recover/stable/mm",
        },
        "host_contract": host,
    }
    (args.output / "tier-receipt.json").write_text(json.dumps(receipt, indent=2) + "\n",
                                                      encoding="utf-8")
    print("PASS tier-receipt smoke: QEMU tierloop + caps reads=2, no-screen G0/S0/E0")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
