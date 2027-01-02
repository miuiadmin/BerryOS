#!/usr/bin/env python3
"""Read public release metadata for one committed BerryOS beta. No tag or release writes."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile

import build_download_site as site
from download_edition import REPO, asset_url, fetch, published_beta, tag_commit
from release_assets import RECORD, read_tag_record, version_key
from ver_inventory import inventory, resolve_revision


def inspect(commit, version):
    version_key(version)
    tag = 'v' + version
    releases = list(site.releases())
    latest_rel = site.latest_opt(releases)
    latest = latest_rel['tag_name'] if latest_rel else None
    result = dict(schema='berry.beta-status.v1', tag=tag, commit=commit, latest_public=latest,
                  state='UNTAGGED', verified_payloads=False)
    matches = [r for r in releases if r['tag_name'] == tag]
    if len(matches) > 1:
        raise ValueError(f'ambiguous Release for {tag}')
    refs = site.api('/git/matching-refs/tags/' + tag)
    if not isinstance(refs, list):
        raise ValueError('invalid GitHub tag list')
    if not any(ref['ref'] == 'refs/tags/' + tag for ref in refs):
        if matches and matches[0]['draft'] is not True:
            raise ValueError('public Release without a tag')
        return result
    # Resolve the fully qualified tag (an annotated tag's object SHA is not
    # the commit, and target_commitish may simply be the moving branch main).
    tagged = tag_commit(tag, site.api)
    if tagged != commit:
        return dict(result, state='OTHER_COMMIT', tag_commit=tagged)
    if not matches:
        return dict(result, state='TAG_ONLY')
    release = matches[0]
    if release['draft'] is True:
        return dict(result, state='DRAFT')
    published_beta(release, tag)
    assets = site.catalog(release)
    for name, metadata in assets.items():
        asset_url(name, metadata, tag)
    # Only fetch the small record, not a disk. The byte-level gates remain
    # verify-release-set.py and the separate deployed-site readback.
    with tempfile.TemporaryDirectory(prefix='berry-beta-status-') as tmp:
        fetch(Path(tmp), RECORD, assets[RECORD], tag)
        run_id = read_tag_record(Path(tmp) / RECORD, tag, commit)['run_id']
    site.verify_run(tag, commit, run_id)
    return dict(result, state='PUBLIC_METADATA', run_id=run_id, asset_count=len(assets),
                published_at=release['published_at'], url=release['html_url'])


def self_test():
    from unittest.mock import patch
    from release_assets import editions_for, public_names
    from download_edition import DOWNLOAD

    version = '0.2.1-beta.19'
    tag, commit = 'v' + version, 'b' * 40
    names = {n for variant in editions_for(version) for files, sums in [public_names(variant, version)]
             for n in (*files.values(), sums)}
    assets = [dict(name=n, size=40, state='uploaded', digest='sha256:' + 'a' * 64,
                   browser_download_url=DOWNLOAD + tag + '/' + n) for n in names]
    public = dict(tag_name=tag, draft=False, prerelease=True, assets=assets,
                  published_at='2026-12-30T00:00:00Z', html_url='https://example.org')
    refs = [dict(ref='refs/tags/' + tag + '0')]
    releases = []
    run = dict(id=123, status='completed', conclusion='success', repository=dict(full_name=REPO),
               event='push', path='.github/workflows/release.yml', head_branch=tag, head_sha=commit)
    record = dict(schema=1, repository=REPO, version=version, event='push', ref='refs/tags/' + tag,
                  commit=commit, run_id='123')
    api = {'/git/matching-refs/tags/' + tag: refs, '/commits/refs/tags/' + tag: {'sha': commit},
           '/actions/runs/123': run}

    def record_only(folder, name, metadata, expected_tag):
        assert name == RECORD and expected_tag == tag
        (folder / name).write_text(json.dumps(record))

    def rejected():
        try:
            inspect(commit, version)
        except ValueError:
            return
        raise AssertionError('false publication accepted')

    with patch.object(site, 'api', side_effect=api.__getitem__), patch.object(site, 'releases', return_value=releases), \
            patch(__name__ + '.fetch', record_only):
        assert inspect(commit, version)['state'] == 'UNTAGGED'
        refs.append(dict(ref='refs/tags/' + tag))
        assert inspect(commit, version)['state'] == 'TAG_ONLY'
        releases.append(dict(public, draft=True))
        assert inspect(commit, version)['state'] == 'DRAFT'
        releases[0] = public
        assert inspect('c' * 40, version)['state'] == 'OTHER_COMMIT'
        report = inspect(commit, version)
        assert report['state'] == 'PUBLIC_METADATA' and report['asset_count'] == 23 and not report['verified_payloads']
        for bad in (dict(prerelease=False), dict(published_at=None), dict(assets=assets[:-1]),
                    dict(assets=assets + [assets[0]]), dict(assets=[dict(assets[0], digest='')] + assets[1:])):
            releases[0] = dict(public, **bad)
            rejected()
        releases[0] = public
        for data, key, value in ((run, 'head_branch', 'main'), (run, 'conclusion', 'skipped'),
                                 (record, 'ref', 'refs/heads/main'), (record, 'commit', 'd' * 40)):
            with patch.dict(data, {key: value}):
                rejected()
        # The last occurrence must not silently repair a duplicate field.
        original = json.dumps(record)
        for raw in ('{"schema":false,' + original[1:], original + ' ' * 65536,
                    'null', '[]', json.dumps(dict(record, run_id=True))):
            def malformed(folder, name, metadata, expected_tag):
                assert name == RECORD
                (folder / name).write_text(raw)
            with patch(__name__ + '.fetch', malformed):
                rejected()
    # Single-source supported-release predicate: older / non-beta / draft tags
    # are ineligible, and an older-only public catalog must report
    # latest_public=None rather than crash (regression for the weak v0.* guard).
    assert site.latest_opt([]) is None
    assert site.latest_opt([{'tag_name': 'v0.2.1-beta.9', 'draft': False}]) is None
    assert site.latest_opt([{'tag_name': 'v0.1.0', 'draft': False}]) is None
    assert site.latest_opt([{'tag_name': 'v0.2.1-beta.11', 'draft': True}]) is None
    assert site.latest_opt([{'tag_name': 'v0.2.1-beta.10', 'draft': False}])['tag_name'] == 'v0.2.1-beta.10'
    assert site.latest_opt([{'tag_name': 'v0.2.1-beta.9', 'draft': False},
                            {'tag_name': 'v0.2.1-beta.11', 'draft': False}])['tag_name'] == 'v0.2.1-beta.11'
    try:
        site.latest([{'tag_name': 'v0.2.1-beta.9', 'draft': False}])
        raise AssertionError('latest accepted an unsupported beta')
    except ValueError:
        pass
    older_api = {'/git/matching-refs/tags/' + tag: []}
    for older in ('v0.2.1-beta.9', 'v0.1.0'):
        with patch.object(site, 'api', side_effect=older_api.__getitem__), \
                patch.object(site, 'releases', return_value=[dict(tag_name=older, draft=False)]):
            report = inspect(commit, version)
            assert report['state'] == 'UNTAGGED' and report['latest_public'] is None
    print('beta-status: five states, fourteen publication mutations, and older-release latest_public regressions passed')


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--self-test', action='store_true')
    cli.add_argument('--revision', default='HEAD')
    cli.add_argument('--require-public', action='store_true', help='exit 1 unless public metadata matches the commit')
    args = cli.parse_args()
    if args.self_test:
        self_test()
    else:
        try:
            sha = resolve_revision(args.revision)
            report = inspect(sha, inventory(sha)['system_version'])
            print(json.dumps(report, sort_keys=True))
            if args.require_public and report['state'] != 'PUBLIC_METADATA':
                cli.exit(1)
        except (OSError, TypeError, KeyError, ValueError, subprocess.CalledProcessError) as exc:
            cli.exit(2, f'beta-status: {exc}\n')
