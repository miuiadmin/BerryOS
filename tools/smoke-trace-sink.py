#!/usr/bin/env python3
"""Live x86 OVMF trace-sink smoke plus strict FAT16 receipt verifier.

The live leg reuses ``smoke-bsh-input.py``'s QMP-aware boot driver and
``smoke-berrydump-x86.py`` keyboard path.  With ``BERRY_TRACE_SINK_GATE=1``
it adds the debug-gift/build-type fw_cfg pair; the production leg deliberately
omits them.  The guest writes the exact op=12 syscall receipt to SYSTRACE.BIN,
which is extracted from the writable FAT16 disk and optionally passed through
``berry trace-export`` for a JSONL cross-check.
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import time
import select

MAGIC = b"BTRC1\0\0\0"
SCHEMA = b"berry.syscall-trace.v1"
HEADER = 96
RECORD = 96
MAX_RECORDS = 64
SECTOR = 512
VOLUME_LBA = 16
PROMPT = b"bsh> "
TRACE_COMMAND = b"berryctl trace --save /data/systrace.bin"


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
    require((version, record_size) == (1, RECORD) and 0 < capacity <= MAX_RECORDS,
            "bad receipt header")
    require(count <= capacity, "record count exceeds ring capacity")
    require(int.from_bytes(blob[44:52], "little") == 0x4A6F_6E5F_616C_6C31,
            "bad receipt predicate")
    require(int.from_bytes(blob[64:66], "little") == len(SCHEMA)
            and blob[72:72 + len(SCHEMA)] == SCHEMA, "bad receipt schema")
    require(len(blob) == HEADER + count * RECORD, "truncated or trailing sink bytes")
    seqs = []
    for i in range(count):
        seq = int.from_bytes(blob[HEADER + i * RECORD:HEADER + i * RECORD + 8], "little")
        require(not seqs or seq > seqs[-1], f"non-monotonic sequence at record {i}")
        seqs.append(seq)
    return {"schema": "berry.syscall-trace.v1", "dropped": dropped,
            "count": count, "seq": seqs}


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


def _wait_prompt(vm, out, state, timeout=90):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if not select.select([vm.stdout], [], [], 1)[0]:
            continue
        chunk = os.read(vm.stdout.fileno(), 8192)
        if not chunk:
            raise RuntimeError("x86 OVMF serial EOF before bsh prompt")
        out.write(chunk)
        out.flush()
        state[0] += chunk
        if state[0].replace(b"\r", b"").endswith(PROMPT):
            return state[0]
    raise TimeoutError("x86 OVMF bsh prompt timeout")


def _drive_trace(B, G, positive):
    def drive(vm, out, qmp, _screen=None):
        state = [b""]
        _wait_prompt(vm, out, state)
        B["require_halt"](qmp)
        vm.stdin.write(TRACE_COMMAND + b"\n")
        vm.stdin.flush()
        transcript = _wait_prompt(vm, out, state)
        text = transcript.replace(b"\r", b"")
        if positive:
            require(b"berryctl trace --save /data/systrace.bin ok dropped=0 count=" in text,
                    "trace save success marker missing")
        else:
            require(b"berryctl: trace gift refused" in text, "production refusal marker missing")
        return transcript
    return drive


def export_jsonl(berry: Path, receipt: bytes, out: Path) -> list[dict]:
    with tempfile.NamedTemporaryFile(prefix="systrace-", suffix=".bin") as source:
        source.write(receipt)
        source.flush()
        run = subprocess.run([str(berry), "trace-export", "--input", source.name, "--format", "jsonl"],
                             check=True, capture_output=True, text=True)
    lines = [json.loads(line) for line in run.stdout.splitlines() if line]
    out.write_text(run.stdout, encoding="utf-8")
    require(lines and lines[0]["type"] == "header", "trace-export header missing")
    return lines


def run_live(args) -> dict:
    B = runpy.run_path(str(Path(__file__).with_name("smoke-bsh-input.py")))
    G = runpy.run_path(str(Path(__file__).with_name("smoke-berrydump-x86.py")))
    symbols = B["load_symbols"](args.bsh_map)
    seed = args.disk.read_bytes()
    args.output.mkdir(parents=True, exist_ok=True)
    legs = {}
    with tempfile.TemporaryDirectory(dir="/tmp") as temp:
        temp = Path(temp)
        for name, positive in (("debug", True), ("production", False)):
            writable = temp / f"{name}.img"
            writable.write_bytes(seed)
            log = args.output / f"{name}.log"
            leg_work = temp / name
            leg_work.mkdir()
            os.environ.pop("BERRY_TRACE_SINK_GATE", None)
            if positive:
                os.environ["BERRY_TRACE_SINK_GATE"] = "1"
            B["boot"](leg_work, args.code, args.vars, args.image, log, symbols, False,
                      drive_guest=_drive_trace(B, G, positive), data_disk=writable,
                      validate=lambda _sym, _trace: None)
            serial = log.read_bytes().replace(b"\r", b"")
            if positive:
                receipt = fat_file(writable.read_bytes())
                decoded = decode_sink(receipt)
                args.output.joinpath("SYSTRACE.BIN").write_bytes(receipt)
                rows = []
                if args.berry:
                    rows = export_jsonl(args.berry, receipt, args.output / "trace.jsonl")
                    header = rows[0]
                    records = rows[1:]
                    require(header["events"] == decoded["count"]
                            and header["dropped"] == decoded["dropped"], "JSONL header mismatch")
                    require([row["seq"] for row in records] == decoded["seq"], "JSONL sequence mismatch")
                legs[name] = decoded | {"jsonl_records": max(0, len(rows) - 1)}
            else:
                try:
                    fat_file(writable.read_bytes())
                except ValueError as error:
                    require("missing" in str(error), "production unexpectedly wrote SYSTRACE.BIN")
                else:
                    raise AssertionError("production unexpectedly wrote SYSTRACE.BIN")
                legs[name] = {"refused": True, "serial_marker": b"berryctl: trace gift refused" in serial}
    os.environ.pop("BERRY_TRACE_SINK_GATE", None)
    args.output.joinpath("summary.json").write_text(json.dumps(legs, indent=2, sort_keys=True) + "\n")
    return legs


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
    parser.add_argument("--image", type=Path)
    parser.add_argument("--code", type=Path)
    parser.add_argument("--vars", type=Path)
    parser.add_argument("--bsh-map", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--berry", type=Path)
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    required = (args.disk, args.image, args.code, args.vars, args.bsh_map, args.output)
    if any(path is None for path in required):
        parser.error("live mode requires --disk --image --code --vars --bsh-map --output")
    print(json.dumps(run_live(args), sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
