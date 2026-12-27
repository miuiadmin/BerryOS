#!/usr/bin/env python3
"""Host contract tests for the five-form product assembler.

The fixtures intentionally exercise the same strict parser through Python and
the mirrored Rust CLI.  This is an assembly-plan test: it never turns a plan
into a runtime READY claim.
"""

from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "tools"
sys.path.insert(0, str(TOOLS))
import berry_assemble as py  # noqa: E402
import rootfs_variant as variants  # noqa: E402


DESKTOP = r'''schema = 1
[product]
name = "fixture-desktop"
vendor = "berryos"
board = "qemu-virt"
form = "desktop"
[product.apps]
preset = []
[product.defaults]
launcher = "bin/berry-launcher"
[product.capabilities]
required = ["display:primary", "input:keyboard", "input:pointer", "power:arbiter", "storage:block", "storage:fs", "thermal:arbiter"]
optional = ["input:touch"]
[product.services]
selection = "explicit"
required = ["berry-launcher", "berry-power", "berry-thermal", "desktop-shell", "devmgr", "drv-block", "guifbd", "gui-inputd", "gui-wmd", "svcmgr", "svc-fs"]
optional = []
forbidden = []
[product.budget]
max_image_mib = 96
max_ram_mib = 1024
max_boot_ready_ms = 2000
max_idle_wakeups_per_min = 120
[platform]
arch = "aarch64"
feature_level = "rich"
build_type = "eng"
sideload = false
[platform.boot]
kernel = "KERNEL.ELF@sha256:0000000000000000000000000000000000000000000000000000000000000000"
[platform.storage]
image_size_mib = 96
rootfs_split_mib = 32
min_power_atomicity = "p0"
'''

HEADLESS = DESKTOP.replace('name = "fixture-desktop"', 'name = "fixture-headless"') \
    .replace('form = "desktop"', 'form = "server-headless"') \
    .replace('[product.defaults]\nlauncher = "bin/berry-launcher"\n', '') \
    .replace('required = ["display:primary", "input:keyboard", "input:pointer", "power:arbiter", "storage:block", "storage:fs", "thermal:arbiter"]',
             'required = ["mgmt:serial", "net:stack", "storage:block", "storage:fs"]') \
    .replace('optional = ["input:touch"]', 'optional = ["mgmt:net"]') \
    .replace('required = ["berry-launcher", "berry-power", "berry-thermal", "desktop-shell", "devmgr", "drv-block", "guifbd", "gui-inputd", "gui-wmd", "svcmgr", "svc-fs"]',
             'required = ["bsh", "devmgr", "drv-block", "drv-net", "mgmt-serial", "svcmgr", "svc-fs"]') \
    .replace('forbidden = []', 'forbidden = ["bin/berry-launcher", "bin/gfxdemo", "bin/gui-inputd", "bin/gui-wmd", "bin/guifbd", "bin/vgpud", "font/", "symbols/"]')


def _rust_binary(tmp: Path) -> Path:
    host = subprocess.check_output(
        ["rustc", "-vV"], text=True, cwd=ROOT
    ).split("host:", 1)[1].splitlines()[0].strip()
    target = tmp / "cargo-target"
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(target)
    subprocess.run(
        ["cargo", "build", "--quiet", "--manifest-path", str(TOOLS / "berryassemble/Cargo.toml"),
         "--locked", "--offline", "--target", host],
        cwd=ROOT, env=env, check=True,
    )
    binary = target / host / "debug" / "berryassemble"
    if not binary.is_file():
        raise AssertionError(f"Rust parser binary missing: {binary}")
    return binary


def _py_verdict(path: Path):
    try:
        product = py.load_product(str(path), strict=True)
    except py.Reject as exc:
        return ("REJ", str(exc), None)
    form = py.normalize_form(product.form)
    caps = product.capabilities or {"required": [], "optional": []}
    services = product.services or {"selection": "", "required": [], "optional": [], "forbidden": []}
    order = (
        form,
        tuple(caps["required"]), tuple(caps["optional"]),
        services["selection"], tuple(services["required"]),
        tuple(services["optional"]), tuple(services["forbidden"]),
        tuple(sorted((product.budget or {}).keys())),
    )
    return ("OK", "", order)


def _rust_verdict(binary: Path, path: Path, tmp: Path):
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(tmp / "cargo-target")
    result = subprocess.run(
        [str(binary), "--check-product-contract", str(path)],
        cwd=ROOT, env=env, text=True, capture_output=True,
    )
    if result.returncode:
        message = result.stderr.strip()
        if message.startswith("berry-assemble: "):
            message = message[len("berry-assemble: "):]
        return ("REJ", message, None)
    text = result.stdout.strip()
    def field(name):
        return text.split(f" {name}=", 1)[1].split(" ", 1)[0]
    form = field("form")
    caps_req = tuple(filter(None, field("caps_req").split(",")))
    caps_opt = tuple(filter(None, field("caps_opt").split(",")))
    svc_req = tuple(filter(None, field("svc_req").split(",")))
    svc_opt = tuple(filter(None, field("svc_opt").split(",")))
    forbidden = tuple(filter(None, field("forbidden").split(",")))
    budget = tuple(filter(None, field("budget_keys").rstrip("）").split(",")))
    return ("OK", "", (form, caps_req, caps_opt, "explicit", svc_req, svc_opt, forbidden, budget))


def self_test() -> int:
    with tempfile.TemporaryDirectory(prefix="berry-product-contract-") as td:
        tmp = Path(td)
        binary = _rust_binary(tmp)
        desktop = tmp / "desktop.toml"
        desktop.write_text(DESKTOP, encoding="utf-8")
        headless = tmp / "headless.toml"
        headless.write_text(HEADLESS, encoding="utf-8")
        mutations = {
            "missing budget": (DESKTOP.split("\n[product.budget]", 1)[0] + "\n" + DESKTOP.split("\n[platform]", 1)[1].join(["[platform]", ""]), True),
            "budget overflow": (DESKTOP.replace("max_image_mib = 96", "max_image_mib = 48"), True),
            "required optional overlap": (DESKTOP.replace('optional = ["input:touch"]', 'optional = ["input:keyboard"]'), True),
            "GUI residue on headless": (HEADLESS.replace('preset = []', 'preset = ["app/APPDEMO.bap"]'), True),
            "headless launcher": (HEADLESS.replace('[product.capabilities]', '[product.defaults]\nlauncher = "bin/bsh"\n\n[product.capabilities]', 1), True),
            "missing provider": (DESKTOP.replace('"guifbd", ', ''), True),
            "dependency cycle": (DESKTOP.replace('"berry-launcher", ', '"cycle-a", "cycle-b", "berry-launcher", '), True),
            "alias form": (DESKTOP.replace('form = "desktop"', 'form = "pc"'), False),
        }
        # The missing-budget text is intentionally assembled from the valid
        # fixture without relying on a TOML re-renderer.
        mutations["missing budget"] = (DESKTOP.split("\n[product.budget]", 1)[0] + "\n[platform]" + DESKTOP.split("\n[platform]", 1)[1], True)
        for name, (text, reject_expected) in mutations.items():
            path = tmp / (name.replace(" ", "-") + ".toml")
            path.write_text(text, encoding="utf-8")
            py_v = _py_verdict(path)
            rust_v = _rust_verdict(binary, path, tmp)
            if py_v[0] != rust_v[0]:
                raise AssertionError(f"{name}: Python/Rust verdict drift: {py_v} / {rust_v}")
            if py_v[0] == "REJ" and py_v[1] != rust_v[1]:
                raise AssertionError(f"{name}: Python/Rust wording drift: {py_v[1]!r} / {rust_v[1]!r}")
            if py_v[0] == "OK" and py_v[2] != rust_v[2]:
                raise AssertionError(f"{name}: Python/Rust canonical-order drift: {py_v[2]} / {rust_v[2]}")
            if reject_expected and py_v[0] != "REJ":
                raise AssertionError(f"{name}: mutation unexpectedly accepted: {py_v}")
            if not reject_expected and py_v[0] != "OK":
                raise AssertionError(f"{name}: alias unexpectedly rejected: {py_v}")

        products = (
            "qemu-virt-headless", "x86-headless", "qemu-virt-watch",
            "qemu-virt-phone", "qemu-virt-tablet", "qemu-virt-rich", "qcom-sdm660-r11s-phone",
        )
        for product_id in products:
            one = tmp / f"{product_id}-one"
            two = tmp / f"{product_id}-two"
            for out in (one, two):
                subprocess.run(
                    [sys.executable, "-B", str(TOOLS / "berry_assemble.py"), "--product", product_id,
                     "--out-dir", str(out)], cwd=ROOT, check=True,
                    env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"},
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                )
            first = (one / "resolved-plan.json").read_bytes()
            second = (two / "resolved-plan.json").read_bytes()
            if first != second:
                raise AssertionError(f"{product_id}: resolved-plan 非确定性")
            plan = json.loads(first)
            product = plan["product"]
            if product_id in ("qemu-virt-phone", "qemu-virt-tablet"):
                path = ROOT / "products" / product_id / "product.toml"
                verdict = _py_verdict(path)
                assert verdict[0] == "OK" and verdict == _rust_verdict(binary, path, tmp), product_id
                form = product_id.removeprefix("qemu-virt-")
                assert (product["board"], product["form"]) == ("qemu-virt", form)
                assert set(product["services"]["required"]) == {
                    "berry-launcher", "berry-power", "berry-thermal", "devmgr", "drv-block", "drv-net",
                    "guifbd", "gui-inputd", "gui-wmd", f"{form}-shell", "svcmgr", "svc-fs"}
                assert set(product["capabilities"]["required"]) == {
                    "display:primary", "input:touch", "net:stack", "power:arbiter", "thermal:arbiter",
                    "storage:block", "storage:fs"}
                assert product["capabilities"]["optional"] == ["input:keyboard", "input:pointer"]
                entries, links, _ = variants.plan(form, variants.DEFAULT_BASE)
                assert not links and entries["bin/berry-launcher"] == f"cargo-target/{form}/{variants.LAUNCHER}"
                assert set(plan["apps"]["preset"]) == {k for k in entries if k.startswith("app/")}
                assert not (set(entries) & {"bin/berry-watch-shell", "bin/gfxdemo", "etc/desktop-package"})
            if product["form"] == "server-headless":
                if "launcher" in product or product["services"]["forbidden_closure"]:
                    raise AssertionError(f"{product_id}: headless launcher/forbidden closure residue")
            if product["form"] == "watch":
                for key in ("battery_energy_wh", "target_runtime_h", "duty_cycle_profile", "max_wake_latency_ms"):
                    if key not in product["budget"]:
                        raise AssertionError(f"{product_id}: watch budget missing {key}")
            if any("READY" in key.upper() for key in plan):
                raise AssertionError(f"{product_id}: runtime READY leaked into assembly plan")
    print("product-contract selftest: ok")
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 2 or sys.argv[1] != "--self-test":
        print("usage: test-product-contract.py --self-test", file=sys.stderr)
        raise SystemExit(2)
    raise SystemExit(self_test())
