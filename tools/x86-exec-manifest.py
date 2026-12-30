#!/usr/bin/env python3
"""x86-exec-manifest.py —— x86 内核 bsh-exec 的归档清单生成/复核（宿主侧单源）。

内核不再烘焙子 ELF 元数据：`ROOTFS.CPI` 内 `etc/x86-exec.manifest` 按窗序逐行列出
`<name> <len> <entry> <exit> <send> <recv>`（十进制长度、无前缀十六进制地址），内核
`bsh_start::pinned()` 以此建运行时注册表（上限 6 = child_pt/l2 窗表），并要求归档
`bin/*` 与清单互为闭集；`entry` 须等于 ELF 头 e_entry，三桩地址须落在
`[base, base+len)`，spawn 时再核页权限与桩字节模式。桌面组各自追加 IPC 桩地址；
进程控制权仍只给 svcmgr。

用法：
  x86-exec-manifest.py OUT name=<elf>:<map> ...         # 生成（地址取自 lld -Map）
  x86-exec-manifest.py --check MANIFEST name=<elf>:<map> ...   # 复核：须与再生成文本全等
退出：0 过；1 清单/ELF/映射不符；2 用法错。
"""
from __future__ import annotations

import re
import struct
import sys
from pathlib import Path

CHILD_CAP = 7
# GUI service names are longer than the original shell preview's 11-byte
# window.  Keep the manifest closed-set rule, but allow the production
# launcher name (``berry-launcher``) and the four desktop children.
NAME_MAX = 16
NAME = re.compile(rf"[a-z0-9_-]{{1,{NAME_MAX}}}\Z")
STUBS = (("__berry_x86_process_exit", "exit"), ("__berry_x86_channel_send", "send"),
         ("__berry_x86_channel_recv", "recv"))


def symbol(rows, name):
    found = [r.split()[0] for r in rows if r.split()[-1:] == [name]]
    if len(found) != 1:
        raise ValueError(f"{name}: 须恰一处，实得 {len(found)}")
    return int(found[0], 16)


def row(pair: str) -> str:
    spec, _, rest = pair.partition("=")
    elf_path, _, map_path = rest.partition(":")
    if not (NAME.fullmatch(spec) and spec != "bsh" and elf_path and map_path):
        raise ValueError(f"条目须为 name=<elf>:<map> 且 name ∈ [a-z0-9_-]{{1,{NAME_MAX}}} ≠ bsh：{pair}")
    data = Path(elf_path).read_bytes()
    rows = Path(map_path).read_text(encoding="utf-8").splitlines()
    if data[:4] != b"\x7fELF" or data[4] != 2 or struct.unpack_from("<H", data, 18)[0] != 62:
        raise ValueError(f"{spec}: 非 ELF64 x86-64")
    entry = struct.unpack_from("<Q", data, 24)[0]
    if symbol(rows, "_start") != entry:
        raise ValueError(f"{spec}: 映射 _start ≠ ELF 头 e_entry")
    addrs = [symbol(rows, n) for n, _ in STUBS]
    if spec in ("svcmgr", "guifbd", "gui-inputd", "gui-wmd", "berry-launcher", "berryctl"):
        addrs.append(symbol(rows, "__berry_x86_ipc"))
    if not all(entry <= a < entry + len(data) for a in addrs):
        raise ValueError(f"{spec}: 桩地址越出映像跨度")
    return " ".join([spec, str(len(data)), f"{entry:x}", *(f"{a:x}" for a in addrs)])


def generate(pairs) -> str:
    names = [p.partition("=")[0] for p in pairs]
    if not pairs or len(pairs) > CHILD_CAP or len(set(names)) != len(names):
        raise ValueError(f"清单须 1..{CHILD_CAP} 行且名字互异：{names}")
    return "".join(row(p) + "\n" for p in pairs)


class Usage(ValueError):
    pass


if __name__ == "__main__":
    try:
        args = sys.argv[1:]
        if len(args) >= 2 and args[0] == "--check":
            want = generate(args[2:])
            got = Path(args[1]).read_text(encoding="utf-8")
            if got != want:
                raise ValueError("清单与 ELF/映射再生成文本不符")
            print("x86-exec-manifest: ok")
        elif len(args) >= 2:
            Path(args[0]).write_text(generate(args[1:]), encoding="utf-8")
            print(f"x86-exec-manifest: {args[0]} {len(args) - 1} 行")
        else:
            raise Usage("用法：x86-exec-manifest.py OUT name=<elf>:<map> ... | --check MANIFEST name=<elf>:<map> ...")
    except Usage as exc:
        print(f"x86-exec-manifest: {exc}", file=sys.stderr)
        sys.exit(2)
    except (OSError, ValueError) as exc:
        print(f"x86-exec-manifest: FAIL: {exc}", file=sys.stderr)
        sys.exit(1)
