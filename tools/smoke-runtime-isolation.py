#!/usr/bin/env python3
"""Runtime isolation evidence: UserDebug handle-table gift + forged-handle fault.

The host self-test checks the wiring and receipt contract.  The ARM64 leg builds
non-shipping A/B fixtures in a disposable rootfs, runs them under QEMU, and
requires the real metadata receipt from svcmgr.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import time
import tomllib

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
USER = ROOT / "user"
TARGET = "aarch64-unknown-linux-musl"


def require(cond: bool, msg: str) -> None:
    if not cond:
        raise RuntimeError(msg)


def host_self_test() -> None:
    svcmgr = (USER / "bins/svcmgr/src/main.rs").read_text(encoding="utf-8")
    sys = (USER / "berry-sys/src/lib.rs").read_text(encoding="utf-8")
    a = (TOOLS / "fixtures/berry-iso-a.rs").read_text(encoding="utf-8")
    b = (TOOLS / "fixtures/berry-iso-b.rs").read_text(encoding="utf-8")
    require("RUNTIME_DEBUG_SERVER" in svcmgr and "runtime_debug_serve" in svcmgr,
            "svcmgr UserDebug gift server missing")
    require("runtime_debug_arm();" in svcmgr and "!prod_form()" in svcmgr,
            "production gate missing")
    require("berry_process_debug_dump" in sys and "HANDLE_DUMP_MAGIC" in sys,
            "existing process_stats debug extension missing")
    require("RUNTIME_DEBUG_REGISTER_VMO" in a and "iso-a-vmo-write" in a,
            "owner fixture missing registration marker")
    require("BERRY_ERR_BAD_HANDLE" in b and "RUNTIME_DEBUG_DUMP_PROCESS" in b,
            "outsider fixture missing forged-handle/dump request")
    require("runtime_isolation=PROVEN(sim)" in svcmgr,
            "PROVEN(sim) receipt anchor missing")
    require("boot=qemu-virt-tcg" in svcmgr and "runtime_isolation NOT_PROVEN=" in svcmgr,
            "boot shape or NOT_PROVEN receipt scope missing")
    require("handle_table_enum=NOT_PROVEN(sim)" in svcmgr,
            "unobserved handle-table scope missing")
    print("runtime-isolation self-test: wiring, production gate, forged handle, and receipt contract PASS")


def build_fixture(tmp: Path, fixture: str) -> Path:
    template = USER / "bins/appquiet"
    manifest = (template / "Cargo.toml").read_text(encoding="utf-8")
    manifest = manifest.replace("path = \"../../", "path = \"../../../")
    deps = "[dependencies]\n"
    require(manifest.count(deps) == 1, "APPQUIET dependency layout changed")
    manifest = manifest.replace(
        deps,
        deps
        + 'berry-fsclient = { path = "../../../berry-fsclient" }\n'
        + 'berry-fsproto = { path = "../../../berry-fsproto" }\n'
        + 'berry-sys = { path = "../../../berry-sys" }\n'
        + 'berry-libc = { path = "../../../berry-libc" }\n',
    )
    (tmp / "Cargo.toml").write_text(manifest, encoding="utf-8")
    (tmp / "src").mkdir(parents=True)
    shutil.copyfile(TOOLS / "fixtures" / fixture, tmp / "src/main.rs")
    lock = (template / "Cargo.lock").read_text(encoding="utf-8")
    edge = 'dependencies = [\n "berry-sdk",\n]'
    require(lock.count(edge) == 1 and tomllib.loads(lock)["package"][0]["name"] == "appquiet",
            "APPQUIET lock layout changed")
    (tmp / "Cargo.lock").write_text(
        lock.replace(edge, 'dependencies = [\n "berry-fsclient",\n "berry-fsproto",\n "berry-libc",\n "berry-sdk",\n "berry-sys",\n]'),
        encoding="utf-8",
    )
    host = subprocess.check_output(["rustc", "--print", "host-tuple"], text=True).strip()
    env = dict(
        os.environ,
        CARGO_TARGET_DIR=str(tmp / "target"),
        RUSTFLAGS="",
        CARGO_ENCODED_RUSTFLAGS="\x1f".join(
            ["-C", f"linker={TOOLS / 'berry-ld'}", "-C", "linker-flavor=ld.lld", "-C", "link-arg=-zmax-page-size=4096"]
        ),
    )
    subprocess.run(["cargo", "build", "--release", "--locked", "--offline", "--target", TARGET],
                   cwd=tmp, env=env, check=True)
    return tmp / "target" / TARGET / "release" / "appquiet"


def package(stage: Path, manifest: Path, entry: str, elf: Path, package_path: Path) -> None:
    (stage / "bin").mkdir(parents=True)
    shutil.copyfile(elf, stage / "bin" / entry)
    text = manifest.read_text(encoding="utf-8")
    require("console = false" in text and "fs =" not in text, "unexpected fixture manifest grants")
    text = text.replace("console = false", "console = true\nfs = [\"$appdata\"]")
    text = text.replace("id = \"APPQUIET\"", f'id = "{entry.upper() if entry != "contacts" else "CONTACTS"}"')
    text = text.replace("bin/appquiet", f"bin/{entry}")
    (stage / "manifest.toml").write_text(text, encoding="utf-8")
    host = subprocess.check_output(["rustc", "--print", "host-tuple"], text=True).strip()
    mkapp = TOOLS / "mkapp" / "cargo-target" / host / "release" / "mkapp"
    subprocess.run([mkapp, package_path, stage], cwd=USER, check=True)


def prepare(tmp: Path) -> Path:
    a_dir, b_dir = tmp / "a", tmp / "b"
    a_dir.mkdir(); b_dir.mkdir()
    elf_a = build_fixture(a_dir, "berry-iso-a.rs")
    elf_b = build_fixture(b_dir, "berry-iso-b.rs")
    package(tmp / "stage-a", USER / "bins/appquiet/manifest.toml", "appquiet", elf_a, tmp / "APPQUIET.bap")
    package(tmp / "stage-b", USER / "bins/appquiet/manifest.toml", "contacts", elf_b, tmp / "CONTACTS.bap")
    sentinel = tmp / "runtime-isolation"
    sentinel.write_bytes(b"1")
    source = (TOOLS / "rootfs-manifest.toml").read_text(encoding="utf-8")
    source = source.replace(
        '"app/APPQUIET.bap" = "userbins/app/APPQUIET.bap"',
        f'"app/APPQUIET.bap" = "{(tmp / "APPQUIET.bap").relative_to(USER).as_posix()}"',
    )
    source = source.replace(
        '"app/CONTACTS.bap" = "userbins/app/CONTACTS.bap"',
        f'"app/CONTACTS.bap" = "{(tmp / "CONTACTS.bap").relative_to(USER).as_posix()}"',
    )
    marker_entry = f'"etc/runtime-isolation" = "{sentinel.relative_to(USER).as_posix()}"\n'
    require("\n[symlinks]\n" in source, "rootfs manifest missing symlink section")
    source = source.replace("\n[symlinks]\n", "\n" + marker_entry + "\n[symlinks]\n", 1)
    recipe = tmp / "rootfs.toml"
    recipe.write_text(source, encoding="utf-8")
    host = subprocess.check_output(["rustc", "--print", "host-tuple"], text=True).strip()
    mkcpio = TOOLS / "mkcpio" / "cargo-target" / host / "release" / "mkcpio"
    archive = tmp / "runtime-isolation.cpio"
    subprocess.run([mkcpio, archive, "--manifest", recipe], cwd=USER, check=True)
    return archive


def qemu_leg(output: Path, timeout: int) -> None:
    smoke = runpy.run_path(str(TOOLS / "smoke-app-grants.py"))
    kernel = smoke["command"]("bash", "tools/paths.sh", "kernel")
    with tempfile.TemporaryDirectory(prefix="berry-runtime-isolation-", dir=USER / "userbins") as td:
        rootfs = prepare(Path(td))
        require(rootfs.stat().st_size <= 32 * 1024**2, "fixture rootfs exceeds fw_cfg volume")
        log = output / "runtime-isolation.log"
        args = [
            "qemu-system-aarch64", "-machine", "virt", "-cpu", "cortex-a72", "-m", "128M",
            "-accel", "tcg", "-nographic", "-monitor", "none", "-serial", "stdio", "-net", "none",
            "-kernel", kernel, "-fw_cfg", "name=opt/berry/rootfs0,file=" + str(rootfs).replace(",", ",,"),
            "-global", "virtio-mmio.force-legacy=false", "-no-reboot",
        ]
        deadline = time.monotonic() + timeout
        with log.open("xb") as stream:
            vm = subprocess.Popen(args, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=stream, stderr=subprocess.STDOUT)
            try:
                while time.monotonic() < deadline:
                    data = log.read_bytes().replace(b"\r", b"")
                    require(b"KERNEL PANIC" not in data and b"kill user task 'user_svcmgr'" not in data,
                            "runtime-isolation QEMU supervisor fault")
                    if (
                        b"runtime_isolation=PROVEN(sim)" in data
                        and b"boot=qemu-virt-tcg" in data
                        and b"handle_table_enum=NOT_PROVEN(sim)" in data
                        and b"runtime_isolation NOT_PROVEN=real_hardware,side_channels,speculative_execution" in data
                        and b"ISO_B forged=BAD_HANDLE" in data
                    ):
                        break
                    if vm.poll() is not None:
                        raise RuntimeError("runtime-isolation QEMU exited before receipt")
                    time.sleep(0.25)
                else:
                    raise TimeoutError("runtime-isolation receipt timeout")
            finally:
                if vm.poll() is None:
                    vm.terminate()
                    try:
                        vm.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        vm.kill(); vm.wait()
        data = log.read_bytes().replace(b"\r", b"")
        require(b"ISO_A owner_write=persisted\n" in data, "owner write marker missing")
        require(b"ISO_B forged=BAD_HANDLE owner_alive=1\n" in data, "forged-handle marker missing")
        require(b"runtime_isolation=PROVEN(sim)" in data and b"vmo_a=0" in data,
                "metadata receipt missing zero reference match")
        require(b"boot=qemu-virt-tcg" in data and b"runtime_isolation NOT_PROVEN=real_hardware,side_channels,speculative_execution" in data,
                "receipt missing boot shape or NOT_PROVEN scope")
        require(b"handle_table_enum=NOT_PROVEN(sim)" in data,
                "receipt missing unobserved handle-table scope")
        record = {
            "schema": "berry.runtime-isolation.v1",
            "runtime_isolation": "PROVEN(sim)",
            "forged_handle": "BAD_HANDLE",
            "rpc": "ST_BAD",
            "owner_write": "persisted",
            "boot_shape": "qemu-virt-tcg",
            "handle_table_enum": "NOT_PROVEN(sim)",
            "not_proven": ["real hardware", "side channels", "speculative execution"],
            "log_sha256": hashlib.sha256(log.read_bytes()).hexdigest(),
        }
        (output / "runtime-isolation.json").write_text(json.dumps(record, sort_keys=True) + "\n", encoding="utf-8")
        print("runtime-isolation QEMU receipt PASS")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--timeout", type=int, default=900)
    args = parser.parse_args()
    if args.self_test:
        host_self_test()
        return 0
    require(args.output is not None, "--output is required")
    args.output.mkdir(parents=True, exist_ok=False)
    qemu_leg(args.output, args.timeout)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
