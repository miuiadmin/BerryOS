#!/usr/bin/env python3
"""生成 berry-text 的 FreeType 参照数据（tests/data/freetype-golden.txt）。

宿主上借本机的 FreeType 动态库当独立参照（封装在 `tests/freetype_lib.py`，不进
构建、不进客机）。重生成：

    python3 user/berry-text/tests/gen_freetype_golden.py

量三样东西：

- 推进量：字号取每 em 的设计单位数，一像素即一设计单位，没有取整损失；
- 字形光栅的真值：同一个字形在 16 倍字号（384 像素）下关提示渲染成八位
  灰度，再按 16 乘 16 的块取平均——FreeType 的灰度光栅器在曲线上按弦切分，
  字号放大 16 倍，弦与曲线的偏差折回 24 像素字号就小了 16 倍，这个降采样
  结果比它直接在 24 像素下渲染的更接近真值；记位置（相对基线左端，向下为
  正）、宽高与每像素的覆盖率之和（0 到 65280，即 256 个采样的覆盖率相加）；
- 全局度量：FreeType 报给上层的上升部、下降部与行高（设计单位）。

Pillow 自带的 FreeType 渲染时开着提示，当不了无提示几何的参照，所以不用它。
字形取仓里桌面字库子集的全部字符，抽样字符另存整张位图；脚本收尾时把
FreeType 直接在 24 像素下渲染的结果与真值的平均偏差印出来备查。
"""

import base64
import os
import struct
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.dont_write_bytecode = True  # 不在测试目录里留缓存
sys.path.insert(0, HERE)

from freetype_lib import Face  # noqa: E402

FONT = os.path.join(HERE, "..", "..", "berry-gfx", "fonts", "NotoSansCJKsc-Regular-Desktop-ZH.otf")
OUT = os.path.join(HERE, "data", "freetype-golden.txt")
SIZE_PX = 24
# 真值的过采样倍数。
SS = 16
# 抽样：拉丁的大小写、两轮字母、符号，加桌面子集里的几个汉字。
SAMPLE = "AageW@&8?Ry文图器库信"
# 扫哪些码点：基本多文种平面的前半（拉丁、符号、假名、汉字）。
SCAN = range(0x20, 0xA000)


def main():
    face = Face(FONT, SIZE_PX)
    lines = [
        "# berry-text 的 FreeType 参照数据：由 user/berry-text/tests/gen_freetype_golden.py 生成，勿手改。",
        "# freetype %s" % face.version(),
        "font %s upem %d glyphs %d" % (os.path.basename(FONT), face.face.units_per_EM, face.face.num_glyphs),
        "metrics ascender %d descender %d height %d" % (face.face.ascender, face.face.descender, face.face.height),
        "size %d" % SIZE_PX,
    ]
    n = sampled = 0
    errors = []
    for cp in SCAN:
        if not face.has_glyph(cp):
            continue
        adv = face.advance_units(cp)
        n += 1
        lines.append("ch %04X adv %d" % (cp, adv))
        if chr(cp) not in SAMPLE:
            continue
        face.set_size(SIZE_PX)
        left, top, w, h, truth = face.truth(cp, SS)
        assert w and h, "抽样字符 U+%04X 没有墨" % cp
        raw = b"".join(struct.pack(">H", v) for v in truth)
        lines.append("ref %04X %d %d %d %d %s" % (cp, left, top, w, h, base64.b64encode(raw).decode("ascii")))
        direct = face.render(cp)[4]
        errors.append(sum(abs(d * SS * SS - t) for d, t in zip(direct, truth)) / SS / SS / max(1, len(truth)))
        sampled += 1
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    print("wrote %s: %d chars, %d sampled" % (os.path.relpath(OUT), n, sampled))
    print("FreeType 直接在 24 像素下渲染，与真值的平均偏差：最大 %.2f 级、平均 %.2f 级" % (max(errors), sum(errors) / len(errors)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
