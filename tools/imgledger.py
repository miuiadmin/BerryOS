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

读盘只取 8.3 短名路径。旧盘走 MBR 表项 0 + FAT12/16，新盘核对主备 GPT
及其 CRC 后走 ESP + FAT32，几何取自卷首 BPB，按簇数定宽。覆盖面 = mkfat 产形（8.3 短名、无 LFN、卷标首项、单簇子目录）。
镜像不是这个形、路径取不到（含非 ASCII 的 --entry）、簇链越界或成环、文件
短于目录项尺寸、声明的分区或 FAT 卷超出镜像长度（截尾盘）、BPB 卷扇区数
与分区表项 0 不符——一律判不符（fail closed：读不出内容的镜像不得被当作
新鲜）。

用法：
  python3 tools/imgledger.py verify <镜像> <账本> [--entry /路径]...   # 退出 0 全符；1 不符；2 用法错
      x86_64 产品盘：--entry /EFI/BOOT/BOOTX64.EFI --entry /KERNEL.ELF --entry /ROOTFS.CPI
      （X86_BOOT_ENTRIES；GPT 主备/CRC/ESP/keymeta 由同一读取器校验，默认四件套是 ARM）
  --entry 缺省 = mkimage 四件套；--entry 须是 8.3 短名可表达的 ASCII 路径。
  python3 tools/imgledger.py --selftest                              # 账本文法严格解析自检（接 just test-host）
  python3 tools/imgledger.py entry-sha <账本> <条目>                # 源侧对拍用的单条目读取（整份严格解析后取条目）：
                                                                      #   0 打印 sha256；1 文法合法但无该条目；
                                                                      #   3 账本缺席/不可读/文法坏（不背书，不归缺件）；2 用法错

账本文法 = mkimage v1 逐字节冻结（tools/mkimage build_manifest，Rust/Python
同构）：头 `berryos-manifest v1 format_frozen=2026-11-10 entries=NN`、N 条
`item path=<24 左对齐> sha256=<64 小写 hex> size=<12 零垫> rollback_index=
<20 零垫，v1 恒 0> platform_revision=<10 零垫，≤u32>`、尾 `key_hash=none|<64hex>`；
ASCII、LF、末行有换行、无空行、N 与条目数相等、路径去右补空后非空且唯一。
额外合法条目（source-instance 两件、/KERNEL.SIG、/TRUSTPK）允许——条目白名单
是对账面的事，不是文法的事。对账前先整份解析：坏文法（含 entries 计数不符、
重复 path、非 64hex sha、CR、缺末换行）一律 fail closed，不再按行扫首个 sha256
（旧行为：重复 path 时首条胜出、计数与列宽无人核）。`manifest_sha256` 保留
行级读法，只服务 berry_assemble 的单条 packed 行摘要，不是对账入口。

镜像读不出对账的坏样本夹具在 gate20-run.py 与 image-fresh.sh 各自的自检里
（两件都接在 justfile 的 test-host 面或其配方上）——生产盘形（96MiB、total32
路径、多簇簇链）、FAT12 盘形、截尾、簇链成环与越界、total16 与 total32 互换、
分区类型错、卷签名缺各有坏样本。
"""
from __future__ import annotations

import hashlib
import re
import struct
import uuid
import zlib
import sys
from dataclasses import dataclass
from pathlib import Path

# mkimage 四件套的 FAT 路径（tools/mkimage 盘形；--source-instance 与验签两件
# 不在对账面——门只认引导链四件）。
BOOT_ENTRIES = (
    "/EFI/BOOT/BOOTAA64.EFI",
    "/HELLO.TXT",
    "/KERNEL.ELF",
    "/INITRD.BIN",
)
# x86_64 产品盘（GPT/FAT32 raw，UEFI SimpleFileSystem 读 ESP——berrydump x86_handoff
# 约定，tools/mkimage `--arch x86_64`）三条引导链条目。verify 须显式三条 --entry
# （或以此常量传 image_mismatches）；不与 ARM 四件套混用。
X86_BOOT_ENTRIES = ("/EFI/BOOT/BOOTX64.EFI", "/KERNEL.ELF", "/ROOTFS.CPI")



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


def _gpt_esp(data: bytes) -> tuple[int, int]:
    """Validate the two complete GPTs independently, then return ESP offset and length."""
    last = len(data) // 512 - 1
    if (len(data) % 512 or last < 68 or struct.unpack_from("<II", data, 454) != (1, last)
            or any(data[462:510])):
        raise LedgerError("GPT 保护 MBR 几何不符")

    def check(lba: int, alternate: int, array: int) -> tuple[bytes, bytes]:
        h = bytearray(data[lba * 512:(lba + 1) * 512])
        magic, rev, size, crc, reserved = struct.unpack_from("<8sIIII", h)
        h[16:20] = bytes(4)
        if ((magic, rev, size, reserved) != (b"EFI PART", 0x10000, 92, 0)
                or zlib.crc32(h[:92]) != crc):
            raise LedgerError(f"GPT 头签名或 CRC 错误：LBA {lba}")
        if struct.unpack_from("<QQQQ", h, 24) != (lba, alternate, 34, last - 33):
            raise LedgerError("GPT 互指或可用域错误")
        pos, n, width, expected = struct.unpack_from("<QIII", h, 72)
        if (pos, n, width) != (array, 128, 128):
            raise LedgerError("GPT 条目区几何不符")
        table = data[pos * 512:pos * 512 + n * width]
        if zlib.crc32(table) != expected:
            raise LedgerError(f"GPT 条目 CRC 错误：LBA {pos}")
        return bytes(h[56:72]), table

    disk, entries = check(1, last, 2)
    if check(last, 1, last - 32) != (disk, entries):
        raise LedgerError("GPT 主备表内容不一致")
    if (entries[:16] != uuid.UUID("c12a7328-f81f-11d2-ba4b-00a0c93ec93b").bytes_le
            or entries[128:144] != uuid.UUID("5718b5d4-933d-4a09-9442-f27499a2e8ee").bytes_le
            or any(entries[256:]) or len({bytes(16), disk, entries[16:32], entries[144:160]}) != 4):
        raise LedgerError("GPT 分区类型或 GUID 不符")
    start, end = struct.unpack_from("<QQ", entries, 32)
    meta, stop = struct.unpack_from("<QQ", entries, 160)
    if (start != 2048 or end < start or meta != end + 1 or meta % 2048
            or stop + 1 != meta + 32768 or last != stop + 2048):
        raise LedgerError("ESP / keymeta 范围或盘尾不符")
    return start * 512, end - start + 1


def fat_files(image: Path, want: tuple[str, ...]) -> dict[str, bytes]:
    """只读镜像里的 FAT 卷，取 `want` 各路径的文件字节；读不出抛 LedgerError。"""
    # Data-disk witnesses may use a sparse 2 GiB profile. Map only large
    # regular test images; keep the original snapshot semantics for releases.
    if image.is_file() and image.stat().st_size > 256 * 1024**2:
        import mmap
        with image.open('rb') as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
            return _disk_files(image, want, data)
    return _disk_files(image, want, image.read_bytes())


def _disk_files(image, want, data):
    if len(data) < 1024 or data[510:512] != b"\x55\xaa":
        raise LedgerError(f"镜像无 MBR 签章：{image}")
    ptype = data[450]
    gpt = ptype == 0xEE
    if not gpt and ptype not in (0x01, 0x04, 0x06, 0x0E):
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
    if gpt:
        vol, part_sectors = _gpt_esp(data)
    return _volume_files(image, data, want, vol, part_sectors, gpt)


def unpartitioned_files(image: Path, want: tuple[str, ...]) -> dict[str, bytes]:
    """Read the separate EFI diagnostics FAT volume; never fall back on bad GPT."""
    data = image.read_bytes()
    if len(data) % 512:
        raise LedgerError(f"incomplete diagnostic disk: {image}")
    return _volume_files(image, data, want, 0, len(data) // 512, False)


def _volume_files(image, data, want, vol, part_sectors, gpt):
    if len(data) < vol + 512 or data[vol + 510:vol + 512] != b"\x55\xaa":
        raise LedgerError(f"分区首扇区无 FAT 引导签章：{image}")

    def u16(off: int) -> int:
        return int.from_bytes(data[vol + off:vol + off + 2], "little")

    bps, spc = u16(11), data[vol + 13]
    resvd, nfats, rents = u16(14), data[vol + 16], u16(17)
    total = u16(19) or int.from_bytes(data[vol + 32:vol + 36], "little")
    fat_sectors = u16(22)
    if gpt:
        if (rents or u16(19) or fat_sectors or u16(42) or resvd != 32 or nfats != 2
                or (u16(48), u16(50)) != (1, 6) or spc & (spc - 1)
                or int.from_bytes(data[vol + 28:vol + 32], "little") != vol // 512):
            raise LedgerError("GPT ESP 不是预期的 FAT32 BPB")
        fat_sectors = int.from_bytes(data[vol + 36:vol + 40], "little")
        root_cluster = int.from_bytes(data[vol + 44:vol + 48], "little")
        info = data[vol + 512:vol + 1024]
        if (info[:4] != b"RRaA" or info[484:488] != b"rrAa" or info[508:] != b"\0\0\x55\xaa"
                or data[vol:vol + 1024] != data[vol + 3072:vol + 4096]):
            raise LedgerError("FAT32 启动记录或备份 FSInfo 损坏")
    if not (bps == 512 and spc and nfats and (gpt or rents) and total and fat_sectors):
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
    if gpt != (clusters >= 65525) or clusters > 0x0fffffee:
        raise LedgerError("分区类型与 FAT 簇数量不一致")
    fat16 = clusters >= 4085 and not gpt
    eoc = 0x0FFFFFF8 if gpt else (0xFFF8 if fat16 else 0xFF8)
    fat_off = vol + resvd * bps

    if gpt:
        length = fat_sectors * bps
        if (length < (clusters + 2) * 4 or not 2 <= root_cluster < clusters + 2
                or data[fat_off:fat_off + length] != data[fat_off + length:fat_off + 2 * length]):
            raise LedgerError("FAT32 根簇或双 FAT 不符")

    def next_cluster(n: int) -> int:
        if gpt:
            return struct.unpack_from("<I", data, fat_off + n * 4)[0] & 0x0FFFFFFF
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
        if gpt and (not seen or c < eoc):
            raise LedgerError("FAT32 簇链未以 EOC 结束")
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
    root = chain(root_cluster) if gpt else data[root_off:vol + data_start * bps]
    out: dict[str, bytes] = {}
    for path in want:
        names = [name83(c) for c in path.strip("/").split("/")]
        dir_bytes, ent = root, None
        for depth, name11 in enumerate(names):
            ent = lookup(dir_bytes, name11)
            is_dir = depth < len(names) - 1
            if ent is None or bool(ent[11] & 0x10) != is_dir:
                raise LedgerError(f"镜像内无{'目录' if is_dir else '文件'} {path}：{image}")
            first = int.from_bytes(ent[26:28], "little")
            if gpt:
                first |= int.from_bytes(ent[20:22], "little") << 16
            if is_dir:
                dir_bytes = chain(first)
        assert ent is not None
        size = int.from_bytes(ent[28:32], "little")
        blob = chain(first)
        if len(blob) < size:
            raise LedgerError(f"镜像内 {path} 短于目录项尺寸（{len(blob)} < {size}）：{image}")
        out[path] = blob[:size]
    return out


@dataclass(frozen=True)
class ManifestEntry:
    """The fields that bind one manifest row to its on-disk file."""

    sha256: str
    size: int
    platform_revision: int


def image_mismatches(image: Path, text: str, entries,
                     expected_level: int | None = None) -> list[str]:
    """镜像内容对账：镜像内各件的实际字节 sha256 对账本条目 → 不符清单
    （空 = 账本确实描述这份镜像）。读不出内容也算不符（fail closed）。"""
    entries = tuple(entries)
    try:
        ledger = parse_manifest_entries(text)
    except LedgerError as e:
        return [f"账本读不出：{e}"]
    try:
        files = fat_files(image, entries)
    except (LedgerError, OSError) as e:
        return [f"镜像内容读不出：{e}"]
    bad = []
    for entry in entries:
        want = ledger.get(entry)
        if want is None:
            bad.append(f"{entry}: manifest 无条目")
            continue
        blob = files[entry]
        have = hashlib.sha256(blob).hexdigest()
        reasons = []
        if want.size != len(blob):
            reasons.append(f"manifest size={want.size} != 镜像内 {len(blob)}")
        if want.sha256 != have:
            reasons.append(f"账本 {want.sha256[:12]}… != 镜像内 {have[:12]}…")
        if expected_level is not None and want.platform_revision != expected_level:
            reasons.append(f"manifest platform_revision={want.platform_revision} != 期望 level={expected_level}")
        if reasons:
            # Keep one diagnostic per requested file (the legacy gate20
            # contract), while retaining every field that drifted.
            bad.append(f"{entry}: " + "; ".join(reasons))
    return bad


MANIFEST_FROZEN = "2026-11-10"
_HEADER_RE = re.compile(r"berryos-manifest v1 format_frozen=" + MANIFEST_FROZEN + r" entries=([0-9]{2})")
_ITEM_RE = re.compile(r"item path=(.{24}) sha256=([0-9a-f]{64}) size=([0-9]{12}) "
                      r"rollback_index=([0-9]{20}) platform_revision=([0-9]{10})")
_TAIL_RE = re.compile(r"key_hash=(none|[0-9a-f]{64})")
PR_MAX = 2**32 - 1


def parse_manifest_entries(text: str) -> dict[str, ManifestEntry]:
    """mkimage v1 冻结文法严格解析 → 每条记录的摘要、尺寸和平台级别。

    任一结构性违例抛 LedgerError。尺寸与 platform_revision 不能在解析时
    丢失：身份门需要证明四个盘内文件仍由同一份清单、同一平台级别产出。

    文法（tools/mkimage build_manifest 逐字节冻结，Rust/Python 同构）：
      header  `berryos-manifest v1 format_frozen=2026-11-10 entries=NN`（NN 两位零垫）
      item×N  `item path=<24 左对齐右补空> sha256=<64 小写 hex> size=<12 零垫>
               rollback_index=<20 零垫，v1 恒 0> platform_revision=<10 零垫，≤u32>`
      tail    `key_hash=none|<64 小写 hex>`
    ASCII、LF 行尾、末行有换行、无空行；N 与条目数相等；路径去右补空后非空、
    不含空白且唯一。额外合法条目（source-instance、签名件）允许——条目白名单是
    对账面的事，不是文法的事。
    """
    try:
        text.encode("ascii")
    except UnicodeEncodeError as e:
        raise LedgerError(f"账本须 ASCII（{e}）") from None
    if "\r" in text:
        raise LedgerError("账本须 LF 行尾（含 CR）")
    if not text or not text.endswith("\n"):
        raise LedgerError("账本末行须有换行（或账本为空）")
    lines = text[:-1].split("\n")
    if any(line == "" for line in lines):
        raise LedgerError("账本含空行")
    head = _HEADER_RE.fullmatch(lines[0])
    if head is None:
        raise LedgerError(f"账本头不符 v1 冻结文法：{lines[0][:60]!r}")
    count = int(head.group(1))
    if len(lines) != count + 2:
        raise LedgerError(f"账本 entries={count:02d} 与条目数 {max(len(lines) - 2, 0)} 不符")
    ledger: dict[str, ManifestEntry] = {}
    for line in lines[1:1 + count]:
        item = _ITEM_RE.fullmatch(line)
        if item is None:
            raise LedgerError(f"条目行不符 v1 五键文法：{line[:60]!r}")
        path, sha, size, rollback, revision = item.groups()
        path = path.rstrip(" ")
        if not path or any(ch.isspace() for ch in path):
            raise LedgerError(f"条目 path 非法：{path!r}")
        if path in ledger:
            raise LedgerError(f"条目 path 重复：{path}")
        if rollback.strip("0"):
            raise LedgerError(f"条目 {path} rollback_index={rollback} 非 v1 恒 0")
        if int(revision) > PR_MAX:
            raise LedgerError(f"条目 {path} platform_revision={revision} 越 u32 域")
        ledger[path] = ManifestEntry(sha256=sha, size=int(size),
                                     platform_revision=int(revision))
    if _TAIL_RE.fullmatch(lines[-1]) is None:
        raise LedgerError(f"账本尾行不符 key_hash=none|<64hex>：{lines[-1][:60]!r}")
    return ledger


def parse_manifest(text: str) -> dict[str, str]:
    """兼容的摘要投影：严格解析后返回 ``{路径: sha256}``。"""
    return {path: row.sha256 for path, row in parse_manifest_entries(text).items()}


def selftest() -> int:
    """账本文法严格解析的变异矩阵：每条坏样本恰判一条文法错，合法变体全过。"""
    import hashlib
    from pathlib import Path as _P
    import tempfile

    def line(entry: str, sha: str, size: int = 6, rollback: int = 0, pr: int = 1) -> str:
        return (f"item path={entry:<24} sha256={sha} size={size:012} "
                f"rollback_index={rollback:020} platform_revision={pr:010}\n")

    sha_a, sha_b = "a" * 64, "0" * 64
    head = lambda n: f"berryos-manifest v1 format_frozen={MANIFEST_FROZEN} entries={n:02d}\n"  # noqa: E731
    good = head(2) + line("/KERNEL.ELF", sha_a) + line("/INITRD.BIN", sha_b) + "key_hash=none\n"
    legs = 0

    def ok(cond: bool, label: str) -> None:
        nonlocal legs
        legs += 1
        if not cond:
            print(f"imgledger: selftest FAIL: {label}")
            raise SystemExit(1)

    def rejected(text: str, needle: str, label: str) -> None:
        try:
            parse_manifest(text)
        except LedgerError as e:
            ok(needle in str(e), f"{label}（拒因 {e}）")
            return
        ok(False, f"{label}：坏账本未被拒")

    ok(parse_manifest(good) == {"/KERNEL.ELF": sha_a, "/INITRD.BIN": sha_b}, "正例：两条目 v1")
    details = parse_manifest_entries(good)
    ok(details["/KERNEL.ELF"] == ManifestEntry(sha_a, 6, 1)
       and details["/INITRD.BIN"].platform_revision == 1,
       "正例：保留每条目的 size/platform_revision")
    signed = good.replace("key_hash=none", "key_hash=" + "f" * 64)
    ok(parse_manifest(signed) == {"/KERNEL.ELF": sha_a, "/INITRD.BIN": sha_b}, "正例：签名 key_hash")
    extras = head(4) + "".join(line(e, sha_a) for e in
                               ("/EFI/BOOT/BOOTAA64.EFI", "/KERNEL.SIG", "/TRUSTPK", "/SOURCE/IDX.BIN")) + "key_hash=none\n"
    ok(len(parse_manifest(extras)) == 4, "正例：source-instance/签名额外条目允许")
    ok(parse_manifest(head(1) + line("/X.Y", sha_a, pr=PR_MAX) + "key_hash=none\n") == {"/X.Y": sha_a},
       "正例：platform_revision 取 u32 上界")
    rejected("", "末行", "空账本")
    rejected("berryos-manifest v2 format_frozen=2026-11-10 entries=02\n", "头", "版本号漂移")
    rejected(good.replace("format_frozen=2026-11-10", "format_frozen=2026-12-01"), "头", "冻结日期漂移")
    rejected(good.replace("entries=02", "entries=2 "), "头", "计数非两位零垫")
    rejected(good.replace("entries=02", "entries=03"), "不符", "entries 计数多于条目")
    rejected(good.replace("entries=02", "entries=01"), "不符", "entries 计数少于条目")
    rejected(head(2) + line("/KERNEL.ELF", sha_a) + line("/KERNEL.ELF", sha_b) + "key_hash=none\n",
             "重复", "重复 path")
    rejected(good.replace(sha_a, sha_a[:63]), "五键文法", "sha 63 位")
    rejected(good.replace(sha_a, sha_a.upper()), "五键文法", "sha 大写")
    rejected(good.replace(sha_a, "g" * 64), "五键文法", "sha 非 hex")
    rejected(good.replace(" size=000000000006", ""), "五键文法", "缺 size 列")
    rejected(good.replace(" size=000000000006 rollback_index=", " rollback_index=00000000000000000000 size="),
             "五键文法", "列序颠倒")
    rejected(good.replace("size=000000000006", "size=6"), "五键文法", "size 非 12 位零垫")
    rejected(good.replace("platform_revision=0000000001", "platform_revision=4294967296"), "u32",
             "platform_revision 越 u32")
    rejected(head(2) + line("/KERNEL.ELF", sha_a, rollback=1) + line("/INITRD.BIN", sha_b) + "key_hash=none\n",
             "恒 0", "rollback_index 非零")
    rejected(good.replace("path=/KERNEL.ELF" + " " * 13, "path=" + " " * 24), "path 非法", "path 全空格")
    rejected(good.replace("path=/KERNEL.ELF", "path=/KERNEL.E F"), "path 非法", "path 含空白")
    rejected(good.replace("\n", "\r\n"), "CR", "CRLF 行尾")
    rejected(good[:-1], "末行", "缺末换行")
    rejected(good.replace("\n", "\n\n"), "空行", "含空行")
    rejected(good.replace("key_hash=none", "key_hash=abc"), "尾行", "key_hash 非 64hex")
    rejected(good.replace("key_hash=none\n", "key_hash=none\nextra=1\n"), "不符", "尾行后多出未知行")
    rejected(head(2) + "item path=/KERNEL.ELF sha256=" + sha_a + "\n" + line("/INITRD.BIN", sha_b)
             + "key_hash=none\n", "五键文法", "条目列缺失")
    # 行级 API 仍只读单条 item（berry_assemble packed 行摘要消费面），不是对账入口。
    ok(manifest_sha256(line("/KERNEL.ELF", sha_a), "/KERNEL.ELF") == sha_a, "行级 manifest_sha256 兼容单条")
    # 对账入口先整份解析：坏文法 fail closed，且不触碰镜像。
    with tempfile.TemporaryDirectory() as td:
        absent = _P(td) / "absent.img"
        bad = image_mismatches(absent, good.replace("entries=02", "entries=03"), BOOT_ENTRIES)
        ok(len(bad) == 1 and bad[0].startswith("账本读不出"), "image_mismatches：坏文法先拒，不读盘")
        bad = image_mismatches(absent, good, BOOT_ENTRIES)
        ok(len(bad) == 1 and bad[0].startswith("镜像内容读不出"), "image_mismatches：文法好、盘缺仍按读盘拒")
        # The identity caller asks for the level explicitly.  Keep the old
        # hash-only projection, but make the content-side gate consume both
        # size and platform_revision from the same manifest row.
        original_fat_files = fat_files
        globals()["fat_files"] = lambda _image, wanted: {
            "/KERNEL.ELF": b"kernel",
            "/INITRD.BIN": b"initrd",
        }
        try:
            bad = image_mismatches(absent, good, ("/KERNEL.ELF", "/INITRD.BIN"),
                                   expected_level=1)
            ok(len(bad) == 2 and all("账本" in item for item in bad),
               "image_mismatches：size/level 在哈希对账前仍保留")
            wrong_size = good.replace("size=000000000006", "size=000000000007", 1)
            bad = image_mismatches(absent, wrong_size, ("/KERNEL.ELF",), expected_level=1)
            ok(any("manifest size=7" in item for item in bad),
               "image_mismatches：文件 size 漂移拒绝")
            wrong_level = good.replace("platform_revision=0000000001", "platform_revision=0000000002", 1)
            bad = image_mismatches(absent, wrong_level, ("/KERNEL.ELF",), expected_level=1)
            ok(any("platform_revision=2" in item for item in bad),
               "image_mismatches：platform_revision 漂移拒绝")
        finally:
            globals()["fat_files"] = original_fat_files
        # entry-sha 子命令（源侧对拍单条目读取）：退出码语义即消费方的分类依据。
        ledger = _P(td) / "ledger.txt"
        ledger.write_text(good)
        import io as _io
        import contextlib as _ctx
        def entry_sha(argv: list[str]) -> tuple[int, str]:
            out = _io.StringIO()
            with _ctx.redirect_stdout(out), _ctx.redirect_stderr(out):
                rc = main(argv)
            return rc, out.getvalue()
        rc, out = entry_sha(["entry-sha", str(ledger), "/KERNEL.ELF"])
        ok(rc == 0 and out.strip() == sha_a, "entry-sha：正例打印 sha256")
        rc, out = entry_sha(["entry-sha", str(ledger), "/NOPE.BIN"])
        ok(rc == 1 and "无条目" in out, "entry-sha：文法合法无条目回 1")
        ledger.write_text(good.replace("entries=02", "entries=03"))
        rc, out = entry_sha(["entry-sha", str(ledger), "/KERNEL.ELF"])
        ok(rc == 3 and "账本读不出" in out, "entry-sha：文法坏回 3（不归缺件）")
        rc, out = entry_sha(["entry-sha", str(_P(td) / "absent.txt"), "/KERNEL.ELF"])
        ok(rc == 3 and "缺席" in out, "entry-sha：账本缺席回 3")
        rc, _ = entry_sha(["entry-sha", str(ledger)])
        ok(rc == 2, "entry-sha：用法错回 2")
    ok(X86_BOOT_ENTRIES == ("/EFI/BOOT/BOOTX64.EFI", "/KERNEL.ELF", "/ROOTFS.CPI")
       and not set(X86_BOOT_ENTRIES) & {"EFI/BOOT/BOOTAA64.EFI", "HELLO.TXT", "INITRD.BIN"}
       and "/KERNEL.ELF" in X86_BOOT_ENTRIES, "x86 三件条目集形（与 ARM 四件套不混）")
    print(f"imgledger: selftest ok（{legs} 腿：文法正例/签名/额外条目 + 坏样本逐拒 + 对账入口接线 + entry-sha 退出码 + x86 三件条目集）")
    return 0


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    entries: list[str] = []
    positional: list[str] = []
    it = iter(args)
    if args == ["--selftest"]:
        return selftest()
    if args and args[0] == "entry-sha":
        if len(args) != 3:
            print(__doc__, file=sys.stderr)
            return 2
        ledger, entry = Path(args[1]), args[2]
        try:
            text = ledger.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as e:
            print(f"imgledger: 账本缺席或不可读（{ledger}）：{e}", file=sys.stderr)
            return 3
        try:
            manifest = parse_manifest(text)
        except LedgerError as e:
            print(f"imgledger: 账本读不出：{e}", file=sys.stderr)
            return 3
        sha = manifest.get(entry)
        if sha is None:
            print(f"imgledger: 账本无条目 {entry}", file=sys.stderr)
            return 1
        print(sha)
        return 0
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
