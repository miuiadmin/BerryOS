#!/usr/bin/env python3
"""BerryOS .bap software package End-to-End test suite (Phase 2, berry.e2e-pkg.v1).

Suites:
  P1_static_all      Validate all shipped .bap packages + rootfs-manifest + rootfs.cpio parity.
  P2_fault_static    Verify mkapp --check rejects all 5 static fault classes (truncated,
                     corrupt digest, bad manifest, bad ELF magic, missing manifest).
  P3_fault_runtime   Boot real BerryOS kernel in QEMU with runtime fault packages:
                     - truncated_bap isolation (corrupt APPQUIET must not kill svcmgr/UI apps)
                     - signed admission truth (valid .sig -> sig ok; tampered .sig -> sig bad)
                     - escalated_fs_grant (MMS requesting fs=["rootfs"] -> fs denied)
                     - swapped_privileged_elf (TERMINAL swapped ELF -> content denied)
  P4_sdk_fresh_boot  Full 3rd-party SDK pipeline: scaffold -> musl release build -> mkapp pack
                     -> mkapp check -> rootfs substitution -> real QEMU cold boot & receipt.
  P5_frozen_compat   Boot frozen historical .bap binaries from previous releases inside today's
                     rootfs.cpio + today's kernel to catch silent ABI/protocol regressions.

Examples:
    python3 -B tools/e2e/suite_pkg.py --self-test
    python3 -B tools/e2e/suite_pkg.py --suites P1,P2,P3,P4,P5
    python3 -B tools/e2e/suite_pkg.py --freeze user/userbins/app/APPQUIET.bap --label beta13
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import os
from pathlib import Path
import re
import secrets
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
import traceback

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "tools"
USER = ROOT / "user"
SCHEMA = "berry.e2e-pkg.v1"

if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

from e2e.evidence import save_evidence_bundle
from e2e.pkg_corpus import (
    build_fresh_sdk_bap,
    build_synthetic_valid_bap,
    find_host_binary,
    freeze_bap,
    generate_runtime_admission_faults,
    generate_static_fault_matrix,
    load_frozen_corpus,
    sha256_file,
)
from e2e.sentinel import E2EError

GUI_APPS = frozenset(
    {b"APPDEMO", b"BROWSER", b"CAMERA", b"CONTACTS", b"FILES", b"MMS", b"PHOTOS", b"SETTINGS", b"TERMINAL"}
)


def _load_check_bap_all():
    path = TOOLS / "check-bap-all.py"
    spec = importlib.util.spec_from_file_location("berry_check_bap_all", path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def resolve_kernel() -> Path:
    out = subprocess.check_output(["bash", str(TOOLS / "paths.sh"), "kernel"], cwd=ROOT, text=True).strip()
    p = Path(out)
    if not p.is_file():
        raise E2EError(f"built kernel not found: {p} (run `just build` first)", stage="setup")
    return p


def build_modified_rootfs(
    base_rootfs: Path,
    out_rootfs: Path,
    *,
    remove_members: list[str] | None = None,
    replace_member: tuple[str, Path] | None = None,
    add_members: list[tuple[str, Path]] | None = None,
) -> Path:
    """Create a disposable rootfs.cpio via tools/cpio_filter.py without mutating stock rootfs."""
    cmd = [sys.executable, "-B", str(TOOLS / "cpio_filter.py"), str(base_rootfs), str(out_rootfs)]
    for member in remove_members or []:
        cmd += ["--remove", member]
    if replace_member is not None:
        member, src = replace_member
        cmd += ["--remove", member, "--add", f"{member}={src}"]
    for member, src in add_members or []:
        cmd += ["--add", f"{member}={src}"]
    proc = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        raise E2EError(f"cpio_filter failed: {proc.stderr or proc.stdout}", stage="rootfs-build")
    return out_rootfs


def _resolve_direct_accel(requested: str = "tcg") -> tuple[str, str]:
    if requested == "auto":
        requested = "tcg"
    return requested, ("host" if requested in ("hvf", "kvm") else "cortex-a72")


def boot_direct_rootfs(
    *,
    kernel: Path,
    rootfs: Path,
    boot_dir: Path,
    stop_regex: bytes,
    timeout_s: float = 180.0,
    accel: str = "tcg",
    max_loadgen_retries: int = 1,
) -> bytes:
    """Boot ARM64 kernel + fw_cfg rootfs0 in QEMU TCG (matching ktest-form svcmgr app batch).

    Retries once ONLY if kernel `ktest` hits a known host-CPU-jitter `LOADGEN：` timing panic
    before `svcmgr` even starts; any other panic, exception, or `.bap` failure fails immediately.
    """
    for attempt in range(max_loadgen_retries + 1):
        attempt_dir = boot_dir if attempt == 0 else boot_dir.parent / f"{boot_dir.name}-retry{attempt}"
        attempt_dir.mkdir(parents=True, exist_ok=True)
        log_path = attempt_dir / "serial.log"
        cmd_path = attempt_dir / "cmd.txt"
        use_accel, use_cpu = _resolve_direct_accel(accel)
        cmd = [
            "qemu-system-aarch64",
            "-machine",
            "virt",
            "-cpu",
            use_cpu,
            "-m",
            "128M",
            "-accel",
            use_accel,
            "-nographic",
            "-monitor",
            "none",
            "-serial",
            "stdio",
            "-net",
            "none",
            "-kernel",
            str(kernel),
            "-fw_cfg",
            "name=opt/berry/rootfs0,file=" + str(rootfs).replace(",", ",,"),
            "-global",
            "virtio-mmio.force-legacy=false",
            "-device",
            "virtio-tablet-device,id=tab0",
            "-no-reboot",
        ]
        cmd_path.write_text(shlex.join(cmd) + "\n", encoding="utf-8")
        deadline = time.monotonic() + timeout_s
        loadgen_flake = False
        with log_path.open("wb") as stream:
            proc = subprocess.Popen(
                cmd,
                cwd=ROOT,
                stdin=subprocess.DEVNULL,
                stdout=stream,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
            try:
                while time.monotonic() < deadline:
                    data = log_path.read_bytes().replace(b"\r", b"")
                    if b"KERNEL PANIC" in data:
                        # Give panic payload 0.2s to flush its reason line before classifying.
                        time.sleep(0.2)
                        data = log_path.read_bytes().replace(b"\r", b"")
                        if (
                            attempt < max_loadgen_retries
                            and b"LOADGEN\xef\xbc\x9a" in data
                            and b"SVC ok" not in data
                        ):
                            loadgen_flake = True
                            break
                        raise E2EError(
                            "KERNEL PANIC during package runtime boot",
                            stage="guest-panic",
                            log_path=log_path,
                        )
                    if b"EXC panic" in data:
                        raise E2EError("guest exception panic during package runtime boot", stage="guest-exc", log_path=log_path)
                    if b"kill user task 'user_svcmgr'" in data:
                        raise E2EError("user_svcmgr killed during package load", stage="svcmgr-died", log_path=log_path)
                    if re.search(stop_regex, data):
                        return data
                    if proc.poll() is not None:
                        raise E2EError(
                            f"QEMU exited early rc={proc.returncode} before {stop_regex!r}",
                            stage="guest-exit",
                            log_path=log_path,
                        )
                    time.sleep(0.25)
                else:
                    raise E2EError(
                        f"timed out after {timeout_s:.0f}s waiting for {stop_regex!r}",
                        stage="guest-timeout",
                        log_path=log_path,
                    )
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=8.0)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait(timeout=3.0)
        if loadgen_flake:
            continue
    raise E2EError("package runtime boot exhausted LOADGEN retries", stage="guest-panic")


def ensure_berry_sign_and_dev_key() -> tuple[Path, Path, Path]:
    """Locate or build host berry-sign and ensure a disposable dev signing keypair exists."""
    host = subprocess.check_output(["rustc", "--print", "host-tuple"], cwd=ROOT, text=True).strip()
    bs = None
    for tdir in (ROOT / "target-cargo", ROOT / "tools/gensourceindex/cargo-target", ROOT / "user/cargo-target"):
        for prof in ("release", "debug"):
            cand = tdir / host / prof / "berry-sign"
            if cand.is_file():
                bs = cand
                break
        if bs:
            break
    if bs is None:
        env = dict(os.environ, CARGO_TARGET_DIR=str(ROOT / "target-cargo"))
        subprocess.run(
            [
                "cargo",
                "build",
                "--manifest-path",
                str(USER / "Cargo.toml"),
                "-p",
                "berry-crypto",
                "--bin",
                "berry-sign",
                "--target",
                host,
            ],
            cwd=ROOT,
            env=env,
            check=True,
        )
        bs = ROOT / "target-cargo" / host / "debug" / "berry-sign"
    key_dir = TOOLS / "testkeys" / "dev"
    key_dir.mkdir(parents=True, exist_ok=True)
    sk, pk = key_dir / "dev.sk", key_dir / "dev.pk"
    if not (sk.is_file() and pk.is_file()):
        subprocess.run([str(bs), "keygen", str(sk), str(pk)], cwd=ROOT, check=True)
    return bs, sk, pk


# =====================================================================
# Suites P1 .. P5
# =====================================================================


def p1_static_all(_cfg: dict, _work_dir: Path) -> dict:
    """P1: Validate all shipped .bap packages + rootfs-manifest + rootfs.cpio parity."""
    mod = _load_check_bap_all()
    report = mod.run_gate(
        bap_dir=(USER / "userbins/app").resolve(),
        rootfs_path=(ROOT / "rootfs.cpio").resolve() if (ROOT / "rootfs.cpio").is_file() else None,
        manifest_path=(TOOLS / "rootfs-manifest.toml").resolve(),
    )
    if not report["ok"]:
        raise E2EError(
            f"check-bap-all failed ({report['failed']} pkg failures, {len(report['errors'])} errors): "
            + "; ".join(report["errors"][:5]),
            stage="P1-static",
        )
    return {
        "checked": report["checked"],
        "mkapp": report["mkapp"],
        "manifest_baps": report["manifest_baps"],
    }


def p2_fault_static(_cfg: dict, work_dir: Path) -> dict:
    """P2: Verify mkapp --json --check rejects all 5 static fault classes."""
    mod = _load_check_bap_all()
    mkapp_cmd, mkapp_kind = mod.find_mkapp_cmd()
    stock_demo = USER / "userbins/app/APPQUIET.bap"
    faults = generate_static_fault_matrix(work_dir, base_bap=stock_demo if stock_demo.is_file() else None)
    outcomes: dict[str, dict] = {}
    for name, path in sorted(faults.items()):
        rec = mod.check_one_bap(mkapp_cmd, path)
        if rec["ok"]:
            raise E2EError(f"mkapp accepted fault package {name} ({path})!", stage=f"P2-{name}")
        outcomes[name] = {
            "rejected": True,
            "returncode": rec["returncode"],
            "error_code": (rec.get("error") or {}).get("code"),
            "error_message": (rec.get("error") or {}).get("message"),
        }
    return {"mkapp": mkapp_kind, "faults_rejected": len(outcomes), "outcomes": outcomes}


def p3_fault_runtime(cfg: dict, work_dir: Path) -> dict:
    """P3: Boot real BerryOS kernel with runtime fault packages and verify isolation & admission."""
    kernel = resolve_kernel()
    stock_rootfs = Path(cfg["rootfs"])
    if not stock_rootfs.is_file():
        raise E2EError(f"stock rootfs missing: {stock_rootfs} (run `just build` first)", stage="P3-setup")
    timeout_s = float(cfg["timeout"])
    legs: dict[str, dict] = {}

    # Leg 3a: Corrupt/truncated .bap in app/APPQUIET.bap -> svcmgr & 9 GUI apps stay healthy.
    stock_quiet = USER / "userbins/app/APPQUIET.bap"
    trunc_bap = work_dir / "APPQUIET.truncated.bap"
    raw_quiet = stock_quiet.read_bytes()
    trunc_bap.write_bytes(raw_quiet[: max(64, len(raw_quiet) // 3)])
    trunc_rootfs = build_modified_rootfs(
        stock_rootfs,
        work_dir / "rootfs-trunc.cpio",
        replace_member=("app/APPQUIET.bap", trunc_bap),
    )
    data = boot_direct_rootfs(
        kernel=kernel,
        rootfs=trunc_rootfs,
        boot_dir=work_dir / "leg-3a-truncated",
        stop_regex=rb"APPUI ok n=\d+\n",
        timeout_s=timeout_s,
    )
    if b"eco: app APPQUIET bap cpio" not in data:
        raise E2EError(
            "truncated APPQUIET did not emit expected `eco: app APPQUIET bap cpio` rejection marker",
            stage="P3-truncated",
        )
    deferred = set(re.findall(rb"app ([A-Z0-9]+) gui deferred\n", data))
    if deferred != GUI_APPS:
        denied = re.findall(rb"eco: app ([A-Z0-9]+) (fs|content) denied", data)
        raise E2EError(
            f"truncated APPQUIET leg saw missing GUI apps: got {sorted(deferred)}, expected {sorted(GUI_APPS)} "
            f"(unexpected denials={denied}; rebuild rootfs with `just build` if svcmgr hashes are stale)",
            stage="P3-truncated",
        )
    legs["truncated_bap_isolation"] = {
        "svcmgr_survived": True,
        "bap_cpio_rejected": True,
        "gui_apps_deferred": len(deferred),
    }

    # Leg 3b: Signed admission truth (valid .sig -> sig ok; tampered .sig -> sig bad).
    bs, sk, pk = ensure_berry_sign_and_dev_key()
    demo_copy = work_dir / "APPDEMO.bap"
    shutil.copy2(USER / "userbins/app/APPDEMO.bap", demo_copy)
    subprocess.run([str(bs), "sign", str(sk), str(demo_copy)], cwd=ROOT, check=True)
    ok_sig = work_dir / "APPDEMO.bap.sig"
    bad_sig_bytes = bytearray(ok_sig.read_bytes())
    bad_sig_bytes[-1] ^= 0x01
    bad_sig = work_dir / "APPDEMO.bad.sig"
    bad_sig.write_bytes(bytes(bad_sig_bytes))

    for leg_name, sig_file, expected_mark in (
        ("signed_ok", ok_sig, b"eco: app APPDEMO sig ok"),
        ("tampered_sig", bad_sig, b"eco: app APPDEMO sig bad"),
    ):
        rfs = build_modified_rootfs(
            stock_rootfs,
            work_dir / f"rootfs-{leg_name}.cpio",
            add_members=[("app/APPDEMO.bap.sig", sig_file), ("etc/trust-pk", pk)],
        )
        out = boot_direct_rootfs(
            kernel=kernel,
            rootfs=rfs,
            boot_dir=work_dir / f"leg-3b-{leg_name}",
            stop_regex=rb"APPUI ok n=\d+\n",
            timeout_s=timeout_s,
        )
        hits = out.count(expected_mark)
        if hits != 1:
            raise E2EError(
                f"{leg_name}: expected {expected_mark!r} exactly once, got {hits}",
                stage=f"P3-{leg_name}",
            )
        legs[leg_name] = {"marker_hits": hits}

    # Leg 3c & 3d: Escalated fs grant (MMS) & swapped privileged ELF (TERMINAL).
    runtime_faults = generate_runtime_admission_faults(work_dir)
    for fault_name, (app_id, bad_bap, reason) in sorted(runtime_faults.items()):
        rfs = build_modified_rootfs(
            stock_rootfs,
            work_dir / f"rootfs-{fault_name}.cpio",
            replace_member=(f"app/{app_id}.bap", bad_bap),
        )
        out = boot_direct_rootfs(
            kernel=kernel,
            rootfs=rfs,
            boot_dir=work_dir / f"leg-3c-{fault_name}",
            stop_regex=rb"APPUI ok n=\d+\n",
            timeout_s=timeout_s,
        )
        refused = re.findall(rb"eco: app ([A-Z0-9]+) (fs|content) denied\n", out)
        expect_refused = [(app_id.encode(), reason)]
        if refused != expect_refused:
            raise E2EError(
                f"{fault_name}: expected refusal {expect_refused}, got {refused}",
                stage=f"P3-{fault_name}",
            )
        deferred = set(re.findall(rb"app ([A-Z0-9]+) gui deferred\n", out))
        expect_gui = GUI_APPS - {app_id.encode()}
        if deferred != expect_gui:
            raise E2EError(
                f"{fault_name}: expected remaining GUI apps {sorted(expect_gui)}, got {sorted(deferred)}",
                stage=f"P3-{fault_name}",
            )
        legs[fault_name] = {
            "refused": f"{app_id}:{reason.decode()}",
            "remaining_gui_apps_ok": len(deferred),
        }

    return {"legs_passed": len(legs), "legs": legs}


def p4_sdk_fresh_boot(cfg: dict, work_dir: Path) -> dict:
    """P4: Full 3rd-party SDK pipeline -> compile musl -> pack .bap -> boot in real QEMU."""
    kernel = resolve_kernel()
    stock_rootfs = Path(cfg["rootfs"])
    timeout_s = float(cfg["timeout"])

    slug = f"e2esdk{secrets.token_hex(4)}"
    sdk_dir = USER / "userbins" / slug
    sdk_dir.mkdir(parents=True, exist_ok=False)
    try:
        identity, bap_path, meta = build_fresh_sdk_bap(sdk_dir, slug=slug)
        # Substitute non-UI test slot APPQUIET with fresh SDK app inside disposable rootfs.
        rfs_named = build_modified_rootfs(
            stock_rootfs,
            work_dir / "rootfs-sdk-named.cpio",
            remove_members=["app/APPQUIET.bap"],
            add_members=[(f"app/{identity}.bap", bap_path)],
        )
        out = boot_direct_rootfs(
            kernel=kernel,
            rootfs=rfs_named,
            boot_dir=work_dir / "leg-4-sdk-boot",
            stop_regex=rb"APPUI ok n=\d+\n",
            timeout_s=timeout_s,
        )
        marker = f"app {identity} up\n".encode()
        if out.count(marker) != 1:
            raise E2EError(
                f"fresh SDK app {identity} did not emit expected startup marker `app {identity} up`",
                stage="P4-verify",
            )
        if b"APP ok n=10\n" not in out:
            denied = re.findall(rb"eco: app ([A-Z0-9]+) (fs|content) denied", out)
            raise E2EError(
                f"fresh SDK app {identity} ran (`app {identity} up` ok), but batch receipt `APP ok n=10` "
                f"was absent (other app denials={denied}; rebuild synchronized rootfs with `just build`)",
                stage="P4-batch",
            )
        return {
            "id": identity,
            "bytes": meta["bytes"],
            "sha256": meta["sha256"],
            "boot_marker_verified": True,
        }
    finally:
        shutil.rmtree(sdk_dir, ignore_errors=True)


def p5_frozen_compat(cfg: dict, work_dir: Path) -> dict:
    """P5: Boot frozen historical .bap binaries inside today's rootfs.cpio + kernel."""
    frozen_dir = Path(cfg["frozen_dir"])
    corpus = load_frozen_corpus(frozen_dir)
    if not corpus:
        return {
            "skipped": True,
            "reason": (
                f"no frozen .bap corpus in {frozen_dir}; snapshot a release package with "
                "`python3 -B tools/e2e/suite_pkg.py --freeze user/userbins/app/APPQUIET.bap --label <tag>`"
            ),
        }

    kernel = resolve_kernel()
    stock_rootfs = Path(cfg["rootfs"])
    timeout_s = float(cfg["timeout"])
    mod = _load_check_bap_all()
    mkapp_cmd, _ = mod.find_mkapp_cmd()
    verified: list[dict] = []

    for item in corpus:
        bap_path: Path = item["path"]
        app_id: str = item["id"]
        # 1. Static check against today's mkapp rules (rename to <ID>.bap in tmp dir for filename rule).
        staged = work_dir / f"{app_id}.bap"
        shutil.copy2(bap_path, staged)
        chk = mod.check_one_bap(mkapp_cmd, staged)
        if not chk["ok"]:
            raise E2EError(
                f"frozen historical .bap {item['filename']} failed today's mkapp check: {chk['error']}",
                stage="P5-static",
            )
        # 2. Live QEMU compatibility check inside today's rootfs + today's kernel.
        slot = f"app/{app_id}.bap"
        rfs = build_modified_rootfs(
            stock_rootfs,
            work_dir / f"rootfs-frozen-{item['filename']}.cpio",
            replace_member=(slot, staged),
        )
        out = boot_direct_rootfs(
            kernel=kernel,
            rootfs=rfs,
            boot_dir=work_dir / f"leg-5-{item['filename']}",
            stop_regex=rb"APPUI ok n=\d+\n",
            timeout_s=timeout_s,
        )
        if app_id.encode() in GUI_APPS:
            if f"app {app_id} gui deferred\n".encode() not in out:
                raise E2EError(
                    f"frozen GUI app {item['filename']} failed admission/deferral on current OS",
                    stage="P5-runtime",
                )
        verified.append(
            {
                "filename": item["filename"],
                "id": app_id,
                "abi_revision": item["abi_revision"],
                "frozen_from_git": item["frozen_from_git"],
                "runtime_ok": True,
            }
        )

    return {"skipped": False, "verified_count": len(verified), "packages": verified}


SUITE_REGISTRY = {
    "P1": ("P1_static_all", p1_static_all),
    "P1_static_all": ("P1_static_all", p1_static_all),
    "P2": ("P2_fault_static", p2_fault_static),
    "P2_fault_static": ("P2_fault_static", p2_fault_static),
    "P3": ("P3_fault_runtime", p3_fault_runtime),
    "P3_fault_runtime": ("P3_fault_runtime", p3_fault_runtime),
    "P4": ("P4_sdk_fresh_boot", p4_sdk_fresh_boot),
    "P4_sdk_fresh_boot": ("P4_sdk_fresh_boot", p4_sdk_fresh_boot),
    "P5": ("P5_frozen_compat", p5_frozen_compat),
    "P5_frozen_compat": ("P5_frozen_compat", p5_frozen_compat),
}
DEFAULT_SUITES = ("P1", "P2", "P3", "P4", "P5")


def run_self_test() -> int:
    """Zero-QEMU self-test: verifies fault matrix generation, static rejection, and frozen corpus ledger."""
    mod = _load_check_bap_all()
    mkapp_cmd, _ = mod.find_mkapp_cmd()
    with tempfile.TemporaryDirectory(prefix="berry-e2e-pkg-selftest.") as td:
        tmp = Path(td)

        # 1. Synthetic valid .bap + 5 static fault classes must ALL be rejected by mkapp --check.
        valid_bap = build_synthetic_valid_bap(tmp / "PKGSELF.bap", "PKGSELF")
        assert mod.check_one_bap(mkapp_cmd, valid_bap)["ok"] is True
        faults = generate_static_fault_matrix(tmp, base_bap=valid_bap)
        assert len(faults) == 5
        for fname, fpath in faults.items():
            rec = mod.check_one_bap(mkapp_cmd, fpath)
            assert rec["ok"] is False, f"fault {fname} unexpectedly passed mkapp check"

        # 2. Freeze & load frozen corpus ledger + detect tamper drift.
        frozen_dir = tmp / "frozen"
        entry = freeze_bap(valid_bap, frozen_dir, label="v0.test")
        assert entry["id"] == "PKGSELF" and entry["abi_revision"] == 1
        loaded = load_frozen_corpus(frozen_dir)
        assert len(loaded) == 1 and loaded[0]["sha256"] == entry["sha256"]

        # Tamper frozen file -> load_frozen_corpus must fail loudly.
        frozen_file = frozen_dir / entry["filename"]
        frozen_file.write_bytes(frozen_file.read_bytes() + b"\x00")
        try:
            load_frozen_corpus(frozen_dir)
        except ValueError:
            pass
        else:
            raise AssertionError("load_frozen_corpus failed to detect frozen file tampering")

    print("e2e-pkg self-test: PASS (fault matrix 5/5 + frozen corpus ledger)")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="BerryOS .bap package E2E test suite")
    ap.add_argument("--self-test", action="store_true", help="Run zero-QEMU self-test and exit")
    ap.add_argument("--freeze", type=Path, default=None, help="Freeze a real .bap binary into --frozen-dir and exit")
    ap.add_argument("--label", default=None, help="Version/tag label used with --freeze")
    ap.add_argument("--frozen-dir", type=Path, default=ROOT / "out/bap-frozen", help="Directory holding frozen historical .bap corpus")
    ap.add_argument("--rootfs", type=Path, default=ROOT / "rootfs.cpio", help="Stock rootfs.cpio path")
    ap.add_argument("--timeout", type=float, default=180.0, help="Per-boot QEMU timeout in seconds")
    ap.add_argument("--suites", default=",".join(DEFAULT_SUITES), help="Comma-separated suites (P1,P2,P3,P4,P5)")
    ap.add_argument("--output", type=Path, default=ROOT / "out/logs/e2e-pkg", help="Receipt & evidence directory")
    args = ap.parse_args(argv)

    if args.self_test:
        return run_self_test()

    if args.freeze is not None:
        entry = freeze_bap(args.freeze.resolve(), args.frozen_dir.resolve(), label=args.label)
        print(json.dumps(entry, indent=2, ensure_ascii=False))
        return 0

    selected: list[tuple[str, object]] = []
    seen: set[str] = set()
    for raw in args.suites.split(","):
        key = raw.strip()
        if not key:
            continue
        if key not in SUITE_REGISTRY:
            print(f"unknown suite {key!r}; choose from {', '.join(DEFAULT_SUITES)}", file=sys.stderr)
            return 2
        name, fn = SUITE_REGISTRY[key]
        if name not in seen:
            seen.add(name)
            selected.append((name, fn))

    run_ts = time.strftime("%Y%m%d-%H%M%S")
    out_dir = args.output / run_ts
    out_dir.mkdir(parents=True, exist_ok=True)
    cfg = {
        "rootfs": str(args.rootfs.resolve()),
        "frozen_dir": str(args.frozen_dir.resolve()),
        "timeout": args.timeout,
    }
    results: list[dict] = []
    any_failed = False

    print(f"==> BerryOS Package E2E ({SCHEMA}) suites={[n for n, _ in selected]}", flush=True)
    for name, fn in selected:
        t0 = time.monotonic()
        repro_cmd = (
            f"python3 -B tools/e2e/suite_pkg.py --suites {name} "
            f"--rootfs {shlex.quote(cfg['rootfs'])} --frozen-dir {shlex.quote(cfg['frozen_dir'])}"
        )
        print(f"  [RUN ] {name} ...", flush=True)
        with tempfile.TemporaryDirectory(prefix=f"berry-pkg-{name}.") as td:
            work_dir = Path(td)
            try:
                detail = fn(cfg, work_dir)
                elapsed = round(time.monotonic() - t0, 2)
                status = "SKIP" if isinstance(detail, dict) and detail.get("skipped") else "PASS"
                entry = {"name": name, "status": status, "elapsed_s": elapsed, "detail": detail}
                results.append(entry)
                suffix = f" ({detail['reason']})" if status == "SKIP" else ""
                print(f"  [{status}] {name} ({elapsed:.1f}s){suffix}", flush=True)
            except Exception as exc:
                any_failed = True
                elapsed = round(time.monotonic() - t0, 2)
                stage = getattr(exc, "stage", "exception")
                entry = {
                    "name": name,
                    "status": "FAIL",
                    "elapsed_s": elapsed,
                    "stage": stage,
                    "error": str(exc),
                    "traceback": traceback.format_exc(),
                }
                bundle = save_evidence_bundle(
                    dest_dir=out_dir / "evidence",
                    journey_name=name,
                    status="fail",
                    work_dir=work_dir,
                    report=entry,
                    repro_cmd=repro_cmd,
                )
                entry["evidence_dir"] = str(bundle)
                results.append(entry)
                print(f"  [FAIL] {name} ({elapsed:.1f}s) [{stage}]: {exc}", flush=True)
                print(f"         evidence -> {bundle}", flush=True)

    receipt = {
        "schema": SCHEMA,
        "timestamp": run_ts,
        "passed": sum(1 for r in results if r["status"] == "PASS"),
        "skipped": sum(1 for r in results if r["status"] == "SKIP"),
        "failed": sum(1 for r in results if r["status"] == "FAIL"),
        "results": results,
    }
    receipt_path = out_dir / "receipt.json"
    receipt_path.write_text(json.dumps(receipt, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(
        f"==> Summary: {receipt['passed']} passed, {receipt['skipped']} skipped, {receipt['failed']} failed | receipt: {receipt_path}",
        flush=True,
    )
    return 1 if any_failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
