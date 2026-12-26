#!/usr/bin/env python3
"""smoke-x86-shell-view.py —— x86 bsh 视图统一冒烟（切片 4.2，G-D4-VIEW）。

`just image-product x86-headless` 产出的产品盘在 QEMU/OVMF 串口上冷启动一次（复用
tools/smoke-bsh-input.py 的 boot/require_halt/body 与 tools/smoke-x86-headless-product.py
的 static_checks/merged_symbols），只用内建（零 spawn 窗），逐条钉死以下视图一致性：

  G-D4-VIEW motd 三种写法同字节：`cat /etc/motd`、`cd /etc; cat motd`、`cat ../etc/motd`
            的输出 = 盘内 ROOTFS.CPI 的 etc/motd 原字节（期望值取自盘本身，不另抄）；
  G-D4-VIEW 空目录：`mkdir /v` 后父视图恰列一次 `v`，子视图为空（`ls v`/`ls /v` 同视图）；
  G-D4-VIEW Tab：非根 RAM（`cat v/no<TAB>`、cwd 内 `cat ./no<TAB>`）与归档
            （`cat mo<TAB>`、`cat ../etc/mo<TAB>`）各补全一次并读回原字节；
  G-D4-VIEW 点段：`rm`/`mkdir` 目标为根或末段为 `.`/`..` → `bad path`/1，原件不动
            （守卫先于点段折叠——`rm /v/.` 不删 `v`）；
  G-D4-VIEW 键长边界：31/32/33B 文件名与 31/32B 目录名（目录后缀占 1B）无截断——
            32B 文件可读可删，33B 文件与 32B 目录 `bad path`/1，列表无截断项；
  G-D4-VIEW 归档同名：`mkdir etc`/`mkdir /etc`/`mkdir .berryver`/`cd /etc; mkdir motd`
            一律 `read-only archive`/1，归档原件仍可读。

只证明该盘在指定仿真拓扑下 bsh 的 cwd/归档回读/空目录/Tab 视图一致、键长边界成立；不证明
FAT16、并发进程、持久化、网络、两家 VM 前台或实机，不改板表 support_level。

用法：
  python3 tools/smoke-x86-shell-view.py --code OVMF_CODE --vars OVMF_VARS --output OUT_DIR
      # OUT_DIR 须为新目录；盘/清单/计划/构建树取 out/products/x86-headless 与
      # cargo-target/x86-headless 的现役件
  python3 tools/smoke-x86-shell-view.py --verify OUT_DIR COMMIT [--image IMG]
      # 离线复核回执（给 --image 时另核盘 sha、盘内 motd/命令摘要与 .berryver）
  python3 tools/smoke-x86-shell-view.py --selftest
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
ROOT = TOOLS.parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))
from imgledger import LedgerError, fat_files  # noqa: E402
from mkapp import _cpio_entries_typed  # noqa: E402

SCHEMA = "berry.x86-shell-view.v1"
LOG, RECORD = "console.log", "receipt.json"
TOPOLOGY = ("qemu-system-x86_64 q35 tcg 256M pflash(OVMF code+vars copy) usb-storage "
            "snapshot=on -vga none -serial stdio -nic none -no-reboot -d exec")
NOT_PROVEN = ("fat16", "concurrent_processes", "persistence", "network", "vmware_window",
              "virtualbox_window", "real_hardware", "ab_slots")
CHECKS = ("motd-three-spellings", "empty-dir-once", "tab-ram-non-root", "tab-archive-readback",
          "dot-segment-refused", "key-31-32-33", "dir-key-suffix", "archive-named-dir-refused",
          "full-length-file-read-delete")
PROMPT = b"bsh> "
CHALLENGES = 2
LINE_CAP = 120
# 键长边界（内核 RAMFS_NAME_MAX = 32B；目录键 `d/` 的后缀占 1B）。/v/ + 名字会越过 32B 键帽，
# 故边界件一律建在根下。
N31, N32, N33 = b"a" * 31, b"b" * 32, b"c" * 33
D31, D32 = b"d" * 31, b"e" * 32
ARCHIVE_ENTRIES = {".berryver", "bin/bsh", *(f"bin/{n}" for n in ("true", "false", "sysinfo", "seq", "wc", "printenv")),
                   "etc/x86-exec.manifest", "etc/motd", "etc/profile.bsh"}
TRANSFER = ("capture_read", "stdin_load", "ramfs_list", "ramfs_read", "ramfs_write", "ramfs_remove")


class Usage(ValueError):
    """用法错（退出 2，区别于证据不符的 1）。"""


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def disk_archive(image: Path) -> dict[str, bytes]:
    """盘内 ROOTFS.CPI 的条目表（单源 = 盘本身）：闭集钉形，motd/.berryver 原字节由它取。"""
    archive = fat_files(image, ("/ROOTFS.CPI",))["/ROOTFS.CPI"]
    entries = {name.decode("ascii"): data for name, _, data in _cpio_entries_typed(archive)}
    if set(entries) != ARCHIVE_ENTRIES:
        raise ValueError(f"ROOTFS.CPI 条目集 {sorted(entries)} ≠ {sorted(ARCHIVE_ENTRIES)}")
    return entries


def listed(*names: bytes) -> bytes:
    return b"".join(n + b"\n" for n in names)


def refused(cmd: bytes, builtin: bytes, name: bytes, text: bytes) -> bytes:
    return cmd + b"\nbsh: " + builtin + b": " + name + b": " + text + b"\n" + PROMPT


def view_plan(view: dict) -> list[tuple[bytes, bytes]]:
    """(command, reply) 序列：reply = 回显 + 输出 + 提示符。Tab 步的回显是补全后的整行。
    cwd 起点为 /，随 `cd` 变化；`ls /` 的期望按字节序排序（与内核表/bsh 排序同律）。"""
    motd, stamp = view["motd"], view["berryver"]
    root = listed(b".berryver", b"bin", b"etc")
    cat = lambda name, data: b"cat " + name + b"\n" + data + PROMPT
    bad = lambda builtin, name: b"bsh: " + builtin + b": " + name + b": bad path\n" + PROMPT
    ro = lambda name: b"bsh: mkdir: " + name + b": read-only archive\n" + PROMPT
    plan = [
        # —— 归档回读：三种写法同字节；Tab 归档两形（cwd 内与 `../`）补全后读回 ——
        (b"cat /etc/motd", cat(b"/etc/motd", motd)),
        (b"cd /etc", b"cd /etc\n" + PROMPT),
        (b"cat motd", cat(b"motd", motd)),
        (b"cat ../etc/motd", cat(b"../etc/motd", motd)),
        (b"cat /etc/nosuch", b"cat /etc/nosuch\nbsh: cat: /etc/nosuch: not found\n" + PROMPT),
        (b"echo $?", b"echo $?\n1\n" + PROMPT),
        (b"cat mo\t", cat(b"motd", motd)),
        (b"cat ../etc/mo\t", cat(b"../etc/motd", motd)),
        # —— 空目录：父视图恰一次、子视图空（相对与绝对同一张视图）——
        (b"cd /", b"cd /\n" + PROMPT),
        (b"mkdir /v", b"mkdir /v\n" + PROMPT),
        (b"ls /", b"ls /\n" + root + b"v\n" + PROMPT),
        (b"ls v", b"ls v\n" + PROMPT),
        (b"ls /v", b"ls /v\n" + PROMPT),
        # —— Tab：非根 RAM 两形（根相对 `v/` 与 cwd 内 `./`）补全后读回 ——
        (b"echo hi > v/note", b"echo hi > v/note\n" + PROMPT),
        (b"cat v/no\t", cat(b"v/note", b"hi\n")),
        (b"cd /v", b"cd /v\n" + PROMPT),
        (b"cat ./no\t", cat(b"./note", b"hi\n")),
        (b"ls", b"ls\nnote\n" + PROMPT),
        # —— 点段：根或末段 `.`/`..` 的 rm/mkdir → bad path/1；原件不动 ——
        (b"rm .", b"rm .\n" + bad(b"rm", b".")),
        (b"echo $?", b"echo $?\n1\n" + PROMPT),
        (b"rm ..", b"rm ..\n" + bad(b"rm", b"..")),
        (b"rm /v/.", b"rm /v/.\n" + bad(b"rm", b"/v/.")),
        (b"rm ./..", b"rm ./..\n" + bad(b"rm", b"./..")),
        (b"rm ../v/.", b"rm ../v/.\n" + bad(b"rm", b"../v/.")),
        (b"ls /v", b"ls /v\nnote\n" + PROMPT),
        (b"ls /", b"ls /\n" + root + b"v\n" + PROMPT),
        (b"rm /", b"rm /\n" + bad(b"rm", b"/")),
        (b"mkdir .", b"mkdir .\n" + bad(b"mkdir", b".")),
        (b"mkdir /v/..", b"mkdir /v/..\n" + bad(b"mkdir", b"/v/..")),
        (b"mkdir /", b"mkdir /\n" + bad(b"mkdir", b"/")),
        (b"cd /", b"cd /\n" + PROMPT),
        # —— 键长边界：31/32B 文件无截断且可读可删，33B 文件 bad path；目录后缀占 1B ——
        (b"echo 31 > " + N31, b"echo 31 > " + N31 + b"\n" + PROMPT),
        (b"cat " + N31, b"cat " + N31 + b"\n31\n" + PROMPT),
        (b"ls /", b"ls /\n" + listed(b".berryver", N31, b"bin", b"etc", b"v") + PROMPT),
        (b"rm " + N31, b"rm " + N31 + b"\n" + PROMPT),
        (b"cat " + N31, b"cat " + N31 + b"\nbsh: cat: " + N31 + b": not found\n" + PROMPT),
        (b"echo 32 > " + N32, b"echo 32 > " + N32 + b"\n" + PROMPT),
        (b"cat " + N32, b"cat " + N32 + b"\n32\n" + PROMPT),
        (b"ls /", b"ls /\n" + listed(b".berryver", N32, b"bin", b"etc", b"v") + PROMPT),
        (b"rm " + N32, b"rm " + N32 + b"\n" + PROMPT),
        (b"cat " + N32, b"cat " + N32 + b"\nbsh: cat: " + N32 + b": not found\n" + PROMPT),
        (b"echo 33 > " + N33, b"echo 33 > " + N33 + b"\nbsh: " + N33 + b": bad path\n" + PROMPT),
        (b"echo $?", b"echo $?\n1\n" + PROMPT),
        (b"ls /", b"ls /\n" + root + b"v\n" + PROMPT),
        (b"mkdir " + D31, b"mkdir " + D31 + b"\n" + PROMPT),
        (b"ls /", b"ls /\n" + listed(b".berryver", b"bin", D31, b"etc", b"v") + PROMPT),
        (b"rm " + D31, b"rm " + D31 + b"\n" + PROMPT),
        (b"mkdir " + D32, b"mkdir " + D32 + b"\n" + bad(b"mkdir", D32)),
        (b"echo $?", b"echo $?\n1\n" + PROMPT),
        (b"ls /", b"ls /\n" + root + b"v\n" + PROMPT),
        # —— 归档同名：目录名/归档文件名皆 read-only archive；归档原件仍可读 ——
        (b"mkdir etc", b"mkdir etc\n" + ro(b"etc")),
        (b"mkdir /etc", b"mkdir /etc\n" + ro(b"/etc")),
        (b"mkdir .berryver", b"mkdir .berryver\n" + ro(b".berryver")),
        (b"cat .berryver", b"cat .berryver\n" + stamp + PROMPT),
        (b"cd /etc", b"cd /etc\n" + PROMPT),
        (b"mkdir motd", b"mkdir motd\n" + ro(b"motd")),
        (b"cd /", b"cd /\n" + PROMPT),
        (b"ls /", b"ls /\n" + root + b"v\n" + PROMPT),
        (b"rm /v/note", b"rm /v/note\n" + PROMPT),
        (b"rm /v", b"rm /v\n" + PROMPT),
        (b"ls /", b"ls /\n" + root + PROMPT),
    ]
    return plan


def base_dialogue(B, motd: bytes) -> bytes:
    """Boot text + 盘内横幅 + 首个提示符（产品层叠在 bsh-input 基础对话上）。"""
    base = B["dialogue"]([])
    return base[:base.index(PROMPT)] + motd + base[base.index(PROMPT):]


def expected_dialogue(B, tokens, view) -> bytes:
    """首提示符 → 计划各步 → 随机挑战 → exit 7 → 新会话提示符（纯函数，--verify 共用）。"""
    out = base_dialogue(B, view["motd"])
    for _, reply in view_plan(view):
        out += reply
    for token in tokens:
        value = token.encode("ascii")
        out += b"echo " + value + b"\n" + value + b"\n" + PROMPT
    return out + b"exit 7\n" + SESSION_TAIL + view["motd"] + PROMPT


def command_count() -> int:
    return len(view_plan({"motd": b"", "berryver": b""})) + CHALLENGES + 1


def check_view_path(B, symbols, pcs, commands: int):
    """执行轨迹：首会话 = 父书挡 + 启动档首行 + `commands` 条键入命令（全部内建——零 spawn
    窗，只允许 ramfs_*/归档面之外已登记的传输桩穿插），每条键入命令紧跟内核等待点；exit
    后新会话进入 interactive 并停在等待点。"""
    entry, interactive, _, line, wait, leave = (symbols[k] for k in B["SYMBOLS"])
    transfer = {symbols[k] for k in TRANSFER}
    spawns = {symbols["spawn_capture"]}
    if not isinstance(pcs, list) or any(type(i) is not int for i in pcs):
        raise ValueError("invalid execution trace")
    first = pcs[:pcs.index(leave) + 1] if leave in pcs else []
    parent = [pc for pc in first if pc != wait and pc not in transfer]
    if (first[:3] != [entry, interactive, line] or first[-2:] != [line, leave]
            or [pc for pc in parent if pc != line] != [entry, interactive, leave]):
        raise ValueError("parent bookends drift")
    if parent.count(line) != commands + 1:  # +1: the startup profile's first line
        raise ValueError(f"command count drift: lines={parent.count(line)} want={commands + 1}")
    # The startup profile runs through run_line once before the first prompt; every
    # other line is typed, so the previous landmark (wait or line) is a wait.
    lines_at = [i for i, pc in enumerate(first) if pc == line]
    for i in lines_at[1:]:
        j = i - 1
        while j >= 0 and first[j] not in (wait, line):
            j -= 1
        if j < 0 or first[j] != wait:
            raise ValueError("command without a keyboard wait")
    if any(pc in spawns for pc in first):
        raise ValueError("a builtin-only dialogue must not spawn")
    rest = pcs[len(first):]
    if (not rest or rest[:2] != [entry, interactive] or rest[-1] != wait
            or any(pc not in set(symbols.values()) for pc in rest)):
        raise ValueError(f"new session did not reach its wait point: {len(rest)} pcs")
    return {"pcs": len(pcs), "run_line": parent.count(line), "spawn_windows": 0, "new_session_pcs": len(rest)}


def interact_view(B, vm, out, qmp, view):
    """逐条发送：先等启动文本 + 盘内横幅 + 首个提示符；此后每条命令都在完整期望回显
    （含上一条结果）出现且客机已在内核等待（QMP 观察 HLT）后才发下一行；随机挑战只在
    到达该步时生成；终态 0.25s 内无新输出。"""
    deadline = time.monotonic() + 180
    data, expected, tokens = b"", b"", []

    def expect(target: bytes) -> None:
        """读串口直到 body(data) == target（中途只见 target 的前缀，否则即证据不符）。"""
        nonlocal data
        while True:
            seen = B["body"](data).removesuffix(b"\r")
            if seen == target:
                return
            if not target.startswith(seen):
                at = next((i for i, (x, y) in enumerate(zip(seen, target)) if x != y), min(len(seen), len(target)))
                raise RuntimeError(f"unexpected COM1 output at {at}: seen={seen[max(0, at - 30):at + 40]!r} "
                                   f"want={target[max(0, at - 30):at + 40]!r}")
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([vm.stdout], [], [], remaining)[0]:
                raise RuntimeError("serial receipt timeout")
            chunk = os.read(vm.stdout.fileno(), 8192)
            out.write(chunk)
            data += chunk
            if not chunk or len(data) > 262144:
                raise RuntimeError("truncated or oversized serial receipt")

    def send(command: bytes, reply: bytes) -> None:
        nonlocal expected
        if len(command) >= LINE_CAP:
            raise RuntimeError("command exceeds the serial ring line cap")
        # The reply is pinned before the command can produce it.
        expected += reply
        B["require_halt"](qmp)
        vm.stdin.write(command + b"\n")
        vm.stdin.flush()

    expect(base_dialogue(B, view["motd"]))
    expected = base_dialogue(B, view["motd"])
    for command, reply in view_plan(view):
        send(command, reply)
        expect(expected)
    for _ in range(CHALLENGES):
        token = secrets.token_hex(4)
        if token in tokens:
            raise RuntimeError("duplicate challenge")
        tokens.append(token)
        value = token.encode("ascii")
        send(b"echo " + value, b"echo " + value + b"\n" + value + b"\n" + PROMPT)
        expect(expected)
    send(b"exit 7", b"exit 7\n" + SESSION_TAIL + view["motd"] + PROMPT)
    expect(expected)
    if select.select([vm.stdout], [], [], 0.25)[0] or vm.poll() is not None:
        raise RuntimeError("unstable terminal receipt")
    return tokens


def default_inputs():
    td, product = ROOT / "cargo-target/x86-headless", ROOT / "out/products/x86-headless"
    musl = td / "x86_64-unknown-linux-musl/release"
    return dict(image=product / "berryos-x86-headless.img", manifest=product / "x86-headless.manifest.txt",
                plan=product / "resolved-plan.json", bsh=musl / "bsh",
                kernel=td / "x86_64-unknown-none/release/berry-x86",
                efi=td / "x86_64-unknown-uefi/release/berrydump-x86.efi", bsh_map=td / "bsh.map",
                child_maps={n: musl / f"{n}.map" for n in CHILDREN})


def main(code: Path, variables: Path, out: Path, **paths):
    if out.exists() or out.is_symlink():
        raise ValueError("OUT_DIR 须为新目录")
    image, manifest, plan = paths["image"], paths["manifest"], paths["plan"]
    bsh, kernel, efi, bsh_map = (paths[k] for k in ("bsh", "kernel", "efi", "bsh_map"))
    doc = static_checks(image, manifest, plan)
    S, B = PRODUCT, runpy.run_path(str(TOOLS / "smoke-bsh-input.py"))
    V = runpy.run_path(str(TOOLS / "verify-product-image.py"))
    ledger = V["parse_manifest"](manifest.read_text(encoding="utf-8"))
    for entry, path in ((V["X86_SOURCES"]["efi"], efi), (V["X86_SOURCES"]["kernel"], kernel)):
        if ledger.get(entry) != sha256_file(path):
            raise ValueError(f"{entry}: 账本 ≠ 源件 {path}")
    symbols = S["merged_symbols"](B, bsh_map, paths["child_maps"])
    entries = disk_archive(image)
    children = {n: hashlib.sha256(entries[f"bin/{n}"]).hexdigest() for n in CHILDREN}
    bsh_sha = hashlib.sha256(entries["bin/bsh"]).hexdigest()
    if bsh_sha != sha256_file(bsh):
        raise ValueError("bin/bsh in ROOTFS.CPI ≠ bsh source ELF")
    stamp = entries[".berryver"].decode("ascii").strip()
    parts = stamp.split("|")
    if len(parts) != 3 or not parts[2].startswith("v") or not parts[2][1:]:
        raise ValueError(f".berryver 形不符：{stamp!r}")
    identity = S["identity_of"](parts[2][1:], doc["product"]["board"], doc["product"]["form"])
    view = {"motd": entries["etc/motd"], "berryver": entries[".berryver"]}
    commit = subprocess.run(["git", "rev-parse", "HEAD"], check=True, capture_output=True,
                            text=True).stdout.strip()
    before = sha256_file(image)
    out.mkdir(parents=True)
    with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
        tokens, pcs = B["boot"](Path(tmp), code, variables, image, out / LOG, symbols, False,
                                drive_guest=lambda vm, out_, qmp, screen=None: interact_view(B, vm, out_, qmp, view),
                                validate=lambda sym, trace: check_view_path(B, sym, trace, command_count()))
    if sha256_file(image) != before:
        raise ValueError("source disk changed")
    counts = check_view_path(B, symbols, pcs, command_count())
    log = B["read_record"](out / LOG)
    if B["body"](log) != expected_dialogue(B, tokens, view):
        raise ValueError("serial transcript drift")
    record = {
        "schema": SCHEMA, "commit": commit,
        "product": doc["product"]["name"], "form": doc["product"]["form"], "arch": "x86_64",
        "board": doc["product"]["board"], "identity": identity,
        "image_size_mib": doc["storage"]["image_size_mib"],
        "image": before, "manifest": sha256_file(manifest),
        "efi": sha256_file(efi), "kernel": sha256_file(kernel), "bsh": bsh_sha,
        "children": children,
        "ovmf_code": sha256_file(code), "ovmf_vars": sha256_file(variables),
        "topology": TOPOLOGY, "tokens": tokens, "commands": command_count(), "executed": counts,
        "motd_hex": view["motd"].hex(), "motd_sha256": hashlib.sha256(view["motd"]).hexdigest(),
        "berryver_hex": view["berryver"].hex(),
        "log": hashlib.sha256(log).hexdigest(),
        "evidence": "boot-smoke", "formal_support_level": "L1_ASSEMBLABLE",
        "checks": list(CHECKS), "not_proven": list(NOT_PROVEN),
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
    identity = r.get("identity")
    if (r.get("schema") != SCHEMA or r.get("commit") != commit
            or r.get("evidence") != "boot-smoke" or r.get("formal_support_level") != "L1_ASSEMBLABLE"
            or r.get("arch") != "x86_64" or r.get("topology") != TOPOLOGY
            or r.get("checks") != list(CHECKS) or r.get("not_proven") != list(NOT_PROVEN)
            or not isinstance(identity, dict) or set(identity) != {"semver", "machine", "board", "form"}
            or identity["machine"] != "x86_64" or identity["board"] != r.get("board")
            or r.get("form") != identity["form"]
            or not re.fullmatch(r"[0-9A-Za-z.+-]+", identity["semver"] or "")
            or not isinstance(r.get("children"), dict) or set(r["children"]) != set(CHILDREN)
            or not isinstance(r.get("motd_hex"), str) or not re.fullmatch(r"(?:[0-9a-f]{2})+", r["motd_hex"])
            or hashlib.sha256(bytes.fromhex(r["motd_hex"])).hexdigest() != r.get("motd_sha256")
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
    commands, executed = r.get("commands"), r.get("executed")
    if (type(commands) is not int or commands != command_count() or not isinstance(executed, dict)
            or set(executed) != {"pcs", "run_line", "spawn_windows", "new_session_pcs"}
            or executed["run_line"] != commands + 1 or executed["spawn_windows"] != 0
            or any(type(executed[k]) is not int or executed[k] <= 0 for k in ("pcs", "new_session_pcs"))):
        raise ValueError("execution receipt drift")
    view = {"motd": bytes.fromhex(r["motd_hex"]), "berryver": r.get("berryver_hex")}
    if not isinstance(view["berryver"], str) or not re.fullmatch(r"(?:[0-9a-f]{2}){8,64}", view["berryver"]):
        raise ValueError("bad .berryver record")
    view["berryver"] = bytes.fromhex(r["berryver_hex"])
    if B["body"](log) != expected_dialogue(B, tokens, view):
        raise ValueError("serial dialogue drift")
    if image is not None:
        if sha256_file(image) != r["image"]:
            raise ValueError("image digest drift")
        entries = disk_archive(image)
        if entries["etc/motd"] != view["motd"] or entries[".berryver"] != view["berryver"]:
            raise ValueError("archive motd/.berryver drift")
        children = {"bsh": r["bsh"], **r["children"]}
        if (children != {"bsh": hashlib.sha256(entries["bin/bsh"]).hexdigest(),
                         **{n: hashlib.sha256(entries[f"bin/{n}"]).hexdigest() for n in CHILDREN}}
                or not entries[".berryver"].decode("ascii").strip().endswith("|v" + identity["semver"])):
            raise ValueError("archive children or .berryver drift")
    return dict(schema=SCHEMA, commit=commit, image=r["image"][:12], tokens=tokens, identity=identity,
                checks=list(CHECKS), executed=executed, image_bound=image is not None)


def selftest() -> dict:
    """宿主自检（零 QEMU）：期望对话的钉点、轨迹判据正负例、离线复核的接受与拒面。"""
    B = runpy.run_path(str(TOOLS / "smoke-bsh-input.py"))
    motd = b"BerryOS banner \xe2\x80\x94 line\n"
    stamp = b"0123abcd|level 1|v0.2.1-beta.16"
    view = {"motd": motd, "berryver": stamp}
    text = expected_dialogue(B, ["0123abcd", "89abcdef"], view)
    assert text.count(motd) == 7, "banner before each of the two sessions + five motd read-backs"
    assert (b"bsh> cat /etc/motd\n" + motd + b"bsh> cd /etc\nbsh> cat motd\n" + motd
            + b"bsh> cat ../etc/motd\n" + motd + b"bsh> " in text)
    assert b"bsh> ls /\n.berryver\nbin\netc\nv\nbsh> ls v\nbsh> ls /v\nbsh> " in text, "empty dir once, child empty"
    assert b"bsh> cat v/no\te" not in text and b"bsh> cat v/note\nhi\nbsh> " in text
    assert b"bsh> cat ./note\nhi\nbsh> ls\nnote\nbsh> " in text
    assert b"bsh> rm /v/.\nbsh: rm: /v/.: bad path\nbsh> " in text
    assert b"bsh> ls /v\nnote\nbsh> ls /\n.berryver\nbin\netc\nv\nbsh> rm /\nbsh: rm: /: bad path\nbsh> " in text
    assert b"bsh> cat " + N32 + b"\n32\nbsh> ls /\n.berryver\n" + N32 + b"\nbin\netc\nv\nbsh> " in text
    assert (b"bsh: " + N33 + b": bad path\nbsh> echo $?\n1\nbsh> ls /\n.berryver\nbin\netc\nv\nbsh> mkdir "
            + D31 + b"\nbsh> " in text), "33B refused without a truncated entry"
    assert b"bsh> mkdir " + D32 + b"\nbsh: mkdir: " + D32 + b": bad path\nbsh> " in text
    assert (text.count(b"read-only archive") == 4
            and b"bsh> mkdir .berryver\nbsh: mkdir: .berryver: read-only archive\nbsh> cat .berryver\n"
            + stamp + b"bsh> " in text)
    assert b"\t" not in text and command_count() == len(view_plan(view)) + CHALLENGES + 1
    # 轨迹：父书挡 + 启动档首行 + N 条键入命令 + 新会话等待点。
    sym = {k: 0x1000 * (i + 1) for i, k in enumerate(B["SYMBOLS"])}
    sym.update({k: 0x9000 + 0x100 * i for i, k in enumerate(TRANSFER)})
    sym["spawn_capture"] = 0x9900
    entry, interactive, _, line, wait, leave = (sym[k] for k in B["SYMBOLS"])
    n = command_count()
    typed = lambda: [wait, line]
    ok = ([entry, interactive, line] + typed() + [sym["ramfs_write"]] + typed() * (n - 2)
          + [wait, line, leave] + [entry, interactive, line, wait])
    counts = check_view_path(B, sym, ok, n)
    assert counts["run_line"] == n + 1 and counts["spawn_windows"] == 0, counts
    bad = {
        "command drift": ok[:5] + ok[7:],
        "no new session": ok[:-4],
        "profile line after a wait": [entry, interactive, wait, line] + ok[3:],
        "command without a wait": ok[:6] + [sym["ramfs_read"]] + ok[7:],
        "builtin dialogue spawned": ok[:5] + [sym["spawn_capture"]] + ok[5:],
        "untracked pc": ok[:-1] + [0x7F0000, wait],
    }
    for label, pcs in bad.items():
        try:
            check_view_path(B, sym, pcs, n)
        except ValueError:
            continue
        raise AssertionError(f"trace validator accepted {label}")
    # 离线复核：合成证据对（CRLF 串口形）接受；篡改逐拒；用法外参数不是这里的面。
    with tempfile.TemporaryDirectory() as tmp:
        ev = Path(tmp) / "ev"
        ev.mkdir()
        log = text.replace(b"\n", b"\r\n")
        (ev / LOG).write_bytes(log)
        r = {"schema": SCHEMA, "commit": "0" * 40, "identity": {"semver": "0.2.1-beta.16", "machine": "x86_64",
                                                                "board": "x86-uefi-virt", "form": "server-headless"},
             "board": "x86-uefi-virt", "form": "server-headless", "arch": "x86_64", "topology": TOPOLOGY,
             "checks": list(CHECKS), "not_proven": list(NOT_PROVEN), "evidence": "boot-smoke",
             "formal_support_level": "L1_ASSEMBLABLE", "children": {n: "1" * 64 for n in CHILDREN},
             "motd_hex": motd.hex(), "motd_sha256": hashlib.sha256(motd).hexdigest(),
             "berryver_hex": stamp.hex(), "log": hashlib.sha256(log).hexdigest(),
             "tokens": ["0123abcd", "89abcdef"], "commands": n,
             "executed": {"pcs": 400, "run_line": n + 1, "spawn_windows": 0, "new_session_pcs": 4}}
        for k in ("image", "manifest", "efi", "kernel", "bsh", "ovmf_code", "ovmf_vars"):
            r[k] = "2" * 64
        for label, mutate in {
            "accept": lambda: None,
            "log": lambda: (ev / LOG).write_bytes(log + b"panic\r\n"),
            "commit": lambda: None,
            "motd": lambda: r.update(motd_hex=b"x".hex()),
            "berryver": lambda: r.pop("berryver_hex"),
            "lines": lambda: r["executed"].update(run_line=n),
            "spawned": lambda: r["executed"].update(spawn_windows=1),
            "check list": lambda: r.update(checks=list(CHECKS[:-1])),
        }.items():
            mutate()
            (ev / RECORD).write_text(json.dumps(r))
            try:
                out = verify(ev, "1" * 40 if label == "commit" else r["commit"])
            except ValueError:
                assert label != "accept", "verify rejected its own evidence"
                continue
            assert label == "accept", f"verify accepted tampered evidence: {label}"
            assert out["image_bound"] is False and out["checks"] == list(CHECKS)
        (ev / "extra.txt").write_text("x")
        try:
            verify(ev, r["commit"])
        except ValueError:
            pass
        else:
            raise AssertionError("verify accepted an extra evidence file")
    return {"schema": SCHEMA, "selftest": "ok", "commands": command_count(), "checks": list(CHECKS)}


PRODUCT = runpy.run_path(str(TOOLS / "smoke-x86-headless-product.py"))
CHILDREN, SESSION_TAIL = PRODUCT["CHILDREN"], PRODUCT["SESSION_TAIL"]
static_checks = PRODUCT["static_checks"]

if __name__ == "__main__":
    try:
        if sys.argv[1:2] == ["--selftest"]:
            if len(sys.argv) != 2:
                raise Usage("用法：--selftest")
            result = selftest()
        elif sys.argv[1:2] == ["--verify"]:
            argv = sys.argv[1:]
            image = None
            if len(argv) == 5 and argv[3] == "--image":
                image, argv = Path(argv[4]), argv[:3]
            if len(argv) != 3:
                raise Usage("用法：--verify OUT_DIR COMMIT [--image IMG]")
            result = verify(Path(argv[1]), argv[2], image)
        else:
            # 只认 --code/--vars/--output 三对参数（各恰一次）——名值对外的形一律用法错。
            flags = {}
            rest = sys.argv[1:]
            while rest:
                if len(rest) < 2 or rest[0] not in ("--code", "--vars", "--output") or rest[0] in flags:
                    raise Usage("用法：--code OVMF_CODE --vars OVMF_VARS --output OUT_DIR")
                flags[rest[0]] = Path(rest[1])
                rest = rest[2:]
            if set(flags) != {"--code", "--vars", "--output"}:
                raise Usage("用法：--code OVMF_CODE --vars OVMF_VARS --output OUT_DIR")
            code, variables, out = flags["--code"], flags["--vars"], flags["--output"]
            result = main(code, variables, out, **default_inputs())
    except Usage as exc:
        print(f"smoke-x86-shell-view: {exc}", file=sys.stderr)
        sys.exit(2)
    except (OSError, ValueError, RuntimeError, KeyError, LedgerError) as exc:
        print(f"smoke-x86-shell-view: FAIL: {exc}", file=sys.stderr)
        sys.exit(1)
    print(json.dumps(result, sort_keys=True))
