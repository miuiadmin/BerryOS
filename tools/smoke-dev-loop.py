#!/usr/bin/env python3
"""6.4/6.5 development-loop smoke.

Two source edits are compiled with ``mkbui.py``, written to a FAT16 data disk,
and consumed by the explicit UserDebug x86 profile.  The guest emits ARQ/AAK
metadata and semantic-stable lines; this host checker treats those lines as the
only semantic evidence and rejects stale/malformed iterations.
``--arch x86_64`` keeps the FAT16 data-disk path.  ``--arch aarch64`` uses
the ARM64 EFI/pflash path and re-emits the rootfs CPIO as each BUI generation
is prepared; the guest then reads the payload from its rootfs tree.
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
ARM_ROOTFS = ROOT / "rootfs.cpio"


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


def arm_firmware() -> tuple[Path, Path]:
    code = os.environ.get("AAVMF_CODE") or os.environ.get("AAVMF_CODE_X86")
    vars_ = os.environ.get("AAVMF_VARS") or os.environ.get("AAVMF_VARS_X86")
    codes = [code] if code else []
    vars_paths = [vars_] if vars_ else []
    codes += ["/opt/homebrew/share/qemu/edk2-aarch64-code.fd", "/usr/share/AAVMF/AAVMF_CODE.fd"]
    vars_paths += [
        "/opt/homebrew/share/qemu/edk2-aarch64-vars.fd",
        "/opt/homebrew/share/qemu/edk2-arm-vars.fd",
        "/usr/share/AAVMF/AAVMF_VARS.fd",
    ]
    c = next((Path(p) for p in codes if p and Path(p).is_file()), None)
    v = next((Path(p) for p in vars_paths if p and Path(p).is_file()), None)
    if c is None or v is None:
        raise RuntimeError("AAVMF_CODE/AAVMF_VARS not found")
    return c, v


def arm_rootfs(td: Path) -> tuple[Path, Path]:
    """Build two rootfs generations through cpio_filter and return the final one."""
    if not ARM_ROOTFS.is_file():
        raise RuntimeError(f"missing {ARM_ROOTFS}; run just build-user first")
    files = compile_sources(td)
    (td / "BAD.BUI").write_bytes(files["BAD.BUI"])
    marker = td / "dev-loop-debug"
    marker.write_bytes(b"1")
    profile = td / "dev-loop-profile"
    profile.write_text(
        "berryctl reload --app APPDEMO --from /etc/DEV1.BUI\n"
        "berryctl reload --app APPDEMO --from /etc/DEV2.BUI\n"
        "berryctl reload --app APPDEMO --from /etc/BAD.BUI\n"
        "berryctl reload --app APPDEMO --from /etc/DEV1.BUI --expected-generation 0\n"
        "echo dev-loop: PASS iterations=2\n",
        encoding="utf-8",
    )
    first = td / "rootfs-arm64-gen1.cpio"
    second = td / "rootfs-arm64-gen2.cpio"
    run([
        "python3", "-B", "tools/cpio_filter.py", str(ARM_ROOTFS), str(first),
        "--add", f"etc/dev-loop-debug={marker}",
        "--add", f"etc/dev-loop-profile={profile}",
        "--add", f"etc/DEV1.BUI={td / 'ITER1.BUI'}",
    ])
    # Host re-emission is deliberately a second cpio_filter transaction: no
    # alternate transport or FAT dependency is introduced on ARM64.
    run([
        "python3", "-B", "tools/cpio_filter.py", str(first), str(second),
        "--add", f"etc/DEV2.BUI={td / 'ITER2.BUI'}",
        "--add", f"etc/BAD.BUI={td / 'BAD.BUI'}",
    ])
    # Keep the explicit dev-loop entries at the front of the immutable CPIO.
    # The guest uses the existing bounded cpio reader; placing these tiny
    # fixtures first avoids making every `berryctl reload` walk the full GUI
    # archive before it can reach the debug gift.
    from cpio_filter import build_archive_with_modes, parse_entries_typed
    items = parse_entries_typed(second.read_bytes())
    priority = {
        b"etc/dev-loop-debug", b"etc/dev-loop-profile", b"etc/DEV1.BUI",
        b"etc/DEV2.BUI", b"etc/BAD.BUI",
    }
    items = [item for item in items if item[0] in priority] + [item for item in items if item[0] not in priority]
    second.write_bytes(build_archive_with_modes(items))
    return second, files["ITER1.BUI"]


def arm_image(td: Path, rootfs: Path) -> Path:
    host = subprocess.check_output(["just", "--evaluate", "host"], cwd=ROOT, text=True).strip()
    mkimage = TOOLS / "mkimage" / "cargo-target" / host / "release" / "mkimage"
    if not mkimage.is_file():
        raise RuntimeError(f"missing {mkimage}; build tools/mkimage first")
    efi = ROOT / "bootloader/berryboot/out/BERRYBOOT.EFI"
    hello = ROOT / "bootloader/berryboot/hello.txt"
    kernel = subprocess.check_output(["bash", "tools/paths.sh", "kernel"], cwd=ROOT, text=True).strip()
    image = td / "dev-loop-arm64.img"
    run([
        str(mkimage), str(image), "--gpt", "--efi", str(efi), "--hello", str(hello),
        "--kernel", kernel, "--initrd", str(rootfs), "--size-mib", "96",
    ])
    return image


def arm_boot(code: Path, vars_template: Path, image: Path, log: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="berry-dev-loop-arm64-", dir="/tmp") as td:
        vars_copy = Path(td) / "vars.fd"
        shutil.copyfile(vars_template, vars_copy)
        cmd = [
            os.environ.get("QEMU", "qemu-system-aarch64"), "-machine", "virt", "-cpu", "cortex-a72",
            "-m", "256M", "-display", "none", "-monitor", "none", "-serial", f"file:{log}",
            "-no-reboot", "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
            "-drive", f"if=pflash,format=raw,file={vars_copy}",
            "-drive", f"if=none,file={image},format=raw,id=bb,snapshot=on", "-device",
            "qemu-xhci", "-device", "usb-storage,drive=bb", "-global",
            "virtio-mmio.force-legacy=false", "-device", "ramfb",
        ]
        with log.open("wb") as fh:
            proc = subprocess.Popen(cmd, cwd=ROOT, stdout=fh, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 420
            marker = b"dev-loop: PASS iterations=2"
            while time.monotonic() < deadline:
                data = log.read_bytes() if log.exists() else b""
                if marker in data:
                    return
                # The ARM64 boot self-test deliberately exercises expected
                # user D-aborts/BRKs; only a kernel panic is fatal here.
                if b"KERNEL PANIC" in data:
                    raise RuntimeError("ARM64 QEMU failed before dev-loop marker")
                if proc.poll() is not None:
                    raise RuntimeError("ARM64 QEMU exited before dev-loop marker")
                time.sleep(1)
            raise RuntimeError("ARM64 dev-loop marker timeout")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


def arm_verify(log: bytes) -> dict:
    lines = log.decode("utf-8", "replace").splitlines()
    applied = [line for line in lines if "APP_RELOAD ACK" in line and "status=applied" in line]
    semantic = [line for line in lines if "dev-loop: semantic-stable" in line]
    tree = [line for line in lines if "dev-loop: semantic-tree" in line and "status=ok" in line]
    rejected = [line for line in lines if "APP_RELOAD ACK" in line and ("status=rejected" in line or "status=stale" in line)]
    if len(applied) != 2 or len(semantic) != 2 or len(tree) != 2:
        raise RuntimeError(f"expected two applied/semantic/tree lines, got {len(applied)}/{len(semantic)}/{len(tree)}")
    if "generation=1 committed_frame=1" not in applied[0] or "generation=2 committed_frame=2" not in applied[1]:
        raise RuntimeError("ARM64 generation/frame sequence is not 1→2")
    if len(rejected) < 2 or not any("status=stale" in line for line in rejected):
        raise RuntimeError("stale/malformed rejection missing")
    if b"dev-loop: PASS iterations=2" not in log:
        raise RuntimeError("PASS marker missing")
    if b"debug gift unavailable" in log:
        raise RuntimeError("debug gift gate unexpectedly denied ARM64 profile")
    return {
        "schema": "berry.dev-loop-e2e.v1", "status": "PASS", "arch": "aarch64",
        "transport": "rootfs-reemit", "iterations": 2, "applied": len(applied),
        "semantic": len(semantic), "semantic_tree": len(tree), "rejected": len(rejected),
        "log_sha256": hashlib.sha256(log).hexdigest(),
        "not_proven": ["real_device", "arbitrary_third_party_app", "native_code_replacement"],
    }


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
    ap.add_argument("--arch", choices=("x86_64", "aarch64"), default="x86_64")
    ap.add_argument("--output", type=Path, required=True)
    args = ap.parse_args()
    if args.output.exists():
        raise SystemExit("output directory must be new")
    args.output.mkdir(parents=True)
    with tempfile.TemporaryDirectory(prefix="berry-dev-loop-src-", dir="/tmp") as td:
        if args.arch == "aarch64":
            rootfs, _ = arm_rootfs(Path(td))
            image = arm_image(Path(td), rootfs)
            code, vars_template = arm_firmware()
            log = args.output / "console.log"
            arm_boot(code, vars_template, image, log)
            receipt = arm_verify(log.read_bytes())
        else:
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
