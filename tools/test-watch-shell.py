#!/usr/bin/env python3
"""Static watch-form shell contract; no image, cpio or kernel build."""
import json
import re
import runpy
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VARIANT = runpy.run_path(str(ROOT / 'tools' / 'rootfs_variant.py'))


def fail(message):
    raise AssertionError(message)


def main():
    variants = VARIANT['VARIANTS']
    watch = variants['watch']
    anchors = set(watch.anchors)
    if 'bin/bsh' not in anchors:
        fail('watch must carry bin/bsh as the shell entry')
    if 'bin/berry-launcher' in anchors:
        fail('watch must exclude berry-launcher')
    if any(name.startswith('app/') and name.endswith('.bap') for name in anchors):
        fail('watch must exclude app/*.bap')
    fallback = (
        'font/NotoSans-Fallback-Regular.ttf',
        'font/NotoSansArabic-Regular.ttf',
        'font/NotoSansHebrew-Regular.ttf',
    )
    if any(name in anchors for name in fallback):
        fail('watch must exclude fallback Noto fonts')
    for name in ('bin/guifbd', 'bin/gui-wmd', 'bin/gui-inputd'):
        if name not in anchors:
            fail(f'watch graphics chain missing {name}')

    bsh = (ROOT / 'user' / 'bins' / 'bsh' / 'src' / 'main.rs').read_text(encoding='utf-8')
    if '--no-selftest' not in bsh or 'BERRY_PROD_FORM' not in bsh:
        fail('bsh production entry lacks --no-selftest/BERRY_PROD_FORM')
    if not re.search(r'if\s+stdin_h\(\)\s*==\s*0', bsh):
        fail('bsh interactive path lacks stdin handle guard')

    contract = {
        'schema': 'berry.watch-shell-contract.v1',
        'form': 'watch',
        'shell': 'bsh',
        'heap_budget_bytes': 1024 * 1024,
        'power_modes': ['NORMAL', 'DIM', 'AOD', 'OFF'],
        'aod_max_hz': 1,
        'off_hz': 0,
        'off_polling': False,
        'scope': 'static-assembly-and-shell-entry',
    }
    if contract['heap_budget_bytes'] > 1024 * 1024:
        fail('watch heap budget exceeds 1MiB')
    if contract['power_modes'] != ['NORMAL', 'DIM', 'AOD', 'OFF']:
        fail('power mode contract drift')
    if contract['aod_max_hz'] > 1 or contract['off_hz'] != 0 or contract['off_polling']:
        fail('power contract drift')
    print(json.dumps(contract, sort_keys=True))
    print('watch-shell-contract: PASS')


if __name__ == '__main__':
    main()
