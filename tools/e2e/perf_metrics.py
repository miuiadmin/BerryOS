"""Macro performance telemetry parsers, statistical helpers, and rolling regression gate.

Parses real guest signals already emitted by BerryOS:
- `bootface: ev=... fed=... drop=... rej=... t0=... fin=... reveal=...`
- `guifbd: F sid=... cls=WinApp|SysFace ...`
- `eco: pressure p<N>`
- `bsh` `free` output: `mem: total=<N>K reserved=<N>K alloc=<N>K free=<N>K committed=<N>K`
- `bsh` `ps` output:   `<comm> <State> cpu=<N>ms sw=<N> wk=<N> hcpu=<N>`
"""
from __future__ import annotations

import json
import math
from pathlib import Path
import re
import statistics

RE_BOOTFACE = re.compile(
    r"bootface:\s+ev=(\d+)\s+fed=(\d+)\s+drop=(\d+)\s+rej=(\d+)\s+t0=(\d+)\s+fin=(\d+)\s+reveal=(\d+)"
)
RE_GUIFBD_FRAME = re.compile(r"guifbd:\s+F\s+sid=\S+\s+cls=(WinApp|SysFace)\b")
RE_PRESSURE = re.compile(r"eco:\s+pressure\s+p(\d+)")
RE_MEMSTAT = re.compile(
    r"mem:\s+total=(\d+)K\s+reserved=(\d+)K\s+alloc=(\d+)K\s+free=(\d+)K\s+committed=(\d+)K"
)
RE_PS_ROW = re.compile(
    r"^(\S+)\s+(Ready|Running|Blocked|Exited|Unknown)\s+cpu=(\d+)ms\s+sw=(\d+)\s+wk=(\d+)\s+hcpu=(\d+)$"
)


def parse_serial_perf(serial_text: str) -> dict:
    """Extract guest-side boot timeline and compositor counters from serial log."""
    bootface = None
    m = RE_BOOTFACE.search(serial_text)
    if m:
        bootface = {
            "ev": int(m.group(1)),
            "fed": int(m.group(2)),
            "drop": int(m.group(3)),
            "rej": int(m.group(4)),
            "t0_ms": int(m.group(5)),
            "fin_ms": int(m.group(6)),
            "reveal_ms": int(m.group(7)),
        }
    frames_winapp = 0
    frames_sysface = 0
    for kind in RE_GUIFBD_FRAME.findall(serial_text):
        if kind == "WinApp":
            frames_winapp += 1
        elif kind == "SysFace":
            frames_sysface += 1
    pressure_levels = [int(p) for p in RE_PRESSURE.findall(serial_text)]
    return {
        "bootface": bootface,
        "frames_winapp": frames_winapp,
        "frames_sysface": frames_sysface,
        "pressure_events": len(pressure_levels),
        "pressure_max": max(pressure_levels) if pressure_levels else 0,
    }


def parse_free_snapshot(text: str) -> dict | None:
    """Parse `bsh` `free` command output into KiB integers."""
    m = RE_MEMSTAT.search(text)
    if not m:
        return None
    return {
        "total_k": int(m.group(1)),
        "reserved_k": int(m.group(2)),
        "alloc_k": int(m.group(3)),
        "free_k": int(m.group(4)),
        "committed_k": int(m.group(5)),
    }


def parse_ps_snapshot(text: str) -> dict:
    """Parse `bsh` `ps` command output into task count and per-task rows."""
    rows: list[dict] = []
    for raw in text.splitlines():
        line = raw.strip()
        m = RE_PS_ROW.match(line)
        if m:
            rows.append(
                {
                    "comm": m.group(1),
                    "state": m.group(2),
                    "cpu_ms": int(m.group(3)),
                    "sw": int(m.group(4)),
                    "wk": int(m.group(5)),
                    "hcpu": int(m.group(6)),
                }
            )
    return {
        "task_count": len(rows),
        "exited_count": sum(1 for r in rows if r["state"] == "Exited"),
        "rows": rows,
    }


def percentile(values: list[float], p: float) -> float:
    """Linear-interpolated percentile (p in 0..100)."""
    if not values:
        return 0.0
    xs = sorted(values)
    if len(xs) == 1:
        return float(xs[0])
    k = (len(xs) - 1) * (p / 100.0)
    lo = math.floor(k)
    hi = math.ceil(k)
    if lo == hi:
        return float(xs[lo])
    return float(xs[lo] + (xs[hi] - xs[lo]) * (k - lo))


def linear_slope(points: list[tuple[float, float]]) -> float:
    """Ordinary least-squares slope dy/dx for leak trend estimation."""
    if len(points) < 2:
        return 0.0
    mean_x = sum(x for x, _ in points) / len(points)
    mean_y = sum(y for _, y in points) / len(points)
    denom = sum((x - mean_x) ** 2 for x, _ in points)
    if denom == 0.0:
        return 0.0
    numer = sum((x - mean_x) * (y - mean_y) for x, y in points)
    return numer / denom


def load_history(history_path: Path, window: int = 10) -> list[dict]:
    """Load the most recent `window` historical perf records from a JSONL file."""
    if not history_path.is_file():
        return []
    rows: list[dict] = []
    for line in history_path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            rows.append(json.loads(line))
        except json.JSONDecodeError:
            continue
    return rows[-window:]


def append_history(history_path: Path, record: dict) -> None:
    history_path.parent.mkdir(parents=True, exist_ok=True)
    with history_path.open("a", encoding="utf-8") as f:
        f.write(json.dumps(record, ensure_ascii=False) + "\n")


def evaluate_regressions(
    current_kpis: dict[str, float],
    history_rows: list[dict],
    *,
    warn_pct: float = 15.0,
    fail_pct: float = 30.0,
) -> list[dict]:
    """Compare lower-is-better timing KPIs against the rolling median of recent runs."""
    comparisons: list[dict] = []
    for key, cur in sorted(current_kpis.items()):
        hist_vals = [
            float(r["kpis"][key])
            for r in history_rows
            if isinstance(r.get("kpis"), dict) and key in r["kpis"] and r["kpis"][key] is not None
        ]
        if not hist_vals:
            comparisons.append(
                {
                    "metric": key,
                    "current": round(cur, 4),
                    "baseline_median": None,
                    "delta_pct": None,
                    "status": "BASELINE_NEW",
                }
            )
            continue
        med = statistics.median(hist_vals)
        if med <= 0.0:
            delta_pct = 0.0 if cur <= 0.0 else 100.0
        else:
            delta_pct = ((cur - med) / med) * 100.0
        if delta_pct > fail_pct:
            status = "FAIL"
        elif delta_pct > warn_pct:
            status = "WARN"
        else:
            status = "OK"
        comparisons.append(
            {
                "metric": key,
                "current": round(cur, 4),
                "baseline_median": round(med, 4),
                "delta_pct": round(delta_pct, 2),
                "status": status,
                "history_n": len(hist_vals),
            }
        )
    return comparisons


def format_markdown_report(receipt: dict) -> str:
    """Render a concise human-readable Markdown summary table for CI/terminal review."""
    lines = [
        f"# BerryOS Macro Performance Report (`{receipt['schema']}`)",
        "",
        f"- **Image**: `{receipt['image']}`",
        f"- **Profile**: `accel={receipt['accel']}`, `display={receipt['display']}`, `mem={receipt['mem']}`, `smp={receipt['smp']}`",
        f"- **Churn rounds**: `{receipt['churn_rounds']}`",
        f"- **Verdict**: **{receipt['verdict']}**",
        "",
        "## Timing KPIs vs Rolling Baseline",
        "",
        "| Metric | Current | Baseline Median | Delta % | Status |",
        "| :--- | ---: | ---: | ---: | :--- |",
    ]
    for row in receipt.get("comparisons", []):
        med = "-" if row["baseline_median"] is None else f"{row['baseline_median']}"
        dp = "-" if row["delta_pct"] is None else f"{row['delta_pct']:+.2f}%"
        lines.append(f"| `{row['metric']}` | {row['current']} | {med} | {dp} | {row['status']} |")

    det = receipt.get("deterministic_gates", {})
    lines.extend(
        [
            "",
            "## Deterministic Health & Leak Gates",
            "",
            "| Gate | Measured | Limit | Status |",
            "| :--- | ---: | ---: | :--- |",
        ]
    )
    for gname, g in det.items():
        lines.append(f"| `{gname}` | {g['measured']} | {g['limit']} | {g['status']} |")
    return "\n".join(lines) + "\n"
