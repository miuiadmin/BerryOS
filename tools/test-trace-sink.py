#!/usr/bin/env python3
"""Host mutation gate for the exact berry.syscall-trace.v1 sink receipt."""
from __future__ import annotations
import argparse
import json
import struct
from pathlib import Path

MAGIC = b"BTRC1\0\0\0"
SCHEMA = b"berry.syscall-trace.v1"
HDR, REC, CAP = 96, 96, 64
PREDICATE = 0x4A6F_6E5F_616C_6C31


def record(seq: int) -> bytes:
    out = bytearray(REC)
    struct.pack_into("<QQQQIIHH", out, 0, seq, 100 + seq, 4, 7, 3, 0x52, 3, 0)
    out[48:56] = seq.to_bytes(8, "little")
    out[92] = 1
    return bytes(out)


def frame(records: list[bytes], dropped: int = 0) -> bytes:
    header = bytearray(HDR)
    header[:8] = MAGIC
    first_seq = int.from_bytes(records[0][:8], "little") if records else 0
    struct.pack_into("<HHHHIQQQQI", header, 8, 1, HDR, REC, CAP, len(records), dropped,
                     first_seq, len(records) + dropped, PREDICATE, 0)
    struct.pack_into("<Q", header, 56, dropped)
    struct.pack_into("<H", header, 64, len(SCHEMA))
    header[72:72 + len(SCHEMA)] = SCHEMA
    return bytes(header) + b"".join(records)


def verify(data: bytes) -> dict[str, int]:
    if len(data) < HDR or data[:8] != MAGIC:
        raise ValueError("bad magic")
    version, hbytes, rbytes, capacity, count = struct.unpack_from("<HHHHI", data, 8)
    dropped = int.from_bytes(data[20:28], "little")
    if (version, hbytes, rbytes) != (1, HDR, REC) or not (0 < capacity <= CAP) or count > capacity:
        raise ValueError("bad header")
    if int.from_bytes(data[44:52], "little") != PREDICATE or int.from_bytes(data[64:66], "little") != len(SCHEMA):
        raise ValueError("bad predicate/schema")
    if data[72:72 + len(SCHEMA)] != SCHEMA:
        raise ValueError("bad schema")
    if len(data) != HDR + count * REC:
        raise ValueError("bad length")
    previous = None
    for i in range(count):
        seq = int.from_bytes(data[HDR + i * REC:HDR + i * REC + 8], "little")
        if previous is not None and seq <= previous:
            raise ValueError("bad sequence")
        previous = seq
    return {"events": count, "dropped": dropped}


def self_test() -> int:
    good = frame([record(5), record(6)], 3)
    assert verify(good) == {"events": 2, "dropped": 3}
    rejected = 0
    mutations = [good[:-1], good + b"\0", b"X" + good[1:], good[:16] + (65).to_bytes(4, "little") + good[20:],
                 good[:HDR] + record(9) + record(6)]
    for bad in mutations:
        try:
            verify(bad)
        except ValueError:
            rejected += 1
        else:
            raise AssertionError("mutation accepted")
    print(json.dumps({"schema": "berry.syscall-trace.v1", "status": "ok", "mutations_rejected": rejected}, separators=(",", ":")))
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--verify", type=Path)
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if args.verify is None:
        parser.error("choose --self-test or --verify FILE")
    print(json.dumps({"schema": "berry.syscall-trace.v1", "status": "ok", **verify(args.verify.read_bytes())}, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
