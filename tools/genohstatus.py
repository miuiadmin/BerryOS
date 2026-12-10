#!/usr/bin/env python3
"""生成状态栏与坞的内建图标资产。

产物：`user/berry-appshell/src/status_icons.rs`。

- 状态栏三面（signal/wifi/battery）：八位覆盖率蒙版——取光栅化源件
  （`ohstatus/*.png`）的透明度通道，乘上状态栏图标行的墨色浓度 0.7（OH systemui
  的 opacity）。运行期由前景色着墨，落在任何壁纸上都是对的。
- 导航符号四面（back/home/recents/rotate）：矢量源（`navglyphs/*.svg`）用 resvg 按尺寸
  光栅化成蒙版——导航键大档 96、页签条 72、导航键紧凑档 44、页签条紧凑档 24。
  屏条三键（back/home/recents）的源由**导航键键线格**生成（[`NAV_BOX`] 起一组常量——同一
  光学尺寸、同一线宽；2026-12-02 起，此前三份各定各的），重产时先写回源再光栅；自检按墨迹执法。
- 坞四段：背板带真透明度（#85FAFAFA）、圆角抗锯齿，内嵌 108×108 的应用图标
  （Contacts/Photos/Settings/Terminal——第四位的终端图标是本仓原创，
  `tools/genohicons.py` 自绘；前三段是 OH 官方 app 图标）；四段拼回即整条背板，
  每段仍是独立命中面。不对着壁纸预合成。

用法：
  python3 tools/genohstatus.py             # 重产（硬依赖 PIL；导航符号另依赖 resvg）
  python3 tools/genohstatus.py --selftest  # 门禁自检（零依赖可跑；PIL 与 resvg 都在位时加做重产对拍）
"""
import importlib.util
from io import BytesIO
import hashlib
import re
import struct
import subprocess
import sys
from pathlib import Path

try:
    from PIL import Image, ImageDraw
except ImportError:  # selftest 结构面零依赖可跑；生成路径硬依赖 PIL
    Image = ImageDraw = None

REPO = Path(__file__).resolve().parent.parent
ROOT = REPO / 'user/bins/berry-launcher/ohstatus'
NAVGLYPH = REPO / 'user/bins/berry-launcher/navglyphs'
OUT = REPO / 'user/berry-appshell/src/status_icons.rs'
RESVG = '/opt/homebrew/bin/resvg'
# 应用图标的取用处（crate 内或 appstub——规则单源在 genohicons.icon_dest）：dock 的四枚
# 图标都从那里读。
_gspec = importlib.util.spec_from_file_location('genohicons', REPO / 'tools/genohicons.py')
_genohicons = importlib.util.module_from_spec(_gspec); _gspec.loader.exec_module(_genohicons)


def icon_src(app: str) -> Path:
    return _genohicons.icon_dest(app)


# 复用 mkapp 的宿主侧唯一 BYI1 生产者（大 dock 面走 RLE，防 launcher 二进制膨胀）。
_spec = importlib.util.spec_from_file_location('mkapp', REPO / 'tools/mkapp.py')
_mkapp = importlib.util.module_from_spec(_spec); _spec.loader.exec_module(_mkapp)

# —— 状态栏三面：光栅化源件 → 覆盖率蒙版 ——
# (名字, 光栅化源文件, 宽, 高)。源件是 OH 官方资产（signal/wifi）与本仓按 OH batteryPic
# 几何复刻的 battery 各自的光栅化件（带抗锯齿的透明度通道，溯源钉在 SRC_SHA256）。
STATUS = [('SIGNAL', 'signal.png', 65, 45), ('WIFI', 'wifi.png', 47, 45), ('BATTERY', 'battery.png', 64, 45)]
# 状态栏图标行的墨色浓度：OH systemui 的 opacity=0.7 —— 烘进覆盖率（255·7/10 四舍五入）。
STATUS_INK = 179

# —— 导航符号：矢量源 → 各尺寸蒙版 ——
# 尺寸档（像素）：导航键大档 / 页签条（24vp×3）/ 导航键紧凑档。
NAV_SIZES = {'BIG': 96, 'SMALL': 44, 'TAB': 72, 'TABSMALL': 24}
# 每个符号要出的档（只出桌面实际请求的尺寸）：屏条上的三个键（back/home/recents）走
# 导航键两档，页签条三个位（home/recents/rotate）走页签两档。
NAV_GLYPHS = {'back': ['BIG', 'SMALL'], 'home': ['BIG', 'TAB', 'SMALL', 'TABSMALL'], 'recents': ['BIG', 'TAB', 'SMALL', 'TABSMALL'], 'rotate': ['TAB', 'TABSMALL']}


def status_mask(name: str, src: str, w: int, h: int) -> bytes:
    assert Image is not None  # 生成路径硬依赖 PIL（selftest 结构面零依赖）
    im = Image.open(ROOT / src).convert('RGBA')
    assert im.size == (w, h), f'{src}: {im.size} != {(w, h)}'
    return bytes(min(STATUS_INK, (v * 7 + 5) // 10) for v in im.getchannel('A').getdata())


# —— 导航键键线格（2026-12-02；单一真相源）——
# owner 2026-12-02：「导航栏三个按钮图标大小不一样，很难受，要彻底解决」。根因不在光栅化：三份矢量源
# 各定了各的墨迹框与线宽（返回的折线中心线 18×36、线宽 8；主页圆半径 14；多任务方框 18×18、线宽 6），
# 生成器只把整张 66 画布等比光栅，没有「同一光学尺寸」这一步——大档 96 像素下三枚的墨迹是 38×64、
# 40×40、36×35（在蒙版上量：覆盖率 ≥ 128 的像素，[`ink_bbox`] 的口径；真屏上近白的墨比这瘦一两
# 像素）。自这一刀起三份矢量源由下面的键线格生成（[`nav_svg`]；别手改 navglyphs/*.svg，
# 自检对拍盘上的源与键线格逐字节相同），并在册蒙版按墨迹量着执法（[`keyline_check`]）。
# 定法（画布单位；66 画布 → 96/72/44/24 像素等比）：
NAV_CANVAS = 66
# 方形类（多任务）的键线 = 方框的外沿边长。
NAV_BOX = 36
# 描边类（返回、多任务）共用的线宽。
NAV_STROKE = 7
# 多任务方框的圆角半径（中心线上的半径；外沿半径 = 它加半个线宽）。
NAV_CORNER = 4
# 竖长类（返回的折线）与圆类（主页的空心环、页签条的旋转符号）的键线 = 方形的 20/18——圆与竖长形
# 比方形大一成，看起来才一样大（Material 键线格的配比）。
NAV_TALL = NAV_BOX * 10 / 9
# 返回折线的中心线宽高比 1:2（两臂 45°）。
NAV_CHEVRON_ASPECT = 0.5
# 主页的空心环：外沿直径 = NAV_TALL、线宽 = NAV_STROKE——屏条三枚全是描边形、线宽相等
# （2026-12-03 起 owner 定；此前是与多任务空心方等墨的实心圆）。
# 由键线格生成的三份源；rotate 是页签条的旋转符号（圆类，外沿 = NAV_TALL），手绘件不在键线格的生成面里。
NAV_KEYLINE_GLYPHS = ('back', 'home', 'recents')


def nav_svg(glyph: str) -> str:
    """键线格 → 矢量源（与 navglyphs/<glyph>.svg 逐字节相同）。"""
    c = NAV_CANVAS / 2
    if glyph == 'back':
        hh = (NAV_TALL - NAV_STROKE) / 2
        hw = hh * NAV_CHEVRON_ASPECT
        return (
            '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 %d %d">\n' % (NAV_CANVAS, NAV_CANVAS)
            + '  <path d="M%.4g %.4g L%.4g %.4g L%.4g %.4g" fill="none" stroke="#000000" stroke-width="%g" '
              'stroke-linecap="round" stroke-linejoin="round"/>\n' % (c + hw, c - hh, c - hw, c, c + hw, c + hh, NAV_STROKE)
            + '</svg>\n'
        )
    if glyph == 'home':
        return (
            '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 %d %d">\n' % (NAV_CANVAS, NAV_CANVAS)
            + '  <circle cx="%g" cy="%g" r="%.4g" fill="none" stroke="#000000" stroke-width="%g"/>\n'
            % (c, c, (NAV_TALL - NAV_STROKE) / 2, NAV_STROKE)
            + '</svg>\n'
        )
    if glyph == 'recents':
        half = (NAV_BOX - NAV_STROKE) / 2
        return (
            '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 %d %d">\n' % (NAV_CANVAS, NAV_CANVAS)
            + '  <rect x="%.4g" y="%.4g" width="%.4g" height="%.4g" rx="%g" fill="none" stroke="#000000" stroke-width="%g"/>\n'
              % (c - half, c - half, 2 * half, 2 * half, NAV_CORNER, NAV_STROKE)
            + '</svg>\n'
        )
    raise KeyError(glyph)


def sync_nav_glyphs() -> None:
    """把键线格生成的三份源写回 navglyphs/（重产的第一步：源先入册，再光栅）。"""
    for glyph in NAV_KEYLINE_GLYPHS:
        (NAVGLYPH / f'{glyph}.svg').write_text(nav_svg(glyph))


def ink_bbox(rows: bytes, px: int, thr: int = 128):
    """px×px 蒙版的墨迹外沿（覆盖率 ≥ thr 的像素的最小/最大行列，含端点）；全空返 None。"""
    xs, ys = [], []
    for i, v in enumerate(rows):
        if v >= thr:
            xs.append(i % px)
            ys.append(i // px)
    if not xs:
        return None
    return min(xs), min(ys), max(xs), max(ys)


def _near(got: float, want: float, tol: float) -> bool:
    return abs(got - want) <= tol


def keyline_check(name: str, rows: bytes) -> None:
    """一枚导航符号蒙版对键线格的执法（纯函数，零依赖——量的是在册蒙版本身）：
    墨迹外沿的宽高等于键线 × 尺寸/66（容一个像素的光栅取整），墨迹框的中心落在画布中心，
    描边类的线宽相等（量中行从左沿起的实墨长：方框的左边、圆环的左弧）。不对即抛——换了源没过
    键线格、或手改了源，都在这里红。"""
    glyph, tier = name[len('NAV_'):].rsplit('_', 1)
    glyph = glyph.lower()
    if glyph not in NAV_KEYLINE_GLYPHS + ('rotate',):
        return
    px = MASK_DIM[name][0]
    s = px / NAV_CANVAS
    box = ink_bbox(rows, px)
    assert box is not None, f'{name} 全空'
    x0, y0, x1, y1 = box
    w, h = x1 - x0 + 1, y1 - y0 + 1
    mid = (px - 1) / 2
    assert _near((x0 + x1) / 2, mid, 1) and _near((y0 + y1) / 2, mid, 1), (
        f'{name} 墨迹框 {box} 不以画布中心 ({mid:.1f},{mid:.1f}) 为中心'
    )
    if glyph == 'back':
        want_h = NAV_TALL * s
        want_w = (NAV_STROKE + (NAV_TALL - NAV_STROKE) * NAV_CHEVRON_ASPECT) * s
    elif glyph == 'home':
        want_h = want_w = NAV_TALL * s
    elif glyph == 'recents':
        want_h = want_w = NAV_BOX * s
    else:  # rotate：圆类，箭头不出圆环的外沿
        want_h = want_w = NAV_TALL * s
    assert _near(w, want_w, 1) and _near(h, want_h, 1), (
        f'{name} 墨迹 {w}×{h} 不在键线上（应 {want_w:.1f}×{want_h:.1f}）'
    )
    if glyph in ('recents', 'home'):
        # 描边类的线宽：中行从左沿起的实墨长（方框的左边、圆环的左弧在中行都是竖直段）。
        run = 0
        for x in range(x0, px):
            if rows[(y0 + y1) // 2 * px + x] >= 128:
                run += 1
            else:
                break
        assert _near(run, NAV_STROKE * s, 1), f'{name} 线宽 {run} 不在键线上（应 {NAV_STROKE * s:.1f}）'


def nav_mask(glyph: str, px: int) -> bytes:
    """矢量源经 resvg 光栅化成 px×px 的蒙版（透明度通道 = 覆盖率）。"""
    import tempfile
    assert Image is not None
    with tempfile.TemporaryDirectory() as td:
        png = Path(td) / f'{glyph}-{px}.png'
        r = subprocess.run(
            [RESVG, '--width', str(px), '--height', str(px), str(NAVGLYPH / f'{glyph}.svg'), str(png)],
            capture_output=True,
        )
        assert r.returncode == 0 and png.exists(), f'resvg {glyph} {px}px 失败: {r.stderr[:200]}'
        return bytes(Image.open(png).convert('RGBA').getchannel('A').getdata())


# —— 坞：背板带真透明度，内嵌应用图标 ——
# PhoneSmartDock 2x 源：668×156、radius44、padding24、icon108、gap62.67→63；目标 3x =
# 1002×234 由运行期按 1.5× 滤波采样。第四位随 dock 换项 MMS→TERMINAL 取终端图标。
DOCK_ORDER = ['CONTACTS', 'PHOTOS', 'SETTINGS', 'TERMINAL']
DOCK_ICON_X = [24, 195, 366, 537]
DOCK_SEG_X = [0, 167, 334, 501]
DOCK_SEG_W = 167
DOCK_ALPHA = 0x85  # 官方 #85FAFAFA


def dock_segments():
    assert Image is not None
    W, H = 668, 156
    # 圆角背板的覆盖率：四倍超采样后盒式缩小（抗锯齿），乘上背板透明度。
    SS = 4
    mask = Image.new('L', (W * SS, H * SS), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, W * SS - 1, H * SS - 1], radius=44 * SS, fill=255)
    alpha = mask.resize((W, H), Image.Resampling.BOX).point(lambda v: v * DOCK_ALPHA // 255)
    pill = Image.new('RGBA', (W, H), (250, 250, 250, 0))
    pill.putalpha(alpha)
    for app, x0 in zip(DOCK_ORDER, DOCK_ICON_X):
        icon = Image.open(icon_src(app)).convert('RGBA').resize((108, 108), Image.Resampling.LANCZOS)
        # 5-bit/channel 量化：视觉不变级差，RLE 段数大幅下降（rootfs 帽纪律）。
        icon = icon.point(lambda v: min(255, round(v / 8) * 8))
        pill.alpha_composite(icon, (x0, (H - 108) // 2))
    return [pill.crop((x, 0, x + DOCK_SEG_W, H)) for x in DOCK_SEG_X]


def emit_mask(lines, name: str, w: int, h: int, rows: bytes) -> None:
    lines += [f'pub const {name}_W: u32 = {w};', f'pub const {name}_H: u32 = {h};', f'pub const {name}_MASK: [u8; {w * h}] = [']
    for i in range(0, len(rows), 20):
        lines.append('    ' + ', '.join('0x%02X' % v for v in rows[i:i + 20]) + ',')
    lines += ['];', '']


def emit_byi(lines, name: str, img) -> None:
    bio = BytesIO(); img.save(bio, format='PNG'); blob = _mkapp.png_to_byi(bio.getvalue(), f'{name}.png')
    w, h = img.size
    lines += [f'pub const {name}_W: u32 = {w};', f'pub const {name}_H: u32 = {h};', f'pub const {name}_BYI: [u8; {len(blob)}] = [']
    for i in range(0, len(blob), 24):
        lines.append('    ' + ', '.join('0x%02X' % b for b in blob[i:i + 24]) + ',')
    lines += ['];', '']


def build() -> str:
    """重产 status_icons.rs 全文（供 main 写盘与 selftest 重产对拍共用）。"""
    lines = [
        '//! 由 tools/genohstatus.py 生成——勿手改。',
        '//! 状态栏三面与导航符号四面 = 八位覆盖率蒙版（signal/wifi 取 OpenHarmony 官方资产的光栅化件、',
        '//! battery 与导航符号是本仓按官方几何复刻或自绘）；坞四段 = 带真透明度的背板内嵌应用图标',
        '//!（dock 三段图标 = OH 官方 app 图标、第四段 = 本仓原创终端图标）。',
        '',
        f'/// 状态栏图标行的墨色浓度（OH systemui 的 opacity=0.7）——烘进状态栏三枚蒙版的覆盖率。',
        f'pub const STATUS_INK: u8 = {STATUS_INK};',
        '',
    ]
    for name, src, w, h in STATUS:
        emit_mask(lines, name, w, h, status_mask(name, src, w, h))
    for glyph, tiers in NAV_GLYPHS.items():
        for tier in tiers:
            px = NAV_SIZES[tier]
            emit_mask(lines, f'NAV_{glyph.upper()}_{tier}', px, px, nav_mask(glyph, px))
    for i, img in enumerate(dock_segments()):
        emit_byi(lines, f'DOCK{i}', img)
    return '\n'.join(lines)  # 与在册产物同形（无尾换行——尾已留空行分隔）


def main() -> int:
    if len(sys.argv) > 1 and sys.argv[1] == '--selftest':
        return selftest()
    # 重产的硬依赖先查、停在写盘之前：下一步 sync_nav_glyphs 会先把三份矢量源写回盘，PIL 或 resvg
    # 缺了才在后面的光栅里炸，源就落了半截。
    assert Image is not None, '重产硬依赖 PIL（--selftest 的结构面零依赖）；装齐再跑'
    assert Path(RESVG).exists(), f'重产硬依赖 resvg（{RESVG}）；装齐再跑'
    sync_nav_glyphs()  # 键线格 → 三份矢量源先入册，再光栅进产物
    OUT.write_text(build())
    print(f'genohstatus: {OUT} ({OUT.stat().st_size}B)')
    return 0


# ---- selftest（a-3 U4 门禁化纪律；genohwallpaper/genohicons --selftest 同位） ----
#
# - 结构钉板（零依赖，re 解析在册产物）：蒙版 W/H 头钉 + MASK 数组类型钉 ×10 + BYI 数组
#   长度钉 ×4 + 生成器头注在席（勿手改契约）。
# - 蒙版语义钉：每枚有墨、有过渡像素（0 < v < 最大值——抗锯齿在场的证据）、四角透明；
#   状态栏三面的最大值 = 墨色浓度（179，不是 255）、导航符号的最大值 = 255；黄金哈希 ×10。
# - 坞 wire 语义（对读 berry-gfx icon.rs decode 与 mkapp 编码契约）：magic BYI1 + ver=1/flags=0 +
#   尺寸 167×156 + RLE 走查 Σcount==w*h + count≥1 + 帧尾恰尽；解码后背板带真透明度（背板内点
#   = #85FAFAFA、角外全透明、圆角上有过渡透明度）；黄金 sha256 ×4。
# - 溯源钉：输入源 sha256 实测对账（3 状态 png + 4 导航 svg + CONTACTS 与 TERMINAL 图标）——
#   换源不重产即炸。
# - 第四段负钉：DOCK3 不得等于烘 MMS 图标的旧哈希（探索 D01：终端格曾画成消息应用的图）。
# - 拒面 11：W 头钉 / MASK 类型钉 / 短 token / 墨色浓度头钉 / BYI 长度钉 / BYI magic 破坏 /
#   RLE Σcount 破坏（文本 7）+ 覆盖率超过墨色浓度 / 蒙版被二值化 / 坞背板被二值化（像素 3）+
#   溯源篡改（1）。
# - PIL 与 resvg 都在位时：build() 重产 ↔ 在册文件逐字节对拍（真漂移守卫）；缺席打 skip
#   不 FAIL（黄金哈希兜底）。

GOLDEN_MASK = {
    'SIGNAL': '580c2f98f81d8e55af1b19c2cc343089047a08649759579d93aafe50df519843',
    'WIFI': 'e9b1ee6a5683f0bb561196f4d6475dcab4d67e9642df002347723ccd958062bf',
    'BATTERY': 'ef9ad91c8e10bcab67e63cf0bacc70c0874ab881f173cff97f9d234f3f8daebc',
    'NAV_BACK_BIG': '865a7880feed2ccc60058da1fe58a57773db4da6699ee851cd6146d1613c6b9a',
    'NAV_BACK_SMALL': '710bab18ed6d9175e1dceb6e7a0a4dc83afe8d6057a7b336484df110dbd2ab6d',
    'NAV_HOME_BIG': 'f67c5f82b9faa419f4140e082f39443c2f6aee5dbda1df808b840a646c7af8c6',
    'NAV_HOME_TAB': '592a3e6721157d246c13e86e0959fe357f2b9e7c64b1980bee0888033e93ecbc',
    'NAV_HOME_SMALL': '8c8677552dbc8d1d4937e95c6ef50b6957c5ecc3a37c2fff056479efb8391f37',
    'NAV_HOME_TABSMALL': 'fac54b23931ed220f8d1c628b546a9168a6cd3e59d19c2b2dc2b196864535cda',
    'NAV_RECENTS_BIG': '07624f17e4763312b91ce676b4e8521b9d05e5304c602951283eda94c2673cd3',
    'NAV_RECENTS_TAB': 'a8ba226d57e6bbe91f7c1a50eec0f854fbf7faecc0d9e66993c440e055334d9d',
    'NAV_RECENTS_SMALL': 'f597bbe2f22f626b8f5edd888f49911e6c71236d1df432f1c82c1045a3b2929b',
    'NAV_RECENTS_TABSMALL': 'fb31ec9cc2c66407cbc5cf027ae0e9d0105435589177362b340b00ed1f73c901',
    'NAV_ROTATE_TAB': 'bbedea0ad456b1b1795349055725ad60f9b99019cc4c7105d8bd834a2913d6be',
    'NAV_ROTATE_TABSMALL': 'ca4c69ab222d854c02ac1a061f15fc0dafabcbbfc8838e8f01401ad116c3c9f5',
}
GOLDEN_BYI = {
    'DOCK0': 'c5ea5b7aabba61bbe3f4b488f3211b495fc597dc8fecdf5483aa1b11498a68d5',
    'DOCK1': '8604b53a503a66fdd8e45abe630e0c98496f91523f3b166e30d5b1b16ae604ed',
    'DOCK2': '1c075a07225db7b5782e49b79448b6937500619cd4cd89245a97e2637f0df6cd',
    'DOCK3': 'ba3c6eb2fa9089b07ab4bd319e7e9eafc58c035466b9742794cc8ad1670a9c06',
}
MASK_NAMES = [n for n, _, _, _ in STATUS] + [f'NAV_{g.upper()}_{t}' for g, ts in NAV_GLYPHS.items() for t in ts]
MASK_DIM = {n: (w, h) for n, _, w, h in STATUS}
MASK_DIM.update({f'NAV_{g.upper()}_{t}': (NAV_SIZES[t], NAV_SIZES[t]) for g, ts in NAV_GLYPHS.items() for t in ts})
MAX_OF = {n: (STATUS_INK if n in [s[0] for s in STATUS] else 255) for n in MASK_NAMES}
# 溯源钉：输入源文件 sha256。状态 png 相对 ROOT；导航 svg 相对 NAVGLYPH；图标条目 ICON/<应用 ID>
# 取 genohicons.icon_dest 的那一处。
SRC_SHA256 = {
    'ROOT/signal.png': '3f8c91e8596f7a0e8dc5956dce79d9d08960c209b9a8bf82def0e7bf1da118e0',
    'ROOT/wifi.png': '290af7ea548752bdeae0f0c8da088fe73d744872eb93aade61adfcb56802e8ad',
    'ROOT/battery.png': '702b2ebd21c38b491aafb44f16e8b63b55892b7ab2856e76d6d4f145aae10ee9',
    'NAVGLYPH/back.svg': 'c9b8a6f6c5d6589305a73a703ae9efeae746fb372317e788fde1a1b37e7543ad',
    'NAVGLYPH/home.svg': '4e08d034b62c99c6748793b9cd4bbaa841ad8f2bb4b3ecea59dfab41d61afc37',
    'NAVGLYPH/recents.svg': '4536698ef9f08d4e2421478d41b56d5963a0adb553da8f47669225684bd050c2',
    'NAVGLYPH/rotate.svg': '055cefc18f55b868493c8ed30e130fd05efa29383ed743600e3c43b6159de3e3',
    'ICON/CONTACTS': '29485f5d642c27ed73134d09a9669a881c8970a7b658c0658c25a86d2ea66d19',
    'ICON/TERMINAL': '480d0292f2de157b74f8b2b8bcce6b4986d1d4b70c9c6789e88661ae575d7de1',
}

# 第四段烘 MMS 图标时的旧 wire sha256（换项 TERMINAL 之前；只作负钉，不得再等于它）。
OLD_DOCK3_MMS_BYI_SHA256 = 'da97bb0e20bfb4bf106f5052f20343bdae33501befe3426945d99b3250757613'

_DOCK_DIM = (167, 156)
_DOCK_LEN = {'DOCK0': 11650, 'DOCK1': 8752, 'DOCK2': 10810, 'DOCK3': 12952}
_TOKEN32 = re.compile(r'^0x[0-9A-F]{8}$')
_TOKEN8 = re.compile(r'^0x[0-9A-F]{2}$')


def _tokens(body: str) -> list:
    return [t.strip() for line in body.split('\n') for t in line.rstrip(',').split(',')]


def _mask_bytes(text: str, name: str) -> bytes:
    """在册蒙版严格解析 + 语义钉；结构或契约破坏即抛。"""
    w, h = MASK_DIM[name]
    for dim, want in (('W', w), ('H', h)):
        pin = 'pub const %s_%s: u32 = %d;' % (name, dim, want)
        if pin not in text:
            raise ValueError('头钉漂移: %r 不在席' % pin)
    m = re.search(r'pub const %s_MASK: \[u8; (\d+)\] = \[\n(.*?)\n\];' % name, text, re.S)
    if m is None:
        raise ValueError('%s_MASK 数组缺席' % name)
    if int(m.group(1)) != w * h:
        raise ValueError('%s 类型钉漂移: %s != %d' % (name, m.group(1), w * h))
    toks = _tokens(m.group(2))
    out = bytearray()
    for t in toks:
        if not _TOKEN8.match(t):
            raise ValueError('%s_MASK 坏 token 形: %r' % (name, t))
        out.append(int(t, 16))
    if len(out) != w * h:
        raise ValueError('%s_MASK 像素数 %d != 帽 %d' % (name, len(out), w * h))
    check_mask(name, bytes(out))
    return bytes(out)


def check_mask(name: str, rows: bytes) -> None:
    """一枚蒙版的消费契约（纯函数——自检与像素拒面共用同一条路径）。"""
    w, h = MASK_DIM[name]
    top = MAX_OF[name]
    over = [v for v in rows if v > top]
    assert not over, '%s 覆盖率超过墨色浓度 %d（首例 %d）' % (name, top, over[0] if over else -1)
    assert max(rows) == top, '%s 最大覆盖率 %d != 墨色浓度 %d（墨丢了）' % (name, max(rows), top)
    edge = sum(1 for v in rows if 0 < v < top)
    assert edge > 0, '%s 没有过渡像素（抗锯齿被二值化掉了）' % name
    assert rows[0] == 0 and rows[-1] == 0, '%s 角上不透明（蒙版没有留白）' % name


def _byi_bytes(text: str, name: str) -> bytes:
    m = re.search(r'pub const %s_BYI: \[u8; (\d+)\] = \[\n(.*?)\n\];' % name, text, re.S)
    if m is None:
        raise ValueError('%s_BYI 数组缺席' % name)
    if int(m.group(1)) != _DOCK_LEN[name]:
        raise ValueError('%s 长度钉漂移: %s != %d' % (name, m.group(1), _DOCK_LEN[name]))
    toks = _tokens(m.group(2))
    out = bytearray()
    for t in toks:
        if not _TOKEN8.match(t):
            raise ValueError('%s_BYI 坏 token 形: %r' % (name, t))
        out.append(int(t, 16))
    if len(out) != _DOCK_LEN[name]:
        raise ValueError('%s 字节数 %d != 声明' % (name, len(out)))
    b = bytes(out)
    # BYI wire 语义（对读 user/berry-gfx icon.rs decode + mkapp 编码契约）：
    # magic/ver/flags/尺寸/RLE 走查——结构破坏即抛（拒面与正检同一条路径）。
    if b[:4] != b'BYI1':
        raise ValueError('%s magic 破坏: %r' % (name, b[:4]))
    if b[4] != 1 or b[5] != 0:
        raise ValueError('%s ver/flags 破坏: %d/%d' % (name, b[4], b[5]))
    w, h = struct.unpack('<HH', b[6:10])
    if (w, h) != _DOCK_DIM:
        raise ValueError('%s 尺寸破坏: %dx%d' % (name, w, h))
    off, total, cmin = 10, 0, None
    while off + 6 <= len(b):
        (c,) = struct.unpack('<H', b[off:off + 2])
        total += c
        if cmin is None or c < cmin:
            cmin = c
        off += 6
    if off != len(b):
        raise ValueError('%s RLE 帧尾拖尾 %dB' % (name, len(b) - off))
    if total != w * h:
        raise ValueError('%s Σcount=%d != %d' % (name, total, w * h))
    if cmin is None or cmin < 1:
        raise ValueError('%s 零长 RLE 段' % name)
    return b


def _byi_pixels(b: bytes) -> list:
    """BYI1 游程展开成像素列表（直透明度 ARGB——线上的值，不预乘）。"""
    px, off = [], 10
    while off + 6 <= len(b):
        (c,) = struct.unpack('<H', b[off:off + 2])
        (v,) = struct.unpack('<I', b[off + 2:off + 6])
        px.extend([v] * c)
        off += 6
    return px


def parse_artifact(text: str):
    """在册产物严格解析：蒙版 ×12 + BYI 体 ×4；结构破坏即抛。"""
    if 'pub const STATUS_INK: u8 = %d;' % STATUS_INK not in text:
        raise ValueError('墨色浓度头钉漂移')
    masks = {n: _mask_bytes(text, n) for n in MASK_NAMES}
    byi = {n: _byi_bytes(text, n) for n in _DOCK_LEN}
    for n, b in byi.items():
        check_dock(n, _byi_pixels(b))
    return masks, byi


def check_dock(name: str, px: list) -> None:
    """一段坞面的消费契约：背板带真透明度、圆角抗锯齿、没有二值化。"""
    w, h = _DOCK_DIM
    at = lambda x, y: px[y * w + x]
    # 背板内（图标之外）= #85FAFAFA——真透明度，不再对着壁纸预合成。
    assert at(2, h // 2) == (DOCK_ALPHA << 24) | 0xFA_FA_FA, '%s 背板内点 %#x 不是 #85FAFAFA' % (name, at(2, h // 2))
    # 圆角外全透明：整条背板的圆角只在两端——首段的左上/左下角、末段的右上/右下角。
    ends = {'DOCK0': [(0, 0), (0, h - 1)], 'DOCK3': [(w - 1, 0), (w - 1, h - 1)]}.get(name, [])
    for (x, y) in ends:
        assert at(x, y) >> 24 == 0, '%s 圆角外 (%d,%d) 不透明' % (name, x, y)
    # 圆角上有过渡透明度（0 < alpha < 背板透明度）——抗锯齿在场的证据；中段两段
    # 没有圆角，一个过渡像素都不该有。
    corner = sum(1 for y in range(44) for x in list(range(44)) + list(range(w - 44, w)) if 0 < (at(x, y) >> 24) < DOCK_ALPHA)
    corner += sum(1 for y in range(h - 44, h) for x in list(range(44)) + list(range(w - 44, w)) if 0 < (at(x, y) >> 24) < DOCK_ALPHA)
    if ends:
        assert corner > 0, '%s 圆角上没有过渡透明度（背板被二值化）' % name
    else:
        assert corner == 0, '%s 没有圆角却有 %d 个过渡透明度像素' % (name, corner)


def _sha(b: bytes) -> str:
    return hashlib.sha256(b).hexdigest()


def _src_path(key: str) -> Path:
    base, rel = key.split('/', 1)
    if base == 'ICON':
        return icon_src(rel)
    return {'ROOT': ROOT, 'NAVGLYPH': NAVGLYPH}[base] / rel


def _src_probe():
    """溯源对账独立探针（拒面复用同一条对账路径——勿长第二套）。"""
    for key, want in SRC_SHA256.items():
        got = _sha(_src_path(key).read_bytes())
        assert got == want, '溯源漂移 %s: %s… != 在册（换源须重产入册）' % (key, got[:12])


def _rle_count_break(t: str) -> str:
    # DOCK0 段体首个 RLE 段（头 10B 后 count LE u16）：count+1 破 Σcount。
    m = re.search(r'DOCK0_BYI: \[u8; \d+\] = \[\n(.*?)\n\];', t, re.S)
    toks = _tokens(m.group(1))
    c0 = int(toks[10], 16) | (int(toks[11], 16) << 8)
    c1 = (c0 + 1) & 0xFFFF
    toks[10], toks[11] = '0x%02X' % (c1 & 0xFF), '0x%02X' % (c1 >> 8)
    body = '\n'.join('    ' + ', '.join(toks[i:i + 24]) + ',' for i in range(0, len(toks), 24))
    return t[:m.start(1)] + body + t[m.end(1):]


def selftest() -> int:
    art = OUT.read_text(encoding='utf-8')
    assert '由 tools/genohstatus.py 生成' in art, '生成器头注缺席（勿手改在册产物）'
    masks, byi = parse_artifact(art)  # 拒面零容忍：结构坏即抛

    # —— 蒙版黄金哈希 ——
    for n, rows in masks.items():
        got = _sha(rows)
        assert got == GOLDEN_MASK[n], (
            '%s 黄金哈希漂移 %s…（源资产/墨色浓度/尺寸语义分叉）——'
            '重产: python3 tools/genohstatus.py，有意识核对后更新 GOLDEN_MASK' % (n, got[:12])
        )

    # —— BYI 黄金哈希（wire 语义已由 parse_artifact 内走查） ——
    for n, b in byi.items():
        got = _sha(b)
        assert got == GOLDEN_BYI[n], (
            '%s 黄金哈希漂移 %s…（dock 几何/图标源/量化语义分叉）——'
            '重产: python3 tools/genohstatus.py，有意识核对后更新 GOLDEN_BYI' % (n, got[:12])
        )

    # —— 导航键键线格（零依赖）：盘上的三份矢量源与键线格生成的逐字节相同；十二枚导航蒙版的墨迹
    #    （外沿宽高、居中、方框线宽）都在键线上。 ——
    for glyph in NAV_KEYLINE_GLYPHS:
        on_disk = (NAVGLYPH / f'{glyph}.svg').read_text(encoding='utf-8')
        assert on_disk == nav_svg(glyph), (
            '导航符号源漂移 %s.svg：与键线格生成的不一致——别手改源；改键线格常量后跑 '
            'python3 tools/genohstatus.py 重产并随源入册' % glyph
        )
    nav_names = [n for n in masks if n.startswith('NAV_')]
    assert len(nav_names) == 12, '导航蒙版数 %d != 12（屏条三键 + 页签三位）' % len(nav_names)
    for n in nav_names:
        keyline_check(n, masks[n])

    # —— 拒面：墨迹不在键线上的蒙版被 keyline_check 拒（合成蒙版，各走各的断言）——
    def _disc(px, d, cx=None, cy=None):
        cx = (px - 1) / 2 if cx is None else cx
        cy = (px - 1) / 2 if cy is None else cy
        return bytes(255 if (x - cx) ** 2 + (y - cy) ** 2 <= (d / 2) ** 2 else 0 for y in range(px) for x in range(px))

    def _ring(px, outer, stroke):
        lo, hi = (px - outer) / 2, (px + outer) / 2
        t = stroke / 2
        out = bytearray(px * px)
        for y in range(px):
            for x in range(px):
                if lo <= x < hi and lo <= y < hi and not (lo + stroke <= x < hi - stroke and lo + stroke <= y < hi - stroke):
                    out[y * px + x] = 255
        return bytes(out)

    def _bar(px, w, h):
        out = bytearray(px * px)
        x0, y0 = int((px - w) / 2), int((px - h) / 2)
        for y in range(y0, y0 + h):
            for x in range(x0, x0 + w):
                out[y * px + x] = 255
        return bytes(out)

    def rej_keyline(name, rows, words):
        try:
            keyline_check(name, rows)
        except AssertionError as e:
            assert any(word in str(e) for word in words), '%s: %s' % (name, e)
            return
        raise AssertionError('键线格拒面失守: %s' % name)

    big = NAV_SIZES['BIG']
    s = big / NAV_CANVAS
    rej_keyline('NAV_HOME_BIG', _disc(big, NAV_TALL * s + 6), ('不在键线上',))
    rej_keyline('NAV_HOME_BIG', _disc(big, NAV_TALL * s, cx=(big - 1) / 2 + 3), ('中心',))
    rej_keyline('NAV_HOME_BIG', _disc(big, NAV_TALL * s), ('线宽',))
    rej_keyline('NAV_HOME_BIG', _ring(big, int(NAV_TALL * s), NAV_STROKE * s - 4), ('线宽',))
    rej_keyline('NAV_BACK_BIG', _bar(big, 6, int(NAV_TALL * s) + 4), ('不在键线上',))
    rej_keyline('NAV_RECENTS_BIG', _ring(big, int(NAV_BOX * s), NAV_STROKE * s - 4), ('线宽',))
    rej_keyline('NAV_RECENTS_SMALL', _ring(NAV_SIZES['SMALL'], int(NAV_BOX * NAV_SIZES['SMALL'] / NAV_CANVAS), 2), ('线宽',))

    # —— 第四段负钉（探索 D01）：DOCK3 曾烘 MMS 的图标，换项 TERMINAL 后不得回到旧哈希 ——
    assert GOLDEN_BYI['DOCK3'] != OLD_DOCK3_MMS_BYI_SHA256, 'DOCK3 黄金哈希退回烘 MMS 图标的旧值（终端格张冠李戴）'
    assert _sha(byi['DOCK3']) != OLD_DOCK3_MMS_BYI_SHA256, 'DOCK3 在册产物仍是烘 MMS 图标的旧段（未重产）'

    # —— 溯源钉：输入源 sha256 实测对账 ——
    _src_probe()

    # —— 文本拒面 7：parse_artifact 严格拒绝各种结构破坏 ——
    m = re.search(r'SIGNAL_MASK: \[u8; 2925\] = \[\n(    .*)', art)
    first_tok = m.group(1).strip().rstrip(',').split(',')[0].strip()

    def rej(mutate, name):
        try:
            parse_artifact(mutate(art))
        except (ValueError, AssertionError) as e:
            assert '黄金哈希' not in str(e), '拒面靠哈希兜底而非契约本身: %s: %s' % (name, e)
            return
        raise AssertionError('拒面失守: %s' % name)

    rej(lambda t: t.replace('pub const SIGNAL_W: u32 = 65;', 'pub const SIGNAL_W: u32 = 64;'), 'W 头钉漂移')
    rej(lambda t: t.replace('SIGNAL_MASK: [u8; 2925]', 'SIGNAL_MASK: [u8; 2900]'), 'MASK 类型钉漂移')
    rej(lambda t: t.replace(first_tok + ',', first_tok[2:] + ',', 1), '短 token（剥 0x）')
    rej(lambda t: t.replace('pub const STATUS_INK: u8 = %d;' % STATUS_INK, 'pub const STATUS_INK: u8 = 180;'), '墨色浓度头钉漂移')
    rej(lambda t: t.replace('DOCK0_BYI: [u8; %d]' % _DOCK_LEN['DOCK0'], 'DOCK0_BYI: [u8; %d]' % (_DOCK_LEN['DOCK0'] - 1)), 'BYI 长度钉漂移')
    rej(lambda t: t.replace('    0x42, 0x59, 0x49, 0x31,', '    0x43, 0x59, 0x49, 0x31,', 1), 'BYI magic 破坏（B→C）')
    rej(_rle_count_break, 'RLE Σcount 破坏（首段 count+1）')

    # —— 像素拒面 3：契约检查本身拒绝「超过墨色浓度」「蒙版被二值化」「背板被二值化」 ——
    sig = masks['SIGNAL']

    def rej_px(check, arg, name, words):
        try:
            check(*arg)
        except AssertionError as e:
            assert any(word in str(e) for word in words), '%s: %s' % (name, e)
            return
        raise AssertionError('像素拒面失守: %s' % name)

    rej_px(check_mask, ('SIGNAL', bytes(STATUS_INK + 1 if v == STATUS_INK else v for v in sig)), '覆盖率超过墨色浓度', ('超过墨色浓度',))
    rej_px(check_mask, ('SIGNAL', bytes(STATUS_INK if v >= STATUS_INK // 2 else 0 for v in sig)), '蒙版被二值化', ('没有过渡像素',))
    dock0 = _byi_pixels(byi['DOCK0'])
    rej_px(
        check_dock,
        ('DOCK0', [(0xFF << 24 if v >> 24 else 0) | (v & 0xFF_FF_FF) for v in dock0]),
        '坞背板被二值化',
        ('背板内点', '过渡透明度'),
    )

    # —— 拒面：溯源篡改（源文件 +1 字节 → 对账炸；还原在 finally） ——
    saved = (ROOT / 'signal.png').read_bytes()
    try:
        (ROOT / 'signal.png').write_bytes(saved + b'\x00')
        try:
            _src_probe()
            raise AssertionError('拒面失守: 溯源篡改未炸')
        except AssertionError as e:
            if '拒面失守' in str(e):
                raise
            assert '溯源漂移' in str(e), '预期溯源漂移，得 %s' % e
    finally:
        (ROOT / 'signal.png').write_bytes(saved)

    # —— 重产对拍（PIL 与 resvg 都在位才跑；缺席打 skip，黄金哈希已兜底） ——
    note = 'skip（PIL 或 resvg 缺席——黄金哈希兜底）'
    if Image is not None and Path(RESVG).exists():
        regen = build()
        assert regen == art, (
            '重产对拍 FAIL：在册 status_icons.rs != 生成器重产——'
            '重产: python3 tools/genohstatus.py 并随源入册'
        )
        note = 'repro byte-equal'
    print(
        'genohstatus: selftest ok (%d 蒙版结构钉板 + 语义钉（墨色浓度/过渡像素/四角透明）+ 黄金哈希 ×%d + '
        'BYI wire 走查 ×4（magic/ver/尺寸/Σcount/帧尾）+ 背板真透明度 ×4 + 黄金 sha256 ×4 + 溯源 %d + '
        '拒面 11 + 导航键键线格（源对拍 %d、蒙版墨迹 ×12、拒面 7）；重产对拍 %s)' % (
            len(MASK_NAMES), len(MASK_NAMES), len(SRC_SHA256), len(NAV_KEYLINE_GLYPHS), note)
    )
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
