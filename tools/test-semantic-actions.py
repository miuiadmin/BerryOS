#!/usr/bin/env python3
"""Real CLI, synthetic P0 and independent TE golden. Never starts a guest."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import runpy
import struct
import subprocess
import tempfile


def encode(doc):
    return json.dumps(doc, ensure_ascii=False, separators=(',', ':')).encode()


def record(node, role=6, actions=0, state=1, parent=0):
    # Same label and bounds for all nodes: geometry and text cannot identify a target.
    return struct.pack('<II4H4B32s', node, parent, 4, 4, 120, 40, role, actions, state, 4, b'same')


def consumer_cli_matrix(cli, root):
    """Exercise the thin host-fixture consumer CLI, never a guest transport."""
    input_record = bytearray.fromhex(
        '010000000000000000000000c800300002020106'
        '5365617263680000000000000000000000000000000000000000000000000000')
    # The live fixture snapshot advertises Activate; the planned input frame
    # carries the independently granted Focus+TextEdit and focused state.
    input_record[17] = 9
    input_record[18] = 3
    input_frame = struct.pack('<Q', 1) + bytes(input_record)
    page_record = bytes.fromhex(
        '020000000100000000000000400101000602010470616765'
        '00000000000000000000000000000000000000000000000000000000')
    page_frame = struct.pack('<Q', 2) + page_record

    def invoke(kind, request, context, frame, expected):
        req = root / f'{kind}-consume-request.json'
        ctx = root / f'{kind}-consume-context.json'
        cap = root / f'{kind}-consume-frame.bin'
        req.write_bytes(request if isinstance(request, bytes) else encode(request))
        ctx.write_bytes(context if isinstance(context, bytes) else encode(context))
        cap.write_bytes(frame)
        command = [cli, '--json', 'semantic-action-consume', '--fixture', kind,
                   '--request', req, '--context', ctx, '--frame', cap]
        result = subprocess.run(command, cwd=root, timeout=5, capture_output=True)
        if result.returncode != expected:
            raise AssertionError((kind, request, context, result))
        try:
            receipt = json.loads(result.stdout)
        except json.JSONDecodeError as exc:
            raise AssertionError((kind, result.stdout, result.stderr)) from exc
        if expected == 0:
            if (receipt.get('status') != 'consumed'
                    or receipt.get('target') != 'host_fixture'
                    or receipt.get('guest_dispatch') != 'NOT_RUN'
                    or receipt.get('guest_dispatch_reason')
                    != 'GUI8 has no semantic action consumer'):
                raise AssertionError(receipt)
        elif receipt.get('t') != 'error' or receipt.get('code') != 7:
            raise AssertionError(receipt)

    input_request = {'schema': 'berry.semantic-action.v1', 'seq': 4, 'frame_id': 1,
                     'node_id': 1, 'action': {'kind': 'input', 'text': 'new'}}
    input_context = {'schema': 'berry.semantic-action-context.v1', 'form': 'desktop',
                     'screen_on': True, 'gui8': True, 'production': False,
                     'frame_sha256': sha256(input_frame).hexdigest(), 'node_id': 1,
                     'capability': 'text-edit'}
    invoke('input', input_request, input_context, input_frame, 0)

    swipe_request = {'schema': 'berry.semantic-action.v1', 'seq': 4, 'frame_id': 2,
                     'node_id': 2, 'action': {'kind': 'swipe', 'direction': 'left'}}
    swipe_context = {'schema': 'berry.semantic-action-context.v1', 'form': 'desktop',
                     'screen_on': True, 'gui8': True, 'production': False,
                     'frame_sha256': sha256(page_frame).hexdigest(), 'node_id': 2,
                     'capability': 'swipe'}
    invoke('swipe', swipe_request, swipe_context, page_frame, 0)

    # Each reject is a complete operation failure; no receipt may claim a
    # consumed action after malformed, over-cap, stale, or wrong-gate input.
    invoke('input', b'[', input_context, input_frame, 7)
    invoke('input', encode(input_request).ljust(1025), input_context, input_frame, 7)
    stale = bytearray(input_frame)
    stale[0] ^= 1
    invoke('input', input_request, input_context, stale, 7)
    for mutation in ({'capability': 'swipe'}, {'form': 'watch'},
                     {'form': 'server-headless'}, {'screen_on': False}):
        invoke('input', input_request, dict(input_context, **mutation), input_frame, 7)


def self_test():
    cli = runpy.run_path(str(Path(__file__).with_name('smoke-test-plan.py')))['build_cli']()
    header = struct.pack('<Q', 41)
    editor = record(17, role=2, actions=9, state=3, parent=23)
    page = record(23)
    frame = header + page + editor
    gate = {'schema': 'berry.semantic-action-context.v1', 'form': 'desktop', 'screen_on': True,
            'gui8': True, 'production': False, 'frame_sha256': sha256(frame).hexdigest()}
    base = {'schema': 'berry.semantic-action.v1', 'seq': 4, 'frame_id': 41}
    text = '输入Berry'
    edit = dict(base, node_id=17, action={'kind': 'input', 'text': text})
    swipe = dict(base, node_id=23, action={'kind': 'swipe', 'direction': 'left'})
    text_grant = dict(gate, node_id=17, capability='text-edit')
    page_grant = dict(gate, node_id=23, capability='swipe')
    accepted = rejected = 0

    with tempfile.TemporaryDirectory(prefix='berry-actions-') as tmp:
        root = Path(tmp)
        req, ctx, capture = (root / name for name in ('request.json', 'context.json', 'frame.bin'))

        def check(request, context, data=frame, *, expected=None):
            nonlocal accepted, rejected
            req.write_bytes(request if isinstance(request, bytes) else encode(request))
            ctx.write_bytes(context if isinstance(context, bytes) else encode(context))
            if data is None:
                # A premature frame read would return 6 instead of admission error 7.
                capture.unlink(missing_ok=True)
            else:
                capture.write_bytes(data)
            command = [cli, 'semantic-action', '--json', '--request', req, '--context', ctx, '--frame', capture]
            code = 7 if expected is None else 0
            result = subprocess.run(command, cwd=root, timeout=5, capture_output=True)
            if result.returncode != code or text.encode() in result.stdout + result.stderr:
                raise AssertionError((request, context, result))
            receipt = json.loads(result.stdout)
            if expected is None:
                if receipt.get('t') != 'error' or receipt.get('code') != 7 or 'action' in receipt:
                    raise AssertionError(receipt)
                rejected += 1
            else:
                if receipt != expected or subprocess.check_output(command, cwd=root, timeout=5) != result.stdout:
                    raise AssertionError((receipt, expected))
                accepted += 1

        def positive(request, context, action, data=frame):
            reason = ('GUI8 SEMDISPATCH is Activate-only; signed TextEdit requires a non-GUI8 session'
                      if action['kind'] == 'input' else
                      'GUI8 SEMDISPATCH has no Swipe; Adjust and pointer gestures are distinct actions')
            check(request, context, data, expected={
                'v': 1, 't': 'semantic_action', 'schema': 'berry.semantic-action-receipt.v1',
                'source': 'offline-file', 'status': 'planned', 'dispatch': 'node-id',
                'seq': 4, 'frame_id': 41, 'frame_sha256': sha256(data).hexdigest(),
                'form': 'desktop', 'capability': context['capability'], 'node_id': context['node_id'],
                'action': action, 'sent': False, 'guest_confirmed': False, 'guest': 'NOT_PROVEN',
                'reason': reason})

        for value in ('x', text, '莓' * 10 + 'ab'):
            raw = value.encode()
            wire = struct.pack('<4sIIH', b'TE\x01\0', 4, 17, len(raw)) + raw
            positive(dict(edit, action={'kind': 'input', 'text': value}), text_grant,
                     {'kind': 'input', 'bytes': len(raw), 'te_sha256': sha256(wire).hexdigest()})
        for direction in ('left', 'right'):
            action = {'kind': 'swipe', 'direction': direction}
            positive(dict(swipe, action=action), page_grant, action)
        full = frame + b''.join(record(i) for i in range(100, 138))
        positive(encode(swipe).ljust(1024), dict(page_grant, frame_sha256=sha256(full).hexdigest()),
                 swipe['action'], full)

        for request, grant in ((edit, text_grant), (swipe, page_grant)):
            for mutation in ({'form': 'watch'}, {'form': 'server-headless'}, {'form': 'phone'},
                             {'form': 'tablet'}, {'screen_on': False}, {'production': True},
                             {'gui8': False}, {'capability': 'adjust'}, {'capability': 'activate'},
                             {'capability': 'read'}, {'node_id': 99}, {'schema': 'unknown'}):
                check(request, dict(grant, **mutation), None)
            for key in grant:
                check(request, {k: v for k, v in grant.items() if k != key}, None)
            for mutation in ({'seq': 0}, {'node_id': 0}, {'node_id': True}, {'node_id': 1 << 32},
                             {'frame_id': 0}, {'frame_id': 40}, {'schema': 'v2'}, {'x': 1},
                             {'action': dict(request['action'], y=0)}, {'capability': grant['capability']}):
                check(dict(request, **mutation), grant)
            check(dict(request, node_id=99), dict(grant, node_id=99))
            check(request, dict(grant, capability='swipe' if grant == text_grant else 'text-edit'), None)
            check(request, dict(grant, y=0), None)
            check(request, dict(grant, frame_sha256='0' * 64))
            check(request, encode(grant).ljust(1025))
            check(request, encode(grant).replace(b'{', b'{"production":true,', 1))
            for raw in (encode(request).ljust(1025), encode(request) + b'{}', encode(request)[:-1],
                        encode(list(request.values())), encode(request).replace(b'{', b'{"node_id":1,', 1)):
                check(raw, grant)
            for bad in (header, frame[:-1], frame + page, frame + record(7, actions=16),
                        frame + record(7, parent=8) + record(8, parent=7), full + record(140)):
                check(request, dict(grant, frame_sha256=sha256(bad).hexdigest()), bad)

        for bad in ('', 'a' * 33, '莓' * 11, text + '\0', 'a\nb', '\x7f', '\u0085', '\u2028', '\u2029',
                    'SEMDISPATCH 23', 'BUISWAP', None, ['text'], 7):
            check(dict(edit, action={'kind': 'input', 'text': bad}), text_grant)
        check(encode(edit).replace(text.encode(), b'\xff'), text_grant)
        check(encode(edit).replace(b'"text":', b'"text":"other","text":'), text_grant)
        check(dict(edit, action=dict(edit['action'], direction='left')), text_grant)
        for bad in ('up', 'down', 'LEFT', '', ['left'], {'left': None}, 1, None):
            check(dict(swipe, action={'kind': 'swipe', 'direction': bad}), page_grant)
        for bad in ({'text': text}, {'distance': 0}, {'duration_ms': 42}, {'kind': 'adjust'}):
            check(dict(swipe, action=dict(swipe['action'], **bad)), page_grant)
        for bad in (record(17, 2, 9, 1), record(17, 2, 9, 2), record(17, 2, 9, 7),
                    record(17, 2, 1, 3), record(17, 2, 8, 3), record(17, 1, 9, 3),
                    editor + record(31, 2, 9, 3)):
            data = header + page + bad
            check(edit, dict(text_grant, frame_sha256=sha256(data).hexdigest()), data)
        for bad in (record(23, 1, 2), record(23, state=0), record(23, state=5)):
            data = header + bad + editor
            check(swipe, dict(page_grant, frame_sha256=sha256(data).hexdigest()), data)
        # A signed Adjust projection would advertise bit 4, still not a Swipe grant.
        data = header + record(23, actions=4)
        check(swipe, dict(page_grant, capability='adjust', frame_sha256=sha256(data).hexdigest()), data)

        consumer_cli_matrix(cli, root)

    print(f'PASS semantic actions: {accepted} deterministic plans, {rejected} rejections; host only')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true', required=True)
    parser.parse_args()
    self_test()
