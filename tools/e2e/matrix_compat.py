#!/usr/bin/env python3
"""BerryOS Real Orthogonal Compatibility Matrix Runner (Phase 4, berry.e2e-compat.v1).

Executes real production images across orthogonal hardware, virtualization, display,
POSIX/CLI workload, and multi-arch/multi-form cells without Cartesian explosion:

  C1_tcg_1cpu_256m_vgpu_1080p     TCG, 1 vCPU, 256M, virtio-gpu, 1080x1920@60
  C2_tcg_2cpu_256m_vgpu_1080p     TCG, 2 vCPU, 256M, virtio-gpu, 1080x1920@60 (SMP + low RAM)
  C3_tcg_1cpu_512m_vgpu_landscape TCG, 1 vCPU, 512M, virtio-gpu, 1920x1080@60 (16:9 desktop)
  C4_tcg_1cpu_256m_vgpu_800x600   TCG, 1 vCPU, 256M, virtio-gpu, 800x600@60   (compact 4:3)
  C5_tcg_1cpu_256m_ramfb_1080p    TCG, 1 vCPU, 256M, ramfb-only, 1080x1920@60 (GPU fallback)
  C6_posix_cli_workload           Real shell/POSIX/filesystem compound script + host FAT verification
  C7_native_accel                 Hardware accel (HVF on macOS arm64 / KVM on Linux)
  C8_cli_headless_efi             Headless CLI EFI image (`out/berryos-cli.img`) interactive bsh check
  C9_x86_ovmf_efi                 x86_64 OVMF diagnostic EFI image (`out/berrydump-x86_64.img`)

Physical hardware targets without an automated rig (e.g., qcom-sdm660-r11s-phone)
are explicitly recorded as MANUAL_REQUIRED and never falsely marked PASS.

Examples:
    python3 -B tools/e2e/matrix_compat.py --self-test
    python3 -B tools/e2e/matrix_compat.py --dry-run
    python3 -B tools/e2e/matrix_compat.py --cells C1,C2,C4,C6,C8
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass
import json
import os
from pathlib import Path
import platform
import select
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
import traceback

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "tools"
SCHEMA = "berry.e2e-compat.v1"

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
from e2e.perf_metrics import parse_free_snapshot, parse_ps_snapshot
from e2e.sentinel import E2EError


@dataclass(frozen=True)
class MatrixCell:
    key: str
    dimension: str
    description: str
    accel: str = "tcg"
    smp: int = 1
    mem: str = "256M"
    gpu: str = "virtio-gpu"
    display: str = "1080x1920@60"
    kind: str = "desktop_core"  # desktop_core | posix_cli | cli_efi | x86_efi


CELLS: tuple[MatrixCell, ...] = (
    MatrixCell(
        "C1",
        "hardware",
        "TCG 1-core 256M virtio-gpu 1080x1920 portrait baseline",
        accel="tcg",
        smp=1,
        mem="256M",
        gpu="virtio-gpu",
        display="1080x1920@60",
        kind="desktop_core",
    ),
    MatrixCell(
        "C2",
        "hardware",
        "TCG 2-core 256M virtio-gpu 1080x1920 (SMP + low-RAM concurrency)",
        accel="tcg",
        smp=2,
        mem="256M",
        gpu="virtio-gpu",
        display="1080x1920@60",
        kind="desktop_core",
    ),
    MatrixCell(
        "C3",
        "display",
        "TCG 1-core 512M virtio-gpu 1920x1080 landscape widescreen",
        accel="tcg",
        smp=1,
        mem="512M",
        gpu="virtio-gpu",
        display="1920x1080@60",
        kind="desktop_core",
    ),
    MatrixCell(
        "C4",
        "display",
        "TCG 1-core 256M virtio-gpu 800x600 compact desktop",
        accel="tcg",
        smp=1,
        mem="256M",
        gpu="virtio-gpu",
        display="800x600@60",
        kind="desktop_core",
    ),
    MatrixCell(
        "C5",
        "hardware",
        "TCG 1-core 256M ramfb-only 1080x1920 (GPU fallback without virtio-gpu)",
        accel="tcg",
        smp=1,
        mem="256M",
        gpu="ramfb",
        display="1080x1920@60",
        kind="desktop_core",
    ),
    MatrixCell(
        "C6",
        "posix",
        "Real POSIX/shell/FAT compound CLI workload inside production TERMINAL",
        accel="tcg",
        smp=1,
        mem="256M",
        gpu="virtio-gpu",
        display="1080x1920@60",
        kind="posix_cli",
    ),
    MatrixCell(
        "C7",
        "virtualization",
        "Native hardware acceleration (HVF on macOS arm64 / KVM on Linux)",
        accel="auto",
        smp=2,
        mem="256M",
        gpu="virtio-gpu",
        display="1080x1920@60",
        kind="desktop_core",
    ),
    MatrixCell(
        "C8",
        "form-factor",
        "Headless CLI EFI image (`out/berryos-cli.img`) interactive bsh workload",
        accel="tcg",
        smp=1,
        mem="256M",
        gpu="ramfb",
        display="800x600@60",
        kind="cli_efi",
    ),
    MatrixCell(
        "C9",
        "architecture",
        "x86_64 OVMF diagnostic EFI image (`out/berrydump-x86_64.img`)",
        accel="tcg",
        smp=1,
        mem="256M",
        gpu="ramfb",
        display="800x600@60",
        kind="x86_efi",
    ),
)

CELL_MAP: dict[str, MatrixCell] = {c.key: c for c in CELLS}
DEFAULT_CELLS: tuple[str, ...] = ("C1", "C2", "C3", "C4", "C5", "C6", "C8", "C9")

MANUAL_HARDWARE_CHECKLIST: list[dict[str, str]] = [
    {
        "target": "qcom-sdm660-r11s-phone",
        "arch": "aarch64",
        "status": "MANUAL_REQUIRED",
        "reason": "Physical smartphone hardware; no automated USB relay/UART lab rig attached.",
    },
    {
        "target": "bare-metal-x86_64-uefi",
        "arch": "x86_64",
        "status": "MANUAL_REQUIRED",
        "reason": "Physical PC UEFI/XHCI/NVMe verification performed on release candidate hardware.",
    },
]


def _run_desktop_core(cell: MatrixCell, cfg: VMConfig, work_dir: Path) -> dict:
    """Compact real desktop user journey for a hardware/display matrix cell."""
    if cell.key == "C7":
        # Verify native accel actually exists on this host; otherwise SKIP honestly.
        resolved = cfg.resolved_accel()
        if resolved == "tcg":
            return {"skipped": True, "reason": "host lacks HVF/KVM native acceleration"}

    disk_fmt = cfg.resolved_disk_format()
    data_disk = work_dir / "compat-data.img"
    create_data_disk(data_disk, disk_fmt)
    with ProdVM(cfg, boot_dir=work_dir / f"boot-{cell.key}", data_disk=data_disk) as vm:
        boot_s = vm.wait_desktop()
        b_res = vm.open_app("BROWSER", tag=f"{cell.key}_browser")
        vm.tap_content_center()
        vm.sleep_checked(0.6, stage=f"{cell.key}-browser-hold")
        vm.return_home(tag=f"{cell.key}_browser_home")

        t_res = vm.open_app("TERMINAL", tag=f"{cell.key}_terminal")
        vm.sleep_checked(0.6, stage=f"{cell.key}-term-settle")
        vm.type_text(f"echo {cell.key} > COMPAT.TXT\n", gap=0.05)
        vm.sleep_checked(1.2, stage=f"{cell.key}-term-write")
        vm.return_home(tag=f"{cell.key}_term_home")

        vm.sentinel.assert_healthy(stage=f"{cell.key}-end")
        vm.sentinel.assert_vector_fonts(["BROWSER"], stage=f"{cell.key}-font")
        sent = vm.sentinel.report.to_dict()

    raw = read_data_file(data_disk, disk_fmt, "COMPAT.TXT")
    if raw is None or raw.decode("utf-8", "replace").strip() != cell.key:
        raise E2EError(
            f"{cell.key}: host FAT readback mismatch for /COMPAT.TXT (got {raw!r})",
            stage=f"{cell.key}-disk-verify",
        )

    return {
        "accel": cfg.resolved_accel(),
        "boot_s": round(boot_s, 2),
        "browser_open_s": b_res["open_latency_s"],
        "terminal_open_s": t_res["open_latency_s"],
        "frame_drops": sent["frame_drops"],
        "disk_verified": True,
    }


def _run_posix_cli(cell: MatrixCell, cfg: VMConfig, work_dir: Path) -> dict:
    """Execute a compound real POSIX/bsh/filesystem workload inside production TERMINAL."""
    disk_fmt = cfg.resolved_disk_format()
    data_disk = work_dir / "posix-data.img"
    create_data_disk(data_disk, disk_fmt)

    commands = [
        "mkdir POSIXDIR",
        "export BERRY_COMPAT=ok42",
        "echo line1 > POSIX.TXT",
        "echo line2 >> POSIX.TXT",
        "echo $BERRY_COMPAT >> POSIX.TXT",
        "echo tmp > DROP.TXT",
        "rm DROP.TXT",
        "cat POSIX.TXT > COPY.TXT",
        "uname > UNAME.TXT",
    ]

    with ProdVM(cfg, boot_dir=work_dir / "boot-C6-posix", data_disk=data_disk) as vm:
        boot_s = vm.wait_desktop()
        vm.open_app("TERMINAL", tag="c6_term_open")
        vm.sleep_checked(0.8, stage="c6-term-ready")
        for idx, cmd in enumerate(commands):
            vm.type_text(cmd + "\n", gap=0.06)
            vm.sleep_checked(1.0, stage=f"c6-cmd-{idx}")
        vm.capture("c6_term_after")
        vm.return_home(tag="c6_term_home")
        vm.sentinel.assert_healthy(stage="c6-end")
        sent = vm.sentinel.report.to_dict()

    # Verify ALL real POSIX side effects directly on the persistent FAT volume.
    posix_raw = read_data_file(data_disk, disk_fmt, "POSIX.TXT")
    if posix_raw is None:
        raise E2EError("C6: /POSIX.TXT missing on data disk", stage="c6-verify")
    posix_lines = [ln.strip() for ln in posix_raw.decode("utf-8", "replace").splitlines() if ln.strip()]
    expected_lines = ["line1", "line2", "ok42"]
    if posix_lines != expected_lines:
        raise E2EError(
            f"C6: /POSIX.TXT mismatch: got {posix_lines!r}, expected {expected_lines!r}",
            stage="c6-verify",
        )

    copy_raw = read_data_file(data_disk, disk_fmt, "COPY.TXT")
    if copy_raw is None or [ln.strip() for ln in copy_raw.decode("utf-8", "replace").splitlines() if ln.strip()] != expected_lines:
        raise E2EError(f"C6: cat POSIX.TXT > COPY.TXT mismatch: {copy_raw!r}", stage="c6-verify")

    dropped = read_data_file(data_disk, disk_fmt, "DROP.TXT")
    if dropped is not None:
        raise E2EError("C6: rm DROP.TXT failed — file still present on disk", stage="c6-verify")

    uname_raw = read_data_file(data_disk, disk_fmt, "UNAME.TXT")
    if uname_raw is None or b"BerryOS" not in uname_raw:
        raise E2EError(f"C6: /UNAME.TXT missing or unexpected: {uname_raw!r}", stage="c6-verify")

    return {
        "boot_s": round(boot_s, 2),
        "commands_run": len(commands),
        "posix_lines": posix_lines,
        "cat_copy_verified": True,
        "rm_verified": True,
        "uname": uname_raw.decode("utf-8", "replace").strip(),
        "frame_drops": sent["frame_drops"],
    }


def _run_cli_headless_efi(cli_image: Path, code: Path, qemu: str, work_dir: Path, timeout_s: float) -> dict:
    """Cold-boot the headless CLI EFI image (`out/berryos-cli.img`) and run real interactive bsh commands."""
    if not cli_image.is_file():
        return {"skipped": True, "reason": f"CLI image absent: {cli_image} (build with `just image-cli`)"}
    boot_dir = work_dir / "boot-C8-cli"
    boot_dir.mkdir(parents=True, exist_ok=True)
    vars_path = boot_dir / "vars.fd"
    subprocess.run([sys.executable, str(TOOLS / "mkvars.py"), str(vars_path)], cwd=ROOT, check=True)
    cmd = [
        qemu,
        "-machine",
        "virt",
        "-accel",
        "tcg",
        "-cpu",
        "cortex-a72",
        "-m",
        "256M",
        "-nographic",
        "-monitor",
        "none",
        "-no-reboot",
        "-drive",
        f"if=pflash,format=raw,readonly=on,file={code}",
        "-drive",
        f"if=pflash,format=raw,file={vars_path}",
        "-drive",
        f"if=none,id=os,format=raw,snapshot=on,file={cli_image}",
        "-device",
        "qemu-xhci",
        "-device",
        "usb-storage,drive=os",
        "-fw_cfg",
        "name=opt/berry/noktest,string=1",
    ]
    (boot_dir / "cmd.txt").write_text(shlex.join(cmd) + "\n", encoding="utf-8")
    log_path = boot_dir / "serial.log"
    t0 = time.monotonic()
    with log_path.open("wb") as log_fh:
        proc = subprocess.Popen(
            cmd,
            cwd=ROOT,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        assert proc.stdin is not None and proc.stdout is not None
        try:
            def wait_prompt(send_cmd: str | None, expect_sub: bytes | None) -> bytes:
                if send_cmd is not None:
                    proc.stdin.write(send_cmd.encode("ascii") + b"\r")
                    proc.stdin.flush()
                buf = bytearray()
                deadline = time.monotonic() + timeout_s
                while b"bsh> " not in buf:
                    if time.monotonic() > deadline:
                        raise E2EError(
                            f"C8 CLI timed out waiting for prompt after {send_cmd!r}",
                            stage="c8-timeout",
                            log_path=log_path,
                        )
                    rdy, _, _ = select.select([proc.stdout], [], [], 0.5)
                    if not rdy:
                        if proc.poll() is not None:
                            raise E2EError(f"C8 QEMU exited rc={proc.returncode}", stage="c8-exit", log_path=log_path)
                        continue
                    chunk = os.read(proc.stdout.fileno(), 8192)
                    if not chunk:
                        break
                    log_fh.write(chunk)
                    log_fh.flush()
                    buf.extend(chunk)
                    if b"KERNEL PANIC" in buf:
                        raise E2EError("C8 KERNEL PANIC in CLI image", stage="c8-panic", log_path=log_path)
                raw = bytes(buf)
                if expect_sub is not None and expect_sub not in raw:
                    raise E2EError(
                        f"C8 command {send_cmd!r} missing expected output {expect_sub!r}",
                        stage="c8-verify",
                        log_path=log_path,
                    )
                return raw

            wait_prompt(None, b"BerryOS boot")
            boot_s = time.monotonic() - t0
            wait_prompt("uname", b"BerryOS")
            wait_prompt("free", b"mem: total=")
            wait_prompt("ps", b"cpu=")
        finally:
            try:
                proc.stdin.close()
            except OSError:
                pass
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=8.0)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=3.0)
    return {
        "image": str(cli_image),
        "boot_s": round(boot_s, 2),
        "commands_verified": ["uname", "free", "ps"],
    }


def _default_ovmf_pair() -> tuple[Path, Path] | None:
    """Locate x86_64 OVMF CODE and VARS firmware files across macOS Homebrew and Linux."""
    pairs = [
        (Path("/opt/homebrew/share/qemu/edk2-x86_64-code.fd"), Path("/opt/homebrew/share/qemu/edk2-i386-vars.fd")),
        (Path("/home/linuxbrew/.linuxbrew/share/qemu/edk2-x86_64-code.fd"), Path("/home/linuxbrew/.linuxbrew/share/qemu/edk2-i386-vars.fd")),
        (Path("/usr/share/OVMF/OVMF_CODE_4M.fd"), Path("/usr/share/OVMF/OVMF_VARS_4M.fd")),
        (Path("/usr/share/OVMF/OVMF_CODE.fd"), Path("/usr/share/OVMF/OVMF_VARS.fd")),
    ]
    for code, vars_fd in pairs:
        if code.is_file() and vars_fd.is_file():
            return code, vars_fd
    return None


def _run_x86_ovmf(x86_image: Path, work_dir: Path) -> dict:
    """Run x86_64 OVMF diagnostic EFI smoke if image, OVMF, and qemu-system-x86_64 exist."""
    if not x86_image.is_file():
        return {"skipped": True, "reason": f"x86 image absent: {x86_image} (build with `just image-berrydump-x86`)"}
    if shutil.which("qemu-system-x86_64") is None:
        return {"skipped": True, "reason": "qemu-system-x86_64 not installed in PATH"}
    ovmf = _default_ovmf_pair()
    if ovmf is None:
        return {"skipped": True, "reason": "OVMF x86_64 firmware files not found on host"}
    ovmf_code, ovmf_vars = ovmf
    out_log = work_dir / "x86-ovmf.log"
    proc = subprocess.run(
        [
            sys.executable,
            "-B",
            str(TOOLS / "smoke-berrydump-x86.py"),
            str(x86_image),
            "--code",
            str(ovmf_code),
            "--vars",
            str(ovmf_vars),
            "--log",
            str(out_log),
            "--timeout",
            "90",
        ],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        raise E2EError(
            f"C9 x86 OVMF smoke failed rc={proc.returncode}: {(proc.stderr or proc.stdout).strip()[:300]}",
            stage="c9-x86",
            log_path=out_log if out_log.is_file() else None,
        )
    return {"image": str(x86_image), "x86_ovmf_ok": True}


def format_matrix_markdown(receipt: dict) -> str:
    lines = [
        f"# BerryOS Compatibility Matrix (`{receipt['schema']}`)",
        "",
        f"- **Desktop Image**: `{receipt['image']}`",
        f"- **Summary**: `{receipt['passed']} PASS`, `{receipt['skipped']} SKIP`, `{receipt['failed']} FAIL`",
        "",
        "## Automated Matrix Cells",
        "",
        "| Cell | Dimension | Profile | Status | Elapsed | Notes |",
        "| :--- | :--- | :--- | :--- | ---: | :--- |",
    ]
    for r in receipt["results"]:
        note = ""
        if r["status"] == "SKIP":
            note = str((r.get("detail") or {}).get("reason", ""))
        elif r["status"] == "FAIL":
            note = f"[{r.get('stage', '')}] {r.get('error', '')}"[:90]
        else:
            d = r.get("detail") or {}
            if "boot_s" in d:
                note = f"boot={d['boot_s']}s"
                if "browser_open_s" in d:
                    note += f", browser={d['browser_open_s']}s"
                if "commands_run" in d:
                    note += f", posix_cmds={d['commands_run']}"
            elif d.get("x86_ovmf_ok"):
                note = "OVMF q35 diagnostic ok"
        lines.append(
            f"| `{r['key']}` | {r['dimension']} | `{r['profile']}` | **{r['status']}** | {r['elapsed_s']}s | {note} |"
        )

    lines.extend(
        [
            "",
            "## Physical Hardware Boundary (Honest Manual Checklist)",
            "",
            "| Target | Arch | Status | Reason |",
            "| :--- | :--- | :--- | :--- |",
        ]
    )
    for hw in receipt["manual_hardware_checklist"]:
        lines.append(f"| `{hw['target']}` | {hw['arch']} | **{hw['status']}** | {hw['reason']} |")
    return "\n".join(lines) + "\n"


def resolve_cells(spec: str) -> list[MatrixCell]:
    out: list[MatrixCell] = []
    seen: set[str] = set()
    for tok in spec.split(","):
        key = tok.strip().upper()
        if not key:
            continue
        if key not in CELL_MAP:
            raise E2EError(f"unknown compat cell {key!r}; choose from {', '.join(CELL_MAP)}", stage="args")
        if key not in seen:
            seen.add(key)
            out.append(CELL_MAP[key])
    if not out:
        raise E2EError("--cells resolved to empty set", stage="args")
    return out


def run_self_test() -> int:
    """Zero-QEMU self-test verifying matrix cell definitions, profiles, and Markdown formatter."""
    for c in CELLS:
        assert c.display in DISPLAYS, f"cell {c.key} invalid display {c.display}"
        assert c.gpu in ("virtio-gpu", "ramfb"), f"cell {c.key} invalid gpu {c.gpu}"
        assert c.smp >= 1
    selected = resolve_cells("C1,C2,C5,C6,C8,C9")
    assert [c.key for c in selected] == ["C1", "C2", "C5", "C6", "C8", "C9"]

    sample_receipt = {
        "schema": SCHEMA,
        "image": "out/berryos.img",
        "passed": 1,
        "skipped": 1,
        "failed": 0,
        "results": [
            {
                "key": "C1",
                "dimension": "hardware",
                "profile": "tcg/1c/256M/virtio-gpu/1080x1920@60",
                "status": "PASS",
                "elapsed_s": 24.5,
                "detail": {"boot_s": 3.1, "browser_open_s": 2.8},
            },
            {
                "key": "C9",
                "dimension": "architecture",
                "profile": "x86_64/OVMF",
                "status": "SKIP",
                "elapsed_s": 0.01,
                "detail": {"skipped": True, "reason": "image absent"},
            },
        ],
        "manual_hardware_checklist": MANUAL_HARDWARE_CHECKLIST,
    }
    md = format_matrix_markdown(sample_receipt)
    assert "# BerryOS Compatibility Matrix" in md and "MANUAL_REQUIRED" in md and "| `C1` |" in md
    print(f"e2e-compat self-test: PASS ({len(CELLS)} cells validated + Markdown matrix)")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="BerryOS orthogonal compatibility matrix runner")
    ap.add_argument("--self-test", action="store_true", help="Run zero-QEMU self-test and exit")
    ap.add_argument("--dry-run", action="store_true", help="Print selected matrix cells and exit")
    ap.add_argument("--image", type=Path, default=None, help="Desktop production image path")
    ap.add_argument("--cli-image", type=Path, default=ROOT / "out/berryos-cli.img", help="Headless CLI EFI image path")
    ap.add_argument("--x86-image", type=Path, default=ROOT / "out/berrydump-x86_64.img", help="x86_64 OVMF diagnostic image path")
    ap.add_argument("--code", type=Path, default=None, help="EDK2 AArch64 firmware path")
    ap.add_argument("--qemu", default="qemu-system-aarch64", help="ARM64 QEMU executable")
    ap.add_argument("--disk-format", default="auto", choices=("auto", "fat16", "fat12"))
    ap.add_argument("--boot-timeout", type=float, default=180.0)
    ap.add_argument("--cells", default=",".join(DEFAULT_CELLS), help="Comma-separated cell keys (C1..C9)")
    ap.add_argument("--output", type=Path, default=ROOT / "out/logs/e2e-compat", help="Output directory")
    args = ap.parse_args(argv)

    if args.self_test:
        return run_self_test()

    try:
        cells = resolve_cells(args.cells)
        image = (args.image or default_image()).resolve()
        code = (args.code or default_edk2_code()).resolve()
    except E2EError as exc:
        print(f"compat matrix config error: {exc}", file=sys.stderr)
        return 2

    if args.dry_run:
        print(
            json.dumps(
                {
                    "schema": SCHEMA,
                    "image": str(image),
                    "cli_image": str(args.cli_image.resolve()),
                    "x86_image": str(args.x86_image.resolve()),
                    "cells": [
                        {
                            "key": c.key,
                            "dimension": c.dimension,
                            "kind": c.kind,
                            "profile": f"{c.accel}/{c.smp}c/{c.mem}/{c.gpu}/{c.display}",
                            "description": c.description,
                        }
                        for c in cells
                    ],
                    "manual_hardware_checklist": MANUAL_HARDWARE_CHECKLIST,
                },
                indent=2,
                ensure_ascii=False,
            )
        )
        return 0

    run_ts = time.strftime("%Y%m%d-%H%M%S")
    out_dir = args.output / run_ts
    out_dir.mkdir(parents=True, exist_ok=True)
    results: list[dict] = []
    any_failed = False

    print(f"==> BerryOS Compatibility Matrix ({SCHEMA}) cells={[c.key for c in cells]}", flush=True)
    for cell in cells:
        t0 = time.monotonic()
        profile = (
            "x86_64/OVMF"
            if cell.kind == "x86_efi"
            else ("aarch64/EFI/headless" if cell.kind == "cli_efi" else f"{cell.accel}/{cell.smp}c/{cell.mem}/{cell.gpu}/{cell.display}")
        )
        repro_cmd = (
            f"python3 -B tools/e2e/matrix_compat.py --image {shlex.quote(str(image))} --cells {cell.key}"
        )
        print(f"  [RUN ] {cell.key} ({profile}) ...", flush=True)
        with tempfile.TemporaryDirectory(prefix=f"berry-compat-{cell.key}.") as td:
            work_dir = Path(td)
            try:
                if cell.kind in ("desktop_core", "posix_cli"):
                    if not image.is_file():
                        detail = {"skipped": True, "reason": f"desktop image absent: {image}"}
                    else:
                        cfg = VMConfig(
                            image=image,
                            code=code,
                            qemu=args.qemu,
                            accel=cell.accel,
                            display=cell.display,
                            mem=cell.mem,
                            smp=cell.smp,
                            gpu=cell.gpu,
                            disk_format=args.disk_format,
                            boot_timeout=args.boot_timeout,
                        )
                        detail = (
                            _run_desktop_core(cell, cfg, work_dir)
                            if cell.kind == "desktop_core"
                            else _run_posix_cli(cell, cfg, work_dir)
                        )
                elif cell.kind == "cli_efi":
                    detail = _run_cli_headless_efi(
                        args.cli_image.resolve(), code, args.qemu, work_dir, args.boot_timeout
                    )
                elif cell.kind == "x86_efi":
                    detail = _run_x86_ovmf(args.x86_image.resolve(), work_dir)
                else:
                    raise E2EError(f"unsupported cell kind: {cell.kind}", stage="config")

                elapsed = round(time.monotonic() - t0, 2)
                status = "SKIP" if isinstance(detail, dict) and detail.get("skipped") else "PASS"
                entry = {
                    "key": cell.key,
                    "dimension": cell.dimension,
                    "profile": profile,
                    "description": cell.description,
                    "status": status,
                    "elapsed_s": elapsed,
                    "detail": detail,
                }
                results.append(entry)
                extra = f" ({detail['reason']})" if status == "SKIP" else ""
                print(f"  [{status}] {cell.key} ({elapsed:.1f}s){extra}", flush=True)
            except Exception as exc:
                any_failed = True
                elapsed = round(time.monotonic() - t0, 2)
                stage = getattr(exc, "stage", "exception")
                entry = {
                    "key": cell.key,
                    "dimension": cell.dimension,
                    "profile": profile,
                    "description": cell.description,
                    "status": "FAIL",
                    "elapsed_s": elapsed,
                    "stage": stage,
                    "error": str(exc),
                    "traceback": traceback.format_exc(),
                }
                bundle = save_evidence_bundle(
                    dest_dir=out_dir / "evidence",
                    journey_name=cell.key,
                    status="fail",
                    work_dir=work_dir,
                    report=entry,
                    repro_cmd=repro_cmd,
                )
                entry["evidence_dir"] = str(bundle)
                results.append(entry)
                print(f"  [FAIL] {cell.key} ({elapsed:.1f}s) [{stage}]: {exc}", flush=True)
                print(f"         evidence -> {bundle}", flush=True)

    receipt = {
        "schema": SCHEMA,
        "timestamp": run_ts,
        "image": str(image),
        "passed": sum(1 for r in results if r["status"] == "PASS"),
        "skipped": sum(1 for r in results if r["status"] == "SKIP"),
        "failed": sum(1 for r in results if r["status"] == "FAIL"),
        "results": results,
        "manual_hardware_checklist": MANUAL_HARDWARE_CHECKLIST,
    }
    md = format_matrix_markdown(receipt)
    (out_dir / "receipt.json").write_text(json.dumps(receipt, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    (out_dir / "matrix.md").write_text(md, encoding="utf-8")
    print("\n" + md, flush=True)
    print(f"==> Compat receipt: {out_dir / 'receipt.json'}", flush=True)
    return 1 if any_failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
