"""Offline verification shared by the packager and the extracted preview kit."""
import hashlib
import json
from pathlib import Path
import re
import sys
import uuid
import zipfile

if __name__ == '__main__':
    sys.path.insert(0, str(Path(__file__).resolve().parent / 'audit'))

import direct
import fixture
import hardware
import verify

WINDOWS = {'GUI-2025': 'vbox-windows-2025-gui',
           'Engines-2022': 'vbox-windows-2022-capability',
           'Engines-2025': 'vbox-windows-2025-capability'}
LINUX = 'vbox-linux-hm'
ORACLE = '689ce8e01977ebbc083ff2b7ba330f827d96e4a2d571738ef7882edf2a454bb5'
AUDIT_FILES = ('fixture.py', 'verify.py', 'accelerators.py', 'hardware.py', 'direct.py', 'install.cmd.in')


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read(path):
    return json.loads(path.read_bytes())


def checksum_list(root):
    """Ignore user-created Hardware-* directories, never unrelated files in the kit itself."""
    # PureWindowsPath sorts case-insensitively, unlike the Linux build host.
    paths = (p for p in root.rglob('*') if p.is_file() and p != root/'SHA256SUMS.txt'
             and not (p.parent != root and p.relative_to(root).parts[0].startswith('Hardware-'))
             and '__pycache__' not in p.relative_to(root).parts)
    rows = []
    for path in sorted(paths, key=lambda p: p.relative_to(root).as_posix()):
        require(path.resolve().is_relative_to(root.resolve()) and not path.is_symlink(), 'Linked file in kit')
        rows.append(f'{verify.digest(path)}  {path.relative_to(root).as_posix()}\n')
    return ''.join(rows).encode('utf-8')


def inspect(root, run, revision):
    require(re.fullmatch(r'[1-9][0-9]*', run) and re.fullmatch('[a-f0-9]{40}', revision), 'Bad CI identity')
    plan = hardware.inputs(root/'kit')
    machines, groups, unavailable = set(), [], []
    for mode in hardware.MODES:
        expected = fixture.installer(mode, plan['modes'][mode]['sha256'])
        require((root/f'Install-{mode}.cmd').read_bytes() == expected, 'IEM installer differs')

    def report(path, origin, engine, frontend, selected, passed=True):
        data = read(path/'report.json')
        require(data.get('ci') == dict(run=run, revision=revision, origin=origin),
                f'Wrong CI source: {path}')
        require(data['requested_engine'] == engine and data['requested'] == selected
                and data['plan_sha256'] == hardware.PLAN and data['version'] == '7.2.24r175303'
                and data['frontend'] == frontend and data['commit'] == fixture.SOURCE,
                f'Wrong workload: {path}')
        for row in data['results']:
            ident = uuid.UUID(row['machine'])
            require(ident not in machines, 'Reused VM identity')
            machines.add(ident)
            require(row['grid'] == plan['modes'][row['variant']]['grid'], 'Wrong console grid')
        if passed:
            verify.audit(path, plan, frontend)
        return data

    def hosts(directory):
        host = read(directory/'host.json')
        require(host['run'] == run and host['revision'] == revision and host['plan'] == hardware.PLAN,
                f'Wrong host provenance: {directory}')
        return host

    def group(directory, engine, frontend, label):
        groups.append(dict(path=directory.relative_to(root).as_posix(), engine=engine,
                           frontend=frontend, label=label, frames=len(hardware.MODES)*len(fixture.STAGES)))

    for name, origin in WINDOWS.items():
        directory = root/'evidence'/name
        host = hosts(directory)
        year = name[-4:]
        require(f'Windows Server {year}' in host['os'] and host['arch'] == 'AMD64', 'Wrong Windows host')
        installer = (directory/'installer.txt').read_text(encoding='utf-8-sig').strip()
        require(installer in {f'Installer: VirtualBox-7.2.24-175303-Win.exe SHA256={ORACLE.upper()} Exit={code}'
                              for code in (0, 3010)}, 'Wrong VirtualBox installation')
        label = 'Windows Server ' + year
        if name.startswith('GUI-'):
            gui, chosen = directory, 'interpreter'
        else:
            # Receipt members must be identical to the independently uploaded files.
            engines = hardware.audit_archive(directory/'Results.zip', plan)
            with zipfile.ZipFile(directory/'Results.zip') as archive:
                for member in archive.namelist():
                    require(archive.read(member) == (directory/member).read_bytes(), 'Receipt differs: '+member)
            summary = read(directory/'capability.json')
            for engine in hardware.ENGINES:
                report(directory/engine, origin, engine, 'headless', 'Both', engine in engines)
                if engine in engines:
                    group(directory/engine, engine, 'headless', label)
                else:
                    unavailable.append(dict(host=label, engine=engine, reason=summary[engine]['reason']))
            gui = directory/'accelerated'
            if not engines:
                require(not gui.exists(), 'GUI on a host without a verified engine')
                continue
            chosen = engines[0]
        for mode in hardware.MODES:
            report(gui/mode, origin, chosen, 'gui', mode)
        group(gui, chosen, 'gui', label)

    linux = root/'evidence/Ubuntu-HM'
    host = hosts(linux)
    result = report(linux/'guest', LINUX, 'hwvirt', 'headless', 'Both')
    label = direct.check_binding(host, result)
    group(linux/'guest', 'hwvirt', 'headless', 'Ubuntu 24.04 · ' + ('嵌套 ' if host['nested'] else '') + label)
    return dict(run=run, revision=revision, source=fixture.SOURCE, plan=hardware.PLAN,
                version=plan['version'], groups=groups, unavailable=unavailable,
                frames=sum(g['frames'] for g in groups), guests=len(groups)*len(hardware.MODES))


def check(root):
    sums = (root/'SHA256SUMS.txt').read_bytes()
    require(checksum_list(root) == sums, 'File inventory or SHA-256 mismatch. Re-extract the original kit.')
    summary = read(root/'bundle.json')
    require(inspect(root, summary['run'], summary['revision']) == summary, 'Incorrect evidence summary')
    print(f"PASS: {summary['guests']} guests, {summary['frames']} frames; offline checks only.")
    print('Inventory SHA-256:', hashlib.sha256(sums).hexdigest())


if __name__ == '__main__':
    check(Path(__file__).resolve().parent)
