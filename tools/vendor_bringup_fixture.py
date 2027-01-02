"""Ephemeral records for the SDM660 static gate. No device or release assets in the tree."""
import copy
import json
from pathlib import Path
import tempfile
import tomllib

from board_evidence import require
from board_evidence_fixture import digest, fixture, write_assets
import release_lock


def inline(value):
    if isinstance(value, dict):
        return '{' + ', '.join(f'{json.dumps(k)} = {inline(v)}' for k, v in value.items()) + '}'
    if isinstance(value, list):
        return '[' + ', '.join(map(inline, value)) + ']'
    return json.dumps(value)


def render(doc):
    return ''.join(f'{key} = {inline(value)}\n' for key, value in doc.items())


def synthetic(root, repo, profile, stage):
    """Bind real TOML parsers to a scratch board copy, independent versions and a display fixture."""
    def read(name):
        return (root / name).read_text(encoding='utf-8')

    def put(name, raw):
        path = repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(raw, encoding='utf-8')
        return digest(path.read_bytes())

    for name in ('Cargo.toml', 'tools/abi.toml', 'tools/bcts/frozen/bcts-t2@1.toml',
                 'user/berry-hal/Cargo.toml', 'user/berry-driver/Cargo.toml', 'user/berry-hal/src/lib.rs',
                 'user/berry-driver/src/hal_cap.rs', 'soc/qcom-sdm660/src/lib.rs',
                 'boards/qcom-sdm660-r11s/RECOVERY.md'):
        put(name, read(name))
    version = tomllib.loads(read('Cargo.toml'))['workspace']['package']['version']
    level = {2: 'L2_SIM_BOOTED', 5: 'L4_SUPPORTED'}.get(stage, 'L1_ASSEMBLABLE')
    spec = release_lock._sample_spec(level)
    spec['build_type'] = 'userdebug'
    spec['verification'].update(form_factor='phone', bringup_stage=stage)
    spec['inputs']['product'].update(id='berryos-r11s-phone', vendor='berryos')
    spec['inputs']['board'].update(smmu_enforced=True, smmu_disclosure='synthetic')
    sources = tomllib.loads(read('tools/fixtures/source-topology.toml'))
    sources['sources']['core'].update(version=version, platform_level=1)
    for layer in ('soc', 'board', 'product'):
        sources['sources'][layer]['platform_level'] = '==1' if layer == 'product' else '>=1, <2'
    for layer, row in sources['sources'].items():
        spec['inputs'][layer].update({k: row[k] for k in ('repo', 'git_commit', 'version')})
        if layer != 'core':
            spec['inputs'][layer]['platform_level_req'] = row['platform_level']
    source_hash = put('sources.toml', render(sources))
    spec['supply_chain'].update(source_manifest_path='sources.toml', source_manifest_sha256=source_hash)

    display = read('tools/fixtures/vendor-display.toml').replace('smmu_domain = "none"',
            'smmu_domain = "fixture-display-domain"').replace('ADR-82-D7: synthetic fixture without SMMU', '')
    display = display.replace('missing_policy = "disable-feature"', 'missing_policy = "degrade"').replace(
            'dead_policy = "disable-feature"', 'dead_policy = "restart-on-dead"')
    bridge = read('tools/fixtures/vendor-bridge/display.toml').rsplit('[[blob]]', 1)[0]
    bridge = bridge.replace('fixture-soc', 'qcom-sdm660').replace('["fw/fixture-display.bin"]', '[]')
    bridge_name = 'vendor-bridges/display/bridge.toml'
    put('vendor-bridges/display/Cargo.toml', '[package]\nname="berry-vendor-bridge-display"\nmetadata.vendor_bridge=true\n')
    api = profile['bridge_api']['drv-display-backend']
    api['bridge'] = dict(path=bridge_name, sha256=put(bridge_name, bridge))
    spec['blobs'] = [dict(tomllib.loads(bridge)['blob'][0], slot='drv-display-backend')]

    board_name = 'tools/boards/qcom-sdm660-r11s.toml'
    board = read(board_name)
    start = board.index('[[peripherals]]\nid = "display-mdss-dsi"')
    board = board[:start] + display + '\n' + board[board.index('[[peripherals]]', start + 1):]
    board = board.replace('smmu_enforced = false', 'smmu_enforced = true').replace('L1_ASSEMBLABLE', level)
    fw_hash = digest(b'synthetic asset')
    board = board.replace('fw/qcom/sdm660/adsp.mdt', 'fw/adsp.mbn').replace('0' * 64, fw_hash).replace('size = 0', 'size = 15')
    spec['firmware'] = [{k: ref[k] for k in release_lock.FIRMWARE_KEYS} for ref in tomllib.loads(board)['firmware_refs']]
    profile['firmware']['adsp'] = {'fw/adsp.mbn': fw_hash}
    profile['scope'] = 'release-bundle'
    pins = profile['bindings']
    del pins['local_inputs_sha256']
    pins.update(board_sha256=put(board_name, board), source_manifest_sha256=source_hash)
    product = 'products/qcom-sdm660-r11s-phone/product.toml'
    put(product, read(product).replace('0' * 64, digest(b'synthetic kernel')))
    files = {'product': repo / product}
    for layer in ('core', 'soc', 'board'):
        files[layer] = repo / 'selected-inputs' / f'opaque-{layer}.payload'
        files[layer].parent.mkdir(parents=True, exist_ok=True)
        files[layer].write_bytes(f'synthetic {layer} input'.encode())
    for layer, path in files.items():
        spec['inputs'][layer][release_lock.INPUT_FILE_DIGESTS[layer]] = digest(path.read_bytes())
    write_assets(repo, spec)
    fixture(repo, spec)
    lock, raw = release_lock.generate_lock(spec, repo)
    pins['release_lock_sha256'] = put('release.lock.toml', raw)
    for slot in ('drv-display-backend', 'adsp'):
        profile['stages'][5]['probes']['slot:' + slot] = 'NOT_PROVEN'
    if stage:
        for row in tomllib.loads((repo / 'bringup-evidence.toml').read_text())['stages']:
            profile['stages'][row['stage']]['probes'] = {a['kind']: a['sha256'] for a in row['artifacts']}
    return lock, files


def self_test(audit, root):
    original = root / 'boards/qcom-sdm660-r11s/bringup.lock.toml'
    local = tomllib.loads(original.read_text())
    result = audit(root, original)
    require(result == audit(root, original) and result['hardware'] == 'NOT_PROVEN'
            and result['inventory'] == 0 and result['board_support_level'] == 'L1_ASSEMBLABLE'
            and result['release_lock'] == result['input_bindings'] == 'NOT_RUN' and not result['input_layers']
            and not result['vendor_bridges']
            and result['stages'] == ['NOT_PROVEN'] * 6, 'local receipt or determinism drift')
    refused = []

    def reject(reason, fn):
        try:
            fn()
        except ValueError as exc:
            require(reason in str(exc), f'wrong rejection: expected {reason}, got {exc}')
            refused.append(reason)
        else:
            raise AssertionError(f'accepted invalid fixture: {reason}')

    with tempfile.TemporaryDirectory(dir=root, prefix='.bringup-') as td:
        path = Path(td) / 'bringup.lock.toml'

        def check(profile, base=root, release=None, inputs=None):
            path.write_text(render(profile))
            return audit(base, path, release, inputs)

        require(check(local) == result, 'inline tables changed the receipt')
        path.write_text('scope = "local-declarations"\n' + render(local))
        try:
            audit(root, path)
        except tomllib.TOMLDecodeError:
            refused.append('duplicate TOML key')
        else:
            raise AssertionError('accepted duplicate TOML key')
        for reason, change in (
            ('schema', lambda d: d.update(schema='berry.vendor-bringup.v2')),
            ('bringup:', lambda d: d.update(hardware='PASS')),
            ('target.board_rev', lambda d: d['target'].update(board_rev='evt')),
            ('target.soc', lambda d: d['target'].update(soc='qemu-virt-soc')),
            ('target.arch', lambda d: d['target'].update(arch='x86_64')),
            ('target.platform_level', lambda d: d['target'].update(platform_level=True)),
            ('bindings:', lambda d: d['bindings'].update(hal='boards/copy')),
            ('l1_wire', lambda d: d['bridge_api']['drv-display-backend'].update(l1_wire='binder')),
            ('ops.COMMIT', lambda d: d['bridge_api']['drv-display-backend']['ops'].update(COMMIT=0x44)),
            ('no declared', lambda d: d['bridge_api']['drv-gpu-adreno'].update(bridge='PASS')),
            ('firmware:', lambda d: d['firmware'].pop('modem')),
            ('firmware.adsp', lambda d: d['firmware'].update(adsp={'fw/adsp.mdt': '0' * 64})),
            ('0..5', lambda d: d['stages'].pop()),
            ('skipped', lambda d: d['stages'][1].update(stage=True)),
            ('skipped', lambda d: d['stages'][2].update(stage=1)),
            ('Stage 0 probes.recovery', lambda d: d['stages'][0]['probes'].update(recovery='PASS')),
            ('Stage 1 probes:', lambda d: d['stages'][1]['probes'].pop('reserved_no_map')),
            ('Stage 4 probes.touch_resume', lambda d: d['stages'][4]['probes'].update(touch_resume='sim')),
        ):
            bad = copy.deepcopy(local)
            change(bad)
            reject(reason, lambda: check(bad))
        for key in local['bindings']:
            bad = copy.deepcopy(local)
            bad['bindings'][key] = '0' * 64
            reject('SHA-256', lambda: check(bad))

        for stage in (0, 1, 2, 5):
            repo = Path(td) / str(stage)
            release = repo / 'release.lock.toml'
            doc = copy.deepcopy(local)
            lock, files = synthetic(root, repo, doc, stage)
            if stage == 2:
                # Even a correctly bound generic L2 sim bundle is not a device probe.
                reject('without simulated evidence', lambda: check(doc, repo, release, files))
                continue
            receipt = check(doc, repo, release, files)
            count = stage + 1 if stage else 0
            require(receipt['inventory'] == 1 and receipt['vendor_bridges'] == ['drv-display-backend']
                    and receipt['input_bindings'] == 'BOUND' and set(receipt['input_layers']) == set(files)
                    and receipt['hardware'] == receipt['runtime_cage'] == receipt['source_independence'] == 'NOT_PROVEN'
                    and receipt['stages'] == ['RECORDS_BOUND'] * count + ['NOT_PROVEN'] * (6 - count), 'records overclaim')
            if stage == 0:
                reject('artifact_sha256', lambda: check(doc, repo, release,
                                                        dict(files, core=files['soc'])))
            if stage == 0:
                early = copy.deepcopy(lock)
                early['verification']['bcts_result'] = 'pass'
                early['supply_chain']['canonical_sha256'] = release_lock.compute_canonical_sha256(early)
                release.write_text(release_lock.render_lock(early))
                bad = copy.deepcopy(doc)
                bad['bindings']['release_lock_sha256'] = digest(release.read_bytes())
                # release_lock 的 Stage-5 BCTS 诚实门如今经 board_check→verify_lock
                # 更早拒同一情形（低阶段虚报 bcts_result=pass），拒因以其为准。
                reject('bcts_result', lambda: check(bad, repo, release, files))
                # Change both declarations and refresh all digests. The external versions
                # may differ, but a self-consistent external set cannot redefine Core.
                source = repo / 'sources.toml'
                topology = tomllib.loads(source.read_text())
                for layer, key, value, reason in (
                    ('core', 'version', '7.1.9', 'core version'),
                    ('core', 'git_commit', 'e' * 40, 'git_commit'),
                    ('board', 'platform_level', '>=1, <3', 'board range'),
                    ('product', 'platform_level', '>=2', '不满足'),
                    ('soc', 'repo', topology['sources']['board']['repo'], '同仓缺显式'),
                    ('product', 'platform_level', '', '非空字符串'),
                ):
                    bad = copy.deepcopy(doc)
                    changed, data = copy.deepcopy(lock), copy.deepcopy(topology)
                    data['sources'][layer][key] = value
                    if key != 'git_commit':
                        changed['inputs'][layer]['platform_level_req' if key == 'platform_level' else key] = value
                    source.write_text(render(data))
                    sha = digest(source.read_bytes())
                    changed['supply_chain']['source_manifest_sha256'] = sha
                    changed['supply_chain']['canonical_sha256'] = release_lock.compute_canonical_sha256(changed)
                    release.write_text(release_lock.render_lock(changed))
                    bad['bindings'].update(source_manifest_sha256=sha, release_lock_sha256=digest(release.read_bytes()))
                    reject(reason, lambda: check(bad, repo, release, files))
        reject('input-file', lambda: check(doc, repo, release, {}))
        reject('同一文件', lambda: check(doc, repo, release, dict(files, soc=files['core'])))
        for reason, change in (
            ('source manifest', lambda d: d['bindings'].update(source_manifest_sha256='f' * 64)),
            ('SHA-256', lambda d: d['bindings'].update(release_lock_sha256='e' * 64)),
            ('firmware.adsp', lambda d: d['firmware'].update(adsp={'fw/other.mbn': digest(b'synthetic asset')})),
            ('Stage 5 probes:', lambda d: d['stages'][5]['probes'].pop('slot:adsp')),
            ('Stage 5 probes:', lambda d: d['stages'][5]['probes'].pop('slot:drv-display-backend')),
            ('Stage 0 probes.recovery', lambda d: d['stages'][0]['probes'].update(recovery='0' * 64)),
            ('越界', lambda d: d['bridge_api']['drv-display-backend']['bridge'].update(path='../bridge.toml')),
        ):
            bad = copy.deepcopy(doc)
            change(bad)
            reject(reason, lambda: check(bad, repo, release, files))

        duplicate = repo / 'tools/boards/alias.toml'
        duplicate.write_bytes((repo / 'tools/boards/qcom-sdm660-r11s.toml').read_bytes())
        reject('duplicate board', lambda: check(doc, repo, release, files))
        duplicate.unlink()
        shadow = repo / 'boards/qcom-sdm660-r11s/Cargo.toml'
        shadow.write_text('[package]\nname="berry-hal"\n')
        reject('shared HAL shadow', lambda: check(doc, repo, release, files))
        shadow.unlink()
        bridge = repo / 'vendor-bridges/display/bridge.toml'
        before = bridge.read_bytes()
        bridge.write_bytes(before.replace(b'dt:test,display', b'dt:test,other'))
        bad = copy.deepcopy(doc)
        bad['bridge_api']['drv-display-backend']['bridge']['sha256'] = digest(bridge.read_bytes())
        reject('board/bridge contract', lambda: check(bad, repo, release, files))
        bridge.write_bytes(before)

        # A validly resealed lock cannot move firmware disclosure or source identity.
        for reason, change in (
            ('firmware paths', lambda d: d['firmware'][0].update(license='other')),
            ('phone lock', lambda d: d['verification'].update(form_factor='desktop')),
            ('source manifest', lambda d: d['supply_chain'].pop('source_manifest_path')),
        ):
            changed = copy.deepcopy(lock)
            change(changed)
            changed['supply_chain']['canonical_sha256'] = release_lock.compute_canonical_sha256(changed)
            release.write_text(release_lock.render_lock(changed))
            bad = copy.deepcopy(doc)
            bad['bindings']['release_lock_sha256'] = digest(release.read_bytes())
            reject(reason, lambda: check(bad, repo, release, files))
        release.write_text(release_lock.render_lock(lock))
        (repo / 'report-0-0.json').unlink()
        reject('证据文件缺失', lambda: check(doc, repo, release, files))
    print(f'vendor-bringup: static=PASS synthetic=3 mutations_rejected={len(refused)} hardware=NOT_PROVEN')
