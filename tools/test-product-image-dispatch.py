#!/usr/bin/env python3
"""Run the real image-product routing with a fixture plan and a build sentinel."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]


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
            "pc": "image 128", "desktop": "image 128",
            "phone": None, "tablet": None, "watch": None,
            "phablet": None,
        }
        # plan-only 形态 → static-route.txt 的 (rootfs_variant, build_recipe)；
        # 仅 watch 有现役 rootfs 变体，phone/tablet 固定 none。
        plan_only = {"watch": ("watch", "build-user-watch"), "phone": ("none", "none"), "tablet": ("none", "none")}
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
    printf '{"product":{"form":"%s"},"storage":{"image_size_mib":%s}}\n' "$FIXTURE_FORM" "${FIXTURE_SIZE:-96}" \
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
                        "FIXTURE_FORM": form, "FIXTURE_SIZE": "128" if form in {"pc", "desktop"} else "96",
                        "TRACE": str(trace), "REAL_PYTHON": sys.executable,
                        "PYTHONDONTWRITEBYTECODE": "1",
                    }
                    run = subprocess.run(["sh", "-c", script], cwd=root, env=env, text=True, capture_output=True)
                    if form in plan_only:
                        variant, recipe = plan_only[form]
                        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
                        self.assertEqual((published / "static-route.txt").read_text(),
                                         "schema=berry.image-product-route.v1\n"
                                         f"form={form}\n"
                                         f"rootfs_variant={variant}\n"
                                         f"build_recipe={recipe}\n"
                                         "artifact_state=NOT_BUILT\n")
                        self.assertTrue((published / "resolved-plan.json").is_file())
                        self.assertFalse(list(published.glob("*.img")))
                        self.assertFalse(trace.exists(), "plan-only routes must not invoke build recipes")
                        self.assertEqual(list(published.glob(".plan.*")), [], "temporary plan dir must be cleaned")
                        if form == "watch":
                            self.assertIn("bin/bsh", (published / "watch-rootfs.list").read_text())
                        else:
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
        self.assertIn('just image "$SIZE"', image_product)
        self.assertIn("watch|phone|tablet)", image_product)
        self.assertIn("artifact_state=NOT_BUILT", image_product)
        seen = set()
        for path in sorted((ROOT / "products").glob("*/product.toml")):
            form, storage = _product_storage(path)
            seen.add(form)
            self.assertEqual(storage["rootfs_split_mib"], 32, path)
            if form in {"desktop", "server-headless"}:
                self.assertGreaterEqual(storage["image_size_mib"], 48, path)
                self.assertLessEqual(storage["image_size_mib"], 1024, path)
            if form == "desktop":
                self.assertIn('just image "$SIZE"', image_product)
            elif form == "server-headless":
                self.assertIn('--size-mib "$SIZE"', image_product)
            else:
                self.assertIn(form, {"phone", "tablet", "watch"})
        self.assertEqual(seen, {"server-headless", "desktop", "phone", "tablet", "watch"})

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

    def test_registered_headless_publishes_packed_kernel_measurement(self):
        product = "qemu-virt-headless"
        script = subprocess.run(
            ["just", "--dry-run", "image-product", product],
            cwd=ROOT, capture_output=True, text=True, check=True,
        ).stderr
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("products", "profiles"):
                (root / name).symlink_to(ROOT / name, target_is_directory=True)
            tools = root / "tools"
            tools.mkdir()
            for name in ("berry_assemble.py", "mkcpio.py", "imgledger.py", "boards"):
                (tools / name).symlink_to(ROOT / "tools" / name)
            (tools / "paths.sh").write_text('printf "%s\\n" kernel.elf\n', encoding="ascii")
            old, new = b"previous kernel", b"new packed kernel"
            (root / "kernel.elf").write_bytes(old)
            bindir = root / "bin"
            bindir.mkdir()

            def executable(path, body):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(body, encoding="utf-8")
                path.chmod(0o700)

            executable(bindir / "just", r'''#!/bin/sh
set -eu
case "$*" in
  'build build-boot')
    cp out/products/qemu-virt-headless/.plan.*/resolved-plan.json before.json
    printf 'new packed kernel' > kernel.elf ;;
  build-user-server-headless) touch rootfs-server-headless.cpio ;;
  *) exit 42 ;;
esac
''')
            executable(bindir / "rustc", '#!/bin/sh\nprintf "host: fixture-host\\n"\n')
            executable(bindir / "cargo", '#!/bin/sh\nexit 0\n')
            executable(tools / "mkimage/cargo-target/fixture-host/release/mkimage", r'''#!/usr/bin/env python3
import hashlib
from pathlib import Path
import sys
image = Path(sys.argv[1])
args = dict(zip(sys.argv[2::2], sys.argv[3::2]))
assert args["--initrd"] == "rootfs-server-headless.cpio"
Path("packed-size").write_text(args["--size-mib"])
image.write_bytes(Path(args["--kernel"]).read_bytes())
sha = hashlib.sha256(image.read_bytes()).hexdigest()
image.with_name(args["--manifest-name"]).write_text(f"item path=/KERNEL.ELF sha256={sha}\n")
''')
            env = os.environ | {"PATH": str(bindir) + os.pathsep + os.environ["PATH"],
                                "PYTHONDONTWRITEBYTECODE": "1"}
            run = subprocess.run(["sh", "-c", script], cwd=root, env=env,
                                 capture_output=True, text=True, timeout=40)
            self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
            published = root / "out/products" / product
            before = json.loads((root / "before.json").read_text())
            result = json.loads((published / "resolved-plan.json").read_text())
            self.assertEqual((result["product"]["form"], result["tier"]["tier"], result["board"]["id"]),
                             ("server-headless", "t6", "qemu-virt"))
            size = (root / "packed-size").read_text()
            self.assertEqual(int(size), result["storage"]["image_size_mib"])
            self.assertEqual(before["kernel"]["measured_sha"], hashlib.sha256(old).hexdigest())
            self.assertEqual((published / f"berryos-{product}.img").read_bytes(), new)
            sha = hashlib.sha256(new).hexdigest()
            self.assertIn(sha, (published / f"{product}.manifest.txt").read_text())
            self.assertEqual(result["kernel"]["measured_sha"], sha, "stale packed kernel digest")
            before["kernel"].update(measured=True, measured_sha=sha)
            self.assertEqual(result, before)
            self.assertEqual(sorted(p.name for p in published.iterdir()),
                             [f"berryos-{product}.img", f"{product}.manifest.txt", "resolved-plan.json"])


if __name__ == "__main__":
    unittest.main()
