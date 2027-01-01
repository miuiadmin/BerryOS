#!/usr/bin/env python3
"""BerryOS Low-RAM / Multi-Core Seeded Chaotic Soak Runner (Phase 3, berry.e2e-soak.v1).

Drives a reproducible seeded random workload (`--seed <N>`) against the real
production image for `--duration <seconds>` (e.g., 900s nightly under 256M RAM
and SMP=2) to surface concurrency races, deadlocks, OOM, launcher wedges, and
slow memory leaks.

Every failure archives a complete evidence bundle + `repro.sh` pinned to the
exact random seed for 100% deterministic reproduction.

Examples:
    python3 -B tools/e2e/suite_soak.py --self-test
    python3 -B tools/e2e/suite_soak.py --duration 60 --accel tcg --seed 42
    python3 -B tools/e2e/suite_soak.py --duration 900 --mem 256M --smp 2 --accel hvf
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import random
import secrets
import shlex
import sys
import tempfile
import time
import traceback

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "tools"
SCHEMA = "berry.e2e-soak.v1"

if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

from e2e.evidence import save_evidence_bundle
from e2e.harness import (
    APP_ORDER,
    DISPLAYS,
    ProdVM,
    VMConfig,
    create_data_disk,
    default_edk2_code,
    default_image,
    read_data_file,
)
from e2e.perf_metrics import linear_slope, parse_free_snapshot, parse_serial_perf
from e2e.sentinel import E2EError


def choose_next_action(rng: random.Random, available_apps: list[str]) -> tuple[str, str]:
    """Deterministic seeded action chooser for chaotic user workload."""
    roll = rng.random()
    if roll < 0.65:
        return ("app_cycle", rng.choice(available_apps))
    if roll < 0.85:
        return ("terminal_io_mem", "TERMINAL")
    return ("recents_switch", "RECENTS")


def run_soak_session(
    cfg: VMConfig,
    work_dir: Path,
    *,
    duration_s: float,
    seed: int,
) -> dict:
    rng = random.Random(seed)
    disk_fmt = cfg.resolved_disk_format()
    data_disk = work_dir / "soak-data.img"
    create_data_disk(data_disk, disk_fmt)
    available_apps = [a for a in APP_ORDER if a in DISPLAYS[cfg.display]["apps"]]

    action_log: list[dict] = []
    mem_series: list[dict] = []

    def sample_mem(st: int) -> None:
        out = vm.serial_cmd("free", timeout_s=5.0)
        parsed = parse_free_snapshot(out)
        if parsed is not None:
            parsed["step"] = st
            mem_series.append(parsed)

    with ProdVM(cfg, boot_dir=work_dir / "boot-soak", data_disk=data_disk) as vm:
        boot_s = vm.wait_desktop()

        # Baseline memory sample at step 0 via root serial bsh.
        sample_mem(0)

        soak_start = time.monotonic()
        step = 0
        while time.monotonic() - soak_start < duration_s:
            step += 1
            kind, target = choose_next_action(rng, available_apps)
            t_step = time.monotonic()
            if kind == "app_cycle":
                res = vm.open_app(target, tag=f"soak_s{step}_{target.lower()}")
                taps = rng.randint(1, 2)
                for _ in range(taps):
                    vm.tap_content_center()
                    vm.sleep_checked(0.35, stage=f"soak-tap-{step}")
                vm.return_home(tag=f"soak_s{step}_home")
                detail = {"open_s": res["open_latency_s"], "taps": taps}
            elif kind == "terminal_io_mem":
                res = vm.open_app("TERMINAL", tag=f"soak_s{step}_term")
                vm.sleep_checked(0.5, stage=f"soak-term-{step}")
                vm.type_text(f"echo step{step} > SOAK.TXT\n", gap=0.04)
                vm.sleep_checked(0.8, stage=f"soak-write-{step}")
                vm.return_home(tag=f"soak_s{step}_home")
                detail = {"open_s": res["open_latency_s"]}
            else:
                vm.tap_point(vm.prof["recents"])
                vm.sleep_checked(0.9, stage=f"soak-recents-{step}")
                vm.return_home(tag=f"soak_s{step}_recents_home")
                detail = {}

            sample_mem(step)
            action_log.append(
                {
                    "step": step,
                    "kind": kind,
                    "target": target,
                    "elapsed_s": round(time.monotonic() - t_step, 2),
                    "detail": detail,
                }
            )
            vm.sentinel.assert_healthy(stage=f"soak-step-{step}")

        # Final memory sample at end of soak.
        sample_mem(step)

        vm.sentinel.assert_healthy(stage="soak-end")
        sentinel_dict = vm.sentinel.report.to_dict()
        serial_perf = parse_serial_perf(vm.sentinel.text)
        actual_duration_s = round(time.monotonic() - soak_start, 2)

    # Fit steady-state slope skipping cold step-0 baseline once >= 3 samples exist.
    slope_series = mem_series[1:] if len(mem_series) >= 3 else mem_series
    slope_kb_per_step = (
        round(linear_slope([(float(m["step"]), float(m["alloc_k"])) for m in slope_series]), 2)
        if len(slope_series) >= 2
        else None
    )
    alloc_delta_kb = (
        (mem_series[-1]["alloc_k"] - mem_series[0]["alloc_k"]) if len(mem_series) >= 2 else None
    )
    steady_alloc_delta_kb = (
        (slope_series[-1]["alloc_k"] - slope_series[0]["alloc_k"]) if len(slope_series) >= 2 else None
    )

    return {
        "seed": seed,
        "boot_s": round(boot_s, 2),
        "actual_duration_s": actual_duration_s,
        "steps_completed": len(action_log),
        "actions": action_log,
        "mem_samples": mem_series,
        "alloc_delta_kb": alloc_delta_kb,
        "leak_slope_kb_per_step": slope_kb_per_step,
        "serial_perf": serial_perf,
        "sentinel": sentinel_dict,
    }


def run_self_test() -> int:
    """Zero-QEMU self-test verifying seeded action determinism."""
    apps = list(APP_ORDER)
    r1 = random.Random(12345)
    r2 = random.Random(12345)
    seq1 = [choose_next_action(r1, apps) for _ in range(30)]
    seq2 = [choose_next_action(r2, apps) for _ in range(30)]
    assert seq1 == seq2, "seeded soak action sequence is non-deterministic"
    kinds = {k for k, _ in seq1}
    assert kinds == {"app_cycle", "terminal_io_mem", "recents_switch"}, f"unexpected action coverage: {kinds}"
    print("e2e-soak self-test: PASS (seeded determinism + action coverage)")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="BerryOS seeded chaotic soak stress runner")
    ap.add_argument("--self-test", action="store_true", help="Run zero-QEMU self-test and exit")
    ap.add_argument("--image", type=Path, default=None, help="Production image path")
    ap.add_argument("--code", type=Path, default=None, help="EDK2 firmware path")
    ap.add_argument("--qemu", default="qemu-system-aarch64")
    ap.add_argument("--accel", default="auto", choices=("auto", "hvf", "kvm", "tcg"))
    ap.add_argument("--display", default="1080x1920@60", choices=tuple(DISPLAYS))
    ap.add_argument("--mem", default="256M", help="Guest RAM (default 256M low-RAM pressure)")
    ap.add_argument("--smp", type=int, default=2, help="Guest vCPU count (default 2 for SMP races)")
    ap.add_argument("--disk-format", default="auto", choices=("auto", "fat16", "fat12"))
    ap.add_argument("--boot-timeout", type=float, default=None)
    ap.add_argument("--duration", type=float, default=900.0, help="Soak duration in seconds (default 900s = 15m)")
    ap.add_argument("--seed", type=int, default=None, help="Deterministic RNG seed (random if omitted)")
    ap.add_argument("--max-leak-kb-per-step", type=float, default=512.0, help="Leak slope fail threshold (KiB/step)")
    ap.add_argument("--output", type=Path, default=ROOT / "out/logs/e2e-soak", help="Output directory")
    args = ap.parse_args(argv)

    if args.self_test:
        return run_self_test()

    seed = args.seed if args.seed is not None else secrets.randbelow(1_000_000_000)
    try:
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
            disk_format=args.disk_format,
            boot_timeout=args.boot_timeout,
        )
    except E2EError as exc:
        print(f"soak-e2e config error: {exc}", file=sys.stderr)
        return 2

    if not cfg.image.is_file():
        print(f"soak-e2e error: image not found: {cfg.image}", file=sys.stderr)
        return 2

    accel = cfg.resolved_accel()
    run_ts = time.strftime("%Y%m%d-%H%M%S")
    out_dir = args.output / run_ts
    out_dir.mkdir(parents=True, exist_ok=True)
    repro_cmd = (
        f"python3 -B tools/e2e/suite_soak.py --image {shlex.quote(str(cfg.image))} "
        f"--accel {accel} --display {cfg.display} --mem {cfg.mem} --smp {cfg.smp} "
        f"--duration {args.duration} --seed {seed}"
    )

    print(
        f"==> BerryOS Chaotic Soak ({SCHEMA}) image={cfg.image.name} accel={accel} "
        f"mem={cfg.mem} smp={cfg.smp} duration={args.duration:.0f}s seed={seed}",
        flush=True,
    )

    with tempfile.TemporaryDirectory(prefix="berry-e2e-soak.") as td:
        work_dir = Path(td)
        try:
            detail = run_soak_session(cfg, work_dir, duration_s=args.duration, seed=seed)
            slope = detail["leak_slope_kb_per_step"]
            wedges = len(detail["sentinel"]["wedge_hits"])
            failed_reasons: list[str] = []
            if wedges > 0:
                failed_reasons.append(f"wedge_hits={wedges}")
            if slope is not None and slope > args.max_leak_kb_per_step:
                failed_reasons.append(f"leak_slope={slope} KiB/step > {args.max_leak_kb_per_step}")

            verdict = "FAIL" if failed_reasons else "PASS"
            receipt = {
                "schema": SCHEMA,
                "timestamp": run_ts,
                "image": str(cfg.image),
                "accel": accel,
                "display": cfg.display,
                "mem": cfg.mem,
                "smp": cfg.smp,
                "duration_target_s": args.duration,
                "seed": seed,
                "verdict": verdict,
                "failed_reasons": failed_reasons,
                "detail": detail,
            }
            if verdict == "FAIL":
                bundle = save_evidence_bundle(
                    dest_dir=out_dir / "evidence",
                    journey_name=f"soak-seed{seed}",
                    status="fail",
                    work_dir=work_dir,
                    report=receipt,
                    repro_cmd=repro_cmd,
                )
                receipt["evidence_dir"] = str(bundle)
            receipt_path = out_dir / "receipt.json"
            receipt_path.write_text(json.dumps(receipt, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
            print(
                f"==> Soak {verdict}: steps={detail['steps_completed']} "
                f"elapsed={detail['actual_duration_s']}s seed={seed} "
                f"alloc_delta={detail['alloc_delta_kb']}K slope={slope}K/step "
                f"frame_drops={detail['sentinel']['frame_drops']} | receipt: {receipt_path}",
                flush=True,
            )
            return 1 if verdict == "FAIL" else 0
        except Exception as exc:
            stage = getattr(exc, "stage", "exception")
            err_report = {
                "schema": SCHEMA,
                "timestamp": run_ts,
                "seed": seed,
                "verdict": "FAIL",
                "stage": stage,
                "error": str(exc),
                "traceback": traceback.format_exc(),
            }
            bundle = save_evidence_bundle(
                dest_dir=out_dir / "evidence",
                journey_name=f"soak-seed{seed}",
                status="fail",
                work_dir=work_dir,
                report=err_report,
                repro_cmd=repro_cmd,
            )
            (out_dir / "receipt.json").write_text(
                json.dumps(err_report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
            )
            print(f"  [FAIL] soak-e2e seed={seed} [{stage}]: {exc}", file=sys.stderr)
            print(f"         evidence -> {bundle}", file=sys.stderr)
            return 1


if __name__ == "__main__":
    raise SystemExit(main())
