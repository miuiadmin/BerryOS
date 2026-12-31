"""BSP §6 的离线证据包。PASS 只说明记录与锁一致，不认证采集设备。"""
from __future__ import annotations

import hashlib
import json
import re
import tomllib
from pathlib import Path

# 发行门的数值约束；BSP §6.1 规定证据，未规定 L 与 Stage 等价。
STAGES = {
    'L1_ASSEMBLABLE': (0, 1),
    'L2_SIM_BOOTED': (2,),
    'L3_HW_INSTALLED': (3, 4),
    'L4_SUPPORTED': (5,),
}
REQUIRED = (
    ('runbook', 'recovery'),
    ('cold_boot', 'fdt', 'dram', 'reserved_no_map'),
    ('irq', 'devmgr_dtb', 'shell', 'ready', 'unready'),
    ('smp_sgi', 'storage_reboot', 'network', 'headless_negative'),
    ('compositor', 'touch_resume', 'screen_off'),
    ('bcts', 'budget'),
)
MAX_BYTES = 1024 * 1024


def require(condition, message):
    if not condition:
        raise ValueError(message)


def text(value):
    return isinstance(value, str) and bool(value.strip())


def fields(table, names, where):
    require(isinstance(table, dict) and table.keys() == set(names), f'{where}: 字段须为 {sorted(names)}')


def read_file(root: Path, name: str, digest: str | None = None) -> bytes:
    """证据是有界的结构化摘录；相对目录内逐段禁符号链接。"""
    require(text(name) and not Path(name).anchor and '\\' not in name, '证据须为相对路径')
    path = root
    for segment in name.split('/'):
        require(segment not in ('', '.', '..'), '证据路径含空段或越界')
        path = path / segment
        require(not path.is_symlink(), f'证据路径含符号链接: {name}')
    require(path.is_file(), f'证据文件缺失: {name}')
    with path.open('rb') as stream:
        raw = stream.read(MAX_BYTES + 1)
    require(0 < len(raw) <= MAX_BYTES, f'证据大小越界: {name}')
    if digest is not None:
        require(hashlib.sha256(raw).hexdigest() == digest, f'证据 SHA-256 不符: {name}')
    return raw


def unique_object(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), 'JSON 重复字段')
    return obj


def check_manifest(raw: bytes, root: Path, lock=None):
    doc = tomllib.loads(raw.decode('utf-8'))
    names = ('board_id', 'board_rev', 'boot_fw', 'entry_el', 'source', 'inputs_sha256')
    fields(doc, (*names, 'schema', 'stage', 'slots', 'stages'), 'manifest')
    require(doc['schema'] == 'berry.bringup.v1' and all(text(doc[k]) for k in names), '清单版本或身份无效')
    identity = {k: doc[k] for k in names}
    binding = doc['inputs_sha256']
    require(re.fullmatch('[0-9a-f]{64}', binding) and binding != '0' * 64, '四输入摘要无效')
    require(doc['entry_el'] in ('el1', 'el2') and doc['source'] in ('sim', 'hw'), '入口 EL 或来源无效')
    stage = doc['stage']
    require(type(stage) is int and 0 <= stage <= 5, 'stage 越界')
    slots = doc['slots']
    require(isinstance(slots, list) and all(text(s) for s in slots) and len(slots) == len(set(slots)), '槽位表无效')
    expected = {}
    context = {}
    if lock is not None:
        ver, inputs = lock['verification'], lock['inputs']
        board = inputs['board']
        for field, value in [('board_id', board['id']), ('board_rev', board['board_rev']),
                             ('entry_el', board['entry_el']), ('boot_fw', ver['boot_fw']),
                             ('stage', ver['bringup_stage'])]:
            require(doc[field] == value, f'{field} 与发行锁不符')
        canonical = json.dumps(inputs, sort_keys=True, separators=(',', ':'), ensure_ascii=True)
        require(binding == hashlib.sha256(canonical.encode()).hexdigest(), '四输入/提交与发行锁不符')
        claim = ver['claim_level']
        if claim != 'L2_SIM_BOOTED':
            require(doc['source'] == 'hw', '模拟证据不得支持实机声明')
            if stage >= 3:
                expected['recovery'] = ver['recovery_evidence_sha256']
        if claim == 'L2_SIM_BOOTED':
            context['ready'] = ('topology', ver['sim_topology'])
            require(doc['source'] == 'sim', '仿真声明须绑定 sim 来源')
        if claim == 'L4_SUPPORTED':
            context['bcts'] = ('frozen_version', ver['bcts_frozen_version'])
            expected['bcts'] = ver['bcts_report_sha256']
            if ver.get('form_factor') == 'watch':
                expected['budget'] = ver['power_budget_report_sha256']
            # Keep the inventory cardinality, not only its set identity.  A
            # duplicate blob slot in a malformed lock used to collapse here,
            # letting one slot report stand in for two locked artifacts.
            required_slots = [b['slot'] for b in lock.get('blobs', [])]
            # A PIL subsystem may legitimately have multiple locked segments
            # (for example .mdt plus .bNN); those files still share one Stage 5
            # business slot and therefore contribute one evidence record.
            required_slots.extend({f['subsystem'] for f in lock.get('firmware', [])})
            require(sorted(slots) == sorted(required_slots), 'Stage 5 槽位与 blobs/firmware 不符')

    rows = doc['stages']
    require(isinstance(rows, list) and len(rows) == stage + 1, '阶段缺失或越级')
    used = set()
    for i, row in enumerate(rows):
        fields(row, ('stage', 'artifacts'), f'Stage {i}')
        require(type(row['stage']) is int and row['stage'] == i, f'Stage {i}: 跳级或重复')
        pending = set(REQUIRED[i])
        if i == 5:
            pending.update('slot:' + s for s in slots)
        require(isinstance(row['artifacts'], list), 'artifacts 须为表数组')
        for artifact in row['artifacts']:
            fields(artifact, ('kind', 'path', 'sha256', 'markers'), 'artifact')
            kind, path, digest, markers = (artifact[k] for k in ('kind', 'path', 'sha256', 'markers'))
            require(text(kind) and kind in pending, f'Stage {i}: 未知或重复件 {kind}')
            pending.remove(kind)
            require(text(path) and path not in used and text(digest), f'{kind}: 路径复用或摘要缺失')
            used.add(path)
            if kind in expected:
                require(expected[kind] == digest, f'{kind} 摘要与锁不符')
            require(isinstance(markers, list) and markers and all(text(m) for m in markers), f'{kind}: markers 缺失')
            data = read_file(root, path, digest)
            report = json.loads(data.decode('utf-8'), object_pairs_hook=unique_object)
            slot = kind.startswith('slot:')
            keys = {'schema', *names, 'stage', 'kind', 'log'}
            if kind in context:
                field, expected_value = context[kind]
                require(isinstance(report, dict) and report.get(field) == expected_value, f'{field} 与锁不符')
            if kind in ('ready', 'bcts') and isinstance(report, dict):
                field = 'topology' if kind == 'ready' else 'frozen_version'
                if field in report:
                    require(text(report[field]), f'{field} 为空')
                    keys.add(field)
            if slot:
                keys.add('conformance')
            fields(report, keys, path)
            require(report['schema'] == 'berry.bringup-record.v1' and report['kind'] == kind
                    and type(report['stage']) is int and report['stage'] == i, f'{path}: 报告类型或阶段不符')
            require(all(report[k] == v for k, v in identity.items()), f'{path}: 板级身份或来源不符')
            require(text(report['log']) and all(m in report['log'] for m in markers), f'{path}: 日志标记缺失')
            if slot:
                checks = report['conformance']
                fields(checks, ('positive', 'degraded', 'disclosure', 'isolation'), path)
                require(all(v == 'pass' for v in checks.values()), f'{kind}: 逐槽验收未完成')
        require(not pending, f'Stage {i}: 缺少 {sorted(pending)}')
    return {'schema': 'berry.board-evidence.v1', **identity, 'stage': stage,
            'stages': ['PASS' if i <= stage else 'NOT_RUN' for i in range(6)],
            'artifacts': len(used), 'slots': slots, 'lock_bound': lock is not None,
            'scope': 'static-only', 'hardware': 'NOT_PROVEN'}
