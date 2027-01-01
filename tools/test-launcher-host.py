#!/usr/bin/env python3
"""Run the launcher's actual #[test] modules, without linking the guest ELF crt0.

Only the guest libc binding is replaced: there are no boot gifts and any guest
file operation or attempt to enter crt0 fails the test. No binary is installed.
Use `cargo check --target aarch64-unknown-linux-musl --all-targets --locked`
with the original manifest as well; these tests do not exercise guest I/O.
"""
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import tomllib


LAUNCH = Path(__file__).resolve().parents[1] / "user/bins/berry-launcher"
GUEST_IO = """
pub const ENOENT: i32 = 2;
pub const EIO: i32 = 5;
pub extern "C" fn berry_crt0_anchor() { unreachable!() }
pub fn get_errno() -> i32 { unreachable!() }
pub fn park() -> ! { unreachable!() }
pub mod mmap { pub use berry_mmap::VMO_MAX; }
pub mod fs {
    pub const O_RDONLY: i32 = 0;
    pub const O_WRONLY: i32 = 1;
    pub const O_CREAT: i32 = 0o100;
    pub unsafe fn open(_: *const i8, _: i32) -> i32 { unreachable!() }
}
pub mod io {
    pub fn fs_h() -> u32 { 0 }
    pub fn app_cli_h() -> u32 { 0 }
    pub fn input_h() -> u32 { 0 }
    pub fn wm_cli_h() -> u32 { 0 }
    pub fn stdin_h() -> u32 { 0 }
    pub fn self_vmar_h() -> u32 { 0 }
    pub fn system_font_bytes() -> Option<&'static [u8]> { None }
    pub fn close(_: i32) -> i32 { unreachable!() }
    pub fn read(_: i32, _: *mut u8, _: usize) -> isize { unreachable!() }
    pub fn write(_: i32, _: *const u8, _: usize) -> isize { unreachable!() }
}
"""


def run(tmp: Path) -> int:
    original = tomllib.loads((LAUNCH / "Cargo.toml").read_text(encoding="utf-8"))
    shim = tmp / "guest-io"
    (shim / "src").mkdir(parents=True)
    (shim / "src/lib.rs").write_text(GUEST_IO, encoding="utf-8")
    (shim / "Cargo.toml").write_text(
        '[package]\nname="berry-libc"\nversion="0.2.0"\nedition="2021"\n'
        '[features]\nheap-4m=[]\n[dependencies.berry-mmap]\npath='
        + json.dumps(str(LAUNCH.parents[1] / "berry-mmap")) + '\n', encoding="utf-8")
    lines = ['[workspace]', '[package]', 'name="launcher-host"', 'version="0.0.0"',
             'edition="2021"', '[[bin]]', 'name="berry-launcher"',
             'path=' + json.dumps(str(LAUNCH / "src/main.rs"))]
    for name, options in original["dependencies"].items():
        path = shim if name == "berry-libc" else (LAUNCH / options['path']).resolve()
        lines.append(f"[dependencies.{name}]")
        for key, value in dict(options, path=str(path)).items():
            lines.append(f"{key}={json.dumps(value)}")
    manifest = tmp / "Cargo.toml"
    manifest.write_text("\n".join(lines) + "\n", encoding="utf-8")
    env = dict(os.environ, TMPDIR=str(tmp), CARGO_TARGET_DIR=str(tmp / "target"),
               CARGO_INCREMENTAL="0", CARGO_PROFILE_TEST_DEBUG="0", RUST_MIN_STACK="8388608")
    host = next(line[6:] for line in subprocess.check_output(
        ["rustc", "-vV"], text=True, env=env).splitlines() if line.startswith("host: "))
    # On non-Darwin AArch64, berry-sys emits live SVCs, not host error returns.
    if host.startswith("aarch64-") and not host.endswith("apple-darwin"):
        raise SystemExit("host tests require berry-sys's unsupported-syscall fallback")
    return subprocess.call(["cargo", "test", "--offline", "--manifest-path", str(manifest),
                            "--target", host, "--message-format", "short", "-j2", "--",
                            "--test-threads=1"], env=env)


def interrupted(signum, _frame):
    raise SystemExit(128 + signum)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGHUP, interrupted)
    with tempfile.TemporaryDirectory(prefix="berry-launcher-host-") as work:
        raise SystemExit(run(Path(work)))
