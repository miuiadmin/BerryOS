#!/usr/bin/env python3
"""Direction 7.6 end-to-end proof for the official BerryOS app scaffold.

The host half creates both forms through the official ``--new`` entry, builds
the generated Cargo projects for aarch64 musl, runs the source/inline and ELF
import gates, and packages with the Rust mkapp SDK surface.  The optional boot
half puts those exact outputs into disposable EFI/pflash volumes: the GUI
volume is clicked from a decoded SEMTREE record (never a fallback coordinate),
while the headless volume runs the generated binary through ``bsh``.
"""
from __future__ import annotations

import argparse
import atexit
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import struct
import subprocess
import tempfile
import time
import tomllib

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
USER = ROOT / "user"
TARGET = "aarch64-unknown-linux-musl"
P0_FMT = "<IIHHHHBBBB32s"
SEMTREE_RE = re.compile(r"launcher: SEMTREE ([0-9]+) ([0-9a-f]{104})\r?\n")
APP_SEMTREE_RE = re.compile(
    r"SEMTREE window id=(?P<id>[A-Z0-9_-]+) title=[^ ]+ control=[^ ]+ "
    r"control_count=1 x=(?P<x>-?\d+) y=(?P<y>-?\d+) w=(?P<w>\d+) h=(?P<h>\d+)"
)
import sys
sys.path.insert(0, str(TOOLS))
from mkapp import _cpio_entries_typed  # noqa: E402
from mkcpio import build_archive_with_modes  # noqa: E402
_CREATED_APPS: list[Path] = []


def _cleanup_apps() -> None:
    for path in _CREATED_APPS:
        shutil.rmtree(path, ignore_errors=True)


atexit.register(_cleanup_apps)


class ScaffoldError(RuntimeError):
    pass


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ScaffoldError(message)


def digest(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def command(*args: str) -> str:
    return subprocess.check_output(args, cwd=ROOT, text=True).strip()


def host_tuple() -> str:
    try:
        return command("rustc", "--print", "host-tuple")
    except subprocess.CalledProcessError:
        return command("rustc", "-vV").split("host: ", 1)[1].splitlines()[0]


def rust_tool(name: str, host: str) -> Path:
    path = TOOLS / name / "cargo-target" / host / "release" / name
    require(path.is_file(), f"{name} 缺席：{path}（先按 acceptance 构建 {name}）")
    return path


def run_json_new(mkapp: Path, app: Path, app_id: str, gui: bool, berry: Path | None) -> dict:
    if berry is not None:
        argv = [str(berry), "--json", "app", "new", str(app), "--id", app_id]
        if gui:
            argv.append("--gui")
    else:
        argv = [str(mkapp), "--json", "--new", str(app), "--id", app_id]
        if gui:
            argv.append("--gui")
    data = json.loads(subprocess.check_output(argv, cwd=ROOT, text=True))
    require(data.get("tool") == "mkapp" and data.get("op") == "new" and data.get("ok") is True,
            f"脚手架生成信封异常：{data!r}")
    return data["result"]


def check_inline_gui_gate(app: Path) -> None:
    guard = runpy.run_path(str(TOOLS / "gui_guard.py"))
    errors = guard["check_app"](app)
    require(not errors, "9.5 inline/source scan 失败：" + "；".join(errors))
    surface = guard["gui_manifest_surface"](
        tomllib.loads((app / "manifest.toml").read_text(encoding="utf-8")),
        tomllib.loads((app / "Cargo.toml").read_text(encoding="utf-8")),
    )
    require(surface == "sdk", f"9.4 SDK surface 不是 sdk：{surface!r}")


def scaffold_one(tmp_root: Path, app_id: str, *, gui: bool, mkapp: Path,
                 berry: Path | None) -> dict:
    # The generated Cargo path is intentionally the same two-level layout as
    # the official template (`user/userbins/<slug>` → `../../berry-sdk`).
    # Keep the app directory itself temporary and direct under userbins so the
    # template remains byte-identical after generation.
    app = USER / "userbins" / app_id.lower()
    require(not app.exists(), f"临时脚手架目录已存在：{app}")
    app.mkdir(parents=True)
    _CREATED_APPS.append(app)
    new = run_json_new(mkapp, app, app_id, gui, berry)
    expected = {"Cargo.toml", "README.md", "manifest.toml", "src/main.rs"}
    if gui:
        expected.update(("icons/icon.png", "views/main.bui"))
    require(set(new.get("files", [])) == expected, f"{app_id}: 脚手架文件集漂移：{new}")
    manifest = tomllib.loads((app / "manifest.toml").read_text(encoding="utf-8"))
    require(manifest["app"]["id"] == app_id and manifest["app"]["entry"] == f"bin/{app_id.lower()}",
            f"{app_id}: manifest identity/entry drift")
    require(manifest["capabilities"] == {"console": True}, f"{app_id}: capability drift")
    if gui:
        require(manifest.get("ui") == {"label": app_id, "icon": "icons/icon.byi", "views": "views/main.bui"},
                f"{app_id}: GUI [ui] drift")
        check_inline_gui_gate(app)
    before = {rel: digest(app / rel) for rel in expected}
    env = dict(os.environ, CARGO_TARGET_DIR=str(app / "target"), RUSTFLAGS="")
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join([
        "-C", f"linker={TOOLS / 'berry-ld'}", "-C", "linker-flavor=ld.lld",
        "-C", "link-arg=-zmax-page-size=4096",
    ])
    subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=app, env=env, check=True)
    lock_digest = digest(app / "Cargo.lock")
    subprocess.run(["cargo", "build", "--release", "--locked", "--offline", "--target", TARGET],
                   cwd=app, env=env, check=True)
    require(all(digest(app / rel) == value for rel, value in before.items()),
            f"{app_id}: generated source changed during build")
    binary = app / "target" / TARGET / "release" / app_id.lower()
    require(binary.is_file(), f"{app_id}: musl ELF missing: {binary}")

    stage = app / "stage"
    (stage / "bin").mkdir(parents=True)
    shutil.copyfile(app / "manifest.toml", stage / "manifest.toml")
    shutil.copyfile(binary, stage / "bin" / app_id.lower())
    if gui:
        (stage / "views").mkdir()
        shutil.copyfile(app / "views/main.bui", stage / "views/main.bui")
        (stage / "icons").mkdir()
        shutil.copyfile(app / "icons/icon.png", stage / "icons/icon.png")
    package = app / f"{app_id}.bap"
    pack = [str(mkapp)] + (["--sdk-surface"] if gui else []) + [str(package), str(stage)]
    subprocess.run(pack, cwd=ROOT, check=True)
    subprocess.run([str(mkapp), "--check", str(package)], cwd=ROOT, check=True)
    return {
        "id": app_id,
        "dir": str(app),
        "binary": str(binary),
        "binary_sha256": digest(binary),
        "package": str(package),
        "package_sha256": digest(package),
        "lock_sha256": lock_digest,
        "gui": gui,
        "marker": (f"SEMTREE window id={app_id} title={app_id} control={app_id} control_count=1"
                    if gui else f"app {app_id} up"),
    }


def replace_app(rootfs: Path, package: Path, out: Path, slot: str = "APPDEMO") -> Path:
    recipe = tempfile.NamedTemporaryFile(prefix="scaffold-rootfs-", suffix=".cpio", dir=out.parent,
                                         delete=False)
    recipe.close()
    subprocess.run([
        os.environ.get("PYTHON", "python3"), "-B", str(TOOLS / "cpio_filter.py"),
        str(rootfs), recipe.name, "--remove", f"app/{slot}.bap",
        "--add", f"app/{package.stem}.bap={package}",
    ], cwd=ROOT, check=True)
    result = Path(recipe.name)
    shutil.move(result, out)
    # Launcher smoke_variant deliberately targets registry[0].  The platform
    # archive is lexicographically ordered, so SCAFFOLD1 would otherwise land
    # on a later page behind the production apps.  Reorder only this disposable
    # volume's app members; bytes and modes of every member stay unchanged.
    entries = _cpio_entries_typed(out.read_bytes())
    moved = next((item for item in entries if item[0] == f"app/{package.stem}.bap".encode()), None)
    if moved is not None:
        ordered = []
        inserted = False
        for item in entries:
            if item[0].startswith(b"app/") and not inserted:
                ordered.append(moved)
                inserted = True
            if item[0] != moved[0]:
                ordered.append(item)
        out.write_bytes(build_archive_with_modes([(name, data, mode) for name, mode, data in ordered]))
    return out


def make_efi_image(cpio: Path, image: Path, mkimage: Path, kernel: Path) -> None:
    efi = ROOT / "bootloader/berryboot/out/BERRYBOOT.EFI"
    hello = ROOT / "bootloader/berryboot/hello.txt"
    require(efi.is_file() and hello.is_file(), "BerryBoot EFI/hello artifact 缺席")
    subprocess.run([
        str(mkimage), str(image), "--gpt", "--efi", str(efi), "--hello", str(hello),
        "--kernel", str(kernel), "--initrd", str(cpio), "--size-mib", "96",
    ], cwd=ROOT, check=True)


def semantic_target(text: str, label: str) -> tuple[int, int, int, int] | None:
    for _index, encoded in SEMTREE_RE.findall(text):
        node, _parent, x, y, width, height, _role, _actions, _state, _len, raw = struct.unpack(
            P0_FMT, bytes.fromhex(encoded))
        got = raw.split(b"\0", 1)[0].decode("utf-8", "strict")
        if got == label:
            return x, y, width, height
    return None


def boot_gui(gui_image: Path, app_id: str, output: Path, *, timeout: float, qemu: str,
             code: Path, mkapp_mod: dict) -> dict:
    gui8 = mkapp_mod
    disk = output / "gui-data.img"
    gui8["create_data_disk"](disk, with_smoke=True)
    args = argparse.Namespace(
        qemu=qemu, code=str(code), image=gui_image, input_path="qmp",
        tmp_dir=Path(tempfile.gettempdir()), skip_freshness_check=True,
    )
    boot = gui8["Boot"]("scaffold-gui", args, output, disk, "gui")
    boot.start()
    try:
        boot.wait_markers([gui8["MARK_CLICK_READY"]], timeout)
        boot.log.wait_until(boot.proc, lambda text: semantic_target(text, app_id) is not None,
                            f"SEMTREE label={app_id}", timeout, "scaffold-gui")
        boot.qmp_connect()
        target = semantic_target(boot.log.text, app_id)
        require(target is not None, f"GUI SEMTREE 未找到 {app_id}")
        x, y, width, height = target
        boot.qmp.click(x + width / 2, y + height / 2, 800, 600)
        def app_rect(text: str):
            matches = [m for m in APP_SEMTREE_RE.finditer(text) if m.group("id") == app_id]
            if not matches:
                return None
            m = matches[-1]
            return tuple(int(m.group(k)) for k in ("x", "y", "w", "h"))
        boot.log.wait_until(boot.proc, lambda text: app_rect(text) is not None,
                            f"app SEMTREE control={app_id}", timeout, "scaffold-gui")
        app_target = app_rect(boot.log.text)
        require(app_target is not None, f"app SEMTREE 未找到 {app_id} control")
        ax, ay, aw, ah = app_target
        boot.qmp.click(ax + aw / 2, ay + ah / 2, 800, 600)
        boot.log.wait_until(boot.proc,
                            lambda text: f"SCAFFOLD stable id={app_id} control={app_id}" in text,
                            "SCAFFOLD stable", timeout, "scaffold-gui")
        boot.log.poll()
        text = boot.log.text
        require(text.count(f"SEMTREE window id={app_id} title={app_id} control={app_id} control_count=1") == 1,
                 "GUI semantic window receipt count drift")
        require(text.count(f"SCAFFOLD stable id={app_id} control={app_id}") == 1,
                "GUI stable receipt count drift")
        return {"status": "PASS", "serial_sha256": digest(boot.log_path),
                "launcher_target": [x, y, width, height],
                "control_target": list(app_target)}
    finally:
        boot.stop()


def boot_headless(headless_image: Path, binary: Path, output: Path, *, timeout: float,
                  qemu: str, code: Path, mkimage_mod: dict) -> dict:
    profile = output / "scaffold-profile.bsh"
    profile.write_text("run scaffold2\n", encoding="utf-8")
    fixture = output / "dev-loop-debug"
    fixture.write_bytes(b"1\n")
    rootfs = output / "headless-rootfs.cpio"
    subprocess.run([
        os.environ.get("PYTHON", "python3"), "-B", str(TOOLS / "cpio_filter.py"),
        "rootfs.cpio", str(rootfs), "--remove", "etc/profile.bsh",
        "--add", f"bin/scaffold2={binary}",
        "--add", f"etc/dev-loop-debug={fixture}",
        "--add", f"etc/dev-loop-profile={profile}",
    ], cwd=ROOT, check=True)
    # Rebuild the EFI/pflash volume with the exact headless rootfs.
    mkimage = mkimage_mod
    kernel = Path(command("bash", "tools/paths.sh", "kernel"))
    make_efi_image(rootfs, headless_image, mkimage, kernel)
    vars_fd = output / "headless-vars.fd"
    subprocess.run([os.environ.get("PYTHON", "python3"), "-B", str(TOOLS / "mkvars.py"), str(vars_fd)],
                   cwd=ROOT, check=True)
    log = output / "headless.log"
    cmd = [qemu, "-machine", "virt", "-cpu", "cortex-a72", "-m", "128M", "-accel", "tcg",
           "-nographic", "-monitor", "none", "-serial", f"file:{log}", "-net", "none", "-no-reboot",
           "-pflash", str(code), "-pflash", str(vars_fd), "-drive",
           f"if=none,file={headless_image},format=raw,id=bb,snapshot=on", "-device", "qemu-xhci",
           "-device", "usb-storage,drive=bb", "-global", "virtio-mmio.force-legacy=false"]
    noktest = output / "noktest"
    noktest.write_bytes(b"1")
    cmd += ["-fw_cfg", f"name=opt/berry/noktest,file={noktest}"]
    with log.open("wb") as stream:
        process = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.DEVNULL,
                                   stdout=stream, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                data = log.read_bytes().replace(b"\r", b"") if log.exists() else b""
                if f"app SCAFFOLD2 up".encode() in data:
                    return {"status": "PASS", "serial_sha256": digest(log), "command": cmd}
                require(b"KERNEL PANIC" not in data and b"EXC panic" not in data,
                        "headless scaffold boot panic")
                require(process.poll() is None, "headless scaffold QEMU exited early")
                time.sleep(0.25)
            raise ScaffoldError("headless bsh run scaffold2 receipt timeout")
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill(); process.wait()


def self_test() -> int:
    positive = "launcher: SEMTREE 3 030000000000000064005000640032000102010953434146464f4c44310000000000000000000000000000000000000000000000\n"
    target = semantic_target(positive, "SCAFFOLD1")
    require(target == (100, 80, 100, 50), f"SEMTREE selftest decode drift: {target}")
    require(semantic_target(positive, "MISSING") is None, "SEMTREE selftest missing-label false positive")
    bad = positive.replace("53434146464f4c4431", "42524f4b454e000000")
    require(semantic_target(bad, "SCAFFOLD1") is None, "SEMTREE selftest stale label accepted")
    print("smoke-app-scaffold self-test: SEMTREE semantic selection + no-coordinate fallback all green")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=False)
    parser.add_argument("--berry", type=Path)
    parser.add_argument("--qemu", default="qemu-system-aarch64")
    parser.add_argument("--code", type=Path,
                        default=Path(os.environ.get("AAVMF_CODE", "/opt/homebrew/share/qemu/edk2-aarch64-code.fd")))
    parser.add_argument("--timeout", type=float, default=300)
    parser.add_argument("--host-only", action="store_true")
    parser.add_argument("--self-test", "--selftest", dest="self_test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if args.output is None:
        parser.error("--output is required unless --self-test is used")
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    host = host_tuple()
    mkapp = rust_tool("mkapp", host)
    berry = args.berry.resolve(strict=True) if args.berry else None
    mkapp_mod = runpy.run_path(str(TOOLS / "gui8-smoke.py"))
    with tempfile.TemporaryDirectory(prefix="berry-app-scaffold-", dir=USER / "userbins") as td:
        root = Path(td)
        gui = scaffold_one(root, "SCAFFOLD1", gui=True, mkapp=mkapp, berry=berry)
        headless = scaffold_one(root, "SCAFFOLD2", gui=False, mkapp=mkapp, berry=berry)
        receipt = {"schema": "berry.app-scaffold.v1", "tool": "berry app" if berry else "mkapp",
                   "gui": gui, "headless": headless, "boot": {"gui": "NOT_RUN", "headless": "NOT_RUN"}}
        if not args.host_only:
            require(shutil.which(args.qemu) is not None, f"QEMU 缺席：{args.qemu}")
            require(args.code.is_file(), f"AAVMF code 缺席：{args.code}")
            require((ROOT / "rootfs.cpio").is_file(), "rootfs.cpio 缺席")
            mkcpio = rust_tool("mkcpio", host)
            mkimage = rust_tool("mkimage", host)
            kernel = Path(command("bash", "tools/paths.sh", "kernel"))
            gui_rootfs = out / "gui-rootfs.cpio"
            replace_app(ROOT / "rootfs.cpio", Path(gui["package"]), gui_rootfs)
            gui_image = out / "gui.img"
            make_efi_image(gui_rootfs, gui_image, mkimage, kernel)
            receipt["boot"]["gui"] = boot_gui(gui_image, "SCAFFOLD1", out, timeout=args.timeout,
                                               qemu=args.qemu, code=args.code, mkapp_mod=mkapp_mod)
            headless_image = out / "headless.img"
            receipt["boot"]["headless"] = boot_headless(headless_image, Path(headless["binary"]), out,
                                                         timeout=args.timeout, qemu=args.qemu, code=args.code,
                                                         mkimage_mod=mkimage)
            receipt["tools"] = {"mkcpio": str(mkcpio), "mkimage": str(mkimage)}
        else:
            receipt["boot"] = {"gui": "NOT_RUN", "headless": "NOT_RUN"}
    (out / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    print("PASS app-scaffold", json.dumps({"schema": receipt["schema"], "boot": receipt["boot"]}, sort_keys=True))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except ScaffoldError as error:
        print(f"smoke-app-scaffold: FAIL: {error}", file=os.sys.stderr)
        raise SystemExit(1)
