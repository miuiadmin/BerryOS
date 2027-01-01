#!/usr/bin/env python3
"""BerryOS Macro Performance & Leak-Slope E2E Suite (Phase 3, berry.e2e-perf.v1).

Measures user-visible macro KPIs on the real production image:
1. Cold boot breakdown (host wall-clock boot_s + guest bootface reveal_ms / fin_ms).
2. App cold-open latency across N churn rounds (P50 / P95 / max).
3. Compositor & input health (WinApp/SysFace frame count, frame_drops, submit_busy, pressure).
4. Kernel memory & process leak slope via real `bsh` `free` & `ps` snapshots persisted to FAT disk.
5. Rolling baseline regression check against the last 10 runs on the same accel/display profile.

Examples:
    python3 -B tools/e2e/suite_perf.py --self-test
    python3 -B tools/e2e/suite_perf.py --accel tcg --churn-rounds 6
    python3 -B tools/e2e/suite_perf.py --accel hvf --churn-rounds 50 --enforce-timing --record-history
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import shlex
import sys
import tempfile
import time
import traceback

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "tools"
SCHEMA = "berry.e2e-perf.v1"

if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

from e2e.evidence import save_evidence_bundle
from e2e.harness import (
    DISPLAYS,
    ProdVM,
    VMConfig,
    create_data_disk,
    default_edk2_code,
    default_image,
    read_data_file,
)
from e2e.perf_metrics import (
    append_history,
    evaluate_regressions,
    format_markdown_report,
    linear_slope,
    load_history,
    parse_free_snapshot,
    parse_ps_snapshot,
    parse_serial_perf,
    percentile,
)
from e2e.qmp import app_area, rect_change_ratio
from e2e.sentinel import E2EError

CHURN_APPS: tuple[str, ...] = ("BROWSER", "SETTINGS", "FILES", "CONTACTS", "PHOTOS", "MMS")


def _sample_mem_ps(vm: ProdVM, rnd: int, mem_samples: list[dict], ps_samples: list[dict]) -> None:
    """Collect real kernel `free` and `ps` snapshots via root serial bsh (zero GUI perturbation)."""
    free_out = vm.serial_cmd("free", timeout_s=5.0)
    parsed_m = parse_free_snapshot(free_out)
    if parsed_m is not None:
        parsed_m["round"] = rnd
        mem_samples.append(parsed_m)

    ps_out = vm.serial_cmd("ps", timeout_s=5.0)
    parsed_p = parse_ps_snapshot(ps_out)
    if parsed_p["task_count"] > 0:
        ps_samples.append(
            {
                "round": rnd,
                "task_count": parsed_p["task_count"],
                "exited_count": parsed_p["exited_count"],
            }
        )


def run_perf_session(
    cfg: VMConfig,
    work_dir: Path,
    *,
    churn_rounds: int,
    sample_every: int,
) -> dict:
    """Execute one complete macro-perf + churn leak-slope session on a fresh persistent data disk."""
    disk_fmt = cfg.resolved_disk_format()
    data_disk = work_dir / "perf-data.img"
    create_data_disk(data_disk, disk_fmt)

    mem_samples: list[dict] = []
    ps_samples: list[dict] = []
    open_latencies: list[float] = []
    per_app_latencies: dict[str, list[float]] = {}

    with ProdVM(cfg, boot_dir=work_dir / "boot-perf", data_disk=data_disk) as vm:
        boot_wall_s = vm.wait_desktop()

        # Sample 0: baseline kernel memstat & procstat snapshot before churn.
        _sample_mem_ps(vm, 0, mem_samples, ps_samples)

        # N-round real desktop app open -> tap -> return Home churn.
        for r in range(1, churn_rounds + 1):
            app_id = CHURN_APPS[(r - 1) % len(CHURN_APPS)]
            res = vm.open_app(app_id, tag=f"churn_r{r}_{app_id.lower()}")
            lat = float(res["open_latency_s"])
            open_latencies.append(lat)
            per_app_latencies.setdefault(app_id, []).append(lat)
            vm.tap_content_center()
            vm.sleep_checked(0.4, stage=f"churn-hold-{r}")
            vm.return_home(tag=f"churn_r{r}_home")

            if r % sample_every == 0 or r == churn_rounds:
                _sample_mem_ps(vm, r, mem_samples, ps_samples)

        # Rapid zero-gap typing burst check inside TERMINAL.
        vm.open_app("TERMINAL", tag="perf_typing_term")
        vm.sleep_checked(0.8, stage="perf-typing-settle")
        pre_burst = vm.capture("perf_typing_pre")
        t_type0 = time.monotonic()
        vm.type_text("echo perfburst0123456789abcdef\n", gap=0.0)
        typing_send_s = time.monotonic() - t_type0
        vm.sleep_checked(1.5, stage="perf-typing-after")
        post_burst = vm.capture("perf_typing_post")
        area = app_area(pre_burst[0], pre_burst[1], vm.prof["sb_h"], vm.prof["nav_h"])
        burst_diff = rect_change_ratio(pre_burst, post_burst, area)
        if burst_diff <= 0.0:
            raise E2EError(
                "TERMINAL screen did not update after rapid typing burst in perf suite",
                stage="perf-typing",
                log_path=vm.serial_path,
            )
        vm.return_home(tag="perf_final_home")
        vm.sentinel.assert_healthy(stage="perf-end")
        sentinel_report = vm.sentinel.report.to_dict()
        serial_perf = parse_serial_perf(vm.sentinel.text)

    steady_samples = [s for s in mem_samples if s["round"] >= len(CHURN_APPS)]
    if len(steady_samples) >= 2:
        slope_samples = steady_samples
        slope_mode = "steady_state"
    else:
        slope_samples = mem_samples
        slope_mode = "all_rounds"

    if len(mem_samples) >= 2:
        alloc_delta_kb = mem_samples[-1]["alloc_k"] - mem_samples[0]["alloc_k"]
        free_delta_kb = mem_samples[-1]["free_k"] - mem_samples[0]["free_k"]
        committed_delta_kb = mem_samples[-1]["committed_k"] - mem_samples[0]["committed_k"]
        steady_alloc_delta_kb = slope_samples[-1]["alloc_k"] - slope_samples[0]["alloc_k"]
        steady_committed_delta_kb = slope_samples[-1]["committed_k"] - slope_samples[0]["committed_k"]
        leak_slope_kb_per_round = linear_slope(
            [(float(s["round"]), float(s["alloc_k"])) for s in slope_samples]
        )
    else:
        alloc_delta_kb = None
        free_delta_kb = None
        committed_delta_kb = None
        steady_alloc_delta_kb = None
        steady_committed_delta_kb = None
        leak_slope_kb_per_round = None

    task_delta = (
        (ps_samples[-1]["task_count"] - ps_samples[0]["task_count"])
        if len(ps_samples) >= 2
        else None
    )

    kpis: dict[str, float] = {
        "boot_wall_s": round(boot_wall_s, 3),
        "app_open_p50_s": round(percentile(open_latencies, 50), 3),
        "app_open_p95_s": round(percentile(open_latencies, 95), 3),
        "app_open_max_s": round(max(open_latencies) if open_latencies else 0.0, 3),
        "typing_send_s": round(typing_send_s, 3),
    }
    if serial_perf["bootface"] is not None:
        kpis["boot_reveal_ms"] = float(serial_perf["bootface"]["reveal_ms"])
        kpis["boot_fin_ms"] = float(serial_perf["bootface"]["fin_ms"])

    return {
        "kpis": kpis,
        "per_app_open_s": {k: [round(x, 3) for x in v] for k, v in sorted(per_app_latencies.items())},
        "serial_perf": serial_perf,
        "sentinel": sentinel_report,
        "memory_samples": mem_samples,
        "ps_samples": ps_samples,
        "memory_summary": {
            "samples_collected": len(mem_samples),
            "slope_mode": slope_mode,
            "alloc_delta_kb": alloc_delta_kb,
            "free_delta_kb": free_delta_kb,
            "committed_delta_kb": committed_delta_kb,
            "steady_alloc_delta_kb": steady_alloc_delta_kb,
            "steady_committed_delta_kb": steady_committed_delta_kb,
            "leak_slope_kb_per_round": (
                round(leak_slope_kb_per_round, 2) if leak_slope_kb_per_round is not None else None
            ),
            "task_count_delta": task_delta,
        },
    }


def evaluate_deterministic_gates(
    session: dict,
    *,
    max_frame_drops: int,
    max_leak_kb_per_round: float,
    max_task_delta: int,
) -> tuple[dict[str, dict], bool]:
    """Evaluate zero-flakiness deterministic counters and leak bounds."""
    sent = session["sentinel"]
    mem = session["memory_summary"]
    gates: dict[str, dict] = {}
    all_ok = True

    def add(name: str, measured, limit, ok: bool) -> None:
        nonlocal all_ok
        if not ok:
            all_ok = False
        gates[name] = {
            "measured": measured,
            "limit": limit,
            "status": "OK" if ok else "FAIL",
        }

    drops = int(sent["frame_drops"])
    add("frame_drops", drops, f"<= {max_frame_drops}", drops <= max_frame_drops)

    wedges = len(sent["wedge_hits"])
    add("wedge_hits", wedges, "== 0", wedges == 0)

    slope = mem["leak_slope_kb_per_round"]
    if slope is not None:
        add(
            "mem_leak_slope_kb_per_round",
            slope,
            f"<= {max_leak_kb_per_round}",
            slope <= max_leak_kb_per_round,
        )
    else:
        gates["mem_leak_slope_kb_per_round"] = {
            "measured": "unavailable",
            "limit": f"<= {max_leak_kb_per_round}",
            "status": "SKIP",
        }

    tdelta = mem["task_count_delta"]
    if tdelta is not None:
        add("task_count_delta", tdelta, f"<= {max_task_delta}", tdelta <= max_task_delta)
    else:
        gates["task_count_delta"] = {
            "measured": "unavailable",
            "limit": f"<= {max_task_delta}",
            "status": "SKIP",
        }

    return gates, all_ok


def run_self_test() -> int:
    """Zero-QEMU self-test for perf telemetry parsing, leak-slope OLS, and rolling baseline gating."""
    sample_serial = (
        "bootface: ev=20 fed=20 drop=0 rej=0 t0=800 fin=2100 reveal=2500 pm=1000\n"
        "guifbd: F sid=ffff cls=SysFace full=1 k=1\n"
        "guifbd: F sid=4 cls=WinApp full=0 k=1\n"
        "guifbd: F sid=4 cls=WinApp full=0 k=1\n"
        "eco: pressure p1\n"
        "eco: pressure p2\n"
    )
    sp = parse_serial_perf(sample_serial)
    assert sp["bootface"]["reveal_ms"] == 2500
    assert sp["frames_winapp"] == 2 and sp["frames_sysface"] == 1
    assert sp["pressure_events"] == 2 and sp["pressure_max"] == 2

    m0 = parse_free_snapshot("mem: total=262144K reserved=4096K alloc=40000K free=218048K committed=12000K\n")
    m1 = parse_free_snapshot("mem: total=262144K reserved=4096K alloc=45000K free=213048K committed=17000K\n")
    assert m0 is not None and m1 is not None and m1["alloc_k"] - m0["alloc_k"] == 5000

    ps = parse_ps_snapshot(
        "user_svcmgr Blocked cpu=120ms sw=40 wk=38 hcpu=0\n"
        "user_launcher Running cpu=350ms sw=90 wk=85 hcpu=0\n"
    )
    assert ps["task_count"] == 2 and ps["exited_count"] == 0

    slope = linear_slope([(0.0, 40000.0), (5.0, 42500.0), (10.0, 45000.0)])
    assert abs(slope - 500.0) < 1e-6

    assert abs(percentile([1.0, 2.0, 3.0, 4.0], 50) - 2.5) < 1e-6
    assert abs(percentile([1.0, 2.0, 3.0, 4.0], 95) - 3.85) < 1e-6

    # Rolling regression check: +10% OK, +20% WARN, +40% FAIL.
    hist = [{"kpis": {"boot_wall_s": 5.0, "app_open_p95_s": 2.0, "typing_send_s": 1.0}} for _ in range(5)]
    cmp = evaluate_regressions(
        {"boot_wall_s": 5.5, "app_open_p95_s": 2.4, "typing_send_s": 1.4},
        hist,
        warn_pct=15.0,
        fail_pct=30.0,
    )
    by_metric = {row["metric"]: row["status"] for row in cmp}
    assert by_metric == {"boot_wall_s": "OK", "app_open_p95_s": "WARN", "typing_send_s": "FAIL"}

    with tempfile.TemporaryDirectory(prefix="berry-perf-selftest.") as td:
        hp = Path(td) / "hist.jsonl"
        append_history(hp, {"kpis": {"boot_wall_s": 4.2}})
        append_history(hp, {"kpis": {"boot_wall_s": 4.4}})
        loaded = load_history(hp, window=10)
        assert len(loaded) == 2

        md = format_markdown_report(
            {
                "schema": SCHEMA,
                "image": "berryos.img",
                "accel": "hvf",
                "display": "1080x1920@60",
                "mem": "256M",
                "smp": 1,
                "churn_rounds": 10,
                "verdict": "PASS",
                "comparisons": cmp,
                "deterministic_gates": {
                    "frame_drops": {"measured": 0, "limit": "<= 0", "status": "OK"}
                },
            }
        )
        assert "# BerryOS Macro Performance Report" in md and "| `boot_wall_s` |" in md

    print("e2e-perf self-test: PASS (parsers + OLS leak slope + rolling regression gate)")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="BerryOS macro performance & leak-slope E2E suite")
    ap.add_argument("--self-test", action="store_true", help="Run zero-QEMU self-test and exit")
    ap.add_argument("--image", type=Path, default=None, help="Production image path")
    ap.add_argument("--code", type=Path, default=None, help="EDK2 firmware path")
    ap.add_argument("--qemu", default="qemu-system-aarch64", help="QEMU executable")
    ap.add_argument("--accel", default="auto", choices=("auto", "hvf", "kvm", "tcg"))
    ap.add_argument("--display", default="1080x1920@60", choices=tuple(DISPLAYS))
    ap.add_argument("--mem", default="256M")
    ap.add_argument("--smp", type=int, default=1)
    ap.add_argument("--disk-format", default="auto", choices=("auto", "fat16", "fat12"))
    ap.add_argument("--boot-timeout", type=float, default=None)
    ap.add_argument("--churn-rounds", type=int, default=12, help="App open/close churn rounds (default 12 = 1 warmup + 1 steady-state cycle; 50 nightly)")
    ap.add_argument("--sample-every", type=int, default=6, help="Collect kernel free/ps snapshot every N churn rounds")
    ap.add_argument("--max-frame-drops", type=int, default=0, help="Deterministic gate limit for frame drops")
    ap.add_argument("--max-leak-kb-per-round", type=float, default=64.0, help="Deterministic gate limit for steady-state KiB/round memory slope")
    ap.add_argument("--max-task-delta", type=int, default=2, help="Deterministic gate limit for leaked live tasks")
    ap.add_argument("--warn-pct", type=float, default=15.0, help="Timing regression WARN threshold (percent)")
    ap.add_argument("--fail-pct", type=float, default=30.0, help="Timing regression FAIL threshold (percent)")
    ap.add_argument("--enforce-timing", action="store_true", help="Fail run when timing KPIs exceed --fail-pct (use on fixed HVF/KVM runner)")
    ap.add_argument("--record-history", action="store_true", help="Append passing run KPIs to rolling history JSONL")
    ap.add_argument("--history-dir", type=Path, default=ROOT / "out/perf-history", help="Directory for rolling baseline JSONL files")
    ap.add_argument("--output", type=Path, default=ROOT / "out/logs/e2e-perf", help="Output directory for receipt, report.md, and evidence")
    args = ap.parse_args(argv)

    if args.self_test:
        return run_self_test()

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
        print(f"perf-e2e config error: {exc}", file=sys.stderr)
        return 2

    if not cfg.image.is_file():
        print(f"perf-e2e error: image not found: {cfg.image}", file=sys.stderr)
        return 2

    accel = cfg.resolved_accel()
    run_ts = time.strftime("%Y%m%d-%H%M%S")
    out_dir = args.output / run_ts
    out_dir.mkdir(parents=True, exist_ok=True)
    history_path = args.history_dir / f"perf-{accel}-{cfg.display.replace('@', '_')}.jsonl"
    repro_cmd = (
        f"python3 -B tools/e2e/suite_perf.py --image {shlex.quote(str(cfg.image))} "
        f"--accel {accel} --display {cfg.display} --churn-rounds {args.churn_rounds}"
    )

    print(
        f"==> BerryOS Macro Perf ({SCHEMA}) image={cfg.image.name} accel={accel} "
        f"display={cfg.display} churn_rounds={args.churn_rounds}",
        flush=True,
    )

    with tempfile.TemporaryDirectory(prefix="berry-e2e-perf.") as td:
        work_dir = Path(td)
        try:
            session = run_perf_session(
                cfg,
                work_dir,
                churn_rounds=args.churn_rounds,
                sample_every=max(1, args.sample_every),
            )
            det_gates, det_ok = evaluate_deterministic_gates(
                session,
                max_frame_drops=args.max_frame_drops,
                max_leak_kb_per_round=args.max_leak_kb_per_round,
                max_task_delta=args.max_task_delta,
            )
            history_rows = load_history(history_path, window=10)
            comparisons = evaluate_regressions(
                session["kpis"],
                history_rows,
                warn_pct=args.warn_pct,
                fail_pct=args.fail_pct,
            )
            timing_failed = any(row["status"] == "FAIL" for row in comparisons)
            timing_warned = any(row["status"] == "WARN" for row in comparisons)

            if not det_ok or (args.enforce_timing and timing_failed):
                verdict = "FAIL"
            elif timing_failed or timing_warned:
                verdict = "WARN"
            else:
                verdict = "PASS"

            receipt = {
                "schema": SCHEMA,
                "timestamp": run_ts,
                "image": str(cfg.image),
                "accel": accel,
                "display": cfg.display,
                "mem": cfg.mem,
                "smp": cfg.smp,
                "churn_rounds": args.churn_rounds,
                "enforce_timing": args.enforce_timing,
                "verdict": verdict,
                "kpis": session["kpis"],
                "comparisons": comparisons,
                "deterministic_gates": det_gates,
                "memory_summary": session["memory_summary"],
                "memory_samples": session["memory_samples"],
                "ps_samples": session["ps_samples"],
                "per_app_open_s": session["per_app_open_s"],
                "serial_perf": session["serial_perf"],
                "sentinel": session["sentinel"],
            }

            if verdict == "FAIL":
                bundle = save_evidence_bundle(
                    dest_dir=out_dir / "evidence",
                    journey_name="perf",
                    status="fail",
                    work_dir=work_dir,
                    report=receipt,
                    repro_cmd=repro_cmd,
                )
                receipt["evidence_dir"] = str(bundle)

            md = format_markdown_report(receipt)
            (out_dir / "receipt.json").write_text(
                json.dumps(receipt, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
            )
            (out_dir / "report.md").write_text(md, encoding="utf-8")

            if args.record_history and verdict != "FAIL":
                append_history(
                    history_path,
                    {
                        "timestamp": run_ts,
                        "image": cfg.image.name,
                        "accel": accel,
                        "display": cfg.display,
                        "churn_rounds": args.churn_rounds,
                        "kpis": session["kpis"],
                        "memory_summary": session["memory_summary"],
                    },
                )

            print(md, flush=True)
            print(f"==> Perf receipt: {out_dir / 'receipt.json'}", flush=True)
            return 1 if verdict == "FAIL" else 0

        except Exception as exc:
            stage = getattr(exc, "stage", "exception")
            err_report = {
                "schema": SCHEMA,
                "timestamp": run_ts,
                "verdict": "FAIL",
                "stage": stage,
                "error": str(exc),
                "traceback": traceback.format_exc(),
            }
            bundle = save_evidence_bundle(
                dest_dir=out_dir / "evidence",
                journey_name="perf",
                status="fail",
                work_dir=work_dir,
                report=err_report,
                repro_cmd=repro_cmd,
            )
            (out_dir / "receipt.json").write_text(
                json.dumps(err_report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
            )
            print(f"  [FAIL] perf-e2e [{stage}]: {exc}", file=sys.stderr)
            print(f"         evidence -> {bundle}", file=sys.stderr)
            return 1


if __name__ == "__main__":
    raise SystemExit(main())
