#!/usr/bin/env python3
"""After just build: swap only APPQUIET in a disposable ARM64 rootfs.

Use the same QEMU, application catalog checks and host tools as the admission
smoke. The low-level negative probes live in this fixture, not the shipping SDK.
"""
import argparse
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


def build(tmp):
    template = USER / 'bins/appquiet'
    manifest = (template / 'Cargo.toml').read_text(encoding='utf-8')
    deps = '[dependencies]\n'
    require(manifest.count(deps) == 1, 'APPQUIET dependency layout changed')
    (tmp / 'Cargo.toml').write_text(manifest.replace(
        deps, deps + 'berry-sys = { path = "../../berry-sys" }\n'
        'berry-libc = { path = "../../berry-libc" }\n'), encoding='utf-8')
    (tmp / 'src').mkdir()
    shutil.copyfile(TOOLS / 'fixtures/berry-private-gifts.rs', tmp / 'src/main.rs')
    # Reuse the exact app lock. Only the fixture's two direct edges are new;
    # both libraries already belong to the SDK dependency closure.
    lock = (template / 'Cargo.lock').read_text(encoding='utf-8')
    edge = 'dependencies = [\n "berry-sdk",\n]'
    require(lock.count(edge) == 1 and tomllib.loads(lock)['package'][0]['name'] == 'appquiet',
            'APPQUIET lock layout changed')
    (tmp / 'Cargo.lock').write_text(lock.replace(
        edge, 'dependencies = [\n "berry-libc",\n "berry-sdk",\n "berry-sys",\n]'), encoding='utf-8')
    env = dict(os.environ, CARGO_TARGET_DIR=str(tmp / 'target'), RUSTFLAGS='',
               CARGO_ENCODED_RUSTFLAGS='\x1f'.join([
                   '-C', f'linker={TOOLS / "berry-ld"}', '-C', 'linker-flavor=ld.lld',
                   '-C', 'link-arg=-zmax-page-size=4096']))
    subprocess.run(['cargo', 'build', '--release', '--locked', '--offline', '--target', TARGET],
                   cwd=tmp, env=env, check=True)
    return tmp / 'target' / TARGET / 'release/appquiet'


def prepare(tmp):
    host = smoke['command']('rustc', '--print', 'host-tuple')
    package = tmp / 'APPQUIET.bap'
    stage = tmp / 'stage'
    (stage / 'bin').mkdir(parents=True)
    shutil.copyfile(build(tmp), stage / 'bin/appquiet')
    text = (USER / 'bins/appquiet/manifest.toml').read_text(encoding='utf-8')
    require(text.count('console = false') == 1 and 'fs =' not in text, 'unexpected APPQUIET grants')
    text = text.replace('console = false', 'console = true\nfs = ["$appdata"]')
    (stage / 'manifest.toml').write_text(text, encoding='utf-8')
    source = (TOOLS / 'rootfs-manifest.toml').read_text(encoding='utf-8')
    original = 'userbins/app/APPQUIET.bap'
    require(source.count(original) == 1, 'expected one APPQUIET')
    recipe = tmp / 'rootfs.toml'
    recipe.write_text(source.replace(original, package.relative_to(USER).as_posix()), encoding='utf-8')
    archive = tmp / 'private.cpio'
    for tool, args in [('mkapp', [package, stage]), ('mkcpio', [archive, '--manifest', recipe])]:
        binary = TOOLS / tool / 'cargo-target' / host / 'release' / tool
        subprocess.run([binary, *args], cwd=USER, check=True)
    before = smoke['catalog'](ROOT / 'rootfs.cpio')
    after = smoke['catalog'](archive)
    changed = {k for k in before.keys() | after.keys() if before.get(k) != after.get(k)}
    require(changed == {b'app/APPQUIET.bap'}, f'unexpected rootfs delta: {changed}')
    return archive


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', required=True, type=Path, help='fresh output directory')
    parser.add_argument('--timeout', type=int, default=900)
    args = parser.parse_args()
    kernel = smoke['command']('bash', 'tools/paths.sh', 'kernel')
    args.output.mkdir(parents=True, exist_ok=False)
    log = args.output / 'private.log'
    with tempfile.TemporaryDirectory(prefix='berry-private-', dir=USER / 'userbins') as tmp:
        smoke['boot'](kernel, prepare(Path(tmp)), log, args.timeout, None)
    data = log.read_bytes().replace(b'\r', b'')
    for token in [b'FSGIFT blank=4096 write=denied dup=denied map=denied\n',
                  b'FSGIFT private storage roundtrip ok\n', b'APP ok n=10\n']:
        require(data.count(token) == 1, f'missing or duplicate {token!r}')
        data = data.partition(token)[2]
    print('Private application gift checks passed')


if __name__ == '__main__':
    main()
