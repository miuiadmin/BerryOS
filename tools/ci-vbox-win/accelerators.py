"""Measure accelerator availability; only actual guest frames count as passes."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixture import STAGES

# A missing CPU feature is a host result, never a successful guest test.
NO_ENGINE = re.compile(
    r'\bVERR_(?:VMX_NO_VMX|VMX_MSR_ALL_VMX_DISABLED|SVM_NO_SVM|SVM_DISABLED|'
    r'VMX_IN_VMX_ROOT_MODE|NEM_VM_CREATE_FAILED|NEM_NOT_AVAILABLE|NEM_NOT_SUPPORTED|'
    r'SUPDRV_NO_RAW_MODE_HYPER_V_ROOT)\b')


def classify(report, engine, rc):
    if report.get('requested_engine') != engine or report.get('requested') != 'Both':
        raise ValueError('Wrong engine or workload')
    entries = report['results']
    if rc == 0 and report['status'] == 'PASS':
        if ([e['variant'] for e in entries] != ['Large', 'Standard']
                or not all(e['observed_engine'] == engine and e['status'] == 'PASS'
                           and tuple(c['name'] for c in e['checks']) == STAGES
                           and all(c['status'] == 'PASS' for c in e['checks']) for e in entries)):
            raise ValueError('Incomplete hardware evidence')
        return {'status': 'PASS', 'passed': 2 * len(STAGES)}
    if rc != 0 and report['status'] == 'FAIL' and len(entries) == 1:
        entry = entries[0]
        error = entry.get('guest_error', '')
        code = NO_ENGINE.search(error)
        if (entry['status'] == 'FAIL' and not entry['checks'] and error.startswith('startvm:') and code
                and entry.get('cleanup') == 'OK' and entry.get('source_unchanged') is True):
            return {'status': 'UNAVAILABLE', 'passed': 0, 'reason': code.group(0)}
    return {'status': 'FAIL', 'reason': 'See the engine report'}


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--kit', required=True)
    cli.add_argument('--sha256', required=True)
    cli.add_argument('--output', required=True, type=Path)
    args = cli.parse_args()
    # Never consume a previous run's reports if the child fails to create its output.
    args.output.mkdir(parents=True, exist_ok=False)
    summary = {}
    for engine in ('hwvirt', 'native-api'):
        out = args.output / engine
        cmd = [sys.executable, '-I', '-B', '-u', str(Path(__file__).with_name('verify.py')),
               '--kit', args.kit, '--sha256', args.sha256, '--engine', engine, '--mode', 'Both']
        rc = subprocess.run(cmd + ['--output', str(out)]).returncode
        report = json.loads((out / 'report.json').read_bytes())
        result = classify(report, engine, rc)
        if result['status'] == 'PASS':
            subprocess.run(cmd + ['--audit', str(out)], check=True)
        elif result['status'] == 'UNAVAILABLE':
            print(f"::warning::{engine}: {result['reason']} (no guest checks counted)")
        summary[engine] = result
        (args.output / 'capability.json').write_text(json.dumps(summary, indent=2) + '\n')
    print(json.dumps(summary))
    if any(r['status'] == 'FAIL' for r in summary.values()):
        raise SystemExit(1)


if __name__ == '__main__':
    main()
