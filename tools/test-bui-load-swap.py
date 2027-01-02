#!/usr/bin/env python3
"""轮 08 BUI 装载换代首片的静态契约（host 零构建）。

钉三面：
1. 客机消费面在席：launcher layout_io 含 BUI.HOT 键与 svcctl 纯函数单源
   消费（parse_bui_clock_override）；main 在合法帧时打恰一行
   `launcher: BUISWAP gen=1 ok`。
2. 常态零漂移：BUI.HOT 缺席 = load_bui_clock 返 None = 无标记行、时钟
   走原路径（rt/locale/占位三路不变）。
3. 诚实边界：本脚本钉的是**旧 BUI.HOT 装载换代**（boot 期一次），不是 APP_RELOAD guest 运行期热更；APP_RELOAD 的版本化 svcctl wire、typed tree 与 ACK 证据由 `tools/smoke-bui-reload.py` 覆盖。RustStaticElf 换码本体仍走受控重启。
"""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LAYOUT = ROOT / 'user/bins/berry-launcher/src/layout_io.rs'
MAIN = ROOT / 'user/bins/berry-launcher/src/main.rs'
SVCCTL = ROOT / 'user/berry-svcctl/src/lib.rs'


def check(layout=None, main=None, svcctl=None):
    layout = (LAYOUT.read_text(encoding='utf-8') if layout is None else layout)
    main = (MAIN.read_text(encoding='utf-8') if main is None else main)
    svcctl = (SVCCTL.read_text(encoding='utf-8') if svcctl is None else svcctl)
    # 客机键 + 单源消费 + 标记恰一处。
    assert 'path: b"BUI.HOT\\0"' in layout, 'BUI.HOT exact key missing'
    assert 'use berry_svcctl::parse_bui_clock_override;' in layout, 'svcctl import missing'
    assert 'parse_bui_clock_override(blob' in layout, 'svcctl call-site consumption missing'
    assert 'fn parse_bui_clock(' in layout and 'local_parse' not in layout, 'local reimplementation drift'
    assert 'berry-svcctl' in (ROOT / 'user/bins/berry-launcher/Cargo.toml').read_text(), 'dependency missing'
    assert main.count('launcher: BUISWAP gen=1 ok') == 1, 'BUISWAP marker must be exactly one'
    # 装载期路径：标记在 desktop::build 之前的 main 串行段（非 frameloop）。
    build_at = main.index('desktop::build(')
    marker_at = main.index('launcher: BUISWAP gen=1 ok')
    assert marker_at < build_at, 'BUISWAP must be a load-time marker, not runtime loop'
    # svcctl 纯面在位（与 host 测试同源）。
    assert 'fn hidden_parser' not in svcctl
    assert svcctl.count('pub fn parse_bui_clock_override(') == 1, 'svcctl pure parser missing'
    assert 'BUI_MAGIC' in svcctl, 'parser must pin the frozen BUI1 magic'
    return {'schema': 'berry.bui-load-swap.v1', 'route': 'load-time', 'runtime_swap': False,
            'consumer': 'berry-launcher', 'single_source': 'berry-svcctl'}


def self_test():
    """变异矩阵：打破任一面必须红。"""
    layout = LAYOUT.read_text(encoding='utf-8')
    main = MAIN.read_text(encoding='utf-8')
    svcctl = SVCCTL.read_text(encoding='utf-8')
    # The moved-to-loop leg must inject at a real post-build runtime anchor in
    # main.rs. `fn on_presented(` lives in frameloop.rs, not main.rs, so the old
    # replace was a no-op and the leg silently degraded to a plain marker removal
    # (leaving the load-time order gate with zero mutation coverage).
    assert 'frameloop::run(' in main, 'runtime anchor frameloop::run( absent from main.rs'
    legs = [
        ('key-removed', layout.replace(b'BUI.HOT'.decode(), 'XXX.HOT', 1), main, svcctl),
        ('single-source-bypassed', layout.replace('use berry_svcctl::parse_bui_clock_override;\n', '').replace('berry_svcctl::parse_bui_clock_override(', 'parse_bui_local(', 1), main, svcctl),
        ('marker-removed', layout, main.replace('launcher: BUISWAP gen=1 ok', 'launcher: swapped', 1), svcctl),
        ('marker-duplicated', layout, main + '\n        println!("launcher: BUISWAP gen=1 ok");\n', svcctl),
        ('marker-moved-to-loop', layout,
         main.replace('launcher: BUISWAP gen=1 ok', 'XXX', 1).replace(
             'frameloop::run(', 'println!("launcher: BUISWAP gen=1 ok");\n    frameloop::run(', 1), svcctl),
        ('svcctl-parser-removed', layout, main, svcctl.replace('pub fn parse_bui_clock_override', 'fn hidden_parser', 1)),
    ]
    for name, mut_layout, mut_main, mut_svcctl in legs:
        try:
            check(mut_layout, mut_main, mut_svcctl)
        except AssertionError:
            continue
        raise SystemExit(f'self-test: mutation {name} was not rejected')
    check()
    print(f'bui-load-swap self-test: {len(legs)} mutations rejected, baseline green')


if __name__ == '__main__':
    import sys
    if '--self-test' in sys.argv:
        self_test()
    else:
        import json
        print(json.dumps(check(), sort_keys=True))
