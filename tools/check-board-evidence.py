#!/usr/bin/env python3
"""逐阶校验 bringup-evidence.toml 和 JSON 记录，静态通过不等于实机通过。"""
import argparse
import copy
import json
from pathlib import Path
import sys
import tempfile
import tomllib

from board_evidence import check_manifest, read_file, require
from release_lock import verify_lock


def audit(path, release=None, root=None):
    lock = None
    raw = read_file(path.parent, path.name)
    if release:
        lock = tomllib.loads(release.read_text(encoding='utf-8'))
        base = root or release.parent
        errors = verify_lock(lock, base)
        require(not errors, '; '.join(errors))
        name = lock['verification'].get('evidence_path')
        require(name and (base / name).resolve() == path.resolve(), '证据路径与发行锁不符')
    return check_manifest(raw, path.parent, lock)


def self_test():
    from board_evidence_fixture import digest, fixture, write_assets
    from release_lock import CLAIM_LEVELS, _sample_spec, compute_canonical_sha256, generate_lock, verify_lock_file

    rejected = []

    def reject(label, fn):
        try:
            fn()
        except ValueError:
            rejected.append(label)
        else:
            raise AssertionError(f'应拒未拒: {label}')

    with tempfile.TemporaryDirectory() as td:
        root = Path(td)
        path = root / 'bringup-evidence.toml'
        release = root / 'release.lock.toml'
        for i, stage in ((0, 1), (1, 2), (2, 3), (2, 4), (3, 5)):
            spec = _sample_spec(CLAIM_LEVELS[i])
            spec['verification']['bringup_stage'] = stage
            write_assets(root, spec)
            fixture(root, spec)
            doc, rendered = generate_lock(spec, root)
            release.write_text(rendered, encoding='utf-8')
            receipt = audit(path, release)
            require(receipt['stages'] == ['PASS'] * (stage + 1) + ['NOT_RUN'] * (5 - stage), '阶段回执')
            require(receipt['hardware'] == 'NOT_PROVEN', '静态验证越权')
            require(not verify_lock_file(release), '锁旁证据未验证')
            if stage == 2:
                bad = copy.deepcopy(spec)
                bad['verification']['sim_topology'] = 'different'
                reject('仿真拓扑漂移', lambda: generate_lock(bad, root))
            for other in range(6):
                if other not in ((0, 1), (2,), (3, 4), (5,))[i]:
                    bad = copy.deepcopy(doc)
                    bad['verification']['bringup_stage'] = other
                    bad['supply_chain']['canonical_sha256'] = compute_canonical_sha256(bad)
                    require(any('bringup_stage' in e for e in verify_lock(bad, root)), '阶段门漏检')
                    rejected.append(f'L{i+1}→{other}')

        for field, value in (('sha256', '0' * 64), ('size', 0)):
            bad = copy.deepcopy(doc)
            bad['firmware'][0][field] = value
            bad['supply_chain']['canonical_sha256'] = compute_canonical_sha256(bad)
            require(any('占位' in e for e in verify_lock(bad, root)), '占位漏检')
            rejected.append(f'固件占位 {field}')
        duplicate_slots = copy.deepcopy(doc)
        duplicate_slots['blobs'].append(copy.deepcopy(duplicate_slots['blobs'][0]))
        reject('Stage 5 重复槽位不得折叠成一条证据',
               lambda: check_manifest(path.read_bytes(), root, duplicate_slots))
        multi_segment = copy.deepcopy(doc)
        multi_segment['firmware'].append(copy.deepcopy(multi_segment['firmware'][0]))
        multi_segment['firmware'][-1]['path'] = 'fw/adsp.mbn.b01'
        require(check_manifest(path.read_bytes(), root, multi_segment)['stage'] == 5,
                '同一 PIL 子系统的多段固件须共用一个业务槽位')
        raw = path.read_bytes()
        for label, before, after in (
            ('跳级', b'stage = 2', b'stage = 3'),
            ('重复', b'stage = 4', b'stage = 3'),
            ('错摘要', b'sha256 = "' + digest((root / 'report-0-0.json').read_bytes()).encode(), b'sha256 = "0'),
            ('幽灵文件', b'report-0-0.json', b'missing.json'),
            ('越根', b'report-0-0.json', b'../other.json'),
            ('错来源', b'source = "hw"', b'source = "sim"'),
            ('错板修', b'r11s-pvt', b'r11s-evt'),
            ('缺标记', b'markers = ["synthetic fixture: irq"]', b'markers = []'),
            ('缺槽', b'kind = "slot:drv-gpu-adreno"', b'kind = "slot:other"'),
        ):
            require(before in raw, f'变异失去锚点: {label}')
            reject(label, lambda: check_manifest(raw.replace(before, after, 1), root))
        (root / 'alias.json').symlink_to('report-0-0.json')
        reject('同内容符号链接', lambda: check_manifest(raw.replace(b'report-0-0.json', b'alias.json'), root))
        reject('缺件', lambda: check_manifest(raw.rsplit(b'[[stages.artifacts]]', 1)[0], root))
        for key in ('recovery_evidence_sha256', 'device_evidence_sha256', 'evidence_path', 'boot_fw'):
            bad = copy.deepcopy(spec)
            del bad['verification'][key]
            reject(f'缺 {key}', lambda: generate_lock(bad, root))
        for key in ('recovery_evidence_sha256', 'device_evidence_sha256', 'bcts_report_sha256', 'boot_fw',
                    'bcts_frozen_version'):
            bad = copy.deepcopy(spec)
            bad['verification'][key] = 'a' * 64
            reject(f'错 {key}', lambda: generate_lock(bad, root))
        for field in ('board_rev', 'git_commit', 'entry_el'):
            bad = copy.deepcopy(spec)
            bad['inputs']['board'][field] = 'el2' if field == 'entry_el' else 'f' * 40
            reject(f'换板 {field}', lambda: generate_lock(bad, root))
        bad = copy.deepcopy(spec)
        bad['blobs'][0]['slot'] = 'other'
        reject('错槽', lambda: generate_lock(bad, root))
        for label, mutation in (
            ('坏 schema', lambda row: row.update(schema='bogus')),
            ('无日志', lambda row: row.update(log='')),
            ('无降级', lambda row: row.get('conformance', {}).update(degraded='fail')),
        ):
            fixture(root, spec, mutate=mutation)
            reject(label, lambda: generate_lock(spec, root))
        fixture(root, spec, source='sim')
        require(audit(path)['source'] == 'sim', '仿真标签丢失')
        reject('仿真冒充硬件', lambda: generate_lock(spec, root))
        fixture(root, spec)
        (root / 'report-0-0.json').unlink()
        require(bool(verify_lock_file(release)), '发行锁放行幽灵件')
        rejected.append('锁旁缺件')
    print(f'board-evidence: PASS（合成夹具，{len(rejected)} 变异全拒，hardware=NOT_PROVEN）')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('manifest', type=Path, nargs='?')
    parser.add_argument('--release-lock', type=Path)
    parser.add_argument('--root', type=Path)
    parser.add_argument('--self-test', action='store_true')
    args = parser.parse_args()
    if args.self_test:
        if args.manifest or args.release_lock or args.root:
            parser.error('自检不能混入外部证据')
        self_test()
        return 0
    if not args.manifest or (args.root and not args.release_lock):
        parser.error('须传入 manifest；--root 必须配合 --release-lock')
    try:
        print(json.dumps(audit(args.manifest, args.release_lock, args.root), sort_keys=True))
    except (ValueError, OSError, RecursionError) as exc:
        print(f'board-evidence: FAIL: {exc}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
