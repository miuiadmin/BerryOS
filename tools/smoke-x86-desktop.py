#!/usr/bin/env python3
"""x86-desktop OVMF/TCG evidence smoke.

The product image uses the existing x86 EFI GOP face and PS/2 window-console
input path.  This tool keeps the evidence split explicit: host self-test and
manifest checks are deterministic; a real OVMF run records GUI/SEMTREE and QMP
screendump observations and marks any absent runtime proof as ``NOT_PROVEN``.

Usage::

    tools/smoke-x86-desktop.py --self-test
    tools/smoke-x86-desktop.py --output out/logs/x86-desktop
    tools/smoke-x86-desktop.py --verify out/logs/x86-desktop

Firmware/image can be overridden with ``--ovmf-code``, ``--ovmf-vars`` and
``--image`` (or ``OVMF_CODE``, ``OVMF_VARS``, ``X86_DESKTOP_IMAGE``).
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import runpy
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

from berry_assemble import product_files
from cpio_filter import FilterError, parse_entries_typed
from imgledger import LedgerError, fat_files

ROOT = Path(__file__).resolve().parents[1]
PRODUCT = ROOT / "products/x86-desktop"
DEFAULT_IMAGE = ROOT / "out/products/x86-desktop/berryos-x86-desktop.img"
SCHEMA = "berry.x86-desktop.v2"
GUI_CHILDREN = ("guifbd", "gui-inputd", "gui-wmd", "berry-launcher")
GOP = runpy.run_path(str(ROOT / "tools/smoke-berrydump-x86.py"))


class SmokeError(RuntimeError):
    pass


def _read(path: Path) -> bytes:
    try:
        return path.read_bytes()
    except OSError as exc:
        raise SmokeError(f"读取失败 {path}: {exc}") from exc


def _manifest_names(text: str) -> list[str]:
    rows: list[str] = []
    for line in text.splitlines():
        fields = line.split()
        if not fields or len(fields) != (7 if fields[0] == "svcmgr" else 6):
            raise SmokeError(f"清单行形错误: {line!r}")
        name, length = fields[0], fields[1]
        if not name or len(name) > 16 or name == "bsh" or name in rows:
            raise SmokeError(f"清单名越界: {name!r}")
        if not length.isdecimal() or int(length) <= 0:
            raise SmokeError(f"清单长度错误: {line!r}")
        for word in fields[2:]:
            int(word, 16)
        rows.append(name)
    return rows


def _artifact(image: Path) -> dict:
    """Bind the receipt to the actual boot disk, including --image overrides."""
    rootfs = fat_files(image, ("/ROOTFS.CPI",))["/ROOTFS.CPI"]
    entries = parse_entries_typed(rootfs)
    files = {name.decode("ascii"): data for name, data, _mode in entries}
    if len(files) != len(entries):
        raise SmokeError("duplicate rootfs entry")
    text = files.get("etc/x86-exec.manifest", b"").decode("ascii")
    names = _manifest_names(text)
    if names != [*GUI_CHILDREN, "svcmgr"]:
        raise SmokeError(f"wrong desktop windows: {names}")
    for name, line in zip(names, text.splitlines()):
        elf = files.get(f"bin/{name}", b"")
        if not elf.startswith(b"\x7fELF") or len(elf) != int(line.split()[1]):
            raise SmokeError(f"manifest ELF mismatch: {name}")
    p = tomllib.loads(_read(PRODUCT / "product.toml").decode())["product"]
    expected = product_files(p["form"], p["name"], p["board"], p["services"], p["capabilities"],
                             p["desktop"]["layer_install"])
    if any(files.get(name) != data for name, data in expected.items()):
        raise SmokeError("boot disk P1 / product mismatch")
    return dict(image_sha256=hashlib.sha256(_read(image)).hexdigest(),
                rootfs_sha256=hashlib.sha256(rootfs).hexdigest(), manifest_names=names)


def _semtree(lines: list[str]) -> bool:
    count = 0
    for line in lines:
        if m := re.fullmatch(r"launcher: SEMTREE (\d+) [0-9a-fA-F]{104}", line):
            if int(m[1]) != count:
                return False
            count += 1
        elif m := re.fullmatch(r"launcher: SEMTREE end n=(\d+) p=([1-9]\d*)", line):
            return count > 0 and int(m[1]) == count
    return False


def _marker_state(serial: str) -> dict[str, object]:
    # Ignore inventory, profile echo, shell prompts and any previous boot.
    lines = serial.rsplit("BERRY x86 EFI kernel ok\n", 1)[-1].splitlines()
    boot = lines[:lines.index("X86 bsh pages ready")] if "X86 bsh pages ready" in lines else lines
    spawns = [m.groups() for line in boot if (m := re.fullmatch(r"svcmgr: spawn (\S+) hp=([1-9]\d*)", line))]
    gifts = [m.groups() for line in boot if (m := re.fullmatch(r"X86 bootstrap (\S+) gifts=([1-8])", line))]
    reaps = [m.groups() for line in boot if (m := re.fullmatch(r"svcmgr: reap (\S+) code=(-?\d+)", line))]
    diag = [line for line in boot if line.startswith("READY_DIAG ")]
    ready = dict(word.split("=", 1) for word in diag[0].split()[1:] if "=" in word) if len(diag) == 1 else {}
    children = {}
    for name in GUI_CHILDREN:
        reason = ("LAUNCH wm absent (no wm client gift)" if name == "berry-launcher"
                  else f"{name}: tier receipt unavailable; park")
        children[name] = dict(process=int(dict(spawns).get(name, 0)), gifts=int(dict(gifts).get(name, 0)),
                              diagnostic=reason if reason in boot else None,
                              reap_code=int(dict(reaps)[name]) if name in dict(reaps) else None)
    launched = [n for n, _ in spawns] == list(GUI_CHILDREN) and len({hp for _, hp in spawns}) == 4
    started = launched and [n for n, _ in gifts] == ["svcmgr", *GUI_CHILDREN]
    rollback = ([n for n, _ in reaps] == list(reversed(GUI_CHILDREN))
                and "svcmgr: preload rolled back" in boot and "X86 init grants revoked" in boot)
    fb = next((line for line in boot if re.fullmatch(
        r"svcmgr: GOP fbinfo [1-9]\d*x[1-9]\d* stride=[1-9]\d* fmt=[01]", line)), None)
    return {
        "frame_source": fb is not None, "gop_vmo": fb,
        "input_source": "X86 bsh console=ps2+gop" in boot,
        "input_service": any(line.startswith("gui-inputd: up ") for line in boot),
        "launcher_start": "LAUNCH ok" in boot,
        "semtree": _semtree(boot),
        "gui_children": children, "four_bootstraps": started,
        "closed_four": "svcmgr: preload unready closed=4" in boot,
        "rollback": rollback, "ready_diag": ready,
        "shell_restored": "X86 bsh pages ready" in lines and "bsh> " in serial,
        "lines": len(lines),
    }


def _frame_nonblank(path: Path) -> bool:
    if not path.is_file():
        return False
    data = path.read_bytes()
    header = re.match(rb"P6\s+([1-9]\d*)\s+([1-9]\d*)\s+255\n", data)
    if not header:
        return False
    body = data[header.end():]
    pixels = int(header[1]) * int(header[2])
    # Compare complete RGB triples: a solid coloured console is not variation.
    return len(body) == 3 * pixels and body != body[:3] * pixels


def _firmware(value: str | None, names: tuple[str, ...]) -> Path | None:
    if value:
        path = Path(value)
        return path if path.is_file() else None
    candidates = []
    for name in names:
        candidates.extend((Path("/opt/homebrew/share/qemu") / name,
                           Path("/usr/local/share/qemu") / name,
                           Path("/usr/share/OVMF") / name,
                           Path("/usr/share/edk2") / name))
    return next((path for path in candidates if path.is_file()), None)


def _self_test() -> int:
    rows = "\n".join(f"{name} 64 1000 1010 1020 1030" for name in GUI_CHILDREN) + "\n"
    assert _manifest_names(rows + "svcmgr 64 1000 1010 1020 1030 1040\n") == [*GUI_CHILDREN, "svcmgr"]
    for bad in (rows + rows, rows + "svcmgr 64 1000 1010 1020 1030\n"):
        try:
            _manifest_names(bad)
        except SmokeError:
            continue
        raise AssertionError("accepted duplicate or unaudited init")
    inventory = "GUI_SERVICES=" + ",".join(GUI_CHILDREN) + "\nFRAME_SOURCE=gop\nLAUNCH wm absent\nGUI8\n"
    state = _marker_state(inventory)
    assert not any(state[k] for k in ("four_bootstraps", "launcher_start", "semtree", "frame_source"))
    cohort = "X86 bootstrap svcmgr gifts=2\n" + "".join(
        f"X86 bootstrap {name} gifts=1\nsvcmgr: spawn {name} hp={i}\n" for i, name in enumerate(GUI_CHILDREN, 1))
    assert _marker_state(cohort)["four_bootstraps"]
    assert not _marker_state(cohort.replace("hp=1", "hp=2"))["four_bootstraps"]
    assert not _marker_state(cohort.replace("X86 bootstrap guifbd", "guifbd"))["four_bootstraps"]
    tree = "LAUNCH ok\nlauncher: SEMTREE 0 " + "ab" * 52 + "\nlauncher: SEMTREE end n=1 p=1\n"
    assert _marker_state(tree)["semtree"] and _marker_state(tree)["launcher_start"]
    assert not _marker_state(tree.replace("n=1", "n=2"))["semtree"]
    assert not _marker_state("X86 bsh pages ready\n" + tree)["launcher_start"]
    undo = "".join(f"svcmgr: reap {name} code=-9\n" for name in reversed(GUI_CHILDREN))
    undo += "svcmgr: preload rolled back\nX86 init grants revoked\n"
    assert _marker_state(undo)["rollback"]
    assert not _marker_state(undo.replace("gui-inputd", "gui-wmd"))["rollback"]
    assert not _marker_state(undo.replace("grants revoked", ""))["rollback"]
    with tempfile.TemporaryDirectory(prefix="berry-x86-desktop-smoke-") as td:
        frame = Path(td) / "frame.ppm"
        frame.write_bytes(b"P6\n2 2\n255\n" + b"\x01\x02\x03" * 4)
        assert not _frame_nonblank(frame)
        frame.write_bytes(_read(frame)[:-1] + b"\x04")
        assert _frame_nonblank(frame)
        frame.write_bytes(_read(frame)[:-1])
        assert not _frame_nonblank(frame)
    print("smoke-x86-desktop: self-test ok")
    return 0


def _receipt(out: Path, artifact: dict) -> dict:
    serial = _read(out / "serial.log")
    text = serial.decode("utf-8", "replace").replace("\r\n", "\n")
    state = _marker_state(text)
    state["serial_sha256"] = hashlib.sha256(serial).hexdigest()
    frame = out / "frame.ppm"
    state["frame_nonblank"] = _frame_nonblank(frame)
    state["frame_sha256"] = hashlib.sha256(_read(frame)).hexdigest() if frame.is_file() else None
    state["ps2_shell_roundtrip"] = bool(re.search(r"bsh> echo ([0-9a-f]{12})\n\1\nbsh> ", text))
    state.update(artifact)
    # A nonblank post-rollback console is not a launcher frame. The supervisor
    # leg independently proves the bounded failure path, not a working desktop.
    diag = state["ready_diag"]
    failed_preload = (state["four_bootstraps"] and state["closed_four"] and state["rollback"]
                      and state["frame_source"] and state["shell_restored"] and state["ps2_shell_roundtrip"]
                      and all(c["diagnostic"] and c["reap_code"] == -9 for c in state["gui_children"].values())
                      and diag.get("state") == "UNREADY" and diag.get("target") == "vblk"
                      and diag.get("policy") == "required" and diag.get("form") == "desktop")
    proven = (state["four_bootstraps"] and state["launcher_start"] and state["semtree"]
              and state["frame_source"] and state["input_service"] and state["frame_nonblank"]
              and not state["rollback"] and not state["shell_restored"])
    state["launcher_frame"] = bool(proven)
    return dict(schema=SCHEMA, status="PASS" if proven else "NOT_PROVEN", runtime="OVMF/q35/TCG",
                supervisor_rollback="PASS" if failed_preload else "NOT_PROVEN", evidence=state,
                not_proven=[key for key in ("four_bootstraps", "frame_source", "input_service", "launcher_start",
                                            "semtree", "frame_nonblank", "launcher_frame") if not state[key]])


def _verify(out: Path, image: Path) -> int:
    data = json.loads(_read(out / "receipt.json"))
    if data != _receipt(out, _artifact(image)):
        raise SmokeError("回执与盘内清单、串口或截屏不匹配")
    print(f"smoke-x86-desktop: {data['status']} supervisor_rollback={data['supervisor_rollback']}")
    return 0


def _run(args: argparse.Namespace) -> int:
    out = Path(args.output).resolve()
    out.mkdir(parents=True, exist_ok=True)
    image = args.image
    if not image.is_file():
        raise SmokeError(f"镜像不存在: {image}（先 just image-product x86-desktop）")
    artifact = _artifact(image)
    code = _firmware(args.ovmf_code or os.environ.get("OVMF_CODE"),
                     ("edk2-x86_64-code.fd", "OVMF_CODE.fd"))
    vars_src = _firmware(args.ovmf_vars or os.environ.get("OVMF_VARS"),
                         ("edk2-i386-vars.fd", "OVMF_VARS.fd", "OVMF_VARS_4M.fd"))
    if code is None or vars_src is None:
        raise SmokeError("OVMF_CODE/OVMF_VARS 缺席；未运行 QEMU（NOT_RUN: firmware missing）")
    var_copy = out / "OVMF_VARS.fd"
    shutil.copyfile(vars_src, var_copy)
    serial_path = out / "serial.log"
    frame_path = out / "frame.ppm"
    qmp_path = out / "qmp.sock"
    for path in (serial_path, frame_path, out / "receipt.json"):
        path.unlink(missing_ok=True)
    qemu = os.environ.get("QEMU", "qemu-system-x86_64")
    if shutil.which(qemu) is None:
        raise SmokeError("QEMU 缺席（NOT_RUN: qemu-system-x86_64 missing）")
    cmd = [qemu, "-machine", "q35", "-accel", "tcg", "-m", "256M", "-no-reboot",
           "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
           "-drive", f"if=pflash,format=raw,file={var_copy}",
           "-drive", f"format=raw,file={image},if=virtio,readonly=on",
           "-display", "none", "-device", "VGA,vgamem_mb=16",
           "-serial", f"file:{serial_path}",
           "-qmp", f"unix:{qmp_path},server=on,wait=off"]
    started = time.monotonic()
    proc = subprocess.Popen(cmd, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        deadline = started + args.timeout
        while time.monotonic() < deadline:
            serial = serial_path.read_bytes() if serial_path.is_file() else b""
            if b"bsh> " in serial:
                challenge = secrets.token_hex(6).encode()
                GOP["send_keyboard"](qmp_path, b"echo " + challenge)
                while time.monotonic() < deadline and not serial_path.read_bytes().endswith(b"\nbsh> "):
                    time.sleep(0.05)
                break
            if b"launcher: SEMTREE end " in serial and b"LAUNCH ok" in serial:
                break
            if proc.poll() is not None:
                raise SmokeError(f"QEMU exited before evidence: {proc.communicate()[1]!r}")
            time.sleep(0.2)
        if qmp_path.exists():
            GOP["qmp_session"](qmp_path, lambda req: req("screendump", {"filename": str(frame_path)}))
    finally:
        if qmp_path.exists():
            try:
                GOP["qmp_session"](qmp_path, lambda req: req("quit", {}))
            except (OSError, ValueError):
                proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
    receipt = _receipt(out, artifact)
    (out / "receipt.json").write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"smoke-x86-desktop: {receipt['status']} supervisor_rollback={receipt['supervisor_rollback']} ({out})")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--verify", metavar="OUT")
    parser.add_argument("--output", default="out/logs/x86-desktop")
    parser.add_argument("--image")
    parser.add_argument("--ovmf-code")
    parser.add_argument("--ovmf-vars")
    parser.add_argument("--timeout", type=float, default=20.0)
    args = parser.parse_args(argv)
    if args.self_test:
        return _self_test()
    args.image = Path(args.image or os.environ.get("X86_DESKTOP_IMAGE", DEFAULT_IMAGE)).resolve()
    if args.verify:
        return _verify(Path(args.verify), args.image)
    return _run(args)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (SmokeError, FilterError, LedgerError, OSError, ValueError) as exc:
        print(f"smoke-x86-desktop: FAIL: {exc}", file=sys.stderr)
        raise SystemExit(1)
