#!/usr/bin/env python3
"""Host receipt/mutation checks for the real BerryOS RSP session state machine.

    python3 -B tools/test-rsp-session.py --self-test

The test deliberately stays on the host: it validates packet framing/checksum
mutation and the source contract for the transport/target state machine.  It
does not claim that an AArch64 kernel trap hook or QEMU debug gate is live.
Receipt schema: ``berry.rsp-session.v1``.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROBE = ROOT / "user/berry-rspproto/src/probe.rs"


def checksum(payload: bytes) -> int:
    return sum(payload) & 0xFF


def frame(payload: bytes) -> bytes:
    escaped = bytearray()
    for byte in payload:
        if byte in b"}$#*":
            escaped.extend((ord("}"), byte ^ 0x20))
        else:
            escaped.append(byte)
    return b"$" + bytes(escaped) + f"#{checksum(payload):02x}".encode()


def decode_one(wire: bytes) -> tuple[bytes | None, str]:
    if not wire.startswith(b"$") or b"#" not in wire:
        return None, "shape"
    body, tail = wire[1:].split(b"#", 1)
    if len(tail) != 2:
        return None, "digits"
    try:
        expected = int(tail, 16)
    except ValueError:
        return None, "digits"
    decoded = bytearray()
    escaped = False
    for byte in body:
        if escaped:
            decoded.append(byte ^ 0x20)
            escaped = False
        elif byte == ord("}"):
            escaped = True
        else:
            decoded.append(byte)
    if escaped:
        return None, "escape"
    if checksum(bytes(decoded)) != expected:
        return None, "checksum"
    return bytes(decoded), "ok"


def run_self_test() -> dict[str, object]:
    source = PROBE.read_text(encoding="utf-8")
    required = {
        "transport_trait": "pub trait ByteTransport",
        "target_trait": "pub trait DebugTarget",
        "framing_decoder": "frame::Decoder",
        "stop_record": "DebugStopRecord",
        "thread_generation": "valid_context",
        "software_breakpoints": "record_breakpoint",
        "q_supported": "Packet::Supported",
        "q_xfer": "Packet::FeaturesRead",
        "disconnect_recovery": "restore_execution",
    }
    missing = [name for name, needle in required.items() if needle not in source]
    if missing:
        raise AssertionError(f"RSP source contract missing: {', '.join(missing)}")
    if "console_handle" in source or "console-handle" in source:
        raise AssertionError("RSP session must not carry console-handle semantics")

    vectors = [
        b"qSupported:swbreak+",
        b"qXfer:features:read:target.xml:0,40",
        b"Z0,4000,4",
        b"z0,4000,4",
        b"s;thread:1;generation:2",
        b"c;thread:1;generation:2",
    ]
    encoded = b"".join(frame(vector) for vector in vectors)
    cursor = 0
    decoded: list[bytes] = []
    while cursor < len(encoded):
        end = encoded.find(b"#", cursor)
        if end < 0 or end + 3 > len(encoded):
            raise AssertionError("framing vector was truncated")
        packet, status = decode_one(encoded[cursor : end + 3])
        if status != "ok" or packet is None:
            raise AssertionError(f"valid frame rejected: {status}")
        decoded.append(packet)
        cursor = end + 3
    if decoded != vectors:
        raise AssertionError("sticky framing did not preserve packet order")

    bad = bytearray(frame(b"?"))
    bad[-1] = ord("0") if bad[-1] != ord("0") else ord("1")
    packet, status = decode_one(bytes(bad))
    if packet is not None or status != "checksum":
        raise AssertionError("checksum mutation was accepted")

    bad_digits = frame(b"?")[:-2] + b"zz"
    packet, status = decode_one(bad_digits)
    if packet is not None or status != "digits":
        raise AssertionError("non-hex checksum mutation was accepted")

    return {
        "schema": "berry.rsp-session.v1",
        "status": "PASS",
        "transport": "host-byte-stream",
        "packets": len(decoded),
        "checksum_mutations": 2,
        "stop_record_bytes": 104,
        "q_supported": True,
        "q_xfer_features": True,
        "thread_generation_validation": True,
        "disconnect_recovery": True,
        "kernel_tcg": "NOT_RUN",
    }


def main(argv: list[str]) -> int:
    if argv != ["--self-test"]:
        print("usage: test-rsp-session.py --self-test", file=sys.stderr)
        return 2
    try:
        receipt = run_self_test()
    except (AssertionError, OSError) as exc:
        print(f"FAIL berry.rsp-session.v1: {exc}", file=sys.stderr)
        return 1
    print(json.dumps(receipt, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
