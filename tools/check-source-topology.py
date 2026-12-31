#!/usr/bin/env python3
"""静态核对 Core × SoC × Board × Product 来源、可选发行锁及指定本地 Git 镜像。"""
import argparse
import copy
import hashlib
import json
from pathlib import Path
import sys
import tempfile
import tomllib

from board_evidence import read_file, require
from release_lock import needs_bundle, verify_input_files, verify_lock
from source_topology import INPUT_SECTIONS, check_sources


def audit(path: Path, release=None, root=None, mirrors=None, input_files=None):
    raw = read_file(path.parent, path.name)
    lock = None
    if release:
        lock = tomllib.loads(release.read_text(encoding="utf-8"))
        if root is None and needs_bundle(lock):
            root = release.parent
        errors = verify_lock(lock, root)
        require(not errors, "; ".join(errors))
        name = lock["supply_chain"].get("source_manifest_path")
        if name:
            require(path.resolve() == (root / name).resolve(), "清单路径与锁不符")
    receipt = check_sources(raw, path.parent, lock, mirrors)
    receipt["input_bindings"] = "NOT_RUN"
    if input_files is not None:
        if lock is None:
            raise ValueError("四元输入绑定须提供发行锁")
        # check_sources above binds manifest identity, commit and platform to
        # the lock. The same lock must also name all four selected payloads.
        require(bool(lock['supply_chain'].get('source_manifest_sha256')), '四元输入绑定须锁定来源清单摘要')
        errors = verify_input_files(lock, input_files)
        require(not errors, '; '.join(errors))
        receipt.update(input_bindings='BOUND', input_layers=list(INPUT_SECTIONS))
    return receipt


def self_test():
    from board_evidence_fixture import write_assets
    import release_lock
    from release_lock import _sample_spec, generate_lock, verify_lock_file
    from source_topology import _git, platform_interval

    fixture = Path(__file__).parent / "fixtures" / "source-topology.toml"
    raw = fixture.read_bytes()
    original = tomllib.loads(raw.decode())
    receipt = audit(fixture)
    require(receipt["source_independence"] == "NOT_PROVEN" and receipt["repositories"] == 4
            and receipt["commits"] == dict.fromkeys(INPUT_SECTIONS, "NOT_RUN"), "无镜像回执漂移")
    require(platform_interval(">0, >1, <=4, <4") == (2, 3), "区间交集错误")
    rejected = []

    def reject(label, reason, fn):
        try:
            fn()
        except ValueError as exc:
            if reason == 'TOML':
                require(isinstance(exc, tomllib.TOMLDecodeError), f"{label}: 未在 TOML 层拒绝")
            else:
                require(reason in str(exc), f"{label}: 误因拒绝：{exc}")
            rejected.append(label)
        else:
            raise AssertionError(f"应拒未拒：{label}")

    def render(doc):
        # 仅夹具的简单表、标量与字符串数组；变异同样经过 TOML 入口。
        out = ['schema = ' + json.dumps(doc['schema'])]
        if not doc['exceptions']:
            out.append('exceptions = []')
        for row in doc['exceptions']:
            out.append('[[exceptions]]')
            out.extend(f'{k} = {json.dumps(v)}' for k, v in row.items())
        for kind, row in doc['sources'].items():
            out.append(f'[sources.{kind}]')
            out.extend(f'{k} = {json.dumps(v)}' for k, v in row.items())
        return '\n'.join(out).encode()

    def mutate(doc, layer, **changes):
        mod = copy.deepcopy(doc)
        mod['sources'][layer].update(changes)
        return render(mod)

    with tempfile.TemporaryDirectory() as td:
        root = Path(td)

        def check(data, **mirrors):
            return check_sources(data, root, mirrors=mirrors)

        reject('坏 schema', '清单版本', lambda: check(raw.replace(b'.v1', b'.v0')))
        reject('层缺失', 'sources:', lambda: check(raw.split(b'[sources.product]')[0]))
        reject('额外层', 'sources:', lambda: check(raw + b'\n[sources.extra]'))
        reject('重复键', 'TOML', lambda: check(raw + b'\nversion="0.0.0"'))
        for alias in ('ssh://git@GIT.example.org:2222/BERRY/berryos/',
                      'https://git.example.org/berry/berryos.GIT'):
            reject('仓别名 ' + alias, '同仓缺显式', lambda: check(mutate(original, 'board', repo=alias)))
        for bad in ('http://git.example.org/core', 'https://git.example.org:0/core',
                    'https://git.example.org:99999/core', 'https://user@git.example.org/core',
                    'ssh://git:pw@git.example.org/core', 'https://demo.invalid/r', 'https://bad_host/r',
                    'https://git.example.org//core', 'https://git.example.org/../core',
                    'https://git.example.org/a%2fb', 'https://git.example.org/core#x',
                    'https://git.example.org/core?ref=1', 'https://git.example.org/core.git.git',
                    'https://git.example.org/r\n'):
            reject('非法仓地址 ' + bad, '规范 HTTPS/SSH', lambda: check(mutate(original, 'core', repo=bad)))
        for bad in ('/abs', '../dir', 'a//b', './dir', 'a\\b', '.git'):
            reject('非法路径 ' + bad, '规范相对路径', lambda: check(mutate(original, 'core', repo=bad)))
        reject('空来源', 'repo 无效', lambda: check(mutate(original, 'core', repo='')))
        for field, value, reason in (
            ('arch', 'x86_64', 'arch'), ('git_commit', 'a' * 39, 'git_commit'),
            ('git_commit', '0' * 40, 'git_commit'), ('git_commit', 'B' * 40, 'git_commit'),
            ('version', 'latest', 'version'), ('version', '0.1.0-beta.01', 'version'),
            ('version', '0.01.0', 'version'), ('subdir', 'a/../b', '规范相对路径'),
            ('mirror', '/any', '字段'), ('platform_level', '>=3', '不含 Core'),
            ('platform_level', '>=1,,<4', '格式'), ('platform_level', True, '区间须为'),
            ('platform_level', '>=5,<5', '区间为空'), ('platform_level', '>=1, <3', '不包含于 Board'),
        ):
            reject(f'board.{field}={value}', reason, lambda: check(mutate(original, 'board', **{field: value})))
        for v in (True, 0, 2**32, '2'):
            reject(f'core {v}', '正 u32', lambda: check(mutate(original, 'core', platform_level=v)))
        for kind in ('soc', 'product'):
            reject(kind, '不含 Core', lambda: check(mutate(original, kind, platform_level='>2')))

        # 在临时目录造一个极小的本地仓；无克隆、无用户配置、无网络。
        repo = root / 'mirror.git'
        repo.mkdir()
        _git(repo, 'init', '--bare', '--template=', '--object-format=sha1', '-q')
        core = original['sources']['core']
        _git(repo, 'config', 'remote.origin.url', core['repo'])
        empty = _git(repo, 'mktree')
        blob = _git(repo, 'hash-object', '-w', '--stdin', data=b'fixture')
        tree = _git(repo, 'mktree', data=(f'040000 tree {empty}\tchip\n040000 tree {empty}\tboard\n'
                                          f'100644 blob {blob}\tREADME\n').encode())

        def commit(msg):
            return _git(repo, '-c', 'user.name=fixture', '-c', 'user.email=fixture@example.org',
                        'commit-tree', tree, '-m', msg)

        oid = commit('fixture')
        _git(repo, 'update-ref', 'refs/heads/main', oid)
        live = mutate(original, 'core', git_commit=oid)
        ok = check(live, core=repo)
        require(ok['commits'] == dict(dict.fromkeys(INPUT_SECTIONS, 'NOT_RUN'), core='PASS')
                and ok['source_independence'] == 'NOT_PROVEN', '本地镜像回执越权')
        reject('错仓', 'origin', lambda: check(live, soc=repo))
        reject('镜像不存在', '镜像缺失', lambda: check(live, core=root / 'absent'))
        reject('异仓复用镜像', '复用同一镜像', lambda: check(live, core=repo, product=repo))
        reject('镜像目录实为文件', '不是 Git 子树',
               lambda: check(mutate(original, 'core', git_commit=oid, subdir='README'), core=repo))
        shared_remote = tomllib.loads(live.decode())
        shared_remote['sources']['core']['subdir'] = 'chip'
        shared_remote['sources']['board'].update(repo=core['repo'], git_commit=oid, subdir='board')
        shared_remote['exceptions'] = [dict(layers=['core', 'board'], reason='合成镜像')]
        require(check(render(shared_remote), core=repo)['commits']['board'] == 'PASS', '同仓镜像未联验')
        reject('同仓多镜像', '同一镜像', lambda: check(render(shared_remote), core=repo, board=root))
        reject('缺提交', 'cat-file', lambda: check(raw, core=repo))
        reject('非提交对象', '非提交', lambda: check(mutate(original, 'core', git_commit=tree), core=repo))
        orphan = commit('orphan')
        reject('孤儿提交', '不可达', lambda: check(mutate(original, 'core', git_commit=orphan), core=repo))
        reject('幽灵子树', 'cat-file', lambda: check(mutate(original, 'core', git_commit=oid, subdir='ghost'), core=repo))

        shared = copy.deepcopy(original)
        shared['exceptions'] = [dict(layers=['soc', 'board'], reason='合成：分目录维护')]
        soc, board = shared['sources']['soc'], shared['sources']['board']
        soc.update(repo='platform/chip')
        board.update(repo='platform/board', git_commit=soc['git_commit'])
        for name in ('chip', 'board'):
            (root / 'platform' / name).mkdir(parents=True)
        (root / 'platform/alias').symlink_to('chip', target_is_directory=True)
        require(check(render(shared))['repositories'] == 3, '同仓分目录未放行')
        reject('in-tree 镜像错位', '清单根目录', lambda: check(render(shared), soc=repo))
        (root / 'platform/chip/.git').mkdir()
        reject('嵌套 Git 仓', '嵌套', lambda: check(render(shared)))
        (root / 'platform/chip/.git').rmdir()
        for name, reason in [('platform', '重叠'), ('platform/chip', '重复'),
                             ('platform/none', '目录缺失'), ('platform/alias', '符号链接')]:
            reject(name, reason, lambda: check(mutate(shared, 'board', repo=name)))
        reject('同仓错提交', '同一提交', lambda: check(mutate(shared, 'soc', git_commit='e' * 40)))
        for entries in ([], [dict(layers=['board'], reason='x')], shared['exceptions'] * 2,
                        [dict(layers=['board', 'soc'], reason='')], [dict(layers=['soc', 'soc'], reason='x')]):
            reject('无效同仓例外', '例外' if entries else '同仓缺显式',
                   lambda: check(render(dict(shared, exceptions=entries))))
        soc.update(repo='https://git.example.org/berry/shared.git', subdir='chip')
        board.update(repo='ssh://git@git.example.org/berry/shared', subdir='boards/demo')
        require(check(render(shared))['repositories'] == 3, '同仓 URL 别名没有归并')
        reject('同目录异版本', '重复', lambda: check(mutate(shared, 'board', subdir='Chip')))
        reject('同仓整仓例外', '重叠', lambda: check(render(shared).replace(b'subdir = "chip"', b'')))

        # 联合走实际生成、落盘、再验锁；即使重封锁本身也要拒绝来源漂移。
        spec = _sample_spec('L1_ASSEMBLABLE')
        write_assets(root, spec)
        spec['platform_level'] = core['platform_level']
        for kind, row in original['sources'].items():
            target = spec['inputs'][kind]
            for key in ('repo', 'version', 'git_commit'):
                target[key] = row[key]
            if kind != 'core':
                target['platform_level_req'] = row['platform_level']
        path, release = root / 'sources.toml', root / 'release.lock.toml'
        co_repo = copy.deepcopy(spec)
        file_inputs = {}
        for kind in INPUT_SECTIONS:
            section = co_repo['inputs'][kind]
            data = f'synthetic {kind}'.encode()
            file_inputs[kind] = root / 'selected-inputs' / f'opaque-{kind}.payload'
            file_inputs[kind].parent.mkdir(parents=True, exist_ok=True)
            file_inputs[kind].write_bytes(data)
            field = 'manifest_sha256' if kind == 'product' else 'artifact_sha256'
            section[field] = hashlib.sha256(data).hexdigest()
            for key in ('repo', 'git_commit'):
                section[key] = shared['sources'][kind][key]
        path.write_bytes(render(shared))
        co_repo['supply_chain'].update(source_manifest_path=path.name,
                                       source_manifest_sha256=hashlib.sha256(path.read_bytes()).hexdigest())
        release.write_text(generate_lock(co_repo, root)[1], encoding='utf-8')
        require(not verify_lock_file(release, input_files=file_inputs), '同仓分目录夹具应通过普通校验')
        errors = verify_lock_file(release, input_files=file_inputs, l1_machine_check=True)
        require(len(errors) == 1 and '重复来源仓' in errors[0], '同仓例外放宽了严格 L1 门')
        rejected.append('L1 严格门同仓例外')
        bound = audit(path, release, input_files=file_inputs)
        require(bound['input_bindings'] == 'BOUND' and bound['input_layers'] == list(INPUT_SECTIONS),
                '四元输入绑定正例失败')
        reject('缺一层输入', '须各提供一份',
               lambda: audit(path, release, input_files={k: v for k, v in file_inputs.items() if k != 'board'}))
        reject('输入层错绑', 'artifact_sha256',
               lambda: audit(path, release, input_files=dict(file_inputs, core=file_inputs['soc'])))
        cross = copy.deepcopy(shared)
        cross['sources']['core']['git_commit'] = 'e' * 40
        cross_path = root / 'cross-sources.toml'
        cross_path.write_bytes(render(cross))
        cross_lock = tomllib.loads(release.read_text())
        cross_lock['supply_chain'].update(
            source_manifest_path=cross_path.name,
            source_manifest_sha256=hashlib.sha256(cross_path.read_bytes()).hexdigest(),
        )
        cross_lock['supply_chain']['canonical_sha256'] = release_lock.compute_canonical_sha256(cross_lock)
        cross_release = root / 'cross-release.lock.toml'
        cross_release.write_text(release_lock.render_lock(cross_lock), encoding='utf-8')
        reject('跨提交来源错配', 'git_commit 与锁不符',
               lambda: audit(cross_path, cross_release, input_files=file_inputs))
        path.write_bytes(raw)
        release.write_text(generate_lock(spec, root)[1], encoding='utf-8')
        old = audit(path, release)
        require(old['release_lock'] == 'PASS' and old['manifest_digest'] == 'NOT_RUN', '旧锁来源字段配对失败')
        spec['supply_chain'].update(source_manifest_path=path.name, source_manifest_sha256=hashlib.sha256(raw).hexdigest())
        release.write_text(generate_lock(spec, root)[1], encoding='utf-8')
        require(not verify_lock_file(release) and audit(path, release)['manifest_digest'] == 'PASS', '锁旁来源不通过')
        (root / 'alias.toml').symlink_to(path.name)
        for name, reason in (('alias.toml', '符号链接'), ('../sources.toml', '越界')):
            bad = copy.deepcopy(spec)
            bad['supply_chain']['source_manifest_path'] = name
            reject(f'无效来源路径 {name}', reason, lambda: generate_lock(bad, root))
        for key in ('source_manifest_path', 'source_manifest_sha256'):
            bad = copy.deepcopy(spec)
            del bad['supply_chain'][key]
            reject(f'缺 {key}', '成对', lambda: generate_lock(bad, root))
        for key, value in (('repo', core['repo']), ('version', '0.4.0'),
                           ('git_commit', 'e' * 40), ('platform_level_req', '>=1, <10')):
            bad = copy.deepcopy(spec)
            bad['inputs']['board'][key] = value
            reject(f'重封锁 {key}', '与锁不符', lambda: generate_lock(bad, root))
        alt = root / 'also.toml'
        alt.write_bytes(raw)
        reject('替换清单路径', '路径与锁不符', lambda: audit(alt, release))
        path.write_bytes(raw + b'\n')
        require(any('SHA-256' in e for e in verify_lock_file(release)), '锁未拒绝清单字节漂移')
        rejected.append('清单字节漂移')
        path.unlink()
        require(any('文件缺失' in e for e in verify_lock_file(release)), '锁未拒绝幽灵清单')
        rejected.append('幽灵清单')
    print(f'source-topology: PASS（合成夹具，{len(rejected)} 变异全拒，source_independence=NOT_PROVEN）')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('manifest', type=Path, nargs='?')
    parser.add_argument('--release-lock', type=Path)
    parser.add_argument('--root', type=Path, help='发行锁包根目录，默认锁旁')
    parser.add_argument('--mirror', action='append', default=[], metavar='LAYER=DIR', help='指定本地 Git 镜像，可重复')
    parser.add_argument('--input-file', action='append', default=[], metavar='LAYER=PATH',
                        help='显式绑定四元输入文件，可重复；须配合 --release-lock')
    parser.add_argument('--self-test', action='store_true')
    args = parser.parse_args()
    if args.self_test:
        if args.manifest or args.release_lock or args.root or args.mirror or args.input_file:
            parser.error('自检不得混入外部输入')
        self_test()
        return 0
    if not args.manifest or (args.root and not args.release_lock) or (args.input_file and not args.release_lock):
        parser.error('须传入 manifest；--root/--input-file 须配合 --release-lock')
    mirrors = {}
    for entry in args.mirror:
        kind, _, path = entry.partition('=')
        if kind not in INPUT_SECTIONS or kind in mirrors or not path:
            parser.error('--mirror 须指定唯一的 core、soc、board 或 product=DIR')
        mirrors[kind] = Path(path)
    input_files = {}
    for entry in args.input_file:
        kind, _, path = entry.partition('=')
        if kind not in INPUT_SECTIONS or kind in input_files or not path:
            parser.error('--input-file 须指定唯一的 core、soc、board 或 product=PATH')
        input_files[kind] = Path(path)
    try:
        receipt = audit(args.manifest, args.release_lock, args.root, mirrors,
                        input_files if input_files else None)
        print(json.dumps(receipt, sort_keys=True))
    except (ValueError, OSError, RuntimeError, TypeError) as exc:
        print(f'source-topology: FAIL: {exc}; source_independence=NOT_PROVEN', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
