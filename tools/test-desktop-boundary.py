#!/usr/bin/env python3
"""轮 07：离线核对清单投影、客机协议回执、运行期自检相与文档；不构建或启动镜像。"""
import json
from pathlib import Path
import re
import runpy
import sys
import unittest

if str(Path(__file__).resolve().parent) not in sys.path:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
import rootfs_variant as variants

TOOLS = Path(__file__).resolve().parent
DOCS = TOOLS.parent / 'docs'
SMOKE = TOOLS / 'smoke-desktop-plug.py'
VERIFY = runpy.run_path(str(SMOKE))['verify']
BERRYCTL = TOOLS.parent / 'user/bins/berryctl/src/main.rs'
# 运行期自检相驱动件（父件）：只在 etc/desktop-rt 非生产自检窗内生效。
RT_SMOKE = TOOLS / 'smoke-desktop-rt.py'
RT_VERIFY = runpy.run_path(str(RT_SMOKE))['verify']
BASE = b'desktop: status installed=0 mask=0x00 refs=0 assets=0\n'
MODEL = b'desktop: status installed=1 mask=0x00 refs=0 assets=3\n'
ROUND = BASE + b'desktop: install ok\n' + MODEL
DONE = b'desktop: uninstall ok\n'
BUSY = b'desktop: uninstall refused st=6\n'
SAMPLE = b'bootparams gui=off\n' + ROUND + DONE + ROUND + BUSY + DONE + BASE

# 新自检窗：只 install 一次；停机时仍保留模型资产，不是卸载。
RT_STOPPED = MODEL
RT_GUI = b'desktop: status installed=1 mask=0x0f refs=0 assets=3\n'
RT_TERM = b"TERM: killed 'user_child'\n"


def rt_round():
    return (b'eco: rt stop\n' + RT_TERM * 4 + b'desktop: stop ok\n' + RT_STOPPED
            + b'eco: rt accepted\neco: guifbd respawn\neco: inputd respawn\n'
            + b'eco: wmd respawn\neco: rt launcher\ndesktop: start accepted\n'
            + b'FBW ok w=800\ngui-inputd: up slot=30\ngui-wmd: up\nWMSUB ok\nLAUNCH v=1\n'
            + RT_GUI + b'eco: rt caps zero\n')


def rt_sample():
    return (b'eco: rt begin\ndesktop: install ok\n' + RT_GUI + BUSY
            + rt_round() * 2 + b'eco: rt done\n')


# phase 限定词：运行期四链启停只在 etc/desktop-rt 非生产自检窗内有据；
# 带限定词的描述放行，无限定词的泛化声明仍拒。
PHASE_WINDOW = re.compile(r'desktop-rt|自检窗|非生产', re.IGNORECASE)


def reject_claims(text):
    # 检查当前证据说明的肯定性表述，而非禁止规范描述未来目标。
    pattern = (r'真实安装|四链(?:启动|启停|拉起)|'
               r'(?:已实现|已完成|已验证|证明了|已实测)(?:真实)?(?:运行期|运行时|在线)(?:装卸|回收|启停|拉起)|'
               r'assets=3\s*(?:证明|表示|即为|means)\s*(?:真实|rootfs|四链)|'
               r'(?:real installation|runtime (?:installation|rollback|chain) (?:verified|passed|measured)|'
               r'steady_state\s*=\s*true|steady-state desktop control|稳态常驻\s*desktop\s*serve)')
    for match in re.finditer(pattern, text, re.IGNORECASE):
        window = text[text.rfind('\n', 0, match.start()) + 1:match.start()] + text[match.start():].split('\n', 1)[0]
        if PHASE_WINDOW.search(window) and re.search(r'启停|拉起|启动|runtime chain', match[0]):
            continue  # 相限定声明：仅在自检窗内的诚实边界表述。
        # 稳态宣称豁免：steady_state=true 须同窗带 etc/desktop-steady 哨兵
        # 限定（v2 接线后的诚实表述 = 哨兵门内稳态；无限定的真值宣称仍拒）。
        if re.fullmatch(r'steady_state\s*=\s*true', match[0]) and re.search(
                r'desktop-steady|steady-boundary\.v2', window, re.IGNORECASE):
            continue
        raise ValueError(f'unsupported runtime claim: {match[0]}')


class DesktopBoundary(unittest.TestCase):
    def test_real_steady_client_is_ordered_and_bounded(self):
        source = BERRYCTL.read_text(encoding='utf-8')
        start = source.index('fn desktop_steady_cmd()')
        end = source.index('\nfn ', start + 10)
        client = source[start:end]
        self.assertIn('["status", "stop", "status", "start", "status"]', client)
        self.assertNotIn('berry_thread_sleep', client)
        self.assertTrue('desktop_cmd(action)' in client or 'desktop_cmd(action, false)' in client)
        self.assertIn('eco: steady: handshake', client)

    def test_protocol_receipt(self):
        receipt = VERIFY(SAMPLE, Path('synthetic.log'))
        self.assertEqual(receipt['schema'], 'berry.desktop-plug.v1')
        self.assertIs(receipt['headless'], True)
        self.assertIs(receipt['runtime_chain'], False)
        self.assertEqual(receipt['assets_semantics'], 'protocol-model-only')
        self.assertEqual(receipt['rollback'], 'deferred')
        self.assertEqual(receipt['chain'], 'status0>install>status1>uninstall>status0>install>status1>busy6>uninstall>status0')
        self.assertEqual(receipt['terminal_status'], 'installed=0 mask=0x00 refs=0 assets=0')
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
        for bad in (SAMPLE.replace(b'desktop: install ok\n', b'', 1),
                    SAMPLE.replace(ROUND + DONE + ROUND, ROUND + ROUND + DONE),
                    SAMPLE.replace(BUSY, DONE, 1),
                    SAMPLE.replace(b'desktop: status installed=0 mask=0x00 refs=0 assets=0\n',
                                  b'desktop: status installed=0 mask=0x0f refs=1 assets=3\n', 1),
                    SAMPLE + b'desktop: uninstall ok\n'):
            with self.subTest(data=bad), self.assertRaises(ValueError):
                VERIFY(bad, Path('synthetic.log'))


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
        # 运行期相（desktop-rt）记录须带 phase 限定词与实测边界。
        for phrase in ('etc/desktop-rt', '自检窗', '真实位图', 'TCG 实测'):
            self.assertIn(phrase, row)
        for path in (SMOKE, RT_SMOKE, TOOLS / 'rootfs_variant.py', TOOLS / 'README.md'):
            reject_claims(path.read_text(encoding='utf-8'))
        readme = (TOOLS / 'README.md').read_text(encoding='utf-8')
        self.assertIn('desktop-rt', readme)
        self.assertIn('TCG 实测', readme)
        reject_claims(plan)
        reject_claims(spec)

    def test_unsupported_claims_fail(self):
        for claim in ('assets=3 表示 rootfs 已变更', '真实安装完成', '四链启动成功',
                      '已验证运行时回收', 'runtime rollback verified'):
            with self.subTest(claim=claim), self.assertRaises(ValueError):
                reject_claims(claim)

    def test_phase_qualified_claims_pass(self):
        # 相限定声明放行：只在自检窗内的诚实表述不与证据面冲突。
        for text in ('四链启停仅在 etc/desktop-rt 非生产自检窗内成立',
                     '四链启停（desktop-rt 自检窗）已验证，生产通道未接',
                     '已验证运行期启停——非生产自检窗实测两轮',
                     'runtime chain verified only inside the desktop-rt sentinel window'):
            with self.subTest(text=text):
                reject_claims(text)

    def test_unqualified_rt_claims_fail(self):
        for claim in ('本片已实现四链启停', '四链拉起全链路完成',
                      '已实测运行期启停', 'runtime chain measured'):
            with self.subTest(claim=claim), self.assertRaises(ValueError):
                reject_claims(claim)

    def test_steady_state_claims_are_unsupported(self):
        for claim in ('steady_state=true', 'steady-state desktop control is live',
                      '稳态常驻 desktop serve 已完成'):
            with self.subTest(claim=claim), self.assertRaises(ValueError):
                reject_claims(claim)
        # v2 豁免面：steady_state=true 配 etc/desktop-steady 哨兵限定词放行
        #（真接线后的诚实表述）；无限定仍拒。
        reject_claims('steady_state=true under etc/desktop-steady sentinel gate')
        with self.assertRaises(ValueError):
            reject_claims('steady_state=true in production, no gate')

        receipt = RT_VERIFY(rt_sample(), Path('synthetic-rt.log'))
        self.assertEqual(receipt['schema'], 'berry.desktop-rt.v1')
        self.assertIs(receipt['runtime_chain'], True)
        self.assertEqual((receipt['rounds'], receipt['term_min']), (2, 8))
        # 运行期相回执的 phase 限定必须能通过证据声明执法。
        reject_claims(json.dumps(receipt, ensure_ascii=False))
        reject_claims(RT_SMOKE.read_text(encoding='utf-8'))

    def test_rt_phase_negative_matrix(self):
        good = rt_sample()
        mutations = {
            'rt begin missing': good.replace(b'eco: rt begin\n', b'', 1),
            'rt done missing': good.replace(b'eco: rt done\n', b'', 1),
            'install once': good.replace(b'desktop: install ok\n', b'', 1),
            'refused once': good.replace(b'desktop: uninstall refused st=6\n', b'', 1),
            'accepted once': good.replace(b'eco: rt accepted\n', b'', 1),
            'headless once': good.replace(RT_STOPPED, b'', 1),
            'gui mask drift': good.replace(
                b'mask=0x0f refs=0 assets=3\n', b'mask=0x00 refs=0 assets=3\n', 1),
            'headless mask drift': good.replace(
                b'mask=0x00 refs=0 assets=3\n', b'mask=0x0f refs=0 assets=3\n', 1),
            'service stop missing': good.replace(b'eco: guifbd respawn\n', b'', 1),
            'caps check missing': good.replace(b'eco: rt caps zero\n', b'', 1),
            'term undercount': RT_TERM + good.replace(RT_TERM, b'', 1),
            'failure': good + b'eco: wmd respawn fail\n',
            'cap': good + b'eco: launcher restart cap exhausted\n',
            'misorder': good.replace(b'inputd respawn\neco: wmd respawn', b'wmd respawn\neco: inputd respawn', 1),
            'missing launcher startup': good.replace(b'LAUNCH v=1', b'', 1),
            'missing subscription': good.replace(b'WMSUB ok', b'', 1),
        }
        for name, data in mutations.items():
            with self.subTest(mutation=name), self.assertRaises(ValueError):
                RT_VERIFY(data, Path('synthetic-rt.log'))

    def test_plug_wrong_order_and_phase_mutations(self):
        mutations = {
            'missing final status': SAMPLE.rsplit(BASE, 1)[0],
            'status before gui gate': SAMPLE.replace(b'bootparams gui=off\n', b'', 1),
            'down weakened': SAMPLE.replace(
                b'desktop: status installed=1 mask=0x00 refs=0 assets=3\n',
                b'desktop: status installed=1 mask=0x0f refs=0 assets=3\n', 1),
            'extra terminal frame': SAMPLE + BASE,
        }
        for name, data in mutations.items():
            with self.subTest(mutation=name), self.assertRaises(ValueError):
                VERIFY(data, Path('synthetic-plug.log'))


if __name__ == '__main__':
    unittest.main()
