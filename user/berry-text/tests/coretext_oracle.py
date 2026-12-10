#!/usr/bin/env python3
"""用 macOS 的 CoreText 导出字库轮廓，当 berry-text 字库读取面的独立参照。

CoreText 自带一套字库解析器，和 berry-text 的实现没有共用一行代码。脚本把
每个字形的轮廓按字体设计单位（千分之一单位取整）写成一份文本，交给
`tests/coretext_outline.rs` 对拍：

    python3 user/berry-text/tests/coretext_oracle.py <字库> <输出文件> [--all | --stride N | 码点…]

取哪些字形：`--all` 是全部；`--stride N` 是字形号是 N 的倍数的那些（整份
思源黑体六万多字形，抽样用）；给十六进制码点就是那些字符；都不给是仓里
桌面子集的那批字符（见 `SAMPLE`）。没有 macOS 就没有这个参照，测试在没设
`BERRY_CT_DUMP`（兼容旧名 `BERRYOS_CT_DUMP`）时跳过。

输出格式：首行 `upem <数> glyphs <数>`；其后每行一个字形
`g <字形号> <推进量> <动词数> <动词…>`，数字都是千分之一设计单位；动词是
`m x y`、`l x y`、`q cx cy x y`、`c c1x c1y c2x c2y x y`、`z`（闭合），y 轴向上。
"""

import ctypes
import sys

SAMPLE = "".join(chr(c) for c in range(0x20, 0x7F)) + "件信器图库录息文机浏相置览讯设通"


class CGPoint(ctypes.Structure):
    _fields_ = [("x", ctypes.c_double), ("y", ctypes.c_double)]


class CGSize(ctypes.Structure):
    _fields_ = [("width", ctypes.c_double), ("height", ctypes.c_double)]


class CGPathElement(ctypes.Structure):
    _fields_ = [("type", ctypes.c_int), ("points", ctypes.POINTER(CGPoint))]


CALLBACK = ctypes.CFUNCTYPE(None, ctypes.c_void_p, ctypes.POINTER(CGPathElement))
# CGPathElementType：0 移动、1 直线、2 二次曲线、3 三次曲线、4 闭合。
N_POINTS = {0: 1, 1: 1, 2: 2, 3: 3, 4: 0}
VERB = {0: "m", 1: "l", 2: "q", 3: "c", 4: "z"}


def framework(name):
    return ctypes.CDLL("/System/Library/Frameworks/%s.framework/%s" % (name, name))


def sign(lib, name, restype, argtypes):
    fn = getattr(lib, name)
    fn.restype = restype
    fn.argtypes = argtypes
    return fn


def libraries():
    """三个框架，函数签名登记好：CoreFoundation、CoreGraphics、CoreText。"""
    v, d, i32, i64 = ctypes.c_void_p, ctypes.c_double, ctypes.c_int, ctypes.c_long
    u16p = ctypes.POINTER(ctypes.c_uint16)
    cf, cg, ct = framework("CoreFoundation"), framework("CoreGraphics"), framework("CoreText")
    sign(cf, "CFDataCreate", v, [v, ctypes.c_char_p, i64])
    sign(cf, "CFRelease", None, [v])
    sign(cg, "CGDataProviderCreateWithCFData", v, [v])
    sign(cg, "CGFontCreateWithDataProvider", v, [v])
    sign(cg, "CGFontGetUnitsPerEm", i32, [v])
    sign(cg, "CGPathApply", None, [v, v, CALLBACK])
    sign(ct, "CTFontCreateWithGraphicsFont", v, [v, d, v, v])
    sign(ct, "CTFontGetGlyphCount", i64, [v])
    sign(ct, "CTFontGetGlyphsForCharacters", ctypes.c_bool, [v, u16p, u16p, i64])
    sign(ct, "CTFontCreatePathForGlyph", v, [v, ctypes.c_uint16, v])
    sign(ct, "CTFontGetAdvancesForGlyphs", d, [v, i32, u16p, ctypes.POINTER(CGSize), i64])
    return cf, cg, ct


def milli(v):
    """设计单位 → 千分之一单位取整。"""
    return int(round(v * 1000))


def outline(cg, path):
    """把一条 CGPath 展开成动词文本。"""
    out = []

    def visit(_info, element):
        e = element.contents
        if e.type not in VERB:
            raise RuntimeError("CoreText 给了本脚本没见过的路径元素类型 %d" % e.type)
        nums = []
        for k in range(N_POINTS[e.type]):
            nums.append(milli(e.points[k].x))
            nums.append(milli(e.points[k].y))
        out.append(" ".join([VERB[e.type]] + [str(n) for n in nums]))

    cg.CGPathApply(path, None, CALLBACK(visit))
    return " ".join(out), len(out)


def glyph_line(cf, cg, ct, font, gid):
    (glyph, advance) = (ctypes.c_uint16(gid), CGSize(0.0, 0.0))
    ct.CTFontGetAdvancesForGlyphs(font, 0, ctypes.byref(glyph), ctypes.byref(advance), 1)
    path = ct.CTFontCreatePathForGlyph(font, gid, None)
    if not path:
        return "g %d %d 0" % (gid, milli(advance.width))
    try:
        text, count = outline(cg, path)
    finally:
        cf.CFRelease(path)
    return "g %d %d %d %s" % (gid, milli(advance.width), count, text)


def main(argv):
    if len(argv) < 3:
        print(__doc__)
        return 2
    font_path, out_path = argv[1], argv[2]
    selection = argv[3:]
    cf, cg, ct = libraries()
    with open(font_path, "rb") as f:
        data = f.read()
    cf_data = cf.CFDataCreate(None, data, len(data))
    provider = cg.CGDataProviderCreateWithCFData(cf_data)
    graphic = cg.CGFontCreateWithDataProvider(provider)
    if not graphic:
        print("CoreGraphics 不认这份字库", file=sys.stderr)
        return 1
    upem = cg.CGFontGetUnitsPerEm(graphic)
    font = ct.CTFontCreateWithGraphicsFont(graphic, float(upem), None, None)
    count = ct.CTFontGetGlyphCount(font)
    if not selection:
        code_points = [ord(c) for c in SAMPLE]
    elif selection == ["--all"] or (len(selection) == 2 and selection[0] == "--stride"):
        code_points = None
    else:
        code_points = [int(s, 16) for s in selection]
    with open(out_path, "w", encoding="utf-8", newline="\n") as out:
        out.write("upem %d glyphs %d\n" % (upem, count))
        n = 0
        if code_points is None:
            stride = int(selection[1]) if selection[:1] == ["--stride"] else 1
            gids = range(0, count, stride)
        else:
            # 码点 → 字形号走 CoreText 自己的字符映射；映射不到的是零号。
            units = (ctypes.c_uint16 * len(code_points))(*code_points)
            glyphs = (ctypes.c_uint16 * len(code_points))()
            ct.CTFontGetGlyphsForCharacters(font, units, glyphs, len(code_points))
            gids = [g for g in glyphs]
        for gid in gids:
            out.write(glyph_line(cf, cg, ct, font, gid) + "\n")
            n += 1
    for ref in (font, graphic, provider, cf_data):
        cf.CFRelease(ref)
    print("wrote %s: upem %d, glyphs %d, dumped %d" % (out_path, upem, count, n))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
