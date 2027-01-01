"""Structured evidence bundle archiving for failed or archived E2E runs."""
from __future__ import annotations

import json
from pathlib import Path
import shutil
import time

from .qmp import ppm_to_png


def save_evidence_bundle(
    *,
    dest_dir: Path,
    journey_name: str,
    status: str,
    work_dir: Path,
    report: dict,
    repro_cmd: str,
) -> Path:
    """Copy logs, convert screenshots to PNG, and write report.json + repro.sh."""
    dest_dir.mkdir(parents=True, exist_ok=True)
    bundle = dest_dir / f"{journey_name}-{status}"
    if bundle.exists():
        shutil.rmtree(bundle)
    bundle.mkdir(parents=True, exist_ok=True)

    # Copy text logs and command files from all boot subdirectories.
    if work_dir.exists():
        for src in sorted(work_dir.rglob("*")):
            if not src.is_file():
                continue
            rel = src.relative_to(work_dir)
            if src.suffix == ".ppm":
                out_png = bundle / rel.with_suffix(".png")
                out_png.parent.mkdir(parents=True, exist_ok=True)
                ppm_to_png(src, out_png)
            elif src.name in ("serial.log", "qemu.log", "cmd.txt", "semtree.json"):
                dst = bundle / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(src, dst)

    (bundle / "report.json").write_text(
        json.dumps(report, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
    )
    repro = bundle / "repro.sh"
    repro.write_text(
        "#!/usr/bin/env bash\n"
        f"# Recorded at {time.strftime('%Y-%m-%d %H:%M:%S %Z')}\n"
        "set -euo pipefail\n"
        f"{repro_cmd}\n",
        encoding="utf-8",
    )
    repro.chmod(0o755)
    return bundle
