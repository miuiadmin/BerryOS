"""Integration tests on copies of a complete Actions run. Never start a VM."""
import contextlib
from html.parser import HTMLParser
import io
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bundle
import bundle_audit as audit
import fixture
import hardware
import verify


class LocalLinks(HTMLParser):
    def __init__(self):
        super().__init__()
        self.links = set()

    def handle_starttag(self, tag, attrs):
        for key, value in attrs:
            if key in ('href', 'src') and not value.startswith('https://'):
                self.links.add(value)


class Packaging(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)
        self.inputs = self.work/'inputs'
        self.stage = self.work/'stage'
        shutil.copytree(artifacts, self.inputs)
        self.gui = self.inputs/audit.WINDOWS['GUI-2025']
        self.host = audit.read(self.gui/'host.json')

    def assemble(self):
        with contextlib.redirect_stdout(io.StringIO()):
            return bundle.stage(self.inputs, self.stage, self.host['run'], self.host['revision'])

    def test_rebuild_from_inputs(self):
        result = self.assemble()
        self.assertEqual(result['frames'], result['guests']*len(fixture.STAGES))
        self.assertEqual(len(list(self.stage.rglob('*.png'))), result['frames'])
        self.assertFalse(list(self.stage.rglob('Install-Accelerated-*.cmd')))
        for mode in hardware.MODES:
            script = f'Install-{mode}.cmd'
            self.assertEqual((self.gui/script).read_bytes(), (self.stage/script).read_bytes())
        parser = LocalLinks()
        parser.feed((self.stage/'Results.html').read_text(encoding='utf-8'))
        for path in parser.links:
            self.assertTrue((self.stage/path).is_file(), path)
        self.assertEqual(len([p for p in parser.links if p.endswith('.png')]), result['frames'])
        a, b = self.work/'a.zip', self.work/'b.zip'
        bundle.archive(self.stage, a)
        for path in self.stage.rglob('*'):
            if path.is_file():
                path.touch()
        bundle.archive(self.stage, b)
        self.assertEqual(verify.digest(a), verify.digest(b))
        (self.stage/'Results.html').write_text('invalid')
        with self.assertRaisesRegex(ValueError, 'inventory'):
            audit.check(self.stage)

    def test_manifest_order(self):
        directory = self.work/'test-kit'
        for name in ('audit/verify.py', 'Verify-Results.py', 'Check-Hardware.cmd', 'Hardware-local/x.json',
                     'Hardware-unexpected.cmd'):
            p = directory/name
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(b'test')
        items = [line.split('  ', 1)[1] for line in audit.checksum_list(directory).decode().splitlines()]
        self.assertEqual(items, ['Check-Hardware.cmd', 'Hardware-unexpected.cmd',
                                 'Verify-Results.py', 'audit/verify.py'])

    def test_stale_guest_with_current_host_header(self):
        path = self.gui/'Large/report.json'
        report = audit.read(path)
        report['ci']['run'] += '0'
        path.write_text(json.dumps(report))
        with self.assertRaisesRegex(ValueError, 'Wrong CI source'):
            self.assemble()

    def test_unexpected_files_do_not_leak(self):
        (self.gui/'userdata.txt').write_text('out of scope')
        with self.assertRaisesRegex(ValueError, 'Unexpected/missing files'):
            self.assemble()

    def test_mismatched_checker(self):
        path = self.inputs/audit.WINDOWS['Engines-2022']/'Check-Hardware.cmd'
        path.write_bytes(path.read_bytes()+b'rem unexpected\r\n')
        with self.assertRaisesRegex(ValueError, 'Unexpected launcher'):
            self.assemble()

    def test_invalid_disk_cannot_publish(self):
        kit = self.inputs/bundle.INPUTS
        disk = kit/hardware.inputs(kit)['modes']['Large']['disk']
        with disk.open('ab') as f:
            f.write(b'!')
        output = self.work/'delivery'
        with self.assertRaisesRegex(ValueError, 'VDI checksum mismatch'):
            bundle.build(self.inputs, output, self.host['run'], self.host['revision'])
        self.assertFalse(list(output.iterdir()))

    def test_swapped_frame(self):
        directory = self.gui/'Large/Large'
        shutil.copyfile(directory/'cancel.png', directory/'after-cancel.png')
        with self.assertRaisesRegex(ValueError, 'Wrong evidence: Large/after-cancel'):
            self.assemble()

    def test_duplicate_vm(self):
        path = self.gui/'Standard/report.json'
        report = audit.read(path)
        report['results'][0]['machine'] = audit.read(self.gui/'Large/report.json')['results'][0]['machine']
        path.write_text(json.dumps(report))
        with self.assertRaisesRegex(ValueError, 'Reused VM identity'):
            self.assemble()


if __name__ == '__main__':
    artifacts = Path(sys.argv.pop(1)).resolve()
    unittest.main(verbosity=2)
