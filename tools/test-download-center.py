#!/usr/bin/env python3
"""Offline checks for the public Pages build. No GitHub credentials needed."""
import hashlib
from html.parser import HTMLParser
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import build_download_site as site
import check_download_site as pages
import download_center
from download_edition import DOWNLOAD
import release_notes
from release_assets import RECORD, editions_for, public_names


class Cards(HTMLParser):
    """Read real anchors; a filename in a script or release note is no link."""
    def __init__(self):
        super().__init__()
        self.rows = []
        self.row = None

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == 'article' and 'data-variant' in attrs:
            assert self.row is None and 'hidden' not in attrs
            self.row = (attrs['data-variant'], attrs['data-arch'], [])
            self.rows.append(self.row)
        if tag == 'a' and self.row is not None:
            self.row[-1].append((attrs.get('class'), attrs['href']))

    def handle_endtag(self, tag):
        if tag == 'article':
            self.row = None


class SiteTests(unittest.TestCase):
    tag = 'v0.2.1-beta.10'
    commit = 'a' * 40

    def release(self, tag):
        files = {n for k in editions_for(tag) for names, sums in [public_names(k, tag[1:])]
                 for n in (*names.values(), sums)}
        return dict(tag_name=tag, draft=False, prerelease=True, published_at='2026-12-30T00:00:00Z',
                    assets=[dict(name=n) for n in sorted(files)])

    def test_numeric_order_not_api_or_lexical_order(self):
        old = self.release('v0.2.1-beta.9')
        current = self.release(self.tag)
        draft = dict(self.release('v0.2.1-beta.12'), draft=True)
        self.assertEqual(site.latest([old, draft, current, old]), current)
        new = self.release('v0.2.2-beta.1')
        self.assertEqual(site.latest([new, current]), new)
        with self.assertRaises(ValueError):
            site.latest([old, draft])

    def test_disks_are_keyed_by_variant_with_both_cores(self):
        # Two editions share the `core` name across architectures; an
        # edition-keyed config silently replaced the ARM64 Core by the x86_64 one.
        plan = download_center.disk_plan('v0.2.1-beta.16')
        self.assertEqual(list(plan), ['full', 'shell', 'diagnostic', 'preview', 'x86-headless'])
        self.assertEqual([(plan[k]['edition'], plan[k]['arch']) for k in ('shell', 'x86-headless')],
                         [('core', 'arm64'), ('core', 'x86_64')])
        self.assertEqual(plan['x86-headless']['file'], 'berryos-0.2.1-beta.16-core-x86_64.img')
        self.assertEqual(list(download_center.disk_plan('v0.2.1-beta.15')), ['full', 'shell', 'diagnostic', 'preview'])
        template = (Path(download_center.TOOLS) / 'download-center.html').read_text(encoding='utf-8')
        self.assertIn("BerryDisk.profile(d.edition,mib)", template)
        self.assertNotIn("['desktop','core']", template)

    def test_every_guest_has_static_system_and_checksum_links(self):
        for beta in (10, 15, 16, 17, 18, 23):
            tag = f'v0.2.1-beta.{beta}'
            url = DOWNLOAD + tag + '/'
            with self.subTest(tag=tag), tempfile.TemporaryDirectory() as tmp:
                folder = Path(tmp)
                expected, images = [], {}
                for key, arch, edition in [('full', 'arm64', 'desktop'), ('shell', 'arm64', 'core'),
                                           ('x86-headless', 'x86_64', 'core'), ('preview', 'x86_64', 'core-preview'),
                                           ('diagnostic', 'x86_64', 'diagnostics')]:
                    if key == 'x86-headless' and beta < 16:
                        continue
                    stem = f'berryos-{tag[1:]}-{edition}-{arch}'
                    links = [('cta', url + stem + '.img'), (None, url + stem + '.sha256')]
                    if key == 'x86-headless' and beta >= 18:
                        links.append(('data-disk', url + stem + '.data.img'))
                    expected.append((key, arch, links))
                    (folder / (stem + '.img')).write_bytes(b'fixture')
                    images[stem + '.img'] = 'b' * 64
                with patch.object(download_center, 'VERIFY', return_value={'images': images}), \
                        patch.object(download_center, 'inspect') as inspect:
                    html = download_center.build(folder, tag, self.commit, '42')
                parser = Cards()
                parser.feed(html)
                self.assertEqual(parser.rows, expected)
                self.assertEqual(len(inspect.call_args_list), len(expected))
                for call in inspect.call_args_list:
                    self.assertEqual(call.args[2:], (tag[1:], self.commit))

    def test_missing_or_mislabeled_cards_fail_before_publication(self):
        tag = 'v0.2.1-beta.23'
        plan = download_center.disk_plan(tag)
        for wrong in ('preview', 'diagnostic', 'x86-headless'):
            labels = dict(download_center.CARDS)
            labels[plan[wrong]['edition']] = labels.pop(wrong)
            with patch.object(download_center, 'CARDS', labels), self.assertRaisesRegex(ValueError, 'inventory'):
                download_center.render_cards(tag, plan, '')
        del plan['x86-headless']
        with self.assertRaisesRegex(ValueError, 'inventory'):
            download_center.render_cards(tag, plan, '')

    def test_check_tag_run(self):
        run = dict(repository=dict(full_name=site.REPO), head_branch=self.tag, event='push',
                   id=42, status='completed', conclusion='success', head_sha=self.commit,
                   path='.github/workflows/release.yml')
        with patch.object(site, 'api', return_value=run):
            site.verify_run(self.tag, self.commit, '42')
        for field, wrong in [('head_branch', 'main'), ('head_sha', 'b' * 40), ('id', 44), ('id', 42.0),
                             ('repository', None), ('repository', {'full_name': 'other/other'}),
                             ('conclusion', 'failure'), ('path', 'other.yml'), ('event', 'pull_request')]:
            with patch.object(site, 'api', return_value={**run, field: wrong}), self.assertRaises(ValueError):
                site.verify_run(self.tag, self.commit, '42')

    def test_incomplete_latest_never_deploys_old_release(self):
        latest = self.release('v0.2.1-beta.11')
        latest['assets'].pop()
        with tempfile.TemporaryDirectory() as tmp, patch.object(site, 'api', return_value={'sha': self.commit}), \
                patch.object(site, 'releases', return_value=[self.release(self.tag), latest]):
            output = Path(tmp) / 'site'
            with self.assertRaisesRegex(ValueError, 'incomplete'):
                site.render(output)
            self.assertFalse(output.exists())

    def test_publication_rechecks_stable_identity_not_download_counts(self):
        row = dict(id=7, state='uploaded', size=4, digest='sha256:' + 'b' * 64,
                   browser_download_url='https://example.org/a', download_count=1)
        snapshot = site.asset_identity({'disk': row})
        for name in row:
            changed = site.asset_identity({'disk': dict(row, **{name: 'changed'})})
            self.assertEqual(snapshot == changed, name == 'download_count')

    def test_notes_html_renders_english_first_and_rejects_bad_notes(self):
        with tempfile.TemporaryDirectory() as temp:
            notes = Path(temp)
            (notes / 'v0.2.1-beta.99.md').write_text(release_notes.template('0.2.1-beta.99'),
                                                     encoding='utf-8')
            with patch.object(site, 'NOTES_DIR', notes):
                html = site.notes_html('v0.2.1-beta.99')
            self.assertIn('<h3>Highlights</h3>', html)
            self.assertIn('<h3>版本亮点</h3>', html)
            self.assertLess(html.find('lang="en"'), html.find('lang="zh-CN"'))
            self.assertNotIn('内部工程', html)
            self.assertNotIn('releases/download', html)
            with patch.object(site, 'NOTES_DIR', notes):
                with self.assertRaisesRegex(ValueError, 'release notes fail check'):
                    (notes / 'v0.2.1-beta.99.md').write_text('# bad\n', encoding='utf-8')
                    site.notes_html('v0.2.1-beta.99')
                with self.assertRaisesRegex(ValueError, 'missing release notes'):
                    site.notes_html('v0.2.1-beta.98')
            page = (Path(site.__file__).resolve().parent / 'download-center.html').read_text(encoding='utf-8')
            self.assertIn('@@NOTES@@', page)
            self.assertIn('@@NOTES_ATTR@@', page)
            self.assertIn('#notes .notes-zh', page)

    def test_build_embeds_notes_or_hides_section(self):
        tag, commit = 'v0.2.1-beta.17', 'a' * 40
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            images = {}
            for variant in editions_for(tag):
                files, _ = public_names(variant, tag[1:])
                image = next(n for n in files.values() if n.endswith('.img'))
                (folder / image).write_bytes(b'x')
                images[image] = 'a' * 64
            notes = '<div class="notes notes-en" lang="en"><h2>t</h2></div>'
            with patch.object(download_center, 'VERIFY', return_value={'images': images}), \
                    patch.object(download_center, 'inspect'):
                shown = download_center.build(folder, tag, commit, '42', notes_html=notes)
                self.assertIn(notes, shown)
                self.assertIn('aria-label="版本特性 / Release notes">', shown)
                self.assertNotIn('@@', shown)
                hidden = download_center.build(folder, tag, commit, '42')
                self.assertIn('aria-label="版本特性 / Release notes" hidden>', hidden)
                self.assertNotIn('@@', hidden)

    def test_only_static_files_published(self):
        record = dict(schema=1, repository=site.REPO, version=self.tag[1:],
                      ref='refs/tags/' + self.tag, commit=self.commit, event='push', run_id='42')
        def fixture(folder, name, *_):
            (folder / name).write_text(json.dumps(record) if name == RECORD else 'never publish')
        with tempfile.TemporaryDirectory() as tmp, patch.object(site, 'api', return_value={'sha': self.commit}) as request, \
                patch.object(site, 'releases', return_value=[self.release(self.tag)]), \
                patch.object(site, 'verify_run'), patch.object(site, 'fetch', side_effect=fixture), \
                patch.object(site, 'notes_html', return_value='<div class="notes notes-en" lang="en">ok</div>') as notes, \
                patch.object(site, 'build', return_value='<html></html>') as build:
            output = Path(tmp) / 'site'
            site.render(output)
            self.assertEqual([call.args for call in request.call_args_list], [('/commits/refs/tags/' + self.tag,)] * 2)
            self.assertEqual({p.name for p in output.iterdir()}, {'index.html', 'release.json'})
            self.assertEqual(json.loads((output / 'release.json').read_bytes()), record)
            self.assertIn('notes_html', build.call_args.kwargs)
            self.assertEqual(build.call_args.kwargs['notes_html'],
                             '<div class="notes notes-en" lang="en">ok</div>')
            notes.assert_called_once_with(self.tag)
            with self.assertRaisesRegex(ValueError, 'new site directory'):
                site.render(output)
            for field, value in [('draft', True), ('prerelease', False), ('published_at', None), ('id', 3)]:
                old = self.release(self.tag)
                new = dict(old, **{field: value})
                with patch.object(site, 'releases', side_effect=[[old], [new]]), self.assertRaises(ValueError):
                    site.render(Path(tmp) / 'replaced')
                self.assertFalse((Path(tmp) / 'replaced').exists())


class ReadbackTests(unittest.TestCase):
    url = 'https://example.org/BerryOS'
    expected = dict(version='0.2.1-beta.12', commit='a' * 40, run_id='42')
    html = b'<html>verified</html>'
    digest = hashlib.sha256(html).hexdigest()

    @patch.object(pages.time, 'sleep')
    @patch.object(pages, 'fetch')
    def test_eventual_publication(self, fetch, sleep):
        fetch.side_effect = [TimeoutError('timeout'), b'not json', b'{}',
                             json.dumps(self.expected).encode(), self.html]
        pages.check(self.url, self.expected, self.digest)
        self.assertEqual(sleep.call_count, 3)
        paths = [call.args[0].split('?')[0] for call in fetch.call_args_list]
        self.assertEqual(paths, [self.url + '/release.json'] * 4 + [self.url + '/'])

    @patch.object(pages.time, 'sleep')
    @patch.object(pages, 'fetch')
    @patch('builtins.print')
    def test_stale_deployment_fails(self, _print, fetch, sleep):
        for field, wrong in [('version', '0.2.1-beta.11'), ('commit', 'b' * 40), ('run_id', '41')]:
            fetch.return_value = json.dumps({**self.expected, field: wrong}).encode()
            with self.assertRaisesRegex(ValueError, 'release mismatch'):
                pages.check(self.url + '/', self.expected, self.digest)
        fetch.side_effect = [json.dumps(self.expected).encode(), b'old homepage'] * 8
        with self.assertRaisesRegex(ValueError, 'homepage digest mismatch'):
            pages.check(self.url, self.expected, self.digest)
        self.assertEqual(sleep.call_count, 4 * 7)


if __name__ == '__main__':
    unittest.main()
