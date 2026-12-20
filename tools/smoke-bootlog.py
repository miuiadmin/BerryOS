#!/usr/bin/env python3
"""ARM64 verbose EFI: compare actual QMP pixels with the x86 font oracle.

Run `just smoke-bootlog` or, for an existing image, `python3 -B tools/smoke-bootlog.py`.
No Pillow, previous screenshots, external artifact or guest test mode is needed.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import sys
import tempfile
import time
from types import SimpleNamespace

TOOLS = Path(__file__).resolve().parent
sys.path.insert(0, str(TOOLS))
GUI = runpy.run_path(str(TOOLS / 'gui-prod-smoke.py'))
X86 = runpy.run_path(str(TOOLS / 'smoke-x86-mini.py'))
MODES = {'1920x1080@60': (1920, 1080, 2), '1080x1920@60': (1088, 1920, 2),
         '800x600@60': (800, 600, 1)}
ON = re.compile(r'^bootlog face on rows=([1-9]\d*)$', re.M)
OFF = re.compile(r'^bootlog face off why=(present|launch) rows=([1-9]\d*) scrolls=(\d+)\b', re.M)


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def title(scale):
    # The serial-only assembly prefix '1' never enters klog. Check the kernel
    # line, not the earlier BerryBoot loader banner or a fixed y coordinate.
    gop = X86['GOP']
    render = X86['large_rows'] if scale == 2 else gop['render_line_rows']
    return list(render([(b'BerryOS boot ', 0xffffff)], gop['load_confont']()))


def check_pixels(frame, mode, rows):
    w, h, rgb = frame
    width, height, scale = MODES[mode]
    require((w, h) == (width, height) and len(rgb) == 3*w*h, 'wrong boot geometry')
    levels = set(range(0, 256, 17 if scale == 2 else 255))
    require(rgb[::3] == rgb[1::3] == rgb[2::3] and set(rgb[::3]) == levels,
            'wrong boot palette: suspected stale frame or bitmap doubling')
    x = 8 * scale
    hits = []
    for y in range(x, h - len(rows) + 1, 16 * scale):
        if all(rgb.startswith(row, ((y + i)*w + x)*3) for i, row in enumerate(rows)):
            hits.append(y)
    require(len(hits) == 1, f'expected exactly one intact BerryOS boot title, got {hits}')
    return hits[0]


def check_log(text):
    require('KERNEL PANIC' not in text and 'guifbd died' not in text and
            not any(rx.search(text) for _, rx in GUI['FATAL']), 'fatal boot diagnostic')
    require(len(re.findall(r'^\dBerryOS boot ', text, re.M)) == 1, 'unexpected kernel boot count')
    on, off, launch = [list(rx.finditer(text)) for rx in (ON, OFF, GUI['RE_LAUNCH'])]
    require(len(on) == len(off) == len(launch) == 1, 'missing or duplicate log/launch markers')
    require(on[0].start() < off[0].start() < launch[0].start(), 'incorrect handoff order')
    require(int(off[0][3]) > 0, 'verbose log did not scroll')
    return {'initial_rows': int(on[0][1]), 'reason': off[0][1], 'scrolls': int(off[0][3])}


def check_desktop(frame, size):
    w, h, rgb = frame
    require((w, h) == size and len(rgb) == 3*w*h, 'wrong desktop geometry')
    # Reject blank frames, a single colored pixel and a stale text screen.
    pixels = [bytes(rgb[i:i+3]) for i in range(0, len(rgb), 3)]
    require(len(set(pixels)) > 32 and
            sum(max(p) - min(p) > 15 for p in pixels) > len(pixels) // 20,
            'no color desktop after handoff')


def wait_for(boot, predicate, deadline):
    while True:
        boot.check_fatal()
        require(boot.proc.poll() is None, 'QEMU quit before handoff')
        require(time.monotonic() < deadline, 'deadline waiting for boot log or desktop')
        if predicate(boot.log.text):
            return
        # The log window is transient. Do not wait for the slower desktop polling tick.
        time.sleep(0.005)


def capture(args, mode, folder):
    folder.mkdir()
    rows = title(MODES[mode][2])
    cfg = SimpleNamespace(display=mode, image=args.image, code=str(args.code), qemu=args.qemu,
                          accel='tcg', tmp_dir='/tmp', boot_mode='verbose')
    with tempfile.TemporaryDirectory(prefix='bootlog-', dir='/tmp') as tmp:
        boot = GUI['Boot'](1, cfg, Path(tmp))
        try:
            boot.start()
            boot.qmp_connect()
            deadline = time.monotonic() + GUI['BOOT_CAP']['tcg']
            wait_for(boot, ON.search, deadline)
            verbose = boot.shot('verbose')
            wait_for(boot, lambda t: OFF.search(t) and GUI['RE_LAUNCH'].search(t), deadline)
            desktop = boot.shot('desktop')
            boot.check_fatal()
        finally:
            boot.stop()
            for path in (boot.log_path, boot.qemu_log_path):
                if path.exists():
                    shutil.copyfile(path, folder / path.name)
            for tag in ('verbose', 'desktop'):
                ppm = boot.dir / f'shot-{tag}.ppm'
                if ppm.exists():
                    require(GUI['ppm_to_png'](ppm, folder / f'{tag}.png'), 'invalid QMP frame')
        boot.log.poll()
        receipt = check_log(boot.log.text)
        y = check_pixels(verbose, mode, rows)
        check_desktop(desktop, verbose[:2])
        receipt.update(display=mode, size=verbose[:2], title_y=y, scale=MODES[mode][2],
                       verbose_rgb=hashlib.sha256(verbose[2]).hexdigest(),
                       desktop_rgb=hashlib.sha256(desktop[2]).hexdigest())
        print('PASS', mode, 'full title y=', y, 'scrolls=', receipt['scrolls'], 'LAUNCH ok')
        return receipt


def self_test():
    def reject(fn, *args):
        try:
            fn(*args)
        except ValueError:
            return
        raise RuntimeError(f'{fn.__name__} accepted broken input')

    log = ('1BerryOS boot test\nbootlog face on rows=30\n'
           'bootlog face off why=present rows=32 scrolls=5 max_ms=0\nLAUNCH ok\n')
    require(check_log(log)['scrolls'] == 5, 'wrong scroll counter')
    for bad in [log.replace('bootlog face off', 'LAUNCH ok\nbootlog face off'),
                 log + 'KERNEL PANIC\n', log + 'LAUNCH ok\n', log.replace('LAUNCH ok', ''),
                log.replace('scrolls=5', 'scrolls=0'), log.replace('rows=30', 'rows=0'),
                log.replace('why=present', 'why=error')]:
        reject(check_log, bad)
    for mode, (w, h, scale) in MODES.items():
        rows = title(scale)
        rgb = bytearray(3*w*h)
        x, y = 8*scale, 40*scale
        for i, row in enumerate(rows):
            a = ((y+i)*w+x)*3
            rgb[a:a+len(row)] = row
        frame = (w, h, rgb)
        require(check_pixels(frame, mode, rows) == y, 'scrolled title not found')
        reject(check_desktop, frame, (w, h))
        reject(check_pixels, (w, h, rgb[:-3]), mode, rows)
        if scale == 2:
            reject(check_pixels, (w, h, rgb.translate(bytes([0]*128 + [255]*128))), mode, rows)
        for i in range(len(rows)):
            a = ((y+i)*w+x)*3
            rgb[a:a+3*x] = bytes(3*x)
        reject(check_pixels, frame, mode, rows)
    print('PASS: title, geometry, coverage, missing first glyph, fatal and handoff checks')


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--self-test', action='store_true')
    cli.add_argument('--image', type=Path, default=Path('out/berryos.img'))
    cli.add_argument('--output', type=Path, default=Path('out/logs/bootlog'))
    cli.add_argument('--code', type=Path, default=os.getenv('AAVMF_CODE'))
    cli.add_argument('--qemu', default='qemu-system-aarch64')
    cli.add_argument('--display', choices=MODES)
    args = cli.parse_args()
    if args.self_test:
        self_test()
        return
    args.qemu = shutil.which(args.qemu)
    require(args.qemu, 'qemu-system-aarch64 not found')
    if args.code is None:
        locations = [Path(args.qemu).resolve().parents[1] / 'share/qemu/edk2-aarch64-code.fd',
                     Path(GUI['DEFAULT_CODE']), Path('/usr/share/AAVMF/AAVMF_CODE.fd')]
        args.code = next((p for p in locations if p.is_file()), None)
    require(args.code and args.code.is_file(), 'set AAVMF_CODE or use --code')
    args.image = args.image.resolve(strict=True)
    original = digest(args.image)
    args.output.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix='run-', dir=args.output))
    print('Evidence:', out, flush=True)
    cases = [capture(args, mode, out / mode) for mode in ([args.display] if args.display else MODES)]
    require(digest(args.image) == original, 'system disk changed')
    record = dict(image_sha256=original, firmware_sha256=digest(args.code), cases=cases)
    (out / 'results.json').write_text(json.dumps(record, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
