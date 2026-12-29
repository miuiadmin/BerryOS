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
            "phone": None, "tablet": None, "watch": "build-user-watch",
            "phablet": None,
        }
        # The unregistered fixture must stay plan-only even for a phone or
        # tablet. Only the two reference products on their own board build.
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
    printf '{"product":{"form":"%s","board":"%s"},"platform":{"arch":"%s"},"storage":{"image_size_mib":%s}}\n' "$FIXTURE_FORM" "${FIXTURE_BOARD:-other}" "${FIXTURE_ARCH:-aarch64}" "${FIXTURE_SIZE:-96}" \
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

            for form, product, board, arch, build in (
                ("phone", "qemu-virt-phone", "qemu-virt", "aarch64", True),
                ("tablet", "qemu-virt-tablet", "qemu-virt", "aarch64", True),
                ("phone", "qcom-sdm660-r11s-phone", "qcom-sdm660-r11s", "aarch64", False),
                ("phone", "qemu-virt-phone", "other", "aarch64", False),
                ("tablet", "qemu-virt-tablet", "qemu-virt", "x86_64", False),
                ("tablet", "qemu-virt-phone", "qemu-virt", "aarch64", False),
            ):
                with self.subTest(product=product, board=board, form=form, arch=arch):
                    trace.unlink(missing_ok=True)
                    script = subprocess.run(["just", "--dry-run", "image-product", product], cwd=ROOT,
                                            capture_output=True, text=True, check=True).stderr
                    run = subprocess.run(["sh", "-c", script], cwd=root, text=True, capture_output=True,
                                         env=env | {"FIXTURE_FORM": form, "FIXTURE_BOARD": board, "FIXTURE_ARCH": arch})
                    self.assertEqual(run.returncode, 42 if build else 0, run.stdout + run.stderr)
                    self.assertEqual(trace.read_text().strip() if trace.exists() else None,
                                     "build build-boot" if build else None)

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
        self.assertIn('--inject-product "$plan_dir/resolved-plan.json"', image_product)
        emit_at = image_product.index("--emit ")
        add_at = image_product.index("--inject-product ")
        self.assertLess(emit_at, add_at, "params must be emitted before injection")
        self.assertLess(add_at, image_product.index("release/mkimage"), "params must be injected before mkimage")
        self.assertIn("*:phone|*:tablet)", image_product)
        self.assertIn('pack_mbr_product "build-user-$ROUTE" "rootfs-$ROUTE.cpio"', image_product)
        self.assertIn("x86_64:server-headless)", image_product)
        # x86_64 产品盘实产臂：GPT 三件、size+17MiB 几何、三条 --entry 对账、sources --arch；
        # 绝不借 ARM MBR 臂的任何一件（--emit/boot-params/INITRD/BOOTAA64/pack_mbr_product）。
        from imgledger import X86_BOOT_ENTRIES
        x86_pack = image_product[image_product.index("pack_gpt_x86_product() {"):
                                 image_product.index('\n    case "$ARCH:$ROUTE" in')]
        self.assertIn("--arch x86_64 --gpt", x86_pack)
        self.assertIn("want=$(( (SIZE + 17) * 1024 * 1024 ))", x86_pack)
        self.assertIn('--manifest-name "$product.manifest.txt"', x86_pack)
        for entry in X86_BOOT_ENTRIES:
            self.assertIn(f"--entry {entry}", x86_pack)
        self.assertIn('sources "$plan_dir/$product.manifest.txt" --arch x86_64', x86_pack)
        self.assertIn("--features bsh-session,bsh-exec", x86_pack)
        self.assertIn("--features bsh-start", x86_pack)
        self.assertIn("--features berry-libc/x86-guest-input --features berry-sys/x86-guest-spawn --features x86-guest-exec", x86_pack)
        self.assertIn('"$audit/check-x86" "$bsh_elf" "$td/bsh.map" "$objdump" --guest-ramfs', x86_pack)
        # Manifest commands: xcoreutils bins at distinct image bases, maps beside the
        # ELFs, the archive manifest (no baked child metadata in the kernel), and the
        # identity fields baked from the same semver source as .berryver.
        self.assertIn("for name in true false sysinfo seq wc printenv; do", x86_pack)
        self.assertNotIn("xhello", x86_pack)
        self.assertIn("base=$((0x800000 + i * 0x800000))", x86_pack)
        self.assertIn('-C "link-arg=--image-base=$base"', x86_pack)
        self.assertIn('-C "link-arg=-Map=$td/$t/release/$name.map"', x86_pack)
        self.assertNotIn("BERRY_X86_CHILD_ELFS", x86_pack)
        self.assertIn('semver=$(python3 tools/mkcpio.py --print-semver)', x86_pack)
        self.assertIn('BERRYOS_VERSION="$semver"', x86_pack)
        self.assertIn("BERRYOS_BOARD=x86-uefi-virt BERRYOS_FORM=server-headless", x86_pack)
        self.assertIn("--manifest-path user/bins/xcoreutils/Cargo.toml", x86_pack)
        # Clock for the shell: bsh links the clock stubs, the kernel bakes and
        # serves them on the PIT tick source, and the audit pins all eight stubs.
        self.assertIn("--features x86-guest-clock", x86_pack)
        self.assertIn("--features bsh-session,bsh-exec,bsh-clock", x86_pack)
        self.assertIn('--guest-ramfs', x86_pack)
        # Archive view: bsh links the archive stubs, the kernel records every
        # archive entry at boot and serves LIST/READ, the audit pins ten stubs.
        self.assertIn("--features x86-guest-clock --features x86-guest-archive --features x86-guest-pipe \\\n          --features x86-guest-ramfs --features x86-guest-env --features x86-guest-blk", x86_pack)
        self.assertIn("--features bsh-session,bsh-exec,bsh-clock,bsh-archive,bsh-pipe,bsh-ramfs,bsh-env,bsh-blk", x86_pack)
        self.assertIn('--guest-ramfs', x86_pack)
        self.assertNotIn("--guest-clock'", x86_pack)
        self.assertIn('python3 tools/x86-exec-manifest.py "$td/x86-exec.manifest"', x86_pack)
        for name in ("true", "false", "sysinfo", "seq", "wc", "printenv"):
            self.assertIn(f'"{name}=$td/$t/release/{name}:$td/$t/release/{name}.map"', x86_pack)
        self.assertIn('"etc/x86-exec.manifest=$td/x86-exec.manifest"', x86_pack)
        self.assertIn('"bin/true=$td/$t/release/true" "bin/false=$td/$t/release/false" "bin/sysinfo=$td/$t/release/sysinfo"', x86_pack)
        self.assertIn('"bin/seq=$td/$t/release/seq" "bin/wc=$td/$t/release/wc" "bin/printenv=$td/$t/release/printenv"', x86_pack)
        # Startup profile and banner travel as read-only archive entries.
        self.assertIn('"etc/motd=products/x86-headless/motd" "etc/profile.bsh=$profile"', x86_pack)
        self.assertIn('profile="${X86_PROFILE:-products/x86-headless/profile.bsh}"', x86_pack)
        self.assertLess(x86_pack.index("x86-exec-manifest.py"), x86_pack.index("--features bsh-session,bsh-exec"))
        # -Map is outside cargo's fingerprint: the recipe must force a fresh link.
        self.assertIn("touch user/bins/bsh/src/main.rs", x86_pack)
        for forbidden in ("--emit", "boot-params", "INITRD", "BOOTAA64", "pack_mbr_product", "just image", "static-route"):
            self.assertNotIn(forbidden, x86_pack)
        self.assertNotIn("PLAN_ONLY", image_product, "x86-headless is no longer plan-only")
        smoke = justfile[justfile.index('smoke-x86-headless-product ovmf_code ovmf_vars data_disk="out/x86-headless-data.img":'):]
        smoke = smoke[:smoke.index("\n# ")]
        self.assertIn("tools/smoke-x86-headless-product.py", smoke)
        self.assertIn("--data-disk {{quote(data_disk)}}", smoke)
        self.assertIn("out/products/x86-headless/evidence", smoke)
        for name in ("true", "false", "sysinfo", "seq", "wc", "printenv"):
            self.assertIn(f"$td/x86_64-unknown-linux-musl/release/{name}.map", smoke)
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
                # x86 rootfs = .berryver + bin/bsh（bsh_start::pinned 白名单）：boot.params
                # 不得声明（ARM 臂的 --emit 注入在 x86 盘上会被归档拒载）。
                self.assertNotIn("params", doc["platform"]["boot"], path)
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

    @staticmethod
    def _x86_mkimage_binary():
        """x86 GPT 没有 Python oracle：测试桩直接 exec 真 Rust mkimage CLI。

        Build location = tools/mkimage/cargo-target（生产配方与 tools/mkimage/tests
        selftest.rs build_then_poll 同一位置——三条消费面共用一次编译，命中即免建）。"""
        host = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
        host = next(l[len("host: "):] for l in host.splitlines() if l.startswith("host: "))
        target = ROOT / "tools/mkimage/cargo-target"
        binary = target / host / "release/mkimage"
        if not binary.is_file():
            subprocess.run(["cargo", "build", "--release", "--manifest-path",
                            str(ROOT / "tools/mkimage/Cargo.toml"), "--target", host,
                            "--target-dir", str(target)], cwd=ROOT, check=True, capture_output=True)
        return binary

    def _publish_x86_product(self, size_mib=48, short_image=False, tamper_manifest=False,
                             stub_just=False):
        """Drive the real x86_64 arm of image-product with build sentinels.

        cargo/rustc are stubbed (the x86 artifacts are pre-placed in the fixture's
        cargo-target/x86-headless tree), but mkcpio, the Rust mkimage CLI (the
        production GPT encoder), imgledger, verify-product-image sources and
        --finalize-packed-plan are real, so geometry, the three-entry ledger and
        the packed kernel digest are checked against a real GPT/FAT32 image.
        """
        product = "x86-headless"
        script = subprocess.run(
            ["just", "--dry-run", "image-product", product],
            cwd=ROOT, capture_output=True, text=True, check=True,
        ).stderr
        self.assertIn("pack_gpt_x86_product\n", script)
        tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        root = Path(tmp)
        shutil.copytree(ROOT / "products", root / "products")
        plan_toml = root / "products" / product / "product.toml"
        plan_toml.write_text(plan_toml.read_text(encoding="utf-8").replace(
            "image_size_mib = 96", f"image_size_mib = {size_mib}"), encoding="utf-8")
        (root / "profiles").symlink_to(ROOT / "profiles", target_is_directory=True)
        # mkcpio anchors .berryver at its own tree: root Cargo.toml (system semver) and
        # the libc uname snapshot must resolve next to the symlinked tools/.
        for rel in ("Cargo.toml", "user/berry-libc/uname-release.txt"):
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            (root / rel).symlink_to(ROOT / rel)
        tools = root / "tools"
        tools.mkdir()
        for name in ("berry_assemble.py", "mkcpio.py", "mkapp.py", "imgledger.py",
                     "verify-product-image.py", "x86-exec-manifest.py", "boards", "abi.toml",
                     "rootfs-manifest.toml", "rootfs_variant.py"):
            (tools / name).symlink_to(ROOT / "tools" / name)
        # The kernel step runs `cd arch/x86_64 && cargo build` (cargo stubbed).
        (root / "arch/x86_64").mkdir(parents=True)
        # Pre-placed x86 build tree (normally produced by cargo in pack_gpt_x86_product).
        td = root / "cargo-target/x86-headless"
        artifacts = {
            td / "x86_64-unknown-linux-musl/release/bsh": b"stub-bsh-x86",
            td / "x86_64-unknown-none/release/berry-x86": b"stub-kernel-x86",
            td / "x86_64-unknown-uefi/release/berrydump-x86.efi": b"stub-efi-x86",
        }
        # Stand-in commands: real ELF64 headers (the archive manifest tool checks
        # e_entry against the map's _start) linked at 8+8i MiB, with stub addresses
        # the tool also reads from the map.
        import struct
        maps = {}
        for i, name in enumerate(("true", "false", "sysinfo", "seq", "wc", "printenv")):
            entry = 0x800000 + i * 0x800000 + 0x1000
            stubs = [entry + 0x100 + 0x10 * k for k in range(3)]
            elf = bytearray(4096)
            elf[:7] = b"\x7fELF\x02\x01\x01"
            struct.pack_into("<H", elf, 18, 62)
            struct.pack_into("<Q", elf, 24, entry)
            artifacts[td / f"x86_64-unknown-linux-musl/release/{name}"] = bytes(elf)
            rows = [f"{entry:x} 0 _start"] + [f"{a:x} 0 {n}" for a, n in zip(stubs, (
                "__berry_x86_process_exit", "__berry_x86_channel_send", "__berry_x86_channel_recv"))]
            maps[td / f"x86_64-unknown-linux-musl/release/{name}.map"] = "\n".join(rows) + "\n"
        for path, body in artifacts.items():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(body)
        for path, text in maps.items():
            path.write_text(text, encoding="utf-8")
        # The recipe touches each crate's source root to force a fresh link (-Map is
        # not fingerprinted) and later reads the children's link maps next to them.
        src = root / "user/bins/bsh/src/main.rs"
        src.parent.mkdir(parents=True, exist_ok=True)
        src.write_text("", encoding="utf-8")
        for name in ("true", "false", "sysinfo", "seq", "wc", "printenv"):
            src = root / f"user/bins/xcoreutils/src/bin/{name}.rs"
            src.parent.mkdir(parents=True, exist_ok=True)
            src.write_text("", encoding="utf-8")
        bindir = root / "bin"
        bindir.mkdir()
        sysroot = root / "sysroot"
        objdump = sysroot / "lib/rustlib/fixture-host/bin/llvm-objdump"
        objdump.parent.mkdir(parents=True)

        def executable(path, body):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(body, encoding="utf-8")
            path.chmod(0o700)

        executable(objdump, "#!/bin/sh\nexit 0\n")
        # rustc sentinel: answer the --print probes and materialise no-op binaries
        # for the check-x86 audit tools; never compile.
        executable(bindir / "rustc", f'''#!/usr/bin/env python3
import os, sys
a = sys.argv[1:]
if a[:1] == ["-vV"]:
    print("host: fixture-host"); sys.exit(0)
if "--print" in a:
    what = a[a.index("--print") + 1]
    print({{"host-tuple": "fixture-host", "sysroot": {str(sysroot)!r},
           "target-libdir": {str(sysroot / "lib")!r}}}[what]); sys.exit(0)
if "-o" in a:
    out = a[a.index("-o") + 1]
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "w") as fh:
        fh.write("#!/bin/sh\\nexit 0\\n")
    os.chmod(out, 0o700)
sys.exit(0)
''')
        executable(bindir / "cargo", "#!/bin/sh\nexit 0\n")
        executable(bindir / "just", '#!/bin/sh\nprintf "%s\\n" "$*" > "$TRACE"\nexit 42\n')
        mkimage = self._x86_mkimage_binary()
        # mkimage sentinel: the production Rust GPT encoder really builds the disk
        # (so imgledger/sources verification is real), then optional mutations
        # simulate a short disk or a tampered ledger.
        executable(tools / "mkimage/cargo-target/fixture-host/release/mkimage", f'''#!/usr/bin/env python3
import os, re, subprocess, sys
args = sys.argv[1:]
fixed = [os.path.abspath(args[0])]
i = 1
while i < len(args):
    if args[i] in ("--efi", "--kernel", "--rootfs") and i + 1 < len(args):
        fixed += [args[i], os.path.abspath(args[i + 1])]; i += 2
    else:
        fixed.append(args[i]); i += 1
with open("packed-args", "w") as fh:
    fh.write(" ".join(fixed[1:]) + "\\n")
rc = subprocess.run([{str(mkimage)!r}, fixed[0]] + fixed[1:], cwd={str(ROOT)!r}).returncode
if rc != 0:
    sys.exit(rc)
if os.environ.get("SHORT_IMAGE"):
    with open(fixed[0], "r+b") as fh:
        fh.truncate(1024)
if os.environ.get("TAMPER_MANIFEST"):
    ledger = os.path.join(os.path.dirname(fixed[0]), "x86-headless.manifest.txt")
    text = open(ledger).read()
    hit = re.search(r"sha256=([0-9a-f])", text)
    open(ledger, "w").write(text[:hit.start(1)] + ("1" if hit.group(1) == "0" else "0") + text[hit.end(1):])
''')
        env = os.environ | {"PATH": str(bindir) + os.pathsep + os.environ["PATH"],
                            "TRACE": str(root / "trace"), "PYTHONDONTWRITEBYTECODE": "1"}
        if short_image:
            env["SHORT_IMAGE"] = "1"
        if tamper_manifest:
            env["TAMPER_MANIFEST"] = "1"
        return root, env, ["sh", "-c", script], td, artifacts

    def test_x86_headless_publishes_gpt_product_disk(self):
        from imgledger import X86_BOOT_ENTRIES, image_mismatches
        root, env, cmd, td, artifacts = self._publish_x86_product()
        run = subprocess.run(cmd, cwd=root, env=env, text=True, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        published = root / "out/products/x86-headless"
        self.assertEqual(sorted(p.name for p in published.iterdir()),
                         ["berryos-x86-headless.img", "resolved-plan.json", "x86-headless.manifest.txt"])
        self.assertFalse((root / "trace").exists(), "x86 arm must not invoke any just build recipe")
        self.assertEqual(list(published.glob(".plan.*")), [], "temporary plan dir must be cleaned")
        image = published / "berryos-x86-headless.img"
        self.assertEqual(image.stat().st_size, (48 + 17) * self.MIB, "GPT geometry = size+17MiB")
        with image.open("rb") as fh:
            mbr = fh.read(512)
        self.assertEqual(mbr[510:512], b"\x55\xaa")
        self.assertEqual(mbr[450], 0xEE, "protective MBR partition type = GPT")
        manifest = (published / "x86-headless.manifest.txt").read_text(encoding="utf-8")
        self.assertEqual(image_mismatches(image, manifest, X86_BOOT_ENTRIES), [])
        self.assertIn("entries=03", manifest)
        for path in X86_BOOT_ENTRIES:
            self.assertIn(f"item path={path:<24} ", manifest)
        args = (root / "packed-args").read_text().split()
        self.assertIn("--arch", args)
        self.assertEqual(args[args.index("--arch") + 1], "x86_64")
        self.assertIn("--gpt", args)
        canon = lambda v: os.path.realpath(v)  # noqa: E731  macOS /private 前缀归一
        self.assertEqual(canon(args[args.index("--efi") + 1]), canon(td / "x86_64-unknown-uefi/release/berrydump-x86.efi"))
        self.assertEqual(canon(args[args.index("--kernel") + 1]), canon(td / "x86_64-unknown-none/release/berry-x86"))
        self.assertEqual(args[args.index("--size-mib") + 1], "48", "size comes from the product plan")
        self.assertNotIn("--hello", args)
        self.assertNotIn("--initrd", args)
        rootfs = args[args.index("--rootfs") + 1]
        self.assertTrue(rootfs.endswith("rootfs.cpio"))
        self.assertFalse((published / "static-route.txt").exists())
        # ROOTFS.CPI = .berryver + bin/bsh + the three manifest commands + the archive
        # manifest (kernel bsh-exec builds its window table from it; bin/* and the
        # manifest must be a closed set).
        from mkapp import _cpio_entries_typed
        from imgledger import fat_files
        archive = fat_files(image, ("/ROOTFS.CPI",))["/ROOTFS.CPI"]
        entries = {name.decode(): data for name, _, data in _cpio_entries_typed(archive)}
        self.assertEqual(set(entries), {".berryver", "bin/bsh", "bin/true", "bin/false", "bin/sysinfo",
                                        "bin/seq", "bin/wc", "bin/printenv", "etc/x86-exec.manifest", "etc/motd",
                                        "etc/profile.bsh"})
        self.assertEqual(entries["bin/sysinfo"], artifacts[td / "x86_64-unknown-linux-musl/release/sysinfo"])
        self.assertEqual(entries["bin/bsh"], b"stub-bsh-x86")
        # .berryver semver is the single identity source the recipe bakes into sysinfo.
        stamp = entries[".berryver"].decode()
        version = subprocess.run([sys.executable, "-B", "tools/mkcpio.py", "--print-semver"], cwd=ROOT,
                                 capture_output=True, text=True, check=True).stdout.strip()
        self.assertEqual(stamp, f"nogit|level {stamp.split('|')[1].split(' ')[1]}|v{version}")
        rows = [line.split(" ") for line in entries["etc/x86-exec.manifest"].decode().splitlines()]
        self.assertEqual([r[0] for r in rows], ["true", "false", "sysinfo", "seq", "wc", "printenv"])
        # Window i sits at 8 + 8*i MiB; the stand-in entry is base + 0x1000.
        self.assertEqual([int(r[2], 16) for r in rows], [0x801000, 0x1001000, 0x1801000, 0x2001000, 0x2801000, 0x3001000])
        self.assertEqual([int(r[1]) for r in rows], [4096] * 6)
        plan = json.loads((published / "resolved-plan.json").read_text(encoding="utf-8"))
        self.assertEqual(plan["platform"]["arch"], "x86_64")
        self.assertTrue(plan["kernel"]["measured"])
        self.assertEqual(plan["kernel"]["measured_sha"], hashlib.sha256(artifacts[
            next(k for k in artifacts if k.name == "berry-x86")]).hexdigest(),
            "packed kernel digest = the x86 kernel actually packed")
        # The published rootfs source archive is exactly what mkimage consumed (kept for rederive).
        published_rootfs = root / "out/rootfs-x86-headless.cpio"
        self.assertTrue(published_rootfs.is_file())

    def test_x86_headless_geometry_or_ledger_failure_publishes_nothing(self):
        for kwargs, needle in ((dict(short_image=True), "几何"), (dict(tamper_manifest=True), "账本不是这份镜像的账本")):
            with self.subTest(**kwargs):
                root, env, cmd, td, artifacts = self._publish_x86_product(**kwargs)
                run = subprocess.run(cmd, cwd=root, env=env, text=True, capture_output=True)
                self.assertNotEqual(run.returncode, 0, run.stdout + run.stderr)
                self.assertIn(needle, run.stdout + run.stderr)
                published = root / "out/products/x86-headless"
                self.assertFalse((published / "berryos-x86-headless.img").exists())
                self.assertFalse((published / "x86-headless.manifest.txt").exists())
                self.assertFalse((published / "resolved-plan.json").exists())
                self.assertEqual(list(published.glob(".plan.*")), [], "temporary plan dir must be cleaned")
                self.assertFalse((root / "out/rootfs-x86-headless.cpio").exists())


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
            # empty params leave only the product stamp and contract.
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
                     "rootfs-manifest.toml", "rootfs_variant.py"):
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
  'build build-boot'|'build-boot')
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
        self.assertEqual(entries[b"etc/product-form"], result["product"]["form"].encode())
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
        # The watch budget (product.budget.max_image_mib = 96) is enforced since the
        # five-form contract slice: honour a non-default size that stays inside it.
        root, run, published = self._publish_mbr_product(
            product, "build-user-watch", "rootfs-watch.cpio", size_override=96)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        result = json.loads((published / "resolved-plan.json").read_text())
        self.assertEqual((result["product"]["form"], result["tier"]["tier"], result["board"]["id"]),
                         ("watch", "t1", "qemu-virt"))
        self.assertEqual(result["storage"]["image_size_mib"], 96)
        initrd_arg, size_arg = (root / "packed-args").read_text().split(" ")
        self.assertEqual(size_arg, "96")
        self.assertEqual(os.path.basename(initrd_arg), "initrd.cpio", initrd_arg)
        # The temporary manifest copy (sched 100) is what landed in
        # the INITRD: params are read from the product, never hard-coded.
        entries = self._initrd_entries(root / "packed-initrd.cpio")
        self.assertEqual(entries[b"etc/product-form"], result["product"]["form"].encode())
        self.assertEqual(entries[b"etc/boot-params.toml"],
                         b'schema = 1\nintent_default = "background"\nsched_slice_hz = 100\n')
        image = published / f"berryos-{product}.img"
        self.assertEqual(image.stat().st_size, (96 + 16) * self.MIB)
        self.assertEqual(result["kernel"]["measured_sha"], hashlib.sha256(b"new packed kernel").hexdigest())
        self.assertEqual(sorted(p.name for p in published.iterdir()),
                         [f"berryos-{product}.img", f"{product}.manifest.txt", "resolved-plan.json"])
        self.assertFalse((published / "static-route.txt").exists(), "stale plan-only receipt must not survive")

    def test_empty_params_still_stamp_product(self):
        product = "qemu-virt-watch"
        root, run, published = self._publish_mbr_product(
            product, "build-user-watch", "rootfs-watch.cpio", drop_params=True)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        initrd_arg, _size = (root / "packed-args").read_text().split(" ")
        self.assertEqual(os.path.basename(initrd_arg), "initrd.cpio")
        entries = self._initrd_entries(root / "packed-initrd.cpio")
        self.assertEqual(entries.pop(b"etc/product-form"), b"watch")
        self.assertIn(b"berryos-qemu-watch", entries.pop(b"etc/product-contract"))
        self.assertEqual(entries, self._initrd_entries(root / "fixture.cpio"))
        self.assertTrue((published / f"berryos-{product}.img").is_file())

    def test_changed_plan_form_refused_before_packing(self):
        def swap_plan(root):
            stub = root / "bin/just"
            stub.write_text(stub.read_text().replace('cp fixture.cpio',
                '''python3 -c 'import json,sys; p=sys.argv[1]; d=json.load(open(p)); d["product"]["form"]="desktop"; json.dump(d,open(p,"w"))' out/products/*/.plan.*/resolved-plan.json
    cp fixture.cpio'''))
        root, run, published = self._publish_mbr_product(
            "qemu-virt-watch", "build-user-watch", "rootfs-watch.cpio", before_run=swap_plan)
        self.assertNotEqual(run.returncode, 0)
        self.assertIn("etc/product-form mismatch", run.stdout + run.stderr)
        self.assertFalse((root / "packed-args").exists())
        self.assertEqual(list(published.iterdir()), [])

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
        self.assertEqual(self._initrd_entries(root / "packed-initrd.cpio")[b"etc/product-form"], b"desktop")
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
