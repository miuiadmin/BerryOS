#!/usr/bin/env python3
"""Prove PHOTOS consumes seeded public FAT state on two disposable ARM64 EFI boots."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile
import time

from cpio_filter import add_entries, parse_entries
import mkapp

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
PLAN = runpy.run_path(str(TOOLS / 'smoke-test-plan.py'))
GUI, FORM, require = PLAN['GUI'], PLAN['FORM'], PLAN['require']
KINDS = {
    'contacts': ('CONTACTS', 'contacts', 'CONTACTS.JSN', 10),
    'sms': ('MMS', 'messages', 'MMS.JSN', 3),
    'photos': ('PHOTOS', 'photos', 'PHOTOS.JSN', 12),
    'notes': ('NOTES', None, 'NOTES.JSN', 16),
    'tree': ('APPDEMO', 'appdemo', 'TREE.JSN', 40),
}
BOOT_KINDS = ('contacts', 'sms', 'photos')
PHOTO_NAME = b'PHOTOS  JSN'


def digest(data):
    return hashlib.sha256(data).hexdigest()


def verify_bundle(root, seed, kinds):
    """Check the host bundle against sources, not against its own permission claims."""
    def unique(pairs):
        obj = dict(pairs)
        require(len(obj) == len(pairs), 'duplicate key in fixture manifest')
        return obj

    path = root / 'manifest.json'
    require(path.is_file() and not path.is_symlink(), 'missing regular fixture manifest')
    manifest = json.loads(path.read_bytes(), object_pairs_hook=unique)
    require(set(manifest) == {'schema', 'seed', 'files'} and manifest['schema'] == 'berry.fixture.v1'
            and type(manifest['seed']) is int and manifest['seed'] == seed, 'wrong fixture header')
    require(isinstance(manifest['files'], list) and [f['kind'] for f in manifest['files']] == list(kinds),
            'wrong or duplicate kinds')
    paths = {'manifest.json'}
    for f in manifest['files']:
        app, crate, leaf, cap = KINDS[f['kind']]
        path = f'DATA/{app}/{leaf}'
        require(set(f) == {'kind', 'app_id', 'path', 'fs', 'count', 'sha256', 'admission'}
                and f['app_id'] == app and f['path'] == path, 'invalid private path or owner')
        require(type(f['count']) is int and 1 <= f['count'] <= cap, 'invalid count')
        scope = None
        if crate:
            source = ROOT / 'user/bins' / crate / 'manifest.toml'
            declared = mkapp.check_manifest_text(source.read_text())
            require(declared.id == app, 'manifest owner mismatch')
            scope = declared.fs
        admission = 'allowed' if scope == '$appdata' else 'refused'
        require(f['fs'] == scope and f['admission'] == admission, 'wrong private admission')
        paths.add(path)
        file = root / path
        require(file.resolve() == root.resolve() / path and file.is_file()
                and digest(file.read_bytes()) == f['sha256'], f'bad file: {path}')
    require({p.relative_to(root).as_posix() for p in root.rglob('*') if not p.is_dir() or p.is_symlink()} == paths,
            'unlisted payload')
    return manifest


def photo_slots(data, count):
    # photos::jsn_parse requires this exact spelling, not merely equivalent JSON.
    m = re.fullmatch(rb'\{"schema":1,"del":"([01]{12})","fav":"([01]{12})"\}', data)
    require(m and m[1].count(b'0') == count, 'invalid PHOTOS.JSN or visible count')
    return [i for i, bit in enumerate(m[1]) if bit == ord('0')]


def generate(cli, work, seed):
    directory = work / f'seed-{seed}'
    subprocess.run([cli, 'fixture', 'gen', '--seed', str(seed), '--kind', ','.join(BOOT_KINDS),
                    '--out', directory], cwd=ROOT, check=True)
    manifest = verify_bundle(directory, seed, BOOT_KINDS)
    photos = manifest['files'][2]
    require([f['fs'] for f in manifest['files']] == ['$appdata', '$appdata', 'rootfs']
            and [f['admission'] for f in manifest['files']] == ['allowed', 'allowed', 'refused'],
            'private fixture grants')
    data = (directory / photos['path']).read_bytes()
    require(digest(data) == photos['sha256'], 'album changed after validation')
    return manifest, data, photo_slots(data, photos['count'])


def test_image(work, manifest, data):
    base = (ROOT / 'rootfs.cpio').read_bytes()
    entries = dict(parse_entries(base))
    require(not any(p.startswith((b'DATA/', b'SBX/')) or p == b'PHOTOS.JSN' for p in entries),
            'unexpected data in base')
    for f in manifest['files']:
        package = entries[f"app/{f['app_id']}.bap".encode()]
        packed = dict(mkapp._cpio_entries(package))[b'manifest.toml']
        app = mkapp.check_manifest_text(packed.decode())
        require((app.id, app.fs) == (f['app_id'], f['fs']), 'packed grant mismatch')
    # Only PHOTOS has a public fs endpoint. The CPIO copy is held constant for
    # both boots. It does NOT populate fsmgr: vary only the public FAT leaf.
    payload = work / 'PHOTOS.JSN'
    payload.write_bytes(data)
    archive = work / 'fixture.cpio'
    archive.write_bytes(add_entries(base, [(b'PHOTOS.JSN', payload)])[0])
    require(dict(parse_entries(archive.read_bytes())) == {**entries, b'PHOTOS.JSN': data},
            'unexpected rootfs changes')
    image = work / 'system.img'
    FORM['_mkimage'](image, FORM['_kernel_path'](), archive)
    return image


def photos_button(text, cli, p0):
    frames = GUI['verify_presented_semantics'](text)
    target = GUI['verify_semantic_target'](text, 800, 600, frames)
    # GUI8.SMK's two-cell layout, including APPQUIET, plus the four Dock
    # buttons. Pin this projection independently of GUI8's 30..40-node gate.
    before, _, after = text.partition('launcher: click ready')
    entries = GUI['RE_SEMTREE'].findall(before)
    require([int(i) for i, _ in entries] == list(range(12)) and before.count('SEMTREE') == 13
            and 'SEMTREE' not in after and GUI['RE_SEMTREE_END'].findall(before) == [('12', str(frames[-1]))],
            'incomplete launcher frame')
    require(target['label'] == 'Gallery' and entries[10][1] == target['record'].hex(), 'APPDEMO anchor drift')
    p0.write_bytes(b''.join(bytes.fromhex(record) for _, record in entries))
    tree = json.loads(subprocess.check_output([cli, 'semantic-tree', '--input', p0, '--json']))
    nodes = tree['nodes']
    require([n['label'] for n in nodes[1:]] == ['Contacts', 'Photos', 'Settings', 'Terminal', 'settings tab',
            'back', 'home', 'recents', 'page 0', 'Gallery', 'APPQUIET'], 'unexpected launcher projection')
    button = nodes[2]
    require(button['role'] == GUI['A11Y_ROLE_BUTTON'] and button['actions'] & GUI['A11Y_ACTION_ACTIVATE']
            and button['state'] & GUI['A11Y_STATE_VISIBLE'] and not button['state'] & GUI['A11Y_STATE_DISABLED'],
            'inactive Photos button')
    require(all(0 < n['w'] <= 800 - n['x'] and 0 < n['h'] <= 600 - n['y'] for n in nodes), 'off-screen node')
    return button['node_id'], button['x'] + button['w'] // 2, button['y'] + button['h'] // 2


# photos::palette: each thumbnail contains a solid accent in one of three
# palettes. Project the lower content band horizontally; gaps separate tiles.
ACCENTS = (bytes.fromhex('ffd54f'), bytes.fromhex('ffe08a'), bytes.fromhex('c8f4e3'))


def grid(shot):
    w, h, rgb = shot
    require((w, h, len(rgb)) == (800, 600, 800 * 600 * 3), 'unexpected RAMFB dimensions')
    groups = []
    for x in range(w):
        for y in range(300, 533):  # Below the segment control, above the navigation bar.
            offset = (y * w + x) * 3
            pixel = rgb[offset:offset + 3]
            if pixel not in ACCENTS:
                continue
            if not groups or x - groups[-1][-1][0] > 5:
                groups.append([])
            groups[-1].append((x, y, ACCENTS.index(pixel)))
    result = []
    for group in groups:
        xs, ys, colors = zip(*group)
        # A single-row album at 800x600 has 29px cells, inset 7px. Reject
        # vertical stacks (including same-color ones), stray pixels and fills.
        require(12 <= len(group) < 15 * 15 and len(set(colors)) == 1
                and 5 <= max(xs) - min(xs) < 15 and 5 <= max(ys) - min(ys) < 15,
                'ambiguous photo tile')
        result.append(colors[0])
    return result


def boot(args, work, manifest, data, slots):
    seed = manifest['seed']
    disk = work / f'fat-{seed}.img'
    GUI['create_data_disk'](disk, with_smoke=True)
    GUI['Fat12Volume'](disk).add_file(PHOTO_NAME, data)
    require(GUI['Fat12Volume'](disk).read_file(PHOTO_NAME) == data, 'FAT injection failed')
    p0 = work / f'launcher-{seed}.p0'
    qemu_log = work / f'boot-{seed}.qemu.log'
    started = GUI['prod_smoke']().re_app_it('PHOTOS')
    vm = GUI['Boot'](str(seed), args, work, disk, str(seed))

    def wait(markers):
        def ready(text):
            PLAN['TIER']['check_boot'](text)
            return all(m in text for m in markers)
        vm.log.wait_until(vm.proc, ready, ', '.join(markers), args.timeout, vm.phase)

    try:
        # As in smoke-test-plan: keep ktest and the real GUI, suppress only
        # the background character-printing fleet that interleaves UART lines.
        GUI['assert_image_unchanged'](args)
        vm.vars_path.write_bytes(b'\xff' * (64 << 20))
        cmd = GUI['qemu_command'](args, disk, vm.vars_path, vm.sock_path, vm.log_path)
        cmd.extend(['-fw_cfg', 'name=opt/berry/demo-face,string=off', '-accel', 'tcg', '-net', 'none'])
        vm.fh = qemu_log.open('wb')
        vm.proc = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=vm.fh, stderr=subprocess.STDOUT)
        wait([*GUI['_boot_base_markers'](), 'app PHOTOS gui deferred', 'launcher: click ready'])
        node, x, y = photos_button(vm.log.text, args.cli, p0)
        vm.qmp_connect()
        base = GUI['baseline_shot'](vm, 800, 600)
        require(not vm.count('eco: app PHOTOS it') and not vm.count('app PHOTOS: photos:'), 'Photos already started')
        GUI['_inject_click'](vm, x, y, 800, 600)
        wait(['eco: app PHOTOS it', 'app PHOTOS: photos: vector font ok'])
        # Delivery alone is not consumption. Require two equal changed frames.
        deadline = time.monotonic() + 45
        previous = base
        while time.monotonic() < deadline:
            shot = GUI['screen_shot'](vm, str(seed))
            if shot == previous and shot != base:
                observed = grid(shot)
                if observed:
                    GUI['verify_screen_open'](base, shot, GUI['content_rect'](800, 600))
                    break
            previous = shot
            time.sleep(0.25)
        else:
            raise TimeoutError('no stable Photos frame')
        require(observed == [i % 3 for i in slots], f'wrong grid: {observed}, expected slots {slots}')
    finally:
        vm.stop()
        for path in (vm.log_path, qemu_log, work / f'shot-{seed}.ppm'):
            if path.exists():
                shutil.copyfile(path, args.output / path.name)
    text = vm.log_path.read_text(errors='replace')
    PLAN['TIER']['check_boot'](text)
    require(photos_button(text, args.cli, p0) == (node, x, y) and len(started.findall(text)) == 1,
            'launcher evidence drift')
    require(GUI['Fat12Volume'](disk).read_file(PHOTO_NAME) == data, 'Photos rewrote fixture')
    return {'seed': seed, 'button': node, 'grid_count': len(observed), 'palettes': observed,
            'photos_jsn_sha256': digest(data),
            'serial_sha256': digest(vm.log_path.read_bytes()), 'rgb_sha256': digest(shot[2])}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--timeout', type=float, default=240)
    parser.add_argument('--qemu', default=os.environ.get('QEMU', 'qemu-system-aarch64'))
    parser.add_argument('--code', type=Path, default=Path(os.environ.get('AAVMF_CODE', GUI['DEFAULT_CODE'])))
    args = parser.parse_args()
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=True)
    summary = args.output / 'evidence.json'
    summary.unlink(missing_ok=True)
    for seed in (7, 8):
        for artifact in (f'manifest-{seed}.json', f'boot-{seed}.log', f'boot-{seed}.qemu.log', f'shot-{seed}.ppm'):
            (args.output / artifact).unlink(missing_ok=True)
    require(shutil.which(args.qemu) and args.code.is_file(), 'NOT_RUN: missing QEMU/EFI firmware')
    args.tmp_dir, args.input_path = '/tmp', 'qmp'
    args.cli = PLAN['build_cli']()
    GUI['install_signal_handlers']()
    with tempfile.TemporaryDirectory(dir=args.output) as temp:
        work = Path(temp)
        legs = [generate(args.cli, work, seed) for seed in (7, 8)]
        args.image = test_image(work, *legs[0][:2])
        args.image_sha = GUI['image_digest'](args.image)
        results = []
        for leg in legs:
            seed = leg[0]['seed']
            shutil.copyfile(work / f'seed-{seed}/manifest.json', args.output / f'manifest-{seed}.json')
            results.append(boot(args, work, *leg))
        require(results[0]['grid_count'] != results[1]['grid_count']
                and results[0]['rgb_sha256'] != results[1]['rgb_sha256'], 'no differential evidence')
    skipped = {'consumption': 'NOT_PROVEN', 'reason': 'no fs grant; built-in seeds'}
    evidence = {'CONTACTS': skipped, 'MMS': skipped,
                'PHOTOS': {'source': 'public FAT/PHOTOS.JSN', 'consumption': 'PROVEN(sim)',
                           'boots': results, 'image': args.image_sha}}
    summary.write_text(json.dumps(evidence, indent=2) + '\n')
    print('PASS fixture-gen:', json.dumps(evidence))


if __name__ == '__main__':
    main()
