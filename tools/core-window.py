#!/usr/bin/env python3
"""Prepare or cross-check two foreground Core evidence sets.

The generic shell mode validates the product-shell receipt shape. The
``experimental-bsh`` mode binds a previously verified, non-shipping bsh
artifact without re-running its static gate or pretending that a screenshot
is a boot certificate.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import secrets
import sys

from image_arch import ARCHITECTURES, verify_image_arch
from release_assets import digest, regular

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


def generic_steps(token):
    return [{'command': c, 'file': f'{i}.ppm'} for i, c in enumerate(
        ['', 'type bsh', 'type guifbd', 'run echo ' + token, 'free'])]


def is_bsh(identity):
    return identity.get('variant') == BSH_VARIANT


def steps_for(identity, token):
    return bsh_steps(token) if is_bsh(identity) else generic_steps(token)


def template(identity, platform, token):
    return dict(identity, platform=platform, version='', controller='', host_arch='',
                boot='cold-uefi-disk-only', overlay='disposable', firmware_vars='fresh',
                input='foreground-keyboard', serial_input=False, conditions_confirmed=False,
                steps=[dict(step, sha256='', lines=[])
                       for step in steps_for(identity, token)])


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


def pixels(path, expected):
    require(regular(path).stat().st_size <= 32 * 1024**2, 'oversized frame')
    frame = path.read_bytes()
    require(hashlib.sha256(frame).hexdigest() == expected, f'wrong digest: {path}')
    header = re.match(rb'P6\s+([0-9]{1,5})\s+([0-9]{1,5})\s+255\s', frame)
    require(header, 'expected binary P6 RGB')
    size = tuple(map(int, header.groups()))
    body = memoryview(frame)[header.end():]
    require(min(size) >= 200 and len(body) == 3 * size[0] * size[1], 'bad frame dimensions')
    return size, hashlib.sha256(body).digest()


def expected_lines(identity, index, step, token, answers=None):
    if is_bsh(identity):
        if index == 0 or index in (3, 6):
            return [PROMPT]
        if index in (1, 2, 5):
            value = token[index == 2 and 1 or index == 5 and 2 or 0]
            return [PROMPT + step['command'], value, PROMPT]
        if index == 4:
            return [PROMPT + step['command'], '1  history', PROMPT]
        raise ValueError('unknown bsh step')
    if index == 4:
        require(isinstance(answers, list) and isinstance(answers[1], str), 'invalid free output')
        return [PROMPT + step['command'], answers[1], PROMPT]
    return [PROMPT] if index == 0 else [PROMPT + step['command'], answers[index], PROMPT]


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
        for field in ('version', 'host_arch', 'controller'):
            value = receipt.get(field)
            require(isinstance(value, str) and value.strip(), f'missing {field}')
            expected[field] = value
        steps = receipt.pop('steps', None)
        wanted = expected.pop('steps')
        require(receipt == expected and isinstance(steps, list) and len(steps) == len(wanted),
                f'{platform}: identity, topology or step count mismatch')
        if is_bsh(identity):
            frames += verify_bsh_receipt(receipt | {'platform': platform, 'steps': steps},
                                         expected | {'platform': platform, 'steps': wanted},
                                         steps, token, folder, global_challenges)
            continue
        answers = [None, 'bsh is /bin/bsh', 'guifbd not found', token, None]
        seen = set()
        size = None
        for i, (step, spec) in enumerate(zip(steps, wanted, strict=True)):
            require(isinstance(step, dict) and step.keys() == spec.keys()
                    and step['command'] == spec['command'] and step['file'] == spec['file'], 'bad step')
            lines = step['lines']
            if i == 4:
                require(isinstance(lines, list) and len(lines) == 3 and isinstance(lines[1], str)
                        and MEM.fullmatch(lines[1]), 'invalid free output')
                answers[i] = lines[1]
            require(lines == ([PROMPT] if not i else [PROMPT + spec['command'], answers[i], PROMPT]),
                    f'{platform}: transcription mismatch at step {i}')
            shape, rgb = pixels(folder / spec['file'], step['sha256'])
            require(size in (None, shape) and rgb not in seen and rgb not in global_challenges,
                    'reused frame or resized window')
            size = shape
            seen.add(rgb)
            global_challenges.add(rgb)
            frames += 1
    return dict(identity, state='review-required', frames=frames, boot_verified=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=('prepare', 'verify'))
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
        require(args.image is not None and isinstance(args.sha256, str), 'generic mode needs image and sha256')
        require(args.image.suffix == '.img' and digest(args.image) == args.sha256, 'wrong raw disk')
        verify_image_arch(args.image, args.arch, 'shell')
        identity = dict(schema='berry.core-window.v1', commit=args.commit, sha256=args.sha256, arch=args.arch)
        action = prepare if args.operation == 'prepare' else lambda root, ident: verify(root, ident)
    print(json.dumps(action(args.output, identity), sort_keys=True))


if __name__ == '__main__':
    try:
        main()
    except (ValueError, OSError, RecursionError, ImportError) as error:
        sys.exit(f'core-window: {error}')
