#!/usr/bin/env python3
"""Exercise verify-product-image.py against a real (tiny) FAT product image.

Zero builds, zero QEMU: the Python mkimage packs a 48MiB plan-size image from
stand-in sources, the real --emit serializer + cpio_filter derive the INITRD,
and rederive/sources must accept the untouched fixture and reject every
mutation (geometry, ledger, disk content, kernel/EFI/hello/rootfs/params drift,
plan-only form, missing pieces, usage).
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "tools"
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))
from mkcpio import build_archive, load_manifest_full  # noqa: E402

TOOL = TOOLS / "verify-product-image.py"
PRODUCT = "qemu-virt-watch"
MIB = 1024 * 1024
ENV = os.environ | {"PYTHONDONTWRITEBYTECODE": "1"}


class VerifyProductImageTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        self.root = Path(tmp)
        shutil.copytree(ROOT / "products", self.root / "products")
        (self.root / "profiles").symlink_to(ROOT / "profiles", target_is_directory=True)
        tools = self.root / "tools"
        tools.mkdir()
        for name in ("berry_assemble.py", "mkcpio.py", "mkapp.py", "cpio_filter.py", "imgledger.py",
                     "verify-product-image.py", "mkimage.py", "mkfat.py", "boards", "abi.toml",
                     "rootfs-manifest.toml"):
            (tools / name).symlink_to(TOOLS / name)
        base_entries, _ = load_manifest_full(str(TOOLS / "rootfs-manifest.toml"))
        for path in set(base_entries.values()) | {"cargo-target/watch/aarch64-unknown-linux-musl/release/bsh"}:
            placeholder = self.root / "user" / path
            placeholder.parent.mkdir(parents=True, exist_ok=True)
            placeholder.touch()
        self.efi = self.root / "bootloader/berryboot/out/BERRYBOOT.EFI"
        self.hello = self.root / "bootloader/berryboot/hello.txt"
        self.kernel = self.root / "kernel.elf"
        self.rootfs = self.root / "rootfs-watch.cpio"
        self.plan_toml = self.root / "products" / PRODUCT / "product.toml"
        self.product_dir = self.root / "out/products" / PRODUCT
        self.product_dir.mkdir(parents=True)
        self.image = self.product_dir / f"berryos-{PRODUCT}.img"
        self.manifest = self.product_dir / f"{PRODUCT}.manifest.txt"
        self.plan = self.product_dir / "resolved-plan.json"
        self.efi.parent.mkdir(parents=True)
        self.efi.write_bytes(b"stub-efi")
        self.hello.write_bytes(b"stub-hello")
        self.kernel.write_bytes(b"stub-kernel")
        self.rootfs.write_bytes(build_archive([(b"bin/bsh", b"stub-bsh")]))
        self.plan.write_text(json.dumps({"product": {"form": "watch"}, "storage": {"image_size_mib": 48}}))
        self.originals = {}
        self.build_product_image()

    # ---- fixture -------------------------------------------------------------
    def derive(self):
        scratch = self.root / "scratch"
        shutil.rmtree(scratch, ignore_errors=True)
        emit = scratch / "emit"
        run = subprocess.run([sys.executable, "-B", "tools/berry_assemble.py", "--emit",
                              str(self.plan_toml), "--out-dir", str(emit)],
                             cwd=self.root, env=ENV, text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        initrd = self.rootfs
        if (emit / "etc/boot-params.toml").is_file():
            initrd = scratch / "initrd.cpio"
            subprocess.run([sys.executable, "-B", "tools/cpio_filter.py", str(self.rootfs), str(initrd),
                            "--add", f"etc/boot-params.toml={emit / 'etc/boot-params.toml'}"],
                           cwd=self.root, env=ENV, check=True, capture_output=True)
        return initrd

    def build_product_image(self):
        initrd = self.derive()
        run = subprocess.run([sys.executable, "-B", "tools/mkimage.py", str(self.image),
                              "--efi", str(self.efi), "--hello", str(self.hello), "--kernel", str(self.kernel),
                              "--initrd", str(initrd), "--size-mib", "48",
                              "--manifest-name", self.manifest.name],
                             cwd=self.root, env=ENV, text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        for path in (self.image, self.manifest, self.plan, self.kernel, self.efi, self.hello, self.rootfs,
                     self.plan_toml):
            self.originals[path] = path.read_bytes()

    def restore(self):
        for path, body in self.originals.items():
            path.write_bytes(body)

    def rederive(self):
        return subprocess.run([sys.executable, "-B", str(TOOL), "rederive",
                               "--product-dir", str(self.product_dir), "--product-toml", str(self.plan_toml),
                               "--efi", str(self.efi), "--hello", str(self.hello), "--kernel", str(self.kernel)],
                              cwd=self.root, env=ENV, text=True, capture_output=True)

    def assert_rejected(self, needle):
        run = self.rederive()
        self.assertEqual(run.returncode, 1, run.stdout + run.stderr)
        self.assertIn(needle, run.stdout + run.stderr)
        self.restore()

    # ---- tests ---------------------------------------------------------------
    def test_untouched_product_passes(self):
        run = self.rederive()
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        self.assertIn("verify-product-image: ok", run.stdout)
        self.assertIn("etc/boot-params.toml", run.stdout, "params must be part of the derived initrd")
        self.assertEqual(self.image.stat().st_size, 64 * MIB)
        self.assertEqual(self.image.read_bytes(), self.originals[self.image], "verify must not rewrite the disk")

    def test_source_drift_marks_disk_stale(self):
        self.kernel.write_bytes(b"rebuilt kernel")
        self.assert_rejected("/KERNEL.ELF")
        self.efi.write_bytes(b"rebuilt efi")
        self.assert_rejected("/EFI/BOOT/BOOTAA64.EFI")
        self.hello.write_bytes(b"rebuilt hello")
        self.assert_rejected("/HELLO.TXT")
        self.rootfs.write_bytes(build_archive([(b"bin/bsh", b"other-bsh")]))
        self.assert_rejected("/INITRD.BIN")
        # A changed product manifest (params) must change the derived INITRD.
        self.plan_toml.write_text(self.plan_toml.read_text().replace("sched_slice_hz = 64", "sched_slice_hz = 100"))
        self.assert_rejected("/INITRD.BIN")

    def test_content_and_geometry_tampering_rejected(self):
        with self.image.open("r+b") as f:
            f.seek(1024 * 1024)
            f.write(b"\xff" * 4096)
        self.assert_rejected("盘内四件")
        manifest_text = self.manifest.read_text()
        self.manifest.write_text("\n".join(l for l in manifest_text.splitlines() if "/HELLO.TXT" not in l))
        self.assert_rejected("盘内四件")
        with self.image.open("r+b") as f:
            f.truncate(1024)
        self.assert_rejected("几何")

    def test_plan_only_or_missing_product_rejected(self):
        self.plan.write_text(json.dumps({"product": {"form": "tablet"}, "storage": {"image_size_mib": 48}}))
        self.assert_rejected("plan-only")
        self.image.unlink()
        self.assert_rejected("缺件")
        self.rootfs.unlink()
        run = self.rederive()
        self.assertEqual(run.returncode, 1)
        self.assertIn("源件缺席", run.stdout)
        self.restore()

    def test_sources_subcommand(self):
        initrd = self.derive()
        base = [sys.executable, "-B", str(TOOL), "sources", str(self.manifest), "--efi", str(self.efi),
                "--hello", str(self.hello), "--kernel", str(self.kernel), "--initrd", str(initrd)]
        ok = subprocess.run(base, cwd=self.root, env=ENV, text=True, capture_output=True)
        self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)
        # The base rootfs is not the derived initrd: must be rejected.
        stale = subprocess.run(base[:-1] + [str(self.rootfs)], cwd=self.root, env=ENV, text=True, capture_output=True)
        self.assertEqual(stale.returncode, 1)
        self.assertIn("/INITRD.BIN", stale.stdout)
        missing = subprocess.run(base[:-1] + [str(self.root / "absent.cpio")], cwd=self.root, env=ENV,
                                 text=True, capture_output=True)
        self.assertEqual(missing.returncode, 1)
        self.assertIn("源件缺席", missing.stdout)
        usage = subprocess.run([sys.executable, "-B", str(TOOL), "rederive", "--product-dir", "x"],
                               cwd=self.root, env=ENV, text=True, capture_output=True)
        self.assertEqual(usage.returncode, 2)

    def test_recipe_wiring(self):
        justfile = (ROOT / "justfile").read_text(encoding="utf-8")
        pack = justfile[justfile.index("pack_mbr_product() {"):justfile.index("\n    case \"$ARCH:$ROUTE\" in")]
        verify_at = pack.index('tools/imgledger.py verify "$img"')
        sources_at = pack.index("tools/verify-product-image.py sources")
        finalize_at = pack.index("--finalize-packed-plan")
        self.assertLess(verify_at, finalize_at)
        self.assertLess(sources_at, finalize_at)
        recipe = justfile[justfile.index("verify-product-image product:"):]
        recipe = recipe[:recipe.index("\n#")]
        self.assertIn("tools/verify-product-image.py rederive", recipe)
        self.assertNotIn("just image", recipe, "verify must never rebuild through the global disk recipe")
        self.assertIn("python3 tools/test-verify-product-image.py", justfile, "must be wired into just test-host")


if __name__ == "__main__":
    unittest.main()
