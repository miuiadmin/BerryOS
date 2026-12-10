#!/usr/bin/env python3
"""生成 berry-text 的推进量参照数据（tests/data/freetype-advances.txt）。

宿主上借本机的 FreeType 动态库当独立参照（封装在 `tests/freetype_lib.py`，不进
构建、不进客机）。重生成：

    python3 user/berry-text/tests/gen_freetype_advances.py

口径：仓里两份字库（桌面子集、仓内自带的 Orbitron）各取全部映射到的字符，
字符映射走 FreeType 自己的，推进量在「每 em 的设计单位数」那么大的字号下关
提示量——一像素即一设计单位，没有取整损失。消费它的测试不依赖任何外部库，
进常规的宿主测试。
"""

import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.dont_write_bytecode = True  # 不在测试目录里留缓存
sys.path.insert(0, HERE)

from freetype_lib import Face  # noqa: E402

FONTS = [
    os.path.join(HERE, "..", "..", "berry-gfx", "fonts", "NotoSansCJKsc-Regular-Desktop-ZH.otf"),
    os.path.join(HERE, "..", "..", "..", "tools", "berry", "web", "novnc", "app", "styles", "Orbitron700.ttf"),
]
OUT = os.path.join(HERE, "data", "freetype-advances.txt")
# 扫哪些码点：基本多文种平面的前半（拉丁、符号、假名、汉字）。
SCAN = range(0x20, 0xA000)


def main():
    lines = ["# berry-text 的推进量参照数据：由 user/berry-text/tests/gen_freetype_advances.py 生成，勿手改。"]
    total = 0
    for font_path in FONTS:
        face = Face(font_path, 24)
        lines.append("# freetype %s" % face.version())
        lines.append("font %s upem %d glyphs %d" % (os.path.basename(font_path), face.face.units_per_EM, face.face.num_glyphs))
        mapped = []
        for cp in SCAN:
            if not face.has_glyph(cp):
                continue
            mapped.append((cp, face.advance_units(cp)))
        for cp, adv in sorted(mapped):
            lines.append("ch %04X adv %d" % (cp, adv))
        total += len(mapped)
        print("%s: %d 个字符" % (os.path.basename(font_path), len(mapped)))
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    print("wrote %s: %d chars" % (os.path.relpath(OUT), total))


if __name__ == "__main__":
    sys.exit(main())
