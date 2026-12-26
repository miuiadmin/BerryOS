#!/usr/bin/env python3
"""BerrySDK L4 门面对账器（SDK-S0 第二面）。

机器真值 = `tools/sdk_api.toml` 中 `berry_sdk::*` 条目；门面 =
`user/berry-sdk/src/lib.rs` 的根级再导出（`pub use <module>::{...}` 形，
cfg 门控按源文本记账）。musl-gated `berry_sdk::lifecycle::*` 是显式
inventory compartment（wildcard 不摊平为根符号），与 `sdk_modules_ledger.py`
的 module/macro compartment 分离。与 `sdk_ledger.py` 的 berry-ui 面
（`berry_ui::sdk::*` ↔ `user/berry-ui/src/sdk.rs`）共用同一账本文件、
各自独立双向对账：L4 名缺席即 missing，账本多出即 stale。

berry-sdk 是应用实际依赖的 L4 门面（mkapp 脚手架/SDK 白名单所指），
此前零台账：171 项账目全部是 `berry_ui::sdk::*`，`berry_sdk::` 前缀计数
为 0——任一公开名漂移（改名/摘除/新增）无门禁感知。本面钉死它。

稳定性（切片 7.3/7.4 起）：L4 面分两档——无头 core（app/storage）首批 5 项与
time 第二批 4 项升 `stable`，只动源码 API 级：不声称 L0/L1 ABI 冻结、不等同
crates.io 发布；后续
breaking 须 successor + migration 说明并保留 N=3 窗口。GUI runtime
（gui/metrics/window）与 lifecycle 显式保留 `experimental`（账本 [retention]）。
`stable` 条目须四件证据齐全：spec + [item.evidence] 的 host_test /
target_compile（aarch64 musl `--no-default-features` 构建）/ qemu_receipt；
缺一则红、条目留在 experimental。frozen/deprecated 不适用 L4。
`sdk_ledger.py --sync` 从不改稳定性档位。owner=berry-sdk（与 berry-ui 面
分属两主）。spec = `user/berry-sdk/README.md`（门面自述文档）。

用法：
  python3 tools/sdk_facade_ledger.py --check            # CI 对账（双向 100%）+ 升档门
  python3 tools/sdk_facade_ledger.py --selftest         # 合成变异自检
  python3 tools/sdk_facade_ledger.py --promotion-check  # 只跑升档门（只检查，不升档）
"""

from __future__ import annotations

import argparse
import copy
import re
import sys
try:
    import tomllib
except ImportError:
    print("sdk facade ledger: FAIL: 需要 Python ≥3.11（标准库 tomllib）",
          file=sys.stderr)
    sys.exit(1)
from pathlib import Path

from sdk_kind import source_kind as infer_source_kind

ROOT = Path(__file__).resolve().parents[1]
LEDGER = ROOT / "tools/sdk_api.toml"
SDK_CRATE = ROOT / "user/berry-sdk/src/lib.rs"
SDK_SRC_DIR = ROOT / "user/berry-sdk/src"
BERRY_LIBC_LIFECYCLE = ROOT / "user/berry-libc/src/lifecycle.rs"
SPEC = "user/berry-sdk/README.md"

PREFIX = "berry_sdk::"
<<<<<<< HEAD
MODULES = {"app", "gui", "metrics", "reload", "storage", "window"}  # reload = APP_RELOAD typed-tree 会话（方向 6.1）
=======
MODULES = {"app", "gui", "metrics", "storage", "window", "time"}
>>>>>>> origin/next/api1-second-stable-batch
LIFECYCLE_MODULE = "lifecycle"
LIFECYCLE_CFG = 'target_env = "musl"'
SINCE = "api1"
EXPERIMENTAL = "experimental"
STABLE = "stable"
# L4 面只认两档：frozen/deprecated 不适用（只动源码 API 级，不冻结不废弃）。
L4_STABILITY = (EXPERIMENTAL, STABLE)
# 7.3/7.4 headless core：无头应用关闭默认特性即可用的模块。其余模块（GUI runtime
# 与 lifecycle）在账本 [retention].modules 显式保留 experimental，且须与实况恰等。
HEADLESS_CORE_MODULES = frozenset({"app", "storage", "time"})
RETENTION_MODULES = frozenset(MODULES | {LIFECYCLE_MODULE}) - HEADLESS_CORE_MODULES
# stable 条目的四件证据：spec 之外还须 [item.evidence] 三件齐全。
EVIDENCE_FIELDS = ("host_test", "target_compile", "qemu_receipt")
TARGET_COMPILE_TARGET = "aarch64-unknown-linux-musl"
TARGET_COMPILE_FLAGS = "--no-default-features"

# The inline wildcard in berry-sdk/lib.rs is deliberately not treated as a
# root-item export.  This is the explicit, target-gated public lifecycle
# surface documented by the SDK: the five calls, their result/callback types,
# event constants, and the state-blob capacity constants.  Private diagnostic
# helpers in berry-libc::lifecycle remain out of the L4 item ledger.
LIFECYCLE_EXPORTS = (
    ("lifecycle_register", "fn"),
    ("state_save", "fn"),
    ("state_restore", "fn"),
    ("lifecycle_poll", "fn"),
    ("lifecycle_beat", "fn"),
    ("LcCallback", "type"),
    ("LcReg", "type"),
    ("LcSave", "type"),
    ("LcRestore", "type"),
    ("LC_EV_PAUSE", "const"),
    ("LC_EV_RESUME", "const"),
    ("HEAD_V1", "const"),
    ("PAYLOAD_CAP", "const"),
    ("STATE_VMO_SZ", "const"),
)


class FacadeError(Exception):
    pass


def exported_name(part: str) -> str | None:
    part = part.strip()
    if not part or part.startswith("//") or part.startswith("#"):
        return None
    if " as " in part:
        name = part.rsplit(" as ", 1)[1].strip()
    else:
        name = part.rsplit("::", 1)[-1].strip()
    return name if re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", name) else None


def facade_names() -> list[tuple[str, str]]:
    """门面根级再导出 (name, module)，去重保序。

    覆盖三种形：`pub use a::{X, Y};`、`pub use a::b::{X};`（取首段为
    模块）、`pub use a::X;`。`pub mod` 声明不是名字导出，不计。
    """
    text = SDK_CRATE.read_text(encoding="utf-8")
    out: list[tuple[str, str]] = []
    for match in re.finditer(r"^\s*pub\s+use\s+([^;]+);", text, re.M | re.S):
        path = match.group(1).strip()
        module = path.split("::", 1)[0]
        payload = path.split("{", 1)[1].rsplit("}", 1)[0] if "{" in path else path
        if "{" in path:
            for part in payload.split(","):
                name = exported_name(part)
                if name:
                    out.append((name, module))
        else:
            name = exported_name(path)
            if name:
                out.append((name, module))
    seen: set[str] = set()
    unique: list[tuple[str, str]] = []
    for name, module in out:
        if name not in seen:
            seen.add(name)
            unique.append((name, module))
    return unique


def lifecycle_cfg() -> str:
    """Read the cfg guarding the inline lifecycle module in berry-sdk.

    The wildcard body itself is not a root export.  Requiring the exact musl
    cfg here prevents a host-only build or a missing attribute from making the
    lifecycle entries look available on the host.
    """
    text = SDK_CRATE.read_text(encoding="utf-8")
    match = re.search(
        r"(?ms)#\[\s*cfg\s*\((?P<cfg>[^)]*)\)\s*\]\s*"
        r"pub\s+mod\s+lifecycle\s*\{(?P<body>.*?)^\s*\}",
        text,
    )
    if match is None:
        raise FacadeError("lifecycle target cfg missing")
    cfg = re.sub(r"\s+", " ", match.group("cfg").strip())
    if cfg != LIFECYCLE_CFG:
        raise FacadeError(
            f"lifecycle target cfg drifted: expected {LIFECYCLE_CFG!r}, got {cfg!r}"
        )
    if not re.search(r"\bpub\s+use\s+berry_libc::lifecycle::\*\s*;", match.group("body")):
        raise FacadeError("lifecycle explicit export wiring missing")
    return cfg


def lifecycle_source_kind(name: str) -> str | None:
    """Infer the selected lifecycle symbol kind from berry-libc source."""
    source = BERRY_LIBC_LIFECYCLE.read_text(encoding="utf-8")
    escaped = re.escape(name)
    if re.search(rf"^\s*pub\s+const\s+{escaped}\b", source, re.M):
        return "const"
    if re.search(rf"^\s*pub\s+(?:const\s+)?fn\s+{escaped}\b", source, re.M):
        return "fn"
    if re.search(
        rf"^\s*pub\s+(?:struct|enum|type|trait)\s+{escaped}\b", source, re.M
    ):
        return "type"
    # These three caps are re-exported from berry-lifecycle by the libc module.
    if name in {"HEAD_V1", "PAYLOAD_CAP", "STATE_VMO_SZ"} and re.search(
        rf"\bpub\s+use\s+berry_lifecycle::\{{[^}}]*\b{escaped}\b[^}}]*\}}",
        source,
        re.S,
    ):
        return "const"
    return None


def lifecycle_inventory() -> dict[str, dict[str, str]]:
    """Return the explicit target-gated lifecycle symbol inventory."""
    # Small non-lifecycle fixtures used by the facade selftest (and older
    # SDK snapshots) have no lifecycle module at all; they should continue to
    # exercise only their declared root exports.  Once a public lifecycle
    # module is present, its cfg and selected symbols are mandatory.
    if not re.search(r"\bpub\s+mod\s+lifecycle\b", SDK_CRATE.read_text(encoding="utf-8")):
        return {}
    cfg = lifecycle_cfg()
    if not BERRY_LIBC_LIFECYCLE.is_file():
        raise FacadeError(f"lifecycle source missing: {BERRY_LIBC_LIFECYCLE}")
    inventory: dict[str, dict[str, str]] = {}
    for name, expected_kind in LIFECYCLE_EXPORTS:
        actual_kind = lifecycle_source_kind(name)
        if actual_kind is None:
            raise FacadeError(f"lifecycle symbol absent: {name}")
        if actual_kind != expected_kind:
            raise FacadeError(
                f"lifecycle kind drifted: {name} (source={actual_kind!r}, "
                f"expected={expected_kind!r})"
            )
        inventory[f"{LIFECYCLE_MODULE}::{name}"] = {
            "module": LIFECYCLE_MODULE,
            "kind": actual_kind,
            "cfg": cfg,
        }
    return inventory


def load_ledger() -> dict:
    return tomllib.loads(LEDGER.read_text(encoding="utf-8"))


def l4_items(data: dict) -> list[dict]:
    return [item for item in data.get("item", [])
            if isinstance(item.get("id"), str) and item["id"].startswith(PREFIX)]


def validate(items: list[dict]) -> None:
    ids: set[str] = set()
    for index, raw in enumerate(items):
        item_id = raw.get("id", "")
        if not item_id.startswith(PREFIX):
            raise FacadeError(f"item[{index}].id 不属 {PREFIX} 面: {item_id!r}")
        if item_id in ids:
            raise FacadeError(f"duplicate id: {item_id}")
        ids.add(item_id)
        name = item_id.removeprefix(PREFIX)
        lifecycle_item = name.startswith(f"{LIFECYCLE_MODULE}::")
        symbol = name.removeprefix(f"{LIFECYCLE_MODULE}::") if lifecycle_item else name
        if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", symbol):
            raise FacadeError(f"{item_id}: 名字形非法")
        if lifecycle_item and "::" in symbol:
            raise FacadeError(f"{item_id}: lifecycle item path must be one symbol")
        if raw.get("module") not in (MODULES | {LIFECYCLE_MODULE}):
            raise FacadeError(f"{item_id}: unknown module {raw.get('module')!r}")
        if raw.get("owner") != "berry-sdk":
            raise FacadeError(f"{item_id}: owner must be berry-sdk")
        if raw.get("stability") not in L4_STABILITY:
            raise FacadeError(
                f"{item_id}: L4 面 stability 须 experimental|stable（frozen/deprecated "
                f"不适用——只动源码 API 级，不冻结不废弃）")
        spec = raw.get("spec")
        if not isinstance(spec, str) or not spec.strip():
            raise FacadeError(f"{item_id}: spec 缺席（两档条目都须有规格链接）")
        if lifecycle_item:
            if raw.get("module") != LIFECYCLE_MODULE:
                raise FacadeError(f"{item_id}: lifecycle item module must be lifecycle")
            if raw.get("cfg") != LIFECYCLE_CFG:
                raise FacadeError(
                    f"{item_id}: lifecycle cfg must be {LIFECYCLE_CFG!r}"
                )
        if raw.get("kind") not in {"fn", "type", "const"}:
            raise FacadeError(f"{item_id}: kind must be fn/type/const")


def _text(value) -> str:
    return value.strip() if isinstance(value, str) else ""


def promotion_errors(items: list[dict], retention) -> list[str]:
    """L4 升档门（纯函数；api1_manifest --promotion-check 复用）：返回违例清单，空 = 过。

    只动源码 API 级 stable——不声称 L0/L1 ABI 冻结、不等同 crates.io 发布。
    1. `stable` 只落无头 core（HEADLESS_CORE_MODULES）；GUI runtime 与 lifecycle 保持
       experimental，并由账本 [retention].modules 显式声明（须与实况恰等、带理由）。
    2. `stable` 须四件证据齐全：spec + [item.evidence] 的 host_test /
       target_compile（aarch64 musl --no-default-features 构建）/ qemu_receipt；
       缺一则留在 experimental。
    3. `stable` 条目的 breaking 项须 successor + migration 说明（N=3 窗口）。
    """
    errors: list[str] = []
    errors.extend(
        f"{item['id']}: unknown module {item['module']!r}（L4 模块须属无头 core 或保留 experimental 集）"
        for item in items
        if item.get("module") not in HEADLESS_CORE_MODULES | RETENTION_MODULES)
    retained_present = sorted(
        {item["module"] for item in items
         if item["module"] in RETENTION_MODULES})
    modules = retention.get("modules") if isinstance(retention, dict) else None
    declared = (set(modules) if isinstance(modules, list)
                and all(isinstance(m, str) for m in modules) else None)
    if retained_present:
        if declared != set(retained_present):
            errors.append(
                f"retention.modules={modules!r} 与 L4 实况保留 experimental 的模块 "
                f"{retained_present} 不恰等（GUI runtime 与 lifecycle 须显式保留 experimental）")
        elif not _text(retention.get("reason")):
            errors.append("retention.reason 缺席")
    elif declared:  # 账本里没有保留模块却仍声明 = 陈旧声明。
        errors.append(
            f"retention.modules={modules!r} 声明了账本中不存在的 L4 模块（陈旧声明）")
    for raw in items:
        item_id = raw["id"]
        if raw.get("stability") != STABLE:
            continue
        if raw["module"] not in HEADLESS_CORE_MODULES:
            errors.append(
                f"{item_id}: {raw['module']} 面保持 experimental（7.3 硬裁决：GUI runtime "
                f"与 lifecycle 不升 stable，首批只含无头 core）")
        if not _text(raw.get("spec")):
            errors.append(f"{item_id}: stable 条目缺 spec（四件证据之首）")
        evidence = raw.get("evidence")
        if not isinstance(evidence, dict):
            errors.append(
                f"{item_id}: stable 条目缺 [item.evidence]（须 host_test/target_compile/"
                f"qemu_receipt 三件，缺则留在 experimental）")
            continue
        for field in EVIDENCE_FIELDS:
            if not _text(evidence.get(field)):
                errors.append(
                    f"{item_id}: evidence.{field} 缺席（stable 须证据齐全，缺则留在 experimental）")
        compile_evidence = _text(evidence.get("target_compile"))
        if compile_evidence and not (
                TARGET_COMPILE_TARGET in compile_evidence
                and TARGET_COMPILE_FLAGS in compile_evidence):
            errors.append(
                f"{item_id}: evidence.target_compile 须为 {TARGET_COMPILE_TARGET} "
                f"{TARGET_COMPILE_FLAGS} 构建")
        for change in raw.get("breaking", []):
            if isinstance(change, dict) and change.get("successor") and not _text(change.get("migration")):
                errors.append(
                    f"{item_id}: stable 条目的 breaking 项缺 migration 说明"
                    f"（successor + 迁移说明 + N=3 窗口）")
    return errors


def source_kind(name: str, module: str) -> str:
    try:
        return infer_source_kind(SDK_SRC_DIR, name, module)
    except ValueError as error:
        raise FacadeError(str(error)) from error


def compare(items: list[dict]) -> None:
    ledger = {item["id"].removeprefix(PREFIX): item for item in items}
    root_source = dict(facade_names())
    lifecycle_source = lifecycle_inventory()
    source = {
        **{
            name: {"module": module, "kind": source_kind(name, module)}
            for name, module in root_source.items()
        },
        **lifecycle_source,
    }
    missing = sorted(set(source) - set(ledger))
    stale = sorted(set(ledger) - set(source))
    drifted = sorted(name for name in set(source) & set(ledger)
                     if ledger[name]["module"] != source[name]["module"])
    kind_drifted = sorted(
        name for name in set(source) & set(ledger)
        if ledger[name]["kind"] != source[name]["kind"]
    )
    details = []
    if missing:
        details.append("missing from ledger: " + ", ".join(missing))
    if stale:
        details.append("absent from berry-sdk facade: " + ", ".join(stale))
    if drifted:
        details.append("module drifted: " + ", ".join(drifted))
    if kind_drifted:
        details.append("kind drifted: " + ", ".join(kind_drifted))
    if details:
        raise FacadeError("; ".join(details))


def run_promotion_gate(data: dict) -> list[dict]:
    """升档门：账本自洽（validate）+ 晋级规则；不做门面对账（升档前置时源码可在途）。"""
    items = l4_items(data)
    if not items:
        raise FacadeError(f"{LEDGER} 无 {PREFIX} 条目——L4 门面零台账")
    validate(items)
    errors = promotion_errors(items, data.get("retention"))
    if errors:
        raise FacadeError("promotion gate: " + "; ".join(errors))
    return items


def check() -> list[dict]:
    data = load_ledger()
    items = l4_items(data)
    if not items:
        raise FacadeError(f"{LEDGER} 无 {PREFIX} 条目——L4 门面零台账")
    validate(items)
    compare(items)
    run_promotion_gate(data)
    return items


def selftest() -> int:
    import tempfile

    # ① 提取形：三形 + pub mod 不计 + 非法名跳过 + 去重保序。
    crate = (
        "pub mod app;\n"
        "pub mod gui;\n"
        "pub use app::{AppContext, CRT0_ANCHOR};\n"
        "pub use gui::session::{Gui, GuiError, VoteHint};\n"
        "pub use metrics::{WindowMetrics as Metrics, ShellKind, 9bad};\n"
        "pub use storage::Storage;\n"
        "pub use window::{AppWindow, AppWindow};\n"
    )
    real_crate = globals()["SDK_CRATE"]
    globals()["SDK_CRATE"] = _Synthetic(crate)
    try:
        names = facade_names()
    finally:
        globals()["SDK_CRATE"] = real_crate
    assert names == [
        ("AppContext", "app"), ("CRT0_ANCHOR", "app"),
        ("Gui", "gui"), ("GuiError", "gui"), ("VoteHint", "gui"),
        ("Metrics", "metrics"), ("ShellKind", "metrics"),
        ("Storage", "storage"),
        ("AppWindow", "window"),
    ], f"提取面漂移: {names}"

    # ②③ 对账/校验全链（合成 tmp 树真跑，真变体逐项拒）。
    real = {"LEDGER": globals()["LEDGER"], "ROOT": globals()["ROOT"],
            "SDK_SRC_DIR": globals()["SDK_SRC_DIR"]}
    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = Path(tmp)
        (tmp_path / "user" / "berry-sdk" / "src").mkdir(parents=True)
        (tmp_path / "user" / "berry-sdk" / "README.md").write_text(
            "spec\n", encoding="utf-8")

        (tmp_path / "user" / "berry-sdk" / "src" / "app.rs").write_text(
            "pub struct AppContext;\npub const CRT0_ANCHOR: u8 = 0;\n", encoding="utf-8")
        (tmp_path / "user" / "berry-sdk" / "src" / "storage.rs").write_text(
            "pub struct Storage;\n", encoding="utf-8")
        (tmp_path / "user" / "berry-sdk" / "src" / "metrics.rs").write_text(
            "pub struct WindowMetrics;\n", encoding="utf-8")
        synthetic = (
            "pub use app::{AppContext, CRT0_ANCHOR};\n"
            "pub use storage::Storage;\n"
        )
        (tmp_path / "user" / "berry-sdk" / "src" / "lib.rs").write_text(
            synthetic, encoding="utf-8")

        def entry(name: str, module: str, **override) -> dict:
            item = {
                "id": f"berry_sdk::{name}", "kind": "type", "module": module,
                "since": SINCE, "channel": "in-tree", "capability": "none",
                "owner": "berry-sdk", "stability": EXPERIMENTAL,
                "spec": SPEC, "breaking": [],
            }
            item.update(override)
            return item

        good = [entry("AppContext", "app"), entry("CRT0_ANCHOR", "app", kind="const"),
                entry("Storage", "storage")]
        globals()["LEDGER"] = _TOML(good)
        globals()["ROOT"] = tmp_path
        globals()["SDK_SRC_DIR"] = tmp_path / "user" / "berry-sdk" / "src"
        globals()["SDK_CRATE"] = tmp_path / "user" / "berry-sdk" / "src" / "lib.rs"
        try:
            # 正面：3 条恰等过。
            assert len(check()) == 3
            # missing：门面多出一个名字。
            (tmp_path / "user" / "berry-sdk" / "src" / "lib.rs").write_text(
                synthetic + "pub use metrics::WindowMetrics;\n",
                encoding="utf-8")
            try:
                check()
            except FacadeError as error:
                assert "missing from ledger: WindowMetrics" in str(error)
            else:
                raise AssertionError("门面多出须 missing 拒")
            # stale：账本多出一条。
            globals()["LEDGER"] = _TOML(good + [entry("Ghost", "gui")])
            (tmp_path / "user" / "berry-sdk" / "src" / "lib.rs").write_text(
                synthetic, encoding="utf-8")
            try:
                check()
            except FacadeError as error:
                assert "absent from berry-sdk facade: Ghost" in str(error)
            else:
                raise AssertionError("账本多出须 stale 拒")
            # 模块漂移。
            globals()["LEDGER"] = _TOML(
                [entry("AppContext", "gui"), entry("CRT0_ANCHOR", "app", kind="const"),
                 entry("Storage", "storage")])
            try:
                check()
            except FacadeError as error:
                assert "module drifted: AppContext" in str(error)
            else:
                raise AssertionError("模块漂移必须红")
            # 源码 kind 漂移：名字/模块仍相同也必须拒绝。
            app_path = tmp_path / "user" / "berry-sdk" / "src" / "app.rs"
            app_text = app_path.read_text(encoding="utf-8")
            app_path.write_text(app_text.replace("pub struct AppContext;", "pub fn AppContext() {}"), encoding="utf-8")
            globals()["LEDGER"] = _TOML(good)
            try:
                check()
            except FacadeError as error:
                assert "kind drifted: AppContext" in str(error)
            else:
                raise AssertionError("L4 kind 漂移必须红")
            finally:
                app_path.write_text(app_text, encoding="utf-8")
            # 校验拒面族（owner/稳定性/模块/kind/重复）。
            base = [entry("AppContext", "app"),
                    entry("CRT0_ANCHOR", "app", kind="const"), entry("Storage", "storage")]
            for mutator, needle in (
                (lambda item: item.update(owner="berry-ui"),
                 "owner must be berry-sdk"),
                # 7.3：无证据的 stable 过不了升档门（条目留在 experimental）。
                (lambda item: item.update(stability=STABLE),
                 "缺 [item.evidence]"),
                (lambda item: item.update(stability="frozen"),
                 "experimental|stable"),
                (lambda item: item.pop("spec"), "spec 缺席"),
                (lambda item: item.update(module="shell"), "unknown module"),
                (lambda item: item.update(kind="macro"), "kind must be fn/type/const"),
            ):
                mutated = [dict(item) for item in base]
                mutator(mutated[0])
                globals()["LEDGER"] = _TOML(mutated)
                try:
                    check()
                except FacadeError as error:
                    assert needle in str(error), f"变异 {needle!r} 未咬: {error}"
                else:
                    raise AssertionError(f"变异 {needle!r} 未拒")
            globals()["LEDGER"] = _TOML(
                good + [entry("Storage", "storage")])
            try:
                check()
            except FacadeError as error:
                assert "duplicate id" in str(error)
            else:
                raise AssertionError("重复 id 必须拒")
            # 零条目 = 零台账红。
            globals()["LEDGER"] = _TOML([])
            try:
                check()
            except FacadeError as error:
                assert "零台账" in str(error)
            else:
                raise AssertionError("零条目必须红")
        finally:
            globals()["LEDGER"] = real["LEDGER"]
            globals()["ROOT"] = real["ROOT"]
            globals()["SDK_SRC_DIR"] = real["SDK_SRC_DIR"]
            globals()["SDK_CRATE"] = real_crate

    # ④ lifecycle target-gated explicit export inventory.  The wildcard in
    # lib.rs must not become root symbols; selected names are checked against
    # the actual berry-libc source and the exact musl cfg.  Mutations cover the
    # four failure classes called out by SDK-2: missing cfg, kind drift, symbol
    # absence, and a host-only cfg that must not be treated as a host export.
    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = Path(tmp)
        (tmp_path / "user" / "berry-sdk" / "src").mkdir(parents=True)
        (tmp_path / "user" / "berry-sdk" / "README.md").write_text(
            "spec\n", encoding="utf-8")
        sdk_lib = tmp_path / "user" / "berry-sdk" / "src" / "lib.rs"
        sdk_lib.write_text(
            '#[cfg(target_env = "musl")]\n'
            "pub mod lifecycle {\n"
            "    pub use berry_libc::lifecycle::*;\n"
            "}\n",
            encoding="utf-8",
        )
        libc_src = tmp_path / "user" / "berry-libc" / "src"
        libc_src.mkdir(parents=True)
        libc_file = libc_src / "lifecycle.rs"
        libc_file.write_text(
            "pub use berry_lifecycle::{HEAD_V1, PAYLOAD_CAP, STATE_VMO_SZ};\n"
            "pub const LC_EV_PAUSE: i32 = 1;\n"
            "pub const LC_EV_RESUME: i32 = 2;\n"
            "pub type LcCallback = extern \"C\" fn(ev: i32);\n"
            "pub enum LcReg { Ok, Absent }\n"
            "pub enum LcSave { Ok, TooLarge, Absent, IoErr }\n"
            "pub enum LcRestore { Fresh, Restored(usize), BadFmt }\n"
            "pub fn lifecycle_register() -> LcReg { LcReg::Absent }\n"
            "pub fn state_save() -> LcSave { LcSave::Absent }\n"
            "pub fn state_restore() -> LcRestore { LcRestore::Fresh }\n"
            "pub fn lifecycle_poll() -> u32 { 0 }\n"
            "pub fn lifecycle_beat() -> u32 { 0 }\n",
            encoding="utf-8",
        )

        def lifecycle_entry(name: str, kind: str) -> dict:
            return {
                "id": f"berry_sdk::lifecycle::{name}", "kind": kind,
                "module": LIFECYCLE_MODULE, "since": SINCE,
                "channel": "in-tree", "capability": "none",
                "owner": "berry-sdk", "stability": EXPERIMENTAL,
                "spec": SPEC, "cfg": LIFECYCLE_CFG, "breaking": [],
            }

        lifecycle_items = [lifecycle_entry(name, kind)
                           for name, kind in LIFECYCLE_EXPORTS]
        # 7.3：lifecycle 保留 experimental 须在账本显式声明（[retention]）。
        lifecycle_retention = {
            "modules": [LIFECYCLE_MODULE], "reason": "lifecycle stays experimental"}
        real = {
            "LEDGER": globals()["LEDGER"], "ROOT": globals()["ROOT"],
            "SDK_CRATE": globals()["SDK_CRATE"],
            "SDK_SRC_DIR": globals()["SDK_SRC_DIR"],
            "BERRY_LIBC_LIFECYCLE": globals()["BERRY_LIBC_LIFECYCLE"],
        }
        globals()["LEDGER"] = _TOML(lifecycle_items, lifecycle_retention)
        globals()["ROOT"] = tmp_path
        globals()["SDK_CRATE"] = sdk_lib
        globals()["SDK_SRC_DIR"] = tmp_path / "user" / "berry-sdk" / "src"
        globals()["BERRY_LIBC_LIFECYCLE"] = libc_file
        try:
            assert len(check()) == len(lifecycle_items)

            # Missing cfg.
            sdk_lib.write_text(
                sdk_lib.read_text(encoding="utf-8").replace(
                    '#[cfg(target_env = "musl")]\n', "", 1),
                encoding="utf-8")
            try:
                check()
            except FacadeError as error:
                assert "target cfg missing" in str(error)
            else:
                raise AssertionError("missing lifecycle cfg must reject")
            sdk_lib.write_text(
                '#[cfg(target_env = "musl")]\n'
                "pub mod lifecycle {\n"
                "    pub use berry_libc::lifecycle::*;\n"
                "}\n",
                encoding="utf-8")

            # Ledger kind drift.
            drifted = copy.deepcopy(lifecycle_items)
            drifted[0]["kind"] = "type"
            globals()["LEDGER"] = _TOML(drifted, lifecycle_retention)
            try:
                check()
            except FacadeError as error:
                assert "kind drifted" in str(error)
            else:
                raise AssertionError("lifecycle kind drift must reject")
            globals()["LEDGER"] = _TOML(lifecycle_items, lifecycle_retention)

            # Symbol absence in the underlying wildcard source.
            source_text = libc_file.read_text(encoding="utf-8")
            libc_file.write_text(
                source_text.replace("pub enum LcSave { Ok, TooLarge, Absent, IoErr }\n", "", 1),
                encoding="utf-8")
            try:
                check()
            except FacadeError as error:
                assert "symbol absent: LcSave" in str(error)
            else:
                raise AssertionError("missing lifecycle symbol must reject")
            libc_file.write_text(source_text, encoding="utf-8")

            # A host-only cfg must not make lifecycle symbols look available.
            sdk_lib.write_text(
                sdk_lib.read_text(encoding="utf-8").replace(
                    '#[cfg(target_env = "musl")]',
                    '#[cfg(target_os = "none")]', 1),
                encoding="utf-8")
            try:
                check()
            except FacadeError as error:
                assert "target cfg drifted" in str(error)
            else:
                raise AssertionError("host-only lifecycle cfg must reject")
        finally:
            globals()["LEDGER"] = real["LEDGER"]
            globals()["ROOT"] = real["ROOT"]
            globals()["SDK_CRATE"] = real["SDK_CRATE"]
            globals()["SDK_SRC_DIR"] = real["SDK_SRC_DIR"]
            globals()["BERRY_LIBC_LIFECYCLE"] = real["BERRY_LIBC_LIFECYCLE"]

    # ⑤ 升档门（7.3 首批 headless core）：stable 只落无头 core 且须四件证据齐全；
    #    GUI runtime 与 lifecycle 显式保留 experimental；sdk_ledger --sync 从不翻级。
    import sdk_ledger as ui_ledger

    target_compile = (
        f"cargo build --target {TARGET_COMPILE_TARGET} "
        f"--manifest-path user/berry-sdk/Cargo.toml {TARGET_COMPILE_FLAGS}")

    def evidence(host_test: str, receipt: str) -> dict:
        return {"host_test": host_test, "target_compile": target_compile,
                "qemu_receipt": receipt}

    def index_of(suffix: str) -> int:
        return next(i for i, item in enumerate(good) if item["id"] == PREFIX + suffix)

    def mutated(suffix: str, **change) -> list[dict]:
        items = copy.deepcopy(good)
        items[index_of(suffix)].update(change)
        return items

    def gate_reject(items: list[dict], ret, needle: str) -> None:
        errors = promotion_errors(items, ret)
        assert any(needle in error for error in errors), f"升档门变异 {needle!r} 未咬: {errors}"

    def check_reject(items: list[dict], ret, needle: str) -> None:
        globals()["LEDGER"] = _TOML(items, ret)
        try:
            check()
        except FacadeError as error:
            assert needle in str(error), f"升档门变异 {needle!r} 未咬: {error}"
        else:
            raise AssertionError(f"升档门变异 {needle!r} 未拒")

    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = Path(tmp)
        sdk_src = tmp_path / "user" / "berry-sdk" / "src"
        sdk_src.mkdir(parents=True)
        (tmp_path / "user" / "berry-sdk" / "README.md").write_text("spec\n", encoding="utf-8")
        (sdk_src / "app.rs").write_text(
            "pub struct AppContext;\npub const CRT0_ANCHOR: u8 = 0;\n", encoding="utf-8")
        (sdk_src / "storage.rs").write_text(
            "pub use berry_fsclient::FsErr;\npub enum StorageErr {}\npub struct Storage;\n",
            encoding="utf-8")
        (sdk_src / "metrics.rs").write_text("pub struct WindowMetrics;\n", encoding="utf-8")
        sdk_lib = sdk_src / "lib.rs"
        sdk_lib.write_text(
            "pub mod app;\n"
            "pub mod storage;\n"
            '#[cfg(feature = "ui")]\n'
            "pub mod metrics;\n"
            '#[cfg(target_env = "musl")]\n'
            "pub mod lifecycle {\n"
            "    pub use berry_libc::lifecycle::*;\n"
            "}\n"
            "pub use app::{AppContext, CRT0_ANCHOR};\n"
            "pub use storage::{FsErr, Storage, StorageErr};\n"
            '#[cfg(feature = "ui")]\n'
            "pub use metrics::{WindowMetrics};\n",
            encoding="utf-8",
        )
        libc_file = tmp_path / "user" / "berry-libc" / "src" / "lifecycle.rs"
        libc_file.parent.mkdir(parents=True)
        libc_file.write_text(
            "pub use berry_lifecycle::{HEAD_V1, PAYLOAD_CAP, STATE_VMO_SZ};\n"
            "pub const LC_EV_PAUSE: i32 = 1;\n"
            "pub const LC_EV_RESUME: i32 = 2;\n"
            'pub type LcCallback = extern "C" fn(ev: i32);\n'
            "pub enum LcReg { Ok, Absent }\n"
            "pub enum LcSave { Ok, TooLarge, Absent, IoErr }\n"
            "pub enum LcRestore { Fresh, Restored(usize), BadFmt }\n"
            "pub fn lifecycle_register() -> LcReg { LcReg::Absent }\n"
            "pub fn state_save() -> LcSave { LcSave::Absent }\n"
            "pub fn state_restore() -> LcRestore { LcRestore::Fresh }\n"
            "pub fn lifecycle_poll() -> u32 { 0 }\n"
            "pub fn lifecycle_beat() -> u32 { 0 }\n",
            encoding="utf-8",
        )
        # sdk_ledger --sync 的写回对象：UI 门面多出一个名字（Ghost），迫使它重写账本。
        ui_src = tmp_path / "user" / "berry-ui" / "src"
        ui_src.mkdir(parents=True)
        (tmp_path / "docs").mkdir()
        (tmp_path / "docs" / "spec.md").write_text("spec\n", encoding="utf-8")
        # 新入账的 UI 名（Ghost←theme）缺省规格须在席，第二次 sync（幂等腿）才过 validate。
        theme_spec = tmp_path / ui_ledger.SPEC_BY_MODULE["theme"]
        theme_spec.parent.mkdir(parents=True, exist_ok=True)
        theme_spec.write_text("theme\n", encoding="utf-8")
        (ui_src / "layout.rs").write_text("pub struct Rect { pub x: u32 }\n", encoding="utf-8")
        (ui_src / "theme.rs").write_text("pub struct Ghost;\n", encoding="utf-8")
        (ui_src / "sdk.rs").write_text(
            "pub use crate::layout::Rect;\npub use crate::theme::Ghost;\n", encoding="utf-8")

        headless = [
            entry("AppContext", "app", stability=STABLE,
                  evidence=evidence("app::tests::app_context_exposes_entry", "APP ok n=10")),
            entry("CRT0_ANCHOR", "app", kind="const", stability=STABLE,
                  evidence=evidence("app::entry_tests", "APP ok n=10")),
            entry("FsErr", "storage", stability=STABLE,
                  evidence=evidence("storage::runtime", "smoke-desktop-data")),
            entry("Storage", "storage", stability=STABLE,
                  evidence=evidence("storage::runtime", "smoke-desktop-data")),
            entry("StorageErr", "storage", stability=STABLE,
                  evidence=evidence("storage::tests", "smoke-desktop-data")),
        ]
        good = headless + [entry("WindowMetrics", "metrics")] + [
            lifecycle_entry(name, kind) for name, kind in LIFECYCLE_EXPORTS]
        retention = {"modules": ["lifecycle", "metrics"],
                     "reason": "GUI runtime and lifecycle stay experimental"}
        ui_item = {"id": "berry_ui::sdk::Rect", "kind": "type", "module": "layout",
                   "since": "F2", "channel": "in-tree", "capability": "none",
                   "owner": "berry-ui", "stability": STABLE, "spec": "docs/spec.md",
                   "breaking": []}
        real = {
            "LEDGER": globals()["LEDGER"], "ROOT": globals()["ROOT"],
            "SDK_CRATE": globals()["SDK_CRATE"], "SDK_SRC_DIR": globals()["SDK_SRC_DIR"],
            "BERRY_LIBC_LIFECYCLE": globals()["BERRY_LIBC_LIFECYCLE"],
        }
        globals()["LEDGER"] = _TOML(good, retention)
        globals()["ROOT"] = tmp_path
        globals()["SDK_CRATE"] = sdk_lib
        globals()["SDK_SRC_DIR"] = sdk_src
        globals()["BERRY_LIBC_LIFECYCLE"] = libc_file
        try:
            # 正面：5 项无头 core stable + GUI/lifecycle experimental 恰等过检。
            assert len(check()) == len(good)
            assert promotion_errors(good, retention) == []
            # stable 无 spec。
            no_spec = mutated("AppContext")
            del no_spec[index_of("AppContext")]["spec"]
            check_reject(no_spec, retention, "spec 缺席")
            gate_reject(no_spec, retention, "stable 条目缺 spec")  # 纯门（api1_manifest 委派路径）
            # GUI 项 stable / lifecycle 项 stable。
            check_reject(mutated("WindowMetrics", stability=STABLE,
                                 evidence=evidence("metrics test", "receipt")),
                         retention, "保持 experimental")
            check_reject(mutated("lifecycle::lifecycle_register", stability=STABLE,
                                 evidence=evidence("lifecycle test", "receipt")),
                         retention, "保持 experimental")
            # 缺 target 证据：整表缺席 / target_compile 空 / 非 musl --no-default-features。
            no_evidence = mutated("AppContext")
            del no_evidence[index_of("AppContext")]["evidence"]
            check_reject(no_evidence, retention, "缺 [item.evidence]")
            gate_reject(mutated("AppContext", evidence={
                "host_test": "t", "qemu_receipt": "r", "target_compile": ""}),
                retention, "evidence.target_compile 缺席")
            gate_reject(mutated("AppContext", evidence={
                "host_test": "t", "qemu_receipt": "r",
                "target_compile": "cargo build --target x86_64-unknown-linux-gnu"}),
                retention, "须为 aarch64-unknown-linux-musl")
            gate_reject(mutated("AppContext", evidence={
                "target_compile": target_compile, "qemu_receipt": "r"}),
                retention, "evidence.host_test 缺席")
            gate_reject(mutated("AppContext", evidence={
                "host_test": "t", "target_compile": target_compile}),
                retention, "evidence.qemu_receipt 缺席")
            # L4 不冻结；breaking 须 successor + migration。
            check_reject(mutated("AppContext", stability="frozen"), retention,
                         "experimental|stable")
            gate_reject(mutated("AppContext", breaking=[{"successor": "AppContext2"}]),
                        retention, "缺 migration")
            assert promotion_errors(
                mutated("AppContext", breaking=[{"successor": "AppContext2",
                                                 "migration": "docs/migration.md"}]),
                retention) == []
            # retention 声明漂移：缺模块 / 缺理由 / 陈旧声明。
            gate_reject(good, {"modules": ["lifecycle"], "reason": "x"}, "不恰等")
            gate_reject(good, {"modules": ["lifecycle", "metrics"], "reason": ""},
                        "retention.reason 缺席")
            gate_reject(headless, {"modules": ["gui"], "reason": "x"}, "陈旧声明")
            assert promotion_errors(headless, None) == []
        finally:
            for key, value in real.items():
                globals()[key] = value

        # --sync 不翻级：(a) 写回路径 toml_text 逐字段保留档位/evidence/retention；
        # (b) 真 sync（门面多出 Ghost 迫使写回）后 L4 条目深等、幂等、升档门照样过；
        # (c) 守卫有牙——保留条目档位被改即拒。
        meta = {"channel_vocab": ["in-tree"], "stability_vocab": [STABLE, EXPERIMENTAL],
                "capability_vocab": ["none"], "owner": "berry-ui"}
        ledger_file = tmp_path / "sdk_api.toml"
        ledger_file.write_text(
            ui_ledger.toml_text(meta, [ui_item] + good, retention), encoding="utf-8")
        # toml_text 按 id 定序，比较按 id 归一（逐字段深等）。
        def by_id_map(data: dict) -> dict:
            return {item["id"]: item for item in l4_items(data)}

        reparsed = tomllib.loads(ledger_file.read_text(encoding="utf-8"))
        assert by_id_map(reparsed) == {item["id"]: item for item in good}, \
            "toml_text 写回须逐字段保留 L4 档位与证据"
        assert reparsed["retention"] == retention
        real_ui = {"LEDGER": ui_ledger.LEDGER, "SDK": ui_ledger.SDK,
                   "SRC_DIR": ui_ledger.SRC_DIR, "ROOT": ui_ledger.ROOT}
        ui_ledger.LEDGER = ledger_file
        ui_ledger.SDK = ui_src / "sdk.rs"
        ui_ledger.SRC_DIR = ui_src
        ui_ledger.ROOT = tmp_path
        try:
            assert ui_ledger.sync() == (1, 0, 0)
            synced = tomllib.loads(ledger_file.read_text(encoding="utf-8"))
            assert by_id_map(synced) == {item["id"]: item for item in good}, \
                "--sync 翻动了 L4 稳定性档位或证据"
            assert synced["retention"] == retention
            assert any(item["id"] == "berry_ui::sdk::Ghost" for item in synced["item"])
            assert ui_ledger.sync() == (0, 0, 0), "--sync 须幂等"
            for key, value in (("LEDGER", ledger_file), ("ROOT", tmp_path),
                               ("SDK_CRATE", sdk_lib), ("SDK_SRC_DIR", sdk_src),
                               ("BERRY_LIBC_LIFECYCLE", libc_file)):
                globals()[key] = value
            try:
                assert len(check()) == len(good)
            finally:
                for key, value in real.items():
                    globals()[key] = value
            flipped = copy.deepcopy(good)
            flipped[index_of("AppContext")]["stability"] = EXPERIMENTAL
            try:
                ui_ledger.assert_sync_keeps_levels(good, flipped)
            except ui_ledger.LedgerError as error:
                assert "AppContext" in str(error), error
            else:
                raise AssertionError("会翻级的 sync 必须被守卫拒")
            ui_ledger.assert_sync_keeps_levels(good, list(good))
        finally:
            for key, value in real_ui.items():
                setattr(ui_ledger, key, value)

    print("sdk_facade_ledger selftest: 9 腿全绿（提取形/恰等对账/模块与 kind 漂移/拒面族/生命周期 cfg 与符号变异/升档门变异与 sync 不翻级）")
    return 0


class _SyntheticSdk:
    pass


class _Synthetic(_SyntheticSdk):
    """SDK_CRATE 的合成替身（read_text 协议面）。"""

    def __init__(self, text: str):
        self._text = text

    def read_text(self, encoding: str = "utf-8") -> str:
        return self._text


class _TOML(_SyntheticSdk):
    """LEDGER 的合成替身（read_text 吐 TOML 文本）。

    条目的 dict 型附加字段（stable 的 [item.evidence]）落成 `[item.<key>]` 子表，
    `breaking` 非空时逐项序列化，`retention` 落成顶层 `[retention]` 表。
    """

    def __init__(self, items: list[dict], retention: dict | None = None):
        esc = lambda v: str(v).replace("\\", "\\\\").replace('"', '\\"')  # noqa: E731
        lines = [
            "# synthetic",
            "[meta]",
            "format = 1",
            'owner = "berry-ui"',
            "",
        ]
        for item in items:
            lines.append("[[item]]")
            for key in ("id", "kind", "module", "since", "channel",
                        "capability", "owner", "stability", "spec"):
                if key in item:
                    lines.append(f'{key} = "{esc(item[key])}"')
            if "cfg" in item:
                lines.append(f'cfg = "{esc(item["cfg"])}"')
            breaking = item.get("breaking", [])
            if breaking:
                lines.append("breaking = [")
                for change in breaking:
                    fields = ", ".join(f'{k} = "{esc(v)}"' for k, v in change.items())
                    lines.append(f"    {{ {fields} }},")
                lines.append("]")
            else:
                lines.append("breaking = []")
            for table in sorted(k for k, v in item.items() if isinstance(v, dict)):
                lines.append(f"[item.{table}]")
                for key in sorted(item[table]):
                    lines.append(f'{key} = "{esc(item[table][key])}"')
            lines.append("")
        if retention is not None:
            lines.append("[retention]")
            lines.append("modules = [" + ", ".join(f'"{m}"' for m in retention["modules"]) + "]")
            lines.append(f'reason = "{esc(retention["reason"])}"')
            lines.append("")
        self._text = "\n".join(lines) + "\n"

    def read_text(self, encoding: str = "utf-8") -> str:
        return self._text

    def is_file(self) -> bool:
        return True


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--selftest", action="store_true")
    parser.add_argument("--promotion-check", action="store_true",
                        help="只跑升档门（stable 四件证据 + GUI/lifecycle 保留 experimental；"
                             "只检查，不升档）")
    args = parser.parse_args()
    if args.selftest:
        selftest()
    if args.check:
        items = check()
        by_module: dict[str, int] = {}
        for item in items:
            by_module[item["module"]] = by_module.get(item["module"], 0) + 1
        stable = [item for item in items if item["stability"] == STABLE]
        print(f"sdk facade ledger: PASS ({len(items)} berry_sdk:: entries: "
              f"{len(stable)} stable, {len(items) - len(stable)} experimental)")
        for module in sorted(by_module):
            print(f"  {module}: {by_module[module]}")
        return 0
    if args.promotion_check:
        items = run_promotion_gate(load_ledger())
        stable = sorted(
            item["id"].removeprefix(PREFIX) for item in items
            if item["stability"] == STABLE)
        retained = sorted(
            {item["module"] for item in items
             if item["stability"] != STABLE
             and item["module"] not in HEADLESS_CORE_MODULES})
        print(f"promotion gate: {len(stable)} stable headless-core source API items "
              f"({', '.join(stable)}); {len(items) - len(stable)} experimental; "
              f"retained experimental modules: {', '.join(retained)}; "
              f"no L0/L1 ABI freeze or crates.io release claim; no upgrade performed")
        return 0
    if not args.selftest:
        parser.error("choose --check, --selftest or --promotion-check")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (FacadeError, OSError, tomllib.TOMLDecodeError) as error:
        print(f"sdk facade ledger: FAIL: {error}", file=sys.stderr)
        raise SystemExit(1)
