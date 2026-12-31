#!/usr/bin/env python3
"""Check a complete versioned release directory against an independently selected tag run."""
import argparse
import json
from pathlib import Path
import re
import sys

from release_assets import (MAX_RECORD_BYTES, RECORD, digest, editions_for, load_json,
                            public_names, regular, verify_bundle_manifest)


def verify(directory, tag, commit, run_id, *, edition=None):
    if (not isinstance(tag, str)
            or not re.fullmatch(r'v0\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)-beta\.[1-9][0-9]*', tag)):
        raise ValueError('expected a v0.x.y-beta.N tag')
    if (not isinstance(commit, str) or not re.fullmatch(r'[0-9a-f]{40}', commit)
            or not isinstance(run_id, str) or not re.fullmatch(r'[1-9][0-9]*', run_id)):
        raise ValueError('expected a full commit and decimal tag run ID')
    if directory.is_symlink() or not directory.is_dir():
        raise ValueError('expected a release directory')
    catalog = editions_for(tag)
    if edition is not None and edition not in catalog:
        raise ValueError('unknown edition, or not published in this release')
    variants = catalog if edition is None else (edition,)
    bundles = {v: public_names(v, tag[1:]) for v in variants}
    expected = {name for names, sums in bundles.values() for name in (*names.values(), sums)}
    if {p.name for p in directory.iterdir()} != expected:
        raise ValueError('missing, mixed or unexpected release assets')
    build = regular(directory / RECORD)
    if build.stat().st_size > 65536:
        raise ValueError('oversized build record')
    record = load_json(build, max_bytes=MAX_RECORD_BYTES)
    identity = {'schema': 1, 'repository': 'miuiadmin/BerryOS', 'version': tag[1:], 'event': 'push',
                'ref': 'refs/tags/' + tag, 'commit': commit, 'run_id': run_id}
    if not isinstance(record, dict) or type(record.get('schema')) is not int or record != identity:
        raise ValueError('release identity mismatch')
    hashes = {}
    for names, sums in bundles.values():
        manifest = regular(directory / sums)
        if manifest.stat().st_size > 65536:
            raise ValueError('oversized checksum manifest')
        remaining = set(names.values())
        for line in manifest.read_text(encoding='ascii').splitlines():
            m = re.fullmatch(r'([0-9a-f]{64})  ([A-Za-z0-9._-]+)', line)
            if not m or m[2] not in remaining:
                raise ValueError(f'invalid checksum entry in {sums}')
            name = m[2]
            remaining.remove(name)
            if name not in hashes:
                hashes[name] = digest(directory / name)
            if hashes[name] != m[1]:
                raise ValueError(f'checksum mismatch: {name}')
        if remaining:
            raise ValueError(f'incomplete checksum list: {sums}')
        verify_bundle_manifest(directory, names, hashes)
    schema = 'berry.release-set.v1' if edition is None else 'berry.release-edition.v1'
    return {'schema': schema, 'tag': tag, 'commit': commit, 'run_id': run_id,
            'images': {name: h for name, h in hashes.items() if name.endswith('.img')}}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    for key in ('tag', 'commit', 'run-id'):
        parser.add_argument('--' + key, required=True)
    args = parser.parse_args()
    try:
        print(json.dumps(verify(args.directory, args.tag, args.commit, args.run_id), sort_keys=True))
    except (ValueError, OSError) as error:
        sys.exit(f'release set: {error}')
