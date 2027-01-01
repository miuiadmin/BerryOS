"""QMP client, PPM image decoding, and visual/region verification helpers."""
from __future__ import annotations

import json
from pathlib import Path
import socket
import struct
import time
import zlib

from .sentinel import E2EError

CLICK_GAP_S = 0.05
KEY_GAP_S = 0.06
PIX_THR = 16


class QmpError(E2EError):
    """QMP protocol or transport failure."""


class QmpClient:
    """Minimal pure-stdlib QMP client over Unix domain socket."""

    QKEY: dict[str, str] = {
        " ": "spc",
        "\n": "ret",
        "-": "minus",
        "=": "equal",
        ",": "comma",
        ".": "dot",
        "/": "slash",
        ";": "semicolon",
        "'": "apostrophe",
        "[": "bracket_left",
        "]": "bracket_right",
        "\\": "backslash",
        "`": "grave_accent",
        "enter": "ret",
        "return": "ret",
        "backspace": "bksp",
        "escape": "esc",
    }

    SHIFTED: dict[str, str] = {
        ">": "dot",
        "<": "comma",
        "_": "minus",
        "+": "equal",
        ":": "semicolon",
        '"': "apostrophe",
        "?": "slash",
        "!": "1",
        "@": "2",
        "#": "3",
        "$": "4",
        "%": "5",
        "^": "6",
        "&": "7",
        "*": "8",
        "(": "9",
        ")": "0",
        "|": "backslash",
        "~": "grave_accent",
        "{": "bracket_left",
        "}": "bracket_right",
    }

    def __init__(self, path: Path, timeout: float = 20.0) -> None:
        self.path = str(path)
        self.sock: socket.socket | None = None
        self.f = None
        self._id = 0
        last: Exception | None = None
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s.settimeout(15.0)
            try:
                s.connect(self.path)
                self.sock = s
                break
            except OSError as exc:
                last = exc
                try:
                    s.close()
                except OSError:
                    pass
                time.sleep(0.1)
        if self.sock is None:
            raise QmpError(f"QMP connect failed ({self.path}): {last}", stage="qmp-connect")
        self.f = self.sock.makefile("rw", encoding="utf-8", newline="\n")
        greeting = self._read_json()
        if "QMP" not in greeting:
            raise QmpError(f"missing QMP greeting: {greeting!r}", stage="qmp-connect")
        self.execute("qmp_capabilities")

    def _read_json(self) -> dict:
        assert self.f is not None
        line = self.f.readline()
        if not line:
            raise QmpError("QMP EOF (QEMU exited unexpectedly?)", stage="qmp")
        try:
            return json.loads(line)
        except json.JSONDecodeError as exc:
            raise QmpError(f"malformed QMP JSON: {line!r} ({exc})", stage="qmp") from exc

    def execute(self, cmd: str, arguments: dict | None = None):
        assert self.f is not None
        self._id += 1
        req: dict = {"execute": cmd, "id": self._id}
        if arguments is not None:
            req["arguments"] = arguments
        self.f.write(json.dumps(req) + "\n")
        self.f.flush()
        while True:
            msg = self._read_json()
            if msg.get("id") == self._id:
                if "error" in msg:
                    err = msg["error"] or {}
                    raise QmpError(
                        f"QMP {cmd} rejected: {err.get('desc', json.dumps(err))}",
                        stage=f"qmp:{cmd}",
                    )
                return msg.get("return")

    def input_send(self, events: list[dict]) -> None:
        self.execute("input-send-event", {"events": events})

    def click(self, x: int, y: int, w: int, h: int) -> None:
        """Click via virtio-tablet absolute coordinates (3 batches, 50ms hold)."""
        ax = max(0, min(32767, int(round(x * 32768.0 / max(1, w)))))
        ay = max(0, min(32767, int(round(y * 32768.0 / max(1, h)))))
        batches = [
            [
                {"type": "abs", "data": {"axis": "x", "value": ax}},
                {"type": "abs", "data": {"axis": "y", "value": ay}},
            ],
            [
                {"type": "btn", "data": {"down": True, "button": "left"}},
                {"type": "abs", "data": {"axis": "x", "value": ax}},
                {"type": "abs", "data": {"axis": "y", "value": ay}},
            ],
            [{"type": "btn", "data": {"down": False, "button": "left"}}],
        ]
        for batch in batches:
            self.input_send(batch)
            time.sleep(CLICK_GAP_S)

    def key_event(self, qcode: str, down: bool) -> None:
        self.execute(
            "input-send-event",
            {
                "events": [
                    {
                        "type": "key",
                        "data": {"down": down, "key": {"type": "qcode", "data": qcode}},
                    }
                ]
            },
        )

    def tap_char(self, ch: str, gap: float = KEY_GAP_S) -> None:
        """Type a single ASCII character, automatically handling Shift for uppercase/symbols."""
        needs_shift = False
        if ch in self.SHIFTED:
            qcode = self.SHIFTED[ch]
            needs_shift = True
        elif "A" <= ch <= "Z":
            qcode = ch.lower()
            needs_shift = True
        else:
            qcode = self.QKEY.get(ch, ch)

        if needs_shift:
            self.key_event("shift", True)
            if gap > 0:
                time.sleep(gap * 0.5)
        self.key_event(qcode, True)
        if gap > 0:
            time.sleep(gap)
        self.key_event(qcode, False)
        if needs_shift:
            if gap > 0:
                time.sleep(gap * 0.5)
            self.key_event("shift", False)
        if gap > 0:
            time.sleep(gap)

    def type_text(self, text: str, gap: float = KEY_GAP_S) -> None:
        for ch in text:
            self.tap_char(ch, gap=gap)

    def screendump(self, path: Path) -> None:
        self.execute("screendump", {"filename": str(path)})

    def quit(self) -> None:
        try:
            self.execute("quit")
        except (QmpError, OSError):
            pass
        self.close()

    def close(self) -> None:
        for obj in (self.f, self.sock):
            try:
                if obj is not None:
                    obj.close()
            except OSError:
                pass
        self.f = None
        self.sock = None


def read_ppm(path: Path) -> tuple[int, int, bytes]:
    """Parse binary P6 PPM screendump into (width, height, rgb_bytes)."""
    raw = Path(path).read_bytes()
    idx = 0
    tokens: list[bytes] = []
    n = len(raw)
    while len(tokens) < 4:
        while idx < n and raw[idx] in b" \t\r\n":
            idx += 1
        if idx < n and raw[idx] == ord("#"):
            while idx < n and raw[idx] != ord("\n"):
                idx += 1
            continue
        start = idx
        while idx < n and raw[idx] not in b" \t\r\n#":
            idx += 1
        if start == idx:
            raise E2EError(f"truncated PPM header: {path}", stage="ppm")
        tokens.append(raw[start:idx])
    if tokens[0] != b"P6":
        raise E2EError(f"unsupported PPM magic {tokens[0]!r}: {path}", stage="ppm")
    w, h, maxv = int(tokens[1]), int(tokens[2]), int(tokens[3])
    if maxv != 255 or w <= 0 or h <= 0:
        raise E2EError(f"unexpected PPM dims {w}x{h} max={maxv}: {path}", stage="ppm")
    if idx < n and raw[idx] in b" \t\r\n":
        idx += 1
    pixels = raw[idx:]
    expected = w * h * 3
    if len(pixels) < expected:
        raise E2EError(f"truncated PPM body {len(pixels)} < {expected}: {path}", stage="ppm")
    return w, h, pixels[:expected]


def ppm_to_png(src: Path, dst: Path) -> bool:
    """Convert PPM to PNG using pure stdlib for evidence preservation."""
    try:
        w, h, px = read_ppm(src)
    except E2EError:
        return False
    rows = b"".join(b"\x00" + px[y * w * 3 : (y + 1) * w * 3] for y in range(h))

    def chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(rows, 6))
        + chunk(b"IEND", b"")
    )
    Path(dst).write_bytes(png)
    return True


def rect_change_ratio(
    a: tuple[int, int, bytes],
    b: tuple[int, int, bytes],
    rect: tuple[int, int, int, int],
    threshold: int = PIX_THR,
) -> float:
    """Compute fraction of pixels in rect=(x0,y0,x1,y1) whose max RGB diff exceeds threshold."""
    wa, ha, pa = a
    wb, hb, pb = b
    if (wa, ha) != (wb, hb):
        return -1.0
    x0, y0, x1, y1 = rect
    x0, y0 = max(0, x0), max(0, y0)
    x1, y1 = min(wa, x1), min(ha, y1)
    if x1 <= x0 or y1 <= y0:
        return 0.0
    changed = 0
    total = (x1 - x0) * (y1 - y0)
    stride = wa * 3
    for y in range(y0, y1):
        row_a = pa[y * stride + x0 * 3 : y * stride + x1 * 3]
        row_b = pb[y * stride + x0 * 3 : y * stride + x1 * 3]
        for i in range(0, len(row_a), 3):
            if (
                abs(row_a[i] - row_b[i]) > threshold
                or abs(row_a[i + 1] - row_b[i + 1]) > threshold
                or abs(row_a[i + 2] - row_b[i + 2]) > threshold
            ):
                changed += 1
    return changed / total


def content_band(w: int, h: int) -> tuple[int, int, int, int]:
    """Central content region (10%..90% X, 15%..90% Y), excluding clock and nav bar."""
    return (int(w * 0.10), int(h * 0.15), int(w * 0.90), int(h * 0.90))


def app_area(w: int, h: int, sb_h: int, nav_h: int) -> tuple[int, int, int, int]:
    """Full foreground application rectangle between status bar and navigation bar."""
    return (0, max(0, sb_h), w, max(sb_h + 1, h - max(0, nav_h)))


def rect_non_uniform_ratio(
    frame: tuple[int, int, bytes],
    rect: tuple[int, int, int, int],
    *,
    threshold: int = PIX_THR,
    step: int = 4,
) -> float:
    """Return fraction of sampled pixels in rect that differ from the top-left reference pixel.

    Catches solid-black / solid-white blank-screen rendering regressions that would
    still pass a naive diff-against-wallpaper check.
    """
    w, h, px = frame
    x0, y0, x1, y1 = rect
    x0, y0 = max(0, x0), max(0, y0)
    x1, y1 = min(w, x1), min(h, y1)
    if x1 <= x0 or y1 <= y0:
        return 0.0
    stride = w * 3
    ref_off = y0 * stride + x0 * 3
    r0, g0, b0 = px[ref_off], px[ref_off + 1], px[ref_off + 2]
    diff = 0
    total = 0
    for y in range(y0, y1, max(1, step)):
        row_off = y * stride
        for x in range(x0, x1, max(1, step)):
            off = row_off + x * 3
            total += 1
            if (
                abs(px[off] - r0) > threshold
                or abs(px[off + 1] - g0) > threshold
                or abs(px[off + 2] - b0) > threshold
            ):
                diff += 1
    return (diff / total) if total > 0 else 0.0


def rect_mean_luma(
    frame: tuple[int, int, bytes],
    rect: tuple[int, int, int, int],
    *,
    step: int = 4,
) -> float:
    """Return average Rec.601 luminance (0..255) over sampled pixels in rect.

    Used to mathematically verify real UI state transitions such as Light -> Dark theme flips.
    """
    w, h, px = frame
    x0, y0, x1, y1 = rect
    x0, y0 = max(0, x0), max(0, y0)
    x1, y1 = min(w, x1), min(h, y1)
    if x1 <= x0 or y1 <= y0:
        return 0.0
    stride = w * 3
    acc = 0.0
    total = 0
    for y in range(y0, y1, max(1, step)):
        row_off = y * stride
        for x in range(x0, x1, max(1, step)):
            off = row_off + x * 3
            acc += 0.299 * px[off] + 0.587 * px[off + 1] + 0.114 * px[off + 2]
            total += 1
    return (acc / total) if total > 0 else 0.0
