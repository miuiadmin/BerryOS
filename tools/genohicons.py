#!/usr/bin/env python3
"""从 OpenHarmony 原始视觉资产生成 appstub 108×108 桌面图标。

产物：构建取用的那一份图标——有 crate 资产目录的应用在 `user/bins/<crate>/icons/icon.png`
（files、photos、camera、messages、browser、berry-term），其余在 `user/bins/appstub/apps/<ID>/icons/icon.png`
（CONTACTS、SETTINGS）；见 `ICON_CRATE` 注。
输入：`user/bins/appstub/ohassets/`（raw 源 + glyphs 白色 alpha 形）；TERMINAL 的 glyph 由本文件程序化自绘（原创，不来自任何外部资产）。

用法：
  python3 tools/genohicons.py             # 重产全部图标（硬依赖 PIL）
  python3 tools/genohicons.py --selftest  # 门禁自检（零 PIL 可跑；PIL 在位时加做纯函数向量 + 重产像素对拍）

设计口径：
- 外轮廓 = OpenHarmony `ohos_icon_mask.png`（非自绘圆角）。
- glyph = OpenHarmony SVG/PNG 源光栅化后的 alpha 形；两处例外——TERMINAL 的终端窗（标题栏缝加镂空的
  `>_` 提示符）由 `prompt_glyph` 程序化自绘；FILES 取 OH 官方图标 `raw/files.png`（filepicker 的
  app_icon，透明底上的黑线框文件夹）**整图的 alpha** 当白色符号形（`glyph_from_official_alpha`）。
- 渐变色底 = 本仓生成的 OH 风格配色；仅色值自造，资产形状来自 OH。
- 2026-12-02 起 FILES 与 MMS 不再直接用 OH 官方 AppScope 整图（`EXACT_ICONS`）：filepicker 的图标是
  透明底黑线框、没有砖，applications_mms 仓的 `mms_app.png` 是设计模板的方格底纹加四瓣——两枚与其余六枚
  「砖 + 符号」不是一套；改走与其余应用同一条「OH 符号压本仓渐变砖」的路径（FILES 符号取官方图标的
  alpha，MMS 符号取 `glyphs/messages.png` = `ic_public_message.svg` 的白 alpha 形）。
- 透明度是八位的：轮廓与符号边缘的过渡像素原样保留（宿主预览与客机同一份像素——
  客机解码出口即预乘、按 SrcOver 合成，`user/berry-gfx/src/icon.rs`）；不做阈值化。

自检面（a-3 U4 纪律，genhdfont/genohwallpaper --selftest 同族——8 桌面图标此前
只靠二进制入册无守卫，生成器坏或资产换脸 = launcher 桌面静默劣化）：
- 结构钉板零依赖（stdlib zlib 解码在册 PNG）：108×108 RGBA8 + **像素级**黄金
  哈希 ×8（钉解码后像素而非文件字节——PNG 编码器随 PIL 版本漂移属合法通道，
  实测 11.3/12.3 双版本重产像素逐字节等而文件字节 7/7 不等）。
- 消费契约钉：alpha 落 step=4 网格或 255 端点 + 每枚图标都有过渡像素
  （0 < alpha < 255——抗锯齿在场的证据）+ 量化族 6-bit 量化不变量（rgb 全落
  step=4 网格或 255 端点）+ 墨量账面 ×8（Σ alpha）+ 过渡像素数账面 ×8。
- 锚点 ×3/图标（首着墨/中心/末像素）——与黄金哈希局部冗余，失败更快定位。
- 像素拒面 4：契约检查本身（不靠哈希兜底）拒绝过渡像素被二值化、透明度出
  网格、量化族 RGB 出网格、锚点漂移。
- 解码拒面 8：解码器严格拒绝坏签名/坏 IHDR/坏 IDAT/zlib 腐蚀/截断/非 RGBA8 形/
  尺寸漂移/行数据短缺。
- PIL 在位时加做：gradient_tile 纯函数向量（角恒等/对角对称/单调/确定性合成）+
  量化映射向量 + glyph_from_official_alpha 向量（峰值归一/零值不动/填白/裁 bbox）+ 重产**像素**对拍 ×8
  （encoder 字节不比——合法漂移面）；PIL 缺席打 skip 不 FAIL（宿主无 PIL 是合法环境，黄金哈希兜底）。
"""
from __future__ import annotations

from pathlib import Path
import hashlib
import struct
import sys
import zlib

try:
    from PIL import Image, ImageDraw
except ImportError:  # selftest 结构面零依赖可跑；生成路径硬依赖 PIL
    Image = ImageDraw = None

REPO = Path(__file__).resolve().parent.parent
ROOT = REPO / "user/bins/appstub/ohassets"
OUT_ROOT = REPO / "user/bins/appstub/apps"
S = 108
SS = 4
if Image is not None:
    R = Image.Resampling.LANCZOS

# app ID -> (glyph stem, 渐变起色, 渐变止色)。色底为本仓生成的 OH 风格配色。
# 官方 AppScope/entry 图标**整图**可直接使用的应用——四枚官方图标本身就是「色底 + 符号」的成砖形，
# 与本仓自产的砖是一套。FILES（filepicker：透明底黑线框，没有砖）与 MMS（applications_mms：方格底纹加
# 四瓣）两枚不是这套，2026-12-02 起从本表摘出，改走下方 OH glyph + 本仓色底的通用路径。
EXACT_ICONS = {
    "SETTINGS": "settings_app.png",
    "PHOTOS": "photos_app.png",
    "CAMERA": "camera_app.png",
    "CONTACTS": "contacts_app.png",
}

APPS = {
    "SETTINGS": ("settings", (31, 143, 255), (0, 199, 190)),
    "FILES": ("files", (255, 159, 46), (255, 106, 0)),
    "PHOTOS": ("photos", (255, 126, 179), (255, 61, 119)),
    "CAMERA": ("camera", (53, 181, 255), (0, 102, 255)),
    "CONTACTS": ("contacts", (52, 195, 160), (0, 125, 100)),
    "MMS": ("messages", (77, 141, 255), (0, 82, 217)),
    "BROWSER": ("browser", (0, 199, 255), (0, 102, 212)),
    # 终端：OH 没有终端应用，没有可引的官方 glyph——glyph 由 prompt_glyph 自绘（原创），深灰蓝渐变底亦自造。
    "TERMINAL": ("prompt", (80, 86, 100), (36, 40, 50)),
}

# 6-bit/channel 量化族（视觉无级差，BYI1 RLE 显著小于照片级源）：EXACT 族在源图上量化；
# 自产渐变底在缩到 108 后量化（432 画布上量化再缩会重新生出中间值）。
# FILES 与 MMS 此前作为 EXACT 成员就在族内，改走砖上压符号后留在族内；BROWSER 不在族内，保持历史像素。
QUANTIZED = frozenset(EXACT_ICONS) | {"TERMINAL", "FILES", "MMS"}
_QUANT_STEP = 255 // 63

# 本仓自绘 glyph（原创）：stem → 在 4 倍画布上画白色 alpha 形的函数，返回裁到内容 bbox 的 RGBA。
# 不入 ohassets/glyphs/——那里只放 OH 源光栅化的形，自绘件以代码为源。
PROC_GLYPHS = {"prompt": None}  # 值在 prompt_glyph 定义后回填

# 官方整图当符号形：glyph stem → ohassets/raw/ 下的 OH 官方图标文件名（来历逐件登记在 ohassets/README.md）。
# 有些 OH 官方 AppScope 图标本身就是「透明底 + 单色符号」——没有色底、没有渐变——这种整图的 alpha
# 通道直接就是符号形：取 alpha 填成白色，走与 glyphs/ 同一条「砖上压白符号」的路径。
#   files → `applications_filepicker` @ 5438caec9 的 `AppScope/resources/base/media/app_icon.png`：
#           透明底上的黑线框文件夹（96×96 光栅，笔画芯 alpha=230）。
OFFICIAL_ALPHA_GLYPHS = {
    "files": "files.png",
}

# 产物位 = 构建取用的那一份：justfile build-user 的应用循环对有 crate 资产目录的应用取
# crate 内 icons/、缺才回落 appstub/apps/<ID>/icons/（contacts/settings 两形）。图标只在
# 取用处有一份——appstub 下不放副本，防两处漂移（五个应用的 appstub 旧副本曾与 crate 内的
# 那份各改各的）。
# 应用 ID → 资产所在的 crate（`user/bins/<crate>/icons/icon.png` 是单源）；不在表里的落 appstub。
ICON_CRATE = {
    "FILES": "files", "PHOTOS": "photos", "CAMERA": "camera",
    "MMS": "messages", "BROWSER": "browser", "TERMINAL": "berry-term",
}
OUT_ROOT = REPO / "user/bins/appstub/apps"


def icon_dest(app: str) -> Path:
    crate = ICON_CRATE.get(app)
    if crate is not None:
        return REPO / "user/bins" / crate / "icons" / "icon.png"
    return OUT_ROOT / app / "icons" / "icon.png"


def quant6(v: int) -> int:
    return min(255, round(v / _QUANT_STEP) * _QUANT_STEP)


def quantize_alpha(im: "Image.Image") -> "Image.Image":
    """透明度落到 step=4 网格（255 端点不动）：六十四档过渡色，游程显著变短而
    边缘观感不变。不做阈值化——过渡像素原样是过渡像素。"""
    alpha = im.getchannel("A").point(lambda a: min(255, round(a / 4) * 4))
    im.putalpha(alpha)
    return im


def prompt_glyph() -> "Image.Image":
    """终端窗（原创自绘）：白色圆角窗身，顶部一条两侧留边的标题栏缝（窗身经两边相连不散架），
    窗腹居中一枚镂空的提示符 `>_`（圆头折线 > 加圆角下划线，镂空处透出渐变底）。
    几何为 4 倍画布像素。2026-11-29 起的形——此前是单独一枚白色 `>_`（没有窗身）；
    用户裁「终端图标换正式资产」后改成终端窗（见笔记 2026-11-29-终端图标换成终端窗）。"""
    assert Image is not None
    im = Image.new("RGBA", (S * SS, S * SS), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    white, cut = (255, 255, 255, 255), (0, 0, 0, 0)  # cut = 在白色窗身上画透明即挖穿
    cw, ch = 400, 340
    d.rounded_rectangle([0, 0, cw, ch], radius=60, fill=white)
    # 标题栏缝：y 66 起、高 24，左右各留 34 与外框相连。
    sy, sh, inset = 66, 24, 34
    d.rounded_rectangle([inset, sy, cw - inset, sy + sh], radius=sh // 2, fill=cut)
    # 提示符 >_：在缝下的窗腹里水平、竖直都居中。
    stroke, chev_w, chev_h, us_w, gap, drop = 46, 92, 132, 128, 28, 6
    pw = chev_w + gap + us_w
    ph = chev_h + stroke + drop
    top = sy + sh
    x = (cw - pw) // 2
    y = top + (ch - top - ph) // 2 + stroke // 2
    pts = [(x, y), (x + chev_w, y + chev_h // 2), (x, y + chev_h)]
    d.line(pts, fill=cut, width=stroke, joint="curve")
    r = stroke // 2
    for px, py in pts:
        d.ellipse([px - r, py - r, px + r, py + r], fill=cut)
    ux0 = x + chev_w + gap
    uy1 = y + chev_h + drop
    d.rounded_rectangle([ux0, uy1 - stroke, ux0 + us_w, uy1], radius=stroke // 2, fill=cut)
    bb = im.getchannel("A").getbbox()
    assert bb is not None
    return im.crop(bb)


PROC_GLYPHS["prompt"] = prompt_glyph


def glyph_from_official_alpha(official: "Image.Image") -> "Image.Image":
    """取某张 OH 官方图标的 alpha 当白色符号形（来历见 OFFICIAL_ALPHA_GLYPHS）。纯函数：不读盘。

    官方图标若是「透明底 + 单色符号」的整图，它的 alpha 通道就是符号形本身——丢弃其 RGB、把 alpha
    填成白色，得到与 glyphs/ 同形的白 alpha 符号，再压在本仓色底上。形状零改动，不另画一笔。
    笔画芯峰值归一到 255：filepicker 的 app_icon 是黑线画在白底上的设计，笔画芯 alpha=230（90%）
    是黑色专用值；本套其余白符号（glyphs/ 下 browser/messages/settings…）笔画芯都是 255，白线压
    色底若仍按 230 会透出一层砖色（橙砖上成奶白），与其余图标不是一套。做法是 alpha 线性缩放
    round(a·255/峰值)，零值不动、过渡像素仍是过渡像素（不做阈值化）；峰值已是 255 的源原样通过。
    返回裁到内容 bbox 的 RGBA（与 load_glyph 其余两路同形）。"""
    assert Image is not None
    official = official.convert("RGBA")
    alpha = official.getchannel("A")
    peak = alpha.getextrema()[1]
    if peak == 0:
        raise RuntimeError("官方图标全透明，取不到符号形")
    if peak != 255:
        alpha = alpha.point(lambda a: min(255, round(a * 255 / peak)))
    glyph = Image.new("RGBA", official.size, (255, 255, 255, 255))
    glyph.putalpha(alpha)
    bb = alpha.getbbox()
    assert bb is not None
    return glyph.crop(bb)


def load_glyph(stem: str) -> "Image.Image":
    f = PROC_GLYPHS.get(stem)
    if f is not None:
        return f()
    src = OFFICIAL_ALPHA_GLYPHS.get(stem)
    if src is not None:
        return glyph_from_official_alpha(Image.open(ROOT / "raw" / src))
    g = Image.open(ROOT / "glyphs" / f"{stem}.png").convert("RGBA")
    bb = g.getchannel("A").getbbox()
    if bb is None:
        raise RuntimeError(f"empty glyph: {stem}")
    return g.crop(bb)


def gradient_tile(w: int, h: int, c0: tuple[int, int, int], c1: tuple[int, int, int]) -> "Image.Image":
    im = Image.new("RGB", (w, h))
    px = im.load()
    den = w + h - 2
    for y in range(h):
        for x in range(w):
            t = (x + y) / den
            px[x, y] = tuple(round(c0[i] * (1 - t) + c1[i] * t) for i in range(3))
    return im


def make_icon(app: str, glyph: str, c0: tuple, c1: tuple) -> None:
    assert Image is not None  # 生成路径硬依赖 PIL（selftest 结构面零依赖，见 import 注释）
    dest = icon_dest(app)
    dest.parent.mkdir(parents=True, exist_ok=True)
    exact = EXACT_ICONS.get(app)
    if exact is not None:
        im = Image.open(ROOT / "raw" / exact).convert("RGBA")
        im = im.resize((S, S), Image.Resampling.LANCZOS)
        # 6-bit/channel 量化：视觉无级差，BYI1 RLE 显著小于照片级原图（表达式历史原样——EXACT 族像素哈希不漂）。
        step = 255 // 63
        im = im.point(lambda v: round(v / step) * step)
        im = quantize_alpha(im)
        im.save(dest)
        print(f"genohicons: {dest.relative_to(REPO)} exact ({dest.stat().st_size}B)")
        return

    big = S * SS
    mask = Image.open(ROOT / "raw/icon_mask.png").convert("RGBA").getchannel("A")
    mask = mask.resize((big, big), R)

    tile = gradient_tile(big, big, c0, c1).convert("RGBA")
    tile.putalpha(mask)

    g = load_glyph(glyph)
    target = int(S * SS * 0.60)
    scale = target / max(g.width, g.height)
    g = g.resize((max(1, round(g.width * scale)), max(1, round(g.height * scale))), R)
    gx = (big - g.width) // 2
    gy = (big - g.height) // 2
    solid = Image.new("RGBA", g.size, (255, 255, 255, 255))
    tile.paste(solid, (gx, gy), g)

    out = tile.resize((S, S), R)
    if app in QUANTIZED:
        # 自产渐变底缩到目标尺寸后量化（与 EXACT 族同一张 6-bit 网格；BROWSER 不在族内，保持历史像素）。
        rgb = out.convert("RGB").point(quant6)
        out = Image.merge("RGBA", (*rgb.split(), out.getchannel("A")))
    out = quantize_alpha(out)
    out.save(dest)
    print(f"genohicons: {dest.relative_to(REPO)} ({dest.stat().st_size}B)")


# ---- selftest（a-3 U4 门禁化纪律；genhdfont/genohwallpaper/elf2flat --selftest 同位） ----

# 黄金像素哈希：7 图标解码后 RGBA 字节流的 sha256。钉**像素**不钉文件字节——
# PNG 编码器输出随 PIL 版本漂移属合法通道（实测 11.3/12.3 重产像素逐字节等、
# 文件字节 7/7 不等）；源资产/掩膜/glyph/配色/量化语义任何变更必漂移——此时
# 跑 `python3 tools/genohicons.py` 重产入册后 **有意识** 更新本表
# （连坐核对 berry-launcher 图标消费面），防静默换脸。
GOLDEN_PX_SHA256 = {
    "SETTINGS": "67e3e2bada27a2a9ad2d89a292e08088cf89abd7c81f285f629b6414e4442d17",
    "FILES": "997b1b1c36eeca8df02d20fe6c2a457c62b3807315e13b69ca195d5e89783509",
    "PHOTOS": "18fabe72bbd1611e06a5d3d81b54c4518c067eeaea50958296eed8075a0e722e",
    "CAMERA": "ae2ee57a51a8eadf476655c09a54bb6624c5c953bd07599d7bc8c442954bea6c",
    "CONTACTS": "b9a27b806d1e885501b40e6aa1f8f68120187ad6378f43cd8381c77693c6c4d5",
    "MMS": "ff87eaf0b8dad7859ec8996c51271c721e04b29b8b60cc37ba6a069b453aceaf",
    "BROWSER": "69d26316be6d05ebbdf644fdede9be1cca17f6afaae65b00277d08e311742efc",
    "TERMINAL": "b10b3005e0b48a39ddfbf7a0c748f21a200c8fb18dd480722f4f7aecf2f6998d",
}

# 过渡像素数账面（0 < alpha < 255——轮廓与符号边缘的抗锯齿在场）+ 墨量账面
# （Σ alpha）+ 锚点 ×3/图标（首着墨/中心/末像素——与黄金哈希局部冗余，失败时
# 更快定位；首着墨索引顺带钉 mask 边缘几何）。
# 砖上压白符号的四枚（FILES、MMS、BROWSER、TERMINAL）过渡像素数与墨量彼此相等：白符号只改
# 砖内的 RGB、不碰 alpha，alpha 面就是 icon_mask 一张——两枚新钉的 FILES/MMS 落在 368/2841660
# 正是「走的是同一条砖路」的旁证。锚点「中心」钉的是字节流正中 S*S//2=5832——对 108 宽即第 54 行
# 第 0 列 (0,54)，不是几何中心 (54,54)；历来如此，口径不动。
EDGE_COUNTS = {
    "SETTINGS": 418, "FILES": 368, "PHOTOS": 417, "CAMERA": 465,
    "CONTACTS": 404, "MMS": 368, "BROWSER": 368, "TERMINAL": 368,
}
INK_SUMS = {
    "SETTINGS": 2840536, "FILES": 2841660, "PHOTOS": 2840543, "CAMERA": 2840399,
    "CONTACTS": 2807144, "MMS": 2841660, "BROWSER": 2841660, "TERMINAL": 2841660,
}
# {app: (首个着墨像素索引, 首 anchor RGBA, 中心 RGBA, 末像素 RGBA)}
ANCHORS = {
    "SETTINGS": (13, (192, 192, 255, 4), (200, 204, 224, 252), (0, 0, 0, 0)),
    "FILES": (13, (255, 168, 84, 4), (255, 144, 32, 255), (0, 0, 0, 0)),
    "PHOTOS": (13, (0, 192, 255, 4), (0, 152, 255, 252), (0, 0, 0, 0)),
    "CAMERA": (13, (255, 255, 255, 4), (248, 248, 248, 252), (0, 0, 0, 0)),
    "CONTACTS": (15, (84, 255, 255, 4), (32, 216, 172, 255), (0, 0, 0, 0)),
    "MMS": (13, (84, 168, 255, 4), (56, 128, 244, 255), (0, 0, 0, 0)),
    "BROWSER": (13, (0, 255, 255, 4), (0, 174, 244, 255), (0, 0, 0, 0)),
    "TERMINAL": (13, (84, 84, 84, 4), (68, 72, 88, 255), (0, 0, 0, 0)),
}

_SIG = b"\x89PNG\r\n\x1a\n"


def png_decode_rgba8(data: bytes) -> tuple[int, int, bytes]:
    """stdlib 极简 PNG 解码器：仅 RGBA8（bitdepth=8, colortype=6），逐行反滤波。

    在册图标全为此形（生成器 save 无参 = PIL 默认 RGBA8）。任何签名/IHDR/
    IDAT/zlib/尺寸/行数据破坏 raise ValueError。
    """
    if data[:8] != _SIG:
        raise ValueError("坏 PNG 签名")
    pos, idat, w, h, first = 8, b"", None, None, True
    while pos + 8 <= len(data):
        ln, typ = struct.unpack(">I4s", data[pos : pos + 8])
        pos += 8
        chunk = data[pos : pos + ln]
        if len(chunk) != ln:
            raise ValueError("chunk 截断")
        pos += ln + 4  # CRC 不校验（消费面是像素不是完整性——zlib 已兜底）
        if first and typ != b"IHDR":
            raise ValueError(f"首 chunk 非 IHDR: {typ!r}")
        first = False
        if typ == b"IHDR":
            if len(chunk) < 10:
                raise ValueError("IHDR 短")
            w, h, bd, ct = struct.unpack(">IIBB", chunk[:10])
            if (bd, ct) != (8, 6):
                raise ValueError(f"非 RGBA8 形: bitdepth={bd} colortype={ct}")
        elif typ == b"IDAT":
            idat += chunk
        elif typ == b"IEND":
            break
    if w is None or h is None:
        raise ValueError("IHDR 缺席")
    if not idat:
        raise ValueError("IDAT 缺席")
    try:
        raw = zlib.decompress(idat)
    except zlib.error as e:
        raise ValueError(f"zlib 解压失败: {e}") from e
    stride = w * 4
    if len(raw) != (stride + 1) * h:
        raise ValueError(f"行数据账面不符: {len(raw)} ≠ {(stride + 1) * h}")
    out = bytearray()
    prev = bytearray(stride)
    for y in range(h):
        ft = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1 : (y + 1) * (stride + 1)])
        if ft == 0:
            pass
        elif ft == 1:
            for i in range(4, stride):
                line[i] = (line[i] + line[i - 4]) & 0xFF
        elif ft == 2:
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 0xFF
        elif ft == 3:
            for i in range(stride):
                a = line[i - 4] if i >= 4 else 0
                line[i] = (line[i] + (a + prev[i]) // 2) & 0xFF
        elif ft == 4:
            for i in range(stride):
                a = line[i - 4] if i >= 4 else 0
                b = prev[i]
                c = prev[i - 4] if i >= 4 else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                line[i] = (line[i] + pr) & 0xFF
        else:
            raise ValueError(f"坏滤波型 {ft}")
        out += line
        prev = line
    return w, h, bytes(out)


def _rgba(px: bytes, i: int) -> tuple[int, int, int, int]:
    return (px[i * 4], px[i * 4 + 1], px[i * 4 + 2], px[i * 4 + 3])


def check_pixels(app: str, px: bytes) -> None:
    """一枚图标的消费契约 + 账面（纯函数——自检与像素拒面共用同一条路径）。"""
    # 契约 1：透明度落 step=4 网格或 255 端点（八位透明度，不做阈值化）
    bad_a = {a for a in px[3::4] if a != 255 and a % 4 != 0}
    assert not bad_a, f"{app}: alpha 落在网格外 {sorted(bad_a)[:4]}"
    edge = sum(1 for a in px[3::4] if 0 < a < 255)
    assert edge == EDGE_COUNTS[app], f"{app}: 过渡像素 {edge} ≠ {EDGE_COUNTS[app]}（抗锯齿丢失/资产换脸）"
    # 契约 2：量化族 6-bit 量化网格（rgba 全落 step=4 网格或 255 端点）
    if app in QUANTIZED:
        off = [v for i, v in enumerate(px) if i % 4 != 3 and v != 255 and v % 4 != 0]
        assert not off, f"{app}: 量化网格破坏 {len(off)} 字节（首例 {off[0]}）"
    # 账面：墨量（Σ alpha）——轮廓与内容的总墨，掩膜/资产换脸必漂
    ink = sum(px[3::4])
    assert ink == INK_SUMS[app], f"{app}: 墨量 {ink} ≠ {INK_SUMS[app]}（掩膜/资产换脸）"
    # 锚点 ×3
    fo, a_first, a_mid, a_last = ANCHORS[app]
    assert _rgba(px, fo) == a_first, f"{app}: 首着墨锚点 px[{fo}] 漂移"
    assert _rgba(px, S * S // 2) == a_mid, f"{app}: 中心锚点漂移"
    assert _rgba(px, S * S - 1) == a_last, f"{app}: 末像素锚点漂移"
    # 黄金像素哈希（像素级——编码器字节漂移不误伤）
    got = hashlib.sha256(px).hexdigest()
    assert got == GOLDEN_PX_SHA256[app], (
        f"{app}: 黄金像素哈希漂移 {got[:12]}…（源资产/掩膜/glyph/配色/量化语义分叉）"
        "——重产: python3 tools/genohicons.py，有意识核对后更新 GOLDEN_PX_SHA256"
    )


def selftest() -> int:
    apps = list(APPS)
    px_map: dict[str, bytes] = {}

    # —— 结构钉板 + 消费契约（零 PIL）——
    for app in apps:
        w, h, px = png_decode_rgba8(icon_dest(app).read_bytes())
        assert (w, h) == (S, S), f"{app}: 尺寸 {w}×{h} ≠ {S}×{S}"
        px_map[app] = px
        check_pixels(app, px)

    # —— 像素拒面 4：契约检查对「二值化/出网格/锚点与墨量漂移」必须炸 ——
    base = px_map["SETTINGS"]
    fo, a_first, a_mid, _ = ANCHORS["SETTINGS"]
    mid = S * S // 2

    def rej_px(mutate, name):
        try:
            check_pixels("SETTINGS", mutate(base))
        except AssertionError as e:
            assert "黄金像素哈希" not in str(e), f"拒面靠哈希兜底而非契约本身: {name}: {e}"
            return
        raise AssertionError(f"像素拒面失守: {name}")

    rej_px(lambda b: b[:fo * 4 + 3] + bytes([255 if a >= 128 else 0 for a in b[3::4]]) + b[fo * 4:], "过渡像素二值化（alpha ≥128 → 255）")
    rej_px(lambda b: b[:fo * 4 + 3] + bytes([5]) + b[fo * 4 + 4:], "alpha 出网格（4 → 5）")
    rej_px(lambda b: b[:mid * 4] + bytes([1]) + b[mid * 4 + 1:], "量化族 RGB 出网格（中心 R → 1）")
    rej_px(lambda b: b[:mid * 4 + 1] + bytes([(a_mid[1] + 4) & 0xFF]) + b[mid * 4 + 2:], "中心锚点漂移（G ±4）")

    # —— 8 拒面：解码器严格拒绝各种字节级破坏 ——
    good = (OUT_ROOT / "SETTINGS" / "icons" / "icon.png").read_bytes()
    ihdr_off = good.index(b"IHDR") - 4
    idat_off = good.index(b"IDAT") - 4

    def rej(data, name):
        try:
            png_decode_rgba8(data)
        except ValueError:
            return
        raise AssertionError(f"拒面失守: {name}")

    rej(b"\x89PNX\r\n\x1a\n" + good[8:], "坏签名")
    rej(good[:ihdr_off] + struct.pack(">I", 13) + b"IHDR" + good[ihdr_off + 12 :], "IHDR 长度字段坏")
    rej(good[:idat_off] + good[idat_off + 25 :], "IHDR chunk 整体摘除（首 chunk 非 IHDR）")
    rej(good[: idat_off + 8] + b"\x00" + good[idat_off + 9 :], "IDAT 首字节腐蚀（zlib 头坏）")
    rej(good[: len(good) // 2] + good[len(good) // 2 + 40 :], "中部截断 40B")
    rej(
        good[: ihdr_off + 8] + struct.pack(">IIBB", S, S, 8, 2) + good[ihdr_off + 18 :],
        "colortype=2（非 RGBA8）",
    )
    rej(
        good[: ihdr_off + 8] + struct.pack(">IIBB", 107, S, 8, 6) + good[ihdr_off + 18 :],
        "宽 107（尺寸漂移 + 行账面炸）",
    )
    rej(good[: idat_off + 8 + 100] + good[idat_off + 8 + 200 :], "IDAT 腐蚀挖洞 100B（zlib 流断）")
    rej(good[: len(good) // 2], "尾部截断（IDAT 半途而废）")

    # —— PIL 面（在位才跑；缺席打 skip，黄金哈希已兜底） ——
    pil_note = "skip（PIL 缺席——黄金哈希兜底）"
    if Image is not None:
        # gradient_tile 纯函数向量：角恒等 / 对角对称 / 单调 / 合成向量
        t = gradient_tile(10, 8, (31, 143, 255), (0, 199, 190))
        assert t.size == (10, 8) and t.mode == "RGB"
        assert t.getpixel((0, 0)) == (31, 143, 255), "gradient 角 (0,0) ≠ c0"
        assert t.getpixel((9, 7)) == (0, 199, 190), "gradient 角 (w-1,h-1) ≠ c1"
        assert t.getpixel((9, 0)) == t.getpixel((2, 7)), "gradient 等参数线对称性破坏（x+y 同和）"
        row = [t.getpixel((x, 0))[0] for x in range(10)]
        assert all(row[i] >= row[i + 1] for i in range(9)), f"gradient 单调性破坏: {row}"
        t2 = gradient_tile(2, 2, (100, 60, 200), (20, 180, 40))
        assert t2.tobytes() == bytes(
            (100, 60, 200, 60, 120, 120, 60, 120, 120, 20, 180, 40)
        ), f"gradient 2×2 合成向量漂移: {t2.tobytes().hex()}"
        # 量化映射向量（round 银行家舍入 + 255 端点收缩）
        step = 255 // 63

        def _quant(v: int) -> int:
            return round(v / step) * step  # noqa: E501 —— 与生成路径同式

        q = Image.new("L", (10, 1))
        q.putdata([0, 2, 125, 126, 127, 128, 252, 253, 254, 255])
        qv = list(q.point(_quant).tobytes())
        assert qv == [0, 0, 124, 128, 128, 128, 252, 252, 255, 255], f"量化映射漂移: {qv}"
        # 官方整图取 alpha 当白符号形（glyph_from_official_alpha 向量）：峰值 230 归一到 255（115→128 走
        # round 银行家舍入）、零值不动、RGB 一律填白、裁到内容 bbox；峰值已是 255 的源一个字节不改。
        off = Image.new("RGBA", (4, 1), (0, 0, 0, 0))
        off.putdata([(0, 0, 0, 0), (10, 20, 30, 115), (0, 0, 0, 230), (0, 0, 0, 230)])
        ga = glyph_from_official_alpha(off)
        assert ga.size == (3, 1) and ga.tobytes() == bytes((255, 255, 255, 128) + (255, 255, 255, 255) * 2), (
            f"alpha 符号形向量漂移: {ga.tobytes().hex()}"
        )
        off255 = Image.new("RGBA", (2, 1), (0, 0, 0, 0))
        off255.putdata([(9, 9, 9, 7), (0, 0, 0, 255)])
        gb = glyph_from_official_alpha(off255)
        assert gb.tobytes() == bytes((255, 255, 255, 7) + (255, 255, 255, 255)), (
            f"峰值 255 的源被改动: {gb.tobytes().hex()}"
        )
        # 重产像素对拍 ×8（encoder 字节不比——合法漂移面，像素守卫已是黄金哈希）
        import tempfile

        with tempfile.TemporaryDirectory() as td:
            tmp = Path(td)
            o_out, o_repo = OUT_ROOT, REPO
            globals()["OUT_ROOT"], globals()["REPO"] = tmp, tmp
            try:
                # 产物位在重定向期内解析（icon_dest 读当前 REPO/OUT_ROOT）——TERMINAL 的覆盖位也落进临时树，不碰真件。
                tmp_dest = {app: icon_dest(app) for app in APPS}
                for app, spec in APPS.items():
                    make_icon(app, *spec)
            finally:
                globals()["OUT_ROOT"], globals()["REPO"] = o_out, o_repo
            for app in apps:
                w, h, regen = png_decode_rgba8(tmp_dest[app].read_bytes())
                assert (w, h, regen) == (S, S, px_map[app]), (
                    f"{app}: 重产像素对拍 FAIL（源资产/生成器语义分叉）——"
                    "重产: python3 tools/genohicons.py 并随源入册"
                )
        pil_note = "gradient/quant/alpha 符号形向量 + 重产像素对拍 8/8"

    print(
        f"genohicons: selftest ok (8 图标结构钉板 + 契约（八位透明度落网格 + 过渡像素账面 + "
        f"量化族 6-bit 网格 + 墨量账面）+ 黄金像素哈希 ×8 + 锚点 ×3 + 像素拒面 4 + 解码拒面 8；"
        f"PIL 面 {pil_note})"
    )
    return 0


def main() -> int:
    if len(sys.argv) > 1 and sys.argv[1] == "--selftest":
        return selftest()
    for app, spec in APPS.items():
        make_icon(app, *spec)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
