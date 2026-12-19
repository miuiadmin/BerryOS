"""Regression checks on a generated VDI kit. No virtual machine is started here."""
import copy
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import accelerators
import fixture
import verify


class ProbeTests(unittest.TestCase):
    def test_installer_and_input(self):
        for key, mode in plan['modes'].items():
            disk = verify.validate_disk(root, mode)
            script = fixture.installer(key, verify.digest(disk))
            self.assertIn(disk.name.encode(), script)
            self.assertIn(mode['sha256'].encode(), script)
            self.assertIn(b'VDI checksum mismatch', script)
            self.assertNotIn(b'@BUILD@', script)
            self.assertNotIn(b'Get-FileHash', script)
            self.assertEqual(mode['cmd_sha256'], fixture.installer_hash(key, mode['sha256']))
            for check in mode['checks']:
                for keycode in check['keys']:
                    verify.scancodes(keycode)

    def test_keyboard_release_and_no_extra_enter(self):
        self.assertEqual(verify.scancodes('ctrl-c'), ['1d', '2e', 'ae', '9d'])
        for mode in plan['modes'].values():
            cancel, after = mode['checks'][-2:]
            self.assertEqual(cancel['keys'][-2:], ['home', 'ctrl-c'])
            self.assertEqual(after['keys'], ['p', 'w', 'd', 'enter'])
            self.assertNotEqual(cancel['rgb_sha256'], after['rgb_sha256'])

    def test_reject_changed_references(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            target = base / 'expected.json'
            for index in (0, 6, 7):
                bad = copy.deepcopy(plan)
                bad['modes']['Large']['checks'][index]['rgb_sha256'] = '0' * 64
                target.write_text(json.dumps(bad))
                with self.assertRaises(ValueError):
                    verify.load_plan(base, verify.digest(target))
            bad = copy.deepcopy(plan)
            bad['modes']['Standard']['checks'][-1]['keys'].insert(0, 'enter')
            target.write_text(json.dumps(bad))
            with self.assertRaises(ValueError):
                verify.load_plan(base, verify.digest(target))

    def test_incomplete_results_cannot_pass(self):
        reports = [dict(variant=variant, status='PASS', observed_engine='native-api',
                        checks=[dict(status='PASS', name=s) for s in fixture.STAGES])
                   for variant in ('Large', 'Standard')]
        report = dict(requested_engine='native-api', requested='Both', results=reports, status='PASS')
        self.assertEqual(accelerators.classify(report, 'native-api', 0)['passed'], 16)
        reports[-1]['checks'].pop()
        with self.assertRaises(ValueError):
            accelerators.classify(report, 'native-api', 0)


if __name__ == '__main__':
    root = Path(sys.argv.pop(1))
    plan = verify.load_plan(root, verify.digest(root / 'expected.json'))
    unittest.main(verbosity=2)
