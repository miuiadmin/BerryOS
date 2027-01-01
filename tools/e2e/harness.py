"""Production VM harness for BerryOS black-box E2E tests.

Boots the real shipped production image (`noktest=1`, `demo-face=off`, HVF/KVM/TCG),
manages persistent data disks (FAT16 desktop profile or FAT12 sealed volume),
parses online SEMTREE records when emitted, and drives real tablet/keyboard input.
"""
from __future__ import annotations

from dataclasses import dataclass
import importlib.util
import os
from pathlib import Path
import platform
import shlex
import shutil
import socket
import subprocess
import sys
import tempfile
import time

from .qmp import QmpClient, content_band, read_ppm, rect_change_ratio
from .sentinel import E2EError, HealthSentinel

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "tools"
DISK_SEAL = b"BERRYOSVBLK!"
SMK_NAME11 = b"GUI8    SMK"

APP_ORDER: tuple[str, ...] = (
    "BROWSER",
    "CAMERA",
    "FILES",
    "MMS",
    "CONTACTS",
    "PHOTOS",
    "SETTINGS",
    "TERMINAL",
)

# Display profiles matching berry_guiproto::display_spec & launcher layout.
DISPLAYS: dict[str, dict] = {
    "1920x1080@60": {
        "w": 1920,
        "h": 1080,
        "back": (688, 1020),
        "home": (960, 1020),
        "recents": (1232, 1020),
        "sb_h": 72,
        "nav_h": 120,
        "apps": {
            "BROWSER": (320, 264),
            "CAMERA": (576, 264),
            "FILES": (832, 264),
            "MMS": (1088, 264),
            "CONTACTS": (584, 843),
            "PHOTOS": (835, 843),
            "SETTINGS": (1085, 843),
            "TERMINAL": (1336, 843),
        },
    },
    "1080x1920@60": {
        "w": 1080,
        "h": 1920,
        "back": (270, 1852),
        "home": (540, 1852),
        "recents": (815, 1852),
        "sb_h": 117,
        "nav_h": 135,
        "apps": {
            "BROWSER": (157, 253),
            "CAMERA": (415, 253),
            "FILES": (672, 253),
            "MMS": (930, 253),
            "CONTACTS": (157, 1678),
            "PHOTOS": (415, 1678),
            "SETTINGS": (672, 1678),
            "TERMINAL": (930, 1678),
        },
    },
    "800x600@60": {
        "w": 800,
        "h": 600,
        "back": (249, 566),
        "home": (400, 566),
        "recents": (551, 566),
        "sb_h": 40,
        "nav_h": 67,
        "apps": {
            "BROWSER": (115, 146),
            "CAMERA": (257, 146),
            "FILES": (399, 146),
            "MMS": (541, 146),
            "CONTACTS": (191, 468),
            "PHOTOS": (330, 468),
            "SETTINGS": (469, 468),
            "TERMINAL": (608, 468),
        },
    },
}

BOOT_TIMEOUT_S = {"hvf": 120.0, "kvm": 120.0, "tcg": 300.0}
OPEN_MIN_RATIO = 0.25
HOME_MAX_RATIO = 0.03


@dataclass(frozen=True)
class VMConfig:
    image: Path
    code: Path
    qemu: str = "qemu-system-aarch64"
    accel: str = "auto"
    display: str = "1080x1920@60"
    mem: str = "256M"
    smp: int = 1
    gpu: str = "virtio-gpu"  # virtio-gpu | ramfb
    disk_format: str = "auto"  # auto | fat16 | fat12
    net: bool = False  # attach virtio-net + QEMU user SLIRP NIC when True
    boot_timeout: float | None = None

    def resolved_accel(self) -> str:
        if self.accel != "auto":
            if self.accel not in ("hvf", "kvm", "tcg"):
                raise E2EError(f"unsupported accel: {self.accel!r}", stage="config")
            return self.accel
        if sys.platform == "darwin" and platform.machine() == "arm64":
            return "hvf"
        if sys.platform.startswith("linux") and Path("/dev/kvm").exists():
            return "kvm"
        return "tcg"

    def resolved_timeout(self) -> float:
        if self.boot_timeout is not None:
            return self.boot_timeout
        return BOOT_TIMEOUT_S[self.resolved_accel()]

    def resolved_disk_format(self) -> str:
        if self.disk_format != "auto":
            if self.disk_format not in ("fat16", "fat12"):
                raise E2EError(f"unsupported disk format: {self.disk_format!r}", stage="config")
            return self.disk_format
        # GPT desktop images (out/gpt/berryos.img) use BerryOS Desk v1! FAT16 data disks;
        # older MBR out/berryos.img images expect the sealed FAT12 disk.
        if self.image.exists():
            try:
                head = self.image.read_bytes()[:1024]
                if len(head) >= 520 and head[512:520] == b"EFI PART":
                    return "fat16"
            except OSError:
                pass
        return "fat12"


def default_edk2_code() -> Path:
    candidates: list[Path] = []
    for env_key in ("AAVMF_CODE", "BERRY_EDK2_CODE"):
        val = os.environ.get(env_key)
        if val:
            candidates.append(Path(val))
    candidates.extend(
        [
            Path("/opt/homebrew/share/qemu/edk2-aarch64-code.fd"),
            Path("/home/linuxbrew/.linuxbrew/share/qemu/edk2-aarch64-code.fd"),
            Path("/usr/share/AAVMF/AAVMF_CODE.fd"),
            Path("/usr/share/qemu-efi-aarch64/AAVMF_CODE.fd"),
        ]
    )
    for cand in candidates:
        if cand.is_file():
            return cand
    raise E2EError("EDK2 AArch64 firmware not found; pass --code or set AAVMF_CODE", stage="config")


def default_image() -> Path:
    for cand in (ROOT / "out/gpt/berryos.img", ROOT / "out/berryos.img"):
        if cand.is_file():
            return cand
    return ROOT / "out/berryos.img"


def _load_tool(name: str):
    path = TOOLS / f"{name}.py"
    if str(TOOLS) not in sys.path:
        sys.path.insert(0, str(TOOLS))
    spec = importlib.util.spec_from_file_location(f"berry_tool_{name.replace('-', '_')}", path)
    if spec is None or spec.loader is None:
        raise E2EError(f"cannot import helper module: {path}", stage="setup")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def create_data_disk(path: Path, fmt: str) -> None:
    """Create a fresh persistent data disk without smoke sentinels."""
    path = Path(path)
    if path.exists():
        path.unlink()
    if fmt == "fat16":
        core_data = _load_tool("core_data")
        core_data.create(path, desktop=True, mib=16)
        return
    if fmt == "fat12":
        proc = subprocess.run(
            [sys.executable, str(TOOLS / "mkfat.py"), str(path)],
            cwd=str(ROOT),
            capture_output=True,
            text=True,
            check=False,
        )
        if proc.returncode != 0:
            raise E2EError(f"mkfat.py failed: {proc.stderr or proc.stdout}", stage="setup")
        with path.open("r+b") as f:
            f.seek(0)
            f.write(DISK_SEAL)
        head = path.read_bytes()[:65536]
        if head[: len(DISK_SEAL)] != DISK_SEAL or SMK_NAME11 in head:
            raise E2EError(f"invalid FAT12 data disk seal or unexpected smoke sentinel: {path}", stage="setup")
        return
    raise E2EError(f"unknown data disk format: {fmt!r}", stage="setup")


def read_data_file(disk: Path, fmt: str, guest_name: str) -> bytes | None:
    """Read a file back from the guest's persistent FAT data disk on the host."""
    clean = guest_name.lstrip("/")
    if fmt == "fat16":
        imgledger = _load_tool("imgledger")
        try:
            files = imgledger.fat_files(disk, ("/" + clean,))
            return files.get("/" + clean)
        except Exception as exc:
            if "镜像内无文件" in str(exc):
                return None
            raise E2EError(f"FAT16 readback error for {guest_name}: {exc}", stage="disk-readback") from exc
    if fmt == "fat12":
        gui8 = _load_tool("gui8-smoke")
        vol = gui8.Fat12Volume(disk)
        stem, _, ext = clean.upper().partition(".")
        name11 = f"{stem[:8]:<8}{ext[:3]:<3}".encode("ascii")
        try:
            return vol.read_file(name11)
        except (KeyError, FileNotFoundError):
            return None
        except (ValueError, RuntimeError) as exc:
            raise E2EError(f"FAT12 volume corruption while reading {guest_name}: {exc}", stage="disk-readback") from exc
    raise E2EError(f"unknown data disk format: {fmt!r}", stage="disk-readback")


def build_qemu_command(
    cfg: VMConfig,
    *,
    vars_path: Path,
    disk_path: Path,
    ram_path: Path,
    serial_path: Path,
    qmp_sock: Path,
    serial_sock: Path | None = None,
    rtc: int | None = None,
) -> list[str]:
    """Construct production QEMU command line matching `berry device start`."""
    accel = cfg.resolved_accel()
    if cfg.display not in DISPLAYS:
        raise E2EError(
            f"unsupported display {cfg.display!r}; choose from {', '.join(DISPLAYS)}",
            stage="config",
        )
    fmt = "qcow2" if cfg.image.suffix == ".qcow2" else "raw"
    cpu = "host" if accel in ("hvf", "kvm") else "cortex-a72"
    cmd = [
        cfg.qemu,
        "-machine",
        "virt,memory-backend=mem",
        "-accel",
        accel,
        "-cpu",
        cpu,
        "-smp",
        str(cfg.smp),
        "-m",
        cfg.mem,
        "-display",
        "none",
        "-monitor",
        "none",
        "-no-reboot",
        "-object",
        f"memory-backend-file,id=mem,size={cfg.mem},mem-path={ram_path},share=on",
        *(
            [
                "-chardev",
                f"socket,id=ser0,path={serial_sock},server=on,wait=off,logfile={serial_path}",
                "-serial",
                "chardev:ser0",
            ]
            if serial_sock is not None
            else ["-serial", f"file:{serial_path}"]
        ),
        "-drive",
        f"if=pflash,format=raw,readonly=on,file={cfg.code}",
        "-drive",
        f"if=pflash,format=raw,file={vars_path}",
        "-drive",
        f"if=none,file={cfg.image},format={fmt},id=bb,snapshot=on",
        "-device",
        "qemu-xhci",
        "-device",
        "usb-storage,drive=bb",
        "-global",
        "virtio-mmio.force-legacy=false",
        "-drive",
        f"if=none,id=dd,format=raw,file={disk_path},cache.writeback=off",
        "-device",
        "virtio-blk-device,drive=dd",
        "-device",
        "virtio-tablet-device",
        "-device",
        "virtio-keyboard-device",
    ]
    if cfg.gpu == "virtio-gpu":
        cmd += ["-device", "virtio-gpu-device", "-device", "ramfb"]
    elif cfg.gpu == "ramfb":
        cmd += ["-device", "ramfb"]
    else:
        raise E2EError(f"unsupported gpu: {cfg.gpu!r}", stage="config")

    if cfg.net:
        cmd += ["-netdev", "user,id=n0", "-device", "virtio-net-device,netdev=n0"]

    fw_keys = [("display", cfg.display)]
    if accel in ("hvf", "kvm"):
        fw_keys.append(("accel", accel))
    fw_keys += [
        ("noktest", "1"),
        ("demo-face", "off"),
        ("rtc", str(int(time.time()) if rtc is None else rtc)),
    ]
    for k, v in fw_keys:
        cmd += ["-fw_cfg", f"name=opt/berry/{k},string={v}"]
    cmd += ["-qmp", f"unix:{qmp_sock},server=on,wait=off"]
    return cmd


class ProdVM:
    """Managed single boot of a BerryOS production image with live health sentinel."""

    def __init__(
        self,
        cfg: VMConfig,
        *,
        boot_dir: Path,
        data_disk: Path,
        allow_fatal_names: frozenset[str] = frozenset(),
    ) -> None:
        self.cfg = cfg
        self.boot_dir = Path(boot_dir)
        self.boot_dir.mkdir(parents=True, exist_ok=True)
        self.data_disk = Path(data_disk)
        self.ram_path = self.boot_dir / "ram.bin"
        self.vars_path = self.boot_dir / "vars.fd"
        self.serial_path = self.boot_dir / "serial.log"
        self.qemu_log_path = self.boot_dir / "qemu.log"
        self.cmd_path = self.boot_dir / "cmd.txt"
        self.prof = DISPLAYS[cfg.display]
        self.sentinel = HealthSentinel(self.serial_path, allow_fatal_names=allow_fatal_names)
        self._sock_dir = Path(tempfile.mkdtemp(prefix="berry-e2e.", dir="/tmp"))
        self.qmp_sock = self._sock_dir / "q.sock"
        self.serial_sock = self._sock_dir / "s.sock"
        self.proc: subprocess.Popen[bytes] | None = None
        self._qemu_fh = None
        self.qmp: QmpClient | None = None
        self.t0 = 0.0
        self.boot_seconds: float | None = None
        self.base_frame: tuple[int, int, bytes] | None = None

    def start(self) -> None:
        if not self.cfg.image.is_file():
            raise E2EError(f"production image not found: {self.cfg.image}", stage="boot")
        if shutil.which(self.cfg.qemu) is None:
            raise E2EError(f"QEMU binary not found in PATH: {self.cfg.qemu}", stage="boot")
        subprocess.run(
            [sys.executable, str(TOOLS / "mkvars.py"), str(self.vars_path)],
            cwd=str(ROOT),
            check=True,
        )
        cmd = build_qemu_command(
            self.cfg,
            vars_path=self.vars_path,
            disk_path=self.data_disk,
            ram_path=self.ram_path,
            serial_path=self.serial_path,
            qmp_sock=self.qmp_sock,
            serial_sock=self.serial_sock,
        )
        self.cmd_path.write_text(shlex.join(cmd) + "\n", encoding="utf-8")
        self._qemu_fh = self.qemu_log_path.open("wb")
        self.t0 = time.monotonic()
        self.proc = subprocess.Popen(
            cmd,
            stdin=subprocess.DEVNULL,
            stdout=self._qemu_fh,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )

    def wait_desktop(self, settle_s: float = 4.0) -> float:
        """Wait until `LAUNCH ok` appears, connect QMP, and capture stable desktop baseline."""
        assert self.proc is not None
        timeout = self.cfg.resolved_timeout()
        deadline = time.monotonic() + timeout
        while True:
            self.sentinel.assert_healthy(stage="boot")
            if self.sentinel.has_launched():
                self.boot_seconds = time.monotonic() - self.t0
                break
            rc = self.proc.poll()
            if rc is not None:
                raise E2EError(
                    f"QEMU exited rc={rc} before LAUNCH ok (see {self.qemu_log_path})",
                    stage="boot",
                    log_path=self.serial_path,
                )
            if time.monotonic() >= deadline:
                raise E2EError(
                    f"timed out after {timeout:.0f}s waiting for LAUNCH ok",
                    stage="boot",
                    log_path=self.serial_path,
                )
            time.sleep(0.2)

        self.qmp = QmpClient(self.qmp_sock)
        self.sleep_checked(settle_s, stage="desktop-settle")
        self.base_frame = self.capture("desktop_base")
        return self.boot_seconds

    def sleep_checked(self, seconds: float, *, stage: str) -> None:
        """Sleep while continuously polling the health sentinel for instant fail-fast."""
        end = time.monotonic() + seconds
        while True:
            self.sentinel.assert_healthy(stage=stage)
            rem = end - time.monotonic()
            if rem <= 0:
                return
            time.sleep(min(0.25, rem))

    def capture(self, name: str) -> tuple[int, int, bytes]:
        assert self.qmp is not None
        self.sentinel.assert_healthy(stage=f"capture:{name}")
        path = self.boot_dir / f"{name}.ppm"
        self.qmp.screendump(path)
        return read_ppm(path)

    def tap_point(self, pt: tuple[int, int]) -> None:
        assert self.qmp is not None
        self.sentinel.assert_healthy(stage="tap")
        self.qmp.click(pt[0], pt[1], self.prof["w"], self.prof["h"])

    def tap_app(self, app_id: str) -> None:
        if app_id not in self.prof["apps"]:
            raise E2EError(f"app {app_id!r} not in display profile {self.cfg.display}", stage="tap-app")
        self.tap_point(self.prof["apps"][app_id])

    def open_app(self, app_id: str, *, timeout_s: float = 12.0, tag: str | None = None) -> dict:
        """Tap an app icon and verify both serial launch receipt and screen transition."""
        assert self.base_frame is not None
        before_count = self.sentinel.app_launch_count(app_id)
        t_click = time.monotonic()
        self.tap_app(app_id)
        deadline = t_click + timeout_s
        band = content_band(self.base_frame[0], self.base_frame[1])
        shot_name = tag or f"open_{app_id.lower()}"
        last_ratio = -1.0
        while True:
            self.sentinel.assert_healthy(stage=f"open:{app_id}")
            frame = self.capture(shot_name)
            ratio = rect_change_ratio(self.base_frame, frame, band)
            last_ratio = ratio
            launched = self.sentinel.app_launch_count(app_id) > before_count
            if ratio >= OPEN_MIN_RATIO and launched:
                latency = time.monotonic() - t_click
                self.sleep_checked(1.0, stage=f"settle:{app_id}")
                return {
                    "app": app_id,
                    "open_latency_s": round(latency, 3),
                    "band_diff_ratio": round(ratio, 4),
                    "launches_seen": self.sentinel.app_launch_count(app_id),
                }
            if time.monotonic() >= deadline:
                raise E2EError(
                    f"app {app_id} failed to open within {timeout_s:.1f}s "
                    f"(launched={self.sentinel.app_launch_count(app_id) > before_count}, "
                    f"band_diff={last_ratio:.3f} < {OPEN_MIN_RATIO})",
                    stage=f"open:{app_id}",
                    log_path=self.serial_path,
                )
            time.sleep(0.25)

    def return_home(self, *, max_back_taps: int = 3, tag: str = "back_home") -> dict:
        """Press Back (and fallback Home if needed) and verify desktop is restored."""
        assert self.base_frame is not None
        band = content_band(self.base_frame[0], self.base_frame[1])
        for tap_idx in range(1, max_back_taps + 1):
            self.tap_point(self.prof["back"])
            deadline = time.monotonic() + 3.5
            while time.monotonic() < deadline:
                self.sentinel.assert_healthy(stage="return-home")
                frame = self.capture(f"{tag}_{tap_idx}")
                ratio = rect_change_ratio(self.base_frame, frame, band)
                if 0.0 <= ratio <= HOME_MAX_RATIO:
                    return {"method": "back", "taps": tap_idx, "diff_ratio": round(ratio, 4)}
                time.sleep(0.25)
        # Try explicit Home button as secondary check.
        self.tap_point(self.prof["home"])
        deadline = time.monotonic() + 3.5
        while time.monotonic() < deadline:
            self.sentinel.assert_healthy(stage="return-home")
            frame = self.capture(f"{tag}_home")
            ratio = rect_change_ratio(self.base_frame, frame, band)
            if 0.0 <= ratio <= HOME_MAX_RATIO:
                return {"method": "home", "taps": max_back_taps + 1, "diff_ratio": round(ratio, 4)}
            time.sleep(0.25)
        raise E2EError(
            f"failed to return to desktop after {max_back_taps} Back + 1 Home tap",
            stage="return-home",
            log_path=self.serial_path,
        )

    def tap_content_center(self) -> None:
        self.tap_point((self.prof["w"] // 2, self.prof["h"] // 2))

    def type_text(self, text: str, *, gap: float = 0.06) -> None:
        assert self.qmp is not None
        self.sentinel.assert_healthy(stage="type-text")
        self.qmp.type_text(text, gap=gap)

    def serial_cmd(self, cmd: str, *, timeout_s: float = 5.0) -> str:
        """Send a command to the root serial bsh console and return newly captured serial output."""
        self.sentinel.assert_healthy(stage="serial-cmd")
        start_pos = len(self.sentinel.text)
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.settimeout(2.0)
        try:
            sock.connect(str(self.serial_sock))
            sock.sendall((cmd + "\r").encode("ascii"))
            deadline = time.monotonic() + timeout_s
            while time.monotonic() < deadline:
                self.sentinel.assert_healthy(stage="serial-cmd")
                delta = self.sentinel.text[start_pos:]
                if "bsh> " in delta:
                    return delta
                time.sleep(0.05)
            return self.sentinel.text[start_pos:]
        except OSError:
            return ""
        finally:
            try:
                sock.close()
            except OSError:
                pass

    def serial_send_raw(self, raw: bytes) -> None:
        """Send raw bytes (e.g. b'\\x03' Ctrl-C) to the root serial console without waiting for a prompt."""
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.settimeout(2.0)
        try:
            sock.connect(str(self.serial_sock))
            sock.sendall(raw)
        finally:
            try:
                sock.close()
            except OSError:
                pass

    def hard_kill(self) -> None:
        """Simulate sudden hard power loss (SIGKILL without QMP quit) to test dirty power-off recovery."""
        if self.qmp is not None:
            try:
                self.qmp.close()
            except OSError:
                pass
            self.qmp = None
        if self.proc is not None:
            try:
                self.proc.kill()
                self.proc.wait(timeout=5.0)
            except (OSError, subprocess.TimeoutExpired):
                pass
            self.proc = None
        if self._qemu_fh is not None:
            try:
                self._qemu_fh.close()
            except OSError:
                pass
            self._qemu_fh = None
        self.sentinel.poll()
        self.ram_path.unlink(missing_ok=True)
        shutil.rmtree(self._sock_dir, ignore_errors=True)

    def stop(self) -> None:
        """Gracefully shut down QEMU and clean temporary socket/RAM files."""
        try:
            if self.qmp is not None:
                self.qmp.quit()
                self.qmp = None
        finally:
            if self.proc is not None:
                try:
                    self.proc.wait(timeout=8.0)
                except subprocess.TimeoutExpired:
                    self.proc.terminate()
                    try:
                        self.proc.wait(timeout=5.0)
                    except subprocess.TimeoutExpired:
                        self.proc.kill()
                        self.proc.wait(timeout=3.0)
                self.proc = None
            if self._qemu_fh is not None:
                try:
                    self._qemu_fh.close()
                except OSError:
                    pass
                self._qemu_fh = None
            # Final poll so tail serial lines are included in the report.
            self.sentinel.poll()
            self.ram_path.unlink(missing_ok=True)
            shutil.rmtree(self._sock_dir, ignore_errors=True)

    def __enter__(self) -> "ProdVM":
        self.start()
        return self

    def __exit__(self, exc_type, exc, tb) -> None:
        self.stop()
