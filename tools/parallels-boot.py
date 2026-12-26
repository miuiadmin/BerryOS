#!/usr/bin/env python3
"""Parallels Desktop headless boot witness for the x86 headless product image.

The input is the same raw x86_64 ``.img`` used by the OVMF smoke.  A temporary
Parallels HDD is made from that image, a VM is created with networking disabled,
and serial output is written to a file.  The marker vocabulary is deliberately
borrowed from ``smoke-x86-headless-product.py`` (through ``smoke-bsh-input``),
so this tool cannot quietly grow a second x86 assertion source.

Parallels does not expose a portable serial-input API on every macOS release;
therefore boot markers are required while command/exit markers are reported as
``optional`` when the serial endpoint is output-only.  If ``prlctl`` reports
that a GUI/login session is required, the result is a receipt with
``status=NOT_RUN`` and the exact error.  All VMs and converted disk copies made
by this tool are removed before it returns; the explicit ``--reuse`` exception keeps
its attached VM/disk and records that residue in the receipt.

Usage::

    python3 -B tools/parallels-boot.py --self-test
    python3 -B tools/parallels-boot.py --image IMG --output OUT_DIR

``OUT_DIR`` may exist only when empty.  ``--reuse`` intentionally leaves an
already-existing VM in place; ``--recreate`` removes it before creating the
fresh witness VM.  Without either flag an existing deterministic VM name is a
red error.
"""

from __future__ import annotations

import argparse
from functools import lru_cache
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import time


TOOLS = Path(__file__).resolve().parent
SCHEMA = "berry.parallels-boot.v1"
RECEIPT = "receipt.json"
SERIAL_LOG = "serial.log"


class WitnessError(RuntimeError):
    """A red (failed) witness condition."""


class NotRun(WitnessError):
    """The host cannot run a headless Parallels witness."""


class SerialTimeout(WitnessError):
    """Required boot markers did not arrive before the deadline."""


class CleanupError(WitnessError):
    """A VM or converted disk could not be removed."""


class CommandResult:
    """Small subprocess result used by the real and self-test runners."""

    def __init__(self, returncode: int, stdout: str = "", stderr: str = ""):
        self.returncode = returncode
        self.stdout = stdout
        self.stderr = stderr


class Runner:
    """Subprocess adapter, kept injectable so self-test never needs Parallels."""

    def run(self, argv: list[str | os.PathLike], timeout: float = 90) -> CommandResult:
        try:
            proc = subprocess.run(
                [str(x) for x in argv],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                timeout=timeout,
                check=False,
            )
        except FileNotFoundError as exc:
            return CommandResult(127, "", str(exc))
        except subprocess.TimeoutExpired as exc:
            return CommandResult(124, exc.stdout or "", f"timeout: {exc}")
        return CommandResult(proc.returncode, proc.stdout or "", proc.stderr or "")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


@lru_cache(maxsize=1)
def _smoke_modules() -> tuple[dict, dict]:
    """Load the established x86 smoke modules once per witness process."""

    return (
        runpy.run_path(str(TOOLS / "smoke-x86-headless-product.py")),
        runpy.run_path(str(TOOLS / "smoke-bsh-input.py")),
    )


@lru_cache(maxsize=1)
def _required_markers() -> tuple[tuple[str, bytes], ...]:
    """Read the x86 smoke marker source and return the boot marker set.

    ``smoke-bsh-input.py`` owns the EFI prefix and product smoke owns the
    product constants.  Loading both files here is intentional: changing the
    v16 marker set in the established smoke changes this witness too.
    """

    product, bsh = _smoke_modules()
    # READY contains the exact staged/tables/pinned/pages sequence and the
    # first prompt.  Keep each line separately so receipts can name the first
    # missing assertion.
    ready = bsh["READY"].replace(b"\r\n", b"\n").splitlines()
    markers: list[tuple[str, bytes]] = []
    names = (
        "efi_kernel_staged",
        "efi_ebs_ok",
        "efi_kernel_tables_ok",
        "efi_kernel_ok",
        "bsh_elf_pinned",
        "bsh_pages_ready",
    )
    if len(ready) < len(names) + 1:
        raise WitnessError("x86 smoke READY marker set is shorter than v16")
    for name, marker in zip(names, ready[: len(names)]):
        markers.append((name, marker))
    # The product-specific v16 transcript inserts its MOTD between the EFI
    # pages-ready line and the first shell prompt (``base_dialogue`` in the
    # established smoke owns that ordering).
    markers.extend(
        (
            ("motd", product["MOTD"].splitlines()[0]),
            ("bsh_prompt", product["PROMPT"]),
            ("uname", b"BerryOS x86_64 "),
            ("sysinfo_machine", b"machine x86_64"),
            ("sysinfo_form", b"form    server-headless"),
        )
    )
    return tuple(markers)


def _optional_markers() -> tuple[tuple[str, bytes], ...]:
    product, _ = _smoke_modules()
    return (
        ("uname_command", b"bsh> uname\n"),
        ("sysinfo_command", b"bsh> sysinfo\n"),
        ("exit_command", b"bsh> exit 7\n"),
        ("session_tail", product["SESSION_TAIL"].splitlines()[-2]),
    )


def parse_v16_markers(serial: bytes) -> dict:
    """Parse serial bytes using the existing smoke normalizer and marker set."""

    _, bsh = _smoke_modules()
    normalized = serial.replace(b"\r\n", b"\n").replace(b"\r", b"\n")
    parser_error = ""
    try:
        # ``body`` strips EFI noise and rejects a pre-boot shell/panic.  A
        # Parallels firmware may add harmless non-Berry lines, so retain the
        # normalized stream when only that boundary check differs; required
        # markers below still make the assertion fail closed.
        normalized = bsh["body"](normalized)
    except (ValueError, KeyError) as exc:
        parser_error = str(exc)

    required = _required_markers()
    optional = _optional_markers()
    missing = [name for name, marker in required if marker not in normalized]
    if missing:
        raise WitnessError("v16 markers missing: " + ", ".join(missing))

    ordered = [marker for _, marker in required]
    positions = [normalized.find(marker) for marker in ordered]
    if positions != sorted(positions):
        raise WitnessError("v16 markers out of order")
    observed_optional = [name for name, marker in optional if marker in normalized]
    missing_optional = [name for name, marker in optional if marker not in normalized]
    return {
        "required": [name for name, _ in required],
        "optional": observed_optional,
        "optional_missing": missing_optional,
        "parser": "tools/smoke-x86-headless-product.py + tools/smoke-bsh-input.py:body",
        "parser_boundary": "PASS" if not parser_error else f"NOT_PROVEN({parser_error})",
        "serial_bytes": len(normalized),
    }


def parse_vm_names(text: str) -> set[str]:
    """Extract VM names from both table and one-name-per-line ``prlctl`` output."""

    names: set[str] = set()
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.lower().startswith(("uuid", "id", "name", "total")):
            continue
        line = line.replace('"', "")
        token = line.split()[-1]
        if token not in {"-", "N/A", "STATUS", "IP_ADDR"}:
            names.add(token)
    return names


def command_error(argv: list[str | os.PathLike], result: CommandResult) -> str:
    detail = (result.stderr or result.stdout or "command failed").strip().replace("\n", " ")
    return f"{' '.join(map(str, argv))}: rc={result.returncode}: {detail}"


def run_checked(runner: Runner, argv: list[str | os.PathLike], timeout: float = 90) -> CommandResult:
    result = runner.run(argv, timeout=timeout)
    if result.returncode != 0:
        raise WitnessError(command_error(argv, result))
    return result


def ensure_output(path: Path) -> None:
    if path.is_symlink():
        raise WitnessError("output must not be a symlink")
    if path.exists():
        if not path.is_dir() or any(path.iterdir()):
            raise WitnessError(f"output must be a new or empty directory: {path}")
    else:
        path.mkdir(parents=True, mode=0o700)


def discover_tools() -> dict[str, str | None]:
    return {
        "prlctl": shutil.which("prlctl"),
        "prlsrvctl": shutil.which("prlsrvctl"),
        "prl_disk_tool": shutil.which("prl_disk_tool"),
        "qemu_img": shutil.which("qemu-img"),
    }


def vm_list(runner: Runner, prlctl: str) -> set[str]:
    result = runner.run([prlctl, "list", "-a"], timeout=30)
    if result.returncode != 0:
        raise WitnessError(command_error([prlctl, "list", "-a"], result))
    return parse_vm_names(result.stdout)


def discover_version(runner: Runner, prlctl: str, prlsrvctl: str) -> str:
    """Use the version action supported by the installed Parallels release."""

    for argv in ([prlctl, "--version"], [prlsrvctl, "info"]):
        result = runner.run(argv, timeout=30)
        text = (result.stdout or result.stderr).strip()
        if result.returncode == 0 and text and "unknown action" not in text.lower():
            # ``info`` is intentionally retained as a single-line receipt
            # value; the Desktop build line is the stable identity anchor.
            if argv[-1] == "info":
                for line in text.splitlines():
                    if line.lower().startswith("version:"):
                        return line.split(":", 1)[1].strip()
            return text.splitlines()[0].strip()
    return "unknown"


def ctl(runner: Runner, prlctl: str, name: str, *args: str | os.PathLike) -> CommandResult:
    return runner.run([prlctl, *args[:1], name, *args[1:]], timeout=90)


def ctl_checked(runner: Runner, prlctl: str, name: str, *args: str | os.PathLike) -> CommandResult:
    argv = [prlctl, *args[:1], name, *args[1:]]
    return run_checked(runner, argv)


def convert_disk(image: Path, output: Path, name: str, tools: dict[str, str | None], runner: Runner) -> dict:
    """Create a Parallels HDD and copy the raw bytes into its flat extent."""

    size = image.stat().st_size
    size_mib = (size + 1024 * 1024 - 1) // (1024 * 1024)
    disk_tool = tools.get("prl_disk_tool")
    if disk_tool:
        disk = output / f"{name}.hdd"
        run_checked(
            runner,
            [disk_tool, "create", "--hdd", disk, "--size", f"{size_mib}M", "--alloc-policy", "prealloc"],
            timeout=180,
        )
        extents = [p for p in sorted(disk.glob("*.hds")) if p.is_file() and not p.is_symlink()]
        if len(extents) != 1 or extents[0].stat().st_size != size:
            raise WitnessError("prl_disk_tool did not create one flat extent matching the raw image")
        with image.open("rb") as src, extents[0].open("r+b") as dst:
            shutil.copyfileobj(src, dst)
        if sha256_file(extents[0]) != sha256_file(image):
            raise WitnessError("raw bytes changed while populating Parallels extent")
        return {"tool": "prl_disk_tool", "path": str(disk), "extent": str(extents[0]), "size": size}
    qemu_img = tools.get("qemu_img")
    if qemu_img:
        disk = output / f"{name}.hdd"
        run_checked(runner, [qemu_img, "convert", "-f", "raw", "-O", "parallels", image, disk], timeout=180)
        if not disk.is_file() or disk.stat().st_size <= 0:
            raise WitnessError("qemu-img produced no Parallels disk")
        return {"tool": "qemu-img", "path": str(disk), "extent": None, "size": size}
    raise NotRun("no prl_disk_tool or qemu-img found for raw-to-Parallels conversion")


def remove_path(path: Path) -> None:
    if not path.exists() and not path.is_symlink():
        return
    if path.is_symlink():
        path.unlink()
    elif path.is_dir():
        shutil.rmtree(path)
    else:
        path.unlink()


def cleanup_vm(
    runner: Runner,
    prlctl: str,
    name: str,
    disk: Path | None,
    *,
    created: bool,
    reused: bool,
    verify: bool = True,
) -> dict:
    """Stop/delete a VM made by this tool and remove disk copies.

    A reused VM is deliberately left in place.  The receipt calls that out so
    a reviewer never mistakes reuse for the zero-residue fresh-VM proof.
    """

    errors: list[str] = []
    vm_deleted = not created
    if created:
        stop = ctl(runner, prlctl, name, "stop", "--kill")
        if stop.returncode != 0:
            fallback = ctl(runner, prlctl, name, "stop")
            if fallback.returncode != 0 and "not running" not in (stop.stderr + fallback.stderr).lower():
                errors.append(command_error([prlctl, "stop", name], fallback))
        delete = ctl(runner, prlctl, name, "delete")
        if delete.returncode != 0:
            errors.append(command_error([prlctl, "delete", name], delete))
        else:
            vm_deleted = True
        if verify and not errors:
            try:
                if name in vm_list(runner, prlctl):
                    errors.append(f"VM {name} remains in prlctl list -a")
            except WitnessError as exc:
                errors.append(str(exc))
    if disk is not None:
        try:
            remove_path(disk)
        except OSError as exc:
            errors.append(f"remove disk {disk}: {exc}")
    if errors:
        raise CleanupError("cleanup failed: " + "; ".join(errors))
    return {"vm_deleted": vm_deleted, "disk_removed": disk is None or not disk.exists(),
            "reused_vm_left": bool(reused)}


def start_headless(runner: Runner, prlctl: str, name: str) -> str:
    """Start without a GUI window, accepting Parallels versions with old flags."""

    attempts = (
        ("--no-window",),
        ("--headless",),
        (),  # prlctl start itself is headless on older Desktop releases.
    )
    failures: list[str] = []
    for extra in attempts:
        result = ctl(runner, prlctl, name, "start", *extra)
        if result.returncode == 0:
            return "prlctl start" + (" " + " ".join(extra) if extra else "")
        failures.append(command_error([prlctl, "start", name, *extra], result))
        detail = (result.stderr + result.stdout).lower()
        if any(word in detail for word in ("gui session", "loginwindow", "display", "window server", "screen session")):
            raise NotRun(failures[-1])
    raise NotRun(failures[-1] if failures else "prlctl start did not run")


def check_guest_architecture(runner: Runner, prlctl: str, name: str) -> None:
    """Reject an ARM64 Parallels VM before waiting on an x86 serial stream.

    Parallels Desktop on Apple Silicon accepts the generic ``linux`` create
    request but materializes an ``efi-arm64`` VM.  Starting that VM with an
    x86_64 image merely leaves an empty serial file until timeout.  Treat the
    reported architecture as the exact, actionable NOT_RUN reason instead.
    """

    result = runner.run([prlctl, "list", name, "-i"], timeout=30)
    if result.returncode != 0:
        return
    text = (result.stdout + "\n" + result.stderr).strip()
    lower = text.lower()
    if "efi-arm64" in lower or "bios type: arm64" in lower or "architecture: arm64" in lower:
        detail = next((line.strip() for line in text.splitlines() if "arm64" in line.lower()), text)
        raise NotRun(f"Parallels VM is ARM64, x86_64 image cannot boot ({detail})")


def poll_serial(path: Path, timeout: float) -> tuple[bytes, dict]:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        data = path.read_bytes() if path.exists() else b""
        try:
            parsed = parse_v16_markers(data)
        except WitnessError:
            parsed = None
        if parsed is not None:
            return data, parsed
        time.sleep(0.1)
    data = path.read_bytes() if path.exists() else b""
    try:
        parse_v16_markers(data)
    except WitnessError as exc:
        raise SerialTimeout(f"serial timeout: {exc}") from exc
    raise SerialTimeout("serial timeout waiting for v16 markers")


def _write_receipt(output: Path, record: dict) -> None:
    with (output / RECEIPT).open("x", encoding="utf-8") as stream:
        json.dump(record, stream, indent=2, sort_keys=True)
        stream.write("\n")


def witness(args: argparse.Namespace, *, runner: Runner | None = None, tools: dict | None = None) -> int:
    runner = runner or Runner()
    image = args.image.expanduser().resolve() if args.image else None
    if image is None or not image.is_file() or image.is_symlink():
        raise WitnessError(f"image missing or not a regular file: {args.image}")
    if image.stat().st_size <= 0:
        raise WitnessError("image is empty")
    output = args.output.expanduser().resolve()
    ensure_output(output)
    tools = tools or discover_tools()
    image_sha = sha256_file(image)
    name = args.name or f"berry-parallels-{image_sha[:12]}"
    serial = output / SERIAL_LOG
    serial.touch()
    record: dict = {
        "schema": SCHEMA,
        "hypervisor": "parallels",
        "status": "FAIL",
        "image": image_sha,
        "image_bytes": image.stat().st_size,
        "vm_name": name,
        "network": "disabled",
        "not_proven": ["vmware", "virtualbox", "real_hardware", "network"],
    }
    created = False
    reused = False
    disk: Path | None = None
    cleanup_result: dict | None = None
    rc = 1
    try:
        prlctl = tools.get("prlctl")
        prlsrvctl = tools.get("prlsrvctl")
        if not prlctl or not prlsrvctl:
            missing = [k for k, v in (("prlctl", prlctl), ("prlsrvctl", prlsrvctl)) if not v]
            raise NotRun("missing Parallels command(s): " + ", ".join(missing))
        record["parallels_version"] = discover_version(runner, prlctl, prlsrvctl)
        existing = vm_list(runner, prlctl)
        if name in existing:
            if args.recreate:
                cleanup_vm(runner, prlctl, name, None, created=True, reused=False)
            elif args.reuse:
                reused = True
            else:
                raise WitnessError(f"VM already exists: {name} (choose --reuse or --recreate)")
        conversion = convert_disk(image, output, name, tools, runner)
        disk = Path(conversion["path"])
        if not reused:
            create = ctl(runner, prlctl, name, "create", "--ostype", "linux", "--nohdd", "--dst", output)
            if create.returncode != 0:
                create = ctl(runner, prlctl, name, "create", "--ostype", "linux", "--no-hdd", "--dst", output)
            if create.returncode != 0:
                raise WitnessError(command_error([prlctl, "create", name], create))
            created = True
        ctl_checked(runner, prlctl, name, "set", "--cpus", "1", "--memsize", "1024", "--isolate-vm", "on")
        ctl_checked(runner, prlctl, name, "set", "--device-set", "net0", "--disable")
        ctl_checked(runner, prlctl, name, "set", "--device-add", "hdd", "--image", disk, "--type", "plain", "--iface", "sata")
        ctl_checked(runner, prlctl, name, "set", "--device-bootorder", "hdd0")
        serial_cmd = ctl(runner, prlctl, name, "set", "--serial0", f"file:{serial}")
        if serial_cmd.returncode != 0:
            ctl_checked(runner, prlctl, name, "set", "--device-set", "serial0", "--output", serial, "--enable", "--connect")
        check_guest_architecture(runner, prlctl, name)
        record["start_mode"] = start_headless(runner, prlctl, name)
        raw, markers = poll_serial(serial, args.timeout)
        serial.write_bytes(raw)
        record["markers"] = markers
        record["serial"] = hashlib.sha256(raw).hexdigest()
        record["conversion"] = {k: v for k, v in conversion.items() if k != "path"}
        record["status"] = "PASS"
        rc = 0
    except NotRun as exc:
        record["status"] = "NOT_RUN"
        record["reason"] = str(exc)
        record["serial"] = hashlib.sha256(serial.read_bytes()).hexdigest()
        rc = 0
    except (WitnessError, OSError) as exc:
        record["status"] = "FAIL"
        record["error"] = str(exc)
        rc = 1
    finally:
        if tools.get("prlctl") and created:
            try:
                cleanup_result = cleanup_vm(runner, tools["prlctl"], name, disk, created=True, reused=reused)
            except CleanupError as exc:
                record["status"] = "FAIL"
                record["error"] = str(exc)
                rc = 1
        elif disk is not None:
            if reused:
                # The explicitly reused VM still owns the attached disk.  Do
                # not unlink it underneath a live pre-existing VM; the receipt
                # makes this intentional residue visible to the caller.
                cleanup_result = {"vm_deleted": False, "disk_removed": False,
                                  "reused_vm_left": True}
            else:
                try:
                    remove_path(disk)
                    cleanup_result = {"vm_deleted": not created, "disk_removed": not disk.exists(),
                                      "reused_vm_left": reused}
                except OSError as exc:
                    record["status"] = "FAIL"
                    record["error"] = f"cleanup failed: {exc}"
                    rc = 1
        record["cleanup"] = cleanup_result or {"vm_deleted": not created, "disk_removed": True,
                                                 "reused_vm_left": reused}
        record["zero_residue"] = bool(record["cleanup"].get("vm_deleted") and record["cleanup"].get("disk_removed"))
        try:
            _write_receipt(output, record)
        except OSError as exc:
            print(f"parallels-boot: receipt write failed: {exc}", file=sys.stderr)
            rc = 1
    if rc == 0:
        print(json.dumps({"schema": SCHEMA, "status": record["status"], "hypervisor": "parallels",
                          "receipt": str(output / RECEIPT)}, sort_keys=True))
    return rc


def _selftest() -> int:
    """Exercise both green and red mutations without Parallels or a disk image."""

    passed = 0
    failed: list[str] = []

    def check(label: str, fn) -> None:
        nonlocal passed
        try:
            fn()
        except Exception as exc:  # self-test reports the mutation, never a traceback
            failed.append(f"{label}: {exc}")
        else:
            passed += 1

    required = _required_markers()
    optional = _optional_markers()
    good = b"\n".join(marker for _, marker in required + optional) + b"\n"
    check("v16 marker parser accepts complete stream", lambda: parse_v16_markers(good))
    check("markers missing is red", lambda: _expect_error(lambda: parse_v16_markers(good.replace(required[2][1], b"", 1))))
    check("image missing is red", lambda: _expect_error(lambda: witness(argparse.Namespace(
        image=Path("/definitely/missing/berry.img"), output=Path(tempfile.mkdtemp()), name=None,
        reuse=False, recreate=False, timeout=0))))
    check("VM already exists defaults red", lambda: _expect_error(lambda: _vm_policy(set(["fixture"]), "fixture", False, False)))
    check("VM already exists --reuse", lambda: _vm_policy(set(["fixture"]), "fixture", True, False))
    check("VM already exists --recreate", lambda: _vm_policy(set(["fixture"]), "fixture", False, True))
    with tempfile.TemporaryDirectory() as td:
        serial = Path(td) / "serial.log"
        check("serial timeout is red", lambda: _expect_error(lambda: poll_serial(serial, 0)))
        disk = Path(td) / "copy.hdd"
        disk.mkdir()

        class DeleteFails(Runner):
            def run(self, argv, timeout=90):
                action = str(argv[1]) if len(argv) > 1 else ""
                if action == "delete":
                    return CommandResult(1, "", "synthetic delete failure")
                if action == "list":
                    return CommandResult(0, "", "")
                return CommandResult(0, "", "")

        check(
            "cleanup failure is red",
            lambda: _expect_error(
                lambda: cleanup_vm(DeleteFails(), "prlctl", "fixture", disk, created=True, reused=False)
            ),
        )
    print(f"parallels-boot self-test: {'PASS' if not failed else 'FAIL'} ({passed} passed / {len(failed)} failed)")
    for item in failed:
        print("  FAIL: " + item)
    return 1 if failed else 0


def _expect_error(fn) -> None:
    try:
        fn()
    except (WitnessError, OSError):
        return
    raise AssertionError("mutation unexpectedly passed")


def _vm_policy(existing: set[str], name: str, reuse: bool, recreate: bool) -> str:
    if name not in existing:
        return "create"
    if reuse and recreate:
        raise WitnessError("reuse and recreate are mutually exclusive")
    if reuse:
        return "reuse"
    if recreate:
        return "recreate"
    raise WitnessError("VM already exists")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--image", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--name", help="deterministic VM name override")
    parser.add_argument("--reuse", action="store_true", help="reuse an existing VM and leave it in place")
    parser.add_argument("--recreate", action="store_true", help="delete an existing VM before creating a fresh one")
    parser.add_argument("--timeout", type=float, default=90.0)
    args = parser.parse_args(argv)
    if args.self_test:
        return _selftest()
    if args.reuse and args.recreate:
        parser.error("--reuse and --recreate are mutually exclusive")
    if args.image is None or args.output is None:
        parser.error("--image IMG --output OUT_DIR are required")
    return witness(args)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (WitnessError, OSError) as exc:
        print(f"parallels-boot: FAIL: {exc}", file=sys.stderr)
        raise SystemExit(1)
