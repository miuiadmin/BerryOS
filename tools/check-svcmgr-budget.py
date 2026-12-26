#!/usr/bin/env python3
"""Check the fixed svcmgr flat-image and pager-stack budget.

The release ELF is intentionally stripped, so this gate reads the ELF section
table directly instead of depending on ``readelf``/``nm``.  The flat image is
checked separately because the linker section size and the emitted flat file
are two different failure surfaces.
"""

from __future__ import annotations

import argparse
import json
import struct
import sys
import tempfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
PAGER_ENTRY = 0x34000
FLAT_MAX = 212_992
DEFAULT_MARGIN = 2 * 1024
DEFAULT_ELF = ROOT / "cargo-target/aarch64-unknown-none/release/svcmgr"
DEFAULT_FLAT = ROOT / "kernel/src/userbins/svcmgr.bin"


class BudgetError(ValueError):
    pass


def _section_table(blob: bytes) -> dict[str, tuple[int, int, int]]:
    """Return name -> (type, address, size) for an ELF64 little-endian file."""

    if len(blob) < 64 or blob[:4] != b"\x7fELF":
        raise BudgetError("ELF header missing")
    if blob[4] != 2 or blob[5] != 1 or blob[6] != 1:
        raise BudgetError("expected ELF64 little-endian ELF")
    header = struct.unpack_from("<16sHHIQQQIHHHHHH", blob, 0)
    shoff, shentsize, shnum, shstrndx = header[6], header[11], header[12], header[13]
    if shentsize != 64 or shnum == 0 or shstrndx >= shnum:
        raise BudgetError("invalid ELF section table header")
    table_end = shoff + shentsize * shnum
    if shoff < 64 or table_end > len(blob):
        raise BudgetError("ELF section table truncated")
    sections = []
    for index in range(shnum):
        sections.append(struct.unpack_from("<IIQQQQIIQQ", blob, shoff + index * shentsize))
    str_off, str_size = sections[shstrndx][4], sections[shstrndx][5]
    if str_off + str_size > len(blob):
        raise BudgetError("ELF section-name table truncated")
    strings = blob[str_off : str_off + str_size]
    result: dict[str, tuple[int, int, int]] = {}
    for name_off, section_type, _flags, address, offset, size, *_ in sections:
        if name_off >= len(strings):
            raise BudgetError("ELF section name offset out of range")
        end = strings.find(b"\0", name_off)
        if end < 0:
            raise BudgetError("unterminated ELF section name")
        name = strings[name_off:end].decode("ascii", errors="strict")
        result[name] = (section_type, address, size)
    return result


def inspect_elf(path: Path) -> dict[str, int]:
    try:
        sections = _section_table(path.read_bytes())
    except FileNotFoundError as exc:
        raise BudgetError(f"ELF missing: {path}") from exc
    for required in (".data", ".bss"):
        if required not in sections:
            raise BudgetError(f"ELF section missing: {required}")
    _data_type, data_start, data_size = sections[".data"]
    bss_type, bss_start, bss_size = sections[".bss"]
    if bss_type != 8:  # SHT_NOBITS
        raise BudgetError(".bss is not SHT_NOBITS")
    data_end = data_start + data_size
    bss_end = bss_start + bss_size
    rw_end = max(data_end, bss_end)
    pager = sections.get(".pager_entry")
    if pager is None or pager[1] != PAGER_ENTRY:
        raise BudgetError(f".pager_entry must start at 0x{PAGER_ENTRY:x}")
    return {
        "data_start": data_start,
        "data_size": data_size,
        "data_end": data_end,
        "bss_start": bss_start,
        "bss_size": bss_size,
        "bss_end": bss_end,
        "rw_end": rw_end,
        "pager_entry": pager[1],
        "pager_size": pager[2],
    }


def check_budget(elf: Path, flat: Path, margin: int = DEFAULT_MARGIN) -> dict[str, object]:
    if margin < 0 or margin >= PAGER_ENTRY:
        raise BudgetError("margin must be in [0, 0x34000)")
    info = inspect_elf(elf)
    try:
        flat_size = flat.stat().st_size
    except FileNotFoundError as exc:
        raise BudgetError(f"flat image missing: {flat}") from exc
    limit = PAGER_ENTRY - margin
    if info["rw_end"] > limit:
        raise BudgetError(
            f".data+.bss end 0x{info['rw_end']:x} exceeds budget "
            f"0x{limit:x} (pager=0x{PAGER_ENTRY:x}, margin={margin})"
        )
    if flat_size > FLAT_MAX:
        raise BudgetError(f"flat image {flat_size}B exceeds --max {FLAT_MAX}")
    return {
        "schema": "berry.svcmgr-budget.v1",
        "elf": str(elf),
        "flat": str(flat),
        "pager_entry": PAGER_ENTRY,
        "margin": margin,
        "rw_end": info["rw_end"],
        "bss_end": info["bss_end"],
        "data_end": info["data_end"],
        "bss_headroom": PAGER_ENTRY - info["rw_end"],
        "flat_size": flat_size,
        "flat_max": FLAT_MAX,
        "flat_headroom": FLAT_MAX - flat_size,
    }


def _fixture_elf(bss_end: int) -> bytes:
    """Build a tiny valid ELF section table for the mutation matrix."""

    names = b"\0.data\0.bss\0.pager_entry\0.shstrtab\0"
    name_data, name_bss, name_pager, name_strings = 1, 7, 12, 25
    shoff = 64
    shnum = 5
    payload_off = shoff + shnum * 64
    sections = [
        (0, 0, 0, 0, 0, 0, 0, 0, 0, 0),
        (name_data, 1, 3, 0x1000, 0, 0x100, 0, 0, 8, 0),
        (name_bss, 8, 3, bss_end - 0x100, 0, 0x100, 0, 0, 8, 0),
        (name_pager, 1, 6, PAGER_ENTRY, 0, 0x100, 0, 0, 16, 0),
        (name_strings, 3, 0, 0, payload_off, len(names), 0, 0, 1, 0),
    ]
    header = struct.pack(
        "<16sHHIQQQIHHHHHH",
        b"\x7fELF\x02\x01\x01" + b"\0" * 9,
        2,
        183,
        1,
        0x1000,
        0,
        shoff,
        0,
        64,
        0,
        0,
        64,
        shnum,
        4,
    )
    return header + b"".join(struct.pack("<IIQQQQIIQQ", *section) for section in sections) + names


def self_test() -> int:
    with tempfile.TemporaryDirectory(prefix="svcmgr-budget-") as directory:
        root = Path(directory)
        elf = root / "svcmgr"
        flat = root / "svcmgr.bin"
        def baseline() -> None:
            elf.write_bytes(_fixture_elf(PAGER_ENTRY - DEFAULT_MARGIN))
            flat.write_bytes(b"\0" * FLAT_MAX)

        baseline()
        check_budget(elf, flat)

        mutations = 0
        for label, mutate in (
            (
                "bss-end-over-margin",
                lambda: elf.write_bytes(_fixture_elf(PAGER_ENTRY - DEFAULT_MARGIN + 1)),
            ),
            ("flat-over-max", lambda: flat.write_bytes(b"\0" * (FLAT_MAX + 1))),
            ("missing-elf", lambda: check_budget(root / "missing.elf", flat)),
        ):
            baseline()
            try:
                mutate()
                if label != "missing-elf":
                    check_budget(elf, flat)
            except BudgetError:
                mutations += 1
        if mutations != 3:
            raise AssertionError(f"budget self-test rejected {mutations}/3 mutations")
    return mutations


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--elf", type=Path, default=DEFAULT_ELF)
    parser.add_argument("--flat", type=Path, default=DEFAULT_FLAT)
    parser.add_argument("--margin", type=int, default=DEFAULT_MARGIN)
    parser.add_argument("--check", action="store_true", help="check the release ELF and flat image")
    parser.add_argument("--self-test", action="store_true", help="run mutation self-tests")
    args = parser.parse_args(argv)
    try:
        if args.self_test:
            print(f"svcmgr budget self-test: {self_test()} mutations rejected, baseline green")
            return 0
        print(json.dumps(check_budget(args.elf, args.flat, args.margin), sort_keys=True))
        return 0
    except (BudgetError, OSError, struct.error) as exc:
        print(f"svcmgr budget: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
