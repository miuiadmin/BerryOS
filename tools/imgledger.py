#!/usr/bin/env python3
"""imgledger —— 镜像账本对账面（mkimage v1 manifest，2026-11-25）。

mkimage 造盘时在镜像同目录落一份账本（`manifest.txt` 或 `--manifest-name`
所指的私有名）：盘内四件各一条 `path / sha256 / size`。账本只说「造盘那
一刻盘里装了什么」，不带镜像自身的哈希，也不带镜像名——「这份账本是否
确实描述这份镜像」要靠读盘对账。本件是这一判定的单源，两处消费：

  - tools/gate20-run.py（`--image` 与私有件复用前的背书，见其 `ledger_backs`）；
  - tools/image-fresh.sh（`just smoke` 族与 gui8 三条配方的新鲜度门）。

判定的两面缺一不可：
  - 账本对现场源文件——账本新鲜（源文件变了而账本没跟上 = 镜像陈旧）；
  - 镜像内容对账本（本件）——账本确属这份镜像。缺这一面时，同目录别的
    烤盘（不带 `--manifest-name` 的 mkimage）重写了账本、或烤制被杀在
    「账本已写、镜像未落」之间，陈旧镜像都会连过前一面。

读盘只读 FAT12/16 卷、只取 8.3 短名路径：卷定位 = MBR 分区表项 0 的起始
LBA（mkimage 盘形：LBA0 MBR + FAT16 主分区），几何取自卷首 BPB，FAT12/16
由簇数定。覆盖面 = mkfat 产形（8.3 短名、无 LFN、卷标首项、单簇子目录）。
镜像不是这个形、路径取不到（含非 ASCII 的 --entry）、簇链越界或成环、文件
短于目录项尺寸、声明的分区或 FAT 卷超出镜像长度（截尾盘）、BPB 卷扇区数
与分区表项 0 不符——一律判不符（fail closed：读不出内容的镜像不得被当作
新鲜）。

用法：
  python3 tools/imgledger.py verify <镜像> <账本> [--entry /路径]...   # 退出 0 全符；1 不符；2 用法错
  --entry 缺省 = mkimage 四件套；--entry 须是 8.3 短名可表达的 ASCII 路径。
  本件是库模块、不带独立自检入口：对账逻辑的坏样本夹具在 gate20-run.py 与
  image-fresh.sh 各自的自检里（两件都接在 justfile 的 test-host 面或其配方
  上）——生产盘形（96MiB、total32 路径、多簇簇链）、FAT12 盘形、截尾、簇链
  成环与越界、total16 与 total32 互换、分区类型错、卷签名缺各有坏样本。
"""
from __future__ import annotations

import hashlib
import re
import sys
from pathlib import Path

# mkimage 四件套的 FAT 路径（tools/mkimage 盘形；--source-instance 与验签两件
# 不在对账面——门只认引导链四件）。
BOOT_ENTRIES = (
    "/EFI/BOOT/BOOTAA64.EFI",
    "/HELLO.TXT",
    "/KERNEL.ELF",
    "/INITRD.BIN",
)


class LedgerError(Exception):
    """镜像读不出（不是 mkimage 盘形、路径取不到、簇链坏）——调用方按不背书处置。"""


def manifest_sha256(text: str, entry: str) -> str | None:
    """纯函数：manifest 文本里某条目的 sha256（缺条目 None）。

    条目线形 `item path=<24 列左对齐> sha256=<64hex> size=… …`（tools/mkimage
    的 build_manifest 冻结格式），按空白切分取词。
    """
    want = "path=" + entry
    for line in text.splitlines():
        parts = line.split()
        if len(parts) >= 3 and parts[0] == "item" and parts[1] == want:
            for tok in parts[2:]:
                if tok.startswith("sha256="):
                    return tok[len("sha256="):]
    return None


def name83(component: str) -> bytes:
    """8.3 路径段 → 11 字节填空名（mkfat `name_to_11` 同形：主名左填 8、
    扩展名左填 3）。非 ASCII 段抛 LedgerError——8.3 短名只由 ASCII 大写
    半角构成，命令行侧据此回用法错。"""
    base, _, ext = component.upper().partition(".")
    try:
        return f"{base:<8.8}".encode("ascii") + f"{ext:<3.3}".encode("ascii")
    except UnicodeEncodeError as e:
        raise LedgerError(f"路径段不是 8.3 短名可表达的 ASCII：{component!r}") from e


def _within(image: Path, what: str, end: int, size: int) -> None:
    """镜像里一段区域须整段落在文件内，否则抛 LedgerError（fail closed）。"""
    if end > size:
        raise LedgerError(f"{what}超出镜像长度（止于 {end} > {size}）：{image}")


def fat_files(image: Path, want: tuple[str, ...]) -> dict[str, bytes]:
    """只读镜像里的 FAT 卷，取 `want` 各路径的文件字节；读不出抛 LedgerError。"""
    data = image.read_bytes()
    if len(data) < 1024 or data[510:512] != b"\x55\xaa":
        raise LedgerError(f"镜像无 MBR 签章：{image}")
    ptype = data[450]
    if ptype not in (0x01, 0x04, 0x06, 0x0E):
        raise LedgerError(f"MBR 分区表项 0 类型 0x{ptype:02X} 不是 FAT12/16：{image}")
    # 分区表里声明了的分区（类型非零）都须整段落在文件内，分区表项 0 的扇区数
    # 同时是 FAT 卷的扇区数——镜像在分区数据之后被截短（短写、盘满）时，四件
    # 的目录项与簇链仍读得出，不核长度即把残盘当完整盘背书。
    for i in range(4):
        ent = data[446 + 16 * i:462 + 16 * i]
        first_lba = int.from_bytes(ent[8:12], "little")
        if ent[4]:
            _within(image, f"MBR 分区表项 {i}（类型 0x{ent[4]:02X}）",
                    (first_lba + int.from_bytes(ent[12:16], "little")) * 512, len(data))
    vol = int.from_bytes(data[454:458], "little") * 512
    part_sectors = int.from_bytes(data[458:462], "little")
    if len(data) < vol + 512 or data[vol + 510:vol + 512] != b"\x55\xaa":
        raise LedgerError(f"分区首扇区无 FAT 引导签章：{image}")

    def u16(off: int) -> int:
        return int.from_bytes(data[vol + off:vol + off + 2], "little")

    bps, spc = u16(11), data[vol + 13]
    resvd, nfats, rents = u16(14), data[vol + 16], u16(17)
    total = u16(19) or int.from_bytes(data[vol + 32:vol + 36], "little")
    fat_sectors = u16(22)
    if not (bps == 512 and spc and nfats and rents and total and fat_sectors):
        raise LedgerError(f"FAT 卷几何不健全（bps={bps} spc={spc} nfats={nfats} "
                          f"root={rents} total={total} fat={fat_sectors}）：{image}")
    _within(image, "FAT 卷", vol + total * bps, len(data))
    if total != part_sectors:
        raise LedgerError(f"BPB 卷扇区数 {total} 与 MBR 分区表项 0 的 {part_sectors} 不符：{image}")
    root_sectors = (rents * 32 + bps - 1) // bps
    data_start = resvd + nfats * fat_sectors + root_sectors
    clusters = (total - data_start) // spc
    if clusters < 1 or resvd * bps + nfats * fat_sectors * bps > len(data) - vol:
        raise LedgerError(f"FAT 卷数据区越界：{image}")
    fat16 = clusters >= 4085
    eoc = 0xFFF8 if fat16 else 0xFF8
    fat_off = vol + resvd * bps

    def next_cluster(n: int) -> int:
        if fat16:
            off = fat_off + 2 * n
        else:
            off = fat_off + n + n // 2
        raw = data[off:off + 2]
        if len(raw) < 2:
            raise LedgerError(f"FAT 表项 {n} 落在镜像之外：{image}")
        if fat16:
            return int.from_bytes(raw, "little")
        v = raw[0] | (raw[1] << 8)
        return (v >> 4) if n & 1 else (v & 0xFFF)

    def chain(first: int) -> bytes:
        out, c, seen = bytearray(), first, set()
        while 2 <= c < eoc:
            if c in seen or c >= clusters + 2:
                raise LedgerError(f"簇链越界或成环（簇 {c}，卷簇数 {clusters}）：{image}")
            seen.add(c)
            off = vol + (data_start + (c - 2) * spc) * bps
            # 整簇落在文件之外时切片为空——核对的是切片长度等于簇长，不是累计
            # 长度的整除关系（空切片对整除守卫是空转）。
            chunk = data[off:off + spc * bps]
            if len(chunk) != spc * bps:
                raise LedgerError(f"簇数据被截断（簇 {c}）：{image}")
            out += chunk
            c = next_cluster(c)
        return bytes(out)

    def lookup(dir_bytes: bytes, name11: bytes) -> bytes | None:
        for i in range(0, len(dir_bytes) - 31, 32):
            e = dir_bytes[i:i + 32]
            if e[0] == 0x00:
                break
            if e[0] != 0xE5 and e[11] != 0x0F and e[0:11] == name11:
                return e
        return None

    root_off = vol + (resvd + nfats * fat_sectors) * bps
    out: dict[str, bytes] = {}
    for path in want:
        names = [name83(c) for c in path.strip("/").split("/")]
        dir_bytes, ent = data[root_off:vol + data_start * bps], None
        for depth, name11 in enumerate(names):
            ent = lookup(dir_bytes, name11)
            is_dir = depth < len(names) - 1
            if ent is None or bool(ent[11] & 0x10) != is_dir:
                raise LedgerError(f"镜像内无{'目录' if is_dir else '文件'} {path}：{image}")
            first = int.from_bytes(ent[26:28], "little")
            if is_dir:
                dir_bytes = chain(first)
        assert ent is not None
        size = int.from_bytes(ent[28:32], "little")
        blob = chain(first)
        if len(blob) < size:
            raise LedgerError(f"镜像内 {path} 短于目录项尺寸（{len(blob)} < {size}）：{image}")
        out[path] = blob[:size]
    return out


def image_mismatches(image: Path, text: str, entries) -> list[str]:
    """镜像内容对账：镜像内各件的实际字节 sha256 对账本条目 → 不符清单
    （空 = 账本确实描述这份镜像）。读不出内容也算不符（fail closed）。"""
    entries = tuple(entries)
    try:
        files = fat_files(image, entries)
    except (LedgerError, OSError) as e:
        return [f"镜像内容读不出：{e}"]
    bad = []
    for entry in entries:
        want = manifest_sha256(text, entry)
        have = hashlib.sha256(files[entry]).hexdigest()
        if want is None:
            bad.append(f"{entry}: manifest 无条目")
        elif want != have:
            bad.append(f"{entry}: 账本 {want[:12]}… != 镜像内 {have[:12]}…")
    return bad


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    entries: list[str] = []
    positional: list[str] = []
    it = iter(args)
    for a in it:
        if a == "--entry":
            try:
                entries.append(next(it))
            except StopIteration:
                print("imgledger: --entry 须带路径", file=sys.stderr)
                return 2
        elif a in ("verify", "--verify"):
            continue
        elif a.startswith("-"):
            print(__doc__, file=sys.stderr)
            return 2
        else:
            positional.append(a)
    if len(positional) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    image, ledger = Path(positional[0]), Path(positional[1])
    try:
        text = ledger.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as e:
        print(f"imgledger: 账本缺席或不可读（{ledger}）：{e}", file=sys.stderr)
        return 1
    for entry in entries or BOOT_ENTRIES:
        try:
            for component in entry.strip("/").split("/"):
                name83(component)
        except LedgerError as e:
            print(f"imgledger: --entry 须是 8.3 短名 ASCII 路径：{e}", file=sys.stderr)
            return 2
    bad = image_mismatches(image, text, entries or BOOT_ENTRIES)
    for b in bad:
        print(f"imgledger: {b}", file=sys.stderr)
    if bad:
        print(f"imgledger: 账本不是这份镜像的账本（{ledger.name} / {image.name}）",
              file=sys.stderr)
        return 1
    print(f"imgledger: ok（{image.name} 内 {len(entries or BOOT_ENTRIES)} 件与 {ledger.name} 一致）")
    return 0


if __name__ == "__main__":
    sys.exit(main())
