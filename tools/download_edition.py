#!/usr/bin/env python3
"""Download one verified public BerryOS edition. No token or guest execution.

The selector is `edition` or `edition@arch`: `core` exists for two
architectures (ARM64 `core@arm64`, x86_64 pure Shell `core@x86_64`), so the bare
name is refused as ambiguous; every other edition has one architecture."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile
import tomllib
from urllib.request import Request, urlopen

from local_editions import inspect
from imgledger import LedgerError
from mkapp import Reject
from release_assets import EDITIONS, RECORD, public_names, read_tag_record

TOOLS = Path(__file__).resolve().parent
REPO = 'miuiadmin/BerryOS'
API = 'https://api.github.com/repos/' + REPO
DOWNLOAD = 'https://github.com/' + REPO + '/releases/download/'
VARIANTS = {f"{edition}@{arch}": variant for variant, (_, edition, arch, _) in EDITIONS.items()}


def resolve(selector):
    """`edition@arch` (always) or a bare `edition` when it names exactly one variant."""
    if selector in VARIANTS:
        return VARIANTS[selector]
    bare = [v for v, (_, edition, _, _) in EDITIONS.items() if edition == selector]
    if len(bare) == 1:
        return bare[0]
    if len(bare) > 1:
        raise ValueError(f"ambiguous edition {selector!r}: use " + " or ".join(
            sorted(f"{selector}@{EDITIONS[v][2]}" for v in bare)))
    raise ValueError(f"unknown edition {selector!r}")
verify = runpy.run_path(str(TOOLS / 'verify-release-set.py'))['verify']


def get(url):
    return urlopen(Request(url, headers={'User-Agent': 'BerryOS-edition-downloader'}), timeout=90)


def api(path):
    with get(API + path) as response:
        result = json.loads(response.read(4 * 1024 * 1024))
    if not isinstance(result, dict):
        raise ValueError('unexpected GitHub API result')
    return result


def asset_url(name, metadata, tag):
    size = metadata.get('size')
    cap = 65536 if name == RECORD or name.endswith('.sha256') else 256 * 1024**2
    url = DOWNLOAD + tag + '/' + name
    if (type(size) is not int or not 0 < size <= cap or metadata.get('state') != 'uploaded'
            or metadata.get('browser_download_url') != url
            or not re.fullmatch('sha256:[0-9a-f]{64}', metadata.get('digest') or '')):
        raise ValueError(f'invalid GitHub asset metadata: {name}')
    return url, size


def fetch(folder, name, metadata, tag):
    url, size = asset_url(name, metadata, tag)
    sha = hashlib.sha256()
    remaining = size
    with get(url) as response, (folder / name).open('xb') as dest:
        while chunk := response.read(min(1024 * 1024, remaining + 1)):
            remaining -= len(chunk)
            if remaining < 0:
                raise ValueError(f'oversized download: {name}')
            dest.write(chunk)
            sha.update(chunk)
    if remaining or 'sha256:' + sha.hexdigest() != metadata['digest']:
        raise ValueError(f'truncated download or incorrect SHA-256: {name}')


def published_beta(release, tag):
    if (not isinstance(release, dict) or release.get('tag_name') != tag
            or release.get('draft') is not False or release.get('prerelease') is not True
            or not isinstance(release.get('published_at'), str) or not release['published_at'].strip()):
        raise ValueError('expected the requested published prerelease')


def tag_commit(tag, request):
    # A branch of the same name is not a release. Resolve annotated tags to
    # the actual commit, not to the object SHA or a moving target_commitish.
    identity = request('/commits/refs/tags/' + tag)
    commit = identity.get('sha') if isinstance(identity, dict) else None
    if not isinstance(commit, str) or not re.fullmatch('[0-9a-f]{40}', commit):
        raise ValueError('invalid tag commit')
    return commit


def check_identity(tag, commit, run_id, *, request=None):
    if not isinstance(run_id, str) or not re.fullmatch('[1-9][0-9]{0,19}', run_id):
        raise ValueError('invalid release run ID')
    if not isinstance(commit, str) or not re.fullmatch('[0-9a-f]{40}', commit):
        raise ValueError('invalid tag commit')
    run = (request or api)('/actions/runs/' + run_id)
    expected = {'id': int(run_id), 'event': 'push', 'head_branch': tag, 'head_sha': commit,
                'path': '.github/workflows/release.yml', 'status': 'completed', 'conclusion': 'success'}
    if (not isinstance(run, dict) or type(run.get('id')) is not int
            or not isinstance(run.get('repository'), dict) or run['repository'].get('full_name') != REPO
            or any(run.get(k) != v for k, v in expected.items())):
        raise ValueError('release workflow has not succeeded for the requested tag and commit')


def download(edition, tag, output):
    if not re.fullmatch(r'v0\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)-beta\.[1-9][0-9]*', tag):
        raise ValueError('expected a v0.x.y-beta.N tag')
    key = resolve(edition)
    names, sums = public_names(key, tag[1:])
    image = next(n for n in names.values() if n.endswith('.img'))
    dest = output / image[:-4]
    if dest.exists() or dest.is_symlink():
        raise ValueError(f'already exists: {dest}; choose another output directory')
    release = api('/releases/tags/' + tag)
    published_beta(release, tag)
    assets = {a['name']: a for a in release['assets']}
    required = set(names.values()) | {sums}
    if len(assets) != len(release['assets']) or not required <= assets.keys():
        raise ValueError('edition unavailable, incomplete or duplicated; use beta.10 or newer')
    commit = tag_commit(tag, api)
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        folder = Path(tmp) / 'assets'
        folder.mkdir()
        fetch(folder, RECORD, assets[RECORD], tag)
        run_id = read_tag_record(folder / RECORD, tag, commit)['run_id']
        check_identity(tag, commit, run_id)
        for name in sorted(required - {RECORD}, key=lambda n: n == image):
            print('Downloading', name, file=sys.stderr, flush=True)
            fetch(folder, name, assets[name], tag)
        result = verify(folder, tag, commit, run_id, edition=key)
        inspect(folder / image, key, tag[1:], commit)
        if key in ('full', 'shell'):
            checks = [('imgledger.py', 'verify', folder / image, folder / (image[:-4] + '.manifest.txt')),
                      ('verify-image-bundle.py', folder, '--layout', 'release', '--variant', key,
                       '--commit', commit, '--run-id', run_id, '--ref', 'refs/tags/' + tag,
                       '--event', 'push', '--require-boot-version', '--require-arch', 'aarch64',
                       '--require-variant-stamp')]
        elif key == 'preview':
            checks = [('verify-x86-mini.py', folder, '--require-storage', '--release-record', folder / RECORD)]
        else:
            checks = []
        for tool, *args in checks:
            subprocess.run([sys.executable, TOOLS / tool, *args], check=True, stdout=sys.stderr)
        if tag_commit(tag, api) != commit:
            raise ValueError('release tag changed during download')
        if dest.exists() or dest.is_symlink():
            raise ValueError('destination already exists')
        folder.rename(dest)
    print('Verified SHA-256:', result['images'][image], file=sys.stderr)
    return dest / image


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('edition', help='edition[@arch]: ' + ', '.join(sorted(VARIANTS))
                     + ' (a bare name is accepted when it names one disk)')
    cli.add_argument('--tag', help='default: release tag matching this checkout')
    cli.add_argument('--output', type=Path, default=Path('out/downloads'))
    args = cli.parse_args()
    try:
        tag = args.tag or 'v' + tomllib.loads((TOOLS.parent / 'Cargo.toml').read_text())['workspace']['package']['version']
        print(download(args.edition, tag, args.output))
    except (ValueError, OSError, KeyError, TypeError, subprocess.CalledProcessError, LedgerError, Reject) as e:
        cli.exit(1, f'download: {e}\n')
