#!/usr/bin/env python3
"""6.4 x86 headless dev-loop smoke.

Two source edits are compiled with ``mkbui.py``, written to a FAT16 data disk,
and consumed by the explicit UserDebug x86 profile.  The guest emits ARQ/AAK
metadata and semantic-stable lines; this host checker treats those lines as the
only semantic evidence and rejects stale/malformed iterations.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
IMAGE = ROOT / "out/products/x86-headless/berryos-x86-headless.img"
DATA = ROOT / "out/x86-headless-data.img"


def run(cmd: list[str], *, cwd: Path = ROOT, env: dict[str, str] | None = None) -> None:
    subprocess.run(cmd, cwd=cwd, env=env, check=True)


def ovmf() -> tuple[Path, Path]:
    code = os.environ.get("OVMF_CODE") or os.environ.get("OVMF_CODE_X86")
    vars_ = os.environ.get("OVMF_VARS") or os.environ.get("OVMF_VARS_X86")
    codes = [code] if code else []
    vars_paths = [vars_] if vars_ else []
    codes += ["/opt/homebrew/share/qemu/edk2-x86_64-code.fd", "/usr/share/OVMF/OVMF_CODE.fd"]
    vars_paths += ["/opt/homebrew/share/qemu/edk2-i386-vars.fd", "/usr/share/OVMF/OVMF_VARS.fd"]
    c = next((Path(p) for p in codes if p and Path(p).is_file()), None)
    v = next((Path(p) for p in vars_paths if p and Path(p).is_file()), None)
    if c is None or v is None:
        raise RuntimeError("OVMF_CODE/OVMF_VARS not found")
    return c, v


def make_data(files: dict[str, bytes], path: Path) -> None:
    import sys
    sys.path.insert(0, str(TOOLS))
    import mkfat  # noqa: E402
    puts = [(f"/{name}".encode("ascii"), body) for name, body in files.items()]
    vol, _ = mkfat.build_volume_puts(puts, mkfat.DATA_DISK_VOL_SECTORS, fat16=True,
                                     hidden=mkfat.DATA_DISK_HIDDEN)
    disk = bytearray(mkfat.DATA_DISK_SECTORS * mkfat.SECTOR)
    disk[:len(mkfat.DATA_HOST_PATTERN)] = mkfat.DATA_HOST_PATTERN
    disk[mkfat.DATA_DISK_HIDDEN * mkfat.SECTOR:] = vol
    path.write_bytes(disk)


def compile_sources(td: Path) -> dict[str, bytes]:
    srcs = {
        "ITER1.BUI.TOML": '[[node]]\nkind="root"\nlabel="Tree One"\n[[node]]\nkind="text"\nlabel="first"\n',
        "ITER2.BUI.TOML": '[[node]]\nkind="root"\nlabel="Tree Two"\n[[node]]\nkind="text"\nlabel="second"\n',
    }
    out: dict[str, bytes] = {}
    for name, text in srcs.items():
        p = td / name
        p.write_text(text, encoding="utf-8")
        dst = td / name.replace(".TOML", "")
        run(["python3", "-B", "tools/mkbui.py", "pack", str(p), "-o", str(dst)])
        out[dst.name] = dst.read_bytes()
    out["BAD.BUI"] = b"BUI1\x01\x00\x01\x00\x80\x00\x00"
    return out


def ensure_dev_image() -> None:
    # The ordinary product image intentionally lacks the debug gift.  Rebuild
    # once with the explicit dev profile rather than weakening production boot.
    if IMAGE.is_file() and b"etc/dev-loop-debug" in IMAGE.read_bytes():
        return
    env = os.environ.copy()
    env["X86_PROFILE"] = "products/x86-headless/profile.dev-loop.bsh"
    env["X86_DEV_LOOP"] = "1"
    run(["just", "image-product", "x86-headless"], env=env)


def boot(code: Path, vars_template: Path, image: Path, data: Path, log: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="berry-dev-loop-", dir="/tmp") as td:
        vars_copy = Path(td) / "vars.fd"
        shutil.copyfile(vars_template, vars_copy)
        cmd = [
            "qemu-system-x86_64", "-machine", "q35", "-accel", "tcg", "-m", "256",
            "-display", "none", "-monitor", "none", "-serial", f"file:{log}",
            "-nic", "none", "-no-reboot", "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
            "-drive", f"if=pflash,format=raw,file={vars_copy}",
            "-drive", f"if=none,id=os,format=raw,snapshot=on,file={image}",
            "-device", "qemu-xhci", "-device", "usb-storage,drive=os,bootindex=0",
            "-drive", f"if=none,id=data,format=raw,file={data}",
            "-device", "virtio-blk-pci,drive=data,disable-legacy=on", "-vga", "none",
        ]
        with log.open("wb") as fh:
            proc = subprocess.Popen(cmd, stdout=fh, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 180
            marker = b"dev-loop: PASS iterations=2"
            while time.monotonic() < deadline:
                if marker in log.read_bytes() if log.exists() else False:
                    break
                if proc.poll() is not None:
                    raise RuntimeError("QEMU exited before dev-loop marker")
                time.sleep(1)
            else:
                raise RuntimeError("dev-loop marker timeout")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


def verify(log: bytes) -> dict:
    lines = log.decode("utf-8", "replace").splitlines()
    applied = [line for line in lines if "APP_RELOAD ACK" in line and "status=applied" in line]
    semantic = [line for line in lines if "dev-loop: semantic-stable" in line]
    rejected = [line for line in lines if "APP_RELOAD ACK" in line and ("status=rejected" in line or "status=stale" in line)]
    if len(applied) != 2 or len(semantic) != 2:
        raise RuntimeError(f"expected two applied/semantic lines, got {len(applied)}/{len(semantic)}")
    if len(rejected) < 2 or not any("status=stale" in line for line in rejected):
        raise RuntimeError("stale/malformed rejection missing")
    if b"dev-loop: PASS iterations=2" not in log:
        raise RuntimeError("PASS marker missing")
    if b"debug gift unavailable" in log:
        raise RuntimeError("debug gift gate unexpectedly denied dev profile")
    return {"schema": "berry.dev-loop-e2e.v1", "status": "PASS", "iterations": 2,
            "applied": len(applied), "semantic": len(semantic), "rejected": len(rejected),
            "log_sha256": hashlib.sha256(log).hexdigest(),
            "not_proven": ["arm64_guest_loop", "arbitrary_third_party_app", "native_code_replacement"]}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--output", type=Path, required=True)
    args = ap.parse_args()
    if args.output.exists():
        raise SystemExit("output directory must be new")
    args.output.mkdir(parents=True)
    with tempfile.TemporaryDirectory(prefix="berry-dev-loop-src-", dir="/tmp") as td:
        files = compile_sources(Path(td))
        data = Path(td) / "data.img"
        make_data(files, data)
        ensure_dev_image()
        code, vars_template = ovmf()
        log = args.output / "console.log"
        boot(code, vars_template, IMAGE, data, log)
        receipt = verify(log.read_bytes())
    (args.output / "receipt.json").write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(json.dumps(receipt, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
