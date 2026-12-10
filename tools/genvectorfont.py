#!/usr/bin/env python3
"""生成桌面的主字库：思源黑体的子集，改名后写进仓里。

用法：
  python3 tools/genvectorfont.py <SourceHanSansSC-Regular.otf>           # 生成
  python3 tools/genvectorfont.py --check <SourceHanSansSC-Regular.otf>   # 重烘到临时文件，与在册件逐字节比，不写盘
  python3 tools/genvectorfont.py --selftest                              # 在册产物的钉板（零依赖）

字源不入库：adobe-fonts/source-han-sans 的 2.001R 版，`OTF/SimplifiedChinese/SourceHanSansSC-Regular.otf`，
约 17 MB，SIL OFL 1.1，保留字体名「Source」。字节数与 sha256 钉在本文件，对不上就拒。
产物 `user/berry-gfx/fonts/BerrySansSC-Regular.otf` 是字源的**修改版**——子集化并改名，按 OFL
的保留字体名条款不再叫 Source Han Sans。字表、特性与破折号那一条的取舍全文写在 gfx 总体设计
第四节第 4 条（[架构决策](../docs/架构决策.md) #108）：

- 收哪些字：ASCII 0x20 到 0x7E、GB2312 全部 6763 个汉字、《通用规范汉字表》一级字表 3500 字
  （`user/berry-gfx/fonts/cjk3500-frequency.txt`）、GB2312 符号区（含中文标点）、常用全角符号——
  这一份底之上加 Latin-1 补充、拉丁扩展 A、符号区与十二个零散码点（〇、拉丁连字、片假名的长音符）。
- 留哪些特性：请求 `ccmp`、`liga`、`clig`、`kern`、`mark`、`mkmk` 六种，落得下的是前两种加 `kern`；
  不留 `locl`——它把各地区汉字的异体字形整个带进来，体积近乎翻倍。
- 破折号取简体形，只并这一条：U+2014 改指 U+2015（横线）的字形——占满一个字位并居中；
  默认形宽 0.894 em 而且偏低。并进默认字符映射之后再剔掉没人指的默认字形。字源是思源黑体
  简体中文版，汉字的默认形本来就是简体形，`locl` 只挂在西里尔、希腊、拉丁三个文字系统下，
  没有别的区域形可并。
- 去掉提示；`head` 表的时间戳沿用字源的——同输入同字节，在册件的指纹才有意义。
- 改名：族名 Berry Sans SC，内名 BerrySansSC-Regular，CFF 里各字体字典的内名跟着换前缀（源名是
  `SourceHanSansSC-Regular-<分组>`，换的时候连 Regular 一起换，不然会出两个 Regular）；版权、许可两段原样
  保留在字库的 name 表里。name 表的记录是 UTF-16 存的，自检解出来核族名、内名、版权行、许可与保留字体名。

宿主侧要 fontTools（生成与 `--check` 用；`--selftest` 不用）。在册件在 fontTools 4.69.1 上重烘出来逐字节相同：生成只认这一版，
别的版本拒；`--check` 不看版本——换版本先拿它对字节，对得上再改钉子。只在改字源或字表时手工运行，
生成物随源入册，登记在 `tools/rootfs-manifest.toml`（`font/BerrySansSC-Regular.otf`）：svcmgr
第一次拉起图形进程时把它拷进一枚常驻的 VMO，之后每次拉起按只读档映射进进程，物理页全系统一份
（`user/bins/svcmgr/src/fontgift.rs`）。berry-text 的
守卫测试 `font_asset` 读它、钉它的覆盖面。
"""

import hashlib
import os
import struct
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
FONTS = os.path.join(HERE, "..", "user", "berry-gfx", "fonts")
OUT = os.path.join(FONTS, "BerrySansSC-Regular.otf")
FAMILY = "Berry Sans SC"
PS_NAME = "BerrySansSC-Regular"
LEVEL1 = os.path.join(FONTS, "cjk3500-frequency.txt")

# 字源的钉子。
SRC_BYTES = 17_281_372
SRC_SHA256 = "a2125a726118e672952ebc914bdf3e7ef4b8f7c19f56c1044b747a02d107a111"
# 在册产物的钉子（生成器的 report 打印，`--selftest` 对拍）。
OUT_BYTES = 1_668_756
OUT_SHA256 = "dc349fa33173d9d7ededa0f8792726349a4001965a13d5cc8b2146ce1847b678"
# 字体工具的版本钉子：换一版烘出来的字节可能就不一样。在册件的指纹在 4.69.1 上复得出来，别的版本没有验过。
FONTTOOLS_VERSION = "4.69.1"

# 常用全角符号：GB2312 符号区之外、桌面上见得到的。
EXTRA = "，。、；：？！“”‘’（）《》〈〉「」『』【】…—·～"


def spans(*pairs):
    """若干闭区间并成码点列表。"""
    return [cp for lo, hi in pairs for cp in range(lo, hi + 1)]


def base_text():
    """字表的底：ASCII、GB2312 全部汉字、一级字表、GB2312 符号区、常用全角符号。"""

    def gb2312(hi, lo):
        try:
            return bytes([hi, lo]).decode("gb2312")
        except UnicodeDecodeError:
            return ""

    text = "".join(chr(c) for c in range(0x20, 0x7F))
    # 汉字区：B0A1 到 D7F9 是一级字，D8A1 到 F7FE 是二级字。
    text += "".join(gb2312(hi, lo) for hi in range(0xB0, 0xF8) for lo in range(0xA1, 0xFF))
    with open(LEVEL1, encoding="utf-8") as f:
        text += f.read().strip()
    text += "".join(gb2312(hi, lo) for hi in range(0xA1, 0xAA) for lo in range(0xA1, 0xFF))
    text += EXTRA
    return "".join(dict.fromkeys(text))


# 底之外加的码点：Latin-1 补充与拉丁扩展 A；符号区——通用标点、货币符号、字母式符号、罗马数字、
# 箭头、数学算子、带圈数字与几何形状、杂项符号、勾叉；十二个零散码点——〇、拉丁连字 U+FB00 到 FB06、
# 片假名的长音符与重复记号 U+30FC 到 30FF（不在 GB2312 与一级字表里，「二〇二五年」「ラーメン」要用）。
EXTRA_CODEPOINTS = (
    spans((0x00A0, 0x017F), (0x2000, 0x206F), (0x20A0, 0x20CF), (0x2100, 0x214F), (0x2160, 0x217F),
          (0x2190, 0x21FF), (0x2200, 0x22FF), (0x2460, 0x25FF), (0x2600, 0x26FF), (0x2700, 0x27BF))
    + [0x3007] + spans((0xFB00, 0xFB06), (0x30FC, 0x30FF))
)
# 请求的特性：横排常用的六种，不含 locl。
FEATURES = ["ccmp", "liga", "clig", "kern", "mark", "mkmk"]
# 并进默认字符映射的简体区域形：码点 → 取哪个码点的字形。只有破折号。
FOLD = {0x2014: 0x2015}


def options():
    from fontTools import subset

    opts = subset.Options()
    opts.hinting = False
    opts.layout_features = list(FEATURES)
    # name 表留：版权、族名、内名、全名、版本、许可、许可地址——版权与许可是
    # OFL 要求随修改版一起走的。
    opts.name_IDs = [0, 1, 3, 4, 5, 6, 13, 14]
    opts.name_languages = ["*"]
    opts.notdef_outline = True
    opts.drop_tables += ["DSIG"]
    return opts


def fold_glyphs(font):
    """并进默认字符映射的替换：码点 → 目标字形名。顺带核目标形占满一个字位。"""
    cmap = font.getBestCmap()
    fold = {}
    for cp, model in FOLD.items():
        if cp not in cmap or model not in cmap:
            raise SystemExit("genvectorfont: 字源里没有 U+%04X 或 U+%04X" % (cp, model))
        fold[cp] = cmap[model]
        if font["hmtx"][fold[cp]][0] != font["head"].unitsPerEm:
            raise SystemExit("genvectorfont: U+%04X 的字形不占满一个字位，不是要并的那个形" % model)
    return fold


def bake(src, out):
    """取子集、并区域形、剔没人指的字形、改名，写到 out。"""
    from fontTools import subset
    from fontTools.ttLib import TTFont

    font = TTFont(src)
    font.recalcTimestamp = False
    fold = fold_glyphs(font)
    opts = options()
    sub = subset.Subsetter(options=opts)
    sub.populate(text=base_text(), unicodes=EXTRA_CODEPOINTS, glyphs=sorted(set(fold.values())))
    sub.subset(font)
    for table in font["cmap"].tables:
        for cp, glyph in fold.items():
            if cp in table.cmap:
                table.cmap[cp] = glyph
    # 剔掉没人指的字形：只留字符映射指到的字形与排版表的闭包。同一份 TTFont 里连取两遍子集
    # CFF 表会坏，先落盘再重开做第二遍。
    with tempfile.TemporaryDirectory() as tmp:
        first = os.path.join(tmp, "first.otf")
        font.save(first)
        font = TTFont(first)
        font.recalcTimestamp = False
        keep = sorted({glyph for table in font["cmap"].tables for glyph in table.cmap.values()})
        again = subset.Subsetter(options=options())
        again.populate(glyphs=keep)
        again.subset(font)
        rename(font)
        font.save(out)


def rename(font):
    """改族名与内名（保留字体名「Source」不能随修改版走）。"""
    names = font["name"]
    full = "%s %s" % (FAMILY, "Regular")
    new = {1: FAMILY, 3: "%s; BerryOS subset" % PS_NAME, 4: full, 6: PS_NAME}
    for rec in names.names:
        if rec.nameID in new:
            rec.string = new[rec.nameID]
    cff = font["CFF "].cff
    cff.fontNames[0] = PS_NAME
    # CID 字库的字体字典各带一个内名（合并前的各张基础字库的名字）——一样不带保留字体名。
    for fd in cff.topDictIndex[0].FDArray:
        if getattr(fd, "FontName", None):
            fd.FontName = fd.FontName.replace("SourceHanSansSC-Regular", PS_NAME)
    top = cff.topDictIndex[0]
    for key, value in (("FullName", full), ("FamilyName", FAMILY)):
        # 属性与原始字典两处都写：写盘时读哪一处随 fontTools 的版本变，两处一致就都对。
        if key in top.rawDict:
            top.rawDict[key] = value
        if hasattr(top, key):
            setattr(top, key, value)
    # 字库自己的许可声明（name 表零号与十三号）原样保留。


def check_fonttools():
    """生成只认钉住的那一版 fontTools；`--check` 不受这一条管，它自己会比字节。"""
    import fontTools

    if fontTools.version != FONTTOOLS_VERSION:
        raise SystemExit(
            "genvectorfont: fontTools 的版本是 %s，钉的是 %s——换版本先跑 --check，字节对不上别重烘" % (fontTools.version, FONTTOOLS_VERSION)
        )


def check_source(src):
    data = open(src, "rb").read()
    if len(data) != SRC_BYTES or hashlib.sha256(data).hexdigest() != SRC_SHA256:
        raise SystemExit("genvectorfont: 字源与钉住的不符（字节数或 sha256）：%s" % src)


def sha256(path):
    return hashlib.sha256(open(path, "rb").read()).hexdigest()


def name_strings(data, tables):
    """name 表里每条记录：(平台, 语言, 名字号, 解成文字的字符串)。Windows 平台（3）与 Unicode 平台（0）的记录是
    UTF-16 大端，其余按 Roman 逐字节。名字是 UTF-16 存的——拿 ASCII 字节在文件里搜永远搜不到，守卫要解出来查。"""
    off = tables["name"][0]
    count, storage = struct.unpack(">HH", data[off + 2:off + 6])
    out = []
    for i in range(count):
        platform, _encoding, language, name_id, length, offset = struct.unpack(">HHHHHH", data[off + 6 + 12 * i:off + 18 + 12 * i])
        raw = data[off + storage + offset:off + storage + offset + length]
        text = raw.decode("utf-16-be") if platform in (0, 3) else raw.decode("mac-roman")
        out.append((platform, language, name_id, text))
    return out


def report(path):
    data = open(path, "rb").read()
    n = struct.unpack(">H", data[4:6])[0]
    tags = sorted(tag_of(data, i) for i in range(n))
    rel = os.path.relpath(path)
    print("wrote %s: %d bytes, tables %s" % (rel, len(data), " ".join(tags)))
    print("sha256 %s" % hashlib.sha256(data).hexdigest())


def tag_of(data, i):
    """表目录第 i 项的标签（四字节，可能带空格）。"""
    return data[12 + 16 * i:16 + 16 * i].decode("latin1")


def tables_of(path):
    """表目录：标签 → (偏移, 长度)；顺带核越界与签名。"""
    data = open(path, "rb").read()
    if data[:4] != b"OTTO":
        raise SystemExit("genvectorfont: 签名不是 OpenType——%s" % path)
    n = struct.unpack(">H", data[4:6])[0]
    tables = {}
    for i in range(n):
        tag, _checksum, off, length = struct.unpack(">4sIII", data[12 + 16 * i:28 + 16 * i])
        if off + length > len(data):
            raise SystemExit("genvectorfont: 表 %s 越界" % tag)
        tables[tag.decode("latin1")] = (off, length)
    return data, tables


def selftest():
    """在册产物的钉板：字节数、sha256、表目录；name 表解出来核族名、全名、内名、版权行、许可两段与保留字体名；
    CFF 的字体名不带保留字体名。不读字源、不要 fontTools。"""
    data, tables = tables_of(OUT)
    if len(data) != OUT_BYTES or hashlib.sha256(data).hexdigest() != OUT_SHA256:
        raise SystemExit("genvectorfont: 在册的主字库与钉住的不符——重跑生成器或改钉子")
    for need in ("CFF ", "cmap", "GPOS", "GSUB", "head", "hhea", "hmtx", "maxp", "name"):
        if need not in tables:
            raise SystemExit("genvectorfont: 缺表 %s" % need)
    for banned in ("gvar", "fvar", "DSIG"):
        if banned in tables:
            raise SystemExit("genvectorfont: 不该有表 %s" % banned)
    names = name_strings(data, tables)
    if not names:
        raise SystemExit("genvectorfont: name 表是空的")
    # 族名与内名换掉了，全名跟着族名走；版权行与许可两段留着。
    for name_id, want in ((1, FAMILY), (4, FAMILY + " Regular"), (6, PS_NAME)):
        got = sorted({text for (_platform, _language, nid, text) in names if nid == name_id})
        if got != [want]:
            raise SystemExit("genvectorfont: name 表 %d 号该是 %r，实得 %r" % (name_id, want, got))
    copyright = [text for (_platform, _language, nid, text) in names if nid == 0]
    if len(copyright) != 1 or "Adobe" not in copyright[0] or "reserved font name 'source'" not in copyright[0].lower():
        raise SystemExit("genvectorfont: name 表 0 号（版权行）里该留着 Adobe 的版权与保留字体名的说明：%r" % copyright)
    # 许可两段各恰一条，先数条数再看内容。
    license = [text for (_platform, _language, nid, text) in names if nid == 13]
    if len(license) != 1 or "SIL Open Font License" not in license[0]:
        raise SystemExit("genvectorfont: name 表 13 号该恰有一条、留着许可一段：%r" % license)
    url = [text for (_platform, _language, nid, text) in names if nid == 14]
    if len(url) != 1 or "scripts.sil.org/OFL" not in url[0]:
        raise SystemExit("genvectorfont: name 表 14 号该恰有一条、是许可地址：%r" % url)
    # 保留字体名只许出现在版权行里：别的名字一条都不带。CFF 这一头（字体名、各字体字典的内名、族名、全名）是 ASCII。
    for (_platform, _language, nid, text) in names:
        if nid != 0 and ("source han" in text.lower() or "sourcehansans" in text.lower()):
            raise SystemExit("genvectorfont: name 表 %d 号还带着保留字体名：%r" % (nid, text))
    if b"Reserved Font Name 'Source'" not in data:
        raise SystemExit("genvectorfont: CFF 的版权声明（Notice）里该留着保留字体名的说明")
    for banned in (b"SourceHanSansSC", b"Source Han Sans"):
        if banned in data:
            raise SystemExit("genvectorfont: 修改版还在用保留字体名：%r" % banned)
    if (PS_NAME + "-Regular").encode("ascii") in data:
        raise SystemExit("genvectorfont: CFF 的字体名里带着两个 Regular")
    print("genvectorfont selftest: ok (%d bytes, %d tables)" % (len(data), len(tables)))


def check(src):
    """漂移守卫：字源重烘到临时文件，与在册件逐字节比；绝不写盘。"""
    check_source(src)
    with tempfile.TemporaryDirectory() as tmp:
        out = os.path.join(tmp, "BerrySansSC-Regular.otf")
        bake(src, out)
        same = open(out, "rb").read() == open(OUT, "rb").read()
    if not same:
        raise SystemExit("genvectorfont: check FAIL——在册的主字库与字源重烘的结果不符")
    print("genvectorfont: check ok (%d bytes)" % os.path.getsize(OUT))


def main(argv):
    if len(argv) == 2 and argv[1] == "--selftest":
        selftest()
        return 0
    if len(argv) == 3 and argv[1] == "--check":
        check(argv[2])
        return 0
    if len(argv) == 2 and not argv[1].startswith("--"):
        check_source(argv[1])
        check_fonttools()
        bake(argv[1], OUT)
        report(OUT)
        return 0
    print(__doc__.split("\n\n用法：")[1].split("\n\n")[0], file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
