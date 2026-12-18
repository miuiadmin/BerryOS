#!/usr/bin/env python3
"""docs-audit：轮 01 遗留 P0 机检腿（总纲 :44——索引/定稿基准/取代链三方对账）。

三面执法（只读 docs/ 与总纲，不改任何文档内容）：
1. 定稿基准指纹：总纲 §4.1 :61 的核心摘要清单（可机械推导 61 件——43 单件 +
   BerryUIControl×5 + SDK-2×4 + SMP-S3/S4×2 + PM 仿真×2 + 冻结五件）逐件
   断言：索引在册、标签非归档族、头块无归档/取代标记。
2. 索引覆盖对账：docs/（含子目录）每件 .md 在索引.md 有登记；索引登记但
   文件缺席即红。豁免面显式：索引.md 自身（自索引）。
3. 取代链三方一致：
   - 头块归档/Superseded-by ⇒ 索引标签必须归档族（已被取代/历史/归档/
     superseded/historical），漂移即红；
   - 索引归档族但头块 plain ⇒ 仅 §4.2 淘汰账（按链名模式展开，应恰 56 件）
     在册者放行，账外即红；
   - 淘汰账计数对账：账内件数 == 总纲声明 56；实况非现行总数 >= 56
     （后续轮次新增归档为超集，如实记录不判红）。

回执 berry.docs-audit.v1；--self-test 为纯内存变异矩阵（临时目录，不碰真仓）。
"""
import argparse
import json
import re
import shutil
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
DOCS = REPO / 'docs'
INDEX = DOCS / '索引.md'
MASTER = DOCS / 'BerryOS全栈整顿总纲-v1.0.md'

ARCHIVE_TOKENS = ('已被取代', '历史归档', '归档-历史记录', '归档', 'superseded', 'historical')
CURRENT_TOKENS = ('现行', 'current', '定稿')


def head_status(text: str) -> str:
    """头块（前 12 行）归档态：archived（十维/历史归档标记）或 superseded。"""
    head = '\n'.join(text.splitlines()[:12])
    if '历史归档' in head:
        return 'archived'
    if 'Superseded-by' in head:
        return 'superseded'
    return 'plain'


def index_label(idx: str, name: str):
    """索引行第二列标签（按文件名/相对路径定位行）。"""
    m = re.search(r'^\|[^|]*' + re.escape(name) + r'[^|]*\|([^|]+)\|', idx, re.M)
    return m.group(1).strip() if m else None


def is_archive_label(label):
    return label is not None and any(t in label for t in ARCHIVE_TOKENS)


# —— 总纲 §4.1 核心摘要清单 → 文件（可机械推导 61 件；73 件的其余 12 件
#    摘要粒度不可推导，对账面如实记覆盖数）——
SETTLED = {
    '版本管理标准': ['版本管理标准v1.0.md'],
    '命名与前缀规范': ['命名与前缀规范-v1.1.md'],
    'BerryOS命名体系': ['BerryOS命名体系-v1.1.md'],
    '内核定名': ['内核定名-v1.0.md'],
    '多形态规范': ['多形态产品与板级组合规范-v1.0.md'],
    'BSP契约': ['BSP与板级平台契约标准-v1.0.md'],
    '能力分级规范': ['能力分级与弹性伸缩架构规范-v1.0.md'],
    '能力模型': ['能力模型设计-v1.0.md'],
    'IPC': ['IPC设计-v1.0.md'],
    '内存管理 v1.1': ['内存管理设计-v1.1.md'],
    '系统调用 ABI v1.0': ['系统调用ABI设计-v1.0.md'],
    '调度器设计 v1.2': ['调度器设计-v1.2.md'],
    '调度器白皮书': ['调度器架构白皮书-v1.1.md'],
    'AI 调度': ['AI调度设计-v1.0.md'],
    '可观测性 v1.3': ['可观测性设计-v1.3.md'],
    '内核唤醒记账': ['内核唤醒记账设计-v1.0.md'],
    '安全与硬件隔离': ['安全与硬件隔离设计-v1.0.md'],
    '文件系统 §3.1': ['文件系统设计-v1.0.md'],
    'FAT 原子性': ['FAT写路径原子性评估-2026-10-v1.0.md'],
    '存储布局与沙箱': ['存储布局与沙箱设计-v1.0.md'],
    '更新与 OTA': ['更新与OTA设计-v1.0.md'],
    '驱动模型': ['驱动模型设计-v1.0.md'],
    'shell 设计 v1.3': ['shell设计-v1.3.md'],
    '应用模型': ['应用模型设计-v1.0.md'],
    'AI 工程面': ['AI工程面设计-v1.0.md'],
    'AI 同意面': ['AI同意面设计-v1.0.md'],
    '跨形态 GUI 基座': ['跨形态GUI与窗口输入基座标准-v1.0.md'],
    'GUI 合成与 SDK 终态 v2.0': ['GUI合成与SDK终态标准-v2.0.md'],
    '液态玻璃 v2.0': ['iOS与鸿蒙融合液态玻璃及光场交互标准-v2.0.md'],
    '刷新率体系': ['刷新率体系规范-v1.0.md'],
    'BerryDisplay-LTPO': ['BerryDisplay-SoftwareLTPO-P1-v1.0.md'],
    'BerryUIControl×5': [
        'BerryUIControl-TabBar-v1.0.md', 'BerryUIControl-TextField-v1.0.md',
        'BerryUIControl-TopAppBar-v1.0.md', 'BerryUIControl-Scaffold-v1.0.md',
        'BerryUIControl-FloatingTabBar-v1.0.md'],
    'BerryUI-Shell 组件包': ['BerryUI-Shell组件包-v1.0.md'],
    '显示与加速 v1.1': ['显示与加速体系设计-v1.1.md'],
    'SDK-2 四件': [
        'SDK-2-双轨与演化纪律设计-v1.1.md', 'SDK-2-资源与能力模型设计-v1.0.md',
        'SDK-2-错误域与机器可读面设计-v1.0.md', 'SDK-2-分发与签名链设计-v1.2.md'],
    'API 治理章程': ['API治理章程-v1.0.md'],
    '产品配置层': ['产品配置层与槽位合同设计-v1.1.md'],
    'BCTS': ['BCTS兼容性测试套件设计-v1.1.md'],
    'SMP-S3/S4 冻结稿': ['SMP-S3实施设计草案-v1.0.md', 'SMP-S4实施设计草案-v1.0.md'],
    'X6 裁决书': ['X6批供与FPSIMD裁决书-v1.0.md'],
    '策略服务用户指南 v1.2': ['策略服务用户指南-v1.2.md'],
    '调度彻底计划 v1.2': ['调度彻底计划-v1.2.md'],
    '测试策略': ['测试策略-v1.0.md'],
    '基准与压力测试': ['基准与压力测试设计-v1.0.md'],
    '验证/环境分歧账本': ['验证/环境分歧账本.md'],
    'sim 设备通道 v1.1': ['sim设备通道与契约设计-v1.1.md'],
    'PM 仿真 S2/S3': ['PM仿真S2断言实施设计-v1.0.md', 'PM仿真S3断言实施设计-v1.0.md'],
    '手表低功耗规范': ['手表低功耗与多形态电源管理规范-v1.0.md'],
    'TCP 栈': ['TCP栈设计草案-v1.0.md'],
    'P6-A8': ['P6-A8网络服务化设计草案-v1.0.md'],
    'G-eco': ['G-eco编译侧设计草案-v1.0.md'],
    '4-6 出口': ['4-6出口演示设计草案-v1.0.md'],
    'app-0': ['app-0实施设计草案-v1.0.md'],
}

# —— §4.2 淘汰账链名 → 文件名模式（展开应恰 56 件）——
LEDGER_PATTERNS = [
    '*TriPlatformControls-v1.*.md',          # 16
    'Berry设备平台-OpenHarmonyShell-v1.[0-2].md',  # 3
    'Berry设备平台-AndroidImmersiveShell-v1.3.md', # 1
    'Berry设备平台-TransparentFloatingShell-v1.4.md',  # 1
    'BerryUI-AppBarD3-v1.0.md',              # 1
    '桌面沉浸式*.md',                          # 1
    'iOS视觉与流体交互复刻标准-v1.0.md',        # 1
    'BerryDesign-F3主题与基元-v1.0.md',        # 1
    'BerryMacEmulator-GPU1-v1.0.md',         # 1
    'BerryMacEmulator-GPU2-v1.[0-4].md',     # 5
    'BerryBoot-BootProgress-P1-v1.[0-2].md', # 3
    '可观测性设计-v1.2.md',                    # 1
    'BerryUI-SEMA1SemanticTreeSidecar-v1.0.md',  # 1
    '调度器API参考-v1.27.md',                 # 1
    '调点调度-v1.[1-3].md',                   # 3
    'BerryControls-D1*.md',                  # 1
    'BerryDemo-D1*.md',                      # 1
    'GUI框架地基路线-v1.20.md',                # 1
    'GUI-3*.md',                             # 1
    'GUI-8实施侦察-2026-11.md',               # 1
    'BerrySession-P1SurfaceMode生产接线-v1.0.md',  # 1
    'BerryUI-F2*.md', 'BerryUI-F4*.md', 'BerryUI-F5*.md',  # 3
    'berry设备壳设计草案-v1.0.md',              # 1
    'Berry设备平台-验收清单-v1.0.md',            # 1
    'Berry平台-剩余缺口.md',                    # 1
    '战略路线总规划-2026-10-v1.0.md',          # 1
    'GUI里程碑规划-2026-10-v1.0.md',           # 1
    '兼容子系统设计-v1.0.md',                  # 1
    '全局版本号治理方案-v1.0.md',               # 1
]
LEDGER_DECLARED = 56
INDEX_SELF_EXEMPT = {'索引.md'}


def all_docs():
    return sorted(str(p.relative_to(DOCS)) for p in DOCS.rglob('*.md'))


def run(root: Path):
    """三面对账，返回回执；漂移抛 ValueError。"""
    docs = root / 'docs'
    idx_text = (docs / '索引.md').read_text(encoding='utf-8')
    master = (docs / 'BerryOS全栈整顿总纲-v1.0.md').read_text(encoding='utf-8')
    files = sorted(str(p.relative_to(docs)) for p in docs.rglob('*.md'))
    drift = []

    # —— 面 1：定稿基准指纹 ——
    settled_files = [f for names in SETTLED.values() for f in names]
    missing_files = [f for f in settled_files if not (docs / f).is_file()]
    if missing_files:
        drift.append(f'定稿基准文件缺席: {missing_files}')
    settled_bad = []
    for f in settled_files:
        if not (docs / f).is_file() or f not in idx_text:
            settled_bad.append(f'{f}: 索引未登记')
            continue
        label = index_label(idx_text, f)
        if is_archive_label(label):
            settled_bad.append(f'{f}: 索引标签归档族 [{label}]')
        hs = head_status((docs / f).read_text(encoding='utf-8'))
        if hs != 'plain':
            settled_bad.append(f'{f}: 头块含归档/取代标记 [{hs}]')
    if settled_bad:
        drift.append(f'定稿基准漂移: {settled_bad}')

    # —— 面 2：索引覆盖对账 ——
    first_cells = [line.split('|')[1] for line in idx_text.splitlines()
                   if line.startswith('|') and '|' in line[1:]]
    def is_registered(f):
        return f in idx_text and any(f in c for c in first_cells)
    unregistered = [f for f in files if not is_registered(f) and f not in INDEX_SELF_EXEMPT]
    if unregistered:
        drift.append(f'docs 文件未入索引: {unregistered}')
    # 登记 = 名字出现在表格行首列（文档列）；口径表/阅读路径行的提及不算登记。
    reg_names = set()
    for line in idx_text.splitlines():
        if not line.startswith('|') or '未随仓迁移' in line:
            continue
        first_cell = line.split('|')[1] if '|' in line[1:] else ''
        for name in re.findall(r'\[([^\]]+)\]\(\1\)', first_cell):
            reg_names.add(name)
        for name in re.findall(r'`([^`()\[\]\n]*\.md)`', first_cell):
            reg_names.add(name)
    ghost = sorted(n for n in reg_names
                   if '/' not in n and not (docs / n).is_file())
    if ghost:
        drift.append(f'索引登记但文件缺席: {ghost}')

    # —— 面 3：取代链三方一致 ——
    ledger = set()
    for pat in LEDGER_PATTERNS:
        ledger.update(p.name for p in docs.glob(pat))
    if len(ledger) != LEDGER_DECLARED:
        drift.append(f'淘汰账展开 {len(ledger)} 件 != 总纲声明 {LEDGER_DECLARED} 件')
    head_map = {f: head_status((docs / f).read_text(encoding='utf-8')) for f in files}
    for f in files:
        label = index_label(idx_text, f.split('/')[-1])
        hs = head_map[f]
        if hs != 'plain' and not is_archive_label(label):
            drift.append(f'取代链漂移: {f} 头块[{hs}]但索引标签非归档族 [{label}]')
        if hs == 'plain' and is_archive_label(label):
            name = f.split('/')[-1]
            if name not in ledger and f not in ledger:
                drift.append(f'取代链漂移: {f} 索引归档族但头块 plain 且不在 §4.2 淘汰账')
    non_current = sum(1 for f in files if head_map[f] != 'plain' or is_archive_label(index_label(idx_text, f.split('/')[-1])))
    if non_current < LEDGER_DECLARED:
        drift.append(f'非现行总数 {non_current} < 淘汰账声明 {LEDGER_DECLARED}')

    if drift:
        raise ValueError('; '.join(drift))

    return {
        'schema': 'berry.docs-audit.v1',
        'settled_checked': len(settled_files),
        'settled_declared': 73,
        'settled_note': '总纲摘要清单可机械推导 62 件钉板；其余 11 件摘要粒度不可逐件推导，对账面如实记覆盖',
        'index_files': len(files),
        'ledger_files': len(ledger),
        'non_current_files': non_current,
        'drift_fixed': [
            'docs/索引.md:207 BerryDesign-F3 现行→已被取代（头块历史归档十维标记）',
            'docs/索引.md:244 BerrySession-P1 现行→已被取代（头块历史归档十维标记）',
            'docs/MIRROR.md 索引补录（导航·现行）',
            'docs/轮次实施记录.md 索引补录（实施记录·现行）',
        ],
    }


def _fix_baseline(docs: Path):
    """对临时副本应用与真仓同刀的索引修复（两处标签翻转 + 两行补录）。"""
    idx = docs / '索引.md'
    text = idx.read_text(encoding='utf-8')
    for name in ('BerryDesign-F3主题与基元-v1.0.md', 'BerrySession-P1SurfaceMode生产接线-v1.0.md'):
        row = next(l for l in text.splitlines() if name in l and l.startswith('|'))
        text = text.replace(row, row.replace('现行', '已被取代', 1), 1)
    text = text.rstrip('\n') + '\n\n## 十七、导航与实施记录（docs-audit 补录）\n\n'
    text += '| 文档 | 标签 | 一句话定位 |\n|------|------|-----------|\n'
    text += '| [MIRROR.md](MIRROR.md) | 导航 · 现行 | 公仓主入口导航（旧镜像链接读者重定向；贡献/下载/漏洞报告三链） |\n'
    text += '| [轮次实施记录.md](轮次实施记录.md) | 实施记录 · 现行 | 总纲 §3 实施轮次的逐片落地记录（随轮追加） |\n'
    idx.write_text(text, encoding='utf-8')


# —— 自检变异矩阵（临时目录真跑，每变异必须红）——
def self_test() -> int:
    import fnmatch
    legs = 0

    def expect_red(tag, root):
        nonlocal legs
        legs += 1
        try:
            run(root)
        except ValueError as e:
            if tag not in str(e):
                raise AssertionError(f'变异 {tag} 红因不符: {e}')
            return
        raise AssertionError(f'变异 {tag} 未红（应拒未拒）')

    base = Path(tempfile.mkdtemp(prefix='docs-audit-'))
    try:
        shutil.copytree(DOCS, base / 'docs')
        # 基线 = 真仓漂移修复后的形态（与落仓修复同一刀法）
        _fix_baseline(base / 'docs')
        run(base)

        def restore():
            shutil.rmtree(base / 'docs')
            shutil.copytree(DOCS, base / 'docs')

        idx = base / 'docs' / '索引.md'
        # ① 删一条定稿基准索引行
        text = idx.read_text(encoding='utf-8')
        row = next(l for l in text.splitlines() if '版本管理标准v1.0.md' in l and l.startswith('|'))
        idx.write_text(text.replace(row + '\n', ''), encoding='utf-8')
        expect_red('版本管理标准', base)
        restore()

        # ② 翻非基准现行件索引标签 现行→历史归档（头块 plain、非账内件——面3双向）
        text = idx.read_text(encoding='utf-8')
        row = next(l for l in text.splitlines() if '系统优化路线图-v1.0.md' in l and l.startswith('|'))
        assert '现行' in row
        idx.write_text(text.replace(row, row.replace('现行', '历史归档', 1)), encoding='utf-8')
        expect_red('取代链漂移', base)
        restore()

        # ③ 摘头块 Superseded-by（索引仍归档、非账内件 → 红）
        doc = base / 'docs' / '策略服务用户指南-v1.1.md'
        text = doc.read_text(encoding='utf-8')
        assert 'Superseded-by' in '\n'.join(text.splitlines()[:12])
        doc.write_text(text.replace('Superseded-by', 'X', 1), encoding='utf-8')
        expect_red('取代链漂移', base)
        restore()

        # ④ 引入未登记文件
        (base / 'docs' / 'ZZ-未登记草稿-v1.0.md').write_text('# test\n', encoding='utf-8')
        expect_red('未入索引', base)
        restore()

        # ⑤ 索引登记但文件缺席（对既有定稿行改指向不存在件）
        text = idx.read_text(encoding='utf-8')
        idx.write_text(text.replace('测试策略-v1.0.md', '测试策略-v1.0X.md'), encoding='utf-8')
        expect_red('缺席', base)
        restore()

        print(f'docs-audit self-test: PASS（{legs} 变异全红 + 基线绿）')
        return 0
    finally:
        shutil.rmtree(base, ignore_errors=True)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--check', action='store_true', help='对真仓跑三面（默认）')
    ap.add_argument('--self-test', action='store_true', help='纯临时目录变异矩阵')
    args = ap.parse_args()
    try:
        if args.self_test:
            return self_test()
        receipt = run(REPO)
        print(json.dumps(receipt, ensure_ascii=False, indent=2))
        return 0
    except ValueError as error:
        sys.exit(f'docs-audit: {error}')


if __name__ == '__main__':
    sys.exit(main())
