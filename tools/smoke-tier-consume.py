#!/usr/bin/env python3
"""TierReceipt consumer contract plus reproducible headless/desktop serial legs.

After ``just build build-boot build-user-server-headless`` and the host mkimage
build, ``--output out/logs/tier-consume`` emits both server variants and boots
them with the same EFI/pflash topology as smoke-form-projection. Alternatively
replay both logs with --headless-serial and --desktop-serial. --diagnostics adds
isolated test images for the S0 park path, a real op=8 -> op=10 round trip, and
a disposable ``gfxdemo`` PANELARB workload that stays in the normal
SUBMIT/CALLBACK/RELEASE path for at least 60 seconds. The workload trace is
checked for a receipt cap of 60 Hz and no completion cadence above that cap.
Neither image supplies evidence for the two unmodified server variants.
Use --pressure-only for a single isolated producer boot without the soak.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import runpy
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

from cpio_filter import add_entries, parse_entries_typed  # noqa: E402
from mkcpio import build_archive_with_modes  # noqa: E402
from mkvars import write_store  # noqa: E402

FORM = runpy.run_path(str(TOOLS / "smoke-form-projection.py"))
GATE = "eco: gui preload skipped (no screen)"
ECO_PREFIX = "eco: tier policy applied "
# One cortex-a72, 128 MiB, 800x600@60 GOP / software raster, nominal pressure.
EFI_EXPECTED = (0, 0, 1, 2, 60, 60, 0, 0)
EFFECT_DURATION_MS = {0: 0, 1: 0, 2: 150, 3: 380, 4: 380}
ECO_RE = re.compile(
    ECO_PREFIX + r"cpu=(\d+) mem=(\d+) gpu=(\d+) effects=(\d+) "
    r"refresh=(\d+) fps=(\d+) freeze=(\d+) deep_idle=(\d+)\b"
)
SERVICE_MARKERS = ("gui-wmd: up", "FBSERVE ok", "gui-inputd: up")
PRESSURE_RE = re.compile(r"^TIERPRESS op=8 gen=(\d+) thermal=(\d+) effects=(\d+) projected=(\d+)$", re.M)
PANELARB_FRAME_RE = re.compile(
    r"PANELARB workload frame=(\d+) target=(\d+) done=(\d+)\b"
)
PANELARB_COMPLETE_RE = re.compile(
    r"PANELARB workload complete frames=(\d+) elapsed_ns=(\d+)\b"
)


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def parse_panelarb_workload(text: str, *, cap_hz: int) -> dict[str, int]:
    """Validate the long-running gfxdemo cadence evidence.

    Completion timestamps are guest monotonic values.  A 10% tolerance absorbs
    the QEMU wake-up tail while still rejecting a source cadence above the
    receipt's projected cap.
    """
    rows = [tuple(map(int, match.groups())) for match in PANELARB_FRAME_RE.finditer(text)]
    done = [row[2] for row in rows]
    require(cap_hz > 0, "PANELARB workload needs a positive receipt cap")
    require(rows, "missing PANELARB workload frame rows")
    require([row[0] for row in rows] == list(range(len(rows))), "PANELARB frame sequence has gaps")
    # The present contract assigns a frame to the greatest panel grid point
    # not later than its target, so `done` may legitimately precede `target` by
    # one grid period.  Cadence is judged from successive completion stamps.
    require(all(target > 0 and finish > 0 for _, target, finish in rows),
            "PANELARB workload has invalid target/completion timestamps")
    intervals = [b - a for a, b in zip(done, done[1:])]
    floor = (1_000_000_000 // cap_hz) * 9 // 10
    require(all(interval >= floor for interval in intervals),
            f"PANELARB cadence exceeded cap={cap_hz}Hz: min={min(intervals or [0])}ns floor={floor}ns")
    complete = PANELARB_COMPLETE_RE.findall(text)
    require(len(complete) == 1, "missing/duplicate PANELARB workload completion")
    frame_count, elapsed_ns = map(int, complete[0])
    require(frame_count == len(rows), f"PANELARB completion count {frame_count} != {len(rows)}")
    require(elapsed_ns >= 60 * 1_000_000_000,
            f"PANELARB workload ran only {elapsed_ns}ns")
    return {
        "cap_hz": cap_hz,
        "frames": frame_count,
        "elapsed_ns": elapsed_ns,
        "min_interval_ns": min(intervals or [0]),
    }


def replace_archive_entry(blob: bytes, name: bytes, replacement: Path, upsert: bool = False) -> bytes:
    """Replace one existing cpio entry while preserving its mode and order.

    ``upsert`` (soak leg only) inserts the disposable workload after the last
    ``bin/`` entry when the desktop variant ships without ``bin/gfxdemo``; the
    entry keeps the executable mode the full GUI product uses.
    """
    items = parse_entries_typed(blob)
    found = False
    out: list[tuple[bytes, bytes, int]] = []
    payload = replacement.read_bytes()
    for entry_name, data, mode in items:
        if entry_name == name:
            out.append((entry_name, payload, mode))
            found = True
        else:
            out.append((entry_name, data, mode))
    if not found and upsert and name.startswith(b"bin/"):
        last_bin = max((i for i, (n, _, _) in enumerate(out) if n.startswith(b"bin/")), default=-1)
        out.insert(last_bin + 1, (name, payload, 0o755))
        found = True
    require(found, f"missing cpio entry {name!r}")
    return build_archive_with_modes(out)


def build_gfxdemo(work: Path, feature: str) -> Path:
    """Build a disposable gfxdemo client without changing the shipped ELF."""
    target = "aarch64-unknown-linux-musl"
    flags = [
        "-C", f"linker={ROOT / 'tools' / 'berry-ld'}",
        "-C", "linker-flavor=ld.lld",
        "-C", "link-arg=-zmax-page-size=4096",
    ]
    env = dict(
        os.environ,
        CARGO_TARGET_DIR=str(work / "cargo-target"),
        CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags),
    )
    subprocess.run(
        [
            "cargo", "build", "--locked", "--release", "--target", target,
            "--features", feature,
            "--manifest-path", str(ROOT / "user/bins/gfxdemo/Cargo.toml"),
        ],
        cwd=ROOT,
        env=env,
        check=True,
    )
    binary = work / "cargo-target" / target / "release" / "gfxdemo"
    require(binary.is_file(), f"missing {feature} workload binary: {binary}")
    return binary


def effects_from_receipt(*, screen: int, gpu: int, effects: int) -> dict[str, int]:
    """Mirror receipt-only mapping, including backend/display caps."""
    gpu_cap = {1: 2, 2: 2, 3: 3, 4: 4}.get(gpu, 0)
    screen_cap = 0 if screen == 0 else 2 if screen == 1 else 4 if screen in (2, 3, 4) else 0
    requested = effects if effects in range(5) else 0
    tier = 0 if not (1 <= screen <= 4 and 1 <= gpu <= 4) else min(requested, gpu_cap, screen_cap)
    return {"effects": tier, "duration_ms": EFFECT_DURATION_MS[tier]}


def host_self_test() -> int:
    failures: list[str] = []

    def check(label: str, condition: bool) -> None:
        if not condition:
            failures.append(label)

    parse_gen = runpy.run_path(str(TOOLS / 'smoke-tier-loop.py'))['parse_base_generation']
    loop = b'TIERLOOP base gen=16 drop ok recover ok stable ok mm ok\n'
    for gen in (0, 7, 16, 123, 0xffffffff):
        check('kernel generation decoded as decimal', parse_gen(loop.replace(b'16', str(gen).encode())) == gen)
    check('CRLF is a line ending', parse_gen(loop.replace(b'\n', b'\r\n')) == 16)
    for bad in (loop[:-1], b'fake ' + loop, loop + loop, loop + b'TIERLOOP base gen=',
                loop.replace(b'16', b'1\r6'), loop.replace(b'\n', b'\r\r\n'),
                loop.replace(b'16', b'01'), loop.replace(b'16', b'4294967296')):
        try:
            parse_gen(bad)
        except ValueError:
            continue
        failures.append('accepted invalid tier-loop marker')

    no_screen = effects_from_receipt(screen=0, gpu=4, effects=4)
    base = effects_from_receipt(screen=4, gpu=4, effects=4)
    down = effects_from_receipt(screen=4, gpu=4, effects=2)
    off = effects_from_receipt(screen=4, gpu=4, effects=0)
    soft = effects_from_receipt(screen=4, gpu=1, effects=4)
    malformed = effects_from_receipt(screen=5, gpu=1, effects=4)
    check("no-screen forces E0", no_screen == {"effects": 0, "duration_ms": 0})
    check("E4 duration", base["duration_ms"] == 380)
    check("pressure downshift", down["effects"] <= base["effects"] and down["duration_ms"] == 150)
    check("pressure zero", off["effects"] <= down["effects"] and off["duration_ms"] == 0)
    check("soft GPU caps E4", soft == {"effects": 2, "duration_ms": 150})
    check("malformed screen fails closed", malformed == {"effects": 0, "duration_ms": 0})

    policy = (ROOT / "user/berry-policy/src/lib.rs").read_text(encoding="utf-8")
    check("projection has no raw caps reader", "berry_caps_read" not in policy)
    check("projection reads TierReceipt", "berry_tier_receipt" in policy and "TierReceipt" in policy)
    check("projection copies refresh/freeze", all(x in policy for x in (
        "max_refresh_hz", "target_fps_cap", "freeze_bg_strict", "sched_deep_idle")))
    check("malformed tiers fail closed", "screen_tier >= 1" in policy and "gpu_tier >= 1" in policy)
    for rel in (
        "user/bins/gui-wmd/src/main.rs",
        "user/bins/guifbd/src/guest.rs",
        "drivers/bins/gui-inputd/src/main.rs",
    ):
        source = (ROOT / rel).read_text(encoding="utf-8")
        check(f"{rel} reads projection", "read_tier_projection" in source)
        check(f"{rel} emits extended eco line", "eco: tier policy applied" in source and "freeze_bg_strict" in source)
        gate = "if !tier.gui_enabled()" if "gui-inputd" in rel else "let Some((gfx, tier)) = tier.for_gfx() else"
        check(f"{rel} parks on S0", gate in source and "no-screen tier; park" in source
              and "if !self.gui_enabled()" in policy)
        check(f"{rel} has no raw caps reader", "berry_caps_read" not in source)
    guifbd = (ROOT / "user/bins/guifbd/src/guest.rs").read_text(encoding="utf-8")
    wmd = (ROOT / "user/bins/gui-wmd/src/main.rs").read_text(encoding="utf-8")
    check("guifbd consumes refresh cap", "clamp_refresh_hz" in guifbd)
    table = (ROOT / "user/bins/gui-wmd/src/table.rs").read_text(encoding="utf-8")
    check("new and queued submissions share the tier gate",
          wmd.count("present_gate(table, tier,") == 2 and "table.submit_frozen(" in wmd
          and "self.surface_is_background(" in table and "current.freeze_bg_strict" in table
          and "current.accept_newer_for_gfx(" in table and "self.tier.accept_newer_for_gfx(" in guifbd)
    svcmgr = (ROOT / "user/bins/svcmgr/src/main.rs").read_text(encoding="utf-8")
    check("svcmgr has preload gate", GATE in svcmgr)

    row = ECO_PREFIX + "cpu=0 mem=0 gpu=1 effects=2 refresh=60 fps=60 freeze=0 deep_idle=0\n"
    desktop = "\n".join(SERVICE_MARKERS) + "\n" + row * 3
    parse_evidence(desktop, expect_gui=True, expected=EFI_EXPECTED)
    parse_evidence(GATE, expect_gui=False, expected=None)
    for data, gui in ((desktop + row, True), (desktop + ECO_PREFIX, True),
                      (desktop.replace(row, "", 1), True), (desktop.replace("fps=60", "fps=61"), True),
                      (desktop + GATE, True), (GATE + "\nLAUNCH ok", False), (GATE + row, False),
                      (GATE + "\nKERNEL PANIC", False), ("eco: fb absent", False)):
        try:
            parse_evidence(data, expect_gui=gui, expected=EFI_EXPECTED if gui else None)
        except AssertionError:
            continue
        failures.append(f"accepted corrupt {'desktop' if gui else 'headless'} evidence")

    probe = ("TIERACK base=16\n"
             "TIERPRESS op=8 gen=17 thermal=0 effects=2 projected=2\n"
             "TIERACK lost applied=18 last=17 writes=2\n"
             "TIERACK synced gen=18 writes=2\n"
             "TIERPRESS op=8 gen=18 thermal=4 effects=1 projected=1\n"
             "TIERPRESS op=8 gen=19 thermal=5 effects=0 projected=0\n"
             "TIERPRESS op=8 gen=20 thermal=0 effects=2 projected=2\n"
             "TIERACK complete writes=4 reads=10\nTIERPRESS ok\n")
    parse_pressure(probe, 2)
    parse_pressure(probe.replace('\n', '\r\n'), 2)
    check('independent output logs', pressure_log(Path('out'), True) != pressure_log(Path('out'), False))
    for broken in (probe.replace("gen=17", "gen=27"), probe.replace("projected=1", "projected=3"),
                   probe.replace("thermal=5", "thermal=4"), probe + probe, probe.replace('base=16', 'base=0'),
                   probe.replace('applied=18', 'applied=19'), probe.replace('last=17', 'last=18'),
                   probe.replace('synced gen=18 writes=2', 'synced gen=18 writes=3'),
                   probe.replace('reads=10', 'reads=11'), probe.replace('TIERPRESS ok\n', ''),
                   probe.replace('base=16', 'base=1\r6'), probe.rstrip('\n'),
                   probe.replace('TIERACK synced gen=18 writes=2\n', '') + 'TIERACK synced gen=18 writes=2\n'):
        try:
            parse_pressure(broken, 2)
        except AssertionError:
            continue
        failures.append("accepted corrupt pressure evidence")

    workload = "".join(
        f"PANELARB workload frame={i} target={i * 16_666_667 + 1} done={i * 16_666_667 + 1}\n"
        for i in range(4)
    ) + "PANELARB workload complete frames=4 elapsed_ns=60000000000\n"
    parse_panelarb_workload(workload, cap_hz=60)
    for broken in (
        workload.replace("frame=2", "frame=3", 1),
        workload.replace("done=33333335", "done=20000000", 1),
        workload.replace("elapsed_ns=60000000000", "elapsed_ns=59999999999", 1),
    ):
        try:
            parse_panelarb_workload(broken, cap_hz=60)
        except AssertionError:
            continue
        failures.append("accepted corrupt PANELARB workload evidence")

    if failures:
        for failure in failures:
            print(f"FAIL: {failure}")
        return 1
    print("smoke-tier-consume.py: PASS (host projection/effects/refresh/freeze contract)")
    return 0


def check_boot(text: str) -> None:
    require(not any(marker in text for marker in ("KERNEL PANIC", "EXC panic", "kill user task 'user_svcmgr'")),
            "guest fault in tier-consume evidence")


def parse_evidence(text: str, *, expect_gui: bool, expected: tuple[int, ...] | None) -> dict[str, object]:
    check_boot(text)
    if expect_gui:
        require(GATE not in text, "desktop boot also reported no screen")
        for marker in SERVICE_MARKERS:
            require(marker in text, f"missing GUI service marker {marker}")
            require(text.count(marker) == 1, f"GUI service marker is not one-shot: {marker}")
        rows = [tuple(map(int, match.groups())) for match in ECO_RE.finditer(text)]
        require(len(rows) == text.count(ECO_PREFIX) == 3, f"expected exactly three GUI eco rows, got {len(rows)}")
        require(len(set(rows)) == 1, f"GUI services disagree: {rows}")
        if expected is not None:
            require(len(expected) == 8, "--expected needs cpu,mem,gpu,effects,refresh,fps,freeze,deep_idle")
            require(all(row == expected for row in rows), f"eco rows disagree with receipt: {rows}")
        effects = rows[0][3]
        require(effects in EFFECT_DURATION_MS, f"invalid effects tier E{effects}")
        require(EFFECT_DURATION_MS[effects] in (0, 150, 380), "effects threshold mismatch")
        return {"gui": True, "eco_rows": rows, "effects_duration_ms": EFFECT_DURATION_MS[effects]}
    require(text.count(GATE) == 1, "headless evidence needs exactly one no-screen preload gate")
    require(not any(marker in text for marker in (*FORM["GUI_MARKERS"], "WMSUB ok", "LAUNCH v=", "DESKTOP",
                                                "gui-wmd:", "guifbd:", "gui-inputd:")),
            "headless boot started a GUI service")
    require(ECO_PREFIX not in text, "headless boot emitted a GUI tier-consumer receipt")
    return {"gui": False, "eco_rows": [], "preload_gate": True}


def parse_pressure(text: str, baseline: int) -> list[tuple[int, ...]]:
    text = text.replace('\r\n', '\n')
    check_boot(text)
    rows = [tuple(map(int, match.groups())) for match in PRESSURE_RE.finditer(text)]
    require(len(rows) == text.count("TIERPRESS op=8") == 4, "missing/duplicate pressure rows")
    gen, thermal, effects, projected = zip(*rows)
    require(gen == tuple(range(gen[0], gen[0] + 4)), f"pressure generation drift: {gen}")
    require(thermal == (0, 4, 5, 0), f"pressure echo drift: {thermal}")
    require(projected == effects == (baseline, 1, 0, baseline) and baseline == 2,
            f"bad pressure projection or recovery: {rows}")
    # Match the ordered substream. Unrelated services may interleave complete
    # lines, but a duplicate, torn or late ACK cannot repair a failed cycle.
    require(1 < gen[0] and gen[-1] <= 0xffffffff, 'expected a nonzero kernel baseline')
    samples = [match.group() for match in PRESSURE_RE.finditer(text)]
    expected = [f'TIERACK base={gen[0] - 1}', samples[0],
                f'TIERACK lost applied={gen[1]} last={gen[0]} writes=2',
                f'TIERACK synced gen={gen[1]} writes=2', *samples[1:],
                'TIERACK complete writes=4 reads=10', 'TIERPRESS ok']
    evidence = [line for line in text.split('\n')[:-1] if 'TIERACK' in line or 'TIERPRESS' in line]
    require(text.count('TIERACK') == 4 and text.count('TIERPRESS') == 5, 'partial pressure evidence')
    require(evidence == expected, 'incomplete, repeated or out-of-order pressure reconciliation')
    return rows


def serial_text(path: Path) -> str:
    return path.read_text(encoding="utf-8", errors="replace").replace("\r", "")


def parse_serial(path: Path, *, expect_gui: bool, expected: tuple[int, ...] | None) -> dict[str, object]:
    return parse_evidence(serial_text(path), expect_gui=expect_gui, expected=expected)


def boot(args, rootfs: Path, log: Path, *, desktop: bool, markers: tuple[str, ...],
         qemu_args: tuple[str, ...] = ()) -> str:
    require(shutil.which(args.qemu) is not None, f"NOT_RUN: missing QEMU: {args.qemu}")
    for path in (args.kernel, args.code, rootfs):
        require(path.is_file(), f"NOT_RUN: missing artifact: {path}")
    with tempfile.TemporaryDirectory(dir=args.output) as work, log.open("wb") as stream:
        image, variables = Path(work) / "system.img", Path(work) / "vars.fd"
        FORM["_mkimage"](image, args.kernel, rootfs)
        write_store(variables, 64, True)
        command = FORM["_qemu_command"](image, desktop=desktop, qemu=args.qemu,
                                         aavmf_code=args.code, vars_fd=variables)
        command.extend(qemu_args)
        with subprocess.Popen(command, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=stream,
                              stderr=subprocess.STDOUT) as vm:
            deadline = time.monotonic() + args.timeout
            try:
                while time.monotonic() < deadline:
                    text = serial_text(log)
                    check_boot(text)
                    if all(marker in text for marker in markers):
                        break
                    require(vm.poll() is None, f"QEMU exited before tier evidence: {log}")
                    time.sleep(0.2)
                else:
                    raise AssertionError(f"{log}: timeout waiting for {[m for m in markers if m not in text]}")
            finally:
                if vm.poll() is None:
                    vm.terminate()
                    try:
                        vm.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        vm.kill()
    return serial_text(log)


def build_pressure_probe(work: Path) -> Path:
    """A test-only client of the real syscall wrappers, not a catalog entry."""
    target = "aarch64-unknown-linux-musl"
    deps = "".join(f'{name} = {{ path = {json.dumps(str(ROOT / "user" / name))} }}\n'
                   for name in ("berry-libc", "berry-policy", "berry-sys"))
    deps += f'berry-power = {{ path = {json.dumps(str(ROOT / "user/bins/berry-power"))} }}\n'
    (work / "Cargo.toml").write_text(
        '[workspace]\n[package]\nname="tier-pressure"\nversion="0.0.0"\nedition="2021"\n'
        '[profile.release]\nopt-level="z"\nlto=true\ncodegen-units=1\npanic="abort"\nstrip=true\n'
        '[dependencies]\n' + deps, encoding="utf-8")
    (work / "src").mkdir()
    shutil.copyfile(TOOLS / "fixtures/berry-tier-pressure.rs", work / "src/main.rs")
    flags = ["-C", f'linker={TOOLS / "berry-ld"}', "-C", "linker-flavor=ld.lld",
             "-C", "link-arg=-zmax-page-size=4096"]
    env = dict(os.environ, CARGO_TARGET_DIR=str(work / "cargo-target"), CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags))
    subprocess.run(["cargo", "build", "--release", "--offline", "--target", target],
                   cwd=work, env=env, check=True)
    return work / "cargo-target" / target / "release/tier-pressure"


def pressure_log(output: Path, isolated: bool) -> Path:
    return output / ('pressure-recovery.log' if isolated else 'probe-pressure.log')


def pressure_diagnostic(args, desktop: Path, baseline: int) -> dict:
    with tempfile.TemporaryDirectory(dir=args.output) as tmp:
        work = Path(tmp)
        probe = build_pressure_probe(work)
        archive = work / 'pressure.cpio'
        archive.write_bytes(add_entries(desktop.read_bytes(), [(b'bin/stdhello', probe)])[0])
        log = pressure_log(args.output, args.pressure_only)
        # The unrelated demo tasks emit individual UART bytes with no line
        # delimiter. Isolate this leg instead of stripping bytes from evidence.
        # Kernel self-tests stay on so the producer starts at a nonzero gen.
        boot(args, archive, log, desktop=True, markers=('TIERPRESS ok', 'EXIT ok'),
             qemu_args=('-fw_cfg', 'name=opt/berry/demo-face,string=off'))
        raw = log.read_bytes()
        result = parse_pressure(raw.decode('utf-8', errors='replace'), baseline)
        return {'gen_thermal_effects_projected': result, 'log': log.name, 'log_sha256': hashlib.sha256(raw).hexdigest(),
                'kernel_sha256': FORM['sha256_path'](args.kernel), 'probe_sha256': FORM['sha256_path'](probe),
                'archive_sha256': FORM['sha256_path'](archive), 'lost_ack_reconciled_gen': result[1][0],
                'writes': 4, 'producer_reads': 10}


def diagnostics(args, headless: Path, desktop: Path, baseline: int) -> dict:
    # stdhello is a ktest-only, direct svcmgr child with a self-process gift.
    # Both server manifests omit it. Never replace a service or alter a stock
    # archive: only these private copies can start the negative/pressure probes.
    with tempfile.TemporaryDirectory(dir=args.output) as tmp:
        work = Path(tmp)
        archive = work / "probe.cpio"
        wmd = work / "gui-wmd"
        (elf,) = (data for name, data, _ in parse_entries_typed(desktop.read_bytes()) if name == b"bin/gui-wmd")
        wmd.write_bytes(elf)
        archive.write_bytes(add_entries(headless.read_bytes(), [(b"bin/stdhello", wmd)])[0])
        parked = args.output / "probe-park.log"
        text = boot(args, archive, parked, desktop=False, markers=(GATE, "gui-wmd: no-screen tier; park"))
        check_boot(text)
        rows = [tuple(map(int, match.groups())) for match in ECO_RE.finditer(text)]
        require(len(rows) == text.count(ECO_PREFIX) == 1 and rows[0][2:4] == (0, 0)
                and not any(m in text for m in SERVICE_MARKERS),
                "S0 probe must read G0/E0 and park before taking GUI gifts")

    return {"park": {"gui_wmd_sha256": hashlib.sha256(elf).hexdigest(), "eco": rows[0],
                     "log_sha256": FORM["sha256_path"](parked)},
            "pressure": pressure_diagnostic(args, desktop, baseline)}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true", help="run deterministic host contract")
    parser.add_argument("--output", type=Path, required=False)
    parser.add_argument("--kernel", type=Path)
    parser.add_argument("--rootfs", type=Path, help="desktop rootfs compatibility alias")
    parser.add_argument("--headless-rootfs", type=Path)
    parser.add_argument("--desktop-rootfs", type=Path)
    parser.add_argument("--serial", type=Path, help="validate an existing desktop serial log")
    parser.add_argument("--desktop-serial", type=Path)
    parser.add_argument("--headless-serial", type=Path)
    parser.add_argument("--efi", action="store_true", help="compatibility alias; EFI is the default boot path")
    parser.add_argument("--diagnostics", action="store_true", help="also run isolated park and pressure probes")
    parser.add_argument('--pressure-only', action='store_true', help='isolated op=8/10 recovery probe only')
    parser.add_argument(
        "--panelarb-workload",
        action="store_true",
        help="replace gfxdemo in a disposable EFI image with the 60s PANELARB workload",
    )
    parser.add_argument("--qemu", default=os.environ.get("QEMU", "qemu-system-aarch64"))
    parser.add_argument("--code", type=Path, default=Path(os.environ.get(
        "AAVMF_CODE", "/opt/homebrew/share/qemu/edk2-aarch64-code.fd")))
    parser.add_argument("--expected", type=str, help="cpu,mem,gpu,effects,refresh,fps,freeze,deep_idle")
    parser.add_argument("--timeout", type=float, default=240.0)
    args = parser.parse_args()
    if args.pressure_only and any((args.self_test, args.diagnostics, args.panelarb_workload, args.serial,
                                   args.headless_serial, args.desktop_serial, args.expected, args.headless_rootfs,
                                   args.rootfs, args.desktop_rootfs)):
        parser.error('--pressure-only requires a fresh EFI boot without other modes or archive overrides')
    # The existing diagnostics leg is the canonical acceptance command; keep
    # the long workload in that same EFI/pflash run while retaining an explicit
    # flag for replay/debugging.
    if args.diagnostics:
        args.panelarb_workload = True
    if args.self_test:
        return host_self_test()
    if args.output is None:
        parser.error("--output is required for serial/QEMU legs")
    if not 0 < args.timeout < float("inf"):
        parser.error("--timeout must be positive and finite")
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=True)
    expected: tuple[int, ...] | None = None
    if args.expected is not None:
        try:
            expected = tuple(int(value) for value in args.expected.split(","))
            require(len(expected) == 8, "--expected needs cpu,mem,gpu,effects,refresh,fps,freeze,deep_idle")
        except ValueError as exc:
            raise SystemExit(f"bad --expected: {exc}") from exc

    if args.pressure_only:
        args.kernel = args.kernel or (Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'cargo-target'))
                                      / 'aarch64-unknown-none/debug/berry-kernel')
        path = args.output / 'pressure-recovery.json'
        path.unlink(missing_ok=True)
        with tempfile.TemporaryDirectory(dir=args.output) as tmp:
            desktop = FORM['_emit_variant']('server-with-desktop', Path(tmp))[1]
            evidence = pressure_diagnostic(args, desktop, EFI_EXPECTED[3])
        payload = json.dumps(dict(schema='berry.pressure-recovery.v1', scope='isolated-efi', **evidence),
                             sort_keys=True)
        path.write_text(payload + '\n', encoding='utf-8')
        print(payload)
        return 0

    receipt = {"schema": "berry.tier-consume.v2"}
    receipt_path = args.output / "tier-consume.json"
    receipt_path.unlink(missing_ok=True)  # a failed rerun must not leave a stale PASS
    args.kernel = args.kernel or (Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "cargo-target"))
                                  / "aarch64-unknown-none/debug/berry-kernel")
    archives = {}
    soak_tmp = tempfile.TemporaryDirectory(dir=args.output) if args.panelarb_workload else None
    soak_binary: Path | None = None
    for leg, variant, log, cpio in (
        ("headless", "server-headless", args.headless_serial, args.headless_rootfs),
        ("desktop", "server-with-desktop", args.desktop_serial or args.serial, args.desktop_rootfs or args.rootfs),
    ):
        desktop = leg == "desktop"
        text: str | None = None
        if desktop and expected is None:
            expected = EFI_EXPECTED
        if log is None or args.diagnostics:
            archives[leg] = cpio or FORM["_emit_variant"](variant, args.output)[1]
        if desktop and args.panelarb_workload and (log is None or args.diagnostics):
            require(soak_tmp is not None, "PANELARB workload temp directory missing")
            if soak_binary is None:
                soak_binary = build_gfxdemo(Path(soak_tmp.name), "panelarb-soak")
            soaked = Path(soak_tmp.name) / "desktop-panelarb.cpio"
            soaked.write_bytes(
                replace_archive_entry(archives[leg].read_bytes(), b"bin/gfxdemo", soak_binary, upsert=True)
            )
            archives[leg] = soaked
        if log is None:
            log = args.output / f"{leg}-serial.log"
            # Wait past preload, not just to the gate or the third policy line.
            markers = (*SERVICE_MARKERS, "WMSUB ok", "LAUNCH ok") if desktop else (GATE, "CBOX ok n=")
            if desktop and args.panelarb_workload:
                markers = (*markers, "PANELARB workload complete")
            text = boot(args, archives[leg], log, desktop=desktop, markers=markers)
            FORM["verify_boot"](text.encode(), variant)
            result = parse_evidence(text, expect_gui=desktop, expected=expected)
            source = {"source": "efi", "rootfs_sha256": FORM["sha256_path"](archives[leg]),
                      "kernel_sha256": FORM["sha256_path"](args.kernel)}
        else:
            result = parse_serial(log, expect_gui=desktop, expected=expected)
            source = {"source": "serial"}
        if desktop and args.panelarb_workload:
            workload_text = text if text is not None else serial_text(log)
            cap_hz = min(expected[4], expected[5]) if expected is not None else 60
            require(cap_hz == 60, f"PANELARB workload requires receipt cap 60Hz, got {cap_hz}")
            result["panelarb"] = parse_panelarb_workload(workload_text, cap_hz=cap_hz)
        receipt[leg] = {**source, **result, "log_sha256": FORM["sha256_path"](log)}
        print(f"PASS {leg}: {result}", flush=True)
    if args.diagnostics:
        receipt["diagnostics"] = diagnostics(args, archives["headless"], archives["desktop"],
                                             receipt["desktop"]["eco_rows"][0][3])
        print(f'PASS diagnostic images: {receipt["diagnostics"]}')
    receipt_path.write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    print("PASS tier-consume smoke: desktop/headless receipt projection and preload evidence")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (AssertionError, OSError, ValueError, subprocess.CalledProcessError, FORM["ProjectionError"]) as exc:
        raise SystemExit(f"smoke-tier-consume: FAIL: {exc}") from exc
