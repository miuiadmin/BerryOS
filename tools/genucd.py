#!/usr/bin/env python3
"""烘 Unicode 字符数据库的属性表——user/berry-ucd/tables/*.bin 与 user/berry-ucd/src/tables.rs。

数据源是入库的原包 user/berry-ucd/UCD-18.0.0.zip（unicode.org 发布，不改一字；字节数与 sha256 钉在本文件，
许可文本在同目录 LICENSE-UNICODE.txt）。宿主端跑，只用 Python 标准库；生成物随源入册，编进镜像的只有生成物。

用法：
    python3 tools/genucd.py            # 生成：读原包，写生成物
    python3 tools/genucd.py --check    # 漂移守卫：在内存里重烘，与在册生成物逐字节比，绝不写盘
    python3 tools/genucd.py --selftest # 门禁自检（挂 just test-host）：不读原包——编码器对解码器、守卫的突变红分支；
                                       # 解析原包的那一段不归它守，归 --check（漂移）与 berry-ucd 的逐码点对拍

## 表的格式

每张表一个文件，小端。16 字节的头：

    偏移  长度  含义
    0     4    魔数 "BUCD"
    4     2    格式版本，等于 1
    6     1    种类：1 两级表；2 区间集；3 记录数组；4 码点池
    7     1    两级表：每个值占的位数；记录数组：一条记录的字节数；其余 0
    8     1    两级表：块长以 2 为底的对数（5 到 8）；记录数组：键的字节数（4 或 8）；其余 0
    9     1    两级表：缺省值的序号；其余 0
    10    2    两级表：值的个数（含缺省值）；其余 0
    12    4    两级表：叶子块的个数（0 号块全是缺省值）；区间集：区间条数；记录数组：记录条数；码点池：码点个数

载荷：

- 两级表（逐码点的枚举值）：先是 17 项 u16 的平面索引，项值是该平面在块索引里的起始下标，0xFFFF 表示整面都是
  缺省值；再是块索引（u16，按平面依次排）；再是叶子——定宽的值序号连成位流，下标 p 的值占第 p*位数起的那几位，
  位流按字节的低位在前。查一个码点：平面 → 平面索引 → 块索引 → 叶子。块长在 32、64、128、256 里取体积最小的一种。
- 区间集（稀疏的位属性）：(起 u32, 止 u32) 闭区间，升序、不相交；二分查。
- 记录数组（小表）：按键排序的定长记录，键是记录开头的 4 个或 8 个字节（小端整数，一个或两个码点），升序不重复；二分查。
- 码点池：u32 码点数组，给记录里的「偏移加长度」用。

上面写的不变量——长度与头相符、平面索引指得到块索引、块索引指得到叶子块、区间与记录的键严格升序、池里只有
标量值——读表器（user/berry-ucd/src/table.rs）在常量期逐张校验，表坏了编译不过。

## 表的清单

- 两级表十一张：双向类别、一般类别、规范组合序号、断行类别、东西亚宽度、文字、字素簇类别、词类别、连接类型、连接组、连写断开类别。
- 区间集五张：镜像标志、扩展象形标志、表情默认呈现样式、默认可忽略码点、全组合排除。
- 记录数组五张加一个码点池：简单大小写映射、规范分解（记录加码点池）、双向括号、镜像配对、规范合成对。
- 另出两个常量：一个码点的规范分解最长摊成几个码点（给调用方备缓冲）、数据源的 Unicode 版本。
"""
from __future__ import annotations

import hashlib
import io
import re
import sys
import zipfile
from dataclasses import dataclass
from pathlib import Path
from struct import iter_unpack, pack, unpack_from

HERE = Path(__file__).resolve().parent
CRATE = HERE.parent / "user" / "berry-ucd"
UNICODE_VERSION = "18.0.0"
ZIP_NAME = f"UCD-{UNICODE_VERSION}.zip"
ZIP_PATH = CRATE / ZIP_NAME
ZIP_BYTES = 5_657_953
ZIP_SHA256 = "7b3e555514060b92290d154f53655c5eb0fa62b16eb04c03434ff72d1a66a0d8"
TABLES_DIR = CRATE / "tables"
TABLES_RS = CRATE / "src" / "tables.rs"

MAX_CP = 0x110000
MAGIC = b"BUCD"
FORMAT_VERSION = 1
HEADER_LEN = 16
NO_PLANE = 0xFFFF
KIND_TWO_LEVEL, KIND_RANGES, KIND_RECORDS, KIND_POOL = 1, 2, 3, 4

FNV_OFFSET = 0xCBF29CE484222325
FNV_PRIME = 0x100000001B3

# 双向类别的序号次序——与 user/berry-bidi/src/class.rs 里 BidiClass 的声明次序一致（Rust 测试对拍）。
BIDI_CLASS_ORDER = [
    "L", "R", "EN", "ES", "ET", "AN", "CS", "B", "S", "WS", "ON", "BN", "NSM", "AL",
    "LRO", "RLO", "PDF", "LRE", "RLE", "LRI", "RLI", "FSI", "PDI",
]

RUST_KEYWORDS = {
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate", "do", "dyn", "else",
    "enum", "extern", "false", "final", "fn", "for", "if", "impl", "in", "let", "loop", "macro", "match", "mod",
    "move", "mut", "override", "priv", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
    "trait", "true", "type", "unsafe", "use", "virtual", "where", "while", "yield", "try",
}


# ---------------------------------------------------------------- 读源

def semicolon_lines(text: str) -> list[list[str]]:
    """去注释、去空行，按分号切字段并去空白。"""
    out = []
    for line in text.splitlines():
        body = line.split("#", 1)[0].strip()
        if body:
            out.append([f.strip() for f in body.split(";")])
    return out


def cp_range(s: str) -> tuple[int, int]:
    if ".." in s:
        a, b = s.split("..")
    else:
        a = b = s
    return int(a, 16), int(b, 16)


def cp_set(text: str, prop: str) -> set[int]:
    """「起(..止); 属性名」文件里某属性的码点全集。"""
    out = set()
    for f in semicolon_lines(text):
        if f[1] == prop:
            lo, hi = cp_range(f[0])
            out.update(range(lo, hi + 1))
    return out


def missing_ranges(text: str) -> list[tuple[int, int, str]]:
    """文件里的 `# @missing: 起(..止); 值` 行，按出现次序。第一条是全局缺省值。"""
    out = []
    for line in text.splitlines():
        if line.startswith("# @missing:"):
            rng, value = line.split(":", 1)[1].split(";", 1)
            lo, hi = cp_range(rng.strip())
            out.append((lo, hi, value.strip()))
    return out


def value_aliases(alias_text: str, prop: str) -> list[tuple[str, str]]:
    """PropertyValueAliases.txt 里某属性的 (短名, 长名)，按文件次序；带行尾注释的行不算取值。"""
    out = []
    for raw in alias_text.splitlines():
        body, sep, _ = raw.partition("#")
        f = [x.strip() for x in body.split(";")]
        if len(f) < 3 or f[0] != prop or sep:
            continue  # 「gc ; C ; Other # Cc | Cf | …」是类别的分组，不是类别的取值
        out.append((f[1], f[2]))
    return out


def load_zip() -> dict[str, str]:
    data = ZIP_PATH.read_bytes()
    if len(data) != ZIP_BYTES or hashlib.sha256(data).hexdigest() != ZIP_SHA256:
        raise SystemExit(f"genucd: UCD 原包与钉住的不符（字节数或 sha256）：{ZIP_PATH}")
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        return {name: z.read(name).decode("utf-8") for name in z.namelist() if not name.endswith("/")}


# ---------------------------------------------------------------- 编码与解码

def pack_bits(values: list[int], bits: int) -> bytes:
    """把值连成位流：下标 p 的值占第 p*bits 起的那几位，字节的低位在前；尾部凑整到字节。"""
    out = bytearray((len(values) * bits + 7) // 8)
    mask = (1 << bits) - 1
    acc = held = pos = 0
    for v in values:
        acc |= (v & mask) << held
        held += bits
        while held >= 8:
            out[pos] = acc & 0xFF
            acc >>= 8
            held -= 8
            pos += 1
    if held:
        out[pos] = acc & 0xFF
    assert pos + (1 if held else 0) == len(out)
    return bytes(out)


def unpack_bits(buf: bytes, bits: int, count: int) -> list[int]:
    mask = (1 << bits) - 1
    out = []
    for p in range(count):
        at = (p * bits) >> 3
        out.append((int.from_bytes(buf[at:at + 5], "little") >> ((p * bits) & 7)) & mask)
    return out


def header(kind: int, a: int, b: int, default: int, nvalues: int, count: int) -> bytes:
    return MAGIC + pack("<HBBBBHI", FORMAT_VERSION, kind, a, b, default, nvalues, count)


def parse_header(blob: bytes) -> tuple[int, int, int, int, int, int]:
    if len(blob) < HEADER_LEN or blob[:4] != MAGIC:
        raise AssertionError("表头缺失或魔数不对")
    version, kind, a, b, default, nvalues, count = unpack_from("<HBBBBHI", blob, 4)
    if version != FORMAT_VERSION:
        raise AssertionError("表的格式版本不认识")
    return kind, a, b, default, nvalues, count


def encode_two_level(values: list[int], nvalues: int, default: int, shift: int | None = None) -> bytes:
    """两级表。values 的长度须是 0x110000；块长默认取体积最小的一种，也可指定（自检用）。"""
    if len(values) != MAX_CP or not 0 <= default < nvalues or not all(0 <= v < nvalues for v in values):
        raise AssertionError("两级表的取值越界")
    bits = max(1, (nvalues - 1).bit_length())
    default_plane = [default] * 0x10000
    best = None
    for shift in ((5, 6, 7, 8) if shift is None else (shift,)):
        block = 1 << shift
        per_plane = 0x10000 >> shift
        top = [NO_PLANE] * 17
        mid: list[int] = []
        blocks: list[tuple[int, ...]] = [tuple([default] * block)]
        index = {blocks[0]: 0}
        for plane in range(17):
            base = plane << 16
            if values[base:base + 0x10000] == default_plane:
                continue
            entries = []
            has_data = False
            for b in range(per_plane):
                blk = tuple(values[base + (b << shift): base + ((b + 1) << shift)])
                k = index.get(blk)
                if k is None:
                    k = len(blocks)
                    index[blk] = k
                    blocks.append(blk)
                if k:
                    has_data = True
                entries.append(k)
            if has_data:
                top[plane] = len(mid)
                mid.extend(entries)
        if len(blocks) >= NO_PLANE or len(mid) >= NO_PLANE:
            raise AssertionError("两级表的块数超出 u16 下标")
        blob = header(KIND_TWO_LEVEL, bits, shift, default, nvalues, len(blocks))
        blob += pack("<17H", *top) + pack(f"<{len(mid)}H", *mid)
        blob += pack_bits([v for blk in blocks for v in blk], bits)
        if best is None or len(blob) < len(best):
            best = blob
    return best


def decode_two_level(blob: bytes) -> list[int]:
    """两级表的解码器（自检与漂移守卫用；与编码器各写各的）。"""
    kind, bits, shift, default, nvalues, count = parse_header(blob)
    if kind != KIND_TWO_LEVEL or not 1 <= bits <= 24 or not 5 <= shift <= 8 or default >= nvalues:
        raise AssertionError("两级表的头不对")
    top = unpack_from("<17H", blob, HEADER_LEN)
    per_plane = 0x10000 >> shift
    mid_count = sum(per_plane for t in top if t != NO_PLANE)
    mid_at = HEADER_LEN + 34
    mid = unpack_from(f"<{mid_count}H", blob, mid_at)
    leaf_at = mid_at + 2 * mid_count
    leaf = unpack_bits(blob[leaf_at:], bits, count << shift)
    if len(blob) != leaf_at + len(pack_bits(leaf, bits)):
        raise AssertionError("表的长度与头不符")
    out = [default] * MAX_CP
    for plane, t in enumerate(top):
        if t != NO_PLANE:
            for i in range(0x10000):
                b = mid[t + (i >> shift)]
                if b:
                    out[(plane << 16) | i] = leaf[(b << shift) | (i & ((1 << shift) - 1))]
    return out


def encode_ranges(cps: set[int]) -> bytes:
    """区间集：码点升序，相邻的并成闭区间。"""
    ranges: list[list[int]] = []
    for cp in sorted(cps):
        if ranges and ranges[-1][1] + 1 == cp:
            ranges[-1][1] = cp
        else:
            ranges.append([cp, cp])
    return header(KIND_RANGES, 0, 0, 0, 0, len(ranges)) + b"".join(pack("<II", lo, hi) for lo, hi in ranges)


def decode_ranges(blob: bytes) -> set[int]:
    kind, _, _, _, _, count = parse_header(blob)
    if kind != KIND_RANGES or len(blob) != HEADER_LEN + 8 * count:
        raise AssertionError("区间集的头不对")
    return {cp for lo, hi in iter_unpack("<II", blob[HEADER_LEN:]) for cp in range(lo, hi + 1)}


def encode_records(records: list[bytes], key_len: int = 4) -> bytes:
    """记录数组：键是记录开头的 key_len 个字节（小端整数），升序、不重复。"""
    rec_len = len(records[0]) if records else 0
    if key_len not in (4, 8) or rec_len < key_len or any(len(r) != rec_len for r in records):
        raise AssertionError("记录数组不能是空的，键须是 4 或 8 个字节，记录须等长且不短于键")
    keys = [int.from_bytes(r[:key_len], "little") for r in records]
    if keys != sorted(set(keys)):
        raise AssertionError("记录数组的键须升序且不重复")
    return header(KIND_RECORDS, rec_len, key_len, 0, 0, len(records)) + b"".join(records)


def decode_records(blob: bytes) -> list[bytes]:
    kind, rec_len, key_len, _, _, count = parse_header(blob)
    if kind != KIND_RECORDS or key_len not in (4, 8) or rec_len < key_len or len(blob) != HEADER_LEN + rec_len * count:
        raise AssertionError("记录数组的头不对")
    return [blob[HEADER_LEN + k * rec_len: HEADER_LEN + (k + 1) * rec_len] for k in range(count)]


def encode_pool(cps: list[int]) -> bytes:
    return header(KIND_POOL, 0, 0, 0, 0, len(cps)) + b"".join(pack("<I", cp) for cp in cps)


def decode_pool(blob: bytes) -> list[int]:
    kind, _, _, _, _, count = parse_header(blob)
    if kind != KIND_POOL or len(blob) != HEADER_LEN + 4 * count:
        raise AssertionError("码点池的头不对")
    return [cp for (cp,) in iter_unpack("<I", blob[HEADER_LEN:])]


def fnv1a64(data: bytes) -> int:
    h = FNV_OFFSET
    for b in data:
        h = ((h ^ b) * FNV_PRIME) & 0xFFFF_FFFF_FFFF_FFFF
    return h


# ---------------------------------------------------------------- 取值


@dataclass
class Enum:
    """一个枚举属性的取值表：序号 0 恒为缺省值。"""

    rust: str  # 生成的 Rust 枚举名
    doc: str
    names: list[tuple[str, str]]  # (短名, 长名)，下标＝序号


@dataclass
class Entry:
    """生成物里的一张表。"""

    key: str  # 表名，也是 .bin 的文件名
    doc: str
    blob: bytes
    enum: Enum | None = None  # 取值表；rust 为空串时只出名字常量、不出枚举


def gather(text: str, aliases: list[tuple[str, str]], fallback_default: str) -> tuple[list[str], set[str], str]:
    """「起(..止); 值」形的文件 → 每个码点的短名、用到的取值、缺省值。@missing 行给缺省值（短名或长名都认）。"""
    canon = {name: short for short, long in aliases for name in (short, long)}
    missing = missing_ranges(text)
    default = canon[missing[0][2]] if missing else fallback_default
    arr = [default] * MAX_CP
    used = {default}
    for lo, hi, v in missing:
        arr[lo:hi + 1] = [canon[v]] * (hi - lo + 1)
        used.add(canon[v])
    for f in semicolon_lines(text):
        lo, hi = cp_range(f[0])
        arr[lo:hi + 1] = [canon[f[1]]] * (hi - lo + 1)
        used.add(canon[f[1]])
    return arr, used, default


def ordered_names(default: str, used: set[str], aliases: list[tuple[str, str]]) -> list[tuple[str, str]]:
    """缺省值打头，其余按 PropertyValueAliases.txt 的次序。"""
    known = {short for short, _ in aliases}
    if not used <= known:
        raise SystemExit(f"genucd: 取值不在 PropertyValueAliases.txt 里：{sorted(used - known)}")
    out = [(short, long) for short, long in aliases if short == default]
    out += [(short, long) for short, long in aliases if short in used and short != default]
    return out


def unicode_data(text: str) -> tuple[list[bytes], list[tuple[int, list[int]]], set[int]]:
    """UnicodeData.txt → 简单大小写映射的记录、规范分解、镜像标志的码点集。"""
    case, decomp, mirrored = [], [], set()
    for f in semicolon_lines(text):
        cp = int(f[0], 16)
        if f[9] == "Y":
            mirrored.add(cp)
        if f[12] or f[13] or f[14]:
            mapped = [int(x, 16) if x else cp for x in f[12:15]]
            case.append(pack("<IIII", cp, *mapped))
        if f[5] and not f[5].startswith("<"):
            seq = [int(x, 16) for x in f[5].split()]
            if not 1 <= len(seq) <= 255:
                raise SystemExit(f"genucd: 规范分解的长度出了 u8：{f[0]}")
            decomp.append((cp, seq))
    return case, decomp, mirrored


def build() -> tuple[list[Entry], int]:
    """读原包，烘出全部表，外加规范分解的最大展开长度。每张表烘完都过一遍解码器，解码结果与源逐项相等才算数。"""
    src = load_zip()
    aliases_text = src["PropertyValueAliases.txt"]
    entries: list[Entry] = []

    def two_level(key: str, doc: str, text: str, prop: str, fallback: str, rust: str = "", fixed_order: list[str] | None = None) -> None:
        aliases = value_aliases(aliases_text, prop)
        arr, used, default = gather(text, aliases, fallback)
        if fixed_order is not None:
            if set(fixed_order) != used:
                raise SystemExit(f"genucd: {key} 的取值与钉住的次序表不符：{sorted(used ^ set(fixed_order))}")
            long_of = dict(aliases)
            names = [(s, long_of[s]) for s in fixed_order]
        else:
            names = ordered_names(default, used, aliases)
        idx = {short: k for k, (short, _) in enumerate(names)}
        values = [idx[v] for v in arr]
        blob = encode_two_level(values, len(names), 0)
        if decode_two_level(blob) != values:
            raise SystemExit(f"genucd: {key} 的解码结果与源不符")
        entries.append(Entry(key, doc, blob, Enum(rust, doc, names)))

    def ranges(key: str, doc: str, cps: set[int]) -> None:
        blob = encode_ranges(cps)
        if decode_ranges(blob) != cps:
            raise SystemExit(f"genucd: {key} 的解码结果与源不符")
        entries.append(Entry(key, doc, blob))

    def records(key: str, doc: str, recs: list[bytes], key_len: int = 4) -> None:
        blob = encode_records(recs, key_len)
        if decode_records(blob) != recs:
            raise SystemExit(f"genucd: {key} 的解码结果与源不符")
        entries.append(Entry(key, doc, blob))

    if f"version {UNICODE_VERSION} of the Unicode Character Database" not in " ".join(src["ReadMe.txt"].split()):
        raise SystemExit(f"genucd: 原包的 ReadMe.txt 说的不是 {UNICODE_VERSION} 版")

    # 两级表
    two_level("bidi_class", "双向类别（`Bidi_Class` 属性，UAX #9）；值是 berry-bidi `BidiClass` 的序号",
              src["extracted/DerivedBidiClass.txt"], "bc", "L", fixed_order=BIDI_CLASS_ORDER)
    two_level("general_category", "一般类别（`General_Category` 属性）",
              src["extracted/DerivedGeneralCategory.txt"], "gc", "Cn", "GeneralCategory")
    ccc = [0] * MAX_CP
    for f in semicolon_lines(src["extracted/DerivedCombiningClass.txt"]):
        lo, hi = cp_range(f[0])
        ccc[lo:hi + 1] = [int(f[1])] * (hi - lo + 1)
    blob = encode_two_level(ccc, 256, 0)
    if decode_two_level(blob) != ccc:
        raise SystemExit("genucd: ccc 的解码结果与源不符")
    entries.append(Entry("ccc", "规范组合序号（`Canonical_Combining_Class` 属性）；值就是序号本身", blob))
    two_level("line_break", "断行类别（`Line_Break` 属性，UAX #14）", src["LineBreak.txt"], "lb", "XX", "LineBreak")
    two_level("east_asian_width", "东西亚宽度（`East_Asian_Width` 属性）", src["EastAsianWidth.txt"], "ea", "N", "EastAsianWidth")
    two_level("script", "文字（`Script` 属性）", src["Scripts.txt"], "sc", "Zzzz", "Script")
    two_level("grapheme_cluster_break", "字素簇类别（`Grapheme_Cluster_Break` 属性，UAX #29）",
              src["auxiliary/GraphemeBreakProperty.txt"], "GCB", "Other", "GraphemeClusterBreak")
    two_level("word_break", "词类别（`Word_Break` 属性，UAX #29）", src["auxiliary/WordBreakProperty.txt"], "WB", "Other", "WordBreak")

    # 阿拉伯整形：取派生文件（ArabicShaping.txt 的头注自己也劝实现者用它——透明字符的连接类型 T 要按一般类别推算，派生文件里已经推好）
    two_level("joining_type", "连接类型（`Joining_Type` 属性）", src["extracted/DerivedJoiningType.txt"], "jt", "U", "JoiningType")
    two_level("joining_group", "连接组（`Joining_Group` 属性）", src["extracted/DerivedJoiningGroup.txt"], "jg", "No_Joining_Group", "JoiningGroup")
    incb = "\n".join(f"{f[0]}; {f[2]}" for f in semicolon_lines(src["DerivedCoreProperties.txt"]) if len(f) == 3 and f[1] == "InCB")
    two_level("incb", "连写断开类别（`Indic_Conjunct_Break` 属性，字素簇规则 GB9c 用）", incb, "InCB", "None", "IndicConjunctBreak")

    # 区间集
    case, decomp, mirrored = unicode_data(src["UnicodeData.txt"])
    ranges("bidi_mirrored", "镜像标志（`Bidi_Mirrored` 属性，UAX #9 规则 L3）", mirrored)
    ranges("extended_pictographic", "扩展象形标志（`Extended_Pictographic` 属性，字素簇规则 GB11 用）",
           cp_set(src["emoji/emoji-data.txt"], "Extended_Pictographic"))
    ranges("emoji_presentation", "表情默认呈现样式（`Emoji_Presentation` 属性，列宽用）",
           cp_set(src["emoji/emoji-data.txt"], "Emoji_Presentation"))
    ranges("default_ignorable", "默认可忽略码点（`Default_Ignorable_Code_Point` 属性）",
           cp_set(src["DerivedCoreProperties.txt"], "Default_Ignorable_Code_Point"))
    excl = cp_set(src["DerivedNormalizationProps.txt"], "Full_Composition_Exclusion")
    plain: set[int] = set()
    for f in semicolon_lines(src["CompositionExclusions.txt"]):
        lo, hi = cp_range(f[0])
        plain.update(range(lo, hi + 1))
    if not plain <= excl:
        raise SystemExit("genucd: CompositionExclusions.txt 不是全组合排除的子集")
    ranges("composition_exclusion", "全组合排除（`Full_Composition_Exclusion` 属性）：规范分解之后不合成回去的预组合字符", excl)

    # 记录数组与码点池
    records("simple_case", "简单大小写映射：码点、大写、小写、标题式各 u32，不变的那一项是原码点", case)
    pool: list[int] = []
    dec_records = []
    for cp, seq in decomp:
        dec_records.append(pack("<IHBB", cp, len(pool), len(seq), 0))
        pool.extend(seq)
    if len(pool) >= 1 << 16:
        raise SystemExit("genucd: 规范分解的码点池超出 u16 偏移")
    records("canonical_decomposition", "规范分解：码点 u32、在码点池里的偏移 u16、长度 u8、保留 u8", dec_records)
    pool_blob = encode_pool(pool)
    if decode_pool(pool_blob) != pool:
        raise SystemExit("genucd: 码点池的解码结果与源不符")
    entries.append(Entry("canonical_decomposition_pool", "规范分解的码点池", pool_blob))
    opens: dict[int, int] = {}
    closes: dict[int, int] = {}
    for f in semicolon_lines(src["BidiBrackets.txt"]):
        cp, pair = int(f[0], 16), int(f[1], 16)
        (opens if f[2] == "o" else closes)[cp] = pair
    if {v: k for k, v in opens.items()} != closes:
        raise SystemExit("genucd: BidiBrackets.txt 的左右括号不成对")
    brackets = {cp: (pair, True) for cp, pair in opens.items()}
    brackets.update({cp: (pair, False) for cp, pair in closes.items()})
    records("bidi_brackets", "双向括号：码点、配对的另一半，各 u32，加一是左括号的标志 u32（UAX #9 规则 N0）；两个方向都记",
            [pack("<IIB3x", cp, pair, is_open) for cp, (pair, is_open) in sorted(brackets.items())])
    mirror = sorted((int(f[0], 16), int(f[1], 16)) for f in semicolon_lines(src["BidiMirroring.txt"]))
    if {(m, cp) for cp, m in mirror} != set(mirror):
        raise SystemExit("genucd: BidiMirroring.txt 的配对不对称")
    records("bidi_mirroring", "镜像配对：码点、镜像字符，各 u32，两个方向都记（UAX #9 规则 L3）",
            [pack("<II", cp, m) for cp, m in mirror])

    # 规范合成：分解恰是两个码点、不是全组合排除、头一个码点是起始符的那些预组合字符；谚文音节按公式合成，不进表。
    decomposed = dict(decomp)
    s_base, l_count, v_count, t_count = 0xAC00, 19, 21, 28
    s_count = l_count * v_count * t_count

    def nfd_len(cp: int) -> int:
        if cp in decomposed:
            return sum(nfd_len(x) for x in decomposed[cp])
        if s_base <= cp < s_base + s_count:
            return 3 if (cp - s_base) % t_count else 2
        return 1

    pairs = sorted((seq[0], seq[1], cp) for cp, seq in decomp if len(seq) == 2 and cp not in excl and ccc[seq[0]] == 0)
    records("composition", "规范合成对（UAX #15 的合成一步）：键是 u64——甲、乙两个码点各占 32 位、甲在高位，值是合成出来的预组合码点 u32",
            [pack("<QI", (a << 32) | b, x) for a, b, x in pairs], key_len=8)
    expansion = max(nfd_len(cp) for cp in range(MAX_CP) if cp in decomposed or s_base <= cp < s_base + s_count)
    return entries, expansion


# ---------------------------------------------------------------- 生成 Rust


def rust_ident(name: str) -> str:
    """长名当 Rust 枚举的变体名；不像标识符、或是关键字就拒。"""
    if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", name) or name in RUST_KEYWORDS:
        raise SystemExit(f"genucd: 取值名当不了 Rust 变体名：{name}")
    return name


def name_list(rust: str, names: list[str]) -> str:
    return f"{rust} = [" + ", ".join(f'"{n}"' for n in names) + "];"


def rust_enum(enum: Enum) -> str:
    n = len(enum.names)
    variants = [rust_ident(long) for _, long in enum.names]
    if len(set(variants)) != n:
        raise SystemExit(f"genucd: {enum.rust} 的变体名有重")
    out = [
        f"/// {enum.doc}；序号＝表里的值，0 是缺省值。变体名照 PropertyValueAliases.txt 的长名原样，查规范时对得上。",
        "#[allow(non_camel_case_types)]",
        "#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]",
        "#[repr(u8)]",
        f"pub enum {enum.rust} {{",
    ]
    for k, (short, long) in enumerate(enum.names):
        out += [f"    /// 短名 `{short}`。", f"    {long} = {k},"]
    out += [
        "}",
        "",
        f"impl {enum.rust} {{",
        "    /// 全部取值，按序号。",
        f"    pub const ALL: [Self; {n}] = [",
    ]
    out += [f"        Self::{v}," for v in variants]
    out += [
        "    ];",
        "    /// 短名，下标＝序号。",
        "    " + name_list(f"pub const SHORT_NAMES: [&'static str; {n}]", [s for s, _ in enum.names]),
        "    /// 长名，下标＝序号。",
        "    " + name_list(f"pub const LONG_NAMES: [&'static str; {n}]", [l for _, l in enum.names]),
        "    /// 按序号取值；越界返 `None`。",
        "    pub fn from_index(i: u8) -> Option<Self> {",
        "        Self::ALL.get(i as usize).copied()",
        "    }",
        "    /// 短名。",
        "    pub fn short_name(self) -> &'static str {",
        "        Self::SHORT_NAMES[self as usize]",
        "    }",
        "    /// 长名。",
        "    pub fn long_name(self) -> &'static str {",
        "        Self::LONG_NAMES[self as usize]",
        "    }",
        "}",
    ]
    return "\n".join(out)


def rust_source(entries: list[Entry], expansion: int) -> str:
    bidi = entries[0].enum
    if bidi is None or bidi.rust:
        raise SystemExit("genucd: 第一张表须是只出名字常量的双向类别表")
    n = len(bidi.names)
    out = [
        "//! 本文件由 tools/genucd.py 生成——勿手改；换 Unicode 版本或改表布局后重跑生成器。",
        "//!",
        f"//! 数据源：Unicode 字符数据库 {UNICODE_VERSION}，入库原包 `{ZIP_NAME}`。表在 `../tables/*.bin`；",
        "//! 格式与每张表的来历写在生成器 `tools/genucd.py` 的头注里，读表器在 `crate::table`。",
        "",
        "/// 数据源的 Unicode 版本。",
        f'pub const UNICODE_VERSION: &str = "{UNICODE_VERSION}";',
        "",
        "/// 入库原包的 sha256。",
        f'pub const UCD_ZIP_SHA256: &str = "{ZIP_SHA256}";',
        "",
        "/// 入库原包的字节数。",
        f"pub const UCD_ZIP_BYTES: usize = {ZIP_BYTES};",
        "",
    ]
    for e in entries:
        out += [f"/// {e.doc}。", f'pub static {e.key.upper()}: &[u8] = include_bytes!("../tables/{e.key}.bin");', ""]
    out += [
        "/// 双向类别的短名，下标＝表里的值——与 berry-bidi `BidiClass` 的声明次序一致。",
        name_list(f"pub const BIDI_CLASS_NAMES: [&'static str; {n}]", [s for s, _ in bidi.names]),
        "",
        "/// 双向类别的长名，下标同上。",
        name_list(f"pub const BIDI_CLASS_LONG_NAMES: [&'static str; {n}]", [l for _, l in bidi.names]),
        "",
    ]
    for e in entries:
        if e.enum is not None and e.enum.rust:
            out += [rust_enum(e.enum), ""]
    out += [
        "/// 一个码点的规范分解最多摊成几个码点——带三个记号的希腊字母四个最长（U+1F82 到 U+1FAF 三十六个），谚文音节三个；",
        "/// n 个字符的规范分解至多 n 乘这个数。",
        f"pub const NFD_MAX_EXPANSION: usize = {expansion};",
        "",
    ]
    out += [
        "/// 一张表的登记项。",
        "#[derive(Clone, Copy)]",
        "pub struct TableEntry {",
        "    /// 表名，也是文件名去掉 `.bin`。",
        "    pub name: &'static str,",
        "    /// 表的字节。",
        "    pub bytes: &'static [u8],",
        "    /// 表字节的 FNV-1a 64 指纹（生成时算的）。",
        "    pub fnv1a64: u64,",
        "}",
        "",
        "/// 全部表。",
        f"pub const TABLES: [TableEntry; {len(entries)}] = [",
    ]
    for e in entries:
        out.append(f'    TableEntry {{ name: "{e.key}", bytes: {e.key.upper()}, fnv1a64: 0x{fnv1a64(e.blob):016x} }},')
    out += [
        "];",
        "",
        "/// 全部表的字节数。",
        f"pub const TABLE_BYTES: usize = {sum(len(e.blob) for e in entries)};",
        "",
    ]
    return "\n".join(out)


# ---------------------------------------------------------------- 生成、守卫、自检


def build_all() -> tuple[dict[str, bytes], list[Entry]]:
    """读原包，烘出全部生成物：键是相对 user/berry-ucd 的路径。"""
    entries, expansion = build()
    products = {f"tables/{e.key}.bin": e.blob for e in entries}
    products["src/tables.rs"] = rust_source(entries, expansion).encode("utf-8")
    return products, entries


def read_actual() -> dict[str, bytes]:
    out = {}
    if TABLES_DIR.is_dir():
        for p in sorted(TABLES_DIR.iterdir()):
            if p.is_file():
                out[f"tables/{p.name}"] = p.read_bytes()
    if TABLES_RS.is_file():
        out["src/tables.rs"] = TABLES_RS.read_bytes()
    return out


def compare(expected: dict[str, bytes], actual: dict[str, bytes]) -> list[str]:
    """在册的生成物对原包重烘的结果逐件比；返回不符之处，空表即一致。"""
    diffs = []
    for key in sorted(set(expected) | set(actual)):
        if key not in actual:
            diffs.append(f"{key}：在册的生成物里没有它")
        elif key not in expected:
            diffs.append(f"{key}：是重烘不出来的文件")
        elif expected[key] != actual[key]:
            a, b = actual[key], expected[key]
            at = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
            diffs.append(f"{key}：与原包重烘的结果不符（在册 {len(a)} 字节、重烘 {len(b)} 字节，头一处不同在第 {at} 字节）")
    return diffs


def total_bytes(products: dict[str, bytes]) -> int:
    return sum(len(v) for v in products.values())


def generate() -> int:
    products, entries = build_all()
    old = read_actual()
    for key, data in products.items():
        if old.get(key) != data:
            (CRATE / key).write_bytes(data)
    stale = [k for k in old if k not in products]
    print(f"genucd: 重烘 {len(products)} 件、{total_bytes(products)} 字节，其中 tables/ 下 {len(entries)} 张表")
    for e in entries:
        print(f"    {len(e.blob):>8}  {e.key}")
    if stale:
        print("genucd: 有重烘不出来的文件，没动它们，请手工看：" + "、".join(stale), file=sys.stderr)
        return 1
    return 0


def check() -> int:
    products, _ = build_all()
    diffs = compare(products, read_actual())
    if diffs:
        for d in diffs:
            print(f"genucd: check FAIL——{d}", file=sys.stderr)
        return 1
    print(f"genucd: check ok（{len(products)} 件、{total_bytes(products)} 字节、UCD {UNICODE_VERSION}）")
    return 0


def selftest() -> int:
    fails: list[str] = []

    def leg(name: str, fn) -> None:
        try:
            fn()
        except Exception as exc:  # 自检要把一切失败都记下来，不留半截
            fails.append(f"{name}：{exc!r}")

    def raises(fn, exc: type = AssertionError) -> None:
        try:
            fn()
        except exc:
            return
        raise AssertionError("该拒的没拒")

    def lcg(seed: int):
        x = seed
        while True:
            x = (x * 6364136223846793005 + 1442695040888963407) & 0xFFFF_FFFF_FFFF_FFFF
            yield x >> 33

    def fnv_vectors() -> None:
        known = {b"": 0xCBF29CE484222325, b"a": 0xAF63DC4C8601EC8C, b"foobar": 0x85944171F73967E8}
        for data, want in known.items():
            if fnv1a64(data) != want:
                raise AssertionError(f"{data!r} 应为 {want:#x}，得 {fnv1a64(data):#x}")

    def bit_roundtrip() -> None:
        g = lcg(7)
        for bits in range(1, 25):
            for count in (0, 1, 2, 7, 8, 9, 63, 70):
                vals = [next(g) & ((1 << bits) - 1) for _ in range(count)]
                if unpack_bits(pack_bits(vals, bits), bits, count) != vals:
                    raise AssertionError(f"{bits} 位、{count} 个")

    def two_level_roundtrip() -> None:
        g = lcg(11)
        single = [0] * MAX_CP
        for cp in (0, 31, 32, 0xFFFF, 0x10000, 0x10FFFF):
            single[cp] = 3
        dense = [0] * MAX_CP
        for cp in list(range(0x10000)) + list(range(0x20000, 0x20100)) + [0x10FFFF]:
            dense[cp] = next(g) % 5
        for name, values in (("全缺省", [0] * MAX_CP), ("单点", single), ("稠密", dense)):
            sizes = []
            for shift in (5, 6, 7, 8):
                if decode_two_level(encode_two_level(values, 5, 0, shift)) != values:
                    raise AssertionError(f"{name}、块长 2 的 {shift} 次方")
                sizes.append(len(encode_two_level(values, 5, 0, shift)))
            if decode_two_level(encode_two_level(values, 5, 0)) != values:
                raise AssertionError(f"{name}、自动选块长")
            if len(encode_two_level(values, 5, 0)) != min(sizes):
                raise AssertionError(f"{name}、自动选的不是最小的")
            if decode_two_level(encode_two_level(values, 5, 4, 6)) != values:
                raise AssertionError(f"{name}、缺省值不是 0")

    def two_level_rejects() -> None:
        raises(lambda: encode_two_level([0] * 10, 5, 0))
        raises(lambda: encode_two_level([0] * MAX_CP, 5, 5))
        raises(lambda: encode_two_level([7] * MAX_CP, 5, 0))
        raises(lambda: decode_two_level(encode_two_level([0] * MAX_CP, 5, 0)[:-1]))
        raises(lambda: decode_two_level(b"BUCX" + bytes(12)))
        raises(lambda: decode_two_level(MAGIC + pack("<H", FORMAT_VERSION + 1) + bytes(10)))

    def ranges_cases() -> None:
        for cps in (set(), {0}, {5, 6, 7, 9}, {MAX_CP - 1}, set(range(0, MAX_CP, 97))):
            if decode_ranges(encode_ranges(cps)) != cps:
                raise AssertionError(f"{len(cps)} 个码点")
        if unpack_from("<I", encode_ranges({5, 6, 7, 9}), 12)[0] != 2:
            raise AssertionError("相邻的没并成区间")
        raises(lambda: decode_ranges(encode_ranges({1})[:-1]))
        raises(lambda: decode_ranges(header(KIND_RANGES, 0, 0, 0, 0, 0) + bytes(8)))

    def record_cases() -> None:
        recs = [pack("<II", 10, 1), pack("<II", 20, 2), pack("<II", 30, 3)]
        if decode_records(encode_records(recs)) != recs:
            raise AssertionError("往返")
        raises(lambda: encode_records([]))
        raises(lambda: encode_records([recs[1], recs[0]]))
        raises(lambda: encode_records([recs[0], pack("<II", 10, 9)]))
        raises(lambda: encode_records([recs[0], pack("<IH", 20, 2)]))
        raises(lambda: encode_records([pack("<H", 1)]))
        raises(lambda: decode_records(encode_records(recs)[:-1]))
        # 键是两个码点的记录数组：同一个甲配不同的乙，排序与查法都按（甲、乙）来。
        pairs = [pack("<QI", (10 << 32) | 1, 100), pack("<QI", (10 << 32) | 2, 101), pack("<QI", (20 << 32) | 1, 200)]
        if decode_records(encode_records(pairs, 8)) != pairs:
            raise AssertionError("合成对的往返")
        raises(lambda: encode_records([pairs[1], pairs[0]], 8))
        raises(lambda: encode_records([pairs[0], pack("<QI", (10 << 32) | 1, 999)], 8))
        raises(lambda: encode_records(pairs, 5))
        raises(lambda: encode_records(pairs, 8) and decode_records(encode_records(pairs, 8)[:-1]))
        pool = list(range(0, MAX_CP, 997))
        if decode_pool(encode_pool(pool)) != pool:
            raise AssertionError("码点池往返")
        raises(lambda: decode_pool(encode_pool(pool)[:-1]))

    def compare_cases() -> None:
        good = {"tables/a.bin": b"1234", "src/tables.rs": b"x"}

        def one(mutated: dict[str, bytes], needle: str) -> None:
            diffs = compare(good, mutated)
            if len(diffs) != 1 or needle not in diffs[0]:
                raise AssertionError(f"要报「{needle}」，得 {diffs}")

        if compare(good, dict(good)):
            raise AssertionError("相同也报不符")
        one({**good, "tables/a.bin": b"1235"}, "第 3 字节")
        one({"src/tables.rs": b"x"}, "tables/a.bin：在册的生成物里没有它")
        one({**good, "tables/extra.bin": b""}, "tables/extra.bin：是重烘不出来的文件")
        one({**good, "src/tables.rs": b"xy"}, "在册 2 字节、重烘 1 字节")

    def ident_cases() -> None:
        if rust_ident("Left_To_Right") != "Left_To_Right":
            raise AssertionError("好名字被拒")
        for bad in ("type", "Self", "1x", "a-b", ""):
            raises(lambda bad=bad: rust_ident(bad), SystemExit)

    def order_cases() -> None:
        aliases = [("AL", "Arabic_Letter"), ("L", "Left_To_Right"), ("R", "Right_To_Left"), ("ON", "Other_Neutral")]
        if [s for s, _ in ordered_names("L", {"L", "R", "AL"}, aliases)] != ["L", "AL", "R"]:
            raise AssertionError("缺省值没有打头或不按别名文件的次序")
        raises(lambda: ordered_names("L", {"L", "XX"}, aliases), SystemExit)
        text = ("# @missing: 0000..10FFFF; Left_To_Right\n# @missing: 0590..05FF; Right_To_Left\n"
                "0020; ON # 空格\n0041; L\n")
        arr, used, default = gather(text, aliases, "ON")
        if default != "L" or arr[0x41] != "L" or arr[0x20] != "ON" or arr[0x590] != "R" or arr[0x600] != "L":
            raise AssertionError("缺省值行与显式行")
        if used != {"L", "R", "ON"}:
            raise AssertionError("用到的取值")
        if missing_ranges(text) != [(0, MAX_CP - 1, "Left_To_Right"), (0x590, 0x5FF, "Right_To_Left")]:
            raise AssertionError("缺省值行的解析")
        alias_text = "gc ; C ; Other # Cc | Cf\nsc ; Zzzz ; Unknown\nsc ; Adlm ; Adlam\n"
        if value_aliases(alias_text, "sc") != [("Zzzz", "Unknown"), ("Adlm", "Adlam")] or value_aliases(alias_text, "gc"):
            raise AssertionError("值别名：带注释的分组行不算取值")

    def const_cases() -> None:
        if len(BIDI_CLASS_ORDER) != 23 or len(set(BIDI_CLASS_ORDER)) != 23 or BIDI_CLASS_ORDER[0] != "L":
            raise AssertionError("双向类别次序表")
        if HEADER_LEN != 16 or MAGIC != b"BUCD" or NO_PLANE != 0xFFFF or KIND_POOL != 4:
            raise AssertionError("格式常量")

    legs = [
        ("FNV-1a 64 的已知向量", fnv_vectors),
        ("位流打包与解包往返（1 到 24 位）", bit_roundtrip),
        ("两级表四种块长各自往返、自动选最小的、缺省值不为 0", two_level_roundtrip),
        ("两级表：长度、缺省值、取值越界、截尾、坏魔数、坏版本都拒", two_level_rejects),
        ("区间集往返、相邻并区间、截尾与多余字节拒", ranges_cases),
        ("记录数组与码点池：往返，空表、乱序、重复键、不等长、短记录、截尾都拒", record_cases),
        ("守卫比对：相同不报；改一字节、缺席、多余、变长各报一条", compare_cases),
        ("Rust 变体名：关键字与不像标识符的拒", ident_cases),
        ("取值次序、缺省值行、值别名的分组行", order_cases),
        ("双向类别次序表与格式常量", const_cases),
    ]
    for name, fn in legs:
        leg(name, fn)
    for f in fails:
        print(f"genucd selftest: FAIL——{f}", file=sys.stderr)
    if fails:
        print(f"genucd selftest: {len(fails)} 条不过", file=sys.stderr)
        return 1
    print(f"genucd selftest: ok（{len(legs)} 条）")
    return 0


def main() -> int:
    args = sys.argv[1:]
    if args == ["--selftest"]:
        return selftest()
    if args == ["--check"]:
        return check()
    if not args:
        return generate()
    print("用法：python3 tools/genucd.py [--check | --selftest]", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
