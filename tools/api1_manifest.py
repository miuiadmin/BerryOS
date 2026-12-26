#!/usr/bin/env python3
"""API Level 1 机器契约全栈导出与对账器。

聚合五份单源 TOML 账本：
  - L0 内核系统调用：`tools/abi.toml`
  - L1 服务 wire 协议：`tools/wire_api.toml`
  - L2 UI SDK 冻结面 + L4 berry-sdk 门面：`tools/sdk_api.toml`
    （berry_ui::sdk::* 与 berry_sdk::* 双前缀；对账器 sdk_ledger.py /
    sdk_facade_ledger.py）
  - L3 设计令牌：`tools/design_tokens.toml`
  - SDK public module/macro compartments：`tools/sdk_modules.toml`

输出规范化确定性 JSON：`docs/api1-manifest.json`。SDK 条目带 `spec` 链接；
`stable` 条目另带账本登记的 `evidence`（host_test / target_compile / qemu_receipt），
L4 保留 experimental 的模块声明随 `sdk_retention` 导出（切片 7.3）。

用法：
  python3 tools/api1_manifest.py --write     # 重产 docs/api1-manifest.json
  python3 tools/api1_manifest.py --check     # 核对 docs/api1-manifest.json 零漂移
  python3 tools/api1_manifest.py --selftest  # 9 腿合成自检
  python3 tools/api1_manifest.py --promotion-check  # 升档前置门（只检查，不升档）：
        #  语义会话 wire 面保持 experimental + L4 门面 stable 批过 sdk_facade_ledger 升档门
  # 多个模式可同给，按 selftest → promotion-check → write → check 顺序逐个执行，任一失败退出 1。
"""

from __future__ import annotations

import argparse
import json
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUT = ROOT / "docs" / "api1-manifest.json"


def build_manifest(root: Path) -> dict:
    abi = tomllib.loads((root / "tools" / "abi.toml").read_text(encoding="utf-8"))
    wire = tomllib.loads((root / "tools" / "wire_api.toml").read_text(encoding="utf-8"))
    sdk = tomllib.loads((root / "tools" / "sdk_api.toml").read_text(encoding="utf-8"))
    sdk_modules_ledger = tomllib.loads(
        (root / "tools" / "sdk_modules.toml").read_text(encoding="utf-8")
    )
    tokens = tomllib.loads((root / "tools" / "design_tokens.toml").read_text(encoding="utf-8"))

    syscalls = []
    for grp in abi.get("group", []):
        grp_name = grp.get("name", "")
        for s in grp.get("syscall", []):
            syscalls.append(
                {
                    "nr": int(s["num"]),
                    "name": s["name"],
                    "group": grp_name,
                    "stage": s["stage"],
                    "implemented": bool(s.get("implemented", True)),
                }
            )
    syscalls.sort(key=lambda x: x["nr"])

    proto_map: dict[str, list[dict]] = {}
    for entry in wire.get("op", []):
        pname = entry["proto"]
        proto_map.setdefault(pname, []).append(
            {
                "op": int(entry["op"]),
                "name": entry["name"],
                "stability": entry.get("stability", "frozen"),
            }
        )
    protos = []
    for pname in sorted(proto_map):
        ops = sorted(proto_map[pname], key=lambda x: (x["op"], x["name"]))
        protos.append({"name": pname, "ops": ops})

    sdk_items = []
    for item in sdk.get("item", []):
        projected = {
            "id": item["id"],
            "kind": item["kind"],
            "module": item["module"],
            "stability": item["stability"],
            "since": item["since"],
        }
        # Target-gated L4 entries retain their cfg in the generated contract;
        # legacy entries without a cfg keep the historical compact shape.
        if "cfg" in item:
            projected["cfg"] = item["cfg"]
        # 规格链接随条目导出（stable 的四件证据之首）；stable 条目的 [item.evidence]
        # 原样带出，experimental 条目保持紧凑形。
        if isinstance(item.get("spec"), str):
            projected["spec"] = item["spec"]
        if isinstance(item.get("evidence"), dict):
            projected["evidence"] = {k: item["evidence"][k] for k in sorted(item["evidence"])}
        sdk_items.append(projected)
    sdk_items.sort(key=lambda x: x["id"])
    # L4 保留 experimental 的模块声明（GUI runtime / lifecycle）随契约导出。
    sdk_retention = sdk.get("retention") if isinstance(sdk.get("retention"), dict) else None

    # Modules and macros are a separate SDK-S0 compartment.  In particular,
    # app_entry! is a macro row here, not a duplicate root-item row, and the
    # lifecycle wildcard's module path is not flattened into sdk_items.
    sdk_modules = [
        {
            "public_path": row["public_path"],
            "kind": row["kind"],
            "source": row["source"],
            "cfg": row["cfg"],
            "wiring": row["wiring"],
        }
        for row in sdk_modules_ledger.get("module", [])
    ]
    sdk_modules.sort(key=lambda x: x["public_path"])
    sdk_macros = [
        {
            "public_path": row["public_path"],
            "kind": row["kind"],
            "source": row["source"],
            "cfg": row["cfg"],
            "wiring": row["wiring"],
        }
        for row in sdk_modules_ledger.get("macro", [])
    ]
    sdk_macros.sort(key=lambda x: x["public_path"])

    token_pairs = []
    for pair in tokens.get("pair", []):
        token_pairs.append(
            {
                "scheme": pair["scheme"],
                "token": pair["token"],
                "background": pair["background"],
                "foreground": pair["foreground"],
                "level": pair["level"],
            }
        )
    token_pairs.sort(key=lambda x: (x["scheme"], x["token"]))

    stability_counts: dict[str, int] = {}
    for item in sdk_items:
        stability_counts[item["stability"]] = (
            stability_counts.get(item["stability"], 0) + 1)
    return {
        "schema": 1,
        "platform_level": int(abi["platform"]["level"]),
        "abi_revision": int(abi.get("meta", {}).get("abi_revision", 1)),
        "summary": {
            "syscalls": len(syscalls),
            "wire_protos": len(protos),
            "wire_ops": sum(len(p["ops"]) for p in protos),
            "sdk_items": len(sdk_items),
            # 稳定性分布：四档计数钉板——「冻结面为空」「实验面多少」
            # 从 grep 事实变成对账输出；漂移即 --check 红。
            "sdk_stable": stability_counts.get("stable", 0),
            "sdk_experimental": stability_counts.get("experimental", 0),
            "sdk_frozen": stability_counts.get("frozen", 0),
            "sdk_deprecated": stability_counts.get("deprecated", 0),
            "sdk_modules": len(sdk_modules),
            "sdk_macros": len(sdk_macros),
            "design_token_pairs": len(token_pairs),
        },
        "abi_syscalls": syscalls,
        "wire_protocols": protos,
        "ui_sdk": sdk_items,
        "sdk_retention": sdk_retention,
        "sdk_modules": sdk_modules,
        "sdk_macros": sdk_macros,
        "design_tokens": token_pairs,
    }


def render_manifest_json(data: dict) -> str:
    return json.dumps(data, ensure_ascii=False, indent=2, sort_keys=False) + "\n"


def check_manifest(root: Path, out_path: Path) -> list[str]:
    expected = render_manifest_json(build_manifest(root))
    if not out_path.exists():
        return [f"缺失制品 {out_path}（运行 python3 tools/api1_manifest.py --write 生成）"]
    actual = out_path.read_text(encoding="utf-8")
    if actual != expected:
        return [f"{out_path} 与四源 TOML 漂移（运行 python3 tools/api1_manifest.py --write 同步）"]
    return []


def run_selftest() -> int:
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        (tmp / "tools").mkdir()
        (tmp / "docs").mkdir()
        (tmp / "tools" / "abi.toml").write_text(
            '[platform]\nlevel = 1\n[meta]\nabi_revision = 1\n'
            '[[group]]\nname = "process"\n'
            '[[group.syscall]]\nnum = 0x33\nname = "process_exit"\nstage = "v1"\nimplemented = true\n',
            encoding="utf-8",
        )
        (tmp / "tools" / "wire_api.toml").write_text(
            '[meta]\nformat = 1\napi_level = 1\n'
            '[[op]]\nproto = "berry-fsproto"\nname = "OP_PUT"\nop = 0x01\nstability = "frozen"\nsince = "api1"\n',
            encoding="utf-8",
        )
        (tmp / "tools" / "sdk_api.toml").write_text(
            '[meta]\nformat = 1\n'
            '[[item]]\nid = "berry_ui::sdk::AppShell"\nkind = "struct"\nmodule = "shell"\nsince = "S3"\nstability = "stable"\n'
            'spec = "docs/AppShell.md"\n',
            encoding="utf-8",
        )
        (tmp / "tools" / "sdk_modules.toml").write_text(
            '[meta]\nformat = 1\nowner = "berry-sdk"\n'
            'spec = "user/berry-sdk/README.md"\n'
            '[[module]]\npublic_path = "berry_sdk::app"\nkind = "module"\n'
            'source = "user/berry-sdk/src/lib.rs:1"\ncfg = "always"\n'
            'wiring = "external:user/berry-sdk/src/app.rs"\n'
            '[[macro]]\npublic_path = "berry_sdk::app_entry!"\nkind = "macro"\n'
            'source = "user/berry-sdk/src/app.rs:1"\ncfg = "always"\n'
            'wiring = "macro_export"\n',
            encoding="utf-8",
        )
        (tmp / "tools" / "design_tokens.toml").write_text(
            'format = 1\n'
            '[[pair]]\nscheme = "light"\ntoken = "primary"\nbackground = "#0074e0"\nforeground = "#ffffff"\nlevel = "text"\n',
            encoding="utf-8",
        )
        out = tmp / "docs" / "api1-manifest.json"
        # 1) 缺件拒
        assert check_manifest(tmp, out), "1) 缺件必须拒"
        # 2) write 写入 + 确定性
        txt1 = render_manifest_json(build_manifest(tmp))
        txt2 = render_manifest_json(build_manifest(tmp))
        assert txt1 == txt2, "2) 序列化必须逐字节确定"
        out.write_text(txt1, encoding="utf-8")
        # 3) check 通过
        assert check_manifest(tmp, out) == [], "3) 刚写出必须 --check 通过"
        # 4) 摘要计数正确（含稳定性四档分布）
        parsed = json.loads(txt1)
        assert parsed["summary"] == {
            "syscalls": 1,
            "wire_protos": 1,
            "wire_ops": 1,
            "sdk_items": 1,
            "sdk_stable": 1,
            "sdk_experimental": 0,
            "sdk_frozen": 0,
            "sdk_deprecated": 0,
            "sdk_modules": 1,
            "sdk_macros": 1,
            "design_token_pairs": 1,
        }, f"4) summary mismatch: {parsed['summary']}"
        assert parsed["sdk_modules"][0]["public_path"] == "berry_sdk::app"
        assert parsed["sdk_macros"][0]["public_path"] == "berry_sdk::app_entry!"
        # 条目带 spec 链接；无 retention 声明的账本导出 null（紧凑形不变）。
        assert parsed["ui_sdk"][0]["spec"] == "docs/AppShell.md"
        assert parsed["sdk_retention"] is None
        assert "evidence" not in parsed["ui_sdk"][0]
        # 7) 稳定性分布重算：改一档 → 计数变 → 与旧 JSON 漂移即红。
        (tmp / "tools" / "sdk_api.toml").write_text(
            (tmp / "tools" / "sdk_api.toml").read_text(encoding="utf-8").replace(
                'stability = "stable"', 'stability = "experimental"', 1),
            encoding="utf-8",
        )
        assert check_manifest(tmp, out), "7) 稳定性档位漂移必须 --check 咬出"
        shifted = json.loads(render_manifest_json(build_manifest(tmp)))
        assert shifted["summary"]["sdk_experimental"] == 1
        assert shifted["summary"]["sdk_stable"] == 0
        # 5) 漂移拒
        out.write_text(txt1 + " ", encoding="utf-8")
        assert check_manifest(tmp, out), "5) 篡改末尾空格必须 --check 咬出"
        # 6) 真仓对账可构造
        live = build_manifest(ROOT)
        s_live = live["summary"]
        assert (
            live["platform_level"] == 1
            and live["summary"]["syscalls"] >= 45
            and live["summary"]["wire_ops"] >= 70
            and live["summary"]["sdk_items"] >= 170
        )
        # 真仓分布自洽：四档计数之和 == sdk_items（无未知档位漏计）。
        assert s_live["sdk_stable"] + s_live["sdk_experimental"] + \
            s_live["sdk_frozen"] + s_live["sdk_deprecated"] == s_live["sdk_items"]
        assert s_live["sdk_frozen"] == 0, "api1 未冻结任何 SDK 面"
        assert s_live["sdk_experimental"] >= 65
    assert promotion_check(ROOT) == 0, "8) promotion gate must preserve experimental semantic ledger"
    # 9) L4 升档门委派（规则单源 sdk_facade_ledger）：stable 证据随契约导出；GUI 项 stable /
    #    缺 target 证据 / retention 漂移均拒；四件齐全的无头 core stable 才过。
    with tempfile.TemporaryDirectory() as td:
        gate = Path(td)
        (gate / "tools").mkdir()
        (gate / "tools" / "wire_api.toml").write_text(
            '[meta]\nformat = 1\napi_level = 1\n'
            '[[op]]\nproto = "berry-semproto"\nname = "OP_TREE_QUERY"\nop = 0x01\n'
            'stability = "experimental"\nsince = "api1"\n',
            encoding="utf-8",
        )
        evidence = (
            'host_test = "app::tests::app_context_exposes_entry"\n'
            'target_compile = "cargo build --target aarch64-unknown-linux-musl --no-default-features"\n'
            'qemu_receipt = "APP ok n=10"\n')

        def l4_ledger(item_id: str, module: str, stability: str, *, with_evidence: bool,
                     retention: str = "") -> str:
            text = (
                '[meta]\nformat = 1\n[[item]]\n'
                f'id = "{item_id}"\nkind = "type"\nmodule = "{module}"\nsince = "api1"\n'
                f'stability = "{stability}"\nspec = "user/berry-sdk/README.md"\nbreaking = []\n')
            if with_evidence:
                text += '[item.evidence]\n' + evidence
            return text + retention

        retention = ('[retention]\nmodules = ["metrics"]\n'
                     'reason = "GUI runtime stays experimental"\n')
        cases = [
            # GUI 项 stable（证据齐全也拒）。
            (l4_ledger("berry_sdk::WindowMetrics", "metrics", "stable", with_evidence=True,
                       retention=retention), "保持 experimental"),
            # 无头 core stable 缺 target 证据。
            (l4_ledger("berry_sdk::AppContext", "app", "stable", with_evidence=False), "缺 [item.evidence]"),
            # retention 声明了账本里不存在的模块。
            (l4_ledger("berry_sdk::AppContext", "app", "stable", with_evidence=True,
                       retention=retention), "陈旧声明"),
        ]
        import contextlib
        import io

        for ledger_text, needle in cases:
            (gate / "tools" / "sdk_api.toml").write_text(ledger_text, encoding="utf-8")
            errors = sdk_promotion_errors(gate)
            assert any(needle in error for error in errors), (needle, errors)
            stderr = io.StringIO()
            with contextlib.redirect_stderr(stderr):
                verdict = promotion_check(gate)
            assert verdict == 1 and needle in stderr.getvalue(), (
                f"9) L4 升档门变异 {needle!r} 未拒: {stderr.getvalue()}")
        # 四件齐全的无头 core stable + retention 恰等 → 过。
        (gate / "tools" / "sdk_api.toml").write_text(
            l4_ledger("berry_sdk::AppContext", "app", "stable", with_evidence=True)
            + '[[item]]\nid = "berry_sdk::WindowMetrics"\nkind = "type"\nmodule = "metrics"\n'
              'since = "api1"\nstability = "experimental"\nspec = "user/berry-sdk/README.md"\nbreaking = []\n'
            + retention,
            encoding="utf-8",
        )
        assert sdk_promotion_errors(gate) == [], sdk_promotion_errors(gate)
        assert promotion_check(gate) == 0, "9) 四件齐全的无头 core stable 必须过升档门"
        # 契约导出面：stable 条目带 spec + evidence 三件，retention 随 sdk_retention 导出
        # （补齐其余三源使 gate 成为五源合成树）。
        (gate / "tools" / "abi.toml").write_text(
            '[platform]\nlevel = 1\n[meta]\nabi_revision = 1\n', encoding="utf-8")
        (gate / "tools" / "sdk_modules.toml").write_text(
            '[meta]\nformat = 1\nowner = "berry-sdk"\n', encoding="utf-8")
        (gate / "tools" / "design_tokens.toml").write_text('format = 1\n', encoding="utf-8")
        contract = build_manifest(gate)
        stable = [x for x in contract["ui_sdk"] if x["stability"] == "stable"]
        assert [x["id"] for x in stable] == ["berry_sdk::AppContext"]
        assert stable[0]["spec"] == "user/berry-sdk/README.md"
        assert sorted(stable[0]["evidence"]) == ["host_test", "qemu_receipt", "target_compile"]
        assert contract["sdk_retention"] == {
            "modules": ["metrics"], "reason": "GUI runtime stays experimental"}
    print("api1_manifest selftest: 9 腿全绿（缺件/确定性/对账/计数/篡改/真仓/稳定性分布/升档门/L4 升档门委派）")
    return 0


def sdk_promotion_errors(root: Path) -> list[str]:
    """L4 门面升档违例（规则单源 = sdk_facade_ledger.promotion_errors；只读 tools/sdk_api.toml）。

    stable 只落无头 core 且须 spec + host test + aarch64 musl --no-default-features 目标
    编译 + QEMU 回执四件齐全；GUI runtime 与 lifecycle 保留 experimental。只动源码 API 级
    ——不声称 L0/L1 ABI 冻结，不等同 crates.io 发布。
    """
    tools_dir = Path(__file__).resolve().parent
    if str(tools_dir) not in sys.path:
        sys.path.insert(0, str(tools_dir))
    import sdk_facade_ledger  # 同目录；模块级零副作用

    data = tomllib.loads((root / "tools" / "sdk_api.toml").read_text(encoding="utf-8"))
    return sdk_facade_ledger.promotion_errors(
        sdk_facade_ledger.l4_items(data), data.get("retention"))


def promotion_check(root: Path) -> int:
    """升档前置门（只检查，不升档）：语义会话 wire 面保持 experimental + L4 stable 批过升档门。"""
    failed = False
    wire = tomllib.loads((root / "tools" / "wire_api.toml").read_text(encoding="utf-8"))
    sem = [x for x in wire.get("op", []) if x.get("proto") == "berry-semproto"]
    if not sem:
        print("promotion gate: semantic session wire ledger missing", file=sys.stderr)
        failed = True
    else:
        bad = [x["name"] for x in sem if x.get("stability") != "experimental"]
        if bad:
            print("promotion gate: semantic surfaces must remain experimental: " + ",".join(bad), file=sys.stderr)
            failed = True
        missing = [x["name"] for x in sem if not x.get("since")]
        if missing:
            print("promotion gate: missing since metadata: " + ",".join(missing), file=sys.stderr)
            failed = True
    sdk = tomllib.loads((root / "tools" / "sdk_api.toml").read_text(encoding="utf-8"))
    l4 = [x for x in sdk.get("item", [])
          if isinstance(x.get("id"), str) and x["id"].startswith("berry_sdk::")]
    errors = sdk_promotion_errors(root)
    if errors:
        for error in errors:
            print(f"promotion gate: L4 SDK ledger violation: {error}", file=sys.stderr)
        failed = True
    if failed:
        return 1
    stable = sorted(x["id"].removeprefix("berry_sdk::") for x in l4 if x.get("stability") == "stable")
    print(f"promotion gate: {len(sem)} semantic wire surfaces remain experimental; "
          f"{len(stable)} L4 headless-core source API items stable ({', '.join(stable)}), "
          f"{len(l4) - len(stable)} experimental; no L0/L1 ABI freeze or crates.io "
          f"release claim; no upgrade performed")
    return 0

def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--write", action="store_true", help="生成/覆盖 docs/api1-manifest.json")
    ap.add_argument("--check", action="store_true", help="检查 docs/api1-manifest.json 与四源 TOML 一致")
    ap.add_argument("--selftest", action="store_true", help="运行 9 腿合成自检")
    ap.add_argument("--promotion-check", action="store_true",
                    help="检查升档前置但不改变稳定性（语义 wire 面 + L4 门面 stable 批）")
    ap.add_argument("--out", type=Path, default=DEFAULT_OUT)
    args = ap.parse_args()

    modes = [args.selftest, args.promotion_check, args.write, args.check]
    if not any(modes):
        ap.print_help()
        return 2
    # 多模式同给时按 selftest → promotion-check → write → check 顺序逐个执行，
    # 任一失败退出 1（此前 --promotion-check 短路吞掉了同给的 --check）。
    failed = False
    if args.selftest:
        try:
            run_selftest()
        except AssertionError as error:
            print(f"api1_manifest selftest: FAIL: {error}", file=sys.stderr)
            failed = True
    if args.promotion_check:
        failed |= promotion_check(ROOT) != 0
    if args.write:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(render_manifest_json(build_manifest(ROOT)), encoding="utf-8")
        m = build_manifest(ROOT)
        s = m["summary"]
        print(
            f"api1_manifest: wrote {args.out} "
            f"(level={m['platform_level']} syscalls={s['syscalls']} "
            f"ops={s['wire_ops']} sdk={s['sdk_items']} tokens={s['design_token_pairs']})"
        )
    if args.check:
        errs = check_manifest(ROOT, args.out)
        if errs:
            for e in errs:
                print(f"api1_manifest: FAIL: {e}", file=sys.stderr)
            failed = True
        else:
            m = build_manifest(ROOT)
            s = m["summary"]
            print(
                f"api1_manifest: PASS "
                f"(level={m['platform_level']} syscalls={s['syscalls']} "
                f"ops={s['wire_ops']} sdk={s['sdk_items']} tokens={s['design_token_pairs']})"
            )
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
