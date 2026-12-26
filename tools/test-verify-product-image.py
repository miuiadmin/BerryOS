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

# tools/verify-product-image.py X86_KERNEL_ELF_MAX (= EFI loader SCRATCH_SIZE).
OVERSIZE = 2 * 1024 * 1024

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
                     "rootfs-manifest.toml", "rootfs_variant.py"):
            (tools / name).symlink_to(TOOLS / name)
        base_entries, _ = load_manifest_full(str(TOOLS / "rootfs-manifest.toml"))
        # The five-form contract (product.services.forbidden) is enforced on the
        # assembly closure: a watch fixture must not carry the forbidden launcher.
        import tomllib
        forbidden = set(tomllib.loads((ROOT / "products" / PRODUCT / "product.toml").read_text(encoding="utf-8"))
                        ["product"]["services"]["forbidden"])
        for path in (set(base_entries.values()) - forbidden) | {"cargo-target/watch/aarch64-unknown-linux-musl/release/bsh"}:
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
        self.plan.write_text(json.dumps({"product": {"form": "watch"}, "platform": {"arch": "aarch64"},
                                         "storage": {"image_size_mib": 48}}))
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
        self.plan.write_text(json.dumps({"product": {"form": "tablet"}, "platform": {"arch": "aarch64"},
                                         "storage": {"image_size_mib": 48}}))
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


class X86GptRederiveTest(unittest.TestCase):
    """x86_64 GPT 产品盘复核：真 Rust mkimage 产 (size+17MiB) 三件盘，rederive/sources
    按 plan/参数架构分流；几何、盘内篡改、源件漂移、缺 --rootfs、ARM 条目集误用全拒。"""

    @classmethod
    def setUpClass(cls):
        host = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
        host = next(l[len("host: "):] for l in host.splitlines() if l.startswith("host: "))
        target = ROOT / "tools/mkimage/cargo-target"
        cls.mkimage = target / host / "release/mkimage"
        if not cls.mkimage.is_file():
            subprocess.run(["cargo", "build", "--release", "--manifest-path", str(ROOT / "tools/mkimage/Cargo.toml"),
                            "--target", host, "--target-dir", str(target)], cwd=ROOT, check=True, capture_output=True)

    def setUp(self):
        tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        self.root = Path(tmp)
        self.src = self.root / "src"
        self.src.mkdir()
        self.efi, self.kernel, self.rootfs = (self.src / n for n in ("bootx64.efi", "berry-x86", "rootfs.cpio"))
        self.efi.write_bytes(b"stub-bootx64-efi")
        self.kernel.write_bytes(b"stub-x86-kernel")
        self.rootfs.write_bytes(build_archive([(b"bin/bsh", b"stub-bsh")]))
        self.product_dir = self.root / "out/products/x86-headless"
        self.product_dir.mkdir(parents=True)
        self.image = self.product_dir / "berryos-x86-headless.img"
        self.manifest = self.product_dir / "x86-headless.manifest.txt"
        self.plan_toml = self.root / "products/x86-headless/product.toml"
        self.plan_toml.parent.mkdir(parents=True)
        shutil.copyfile(ROOT / "products/x86-headless/product.toml", self.plan_toml)
        self.plan = self.product_dir / "resolved-plan.json"
        self.plan.write_text(json.dumps({"product": {"form": "server-headless"}, "platform": {"arch": "x86_64"},
                                         "storage": {"image_size_mib": 48}}))
        run = subprocess.run([str(self.mkimage), str(self.image), "--arch", "x86_64", "--gpt",
                              "--efi", str(self.efi), "--kernel", str(self.kernel), "--rootfs", str(self.rootfs),
                              "--size-mib", "48", "--manifest-name", self.manifest.name],
                             cwd=ROOT, text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(self.image.stat().st_size, 65 * MIB, "GPT geometry = 48+16+1 MiB")

    @staticmethod
    def _flip(image, payload):
        at = image.find(payload)
        assert at > 0, "ROOTFS.CPI bytes must be inside the image"
        return image[:at + 64] + bytes([image[at + 64] ^ 0xFF]) + image[at + 65:]

    def rederive(self, *extra):
        args = [sys.executable, "-B", str(TOOL), "rederive", "--product-dir", str(self.product_dir),
                "--product-toml", str(self.plan_toml), "--efi", str(self.efi), "--kernel", str(self.kernel)]
        return subprocess.run(args + list(extra), cwd=self.root, env=ENV, text=True, capture_output=True)

    def sources(self, *extra):
        return subprocess.run([sys.executable, "-B", str(TOOL), "sources", str(self.manifest), *extra],
                              cwd=self.root, env=ENV, text=True, capture_output=True)

    def test_local_editions_inspects_the_x86_pure_shell_disk(self):
        """The release-set inspector (tools/local_editions.py) reads the product disk:
        EFI machine, kernel machine, executable bin/bsh, manifest rows bound to
        archive entries and the version stamp inside ROOTFS.CPI."""
        sys.path.insert(0, str(TOOLS))
        from local_editions import inspect
        from mkcpio import build_archive_with_modes
        version = "0.2.1-beta.99"
        elf = bytearray(64)
        elf[:4] = b"\x7fELF"
        elf[4] = 2  # ELFCLASS64
        elf[5] = 1  # ELFDATA2LSB
        elf[6] = 1  # EI_VERSION
        elf[18:20] = (62).to_bytes(2, "little")  # EM_X86_64
        pe = bytearray(158)
        pe[:2] = b"MZ"
        pe[60:64] = (64).to_bytes(4, "little")
        pe[64:68] = b"PE\0\0"
        pe[68:70] = (0x8664).to_bytes(2, "little")
        pe[84:86] = (70).to_bytes(2, "little")
        pe[88:90] = b"\x0b\x02"
        pe[156:158] = (10).to_bytes(2, "little")
        self.efi.write_bytes(bytes(pe))
        self.kernel.write_bytes(bytes(elf))
        manifest = b"true 347088 812920 8129b8 8129c1 8129cc\nwc 351064 2812eb0 2812f48 2812f51 2812f5c\n"

        def archive(stamp: bytes, rows: bytes = manifest) -> bytes:
            return build_archive_with_modes([
                (b".berryver", stamp, 0o100644),
                (b"bin/bsh", b"stub-bsh", 0o100755),
                (b"bin/true", b"stub-true", 0o100755),
                (b"bin/wc", b"stub-wc", 0o100755),
                (b"etc/x86-exec.manifest", rows, 0o100644),
            ])

        def rebuild(blob: bytes) -> None:
            self.rootfs.write_bytes(blob)
            run = subprocess.run([str(self.mkimage), str(self.image), "--arch", "x86_64", "--gpt",
                                  "--efi", str(self.efi), "--kernel", str(self.kernel), "--rootfs", str(self.rootfs),
                                  "--size-mib", "48", "--manifest-name", self.manifest.name],
                                 cwd=ROOT, text=True, capture_output=True)
            self.assertEqual(run.returncode, 0, run.stderr)

        good = b"0123456789ab-dirty|level 1|v" + version.encode()
        rebuild(archive(good))
        files = inspect(self.image, "x86-headless", version)
        self.assertEqual(set(files), {"/EFI/BOOT/BOOTX64.EFI", "/KERNEL.ELF", "/ROOTFS.CPI"})
        with self.assertRaisesRegex(ValueError, "stale x86 pure-Shell"):
            inspect(self.image, "x86-headless", "0.2.1-beta.98")
        rebuild(archive(good, manifest + b"seq 1 2 3 4 5\n"))  # row without an archive entry
        with self.assertRaisesRegex(ValueError, "manifest rows"):
            inspect(self.image, "x86-headless", version)
        rebuild(archive(good).replace(b"bin/bsh\0", b"bin/bsx\0", 1))
        with self.assertRaisesRegex(ValueError, "bin/bsh"):
            inspect(self.image, "x86-headless", version)

    def test_untouched_x86_disk_passes(self):
        run = self.rederive("--rootfs", str(self.rootfs))
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        self.assertIn("arch=x86_64 几何 48+17MiB", run.stdout)
        self.assertNotIn("boot-params", run.stdout, "x86 disk never derives params")
        ok = self.sources("--arch", "x86_64", "--efi", str(self.efi), "--kernel", str(self.kernel),
                          "--rootfs", str(self.rootfs))
        self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)

    def test_rejections(self):
        base = self.image.read_bytes()
        cases = {
            "几何": lambda: self.image.write_bytes(base[:-MIB]),
            "源件": lambda: self.kernel.write_bytes(b"rebuilt x86 kernel"),
            # KERNEL.ELF larger than the EFI loader scratch can never boot.
            "暂存帽": lambda: self.kernel.write_bytes(b"\0" * (OVERSIZE + 1)),
            # 篡改盘内 ROOTFS.CPI 的一个数据字节（FAT 数据区，非 keymeta/空闲区）。
            "盘内": lambda: self.image.write_bytes(self._flip(base, self.rootfs.read_bytes())),
        }
        for needle, mutate in cases.items():
            with self.subTest(needle=needle):
                mutate()
                run = self.rederive("--rootfs", str(self.rootfs))
                self.assertEqual(run.returncode, 1, run.stdout + run.stderr)
                self.assertIn(needle, run.stdout + run.stderr)
                self.image.write_bytes(base)
                self.kernel.write_bytes(b"stub-x86-kernel")
        oversize = self.sources("--arch", "x86_64", "--efi", str(self.efi),
                                "--kernel", str(self.kernel), "--rootfs", str(self.rootfs))
        self.assertEqual(oversize.returncode, 0, oversize.stdout + oversize.stderr)
        self.kernel.write_bytes(b"\0" * (OVERSIZE + 1))
        oversize = self.sources("--arch", "x86_64", "--efi", str(self.efi),
                                "--kernel", str(self.kernel), "--rootfs", str(self.rootfs))
        self.assertEqual(oversize.returncode, 1, "sources must refuse an oversize KERNEL.ELF")
        self.assertIn("暂存帽", oversize.stdout + oversize.stderr)
        # A compact file whose LOAD segment spills past 2 MiB is just as unbootable.
        import struct
        elf = bytearray(64 + 56)
        elf[:4] = b"\x7fELF"
        elf[4] = 2
        struct.pack_into("<Q", elf, 0x20, 64)
        struct.pack_into("<HH", elf, 0x36, 56, 1)
        # Linked at 64 MiB (arch/x86_64/link-x86.ld) with a 4 MiB LOAD span limit.
        struct.pack_into("<IIQQQQQQ", elf, 64, 1, 0, 0, 0, 0x4000000, 0, 0x400001, 0x1000)
        self.kernel.write_bytes(bytes(elf))
        spill = self.sources("--arch", "x86_64", "--efi", str(self.efi),
                             "--kernel", str(self.kernel), "--rootfs", str(self.rootfs))
        self.assertEqual(spill.returncode, 1, "sources must refuse a kernel spanning past 68 MiB")
        self.assertIn("跨度", spill.stdout + spill.stderr)
        struct.pack_into("<IIQQQQQQ", elf, 64, 1, 0, 0, 0, 0x100000, 0, 0x1000, 0x1000)
        self.kernel.write_bytes(bytes(elf))
        elsewhere = self.sources("--arch", "x86_64", "--efi", str(self.efi),
                                 "--kernel", str(self.kernel), "--rootfs", str(self.rootfs))
        self.assertEqual(elsewhere.returncode, 1, "sources must refuse a kernel linked off 64 MiB")
        self.assertIn("链接基址", elsewhere.stdout + elsewhere.stderr)
        self.kernel.write_bytes(b"stub-x86-kernel")
        # ROOTFS.CPI larger than the EFI loader archive cap can never boot.
        self.rootfs.write_bytes(b"\0" * (2 * OVERSIZE + 1))
        big = self.sources("--arch", "x86_64", "--efi", str(self.efi),
                           "--kernel", str(self.kernel), "--rootfs", str(self.rootfs))
        self.assertEqual(big.returncode, 1, "sources must refuse an oversize ROOTFS.CPI")
        self.assertIn("归档帽", big.stdout + big.stderr)
        self.rootfs.write_bytes(build_archive([(b"bin/bsh", b"stub-bsh")]))
        missing = self.rederive()
        self.assertEqual(missing.returncode, 2 if "须 --rootfs" in missing.stdout else 1, missing.stdout + missing.stderr)
        arm = self.sources("--efi", str(self.efi), "--hello", str(self.efi), "--kernel", str(self.kernel),
                           "--initrd", str(self.rootfs))
        self.assertEqual(arm.returncode, 1, "ARM entry set must not accept an x86 ledger")
        mixed = self.sources("--arch", "x86_64", "--efi", str(self.efi), "--kernel", str(self.kernel),
                             "--rootfs", str(self.rootfs), "--hello", str(self.efi))
        self.assertEqual(mixed.returncode, 2, "x86 sources must reject ARM inputs as usage error")


if __name__ == "__main__":
    unittest.main()
