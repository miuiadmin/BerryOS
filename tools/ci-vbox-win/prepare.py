"""Produce the test plan and RAW RGB hashes for the exact BerryOS mini-shell build.
Run from a clean checkout of fixture.SOURCE.
"""
import hashlib
import json
from pathlib import Path
import runpy
import sys
import subprocess as sp
import tomllib

from fixture import SOURCE, stabilize_envelope, installer_hash

ROOT = Path.cwd()
sys.path.insert(0, str(ROOT / 'tools'))
helpers = runpy.run_path(str(ROOT / 'tools/smoke-x86-mini.py'))
gop = helpers['GOP']
font = gop['load_confont']()
ink = gop['DEFAULT_INK']
prompt = [(b'mini> ', ink), (None, ink)]


def git(*args):
    return sp.check_output(['git', *args], text=True).strip()

if git('rev-parse','HEAD') != SOURCE or git('status','--porcelain'):
    raise SystemExit(f'Expected clean {SOURCE} source checkout')
version = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['package']['version']
report = {'commit':SOURCE, 'version':version}
result = {**report, 'width':1280, 'height':800, 'modes':{}}
kit = Path(sys.argv[1]).resolve()
kit.mkdir(exist_ok=False, parents=True)

def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f,'sha256').hexdigest()

for mode, variant in [('Large','large'), ('Standard','preview')]:
    raw = ROOT / 'out' / f'berryos-x86_64-shell-{variant}.img'
    helpers['check_disk'](raw, report)  # ELF, EFI, .berryver, version, child binaries
    vdi = kit / f'BerryOS-{SOURCE[:9]}-{mode}.vdi'
    sp.run(['qemu-img','convert','-f','raw','-O','vdi',raw,vdi],check=True)
    stabilize_envelope(mode, digest(raw), vdi)
    sp.run(['qemu-img','check','-f','vdi',vdi],check=True)
    sp.run(['qemu-img','compare','-f','raw','-F','vdi',raw,vdi],check=True)
    disk = {'disk':vdi.name, 'sha256':digest(vdi), 'raw_sha256':digest(raw),
            'grid':'80x25' if mode=='Large' else '160x50'}
    disk['cmd_sha256'] = installer_hash(mode, disk['sha256'])
    large = mode == 'Large'
    rows = 25 if large else 50
    render = helpers['large_rows'] if large else gop['render_line_rows']
    stages = []
    def stage(name, screen, keys):
        assert len(screen) <= rows
        raw = bytearray()
        for line in screen:
            seg = line if isinstance(line, list) else [(line.encode('ascii'), ink)]
            for row in render(seg, font):
                assert len(row) <= 1280 * 3
                raw.extend(row.ljust(1280 * 3, b'\0'))
        assert len(raw) == 1280 * 3 * (32 if large else 16) * len(screen)
        rgb = bytes(raw).ljust(1280 * 800 * 3, b'\0')
        stages.append({'name': name, 'keys': keys, 'rgb_sha256': hashlib.sha256(rgb).hexdigest()})

    lines = [gop['BANNER_SEGMENTS'], '', 'BerryOS x86_64 | mini shell | type help']
    stage('boot', lines + [prompt], [])
    lines += ['mini> uname', 'BerryOS x86_64', 'mini> upper berryos', 'BERRYOS',
              'mini> cat /etc/version', report['version'], 'mini> echo vt-test', 'vt-test']
    keys = [*'xuname', 'home', 'delete', 'right', 'end', 'enter',
            *'upper brry', 'left', 'left', 'left', 'e', 'end', 'o', 's', 'enter',
            *'cat /etc/version', 'enter', *'echo vt-testx', 'backspace', 'enter']
    stage('edit', lines + [prompt], keys)
    keys = []
    while len(lines) < rows + 3:
        lines += ['mini> ls', '/.berryver', '/bin/echo', '/bin/mini', '/bin/upper', '/etc/issue', '/etc/version']
        keys += ['l','s','enter']
    live = (lines + [prompt])[-rows:]
    stage('scroll', live, keys)
    stage('history', lines[:rows], ['pgup'])
    stage('restore', live, ['pgdn'])
    stage('resume', (lines + ['mini> upper main', 'MAIN', prompt])[-rows:], [*'upper main', 'enter'])
    # #275: Home puts the cursor at the start of the current input. A bad
    # implementation places ^C over 'ec', leaving 'ho stale' after it.
    stage('cancel', ['mini> echo stale^C', prompt],
          [*'clear', 'enter', *'echo stale', 'home', 'ctrl-c'])
    # No extra Enter: require a fresh prompt, a cleared input buffer and Ctrl up.
    stage('after-cancel', ['mini> echo stale^C', 'mini> pwd', '/', prompt],
          [*'pwd', 'enter'])
    result['modes'][mode] = {**disk, 'checks':stages}

plan = kit/'expected.json'
plan.write_bytes((json.dumps(result, indent=2)+'\n').encode())
print('Plan SHA256:',digest(plan))
