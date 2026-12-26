"""Build-time inputs to mkapp's SDK import gate (no application exemptions)."""

import json
from pathlib import Path
import sys

import libc_surface

ROOT = Path(__file__).resolve().parents[1]

# Only these SDK implementation crates may supply entries in the raw binding
# inventory. This is a source allowlist, never an ELF prefix or app ID bypass.
SDK_PROVIDERS = {'berry-sys', 'berry-libc'}


def raw_symbols():
    calls, _, _ = libc_surface.syscall_table(ROOT)
    ledger = json.loads((ROOT / libc_surface.MANIFEST).read_text('utf-8'))
    if ledger['schema'] != libc_surface.SCHEMA:
        raise ValueError('unknown berry-libc surface schema')
    names = set(calls)
    for row in ledger['rows']:
        kind = row['abi_kind']
        leaf = row['symbol'].rsplit('::', 1)[-1]
        if (kind == 'sys_c' or (kind == 'sys_rust' and leaf.startswith('berry_'))
                or (kind.startswith('libc_') and leaf.lstrip('_').startswith('syscall'))):
            source = row['source']
            if source != libc_surface.ABI and not any(
                    source.startswith(f'user/{crate}/src/') for crate in SDK_PROVIDERS):
                raise ValueError(f'unexpected syscall provider: {source}')
            names.add(leaf)
    if 'syscall' not in names or not calls:
        raise ValueError('incomplete syscall inventory')
    return sorted(names)


def generate(dest):
    for source in ('tools/mkapp_syscalls.py', 'tools/libc_surface.py', 'tools/gen_abi.py',
                   libc_surface.ABI, libc_surface.MANIFEST):
        print(f'cargo:rerun-if-changed={ROOT / source}')
    dest.write_text(f'const RAW_SYMBOLS: &[&str] = &{json.dumps(raw_symbols())};\n', 'utf-8')


if __name__ == '__main__':
    generate(Path(sys.argv[1]))
