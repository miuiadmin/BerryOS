#!/usr/bin/env python3
"""verify-product-image.py —— 产品镜像三面对账（fail-closed，零构建/零 QEMU/不写 out）。

产品盘 out/products/<id>/ 三件套：berryos-<id>.img、<id>.manifest.txt、resolved-plan.json。
本工具只认 mkimage 冻结 v1 清单的四件引导链条目（与 tools/imgledger.py 同源）。

  sources MANIFEST --efi F --hello F --kernel F --initrd F
      清单 ↔ mkimage 实际吃进的四个现场源件（pack 内在注入后的 initrd 瞬态件
      尚存时调用）。
  rederive --product-dir out/products/<id> --product-toml products/<id>/product.toml
           --efi F --hello F --kernel F
      发布后复核：几何（legacy MBR = plan size + 16MiB keymeta）→ 盘内四件 ↔ 清单
      （imgledger.image_mismatches）→ 以同一 product.toml 重跑 berry_assemble --emit 与
      cpio_filter 重建期望 INITRD（空参数即原档）→ 清单 ↔ 现场源件。源件已变更
      （内核/EFI/hello/rootfs/参数）即判陈旧，不自动重建、不触碰裸 just image 独占的
      out/berryos.img。

退出码：0 四面全符；1 缺件/读错/不符（含 plan-only 形态）；2 用法错。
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
from imgledger import BOOT_ENTRIES, LedgerError, image_mismatches, parse_manifest  # noqa: E402

# 产品形态 → build 配方产出的主档名（与 justfile image-product 的 pack 臂同表）。
FORM_ROOTFS = {
    "server-headless": "rootfs-server-headless.cpio",
    "desktop": "rootfs.cpio",
    "watch": "rootfs-watch.cpio",
}
MIB = 1024 * 1024
KEYMETA_MIB = 16            # legacy MBR keymeta 尾槽（tools/mkimage META_SECTORS）
PARAMS_ENTRY = "etc/boot-params.toml"


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def source_mismatches(manifest_text: str, sources: dict[str, Path]) -> list[str]:
    """清单四条目 ↔ 现场源件：清单先按 mkimage v1 文法整份严格解析，再逐条
    比对；缺条目/缺件/摘要不符逐条报出（空 = 全符）。"""
    try:
        ledger = parse_manifest(manifest_text)
    except LedgerError as error:
        return [f"账本读不出：{error}"]
    bad = []
    for entry in BOOT_ENTRIES:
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


def derive_initrd(product_toml: Path, rootfs: Path, scratch: Path) -> tuple[Path, bool]:
    """重建 mkimage 实际吃进的 INITRD：空参数 → 原档；有参数 → 原档 + 注入件。

    返回 (路径, 是否注入)。序列化与编码都走现役单源（berry_assemble --emit、
    cpio_filter），本工具不自造字节。
    """
    emit = scratch / "emit"
    _run([sys.executable, "-B", _script("berry_assemble.py"), "--emit",
          str(product_toml), "--out-dir", str(emit)])
    params = emit / PARAMS_ENTRY
    if not params.is_file():
        return rootfs, False
    out = scratch / "initrd.cpio"
    _run([sys.executable, "-B", _script("cpio_filter.py"), str(rootfs), str(out),
          "--add", f"{PARAMS_ENTRY}={params}"])
    return out, True


def rederive(product_dir: Path, product_toml: Path, efi: Path, hello: Path, kernel: Path) -> int:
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
    size = plan["storage"]["image_size_mib"]
    if form not in FORM_ROOTFS:
        print(f"verify-product-image: form={form} 无现役 MBR 产链（plan-only），无盘可核")
        return 1
    want_bytes = (size + KEYMETA_MIB) * MIB
    got_bytes = image.stat().st_size
    if got_bytes != want_bytes:
        print(f"verify-product-image: 几何不符 {got_bytes}B ≠ ({size}+16)MiB={want_bytes}B")
        return 1
    manifest_text = manifest_path.read_text(encoding="utf-8")
    bad = image_mismatches(image, manifest_text, BOOT_ENTRIES)
    if bad:
        print("verify-product-image: 盘内四件 ↔ 清单不符")
        for line in bad:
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
            initrd, injected = derive_initrd(product_toml, rootfs, Path(tmp))
        except LedgerError as error:
            print(f"verify-product-image: 期望 INITRD 重建失败：{error}")
            return 1
        bad = source_mismatches(manifest_text, {
            "/EFI/BOOT/BOOTAA64.EFI": efi,
            "/HELLO.TXT": hello,
            "/KERNEL.ELF": kernel,
            "/INITRD.BIN": initrd,
        })
        initrd_desc = f"{rootfs}+{PARAMS_ENTRY}" if injected else str(rootfs)
    if bad:
        print(f"verify-product-image: 清单 ↔ 现场源件不符（盘已陈旧，源件变更后请重新 just image-product {product}）")
        for line in bad:
            print("  " + line)
        return 1
    print(f"verify-product-image: ok（{product} 几何 {size}+16MiB，盘内四件↔清单↔源件一致，"
          f"initrd={initrd_desc}）")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="产品镜像三面对账（fail-closed）")
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("sources", help="清单 ↔ 四个现场源件")
    s.add_argument("manifest", type=Path)
    for name in ("efi", "hello", "kernel", "initrd"):
        s.add_argument(f"--{name}", type=Path, required=True)
    r = sub.add_parser("rederive", help="发布后复核：几何 → 盘内↔清单 → 清单↔源件")
    r.add_argument("--product-dir", type=Path, required=True)
    r.add_argument("--product-toml", type=Path, required=True)
    for name in ("efi", "hello", "kernel"):
        r.add_argument(f"--{name}", type=Path, required=True)
    args = ap.parse_args(argv)
    if args.cmd == "sources":
        if not args.manifest.is_file():
            print(f"verify-product-image: 清单缺席 {args.manifest}")
            return 1
        bad = source_mismatches(args.manifest.read_text(encoding="utf-8"), {
            "/EFI/BOOT/BOOTAA64.EFI": args.efi,
            "/HELLO.TXT": args.hello,
            "/KERNEL.ELF": args.kernel,
            "/INITRD.BIN": args.initrd,
        })
        if bad:
            print("verify-product-image: 清单 ↔ 源件不符")
            for line in bad:
                print("  " + line)
            return 1
        print("verify-product-image: ok（清单 ↔ 四源件一致）")
        return 0
    return rederive(args.product_dir, args.product_toml, args.efi, args.hello, args.kernel)


if __name__ == "__main__":
    sys.exit(main())
