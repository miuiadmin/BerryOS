#!/usr/bin/env python3
"""x86-desktop OVMF/TCG evidence smoke.

The product image uses the existing x86 EFI GOP face and PS/2 window-console
input path.  This tool keeps the evidence split explicit: host self-test and
manifest checks are deterministic; a real OVMF run records GUI/SEMTREE and QMP
screendump observations and marks any absent runtime proof as ``NOT_PROVEN``.
Since 12.9f the launcher borrows guifbd's two ServiceFb frames (a spawn-time
grant recorded by the kernel, not processargs extras; bootstrap stays
``gifts=5``) instead of creating a VMO; the rollback leg is only reachable
when the launcher really dies, which a sentinel-free disk does not provoke.

Usage::

    tools/smoke-x86-desktop.py --self-test
    tools/smoke-x86-desktop.py --output out/logs/x86-desktop
    tools/smoke-x86-desktop.py --verify out/logs/x86-desktop

Firmware/image can be overridden with ``--ovmf-code``, ``--ovmf-vars`` and
``--image`` (or ``OVMF_CODE``, ``OVMF_VARS``, ``X86_DESKTOP_IMAGE``).
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import runpy
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

from berry_assemble import product_files
from cpio_filter import FilterError, parse_entries_typed
from imgledger import LedgerError, fat_files

ROOT = Path(__file__).resolve().parents[1]
PRODUCT = ROOT / "products/x86-desktop"
DEFAULT_IMAGE = ROOT / "out/products/x86-desktop/berryos-x86-desktop.img"
SCHEMA = "berry.x86-desktop.v6"
GUI_CHILDREN = ("guifbd", "gui-inputd", "gui-wmd", "berry-launcher")
# 12.9h: the signed TREE_QUERY exporter is the sixth window. init reaps it
# first (it is stopped before the GUI undo), so every cohort-wide ordering
# that used to list five bootstraps/reaps now carries it at the head or tail.
TREE_CLIENT = "berryctl"
TREE_CLIENT_GIFTS = 6
BOOTSTRAPS = ["svcmgr", *GUI_CHILDREN, TREE_CLIENT]
REAP_ORDER = [TREE_CLIENT, *reversed(GUI_CHILDREN)]
KEYBOARD = "gui-inputd: up ps2-window-console keyboard"
AWAIT_INPUT = "svcmgr: awaiting INPUT_POLL"
VMO_FAILURE = "launcher: vmo create"
LAUNCHER_GIFTS = "X86 bootstrap berry-launcher gifts=5"
LAUNCHER_GIFT_COUNTS = [2, 8, 6, 8, 5]
CRASH_MARKER = "etc/x86-crash-rollback-debug"
CRASH_MARKER_BYTES = b"BerryOS x86 crash rollback debug v1\n"
NEGATIVE_ROLLBACK = "NOT_RUN(reason=production-form negative: trigger inert by design)"


def _debug_baseline(lines: list[str]) -> bool:
    """Allow exactly the four pre-existing 6.8 UserDebug selector lines."""
    if len(lines) != 4:
        return False
    patterns = (
        r"DEBUG gate on build=(?:eng|userdebug)",
        r"DEBUG target entry=0x[0-9a-f]+ addr=0x[0-9a-f]+ cr3=0x[0-9a-f]+ tid=0x[0-9a-f]+",
        r"DEBUG stop kind=swbreak vec=3(?: [a-z0-9]+=(?:0x[0-9a-f]+|[0-9]+))+",
        r"DEBUG target exited",
    )
    return all(re.fullmatch(pattern, line) for pattern, line in zip(patterns, lines))
FIRMWARE_CODE_NAMES = ("edk2-x86_64-code.fd", "OVMF_CODE.fd", "OVMF_CODE_4M.fd")
FIRMWARE_VARS_NAMES = ("edk2-i386-vars.fd", "OVMF_VARS.fd", "OVMF_VARS_4M.fd")
GOP = runpy.run_path(str(ROOT / "tools/smoke-berrydump-x86.py"))


class SmokeError(RuntimeError):
    pass


def _read(path: Path) -> bytes:
    try:
        return path.read_bytes()
    except OSError as exc:
        raise SmokeError(f"读取失败 {path}: {exc}") from exc


def _manifest_names(text: str) -> list[str]:
    rows: list[str] = []
    for line in text.splitlines():
        fields = line.split()
        if len(fields) != 7 or not int(fields[6], 16):
            raise SmokeError(f"清单行形错误: {line!r}")
        name, length = fields[0], fields[1]
        if not name or len(name) > 16 or name == "bsh" or name in rows:
            raise SmokeError(f"清单名越界: {name!r}")
        if not length.isdecimal() or int(length) <= 0:
            raise SmokeError(f"清单长度错误: {line!r}")
        for word in fields[2:]:
            int(word, 16)
        rows.append(name)
    return rows


def _artifact(image: Path, allow_crash_debug: bool = False) -> dict:
    """Bind the receipt to the actual boot disk, including --image overrides."""
    rootfs = fat_files(image, ("/ROOTFS.CPI",))["/ROOTFS.CPI"]
    entries = parse_entries_typed(rootfs)
    files = {name.decode("ascii"): data for name, data, _mode in entries}
    if len(files) != len(entries):
        raise SmokeError("duplicate rootfs entry")
    if files.keys() & {"etc/dev-loop-debug", "etc/desktop-steady", "etc/desktop-fault", "GUI8.SMK"}:
        raise SmokeError("unexpected test sentinel on desktop disk")
    crash_debug = CRASH_MARKER in files
    if crash_debug:
        if files[CRASH_MARKER] != CRASH_MARKER_BYTES:
            raise SmokeError("malformed x86 crash debug marker")
        if not allow_crash_debug:
            raise SmokeError("x86 crash debug marker requires --crash-debug")
    text = files.get("etc/x86-exec.manifest", b"").decode("ascii")
    names = _manifest_names(text)
    if names != [*GUI_CHILDREN, "svcmgr", "berryctl"]:
        raise SmokeError(f"wrong desktop windows: {names}")
    for name, line in zip(names, text.splitlines()):
        elf = files.get(f"bin/{name}", b"")
        if not elf.startswith(b"\x7fELF") or len(elf) != int(line.split()[1]):
            raise SmokeError(f"manifest ELF mismatch: {name}")
    p = tomllib.loads(_read(PRODUCT / "product.toml").decode())["product"]
    expected = product_files(p["form"], p["name"], p["board"], p["services"], p["capabilities"],
                             p["desktop"]["layer_install"])
    if any(files.get(name) != data for name, data in expected.items()):
        raise SmokeError("boot disk P1 / product mismatch")
    return dict(image_sha256=hashlib.sha256(_read(image)).hexdigest(),
                rootfs_sha256=hashlib.sha256(rootfs).hexdigest(), manifest_names=names,
                crash_debug=crash_debug)


def _semtree(lines: list[str]) -> bool:
    count = 0
    for line in lines:
        if m := re.fullmatch(r"launcher: SEMTREE (\d+) [0-9a-fA-F]{104}", line):
            if int(m[1]) != count:
                return False
            count += 1
        elif m := re.fullmatch(r"launcher: SEMTREE end n=(\d+) p=([1-9]\d*)", line):
            return count > 0 and int(m[1]) == count
    return False


RE_TQ_TREE = re.compile(r"eco: tq seq=(\d+) tree=(\d+) frame=(\d+) entries=(\d+)")
RE_TQ_SMALL = re.compile(r"eco: tq seq=2 small required=(\d+) unchanged")
RE_TTE_NODE = re.compile(r"launcher: tte mode=2 node=(\d+) SignatureRequired")
RE_TTE_REPLY = re.compile(r"eco: tte node=(\d+) status=signature-required")
RE_TTE_READBACK = re.compile(r"eco: tte input=(\d+) p0=unchanged bytes=(\d+)->(\d+)")
TREE_DONE = "berryctl: tree-query done rounds=5 probe=103 sig=refused"


def _tree_query(lines: list[str]) -> dict[str, object]:
    """Ordered signed-route receipts from the production x86 disk.

    The exporter proves three read round trips (seq 1/2/3 with the seq=2
    capacity probe left untouched) and then one TextEdit request whose
    companion signature is all zero. The launcher must refuse it before any
    P0 byte changes; a fresh seq=5 read publishes the next tree while the
    focused search slot keeps its label. Only a zero exit code closes it.
    """
    boot = lines[:lines.index("svcmgr: reap berryctl")] if "svcmgr: reap berryctl" in lines else lines
    trees = [(i, *map(int, m.groups())) for i, line in enumerate(boot)
             if (m := RE_TQ_TREE.fullmatch(line))]
    small = [(i, int(m[1])) for i, line in enumerate(boot) if (m := RE_TQ_SMALL.fullmatch(line))]
    done = [i for i, line in enumerate(boot) if line.endswith(TREE_DONE)]
    reap = [m for line in lines if (m := re.fullmatch(r"svcmgr: reap berryctl code=(-?\d+)", line))]
    export = False
    if len(trees) >= 2 and len(small) == 1 and len(done) == 1 and len(reap) == 1:
        (i1, s1, t1, f1, e1), (i3, s3, t3, f3, e3) = trees[:2]
        (i2, required), = small
        export = ((s1, t1) == (1, 1) and (s3, t3) == (3, 2) and 0 < f1 < f3 and e1 == e3 > 0
                  and required == e1 * 52 and i1 < i2 < i3 < done[0] and reap[0][1] == "0")
    refused = [m for line in boot if (m := RE_TTE_NODE.fullmatch(line))]
    reply = [m for line in boot if (m := RE_TTE_REPLY.fullmatch(line))]
    readback = [m for line in boot if (m := RE_TTE_READBACK.fullmatch(line))]
    signature = False
    if export and len(trees) == 3 and len(refused) == len(reply) == len(readback) == 1:
        i5, s5, t5, f5, e5 = trees[2]
        node = refused[0][1]
        ri = next(i for i, line in enumerate(boot) if RE_TTE_NODE.fullmatch(line))
        pi = next(i for i, line in enumerate(boot) if RE_TTE_REPLY.fullmatch(line))
        bi = next(i for i, line in enumerate(boot) if RE_TTE_READBACK.fullmatch(line))
        signature = (s5 == 5 and t5 == 3 and f5 > trees[1][3] and e5 == trees[0][4]
                     and reply[0][1] == readback[0][1] == node
                     and readback[0][2] == readback[0][3]
                     and trees[1][0] < ri < pi < i5 < bi < done[0])
    return dict(tree_export=export, signature_refused=signature,
                tree_receipts=[line for line in boot if line.startswith("eco: tq seq=")],
                tree_client_spawn=next((line for line in boot
                                        if re.fullmatch(r"svcmgr: spawn berryctl tree-query hp=[1-9]\d*", line)), None),
                tree_client_done=len(done) == 1,
                tree_client_reap_code=int(reap[0][1]) if len(reap) == 1 else None)


def _boot_face(boot: list[str], fb: str | None) -> dict:
    """Check the real GOP geometry, two independent mappings and ordered replies.

    The console channel carries boot-face feedback, never a WM client token.
    Ignore messages after rollback even if the shell prints an exact copy.
    One flip (splash) proves the face when the launcher lives; the 12.9e
    fallback added a second one.
    """
    end = next((i for i, line in enumerate(boot) if line.startswith("svcmgr: reap ")), len(boot))
    lines = boot[:end]
    maps = [l for l in lines if l.startswith("X86 guifbd frame mapped ")]
    flips = [l for l in lines if l.startswith("guifbd: GOP flip ")]
    presented = [l for l in lines if l.startswith("svcmgr: boot frame presented ")]
    keyboard = [l for l in lines if l.startswith("svcmgr: INPUT_POLL ")]
    geometry = re.fullmatch(r"svcmgr: GOP fbinfo (\d+)x(\d+) stride=(\d+) fmt=[01]", fb or "")
    size = 0
    if geometry:
        w, h, stride = map(int, geometry.groups())
        if stride >= 4 * w and stride % 4 == 0:
            size = (stride * h + 4095) & ~4095
    mapped = (0 < size <= 4 << 20 and "X86 bootstrap guifbd gifts=8" in lines
              and maps == [f"X86 guifbd frame mapped rw-nx bytes={size} va={va}"
                           for va in ("0x71400000", "0x71800000")]
              and lines.index("X86 bootstrap guifbd gifts=8") < lines.index(maps[0]))
    rgb = [m[1] for i, l in enumerate(flips) if (m := re.fullmatch(
        rf"guifbd: GOP flip seq={i+1} slot={i} rgb=([0-9a-f]{{8}})", l))]
    ns = [int(m[1]) for i, l in enumerate(presented) if (m := re.fullmatch(
        rf"svcmgr: boot frame presented seq={i+1} ns=(\d+)", l))]
    n = len(flips)
    ordered = (len(maps) == 2 and n >= 1 and len(presented) == n
               and lines.index(maps[1]) < lines.index(flips[0]) < lines.index(presented[0])
               and (n == 1 or lines.index(presented[0]) < lines.index(flips[1]) < lines.index(presented[1])))
    flipped = (mapped and n in (1, 2) and len(presented) == len(ns) == len(rgb) == n
               and len(set(rgb)) == n and ns == sorted(ns) and ordered)
    key = re.fullmatch(r"svcmgr: INPUT_POLL DEV_KEYBOARD enter ns=([1-9]\d*)", keyboard[0]) if len(keyboard) == 1 else None
    bridge = (flipped and n == 2 and lines.count(KEYBOARD) == lines.count(AWAIT_INPUT) == 1 and key is not None
              and lines.index(KEYBOARD) < lines.index(AWAIT_INPUT) < lines.index(keyboard[0])
              and lines.index(presented[1]) < lines.index(AWAIT_INPUT) and int(key[1]) >= ns[1])
    # 12.9f: the QMP boot capture is the splash (seq=1) unless the fallback face
    # (AWAIT_INPUT) superseded it, in which case it must match the seq=2 flip.
    expected = (rgb[1] if AWAIT_INPUT in lines else rgb[0]) if flipped else None
    return dict(frame_windows=maps, frame_vmar=mapped, boot_flips=flips, boot_feedback=presented,
                boot_present=flipped, expected_rgb=expected,
                input_poll=keyboard, ps2_input_poll=bridge)


def _marker_state(serial: str) -> dict[str, object]:
    # Ignore inventory, profile echo, shell prompts and any previous boot.
    lines = serial.rsplit("BERRY x86 EFI kernel ok\n", 1)[-1].splitlines()
    boot = lines[:lines.index("X86 bsh pages ready")] if "X86 bsh pages ready" in lines else lines
    spawns = [m.groups() for line in boot if (m := re.fullmatch(r"svcmgr: spawn (\S+) hp=([1-9]\d*)", line))]
    gifts = [m.groups() for line in boot if (m := re.fullmatch(r"X86 bootstrap (\S+) gifts=([1-8])", line))]
    reaps = [m.groups() for line in boot if (m := re.fullmatch(r"svcmgr: reap (\S+) code=(-?\d+)", line))]
    diag = [line for line in boot if line.startswith("READY_DIAG ")]
    ready = dict(word.split("=", 1) for word in diag[0].split()[1:] if "=" in word) if len(diag) == 1 else {}
    children = {}
    for name in GUI_CHILDREN:
        reason = next((line for line in boot if line.startswith(f"{name}: ") and line.endswith("park")
                       or name == "berry-launcher" and line in (VMO_FAILURE, "LAUNCH wm absent (no wm client gift)")), None)
        children[name] = dict(process=int(dict(spawns).get(name, 0)), gifts=int(dict(gifts).get(name, 0)),
                              diagnostic=reason,
                              reap_code=int(dict(reaps)[name]) if name in dict(reaps) else None)
    launched = [n for n, _ in spawns] == list(GUI_CHILDREN) and len({hp for _, hp in spawns}) == 4
    started = launched and [n for n, _ in gifts] == BOOTSTRAPS
    rollback = ([n for n, _ in reaps] == REAP_ORDER
                and "svcmgr: preload rolled back" in boot and "X86 init grants revoked" in boot
                and boot.index("svcmgr: preload rolled back") < boot.index("X86 init grants revoked"))
    fb = next((line for line in boot if re.fullmatch(
        r"svcmgr: GOP fbinfo [1-9]\d*x[1-9]\d* stride=[1-9]\d* fmt=[01]", line)), None)
    policies = [line for line in boot if line.startswith("eco: tier policy applied ")]
    tier = (len(policies) == 3 and len(set(policies)) == 1 and bool(re.fullmatch(
        r"eco: tier policy applied cpu=\d+ mem=\d+ gpu=1 effects=2 refresh=60 fps=60 freeze=0 deep_idle=0",
        policies[0])) and not any("tier receipt unavailable" in line for line in boot)
        and "eco: gfx backend=ramfb consumer=guifbd gen=0 gpu_kind=2D G=1 E=2 anim_ms=150" in boot
        and "eco: gfx consumer=gui-wmd gen=0 gpu_kind=2D G=1 E=2 anim_ms=150" in boot
        and KEYBOARD in boot)
    attach = [line for line in boot if re.fullmatch(r"svcmgr: WM shell attached sid=[1-9]\d*", line)]
    launch = [m for line in boot if (m := re.fullmatch(
        r"LAUNCH v=1 wmax=[1-9]\d* ([1-9]\d*)x([1-9]\d*) input=(\d+)", line))]
    wm = (started and fb is not None and len(attach) == len(launch) == 1 and "gui-wmd: up" in boot
          and fb.split()[3] == f"{launch[0][1]}x{launch[0][2]}"
          and LAUNCHER_GIFTS in boot
          and boot.index("gui-wmd: up") < boot.index(attach[0])
          < boot.index(LAUNCHER_GIFTS) < boot.index(launch[0][0]))
    windows = [line for line in boot if re.fullmatch(
        r"gui-wmd: win \+ id=[1-9]\d* layer=[01] [1-9]\d*x[1-9]\d*\+\d+\+\d+", line)]
    subscribed = "launcher: table subscribed" in boot
    panel = "PANEL ok hz=60 ns=16666667" in boot
    tree = _tree_query(boot)
    negotiation = (wm and tier and [int(g) for _, g in gifts] == [*LAUNCHER_GIFT_COUNTS, TREE_CLIENT_GIFTS]
                   and len(windows) == 3 and len({w.split()[3] for w in windows}) == 3
                   and subscribed and panel and boot.index(launch[0][0]) < boot.index(windows[0])
                   and boot.index(windows[-1]) < boot.index("launcher: table subscribed")
                   < boot.index("PANEL ok hz=60 ns=16666667"))
    frame_gap = None
    if negotiation and VMO_FAILURE in boot and boot.index(VMO_FAILURE) > boot.index("PANEL ok hz=60 ns=16666667"):
        size = int(launch[0][1]) * int(launch[0][2]) * 4
        frame_gap = dict(diagnostic=VMO_FAILURE, required_bytes=(size + 4095) & ~4095,
                         launcher_frame_vmar=False, lease_regressed=True)
    # 12.9f: the two ServiceFb leases are a kernel-recorded spawn grant (the
    # bootstrap stays gifts=5); the raw VMO path must stay silent after PANEL ok.
    frame_lease = bool(negotiation) and VMO_FAILURE not in boot
    # 12.9f: guifbd's verbose frame trace for the launcher's system face with
    # blitted pixels, echoed before the launcher's first FRAME_CALLBACK.
    faces = [i for i, line in enumerate(boot) if re.match(r"guifbd: F sid=ffff .* px=([1-9]\d*)", line)]
    client_frame = "LAUNCH ok" in boot and bool(faces) and faces[0] < boot.index("LAUNCH ok")
    lease_line = next((line for line in boot if line.startswith("X86 launcher leases revoked ")), None)
    lease_revoked = lease_line == "X86 launcher leases revoked gifts[5]=0 gifts[6]=0 backing=retained"
    debug_lines = [line for line in boot if line.startswith("DEBUG ")]
    return {
        **_boot_face(boot, fb),
        "frame_source": fb is not None, "gop_vmo": fb,
        "input_source": "X86 bsh console=ps2+gop" in boot,
        "input_service": any(line.startswith("gui-inputd: up ") for line in boot),
        "tier_policies": policies, "tier_receipt": tier,
        "wm_shell_attach": attach, "wm_client_accepted": wm,
        "wm_getinfo": launch[0][0] if len(launch) == 1 else None, "windows": windows,
        "table_subscribed": subscribed, "panel_60": panel, "negotiation": negotiation,
        "frame_vmo_gap": frame_gap, "frame_lease": frame_lease, "client_frame": client_frame,
        "launcher_start": "LAUNCH ok" in boot,
        "crash_trigger": "svcmgr: crash trigger armed child=berry-launcher" in boot,
        "terminated": "svcmgr: TERMINATED berry-launcher" in boot,
        "lease_revoked": lease_revoked,
        "lease_backing_retained": lease_line is not None and lease_line.endswith("backing=retained"),
        "debug_lines": debug_lines,
        "debug_baseline": _debug_baseline(debug_lines),
        # The production x86 disk has no GUI8 sentinel: the semantic tree is
        # proven by the signed TREE_QUERY export *and* the refused tampered
        # TextEdit with an unchanged readback, never by one of them alone.
        "semtree": _semtree(boot) or (tree["tree_export"] and tree["signature_refused"]),
        **tree,
        "gui_children": children, "four_bootstraps": started,
        "closed_one": "svcmgr: preload unready closed=1" in boot,
        "wm_detached": ("svcmgr: WM shell detached" in boot
                        and "svcmgr: reap berry-launcher code=-9" in boot and "svcmgr: reap gui-wmd code=-9" in boot
                        and boot.index("svcmgr: reap berry-launcher code=-9") < boot.index("svcmgr: WM shell detached")
                        < boot.index("svcmgr: reap gui-wmd code=-9")),
        "shell_ipc": (lines.count("VMO ok create/map/read/write") == 2
                      and lines.count("IPC ok create/send/recv/wait") == 1),
        "rollback": rollback, "ready_diag": ready,
        "shell_restored": "X86 bsh pages ready" in lines and "bsh> " in serial,
        "lines": len(lines),
    }


def _frame_nonblank(path: Path) -> bool:
    if not path.is_file():
        return False
    data = path.read_bytes()
    header = re.match(rb"P6\s+([1-9]\d*)\s+([1-9]\d*)\s+255\n", data)
    if not header:
        return False
    body = data[header.end():]
    pixels = int(header[1]) * int(header[2])
    # Compare complete RGB triples: a solid coloured console is not variation.
    return len(body) == 3 * pixels and body != body[:3] * pixels


def _boot_rgb(path: Path, fb: str | None) -> str | None:
    if not fb or not _frame_nonblank(path):
        return None
    data = _read(path)
    w, h = fb.split()[3].split("x")
    header = re.match(rb"P6\s+" + w.encode() + rb"\s+" + h.encode() + rb"\s+255\n", data)
    if not header:
        return None
    # Same FNV over visible RGB words as guifbd, sourced independently from QMP.
    value = 2166136261
    for i in range(header.end(), len(data), 3):
        value = ((value ^ int.from_bytes(data[i:i+3], "big")) * 16777619) & 0xffffffff
    return f"{value:08x}"


def _firmware(value: str | None, names: tuple[str, ...]) -> Path | None:
    if value:
        path = Path(value)
        return path if path.is_file() else None
    candidates = []
    for name in names:
        candidates.extend((Path("/opt/homebrew/share/qemu") / name,
                           Path("/usr/local/share/qemu") / name,
                           Path("/usr/share/OVMF") / name,
                           Path("/usr/share/edk2") / name))
    return next((path for path in candidates if path.is_file()), None)


def _self_test() -> int:
    # Ubuntu's ovmf package ships OVMF_CODE_4M.fd / OVMF_VARS_4M.fd; the default
    # lookup must find them on hosted runners without explicit flags.
    assert "OVMF_CODE_4M.fd" in FIRMWARE_CODE_NAMES and "OVMF_VARS_4M.fd" in FIRMWARE_VARS_NAMES
    rows = "\n".join(f"{name} 64 1000 1010 1020 1030 1040" for name in GUI_CHILDREN) + "\n"
    assert _manifest_names(rows + "svcmgr 64 1000 1010 1020 1030 1040\n") == [*GUI_CHILDREN, "svcmgr"]
    for bad in (rows + rows, rows + "svcmgr 64 1000 1010 1020 1030\n", rows.replace(" 1040", "", 1)):
        try:
            _manifest_names(bad)
        except SmokeError:
            continue
        raise AssertionError("accepted duplicate or unaudited init")
    inventory = "GUI_SERVICES=" + ",".join(GUI_CHILDREN) + "\nFRAME_SOURCE=gop\nLAUNCH wm absent\nGUI8\n"
    state = _marker_state(inventory)
    assert not any(state[k] for k in ("four_bootstraps", "launcher_start", "semtree", "frame_source"))
    cohort = "X86 bootstrap svcmgr gifts=2\n" + "".join(
        f"X86 bootstrap {name} gifts=1\nsvcmgr: spawn {name} hp={i}\n" for i, name in enumerate(GUI_CHILDREN, 1))
    cohort += f"X86 bootstrap {TREE_CLIENT} gifts={TREE_CLIENT_GIFTS}\n"
    assert _marker_state(cohort)["four_bootstraps"]
    assert not _marker_state(cohort.replace("hp=1", "hp=2"))["four_bootstraps"]
    assert not _marker_state(cohort.replace("X86 bootstrap guifbd", "guifbd"))["four_bootstraps"]
    assert not _marker_state("\n".join(cohort.splitlines()[:-1]))["four_bootstraps"], "sixth bootstrap is required"
    assert not _marker_state(cohort)["negotiation"]
    policy = "eco: tier policy applied cpu=0 mem=0 gpu=1 effects=2 refresh=60 fps=60 freeze=0 deep_idle=0\n"
    negotiated = "X86 bootstrap svcmgr gifts=2\nsvcmgr: GOP fbinfo 1280x800 stride=5120 fmt=1\n"
    negotiated += "".join(f"X86 bootstrap {name} gifts={g}\nsvcmgr: spawn {name} hp={i}\n"
                          for i, (name, g) in enumerate(zip(GUI_CHILDREN, (8, 6, 8)), 1))
    negotiated += policy * 3 + KEYBOARD + "\n" + (
        "eco: gfx backend=ramfb consumer=guifbd gen=0 gpu_kind=2D G=1 E=2 anim_ms=150\n"
        "eco: gfx consumer=gui-wmd gen=0 gpu_kind=2D G=1 E=2 anim_ms=150\ngui-wmd: up\n"
        "svcmgr: WM shell attached sid=1\nX86 bootstrap berry-launcher gifts=5\n"
        "svcmgr: spawn berry-launcher hp=4\nLAUNCH v=1 wmax=15 1280x800 input=0\n"
        f"X86 bootstrap {TREE_CLIENT} gifts={TREE_CLIENT_GIFTS}\n"
        "svcmgr: spawn berryctl tree-query hp=5\n")
    negotiated += "".join(f"gui-wmd: win + id={i} layer=1 1280x54+0+0\n" for i in range(1, 4))
    negotiated += "launcher: table subscribed\nPANEL ok hz=60 ns=16666667\n" + VMO_FAILURE + "\n"
    state = _marker_state(negotiated)
    assert state["negotiation"] and state["frame_vmo_gap"]["required_bytes"] == 4096000
    assert not state["frame_lease"], "the raw VMO path after PANEL ok is a lease regression"
    leased = _marker_state(negotiated.replace(VMO_FAILURE + "\n", ""))
    assert leased["negotiation"] and leased["frame_lease"] and leased["frame_vmo_gap"] is None
    assert not _marker_state(negotiated.replace(LAUNCHER_GIFTS, LAUNCHER_GIFTS.replace("5", "4")))["negotiation"]
    assert not _marker_state(negotiated.replace(f"gifts={TREE_CLIENT_GIFTS}", "gifts=5"))["negotiation"]
    assert not any(state[k] for k in ("ps2_input_poll", "boot_present", "frame_vmar", "launcher_start", "semtree"))
    face = ("X86 guifbd frame mapped rw-nx bytes=4096000 va=0x71400000\n"
            "X86 guifbd frame mapped rw-nx bytes=4096000 va=0x71800000\n"
            "guifbd: GOP flip seq=1 slot=0 rgb=11111111\n"
            "svcmgr: boot frame presented seq=1 ns=100\n"
            "guifbd: GOP flip seq=2 slot=1 rgb=22222222\n"
            "svcmgr: boot frame presented seq=2 ns=200\n"
            f"{AWAIT_INPUT}\nsvcmgr: INPUT_POLL DEV_KEYBOARD enter ns=300\n")
    assert _marker_state(negotiated + face)["ps2_input_poll"]
    assert _marker_state(negotiated + face)["expected_rgb"] == "22222222"  # fallback face
    splash = negotiated + face.replace(f"{AWAIT_INPUT}\n", "")
    assert _marker_state(splash)["expected_rgb"] == "11111111"  # live launcher: splash capture
    # 12.9f live launcher: one splash flip only, guifbd's client-frame trace then LAUNCH ok.
    live = negotiated.replace(VMO_FAILURE + "\n", "") + "\n".join(face.splitlines()[:4]) + "\n" + (
        "guifbd: F sid=ffff cls=SysFace full=1 k=0 r0=0,0+1280+800 px=1024000 rp=0\n"
        "launcher: telem f=1 w=1 i=1 d=1 s=0 j=1\nLAUNCH ok\n")
    live_state = _marker_state(live)
    assert live_state["boot_present"] and live_state["boot_flips"] == ["guifbd: GOP flip seq=1 slot=0 rgb=11111111"]
    assert live_state["expected_rgb"] == "11111111" and not live_state["ps2_input_poll"]
    assert live_state["frame_lease"] and live_state["launcher_start"] and live_state["client_frame"]
    assert not _marker_state(live.replace("px=1024000", "px=0"))["client_frame"], "zero pixels is not a frame"
    assert not _marker_state(live.replace("LAUNCH ok\n", ""))["client_frame"], "no callback, no client frame"
    assert not _marker_state(live.replace("guifbd: F sid=ffff", "guifbd: F sid=1"))["client_frame"], "other surface"
    crash_undo = ("svcmgr: crash trigger armed child=berry-launcher\n"
                  "svcmgr: TERMINATED berry-launcher\n"
                  "X86 launcher leases revoked gifts[5]=0 gifts[6]=0 backing=retained\n"
                  "svcmgr: reap berry-launcher code=-9\n"
                  "svcmgr: WM shell detached\n"
                  "svcmgr: reap gui-wmd code=-9\n"
                  "svcmgr: reap gui-inputd code=-9\n"
                  "svcmgr: reap guifbd code=-9\n"
                  "svcmgr: preload rolled back\nX86 init grants revoked\n")
    # The exporter is reaped first (any exit code once the launcher died).
    crash_undo = f"svcmgr: reap {TREE_CLIENT} code=16\n" + crash_undo
    crash_state = _marker_state(live + crash_undo)
    assert crash_state["crash_trigger"] and crash_state["terminated"]
    assert crash_state["lease_revoked"] and crash_state["lease_backing_retained"]
    assert crash_state["wm_detached"] and crash_state["rollback"]
    for missing in face.splitlines():
        assert not _marker_state(negotiated + face.replace(missing, ""))["ps2_input_poll"]
    for old, new in (("71800000", "71400000"), ("4096000", "4096"), ("rw-nx", "rwx"),
                     ("slot=1", "slot=0"), ("22222222", "11111111"), ("ns=200", "ns=50"),
                     ("ns=300", "ns=150"), ("DEV_KEYBOARD", "DEV_POINTER")):
        assert not _marker_state(negotiated + face.replace(old, new))["ps2_input_poll"]
    for boundary in ("X86 bsh pages ready", "svcmgr: reap berry-launcher code=-9"):
        assert not _marker_state(negotiated + boundary + "\n" + face)["boot_present"]
    for dropped in (policy, "effects=2", "WM shell attached", "LAUNCH v=1", "gifts=5", "id=2",
                    "table subscribed", "PANEL ok", "1280x800", "consumer=guifbd", "consumer=gui-wmd"):
        assert not _marker_state(negotiated.replace(dropped, "", 1))["negotiation"], dropped
    assert not _marker_state("X86 bsh pages ready\n" + negotiated)["negotiation"]
    tree = "LAUNCH ok\nlauncher: SEMTREE 0 " + "ab" * 52 + "\nlauncher: SEMTREE end n=1 p=1\n"
    assert _marker_state(tree)["semtree"] and _marker_state(tree)["launcher_start"]
    assert not _marker_state(tree.replace("n=1", "n=2"))["semtree"]
    assert not _marker_state("X86 bsh pages ready\n" + tree)["launcher_start"]
    # 12.9h signed route: three read receipts, the refused tampered TextEdit,
    # the untouched readback and a zero reap are one ordered chain.
    reads = ("LAUNCH ok\neco: tq seq=1 tree=1 frame=2 entries=18\n"
             "eco: tq seq=2 small required=936 unchanged\n"
             "eco: tq seq=3 tree=2 frame=4 entries=18\n")
    refused = ("launcher: tte mode=2 node=214 SignatureRequired\n"
               "eco: tte node=214 status=signature-required\n"
               "eco: tq seq=5 tree=3 frame=6 entries=18\n"
               "eco: tte input=214 p0=unchanged bytes=0->0\n")
    tail = TREE_DONE + "\nsvcmgr: reap berryctl code=0\n"
    full = _marker_state(reads + refused + tail)
    assert full["tree_export"] and full["signature_refused"] and full["semtree"]
    assert full["tree_client_reap_code"] == 0 and full["tree_client_done"]
    export_only = _marker_state(reads + TREE_DONE + "\nsvcmgr: reap berryctl code=0\n")
    assert export_only["tree_export"] and not export_only["signature_refused"] and not export_only["semtree"]
    for old, new in (("required=936", "required=935"), ("seq=3 tree=2", "seq=3 tree=1"),
                     ("entries=18\nlauncher: tte", "entries=17\nlauncher: tte"),
                     ("seq=5 tree=3 frame=6 entries=18", "seq=5 tree=3 frame=6 entries=17"),
                     ("SignatureRequired", "Ok"), ("bytes=0->0", "bytes=0->1"),
                     ("code=0\n", "code=1\n"), ("rounds=5", "rounds=3"),
                     ("seq=2 small required=936 unchanged\n", "")):
        broken = _marker_state((reads + refused + tail).replace(old, new))
        assert not broken["semtree"], (old, new)
    reordered = (reads.split("eco: tq seq=3")[0] + TREE_DONE + "\neco: tq seq=3"
                 + (reads + refused + tail).split("eco: tq seq=3", 1)[1])
    assert not _marker_state(reordered)["tree_export"], "done before the last read"
    undo = f"svcmgr: reap {TREE_CLIENT} code=0\n" + "".join(
        f"svcmgr: reap {name} code=-9\n" for name in reversed(GUI_CHILDREN))
    undo += "svcmgr: preload rolled back\nX86 init grants revoked\n"
    assert _marker_state(undo)["rollback"]
    assert not _marker_state("\n".join(undo.splitlines()[1:]))["rollback"], "exporter reap leads the undo"
    assert not _marker_state(undo.replace("gui-inputd", "gui-wmd"))["rollback"]
    assert not _marker_state(undo.replace("grants revoked", ""))["rollback"]
    with tempfile.TemporaryDirectory(prefix="berry-x86-desktop-smoke-") as td:
        frame = Path(td) / "frame.ppm"
        frame.write_bytes(b"P6\n2 2\n255\n" + b"\x01\x02\x03" * 4)
        assert not _frame_nonblank(frame)
        frame.write_bytes(_read(frame)[:-1] + b"\x04")
        assert _frame_nonblank(frame)
        assert _boot_rgb(frame, "svcmgr: GOP fbinfo 2x2 stride=8 fmt=1")
        assert not _boot_rgb(frame, "svcmgr: GOP fbinfo 3x2 stride=12 fmt=1")
        frame.write_bytes(_read(frame)[:-1])
        assert not _frame_nonblank(frame)
    print("smoke-x86-desktop: self-test ok")
    return 0


def _receipt(out: Path, artifact: dict) -> dict:
    serial = _read(out / "serial.log")
    text = serial.decode("utf-8", "replace").replace("\r\n", "\n")
    state = _marker_state(text)
    state["serial_sha256"] = hashlib.sha256(serial).hexdigest()
    frame = out / "frame.ppm"
    state["frame_nonblank"] = _frame_nonblank(frame)
    state["frame_sha256"] = hashlib.sha256(_read(frame)).hexdigest() if frame.is_file() else None
    face = out / "boot.ppm"
    state["boot_sha256"] = hashlib.sha256(_read(face)).hexdigest() if face.is_file() else None
    state["boot_rgb"] = _boot_rgb(face, state["gop_vmo"])
    state["boot_pixels"] = state["boot_present"] and state["boot_rgb"] == state["expected_rgb"]
    # 12.9f: one QMP screendump right after the serial "LAUNCH ok" (first client
    # FRAME_CALLBACK) — the launcher is the only writer at that point.
    launch = out / "launch.ppm"
    state["launch_sha256"] = hashlib.sha256(_read(launch)).hexdigest() if launch.is_file() else None
    state["launch_nonblank"] = _frame_nonblank(launch)
    state["ps2_shell_roundtrip"] = bool(re.search(r"bsh> echo ([0-9a-f]{12})\n\1\nbsh> ", text))
    state.update(artifact)
    crash_markers = (state["crash_trigger"] or state["terminated"] or state["lease_revoked"])
    state["debug_gate_negative"] = (
        "PASS" if state["debug_selector"] and not state["crash_debug"] and not crash_markers
        and state["debug_baseline"]
        else "NOT_RUN" if not state["debug_selector"] or state["crash_debug"] else "FAIL"
    )
    # A nonblank post-rollback console is not a launcher frame. The supervisor
    # leg independently proves the bounded failure path whenever the launcher
    # really dies (12.9e: vmo create; 12.9f: any exit), not a working desktop.
    diag = state["ready_diag"]
    gap = state["frame_vmo_gap"]
    failed_preload = (state["negotiation"] and state["closed_one"] and state["rollback"] and state["wm_detached"]
                      and state["shell_restored"] and state["shell_ipc"] and state["ps2_shell_roundtrip"]
                      and state["input_source"] and not state["launcher_start"]
                      and all(c["reap_code"] == -9 for c in state["gui_children"].values())
                      and diag.get("state") == "UNREADY" and diag.get("target") == "vblk"
                      and diag.get("policy") == "required" and diag.get("form") == "desktop")
    crash_recovery = (state["negotiation"] and state["frame_lease"] and state["launcher_start"]
                      and state["crash_debug"] and state["crash_trigger"] and state["terminated"]
                      and state["closed_one"] and state["rollback"] and state["wm_detached"]
                      and state["lease_revoked"] and state["lease_backing_retained"]
                      and state["shell_restored"] and state["shell_ipc"] and state["ps2_shell_roundtrip"]
                      and state["input_source"]
                      and all(c["reap_code"] == -9 for c in state["gui_children"].values())
                      and diag.get("state") == "UNREADY" and diag.get("target") == "vblk"
                      and diag.get("policy") == "required" and diag.get("form") == "desktop")
    proven = (state["negotiation"] and state["frame_lease"] and state["launcher_start"] and state["semtree"]
              and state["launch_nonblank"] and not gap
              and state["frame_source"] and state["input_service"] and state["frame_nonblank"]
              and not state["rollback"] and not state["shell_restored"])
    state["launcher_frame"] = bool(proven)
    # 12.9f: with the lease the launcher lives through the bounded boot probe,
    # which still tears the cohort down in reverse order (closed=0, every child
    # reaped -9). That is the probe's design, not a failure path nor steady state.
    teardown_live = (state["negotiation"] and state["launcher_start"] and state["rollback"] and state["wm_detached"]
                     and state["shell_restored"] and state["shell_ipc"] and state["ps2_shell_roundtrip"]
                     and state["input_source"] and not state["closed_one"]
                     and all(c["reap_code"] == -9 for c in state["gui_children"].values())
                     and diag.get("state") == "UNREADY" and diag.get("target") == "vblk")
    state["bounded_teardown"] = bool(teardown_live)
    state["client_present"] = bool(state["negotiation"] and state["frame_lease"] and state["client_frame"]
                                   and state["launcher_start"] and state["launch_nonblank"])
    reasons = []
    if not state["ps2_input_poll"]:
        reasons.append("No PS/2 DEV_KEYBOARD response to init INPUT_POLL")
    if not state["boot_pixels"]:
        reasons.append("No matched pre-rollback GOP boot frame")
    if gap:
        reasons.append(f"{VMO_FAILURE}: the launcher fell back to the raw VMO path (lease not granted), "
                       "no client FRAME_CALLBACK or LAUNCH ok")
    if not state["frame_lease"]:
        reasons.append(f"Launcher did not bootstrap with the two-frame lease ({LAUNCHER_GIFTS})")
    if not state["client_present"]:
        reasons.append("No guifbd-presented launcher frame before LAUNCH ok, or blank launch screendump")
    if not state["semtree"]:
        reasons.append("Signed TREE_QUERY export not proven (seq 1/2/3 receipts, done marker, zero reap)")
    if not state["signature_refused"]:
        reasons.append("Tampered TextEdit refusal with unchanged P0 readback not proven")
    if state["shell_restored"]:
        reasons.append("Post-rollback QMP frame belongs to bsh, not launcher")
    if state["bounded_teardown"]:
        reasons.append("Bounded boot probe tore down the live cohort; steady state is not proven on this port")
    return dict(schema=SCHEMA, status="PASS" if proven else "NOT_PROVEN", runtime="OVMF/q35/TCG",
                crash_debug=bool(state["crash_debug"]), debug_selector=bool(state["debug_selector"]),
                debug_gate_negative=state["debug_gate_negative"],
                tier_wm="PASS" if state["negotiation"] else "NOT_PROVEN", reasons=reasons,
                frame_present="PASS" if state["boot_pixels"] else "NOT_PROVEN",
                input_bridge="PASS" if state["ps2_input_poll"] and state["input_source"] else "NOT_PROVEN",
                supervisor_rollback=(NEGATIVE_ROLLBACK if state["debug_gate_negative"] == "PASS"
                                     else "PASS" if failed_preload or crash_recovery else "NOT_PROVEN"),
                bounded_teardown="PASS" if teardown_live else "NOT_PROVEN",
                client_frame="PASS" if state["client_present"] else "NOT_PROVEN", evidence=state,
                semtree="PASS" if state["semtree"] else "NOT_PROVEN",
                signature_refused="PASS" if state["signature_refused"] else "NOT_PROVEN",
                not_proven=[key for key in ("four_bootstraps", "frame_source", "tier_receipt", "wm_client_accepted",
                                            "frame_vmar", "boot_present", "boot_pixels", "ps2_input_poll",
                                            "negotiation", "input_service", "frame_lease", "client_frame",
                                            "launcher_start", "bounded_teardown", "client_present",
                                             "semtree", "tree_export", "signature_refused",
                                             "frame_nonblank", "launcher_frame", "crash_trigger",
                                             "terminated", "lease_revoked", "lease_backing_retained")
                             if not state[key]])


def _verify(out: Path, image: Path) -> int:
    data = json.loads(_read(out / "receipt.json"))
    artifact = _artifact(image, bool(data.get("crash_debug")))
    artifact["debug_selector"] = bool(data.get("debug_selector"))
    if data != _receipt(out, artifact):
        raise SmokeError("回执与盘内清单、串口或截屏不匹配")
    print(f"smoke-x86-desktop: {data['status']} tier_wm={data['tier_wm']} supervisor_rollback={data['supervisor_rollback']} "
          f"frame_present={data['frame_present']} input_bridge={data['input_bridge']} "
          f"client_frame={data['client_frame']} bounded_teardown={data['bounded_teardown']}")
    return 0


def _run(args: argparse.Namespace) -> int:
    out = Path(args.output).resolve()
    out.mkdir(parents=True, exist_ok=True)
    image = args.image
    if not image.is_file():
        raise SmokeError(f"镜像不存在: {image}（先 just image-product x86-desktop）")
    artifact = _artifact(image, args.crash_debug)
    artifact["debug_selector"] = bool(args.crash_debug or args.negative_debug)
    code = _firmware(args.ovmf_code or os.environ.get("OVMF_CODE"), FIRMWARE_CODE_NAMES)
    vars_src = _firmware(args.ovmf_vars or os.environ.get("OVMF_VARS"), FIRMWARE_VARS_NAMES)
    if code is None or vars_src is None:
        raise SmokeError("OVMF_CODE/OVMF_VARS 缺席；未运行 QEMU（NOT_RUN: firmware missing）")
    var_copy = out / "OVMF_VARS.fd"
    shutil.copyfile(vars_src, var_copy)
    serial_path = out / "serial.log"
    frame_path = out / "frame.ppm"
    boot_path = out / "boot.ppm"
    launch_path = out / "launch.ppm"
    qmp_path = out / "qmp.sock"
    for path in (serial_path, frame_path, boot_path, launch_path, out / "receipt.json"):
        path.unlink(missing_ok=True)
    qemu = os.environ.get("QEMU", "qemu-system-x86_64")
    if shutil.which(qemu) is None:
        raise SmokeError("QEMU 缺席（NOT_RUN: qemu-system-x86_64 missing）")
    cmd = [qemu, "-machine", "q35", "-accel", "tcg", "-m", "256M", "-no-reboot",
           "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
           "-drive", f"if=pflash,format=raw,file={var_copy}",
           "-drive", f"format=raw,file={image},if=virtio,readonly=on",
           "-display", "none", "-device", "VGA,vgamem_mb=16",
           "-serial", f"file:{serial_path}",
           "-qmp", f"unix:{qmp_path},server=on,wait=off"]
    if args.crash_debug or args.negative_debug:
        cmd += ["-fw_cfg", "name=opt/berry/debug-gift,string=1",
                "-fw_cfg", "name=opt/berry/build-type,string=userdebug"]
    started = time.monotonic()
    proc = subprocess.Popen(cmd, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    await_captured = False
    try:
        deadline = started + args.timeout
        while time.monotonic() < deadline:
            serial = serial_path.read_bytes() if serial_path.is_file() else b""
            if (AWAIT_INPUT.encode() in serial and not await_captured
                    and b"svcmgr: reap " not in serial and b"X86 bsh pages ready" not in serial):
                await_captured = True  # the fallback face supersedes the splash capture
                GOP["qmp_session"](qmp_path, lambda req: req("screendump", {"filename": str(boot_path)}))
                if not args.no_enter and b"svcmgr: reap " not in serial_path.read_bytes():
                    GOP["send_keyboard"](qmp_path, b"")  # one real Return, no sentinel
            # 12.9f: first client FRAME_CALLBACK reached the launcher — capture
            # the frame while it is the only writer (no sentinel involved).
            # The splash reply is echoed before the launcher spawn; capture the
            # boot face then so frame_present is observable with a live launcher.
            if b"svcmgr: boot frame presented seq=1" in serial and not boot_path.exists():
                GOP["qmp_session"](qmp_path, lambda req: req("screendump", {"filename": str(boot_path)}))
            if b"LAUNCH ok" in serial and not launch_path.exists():
                GOP["qmp_session"](qmp_path, lambda req: req("screendump", {"filename": str(launch_path)}))
            if b"bsh> " in serial:
                challenge = secrets.token_hex(6).encode()
                GOP["send_keyboard"](qmp_path, b"echo " + challenge)
                while time.monotonic() < deadline and not serial_path.read_bytes().endswith(b"\nbsh> "):
                    time.sleep(0.05)
                break
            if b"launcher: SEMTREE end " in serial and b"LAUNCH ok" in serial:
                break
            if proc.poll() is not None:
                raise SmokeError(f"QEMU exited before evidence: {proc.communicate()[1]!r}")
            time.sleep(0.2)
        if qmp_path.exists():
            GOP["qmp_session"](qmp_path, lambda req: req("screendump", {"filename": str(frame_path)}))
    finally:
        if qmp_path.exists():
            try:
                GOP["qmp_session"](qmp_path, lambda req: req("quit", {}))
            except (OSError, ValueError):
                proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
    receipt = _receipt(out, artifact)
    (out / "receipt.json").write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"smoke-x86-desktop: {receipt['status']} tier_wm={receipt['tier_wm']} "
          f"supervisor_rollback={receipt['supervisor_rollback']} frame_present={receipt['frame_present']} "
          f"input_bridge={receipt['input_bridge']} client_frame={receipt['client_frame']} "
          f"bounded_teardown={receipt['bounded_teardown']} ({out})")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--verify", metavar="OUT")
    parser.add_argument("--output", default="out/logs/x86-desktop")
    parser.add_argument("--image")
    parser.add_argument("--ovmf-code")
    parser.add_argument("--ovmf-vars")
    # 12.9h: the signed exporter needs five presented frames under TCG and the
    # boot probe is guest-time bounded (12 s); the shell must still come back.
    parser.add_argument("--timeout", type=float, default=45.0)
    parser.add_argument("--no-enter", action="store_true", help="negative control: let the fallback time out")
    parser.add_argument("--crash-debug", action="store_true",
                        help="non-production fixture: trigger launcher termination after LAUNCH ok")
    parser.add_argument("--negative-debug", action="store_true",
                        help="negative control: pass UserDebug fw_cfg to a production image without marker")
    args = parser.parse_args(argv)
    if args.self_test:
        return _self_test()
    args.image = Path(args.image or os.environ.get("X86_DESKTOP_IMAGE", DEFAULT_IMAGE)).resolve()
    if args.verify:
        return _verify(Path(args.verify), args.image)
    return _run(args)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (SmokeError, FilterError, LedgerError, OSError, ValueError) as exc:
        print(f"smoke-x86-desktop: FAIL: {exc}", file=sys.stderr)
        raise SystemExit(1)
