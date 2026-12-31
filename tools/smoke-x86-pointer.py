#!/usr/bin/env python3
"""OVMF/TCG smoke for the x86 PS/2 AUX pointer bridge.

The default x86 desktop topology keeps QEMU's i8042 mouse and injects QMP
relative motion/button events.  Two receipts are kept apart:

* ``pointer_bridge`` — kernel→inputd proof only.  PASS requires *well-formed*
  ``gui-inputd: ps2 aux dx=.. dy=.. buttons=..`` lines that all appear after
  the serial offset captured immediately before the QMP write (after
  ``LAUNCH ok``) and a successful batch that carries
  motion in the injected direction on both axes.  It never needs a UI action.
* ``ui_action`` — a launcher open receipt after motion and a left down/up
  sequence in the observed AUX stream. Without that sequence it stays
  ``NOT_PROVEN``; the QMP command itself is not UI evidence and no UI action is
  forged on the host.

Negative controls: an un-injected boot, a QMP failure, a guest that exits
early, malformed aux lines and pre-boundary aux lines all yield
``pointer_bridge=NOT_PROVEN``.  ``--verify`` recomputes the verdict offline
from ``serial.log`` + ``receipt.json`` (no QEMU) and optionally re-hashes the
image the receipt is bound to.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import runpy
import secrets
import socket
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_IMAGE = ROOT / "out/products/x86-desktop/berryos-x86-desktop.img"
CODE_NAMES = ("edk2-x86_64-code.fd", "OVMF_CODE.fd", "OVMF_CODE_4M.fd")
VARS_NAMES = ("edk2-i386-vars.fd", "OVMF_VARS.fd", "OVMF_VARS_4M.fd")
GOP = runpy.run_path(str(ROOT / "tools/smoke-berrydump-x86.py"))
DESKTOP = runpy.run_path(str(ROOT / "tools/smoke-x86-desktop.py"))

SCHEMA = "berry.x86-pointer.v2"
RUNTIME = "OVMF/q35/TCG"
TOPOLOGY = ("qemu-system-x86_64 q35 tcg 256M pflash(OVMF code+vars copy) "
             "virtio-blk-pci(image, readonly) -device VGA,vgamem_mb=16 -serial file -qmp unix")
TRANSPORT = "QMP input-send-event rel + btn (i8042 PS2 mouse)"
EVIDENCE = "qmp-injection+serial"
LOG, RECORD = "serial.log", "receipt.json"
BOOT_MARK = "LAUNCH ok"
AUX_PREFIX = "gui-inputd: ps2 aux "
AUX_RE = re.compile(r"^gui-inputd: ps2 aux dx=(-?[0-9]{1,3}) dy=(-?[0-9]{1,3}) buttons=([0-7])$")
ACTION_RE = re.compile(r"^launcher: open (?:cut|zoom) app=[A-Za-z0-9._-]+ ")
SETTLE_S = 3.0  # post-injection drain window before the guest is asked to quit
RECEIPT_KEYS = frozenset({
    "schema", "runtime", "topology", "transport", "qemu", "injected", "error", "image_sha256",
    "image_size", "serial_sha256", "injection_offset", "events", "evidence", "not_proven", "pointer_bridge", "ui_action",
    "aux_packets", "malformed_aux", "aux_before_boundary", "ui_actions", "directional_motion", "reasons",
})

# 4.17 is a separate, explicitly gated session.  The default v2 receipt and
# one-batch injection above stay byte-for-byte compatible; this second schema
# records three independently written QMP phases and the COM1 stop/return path.
PERSISTENT_SCHEMA = "berry.x86-pointer-persistent.v1"
PERSISTENT_RUNTIME = "OVMF/q35/TCG"
PERSISTENT_TOPOLOGY = ("qemu-system-x86_64 q35 tcg 256M pflash(OVMF code+vars copy) "
                       "virtio-blk-pci(image, readonly) -device VGA,vgamem_mb=16 "
                       "-serial socket(COM1 duplex) -qmp unix")
PERSISTENT_TRANSPORT = "QMP input-send-event rel + btn split (i8042 PS2 mouse)"
PERSISTENT_EVIDENCE = "qmp-injection+serial+launcher-pointer-frame+com1-stop"
PERSISTENT_MARKER = "etc/x86-desktop-persistent"
PERSISTENT_MARKER_BYTES = b"BerryOS x86 desktop persistent session v1\n"
SESSION_BEGIN = "svcmgr: desktop session persistent gen=1"
SESSION_READY = "svcmgr: desktop READY keyboard=launcher"
STOP_REQUESTED = "X86 desktop stop requested"
STOP_ACCEPTED = "svcmgr: desktop stop accepted"
STOP_LINE_RE = re.compile(r"^svcmgr: desktop stop residue=0 stale=17/17$")
STOP_COMMAND = b"desktop-stop\n"
STOP_TRANSPORT = "COM1 socket chardev"
FRAME_RE = re.compile(
    r"^launcher: on_pointer_frame phase=(down|up) x=([0-9]+) y=([0-9]+) buttons=([0-7])$")
PERSISTENT_KEYS = frozenset({
    "schema", "runtime", "topology", "transport", "qemu", "injected", "error", "image_sha256",
    "image_size", "serial_sha256", "injection_offsets", "events", "stop_sent", "stop_transport", "shell_sent",
    "evidence", "not_proven", "pointer_bridge", "pointer_frame", "ui_action", "desktop_ready",
    "stop_control", "reverse_teardown", "console_restored", "aux_packets", "pointer_frames",
    "malformed_aux", "aux_before_boundary", "frame_before_boundary", "directional_motion", "reasons",
    "status", "shell_token", "session_persistent", "control_page",
})


def _firmware(value: str | None, names: tuple[str, ...]) -> Path | None:
    if value:
        p = Path(value)
        return p if p.is_file() else None
    for root in (Path("/opt/homebrew/share/qemu"), Path("/usr/local/share/qemu"),
                 Path("/usr/share/OVMF"), Path("/usr/share/edk2")):
        for name in names:
            p = root / name
            if p.is_file():
                return p
    return None


def _sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _normalise(serial: str) -> list[str]:
    return serial.replace("\r\n", "\n").replace("\r", "\n").split("\n")


def pointer_events() -> list[dict]:
    # Start from the relative pump's center and walk toward the first desktop
    # grid cell.  Values stay within an 8-bit PS/2 motion report per command.
    events: list[dict] = []
    for _ in range(3):
        events.extend([
            {"type": "rel", "data": {"axis": "x", "value": -64}},
            {"type": "rel", "data": {"axis": "y", "value": -32}},
        ])
    events.append({"type": "btn", "data": {"down": True, "button": "left"}})
    events.append({"type": "btn", "data": {"down": False, "button": "left"}})
    return events


def injected_axes(events: list[dict]) -> tuple[set[str], set[str]]:
    """(axes with negative rel motion, axes with positive rel motion) in the batch."""
    neg, pos = set(), set()
    for e in events:
        if e["type"] == "rel":
            (neg if e["data"]["value"] < 0 else pos).add(e["data"]["axis"])
    return neg, pos


def inject(qmp: Path, serial_path: Path) -> int:
    # One QMP command keeps the short boot-probe window from being consumed by
    # per-event monitor handshakes; QEMU still emits individual i8042 reports.
    offset = 0

    def send(request):
        nonlocal offset
        offset = serial_path.stat().st_size
        request("input-send-event", {"events": pointer_events()})

    GOP["qmp_session"](qmp, send)
    return offset


def parse_aux(line: str) -> tuple[int, int, int] | None:
    """Strict aux receipt: full-line match, integer fields, defined button bits only."""
    m = AUX_RE.match(line)
    if not m:
        return None
    dx, dy, buttons = map(int, m.groups())
    # Both are signed 9-bit displacements; inputd negates the Y component.
    if not (-256 <= dx <= 255 and -255 <= dy <= 256):
        return None
    return dx, dy, buttons


def judge(serial: str, injected: bool, error: str | None, events: list[dict], *, boundary: int | None = None) -> dict:
    """Pure verdict from the serial text + injection state (shared by --verify).

    The QMP callback anchors a prefix of complete or partial serial lines.
    A line already in progress before injection cannot prove delivery.
    Pure text fixtures may use the end of LAUNCH as the boundary.
    """
    lines = _normalise(serial)
    launch_idx = next((i for i, l in enumerate(lines) if l == BOOT_MARK), None)
    if boundary is None:
        boundary = launch_idx + 1 if launch_idx is not None else len(lines)
    pre_aux = sum(1 for l in lines[:boundary] if l.startswith(AUX_PREFIX))
    aux_packets: list[dict] = []
    malformed: list[str] = []
    action_lines: list[str] = []
    moved_x = moved_y = pressed = released = False
    if launch_idx is not None and launch_idx < boundary:
        for l in lines[boundary:]:
            if l.startswith(("svcmgr: preload unready", "svcmgr: reap gui-inputd ", "X86 bsh pages ready")):
                break
            if l.startswith(AUX_PREFIX):
                parsed = parse_aux(l)
                if parsed is None:
                    malformed.append(l)
                else:
                    aux_packets.append({"dx": parsed[0], "dy": parsed[1], "buttons": parsed[2]})
                    moved_x |= parsed[0] < 0
                    moved_y |= parsed[1] < 0
                    pressed |= moved_x and moved_y and parsed[2] == 1
                    released |= pressed and parsed[2] == 0
            elif released and ACTION_RE.match(l):
                action_lines.append(l)
    reasons: list[str] = []
    if error:
        reasons.append(f"error: {error}")
    if not injected:
        reasons.append("no injection: " + ("boot never reached LAUNCH ok" if launch_idx is None else "injection not sent"))
    if launch_idx is None:
        reasons.append("no LAUNCH ok in serial")
    else:
        if pre_aux:
            reasons.append(f"{pre_aux} aux line(s) before QMP injection are not evidence")
        if malformed:
            reasons.append(f"{len(malformed)} malformed aux line(s)")
        if injected and not error and not aux_packets:
            reasons.append("no gui-inputd PS2 AUX receipt after injection before timeout")
    # Directional motion: the guest must report the injected sign on each axis
    # the batch moved.  A btn-only packet (dx=dy=0) does not satisfy this.
    neg, pos = injected_axes(events)
    motion_ok = bool(aux_packets) and all(p["buttons"] in (0, 1) for p in aux_packets)
    for axis in ("x", "y"):
        sign = -1 if axis in neg else 1 if axis in pos else 0
        if sign and (not any(sign * p[f"d{axis}"] > 0 for p in aux_packets)
                     or any(sign * p[f"d{axis}"] < 0 for p in aux_packets)):
            motion_ok = False
    if aux_packets and not motion_ok:
        reasons.append("aux receipts carry no motion in the injected direction on both axes")
    bridge = "PASS" if (injected and error is None and lines.count(BOOT_MARK) == 1 and aux_packets
                        and motion_ok and not pre_aux and not malformed) else "NOT_PROVEN"
    ui = "PASS" if (bridge == "PASS" and action_lines) else "NOT_PROVEN"
    if bridge == "PASS" and not action_lines:
        reasons.append("ui_action: no launcher click receipt after injection (kernel→inputd only)")
    return {
        "pointer_bridge": bridge,
        "ui_action": ui,
        "aux_packets": aux_packets,
        "malformed_aux": malformed,
        "aux_before_boundary": pre_aux,
        "ui_actions": action_lines,
        "directional_motion": motion_ok if aux_packets else None,
        "reasons": reasons,
    }


def _boundary(serial: bytes, offset: int | None, injected: bool) -> int:
    if not injected and offset is None:
        return 0
    if not injected or type(offset) is not int or not 0 < offset <= len(serial):
        raise ValueError("invalid injection offset")
    prefix = serial[:offset].replace(b"\r\n", b"\n").replace(b"\r", b"\n")
    if BOOT_MARK.encode() not in prefix.split(b"\n")[:-1]:
        raise ValueError("no complete launch at injection offset")
    return prefix.count(b"\n") + int(not prefix.endswith(b"\n"))


def persistent_events() -> list[dict]:
    """Three independent QMP writes used by the 4.17 pointer leg."""
    return [
        {"phase": "motion", "events": [
            {"type": "rel", "data": {"axis": "x", "value": -64}},
            {"type": "rel", "data": {"axis": "y", "value": -32}},
        ]},
        {"phase": "left-down", "events": [
            {"type": "btn", "data": {"down": True, "button": "left"}},
        ]},
        {"phase": "left-up", "events": [
            {"type": "btn", "data": {"down": False, "button": "left"}},
        ]},
    ]


def _persistent_boundary(serial: bytes, offset: object, marker: str) -> int:
    """Return the first complete line after an independently captured write offset."""
    if type(offset) is not int or not 0 < offset <= len(serial):
        raise ValueError("invalid persistent injection offset")
    prefix = serial[:offset].replace(b"\r\n", b"\n").replace(b"\r", b"\n")
    if not prefix.endswith(b"\n"):
        raise ValueError("persistent injection offset splits a serial line")
    complete = prefix.decode("utf-8", "replace").split("\n")[:-1]
    if marker not in complete:
        raise ValueError(f"no complete {marker!r} before persistent injection")
    return len(complete)


def _persistent_marker(image: Path) -> dict:
    """Bind the persistent leg to the exact 4.17 marker+desktop product disk."""
    try:
        artifact = DESKTOP["_artifact"](image, False, False, True)
    except (KeyError, OSError, ValueError, RuntimeError, DESKTOP['FilterError'], DESKTOP['LedgerError']) as exc:
        raise ValueError(f"persistent image inspection failed: {exc}") from None
    if not artifact.get("session_persistent"):
        raise ValueError(f"persistent marker missing: {PERSISTENT_MARKER}")
    return artifact


def persistent_judge(serial: str, injected: bool, error: str | None,
                     offsets: dict, stop_sent: bool, shell_sent: bool, token: str) -> dict:
    """Strict offline verdict for the marker+UserDebug q35 persistent session."""
    lines = _normalise(serial)
    reasons: list[str] = []
    begin = [i for i, line in enumerate(lines) if line == SESSION_BEGIN]
    ready = [i for i, line in enumerate(lines) if line == SESSION_READY]
    launch = [i for i, line in enumerate(lines) if line == BOOT_MARK]
    stop_requested = [i for i, line in enumerate(lines) if line == STOP_REQUESTED]
    stop_accepted = [i for i, line in enumerate(lines) if line == STOP_ACCEPTED]
    stop_done = [i for i, line in enumerate(lines) if STOP_LINE_RE.fullmatch(line)]
    bounds: dict[str, int] = {}
    try:
        candidate: dict[str, int] = {}
        for name in ("motion", "down", "up", "stop"):
            candidate[name] = _persistent_boundary(serial.encode("utf-8", "surrogateescape"), offsets.get(name), SESSION_READY)
        if not (candidate["motion"] < candidate["down"] < candidate["up"] < candidate["stop"]):
            raise ValueError("persistent phase offsets are not strictly increasing")
        bounds = candidate
    except (TypeError, ValueError) as exc:
        reasons.append(str(exc))

    # Map byte boundaries through the same normalised line model used by the
    # receipt.  A malformed offset leaves all phase windows empty (fail closed).
    if bounds:
        motion_b, down_b, up_b, stop_b = (bounds[k] for k in ("motion", "down", "up", "stop"))
    else:
        motion_b = down_b = up_b = stop_b = len(lines)
    active = lines[motion_b:stop_b]
    aux_before = sum(line.startswith(AUX_PREFIX) for line in lines[:motion_b])
    frame_before = sum(line.startswith("launcher: on_pointer_frame ") for line in lines[:motion_b])
    malformed: list[str] = []
    aux_packets: list[dict] = []
    aux_ranges: dict[str, list[dict]] = {"motion": [], "down": [], "up": []}
    for index, line in enumerate(active, motion_b):
        if not line.startswith(AUX_PREFIX):
            continue
        parsed = parse_aux(line)
        if parsed is None:
            malformed.append(line)
            continue
        packet = {"dx": parsed[0], "dy": parsed[1], "buttons": parsed[2]}
        aux_packets.append(packet)
        if index < down_b:
            aux_ranges["motion"].append(packet)
        elif index < up_b:
            aux_ranges["down"].append(packet)
        else:
            aux_ranges["up"].append(packet)
    malformed_frames: list[str] = []
    pointer_frames: list[dict] = []
    frame_positions = []
    for index, line in enumerate(active, motion_b):
        if not line.startswith("launcher: on_pointer_frame "):
            continue
        match = FRAME_RE.fullmatch(line)
        if match is None:
            malformed_frames.append(line)
            continue
        frame = {"phase": match[1], "x": int(match[2]), "y": int(match[3]), "buttons": int(match[4])}
        pointer_frames.append(frame)
        frame_positions.append(index)

    directional_motion = aux_ranges["motion"] == [{"dx": -64, "dy": -32, "buttons": 0}]
    aux_ok = (directional_motion and not malformed
              and aux_ranges["down"] == [{"dx": 0, "dy": 0, "buttons": 1}]
              and aux_ranges["up"] == [{"dx": 0, "dy": 0, "buttons": 0}])
    # A press or release in another injection window, even next to a valid
    # pair, is not the requested click. There is no intervening motion.
    aux_positions = [i for i in range(motion_b, stop_b) if lines[i].startswith(AUX_PREFIX)]
    pointer_frame = (aux_ok and not malformed_frames and len(pointer_frames) == 2
                     and down_b <= aux_positions[1] < frame_positions[0] < up_b
                     <= aux_positions[2] < frame_positions[1] < stop_b
                     and [(f['phase'], f['buttons']) for f in pointer_frames] == [('down', 1), ('up', 0)]
                     and all(pointer_frames[0][k] == pointer_frames[1][k] for k in ('x', 'y')))

    desktop_ready = (len(begin) == len(ready) == len(launch) == 1
                     and begin[0] < launch[0] < ready[0] < motion_b)
    if len(begin) != 1 or len(ready) != 1:
        reasons.append("4.17 persistent session did not emit exactly one begin and READY")
    if len(launch) != 1:
        reasons.append("serial must contain exactly one LAUNCH ok")
    if not desktop_ready:
        reasons.append("READY is not before the first split pointer QMP write")
    if aux_before:
        reasons.append(f"{aux_before} aux line(s) before persistent motion boundary are not evidence")
    if frame_before:
        reasons.append(f"{frame_before} launcher pointer frame(s) before persistent motion boundary are not evidence")
    if malformed:
        reasons.append(f"{len(malformed)} malformed aux line(s) in persistent phase")
    if malformed_frames:
        reasons.append(f"{len(malformed_frames)} malformed launcher pointer frame(s)")
    if not directional_motion:
        reasons.append("persistent motion did not produce a negative x/y AUX receipt")
    if not aux_ranges["down"] or not any(packet["buttons"] == 1 for packet in aux_ranges["down"]):
        reasons.append("left-down has no received inputd buttons=1 receipt")
    if not aux_ranges["up"] or not any(packet["buttons"] == 0 for packet in aux_ranges["up"]):
        reasons.append("left-up has no received inputd buttons=0 receipt")
    if not pointer_frame:
        reasons.append("launcher on_pointer_frame down/up evidence is absent or out of order")

    stop_order = False
    stop_receipt: dict = {}
    if len(stop_requested) != 1 or len(stop_accepted) != 1 or len(stop_done) != 1:
        reasons.append("COM1 stop lacks one requested, accepted and residue=0 receipt")
    elif not (stop_b <= stop_requested[0] < stop_accepted[0] < stop_done[0]):
        reasons.append("COM1 stop receipts are out of order")
    else:
        stop_segment = lines[stop_accepted[0]:stop_done[0] + 1]
        stop_receipt = DESKTOP["_stop_receipt"](stop_segment)
        stop_order = bool(stop_receipt.get("ordered"))
        if not stop_order:
            reasons.append("4.13 reverse teardown receipt is incomplete or out of order")
    stop_control = bool(stop_sent and len(stop_requested) == len(stop_accepted) == len(stop_done) == 1
                        and stop_b <= stop_requested[0] < stop_accepted[0] < stop_done[0])
    if not stop_sent:
        reasons.append("desktop-stop was not written through the COM1 socket")
    normal_serial = serial.replace("\r\n", "\n").replace("\r", "\n")
    control_page = DESKTOP['_control_page'](normal_serial, persistent=True)
    if not control_page['valid']:
        reasons.append('init control loan/erase evidence is not valid')
    console = bool(shell_sent and control_page['valid'] and re.fullmatch('[0-9a-f]{12}', token)
                   and lines.count('X86 bsh pages ready') == 1
                   and lines.index('X86 init grants revoked') < lines.index('X86 bsh pages ready')
                   and f'bsh> echo {token}\n{token}\nbsh> ' in normal_serial.partition('X86 bsh pages ready\n')[2])
    if not console:
        reasons.append("bsh console return echo was not proven after persistent teardown")
    bridge = bool(injected and error is None and desktop_ready and aux_ok and pointer_frame
                  and not aux_before and not frame_before and bounds)
    if error:
        reasons.append(f"error: {error}")
    if not injected:
        reasons.append("persistent pointer phases were not all sent")
    if not bridge:
        reasons.append("persistent pointer bridge is NOT_PROVEN")
    if not stop_order:
        reasons.append("persistent desktop reverse teardown is NOT_PROVEN")
    verdicts = {
        "pointer_bridge": "PASS" if bridge else "NOT_PROVEN",
        "pointer_frame": "PASS" if pointer_frame else "NOT_PROVEN",
        "desktop_ready": "PASS" if desktop_ready else "NOT_PROVEN",
        "stop_control": "PASS" if stop_control else "NOT_PROVEN",
        "reverse_teardown": "PASS" if stop_order else "NOT_PROVEN",
        "console_restored": "PASS" if console else "NOT_PROVEN",
        # No app_cli or launcher-open proof is claimed by this leg.
        "ui_action": "NOT_PROVEN",
    }
    not_proven = [key for key, value in verdicts.items() if value != "PASS"]
    return {
        **verdicts,
        "status": "PASS" if bridge and stop_control and stop_order and console else "NOT_PROVEN",
        "aux_packets": aux_packets,
        "pointer_frames": pointer_frames,
        "malformed_aux": malformed,
        "aux_before_boundary": aux_before,
        "frame_before_boundary": frame_before,
        "directional_motion": directional_motion,
        "stop_receipt": stop_receipt,
        "control_page": control_page,
        "reasons": reasons,
        "not_proven": not_proven,
    }


def build_persistent_receipt(serial: bytes, injected: bool, error: str | None, image_sha: str,
                             image_size: int, qemu: str, offsets: dict, stop_sent: bool,
                             shell_sent: bool, token: str) -> dict:
    verdict = persistent_judge(serial.decode("utf-8", "surrogateescape"), injected, error, offsets,
                               stop_sent, shell_sent, token)
    return {
        "schema": PERSISTENT_SCHEMA,
        "runtime": PERSISTENT_RUNTIME,
        "topology": PERSISTENT_TOPOLOGY,
        "transport": PERSISTENT_TRANSPORT,
        "qemu": qemu,
        "injected": injected,
        "error": error,
        "image_sha256": image_sha,
        "image_size": image_size,
        "serial_sha256": _sha256(serial),
        "injection_offsets": offsets,
        "events": persistent_events(),
        "stop_sent": stop_sent,
        "stop_transport": STOP_TRANSPORT,
        "shell_sent": shell_sent,
        "evidence": PERSISTENT_EVIDENCE,
        "not_proven": verdict["not_proven"],
        "shell_token": token,
        "control_page": verdict['control_page'],
        "session_persistent": True,
        **{key: verdict[key] for key in (
            "status", "pointer_bridge", "pointer_frame", "ui_action", "desktop_ready", "stop_control",
            "reverse_teardown", "console_restored", "aux_packets", "pointer_frames", "malformed_aux",
            "aux_before_boundary", "frame_before_boundary", "directional_motion", "reasons",
        )},
    }


def build_receipt(serial: bytes, injected: bool, error: str | None, image_sha: str,
                  image_size: int, qemu: str, offset: int | None) -> dict:
    verdict = judge(serial.decode("utf-8", "replace"), injected, error, pointer_events(),
                    boundary=_boundary(serial, offset, injected))
    return {
        "schema": SCHEMA,
        "runtime": RUNTIME,
        "topology": TOPOLOGY,
        "transport": TRANSPORT,
        "qemu": qemu,
        "injected": injected,
        "injection_offset": offset,
        "error": error,
        "image_sha256": image_sha,
        "image_size": image_size,
        "serial_sha256": _sha256(serial),
        "events": pointer_events(),
        "evidence": EVIDENCE,
        "not_proven": ["ui_action"] if verdict["ui_action"] != "PASS" else [],
        **verdict,
    }


def verify(out: Path, image: Path | None) -> dict:
    """Offline recomputation: every verdict field must equal a fresh judge() of
    serial.log with the recorded injection/error inputs."""
    if out.is_symlink() or not out.is_dir():
        raise ValueError(f"bad evidence dir: {out}")
    if not {LOG, RECORD} <= {p.name for p in out.iterdir()}:
        raise ValueError("bad evidence set")
    try:
        r = json.loads((out / RECORD).read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        raise ValueError(f"bad receipt json: {exc}") from None
    if not isinstance(r, dict) or set(r) != RECEIPT_KEYS:
        raise ValueError("receipt field set drift")
    if (r["schema"] != SCHEMA or r["runtime"] != RUNTIME or r["topology"] != TOPOLOGY
            or r["transport"] != TRANSPORT or r["evidence"] != EVIDENCE):
        raise ValueError("receipt identity drift")
    if (not isinstance(r["injected"], bool) or not isinstance(r["qemu"], str) or not r["qemu"]
            or not isinstance(r["error"], (str, type(None)))
            or not isinstance(r["image_sha256"], str) or not re.fullmatch(r"[0-9a-f]{64}", r["image_sha256"])
            or not isinstance(r["image_size"], int) or isinstance(r["image_size"], bool) or r["image_size"] <= 0
            or not isinstance(r["reasons"], list) or not all(isinstance(x, str) for x in r["reasons"])):
        raise ValueError("bad receipt scalars")
    serial = (out / LOG).read_bytes()
    if r["serial_sha256"] != _sha256(serial):
        raise ValueError("serial digest drift")
    if r["events"] != pointer_events():
        raise ValueError("event plan drift")
    # The QMP/exit error text is a run-time input the serial log cannot
    # recover; it is recorded verbatim and fed back into judge().
    fresh = judge(serial.decode("utf-8", "replace"), r["injected"], r["error"], r["events"],
                  boundary=_boundary(serial, r["injection_offset"], r["injected"]))
    for key in ("pointer_bridge", "ui_action", "aux_packets", "malformed_aux", "aux_before_boundary",
                "ui_actions", "directional_motion", "reasons"):
        if r[key] != fresh[key]:
            raise ValueError(f"verdict drift: {key}")
    if r["not_proven"] != (["ui_action"] if r["ui_action"] != "PASS" else []):
        raise ValueError("not_proven drift")
    if image is not None:
        if not image.is_file():
            raise ValueError(f"image missing: {image}")
        data = image.read_bytes()
        if _sha256(data) != r["image_sha256"] or len(data) != r["image_size"]:
            raise ValueError("image digest drift")
    return {"pointer_bridge": r["pointer_bridge"], "ui_action": r["ui_action"],
            "image_bound": image is not None}


def _unique_object(pairs):
    data = dict(pairs)
    if len(data) != len(pairs):
        raise ValueError('duplicate persistent receipt field')
    return data


def _identical(left, right):
    # Python considers 1 == True. These are not interchangeable on the wire.
    return json.dumps(left, sort_keys=True, allow_nan=False) == json.dumps(right, sort_keys=True, allow_nan=False)


def verify_persistent(out: Path, image: Path | None) -> dict:
    """Strict offline verification for the 4.17 split-phase receipt."""
    if out.is_symlink() or not out.is_dir():
        raise ValueError(f"bad evidence dir: {out}")
    if any((out / name).is_symlink() or not (out / name).is_file() for name in (LOG, RECORD)):
        raise ValueError("bad evidence set")
    try:
        r = json.loads((out / RECORD).read_text(encoding="utf-8"), object_pairs_hook=_unique_object)
    except json.JSONDecodeError as exc:
        raise ValueError(f"bad receipt json: {exc}") from None
    if not isinstance(r, dict) or set(r) != PERSISTENT_KEYS:
        raise ValueError("persistent receipt field set drift")
    if (r["schema"] != PERSISTENT_SCHEMA or r["runtime"] != PERSISTENT_RUNTIME
            or r["topology"] != PERSISTENT_TOPOLOGY or r["transport"] != PERSISTENT_TRANSPORT
            or r["evidence"] != PERSISTENT_EVIDENCE or r["session_persistent"] is not True
            or not isinstance(r['shell_token'], str) or not re.fullmatch('[0-9a-f]{12}', r['shell_token'])):
        raise ValueError("persistent receipt identity drift")
    if (not isinstance(r["injected"], bool) or not isinstance(r["stop_sent"], bool)
            or not isinstance(r["shell_sent"], bool) or not isinstance(r["qemu"], str) or not r["qemu"]
            or not isinstance(r["error"], (str, type(None)))
            or not isinstance(r["image_sha256"], str)
            or not re.fullmatch(r"[0-9a-f]{64}", r["image_sha256"])
            or not isinstance(r["image_size"], int) or isinstance(r["image_size"], bool)
            or r["image_size"] <= 0 or r["stop_transport"] != STOP_TRANSPORT
            or not isinstance(r["reasons"], list)
            or not all(isinstance(x, str) for x in r["reasons"])):
        raise ValueError("bad persistent receipt scalars")
    if not _identical(r['events'], persistent_events()):
        raise ValueError("persistent event plan drift")
    offsets = r["injection_offsets"]
    if not isinstance(offsets, dict) or set(offsets) != {"motion", "down", "up", "stop"}:
        raise ValueError("persistent phase offset set drift")
    if any(value is not None and (type(value) is not int or value <= 0) for value in offsets.values()):
        raise ValueError("bad persistent phase offsets")
    serial = (out / LOG).read_bytes()
    if r["serial_sha256"] != _sha256(serial):
        raise ValueError("serial digest drift")
    fresh = persistent_judge(serial.decode("utf-8", "surrogateescape"), r["injected"], r["error"],
                             offsets, r["stop_sent"], r["shell_sent"], r['shell_token'])
    for key in ("status", "pointer_bridge", "pointer_frame", "ui_action", "desktop_ready",
                "stop_control", "reverse_teardown", "console_restored", "aux_packets",
                "pointer_frames", "malformed_aux", "aux_before_boundary", "frame_before_boundary",
                "directional_motion", "reasons", "control_page"):
        if not _identical(r[key], fresh[key]):
            raise ValueError(f"persistent verdict drift: {key}")
    if r["not_proven"] != fresh["not_proven"]:
        raise ValueError("persistent not_proven drift")
    if image is not None:
        if not image.is_file():
            raise ValueError(f"image missing: {image}")
        artifact = _persistent_marker(image)
        if artifact['image_sha256'] != r['image_sha256'] or image.stat().st_size != r['image_size']:
            raise ValueError("image digest drift")
    return {"status": r["status"], "pointer_bridge": r["pointer_bridge"], "pointer_frame": r["pointer_frame"],
            "desktop_ready": r["desktop_ready"], "stop_control": r["stop_control"],
            "reverse_teardown": r["reverse_teardown"], "console_restored": r["console_restored"],
            "ui_action": r["ui_action"], "image_bound": image is not None}


def _self_test() -> int:
    events = pointer_events()
    assert len(events) == 8
    assert all(e["type"] in {"rel", "btn"} for e in events)
    assert [e["data"]["axis"] for e in events[:6]] == ["x", "y"] * 3
    assert events[-2]["data"] == {"down": True, "button": "left"}
    assert events[-1]["data"] == {"down": False, "button": "left"}
    assert injected_axes(events) == ({"x", "y"}, set())
    boot = "X86 bsh console=ps2+gop\nsvcmgr: spawn gui-inputd hp=3\ngui-inputd: up ps2-window-console keyboard\n"
    live = boot + "launcher: telem f=1 w=1 i=1 d=1 s=0 j=1\nLAUNCH ok\n"
    # Guest-side decode of the batch: three negative reports, then left down/up.
    # inputd inverts PS/2 Y, so an upward (negative PS/2) report prints dy<0
    # here for the recorded shape; the judge only needs the injected sign.
    good = live + ("gui-inputd: ps2 aux dx=-127 dy=-96 buttons=0\n"
                   "gui-inputd: ps2 aux dx=-127 dy=-96 buttons=0\n"
                   "gui-inputd: ps2 aux dx=-127 dy=-96 buttons=1\n"
                   "gui-inputd: ps2 aux dx=0 dy=0 buttons=0\n")
    v = judge(good, True, None, events)
    assert v["pointer_bridge"] == "PASS" and v["ui_action"] == "NOT_PROVEN" and v["directional_motion"] is True, v
    assert len(v["aux_packets"]) == 4 and v["aux_packets"][2]["buttons"] == 1
    assert v["aux_packets"][3] == {"dx": 0, "dy": 0, "buttons": 0} and v["aux_before_boundary"] == 0
    assert any("kernel→inputd only" in r for r in v["reasons"]) and not v["malformed_aux"]
    with_ui = judge(good + "launcher: open zoom app=notes warm=0 from=1,2 3x4\n", True, None, events)
    assert with_ui["ui_action"] == "PASS" and len(with_ui["ui_actions"]) == 1
    cut = judge(live + "launcher: open cut app=camera instant=1 from=0,0 1x1\n" + good[len(live):], True, None, events)
    assert cut["ui_action"] == "NOT_PROVEN" and cut["pointer_bridge"] == "PASS"
    assert judge(good + "launcher: open cut app=camera instant=1 from=0,0 1x1\n", True, None, events)["ui_action"] == "PASS"
    assert judge(good, True, None, events, boundary=len(live.splitlines()) + 1)["pointer_bridge"] == "NOT_PROVEN"
    assert judge(live + "svcmgr: preload unready closed=0\n" + good[len(live):], True, None, events)["pointer_bridge"] == "NOT_PROVEN"
    assert judge(good + "LAUNCH ok\n", True, None, events)["pointer_bridge"] == "NOT_PROVEN"
    # Negative: no injection / no LAUNCH ok / QMP error / early exit → NOT_PROVEN.
    assert judge(good, False, None, events)["pointer_bridge"] == "NOT_PROVEN"
    assert "no injection" in judge(good, False, None, events)["reasons"][0]
    assert judge(boot, False, None, events)["pointer_bridge"] == "NOT_PROVEN"
    assert judge(good, True, "QMP input-send-event: {'error': ...}", events)["pointer_bridge"] == "NOT_PROVEN"
    assert judge(good, True, "qemu exited rc=1", events)["pointer_bridge"] == "NOT_PROVEN"
    assert judge(good, True, "image changed during the run", events)["pointer_bridge"] == "NOT_PROVEN"
    nolaunch = judge(live.replace("LAUNCH ok\n", "") + good[len(live):], True, None, events)
    assert nolaunch["pointer_bridge"] == "NOT_PROVEN" and nolaunch["aux_packets"] == [] and "no LAUNCH ok in serial" in nolaunch["reasons"]
    # Negative: aux receipts before the boundary are not evidence.
    stale = judge(live.replace("LAUNCH ok\n", "gui-inputd: ps2 aux dx=-127 dy=-96 buttons=0\nLAUNCH ok\n")
                  + "gui-inputd: ps2 aux dx=0 dy=0 buttons=0\n", True, None, events)
    assert stale["pointer_bridge"] == "NOT_PROVEN" and stale["aux_before_boundary"] == 1 and stale["directional_motion"] is False
    # The same directional line *after* the boundary is accepted — the boundary,
    # not the content, decides.
    fresh_dir = judge(live + "gui-inputd: ps2 aux dx=-127 dy=-96 buttons=0\n", True, None, events)
    assert fresh_dir["pointer_bridge"] == "PASS" and fresh_dir["aux_before_boundary"] == 0
    # Negative: wrong direction / only one axis moved.
    wrong = judge(live + "gui-inputd: ps2 aux dx=127 dy=96 buttons=0\n", True, None, events)
    assert wrong["pointer_bridge"] == "NOT_PROVEN" and wrong["directional_motion"] is False
    one_axis = judge(live + "gui-inputd: ps2 aux dx=-127 dy=0 buttons=0\n", True, None, events)
    assert one_axis["pointer_bridge"] == "NOT_PROVEN" and one_axis["directional_motion"] is False
    btn_only = judge(live + "gui-inputd: ps2 aux dx=0 dy=0 buttons=1\ngui-inputd: ps2 aux dx=0 dy=0 buttons=0\n",
                     True, None, events)
    assert btn_only["pointer_bridge"] == "NOT_PROVEN" and btn_only["directional_motion"] is False
    # Negative: malformed aux lines (non-integer, undefined button bits, trailing junk,
    # short frame, doubled space) poison the batch even beside a good line.
    good_after = good[len(live):]
    for bad in ("gui-inputd: ps2 aux dx=abc dy=-96 buttons=0", "gui-inputd: ps2 aux dx=-127 dy=-96 buttons=8",
                "gui-inputd: ps2 aux dx=-127 dy=-96 buttons=0 extra", "gui-inputd: ps2 aux dx=-127 dy=",
                "gui-inputd: ps2 aux dx=--127 dy=-96 buttons=0", "gui-inputd: ps2 aux  dx=-127 dy=-96 buttons=0",
                "gui-inputd: ps2 aux dx=-127 dy=-96 buttons=0x1", "gui-inputd: ps2 aux dx=+127 dy=-96 buttons=0"):
        mv = judge(live + bad + "\n" + good_after, True, None, events)
        assert mv["pointer_bridge"] == "NOT_PROVEN" and len(mv["malformed_aux"]) == 1, bad
    assert parse_aux("gui-inputd: ps2 aux dx=-128 dy=-255 buttons=4") == (-128, -255, 4)
    assert parse_aux("gui-inputd: ps2 aux dx=-127 dy=-96 buttons=7") == (-127, -96, 7)
    assert parse_aux("gui-inputd: ps2 aux dx=-257 dy=-96 buttons=1") is None
    assert parse_aux("gui-inputd: ps2 aux dx=-127 dy=-256 buttons=0") is None
    # UI line before the boundary, a smoke-only marker, or a non-launcher line is not UI evidence.
    assert judge("launcher: open cut app=camera instant=1 from=0,0 1x1\n" + good, True, None, events)["ui_action"] == "NOT_PROVEN"
    assert judge(good + "launcher: click ready\n", True, None, events)["ui_action"] == "NOT_PROVEN"
    assert judge(good + "gui-wmd: open cut app=camera instant=1 from=0,0 1x1\n", True, None, events)["ui_action"] == "NOT_PROVEN"
    # CRLF serial is normalised before judging.
    crlf = judge(good.replace("\n", "\r\n"), True, None, events)
    assert crlf["pointer_bridge"] == "PASS" and len(crlf["aux_packets"]) == 4
    # Receipt round trip: serial/image binding + offline verify identity + mutations.
    with tempfile.TemporaryDirectory(prefix="berry-x86-pointer-selftest-") as td:
        out = Path(td) / "ev"
        out.mkdir()
        img = Path(td) / "img.bin"
        img.write_bytes(b"\x00" * 1024 + b"BERRY")
        data = img.read_bytes()
        receipt = build_receipt(good.encode(), True, None, _sha256(data), len(data), "qemu-system-x86_64", len(live))
        assert receipt["pointer_bridge"] == "PASS" and receipt["ui_action"] == "NOT_PROVEN"
        assert receipt["not_proven"] == ["ui_action"] and set(receipt) == RECEIPT_KEYS
        (out / LOG).write_bytes(good.encode())
        (out / RECORD).write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        assert verify(out, img) == {"pointer_bridge": "PASS", "ui_action": "NOT_PROVEN", "image_bound": True}
        assert verify(out, None)["image_bound"] is False
        # A run that failed at QMP verifies too (error is a recorded input), but
        # the verdict stays NOT_PROVEN.
        failed = build_receipt(live.encode(), False, "QMP input-send-event: {'error': ...}", _sha256(data), len(data), "q", None)
        (out / LOG).write_bytes(live.encode())
        (out / RECORD).write_text(json.dumps(failed, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        assert verify(out, None)["pointer_bridge"] == "NOT_PROVEN"
        (out / LOG).write_bytes(good.encode())
        (out / RECORD).write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        # Mutations that must fail offline verification.
        (out / LOG).write_bytes((good + "gui-inputd: ps2 aux dx=-127 dy=-96 buttons=0\n").encode())
        try:
            verify(out, img)
        except ValueError as exc:
            assert "serial digest drift" in str(exc), exc
        else:
            raise AssertionError("verify accepted a rewritten serial log")
        (out / LOG).write_bytes(good.encode())
        img2 = Path(td) / "img2.bin"
        img2.write_bytes(b"\x00" * 1024 + b"BERRX")
        try:
            verify(out, img2)
        except ValueError as exc:
            assert "image digest drift" in str(exc), exc
        else:
            raise AssertionError("verify accepted a different image")
        same_bytes_other_size = dict(receipt, image_size=receipt["image_size"] + 1)
        (out / RECORD).write_text(json.dumps(same_bytes_other_size, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        try:
            verify(out, img)
        except ValueError as exc:
            assert "image digest drift" in str(exc), exc
        else:
            raise AssertionError("verify accepted a size drift")
        for key, val in (("pointer_bridge", "NOT_PROVEN"), ("injected", False), ("directional_motion", False),
                         ("ui_action", "PASS"), ("aux_before_boundary", 2), ("events", []),
                         ("schema", "berry.x86-pointer.v1"), ("not_proven", []), ("error", "x"),
                         ("reasons", []), ("aux_packets", []), ("image_sha256", "zz"), ("image_size", True),
                          ("injection_offset", len(good)), ("injection_offset", 0), ("injection_offset", True),
                          ("runtime", "OVMF/q35/KVM"), ("qemu", "")):
            saved = receipt[key]
            receipt[key] = val
            (out / RECORD).write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
            try:
                verify(out, None)
            except ValueError:
                pass
            else:
                raise AssertionError(f"verify accepted tampered {key}={val!r}")
            receipt[key] = saved
        (out / RECORD).write_text(json.dumps(dict(receipt, extra=1), ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        try:
            verify(out, None)
        except ValueError as exc:
            assert "field set" in str(exc), exc
        else:
            raise AssertionError("verify accepted an extra field")
        (out / RECORD).write_text("{not json", encoding="utf-8")
        try:
            verify(out, None)
        except ValueError as exc:
            assert "bad receipt json" in str(exc), exc
        else:
            raise AssertionError("verify accepted invalid json")
        (out / RECORD).unlink()
        try:
            verify(out, None)
        except ValueError as exc:
            assert "bad evidence set" in str(exc), exc
        else:
            raise AssertionError("verify accepted a missing receipt")

    # 4.17 persistent fixture: every QMP phase has its own complete-line
    # boundary, inputd and launcher both report down/up, then COM1 stop follows
    # the shared 4.13 reverse-teardown receipt before bsh is returned.
    token = 'aabbccddeeff'
    persistent_prefix = ("X86 bsh console=ps2+gop\nX86 bootstrap svcmgr gifts=2\n"
                         + DESKTOP['CONTROL_GRANTED'] + "\nsvcmgr: GOP fbinfo 1280x800 stride=5120 fmt=1\n" + SESSION_BEGIN + "\n"
                         "LAUNCH ok\n" + SESSION_READY + "\n")
    persistent_serial = persistent_prefix
    persistent_offsets = {"motion": len(persistent_serial.encode())}
    persistent_serial += "gui-inputd: ps2 aux dx=-64 dy=-32 buttons=0\n"
    persistent_offsets["down"] = len(persistent_serial.encode())
    persistent_serial += ("gui-inputd: ps2 aux dx=0 dy=0 buttons=1\n"
                          "launcher: on_pointer_frame phase=down x=320 y=240 buttons=1\n")
    persistent_offsets["up"] = len(persistent_serial.encode())
    persistent_serial += ("gui-inputd: ps2 aux dx=0 dy=0 buttons=0\n"
                          "launcher: on_pointer_frame phase=up x=320 y=240 buttons=0\n")
    persistent_offsets["stop"] = len(persistent_serial.encode())
    persistent_serial += (f"{STOP_REQUESTED}\n{STOP_ACCEPTED}\n"
                          "X86 launcher leases revoked gifts[5]=0 gifts[6]=0 backing=retained\n"
                          "svcmgr: reap berry-launcher code=-9\n"
                          "svcmgr: WM shell detached\n"
                          "svcmgr: reap gui-wmd code=-9\n"
                          "svcmgr: reap gui-inputd code=-9\n"
                          "X86 guifbd frames released created=0\n"
                          "svcmgr: reap guifbd code=-9\n"
                          "svcmgr: desktop stop residue=0 stale=17/17\n"
                          "svcmgr: preload rolled back\nREADY_DIAG state=UNREADY target=vblk\n"
                          + DESKTOP['CONTROL_ERASED'] + "\nX86 init grants revoked\nX86 bsh pages ready\n"
                          f"bsh> echo {token}\n{token}\nbsh> ")
    pv = persistent_judge(persistent_serial, True, None, persistent_offsets, True, True, token)
    assert pv["status"] == "PASS" and pv["pointer_bridge"] == "PASS", pv
    assert pv["pointer_frame"] == "PASS" and pv["ui_action"] == "NOT_PROVEN", pv
    assert pv["reverse_teardown"] == "PASS" and pv["console_restored"] == "PASS", pv
    assert pv["aux_packets"] == [{"dx": -64, "dy": -32, "buttons": 0},
                                  {"dx": 0, "dy": 0, "buttons": 1},
                                  {"dx": 0, "dy": 0, "buttons": 0}], pv
    for bad_serial in (
        persistent_serial.replace("phase=up x=320", "phase=up x=321"),
        persistent_serial.replace("gui-inputd: ps2 aux dx=0 dy=0 buttons=1\nlauncher: on_pointer_frame phase=down x=320 y=240 buttons=1\n",
                                  "launcher: on_pointer_frame phase=down x=320 y=240 buttons=1\ngui-inputd: ps2 aux dx=0 dy=0 buttons=1\n"),
        persistent_serial.replace("launcher: on_pointer_frame phase=up x=320 y=240 buttons=0\n", ""),
        persistent_serial.replace("gui-inputd: ps2 aux dx=-64 dy=-32 buttons=0\n",
                                   "gui-inputd: ps2 aux dx=64 dy=32 buttons=0\n"),
        persistent_serial.replace("gui-inputd: ps2 aux dx=0 dy=0 buttons=1\n",
                                   "gui-inputd: ps2 aux dx=abc dy=0 buttons=1\n"),
    ):
        assert persistent_judge(bad_serial, True, None, persistent_offsets, True, True, token)["pointer_bridge"] == "NOT_PROVEN"
    for bad in (persistent_serial.replace('page=zero', 'page=live'), persistent_serial.replace(token, 'cafef00d5678')):
        assert persistent_judge(bad, True, None, persistent_offsets, True, True, token)['status'] == 'NOT_PROVEN'
    with tempfile.TemporaryDirectory(prefix="berry-x86-pointer-persistent-selftest-") as td:
        out = Path(td) / "ev"
        out.mkdir()
        img = Path(td) / "img.bin"
        img.write_bytes(b"persistent-image-fixture")
        receipt = build_persistent_receipt(
            persistent_serial.encode(), True, None, _sha256(img.read_bytes()), img.stat().st_size,
            "qemu-system-x86_64", persistent_offsets, True, True, token)
        assert set(receipt) == PERSISTENT_KEYS
        (out / LOG).write_bytes(persistent_serial.encode())
        (out / RECORD).write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        assert verify_persistent(out, None)["pointer_frame"] == "PASS"
        # A blob with a matching digest is not a matching product image.
        try:
            verify_persistent(out, img)
        except ValueError as exc:
            assert 'persistent image inspection' in str(exc), exc
        else:
            raise AssertionError('ordinary data blob accepted as a persistent disk')

        def reject_persistent(raw, record):
            (out / LOG).write_bytes(raw)
            (out / RECORD).write_text(record, encoding='utf-8')
            try:
                verify_persistent(out, None)
            except ValueError:
                return
            raise AssertionError('altered persistent evidence accepted')

        release = DESKTOP['FRAMES_RELEASED'] + '\n'
        early = persistent_serial.replace(release, '').replace(DESKTOP['DETACHED'], release + DESKTOP['DETACHED'])
        early_result = persistent_judge(early, True, None, persistent_offsets, True, True, token)
        assert early_result['reverse_teardown'] == early_result['status'] == 'NOT_PROVEN'
        reject_persistent(early.encode(), json.dumps(dict(receipt, serial_sha256=_sha256(early.encode()))))
        raw = persistent_serial.encode()
        text = json.dumps(receipt)
        for before, after in [('"down": true', '"down": 1'), ('"granted": true', '"granted": 1'),
                              ('"buttons": 0', '"buttons": false'), ('"erased": true', '"erased": false, "erased": true')]:
            assert before in text
            reject_persistent(raw, text.replace(before, after, 1))
        saved = receipt["injection_offsets"]
        receipt["injection_offsets"] = {"motion": saved["down"], "down": saved["motion"],
                                        "up": saved["up"], "stop": saved["stop"]}
        (out / RECORD).write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        try:
            verify_persistent(out, None)
        except ValueError:
            pass
        else:
            raise AssertionError("persistent verify accepted reordered phase offsets")
        receipt["injection_offsets"] = saved
        receipt["events"] = []
        (out / RECORD).write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        try:
            verify_persistent(out, None)
        except ValueError as exc:
            assert "event plan" in str(exc), exc
        else:
            raise AssertionError("persistent verify accepted event-plan mutation")
    print("smoke-x86-pointer: self-test PASS (v2 boundary × persistent split × frame × teardown × verify)")
    return 0


def _serial(path: Path) -> bytes:
    return path.read_bytes() if path.is_file() else b""


def _wait_serial(path: Path, start: int, predicate, deadline: float) -> bool:
    """Wait for one complete serial line after a captured byte boundary."""
    while time.monotonic() < deadline:
        data = _serial(path)
        if start <= len(data):
            text = data[start:].decode("utf-8", "replace")
            for line in _normalise(text):
                if predicate(line):
                    return True
        time.sleep(0.05)
    return False


def _write_boundary(path: Path, deadline: float) -> int:
    # One read, not stat() followed by a racing read of a different prefix.
    while time.monotonic() < deadline:
        prefix = _serial(path)
        if prefix.endswith(b'\n'):
            return len(prefix)
        time.sleep(0.01)
    raise ValueError('serial line not complete before injection deadline')


def _persistent_qmp_phase(qmp: Path, serial_path: Path, phase: dict, deadline: float) -> int:
    """Write exactly one motion/down/up QMP command and await inputd receipt."""
    offset = 0

    def send(request):
        nonlocal offset
        offset = _write_boundary(serial_path, deadline)
        request('input-send-event', {'events': phase['events']})

    GOP["qmp_session"](qmp, send)
    want = {
        "motion": lambda line: (parse_aux(line) is not None and parse_aux(line)[0] < 0
                                 and parse_aux(line)[1] < 0 and parse_aux(line)[2] == 0),
        "left-down": lambda line: (parse_aux(line) is not None and parse_aux(line)[2] == 1),
        "left-up": lambda line: (parse_aux(line) is not None and parse_aux(line)[2] == 0),
    }[phase["phase"]]
    if not _wait_serial(serial_path, offset, want, deadline):
        raise ValueError(f"{phase['phase']} has no received gui-inputd AUX line")
    return offset


def _send_com1_stop(serial_sock: Path, serial_path: Path, deadline: float) -> int:
    last_error: OSError | None = None
    while time.monotonic() < deadline:
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as control:
                control.settimeout(max(0.1, deadline - time.monotonic()))
                control.connect(str(serial_sock))
                offset = _write_boundary(serial_path, deadline)
                control.sendall(STOP_COMMAND)
                return offset
        except OSError as exc:
            last_error = exc
            time.sleep(0.05)
    raise OSError(f"COM1 stop failed: {last_error}")


def _run_persistent(args: argparse.Namespace) -> int:
    """Run the 4.17 marker+UserDebug q35 session with split pointer phases."""
    image = Path(args.image or os.environ.get("X86_DESKTOP_IMAGE", DEFAULT_IMAGE)).resolve()
    out = Path(args.output).resolve()
    serial_path, receipt_path = out / LOG, out / RECORD
    out.mkdir(parents=True, exist_ok=True)
    for stale in (serial_path, receipt_path, out / "qmp.sock", out / "serial.sock"):
        stale.unlink(missing_ok=True)
    if not image.is_file():
        print(f"smoke-x86-pointer: NOT_RUN image missing: {image}")
        return 2
    try:
        _persistent_marker(image)
    except (OSError, ValueError, KeyError, TypeError) as exc:
        print(f"smoke-x86-pointer: NOT_RUN persistent marker: {exc}")
        return 2
    code = _firmware(args.ovmf_code or os.environ.get("OVMF_CODE"), CODE_NAMES)
    vars_src = _firmware(args.ovmf_vars or os.environ.get("OVMF_VARS"), VARS_NAMES)
    if code is None or vars_src is None:
        print("smoke-x86-pointer: NOT_RUN OVMF firmware missing")
        return 2
    qemu = os.environ.get("QEMU", "qemu-system-x86_64")
    if shutil.which(qemu) is None:
        print(f"smoke-x86-pointer: NOT_RUN {qemu} missing")
        return 2
    image_bytes = image.read_bytes()
    image_sha, image_size = _sha256(image_bytes), len(image_bytes)
    del image_bytes
    qmp = out / "qmp.sock"
    serial_sock = out / "serial.sock"
    offsets: dict[str, int | None] = {"motion": None, "down": None, "up": None, "stop": None}
    injected = False
    stop_sent = False
    shell_sent = False
    token = secrets.token_hex(6)
    error: str | None = None
    with tempfile.TemporaryDirectory(prefix="berry-x86-pointer-persistent-") as td:
        vars_copy = Path(td) / "vars.fd"
        shutil.copyfile(vars_src, vars_copy)
        cmd = [
            qemu, "-machine", "q35", "-accel", "tcg", "-m", "256M", "-no-reboot",
            "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
            "-drive", f"if=pflash,format=raw,file={vars_copy}",
            "-drive", f"format=raw,file={image},if=virtio,readonly=on",
            "-display", "none", "-device", "VGA,vgamem_mb=16",
            "-chardev", f"socket,id=ser0,path={serial_sock},server=on,wait=off,logfile={serial_path}",
            "-serial", "chardev:ser0", "-qmp", f"unix:{qmp},server=on,wait=off",
            "-fw_cfg", "name=opt/berry/debug-gift,string=1",
            "-fw_cfg", "name=opt/berry/build-type,string=userdebug",
        ]
        proc = subprocess.Popen(cmd, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        deadline = time.monotonic() + args.timeout
        try:
            while time.monotonic() < deadline:
                lines = _normalise(_serial(serial_path).decode("utf-8", "replace"))
                if proc.poll() is not None:
                    error = f"qemu exited rc={proc.returncode}"
                    break
                if SESSION_READY in lines:
                    break
                time.sleep(0.05)
            else:
                error = "persistent READY timeout"
            if error is None:
                phases = persistent_events()
                try:
                    offsets["motion"] = _persistent_qmp_phase(qmp, serial_path, phases[0], min(deadline, time.monotonic() + 8))
                    offsets["down"] = _persistent_qmp_phase(qmp, serial_path, phases[1], min(deadline, time.monotonic() + 8))
                    if not _wait_serial(serial_path, offsets["down"],
                                        lambda line: FRAME_RE.fullmatch(line) is not None
                                        and FRAME_RE.fullmatch(line)[1] == "down"
                                        and FRAME_RE.fullmatch(line)[4] == "1",
                                        min(deadline, time.monotonic() + 8)):
                        raise ValueError("launcher down on_pointer_frame receipt missing")
                    offsets["up"] = _persistent_qmp_phase(qmp, serial_path, phases[2], min(deadline, time.monotonic() + 8))
                    if not _wait_serial(serial_path, offsets["up"],
                                        lambda line: FRAME_RE.fullmatch(line) is not None
                                        and FRAME_RE.fullmatch(line)[1] == "up"
                                        and FRAME_RE.fullmatch(line)[4] == "0",
                                        min(deadline, time.monotonic() + 8)):
                        raise ValueError("launcher up on_pointer_frame receipt missing")
                    injected = True
                except (OSError, ValueError, KeyError) as exc:
                    error = repr(exc)
            if error is None:
                # Let the signed exporter finish as in the ordinary 4.17 leg;
                # no app list or UI action is synthesized by this probe.
                _wait_serial(serial_path, 0, lambda line: line == "svcmgr: reap berryctl code=0",
                             min(deadline, time.monotonic() + 8))
            if SESSION_READY in _normalise(_serial(serial_path).decode("utf-8", "replace")):
                try:
                    offsets["stop"] = _send_com1_stop(serial_sock, serial_path,
                                                       min(deadline, time.monotonic() + 8))
                    stop_sent = True
                    _wait_serial(serial_path, offsets["stop"], lambda line: STOP_LINE_RE.fullmatch(line) is not None,
                                 min(deadline, time.monotonic() + 12))
                except (OSError, ValueError) as exc:
                    if error is None:
                        error = repr(exc)
            if stop_sent:
                _wait_serial(serial_path, offsets["stop"], lambda line: line == "X86 bsh pages ready",
                             min(deadline, time.monotonic() + 8))
                if _wait_serial(serial_path, offsets['stop'], lambda line: line == 'bsh> ',
                                min(deadline, time.monotonic() + 8)) and qmp.exists():
                    try:
                        mark = serial_path.stat().st_size
                        GOP["send_keyboard"](qmp, f"echo {token}".encode())
                        shell_sent = _wait_serial(
                            serial_path, mark,
                            lambda line: line == token,
                            min(deadline, time.monotonic() + 8),
                        )
                        if shell_sent:
                            shell_sent = _wait_serial(serial_path, mark, lambda line: line == "bsh> ",
                                                      min(deadline, time.monotonic() + 4))
                    except (OSError, ValueError) as exc:
                        if error is None:
                            error = repr(exc)
        finally:
            if qmp.exists():
                try:
                    GOP["qmp_session"](qmp, lambda request: request("quit", {}))
                except (OSError, ValueError):
                    proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
    for stale in (qmp, serial_sock):
        stale.unlink(missing_ok=True)
    if error is None and _sha256(image.read_bytes()) != image_sha:
        error = "image changed during the run"
    serial = _serial(serial_path)
    receipt = build_persistent_receipt(serial, injected, error, image_sha, image_size, qemu,
                                        offsets, stop_sent, shell_sent, token)
    receipt_path.write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print("smoke-x86-pointer: persistent status={} pointer_bridge={} pointer_frame={} "
          "stop_control={} reverse_teardown={} console_restored={} ui_action=NOT_PROVEN "
          "image={} ({})".format(receipt["status"], receipt["pointer_bridge"], receipt["pointer_frame"],
                                  receipt["stop_control"], receipt["reverse_teardown"],
                                  receipt["console_restored"], image_sha[:12], out))
    return 0 if receipt["status"] == "PASS" else 1


def _run(args: argparse.Namespace) -> int:
    image = Path(args.image or os.environ.get("X86_DESKTOP_IMAGE", DEFAULT_IMAGE)).resolve()
    code = _firmware(args.ovmf_code or os.environ.get("OVMF_CODE"), CODE_NAMES)
    vars_src = _firmware(args.ovmf_vars or os.environ.get("OVMF_VARS"), VARS_NAMES)
    out = Path(args.output).resolve()
    serial_path, receipt_path = out / LOG, out / RECORD
    # Retire any earlier evidence in this output dir before anything can return
    # NOT_RUN, so a skipped run never leaves a stale receipt for --verify.
    for stale in (serial_path, receipt_path):
        stale.unlink(missing_ok=True)
    if not image.is_file():
        print(f"smoke-x86-pointer: NOT_RUN image missing: {image}")
        return 2
    if code is None or vars_src is None:
        print("smoke-x86-pointer: NOT_RUN OVMF firmware missing")
        return 2
    qemu = os.environ.get("QEMU", "qemu-system-x86_64")
    if shutil.which(qemu) is None:
        print(f"smoke-x86-pointer: NOT_RUN {qemu} missing")
        return 2
    image_bytes = image.read_bytes()
    image_sha, image_size = _sha256(image_bytes), len(image_bytes)
    del image_bytes

    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="berry-x86-pointer-") as td:
        tmp = Path(td)
        qmp = tmp / "q.sock"
        vars_copy = tmp / "vars.fd"
        shutil.copyfile(vars_src, vars_copy)
        cmd = [
            qemu, "-machine", "q35", "-accel", "tcg", "-m", "256M", "-no-reboot",
            "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
            "-drive", f"if=pflash,format=raw,file={vars_copy}",
            "-drive", f"format=raw,file={image},if=virtio,readonly=on",
            "-display", "none", "-device", "VGA,vgamem_mb=16",
            "-serial", f"file:{serial_path}", "-qmp", f"unix:{qmp},server=on,wait=off",
        ]
        proc = subprocess.Popen(cmd, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        injected = False
        offset = None
        injected_at = None
        error = None
        deadline = time.monotonic() + args.timeout
        try:
            while time.monotonic() < deadline:
                serial = serial_path.read_text(encoding="utf-8", errors="replace") if serial_path.is_file() else ""
                lines = _normalise(serial)
                if proc.poll() is not None:
                    error = f"qemu exited rc={proc.returncode}"
                    break
                if BOOT_MARK in lines[:-1] and not injected:
                    try:
                        offset = inject(qmp, serial_path)
                    except (OSError, ValueError) as exc:
                        error = repr(exc)
                        break
                    injected = True
                    injected_at = time.monotonic()
                if injected:
                    # Let the i8042 drain the complete QMP sequence.  A single
                    # packet is enough for kernel→inputd proof, but a short
                    # settle window gives the UI path a chance to emit its
                    # own navigation receipt.
                    action = any(ACTION_RE.match(l) for l in lines)
                    aux_count = sum(1 for l in lines if parse_aux(l))
                    if action or aux_count >= 4 or (
                        injected_at is not None and time.monotonic() - injected_at >= SETTLE_S
                    ):
                        break
                time.sleep(0.05)
        finally:
            if qmp.exists():
                try:
                    GOP["qmp_session"](qmp, lambda request: request("quit", {}))
                except (OSError, ValueError):
                    proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
    if error is None and _sha256(image.read_bytes()) != image_sha:
        error = "image changed during the run"

    serial = serial_path.read_bytes() if serial_path.is_file() else b""
    receipt = build_receipt(serial, injected, error, image_sha, image_size, qemu, offset)
    receipt_path.write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"smoke-x86-pointer: pointer_bridge={receipt['pointer_bridge']} ui_action={receipt['ui_action']} "
          f"aux={len(receipt['aux_packets'])} malformed={len(receipt['malformed_aux'])} "
          f"image={image_sha[:12]} ({out})")
    return 0 if receipt["pointer_bridge"] == "PASS" else 1


def _verify(out: Path, image: Path | None, persistent: bool = False) -> int:
    try:
        result = verify_persistent(out, image) if persistent else verify(out, image)
    except (OSError, ValueError, KeyError, TypeError) as exc:
        print(f"smoke-x86-pointer: FAIL: {exc}", file=sys.stderr)
        return 1
    if persistent:
        print(f"smoke-x86-pointer: persistent verify ok status={result['status']} "
              f"pointer_bridge={result['pointer_bridge']} "
              f"pointer_frame={result['pointer_frame']} stop_control={result['stop_control']} "
              f"reverse_teardown={result['reverse_teardown']} console_restored={result['console_restored']} "
              f"ui_action={result['ui_action']} image_bound={result['image_bound']} ({out})")
    else:
        print(f"smoke-x86-pointer: verify ok pointer_bridge={result['pointer_bridge']} "
              f"ui_action={result['ui_action']} image_bound={result['image_bound']} ({out})")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--persistent", action="store_true",
                        help="4.17 marker+UserDebug q35 session: split motion/down/up, COM1 desktop-stop")
    parser.add_argument("--verify", metavar="OUT", help="offline recomputation from OUT/serial.log + receipt.json")
    parser.add_argument("--image", help="product image (default: $X86_DESKTOP_IMAGE or out/products/x86-desktop)")
    parser.add_argument("--output", default="out/logs/x86-pointer")
    parser.add_argument("--ovmf-code")
    parser.add_argument("--ovmf-vars")
    parser.add_argument("--timeout", type=float, default=45.0)
    args = parser.parse_args(argv)
    if args.self_test:
        if args.verify:
            parser.error("--self-test and --verify are mutually exclusive")
        if args.persistent:
            parser.error("--self-test already covers the persistent leg; do not combine --persistent")
        return _self_test()
    if args.verify:
        if args.timeout != 45.0:
            parser.error("--timeout is a run-time flag")
        # An explicitly given --image must exist and re-hash to the receipt's
        # digest; without it the verdict is recomputed from the evidence set only.
        image = Path(args.image).resolve() if args.image else None
        return _verify(Path(args.verify).resolve(), image, args.persistent)
    return _run_persistent(args) if args.persistent else _run(args)


if __name__ == "__main__":
    raise SystemExit(main())
