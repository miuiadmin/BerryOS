#!/usr/bin/env python3
"""symbols.py —— 把空转画像里的地址翻成内核 ELF 里的符号（berryos-33，2026-12-05）。

    python3 symbols.py <内核 ELF> <插件日志>            # 读 hetero-spin 行，逐行翻成符号
    python3 symbols.py --selftest                       # 纯逻辑自检（不读 ELF）

做法：`nm -n` 取带地址的代码符号，按「不大于该地址的最大符号」定位，再打出偏移。
Rust 的 v0 修饰名这里只做启发式解名——顺着十进制长度前缀把标识符串出来，仅供人读；
解不出来的原样打出。EL0 的地址（用户态）在内核符号表里查不到，标 user。
"""
from __future__ import annotations

import bisect
import re
import subprocess
import sys

SPIN = re.compile(r"hetero-spin: vcpu=(\d+) pc=0x([0-9a-f]+) samples=(\d+)")
IDENT = re.compile(r"[0-9A-Za-z_]+")


def v0_hint(name: str) -> str:
    """启发式解名：返回 `a::b::c` 形的标识符串；解不出返回空串。"""
    out: list[str] = []
    i = 0
    n = len(name)
    # 找所有「从这里起能一路按长度前缀走到串尾」的链，取不重叠的最长者。
    chains: list[tuple[int, int, list[str]]] = []
    for start in range(n):
        j = start
        ids: list[str] = []
        ok = True
        while j < n and name[j].isdigit():
            k = j
            while k < n and name[k].isdigit():
                k += 1
            ln = int(name[j:k])
            if ln == 0 or k + ln > n:
                ok = False
                break
            piece = name[k:k + ln]
            if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", piece):
                ok = False
                break
            ids.append(piece)
            j = k + ln
        if ok and ids and j == n:
            chains.append((start, j, ids))
    # 贪心取不重叠的链，先取最靠左能走到尾的。
    pos = 0
    for start, end, ids in sorted(chains):
        if start >= pos:
            out.extend(ids)
            pos = end
    return "::".join(out)


def load_symbols(elf: str) -> tuple[list[int], list[str]]:
    out = subprocess.run(["nm", "-n", elf], capture_output=True, text=True, check=True).stdout
    addrs: list[int] = []
    names: list[str] = []
    for line in out.splitlines():
        parts = line.split(maxsplit=2)
        if len(parts) != 3 or parts[1] not in ("t", "T"):
            continue
        try:
            a = int(parts[0], 16)
        except ValueError:
            continue
        if addrs and a == addrs[-1]:
            continue
        addrs.append(a)
        names.append(parts[2])
    return addrs, names


def resolve(addrs: list[int], names: list[str], pc: int) -> tuple[str, int]:
    i = bisect.bisect_right(addrs, pc) - 1
    if i < 0:
        return "?", 0
    return names[i], pc - addrs[i]


def main(argv: list[str]) -> int:
    if len(argv) == 2 and argv[1] == "--selftest":
        cases = {
            "_RNvNtCs41pObsR9NZE_17berry_hal_aarch649kern_lock12kern_acquire":
                "berry_hal_aarch64::kern_lock::kern_acquire",
            "_RNvNtNtCsav8LA0Ng94O_12berry_kernel5ktest19test_svc_tail_drain":
                "berry_kernel::ktest::test_svc_tail_drain",
            "secondary_entry": "",
            "": "",
        }
        for mang, want in cases.items():
            got = v0_hint(mang)
            assert got == want, (mang, got, want)
        a, n = [0x100, 0x200, 0x300], ["a", "b", "c"]
        assert resolve(a, n, 0x200) == ("b", 0)
        assert resolve(a, n, 0x2FF) == ("b", 0xFF)
        assert resolve(a, n, 0x300) == ("c", 0)
        assert resolve(a, n, 0xFF) == ("?", 0)
        print("symbols.py selftest ok")
        return 0
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    addrs, names = load_symbols(argv[1])
    total = 0
    rows: list[tuple[int, int, int, str]] = []
    with open(argv[2], encoding="utf-8", errors="replace") as f:
        for line in f:
            m = SPIN.search(line)
            if not m:
                continue
            vcpu, pc, samples = int(m.group(1)), int(m.group(2), 16), int(m.group(3))
            total += samples
            rows.append((vcpu, pc, samples, line.strip()))
    print(f"samples={total} rows={len(rows)} symbols={len(addrs)}")
    for vcpu, pc, samples, raw in rows:
        sym, off = resolve(addrs, names, pc)
        hint = v0_hint(sym)
        pct = (100.0 * samples / total) if total else 0.0
        where = "user" if not addrs or pc < addrs[0] else f"{sym}+0x{off:x}"
        if hint:
            where += f"  [{hint}]"
        print(f"vcpu={vcpu} pc=0x{pc:016x} samples={samples} ({pct:.1f}%)  {where}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
