#!/usr/bin/env python3
"""Exercise the real build-user surface routing and offline Rust packer."""

import argparse
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile

from mkapp_syscalls import ROOT, raw_symbols


def elf(imports, dynamic=()):
    """Static AArch64 RX image with linked definitions and weak imports."""
    data = bytearray(128 + 4 * 64)
    struct.pack_into('<16sHHIQQQIHHHHHH', data, 0, b'\x7fELF\2\1\1', 2, 183, 1,
                     0x1000, 64, 128, 0, 64, 56, 1, 64, 4, 0)
    struct.pack_into('<IIQQQQQQ', data, 64, 1, 5, 120, 0x1000, 0, 4, 4, 4)
    strings = bytearray(b'\0')
    for index, section, names in [(1, 2, imports), (2, 11, dynamic)]:
        start = len(data)
        data.extend(bytes(24))
        for name, shndx in [('berry_channel_send', 0xfff1), *((s, 0) for s in names)]:
            data.extend(struct.pack('<IBBHQQ', len(strings), 0x22, 0, shndx, 0, 0))
            strings.extend(name.encode() + b'\0')
        struct.pack_into('<IIQQQQIIQQ', data, 128 + index * 64, 0, section, 0, 0,
                         start, len(data) - start, 3, 1, 8, 24)
    struct.pack_into('<IIQQQQIIQQ', data, 128 + 3 * 64, 0, 3, 0, 0, len(data), len(strings), 0, 0, 1, 0)
    return data + strings


def self_test(tmp):
    target = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'tools/mkapp/cargo-target')).resolve()
    host = subprocess.check_output(['rustc', '--print', 'host-tuple'], text=True).strip()
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), ROOT=str(ROOT),
               MKAPP=str(target / host / 'debug/mkapp'))
    subprocess.run(['cargo', 'build', '--quiet', '--offline', '--locked', '--manifest-path',
                    'tools/mkapp/Cargo.toml', '--target', host], cwd=ROOT, env=env, check=True)
    recipe = (ROOT / 'justfile').read_text('utf-8')
    start = recipe.index('    pack_app() {')
    pack = recipe[start:recipe.index('\n    }', start) + 6] + '\npack_app fixture CONTACTS'
    source = tmp / 'bins/fixture'
    stage = tmp / 'userbins/app-stage/CONTACTS'
    output = tmp / 'userbins/app/CONTACTS.bap'
    source.mkdir(parents=True)
    (stage / 'bin').mkdir(parents=True)
    output.parent.mkdir()
    # Identical manifest/entry for every fixture, including a headless app
    # borrowing the CONTACTS slot. Only the true Cargo dependency changes.
    manifest = ('[app]\nid = "CONTACTS"\nversion = "0.1.0"\nentry = "bin/contacts"\n'
                'type = "app"\nintent = "utility"\n\n[capabilities]\nconsole = false\n')
    for directory in (source, stage):
        (directory / 'manifest.toml').write_text(manifest, 'utf-8')
    cargo = source / 'Cargo.toml'
    binary = stage / 'bin/contacts'
    bad = (ROOT / 'tools/fixtures/mkapp-syscall-gate.symbols').read_text('utf-8').splitlines()
    names = raw_symbols()
    assert bad and 'berry_channel_send' in names and 'berry_policy_status' in names

    def run(blob, rc, *flags):
        binary.write_bytes(blob)
        output.unlink(missing_ok=True)
        args = [env['MKAPP'], *flags, output, stage] if flags else ['sh', '-e', '-c', pack]
        result = subprocess.run(args, cwd=tmp, env=env, capture_output=True, text=True)
        assert result.returncode == rc and output.exists() == (rc == 0), result
        return result

    cargo.write_text('[dependencies]\nberry-sdk = "1"\n', 'utf-8')
    assert 'berry-sdk' in run(elf(bad), 1).stderr
    assert '.symtab' in run(b'\x7fELF', 1).stderr
    run(elf(['read', 'write', 'clock_gettime', 'berry_crt0_anchor']), 0)
    # A renamed target dependency still selects SDK, even alongside legacy deps.
    cargo.write_text('[dependencies]\nberry-appwin = "1"\n[target.\'cfg(unix)\'.dependencies]\n'
                     'alias = { package="berry-sdk", default-features=false, features=["ui"] }\n', 'utf-8')
    assert bad[0] in run(elf(['read'], bad), 1).stderr
    result = run(elf(names + bad, bad), 1, '--json', '--sdk-surface')
    error = json.loads(result.stdout)['error']
    assert error['code'] == 'bap.elf.raw_syscall' and 'berry-sdk' in error['fix']
    assert error['got'] == sorted(set(names + bad))
    run(elf(bad), 2, '--sdk-surface', '--allow-raw-syscalls')
    assert 'berry-sdk' in run(elf(bad), 1, '--sign-key', 'unused', '--sdk-surface').stderr
    cargo.write_text('[dependencies]\nberry-sdk = { default-features=false }\n', 'utf-8')
    run(b'\x7fELF', 0)
    cargo.write_text('[dependencies]\nberry-appwin = "1"\nberry-ui = "1"\n', 'utf-8')
    run(elf(bad), 0)
    cargo.unlink()
    run(elf(bad), 1)
    assert subprocess.check_output(['python3', '-B', 'tools/gui_guard.py', '--surface',
                                    'user/bins/appdemo'], cwd=ROOT, text=True) == 'legacy\n'
    print(f'mkapp syscall gate: PASS ({len(names)} generated names, {len(bad)} negative symbols)')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true', required=True)
    parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='mkapp-syscalls-') as directory:
        self_test(Path(directory))
