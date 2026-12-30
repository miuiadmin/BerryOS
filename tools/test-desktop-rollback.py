#!/usr/bin/env python3
"""Desktop partial-start rollback contract（切片 4.3）：host 侧机器门。

    python3 -B tools/test-desktop-rollback.py --self-test
    python3 -B tools/test-desktop-rollback.py

三面：
1. **源码契约**（`user/bins/svcmgr/src/{lib,main}.rs`、`berryctl/src/main.rs`）：
   start/stop 事务由 `desktop_tx::StartTxn` 账本驱动（按序登记四段、失败
   登记 spawn/live 两形、逆序撤销逐步 `note_undone`）；FONT_VMO 是 cache
   所有——launcher 失败路径不得关它；Fresh/Migrated 礼物分治在 wmd 与
   launcher 两处失败分支都在；订阅投递可验证；一次性故障选择器只在
   steady arm 门内读入、只在 start 事务消费；失败只清模型运行位（不
   uninstall）；监督死亡帽与事务代码零交集；诊断靴 `--no-selftest` 只在
   steady 故障靴；berryctl 做事务后 status 查询 + 恰一次有界重试。
2. **回执变异**：对两种故障（after-inputd / before-launcher）的合成串口
   日志跑 `smoke-desktop-steady.py` 的 `verify_fault`——注入缺席 / 清理
   缺失 / 提前成功 / 双关 / 重试失败 / 帽烧 / 逆序错 / 段错 / 代数跳 /
   bsh 死亡 全红，原样绿。
3. **普通靴**：不带故障选择器的日志零 tx 行（main 的普通靴判据同式）。

账本的状态机单测在 Rust 侧（`cargo test -p svcmgr --lib`，desktop_tx 模块）。
回执 `berry.desktop-rollback.v1`：`runtime_guest=NOT_PROVEN`——本门只证源
码接线与验收器判据，不冒充 QEMU 实靴。
"""
from __future__ import annotations

import json
import re
import runpy
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MAIN = ROOT / 'user/bins/svcmgr/src/main.rs'
LIB = ROOT / 'user/bins/svcmgr/src/lib.rs'
TX = ROOT / 'user/bins/svcmgr/src/desktop_tx.rs'
READY = ROOT / 'user/bins/svcmgr/src/product_ready.rs'
BERRYCTL = ROOT / 'user/bins/berryctl/src/main.rs'
SMOKE = ROOT / 'tools/smoke-desktop-steady.py'

SCHEMA = 'berry.desktop-rollback.v1'


def undo_order_of(tx_text: str) -> list[str]:
    """Reverse start order read from the ledger's START_ORDER literal."""
    lit = tx_text[tx_text.index('pub const START_ORDER'):tx_text.index('];', tx_text.index('pub const START_ORDER'))]
    names = [w.split('::')[1] for w in lit.replace(' ', '').split(',') if '::' in w]
    return [n.lower() for n in names][::-1]


def fn_body(text: str, head: str, ends: tuple[str, ...] = ('\nfn ', '\n#[inline', '\nstatic ', '\n/// ')) -> str:
    """Source text of one top-level item, from its header to the next item."""
    start = text.index(head)
    end = min((i for i in (text.find(e, start + len(head)) for e in ends) if i != -1), default=len(text))
    return text[start:end]


def check_source(main_text: str | None = None, lib_text: str | None = None,
                 tx_text: str | None = None, berryctl_text: str | None = None) -> dict:
    main = MAIN.read_text(encoding='utf-8') if main_text is None else main_text
    lib = LIB.read_text(encoding='utf-8') if lib_text is None else lib_text
    tx = TX.read_text(encoding='utf-8') if tx_text is None else tx_text
    ready = READY.read_text(encoding='utf-8')
    ctl = BERRYCTL.read_text(encoding='utf-8') if berryctl_text is None else berryctl_text

    # ---- 账本模块：lib 导出 + 启动序/逆序/借用源/Fresh-Migrated 四面 ----
    assert 'pub mod desktop_tx;' in lib, 'lib.rs must export desktop_tx'
    order = tx[tx.index('pub const START_ORDER'):tx.index('];', tx.index('pub const START_ORDER'))]
    assert order.index('Guifbd') < order.index('Inputd') < order.index('Wmd') < order.index('Launcher'), \
        'start order must be guifbd -> inputd -> wmd -> launcher'
    assert 'REV' in tx or '.rev()' in tx, 'undo must be the reverse of the start order'
    tags = tx[tx.index('pub const BORROWED_TAGS'):tx.index('];', tx.index('pub const BORROWED_TAGS'))]
    for tag in ('"framesrc"', '"fontvmo"', '"wmctl"', '"fs"', '"wmsrv"'):
        assert tag in tags, f'borrowed-source guard must list {tag}'
    assert 'plan_touches_borrowed' in tx and 'fn borrowed_sources_are_never_recycled' in tx, \
        'borrowed-source guard and its Rust mutation test must both exist'
    assert 'FontVmo' in tx and 'FrameSource' in tx, 'FONT_VMO/FRAME_SOURCE must be modelled as borrowed'
    assert 'pub enum GiftState' in tx and 'Migrated' in tx and 'Fresh' in tx, 'Fresh/Migrated gift states missing'
    assert 'pub fn parse(body: &[u8])' in tx and 'AFTER_INPUTD' in tx and 'BEFORE_LAUNCHER' in tx, \
        'fault selector must parse exactly two fault points'
    assert 'UndoMismatch' in tx and 'OutOfOrder' in tx, 'ledger must reject out-of-order and off-plan steps'
    assert 'DESKTOP_SELFHEAL_RETRIES' in main and 'compare_exchange(3, 4' in main, \
        'self-heal verdict must be a one-shot sticky latch'
    assert 'selfheal_unready' in main and 'DESKTOP_SELFHEAL' in ready, \
        'self-heal verdict must use the existing READY_DIAG renderer'
    assert 'retry-exhausted' in ready, 'self-heal READY_DIAG reason must stay stable'

    # ---- start 事务：账本驱动、四段按序、两种失败形、逆序撤销 ----
    start = fn_body(main, 'fn desktop_rt_start(console: Handle, steady: bool) -> bool {')
    assert 'StartTxn::begin(gen)' in start, 'start must open a ledger generation'
    for c in ('Guifbd', 'Inputd', 'Wmd', 'Launcher'):
        assert f'note_started(Child::{c})' in start, f'start must register Child::{c}'
    for a, b in (('Guifbd', 'Inputd'), ('Inputd', 'Wmd'), ('Wmd', 'Launcher')):
        assert start.index(f'note_started(Child::{a})') < start.index(f'note_started(Child::{b})'), \
            'stage registration order drifted'
    assert 'guifbd_respawn(' in start and start.index('guifbd_respawn(') < start.index('inputd_respawn(') \
        < start.index('wmd_respawn(') < start.index('launcher_respawn('), 'respawn order drifted'
    fail = fn_body(main, 'fn desktop_tx_fail(console: Handle, tx: &mut StartTxn, steady: bool, spawned: bool) -> bool {')
    assert 'note_live_failed' in fail and 'note_spawn_failed' in fail, 'both failure shapes must be ledgered'
    assert 'desktop_tx::format_fault_body(&mut body, stage, tx.live_mask())' in fail, \
        'fault line must carry the failing stage and the ledger slots at the fault'
    assert 'b"fault stage="' in tx and 'pub fn format_tx_line' in tx and 'pub fn format_end_body' in tx \
        and 'pub fn format_step_body' in tx, 'diagnostic lines must be formatted by the tested pure face'
    assert 'fn diagnostic_lines_are_exact_and_bounded' in tx, 'diagnostic line byte lengths must be unit-tested'
    for name in ('desktop_undo_child', 'desktop_tx_end_line', 'desktop_tx_line'):
        body = fn_body(main, f'fn {name}(')
        assert 'copy_from_slice(b"' not in body, f'{name} must not hand-count literal lengths'
    assert 'desktop_undo_all(console, tx, steady)' in fail, 'failure must run the reverse-order undo'
    undo = fn_body(main, 'fn desktop_undo_all(console: Handle, tx: &mut StartTxn, steady: bool) -> bool {')
    assert 'peek_undo()' in undo and 'note_undone(child)' in undo, 'undo must follow the ledger plan step by step'
    child = fn_body(main, 'fn desktop_undo_child(console: Handle, child: Child, gen: u32, steady: bool) -> bool {')
    assert 'launcher_release(console)' in child, 'launcher undo must DETACH its wm client while wmd is alive'
    assert child.index('park_terminate(') < child.index('launcher_release(console)'), \
        'the client is stopped before DETACH (no live client races the detach)'
    assert "Child::Launcher => launcher_release(console)" in child, 'DETACH must stay in the launcher undo step'
    # wmd is undone after launcher in the reverse order, so the DETACH above
    # always finds wmd alive (ledger: undo_order = reverse start order).
    assert undo_order_of(tx).index('launcher') < undo_order_of(tx).index('wmd'), 'wmd must be torn down after launcher'
    assert 'FRAME_SOURCE' not in child, 'undo must never touch FRAME_SOURCE (stop keeps it)'
    assert 'font' not in child.lower(), 'undo must never touch FONT_VMO'
    assert 'RESTARTED' not in start + fail + undo + child, 'transaction must not burn supervision death caps'
    settle = fn_body(main, 'fn desktop_tx_settle_model() {')
    assert 'stop_all_slots()' in settle and 'uninstall' not in settle, \
        'failure must keep installed (stop slots only), never fake an uninstall'
    # 旧形缺陷：guifbd 起后交接失败直接 return（留孤儿）——现在必须登记失败并回滚。
    assert 'if fx == 0 { return false; }' not in start, 'orphan guifbd on handoff failure regressed'
    stop = fn_body(main, 'fn desktop_rt_stop(console: Handle, steady: bool) -> bool {')
    assert 'desktop_undo_all(console, &mut tx, steady)' in stop, 'stop must share the reverse-order teardown'

    # ---- FONT_VMO 所有权：launcher 失败路径不关 cache 源 ----
    assemble = fn_body(main, 'fn launcher_assemble(console: Handle, fs_gift: Handle, ack: Option<&mut BootAck>) -> Result<(), bool> {')
    # The spawn Err arm is the last `Err(()) =>` of the function (the earlier
    # one belongs to the attach RPC, before the font is ever borrowed).
    err_arm = assemble[assemble.rindex('Err(()) => {'):]
    err_code = '\n'.join(ln for ln in err_arm.split('Err(migrated)')[0].splitlines()
                        if not ln.strip().startswith('//'))
    assert 'font' not in err_code, 'launcher failure arm must not touch the cached FONT_VMO handle'
    assert 'FONT_VMO' in err_arm and 'cache 所有' in err_arm, 'cache-ownership rationale must stay documented'
    # 全文件：任何 `close(h)` 前两行内绑定过 `font`（`Some((h, _)) = font`）
    # 即关 cache 源——原缺陷形（if let 与 close 分行）必须被逐行窗口抓到。
    lines = main.splitlines()
    code = [ln for ln in lines]
    for i, ln in enumerate(code):
        if 'berry_handle_close(h)' in ln or 'close_frame(h)' in ln:
            window = '\n'.join(ln for ln in code[max(0, i - 2):i + 1]
                               if not ln.strip().startswith('//'))
            if '= font' in window or ('font.map(' in window and 'mmio_vmo' in window):
                raise AssertionError(f'cached FONT_VMO handle closed: {ln.strip()!r}')
    # FONT_VMO 静态只由 font_vmo() 读写（cache 所有——没有第二个写者）。
    writers = [ln for ln in lines if 'FONT_VMO = ' in ln]
    assert len(writers) == 1 and writers[0].strip() == 'unsafe { FONT_VMO = Some(got) };', \
        'FONT_VMO cache must have exactly one writer (font_vmo)'

    # ---- Fresh / Migrated 礼物分治：wmd 与 launcher 两处失败分支 ----
    wmd = fn_body(main, 'fn wmd_respawn(console: Handle, stranded: bool) {')
    # The spawn `None` arm is the last one (the first belongs to the cpio gate).
    none_arm = wmd[wmd.rindex('None => {'):]
    assert 'SpawnNomem::Migrated' in none_arm, 'wmd respawn failure must be Migrated-aware (no double close)'
    assert none_arm.index('SpawnNomem::Migrated') < none_arm.index('for h in gifts'), \
        'the Migrated check must gate the gift closes'
    assert 'spawn_nomem_take()' in err_arm and 'SpawnNomem::Migrated' in err_arm, \
        'launcher failure must be Migrated-aware'
    respawn = fn_body(main, 'fn launcher_respawn(console: Handle) -> bool {')
    assert 'Err(migrated)' in respawn and '!migrated && fs_dup != 0' in respawn, \
        'launcher_respawn must skip fs_dup close when gifts migrated'
    assert 'fn launcher_respawn(console: Handle) -> bool' in main, 'launcher_respawn must report its outcome'
    assert 'if !launcher_respawn(console)' in start, 'start must consume the launcher outcome'

    # ---- 订阅投递可验证 ----
    sub = fn_body(main, 'fn wm_subscribe_deliver(console: Handle, fx_a: Handle) -> bool {')
    assert sub.rstrip().endswith('delivered\n}'), 'wm_subscribe_deliver must report delivery'
    assert 'tx.note_wmsub(wmsub)' in start, 'start must ledger the subscription result'

    # ---- 一次性故障选择器：仅 steady arm 门内读、仅 start 事务消费 ----
    arm = fn_body(main, 'fn desktop_steady_arm(console: Handle) {')
    assert arm.index('b"etc/desktop-steady").is_none()') < arm.index('b"etc/desktop-fault"') < arm.index('channel_pair()'), \
        'fault selector must be read inside the steady sentinel gate'
    assert 'FaultPoint::parse(' in arm and 'steady: fault bad' in arm, 'bad selector body must refuse to arm'
    assert main.count('b"etc/desktop-fault")') == 2, \
        'fault selector name must have exactly two readers (steady arm + diagnostic-boot probe)'
    take = fn_body(main, 'fn desktop_fault_take(stage: Child) -> bool {')
    assert re.search(r'DESKTOP_FAULT\s*\.compare_exchange\(want, 0, Ordering::Relaxed, Ordering::Relaxed\)\s*\.is_ok\(\)', take), \
        'one-shot consumption must compare-and-clear in one step (a swap-to-clear at a foreign stage eats the selector)'
    assert 'DESKTOP_FAULT.swap(' not in main, 'swap-to-clear anywhere would consume a foreign stage fault'
    assert 'desktop_tx::fault_point_of(stage)' in take, 'stage -> fault point mapping must come from the ledger'
    assert 'fn one_shot_selector_is_consumed_only_by_its_own_stage' in tx, 'the foreign-stage selector law must be unit-tested'
    stores = [ln for ln in main.splitlines() if 'DESKTOP_FAULT.store(' in ln]
    assert len(stores) == 1 and 'DESKTOP_FAULT.store(' in arm, \
        'only desktop_steady_arm (inside the steady sentinel gate) may arm the fault selector'
    assert 'DESKTOP_FAULT' not in fail + undo + child, 'fault selector is not consumed in the undo path'
    fault_arms = [ln for ln in main.splitlines() if 'DESKTOP_SPAWN_FAULT.store(' in ln]
    assert len(fault_arms) == 2 and all('desktop_fault_take(' in ln for ln in fault_arms), \
        'spawn fault injection must be armed exactly at the wmd and launcher stages of a start txn'
    consumes = [ln for ln in main.splitlines() if 'DESKTOP_SPAWN_FAULT.swap(0' in ln]
    assert len(consumes) == 2, 'spawn fault must be consumed exactly once per spawn site (wmd, launcher)'
    assert 'data_off + 1' in wmd and 'data_off + 1' in assemble, 'injection must be a real ELF precheck failure'
    dispatch = fn_body(main, 'fn desktop_serve_req(req: Option<svcctl::SvcCtlReq>, q_a: Handle, console: Handle) -> bool {')
    assert 'svcctl::ST_IN_USE' in dispatch and 'snap.active_refs != 0' in dispatch, \
        'active clients must keep getting explicit ST_IN_USE'
    assert re.search(r'!matches!\(mode, DesktopControlMode::RtBoot \| DesktopControlMode::Steady\) \{\s*svcctl::ST_DENIED', dispatch), \
        'start/stop stay gated to exactly the rt/steady non-production dedicated endpoints'
    assert 'prod_form()' in fn_body(main, 'fn desktop_control_mode(endpoint: Handle) -> DesktopControlMode {'), \
        'mode selection must keep the production refusal'

    # ---- 诊断靴：--no-selftest 只在 steady 故障靴 ----
    diag = fn_body(main, 'fn desktop_fault_diag() -> bool {')
    assert 'DesktopControlMode::Steady' in diag and 'b"etc/desktop-fault"' in diag, \
        'diagnostic bsh flag must require the steady mode and the fault selector'
    assert 'DESKTOP_FAULT.swap(' not in arm and 'DESKTOP_FAULT' not in diag, \
        'the steady arm arms but never consumes; the diag probe never touches the one-shot state'
    assert main.count('b"--no-selftest"') == 1 and 'desktop_fault_diag()' in main.split('b"--no-selftest"')[0][-400:], \
        '--no-selftest must be passed only under desktop_fault_diag()'

    # ---- berryctl：事务后 status 查询 + 有界重试 ----
    steady_cmd = fn_body(ctl, 'fn desktop_steady_cmd() {')
    assert 'last = desktop_cmd(action);' in steady_cmd and 'match last {' in steady_cmd, \
        'client must judge the fifth (post-start) status frame as the completion observation'
    assert 'fn desktop_cmd(action: &str) -> Option<svcctl::DesktopEnvStatus>' in ctl, \
        'desktop_cmd must return the parsed status for the driver to judge'
    assert 'desktop_query_status' not in ctl, 'no extra status frames: the five-step transaction plus one retry pair only'
    assert 'st.running_mask == 0x0f' in steady_cmd, 'client must require 0x0f as completion'
    assert 'st.installed && st.running_mask == 0 && st.active_refs == 0' in steady_cmd, \
        'client must recognise the rolled-back stopped state (installed, zero slots, zero refs)'
    assert steady_cmd.count('desktop_cmd("start")') == 1, 'retry must be bounded to exactly one more start'
    assert 'start rolled back mask=0x{:02x} retry=1' in steady_cmd, 'rollback receipt must name one retry'
    assert 'retry failed' in steady_cmd and 'exit(1)' in steady_cmd, 'a failed retry must exit non-zero'
    return {'schema': SCHEMA, 'ledger': 'svcmgr::desktop_tx::StartTxn',
            'start_order': ['guifbd', 'inputd', 'wmd', 'launcher'],
            'undo_order': 'reverse of start; launcher DETACH precedes wmd teardown',
            'failure_shapes': ['spawn_failed(Fresh|Migrated)', 'live_failed'],
            'font_vmo': 'cache-owned; launcher failure never closes it',
            'fault_selector': {'sentinel': 'etc/desktop-fault', 'gate': 'non-production steady endpoint',
                               'points': ['after-inputd', 'before-launcher'], 'one_shot': True},
            'model_after_failure': 'installed-not-started (no uninstall)',
            'supervision_caps': 'untouched', 'client': 'post-failure status + one bounded retry',
            'runtime_guest': 'NOT_PROVEN'}


# ---- 合成故障日志（与 verify_fault 的判据同构；真实靴的日志由 smoke 落盘）----

TERM = b"TERM: killed 'user_child'"
DETACH = b'eco: launcher wmdet'
UP = b'desktop: status installed=1 mask=0x0f refs=0 assets=3'
DOWN = b'desktop: status installed=1 mask=0x00 refs=0 assets=3'


def fault_sample(fault: str, tokens=(b'rb11111111', b'rb22222222')) -> bytes:
    stage, failure_lines, undo_order = {
        'after-inputd': ('wmd', [b'wmd respawn fail'], ['inputd', 'guifbd']),
        'before-launcher': ('launcher', [b'launcher spawn', b'launcher restart'], ['wmd', 'inputd', 'guifbd']),
    }[fault]
    recycle = {'launcher': ['wmcli', 'appsvc'], 'wmd': [], 'inputd': ['input'],
               'guifbd': ['present', 'hdi', 'fbpipe']}
    mask = '0x05' if fault == 'after-inputd' else '0x07'
    out = [b'... boot ...', b'WMSUB ok', b'LAUNCH v=1 wmax=4 800x600 input=rel',
           b'eco: steady: armed', b'eco: steady: handshake', UP,
           b'eco: steady: status mask=0x0f', b'desktop: stop ok', TERM, TERM, TERM, TERM,
           DOWN, b'eco: steady: status mask=0x00']
    # The stop transaction runs the same reverse-order teardown (ledgered).
    for c in ['launcher', 'wmd', 'inputd', 'guifbd']:
        out.append(f'eco: steady: tx gen=1 undo {c}'.encode())
        out += [f'eco: steady: tx gen=1 rc {n}'.encode() for n in recycle[c]]
    out += [b'eco: steady: tx gen=1 stop mask=0x00',
            b'eco: rt accepted', b'desktop: start accepted']
    if fault == 'before-launcher':
        out += [b'WMSUB ok']  # the faulted generation's guifbd may latch before the launcher stage (racy)
    out += [b'eco: ' + f for f in failure_lines]
    out += [f'eco: steady: tx gen=2 fault stage={stage} mask={mask}'.encode()]
    out += [TERM] * len(undo_order)
    for c in undo_order:
        out.append(f'eco: steady: tx gen=2 undo {c}'.encode())
        out += [f'eco: steady: tx gen=2 rc {n}'.encode() for n in recycle[c]]
    out += [b'eco: steady: tx gen=2 undone mask=0x00', DOWN,
            b'eco: steady: status mask=0x00',
            b'desktop: start rolled back mask=0x00 retry=1',
            tokens[0],
            b'eco: rt accepted', b'desktop: start accepted', b'WMSUB ok',
            b'LAUNCH v=1 wmax=4 800x600 input=rel', b'eco: rt launcher',
            b'eco: steady: tx gen=3 ok mask=0x0f', UP, b'eco: steady: status mask=0x0f',
            tokens[1], b'berryctl: desktop-steady done', b'eco: steady: done']
    return b'\n'.join(out) + b'\n'


def mutations(fault: str) -> dict[str, bytes]:
    """Every way a fault boot may lie about its rollback; each must go red."""
    good = fault_sample(fault)
    if fault == 'after-inputd':
        stage_mask = b'eco: steady: tx gen=2 fault stage=wmd mask=0x05\n'
        failure = b'eco: wmd respawn fail\n'
        first_rc = b'eco: steady: tx gen=2 rc input\n'
        other_mask = b'0x07'
        undos = [b'eco: steady: tx gen=2 undo inputd\n', b'eco: steady: tx gen=2 undo guifbd\n']
    else:
        stage_mask = b'eco: steady: tx gen=2 fault stage=launcher mask=0x07\n'
        failure = b'eco: launcher spawn\n'
        first_rc = b'eco: steady: tx gen=2 rc input\n'
        other_mask = b'0x05'
        undos = [b'eco: steady: tx gen=2 undo wmd\n', b'eco: steady: tx gen=2 undo inputd\n']
    return {
        'injection-missing': good.replace(stage_mask, b'', 1),
        'injection-doubled': good.replace(stage_mask, stage_mask * 2, 1),
        'real-failure-line-missing': good.replace(failure, b'', 1),
        'cleanup-undo-missing': good.replace(undos[0], b'', 1),
        'cleanup-recycle-missing': good.replace(first_rc, b'', 1),
        'cleanup-term-missing': good.replace(TERM + b'\n', b'', 1),
        'cleanup-end-missing': good.replace(b'eco: steady: tx gen=2 undone mask=0x00\n', b'', 1),
        'cleanup-end-nonzero': good.replace(b'tx gen=2 undone mask=0x00', b'tx gen=2 undone mask=0x01', 1),
        'early-success-status-0x0f-in-window': good.replace(
            b'eco: steady: status mask=0x00\ndesktop: start rolled back',
            b'eco: steady: status mask=0x0f\ndesktop: start rolled back', 1),
        # A reconciled launcher DETACH is tolerated once per wmd-teardown
        # generation (wmd's channel-death reconciliation may win the race);
        # two of them, or the attach failure it prefixes, stay red.
        'reconciled-detach-doubled': good.replace(b'eco: steady: tx gen=1 undo launcher\n',
                                                  b'eco: launcher wmdet\neco: launcher wmdet\n'
                                                  b'eco: steady: tx gen=1 undo launcher\n', 1),
        'launcher-attach-failure-in-stop': good.replace(b'eco: steady: tx gen=1 undo launcher\n',
                                                         b'eco: launcher wm\neco: steady: tx gen=1 undo launcher\n', 1),
        'wmsub-boot-latch-missing': good.replace(b'WMSUB ok\n', b'', 1) if fault == 'after-inputd'
        else good.replace(b'WMSUB ok\n', b'', 2),  # before-launcher: drop boot + racy latch -> only the retry's
        'wmsub-retry-latch-missing': good.replace(b'WMSUB ok\n', b'', 1).replace(b'WMSUB ok\n', b'', 1)
        if fault == 'before-launcher' else good.replace(b'WMSUB ok\n', b'', 2),
        'wmsub-retry-latch-duplicated': good.replace(b' ok mask=0x0f\n', b' ok mask=0x0f\nWMSUB ok\n', 1),
        'wmsub-before-rollback-end-duplicated': good.replace(b' undone mask=0x00\n', b'WMSUB ok\n undone mask=0x00\n', 1),
        'early-success-launch-before-undo': good.replace(
            b'eco: steady: tx gen=2 undone mask=0x00\n',
            b'LAUNCH v=1 wmax=4 800x600 input=rel\n', 1),
        'double-handle-close': good.replace(first_rc, first_rc * 2, 1),
        'double-handle-close-in-stop': good.replace(b'eco: steady: tx gen=1 rc wmcli\n',
                                                    b'eco: steady: tx gen=1 rc wmcli\n'
                                                    b'eco: steady: tx gen=1 rc wmcli\n', 1),
        'stop-order-drifted': good.replace(b'eco: steady: tx gen=1 undo wmd\neco: steady: tx gen=1 undo inputd\n',
                                           b'eco: steady: tx gen=1 undo inputd\neco: steady: tx gen=1 undo wmd\n', 1),
        'retry-failed-end': good.replace(b'eco: steady: tx gen=3 ok mask=0x0f',
                                         b'eco: steady: tx gen=3 undone mask=0x00', 1),
        'retry-failed-client': good.replace(b'berryctl: desktop-steady done',
                                            b'berryctl: desktop-steady: retry failed', 1),
        'retry-receipt-missing': good.replace(b'desktop: start rolled back mask=0x00 retry=1\n', b'', 1),
        'cap-burned': good.replace(b'eco: steady: done',
                                   b'eco: wmd died\neco: launcher restart cap exhausted\neco: steady: done', 1),
        # Swap the first two undo steps (rc lines stay put -> forward-order undo).
        'undo-order-reversed': good.replace(undos[0] + first_rc + undos[1], undos[1] + undos[0] + first_rc, 1)
        if fault == 'after-inputd' else good.replace(undos[0] + undos[1] + first_rc, undos[1] + undos[0] + first_rc, 1),
        'wrong-stage': good.replace(stage_mask, stage_mask.replace(b'fault stage=', b'fault stage=guifbd stage=', 1), 1),
        'wrong-mask': good.replace(stage_mask, stage_mask.replace(b' mask=', b' mask=' + other_mask + b' ', 1), 1),
        'generation-skip': good.replace(b'tx gen=3 ok', b'tx gen=4 ok', 1),
        'tx-line-in-other-generation': good.replace(b'tx gen=2 undone', b'tx gen=1 undone', 1),
        'bsh-dead': good.replace(b'rb11111111\n', b'', 1),
        'challenge-only-echoed': good.replace(b'rb11111111\n', b'noise echo rb11111111\n', 1),
        'second-challenge-only-echoed': good.replace(b'rb22222222\n', b'noise echo rb22222222\n', 1),
        'bsh-second-dead': good.replace(b'rb22222222\n', b'', 1),
    }


def check_receipts(run_mutations: bool = False) -> dict:
    smoke = runpy.run_path(str(SMOKE))
    verify_fault = smoke['verify_fault']
    log = Path('synthetic-desktop-rollback.log')
    rejected: dict[str, int] = {}
    for fault in ('after-inputd', 'before-launcher'):
        tokens = (b'rb11111111', b'rb22222222')
        receipt = verify_fault(fault_sample(fault), log, fault, list(tokens))
        assert receipt['schema'] == 'berry.desktop-steady.v4', receipt
        assert receipt['reaped_children'] == (2 if fault == 'after-inputd' else 3), receipt
        # Serial noise may share the line with bsh's answer (glued) and the
        # char-by-char input echo may be split: both stay accepted.
        glued = fault_sample(fault).replace(b'rb11111111\n', b'noiseSSSrb11111111\n', 1)
        assert verify_fault(glued, log, fault, list(tokens))['bsh_survived']
        racy = fault_sample(fault).replace(b'WMSUB ok\n', b'', 1)
        if fault == 'before-launcher':
            assert verify_fault(racy, log, fault, list(tokens))['wmsub_latches'] == 2
        reconciled = fault_sample(fault).replace(b'eco: steady: tx gen=1 undo launcher\n',
                                                 b'noise eco: launcher wmdet\neco: steady: tx gen=1 undo launcher\n', 1)
        assert verify_fault(reconciled, log, fault, list(tokens))['launcher_detach_reconciled_by_wmd'] == 1
        if not run_mutations:
            continue
        names = []
        for name, data in mutations(fault).items():
            try:
                verify_fault(data, log, fault, list(tokens))
            except (AssertionError, ValueError, StopIteration):
                names.append(name)
                continue
            raise SystemExit(f'self-test: {fault} mutation {name} was not rejected')
        rejected[fault] = len(names)
    # Ordinary boots: the 4.1 verifier still accepts its sample and the tx
    # prefix must stay absent (main()'s ordinary-boot guard).
    ordinary = (b'LAUNCH v=1\neco: steady: armed\neco: steady: status mask=0x0f\n' + UP + b'\n'
                b'desktop: stop ok\n' + (TERM + b'\n') * 4 + DOWN + b'\n'
                b'eco: steady: status mask=0x00\neco: rt accepted\ndesktop: start accepted\n'
                b'WMSUB ok\nLAUNCH v=1\neco: rt launcher\neco: steady: status mask=0x0f\n' + UP + b'\n'
                b'berryctl: desktop-steady done\neco: steady: done\n')
    assert smoke['TX'] not in ordinary
    assert smoke['verify'](ordinary, log)['schema'] == 'berry.desktop-steady.v3'
    assert smoke['verify'](ordinary.replace(TERM + b'\n', DETACH + b'\n' + TERM + b'\n', 1), log)[
        'launcher_detach_reconciled_by_wmd'] == 1
    for bad in (ordinary.replace(TERM + b'\n', (DETACH + b'\n') * 2 + TERM + b'\n', 1),
                ordinary.replace(TERM + b'\n', b'eco: launcher wm\n' + TERM + b'\n', 1)):
        try:
            smoke['verify'](bad, log)
        except (ValueError, AssertionError):
            continue
        raise SystemExit('self-test: ordinary-boot detach mutation was not rejected')
    return {'mutations_rejected': rejected, 'ordinary_boot_tx_lines': 0}


def self_test() -> None:
    """源码变异矩阵：任一接线被打破都必须红——锁非自证式。"""
    main = MAIN.read_text(encoding='utf-8')
    lib = LIB.read_text(encoding='utf-8')
    tx = TX.read_text(encoding='utf-8')
    ctl = BERRYCTL.read_text(encoding='utf-8')
    assemble = fn_body(main, 'fn launcher_assemble(console: Handle, fs_gift: Handle, ack: Option<&mut BootAck>) -> Result<(), bool> {')
    wmd = fn_body(main, 'fn wmd_respawn(console: Handle, stranded: bool) {')
    start = fn_body(main, 'fn desktop_rt_start(console: Handle, steady: bool) -> bool {')
    child = fn_body(main, 'fn desktop_undo_child(console: Handle, child: Child, gen: u32, steady: bool) -> bool {')
    arm = fn_body(main, 'fn desktop_steady_arm(console: Handle) {')
    take = fn_body(main, 'fn desktop_fault_take(stage: Child) -> bool {')
    steady_cmd = fn_body(ctl, 'fn desktop_steady_cmd() {')
    respawn = fn_body(main, 'fn launcher_respawn(console: Handle) -> bool {')
    sub = fn_body(main, 'fn wm_subscribe_deliver(console: Handle, fx_a: Handle) -> bool {')

    def swap(text, old, new, count=1):
        assert old in text, old
        return text.replace(old, new, count)

    def M(old, new, count=1):
        return swap(main, old, new, count)

    def A(old, new, count=1):
        return swap(assemble, old, new, count)

    def W(old, new, count=1):
        return swap(wmd, old, new, count)

    legs = [
        ('lib-export-removed', main, swap(lib, 'pub mod desktop_tx;\n', ''), tx, ctl),
        ('start-order-swapped', main, lib, swap(
            tx, 'pub const START_ORDER: [Child; 4] = [Child::Guifbd, Child::Inputd, Child::Wmd, Child::Launcher];',
            'pub const START_ORDER: [Child; 4] = [Child::Guifbd, Child::Wmd, Child::Inputd, Child::Launcher];'), ctl),
        ('borrowed-guard-forgot-font', main, lib, swap(tx, '"framesrc", "fontvmo",', '"framesrc",'), ctl),
        ('borrowed-guard-test-removed', main, lib, swap(tx, 'fn borrowed_sources_are_never_recycled', 'fn removed_borrowed_test'), ctl),
        ('stage-not-registered', M('tx.note_started(Child::Wmd)', 'Ok(())'), lib, tx, ctl),
        ('spawn-failure-not-ledgered', M(
            'if spawned { tx.note_live_failed(stage) } else { tx.note_spawn_failed(stage, spawn_gift_state()) }',
            'if spawned { tx.note_live_failed(stage) } else { tx.note_live_failed(stage) }'), lib, tx, ctl),
        ('undo-not-ledgered', M('if tx.note_undone(child).is_err() { return false }', ''), lib, tx, ctl),
        ('font-vmo-closed-on-launcher-failure', M(assemble, A(
            '            let migrated = matches!(spawn_nomem_take(), Some(SpawnNomem::Migrated));',
            '            let migrated = matches!(spawn_nomem_take(), Some(SpawnNomem::Migrated));\n'
            '            if let Some((h, _)) = font {\n                let _ = berry_handle_close(h);\n            }')), lib, tx, ctl),
        ('wmd-gift-double-close', M(wmd, W(
            'if !matches!(spawn_nomem_take(), Some(SpawnNomem::Migrated)) {\n                for h in gifts {',
            'if true {\n                for h in gifts {')), lib, tx, ctl),
        ('launcher-fs-dup-double-close', M(respawn, swap(respawn, '!migrated && fs_dup != 0', 'fs_dup != 0')), lib, tx, ctl),
        ('launcher-failure-not-migrated-aware', M(assemble, A(
            'let migrated = matches!(spawn_nomem_take(), Some(SpawnNomem::Migrated));',
            'let migrated = false;')), lib, tx, ctl),
        ('subscription-unverified', M('tx.note_wmsub(wmsub);', ''), lib, tx, ctl),
        ('subscription-result-not-returned', M(sub, swap(sub, '    delivered\n}', '    true\n}')), lib, tx, ctl),
        ('detach-before-stop', M(child, swap(child,
            '    if !park_terminate(console, ch.hp, b"tx already dead") { return false }\n',
            '    if child == Child::Launcher { launcher_release(console); }\n'
            '    if !park_terminate(console, ch.hp, b"tx already dead") { return false }\n')), lib, tx, ctl),
        ('launcher-detach-removed', M(child, swap(child,
            'Child::Launcher => launcher_release(console), // DETACH 须在 wmd 存活时发', 'Child::Launcher => {}')), lib, tx, ctl),
        ('frame-source-closed-on-undo', M(child, swap(child, '        Child::Wmd => {}\n',
            '        Child::Wmd => close_frame(FRAME_SOURCE.swap(0, Ordering::Relaxed)),\n')), lib, tx, ctl),
        ('failure-fakes-uninstall', M('fn desktop_tx_settle_model() {\n    unsafe { (*core::ptr::addr_of_mut!(DESKTOP_OV)).stop_all_slots(); }',
            'fn desktop_tx_settle_model() {\n    unsafe { (*core::ptr::addr_of_mut!(DESKTOP_OV)).stop_all_slots();\n'
            '        let _ = (*core::ptr::addr_of_mut!(DESKTOP_OV)).uninstall(); }'), lib, tx, ctl),
        ('death-cap-burned', M(start, swap(start, '    eco_line(console, b"rt launcher");',
            '    GUIFBD_RESTARTED.store(1, Ordering::Relaxed);\n    eco_line(console, b"rt launcher");')), lib, tx, ctl),
        ('runtime-verdict-latch-removed', M(
            'DESKTOP_SELFHEAL_RETRIES\n        .compare_exchange(3, 4, Ordering::Relaxed, Ordering::Relaxed)',
            'DESKTOP_SELFHEAL_RETRIES.load(Ordering::Relaxed)'), lib, tx, ctl),
        ('orphan-guifbd-regressed', M(start, swap(start,
            'if tx.note_started(Child::Guifbd).is_err() || fx == 0 {', 'if false {')), lib, tx, ctl),
        ('fault-selector-repeatable', M(take, swap(take,
            'DESKTOP_FAULT\n        .compare_exchange(want, 0, Ordering::Relaxed, Ordering::Relaxed)\n        .is_ok()',
            'DESKTOP_FAULT.load(Ordering::Relaxed) == want')), lib, tx, ctl),
        ('fault-selector-swap-to-clear', M(take, swap(take,
            'DESKTOP_FAULT\n        .compare_exchange(want, 0, Ordering::Relaxed, Ordering::Relaxed)\n        .is_ok()',
            'DESKTOP_FAULT.swap(0, Ordering::Relaxed) == want')), lib, tx, ctl),
        ('fault-selector-test-removed', main, lib, swap(tx, 'fn one_shot_selector_is_consumed_only_by_its_own_stage', 'fn removed_one_shot_test'), ctl),
        ('bad-selector-armed', M(arm, swap(arm,
            '            None => {\n                eco_line(console, b"steady: fault bad");\n                return;\n            }',
            '            None => DESKTOP_FAULT.store(1, Ordering::Relaxed),')), lib, tx, ctl),
        ('fault-selector-armed-outside-gate', M('fn desktop_steady_arm(console: Handle) {',
            'fn desktop_steady_arm(console: Handle) {\n    if cpio_find(H_ROOTFS, b"etc/desktop-fault").is_some() { DESKTOP_FAULT.store(1, Ordering::Relaxed); }'),
         lib, tx, ctl),
        ('spawn-fault-armed-outside-txn', main + '\nfn stray_injection() { DESKTOP_SPAWN_FAULT.store(1, Ordering::Relaxed); }\n', lib, tx, ctl),
        ('injection-not-consumed', M(wmd, W('DESKTOP_SPAWN_FAULT.swap(0, Ordering::Relaxed)', '0')), lib, tx, ctl),
        ('injection-not-a-real-failure', M(wmd, W('data_off + 1', 'data_off')), lib, tx, ctl),
        ('in-use-gate-removed', M('|| snap.active_refs != 0 ||', '||'), lib, tx, ctl),
        ('production-endpoint-allowed', M('DesktopControlMode::RtBoot | DesktopControlMode::Steady',
            'DesktopControlMode::RtBoot | DesktopControlMode::Steady | DesktopControlMode::PlugModel'), lib, tx, ctl),
        ('no-selftest-outside-diag', M('args: bsh_args,', 'args: &[b"--no-selftest"],'), lib, tx, ctl),
        ('diag-without-steady-gate', M('fn desktop_fault_diag() -> bool {\n    cpio_find(H_ROOTFS, b"etc/desktop-fault").is_some()\n        && desktop_control_mode(1) == DesktopControlMode::Steady\n}',
            'fn desktop_fault_diag() -> bool {\n    cpio_find(H_ROOTFS, b"etc/desktop-fault").is_some()\n}'), lib, tx, ctl),
        ('launcher-outcome-ignored', M('if !launcher_respawn(console) {', 'if { launcher_respawn(console); false } {'), lib, tx, ctl),
        ('client-retry-unbounded', ctl.replace('desktop_cmd("start");\n            desktop_cmd("status");',
            'for _ in 0..3 {\n                desktop_cmd("start");\n                desktop_cmd("status");\n            }', 1), main, lib, tx),
        ('client-accepts-partial-mask', swap(ctl, 'Some(st) if st.running_mask == 0x0f => {}', 'Some(_) => {}'), main, lib, tx),
        ('client-retry-success-not-required', swap(ctl, 'Some(again) if again.running_mask == 0x0f => {}', 'Some(_) => {}'), main, lib, tx),
        ('client-skips-post-status', swap(ctl, 'match last {', 'match None::<svcctl::DesktopEnvStatus> {'), main, lib, tx),
        ('client-ignores-returned-status', swap(ctl, 'last = desktop_cmd(action);', 'let _ = desktop_cmd(action);'), main, lib, tx),
    ]
    for name, m, l, t, c in legs:
        try:
            check_source(m, l, t, c)
        except (AssertionError, ValueError):
            continue
        raise SystemExit(f'self-test: mutation {name} was not rejected')
    receipts = check_receipts(run_mutations=True)
    check_source()
    total = sum(receipts['mutations_rejected'].values())
    print(f'desktop-rollback self-test: {len(legs)} source mutations + {total} receipt mutations rejected; '
          f'baseline green')


def main() -> int:
    if '--self-test' in sys.argv:
        self_test()
        return 0
    result = check_source()
    result.update(check_receipts())
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == '__main__':
    sys.exit(main())
