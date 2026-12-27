#!/usr/bin/env python3
"""Check the actual virtio-gpu scanout, op=10, WM feature replies and panel cap.

After the ARM64 build and host mkimage, boot a disposable server-with-desktop
archive using the tier-consume EFI/pflash topology. Only gfxdemo is a fixture.
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import tempfile

TOOLS = Path(__file__).resolve().parent
TIER = runpy.run_path(str(TOOLS / "smoke-tier-consume.py"))
FORM = TIER["FORM"]
require = TIER["require"]
VARIANT = "server-with-desktop"
REFUSAL = "eco: gfxdemo request=3D status=ST_UNSUPPORTED code=6"
ACCEPT = "eco: gfxdemo request=2D status=ST_OK code=0"
PANEL = "eco: gfxdemo PANELARB vote=120 cap=60 hz=60 period_ns=16666667"


def scanout_trace(text: str) -> dict[str, int]:
    """Require actual QEMU command events, not just the guest's own labels."""
    events = re.findall(r"\bvirtio_gpu_cmd_(\w+)\b", text)
    counts = {key: events.count(key) for key in (
        "res_create_2d", "set_scanout", "res_xfer_toh_2d", "res_flush")}
    require(all(counts.values()), f"missing QEMU 2D scanout events: {counts}")
    require(not any(re.search(r"3d|ctx_|capset|blob", event) for event in events),
            "unexpected QEMU context, capset, blob or 3D command")
    return counts


def evidence(text: str) -> dict:
    FORM["verify_boot"](text.encode(), VARIANT)
    policy = TIER["parse_evidence"](text, expect_gui=True, expected=TIER["EFI_EXPECTED"])
    _, _, gpu, effects, refresh, fps, _, _ = policy["eco_rows"][0]
    require(text.count("FB ok vgpu slot=") == 1 and "VGPU2 rect k=" in text,
            "missing real virtio-gpu takeover or 2D transfer")
    rows = re.findall(r"eco: gfx[^\n]*", text)
    receipt = re.search(r"eco: gfx TierReceipt gen=(\d+) ", text)
    require(receipt is not None, "missing fixture TierReceipt")
    gen = int(receipt[1])
    axes = f"gen={gen} gpu_kind=2D G={gpu} E={effects}"
    plan = f"{axes} anim_ms={policy['effects_duration_ms']}"
    expected = [
        f"eco: gfx backend=virtio-gpu consumer=guifbd {plan}",
        f"eco: gfx consumer=gui-wmd {plan}",
        f"eco: gfx TierReceipt {axes} refresh={refresh} fps={fps}",
        REFUSAL, ACCEPT, REFUSAL, PANEL,
    ]
    require(rows == expected, f"backend, op=10, feature or panel mismatch: {rows}")
    require(text.index("FB ok vgpu slot=") < text.index(rows[0]) and
            text.rindex(REFUSAL) < text.find("GFXF ok n=") < text.index(PANEL) < text.find("GFX ok"),
            "expected takeover, refusal, real 2D present and capped panel in this boot")
    require(not re.search(r"\b(?:3D|Vulkan|VirGL|Venus)\b|gpu_kind=(?!2D\b)",
                          text.replace(REFUSAL, ""), re.I), "unexpected acceleration claim/probe")
    require(not any(word in text for word in ("vgpu 提交通道停刷", "gfxdemo:", "gfx: wm destroy")),
            "scanout or fixture failure")
    for rate in re.findall(r"PANELARB (?:sw|keep) hz=(\d+)", text):
        require(int(rate) <= min(refresh, fps), f"panel switched over cap: {rate}")
    return {"gen": gen, "gpu_kind": "2D", "gpu_tier": gpu, "effects_tier": effects,
            "feature_replies": rows[3:6], "panel": rows[6], "real_gpu": "NOT_PROVEN"}


def self_test() -> None:
    tier = "eco: tier policy applied cpu=0 mem=0 gpu=1 effects=2 refresh=60 fps=60 freeze=0 deep_idle=0"
    sample = "\n".join((
        *FORM["GUI_MARKERS"], "WMSUB ok", tier, tier, tier, "FB ok vgpu slot=7 pmode=800x600",
        "eco: gfx backend=virtio-gpu consumer=guifbd gen=17 gpu_kind=2D G=1 E=2 anim_ms=150",
        "eco: gfx consumer=gui-wmd gen=17 gpu_kind=2D G=1 E=2 anim_ms=150",
        "eco: gfx TierReceipt gen=17 gpu_kind=2D G=1 E=2 refresh=60 fps=60",
        REFUSAL, ACCEPT, REFUSAL, "VGPU2 rect k=2", "GFXF ok n=1", PANEL, "GFX ok", "",
    ))
    evidence(sample)
    mutations = (
        ("backend=virtio-gpu", "backend=ramfb"), ("FB ok vgpu", "FB absent"),
        ("VGPU2 rect", ""), ("gpu_kind=2D", "gpu_kind=3D"), ("G=1", "G=3"),
        ("E=2", "E=3"), ("anim_ms=150", "anim_ms=380"), ("gpu=1", "gpu=2"),
        ("TierReceipt gen=17", "TierReceipt gen=18"), ("gui-wmd gen=17", "gui-wmd gen=9"),
        (REFUSAL, ""), (REFUSAL, ACCEPT), ("code=6", "code=1"), (ACCEPT, REFUSAL),
        ("GFXF ok", ""), ("hz=60", "hz=120"), ("16666667", "8333333"),
    )
    bad_logs = [sample.replace(before, after, 1) for before, after in mutations]
    bad_logs.extend(sample + extra for extra in (
        "PANELARB sw hz=120 src=boost", "gfx: Vulkan enabled", "gpu: software 3D fallback",
        "KERNEL PANIC", REFUSAL,
    ))
    for index, bad in enumerate(bad_logs):
        try:
            evidence(bad)
        except (AssertionError, FORM["ProjectionError"]):
            continue
        raise AssertionError(f"accepted bad evidence #{index}")
    trace = "\n".join(f"virtio_gpu_cmd_{key}" for key in (
        "res_create_2d", "set_scanout", "res_xfer_toh_2d", "res_flush"))
    scanout_trace(trace)
    for bad in ("", trace + "\nvirtio_gpu_cmd_ctx_create", trace.replace("_2d", "_3d")):
        try:
            scanout_trace(bad)
        except AssertionError:
            continue
        raise AssertionError("accepted bad QEMU trace")
    print(f"PASS gfx-honesty host: serial + trace, {len(bad_logs) + 3} mutations")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--kernel", type=Path)
    parser.add_argument("--qemu", default=os.environ.get("QEMU", "qemu-system-aarch64"))
    parser.add_argument("--code", type=Path, default=Path(os.environ.get(
        "AAVMF_CODE", "/opt/homebrew/share/qemu/edk2-aarch64-code.fd")))
    parser.add_argument("--timeout", type=float, default=240.0)
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if args.output is None or not 0 < args.timeout < float("inf"):
        parser.error("require --output and a finite positive timeout")
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=True)
    report = args.output / "gfx-honesty.json"
    report.unlink(missing_ok=True)
    args.kernel = args.kernel or (Path(os.environ.get("CARGO_TARGET_DIR", TOOLS.parent / "cargo-target"))
                                  / "aarch64-unknown-none/debug/berry-kernel")
    log = args.output / "desktop-serial.log"
    trace = args.output / "virtio-gpu.trace"
    trace.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(dir=args.output) as tmp:
        work = Path(tmp)
        desktop = FORM["_emit_variant"](VARIANT, work)[1]
        fixture = TIER["build_gfxdemo"](work, "gfx-honesty")
        archive = work / "gfx-honesty.cpio"
        archive.write_bytes(TIER["replace_archive_entry"](
            desktop.read_bytes(), b"bin/gfxdemo", fixture, upsert=True))
        text = TIER["boot"](args, archive, log, desktop=True, markers=("LAUNCH ok", "WMSUB ok"),
                            qemu_args=("-trace", f"enable=virtio_gpu_cmd_*,file={trace}"))
        result = {"schema": "berry.gfx-honesty.v1", **evidence(text),
                  "qemu_commands": scanout_trace(trace.read_text(encoding="utf-8")),
                  "trace_sha256": FORM["sha256_path"](trace),
                  "kernel_sha256": FORM["sha256_path"](args.kernel),
                  "rootfs_sha256": FORM["sha256_path"](archive),
                  "log_sha256": FORM["sha256_path"](log)}
    report.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(f"PASS gfx-honesty EFI/pflash: {result}")


if __name__ == "__main__":
    try:
        main()
    except (AssertionError, OSError, ValueError, subprocess.CalledProcessError, FORM["ProjectionError"]) as exc:
        raise SystemExit(f"smoke-gfx-honesty: FAIL: {exc}") from exc
