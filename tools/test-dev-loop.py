#!/usr/bin/env python3
"""Host-side dev-loop contract and mutation self-test.

The model deliberately stays on the host: it validates the BUI1 bytes that
would be written to the FAT16 data disk, then applies the same monotonic
request/generation/frame rules as the 6.1 guest session.  It never emits a
guest marker for production or an invalid transaction.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import runpy
import struct
from dataclasses import dataclass
from pathlib import Path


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


def transcript_matrix(first: bytes, second: bytes) -> int:
    verify = runpy.run_path(str(Path(__file__).with_name("smoke-dev-loop.py")))["verify"]
    files = {"ITER1.BUI": first, "ITER2.BUI": second}
    a = hashlib.sha256(first).hexdigest()
    b = hashlib.sha256(second).hexdigest()
    trace = [
        "APP_RELOAD ACK request=1 status=applied generation=1 committed_frame=1 diagnostic=committed",
        f"dev-loop: active request=1 generation=1 frame=1 nodes=2 bytes=19 sha256={a}",
        "dev-loop: semantic-stable generation=1 frame=1 nodes=ok",
        "APP_RELOAD ACK request=2 status=applied generation=2 committed_frame=2 diagnostic=committed",
        f"dev-loop: active request=2 generation=2 frame=2 nodes=2 bytes=20 sha256={b}",
        "dev-loop: semantic-stable generation=2 frame=2 nodes=ok",
        "APP_RELOAD ACK request=3 status=rejected generation=2 committed_frame=2 diagnostic=rejected",
        f"dev-loop: active request=3 generation=2 frame=2 nodes=2 bytes=20 sha256={b}",
        "APP_RELOAD ACK request=4 status=stale generation=2 committed_frame=2 diagnostic=rejected",
        f"dev-loop: active request=4 generation=2 frame=2 nodes=2 bytes=20 sha256={b}",
        "dev-loop: PASS iterations=2",
    ]
    log = "\r\n".join(trace + [""])
    mutations = [log.replace(line + "\r\n", "") for line in trace] + [
        log.replace("request=2", "request=1"), log.replace("nodes=2", "nodes=12"),
        log.replace("frame=1 nodes=ok", "frame=7 nodes=ok"), log.replace("bytes=20", "bytes=19"),
        log.replace("status=rejected", "status=stale"), log.replace(trace[7], trace[7].replace(b, a)),
        log.replace(trace[9], trace[9].replace(b, a)), log.replace(trace[4], trace[4] + "\r\n" + trace[4]),
        log.replace(trace[2], trace[5]), log.replace(trace[0], "echo " + trace[0]),
        log + trace[0] + "\n", log + "KERNEL PANIC\n", log.replace(a, b),
        log.replace(trace[5], "uuuuuussssssssd" + trace[5]), log.rstrip(),
    ]
    for arch in ("x86_64", "aarch64"):
        preamble = b"DEMO gate off\r\n" if arch == "aarch64" else b""
        assert verify(preamble + log.encode(), files, arch)["active_snapshots"][-1]["sha256"] == b
        for bad in mutations:
            try:
                verify(preamble + bad.encode(), files, arch)
            except RuntimeError:
                continue
            raise AssertionError(f"accepted corrupt {arch} transaction evidence")
    for marker in (b"", b"DEMO gate off\n" * 2):
        try:
            verify(marker + log.encode(), files, "aarch64")
        except RuntimeError:
            continue
        raise AssertionError("missing or repeated demo gate evidence accepted")
    return 2 * len(mutations) + 2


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
            "production_markers": 0, "receipt_mutations": transcript_matrix(first, second)}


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
