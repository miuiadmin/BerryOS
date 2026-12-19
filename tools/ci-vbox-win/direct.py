"""Independent HM evidence for the x86 VDI pair. This is not a Windows result."""
import argparse
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import fixture
import hardware
import verify

PACKAGE = 'virtualbox-7.2_7.2.24-175303~Ubuntu~noble_amd64.deb'
SHA256 = '31822c28b6ccbd4eb5bdc47a5a4311fdd9827cbe0177ba3073660af39b599291'
HM = {'vmx': 'VT-x', 'svm': 'AMD-V'}


def host_info():
    cpu = subprocess.check_output(['lscpu'], env=dict(os.environ, LC_ALL='C'), text=True)
    flags = re.search(r'^Flags:\s*(.*)$', cpu, re.MULTILINE)
    features = flags.group(1).split() if flags else []
    return {
        'os': platform.freedesktop_os_release()['PRETTY_NAME'],
        'arch': platform.machine(), 'kernel': platform.release(),
        'extensions': [label for flag, label in HM.items() if flag in features],
        'nested': 'hypervisor' in features,
        'plan': hardware.PLAN, 'source': fixture.SOURCE,
        'revision': os.environ.get('GITHUB_SHA'), 'run': os.environ.get('GITHUB_RUN_ID'),
        'package': PACKAGE, 'package_sha256': SHA256,
    }


def check_binding(host, report):
    if (not host['os'].startswith('Ubuntu 24.04') or host['arch'] != 'x86_64'
            or host['source'] != fixture.SOURCE or host['plan'] != hardware.PLAN
            or host['package'] != PACKAGE or host['package_sha256'] != SHA256):
        raise ValueError('Wrong HM host, installer or source')
    if (report['version'] != '7.2.24r175303' or report['plan_sha256'] != host['plan']
            or report['requested'] != 'Both' or report['requested_engine'] != 'hwvirt'
            or report['frontend'] != 'headless' or report['backend'] != 'VirtualBox'
            or report['commit'] != fixture.SOURCE or report['status'] != 'PASS'):
        raise ValueError('Not a successful direct HM run')
    if [row['variant'] for row in report['results']] != list(hardware.MODES):
        raise ValueError('Missing disk or wrong ordering')
    engines = set()
    machines = set()
    for row in report['results']:
        lines = row['hypervisor']
        if row['observed_engine'] != 'hwvirt' or verify.engine_from_log(lines) != 'hwvirt':
            raise ValueError('No exclusive HM engine proof')
        for label in HM.values():
            if any(f'HM: Using {label} implementation' in line for line in lines):
                engines.add(label)
        machines.add(row['machine'])
    if len(machines) != 2 or len(engines) != 1 or engines != set(host['extensions']):
        raise ValueError('VM identity or hardware extension mismatch')
    return engines.pop()


def audit(root, kit):
    plan = hardware.inputs(kit)
    host = json.loads((root/'host.json').read_bytes())
    report = json.loads((root/'guest/report.json').read_bytes())
    label = check_binding(host, report)
    verify.audit(root/'guest', plan, 'headless')
    print(f"{host['os']} / VirtualBox HM / {label}: {2*len(fixture.STAGES)} guest frames verified")


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--kit', type=Path, required=True)
    paths = cli.add_mutually_exclusive_group(required=True)
    paths.add_argument('--output', type=Path)
    paths.add_argument('--audit', type=Path)
    args = cli.parse_args()
    if args.audit:
        audit(args.audit, args.kit)
        return
    hardware.inputs(args.kit)
    root = args.output
    root.mkdir(parents=True, exist_ok=False)
    info = host_info()
    (root/'host.json').write_text(json.dumps(info, indent=2)+'\n')
    print('HM host:', info, flush=True)
    # Invoke the actual binary. Resolving /usr/bin/VBoxManage on Ubuntu can
    # otherwise change argv[0] to VBox.sh and defeat the command dispatcher.
    subprocess.run([sys.executable, '-I', '-B', '-u', str(Path(__file__).with_name('verify.py')),
                    '--kit', str(args.kit), '--sha256', hardware.PLAN, '--engine', 'hwvirt',
                    '--vbox', '/usr/lib/virtualbox/VBoxManage', '--mode', 'Both',
                    '--output', str(root/'guest')], check=True)
    audit(root, args.kit)


if __name__ == '__main__':
    main()
