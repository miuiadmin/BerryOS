#!/usr/bin/env python3
"""BerryUI SDK API ledger guard (SDK-S0).

The machine-readable truth is tools/sdk_api.toml. This script:

1. validates schema, vocabularies, owner, spec links, and breaking history;
2. extracts the curated public names from user/berry-ui/src/sdk.rs;
3. requires 100% facade coverage in both directions;
4. generates the availability matrix inside
   docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md;
5. `--sync` re-aligns the ledger with the facade: names the facade exports and the ledger
   lacks are appended (kind inferred from the source definition, module from the re-export,
   spec/stability/since from the per-module table), ledger names the facade no longer
   exports are dropped. Existing entries keep their fields. `--sync` never changes a
   retained entry's stability level, its `[item.evidence]`, or the top-level `[retention]`
   table (slices 7.3/7.4: promotion is an explicit ledger edit gated by
   `sdk_facade_ledger.py --promotion-check`).

The facade is the compiled module `user/berry-ui/src/sdk.rs` (2026-12-03: it used to be an
uncompiled file listing an unshipped foundation line; that listing lives in git history).

Use `--sync` after adding or removing a facade name, then `--write`; use `--check` in CI.
"""

from __future__ import annotations

import argparse
import re
import sys
try:
    import tomllib
except ImportError:
    print("sdk ledger: FAIL: 需要 Python ≥3.11（标准库 tomllib）——macOS 自带的 /usr/bin/python3 是 3.9.6，"
          "用 brew python3 或别的 3.11 以上版本（仓的 Python 地板见 tools/floor-check.sh）", file=sys.stderr)
    sys.exit(1)
from pathlib import Path

from sdk_kind import direct_kind, source_kind as infer_source_kind

ROOT = Path(__file__).resolve().parents[1]
LEDGER = ROOT / "tools/sdk_api.toml"
SDK = ROOT / "user/berry-ui/src/sdk.rs"

# 第二面（L4）：berry-sdk 门面条目共用本账本文件；对账器独立成
# tools/sdk_facade_ledger.py。本器只认/只对 berry_ui::sdk:: 面，
# 但校验全账本：两个前缀各按各的词表/属主执法，防串面错账。
UI_PREFIX = "berry_ui::sdk::"
SDK_PREFIX = "berry_sdk::"
SDK_MODULES = {"app", "gui", "lifecycle", "metrics", "reload", "storage", "time", "window"}
LIFECYCLE_CFG = 'target_env = "musl"'
# 切片 7.3：L4 面只认两档。stable 的证据/保留 experimental 规则单源在
# tools/sdk_facade_ledger.py（--check 与 --promotion-check 执法），这里只钉词表。
L4_STABILITY = ("experimental", "stable")
SRC_DIR = ROOT / "user/berry-ui/src"
DOC = ROOT / "docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md"
BEGIN = "<!-- BEGIN generated:sdk-availability -->"
END = "<!-- END generated:sdk-availability -->"


class LedgerError(Exception):
    pass


MODULES = {
    "desc", "diagnostic", "gesture", "layout", "metrics", "navigation", "nav_stack", "pull_refresh", "swipe", "text_area",
    "theme", "text_input", "sem", "widgets", "crate", "sdk",
    # 现役编译面（2026-12-03 账本改指门面之后新增的来源模块）。
    "shell", "pattern", "step", "text_edit", "hit", "frame", "damage", "vector",
    # 显示适配与设计令牌底座第三步（2026-12-04）：设计令牌单源模块。
    "tokens",
    # 第四步（2026-12-05）：逐行装页。
    "flow",
}

# --sync 给新入账的名字补缺省字段：规格与稳定性按来源模块取。
SPEC_BY_MODULE = {
    "shell": "docs/BerryUI-Shell组件包-v1.0.md",
    "pattern": "docs/BerryUI-TriPlatformControls-v1.15.md",
    "swipe": "docs/BerryUI-TriPlatformControls-v1.15.md",
    "theme": "docs/BerryUI-TriPlatformControls-v1.15.md",
    "step": "docs/GUI-6实施设计草案-v1.0.md",
    "text_edit": "docs/BerryUI-GUIT1TextFieldFoundationBeforeIME-v1.0.md",
    "vector": "docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md",
    "tokens": "docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md",
    "flow": "docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md",
}
DEFAULT_SPEC = "docs/BerryUI-F2核心盘点-v1.0.md"
# 组件包还是实验档；其余名字应用已经在用，按稳定档入账。
STABILITY_BY_MODULE = {"shell": "experimental"}
# 入账时间（不等于名字存在的时间）：现役编译面是 2026-12-03 这一刀入账的。
SYNC_SINCE = "S3"


def exported_name(part: str) -> str | None:
    part = part.strip()
    if not part or part.startswith("//") or part.startswith("#"):
        return None
    # `path::Name as Exported` exports only the alias; without `as`, the last
    # path segment is the facade name.
    if " as " in part:
        name = part.rsplit(" as ", 1)[1].strip()
    else:
        name = part.rsplit("::", 1)[-1].strip()
    return name if re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", name) else None


def selftest() -> int:
    """自检合成腿（design_ledger --selftest 同款风格；零真仓依赖——合成
    sdk.rs+TOML+doc tmp 树直调 validate/compare_facade/check_doc 全链）。

    覆盖面：
      1. exported_name 三形（裸路径/别名/非法名与注释跳过）；
      2. public_facade_names 提取（crate:: 路径/花括号组/非 crate re-export/
         fn/struct/enum/type/const/trait 声明面 + 去重保序）；
      3. validate 全链：合成最小合规 TOML 过检，单点变异（meta.format/
         owner/id 前缀/重复 id/kind/module/channel/capability/stability/
         spec 缺件/breaking 空/deprecated 无后继）逐项拒面文案钉板；
      4. compare_facade 双向对账（sdk.rs 多出 = missing、ledger 多出 =
         stale、恰等过）；
      5. matrix 黄金行形（id 定序 + 表头）；
      6. write_doc→check_doc 往返（fresh 过、漂移红、markers 缺失拒）。
    """
    import tempfile

    # ① exported_name 三形。
    assert exported_name("layout::Rect") == "Rect"
    assert exported_name("layout::Rect as UiRect") == "UiRect"
    assert exported_name("  Rect ") == "Rect"
    assert exported_name("// comment") is None
    assert exported_name("") is None
    assert exported_name("bad-name") is None
    assert exported_name("9start") is None
    assert exported_name("theme::Color as 9bad") is None

    # ② public_facade_names 提取（合成 sdk.rs 全形态）。
    sdk_src = (
        "pub use crate::layout::{Rect, Edge as UiEdge};\n"
        "pub use crate::theme::Palette;\n"
        "pub use external_crate::Ext;\n"
        "pub fn make_rect() -> Rect { Rect }\n"
        "pub const MAX: u32 = 4;\n"
        "pub struct Marker;\n"
        "pub enum Kind { A }\n"
        "pub type Alias = u8;\n"
        "pub trait Draw {}\n"
        "pub const fn helper() {}\n"
        "fn private_thing() {}\n"
        "pub use crate::layout::Rect;\n"  # 重复——去重保序
    )
    real_sdk = globals()["SDK"]
    globals()["SDK"] = _SyntheticSdk(sdk_src)
    try:
        names = public_facade_names()
    finally:
        globals()["SDK"] = real_sdk
    assert names == [
        "Rect", "UiEdge", "Palette", "Ext",
        "make_rect", "MAX", "Marker", "Kind", "Alias", "Draw", "helper",
    ], f"提取面漂移: {names}"

    # ③④ validate + compare_facade 全链（合成 tmp 树真跑）。
    spec_rel = "docs/spec.md"
    items = [
        {"id": "berry_ui::sdk::Draw", "kind": "fn", "module": "theme",
         "since": "F2", "channel": "in-tree", "capability": "none",
         "owner": "berry-ui", "stability": "stable", "spec": spec_rel,
         "breaking": []},
        {"id": "berry_ui::sdk::Rect", "kind": "type", "module": "layout",
         "since": "F2", "channel": "in-tree", "capability": "none",
         "owner": "berry-ui", "stability": "stable", "spec": spec_rel,
         "breaking": []},
    ]

    def item_toml(entries, retention=None) -> str:
        lines = [
            "[meta]",
            "format = 1",
            'owner = "berry-ui"',
            'channel_vocab = ["in-tree", "sdk"]',
            'stability_vocab = ["stable", "deprecated"]',
            'capability_vocab = ["none", "gpu"]',
            "",
        ]
        for entry in entries:
            lines.append("[[item]]")
            lines.append(f'id = "{entry["id"]}"')
            lines.append(f'kind = "{entry["kind"]}"')
            lines.append(f'module = "{entry["module"]}"')
            lines.append(f'since = "{entry["since"]}"')
            lines.append(f'channel = "{entry["channel"]}"')
            lines.append(f'capability = "{entry["capability"]}"')
            lines.append(f'owner = "{entry["owner"]}"')
            lines.append(f'stability = "{entry["stability"]}"')
            lines.append(f'spec = "{entry["spec"]}"')
            lines.append("breaking = []")
            for key, value in sorted(entry.items()):  # stable 证据子表（7.3）
                if isinstance(value, dict):
                    lines.append(f"[item.{key}]")
                    for field in sorted(value):
                        lines.append(f'{field} = "{value[field]}"')
        if retention is not None:
            lines.append("[retention]")
            lines.append("modules = [" + ", ".join(f'"{m}"' for m in retention["modules"]) + "]")
            lines.append(f'reason = "{retention["reason"]}"')
        return "\n".join(lines) + "\n"

    import sdk_ledger as mod

    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = Path(tmp)
        # spec 文件须在 ROOT 下真实存在（validate 查 is_file）。
        (tmp_path / spec_rel).parent.mkdir(parents=True, exist_ok=True)
        (tmp_path / spec_rel).write_text("spec\n", encoding="utf-8")
        ledger = tmp_path / "sdk_api.toml"
        ledger.write_text(item_toml(items), encoding="utf-8")
        sdk_file = tmp_path / "sdk.rs"
        sdk_file.write_text(
            "pub use crate::layout::Rect;\n"
            "pub use crate::theme::Draw;\n",
            encoding="utf-8",
        )
        doc = tmp_path / "doc.md"
        doc.write_text(
            "head\n" + BEGIN + "\nold\n" + END + "\ntail\n", encoding="utf-8",
        )
        real = {
            "LEDGER": mod.LEDGER, "SDK": mod.SDK, "DOC": mod.DOC,
            "ROOT": mod.ROOT,
        }
        mod.LEDGER = ledger
        mod.SDK = sdk_file
        mod.DOC = doc
        mod.ROOT = tmp_path
        try:
            # 正面：合成最小合规 2 条过检 + 双向对账恰等 + doc 往返。
            loaded = mod.validate(mod.load())
            assert len(loaded) == 2
            mod.compare_facade(loaded)
            mod.write_doc(loaded)
            mod.check_doc(loaded)
            text = doc.read_text(encoding="utf-8")
            assert text.startswith("head\n") and text.endswith("tail\n")

            # ⑤ matrix 黄金行形（id 定序 Draw < Rect 字典序）。
            matrix_text = mod.matrix(loaded)
            lines_out = matrix_text.splitlines()
            assert lines_out[0] == "| API | kind | since | channel | stability | spec |"
            assert lines_out[1] == "|---|---|---|---|---|---|"
            assert lines_out[2].startswith("| `berry_ui::sdk::Draw` | fn | F2 |")
            assert lines_out[3].startswith("| `berry_ui::sdk::Rect` | type | F2 |")

            # ④ compare_facade 双向：sdk.rs 多出 = missing。
            sdk_file.write_text(
                "pub use crate::layout::Rect;\n"
                "pub use crate::theme::Draw;\n"
                "pub use crate::extra::Ghost;\n",
                encoding="utf-8",
            )
            try:
                mod.compare_facade(loaded)
            except mod.LedgerError as error:
                assert "missing from ledger: Ghost" in str(error)
            else:
                raise AssertionError("facade 多出须 missing 拒")
            # ledger 多出 = stale。
            sdk_file.write_text(
                "pub use crate::layout::Rect;\n", encoding="utf-8",
            )
            try:
                mod.compare_facade(loaded)
            except mod.LedgerError as error:
                assert "absent from sdk.rs facade: Draw" in str(error)
            else:
                raise AssertionError("ledger 多出须 stale 拒")
            # 恢复恰等 + doc 漂移腿。
            sdk_file.write_text(
                "pub use crate::layout::Rect;\n"
                "pub use crate::theme::Draw;\n",
                encoding="utf-8",
            )
            mod.compare_facade(loaded)
            drifted = [dict(entry) for entry in items]
            drifted[0]["stability"] = "deprecated"
            try:
                mod.check_doc(drifted)
            except mod.LedgerError as error:
                assert "stale" in str(error)
            else:
                raise AssertionError("check_doc 漂移必须红")
            # markers 缺失拒。
            doc.write_text("no markers here\n", encoding="utf-8")
            try:
                mod.check_doc(loaded)
            except mod.LedgerError as error:
                assert "markers" in str(error)
            else:
                raise AssertionError("markers 缺失必须拒")

            # ③ validate 拒面族（单点变异逐项钉文案）。
            def expect_reject(toml_text: str, needle: str):
                ledger.write_text(toml_text, encoding="utf-8")
                try:
                    mod.validate(mod.load())
                except (mod.LedgerError, tomllib.TOMLDecodeError) as error:
                    assert needle in str(error), (
                        f"变异 {needle!r} 未咬: {error}"
                    )
                else:
                    raise AssertionError(f"变异 {needle!r} 未拒")

            good = item_toml(items)
            expect_reject(good.replace("format = 1", "format = 2", 1),
                          "meta.format must be 1")
            expect_reject(good.replace('owner = "berry-ui"', 'owner = "x"', 1),
                          "meta.owner must be berry-ui")
            expect_reject(
                good.replace('id = "berry_ui::sdk::Rect"',
                             'id = "core::Rect"', 1),
                "id invalid",
            )
            expect_reject(
                good.replace('kind = "type"', 'kind = "macro"', 1),
                "kind must be fn/type/const",
            )
            expect_reject(
                good.replace('module = "layout"', 'module = "ghost"', 1),
                "unknown module",
            )
            expect_reject(
                good.replace('channel = "in-tree"', 'channel = "udp"', 1),
                "unknown channel",
            )
            expect_reject(
                good.replace('capability = "none"', 'capability = "tpu"', 1),
                "unknown capability",
            )
            expect_reject(
                good.replace('stability = "stable"', 'stability = "beta"', 1),
                "unknown stability",
            )
            expect_reject(
                good.replace('spec = "docs/spec.md"', 'spec = "docs/none.md"', 1),
                "spec missing",
            )
            expect_reject(good.replace("breaking = []", "", 1),
                          "missing: breaking")
            # 重复 id。
            dup = good.replace(
                'id = "berry_ui::sdk::Rect"',
                'id = "berry_ui::sdk::Draw"', 1)
            expect_reject(dup, "duplicate id")
            # deprecated 无后继。
            dep = good.replace(
                'stability = "stable"', 'stability = "deprecated"', 1)
            expect_reject(dep, "deprecated item lacks successor")
            # 空 since。
            expect_reject(good.replace('since = "F2"', 'since = ""', 1),
                          "since empty")
        finally:
            mod.LEDGER = real["LEDGER"]
            mod.SDK = real["SDK"]
            mod.DOC = real["DOC"]
            mod.ROOT = real["ROOT"]

    # ⑦ --sync 对齐：合成门面 + 合成源码树 + 合成账本。
    real_src = mod.SRC_DIR
    real_root = mod.ROOT
    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = Path(tmp)
        (tmp_path / "docs").mkdir()
        (tmp_path / spec_rel).write_text("spec\n", encoding="utf-8")
        (tmp_path / mod.DEFAULT_SPEC).write_text("core\n", encoding="utf-8")
        (tmp_path / mod.SPEC_BY_MODULE["shell"]).write_text("shell\n", encoding="utf-8")
        (tmp_path / "user" / "berry-sdk" / "src").mkdir(parents=True)
        (tmp_path / "user" / "berry-sdk" / "README.md").write_text("sdk\n", encoding="utf-8")
        sdk_src = tmp_path / "user" / "berry-sdk" / "src"
        (sdk_src / "app.rs").write_text(
            "pub struct AppContext;\npub const CRT0_ANCHOR: u8 = 0;\n", encoding="utf-8")
        (sdk_src / "storage.rs").write_text("pub struct Storage;\n", encoding="utf-8")
        (sdk_src / "metrics.rs").write_text("pub struct WindowMetrics;\n", encoding="utf-8")
        src = tmp_path / "src"
        src.mkdir()
        (src / "lib.rs").write_text("pub const fn vp(v: u32) -> u32 { v }\n", encoding="utf-8")
        (src / "shell.rs").write_text(
            "pub const TOP: u32 = 1;\npub struct Bar;\npub fn build() {}\n"
            "pub use crate::pattern::NavItem as TabItem;\n",
            encoding="utf-8",
        )
        (src / "pattern.rs").write_text("pub struct NavItem { pub icon: u16 }\n", encoding="utf-8")
        ledger = tmp_path / "sdk_api.toml"
        keep = dict(items[1], id="berry_ui::sdk::Bar", module="shell", stability="experimental")
        # 7.3：AppContext 是带证据的 stable（无头 core 首批）——sync 必须原样保留。
        stable_evidence = {
            "host_test": "app::tests::app_context_exposes_entry",
            "target_compile": "cargo build --target aarch64-unknown-linux-musl --no-default-features",
            "qemu_receipt": "APP ok n=10",
        }
        l4_items = [
            {"id": "berry_sdk::AppContext", "kind": "type", "module": "app",
             "since": "api1", "channel": "in-tree", "capability": "none",
             "owner": "berry-sdk", "stability": "stable",
             "spec": "user/berry-sdk/README.md", "breaking": [],
             "evidence": dict(stable_evidence)},
            {"id": "berry_sdk::Storage", "kind": "type", "module": "storage",
             "since": "api1", "channel": "in-tree", "capability": "none",
             "owner": "berry-sdk", "stability": "experimental",
             "spec": "user/berry-sdk/README.md", "breaking": []},
            {"id": "berry_sdk::WindowMetrics", "kind": "type", "module": "metrics",
             "since": "api1", "channel": "in-tree", "capability": "none",
             "owner": "berry-sdk", "stability": "experimental",
             "spec": "user/berry-sdk/README.md", "breaking": []},
        ]
        # 同名而来源模块变了：TOP 在旧账里记在 theme 名下（地基线的同名物），对齐后改挂 shell。
        stale_top = dict(items[0], id="berry_ui::sdk::TOP", kind="const", module="theme", since="F4")
        ghost = dict(items[0], id="berry_ui::sdk::Ghost")
        l4_retention = {"modules": ["metrics"], "reason": "GUI runtime stays experimental"}
        ledger.write_text(
            item_toml([keep, stale_top, ghost] + l4_items, l4_retention).replace(
                'stability_vocab = ["stable", "deprecated"]',
                'stability_vocab = ["experimental", "stable", "deprecated"]'),
            encoding="utf-8",
        )
        sdk_file = tmp_path / "sdk.rs"
        sdk_file.write_text(
            "pub use crate::shell::{TOP, Bar, build, TabItem};\npub use crate::vp;\n",
            encoding="utf-8",
        )
        mod.LEDGER = ledger
        mod.SDK = sdk_file
        mod.SRC_DIR = src
        mod.ROOT = tmp_path
        try:
            assert mod.facade_origin() == [
                ("TOP", "shell"), ("Bar", "shell"), ("build", "shell"), ("TabItem", "shell"), ("vp", "crate"),
            ], mod.facade_origin()
            added, rebound, dropped = mod.sync()
            assert (added, rebound, dropped) == (4, 1, 1), (added, rebound, dropped)
            synced = mod.validate(mod.load())
            mod.compare_source_kinds(synced)
            by_id = {item["id"]: item for item in synced}
            retained_l4 = {item_id for item_id in by_id if item_id.startswith("berry_sdk::")}
            assert retained_l4 == {item["id"] for item in l4_items}, retained_l4
            # 7.3：--sync 不翻级——带证据的 stable 条目经真 sync（本腿有增/改挂/摘）
            # 档位与证据逐字段零变；守卫对被翻级的保留条目必须拒。
            assert by_id["berry_sdk::AppContext"] == l4_items[0], "--sync 翻动了 stable 条目"
            reloaded = tomllib.loads(ledger.read_text(encoding="utf-8"))
            assert reloaded["retention"] == l4_retention, "写回丢了 [retention]"
            assert by_id["berry_ui::sdk::Bar"]["stability"] == "experimental", "已有条目的字段原样保留"
            assert by_id["berry_ui::sdk::Bar"]["since"] == "F2"
            new = by_id["berry_ui::sdk::TOP"]
            assert (new["kind"], new["module"], new["since"], new["stability"]) == ("const", "shell", mod.SYNC_SINCE, "experimental"), "同名换模块的旧条目按新入账重写"
            assert by_id["berry_ui::sdk::TOP"]["spec"] == mod.SPEC_BY_MODULE["shell"]
            assert by_id["berry_ui::sdk::build"]["kind"] == "fn"
            assert by_id["berry_ui::sdk::vp"]["kind"] == "fn"
            assert by_id["berry_ui::sdk::TabItem"]["kind"] == "type", "再导出的别名顺着找到定义"
            assert by_id["berry_ui::sdk::vp"]["module"] == "crate"
            assert by_id["berry_ui::sdk::vp"]["spec"] == mod.DEFAULT_SPEC
            mod.compare_facade(synced)
            # UI kind drift must fail even when names/modules still match.
            shell_path = src / "shell.rs"
            shell_text = shell_path.read_text(encoding="utf-8")
            shell_path.write_text(shell_text.replace("pub struct Bar;", "pub fn Bar() {}"), encoding="utf-8")
            try:
                mod.compare_source_kinds(synced)
            except mod.LedgerError as error:
                assert "kind drifted" in str(error)
            else:
                raise AssertionError("UI kind drift must reject")
            finally:
                shell_path.write_text(shell_text, encoding="utf-8")
            mod.compare_source_kinds(synced)
            # 幂等：再对齐一次零增零改零减；写回的文件自身能被再次读出，
            # stable 档位、evidence 子表与 [retention] 都经写回路径（toml_text）存活。
            assert mod.sync() == (0, 0, 0)
            rewritten = tomllib.loads(ledger.read_text(encoding="utf-8"))
            assert next(i for i in rewritten["item"] if i["id"] == "berry_sdk::AppContext") == l4_items[0]
            assert rewritten["retention"] == l4_retention
            # Extra scalar fields on a retained entry must survive the toml_text
            # writeback verbatim (str/int/bool), not only the fixed keys + cfg +
            # breaking + dict subtables. Regression: --sync silently dropped them.
            scalar_item = dict(l4_items[0], note="retained-scalar-proof", rank=7, flagged=True)
            scalar_round = tomllib.loads(mod.toml_text(mod.load()["meta"], [scalar_item], l4_retention))
            assert scalar_round["item"][0] == scalar_item, "toml_text dropped extra scalar fields"
            mod.compare_facade(mod.validate(mod.load()))
            synced_items = mod.validate(mod.load())
            flipped = [dict(i, stability="experimental") if i["id"] == "berry_sdk::AppContext" else i
                       for i in synced_items]
            try:
                mod.assert_sync_keeps_levels(synced_items, flipped)
            except mod.LedgerError as error:
                assert "berry_sdk::AppContext" in str(error), error
            else:
                raise AssertionError("会翻级的 sync 必须被守卫拒")
            mod.assert_sync_keeps_levels(synced_items, list(synced_items))
            # 推不出种类要出声：门面导出了一个源码树里没有定义的名字。
            sdk_file.write_text("pub use crate::shell::{TOP, Nowhere};\n", encoding="utf-8")
            try:
                mod.sync()
            except mod.LedgerError as error:
                assert "cannot infer the kind" in str(error)
            else:
                raise AssertionError("推不出种类须拒")
        finally:
            mod.LEDGER = real["LEDGER"]
            mod.SDK = real["SDK"]
            mod.SRC_DIR = real_src
            mod.ROOT = real_root

    print(
        "sdk_ledger selftest: 10 腿全绿"
        "（exported_name 三形/facade 提取/validate 拒面族/双向对账/matrix 黄金形/doc 往返/sync 对齐/L4 retention/UI kind drift/source-kind）"
    )
    return 0


class _SyntheticSdk:
    """public_facade_names 的合成 SDK 文件替身（read_text 协议面）。"""

    def __init__(self, text: str):
        self._text = text

    def read_text(self, encoding: str = "utf-8") -> str:
        return self._text


def public_facade_names() -> list[str]:
    text = SDK.read_text(encoding="utf-8")
    names: list[str] = []
    for match in re.finditer(r"^\s*pub\s+use\s+crate::(.+?);", text, re.M | re.S):
        statement = match.group(0)
        if "{" not in statement or not statement.rstrip(";").endswith("}"):
            names.append(exported_name(statement[statement.index("crate::") : -1]))
            continue
        payload = statement.split("{", 1)[1].rsplit("}", 1)[0]
        for part in payload.split(","):
            names.append(exported_name(part))
    for match in re.finditer(r"^\s*pub\s+use\s+(?!crate::)([^;]+);", text, re.M | re.S):
        names.append(exported_name(match.group(1).strip()))
    for match in re.finditer(
        r"^\s*pub\s+(?:const\s+)?(?:fn|struct|enum|type|const|trait)\s+"
        r"([A-Za-z_][A-Za-z0-9_]*)",
        text,
        re.M,
    ):
        names.append(match.group(1))
    out: list[str] = []
    for name in names:
        if name and name not in out:
            out.append(name)
    return out


def load() -> dict:
    with LEDGER.open("rb") as stream:
        return tomllib.load(stream)


def validate(data: dict) -> list[dict]:
    meta = data.get("meta")
    if not isinstance(meta, dict):
        raise LedgerError("missing [meta]")
    if meta.get("format") != 1:
        raise LedgerError("meta.format must be 1")
    channels = meta.get("channel_vocab", [])
    stability = meta.get("stability_vocab", [])
    capabilities = meta.get("capability_vocab", [])
    owner = meta.get("owner")
    if owner != "berry-ui":
        raise LedgerError("meta.owner must be berry-ui")

    required = {
        "id", "kind", "module", "since", "channel", "capability", "owner",
        "stability", "spec", "breaking",
    }
    items = data.get("item")
    if not isinstance(items, list) or not items:
        raise LedgerError("no [[item]] entries")
    ids: set[str] = set()
    for index, raw in enumerate(items):
        if not isinstance(raw, dict):
            raise LedgerError(f"item[{index}] is not a table")
        missing = required - raw.keys()
        if missing:
            raise LedgerError(f"item[{index}] missing: {', '.join(sorted(missing))}")
        item_id = raw["id"]
        if not isinstance(item_id, str) or not (
                item_id.startswith(UI_PREFIX) or item_id.startswith(SDK_PREFIX)):
            raise LedgerError(f"item[{index}].id invalid: {item_id!r}")
        if item_id in ids:
            raise LedgerError(f"duplicate id: {item_id}")
        ids.add(item_id)
        # 面内词表/属主：L4 面模块集独立、属主 berry-sdk；L2 面维持原判。
        on_sdk = item_id.startswith(SDK_PREFIX)
        modules = SDK_MODULES if on_sdk else MODULES
        if raw["module"] not in modules:
            raise LedgerError(f"{item_id}: unknown module {raw['module']!r}")
        if raw["kind"] not in {"fn", "type", "const"}:
            raise LedgerError(f"{item_id}: kind must be fn/type/const")
        if on_sdk:
            if raw["owner"] != "berry-sdk":
                raise LedgerError(f"{item_id}: L4 面 owner must be berry-sdk")
            if item_id.startswith(f"{SDK_PREFIX}lifecycle::"):
                if raw["module"] != "lifecycle":
                    raise LedgerError(
                        f"{item_id}: lifecycle item module must be lifecycle"
                    )
                if raw.get("cfg") != LIFECYCLE_CFG:
                    raise LedgerError(
                        f"{item_id}: lifecycle cfg must be {LIFECYCLE_CFG!r}"
                    )
        elif raw["owner"] != owner:
            raise LedgerError(f"{item_id}: owner mismatch")
        if not isinstance(raw["since"], str) or not raw["since"]:
            raise LedgerError(f"{item_id}: since empty")
        if raw["channel"] not in channels:
            raise LedgerError(f"{item_id}: unknown channel {raw['channel']!r}")
        if raw["capability"] not in capabilities:
            raise LedgerError(f"{item_id}: unknown capability {raw['capability']!r}")
        if raw["stability"] not in stability:
            raise LedgerError(f"{item_id}: unknown stability {raw['stability']!r}")
        if on_sdk and raw["spec"] != "user/berry-sdk/README.md":
            raise LedgerError(f"{item_id}: L4 面 spec 钉 user/berry-sdk/README.md")
        if on_sdk and raw["stability"] not in L4_STABILITY:
            raise LedgerError(
                f"{item_id}: L4 面 stability 须 experimental|stable（frozen/deprecated "
                f"不适用；升档门 = sdk_facade_ledger.py --promotion-check）")
        spec = raw["spec"]
        if not isinstance(spec, str) or not (ROOT / spec).is_file():
            raise LedgerError(f"{item_id}: spec missing or not a file: {spec}")
        breaking = raw["breaking"]
        if not isinstance(breaking, list):
            raise LedgerError(f"{item_id}: breaking must be an array")
        if raw["stability"] == "deprecated" and not breaking:
            raise LedgerError(f"{item_id}: deprecated item lacks successor")
        for change in breaking:
            if not isinstance(change, dict):
                raise LedgerError(f"{item_id}: breaking entry must be a table")
            if not change.get("successor"):
                raise LedgerError(f"{item_id}: breaking change lacks successor")
    return items


def compare_facade(items: list[dict]) -> None:
    ui_items = [item for item in items if item["id"].startswith(UI_PREFIX)]
    ledger_names = {item["id"].removeprefix("berry_ui::sdk::") for item in ui_items}
    source_names = set(public_facade_names())
    missing = sorted(source_names - ledger_names)
    stale = sorted(ledger_names - source_names)
    if missing or stale:
        details = []
        if missing:
            details.append("missing from ledger: " + ", ".join(missing))
        if stale:
            details.append("absent from sdk.rs facade: " + ", ".join(stale))
        raise LedgerError("; ".join(details))


def facade_origin() -> list[tuple[str, str]]:
    """门面里每个公开名连同它的来源模块：(name, module)，去重保序。

    `pub use crate::a::b::{X, Y}` 的来源是 `a`，`pub use crate::{X}` 与 `pub use crate::f`
    的来源是 `crate`；非 crate 的再导出和门面文件自己的定义来源记 `sdk`。
    """
    text = SDK.read_text(encoding="utf-8")
    out: list[tuple[str, str]] = []
    for match in re.finditer(r"^\s*pub\s+use\s+crate::(.+?);", text, re.M | re.S):
        statement = match.group(0)
        path = statement[statement.index("crate::") + 7:-1].strip()
        if "{" in statement and statement.rstrip(";").endswith("}"):
            head, payload = path.split("{", 1)
            head = head.strip()
            module = head[:-2] if head.endswith("::") else head
            module = (module or "crate").split("::")[0]
            for part in payload.rsplit("}", 1)[0].split(","):
                name = exported_name(part)
                if name:
                    out.append((name, module))
            continue
        name = exported_name(path)
        if name:
            segments = path.split("::")[:-1]
            out.append((name, (segments[0] if segments else "crate")))
    for match in re.finditer(r"^\s*pub\s+use\s+(?!crate::)([^;]+);", text, re.M | re.S):
        name = exported_name(match.group(1).strip())
        if name:
            out.append((name, "sdk"))
    for match in re.finditer(
        r"^\s*pub\s+(?:const\s+)?(?:fn|struct|enum|type|const|trait)\s+"
        r"([A-Za-z_][A-Za-z0-9_]*)",
        text,
        re.M,
    ):
        out.append((match.group(1), "sdk"))
    seen: set[str] = set()
    unique: list[tuple[str, str]] = []
    for name, module in out:
        if name not in seen:
            seen.add(name)
            unique.append((name, module))
    return unique


def _kind_in(source: str, name: str) -> str | None:
    return direct_kind(source, name)


def _read(module: str) -> str:
    """来源模块的源文本（`crate` = lib.rs）；文件不在返回空串。"""
    file = SRC_DIR / ("lib.rs" if module == "crate" else f"{module}.rs")
    return file.read_text(encoding="utf-8") if file.is_file() else ""


def _alias_in(source: str, name: str) -> tuple[str, str] | None:
    """模块文件里 `pub use crate::a::b::{X as name}` 或 `pub use crate::a::name;` 形的再导出：
    返回原名所在的 (模块, 原名)；没有返回 None。"""
    for match in re.finditer(r"^\s*pub\s+use\s+crate::(.+?);", source, re.M | re.S):
        statement = match.group(0)
        path = statement[statement.index("crate::") + 7:-1].strip()
        if "{" in statement and statement.rstrip(";").endswith("}"):
            head, payload = path.split("{", 1)
            head = head.strip()
            owner = (head[:-2] if head.endswith("::") else head).split("::")[0] or "crate"
            for part in payload.rsplit("}", 1)[0].split(","):
                part = part.strip()
                if " as " in part and part.rsplit(" as ", 1)[1].strip() == name:
                    return owner, part.split("::")[-1].rsplit(" as ", 1)[0].strip()
                if " as " not in part and exported_name(part) == name:
                    return owner, name
            continue
        if " as " in path and path.rsplit(" as ", 1)[1].strip() == name:
            return path.split("::")[0], path.rsplit(" as ", 1)[0].split("::")[-1].strip()
    return None


def source_kind(name: str, module: str) -> str:
    """按来源模块的源文件推断种类（fn/type/const）。模块文件里只是再导出时顺着再导出找到定义；
    都找不到再扫全部源文件。"""
    seen: set[tuple[str, str]] = set()
    mod, base = module, name
    while (mod, base) not in seen:
        seen.add((mod, base))
        source = _read(mod)
        kind = _kind_in(source, base)
        if kind:
            return kind
        alias = _alias_in(source, base)
        if alias is None:
            break
        mod, base = alias
    for path in sorted(SRC_DIR.glob("*.rs")):
        kind = _kind_in(path.read_text(encoding="utf-8"), name)
        if kind:
            return kind
    raise LedgerError(f"cannot infer the kind of berry_ui::sdk::{name} (module {module})")


def sdk_source_kind(name: str, module: str) -> str:
    """Infer the L4 berry-sdk face kind from its source workspace."""
    if module == "lifecycle":
        source_path = ROOT / "user" / "berry-libc" / "src" / "lifecycle.rs"
        if not source_path.is_file():
            raise LedgerError(f"lifecycle source missing: {source_path}")
        source = source_path.read_text(encoding="utf-8")
        escaped = re.escape(name)
        if re.search(rf"^\s*pub\s+const\s+{escaped}\b", source, re.M):
            return "const"
        if re.search(rf"^\s*pub\s+(?:const\s+)?fn\s+{escaped}\b", source, re.M):
            return "fn"
        if re.search(
            rf"^\s*pub\s+(?:struct|enum|type|trait)\s+{escaped}\b", source, re.M
        ):
            return "type"
        if name in {"HEAD_V1", "PAYLOAD_CAP", "STATE_VMO_SZ"} and re.search(
            rf"\bpub\s+use\s+berry_lifecycle::\{{[^}}]*\b{escaped}\b[^}}]*\}}",
            source,
            re.S,
        ):
            return "const"
        raise LedgerError(f"lifecycle symbol absent: {name}")
    try:
        return infer_source_kind(ROOT / "user" / "berry-sdk" / "src", name, module)
    except ValueError as error:
        raise LedgerError(str(error)) from error


def compare_source_kinds(items: list[dict], *, skip_stale_ui: bool = False) -> None:
    """Reject ledger kind drift against the current UI and L4 source faces.

    During --sync, stale UI entries are intentionally dropped and therefore are
    skipped here; all retained L4 entries are always checked.
    """
    ui_names = set(public_facade_names())
    for item in items:
        item_id = item["id"]
        if item_id.startswith(UI_PREFIX):
            name = item_id.removeprefix(UI_PREFIX)
            if skip_stale_ui and name not in ui_names:
                continue
            expected = source_kind(name, item["module"])
        elif item_id.startswith(SDK_PREFIX):
            name = item_id.removeprefix(SDK_PREFIX)
            if item["module"] == "lifecycle":
                name = name.removeprefix("lifecycle::")
            expected = sdk_source_kind(name, item["module"])
        else:
            continue
        if item["kind"] != expected:
            raise LedgerError(
                f"{item_id}: kind drifted (ledger={item['kind']!r}, source={expected!r})"
            )


def _toml_str(value: str) -> str:
    return '"' + value.replace("\\", "\\\\").replace('"', '\\"') + '"'


def toml_text(meta: dict, items: list[dict], retention: dict | None = None) -> str:
    """账本文件的规范形：头部 + 按 id 定序的条目（`--sync` 写回用；手工编辑不必守这个形）。

    条目的 dict 型附加字段（stable 的 `[item.evidence]`）与顶层 `[retention]`
    原样写回——`--sync` 重写账本不得丢证据、不得改稳定性档位。
    条目的额外标量字段（如备注/证据引用）同样原样写回，不得在重写时静默丢失。
    """
    vocab = lambda key: "[" + ", ".join(_toml_str(v) for v in meta[key]) + "]"  # noqa: E731
    lines = [
        "# BerryUI SDK API ledger (SDK-S0). Single source; see tools/sdk_ledger.py.",
        "[meta]",
        "format = 1",
        f"channel_vocab = {vocab('channel_vocab')}",
        f"stability_vocab = {vocab('stability_vocab')}",
        f"capability_vocab = {vocab('capability_vocab')}",
        f"owner = {_toml_str(meta['owner'])}",
        "",
    ]
    for item in sorted(items, key=lambda value: value["id"]):
        lines.append("[[item]]")
        for key in ("id", "kind", "module", "since", "channel", "capability", "owner", "stability", "spec"):
            lines.append(f"{key} = {_toml_str(item[key])}")
        if "cfg" in item:
            lines.append(f"cfg = {_toml_str(item['cfg'])}")
        breaking = item["breaking"]
        if not breaking:
            lines.append("breaking = []")
        else:
            lines.append("breaking = [")
            for change in breaking:
                fields = ", ".join(f"{k} = {_toml_str(str(v))}" for k, v in change.items())
                lines.append(f"    {{ {fields} }},")
            lines.append("]")
        # Preserve any additional scalar fields verbatim (round-trip fidelity).
        # They must precede the [item.*] subtables: once a subtable is opened,
        # bare keys would belong to it rather than to the [[item]] itself.
        handled = {"id", "kind", "module", "since", "channel", "capability",
                   "owner", "stability", "spec", "cfg", "breaking"}
        for key in sorted(k for k, v in item.items()
                          if k not in handled and not isinstance(v, (dict, list))):
            value = item[key]
            if isinstance(value, str):
                lines.append(f"{key} = {_toml_str(value)}")
            elif isinstance(value, bool):
                lines.append(f"{key} = {'true' if value else 'false'}")
            elif isinstance(value, (int, float)):
                lines.append(f"{key} = {value}")
            else:
                lines.append(f"{key} = {_toml_str(str(value))}")
        for table in sorted(k for k, v in item.items() if isinstance(v, dict)):
            lines.append(f"[item.{table}]")
            for key in sorted(item[table]):
                lines.append(f"{key} = {_toml_str(str(item[table][key]))}")
        lines.append("")
    if retention is not None:
        lines.append("[retention]")
        lines.append("modules = [" + ", ".join(_toml_str(m) for m in retention["modules"]) + "]")
        lines.append(f"reason = {_toml_str(str(retention['reason']))}")
        lines.append("")
    return "\n".join(lines)


def sync() -> tuple[int, int, int]:
    """把账本对齐到门面。→ (新增条数, 改挂条数, 摘掉条数)。

    已有条目的字段原样保留，只有一种例外：同名而来源模块变了（旧条目记的是没进编译面的
    地基线里的同名物），按新入账重写——那不是同一个东西，旧字段留着就是错账。
    """
    data = load()
    meta = data.get("meta")
    if not isinstance(meta, dict):
        raise LedgerError("missing [meta]")
    items = validate(data)
    compare_source_kinds(items, skip_stale_ui=True)
    existing = {item["id"]: item for item in items}
    # Non-UI faces are independent ledgers.  They remain byte-for-byte
    # semantically intact; --sync only realigns the berry_ui facade.
    aligned: list[dict] = [
        item for item in items if not item["id"].startswith(UI_PREFIX)
    ]
    for item in aligned:
        existing.pop(item["id"], None)
    added = rebound = 0
    for name, module in facade_origin():
        item_id = f"berry_ui::sdk::{name}"
        if item_id in existing:
            kept = existing.pop(item_id)
            if kept["module"] == module:
                aligned.append(kept)
                continue
            rebound += 1
        if module not in MODULES:
            raise LedgerError(f"{item_id}: unknown module {module!r}")
        aligned.append({
            "id": item_id,
            "kind": source_kind(name, module),
            "module": module,
            "since": SYNC_SINCE,
            "channel": "in-tree",
            "capability": "none",
            "owner": "berry-ui",
            "stability": STABILITY_BY_MODULE.get(module, "stable"),
            "spec": SPEC_BY_MODULE.get(module, DEFAULT_SPEC),
            "breaking": [],
        })
        added += 1
    dropped = len(existing)
    assert_sync_keeps_levels(items, aligned)
    if added or rebound or dropped:
        LEDGER.write_text(toml_text(meta, aligned, data.get("retention")),
                          encoding="utf-8")
    return added, rebound, dropped


def assert_sync_keeps_levels(before: list[dict], after: list[dict]) -> None:
    """`--sync` 只增删与改挂，绝不改保留条目（同 id 同模块）的稳定性档位或证据。

    升档/降档只许显式手改账本并过 `sdk_facade_ledger.py --promotion-check`；
    同名改挂（rebound）按新入账重写，不算保留条目。
    """
    after_by_id = {item["id"]: item for item in after}
    for old in before:
        new = after_by_id.get(old["id"])
        if new is None or new["module"] != old["module"]:
            continue  # 摘掉或同名改挂——不是保留条目
        if new != old:
            changed = sorted(k for k in set(old) | set(new) if old.get(k) != new.get(k))
            raise LedgerError(
                f"--sync 改动了保留条目 {old['id']}（字段 {changed}）：稳定性档位与证据"
                f"只许显式手改并过升档门，sync 不得翻级")


def matrix(items: list[dict]) -> str:
    header = (
        "| API | kind | since | channel | stability | spec |\n"
        "|---|---|---|---|---|---|\n"
    )
    rows = []
    for item in sorted(items, key=lambda value: value["id"]):
        spec = item["spec"]
        rows.append(
            f"| `{item['id']}` | {item['kind']} | {item['since']} | "
            f"{item['channel']} | {item['stability']} | `{spec}` |\n"
        )
    return header + "".join(rows)


def write_doc(items: list[dict]) -> None:
    text = DOC.read_text(encoding="utf-8")
    if BEGIN not in text or END not in text:
        raise LedgerError(f"{DOC} lacks generated markers")
    before, rest = text.split(BEGIN, 1)
    _, after = rest.split(END, 1)
    updated = before + BEGIN + "\n\n" + matrix(items) + "\n" + END + after
    DOC.write_text(updated, encoding="utf-8")


def check_doc(items: list[dict]) -> None:
    text = DOC.read_text(encoding="utf-8")
    if BEGIN not in text or END not in text:
        raise LedgerError(f"{DOC} lacks generated markers")
    _, rest = text.split(BEGIN, 1)
    current, _ = rest.split(END, 1)
    expected = "\n\n" + matrix(items) + "\n"
    if current != expected:
        raise LedgerError("generated availability matrix is stale; run --write")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--write", action="store_true")
    parser.add_argument("--sync", action="store_true",
                        help="把账本对齐到门面（新增补缺省字段、门面里没有的摘掉），之后跑 --write")
    parser.add_argument("--selftest", action="store_true",
                        help="合成自检腿（零真仓依赖）")
    args = parser.parse_args()
    if args.selftest:
        return selftest()
    if sum([args.check, args.write, args.sync]) != 1:
        parser.error("choose exactly one of --check/--write/--sync")
    if args.sync:
        added, rebound, dropped = sync()
        print(
            f"sdk ledger: synced (+{added} ~{rebound} -{dropped}); run --write to refresh the matrix"
        )
        return 0
    data = load()
    items = validate(data)
    compare_facade(items)
    compare_source_kinds(items)
    ui_items = [item for item in items if item["id"].startswith(UI_PREFIX)]
    sdk_items = [item for item in items if item["id"].startswith(SDK_PREFIX)]
    if args.write:
        write_doc(ui_items)
        print(f"sdk ledger: wrote {len(ui_items)} entries "
              f"({len(sdk_items)} berry_sdk:: 条目不进本矩阵——见 tools/sdk_facade_ledger.py)")
    else:
        check_doc(ui_items)
        print(f"sdk ledger: PASS ({len(ui_items)} ui entries, "
              f"{len(sdk_items)} berry_sdk:: entries)")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (LedgerError, OSError, tomllib.TOMLDecodeError) as error:
        print(f"sdk ledger: FAIL: {error}", file=sys.stderr)
        raise SystemExit(1)
