#!/usr/bin/env python3
"""双节点 BUI1 宿主事务：以真实 Rust 测试判定变异，不模拟 UI 或客机。"""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BERRY = ROOT / 'tools/berry'
SUITE = 'bui_semantic_loop'
SOURCE = Path('tests') / f'{SUITE}.rs'
REJECT = 'transaction::reject_mid_transaction'
COMMIT = 'transaction::commit_and_idempotent'
UPDATE = 'transaction::update_rejects_second_shadow_write_atomically'

# 只在 transaction 模块内单点替换。每次都须能编译、启动并由指定用例检出。
LOOP = 'for id in live.nodes {'
WRITE = 'trace.writes.push(result);'
MUTATIONS = [
    (REJECT, LOOP, 'for id in live.nodes.into_iter().take(0) {'),
    (REJECT, LOOP, 'for id in live.nodes.into_iter().take(1) {'),
    (REJECT, 'live.ui.kind_of(id) != Ok(ViewKind::Text)', 'live.ui.kind_of(id).is_err()'),
    (REJECT, LOOP, 'let _ = live.ui.drain_damage(); ' + LOOP),
    (REJECT, LOOP, 'live.ui.invalidate(live.nodes[0]).unwrap(); ' + LOOP),
    (REJECT, 'damage: *ui.damage(),', 'damage: DamageSet::new(),'),
    (REJECT, 'text: live.nodes.map(|id| ui.text_content(id).map(<[u8]>::to_vec)),',
     'text: [None, None],'),
    (COMMIT, WRITE, WRITE + ' if result.is_err() { std::mem::swap(live, &mut next); }'),
    (COMMIT, WRITE, WRITE + ' if result.is_err() { return true; }'),
    (COMMIT, '.and_then(|()| next.ui.set_a11y(id, A11Y_ROLE_TEXT, label.as_bytes()))', ''),
    (COMMIT, 'std::mem::swap(live, &mut next);', ''),
    (COMMIT, 'if identical {', 'if false {'),
    (COMMIT, 'session.apply(context, expected, bytes,',
     'session.apply(context, session.snapshot().generation, bytes,'),
    (COMMIT, 'Ok(receipt)', 'Ok(BuiApplyReceipt { generation: 0, ..receipt })'),
]

PREFIX_MUTATIONS = [
    # update lives before `mod transaction`, so these mutations compile a prefix+module candidate.
    (UPDATE,
     'if result.is_err() || next.ui().text_content(node) != Some(label.as_bytes()) {',
     'if false {'),
    (UPDATE,
     'if identical {\n            return true;\n        }',
     'if false {\n            return true;\n        }'),
    (UPDATE,
     '*live = next;',
     'let _discarded = next;'),
]

# 测试断言本身被删时，单跑正例仍可能绿；单列断言完整性，不计作编译变异。
ORACLES = (
    'assert_eq!(before.text, [Some(b"Idle".to_vec()), None]);',
    'assert_eq!(committed.generation, before.generation + 1);',
    'assert_eq!(repeat.generation, committed.generation);',
    'let repeat_next = update(',
    'fn update_rejects_second_shadow_write_atomically() {',
    'assert!(matches!(result, Ok(Err(BuiReloadError::AppRejected))));',
    'assert_eq!(before.kinds, [ViewKind::Text, ViewKind::Text]);',
    'assert!(!repeat_next.changed && repeat_next.generation == 2);',
)


def oracles_present(body):
    lines = [line.strip() for line in body.splitlines()]
    return all(lines.count(oracle) == 1 for oracle in ORACLES)


def build(host, env):
    # Cargo 只编原件。两个同名工作区复用 target 可能让 nextest 命中最后一个变异件。
    cmd = ['cargo', 'test', '--locked', '--manifest-path', str(BERRY / 'Cargo.toml'),
           '--target', host, '--test', SUITE, '--no-run', '--message-format=json-render-diagnostics']
    result = subprocess.run(cmd, cwd=ROOT, env=env, text=True, capture_output=True)
    if result.returncode:
        raise SystemExit(result.stderr)
    artifacts = [json.loads(line) for line in result.stdout.splitlines()]
    artifacts = [a for a in artifacts if a['reason'] == 'compiler-artifact']
    executables = {a['target']['name']: Path(a['executable']) for a in artifacts if a['executable']}
    suite = executables[SUITE]
    env.update(CARGO_MANIFEST_DIR=str(BERRY), CARGO_BIN_EXE_berry=str(executables['berry']))
    # 只使用本次构建实际选择的宿主 rlib，不 glob 旧产物。变异从 stdin 编译到临时目录。
    compiler = ['rustc', '--edition=2021', '--test', '--target', host, '--crate-name', SUITE,
                '-L', f'dependency={suite.parent}']
    for dep in ('berry_gfx', 'berry_svcctl', 'berry_ui', 'serde_json'):
        libs = {Path(f) for a in artifacts if a['target']['name'] == dep
                for f in a['filenames'] if f.endswith('.rlib') and Path(f).parent == suite.parent}
        if len(libs) != 1:
            raise SystemExit(f'宿主依赖缺失或不唯一：{dep}')
        compiler.extend(['--extern', f'{dep}={libs.pop()}'])
    return suite, compiler


def check(self_test):
    prefix, marker, body = (BERRY / SOURCE).read_text(encoding='utf-8').partition('mod transaction {')
    if not marker or not oracles_present(body):
        raise SystemExit('BUI 事务测试缺少代数、文本或保态断言')
    host = subprocess.check_output(['rustc', '--print', 'host-tuple'], cwd=ROOT, text=True).strip()
    with tempfile.TemporaryDirectory(prefix='bui-txn-') as tmp:
        work = Path(tmp)
        env = os.environ.copy()
        if not env.get('CARGO_TARGET_DIR'):
            env.update(CARGO_TARGET_DIR=str(work / 'target'), CARGO_PROFILE_TEST_DEBUG='0',
                       CARGO_INCREMENTAL='0')
        suite, compiler = build(host, env)

        def run(exe, *args):
            return subprocess.run([exe, '--format=pretty', '--color=never', '--test-threads=1', *args],
                                  cwd=work, env=env, text=True, stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT)

        def require_green(exe):
            baseline = run(exe, 'transaction::')
            if baseline.returncode or not all(f'test {case} ... ok' in baseline.stdout
                                              for case in (REJECT, COMMIT, UPDATE)):
                raise SystemExit('BUI 事务基线未通过：\n' + baseline.stdout)

        def compile_copy(source):
            exe = work / 'mutant'
            result = subprocess.run([*compiler, '-', '-o', exe], input=source,
                                    cwd=ROOT, env=env, text=True, capture_output=True)
            if result.returncode:
                raise SystemExit('隔离副本编译失败，不能算检出：\n' + result.stderr)
            return exe

        def run_mutation(case, source, label):
            mutant = compile_copy(source)
            result = run(mutant, '--exact', case)
            mutant.unlink()
            if (result.returncode != 101 or f'test {case} ... FAILED' not in result.stdout
                    or 'assertion ' not in result.stdout):
                raise SystemExit(f'变异未被目标测试捕获：{label}\n{result.stdout}')

        require_green(suite)
        if self_test:
            # 原件与隔离编译的空白对照均须全绿，方能把红归因于单点变异。
            control = compile_copy(prefix + marker + body)
            require_green(control)
            control.unlink()
            for oracle in ORACLES:
                if oracles_present(body.replace(oracle, '', 1)):
                    raise SystemExit(f'未发现断言被删除：{oracle}')
            for case, old, new in MUTATIONS:
                if body.count(old) != 1:
                    raise SystemExit(f'变异锚缺失或不唯一：{old}')
                run_mutation(case, prefix + marker + body.replace(old, new, 1), old)
            for case, old, new in PREFIX_MUTATIONS:
                if prefix.count(old) != 1:
                    raise SystemExit(f'update 变异锚缺失或不唯一：{old}')
                run_mutation(case, prefix.replace(old, new, 1) + marker + body, old)
    mutation_count = len(MUTATIONS) + len(PREFIX_MUTATIONS)
    print(json.dumps({'schema': 'berry.bui-transaction.v1', 'scope': 'host-candidate-transaction+update-owner',
                      'guest_confirmed': False, 'runtime_rollback': 'NOT_PROVEN',
                      'reject_preserved': True, 'idempotent_commit': True,
                      'update_reject_preserved': True, 'update_idempotent': True,
                      'compiled_mutations_rejected': mutation_count if self_test else 0,
                      'missing_oracles_rejected': len(ORACLES) if self_test else 0}))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true', help='逐项测试行为变异和断言缺失')
    check(parser.parse_args().self_test)
