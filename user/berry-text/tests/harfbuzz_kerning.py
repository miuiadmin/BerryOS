#!/usr/bin/env python3
"""用 HarfBuzz 整形一批两两成对的字符，当 berry-text 字距读取（`GPOS` 成对调整
与旧式 `kern` 表）的独立参照。

HarfBuzz 是各平台通用的整形器（Chromium、GTK、鸿蒙的 Skia 底下都是它），
和 berry-text 没有共用一行代码。脚本经 ctypes 直接调本机的 HarfBuzz 动态库
（macOS 上 `brew install harfbuzz`），把每对字符排成一行，行宽减去两个字各自
的推进量就是这一对的字距（设计单位）：

    python3 user/berry-text/tests/harfbuzz_kerning.py <字库> <输出文件> [起始码点 截止码点 | --chars <文本>]

取哪些字符：给起止码点（十六进制）就是那个范围，默认 0x20 到 0xA000；给
`--chars` 就是那段文本里的字符（整份思源黑体这种大字库抽样用）。只收字库
字符映射表里有的字符（问 HarfBuzz 的 `hb_font_get_nominal_glyph`，不走它给
空白、组合字符准备的兜底替换）。整对按 HarfBuzz 自己
猜的文字系统与默认特性来排（字距与连字都开着）；排出来不再是原来那两个字形
的（连字、替换）记成 `s`，对拍时跳过。输出格式：

- `c <码点…>`：有映射的字符（十六进制）；
- `a <推进量…>`：各字符单独排时的推进量（千分之一设计单位）；
- `p <码点一> <码点二> <字距>`：字距不为零的对；没列出的对都是零；
- `s <码点一> <码点二>`：排出来换了字形的对。

没有 HarfBuzz 就没有这个参照，测试在没设 `BERRY_HB_KERN`（兼容旧名 `BERRYOS_HB_KERN`）时跳过。
"""

import ctypes
import ctypes.util
import sys

DEFAULT_LO, DEFAULT_HI = 0x20, 0xA000


class GlyphInfo(ctypes.Structure):
    _fields_ = [("codepoint", ctypes.c_uint32), ("mask", ctypes.c_uint32), ("cluster", ctypes.c_uint32), ("var1", ctypes.c_int32), ("var2", ctypes.c_int32)]


class GlyphPosition(ctypes.Structure):
    _fields_ = [(n, ctypes.c_int32) for n in ("x_advance", "y_advance", "x_offset", "y_offset", "var")]


def library():
    for name in ("libharfbuzz.0.dylib", "libharfbuzz.0.so.6", "libharfbuzz.so.0", "libharfbuzz.so", "harfbuzz"):
        try:
            return ctypes.CDLL(name)
        except OSError:
            continue
    path = ctypes.util.find_library("harfbuzz")
    if not path:
        raise SystemExit("找不到 HarfBuzz 动态库：macOS 上 brew install harfbuzz")
    return ctypes.CDLL(path)


def sign(hb):
    v, i, u32p = ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(ctypes.c_uint32)
    table = [
        ("hb_blob_create", v, [v, ctypes.c_uint32, ctypes.c_int, v, v]),
        ("hb_face_create", v, [v, ctypes.c_uint]),
        ("hb_face_get_upem", ctypes.c_uint32, [v]),
        ("hb_font_create", v, [v]),
        ("hb_font_set_scale", None, [v, i, i]),
        ("hb_font_get_nominal_glyph", ctypes.c_bool, [v, ctypes.c_uint32, ctypes.POINTER(ctypes.c_uint32)]),
        ("hb_buffer_create", v, []),
        ("hb_buffer_add_utf32", ctypes.c_bool, [v, u32p, i, i, i]),
        ("hb_buffer_guess_segment_properties", None, [v]),
        ("hb_shape", None, [v, v, v, ctypes.c_uint32]),
        ("hb_buffer_get_glyph_infos", ctypes.POINTER(GlyphInfo), [v, ctypes.POINTER(ctypes.c_uint32)]),
        ("hb_buffer_get_glyph_positions", ctypes.POINTER(GlyphPosition), [v, ctypes.POINTER(ctypes.c_uint32)]),
        ("hb_buffer_clear_contents", None, [v]),
        ("hb_buffer_reset", None, [v]),
        ("hb_buffer_destroy", None, [v]),
        ("hb_font_destroy", None, [v]),
        ("hb_face_destroy", None, [v]),
        ("hb_blob_destroy", None, [v]),
    ]
    fns = {}
    for name, restype, argtypes in table:
        fn = getattr(hb, name)
        fn.restype = restype
        fn.argtypes = argtypes
        fns[name] = fn
    return fns


class Shaper:
    """一个字库一个整形器：每对字符新开一个缓冲区，互不串扰。"""

    def __init__(self, font_path):
        hb = library()
        self.f = sign(hb)
        with open(font_path, "rb") as f:
            self.data = f.read()
        self.blob = self.f["hb_blob_create"](self.data, len(self.data), 0, None, None)
        self.face = self.f["hb_face_create"](self.blob, 0)
        upem = self.f["hb_face_get_upem"](self.face)
        self.font = self.f["hb_font_create"](self.face)
        # 缩放取每 em 一百万个单位：读数除以一千就是每设计单位的千分之一。
        self.f["hb_font_set_scale"](self.font, upem * 1000, upem * 1000)
        self.buf = self.f["hb_buffer_create"]()

    def nominal_glyph(self, cp):
        """字库字符映射表里的字形号；没有映射返零。"""
        gid = ctypes.c_uint32(0)
        self.f["hb_font_get_nominal_glyph"](self.font, cp, ctypes.byref(gid))
        return gid.value if gid.value != 0xFFFE and gid.value != 0xFFFF else 0

    def shape(self, code_points):
        """排一串字符，返回 [(字形号, 横向推进量), …]（千分之一设计单位）。"""
        f = self.f
        f["hb_buffer_reset"](self.buf)
        units = (ctypes.c_uint32 * len(code_points))(*code_points)
        f["hb_buffer_add_utf32"](self.buf, units, len(code_points), 0, -1)
        f["hb_buffer_guess_segment_properties"](self.buf)
        f["hb_shape"](self.font, self.buf, None, 0)
        n = ctypes.c_uint32(0)
        infos = f["hb_buffer_get_glyph_infos"](self.buf, ctypes.byref(n))
        pos = f["hb_buffer_get_glyph_positions"](self.buf, ctypes.byref(n))
        return [(infos[k].codepoint, pos[k].x_advance) for k in range(n.value)]


def main(argv):
    if len(argv) < 3:
        print(__doc__)
        return 2
    font_path, out_path = argv[1], argv[2]
    if len(argv) == 5 and argv[3] == "--chars":
        wanted = [ord(c) for c in dict.fromkeys(argv[4])]
    elif len(argv) == 5:
        wanted = range(int(argv[3], 16), int(argv[4], 16))
    else:
        wanted = range(DEFAULT_LO, DEFAULT_HI)
    shaper = Shaper(font_path)
    chars, gids, advs = [], [], []
    for cp in wanted:
        gid = shaper.nominal_glyph(cp)
        shaped = shaper.shape([cp])
        if gid and len(shaped) == 1 and shaped[0][0] == gid:
            chars.append(cp)
            gids.append(gid)
            advs.append(shaped[0][1])
    lines = ["c " + " ".join("%04X" % cp for cp in chars), "a " + " ".join(str(a) for a in advs)]
    kerned = substituted = 0
    for i, a in enumerate(chars):
        for j, b in enumerate(chars):
            shaped = shaper.shape([a, b])
            if len(shaped) != 2 or shaped[0][0] != gids[i] or shaped[1][0] != gids[j]:
                lines.append("s %04X %04X" % (a, b))
                substituted += 1
                continue
            kern = shaped[0][1] - advs[i]
            if kern != 0:
                lines.append("p %04X %04X %d" % (a, b, kern))
                kerned += 1
    with open(out_path, "w", encoding="utf-8", newline="\n") as out:
        out.write("\n".join(lines) + "\n")
    print("wrote %s: %d chars, %d kerned pairs, %d substituted pairs" % (out_path, len(chars), kerned, substituted))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
