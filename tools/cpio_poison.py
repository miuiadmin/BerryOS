#!/usr/bin/env python3
"""cpio_poison.py —— 把 mkcpio newc 归档里一个条目的 ELF 魔数清零（同尺寸，原位改写）。

给 init 注入腿（tools/smoke-initfail.sh）造毒卷用。svcmgr 对拉不起来的非关键
服务打一行可见降级（`eco: <服务> spawn`）后继续走到 bsh；而条目不在卷里时它
根本不试（`cpio_find` 无命中即跳过，不打降级行）。所以要的是「条目在、ELF 坏」
——原位把数据头 4 字节清零，不是把条目删掉。其余字节与偏移一概不动。

分卷的事实（2026-11-24 真卷实测定谳）：mkcpio --split 32 的 rootfs0.cpio、
rootfs1.cpio 不是各自独立的归档，是一份连续归档按 32MiB 切开的字节段——内核按
「连续前缀发现序」把它们接起来读，条目可以跨卷（rootfs0 末尾的 bin/rm 一直延到
rootfs1 开头）。所以本件把给进来的各卷当成一条连续流来定位条目，只改写命中的
那一卷，输出到 --out-dir 下同名文件；其余卷调用方照用原件。

  python3 tools/cpio_poison.py --entry <名字> --out-dir <目录> <卷0.cpio> [<卷1.cpio> …]
  python3 tools/cpio_poison.py --selftest

退出：0 已出毒卷（stdout 一行 = 被改写的卷的文件名）/ 3 整条流里没有该条目（不
出文件）/ 2 读不出，或条目头不是 ELF 魔数（布局假设破了——宁可不出毒卷也不乱写）。

只认 mkcpio 的定值形态：newc 头 110B、名字紧随头、头与数据各按 4096B 垫料对齐
（cpio_filter 同款解析）；各卷长度须是 4096 的整数倍（末卷除外），否则接缝处
对齐就断了，拒判。"""
from __future__ import annotations

import sys
from pathlib import Path

HEADER_SIZE = 110
PAD = 4096
MAGIC = b"070701"
TRAILER = b"TRAILER!!!"
ELF = b"\x7fELF"
USAGE = "用法：cpio_poison.py --entry <名字> --out-dir <目录> <卷0.cpio> [<卷1.cpio> …] | --selftest"


def _up(x: int) -> int:
    return (x + PAD - 1) // PAD * PAD


def _bases(vols: list[bytes]) -> list[int]:
    """各卷在连续流里的起点；顺带执法「非末卷长度是 4096 的整数倍」。"""
    bases, pos = [], 0
    for i, v in enumerate(vols):
        bases.append(pos)
        pos += len(v)
        if i < len(vols) - 1 and len(v) % PAD:
            raise RuntimeError(f"第 {i} 卷长度 {len(v)} 不是 {PAD} 的整数倍——接缝处条目对齐会断")
    return bases


def parse(vols: list[bytes]) -> dict[bytes, tuple[int, int]]:
    """连续流 → {条目名: (数据起址的绝对偏移, 数据长度)}。遇 trailer 即止。"""
    bases = _bases(vols)
    total = bases[-1] + len(vols[-1])

    def at(offset: int, size: int) -> bytes:
        for i in range(len(vols) - 1, -1, -1):
            if offset >= bases[i]:
                return vols[i][offset - bases[i]:offset - bases[i] + size]
        raise RuntimeError("偏移越界")

    out: dict[bytes, tuple[int, int]] = {}
    pos = 0
    while pos + HEADER_SIZE <= total:
        header = at(pos, HEADER_SIZE)
        if header[:6] != MAGIC:
            raise RuntimeError(f"偏移 {pos} 的 cpio 头魔数不是 {MAGIC.decode()}")
        try:
            size = int(header[54:62], 16)
            namesize = int(header[94:102], 16)
        except ValueError as exc:
            raise RuntimeError(f"偏移 {pos} 的 cpio 头字段不是十六进制") from exc
        name_end = pos + HEADER_SIZE + namesize
        if namesize == 0 or name_end > total:
            raise RuntimeError(f"偏移 {pos} 的 cpio 条目名畸形")
        name = bytes(at(pos + HEADER_SIZE, namesize - 1))
        if at(name_end - 1, 1) != b"\x00":
            raise RuntimeError(f"偏移 {pos} 的 cpio 条目名没有 NUL 结尾")
        if name == TRAILER:
            return out
        data_start = pos + _up(HEADER_SIZE + namesize)
        data_end = data_start + size
        if data_end > total:
            raise RuntimeError(f"条目 {name.decode(errors='replace')} 的数据越界（流被截断？）")
        if name in out:
            raise RuntimeError(f"条目 {name.decode(errors='replace')} 在流里出现多次")
        out[name] = (data_start, size)
        pos = _up(data_end)
    raise RuntimeError("流里没有 cpio trailer（mkcpio 归档末尾应有 TRAILER!!!）")


def poison(vols: list[bytes], entry: bytes) -> tuple[list[bytes], int]:
    """→ (改写后的各卷, 命中的卷号；没命中 = -1)。只动命中条目的数据头 4 字节。"""
    where = parse(vols).get(entry)
    if where is None:
        return vols, -1
    data_start, size = where
    bases = _bases(vols)
    idx = max(i for i in range(len(vols)) if bases[i] <= data_start)
    off = data_start - bases[idx]
    # 数据头 4 字节落在同一卷里：数据起址按 4096 对齐，卷界也是 4096 的整数倍。
    if size < 4 or vols[idx][off:off + 4] != ELF:
        raise RuntimeError(f"条目 {entry.decode(errors='replace')} 的数据头不是 ELF 魔数——布局假设破了，拒写")
    out = list(vols)
    vol = bytearray(out[idx])
    vol[off:off + 4] = b"\x00" * 4
    out[idx] = bytes(vol)
    return out, idx


def _mkcpio(entries: list[tuple[bytes, bytes]]) -> bytes:
    """合成 mkcpio 定值形态的连续归档（自检夹具用）：头 + 名 + 数据，各按 4096B 垫料。"""
    blob = bytearray()
    for name, data in list(entries) + [(TRAILER, b"")]:
        # 域序（各 8 位十六进制）：ino mode uid gid nlink mtime filesize devmajor
        # devminor rdevmajor rdevminor namesize check——自检只填 filesize 与 namesize。
        blob += MAGIC + b"0" * 48 + f"{len(data):08x}".encode() + b"0" * 32
        blob += f"{len(name) + 1:08x}".encode() + b"0" * 8
        blob += name + b"\x00"
        blob += b"\x00" * (_up(len(blob)) - len(blob))
        blob += data
        blob += b"\x00" * (_up(len(blob)) - len(blob))
    return bytes(blob)


def selftest() -> int:
    ok = True

    def check(name: str, cond: bool) -> None:
        nonlocal ok
        ok = ok and cond
        print(f"cpio-poison 自检: {'腿绿' if cond else 'FAIL'} {name}")

    # 夹具里的 ELF 魔数写死字面量，不取模块常量——否则把常量改坏时夹具跟着坏，腿就哑了。
    thermal = b"\x7fELF" + bytes(range(256)) * 24  # 6152B：数据跨两个 4096 块，才切得出跨卷条目
    other = b"\x7fELF" + b"\x11" * 300
    stream = _mkcpio([(b"bin/a", other), (b"bin/berry-thermal", thermal), (b"bin/z", other)])
    vols = [stream]                           # 单卷形态
    out, idx = poison(vols, b"bin/berry-thermal")
    # 取值走 .get：解析被改坏时腿要报 FAIL，不是抛异常中断后面的腿。
    ds, sz = parse(vols).get(b"bin/berry-thermal", (-1, 0))
    od = parse(vols).get(b"bin/a", (-1, 0))[0]
    check("毒得到：只清条目数据头 4 字节，长度不变，别的条目逐字节不动",
          idx == 0 and len(out[0]) == len(stream) and out[0][ds:ds + 4] == b"\x00" * 4
          and out[0][ds + 4:ds + sz] == stream[ds + 4:ds + sz] and out[0][od:od + 304] == other
          and parse(out) == parse(vols))
    out0, idx0 = poison(vols, b"bin/absent")
    check("条目不在：各卷原样、命中 -1（删条目不是本件的活——svcmgr 对缺条目不打降级行）",
          idx0 == -1 and out0 == vols)
    cut = ds + 4096                           # 在 thermal 数据里的块界切一刀：条目跨两卷
    two = [stream[:cut], stream[cut:]]
    out2, idx2 = poison(two, b"bin/berry-thermal")
    check("条目跨卷：按连续流定位，只改写数据头所在的那一卷，另一卷逐字节不动",
          idx2 == 0 and out2[0] == stream[:ds] + b"\x00" * 4 + stream[ds + 4:cut] and out2[1] == two[1]
          and parse(out2) == parse(vols))
    cut2 = ds                                 # 落在 thermal 的头之前：thermal 整卷在后
    two_b = [stream[:cut2], stream[cut2:]]
    out3, idx3 = poison(two_b, b"bin/berry-thermal")
    check("条目整卷在后：改写的是后一卷", idx3 == 1 and out3[0] == two_b[0] and out3[1] != two_b[1])
    try:
        poison([stream[:cut + 1], stream[cut + 1:]], b"bin/berry-thermal")  # 差一字节：接缝歪了
        misaligned = False
    except RuntimeError:
        misaligned = True
    check("非末卷长度不是 4096 的整数倍：接缝对齐会断，拒判", misaligned)
    bad = _mkcpio([(b"bin/plain", b"XXXX" + b"\x00" * 100)])
    try:
        poison([bad], b"bin/plain")
        refused = False
    except RuntimeError:
        refused = True
    check("条目在但数据头不是 ELF 魔数：拒写", refused)
    try:
        poison([b"garbage-not-a-cpio" + b"\x00" * 8192], b"bin/x")
        broke = False
    except RuntimeError:
        broke = True
    check("不是 cpio 的字节：读不出即拒", broke)
    import contextlib
    import io
    import tempfile
    with tempfile.TemporaryDirectory() as td:
        t = Path(td)
        (t / "rootfs0.cpio").write_bytes(two[0])
        (t / "rootfs1.cpio").write_bytes(two[1])
        (t / "out").mkdir()
        buf_out, buf_err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(buf_out), contextlib.redirect_stderr(buf_err):
            rc = [main(["--entry", e, "--out-dir", str(t / "out"), str(t / "rootfs0.cpio"), str(t / "rootfs1.cpio")])
                  for e in ("bin/berry-thermal", "bin/absent")]
            rc.append(main(["--entry", "bin/berry-thermal", "--bogus", str(t / "rootfs0.cpio")]))
            rc.append(main(["--entry", "bin/berry-thermal", "--out-dir", str(t / "out"), str(t / "missing.cpio")]))
        check("命令行：0 出毒卷且 stdout 报被改写的卷名 / 3 没有（不出文件）/ 2 用法错或读不出",
              rc == [0, 3, 2, 2] and buf_out.getvalue().splitlines()[0] == "rootfs0.cpio"
              and sorted(p.name for p in (t / "out").iterdir()) == ["rootfs0.cpio"]
              and (t / "out" / "rootfs0.cpio").read_bytes() == out2[0])
    print(f"cpio-poison 自检：{'PASS' if ok else 'FAIL'}（毒得到/条目不在/跨卷/整卷在后/接缝拒判/非 ELF 拒写/坏流拒判/命令行）")
    return 0 if ok else 1


def main(argv: list[str]) -> int:
    if argv == ["--selftest"]:
        return selftest()
    if "--entry" not in argv or "--out-dir" not in argv:
        print(USAGE, file=sys.stderr)
        return 2
    i, j = argv.index("--entry"), argv.index("--out-dir")
    if i + 1 >= len(argv) or j + 1 >= len(argv) or argv[i + 1].startswith("--") or argv[j + 1].startswith("--"):
        print(USAGE, file=sys.stderr)
        return 2
    skip = {i, i + 1, j, j + 1}
    vols_paths = [Path(a) for k, a in enumerate(argv) if k not in skip]
    if not vols_paths:
        print(USAGE, file=sys.stderr)
        return 2
    try:
        vols = [p.read_bytes() for p in vols_paths]
        out, idx = poison(vols, argv[i + 1].encode("utf-8"))
    except (OSError, RuntimeError, ValueError) as exc:
        print(f"cpio-poison: {exc}", file=sys.stderr)
        return 2
    if idx < 0:
        print(f"cpio-poison: 这几卷里没有 {argv[i + 1]}", file=sys.stderr)
        return 3
    dest = Path(argv[j + 1]) / vols_paths[idx].name
    dest.write_bytes(out[idx])
    print(vols_paths[idx].name)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
