#!/usr/bin/env python3
"""testhost_wiring_guard.py —— Rust crate 宿主机测试接线门（API 1 机检面）。

    python3 tools/testhost_wiring_guard.py            # 执法：带测试的工作区成员 ⊆ test-host 接线 ∪ 豁免
    python3 tools/testhost_wiring_guard.py --check    # 同上
    python3 tools/testhost_wiring_guard.py --selftest # 门禁自检（合成夹具，零真仓依赖）

判例族「有测试零自动执法」的 Rust 面：`selftest_guard` 只盯 Python 件的 `--selftest`
接线，带 `#[test]` 的 crate 不进 `just test-host` 时此前无门可咬（2026-12-09 合龙火车
同日三连红：mkbui 漏接线、keystore/svcctl 落地未接线、fwcfgface/trapface 存量漏接）。

口径（三条都由自检钉住）：
1. 「有测试」= crate 的 `src/**/*.rs` 或 `tests/**/*.rs` 文本含 `#[test]`
   （`target/`、`cargo-target/` 目录下的不计）。
2. 「已接线」= **`test-host` 这一个 recipe** 的 `cargo nextest run` / `cargo test` 行里，
   以**包名** `-p <name>`（或 `--package <name>`）被选中；或该 crate 自身 manifest 被
   `--manifest-path` 整体选中；或其工作区带 `--workspace`。包名取 `Cargo.toml` 的
   `[package].name`——目录名不等于包名（`fwcfgface` → `berry-fwcfgface`、`sched` →
   `berry-sched`），`-p` 写目录名不算接线。按包名跨行归集、成员按目录去重：同一
   crate 可被多个工作区并列（Cargo 规则——位于工作区目录内的成员 path 依赖自动成为
   该工作区成员，如内核依赖的 `user/berry-vdsoface`），在任一行被选中即已在跑。
   旁支 recipe（如 `test-host-nextest-root`）里的行不计。
3. 豁免单源 `EXEMPT`：包名 → 理由。不可宿主机编译等情形必须**带理由**登记；
   理由为空的条目按未豁免处理。

扫描面 = `WORKSPACES` 各工作区的 `members`（排除 `exclude` 与通配）；`exclude` 里的独立
musl 档应用不经 test-host，不在本门范围。
"""

from __future__ import annotations

import argparse
import re
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
JUSTFILE = ROOT / "justfile"
RECIPE = "test-host"

WORKSPACES = ("Cargo.toml", "user/Cargo.toml", "drivers/Cargo.toml", "bootloader/berryboot/Cargo.toml")

# 豁免单源：包名 → 理由。只许带理由登记；恢复可宿主机编译后应转接线并删条目。
EXEMPT: dict[str, str] = {
    "berry-libc": "宿主机 musl shim 编译雷（test-host 白名单既有豁免）",
    "berry-sched": "lib 依赖裸机 berry-hal-aarch64，宿主机不编；收紧律经 test-oneshot 面板（rustc --test 单文件）覆盖",
}

CARGO_LINE = re.compile(r"\bcargo\s+(?:nextest\s+run|test)\b")
MANIFEST_OPT = re.compile(r"--manifest-path[ =](\S+)")
PKG_SHORT = re.compile(r"(?:^|\s)-p\s+(\S+)")
PKG_LONG = re.compile(r"--package[ =](\S+)")
TEST_ATTR = re.compile(r"#\[test\]")
SKIP_DIRS = {"target", "cargo-target"}


def recipe_body(just_text: str, name: str = RECIPE) -> list[str]:
    """取 recipe 缩进体（到下一顶格行为止）。"""
    head = re.compile(rf"^{re.escape(name)}\s*:")
    out: list[str] = []
    inside = False
    for ln in just_text.splitlines():
        if not inside:
            if head.match(ln):
                inside = True
            continue
        if not ln.strip():
            out.append(ln)
        elif ln[0] in " \t":
            out.append(ln)
        else:
            break
    return out


def package_name(manifest: Path) -> str | None:
    try:
        with manifest.open("rb") as f:
            d = tomllib.load(f)
    except (OSError, tomllib.TOMLDecodeError):
        return None
    p = d.get("package") or d.get("lib") or {}
    name = p.get("name")
    return name if isinstance(name, str) and name else None


def wired_sets(body: list[str], root: Path) -> tuple[set[str], set[str], set[str]]:
    """→ (被 -p 选中的包名集, 整体选中的独立包名集, 带 --workspace 的工作区 manifest 集)。

    按包名跨行归集：同一 crate 可被多个工作区并列（Cargo 规则——位于工作区目录内的
    成员 path 依赖自动成为该工作区成员，如内核依赖的 user/berry-vdsoface 既在 user
    工作区 members 里、又是根工作区自动成员），在任一 cargo 行被选中即已在跑。
    """
    wired: set[str] = set()
    standalone: set[str] = set()
    workspace_wide: set[str] = set()
    for ln in body:
        if not CARGO_LINE.search(ln):
            continue
        code = ln.split("#", 1)[0]
        m = MANIFEST_OPT.search(code)
        manifest = (root / m.group(1).strip("\"'")).resolve() if m else (root / "Cargo.toml").resolve()
        if re.search(r"(?:^|\s)--workspace(?:\s|$)", code):
            workspace_wide.add(str(manifest))
        names = PKG_SHORT.findall(code) + PKG_LONG.findall(code)
        wired.update(n.strip("\"'") for n in names)
        if not names:
            name = package_name(manifest)
            if name:
                standalone.add(name)
    return wired, standalone, workspace_wide


def workspace_members(root: Path, rel: str) -> list[tuple[str, str]]:
    """→ [(成员目录, 包名)]；通配成员展开，exclude 成员剔除。"""
    ws_path = root / rel
    try:
        with ws_path.open("rb") as f:
            ws = tomllib.load(f)
    except (OSError, tomllib.TOMLDecodeError):
        return []
    space = ws.get("workspace") or {}
    exclude = set(space.get("exclude") or [])
    ws_dir = ws_path.parent
    out: list[tuple[str, str]] = []
    for mem in space.get("members") or []:
        if mem in exclude:
            continue
        # 成员路径相对本工作区 manifest 所在目录（user/Cargo.toml → user/<member>）。
        cands = [(ws_dir / mem).resolve()]
        if "*" in mem:
            pattern = re.escape(mem).replace(r"\*", "[^/]+")
            base = (ws_dir / mem.split("*")[0]).parent
            cands = sorted(p.resolve() for p in base.iterdir()) if base.is_dir() else []
            cands = [p for p in cands if re.fullmatch(pattern, p.relative_to(ws_dir).as_posix())]
        for c in cands:
            name = package_name(c / "Cargo.toml")
            if name:
                try:
                    rel_mem = c.relative_to(root).as_posix()
                except ValueError:
                    rel_mem = str(c)
                out.append((rel_mem, name))
    return out


def has_tests(crate_dir: Path) -> bool:
    for sub in ("src", "tests"):
        base = crate_dir / sub
        if not base.is_dir():
            continue
        for rs in base.rglob("*.rs"):
            if SKIP_DIRS.intersection(rs.parts):
                continue
            try:
                if TEST_ATTR.search(rs.read_text(encoding="utf-8", errors="replace")):
                    return True
            except OSError:
                continue
    return False


def check(root: Path = ROOT, justfile: Path = JUSTFILE, exempt: dict[str, str] | None = None) -> tuple[int, list[str], list[str]]:
    """→ (已接线数, 豁免备注, 漏接清单)。"""
    exempt = EXEMPT if exempt is None else exempt
    root = root.resolve()
    body = recipe_body(justfile.read_text(encoding="utf-8"))
    wired, standalone, workspace_wide = wired_sets(body, root)
    wired_cnt, notes, unwired = 0, [], []
    seen_dirs: set[Path] = set()
    for rel in WORKSPACES:
        if not (root / rel).is_file():
            continue
        members = workspace_members(root, rel)
        if str((root / rel).resolve()) in workspace_wide:
            wired.update(name for _, name in members)
        for mem, name in members:
            d = (root / mem).resolve()
            if d in seen_dirs:
                continue
            seen_dirs.add(d)
            if not has_tests(d):
                continue
            if name in exempt and exempt[name]:
                notes.append(f"{name}（{mem}）: 豁免——{exempt[name]}")
            elif name in wired or name in standalone:
                wired_cnt += 1
            else:
                unwired.append(f"{name}（{mem}）")
    return wired_cnt, notes, unwired


def selftest() -> int:
    def mk(root: Path, just_text: str, exempt: dict[str, str]) -> tuple[int, list[str], list[str]]:
        for d in ("foo", "bar", "baz", "qux", "nodir"):
            (root / d / "src").mkdir(parents=True)
            (root / d / "Cargo.toml").write_text(f'[package]\nname = "berry-{d}"\nversion = "0.1.0"\n', encoding="utf-8")
        (root / "foo/src/lib.rs").write_text("#[cfg(test)]\n#[test]\nfn t() {}\n", encoding="utf-8")
        (root / "bar/src/lib.rs").write_text("#[test]\nfn t() {}\n", encoding="utf-8")
        (root / "baz/src/lib.rs").write_text("#[cfg(test)]\nmod tests { #[test] fn t() {} }\n", encoding="utf-8")
        (root / "nodir/tests").mkdir()
        (root / "nodir/tests/it.rs").write_text("#[test]\nfn t() {}\n", encoding="utf-8")
        (root / "qux/target").mkdir()
        (root / "qux/target/gen.rs").write_text("#[test]\nfn t() {}\n", encoding="utf-8")  # 构建产物不计
        (root / "Cargo.toml").write_text('[workspace]\nmembers = ["foo", "bar", "baz", "qux", "nodir"]\n', encoding="utf-8")
        (root / "justfile").write_text(just_text, encoding="utf-8")
        return check(root, root / "justfile", exempt)

    legs = 0

    def expect(cond: bool, msg: str) -> None:
        nonlocal legs
        if not cond:
            raise AssertionError(msg)
        legs += 1

    # ① 按包名接线 + 带理由豁免 + 无测试件不报 + 旁支 recipe 的行不计
    with tempfile.TemporaryDirectory(prefix="thw-ok.") as tmp:
        w, n, u = mk(Path(tmp), (
            "test-host:\n"
            "    cargo nextest run -p berry-foo -p berry-baz --target {{host}}\n"
            "other:\n"
            "    cargo nextest run -p berry-bar\n"
            "    cargo nextest run -p berry-nodir\n"
        ), {"berry-baz": "示例理由"})
        expect(w == 1 and len(n) == 1, f"① 已接线/豁免计数漂移: {w} {n}")
        expect(sorted(u) == ["berry-bar（bar）", "berry-nodir（nodir）"], f"① 漏接清单应含 bar/nodir（旁支 recipe 不算接线）: {u}")

    # ② 目录名接线不算（包名口径）
    with tempfile.TemporaryDirectory(prefix="thw-dir.") as tmp:
        _, _, u = mk(Path(tmp), "test-host:\n    cargo nextest run -p foo --target {{host}}\n", {})
        expect("berry-foo（foo）" in u, f"② -p 写目录名不得算接线: {u}")

    # ③ 自身 manifest 被整体选中算接线
    with tempfile.TemporaryDirectory(prefix="thw-solo.") as tmp:
        _, _, u = mk(Path(tmp), (
            "test-host:\n"
            "    cargo test --manifest-path bar/Cargo.toml --lib\n"
            "    cargo nextest run -p berry-foo -p berry-nodir -p berry-baz --target {{host}}\n"
        ), {"berry-baz": "示例理由"})
        expect(u == [], f"③ 独立 manifest 选中应算接线: {u}")

    # ④ --workspace 全量选中
    with tempfile.TemporaryDirectory(prefix="thw-ws.") as tmp:
        w, _, u = mk(Path(tmp), "test-host:\n    cargo nextest run --workspace --target {{host}}\n", {})
        expect(u == [] and w == 4, f"④ --workspace 应全量接线: {w} {u}")

    # ⑤ 空理由的豁免条目按未豁免处理
    with tempfile.TemporaryDirectory(prefix="thw-reason.") as tmp:
        _, n, u = mk(Path(tmp), "test-host:\n    cargo nextest run -p berry-foo\n", {"berry-baz": "", "berry-bar": "有理由"})
        expect(len(n) == 1 and "berry-baz（baz）" in u, f"⑤ 豁免必须带理由: {n} {u}")

    print(f"testhost_wiring_guard selftest: {legs} 腿全绿（包名接线/豁免理由/旁支不计/独立 manifest/--workspace）")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="Rust crate 宿主机测试接线门")
    ap.add_argument("--check", action="store_true", help="执法扫描（缺省行为）")
    ap.add_argument("--selftest", action="store_true", help="合成夹具自检")
    args = ap.parse_args()
    if args.selftest:
        return selftest()
    if not JUSTFILE.is_file():
        print(f"testhost_wiring_guard: FAIL——缺 justfile: {JUSTFILE}", file=sys.stderr)
        return 1
    wired_cnt, notes, unwired = check()
    for n in notes:
        print(f"  豁免: {n}")
    if unwired:
        print("testhost_wiring_guard: FAIL——带 #[test] 的工作区成员未接进 test-host（按包名 -p 接入本 recipe，或在 EXEMPT 带理由登记）:", file=sys.stderr)
        for u in unwired:
            print(f"  {u}", file=sys.stderr)
        return 1
    print(f"testhost_wiring_guard: PASS（带测试成员 {wired_cnt + len(notes)}：已接线 {wired_cnt}，带理由豁免 {len(notes)}）")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
