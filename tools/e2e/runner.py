#!/usr/bin/env python3
"""CLI runner for BerryOS black-box production E2E journeys (berry.e2e.v1).

Examples:
    python3 -B tools/e2e/runner.py --self-test
    python3 -B tools/e2e/runner.py --dry-run
    python3 -B tools/e2e/runner.py --journeys J1,J2,J3 --accel auto --display 1080x1920@60
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import shlex
import shutil
import sys
import tempfile
import time
import traceback

ROOT = Path(__file__).resolve().parents[2]
if str(ROOT / "tools") not in sys.path:
    sys.path.insert(0, str(ROOT / "tools"))

from e2e import SCHEMA
from e2e.evidence import save_evidence_bundle
from e2e.harness import (
    DISPLAYS,
    VMConfig,
    build_qemu_command,
    default_edk2_code,
    default_image,
)
from e2e.journeys import DEFAULT_JOURNEYS, JOURNEY_REGISTRY
from e2e.qmp import content_band, ppm_to_png, read_ppm, rect_change_ratio, rect_mean_luma, rect_non_uniform_ratio
from e2e.sentinel import E2EError, FatalGuestError, HealthSentinel


def resolve_journeys(spec: str) -> list[tuple[str, object]]:
    out: list[tuple[str, object]] = []
    seen: set[str] = set()
    for raw in spec.split(","):
        key = raw.strip()
        if not key:
            continue
        if key not in JOURNEY_REGISTRY:
            valid = ", ".join(DEFAULT_JOURNEYS)
            raise E2EError(f"unknown journey {key!r}; choose from {valid}", stage="args")
        name, fn = JOURNEY_REGISTRY[key]
        if name not in seen:
            seen.add(name)
            out.append((name, fn))
    if not out:
        raise E2EError("--journeys resolved to empty set", stage="args")
    return out


def run_self_test() -> int:
    """Zero-QEMU self-test verifying sentinel fault detection, PPM/PNG, evidence bundles, and cmd builder."""
    with tempfile.TemporaryDirectory(prefix="berry-e2e-selftest.") as td:
        tmp = Path(td)

        # 1. Sentinel positive path: clean boot + app launches + vector font ok + non-fatal counters.
        s_ok = HealthSentinel(tmp / "clean.log")
        s_ok.feed_text(
            "BerryOS boot\n"
            "launcher: route on\n"
            "LAUNCH ok\n"
            "eco: app BROWSER it 01\n"
            "app BROWSER: browser: vector font ok bytes=1668756\n"
            "launcher: submit busy（present 单飞让位重试）\n"
            "launcher: submit busy: frame dropped\n"
        )
        assert s_ok.has_launched()
        s_ok.assert_healthy(stage="selftest-clean")
        s_ok.assert_vector_fonts(["BROWSER"], stage="selftest-font")
        assert s_ok.app_launch_count("BROWSER") == 1
        assert s_ok.report.frame_drops == 1
        assert s_ok.report.submit_busy == 1
        assert s_ok.report.route_on is True

        # 2. Sentinel negative paths: every fatal class must trigger FatalGuestError.
        fatal_samples = [
            ("panic", "KERNEL PANIC: boom\n"),
            ("exception", "=== EXCEPTION EL1\n"),
            ("launcher_died", "svcmgr: launcher died rc=1\n"),
            ("font_bad", "launcher: text bitmap fallback\n"),
            ("app_crash", "eco: app FILES killed sig=11\n"),
            ("busy_cap", "launcher: frame callback busy（timeout）: 帽到点\n"),
            ("no_win", "app SETTINGS: no win 10s\n"),
        ]
        for label, payload in fatal_samples:
            s_bad = HealthSentinel(tmp / f"bad-{label}.log")
            s_bad.feed_text(payload)
            try:
                s_bad.assert_healthy(stage=f"selftest-{label}")
            except FatalGuestError:
                pass
            else:
                raise AssertionError(f"sentinel missed fatal sample: {label}")

        # 3. Missing vector font ok must fail assert_vector_fonts.
        s_nofont = HealthSentinel(tmp / "nofont.log")
        s_nofont.feed_text("LAUNCH ok\neco: app FILES it 01\n")
        try:
            s_nofont.assert_vector_fonts(["FILES"])
        except E2EError:
            pass
        else:
            raise AssertionError("sentinel missed absent vector font ok")

        # 4. PPM parsing, rect_change_ratio, and PNG conversion.
        w, h = 20, 20
        ppm_a = tmp / "a.ppm"
        ppm_b = tmp / "b.ppm"
        ppm_a.write_bytes(f"P6\n{w} {h}\n255\n".encode() + bytes([10, 20, 30] * (w * h)))
        ppm_b.write_bytes(f"P6\n{w} {h}\n255\n".encode() + bytes([200, 200, 200] * (w * h)))
        fa = read_ppm(ppm_a)
        fb = read_ppm(ppm_b)
        band = content_band(w, h)
        assert rect_change_ratio(fa, fa, band) == 0.0
        assert rect_change_ratio(fa, fb, band) == 1.0
        assert rect_non_uniform_ratio(fa, band) == 0.0
        assert rect_mean_luma(fa, band) < 40.0
        assert rect_mean_luma(fb, band) > 180.0
        mixed = (w, h, bytes([10, 20, 30] * (w * h // 2) + [200, 210, 220] * (w * h // 2)))
        assert rect_non_uniform_ratio(mixed, band, step=1) > 0.3
        png_out = tmp / "a.png"
        assert ppm_to_png(ppm_a, png_out) and png_out.read_bytes().startswith(b"\x89PNG\r\n\x1a\n")

        # 5. Evidence bundle creation.
        work = tmp / "work"
        boot1 = work / "boot-1"
        boot1.mkdir(parents=True)
        (boot1 / "serial.log").write_text("LAUNCH ok\nKERNEL PANIC\n", encoding="utf-8")
        shutil.copy2(ppm_a, boot1 / "fail.ppm")
        bundle = save_evidence_bundle(
            dest_dir=tmp / "evidence",
            journey_name="J1_boot_persist",
            status="fail",
            work_dir=work,
            report={"ok": False},
            repro_cmd="python3 -B tools/e2e/runner.py --journeys J1",
        )
        assert (bundle / "boot-1" / "serial.log").is_file()
        assert (bundle / "boot-1" / "fail.png").is_file()
        assert (bundle / "report.json").is_file()
        assert (bundle / "repro.sh").is_file()

        # 6. Production QEMU command contract: noktest=1, demo-face=off, readonly snapshot OS disk.
        cfg = VMConfig(
            image=tmp / "fake.img",
            code=tmp / "code.fd",
            accel="hvf",
            display="1080x1920@60",
            smp=2,
            mem="256M",
        )
        cmd = build_qemu_command(
            cfg,
            vars_path=tmp / "vars.fd",
            disk_path=tmp / "data.img",
            ram_path=tmp / "ram.bin",
            serial_path=tmp / "serial.log",
            qmp_sock=tmp / "q.sock",
            rtc=1700000000,
        )
        joined = " ".join(cmd)
        assert "opt/berry/noktest,string=1" in joined
        assert "opt/berry/demo-face,string=off" in joined
        assert "opt/berry/accel,string=hvf" in joined
        assert "snapshot=on" in joined
        assert "-no-reboot" in joined

    print("e2e self-test: PASS (6/6 checks)")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="BerryOS production black-box E2E runner")
    ap.add_argument("--self-test", action="store_true", help="Run zero-QEMU self-tests and exit")
    ap.add_argument("--dry-run", action="store_true", help="Print resolved config and QEMU command without booting")
    ap.add_argument("--image", type=Path, default=None, help="Path to production image (default: out/gpt/berryos.img or out/berryos.img)")
    ap.add_argument("--code", type=Path, default=None, help="Path to EDK2 AArch64 firmware")
    ap.add_argument("--qemu", default="qemu-system-aarch64", help="QEMU executable")
    ap.add_argument("--accel", default="auto", choices=("auto", "hvf", "kvm", "tcg"), help="Accelerator")
    ap.add_argument("--display", default="1080x1920@60", choices=tuple(DISPLAYS), help="Display profile")
    ap.add_argument("--mem", default="256M", help="Guest RAM size")
    ap.add_argument("--smp", type=int, default=1, help="Guest vCPU count")
    ap.add_argument("--gpu", default="virtio-gpu", choices=("virtio-gpu", "ramfb"), help="GPU device")
    ap.add_argument("--disk-format", default="auto", choices=("auto", "fat16", "fat12"), help="Persistent data disk format")
    ap.add_argument("--boot-timeout", type=float, default=None, help="Override boot timeout in seconds")
    ap.add_argument("--journeys", default=",".join(DEFAULT_JOURNEYS), help="Comma-separated journeys (J1,J2,J3)")
    ap.add_argument("--output", type=Path, default=ROOT / "out/logs/e2e-prod", help="Directory for JSON receipt and evidence bundles")
    ap.add_argument("--keep-evidence", action="store_true", help="Archive PNG/log evidence bundles even for passing journeys")
    args = ap.parse_args(argv)

    if args.self_test:
        return run_self_test()

    try:
        journeys = resolve_journeys(args.journeys)
        image = (args.image or default_image()).resolve()
        code = (args.code or default_edk2_code()).resolve()
        cfg = VMConfig(
            image=image,
            code=code,
            qemu=args.qemu,
            accel=args.accel,
            display=args.display,
            mem=args.mem,
            smp=args.smp,
            gpu=args.gpu,
            disk_format=args.disk_format,
            boot_timeout=args.boot_timeout,
        )
    except E2EError as exc:
        print(f"e2e config error [{exc.stage}]: {exc}", file=sys.stderr)
        return 2

    if args.dry_run:
        cmd = build_qemu_command(
            cfg,
            vars_path=Path("<work>/vars.fd"),
            disk_path=Path("<work>/data.img"),
            ram_path=Path("<work>/ram.bin"),
            serial_path=Path("<work>/serial.log"),
            qmp_sock=Path("/tmp/berry-e2e.xxx/q.sock"),
            rtc=0,
        )
        print(
            json.dumps(
                {
                    "schema": SCHEMA,
                    "dry_run": True,
                    "image": str(cfg.image),
                    "image_exists": cfg.image.is_file(),
                    "code": str(cfg.code),
                    "accel": cfg.resolved_accel(),
                    "disk_format": cfg.resolved_disk_format(),
                    "display": cfg.display,
                    "mem": cfg.mem,
                    "smp": cfg.smp,
                    "gpu": cfg.gpu,
                    "journeys": [name for name, _ in journeys],
                    "qemu_cmd": shlex.join(cmd),
                },
                indent=2,
                ensure_ascii=False,
            )
        )
        return 0

    if not cfg.image.is_file():
        print(f"e2e error: image not found: {cfg.image} (build with `just image-gpt` or `just image`)", file=sys.stderr)
        return 2

    run_ts = time.strftime("%Y%m%d-%H%M%S")
    out_dir = args.output / run_ts
    out_dir.mkdir(parents=True, exist_ok=True)
    results: list[dict] = []
    any_failed = False

    print(
        f"==> BerryOS E2E ({SCHEMA}) image={cfg.image.name} accel={cfg.resolved_accel()} "
        f"display={cfg.display} disk={cfg.resolved_disk_format()} smp={cfg.smp} mem={cfg.mem}",
        flush=True,
    )

    for name, fn in journeys:
        t0 = time.monotonic()
        repro_cmd = (
            f"python3 -B tools/e2e/runner.py --image {shlex.quote(str(cfg.image))} "
            f"--accel {cfg.resolved_accel()} --display {cfg.display} "
            f"--disk-format {cfg.resolved_disk_format()} --journeys {name}"
        )
        print(f"  [RUN ] {name} ...", flush=True)
        with tempfile.TemporaryDirectory(prefix=f"berry-e2e-{name}.") as td:
            work_dir = Path(td)
            try:
                detail = fn(cfg, work_dir)
                elapsed = round(time.monotonic() - t0, 2)
                entry = {"name": name, "status": "PASS", "elapsed_s": elapsed, "detail": detail}
                if args.keep_evidence:
                    bundle = save_evidence_bundle(
                        dest_dir=out_dir / "evidence",
                        journey_name=name,
                        status="pass",
                        work_dir=work_dir,
                        report=entry,
                        repro_cmd=repro_cmd,
                    )
                    entry["evidence_dir"] = str(bundle)
                results.append(entry)
                print(f"  [PASS] {name} ({elapsed:.1f}s)", flush=True)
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
        "image": str(cfg.image),
        "accel": cfg.resolved_accel(),
        "display": cfg.display,
        "disk_format": cfg.resolved_disk_format(),
        "mem": cfg.mem,
        "smp": cfg.smp,
        "gpu": cfg.gpu,
        "passed": sum(1 for r in results if r["status"] == "PASS"),
        "failed": sum(1 for r in results if r["status"] == "FAIL"),
        "results": results,
    }
    receipt_path = out_dir / "receipt.json"
    receipt_path.write_text(json.dumps(receipt, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(
        f"==> Summary: {receipt['passed']} passed, {receipt['failed']} failed | receipt: {receipt_path}",
        flush=True,
    )
    return 1 if any_failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
