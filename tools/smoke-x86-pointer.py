#!/usr/bin/env python3
"""OVMF/TCG smoke for the x86 PS/2 AUX pointer bridge.

The default x86 desktop topology keeps QEMU's i8042 mouse and injects QMP
relative motion/button events.  The bridge receipt is the guest-side
``gui-inputd: ps2 aux ...`` line; a launcher ``open cut`` line is an optional
UI action receipt and is reported separately rather than being inferred from
the QMP command itself.
"""
from __future__ import annotations

import argparse
import json
import os
import runpy
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_IMAGE = ROOT / "out/products/x86-desktop/berryos-x86-desktop.img"
CODE_NAMES = ("edk2-x86_64-code.fd", "OVMF_CODE.fd", "OVMF_CODE_4M.fd")
VARS_NAMES = ("edk2-i386-vars.fd", "OVMF_VARS.fd", "OVMF_VARS_4M.fd")
GOP = runpy.run_path(str(ROOT / "tools/smoke-berrydump-x86.py"))


def _firmware(value: str | None, names: tuple[str, ...]) -> Path | None:
    if value:
        p = Path(value)
        return p if p.is_file() else None
    for root in (Path("/opt/homebrew/share/qemu"), Path("/usr/local/share/qemu"),
                 Path("/usr/share/OVMF"), Path("/usr/share/edk2")):
        for name in names:
            p = root / name
            if p.is_file():
                return p
    return None


def pointer_events() -> list[dict]:
    # Start from the relative pump's center and walk toward the first desktop
    # grid cell.  Values stay within an 8-bit PS/2 motion report per command.
    events: list[dict] = []
    for _ in range(3):
        events.extend([
            {"type": "rel", "data": {"axis": "x", "value": -64}},
            {"type": "rel", "data": {"axis": "y", "value": -32}},
        ])
    events.append({"type": "btn", "data": {"down": True, "button": "left"}})
    events.append({"type": "btn", "data": {"down": False, "button": "left"}})
    return events


def inject(qmp: Path) -> None:
    # One QMP command keeps the short boot-probe window from being consumed by
    # per-event monitor handshakes; QEMU still emits individual i8042 reports.
    GOP["qmp_session"](
        qmp,
        lambda request: request("input-send-event", {"events": pointer_events()}),
    )


def _self_test() -> int:
    events = pointer_events()
    assert len(events) == 8
    assert all(e["type"] in {"rel", "btn"} for e in events)
    assert [e["data"]["axis"] for e in events[:6]] == ["x", "y"] * 3
    assert events[-2]["data"] == {"down": True, "button": "left"}
    assert events[-1]["data"] == {"down": False, "button": "left"}
    print("smoke-x86-pointer: self-test PASS (PS2 rel ×6 + left down/up)")
    return 0


def _run(args: argparse.Namespace) -> int:
    image = Path(args.image).resolve()
    code = _firmware(args.ovmf_code or os.environ.get("OVMF_CODE"), CODE_NAMES)
    vars_src = _firmware(args.ovmf_vars or os.environ.get("OVMF_VARS"), VARS_NAMES)
    if not image.is_file():
        print(f"smoke-x86-pointer: NOT_RUN image missing: {image}")
        return 2
    if code is None or vars_src is None:
        print("smoke-x86-pointer: NOT_RUN OVMF firmware missing")
        return 2

    out = Path(args.output).resolve()
    out.mkdir(parents=True, exist_ok=True)
    serial_path = out / "serial.log"
    receipt_path = out / "receipt.json"
    serial_path.unlink(missing_ok=True)
    receipt_path.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(prefix="berry-x86-pointer-") as td:
        tmp = Path(td)
        qmp = tmp / "q.sock"
        vars_copy = tmp / "vars.fd"
        shutil.copyfile(vars_src, vars_copy)
        qemu = os.environ.get("QEMU", "qemu-system-x86_64")
        cmd = [
            qemu, "-machine", "q35", "-accel", "tcg", "-m", "256M", "-no-reboot",
            "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
            "-drive", f"if=pflash,format=raw,file={vars_copy}",
            "-drive", f"format=raw,file={image},if=virtio,readonly=on",
            "-display", "none", "-device", "VGA,vgamem_mb=16",
            "-serial", f"file:{serial_path}", "-qmp", f"unix:{qmp},server=on,wait=off",
        ]
        proc = subprocess.Popen(cmd, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        injected = False
        injected_at = None
        error = None
        deadline = time.monotonic() + args.timeout
        try:
            while time.monotonic() < deadline:
                serial = serial_path.read_text(encoding="utf-8", errors="replace") if serial_path.is_file() else ""
                if "LAUNCH ok" in serial and not injected:
                    try:
                        inject(qmp)
                        injected = True
                        injected_at = time.monotonic()
                    except (OSError, ValueError) as exc:
                        error = repr(exc)
                        break
                if injected:
                    aux_count = serial.count("gui-inputd: ps2 aux ")
                    action = "launcher: open cut app=" in serial
                    # Let the i8042 drain the complete QMP sequence.  A
                    # single packet is enough for kernel→inputd proof, but a
                    # short settle window gives the UI path a chance to emit
                    # its own navigation receipt.
                    if action or aux_count >= 3 or (
                        injected_at is not None and time.monotonic() - injected_at >= 2.0
                    ):
                        break
                if proc.poll() is not None:
                    error = f"qemu exited rc={proc.returncode}"
                    break
                time.sleep(0.05)
        finally:
            if qmp.exists():
                try:
                    GOP["qmp_session"](qmp, lambda request: request("quit", {}))
                except (OSError, ValueError):
                    proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()

    serial = serial_path.read_text(encoding="utf-8", errors="replace") if serial_path.is_file() else ""
    aux_lines = [line for line in serial.splitlines() if line.startswith("gui-inputd: ps2 aux ")]
    action_lines = [line for line in serial.splitlines() if line.startswith("launcher: open cut app=")]
    receipt = {
        "schema": "berry.x86-pointer.v1",
        "runtime": "OVMF/q35/TCG",
        "transport": "QMP input-send-event rel + btn (i8042 PS2 mouse)",
        "injected": injected,
        "aux_packets": aux_lines,
        "ui_actions": action_lines,
        "pointer_bridge": "PASS" if aux_lines else "NOT_PROVEN",
        "ui_action": "PASS" if action_lines else "NOT_PROVEN",
        "reason": error if error else (None if aux_lines else "no gui-inputd PS2 AUX receipt before timeout"),
    }
    receipt_path.write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"smoke-x86-pointer: pointer_bridge={receipt['pointer_bridge']} ui_action={receipt['ui_action']} ({out})")
    return 0 if aux_lines else 1


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--image", default=os.environ.get("X86_DESKTOP_IMAGE", str(DEFAULT_IMAGE)))
    parser.add_argument("--output", default="out/logs/x86-pointer")
    parser.add_argument("--ovmf-code")
    parser.add_argument("--ovmf-vars")
    parser.add_argument("--timeout", type=float, default=45.0)
    args = parser.parse_args()
    return _self_test() if args.self_test else _run(args)


if __name__ == "__main__":
    raise SystemExit(main())
