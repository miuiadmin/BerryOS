#!/usr/bin/env python3
"""mkbui.py —— BerryOS 纯数据声明式 .bui (BUI1 TLV) 编译器与安全校验器。

对齐硬裁决 #5（分层热重载与沙箱防旁路兼容）与 user/berry-svcctl::validate_bui_tlv：
  - 魔数: b"BUI1" (4B)
  - 版本: u16 LE = 1
  - TOML 只接受 node，单节点只接受 kind 与可选 label。
  - 节点数: u16 LE (1..=256)
  - 节点流: 紧凑 [tag u8][len u16 LE][val bytes...]
  - 安全防线:
    * tag >= 0x80 一律拒绝（禁止原语/脚本/代码注射标）；
    * build_type == "user" 或 debuggable != True 时拒绝热重载推送；
    * 严格检验零尾随字节与长度越界。

用法：
  python3 tools/mkbui.py pack <in.bui.toml> -o <out.bui>
  python3 tools/mkbui.py verify <file.bui> [--build-type userdebug --debuggable]
  python3 tools/mkbui.py --selftest
"""
from __future__ import annotations

import argparse
import struct
import sys
import tempfile
import tomllib
from pathlib import Path

BUI_MAGIC = b"BUI1"
BUI_VERSION = 1
BUI_MAX_NODES = 256

# 与 user/berry-svcctl 纯数据标签对齐（严格 < 0x80）
TAG_MAP: dict[str, int] = {
    "root": 0x01,
    "column": 0x02,
    "row": 0x03,
    "text": 0x04,
    "button": 0x05,
    "card": 0x06,
    "spacer": 0x07,
    "badge": 0x08,
}


class BuiError(Exception):
    pass


def encode_bui(nodes: list[tuple[int, bytes]]) -> bytes:
    if not (1 <= len(nodes) <= BUI_MAX_NODES):
        raise BuiError(f"node_count {len(nodes)} 超出范围 1..={BUI_MAX_NODES}")
    out = bytearray(struct.pack("<4sHH", BUI_MAGIC, BUI_VERSION, len(nodes)))
    for tag, payload in nodes:
        if not (0 < tag < 0x80):
            raise BuiError(f"非法纯数据 tag=0x{tag:02x}（必须 0x01..0x7F）")
        if len(payload) > 0xFFFF:
            raise BuiError(f"节点载荷过长：{len(payload)}")
        out.extend(struct.pack("<BH", tag, len(payload)))
        out.extend(payload)
    return bytes(out)


def verify_bui(blob: bytes) -> list[tuple[int, bytes]]:
    if len(blob) < 8 or blob[:4] != BUI_MAGIC:
        raise BuiError("bad magic（非 BUI1）")
    ver, count = struct.unpack("<HH", blob[4:8])
    if ver != BUI_VERSION:
        raise BuiError(f"unsupported BUI version {ver}")
    if not (1 <= count <= BUI_MAX_NODES):
        raise BuiError(f"invalid node_count {count}")
    off = 8
    nodes: list[tuple[int, bytes]] = []
    while off < len(blob):
        tag = blob[off]
        if tag == 0 or tag >= 0x80:
            raise BuiError(f"forbidden tag 0x{tag:02x}（拒代码/越界标）")
        if off + 3 > len(blob):
            raise BuiError("truncated TLV header")
        (vlen,) = struct.unpack("<H", blob[off + 1 : off + 3])
        end = off + 3 + vlen
        if end > len(blob):
            raise BuiError("TLV payload out of bounds")
        nodes.append((tag, blob[off + 3 : end]))
        off = end
    if len(nodes) != count or off != len(blob):
        raise BuiError(f"node count mismatch: header={count}, parsed={len(nodes)}")
    return nodes


def check_hot_reload_gate(build_type: str, debuggable: bool, blob: bytes) -> list[tuple[int, bytes]]:
    if build_type not in ("user", "userdebug", "eng"):
        raise BuiError(f"unknown build type {build_type!r}")
    if build_type == "user":
        raise BuiError("build_type=user 严禁热重载推送")
    if debuggable is not True:
        raise BuiError("debuggable=false 严禁热重载推送")
    return verify_bui(blob)


def compile_bui_toml(text: str) -> bytes:
    doc = tomllib.loads(text)
    unknown = doc.keys() - {"node"}
    if unknown:
        raise BuiError(f"BUI1: unknown top-level field {min(unknown)!r}")
    raw_nodes = doc.get("node")
    if not isinstance(raw_nodes, list) or not raw_nodes:
        raise BuiError("缺少非空 [[node]] 列表")
    if len(raw_nodes) > BUI_MAX_NODES:
        raise BuiError(f"node_count {len(raw_nodes)} 超出范围 1..={BUI_MAX_NODES}")
    encoded: list[tuple[int, bytes]] = []
    for index, item in enumerate(raw_nodes, 1):
        if not isinstance(item, dict):
            raise BuiError(f"node[{index}] 须为表")
        unknown = item.keys() - {"kind", "label"}
        if unknown:
            raise BuiError(f"BUI1: node[{index}] unknown field {min(unknown)!r}")
        kind = item.get("kind")
        if not isinstance(kind, str) or kind not in TAG_MAP:
            raise BuiError(f"未知或禁用的纯数据组件 kind={kind!r}")
        label = item.get("label", "")
        if not isinstance(label, str):
            raise BuiError("node.label 须为字符串")
        encoded.append((TAG_MAP[kind], label.encode("utf-8")))
    return encode_bui(encoded)


def _selftest() -> int:
    sample = (
        '[[node]]\nkind = "root"\nlabel = "settings"\n'
        '[[node]]\nkind = "text"\nlabel = "Wi-Fi"\n'
        '[[node]]\nkind = "button"\nlabel = "Save"\n'
    )
    blob = compile_bui_toml(sample)
    parsed = verify_bui(blob)
    assert blob == encode_bui([(1, b"settings"), (4, b"Wi-Fi"), (5, b"Save")])
    assert compile_bui_toml('[[node]]\nkind="root"') == b"BUI1\x01\x00\x01\x00\x01\x00\x00"
    for text, key in (("debug=true\n" + sample, "debug"), (sample + 'action="go"', "action"),
                      (sample + 'semantic_id=1', "semantic_id"), (sample + 'lable="x"', "lable")):
        try:
            compile_bui_toml(text)
        except BuiError as exc:
            assert key in str(exc)
        else:
            raise AssertionError(f"ignored {key}")
    for build, debug in [("unknown", True), ("eng", "false")]:
        try:
            check_hot_reload_gate(build, debug, blob)
        except BuiError:
            pass
        else:
            raise AssertionError("invalid debug context accepted")
    assert len(parsed) == 3
    assert parsed[0] == (TAG_MAP["root"], b"settings")
    assert len(check_hot_reload_gate("userdebug", True, blob)) == 3

    # 负例 1：user 包禁止热重载
    try:
        check_hot_reload_gate("user", True, blob)
        raise AssertionError("user build must be rejected")
    except BuiError:
        pass

    # 负例 2：非 debuggable 禁止热重载
    try:
        check_hot_reload_gate("eng", False, blob)
        raise AssertionError("debuggable=false must be rejected")
    except BuiError:
        pass

    # 负例 3：tag >= 0x80 代码注射标必拒
    evil = struct.pack("<4sHHBH", BUI_MAGIC, 1, 1, 0x80, 2) + b"ok"
    try:
        verify_bui(evil)
        raise AssertionError("tag >= 0x80 must be rejected")
    except BuiError:
        pass

    # 负例 4：截断必拒
    try:
        verify_bui(blob[:-1])
        raise AssertionError("truncated BUI must be rejected")
    except BuiError:
        pass

    # 与 berry-svcctl 的 BUI1 单测共享合同：条数必须相等，0 留作保留标签。
    one = encode_bui([(1, b"")])
    two = encode_bui([(1, b""), (2, b"")])
    assert len(verify_bui(one)) == 1 and len(verify_bui(two)) == 2
    for bad, expected in (
        (one[:8] + b"\x00" + one[9:], "forbidden tag"),
        (two[:6] + b"\x01" + two[7:], "node count mismatch"),
        (two[:len(one)], "node count mismatch"),
    ):
        try:
            verify_bui(bad)
        except BuiError as exc:
            assert expected in str(exc), str(exc)
        else:
            raise AssertionError(f"expected {expected}")

    with tempfile.TemporaryDirectory() as td:
        p_in = Path(td) / "main.bui.toml"
        p_out = Path(td) / "main.bui"
        p_in.write_text(sample, encoding="utf-8")
        p_out.write_bytes(compile_bui_toml(p_in.read_text(encoding="utf-8")))
        assert verify_bui(p_out.read_bytes()) == parsed

    print("mkbui: selftest ok")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="BerryOS .bui (BUI1 TLV) compiler & gate")
    ap.add_argument("--selftest", action="store_true", help="运行自检")
    sub = ap.add_subparsers(dest="cmd")
    p_pack = sub.add_parser("pack", help="编译 .bui.toml 到 .bui")
    p_pack.add_argument("input", type=Path)
    p_pack.add_argument("-o", "--output", type=Path, required=True)
    p_ver = sub.add_parser("verify", help="校验 .bui 并执行热重载门控")
    p_ver.add_argument("input", type=Path)
    p_ver.add_argument("--build-type", default="userdebug", choices=("user", "userdebug", "eng"))
    p_ver.add_argument("--debuggable", action="store_true")

    args = ap.parse_args(argv)
    if args.selftest:
        return _selftest()
    try:
        if args.cmd == "pack":
            blob = compile_bui_toml(args.input.read_text(encoding="utf-8"))
            if args.input.resolve() == args.output.resolve():
                raise BuiError("source and output must differ")
            # Publish only after a complete write and close, on the same filesystem.
            with tempfile.TemporaryDirectory(dir=args.output.parent, prefix=".berry-bui-") as tmp:
                staged = Path(tmp) / "payload"
                staged.write_bytes(blob)
                staged.replace(args.output)
            print(f"mkbui: ok {args.output} ({len(blob)}B)")
            return 0
        if args.cmd == "verify":
            nodes = check_hot_reload_gate(args.build_type, args.debuggable, args.input.read_bytes())
            print(f"mkbui: ok {args.input} nodes={len(nodes)}")
            return 0
    except (BuiError, tomllib.TOMLDecodeError, UnicodeError, OSError) as e:
        print(f"mkbui: FAIL: {e}", file=sys.stderr)
        return 1
    ap.error("请使用 pack / verify 或 --selftest")
    return 2


if __name__ == "__main__":
    sys.exit(main())
