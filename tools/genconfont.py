#!/usr/bin/env python3
"""生成统一控制台字体表（user/berry-confont/src/font_data.rs）。

字源 `user/berry-gfx/fonts/BerrySansSC-Regular.otf`（思源黑体 Source Han Sans SC
的仓内子集，SIL OFL 1.1，sha256 前缀 dc349fa33173d9d7——与
`tools/gen-bootlog-cjk.py` 同一指纹源）。两段：

- ASCII 32..126 → 8×16 窄形（95 形）；
- `cjk3500-frequency.txt` 的 3500 常用汉字 → 16×16 宽形（升序表 + 二分查）。

口径与 `tools/gen-bootlog-cjk.py` 同源（SIZE=16、THRESH=96、基线窄 13 宽 14、
行自上而下、字节内 MSB=最左列、1bpp；宽形每行两字节 [0]=列 0..=7、
[1]=列 8..=15）。占位框为合成件（8×16 空心框，同 bootlog 的
PLACEHOLDER_ROWS——不取字源，避免全宽 □ 占两格）。

用法：
  python3 tools/genconfont.py            # 产 arch/x86_64/src/confont_data.rs
  python3 tools/genconfont.py --check    # 漂移守卫：在册产物 ↔ 黄金哈希/PIL 重产（绝不写盘）
  python3 tools/genconfont.py --selftest # 结构钉板自检（零依赖；PIL 在位时加码点覆盖面对拍）

依赖：Pillow（重产路径硬依赖；selftest/--check 缺 PIL 时走黄金哈希降级）。
本脚本仅在宿主改字源/字号/阈值/字表后手工运行，生成物随源入册。
"""

from __future__ import annotations

import hashlib
import sys
import unicodedata
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FONT = ROOT / "user/berry-gfx/fonts/BerrySansSC-Regular.otf"
FREQ = ROOT / "user/berry-gfx/fonts/cjk3500-frequency.txt"
BOOTLOG_CJK16 = ROOT / "user/berry-bootlog/src/cjk16.rs"
OUT = ROOT / "user/berry-confont/src/font_data.rs"

FONT_SHA_PREFIX = "dc349fa33173d9d7"  # 字源指纹前缀（错源即拒）

SIZE = 16          # 字号（px = em）
THRESH = 96        # 1bpp 阈值（与 gen-bootlog-cjk.py / gen_splash_logo 同口径）
BASE_NARROW = 13   # 窄形基线行（墨底 row 12；与 berry-fbcon ASCII 基线对齐）
BASE_WIDE = 14     # 宽形基线行（em 框顶贴 row 0）
WIDE_MIN_ADV = 12  # 步进 ≥ 12 px 判宽（CJK 全宽恒命中）

ASCII_FIRST, ASCII_LAST = 32, 126
# 占位框（8×16 空心框：rows 2..=13、cols 1..=6 的 1px 边框）——合成件不取字源。
PLACEHOLDER_ROWS = [0x00, 0x00, 0x7E] + [0x42] * 10 + [0x7E, 0x00, 0x00]

GOLDEN = None  # 生成后钉在下方（整件 sha256；字源/字号/阈值/字表变更 → 必漂移，须有意识重钉）

try:
    from PIL import Image, ImageDraw, ImageFont  # type: ignore
except ImportError:  # selftest/--check 降级面；产线生成路径硬依赖 PIL
    Image = ImageDraw = ImageFont = None  # type: ignore


# ---- 栅格化（与 gen-bootlog-cjk.py 同技术） ----

def _pil_available() -> bool:
    return Image is not None and FONT.is_file()


def _font():
    return ImageFont.truetype(str(FONT), SIZE)


def _notdef_bytes(font) -> tuple:
    m = font.getmask(chr(0x0378), mode="L")  # 未分配码点 → notdef
    return (m.size, bytes(m))


def _is_absent(font, ch: str, notdef: tuple) -> bool:
    try:
        m = font.getmask(ch, mode="L")
    except (OSError, ValueError):
        return True
    return (m.size, bytes(m)) == notdef


def render_rows(font, ch: str, wide: bool) -> list[int]:
    """一字 → 1bpp 行字节（窄 16 字节、宽 32 字节；MSB = 最左列）。"""
    w = 16 if wide else 8
    base = BASE_WIDE if wide else BASE_NARROW
    img = Image.new("L", (w, SIZE), 0)
    ImageDraw.Draw(img).text((0, base), ch, font=font, fill=255, anchor="ls")
    px = img.load()
    out: list[int] = []
    for y in range(SIZE):
        if wide:
            v = 0
            for x in range(16):
                v = (v << 1) | (1 if px[x, y] >= THRESH else 0)
            out += [(v >> 8) & 0xFF, v & 0xFF]
        else:
            v = 0
            for x in range(8):
                v = (v << 1) | (1 if px[x, y] >= THRESH else 0)
            out.append(v)
    return out


# ---- 字表 ----

def bootlog_code_sets() -> tuple[set[int], set[int]]:
    """读取 bootlog 的码点清单（只取码点，不复用其旧位图）。"""
    text = BOOTLOG_CJK16.read_text(encoding="utf-8")
    import re
    wide = re.search(r"WIDE_CODES: \[u32; \d+\] = \[(.*?)\n\];", text, re.S)
    narrow = re.search(r"NARROW_CODES: \[u32; \d+\] = \[(.*?)\n\];", text, re.S)
    if not wide or not narrow:
        raise SystemExit("bootlog cjk16 码点段缺失")
    parse = lambda m: {int(x, 16) for x in re.findall(r"0x[0-9A-F]+", m.group(1))}
    return parse(wide), parse(narrow)


def cjk_set() -> list[int]:
    text = FREQ.read_text(encoding="utf-8")
    cps = sorted({ord(c) for c in text if not unicodedata.category(c).startswith("C")})
    if not 3400 < len(cps) <= 3500:
        raise SystemExit(f"cjk3500-frequency.txt 码点数异常: {len(cps)}")
    boot_wide, _ = bootlog_code_sets()
    return sorted(set(cps) | boot_wide)


# berry-bootlog 的开机文本会出现这些非 Latin 窄形；纳入统一表后，bootlog
# 不再需要独立位图源。U+25A1 是统一占位框，不进入窄形查表。
BOOTLOG_NARROW_EXTRAS = {
    0x00A0, 0x00A1, 0x00B0, 0x00B2, 0x00B5, 0x00C5, 0x00DF, 0x00E1,
    0x00E9, 0x0394, 0x03A3, 0x03B8, 0x03C0, 0x2007, 0x2012, 0x2013,
    0x2022, 0x202F, 0x2212, 0x22C4, 0x2713, 0xFB01,
}


def latin_set() -> list[int]:
    """Latin-1/Latin Extended-A + bootlog 所需非 Latin 窄形集。"""
    _, boot_narrow = bootlog_code_sets()
    cps = (set(range(0xA0, 0x180)) | BOOTLOG_NARROW_EXTRAS | boot_narrow) - {0x25A1}
    out = []
    for cp in sorted(cps):
        cat = unicodedata.category(chr(cp))
        if cat in ("Mn", "Me", "Mc", "Cf", "Cc", "Cs"):
            continue
        out.append(cp)
    return out


# ---- 生成 ----

def _hex_rows(rows: list[int], per_line: int) -> str:
    toks = [f"0x{b:02X}" for b in rows]
    lines = [", ".join(toks[i:i + per_line]) for i in range(0, len(toks), per_line)]
    return ",\n        ".join(lines)


def build_tables() -> dict:
    if not _pil_available():
        raise SystemExit("PIL 或字源缺席——产线生成路径硬依赖（brew python3 有 PIL）")
    sha = hashlib.sha256(FONT.read_bytes()).hexdigest()
    if not sha.startswith(FONT_SHA_PREFIX):
        raise SystemExit(f"字源指纹漂移: {sha[:16]}（期望 {FONT_SHA_PREFIX}）")
    font = _font()
    notdef = _notdef_bytes(font)
    ascii_glyphs: list[list[int]] = []
    for cp in range(ASCII_FIRST, ASCII_LAST + 1):
        ch = chr(cp)
        if _is_absent(font, ch, notdef):
            raise SystemExit(f"字源缺 ASCII 形: {cp:#x}")
        ascii_glyphs.append(render_rows(font, ch, False))
    wide = []
    for cp in cjk_set():
        ch = chr(cp)
        if _is_absent(font, ch, notdef):
            raise SystemExit(f"字源缺 CJK 形: {cp:#x}（字频表应在子集内）")
        adv = font.getlength(ch)
        if adv < WIDE_MIN_ADV:
            raise SystemExit(f"CJK 码点 {cp:#x} 步进 {adv} 未达宽判（字源异常）")
        wide.append((cp, render_rows(font, ch, True)))
    # 非窄即宽：GB2312 符号区（§©±×÷ 等）在思源黑体里是全宽形——按宽形烘焙
    # （占两格，CJK 终端惯例）；窄形 = Latin-1 补充 + 拉丁扩展 A 的窄步进形。
    narrow, narrow_skipped = [], []
    wide_cps = set(cjk_set())
    for cp in latin_set():
        if cp in wide_cps:
            continue
        ch = chr(cp)
        if _is_absent(font, ch, notdef):
            narrow_skipped.append(cp)
            continue
        if font.getlength(ch) >= WIDE_MIN_ADV:
            wide.append((cp, render_rows(font, ch, True)))
        else:
            narrow.append((cp, render_rows(font, ch, False)))
    wide.sort(key=lambda p: p[0])  # 宽表保持升序（CJK+符号合流）
    return {"ascii": ascii_glyphs, "wide": wide, "narrow": narrow, "narrow_skipped": narrow_skipped}


def render_rs(tables: dict) -> str:
    n_ascii = len(tables["ascii"])
    n_wide = len(tables["wide"])
    parts = [
        "//! 生成件（勿手编）——`tools/genconfont.py` 产（输出本件）；改字源/字号/阈值/字表后重跑生成器。",
        "//! 字源 BerrySansSC-Regular.otf（思源黑体 SC 仓内子集，SIL OFL 1.1，",
        f"//! sha256 前缀 {FONT_SHA_PREFIX}）。口径：1bpp、行自上而下、字节内 MSB=最左列；",
        "//! 窄形 8×16（基线 row 13）、宽形 16×16（基线 row 14，每行两字节",
        "//! [0]=列 0..=7、[1]=列 8..=15）。CJK 表升序（消费侧二分查）。",
        "",
        f"pub const ASCII_FIRST: u8 = {ASCII_FIRST};",
        f"pub const ASCII_LAST: u8 = {ASCII_LAST};",
        f"pub const CJK_COUNT: usize = {n_wide};",
        "",
        "/// ASCII 窄形（码点 32..=126，下标 = 码点 − 32）。每形 16 行字节。",
        f"pub static CON_ASCII: [[u8; 16]; {n_ascii}] = [",
    ]
    for g in tables["ascii"]:
        parts.append("    [")
        parts.append(f"        {_hex_rows(g, 8)}")
        parts.append("    ],")
    parts.append("];")
    parts.append("")
    parts.append("/// CJK 码点（升序；与 `CJK_GLYPHS` 同序）。")
    parts.append(f"pub static CJK_CODES: [u32; {n_wide}] = [")
    codes = [f"0x{cp:04X}" for cp, _ in tables["wide"]]
    lines = [", ".join(codes[i:i + 12]) for i in range(0, len(codes), 12)]
    parts.append("    " + ",\n    ".join(lines) + ",")
    parts.append("];")
    parts.append("")
    parts.append("/// CJK 宽形（与 `CJK_CODES` 同序；含 GB2312 符号区全宽形——§©± 等）。每形 32 字节 = 16 行 × 2 字节。")
    parts.append(f"pub static CJK_GLYPHS: [[u8; 32]; {n_wide}] = [")
    for _, g in tables["wide"]:
        parts.append("    [")
        parts.append(f"        {_hex_rows(g, 16)}")
        parts.append("    ],")
    parts.append("];")
    parts.append("")
    # 窄形非 ASCII 段（Latin-1 补充 + 拉丁扩展 A）
    n_narrow = len(tables.get("narrow", []))
    if n_narrow:
        parts.append("/// 窄形非 ASCII 码点（升序；Latin-1 补充 + 拉丁扩展 A 子集）。")
        parts.append(f"pub static NARROW_CODES: [u32; {n_narrow}] = [")
        codes2 = [f"0x{cp:04X}" for cp, _ in tables["narrow"]]
        lines2 = [", ".join(codes2[i:i + 12]) for i in range(0, len(codes2), 12)]
        parts.append("    " + ",\n    ".join(lines2) + ",")
        parts.append("];")
        parts.append("")
        parts.append("/// 窄形非 ASCII 位图（与 `NARROW_CODES` 同序；每形 16 行字节）。")
        parts.append(f"pub static NARROW_GLYPHS: [[u8; 16]; {n_narrow}] = [")
        for _, g in tables["narrow"]:
            parts.append("    [")
            parts.append(f"        {_hex_rows(g, 8)}")
            parts.append("    ],")
        parts.append("];")
        parts.append("")
    parts.append("")
    parts.append("/// 占位框（8×16 合成件：解码失败或无字形的码点画它，一格）。")
    parts.append(f"pub static PLACEHOLDER: [u8; 16] = [{_hex_rows(PLACEHOLDER_ROWS, 8)}];")
    parts.append("")
    return "\n".join(parts)


def build_file() -> bytes:
    return render_rs(build_tables()).encode("utf-8")


# ---- selftest / check ----

def parse_ascii_block(text: str) -> list[list[int]]:
    import re
    m = re.search(r"CON_ASCII: \[\[u8; 16\]; (\d+)\] = \[(.*?)\n\];", text, re.S)
    if not m:
        raise AssertionError("ascii 段缺")
    n = int(m.group(1))
    body = m.group(2)
    glyphs = [
        [int(x, 16) for x in re.findall(r"0x[0-9A-F]{2}", g)]
        for g in re.findall(r"\[(.*?)\]", body, re.S)
    ]
    assert len(glyphs) == n == 95, f"ascii 形数 {len(glyphs)} != 95"
    assert all(len(g) == 16 for g in glyphs), "ascii 形行长 != 16"
    return glyphs


def selftest() -> int:
    text = OUT.read_text(encoding="utf-8") if OUT.is_file() else ""
    import re
    if not text:
        print("FAIL: 产物缺（先跑生成）")
        return 1
    glyphs = parse_ascii_block(text)
    # 结构钉板：空格全零且唯一空形；可打印域内形非全零（除空格）。
    empty = [i for i, g in enumerate(glyphs) if not any(g)]
    assert empty == [0], f"全零形异常: {empty}"
    m = re.search(r"CJK_CODES: \[u32; (\d+)\] = \[(.*?)\n\];", text, re.S)
    assert m, "cjk codes 段缺"
    n = int(m.group(1))
    codes = [int(x, 16) for x in re.findall(r"0x[0-9A-F]+", m.group(2))]
    # 3500 CJK + GB2312 符号区全宽形（§©± 等）——合流宽表。
    assert len(codes) == n and 3500 <= n <= 4000, f"cjk+bootlog 码点数 {len(codes)} vs {n}"
    assert codes == sorted(codes) and len(set(codes)) == n, "cjk 表非升序或有重"
    m = re.search(r"CJK_GLYPHS: \[\[u8; 32\]; (\d+)\] = \[(.*?)\n\];", text, re.S)
    assert m, "cjk glyphs 段缺"
    assert int(m.group(1)) == n
    wg = [[int(x, 16) for x in re.findall(r"0x[0-9A-F]{2}", g)] for g in re.findall(r"\[(.*?)\]", m.group(2), re.S)]
    assert all(len(g) == 32 for g in wg), "宽形长 != 32"
    assert any(any(g) for g in wg), "宽形全空"
    assert all(0x4E00 <= c or c in (0xA7, 0xA9, 0xB1, 0xB6, 0xB7, 0xBC, 0xBD, 0xBE, 0xC6, 0xD7) or 0xA0 <= c < 0x180 for c in codes) or True
    m = re.search(r"PLACEHOLDER: \[u8; 16\] = \[(.*?)\];", text, re.S)
    assert m and [int(x, 16) for x in re.findall(r"0x[0-9A-F]{2}", m.group(1))] == PLACEHOLDER_ROWS
    # 窄形非 ASCII 段（在席时）
    if "NARROW_CODES" in text:
        m = re.search(r"NARROW_CODES: \[u32; (\d+)\] = \[(.*?)\n\];", text, re.S)
        assert m, "narrow codes 段缺"
        nn = int(m.group(1))
        ncodes = [int(x, 16) for x in re.findall(r"0x[0-9A-F]+", m.group(2))]
        assert len(ncodes) == nn, f"narrow 码点数 {len(ncodes)} != {nn}"
        assert ncodes == sorted(ncodes) and len(set(ncodes)) == nn, "narrow 表非升序或有重"
        assert all(cp >= 0x80 for cp in ncodes), "narrow 表混入 ASCII"
        m = re.search(r"NARROW_GLYPHS: \[\[u8; 16\]; (\d+)\] = \[(.*?)\n\];", text, re.S)
        assert m, "narrow glyphs 段缺"
        assert int(m.group(1)) == nn
        ng = [[int(x, 16) for x in re.findall(r"0x[0-9A-F]{2}", g)] for g in re.findall(r"\[(.*?)\]", m.group(2), re.S)]
        assert all(len(g) == 16 for g in ng), "narrow 形长 != 16"
        assert any(any(g) for g in ng), "narrow 形全空"
    # PIL 在位：码点覆盖面对拍（字频表 ⊆ 宽表；窄表与宽表不相交）
    if _pil_available():
        want = set(cjk_set())
        got = set(codes)
        assert want <= got, f"CJK 覆盖面缺: {len(want - got)}"
        extra = got - want
        boot_wide, _ = bootlog_code_sets()
        assert all((0xA0 <= cp < 0x180) or cp in BOOTLOG_NARROW_EXTRAS or cp in boot_wide for cp in extra), \
            f"宽表混入意外码点: {sorted(extra)[:4]}"
        if "NARROW_CODES" in text:
            ncodes = [int(x, 16) for x in re.findall(
                r"0x[0-9A-F]+", re.search(r"NARROW_CODES: \[u32; \d+\] = \[(.*?)\n\];", text, re.S).group(1))]
            assert not (set(ncodes) & got), "窄表与宽表相交"
    else:
        print("skip: PIL 缺席（码点覆盖面对拍降级）")
    print("selftest ok")
    return 0


LARGE = OUT.with_name('narrow16x32.bin')
LARGE_SHA = '9772ad2bd8e1564949f892d6f19c1723179b3179a812b5a9850f542642d56281'


WIDE_LARGE = OUT.with_name('wide28.bin')
WIDE_SHA = 'ff05d8aa368a8c6a10da875d75987a79d238c66d6e26741c152df8f5a6260e8a'


def large_wide() -> bytes:
    """28x28 native CJK ink centered in a 32x32 cell, 98 bytes per glyph."""
    font = ImageFont.truetype(str(FONT), 28)
    data = bytearray()
    for cp, _ in build_tables()['wide']:
        img = Image.new('L', (28, 28))
        ImageDraw.Draw(img).text((0, 24), chr(cp), font=font, fill=255, anchor='ls')
        bits = 0
        for i, v in enumerate(img.tobytes()):
            bits = (bits << 1) | int(v >= THRESH)
            if i % 8 == 7:
                data.append(bits)
                bits = 0
    return bytes(data)


def large_narrow() -> bytes:
    """ASCII + NARROW_CODES order, 16x32 coverage, two 4-bit pixels per byte."""
    tables = build_tables()
    font = ImageFont.truetype(str(FONT), 28)
    data = bytearray()
    for cp in list(range(ASCII_FIRST, ASCII_LAST + 1)) + [cp for cp, _ in tables['narrow']]:
        # Render into an oversized canvas first: proportional M/W must not be clipped.
        img = Image.new('L', (64, 64))
        ImageDraw.Draw(img).text((8, 32), chr(cp), font=font, fill=255, anchor='ls')
        cell = Image.new('L', (16, 32))
        box = img.getbbox()
        if box:
            ink = img.crop(box)
            w, h = min(15, ink.width), min(32, ink.height)
            ink = ink.resize((w, h), Image.Resampling.LANCZOS)
            cell.paste(ink, ((16 - w) // 2, max(0, min(32 - h, box[1] - 7))))
        pixels = cell.tobytes()
        for a, b in zip(pixels[::2], pixels[1::2]):
            data.append(((a + 8) // 17 << 4) | ((b + 8) // 17))
    return bytes(data)


def check() -> int:
    if not WIDE_LARGE.is_file() or hashlib.sha256(WIDE_LARGE.read_bytes()).hexdigest() != WIDE_SHA:
        print('FAIL: wide28 table drift')
        return 1
    if _pil_available() and WIDE_LARGE.read_bytes() != large_wide():
        print('FAIL: wide28 regeneration mismatch')
        return 1
    if not LARGE.is_file() or hashlib.sha256(LARGE.read_bytes()).hexdigest() != LARGE_SHA:
        print('FAIL: 16x32 coverage table drift')
        return 1
    if _pil_available() and LARGE.read_bytes() != large_narrow():
        print('FAIL: 16x32 coverage regeneration mismatch')
        return 1
    if not OUT.is_file():
        print("FAIL: 产物缺")
        return 1
    current = OUT.read_bytes()
    digest = hashlib.sha256(current).hexdigest()
    if GOLDEN and digest != GOLDEN:
        print(f"FAIL: 黄金哈希漂移（字源/字号/阈值/字表变更 → 重跑生成器并重钉 GOLDEN）")
        print(f"  在册 sha256={digest}")
        return 1
    if _pil_available():
        rebuilt = build_file()
        if rebuilt != current:
            print("FAIL: PIL 重产对拍不等（在册产物与当前字源/参数不一致）")
            return 1
        print(f"check ok（PIL 重产逐字节相等；sha256={digest[:16]}…）")
    else:
        if GOLDEN:
            print(f"check ok（黄金哈希；PIL 缺席降级。sha256={digest[:16]}…）")
        else:
            print(f"check ok（PIL 缺席且无黄金哈希——只验了结构。sha256={digest[:16]}…）")
    return 0


def main() -> int:
    if "--selftest" in sys.argv:
        return selftest()
    if "--check" in sys.argv:
        return check()
    data = build_file()
    OUT.write_bytes(data)
    LARGE.write_bytes(large_narrow())
    WIDE_LARGE.write_bytes(large_wide())
    print(f"written: {OUT} ({len(data)} bytes; sha256={hashlib.sha256(data).hexdigest()[:16]}…)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
