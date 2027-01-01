#!/usr/bin/env python3
"""BerryOS Unified 4-Track Qualification Orchestrator (berry.e2e-all.v1).

Runs all four black-box E2E tracks from one command and renders a single executive
Markdown qualification scorecard (`SUMMARY.md`) plus machine-readable `summary.json`.

Profiles:
  quick   (~3 min on HVF):  self-tests + check-bap-all + J1,J4,J5 + P1,P2 + perf(12) + soak(30s) + compat(C7,C8,C9)
  full    (~12 min on HVF): self-tests + check-bap-all + J1..J5   + P1..P5 + perf(18) + soak(120s) + compat(C1..C9)
  release (~35 min on HVF): self-tests + check-bap-all + J1..J5   + P1..P5 + perf(50,--enforce-timing) + soak(900s) + compat(C1..C9)

Examples:
    python3 -B tools/e2e/run_all.py --self-test
    python3 -B tools/e2e/run_all.py --profile quick --dry-run
    python3 -B tools/e2e/run_all.py --profile quick --image out/gpt/berryos.img --accel hvf
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import shlex
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "tools"
SCHEMA = "berry.e2e-all.v1"

if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

from e2e.harness import default_edk2_code, default_image


def build_plan(
    *,
    profile: str,
    image: Path,
    cli_image: Path,
    x86_image: Path,
    code: Path,
    accel: str,
    enforce_timing: bool,
) -> list[dict]:
    """Construct the ordered list of qualification stages for a profile."""
    py = sys.executable
    if profile == "quick":
        journeys = "J1,J4,J5,J6,J8,J9,J10,J11"
        pkg_suites = "P1,P2"
        churn_rounds = 12
        sample_every = 6
        soak_s = 30
        compat_cells = "C7,C8,C9"
    elif profile == "full":
        journeys = "J1,J2,J3,J4,J5,J6,J7,J8,J9,J10,J11"
        pkg_suites = "P1,P2,P3,P4,P5"
        churn_rounds = 18
        sample_every = 6
        soak_s = 120
        compat_cells = "C1,C2,C3,C4,C5,C6,C7,C8,C9"
    elif profile == "release":
        journeys = "J1,J2,J3,J4,J5,J6,J7,J8,J9,J10,J11"
        pkg_suites = "P1,P2,P3,P4,P5"
        churn_rounds = 50
        sample_every = 10
        soak_s = 900
        compat_cells = "C1,C2,C3,C4,C5,C6,C7,C8,C9"
    else:
        raise ValueError(f"unknown profile: {profile!r}")

    perf_cmd = [
        py,
        "-B",
        str(TOOLS / "e2e/suite_perf.py"),
        "--image",
        str(image),
        "--code",
        str(code),
        "--accel",
        accel,
        "--churn-rounds",
        str(churn_rounds),
        "--sample-every",
        str(sample_every),
        "--record-history",
    ]
    if enforce_timing or profile == "release":
        perf_cmd.append("--enforce-timing")

    return [
        {
            "id": "S0_check_bap_all",
            "track": "Static Gate",
            "cmd": [py, "-B", str(TOOLS / "check-bap-all.py")],
        },
        {
            "id": "T1_prod_e2e",
            "track": f"Track 1 · Prod E2E ({journeys})",
            "cmd": [
                py,
                "-B",
                str(TOOLS / "e2e/runner.py"),
                "--image",
                str(image),
                "--code",
                str(code),
                "--accel",
                accel,
                "--journeys",
                journeys,
            ],
        },
        {
            "id": "T2_pkg_e2e",
            "track": f"Track 2 · Package .bap E2E ({pkg_suites})",
            "cmd": [
                py,
                "-B",
                str(TOOLS / "e2e/suite_pkg.py"),
                "--suites",
                pkg_suites,
            ],
        },
        {
            "id": "T3a_perf_e2e",
            "track": f"Track 3a · Macro Perf & Leak ({churn_rounds}r)",
            "cmd": perf_cmd,
        },
        {
            "id": "T3b_soak_e2e",
            "track": f"Track 3b · 256M SMP=2 Soak ({soak_s}s)",
            "cmd": [
                py,
                "-B",
                str(TOOLS / "e2e/suite_soak.py"),
                "--image",
                str(image),
                "--code",
                str(code),
                "--accel",
                accel,
                "--mem",
                "256M",
                "--smp",
                "2",
                "--duration",
                str(soak_s),
            ],
        },
        {
            "id": "T4_compat_matrix",
            "track": f"Track 4 · Compat Matrix ({compat_cells})",
            "cmd": [
                py,
                "-B",
                str(TOOLS / "e2e/matrix_compat.py"),
                "--image",
                str(image),
                "--cli-image",
                str(cli_image),
                "--x86-image",
                str(x86_image),
                "--code",
                str(code),
                "--cells",
                compat_cells,
            ],
        },
    ]


def format_summary_markdown(summary: dict) -> str:
    lines = [
        f"# BerryOS 4-Track Qualification Summary (`{summary['schema']}`)",
        "",
        f"- **Profile**: `{summary['profile']}`",
        f"- **Desktop Image**: `{summary['image']}`",
        f"- **Accelerator**: `{summary['accel']}`",
        f"- **Verdict**: **{summary['verdict']}** ({summary['passed']} passed, {summary['failed']} failed, total {summary['total_elapsed_s']}s)",
        "",
        "| Stage | Track | Status | Elapsed | Command |",
        "| :--- | :--- | :--- | ---: | :--- |",
    ]
    for row in summary["stages"]:
        lines.append(
            f"| `{row['id']}` | {row['track']} | **{row['status']}** | {row['elapsed_s']}s | `{row['cmd_short']}` |"
        )
    return "\n".join(lines) + "\n"


def run_self_test() -> int:
    """Zero-QEMU self-test verifying plan generation for all 3 profiles and summary rendering."""
    for prof in ("quick", "full", "release"):
        plan = build_plan(
            profile=prof,
            image=Path("out/gpt/berryos.img"),
            cli_image=Path("out/gpt/berryos-shell.img"),
            x86_image=Path("out/berrydump-x86_64.img"),
            code=Path("/tmp/code.fd"),
            accel="hvf",
            enforce_timing=False,
        )
        assert len(plan) == 6, f"expected 6 stages for {prof}, got {len(plan)}"
        if prof == "release":
            perf_stage = next(s for s in plan if s["id"] == "T3a_perf_e2e")
            assert "--enforce-timing" in perf_stage["cmd"]
            assert "50" in perf_stage["cmd"]

    md = format_summary_markdown(
        {
            "schema": SCHEMA,
            "profile": "quick",
            "image": "out/gpt/berryos.img",
            "accel": "hvf",
            "verdict": "PASS",
            "passed": 1,
            "failed": 0,
            "total_elapsed_s": 12.3,
            "stages": [
                {
                    "id": "S0_check_bap_all",
                    "track": "Static Gate",
                    "status": "PASS",
                    "elapsed_s": 0.2,
                    "cmd_short": "check-bap-all.py",
                }
            ],
        }
    )
    assert "# BerryOS 4-Track Qualification Summary" in md and "| `S0_check_bap_all` |" in md
    print("e2e-all self-test: PASS (quick/full/release plans + summary renderer)")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="BerryOS unified 4-track E2E qualification orchestrator")
    ap.add_argument("--self-test", action="store_true", help="Run zero-QEMU self-test and exit")
    ap.add_argument("--dry-run", action="store_true", help="Print planned stages as JSON and exit")
    ap.add_argument("--profile", default="quick", choices=("quick", "full", "release"), help="Qualification depth profile")
    ap.add_argument("--image", type=Path, default=None, help="Desktop production image path")
    ap.add_argument("--cli-image", type=Path, default=ROOT / "out/gpt/berryos-shell.img", help="Headless CLI EFI image path")
    ap.add_argument("--x86-image", type=Path, default=ROOT / "out/berrydump-x86_64.img", help="x86_64 OVMF diagnostic image path")
    ap.add_argument("--code", type=Path, default=None, help="EDK2 AArch64 firmware path")
    ap.add_argument("--accel", default="auto", choices=("auto", "hvf", "kvm", "tcg"))
    ap.add_argument("--enforce-timing", action="store_true", help="Enforce >30 percent timing gate in perf-e2e")
    ap.add_argument("--stop-on-fail", action="store_true", help="Stop immediately when a stage fails")
    ap.add_argument("--output", type=Path, default=ROOT / "out/logs/e2e-all", help="Output directory for SUMMARY.md & summary.json")
    args = ap.parse_args(argv)

    if args.self_test:
        return run_self_test()

    image = (args.image or default_image()).resolve()
    cli_image = args.cli_image.resolve()
    x86_image = args.x86_image.resolve()
    code = (args.code or default_edk2_code()).resolve()
    plan = build_plan(
        profile=args.profile,
        image=image,
        cli_image=cli_image,
        x86_image=x86_image,
        code=code,
        accel=args.accel,
        enforce_timing=args.enforce_timing,
    )

    if args.dry_run:
        print(
            json.dumps(
                {
                    "schema": SCHEMA,
                    "profile": args.profile,
                    "image": str(image),
                    "cli_image": str(cli_image),
                    "x86_image": str(x86_image),
                    "accel": args.accel,
                    "stages": [{"id": s["id"], "track": s["track"], "cmd": shlex.join(s["cmd"])} for s in plan],
                },
                indent=2,
                ensure_ascii=False,
            )
        )
        return 0

    run_ts = time.strftime("%Y%m%d-%H%M%S")
    out_dir = args.output / run_ts
    out_dir.mkdir(parents=True, exist_ok=True)
    t_all = time.monotonic()
    results: list[dict] = []
    any_failed = False

    print(
        f"==> BerryOS 4-Track Qualification ({SCHEMA}) profile={args.profile} "
        f"image={image.name} accel={args.accel}",
        flush=True,
    )
    for stage in plan:
        t0 = time.monotonic()
        print(f"\n--- [{stage['id']}] {stage['track']} ---", flush=True)
        proc = subprocess.run(stage["cmd"], cwd=ROOT, check=False)
        elapsed = round(time.monotonic() - t0, 2)
        ok = proc.returncode == 0
        if not ok:
            any_failed = True
        results.append(
            {
                "id": stage["id"],
                "track": stage["track"],
                "status": "PASS" if ok else "FAIL",
                "returncode": proc.returncode,
                "elapsed_s": elapsed,
                "cmd_short": Path(stage["cmd"][2]).name,
                "cmd": shlex.join(stage["cmd"]),
            }
        )
        if not ok and args.stop_on_fail:
            break

    summary = {
        "schema": SCHEMA,
        "timestamp": run_ts,
        "profile": args.profile,
        "image": str(image),
        "cli_image": str(cli_image),
        "x86_image": str(x86_image),
        "accel": args.accel,
        "verdict": "FAIL" if any_failed else "PASS",
        "passed": sum(1 for r in results if r["status"] == "PASS"),
        "failed": sum(1 for r in results if r["status"] == "FAIL"),
        "total_elapsed_s": round(time.monotonic() - t_all, 2),
        "stages": results,
    }
    md = format_summary_markdown(summary)
    (out_dir / "summary.json").write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    (out_dir / "SUMMARY.md").write_text(md, encoding="utf-8")
    print("\n" + md, flush=True)
    print(f"==> Qualification summary: {out_dir / 'SUMMARY.md'}", flush=True)
    return 1 if any_failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
