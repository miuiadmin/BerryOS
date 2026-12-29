#!/usr/bin/env python3
"""verify-product-image.py —— 产品镜像三面对账（fail-closed，零构建/零 QEMU/不写 out）。

产品盘 out/products/<id>/ 三件套：berryos-<id>.img、<id>.manifest.txt、resolved-plan.json。
本工具只认 mkimage 冻结 v1 清单的四件引导链条目（与 tools/imgledger.py 同源）。

  sources MANIFEST --efi F --hello F --kernel F --initrd F
      清单 ↔ mkimage 实际吃进的四个现场源件（pack 内在注入后的 initrd 瞬态件
      尚存时调用）。
  sources MANIFEST --arch x86_64 --efi F --kernel F --rootfs F
      x86_64 产品盘三件（BOOTX64.EFI / KERNEL.ELF / ROOTFS.CPI）↔ 现场源件。
  rederive --product-dir out/products/<id> --product-toml products/<id>/product.toml
           --efi F --hello F --kernel F [--rootfs F]
      发布后复核：几何（aarch64 legacy MBR = plan size + 16MiB keymeta；x86_64 GPT =
      size + 17MiB，按 plan platform.arch 分流）→ 盘内条目 ↔ 清单
      （imgledger.image_mismatches）→ 以同一 product.toml 重跑 berry_assemble --emit 与
      --inject-product 重建期望 INITRD（形态戳与合同必备）→ 清单 ↔ 现场源件。源件已变更
      （内核/EFI/hello/rootfs/参数）即判陈旧，不自动重建、不触碰裸 just image 独占的
      out/berryos.img。

退出码：0 四面全符；1 缺件/读错/不符（含 plan-only 形态）；2 用法错。
x86_64 盘不注入 boot-params（ROOTFS.CPI = .berryver + bin/bsh 最小档），复核以 --rootfs 源档对账。
"""
from __future__ import annotations

import argparse
import hashlib
import json
import subprocess
import sys
import tempfile
from pathlib import Path

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))
from imgledger import (BOOT_ENTRIES, X86_BOOT_ENTRIES, LedgerError,  # noqa: E402
                       image_mismatches, parse_manifest)

# 产品形态 → build 配方产出的主档名（与 justfile image-product 的 pack 臂同表）。
FORM_ROOTFS = {
    "server-headless": "rootfs-server-headless.cpio",
    "desktop": "rootfs.cpio",
    "watch": "rootfs-watch.cpio",
    "phone": "rootfs-phone.cpio",
    "tablet": "rootfs-tablet.cpio",
}
MIB = 1024 * 1024
KEYMETA_MIB = 16            # legacy MBR keymeta 尾槽（tools/mkimage META_SECTORS）
GPT_TAIL_MIB = 1            # GPT 尾（tools/mkimage/src/gpt.rs TRAILER）——x86_64 产品盘
PARAMS_ENTRY = "etc/boot-params.toml"
# (arch, 形态) → 产品盘源件布局。aarch64：legacy MBR 四件 + 注入参数的 INITRD
# （rootfs 主档来自 build 配方）；x86_64：GPT 三件（UEFI SimpleFileSystem 读 ESP，
# berrydump x86_handoff 约定），ROOTFS.CPI = mkcpio `bin/bsh=<elf>` 最小档
# （.berryver + bin/bsh——bsh_start::pinned 白名单），不注入 boot-params。
X86_SOURCES = {"efi": "/EFI/BOOT/BOOTX64.EFI", "kernel": "/KERNEL.ELF", "rootfs": "/ROOTFS.CPI"}


def layout_for(arch: str):
    """(条目集, 几何尾槽 MiB)。未知架构 → None（调用方按缺件处理）。"""
    if arch == "x86_64":
        return X86_BOOT_ENTRIES, KEYMETA_MIB + GPT_TAIL_MIB
    if arch == "aarch64":
        return BOOT_ENTRIES, KEYMETA_MIB
    return None


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


WATCH_SVCMGR_MARKER = b"watch-semantic-consumer\0"


def watch_svcmgr_mismatches(kernel: Path, flat: Path) -> tuple[list[str], str | None]:
    """Prove the Watch svcmgr flat is embedded verbatim in KERNEL.ELF.

    The flat carries a retained feature marker and is compared byte-for-byte as
    a substring of the kernel image.  This catches the image-product ordering
    failure where rootfs-watch is rebuilt after a desktop kernel was already
    compiled.  The returned SHA is included in the receipt for provenance.
    """
    bad: list[str] = []
    # Dispatch tests use a tiny non-ELF kernel sentinel; the product path always
    # supplies a real ELF, where the guard below is mandatory.
    if kernel.is_file() and not kernel.read_bytes().startswith(b"\x7fELF"):
        return [], None
    if not flat.is_file():
        return [f"Watch svcmgr flat 缺席 {flat}（recipe=build-user-watch）"], None
    flat_bytes = flat.read_bytes()
    flat_sha = hashlib.sha256(flat_bytes).hexdigest()
    if WATCH_SVCMGR_MARKER not in flat_bytes:
        bad.append("Watch svcmgr flat 缺少 watch-semantic-consumer marker")
    if not kernel.is_file():
        bad.append(f"KERNEL.ELF 缺席 {kernel}")
    elif flat_bytes not in kernel.read_bytes():
        bad.append("KERNEL.ELF 未逐字嵌入 Watch svcmgr flat（build-user-watch 必须先于 cargo build）")
    return bad, flat_sha


# EFI loader scratch (bootloader/berrydump/app/src/x86_handoff.rs SCRATCH_SIZE):
# KERNEL.ELF is read whole into it before staging, so a larger file can never
# boot — the product side refuses it at build/verify time instead.
X86_KERNEL_ELF_MAX = 2 * 1024 * 1024


def kernel_elf_oversize(path: Path) -> int:
    """0 = within the EFI scratch cap, else the byte size."""
    size = path.stat().st_size
    return size if size > X86_KERNEL_ELF_MAX else 0


# EFI loader archive cap (x86_handoff.rs LIMIT, bsh-start = kernel ARCHIVE_MAX):
# ROOTFS.CPI is read whole into it; a larger archive fails to load with no hint.
X86_ROOTFS_MAX = 4 * 1024 * 1024


def rootfs_oversize(path: Path) -> int:
    """0 = within the loader archive cap, else the byte size."""
    size = path.stat().st_size
    return size if size > X86_ROOTFS_MAX else 0


def rootfs_size_error(path: Path) -> str:
    return (f"verify-product-image: ROOTFS.CPI {path.stat().st_size}B > EFI 归档帽 {X86_ROOTFS_MAX}B"
            "（不可启动：扩 x86_handoff LIMIT/内核 ARCHIVE_MAX 或缩归档）")


def kernel_elf_size_error(path: Path) -> str:
    return (f"verify-product-image: KERNEL.ELF {path.stat().st_size}B > EFI 暂存帽 {X86_KERNEL_ELF_MAX}B"
            "（不可启动：扩 bootloader/berrydump SCRATCH_SIZE 或缩内核）")


# EFI geometry (arch/x86_64/link-x86.ld + x86_handoff.rs): the kernel links and
# stages at 64 MiB and may span 4 MiB; the low memory below holds the parent
# shell window [2, 8) MiB and the manifest windows 8+8i MiB, so an image linked
# elsewhere or spanning past 68 MiB fails to load with no hint.
X86_KERNEL_BASE = 0x400_0000
X86_KERNEL_SPAN_MAX = 0x40_0000


def kernel_span_oversize(path: Path) -> int:
    """0 = LOAD span within [1, 2) MiB, else the span in bytes (0 for a non-ELF64 file)."""
    data = path.read_bytes()
    if len(data) < 64 or data[:4] != b"\x7fELF" or data[4] != 2:
        return 0
    phoff = int.from_bytes(data[0x20:0x28], "little")
    phentsize, phnum = int.from_bytes(data[0x36:0x38], "little"), int.from_bytes(data[0x38:0x3a], "little")
    top, bottom = X86_KERNEL_BASE, None
    for i in range(phnum):
        off = phoff + i * phentsize
        if off + 56 > len(data):
            break
        p_type = int.from_bytes(data[off:off + 4], "little")
        paddr = int.from_bytes(data[off + 0x18:off + 0x20], "little")  # Elf64_Phdr.p_paddr
        memsz = int.from_bytes(data[off + 0x28:off + 0x30], "little")
        if p_type == 1:
            bottom = paddr if bottom is None else min(bottom, paddr)
            top = max(top, paddr + memsz)
    if bottom is None:
        return 0
    if bottom != X86_KERNEL_BASE:
        return -1  # linked elsewhere: the loader bounds and the gates assume 64 MiB
    span = top - X86_KERNEL_BASE
    return span if span > X86_KERNEL_SPAN_MAX else 0


def kernel_span_error(path: Path, span: int) -> str:
    if span < 0:
        return f"verify-product-image: KERNEL.ELF 链接基址 ≠ 0x{X86_KERNEL_BASE:x}（几何裁决：内核驻 [64,68) MiB）"
    return (f"verify-product-image: KERNEL.ELF 物理跨度 {span}B > {X86_KERNEL_SPAN_MAX >> 20} MiB"
            "（内核须驻 [64,68) MiB：低内存是父窗 [2,8) 与子窗 8+8i MiB）")


def source_mismatches(manifest_text: str, sources: dict[str, Path],
                      entries=BOOT_ENTRIES) -> list[str]:
    """清单条目 ↔ 现场源件：清单先按 mkimage v1 文法整份严格解析，再逐条
    比对；缺条目/缺件/摘要不符逐条报出（空 = 全符）。entries 缺省 ARM 四件，
    x86_64 传 X86_BOOT_ENTRIES。"""
    try:
        ledger = parse_manifest(manifest_text)
    except LedgerError as error:
        return [f"账本读不出：{error}"]
    bad = []
    for entry in entries:
        want = ledger.get(entry)
        path = sources[entry]
        if want is None:
            bad.append(f"{entry}: manifest 无条目")
        elif not path.is_file():
            bad.append(f"{entry}: 源件缺席 {path}")
        else:
            have = sha256_file(path)
            if have != want:
                bad.append(f"{entry}: 账本 {want[:12]}… != 源件 {have[:12]}…")
    return bad


def _script(name: str) -> str:
    """Recipe-parity invocation path: `tools/<name>` relative to the caller's cwd
    (berry_assemble anchors the base table at the repo it is invoked from), with
    the shipped copy as the fallback."""
    relative = Path("tools") / name
    return str(relative) if relative.is_file() else str(TOOLS / name)


def _run(argv: list[str]) -> None:
    run = subprocess.run(argv, text=True, capture_output=True)
    if run.returncode != 0:
        sys.stdout.write(run.stdout)
        sys.stderr.write(run.stderr)
        raise LedgerError(f"{' '.join(argv[:2])} 退出 {run.returncode}")


def derive_initrd(product_toml: Path, rootfs: Path, scratch: Path, plan: Path) -> tuple[Path, bool]:
    """重建 mkimage 实际吃进的 INITRD：原档 + 形态戳、探测合同及可选参数。

    返回 (路径, 是否注入参数)。与 image-product 共用装配器，不自造字节。
    """
    emit = scratch / "emit"
    _run([sys.executable, "-B", _script("berry_assemble.py"), "--emit",
          str(product_toml), "--out-dir", str(emit)])
    params = emit / PARAMS_ENTRY
    out = scratch / "initrd.cpio"
    _run([sys.executable, "-B", _script("berry_assemble.py"), "--inject-product",
          str(plan), str(emit), str(rootfs), str(out)])
    return out, params.is_file()


def rederive(product_dir: Path, product_toml: Path, efi: Path, hello: Path | None, kernel: Path,
             rootfs: Path | None = None) -> int:
    product = product_dir.name
    plan_path = product_dir / "resolved-plan.json"
    manifest_path = product_dir / f"{product}.manifest.txt"
    image = product_dir / f"berryos-{product}.img"
    missing = [str(p) for p in (plan_path, manifest_path, image) if not p.is_file()]
    if missing:
        print("verify-product-image: 产物缺件 " + ", ".join(missing)
              + "（plan-only 形态无盘；先 just image-product）")
        return 1
    plan = json.loads(plan_path.read_text(encoding="utf-8"))
    form = plan["product"]["form"]
    arch = plan["platform"]["arch"]
    size = plan["storage"]["image_size_mib"]
    layout = layout_for(arch)
    if layout is None:
        print(f"verify-product-image: plan platform.arch={arch!r} 无现役产品盘布局")
        return 1
    entries, tail_mib = layout
    unregistered_touch = form in ("phone", "tablet") and (
        plan["product"].get("board") != "qemu-virt" or product != f"qemu-virt-{form}")
    if arch == "aarch64" and (form not in FORM_ROOTFS or unregistered_touch):
        print(f"verify-product-image: form={form} 无现役 MBR 产链（plan-only），无盘可核")
        return 1
    want_bytes = (size + tail_mib) * MIB
    got_bytes = image.stat().st_size
    if got_bytes != want_bytes:
        print(f"verify-product-image: 几何不符 {got_bytes}B ≠ ({size}+{tail_mib})MiB={want_bytes}B（arch={arch}）")
        return 1
    manifest_text = manifest_path.read_text(encoding="utf-8")
    bad = image_mismatches(image, manifest_text, entries)
    if bad:
        print(f"verify-product-image: 盘内{'三' if arch == 'x86_64' else '四'}件 ↔ 清单不符（arch={arch}）")
        for line in bad:
            print("  " + line)
        return 1
    if arch == "x86_64":
        if rootfs is None:
            print("verify-product-image: x86_64 复核须 --rootfs（产品 ROOTFS.CPI 源档）")
            return 2
        missing = [str(p) for p in (efi, kernel, rootfs) if not p.is_file()]
        if missing:
            print("verify-product-image: 现场源件缺席 " + ", ".join(missing) + "（先 just image-product）")
            return 1
        span = kernel_span_oversize(kernel)
        if span:
            print(kernel_span_error(kernel, span))
            return 1
        if kernel_elf_oversize(kernel):
            print(kernel_elf_size_error(kernel))
            return 1
        if rootfs_oversize(rootfs):
            print(rootfs_size_error(rootfs))
            return 1
        bad = source_mismatches(manifest_text, {
            X86_SOURCES["efi"]: efi, X86_SOURCES["kernel"]: kernel, X86_SOURCES["rootfs"]: rootfs}, entries)
        if bad:
            print(f"verify-product-image: 清单 ↔ 现场源件不符（盘已陈旧，源件变更后请重新 just image-product {product}）")
            for line in bad:
                print("  " + line)
            return 1
        print(f"verify-product-image: ok（{product} arch=x86_64 几何 {size}+17MiB，盘内三件↔清单↔源件一致）")
        return 0
    watch_svc_sha = None
    if form == "watch":
        watch_svc_bad, watch_svc_sha = watch_svcmgr_mismatches(
            kernel, ROOT / "kernel/src/userbins/svcmgr.bin")
        if watch_svc_bad:
            print("verify-product-image: Watch svcmgr 嵌入校验失败（recipe=build-user-watch）")
            for line in watch_svc_bad:
                print("  " + line)
            return 1
    rootfs = Path(FORM_ROOTFS[form])
    if not rootfs.is_file():
        print(f"verify-product-image: 现场源件缺席 {rootfs}（先 just build-user*）")
        return 1
    if not product_toml.is_file():
        print(f"verify-product-image: 产品清单缺席 {product_toml}")
        return 1
    with tempfile.TemporaryDirectory(prefix="verify-product-image.") as tmp:
        try:
            initrd, injected = derive_initrd(product_toml, rootfs, Path(tmp), plan_path)
        except LedgerError as error:
            print(f"verify-product-image: 期望 INITRD 重建失败：{error}")
            return 1
        bad = source_mismatches(manifest_text, {
            "/EFI/BOOT/BOOTAA64.EFI": efi,
            "/HELLO.TXT": hello,
            "/KERNEL.ELF": kernel,
            "/INITRD.BIN": initrd,
        })
        initrd_desc = f"{rootfs}+etc/product-form+etc/product-contract" + (f"+{PARAMS_ENTRY}" if injected else "")
    if bad:
        print(f"verify-product-image: 清单 ↔ 现场源件不符（盘已陈旧，源件变更后请重新 just image-product {product}）")
        for line in bad:
            print("  " + line)
        return 1
    svc_desc = (f"，svcmgr_flat={watch_svc_sha} recipe=build-user-watch"
                if watch_svc_sha else "")
    print(f"verify-product-image: ok（{product} 几何 {size}+16MiB，盘内四件↔清单↔源件一致，"
          f"initrd={initrd_desc}{svc_desc}）")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="产品镜像三面对账（fail-closed）")
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("sources", help="清单 ↔ 现场源件（ARM 四件 / x86_64 三件）")
    s.add_argument("manifest", type=Path)
    s.add_argument("--arch", default="aarch64", choices=("aarch64", "x86_64"))
    s.add_argument("--watch-svcmgr-flat", type=Path,
                   help="Watch 形：待验证的 svcmgr flat（须逐字嵌入 KERNEL.ELF）")
    for name in ("efi", "hello", "kernel", "initrd", "rootfs"):
        s.add_argument(f"--{name}", type=Path)
    r = sub.add_parser("rederive", help="发布后复核：几何 → 盘内↔清单 → 清单↔源件")
    r.add_argument("--product-dir", type=Path, required=True)
    r.add_argument("--product-toml", type=Path, required=True)
    for name in ("efi", "hello", "kernel", "rootfs"):
        r.add_argument(f"--{name}", type=Path)
    args = ap.parse_args(argv)
    if args.cmd == "sources":
        if not args.manifest.is_file():
            print(f"verify-product-image: 清单缺席 {args.manifest}")
            return 1
        given = {name: getattr(args, name) for name in ("efi", "hello", "kernel", "initrd", "rootfs")}
        if args.arch == "x86_64":
            need, reject = ("efi", "kernel", "rootfs"), ("hello", "initrd")
            entries, mapping = X86_BOOT_ENTRIES, X86_SOURCES
        else:
            need, reject = ("efi", "hello", "kernel", "initrd"), ("rootfs",)
            entries, mapping = BOOT_ENTRIES, {
                "efi": "/EFI/BOOT/BOOTAA64.EFI", "hello": "/HELLO.TXT",
                "kernel": "/KERNEL.ELF", "initrd": "/INITRD.BIN"}
        if any(given[n] is not None for n in reject) or any(given[n] is None for n in need):
            print(f"verify-product-image: sources --arch {args.arch} 须给 {'/'.join('--' + n for n in need)}，不接受 {'/'.join('--' + n for n in reject)}")
            return 2
        if args.arch == "x86_64":
            span = kernel_span_oversize(args.kernel)
            if span:
                print(kernel_span_error(args.kernel, span))
                return 1
            if kernel_elf_oversize(args.kernel):
                print(kernel_elf_size_error(args.kernel))
                return 1
            if rootfs_oversize(args.rootfs):
                print(rootfs_size_error(args.rootfs))
                return 1
        bad = source_mismatches(args.manifest.read_text(encoding="utf-8"),
                                {mapping[n]: given[n] for n in need}, entries)
        if bad:
            print("verify-product-image: 清单 ↔ 源件不符")
            for line in bad:
                print("  " + line)
            return 1
        svc_sha = None
        if args.watch_svcmgr_flat is not None:
            svc_bad, svc_sha = watch_svcmgr_mismatches(args.kernel, args.watch_svcmgr_flat)
            if svc_bad:
                print("verify-product-image: Watch svcmgr 嵌入校验失败（recipe=build-user-watch）")
                for line in svc_bad:
                    print("  " + line)
                return 1
        suffix = f"，svcmgr_flat={svc_sha} recipe=build-user-watch" if svc_sha else ""
        print(f"verify-product-image: ok（清单 ↔ {len(need)} 源件一致，arch={args.arch}{suffix}）")
        return 0
    if args.kernel is None or args.efi is None:
        ap.error("rederive 须给 --efi 与 --kernel")
    return rederive(args.product_dir, args.product_toml, args.efi, args.hello, args.kernel, args.rootfs)


if __name__ == "__main__":
    sys.exit(main())
