"""Regression checks on a generated VDI kit. No virtual machine is started here."""
import copy
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import accelerators
import direct
import fixture
import hardware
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

    def test_accelerated_installers(self):
        self.assertEqual(verify.digest(root / 'expected.json'), hardware.PLAN)
        for name, mode in plan['modes'].items():
            for engine in hardware.ENGINES:
                script = fixture.installer(name, mode['sha256'], engine)
                self.assertIn(fixture.vm_name(name, engine).encode(), script)
                self.assertIn(b'--vm-execution-engine ' + engine.encode(), script)
                self.assertIn(b'..\\kit\\' + mode['disk'].encode(), script)
                self.assertNotIn(b'--vm-execution-engine interpreter', script)
                self.assertEqual(script.count(b'\n'), script.count(b'\r\n'))
        with self.assertRaises(ValueError):
            fixture.installer('Large', '0' * 64, 'unknown')

    def test_ambiguous_engine_rejected(self):
        for cpu in ('AMD-V', 'VT-x'):
            marker = f'HM: Using {cpu} implementation 3.0'
            self.assertEqual(verify.engine_from_log([marker]), 'hwvirt')
            self.assertEqual(verify.engine_from_log([marker, 'Falling back on IEM']), 'unconfirmed')
        self.assertEqual(verify.engine_from_log(['NEM: Created partition']), 'unconfirmed')
        self.assertEqual(verify.engine_from_log(['NEM: Successfully set up partition']), 'native-api')

    def test_direct_host_engine_binding(self):
        # Synthetic metadata only. Not a substitute for actual frame checks.
        host = dict(os='Ubuntu 24.04 test', arch='x86_64', source=fixture.SOURCE, plan=hardware.PLAN,
                    package=direct.PACKAGE, package_sha256=direct.SHA256, extensions=['AMD-V'])
        rows = [dict(variant=mode, machine=f'test-{i}', observed_engine='hwvirt',
                     hypervisor=['HM: Using AMD-V implementation 2.0'])
                for i, mode in enumerate(hardware.MODES)]
        report = dict(version='7.2.24r175303', commit=fixture.SOURCE, plan_sha256=hardware.PLAN,
                      requested_engine='hwvirt', requested='Both', frontend='headless',
                      backend='VirtualBox', status='PASS', results=rows)
        self.assertEqual(direct.check_binding(host, report), 'AMD-V')
        for bad_host in (dict(host, os='Windows'), dict(host, extensions=['VT-x']), dict(host, extensions=[])):
            with self.assertRaises(ValueError):
                direct.check_binding(bad_host, report)
        for change in (dict(machine='test-0'), dict(hypervisor=['NEM: Successfully set up partition']),
                       dict(hypervisor=['HM: Using AMD-V implementation 2.0','Falling back on IEM'])):
            with self.assertRaises(ValueError):
                direct.check_binding(host, dict(report, results=[rows[0],dict(rows[1], **change)]))

    def test_archive_rejects_non_evidence(self):
        with tempfile.TemporaryDirectory() as td:
            path = Path(td)/'result.zip'
            for name in ('../escape', 'host/secret', 'hwvirt/Large/boot.cmd', 'profile.vdi'):
                with zipfile.ZipFile(path, 'w') as z:
                    z.writestr(name, b'wrong member')
                with self.assertRaises(ValueError):
                    hardware.audit_archive(path, plan)
            self.assertFalse((path.parent/'escape').exists())

    def test_unavailable_is_not_a_pass(self):
        with tempfile.TemporaryDirectory() as td:
            folder = Path(td)
            summary = {}
            for engine, code in [('hwvirt', 'VERR_VMX_NO_VMX'), ('native-api', 'VERR_NEM_NOT_AVAILABLE')]:
                error = 'startvm: ' + code
                row = dict(status='FAIL', checks=[], variant='Large', guest_error=error,
                           vdi_sha256=plan['modes']['Large']['sha256'], cleanup='OK', source_unchanged=True)
                report = dict(requested='Both', requested_engine=engine, status='FAIL', error=error,
                              plan_sha256=hardware.PLAN, backend='VirtualBox', frontend='headless',
                              commit=fixture.SOURCE, version='offline fixture', results=[row])
                summary[engine] = accelerators.classify(report, engine, 1)
                self.assertEqual(summary[engine]['passed'], 0)
                (folder/engine).mkdir()
                (folder/engine/'report.json').write_text(json.dumps(report))
                row['checks'] = [{'name':'boot','status':'FAIL'}]
                self.assertEqual(accelerators.classify(report, engine, 1)['status'], 'FAIL')
            (folder/'capability.json').write_text(json.dumps(summary))
            (folder/'local.vdi').write_bytes(b'not part of a receipt')
            (folder/'private.cmd').write_bytes(b'not part of a receipt')
            self.assertEqual(hardware.export_receipt(folder, plan), [])
            with zipfile.ZipFile(folder/'Results.zip') as z:
                self.assertEqual(set(z.namelist()), hardware.receipt_names([]))
            with patch.object(hardware, 'measure') as measure, patch.object(sys, 'argv', [
                    'hardware.py', '--kit', str(root), '--audit', str(folder/'Results.zip')]):
                hardware.main()
                measure.assert_not_called()
            self.assertFalse(list(folder.glob('Install-*.cmd')))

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
