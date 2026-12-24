#!/usr/bin/env python3
"""Run the real image-product routing with a fixture plan and a build sentinel."""

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
from tempfile import TemporaryDirectory
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT / "tools") not in sys.path:
    sys.path.insert(0, str(ROOT / "tools"))
from mkapp import _cpio_entries_typed  # noqa: E402  real newc reader for INITRD receipts
from mkcpio import build_archive, load_manifest_full  # noqa: E402


def _product_storage(path):
    doc = tomllib.loads(path.read_text(encoding="utf-8"))
    return doc["product"]["form"], doc["platform"]["storage"]


def _assert_geometry_sources(py, rust, gpt):
    required = (
        (py, "META_SECTORS = 16 * 1024 * 1024 // SECTOR"),
        (py, "total = PART_LBA + vol_sectors + META_SECTORS"),
        (rust, "pub const META_SECTORS: usize = 16 * 1024 * 1024 / SECTOR"),
        (rust, "let total = PART_LBA + vol_sectors + META_SECTORS"),
        (gpt, "const TRAILER: usize = 1024 * 1024 / SECTOR"),
        (gpt, "let total = sectors + META_SECTORS + TRAILER"),
    )
    for source, needle in required:
        if needle not in source:
            raise AssertionError(f"missing geometry contract: {needle}")


class DispatchTest(unittest.TestCase):
    def test_actual_recipe(self):
        script = subprocess.run(
            ["just", "--dry-run", "image-product", "route-fixture"],
            cwd=ROOT, capture_output=True, text=True, check=True,
        ).stderr
        self.assertIn("#!/bin/sh", script)
        expected = {
            # 别名与正式值同行验证：派发路由按归一化形态分派，结果必须一致
            # （历史 server → server-headless、历史 pc → desktop；仓内注册表
            # 清单已迁移正式值，别名只可能来自外部注入 plan——兼容面照读）。
            "server": "build build-boot", "server-headless": "build build-boot",
            "pc": "build build-boot", "desktop": "build build-boot",
            "phone": None, "tablet": None, "watch": "build build-boot",
            "phablet": None,
        }
        # plan-only 形态 → static-route.txt 的 (rootfs_variant, build_recipe)；
        # phone/tablet 无 rootfs 变体，固定 none。watch 已走 MBR 实产臂。
        plan_only = {"phone": ("none", "none"), "tablet": ("none", "none")}
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "tools").symlink_to(ROOT / "tools", target_is_directory=True)
            bin_dir = root / "bin"
            bin_dir.mkdir()

            def stub(name, script):
                exe = bin_dir / name
                exe.write_text("#!/bin/sh\nset -eu\n" + script, encoding="utf-8")
                exe.chmod(0o700)

            stub("python3", r'''case "$1 $2" in
  'tools/berry_assemble.py --product')
    dir="out/products/$3"
    if [ "${4:-}" = --out-dir ]; then dir=$5; fi
    mkdir -p "$dir"
    printf '{"product":{"form":"%s"},"platform":{"arch":"%s"},"storage":{"image_size_mib":%s}}\n' "$FIXTURE_FORM" "${FIXTURE_ARCH:-aarch64}" "${FIXTURE_SIZE:-96}" \
      > "$dir/resolved-plan.json" ;;
  *) exec "$REAL_PYTHON" "$@" ;;
esac
''')
            stub("just", 'printf "%s\\n" "$*" > "$TRACE"\nexit 42\n')
            trace = root / "trace"
            published = root / "out/products/route-fixture"
            for form, command in expected.items():
                with self.subTest(form=form):
                    trace.unlink(missing_ok=True)
                    shutil.rmtree(published, ignore_errors=True)
                    env = os.environ | {
                        "PATH": str(bin_dir) + os.pathsep + os.environ["PATH"],
                        "FIXTURE_FORM": form, "FIXTURE_ARCH": "aarch64", "FIXTURE_SIZE": "128" if form in {"pc", "desktop"} else "96",
                        "TRACE": str(trace), "REAL_PYTHON": sys.executable,
                        "PYTHONDONTWRITEBYTECODE": "1",
                    }
                    run = subprocess.run(["sh", "-c", script], cwd=root, env=env, text=True, capture_output=True)
                    if form in plan_only:
                        variant, recipe = plan_only[form]
                        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
                        self.assertEqual((published / "static-route.txt").read_text(),
                                         "schema=berry.image-product-route.v1\n"
                                         "arch=aarch64\n"
                                         f"form={form}\n"
                                         f"rootfs_variant={variant}\n"
                                         f"build_recipe={recipe}\n"
                                         "artifact_state=NOT_BUILT\n")
                        self.assertTrue((published / "resolved-plan.json").is_file())
                        self.assertFalse(list(published.glob("*.img")))
                        self.assertFalse(trace.exists(), "plan-only routes must not invoke build recipes")
                        self.assertEqual(list(published.glob(".plan.*")), [], "temporary plan dir must be cleaned")
                        self.assertFalse((published / "watch-rootfs.list").exists())
                    else:
                        self.assertEqual(run.returncode, 42 if command else 1, run.stdout + run.stderr)
                        self.assertEqual(trace.read_text().strip() if trace.exists() else None, command)
                        if form == "phablet":
                            self.assertFalse((published / "static-route.txt").exists())

    def test_product_storage_matches_supported_recipe(self):
        justfile = (ROOT / "justfile").read_text(encoding="utf-8")
        headless_recipe = justfile[justfile.index("build-user-server-headless:"):]
        headless_recipe = headless_recipe[:headless_recipe.index("\n# 同源独立产物")]
        image_product = justfile[justfile.index("image-product product:"):]
        image_product = image_product[:image_product.index("\n# v4 刀3")]
        self.assertIn("--split 32", headless_recipe)
        self.assertIn('--size-mib "$SIZE"', image_product)
        self.assertIn("pack_mbr_product build-user-server-headless rootfs-server-headless.cpio", image_product)
        self.assertIn("pack_mbr_product build-user rootfs.cpio", image_product)
        # Only bare `just image` may write the global disk; no product arm may
        # shell out to it (a command line starting with `just image`).
        self.assertIsNone(re.search(r"\n[ \t]*just image\b", image_product),
                         "product arms must not delegate to the bare global-disk recipe")
        self.assertIn("pack_mbr_product build-user-watch rootfs-watch.cpio", image_product)
        self.assertIn('--initrd "$initrd"', image_product)
        self.assertIn('want=$(( (SIZE + 16) * 1024 * 1024 ))', image_product)
        # Product [platform.boot.params] must reach INITRD through the real
        # serializer and the single cpio encoder before mkimage consumes it.
        self.assertIn('--emit "products/$product/product.toml" --out-dir "$plan_dir/emit"', image_product)
        self.assertIn('--add "etc/boot-params.toml=$plan_dir/emit/etc/boot-params.toml"', image_product)
        emit_at = image_product.index("--emit ")
        add_at = image_product.index("--add ")
        self.assertLess(emit_at, add_at, "params must be emitted before injection")
        self.assertLess(add_at, image_product.index("release/mkimage"), "params must be injected before mkimage")
        self.assertIn("*:phone|*:tablet)", image_product)
        self.assertIn("x86_64:server-headless)", image_product)
        self.assertIn("artifact_state=NOT_BUILT", image_product)
        self.assertNotIn("watch|phone|tablet)", image_product, "watch must not stay plan-only")
        seen = set()
        for path in sorted((ROOT / "products").glob("*/product.toml")):
            form, storage = _product_storage(path)
            seen.add(form)
            if path.parent.name == "x86-headless":
                doc = tomllib.loads(path.read_text(encoding="utf-8"))
                self.assertEqual(doc["platform"]["arch"], "x86_64")
                self.assertEqual(doc["product"]["board"], "x86-uefi-virt")
                self.assertEqual(doc["product"].get("desktop_env"), False)
                self.assertEqual(doc["product"]["apps"]["preset"], [])
            self.assertEqual(storage["rootfs_split_mib"], 32, path)
            if form in {"desktop", "server-headless"}:
                self.assertGreaterEqual(storage["image_size_mib"], 48, path)
                self.assertLessEqual(storage["image_size_mib"], 1024, path)
            if form == "desktop":
                self.assertIn("pack_mbr_product build-user rootfs.cpio", image_product)
            elif form == "server-headless":
                self.assertIn('--size-mib "$SIZE"', image_product)
            else:
                self.assertIn(form, {"phone", "tablet", "watch"})
        self.assertEqual(seen, {"server-headless", "desktop", "phone", "tablet", "watch"})

    def test_x86_headless_plan_is_deterministic_and_plan_only(self):
        product = "x86-headless"
        with TemporaryDirectory() as tmp:
            out_a, out_b = Path(tmp) / "a", Path(tmp) / "b"
            for out in (out_a, out_b):
                run = subprocess.run(
                    [sys.executable, "-B", "tools/berry_assemble.py", "--product", product,
                     "--out-dir", str(out)],
                    cwd=ROOT, capture_output=True, text=True, check=True,
                )
                self.assertIn("form=server-headless", run.stdout)
            self.assertEqual((out_a / "resolved-plan.json").read_bytes(),
                             (out_b / "resolved-plan.json").read_bytes())
            plan = json.loads((out_a / "resolved-plan.json").read_text())
            self.assertEqual(plan["product"]["form"], "server-headless")
            self.assertEqual(plan["platform"]["arch"], "x86_64")
            self.assertEqual(plan["product"]["board"], "x86-uefi-virt")
            self.assertEqual(plan["product"].get("preset", []), [])
            # CI 先构建 ARM64 内核再跑 test-host，本地则无内核：无论哪种现场，
            # x86 产品都绝不能把 tools/paths.sh 解析到的 ARM64 内核摘要记成
            # 自己的锚——与同树 ARM 产品的 plan 对拍。
            arm_out = Path(tmp) / "arm"
            subprocess.run([sys.executable, "-B", "tools/berry_assemble.py", "--product", "qemu-virt-headless",
                            "--out-dir", str(arm_out)], cwd=ROOT, capture_output=True, text=True, check=True)
            arm_plan = json.loads((arm_out / "resolved-plan.json").read_text())
            if arm_plan["kernel"]["measured"]:
                # ARM 产品带真锚现算 sha；x86 产品的锚必须仍是声明占位（零 sha、measured=false）。
                self.assertFalse(plan["kernel"]["measured"], "x86 plan must not borrow the ARM64 kernel digest")
                self.assertNotEqual(plan["kernel"].get("measured_sha"), arm_plan["kernel"]["measured_sha"])
            else:
                self.assertFalse(plan["kernel"]["measured"])

    def test_x86_headless_image_product_is_plan_only(self):
        product = "x86-headless"
        script = subprocess.run(
            ["just", "--dry-run", "image-product", product],
            cwd=ROOT, capture_output=True, text=True, check=True,
        ).stderr
        self.assertIn("x86_64:server-headless)", script)
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "tools").symlink_to(ROOT / "tools", target_is_directory=True)
            bin_dir = root / "bin"
            bin_dir.mkdir()
            python_stub = bin_dir / "python3"
            python_stub.write_text(r'''#!/bin/sh
set -eu
case "$1 $2" in
  'tools/berry_assemble.py --product')
    dir="out/products/$3"
    if [ "${4:-}" = --out-dir ]; then dir=$5; fi
    mkdir -p "$dir"
    printf '{"product":{"form":"server-headless"},"platform":{"arch":"x86_64"},"storage":{"image_size_mib":96}}\n' > "$dir/resolved-plan.json" ;;
  *) exec "$REAL_PYTHON" "$@" ;;
esac
''', encoding="utf-8")
            python_stub.chmod(0o700)
            just_stub = bin_dir / "just"
            just_stub.write_text('#!/bin/sh\nprintf "%s\\n" "$*" > "$TRACE"\nexit 42\n', encoding="utf-8")
            just_stub.chmod(0o700)
            trace = root / "trace"
            env = os.environ | {
                "PATH": str(bin_dir) + os.pathsep + os.environ["PATH"],
                "REAL_PYTHON": sys.executable,
                "TRACE": str(trace),
                "PYTHONDONTWRITEBYTECODE": "1",
            }
            run = subprocess.run(["sh", "-c", script], cwd=root, env=env,
                                 capture_output=True, text=True)
            self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
            published = root / "out/products" / product
            self.assertEqual((published / "static-route.txt").read_text(),
                             "schema=berry.image-product-route.v1\n"
                             "arch=x86_64\n"
                             "form=server-headless\n"
                             "rootfs_variant=none\n"
                             "build_recipe=none\n"
                             "artifact_state=NOT_BUILT\n"
                             "support_level=PLAN_ONLY\n")
            self.assertTrue((published / "resolved-plan.json").is_file())
            self.assertFalse(trace.exists(), "x86 plan-only must not invoke any just build arm")
            self.assertFalse(list(published.glob("*.img")))
            self.assertFalse(list(published.glob("*.cpio")))

    def test_image_geometry_source_contract(self):
        py = (ROOT / "tools/mkimage.py").read_text(encoding="utf-8")
        rust = (ROOT / "tools/mkimage/src/lib.rs").read_text(encoding="utf-8")
        gpt = (ROOT / "tools/mkimage/src/gpt.rs").read_text(encoding="utf-8")
        _assert_geometry_sources(py, rust, gpt)
        with self.assertRaises(AssertionError):
            _assert_geometry_sources(py.replace("META_SECTORS =", "REMOVED"), rust, gpt)
        with self.assertRaises(AssertionError):
            _assert_geometry_sources(py, rust.replace("pub const META_SECTORS", "REMOVED"), gpt)
        with self.assertRaises(AssertionError):
            _assert_geometry_sources(py, rust, gpt.replace("const TRAILER:", "REMOVED"))

    def test_image_recipe_forwards_position_argument(self):
        dry = subprocess.run(
            ["just", "--dry-run", "image", "128"],
            cwd=ROOT, capture_output=True, text=True, check=True,
        ).stderr
        self.assertIn("--size-mib '128'", dry)
        default = subprocess.run(
            ["just", "--dry-run", "image"],
            cwd=ROOT, capture_output=True, text=True, check=True,
        ).stderr
        self.assertIn("--size-mib '96'", default)

    MIB = 1024 * 1024
    WATCH_BSH = "cargo-target/watch/aarch64-unknown-linux-musl/release/bsh"

    def _publish_mbr_product(self, product, rootfs_recipe, initrd, size_override=None,
                             short_image=False, drop_params=False, corrupt_rootfs=False, before_run=None,
                             tamper_manifest=False):
        """Drive the real image-product recipe with build/mkimage sentinels.

        The rootfs sentinel is a real minimal newc archive; the real
        berry_assemble --emit (full validation against stand-in base entries) and
        the real cpio_filter then run, so the INITRD receipt reflects the real
        serializer and the single cpio encoder. The mkimage sentinel writes a
        sparse (size+16MiB) image — 1KiB for the negative geometry case — keeps a
        copy of the initrd it was handed, and emits a manifest whose /KERNEL.ELF
        digest is the new kernel; the real --finalize-packed-plan then runs.
        Nothing is built and no real disk image material is allocated.
        """
        script = subprocess.run(
            ["just", "--dry-run", "image-product", product],
            cwd=ROOT, capture_output=True, text=True, check=True,
        ).stderr
        tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        root = Path(tmp)
        if size_override is None and not drop_params:
            (root / "products").symlink_to(ROOT / "products", target_is_directory=True)
        else:
            # Temporary registry copy: a non-default size/params proves the INITRD
            # bytes come from the product manifest; dropping the section proves
            # empty params leave the rootfs untouched.
            shutil.copytree(ROOT / "products", root / "products")
            plan = root / "products" / product / "product.toml"
            text = plan.read_text(encoding="utf-8")
            if size_override is not None:
                text = text.replace("image_size_mib = 96", f"image_size_mib = {size_override}")
                text = text.replace("sched_slice_hz = 64", "sched_slice_hz = 100")
            if drop_params:
                text = re.sub(r"\n\[platform\.boot\.params\]\n(?:[^\[\n]+\n)*", "\n", text)
            plan.write_text(text, encoding="utf-8")
        (root / "profiles").symlink_to(ROOT / "profiles", target_is_directory=True)
        tools = root / "tools"
        tools.mkdir()
        for name in ("berry_assemble.py", "mkcpio.py", "mkapp.py", "cpio_filter.py", "imgledger.py",
                     "verify-product-image.py", "mkimage.py", "mkfat.py", "boards", "abi.toml",
                     "rootfs-manifest.toml"):
            (tools / name).symlink_to(ROOT / "tools" / name)
        (tools / "paths.sh").write_text('printf "%s\\n" kernel.elf\n', encoding="ascii")
        (root / "kernel.elf").write_bytes(b"previous kernel")
        # mkimage sources as the recipe sees them ({{BOOT_EFI}} / {{BOOT_DIR}}/hello.txt).
        for boot_file, body in ((root / "bootloader/berryboot/out/BERRYBOOT.EFI", b"stub-efi"),
                                (root / "bootloader/berryboot/hello.txt", b"stub-hello")):
            boot_file.parent.mkdir(parents=True, exist_ok=True)
            boot_file.write_bytes(body)
        # --emit walks the whole base table for existence: stand in empty files
        # under user/ for every entry (no build tree, no bytes).
        base_entries, _ = load_manifest_full(str(ROOT / "tools" / "rootfs-manifest.toml"))
        for path in set(base_entries.values()) | {self.WATCH_BSH}:
            placeholder = root / "user" / path
            placeholder.parent.mkdir(parents=True, exist_ok=True)
            placeholder.touch()
        fixture = b"not-a-cpio-archive" if corrupt_rootfs else build_archive([(b"bin/bsh", b"stub-bsh")])
        (root / "fixture.cpio").write_bytes(fixture)
        bindir = root / "bin"
        bindir.mkdir()

        def executable(path, body):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(body, encoding="utf-8")
            path.chmod(0o700)

        executable(bindir / "just", f'''#!/bin/sh
set -eu
case "$*" in
  'build build-boot')
    cp out/products/{product}/.plan.*/resolved-plan.json before.json
    printf 'new packed kernel' > kernel.elf ;;
  {rootfs_recipe}) cp fixture.cpio {initrd} ;;
  *) exit 42 ;;
esac
''')
        executable(bindir / "rustc", '#!/bin/sh\nprintf "host: fixture-host\\n"\n')
        executable(bindir / "cargo", '#!/bin/sh\nexit 0\n')
        # mkimage sentinel: the real Python mkimage builds a real FAT image from
        # the sources it was handed (so imgledger/sources verification is real),
        # then the optional mutations simulate a short disk or a tampered ledger.
        executable(tools / "mkimage/cargo-target/fixture-host/release/mkimage", f'''#!/usr/bin/env python3
import os, re, shutil, subprocess, sys
from pathlib import Path
image = Path(sys.argv[1])
args = dict(zip(sys.argv[2::2], sys.argv[3::2]))
Path("packed-args").write_text(args["--initrd"] + " " + args["--size-mib"])
shutil.copyfile(args["--initrd"], "packed-initrd.cpio")
rc = subprocess.run([sys.executable, "-B", {str(ROOT / "tools" / "mkimage.py")!r}, *sys.argv[1:]]).returncode
if rc != 0:
    sys.exit(rc)
if os.environ.get("SHORT_IMAGE"):
    with image.open("r+b") as f:
        f.truncate(1024)
if os.environ.get("TAMPER_MANIFEST"):
    ledger = image.with_name(args["--manifest-name"])
    text = ledger.read_text()
    hit = re.search(r"sha256=([0-9a-f])", text)
    ledger.write_text(text[:hit.start(1)] + ("1" if hit.group(1) == "0" else "0") + text[hit.end(1):])
''')
        env = os.environ | {"PATH": str(bindir) + os.pathsep + os.environ["PATH"],
                            "PYTHONDONTWRITEBYTECODE": "1"}
        if short_image:
            env["SHORT_IMAGE"] = "1"
        if tamper_manifest:
            env["TAMPER_MANIFEST"] = "1"
        if before_run is not None:
            before_run(root)
        run = subprocess.run(["sh", "-c", script], cwd=root, env=env,
                             capture_output=True, text=True, timeout=90)
        return root, run, root / "out/products" / product

    @staticmethod
    def _initrd_entries(path):
        return {name: body for name, _mode, body in _cpio_entries_typed(path.read_bytes())}

    def test_registered_headless_publishes_packed_kernel_measurement(self):
        product = "qemu-virt-headless"
        root, run, published = self._publish_mbr_product(
            product, "build-user-server-headless", "rootfs-server-headless.cpio")
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        before = json.loads((root / "before.json").read_text())
        result = json.loads((published / "resolved-plan.json").read_text())
        self.assertEqual((result["product"]["form"], result["tier"]["tier"], result["board"]["id"]),
                         ("server-headless", "t6", "qemu-virt"))
        size = result["storage"]["image_size_mib"]
        initrd_arg, size_arg = (root / "packed-args").read_text().split(" ")
        self.assertEqual(size_arg, str(size))
        self.assertEqual(os.path.basename(initrd_arg), "initrd.cpio", initrd_arg)
        # The real --emit serializer + real cpio_filter put the manifest params
        # into the INITRD actually handed to mkimage (schema=1, sorted keys, LF).
        entries = self._initrd_entries(root / "packed-initrd.cpio")
        self.assertEqual(entries[b"etc/boot-params.toml"],
                         b'schema = 1\nintent_default = "background"\nsched_slice_hz = 64\n')
        self.assertEqual(entries[b"bin/bsh"], b"stub-bsh", "injection must preserve the base archive")
        image = published / f"berryos-{product}.img"
        self.assertEqual(image.stat().st_size, (size + 16) * self.MIB, "legacy MBR geometry gate")
        with image.open("rb") as f:
            f.seek(510)
            self.assertEqual(f.read(2), b"\x55\xaa", "image must be a real MBR disk, not a stub blob")
        self.assertEqual(before["kernel"]["measured_sha"], hashlib.sha256(b"previous kernel").hexdigest())
        sha = hashlib.sha256(b"new packed kernel").hexdigest()
        self.assertIn(sha, (published / f"{product}.manifest.txt").read_text())
        self.assertEqual(result["kernel"]["measured_sha"], sha, "stale packed kernel digest")
        before["kernel"].update(measured=True, measured_sha=sha)
        self.assertEqual(result, before)
        self.assertEqual(sorted(p.name for p in published.iterdir()),
                         [f"berryos-{product}.img", f"{product}.manifest.txt", "resolved-plan.json"])

    def test_registered_watch_publishes_mbr_image_with_plan_geometry(self):
        product = "qemu-virt-watch"
        root, run, published = self._publish_mbr_product(
            product, "build-user-watch", "rootfs-watch.cpio", size_override=128)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        result = json.loads((published / "resolved-plan.json").read_text())
        self.assertEqual((result["product"]["form"], result["tier"]["tier"], result["board"]["id"]),
                         ("watch", "t1", "qemu-virt"))
        self.assertEqual(result["storage"]["image_size_mib"], 128)
        initrd_arg, size_arg = (root / "packed-args").read_text().split(" ")
        self.assertEqual(size_arg, "128")
        self.assertEqual(os.path.basename(initrd_arg), "initrd.cpio", initrd_arg)
        # The temporary manifest copy (sched 100) is what landed in
        # the INITRD: params are read from the product, never hard-coded.
        entries = self._initrd_entries(root / "packed-initrd.cpio")
        self.assertEqual(entries[b"etc/boot-params.toml"],
                         b'schema = 1\nintent_default = "background"\nsched_slice_hz = 100\n')
        image = published / f"berryos-{product}.img"
        self.assertEqual(image.stat().st_size, (128 + 16) * self.MIB)
        self.assertEqual(result["kernel"]["measured_sha"], hashlib.sha256(b"new packed kernel").hexdigest())
        self.assertEqual(sorted(p.name for p in published.iterdir()),
                         [f"berryos-{product}.img", f"{product}.manifest.txt", "resolved-plan.json"])
        self.assertFalse((published / "static-route.txt").exists(), "stale plan-only receipt must not survive")

    def test_empty_params_leave_rootfs_untouched(self):
        product = "qemu-virt-watch"
        root, run, published = self._publish_mbr_product(
            product, "build-user-watch", "rootfs-watch.cpio", drop_params=True)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        initrd_arg, _size = (root / "packed-args").read_text().split(" ")
        self.assertEqual(initrd_arg, "rootfs-watch.cpio", initrd_arg)
        self.assertNotIn(b"etc/boot-params.toml", self._initrd_entries(root / "packed-initrd.cpio"))
        self.assertEqual((root / "packed-initrd.cpio").read_bytes(), (root / "fixture.cpio").read_bytes())
        self.assertTrue((published / f"berryos-{product}.img").is_file())

    def test_registered_desktop_publishes_product_image_without_touching_global_disk(self):
        product = "qemu-virt-rich"
        # Bare `just image` exclusively owns the global disk; the desktop product
        # arm must publish into its own directory and leave it byte-identical.
        def plant_global_disk(root):
            (root / "out").mkdir(exist_ok=True)
            (root / "out/berryos.img").write_bytes(b"global disk sentinel")
            (root / "out/manifest.txt").write_bytes(b"global manifest sentinel")
        root, run, published = self._publish_mbr_product(
            product, "build-user", "rootfs.cpio", before_run=plant_global_disk)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        result = json.loads((published / "resolved-plan.json").read_text())
        self.assertEqual((result["product"]["form"], result["tier"]["tier"], result["board"]["id"]),
                         ("desktop", "t4", "qemu-virt"))
        size = result["storage"]["image_size_mib"]
        initrd_arg, size_arg = (root / "packed-args").read_text().split(" ")
        self.assertEqual((os.path.basename(initrd_arg), size_arg), ("initrd.cpio", str(size)))
        self.assertEqual(self._initrd_entries(root / "packed-initrd.cpio")[b"etc/boot-params.toml"],
                         b'schema = 1\nintent_default = "interactive"\nsched_slice_hz = 64\n')
        image = published / f"berryos-{product}.img"
        self.assertEqual(image.stat().st_size, (size + 16) * self.MIB)
        self.assertEqual(result["kernel"]["measured_sha"], hashlib.sha256(b"new packed kernel").hexdigest())
        self.assertEqual(sorted(p.name for p in published.iterdir()),
                         [f"berryos-{product}.img", f"{product}.manifest.txt", "resolved-plan.json"])
        self.assertEqual((root / "out/berryos.img").read_bytes(), b"global disk sentinel")
        self.assertEqual((root / "out/manifest.txt").read_bytes(), b"global manifest sentinel")

    def test_injection_or_geometry_failure_publishes_nothing(self):
        for kwargs, needle in ((dict(short_image=True), "镜像几何"),
                               (dict(corrupt_rootfs=True), "cpio"),
                               (dict(tamper_manifest=True), "imgledger")):
            with self.subTest(**kwargs):
                product = "qemu-virt-watch"
                root, run, published = self._publish_mbr_product(
                    product, "build-user-watch", "rootfs-watch.cpio", **kwargs)
                self.assertNotEqual(run.returncode, 0)
                self.assertIn(needle, run.stdout + run.stderr)
                self.assertEqual([p.name for p in published.iterdir()], [],
                                 "nothing may be published when injection or geometry fails")
                self.assertEqual(list(published.glob(".plan.*")), [], "temporary plan dir must be cleaned")

if __name__ == "__main__":
    unittest.main()
