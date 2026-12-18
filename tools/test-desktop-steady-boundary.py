#!/usr/bin/env python3
"""Prove the steady-state desktop control surface is not yet exposed.

轮 07 稳态常驻入口评估的**通道阻断证据**（#230 之后的裁定）：
desktop serve 目前只在 boot 自检窗（post_boot_checks + etc/desktop-rt 哨兵）
可达；稳态 supervise() 的 wait_many 集没有任何 desktop 端点。要接稳态需
新增持久 svcctl gift + wait_many 预算 + 生命周期交接——裁定为后续片，
本脚本把该阻断钉成机器可见事实，防止任何文档/回执宣称 steady_state=true
（对拍面在 tools/test-desktop-boundary.py 的 reject_claims）。
"""
from pathlib import Path
import json
import sys

ROOT = Path(__file__).resolve().parents[1]
MAIN = ROOT / 'user/bins/svcmgr/src/main.rs'
BOUNDARY = ROOT / 'tools/test-desktop-boundary.py'


def check(main_text=None, boundary_text=None):
    text = MAIN.read_text(encoding='utf-8') if main_text is None else main_text
    boundary = (BOUNDARY.read_text(encoding='utf-8') if boundary_text is None
                else boundary_text)
    # desktop_run_sub 每轮新建通道、只被 boot 自检窗调用。
    assert text.count('desktop_run_sub(') >= 2, 'desktop_run_sub callers drifted'
    serve_start = text.index('fn supervise(')
    serve_end = text.index('\nfn ', serve_start + 10)
    steady = text[serve_start:serve_end]
    assert 'desktop_serve_frame' not in steady, 'steady serve frame leaked into supervise()'
    assert 'DESKTOP_OV' not in steady, 'desktop overlay state leaked into supervise()'
    # 稳态函数体整体零 desktop 字样（含 wait 集构造前段——注入任何端点即红）。
    assert 'desktop' not in steady.lower(), 'desktop endpoint leaked into supervise()'
    # 稳态 wait 集显式枚举且无 desktop 端点。
    wait_start = steady.index('let mut hs =')
    wait_end = steady.index('berry_object_wait_many(', wait_start)
    wait = steady[wait_start:wait_end]
    assert 'desktop' not in wait.lower(), 'desktop endpoint in steady wait set'
    # 对拍面在位：boundary 的 reject_claims 体内必须含 steady_state 拒收模式。
    reject_start = boundary.index('def reject_claims')
    reject = boundary[reject_start:reject_start + 3000]
    assert 'steady_state' in reject.replace(' ', ''), 'boundary rejects steady claims'
    assert 'steady-state' in reject, 'boundary steady vocabulary drifted'
    return {'schema': 'berry.desktop-steady-boundary.v1', 'steady_state': False,
            'serve_surface': 'post_boot_selftest_only',
            'wait_many_desktop_endpoint': False, 'runtime_chain': 'deferred'}


def self_test():
    """变异矩阵：任何一处阻断被打破都必须红——锁非自证式。"""
    text = MAIN.read_text(encoding='utf-8')
    boundary = BOUNDARY.read_text(encoding='utf-8')
    serve_start = text.index('fn supervise(')
    serve_end = text.index('\nfn ', serve_start + 10)
    steady = text[serve_start:serve_end]
    legs = [
        ('serve-frame-leak', text.replace(steady, steady.replace(
            'let mut hs =', 'desktop_serve_frame(DESKTOP_OV, h_desktop); let mut hs ='), 1), boundary),
        ('overlay-state-leak', text.replace(steady, steady.replace(
            'let mut hs =', 'let ov = DESKTOP_OV; let mut hs ='), 1), boundary),
        ('wait-endpoint-added', text.replace(steady, steady.replace(
            'let mut hs =', 'let h_desktop = svc_b; let mut hs ='), 1), boundary),
        ('boundary-claims-removed', text, boundary.replace(
            boundary[boundary.index('steady_state'):boundary.index('steady_state') + 40], '', 1)),
    ]
    for name, mutated, mutated_boundary in legs:
        try:
            check(mutated, mutated_boundary)
        except (AssertionError, ValueError):
            continue
        raise SystemExit(f'self-test: mutation {name} was not rejected')
    check()  # 基线必须绿
    print(f'steady-boundary self-test: {len(legs)} mutations rejected, baseline green')


if __name__ == '__main__':
    if '--self-test' in sys.argv:
        self_test()
    else:
        print(json.dumps(check(), sort_keys=True))

