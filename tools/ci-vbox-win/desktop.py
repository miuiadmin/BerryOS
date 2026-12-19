"""Windows Shell open and visible-window checks for the exact public .cmd pair."""
from pathlib import Path
import re
import time
import subprocess
import sys
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
import fixture
import verify

# Use the Windows open verb (as used by Explorer), not cmd /c or an emulated
# installer. Only inspect the assigned VirtualBoxVM process, not the host screen.
OPEN = r'''
$ErrorActionPreference = 'Stop'
$start = [Diagnostics.ProcessStartInfo]::new()
$start.FileName = $env:BERRY_INSTALLER
$start.WorkingDirectory = [IO.Path]::GetDirectoryName($start.FileName)
$start.Verb = 'open'
$start.UseShellExecute = $true
$child = [Diagnostics.Process]::Start($start)
if (!$child -or !$child.WaitForExit(100000)) { throw 'Shell open did not finish in 100 seconds' }
if ($child.ExitCode -ne 0) { throw "Installer failed: $($child.ExitCode)" }
'''

def window_info(pid, name):
    # A Qt dialog can be Process.MainWindow, so enumerate all top-level windows
    # belonging to the PID taken from this guest's own VirtualBox log.
    import ctypes as c
    from ctypes import wintypes as w
    user = c.WinDLL('user32', use_last_error=True)
    callback = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    user.EnumWindows.argtypes = [callback, w.LPARAM]
    user.GetWindowThreadProcessId.argtypes = [w.HWND, c.POINTER(w.DWORD)]
    user.GetWindowTextW.argtypes = [w.HWND, w.LPWSTR, c.c_int]
    user.IsWindowVisible.argtypes = [w.HWND]
    user.GetClientRect.argtypes = [w.HWND, c.POINTER(w.RECT)]
    found = []

    @callback
    def visit(hwnd, _):
        owner = w.DWORD()
        user.GetWindowThreadProcessId(hwnd, c.byref(owner))
        if owner.value != pid:
            return True
        rect = w.RECT()
        if not user.GetClientRect(hwnd, c.byref(rect)):
            return True
        title = c.create_unicode_buffer(512)
        user.GetWindowTextW(hwnd, title, len(title))
        found.append(dict(pid=pid, visible=bool(user.IsWindowVisible(hwnd)),
                          title_matches=name in title.value, width=rect.right, height=rect.bottom))
        return True

    if not user.EnumWindows(visit, 0):
        raise c.WinError(c.get_last_error())
    return found


class Desktop(verify.VBox):
    frontend = 'gui'

    def powershell(self, code):
        # The plain dict copied from Windows os.environ has uppercase keys.
        shell = Path(self.env['SYSTEMROOT']) / 'System32/WindowsPowerShell/v1.0/powershell.exe'
        proc = subprocess.run([shell, '-NoProfile', '-NonInteractive', '-Command', code],
                              cwd=self.work, env=self.env, stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=115)
        if proc.returncode:
            raise RuntimeError(proc.stderr.decode('utf-8', 'replace')[-900:])
        return proc.stdout.decode('utf-8-sig').strip()

    def check_rejection(self, script, source):
        # Corrupt a disposable copy, never the disk being installed. Require the
        # checksum-specific failure, not just an arbitrary non-zero exit code.
        trial = self.work / 'tamper-test'
        (trial / 'kit').mkdir(parents=True)
        sample = bytearray(source.read_bytes())
        sample[-1] ^= 1
        (trial / 'kit' / source.name).write_bytes(sample)
        (trial / script.name).write_bytes(script.read_bytes())
        proc = subprocess.run([self.env['COMSPEC'], '/d', '/c', script.name], cwd=trial,
                              env=self.env, stdin=subprocess.DEVNULL, capture_output=True, timeout=50)
        if (proc.returncode != 1 or b'VDI checksum mismatch' not in proc.stderr + proc.stdout
                or (self.work / self.name).exists() or self.name in self.run('list', 'vms')):
            reason = (proc.stderr + proc.stdout).decode('utf-8', 'replace')[-1000:]
            raise RuntimeError(f'Unexpected installer tamper test: {proc.returncode}: {reason}')
        self.details['tampered_disk_rejected_before_creation'] = True

    def start(self, source):
        if self.engine != 'interpreter':
            raise ValueError('The distributed GUI installers use IEM')
        mode = next(k for k in ('Large', 'Standard')
                    if source.name == f'BerryOS-{fixture.SOURCE[:9]}-{k}.vdi')
        self.name = f'BerryOS-{fixture.SOURCE[:9]}-IEM-{mode}'
        script = source.parent.parent / f'Install-{mode}.cmd'
        # Refuse collisions before launching. Even the VM registration and
        # LocalAppData tree are private to this invocation.
        appdata = self.work / 'appdata'
        appdata.mkdir(exist_ok=False)
        self.work = appdata / 'BerryOS-Preview'
        self.work.mkdir()
        self.env.update(LOCALAPPDATA=str(appdata), BERRY_INSTALLER=str(script))
        if (self.work / self.name).exists() or self.name in self.run('list', 'vms'):
            raise RuntimeError('Installer target already exists')
        with script.open('xb') as f:
            f.write(fixture.installer(mode, verify.digest(source)))
        self.details = {'verb': 'open', 'installer_sha256': verify.digest(script)}
        self.check_rejection(script, source)
        try:
            self.powershell(OPEN)
        except Exception:
            # The installer can pause on failure. Save the first partial state,
            # and, only if no VM exists, reproduce its diagnostics on stdin EOF.
            target = self.work / self.name
            self.details['machine_folder'] = target.is_dir()
            self.details['disk_created'] = (target / 'System.vdi').is_file()
            if not target.exists() and self.name not in self.run('list', 'vms'):
                with (self.work / 'cmd.log').open('xb') as log:
                    proc = subprocess.run([self.env['COMSPEC'], '/d', '/c', script.name],
                                          cwd=script.parent, env=self.env, stdin=subprocess.DEVNULL,
                                          stdout=log, stderr=subprocess.STDOUT, timeout=90)
                self.details['diagnostic_exit'] = proc.returncode
                self.details['diagnostic'] = (self.work / 'cmd.log').read_text(errors='replace')[-1400:]
            if target.is_dir() and self.name in self.run('list', 'vms'):
                fields = self.info(self.name)
                if self.config(fields) == (target / (self.name + '.vbox')).resolve():
                    self.uid = str(uuid.UUID(fields['UUID']))
                    self.created = True
                    self.details['state_after_failure'] = self.state()
                    self.details['registered_settings'] = {key: value for key, value in fields.items()
                        if key in ('firmware', 'memory', 'graphicscontroller', 'storagecontrollername0',
                                   'SessionName', 'VMExecutionEngine', 'vramext', 'vram')}
            raise
        self.details['exit_code'] = 0
        fields = self.info(self.name)
        expected = self.work / self.name / (self.name + '.vbox')
        if self.config(fields) != expected.resolve() or fields['name'] != self.name:
            raise RuntimeError('Unexpected desktop target')
        self.uid = str(uuid.UUID(fields['UUID']))
        self.created = True
        if self.state() != 'running':
            raise RuntimeError('Installer exited but VM is not running')
        if not (self.work / self.name / 'System.vdi').is_file():
            raise RuntimeError('Expected a private clone')
        self.details['session_name'] = fields.get('SessionName')
        print('Shell open:', self.details, flush=True)

    def confirm_window(self):
        log = self.work / self.name / 'Logs' / 'VBox.log'
        data = log.read_text(errors='replace')
        pid = re.search(r'Process ID:\s*(\d+)', data)
        exe = re.search(r'Executable:\s*([^\r\n]+)', data)
        self.details['process_record'] = bool(pid and exe)
        if not pid or not exe or Path(exe[1].strip()) != self.exe.with_name('VirtualBoxVM.exe'):
            raise RuntimeError('No matching VirtualBoxVM process record in guest log')
        ident = int(pid[1])
        deadline = time.monotonic() + 15
        while True:
            candidates = window_info(ident, self.name)
            for window in candidates:
                if (window['visible'] and window['title_matches'] and
                        window['width'] > 0 and window['height'] > 0):
                    self.details['window'] = dict(window, exe='VirtualBoxVM.exe', vm=self.name)
                    print('Visible desktop window:', self.details['window'], flush=True)
                    return
            if time.monotonic() >= deadline:
                self.details['windows'] = candidates[:12]
                raise RuntimeError('No visible guest window with exact VM name')
            time.sleep(.5)


if __name__ == '__main__':
    sys.exit(verify.main(Desktop))
