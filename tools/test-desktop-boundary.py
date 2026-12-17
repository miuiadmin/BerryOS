#!/usr/bin/env python3
"""轮 07：离线核对清单投影、客机协议回执与文档；不构建或启动镜像。"""
import json
from pathlib import Path
import re
import runpy
import unittest

import rootfs_variant as variants

TOOLS = Path(__file__).resolve().parent
DOCS = TOOLS.parent / 'docs'
SMOKE = TOOLS / 'smoke-desktop-plug.py'
VERIFY = runpy.run_path(str(SMOKE))['verify']
BASE = b'desktop: status installed=0 mask=0x00 refs=0 assets=0\n'
MODEL = b'desktop: status installed=1 mask=0x00 refs=0 assets=3\n'
ROUND = BASE + b'desktop: install ok\n' + MODEL
DONE = b'desktop: uninstall ok\n'
BUSY = b'desktop: uninstall refused st=6\n'
SAMPLE = b'bootparams gui=off\n' + ROUND + DONE + ROUND + BUSY + DONE


def reject_claims(text):
    # 检查当前证据说明的肯定性表述，而非禁止规范描述未来目标。
    claim = re.search(r'真实安装|四链启动|(?:已实现|已完成|已验证|证明了)(?:真实)?(?:运行期|运行时|在线)(?:装卸|回收)|'
                      r'assets=3\s*(?:证明|表示|即为|means)\s*(?:真实|rootfs|四链)|'
                      r'(?:real installation|runtime (?:installation|rollback) (?:verified|passed))',
                      text, re.IGNORECASE)
    if claim:
        raise ValueError(f'unsupported runtime claim: {claim[0]}')


class DesktopBoundary(unittest.TestCase):
    def test_protocol_receipt(self):
        receipt = VERIFY(SAMPLE, Path('synthetic.log'))
        self.assertEqual(receipt['schema'], 'berry.desktop-plug.v1')
        self.assertIs(receipt['headless'], True)
        self.assertIs(receipt['runtime_chain'], False)
        self.assertEqual(receipt['assets_semantics'], 'protocol-model-only')
        self.assertEqual(receipt['rollback'], 'deferred')
        self.assertEqual((receipt['rounds'], receipt['uninstall_refused_st6']), (2, 1))
        reject_claims(json.dumps(receipt, ensure_ascii=False))

    def test_headless_evidence_is_required(self):
        source = SMOKE.read_text(encoding='utf-8')
        self.assertIn(r'schema = 1\ngui = false\n', source)
        self.assertIn('etc/boot-params.toml=', source)
        for bad in (SAMPLE.replace(b'gui=off', b'gui=on'), SAMPLE.replace(BUSY, b''),
                    SAMPLE.replace(b'mask=0x00', b'mask=0x0f'), SAMPLE.replace(BASE, b'', 1),
                    SAMPLE.replace(b'assets=3', b'assets=6'), SAMPLE + DONE):
            with self.subTest(data=bad), self.assertRaises(ValueError):
                VERIFY(bad, Path('synthetic.log'))
        for marker in (b'FBW ok', b'FBSERVE ok', b'LAUNCH ok', b'APPUI ok'):
            with self.subTest(marker=marker), self.assertRaises(ValueError):
                VERIFY(SAMPLE + marker + b'\n', Path('synthetic.log'))

    def test_projection_not_runtime(self):
        def names(variant):
            entries, links, _ = variants.plan(variant, TOOLS / 'rootfs-manifest.toml')
            return set(entries) | set(links)

        bare = names('server-headless')
        desktop = names('server-with-desktop')
        watch = names('watch')
        layer = set(variants.DESKTOP_ENV_LAYER)
        self.assertFalse(bare & layer)
        self.assertEqual(desktop, bare | layer)
        self.assertNotIn('bin/berry-launcher', watch)
        self.assertTrue({'bin/guifbd', 'bin/gui-inputd', 'bin/gui-wmd'} <= watch & layer)

    def test_documented_limits(self):
        spec = (DOCS / '多形态产品与板级组合规范-v1.0.md').read_text(encoding='utf-8')
        plan = (DOCS / 'BerryOS全栈整顿总纲-v1.0.md').read_text(encoding='utf-8')
        row, = [line for line in plan.splitlines() if line.startswith('| 07 ')]
        projection, = [line for line in spec.splitlines() if 'install_desktop_env' in line]
        self.assertIn('仅操作清单，不代表运行时回收', projection)
        self.assertIn('仅表示装配清单，不表示服务器/手表已启动', variants.__doc__)
        for phrase in ('协议模型', 'assets=3', '四链运行期装卸', '失败回退待实现'):
            self.assertIn(phrase, row)
        for path in (SMOKE, TOOLS / 'rootfs_variant.py', TOOLS / 'README.md'):
            reject_claims(path.read_text(encoding='utf-8'))
        reject_claims(plan)
        reject_claims(spec)

    def test_unsupported_claims_fail(self):
        for claim in ('assets=3 表示 rootfs 已变更', '真实安装完成', '四链启动成功',
                      '已验证运行时回收', 'runtime rollback verified'):
            with self.subTest(claim=claim), self.assertRaises(ValueError):
                reject_claims(claim)


if __name__ == '__main__':
    unittest.main()
