#!/usr/bin/env python3
"""Production desktop layer: assembly-time verification + boot-time regression.

Slice 4.5 landed in its assembly-time form (svcmgr boot path byte-for-byte
unchanged): ``[product.desktop] layer_install = "signed"`` maps the desktop
layer onto the product contract's required services and admits a layer package
only through the one ``berry-pkgtx`` verifier (``tools/berry-pkgtx-verify`` links
``user/berry-pkgtx`` directly; nothing here re-implements the proof).  An
unsigned or tampered package is a hard assembly failure and never becomes a
bootable image.

Trust chain: the package bytes live in the rootfs and are covered by the
release lock's cpio/image digest (boot-time integrity = image lock); the
signature decision is assembly-time only.  svcmgr performs no boot-time
verification and exposes no steady/debug endpoint in production.

Host ``--self-test`` needs no QEMU: it drives the real ``inject_product`` with
signed/unsigned/tampered/absent packages, runs the real CLI exit codes, and
locks the source hooks that prove the runtime has no second transaction path.

``--output DIR`` boots three rich images: signed+package (desktop four CHILD
up through the existing required-service path), signed without a package and
policy none (both unchanged boots: the policy member is inert at runtime).
"""
from __future__ import annotations

import argparse
import json
import os
import runpy
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import arm64_accel

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
sys.path.insert(0, str(TOOLS))
import berry_assemble as ba  # noqa: E402
from cpio_filter import MODE_REG, parse_entries_typed  # noqa: E402
from mkcpio import build_archive  # noqa: E402

SCHEMA = "berry.desktop-prod-install.v2"
VERIFIED = b"desktop-env:signed:verified:assets=6"
UNSIGNED = b"desktop-env:unsigned:verified:assets=6"
TAMPERED = b"desktop-env:signed:verified:assets=7"
FAIL = (b"KERNEL PANIC", b"EXC panic", b"desktop: steady", b"desktop-online", b"runtime_debug")
# The runtime keeps no boot-time transaction: these tokens must stay absent.
RUNTIME_FORBIDDEN = (b"desktop_prod_", b"DESKTOP-PRODINSTALL", b"etc/desktop-layer-install")
# gui8-smoke's real serial markers (four desktop CHILD + wm subscription + launch).
GUI_MARKERS = (b"WMSUB ok", b"LAUNCH ok")


def require(ok: bool, msg: str) -> None:
    if not ok:
        raise AssertionError(msg)


def _host() -> str:
    out = subprocess.check_output(["rustc", "-vV"], text=True)
    return next(line[6:] for line in out.splitlines() if line.startswith("host: "))


def cli_path() -> Path:
    ba._pkgtx_verify(VERIFIED)  # builds tools/berry-pkgtx-verify on first use (--locked --offline)
    return Path(ba.PKGTX_VERIFY_DIR) / "cargo-target" / _host() / "release" / "berry-pkgtx-verify"


def cli_exit(data: bytes, work: Path) -> int:
    path = work / "envelope"
    path.write_bytes(data)
    return subprocess.run([str(cli_path()), str(path)], capture_output=True).returncode


def inject(plan_dir: Path, policy: str, package) -> Path:
    """Drive the real inject_product on a tiny rootfs carrying the package."""
    plan_dir.mkdir(parents=True, exist_ok=True)
    plan = plan_dir / "resolved-plan.json"
    product = {
        "form": "desktop", "name": "berryos-qemu-rich", "board": "qemu-virt",
        "services": {"required": [], "optional": [], "forbidden": [], "selection": "explicit"},
        "capabilities": {"required": [], "optional": []},
        "desktop": {"layer_install": policy},
    }
    plan.write_text(json.dumps({"product": product}), encoding="utf-8")
    emit = plan_dir / "etc"
    emit.mkdir(parents=True, exist_ok=True)
    for key, data in ba.product_files("desktop", product["name"], product["board"],
                                      product["services"], product["capabilities"], policy).items():
        (plan_dir / key).write_bytes(data)
    members = [(b"bin/bsh", b"fixture")]
    if package is not None:
        members.append((ba.DESKTOP_LAYER_PACKAGE_ENTRY.encode(), package))
    rootfs, initrd = plan_dir / "rootfs.cpio", plan_dir / "initrd.cpio"
    rootfs.write_bytes(build_archive(members))
    ba.inject_product(plan, plan_dir, rootfs, initrd)
    return initrd


def _rejects(policy: str, package, work: Path, needle: str) -> bool:
    case = work / f"case-{policy}-{len(str(package))}-{abs(hash(needle)) % 997}"
    case.mkdir(parents=True, exist_ok=True)
    try:
        inject(case, policy, package)
    except ba.Reject as exc:
        return needle in str(exc) and not (case / "initrd.cpio").exists()
    return False


def self_test() -> dict:
    work = Path(tempfile.mkdtemp(prefix="d-prod-selftest-", dir="/tmp"))
    try:
        # ① Same verifier: the CLI links user/berry-pkgtx; exit codes follow
        #    verify_desktop_layer_package, never a local re-implementation.
        for data, code in ((VERIFIED, 0), (UNSIGNED, 1), (TAMPERED, 1),
                           (b"other-env:signed:verified:assets=6", 1),
                           (b"desktop-env:signed:unverified:assets=6", 1),
                           (b"desktop-env:signed:verified", 2)):
            require(cli_exit(data, work) == code, f"pkgtx-verify exit for {data!r}")
        # ② Assembly decision table through the real inject_product.
        ok = inject(work / "signed-verified", "signed", VERIFIED)
        entries = parse_entries_typed(ok.read_bytes())
        require(ba.DESKTOP_LAYER_PACKAGE_ENTRY.encode() in {k for k, _v, _m in entries},
                "verified package not archived")
        require([(v, m) for k, v, m in entries if k == ba.DESKTOP_POLICY_ENTRY.encode()]
                == [(b"signed", MODE_REG)], "signed policy member not archived")
        plain = inject(work / "signed-plain", "signed", None)
        require(ba.DESKTOP_LAYER_PACKAGE_ENTRY.encode()
                not in {k for k, _v, _m in parse_entries_typed(plain.read_bytes())},
                "absent package must not be fabricated")
        inject(work / "none-plain", "none", None)
        mutations = 0
        for policy, package, needle in (
            ("signed", UNSIGNED, "berry-pkgtx 拒"),
            ("signed", TAMPERED, "berry-pkgtx 拒"),
            ("signed", b"desktop-env:signed:verified", "berry-pkgtx 拒"),
            ("none", VERIFIED, "不得携带桌面层包"),
        ):
            require(_rejects(policy, package, work, needle), f"assembly accepted {policy} {package!r}")
            mutations += 1
        # ③ Contract mapping: signed requires the desktop services in required.
        #    The real rich product is the positive; the same text with the three
        #    desktop services removed must be refused (written beside it so the
        #    relative branding assets resolve).
        rich = ROOT / "products/qemu-virt-rich/product.toml"
        require(ba.load_product(str(rich), strict=True).desktop_layer_install == "signed",
                "rich product: signed policy must pass the strict contract")
        path = rich.with_name(f".desktop-contract-{os.getpid()}.toml")
        path.write_text(rich.read_text(encoding="utf-8").replace(
            '"guifbd", "gui-inputd", "gui-wmd", ', '', 1), encoding="utf-8")
        try:
            ba.load_product(str(path), strict=True)
        except ba.Reject as exc:
            require("须把桌面层服务声明为" in str(exc), "contract mapping wording")
            mutations += 1
        else:
            raise AssertionError("signed product without desktop required services accepted")
        # ④ Source hooks: zero runtime transaction; one verifier.
        main = (ROOT / "user/bins/svcmgr/src/main.rs").read_bytes()
        for token in RUNTIME_FORBIDDEN:
            require(token not in main, f"runtime transaction leaked into svcmgr: {token}")
        assemble = (ROOT / "tools/berry_assemble.py").read_text(encoding="utf-8")
        for needle in ("_pkgtx_verify", "DESKTOP_LAYER_PACKAGE_ENTRY", "DESKTOP_LAYER_SERVICES",
                       "须把桌面层服务声明为"):
            require(needle in assemble, f"missing assembly hook: {needle}")
        cli = (ROOT / "tools/berry-pkgtx-verify/src/main.rs").read_text(encoding="utf-8")
        require("verify_desktop_layer_package(&package)" in cli, "CLI must call the berry-pkgtx verifier")
        require('berry-pkgtx = { path = "../../user/berry-pkgtx" }'
                in (ROOT / "tools/berry-pkgtx-verify/Cargo.toml").read_text(encoding="utf-8"),
                "CLI must link the repository berry-pkgtx (no fork)")
    finally:
        shutil.rmtree(work, ignore_errors=True)
        for stray in (ROOT / "products/qemu-virt-rich").glob(".desktop-contract-*.toml"):
            stray.unlink()
    return {"schema": SCHEMA, "verifier": "berry-pkgtx via tools/berry-pkgtx-verify",
            "decision_table": "signed+verified/install; unsigned|tampered/reject; none+package/reject; "
                              "signed without desktop required services/reject",
            "mutations_rejected": mutations, "runtime": "svcmgr byte-for-byte baseline",
            "boot_time_integrity": "release lock (image digest)", "signature": "assembly-time",
            "real_device": "NOT_PROVEN"}


def verify_boot(data: bytes, scenario: str, path: Path) -> dict:
    lines = [line.strip() for line in data.replace(b"\r", b"").splitlines() if line.strip()]
    require(not any(any(bad in line for bad in FAIL) for line in lines), f"{path}: production sentinel leaked")
    require(not any(any(tok in line for tok in RUNTIME_FORBIDDEN) for line in lines),
            f"{path}: runtime transaction token leaked")
    require(any(b"READY_DIAG" in line for line in lines), f"{path}: READY_DIAG missing")
    for token in GUI_MARKERS:
        require(any(token in line for line in lines), f"{path}: GUI marker missing {token!r}")
    diag = next((line for line in lines if b"READY_DIAG" in line), b"")
    require(b"gpu=pending" in diag and b"launcher=present" in diag, f"{path}: desktop chain missing from READY_DIAG")
    return {"scenario": scenario, "gui_children": 4, "desktop": "required-service path (unchanged)",
            "runtime_online": "NOT_CLAIMED"}


def boot_one(args, tmp: Path, scenario: str, log: Path, accelerator: str | None = None) -> None:
    # The production-form QEMU command (virtio-gpu, fw_cfg accel/noktest keys,
    # memory-backend-file) is the one gui-prod-smoke already boots under hvf.
    gui = runpy.run_path(str(TOOLS / "gui-prod-smoke.py"))
    form = tmp / f"product-form-{scenario}"
    form.write_bytes(b"desktop")
    cpio = tmp / f"rootfs-{scenario}.cpio"
    adds = ["--add", f"etc/product-form={form}"]
    if scenario != "none":
        policy = tmp / f"policy-{scenario}"
        policy.write_bytes(b"signed")
        adds += ["--add", f"etc/desktop-layer-install={policy}"]
    if scenario == "signed":
        package = tmp / "package"
        package.write_bytes(VERIFIED)
        adds += ["--add", f"{ba.DESKTOP_LAYER_PACKAGE_ENTRY}={package}"]
    subprocess.run([os.environ.get("PYTHON", "python3"), "-B", str(TOOLS / "cpio_filter.py"),
                    "rootfs.cpio", str(cpio), "--remove", "etc/desktop-steady", "--remove",
                    "etc/desktop-online", "--remove", ba.DESKTOP_LAYER_PACKAGE_ENTRY,
                    "--remove", "etc/desktop-layer-install", *adds], cwd=ROOT, check=True)
    host = subprocess.check_output(["just", "--evaluate", "host"], cwd=ROOT, text=True).strip()
    mkimage = ROOT / "cargo-target" / host / "release/mkimage"
    if not mkimage.exists():
        mkimage = TOOLS / "mkimage/cargo-target" / host / "release/mkimage"
    require(mkimage.exists(), f"mkimage missing: {mkimage}")
    kernel = subprocess.check_output(["bash", "tools/paths.sh", "kernel"], cwd=ROOT, text=True).strip()
    image = tmp / f"desktop-prod-{scenario}.img"
    subprocess.run([
        str(mkimage), str(image), "--gpt", "--efi", "bootloader/berryboot/out/BERRYBOOT.EFI",
        "--hello", "bootloader/berryboot/hello.txt", "--kernel", kernel,
        "--initrd", str(cpio), "--size-mib", "96",
    ], cwd=ROOT, check=True)
    disk = tmp / f"data-{scenario}.img"
    gui["create_data_disk"](disk)
    vars_path = tmp / f"vars-{scenario}.fd"
    shutil.copyfile(args.vars, vars_path)
    cmd = gui["qemu_command"](
        args.qemu, image, args.code, vars_path, disk, tmp / f"ram-{scenario}.bin", log,
        tmp / f"qmp-{scenario}", "800x600@60", args.accel, 5)
    cmd = arm64_accel.configure(cmd, accelerator or args.accel)
    log.write_bytes(b"")
    vm = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + args.timeout
        while time.monotonic() < deadline:
            data = log.read_bytes()
            # A guest failure line is this leg's verdict (verify_boot reports
            # it); it must surface now instead of expiring the boot window,
            # which would otherwise be retried on TCG.
            if any(bad in data for bad in FAIL):
                break
            if b"LAUNCH ok" in data and b"READY_DIAG" in data:
                break
            # QEMU's exit status classifies the failure: only a host-side exit
            # may retry TCG; a guest reset/off (rc=0) is this leg's own verdict.
            arm64_accel.require_running(vm, log)
            time.sleep(0.25)
        else:
            raise arm64_accel.BootTimeout(f"production boot timeout: {log}")
    finally:
        if vm.poll() is None:
            vm.terminate()
            try:
                vm.wait(timeout=10)
            except subprocess.TimeoutExpired:
                vm.kill(); vm.wait()


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--output", type=Path)
    ap.add_argument("--timeout", type=float, default=300)
    ap.add_argument("--accel", choices=("auto", "tcg", "hvf"), default="auto")
    ap.add_argument("--qemu", default="qemu-system-aarch64")
    ap.add_argument("--code", default=os.environ.get("AAVMF_CODE", "/opt/homebrew/share/qemu/edk2-aarch64-code.fd"))
    vars_default = next((p for p in ("/opt/homebrew/share/qemu/edk2-aarch64-vars.fd",
                                     "/opt/homebrew/share/qemu/edk2-arm-vars.fd") if os.path.exists(p)),
                        "/opt/homebrew/share/qemu/edk2-aarch64-vars.fd")
    ap.add_argument("--vars", default=os.environ.get("AAVMF_VARS", vars_default))
    args = ap.parse_args()
    if args.self_test:
        print(json.dumps(self_test(), sort_keys=True)); return
    if args.output is None:
        ap.error("--output is required unless --self-test is used")
    out = args.output.resolve(); out.mkdir(parents=True, exist_ok=True)
    report = out / "desktop-prod-install.json"
    results = []
    with tempfile.TemporaryDirectory(prefix="d-prod-install-", dir="/tmp") as td:
        tmp = Path(td)
        for scenario in ("signed", "signed-no-package", "none"):
            log = out / f"desktop-prod-{scenario}.log"
            def attempt(accelerator):
                attempt_args = argparse.Namespace(**vars(args))
                attempt_args.accel = accelerator
                boot_one(attempt_args, tmp, scenario, log, accelerator)
                return verify_boot(log.read_bytes(), scenario, log)

            result, accel_receipt = arm64_accel.with_fallback(args.accel, attempt, serial_log=log)
            result.update(accel_receipt)
            result["log"] = str(log)
            results.append(result)
    report.write_text(json.dumps({"schema": SCHEMA, "boots": results,
                                  "signature": "assembly-time (berry-pkgtx)",
                                  "boot_time_integrity": "release lock",
                                  "production_online": "NOT_CLAIMED",
                                  "real_device": "NOT_PROVEN"}, indent=2) + "\n", encoding="utf-8")
    print("PASS desktop-prod-install", results)


if __name__ == "__main__":
    for sig in (signal.SIGHUP, signal.SIGTERM):
        signal.signal(sig, lambda s, _f: (_ for _ in ()).throw(SystemExit(128 + s)))
    main()
