#!/usr/bin/env python3
"""smoke-x86-headless-product.py —— x86_64 server-headless 产品盘 OVMF 串口 bsh> boot-smoke。

证据腿定位（2026-12-24，方向 12）：`just image-product x86-headless` 产出的 GPT/FAT32 raw
产品盘（/EFI/BOOT/BOOTX64.EFI + /KERNEL.ELF + /ROOTFS.CPI）在 QEMU/OVMF（q35/TCG/256M，
pflash 临时 VARS 副本，raw snapshot，USB 盘，-vga none，串口 stdio）冷启动一次：
READY 对话 → 两条随机挑战 echo 回显 → exit 7 退场尾 → 新会话再出 `bsh> `（内核
bsh-session：exit 回到新 Shell，不杀控制台），外加 -d exec 执行轨迹钉板（复用
tools/smoke-bsh-input.py 的 boot/require_halt/dialogue/body/check_path 单源；对话尾
沿 tools/smoke-bsh-session.py 的 session 尾形）。只证明
「该盘在指定仿真拓扑冷启动到串口 Shell 并可交互」；不改板表 support_level，不证明
Core 完整、持久化、网络、VMware/VirtualBox 前台或实机。

用法：
  python3 tools/smoke-x86-headless-product.py OVMF_CODE OVMF_VARS IMG MANIFEST PLAN OUT_DIR \\
      BSH_ELF KERNEL_ELF EFI BSH_MAP            # OUT_DIR 须为新目录
  python3 tools/smoke-x86-headless-product.py --verify OUT_DIR COMMIT   # 离线复核回执
退出：0 过；1 盘不符/启动失败/回执不符；2 用法错。
"""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import secrets
import select
import subprocess
import sys
import tempfile
import time

TOOLS = Path(__file__).resolve().parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))
from imgledger import LedgerError, X86_BOOT_ENTRIES, image_mismatches  # noqa: E402

SCHEMA = "berry.x86-headless-product.v1"
LOG, RECORD = "console.log", "receipt.json"
TOPOLOGY = ("qemu-system-x86_64 q35 tcg 256M pflash(OVMF code+vars copy) usb-storage "
            "snapshot=on -vga none -serial stdio -nic none -no-reboot")
NOT_PROVEN = ("core_complete", "persistence", "network", "vmware_window", "virtualbox_window",
              "real_hardware", "ab_slots", "release_edition")
# bsh-session 内核的 exit 退场尾（tools/smoke-bsh-session.py step() 同形）：
# 旧会话撤销 → session closed → 新会话页就绪 → 新提示符（控制台不死）。
SESSION_TAIL = (b"X86 bsh output EOF\nX86 bsh CRT argv + TLS ok, user mappings revoked\n"
                b"X86 bsh exit=7\nX86 bsh session closed\nX86 bsh pages ready\n")
PROMPT = b"bsh> "


def interact_session(B, vm, out, qmp, screen=None):
    """smoke-bsh-input.interact 的 session 变体：exit 后等新会话提示符而非 interactive ok。

    纪律同源：完整提示符（含上一条回显与结果）出现且客机已在内核等待（QMP 观察到
    HLT）后才发下一行；随机挑战只在提示符齐后生成；终态 0.25s 内无新输出。
    """
    deadline = time.monotonic() + 150
    data, expected, tokens = b"", B["dialogue"]([]), []
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([vm.stdout], [], [], remaining)[0]:
            raise RuntimeError("serial receipt timeout")
        chunk = os.read(vm.stdout.fileno(), 8192)
        out.write(chunk)
        data += chunk
        if not chunk or len(data) > 262144:
            raise RuntimeError("truncated or oversized serial receipt")
        seen = B["body"](data)
        if not expected.startswith(seen.removesuffix(b"\r")):
            raise RuntimeError("unexpected COM1 output")
        if seen != expected:
            continue
        if expected.endswith(PROMPT) and tokens and expected.endswith(SESSION_TAIL + PROMPT):
            if select.select([vm.stdout], [], [], 0.25)[0] or vm.poll() is not None:
                raise RuntimeError("unstable terminal receipt")
            return tokens
        B["require_halt"](qmp)
        if len(tokens) < 2:
            token = secrets.token_hex(4)
            if token in tokens:
                raise RuntimeError("duplicate challenge")
            tokens.append(token)
            command = b"echo " + token.encode("ascii") + b"\n"
            expected = B["dialogue"](tokens)
        else:
            command = b"exit 7\n"
            expected += command + SESSION_TAIL + PROMPT   # 含客机回显（smoke-bsh-input TAIL 同形）
        vm.stdin.write(command)
        vm.stdin.flush()


def check_session_path(B, symbols, pcs):
    """执行轨迹：首会话路径 = smoke-bsh-input.check_path 全等；exit 后新会话已进入
    interactive 且停在等待点（第三个断言之前不接受任何未钉板 PC）。"""
    entry, interactive, _, _, wait, leave = (symbols[k] for k in B["SYMBOLS"])
    first = pcs[:pcs.index(leave) + 1]
    counts = B["check_path"](symbols, first)
    rest = pcs[len(first):]
    allowed = set(symbols.values())
    if (not rest or rest[:2] != [entry, interactive] or rest[-1] != wait
            or any(pc not in allowed for pc in rest)):
        raise ValueError(f"new session did not reach its wait point: {len(rest)} pcs")
    return {**counts, "new_session_pcs": len(rest)}


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def static_checks(image: Path, manifest: Path, plan: Path) -> dict:
    doc = json.loads(plan.read_text(encoding="utf-8"))
    if doc["platform"].get("arch") != "x86_64" or doc["product"].get("form") != "server-headless":
        raise ValueError(f"plan 非 x86_64/server-headless：{doc['product'].get('form')}/{doc['platform'].get('arch')}")
    size = doc["storage"]["image_size_mib"]
    want = (size + 17) * 1024 * 1024
    got = image.stat().st_size
    if got != want:
        raise ValueError(f"几何不符 {got}B ≠ (size+17MiB)={want}B")
    bad = image_mismatches(image, manifest.read_text(encoding="utf-8"), X86_BOOT_ENTRIES)
    if bad:
        raise ValueError("盘内三件 ↔ 清单不符：" + "; ".join(bad))
    return doc


def main(code: Path, variables: Path, image: Path, manifest: Path, plan: Path, out: Path,
         bsh: Path, kernel: Path, efi: Path, link_map: Path) -> dict:
    if out.exists() or out.is_symlink():
        raise ValueError("OUT_DIR 须为新目录")
    doc = static_checks(image, manifest, plan)
    V = runpy.run_path(str(TOOLS / "verify-product-image.py"))
    # 源件对账：产品目录只发布盘/清单/计划，冒烟参数携带 EFI/内核两源——核其与
    # 清单摘要一致（ROOTFS.CPI 源档由发布后复核 just verify-product-image 负责）。
    ledger = V["parse_manifest"](manifest.read_text(encoding="utf-8"))
    for entry, path in ((V["X86_SOURCES"]["efi"], efi), (V["X86_SOURCES"]["kernel"], kernel)):
        if ledger.get(entry) != sha256_file(path):
            raise ValueError(f"{entry}: 账本 ≠ 源件 {path}")
    B = runpy.run_path(str(TOOLS / "smoke-bsh-input.py"))
    symbols = B["load_symbols"](link_map)
    commit = subprocess.run(["git", "rev-parse", "HEAD"], check=True, capture_output=True,
                            text=True).stdout.strip()
    before = sha256_file(image)
    out.mkdir(parents=True)
    with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
        tokens, pcs = B["boot"](Path(tmp), code, variables, image, out / LOG, symbols, False,
                                drive_guest=lambda vm, out_, qmp, screen=None:
                                interact_session(B, vm, out_, qmp, screen),
                                validate=lambda sym, trace: check_session_path(B, sym, trace))
    if sha256_file(image) != before:
        raise ValueError("source disk changed")
    counts = check_session_path(B, symbols, pcs)
    record = {
        "schema": SCHEMA, "commit": commit,
        "product": doc["product"]["name"], "form": doc["product"]["form"], "arch": "x86_64",
        "board": doc["product"]["board"], "image_size_mib": doc["storage"]["image_size_mib"],
        "image": before, "manifest": sha256_file(manifest),
        "efi": sha256_file(efi), "kernel": sha256_file(kernel), "bsh": sha256_file(bsh),
        "ovmf_code": sha256_file(code), "ovmf_vars": sha256_file(variables),
        "topology": TOPOLOGY, "tokens": tokens, "executed": counts,
        "log": hashlib.sha256(B["read_record"](out / LOG)).hexdigest(),
        "evidence": "boot-smoke", "formal_support_level": "L1_ASSEMBLABLE",
        "not_proven": list(NOT_PROVEN),
    }
    with (out / RECORD).open("x", encoding="utf-8") as fh:
        json.dump(record, fh, indent=2, sort_keys=True)
    return dict(schema=SCHEMA, image=record["image"][:12], tokens=len(tokens), **counts)


def verify(out: Path, commit: str) -> dict:
    B = runpy.run_path(str(TOOLS / "smoke-bsh-input.py"))
    if out.is_symlink() or not out.is_dir() or {p.name for p in out.iterdir()} != {LOG, RECORD}:
        raise ValueError("bad evidence set")
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("bad commit")
    r = json.loads(B["read_record"](out / RECORD))
    log = B["read_record"](out / LOG)
    if (r.get("schema") != SCHEMA or r.get("commit") != commit
            or r.get("evidence") != "boot-smoke" or r.get("formal_support_level") != "L1_ASSEMBLABLE"
            or r.get("arch") != "x86_64" or r.get("topology") != TOPOLOGY
            or r.get("not_proven") != list(NOT_PROVEN)
            or not re.fullmatch(r"[0-9a-f]{64}", r.get("image", ""))
            or hashlib.sha256(log).hexdigest() != r.get("log")):
        raise ValueError("receipt does not match evidence")
    for key in ("manifest", "efi", "kernel", "bsh", "ovmf_code", "ovmf_vars"):
        if not re.fullmatch(r"[0-9a-f]{64}", r.get(key, "")):
            raise ValueError(f"bad digest {key}")
    if any(word in log for word in (b"panic", b"archive rejected", b"X86 bsh exit=failed")):
        raise ValueError("boot log carries a failure marker")
    tokens = r["tokens"]
    if (not isinstance(tokens, list) or len(tokens) != 2
            or any(not re.fullmatch(r"[0-9a-f]{8}", t) for t in tokens) or len(set(tokens)) != 2):
        raise ValueError("bad challenge tokens")
    seen = B["body"](log)
    if seen != B["dialogue"](tokens) + b"exit 7\n" + SESSION_TAIL + PROMPT:
        raise ValueError("serial dialogue drift")
    return dict(schema=SCHEMA, commit=commit, image=r["image"][:12], tokens=tokens)


if __name__ == "__main__":
    try:
        if sys.argv[1:2] == ["--verify"]:
            if len(sys.argv) != 4:
                raise ValueError("usage: --verify OUT_DIR COMMIT")
            result = verify(Path(sys.argv[2]), sys.argv[3])
        elif len(sys.argv) == 11:
            result = main(*map(Path, sys.argv[1:]))
        else:
            print(__doc__.strip().splitlines()[-3], file=sys.stderr)
            sys.exit(2)
    except (OSError, ValueError, RuntimeError, KeyError, LedgerError) as exc:
        print(f"smoke-x86-headless-product: FAIL: {exc}", file=sys.stderr)
        sys.exit(1)
    print(json.dumps(result, sort_keys=True))
