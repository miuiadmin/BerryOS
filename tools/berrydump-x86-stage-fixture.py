#!/usr/bin/env python3
"""Generate the non-executed two-segment ELF for the x86 EFI staging smoke."""

from pathlib import Path
import struct
import sys


base = 0x0200_0000
blob = bytearray(0x220)
struct.pack_into("<16sHHIQQQIHHHHHH", blob, 0, b"\x7fELF\x02\x01\x01", 2, 62, 1,
                 base, 64, 0, 0, 64, 56, 2, 0, 0, 0)
for i, (off, addr, flags, payload) in enumerate([
    (0x200, base, 5, b"TEXT"), (0x210, base + 0x1000, 6, b"DATA"),
]):
    struct.pack_into("<IIQQQQQQ", blob, 64 + 56 * i, 1, flags, off, addr, addr, len(payload), 32, 1)
    blob[off:off + len(payload)] = payload
Path(sys.argv[1]).write_bytes(blob)
