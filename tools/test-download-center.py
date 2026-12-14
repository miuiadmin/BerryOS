#!/usr/bin/env python3
"""Offline checks for the public Pages build. No GitHub credentials needed."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import build_download_site as site
from release_assets import EDITIONS, RECORD, public_names


class SiteTests(unittest.TestCase):
    tag = 'v0.2.1-beta.10'
    commit = 'a' * 40

    def release(self, tag):
        files = {n for k in EDITIONS for names, sums in [public_names(k, tag[1:])]
                 for n in (*names.values(), sums)}
        return dict(tag_name=tag, draft=False, assets=[dict(name=n) for n in sorted(files)])

    def test_numeric_order_not_api_or_lexical_order(self):
        old = self.release('v0.2.1-beta.9')
        current = self.release(self.tag)
        draft = dict(self.release('v0.2.1-beta.12'), draft=True)
        self.assertEqual(site.latest([old, draft, current, old]), current)
        new = self.release('v0.2.2-beta.1')
        self.assertEqual(site.latest([new, current]), new)
        with self.assertRaises(ValueError):
            site.latest([old, draft])

    def test_check_tag_run(self):
        run = dict(repository=dict(full_name=site.REPO), head_branch=self.tag, event='push',
                   id=42, status='completed', conclusion='success', head_sha=self.commit,
                   path='.github/workflows/release.yml')
        with patch.object(site, 'api', return_value=run):
            site.verify_run(self.tag, self.commit, '42')
        for field, wrong in [('head_branch', 'main'), ('head_sha', 'b' * 40), ('id', 44),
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

    def test_only_static_files_published(self):
        def fixture(folder, name, *_):
            (folder / name).write_text(json.dumps({'run_id': '42'}) if name == RECORD else 'never publish')
        with tempfile.TemporaryDirectory() as tmp, patch.object(site, 'api', return_value={'sha': self.commit}), \
                patch.object(site, 'releases', return_value=[self.release(self.tag)]), \
                patch.object(site, 'verify_run'), patch.object(site, 'fetch', side_effect=fixture), \
                patch.object(site, 'build', return_value='<html></html>'):
            output = Path(tmp) / 'site'
            site.render(output)
            self.assertEqual({p.name for p in output.iterdir()}, {'index.html', 'release.json'})
            with self.assertRaisesRegex(ValueError, 'new site directory'):
                site.render(output)


if __name__ == '__main__':
    unittest.main()
