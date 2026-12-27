#!/usr/bin/env python3
"""Exercise the porting map against isolated copies of the actual source inputs."""

import contextlib
import io
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import libc_surface as surface


class Fixture(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory(dir=surface.ROOT, prefix='.libc-surface-')
        cls.addClassCleanup(tmp.cleanup)
        cls.root = Path(tmp.name)
        shutil.copytree(surface.ROOT / surface.LIBC, cls.root / surface.LIBC)
        for source in (surface.ABI, surface.SYS):
            (cls.root / source).parent.mkdir(parents=True)
            shutil.copyfile(surface.ROOT / source, cls.root / source)
        cls.manifest = cls.root / surface.MANIFEST
        cls.manifest.parent.mkdir()
        cls.baseline = surface.render(surface.generate(cls.root))

    def setUp(self):
        self.manifest.write_bytes(self.baseline)

    def cli(self, mode='--check', *, ok=True):
        before = self.manifest.read_bytes() if self.manifest.exists() else None
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = surface.main([mode], self.root)
        self.assertEqual(rc, 0 if ok else 1, err.getvalue())
        if mode == '--check' or not ok:
            after = self.manifest.read_bytes() if self.manifest.exists() else None
            self.assertEqual(before, after, 'check or failed generation modified the manifest')
        if not ok:
            self.assertEqual(out.getvalue(), '')
            self.assertIn('libc_surface:', err.getvalue())
            return err.getvalue()
        self.assertEqual(err.getvalue(), '')
        return out.getvalue()

    def replace(self, source, old, new):
        path = self.root / source
        text = path.read_text('utf-8')
        self.assertIn(old, text)
        self.addCleanup(path.write_text, text, 'utf-8')
        path.write_text(text.replace(old, new, 1), 'utf-8')


class TestSurface(Fixture):
    def test_inventory(self):
        doc = json.loads(self.baseline)
        self.assertEqual(doc['schema'], 'berry.libc-surface.v1')
        self.assertEqual(set(doc['targets']), {'x86_64', 'aarch64'})
        self.assertTrue(all(v == {'state': 'unknown', 'elf': {}} for v in doc['targets'].values()))
        keys, lines = [], {}
        for r in doc['rows']:
            self.assertEqual(set(r), {'symbol', 'abi_kind', 'return_width', 'target', 'state',
                                      'errno', 'source', 'file_line', 'consumer', 'known_gotcha', 'test_refs'})
            keys.append((r['symbol'], r['target']))
            self.assertIn(r['target'], doc['targets'])
            self.assertIn(r['state'], {'real', 'stub_errno', 'stub_success', 'missing'})
            self.assertTrue(r['consumer'] and r['test_refs'])
            self.assertEqual(bool(r['errno']), r['state'] == 'stub_errno')
            if r['state'].startswith('stub_'):
                self.assertTrue(r['known_gotcha'], r)
                self.assertIn(r['errno'] or '', r['known_gotcha'])
            path = r['source']
            if path not in lines:
                lines[path] = (self.root / path).read_text('utf-8').splitlines()
            name = r['symbol'].split('::')[-1]
            if path == surface.ABI:
                name = name.removeprefix('berry_')
            self.assertGreater(r['file_line'], 0)
            self.assertIn(name, lines[path][r['file_line'] - 1], r)
        self.assertEqual(keys, sorted(set(keys)))

    def test_semantics(self):
        rows = {(r['target'], r['symbol']): r for r in json.loads(self.baseline)['rows']}
        for arch in ('aarch64', 'x86_64'):
            for name in ('malloc', 'write', 'poll', 'fcntl', 'pow', 'getenv', 'environ',
                         'snprintf', '_start', 'berry_libc::io::console_write', 'berry_channel_send'):
                self.assertEqual(rows[arch, name]['state'], 'real', name)
            for name, error, bits in [('fork', 'ENOSYS', 32), ('readlink', 'ENOENT', 64),
                                      ('getxattr', 'ENOTSUP', 64), ('ftell', 'ESPIPE', 64),
                                      ('posix_spawnp', 'ENOSYS', 32), ('realpath', 'ENOENT', 64)]:
                r = rows[arch, name]
                self.assertEqual((r['state'], r['errno'], r['return_width']), ('stub_errno', error, bits))
            for name in ('setuid', 'madvise', 'fflush', 'getrlimit', 'pthread_getattr_np'):
                self.assertEqual(rows[arch, name]['state'], 'stub_success')
            self.assertEqual(rows[arch, 'berry_attest']['state'], 'missing')
            self.assertIn('0x84', rows[arch, 'berry_telemetry_klog_snapshot']['known_gotcha'])
        self.assertEqual(rows['aarch64', 'pthread_create']['state'], 'real')
        self.assertEqual(rows['x86_64', 'pthread_create']['errno'], 'EAGAIN')
        self.assertEqual(rows['x86_64', 'berry_vmo_create']['errno'], 'ENOTSUP')
        for name in ('berry_tier_receipt', 'berry_channel_create', 'berry_vmo_read'):
            self.assertEqual(rows['x86_64', name]['state'], 'real')
            self.assertIn('x86-guest-gui only', rows['x86_64', name]['known_gotcha'])
        self.assertEqual(rows['x86_64', 'berry_caps_read']['errno'], 'ENOTSUP')
        self.assertEqual(rows['aarch64', 'berry_vmo_create']['state'], 'real')
        self.assertEqual(rows['aarch64', 'berry_clock_read']['state'], 'missing')
        self.assertEqual(rows['aarch64', 'berry_sys::berry_clock_read']['state'], 'real')
        self.assertEqual(rows['x86_64', 'berry_clock_read']['state'], 'real')
        self.assertNotIn(('x86_64', 'berry_tls_setup'), rows)
        self.assertNotIn(('aarch64', 'berry_init_stdio'), rows)
        self.assertNotIn(('aarch64', 'berry_sys::x86_guest_spawn'), rows)


class TestMutations(Fixture):
    stubs = surface.LIBC + '/stubs.rs'

    def test_removed_no_mangle(self):
        self.replace(self.stubs, '#[no_mangle]\npub extern "C" fn poll', '\npub extern "C" fn poll')
        self.cli(ok=False)
        self.assertEqual(surface.source_rows(self.root)['aarch64', 'poll']['state'], 'missing')

    def test_macro_lost_export(self):
        self.replace(self.stubs, '#[no_mangle]', '')
        self.assertIn('expansion changed', self.cli(ok=False))

    def test_neg_errno_to_ok(self):
        # Swap two arguments without moving unrelated source lines.
        self.replace(self.stubs, 'fork => crate::ENOSYS,', 'madvise => crate::ENOSYS,')
        self.replace(self.stubs, '    madvise,', '    fork,')
        self.cli(ok=False)
        self.assertEqual(surface.source_rows(self.root)['x86_64', 'fork']['state'], 'stub_success')

    def test_errno_drift(self):
        self.replace(self.stubs, 'fork => crate::ENOSYS', 'fork => crate::EPERM')
        self.cli(ok=False)

    def test_errno_number(self):
        self.replace(surface.LIBC + '/lib.rs', 'ENOSYS: c_int = 38', 'ENOSYS: c_int = 39')
        self.cli(ok=False)

    def test_duplicate_symbol(self):
        self.replace(self.stubs, '    madvise,', '    fork,')
        self.assertIn('duplicate symbol', self.cli(ok=False))
        self.cli('--write', ok=False)

    def test_macro_duplicate_of_function(self):
        marker = 'pub static __llvm_profile_raw_version: u64 = 0;'
        self.replace(self.stubs, marker, marker + '    ok!(poll);')
        self.assertIn('duplicate symbol', self.cli(ok=False))

    def test_missing_asm_label(self):
        self.replace(surface.LIBC + '/vprintf.rs', '"snprintf:"', '"renamed:"')
        self.assertIn('assembly body', self.cli(ok=False))

    def test_manifest_extra_missing_duplicate(self):
        for mutation in ('extra', 'missing', 'duplicate'):
            with self.subTest(mutation=mutation):
                doc = json.loads(self.baseline)
                rows = doc['rows']
                if mutation == 'missing':
                    rows.pop()
                elif mutation == 'extra':
                    rows.append(dict(rows[-1], symbol='zz_added'))
                else:
                    rows.append(rows[-1])
                self.manifest.write_bytes(surface.render(doc))
                self.cli(ok=False)

    def test_status_and_target_mixup(self):
        for field, value in [('state', 'real'), ('target', 'aarch64'), ('file_line', 1)]:
            with self.subTest(field=field):
                doc = json.loads(self.baseline)
                entry = next(r for r in doc['rows'] if r['symbol'] == 'pthread_create' and r['target'] == 'x86_64')
                entry[field] = value
                self.manifest.write_bytes(surface.render(doc))
                self.cli(ok=False)

    def test_source_line_drift(self):
        self.replace(self.stubs, '    fork =>', '\n    fork =>')
        self.cli(ok=False)

    def test_abi_number_drift(self):
        self.replace(surface.ABI, 'num = 0x84', 'num = 0xF4')
        self.cli(ok=False)

    def test_byte_drift_and_absent_manifest(self):
        self.manifest.write_bytes(self.baseline + b'\n')
        self.cli(ok=False)
        self.manifest.unlink()
        self.cli(ok=False)


class TestTargets(Fixture):
    def setUp(self):
        super().setUp()
        self.elf = self.root / 'cargo-target/x86-headless/x86_64-unknown-linux-musl/release/bsh'
        self.elf.parent.mkdir(parents=True, exist_ok=True)
        self.header = b'\x7fELF\x02\x01\x01'.ljust(18, b'\0') + b'\x3e\0' + bytes(44)
        self.elf.write_bytes(self.header)

    def test_target_mixup_rejected_before_nm(self):
        self.elf.write_bytes(self.header[:18] + b'\xb7' + self.header[19:])
        with patch('libc_surface.subprocess.run') as nm:
            self.assertIn('ELF64 machine', self.cli(ok=False))
            nm.assert_not_called()

    def test_strong_undefined_overrides_source_only_for_that_elf(self):
        output = '0000 T write\n U write\n U fork\n w absent\n v optional\n U absent\n'
        with patch('libc_surface.subprocess.run', return_value=subprocess.CompletedProcess([], 0, output, '')):
            self.cli(ok=False)
            self.cli('--write')
            self.cli()
        doc = json.loads(self.manifest.read_bytes())
        self.assertEqual(doc['targets']['aarch64']['state'], 'unknown')
        self.assertEqual(doc['targets']['x86_64']['state'], 'measured')
        proof, = doc['targets']['x86_64']['elf'].values()
        self.assertEqual(proof, dict(defined=['write'], missing=['absent', 'fork'], weak=['optional']))
        rows = {(r['target'], r['symbol']): r for r in doc['rows']}
        self.assertEqual(rows['x86_64', 'fork']['state'], 'missing')
        self.assertEqual(rows['x86_64', 'fork']['file_line'], rows['aarch64', 'fork']['file_line'])
        self.assertIn('stub_errno', rows['x86_64', 'fork']['known_gotcha'])
        self.assertEqual(rows['aarch64', 'fork']['state'], 'stub_errno')
        self.assertNotIn(('x86_64', 'optional'), rows)
        self.assertEqual(rows['x86_64', 'read']['state'], 'real')  # dead-stripped is not missing
        self.assertEqual(self.elf.read_bytes(), self.header)
        # Failure cannot turn the measured gap back into a stub, even on --write.
        failure = subprocess.CompletedProcess(['nm'], 1, '0000 T fork', 'failed')
        with patch('libc_surface.subprocess.run', return_value=failure):
            self.cli(ok=False)
            self.cli('--write', ok=False)

    def test_empty_malformed_duplicate_nm(self):
        for output in ('', 'nonsense', '0000 T fork\n0001 T fork\n'):
            with self.subTest(output=output), patch('libc_surface.subprocess.run',
                                                     return_value=subprocess.CompletedProcess([], 0, output, '')):
                self.cli('--write', ok=False)

    def test_stripped_not_missing(self):
        result = subprocess.CompletedProcess([], 0, '', 'nm: bsh: no symbols\n')
        with patch('libc_surface.subprocess.run', return_value=result):
            self.cli()
        result.stderr = 'nm: failure\nnm: bsh: no symbols\n'
        with patch('libc_surface.subprocess.run', return_value=result):
            self.cli(ok=False)


class TestReceipt(Fixture):
    def test_one_line_dynamic_count(self):
        self.manifest.unlink()
        for extra in (False, True):
            if extra:
                self.replace(surface.LIBC + '/stubs.rs', '    madvise,', '    extra_api, madvise,')
            receipt = self.cli('--write')
            actual = len(json.loads(self.manifest.read_bytes())['rows'])
            self.assertEqual(actual, len(json.loads(self.baseline)['rows']) + (2 if extra else 0))
            self.assertEqual(receipt, json.dumps(dict(schema='berry.libc-surface.v1', rows=actual)) + '\n')
            self.assertEqual(self.cli(), receipt)


if __name__ == '__main__':
    unittest.main()
