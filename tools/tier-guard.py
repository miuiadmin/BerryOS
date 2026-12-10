#!/usr/bin/env python3
"""跨形态分级与孤儿模块静默掉编守卫（API 1 静态防线）。

两项核心守卫：
1. **孤儿模块防线（Anti-Silent-Drop）**：扫描核心 SDK/协议/GUI crate 的 `src/*.rs`，
   要求每个 `.rs` 源码文件必须满足以下三者之一：
   - 在 `lib.rs` / `main.rs` 中有 `mod <stem>;`（或 `#[path = ...]`）声明；
   - 文件头明文标注 `未编译存档件`（如 `user/bins/gui-wmd/src/guest.rs`）；
   - 登记在显式收债清单 `LEGACY_ORPHANS` 中（只允许缩小、禁止新增，防止像
     `eaa7b4bd9` 合龙丢 `pub mod surface;` / `sem.rs` 那样静默掉出编译面）。
2. **跨形态硬编码防线**：拦截新增 `PHONE_MIN_SHORT`、`phone: true`、`n_tablet == 1`、
   与子系统直接对 `board.id` 做产品分支等退化模式。

用法：
  python3 tools/tier-guard.py             # 检查真树（新增违规退出 1）
  python3 tools/tier-guard.py --report    # 同时打印历史挂账明细
  python3 tools/tier-guard.py --self-test # 合成夹具全套自检（挂控制面门）
"""

from __future__ import annotations

import argparse
import re
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

GUARDED_CRATES = (
    "user/berry-ui",
    "user/berry-guiproto",
    "user/bins/gui-wmd",
    "user/berry-appwin",
    "user/berry-fsclient",
    "user/berry-sdk",
)

# 既有历史掉编挂账（Wave 10 起清零：恢复编译或显式标为未编译存档件）。
LEGACY_ORPHANS: dict[str, set[str]] = {}

# 跨形态反模式（key, pattern, allow_files）
HARDCODE_RULES: tuple[tuple[str, str, tuple[str, ...]], ...] = (
    (
        "禁止子系统使用 PHONE_MIN_SHORT 猜形态",
        r"\bPHONE_MIN_SHORT\b",
        ("user/berry-guiproto/src/lib.rs", "user/berry-appwin/src/lib.rs"),
    ),
    (
        "禁止子系统使用 phone: true 硬编码形态",
        r"\bphone\s*:\s*true\b",
        ("user/berry-guiproto/src/lib.rs",),
    ),
    (
        "禁止使用 n_tablet == 1 / != 1 判别桌面形态",
        r"\bn_tablet\s*[!=]=\s*1\b",
        # 既有历史债（drivers/bins/gui-inputd/src/main.rs:357 现仍要求恰 1 枚
        # abs_xy 平板槽）；新代码禁止再引入该模式。
        ("drivers/bins/gui-inputd/src/main.rs",),
    ),
    (
        "禁止内核/GUI 子系统直接匹配具体型号字符串",
        r'board_id\s*==\s*"(?:r11s|op8t|virt)"',
        (),
    ),
)

MOD_RE = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;", re.M)
PATH_ATTR_RE = re.compile(r'#\[path\s*=\s*"([^"]+)\.rs"\]')


def scan_orphans(root: Path, crate_rel: str, legacy_allow: dict[str, set[str]]) -> tuple[list[str], list[str]]:
    """返回 (errors, legacy_debt_notes)。"""
    errors: list[str] = []
    notes: list[str] = []
    src = root / crate_rel / "src"
    if not src.is_dir():
        return errors, notes

    entry = src / "lib.rs"
    if not entry.is_file():
        entry = src / "main.rs"
    if not entry.is_file():
        return [f"{crate_rel}: 缺少 src/lib.rs 或 src/main.rs"], notes

    entry_text = entry.read_text(encoding="utf-8")
    declared = set(MOD_RE.findall(entry_text))
    declared |= {Path(p).stem for p in PATH_ATTR_RE.findall(entry_text)}

    legacy = legacy_allow.get(crate_rel, set())
    for rs_file in sorted(src.glob("*.rs")):
        if rs_file.name in ("lib.rs", "main.rs", "abi_gen.rs", "bin.rs"):
            continue
        stem = rs_file.stem
        if stem in declared:
            continue
        head = rs_file.read_text(encoding="utf-8", errors="replace")[:512]
        if "未编译存档件" in head:
            notes.append(f"{crate_rel}/src/{rs_file.name}: 文档化存档件（跳过）")
            continue
        if stem in legacy:
            notes.append(f"{crate_rel}/src/{rs_file.name}: 历史掉编挂账（待恢复）")
            continue
        errors.append(
            f"{crate_rel}/src/{rs_file.name}: 新增孤儿模块（未在 {entry.name} 声明 mod {stem}; 且未标「未编译存档件」）"
        )
    return errors, notes


def scan_hardcoding(root: Path) -> list[str]:
    errors: list[str] = []
    scan_roots = ("user", "kernel", "drivers")
    for top in scan_roots:
        base = root / top
        if not base.is_dir():
            continue
        for rs in sorted(base.rglob("*.rs")):
            rel = rs.relative_to(root).as_posix()
            # 排除测试文件与 target 目录
            if "/target/" in rel or "/cargo-target/" in rel or "/tests/" in rel:
                continue
            try:
                text = rs.read_text(encoding="utf-8")
            except (OSError, UnicodeError):
                continue
            # 去掉注释与 #[cfg(test)] 块再判
            m = re.search(r"^\s*#\[cfg\(test\)\]", text, re.M)
            body = text[: m.start()] if m else text
            code_lines = [
                ln for ln in body.splitlines()
                if not ln.lstrip().startswith("//")
            ]
            clean = "\n".join(code_lines)
            for desc, pat, allowed in HARDCODE_RULES:
                if rel in allowed:
                    continue
                if re.search(pat, clean):
                    errors.append(f"{rel}: {desc}")
    return errors


def check_root(root: Path, legacy_allow: dict[str, set[str]] | None = None) -> tuple[list[str], list[str]]:
    if legacy_allow is None:
        legacy_allow = LEGACY_ORPHANS
    errors: list[str] = []
    notes: list[str] = []
    for crate_rel in GUARDED_CRATES:
        e, n = scan_orphans(root, crate_rel, legacy_allow)
        errors.extend(e)
        notes.extend(n)
    errors.extend(scan_hardcoding(root))
    return errors, notes


def selftest() -> int:
    def mk_crate(root: Path, rel: str, lib_rs: str, extra: dict[str, str]) -> None:
        src = root / rel / "src"
        src.mkdir(parents=True, exist_ok=True)
        (src / "lib.rs").write_text(lib_rs, encoding="utf-8")
        for fname, content in extra.items():
            (src / fname).write_text(content, encoding="utf-8")

    # 1. 正例：模块全声明 + 存档件显式标头
    with tempfile.TemporaryDirectory(prefix="tier-guard-ok.") as tmp:
        r = Path(tmp)
        mk_crate(
            r,
            "user/berry-sdk",
            "pub mod app;\n",
            {
                "app.rs": "pub fn run() {}\n",
                "old.rs": "//! 【未编译存档件】\npub fn x() {}\n",
            },
        )
        errs, notes = check_root(r, {})
        assert not errs, errs
        assert len(notes) == 1, notes

    # 2. 负例：新增孤儿模块必须报错
    with tempfile.TemporaryDirectory(prefix="tier-guard-orphan.") as tmp:
        r = Path(tmp)
        mk_crate(
            r,
            "user/berry-sdk",
            "pub mod app;\n",
            {
                "app.rs": "pub fn run() {}\n",
                "silent_drop.rs": "pub fn ghost() {}\n",
            },
        )
        errs, _ = check_root(r, {})
        assert any("新增孤儿模块" in e and "silent_drop.rs" in e for e in errs), errs

    # 3. 负例：未授权 crate 使用 PHONE_MIN_SHORT
    with tempfile.TemporaryDirectory(prefix="tier-guard-phone.") as tmp:
        r = Path(tmp)
        mk_crate(
            r,
            "user/berry-sdk",
            "pub fn f() -> u16 { PHONE_MIN_SHORT }\n",
            {},
        )
        errs, _ = check_root(r, {})
        assert any("PHONE_MIN_SHORT" in e for e in errs), errs

    # 4. 负例：使用 phone: true 硬编码形态
    with tempfile.TemporaryDirectory(prefix="tier-guard-phonetrue.") as tmp:
        r = Path(tmp)
        mk_crate(
            r,
            "user/berry-ui",
            "pub fn f() { let _ = Spec { phone: true }; }\n",
            {},
        )
        errs, _ = check_root(r, {})
        assert any("phone: true" in e for e in errs), errs

    # 5. 负例：n_tablet == 1 判别分支
    with tempfile.TemporaryDirectory(prefix="tier-guard-tab.") as tmp:
        r = Path(tmp)
        mk_crate(
            r,
            "user/berry-ui",
            "pub fn is_tab(n_tablet: u8) -> bool { n_tablet == 1 }\n",
            {},
        )
        errs, _ = check_root(r, {})
        assert any("n_tablet" in e for e in errs), errs

    # 6. 正例：#[cfg(test)] 里的规则字面量不误报
    with tempfile.TemporaryDirectory(prefix="tier-guard-cfg.") as tmp:
        r = Path(tmp)
        mk_crate(
            r,
            "user/berry-sdk",
            "pub fn ok() {}\n#[cfg(test)]\nmod tests { fn t() { let _ = PHONE_MIN_SHORT; } }\n",
            {},
        )
        errs, _ = check_root(r, {})
        assert not errs, errs

    print("tier-guard selftest: 6 腿全绿（孤儿防线/存档豁免/PHONE_MIN_SHORT/phone:true/n_tablet/test隔离）")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="BerryOS 跨形态与孤儿模块静态守卫")
    ap.add_argument("--report", action="store_true", help="打印历史挂账明细")
    ap.add_argument("--self-test", action="store_true", help="运行合成夹具自检")
    args = ap.parse_args()

    if args.self_test:
        return selftest()

    errors, notes = check_root(ROOT)
    if args.report and notes:
        print("tier-guard notes:")
        for n in notes:
            print(f"  {n}")
    if errors:
        print("tier-guard: FAIL", file=sys.stderr)
        for e in errors:
            print(f"  {e}", file=sys.stderr)
        return 1
    print(f"tier-guard: PASS (0 new violations, {len(notes)} legacy notes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
