#!/usr/bin/env python3
"""生成三份回落字库：Noto Sans、Noto Sans Arabic、Noto Sans Hebrew 的静态子集。

用法：
  python3 tools/genfontfallback.py <目录>            # 目录里有下面三份字源，生成
  python3 tools/genfontfallback.py --check <目录>    # 重烘到临时文件，与在册件逐字节比，不写盘
  python3 tools/genfontfallback.py --selftest        # 在册产物的钉板（零依赖）

主字库（思源黑体子集）管汉字、拉丁文与符号；这三份管它不覆盖的文字与字符，按 gfx 总体设计第四节
第 4 条的回落路由逐字取用（[架构决策](../docs/架构决策.md) #108）：

- `NotoSans-Fallback-Regular.ttf`：组合用记号、拉丁扩展各区、国际音标、希腊文与西里尔文（含各自的
  扩展区）、通用标点、货币与字母式符号，加 ASCII 可打印、Latin-1 补充与上下标数字——拉丁文的词
  里有主字库缺的字母时整个词改取这一份，所以它必须自带 ASCII 与 Latin-1。
- `NotoSansArabic-Regular.ttf`：阿拉伯文区块、补充区、扩展 A 区与扩展 B 区（U+0870 到 U+08FF）、
  零宽控制符、表达形式 A 与表达形式 B；整形特性留全——字源里有的位置形（`init`、`medi`、`fina`、
  `isol`）、连写
  （`rlig`、`ccmp`、`liga`、`dlig`）、按语言取形（`locl`）与定位（`kern`、`mark`、`mkmk`）都在。
- `NotoSansHebrew-Regular.ttf`：希伯来文区块与表达形式；连字、字距与依附定位的特性。

三份都从可变字体定格成字重 400、宽度 100 的静态件再取子集（源是 google/fonts 仓 `ofl/` 下的
`NotoSans[wdth,wght].ttf`、`NotoSansArabic[wdth,wght].ttf`、`NotoSansHebrew[wdth,wght].ttf`，SIL OFL 1.1，
没有保留字体名，所以不改名）。字源不入库，字节数与 sha256 钉在本文件，对不上就拒；google/fonts 仓取在提交
8b0a1d0f5983c89bc2b93f1b5fb55f9e252744b5。去掉提示；
定格后 name 表按字重改成 Regular（希伯来文那份可变字体的缺省实例是 Thin，不改名会带着 Thin）；
`head` 表的时间戳沿用字源的——同输入同字节。

宿主侧要 fontTools（生成与 `--check` 用；`--selftest` 不用）。在册件在 fontTools 4.69.1 上重烘出来逐字节相同：生成只认这一版，
别的版本拒；`--check` 不看版本——换版本先拿它对字节，对得上再改钉子。只在换字源或字表时手工运行，生成物
随源入册，登记在 `tools/rootfs-manifest.toml` 与第三方资产清单。berry-text 的守卫测试
`font_fallback` 读它们、钉覆盖面。
"""

import hashlib
import os
import struct
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
FONTS = os.path.join(HERE, "..", "user", "berry-gfx", "fonts")


def spans(*pairs):
    """若干闭区间并成码点列表。"""
    return [cp for lo, hi in pairs for cp in range(lo, hi + 1)]


# 三份字库各一份规格：产物名、字源名、字源的钉子、码点、请求的特性。
LATIN = spans((0x0100, 0x017F), (0x0180, 0x024F), (0x0250, 0x02AF), (0x02B0, 0x02FF), (0x1D00, 0x1D7F),
              (0x2C60, 0x2C7F), (0xA720, 0xA7FF), (0xAB30, 0xAB6F))
SPECS = [
    {
        "out": "NotoSans-Fallback-Regular.ttf",
        "src": "NotoSans[wdth,wght].ttf",
        "src_bytes": 2_049_096,
        "src_sha256": "bfb7bb691513f12e734dc346c03a03f784912432d7e3fa8e56efcf906fe86b3d",
        "family": "Noto Sans",
        "ps_name": "NotoSans-Regular",
        "codepoints": (
            spans((0x0300, 0x036F), (0x1E00, 0x1EFF), (0x0370, 0x03FF), (0x1F00, 0x1FFF), (0x0400, 0x052F),
                  (0x2DE0, 0x2DFF), (0xA640, 0xA69F))
            + LATIN
            + spans((0x2000, 0x206F), (0x20A0, 0x20CF), (0x2100, 0x214F))
            + spans((0x0020, 0x007E), (0x00A0, 0x00FF), (0x2070, 0x209F))
        ),
        "features": ["ccmp", "locl", "liga", "clig", "kern", "mark", "mkmk"],
        "bytes": 292_148,
        "sha256": "a850ae40ddcf17671079fc9417f19925c6fc0b9522a93c500bb37493e6b91ea6",
    },
    {
        "out": "NotoSansArabic-Regular.ttf",
        "src": "NotoSansArabic[wdth,wght].ttf",
        "src_bytes": 844_676,
        "src_sha256": "63111b5b2e074dd48cc67692e0a2726d86ee94c1c37fe8598257b7b4e87e869e",
        "family": "Noto Sans Arabic",
        "ps_name": "NotoSansArabic-Regular",
        "codepoints": spans((0x0600, 0x06FF), (0x0750, 0x077F), (0x0870, 0x08FF), (0x200C, 0x200F),
                            (0xFB50, 0xFDFF), (0xFE70, 0xFEFF)),
        "features": ["ccmp", "locl", "rlig", "calt", "liga", "clig", "init", "medi", "fina", "isol", "mset",
                     "kern", "mark", "mkmk", "curs", "dlig"],
        "bytes": 126_760,
        "sha256": "5451d2666421263e3d994745990f859a9ce6b0e5b8b13c8c1cf147b79c9bd19e",
    },
    {
        "out": "NotoSansHebrew-Regular.ttf",
        "src": "NotoSansHebrew[wdth,wght].ttf",
        "src_bytes": 112_640,
        "src_sha256": "7ef36a2c3593758cdb622e1bdef4f84523e92fbc3ccc667438dd80ff54c2de88",
        "family": "Noto Sans Hebrew",
        "ps_name": "NotoSansHebrew-Regular",
        "codepoints": spans((0x0590, 0x05FF), (0xFB1D, 0xFB4F), (0x200C, 0x200F)),
        "features": ["ccmp", "liga", "clig", "dlig", "kern", "mark", "mkmk"],
        "bytes": 14_604,
        "sha256": "86d699b236b6a6c7312ec3815f6acf9594521867dc3544bdd255d988e9146a24",
    },
]
# 定格的轴：字重 400（Regular）、宽度 100（正常）。
AXES = {"wght": 400, "wdth": 100}
# name 表 14 号（许可地址）认这几个：OFL 的两处官方地址，旧地址的 http 与 https 各算一个。
LICENSE_URLS = ("https://openfontlicense.org", "https://scripts.sil.org/OFL", "http://scripts.sil.org/OFL")
# 字体工具的版本钉子：换一版烘出来的字节可能就不一样。在册件的指纹在 4.69.1 上复得出来，别的版本没有验过。
FONTTOOLS_VERSION = "4.69.1"


def check_fonttools():
    """生成只认钉住的那一版 fontTools；`--check` 不受这一条管，它自己会比字节。"""
    import fontTools

    if fontTools.version != FONTTOOLS_VERSION:
        raise SystemExit(
            "genfontfallback: fontTools 的版本是 %s，钉的是 %s——换版本先跑 --check，字节对不上别重烘" % (fontTools.version, FONTTOOLS_VERSION)
        )


def bake_one(spec, src, out):
    """定格、取子集，写到 out。"""
    from fontTools import subset
    from fontTools.ttLib import TTFont
    from fontTools.varLib import instancer

    data = open(src, "rb").read()
    if len(data) != spec["src_bytes"] or hashlib.sha256(data).hexdigest() != spec["src_sha256"]:
        raise SystemExit("genfontfallback: 字源与钉住的不符（字节数或 sha256）：%s" % src)
    font = instancer.instantiateVariableFont(TTFont(src), AXES, updateFontNames=True)
    font.recalcTimestamp = False
    opts = subset.Options()
    opts.hinting = False
    opts.layout_features = list(spec["features"])
    opts.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
    opts.name_languages = ["*"]
    opts.notdef_outline = True
    # 定格之后轴的表都没有用了：可变轴表、样式属性表、字体库的提示表、数字签名。
    opts.drop_tables += ["DSIG", "STAT", "gasp"]
    sub = subset.Subsetter(options=opts)
    sub.populate(unicodes=spec["codepoints"])
    sub.subset(font)
    if "fvar" in font or "gvar" in font or "STAT" in font:
        raise SystemExit("genfontfallback: 定格之后还留着可变字体的表：%s" % spec["out"])
    font.save(out)


def bake(src_dir, out_dir):
    for spec in SPECS:
        bake_one(spec, os.path.join(src_dir, spec["src"]), os.path.join(out_dir, spec["out"]))


def sha256(path):
    return hashlib.sha256(open(path, "rb").read()).hexdigest()


def report(out_dir):
    for spec in SPECS:
        path = os.path.join(out_dir, spec["out"])
        print("%s: %d bytes, sha256 %s" % (spec["out"], os.path.getsize(path), sha256(path)))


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


def table_dir(path):
    """TrueType 字库的表目录：标签 → (偏移, 长度)；顺带核签名与越界。"""
    data = open(path, "rb").read()
    if data[:4] not in (b"\x00\x01\x00\x00", b"true"):
        raise SystemExit("genfontfallback: 签名不是 TrueType——%s" % path)
    n = struct.unpack(">H", data[4:6])[0]
    tables = {}
    for i in range(n):
        tag, _checksum, off, length = struct.unpack(">4sIII", data[12 + 16 * i:28 + 16 * i])
        if off + length > len(data):
            raise SystemExit("genfontfallback: 表 %s 越界——%s" % (tag, path))
        tables[tag.decode("latin1")] = (off, length)
    return data, tables


def selftest():
    """在册产物的钉板：字节数、sha256、表目录、字重、族名、子族名、全名、内名、版权行与许可两段。
    不读字源、不要 fontTools。"""
    for spec in SPECS:
        path = os.path.join(FONTS, spec["out"])
        data, tables = table_dir(path)
        name = spec["out"]
        if len(data) != spec["bytes"] or hashlib.sha256(data).hexdigest() != spec["sha256"]:
            raise SystemExit("genfontfallback: 在册的 %s 与钉住的不符——重跑生成器或改钉子" % name)
        for need in ("GDEF", "GPOS", "GSUB", "OS/2", "cmap", "glyf", "head", "hhea", "hmtx", "loca", "maxp", "name"):
            if need not in tables:
                raise SystemExit("genfontfallback: %s 缺表 %s" % (name, need))
        for banned in ("fvar", "gvar", "STAT", "cvar", "DSIG", "CFF ", "fpgm", "prep", "cvt "):
            if banned in tables:
                raise SystemExit("genfontfallback: %s 不该有表 %s" % (name, banned))
        # OS/2 的第三个 u16 是字重。
        weight = struct.unpack(">H", data[tables["OS/2"][0] + 4:tables["OS/2"][0] + 6])[0]
        if weight != 400:
            raise SystemExit("genfontfallback: %s 的字重是 %d，该是 400" % (name, weight))
        family, ps_name = spec["family"], spec["ps_name"]
        for text in (family, ps_name):
            if text.encode("utf-16-be") not in data:
                raise SystemExit("genfontfallback: %s 的 name 表里找不到 %s" % (name, text))
        # name 表：族名、子族名、全名与内名对得上，版权行与许可两段各恰一条，哪一条记录都不带保留字体名。
        names = name_strings(data, tables)
        # 子族名与全名跟着字重走：希伯来文那份字源的缺省实例是 Thin，定格之后靠生成器改名——只核族名
        # 与内名的话，哪天改名那一步漏了，带着 Thin 的字库照样过。
        for name_id, want in ((1, family), (2, "Regular"), (4, family + " Regular"), (6, ps_name)):
            got = sorted({text for (_platform, _language, nid, text) in names if nid == name_id})
            if got != [want]:
                raise SystemExit("genfontfallback: %s 的 name 表 %d 号该是 %r，实得 %r" % (name, name_id, want, got))
        for (_platform, _language, nid, text) in names:
            if "thin" in text.lower():
                raise SystemExit("genfontfallback: %s 的 name 表 %d 号里留着 Thin：%r（定格之后的改名漏了？）" % (name, nid, text))
            if "reserved font name" in text.lower():
                raise SystemExit("genfontfallback: %s 的 name 表 %d 号里出现保留字体名：%r（字源换了？）" % (name, nid, text))
        copyright = [text for (_platform, _language, nid, text) in names if nid == 0]
        if len(copyright) != 1 or "The Noto Project Authors" not in copyright[0]:
            raise SystemExit("genfontfallback: %s 的 name 表 0 号（版权行）不对：%r" % (name, copyright))
        # 许可两段各恰一条，先数条数再看内容——只写「有一条含 OFL」的存在性数不出多出来的记录，许可地址
        # 还得是官方地址之一。
        license = [text for (_platform, _language, nid, text) in names if nid == 13]
        if len(license) != 1 or "SIL Open Font License" not in license[0]:
            raise SystemExit("genfontfallback: %s 的 name 表 13 号该恰有一条、是 SIL OFL 的许可一段：%r" % (name, license))
        url = [text for (_platform, _language, nid, text) in names if nid == 14]
        if len(url) != 1 or url[0] not in LICENSE_URLS:
            raise SystemExit("genfontfallback: %s 的 name 表 14 号该恰有一条、是 OFL 的官方地址之一：%r" % (name, url))
    total =sum(os.path.getsize(os.path.join(FONTS, spec["out"])) for spec in SPECS)
    print("genfontfallback selftest: ok (%d fonts, %d bytes)" % (len(SPECS), total))


def check(src_dir):
    """漂移守卫：字源重烘到临时目录，与在册件逐字节比；绝不写盘。"""
    with tempfile.TemporaryDirectory() as tmp:
        bake(src_dir, tmp)
        for spec in SPECS:
            fresh = open(os.path.join(tmp, spec["out"]), "rb").read()
            kept = open(os.path.join(FONTS, spec["out"]), "rb").read()
            if fresh != kept:
                raise SystemExit("genfontfallback: check FAIL——在册的 %s 与字源重烘的结果不符" % spec["out"])
    print("genfontfallback: check ok (%d fonts)" % len(SPECS))


def main(argv):
    if len(argv) == 2 and argv[1] == "--selftest":
        selftest()
        return 0
    if len(argv) == 3 and argv[1] == "--check":
        check(argv[2])
        return 0
    if len(argv) == 2 and not argv[1].startswith("--"):
        check_fonttools()
        bake(argv[1], FONTS)
        report(FONTS)
        return 0
    print(__doc__.split("\n\n用法：")[1].split("\n\n")[0], file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
