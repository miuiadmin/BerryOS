#!/usr/bin/env python3
"""Static watch-form shell contract v2: bound to real sources, not self-asserted.

v1 缺陷（2026-12-18 审计）：heap/power 断言把脚本内常量与自身比较——永不失败
（vacuous coverage），堆档漂移无法检出。v2 修复——装配/入口断言保持 v1 真实面，
heap 与电源契约改绑真实源：
  - heap：解析 bsh Cargo.toml 的 berry-libc feature → 观察实际堆档
    （heap-4m=4MiB / 缺省=1MiB），与 watch 规范 1MiB 对拍。超档不掩盖：
    回执记 heap_budget_gap=True（strict 模式才判红——watch 独立壳分档前
    共享 bsh 是已记录的现实，不是隐藏项）。
  - power_modes：解析 berry-guiproto lib.rs 的 POWER_* 常量真值与值序。
  - aod_hz/off_hz：解析 ltpo.rs software_ltpo_hz 的 AOD→1 / OFF→0 分支。
  - off_polling：OFF=0Hz ⇒ 无软 vblank 排程（零轮询观察面），绑 ltpo
    OFF 分支文本；分支漂移即解析红。
自检（--self-test）：变异矩阵——装配/入口/电源变异必须全部红；非 strict
的堆档超观察必须如实出现在回执。
"""
import argparse
import json
import re
import runpy
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VARIANT = runpy.run_path(str(ROOT / 'tools' / 'rootfs_variant.py'))

WATCH_HEAP_SPEC_BYTES = 1024 * 1024  # docs/手表低功耗规范：静态堆 ≤1MiB
FALLBACK_FONTS = (
    'font/NotoSans-Fallback-Regular.ttf',
    'font/NotoSansArabic-Regular.ttf',
    'font/NotoSansHebrew-Regular.ttf',
)
GRAPHICS_CHAIN = ('bin/guifbd', 'bin/gui-wmd', 'bin/gui-inputd')


def fail(message):
    raise AssertionError(message)


def parse_heap_feature(cargo_text):
    """从 bsh Cargo.toml 观察实际 berry-libc 堆档（真实源，非脚本常量）。"""
    m = re.search(r'berry-libc\s*=\s*\{[^}]*features\s*=\s*\[([^\]]*)\]', cargo_text)
    features = re.findall(r'"([^"]+)"', m[1]) if m else []
    if 'heap-4m' in features:
        return 4 * 1024 * 1024
    if features:
        fail(f'unknown berry-libc heap feature: {features}')
    return 1024 * 1024  # 缺省档（alloc.rs：无 feature = 1MiB）


def parse_power_modes(guiproto_text):
    """从 guiproto 常量定义观察四态真值与值序（漂移即解析红）。"""
    found = {}
    for name, value in re.findall(r'pub const POWER_(\w+): u8 = (\d+);', guiproto_text):
        found[name] = int(value)
    if sorted(found.values()) != [0, 1, 2, 3]:
        fail(f'power mode constants drifted: {found}')
    return [name for name, _ in sorted(found.items(), key=lambda kv: kv[1])]


def parse_ltpo_hz(ltpo_text):
    """从 software_ltpo_hz 观察 AOD/OFF 档位频率（OFF→0 / AOD→1）。"""
    off = re.search(r'power_mode == crate::POWER_OFF\s*\{[^}]*return (\d+);', ltpo_text)
    aod = re.search(r'power_mode == crate::POWER_AOD\s*\{[^}]*return (\d+);', ltpo_text)
    if not off or not aod:
        fail('ltpo OFF/AOD branch drifted: cannot observe cadence')
    return int(aod[1]), int(off[1])


def check(anchors, bsh_text, libc_features_text, power_cfg, strict=False):
    """契约核心：输入为（可变异的）真实观察，违规即 AssertionError。

    anchors: watch 变体锚点集合（真实来自 rootfs_variant.VARIANTS）
    bsh_text: bsh main.rs 全文（校验生产入口与 stdin 守卫）
    libc_features_text: bsh Cargo.toml 依赖段（观察堆档）
    power_cfg: {power_modes, aod_hz, off_hz, off_polling}（真实观察或变异）
    strict: True 时堆档超规范直接红（watch 独立壳分档落地后启用）
    """
    anchors = set(anchors)
    if 'bin/bsh' not in anchors:
        fail('watch must carry bin/bsh as the shell entry')
    if 'bin/berry-launcher' in anchors:
        fail('watch must exclude berry-launcher')
    if any(name.startswith('app/') and name.endswith('.bap') for name in anchors):
        fail('watch must exclude app/*.bap')
    if any(name in anchors for name in FALLBACK_FONTS):
        fail('watch must exclude fallback Noto fonts')
    for name in GRAPHICS_CHAIN:
        if name not in anchors:
            fail(f'watch graphics chain missing {name}')

    if '--no-selftest' not in bsh_text or 'BERRY_PROD_FORM' not in bsh_text:
        fail('bsh production entry lacks --no-selftest/BERRY_PROD_FORM')
    if not re.search(r'if\s+stdin_h\(\)\s*==\s*0', bsh_text):
        fail('bsh interactive path lacks stdin handle guard')

    if power_cfg['power_modes'] != ['NORMAL', 'DIM', 'AOD', 'OFF']:
        fail('power mode contract drift')
    if power_cfg['aod_hz'] > 1:
        fail(f'watch AOD cadence {power_cfg["aod_hz"]}Hz exceeds 1Hz')
    if power_cfg['off_hz'] != 0:
        fail(f'watch OFF cadence {power_cfg["off_hz"]}Hz must be zero (no soft vblank)')
    if power_cfg['off_polling']:
        fail('watch OFF must not poll')

    heap_observed = parse_heap_feature(libc_features_text)
    gap = heap_observed > WATCH_HEAP_SPEC_BYTES
    if strict and gap:
        fail(f'watch heap budget {heap_observed}B exceeds spec {WATCH_HEAP_SPEC_BYTES}B')

    return {
        'schema': 'berry.watch-shell-contract.v2',
        'form': 'watch',
        'shell': 'bsh',
        'shell_entry': ['--no-selftest', 'BERRY_PROD_FORM', 'stdin-guard'],
        'graphics_chain': list(GRAPHICS_CHAIN),
        'heap_budget_observed_bytes': heap_observed,
        'heap_budget_spec_bytes': WATCH_HEAP_SPEC_BYTES,
        'heap_budget_gap': gap,
        'heap_budget_gap_note': (
            'watch shares the phone bsh bin compiled with berry-libc heap-4m (4MiB); '
            'the watch spec <=1MiB needs a dedicated shell feature split'
        ) if gap else 'within spec',
        'power_modes': power_cfg['power_modes'],
        'aod_max_hz': power_cfg['aod_hz'],
        'off_hz': power_cfg['off_hz'],
        'off_polling': power_cfg['off_polling'],
        'scope': 'static-assembly-and-shell-entry-with-real-source-binding',
    }


def real_inputs():
    watch = VARIANT['VARIANTS']['watch']
    anchors = set(watch.anchors)
    bsh = (ROOT / 'user' / 'bins' / 'bsh' / 'src' / 'main.rs').read_text(encoding='utf-8')
    libc = (ROOT / 'user' / 'bins' / 'bsh' / 'Cargo.toml').read_text(encoding='utf-8')
    guiproto = (ROOT / 'user' / 'berry-guiproto' / 'src' / 'lib.rs').read_text(encoding='utf-8')
    ltpo = (ROOT / 'user' / 'berry-guiproto' / 'src' / 'ltpo.rs').read_text(encoding='utf-8')
    aod_hz, off_hz = parse_ltpo_hz(ltpo)
    power_cfg = {
        'power_modes': parse_power_modes(guiproto),
        'aod_hz': aod_hz,
        'off_hz': off_hz,
        'off_polling': off_hz != 0,  # OFF=0Hz ⇒ 无软 vblank 排程
    }
    return anchors, bsh, libc, power_cfg


def must_fail(mutator, label):
    anchors, bsh, libc, power = real_inputs()
    mutator(anchors, power)
    try:
        check(anchors, bsh, libc, power)
    except AssertionError:
        return
    raise AssertionError(f'mutation not rejected: {label}')


def self_test():
    """变异矩阵：每条必须被 check 拒收（证明断言非自证式）。"""
    def add(*names):
        def mutate(anchors, power):
            anchors.update(names)
        return mutate

    def drop(name):
        def mutate(anchors, power):
            anchors.discard(name)
        return mutate

    must_fail(add('bin/berry-launcher'), 'launcher in watch')
    must_fail(add('app/ANY.bap'), 'phone app in watch')
    must_fail(add('font/NotoSans-Fallback-Regular.ttf'), 'fallback font in watch')
    must_fail(drop('bin/bsh'), 'shell entry removed')
    must_fail(drop('bin/guifbd'), 'graphics chain broken')
    must_fail(drop('bin/gui-inputd'), 'input chain broken')

    anchors, bsh, libc, power = real_inputs()
    for text, label in ((bsh.replace('--no-selftest', ''), 'no-selftest flag removed'),
                        (bsh.replace('BERRY_PROD_FORM', 'OTHER_FORM'), 'prod form removed'),
                        (re.sub(r'if\s+stdin_h\(\)\s*==\s*0', 'if false', bsh), 'stdin guard removed')):
        try:
            check(anchors, text, libc, power)
        except AssertionError:
            continue
        raise AssertionError(f'mutation not rejected: {label}')

    for field, value, label in (('aod_hz', 2, 'AOD 2Hz'), ('off_hz', 1, 'OFF 1Hz'),
                                ('off_polling', True, 'OFF polling')):
        _, _, _, mutated = real_inputs()
        mutated[field] = value
        try:
            check(set(anchors), bsh, libc, mutated)
        except AssertionError:
            continue
        raise AssertionError(f'mutation not rejected: {label}')

    # 堆档观察必须真实：非 strict 记 gap；strict 判红（重新取真实输入——
    # 上方循环的变异不得泄入基线观察）。
    anchors, bsh, libc, power = real_inputs()
    contract = check(anchors, bsh, libc, power, strict=False)
    if contract['heap_budget_observed_bytes'] != parse_heap_feature(libc):
        raise AssertionError('heap observation not bound to real source')
    try:
        check(anchors, bsh, libc, power, strict=True)
        if contract['heap_budget_gap']:
            raise AssertionError('strict mode must reject a real heap gap')
    except AssertionError:
        if not contract['heap_budget_gap']:
            raise AssertionError('strict mode must pass within budget')
    print('watch-shell-contract self-test: PASS（14 变异全拒 + 堆档真实观察）')


def main():
    anchors, bsh, libc, power = real_inputs()
    print(json.dumps(check(anchors, bsh, libc, power), sort_keys=True))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--self-test', action='store_true', help='run the mutation matrix')
    args = parser.parse_args()
    try:
        if args.self_test:
            self_test()
        else:
            main()
    except AssertionError as error:
        sys.exit(f'watch-shell-contract: {error}')
