"""Measure local VirtualBox engines, or audit a data-only receipt without starting a VM."""
import argparse
import datetime
import json
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import uuid
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import accelerators
import fixture
import verify

# Fixed input from Windows run 50508570195. A subsequent build must reproduce it.
PLAN = '6ffdb20f99c6cfbf4cdb5714e7dd11e34462ab0057a09904f3460e6d3e43feb1'
ENGINES = ('hwvirt', 'native-api')
MODES = ('Large', 'Standard')
LIMIT = 24 * 1024 * 1024


def inputs(kit):
    plan = verify.load_plan(kit, PLAN)
    for mode in plan['modes'].values():
        verify.validate_disk(kit, mode)
    return plan


def receipt_names(passed):
    names = {'capability.json'}
    for engine in ENGINES:
        names.add(f'{engine}/report.json')
        if engine in passed:
            names.update(f'{engine}/{mode}/{stage}.png' for mode in MODES for stage in fixture.STAGES)
    return names


def inspect(directory, plan):
    summary = json.loads((directory/'capability.json').read_bytes())
    if set(summary) != set(ENGINES):
        raise ValueError('Expected both engine results')
    passed = []
    for engine in ENGINES:
        folder = directory/engine
        report = json.loads((folder/'report.json').read_bytes())
        if (report['plan_sha256'] != PLAN or report['commit'] != fixture.SOURCE
                or report['frontend'] != 'headless' or report['backend'] != 'VirtualBox'
                or not report.get('version')):
            raise ValueError('Hardware report is not for this kit')
        status = accelerators.classify(report, engine, 0 if report['status'] == 'PASS' else 1)
        if status != summary[engine] or status['status'] == 'FAIL':
            raise ValueError(f'{engine}: incomplete or contradictory evidence')
        if status['status'] == 'PASS':
            verify.audit(folder, plan, 'headless')
            passed.append(engine)
        else:
            row, = report['results']
            if (row['variant'] != 'Large' or row['vdi_sha256'] != plan['modes']['Large']['sha256']
                    or status['reason'] not in report['error'] or row.get('cleanup_error')):
                raise ValueError('Invalid pre-boot failure evidence')
        print(engine, status['status'], status.get('reason', ''), 'guest checks passed:', status['passed'])
    return passed


def audit_archive(archive, plan):
    # Never extract arbitrary names or run anything from the provided archive.
    if archive.stat().st_size > LIMIT:
        raise ValueError('Receipt too large')
    allowed = receipt_names(ENGINES)
    with tempfile.TemporaryDirectory(prefix='berry-receipt-') as td, zipfile.ZipFile(archive) as z:
        root = Path(td)
        seen = set()
        total = 0
        for item in z.infolist():
            name = item.filename
            total += item.file_size
            if (name not in allowed or item.orig_filename != name or name in seen
                    or item.flag_bits & 1 or stat.S_ISLNK(item.external_attr >> 16)
                    or item.compress_type not in (zipfile.ZIP_DEFLATED, zipfile.ZIP_STORED)
                    or total > LIMIT or item.file_size > (5 * 1024**2 if name.endswith('.png') else 128 * 1024)):
                raise ValueError('Unexpected, repeated or oversized receipt member')
            seen.add(name)
            target = root/name
            target.parent.mkdir(parents=True, exist_ok=True)
            with z.open(item) as src, target.open('xb') as out:
                data = src.read(item.file_size + 1)
                if len(data) != item.file_size:
                    raise ValueError('Truncated receipt')
                out.write(data)
        passed = inspect(root, plan)
        if seen != receipt_names(passed):
            raise ValueError('Unexpected or missing evidence')
        return passed


def export_receipt(directory, plan):
    passed = inspect(directory, plan)
    archive = directory/'Results.zip'
    with zipfile.ZipFile(archive, 'x', compression=zipfile.ZIP_DEFLATED) as z:
        for name in sorted(receipt_names(passed)):
            path = directory/name
            if not path.resolve().is_relative_to(directory.resolve()) or path.is_symlink():
                raise ValueError('Refusing linked evidence')
            z.write(path, name)
    if audit_archive(archive, plan) != passed:
        raise ValueError('Receipt round trip failed')
    return passed


def measure(kit, plan):
    stamp = datetime.datetime.now().strftime('%Y%m%d-%H%M%S')
    directory = kit.parent/f'Hardware-{stamp}-{uuid.uuid4().hex[:6]}'
    print('Local results:', directory, flush=True)
    subprocess.run([sys.executable, '-I', '-B', '-u', str(Path(__file__).with_name('accelerators.py')),
                    '--kit', str(kit), '--sha256', PLAN, '--output', str(directory)], check=True)
    passed = export_receipt(directory, plan)
    print('Shareable receipt (no disks or installers):', directory/'Results.zip')
    if not passed:
        print('No accelerated engine available. Use the original Install-Large.cmd (IEM).')
        return
    # Only this live path can issue installers. Offline review of a foreign
    # receipt cannot enable an engine on the reviewing host.
    engine = passed[0]
    for mode in MODES:
        spec = plan['modes'][mode]
        verify.validate_disk(kit, spec)
        dest = directory/f'Install-Accelerated-{mode}.cmd'
        with dest.open('xb') as f:
            f.write(fixture.installer(mode, spec['sha256'], engine))
        print(f'{engine} installer:', dest)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--kit', type=Path, default=Path(__file__).resolve().parent.parent/'kit')
    cli.add_argument('--audit', type=Path, help='Validate a Results.zip offline without issuing installers')
    args = cli.parse_args()
    kit = args.kit.resolve()
    plan = inputs(kit)
    if args.audit:
        audit_archive(args.audit, plan)
        print('Receipt consistent. Offline only; no VM or installer created.')
    else:
        if kit.name != 'kit':
            raise ValueError('Keep the original kit directory name')
        measure(kit, plan)


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, RuntimeError, KeyError, TypeError, IndexError, zipfile.BadZipFile,
            subprocess.CalledProcessError) as exc:
        print('Hardware verification stopped:', exc, file=sys.stderr)
        sys.exit(1)
