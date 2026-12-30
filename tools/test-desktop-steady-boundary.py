#!/usr/bin/env python3
"""Prove the steady-state desktop endpoint exists only under its sentinel gate.

轮 07 稳态真接线后的守门面（v2——#231 阻断证据已随本片翻转）：
`etc/desktop-steady` 哨兵门内，稳态 supervise() 的 wait_many 集**确实有**
desktop 服务端句柄（READABLE），由 desktop_steady_serve 每圈消费——这是
稳态真接线的结构证据。同时钉死两道边界：① 每圈消费/装配入口必须被
DESKTOP_STEADY_SVC（哨兵门内才非 0）短路——常态（无哨兵）零端点零行为；
② 服务端句柄只在装配点入位（swap 一次性），稳态无二次写入。
"""
from pathlib import Path
import json
import runpy
import sys

ROOT = Path(__file__).resolve().parents[1]
MAIN = ROOT / 'user/bins/svcmgr/src/main.rs'
BOUNDARY = ROOT / 'tools/test-desktop-boundary.py'
BERRYCTL = ROOT / 'user/bins/berryctl/src/main.rs'
STEADY_SMOKE = ROOT / 'tools/smoke-desktop-steady.py'
STEADY_VERIFY = runpy.run_path(str(STEADY_SMOKE))['verify']

UP = b'desktop: status installed=1 mask=0x0f refs=0 assets=3'
DOWN = b'desktop: status installed=1 mask=0x00 refs=0 assets=3'
TERM = b"TERM: killed 'user_child'"


def steady_sample():
    return (b'LAUNCH v=1\neco: steady: armed\n'
            + b'eco: steady: status mask=0x0f\n' + UP + b'\n'
            + b'desktop: stop ok\n' + (TERM + b'\n') * 4 + DOWN + b'\n'
            + b'eco: steady: status mask=0x00\n'
            + b'eco: rt accepted\ndesktop: start accepted\n'
            + b'eco: steady: status mask=0x0f\n' + UP + b'\n'
            + b'berryctl: desktop-steady done\neco: steady: done\n')


def check(main_text=None, boundary_text=None):
    text = MAIN.read_text(encoding='utf-8') if main_text is None else main_text
    boundary = (BOUNDARY.read_text(encoding='utf-8') if boundary_text is None
                else boundary_text)
    # 装配面：哨兵门 + 一次性入位（swap 旧值非零 = 契约面破 trap）。
    arm_start = text.index('fn desktop_steady_arm(')
    arm_end = text.index('\nfn ', arm_start + 10)
    arm = text[arm_start:arm_end]
    assert 'etc/desktop-steady' in arm, 'steady arm lost its sentinel gate'
    assert arm.index('is_none()') < arm.index('channel_pair()'), 'gate must precede channel build'
    assert 'DESKTOP_STEADY_SVC.swap(' in arm, 'server handle must enter static once'
    # 稳态 loop：wait 集排服务端句柄（哨兵门内非 0 才排）+ 每圈消费。
    serve_start = text.index('fn supervise(')
    serve_end = text.index('\nfn ', serve_start + 10)
    steady = text[serve_start:serve_end]
    assert 'DESKTOP_STEADY_SVC.load(' in steady, 'steady wait slot missing'
    assert 'desktop_steady_serve(console)' in steady, 'steady per-loop serve missing'
    # 消费面：句柄 0 短路（常态零开销零漂移）+ 一帧消化复用 serve_frame。
    consume_start = text.index('fn desktop_steady_serve(')
    consume_end = text.index('\nfn ', consume_start + 10)
    consume = text[consume_start:consume_end]
    assert 'if q != 0' in consume, 'steady serve must short-circuit without sentinel'
    # Runtime self-heal is a separate production transition: only its injection
    # is sentinel-gated, while the READY_DIAG verdict remains sticky and shared.
    assert 'desktop_selfheal_degraded(console)' in text, 'self-heal verdict hook missing'
    assert 'compare_exchange(3, 4' in text, 'self-heal verdict must announce once'
    assert 'selfheal_unready' in text, 'self-heal must reuse READY_DIAG rendering'
    # 丢帧修复（#233 双 recv 丢首帧——本片修正）：探测 recv 弹帧即消费，
    # 必须直喂分派面 desktop_serve_req（再走 serve_frame 收帧循环 = 丢帧回归）。
    assert 'desktop_serve_req(svcctl::parse_req(' in consume, 'frame must feed req dispatcher directly'
    assert 'desktop_serve_frame(q, console)' not in consume, 'double-recv frame-loss regression'
    # boot 自检窗：装配在 post_boot_checks 内调用（desktop-rt 原窗保留）。
    post_start = text.index('fn post_boot_checks(')
    post_end = text.index('\nfn ', post_start + 10)
    post = text[post_start:post_end]
    assert 'desktop_steady_arm(console)' in post, 'arm call drifted out of post_boot_checks'
    # 客户端面：真实 berryctl desktop-steady 驱动形态在位（无固定睡眠，
    # 五帧 status→stop→status→start→status）。
    client = BERRYCTL.read_text(encoding='utf-8')
    client_start = client.index('fn desktop_steady_cmd()')
    client_end = client.index('\nfn ', client_start + 10)
    client_body = client[client_start:client_end]
    assert '["status", "stop", "status", "start", "status"]' in client_body
    assert 'desktop_cmd(action)' in client_body or 'desktop_cmd(action, false)' in client_body
    assert 'berry_thread_sleep' not in client_body
    assert 'eco: steady: handshake' in client_body
    # 对拍面在位：boundary 的 reject_claims 体内必须含 steady_state 拒收模式
    # （相位窗纪律：steady_state=true 宣称仍拒，除非配哨兵限定词）。
    reject_start = boundary.index('def reject_claims')
    reject = boundary[reject_start:reject_start + 3000]
    assert 'steady_state' in reject.replace(' ', ''), 'boundary rejects steady claims'
    assert 'steady-state' in reject, 'boundary steady vocabulary drifted'
    # 轮 08 续片：svcctl-reload 稳态端点同款四断言（哨兵门/一次性入位/
    # wait 位/每圈消费+短路）。
    rarm_start = text.index('fn svcctl_reload_arm(')
    rarm_end = text.index('\nfn ', rarm_start + 10)
    rarm = text[rarm_start:rarm_end]
    assert 'etc/svcctl-reload' in rarm, 'reload arm lost its sentinel gate'
    assert rarm.index('is_none()') < rarm.index('channel_pair()'), 'reload gate must precede channel build'
    assert 'SVCCTL_RELOAD_SVC.swap(' in rarm, 'reload server handle must enter static once'
    rsteady = text[serve_start:serve_end]
    assert 'SVCCTL_RELOAD_SVC.load(' in rsteady, 'reload wait slot missing'
    assert 'svcctl_reload_serve(console)' in rsteady, 'reload per-loop serve missing'
    rconsume_start = text.index('fn svcctl_reload_serve(')
    rconsume_end = text.index('\nfn ', rconsume_start + 10)
    rconsume = text[rconsume_start:rconsume_end]
    assert 'if q != 0' in rconsume, 'reload serve must short-circuit without sentinel'
    assert 'svcctl_reload_serve_req(svcctl::parse_req(' in rconsume, 'reload frame must feed req dispatcher directly'
    rpost = text[post_start:post_end]
    assert 'svcctl_reload_arm(console)' in rpost, 'reload arm call drifted out of post_boot_checks'
    return {'schema': 'berry.desktop-steady-boundary.v4', 'steady_state': True,
            'serve_surface': 'sentinel_gated_steady_loop',
            'wait_many_desktop_endpoint': 'sentinel_gated',
            'svcctl_reload_endpoint': 'sentinel_gated',
            'normal_boot_drift': 'zero', 'runtime_chain': 'steady-wired'}


def self_test():
    """变异矩阵：任何一处哨兵门/接线被打破都必须红——锁非自证式。"""
    text = MAIN.read_text(encoding='utf-8')
    boundary = BOUNDARY.read_text(encoding='utf-8')
    arm_start = text.index('fn desktop_steady_arm(')
    arm_end = text.index('\nfn ', arm_start + 10)
    arm = text[arm_start:arm_end]
    serve_start = text.index('fn supervise(')
    serve_end = text.index('\nfn ', serve_start + 10)
    steady = text[serve_start:serve_end]
    post_start = text.index('fn post_boot_checks(')
    post_end = text.index('\nfn ', post_start + 10)
    consume_start = text.index('fn desktop_steady_serve(')
    consume_end = text.index('\nfn ', consume_start + 10)
    legs = [
        ('sentinel-gate-removed', text.replace(
            arm, arm.replace('b"etc/desktop-steady")', 'b"etc/always-on")'), 1), boundary),
        ('wait-slot-removed', text.replace(
            steady, steady.replace(
                'let dsteady = DESKTOP_STEADY_SVC.load(Ordering::Relaxed) as Handle;\n        if dsteady != 0 {\n            hs[n] = dsteady;\n            sigs[n] = SIGNAL_READABLE;\n            n += 1;\n        }\n', ''), 1), boundary),
        ('per-loop-serve-removed', text.replace(
            steady, steady.replace('desktop_steady_serve(console);', ''), 1), boundary),
        ('short-circuit-removed', text.replace(
            text[consume_start:consume_end], text[consume_start:consume_end].replace(
                'if q != 0', 'if true'), 1), boundary),
        ('arm-call-removed', text.replace(
            text[post_start:post_end], text[post_start:post_end].replace(
                'desktop_steady_arm(console);', ''), 1), boundary),
        ('reload-sentinel-gate-removed', text.replace(
            'b"etc/svcctl-reload")', 'b"etc/always-on")', 1), boundary),
        ('reload-wait-slot-removed', text.replace(
            'let rload = SVCCTL_RELOAD_SVC.load(Ordering::Relaxed) as Handle;\n        if rload != 0 {\n            hs[n] = rload;\n            sigs[n] = SIGNAL_READABLE;\n            n += 1;\n        }\n', '', 1), boundary),
        ('reload-per-loop-serve-removed', text.replace(
            'svcctl_reload_serve(console);', '', 1), boundary),
        ('reload-short-circuit-removed', text.replace(
            'fn svcctl_reload_serve(console: Handle) {\n    let q = SVCCTL_RELOAD_SVC.load(Ordering::Relaxed) as Handle;\n    if q != 0 {',
            'fn svcctl_reload_serve(console: Handle) {\n    let q = SVCCTL_RELOAD_SVC.load(Ordering::Relaxed) as Handle;\n    if true {', 1), boundary),
        ('frame-loss-regression', text.replace(
            'svcctl_reload_serve_req(svcctl::parse_req(&msg[..nb]), q, console);',
            'desktop_serve_frame(q, console);', 1), boundary),
        ('boundary-claims-removed', text, boundary.replace(
            boundary[boundary.index('steady_state'):boundary.index('steady_state') + 40], '', 1)),
    ]
    for name, mutated, mutated_boundary in legs:
        try:
            check(mutated, mutated_boundary)
        except (AssertionError, ValueError):
            continue
        raise SystemExit(f'self-test: mutation {name} was not rejected')
    # Real-client phase and wrong-order mutations must fail the smoke verifier.
    good = steady_sample()
    mutations = {
        'phase-before-launch': good.replace(b'LAUNCH v=1\n', b'', 1),
        'down-after-start': good.replace(DOWN + b'\n', UP + b'\n', 1),
        'down-marker-missing': good.replace(
            b'eco: steady: status mask=0x00\n',
            b'eco: steady: status mask=0x0f\n', 1),
        'armed-before-launch': good.replace(
            b'LAUNCH v=1\neco: steady: armed\n', b'eco: steady: armed\nLAUNCH v=1\n', 1),
    }
    for name, data in mutations.items():
        try:
            STEADY_VERIFY(data, Path('synthetic-steady.log'))
        except (AssertionError, ValueError):
            continue
        raise SystemExit(f'self-test: phase/order mutation {name} was not rejected')
    check()  # 基线必须绿
    print(f'steady-boundary self-test: {len(legs) + len(mutations)} mutations rejected, baseline green')


if __name__ == '__main__':
    if '--self-test' in sys.argv:
        self_test()
    else:
        print(json.dumps(check(), sort_keys=True))
