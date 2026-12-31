#!/usr/bin/env python3
"""Build the public site only from a complete, successful, versioned tag run."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile

import release_notes
from download_center import build
from download_edition import REPO, fetch
from release_assets import RECORD, editions_for, public_names, read_tag_record

NOTES_DIR = Path(__file__).resolve().parent.parent / 'releases' / 'notes'


def api(endpoint):
    return json.loads(subprocess.check_output(['gh', 'api', 'repos/' + REPO + endpoint]))


def latest(releases):
    eligible = {}
    for rel in releases:
        if rel.get('draft') is not False:
            continue
        match = re.fullmatch(r'v0\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)-beta\.([1-9][0-9]*)', rel['tag_name'])
        if match:
            number = tuple(map(int, match.groups()))
            if number >= (2, 1, 10):
                eligible[number] = rel
    if not eligible:
        raise ValueError('no supported public release')
    return eligible[max(eligible)]


def releases():
    for page in range(1, 101):
        batch = api(f'/releases?per_page=100&page={page}')
        yield from batch
        if len(batch) < 100:
            return
    raise ValueError('too many release pages')


def verify_run(tag, commit, run_id):
    if not re.fullmatch('[0-9a-f]{40}', commit) or not re.fullmatch('[1-9][0-9]{0,19}', run_id):
        raise ValueError('bad release identity')
    run = api('/actions/runs/' + run_id)
    expected = dict(id=int(run_id), event='push', path='.github/workflows/release.yml',
                    head_branch=tag, head_sha=commit, conclusion='success', status='completed')
    if run['repository']['full_name'] != REPO or any(run.get(k) != v for k, v in expected.items()):
        raise ValueError('not a successful release workflow for this tag')


def notes_html(tag):
    path = NOTES_DIR / f'{tag}.md'
    if not path.is_file():
        raise ValueError(f'missing release notes: {path}')
    issues = release_notes.check_file(path)
    if issues:
        raise ValueError('release notes fail check: ' + '; '.join(issues))
    return release_notes.render_site_html(path.read_text(encoding='utf-8'))


def catalog(release):
    """The public catalog is versioned and distinct from the Actions bundles."""
    tag = release['tag_name']
    assets = {a['name']: a for a in release['assets']}
    expected = {name for k in editions_for(tag) for names, sums in [public_names(k, tag[1:])]
                for name in (*names.values(), sums)}
    if len(assets) != len(release['assets']) or assets.keys() != expected:
        raise ValueError('incomplete or unexpected assets: ' + tag)
    return assets


def render(output):
    release = latest(releases())
    tag = release['tag_name']
    commit = api('/commits/' + tag)['sha']
    assets = catalog(release)
    if output.exists() or output.is_symlink():
        raise ValueError('use a new site directory')
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        fetch(folder, RECORD, assets[RECORD], tag)
        record = read_tag_record(folder / RECORD, tag, commit)
        run_id = record['run_id']
        verify_run(tag, commit, run_id)
        for name in sorted(assets.keys() - {RECORD}):
            fetch(folder, name, assets[name], tag)
        html = build(folder, tag, commit, run_id, notes_html=notes_html(tag))
    if latest(releases())['tag_name'] != tag or api('/commits/' + tag)['sha'] != commit:
        raise ValueError('release changed while building the site')
    # Never upload the source checkout, a raw disk, a workflow log or a secret.
    output.mkdir(parents=True)
    (output / 'index.html').write_text(html, encoding='utf-8')
    (output / 'release.json').write_text(json.dumps(record, indent=2) + '\n', encoding='utf-8')
    print(f'Verified {tag} at {commit}, run {run_id}, {len(assets)} assets')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    render(parser.parse_args().output)
