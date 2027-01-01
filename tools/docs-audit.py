#!/usr/bin/env python3
"""docs-audit：轮 01 遗留 P0 机检腿（总纲 :44——索引/定稿基准/取代链三方对账）。

三面执法（只读 docs/ 与总纲，不改任何文档内容）：
1. 定稿基准指纹：总纲 §4.1 核心摘要展开 62 件，索引与头块交叉核实另 11 件。
   逐件断言：索引在册、标签非归档族、头块无归档/取代标记；总数须与 §4.1 一致。
2. 索引覆盖对账：docs/（含子目录）每件 .md 在索引.md 有登记；索引登记但
   文件缺席即红。豁免面显式：索引.md 自身（自索引）。
3. 取代链三方一致：
   - 头块归档/Superseded-by ⇒ 索引标签必须归档族（已被取代/历史/归档/
     superseded/historical），漂移即红；
   - 索引归档族但头块 plain ⇒ 仅 §4.2 淘汰账（按链名模式展开，应恰 56 件）
     在册者放行，账外即红；
   - 淘汰账计数对账：账内件数 == 总纲声明 56；实况非现行总数 >= 56
     （后续轮次新增归档为超集，如实记录不判红）。

回执 berry.docs-audit.v1；--self-test 在内存中变异，不写仓库和临时目录。
"""
import argparse
import hashlib
import json
import re
import sys
from collections import Counter
from fnmatch import fnmatchcase
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
INDEX = '索引.md'
MASTER = 'BerryOS全栈整顿总纲-v1.0.md'
SLICES = '整顿切片池-v1.0.md'
# 轮次记录拆分（2026-12-26）：docs/轮次实施记录.md 冻结为历史台账（sha 钉死），
# 新条目按 PR 各写 docs/rounds/<YYYY-MM-DD>-<slug>.md，不再并发追加同一文件。
# docs/rounds/ 不进索引登记面（docs-audit 面 2 豁免），由下面的契约腿单独执法。
ROUNDS_PREFIX = 'rounds/'
ROUNDS_README = 'rounds/README.md'
LEGACY_ROUNDS = '轮次实施记录.md'
LEGACY_ROUNDS_SHA256 = '674aa8131842a4db76ac054d07a61ee8a9372acdec4538c7af0cbcc1a3425978'
ROUND_NAME_RE = re.compile(r'^rounds/(\d{4}-\d{2}-\d{2})-[A-Za-z0-9][A-Za-z0-9._-]*\.md$')
ROUND_HEADING_RE = re.compile(r'^### \S.*（(\d{4}-\d{2}-\d{2})）\s*$')

ARCHIVE_TOKENS = ('已被取代', '历史归档', '归档-历史记录', '归档', 'superseded', 'historical')


def head_status(head: str) -> str:
    """仅识别头块的状态行和原地退役标记，不把正文的历史引文算作归档。"""
    if '历史归档' in head or re.search(r'(?im)^[ >*-]*Status: *historical\b', head):
        return 'archived'
    if 'Superseded-by' in head or re.search(r'(?im)^[ >*-]*Status: *superseded\b', head):
        return 'superseded'
    return 'plain'


def index_labels(idx: str):
    """逐行只认首列完整相对路径：路线图与系统优化路线图不得互相顶替。"""
    labels = {}
    for line in idx.splitlines():
        if not line.startswith('|') or line.count('|') < 3:
            continue
        _, cell, label, _ = line.split('|', 3)
        if '未随仓迁移' in cell:
            continue
        names = re.findall(r'\[([^\]]+\.md)\]\(\1\)', cell)
        names += re.findall(r'`([^`()\[\]\n]*\.md)`', cell)
        for name in names:
            if name in labels:
                raise ValueError(f'索引重复登记: {name}')
            labels[name] = label.strip()
    return labels


def is_archive_label(label):
    return label is not None and any(t in label.lower() for t in ARCHIVE_TOKENS)


# §4.1 核心 49 项逐项映射：44 单件 + 控件 5 + SDK 4 + SMP 2 + PM 2 + 冻结 5 = 62。
CORE_SETTLED = {
    '版本管理标准': ['版本管理标准v1.0.md'],
    '命名与前缀规范': ['命名与前缀规范-v1.1.md'],
    'BerryOS命名体系': ['BerryOS命名体系-v1.1.md'],
    '内核定名': ['内核定名-v1.0.md'],
    '多形态规范': ['多形态产品与板级组合规范-v1.0.md'],
    'BSP 契约': ['BSP与板级平台契约标准-v1.0.md'],
    '能力分级规范': ['能力分级与弹性伸缩架构规范-v1.0.md'],
    '能力模型': ['能力模型设计-v1.0.md'],
    'IPC': ['IPC设计-v1.0.md'],
    '内存管理 v1.1': ['内存管理设计-v1.1.md'],
    '系统调用 ABI v1.0（v1 冻结 + abi.toml 单源）': ['系统调用ABI设计-v1.0.md'],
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
    'TCP 栈/P6-A8/G-eco/4-6 出口/app-0 冻结五件': [
        'TCP栈设计草案-v1.0.md', 'P6-A8网络服务化设计草案-v1.0.md',
        'G-eco编译侧设计草案-v1.0.md', '4-6出口演示设计草案-v1.0.md',
        'app-0实施设计草案-v1.0.md'],
}

# §4.1 的「在册标签与文档头块」补集。#196 总纲入库前（364eb564c^）与当前
# 索引扣除核心、总纲自身及非现行件后，按下列两种证据得到相同的 11 件。
EXPLICIT_SETTLED = (
    # 索引一、二、五：首标签为「定稿」，头块无归档标记。
    '架构综合纲领.md', '路线图-v1.2.md', '优化议程-v1.0.md', '系统优化路线图-v1.0.md',
    '调度器API参考-v1.28.md', 'UI组件清单与实施规划-v1.0.md',
    '显示管线调度集成指南-v1.0.md', '触摸响应设计-v1.0.md',
    # 索引七：标签为现行，头块同时声明 Type: standard 和 Status: current。
    '系统栏与安全区规范-v1.0.md', 'BerryMacEmulator-GPU2-v1.5.md',
    'BerryBoot-BootProgress-P1-v1.3.md',
)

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
INDEX_SELF_EXEMPT = {INDEX}


def expand_core(master: str):
    """只读 §4.1 的声明与摘要，不从实施记录或索引说明中捡数。"""
    sections = re.findall(r'^### 4\.1 [^\n]*\n(.*?)^### 4\.2 ', master, re.M | re.S)
    if len(sections) != 1:
        raise ValueError('总纲 §4.1 缺席或重复')
    rows = re.findall(r'^(\d+) 件定稿基准[^\n]*?（核心：(.*?)）。', sections[0], re.M | re.S)
    if len(rows) != 1:
        raise ValueError('总纲 §4.1 定稿基准声明缺席或重复')
    declared, summary = rows[0]
    items = [item.strip() for item in summary.split('、')]
    actual, expected = Counter(items), Counter(CORE_SETTLED.keys())
    if actual != expected:
        raise ValueError(f'总纲 §4.1 核心摘要漂移: 少 {list(expected - actual)}, 多 {list(actual - expected)}')
    return int(declared), [name for item in items for name in CORE_SETTLED[item]]


def is_current_standard(head: str, label: str) -> bool:
    """「现行」单独不足以证明定稿，索引与标准头块须同时成立。"""
    tags = {part.strip() for part in label.split('·')}
    return (bool(tags & {'现行', 'current'})
            and re.search(r'(?m)^[ >*-]*Type: *standard *$', head) is not None
            and re.search(r'(?m)^[ >*-]*Status: *current *$', head) is not None)


def read_documents(root: Path):
    docs = root / 'docs'
    return {p.relative_to(docs).as_posix(): p.read_text(encoding='utf-8')
            for p in docs.rglob('*.md')}


def run(root: Path):
    return audit(read_documents(root), EXPLICIT_SETTLED, root)


def check_live_tables(master: str, root: Path):
    """Only the two current tables; historical rounds may cite removed tools."""
    for section, header, cols in ((1, '| 方向 | 实况 | 关键证据 |', 3), (3, '| 轮 | 级 | 目标与验收 | 涉及面 |', 4)):
        headings = list(re.finditer(rf'^## §{section} .*$', master, re.M))
        if len(headings) != 1:
            raise ValueError(f'总纲 §{section} 实施表章节缺席或重复')
        text = master[headings[0].end():].split('\n## ', 1)[0]
        lines = text.strip().splitlines()
        if len(lines) < 14 or lines[0] != header or lines[1] != '|' + '---|' * cols:
            raise ValueError(f'总纲 §{section} 实施表缺行或表头漂移')
        for i, row in enumerate(lines[2:14], start=1):
            key = str(i) if section == 1 else f'{i:02}'
            if not row.startswith(f'| {key} ') or not row.endswith('|') or row.count('|') != cols + 1:
                raise ValueError(f'总纲 §{section} 实施表断行或编号漂移，期望 {key}')
            cells = [cell.strip() for cell in row.split('|')[1:-1]]
            if not all(cells) or (section == 3 and cells[1] not in ('P0', 'P1', 'P2')):
                raise ValueError(f'总纲 §{section} 实施表栏目缺失或级别错误: {key}')
            for tool in re.findall(r'(?<![\w/])tools/[A-Za-z0-9_./-]+?\.py\b', row):
                if '..' in Path(tool).parts or not (root / tool).is_file():
                    raise ValueError(f'总纲 §{section} 验收工具缺席: {tool}')
        if any(re.match(r'^\|\s*\d+\s', line) for line in lines[14:]):
            raise ValueError(f'总纲 §{section} 实施表多余编号行')


def audit(documents, explicit, root=REPO):
    """三面对账；自检与真仓用同一判据，漂移抛 ValueError。"""
    all_files = set(documents)
    rounds = {f for f in all_files if f.startswith(ROUNDS_PREFIX)}
    files = all_files - rounds
    if not {INDEX, MASTER} <= files:
        raise ValueError(f'审计入口缺席: {sorted({INDEX, MASTER} - files)}')
    check_live_tables(documents[MASTER], root)
    # Never turn a live status line into a second, rapidly stale version
    # source. Historical snapshots belong to the dated records instead.
    for name in (MASTER, SLICES):
        snapshots = [line for line in documents.get(name, '').splitlines() if line.startswith('> **状态快照**')]
        if (len(snapshots) != 1 or any(tool not in snapshots[0] for tool in
                ('tools/check-version-sources.py', 'tools/beta_status.py --revision'))):
            raise ValueError(f'动态版本入口缺席或重复: {name}')
        for line in documents[name].splitlines():
            if (line == snapshots[0] or line.startswith(('| 11 版本号管理', '- 版本：', '**实况（代码/证据）**：根 workspace'))):
                if re.search(r'\b[vV]?\d+\.\d+\.\d+-beta\.\d+\b', line):
                    raise ValueError(f'现行版本快照硬编码: {name}')
    labels = index_labels(documents[INDEX])
    heads = {name: '\n'.join(text.split('\n', 12)[:12]) for name, text in documents.items()}
    head_map = {name: head_status(head) for name, head in heads.items()}
    drift = []

    # —— 面 1：独立重算显式补集，等量换件也要报错。总纲不是自身的上游基准。——
    declared, core = expand_core(documents[MASTER])
    candidates = {f for f in files - set(core) - {MASTER} if head_map[f] == 'plain'
                  and labels.get(f) and not is_archive_label(labels[f])}
    by_index = {f for f in candidates if labels[f].split('·')[0].strip() == '定稿'}
    by_header = {f for f in candidates - by_index if is_current_standard(heads[f], labels[f])}
    derived = by_index | by_header
    listed = set(explicit)
    if derived != listed:
        drift.append(f'显式枚举漂移: 漏列 {sorted(derived - listed)}, 多列 {sorted(listed - derived)}')
    settled_files = core + list(explicit)
    duplicates = [f for f, count in Counter(settled_files).items() if count > 1]
    if duplicates:
        drift.append(f'定稿基准重复: {duplicates}')
    if len(settled_files) != declared:
        drift.append(f'定稿基准 {len(settled_files)} 件 != 总纲 §4.1 声明 {declared} 件')
    for f in settled_files:
        if f not in files:
            drift.append(f'定稿基准文件缺席: {f}')
            continue
        label = labels.get(f)
        if not label:
            drift.append(f'定稿基准 {f}: 索引未登记')
        elif is_archive_label(label):
            drift.append(f'定稿基准 {f}: 索引标签归档族 [{label}]')
        if head_map[f] != 'plain':
            drift.append(f'定稿基准 {f}: 头块含归档/取代标记 [{head_map[f]}]')

    # —— 面 2：索引覆盖对账（含子目录）——
    unregistered = sorted(files - labels.keys() - INDEX_SELF_EXEMPT)
    if unregistered:
        drift.append(f'docs 文件未入索引: {unregistered}')
    ghost = sorted(labels.keys() - files)
    if ghost:
        drift.append(f'索引登记但文件缺席: {ghost}')

    # —— 面 3：取代链三方一致 ——
    ledger = {f for f in files if '/' not in f and any(fnmatchcase(f, pat) for pat in LEDGER_PATTERNS)}
    if len(ledger) != LEDGER_DECLARED:
        drift.append(f'淘汰账展开 {len(ledger)} 件 != 总纲声明 {LEDGER_DECLARED} 件')
    non_current = 0
    for f in sorted(files):
        label = labels.get(f)
        hs = head_map[f]
        archived = is_archive_label(label)
        if hs != 'plain' and not archived:
            drift.append(f'取代链漂移: {f} 头块[{hs}]但索引标签非归档族 [{label}]')
        if hs == 'plain' and archived and f not in ledger:
            drift.append(f'取代链漂移: {f} 索引归档族但头块 plain 且不在 §4.2 淘汰账')
        if hs != 'plain' or archived:
            non_current += 1
    if non_current < LEDGER_DECLARED:
        drift.append(f'非现行总数 {non_current} < 淘汰账声明 {LEDGER_DECLARED}')

    # —— 面 4：轮次记录冻结 + docs/rounds 分条契约（2026-12-26 冲突根治）——
    legacy = documents.get(LEGACY_ROUNDS)
    if legacy is None:
        drift.append(f'轮次记录缺失: docs/{LEGACY_ROUNDS}')
    elif hashlib.sha256(legacy.encode('utf-8')).hexdigest() != LEGACY_ROUNDS_SHA256:
        drift.append(
            f'docs/{LEGACY_ROUNDS} 已冻结（sha 漂移）：新条目请写入 docs/rounds/<YYYY-MM-DD>-<slug>.md'
            '（格式见 docs/rounds/README.md），不再向共享台账追加')
    seen_heading = {line.strip(): LEGACY_ROUNDS
                    for line in (legacy or '').splitlines() if line.startswith('### ')}
    for f in sorted(rounds):
        if f == ROUNDS_README:
            continue
        text = documents[f]
        m = ROUND_NAME_RE.match(f)
        if not m:
            drift.append(f'rounds 文件名不合契约: {f}（应为 docs/rounds/YYYY-MM-DD-slug.md）')
            continue
        day = m.group(1)
        text_lines = [ln for ln in text.splitlines() if ln.strip()]
        if not text_lines or not text_lines[0].startswith('### '):
            drift.append(f'rounds 缺条目头: {f}（首行须为 ### 方向 …（{day}））')
            continue
        hm = ROUND_HEADING_RE.match(text_lines[0])
        if hm is None or hm.group(1) != day:
            drift.append(f'rounds 条目头日期不合契约: {f}（应为 ### 方向 …（{day}））')
        if not '\n'.join(text_lines[1:]).strip():
            drift.append(f'rounds 条目缺正文: {f}')
        heading = text_lines[0].strip()
        if heading in seen_heading:
            drift.append(f'轮次条目重复: {seen_heading[heading]} 与 {f} 标题相同 [{heading}]')
        else:
            seen_heading[heading] = f

    if drift:
        raise ValueError('; '.join(drift))

    note = (f'全量钉板 {len(settled_files)}/{declared}：§4.1 核心展开 {len(core)} 件，'
            f'显式枚举 {len(explicit)} 件（索引定稿 {len(by_index)} + 现行标准头块 {len(by_header)}）')
    return {
        'schema': 'berry.docs-audit.v1',
        'settled_checked': len(settled_files),
        'settled_declared': declared,
        'settled_sources': {'core': len(core), 'explicit': len(explicit),
                            'index_final': len(by_index), 'current_standard': len(by_header)},
        'settled_note': note,
        'summary_note': note,
        'index_files': len(files),
        'rounds_files': len(rounds) - (1 if ROUNDS_README in rounds else 0),
        'ledger_files': len(ledger),
        'non_current_files': non_current,
        'drift_fixed': [
            'docs/索引.md:207 BerryDesign-F3 现行→已被取代（头块历史归档十维标记）',
            'docs/索引.md:244 BerrySession-P1 现行→已被取代（头块历史归档十维标记）',
            'docs/MIRROR.md 索引补录（导航·现行）',
            'docs/轮次实施记录.md 索引补录（实施记录·现行）',
        ],
    }


def self_test() -> int:
    """在真仓基线上逐次只改一个输入。既不复制 docs/，也不预先修正待检索引。"""
    docs = read_documents(REPO)
    receipt = audit(docs, EXPLICIT_SETTLED)
    if (receipt['settled_checked'] != 73 or receipt['settled_declared'] != 73
            or receipt['settled_sources'] != {'core': 62, 'explicit': 11,
                                              'index_final': 8, 'current_standard': 3}):
        raise AssertionError(f'基准或来源拆分漂移: {receipt}')
    legs = 0

    def expect_red(tag, changed=None, explicit=EXPLICIT_SETTLED):
        nonlocal legs
        legs += 1
        try:
            audit({**docs, **(changed or {})}, explicit)
        except ValueError as e:
            if tag not in str(e):
                raise AssertionError(f'变异 {tag} 红因不符: {e}') from e
            return
        raise AssertionError(f'变异 {tag} 未红（应拒未拒）')

    # 原五腿：摘定稿行、翻归档标签、摘取代标记、未登记、幽灵登记。
    idx = docs[INDEX]
    row = next(line for line in idx.splitlines() if line.startswith('| [版本管理标准v1.0.md]'))
    expect_red('版本管理标准v1.0.md: 索引未登记', {INDEX: idx.replace(row + '\n', '', 1)})
    row = next(line for line in idx.splitlines() if line.startswith('| [系统优化路线图-v1.0.md]'))
    expect_red('取代链漂移', {INDEX: idx.replace(row, row.replace('现行', '历史归档', 1), 1)})
    old = '策略服务用户指南-v1.1.md'
    expect_red('取代链漂移', {old: docs[old].replace('Superseded-by', 'X', 1)})
    expect_red('未入索引', {'ZZ-未登记草稿-v1.0.md': '# test\n'})
    expect_red('索引登记但文件缺席', {INDEX: idx.replace('测试策略-v1.0.md', '测试策略-v1.0X.md')})

    # 显式表删一件、加幽灵件；等量换入在册普通件或重复件也不能凑满 73。
    short = EXPLICIT_SETTLED[:-1]
    expect_red('显式枚举漂移: 漏列', explicit=short)
    expect_red('定稿基准文件缺席: ZZ-幽灵.md', explicit=EXPLICIT_SETTLED + ('ZZ-幽灵.md',))
    expect_red('显式枚举漂移', explicit=short + ('命令速览.md',))
    expect_red('定稿基准重复', explicit=short + ('版本管理标准v1.0.md',))

    # 反向对账：不能只看非归档；定稿标签与头块现行身份均构成独立证据。
    expect_red('显式枚举漂移', {INDEX: idx.replace('定稿 · 方法论基线', '草案 · 方法论基线', 1)})
    standard = 'BerryBoot-BootProgress-P1-v1.3.md'
    expect_red('显式枚举漂移', {standard: docs[standard].replace('Type: standard', 'Type: note', 1)})
    expect_red('头块含归档', {standard: docs[standard].replace('Status: current', 'Status: historical', 1)})
    master = docs[MASTER]
    for name in (MASTER, SLICES):
        expect_red('现行版本快照硬编码', {name: docs[name].replace('> **状态快照**', '> **状态快照** `0.2.1-beta.9`')})
        expect_red('动态版本入口缺席', {name: docs[name].replace('tools/check-version-sources.py', '旧口径')})
    # Regression: two different 08 entries and a blank line once hid 09–12.
    def live_row(section, key):
        body = master.split(f'\n## §{section} ', 1)[1].split('\n## ', 1)[0]
        return next(row for row in body.splitlines() if row.startswith(f'| {key} '))

    sixth, eighth, last = live_row(1, '6'), live_row(3, '08'), live_row(3, '12')
    expect_red('§3 实施表断行', {MASTER: master.replace(eighth, eighth + '\n' + eighth, 1)})
    expect_red('§3 实施表断行', {MASTER: master.replace(eighth, '\n' + eighth, 1)})
    expect_red('§3 实施表多余编号行', {MASTER: master.replace(last, last + '\n' + last, 1)})
    expect_red('§1 实施表断行', {MASTER: master.replace(sixth, sixth.replace('| 6 ', '| 5 ', 1), 1)})
    expect_red('验收工具缺席', {MASTER: master.replace(eighth, eighth[:-1] + ' tools/ZZ-missing.py |', 1)})
    expect_red('总纲 §4.1 声明 72 件', {MASTER: master.replace('73 件定稿基准', '72 件定稿基准', 1)})
    expect_red('核心摘要漂移', {MASTER: master.replace('SDK-2 四件', 'SDK-2 三件', 1)})

    # 面 4 变异（docs/rounds 拆分）：冻结哈希、文件名、日期头、重复条目；合法新条目应绿。
    expect_red('已冻结', {LEGACY_ROUNDS: docs[LEGACY_ROUNDS]
                          + '\n### 方向 99 追加（2026-12-26）\n测试。\n'})
    good_round = '### 方向 99 测试条目（2026-12-27）\n本轮测试。\n'
    expect_red('rounds 文件名不合契约', {'rounds/not-a-date.md': good_round})
    expect_red('rounds 条目头日期不合契约',
               {'rounds/2026-12-27-test.md': '### 方向 99 测试条目（2026-12-28）\n本轮测试。\n'})
    first_legacy_heading = next(l for l in docs[LEGACY_ROUNDS].splitlines() if l.startswith('### '))
    expect_red('轮次条目重复', {'rounds/2026-12-27-dup.md': first_legacy_heading + '\n重复。\n'})
    legs += 1
    try:
        audit({**docs, 'rounds/2026-12-27-test.md': good_round}, EXPLICIT_SETTLED)
    except ValueError as e:
        raise AssertionError(f'合法 rounds 新条目应绿却红: {e}') from e

    print(f'docs-audit self-test: PASS（{legs - 1} 负例检出 + 合法新增与基线绿）')
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument('--check', action='store_true', help='对真仓跑三面（默认）')
    ap.add_argument('--self-test', action='store_true', help='纯内存变异矩阵')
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
