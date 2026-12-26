#!/usr/bin/env python3
"""Mutation matrix for the host half of syscall trace v1.

The production codec is the no-std ``berry-telface::syscall_trace`` family.
This script keeps only a tiny independent fixture encoder/verifier so the
receipt's byte framing can be mutated without trusting the implementation
under test.  It never starts QEMU or a guest kernel.

``python3 -B tools/test-syscall-trace.py --self-test`` prints one
``berry.syscall-trace.v1`` receipt summary.  ``--verify RECEIPT`` is a host
fixture check useful when inspecting a receipt produced by a tool.
"""
from __future__ import annotations

import argparse
import json
import struct
from pathlib import Path

MAGIC = b"BTRC1\0\0\0"
SCHEMA = b"berry.syscall-trace.v1"
HDR = 96
REC = 96
FLAG_OFF = 1
PREDICATE_ALL = 0x4A6F_6E5F_616C_6C31
CLASS_CHANNEL = 3


def fnv64(data: bytes) -> int:
    value = 0xCBF2_9CE4_8422_2325
    for byte in data:
        value ^= byte
        value = (value * 0x0000_0100_0000_01B3) & ((1 << 64) - 1)
    return value


def redacted_digest(value: int) -> int:
    digest = 0xCBF2_9CE4_8422_2325
    digest ^= 0x52
    digest = (digest * 0x0000_0100_0000_01B3) & ((1 << 64) - 1)
    for byte in value.to_bytes(8, "little"):
        digest ^= byte
        digest = (digest * 0x0000_0100_0000_01B3) & ((1 << 64) - 1)
    return digest


def make_record(seq: int, scalar: int, secret: bytes = b"secret") -> bytes:
    # slot 0 is scalar, slot 1 is a redacted digest.  The secret bytes are
    # intentionally absent from the packed record.
    digest = redacted_digest(fnv64(secret))
    out = bytearray(REC)
    struct.pack_into(
        "<QQQQIIHH4xQQQQqib3x",
        out,
        0,
        seq,
        100 + seq,
        3,
        0x1000 + seq,
        7,
        0x40,
        CLASS_CHANNEL,
        2,  # arg1 redacted
        scalar,
        0,
        0,
        digest,
        0,
        0,
        2,
    )
    return bytes(out)


def receipt(records: list[bytes], *, capacity: int, dropped: int = 0, off: bool = False) -> bytes:
    if off:
        records = []
        dropped = 0
        first = next_seq = 0
        flags = FLAG_OFF
        gap = 0
    else:
        first = struct.unpack_from("<Q", records[0], 0)[0] if records else 0
        next_seq = first + len(records)
        flags = 0
        gap = dropped
    header = bytearray(HDR)
    header[:8] = MAGIC
    struct.pack_into("<HHHHIQQQQQI", header, 8, 1, HDR, REC, capacity, len(records), dropped,
                     first, next_seq, PREDICATE_ALL, flags, gap)
    # The previous call lays out fields through offset 60.  seq_gap is the
    # explicit u64 at offset 56; the schema starts at offset 72.
    struct.pack_into("<Q", header, 56, gap)
    struct.pack_into("<H", header, 64, len(SCHEMA))
    header[72:72 + len(SCHEMA)] = SCHEMA
    return bytes(header) + b"".join(records)


def verify(blob: bytes) -> dict[str, int | bool]:
    if len(blob) < HDR or blob[:8] != MAGIC:
        raise ValueError("bad framing")
    version, hdr, rec_size, capacity, events = struct.unpack_from("<HHHHI", blob, 8)
    dropped, first, next_seq, predicate, flags, gap = struct.unpack_from("<QQQQIQ", blob, 20)
    if (version, hdr, rec_size) != (1, HDR, REC):
        raise ValueError("bad header")
    if not (0 < capacity <= 64) or events > capacity:
        raise ValueError("bad capacity/events")
    if flags & ~FLAG_OFF or predicate != PREDICATE_ALL:
        raise ValueError("bad predicate/flags")
    if struct.unpack_from("<H", blob, 64)[0] != len(SCHEMA):
        raise ValueError("bad schema length")
    if blob[72:72 + len(SCHEMA)] != SCHEMA or any(blob[66:72]) or any(blob[72 + len(SCHEMA):HDR]):
        raise ValueError("bad schema")
    if len(blob) != HDR + events * REC:
        raise ValueError("trailing or truncated bytes")
    if flags & FLAG_OFF:
        if events or dropped or gap or first != next_seq:
            raise ValueError("off receipt has events")
    else:
        if gap != dropped or next_seq != first + events:
            raise ValueError("sequence gap mismatch")
    for index in range(events):
        rec = blob[HDR + index * REC: HDR + (index + 1) * REC]
        seq, = struct.unpack_from("<Q", rec, 0)
        _class, flags_rec = struct.unpack_from("<HH", rec, 40)
        arg0, arg1, arg2, redacted = struct.unpack_from("<QQQQ", rec, 48)
        argc = rec[92]
        if seq != first + index or _class > 7 or flags_rec & ~7 or argc > 3:
            raise ValueError("bad record")
        if flags_rec & 2:
            if arg1 != 0 or redacted == 0:
                raise ValueError("bad redaction")
        if flags_rec == 0 and redacted != 0:
            raise ValueError("unexpected redaction hash")
        if argc < 3 and arg2 != 0:
            raise ValueError("argument outside argc")
        if argc < 2 and arg1 != 0:
            raise ValueError("argument outside argc")
        if argc < 1 and arg0 != 0:
            raise ValueError("argument outside argc")
    return {"events": events, "dropped": dropped, "seq_gap": gap, "off": bool(flags & FLAG_OFF)}


def self_test() -> int:
    records = [make_record(i, i) for i in range(3)]
    first = receipt(records, capacity=4)
    second = receipt([make_record(i, i) for i in range(3)], capacity=4)
    assert first == second, "identical inputs must produce identical receipts"
    parsed = verify(first)
    assert parsed == {"events": 3, "dropped": 0, "seq_gap": 0, "off": False}
    assert [struct.unpack_from("<Q", first, HDR + i * REC)[0] for i in range(3)] == [0, 1, 2]

    off = receipt([], capacity=4, off=True)
    assert verify(off) == {"events": 0, "dropped": 0, "seq_gap": 0, "off": True}

    overflow = receipt([make_record(1, 1), make_record(2, 2)], capacity=2, dropped=1)
    assert verify(overflow) == {"events": 2, "dropped": 1, "seq_gap": 1, "off": False}

    assert b"secret" not in first[HDR:], "raw user data leaked into record"
    mutations = {
        "predicate": (44, first[44] ^ 1),
        "bad-record-class": (HDR + 40, 0xFF),
    }
    rejected = 0
    for _name, (offset, value) in mutations.items():
        mutated = bytearray(first)
        mutated[offset] = value
        try:
            verify(bytes(mutated))
        except ValueError:
            rejected += 1
        else:
            raise AssertionError(f"mutation accepted: {_name}")
    try:
        verify(first + b"\0")
    except ValueError:
        rejected += 1
    else:
        raise AssertionError("trailing garbage accepted")
    assert rejected == 3
    print(json.dumps({"schema": "berry.syscall-trace.v1", "status": "ok", "tests": 8,
                      "mutations_rejected": rejected}, separators=(",", ":")))
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--verify", type=Path)
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if args.verify is not None:
        result = verify(args.verify.read_bytes())
        print(json.dumps({"schema": "berry.syscall-trace.v1", "status": "ok", **result}, separators=(",", ":")))
        return 0
    parser.error("choose --self-test or --verify RECEIPT")
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
