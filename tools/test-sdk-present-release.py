#!/usr/bin/env python3
"""核对设备侧帧 RPC 接线。回执解码、清账与相位行为另由真实 Rust 测试执行。"""
from __future__ import annotations

import json
import sys
from pathlib import Path

# 只复用现有 Rust 词法工具，不重跑相机或像素租约模型。
sys.path.insert(0, str(Path(__file__).resolve().parent))
from sdk_gui_lease_contract import Violation, one, ordered, require, rust, sites

ROOT = Path(__file__).resolve().parents[1]
PATHS = {
    'session': 'user/berry-sdk/src/gui/session.rs',
    'present': 'user/berry-sdk/src/gui/present.rs',
    'seq': 'user/berry-sdk/src/gui.rs',
    'guifbd': 'user/bins/guifbd/src/guest.rs',
    'vgpud': 'drivers/bins/vgpud/src/main.rs',
}

# 每组锚必须在同一函数、按序且仅出现一次。键名同时是变异的失败原因。
PRODUCER = {
    'advance': 'self.submit_seq = gp::next_frame_token(self.submit_seq);',
    'token': 'let token = self.submit_seq;',
}
RULES = {
    ('guifbd', 'submit'): PRODUCER,
    ('vgpud', 'submit'): PRODUCER,
    ('seq', 'submit_acked'): {
        'nonzero': 'if frame_token == 0 { return Err(PhaseError::ZeroToken); }',
        'once': 'Phase::Submitted { buffer_id, frame_token: 0, } =>',
    },
    ('seq', 'frame_done'): {'acked': 'if frame_token != 0 =>'},
    ('present', 'require_callback'): {'same': 'if frame_token == token => Ok(())'},
    ('present', 'abort_submit'): {'pending': 'Phase::Submitted { frame_token: 0, .. } =>'},
    ('present', 'release_reply'): {
        'close': 'if !drain(handles, close)',
        'parse': 'gp::parse_release_rep(bytes)',
        'count': 'if rep.count == handles.len() && rep.count <= usize::from(gp::CREDITS_MAX)',
        'busy': 'if bytes == [gp::ST_BUSY] && handles.is_empty()',
    },
    ('session', 'rpc_recv_round'): {'empty': 'if nb == 0 { close_handles(&rhs[..nh]).map_err('},
    ('session', 'open_edge_to_edge'): {
        'drain': 'release_wait(hw, &mut req, &mut rep, &mut rhs,',
        'boot': 'GuiError::Release(_) => GuiError::ReleaseBoot',
        'allocate': 'berry_vmo_create(',
    },
    ('session', 'frame_texture'): {
        'idle': 'if self.seq.phase() != Phase::Idle { return Err(',
        'write': '&mut *self.fb',
    },
    ('session', 'submit'): {
        'begin': 'let buffer_id = self.seq.begin_submit()?;',
        'encode': 'None => { self.seq.abort_submit()?; return Err(GuiError::Encode(',
        'dup': 'berry_handle_duplicate(self.vmo, berry_appwin::FRAME_ALIAS_RIGHTS, &mut alias)',
        'dup_failed': '|| alias == 0 { self.seq.abort_submit()?;',
        'send': 'if let Err(error) = rpc_send_round(self.hw, &self.req[..m], &[alias]) {',
        'unsent': 'close_handles(&[alias])?; self.seq.abort_submit()?; return Err(GuiError::Rpc(error));',
        'recv': 'rpc_recv_round(self.hw, &mut self.rep, &mut self.rhs).map_err(rpc_error)?;',
        'reply': 'submit_reply(&mut self.seq, &self.rep[..n], &self.rhs[..nh], |h| { berry_handle_close(h) })?',
        'busy': 'SubmitStep::Busy => { if let Err(error) = busy_step(',
        'cap': 'self.seq.abort_submit()?; return Err(error);',
    },
    ('session', 'frame_callback'): {
        'precheck': 'self.seq.require_callback(token)?;',
        'token': 'gp::PresentReq::FrameCallback { frame_token: token }',
        'rpc': 'rpc_round(',
        'handles': 'if nh != 0 { close_handles(&self.rhs[..nh])?; return Err(',
        'parse': 'gp::parse_frame_done_rep(&self.rep[..n])',
        'done': 'self.seq.frame_done(done.credits)?;',
        'status': 'if done.status != gp::FRAME_PRESENTED',
    },
    ('session', 'release_wait'): {
        'op': 'gp::PresentReq::ReleaseWait',
        'rpc': 'rpc_round(hw, &req[..m], &[], rep, rhs)',
        'validate': 'release_reply(&rep[..n], &rhs[..nh], |h| berry_handle_close(h))',
        'busy': 'ReleaseStep::Busy => busy_step(busy_label, &mut busy_dl)?',
        'close_failure': 'ReleaseStep::CloseFailed => return Err(GuiError::HandleClose)',
    },
    ('session', 'release'): {
        'phase': 'self.seq.require_release()?;',
        'drain': 'release_wait(self.hw, &mut self.req, &mut self.rep, &mut self.rhs,',
        'advance': ')?; self.seq.released()?;',
    },
}


def function(code: str, name: str) -> str:
    # 词元已屏蔽字符串和嵌套注释。签名中 [u8; 256] 的分号不是函数终点。
    start = one(code, name, f'fn {name}(')
    opening = code.find('{', start)
    require(opening >= 0, name)
    depth = 1
    for end in range(opening + 1, len(code)):
        depth += (code[end] == '{') - (code[end] == '}')
        if not depth:
            return code[opening + 1:end]
    raise Violation(name)


def verify(group: str, block: str, anchors: dict[str, str]) -> None:
    ordered(block, group, anchors)
    if group == 'session.submit':
        require(len(sites(block, 'close_handles(&[alias])')) == 1, 'submit.double_close')
        require(len(sites(block, 'self.seq.abort_submit()')) == 4, 'submit.spurious_abort')


def run(selftest: bool) -> dict:
    code = {key: rust((ROOT / path).read_text(encoding='utf-8')) for key, path in PATHS.items()}
    rejected = 0
    for (file, name), anchors in RULES.items():
        block = function(code[file], name)
        group = f'{file}.{name}'
        verify(group, block, anchors)
        if not selftest:
            continue
        # 删掉真实锚并放入注释；仅该锚对应的断言报错才计数。
        cases = [(f'{group}.{key}', block.replace(rust(text), rust(f'/* {text} */'), 1))
                 for key, text in anchors.items()]
        if group == 'session.submit':
            cases += [('submit.double_close', block + ' ' + rust('close_handles(&[alias])?;')),
                      ('submit.spurious_abort', block + ' ' + rust('self.seq.abort_submit()?;'))]
        if group == 'session.frame_callback':
            pre = rust(anchors['precheck'])
            cases.append((group + '.order', block.replace(pre, '', 1) + ' ' + pre))
        for reason, mutant in cases:
            require(mutant != block, 'empty mutation: ' + reason)
            try:
                verify(group, mutant, anchors)
            except Violation as error:
                require(str(error) == reason, f'{reason}: unexpected failure {error}')
                rejected += 1
            else:
                raise Violation('mutation survived: ' + reason)
    return {'schema': 'berry.sdk-present-release.v1', 'scope': 'source-wiring',
            'token_zero': 'REJECT', 'release_count': 'EXACT', 'submit_unconfirmed': 'HELD',
            'mutations_rejected': rejected, 'guest_confirmed': False, 'runtime_race': 'NOT_MEASURED'}


if __name__ == '__main__':
    if sys.argv[1:] not in (['--check'], ['--selftest']):
        print('usage: test-sdk-present-release.py (--check | --selftest)', file=sys.stderr)
        raise SystemExit(2)
    try:
        print(json.dumps(run(sys.argv[1] == '--selftest'), sort_keys=True))
    except (Violation, OSError, UnicodeError) as error:
        print(f'sdk present-release: FAIL: {error}', file=sys.stderr)
        raise SystemExit(1)
