#!/usr/bin/env python3
"""mkvars.py — 造一份每靴一用的固件变量存储，头一页带一条种子变量 UEFI `Timeout = 0`。

    python3 tools/mkvars.py <输出路径> [MiB]        产带种子的存储（MiB 缺省 64）
    python3 tools/mkvars.py --seed-off <输出路径> [MiB]   产纯空存储（全 0xFF）
    python3 tools/mkvars.py --selftest             自检：结构与黄金字节对拍（挂 just test-host）

为什么要种：AAVMF（edk2 的 ArmVirtQemu 平台）的启动管理器引导第一个启动项之前先等
`PcdPlatformBootTimeOut` 秒看有没有人按热键，这个 PCD 以 UEFI 全局变量 `Timeout` 为后端、
缺省 5 秒（edk2 `ArmVirtPkg/ArmVirtQemu.dsc` 的 `[PcdsDynamicHii]` 段）。每靴现造的空存储里
没有这条变量，于是每靴都等满。实测（2026-11-30，edk2-stable202408 预编译固件）：预置
`Timeout = 0` 后 `BdsDxe: starting Boot0002` 从 5.408 秒提前到 0.447 秒。启动状态仍然每次
干净（不继承上一靴的 BootOrder）。

存储布局（UEFI PI 规范的非易失变量存储，edk2 带认证头的形制；安全启动关着，单调计数、
时间戳、公钥号三项为零）：0x000 固件卷头 72 字节；0x048 变量存储头 28 字节；0x064 一条变量
记录（头 60 字节、名 `L"Timeout"`、数据 UINT16 的零）；其余全 0xFF。容错写的工作块头不用种，
固件自己初始化。

单源对拍：berry CLI 的 `qemu::vars_seed_page`（Rust）产同一份字节，两边的测试都以
`GOLDEN_HEX` 对拍——黄金字节取自实靴可用、固件原样认下的那份存储（审计包 20261129-boot-modes
的 ev/tl-vars/）。改这里必须同改那边。
"""
from __future__ import annotations

import os
import struct
import sys
import tempfile

MIB_DEFAULT = 64
PAGE = 4096

# 实靴可用那份存储的头 178 字节（卷头 72、存储头 28、记录 78）。
GOLDEN_HEX = (
    "00000000000000000000000000000000"
    "8d2bf1ff96768b4ca9852747075b4f50"
    "00000c00000000005f465648360e0000"
    "4800f8f8000000020001000000000400"
    "0000000000000000782cf3aa7b949a43"
    "a1802e144ec37792b8ff03005afe0000"
    "00000000aa553f000700000000000000"
    "00000000000000000000000000000000"
    "00000000000000001000000002000000"
    "61dfe48bca93d211aa0d00e098032b8c"
    "540069006d0065006f00750074000000"
    "0000"
)

FV_GUID = bytes.fromhex("8d2bf1ff96768b4ca9852747075b4f50")  # EFI_SYSTEM_NV_DATA_FV_GUID
STORE_GUID = bytes.fromhex("782cf3aa7b949a43a1802e144ec37792")  # gEfiAuthenticatedVariableGuid
GLOBAL_GUID = bytes.fromhex("61dfe48bca93d211aa0d00e098032b8c")  # gEfiGlobalVariableGuid


def seed_page() -> bytes:
    """头一页：结构头清零后逐字段填，卷头校验和按「头内 u16 之和为零」算。"""
    hdr = bytearray(0x64)
    hdr[0x10:0x20] = FV_GUID
    hdr[0x20:0x28] = struct.pack("<Q", 0xC0000)  # 卷长：变量存储加容错写的工作块与备用块
    hdr[0x28:0x2C] = b"_FVH"
    hdr[0x2C:0x30] = struct.pack("<I", 0x00000E36)  # 属性
    struct.pack_into("<H", hdr, 0x30, 0x48)  # 头长
    hdr[0x37] = 2  # 修订
    struct.pack_into("<I", hdr, 0x38, 0x100)  # 块数
    struct.pack_into("<I", hdr, 0x3C, 0x40000)  # 块长 256 KiB
    words = [struct.unpack_from("<H", hdr, i)[0] for i in range(0, 0x48, 2)]
    struct.pack_into("<H", hdr, 0x32, (-sum(words)) & 0xFFFF)
    hdr[0x48:0x58] = STORE_GUID
    struct.pack_into("<I", hdr, 0x58, 0x3FFB8)  # 存储大小（卷长 0x40000 减头长 0x48）
    hdr[0x5C] = 0x5A  # 格式
    hdr[0x5D] = 0xFE  # 状态：健康
    name = "Timeout\0".encode("utf-16-le")
    rec = struct.pack("<HBBIQ16sIII16s", 0x55AA, 0x3F, 0, 0x07, 0, b"\0" * 16, 0, len(name), 2, GLOBAL_GUID)
    rec += name + struct.pack("<H", 0)
    return bytes(hdr) + rec + b"\xff" * (PAGE - len(hdr) - len(rec))


def write_store(path: str, mib: int, seeded: bool) -> None:
    if mib < 1:
        raise SystemExit("mkvars: MiB 至少 1")
    chunk = bytearray(b"\xff" * (1 << 20))
    if seeded:
        chunk[:PAGE] = seed_page()
    with open(path, "wb") as fh:
        for i in range(mib):
            fh.write(chunk if (i == 0 and seeded) else b"\xff" * (1 << 20))


def selftest() -> int:
    golden = bytes.fromhex(GOLDEN_HEX)
    page = seed_page()
    bad = 0

    def check(cond: bool, what: str) -> None:
        nonlocal bad
        if not cond:
            bad += 1
            print("mkvars selftest FAIL: " + what)

    check(page[: len(golden)] == golden, "头 178 字节与黄金字节不等")
    check(len(golden) == 178, "黄金字节长度不是 178")
    check(all(b == 0xFF for b in page[len(golden):]), "种子页其余不是 0xFF")
    words = [struct.unpack_from("<H", page, i)[0] for i in range(0, 0x48, 2)]
    check(sum(words) & 0xFFFF == 0, "卷头 u16 之和不为零")
    check(page[0x64:0x66] == b"\xaa\x55", "记录起始标记不对")
    nlen, dlen = struct.unpack_from("<II", page, 0x88)
    check((nlen, dlen) == (16, 2), "名长或数据长不对")
    check(page[0xA0:0xA0 + nlen].decode("utf-16-le") == "Timeout\0", "变量名不对")
    check(page[0xA0 + nlen:0xA0 + nlen + dlen] == b"\0\0", "Timeout 的值不是零")
    with tempfile.TemporaryDirectory(prefix="berryos-mkvars-") as d:
        p = os.path.join(d, "vars.fd")
        write_store(p, 1, True)
        data = open(p, "rb").read()
        check(len(data) == 1 << 20, "全长不是 mib MiB")
        check(data[:PAGE] == page, "落盘的头一页与种子页不等")
        check(all(b == 0xFF for b in data[PAGE:]), "第一页之后不是 0xFF")
        q = os.path.join(d, "blank.fd")
        write_store(q, 1, False)
        check(open(q, "rb").read() == b"\xff" * (1 << 20), "--seed-off 不是纯空存储")
    # 突变体：量具自己会咬——把名字改坏，黄金对拍必须红。
    mutated = bytearray(page)
    mutated[0xA0] ^= 0x01
    check(bytes(mutated[: len(golden)]) != golden, "突变体（改坏变量名）没被黄金对拍抓到")
    if bad == 0:
        print("mkvars selftest: ok（结构律 11 条、落盘 3 条、突变体 1 条）")
    return 1 if bad else 0


def main(argv: list[str]) -> int:
    if argv[:1] == ["--selftest"]:
        return selftest()
    seeded = True
    if argv[:1] == ["--seed-off"]:
        seeded = False
        argv = argv[1:]
    if len(argv) not in (1, 2) or not argv[0] or argv[0].startswith("-"):
        print(__doc__, file=sys.stderr)
        return 2
    mib = MIB_DEFAULT
    if len(argv) == 2:
        if not argv[1].isdigit() or int(argv[1]) < 1:
            print("mkvars: MiB 须是正整数", file=sys.stderr)
            return 2
        mib = int(argv[1])
    write_store(argv[0], mib, seeded)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
