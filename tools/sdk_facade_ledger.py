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

稳定性：全部 experimental（L4 面未定稿；与账本 meta 词表一致，
勿在未定稿前升 stable）。owner=berry-sdk（与 berry-ui 面分属两主）。
spec = `user/berry-sdk/README.md`（门面自述文档）。

用法：
  python3 tools/sdk_facade_ledger.py --check    # CI 对账（双向 100%）
  python3 tools/sdk_facade_ledger.py --selftest # 合成变异自检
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
MODULES = {"app", "gui", "metrics", "storage", "window"}
LIFECYCLE_MODULE = "lifecycle"
LIFECYCLE_CFG = 'target_env = "musl"'
SINCE = "api1"
STABILITY = "experimental"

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


def load_items() -> list[dict]:
    data = tomllib.loads(LEDGER.read_text(encoding="utf-8"))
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
        if raw.get("stability") != STABILITY:
            raise FacadeError(f"{item_id}: L4 面未定稿，stability must be "
                               f"{STABILITY}（升档须先定稿）")
        if lifecycle_item:
            if raw.get("module") != LIFECYCLE_MODULE:
                raise FacadeError(f"{item_id}: lifecycle item module must be lifecycle")
            if raw.get("cfg") != LIFECYCLE_CFG:
                raise FacadeError(
                    f"{item_id}: lifecycle cfg must be {LIFECYCLE_CFG!r}"
                )
        if raw.get("kind") not in {"fn", "type", "const"}:
            raise FacadeError(f"{item_id}: kind must be fn/type/const")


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


def check() -> list[dict]:
    items = load_items()
    if not items:
        raise FacadeError(f"{LEDGER} 无 {PREFIX} 条目——L4 门面零台账")
    validate(items)
    compare(items)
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
                "owner": "berry-sdk", "stability": STABILITY,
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
                (lambda item: item.update(stability="stable"),
                 "stability must be experimental"),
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
                "owner": "berry-sdk", "stability": STABILITY,
                "spec": SPEC, "cfg": LIFECYCLE_CFG, "breaking": [],
            }

        lifecycle_items = [lifecycle_entry(name, kind)
                           for name, kind in LIFECYCLE_EXPORTS]
        real = {
            "LEDGER": globals()["LEDGER"], "ROOT": globals()["ROOT"],
            "SDK_CRATE": globals()["SDK_CRATE"],
            "SDK_SRC_DIR": globals()["SDK_SRC_DIR"],
            "BERRY_LIBC_LIFECYCLE": globals()["BERRY_LIBC_LIFECYCLE"],
        }
        globals()["LEDGER"] = _TOML(lifecycle_items)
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
            globals()["LEDGER"] = _TOML(drifted)
            try:
                check()
            except FacadeError as error:
                assert "kind drifted" in str(error)
            else:
                raise AssertionError("lifecycle kind drift must reject")
            globals()["LEDGER"] = _TOML(lifecycle_items)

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

    print("sdk_facade_ledger selftest: 8 腿全绿（提取形/恰等对账/模块与 kind 漂移/拒面族/生命周期 cfg 与符号变异）")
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
    """LEDGER 的合成替身（read_text 吐 TOML 文本）。"""

    def __init__(self, items: list[dict]):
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
                value = str(item[key]).replace("\\", "\\\\").replace('"', '\\"')
                lines.append(f'{key} = "{value}"')
            if "cfg" in item:
                value = str(item["cfg"]).replace("\\", "\\\\").replace('"', '\\"')
                lines.append(f'cfg = "{value}"')
            lines.append("breaking = []")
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
    args = parser.parse_args()
    if args.selftest:
        selftest()
    if args.check:
        items = check()
        by_module: dict[str, int] = {}
        for item in items:
            by_module[item["module"]] = by_module.get(item["module"], 0) + 1
        print(f"sdk facade ledger: PASS ({len(items)} berry_sdk:: entries, "
              f"全部 experimental)")
        for module in sorted(by_module):
            print(f"  {module}: {by_module[module]}")
        return 0
    if not args.selftest:
        parser.error("choose --check or --selftest")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (FacadeError, OSError, tomllib.TOMLDecodeError) as error:
        print(f"sdk facade ledger: FAIL: {error}", file=sys.stderr)
        raise SystemExit(1)
