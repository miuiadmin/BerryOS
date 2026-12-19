"""Build a single offline VirtualBox preview from the five same-run Actions artifacts."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import zipfile

TOOLS = Path(__file__).resolve().parent
REPO = TOOLS.parents[1]
sys.path.insert(0, str(TOOLS))
import bundle_audit as audit
import fixture
import hardware
import verify
from presentation import documents

NAME = f'BerryOS-{fixture.SOURCE[:9]}-VirtualBox-CI'
INPUTS = 'vbox-inputs'


def windows(data):
    return data.replace('\r\n', '\n').replace('\n', '\r\n').encode('ascii')


def copy_set(source, dest, paths, checked=None):
    """Copy only exact data paths. Compare launchers against tracked templates before use."""
    paths = set(paths)
    checked = checked or {}
    files = {p.relative_to(source).as_posix() for p in source.rglob('*') if not p.is_dir()}
    audit.require(files == paths | checked.keys(), f'Unexpected/missing files in {source.name}: '
                  f'{sorted(files ^ (paths | checked.keys()))}')
    for name in sorted(files):
        p = source/name
        audit.require(p.is_file() and not p.is_symlink() and p.resolve().is_relative_to(source.resolve()),
                      'Linked artifact: ' + name)
        if name in checked:
            audit.require(p.read_bytes() == checked[name], f'Unexpected launcher: {name}')
        if name in paths:
            target = dest/name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(p, target)


def guest_files(mode):
    return {f'{mode}/{stage}.png' for stage in fixture.STAGES}


def gui_files():
    return {f'{mode}/{name}' for mode in hardware.MODES for name in guest_files(mode) | {'report.json'}}


def stage(artifacts, root, run, revision):
    expected = {INPUTS, audit.LINUX, *audit.WINDOWS.values()}
    audit.require({p.name for p in artifacts.iterdir()} == expected, 'Expected exactly five probe artifacts')
    for name in expected:
        folder = artifacts/name
        audit.require(folder.is_dir() and not folder.is_symlink(), 'Invalid artifact directory: '+name)
    kit = root/'kit'
    copy_set(artifacts/INPUTS, kit, {'expected.json'} | {
        f'BerryOS-{fixture.SOURCE[:9]}-{mode}.vdi' for mode in hardware.MODES})
    plan = hardware.inputs(kit)
    checker = windows((TOOLS/'Check-Hardware.cmd').read_text(encoding='ascii'))
    for label, origin in audit.WINDOWS.items():
        src = artifacts/origin
        dest = root/'evidence'/label
        files = {'host.json', 'installer.txt'}
        checked = {}
        if label.startswith('GUI-'):
            files.update(gui_files())
            for mode in hardware.MODES:
                checked[f'Install-{mode}.cmd'] = fixture.installer(mode, plan['modes'][mode]['sha256'])
            copy_set(src, dest, files, checked)
            for name in checked:
                shutil.copyfile(src/name, root/name)
        else:
            checked['Check-Hardware.cmd'] = checker
            summary = audit.read(src/'capability.json')
            passed = [k for k in hardware.ENGINES if summary[k]['status'] == 'PASS']
            files.update(hardware.receipt_names(passed))
            files.add('Results.zip')
            if passed:
                files.update('accelerated/'+p for p in gui_files())
                for mode in hardware.MODES:
                    # CI-only accelerated scripts must never enable a new host.
                    checked[f'accelerated/Install-Accelerated-{mode}.cmd'] = fixture.installer(
                        mode, plan['modes'][mode]['sha256'], passed[0])
            copy_set(src, dest, files, checked)
    (root/'Check-Hardware.cmd').write_bytes(checker)
    linux_files = {'host.json', 'guest/report.json'}
    for mode in hardware.MODES:
        linux_files.update('guest/'+p for p in guest_files(mode))
    copy_set(artifacts/audit.LINUX, root/'evidence/Ubuntu-HM', linux_files)

    summary = audit.inspect(root, run, revision)
    (root/'audit').mkdir()
    for name in audit.AUDIT_FILES:
        shutil.copyfile(TOOLS/name, root/'audit'/name)
    (root/'licenses').mkdir()
    for license_file in (REPO/'LICENSE', REPO/'user/berry-gfx/fonts/OFL-SourceHanSans.txt'):
        shutil.copyfile(license_file, root/'licenses'/license_file.name)
    shutil.copyfile(TOOLS/'bundle_audit.py', root/'Verify-Results.py')
    (root/'Verify-Results.cmd').write_bytes(windows((TOOLS/'Verify-Results.cmd').read_text(encoding='ascii')))
    documents(root, summary)
    (root/'bundle.json').write_text(json.dumps(summary, ensure_ascii=False, indent=2)+'\n', encoding='utf-8')
    (root/'SHA256SUMS.txt').write_bytes(audit.checksum_list(root))
    return summary


def archive(root, dest):
    # ZIP metadata is independent of the runner's time zone, umask and download timestamps.
    with zipfile.ZipFile(dest, 'x') as package:
        for path in sorted(root.rglob('*')):
            if path.is_file():
                entry = zipfile.ZipInfo(NAME+'/'+path.relative_to(root).as_posix())
                entry.create_system = 3
                entry.external_attr = 0o100644 << 16
                package.writestr(entry, path.read_bytes(), compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)


def build(artifacts, output, run, revision):
    output.mkdir(parents=True, exist_ok=True)
    final = output/(NAME+'.zip')
    if final.exists():
        raise FileExistsError(final)
    with tempfile.TemporaryDirectory(dir=output) as td:
        temp = Path(td)
        root = temp/'stage'
        summary = stage(artifacts, root, run, revision)
        target = temp/final.name
        archive(root, target)
        # Extract only our own allowlisted archive and use its actual standalone verifier.
        with zipfile.ZipFile(target) as package:
            package.extractall(temp/'check')
        unpacked = temp/'check'/NAME
        subprocess.run([sys.executable, '-I', '-B', 'Verify-Results.py'], cwd=unpacked, check=True)
        archive(unpacked, temp/'repacked.zip')
        audit.require(verify.digest(target) == verify.digest(temp/'repacked.zip'), 'Nonrepeatable archive')
        target.rename(final)
    print(f"Verified {summary['guests']} VMs, {summary['frames']} frames: {final.name}")
    print('SHA256:', verify.digest(final))
    return final


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--artifacts', type=Path, required=True)
    cli.add_argument('--output', type=Path, required=True)
    cli.add_argument('--run', required=True)
    cli.add_argument('--revision', required=True)
    args = cli.parse_args()
    build(args.artifacts.resolve(), args.output.resolve(), args.run, args.revision)
