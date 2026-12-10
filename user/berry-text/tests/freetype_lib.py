#!/usr/bin/env python3
"""经 ctypes 直接调本机的 FreeType 动态库——berry-text 参照数据的生成脚本共用。

只用 Homebrew 或系统装的动态库（macOS 上 `brew install freetype`），不进构建、
不进客机。这里的结构体只列到要读的字段为止，偏移照 64 位的 FreeType 接口。
"""

import ctypes
import ctypes.util

v, i32, u32, i64, u16, u8 = ctypes.c_void_p, ctypes.c_int, ctypes.c_uint, ctypes.c_long, ctypes.c_ushort, ctypes.c_ubyte
FT_LOAD_NO_HINTING = 0x2
FT_LOAD_NO_BITMAP = 0x8
FT_LOAD_TARGET_NORMAL = 0x0
FT_RENDER_MODE_NORMAL = 0


class FT_Bitmap(ctypes.Structure):
    _fields_ = [("rows", u32), ("width", u32), ("pitch", i32), ("buffer", v), ("num_grays", u16), ("pixel_mode", u8), ("palette_mode", u8), ("palette", v)]


class FT_Size_Metrics(ctypes.Structure):
    _fields_ = [("x_ppem", u16), ("y_ppem", u16), ("x_scale", i64), ("y_scale", i64), ("ascender", i64), ("descender", i64), ("height", i64), ("max_advance", i64)]


class FT_Generic(ctypes.Structure):
    _fields_ = [("data", v), ("finalizer", v)]


class FT_Glyph_Metrics(ctypes.Structure):
    _fields_ = [(n, i64) for n in ("width", "height", "horiBearingX", "horiBearingY", "horiAdvance", "vertBearingX", "vertBearingY", "vertAdvance")]


class FT_Vector(ctypes.Structure):
    _fields_ = [("x", i64), ("y", i64)]


class FT_GlyphSlotRec(ctypes.Structure):
    _fields_ = [
        ("library", v), ("face", v), ("next", v), ("reserved_type", u32), ("generic", FT_Generic),
        ("metrics", FT_Glyph_Metrics), ("linearHoriAdvance", i64), ("linearVertAdvance", i64),
        ("advance", FT_Vector), ("format", v), ("bitmap", FT_Bitmap), ("bitmap_left", i32), ("bitmap_top", i32),
    ]


class FT_SizeRec(ctypes.Structure):
    _fields_ = [("face", v), ("generic", FT_Generic), ("metrics", FT_Size_Metrics), ("internal", v)]


class FT_BBox(ctypes.Structure):
    _fields_ = [(n, i64) for n in ("xMin", "yMin", "xMax", "yMax")]


class FT_FaceRec(ctypes.Structure):
    """只列到要读的字段为止；偏移照 64 位 ABI。"""

    _fields_ = [
        ("num_faces", i64), ("face_index", i64), ("face_flags", i64), ("style_flags", i64), ("num_glyphs", i64),
        ("family_name", ctypes.c_char_p), ("style_name", ctypes.c_char_p), ("num_fixed_sizes", i32),
        ("available_sizes", v), ("num_charmaps", i32), ("charmaps", v), ("generic", FT_Generic), ("bbox", FT_BBox),
        ("units_per_EM", u16), ("ascender", ctypes.c_short), ("descender", ctypes.c_short), ("height", ctypes.c_short),
        ("max_advance_width", ctypes.c_short), ("max_advance_height", ctypes.c_short), ("underline_position", ctypes.c_short),
        ("underline_thickness", ctypes.c_short), ("glyph", ctypes.POINTER(FT_GlyphSlotRec)), ("size", ctypes.POINTER(FT_SizeRec)),
        ("charmap", v), ("driver", v), ("memory", v), ("stream", v), ("sizes_list_head", FT_Generic), ("autohint", v), ("extensions", v), ("internal", v),
    ]


def library():
    for name in ("libfreetype.6.dylib", "libfreetype.so.6", "libfreetype.dylib", "freetype"):
        try:
            return ctypes.CDLL(name)
        except OSError:
            continue
    path = ctypes.util.find_library("freetype")
    if not path:
        raise SystemExit("找不到 FreeType 动态库：macOS 上 brew install freetype")
    return ctypes.CDLL(path)


def sign(lib):
    table = [
        ("FT_Init_FreeType", i32, [ctypes.POINTER(v)]),
        ("FT_New_Memory_Face", i32, [v, v, i64, i32, ctypes.POINTER(v)]),
        ("FT_Set_Char_Size", i32, [v, i64, i64, u32, u32]),
        ("FT_Get_Char_Index", u32, [v, ctypes.c_ulong]),
        ("FT_Load_Char", i32, [v, ctypes.c_ulong, i32]),
        ("FT_Render_Glyph", i32, [ctypes.POINTER(FT_GlyphSlotRec), u32]),
        ("FT_Done_Face", i32, [v]),
        ("FT_Done_FreeType", i32, [v]),
        ("FT_Library_Version", None, [v, ctypes.POINTER(i32), ctypes.POINTER(i32), ctypes.POINTER(i32)]),
    ]
    fns = {}
    for name, restype, argtypes in table:
        if not hasattr(lib, name):
            continue
        fn = getattr(lib, name)
        fn.restype = restype
        fn.argtypes = argtypes
        fns[name] = fn
    return fns




class Face:
    def __init__(self, path, size_px):
        self.lib = library()
        self.f = sign(self.lib)
        self.ft = v()
        self.check(self.f["FT_Init_FreeType"](ctypes.byref(self.ft)), "初始化")
        with open(path, "rb") as f:
            self.data = f.read()
        self.ft_face = v()
        self.check(self.f["FT_New_Memory_Face"](self.ft, self.data, len(self.data), 0, ctypes.byref(self.ft_face)), "打开字库")
        self.face = ctypes.cast(self.ft_face, ctypes.POINTER(FT_FaceRec)).contents
        self.set_size(size_px)

    def version(self):
        major, minor, patch = i32(0), i32(0), i32(0)
        self.f["FT_Library_Version"](self.ft, ctypes.byref(major), ctypes.byref(minor), ctypes.byref(patch))
        return "%d.%d.%d" % (major.value, minor.value, patch.value)

    def check(self, err, what):
        if err != 0:
            raise SystemExit("FreeType %s 失败：错误码 %d" % (what, err))

    def set_size(self, size_px):
        # 72 dpi 下每 em 的 26.6 定点像素数就是字号。
        self.check(self.f["FT_Set_Char_Size"](self.ft_face, size_px * 64, size_px * 64, 72, 72), "设字号")
        self.size_px = size_px

    def slot(self):
        return self.face.glyph.contents

    def render(self, code):
        """关提示加载并渲染一个字符；返回位图（左、上、宽、高、覆盖率字节）。

        位置以基线左端为原点、向下为正——FreeType 的 `bitmap_top` 是向上的
        正数，这里取负。"""
        self.check(self.f["FT_Load_Char"](self.ft_face, code, FT_LOAD_NO_HINTING | FT_LOAD_NO_BITMAP | FT_LOAD_TARGET_NORMAL), "加载字形")
        if self.slot().format:
            self.check(self.f["FT_Render_Glyph"](self.face.glyph, FT_RENDER_MODE_NORMAL), "渲染字形")
        bm = self.slot().bitmap
        w, h = bm.width, bm.rows
        if not bm.buffer or w == 0 or h == 0:
            return (self.slot().bitmap_left, -self.slot().bitmap_top, w, h, b"")
        raw = ctypes.string_at(bm.buffer, abs(bm.pitch) * h)
        stride = abs(bm.pitch)
        rows = [raw[k * stride:k * stride + w] for k in range(h)]
        if bm.pitch < 0:
            rows.reverse()
        return (self.slot().bitmap_left, -self.slot().bitmap_top, w, h, b"".join(rows))

    def truth(self, code, ss):
        """一个字符在当前字号下的覆盖率真值：`ss` 倍字号渲染后按块取平均。

        返回位图位置（左、上，向下为正）、宽高（当前字号下的像素数）与每像素
        的覆盖率之和（`ss` 乘 `ss` 个采样各 0 到 255）。
        """
        size_px = self.size_px
        left, top, w24, h24, _ = self.render(code)
        self.set_size(size_px * ss)
        (hleft, htop, w, h, cov) = self.render(code)
        self.set_size(size_px)
        # 放大后的位图原点不一定落在块边界上：把它摆进以块为单位、与原位图同位置
        # 同大小的画布里，画布外算零。
        (ox, oy) = (hleft - left * ss, htop - top * ss)
        assert 0 <= ox and 0 <= oy and ox + w <= w24 * ss and oy + h <= h24 * ss, "放大后的位图放不进画布：偏移 (%d, %d) 宽高 (%d, %d) 画布 (%d, %d)" % (ox, oy, w, h, w24 * ss, h24 * ss)
        at = lambda x, y: cov[(y - oy) * w + (x - ox)] if ox <= x < ox + w and oy <= y < oy + h else 0
        sums = [sum(at(x, y) for y in range(by * ss, by * ss + ss) for x in range(bx * ss, bx * ss + ss)) for by in range(h24) for bx in range(w24)]
        return (left, top, w24, h24, sums)

    def has_glyph(self, code):
        """字库的字符映射表里有没有这个码点（FreeType 把没映射的映射到零号）。"""
        return self.f["FT_Get_Char_Index"](self.ft_face, code) != 0

    def advance_units(self, code):
        """推进量（设计单位）：在每 em 一设计单位像素的字号下量。

        量之前把字号设到每 em 一设计单位像素；量完留在那里，连续量很多字符时
        不必来回设。
        """
        self.set_size(self.face.units_per_EM)
        self.check(self.f["FT_Load_Char"](self.ft_face, code, FT_LOAD_NO_HINTING | FT_LOAD_NO_BITMAP | FT_LOAD_TARGET_NORMAL), "加载字形")
        return (self.slot().advance.x + 32) >> 6


