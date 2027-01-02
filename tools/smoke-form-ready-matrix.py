#!/usr/bin/env python3
"""Build and collect the machine-generated READY matrix for product forms.

The product contract is the only source of required/optional services.  This
program records what the boot log reports and never turns a missing marker into
a READY claim.  ARM64 legs use the existing AAVMF/pflash command shape from
``gui8-smoke.py``; x86 uses an OVMF/USB-disk shape. Only the R11s hardware
declaration is plan-only; it is never passed to QEMU.

Host contract::

    python3 -B tools/smoke-form-ready-matrix.py --self-test

Evidence run::

    python3 -B tools/smoke-form-ready-matrix.py \
        --forms server-headless watch phone tablet r11s-phone desktop x86-headless x86-desktop \
        --output out/logs/form-ready-matrix --write-doc

The JSON receipt schema is ``berry.form-ready-matrix.v1``.  QEMU/TCG is
simulation evidence; real hardware, R11s and desktop input stay NOT_PROVEN.
"""
from __future__ import annotations

import argparse
from contextlib import nullcontext
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys
import tempfile
import time
from typing import Any, Iterable

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))
import berry_assemble as assembler  # noqa: E402

SCHEMA = "berry.form-ready-matrix.v1"
RECEIPT_NAME = "berry.form-ready-matrix.v1"
DOC_PATH = ROOT / "docs" / "虚拟机镜像与验收矩阵.md"
BEGIN_MARKER = "<!-- BEGIN berry.form-ready-matrix.v1 -->"
END_MARKER = "<!-- END berry.form-ready-matrix.v1 -->"
READY_STATES = frozenset({"READY", "DEGRADED", "UNREADY", "NOT_PROVEN", "NOT_RUN"})
DIAG_FIELDS = (
    "state", "product", "board", "reason", "target", "cap", "policy", "detail",
    "form", "screen", "gpu", "appd", "launcher", "net",
)
TOKEN_RE = re.compile(r"^[A-Za-z0-9_.:-]+$")
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
READY_RE = re.compile(r"^(?:[^\r\n]*?: )?READY_DIAG (?P<body>[^\r\n]+)$", re.M)
SYSINFO_RE = re.compile(
    r"(?m)^os\s+BerryOS\s+(?P<version>[^\s]+)\s*$\n"
    r"machine\s+(?P<machine>[^\s]+)\s*$\n"
    r"board\s+(?P<board>[^\s]+)\s*$\n"
    r"form\s+(?P<form>[^\s]+)\s*$"
)


@dataclass(frozen=True)
class FormProduct:
    key: str
    product_id: str
    form: str
    arch: str
    boot: str


# Five canonical forms plus the separately assembled x86 architecture leg.
FORM_PRODUCTS: dict[str, FormProduct] = {
    "server-headless": FormProduct("server-headless", "qemu-virt-headless", "server-headless", "aarch64", "AAVMF/pflash"),
    "watch": FormProduct("watch", "qemu-virt-watch", "watch", "aarch64", "AAVMF/pflash"),
    "phone": FormProduct("phone", "qemu-virt-phone", "phone", "aarch64", "AAVMF/pflash"),
    "tablet": FormProduct("tablet", "qemu-virt-tablet", "tablet", "aarch64", "AAVMF/pflash"),
    "r11s-phone": FormProduct("r11s-phone", "qcom-sdm660-r11s-phone", "phone", "aarch64", "L1_ASSEMBLABLE"),
    "desktop": FormProduct("desktop", "qemu-virt-rich", "desktop", "aarch64", "AAVMF/pflash"),
    "x86-headless": FormProduct("x86-headless", "x86-headless", "server-headless", "x86_64", "OVMF"),
    "x86-desktop": FormProduct("x86-desktop", "x86-desktop", "desktop", "x86_64", "OVMF"),
}
FORM_ALIASES = {"desktop-rich": "desktop", "headless": "server-headless"}
DEFAULT_FORMS = tuple(FORM_PRODUCTS)


class MatrixError(RuntimeError):
    """A parser, assembly or evidence-contract error."""


def require(condition: bool, message: str) -> None:
    if not condition:
        raise MatrixError(message)


def sha256_path(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _split_forms(values: Iterable[str] | None) -> list[str]:
    raw = values or DEFAULT_FORMS
    result: list[str] = []
    for value in raw:
        for token in value.split(","):
            token = FORM_ALIASES.get(token.strip(), token.strip())
            if not token:
                continue
            if token not in FORM_PRODUCTS:
                raise MatrixError(f"unknown form {token!r}; choose from {', '.join(FORM_PRODUCTS)}")
            if token not in result:
                result.append(token)
    if not result:
        raise MatrixError("--forms must name at least one form")
    return result


def parse_ready_diag(data: bytes | str, *, expected_form: str | None = None) -> dict[str, str] | None:
    """Parse exactly one complete READY_DIAG line; absent is an explicit result."""
    text = data.decode("utf-8", "replace") if isinstance(data, bytes) else data
    matches = list(READY_RE.finditer(text.replace("\r", "")))
    if not matches:
        return None
    if len(matches) != 1:
        raise MatrixError(f"READY_DIAG count={len(matches)}; expected one complete receipt")
    fields: dict[str, str] = {}
    tokens = matches[0].group("body").split(" ")
    if len(tokens) != len(DIAG_FIELDS):
        raise MatrixError(f"READY_DIAG field count={len(tokens)}; expected {len(DIAG_FIELDS)}")
    for token, name in zip(tokens, DIAG_FIELDS):
        key, sep, value = token.partition("=")
        if key != name or not sep or not TOKEN_RE.fullmatch(value):
            raise MatrixError(f"malformed READY_DIAG token {token!r} at {name}")
        fields[name] = value
    if fields["state"] not in {"READY", "DEGRADED", "UNREADY"}:
        raise MatrixError(f"unknown READY_DIAG state {fields['state']!r}")
    if expected_form is not None and fields["form"] != expected_form:
        raise MatrixError(f"READY_DIAG form {fields['form']!r} != expected {expected_form!r}")
    return fields


def parse_sysinfo(data: bytes | str, *, expected_form: str | None = None,
                  expected_board: str | None = None) -> dict[str, str] | None:
    """Parse the four-line sysinfo identity, if present."""
    text = data.decode("utf-8", "replace") if isinstance(data, bytes) else data
    match = SYSINFO_RE.search(text.replace("\r", ""))
    if not match:
        return None
    identity = {key: match.group(key) for key in ("version", "machine", "board", "form")}
    if expected_form is not None and identity["form"] != expected_form:
        raise MatrixError(f"sysinfo form {identity['form']!r} != expected {expected_form!r}")
    if expected_board is not None and identity["board"] != expected_board:
        raise MatrixError(f"sysinfo board {identity['board']!r} != expected {expected_board!r}")
    return identity


def _service_observed(data: bytes, fields: dict[str, str] | None,
                      required: list[str], optional: list[str]) -> tuple[list[str], list[str]]:
    """Derive a conservative observed-service list from explicit log evidence."""
    # Do not count the READY_DIAG target itself as a provider observation: a
    # missing optional/required item is named by that line precisely because
    # its provider was not observed. Keep the rest of the serial evidence.
    text = "\n".join(line for line in data.decode("utf-8", "replace").splitlines()
                      if "READY_DIAG " not in line)
    low = text.lower()
    observed: set[str] = set()
    if b"bsh> " in data:
        observed.add("bsh")
    if fields:
        # The line itself is emitted by svcmgr's product_ready snapshot.
        observed.add("svcmgr")
        if fields.get("screen") == "present" or fields.get("gpu") not in {None, "none"}:
            observed.add("guifbd")
        if fields.get("appd") == "present":
            observed.add("appd")
        if fields.get("launcher") == "present":
            observed.add("berry-launcher")
        if fields.get("net") == "ok":
            observed.update({"drv-net", "vnet"})
        if fields.get("state") in {"READY", "DEGRADED"}:
            # Both verdicts follow required-contract verification. This
            # is machine evidence, not a second hand-maintained service list.
            observed.update(required)
    for service in (*required, *optional):
        needle = service.lower()
        if re.search(rf"(?<![a-z0-9_-]){re.escape(needle)}(?:[ :]|$)", low):
            observed.add(service)
        if re.search(rf"proc[_ -]?set=[^\r\n]*\b{re.escape(needle)}\b", low):
            observed.add(service)
    return ([name for name in required if name in observed],
            [name for name in optional if name in observed])


def _plan_contract(plan: dict[str, Any]) -> tuple[str, str, list[str], list[str]]:
    product = plan.get("product")
    platform = plan.get("platform")
    require(isinstance(product, dict) and isinstance(platform, dict), "resolved plan missing product/platform")
    name, board, form = product.get("name"), product.get("board"), product.get("form")
    services = product.get("services")
    require(all(isinstance(value, str) and value for value in (name, board, form)),
            "resolved plan identity is incomplete")
    require(isinstance(services, dict), "resolved plan missing product.services contract")
    required, optional = services.get("required", []), services.get("optional", [])
    require(isinstance(required, list) and all(isinstance(item, str) for item in required),
            "required service contract is malformed")
    require(isinstance(optional, list) and all(isinstance(item, str) for item in optional),
            "optional service contract is malformed")
    return name, board, list(required), list(optional)


def parse_boot_receipt(data: bytes, spec: FormProduct, plan: dict[str, Any], *,
                       image: Path | None = None, log_sha256: str | None = None,
                       boot: str | None = None) -> dict[str, Any]:
    """Turn one serial capture into one schema-checked matrix row."""
    name, board, required, optional = _plan_contract(plan)
    require(plan["product"]["form"] == spec.form and plan["platform"]["arch"] == spec.arch,
            "plan/leg identity mismatch")
    diag = parse_ready_diag(data, expected_form=spec.form)
    identity = parse_sysinfo(data, expected_form=spec.form, expected_board=board)
    if identity is not None and identity["machine"] != spec.arch:
        raise MatrixError(f"sysinfo machine {identity['machine']!r} != expected {spec.arch!r}")
    if diag:
        require((diag["product"], diag["board"]) == (name, board), "READY_DIAG product/board mismatch")
        if diag["state"] in {"READY", "DEGRADED"}:
            require(identity is not None, "missing sysinfo for a positive verdict")
            if diag["state"] == "DEGRADED":
                caps = plan["product"].get("capabilities", {}).get("optional", [])
                require(diag["reason"] == "OPTIONAL_DEGRADED" and diag["policy"] == "optional"
                        and (diag["cap"] in caps or diag["target"] in optional),
                        "degradation not covered by optional contract")
            else:
                require(diag["reason"] == "OK" and diag["policy"] == "required", "invalid READY verdict")
            if spec.key in ("phone", "tablet"):
                _verify_touch_receipt(data, spec, plan, diag)
    observed_required, observed_optional = _service_observed(data, diag, required, optional)
    notes = ["QEMU/TCG simulation evidence; real hardware=NOT_PROVEN"]
    if spec.key in ("phone", "tablet"):
        notes.append("virtio-tablet ABS only; no external keyboard/mouse. GUI acceptance and physical touch=NOT_PROVEN")
        notes.append("boot-time budget=NOT_PROVEN (TCG instruction clock includes vnet TCP/LSN self-tests)")
    if spec.key == "desktop":
        notes.append("virtio-mouse (relative) + virtio-keyboard; input:touch optional absent. "
                     "GUI acceptance and physical input=NOT_PROVEN")
    if spec.arch == "x86_64":
        if spec.key == "x86-headless":
            notes.append("READY_DIAG=NOT_PROVEN (pure-bsh headless image ships no svcmgr READY_DIAG producer)")
        elif spec.key == "x86-desktop":
            notes.append("x86-desktop ships an svcmgr READY_DIAG producer; the recorded state reflects the actual "
                         "contract (often UNREADY after reclaim), not a GUI READY certification")
        notes.append("desktop/input/GUI services=NOT_PROVEN")
    if diag is None:
        state = "NOT_PROVEN"
        notes.append("NOT_PROVEN(READY_DIAG absent)")
    else:
        state = diag["state"]
    row: dict[str, Any] = {
        "form": spec.form, "matrix_key": spec.key, "product_id": spec.product_id,
        "product": name, "arch": spec.arch, "board": board, "boot": boot or spec.boot,
        "image_sha256": sha256_path(image) if image and image.is_file() else None,
        "ready_state": state, "ready_diag": diag, "sysinfo": identity,
        "required_services": required, "optional_services": optional,
        "required_services_observed": observed_required,
        "optional_services_observed": observed_optional, "not_proven": notes,
    }
    if log_sha256:
        row["serial_sha256"] = log_sha256
    if spec.key in ("phone", "tablet") and state in {"READY", "DEGRADED"}:
        row["shell_receipt"] = next(line for line in data.decode("utf-8", "replace").splitlines()
                                    if "launcher: shell=" in line)
    return row


def _verify_touch_receipt(data: bytes, spec: FormProduct, plan: dict[str, Any], diag: dict[str, str]) -> None:
    """This topology offers calibrated ABS, not an external keyboard or mouse."""
    require(diag["state"] == "DEGRADED" and diag["target"] == "keyboard" and diag["cap"] == "input:keyboard",
            "touch-only topology must report the first unavailable optional input")
    require(diag["screen"] == diag["appd"] == diag["launcher"] == "present"
            and diag["gpu"] == diag["net"] == "ok", "unconfirmed touch provider")
    data = data.replace(b"\r", b"")
    pre, _, post = data.partition(b"READY_DIAG ")
    apps = len(plan["apps"]["preset"])
    marker = f"launcher: shell={spec.form}-shell presented=1 apps={apps} ack=true".encode()
    require(apps > 0 and pre.count(b"launcher: shell=") == 1 and marker in pre
            and all(token in pre for token in (b"FBSERVE ok", b"NET ok ping=", b"TCP ok echo=64",
                    b"LSN ok n=7", b"cal=x[", b"kb=none", b"launcher: table subscribed",
                    b"launcher: input poll armed", b"LAUNCH ok\n")), "missing touch shell handshake evidence")
    if spec.key == "tablet":
        require(b"tablet-shell: width_vp=800 split=true selected=0 placed=true" in pre,
                "missing tablet split-layout evidence")
    reply = post.partition(b"berryctl ready\n")[2]
    require(b"sysinfo\n" in post and reply.startswith(post.split(b"\n", 1)[0] + b"\n")
            and b"bsh> " in reply, "berryctl snapshot does not match READY_DIAG")


def _not_run_note(reason: str) -> str:
    return reason if reason.startswith("NOT_RUN(") else f"NOT_RUN({reason})"


def plan_only_row(spec: FormProduct, plan: dict[str, Any], reason: str) -> dict[str, Any]:
    name, board, required, optional = _plan_contract(plan)
    return {
        "form": spec.form, "matrix_key": spec.key, "product_id": spec.product_id,
        "product": name, "arch": spec.arch, "board": board, "boot": spec.boot,
        "image_sha256": None, "ready_state": "NOT_RUN", "ready_diag": None,
        "sysinfo": None, "required_services": required, "optional_services": optional,
        "required_services_observed": [], "optional_services_observed": [],
        "not_proven": [_not_run_note(reason), "real hardware=NOT_PROVEN"],
    }


def validate_row(row: dict[str, Any]) -> None:
    keys = {
        "form", "matrix_key", "product_id", "product", "arch", "board", "boot",
        "image_sha256", "ready_state", "ready_diag", "sysinfo", "required_services",
        "optional_services", "required_services_observed", "optional_services_observed",
        "not_proven",
    }
    require(set(row) >= keys, f"matrix row missing keys: {sorted(keys - set(row))}")
    require(row["ready_state"] in READY_STATES, f"invalid ready state {row['ready_state']!r}")
    if row["image_sha256"] is not None:
        require(isinstance(row["image_sha256"], str) and SHA256_RE.fullmatch(row["image_sha256"]),
                "matrix image_sha256 must be lowercase SHA-256 or null")
    for key in ("required_services", "optional_services", "required_services_observed",
                "optional_services_observed", "not_proven"):
        require(isinstance(row[key], list) and all(isinstance(value, str) for value in row[key]),
                f"matrix {key} must be a string list")
    require(set(row["required_services_observed"]) <= set(row["required_services"]),
            "observed required service is outside contract")
    require(set(row["optional_services_observed"]) <= set(row["optional_services"]),
            "observed optional service is outside contract")
    if row["ready_diag"] is not None:
        require(isinstance(row["ready_diag"], dict), "ready_diag must be object or null")
        require(set(row["ready_diag"]) == set(DIAG_FIELDS)
                and len(row["ready_diag"]) == len(DIAG_FIELDS),
                "ready_diag field set drift")


def validate_receipt(receipt: dict[str, Any]) -> None:
    require(receipt.get("schema") == SCHEMA, "matrix receipt schema drift")
    require(receipt.get("evidence") == "QEMU/TCG boot receipts", "matrix evidence label drift")
    rows = receipt.get("forms")
    require(isinstance(rows, list) and rows, "matrix receipt forms must be non-empty list")
    keys: set[str] = set()
    for row in rows:
        require(isinstance(row, dict), "matrix row must be object")
        validate_row(row)
        require(row["matrix_key"] not in keys, "duplicate matrix form key")
        keys.add(row["matrix_key"])
    require(receipt.get("hardware") == "NOT_PROVEN", "hardware boundary must be NOT_PROVEN")


def _find_image(product_id: str) -> Path | None:
    product_dir = ROOT / "out" / "products" / product_id
    wanted = product_dir / f"berryos-{product_id}.img"
    if wanted.is_file():
        return wanted
    images = sorted(product_dir.glob("*.img")) if product_dir.is_dir() else []
    return images[0] if len(images) == 1 else None


def _build_product(spec: FormProduct, output: Path, timeout: float) -> Path | None:
    """Use the existing just image-product recipe and retain its log."""
    log = output / "build.log"
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(ROOT / "cargo-target")
    result = subprocess.run(["just", "image-product", spec.product_id], cwd=ROOT, env=env,
                            capture_output=True, text=True, timeout=timeout)
    log.write_text(result.stdout + result.stderr, encoding="utf-8", errors="replace")
    image = _find_image(spec.product_id)
    if result.returncode:
        detail = (result.stderr.strip() or result.stdout.strip() or f"exit {result.returncode}")[-600:]
        raise MatrixError(f"image-product {spec.product_id} failed: {detail}")
    return image


def _wait_for(log: Path, process: subprocess.Popen[Any], marker: bytes, deadline: float,
              start: int = 0) -> bytes:
    while time.monotonic() < deadline:
        data = log.read_bytes() if log.exists() else b""
        if any(bad in data for bad in (b"KERNEL PANIC", b"EXC panic", b"=== EXCEPTION")):
            raise MatrixError(f"boot panic before {marker!r}")
        if marker in data[start:]:
            return data
        if process.poll() is not None:
            return data
        time.sleep(0.1)
    raise MatrixError(f"boot timeout waiting for {marker!r}")


def _boot_arm(spec: FormProduct, image: Path, output: Path, args: argparse.Namespace) -> tuple[bytes, str]:
    with tempfile.TemporaryDirectory(prefix=f"form-ready-{spec.key}-", dir="/tmp") as temp:
        return _arm_session(spec, image, output, args, Path(temp))


def _arm_session(spec: FormProduct, image: Path, output: Path, args: argparse.Namespace,
                 run_dir: Path) -> tuple[bytes, str]:
    code, vars_source = Path(args.aavmf_code), Path(args.aavmf_vars)
    require(shutil.which(args.qemu_arm) is not None, f"QEMU not found: {args.qemu_arm}")
    require(code.is_file() and vars_source.is_file(), "AAVMF code/vars missing")
    gui = runpy.run_path(str(TOOLS / "gui8-smoke.py"))
    vars_path, disk, serial, qmp = run_dir / "vars.fd", run_dir / "data.img", output / "serial.log", run_dir / "qmp.sock"
    shutil.copyfile(vars_source, vars_path)
    gui["create_data_disk"](disk, with_smoke=False)
    holder = argparse.Namespace(qemu=args.qemu_arm, code=str(code), image=str(image), input_path="qmp")
    if spec.key == "phone":
        holder.display_mode = "480x1000@60"
    if spec.form == "desktop":
        holder.keyboard = True
    command = gui["qemu_command"](holder, disk, vars_path, qmp, serial)
    command[command.index("-serial") + 1] = "stdio"
    if "-accel" not in command:
        command += ["-accel", "tcg"]
    network = nullcontext()
    if spec.form == "server-headless":
        # The reference server has neither a framebuffer nor local input.
        # vnet's real cold-start check needs both an echo peer and hostfwd.
        for value in ("virtio-tablet-device,id=tab0", "ramfb", "name=opt/berry/display,string=800x600@60"):
            at = command.index(value)
            del command[at - 1:at + 1]
        command[command.index("-m") + 1] = "128M"
    if spec.key in ("server-headless", "phone", "tablet"):
        command += ["-netdev", "user,id=net0,hostfwd=tcp:127.0.0.1:18081-:18081",
                    "-device", "virtio-net-device,netdev=net0"]
        network = runpy.run_path(str(TOOLS / "smoke-product-ready.py"))["network_fixture"]()
    else:
        command += ["-net", "none"]
    if spec.form == "watch":
        command[command.index("-m") + 1] = "192M"
    if spec.form == "desktop":
        # The desktop contract requires input:pointer (a RELATIVE pointer) and
        # input:keyboard. virtio-tablet is ABS: gui-inputd's boot ACK counts it
        # only as input:touch (bit0) and never sets the relative-pointer bit, so
        # swap the tablet for a relative mouse. Keeping both would still prefer
        # the tablet (cal=Some) and leave input:pointer unverified.
        at = command.index("virtio-tablet-device,id=tab0")
        command[at] = "virtio-mouse-device,id=mouse0"
        command += ["-icount", "shift=1,sleep=off"]
    if spec.key in ("phone", "tablet"):
        # Keep host scheduling stalls out of the fixed guest ACK window. This
        # is instruction-clock simulation, not a wall-time budget measurement.
        command += ["-icount", "shift=0,sleep=off"]
    command += ["-fw_cfg", "name=opt/berry/noktest,string=1",
                "-fw_cfg", "name=opt/berry/demo-face,string=off"]
    with network, serial.open("wb") as stream, subprocess.Popen(command, cwd=ROOT, stdin=subprocess.PIPE,
                                                        stdout=stream, stderr=subprocess.STDOUT) as process:
        try:
            data = _wait_for(serial, process, b"bsh> ", time.monotonic() + args.timeout)
            cursor = len(data)
            assert process.stdin is not None
            process.stdin.write(b"sysinfo\n"); process.stdin.flush()
            data = _wait_for(serial, process, b"bsh> ", time.monotonic() + args.timeout, cursor)
            cursor = len(data)
            process.stdin.write(b"berryctl ready\n"); process.stdin.flush()
            _wait_for(serial, process, b"bsh> ", time.monotonic() + args.timeout, cursor)
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill(); process.wait()
    data = serial.read_bytes().replace(b"\r", b"")
    clock = " -icount " + command[command.index("-icount") + 1] if "-icount" in command else ""
    return data, "AAVMF/pflash + QEMU/TCG" + clock


def _ovmf_path(name: str, candidates: tuple[str, ...]) -> Path:
    if os.environ.get(name):
        return Path(os.environ[name])
    for candidate in candidates:
        path = Path(candidate)
        if path.is_file():
            return path
    return Path(candidates[0])


def _boot_x86(spec: FormProduct, image: Path, output: Path, args: argparse.Namespace) -> tuple[bytes, str]:
    if spec.key == "x86-desktop":
        smoke_out = Path(tempfile.mkdtemp(prefix="x86-desktop-smoke-", dir="/tmp"))
        try:
            result = subprocess.run(
                [sys.executable, "-B", str(TOOLS / "smoke-x86-desktop.py"),
                 "--output", str(smoke_out), "--image", str(image),
                 "--ovmf-code", str(args.ovmf_code), "--ovmf-vars", str(args.ovmf_vars)],
                cwd=ROOT, capture_output=True, text=True, timeout=args.timeout,
            )
            serial = smoke_out / "serial.log"
            if not serial.is_file():
                raise MatrixError(f"x86-desktop harness produced no serial.log: {result.stderr.strip()[-400:]}")
            # The dedicated harness is allowed to return NOT_PROVEN while still
            # producing a valid serial capture; READY parsing below records that
            # boundary instead of inventing a GUI READY state.
            return serial.read_bytes().replace(b"\r", b""), "OVMF/q35 + QEMU/TCG (x86-desktop harness)"
        finally:
            shutil.rmtree(smoke_out, ignore_errors=True)
    code, vars_source = Path(args.ovmf_code), Path(args.ovmf_vars)
    require(shutil.which(args.qemu_x86) is not None, f"QEMU not found: {args.qemu_x86}")
    require(code.is_file() and vars_source.is_file(), "OVMF code/vars missing")
    run_dir = Path(tempfile.mkdtemp(prefix="form-ready-x86-", dir=str(output)))
    vars_path, serial = run_dir / "vars.fd", run_dir / "serial.log"
    shutil.copyfile(vars_source, vars_path)
    command = [args.qemu_x86, "-machine", "q35", "-m", "256M", "-accel", "tcg",
               "-display", "none", "-vga", "none", "-monitor", "none", "-serial", "stdio",
               "-no-reboot", "-nic", "none",
               "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
               "-drive", f"if=pflash,format=raw,file={vars_path}",
               "-drive", f"if=none,file={image},format=raw,id=bb,snapshot=on",
               "-device", "qemu-xhci", "-device", "usb-storage,drive=bb"]
    with serial.open("wb") as stream, subprocess.Popen(command, cwd=ROOT, stdin=subprocess.PIPE,
                                                        stdout=stream, stderr=subprocess.STDOUT) as process:
        try:
            data = _wait_for(serial, process, b"bsh> ", time.monotonic() + args.timeout)
            assert process.stdin is not None
            process.stdin.write(b"sysinfo\n"); process.stdin.flush()
            _wait_for(serial, process, b"bsh> ", time.monotonic() + args.timeout, len(data))
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill(); process.wait()
    return serial.read_bytes().replace(b"\r", b""), "OVMF + QEMU/TCG"


def _write_receipt(path: Path, rows: list[dict[str, Any]]) -> dict[str, Any]:
    receipt = {
        "schema": SCHEMA, "evidence": "QEMU/TCG boot receipts", "forms": rows,
        "hardware": "NOT_PROVEN",
        "ready_source": "svcmgr product contract READY_DIAG when emitted",
        "not_proven": ["real hardware=NOT_PROVEN", "R11s vendor HAL/runtime cage=NOT_PROVEN",
                       "QEMU/TCG is simulation evidence, not a hardware READY certification"],
    }
    validate_receipt(receipt)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(receipt, ensure_ascii=False, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return receipt


def _cell(items: list[str]) -> str:
    return "<br>".join(items) if items else "—"


def render_doc_block(receipt: dict[str, Any]) -> str:
    validate_receipt(receipt)
    lines = [
        BEGIN_MARKER, "### 五形态 READY 矩阵（机器生成）", "",
        "以下表格只由 `berry.form-ready-matrix.v1` 回执生成；没有回执的形态不填入 READY 数字。", "",
        "| 形态 | 产品 | 架构/引导 | 镜像 SHA-256 | READY 状态 | 必需服务（已观察） | 可选服务（已观察） | NOT_PROVEN / NOT_RUN |",
        "|---|---|---|---|---|---|---|---|",
    ]
    for row in receipt["forms"]:
        digest = row["image_sha256"] or "—"
        notes = list(row["not_proven"])
        diag = row.get("ready_diag")
        if "shell_receipt" in row:
            fields = " ".join(f"{k}={diag[k]}" for k in DIAG_FIELDS)
            identity = row["sysinfo"]
            notes[:0] = [f"`{row['shell_receipt']}`", f"`READY_DIAG {fields}`",
                         "`sysinfo: BerryOS {version} / {machine} / {board} / {form}`".format(**identity)]
        elif isinstance(diag, dict) and diag.get("state") == "DEGRADED":
            notes.insert(0, "DEGRADED reason={reason} target={target} cap={cap} policy={policy} detail={detail}".format(**diag))
        lines.append("| {form} | {product} | {arch} / {boot} | {digest} | {state} | {required} | {optional} | {notes} |".format(
            form=row["matrix_key"], product=row["product"], arch=row["arch"], boot=row["boot"],
            digest=digest, state=row["ready_state"],
            required=_cell(row["required_services_observed"]),
            optional=_cell(row["optional_services_observed"]), notes=_cell(notes)))
    lines.extend(["", "矩阵边界：QEMU/TCG 仅为仿真证据；R11s 真机、厂商 HAL、真实桌面输入和所有未列出的硬件能力均为 `NOT_PROVEN`。", END_MARKER])
    return "\n".join(lines) + "\n"


def _doc_row_keys(path: Path) -> set[str]:
    """Form keys already recorded in the generated marker block (empty if absent)."""
    try:
        text = path.read_text(encoding="utf-8")
    except FileNotFoundError:
        return set()
    start, end = text.find(BEGIN_MARKER), text.find(END_MARKER)
    if start < 0 or end < start:
        return set()
    keys: set[str] = set()
    for line in text[start:end].splitlines():
        line = line.strip()
        if not line.startswith("|"):
            continue
        cells = [c.strip() for c in line.strip("|").split("|")]
        if not cells or cells[0] in ("形态", "") or set(cells[0]) <= {"-"}:
            continue
        keys.add(cells[0])
    return keys


def _guard_doc_write(receipt: dict[str, Any], args: argparse.Namespace, path: Path) -> None:
    """A doc write must not erase recorded evidence or publish NOT_RUN rows.

    A partial form set may refresh the same keys or grow the matrix, but it may
    never drop forms already recorded. Plan-only/no-boot receipts are never boot
    evidence and must not overwrite the block.
    """
    if args.no_build or args.no_boot:
        raise MatrixError("--write-doc refuses --no-build/--no-boot: NOT_RUN rows must not overwrite boot evidence")
    selected = {row["matrix_key"] for row in receipt["forms"]}
    dropped = _doc_row_keys(path) - selected
    if dropped:
        raise MatrixError(
            f"--write-doc would drop recorded forms {sorted(dropped)}; "
            "run the full matrix or the same form set to refresh the block")


def write_doc(receipt: dict[str, Any], path: Path = DOC_PATH) -> None:
    block = render_doc_block(receipt)
    text = path.read_text(encoding="utf-8")
    start, end = text.find(BEGIN_MARKER), text.find(END_MARKER)
    if start >= 0 and end >= start:
        end += len(END_MARKER)
        text = text[:start] + block.rstrip("\n") + text[end:]
    else:
        anchor = "\n\n"
        insert = text.find(anchor)
        if insert < 0:
            insert = 0
        else:
            insert += len(anchor)
        text = text[:insert] + block + "\n" + text[insert:]
    path.write_text(text, encoding="utf-8")


def _assemble_plan(spec: FormProduct, directory: Path) -> dict[str, Any]:
    directory.mkdir(parents=True, exist_ok=True)
    plan_path = Path(assembler.do_product(spec.product_id, str(directory), str(ROOT)))
    return json.loads(plan_path.read_text(encoding="utf-8"))


def run_matrix(args: argparse.Namespace) -> dict[str, Any]:
    forms = _split_forms(args.forms)
    output = Path(args.output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    rows: list[dict[str, Any]] = []
    for key in forms:
        spec = FORM_PRODUCTS[key]
        leg = output / key
        leg.mkdir(parents=True, exist_ok=True)
        try:
            plan = _assemble_plan(spec, leg / "plan")
            require(plan["product"]["form"] == spec.form, f"{key}: plan form drift")
            if key == "r11s-phone":
                row = plan_only_row(spec, plan, "R11s L1 declaration only; no hardware or vendor firmware boot evidence")
            elif key in ("phone", "tablet") and plan["product"]["board"] != "qemu-virt":
                raise MatrixError("not a qemu-virt reference board")
            elif args.no_build:
                row = plan_only_row(spec, plan, "NOT_RUN(--no-build)")
            else:
                image = _build_product(spec, leg, args.build_timeout)
                if image is None or not image.is_file():
                    row = plan_only_row(spec, plan, "NOT_RUN(image-product produced no image)")
                elif args.no_boot:
                    row = plan_only_row(spec, plan, "NOT_RUN(--no-boot)")
                    row["image_sha256"] = sha256_path(image)
                else:
                    if spec.arch == "aarch64":
                        data, boot = _boot_arm(spec, image, leg, args)
                    else:
                        data, boot = _boot_x86(spec, image, leg, args)
                    log_path = leg / "serial.log"
                    log_path.write_bytes(data)
                    row = parse_boot_receipt(data, spec, plan, image=image,
                                             log_sha256=sha256_path(log_path), boot=boot)
        except (MatrixError, OSError, subprocess.SubprocessError, ValueError) as exc:
            try:
                plan = _assemble_plan(spec, leg / "plan-failed")
                row = plan_only_row(spec, plan, f"NOT_RUN({exc})")
            except Exception:
                row = {
                    "form": spec.form, "matrix_key": spec.key, "product_id": spec.product_id,
                    "product": spec.product_id, "arch": spec.arch, "board": "unknown",
                    "boot": spec.boot, "image_sha256": None, "ready_state": "NOT_RUN",
                    "ready_diag": None, "sysinfo": None, "required_services": [],
                    "optional_services": [], "required_services_observed": [],
                    "optional_services_observed": [], "not_proven": [f"NOT_RUN({exc})"],
                }
            print(f"NOT_RUN {key}: {exc}", file=sys.stderr)
        validate_row(row)
        rows.append(row)
        _write_receipt(output / RECEIPT_NAME, rows)
    receipt = _write_receipt(output / RECEIPT_NAME, rows)
    if args.write_doc:
        doc_path = Path(args.doc).resolve()
        _guard_doc_write(receipt, args, doc_path)
        write_doc(receipt, doc_path)
    print(json.dumps(receipt, ensure_ascii=False, sort_keys=True))
    return receipt


def _fixture_plan(form: str, name: str = "fixture") -> dict[str, Any]:
    return {"product": {"name": name, "board": "qemu-virt", "form": form,
                         "services": {"required": ["svcmgr", "svc-fs"], "optional": ["mgmt-net"]}},
            "platform": {"arch": "aarch64"}}


def self_test() -> None:
    line = (b"READY_DIAG state=UNREADY product=fixture board=qemu-virt reason=MISSING_REQUIRED_SVC "
            b"target=devmgr cap=svc:devmgr policy=required detail=absent form=server-headless "
            b"screen=absent gpu=none appd=absent launcher=absent net=pending\n")
    data = (b"BerryOS boot fixture\n" + line +
            b"os      BerryOS 0.2.1\nmachine aarch64\nboard   qemu-virt\nform    server-headless\n"
            b"bsh> ")
    fields = parse_ready_diag(data, expected_form="server-headless")
    require(fields is not None and fields["state"] == "UNREADY", "READY_DIAG fixture parse")
    identity = parse_sysinfo(data, expected_form="server-headless", expected_board="qemu-virt")
    require(identity and identity["machine"] == "aarch64", "sysinfo fixture parse")
    spec = FORM_PRODUCTS["server-headless"]
    row = parse_boot_receipt(data, spec, _fixture_plan("server-headless"), log_sha256="0" * 64)
    validate_row(row)
    require(row["ready_state"] == "UNREADY" and row["required_services_observed"] == ["svcmgr"],
            "matrix row observed-service projection")
    mutations = [
        data.replace(b"state=UNREADY", b"state=READY", 1).replace(b"READY_DIAG", b"READY_DIAG READY_DIAG", 1),
        data + b"\n" + line,
        data.replace(b"form=server-headless", b"form=watch", 1),
        data.replace(b"machine aarch64", b"machine x86_64", 1),
    ]
    for mutated in mutations:
        try:
            parse_boot_receipt(mutated, spec, _fixture_plan("server-headless"))
        except MatrixError:
            continue
        raise AssertionError("parser mutation accepted")
    for key in ("phone", "tablet"):
        spec = FORM_PRODUCTS[key]
        plan = _fixture_plan(key)
        plan["apps"] = {"preset": ["app/FILES.bap"]}
        plan["product"]["capabilities"] = {"optional": ["input:keyboard", "input:pointer"]}
        body = ("state=DEGRADED product=fixture board=qemu-virt reason=OPTIONAL_DEGRADED "
                f"target=keyboard cap=input:keyboard policy=optional detail=unavailable form={key} "
                "screen=present gpu=ok appd=present launcher=present net=ok\n")
        capture = ("FBSERVE ok\nNET ok ping=32\nTCP ok echo=64\nLSN ok n=7\n"
                   "gui-inputd: up cal=x[0,32767] kb=none\nlauncher: table subscribed\n"
                   "launcher: input poll armed h=9\nLAUNCH ok\n"
                   + ("tablet-shell: width_vp=800 split=true selected=0 placed=true\n" if key == "tablet" else "")
                   + f"launcher: shell={key}-shell presented=1 apps=1 ack=true\nREADY_DIAG {body}"
                   + f"bsh> sysinfo\nos BerryOS 1\nmachine aarch64\nboard qemu-virt\nform {key}\n"
                   + f"bsh> berryctl ready\n{body}bsh> ").encode()
        positive = parse_boot_receipt(capture, spec, plan)
        require(positive["ready_state"] == "DEGRADED" and
                positive["required_services_observed"] == positive["required_services"], "touch fixture")
        for token in [b"ack=true", b"apps=1", b"LAUNCH ok", b"TCP ok", b"LSN ok", b"poll armed",
                      b"table subscribed", b"berryctl ready", b"product=fixture", b"net=ok", b"gpu=ok",
                      b"input:keyboard", b"policy=optional", b"machine aarch64", f"{key}-shell".encode()]:
            try:
                parse_boot_receipt(capture.replace(token, b"wrong"), spec, plan)
            except MatrixError:
                continue
            raise AssertionError(f"touch mutation accepted: {token}")
    # Desktop keyboard + relative-mouse topology: required input:keyboard and
    # input:pointer are verified; input:touch is optional and absent, so the
    # verdict is DEGRADED(target=touch), not UNREADY. Locks the mouse-not-tablet
    # fixture against regression to the ABS-only topology.
    spec = FORM_PRODUCTS["desktop"]
    plan = _fixture_plan("desktop")
    plan["apps"] = {"preset": ["app/FILES.bap"]}
    plan["product"]["capabilities"] = {"required": ["input:keyboard", "input:pointer"],
                                       "optional": ["input:touch"]}
    body = ("state=DEGRADED product=fixture board=qemu-virt reason=OPTIONAL_DEGRADED "
            "target=touch cap=input:touch policy=optional detail=unavailable form=desktop "
            "screen=present gpu=ok appd=present launcher=present net=absent\n")
    capture = ("gui-inputd: up cal=none kb=slot 29\nlauncher: table subscribed\n"
               "launcher: input poll armed h=9\nLAUNCH ok\n"
               "launcher: shell=desktop-shell presented=1 apps=1 ack=true\nREADY_DIAG " + body
               + "bsh> sysinfo\nos BerryOS 1\nmachine aarch64\nboard qemu-virt\nform desktop\n"
               + f"bsh> berryctl ready\n{body}bsh> ").encode()
    positive = parse_boot_receipt(capture, spec, plan)
    require(positive["ready_state"] == "DEGRADED" and
            positive["required_services_observed"] == positive["required_services"],
            "desktop keyboard+mouse fixture")
    try:
        parse_boot_receipt(capture.replace(b"cap=input:touch", b"cap=input:crown"), spec, plan)
    except MatrixError:
        pass
    else:
        raise AssertionError("desktop degradation outside the optional contract accepted")
    not_run = plan_only_row(FORM_PRODUCTS["r11s-phone"], _fixture_plan("phone"), "plan-only")
    receipt = {"schema": SCHEMA, "evidence": "QEMU/TCG boot receipts", "forms": [row, not_run],
               "hardware": "NOT_PROVEN"}
    validate_receipt(receipt)
    block = render_doc_block(receipt)
    require(BEGIN_MARKER in block and END_MARKER in block and "NOT_RUN" in block,
            "generated documentation block")
    with tempfile.TemporaryDirectory(prefix="berry-form-ready-") as temp:
        path = Path(temp) / "matrix.md"
        path.write_text("# fixture\n\ntext\n", encoding="utf-8")
        write_doc(receipt, path)
        written = path.read_text(encoding="utf-8")
        require(written.count(BEGIN_MARKER) == 1 and written.count(END_MARKER) == 1,
                "generated documentation marker count")
    # Anti-clobber guard: a partial or NOT_RUN write must not erase recorded forms.
    full_rows = [plan_only_row(spec, _fixture_plan(spec.form), "fixture") for spec in FORM_PRODUCTS.values()]
    full_receipt = {"schema": SCHEMA, "evidence": "QEMU/TCG boot receipts", "forms": full_rows,
                    "hardware": "NOT_PROVEN"}
    validate_receipt(full_receipt)
    ok_args = argparse.Namespace(no_build=False, no_boot=False)
    with tempfile.TemporaryDirectory(prefix="berry-form-ready-guard-") as temp:
        path = Path(temp) / "matrix.md"
        path.write_text("# fixture\n\ntext\n", encoding="utf-8")
        write_doc(full_receipt, path)
        require(_doc_row_keys(path) == set(FORM_PRODUCTS), "full block records every canonical form")
        partial = {"schema": SCHEMA, "evidence": "QEMU/TCG boot receipts",
                   "forms": [full_rows[0]], "hardware": "NOT_PROVEN"}
        for bad_args, bad_receipt in ((ok_args, partial),
                                      (argparse.Namespace(no_build=True, no_boot=False), full_receipt),
                                      (argparse.Namespace(no_build=False, no_boot=True), full_receipt)):
            try:
                _guard_doc_write(bad_receipt, bad_args, path)
            except MatrixError:
                continue
            raise AssertionError("doc-write guard accepted a clobbering/NOT_RUN write")
        _guard_doc_write(full_receipt, ok_args, path)  # full refresh is allowed
        same_set = {"schema": SCHEMA, "evidence": "QEMU/TCG boot receipts",
                    "forms": full_rows, "hardware": "NOT_PROVEN"}
        _guard_doc_write(same_set, ok_args, path)
    print(json.dumps({"schema": SCHEMA, "forms": 2, "parser": "PASS", "receipt": "PASS"}, sort_keys=True))
    print("smoke-form-ready-matrix: self-test PASS")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--forms", nargs="+", help="forms or comma-separated forms")
    parser.add_argument("--output", type=Path, default=Path("out/logs/form-ready-matrix"))
    parser.add_argument("--receipt", type=Path, help="optional explicit receipt path")
    parser.add_argument("--write-doc", action="store_true")
    parser.add_argument("--doc", type=Path, default=DOC_PATH)
    parser.add_argument("--no-build", action="store_true", help="assemble plans only")
    parser.add_argument("--no-boot", action="store_true", help="build images but skip QEMU")
    parser.add_argument("--timeout", type=float, default=240.0)
    parser.add_argument("--build-timeout", type=float, default=1800.0)
    parser.add_argument("--qemu-arm", default=os.environ.get("QEMU_AARCH64", "qemu-system-aarch64"))
    parser.add_argument("--qemu-x86", default=os.environ.get("QEMU_X86_64", "qemu-system-x86_64"))
    parser.add_argument("--aavmf-code", default=os.environ.get("AAVMF_CODE", "/opt/homebrew/share/qemu/edk2-aarch64-code.fd"))
    parser.add_argument("--aavmf-vars", default=_ovmf_path(
        "AAVMF_VARS", ("/opt/homebrew/share/qemu/edk2-aarch64-vars.fd", "/opt/homebrew/share/qemu/edk2-arm-vars.fd")))
    parser.add_argument("--ovmf-code", type=Path, default=_ovmf_path(
        "OVMF_CODE", ("/opt/homebrew/share/qemu/edk2-x86_64-code.fd", "/usr/share/OVMF/OVMF_CODE.fd")))
    parser.add_argument("--ovmf-vars", type=Path, default=_ovmf_path(
        "OVMF_VARS", ("/opt/homebrew/share/qemu/edk2-i386-vars.fd", "/usr/share/OVMF/OVMF_VARS.fd")))
    args = parser.parse_args(argv)
    if args.self_test:
        if args.write_doc or args.receipt:
            parser.error("--self-test does not accept --write-doc/--receipt")
        self_test()
        return 0
    try:
        receipt = run_matrix(args)
        if args.receipt:
            Path(args.receipt).write_text(json.dumps(receipt, ensure_ascii=False, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        if not (args.no_build or args.no_boot):
            for row in receipt["forms"]:
                if row["matrix_key"] in ("phone", "tablet"):
                    require(row["ready_state"] in {"READY", "DEGRADED"},
                            f"{row['matrix_key']} did not prove its required providers: {row['ready_state']}")
    except (MatrixError, OSError, subprocess.SubprocessError, ValueError) as exc:
        print(f"smoke-form-ready-matrix: FAIL: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
