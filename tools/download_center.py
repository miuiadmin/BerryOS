#!/usr/bin/env python3
"""Generate a self-contained edition picker from a verified public release set."""
import argparse
import base64
import json
from pathlib import Path
import runpy

from release_assets import editions_for, public_names
from local_editions import inspect

TOOLS = Path(__file__).resolve().parent
VERIFY = runpy.run_path(str(TOOLS / 'verify-release-set.py'))['verify']


def disk_plan(tag):
    """One row per public variant, keyed by variant: two editions share the
    `core` name across architectures (ARM64 shell, x86_64 pure Shell), so an
    edition-only key would silently drop one of them."""
    plan = {}
    for variant, (_, edition, arch, _) in editions_for(tag).items():
        files, sums = public_names(variant, tag[1:] if tag.startswith('v') else tag)
        plan[variant] = dict(edition=edition, arch=arch, file=next(n for n in files.values() if n.endswith('.img')), sums=sums)
    return plan


def build(folder, tag, commit, run_id, screenshot=None, notes_html=''):
    receipt = VERIFY(folder, tag, commit, run_id)
    data = {}
    for variant, row in disk_plan(tag).items():
        image = row['file']
        inspect(folder / image, variant, tag[1:])
        data[variant] = dict(row, bytes=(folder / image).stat().st_size, sha=receipt['images'][image])
    logo = (TOOLS / 'berry/web/berry-logo.svg').read_bytes()
    preview = ''
    if screenshot is None:
        reference = TOOLS / 'download-preview/desktop.png'
        proof = json.loads(reference.with_name('receipt.json').read_text())
        if proof['raw_sha256'] == data['full']['sha']:
            screenshot = reference
    if screenshot:
        png = screenshot.read_bytes()
        proof = json.loads(screenshot.with_name('receipt.json').read_text())
        import hashlib
        if (not png.startswith(b'\x89PNG\r\n\x1a\n') or len(png) > 2_000_000
                or proof['raw_sha256'] != data['full']['sha']
                or proof['screenshots'][screenshot.name] != hashlib.sha256(png).hexdigest()):
            raise ValueError('screenshot does not match the tested Desktop disk')
        preview = 'data:image/png;base64,' + base64.b64encode(png).decode()
    template = (TOOLS / 'download-center.html').read_text(encoding='utf-8')
    writer = (TOOLS / 'browser-disk.js').read_text(encoding='utf-8')
    template = template.replace('@@DISK_WRITER@@', writer)
    config = dict(tag=tag, commit=commit, run=run_id, disks=data)
    return (template.replace('@@CONFIG@@', json.dumps(config, sort_keys=True))
            .replace('@@NOTES@@', notes_html)
            .replace('@@NOTES_ATTR@@', '' if notes_html else ' hidden')
            .replace('@@LOGO@@', base64.b64encode(logo).decode()).replace('@@SCREEN@@', preview))


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('folder', type=Path)
    for arg in ('tag', 'commit', 'run-id'):
        cli.add_argument('--' + arg, required=True)
    cli.add_argument('--screenshot', type=Path)
    cli.add_argument('--output', type=Path, required=True)
    args = cli.parse_args()
    html = build(args.folder, args.tag, args.commit, args.run_id, args.screenshot)
    with args.output.open('x', encoding='utf-8') as stream:
        stream.write(html)
    print(args.output)
