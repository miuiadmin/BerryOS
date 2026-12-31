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
    print("smoke-x86-pointer: self-test PASS (boundary × direction × malformed × binding × verify)")
    return 0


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


def _verify(out: Path, image: Path | None) -> int:
    try:
        result = verify(out, image)
    except (OSError, ValueError, KeyError, TypeError) as exc:
        print(f"smoke-x86-pointer: FAIL: {exc}", file=sys.stderr)
        return 1
    print(f"smoke-x86-pointer: verify ok pointer_bridge={result['pointer_bridge']} "
          f"ui_action={result['ui_action']} image_bound={result['image_bound']} ({out})")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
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
        return _self_test()
    if args.verify:
        if args.timeout != 45.0:
            parser.error("--timeout is a run-time flag")
        # An explicitly given --image must exist and re-hash to the receipt's
        # digest; without it the verdict is recomputed from the evidence set only.
        image = Path(args.image).resolve() if args.image else None
        return _verify(Path(args.verify).resolve(), image)
    return _run(args)


if __name__ == "__main__":
    raise SystemExit(main())
