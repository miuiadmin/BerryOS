#!/usr/bin/env python3
"""Check the watch and standard bsh feature sets, build paths and final manifest.

Static heap and static dynamic-heap clamp only: hardware power is not measured.
"""
import math
import shlex
import tomllib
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


TARGET = 'aarch64-unknown-linux-musl'
STANDARD = f'cargo-target/{TARGET}/release/bsh'
WATCH = f'cargo-target/watch/{TARGET}/release/bsh'


def observe_heap(cargo, libc, alloc, recipe, manifest):
    features = cargo['features']
    dep = cargo['target']['cfg(target_env = "musl")']['dependencies']['berry-libc']
    if (features['default'] != ['berry-libc/heap-4m']
            or features['watch-small'] != ['berry-libc/dynamic-heap-off']
            or dep != {'path': '../../berry-libc'} or libc['features']['heap-4m'] != []
            or libc['features'].get('dynamic-heap-off') != []
            or libc['features'].get('default', []) != []):
        fail('unexpected bsh or berry-libc heap features')
    source = re.sub(r'//[^\n]*|\s+', '', alloc)
    sizes = re.findall(r'pubconstHEAP_SIZE:usize=ifcfg!\(feature="heap-4m"\)'
                       r'\{([0-9*]+)\}else\{([0-9*]+)\};', source)
    if len(sizes) != 1 or '_data:[u8;HEAP_SIZE]' not in source:
        fail('unknown berry-libc static heap layout')
    standard, watch = (math.prod(map(int, expr.split('*'))) for expr in sizes[0])
    if (standard, watch) != (4194304, WATCH_HEAP_SPEC_BYTES):
        fail(f'heap size mismatch: standard={standard}, watch={watch}')
    caps = re.findall(
        r'constDYNAMIC_HEAP_MAX:usize=ifcfg!\(feature="dynamic-heap-off"\)\{0\}'
        r'else\{([0-9*]+)\};', source)
    if len(caps) != 1 or math.prod(map(int, caps[0].split('*'))) != 32 * 1024 * 1024:
        fail('dynamic heap cap must be 0 with dynamic-heap-off and 32 MiB otherwise')

    # 逐条核对实际命令，不能让注释、其他配方或后加的 --features 蒙混过关。
    def body(name):
        match = re.findall(r'^' + name + r':[^\n]*\n(?:[ \t]+.*\n)+', recipe, re.M)
        if len(match) != 1:
            fail(f'missing or ambiguous recipe {name}')
        return match[0].replace('\\\n', ' ')

    for name, directory, flags in [('build-user', 'cargo-target', []),
                                   ('build-watch-bsh', 'cargo-target/watch',
                                    ['--no-default-features', '--features', 'watch-small'])]:
        lines = body(name).splitlines()
        commands = [shlex.split(line, comments=True) for line in lines if 'bins/bsh/Cargo.toml' in line]
        if len(commands) != 1 or 'cd user' not in [line.strip() for line in lines]:
            fail(f'{name}: expected one bsh build under user/')
        args = commands[0]
        expected = ['cargo', 'build'] + (['--locked'] if flags else []) + [
            '--release', '--manifest-path', 'bins/bsh/Cargo.toml', *flags, '--target', TARGET]
        if (len(args) < 2 or args[0] != 'CARGO_TARGET_DIR=' + directory
                or not args[1].startswith('RUSTFLAGS=') or args[2:] != expected):
            fail(f'{name}: unexpected bsh build arguments')
    pack = body('build-user-watch')
    if (pack.splitlines()[0].split() != ['build-user-watch:', 'build-user', 'build-watch-bsh']
            or 'python3 tools/rootfs_variant.py watch --out out/rootfs-watch-manifest.toml' not in pack
            or '--manifest ../out/rootfs-watch-manifest.toml' not in pack):
        fail('watch package is not bound to the watch recipe')
    if manifest['entries']['bin/bsh'] != WATCH:
        fail('watch manifest must point to watch-small bsh')
    return standard, watch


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


def check(anchors, bsh_text, sources, power_cfg):
    """契约核心：输入为（可变异的）真实观察，违规即 AssertionError。

    anchors: watch 变体锚点集合（真实来自 rootfs_variant.VARIANTS）
    bsh_text: bsh main.rs 全文（校验生产入口与 stdin 守卫）
    sources: 构建配置、分配器源码与最终派生清单
    power_cfg: {power_modes, aod_hz, off_hz, off_polling}（真实观察或变异）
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

    bsh_text = re.sub(r'//[^\n]*', '', bsh_text)
    if '--no-selftest' not in bsh_text or 'BERRY_PROD_FORM' not in bsh_text:
        fail('bsh production entry lacks --no-selftest/BERRY_PROD_FORM')
    if 'WATCHENTER' not in bsh_text or 'WATCHEXIT' not in bsh_text:
        fail('watch production heap markers missing from bsh')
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

    ordinary, heap_observed = observe_heap(**sources)
    return {
        'schema': 'berry.watch-shell-contract.v2',
        'form': 'watch',
        'shell': 'bsh',
        'shell_entry': ['--no-selftest', 'BERRY_PROD_FORM', 'stdin-guard'],
        'graphics_chain': list(GRAPHICS_CHAIN),
        'heap_budget_observed_bytes': heap_observed,
        'heap_budget_spec_bytes': WATCH_HEAP_SPEC_BYTES,
        'heap_budget_gap': heap_observed > WATCH_HEAP_SPEC_BYTES,
        'ordinary_heap_bytes': ordinary,
        'runtime_cap': 'dynamic-heap-off',
        'dynamic_heap_cap_bytes': 0,
        'heap_budget_gap_note': 'within static budget; dynamic growth statically clamped to 0; runtime peak unmeasured',
        'power_modes': power_cfg['power_modes'],
        'aod_max_hz': power_cfg['aod_hz'],
        'off_hz': power_cfg['off_hz'],
        'off_polling': power_cfg['off_polling'],
        'scope': 'static-assembly-and-shell-entry-with-real-source-binding',
    }


def real_inputs():
    entries, links, _ = VARIANT['plan']('watch', VARIANT['DEFAULT_BASE'])
    manifest = tomllib.loads(VARIANT['render']('watch', entries, links).decode())
    anchors = set(entries) | set(links)
    if VARIANT['load_manifest_full'](str(VARIANT['DEFAULT_BASE']))[0]['bin/bsh'] != STANDARD:
        fail('standard bsh path drift')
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
    sources = dict(cargo=tomllib.loads(libc), manifest=manifest,
                   libc=tomllib.loads((ROOT / 'user/berry-libc/Cargo.toml').read_text()),
                   alloc=(ROOT / 'user/berry-libc/src/alloc.rs').read_text(),
                   recipe=(ROOT / 'justfile').read_text())
    return anchors, bsh, sources, power_cfg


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
    for text, label in ((bsh.replace('WATCHENTER', 'REMOVED1'), 'watch enter marker removed'),
                        (bsh.replace('WATCHEXIT', 'REMOVED2'), 'watch exit marker removed'),
                        (bsh.replace('--no-selftest', ''), 'no-selftest flag removed'),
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

    check(*real_inputs())
    for label in ('heap-4m', 'default-on', 'wrong-artifact', 'missing-feature', 'missing-config',
                  'wrong-size', 'wrong-target', 'ordinary-small', 'grow-on', 'grow-cap-removed',
                  'libc-missing-dynamic-off', 'watch-empty'):
        anchors, bsh, sources, power = real_inputs()
        features = sources['cargo']['features']
        if label == 'heap-4m':
            features['watch-small'].append('berry-libc/heap-4m')
        elif label == 'default-on':
            sources['recipe'] = sources['recipe'].replace('--no-default-features', '')
        elif label == 'wrong-artifact':
            sources['manifest']['entries']['bin/bsh'] = STANDARD
        elif label == 'missing-feature':
            del features['watch-small']
        elif label == 'missing-config':
            del sources['cargo']['target']
        elif label == 'wrong-size':
            sources['alloc'] = sources['alloc'].replace('1024 * 1024', '2048 * 1024')
        elif label == 'wrong-target':
            sources['recipe'] = sources['recipe'].replace('cargo-target/watch', 'cargo-target')
        elif label == 'grow-on':
            sources['alloc'] = sources['alloc'].replace(
                'if cfg!(feature = "dynamic-heap-off") {', 'if false {')
        elif label == 'grow-cap-removed':
            sources['alloc'] = re.sub(
                r'const DYNAMIC_HEAP_MAX: usize = if cfg!\(feature = "dynamic-heap-off"\) \{\n    0\n\} else \{\n    32 \* 1024 \* 1024\n\};',
                'const DYNAMIC_HEAP_MAX: usize = 32 * 1024 * 1024;',
                sources['alloc'])
        elif label == 'libc-missing-dynamic-off':
            del sources['libc']['features']['dynamic-heap-off']
        elif label == 'watch-empty':
            features['watch-small'] = []
        else:
            features['default'] = []
        try:
            check(anchors, bsh, sources, power)
        except (AssertionError, KeyError):
            continue
        fail(f'mutation not rejected: {label}')
    print('watch-shell-contract self-test: PASS（14 装配/入口/标记/电源变异 + 12 堆档变异）')


def main():
    anchors, bsh, libc, power = real_inputs()
    print(json.dumps(check(anchors, bsh, libc, power), sort_keys=True))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--strict', action='store_true', help='explicit strict check (also the default)')
    parser.add_argument('--self-test', action='store_true', help='run the mutation matrix')
    args = parser.parse_args()
    try:
        if args.self_test:
            self_test()
        else:
            main()
    except (AssertionError, KeyError, OSError, ValueError, TypeError) as error:
        sys.exit(f'watch-shell-contract: {error}')
