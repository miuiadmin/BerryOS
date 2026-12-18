#!/usr/bin/env python3
"""Attach verified raw editions by draft ID. Never replace assets or publish here."""
import argparse
import json
from pathlib import Path
import runpy
import subprocess

from release_assets import digest

REPO = 'miuiadmin/BerryOS'
VERIFY = runpy.run_path(str(Path(__file__).with_name('verify-release-set.py')))['verify']


def api(endpoint):
    return json.loads(subprocess.check_output(['gh', 'api', f'repos/{REPO}/{endpoint}']))


def upload(rid, path):
    # 只按核验过的数字 ID 上传。文件名已经由 verify-release-set 精确限定。
    url = f'https://uploads.github.com/repos/{REPO}/releases/{rid}/assets?name={path.name}'
    subprocess.run(['gh', 'api', '--method', 'POST', url, '--input', str(path),
                    '-H', 'Content-Type: application/octet-stream', '--silent'], check=True)


def pending(release, rid, tag, expected):
    if (release.get('id') != rid or release.get('tag_name') != tag or
            release.get('draft') is not True or release.get('prerelease') is not True):
        raise ValueError('expected the same draft prerelease')
    remaining = set(expected)
    for asset in release['assets']:
        name = asset['name']
        if (name not in remaining or asset.get('state') != 'uploaded' or
                (asset.get('size'), asset.get('digest')) != expected[name]):
            raise ValueError(f'unexpected, incomplete or mismatched asset: {name}')
        remaining.remove(name)
    return remaining


def attach(directory, tag, commit, run_id, rid):
    if type(rid) is not int or rid <= 0:
        raise ValueError('expected a positive draft ID')
    report = VERIFY(directory, tag, commit, run_id)
    expected = {p.name: (p.stat().st_size, 'sha256:' + digest(p)) for p in directory.iterdir()}

    def inspect():
        if api('commits/' + tag)['sha'] != commit:
            raise ValueError('tag moved')
        return pending(api(f'releases/{rid}'), rid, tag, expected)

    # 断点重跑只补缺件；已有同名异物不删不覆盖。每次写之前重查状态。
    for name in sorted(expected):
        if name in inspect():
            upload(rid, directory / name)
    if inspect():
        raise ValueError('incomplete draft after upload')
    return dict(report, draft_id=rid, verified_assets=len(expected))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    parser.add_argument('--draft-id', type=int, required=True)
    for key in ('tag', 'commit', 'run-id'):
        parser.add_argument('--' + key, required=True)
    args = parser.parse_args()
    try:
        print(json.dumps(attach(args.directory, args.tag, args.commit, args.run_id, args.draft_id), sort_keys=True))
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f'draft verification: {error}\n')
