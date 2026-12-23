#!/usr/bin/env python3
"""gen-bootlog-cjk.py — 开机滚日志非 ASCII 字形子集生成器（user/berry-bootlog/src/cjk16.rs 的源）。

    python3 tools/gen-bootlog-cjk.py             # 产线生成（写 user/berry-bootlog/src/cjk16.rs，须在仓根跑）
    python3 tools/gen-bootlog-cjk.py --check     # 漂移守卫：在册产物 ↔ 黄金哈希/PIL 重产（绝不写盘）
    python3 tools/gen-bootlog-cjk.py --selftest  # 门禁自检（挂 just test-host）

开机滚日志文字面（berry-bootlog，契约 §8）要把串口镜像里的非 ASCII 行画出来
（`vblk: 分区表解析 bad MBR signature`、HEXYL 框线、devmgr 的 `→ ✓`）。本件从仓里
的思源黑体字库栅格化一份 1bpp 子集：

- 码点集合 = kernel/ user/ drivers/ 下 .rs 字串字面量（含原样字串与字符字面量，
  注释不计；crate 直属的 tests/ 目录不扫——那是宿主集成测试，上不了开机日志；src 内的测试模块与
  别处叫 tests 的目录照扫）
  里的非 ASCII 码点，并上「开机窗实测码点」里扫不到的那部分（HEXYL 的
  制表符与 `• ⋄ ✓` 住在 hexyl-plain.bin 这种 include_bytes! 的二进制件里）；去组合符
  （Mn/Me/Mc）与格式符（Cf）、控制符（Cc），去字库缺形（渲染结果与 .notdef 同者）。
- 宽窄按字源在 16 px 的步进定：步进 ≥ 12 px 判宽（16×16，占两格），否则窄
  （8×16）。思源黑体里 `× — → ‰` 与制表符都是全宽形，所以它们占两格——与
  East Asian Width 的「A」不同，以字源为准才不裁形。
- 基线：窄形落 row 13（墨底在 row 12，与 berry-fbcon 的 ASCII 基线对齐）；
  宽形落 row 14（em 框顶贴 row 0，汉字墨区占 rows 0..=13）。
- 位序：行自上而下；字节内 MSB = 最左列（与 berry-fbcon 的 glyph 对偶）；宽形
  每行两字节（[0] = 列 0..=7，[1] = 列 8..=15）。
- 占位框 U+25A1 恒入窄表，位图由本件合成（8×16 空心框）不取字源——字源的 □
  是全宽 16 px，占两格违背「解码失败或无字形的码点一个码点一格」。仓内子集缺形的
  `• ⋄ ✓` 同样由本件合成 8×16 窄形（见 SYNTH_NARROW）。

依赖：Pillow（brew python3）。改字源/字号/阈值或增删字串字面量后重跑生成器。

自检面（a-3 U4 纪律，gen_splash_logo/genhdfont 同族）：
- 结构律零依赖（re 解析在册产物）：两表码点数组长度 ↔ 位图数组长度互锁、
  每形字节数（窄 16 / 宽 32）与 hex 形态钉板、常量行形漂即红。
- 升序律：两表各自严格升序；两表互斥。
- 合成律：占位框 U+25A1 与字源缺形的 • ⋄ ✓ 恒在窄表，位图逐字节等于本件常量，
  PLACEHOLDER_IDX 指占位框。
- 开机窗律：cloud-serial-20261129-2150.log 开机窗（BERRYBOOT ok 到 LAUNCH ok）
  实测的 51 个非 ASCII 码点全在表（硬编码于 BOOT_WINDOW_CPS，来源见其注）。
- 黄金哈希：整件 sha256（字源/字号/阈值/扫描集合变更 → 必漂移，有意识重钉）。
- PIL 重产对拍（PIL 与字源在位才跑；缺席打 skip 不 FAIL——CI 面降级，黄金哈希
  兜底）：emit(build()) ↔ 在册产物逐字节恒等。
- 扫描律（在临时树上量，不碰在册产物）：同一个目录里排在后面的 .rs 不挡前面的、没有 .rs 的目录
  不拿别的目录的文件顶数、只有 crate 直属的 tests/ 不下（别处叫 tests 的目录照扫）、不是 .rs 的不读。
- 突变红分支：乱序/削形/篡改一字节/删开机窗码点 四突变各咬对应律。
"""
from __future__ import annotations

import hashlib
import os
import re
import sys
import unicodedata
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ART = ROOT / "user" / "berry-bootlog" / "src" / "cjk16.rs"
FONT_REL = "user/berry-gfx/fonts/BerrySansSC-Regular.otf"
FONT = ROOT / FONT_REL
SCAN_DIRS = ("kernel", "user", "drivers")
# crate 直属的 tests/ 目录不扫（2026-11-30）：那是 Cargo 的集成测试目录（宿主测试），上不了开机日志；
# 扫进去只会让别的线在测试里写一句中文就得重钉在册产物。src 内的测试模块照扫（过含无害）；不挂在
# crate 下、却叫 tests 的目录也照扫（见 scan_tree 的剪枝）。
SKIP_DIRS = {"target", "cargo-target", ".git", "node_modules", "tests"}

SIZE = 16          # 字号（px = em）
THRESH = 96        # 1bpp 阈值（与 gen_splash_logo 同口径）
WIDE_MIN_ADV = 12  # 步进 ≥ 12 px 判宽
BASE_NARROW = 13   # 窄形基线行（墨底 row 12 = fbcon ASCII 基线）
BASE_WIDE = 14     # 宽形基线行（em 框顶贴 row 0）
PLACEHOLDER_CP = 0x25A1  # 占位框 □
# 占位框位图由本件合成（8×16 空心框：rows 2..=13、cols 1..=6 的 1 px 边框），
# 不取字源——思源黑体的 □ 是全宽 16 px，占两格就违背「一个码点一格」；
# 行序自上而下、MSB = 最左列，与窄形同形制。
PLACEHOLDER_ROWS = [0x00, 0x00, 0x7E] + [0x42] * 10 + [0x7E, 0x00, 0x00]
# 开机窗里有、但仓内思源黑体子集（GB2312 加 3500 字加 GB2312 符号区）缺形的码点，
# 由本件合成 8×16 窄形（只出现在 HEXYL 自检输出与 devmgr 行，画得认得出即可）：
# U+2022 •（实心点，rows 7..=10）、U+22C4 ⋄（空心菱，rows 6..=10）、
# U+2713 ✓（对勾，rows 3..=8）。
BULLET_ROWS = [0x00] * 7 + [0x3C, 0x7E, 0x7E, 0x3C] + [0x00] * 5
DIAMOND_ROWS = [0x00] * 6 + [0x18, 0x24, 0x42, 0x24, 0x18] + [0x00] * 5
CHECK_ROWS = [0x00] * 3 + [0x06, 0x0C, 0x18, 0x38, 0x70, 0xE0] + [0x00] * 7
SYNTH_NARROW = {
    PLACEHOLDER_CP: PLACEHOLDER_ROWS,
    0x2022: BULLET_ROWS,
    0x22C4: DIAMOND_ROWS,
    0x2713: CHECK_ROWS,
}
NOTDEF_PROBE = 0x0378    # 未分配码点，用来取 .notdef 的渲染做缺形判据

# 开机窗实测码点（审计包 ev/cloud-serial-20261129-2150.log，BERRYBOOT ok 之后到
# LAUNCH ok 含，224 行里 24 行含非 ASCII，去重 51 个）——恒入表：其中制表符与
# `• ⋄ ✓` 住在 user/bins/svcmgr/src/hexyl-plain.bin（include_bytes! 的二进制件）
# 一类非 .rs 字面量的地方，扫源码看不见，但开机窗回放不许出占位框。
BOOT_WINDOW_CPS = (
    "×—•‰→⋄─│┊┌┐└┘┬┴✓"
    "一分务区发域安属常应快态按探整无时服析桌次止段测照盘窗答表解重静面（）"
)

# 黄金哈希（2026-11-30 首钉；同日开机双模式收口时重钉——剥自检后树上的字串集合变了；
# 同日开机双模式并上私密开发线时再钉——对方线新增的字串字面量进了扫描集合。
# 同日字体图标线再钉——扫描跳过 tests/ 目录、产物头注不再记扫描文件数。
# 同日字体图标线再钉——scan_tree 读文件的那一段原先写在文件循环外面，每个目录只读排在最后的一份 .rs；
#   修好之后 416 份全扫，原始码点 881 到 1345（成表 20 窄 + 1244 宽）。
# 同日多核存量红清偿刀再钉——内核的门控舰队起法与 PTCHURN 臂新增的字串字面量里多了「舰」一个码点
#   （原始码点 1346，成表 20 窄 + 1245 宽）。
# 本机 PIL 12.3 重产逐字节恒等）。
# 2026-12-01 开机面走满才揭幕那一刀重钉——阶段词表 LOADER_FRAME0 的含义串去掉「徽标 Blt 完」
#   （装载器不再把徽标 Blt 上固件的可见面），显示服务一条测试的断言消息带进「揭」。
# 同日并上私密开发线 33107dbe5 之后重钉——两批的字串集合并在一起重产：去「徽」、进「揭」与「舰」，
#   成表 20 窄 + 1245 宽（原始码点 1346）。
# 2026-12-05 多核基建与异构核调度第一刀重钉——能量模型表的域数上限 2→4、每域频点 4→16，内核自检与
#   选核测试的断言消息带进约六十个码点（成表 20 窄 + 1247 宽，原始码点 1348）。
# 2026-12-06 开机演示绑表前留底、解表时还原那一刀重钉——内核自检样本 PV3-7 三形的标签带进「甲」「乙」「丙」
#   三个码点（成表 20 窄 + 1250 宽，原始码点 1351）。
# 2026-12-06 合龙门补账重钉——自动会话的四笔（Wave 0 三批与调度器 v2.0）落进私密 main 时没有重产在册产物，
#   它们的字串字面量带进「°」「兄」「弟」「挑」「熔」「疏」「税」「脉」八个码点（成表 21 窄 + 1257 宽，
#   原始码点 1359）；轻道第 18 步的字形门自检红在「PIL 重产对拍失败」，由合龙人重产重钉。
#   2026-12-10 再钉（CP-13/14/19 批：ktest/调度器新串带进新码点——narrow 23 / wide 1286，原始码点 1386）；
#   同批提交里改了串没重产的，火车装配点会自动重产并重钉（merge-train stage_derived_artifacts）。
# ARM64 日志复验：同步主线扫描计数 1387；码点表、位图及占位框下标均不变。
# #329 的折行样本新增「後」和 6 个半角假名/标记：扫描 1394；字源收「後」，23 窄 + 1287 宽。
GOLDEN_SHA256 = "bcb4062896c063b034be7e72fc6a269450f1154edd1ce772ef0d20734a1cb0ae"

try:
    from PIL import Image, ImageDraw, ImageFont  # type: ignore
except ImportError:  # selftest/--check 降级面；产线生成路径硬依赖 PIL
    Image = ImageDraw = ImageFont = None


# ---- 扫描：.rs 字串字面量里的非 ASCII 码点 ----

_RX_RAW = re.compile(r'(b?r)(#*)"')
_RX_STR = re.compile(r'(b?c?)"')
_RX_CHR = re.compile(r"'((?:\\u\{[0-9a-fA-F]+\})|(?:\\.)|[^\\'])'")
_RX_IDENT = re.compile(r"[A-Za-z0-9_]")


def scan_literals(text: str) -> set[str]:
    """一段 Rust 源码里字串字面量 / 原样字串 / 字符字面量内的非 ASCII 码点。

    注释（行、块、嵌套块）整段跳过；字节串 `b"…"`/`br"…"` 不含非 ASCII（语言
    禁止），跳过；`\\u{…}` 转义解码成码点计入。只认形不认义（不展开宏）。
    """
    i, n = 0, len(text)
    cps: set[str] = set()
    while i < n:
        c = text[i]
        if c == "/" and text.startswith("//", i):
            j = text.find("\n", i)
            i = n if j < 0 else j
            continue
        if c == "/" and text.startswith("/*", i):
            depth, i = 1, i + 2
            while i < n and depth:
                if text.startswith("/*", i):
                    depth, i = depth + 1, i + 2
                elif text.startswith("*/", i):
                    depth, i = depth - 1, i + 2
                else:
                    i += 1
            continue
        prev_ident = i > 0 and _RX_IDENT.match(text[i - 1]) is not None
        if c in "rb" and not prev_ident:
            m = _RX_RAW.match(text, i)
            if m:
                end = '"' + m.group(2)
                body = m.end()
                j = text.find(end, body)
                j = n if j < 0 else j
                if not m.group(1).startswith("b"):
                    cps.update(ch for ch in text[body:j] if ord(ch) > 127)
                i = j + len(end)
                continue
        if c in "bc\"" and not prev_ident:
            m = _RX_STR.match(text, i)
            if m:
                prefix = m.group(1)
                i = m.end()
                buf: list[str] = []
                while i < n and text[i] != '"':
                    if text[i] == "\\" and i + 1 < n:
                        nxt = text[i + 1]
                        if nxt == "u" and i + 2 < n and text[i + 2] == "{":
                            k = text.find("}", i)
                            try:
                                buf.append(chr(int(text[i + 3:k], 16)))
                            except (ValueError, OverflowError):
                                pass
                            i = k + 1
                            continue
                        if nxt == "x" and i + 3 < n:
                            i += 4  # \xNN 是 ASCII 字节，不计
                            continue
                        i += 2
                        continue
                    buf.append(text[i])
                    i += 1
                i += 1
                if not prefix.startswith("b"):
                    cps.update(ch for ch in buf if ord(ch) > 127)
                continue
        if c == "'":
            m = _RX_CHR.match(text, i)
            if m:
                s = m.group(1)
                if s.startswith("\\u{"):
                    try:
                        ch = chr(int(s[3:-1], 16))
                        if ord(ch) > 127:
                            cps.add(ch)
                    except (ValueError, OverflowError):
                        pass
                elif len(s) == 1 and ord(s) > 127:
                    cps.add(s)
                i = m.end()
                continue
        i += 1
    return cps


def scan_tree(root: Path) -> tuple[set[str], int]:
    """扫三个目录下的 .rs，返回 (非 ASCII 码点集合, 文件数)。

    os.walk 带目录剪枝：user/cargo-target 这类构建目录整棵不下（rglob 不剪枝，
    9 MB 级生成表加几万份构建中间件会把扫描拖到分钟级）。
    """
    cps: set[str] = set()
    files = 0
    for d in SCAN_DIRS:
        base = root / d
        if not base.is_dir():
            continue
        for dirpath, dirnames, filenames in os.walk(base):
            # 叫 tests 的目录只有是某个 crate 的直属子目录（同级有 Cargo.toml——Cargo 的集成测试目录）
            # 才不下；别处叫 tests 的目录（比如 kernel/ 下的目录形测试模块，自检形开机要跑、字串上得了
            # 开机日志）照扫。
            dirnames[:] = sorted(
                x for x in dirnames
                if x not in SKIP_DIRS or (x == "tests" and not (Path(dirpath) / "Cargo.toml").is_file())
            )
            for fn in sorted(filenames):
                if not fn.endswith(".rs"):
                    continue
                p = Path(dirpath) / fn
                files += 1
                # 读与扫必须在文件循环之内。2026-11-30 之前这一段写在循环外：每个目录只读了
                # 排在最后的那一份 .rs，目录里没有 .rs 时还会把上一个目录的最后一份再读一遍。
                try:
                    # 二进制容错（#118/#120 实抓追记）：errors=replace 与既有 try/except 双保险——
                    # 二进制垃圾不产生 CJK 命中，语义不变。
                    text = p.read_text(encoding="utf-8", errors="replace")
                except (UnicodeDecodeError, OSError) as e:
                    print(f"gen-bootlog-cjk: 跳过 {p.relative_to(root)}：{e}", file=sys.stderr)
                    continue
                if text.isascii():
                    continue
                cps |= scan_literals(text)
    return cps, files


# ---- 栅格化 ----

def _pil_available() -> bool:
    return Image is not None and FONT.is_file()


def _font():
    return ImageFont.truetype(str(FONT), SIZE)


def _notdef_bytes(font) -> tuple:
    m = font.getmask(chr(NOTDEF_PROBE), mode="L")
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


def build(root: Path) -> dict:
    """扫 + 栅格化 → {narrow: [(cp, rows)], wide: [(cp, rows)], stats}。"""
    cps, files = scan_tree(root)
    raw_n = len(cps)
    boot = set(BOOT_WINDOW_CPS)
    forced = boot - cps
    cps |= boot
    font = _font()
    notdef = _notdef_bytes(font)
    narrow, wide = [], []
    skipped = {"combining": [], "format": [], "absent": []}
    for ch in sorted(cps, key=ord):
        if ord(ch) in SYNTH_NARROW:
            continue  # 合成件（占位框与字源缺形的开机窗符号）不取字源
        cat = unicodedata.category(ch)
        if cat in ("Mn", "Me", "Mc"):
            skipped["combining"].append(ch)
            continue
        if cat in ("Cf", "Cc", "Cs"):
            skipped["format"].append(ch)
            continue
        if _is_absent(font, ch, notdef):
            skipped["absent"].append(ch)
            continue
        adv = font.getlength(ch)
        is_wide = adv >= WIDE_MIN_ADV
        (wide if is_wide else narrow).append((ord(ch), render_rows(font, ch, is_wide)))
    for cp, rows in sorted(SYNTH_NARROW.items()):
        narrow.append((cp, list(rows)))
    narrow.sort(key=lambda t: t[0])
    # 格元编码的上限：窄表下标 7 位、宽表下标 15 位（berry-bootlog glyph.rs 的编码）。
    if len(narrow) > 128:
        raise SystemExit(f"gen-bootlog-cjk: 窄表 {len(narrow)} 形溢出 128（格元一字节只留 7 位下标）")
    if len(wide) > (1 << 15):
        raise SystemExit(f"gen-bootlog-cjk: 宽表 {len(wide)} 形溢出 32768")
    have = {cp for cp, _ in narrow} | {cp for cp, _ in wide}
    miss = sorted(ch for ch in BOOT_WINDOW_CPS if ord(ch) not in have)
    if miss:
        raise SystemExit("gen-bootlog-cjk: 开机窗码点在字源里缺形，无法入表：" + "".join(miss))
    return {
        "narrow": narrow, "wide": wide,
        "stats": {"files": files, "raw": raw_n, "forced": len(forced), "skipped": skipped,
                  "font_sha": hashlib.sha256(FONT.read_bytes()).hexdigest()},
    }


# ---- 发射 ----

def emit(d: dict) -> str:
    """子集 → cjk16.rs 全文（与产线写盘内容同源单发射器；无字串字面量，免自扫）。"""
    narrow, wide, st = d["narrow"], d["wide"], d["stats"]
    buf = []
    a = buf.append
    a("//! 开机滚日志非 ASCII 字形子集：8×16 窄形加 16×16 宽形，1bpp（自动生成勿手编——\n")
    a("//! tools/gen-bootlog-cjk.py；字源 " + FONT_REL + "，思源黑体 Source Han Sans SC\n")
    a("//! Regular 的仓内子集，sha256 " + st["font_sha"] + "，SIL OFL 1.1）。\n")
    # 头注不记扫描过的文件数：记了的话任何人增删一个 .rs 文件（哪怕纯 ASCII）都得重钉在册产物。
    a("//! 码点集合 = kernel/ user/ drivers/ 下 .rs 字串字面量里的非 ASCII 码点（crate 直属的 tests/ 目录\n")
    a("//! 不扫，src 内 `#[cfg(test)]` 模块照扫；得\n")
    a(f"//! {st['raw']} 个，另恒收开机窗实测码点里扫不到的 {st['forced']} 个；去组合符 {len(st['skipped']['combining'])}、\n")
    a(f"//! 格式符 {len(st['skipped']['format'])}、字库缺形 {len(st['skipped']['absent'])}；连占位框共 {len(narrow)} 窄 + {len(wide)} 宽）。\n")
    a(f"//! 宽窄按字源 {SIZE} px 步进定（≥ {WIDE_MIN_ADV} px 判宽）；阈值 {THRESH}；基线窄形 row {BASE_NARROW}、宽形 row {BASE_WIDE}；\n")
    a("//! 行自上而下，字节内 MSB = 最左列（与 berry-fbcon 的 glyph 对偶）；宽形每行两字节\n")
    a("//! （[0] = 列 0..=7，[1] = 列 8..=15）。合成件不取字源：占位框 U+25A1（字源的 □ 全宽，\n")
    a("//! 占两格违背一格约定）与仓内子集缺形的 U+2022 •、U+22C4 ⋄、U+2713 ✓。\n")
    a("//! 查表走 berry_bootlog::glyph（升序二分）；本文件只放常量表，不放手写代码。\n\n")
    a("/// 扫得的非 ASCII 码点数（去重前不含占位框；对拍用）。\n")
    a(f"pub const SCAN_CPS: usize = {st['raw']};\n")
    a("/// 窄形（8×16）码点，严格升序；下标即 [`NARROW_GLYPHS`] 下标。\n")
    a(f"pub static NARROW_CODES: [u32; {len(narrow)}] = [\n")
    for i in range(0, len(narrow), 12):
        a("    " + ", ".join(f"0x{cp:04X}" for cp, _ in narrow[i:i + 12]) + ",\n")
    a("];\n")
    a("/// 窄形位图（与 [`NARROW_CODES`] 同序；每形 16 字节，每行一字节，MSB = 最左列）。\n")
    a(f"pub static NARROW_GLYPHS: [[u8; 16]; {len(narrow)}] = [\n")
    for _, rows in narrow:
        a("    [" + ", ".join(f"0x{v:02x}" for v in rows) + "],\n")
    a("];\n")
    a("/// 宽形（16×16）码点，严格升序；下标即 [`WIDE_GLYPHS`] 下标。\n")
    a(f"pub static WIDE_CODES: [u32; {len(wide)}] = [\n")
    for i in range(0, len(wide), 12):
        a("    " + ", ".join(f"0x{cp:04X}" for cp, _ in wide[i:i + 12]) + ",\n")
    a("];\n")
    a("/// 宽形位图（与 [`WIDE_CODES`] 同序；每形 32 字节，每行两字节，MSB = 最左列）。\n")
    a(f"pub static WIDE_GLYPHS: [[u8; 32]; {len(wide)}] = [\n")
    for _, rows in wide:
        a("    [" + ", ".join(f"0x{v:02x}" for v in rows) + "],\n")
    a("];\n")
    pidx = [cp for cp, _ in narrow].index(PLACEHOLDER_CP)
    a("/// 占位框 U+25A1 恒在窄表（解码失败或无字形的码点画它）。\n")
    a(f"pub const PLACEHOLDER_IDX: usize = {pidx};\n")
    return "".join(buf)


# ---- 解析与执法律（零 PIL 依赖——CI Linux 面同样执法） ----

_CONST_RE = r"pub const %s: (?:usize|u32) = (\d+);"
_ARR_RE = r"pub static %s: \[u32; (\d+)\] = \[\n((?:    [^\n]*\n)*)\];"
_GLYPH_RE = r"pub static %s: \[\[u8; (\d+)\]; (\d+)\] = \[\n((?:    \[[^\n]*\],\n)*)\];"
_HEX32_RE = re.compile(r"0x[0-9A-F]{4}")
_HEX8_RE = re.compile(r"0x[0-9a-f]{2}")


def _parse_codes(text: str, name: str):
    m = re.search(_ARR_RE % name, text)
    if not m:
        return None, None
    return int(m.group(1)), [int(x, 16) for x in _HEX32_RE.findall(m.group(2))]


def _parse_glyphs(text: str, name: str):
    m = re.search(_GLYPH_RE % name, text)
    if not m:
        return None, None, None
    rows = []
    for line in m.group(3).splitlines():
        vals = [int(x, 16) for x in _HEX8_RE.findall(line)]
        rows.append(vals)
    return int(m.group(1)), int(m.group(2)), rows


def parse(text: str) -> dict:
    """在册产物 → {narrow_codes, narrow_glyphs, wide_codes, wide_glyphs, per_n, per_w, scan_cps, pidx, text}。"""
    nlen, ncodes = _parse_codes(text, "NARROW_CODES")
    wlen, wcodes = _parse_codes(text, "WIDE_CODES")
    nper, ncount, nglyphs = _parse_glyphs(text, "NARROW_GLYPHS")
    wper, wcount, wglyphs = _parse_glyphs(text, "WIDE_GLYPHS")
    ms = re.search(_CONST_RE % "SCAN_CPS", text)
    mp = re.search(_CONST_RE % "PLACEHOLDER_IDX", text)
    return {"ncodes": ncodes, "nglyphs": nglyphs, "wcodes": wcodes, "wglyphs": wglyphs,
            "nlen": nlen, "wlen": wlen, "nper": nper, "wper": wper,
            "ncount": ncount, "wcount": wcount,
            "scan_cps": int(ms.group(1)) if ms else None,
            "pidx": int(mp.group(1)) if mp else None, "text": text}


def law_structure(d: dict) -> list[str]:
    """数组长度 ↔ 常量互锁 + 每形字节数 + 码点数与形数一致。"""
    f = []
    if None in (d["ncodes"], d["nglyphs"], d["wcodes"], d["wglyphs"]):
        return ["常量行缺席/形漂（五组数组或 SCAN_CPS/PLACEHOLDER_IDX 解析失败）"]
    if d["nlen"] != len(d["ncodes"]) or d["ncount"] != len(d["nglyphs"]):
        f.append(f"NARROW 常量 {d['nlen']}/{d['ncount']} ≠ 实收 {len(d['ncodes'])}/{len(d['nglyphs'])}")
    if d["wlen"] != len(d["wcodes"]) or d["wcount"] != len(d["wglyphs"]):
        f.append(f"WIDE 常量 {d['wlen']}/{d['wcount']} ≠ 实收 {len(d['wcodes'])}/{len(d['wglyphs'])}")
    if len(d["ncodes"]) != len(d["nglyphs"]):
        f.append(f"窄表码点数 {len(d['ncodes'])} ≠ 形数 {len(d['nglyphs'])}")
    if len(d["wcodes"]) != len(d["wglyphs"]):
        f.append(f"宽表码点数 {len(d['wcodes'])} ≠ 形数 {len(d['wglyphs'])}")
    if d["nper"] != 16 or any(len(r) != 16 for r in d["nglyphs"]):
        f.append("窄形每形须 16 字节")
    if d["wper"] != 32 or any(len(r) != 32 for r in d["wglyphs"]):
        f.append("宽形每形须 32 字节")
    if d["scan_cps"] is None or d["scan_cps"] <= 0:
        f.append("SCAN_CPS 缺席或非正")
    return f


def law_sorted_disjoint(d: dict) -> list[str]:
    """两表各自严格升序；两表互斥。"""
    f = []
    for name, codes in (("NARROW", d["ncodes"]), ("WIDE", d["wcodes"])):
        if codes is None:
            continue
        bad = [i for i in range(1, len(codes)) if codes[i] <= codes[i - 1]]
        if bad:
            f.append(f"{name}_CODES 下标 {bad[0]} 非严格升序（0x{codes[bad[0]-1]:04X} → 0x{codes[bad[0]]:04X}）")
    if d["ncodes"] is not None and d["wcodes"] is not None:
        both = sorted(set(d["ncodes"]) & set(d["wcodes"]))
        if both:
            f.append(f"两表互斥被破：{', '.join(f'0x{c:04X}' for c in both[:6])}")
    return f


def law_synth(d: dict) -> list[str]:
    """合成件恒在窄表且位图逐字节等于本件常量（占位框 U+25A1 与字源缺形的 • ⋄ ✓）；
    PLACEHOLDER_IDX 指 U+25A1。"""
    if d["ncodes"] is None or d["pidx"] is None:
        return ["PLACEHOLDER_IDX 缺席"]
    f = []
    if d["pidx"] >= len(d["ncodes"]) or d["ncodes"][d["pidx"]] != PLACEHOLDER_CP:
        got = d["ncodes"][d["pidx"]] if d["pidx"] < len(d["ncodes"]) else None
        f.append(f"PLACEHOLDER_IDX {d['pidx']} 不指 U+{PLACEHOLDER_CP:04X}（指 {got if got is None else hex(got)}）")
    for cp, rows in sorted(SYNTH_NARROW.items()):
        if cp not in d["ncodes"]:
            f.append(f"合成件 U+{cp:04X} 不在窄表")
            continue
        got = d["nglyphs"][d["ncodes"].index(cp)]
        if got != rows:
            f.append(f"合成件 U+{cp:04X} 位图 ≠ 本件常量")
    return f


def law_boot_window(d: dict) -> list[str]:
    """开机窗实测码点全在表。"""
    have = set(d["ncodes"] or ()) | set(d["wcodes"] or ())
    miss = [c for c in BOOT_WINDOW_CPS if ord(c) not in have]
    return [f"开机窗码点缺席：{''.join(miss)}"] if miss else []


def law_scan_tree() -> list[str]:
    """扫描律：目录扫描器读全每个目录里的每一份 .rs（在临时树上量，不碰在册产物）。

    同一个目录里排在后面的文件不能把前面的挡掉；没有 .rs 的目录不能拿上一个目录的文件
    顶数；只有 crate 直属的 tests/（同级有 Cargo.toml）不下，别处叫 tests 的目录照扫；
    不是 .rs 的文件不读。
    """
    import tempfile
    fails: list[str] = []
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        d = root / "kernel"
        d.mkdir(parents=True)
        (d / "a_first.rs").write_text('const A: &str = "¡§";\n', encoding="utf-8")
        (d / "b_last.rs").write_text('const B: &str = "ascii only";\n', encoding="utf-8")
        (d / "empty").mkdir()
        (d / "notes.txt").write_text("不是 .rs：©\n", encoding="utf-8")
        # crate 直属的 tests/：Cargo 的集成测试目录，不下。
        crate = root / "user" / "foo"
        (crate / "tests").mkdir(parents=True)
        (crate / "Cargo.toml").write_text("[package]\n", encoding="utf-8")
        (crate / "tests" / "t.rs").write_text('const T: &str = "汉字";\n', encoding="utf-8")
        # 不挂在 crate 下的 tests 目录（同级没有 Cargo.toml）：照扫。
        deep = root / "kernel" / "src" / "ktest" / "tests"
        deep.mkdir(parents=True)
        (deep / "deep.rs").write_text('const D: &str = "€";\n', encoding="utf-8")
        try:
            cps, files = scan_tree(root)
        except Exception as e:  # 扫描器自己抛了异常：同样是没读全
            return [f"扫描器在临时树上抛异常：{type(e).__name__}: {e}"]
    if not {"¡", "§"} <= cps:
        fails.append("同目录只有排在后面的文件被读到（a_first.rs 的字面量丢了）")
    if "€" not in cps:
        fails.append("不挂在 crate 下的 tests 目录被剪掉了（kernel/src/ktest/tests/deep.rs 的字面量丢了）")
    if cps & {"汉", "字", "©"}:
        fails.append(f"不该扫的进了集合：{''.join(sorted(cps & {'汉', '字', '©'}))}")
    if files != 3:
        fails.append(f"文件数 {files} ≠ 3（a_first.rs、b_last.rs、deep.rs 各计一次）")
    return fails


def law_golden(text: str) -> list[str]:
    got = hashlib.sha256(text.encode()).hexdigest()
    return [] if got == GOLDEN_SHA256 else [f"整件 sha256 {got} ≠ 黄金 {GOLDEN_SHA256}（改字源/字号/阈值/扫描集合须有意识重钉）"]


def _all_laws(text: str) -> tuple[list[str], dict]:
    d = parse(text)
    fails = [f"结构律: {m}" for m in law_structure(d)]
    fails += [f"升序律: {m}" for m in law_sorted_disjoint(d)]
    fails += [f"合成律: {m}" for m in law_synth(d)]
    fails += [f"开机窗律: {m}" for m in law_boot_window(d)]
    fails += [f"黄金哈希: {m}" for m in law_golden(text)]
    return fails, d


def check() -> int:
    """--check 漂移守卫：四律 + 黄金哈希恒执法 + PIL 在位时重扫重产逐字节对拍；绝不写盘。"""
    text = ART.read_text(encoding="utf-8")
    fails, _ = _all_laws(text)
    note = "skip（PIL/字源缺席——黄金哈希兜底）"
    if _pil_available():
        note = "PIL 重扫重产对拍"
        if emit(build(ROOT)) != text:
            fails.append("--check 失败：在册产物 ≠ 重产（字串字面量/字源/阈值变了就重跑生成器）")
    if fails:
        for m in fails:
            print(f"gen-bootlog-cjk --check: FAIL {m}", file=sys.stderr)
        return 1
    print(f"check ok: 在册产物 = 黄金哈希（{note}）")
    return 0


def selftest() -> int:
    fails: list[str] = []
    text = ART.read_text(encoding="utf-8")
    fails, d = _all_laws(text)
    import copy
    # 扫描律：目录扫描器自己要读全每个目录里的 .rs（临时树上量）。
    fails += [f"扫描律: {m}" for m in law_scan_tree()]
    # 突变①：乱序（交换窄表前两项）→ 升序律咬。
    if d["ncodes"] and len(d["ncodes"]) >= 2:
        m1 = copy.deepcopy(d)
        m1["ncodes"][0], m1["ncodes"][1] = m1["ncodes"][1], m1["ncodes"][0]
        if not law_sorted_disjoint(m1):
            fails.append("突变①未咬：乱序溜过升序律")
    # 突变②：削一形 → 结构律咬。
    if d["nglyphs"]:
        m2 = copy.deepcopy(d)
        m2["nglyphs"].pop()
        if not law_structure(m2):
            fails.append("突变②未咬：削形溜过结构律")
    # 突变③：篡改一字节 → 黄金哈希咬。
    m3 = text.replace("0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,", "0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,", 1)
    if m3 == text:
        fails.append("突变③构造失败：目标串缺席")
    elif not law_golden(m3):
        fails.append("突变③未咬：篡改后黄金哈希律仍绿")
    # 突变④：删一个开机窗码点 → 开机窗律咬。
    m4 = copy.deepcopy(d)
    if m4["ncodes"] and m4["wcodes"]:
        m4["wcodes"] = [c for c in m4["wcodes"] if chr(c) != "分"]
        if not law_boot_window(m4):
            fails.append("突变④未咬：删开机窗码点溜过开机窗律")
    # PIL 重产对拍（在位才跑）。
    pil_note = "skip（PIL/字源缺席——黄金哈希兜底）"
    if _pil_available():
        pil_note = "恒等"
        if emit(build(ROOT)) != text:
            fails.append("PIL 重产对拍失败：emit(build()) ≠ 在册产物")
    if fails:
        for m in fails:
            print(f"gen-bootlog-cjk selftest: FAIL {m}", file=sys.stderr)
        return 1
    print(f"gen-bootlog-cjk: selftest ok (结构/升序/合成/开机窗/黄金哈希 ×5 + 扫描律 + 突变红 ×4；PIL 对拍 {pil_note})")
    return 0


def main() -> int:
    args = sys.argv[1:]
    if "--selftest" in args:
        return selftest()
    if "--check" in args:
        return check()
    if args:
        print(f"未知参数: {args}（用法: gen-bootlog-cjk.py [--check|--selftest]）", file=sys.stderr)
        return 2
    if not _pil_available():
        print("gen-bootlog-cjk: 产线生成要 Pillow 与字源在位（brew python3 + user/berry-gfx/fonts/BerrySansSC-Regular.otf）", file=sys.stderr)
        return 1
    d = build(ROOT)
    out = emit(d)
    ART.parent.mkdir(parents=True, exist_ok=True)
    ART.write_text(out, encoding="utf-8")
    st = d["stats"]
    print(f"written {ART.relative_to(ROOT)}  narrow={len(d['narrow'])} wide={len(d['wide'])} "
          f"(scan {st['raw']} cps from {st['files']} files + {st['forced']} boot-window-only; skipped combining={len(st['skipped']['combining'])} "
          f"format={len(st['skipped']['format'])} absent={len(st['skipped']['absent'])})  "
          f"sha256={hashlib.sha256(out.encode()).hexdigest()}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
