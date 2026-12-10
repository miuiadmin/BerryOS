#!/usr/bin/env python3
"""烘地区表与界面文案表——user/berry-locale/src/tables.rs。

数据源四样，都入库：

1. 时区数据快照 ``user/berry-tzdb/tzdata-2026f.tar``（``tools/snap-tzdb.py`` 定格的 IANA 数据）：
   ``iso3166.tab`` 给 ISO 3166-1 两字代码，``zone.tab`` 给每个代码下有哪些时区（文件序）。
    2. ``user/berry-locale/names.tsv``：每个代码在简体中文与英文下的地区名、首选小时制、中文名的
   拼音（``tools/dump-locale-names.swift`` 从系统 locale 数据导出）。两种语言各有一条显示序与
   一张字母索引（英文按英文名、中文按拼音），也在这里算出烘进表。
3. 本文件里的 ``DEFAULT_ZONES``：一个国家有多个时区时选哪个当默认——按「首都所在的时区」
   手写，只列多时区的国家与没有时区记录的两处。
4. ``user/berry-locale/messages.tsv``：界面文案，键、简体中文、英文三列。

用法：
    python3 tools/genlocale.py            # 生成：读四样数据源，写 user/berry-locale/src/tables.rs
    python3 tools/genlocale.py --check    # 漂移守卫：在内存里重烘，与在册的生成物逐字节比，绝不写盘
    python3 tools/genlocale.py --selftest # 门禁自检：数据源与烘出的一致性（条数、升序、默认时区在
                                          # 自己的时区里、每个时区在快照里有一份 TZif、名字与文案都不空
                                          # 且装得进界面库的 64 字节内联文本）

只用 Python 标准库；编进镜像的只有生成物。汉字在生成物里写成 \\xNN 字节转义——Rust 的字节串
字面量只收 ASCII，顺带也不让界面文案进开机日志字形门的扫描面（见 messages.tsv 的头注）。
"""

import io
import os
import sys
import tarfile
import unicodedata

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SNAPSHOT = os.path.join(ROOT, "user", "berry-tzdb", "tzdata-2026f.tar")
NAMES = os.path.join(ROOT, "user", "berry-locale", "names.tsv")
MESSAGES = os.path.join(ROOT, "user", "berry-locale", "messages.tsv")
OUT = os.path.join(ROOT, "user", "berry-locale", "src", "tables.rs")

# 界面库的内联文本上限（berry-ui 的 TextBuf 是 64 字节，留一个 NUL 不必——这里按可见字节算 63）。
TEXT_MAX = 63

# 多时区国家的默认时区（首都所在的那个）；zone.tab 里没有记录的代码给 UTC。
DEFAULT_ZONES = {
    "AQ": "Antarctica/McMurdo",
    "AR": "America/Argentina/Buenos_Aires",
    "AU": "Australia/Sydney",
    "BR": "America/Sao_Paulo",
    "CA": "America/Toronto",
    "CD": "Africa/Kinshasa",
    "CL": "America/Santiago",
    "CN": "Asia/Shanghai",
    "CY": "Asia/Nicosia",
    "DE": "Europe/Berlin",
    "EC": "America/Guayaquil",
    "ES": "Europe/Madrid",
    "FM": "Pacific/Pohnpei",
    "GL": "America/Nuuk",
    "ID": "Asia/Jakarta",
    "KI": "Pacific/Tarawa",
    "KZ": "Asia/Almaty",
    "MH": "Pacific/Majuro",
    "MN": "Asia/Ulaanbaatar",
    "MX": "America/Mexico_City",
    "MY": "Asia/Kuala_Lumpur",
    "NZ": "Pacific/Auckland",
    "PF": "Pacific/Tahiti",
    "PG": "Pacific/Port_Moresby",
    "PS": "Asia/Gaza",
    "PT": "Europe/Lisbon",
    "RU": "Europe/Moscow",
    "UA": "Europe/Kyiv",
    "UM": "Pacific/Midway",
    "US": "America/New_York",
    "UZ": "Asia/Tashkent",
    "BV": "UTC",
    "HM": "UTC",
}


class Reject(Exception):
    """数据源不合形。"""


def rows(path):
    """按行读一份制表符分隔的文本件，跳过 # 起头的注释行；返回拆好列的行。"""
    for n, line in enumerate(open(path, encoding="utf-8").read().splitlines(), 1):
        if line.startswith("#"):
            continue
        if not line:
            raise Reject(f"{os.path.basename(path)} 第 {n} 行是空行")
        yield n, line.split("\t")


def check_text(s, what):
    b = s.encode("utf-8")
    if not s or "\x00" in s or any(ord(c) < 0x20 for c in s) or len(b) > TEXT_MAX:
        raise Reject(f"{what} 不合形（空、带控制字符或超过 {TEXT_MAX} 字节）：{s!r}")


def read_sources():
    """返回 (代码列表〔升序〕, 代码 → [时区…], 代码 → (中文名, 英文名, 是否首选十二小时制), 快照里的成员名集合)。"""
    with tarfile.open(fileobj=io.BytesIO(open(SNAPSHOT, "rb").read())) as tar:
        members = {m.name for m in tar.getmembers() if m.isfile()}
        codes = []
        for line in tar.extractfile("iso3166.tab").read().decode("utf-8").splitlines():
            if not line or line.startswith("#"):
                continue
            code = line.split("\t")[0]
            if len(code) != 2 or not code.isascii() or not code.isalpha() or not code.isupper():
                raise Reject(f"iso3166.tab 里不合形的代码：{code!r}")
            codes.append(code)
        zones = {}
        for line in tar.extractfile("zone.tab").read().decode("ascii").splitlines():
            if not line or line.startswith("#"):
                continue
            cols = line.split("\t")
            if len(cols) < 3:
                raise Reject(f"zone.tab 里列数不足：{line!r}")
            zones.setdefault(cols[0], []).append(cols[2])
    if codes != sorted(codes) or len(codes) != len(set(codes)):
        raise Reject("iso3166.tab 的代码不是严格升序")
    names = {}
    header = []
    for n, line in enumerate(open(NAMES, encoding="utf-8").read().splitlines(), 1):
        if line.startswith("#"):
            header.append(line)
            continue
        cols = line.split("\t")
        if len(cols) != 5 or cols[3] not in ("h11", "h12", "h23", "h24"):
            raise Reject(f"names.tsv 第 {n} 行不合形：{line!r}")
        check_text(cols[1], f"names.tsv 第 {n} 行的中文名")
        check_text(cols[2], f"names.tsv 第 {n} 行的英文名")
        pinyin = cols[4]
        if not pinyin or not all(c.isascii() and (c.islower() or c == " ") for c in pinyin) or "  " in pinyin or pinyin != pinyin.strip():
            raise Reject(f"names.tsv 第 {n} 行的拼音不合形：{pinyin!r}")
        names[cols[0]] = (cols[1], cols[2], cols[3] in ("h11", "h12"), pinyin)
    if sorted(names) != codes:
        raise Reject("names.tsv 的代码集合与 iso3166.tab 不一致")
    if len(header) < 3 or "macOS" not in header[2]:
        raise Reject("names.tsv 的头注第三行要记系统版本")
    return codes, zones, names, members


def base_letter(s):
    """一个名字的首字母归到 A 到 Z：带变音符的首字母取它的基字母（Åland → A）；归不进去抛 Reject。"""
    first = unicodedata.normalize("NFKD", s)[0].upper()
    base = unicodedata.normalize("NFKD", first)[0]
    if not ("A" <= base <= "Z"):
        raise Reject(f"名字的首字母归不进 A 到 Z：{s!r}")
    return base


def order_and_index(codes, names, lang):
    """一种语言下的显示序（代码下标，升序）与字母索引（27 项：第 i 项是字母 A+i 在显示序里的起点，
    等于下一项即这个字母下没有地区）。英文按英文名排；中文按中文名的拼音排（同音按英文名）。
    排序键的头一项是归一后的首字母（Åland 的 Å 在码点序里排在 z 之后，要先按它的基字母 A 归位）。"""

    def key(i):
        zh, en, _, pinyin = names[codes[i]]
        if lang == "en":
            return (base_letter(en), en.casefold())
        return (base_letter(pinyin), pinyin, en.casefold())

    order = sorted(range(len(codes)), key=key)
    heads = [0] * 27
    prev = -1
    for pos, i in enumerate(order):
        letter = ord(base_letter(key(i)[0])) - 65
        if letter < prev:
            raise Reject(f"{lang} 的显示序里字母倒序：{codes[i]}")
        if letter != prev:
            for j in range(prev + 1, letter + 1):
                heads[j] = pos
            prev = letter
    for j in range(prev + 1, 27):
        heads[j] = len(order)
    return order, heads


def read_messages():
    """返回 [(键, 中文, 英文)]，键严格升序。"""
    out = []
    for n, cols in rows(MESSAGES):
        if len(cols) != 3 or not cols[0].isascii() or any(c in cols[0] for c in " \t"):
            raise Reject(f"messages.tsv 第 {n} 行不合形（要三列、键只用 ASCII）：{cols!r}")
        check_text(cols[1], f"messages.tsv 第 {n} 行的中文")
        check_text(cols[2], f"messages.tsv 第 {n} 行的英文")
        out.append((cols[0], cols[1], cols[2]))
    keys = [k for k, _, _ in out]
    if keys != sorted(keys) or len(keys) != len(set(keys)):
        raise Reject("messages.tsv 的键不是严格升序")
    return out


def lit(b):
    """字节 → Rust 字节串字面量：ASCII 可见字符照写，引号与反斜杠转义，其余写成 \\xNN。"""
    out = []
    for ch in b:
        if ch in (0x22, 0x5C):
            out.append("\\" + chr(ch))
        elif 0x20 <= ch < 0x7F:
            out.append(chr(ch))
        else:
            out.append(f"\\x{ch:02x}")
    return 'b"' + "".join(out) + '"'


def build():
    """重烘生成物的全文（字符串）。任何一条不变量不成立就抛 Reject。"""
    codes, zones, names, members = read_sources()
    messages = read_messages()
    strs = bytearray()
    zone_idx = []
    entries = []
    offs = {}

    def intern(s):
        if s not in offs:
            offs[s] = len(strs)
            strs.extend(s.encode("utf-8") + b"\0")
        if offs[s] > 0xFFFF:
            raise Reject("字符串段超过 64 KiB")
        return offs[s]

    for code in codes:
        zone_list = zones.get(code) or ["UTC"]
        default = DEFAULT_ZONES.get(code)
        if len(zone_list) > 1 and default is None:
            raise Reject(f"{code} 有多个时区却没有写默认时区")
        if len(zone_list) == 1 and code not in DEFAULT_ZONES:
            default = zone_list[0]
        if default not in zone_list:
            raise Reject(f"{code} 的默认时区 {default} 不在它自己的时区里")
        for z in zone_list:
            if z not in members:
                raise Reject(f"{code} 的时区 {z} 在快照里没有 TZif")
            if len(zone_idx) > 0xFFFF:
                raise Reject("时区下标池超过 65536 项")
            zone_idx.append(intern(z))
        zh, en, hour12, _ = names[code]
        entries.append((code, len(zone_idx) - len(zone_list), len(zone_list), zone_list.index(default), intern(zh), intern(en), hour12))
    msgs = [(intern(k), intern(zh), intern(en)) for k, zh, en in messages]
    if len(strs) > 0xFFFF:
        raise Reject("字符串段超过 64 KiB")
    order_en, index_en = order_and_index(codes, names, "en")
    order_zh, index_zh = order_and_index(codes, names, "zh")

    # 字符串段：一个字符串一行，经 concat! 拼成一张；NUL 作为 \x00 写在同一个字面量里。
    parts = []
    pos = 0
    while pos < len(strs):
        end = strs.index(0, pos)
        parts.append("    " + lit(bytes(strs[pos:end]) + b"\0"))
        pos = end + 1
    lines = [
        "//! 地区表与界面文案表——由 tools/genlocale.py 生成，不要手改。",
        "//!",
        "//! 数据源（都入库）：时区数据快照 `user/berry-tzdb/tzdata-2026f.tar`（ISO 3166-1 两字代码与",
        "//! 国家到时区的对照）、`names.tsv`（简体中文与英文下的地区名、首选小时制）、`messages.tsv`",
        "//! （界面文案）、生成器里手写的多时区国家的默认时区。漂移守卫：`python3 tools/genlocale.py",
        "//! --check`（挂 just test-host）。",
        "//!",
        "//! 六张表：`STRS` 是全部 NUL 结尾的字符串；`ZONE_IDX` 是时区名在 `STRS` 里的偏移，按地区连成",
        "//! 一片；`REGIONS` 按代码的字节序升序，一项对应一个地区；`MESSAGES` 按键的字节序升序，一项",
        "//! 对应一条文案；`ORDER_EN` / `ORDER_ZH` 是两种语言下各一条地区显示序（`REGIONS` 的下标），",
        "//! `INDEX_EN` / `INDEX_ZH` 是各自的字母索引。读法在 `lib.rs`。",
        "",
        "use super::{MessageEntry, RegionEntry};",
        "",
        "/// 地区的数目（ISO 3166-1 alpha-2 的全部代码）。",
        f"pub const REGION_COUNT: usize = {len(entries)};",
        "",
        "/// 界面文案的条数。",
        f"pub const MESSAGE_COUNT: usize = {len(msgs)};",
        "",
        "/// 全部字符串，NUL 结尾，一个接一个；一个字符串一行，各行以反斜杠续行接成同一个字节串字面量",
        "/// （Rust 既不拼接相邻字面量，concat! 也不收字节串）。",
        'pub static STRS: &[u8] = b"'
        + "\\\n    ".join(p.strip()[2:-1] for p in parts)
        + '";',
        "",
        "/// 时区名在 `STRS` 里的偏移；第 i 个地区的时区是 `ZONE_IDX[zones..zones + zones_len]`。",
        f"pub static ZONE_IDX: [u16; {len(zone_idx)}] = [",
    ]
    for i in range(0, len(zone_idx), 12):
        lines.append("    " + ", ".join(str(v) for v in zone_idx[i : i + 12]) + ",")
    lines += [
        "];",
        "",
        "/// 地区目录，按代码的字节序严格升序。",
        f"pub static REGIONS: [RegionEntry; REGION_COUNT] = [",
    ]
    for code, zoff, zlen, dflt, zh, en, hour12 in entries:
        lines.append(
            f"    RegionEntry {{ code: *b\"{code}\", flags: {int(hour12)}, zones: {zoff}, zones_len: {zlen}, "
            f"default_zone: {dflt}, zh: {zh}, en: {en} }},"
        )
    lines += [
        "];",
        "",
        "/// 界面文案，按键的字节序严格升序；键、简体中文、英文各是 `STRS` 里的偏移。",
        f"pub static MESSAGES: [MessageEntry; MESSAGE_COUNT] = [",
    ]
    for key, zh, en in msgs:
        lines.append(f"    MessageEntry {{ key: {key}, zh: {zh}, en: {en} }},")
    def u16_table(name, doc, values):
        out = [f"/// {doc}", f"pub static {name}: [u16; {len(values)}] = ["]
        for i in range(0, len(values), 12):
            out.append("    " + ", ".join(str(v) for v in values[i : i + 12]) + ",")
        out += ["];", ""]
        return out

    lines += [
        "];",
        "",
        "/// 英文下的显示序：地区在 `REGIONS` 里的下标，按英文名升序。",
        f"pub static ORDER_EN: [u8; REGION_COUNT] = [",
    ]
    for i in range(0, len(order_en), 12):
        lines.append("    " + ", ".join(str(v) for v in order_en[i : i + 12]) + ",")
    lines += [
        "];",
        "",
        "/// 简体中文下的显示序：按中文名的拼音升序（同音按英文名）。",
        f"pub static ORDER_ZH: [u8; REGION_COUNT] = [",
    ]
    for i in range(0, len(order_zh), 12):
        lines.append("    " + ", ".join(str(v) for v in order_zh[i : i + 12]) + ",")
    lines += [
        "];",
        "",
    ]
    lines += u16_table("INDEX_EN", "英文下的字母索引：27 项，第 i 项是字母 A+i 在 `ORDER_EN` 里的起点（等于下一项即没有地区）。", index_en)
    lines += u16_table("INDEX_ZH", "简体中文下的字母索引：27 项，第 i 项是拼音首字母 A+i 在 `ORDER_ZH` 里的起点（等于下一项即没有地区）。", index_zh)
    return "\n".join(lines)


def main(argv):
    mode = argv[1] if len(argv) > 1 else ""
    try:
        text = build()
    except Reject as e:
        print(f"genlocale: 数据源不合形：{e}", file=sys.stderr)
        return 1
    regions = text.count("RegionEntry {")
    if mode == "--selftest":
        print(f"genlocale: selftest ok（{regions} 个地区、{text.count('MessageEntry {')} 条文案；不变量全过）")
        return 0
    if mode == "--check":
        current = open(OUT, encoding="utf-8").read() if os.path.exists(OUT) else None
        if current != text:
            print("genlocale: --check FAIL：在册的 user/berry-locale/src/tables.rs 与数据源重烘的结果不同", file=sys.stderr)
            return 1
        print("genlocale: --check ok（在册生成物与数据源一致）")
        return 0
    if mode == "":
        tmp = OUT + ".tmp"
        with open(tmp, "w", encoding="utf-8", newline="\n") as fh:
            fh.write(text)
        os.replace(tmp, OUT)
        print(f"genlocale: 写出 {os.path.relpath(OUT, ROOT)}（{len(text)} 字节，{regions} 个地区，{text.count('MessageEntry {')} 条文案）")
        return 0
    print("用法：genlocale.py [--check | --selftest]", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
