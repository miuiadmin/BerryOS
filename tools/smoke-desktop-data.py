#!/usr/bin/env python3
"""Change real Desktop settings via virtio-tablet, then compare two independent FAT profiles."""
import argparse
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import tempfile
import time

from core_data import create, firmware, validate, sha
from desktop_data import command, TOOLS
from imgledger import fat_files, LedgerError

GUI = runpy.run_path(str(TOOLS / 'gui-prod-smoke.py'))


def read_profile(disk):
    validate(disk, desktop=True)
    layout = json.loads(fat_files(disk, ('/LAYOUT.JSN',))['/LAYOUT.JSN'])
    if layout.get('schema') != 1 or not layout.get('cells'):
        raise ValueError('invalid desktop layout')
    try:
        settings = json.loads(fat_files(disk, ('/SETTINGS.CFG',))['/SETTINGS.CFG'])
    except LedgerError as exc:
        if '镜像内无文件 /SETTINGS.CFG' not in str(exc):
            raise
        settings = None
    return settings


def boot(image, data, code, folder, change=False):
    folder.mkdir()
    log = folder / 'serial.log'
    frames = {}
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        proc = subprocess.Popen(command(image, data, code, tmp, capture=log))
        qmp = None
        try:
            end = time.monotonic() + 210
            while not log.exists() or b'LAUNCH ok' not in log.read_bytes():
                if time.monotonic() > end or proc.poll() is not None:
                    raise RuntimeError(f'{log}: desktop launch failed')
                time.sleep(.3)
            qmp = GUI['QmpClient'](tmp / 'qmp')

            def shot(label, point=None):
                if point:
                    qmp.click(*point, 800, 600)
                time.sleep(3)
                path = tmp / (label + '.ppm')
                qmp.screendump(path)
                w, h, pixels = GUI['read_ppm'](path)
                if (w, h) != (800, 600):
                    raise ValueError('wrong resolution')
                if not GUI['ppm_to_png'](path, folder / (label + '.png')):
                    raise ValueError('screenshot encoding failed')
                # Ignore clock and navigation bar. Bind home to visible icon
                # labels, not to the wallpaper or a random whole-frame change.
                top, bottom = (180, 209) if label in ('home', 'changed') else (90, 450)
                frames[label] = hashlib.sha256(pixels[top*w*3:bottom*w*3]).hexdigest()

            shot('home')
            shot('settings', (469, 468))
            if change:
                shot('second', (416, 385))
                shot('third', (480, 390))
                shot('dark', (699, 226))
                shot('language', (690, 314))
                shot('english', (690, 286))
                shot('changed', (399, 566))
        finally:
            try:
                if qmp:
                    qmp.quit()
            finally:
                if proc.poll() is None:
                    proc.terminate()
                try:
                    proc.wait(timeout=12)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
    text = log.read_bytes()
    if (text.count(b'BerryOS boot ') != 1 or b'BLKD ok n=512' not in text or
            b'app SETTINGS: settings: vector font ok' not in text or
            any(m in text for m in (b'KERNEL PANIC', b'=== EXCEPTION', b'VER mix'))):
        raise ValueError(f'{log}: missing launch evidence or guest failure')
    state = read_profile(data)
    print(folder.name, state, flush=True)
    return dict(profile=data.name, data_sha256=sha(data), settings=state, frames=frames,
                evidence={f.name: sha(f) for f in sorted(folder.iterdir())})


def smoke(image, code, folder, mib=16):
    folder = folder.resolve()
    folder.mkdir(parents=True, exist_ok=False)
    original = sha(image)
    a, b = folder / 'personal.img', folder / 'clean.img'
    create(a, desktop=True, mib=mib)
    create(b, desktop=True, mib=mib)
    change = boot(image, a, code, folder / '01-change', True)
    restored = boot(image, a, code, folder / '02-restore')
    prior = sha(a)
    control = boot(image, b, code, folder / '03-clean')
    if sha(a) != prior:
        raise ValueError('detached profile changed')
    again = boot(image, a, code, folder / '04-restore')
    if sha(image) != original or control['settings'] is not None:
        raise ValueError('boot disk changed or fresh profile not clean')
    settings = change['settings'] or {}
    if (settings.get('lang'), settings.get('dark')) != ('en', 1):
        raise ValueError('guest did not save English and dark mode')
    for phase in (restored, again):
        if phase['settings'] != settings or phase['frames'] != restored['frames']:
            raise ValueError('settings or visible state not stable after cold boot')
    frames = change['frames']
    if (frames['home'] == frames['changed'] or frames['changed'] != restored['frames']['home']
            or frames['settings'] == restored['frames']['settings']
            or any(frames[k] != control['frames'][k] for k in ('home', 'settings'))):
        raise ValueError('restored and clean frame checks disagree')
    receipt = dict(raw_sha256=original, firmware_sha256=sha(code),
                   boots=[change, restored, control, again])
    (folder / 'receipt.json').write_text(json.dumps(receipt, indent=2) + '\n')
    print('PASS: Desktop cold-boot profiles A/A/B/A; image unchanged:', original)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('image', type=Path)
    cli.add_argument('--output', required=True, type=Path)
    cli.add_argument('--code', type=Path)
    cli.add_argument('--size-mib', type=int, default=16)
    args = cli.parse_args()
    smoke(args.image, firmware(args.code), args.output, args.size_mib)
