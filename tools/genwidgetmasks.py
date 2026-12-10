#!/usr/bin/env python3
"""生成控件符号蒙版（`user/berry-ui/src/widget_masks.rs`）：复选框的环与勾、单选钮的环。

三枚 24×24 的八位覆盖率蒙版（行主序、每像素一字节），由纯几何经 16×16 超采样算出——
零外部依赖，任何宿主重产逐字节相同。界面库画 Check 与 Radio 时经 `FillMask` 用主题色着墨。
每枚出三个密度档：×1（24×24，无后缀）、×2（48×48，后缀 `_X2`）、×3（72×72，后缀
`_X3`）——高档是同一套几何按倍数放大后再超采样，不是把 24×24 的表最近邻放大（那样
过渡像素会成 2×2 / 3×3 的小方块）。

- CHECK_RING：圆角方环，外沿 24×24、圆角 5、环厚 2（复选框未选中）。
- CHECK_MARK：勾，两段圆头折线，线宽 3（复选框选中，画在主色圆角底上）。
- RADIO_RING：圆环，外径 24、环厚 2（单选钮）。

用法：
  python3 tools/genwidgetmasks.py             # 重产
  python3 tools/genwidgetmasks.py --selftest  # 结构钉板 + 语义钉 + 黄金哈希 + 重产对拍 + 拒面
"""
from __future__ import annotations

import hashlib
from pathlib import Path
import re
import sys

REPO = Path(__file__).resolve().parent.parent
OUT = REPO / "user/berry-ui/src/widget_masks.rs"
S = 24          # 蒙版边长（像素）——Check 与 Radio 的内在尺寸
SUB = 16        # 每边子样本数（16×16 = 256 级）

# —— 几何（×1 档的像素坐标，像素 (x, y) 覆盖 [x, x+1) × [y, y+1)；×k 档把全部
#    坐标与尺寸乘 k）——

CHECK_HALF, CHECK_RADIUS, RING_T = 12.0, 5.0, 2.0
MARK_PTS = [(6.0, 12.5), (10.0, 16.5), (17.5, 7.5)]
MARK_HALF_W = 1.5
RADIO_R = 12.0

# 密度档：(后缀, 倍数)
TIERS = [("", 1), ("_X2", 2), ("_X3", 3)]


def in_round_rect(px: float, py: float, half: float, r: float, k: int = 1) -> bool:
    """点是否在中心 (12k, 12k) 的圆角方形内（带符号距离 ≤ 0）。"""
    c = 12.0 * k
    qx = abs(px - c) - (half - r)
    qy = abs(py - c) - (half - r)
    if qx > 0 and qy > 0:
        return (qx * qx + qy * qy) ** 0.5 <= r
    return max(qx, qy) <= r


def in_disc(px: float, py: float, radius: float, k: int = 1) -> bool:
    c = 12.0 * k
    return (px - c) ** 2 + (py - c) ** 2 <= radius * radius


def in_segment(px: float, py: float, a: tuple, b: tuple, half_w: float) -> bool:
    """点到线段 ab 的距离 ≤ half_w（圆头）。"""
    ax, ay = a
    bx, by = b
    vx, vy = bx - ax, by - ay
    l2 = vx * vx + vy * vy
    t = 0.0 if l2 == 0 else max(0.0, min(1.0, ((px - ax) * vx + (py - ay) * vy) / l2))
    dx, dy = px - (ax + t * vx), py - (ay + t * vy)
    return dx * dx + dy * dy <= half_w * half_w


def in_check_ring(px: float, py: float, k: int = 1) -> bool:
    return in_round_rect(px, py, CHECK_HALF * k, CHECK_RADIUS * k, k) and not in_round_rect(
        px, py, (CHECK_HALF - RING_T) * k, (CHECK_RADIUS - RING_T) * k, k
    )


def in_check_mark(px: float, py: float, k: int = 1) -> bool:
    pts = [(x * k, y * k) for x, y in MARK_PTS]
    return any(in_segment(px, py, pts[i], pts[i + 1], MARK_HALF_W * k) for i in range(len(pts) - 1))


def in_radio_ring(px: float, py: float, k: int = 1) -> bool:
    return in_disc(px, py, RADIO_R * k, k) and not in_disc(px, py, (RADIO_R - RING_T) * k, k)


def raster(inside, k: int = 1) -> bytes:
    """超采样覆盖率：像素内 256 个子样本点落在形内的比例。`k` = 密度档的倍数。"""
    out = bytearray()
    side = S * k
    step = 1.0 / SUB
    for y in range(side):
        for x in range(side):
            n = 0
            for j in range(SUB):
                py = y + (j + 0.5) * step
                for i in range(SUB):
                    if inside(x + (i + 0.5) * step, py, k):
                        n += 1
            out.append((n * 255 + SUB * SUB // 2) // (SUB * SUB))
    return bytes(out)


MASKS = [  # (名字, 判定函数, 说明——尺寸是 ×1 档的像素 = vp)
    ("CHECK_RING", in_check_ring, "复选框的环（圆角方环：外沿 24×24、圆角 5、环厚 2）"),
    ("CHECK_MARK", in_check_mark, "勾（两段圆头折线，线宽 3）"),
    ("RADIO_RING", in_radio_ring, "单选钮的环（外径 24、环厚 2）"),
]


def tier_name(name: str, suffix: str) -> str:
    return name + suffix


def build() -> str:
    lines = [
        "//! 由 tools/genwidgetmasks.py 生成——勿手改。",
        "//! 控件符号蒙版：复选框的环与勾、单选钮的环——八位覆盖率（行主序、每像素一字节），",
        "//! 界面库画 Check 与 Radio 时经 `FillMask` 用主题色着墨。几何与超采样在生成器里。",
        "//! 每枚三个密度档：无后缀 = 24×24（密度 1）、`_X2` = 48×48、`_X3` = 72×72——高档是",
        "//! 同一套几何放大后再超采样。",
        "",
        "/// 控件符号蒙版的边长（像素）——Check 与 Radio 在密度 1 的内在尺寸。",
        f"pub const WIDGET_MASK_PX: u32 = {S};",
        "",
    ]
    for name, _, doc in MASKS:
        for suffix, k in TIERS:
            rows = raster(dict((n, f) for n, f, _ in MASKS)[name], k)
            n = S * k
            tier = "" if k == 1 else f"（密度 {k} 档：边长 {n}）"
            lines += [f"/// {doc}{tier}。", f"pub const {tier_name(name, suffix)}: [u8; {n * n}] = ["]
            for i in range(0, len(rows), 24):
                lines.append("    " + ", ".join("0x%02X" % v for v in rows[i:i + 24]) + ",")
            lines += ["];", ""]
    return "\n".join(lines)


# ---- selftest ----

# 黄金哈希：解码后像素字节的 sha256——几何或超采样语义任何变更必漂移，此时重产后
# **有意识** 更新本表。
GOLDEN_SHA256 = {
    "CHECK_RING": "38d92bc98aec7bfa027f0ad681a914c93c2d97c621fba94c59ebcbea528b6049",
    "CHECK_MARK": "39928292c2c8c9cad57eed698a30c2934762d94ac075635b3eac668998a0d2b1",
    "RADIO_RING": "751040529257c861ac6431e830e9b92224ce2ec5acc12fd575106eb7538ce8cb",
    "CHECK_RING_X2": "9ef7f1e5470d23ee46e783faa9963626e9f1fa03cf2a626e92408bcf239c5ae4",
    "CHECK_RING_X3": "fe5af47307cecdc91fe2e778eb063df37c22713089069301398bf2bfba5a99ef",
    "CHECK_MARK_X2": "90001057d2e3034446c64ea8d9a9c58b0177895021ab4f9add85bf8dc25b987b",
    "CHECK_MARK_X3": "7a6ccec8d0e4469a6b8383e8b5bd4a082652831eaa0f1fedb20df193f28c1cd5",
    "RADIO_RING_X2": "2c4f04d876b4e565af91a165b0a8edcd095f727118c59f38a9fde75f10caf909",
    "RADIO_RING_X3": "08c5db5feb29043341a5450b79e9fc3b6fbe48130112ee7bcb02d0e59c430f59",
}
_TOKEN = re.compile(r"^0x[0-9A-F]{2}$")


def parse(text: str) -> dict:
    """在册产物严格解析：类型钉 + 坏 token 即抛。"""
    if "由 tools/genwidgetmasks.py 生成" not in text:
        raise ValueError("生成器头注缺席（勿手改在册产物）")
    if f"pub const WIDGET_MASK_PX: u32 = {S};" not in text:
        raise ValueError("边长头钉漂移")
    out = {}
    for name, _, _ in MASKS:
        for suffix, k in TIERS:
            full = tier_name(name, suffix)
            n = S * k
            m = re.search(r"pub const %s: \[u8; (\d+)\] = \[\n(.*?)\n\];" % full, text, re.S)
            if m is None:
                raise ValueError("%s 数组缺席" % full)
            if int(m.group(1)) != n * n:
                raise ValueError("%s 类型钉漂移: %s != %d" % (full, m.group(1), n * n))
            toks = [t.strip() for line in m.group(2).split("\n") for t in line.rstrip(",").split(",")]
            if any(not _TOKEN.match(t) for t in toks):
                raise ValueError("%s 坏 token 形" % full)
            rows = bytes(int(t, 16) for t in toks)
            if len(rows) != n * n:
                raise ValueError("%s 像素数 %d != %d" % (full, len(rows), n * n))
            out[full] = rows
    return out


def at(rows: bytes, x: int, y: int, k: int = 1) -> int:
    return rows[y * S * k + x]


def check(name: str, rows: bytes, k: int = 1) -> None:
    """一枚蒙版的语义钉（纯函数——自检与拒面共用）。`k` = 密度档的倍数，坐标同倍。"""
    n = S * k
    assert max(rows) == 255, "%s 最大覆盖率不是 255（形没画满）" % name
    edge = sum(1 for v in rows if 0 < v < 255)
    assert edge > 0, "%s 没有过渡像素（抗锯齿丢了）" % name
    for (x, y) in ((0, 0), (n - 1, 0), (0, n - 1), (n - 1, n - 1)):
        assert at(rows, x, y, k) == 0, "%s 角 (%d,%d) 不透明" % (name, x, y)
    if name == "CHECK_RING":
        assert at(rows, 12 * k, 12 * k, k) == 0, "复选框环的芯不透明"
        assert at(rows, 12 * k, 0, k) == 255 and at(rows, 0, 12 * k, k) == 255, "复选框环的上沿/左沿不满"
        assert at(rows, 12 * k, 2 * k, k) == 0 and at(rows, 2 * k, 12 * k, k) == 0, "复选框环厚超过 2"
    elif name == "CHECK_MARK":
        assert at(rows, 10 * k, 16 * k, k) == 255, "勾的折角不满"
        assert at(rows, 3 * k, 3 * k, k) == 0 and at(rows, 12 * k, 3 * k, k) == 0 and at(rows, 18 * k, 18 * k, k) == 0, "勾不该到的地方有墨"
    elif name == "RADIO_RING":
        assert at(rows, 12 * k, 12 * k, k) == 0, "单选钮环的芯不透明"
        # 圆环最顶上的像素 (12k,0) 外缘是弧、只有部分覆盖；正下方的 (12k,k) 整像素在环带里。
        assert at(rows, 12 * k, k, k) == 255 and at(rows, k, 12 * k, k) == 255, "单选钮环的上沿/左沿不满"
        assert at(rows, 12 * k, 3 * k, k) == 0, "单选钮环厚超过 2"


def selftest() -> int:
    art = OUT.read_text(encoding="utf-8")
    masks = parse(art)
    total = 0
    for name, inside, _ in MASKS:
        for suffix, k in TIERS:
            full = tier_name(name, suffix)
            rows = masks[full]
            check(name, rows, k)
            got = hashlib.sha256(rows).hexdigest()
            assert got == GOLDEN_SHA256[full], (
                "%s 黄金哈希漂移 %s…（几何或超采样语义分叉）——重产: python3 tools/genwidgetmasks.py，"
                "有意识核对后更新 GOLDEN_SHA256" % (full, got[:12])
            )
            assert rows == raster(inside, k), "%s 重产对拍 FAIL——重产: python3 tools/genwidgetmasks.py" % full
            total += 1
    # 拒面：契约检查本身拒绝二值化、角上有墨、芯被填实。
    ring = masks["CHECK_RING"]
    cases = [
        (bytes(255 if v >= 128 else 0 for v in ring), ("没有过渡像素",)),
        (bytes([255] + list(ring[1:])), ("角 (0,0) 不透明",)),
        (bytes(list(ring[:12 * S + 12]) + [255] + list(ring[12 * S + 13:])), ("芯不透明",)),
    ]
    for mutated, words in cases:
        try:
            check("CHECK_RING", mutated)
        except AssertionError as e:
            assert any(w in str(e) for w in words), "拒面靠别的条款兜了: %s" % e
        else:
            raise AssertionError("像素拒面失守: %s" % (words,))
    print(
        "genwidgetmasks: selftest ok (%d 张蒙版（三枚 × 密度 1/2/3 档）结构钉板 + 语义钉（满墨/过渡像素/"
        "四角透明/环芯/勾位）+ 黄金哈希 ×%d + 重产对拍 ×%d + 像素拒面 3）" % (total, total, total)
    )
    return 0


def main() -> int:
    if len(sys.argv) > 1 and sys.argv[1] == "--selftest":
        return selftest()
    OUT.write_text(build(), encoding="utf-8")
    print(f"genwidgetmasks: {OUT} ({OUT.stat().st_size}B)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
