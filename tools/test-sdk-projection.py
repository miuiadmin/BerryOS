#!/usr/bin/env python3
"""SDK 外壳投影宿主契约：对真实 apply 做单点变异，再执行同一组协议往返测试。"""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SDK = ROOT / 'user/berry-sdk'
SUITE = 'window_metrics_migration'
WATCH = 'watch_preserves_identity_across_widths'
NONE = 'headless_wire_frame_never_consumes_a_window_serial'
GRAPHICAL = 'graphical_shells_follow_logical_width'
UNKNOWN = 'unknown_shell_is_rejected_by_codec_and_direct_apply'

# 不在 Python 中复写 SDK 算法。每个变异必须编译成功，且由指定的 Rust 用例检出。
SHELL_RANGE = '!(1..=4).contains(&display.shell_kind)'
COMMIT = 'self.last_serial = Some(serial);'
REJECT = 'return Err(MigrationError::InvalidDisplayMetrics);'
MUTATIONS = [
    (WATCH, 'display.shell_kind == 1', 'display.shell_kind == 2'),
    (WATCH, 'SizeClass::Watch | SizeClass::Compact => 2',
     'SizeClass::Watch => 1, SizeClass::Compact => 2'),
    (NONE, SHELL_RANGE, 'display.shell_kind > 4'),
    (NONE, REJECT, COMMIT + REJECT),
    (UNKNOWN, SHELL_RANGE, '!(1..=5).contains(&display.shell_kind)'),
    (GRAPHICAL, SHELL_RANGE, '!(1..=3).contains(&display.shell_kind)'),
    (GRAPHICAL, 'SizeClass::Medium => 4', 'SizeClass::Medium => 2'),
    (WATCH, 'self.state.scroll_anchor.min(max_scroll)', 'self.state.scroll_anchor'),
    (WATCH, 'pager_page: self.state.pager_page', 'pager_page: 0'),
    (WATCH, COMMIT, COMMIT + ' self.state.scroll_anchor = 0;'),
    (WATCH, COMMIT, COMMIT + ' self.state.focus_key = None;'),
    (WATCH, COMMIT, COMMIT + ' self.state.selected_key = None;'),
    (WATCH, COMMIT, COMMIT + ' self.state.filter_key = None;'),
]


def check(self_test: bool) -> None:
    host = subprocess.check_output(['rustc', '--print', 'host-tuple'], cwd=ROOT, text=True).strip()
    # 与 berry-sdk 同级，保持 Cargo.lock 及所有 ../ 路径依赖原样。只复制源码，
    # 不改工作树原件；同批变异共用临时 target，正常结束或断言失败都会清理。
    with tempfile.TemporaryDirectory(prefix='.watchsdk-', dir=SDK.parent) as tmp:
        work = Path(tmp)
        for file in ('Cargo.toml', 'Cargo.lock'):
            shutil.copyfile(SDK / file, work / file)
        shutil.copytree(SDK / 'src', work / 'src')
        (work / 'tests').mkdir()
        suite = Path('tests') / f'{SUITE}.rs'
        shutil.copyfile(SDK / suite, work / suite)
        source = work / 'src/window_migration.rs'
        original = source.read_text(encoding='utf-8')
        cmd = ['cargo', 'test', '--frozen', '--target', host, '--test', SUITE,
               '--', '--format=pretty', '--color=never', '--test-threads=1']
        env = dict(os.environ, CARGO_TARGET_DIR=str(work / 'target'),
                   CARGO_INCREMENTAL='0', CARGO_PROFILE_TEST_DEBUG='0')

        def run(*args):
            return subprocess.run([*cmd, *args], cwd=work, env=env, text=True,
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

        baseline = run()
        if baseline.returncode or not all(f'test {case} ... ok' in baseline.stdout
                                          for case in (WATCH, NONE, GRAPHICAL, UNKNOWN)):
            raise SystemExit('SDK 投影基线未全绿：\n' + baseline.stdout)
        if self_test:
            for case, old, new in MUTATIONS:
                if original.count(old) != 1:
                    raise SystemExit(f'变异锚缺失或不唯一：{old}')
                source.write_text(original.replace(old, new), encoding='utf-8')
                result = run('--exact', case)
                if result.returncode != 101 or f'test {case} ... FAILED' not in result.stdout:
                    raise SystemExit(f'变异未被指定断言捕获：{old} → {new}\n{result.stdout}')
    print(json.dumps({'schema': 'berry.sdk-window-projection.v1', 'scope': 'host-only',
                      'watch_columns': 2, 'headless': 'InvalidDisplayMetrics',
                      'mutations_rejected': len(MUTATIONS) if self_test else 0,
                      'gui_runtime': 'NOT_PROVEN', 'power': 'NOT_PROVEN', 'hardware': 'NOT_PROVEN'}))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true', help='在基线通过后运行源码变异矩阵')
    check(parser.parse_args().self_test)
