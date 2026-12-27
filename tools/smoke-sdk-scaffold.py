#!/usr/bin/env python3
"""Boot the unedited API v1 scaffold in a disposable, non-production ARM64 rootfs.

Run after just build. By default use its Rust mkapp; --berry tests the public
host CLI instead. Neither path needs a new privilege, GUI, or install service.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import tomllib

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
USER = ROOT / 'user'
TARGET = 'aarch64-unknown-linux-musl'
smoke = runpy.run_path(str(TOOLS / 'smoke-app-grants.py'))
require = smoke['require']


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def prepare(app, berry, *, gui=False):
    slug = app.name
    identity = slug.upper()
    host = smoke['command']('rustc', '--print', 'host-tuple')
    mkapp = TOOLS / 'mkapp/cargo-target' / host / 'release/mkapp'
    mkcpio = TOOLS / 'mkcpio/cargo-target' / host / 'release/mkcpio'

    def invoke(op, *args):
        if berry:
            cmd = [berry, '--json', 'app', 'pack' if op == 'build' else op]
        else:
            cmd = [mkapp, '--json'] + ([] if op == 'build' else ['--' + op])
        data = json.loads(subprocess.check_output([*cmd, *args], cwd=ROOT))
        require(data['tool'] == 'mkapp' and data['op'] == op and data['ok'] is True,
                f'bad {op} envelope')
        return data['result']

    # This directory is already empty and exactly two levels below user/.
    # Use its random name for an independently observable guest receipt.
    new_args = [app, '--id', identity]
    if gui:
        new_args.append('--gui')
    new = invoke('new', *new_args)
    expected_files = ['Cargo.toml', 'README.md', 'manifest.toml', 'src/main.rs']
    if gui:
        expected_files.append('views/main.bui')
        # 方向 7.6：官方 GUI 脚手架带内嵌 icon（无 icon 的包不进 launcher 列表）。
        expected_files.append('icons/icon.png')
    require(new['id'] == identity and sorted(new['files']) == sorted(expected_files),
            'scaffold file set')
    manifest = tomllib.loads((app / 'manifest.toml').read_text(encoding='utf-8'))
    require(manifest['app']['entry'] == 'bin/' + slug and manifest['app']['id'] == identity
            and manifest['capabilities'] == {'console': True},
            'unexpected scaffold identity or capabilities')
    if gui:
        # 方向 7.6：官方 GUI 脚手架声明内嵌 icon（无 icon 的包不进 launcher 列表）。
        require(manifest.get('ui') == {'label': identity, 'views': 'views/main.bui',
                                       'icon': 'icons/icon.byi'},
                'GUI [ui] declaration')
    else:
        require('ui' not in manifest, 'unexpected no-UI declaration')
    sources = {name: digest(app / name) for name in new['files']}
    env = dict(os.environ, CARGO_TARGET_DIR=str(app / 'target'), RUSTFLAGS='',
               CARGO_ENCODED_RUSTFLAGS='\x1f'.join([
                   '-C', f'linker={TOOLS / "berry-ld"}', '-C', 'linker-flavor=ld.lld',
                   '-C', 'link-arg=-zmax-page-size=4096']))
    subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=app, env=env, check=True)
    lock = digest(app / 'Cargo.lock')
    subprocess.run(['cargo', 'build', '--release', '--locked', '--offline', '--target', TARGET],
                   cwd=app, env=env, check=True)
    require(all(digest(app / name) == expected for name, expected in sources.items())
            and lock == digest(app / 'Cargo.lock'), 'generated source or lock changed')
    stage = app / 'stage'
    (stage / 'bin').mkdir(parents=True)
    if gui:
        (stage / 'views').mkdir(parents=True)
        (stage / 'icons').mkdir(parents=True)
    shutil.copyfile(app / 'manifest.toml', stage / 'manifest.toml')
    if gui:
        shutil.copyfile(app / 'views/main.bui', stage / 'views/main.bui')
        # The template declares icons/icon.byi; mkapp generates it from the
        # source PNG only when the staging tree carries the source icon.
        shutil.copyfile(app / 'icons/icon.png', stage / 'icons/icon.png')
    binary = stage / 'bin' / slug
    shutil.copyfile(app / 'target' / TARGET / 'release' / slug, binary)
    package = app / (identity + '.bap')
    built = invoke('build', package, stage)
    checked = invoke('check', package)
    require(built['id'] == identity and built['console'] is True and built['abi_revision'] == 1
            and (built.get('views') == 1 if gui else not {'fs', 'net', 'icons', 'views'}.intersection(built))
            and checked['digests'] == 'ok' and checked['bytes'] == built['bytes'] == package.stat().st_size,
            'unexpected packaged app')
    # There are ten slots. Substitute the non-UI test slot, not an approved ID.
    original = '"app/APPQUIET.bap" = "userbins/app/APPQUIET.bap"'
    member = f'app/{identity}.bap'
    source = (TOOLS / 'rootfs-manifest.toml').read_text(encoding='utf-8')
    require(source.count(original) == 1 and member not in source, 'unexpected boot catalog')
    recipe = app / 'fixture.toml'
    recipe.write_text(source.replace(original, f'"{member}" = "{package.relative_to(USER).as_posix()}"'),
                      encoding='utf-8')
    archive = app / 'test.cpio'
    subprocess.run([mkcpio, archive, '--manifest', recipe], cwd=USER, check=True)
    before = smoke['catalog'](ROOT / 'rootfs.cpio')
    after = smoke['catalog'](archive)
    require(before.keys() - after.keys() == {b'app/APPQUIET.bap'}
            and after.keys() - before.keys() == {member.encode()}
            and after[member.encode()][1].hex() == digest(package)
            and all(before[k] == after[k] for k in before.keys() & after.keys()), 'rootfs substitution')
    return archive, {'schema': 'berry.sdk-boot.v1', 'id': identity, 'source': sources,
                     'tool': 'berry app' if berry else 'mkapp', 'lock': lock, 'elf': digest(binary),
                     'package': digest(package), 'rootfs': digest(archive)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True, help='new receipt directory')
    parser.add_argument('--berry', type=Path, help='explicit host berry binary')
    parser.add_argument('--timeout', type=int, default=900)
    parser.add_argument('--host-only', action='store_true',
                        help='generate/build/pack both forms without QEMU boot')
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    log = args.output / 'sdk.log'
    kernel = None if args.host_only else smoke['command']('bash', 'tools/paths.sh', 'kernel')
    userbins = USER / 'userbins'
    userbins.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='berrysdk', dir=userbins) as tmp:
        archive, receipt = prepare(Path(tmp), args.berry.resolve(strict=True) if args.berry else None)
        if not args.host_only:
            smoke['boot'](kernel, archive, log, args.timeout, None)
            data = log.read_bytes().replace(b'\r', b'')
            marker = f"app {receipt['id']} up\n".encode()
            require(data.count(marker) == 1 and data.index(marker) < data.index(b'APP ok n=10\n')
                    and b'eco: app APPQUIET ' not in data, 'missing or repeated SDK app execution')
    with tempfile.TemporaryDirectory(prefix='berrysdk-gui', dir=userbins) as gui_tmp:
        _, gui_receipt = prepare(Path(gui_tmp), args.berry.resolve(strict=True) if args.berry else None,
                                 gui=True)
        receipt['gui'] = gui_receipt
    if args.host_only:
        receipt['boot'] = 'NOT_PROVEN'
    else:
        receipt.update(kernel=digest(Path(kernel)), serial=digest(log))
    (args.output / 'receipt.json').write_text(json.dumps(receipt, indent=2) + '\n', encoding='utf-8')
    print('SDK scaffold no-UI + GUI scaffold passed:', receipt['tool'], receipt['id'])


if __name__ == '__main__':
    main()
