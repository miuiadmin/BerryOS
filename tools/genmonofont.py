#!/usr/bin/env python3
"""生成系统等宽矢量字库：Noto Sans Mono 的静态子集（Regular，wght=400, wdth=100）。

用法：
  python3 tools/genmonofont.py <NotoSansMono[wdth,wght].ttf>           # 生成
  python3 tools/genmonofont.py --check <NotoSansMono[wdth,wght].ttf>   # 重烘到临时文件，与在册件逐字节比，不写盘
  python3 tools/genmonofont.py --selftest                              # 在册产物的钉板（零依赖）

字源不入库：google/fonts 仓提交 8b0a1d0f5983c89bc2b93f1b5fb55f9e252744b5 下的
`ofl/notosansmono/NotoSansMono[wdth,wght].ttf`（SIL OFL 1.1，无保留字体名），与
`tools/genfontfallback.py` 同源同提交。产物 `user/berry-gfx/fonts/NotoSansMono-Regular.ttf`
覆盖终端与代码排印所需的 ASCII 可打印、Latin-1 补充、常用标点与货币、箭头、数学算子、
制表符（Box Drawing）、块元素（Block Elements）、几何形状与勾叉符号，汉字等其余码点
由矢量文字引擎自动回落至系统主字库 `BerrySansSC-Regular.otf`。
"""

import hashlib
import os
import struct
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
FONTS = os.path.join(HERE, "..", "user", "berry-gfx", "fonts")
OUT = os.path.join(FONTS, "NotoSansMono-Regular.ttf")

SRC_BYTES = 1_708_408
SRC_SHA256 = "2cb2adb378a8f574213e23df697050b83c54c27df465a2015552740b2769a081"
OUT_BYTES = 51_132
OUT_SHA256 = "f1e20ad2a97afaba3bda2be83e916c50d88da213bcee27eb7803e14ca6773f91"
FONTTOOLS_VERSION = "4.69.1"
AXES = {"wght": 400, "wdth": 100}
LICENSE_URLS = ("https://openfontlicense.org", "https://scripts.sil.org/OFL", "http://scripts.sil.org/OFL")

CODEPOINT_SPANS = (
    (0x0020, 0x007E),  # ASCII printable
    (0x00A0, 0x00FF),  # Latin-1 Supplement
    (0x2010, 0x2027),  # General Punctuation (hyphens, dashes, quotes, bullet)
    (0x2030, 0x203E),  # General Punctuation (primes, ellipsis-adjacent)
    (0x20A0, 0x20CF),  # Currency Symbols
    (0x2190, 0x21FF),  # Arrows
    (0x2200, 0x22FF),  # Mathematical Operators
    (0x2500, 0x257F),  # Box Drawing
    (0x2580, 0x259F),  # Block Elements
    (0x25A0, 0x25FF),  # Geometric Shapes
    (0x2713, 0x2718),  # Check / Cross marks
)


def codepoints():
    return [cp for lo, hi in CODEPOINT_SPANS for cp in range(lo, hi + 1)]


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while True:
            chunk = f.read(65536)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def bake(src, out):
    from fontTools import subset
    from fontTools.ttLib import TTFont
    from fontTools.varLib import instancer

    font = TTFont(src)
    font.recalcTimestamp = False
    instancer.instantiateVariableFont(font, AXES, inplace=True)

    name = font["name"]
    for rec in list(name.names):
        if rec.nameID in (1, 16):
            rec.string = "Noto Sans Mono"
        elif rec.nameID in (2, 17):
            rec.string = "Regular"
        elif rec.nameID == 4:
            rec.string = "Noto Sans Mono Regular"
        elif rec.nameID == 6:
            rec.string = "NotoSansMono-Regular"

    opts = subset.Options()
    opts.hinting = False
    opts.layout_features = ["ccmp", "locl"]
    opts.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
    opts.name_languages = ["*"]
    opts.notdef_outline = True
    opts.drop_tables += ["DSIG"]
    sub = subset.Subsetter(options=opts)
    sub.populate(unicodes=codepoints())
    sub.subset(font)
    font.save(out)


def parse_tables(data):
    sig, num = struct.unpack_from(">IH", data, 0)
    assert sig == 0x00010000, f"bad sfnt sig: {sig:#x}"
    tables = {}
    for i in range(num):
        tag, _csum, off, length = struct.unpack_from(">4sIII", data, 12 + 16 * i)
        tables[tag.decode("latin1")] = data[off : off + length]
    return tables


def name_records(name_table):
    _fmt, count, storage = struct.unpack_from(">HHH", name_table, 0)
    out = []
    for i in range(count):
        plat, enc, lang, nid, length, off = struct.unpack_from(">HHHHHH", name_table, 6 + 12 * i)
        raw = name_table[storage + off : storage + off + length]
        if plat == 3 and 1 <= enc <= 10:
            text = raw.decode("utf-16-be")
        else:
            text = raw.decode("latin1")
        out.append((nid, text))
    return out


def selftest():
    if not os.path.exists(OUT):
        raise SystemExit(f"genmonofont: 产物缺失 {OUT}")
    data = open(OUT, "rb").read()
    if len(data) != OUT_BYTES:
        raise SystemExit(f"genmonofont: 大小漂移 {len(data)} != {OUT_BYTES}")
    got_sha = hashlib.sha256(data).hexdigest()
    if got_sha != OUT_SHA256:
        raise SystemExit(f"genmonofont: sha256 漂移 {got_sha} != {OUT_SHA256}")
    tables = parse_tables(data)
    for req in ("head", "hhea", "hmtx", "maxp", "cmap", "loca", "glyf", "name"):
        assert req in tables, f"缺必需表 {req}"
    assert "fvar" not in tables, "静态子集不得残留 fvar 表"
    recs = name_records(tables["name"])
    by_id = {}
    for nid, txt in recs:
        by_id.setdefault(nid, []).append(txt)
    assert "Noto Sans Mono" in by_id.get(1, []), f"族名不符: {by_id.get(1)}"
    assert "NotoSansMono-Regular" in by_id.get(6, []), f"内名不符: {by_id.get(6)}"
    assert any(u in LICENSE_URLS for u in by_id.get(14, [])), f"许可地址不符: {by_id.get(14)}"
    print(f"genmonofont: selftest ok ({len(data)}B, sha256={got_sha[:12]}...)")


def main():
    args = sys.argv[1:]
    if args == ["--selftest"]:
        selftest()
        return
    check = False
    if args and args[0] == "--check":
        check = True
        args = args[1:]
    if len(args) != 1:
        raise SystemExit(__doc__)
    src = args[0]
    src_size = os.path.getsize(src)
    src_sha = sha256_file(src)
    if src_size != SRC_BYTES or src_sha != SRC_SHA256:
        raise SystemExit(f"genmonofont: 字源指纹不符 size={src_size} sha={src_sha}")
    if not check:
        import fontTools
        if fontTools.version != FONTTOOLS_VERSION:
            raise SystemExit(f"genmonofont: fontTools={fontTools.version} != {FONTTOOLS_VERSION}")
        bake(src, OUT)
        selftest()
    else:
        with tempfile.NamedTemporaryFile(suffix=".ttf") as tmp:
            bake(src, tmp.name)
            got = open(tmp.name, "rb").read()
            want = open(OUT, "rb").read()
            if got != want:
                raise SystemExit("genmonofont: --check 字节漂移")
        print("genmonofont: check ok")


if __name__ == "__main__":
    main()
