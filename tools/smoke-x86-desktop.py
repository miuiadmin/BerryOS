#!/usr/bin/env python3
"""x86-desktop OVMF/TCG evidence smoke.

The product image uses the existing x86 EFI GOP face and PS/2 window-console
input path.  This tool keeps the evidence split explicit: host self-test and
manifest checks are deterministic; a real OVMF run records GUI/SEMTREE and QMP
screendump observations and marks any absent runtime proof as ``NOT_PROVEN``.
Since 12.9f the launcher borrows guifbd's two ServiceFb frames (a spawn-time
grant recorded by the kernel, not processargs extras; frame leases stay masked
while the dedicated input end is exposed at gift[7], so bootstrap is
``gifts=8``) instead of creating a VMO; the rollback leg is only reachable
when the launcher really dies, which a sentinel-free disk does not provoke.

Slice 4.13 adds the non-production hot stop/start fixture (``--hotplug-debug``):
a disk with ``etc/x86-desktop-hotplug-debug`` plus the UserDebug fw_cfg pair
makes svcmgr run two generations of the composition under one init. The
receipt checks, per generation, the live desktop (tier/WM/frame/client frame),
then the hot-stop receipts (WM DETACH, reverse reaps, kernel lease revocation
and frame release, init's zero residue and the kernel rejecting every stale
handle name), and that generation 2 is live again while generation 1's
handles stay dead. ``--hotplug-negative`` boots the same disk without the
fw_cfg pair: the fixture must stay inert and the ordinary probe must pass.

Slice 4.17 adds the explicit persistent-session image variant (``--persistent``,
built with ``X86_DESKTOP_SESSION=persistent``): after the live desktop prints
``svcmgr: desktop READY keyboard=launcher`` the cohort holds without a probe
deadline, USB keys still reach the launcher's focused search through the
signed TREE_QUERY path, and the stop is explicit: the host writes
``desktop-stop`` on the COM1 socket chardev, the kernel latches it for init,
and init runs the 4.13 hot-stop path (reverse reaps, lease/frame release,
zero residue, every stale name rejected) before bsh regains the console.
The kernel separately accounts for init's 8 B read-only control loan, env
delivery and backing wipe. The same marker disk with the gate closed must
positively report neither a loan nor an env, not just omit READY.

Usage::

    tools/smoke-x86-desktop.py --self-test
    tools/smoke-x86-desktop.py --output out/logs/x86-desktop
    tools/smoke-x86-desktop.py --verify out/logs/x86-desktop
    tools/smoke-x86-desktop.py --usb-keyboard --output out/logs/x86-desktop-usb
    tools/smoke-x86-desktop.py --hotplug-debug --output out/logs/x86-desktop-hotplug
    tools/smoke-x86-desktop.py --hotplug-negative --output out/logs/x86-desktop-hotplug-negative
    tools/smoke-x86-desktop.py --persistent --output out/logs/x86-desktop-persistent
    tools/smoke-x86-desktop.py --persistent-negative --output out/logs/x86-desktop-persistent-negative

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
import socket
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

from berry_assemble import product_files
from cpio_filter import FilterError, parse_entries_typed
from image_arch import ARCHITECTURES, efi_machine, elf_machine
from imgledger import LedgerError, X86_BOOT_ENTRIES, fat_files

ROOT = Path(__file__).resolve().parents[1]
PRODUCT = ROOT / "products/x86-desktop"
DEFAULT_IMAGE = ROOT / "out/products/x86-desktop/berryos-x86-desktop.img"
SCHEMA = "berry.x86-desktop.v9"
GUI_CHILDREN = ("guifbd", "gui-inputd", "gui-wmd", "berry-launcher")
# 12.9h: the signed TREE_QUERY exporter is the sixth window. init reaps it
# first (it is stopped before the GUI undo), so every cohort-wide ordering
# that used to list five bootstraps/reaps now carries it at the head or tail.
TREE_CLIENT = "berryctl"
TREE_CLIENT_GIFTS = 6
BOOTSTRAPS = ["svcmgr", *GUI_CHILDREN, TREE_CLIENT]
REAP_ORDER = [TREE_CLIENT, *reversed(GUI_CHILDREN)]
KEYBOARD = "gui-inputd: up ps2-window-console keyboard"
KEY_SEQUENCE = b"berry"
USB_RUNTIME = "OVMF/pc/TCG"
USB_TRANSPORT = "QMP human-monitor-command sendkey"
USB_PREFIX = "X86 USB HID UHCI "
USB_READY = USB_PREFIX + "ready"
INPUT_VERIFIED = re.compile(r"launcher: input verified node=([1-9]\d*) bytes=([1-9]\d*) focused=1")
AWAIT_INPUT = "svcmgr: awaiting INPUT_POLL"
VMO_FAILURE = "launcher: vmo create"
LAUNCHER_GIFTS = "X86 bootstrap berry-launcher gifts=8"
LAUNCHER_GIFT_COUNTS = [2, 8, 6, 8, 8]
CRASH_MARKER = "etc/x86-crash-rollback-debug"
CRASH_MARKER_BYTES = b"BerryOS x86 crash rollback debug v1\n"
NEGATIVE_ROLLBACK = "NOT_RUN(reason=production-form negative: trigger inert by design)"
# 4.13 hot stop/start fixture: its own marker behind the same fw_cfg gate.
HOTPLUG_MARKER = "etc/x86-desktop-hotplug-debug"
HOTPLUG_MARKER_BYTES = b"BerryOS x86 desktop hotplug debug v1\n"
HOT_BEGIN = re.compile(r"svcmgr: hotplug gen=(\d+) begin")
HOT_LIVE = re.compile(r"svcmgr: hotplug gen=(\d+) live mask=0x0f")
HOT_STOP = re.compile(r"svcmgr: hotplug gen=(\d+) stop residue=0 stale=17/17")
HOT_STALE = "svcmgr: hotplug gen=1 process-names-dead rejected=4/4"
LEASES_REVOKED = "X86 launcher leases revoked gifts[5]=0 gifts[6]=0 backing=retained"
FRAMES_RELEASED = "X86 guifbd frames released created=0"
HOT_GENERATIONS = 2
# 4.17 persistent desktop session: explicit image variant behind the same
# fw_cfg pair.  The stop control is a COM1 line the kernel latches for init.
SESSION_MARKER = "etc/x86-desktop-persistent"
SESSION_MARKER_BYTES = b"BerryOS x86 desktop persistent session v1\n"
CONTROL_PREFIX = "X86 desktop control"
CONTROL_GRANTED = CONTROL_PREFIX + " loan=granted owner=init bytes=8 rights=read env=once"
CONTROL_DENIED = CONTROL_PREFIX + " loan=denied env=none"
CONTROL_ERASED = CONTROL_PREFIX + " release=revoked stop=read slot=empty page=zero"
CONTROL_ABSENT = CONTROL_PREFIX + " release=none slot=none page=none"
CONTROL_ENV = "BERRY_X86_DESKTOP_PERSISTENT"
SESSION_BEGIN = "svcmgr: desktop session persistent gen=1"
SESSION_READY = "svcmgr: desktop READY keyboard=launcher"
STOP_REQUESTED = "X86 desktop stop requested"
STOP_ACCEPTED = "svcmgr: desktop stop accepted"
STOP_LINE = re.compile(r"svcmgr: desktop stop residue=0 stale=17/17")
STOP_COMMAND = b"desktop-stop\n"
STOP_TRANSPORT = "COM1 socket chardev"
SHELL_TRANSPORT = "HMP sendkey (usb-kbd)"
TREE_REAPED = "svcmgr: reap berryctl code=0"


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


def _paced_keys(qmp: Path, sequence: bytes, serial_path: Path) -> None:
    """Inject one qcode down/up pair at a time, waiting for the guest to
    consume it before the next (QEMU's i8042 pulls one device byte per line
    transition; a burst only surfaces the first byte).  Each key is given up
    to 3 s of live window; teardown ends the pace early."""
    for key in sequence:
        for down in (True, False):
            GOP["qmp_session"](qmp, lambda req, d=key, v=down: req("input-send-event", {"events": [
                {"type": "key", "data": {"down": v, "key": {"type": "qcode", "data": chr(d)}}}
            ]}))
        waited = time.monotonic() + 3.0
        while time.monotonic() < waited:
            live = serial_path.read_bytes()
            if b"svcmgr: reap berry-launcher" in live or b"X86 bsh pages ready" in live:
                return
            if re.search(rb"launcher: input verified node=\d+ bytes=[1-9]", live):
                break
            time.sleep(0.1)


def _usb_keys(qmp: Path, serial_path: Path) -> None:
    """HMP targets the active usb-kbd. Never fall back to PS/2 or type into bsh."""
    def send(request):
        for key in KEY_SEQUENCE:
            live = serial_path.read_bytes()
            if (USB_READY.encode() not in live or b"LAUNCH ok" not in live
                    or b"svcmgr: preload unready" in live or b"X86 bsh pages ready" in live):
                raise ValueError("USB keyboard is not live in the launcher window")
            reply = request("human-monitor-command", {"command-line": f"sendkey {chr(key)} 40"})
            if reply != "":
                raise ValueError(f"HMP sendkey: {reply!r}")
            time.sleep(0.125)  # Include a release between the two r reports.

    GOP["qmp_session"](qmp, send)


def _hmp_send(qmp: Path, keys: list[str]) -> None:
    """HMP sendkey reaches the usb-kbd the kernel backend keeps polling; the
    i8042 is not fed while a usb-kbd owns the QMP key stream.  bsh polls the
    backend on PIT ticks (10 ms guest time, far slower in wall time under a
    loaded host), and QEMU's usb-kbd delivers the current key state, not a
    queue, so a press released before the next poll is lost: hold long."""
    def send(request):
        for key in keys:
            reply = request("human-monitor-command", {"command-line": f"sendkey {key} 1000"})
            if reply != "":
                raise ValueError(f"HMP sendkey: {reply!r}")
            time.sleep(0.3)

    GOP["qmp_session"](qmp, send)


def _console_line(serial_path: Path, mark: int) -> bytes:
    """bsh's own bytes after ``mark``: the kernel's capped USB HID trace
    fragments (always newline-terminated) are not console output."""
    data = serial_path.read_bytes()[mark:] if serial_path.is_file() else b""
    return re.sub(rb"X86 USB HID UHCI [^\n]*\n", b"", data)


def _prompt_seen(serial_path: Path, mark: int) -> bool:
    return b"\nbsh> " in _console_line(serial_path, mark)


def _echo_seen(serial_path: Path, mark: int, challenge: bytes) -> bool:
    return bool(re.search(rb"echo " + challenge + rb"\n" + challenge + rb"\nbsh> ",
                          _console_line(serial_path, mark)))


def _hmp_type(qmp: Path, serial_path: Path, text: str, mark: int) -> bool:
    """Type ``text`` into bsh through the usb-kbd, one held key at a time,
    confirming each echoed character and resending a key the backend missed."""
    typed = b""
    for ch in text:
        key = {" ": "spc"}.get(ch, ch)
        for _ in range(3):
            _hmp_send(qmp, [key])
            until = time.monotonic() + 2.0
            echoed = False
            while time.monotonic() < until:
                if _console_line(serial_path, mark).endswith(typed + ch.encode("ascii")):
                    typed += ch.encode("ascii")
                    echoed = True
                    break
                time.sleep(0.1)
            if echoed:
                break
        else:
            return False
    return True


class SmokeError(RuntimeError):
    pass


def _read(path: Path) -> bytes:
    try:
        return path.read_bytes()
    except OSError as exc:
        raise SmokeError(f"读取失败 {path}: {exc}") from exc


def _unique_object(pairs):
    """Reject duplicate JSON keys instead of letting the last one win."""
    result = {}
    for key, value in pairs:
        if key in result:
            raise SmokeError(f"回执 JSON 重复字段: {key}")
        result[key] = value
    return result


def _leg_name(artifact: dict) -> str:
    """Canonical startup leg derived from the disk marker and run topology."""
    debug = bool(artifact.get("debug_selector"))
    if artifact.get("session_persistent"):
        return "persistent" if debug else "persistent-negative"
    if artifact.get("hotplug_debug"):
        return "hotplug-debug" if debug else "hotplug-negative"
    if artifact.get("crash_debug"):
        return "crash-debug"
    if artifact.get("usb_keyboard"):
        return "usb-keyboard"
    if debug:
        return "negative-debug"
    return "production"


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


def _artifact(image: Path, allow_crash_debug: bool = False, allow_hotplug: bool = False,
              allow_persistent: bool = False) -> dict:
    """Bind the receipt to the actual boot disk, including --image overrides.

    The receipt is not allowed to describe only its self-reported rootfs hash:
    the raw GPT geometry and all three x86 boot-chain members are read again
    from the supplied image and carried into the recomputed receipt.
    """
    if image.is_symlink() or not image.is_file():
        raise SmokeError(f"镜像不存在或不是普通文件: {image}")
    product_doc = tomllib.loads(_read(PRODUCT / "product.toml").decode())
    storage = product_doc.get("platform", {}).get("storage", {})
    image_size_mib = storage.get("image_size_mib")
    if type(image_size_mib) is not int or image_size_mib <= 0:
        raise SmokeError("x86-desktop product.toml 缺少有效 image_size_mib")
    expected_bytes = (image_size_mib + 17) * 1024 * 1024
    image_size = image.stat().st_size
    if image_size != expected_bytes:
        raise SmokeError(f"原盘几何不符: {image_size} != {expected_bytes}")
    # fat_files also supports MBR-only ARM media. Require the protective MBR
    # before asking it to verify the two GPT copies and walk the EFI volume.
    with image.open('rb') as stream:
        stream.seek(450)
        if stream.read(1) != b'\xee':
            raise SmokeError('expected protective MBR for x86 desktop GPT')
    boot_files = fat_files(image, X86_BOOT_ENTRIES)
    efi, coff, machine = ARCHITECTURES['x86_64']
    efi_machine(boot_files[efi], coff, efi)
    elf_machine(boot_files['/KERNEL.ELF'], machine, '/KERNEL.ELF')
    rootfs = boot_files["/ROOTFS.CPI"]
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
    hotplug_debug = HOTPLUG_MARKER in files
    if hotplug_debug:
        if files[HOTPLUG_MARKER] != HOTPLUG_MARKER_BYTES:
            raise SmokeError("malformed x86 desktop hotplug debug marker")
        if crash_debug:
            raise SmokeError("crash and hotplug debug markers never share one disk")
        if not allow_hotplug:
            raise SmokeError("x86 desktop hotplug debug marker requires --hotplug-debug/--hotplug-negative")
    session_persistent = SESSION_MARKER in files
    if session_persistent:
        if files[SESSION_MARKER] != SESSION_MARKER_BYTES:
            raise SmokeError("malformed x86 desktop persistent session marker")
        if crash_debug or hotplug_debug:
            raise SmokeError("the persistent session marker never shares one disk with a debug fixture")
        if not allow_persistent:
            raise SmokeError("x86 desktop persistent session marker requires --persistent")
    text = files.get("etc/x86-exec.manifest", b"").decode("ascii")
    names = _manifest_names(text)
    if names != [*GUI_CHILDREN, "svcmgr", "berryctl"]:
        raise SmokeError(f"wrong desktop windows: {names}")
    for name, line in zip(names, text.splitlines()):
        elf = files.get(f"bin/{name}", b"")
        elf_machine(elf, machine, name)
        if len(elf) != int(line.split()[1]):
            raise SmokeError(f"manifest ELF mismatch: {name}")
    p = product_doc["product"]
    expected = product_files(p["form"], p["name"], p["board"], p["services"], p["capabilities"],
                             p["desktop"]["layer_install"])
    if any(files.get(name) != data for name, data in expected.items()):
        raise SmokeError("boot disk P1 / product mismatch")
    return dict(image_sha256=hashlib.sha256(_read(image)).hexdigest(), image_size=image_size,
                boot_parts={name: {"sha256": hashlib.sha256(data).hexdigest(),
                                   "size": len(data)} for name, data in boot_files.items()},
                rootfs_sha256=hashlib.sha256(rootfs).hexdigest(), manifest_names=names,
                crash_debug=crash_debug, hotplug_debug=hotplug_debug,
                session_persistent=session_persistent)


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


def _focused_semtree_text(lines: list[str]) -> str | None:
    """Decode the focused 52B SEMTREE record's inline label.

    tree_query_present rewrites the focused search record label from the same
    signed snapshot that emits SEMTREE.  This checks the actual record bytes,
    rather than treating ``input verified bytes=5`` as text proof by itself.
    """
    for line in lines:
        m = re.fullmatch(r"launcher: SEMTREE \d+ ([0-9a-fA-F]{104})", line)
        if not m:
            continue
        record = bytes.fromhex(m[1])
        if record[18] & 0x02 == 0:
            continue
        length = record[19]
        if length > 32 or any(record[20 + length:]):
            continue
        try:
            return record[20:20 + length].decode("utf-8")
        except UnicodeDecodeError:
            continue
    return None


def _prompt_after(serial_path: Path, mark: int, tolerant: bool) -> bool:
    """A fresh ``bsh> `` after ``mark``.  The 4.17 leg tolerates the kernel's
    USB HID trace lines that may follow the first prompt of a USB session."""
    data = serial_path.read_bytes()[mark:]
    return bool(re.search(rb"\nbsh> ", data)) if tolerant else data.endswith(b"\nbsh> ")


def _usb_input(boot: list[str], closed: str = "svcmgr: preload unready closed=0") -> tuple[bool, bool]:
    """Match guest HID presses/releases and the signed search slot, not the injected string alone."""
    found = USB_PREFIX + "controller found"
    if any(boot.count(line) != 1 for line in (found, USB_READY, "LAUNCH ok", closed)):
        return False, False
    launch = boot.index("LAUNCH ok")
    decoded = [(i, line) for i, line in enumerate(boot) if line.startswith(USB_PREFIX + "decoded=")]
    expected = [USB_PREFIX + suffix for key in KEY_SEQUENCE
                for suffix in (f"decoded=1 first={key:x}", "decoded=0")]
    hid = (boot.index(found) < boot.index(USB_READY) < launch and [line for _, line in decoded] == expected
           and launch < decoded[0][0] < decoded[-1][0] < boot.index(closed))
    # The four presentations (1, small 2, 3, 5) are all measured. Require a
    # stable node and length on both sides of the refused TextEdit. Only the
    # final successful readback emits its actual focused record, not GUI8.
    checks = [i for i, line in enumerate(boot) if line.startswith("launcher: input verified ")]
    queries = [i for i, line in enumerate(boot) if line.startswith("eco: tq seq=")]
    records = [i for i, line in enumerate(boot) if line.startswith("launcher: SEMTREE ")]
    if not hid or len(checks) != 4 or len(queries) != 4 or len(records) != 1:
        return hid, False
    if not (decoded[-1][0] < checks[0] < queries[0] < checks[1] < queries[1]
            < checks[2] < queries[2] < checks[3] < records[0] < queries[3] < boot.index(closed)):
        return hid, False
    record = re.fullmatch(r"launcher: SEMTREE (\d+) ([0-9a-f]{104})", boot[records[0]])
    last = RE_TQ_TREE.fullmatch(boot[queries[3]])
    if not record or not last or int(record[1]) >= int(last[4]):
        return hid, False
    wire = bytes.fromhex(record[2])
    node = int.from_bytes(wire[:4], "little")
    n = len(KEY_SEQUENCE)
    # P0 Text, Focus|TextEdit, Visible|Focused, non-empty bounds.
    focused = (node != 0 and wire[12:14] != b"\0\0" and wire[14:16] != b"\0\0"
               and wire[16:19] == bytes((2, 9, 3)) and wire[19] == n
               and all(boot[i] == f"launcher: input verified node={node} bytes={n} focused=1" for i in checks)
               and f"eco: tte input={node} p0=unchanged bytes={n}->{n}" in boot
               and _focused_semtree_text(boot) == KEY_SEQUENCE.decode("ascii"))
    return hid, focused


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


def _marker_state(serial: str, *, usb: bool = False,
                  usb_terminator: str = "svcmgr: preload unready closed=0") -> dict[str, object]:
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
    input_verified = [m for line in boot if (m := INPUT_VERIFIED.fullmatch(line))]
    input_tree_observed = (len(input_verified) == 1
                           and int(input_verified[0][2]) == len(KEY_SEQUENCE))
    usb_state = {}
    if usb:
        hid, focused = _usb_input(boot, usb_terminator)
        usb_state["usb_hid_sequence"] = hid
        input_tree_observed = focused and tree["tree_export"] and tree["signature_refused"]
    focused_search_text = _focused_semtree_text(boot)
    # During the launcher-live interval the keyboard stream belongs solely to
    # gui-inputd.  A line such as the historical ``bsh> erry`` is direct proof
    # that the kernel console consumed part of the QMP sequence and fails the
    # bridge receipt even if SEMTREE later reports the complete text.
    desktop_bsh_input_leak = any(re.fullmatch(r"bsh> \S.*", line) for line in boot)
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
    # 12.9f: the two ServiceFb leases are a kernel-recorded spawn grant; frame
    # leases stay masked from libc slots 5/6 and the raw VMO path stays silent.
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
        **usb_state,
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
        "input_verified": [m.group(0) for m in input_verified],
        "input_tree_observed": input_tree_observed,
        "focused_search_text": focused_search_text,
        "desktop_bsh_input_leak": desktop_bsh_input_leak,
        "desktop_input_no_bsh": not desktop_bsh_input_leak,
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


# ---- 4.13 hot stop/start fixture (per-generation receipts) -----------------

RE_SPAWN = re.compile(r"svcmgr: spawn (\S+) hp=([1-9]\d*)")
RE_GIFTS = re.compile(r"X86 bootstrap (\S+) gifts=([1-8])")
RE_MAPS = re.compile(r"X86 guifbd frame mapped rw-nx bytes=(\d+) va=0x([0-9a-f]+)")
RE_FLIP1 = re.compile(r"guifbd: GOP flip seq=1 slot=0 rgb=([0-9a-f]{8})")
RE_PRESENT1 = re.compile(r"svcmgr: boot frame presented seq=1 ns=(\d+)")
RE_FACE = re.compile(r"guifbd: F sid=ffff .* px=([1-9]\d*)")
RE_ATTACH = re.compile(r"svcmgr: WM shell attached sid=([1-9]\d*)")
RE_LAUNCH = re.compile(r"LAUNCH v=1 wmax=[1-9]\d* ([1-9]\d*)x([1-9]\d*) input=(\d+)")
RE_WINDOW = re.compile(r"gui-wmd: win \+ id=([1-9]\d*) layer=[01] [1-9]\d*x[1-9]\d*\+\d+\+\d+")
RE_POLICY = re.compile(r"eco: tier policy applied cpu=\d+ mem=\d+ gpu=1 effects=2 refresh=60 fps=60 "
                       r"freeze=0 deep_idle=0")
RE_REAP = re.compile(r"svcmgr: reap (\S+) code=(-?\d+)")
GFX_BACKEND = "eco: gfx backend=ramfb consumer=guifbd gen=0 gpu_kind=2D G=1 E=2 anim_ms=150"
GFX_CONSUMER = "eco: gfx consumer=gui-wmd gen=0 gpu_kind=2D G=1 E=2 anim_ms=150"
PANEL = "PANEL ok hz=60 ns=16666667"
SUBSCRIBED = "launcher: table subscribed"
DETACHED = "svcmgr: WM shell detached"
ROLLED_BACK = "svcmgr: preload rolled back"
GRANTS_REVOKED = "X86 init grants revoked"
GEN_GIFTS = [8, 6, 8, 8]
CHILD_SPEAKERS = ("guifbd", "gui-wmd", "gui-inputd", "launcher", "berryctl")


def _frame_size(fb: str | None) -> int:
    geometry = re.fullmatch(r"svcmgr: GOP fbinfo (\d+)x(\d+) stride=(\d+) fmt=[01]", fb or "")
    if not geometry:
        return 0
    w, h, stride = map(int, geometry.groups())
    return (stride * h + 4095) & ~4095 if stride >= 4 * w and stride % 4 == 0 else 0


def _live_receipt(seg: list[str], fb: str | None) -> dict[str, object]:
    """One generation's live desktop, judged only inside its own segment.

    Same evidence as the production probe: distinct spawns, bootstrap gift
    counts, three equal tier receipts, both gfx consumers, the PS/2 keyboard
    service, WM_ROLE_SHELL attach, GETINFO, three windows, the table
    subscription, the 60 Hz panel, both ServiceFb frame mappings, the splash
    flip/present pair and guifbd's client-frame trace before ``LAUNCH ok``.
    """
    spawns = [m.groups() for line in seg if (m := RE_SPAWN.fullmatch(line))]
    gifts = [(m[1], int(m[2])) for line in seg if (m := RE_GIFTS.fullmatch(line))]
    policies = [line for line in seg if line.startswith("eco: tier policy applied ")]
    maps = [(int(m[1]), m[2]) for line in seg if (m := RE_MAPS.fullmatch(line))]
    flips = [m[1] for line in seg if (m := RE_FLIP1.fullmatch(line))]
    presented = [int(m[1]) for line in seg if (m := RE_PRESENT1.fullmatch(line))]
    faces = [i for i, line in enumerate(seg) if RE_FACE.search(line)]
    attach = [line for line in seg if RE_ATTACH.fullmatch(line)]
    launch = [m.groups() for line in seg if (m := RE_LAUNCH.fullmatch(line))]
    windows = [m[1] for m in (RE_WINDOW.fullmatch(line) for line in seg) if m]
    tier = (len(policies) == 3 and len(set(policies)) == 1 and RE_POLICY.fullmatch(policies[0]) is not None
            and not any("tier receipt unavailable" in line for line in seg)
            and GFX_BACKEND in seg and GFX_CONSUMER in seg and KEYBOARD in seg)
    size = _frame_size(fb)
    mapped = (0 < size <= 4 << 20 and ("guifbd", 8) in gifts
              and maps == [(size, "71400000"), (size, "71800000")]
              and gifts.index(("guifbd", 8)) < next(i for i, l in enumerate(seg) if RE_MAPS.fullmatch(l)))
    wm = ([n for n, _ in spawns] == list(GUI_CHILDREN) and len({hp for _, hp in spawns}) == 4
          and fb is not None and len(attach) == len(launch) == 1 and "gui-wmd: up" in seg
          and launch[0][0] == fb.split()[3].split("x")[0] and launch[0][1] == fb.split()[3].split("x")[1]
          and LAUNCHER_GIFTS in seg
          and seg.index("gui-wmd: up") < seg.index(attach[0])
          < seg.index(LAUNCHER_GIFTS) < seg.index(next(l for l in seg if RE_LAUNCH.fullmatch(l))))
    negotiation = (wm and tier and gifts == list(zip(GUI_CHILDREN, GEN_GIFTS))
                   and len(windows) == 3 and len(set(windows)) == 3 and SUBSCRIBED in seg and PANEL in seg
                   and seg.index(next(l for l in seg if RE_LAUNCH.fullmatch(l))) < seg.index(next(l for l in seg if RE_WINDOW.fullmatch(l)))
                   < seg.index(SUBSCRIBED) < seg.index(PANEL))
    flip_line = next((l for l in seg if RE_FLIP1.fullmatch(l)), None)
    present_line = next((l for l in seg if RE_PRESENT1.fullmatch(l)), None)
    boot_present = (mapped and flip_line is not None and present_line is not None and len(flips) == 1
                    and len(presented) == 1
                    and seg.index(next(l for l in seg if RE_MAPS.fullmatch(l) and l.endswith("va=0x71800000")))
                    < seg.index(flip_line) < seg.index(present_line))
    client_frame = ("LAUNCH ok" in seg and bool(faces) and faces[0] < seg.index("LAUNCH ok")
                    and VMO_FAILURE not in seg)
    return dict(negotiation=negotiation, tier_receipt=tier, wm_client_accepted=wm,
                frame_vmar=mapped, boot_present=boot_present, expected_rgb=flips[0] if flips else None,
                client_frame=client_frame, launcher_start="LAUNCH ok" in seg,
                spawns=[f"{n} hp={hp}" for n, hp in spawns],
                gifts=[[name, count] for name, count in gifts], windows=windows,
                policies=policies, boot_flips=[l for l in seg if RE_FLIP1.fullmatch(l)],
                boot_feedback=[l for l in seg if RE_PRESENT1.fullmatch(l)])


def _stop_receipt(seg: list[str]) -> dict[str, object]:
    """Hot-stop receipts between a live marker and the generation's terminator.

    The kernel revokes the launcher's lease names during its reap; the WM
    DETACH is confirmed before wmd is reaped and the kernel releases guifbd's
    frame pair during the last reap; the four reaps come in reverse start
    order, each exactly once.
    """
    reaps = [(m[1], int(m[2])) for line in seg if (m := RE_REAP.fullmatch(line))]
    detached = seg.count(DETACHED) == 1 and not any(
        line.startswith('svcmgr: WM detach failed') for line in seg)
    leases = seg.count(LEASES_REVOKED)
    released = seg.count(FRAMES_RELEASED)

    def at(needle: str) -> int:
        return seg.index(needle) if needle in seg else -1

    i_detach, i_lease, i_release = at(DETACHED), at(LEASES_REVOKED), at(FRAMES_RELEASED)
    i_launcher, i_wmd = at("svcmgr: reap berry-launcher code=-9"), at("svcmgr: reap gui-wmd code=-9")
    i_inputd, i_guifbd = at("svcmgr: reap gui-inputd code=-9"), at("svcmgr: reap guifbd code=-9")
    ordered = (detached and reaps == [(n, -9) for n in reversed(GUI_CHILDREN)]
               and leases == released == 1
               and 0 <= i_lease < i_launcher < i_detach < i_wmd < i_inputd < i_release < i_guifbd)
    return dict(detached=detached, reaps=[f"{n} code={c}" for n, c in reaps], ordered=ordered,
                lease_revocations=leases, frame_releases=released)


def _hotplug_state(serial: str) -> dict[str, object]:
    lines = serial.rsplit("BERRY x86 EFI kernel ok\n", 1)[-1].splitlines()
    boot = lines[:lines.index("X86 bsh pages ready")] if "X86 bsh pages ready" in lines else lines
    fb = next((line for line in boot if re.fullmatch(
        r"svcmgr: GOP fbinfo [1-9]\d*x[1-9]\d* stride=[1-9]\d* fmt=[01]", line)), None)
    begins = [(i, int(m[1])) for i, line in enumerate(boot) if (m := HOT_BEGIN.fullmatch(line))]
    lives = [(i, int(m[1])) for i, line in enumerate(boot) if (m := HOT_LIVE.fullmatch(line))]
    stops = [(i, int(m[1])) for i, line in enumerate(boot) if (m := HOT_STOP.fullmatch(line))]
    rolled = boot.index(ROLLED_BACK) if ROLLED_BACK in boot else -1
    structure = ([g for _, g in begins] == [1, 2] and [g for _, g in lives] == [1, 2]
                 and [g for _, g in stops] == [1] and rolled >= 0
                 and begins[0][0] < lives[0][0] < stops[0][0] < begins[1][0] < lives[1][0] < rolled)
    state: dict[str, object] = dict(structure=structure, gop_vmo=fb, generations=len(begins))
    if not structure:
        return state
    seg1_live, seg1_stop = boot[begins[0][0]:lives[0][0] + 1], boot[lives[0][0] + 1:stops[0][0] + 1]
    seg2_live, seg2_stop = boot[begins[1][0]:lives[1][0] + 1], boot[lives[1][0] + 1:rolled + 1]
    live1, live2 = _live_receipt(seg1_live, fb), _live_receipt(seg2_live, fb)
    stop1, stop2 = _stop_receipt(seg1_stop), _stop_receipt(seg2_stop)
    # Between the two generations no desktop child speaks: nothing is left running.
    quiet = not any(line.split(":")[0] in CHILD_SPEAKERS for line in boot[stops[0][0] + 1:begins[1][0]])
    # Generation 2 is live when init proves every generation-1 process name
    # dead; that proof precedes generation 2's own reverse stop.
    stale_line = (DETACHED in seg2_stop and seg2_stop.count(HOT_STALE) == 1
                  and seg2_stop.index(HOT_STALE) < seg2_stop.index(DETACHED))
    diag = [line for line in boot if line.startswith("READY_DIAG ")]
    ready = dict(word.split("=", 1) for word in diag[0].split()[1:] if "=" in word) if len(diag) == 1 else {}
    debug_lines = [line for line in boot if line.startswith("DEBUG ")]
    stopped = bool(live1["negotiation"] and live1["client_frame"] and stop1["ordered"] and quiet)
    state.update(
        structure=structure, generations=len(begins), gop_vmo=fb,
        gen1=live1, gen2=live2, stop1=stop1, stop2=stop2,
        hot_stop=stopped,
        hot_stale=bool(stale_line and stop2["ordered"]),
        hot_restart=bool(stopped and live2["negotiation"] and live2["client_frame"]),
        quiet_window=quiet,
        debug_lines=debug_lines, debug_baseline=_debug_baseline(debug_lines),
        crash_trigger="svcmgr: crash trigger armed" in boot,
        rolled_back=ROLLED_BACK in boot,
        grants_revoked=GRANTS_REVOKED in boot and boot.index(GRANTS_REVOKED) > rolled,
        ready_diag=ready, shell_restored="X86 bsh pages ready" in lines and "bsh> " in serial,
        shell_ipc=(lines.count("VMO ok create/map/read/write") == 2
                   and lines.count("IPC ok create/send/recv/wait") == 1),
        lines=len(lines),
    )
    return state


def _hotplug_receipt(out: Path, artifact: dict) -> dict:
    serial = _read(out / "serial.log")
    state = _hotplug_state(serial.decode("utf-8", "replace").replace("\r\n", "\n"))
    state["serial_sha256"] = hashlib.sha256(serial).hexdigest()
    faces = {}
    for tag, stem in (("", "boot"), ("2", "boot2")):
        face, launch = out / f"{stem}.ppm", out / f"launch{tag}.ppm"
        rgb = _boot_rgb(face, state.get("gop_vmo"))
        gen = state.get(f"gen{tag or '1'}", {})
        faces[tag] = dict(boot_rgb=rgb, boot_pixels=bool(gen.get("boot_present") and rgb == gen.get("expected_rgb")),
                          launch_nonblank=_frame_nonblank(launch),
                          launch_sha256=hashlib.sha256(_read(launch)).hexdigest() if launch.is_file() else None,
                          boot_sha256=hashlib.sha256(_read(face)).hexdigest() if face.is_file() else None)
    frame = out / "frame.ppm"
    state["frame_nonblank"] = _frame_nonblank(frame)
    state["frame_sha256"] = hashlib.sha256(_read(frame)).hexdigest() if frame.is_file() else None
    state["boot_pixels"] = faces[""]["boot_pixels"]
    state["boot_pixels2"] = faces["2"]["boot_pixels"]
    state["launch_nonblank"] = faces[""]["launch_nonblank"]
    state["launch_nonblank2"] = faces["2"]["launch_nonblank"]
    for key in ("boot_sha256", "boot_rgb"):
        state[key] = faces[""][key]
        state[key + "2"] = faces["2"][key]
    state["launch_sha256"] = faces[""]["launch_sha256"]
    state["launch_sha2562"] = faces["2"]["launch_sha256"]
    state["ps2_shell_roundtrip"] = bool(re.search(r"bsh> echo ([0-9a-f]{12})\n\1\nbsh> ", serial.decode("utf-8", "replace").replace("\r\n", "\n")))
    state.update(artifact)
    g1, g2, s2 = state["gen1"], state["gen2"], state["stop2"]
    diag = state["ready_diag"]
    tier_wm = bool(g1["negotiation"] and g2["negotiation"])
    frame_present = bool(state["boot_pixels"] and state["boot_pixels2"])
    client_frame = bool(g1["client_frame"] and g2["client_frame"]
                        and state["launch_nonblank"] and state["launch_nonblank2"])
    hot_stop = bool(state["hot_stop"])
    hot_restart = bool(hot_stop and state["hot_restart"] and state["hot_stale"])
    teardown = (bool(s2["ordered"]) and state["rolled_back"] and state["grants_revoked"]
                and state["shell_restored"] and state["shell_ipc"] and state["ps2_shell_roundtrip"]
                and diag.get("state") == "UNREADY" and diag.get("target") == "vblk"
                and diag.get("policy") == "required" and diag.get("form") == "desktop")
    reasons = []
    if not hot_stop:
        reasons.append("Generation 1 hot stop receipts incomplete (DETACH, reverse reaps, lease/frame release, stale names)")
    if not hot_restart:
        reasons.append("Restart requires an acknowledged stop, a live generation 2 and rejection of stale names")
    if not teardown:
        reasons.append("Final rollback did not restore bsh (reverse reaps, grants revoked, READY_DIAG, PS/2 echo)")
    reasons.append("SEMTREE, input bridge and the crash rollback are not part of the hotplug fixture")
    verdicts = dict(tier_wm=tier_wm, frame_present=frame_present, client_frame=client_frame,
                    hot_stop=hot_stop, hot_restart=hot_restart, bounded_teardown=teardown)
    return dict(schema=SCHEMA, leg=_leg_name(artifact), status="NOT_PROVEN", runtime="OVMF/q35/TCG",
                crash_debug=bool(state.get("crash_debug")), debug_selector=bool(state.get("debug_selector")),
                debug_gate_negative="NOT_RUN",
                hotplug=True, hotplug_debug=True, hot_gate_negative="NOT_RUN", generations=state["generations"],
                hot_stop="PASS" if hot_stop else "NOT_PROVEN",
                hot_restart="PASS" if hot_restart else "NOT_PROVEN",
                session_persistent=False, persistent_session="NOT_RUN", desktop_stop="NOT_RUN",
                stop_control="NOT_RUN", persistent_gate_negative="NOT_RUN", desktop_stop_ignored="NOT_RUN",
                tier_wm="PASS" if tier_wm else "NOT_PROVEN", reasons=reasons,
                frame_present="PASS" if frame_present else "NOT_PROVEN",
                input_bridge="NOT_PROVEN",
                supervisor_rollback="NOT_RUN(reason=hotplug fixture: crash path not exercised)",
                bounded_teardown="PASS" if teardown else "NOT_PROVEN",
                client_frame="PASS" if client_frame else "NOT_PROVEN", evidence=state,
                semtree="NOT_PROVEN", signature_refused="NOT_PROVEN",
                not_proven=[key for key, ok in verdicts.items() if not ok] + ["semtree", "input_bridge"])


# ---- 4.17 persistent desktop session (explicit image variant) -------------

def _control_page(serial: str, *, persistent: bool) -> dict[str, object]:
    """Two kernel receipts, within this boot only. Never retain a raw env value."""
    lines = serial.rsplit("BERRY x86 EFI kernel ok\n", 1)[-1].splitlines()
    boot = lines[:lines.index("X86 bsh pages ready")] if "X86 bsh pages ready" in lines else lines
    initial, final = ((CONTROL_GRANTED, CONTROL_ERASED) if persistent
                      else (CONTROL_DENIED, CONTROL_ABSENT))
    # The env receive follows argv and precedes main. The P1 snapshot is
    # init's last output, *before* kernel revocation (not the GUI ledger).
    def once(value: str) -> int:
        return boot.index(value) if boot.count(value) == 1 else -1

    def single_prefix(prefix: str) -> int:
        hits = [i for i, line in enumerate(boot) if line.startswith(prefix)]
        return hits[0] if len(hits) == 1 else -1

    start = once(SESSION_BEGIN) if persistent else single_prefix("svcmgr: spawn guifbd hp=")
    end = (single_prefix("svcmgr: desktop stop residue=") if persistent
           else once("svcmgr: preload unready closed=0"))
    ordered = (serial.count(CONTROL_PREFIX) == 2
               and 0 <= once("X86 bootstrap svcmgr gifts=2") < once(initial)
               < single_prefix("svcmgr: GOP fbinfo ") < start < once("LAUNCH ok")
               < end < once(ROLLED_BACK) < single_prefix("READY_DIAG ")
               < once(final) < once(GRANTS_REVOKED))
    return dict(granted=once(CONTROL_GRANTED) >= 0, denied=once(CONTROL_DENIED) >= 0,
                erased=once(CONTROL_ERASED) >= 0, absent=once(CONTROL_ABSENT) >= 0,
                env_exposed=CONTROL_ENV in serial, ordered=ordered,
                valid=ordered and CONTROL_ENV not in serial)


def _persistent_state(serial: str) -> dict[str, object]:
    """One persistent session, judged on ordered receipts only.

    READY follows the real launcher acknowledgement and guifbd's client
    frame; the desktop then holds with the USB HID keyboard owned by
    gui-inputd and the launcher while the signed TREE_QUERY rounds observe
    the typed keys (12.9m topology: the i8042 model alone cannot carry five
    keys into the launcher);
    no GUI child is reaped before the explicit stop; the stop segment carries the
    same kernel and init receipts as the 4.13 hot stop; bsh returns last.
    """
    lines = serial.rsplit("BERRY x86 EFI kernel ok\n", 1)[-1].splitlines()
    boot = lines[:lines.index("X86 bsh pages ready")] if "X86 bsh pages ready" in lines else lines
    base = _marker_state(serial, usb=True, usb_terminator=TREE_REAPED)
    begins = [i for i, line in enumerate(boot) if line == SESSION_BEGIN]
    readies = [i for i, line in enumerate(boot) if line == SESSION_READY]
    stops = [i for i, line in enumerate(boot) if STOP_LINE.fullmatch(line)]
    launch = boot.index("LAUNCH ok") if "LAUNCH ok" in boot else -1
    faces = [i for i, line in enumerate(boot) if RE_FACE.search(line)]
    requested = boot.index(STOP_REQUESTED) if STOP_REQUESTED in boot else -1
    accepted = boot.index(STOP_ACCEPTED) if STOP_ACCEPTED in boot else -1
    control = _control_page(serial, persistent=True)
    structure = (control["valid"] and len(begins) == len(readies) == len(stops) == 1
                 and launch >= 0 and bool(faces)
                 and boot.count(STOP_REQUESTED) == boot.count(STOP_ACCEPTED) == boot.count(TREE_REAPED) == 1
                 and sum(line.startswith("svcmgr: desktop stop residue=") for line in boot) == 1
                 and faces[0] < launch and begins[0] < launch < readies[0] < requested < accepted < stops[0]
                 and base["usb_hid_sequence"])
    state: dict[str, object] = dict(structure=structure, control_page=control, gop_vmo=base["gop_vmo"],
                                    ready_lines=len(readies), stop_requested=requested >= 0, stop_accepted=accepted >= 0)
    if not structure:
        return state
    reaps = [i for i, line in enumerate(boot) if RE_REAP.fullmatch(line)]
    gui_reaps = [i for i in reaps if boot[i].split()[2] != TREE_CLIENT]
    tree_reap = boot.index(TREE_REAPED) if TREE_REAPED in boot else -1
    verified = [i for i, line in enumerate(boot) if INPUT_VERIFIED.fullmatch(line)]
    decoded = [i for i, line in enumerate(boot) if line.startswith(USB_PREFIX + "decoded=")]
    # The exporter is reaped before the stop; every GUI reap follows it.
    late_reaps = (0 <= tree_reap < requested and len(gui_reaps) == 4
                  and all(accepted < i for i in gui_reaps))
    stop = _stop_receipt(boot[requested:stops[0] + 1])
    stop["residue_line"] = boot[stops[0]]
    stop["kernel_latch_first"] = boot[requested + 1] == STOP_ACCEPTED
    # Keys are typed only once READY is on the wire: every HID decode and
    # every check follow READY and precede the stop.
    keys_after_ready = (bool(decoded) and bool(verified)
                        and readies[0] < decoded[0] <= decoded[-1] < verified[0] < requested)
    input_ok = (base["input_tree_observed"] and base["focused_search_text"] == KEY_SEQUENCE.decode("ascii")
                and keys_after_ready)
    state.update(
        late_reaps=late_reaps, stop=stop, tree_reap=tree_reap,
        input_verified=base["input_verified"], usb_hid_sequence=base["usb_hid_sequence"],
        keys_after_ready=keys_after_ready, input_ok=input_ok,
        debug_lines=base["debug_lines"], debug_baseline=base["debug_baseline"],
        lines=len(lines),
    )
    return state


def _persistent_receipt(out: Path, artifact: dict, input_injection: dict | None) -> dict:
    serial = _read(out / "serial.log")
    text = serial.decode("utf-8", "replace").replace("\r\n", "\n")
    base = _marker_state(text, usb=True, usb_terminator=TREE_REAPED)
    state = dict(base)
    state.update(_persistent_state(text))
    state["serial_sha256"] = hashlib.sha256(serial).hexdigest()
    fb = state.get("gop_vmo")
    face = out / "boot.ppm"
    state["boot_sha256"] = hashlib.sha256(_read(face)).hexdigest() if face.is_file() else None
    state["boot_rgb"] = _boot_rgb(face, fb)
    state["boot_pixels"] = base["boot_present"] and state["boot_rgb"] == base["expected_rgb"]
    for key, name in (("session", "session.ppm"), ("launch", "launch.ppm"), ("frame", "frame.ppm")):
        path = out / name
        state[f"{key}_nonblank"] = _frame_nonblank(path)
        state[f"{key}_sha256"] = hashlib.sha256(_read(path)).hexdigest() if path.is_file() else None
    # The kernel's USB HID trace lines (capped) may trail the first prompt;
    # they are not bsh output and are dropped before the roundtrip check.
    clean = re.sub(r"X86 USB HID UHCI [^\n]*\n", "", text)
    state["shell_roundtrip"] = bool(re.search(r"bsh> echo ([0-9a-f]{12})\n\1\nbsh> ", clean))
    state.update(artifact)
    client_present = bool(base["negotiation"] and base["frame_lease"] and base["client_frame"]
                          and base["launcher_start"] and state["launch_nonblank"])
    state["client_present"] = client_present
    injection = input_injection or {}
    stop = state.get("stop") or {}
    stop_control = (artifact.get("session_persistent") is True and artifact.get("debug_selector") is True
                    and state["control_page"]["valid"] and stop.get("kernel_latch_first") is True
                    and injection.get("stop_command") == "desktop-stop"
                    and injection.get("stop_transport") == STOP_TRANSPORT
                    and injection.get("stop_sent") is True and bool(state.get("stop_requested")))
    session = bool(artifact.get("session_persistent") and artifact.get("debug_selector")
                   and state.get("structure")) and bool(
        base["negotiation"] and base["frame_lease"] and base["client_frame"] and base["launcher_start"]
        and state["boot_pixels"] and base["desktop_input_no_bsh"] and state.get("late_reaps")
        and base["debug_baseline"] and base["input_source"] and state["session_nonblank"])
    input_bridge = bool(session and state.get("input_ok")
                        and injection.get("sent") is True
                        and injection.get("sequence") == KEY_SEQUENCE.decode("ascii")
                        and injection.get("transport") == USB_TRANSPORT)
    desktop_stop = bool(state.get("structure")) and bool(
        stop.get("ordered") and stop.get("kernel_latch_first") and base["rollback"] and base["wm_detached"]
        and stop.get("residue_line") == "svcmgr: desktop stop residue=0 stale=17/17")
    diag = base["ready_diag"]
    console = bool(base["shell_restored"] and base["shell_ipc"] and state["shell_roundtrip"]
                   and injection.get("shell_transport") == SHELL_TRANSPORT
                   and injection.get("shell_typed") is True
                   and diag.get("state") == "UNREADY" and diag.get("target") == "vblk"
                   and diag.get("policy") == "required" and diag.get("form") == "desktop")
    semtree = bool(base["semtree"])
    signature = bool(base["signature_refused"])
    verdicts = dict(persistent_session=session, input_bridge=input_bridge, desktop_stop=desktop_stop,
                     console_restored=console, semtree=semtree, signature_refused=signature)
    reasons = []
    if not state["control_page"]["valid"]:
        reasons.append("Missing or invalid read-only init loan, one-shot env, stop read or page wipe")
    if not session:
        reasons.append("READY after the live desktop (tier/WM/frame/client frame, keyboard with the launcher) not proven")
    if not input_bridge:
        reasons.append("Typed keys were not observed in the focused launcher search while the session held")
    if not desktop_stop:
        reasons.append("Explicit stop did not produce the 4.13 hot-stop receipts (DETACH, reverse reaps, lease/frame release, residue=0 stale=17/17)")
    if not console:
        reasons.append("bsh did not regain the console after the stop (grants revoked, READY_DIAG, keyboard echo)")
    if not semtree or not signature:
        reasons.append("Signed TREE_QUERY export or the refused tampered TextEdit was not proven during the hold")
    proven = all(verdicts.values()) and stop_control
    return dict(schema=SCHEMA, leg=_leg_name(artifact), status="PASS" if proven else "NOT_PROVEN", runtime=USB_RUNTIME,
                crash_debug=False, debug_selector=True, debug_gate_negative="NOT_RUN",
                hotplug=False, hotplug_debug=False, hot_gate_negative="NOT_RUN",
                session_persistent=True,
                persistent_session="PASS" if session else "NOT_PROVEN",
                stop_control="PASS" if stop_control else "NOT_PROVEN",
                persistent_gate_negative="NOT_RUN", desktop_stop_ignored="NOT_RUN",
                desktop_stop="PASS" if desktop_stop else "NOT_PROVEN",
                console_restored="PASS" if console else "NOT_PROVEN",
                tier_wm="PASS" if base["negotiation"] else "NOT_PROVEN",
                frame_present="PASS" if state["boot_pixels"] else "NOT_PROVEN",
                input_bridge="PASS" if input_bridge else "NOT_PROVEN",
                client_frame="PASS" if client_present else "NOT_PROVEN",
                semtree="PASS" if semtree else "NOT_PROVEN",
                signature_refused="PASS" if signature else "NOT_PROVEN",
                supervisor_rollback="NOT_RUN(reason=persistent session: failure path not exercised)",
                bounded_teardown="NOT_RUN(reason=persistent session: the bounded probe is not this leg)",
                reasons=reasons, evidence=state, input_injection=injection,
                not_proven=[key for key, ok in verdicts.items() if not ok]
                + ([] if stop_control else ["stop_control"]))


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
        f"svcmgr: WM shell attached sid=1\n{LAUNCHER_GIFTS}\n"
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
    assert not _marker_state(negotiated.replace(LAUNCHER_GIFTS, LAUNCHER_GIFTS.replace("gifts=8", "gifts=5")))["negotiation"]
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
    live_input = live + "launcher: input verified node=214 bytes=5 focused=1\n"
    assert _marker_state(live_input)["input_tree_observed"]
    assert _marker_state(live_input)["desktop_input_no_bsh"]
    split = _marker_state(live_input + "bsh> erry\n")
    assert split["desktop_bsh_input_leak"] and not split["desktop_input_no_bsh"]
    assert not _marker_state(live_input.replace("bytes=5", "bytes=4"))["input_tree_observed"]
    assert not _marker_state(live_input + "launcher: input verified node=214 bytes=5 focused=1\n")["input_tree_observed"]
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
    for dropped in (policy, "effects=2", "WM shell attached", "LAUNCH v=1", "gifts=8", "id=2",
                    "table subscribed", "PANEL ok", "1280x800", "consumer=guifbd", "consumer=gui-wmd"):
        assert not _marker_state(negotiated.replace(dropped, "", 1))["negotiation"], dropped
    assert not _marker_state("X86 bsh pages ready\n" + negotiated)["negotiation"]
    tree = "LAUNCH ok\nlauncher: SEMTREE 0 " + "ab" * 52 + "\nlauncher: SEMTREE end n=1 p=1\n"
    assert _marker_state(tree)["semtree"] and _marker_state(tree)["launcher_start"]
    assert not _marker_state(tree.replace("n=1", "n=2"))["semtree"]
    assert not _marker_state("X86 bsh pages ready\n" + tree)["launcher_start"]
    focused = bytearray(52)
    focused[0:4] = (214).to_bytes(4, "little")
    focused[4:8] = (1).to_bytes(4, "little")
    focused[8:10] = (0).to_bytes(2, "little")
    focused[10:12] = (0).to_bytes(2, "little")
    focused[12:14] = (800).to_bytes(2, "little")
    focused[14:16] = (80).to_bytes(2, "little")
    focused[18] = 0x03  # visible + focused
    focused[19] = len(KEY_SEQUENCE)
    focused[20:25] = KEY_SEQUENCE
    focused_tree = "launcher: SEMTREE 0 " + bytes(focused).hex() + "\nlauncher: SEMTREE end n=1 p=1\n"
    assert _marker_state(focused_tree)["focused_search_text"] == "berry"
    assert _marker_state(focused_tree.replace("6265727279", "626c756572"))["focused_search_text"] == "bluer"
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
    # USB: four actual presentations, not four injected keys. Only the final
    # signed snapshot supplies a record; a length-only or PS/2 proof must fail.
    focused[16:18] = bytes((2, 9))
    record = f"launcher: SEMTREE 9 {focused.hex()}\n"
    debug = ("DEBUG gate on build=userdebug\nDEBUG target entry=0x1 addr=0x2 cr3=0x3 tid=0x4\n"
             "DEBUG stop kind=swbreak vec=3 rax=0x0\nDEBUG target exited\n")
    usb = debug + "X86 bsh console=ps2+gop\n" + USB_PREFIX + "controller found\n" + USB_READY + "\n" + live
    usb += "".join(f"{USB_PREFIX}decoded=1 first={key}\n{USB_PREFIX}decoded=0\n"
                   for key in ("62", "65", "72", "72", "79"))
    for line in (reads.removeprefix("LAUNCH ok\n") + refused.replace("0->0", "5->5")).splitlines():
        if line.startswith("eco: tq seq="):
            usb += "launcher: input verified node=214 bytes=5 focused=1\n"
        if line.startswith("eco: tq seq=5 "):
            usb += record
        usb += line + "\n"
    usb += TREE_DONE + "\nsvcmgr: preload unready closed=0\n" + undo.replace(
        "svcmgr: reap gui-wmd", "svcmgr: WM shell detached\nsvcmgr: reap gui-wmd")
    usb += "X86 bsh pages ready\nVMO ok create/map/read/write\n" + "VMO ok create/map/read/write\nIPC ok create/send/recv/wait\nbsh> "
    assert not _marker_state(usb)["input_tree_observed"], "a USB trace cannot relax the default parser"
    for old, new in ((USB_READY, ""), ("LAUNCH ok", ""), ("first=72", "first=79"),
                     (USB_PREFIX + "decoded=0\n", ""), ("bytes=5 focused=1", "bytes=0 focused=1"),
                     ("6265727279", "626c756572"), ("02090305", "02090105"), ("02090305", "02010305"),
                     ("SEMTREE 9 d6", "SEMTREE 9 d7"), ("SEMTREE 9 ", "SEMTREE 18 "),
                     (record, ""), (record, record * 2), ("5->5", "5->4"), ("SignatureRequired", "Ok")):
        assert old in usb and not _marker_state(usb.replace(old, new, 1), usb=True)["input_tree_observed"], old
    for flag in ("--no-enter", "--crash-debug", "--negative-debug", "--hotplug-debug", "--hotplug-negative"):
        try:
            main(["--usb-keyboard", flag])
        except SmokeError as exc:
            assert "--usb-keyboard" in str(exc)
        else:
            raise AssertionError(f"accepted USB combined with {flag}")
    with tempfile.TemporaryDirectory(prefix="berry-x86-desktop-smoke-") as td:
        frame = Path(td) / "frame.ppm"
        frame.write_bytes(b"P6\n2 2\n255\n" + b"\x01\x02\x03" * 4)
        assert not _frame_nonblank(frame)
        frame.write_bytes(_read(frame)[:-1] + b"\x04")
        assert _frame_nonblank(frame)
        out = Path(td)
        (out / "launch.ppm").write_bytes(_read(frame))
        (out / "serial.log").write_text(usb)
        artifact = dict(usb_keyboard=True, debug_selector=True, crash_debug=False, hotplug_debug=False)
        injected = dict(transport=USB_TRANSPORT, sequence="berry", sent=True)
        receipt = _receipt(out, artifact, injected)
        assert receipt["runtime"] == USB_RUNTIME and receipt["input_bridge"] == "PASS"
        assert receipt["status"] == "NOT_PROVEN" and receipt["evidence"]["focused_search_text"] == "berry"
        assert _receipt(out, artifact, dict(injected, sent=False))["input_bridge"] == "NOT_PROVEN"
        assert _receipt(out, artifact, dict(injected, transport="QMP input-send-event"))["input_bridge"] == "NOT_PROVEN"
        assert _receipt(out, dict(artifact, debug_selector=False), injected)["input_bridge"] == "NOT_PROVEN"
        (out / "serial.log").write_text(usb.replace("LAUNCH ok\n", "LAUNCH ok\nbsh> erry\n"))
        assert _receipt(out, artifact, injected)["input_bridge"] == "NOT_PROVEN"
        assert _boot_rgb(frame, "svcmgr: GOP fbinfo 2x2 stride=8 fmt=1")
        assert not _boot_rgb(frame, "svcmgr: GOP fbinfo 3x2 stride=12 fmt=1")
        frame.write_bytes(_read(frame)[:-1])
        assert not _frame_nonblank(frame)
    # 4.13 hot stop/start fixture: two generations under one init, each judged
    # inside its own segment; the kernel receipts and the stale-name proof
    # are ordered receipts, not a status copy.
    def hot_segment(n, rgb):
        seg = [f"svcmgr: hotplug gen={n} begin", policy.strip(), policy.strip(), policy.strip(),
               GFX_BACKEND, GFX_CONSUMER, "gui-wmd: up", KEYBOARD]
        for i, (name, g) in enumerate(zip(GUI_CHILDREN, (8, 6, 8, 8))):
            if i == 3:
                seg += ["X86 guifbd frame mapped rw-nx bytes=4096000 va=0x71400000",
                        "X86 guifbd frame mapped rw-nx bytes=4096000 va=0x71800000",
                        f"guifbd: GOP flip seq=1 slot=0 rgb={rgb}",
                        "svcmgr: boot frame presented seq=1 ns=100",
                        "svcmgr: WM shell attached sid=1"]
            seg += [f"X86 bootstrap {name} gifts={g}", f"svcmgr: spawn {name} hp={40 + 10 * n + i}"]
        seg += ["LAUNCH v=1 wmax=15 1280x800 input=0"]
        seg += [f"gui-wmd: win + id={i} layer=1 1280x54+0+0" for i in range(1, 4)]
        seg += ["launcher: table subscribed", PANEL,
                "guifbd: F sid=ffff cls=SysFace full=1 k=0 r0=0,0+1280+800 px=1024000 rp=0", "LAUNCH ok",
                f"svcmgr: hotplug gen={n} live mask=0x0f"]
        return seg

    def hot_stop(terminator):
        return [LEASES_REVOKED, "svcmgr: reap berry-launcher code=-9", DETACHED,
                "svcmgr: reap gui-wmd code=-9", "svcmgr: reap gui-inputd code=-9",
                FRAMES_RELEASED, "svcmgr: reap guifbd code=-9", terminator]

    stop1 = "svcmgr: hotplug gen=1 stop residue=0 stale=17/17"
    challenge = secrets.token_hex(6)
    fb_line = "svcmgr: GOP fbinfo 1280x800 stride=5120 fmt=1"

    def hot_text_with(rgb1, rgb2):
        return "\n".join(
            ["X86 bootstrap svcmgr gifts=2", fb_line]
            + hot_segment(1, rgb1) + hot_stop(stop1)
            + hot_segment(2, rgb2) + [HOT_STALE] + hot_stop(ROLLED_BACK)
            + [GRANTS_REVOKED,
               "READY_DIAG state=UNREADY product=berryos-x86-desktop board=x86-uefi-virt "
               "reason=MISSING_REQUIRED_DEV target=vblk policy=required form=desktop",
               "X86 bsh pages ready", "VMO ok create/map/read/write", "VMO ok create/map/read/write",
               "IPC ok create/send/recv/wait", f"bsh> echo {challenge}", challenge, "bsh> "]) + "\n"

    with tempfile.TemporaryDirectory(prefix="berry-x86-desktop-hotplug-") as td:
        out = Path(td)

        def ppm(name, seed):
            # 1280x800 with a seed-dependent first pixel: nonblank and distinct per seed.
            body = bytearray(bytes((seed + i * 7) & 0xff for i in range(3 * 1280 * 800)))
            (out / name).write_bytes(b"P6\n1280 800\n255\n" + bytes(body))
            return _boot_rgb(out / name, fb_line)

        rgb1, rgb2 = ppm("boot.ppm", 1), ppm("boot2.ppm", 2)
        assert rgb1 != rgb2
        for name in ("launch.ppm", "launch2.ppm", "frame.ppm"):
            (out / name).write_bytes(b"P6\n2 2\n255\n" + b"\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c")
        hot_text = hot_text_with(rgb1, rgb2)
        (out / "serial.log").write_text(hot_text, encoding="utf-8")
        artifact = dict(hotplug_debug=True, debug_selector=True, crash_debug=False)
        receipt = _hotplug_receipt(out, artifact)
        assert receipt["hot_stop"] == "PASS" and receipt["hot_restart"] == "PASS"
        assert receipt["tier_wm"] == "PASS" and receipt["client_frame"] == "PASS"
        assert receipt["frame_present"] == "PASS", "both boot faces match their flip fingerprint"
        assert receipt["bounded_teardown"] == "PASS" and receipt["status"] == "NOT_PROVEN"
        assert receipt["supervisor_rollback"].startswith("NOT_RUN") and receipt["semtree"] == "NOT_PROVEN"
        assert receipt["not_proven"] == ["semtree", "input_bridge"]
        assert _receipt(out, artifact) == receipt
        for bad in ("svcmgr: WM detach failed rc=-110", DETACHED + "\n" + DETACHED, ""):
            (out / "serial.log").write_text(hot_text.replace(DETACHED, bad, 1), encoding="utf-8")
            failed = _hotplug_receipt(out, artifact)
            assert failed['hot_stop'] == 'NOT_PROVEN'
            assert failed['hot_restart'] == 'NOT_PROVEN', 'restart after unconfirmed stop'
        (out / 'serial.log').write_text(hot_text, encoding='utf-8')
        # A second boot face that is not the gen-2 splash (or a blank launch capture) is not a frame proof.
        (out / "serial.log").write_text(hot_text_with(rgb2, rgb1), encoding="utf-8")
        assert _hotplug_receipt(out, artifact)["frame_present"] == "NOT_PROVEN"
        (out / "serial.log").write_text(hot_text, encoding="utf-8")
        (out / "launch2.ppm").write_bytes(b"P6\n2 2\n255\n" + b"\x01\x02\x03" * 4)
        assert _hotplug_receipt(out, artifact)["client_frame"] == "NOT_PROVEN"
        (out / "launch2.ppm").write_bytes(b"P6\n2 2\n255\n" + b"\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c")
        assert _hotplug_receipt(out, artifact) == receipt
        # The same disk without the fw_cfg pair: fixture inert, ordinary probe.
        (out / "serial.log").write_text(negotiated.replace(VMO_FAILURE + "\n", "") + "\n".join(
            face.splitlines()[:4]) + "\n" + "guifbd: F sid=ffff cls=SysFace full=1 k=0 r0=0,0+1280+800 px=1024000 rp=0\n"
            "launcher: telem f=1 w=1 i=1 d=1 s=0 j=1\nLAUNCH ok\n" + undo.replace(
                "svcmgr: preload rolled back\n", "svcmgr: preload rolled back\nX86 bsh pages ready\nbsh> "), encoding="utf-8")
        negative = _receipt(out, dict(hotplug_debug=True, debug_selector=False, crash_debug=False))
        assert negative["hot_gate_negative"] == "PASS" and negative["tier_wm"] == "PASS"
        assert negative["hotplug"] and negative["bounded_teardown"]
        (out / "serial.log").write_text(hot_text, encoding="utf-8")
        assert _receipt(out, dict(hotplug_debug=True, debug_selector=False, crash_debug=False))["hot_gate_negative"] == "FAIL"
        assert _receipt(out, dict(hotplug_debug=False, debug_selector=False, crash_debug=False))["hot_gate_negative"] == "NOT_RUN"
    hot_text = hot_text_with("11111111", "22222222")
    hot_state = _hotplug_state(hot_text)
    assert hot_state["structure"] and hot_state["generations"] == 2
    assert hot_state["gen1"]["negotiation"] and hot_state["gen2"]["negotiation"]
    assert hot_state["gen1"]["boot_present"] and hot_state["gen2"]["boot_present"]
    assert hot_state["gen1"]["expected_rgb"] == "11111111" and hot_state["gen2"]["expected_rgb"] == "22222222"
    assert hot_state["gen1"]["client_frame"] and hot_state["gen2"]["client_frame"]
    assert hot_state["stop1"]["ordered"] and hot_state["stop2"]["ordered"]
    assert hot_state["hot_stop"] and hot_state["hot_restart"] and hot_state["quiet_window"]
    assert hot_state["rolled_back"] and hot_state["grants_revoked"] and hot_state["shell_ipc"]
    assert hot_state["ready_diag"]["state"] == "UNREADY" and hot_state["ready_diag"]["target"] == "vblk"
    assert not hot_state["crash_trigger"]
    assert _leg_name(dict(hotplug_debug=True, debug_selector=True)) == "hotplug-debug"
    assert _leg_name(dict(hotplug_debug=True, debug_selector=False)) == "hotplug-negative"
    assert _leg_name(dict(session_persistent=True, debug_selector=True)) == "persistent"
    try:
        _unique_object((("schema", 1), ("schema", 1)))
    except SmokeError:
        pass
    else:
        raise AssertionError("duplicate receipt JSON key accepted")

    def broken(old, new):
        return _hotplug_state(hot_text.replace(old, new, 1))

    assert not broken("svcmgr: hotplug gen=2 begin", "svcmgr: hotplug gen=3 begin")["structure"]
    assert not broken("stale=17/17", "stale=16/17")["structure"]
    assert not broken("svcmgr: hotplug gen=2 live mask=0x0f", "")["structure"]
    assert not broken(ROLLED_BACK, "svcmgr: rollback incomplete")["structure"]
    assert not broken("svcmgr: reap gui-wmd code=-9\nsvcmgr: reap gui-inputd code=-9",
                      "svcmgr: reap gui-inputd code=-9\nsvcmgr: reap gui-wmd code=-9")["stop1"]["ordered"]
    assert not broken(FRAMES_RELEASED, "")["stop1"]["ordered"]
    for value in (DETACHED, 'svcmgr: WM detach failed rc=-110'):
        assert not broken(DETACHED, value + '\n' + DETACHED)['stop1']['ordered']
    # Keep all four reaps in reverse order. An early release alone must be
    # enough to invalidate either generation, even with a valid final count.
    for before in (DETACHED, 'svcmgr: reap gui-wmd code=-9', 'svcmgr: reap gui-inputd code=-9'):
        moved = hot_text.replace(FRAMES_RELEASED + '\n', '').replace(before, FRAMES_RELEASED + '\n' + before)
        changed = _hotplug_state(moved)
        assert not changed['stop1']['ordered'] and not changed['stop2']['ordered']
    assert not broken(FRAMES_RELEASED + "\nsvcmgr: reap guifbd code=-9\n" + ROLLED_BACK,
                      "svcmgr: reap guifbd code=-9\n" + ROLLED_BACK)["stop2"]["ordered"]
    assert not broken(LEASES_REVOKED, LEASES_REVOKED.replace("gifts[5]=0", "gifts[5]=90113"))["stop1"]["ordered"]
    assert not broken(HOT_STALE + "\n", "")["hot_stale"]
    assert not broken(HOT_STALE + "\n", HOT_STALE + "\n" + HOT_STALE)["hot_stale"]
    assert not broken(stop1, stop1 + "\nguifbd: F sid=ffff cls=SysFace full=1 k=0 r0=0,0+1280+800 px=1 rp=0")["quiet_window"]
    assert not broken("LAUNCH ok\nsvcmgr: hotplug gen=2 live", "svcmgr: hotplug gen=2 live")["hot_restart"]
    # Generation 2 with a duplicated window id is not a negotiated desktop.
    assert not broken("hp=63\nLAUNCH v=1 wmax=15 1280x800 input=0\ngui-wmd: win + id=1 layer=1 1280x54+0+0\n"
                      "gui-wmd: win + id=2 layer=1 1280x54+0+0\n",
                      "hp=63\nLAUNCH v=1 wmax=15 1280x800 input=0\ngui-wmd: win + id=1 layer=1 1280x54+0+0\n"
                      "gui-wmd: win + id=1 layer=1 1280x54+0+0\n")["gen2"]["negotiation"]
    assert not broken("X86 bootstrap berry-launcher gifts=8\nsvcmgr: spawn berry-launcher hp=63",
                      "X86 bootstrap berry-launcher gifts=4\nsvcmgr: spawn berry-launcher hp=63")["gen2"]["negotiation"]
    assert not broken("guifbd: GOP flip seq=1 slot=0 rgb=22222222", "")["gen2"]["boot_present"]
    assert not broken(HOT_STALE, HOT_STALE.replace("rejected=4/4", "rejected=3/4"))["hot_stale"]
    assert not broken(DETACHED, "svcmgr: WM detach failed rc=-110")["stop1"]["ordered"], "DETACH is mandatory"
    # DETACH must be confirmed on the live wmd, before wmd is reaped.
    assert not broken("svcmgr: reap berry-launcher code=-9\n" + DETACHED + "\nsvcmgr: reap gui-wmd code=-9\n"
                       "svcmgr: reap gui-inputd code=-9\n" + FRAMES_RELEASED + "\nsvcmgr: reap guifbd code=-9\n" + stop1,
                       "svcmgr: reap berry-launcher code=-9\nsvcmgr: reap gui-wmd code=-9\n" + DETACHED
                       + "\nsvcmgr: reap gui-inputd code=-9\n" + FRAMES_RELEASED
                       + "\nsvcmgr: reap guifbd code=-9\n" + stop1)["stop1"]["ordered"]
    # 4.17 persistent session: READY after the live desktop, keys through the
    # signed path while the cohort holds, the explicit COM1 stop, the 4.13
    # residue receipts and bsh last.  Every claim is an ordered receipt.
    session_stop = [STOP_REQUESTED, STOP_ACCEPTED, LEASES_REVOKED, "svcmgr: reap berry-launcher code=-9", DETACHED,
                    "svcmgr: reap gui-wmd code=-9", "svcmgr: reap gui-inputd code=-9", FRAMES_RELEASED,
                    "svcmgr: reap guifbd code=-9", "svcmgr: desktop stop residue=0 stale=17/17"]
    diag = ("READY_DIAG state=UNREADY product=berryos-x86-desktop board=x86-uefi-virt "
            "reason=MISSING_REQUIRED_DEV target=vblk policy=required form=desktop")

    def control_mutations(text, persistent):
        initial, final = ((CONTROL_GRANTED, CONTROL_ERASED) if persistent
                          else (CONTROL_DENIED, CONTROL_ABSENT))
        assert _control_page(text, persistent=persistent) == dict(
            granted=persistent, denied=not persistent, erased=persistent, absent=not persistent,
            env_exposed=False, ordered=True, valid=True)
        assert not _control_page(text, persistent=not persistent)["valid"]
        for line in (initial, final):
            for bad in ("", line + "\n" + line, line + " handle=69632", "bsh> " + line):
                assert not _control_page(text.replace(line, bad), persistent=persistent)["valid"], bad
        for old, new in ((initial, CONTROL_DENIED if persistent else CONTROL_GRANTED),
                         (final, CONTROL_ABSENT if persistent else CONTROL_ERASED),
                         (initial + "\n" + fb_line, fb_line + "\n" + initial),
                         (diag + "\n" + final, final + "\n" + diag),
                         (final + "\n" + GRANTS_REVOKED, GRANTS_REVOKED + "\n" + final),
                         (initial, initial + "\n" + CONTROL_ENV + "=69632"),
                         (final, "svcmgr: env " + CONTROL_ENV + "=0\n" + final)):
            assert old in text and not _control_page(text.replace(old, new), persistent=persistent)["valid"], old
        # Neither a recycled receipt after bsh nor an env embedded in another
        # speaker's text may be ignored by the boot-only parser.
        for extra in (initial, final, "echo " + CONTROL_ENV + "=1"):
            assert not _control_page(text + "\n" + extra, persistent=persistent)["valid"]

    def session_lines(rgb):
        head = negotiated.replace(VMO_FAILURE + "\n", "").replace(
            fb_line, "\n".join((CONTROL_GRANTED, fb_line, SESSION_BEGIN))).strip().splitlines()
        decoded = [line for key in KEY_SEQUENCE
                   for line in (f"{USB_PREFIX}decoded=1 first={key:x}", USB_PREFIX + "decoded=0")]
        rounds = []
        for line in (reads.removeprefix("LAUNCH ok\n") + refused.replace("0->0", "5->5")).splitlines():
            if line.startswith("eco: tq seq="):
                rounds.append("launcher: input verified node=214 bytes=5 focused=1")
            if line.startswith("eco: tq seq=5 "):
                rounds.append(record.strip())
            rounds.append(line)
        return (debug.strip().splitlines() + ["X86 bsh console=ps2+gop", USB_PREFIX + "controller found", USB_READY]
                + head
                + [line.replace("11111111", rgb) for line in face.splitlines()[:4]]
                + ["guifbd: F sid=ffff cls=SysFace full=1 k=0 r0=0,0+1280+800 px=1024000 rp=0",
                   "launcher: telem f=1 w=1 i=1 d=1 s=0 j=1", "LAUNCH ok", SESSION_READY]
                + decoded + rounds + [TREE_DONE, TREE_REAPED]
                + session_stop + [ROLLED_BACK, diag, CONTROL_ERASED, GRANTS_REVOKED,
                                  "X86 bsh pages ready", "VMO ok create/map/read/write", "VMO ok create/map/read/write",
                                  "IPC ok create/send/recv/wait", f"bsh> echo {challenge}", challenge, "bsh> "])

    with tempfile.TemporaryDirectory(prefix="berry-x86-desktop-persistent-") as td:
        out = Path(td)
        for name in ("launch.ppm", "session.ppm", "frame.ppm"):
            (out / name).write_bytes(b"P6\n2 2\n255\n" + b"\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c")
        (out / "boot.ppm").write_bytes(b"P6\n1280 800\n255\n" + bytes((3 + i * 5) & 0xff for i in range(3 * 1280 * 800)))
        rgb = _boot_rgb(out / "boot.ppm", fb_line)
        assert rgb and rgb != "11111111"
        session_text = "\n".join(session_lines(rgb)) + "\n"
        control_mutations(session_text, True)
        for old, new in (("owner=init", "owner=child"), ("bytes=8 rights=read", "bytes=4096 rights=read"),
                         ("rights=read", "rights=write"), ("env=once", "env=twice"),
                         ("stop=read", "stop=unproven"), ("slot=empty", "slot=live"), ("page=zero", "page=dirty")):
            assert old in session_text and not _persistent_state(session_text.replace(old, new))["structure"], old
        (out / "serial.log").write_text(session_text, encoding="utf-8")
        artifact = dict(session_persistent=True, debug_selector=True, crash_debug=False, hotplug_debug=False)
        injected = dict(sequence="berry", transport=USB_TRANSPORT, sent=True, stop_command="desktop-stop",
                        stop_transport=STOP_TRANSPORT, stop_sent=True, shell_transport=SHELL_TRANSPORT,
                        shell_typed=True)
        receipt = _receipt(out, artifact, injected)
        assert receipt["schema"] == SCHEMA and receipt["status"] == "PASS", receipt["reasons"]
        for key in ("persistent_session", "input_bridge", "desktop_stop", "stop_control", "console_restored",
                    "semtree", "signature_refused", "tier_wm", "frame_present", "client_frame"):
            assert receipt[key] == "PASS", (key, receipt[key])
        assert receipt["bounded_teardown"].startswith("NOT_RUN") and receipt["not_proven"] == []
        assert receipt["evidence"]["control_page"]["granted"] and receipt["evidence"]["control_page"]["erased"]
        assert receipt["evidence"]["stop"]["residue_line"] == "svcmgr: desktop stop residue=0 stale=17/17"
        assert _persistent_receipt(out, artifact, injected) == receipt
        assert _persistent_receipt(out, dict(artifact, debug_selector=False), injected)["status"] == "NOT_PROVEN"
        assert _persistent_receipt(out, dict(artifact, session_persistent=False), injected)["status"] == "NOT_PROVEN"
        for marker in (STOP_REQUESTED, STOP_ACCEPTED, TREE_REAPED):
            assert not _persistent_state(session_text.replace(marker, marker + "\n" + marker))["structure"]
        assert _persistent_receipt(out, artifact, dict(injected, stop_sent=False))["status"] == "NOT_PROVEN"
        assert _persistent_receipt(out, artifact, dict(injected, sent=False))["input_bridge"] == "NOT_PROVEN"
        assert _persistent_receipt(out, artifact, dict(injected, stop_transport="QMP sendkey"))["stop_control"] == "NOT_PROVEN"
        assert _persistent_receipt(out, artifact, dict(injected, shell_transport="QMP input-send-event"))["console_restored"] == "NOT_PROVEN"
        assert _persistent_receipt(out, artifact, dict(injected, shell_typed=False))["console_restored"] == "NOT_PROVEN"
        (out / "session.ppm").write_bytes(b"P6\n2 2\n255\n" + b"\x01\x02\x03" * 4)
        assert _persistent_receipt(out, artifact, injected)["persistent_session"] == "NOT_PROVEN"
        (out / "session.ppm").write_bytes(b"P6\n2 2\n255\n" + b"\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c")
        assert _persistent_receipt(out, artifact, injected) == receipt

        def session_broken(old, new):
            (out / "serial.log").write_text(session_text.replace(old, new, 1), encoding="utf-8")
            return _persistent_receipt(out, artifact, injected)

        for old, new in ((CONTROL_GRANTED, CONTROL_ENV + "=69632"), (CONTROL_ERASED, ""),
                         (CONTROL_ERASED, CONTROL_ERASED + "\n" + CONTROL_ERASED)):
            failed = session_broken(old, new)
            assert failed["status"] == failed["stop_control"] == failed["desktop_stop"] == "NOT_PROVEN"
        interleaved = session_broken(STOP_REQUESTED, STOP_REQUESTED + "\ninterleaved")
        assert interleaved["desktop_stop"] == interleaved["stop_control"] == "NOT_PROVEN"
        assert session_broken(SESSION_READY + "\n", "")["persistent_session"] == "NOT_PROVEN"
        assert session_broken(SESSION_READY + "\n", "svcmgr: reap gui-inputd code=-9\n" + SESSION_READY + "\n")["persistent_session"] == "NOT_PROVEN"
        assert session_broken("stale=17/17", "stale=16/17")["status"] == "NOT_PROVEN"
        assert session_broken(STOP_REQUESTED + "\n", "")["status"] == "NOT_PROVEN"
        assert session_broken(STOP_ACCEPTED + "\n" + LEASES_REVOKED, LEASES_REVOKED)["desktop_stop"] == "NOT_PROVEN"
        assert session_broken("svcmgr: reap berry-launcher code=-9\n" + DETACHED, "svcmgr: reap berry-launcher code=-9")["desktop_stop"] == "NOT_PROVEN"
        assert session_broken(FRAMES_RELEASED + "\n", "")["desktop_stop"] == "NOT_PROVEN"
        assert session_broken("launcher: input verified node=214 bytes=5 focused=1\n", "")["input_bridge"] == "NOT_PROVEN"
        assert session_broken(SESSION_READY + "\n" + USB_PREFIX + "decoded=1 first=62",
                              SESSION_READY + "\nlauncher: input verified node=214 bytes=5 focused=1\n"
                              + USB_PREFIX + "decoded=1 first=62")["input_bridge"] == "NOT_PROVEN"
        assert session_broken("bytes=5 focused=1", "bytes=4 focused=1")["input_bridge"] == "NOT_PROVEN"
        assert session_broken(record, "")["input_bridge"] == "NOT_PROVEN"
        # HID decodes belong after READY: a key seen before the hold is not
        # a key typed into the holding desktop.
        assert session_broken(SESSION_READY + "\n" + USB_PREFIX + "decoded=1 first=62",
                              USB_PREFIX + "decoded=1 first=62\n" + SESSION_READY)["input_bridge"] == "NOT_PROVEN"
        assert session_broken(USB_PREFIX + "decoded=0\n", "")["persistent_session"] == "NOT_PROVEN"
        assert session_broken(TREE_REAPED, "svcmgr: reap berryctl code=1")["persistent_session"] == "NOT_PROVEN"
        assert session_broken(TREE_DONE, TREE_DONE.replace("rounds=5", "rounds=3"))["semtree"] == "NOT_PROVEN"
        assert session_broken(SESSION_READY + "\n", SESSION_READY + "\nbsh> erry\n")["persistent_session"] == "NOT_PROVEN"
        assert session_broken(ROLLED_BACK + "\n", "")["desktop_stop"] == "NOT_PROVEN"
        assert session_broken(GRANTS_REVOKED + "\n", "")["desktop_stop"] == "NOT_PROVEN"
        assert session_broken("DEBUG stop kind=swbreak vec=3 rax=0x0\n", "")["persistent_session"] == "NOT_PROVEN"
        assert session_broken(f"bsh> echo {challenge}\n{challenge}\n", f"bsh> echo {challenge}\n")["console_restored"] == "NOT_PROVEN"
        assert session_broken("state=UNREADY", "state=READY")["console_restored"] == "NOT_PROVEN"
        # Capped kernel USB trace lines after the first prompt are not bsh output.
        assert session_broken("X86 bsh pages ready\n",
                              "X86 bsh pages ready\nbsh> X86 USB HID UHCI pending status=19880000\n"
                              "bsh> X86 USB HID UHCI pending status=19880000\n")["console_restored"] == "PASS"
        assert not _persistent_state(session_text.replace(SESSION_BEGIN, "svcmgr: desktop session persistent gen=2"))["structure"]
        # The exporter's reap is not a GUI reap, and a stop before the keys is not an input proof.
        assert session_broken(TREE_REAPED + "\n" + STOP_REQUESTED, STOP_REQUESTED + "\n" + TREE_REAPED)["persistent_session"] == "NOT_PROVEN"
        for flag in ("--no-enter", "--crash-debug", "--negative-debug", "--hotplug-debug", "--hotplug-negative", "--usb-keyboard"):
            try:
                main(["--persistent", flag])
            except SmokeError as exc:
                assert "--persistent" in str(exc) or "--usb-keyboard" in str(exc)
            else:
                raise AssertionError(f"accepted --persistent combined with {flag}")
    # 4.17 negative: the marker disk without the UserDebug pair runs the
    # ordinary bounded probe; a host-written desktop-stop is inert and no
    # session line may appear.  Forged READY/latch/residue lines are a FAIL,
    # and a forged READY without the gate never counts as a session either.
    with tempfile.TemporaryDirectory(prefix="berry-x86-desktop-persistent-negative-") as td:
        out = Path(td)
        for name in ("launch.ppm", "frame.ppm"):
            (out / name).write_bytes(b"P6\n2 2\n255\n" + b"\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c")
        (out / "boot.ppm").write_bytes(b"P6\n1280 800\n255\n" + bytes((3 + i * 5) & 0xff for i in range(3 * 1280 * 800)))
        rgb = _boot_rgb(out / "boot.ppm", fb_line)
        undo_live = undo.replace("svcmgr: reap gui-wmd", "svcmgr: WM shell detached\nsvcmgr: reap gui-wmd").replace(
            GRANTS_REVOKED, "\n".join((diag, CONTROL_ABSENT, GRANTS_REVOKED)))
        probe = ("X86 bsh console=ps2+gop\n" + negotiated.replace(VMO_FAILURE + "\n", "")
                 + "\n".join(line.replace("11111111", rgb) for line in face.splitlines()[:4]) + "\n"
                 + "guifbd: F sid=ffff cls=SysFace full=1 k=0 r0=0,0+1280+800 px=1024000 rp=0\n"
                 + "launcher: telem f=1 w=1 i=1 d=1 s=0 j=1\nLAUNCH ok\n"
                 + "svcmgr: preload unready closed=0\n" + undo_live
                 + "X86 bsh pages ready\nVMO ok create/map/read/write\nVMO ok create/map/read/write\n"
                 + f"IPC ok create/send/recv/wait\nbsh> echo {challenge}\n{challenge}\nbsh> ")
        probe = probe.replace(fb_line, CONTROL_DENIED + "\n" + fb_line)
        control_mutations(probe, False)
        (out / "serial.log").write_text(probe, encoding="utf-8")
        neg_artifact = dict(session_persistent=True, debug_selector=False, crash_debug=False, hotplug_debug=False)
        neg_injection = dict(stop_sent=True, stop_command="desktop-stop", stop_transport=STOP_TRANSPORT,
                             stop_offset=probe.index("svcmgr: preload unready"))
        negative = _receipt(out, neg_artifact, neg_injection)
        assert negative["persistent_gate_negative"] == "PASS" and negative["desktop_stop_ignored"] == "PASS"
        assert negative["evidence"]["control_page"]["denied"] and negative["evidence"]["control_page"]["absent"]
        assert negative["bounded_teardown"] == "PASS" and negative["tier_wm"] == "PASS"
        assert negative["session_persistent"] is True and negative["persistent_session"] == "NOT_RUN"
        assert _receipt(out, neg_artifact, dict(stop_sent=False))["persistent_gate_negative"] == "FAIL"
        for changes in (dict(stop_transport="PS/2"), dict(stop_command="stop"), dict(stop_offset=0),
                        dict(stop_offset=len(probe)), dict(stop_offset=-1)):
            assert _receipt(out, neg_artifact, dict(neg_injection, **changes))["persistent_gate_negative"] == "FAIL"
        assert _receipt(out, dict(neg_artifact, session_persistent=False), dict(stop_sent=True))["persistent_gate_negative"] == "NOT_RUN"
        for forged in (SESSION_BEGIN, SESSION_READY, STOP_REQUESTED, STOP_ACCEPTED,
                       "svcmgr: desktop stop residue=0 stale=17/17", CONTROL_GRANTED, CONTROL_ERASED,
                       CONTROL_ENV + "=69632", "svcmgr: env " + CONTROL_ENV + "=1"):
            (out / "serial.log").write_text(probe.replace("LAUNCH ok\n", "LAUNCH ok\n" + forged + "\n"), encoding="utf-8")
            assert _receipt(out, neg_artifact, neg_injection)["persistent_gate_negative"] == "FAIL", forged
        for missing in (CONTROL_DENIED, CONTROL_ABSENT):
            silent = probe.replace(missing + "\n", "")
            (out / "serial.log").write_text(silent, encoding="utf-8")
            live_write = dict(neg_injection, stop_offset=silent.index("svcmgr: preload unready"))
            assert _receipt(out, neg_artifact, live_write)["persistent_gate_negative"] == "FAIL"
        (out / "serial.log").write_text(probe, encoding="utf-8")
        for flag in ("--no-enter", "--crash-debug", "--negative-debug", "--hotplug-debug", "--hotplug-negative",
                     "--usb-keyboard", "--persistent"):
            try:
                main(["--persistent-negative", flag])
            except SmokeError as exc:
                assert "--persistent" in str(exc) or "--usb-keyboard" in str(exc)
            else:
                raise AssertionError(f"accepted --persistent-negative combined with {flag}")
    print("smoke-x86-desktop: self-test ok")
    return 0


def _receipt(out: Path, artifact: dict, input_injection: dict | None = None) -> dict:
    if artifact.get("hotplug_debug") and artifact.get("debug_selector"):
        return _hotplug_receipt(out, artifact)
    if artifact.get("session_persistent") and artifact.get("debug_selector"):
        return _persistent_receipt(out, artifact, input_injection)
    usb = bool(artifact.get("usb_keyboard"))
    if input_injection is None:
        input_injection = {
            "sequence": KEY_SEQUENCE.decode("ascii"),
            "transport": "QMP input-send-event",
            "sent": False,
        }
    serial = _read(out / "serial.log")
    text = serial.decode("utf-8", "replace").replace("\r\n", "\n")
    state = _marker_state(text, usb=usb)
    # 4.13 negative: the marker alone (no fw_cfg pair) must leave the fixture
    # inert — no hotplug line, no kernel release receipt, ordinary probe.
    hot_lines = [line for line in text.splitlines() if line.startswith("svcmgr: hotplug ")]
    crash_markers = (state["crash_trigger"] or state["terminated"] or state["lease_revoked"])
    hot_gate_negative = (
        "PASS" if artifact.get("hotplug_debug") and not artifact.get("debug_selector")
        and not hot_lines and LEASES_REVOKED not in text and FRAMES_RELEASED not in text
        and state["negotiation"] and not crash_markers and not artifact.get("crash_debug")
        else "NOT_RUN" if not artifact.get("hotplug_debug") or artifact.get("debug_selector") else "FAIL"
    )
    state["hot_gate_negative"] = hot_gate_negative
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
    state["input_tree_match"] = bool(
        input_injection.get("sent") is True
        and input_injection.get("sequence") == KEY_SEQUENCE.decode("ascii")
        and (not usb or input_injection.get("transport") == USB_TRANSPORT)
        and state["input_tree_observed"]
    )
    state.update(artifact)
    crash_markers = (state["crash_trigger"] or state["terminated"] or state["lease_revoked"])
    state["debug_gate_negative"] = (
        "PASS" if not usb and state["debug_selector"] and not state["crash_debug"] and not crash_markers
        and state["debug_baseline"]
        else "NOT_RUN" if usb or not state["debug_selector"] or state["crash_debug"] else "FAIL"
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
              and state["input_tree_match"] and state["focused_search_text"] == KEY_SEQUENCE.decode("ascii")
              and state["desktop_input_no_bsh"]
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
    # 4.17b negative: demand explicit denial and no outstanding control page
    # after the ordinary bounded probe. Silence alone is not a closed gate.
    if artifact.get("session_persistent"):
        state["control_page"] = _control_page(text, persistent=False)
    session_lines = [line for line in text.splitlines()
                     if line.startswith("svcmgr: desktop ") or line == STOP_REQUESTED]
    # Anchor the negative write to the captured live prefix, not to a prompt
    # seen after the bounded probe has already returned the console to bsh.
    offset = input_injection.get("stop_offset")
    live_stop = (type(offset) is int and 0 < offset <= len(serial) and b"LAUNCH ok" in serial[:offset]
                 and b"svcmgr: preload unready" not in serial[:offset] and b"X86 bsh pages ready" not in serial[:offset]
                 and input_injection.get("stop_command") == "desktop-stop"
                 and input_injection.get("stop_transport") == STOP_TRANSPORT)
    persistent_gate_negative = (
        "PASS" if artifact.get("session_persistent") and not artifact.get("debug_selector")
        and state["control_page"]["valid"]
        and not session_lines and LEASES_REVOKED not in text and FRAMES_RELEASED not in text
        and not state["debug_lines"] and teardown_live and not crash_markers and not artifact.get("crash_debug")
        and input_injection.get("stop_sent") is True and live_stop
        else "NOT_RUN" if not artifact.get("session_persistent") or artifact.get("debug_selector") else "FAIL"
    )
    state["persistent_gate_negative"] = persistent_gate_negative
    state["session_lines"] = session_lines
    state["client_present"] = bool(state["negotiation"] and state["frame_lease"] and state["client_frame"]
                                   and state["launcher_start"] and state["launch_nonblank"])
    reasons = []
    if usb and not state["usb_hid_sequence"]:
        reasons.append("No ordered USB HID presses and releases after LAUNCH ok")
    if not usb and not state["ps2_input_poll"]:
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
    if not state["input_tree_match"] and not (state["crash_debug"] and state["ps2_input_poll"]):
        reasons.append("QMP key sequence was not observed in the focused semantic-tree export")
    if state["focused_search_text"] != KEY_SEQUENCE.decode("ascii"):
        reasons.append("signed SEMTREE focused search text is not berry")
    if state["desktop_bsh_input_leak"]:
        reasons.append("bsh consumed bytes during launcher-live QMP input (desktop input split)")
    if not state["signature_refused"]:
        reasons.append("Tampered TextEdit refusal with unchanged P0 readback not proven")
    if state["shell_restored"]:
        reasons.append("Post-rollback QMP frame belongs to bsh, not launcher")
    if state["bounded_teardown"]:
        reasons.append("Bounded boot probe tore down the live cohort; steady state is not proven on this port")
    input_bridge = state["input_source"] and state["desktop_input_no_bsh"] and (
        (state["input_tree_match"] and state["focused_search_text"] == KEY_SEQUENCE.decode("ascii"))
        or (state["crash_debug"] and state["ps2_input_poll"])
    )
    if usb:
        input_bridge = (input_bridge and state["debug_selector"] and state["debug_baseline"]
                        and not state["crash_debug"] and not state["hotplug_debug"] and not crash_markers
                        and state["client_present"] and state["input_service"] and state["rollback"]
                        and state["wm_detached"] and state["shell_restored"] and state["shell_ipc"])
        reasons.append("USB leg stops at the restored shell; no PS/2 echo or steady desktop claim")
    return dict(schema=SCHEMA, leg=_leg_name(artifact), status="PASS" if proven else "NOT_PROVEN",
                runtime=USB_RUNTIME if usb else "OVMF/q35/TCG",
                crash_debug=bool(state["crash_debug"]), debug_selector=bool(state["debug_selector"]),
                debug_gate_negative=state["debug_gate_negative"],
                hotplug=bool(state.get("hotplug_debug")), hotplug_debug=bool(state.get("hotplug_debug")),
                hot_gate_negative=hot_gate_negative,
                session_persistent=bool(artifact.get("session_persistent")),
                persistent_session="NOT_RUN", desktop_stop="NOT_RUN", stop_control="NOT_RUN",
                persistent_gate_negative=persistent_gate_negative,
                desktop_stop_ignored=("PASS" if persistent_gate_negative == "PASS" else
                                      "NOT_RUN" if persistent_gate_negative == "NOT_RUN" else "NOT_PROVEN"),
                tier_wm="PASS" if state["negotiation"] else "NOT_PROVEN", reasons=reasons,
                frame_present="PASS" if state["boot_pixels"] else "NOT_PROVEN",
                input_bridge="PASS" if input_bridge else "NOT_PROVEN",
                supervisor_rollback=(NEGATIVE_ROLLBACK if state["debug_gate_negative"] == "PASS"
                                     else "PASS" if failed_preload or crash_recovery else "NOT_PROVEN"),
                bounded_teardown="PASS" if teardown_live else "NOT_PROVEN",
                client_frame="PASS" if state["client_present"] else "NOT_PROVEN", evidence=state,
                semtree="PASS" if state["semtree"] else "NOT_PROVEN",
                signature_refused="PASS" if state["signature_refused"] else "NOT_PROVEN",
                input_injection=input_injection,
                not_proven=[key for key in ("four_bootstraps", "frame_source", "tier_receipt", "wm_client_accepted",
                                            "frame_vmar", "boot_present", "boot_pixels", "ps2_input_poll",
                                            "negotiation", "input_service", "frame_lease", "client_frame",
                                            "launcher_start", "bounded_teardown", "client_present",
                                             "semtree", "tree_export", "signature_refused", "input_tree_match",
                                             "desktop_input_no_bsh", "focused_search_text",
                                             "frame_nonblank", "launcher_frame", "crash_trigger",
                                             "terminated", "lease_revoked", "lease_backing_retained")
                              if not state[key]])


def _check_usb(receipt: dict) -> None:
    # Unlike the historical capture legs, this explicit input test fails closed.
    if receipt["runtime"] != USB_RUNTIME or receipt["input_bridge"] != "PASS":
        raise SmokeError("USB HID → focused launcher search NOT_PROVEN")
    print(f"USB HID: input_bridge=PASS focused_search_text={receipt['evidence']['focused_search_text']}")


def _verify(out: Path, image: Path, require_usb: bool = False, persistent: bool | None = None,
            expected_leg: str | None = None) -> int:
    if out.is_symlink() or not out.is_dir():
        raise SmokeError(f"证据目录不是普通目录: {out}")
    for path in (out / "serial.log", out / "receipt.json", *out.glob("*.ppm")):
        if path.is_symlink() or not path.is_file():
            raise SmokeError(f"证据件不是普通文件: {path}")
    data = json.loads(_read(out / "receipt.json"), object_pairs_hook=_unique_object)
    if not isinstance(data, dict):
        raise SmokeError("回执 JSON 顶层不是对象")
    for key in ("crash_debug", "hotplug_debug", "session_persistent", "debug_selector"):
        if type(data.get(key)) is not bool:
            raise SmokeError(f"回执字段类型错误: {key}")
    if not isinstance(data.get("leg"), str) or not re.fullmatch(r"[a-z0-9-]+", data["leg"]):
        raise SmokeError("回执缺少合法启动腿身份")
    artifact = _artifact(image, data["crash_debug"], data["hotplug_debug"],
                         data["session_persistent"])
    artifact["debug_selector"] = data["debug_selector"]
    if persistent is not None and (not artifact["session_persistent"] or artifact["debug_selector"] != persistent):
        raise SmokeError("receipt does not match the requested persistent session leg")
    if require_usb and artifact["session_persistent"]:
        raise SmokeError("--usb-keyboard requires its own bounded USB receipt")
    if data.get("runtime") == USB_RUNTIME:
        artifact["usb_keyboard"] = True
    if data["leg"] != _leg_name(artifact):
        raise SmokeError("回执启动腿与原盘标记/串口拓扑不匹配")
    if expected_leg is not None and data["leg"] != expected_leg:
        raise SmokeError(f"回执启动腿不是请求的 {expected_leg}: {data['leg']}")
    # Python object equality conflates 1 with true, including nested values.
    actual = _receipt(out, artifact, data.get("input_injection"))
    if json.dumps(data, sort_keys=True, allow_nan=False) != json.dumps(actual, sort_keys=True, allow_nan=False):
        raise SmokeError("回执与盘内清单、串口或截屏不匹配")
    if artifact.get("session_persistent") and artifact.get("debug_selector"):
        if data["status"] != "PASS":
            raise SmokeError("persistent desktop session NOT_PROVEN: " + "; ".join(data["reasons"]))
        print(f"persistent session: persistent_session={data['persistent_session']} input_bridge={data['input_bridge']} "
              f"desktop_stop={data['desktop_stop']} stop_control={data['stop_control']} "
              f"console_restored={data['console_restored']} control_page=granted,erased")
        return 0
    if require_usb or artifact.get("usb_keyboard"):
        _check_usb(data)
    if artifact.get("session_persistent") and not artifact.get("debug_selector"):
        if data.get("persistent_gate_negative") != "PASS":
            raise SmokeError("persistent gate negative FAIL: require explicit no-loan/no-env, inert stop and bounded probe")
        print(f"persistent gate negative: persistent_gate_negative=PASS desktop_stop_ignored=PASS "
              f"bounded_teardown={data['bounded_teardown']} control_page=denied,absent")
        return 0
    if artifact.get("hotplug_debug"):
        if artifact.get("debug_selector"):
            if not all(data.get(key) == "PASS" for key in (
                    "tier_wm", "frame_present", "client_frame", "hot_stop", "hot_restart", "bounded_teardown")):
                raise SmokeError("hotplug receipt missing ordered stop/restart/residue proof")
        elif data.get("hot_gate_negative") != "PASS":
            raise SmokeError("hotplug gate negative FAIL: UserDebug closed leg was not inert")
    hot = (f" hot_stop={data['hot_stop']} hot_restart={data['hot_restart']}" if data.get("hotplug")
           and data.get("debug_selector") else "")
    if data.get("hot_gate_negative", "NOT_RUN") != "NOT_RUN":
        hot += f" hot_gate_negative={data['hot_gate_negative']}"
    print(f"smoke-x86-desktop: {data['status']} tier_wm={data['tier_wm']} supervisor_rollback={data['supervisor_rollback']} "
          f"frame_present={data['frame_present']} input_bridge={data['input_bridge']} "
          f"client_frame={data['client_frame']} bounded_teardown={data['bounded_teardown']}{hot}")
    return 0


def _run(args: argparse.Namespace) -> int:
    out = Path(args.output).resolve()
    out.mkdir(parents=True, exist_ok=True)
    image = args.image
    if not image.is_file():
        raise SmokeError(f"镜像不存在: {image}（先 just image-product x86-desktop）")
    hotplug = bool(args.hotplug_debug or args.hotplug_negative)
    session = bool(args.persistent or args.persistent_negative)
    artifact = _artifact(image, args.crash_debug, hotplug, session)
    if session and not artifact["session_persistent"]:
        raise SmokeError("persistent leg requires the persistent marker disk")
    # The negative leg boots the marker disk without the UserDebug pair.
    artifact["debug_selector"] = bool(args.crash_debug or args.negative_debug or args.hotplug_debug
                                      or args.usb_keyboard or args.persistent)
    if args.usb_keyboard:
        artifact["usb_keyboard"] = True
    if args.persistent:
        # 4.17: the persistent leg keeps the 12.9m keyboard topology (pc +
        # UHCI + usb-kbd); the i8042 model alone cannot carry five keys into
        # the launcher, and the stop line rides COM1 instead of the keyboard.
        artifact["usb_keyboard"] = True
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
    boot2_path = out / "boot2.ppm"
    launch2_path = out / "launch2.ppm"
    session_path = out / "session.ppm"
    serial_sock = out / "serial.sock"
    qmp_path = out / "qmp.sock"
    for path in (serial_path, frame_path, boot_path, launch_path, boot2_path, launch2_path,
                 session_path, serial_sock, out / "receipt.json"):
        path.unlink(missing_ok=True)
    qemu = os.environ.get("QEMU", "qemu-system-x86_64")
    if shutil.which(qemu) is None:
        raise SmokeError("QEMU 缺席（NOT_RUN: qemu-system-x86_64 missing）")
    cmd = [qemu, "-machine", "pc" if (args.usb_keyboard or args.persistent) else "q35", "-accel", "tcg", "-m", "256M", "-no-reboot",
           "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
           "-drive", f"if=pflash,format=raw,file={var_copy}",
           "-drive", f"format=raw,file={image},if=virtio,readonly=on",
           "-display", "none", "-device", "VGA,vgamem_mb=16"]
    if session:
        # 4.17: COM1 is duplex on the persistent legs — the host writes the
        # stop line; the guest's output still lands in serial.log.
        cmd += ["-chardev", f"socket,id=ser0,path={serial_sock},server=on,wait=off,logfile={serial_path}",
                "-serial", "chardev:ser0"]
    else:
        cmd += ["-serial", f"file:{serial_path}"]
    cmd += ["-qmp", f"unix:{qmp_path},server=on,wait=off"]
    if args.usb_keyboard or args.persistent:
        cmd += ["-device", "piix3-usb-uhci", "-device", "usb-kbd"]
    if artifact["debug_selector"]:
        cmd += ["-fw_cfg", "name=opt/berry/debug-gift,string=1",
                "-fw_cfg", "name=opt/berry/build-type,string=userdebug"]
    started = time.monotonic()
    proc = subprocess.Popen(cmd, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    await_captured = False
    input_injection = {
        "sequence": KEY_SEQUENCE.decode("ascii"),
        "transport": USB_TRANSPORT if (args.usb_keyboard or args.persistent) else "QMP input-send-event",
        "sent": False,
    }
    if session:
        input_injection.update(stop_command="desktop-stop", stop_transport=STOP_TRANSPORT, stop_sent=False)
    if args.persistent:
        input_injection.update(shell_transport=SHELL_TRANSPORT)
    try:
        deadline = started + args.timeout
        while time.monotonic() < deadline:
            serial = serial_path.read_bytes() if serial_path.is_file() else b""
            if (AWAIT_INPUT.encode() in serial and not await_captured
                    and b"svcmgr: reap " not in serial and b"X86 bsh pages ready" not in serial):
                await_captured = True  # the fallback face supersedes the splash capture
                GOP["qmp_session"](qmp_path, lambda req: req("screendump", {"filename": str(boot_path)}))
                if not args.usb_keyboard and not args.no_enter and b"svcmgr: reap " not in serial_path.read_bytes():
                    GOP["send_keyboard"](qmp_path, b"")  # one real Return, no sentinel
            # 12.9f: first client FRAME_CALLBACK reached the launcher — capture
            # the frame while it is the only writer (no sentinel involved).
            # The splash reply is echoed before the launcher spawn; capture the
            # boot face then so frame_present is observable with a live launcher.
            # 4.13: the hotplug fixture presents both faces twice (one per
            # generation); the second boot face / LAUNCH ok go to *2.ppm.
            boots = serial.count(b"svcmgr: boot frame presented seq=1")
            launches = serial.count(b"LAUNCH ok")
            # Inject immediately after LAUNCH is observed, before the launch
            # screendump and signed TREE_QUERY rounds consume the guest probe
            # window.  The search field is already focused by this point.
            if (b"LAUNCH ok" in serial and not input_injection["sent"]
                    and not (args.usb_keyboard and "error" in input_injection)
                    and not args.no_enter and not args.crash_debug and not args.negative_debug
                    and not args.hotplug_debug and not session):
                try:
                    if args.usb_keyboard:
                        _usb_keys(qmp_path, serial_path)
                    else:
                        _paced_keys(qmp_path, KEY_SEQUENCE, serial_path)
                    input_injection["sent"] = True
                except (OSError, ValueError) as exc:
                    input_injection["error"] = str(exc)
            # 4.17 negative: the gate is closed, so the same stop line written
            # into the live bounded probe must have no effect at all.
            if args.persistent_negative and b"LAUNCH ok" in serial and not input_injection["stop_sent"]:
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as control:
                    control.settimeout(5)
                    control.connect(str(serial_sock))
                    input_injection["stop_offset"] = len(serial_path.read_bytes())
                    control.sendall(STOP_COMMAND)
                input_injection["stop_sent"] = True
            # 4.17: keys are typed only once the session is READY (the desktop
            # is already holding), and the explicit stop line is written after
            # the signed rounds and the exporter's reap.  The stop goes over
            # the COM1 socket, never through the PS/2 pair the launcher owns.
            if args.persistent and SESSION_READY.encode() in serial:
                if not input_injection["sent"] and not input_injection.get("error"):
                    try:
                        _usb_keys(qmp_path, serial_path)
                        input_injection["sent"] = True
                    except (OSError, ValueError) as exc:
                        input_injection["error"] = str(exc)
                if (input_injection["sent"] and TREE_REAPED.encode() in serial
                        and not input_injection["stop_sent"]):
                    GOP["qmp_session"](qmp_path, lambda req: req("screendump", {"filename": str(session_path)}))
                    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as control:
                        control.settimeout(5)
                        control.connect(str(serial_sock))
                        control.sendall(STOP_COMMAND)
                    input_injection["stop_sent"] = True
            if boots == 1 and not boot_path.exists():
                GOP["qmp_session"](qmp_path, lambda req: req("screendump", {"filename": str(boot_path)}))
            if boots >= 2 and not boot2_path.exists():
                GOP["qmp_session"](qmp_path, lambda req: req("screendump", {"filename": str(boot2_path)}))
            if launches == 1 and not launch_path.exists():
                GOP["qmp_session"](qmp_path, lambda req: req("screendump", {"filename": str(launch_path)}))
            if launches >= 2 and not launch2_path.exists():
                GOP["qmp_session"](qmp_path, lambda req: req("screendump", {"filename": str(launch2_path)}))
            if b"bsh> " in serial:
                if args.usb_keyboard:
                    break  # no PS/2 typing, even after rollback
                # 12.9j/i8042: a stray typed byte can survive the desktop window in the
                # controller and flush into bsh only now; press Enter first so the shell
                # roundtrip measures a clean line instead of "becho <token>".
                if args.persistent:
                    # 4.17: after a USB desktop the kernel keeps polling the usb-kbd
                    # backend in bsh, so the console roundtrip rides HMP sendkey
                    # too; a Return the backend missed is simply sent again.
                    mark = len(serial_path.read_bytes())
                    for _ in range(3):
                        _hmp_send(qmp_path, ["ret"])
                        until = time.monotonic() + 4.0
                        while time.monotonic() < until and not _prompt_seen(serial_path, mark):
                            time.sleep(0.1)
                        if _prompt_seen(serial_path, mark):
                            break
                else:
                    mark = len(serial_path.read_bytes())
                    GOP["send_keyboard"](qmp_path, b"")
                    while time.monotonic() < deadline and not _prompt_after(serial_path, mark, False):
                        time.sleep(0.05)
                challenge = secrets.token_hex(6).encode()
                mark = len(serial_path.read_bytes())
                if args.persistent:
                    input_injection["shell_typed"] = _hmp_type(
                        qmp_path, serial_path, "echo " + challenge.decode("ascii"), mark)
                    for _ in range(3):
                        _hmp_send(qmp_path, ["ret"])
                        until = time.monotonic() + 4.0
                        while time.monotonic() < until and not _echo_seen(serial_path, mark, challenge):
                            time.sleep(0.1)
                        if _echo_seen(serial_path, mark, challenge):
                            break
                else:
                    GOP["send_keyboard"](qmp_path, b"echo " + challenge)
                    while time.monotonic() < deadline and not _prompt_after(serial_path, mark, False):
                        time.sleep(0.05)
                break
            if b"launcher: SEMTREE end " in serial and b"LAUNCH ok" in serial:
                break
            if proc.poll() is not None:
                raise SmokeError(f"QEMU exited before evidence: {proc.communicate()[1]!r}")
            time.sleep(0.01 if (args.usb_keyboard or session) else 0.2)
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
    receipt = _receipt(out, artifact, input_injection)
    (out / "receipt.json").write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    if args.usb_keyboard:
        _check_usb(receipt)
    if args.persistent and receipt["status"] != "PASS":
        raise SmokeError("persistent desktop session NOT_PROVEN: " + "; ".join(receipt["reasons"]))
    if args.persistent_negative and receipt["persistent_gate_negative"] != "PASS":
        raise SmokeError("persistent gate negative FAIL: require explicit no-loan/no-env, inert stop and bounded probe")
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
    # 4.13: the hotplug fixture runs two generations (two probes + two holds).
    parser.add_argument("--timeout", type=float, default=None,
                        help="host seconds before the boot is abandoned (default 45; hotplug 150)")
    parser.add_argument("--no-enter", action="store_true", help="negative control: let the fallback time out")
    parser.add_argument("--usb-keyboard", action="store_true",
                        help="opt-in: pc + UHCI + usb-kbd, UserDebug signed focus readback, no PS/2 typing")
    parser.add_argument("--crash-debug", action="store_true",
                        help="non-production fixture: trigger launcher termination after LAUNCH ok")
    parser.add_argument("--negative-debug", action="store_true",
                        help="negative control: pass UserDebug fw_cfg to a production image without marker")
    parser.add_argument("--hotplug-debug", action="store_true",
                        help="non-production fixture (4.13): hot stop and hot start under the UserDebug pair")
    parser.add_argument("--hotplug-negative", action="store_true",
                        help="negative control (4.13): boot the hotplug marker disk without the fw_cfg pair")
    parser.add_argument("--persistent", action="store_true",
                        help="explicit variant (4.17): X86_DESKTOP_SESSION=persistent disk, READY hold, COM1 desktop-stop")
    parser.add_argument("--persistent-negative", action="store_true",
                        help="negative control (4.17): boot the persistent marker disk without the fw_cfg pair; desktop-stop must be inert")
    args = parser.parse_args(argv)
    if args.self_test:
        return _self_test()
    legs = sum(bool(v) for v in (args.crash_debug, args.negative_debug, args.hotplug_debug, args.hotplug_negative,
                                 args.persistent, args.persistent_negative))
    if legs > 1:
        raise SmokeError("--crash-debug/--negative-debug/--hotplug-debug/--hotplug-negative/--persistent/"
                         "--persistent-negative are mutually exclusive")
    if args.usb_keyboard and (legs or args.no_enter):
        raise SmokeError("--usb-keyboard requires its own leg, without --no-enter or other debug selectors")
    if (args.persistent or args.persistent_negative) and args.no_enter:
        raise SmokeError("--persistent/--persistent-negative require their own leg, without --no-enter")
    if args.timeout is None:
        args.timeout = 150.0 if (args.hotplug_debug or args.persistent) else 45.0
    args.image = Path(args.image or os.environ.get("X86_DESKTOP_IMAGE", DEFAULT_IMAGE)).absolute()
    if args.verify:
        expected = args.persistent if args.persistent or args.persistent_negative else None
        expected_leg = (
            "persistent" if args.persistent else
            "persistent-negative" if args.persistent_negative else
            "hotplug-debug" if args.hotplug_debug else
            "hotplug-negative" if args.hotplug_negative else
            "crash-debug" if args.crash_debug else
            "negative-debug" if args.negative_debug else
            "usb-keyboard" if args.usb_keyboard else None
        )
        return _verify(Path(args.verify), args.image, args.usb_keyboard, expected, expected_leg)
    return _run(args)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (SmokeError, FilterError, LedgerError, OSError, ValueError) as exc:
        print(f"smoke-x86-desktop: FAIL: {exc}", file=sys.stderr)
        raise SystemExit(1)
