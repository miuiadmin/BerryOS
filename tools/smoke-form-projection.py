#!/usr/bin/env python3
"""Cross-form projection smoke: one plan, two manifest layers.

The smoke deliberately keeps the kernel and user build fixed.  It derives a
``server-headless`` archive and a ``server-with-desktop`` archive from the one
platform catalog, then boots both archives on the same QEMU command shape.  A
  Existing serial markers are used from both boots; only the manifest layer is
  allowed to change the GUI preload markers.  Product READY_DIAG and runtime
  ``sysinfo form=...`` remain explicit NOT_PROVEN fields until direction 1.2.

Host-only contract:

    python3 -B tools/smoke-form-projection.py --self-test

QEMU recipe (after ``just build-boot build-user-server-headless``):

    python3 -B tools/smoke-form-projection.py \
        --output out/logs/form-projection

This script does not build Rust crates.  It consumes the already-built kernel
and user artifacts, so both boots use the same build.  The resulting CPIOs and
logs are confined to ``--output`` and can be removed after the smoke.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Iterable


TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

import rootfs_variant as variants  # noqa: E402


SCHEMA = "berry.form-projection.v1"
FORM = "server-headless"
GUI_MARKERS = (
    "FBW ok",
    "FBSERVE ok",
    "gui-inputd: up",
    "gui-wmd: up",
    "LAUNCH ok",
)
GUI_MARKER_BYTES = tuple(marker.encode("ascii") for marker in GUI_MARKERS)
DESKTOP_MARKER = b"DESKTOP"
DESKTOP_WMSUB_MARKER = b"WMSUB ok"
DESKTOP_TERMINAL_MARKERS = (DESKTOP_MARKER, b"LAUNCH ok")
HEADLESS_FB_MARKER = b"eco: fb absent"
GUI_NAMES = frozenset({
    "bin/guifbd",
    "bin/gui-inputd",
    "bin/gui-wmd",
    "bin/berry-launcher",
})
FORM_RE = re.compile(rb"\bform=([A-Za-z0-9_-]+)")
PROCESS_SET_RE = re.compile(rb"(?:PROC_SET|GUI_SLOTS)=([^\r\n]+)")


class ProjectionError(RuntimeError):
    """A projection invariant or a boot evidence predicate failed."""


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ProjectionError(message)


def sha256_bytes(blob: bytes) -> str:
    return hashlib.sha256(blob).hexdigest()


def sha256_path(path: Path) -> str:
    return sha256_bytes(path.read_bytes())


def _names(variant: str) -> set[str]:
    entries, links, _ = variants.plan(variant, variants.DEFAULT_BASE)
    return set(entries) | set(links)


def _service_names(names: Iterable[str]) -> set[str]:
    return {name for name in names if name.startswith("bin/")}


def projection_contract() -> dict:
    """Return the static layer contract from the single rootfs projector."""
    headless = _names("server-headless")
    desktop = _names("server-with-desktop")
    layer = set(variants.DESKTOP_ENV_LAYER)
    require(not (headless & layer), "headless archive contains desktop layer")
    require(desktop == headless | layer,
            "desktop archive is not headless archive plus DESKTOP_ENV_LAYER")
    service_delta = _service_names(desktop) - _service_names(headless)
    expected_services = {name for name in layer if name.startswith("bin/")}
    require(service_delta == expected_services,
            f"service delta drift: {sorted(service_delta)} != {sorted(expected_services)}")
    return {
        "headless_entries": sorted(headless),
        "desktop_entries": sorted(desktop),
        "desktop_layer": sorted(layer),
        "service_delta": sorted(service_delta),
        "same_plan_form": FORM,
    }


def _form_values(data: bytes) -> list[str]:
    return [match.group(1).decode("ascii") for match in FORM_RE.finditer(data)]


def _process_set(data: bytes) -> set[str] | None:
    match = PROCESS_SET_RE.search(data)
    if not match:
        return None
    raw = match.group(1).decode("ascii", "replace").strip()
    if raw.startswith("0") and (raw == "0" or raw.startswith("0 ")):
        return set()
    return {item for item in re.split(r"[, ]+", raw) if item and item != "0"}


def _desktop_terminal_present(data: bytes) -> bool:
    return any(marker in data for marker in DESKTOP_TERMINAL_MARKERS)


def verify_boot(data: bytes, variant: str, *, expected_form: str = FORM) -> dict:
    """Verify one boot's existing serial markers and manifest-layer evidence.

    READY_DIAG/sysinfo belong to direction 1.2 and are deliberately recorded
    as NOT_PROVEN here.  GUI markers are marker-based rather than scheduler-
    order based, matching the existing headless/desktop smoke convention.
    """
    data = data.replace(b"\r", b"")
    require(b"KERNEL PANIC" not in data and b"EXC panic" not in data,
            f"{variant}: panic marker present")
    values = _form_values(data)
    if values:
        require(set(values) == {expected_form},
                f"{variant}: form marker mismatch: {values!r}")

    present = tuple(marker for marker in GUI_MARKER_BYTES if marker in data)
    process_set = _process_set(data)
    if variant == "server-headless":
        require(HEADLESS_FB_MARKER in data,
                "headless framebuffer-absent marker missing")
        require(not present, f"headless GUI preload markers present: {present!r}")
        require(not _desktop_terminal_present(data),
                "headless DESKTOP terminal marker present")
        if process_set is not None:
            require(not ({name.removeprefix("bin/") for name in GUI_NAMES} & process_set),
                    f"headless GUI process set is non-empty: {sorted(process_set)}")
        gui_slots = 0
    elif variant == "server-with-desktop":
        missing = [marker.decode("ascii") for marker in GUI_MARKER_BYTES if marker not in data]
        require(not missing, f"desktop GUI preload markers missing: {missing}")
        require(_desktop_terminal_present(data), "desktop terminal marker missing")
        require(DESKTOP_WMSUB_MARKER in data, "desktop WMSUB marker missing")
        if process_set is not None:
            expected = {name.removeprefix("bin/") for name in GUI_NAMES}
            require(expected <= process_set,
                    f"desktop GUI process set missing {sorted(expected - process_set)}")
        gui_slots = len(GUI_MARKERS)
    else:
        raise ProjectionError(f"unknown projection variant {variant!r}")

    return {
        "variant": variant,
        "form": expected_form,
        "ready_diag": "NOT_PROVEN",
        "runtime_form": bool(values),
        "gui_preload_markers": [marker.decode("ascii") for marker in present],
        "gui_slots": gui_slots,
        "desktop_marker": _desktop_terminal_present(data),
        "process_set": sorted(process_set) if process_set is not None else None,
        "log_sha256": sha256_bytes(data),
    }


def _fixture(variant: str) -> bytes:
    common = (
        b"READY_DIAG state=READY product=berry-server-arm64 board=qemu-virt "
        b"form=server-headless reason=OK target=product cap=product:form "
        b"policy=required detail=projection\n"
        b"sysinfo form=server-headless\n"
    )
    if variant == "server-headless":
        return common + b"eco: fb absent\nPROC_SET=fsmgr,vblk,vnet,bsh\nGUI_SLOTS=0\n"
    if variant == "server-with-desktop":
        return common + (
            b"PROC_SET=fsmgr,vblk,vnet,bsh,guifbd,gui-inputd,gui-wmd,berry-launcher\n"
            b"FBW ok\nFBSERVE ok\ngui-inputd: up slot=30\n"
            b"gui-wmd: up\nLAUNCH ok\nWMSUB ok\nDESKTOP\n"
        )
    raise ProjectionError(f"unknown fixture variant {variant!r}")


def self_test() -> None:
    contract = projection_contract()
    headless = verify_boot(_fixture("server-headless"), "server-headless")
    desktop = verify_boot(_fixture("server-with-desktop"), "server-with-desktop")
    require(headless["gui_slots"] == 0, "headless fixture slot count drift")
    require(desktop["gui_slots"] == len(GUI_MARKERS), "desktop fixture preload count drift")
    require(headless["form"] == desktop["form"] == contract["same_plan_form"],
            "plan form changed across manifest layers")
    require(contract["service_delta"] == sorted(
        name for name in variants.DESKTOP_ENV_LAYER if name.startswith("bin/")),
            "service delta is not manifest-layer-only")

    mutations = (
        ("headless gui marker", _fixture("server-headless") + b"FBW ok\n", "server-headless"),
        ("headless desktop marker", _fixture("server-headless") + b"DESKTOP\n", "server-headless"),
        ("desktop missing marker", _fixture("server-with-desktop").replace(
            b"LAUNCH ok\n", b"", 1).replace(b"DESKTOP\n", b"", 1), "server-with-desktop"),
        ("desktop wrong form", _fixture("server-with-desktop").replace(
            b"form=server-headless", b"form=desktop", 1), "server-with-desktop"),
        ("headless missing framebuffer marker", _fixture("server-headless").replace(
            b"eco: fb absent\n", b"", 1), "server-headless"),
        ("desktop missing WMSUB", _fixture("server-with-desktop").replace(
            b"WMSUB ok\n", b"", 1), "server-with-desktop"),
    )
    for label, data, variant in mutations:
        try:
            verify_boot(data, variant)
        except ProjectionError:
            continue
        raise AssertionError(f"projection self-test mutation accepted: {label}")

    print(json.dumps({
        "schema": SCHEMA,
        "scope": "host-static-and-serial-fixture",
        "runtime_guest": "NOT_RUN",
        "hardware": "NOT_PROVEN",
        "same_plan_form": FORM,
        "service_delta": contract["service_delta"],
    }, sort_keys=True))
    print("smoke-form-projection: self-test PASS (same plan, manifest-only service delta)")


def _kernel_path() -> Path:
    result = subprocess.run(
        ["bash", "tools/paths.sh", "kernel"], cwd=ROOT,
        capture_output=True, text=True,
    )
    require(result.returncode == 0, result.stderr.strip() or "tools/paths.sh kernel failed")
    path = Path(result.stdout.strip())
    require(path.is_file(), f"kernel missing: {path} (run just build-boot first)")
    return path


def _check_user_artifacts() -> None:
    """Fail before creating output when the shared user build is absent."""
    entries, _links = variants.load_manifest_full(str(variants.DEFAULT_BASE))
    user_root = ROOT / "user"
    missing = sorted({path for path in entries.values()
                      if not ((user_root / path).is_file() or (ROOT / path).is_file())})
    require(not missing,
            "user build artifacts missing (run just build-user-server-headless first): "
            + ", ".join(missing[:8])
            + (" …" if len(missing) > 8 else ""))


def _emit_variant(name: str, output: Path) -> tuple[Path, Path, set[str]]:
    manifest = output / f"{name}.manifest.toml"
    variants.emit(name, manifest, variants.DEFAULT_BASE)
    entries, links, _ = variants.plan(name, variants.DEFAULT_BASE)
    cpio = output / f"{name}.cpio"
    command = [sys.executable, "-B", str(TOOLS / "mkcpio.py"), str(cpio),
               "--manifest", str(manifest)]
    # The build-user recipes invoke mkcpio from ``user/``; manifest paths such
    # as ``cargo-target/<triple>/release/bsh`` are relative to that directory.
    result = subprocess.run(command, cwd=ROOT / "user", capture_output=True, text=True)
    require(result.returncode == 0,
            f"mkcpio {name} failed: {result.stderr or result.stdout}")
    require(cpio.is_file(), f"mkcpio {name} did not produce {cpio}")
    return manifest, cpio, set(entries) | set(links)


def _mkimage(image: Path, kernel: Path, cpio: Path) -> None:
    host = subprocess.run(["just", "--evaluate", "host"], cwd=ROOT,
                          capture_output=True, text=True, check=True).stdout.strip()
    mkimage = ROOT / "tools/mkimage/cargo-target" / host / "release/mkimage"
    require(mkimage.is_file(), f"mkimage missing: {mkimage} (run just build first)")
    efi = ROOT / "bootloader/berryboot/out/BERRYBOOT.EFI"
    hello = ROOT / "bootloader/berryboot/hello.txt"
    require(efi.is_file() and hello.is_file(), "BerryBoot EFI/hello artifacts missing")
    result = subprocess.run([
        str(mkimage), str(image), "--gpt", "--efi", str(efi), "--hello", str(hello),
        "--kernel", str(kernel), "--initrd", str(cpio), "--size-mib", "96",
    ], cwd=ROOT, capture_output=True, text=True)
    require(result.returncode == 0, f"mkimage failed: {result.stderr or result.stdout}")


def _qemu_command(image: Path, *, desktop: bool, qemu: str,
                  aavmf_code: Path, vars_fd: Path) -> list[str]:
    command = [
        qemu, "-machine", "virt", "-cpu", "cortex-a72", "-m", "128M",
        "-accel", "tcg", "-nographic", "-monitor", "none", "-serial", "stdio",
        "-net", "none", "-no-reboot", "-pflash", str(aavmf_code),
        "-pflash", str(vars_fd), "-drive", f"if=none,file={image},format=raw,id=bb,snapshot=on",
        "-device", "qemu-xhci", "-device", "usb-storage,drive=bb",
        "-global", "virtio-mmio.force-legacy=false",
    ]
    if desktop:
        command.extend([
            "-device", "virtio-gpu-device", "-device", "ramfb",
            "-device", "virtio-tablet-device,id=tab0",
            "-fw_cfg", "name=opt/berry/display,string=800x600@60",
        ])
    return command


def _boot(kernel: Path, cpio: Path, variant: str, log: Path,
          *, timeout: float, qemu: str, aavmf_code: Path) -> bytes:
    log.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="form-projection-", dir="/tmp") as temp:
        temp_dir = Path(temp)
        image = temp_dir / f"{variant}.img"
        vars_fd = temp_dir / "vars.fd"
        _mkimage(image, kernel, cpio)
        result = subprocess.run([sys.executable, "-B", str(TOOLS / "mkvars.py"), str(vars_fd)],
                                cwd=ROOT, capture_output=True, text=True)
        require(result.returncode == 0, f"mkvars failed: {result.stderr or result.stdout}")
        command = _qemu_command(
            image, desktop=variant == "server-with-desktop", qemu=qemu,
            aavmf_code=aavmf_code, vars_fd=vars_fd)
        with log.open("wb") as stream:
            process = subprocess.Popen(command, cwd=ROOT, stdin=subprocess.DEVNULL,
                                       stdout=stream, stderr=subprocess.STDOUT)
            deadline = time.monotonic() + timeout
            try:
                while time.monotonic() < deadline:
                    data = log.read_bytes().replace(b"\r", b"")
                    require(b"KERNEL PANIC" not in data and b"EXC panic" not in data,
                            f"{variant}: panic in {log}")
                    if ((variant == "server-headless" and HEADLESS_FB_MARKER in data and
                         not any(m in data for m in GUI_MARKER_BYTES)) or
                        (variant == "server-with-desktop" and
                         all(m in data for m in GUI_MARKER_BYTES) and
                         _desktop_terminal_present(data) and DESKTOP_WMSUB_MARKER in data)):
                        break
                    if process.poll() is not None:
                        break
                    time.sleep(0.25)
                else:
                    raise ProjectionError(f"{variant}: QEMU timed out waiting for projection markers")
            finally:
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
    return log.read_bytes().replace(b"\r", b"")


def run_qemu(output: Path, *, timeout: float, qemu: str, aavmf_code: Path) -> dict:
    require(shutil.which(qemu) is not None, f"QEMU not found: {qemu}")
    require(aavmf_code.is_file(), f"AAVMF code missing: {aavmf_code}")
    contract = projection_contract()
    kernel = _kernel_path()
    _check_user_artifacts()
    output.mkdir(parents=True, exist_ok=True)
    manifests: dict[str, str] = {}
    archives: dict[str, str] = {}
    archive_names: dict[str, set[str]] = {}
    for name in ("server-headless", "server-with-desktop"):
        manifest, cpio, names = _emit_variant(name, output)
        manifests[name] = str(manifest)
        archives[name] = str(cpio)
        archive_names[name] = names

    # A single immutable plan identity is shared by both boots.  It is written
    # once for the receipt; no per-service list is copied into the plan.
    plan = {"form": FORM, "source": "product.form / server-headless"}
    plan_blob = json.dumps(plan, sort_keys=True, separators=(",", ":")).encode()
    (output / "plan.json").write_bytes(plan_blob + b"\n")

    results = {}
    for name in ("server-headless", "server-with-desktop"):
        log = output / f"{name}.log"
        data = _boot(kernel, Path(archives[name]), name, log, timeout=timeout,
                     qemu=qemu, aavmf_code=aavmf_code)
        results[name] = verify_boot(data, name)
        results[name].update({
            "manifest": Path(manifests[name]).name,
            "archive": Path(archives[name]).name,
            "archive_sha256": sha256_path(Path(archives[name])),
            "selected_entries": len(archive_names[name]),
        })

    require(results["server-headless"]["form"] == results["server-with-desktop"]["form"] == FORM,
            "manifest layer changed product form")
    receipt = {
        "schema": SCHEMA,
        "commit": subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT,
                                  capture_output=True, text=True, check=True).stdout.strip(),
        "kernel_sha256": sha256_path(kernel),
        "plan": plan,
        "plan_sha256": sha256_bytes(plan_blob + b"\n"),
        "variants": results,
        "projection": contract,
        "same_kernel_and_user_build": True,
        "not_proven": [
            "ready_diag=NOT_PROVEN (direction 1.2 product-ready markers are a later slice)",
            "runtime sysinfo form=NOT_PROVEN (direction 1.2)",
            "real hardware forms (watch/phone/tablet)",
            "VMware/VirtualBox",
        ],
    }
    (output / "form-projection.json").write_text(
        json.dumps(receipt, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print("PASS form-projection: same plan, headless zero GUI, desktop layer GUI preload + DESKTOP")
    print(json.dumps(receipt, ensure_ascii=False, sort_keys=True))
    return receipt


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--self-test", "--selftest", dest="self_test", action="store_true",
                        help="run host fixtures without QEMU")
    parser.add_argument("--output", type=Path,
                        help="receipt/log directory (required for QEMU mode)")
    parser.add_argument("--timeout", type=float, default=300.0)
    parser.add_argument("--qemu", default=os.environ.get("QEMU", "qemu-system-aarch64"))
    parser.add_argument("--code", type=Path,
                        default=Path(os.environ.get("AAVMF_CODE",
                                                   "/opt/homebrew/share/qemu/edk2-aarch64-code.fd")))
    args = parser.parse_args(argv)
    if args.self_test:
        if args.output is not None:
            parser.error("--self-test does not accept --output")
        self_test()
        return 0
    if args.output is None:
        parser.error("--output is required outside --self-test")
    try:
        run_qemu(args.output.resolve(), timeout=args.timeout, qemu=args.qemu,
                 aavmf_code=args.code)
    except (ProjectionError, OSError, subprocess.CalledProcessError) as exc:
        print(f"smoke-form-projection: FAIL: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
