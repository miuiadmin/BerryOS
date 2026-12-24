#!/usr/bin/env python3
"""smoke-x86-headless-product.py —— x86_64 server-headless 产品盘 OVMF 串口 bsh> boot-smoke。

证据腿定位（2026-12-24/25，方向 12）：`just image-product x86-headless` 产出的 GPT/FAT32 raw
产品盘（/EFI/BOOT/BOOTX64.EFI + /KERNEL.ELF + /ROOTFS.CPI，ROOTFS.CPI = .berryver + bin/bsh
+ 清单子 ELF bin/xhello|xtrue|xcount + etc/x86-exec.manifest）在 QEMU/OVMF（q35/TCG/256M，pflash 临时 VARS 副本，
raw snapshot，USB 盘，-vga none，串口 stdio）冷启动一次：

  READY 对话 → `xhello`（第二用户窗执行清单登记的子 ELF，输出 + `$?`=42）→ `run nosuch`
  （未知名拒绝，127）→ 两条随机挑战 echo 回显 → `exit 7` → 新会话再出 `bsh> `
  （内核 bsh-session：exit 回到新 Shell，不杀控制台），外加 -d exec 执行轨迹钉板
  （复用 tools/smoke-bsh-input.py 的 boot/require_halt/dialogue/body/check_path 与
  tools/smoke-bsh-exec.py 的子窗归属判据）。

只证明「该盘在指定仿真拓扑冷启动到串口 Shell、可交互、可执行清单登记的子 ELF 并拒绝未知名」；
不改板表 support_level，不证明 Core 完整、文件系统意义上的通用装载器、持久化、网络、A/B、
VMware/VirtualBox 前台或实机。

用法：
  python3 tools/smoke-x86-headless-product.py OVMF_CODE OVMF_VARS IMG MANIFEST PLAN OUT_DIR \\
      BSH_ELF KERNEL_ELF EFI BSH_MAP XHELLO_MAP XTRUE_MAP XCOUNT_MAP     # OUT_DIR 须为新目录
  python3 tools/smoke-x86-headless-product.py --verify OUT_DIR COMMIT [--image IMG]
      离线复核回执（给出 --image 时另核盘 sha 与盘内 ROOTFS.CPI 子 ELF 摘要）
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
from imgledger import LedgerError, X86_BOOT_ENTRIES, fat_files, image_mismatches  # noqa: E402
from mkapp import _cpio_entries_typed  # noqa: E402

SCHEMA = "berry.x86-headless-product.v2"
LOG, RECORD = "console.log", "receipt.json"
TOPOLOGY = ("qemu-system-x86_64 q35 tcg 256M pflash(OVMF code+vars copy) usb-storage "
            "snapshot=on -vga none -serial stdio -nic none -no-reboot -d exec")
NOT_PROVEN = ("core_complete", "general_elf_loader", "persistence", "network", "vmware_window",
              "virtualbox_window", "real_hardware", "ab_slots", "release_edition")
CHILDREN = ("xhello", "xtrue", "xcount")
CHILD_SYMBOLS = ("_start", "__berry_x86_channel_recv", "__berry_x86_channel_send",
                 "__berry_x86_process_exit")
# 对话（tools/smoke-bsh-exec.py steps 同形 + smoke-bsh-session.py 会话尾形）。
CHILD_OUT = b"xhello: external ELF executed\n"
NOT_FOUND = b"bsh: run: nosuch: not found\n"
SESSION_TAIL = (b"X86 bsh output EOF\nX86 bsh CRT argv + TLS ok, user mappings revoked\n"
                b"X86 bsh exit=7\nX86 bsh session closed\nX86 bsh pages ready\n")
PROMPT = b"bsh> "
CHALLENGES = 2


class Usage(ValueError):
    """用法错（退出 2，区别于证据不符的 1）。"""


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def expected_dialogue(B, tokens):
    """READY → xhello/$? → run nosuch/$? → echo×N → exit 7 → 新会话提示符（纯函数，--verify 共用）。"""
    out = B["dialogue"]([])
    out += b"xhello\n" + CHILD_OUT + PROMPT
    out += b"echo $?\n42\n" + PROMPT
    out += b"run nosuch\n" + NOT_FOUND + PROMPT
    out += b"echo $?\n127\n" + PROMPT
    for token in tokens:
        value = token.encode("ascii")
        out += b"echo " + value + b"\n" + value + b"\n" + PROMPT
    return out + b"exit 7\n" + SESSION_TAIL + PROMPT


def interact_exec_session(B, vm, out, qmp):
    """逐条发送：完整期望回显（含上一条结果）出现且客机已在内核等待（QMP 观察 HLT）
    后才发下一行；随机挑战只在到达该步时生成；终态 0.25s 内无新输出。"""
    deadline = time.monotonic() + 150
    data, expected, tokens = b"", B["dialogue"]([]), []
    plan = [(b"xhello", b"xhello\n" + CHILD_OUT + PROMPT),
            (b"echo $?", b"echo $?\n42\n" + PROMPT),
            (b"run nosuch", b"run nosuch\n" + NOT_FOUND + PROMPT),
            (b"echo $?", b"echo $?\n127\n" + PROMPT)]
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
        if expected.endswith(SESSION_TAIL + PROMPT):
            if select.select([vm.stdout], [], [], 0.25)[0] or vm.poll() is not None:
                raise RuntimeError("unstable terminal receipt")
            return tokens
        B["require_halt"](qmp)
        if plan:
            command, reply = plan.pop(0)
        elif len(tokens) < CHALLENGES:
            token = secrets.token_hex(4)
            if token in tokens:
                raise RuntimeError("duplicate challenge")
            tokens.append(token)
            value = token.encode("ascii")
            command, reply = b"echo " + value, b"echo " + value + b"\n" + value + b"\n" + PROMPT
        else:
            command, reply = b"exit 7", b"exit 7\n" + SESSION_TAIL + PROMPT
        if len(command) >= 16:
            raise RuntimeError("command exceeds UART FIFO")
        expected += reply
        vm.stdin.write(command + b"\n")
        vm.stdin.flush()


def load_symbols(map_path: Path, names, prefix=""):
    rows = [r.split() for r in map_path.read_text().splitlines() if r.strip()]
    out = {}
    for name in names:
        found = [r for r in rows if r[-1] == name]
        if len(found) != 1:
            raise ValueError(f"ambiguous symbol {name} in {map_path.name}")
        out[prefix + name] = int(found[0][0], 16)
    return out


def merged_symbols(B, bsh_map: Path, child_maps: dict[str, Path]):
    symbols = load_symbols(bsh_map, B["SYMBOLS"])
    symbols["spawn"] = load_symbols(bsh_map, ["__berry_x86_guest_spawn"])["__berry_x86_guest_spawn"]
    symbols.update(load_symbols(child_maps["xhello"], CHILD_SYMBOLS, "child_"))
    if len(set(symbols.values())) != len(symbols):
        raise ValueError("aliased exec evidence")
    return symbols


def check_exec_session_path(B, symbols, pcs):
    """执行轨迹：首会话 = 父书挡 + 7 条命令 + 两个 spawn 窗（恰一窗含 xhello 四桩且
    _start 居首、拒绝窗零子符号、子符号不逸出）；exit 后新会话进入 interactive 并停在等待点。"""
    if not isinstance(pcs, list) or any(type(i) is not int for i in pcs):
        raise ValueError("invalid execution trace")
    entry, interactive, _, line, wait, leave = (symbols[k] for k in B["SYMBOLS"])
    spawn = symbols["spawn"]
    child = {symbols["child_" + n] for n in CHILD_SYMBOLS}
    first = pcs[:pcs.index(leave) + 1]
    parent = [pc for pc in first if pc != spawn and pc not in child and pc != wait]
    if (first[:2] != [entry, interactive] or first[-2:] != [line, leave]
            or [pc for pc in parent if pc != line] != [entry, interactive, leave]
            or parent.count(line) != 7):
        raise ValueError("parent bookends or command count drift")
    if not all(i and pcs[i - 1] == wait for i, pc in enumerate(first) if pc == line):
        raise ValueError("command without a keyboard wait")
    starts = [i for i, pc in enumerate(first) if pc == spawn]
    if len(starts) != 2:
        raise ValueError(f"spawn attempts {len(starts)} != 2")
    windows = []
    for begin in starts:
        if begin < 3 or first[begin - 1] != line or first[begin - 2] != wait:
            raise ValueError("spawn outside a command")
        end = begin
        while end < len(first) and first[end] not in (line, wait, leave):
            end += 1
        windows.append((begin, end))
    live = [(b, e) for b, e in windows if any(pc in child for pc in first[b:e])]
    if len(live) != 1:
        raise ValueError("pinned child ran more than once")
    begin, end = live[0]
    window = first[begin:end]
    # 子窗内四桩须齐备且 _start 为首个子桩；TB 起始日志的首现序不作契约（本地 23 次
    # 实跑见 2 次 _start→exit→recv→send 而串口输出与退出码均正确——行为序由对话
    # 转录证明：xhello 输出先于 `$?`=42）。
    firsts = [window.index(pc) for pc in child if pc in window]
    if (len(firsts) != len(child) or min(firsts) != 1
            or window[1] != symbols["child__start"]
            or any(pc != spawn and pc not in child for pc in window)):
        raise ValueError("child symbols missing or foreign pc in window")
    for other in windows:
        if other != (begin, end) and any(pc in child for pc in first[other[0]:other[1]]):
            raise ValueError("child symbols in a rejected window")
    rest = pcs[len(first):]
    allowed = set(symbols.values())
    if (not rest or rest[:2] != [entry, interactive] or rest[-1] != wait
            or any(pc not in allowed for pc in rest)):
        raise ValueError(f"new session did not reach its wait point: {len(rest)} pcs")
    return {"pcs": len(pcs), "run_line": parent.count(line), "spawn_windows": len(windows),
            "child_window_pcs": len(window), "new_session_pcs": len(rest)}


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


MANIFEST = runpy.run_path(str(TOOLS / "x86-exec-manifest.py"))


def archive_children(image: Path, maps: dict[str, Path]) -> dict:
    """从盘内 ROOTFS.CPI 自算子 ELF 摘要，并把归档清单 etc/x86-exec.manifest 与
    盘内字节、三份 lld 映射逐行对账（窗序 = 清单序 = 映射基址序；单源 = 盘本身）。"""
    archive = fat_files(image, ("/ROOTFS.CPI",))["/ROOTFS.CPI"]
    entries = {name.decode("ascii"): data for name, _, data in _cpio_entries_typed(archive)}
    want = {".berryver", "bin/bsh", *(f"bin/{n}" for n in CHILDREN), "etc/x86-exec.manifest"}
    if set(entries) != want:
        raise ValueError(f"ROOTFS.CPI 条目集 {sorted(entries)} ≠ {sorted(want)}")
    rows = [line.split(" ") for line in entries["etc/x86-exec.manifest"].decode("ascii").splitlines()]
    if [r[0] for r in rows] != list(CHILDREN):
        raise ValueError(f"清单窗序 {[r[0] for r in rows]} ≠ {list(CHILDREN)}")
    for name, hexes in ((r[0], r[1:]) for r in rows):
        data = entries[f"bin/{name}"]
        symbols = MANIFEST["symbol"]
        rows_ = maps[name].read_text(encoding="utf-8").splitlines()
        want_row = [str(len(data)), f"{symbols(rows_, '_start'):x}",
                    *(f"{symbols(rows_, n):x}" for n, _ in MANIFEST["STUBS"])]
        if hexes != want_row:
            raise ValueError(f"清单行 {name} 与盘内字节/映射不符：{hexes} ≠ {want_row}")
    return {"bsh": hashlib.sha256(entries["bin/bsh"]).hexdigest(),
            **{n: hashlib.sha256(entries[f"bin/{n}"]).hexdigest() for n in CHILDREN}}


def main(code: Path, variables: Path, image: Path, manifest: Path, plan: Path, out: Path,
         bsh: Path, kernel: Path, efi: Path, bsh_map: Path, *child_maps: Path):
    if len(child_maps) != 3 or out.exists() or out.is_symlink():
        raise ValueError("须给三份子 ELF 映射且 OUT_DIR 须为新目录")
    doc = static_checks(image, manifest, plan)
    V = runpy.run_path(str(TOOLS / "verify-product-image.py"))
    ledger = V["parse_manifest"](manifest.read_text(encoding="utf-8"))
    for entry, path in ((V["X86_SOURCES"]["efi"], efi), (V["X86_SOURCES"]["kernel"], kernel)):
        if ledger.get(entry) != sha256_file(path):
            raise ValueError(f"{entry}: 账本 ≠ 源件 {path}")
    B = runpy.run_path(str(TOOLS / "smoke-bsh-input.py"))
    maps = dict(zip(CHILDREN, child_maps))
    symbols = merged_symbols(B, bsh_map, maps)
    children = archive_children(image, maps)
    if children["bsh"] != sha256_file(bsh):
        raise ValueError("bin/bsh in ROOTFS.CPI ≠ bsh source ELF")
    commit = subprocess.run(["git", "rev-parse", "HEAD"], check=True, capture_output=True,
                            text=True).stdout.strip()
    before = sha256_file(image)
    out.mkdir(parents=True)
    with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
        tokens, pcs = B["boot"](Path(tmp), code, variables, image, out / LOG, symbols, False,
                                drive_guest=lambda vm, out_, qmp, screen=None:
                                interact_exec_session(B, vm, out_, qmp),
                                validate=lambda sym, trace: check_exec_session_path(B, sym, trace))
    if sha256_file(image) != before:
        raise ValueError("source disk changed")
    counts = check_exec_session_path(B, symbols, pcs)
    record = {
        "schema": SCHEMA, "commit": commit,
        "product": doc["product"]["name"], "form": doc["product"]["form"], "arch": "x86_64",
        "board": doc["product"]["board"], "image_size_mib": doc["storage"]["image_size_mib"],
        "image": before, "manifest": sha256_file(manifest),
        "efi": sha256_file(efi), "kernel": sha256_file(kernel), "bsh": children["bsh"],
        "children": {n: children[n] for n in CHILDREN},
        "ovmf_code": sha256_file(code), "ovmf_vars": sha256_file(variables),
        "topology": TOPOLOGY, "tokens": tokens, "executed": counts,
        "log": hashlib.sha256(B["read_record"](out / LOG)).hexdigest(),
        "evidence": "boot-smoke", "formal_support_level": "L1_ASSEMBLABLE",
        "not_proven": list(NOT_PROVEN),
    }
    with (out / RECORD).open("x", encoding="utf-8") as fh:
        json.dump(record, fh, indent=2, sort_keys=True)
    return dict(schema=SCHEMA, image=record["image"][:12], tokens=len(tokens), **counts)


def verify(out: Path, commit: str, image: Path | None = None) -> dict:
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
            or not isinstance(r.get("children"), dict) or set(r["children"]) != set(CHILDREN)
            or hashlib.sha256(log).hexdigest() != r.get("log")):
        raise ValueError("receipt does not match evidence")
    digests = [r.get(k) for k in ("image", "manifest", "efi", "kernel", "bsh", "ovmf_code", "ovmf_vars")]
    if any(not re.fullmatch(r"[0-9a-f]{64}", d or "") for d in digests + list(r["children"].values())):
        raise ValueError("bad digest")
    if any(word in log for word in (b"panic", b"archive rejected", b"X86 bsh exit=failed",
                                    b"stale execution context")):
        raise ValueError("boot log carries a failure marker")
    tokens = r["tokens"]
    if (not isinstance(tokens, list) or len(tokens) != CHALLENGES
            or any(not re.fullmatch(r"[0-9a-f]{8}", t) for t in tokens) or len(set(tokens)) != len(tokens)):
        raise ValueError("bad challenge tokens")
    if B["body"](log) != expected_dialogue(B, tokens):
        raise ValueError("serial dialogue drift")
    if image is not None:
        if sha256_file(image) != r["image"]:
            raise ValueError("image digest drift")
        # Offline image binding checks the archive's own manifest and child bytes;
        # its map-derived addresses were already checked during image-product. No
        # build tree is required for --verify on CI/release evidence.
        archive = fat_files(image, ("/ROOTFS.CPI",))["/ROOTFS.CPI"]
        entries = {name.decode("ascii"): data for name, _, data in _cpio_entries_typed(archive)}
        for name, digest in {"bsh": r["bsh"], **r["children"]}.items():
            if hashlib.sha256(entries[f"bin/{name}"]).hexdigest() != digest:
                raise ValueError(f"archive child digest drift: {name}")
    return dict(schema=SCHEMA, commit=commit, image=r["image"][:12], tokens=tokens,
                image_bound=image is not None)


if __name__ == "__main__":
    try:
        if sys.argv[1:2] == ["--verify"]:
            argv = sys.argv[1:]
            image = None
            if len(argv) == 5 and argv[3] == "--image":
                image, argv = Path(argv[4]), argv[:3]
            if len(argv) != 3:
                raise Usage("usage: --verify OUT_DIR COMMIT [--image IMG]")
            result = verify(Path(argv[1]), argv[2], image)
        elif len(sys.argv) == 14:
            result = main(*map(Path, sys.argv[1:]))
        else:
            raise Usage("用法：smoke-x86-headless-product.py OVMF_CODE OVMF_VARS IMG MANIFEST PLAN OUT_DIR "
                        "BSH_ELF KERNEL_ELF EFI BSH_MAP XHELLO_MAP XTRUE_MAP XCOUNT_MAP")
    except Usage as exc:
        print(f"smoke-x86-headless-product: {exc}", file=sys.stderr)
        sys.exit(2)
    except (OSError, ValueError, RuntimeError, KeyError, LedgerError) as exc:
        print(f"smoke-x86-headless-product: FAIL: {exc}", file=sys.stderr)
        sys.exit(1)
    print(json.dumps(result, sort_keys=True))
