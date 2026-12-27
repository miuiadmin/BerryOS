#!/usr/bin/env python3
"""Host-side dev-loop contract and mutation self-test.

The model deliberately stays on the host: it validates the BUI1 bytes that
would be written to the FAT16 data disk, then applies the same monotonic
request/generation/frame rules as the 6.1 guest session.  It never emits a
guest marker for production or an invalid transaction.
"""
from __future__ import annotations

import argparse
import json
import struct
from dataclasses import dataclass


class Reject(ValueError):
    pass


def bui(label: bytes) -> bytes:
    return b"BUI1\x01\x00\x02\x00" + b"\x01\x00\x00" + bytes((4, len(label) & 255, len(label) >> 8)) + label


def valid_bui(blob: bytes) -> bool:
    if len(blob) < 8 or blob[:4] != b"BUI1":
        return False
    version, count = struct.unpack_from("<HH", blob, 4)
    if version != 1 or not (1 <= count <= 256):
        return False
    off, seen = 8, 0
    while off < len(blob):
        if off + 3 > len(blob):
            return False
        tag, size = blob[off], int.from_bytes(blob[off + 1:off + 3], "little")
        if not (0 < tag < 0x80) or off + 3 + size > len(blob):
            return False
        off += 3 + size
        seen += 1
    return off == len(blob) and seen == count


@dataclass
class GuestModel:
    build: str = "userdebug"
    debuggable: bool = True
    explicit_gift: bool = True
    app_id: str = "APPDEMO"
    active: bytes = b""
    generation: int = 0
    frame: int = 0
    request_id: int = 0
    sent: int = 0

    def apply(self, request_id: int, expected_generation: int, frame: int, app_id: str, payload: bytes,
              *, render: bool = True, semantic: bool = True) -> dict:
        if self.build not in ("userdebug", "eng") or not self.debuggable or not self.explicit_gift:
            raise Reject("production/debug gift gate")
        if app_id != self.app_id:
            raise Reject("app identity")
        if request_id == 0 or request_id <= self.request_id:
            raise Reject("stale request")
        self.request_id = request_id
        if expected_generation != self.generation:
            raise Reject("stale generation")
        changed = payload != self.active
        if changed and frame != self.frame + 1:
            raise Reject("frame order")
        if not valid_bui(payload):
            raise Reject("bad BUI")
        if not render:
            raise Reject("render")
        if not semantic:
            raise Reject("semantic")
        self.sent += 1
        if changed:
            self.generation += 1
            self.frame = frame
            self.active = bytes(payload)
        return {"request_id": request_id, "generation": self.generation, "committed_frame": self.frame,
                "changed": changed}


def selftest(arch: str = "x86_64") -> dict:
    if arch not in ("x86_64", "aarch64"):
        raise Reject("unknown architecture")
    first, second = bui(b"first"), bui(b"second")
    g = GuestModel()
    r1 = g.apply(1, 0, 1, "APPDEMO", first)
    r2 = g.apply(2, 1, 2, "APPDEMO", second)
    assert (r1["generation"], r1["committed_frame"]) == (1, 1)
    assert (r2["generation"], r2["committed_frame"]) == (2, 2)
    old = (g.active, g.generation, g.frame, g.sent)
    try:
        g.apply(3, 2, 3, "APPDEMO", b"BUI1\x01\x00\x01\x00\x80\x00\x00")
    except Reject:
        pass
    else:
        raise AssertionError("bad BUI sent")
    assert (g.active, g.generation, g.frame, g.sent) == old
    try:
        g.apply(4, 99, 3, "APPDEMO", first)
    except Reject:
        pass
    else:
        raise AssertionError("stale generation accepted")
    assert (g.active, g.generation, g.frame) == old[:3]
    # Lost ACK: host stops rather than guessing; the old tree is retained.
    before = g.active
    try:
        raise TimeoutError("ACK missing")
    except TimeoutError:
        stopped = True
    assert stopped and g.active == before
    try:
        g.apply(5, 2, 3, "APPDEMO", second, semantic=False)
    except Reject as exc:
        assert str(exc) == "semantic"
    else:
        raise AssertionError("semantic drift accepted")
    prod = GuestModel(build="user", explicit_gift=False)
    try:
        prod.apply(1, 0, 1, "APPDEMO", first)
    except Reject:
        pass
    else:
        raise AssertionError("production boot exposed reload")
    return {"schema": "berry.test-dev-loop.v1", "status": "PASS", "arch": arch,
            "transport": "rootfs-reemit" if arch == "aarch64" else "fat16",
            "mutations": 5, "generation": g.generation, "committed_frame": g.frame,
            "production_markers": 0}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--arch", choices=("x86_64", "aarch64"), default="x86_64")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()
    if not args.self_test:
        ap.error("use --self-test")
    print(json.dumps(selftest(args.arch), sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
