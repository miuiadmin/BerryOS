#!/usr/bin/env python3
"""Release naming, integrity and compatibility contract."""
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

from release_assets import EDITIONS, RECORD, digest, editions_for, public_names, resolve, stage


VERIFY = Path(__file__).with_name('verify-release-set.py')
verify = runpy.run_path(str(VERIFY))['verify']


# Keep exercising the first five-edition catalog (21 assets, before FAT16).
FIRST_FIVE = '0.2.1-beta.16'
ASSET_COUNT = sum(len(files) + 1 for _, _, _, files in editions_for(FIRST_FIVE).values()) + 1
# One record plus the four-edition catalog's files (releases before the fifth disk).
OLD_ASSET_COUNT = sum(len(files) + 1 for v, (_, _, _, files) in EDITIONS.items() if v != 'x86-headless') + 1


class EditionTest(unittest.TestCase):
    def test_catalog_is_gated_by_release_version(self):
        # Historical releases (beta.10..15) carry four editions and must verify
        # as complete; the fifth disk attaches from v0.2.1-beta.16 on.
        self.assertEqual(list(editions_for('v0.2.1-beta.15')), ['full', 'shell', 'diagnostic', 'preview'])
        self.assertEqual(list(editions_for('v0.2.1-beta.16')), list(EDITIONS))
        self.assertEqual(list(editions_for('0.2.2-beta.1')), list(EDITIONS))
        for bad in ('v1.0.0', 'v0.2.1', 'v0.2.1-beta.01', '', None, '0.2.1-rc.1'):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                editions_for(bad)
        old = {name for k in editions_for('v0.2.1-beta.15') for names, sums in [public_names(k, '0.2.1-beta.15')]
               for name in (*names.values(), sums)}
        self.assertEqual(len(old), OLD_ASSET_COUNT)

    def test_historical_four_edition_release_verifies_complete(self):
        version = '0.2.1-beta.15'
        tag = 'v' + version
        dest = self.root / 'old-assets'
        record = json.loads((self.root / 'bundle-shell' / RECORD).read_text())
        record.update(version=version, ref='refs/tags/' + tag)
        dest.mkdir()
        for variant in editions_for(tag):
            _, _, _, files = EDITIONS[variant]
            names, sums = public_names(variant, version)
            for old, new in names.items():
                (dest / new).write_bytes(json.dumps(record).encode() if old == RECORD else files[old].encode())
            (dest / sums).write_text(''.join(f'{digest(dest / n)}  {n}\n' for n in names.values()))
        self.assertEqual(len(list(dest.iterdir())), OLD_ASSET_COUNT)
        result = verify(dest, tag, 'a' * 40, '42')
        self.assertEqual(sorted(result['images']), sorted(
            n for k in editions_for(tag) for names, _ in [public_names(k, version)] for n in names.values() if n.endswith('.img')))
        with self.assertRaisesRegex(ValueError, 'not published'):
            verify(dest, tag, 'a' * 40, '42', edition='x86-headless')
        with self.assertRaisesRegex(ValueError, 'not published'):
            verify(self.root / 'old-assets', tag, 'a' * 40, '42', edition='x86-headless')

    def test_downloader_selector_refuses_ambiguous_core(self):
        import download_edition as dl
        self.assertEqual(dl.resolve('core@arm64'), 'shell')
        self.assertEqual(dl.resolve('core@x86_64'), 'x86-headless')
        self.assertEqual(dl.resolve('diagnostics'), 'diagnostic')
        self.assertEqual(dl.resolve('desktop@arm64'), 'full')
        with self.assertRaisesRegex(ValueError, 'ambiguous edition \'core\': use core@arm64 or core@x86_64'):
            dl.resolve('core')
        with self.assertRaisesRegex(ValueError, 'unknown edition'):
            dl.resolve('nosuch')

    def test_x86_pure_shell_public_receipt_is_bound_to_the_disk(self):
        # The release ships the v15 evidence under public names next to the disk;
        # the downloaded disk must re-verify it (and the release commit when given).
        import local_editions
        fixture = Path(__file__).with_name('fixtures') / 'x86-headless-product'
        receipt = json.loads((fixture / 'receipt.json').read_text(encoding='utf-8'))
        names, _ = public_names('x86-headless', receipt['identity']['semver'])
        version = receipt['identity']['semver']
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            image = folder / names['berryos-x86-headless.img']
            image.write_bytes(b'opaque disk bytes: the structural check runs before this hook')
            self.assertFalse(local_editions.verify_public_receipt(image, version))
            (folder / names['x86-headless-receipt.json']).write_bytes((fixture / 'receipt.json').read_bytes())
            with self.assertRaises(ValueError):
                local_editions.verify_public_receipt(image, version)  # evidence pair incomplete
            (folder / names['x86-headless-boot.log']).write_bytes(
                bytes.fromhex((fixture / 'console.log.hex').read_text(encoding='utf-8').strip()))
            with self.assertRaisesRegex(ValueError, 'image digest drift'):
                local_editions.verify_public_receipt(image, version)  # the disk is bound too
            self.assertTrue(local_editions.verify_public_receipt(image, version, bind_disk=False))
            self.assertTrue(local_editions.verify_public_receipt(image, version, receipt['commit'], bind_disk=False))
            with self.assertRaises(ValueError):
                local_editions.verify_public_receipt(image, version, 'b' * 40, bind_disk=False)
            (folder / names['x86-headless-boot.log']).write_bytes(
                (folder / names['x86-headless-boot.log']).read_bytes() + b'panic\r\n')
            with self.assertRaises(ValueError):
                local_editions.verify_public_receipt(image, version, receipt['commit'], bind_disk=False)

    def test_x86_pure_shell_is_a_core_edition(self):
        # The x86 pure-Shell product disk is the x86_64 peer of the ARM64 core
        # edition: same `core` edition name, guest ISA in the public stem.
        names, sums = public_names('x86-headless', self.version)
        self.assertEqual(EDITIONS['x86-headless'][1:3], ('core', 'x86_64'))
        self.assertEqual(EDITIONS['shell'][1:3], ('core', 'arm64'))
        self.assertEqual(names['berryos-x86-headless.img'], f'berryos-{self.version}-core-x86_64.img')
        self.assertEqual(sums, f'berryos-{self.version}-core-x86_64.sha256')
        self.assertEqual(ASSET_COUNT, 21)

    def test_main_push_build_record_is_valid_only_for_sealed_bundles(self):
        from release_assets import _validate_build_record
        record = dict(schema=1, commit='a' * 40, version=self.version,
                      ref='refs/heads/main', event='push',
                      repository='miuiadmin/BerryOS', run_id='42')
        self.assertEqual(_validate_build_record(record, allow_main=True)['ref'], 'refs/heads/main')
        with self.assertRaisesRegex(ValueError, 'invalid build record ref/event'):
            _validate_build_record(record)  # publication paths stay tag-only
        with self.assertRaisesRegex(ValueError, 'invalid build record ref/event'):
            _validate_build_record(dict(record, ref='refs/heads/feature'), allow_main=True)
        with self.assertRaisesRegex(ValueError, 'invalid build record ref/event'):
            _validate_build_record(dict(record, event='pull_request'), allow_main=True)

    def test_record_ref_is_a_string_and_version_is_not_a_tag(self):
        from release_assets import _validate_build_record
        record = json.loads((self.root / 'bundle-image' / RECORD).read_bytes())
        for internal in (True, False):
            for bad in ([], {}, True, None, 1):
                with self.subTest(internal=internal, ref=bad), self.assertRaisesRegex(ValueError, 'ref/event'):
                    _validate_build_record(dict(record, ref=bad), allow_main=internal)
            with self.assertRaisesRegex(ValueError, 'invalid build record version'):
                _validate_build_record(dict(record, version=self.tag, ref='refs/tags/v' + self.tag),
                                       allow_main=internal)

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.dest = self.root / 'public-assets'
        self.version = FIRST_FIVE
        self.tag = 'v' + self.version
        record = json.dumps(dict(repository='miuiadmin/BerryOS', version=self.version,
                                 ref='refs/tags/' + self.tag, event='push', schema=1,
                                 run_id='42', commit='a' * 40)).encode()
        for key, _, _, files in editions_for(self.version).values():
            directory = self.root / ('bundle-' + key)
            directory.mkdir()
            for name in files:
                (directory / name).write_bytes(name.encode())
            (directory / RECORD).write_bytes(record)
            self.sign(directory)

    def sign(self, directory):
        lines = [f'{hashlib.sha256(f.read_bytes()).hexdigest()}  {f.name}\n'
                 for f in directory.iterdir() if f.name != 'SHA256SUMS.txt']
        (directory / 'SHA256SUMS.txt').write_text(''.join(lines))

    def test_draft_upload_resume_and_refusal(self):
        import attach_draft as draft
        from unittest.mock import patch
        stage(self.root, self.dest, self.tag)
        rel = dict(id=9, tag_name=self.tag, draft=True, prerelease=True, assets=[])
        tag = {'sha': 'a' * 40}
        endpoints = {'commits/' + self.tag: tag, 'releases/9': rel}

        def upload(rid, path):
            self.assertEqual(rid, 9)
            rel['assets'].append(dict(name=path.name, size=path.stat().st_size,
                                      digest='sha256:' + digest(path), state='uploaded'))

        def attach():
            return draft.attach(self.dest, self.tag, 'a' * 40, '42', 9)

        with patch.object(draft, 'api', side_effect=endpoints.__getitem__), \
                patch.object(draft, 'upload', side_effect=upload) as send:
            for field, bad in [('draft', False), ('prerelease', False), ('id', 10), ('tag_name', 'v0.0.1')]:
                with patch.dict(rel, {field: bad}), self.assertRaises(ValueError):
                    attach()
            with patch.dict(tag, sha='b' * 40), self.assertRaises(ValueError):
                attach()
            send.assert_not_called()
            self.assertEqual(attach()['verified_assets'], ASSET_COUNT)
            rel['assets'].pop()
            attach()
            attach()
            self.assertEqual(send.call_count, ASSET_COUNT + 1)  # full set + the resumed re-upload
            for field, bad in [('digest', None), ('digest', 'sha256:' + '0' * 64),
                               ('state', 'starter'), ('size', -1), ('name', 'extra.vdi')]:
                with patch.dict(rel['assets'][0], {field: bad}), self.assertRaises(ValueError):
                    attach()
            rel['assets'].append(rel['assets'][0])
            with self.assertRaises(ValueError):
                attach()
            self.assertEqual(send.call_count, ASSET_COUNT + 1)
            rel['assets'].clear()
            send.side_effect = lambda *_: rel.update(draft=False)
            with self.assertRaises(ValueError):
                attach()
            self.assertEqual(send.call_count, ASSET_COUNT + 2)

    def test_exact_names_and_contents(self):
        stage(self.root, self.dest, self.tag)
        self.assertEqual(len(list(self.dest.iterdir())), ASSET_COUNT)
        self.assertEqual({f.name for f in self.dest.glob('*.img')}, {
            f'berryos-{self.version}-{suffix}.img' for suffix in
            ['desktop-arm64', 'core-arm64', 'core-preview-x86_64', 'diagnostics-x86_64', 'core-x86_64']})
        for variant, (key, _, _, _) in EDITIONS.items():
            names, sums = resolve(self.dest, variant)
            for old, new in names.items():
                self.assertEqual((self.dest / new).read_bytes(), (self.root / ('bundle-' + key) / old).read_bytes())
            lines = (self.dest / sums).read_text().splitlines()
            self.assertEqual(lines, [digest(self.dest / f) + '  ' + f for f in names.values()])
        with self.assertRaises(ValueError):
            stage(self.root, self.dest, self.tag)

    def test_individual_edition_does_not_downgrade_complete_set(self):
        stage(self.root, self.dest, self.tag)
        for key in EDITIONS:
            names, sums = public_names(key, self.version)
            folder = self.root / key
            folder.mkdir()
            for f in [*names.values(), sums]:
                (folder / f).write_bytes((self.dest / f).read_bytes())
            result = verify(folder, self.tag, 'a' * 40, '42', edition=key)
            self.assertEqual(result['schema'], 'berry.release-edition.v1')
            self.assertEqual(len(result['images']), 1)
            with self.assertRaises(ValueError):
                verify(folder, self.tag, 'a' * 40, '42')
            with self.assertRaises(ValueError):
                verify(self.dest, self.tag, 'a' * 40, '42', edition=key)

    def test_record_ambiguity_stops_before_api_lookup_or_disk_transfer(self):
        import build_download_site as site
        import download_edition as dl
        from unittest.mock import patch
        stage(self.root, self.dest, self.tag)
        release = dict(tag_name=self.tag, draft=False, prerelease=True, published_at='2026-12-30T00:00:00Z',
                       assets=[dict(name=f.name) for f in self.dest.iterdir()])
        record = (self.dest / RECORD).read_text()
        # Rightmost value is valid: ordinary json.loads would accept it.
        duplicate = '{"run_id":"777",' + record[1:]
        endpoints = {'/releases/tags/' + self.tag: release,
                     '/commits/refs/tags/' + self.tag: {'sha': 'a' * 40}}
        def only_record(folder, name, metadata, tag):
            self.assertEqual(name, RECORD)
            (folder / name).write_text(duplicate)
        with patch.object(dl, 'api', side_effect=endpoints.__getitem__), \
                patch.object(dl, 'fetch', only_record), \
                patch.object(site, 'api', side_effect=endpoints.__getitem__), \
                patch.object(site, 'releases', return_value=[release]), \
                patch.object(site, 'fetch', only_record):
            with self.assertRaisesRegex(ValueError, 'duplicate JSON key'):
                dl.download('diagnostics', self.tag, self.root / 'downloads')
            with self.assertRaisesRegex(ValueError, 'duplicate JSON key'):
                site.render(self.root / 'site')
        self.assertFalse((self.root / 'site').exists())
        self.assertEqual(list((self.root / 'downloads').iterdir()), [])

    def test_download_without_network(self):
        import io
        import download_edition as dl
        from unittest.mock import patch
        stage(self.root, self.dest, self.tag)
        files = {p.name: p.read_bytes() for p in self.dest.iterdir()}
        fixture_path = self.root / 'diagnostic-fixture.img'
        LocalEditionTest()._diagnostic_fixture(fixture_path)
        names, sums = public_names('diagnostic', self.version)
        img = next(n for n in names.values() if n.endswith('.img'))
        files[img] = fixture_path.read_bytes()
        checksum_lines = files[sums].decode().splitlines()
        files[sums] = ('\n'.join(
            (hashlib.sha256(files[img]).hexdigest() + '  ' + img) if line.endswith('  ' + img) else line
            for line in checksum_lines
        ) + '\n').encode()
        release = dict(tag_name=self.tag, draft=False, prerelease=True, published_at='2026-12-30T00:00:00Z', assets=[
            dict(name=n, size=len(data), digest='sha256:' + hashlib.sha256(data).hexdigest(),
                 state='uploaded', browser_download_url=dl.DOWNLOAD + self.tag + '/' + n)
            for n, data in files.items()])
        run = dict(id=42, repository={'full_name': dl.REPO}, status='completed', conclusion='success',
                   head_branch=self.tag, head_sha='a' * 40, event='push', path='.github/workflows/release.yml')
        endpoints = {'/releases/tags/' + self.tag: release, '/commits/refs/tags/' + self.tag: {'sha': 'a' * 40},
                     '/actions/runs/42': run}
        out = self.root / 'downloads'
        def get(url):
            return io.BytesIO(files[url.rsplit('/', 1)[-1]])
        with patch.object(dl, 'api', side_effect=endpoints.__getitem__), patch.object(dl, 'get', side_effect=get):
            for field, wrong in [('draft', True), ('prerelease', 1), ('published_at', None)]:
                with patch.dict(release, {field: wrong}), self.assertRaisesRegex(ValueError, 'prerelease'):
                    dl.download('diagnostics', self.tag, out)
                self.assertFalse(out.exists())
            for bad in (42.0, '42', True):
                with patch.dict(run, {'id': bad}), self.assertRaisesRegex(ValueError, 'workflow'):
                    dl.download('diagnostics', self.tag, out)
                self.assertEqual(list(out.iterdir()), [])
            run['conclusion'] = 'failure'
            with self.assertRaisesRegex(ValueError, 'workflow'):
                dl.download('diagnostics', self.tag, out)
            run['conclusion'] = 'success'
            names, sums = public_names('diagnostic', self.version)
            img = next(n for n in names.values() if n.endswith('.img'))
            original = files[img]
            for bad in (original[:-1], original + b'!', b'!' * len(original)):
                files[img] = bad
                with self.assertRaises(ValueError):
                    dl.download('diagnostics', self.tag, out)
                self.assertEqual(list(out.iterdir()), [])
            files[img] = original
            with patch.object(dl, 'tag_commit', side_effect=['a' * 40, 'b' * 40]), \
                    self.assertRaisesRegex(ValueError, 'tag changed'):
                dl.download('diagnostics', self.tag, out)
            self.assertEqual(list(out.iterdir()), [])
            path = dl.download('diagnostics', self.tag, out)
            self.assertEqual(path.read_bytes(), original)
            self.assertEqual({p.name for p in path.parent.iterdir()}, {*names.values(), sums})
            with self.assertRaisesRegex(ValueError, 'already exists'):
                dl.download('diagnostics', self.tag, out)
            with self.assertRaisesRegex(ValueError, 'tag'):
                dl.download('diagnostics', '../bad', out)

    def test_real_consumer_cli(self):
        stage(self.root, self.dest, self.tag)
        command = [sys.executable, '-B', VERIFY, self.dest, '--tag', self.tag,
                   '--commit', 'a' * 40, '--run-id', '42']
        result = json.loads(subprocess.check_output(command))
        self.assertEqual(result['images'], {p.name: digest(p) for p in self.dest.glob('*.img')})
        (self.dest / 'unrelated.vdi').touch()
        failure = subprocess.run(command, capture_output=True)
        self.assertEqual((failure.returncode, failure.stdout), (1, b''))

    def test_release_verifier_treats_diagnostic_raw_as_opaque(self):
        stage(self.root, self.dest, self.tag)
        names, sums = public_names('diagnostic', self.version)
        image = next(name for name in names.values() if name.endswith('.img'))
        path = self.dest / image
        path.write_bytes(b'\x00\xffraw-fixture\x00')
        manifest = self.dest / sums
        lines = manifest.read_text().splitlines()
        manifest.write_text('\n'.join(
            (digest(path) + '  ' + image) if line.endswith('  ' + image) else line
            for line in lines
        ) + '\n')
        result = verify(self.dest, self.tag, 'a' * 40, '42')
        self.assertEqual(result['images'][image], digest(path))
        path.write_bytes(b'changed')
        with self.assertRaisesRegex(ValueError, 'checksum mismatch'):
            verify(self.dest, self.tag, 'a' * 40, '42')

    def test_expected_identity_is_not_self_asserted(self):
        stage(self.root, self.dest, self.tag)
        for tag, sha, run in [(self.tag, 'b' * 40, '42'), (self.tag, 'a' * 40, '43'),
                              ('v1.0.0', 'a' * 40, '42'), ('v0.2.1-beta.9', 'a' * 40, '42')]:
            with self.subTest(tag=tag, sha=sha, run=run), self.assertRaises(ValueError):
                verify(self.dest, tag, sha, run)

    def test_duplicate_build_record_key_is_rejected_after_resigning(self):
        stage(self.root, self.dest, self.tag)
        record = self.dest / RECORD
        original = record.read_text()
        duplicate = original.replace(
            '"commit": "' + 'a' * 40 + '"',
            '"commit": "' + 'b' * 40 + '", "commit": "' + 'a' * 40 + '"',
        )
        record.write_text(duplicate)
        for variant in editions_for(self.tag):
            _, sums = public_names(variant, self.version)
            path = self.dest / sums
            lines = path.read_text().splitlines()
            path.write_text('\n'.join(
                (digest(record) + '  ' + RECORD) if line.endswith('  ' + RECORD) else line
                for line in lines
            ) + '\n')
        with self.assertRaisesRegex(ValueError, 'duplicate JSON key'):
            verify(self.dest, self.tag, 'a' * 40, '42')

    def test_stage_rejects_boolean_build_record_schema(self):
        for variant, (key, _, _, _) in EDITIONS.items():
            source = self.root / ('bundle-' + key)
            record = source / RECORD
            data = json.loads(record.read_text())
            data['schema'] = True
            record.write_text(json.dumps(data))
            self.sign(source)
        with self.assertRaisesRegex(ValueError, 'build record schema'):
            stage(self.root, self.dest, self.tag)
        self.assertFalse(self.dest.exists())

    def test_edition_members_cannot_be_exchanged_or_omitted(self):
        stage(self.root, self.dest, self.tag)
        for variant in EDITIONS:
            names, sums = public_names(variant, self.version)
            path = self.dest / sums
            original = path.read_text()
            lines = original.splitlines(keepends=True)
            for bad in (lines[:-1], lines + lines[:1], [lines[0].replace('  ', '  ../')] + lines[1:],
                        lines[:-1] + [('0' * 64) + '  build-record.json\n']):
                path.write_text(''.join(bad))
                with self.assertRaises(ValueError):
                    verify(self.dest, self.tag, 'a' * 40, '42')
            path.write_text(original)
            disk = self.dest / next(n for n in names.values() if n.endswith('.img'))
            data = disk.read_bytes()
            disk.write_bytes(b'wrong')
            with self.assertRaisesRegex(ValueError, 'checksum mismatch'):
                verify(self.dest, self.tag, 'a' * 40, '42')
            disk.write_bytes(data)

    def test_reject_symlink_even_if_content_matches(self):
        stage(self.root, self.dest, self.tag)
        disk = next(self.dest.glob('*.img'))
        other = self.root / 'copy'
        disk.rename(other)
        try:
            disk.symlink_to(other)
        except OSError as error:
            self.skipTest(str(error))
        with self.assertRaisesRegex(ValueError, 'regular file'):
            verify(self.dest, self.tag, 'a' * 40, '42')

    def test_stage_rejects_non_catalog_files_in_each_source_bundle(self):
        for key, _, _, _ in editions_for(self.version).values():
            extra = self.root / ('bundle-' + key) / 'converted.vdi'
            extra.touch()
            with self.subTest(bundle=key), self.assertRaisesRegex(ValueError, 'unexpected bundle members'):
                stage(self.root, self.dest, self.tag)
            extra.unlink()
            self.assertFalse(self.dest.exists())

    def test_stage_rejects_symlinked_arm_bundle(self):
        original = self.root / 'bundle-shell'
        real = self.root / 'other'
        original.rename(real)
        try:
            original.symlink_to(real, target_is_directory=True)
        except OSError as error:
            self.skipTest(str(error))
        with self.assertRaisesRegex(ValueError, 'unexpected bundle members'):
            stage(self.root, self.dest, self.tag)
        self.assertFalse(self.dest.exists())

    def test_reject_corrupt_disk(self):
        (self.root / 'bundle-shell/berryos-shell.img').write_bytes(b'changed')
        with self.assertRaisesRegex(ValueError, 'checksum mismatch'):
            stage(self.root, self.dest, self.tag)
        self.assertFalse(self.dest.exists())

    def test_reject_different_record_even_if_resigned(self):
        folder = self.root / 'bundle-x86'
        (folder / RECORD).write_bytes(b'{}')
        self.sign(folder)
        with self.assertRaisesRegex(ValueError, 'inconsistent'):
            stage(self.root, self.dest, self.tag)
        self.assertFalse(self.dest.exists())

    def test_no_mixed_names(self):
        stage(self.root, self.dest, self.tag)
        (self.dest / 'berryos-shell.img').touch()
        with self.assertRaisesRegex(ValueError, 'mixed'):
            resolve(self.dest, 'shell')

    def test_tag_must_match(self):
        with self.assertRaisesRegex(ValueError, 'disagree'):
            stage(self.root, self.dest, 'v0.2.1-beta.17')
        with self.assertRaises(ValueError):
            stage(self.root, self.dest, 'v1.0.0')
        self.assertFalse(self.dest.exists())

    def test_no_untrusted_paths(self):
        for bad in ['../1.0.0', 'v1.0.0', '1.0.0/abc', '1.0.0\n', '', None]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                public_names('full', bad)
        path = self.root / 'bundle-image/SHA256SUMS.txt'
        path.write_text(path.read_text() + 'a' * 64 + '  ../bad\n')
        with self.assertRaisesRegex(ValueError, 'bad checksum'):
            stage(self.root, self.dest, self.tag)

    def test_missing_or_duplicate(self):
        path = self.root / 'bundle-image/SHA256SUMS.txt'
        lines = path.read_text().splitlines(keepends=True)
        for changed in (lines[:-1], lines + lines[:1]):
            path.write_text(''.join(changed))
            with self.assertRaises(ValueError):
                stage(self.root, self.dest, self.tag)
            self.assertFalse(self.dest.exists())


class LocalEditionTest(unittest.TestCase):
    def _diagnostic_fixture(self, path, machine=0x8664):
        from mkfat import build_volume_puts
        efi = bytearray(158)
        efi[:2] = b'MZ'
        efi[60:64] = (64).to_bytes(4, 'little')
        efi[64:68] = b'PE\0\0'
        efi[68:70] = machine.to_bytes(2, 'little')
        efi[84:86] = (70).to_bytes(2, 'little')
        efi[88:90] = b'\x0b\x02'
        efi[156:158] = (10).to_bytes(2, 'little')
        volume, _ = build_volume_puts([
            (b'/EFI/BOOT/BOOTX64.EFI', bytes(efi)),
            (b'/VOLPROOF.TXT', b'BerryOS x86 EFI volume v1\n'),
        ], vol_sectors=32)
        path.write_bytes(volume)
        return bytes(efi)

    def test_diagnostic_fat_volume_and_efi_structure(self):
        from image_arch import efi_machine
        from local_editions import inspect, export_identity
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'berryos-0.2.1-beta.10-diagnostics-x86_64.img'
            efi = self._diagnostic_fixture(path)
            files = inspect(path, 'diagnostic', '0.2.1-beta.10')
            self.assertEqual(files['/VOLPROOF.TXT'], b'BerryOS x86 EFI volume v1\n')
            efi_machine(files['/EFI/BOOT/BOOTX64.EFI'], 0x8664, '/EFI/BOOT/BOOTX64.EFI')
            self.assertEqual(export_identity(path, '0.2.1-beta.10'),
                             ('berryos-0.2.1-beta.10-diagnostics-x86_64', 'x86_64'))
            bad = bytearray(path.read_bytes())
            bad[510:512] = b'\0\0'
            path.write_bytes(bad)
            with self.assertRaises(Exception):
                inspect(path, 'diagnostic', '0.2.1-beta.10')
            self._diagnostic_fixture(path, machine=0xAA64)
            with self.assertRaises(Exception):
                inspect(path, 'diagnostic', '0.2.1-beta.10')

    def test_architecture_and_version_are_from_download(self):
        from imgledger import LedgerError
        from local_editions import export_identity, image_name
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as tmp:
            for variant, (_, _, arch, _) in EDITIONS.items():
                path = Path(tmp) / image_name(variant, '0.2.1-beta.10')
                path.touch()
                with patch('local_editions.inspect') as check:
                    self.assertEqual(export_identity(path, '1.2.3'), (path.stem, arch))
                    check.assert_called_once_with(path, variant, '0.2.1-beta.10', None)
                with self.assertRaises((ValueError, LedgerError)):
                    export_identity(path, '1.2.3')

    def test_unknown_disks_do_not_inherit_arm_templates(self):
        from local_editions import export_identity
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'custom.img'
            path.touch()
            self.assertEqual(export_identity(path, '1.2.3'), ('custom', 'unknown'))

    def test_no_overwrite_or_partial_output(self):
        from local_editions import stage_local
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            dest = root / 'images'
            with self.assertRaises(ValueError):
                stage_local(root, dest, '1.0.0')
            self.assertFalse(dest.exists())
            dest.mkdir()
            (dest / 'keep.img').write_bytes(b'keep')
            with self.assertRaisesRegex(ValueError, 'already exists'):
                stage_local(root, dest, '1.0.0')
            self.assertEqual((dest / 'keep.img').read_bytes(), b'keep')


if __name__ == '__main__':
    unittest.main()
