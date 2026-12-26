#!/usr/bin/env python3
"""Offline checks for the same-SHA mainline job gate. No GitHub credentials needed."""
import contextlib
import re
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import mainline_gate as gate

SHA = 'e' * 40


def run(path, run_id, conclusion='success', status='completed', branch='main',
        event='push', sha=SHA, repo=gate.REPO):
    return dict(id=run_id, path=path, head_branch=branch, head_sha=sha, event=event,
                status=status, conclusion=conclusion,
                repository=dict(full_name=repo),
                html_url=f'https://example.invalid/actions/runs/{run_id}')


def jobs(*entries):
    rows = [dict(name=name, status=status, conclusion=conclusion,
                 html_url=f'https://example.invalid/jobs/{index}')
            for index, (name, status, conclusion) in enumerate(entries)]
    return dict(total_count=len(rows), jobs=rows)


CI_PATH = '.github/workflows/public-ci.yml'
HOST_PATH = '.github/workflows/host-tests.yml'
CI_GREEN = [('ARM64 · build + boot smoke', 'completed', 'success'),
            ('x86_64 · build + boot smoke', 'completed', 'success'),
            ('Dependency policy', 'completed', 'success')]
HOST_GREEN = [('just test-host (ubuntu-24.04)', 'completed', 'success')]


def green_runs():
    return [run(CI_PATH, 11), run(HOST_PATH, 12),
            run('.github/workflows/release.yml', 13),
            run('.github/workflows/download-center.yml', 14, event='workflow_run',
                conclusion='skipped')]


class MainlineGateTest(unittest.TestCase):
    def gate(self, runs, jobs_by_id):
        def fake(path):
            route = path.split('?')[0]
            if route == '/actions/runs':
                assert path.startswith(f'/actions/runs?head_sha={SHA}'), path
                return dict(total_count=len(runs), workflow_runs=runs)
            match = re.fullmatch(r'/actions/runs/([0-9]+)/jobs', route)
            assert match, path
            return jobs_by_id[int(match.group(1))]

        with patch.object(gate, 'api', side_effect=fake):
            return gate.require_mainline(SHA)

    def test_all_four_jobs_green(self):
        rows = self.gate(green_runs(), {11: jobs(*CI_GREEN), 12: jobs(*HOST_GREEN)})
        self.assertEqual([(row['workflow'], row['job']) for row in rows],
                         list(gate.MAINLINE_JOBS))
        self.assertEqual([row['run_id'] for row in rows], [11, 11, 11, 12])
        self.assertTrue(all(row['job_url'] for row in rows))

    def test_four_jobs_are_pinned_and_unique(self):
        self.assertEqual(len(gate.MAINLINE_JOBS), 4)
        self.assertEqual(len(set(gate.MAINLINE_JOBS)), 4)

    def test_missing_host_tests_run(self):
        runs = [r for r in green_runs() if r['path'] != HOST_PATH]
        with self.assertRaisesRegex(ValueError, 'no main push run of ' + re.escape(HOST_PATH)):
            self.gate(runs, {11: jobs(*CI_GREEN)})

    def test_ci_workflow_failure(self):
        runs = [dict(r, conclusion='failure') if r['path'] == CI_PATH else r
                for r in green_runs()]
        with self.assertRaisesRegex(ValueError, 'public-ci.yml at e{12} is not green'):
            self.gate(runs, {11: jobs(*CI_GREEN), 12: jobs(*HOST_GREEN)})

    def test_run_still_in_progress(self):
        runs = [dict(r, status='in_progress', conclusion=None) if r['path'] == CI_PATH else r
                for r in green_runs()]
        with self.assertRaisesRegex(ValueError, 'in_progress/None'):
            self.gate(runs, {11: jobs(*CI_GREEN), 12: jobs(*HOST_GREEN)})

    def test_non_push_or_non_main_runs_do_not_count(self):
        for field, value in (('event', 'pull_request'), ('event', 'workflow_dispatch'),
                             ('head_branch', 'feature/x')):
            with self.subTest(field=field):
                runs = [dict(r, **{field: value}) if r['path'] == HOST_PATH else r
                        for r in green_runs()]
                with self.assertRaisesRegex(ValueError, 'no main push run'):
                    self.gate(runs, {11: jobs(*CI_GREEN), 12: jobs(*HOST_GREEN)})

    def test_foreign_repository_or_sha_do_not_count(self):
        for field, value in (('repository', {'full_name': 'fork/BerryOS'}),
                             ('head_sha', 'f' * 40)):
            with self.subTest(field=field):
                rows = green_runs()
                runs = [dict(r, **{field: value}) if r['path'] == HOST_PATH else r for r in rows]
                with self.assertRaisesRegex(ValueError, 'no main push run'):
                    self.gate(runs, {11: jobs(*CI_GREEN), 12: jobs(*HOST_GREEN)})

    def test_job_failure_and_skip_are_red(self):
        for conclusion in ('failure', 'skipped', 'cancelled'):
            with self.subTest(conclusion=conclusion):
                entries = [entry if entry[0] != 'Dependency policy'
                           else (entry[0], 'completed', conclusion) for entry in CI_GREEN]
                with self.assertRaisesRegex(ValueError, "'Dependency policy' in run 11 is completed/" + conclusion):
                    self.gate(green_runs(), {11: jobs(*entries), 12: jobs(*HOST_GREEN)})

    def test_job_absent_from_run(self):
        entries = [entry for entry in CI_GREEN if entry[0] != 'Dependency policy']
        with self.assertRaisesRegex(ValueError, "'Dependency policy' is absent from run 11"):
            self.gate(green_runs(), {11: jobs(*entries), 12: jobs(*HOST_GREEN)})

    def test_short_sha_is_rejected(self):
        with self.assertRaisesRegex(ValueError, 'full commit SHA'):
            gate.require_mainline('e' * 12)


class TagTest(unittest.TestCase):
    TAG = 'v0.2.1-beta.13'

    def notes_root(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        notes = root / 'releases' / 'notes' / f'{self.TAG}.md'
        notes.parent.mkdir(parents=True)
        import release_notes
        notes.write_text(release_notes.template(self.TAG[1:]), encoding='utf-8')
        return root, notes

    def test_gate_precedes_local_tag(self):
        import tag_beta
        root, _ = self.notes_root()
        with contextlib.chdir(root), \
                patch.object(subprocess, 'check_output', side_effect=[b'', SHA, b'', SHA]), \
                patch.object(subprocess, 'run') as cmd:
            cmd.side_effect = subprocess.CalledProcessError(1, 'gate')
            with self.assertRaises(subprocess.CalledProcessError):
                tag_beta.create(self.TAG, SHA)
            self.assertEqual(cmd.call_count, 1)
            self.assertEqual(cmd.call_args.args[0][-5:], ['--revision', SHA, '--expect-beta-tag', self.TAG,
                                                          '--require-mainline-jobs'])
            cmd.side_effect = None
            tag_beta.create(self.TAG, SHA)
            self.assertEqual(cmd.call_count, 3)
            cmd.assert_called_with(['git', 'tag', '--', self.TAG, SHA], check=True)

    def test_missing_or_invalid_notes_block_tag(self):
        import tag_beta
        root, notes = self.notes_root()
        with contextlib.chdir(root), \
                patch.object(subprocess, 'check_output', side_effect=[b'', SHA, b'', SHA]), \
                patch.object(subprocess, 'run') as cmd:
            notes.unlink()
            with self.assertRaisesRegex(ValueError, 'missing release notes'):
                tag_beta.create(self.TAG, SHA)
            notes.write_text('BerryOS 0.2.1-beta.13 发布说明\n', encoding='utf-8')
            with self.assertRaisesRegex(ValueError, 'release notes fail check'):
                tag_beta.create(self.TAG, SHA)
            self.assertEqual(cmd.call_count, 0)


class ResolveTest(unittest.TestCase):
    def test_full_sha_needs_no_git(self):
        self.assertEqual(gate.resolve(SHA), SHA)

    def test_revision_resolves_through_git(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            subprocess.run(['git', 'init', '-q', '.'], cwd=root, check=True,
                           stdout=subprocess.DEVNULL)
            subprocess.run(['git', '-c', 'user.name=t', '-c', 'user.email=t@t', '-c',
                           'commit.gpgsign=false', 'commit', '-qm', 'fixture',
                           '--allow-empty'], cwd=root, check=True, stdout=subprocess.DEVNULL)
            sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root,
                                          text=True).strip()
            with contextlib.chdir(root):
                self.assertEqual(gate.resolve('HEAD'), sha)
                with self.assertRaises(subprocess.CalledProcessError):
                    gate.resolve('no-such-ref')


if __name__ == '__main__':
    unittest.main()
