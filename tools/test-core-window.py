#!/usr/bin/env python3
"""Synthetic unit cases only; no real hypervisor, VM input or screenshot evidence."""
import hashlib
import json
from pathlib import Path
import runpy
import tempfile
import unittest

api = runpy.run_path(str(Path(__file__).with_name('core-window.py')))


class WindowTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / 'fixture'
        self.identity = dict(schema='berry.core-window.v1', arch='aarch64', commit='a' * 40, sha256='b' * 64)
        self.tokens = api['prepare'](self.root, self.identity)['tokens']
        self.path = self.root / 'virtualbox/receipt.json'

    def check(self):
        return api['verify'](self.root, self.identity)

    def fill(self):
        for index, platform in enumerate(['vmware', 'virtualbox']):
            path = self.root / platform / 'receipt.json'
            data = json.loads(path.read_text())
            data.update(conditions_confirmed=True, version='test', host_arch='arm64', controller='test')
            answers = ['', 'bsh is /bin/bsh', 'guifbd not found', self.tokens[platform],
                       'mem: total=128K reserved=4K alloc=48K free=76K committed=8K']
            for i, step in enumerate(data['steps']):
                step['lines'] = ['bsh> ' + step['command'], answers[i], 'bsh> '] if i else ['bsh> ']
                content = b'P6\n320 240\n255\n' + bytes([i + index * 10]) * (320 * 240 * 3)
                (path.parent / step['file']).write_bytes(content)
                step['sha256'] = hashlib.sha256(content).hexdigest()
            path.write_text(json.dumps(data))

    def test_materials_never_grant_a_boot_pass(self):
        with self.assertRaises(ValueError):
            self.check()
        with self.assertRaises(FileExistsError):
            api['prepare'](self.root, self.identity)
        self.fill()
        result = self.check()
        self.assertEqual(result['state'], 'review-required')
        self.assertIs(result['boot_verified'], False)
        self.assertEqual(result['frames'], 10)

    def test_wrong_metadata_or_input(self):
        self.fill()
        original = json.loads(self.path.read_text())
        for key, value in [('serial_input', True), ('serial_input', 0), ('conditions_confirmed', 1),
                           ('sha256', '0' * 64), ('commit', 'c' * 40), ('arch', 'x86_64'),
                           ('input', 'headless'), ('controller', ''), ('platform', 'vmware'),
                           ('boot', 'resume'), ('firmware_vars', 'used'), ('steps', [])]:
            self.path.write_text(json.dumps(dict(original, **{key: value})))
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.check()

    def test_no_echo_only_or_wrong_answer(self):
        self.fill()
        original = self.path.read_text()
        for i, wrong in [(1, 'mini> '), (2, 'guifbd is /bin/guifbd'), (3, self.tokens['vmware']),
                         (3, 'run echo ' + self.tokens['virtualbox']), (4, 'mem: total=')]:
            data = json.loads(original)
            data['steps'][i]['lines'][1] = wrong
            self.path.write_text(json.dumps(data))
            with self.subTest(step=i), self.assertRaises(ValueError):
                self.check()

    def test_pixel_reuse_even_with_new_digest(self):
        self.fill()
        dst = self.path.parent / '3.ppm'
        src = self.root / 'vmware/3.ppm'
        dst.write_bytes(src.read_bytes().replace(b'P6\n', b'P6  ', 1))
        data = json.loads(self.path.read_text())
        data['steps'][3]['sha256'] = hashlib.sha256(dst.read_bytes()).hexdigest()
        self.path.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, 'shared'):
            self.check()

    def test_tamper_and_missing_capture(self):
        self.fill()
        dst = self.path.parent / '4.ppm'
        dst.write_bytes(dst.read_bytes()[:-1])
        with self.assertRaisesRegex(ValueError, 'digest'):
            self.check()
        dst.unlink()
        with self.assertRaises(ValueError):
            self.check()

    def test_plan_and_record_key_ambiguity(self):
        self.fill()
        plan = self.root / 'plan.json'
        original = json.loads(plan.read_text())
        plan.write_text('{"arch":"overridden",' + json.dumps(original)[1:])
        with self.assertRaisesRegex(ValueError, 'duplicate JSON key'):
            self.check()
        original['tokens']['virtualbox'] = self.tokens['vmware']
        plan.write_text(json.dumps(original))
        with self.assertRaisesRegex(ValueError, 'independent'):
            self.check()


if __name__ == '__main__':
    unittest.main()
