"""纯宿主合成夹具；只在 TemporaryDirectory 内生成，不是实机或仿真验收记录。"""
import hashlib
import json

from board_evidence import REQUIRED


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def write_assets(root, spec):
    for row in [*spec['firmware'], *spec['blobs'], *spec['artifacts']['partitions']]:
        path = root / row['path']
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b'synthetic asset')
    path = root / spec['supply_chain']['sbom_path']
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b'{}')


def fixture(root, spec, *, source=None, mutate=lambda row: None):
    ver, inputs = spec['verification'], spec['inputs']
    stage = ver['bringup_stage']
    if stage == 0:
        return
    board = inputs['board']
    sim = stage == 2
    identity = dict(board_id=board['id'], board_rev=board['board_rev'], entry_el=board['entry_el'],
                    source=source or ('sim' if sim else 'hw'), boot_fw='SYNTHETIC-ONLY',
                    inputs_sha256=digest(json.dumps(inputs, sort_keys=True, separators=(',', ':')).encode()))
    slots = sorted({b['slot'] for b in spec['blobs']} | {f['subsystem'] for f in spec['firmware']})
    lines = ['schema = "berry.bringup.v1"', f'stage = {stage}', f'slots = {json.dumps(slots)}']
    lines.extend(f'{k} = {json.dumps(v)}' for k, v in identity.items())
    for i in range(stage + 1):
        lines.extend(['[[stages]]', f'stage = {i}'])
        kinds = list(REQUIRED[i])
        if i == 5:
            kinds.extend('slot:' + s for s in slots)
        for n, kind in enumerate(kinds):
            report = dict(schema='berry.bringup-record.v1', **identity, stage=i, kind=kind,
                          log='synthetic fixture: ' + kind)
            if sim and kind == 'ready':
                report['topology'] = ver['sim_topology']
            if kind == 'bcts':
                report['frozen_version'] = ver['bcts_frozen_version']
            if kind.startswith('slot:'):
                report['conformance'] = dict.fromkeys(('positive', 'degraded', 'disclosure', 'isolation'), 'pass')
            mutate(report)
            data = json.dumps(report, sort_keys=True).encode()
            path = f'report-{i}-{n}.json'
            (root / path).write_bytes(data)
            lines.extend(['[[stages.artifacts]]', f'kind = "{kind}"', f'path = "{path}"',
                          f'sha256 = "{digest(data)}"', f'markers = ["synthetic fixture: {kind}"]'])
            if kind == 'recovery' and stage >= 3:
                ver['recovery_evidence_sha256'] = digest(data)
            if kind == 'bcts':
                ver['bcts_report_sha256'] = digest(data)
            if kind == 'budget' and ver.get('form_factor') == 'watch':
                ver['power_budget_report_sha256'] = digest(data)
    raw = ('\n'.join(lines) + '\n').encode()
    name = 'bringup-evidence.toml'
    (root / name).write_bytes(raw)
    ver.update(boot_fw=identity['boot_fw'], evidence_path=name)
    ver['sim_evidence_sha256' if sim else 'device_evidence_sha256'] = digest(raw)
