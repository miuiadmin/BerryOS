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

输出规范化确定性 JSON：`docs/api1-manifest.json`。

用法：
  python3 tools/api1_manifest.py --write     # 重产 docs/api1-manifest.json
  python3 tools/api1_manifest.py --check     # 核对 docs/api1-manifest.json 零漂移
  python3 tools/api1_manifest.py --selftest  # 8 腿纯合成自检
  python3 tools/api1_manifest.py --promotion-check  # 实验面升档前置门（只检查，不升档）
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
        sdk_items.append(projected)
    sdk_items.sort(key=lambda x: x["id"])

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
            '[[item]]\nid = "berry_ui::sdk::AppShell"\nkind = "struct"\nmodule = "shell"\nsince = "S3"\nstability = "stable"\n',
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
    print("api1_manifest selftest: 8 腿全绿（缺件/确定性/对账/计数/篡改/真仓/稳定性分布/升档门）")
    return 0


def promotion_check(root: Path) -> int:
    wire = tomllib.loads((root / "tools" / "wire_api.toml").read_text(encoding="utf-8"))
    sem = [x for x in wire.get("op", []) if x.get("proto") == "berry-semproto"]
    if not sem:
        print("promotion gate: semantic session wire ledger missing", file=sys.stderr)
        return 1
    bad = [x["name"] for x in sem if x.get("stability") != "experimental"]
    if bad:
        print("promotion gate: semantic surfaces must remain experimental: " + ",".join(bad), file=sys.stderr)
        return 1
    missing = [x["name"] for x in sem if not x.get("since")]
    if missing:
        print("promotion gate: missing since metadata: " + ",".join(missing), file=sys.stderr)
        return 1
    print(f"promotion gate: {len(sem)} semantic wire surfaces remain experimental; no upgrade performed")
    return 0

def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--write", action="store_true", help="生成/覆盖 docs/api1-manifest.json")
    ap.add_argument("--check", action="store_true", help="检查 docs/api1-manifest.json 与四源 TOML 一致")
    ap.add_argument("--selftest", action="store_true", help="运行 8 腿合成自检")
    ap.add_argument("--promotion-check", action="store_true", help="检查升档前置但不改变稳定性")
    ap.add_argument("--out", type=Path, default=DEFAULT_OUT)
    args = ap.parse_args()

    if args.selftest:
        run_selftest()
    if args.promotion_check:
        return promotion_check(ROOT)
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
        return 0
    if args.check:
        errs = check_manifest(ROOT, args.out)
        if errs:
            for e in errs:
                print(f"api1_manifest: FAIL: {e}", file=sys.stderr)
            return 1
        m = build_manifest(ROOT)
        s = m["summary"]
        print(
            f"api1_manifest: PASS "
            f"(level={m['platform_level']} syscalls={s['syscalls']} "
            f"ops={s['wire_ops']} sdk={s['sdk_items']} tokens={s['design_token_pairs']})"
        )
        return 0
    if args.selftest:
        return 0
    ap.print_help()
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
