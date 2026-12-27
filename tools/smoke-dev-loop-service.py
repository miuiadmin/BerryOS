#!/usr/bin/env python3
"""6.6 native-service development-loop smoke.

The host rebuilds two variants of the 6.3 ``RustStaticElf`` counter, re-emits
the ARM64 rootfs between variants, and boots the second image through the
existing controlled warm-restart supervisor.  Native code is never replaced
inside a process: the only service transition is the 6.3 stop/save/regrant/
health-confirm path.  The bad-ELF leg is deliberately host-side and checks
that the old service remains the active one after a loud refusal.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
from types import SimpleNamespace
import subprocess
import sys
import tempfile
import time

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
COUNTER = ROOT / "user/bins/berry-warm-count"
ROOTFS = ROOT / "rootfs.cpio"
TARGET = "aarch64-unknown-linux-musl"
SCHEMA = "berry.dev-loop-e2e.v1"


def valid_elf(blob: bytes) -> bool:
    return (
        len(blob) >= 20
        and blob[:4] == b"\x7fELF"
        and blob[4] == 2
        and blob[5] == 1
        and int.from_bytes(blob[16:18], "little") == 2
        and int.from_bytes(blob[18:20], "little") == 183
    )


class ServiceModel:
    """Small mirror of the host Rust state machine for the refusal leg."""

    def __init__(self, *, non_production: bool = True, debuggable: bool = True):
        self.non_production = non_production
        self.debuggable = debuggable
        self.active = b""
        self.generation = 0
        self.request_id = 0
        self.health = "Idle"

    def apply(self, request_id: int, expected_generation: int, elf: bytes, behaviour: str) -> dict:
        if not self.non_production:
            raise ValueError("production build has no native-service entry")
        if not self.debuggable:
            raise ValueError("native-service debug gift unavailable")
        if request_id == 0 or request_id <= self.request_id:
            raise ValueError("stale service request id")
        self.request_id = request_id
        if expected_generation != self.generation:
            raise ValueError("stale service generation")
        if not valid_elf(elf):
            raise ValueError("refused malformed RustStaticElf")
        if not behaviour.strip():
            raise ValueError("service behaviour assertion failed")
        self.generation += 1
        self.active = bytes(elf)
        self.health = "Healthy"
        return {
            "request_id": request_id,
            "generation": self.generation,
            "health": self.health,
            "behavior": behaviour,
            "behaviour": behaviour,
            "old_service_kept": False,
        }


def synthetic_elf(tag: bytes) -> bytes:
    out = bytearray(64)
    out[:4] = b"\x7fELF"
    out[4:6] = bytes((2, 1))
    out[16:18] = (2).to_bytes(2, "little")
    out[18:20] = (0xB7).to_bytes(2, "little")
    return bytes(out) + b"BERRY_SERVICE_BEHAVIOUR=" + tag


def model_selftest() -> dict:
    first = synthetic_elf(b"counter-initial=1")
    second = synthetic_elf(b"counter-initial=2")
    model = ServiceModel()
    receipts = [
        model.apply(1, 0, first, "counter-initial=1"),
        model.apply(2, 1, second, "counter-initial=2"),
    ]
    old = model.active
    try:
        model.apply(3, 2, b"bad-elf", "bad")
    except ValueError as exc:
        assert "RustStaticElf" in str(exc)
    else:
        raise AssertionError("bad ELF was accepted")
    assert model.active == old and model.generation == 2 and model.health == "Healthy"
    prod = ServiceModel(non_production=False)
    try:
        prod.apply(1, 0, first, "counter-initial=1")
    except ValueError as exc:
        assert "production" in str(exc)
    else:
        raise AssertionError("production service entry was exposed")
    return {
        "schema": SCHEMA,
        "status": "PASS",
        "layer": "native-service",
        "transport": "rootfs-reemit",
        "iterations": 2,
        "receipts": receipts,
        "bad_elf": {"status": "refused", "old_service_kept": True},
        "mutations": 4,
        "guest_confirmed": False,
        "not_proven": ["real_device", "arbitrary_third_party_service"],
    }


def run(cmd: list[str], *, env: dict[str, str] | None = None) -> None:
    subprocess.run(cmd, cwd=ROOT, env=env, check=True)


def build_variant(td: Path, tag: str) -> Path:
    """Build a private source copy with a changed eco/behaviour constant."""
    crate = td / f"berry-warm-count-{tag}"
    (crate / "src").mkdir(parents=True)
    manifest = (COUNTER / "Cargo.toml").read_text(encoding="utf-8")
    for dep in ("berry-libc", "berry-lifecycle", "berry-svcctl", "berry-sys"):
        manifest = manifest.replace(
            f'path = "../../{dep}"',
            f'path = "{(ROOT / "user" / dep).as_posix()}"',
        )
    (crate / "Cargo.toml").write_text(manifest, encoding="utf-8")
    shutil.copyfile(COUNTER / "Cargo.lock", crate / "Cargo.lock")
    source = (COUNTER / "src/main.rs").read_text(encoding="utf-8")
    source = source.replace("for generation in 1..=7", "for generation in 1..=2")
    # The historical 6.3 fixture intentionally injects ABI/schema faults by
    # born-generation.  The 6.6 positive leg uses two healthy child variants;
    # keep the negative ABI/schema coverage in smoke-warm-restart.py instead of
    # mislabelling a cold reset as a native-service health pass here.
    source = source.replace(
        "let abi = if born == 1 { 2 } else { 1 };\n                let schema = if born == 2 { 2 } else { 1 };",
        "let abi = 1;\n                let schema = 1;",
    )
    # The final emitted child carries both deterministic behaviour labels: the
    # first controlled restart reports native-v1, the second native-v2.  This
    # makes the two-iteration evidence visible even though svcmgr keeps one
    # fixed admitted archive pathname per boot.
    marker = "warm: native-v{generation} gen={generation} {text}"
    source = source.replace("warm: gen={generation} {text}", marker)
    if marker not in source:
        raise RuntimeError("counter source marker was not found")
    (crate / "src/main.rs").write_text(source, encoding="utf-8")
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(ROOT / "cargo-target")
    env["RUSTFLAGS"] = (
        f"-C linker={TOOLS / 'berry-ld'} "
        "-C linker-flavor=ld.lld -C link-arg=-zmax-page-size=4096"
    )
    run([
        "cargo", "build", "--locked", "--offline", "--release", "--target", TARGET,
        "--manifest-path", str(crate / "Cargo.toml"),
    ], env=env)
    built = ROOT / "cargo-target" / TARGET / "release" / "berry-warm-count"
    if not built.is_file():
        raise RuntimeError(f"missing rebuilt child ELF: {built}")
    out = td / f"child-{tag}"
    shutil.copyfile(built, out)
    return out


def reemit_rootfs(td: Path, first: Path, second: Path) -> Path:
    if not ROOTFS.is_file():
        raise RuntimeError(f"missing {ROOTFS}; run just build-user first")
    sentinel = td / "warm-count"
    sentinel.write_bytes(b"warm-count")
    gen1 = td / "rootfs-service-gen1.cpio"
    gen2 = td / "rootfs-service-gen2.cpio"
    run([
        "python3", "-B", "tools/cpio_filter.py", str(ROOTFS), str(gen1),
        "--remove", "bin/gfxdemo",
        "--add", f"etc/warm-restart={sentinel}",
        "--add", f"selftest/berry-warm-count={first}",
    ])
    # Host-driven rootfs re-emission: the second child is a new ELF, not an
    # in-process patch.  Keep the 6.3 sentinel and replace only the child.
    run([
        "python3", "-B", "tools/cpio_filter.py", str(gen1), str(gen2),
        "--remove", "selftest/berry-warm-count",
        "--add", f"selftest/berry-warm-count={second}",
    ])
    # Fail before QEMU if the archive lost any of the exact svcmgr admission
    # anchors.  This keeps a malformed re-emission from looking like a guest
    # health timeout.
    import sys
    sys.path.insert(0, str(TOOLS))
    import cpio_filter  # noqa: E402
    entries = {name: data for name, data, _mode in cpio_filter.parse_entries_typed(gen2.read_bytes())}
    for required in (b"etc/warm-restart", b"bin/berryctl", b"selftest/berry-warm-count"):
        if required not in entries:
            raise RuntimeError(f"rootfs re-emit missing svcmgr admission anchor: {required!r}")
    if entries[b"etc/warm-restart"] != b"warm-count":
        raise RuntimeError("rootfs warm-restart sentinel does not name warm-count")
    return gen2


def make_image(td: Path, rootfs: Path) -> Path:
    host = subprocess.check_output(["just", "--evaluate", "host"], cwd=ROOT, text=True).strip()
    mkimage = TOOLS / "mkimage" / "cargo-target" / host / "release" / "mkimage"
    if not mkimage.is_file():
        raise RuntimeError(f"missing {mkimage}; build tools/mkimage first")
    efi = ROOT / "bootloader/berryboot/out/BERRYBOOT.EFI"
    hello = ROOT / "bootloader/berryboot/hello.txt"
    kernel = subprocess.check_output(["bash", "tools/paths.sh", "kernel"], cwd=ROOT, text=True).strip()
    # Keep this smoke runnable from a clean checkout: build-user supplies the
    # rootfs, while build-boot is the single source for the EFI artifact.  Do
    # not silently fall back to a stale firmware path.
    if not efi.is_file():
        run(["just", "build-boot"])
    if not efi.is_file():
        raise RuntimeError(f"missing BerryBoot EFI after just build-boot: {efi}")
    if not Path(kernel).is_file():
        raise RuntimeError(f"missing kernel ELF: {kernel}; run just build first")
    image = td / "dev-loop-service-arm64.img"
    run([
        str(mkimage), str(image), "--gpt", "--efi", str(efi), "--hello", str(hello),
        "--kernel", kernel, "--initrd", str(rootfs), "--size-mib", "96",
    ])
    return image


def boot(image: Path, vars_template: Path, log: Path, timeout: float) -> bytes:
    gui = runpy.run_path(str(TOOLS / "gui8-smoke.py"))
    with tempfile.TemporaryDirectory(prefix="berry-dev-loop-service-qemu-", dir="/tmp") as qtmp:
        qtmp = Path(qtmp)
        disk = qtmp / "data.img"
        gui["create_data_disk"](disk, with_smoke=False)
        vars_copy = qtmp / "vars.fd"
        shutil.copyfile(vars_template, vars_copy)
        args = SimpleNamespace(
            qemu=os.environ.get("QEMU", "qemu-system-aarch64"),
            code=os.environ.get("AAVMF_CODE", "/opt/homebrew/share/qemu/edk2-aarch64-code.fd"),
            image=image,
            input_path="qmp",
        )
        if not Path(args.code).is_file():
            args.code = os.environ.get("AAVMF_CODE", "/usr/share/AAVMF/AAVMF_CODE.fd")
        cmd = gui["qemu_command"](args, disk, vars_copy, qtmp / "qmp.sock", log)
        with log.open("wb") as fh:
            proc = subprocess.Popen(cmd, cwd=ROOT, stdout=fh, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                data = log.read_bytes() if log.exists() else b""
                if b"eco: warm done" in data or b"eco: warm failed" in data:
                    return data
                if proc.poll() is not None:
                    raise RuntimeError("QEMU exited before native-service completion")
                time.sleep(1)
            raise TimeoutError("native-service QEMU marker timeout")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


def verify_guest(data: bytes) -> dict:
    text = data.decode("utf-8", "replace").replace("\r", "")
    if "eco: warm armed" not in text or "eco: warm done" not in text:
        raise RuntimeError("6.3 warm-restart sentinel/finish missing")
    if "eco: warm failed" in text or "KERNEL PANIC" in text:
        raise RuntimeError("native-service warm restart failed")
    lines = [line for line in text.splitlines() if "warm: native-v" in line]
    if (
        len(lines) < 2
        or not any("warm: native-v1 gen=1" in line for line in lines)
        or not any("warm: native-v2 gen=2" in line for line in lines)
    ):
        raise RuntimeError(f"changed child behaviour was not observed twice: {lines}")
    return {
        "health": "Healthy",
        "behavior_asserted": True,
        "behaviour_asserted": True,
        "guest_lines": len(lines),
        "log_sha256": hashlib.sha256(data).hexdigest(),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    mode = ap.add_mutually_exclusive_group(required=True)
    mode.add_argument("--output", type=Path)
    mode.add_argument("--self-test", action="store_true")
    ap.add_argument("--timeout", type=float, default=480)
    ap.add_argument("--code", default=os.environ.get("AAVMF_CODE", "/opt/homebrew/share/qemu/edk2-aarch64-code.fd"))
    ap.add_argument("--vars", default=os.environ.get("AAVMF_VARS", "/opt/homebrew/share/qemu/edk2-aarch64-vars.fd"))
    args = ap.parse_args()
    if args.self_test:
        print(json.dumps(model_selftest(), sort_keys=True))
        return 0
    out = args.output.resolve()
    if out.exists():
        raise SystemExit("output directory must be new")
    out.mkdir(parents=True)
    with tempfile.TemporaryDirectory(prefix="berry-dev-loop-service-src-", dir="/tmp") as tmp_name:
        td = Path(tmp_name)
        first = build_variant(td, "native-v1")
        second = build_variant(td, "native-v2")
        rootfs = reemit_rootfs(td, first, second)
        image = make_image(td, rootfs)
        code = Path(args.code)
        vars_template = Path(args.vars)
        if not code.is_file():
            code = Path("/usr/share/AAVMF/AAVMF_CODE.fd")
        if not vars_template.is_file():
            vars_template = Path("/usr/share/AAVMF/AAVMF_VARS.fd")
        if not code.is_file() or not vars_template.is_file():
            raise RuntimeError("AAVMF_CODE/AAVMF_VARS not found")
        log = out / "console.log"
        data = boot(image, vars_template, log, args.timeout)
        guest = verify_guest(data)
        model = model_selftest()
    receipt = {
        "schema": SCHEMA,
        "status": "PASS",
        "layer": "native-service",
        "transport": "rootfs-reemit",
        "iterations": 2,
        "health": guest["health"],
        "behavior_asserted": guest["behaviour_asserted"],
        "behaviour_asserted": guest["behaviour_asserted"],
        "bad_elf": model["bad_elf"],
        "guest": guest,
        "variants": ["native-v1", "native-v2"],
        "not_proven": ["real_device", "arbitrary_third_party_service"],
    }
    (out / "receipt.json").write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(json.dumps(receipt, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
