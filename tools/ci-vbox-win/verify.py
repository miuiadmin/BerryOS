#!/usr/bin/env python3
"""VirtualBox 7 check for the two images built by this CI run.
Python 3.9+, standard library only. Does not select an existing VM or send host keys.
"""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import struct
import subprocess
import sys
import time
import uuid
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import fixture
from fixture import SOURCE, STAGES

WIDTH, HEIGHT = 1280, 800
SCANS = dict(zip('qwertyuiop', range(16, 26)))
SCANS.update(zip('asdfghjkl', range(30, 39)))
SCANS.update(zip('zxcvbnm', range(44, 51)))
SCANS.update({' ': 57, '/': 53, '-': 12, 'enter': 28, 'backspace': 14})
EXT = {'home': 71, 'end': 79, 'left': 75, 'right': 77, 'delete': 83, 'pgup': 73, 'pgdn': 81}


def scancodes(key):
    if key == 'ctrl-c':
        return ['1d', '2e', 'ae', '9d']  # left Ctrl down, C down/up, Ctrl up
    prefix = ['e0'] if key in EXT else []
    code = EXT[key] if prefix else SCANS[key]
    return prefix + [f'{code:02x}'] + prefix + [f'{code + 128:02x}']


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as f:
        for block in iter(lambda: f.read(65536), b''):
            h.update(block)
    return h.hexdigest()


def load_plan(base, checksum):
    raw = (base / 'expected.json').read_bytes()
    if hashlib.sha256(raw).hexdigest() != checksum:
        raise ValueError('Reference file changed; re-extract the complete package.')
    plan = json.loads(raw)
    if plan['commit'] != SOURCE or set(plan['modes']) != {'Large','Standard'}:
        raise ValueError('Wrong source or variants')
    checks = {key: m['checks'][:6] for key, m in plan['modes'].items()}
    golden = hashlib.sha256(json.dumps(checks, sort_keys=True).encode()).hexdigest()
    if golden != '6795d39e32ef269d814900d1413c849a696ead77850d247ce73af69f619a7a72':
        raise ValueError('Input sequence or pixel reference drifted from the 165d780ed kit')
    cancel = {key: m['checks'][6:] for key, m in plan['modes'].items()}
    if hashlib.sha256(json.dumps(cancel, sort_keys=True).encode()).hexdigest() != (
            'a7f3a94dbc7d3482ac874a7ef2a2f19a01329da051144feca03c12bc471d09fd'):
        raise ValueError('Ctrl+C input sequence or expected screen changed')
    for name, mode in plan['modes'].items():
        if mode['cmd_sha256'] != fixture.installer_hash(name, mode['sha256']):
            raise ValueError('Installer template does not match the disk manifest')
        if mode['disk'] != f'BerryOS-{SOURCE[:9]}-{name}.vdi':
            raise ValueError('Unexpected disk name')
        if tuple(s['name'] for s in mode['checks']) != STAGES:
            raise ValueError('Unexpected stages')
    return plan


def validate_disk(base, mode):
    path = base / mode['disk']
    if digest(path) != mode['sha256']:
        raise ValueError('VDI checksum mismatch: ' + path.name)
    return path


def rgb_hash(path):
    """Decode 8-bit, non-interlaced RGB/RGBA screenshots. Ignore PNG compression and alpha."""
    if path.stat().st_size > 10 * 1024 * 1024:
        raise ValueError('Oversize screenshot')
    data = path.read_bytes()
    if data[:8] != b'\x89PNG\r\n\x1a\n':
        raise ValueError('Not a PNG screenshot')
    off = 8
    src = bytearray()
    channels = 0
    while off < len(data):
        n, tag = struct.unpack_from('>I4s', data, off)
        payload = data[off+8:off+8+n]
        if len(payload) != n or zlib.crc32(tag+payload) != struct.unpack_from('>I',data,off+8+n)[0]:
            raise ValueError('Bad PNG checksum')
        off += n + 12
        if tag == b'IHDR':
            w,h,depth,kind,compress,filt,interlace = struct.unpack('>IIBBBBB',payload)
            if (w,h) != (WIDTH,HEIGHT):
                raise ValueError(f'Display {w}x{h}; need 1280x800 EFI')
            if channels or (depth,compress,filt,interlace) != (8,0,0,0) or kind not in (2,6):
                raise ValueError('Expected 8-bit RGB/RGBA screenshot')
            channels = 3 if kind == 2 else 4
        elif tag == b'IDAT':
            src.extend(payload)
        elif tag == b'IEND':
            if off != len(data) or n != 0:
                raise ValueError('Bad PNG trailer')
            break
    else:
        raise ValueError('Missing PNG trailer')
    stride = WIDTH * channels
    size = (stride+1) * HEIGHT
    stream = zlib.decompressobj()
    raw = stream.decompress(src, size+1)
    if not channels or len(raw) != size or not stream.eof or stream.unused_data:
        raise ValueError('Bad PNG raster length')
    prev = bytearray(stride)
    sha = hashlib.sha256()
    for pos in range(0, size, stride+1):
        kind = raw[pos]
        row = bytearray(raw[pos+1:pos+1+stride])
        if kind == 2 and not any(row):
            row = prev
        elif kind:
            if kind > 4:
                raise ValueError('Unknown PNG filter')
            for j, value in enumerate(row):
                a = row[j-channels] if j >= channels else 0
                b = prev[j]
                if kind == 1:
                    delta = a
                elif kind == 2:
                    delta = b
                elif kind == 3:
                    delta = (a+b)//2
                else:
                    c = prev[j-channels] if j >= channels else 0
                    pa,pb,pc = abs(b-c),abs(a-c),abs(a+b-c-c)
                    delta = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                row[j] = (value + delta) & 255
        prev = row
        if channels == 4:
            rgb = row.copy()
            del rgb[3::4]
            sha.update(rgb)
        else:
            sha.update(row)
    return sha.hexdigest()


def vbox_path(explicit):
    cpu = os.environ.get('PROCESSOR_ARCHITEW6432', platform.machine()).lower()
    if cpu not in ('x86_64','amd64','x64'):
        raise RuntimeError('Intel/AMD x86-64 host required for this VirtualBox guest. See README.txt for QEMU.')
    if explicit:
        files = [Path(explicit).expanduser().resolve()]
    elif os.name == 'nt':
        files = [Path(os.environ.get('ProgramW6432', os.environ.get('ProgramFiles', r'C:\Program Files'))) / 'Oracle/VirtualBox/VBoxManage.exe']
        if os.environ.get('VBOX_MSI_INSTALL_PATH'):
            files.append(Path(os.environ['VBOX_MSI_INSTALL_PATH']) / 'VBoxManage.exe')
    else:
        files = [Path(shutil.which('VBoxManage') or '/Applications/VirtualBox.app/Contents/MacOS/VBoxManage')]
    for path in files:
        if path.is_file():
            return path.resolve()
    raise RuntimeError('VBoxManage not found. Pass --vbox with its full path.')


class VBox:
    frontend = 'headless'

    def __init__(self, exe, work, engine):
        self.engine = engine
        self.exe, self.work = exe, work.resolve()
        self.uid = str(uuid.uuid4())
        self.name = 'BerryVT-' + self.uid[:12]
        self.created = False
        self.env = dict(os.environ, VBOX_USER_HOME=str(self.work / 'profile'))
        (self.work / 'profile').mkdir(parents=True,exist_ok=False)

    def run(self, *args):
        proc = subprocess.run([str(self.exe), *map(str,args)], env=self.env, cwd=self.work,
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
        if proc.returncode:
            message = (proc.stderr or proc.stdout).decode('utf-8', 'replace').strip()
            raise RuntimeError(f'{args[0]}: {message[-900:]}')
        return proc.stdout.decode('utf-8', 'replace').strip()

    def vm(self, op, *args):
        return self.run(op, self.uid, *args)

    def info(self, ident):
        info = self.run('showvminfo', ident, '--machinereadable')
        return {s.partition('=')[0]:s.partition('=')[2].strip('"') for s in info.splitlines() if '=' in s}

    @staticmethod
    def config(fields):
        return Path(fields.get('CfgFile','').replace('\\\\','\\')).resolve()

    def state(self):
        fields = self.info(self.uid)
        path = self.config(fields)
        if (fields.get('UUID','').strip('{}').lower() != self.uid or fields.get('name') != self.name
                or not path.is_relative_to(self.work) or path.suffix != '.vbox'):
            raise RuntimeError('Unexpected VM identity/path; stopped without controlling that machine.')
        return fields['VMState']

    def start(self, source):
        self.run('createvm','--name',self.name,'--uuid',self.uid,'--basefolder',self.work,'--ostype','Other_64','--register')
        self.created = True
        if self.state() != 'poweroff':
            raise RuntimeError('New guest not powered off')
        self.vm('modifyvm','--memory','512','--cpus','1','--firmware','efi64','--ioapic','on',
                '--graphicscontroller','vboxsvga','--vram','32','--nic1','none','--uart1','off',
                '--boot1','disk','--boot2','none','--boot3','none','--boot4','none')
        if self.engine != 'default':
            self.vm('modifyvm', '--vm-execution-engine', self.engine)
        self.vm('setextradata','VBoxInternal2/EfiGraphicsResolution','1280x800')
        self.vm('storagectl','--name','SATA','--add','sata','--controller','IntelAhci')
        disk = self.work / self.name / 'test.vdi'
        self.run('clonemedium','disk',source,disk,'--format','VDI')
        self.vm('storageattach','--storagectl','SATA','--port','0','--device','0','--type','hdd','--medium',disk)
        self.vm('startvm','--type','headless')

    def send(self, keys):
        if self.state() != 'running':
            raise RuntimeError('Guest not running')
        for key in keys:
            self.vm('controlvm','keyboardputscancode',*scancodes(key))
            time.sleep(.075)

    def shot(self, path):
        self.vm('controlvm','screenshotpng',path)

    def close(self):
        if not self.created:
            return
        deadline = time.monotonic()+20
        def cleanup_state():
            # After an unsuccessful launch the COM object may still be unlocking.
            while True:
                try:
                    return self.state()
                except RuntimeError as exc:
                    if 'The object is not ready' not in str(exc) or time.monotonic() >= deadline:
                        raise
                    time.sleep(.6)
        if cleanup_state() in ('running','paused','stuck'):
            self.vm('controlvm','poweroff')
        while cleanup_state() not in ('poweroff','aborted'):
            if time.monotonic() > deadline:
                raise RuntimeError('Guest not stopped; temporary VM retained for inspection.')
            time.sleep(.5)
        # VBoxHeadless can hold a session lock briefly after poweroff/start failure.
        while True:
            try:
                self.vm('unregistervm','--delete')
                self.created = False
                return
            except RuntimeError as exc:
                if ('locked' not in str(exc).lower() or time.monotonic() >= deadline
                        or cleanup_state() not in ('poweroff','aborted')):
                    raise
                time.sleep(.6)


def capture(box, stage, path, timeout):
    deadline = time.monotonic()+timeout
    last = 'waiting for EFI'
    while True:
        path.unlink(missing_ok=True)
        try:
            box.shot(path)
            actual = rgb_hash(path)
            if actual == stage['rgb_sha256']:
                return actual
            last = 'RGB mismatch: ' + actual
        except (FileNotFoundError, ValueError, struct.error, zlib.error, RuntimeError) as exc:
            last = str(exc)
        if time.monotonic() >= deadline:
            raise RuntimeError(f"{stage['name']}: {last}")
        time.sleep(.8)


def engine_marker(line):
    if 'Falling back on IEM' in line:
        return 'interpreter'
    if 'HM: Using VT-x implementation' in line or 'HM: Using AMD-V implementation' in line:
        return 'hwvirt'
    if 'NEM: Successfully set up partition' in line:
        return 'native-api'
    return None


def engine_from_log(lines):
    # Keep the active marker, not just the requested setting or an attempted fallback.
    engines = {engine_marker(s) for s in lines} - {None}
    if len(engines) == 1:
        return engines.pop()
    return 'unconfirmed'


def exercise(box, root, mode, entry, kit):
    source = validate_disk(kit,mode)
    try:
        box.start(source)
        entry['machine'] = box.uid
        for stage in mode['checks']:
            item = {'name':stage['name'],'status':'FAIL'}
            entry['checks'].append(item)
            if stage['keys']:
                box.send(stage['keys'])
            dest = root / (stage['name']+'.png')
            item['rgb_sha256'] = capture(box,stage,dest,180 if stage['name']=='boot' else 30)
            item['png_sha256'] = digest(dest)
            item['status']='PASS'
            print(entry['variant'], stage['name'], 'PASS', flush=True)
        if box.frontend == 'gui':
            box.confirm_window()
    except Exception as exc:
        entry['guest_error'] = str(exc)
        raise
    finally:
        if hasattr(box, 'details'):
            entry['desktop'] = box.details
        try:
            # Preserve hypervisor diagnostics before the isolated machine is removed.
            log = box.work / box.name / 'Logs' / 'VBox.log'
            if log.is_file():
                lines = log.read_text(errors='replace').splitlines()
                entry['observed_engine'] = engine_from_log(lines)
                # Early VT-x/AMD-V markers may precede hundreds of verbose log entries.
                entry['hypervisor'] = [s[:256] for s in lines if engine_marker(s)][:12]
                entry['hypervisor'] += [s[:256] for s in lines if 'VERR_' in s][-6:]
        except OSError:
            pass
        try:
            box.close()
            entry['cleanup'] = 'OK'
        except Exception as exc:
            entry['cleanup_error'] = str(exc)
            if 'guest_error' not in entry:
                raise
        finally:
            entry['source_unchanged'] = digest(source) == mode['sha256']
    if not entry['source_unchanged']:
        raise ValueError('Input VDI changed')
    if box.engine in fixture.TAGS and entry.get('observed_engine') != box.engine:
        raise ValueError('Requested execution engine not proven by VBox.log')
    entry['status']='PASS'


def audit(root, plan, frontend):
    """Recheck a local result directory against the shipped image and reference hashes."""
    report = json.loads((root / 'report.json').read_bytes())
    if (report.get('commit') != plan['commit'] or report.get('status') != 'PASS'
            or report.get('frontend') != frontend or report.get('backend') != 'VirtualBox'
            or not report.get('version')):
        raise ValueError('Not a successful matching VirtualBox report')
    requested = report['requested']
    keys = list(plan['modes']) if requested == 'Both' else [requested]
    if [r['variant'] for r in report['results']] != keys:
        raise ValueError('Wrong variant count or order')
    for variant, result in zip(keys, report['results']):
        mode = plan['modes'][variant]
        if (result['status'] != 'PASS' or result['vdi_sha256'] != mode['sha256']
                or result['cleanup'] != 'OK' or result['source_unchanged'] is not True
                or len(result['checks']) != len(mode['checks'])):
            raise ValueError('Incomplete result: '+variant)
        engine = report['requested_engine']
        if engine in fixture.TAGS and (result.get('observed_engine') != engine
                or engine_from_log(result['hypervisor']) != engine):
            raise ValueError('Unconfirmed engine or inconsistent log marker')
        if frontend == 'gui':
            desktop = result['desktop']
            window = desktop['window']
            if (desktop['verb'] != 'open' or desktop['exit_code'] != 0
                    or desktop.get('tampered_disk_rejected_before_creation') is not True
                    or desktop['session_name'] != 'GUI/Qt'
                    or desktop['installer_sha256'] != fixture.installer_hash(variant, mode['sha256'], engine)
                    or not desktop['process_record'] or not window['title_matches']
                    or window['width'] <= 0 or window['height'] <= 0
                    or not window['visible'] or window['exe'] != 'VirtualBoxVM.exe'
                    or window['vm'] != fixture.vm_name(variant, engine) or window['pid'] <= 0):
                raise ValueError('Missing GUI or shell evidence')
        for stage, actual in zip(mode['checks'], result['checks']):
            path = root / variant / (stage['name']+'.png')
            if (stage['name'] != actual['name'] or actual['status'] != 'PASS'
                    or actual['rgb_sha256'] != stage['rgb_sha256']
                    or digest(path) != actual['png_sha256'] or rgb_hash(path) != stage['rgb_sha256']):
                raise ValueError(f"Wrong evidence: {variant}/{stage['name']}")
    print('Evidence verified:', ', '.join(keys))


def main(factory=VBox):
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--kit', type=Path, required=True)
    cli.add_argument('--sha256', required=True)
    cli.add_argument('--output', type=Path)
    cli.add_argument('--audit', type=Path, help='recheck pixels in a result directory, no VM')
    cli.add_argument('--mode',choices=['Large','Standard','Both'],default='Both')
    cli.add_argument('--engine',choices=['default','interpreter','recompiler','hwvirt','native-api'],default='default')
    cli.add_argument('--vbox',help='absolute path to VBoxManage')
    args=cli.parse_args()
    kit = args.kit.resolve()
    plan = load_plan(kit, args.sha256)
    if args.audit:
        result = json.loads((args.audit/'report.json').read_bytes())
        if (result['requested'] != args.mode or result['plan_sha256'] != args.sha256
                or result['requested_engine'] != args.engine):
            raise ValueError('Wrong audit variant or input manifest')
        for variant, entry in plan['modes'].items():
            if args.mode in ('Both', variant):
                validate_disk(kit, entry)
        audit(args.audit, plan, factory.frontend)
        return 0
    if not args.output:
        cli.error('--output is required when booting')
    out = args.output.resolve()
    out.mkdir(mode=0o700,parents=True,exist_ok=False)
    report={'status':'FAIL','commit':plan['commit'],'backend':'VirtualBox','frontend':factory.frontend,'requested_engine':args.engine,
            'plan_sha256':args.sha256, 'requested':args.mode,'utc':datetime.datetime.now(datetime.timezone.utc).isoformat(), 'results':[]}
    if os.environ.get('BERRY_PROBE_ORIGIN'):
        report['ci'] = {'run': os.environ['GITHUB_RUN_ID'], 'revision': os.environ['GITHUB_SHA'],
                        'origin': os.environ['BERRY_PROBE_ORIGIN']}
    try:
        exe=vbox_path(args.vbox)
        for key,mode in plan['modes'].items():
            if args.mode not in (key,'Both'):
                continue
            path=out/key
            path.mkdir()
            entry={'variant':key,'status':'FAIL','checks':[], 'vdi_sha256':mode['sha256'], 'grid':mode['grid']}
            report['results'].append(entry)
            box=factory(exe,out.parent / ('vm-'+key+'-'+uuid.uuid4().hex[:6]),args.engine)
            entry['machine']=box.uid
            report['version']=box.run('--version')
            exercise(box,path,mode,entry,kit)
        expected=2 if args.mode=='Both' else 1
        if len(report['results']) != expected or not all(e['status']=='PASS' and len(e['checks'])==len(STAGES) for e in report['results']):
            raise ValueError('Incomplete evidence')
        report['status']='PASS'
        (out/'report.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
        audit(out, plan, factory.frontend)
    except (Exception,KeyboardInterrupt) as exc:
        report['status']='FAIL'
        report['error']=str(exc) or type(exc).__name__
        print('Not passed:',report['error'],file=sys.stderr)
    finally:
        (out/'report.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n', encoding='utf-8')
        print('Report:',out/'report.json')
    return 0 if report['status']=='PASS' else 1


if __name__=='__main__':
    sys.exit(main())
