#!/usr/bin/env python3
"""OVMF smoke for the signed x86 desktop layer on the headless product.

The product data disk is an uninstalled inbox. Only the guest writes the
transaction disk after delivery. Each cold boot gets fresh firmware vars.
The old host installation/uninstallation controls use a separate disk.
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
SCHEMA = "berry.x86-desktop-layer-smoke.v2"
STATUS_SCHEMA = "berry.x86-desktop-status.v1"
GUI_MARKERS = (b"X86 bootstrap guifbd", b"gui-inputd: up", b"gui-wmd: up", b"LAUNCH ok")
CHALLENGE = "X86LAYER"
PROMPT = b"bsh> "
PUBLISHED = "DESKMAN.JSN\nDESKTOP.BAP\nDESKTOP.SIG\nHOSTPAT.TXT"
MISSING = "layer file not found"
BAD_HASH = "desktop layer package SHA-256 differs from manifest"


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def status_record(state: str, gate: bool, digest: str | None = None) -> dict:
    if state not in {"clean", "staged", "installed", "unknown"} or type(gate) is not bool:
        raise ValueError("bad status expectation")
    if state in {"staged", "installed"}:
        if not isinstance(digest, str) or len(digest) != 64 or set(digest) - set("0123456789abcdef"):
            raise ValueError("missing signed layer digest")
    elif digest is not None:
        raise ValueError("unverified state cannot have a digest")
    return dict(schema=STATUS_SCHEMA, state=state, package_sha256=digest, tx_gate=gate,
                runtime="NOT_PROVEN")


def status_query(state: str, gate: bool, digest: str | None = None) -> tuple[str, str]:
    # Compare the actual guest response including field types and boundaries.
    return ("desktop status --json", json.dumps(status_record(state, gate, digest), separators=(",", ":")))


def dialogue_ok(blob: bytes, exchanges: list[tuple[str, str]], debug: bool) -> bool:
    # Require exact command/result boundaries, including the challenge answer,
    # not just words that might be present in the command echo or a file name.
    prefix, prompt, body = blob.replace(b"\r\n", b"\n").partition(PROMPT)
    expected = b"".join((cmd + "\n" + (reply + "\n" if reply else "")).encode() + PROMPT
                        for cmd, reply in exchanges)
    return (bool(prompt) and body == expected and b"X86 bsh ELF pinned" in prefix
            and (b"DEBUG gate on build=userdebug" in prefix) == debug
            and not any(marker in blob for marker in (*GUI_MARKERS, b"panic")))


def self_test() -> int:
    rc = layer["self_test"]()
    if rc:
        return rc
    exchanges = [("fatls", "HOSTPAT.TXT"), ("echo TOKEN", "TOKEN")]
    sample = b"X86 bsh ELF pinned\nbsh> fatls\nHOSTPAT.TXT\nbsh> echo TOKEN\nTOKEN\nbsh> "
    assert dialogue_ok(sample, exchanges, False)
    assert not dialogue_ok(sample, exchanges, True)
    assert not dialogue_ok(sample.replace(b"\nTOKEN\n", b"\n"), exchanges, False)
    assert not dialogue_ok(sample.replace(b"HOSTPAT.TXT", b"INSTALL.JSN"), exchanges, False)
    assert not dialogue_ok(b"LAUNCH ok\n" + sample, exchanges, False)
    query = status_query("installed", False, "a" * 64)
    receipt = b"X86 bsh ELF pinned\nbsh> " + ("\n".join(query) + "\nbsh> ").encode()
    assert dialogue_ok(receipt, [query], False)
    for old, new in [(b'"installed"', b'"staged"'), (b'false', b'true'), (b'false', b'0'),
                     (b'"NOT_PROVEN"', b'"RUNNING"'), (b'a' * 64, b'b' * 64),
                     (b'"state":', b'"state":"installed","state":')]:
        assert not dialogue_ok(receipt.replace(old, new), [query], False)
    print(json.dumps({"schema": SCHEMA, "host": "PASS", "qemu": "NOT_RUN",
                      "runtime_start": "NOT_STARTED", "negative": "PASS"}, sort_keys=True))
    print("smoke-x86-desktop-layer: self-test PASS")
    return 0


def boot_headless(args: argparse.Namespace, data_disk: Path, log: str,
                  exchanges: list[tuple[str, str]], token: str, *, debug: bool = False) -> bytes:
    exchanges = exchanges + [("echo " + token, token)]
    with tempfile.TemporaryDirectory(prefix="berry-x86-layer-vars-") as td:
        guest_vars = Path(td) / "vars.fd"
        shutil.copyfile(args.vars, guest_vars)
        cmd = ["qemu-system-x86_64", "-machine", "q35", "-accel", "tcg", "-m", "256",
               "-display", "none", "-monitor", "none", "-serial", "stdio", "-nic", "none",
               "-no-reboot", "-drive", f"if=pflash,format=raw,readonly=on,file={args.code}",
               "-drive", f"if=pflash,format=raw,file={guest_vars}",
               "-drive", f"if=none,id=os,format=raw,snapshot=on,file={args.image}",
               "-device", "qemu-xhci", "-device", "usb-storage,drive=os,bootindex=0",
               "-drive", f"if=none,id=data,format=raw,file={data_disk}",
               "-device", "virtio-blk-pci,drive=data,disable-legacy=on", "-vga", "none"]
        if debug:
            cmd += ["-fw_cfg", "name=opt/berry/debug-gift,string=1",
                    "-fw_cfg", "name=opt/berry/build-type,string=userdebug"]
        proc = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT)
        data = bytearray(); sent = 0
        deadline = time.monotonic() + args.timeout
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
                if data.count(PROMPT) == sent + 1:
                    if sent == len(exchanges):
                        break
                    proc.stdin.write((exchanges[sent][0] + "\n").encode())
                    proc.stdin.flush(); sent += 1
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill(); proc.wait()
        (args.output / log).write_bytes(bytes(data))
    blob = bytes(data)
    if not dialogue_ok(blob, exchanges, debug):
        raise SystemExit(f"guest dialogue, gate or headless check failed: {args.output / log}")
    print(f"{log}: PASS serial={len(blob)}B sha256={sha(blob)}", flush=True)
    return blob


def guest_transactions(args: argparse.Namespace, inbox: bytes, info: dict, base: bytes) -> dict:
    digest = info["package_sha256"]
    verified = f"berry-verify: desktop layer PASS id=desktop-env assets=6 sha256={digest}"
    ledger = layer["guest_ledger"](digest)
    files = layer["fat_files"](inbox)
    source = {k: files[v] for k, v in layer["INBOX"].items()}
    if source != {b"DESKTOP.BAP": args.package.read_bytes(), b"DESKTOP.SIG": args.proof.read_bytes(),
                  b"DESKMAN.JSN": args.manifest.read_bytes()}:
        raise SystemExit("inbox differs from supplied package/proof/manifest")
    disk = args.output / "guest.img"
    disk.write_bytes(inbox)
    # The same signed image must not accept a shell-variable imitation of
    # the boot grant. Neither command is allowed to write in this boot.
    closed = boot_headless(args, disk, "console-gate.log", [
        ("BERRY_X86_LAYER_TX=1", ""),
        status_query("staged", False, digest), ("echo $?", "0"),
        ("desktop install", "desktop-install: status=REJECTED reason=UserDebug gate closed"),
        ("desktop-install", "desktop-install: status=REJECTED reason=UserDebug gate closed"),
        ("desktop-uninstall", "desktop-uninstall: status=REJECTED reason=UserDebug gate closed"),
        ("echo $?", "1")], "X86GATE")
    if disk.read_bytes() != inbox:
        raise SystemExit("closed gate changed inbox")

    install = boot_headless(args, disk, "console-install.log", [
        ("fatls", "BMAN.JSN\nBUNDLE.BAP\nBUNDLE.SIG\nHOSTPAT.TXT"),
        status_query("staged", True, digest),
        ('desktop install ""', 'usage: desktop status [--json] | install [BUNDLE.BAP] | uninstall'),
        ("echo $?", "2"),
        ("berry-verify BUNDLE.BAP", verified),
        ("desktop install BUNDLE.BAP", f"desktop-install: status=PASS files=3 started=false sha256={digest}"),
        ("echo $?", "0"), ("fatls", PUBLISHED + "\nINSTALL.JSN"),
        status_query("installed", True, digest),
        ("fatread INSTALL.JSN", ledger.decode().rstrip())], "X86INSTALL", debug=True)
    committed = disk.read_bytes()
    if committed != layer["data_disk"]({**source, layer["LEDGER"]: ledger}):
        raise SystemExit("guest install differs from expected disk bytes")
    layer["inspect"](disk, "guest", args.trusted_key)
    (args.output / "guest-installed.img").write_bytes(committed)
    # No host operation below changes guest.img. A fresh no-gift boot must
    # recognize the installed media without acquiring write authorization.
    locked = boot_headless(args, disk, "console-installed-locked.log", [
        ("BERRY_X86_LAYER_TX=1", ""), status_query("installed", False, digest),
        ("echo $?", "0"),
        ("desktop uninstall", "desktop-uninstall: status=REJECTED reason=UserDebug gate closed"),
        ("echo $?", "1"),
        ("desktop status", f"desktop: status layer=installed sha256={digest} tx_gate=false runtime=NOT_PROVEN"),
    ], "X86LOCKED")
    if disk.read_bytes() != committed:
        raise SystemExit("read-only boot changed the committed layer")
    uninstall = boot_headless(args, disk, "console-uninstall.log", [
        status_query("installed", True, digest),
        ("fatread INSTALL.JSN", ledger.decode().rstrip()), ("berry-verify DESKTOP.BAP", verified),
        ("desktop uninstall", "desktop-uninstall: status=PASS residue_zero=true files=0 handles=0 "
         f"processes=0 started=false sha256={digest}"), ("echo $?", "0"),
        status_query("clean", True),
        ("fatls", "HOSTPAT.TXT")], "X86UNINSTALL", debug=True)
    restored = disk.read_bytes()
    if restored != base:
        raise SystemExit("guest uninstall left non-baseline bytes")
    reboot = boot_headless(args, disk, "console-clean.log", [
        status_query("clean", False), ("echo $?", "0"),
        ("fatls", "HOSTPAT.TXT"), ("fatread HOSTPAT.TXT", mkfat.DATA_HOST_PATTERN.decode().rstrip()),
        ("fatread INSTALL.JSN", "bsh: fatread: INSTALL.JSN: not found"),
        ("berry-verify DESKTOP.BAP", "berry-verify: desktop layer REJECTED reason=" + MISSING)], "X86CLEAN")
    if disk.read_bytes() != base:
        raise SystemExit("clean reboot changed restored disk")

    staged = {n: files[n] for n in layer["INBOX"].values()}
    flipped = bytearray(staged[b"BUNDLE.BAP"]); flipped[len(flipped) // 2] ^= 1
    with tempfile.TemporaryDirectory(prefix="berry-layer-foreign-") as td:
        foreign, _ = layer["dev_keypair"](Path(td) / "test-only")
        foreign_sig = layer["sign_manifest"](foreign, staged[b"BMAN.JSN"])
    # This case is a real, well-formed signature, just not from the key that
    # was pinned in the OS. A changed manifest must also fail before install.
    altered = staged[b"BMAN.JSN"].replace(digest.encode(), sha(flipped).encode())
    if altered == staged[b"BMAN.JSN"]:
        raise SystemExit("manifest binding fixture not exercised")
    cases = {
        "tamper": ({**staged, b"BUNDLE.BAP": bytes(flipped)}, BAD_HASH),
        "missing": ({n: v for n, v in staged.items() if n != b"BMAN.JSN"}, MISSING),
        "proof": ({**staged, b"BUNDLE.SIG": b"!" + staged[b"BUNDLE.SIG"][1:]}, "desktop layer proof rejected"),
        "legacy": ({**staged, b"BUNDLE.SIG": layer["PROOF"]}, "desktop layer proof rejected"),
        "foreign": ({**staged, b"BUNDLE.SIG": foreign_sig}, "desktop layer signature rejected"),
        "manifest": ({**staged, b"BUNDLE.BAP": bytes(flipped), b"BMAN.JSN": altered}, "desktop layer signature rejected"),
        "ledger": ({**source, b"INSTALL.JSN": b"!" + ledger[1:]}, "install receipt mismatch"),
    }
    negatives = {}
    for name, (members, reason) in cases.items():
        negative_disk = args.output / f"guest-{name}.img"
        before = layer["data_disk"](members)
        negative_disk.write_bytes(before)
        cmd = "desktop-uninstall" if name == "ledger" else "desktop-install"
        steps = [] if name == "ledger" else [
            ("berry-verify BUNDLE.BAP", "berry-verify: desktop layer REJECTED reason=" + reason)]
        steps += [status_query("unknown", True), ("echo $?", "1"),
                  (cmd, f"{cmd}: status=REJECTED reason={reason}"), ("echo $?", "1")]
        serial = boot_headless(args, negative_disk, f"console-guest-{name}.log", steps,
                               "X86" + name.upper(), debug=True)
        after = negative_disk.read_bytes()
        if after != before:
            raise SystemExit(f"{name}: rejected guest transaction mutated disk")
        negatives[name] = {"op": cmd, "status": "REJECTED", "reason": reason,
                           "partial_uninstall" if name == "ledger" else "partial_install": False,
                           "disk_before_sha256": sha(before), "disk_after_sha256": sha(after),
                           "serial_sha256": sha(serial)}
    # A clean directory does not imply clean media: model a lost final scrub.
    dirty = args.output / "guest-residue.img"
    dirty_bytes = base[:-1] + b"!"
    dirty.write_bytes(dirty_bytes)
    refused = boot_headless(args, dirty, "console-guest-residue.log", [
        ("fatls", "HOSTPAT.TXT"), status_query("unknown", False), ("echo $?", "1"),
    ], "X86RESIDUE")
    if dirty.read_bytes() != dirty_bytes:
        raise SystemExit("status modified dirty free space")
    return {
        "status_probe": {
            "schema": STATUS_SCHEMA, "states": ["staged", "installed", "clean"],
            "locked_install": status_record("installed", False, digest),
            "locked_serial_sha256": sha(locked), "locked_disk_unchanged": True,
            "dirty_free_space": "REJECTED", "dirty_serial_sha256": sha(refused),
        },
        "gate_closed": {"status": "REJECTED", "serial_sha256": sha(closed), "unchanged": True},
        "install": {**json.loads(ledger), "serial_sha256": sha(install),
                    "disk_before_sha256": sha(inbox), "disk_after_sha256": sha(committed)},
        "uninstall": {"schema": layer["SCHEMA"], "op": "uninstall", "status": "PASS",
                      "package_sha256": digest, "desktop_started": False, "residue_zero": True,
                      "files": 0, "handles": 0, "processes": 0, "archive_entries": [],
                      "disk_before_sha256": sha(committed), "disk_after_sha256": sha(restored),
                      "serial_sha256": sha(uninstall)},
        "clean_reboot": {"status": "PASS", "disk_sha256": sha(base), "serial_sha256": sha(reboot)},
        "negative": negatives,
    }


def run(args: argparse.Namespace) -> int:
    for path in (args.code, args.vars, args.image, args.data_disk, args.package,
                 args.proof, args.manifest, args.trusted_key):
        if not path.is_file():
            raise SystemExit(f"missing layer smoke input: {path}")
    if args.output.exists():
        raise SystemExit("--output must be a new directory")
    args.output.mkdir(parents=True)
    product_disk_before = args.data_disk.read_bytes()
    info = layer["verify_layer"](args.package, args.proof, args.manifest, args.trusted_key)
    layer["inspect"](args.data_disk, "inbox", args.trusted_key)
    base = bytes(mkfat.build_data_disk()[0])
    transactions = guest_transactions(args, product_disk_before, info, base)

    # Separate 4.14 control disk. Never host-install, repair or uninstall the
    # guest transaction disk, even if a serial or disk check fails.
    installed = args.output / "data-installed.img"
    installed.write_bytes(base)
    install_receipt = layer["install"](installed, args.package, args.proof, args.manifest,
                                        args.output / "install-receipt.json", args.trusted_key)
    layer["inspect"](installed, "installed", args.trusted_key)
    serial = boot_headless(args, installed, "console.log", [
        ("fatls", PUBLISHED), ("berry-verify DESKTOP.BAP",
        f"berry-verify: desktop layer PASS id=desktop-env assets=6 sha256={info['package_sha256']}"),
        # The legacy host control has no guest transaction ledger.
        status_query("unknown", False), ("echo $?", "1")], CHALLENGE)
    if sha(installed.read_bytes()) != install_receipt["disk_after_sha256"]:
        raise SystemExit("guest verification changed the host control disk")
    # Tamper negative on a clean base copy: one flipped byte, no partial install.
    clean = args.output / "data-clean.img"
    clean.write_bytes(base)
    tampered = args.output / "desktop-env.tampered.bap"
    blob = bytearray(args.package.read_bytes()); blob[len(blob) // 2] ^= 1
    tampered.write_bytes(blob)
    tamper_receipt = args.output / "tamper-receipt.json"
    try:
        layer["install"](clean, tampered, args.proof, args.manifest, tamper_receipt, args.trusted_key)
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
    tamper_before = layer["data_disk"]({b"DESKTOP.SIG": args.proof.read_bytes(),
                                        b"DESKMAN.JSN": args.manifest.read_bytes(), b"TAMPER.BAP": bytes(blob)})
    tamper_disk.write_bytes(tamper_before)
    tamper_serial = boot_headless(args, tamper_disk, "console-tamper.log", [
        ("berry-verify TAMPER.BAP", "berry-verify: desktop layer REJECTED reason=" + BAD_HASH)], "X86TAMPER")
    if tamper_disk.read_bytes() != tamper_before:
        raise SystemExit("guest tamper verifier did not reject without disk mutation")
    # Uninstall from the booted control copy; the product disk stays staged.
    uninstall_receipt = args.output / "uninstall-receipt.json"
    layer["uninstall"](installed, uninstall_receipt, args.trusted_key)
    uninstall = json.loads(uninstall_receipt.read_text(encoding="utf-8"))
    if (uninstall.get("status") != "PASS" or uninstall.get("residue_zero") is not True
            or installed.read_bytes() != base):
        raise SystemExit(f"uninstall leg drift: {uninstall}")
    if args.data_disk.read_bytes() != product_disk_before:
        raise SystemExit("product data disk changed during smoke")
    receipt = {
        "schema": SCHEMA, "qemu": "PASS", "headless": True, "desktop_started": False,
        "runtime_start": "NOT_STARTED", "challenge": CHALLENGE,
        "gui_markers": [], "fatls_layer_files": ["DESKTOP.BAP", "DESKTOP.SIG", "DESKMAN.JSN"],
        "image_sha256": sha(args.image.read_bytes()), "package_sha256": info["package_sha256"],
        "trusted_key_sha256": sha(args.trusted_key.read_bytes()), "signature": "Ed25519",
        "product_disk_sha256": sha(product_disk_before),
        "install_receipt": install_receipt, "guest_transaction": transactions,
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
          "tamper=REJECTED_NO_PARTIAL uninstall residue=0 guest_install=PASS "
          f"guest_uninstall=PASS clean_reboot=PASS guest_negative={len(transactions['negative'])} gate_closed=PASS")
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
    p.add_argument("--trusted-key", type=Path, required=True)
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
