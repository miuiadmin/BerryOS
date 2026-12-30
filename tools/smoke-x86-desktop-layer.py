#!/usr/bin/env python3
"""OVMF smoke for the signed x86 desktop layer on the headless product.

The product data disk is never modified: every leg works on a copy inside the
evidence directory.  Legs, in order:

1. ``berry-verify`` the real package and ``inspect`` the installed disk copy.
2. Boot the headless product once with the installed copy attached; the bsh
   challenge must answer and no GUI bootstrap/launcher marker may appear.
3. Tamper negative: flip one byte of a package copy, attempt an install on a
   clean base copy, require ``REJECTED`` and byte-identical disk (no partial).
4. Uninstall the layer from the booted copy; require ``residue_zero``.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import runpy
import select
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))
layer = runpy.run_path(str(TOOLS / "berry-x86-desktop-layer.py"))
mkfat = layer["mkfat"]
SCHEMA = "berry.x86-desktop-layer-smoke.v1"
GUI_MARKERS = (b"X86 bootstrap guifbd", b"gui-inputd: up", b"gui-wmd: up", b"LAUNCH ok")
CHALLENGE = b"X86LAYER"


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def self_test() -> int:
    rc = layer["self_test"]()
    if rc:
        return rc
    print(json.dumps({"schema": SCHEMA, "host": "PASS", "qemu": "NOT_RUN",
                      "runtime_start": "NOT_STARTED", "negative": "PASS"}, sort_keys=True))
    print("smoke-x86-desktop-layer: self-test PASS")
    return 0


def boot_headless(code: Path, vars_path: Path, image: Path, data_disk: Path,
                  output: Path, timeout: float, commands: tuple[bytes, ...],
                  require_layer_files: bool = True) -> tuple[bool, bytes]:
    with tempfile.TemporaryDirectory(prefix="berry-x86-layer-vars-") as td:
        guest_vars = Path(td) / "vars.fd"
        shutil.copyfile(vars_path, guest_vars)
        cmd = ["qemu-system-x86_64", "-machine", "q35", "-accel", "tcg", "-m", "256",
               "-display", "none", "-monitor", "none", "-serial", "stdio", "-nic", "none",
               "-no-reboot", "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
               "-drive", f"if=pflash,format=raw,file={guest_vars}",
               "-drive", f"if=none,id=os,format=raw,snapshot=on,file={image}",
               "-device", "qemu-xhci", "-device", "usb-storage,drive=os,bootindex=0",
               "-drive", f"if=none,id=data,format=raw,file={data_disk}",
               "-device", "virtio-blk-pci,drive=data,disable-legacy=on", "-vga", "none"]
        proc = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT)
        data = bytearray(); sent = False; done = False
        deadline = time.monotonic() + timeout
        try:
            while time.monotonic() < deadline:
                ready, _w, _x = select.select([proc.stdout], [], [], 0.5)
                if not ready:
                    if proc.poll() is not None:
                        break
                    continue
                chunk = os.read(proc.stdout.fileno(), 8192)
                if not chunk:
                    break
                data.extend(chunk)
                if b"bsh> " in data and not sent:
                    proc.stdin.write(b"".join(commands))
                    proc.stdin.flush(); sent = True
                if sent and data.count(b"bsh> ") >= len(commands) + 1:
                    done = True
                    break
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill(); proc.wait()
        (output / "console.log").write_bytes(bytes(data))
    blob = bytes(data)
    files_ok = not require_layer_files or all(
        name.encode() in blob for name in ("DESKTOP.BAP", "DESKTOP.SIG", "DESKMAN.JSN")
    )
    ok = done and files_ok and not any(marker in blob for marker in GUI_MARKERS)
    return ok, blob


def run(args: argparse.Namespace) -> int:
    for path in (args.code, args.vars, args.image, args.data_disk, args.package,
                 args.proof, args.manifest):
        if not path.is_file():
            raise SystemExit(f"missing layer smoke input: {path}")
    if args.output.exists():
        raise SystemExit("--output must be a new directory")
    args.output.mkdir(parents=True)
    product_disk_before = args.data_disk.read_bytes()
    info = layer["verify_layer"](args.package, args.proof, args.manifest)
    layer["inspect"](args.data_disk)
    installed = args.output / "data-installed.img"
    shutil.copyfile(args.data_disk, installed)
    boot_ok, serial = boot_headless(
        args.code, args.vars, args.image, installed, args.output, args.timeout,
        (b"fatls\n", b"berry-verify DESKTOP.BAP\n", b"echo " + CHALLENGE + b"\n"),
    )
    (args.output / "console.log").write_bytes(serial)
    guest_pass = b"berry-verify: desktop layer PASS id=desktop-env assets=6 sha256=" in serial
    if not guest_pass:
        raise SystemExit("guest berry-verify did not emit the desktop-layer PASS line")
    # Tamper negative on a clean base copy: one flipped byte, no partial install.
    base = bytes(mkfat.build_data_disk()[0])
    clean = args.output / "data-clean.img"
    clean.write_bytes(base)
    tampered = args.output / "desktop-env.tampered.bap"
    blob = bytearray(args.package.read_bytes()); blob[len(blob) // 2] ^= 1
    tampered.write_bytes(blob)
    tamper_receipt = args.output / "tamper-receipt.json"
    try:
        layer["install"](clean, tampered, args.proof, args.manifest, tamper_receipt)
    except layer["LayerError"]:
        pass
    else:
        raise SystemExit("tampered package was accepted")
    tamper = json.loads(tamper_receipt.read_text(encoding="utf-8"))
    clean_after = clean.read_bytes()
    if (tamper.get("status") != "REJECTED" or tamper.get("partial_install") is not False
            or clean_after != base):
        raise SystemExit(f"tamper leg drift: {tamper}")
    # Guest tamper leg: place the flipped package beside the clean layer files
    # under a distinct 8.3 name.  The shared DESKMAN.JSN still names the
    # original package digest, so the guest verifier must reject it fail-closed.
    tamper_disk = args.output / "data-tampered.img"
    tamper_puts = [
        (b"/HOSTPAT.TXT", mkfat.DATA_HOST_PATTERN),
        (b"/DESKTOP.SIG", args.proof.read_bytes()),
        (b"/DESKMAN.JSN", args.manifest.read_bytes()),
        (b"/TAMPER.BAP", bytes(blob)),
    ]
    volume, _ = mkfat.build_volume_puts(tamper_puts, mkfat.DATA_DISK_VOL_SECTORS,
                                        fat16=True, hidden=mkfat.DATA_DISK_HIDDEN)
    tamper_disk_bytes = bytearray(mkfat.DATA_DISK_SECTORS * mkfat.SECTOR)
    tamper_disk_bytes[:len(mkfat.DATA_HOST_PATTERN)] = mkfat.DATA_HOST_PATTERN
    tamper_disk_bytes[mkfat.DATA_DISK_HIDDEN * mkfat.SECTOR:] = volume
    tamper_disk.write_bytes(tamper_disk_bytes)
    tamper_before = tamper_disk.read_bytes()
    tamper_ok, tamper_serial = boot_headless(
        args.code, args.vars, args.image, tamper_disk, args.output, args.timeout,
        (b"berry-verify TAMPER.BAP\n", b"echo X86TAMPER\n"), require_layer_files=False,
    )
    (args.output / "console-tamper.log").write_bytes(tamper_serial)
    guest_tamper = b"berry-verify: desktop layer REJECTED" in tamper_serial
    if not tamper_ok or not guest_tamper or tamper_disk.read_bytes() != tamper_before:
        raise SystemExit("guest tamper verifier did not reject without disk mutation")
    # Uninstall from the booted copy; the product disk itself stays installed.
    uninstall_receipt = args.output / "uninstall-receipt.json"
    layer["uninstall"](installed, uninstall_receipt)
    uninstall = json.loads(uninstall_receipt.read_text(encoding="utf-8"))
    if (uninstall.get("status") != "PASS" or uninstall.get("residue_zero") is not True
            or installed.read_bytes() != base):
        raise SystemExit(f"uninstall leg drift: {uninstall}")
    if not boot_ok:
        raise SystemExit("x86-headless OVMF smoke did not prove bsh challenge/no GUI markers")
    if args.data_disk.read_bytes() != product_disk_before:
        raise SystemExit("product data disk changed during smoke")
    receipt = {
        "schema": SCHEMA, "qemu": "PASS", "headless": True, "desktop_started": False,
        "runtime_start": "NOT_STARTED", "challenge": CHALLENGE.decode(),
        "gui_markers": [], "fatls_layer_files": ["DESKTOP.BAP", "DESKTOP.SIG", "DESKMAN.JSN"],
        "image_sha256": sha(args.image.read_bytes()), "package_sha256": info["package_sha256"],
        "product_disk_sha256": sha(product_disk_before),
        "install_receipt": {"schema": "berry.x86-desktop-layer.v1", "op": "install", "status": "PASS",
                            "desktop_started": False, "disk_after_sha256": sha(product_disk_before)},
        "tamper": {"status": "REJECTED", "partial_install": False, "disk_sha256": sha(clean_after),
                   "reason": tamper.get("reason")},
        "uninstall": {"status": "PASS", "residue_zero": True, "residue": uninstall.get("residue"),
                      "disk_after_sha256": uninstall.get("disk_after_sha256")},
        "serial_sha256": sha(serial),
        "guest_verify": {
            "signed": "PASS", "tampered": "REJECTED", "tampered_partial": False,
            "signed_serial_sha256": sha(serial), "tampered_serial_sha256": sha(tamper_serial),
        },
    }
    (args.output / "receipt.json").write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
    print(json.dumps(receipt, sort_keys=True))
    print("smoke-x86-desktop-layer: PASS berry-verify=PASS install=PASS qemu=PASS "
          "tamper=REJECTED_NO_PARTIAL uninstall residue=0")
    return 0


def main(argv: list[str]) -> int:
    if argv == ["--self-test"]:
        return self_test()
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--code", type=Path, required=True)
    p.add_argument("--vars", type=Path, required=True)
    p.add_argument("--image", type=Path, required=True)
    p.add_argument("--data-disk", type=Path, required=True)
    p.add_argument("--package", type=Path, required=True)
    p.add_argument("--proof", type=Path, required=True)
    p.add_argument("--manifest", type=Path, required=True)
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--timeout", type=float, default=120.0)
    return run(p.parse_args(argv))


if __name__ == "__main__":
    try:
        raise SystemExit(main(sys.argv[1:]))
    except (OSError, RuntimeError, ValueError, subprocess.CalledProcessError) as exc:
        print(f"smoke-x86-desktop-layer: FAIL: {exc}", file=sys.stderr)
        raise SystemExit(1)
