#!/usr/bin/env python3
"""Prepare or cross-check two foreground Core evidence sets. Never certify a VM boot."""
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


def commands(token):
    return ['', 'type bsh', 'type guifbd', 'run echo ' + token, 'free']


def template(identity, platform, token):
    return dict(identity, platform=platform, version='', controller='', host_arch='',
                boot='cold-uefi-disk-only', overlay='disposable', firmware_vars='fresh',
                input='foreground-keyboard', serial_input=False, conditions_confirmed=False,
                steps=[dict(command=c, file=f'{i}.ppm', sha256='', lines=[])
                       for i, c in enumerate(commands(token))])


def prepare(root, identity):
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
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


def verify(root, identity):
    require(not root.is_symlink(), 'linked evidence directory')
    plan = load(root / 'plan.json')
    tokens = plan.pop('tokens', None)
    require(plan == identity and isinstance(tokens, dict) and tokens.keys() == set(PLATFORMS), 'wrong plan')
    require(all(isinstance(v, str) and re.fullmatch('[0-9a-f]{24}', v) for v in tokens.values())
            and len(set(tokens.values())) == 2, 'independent challenges required')
    frames = set()
    challenge_frames = set()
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
            require(size in (None, shape) and rgb not in seen, 'reused frame or resized window')
            size = shape
            seen.add(rgb)
            if i >= 3:
                require(rgb not in frames, 'challenge or result pixels shared across platforms')
                challenge_frames.add(rgb)
            else:
                require(rgb not in challenge_frames, 'challenge or result pixels shared across platforms')
            frames.add(rgb)
    return dict(identity, state='review-required', frames=len(PLATFORMS) * len(commands('')), boot_verified=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=('prepare', 'verify'))
    parser.add_argument('--arch', choices=ARCHITECTURES, default='aarch64')
    parser.add_argument('--image', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--sha256', required=True)
    args = parser.parse_args()
    require(re.fullmatch('[0-9a-f]{40}', args.commit), 'expected full commit')
    require(args.image.suffix == '.img' and digest(args.image) == args.sha256, 'wrong raw disk')
    verify_image_arch(args.image, args.arch, 'shell')
    identity = dict(schema='berry.core-window.v1', commit=args.commit, sha256=args.sha256, arch=args.arch)
    action = prepare if args.operation == 'prepare' else verify
    print(json.dumps(action(args.output, identity), sort_keys=True))


if __name__ == '__main__':
    try:
        main()
    except (ValueError, OSError, RecursionError) as error:
        sys.exit(f'core-window: {error}')
