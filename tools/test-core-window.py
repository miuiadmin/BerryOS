#!/usr/bin/env python3
"""Synthetic unit cases only; no real hypervisor, VM input or screenshot evidence."""
import hashlib
import io
import json
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import Mock, patch

from mkcpio import build_archive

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
        with self.assertRaisesRegex(ValueError, 'reused'):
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


class X86WindowTest(unittest.TestCase):
    """In-memory FAT adapter and synthetic GOP frames; no disk or VM creation."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / 'fixture'
        self.path = self.root / 'vmware/receipt.json'
        fixtures = runpy.run_path(str(Path(__file__).with_name('test-x86-static-gate.py')))
        product = Path(__file__).resolve().parents[1] / 'products/x86-headless'
        commands = ('true', 'false', 'sysinfo', 'seq', 'wc', 'printenv')
        self.elf = fixtures['_elf']()
        self.efi = fixtures['_pe']()
        self.stamp = 'aaaaaaaaaaaa|level 1|v0.2.1-beta.18'
        self.files = {
            b'.berryver': self.stamp.encode(), b'etc/motd': (product / 'motd').read_bytes(),
            b'etc/profile.bsh': (product / 'profile.bsh').read_bytes(),
            b'etc/x86-exec.manifest': ''.join(f'{n} {len(self.elf)} 1 2 3 4\n' for n in commands).encode(),
            **{f'bin/{n}'.encode(): self.elf for n in ('bsh', *commands)},
        }
        self.identity = self.bind()
        self.tokens = api['prepare'](self.root, self.identity)['tokens']

    def bind(self, *, sha=None, ptype=b'\xee', efi=None, kernel=None, files=None):
        header = bytes(450) + ptype
        image = Mock(suffix='.img', **{'is_symlink.return_value': False, 'is_file.return_value': True,
                                       'open.side_effect': lambda mode: io.BytesIO(header)})

        def extract(path, entries):
            self.assertIs(path, image)
            self.assertEqual(entries, ('/EFI/BOOT/BOOTX64.EFI', '/KERNEL.ELF', '/ROOTFS.CPI'))
            return dict(zip(entries, (efi or self.efi, kernel or self.elf,
                                      build_archive(files or self.files.items())), strict=True))

        with patch.dict(api['raw_identity'].__globals__, fat_files=extract):
            return api['raw_identity'](image, 'x86_64', 'a' * 40, sha or hashlib.sha256(header).hexdigest())

    def test_calibration_uses_the_real_product_dialogue_only(self):
        token = '12' * 12
        commands = list(api['calibration_dialogue'](self.identity, token))
        self.assertEqual([c for c, _ in commands], ['', 'sysinfo', 'type guifbd', 'echo ' + token, 'cat .berryver'])
        self.assertEqual(commands[0][1], ('bsh> ',))
        self.assertEqual(commands[-1][1][-1], self.stamp + 'bsh> ')
        self.assertIn('guifbd not found', commands[-1][1])
        self.assertIn(token, commands[-1][1])
        for other in ({'arch': 'aarch64'}, {'variant': 'experimental-bsh'}):
            with self.assertRaisesRegex(ValueError, 'x86_64 Core'):
                list(api['calibration_dialogue'](other, token))

    def test_raw_core_only(self):
        self.assertEqual(self.identity['variant'], 'x86-headless')
        self.assertEqual(self.identity['edition'], 'core-x86_64')
        self.assertEqual(self.identity['product'], 'berryos-x86-headless')
        self.assertEqual(self.identity['berryver'], self.stamp)
        arm = self.elf[:18] + b'\xb7\0' + self.elf[20:]
        for change in [dict(sha='0' * 64), dict(ptype=b'\x06'), dict(efi=self.elf), dict(kernel=arm)]:
            with self.subTest(change=change.keys()), self.assertRaises(ValueError):
                self.bind(**change)
        for name, body in [(b'bin/bsh', arm), (b'bin/guifbd', self.elf), (b'etc/profile.bsh', b'echo fixture\n'),
                           (b'.berryver', self.stamp.replace('a' * 12, 'b' * 12).encode()),
                           (b'.berryver', self.stamp.replace('beta.18', 'beta.15').encode()),
                           (b'etc/x86-exec.manifest', self.files[b'etc/x86-exec.manifest'].replace(
                               str(len(self.elf)).encode(), b'1'))]:
            with self.subTest(file=name), self.assertRaises(ValueError):
                self.bind(files=list((self.files | {name: body}).items()))
        with self.assertRaisesRegex(ValueError, 'duplicate'):
            self.bind(files=[*self.files.items(), (b'bin/bsh', self.elf)])

    def fill(self, width=800, height=256):
        gop, font = api['x86_gop']()
        ink = gop['DEFAULT_INK']
        for platform, token in self.tokens.items():
            path = self.root / platform / 'receipt.json'
            receipt = json.loads(path.read_text())
            receipt.update(conditions_confirmed=True, host_arch='x86_64', controller='SATA',
                           firmware='UEFI',
                           version='17.6.0' if platform == 'vmware' else '7.2.0')
            steps = [['bsh> '], ['bsh> sysinfo', 'os      BerryOS 0.2.1-beta.18', 'machine x86_64',
                                'board   x86-uefi-virt', 'form    server-headless', 'bsh> '],
                     ['bsh> type guifbd', 'guifbd not found', 'bsh> '],
                     ['bsh> echo ' + token, token, 'bsh> '], ['bsh> cat .berryver', self.stamp + 'bsh> ']]
            screen = [gop['BANNER_SEGMENTS'], b'', *self.files[b'etc/motd'].splitlines()]
            if width == 640:  # The two wide dots make this line 84 cells.
                screen[-1:] = [screen[-1][:-4], screen[-1][-4:]]
            for step, lines in zip(receipt['steps'], steps, strict=True):
                screen.extend(line.encode() for line in lines[:-1])
                cursor = [(lines[-1].encode(), ink), (None, ink)]
                pixels = bytearray()
                for line in [*screen, cursor][-(height // 16):]:
                    spans = line if isinstance(line, list) else [(line, ink)]
                    for row in gop['render_line_rows'](spans, font):
                        pixels.extend(row.ljust(width * 3, b'\0'))
                frame = f'P6\n{width} {height}\n255\n'.encode() + pixels.ljust(width * height * 3, b'\0')
                (path.parent / step['file']).write_bytes(frame)
                step.update(lines=lines, sha256=hashlib.sha256(frame).hexdigest())
            path.write_text(json.dumps(receipt))

    def test_native_frames_still_require_human_review(self):
        with self.assertRaises(ValueError):
            api['verify'](self.root, self.identity)
        self.fill()
        result = api['verify'](self.root, self.identity)
        self.assertEqual((result['state'], result['frames']), ('review-required', 10))
        self.assertIs(result['boot_verified'], False)
        self.assertIs(result['keyboard_verified'], False)
        receipt = json.loads(self.path.read_text())
        for key, wrong in [('product', 'berryos-x86-desktop'), ('platform', 'qemu'), ('firmware', ''),
                           ('controller', 'QEMU'), ('input', 'headless'), ('boot', 'resume'), ('serial_input', True)]:
            self.path.write_text(json.dumps(dict(receipt, **{key: wrong})))
            with self.subTest(key=key), self.assertRaises(ValueError):
                api['verify'](self.root, self.identity)

    def test_cross_hypervisor_receipt_is_rejected(self):
        self.fill()
        for platform, other in [('vmware', 'VirtualBox'), ('vmware', 'VBox'), ('virtualbox', 'VMware')]:
            path = self.root / platform / 'receipt.json'
            original = path.read_bytes()
            receipt = json.loads(original)
            for field in ('controller', 'firmware'):
                path.write_text(json.dumps(dict(receipt, **{field: other + ' ' + receipt[field]})))
                with self.subTest(platform=platform, other=other, field=field), \
                        self.assertRaisesRegex(ValueError, 'conflicting hypervisor'):
                    api['verify'](self.root, self.identity)
                path.write_bytes(original)

    def test_scrolled_prompt_and_transcription(self):
        self.fill(640, 200)
        self.assertEqual(api['verify'](self.root, self.identity)['frames'], 10)
        original = self.path.read_text()
        for index, wrong in [(1, 'os      BerryOS 0.2.1-beta.17'), (2, 'guifbd is /bin/guifbd'),
                             (3, self.tokens['virtualbox']), (4, self.stamp)]:
            data = json.loads(original)
            data['steps'][index]['lines'][1] = wrong
            self.path.write_text(json.dumps(data))
            with self.subTest(step=index), self.assertRaisesRegex(ValueError, 'transcription'):
                api['verify'](self.root, self.identity)

    def test_rehashed_frame_must_show_boot_and_current_challenge(self):
        self.fill()
        receipt = self.path.read_text()
        for index in (0, 1, 3, 4):
            dst = self.path.parent / f'{index}.ppm'
            original = dst.read_bytes()
            if index == 3:
                replacement = (self.root / 'virtualbox/3.ppm').read_bytes()
            else:
                # Erase just the boot banner, identity or final stamp/cursor row.
                stride = 16 * 800 * 3
                offset = len(b'P6\n800 256\n255\n') + {0: 0, 1: 5, 4: 14}[index] * stride
                replacement = original[:offset] + bytes(stride) + original[offset + stride:]
            dst.write_bytes(replacement)
            changed = json.loads(receipt)
            changed['steps'][index]['sha256'] = hashlib.sha256(replacement).hexdigest()
            self.path.write_text(json.dumps(changed))
            with self.subTest(frame=index), self.assertRaisesRegex(ValueError, 'glyphs'):
                api['verify'](self.root, self.identity)
            dst.write_bytes(original)


class BshWindowTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / 'fixture'
        self.bundle = Path(tmp.name) / 'bundle'
        self.bundle.mkdir()
        disk = self.bundle / 'tested.img'
        disk.write_bytes(bytes([7]) * (4 * 1024 * 1024))
        disk_hash = hashlib.sha256(disk.read_bytes()).hexdigest()
        components = {
            name: {'version': '0.1.0', 'sha256': chr(100 + i) * 64, 'bytes': 100 + i}
            for i, name in enumerate(('berrydump', 'berry-x86', 'bsh'))
        }
        manifest = {
            'schema': 'berry.bsh-artifact.v1', 'commit': 'a' * 40,
            'os_version': '0.2.1-beta.13', 'abi_level': 1,
            'architecture': 'x86_64', 'variant': 'experimental-bsh',
            'format': 'raw', 'firmware': 'UEFI', 'release': False,
            'filename': disk.name, 'sha256': disk_hash, 'bytes': 4 * 1024 * 1024,
            'components': components,
        }
        manifest_path = self.bundle / 'manifest.json'
        manifest_path.write_text(json.dumps(manifest, sort_keys=True))
        manifest_hash = hashlib.sha256(manifest_path.read_bytes()).hexdigest()
        (self.bundle / 'SHA256SUMS.txt').write_text(f'{disk_hash}  {disk.name}\n{manifest_hash}  manifest.json\n')
        self.identity = {
            'schema': 'berry.core-window.v1', 'commit': 'a' * 40,
            'sha256': disk_hash, 'arch': 'x86_64', 'variant': 'experimental-bsh',
            'artifact': {
                'schema': 'berry.bsh-artifact.v1', 'commit': 'a' * 40,
                'manifest_sha256': manifest_hash, 'disk': disk_hash,
                'architecture': 'x86_64', 'variant': 'experimental-bsh',
                'format': 'raw', 'firmware': 'UEFI', 'release': False,
                'components': components,
            },
        }
        self.tokens = api['prepare'](self.root, self.identity)['tokens']

    def fill(self):
        for offset, platform in enumerate(['vmware', 'virtualbox']):
            path = self.root / platform / 'receipt.json'
            data = json.loads(path.read_text())
            data.update(conditions_confirmed=True, version='test', host_arch='x86_64', controller='test')
            wanted = api['template'](self.identity, platform, self.tokens[platform])['steps']
            for i, step in enumerate(wanted):
                step['lines'] = api['expected_lines'](self.identity, i, step, self.tokens[platform])
                shade = 33 if i in (3, 6) else i + offset * 10 + 1
                content = b'P6\n320 240\n255\n' + bytes([shade]) * (320 * 240 * 3)
                (path.parent / step['file']).write_bytes(content)
                step['sha256'] = hashlib.sha256(content).hexdigest()
            data['steps'] = wanted
            path.write_text(json.dumps(data))

    def test_bsh_binding_and_clear_frames(self):
        with self.assertRaises(ValueError):
            api['verify'](self.root, self.identity, self.bundle)
        self.fill()
        result = api['verify'](self.root, self.identity, self.bundle)
        self.assertEqual(result['state'], 'review-required')
        self.assertIs(result['boot_verified'], False)
        self.assertEqual(result['frames'], 14)

    def test_bsh_binding_or_challenge_reuse_is_rejected(self):
        self.fill()
        original = json.loads((self.root / 'plan.json').read_text())
        original['artifact']['disk'] = 'd' * 64
        (self.root / 'plan.json').write_text(json.dumps(original))
        with self.assertRaisesRegex(ValueError, 'wrong plan'):
            api['verify'](self.root, self.identity, self.bundle)
        (self.root / 'plan.json').write_text(json.dumps(dict(self.identity, tokens=self.tokens)))
        source = self.root / 'vmware/1.ppm'
        target = self.root / 'virtualbox/1.ppm'
        target.write_bytes(source.read_bytes())
        receipt = json.loads((self.root / 'virtualbox/receipt.json').read_text())
        receipt['steps'][1]['sha256'] = hashlib.sha256(target.read_bytes()).hexdigest()
        (self.root / 'virtualbox/receipt.json').write_text(json.dumps(receipt))
        with self.assertRaisesRegex(ValueError, 'reused'):
            api['verify'](self.root, self.identity, self.bundle)


if __name__ == '__main__':
    unittest.main()
