#!/usr/bin/env python3
"""Prepare or cross-check two foreground Core evidence sets.

The ARM64 shell mode validates the product-shell receipt shape. For the
x86_64 Core raw disk, capture native P6 guest frames after each command;
we compare the visible GOP glyphs, not the origin of the keystrokes. The
``experimental-bsh`` mode binds a previously verified, non-shipping bsh
artifact without re-running its static gate or pretending that a screenshot
is a boot certificate. ``calibrate`` boots a disposable x86_64 SATA snapshot
under OVMF/TCG; its one report is never a foreground platform receipt.
"""
import argparse
from functools import cache
import hashlib
import json
from pathlib import Path
import re
import runpy
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib

from image_arch import ARCHITECTURES, efi_machine, elf_machine, verify_build_identity, verify_image_arch
from imgledger import LedgerError, X86_BOOT_ENTRIES, fat_files
from release_assets import digest, editions_for, regular
from x86_static_gate import _strict_cpio

TOOLS = Path(__file__).resolve().parent
X86_CORE = 'x86-headless'
PLATFORMS = ('vmware', 'virtualbox')
PROMPT = 'bsh> '
MEM = re.compile(r'mem: total=[1-9][0-9]*K reserved=[0-9]+K alloc=[0-9]+K free=[0-9]+K committed=[0-9]+K')
BSH_VARIANT = 'experimental-bsh'
BSH_SCHEMA = 'berry.bsh-artifact.v1'
BSH_COMPONENTS = ('berrydump', 'berry-x86', 'bsh')
BSH_SIZE = 4 * 1024 * 1024


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), 'duplicate JSON key')
    return result


def load(path):
    require(regular(path).stat().st_size <= 65536, 'oversized metadata')
    value = json.loads(path.read_text(encoding='utf-8'), object_pairs_hook=unique)
    require(isinstance(value, dict), 'expected JSON object')
    return value


def bsh_steps(tokens):
    require(isinstance(tokens, list) and len(tokens) == 3, 'expected three bsh challenges')
    a, b, c = tokens
    return [
        {'command': '', 'file': '0.ppm'},
        {'command': f'echo {a}', 'file': '1.ppm'},
        {'command': f'echo {b}', 'file': '2.ppm'},
        {'command': 'exit 7', 'file': '3.ppm'},
        {'command': 'history', 'file': '4.ppm'},
        {'command': f'echo {c}', 'file': '5.ppm'},
        {'command': 'exit 3', 'file': '6.ppm'},
    ]


@cache
def x86_product():
    # Reuse only the static product contract, never the serial/QEMU verdict.
    return runpy.run_path(str(TOOLS / 'smoke-x86-headless-product.py'))


def raw_identity(image, arch, commit, sha256):
    require(image.suffix == '.img' and digest(image) == sha256, 'wrong raw disk')
    identity = dict(schema='berry.core-window.v1', commit=commit, sha256=sha256, arch=arch)
    if arch == 'aarch64':
        verify_image_arch(image, arch, 'shell')
        return identity

    # Require GPT, not imgledger's legacy MBR alternative. Its reader checks
    # both GPTs and their CRCs before extracting the EFI, kernel and archive.
    with image.open('rb') as stream:
        stream.seek(450)
        require(stream.read(1) == b'\xee', 'expected a GPT Core disk')
    files = fat_files(image, X86_BOOT_ENTRIES)
    efi, coff, elf = ARCHITECTURES[arch]
    efi_machine(files[efi], coff, efi)
    elf_machine(files['/KERNEL.ELF'], elf, '/KERNEL.ELF')
    entries = _strict_cpio(files['/ROOTFS.CPI'])
    level = tomllib.loads((TOOLS / 'abi.toml').read_text())['platform']['level']
    _, _, version = verify_build_identity(entries, commit[:12], level)
    catalog = editions_for(version)
    require(X86_CORE in catalog, 'version predates x86 Core')
    _, edition, machine, _ = catalog[X86_CORE]
    require(machine == arch, 'Core edition architecture mismatch')
    product = TOOLS.parent / 'products' / X86_CORE
    spec = tomllib.loads((product / 'product.toml').read_text())['product']
    contract = x86_product()
    guest = contract['identity_of'](version, spec['board'], spec['form'])
    archive = {name.decode('ascii'): data for name, _, data in entries}
    binaries = {'bin/bsh', *('bin/' + n for n in contract['CHILDREN'])}
    require(archive.keys() == binaries | {'.berryver', 'etc/x86-exec.manifest', 'etc/motd', 'etc/profile.bsh'}
            and archive['etc/motd'] == contract['MOTD']
            and archive['etc/profile.bsh'] == (product / 'profile.bsh').read_bytes(), 'wrong Core product')
    for name, mode, data in entries:
        require(mode & 0o170000 == 0o100000, 'expected regular Core files')
        if name.startswith(b'bin/'):
            require(mode & 0o111, 'non-executable Core program')
            elf_machine(data, elf, name.decode())
    stamp = archive['.berryver'].decode('ascii')
    manifest = archive['etc/x86-exec.manifest'].decode('ascii')
    contract['check_archive'](dict(berryver=stamp, manifest=manifest), guest)
    for row in manifest.splitlines():
        name, length, *_ = row.split()
        require(len(archive['bin/' + name]) == int(length), 'Core program length mismatch')
    return dict(identity, variant=X86_CORE, edition=f'{edition}-{machine}', product=spec['name'],
                guest=guest, berryver=stamp)


def is_bsh(identity):
    return identity.get('variant') == BSH_VARIANT


def steps_for(identity, token):
    if is_bsh(identity):
        return bsh_steps(token)
    if identity.get('variant') == X86_CORE:
        # The manifest has sysinfo but no external echo; use the bsh builtin.
        commands = ['', 'sysinfo', 'type guifbd', 'echo ' + token, 'cat .berryver']
    else:
        commands = ['', 'type bsh', 'type guifbd', 'run echo ' + token, 'free']
    return [{'command': c, 'file': f'{i}.ppm'} for i, c in enumerate(commands)]


def template(identity, platform, token):
    return dict(identity, **dict.fromkeys(topology_fields(identity), ''), platform=platform,
                boot='cold-uefi-disk-only', overlay='disposable', firmware_vars='fresh',
                input='foreground-keyboard', serial_input=False, conditions_confirmed=False,
                steps=[dict(step, sha256='', lines=[])
                       for step in steps_for(identity, token)])


def topology_fields(identity):
    fields = ('version', 'host_arch', 'controller')
    return fields + ('firmware',) if identity.get('variant') == X86_CORE else fields


def bsh_binding_from_bundle(bundle):
    """Read only the already-verified three-file artifact for verify mode.

    The full bsh_artifact gate runs once during prepare. Verify mode checks the
    immutable binding and file hashes but does not repeat FAT/CPIO/session work.
    """
    require(not bundle.is_symlink() and bundle.is_dir(), 'invalid bsh bundle')
    members = list(bundle.iterdir())
    images = [p for p in members if p.suffix == '.img']
    require({p.name for p in members} == {'manifest.json', 'SHA256SUMS.txt', *(p.name for p in images)}
            and len(images) == 1 and all(not p.is_symlink() for p in members),
            'wrong bsh bundle membership')
    manifest_path = bundle / 'manifest.json'
    manifest = load(manifest_path)
    require(manifest.get('schema') == BSH_SCHEMA and manifest.get('format') == 'raw'
            and manifest.get('firmware') == 'UEFI' and manifest.get('architecture') == 'x86_64'
            and manifest.get('variant') == BSH_VARIANT and manifest.get('release') is False,
            'wrong bsh artifact identity')
    commit = manifest.get('commit')
    require(isinstance(commit, str) and re.fullmatch('[0-9a-f]{40}', commit), 'wrong bsh commit')
    disk = images[0]
    require(disk.stat().st_size == BSH_SIZE, 'expected 4 MiB bsh disk')
    disk_hash = digest(disk)
    require(manifest.get('sha256') == disk_hash and manifest.get('bytes') == BSH_SIZE,
            'bsh disk binding mismatch')
    components = manifest.get('components')
    require(isinstance(components, dict) and set(components) == set(BSH_COMPONENTS),
            'wrong bsh component set')
    components = {name: components[name] for name in BSH_COMPONENTS}
    for name in BSH_COMPONENTS:
        row = components[name]
        require(isinstance(row, dict) and set(row) == {'version', 'sha256', 'bytes'}
                and isinstance(row['version'], str) and row['version']
                and isinstance(row['bytes'], int) and row['bytes'] > 0
                and isinstance(row['sha256'], str) and re.fullmatch('[0-9a-f]{64}', row['sha256']),
                f'wrong bsh component: {name}')
    manifest_hash = digest(manifest_path)
    return {
        'schema': BSH_SCHEMA,
        'commit': commit,
        'manifest_sha256': manifest_hash,
        'disk': disk_hash,
        'architecture': manifest['architecture'],
        'variant': manifest['variant'],
        'format': manifest['format'],
        'firmware': manifest['firmware'],
        'release': manifest['release'],
        'components': components,
    }


def bsh_binding_for_prepare(bundle, logs, commit):
    # This is the only place the expensive existing bsh gate is called.
    import bsh_artifact as artifact
    require(not bundle.is_symlink() and not logs.is_symlink(), 'linked bsh input')
    identity = artifact.source(commit)
    pin = artifact.H((bundle / 'manifest.json').read_bytes())
    result = artifact.verify(bundle, logs, commit, pin, identity)
    binding = bsh_binding_from_bundle(bundle)
    require(result['schema'] == binding['schema'] and result['commit'] == binding['commit']
            and result['manifest_sha256'] == binding['manifest_sha256']
            and result['disk'] == binding['disk'], 'bsh gate/binding mismatch')
    return binding


def bsh_identity(commit, binding):
    return dict(schema='berry.core-window.v1', commit=commit, sha256=binding['disk'],
                arch='x86_64', variant=BSH_VARIANT, artifact=binding)


def prepare(root, identity):
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    if is_bsh(identity):
        tokens = {platform: [secrets.token_hex(4) for _ in range(3)] for platform in PLATFORMS}
    else:
        tokens = {platform: secrets.token_hex(12) for platform in PLATFORMS}
    (root / 'plan.json').write_text(json.dumps(dict(identity, tokens=tokens), indent=2) + '\n')
    for platform, token in tokens.items():
        dst = root / platform
        dst.mkdir()
        (dst / 'receipt.json').write_text(json.dumps(template(identity, platform, token), indent=2) + '\n')
    return {'state': 'pending-capture', 'tokens': tokens}


@cache
def x86_gop():
    gop = runpy.run_path(str(TOOLS / 'smoke-berrydump-x86.py'))
    return gop, gop['load_confont']()


def check_x86_screen(size, body, transcript):
    """Match the cumulative boot banner, product MOTD, dialogue and waiting cursor."""
    width, height = size
    require(640 <= width <= 4096 and 200 <= height <= 2160, 'bad GOP dimensions')
    gop, font = x86_gop()
    ink = gop['DEFAULT_INK']
    lines = [gop['BANNER_SEGMENTS'], b'', *x86_product()['MOTD'].splitlines(),
             *(line.encode() for line in transcript[:-1]), [(transcript[-1].encode(), ink), (None, ink)]]
    # 8x16 cells. At 640px only the ASCII tail of the MOTD wraps; small
    # windows scroll whole rows. Pad to the screen edge to reject suffixes.
    span = min(160, width // 8) * 8 * 3
    rows = []
    for line in lines:
        segments = line if isinstance(line, list) else [(line, ink)]
        glyphs = list(gop['render_line_rows'](segments, font))
        for start in range(0, len(glyphs[0]), span):
            rows.extend(row[start:start + span].ljust(width * 3, b'\0') for row in glyphs)
    visible = rows[-(height // 16) * 16:]
    require(body == b''.join(visible).ljust(len(body), b'\0'), 'Core GOP glyphs differ')


def pixels(path, expected, transcript=None):
    require(regular(path).stat().st_size <= 32 * 1024**2, 'oversized frame')
    frame = path.read_bytes()
    require(hashlib.sha256(frame).hexdigest() == expected, f'wrong digest: {path}')
    header = re.match(rb'P6\s+([0-9]{1,5})\s+([0-9]{1,5})\s+255\s', frame)
    require(header, 'expected binary P6 RGB')
    size = tuple(map(int, header.groups()))
    body = memoryview(frame)[header.end():]
    require(min(size) >= 200 and len(body) == 3 * size[0] * size[1], 'bad frame dimensions')
    if transcript is not None:
        check_x86_screen(size, body, transcript)
    return size, hashlib.sha256(body).digest()


def expected_lines(identity, index, step, token, lines=None):
    if is_bsh(identity):
        if index == 0 or index in (3, 6):
            return [PROMPT]
        if index in (1, 2, 5):
            value = token[index == 2 and 1 or index == 5 and 2 or 0]
            return [PROMPT + step['command'], value, PROMPT]
        if index == 4:
            return [PROMPT + step['command'], '1  history', PROMPT]
        raise ValueError('unknown bsh step')
    if index == 0:
        return [PROMPT]
    command = PROMPT + step['command']
    if identity.get('variant') == X86_CORE:
        if index == 1:
            return [command, *(s.decode() for s in x86_product()['identity_lines'](identity['guest'])), PROMPT]
        if index == 4:  # The stamp has no trailing LF.
            return [command, identity['berryver'] + PROMPT]
    if index == 4:
        require(isinstance(lines, list) and len(lines) == 3 and isinstance(lines[1], str)
                and MEM.fullmatch(lines[1]), 'invalid free output')
        return [command, lines[1], PROMPT]
    return [command, (None, 'bsh is /bin/bsh', 'guifbd not found', token)[index], PROMPT]


def verify_bsh_receipt(receipt, expected, steps, token, folder, global_challenges):
    require(receipt.get('conditions_confirmed') is True and receipt.get('serial_input') is False,
            'cold boot and foreground conditions not confirmed')
    frames = set()
    size = None
    for index, (step, spec) in enumerate(zip(steps, expected['steps'], strict=True)):
        require(isinstance(step, dict) and step.keys() == spec.keys()
                and step['command'] == spec['command'] and step['file'] == spec['file'], 'bad bsh step')
        require(step['lines'] == expected_lines(expected, index, spec, token),
                f'{expected["platform"]}: bsh transcription mismatch at step {index}')
        shape, rgb = pixels(folder / spec['file'], step['sha256'])
        require(size in (None, shape), 'resized window')
        size = shape
        if index in (3, 6):
            # A clean prompt after an exit may be pixel-identical within one platform.
            continue
        require(rgb not in frames and rgb not in global_challenges, 'reused challenge/result frame')
        frames.add(rgb)
        if index in (1, 2, 5):
            global_challenges.add(rgb)
    return len(steps)


def verify(root, identity, bundle=None):
    require(not root.is_symlink(), 'linked evidence directory')
    if is_bsh(identity):
        require(bundle is not None, 'bsh bundle required')
        actual = bsh_binding_from_bundle(bundle)
        require(actual == identity.get('artifact'), 'bsh binding drift')
    plan = load(root / 'plan.json')
    tokens = plan.pop('tokens', None)
    require(plan == identity and isinstance(tokens, dict) and tokens.keys() == set(PLATFORMS), 'wrong plan')
    frames = 0
    global_challenges = set()
    x86 = identity.get('variant') == X86_CORE
    if is_bsh(identity):
        used = []
        for value in tokens.values():
            require(isinstance(value, list) and len(value) == 3
                    and all(isinstance(t, str) and re.fullmatch('[0-9a-f]{8}', t) for t in value),
                    'bad bsh challenges')
            used.extend(value)
        require(len(set(used)) == 6, 'independent bsh challenges required')
    else:
        require(all(isinstance(v, str) and re.fullmatch('[0-9a-f]{24}', v) for v in tokens.values())
                and len(set(tokens.values())) == 2, 'independent challenges required')
    for platform in PLATFORMS:
        token = tokens[platform]
        folder = root / platform
        require(not folder.is_symlink(), 'linked platform directory')
        receipt = load(folder / 'receipt.json')
        expected = template(identity, platform, token)
        require(receipt.get('conditions_confirmed') is True and receipt.get('serial_input') is False,
                'cold boot and foreground conditions not confirmed')
        expected['conditions_confirmed'] = True
        for field in topology_fields(identity):
            value = receipt.get(field)
            require(isinstance(value, str) and value.strip(), f'missing {field}')
            expected[field] = value
        if x86:
            require(re.fullmatch(r'[0-9]+(?:\.[0-9]+)+(?:r[0-9]+)?', receipt['version'])
                    and receipt['host_arch'].lower() in ('x86_64', 'amd64'), 'expected external x86 VM version and host')
            # The platform is already fixed by prepare. Do not ask the user to
            # repeat it; reject incompatible evidence in the actual fields.
            topology = receipt['controller'] + ' ' + receipt['firmware']
            other = r'virtual[\s_-]*box|vbox' if platform == 'vmware' else r'vm[\s_-]*ware'
            require(not re.search(other, topology, re.I), f'{platform}: conflicting hypervisor in topology')
            require(not re.search(r'qemu|tcg|qmp|headless', topology, re.I),
                    'simulator or headless evidence is not a foreground window')
        steps = receipt.pop('steps', None)
        wanted = expected.pop('steps')
        require(receipt == expected and isinstance(steps, list) and len(steps) == len(wanted),
                f'{platform}: identity, topology or step count mismatch')
        if is_bsh(identity):
            frames += verify_bsh_receipt(receipt | {'platform': platform, 'steps': steps},
                                         expected | {'platform': platform, 'steps': wanted},
                                         steps, token, folder, global_challenges)
            continue
        transcript = []
        seen = set()
        size = None
        for i, (step, spec) in enumerate(zip(steps, wanted, strict=True)):
            require(isinstance(step, dict) and step.keys() == spec.keys()
                    and step['command'] == spec['command'] and step['file'] == spec['file'], 'bad step')
            lines = step['lines']
            require(lines == expected_lines(identity, i, spec, token, lines),
                    f'{platform}: transcription mismatch at step {i}')
            if x86:
                transcript[-1:] = lines  # the previous prompt is now the command line
            shape, rgb = pixels(folder / spec['file'], step['sha256'], transcript if x86 else None)
            require(size in (None, shape) and rgb not in seen and rgb not in global_challenges,
                    'reused frame or resized window')
            size = shape
            seen.add(rgb)
            # Both native windows may be identical until the random challenge.
            if not x86 or i >= 3:
                global_challenges.add(rgb)
            frames += 1
    result = dict(identity, state='review-required', frames=frames, boot_verified=False)
    if x86:
        result['keyboard_verified'] = False
    return result


def calibration_dialogue(identity, token):
    """Use the same commands and pixel expectations as the manual plan."""
    require(identity.get('variant') == X86_CORE, 'calibrate needs the x86_64 Core raw image')
    transcript = []
    for i, step in enumerate(steps_for(identity, token)):
        transcript[-1:] = expected_lines(identity, i, step, token)
        yield step['command'], tuple(transcript)


def calibrate(root, identity, image, code, variables):
    require(code and variables, 'calibrate requires --ovmf-code and --ovmf-vars')
    token = secrets.token_hex(12)
    dialogue = list(calibration_dialogue(identity, token))
    require(not root.exists() and not root.is_symlink(), 'use a fresh calibration output')
    gop, _ = x86_gop()
    halt = runpy.run_path(str(TOOLS / 'smoke-bsh-input.py'))['require_halt']
    drive = gop['drive']
    hashes = []
    shape = None
    with tempfile.TemporaryDirectory(prefix='berry-gop-') as tmp:
        work = Path(tmp)
        sock, ppm, serial = work / 'qmp', work / 'screen.ppm', work / 'serial'
        var = work / 'vars.fd'
        shutil.copyfile(variables, var)
        cmd = ['qemu-system-x86_64', '-machine', 'q35', '-m', '256M', '-accel', 'tcg',
               '-display', 'none', '-monitor', 'none', '-nic', 'none', '-no-reboot',
               '-serial', f'file:{serial}', '-qmp', f'unix:{sock},server=on,wait=off',
               '-drive', f'if=pflash,format=raw,readonly=on,file={drive(code)}',
               '-drive', f'if=pflash,format=raw,file={drive(var)}',
               '-drive', f'if=none,id=os,format=raw,snapshot=on,file={drive(image)}',
               '-device', 'ide-hd,drive=os,bus=ide.0,bootindex=0']
        with subprocess.Popen(cmd, stdin=subprocess.DEVNULL) as vm:
            try:
                for index, (command, transcript) in enumerate(dialogue):
                    if command:
                        gop['send_keyboard'](sock, command.encode('ascii'))
                    wanted = '\n'.join(transcript).encode('ascii')
                    until = time.monotonic() + 75
                    while vm.poll() is None and time.monotonic() < until:
                        if serial.is_file():
                            require(serial.stat().st_size <= 1024**2, 'serial log exceeded 1 MiB')
                            raw = serial.read_bytes().replace(b'\r\n', b'\n')
                            if raw.endswith(wanted):
                                break
                        time.sleep(.05)
                    else:
                        raise ValueError(f'Core command or prompt missing at step {index}')
                    halt(sock)
                    gop['qmp_session'](sock, lambda req: req('screendump', {'filename': str(ppm.absolute())}))
                    sha = digest(ppm)
                    observed, _ = pixels(ppm, sha, transcript)
                    require(shape in (None, observed) and sha not in hashes, 'unexpected GOP frame reuse or resize')
                    hashes.append(sha)
                    shape = observed
                    ppm.unlink()
            finally:
                if vm.poll() is None:
                    vm.terminate()
                    try:
                        vm.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        vm.kill()
                        vm.wait()
        serial_hash = digest(serial)
    require(digest(image) == identity['sha256'], 'source image changed')
    report = dict(schema='berry.core-gop-calibration.v1', state='PASS', runtime='QEMU/q35/OVMF/TCG/SATA',
                  input='QMP', disk=identity, firmware_sha256=digest(code), vars_sha256=digest(variables),
                  challenge=token, dimensions=shape, ppm_sha256=hashes, serial_sha256=serial_hash,
                  external_foreground='NOT_PROVEN', hardware='NOT_PROVEN')
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    (root / 'calibration.json').write_text(json.dumps(report, indent=2) + '\n')
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=('prepare', 'verify', 'calibrate'))
    parser.add_argument('--ovmf-code', type=Path)
    parser.add_argument('--ovmf-vars', type=Path)
    parser.add_argument('--arch', choices=ARCHITECTURES, default='aarch64')
    parser.add_argument('--image', type=Path)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--sha256')
    parser.add_argument('--bsh-bundle', type=Path)
    parser.add_argument('--bsh-logs', type=Path)
    args = parser.parse_args()
    require(re.fullmatch('[0-9a-f]{40}', args.commit), 'expected full commit')
    bsh = args.bsh_bundle is not None or args.bsh_logs is not None
    require(not (args.image and bsh), 'choose image or bsh bundle')
    if args.operation == 'calibrate':
        require(not bsh and args.arch == 'x86_64', 'calibrate requires x86_64 Core')
    else:
        require(not (args.ovmf_code or args.ovmf_vars), 'firmware flags are for calibration only')
    if bsh:
        require(args.arch == 'x86_64', 'bsh binding requires x86_64')
        if args.operation == 'prepare':
            require(args.bsh_bundle is not None and args.bsh_logs is not None, 'prepare needs bsh bundle and logs')
            binding = bsh_binding_for_prepare(args.bsh_bundle, args.bsh_logs, args.commit)
        else:
            require(args.bsh_bundle is not None and args.bsh_logs is None, 'verify takes bsh bundle only')
            binding = bsh_binding_from_bundle(args.bsh_bundle)
            require(binding['commit'] == args.commit, 'bsh commit mismatch')
        identity = bsh_identity(args.commit, binding)
        action = prepare if args.operation == 'prepare' else lambda root, ident: verify(root, ident, args.bsh_bundle)
    else:
        require(args.image is not None and isinstance(args.sha256, str), 'raw mode needs image and sha256')
        identity = raw_identity(args.image, args.arch, args.commit, args.sha256)
        if args.operation == 'calibrate':
            print(json.dumps(calibrate(args.output, identity, args.image, args.ovmf_code, args.ovmf_vars), sort_keys=True))
            return
        action = prepare if args.operation == 'prepare' else lambda root, ident: verify(root, ident)
    print(json.dumps(action(args.output, identity), sort_keys=True))


if __name__ == '__main__':
    try:
        main()
    except (ValueError, OSError, RuntimeError, RecursionError, ImportError, LedgerError) as error:
        sys.exit(f'core-window: {error}')
