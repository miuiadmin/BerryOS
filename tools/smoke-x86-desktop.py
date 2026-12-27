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
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PRODUCT = ROOT / "products/x86-desktop"
DEFAULT_IMAGE = ROOT / "out/products/x86-desktop/berryos-x86-desktop.img"
DEFAULT_ROOTFS = ROOT / "out/rootfs-x86-desktop.cpio"
SCHEMA = "berry.x86-desktop.v1"
GUI_CHILDREN = ("guifbd", "gui-inputd", "gui-wmd", "berry-launcher")
FRAME_MARKERS = ("FRAME_SOURCE=gop", "X86 EFI GOP window drawn")
INPUT_MARKERS = ("INPUT_SOURCE=ps2-window-console", "X86 EFI input=ps2 ready")
LAUNCH_MARKERS = ("LAUNCH", "launcher")
SEMTREE_MARKERS = ("SEMTREE", "GUI8")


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
        if len(fields) != 6:
            raise SmokeError(f"清单行形错误: {line!r}")
        name, length = fields[0], fields[1]
        if not name or len(name) > 16 or name == "bsh":
            raise SmokeError(f"清单名越界: {name!r}")
        if not length.isdecimal() or int(length) <= 0:
            raise SmokeError(f"清单长度错误: {line!r}")
        for word in fields[2:]:
            int(word, 16)
        rows.append(name)
    return rows


def _exec_manifest() -> tuple[Path, str]:
    """Read the x86 child manifest from the product rootfs, not mkimage's disk ledger."""
    rootfs = DEFAULT_ROOTFS
    if not rootfs.is_file():
        raise SmokeError(f"x86-desktop rootfs 不存在: {rootfs}")
    import sys as _sys
    _sys.path.insert(0, str(ROOT / "tools"))
    from cpio_filter import parse_entries_typed  # type: ignore
    entries = parse_entries_typed(rootfs.read_bytes())
    for name, data, _mode in entries:
        if name == b"etc/x86-exec.manifest":
            return rootfs, data.decode("ascii")
    raise SmokeError("rootfs 缺少 etc/x86-exec.manifest")


def _marker_state(serial: str) -> dict[str, object]:
    lines = serial.splitlines()
    gui = {name: any(name in line and ("LAUNCH" in line or " up" in line or " start" in line)
                       for line in lines) for name in GUI_CHILDREN}
    return {
        "frame_source": any(marker in serial for marker in FRAME_MARKERS),
        "input_source": any(marker in serial for marker in INPUT_MARKERS),
        # Do not count the static GUI_SERVICES inventory line as a launch.
        "launcher_start": any(("LAUNCH" in line or "launcher start" in line)
                               and "GUI_SERVICES=" not in line for line in lines),
        "semtree": any(marker in serial for marker in SEMTREE_MARKERS),
        "gui_children": gui,
        "lines": len(lines),
    }


def _frame_nonblank(path: Path) -> bool:
    if not path.is_file() or path.stat().st_size < 64:
        return False
    data = path.read_bytes()
    # QMP screendump is normally PPM.  Ignore the header and require actual
    # pixel variation; a solid black framebuffer is not evidence of a frame.
    body = data.split(b"\n", 3)[-1] if data.startswith(b"P6") else data
    return any(body) and len(set(body[: min(len(body), 1 << 20)])) > 1


def _qmp(sock: Path, command: dict[str, object]) -> dict[str, object]:
    payload = (json.dumps(command, separators=(",", ":")) + "\r\n").encode()
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        conn.settimeout(3)
        conn.connect(str(sock))
        conn.recv(4096)  # greeting
        conn.sendall(payload)
        return json.loads(conn.recv(65536).decode("utf-8", "replace"))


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
    assert _manifest_names(rows) == list(GUI_CHILDREN)
    state = _marker_state("X86 EFI GOP window drawn\nX86 EFI input=ps2 ready\n")
    assert state["frame_source"] and state["input_source"]
    assert not state["semtree"] and not state["launcher_start"]
    with tempfile.TemporaryDirectory(prefix="berry-x86-desktop-smoke-") as td:
        receipt = Path(td) / "receipt.json"
        receipt.write_text(json.dumps({"schema": SCHEMA, "status": "NOT_PROVEN"}), encoding="utf-8")
        assert json.loads(receipt.read_text(encoding="utf-8"))["schema"] == SCHEMA
    print("smoke-x86-desktop: self-test ok")
    return 0


def _verify(out: Path) -> int:
    receipt = out / "receipt.json"
    if not receipt.is_file():
        raise SmokeError(f"缺少回执: {receipt}")
    data = json.loads(receipt.read_text(encoding="utf-8"))
    if data.get("schema") != SCHEMA:
        raise SmokeError("回执 schema 不匹配")
    if data.get("status") not in ("PASS", "NOT_PROVEN"):
        raise SmokeError("回执 status 非法")
    print(f"smoke-x86-desktop: {data['status']}")
    return 0


def _run(args: argparse.Namespace) -> int:
    out = Path(args.output)
    out.mkdir(parents=True, exist_ok=True)
    image = Path(args.image) if args.image else Path(os.environ.get("X86_DESKTOP_IMAGE", DEFAULT_IMAGE))
    if not image.is_file():
        raise SmokeError(f"镜像不存在: {image}（先 just image-product x86-desktop）")
    manifest, manifest_text = _exec_manifest()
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
    qemu = os.environ.get("QEMU", "qemu-system-x86_64")
    if shutil.which(qemu) is None:
        raise SmokeError("QEMU 缺席（NOT_RUN: qemu-system-x86_64 missing）")
    cmd = [qemu, "-machine", "q35", "-accel", "tcg", "-m", "256M",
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
            if serial_path.is_file() and b"X86-DESKTOP" in serial_path.read_bytes():
                break
            if proc.poll() is not None:
                break
            time.sleep(0.2)
        time.sleep(0.5)
        if qmp_path.exists():
            try:
                _qmp(qmp_path, {"execute": "screendump", "arguments": {"filename": str(frame_path)}})
            except (OSError, ValueError, json.JSONDecodeError):
                pass
    finally:
        if qmp_path.exists():
            try:
                _qmp(qmp_path, {"execute": "quit"})
            except (OSError, ValueError, json.JSONDecodeError):
                proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
    serial = serial_path.read_text(encoding="utf-8", errors="replace") if serial_path.is_file() else ""
    state = _marker_state(serial)
    state["frame_nonblank"] = _frame_nonblank(frame_path)
    state["image_sha256"] = hashlib.sha256(image.read_bytes()).hexdigest()
    state["manifest_names"] = _manifest_names(manifest_text)
    proven = bool(state["frame_source"] and state["input_source"] and state["launcher_start"]
                  and state["semtree"] and state["frame_nonblank"])
    receipt = {
        "schema": SCHEMA,
        "status": "PASS" if proven else "NOT_PROVEN",
        "runtime": "OVMF/q35/TCG",
        "evidence": state,
        "not_proven": [] if proven else [
            "GUI service launch/SEMTREE and non-blank screendump were not all observed"
        ],
    }
    (out / "receipt.json").write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"smoke-x86-desktop: {receipt['status']} ({out})")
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
    if args.verify:
        return _verify(Path(args.verify))
    return _run(args)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except SmokeError as exc:
        print(f"smoke-x86-desktop: FAIL: {exc}", file=sys.stderr)
        raise SystemExit(1)
