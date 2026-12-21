#!/usr/bin/env python3
"""L1 服务 Wire 协议冻结账本与防撞号守卫（API 1 L1 执法件）。

单源真值表：`tools/wire_api.toml`。
覆盖 L1 七个协议源的全部 `pub const OP_*: u8 = ...` 操作码：
  - berry-guiproto（present/input/hdi/wm）
  - berry-fsproto
  - berry-appproto
  - berry-netdproto
  - berry-blkproto
  - berry-semproto（berry-guiproto/src/tree_query.rs 逻辑协议源）
  - berry-svcctl（服务热替换 / 可插拔桌面控制面——十维 Wave 40 入账：op 号先占位
    防撞号防漂移，契约稳定级如实标 experimental，svcmgr/berryctl 消费方接线前不升档）

守卫职责：
1. 校验 `tools/wire_api.toml` schema 与值域（协议名、op 号 `0..=255`、稳定性档）；
2. **协议内 op 号零冲突**：同一 crate 内任意两个 OP 常量不得共用同一 u8 编号（防 `0x66..=0x6B` 撞号回归）；
3. **双向 100% 对账**：源码 `lib.rs` 的全部 `OP_*` 必须已入账，账本内不得残留源码已删的 op；
4. `--sync --write` 自动按源码同步 `tools/wire_api.toml`（保留既有条目元信息）；
5. `--selftest` 合成夹具自检（零真仓依赖，挂控制面门）。
"""

from __future__ import annotations

import argparse
import re
import sys
import tempfile
from pathlib import Path

try:
    import tomllib
except ImportError:
    print("wire_ledger: FAIL: 需要 Python >= 3.11（标准库 tomllib）", file=sys.stderr)
    sys.exit(1)

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_LEDGER = ROOT / "tools/wire_api.toml"

PROTO_SOURCES: dict[str, str] = {
    "berry-guiproto": "user/berry-guiproto/src/lib.rs",
    "berry-fsproto": "user/berry-fsproto/src/lib.rs",
    "berry-appproto": "user/berry-appproto/src/lib.rs",
    "berry-netdproto": "user/berry-netdproto/src/lib.rs",
    "berry-blkproto": "user/berry-blkproto/src/lib.rs",
    "berry-semproto": "user/berry-guiproto/src/tree_query.rs",
    "berry-svcctl": "user/berry-svcctl/src/lib.rs",
}

STABILITY_VOCAB = ("frozen", "stable", "experimental", "deprecated")
ALLOWED_META_KEYS = {"format", "api_level", "stability_vocab", "protos"}
ALLOWED_ITEM_KEYS = {"proto", "name", "op", "stability", "since"}

OP_CONST_RE = re.compile(
    r"^\s*pub\s+const\s+(OP_[A-Z0-9_]+)\s*:\s*u8\s*=\s*(0x[0-9A-Fa-f]+|\d+)\s*;",
    re.M,
)


def validate_proto_metadata(meta: dict) -> None:
    """校验 [meta].protos 与协议源码映射同源、同序、同集合。"""
    expected = list(PROTO_SOURCES)
    actual = meta.get("protos")
    if not isinstance(actual, list) or any(not isinstance(item, str) for item in actual):
        raise WireLedgerError("meta.protos 必须是字符串数组")
    if actual != expected:
        raise WireLedgerError(
            "meta.protos 必须按 PROTO_SOURCES 保序完全相等: "
            f"expected={expected!r} actual={actual!r}"
        )


class WireLedgerError(Exception):
    pass


def strip_cfg_test_tail(src: str) -> str:
    """只保留生产协议区，裁掉文件末尾 `#[cfg(test)]` 单测块。"""
    m = re.search(r"^\s*#\[cfg\(test\)\]", src, re.M)
    return src[: m.start()] if m else src


def parse_proto_ops(src: str) -> list[tuple[str, int]]:
    """提取源码中全部 `pub const OP_*: u8 = <val>;`。"""
    body = strip_cfg_test_tail(src)
    out: list[tuple[str, int]] = []
    for m in OP_CONST_RE.finditer(body):
        name = m.group(1)
        val = int(m.group(2), 0)
        out.append((name, val))
    return out


def scan_workspace_ops(root: Path) -> dict[str, list[tuple[str, int]]]:
    result: dict[str, list[tuple[str, int]]] = {}
    for proto, rel in PROTO_SOURCES.items():
        path = root / rel
        if not path.is_file():
            raise WireLedgerError(f"协议源码缺失: {rel}")
        result[proto] = parse_proto_ops(path.read_text(encoding="utf-8"))
    return result


def validate_ledger(data: dict) -> list[dict]:
    meta = data.get("meta")
    if not isinstance(meta, dict):
        raise WireLedgerError("缺少 [meta] 节")
    unknown_meta = set(meta) - ALLOWED_META_KEYS
    if unknown_meta:
        raise WireLedgerError(f"[meta] 含未知键: {sorted(unknown_meta)}")
    if meta.get("format") != 1:
        raise WireLedgerError(f"meta.format 必须为 1，实得 {meta.get('format')!r}")
    if meta.get("api_level") != 1:
        raise WireLedgerError(f"meta.api_level 必须为 1，实得 {meta.get('api_level')!r}")
    validate_proto_metadata(meta)

    items = data.get("op")
    if not isinstance(items, list):
        raise WireLedgerError("缺少 [[op]] 条目表")

    seen_names: set[tuple[str, str]] = set()
    seen_nums: dict[tuple[str, int], str] = {}
    for idx, item in enumerate(items):
        if not isinstance(item, dict):
            raise WireLedgerError(f"op[{idx}] 非表结构")
        unknown = set(item) - ALLOWED_ITEM_KEYS
        if unknown:
            raise WireLedgerError(f"op[{idx}] 含未知键: {sorted(unknown)}")
        missing = ALLOWED_ITEM_KEYS - set(item)
        if missing:
            raise WireLedgerError(f"op[{idx}] 缺必填键: {sorted(missing)}")

        proto = item["proto"]
        name = item["name"]
        op = item["op"]
        stab = item["stability"]
        since = item["since"]

        if proto not in PROTO_SOURCES:
            raise WireLedgerError(f"未知 proto={proto!r}")
        if not isinstance(name, str) or not re.fullmatch(r"OP_[A-Z0-9_]+", name):
            raise WireLedgerError(f"非法 op 名 {name!r}")
        if not isinstance(op, int) or isinstance(op, bool) or not (0 <= op <= 255):
            raise WireLedgerError(f"{proto}::{name} op 值非法: {op!r}")
        if stab not in STABILITY_VOCAB:
            raise WireLedgerError(f"{proto}::{name} stability 非法: {stab!r}")
        if not isinstance(since, str) or not since:
            raise WireLedgerError(f"{proto}::{name} since 不能为空")

        if (proto, name) in seen_names:
            raise WireLedgerError(f"账本重复名: {proto}::{name}")
        seen_names.add((proto, name))

        num_key = (proto, op)
        if num_key in seen_nums:
            raise WireLedgerError(
                f"账本 op 号冲突: {proto} 0x{op:02X} 同时被 {seen_nums[num_key]} 与 {name} 占用"
            )
        seen_nums[num_key] = name
    return items


def check_against_source(root: Path, ledger_path: Path) -> tuple[int, list[str]]:
    errors: list[str] = []
    if not ledger_path.is_file():
        return 0, [f"账本文件不存在: {ledger_path}"]
    try:
        data = tomllib.loads(ledger_path.read_text(encoding="utf-8"))
        items = validate_ledger(data)
    except (OSError, tomllib.TOMLDecodeError, WireLedgerError) as exc:
        return 0, [str(exc)]

    ledger_map: dict[tuple[str, str], int] = {
        (it["proto"], it["name"]): it["op"] for it in items
    }

    src_ops = scan_workspace_ops(root)
    src_map: dict[tuple[str, str], int] = {}

    for proto, pairs in src_ops.items():
        by_num: dict[int, str] = {}
        for name, val in pairs:
            if val in by_num and by_num[val] != name:
                errors.append(
                    f"源码 op 号冲突: {proto} 0x{val:02X} 被 {by_num[val]} 与 {name} 共同占用"
                )
            by_num[val] = name
            src_map[(proto, name)] = val

    for key, val in sorted(src_map.items()):
        if key not in ledger_map:
            errors.append(f"源码新增 op 未入账: {key[0]}::{key[1]} = 0x{val:02X}")
        elif ledger_map[key] != val:
            errors.append(
                f"op 号漂移: {key[0]}::{key[1]} 账本为 0x{ledger_map[key]:02X}，源码为 0x{val:02X}"
            )

    for key, val in sorted(ledger_map.items()):
        if key not in src_map:
            errors.append(f"账本残留已移除 op: {key[0]}::{key[1]} = 0x{val:02X}")

    return len(src_map), errors


def render_ledger(root: Path, existing_path: Path | None) -> str:
    existing: dict[tuple[str, str], dict] = {}
    if existing_path is not None and existing_path.is_file():
        try:
            old = tomllib.loads(existing_path.read_text(encoding="utf-8"))
            for it in old.get("op", []):
                if isinstance(it, dict) and "proto" in it and "name" in it:
                    existing[(it["proto"], it["name"])] = it
        except (OSError, tomllib.TOMLDecodeError):
            pass

    src_ops = scan_workspace_ops(root)
    rows: list[tuple[str, int, str, str, str]] = []
    for proto, pairs in src_ops.items():
        by_num: dict[int, str] = {}
        for name, val in pairs:
            if val in by_num and by_num[val] != name:
                raise WireLedgerError(
                    f"源码存在 op 冲突无法同步: {proto} 0x{val:02X} ({by_num[val]} vs {name})"
                )
            by_num[val] = name
            prev = existing.get((proto, name), {})
            stab = prev.get("stability", "frozen")
            since = prev.get("since", "api1")
            rows.append((proto, val, name, stab, since))

    rows.sort(key=lambda r: (r[0], r[1], r[2]))
    lines = [
        "# BerryOS L1 服务 Wire 协议冻结账本（API Level 1）",
        "# 单源维护：python3 tools/wire_ledger.py --sync --write",
        "# 守卫检查：python3 tools/wire_ledger.py --check",
        "",
        "[meta]",
        "format = 1",
        "api_level = 1",
        'stability_vocab = ["frozen", "stable", "experimental", "deprecated"]',
        f"protos = [{', '.join(repr(k).replace(chr(39), chr(34)) for k in PROTO_SOURCES)}]",
        "",
    ]
    for proto, val, name, stab, since in rows:
        lines.extend(
            [
                "[[op]]",
                f'proto = "{proto}"',
                f'name = "{name}"',
                f"op = 0x{val:02X}",
                f'stability = "{stab}"',
                f'since = "{since}"',
                "",
            ]
        )
    return "\n".join(lines)


def selftest() -> int:
    def make_tree(base: Path, guiproto_body: str) -> None:
        for proto, rel in PROTO_SOURCES.items():
            p = base / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            if proto == "berry-guiproto":
                p.write_text(guiproto_body, encoding="utf-8")
            else:
                p.write_text(f"pub const OP_DEMO_{proto.upper().replace('-', '_')}: u8 = 1;\n", encoding="utf-8")

    # 1. 正例：sync -> check 往返通过
    with tempfile.TemporaryDirectory(prefix="wire-ledger-ok.") as tmp:
        root = Path(tmp)
        make_tree(root, "pub const OP_A: u8 = 0x60;\npub const OP_B: u8 = 0x61;\n")
        ledger = root / "tools/wire_api.toml"
        ledger.parent.mkdir(parents=True, exist_ok=True)
        ledger.write_text(render_ledger(root, None), encoding="utf-8")
        cnt, errs = check_against_source(root, ledger)
        # 期望值随 PROTO_SOURCES 规模推导（guiproto 两条 + 其余每 proto 一条）——
        # 登记新 proto 不应把本腿打红（Wave 40 入 berry-svcctl 时实抓）。
        assert not errs and cnt == 1 + len(PROTO_SOURCES), (cnt, errs)

    # 2. 负例：meta.protos 必须与 PROTO_SOURCES 同源、同序、同集合
    base_meta = {
        "format": 1,
        "api_level": 1,
        "stability_vocab": list(STABILITY_VOCAB),
        "protos": list(PROTO_SOURCES),
    }

    def expect_meta_reject(meta: dict, label: str) -> None:
        try:
            validate_ledger({"meta": meta, "op": []})
        except WireLedgerError:
            return
        raise AssertionError(f"metadata 变异未拒: {label}")

    missing = dict(base_meta)
    missing.pop("protos")
    expect_meta_reject(missing, "missing")
    expect_meta_reject({**base_meta, "protos": []}, "empty")
    expect_meta_reject(
        {**base_meta, "protos": [p for p in PROTO_SOURCES if p != "berry-semproto"]},
        "missing berry-semproto",
    )
    expect_meta_reject(
        {**base_meta, "protos": list(PROTO_SOURCES) + ["berry-ghostproto"]},
        "extra",
    )
    expect_meta_reject({**base_meta, "protos": "berry-semproto"}, "wrong type")
    reordered = list(PROTO_SOURCES)
    reordered[0], reordered[1] = reordered[1], reordered[0]
    expect_meta_reject({**base_meta, "protos": reordered}, "reordered")
    duplicated = list(PROTO_SOURCES)
    duplicated.insert(1, duplicated[0])
    expect_meta_reject({**base_meta, "protos": duplicated}, "duplicate")

    # 3. 负例：源码 op 号冲突（同 crate 两个 OP 共用 0x67）
    with tempfile.TemporaryDirectory(prefix="wire-ledger-dup.") as tmp:
        root = Path(tmp)
        make_tree(root, "pub const OP_SURFACE_MODE: u8 = 0x67;\npub const OP_WM_BACK: u8 = 0x67;\n")
        ledger = root / "tools/wire_api.toml"
        ledger.parent.mkdir(parents=True, exist_ok=True)
        ledger.write_text(
            '[meta]\nformat = 1\napi_level = 1\n'
            'stability_vocab = ["frozen", "stable", "experimental", "deprecated"]\n'
            'protos = ["berry-guiproto", "berry-fsproto", "berry-appproto", '
            '"berry-netdproto", "berry-blkproto", "berry-semproto", "berry-svcctl"]\n\n'
            '[[op]]\nproto = "berry-guiproto"\nname = "OP_SURFACE_MODE"\nop = 0x67\n'
            'stability = "frozen"\nsince = "api1"\n',
            encoding="utf-8",
        )
        _, errs = check_against_source(root, ledger)
        assert any("源码 op 号冲突" in e for e in errs), errs

    # 3. 负例：源码新增 op 未入账
    with tempfile.TemporaryDirectory(prefix="wire-ledger-miss.") as tmp:
        root = Path(tmp)
        make_tree(root, "pub const OP_A: u8 = 0x60;\n")
        ledger = root / "tools/wire_api.toml"
        ledger.parent.mkdir(parents=True, exist_ok=True)
        ledger.write_text(render_ledger(root, None), encoding="utf-8")
        (root / PROTO_SOURCES["berry-guiproto"]).write_text(
            "pub const OP_A: u8 = 0x60;\npub const OP_NEW: u8 = 0x62;\n", encoding="utf-8"
        )
        _, errs = check_against_source(root, ledger)
        assert any("源码新增 op 未入账" in e for e in errs), errs

    # 4. 负例：op 号漂移（同号名改值）
    with tempfile.TemporaryDirectory(prefix="wire-ledger-drift.") as tmp:
        root = Path(tmp)
        make_tree(root, "pub const OP_A: u8 = 0x60;\n")
        ledger = root / "tools/wire_api.toml"
        ledger.parent.mkdir(parents=True, exist_ok=True)
        ledger.write_text(render_ledger(root, None), encoding="utf-8")
        (root / PROTO_SOURCES["berry-guiproto"]).write_text(
            "pub const OP_A: u8 = 0x72;\n", encoding="utf-8"
        )
        _, errs = check_against_source(root, ledger)
        assert any("op 号漂移" in e for e in errs), errs

    # 5. 负例：账本残留已删 op
    with tempfile.TemporaryDirectory(prefix="wire-ledger-stale.") as tmp:
        root = Path(tmp)
        make_tree(root, "pub const OP_A: u8 = 0x60;\npub const OP_B: u8 = 0x61;\n")
        ledger = root / "tools/wire_api.toml"
        ledger.parent.mkdir(parents=True, exist_ok=True)
        ledger.write_text(render_ledger(root, None), encoding="utf-8")
        (root / PROTO_SOURCES["berry-guiproto"]).write_text(
            "pub const OP_A: u8 = 0x60;\n", encoding="utf-8"
        )
        _, errs = check_against_source(root, ledger)
        assert any("账本残留已移除 op" in e for e in errs), errs

    # 6. 负例：#[cfg(test)] 里的测试常量不误入账
    with tempfile.TemporaryDirectory(prefix="wire-ledger-test.") as tmp:
        root = Path(tmp)
        make_tree(
            root,
            "pub const OP_A: u8 = 0x60;\n#[cfg(test)]\nmod tests {\n    pub const OP_FAKE: u8 = 0x60;\n}\n",
        )
        ledger = root / "tools/wire_api.toml"
        ledger.parent.mkdir(parents=True, exist_ok=True)
        ledger.write_text(render_ledger(root, None), encoding="utf-8")
        cnt, errs = check_against_source(root, ledger)
        assert not errs and cnt == len(PROTO_SOURCES), (cnt, errs)

    print(
        "wire_ledger selftest: 13 腿全绿（往返/元数据同源同序/号冲突/漏记/漂移/残留/cfg(test)隔离）"
    )
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="BerryOS L1 Wire 协议冻结账本与防撞号守卫")
    ap.add_argument("--check", action="store_true", help="校验账本与源码一致性")
    ap.add_argument("--sync", action="store_true", help="从源码重算账本")
    ap.add_argument("--write", action="store_true", help="配合 --sync 写回 tools/wire_api.toml")
    ap.add_argument("--selftest", action="store_true", help="运行合成夹具自检")
    args = ap.parse_args()

    if args.selftest:
        return selftest()

    if args.sync:
        text = render_ledger(ROOT, DEFAULT_LEDGER)
        if args.write:
            DEFAULT_LEDGER.write_text(text, encoding="utf-8")
            print(f"wire_ledger: synced -> {DEFAULT_LEDGER}")
        else:
            sys.stdout.write(text)
        return 0

    # 默认 --check
    cnt, errs = check_against_source(ROOT, DEFAULT_LEDGER)
    if errs:
        print("wire_ledger: FAIL", file=sys.stderr)
        for e in errs:
            print(f"  {e}", file=sys.stderr)
        return 1
    print(f"wire_ledger: PASS ({cnt} ops across {len(PROTO_SOURCES)} protos, zero collisions)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
