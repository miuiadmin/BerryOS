#!/usr/bin/env python3
"""x86 FAT16 syscall trace sink smoke verifier.

The live OVMF leg drives ``berryctl trace --save /data/systrace.bin``; this
helper reads the writable data-disk image after QEMU exits, extracts the root
8.3 file, applies the same framing/sequence checks as the guest codec, and can
pipe it through ``berry trace-export`` for JSONL evidence.
"""
from __future__ import annotations

import argparse
import json
import subprocess
import tempfile
from pathlib import Path

MAGIC = b"BTRC1\0\0\0"
SCHEMA = b"berry.syscall-trace.v1"
HEADER = 96
RECORD = 96
MAX_RECORDS = 64
SECTOR = 512
VOLUME_LBA = 16


def require(ok: bool, message: str) -> None:
    if not ok:
        raise ValueError(message)


def decode_sink(blob: bytes) -> dict:
    require(len(blob) >= HEADER and blob[:8] == MAGIC, "bad berry.syscall-trace.v1 magic")
    version = int.from_bytes(blob[8:10], "little")
    record_size = int.from_bytes(blob[12:14], "little")
    capacity = int.from_bytes(blob[14:16], "little")
    count = int.from_bytes(blob[16:20], "little")
    dropped = int.from_bytes(blob[20:28], "little")
    require((version, record_size) == (1, RECORD) and 0 < capacity <= MAX_RECORDS, "bad receipt header")
    require(count <= capacity, "record count exceeds ring capacity")
    require(blob[72:72 + len(SCHEMA)] == SCHEMA, "bad receipt schema")
    require(len(blob) == HEADER + count * RECORD, "truncated or trailing sink bytes")
    seqs = []
    for i in range(count):
        rec = blob[HEADER + i * RECORD:HEADER + (i + 1) * RECORD]
        seq = int.from_bytes(rec[:8], "little")
        require(not seqs or seq > seqs[-1], f"non-monotonic sequence at record {i}")
        seqs.append(seq)
    return {"schema": "berry.syscall-trace.v1",
            "dropped": dropped, "count": count, "seq": seqs}


def fat_file(image: bytes, wanted: bytes = b"SYSTRACEBIN") -> bytes:
    base = VOLUME_LBA * SECTOR
    require(len(image) >= base + SECTOR, "data disk too short")
    bpb = image[base:base + SECTOR]
    require(int.from_bytes(bpb[11:13], "little") == SECTOR, "unexpected FAT sector size")
    spc = bpb[13]
    reserved = int.from_bytes(bpb[14:16], "little")
    nfats = bpb[16]
    root_entries = int.from_bytes(bpb[17:19], "little")
    fat_sectors = int.from_bytes(bpb[22:24], "little")
    root_secs = (root_entries * 32 + SECTOR - 1) // SECTOR
    root_lba = reserved + nfats * fat_sectors
    data_lba = root_lba + root_secs
    root = image[base + root_lba * SECTOR:base + (root_lba + root_secs) * SECTOR]
    entry = None
    for off in range(0, len(root), 32):
        row = root[off:off + 32]
        if row[0] == 0:
            break
        if row[0] == 0xE5 or row[11] in (0x08, 0x0F):
            continue
        if row[:11] == wanted:
            entry = (int.from_bytes(row[26:28], "little"), int.from_bytes(row[28:32], "little"))
            break
    require(entry is not None, "SYSTRACE.BIN missing from FAT16 root")
    cluster, size = entry
    fat = image[base + reserved * SECTOR:base + (reserved + fat_sectors) * SECTOR]
    out = bytearray()
    seen = set()
    while len(out) < size:
        require(cluster >= 2 and cluster not in seen, "bad FAT16 chain")
        seen.add(cluster)
        start = base + (data_lba + (cluster - 2) * spc) * SECTOR
        out.extend(image[start:start + spc * SECTOR])
        nxt = int.from_bytes(fat[cluster * 2:cluster * 2 + 2], "little")
        require(nxt >= 0xFFF8 or nxt >= 2, "bad FAT16 next cluster")
        if nxt >= 0xFFF8:
            break
        cluster = nxt
    return bytes(out[:size])


def self_test() -> int:
    records = b"".join(i.to_bytes(8, "little") + bytes(RECORD - 8) for i in (3, 4))
    header = bytearray(HEADER)
    header[:8] = MAGIC
    header[8:10] = (1).to_bytes(2, "little")
    header[10:12] = HEADER.to_bytes(2, "little")
    header[12:14] = RECORD.to_bytes(2, "little")
    header[14:16] = MAX_RECORDS.to_bytes(2, "little")
    header[16:20] = (2).to_bytes(4, "little")
    header[20:28] = (3).to_bytes(8, "little")
    header[44:52] = (0x4A6F_6E5F_616C_6C31).to_bytes(8, "little")
    header[64:66] = len(SCHEMA).to_bytes(2, "little")
    header[72:72 + len(SCHEMA)] = SCHEMA
    blob = bytes(header) + records
    doc = decode_sink(blob)
    require(doc["dropped"] == 3 and doc["count"] == 2 and doc["seq"] == [3, 4], "good frame drift")
    rejected = 0
    for bad in (blob[:-1], blob + b"\0", b"X" + blob[1:], blob[:16] + (65).to_bytes(4, "little") + blob[20:]):
        try:
            decode_sink(bad)
        except ValueError:
            rejected += 1
    require(rejected == 4, "mutation accepted")
    print(json.dumps({"schema": "berry.syscall-trace.v1", "status": "ok", "mutations_rejected": rejected}, separators=(",", ":")))
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--disk", type=Path)
    parser.add_argument("--berry", type=Path, help="optional berry binary for JSONL export")
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if args.disk is None:
        parser.error("choose --self-test or --disk DATA_IMG")
    blob = fat_file(args.disk.read_bytes())
    doc = decode_sink(blob)
    if args.berry is not None:
        with tempfile.NamedTemporaryFile(prefix="systrace-", suffix=".bin") as sink:
            sink.write(blob)
            sink.flush()
            result = subprocess.run([str(args.berry), "trace-export", "--input", sink.name, "--format", "jsonl"],
                                    check=True, capture_output=True, text=True)
        print(result.stdout, end="")
    else:
        print(json.dumps(doc, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
