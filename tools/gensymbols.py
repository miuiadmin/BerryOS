#!/usr/bin/env python3
"""生成系统符号包——全系统一份的界面符号（应用内图标）。

产物：`user/berry-ui/symbols/BerrySymbols-Regular.bin`。服务管理器把它和系统字库装进同一枚只读 VMO、映进每个
图形进程（`user/bins/svcmgr/src/fontgift.rs`），界面库按图标号与请求尺寸从里面取蒙版
（`user/berry-ui/src/symbols.rs`）。应用二进制里不带符号表。

- 符号的几何只有一个家——矢量源 `user/berry-ui/symbols/svg/*.svg`（本仓自绘的原创几何：24 单位画布、线宽 2、
  圆头圆角；齿轮、星形与两枚圆弧箭头的坐标由仓外留档脚本算出后写死在 SVG 里）。
- 用 resvg 按尺寸光栅化成八位覆盖率蒙版，尺寸三档 24、48、72 像素：界面库的悬浮按钮图标 24 像素、
  步骤点与下拉指示 48 像素、24vp 的图标节点 72 像素（密度 3）。蒙版不做运行期缩放——请求的
  尺寸没有就是没有。
- 蒙版按墨迹框裁存（字形位图按边界框存的做法）：每条登记请求方框 `bw×bh`、墨迹框的左上偏移
  `ox,oy` 与宽高 `w,h`。包里没有颜色——运行期由节点的前景色着墨。
- 图标号与界面库 `pattern::icons` 同值（本自检对拍 `user/berry-ui/src/pattern.rs`）。

包格式（小端）：16 字节头——魔数 `BYMS`、版本 u16=1、头长 u16=16、条数 u16、保留 u16=0、
总长 u32；其后每条 18 字节——图标号 u16、请求宽 u16、请求高 u16、墨迹宽 u16、墨迹高 u16、
左偏移 u16、上偏移 u16、数据偏移 u32（相对文件开头）；数据在其后，条目按（图标号、请求高、
请求宽）升序。

用法：
  python3 tools/gensymbols.py             # 重产（硬依赖 PIL 与 resvg）
  python3 tools/gensymbols.py --selftest  # 门禁自检（零依赖可跑；PIL 与 resvg 都在位时加做重产对拍）
  python3 tools/gensymbols.py --pin       # 重钉黄金哈希（改了生成器或矢量源、人眼看过新蒙版之后）
"""
import hashlib
import re
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

try:
    from PIL import Image
except ImportError:  # selftest 结构面零依赖可跑；生成路径硬依赖 PIL
    Image = None

REPO = Path(__file__).resolve().parent.parent
SRC = REPO / 'user/berry-ui/symbols/svg'
OUT = REPO / 'user/berry-ui/symbols/BerrySymbols-Regular.bin'
PATTERN = REPO / 'user/berry-ui/src/pattern.rs'
RESVG = '/opt/homebrew/bin/resvg'

MAGIC = b'BYMS'
VERSION = 1
HEAD = 16
ENTRY = 18
# 尺寸三档（像素）：悬浮按钮图标 / 步骤点与下拉指示 / 24vp 的图标节点。
SIZES = (24, 48, 72)
# (名, 图标号, 源文件名)。图标号与 user/berry-ui/src/pattern.rs 的 `pub mod icons` 同值——
# 0x0140 起四个沿用照片与相机两应用早已在用的号（星、删除、闪光、翻转），它们此前没有符号可画。
SYMBOLS = [
    ('BACK', 0x0101, 'back'),
    ('CHECK', 0x0110, 'check'),
    ('ADD', 0x0120, 'add'),
    ('REFRESH', 0x0121, 'refresh'),
    ('HOME', 0x0130, 'home'),
    ('GRID', 0x0131, 'grid'),
    ('SETTINGS', 0x0132, 'settings'),
    ('STAR', 0x0140, 'star'),
    ('TRASH', 0x0141, 'trash'),
    ('FLASH', 0x0142, 'flash'),
    ('FLIP', 0x0143, 'flip'),
    ('GLOBE', 0x0144, 'globe'),
    ('STAR_OUTLINE', 0x0145, 'star_outline'),
]
# 对称性钉：`v` 左右对称、`h` 上下对称、`r` 180° 旋转对称。返回折线指向左，只有上下对称。
SYMMETRY = {'add': 'vh', 'back': 'h', 'grid': 'vh', 'globe': 'vh', 'home': 'v', 'settings': 'vh',
            'star': 'v', 'star_outline': 'v', 'trash': 'v', 'flip': 'r'}


def symmetrize(a, kind: str):
    """把光栅化结果按几何本来的对称性对折平均（`v` 左右、`h` 上下、`r` 绕中心 180°）。
    解析抗锯齿对几何上的对称形也会差十几个灰阶；对折之后逐像素对称。"""
    w, h = a.size
    v = a.tobytes()
    if 'v' in kind:
        v = [(v[y * w + x] + v[y * w + (w - 1 - x)] + 1) // 2 for y in range(h) for x in range(w)]
    if 'h' in kind:
        v = [(v[y * w + x] + v[(h - 1 - y) * w + x] + 1) // 2 for y in range(h) for x in range(w)]
    if 'r' in kind:
        v = [(v[i] + v[w * h - 1 - i] + 1) // 2 for i in range(w * h)]
    out = Image.new('L', (w, h))
    out.putdata(v)
    return out


def raster(name: str, px: int):
    """矢量源经 resvg 光栅化成 px×px，按对称性对折，再裁到墨迹框；返（覆盖率, ox, oy, w, h）。"""
    assert Image is not None
    with tempfile.TemporaryDirectory() as td:
        png = Path(td) / f'{name}-{px}.png'
        r = subprocess.run([RESVG, '--width', str(px), '--height', str(px), str(SRC / f'{name}.svg'), str(png)],
                           capture_output=True)
        assert r.returncode == 0 and png.exists(), f'resvg {name} {px}px 失败: {r.stderr[:200]}'
        a = Image.open(png).convert('RGBA').getchannel('A')
    if name in SYMMETRY:
        a = symmetrize(a, SYMMETRY[name])
    box = a.getbbox()
    return a.crop(box).tobytes(), box[0], box[1], box[2] - box[0], box[3] - box[1]


def build() -> bytes:
    items = []
    for _, ident, src in SYMBOLS:
        for px in SIZES:
            rows, ox, oy, w, h = raster(src, px)
            items.append((ident, px, px, w, h, ox, oy, rows))
    items.sort(key=lambda t: (t[0], t[2], t[1]))
    total = HEAD + ENTRY * len(items) + sum(len(t[7]) for t in items)
    out = [struct.pack('<4sHHHHI', MAGIC, VERSION, HEAD, len(items), 0, total)]
    off = HEAD + ENTRY * len(items)
    for ident, bw, bh, w, h, ox, oy, rows in items:
        out.append(struct.pack('<HHHHHHHI', ident, bw, bh, w, h, ox, oy, off))
        off += len(rows)
    for *_, rows in items:
        out.append(rows)
    assert off == total
    return b''.join(out)


# ---- 黄金哈希与溯源（`--pin` 整段重写；勿手改）----
# golden-begin
GOLDEN_PACK = '1e5a74943bbb22606a40b0853ca83e72763c34ec5495b3037d79736ff2b390b1'
GOLDEN_MASK = {
    'BACK@24': '840c7855fb1cc967bd900dca4799e4e00aece8cfbf5661e9bc9b62522380bbe6',
    'BACK@48': 'dc71eafc07a5ca308dfa495e39e98af478d568f29387eef34ac680144f4183af',
    'BACK@72': 'c19702fbd94e9d041352c504eed58fdacbbbae02d0634d41d1386c6994ab05e2',
    'CHECK@24': 'f1f5bd1d3d5f4595cb07803257999537951d9ce1cf2943891da8d432301d3f4d',
    'CHECK@48': '2b93de52f1c76786f8318a994abe42620a835927604085075cd4d1d1580699b7',
    'CHECK@72': '9ff2433b7aabd9c9700d12294ac6d84b12d782d422f67b516d526f73c1639b5a',
    'ADD@24': 'bb01b07b413e843501ef16b0b323bff61a5b54d8cdb41d57a7aa65f3a052003e',
    'ADD@48': '0265b64c5b31ebaa7cc793c77fbd84f1d29c3ec91ceba47f5162d574ff5b35d0',
    'ADD@72': 'e66cc71b33ba2ef90165e211f1952bef5552ec029f1a3b9965f80a02f51d4af7',
    'REFRESH@24': '0756bca36de86d6f4ad9a5773fab0cdcfbbfb5684f128a7dc891a50643cb41f2',
    'REFRESH@48': 'd91ff65598bf6b62a45e3580bc4902b89bbb5183b8daf678a1b2a137ba509dc4',
    'REFRESH@72': 'd8829d8832170f56a5d3a1e219212c92f7ddd07df8ab2bed8d8c76676f39aa40',
    'HOME@24': '7a2fe6f100cca910349644b570598b660765f897178801d1792d7a49cbd52ba9',
    'HOME@48': '5f688a64c4785ac197f49e67379d00f7a243a547677607d71287b1d8529b280c',
    'HOME@72': 'ba7307340d347f62fc15b47fc66873c5a912dc02e7e8f151d9e5af47122863b9',
    'GRID@24': '7051c5890c72ef354214fe6bdbf7fb946532f922fd4b9bfa837998324d487af8',
    'GRID@48': '0a2d96cc09d89fd895af37bd97cef3dd35243a882c0d30537fbd8e1193fb4034',
    'GRID@72': 'efd3018c9ee28ba735ea23664b1f91602eace71eb066760610d154a2263ab247',
    'SETTINGS@24': '7d85dc78c30fab3c092f185898f6778688fe00ca722209b9bf366a79c97e01de',
    'SETTINGS@48': 'aa124a9cd463ef478bc89e53319d5d6afe639435c0452fc5da9a72f5f7f845bb',
    'SETTINGS@72': 'f19fcd31247d3495c6743d9b03b90ea184076e65ec4578af9abfff2075e8ea60',
    'STAR@24': '1e379d0660582f6f079ae17b9c6d283e2a3f6b39047b519f8887b993f2acade5',
    'STAR@48': '6c1603a1aae0fdeb50ebadeb5c757f409a1da79fa0b69dd03fddfe4f13b4f040',
    'STAR@72': '47ec1b98e57c00a5bac7e08b1aeb6ef90f56fba25e963c5951e13d1bdcfc102d',
    'TRASH@24': '2bc382a1ed58ad3e41ec69e7115e003477ef49ba00e545eef2fce6e4f6f234af',
    'TRASH@48': 'fe3e7de5c1ef9db5512bb6bd0a7b69c7241b5291f758f7161364abd28bb739d1',
    'TRASH@72': 'eb75a3fa4abe7a9b0b3a367d07c5d777fc5f321a739fbbb1f3caba79df1db1fc',
    'FLASH@24': '098156765a072df7f6a25ab4c09d1874edd5d74c187ddb9427f975ac3b4af828',
    'FLASH@48': 'cf4c533190bd6c5e52a9fc10ec211e2a80c8d5665dc231e9a59bf2d36a2f4834',
    'FLASH@72': 'c97d816e8b8fd1acf75ba93fac3067d30b688d4a8ee94a25f690520ca153c8cc',
    'FLIP@24': '375d7ef9e306ed33a826a50c51e07b235eac75cc19fc49da9f846f6066dd9c13',
    'FLIP@48': '9f42ad87cb0ffcb6b455c4d1063288fea6deac43a75a323db7dfcc551c13c974',
    'FLIP@72': 'd704e1c105e6cfa16065bab3cad0d2c8c33d9a248b49179486e4f68336de1995',
    'GLOBE@24': 'd2901c90132ae83281ae6edde39152366ded29ca89923aa7ef540cb19af05c0b',
    'GLOBE@48': '8b8c1d9b9b503e6059314d4acebe525a54d7257104856df1014d4d84ad877466',
    'GLOBE@72': '02fcefb15e3da556c4992d1772a439846bcf80c8d33e9ce9b579b252e4dca014',
    'STAR_OUTLINE@24': 'a0961b7138e5d74bf07d4f0cd188ceb4fa41c9e57fa43d8c7a620e14dfef7cf5',
    'STAR_OUTLINE@48': '38a1c9a18614e919d29cbbeb95dc2a9a4da4e9ad1b75977669fc8f4c4dc6dbec',
    'STAR_OUTLINE@72': 'c02307256a3602f285636c4a1a4af8563ac21709630bd00c3c923f5d958011e2',
}
SRC_SHA256 = {
    'back.svg': 'c98cc097441b855aeb740548daafc32936accacc9aeaaff564155b1b2c19f907',
    'check.svg': '263b4f300e6de009c7fb61f7d978d6f99968601d7a0005100cd070a69eb2e289',
    'add.svg': '3cf72e6a938db399afd9055860c1c4122ea6f1ab369442394fa3952ac9428093',
    'refresh.svg': 'f0316fb2f4b30a50a6007dacc63e07786f5ef62143bc3ef16028f8c277d927ec',
    'home.svg': '080fe5b3b2257deea9f172dd903a0899154a148414f17ed438c8bee306ee428d',
    'grid.svg': '69b995af441a37bbad32591228a83f7c9c194d6b0048d70b775fdf740abc3717',
    'settings.svg': '1ca49014c0eb16abf1a89040cac26d9f954512e713f92b84d79166478ab4d214',
    'star.svg': '0659cddd7f81b5462d593565a42ddf50f4f9bbaa7d4515a078234f13b41700a0',
    'trash.svg': 'cf12d21e28bfc75ff79ad14374034811a785c82565f31e1c7fa38369e6b06a9c',
    'flash.svg': '6fafba2a606dd6a8f755646018b38afca35bfc57252da0d15c5df9b367ad3c23',
    'flip.svg': '145c1ec81ff08f2245724bdcd721e21cba9b11010c685c2670f89189beadbc4a',
    'globe.svg': 'd0c065186bea09b4319c10f8a28185e559b56c92f9f3e51d06afca44bd63e995',
    'star_outline.svg': '3c936d6c263294d998e35e5c56d13c65a5a871a87e7de28d5d46445c42fe3af1',
}
# golden-end


def parse(data: bytes):
    """解包：返 (条目列表[(id,bw,bh,w,h,ox,oy,rows)], 头字段)。只做解，不做判——判在 check()。"""
    magic, ver, head, count, _rsv, total = struct.unpack_from('<4sHHHHI', data, 0)
    items = []
    for i in range(count):
        ident, bw, bh, w, h, ox, oy, off = struct.unpack_from('<HHHHHHHI', data, head + ENTRY * i)
        items.append((ident, bw, bh, w, h, ox, oy, data[off:off + w * h] if off <= len(data) else b''))
    return items, (magic, ver, head, count, total)


def check(data: bytes) -> list[str]:
    """包的全部判据；返告警列表（空 = 过）。"""
    bad = []
    if len(data) < HEAD:
        return ['包短于头长']
    items, (magic, ver, head, count, total) = parse(data)
    if magic != MAGIC:
        bad.append(f'魔数不对：{magic!r}')
    if (ver, head) != (VERSION, HEAD):
        bad.append(f'版本或头长不对：{ver} {head}')
    if total != len(data):
        bad.append(f'总长不对：头里 {total}，文件 {len(data)}')
    table_end = head + ENTRY * count
    if table_end > len(data):
        bad.append('条目表越出文件')
        return bad
    keys = [(t[0], t[2], t[1]) for t in items]
    if keys != sorted(keys):
        bad.append('条目未按（图标号、请求高、请求宽）升序')
    if len(set(keys)) != len(keys):
        bad.append('条目键重复')
    want = {(ident, px, px) for _, ident, _ in SYMBOLS for px in SIZES}
    if set(keys) != want:
        bad.append(f'条目集合不对：多出 {sorted(set(keys) - want)[:3]} 缺 {sorted(want - set(keys))[:3]}')
    # 数据面：表尾之后、总长之内、互不重叠（偏移另解一遍——parse 对越界的偏移给的是截断片）。
    offs = [struct.unpack_from('<I', data, head + ENTRY * i + 14)[0] for i in range(count)]
    spans = sorted((o, o + t[3] * t[4]) for o, t in zip(offs, items))
    for k, (a, b) in enumerate(spans):
        if a < table_end or b > len(data):
            bad.append(f'数据段越界：偏移 {a:#x}、长 {b - a}')
            break
        if k and a < spans[k - 1][1]:
            bad.append('数据段重叠')
            break
    for (ident, bw, bh, w, h, ox, oy, rows), off in zip(items, offs):
        name = next((n for n, i, _ in SYMBOLS if i == ident), f'#{ident:#06x}')
        tag = f'{name}@{bw}'
        if w == 0 or h == 0:
            bad.append(f'{tag} 墨迹框零尺寸')
            continue
        if ox + w > bw or oy + h > bh:
            bad.append(f'{tag} 墨迹框越出请求方框')
        if off + w * h > len(data):
            bad.append(f'{tag} 数据不足')
            continue
        hi = max(rows)
        if hi == 0:
            bad.append(f'{tag} 空墨')
        elif hi < 255:
            bad.append(f'{tag} 墨量不足（最大 {hi}）')
        trans = sum(1 for v in rows if 0 < v < 255)
        if trans == 0:
            bad.append(f'{tag} 没有过渡像素（被二值化）')
        elif trans < (6 if bw >= 48 else 2):
            bad.append(f'{tag} 过渡像素过少（{trans}）')
        rows2d = [rows[y * w:(y + 1) * w] for y in range(h)]
        if not (any(rows2d[0]) and any(rows2d[-1]) and any(r[0] for r in rows2d) and any(r[-1] for r in rows2d)):
            bad.append(f'{tag} 墨迹框不紧（有一边没墨）')
        src = next((s for _, i, s in SYMBOLS if i == ident), '')
        sym = SYMMETRY.get(src, '')
        if sym:
            def diff(a, b):
                return max(abs(x - y) for x, y in zip(a, b))
            if 'v' in sym and diff(rows, b''.join(r[::-1] for r in rows2d)) > 2:
                bad.append(f'{tag} 左右不对称')
            if 'h' in sym and diff(rows, b''.join(rows2d[::-1])) > 2:
                bad.append(f'{tag} 上下不对称')
            if 'r' in sym and diff(rows, bytes(reversed(rows))) > 2:
                bad.append(f'{tag} 不是 180° 旋转对称')
    return bad


def check_sources(src_root: Path = SRC) -> list[str]:
    """溯源：十三份矢量源的 sha256 与在册的一致。"""
    bad = []
    for name, sha in SRC_SHA256.items():
        p = src_root / name
        if not p.is_file():
            bad.append(f'矢量源缺席：{name}')
        elif hashlib.sha256(p.read_bytes()).hexdigest() != sha:
            bad.append(f'矢量源变了没重产：{name}')
    return bad


def check_ids() -> list[str]:
    """图标号对拍：本表与界面库 `pattern::icons` 逐名同值。"""
    text = PATTERN.read_text(encoding='utf-8')
    m = re.search(r'pub mod icons \{(.*?)\n\}', text, re.S)
    if not m:
        return ['pattern.rs 里找不到 pub mod icons']
    have = dict((n, int(v, 16)) for n, v in re.findall(r'pub const ([A-Z_]+): u16 = 0x([0-9A-Fa-f]+);', m.group(1)))
    return [f'图标号不同值：{name} 包 {ident:#06x} 库 {have.get(name)}'
            for name, ident, _ in SYMBOLS if have.get(name) != ident]


def _rejects() -> list[str]:
    """拒面：对在册包做单点破坏，check() 与溯源必须逐个报出对应判词（量具自证）。"""
    base = OUT.read_bytes()
    off0 = HEAD
    data0 = struct.unpack_from('<I', base, off0 + 14)[0]
    first = struct.unpack_from('<HHHHHHHI', base, off0)
    ident, bw, bh, w, h, ox, oy, _ = first
    n0 = w * h
    rows0 = base[data0:data0 + n0]
    fails = []

    def entry(at, **kw):
        vals = dict(ident=ident, bw=bw, bh=bh, w=w, h=h, ox=ox, oy=oy, off=data0)
        vals.update(kw)
        b = bytearray(base)
        struct.pack_into('<HHHHHHHI', b, at, *vals.values())
        return bytes(b)

    def patch(fmt, at, *vals):
        b = bytearray(base)
        struct.pack_into(fmt, b, at, *vals)
        return bytes(b)

    def must(tag, data, needle):
        got = check(data)
        if not any(needle in g for g in got):
            fails.append(f'{tag}：没报「{needle}」（实得 {got[:2]}）')

    must('魔数', patch('<4s', 0, b'BYMX'), '魔数')
    must('版本', patch('<H', 4, 2), '版本或头长')
    must('头长', patch('<H', 6, 32), '版本或头长')
    must('总长', patch('<I', 12, len(base) + 1), '总长')
    must('条数', patch('<H', 8, 1), '条目集合')
    must('偏移进表', entry(off0, off=HEAD + 4), '数据段越界')
    must('偏移越界', entry(off0, off=len(base) - 4), '数据段越界')
    must('数据重叠', entry(off0 + ENTRY, off=data0), '数据段重叠')
    # 未排序：把第一条（BACK@24）与第四条（CHECK@24）整条对调——集合不变、次序乱。
    b = bytearray(base)
    b[off0:off0 + ENTRY], b[off0 + 3 * ENTRY:off0 + 4 * ENTRY] = base[off0 + 3 * ENTRY:off0 + 4 * ENTRY], base[off0:off0 + ENTRY]
    must('未排序', bytes(b), '升序')
    e1 = struct.unpack_from('<HHH', base, off0 + ENTRY)
    must('重键', entry(off0, ident=e1[0], bw=e1[1], bh=e1[2]), '重复')
    must('零尺寸', entry(off0, w=0), '零尺寸')
    must('墨迹框越出', entry(off0, ox=bw), '越出请求方框')
    b = bytearray(base)
    b[data0:data0 + n0] = bytes(n0)
    must('空墨', bytes(b), '空墨')
    b = bytearray(base)
    b[data0:data0 + n0] = bytes(255 if v else 0 for v in rows0)
    must('二值化', bytes(b), '过渡像素')
    b = bytearray(base)
    b[data0:data0 + n0] = bytes(w) + rows0[w:] + bytes([255] * w)
    must('裁存不紧', bytes(b), '不紧')
    # 对称破坏：第一条是 BACK@24（左右对称），在墨迹框中线右侧点一颗实墨。
    b = bytearray(base)
    b[data0 + (h // 2) * w + (w // 2) + 1] = 255
    must('对称破坏', bytes(b), '不对称')
    with tempfile.TemporaryDirectory() as td:
        src = Path(td)
        for p in SRC.glob('*.svg'):
            shutil.copy(p, src / p.name)
        (src / f'{SYMBOLS[0][2]}.svg').write_text('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"/>')
        got = check_sources(src)
        if not any('变了没重产' in g for g in got):
            fails.append(f'溯源：矢量源被改没报（实得 {got[:2]}）')
    return fails


def selftest() -> int:
    data = OUT.read_bytes()
    fails = []
    if hashlib.sha256(data).hexdigest() != GOLDEN_PACK:
        fails.append('整包黄金哈希不符（改了生成器或矢量源没重钉，或文件被手改）')
    fails += check(data)
    items, _ = parse(data)
    for ident, bw, bh, w, h, ox, oy, rows in items:
        name = next(n for n, i, _ in SYMBOLS if i == ident)
        if GOLDEN_MASK.get(f'{name}@{bw}') != hashlib.sha256(rows).hexdigest():
            fails.append(f'蒙版黄金哈希不符：{name}@{bw}')
    fails += check_sources()
    fails += check_ids()
    fails += _rejects()
    if Image is None:
        print('gensymbols: skip 重产对拍（PIL 缺席——黄金哈希兜底）')
    else:
        again = build()
        if again != data:
            fails.append('重产对拍不符：build() 与在册文件逐字节不同')
        else:
            print(f'gensymbols: 重产对拍 ok（{len(data)} 字节，{len(items)} 条）')
    for px in SIZES:
        n = sum(t[3] * t[4] for t in items if t[1] == px)
        print(f'  {px}px: {sum(1 for t in items if t[1] == px)} 条 {n} 字节')
    if fails:
        print('gensymbols: FAIL')
        for f in fails:
            print('  ' + f)
        return 1
    print(f'gensymbols: PASS（{len(SYMBOLS)} 枚 × {len(SIZES)} 档 = {len(items)} 条，{len(data)} 字节；拒面 17 过）')
    return 0


def pin() -> int:
    """重钉黄金哈希：整段重写两个标记行之间的内容。标记行在代码里拼出来，免得本函数自己被匹配到。"""
    data = OUT.read_bytes()
    items, _ = parse(data)
    name = {i: n for n, i, _ in SYMBOLS}
    masks = '\n'.join(f"    '{name[t[0]]}@{t[1]}': '{hashlib.sha256(t[7]).hexdigest()}'," for t in items)
    srcs = '\n'.join(f"    '{s}.svg': '{hashlib.sha256((SRC / f'{s}.svg').read_bytes()).hexdigest()}'," for _, _, s in SYMBOLS)
    block = (f"GOLDEN_PACK = '{hashlib.sha256(data).hexdigest()}'\n"
             f'GOLDEN_MASK = {{\n{masks}\n}}\n'
             f'SRC_SHA256 = {{\n{srcs}\n}}')
    me = Path(__file__)
    text = me.read_text(encoding='utf-8')
    a_marker, b_marker = '# golden-' + 'begin\n', '# golden-' + 'end\n'
    a = text.index(a_marker) + len(a_marker)
    b = text.index(b_marker)
    me.write_text(text[:a] + block + '\n' + text[b:], encoding='utf-8')
    print(f'gensymbols: 已重钉（整包 {hashlib.sha256(data).hexdigest()[:16]}，蒙版 {len(items)} 条，矢量源 {len(SYMBOLS)} 份）')
    return 0


def main() -> int:
    if len(sys.argv) > 1 and sys.argv[1] == '--selftest':
        return selftest()
    if len(sys.argv) > 1 and sys.argv[1] == '--pin':
        return pin()
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_bytes(build())
    print(f'gensymbols: {OUT} ({OUT.stat().st_size}B)')
    return 0


if __name__ == '__main__':
    sys.exit(main())
