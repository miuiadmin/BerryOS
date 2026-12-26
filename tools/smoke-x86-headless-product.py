#!/usr/bin/env python3
"""smoke-x86-headless-product.py —— x86_64 server-headless 产品盘 OVMF 串口 bsh> boot-smoke。

证据腿定位（2026-12-26，方向 12.4）：`just image-product x86-headless` 产出的 GPT/FAT32 raw
产品盘（/EFI/BOOT/BOOTX64.EFI + /KERNEL.ELF + /ROOTFS.CPI，ROOTFS.CPI = .berryver + bin/bsh
+ 清单命令 bin/true|false|sysinfo|seq|wc|printenv）在 QEMU/OVMF（q35/TCG/256M，pflash 临时 VARS 副本，
raw snapshot，USB 盘，-vga none，串口 stdio）冷启动一次；旁挂 image-product 同批产出的 FAT16 数据盘
（LBA0..15 裸扇区前缀 + LBA16 FAT16 卷）并在退出后做主机文件字节回读：

  READY 对话 → `uname`（内建：`BerryOS x86_64 <semver>`，须与盘内 .berryver 同源）→
  `sysinfo`（清单命令，第二用户窗：os/machine/board/form 四行，身份编译期烘焙）→
  `true`/`false`（清单命令，`$?` 0/1）→ `seq 2 4`（首个带参命令：argv 经 berry-argv
  blob → 内核回放 → crt0，逐行 2..4）→ `seq 9 x`（usage，1）→ `run nosuch`（未知名
  拒绝，127）→ `type true`/`type seq`（`is /bin/<name>`：内核 PROCESS_LIST 单源解析清单
  程序）/`type nosuch`（not found）→ `tr<TAB>`/`sy<TAB>`（Tab 补全把清单程序补成
  `true `/`sysinfo ` 并执行）→ 两条随机挑战
  echo 回显 → `exit 7` → 新会话再出 `bsh> `（内核 bsh-session：exit 回到新 Shell，不杀
  控制台），外加 -d exec 执行轨迹钉板（复用 tools/smoke-bsh-input.py 的
  boot/require_halt/dialogue/body/check_path；三个命令窗按程序各自四桩归属、互不串窗）。

只证明「该盘在指定仿真拓扑冷启动到串口 Shell、身份与盘一致、可交互、可执行清单命令并拒绝未知名」；
不改板表 support_level，不证明 Core 完整、文件系统意义上的通用装载器、持久化、网络、A/B、
VMware/VirtualBox 前台或实机。

用法：
  python3 tools/smoke-x86-headless-product.py OVMF_CODE OVMF_VARS IMG MANIFEST PLAN OUT_DIR \\
      BSH_ELF KERNEL_ELF EFI BSH_MAP TRUE_MAP FALSE_MAP SYSINFO_MAP SEQ_MAP WC_MAP PRINTENV_MAP \\
      [--data-disk DATA_IMG]  # OUT_DIR 须为新目录；发行束显式给出原盘，只挂其可写副本
  python3 tools/smoke-x86-headless-product.py --verify OUT_DIR COMMIT [--image IMG]
      离线复核回执（给出 --image 时另核盘 sha 与盘内 ROOTFS.CPI 子 ELF 摘要）
退出：0 过；1 盘不符/启动失败/回执不符；2 用法错。
"""
from __future__ import annotations

import datetime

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
import mkfat  # noqa: E402

SCHEMA = "berry.x86-headless-product.v16"
LOG, RECORD = "console.log", "receipt.json"
TOPOLOGY = ("qemu-system-x86_64 q35 tcg 256M pflash(OVMF code+vars copy) usb-storage "
            "snapshot=on virtio-blk-pci(data, writable, modern-only) -vga none -serial stdio "
            "-nic none -no-reboot -d exec")
NOT_PROVEN = ("core_complete", "general_elf_loader", "persistence", "network", "vmware_window",
              "virtualbox_window", "real_hardware", "ab_slots", "release_edition")
CHILDREN = ("true", "false", "sysinfo", "seq", "wc", "printenv")
CHILD_SYMBOLS = ("_start", "__berry_x86_channel_recv", "__berry_x86_channel_send",
                 "__berry_x86_process_exit")
# 对话顺序即窗序（清单序另为 true/false/sysinfo/seq，与运行序不同——证明窗按
# 清单下标而非运行先后归属）；seq 跑两次：带参 2 4 → 逐行 2..4，坏参 → usage/1。
# 末段经 Tab 补全启动：tr<TAB> → `true `、sy<TAB> → `sysinfo `（清单程序进补全候选）。
# 末六窗是三条管道（内核 bsh-pipe：先 A 捕获、再 B 喂入）：每条两个捕获窗，顺序执行。
# 末两窗是 RAM 文件的两次 `seq` 写入（`>` 与 `>>` 各跑一次命令）。
# 末四窗：环境消息三条（printenv ×2 捕获窗 + 管道 printenv|wc 两窗）。
# 末五窗：环境消息三条（printenv ×2 捕获窗 + 管道 printenv|wc 两窗）+ RAM 目录块的 seq 写入一窗。
RUN_ORDER = ("sysinfo", "true", "false", "seq", "seq", "true", "sysinfo", "seq", "wc", "sysinfo", "wc", "seq", "wc",
             "seq", "seq", "seq", "wc", "seq", "wc", "printenv", "printenv", "printenv", "wc", "seq")
TAB_TRUE = b"true \n"        # 编辑器对 tr<TAB> 的回显：补全后的整行
TAB_SYSINFO = b"sysinfo \n"  # 同上，sy<TAB>
# x86 客机时钟（内核 bsh-clock：PIT 100Hz，MONOTONIC = ticks × 10ms）：uptime 的秒数
# 与 sleep 1 的墙钟时间在真实启动时捕获进回执，离线复核断言 n2 ≥ n1 + 1、墙钟 ≥ 0.9s。
UPTIME_RE = rb"(up [0-9]+s)\n"
# date（内核 CLOCK_DATE：CMOS RTC 的 UTC 民用时）：ISO 形、epoch 秒与 GNU 缺省形各采一次，
# 事后与宿主 UTC 窗口对拍（QEMU RTC = 宿主 UTC）。
DATE_ISO_RE = rb"([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z)\n"
DATE_EPOCH_RE = rb"([0-9]{9,11})\n"
DATE_GNU_RE = rb"([A-Z][a-z]{2} [A-Z][a-z]{2} +[0-9]{1,2} [0-9]{2}:[0-9]{2}:[0-9]{2} UTC [0-9]{4})\n"
# 归档只读视图（内核 bsh-archive：ARCHIVE_LIST/ARCHIVE_READ）：ls 的列示逐字节钉；cat 的
# 两份文本（.berryver 戳、etc/x86-exec.manifest）在真实启动时捕获进回执，离线复核形状与
# 身份（semver 同源、清单程序序 = true/false/sysinfo/seq）。
BERRYVER_RE = rb"((?:[0-9a-f]{7,40}(?:-dirty)?|nogit)\|level [0-9]+\|v[0-9A-Za-z.+-]+)"
# 长路径名经 Tab 补全键入：回显是补全后的整行。命令行帽 = 内核串口软环 256B
# 下的宿主一次性写入（LINE_CAP 字节；16550 硬 FIFO 16B 的旧帽已由 bsh_rx_irq 排空解除）。
MANIFEST_RE = rb"cat etc/x86-exec\.manifest\n((?:(?:true|false|sysinfo|seq|wc|printenv) [0-9]+ (?:[0-9a-f]+ ){3}[0-9a-f]+\n){6})"
CAT_NOT_FOUND = b"bsh: cat: nosuch: not found\n"
LS_NOT_FOUND = b"bsh: ls: nosuch: not found\n"
# 数据盘（内核 bsh-blk：virtio-blk 1.0 modern 单扇区 BLK_INFO/BLK_RW）：第二张可写盘
# 保留 LBA 0..15 的 #380 裸扇区前缀，FAT16 卷从 LBA 16 开始；mkfat 还在
# 根目录种 HOSTPAT.TXT。原始 blkrd/blkwr 对话保持，追加 fatls/fatread/fatwrite
# 与宿主 FAT16 文件读回证据。
DATA_SECTORS, DATA_WRITE_LBA = mkfat.DATA_DISK_SECTORS, 7
DATA_PATTERN, DATA_TEXT = mkfat.DATA_HOST_PATTERN, b"BERRYBLK1"
FAT_VOLUME_LBA = mkfat.DATA_DISK_HIDDEN
FAT_SEED_NAME, FAT_SEED_TEXT = "HOSTPAT.TXT", mkfat.DATA_HOST_PATTERN
FAT_WRITE_NAME, FAT_WRITE_TEXT = "GUEST.TXT", b"BERRYFAT16"
USAGE_BLK = b"usage: blkinfo | blkrd <lba> | blkwr <lba> <text>\n"
USAGE_FAT = b"usage: fatls | fatread <8.3> | fatwrite <8.3> <text>\n"
# RAM 目录档：未知目录 → not found（目录存在 = RAM 目录条目或归档条目前缀）。
CD_TMP_NOT_FOUND = b"bsh: cd: /tmp: not found\n"
# RAM 文件（内核 bsh-ramfs：RAMFS_WRITE/READ/LIST/REMOVE，扁平、关机即失、不遮蔽归档）。
RAM_APPEND = b"".join(f"{i}\n".encode() for i in (1, 2, 3, *range(1, 10)))
NOT_FOUND = b"bsh: run: nosuch: not found\n"
SEQ_USAGE = b"seq: usage: seq [FIRST] LAST\n"
SESSION_TAIL = (b"X86 bsh output EOF\nX86 bsh CRT argv + TLS ok, user mappings revoked\n"
                b"X86 bsh exit=7\nX86 bsh session closed\nX86 bsh pages ready\n")
PROMPT = b"bsh> "
CHALLENGES = 2
LINE_CAP = 120
# 子进程 environ 的常设集 = 启动档两条 export（products/x86-headless/profile.bsh）。
ENV_BARE = b"SHELL=/bin/bsh\nFORM=server-headless\n"
# 启动档（归档条目 etc/motd + etc/profile.bsh）：横幅在首个提示符前，启动档恰执行一次
# （export 的变量在会话里可见）。
MOTD = (b"BerryOS core-x86_64 \xe2\x80\x94 pure Shell (bsh)\n"
        b"manifest commands: true false sysinfo seq wc \xc2\xb7 pipes \xc2\xb7 RAM files (reboot-volatile)\n")


class Usage(ValueError):
    """用法错（退出 2，区别于证据不符的 1）。"""


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def identity_of(semver: str, board: str, form: str) -> dict:
    return {"semver": semver, "machine": "x86_64", "board": board, "form": form}


def identity_lines(identity: dict) -> list[bytes]:
    """sysinfo 的四行（os/machine/board/form；标签补空格至 8 列，同 src/bin/sysinfo.rs）。"""
    pad = lambda label: label.encode() + b" " * (8 - len(label))
    return [pad("os") + b"BerryOS " + identity["semver"].encode(), pad("machine") + b"x86_64",
            pad("board") + identity["board"].encode(), pad("form") + identity["form"].encode()]


def sysinfo_body(identity: dict) -> bytes:
    return b"".join(line + b"\n" for line in identity_lines(identity))


def uname_line(identity: dict) -> bytes:
    return f"BerryOS {identity['machine']} {identity['semver']}\n".encode()


def base_dialogue(B) -> bytes:
    """Boot text + startup banner + first prompt (the product layer on top of the
    shared bsh-input base dialogue)."""
    base = B["dialogue"]([])
    return base[:base.index(PROMPT)] + MOTD + base[base.index(PROMPT):]


def expected_dialogue(B, tokens, identity, clocks, archive):
    """READY → uname/$? → sysinfo/$? → true/$? → false/$? → run nosuch/$? → echo×N → exit 7
    → 新会话提示符（纯函数，--verify 共用）。"""
    out = base_dialogue(B)
    out += b"uname\n" + uname_line(identity) + PROMPT
    out += b"echo $?\n0\n" + PROMPT
    out += b"sysinfo\n" + sysinfo_body(identity) + PROMPT
    out += b"echo $?\n0\n" + PROMPT
    out += b"true\n" + PROMPT
    out += b"echo $?\n0\n" + PROMPT
    out += b"false\n" + PROMPT
    out += b"echo $?\n1\n" + PROMPT
    # argv 通过：seq 2 4 逐行 2..4（参数经 berry-argv blob → 内核回放 → crt0）。
    out += b"seq 2 4\n2\n3\n4\n" + PROMPT
    out += b"echo $?\n0\n" + PROMPT
    out += b"seq 9 x\n" + SEQ_USAGE + PROMPT
    out += b"echo $?\n1\n" + PROMPT
    out += b"run nosuch\n" + NOT_FOUND + PROMPT
    out += b"echo $?\n127\n" + PROMPT
    # 程序发现：type 经内核 PROCESS_LIST 单源解析清单程序（与 rootfs 档同文案）。
    out += b"type true\ntrue is /bin/true\n" + PROMPT
    out += b"type seq\nseq is /bin/seq\n" + PROMPT
    out += b"type nosuch\nnosuch not found\n" + PROMPT
    out += TAB_TRUE + PROMPT
    out += TAB_SYSINFO + sysinfo_body(identity) + PROMPT
    out += uptime_lines(clocks)
    out += date_lines(clocks)
    out += archive_lines(archive)
    for token in tokens:
        value = token.encode("ascii")
        out += b"echo " + value + b"\n" + value + b"\n" + PROMPT
    return out + b"exit 7\n" + SESSION_TAIL + MOTD + PROMPT


def hexdump_c(data: bytes) -> bytes:
    """bsh `blkrd` 的 hexdump -C 形：每行 16 字节，偏移 8 位十六进制，两空格接 ASCII 栏。"""
    out = b""
    for off in range(0, len(data), 16):
        row = data[off:off + 16]
        text = "".join(chr(b) if 0x20 <= b < 0x7f else "." for b in row).encode("ascii")
        out += f"{off:08x}  ".encode() + b" ".join(f"{b:02x}".encode() for b in row) + b"  |" + text + b"|\n"
    return out


def data_image_seed() -> bytes:
    """Deterministic mkfat FAT16 image used by image-product and smoke."""
    return bytes(mkfat.build_data_disk()[0])


def data_image_final() -> bytes:
    """The host disk after raw BLK write plus one FAT16 file write."""
    image = bytearray(data_image_seed())
    raw = DATA_WRITE_LBA * 512
    image[raw:raw + 512] = bytes(512)
    image[raw:raw + len(DATA_TEXT)] = DATA_TEXT
    # FAT16 geometry is shared with mkfat.build_data_disk: volume @16, FAT x2
    # @1/17, root @33, data @34, SPC=4.  GUEST.TXT takes cluster 3.
    volume = FAT_VOLUME_LBA * 512
    for fat_lba in (1, 17):
        off = volume + fat_lba * 512 + 3 * 2
        image[off:off + 2] = (0xFFFF).to_bytes(2, "little")
    root_entry = mkfat.dir_entry(b"GUEST   TXT", 0x20, 3, len(FAT_WRITE_TEXT))
    root = volume + 33 * 512 + 2 * 32
    image[root:root + 32] = root_entry
    payload = volume + (34 + (3 - 2) * 4) * 512
    image[payload:payload + 2048] = bytes(2048)
    image[payload:payload + len(FAT_WRITE_TEXT)] = FAT_WRITE_TEXT
    return bytes(image)


def disk_lines() -> bytes:
    """Raw-sector legs followed by deterministic FAT16 file legs."""
    dump = lambda blob: hexdump_c((blob + bytes(512))[:32])
    return (b"blkinfo\n" + f"vda: {DATA_SECTORS} sectors x 512 B\n".encode() + PROMPT
            + b"blkrd 0\n" + dump(DATA_PATTERN) + PROMPT
            + b"blkwr 7 " + DATA_TEXT + b"\n" + PROMPT
            + b"blkrd 7\n" + dump(DATA_TEXT) + PROMPT
            + f"blkrd {DATA_SECTORS}\n".encode() + f"bsh: blkrd: {DATA_SECTORS}: out of range\n".encode() + PROMPT
            + f"blkwr {DATA_SECTORS} x\n".encode() + f"bsh: blkwr: {DATA_SECTORS}: out of range\n".encode() + PROMPT
            + b"blkwr 5 a b\n" + USAGE_BLK + PROMPT
            + b"blkinfo x\n" + USAGE_BLK + PROMPT
            + b"fatls\nHOSTPAT.TXT\n" + PROMPT
            + b"fatread HOSTPAT.TXT\n" + FAT_SEED_TEXT + PROMPT
            + b"fatwrite GUEST.TXT BERRYFAT16\n" + PROMPT
            + b"fatread GUEST.TXT\n" + FAT_WRITE_TEXT + PROMPT)


def archive_lines(archive) -> bytes:
    """ls / · ls bin · cat .berryver（无尾 LF）· cat etc/x86-exec.manifest · cat nosuch ·
    $?=1 · pwd → / · cd / · cd /tmp 拒 · ls nosuch。"""
    return (b"ls /\n.berryver\nbin\netc\n" + PROMPT
            + b"ls bin\nbsh\nfalse\nprintenv\nseq\nsysinfo\ntrue\nwc\n" + PROMPT
            + b"cat .berryver\n" + archive["berryver"].encode("ascii") + PROMPT
            + b"cat etc/x86-exec.manifest\n" + archive["manifest"].encode("ascii") + PROMPT
            + b"cat nosuch\n" + CAT_NOT_FOUND + PROMPT
            + b"echo $?\n1\n" + PROMPT
            + b"pwd\n/\n" + PROMPT
            + b"cd /\n" + PROMPT
            + b"cd /tmp\n" + CD_TMP_NOT_FOUND + PROMPT
            + b"ls nosuch\n" + LS_NOT_FOUND + PROMPT
            # 管道：末段输出由内核捕获后作为管道数据回给 shell 打印（A 段输出不出 UART）。
            + b"seq 2 4 | wc -l\n3\n" + PROMPT + b"sysinfo | wc -l\n4\n" + PROMPT
            + b"seq 9 | wc -l\n9\n" + PROMPT
            # RAM 文件（内核 bsh-ramfs）：> / >> / cat / ls 合并 / rm / mkdir 拒。
            + b"seq 1 3 > /n\n" + PROMPT
            + b"cat /n\n1\n2\n3\n" + PROMPT
            + b"seq 9 >> /n\n" + PROMPT
            + b"cat /n\n" + RAM_APPEND + PROMPT
            + b"ls /\n.berryver\nbin\netc\nn\n" + PROMPT
            + b"rm /n\n" + PROMPT
            + b"cat /n\nbsh: cat: /n: not found\n" + PROMPT
            # 启动档：export 的变量进入会话；etc/ 列出三件。
            + b"echo $SHELL\n/bin/bsh\n" + PROMPT
            + b"echo $FORM\nserver-headless\n" + PROMPT
            + b"ls etc\nmotd\nprofile.bsh\nx86-exec.manifest\n" + PROMPT
            # 会话内自造脚本：>16 字符的行一次写入（串口软环），echo 编排 > /s，source /s 同进程执行。
            + b"echo 'seq 2 4 | wc -l' > /s\n" + PROMPT
            + b"source /s\n3\n" + PROMPT
            + b"echo 'echo E2E-OK' >> /s\n" + PROMPT
            + b"source /s\n3\nE2E-OK\n" + PROMPT
            # 环境消息（processargs v1.1 消息二）：子进程 environ = 启动档导出 + 临时导出，管道每段各预灌。
            + b"printenv\n" + ENV_BARE + PROMPT
            + b"FOO=bar printenv\n" + ENV_BARE + b"FOO=bar\n" + PROMPT
            + b"printenv | wc -l\n2\n" + PROMPT
            # RAM 目录（内核尾斜杠条目）：mkdir / 空目录 / 子路径写入 / cd·pwd·相对路径 / 非空拒删 / 空目录可删 /
            # 遮蔽归档名拒 / 父目录缺席拒。
            + b"mkdir /d\n" + PROMPT
            + b"ls /d\n" + PROMPT
            + b"seq 1 2 > /d/f\n" + PROMPT
            + b"ls /d\nf\n" + PROMPT
            + b"cd /d\n" + PROMPT
            + b"pwd\n/d\n" + PROMPT
            + b"ls\nf\n" + PROMPT
            + b"cat f\n1\n2\n" + PROMPT
            + b"echo hi > g\n" + PROMPT
            + b"ls\nf\ng\n" + PROMPT
            + b"cd /\n" + PROMPT
            + b"rm /d\nbsh: rm: /d: directory not empty\n" + PROMPT
            + b"rm /d/g\n" + PROMPT
            + b"rm /d/f\n" + PROMPT
            + b"rm /d\n" + PROMPT
            + b"ls /\n.berryver\nbin\netc\ns\n" + PROMPT  # /s = the sourced script from above
            + b"mkdir bin\nbsh: mkdir: bin: read-only archive\n" + PROMPT
            + b"mkdir /a/b\nbsh: mkdir: /a/b: not found\n" + PROMPT
            # 数据盘（内核 bsh-blk：virtio-blk 单扇区读写）。
            + disk_lines())


def check_archive(archive, identity) -> None:
    if not isinstance(archive, dict) or set(archive) != {"berryver", "manifest"}:
        raise ValueError("bad archive record")
    stamp, manifest = archive["berryver"], archive["manifest"]
    if (not isinstance(stamp, str) or not re.fullmatch(r"[0-9a-f]{7,40}(?:-dirty)?\|level [0-9]+\|v[0-9A-Za-z.+-]+", stamp)
            or not stamp.endswith("|v" + identity["semver"])):
        raise ValueError(".berryver stamp drift")
    rows = manifest.splitlines() if isinstance(manifest, str) else []
    if len(rows) != len(CHILDREN) or any(
            not re.fullmatch(r"[a-z]+ [0-9]+ ([0-9a-f]+ ){3}[0-9a-f]+", r) for r in rows):
        raise ValueError("x86-exec.manifest shape drift")
    if [r.split(" ")[0] for r in rows] != list(CHILDREN):
        raise ValueError("x86-exec.manifest order drift")


def date_lines(clocks) -> bytes:
    """date -I · date +%s · date（时间值经正则捕获回填；宿主窗口对拍见 check_clocks）。"""
    return (b"date -I\n" + clocks["date_iso"].encode("ascii") + b"\n" + PROMPT
            + b"date +%s\n" + clocks["date_epoch"].encode("ascii") + b"\n" + PROMPT
            + b"date\n" + clocks["date_gnu"].encode("ascii") + b"\n" + PROMPT)


def uptime_lines(clocks) -> bytes:
    """`uptime` → `up Ns`；`sleep 1`；`uptime` → `up Ms`（M ≥ N + 1），逐字节回放。"""
    first, second = clocks["uptime"]
    return (b"uptime\n" + first.encode("ascii") + b"\n" + PROMPT + b"sleep 1\n" + PROMPT
            + b"uptime\n" + second.encode("ascii") + b"\n" + PROMPT)


def check_clocks(clocks) -> None:
    if not isinstance(clocks, dict) or set(clocks) != {"uptime", "sleep_wall_s", "date_iso", "date_epoch",
                                                     "date_gnu", "host_utc_window"}:
        raise ValueError("bad clock record")
    # The guest's RTC is the host's UTC clock: every reading must fall inside the
    # host window observed around the session (±5 s of scheduling slack).
    iso = datetime.datetime.strptime(clocks["date_iso"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc)
    epoch = int(clocks["date_epoch"])
    before, after = clocks["host_utc_window"]
    if not (before - 5 <= iso.timestamp() <= after + 5 and before - 5 <= epoch <= after + 5):
        raise ValueError(f"guest date {clocks['date_iso']}/{epoch} outside host window {before:.0f}..{after:.0f}")
    if abs(epoch - iso.timestamp()) > 90:
        raise ValueError("date -I and date +%s disagree")
    gnu = datetime.datetime.strptime(clocks["date_gnu"], "%a %b %d %H:%M:%S UTC %Y").replace(tzinfo=datetime.timezone.utc)
    # The weekday is literal text in the GNU form (strptime would recompute it):
    # it must agree with the civil date of the ISO reading.
    if abs(gnu.timestamp() - iso.timestamp()) > 90 or clocks["date_gnu"][:3] != iso.strftime("%a"):
        raise ValueError("GNU date disagrees with the ISO date or the weekday")
    first, second = clocks["uptime"]
    if (not isinstance(first, str) or not isinstance(second, str)
            or not re.fullmatch(r"up [0-9]+s", first) or not re.fullmatch(r"up [0-9]+s", second)
            or int(first[3:-1]) > 10_000 or int(second[3:-1]) < int(first[3:-1]) + 1):
        raise ValueError("uptime not monotonic across sleep 1")
    wall = clocks["sleep_wall_s"]
    if not isinstance(wall, (int, float)) or not 0.9 <= wall <= 60:
        raise ValueError("sleep 1 wall time out of range")


def interact_exec_session(B, vm, out, qmp, identity):
    """逐条发送：完整期望回显（含上一条结果）出现且客机已在内核等待（QMP 观察 HLT）
    后才发下一行；随机挑战只在到达该步时生成；终态 0.25s 内无新输出。"""
    deadline = time.monotonic() + 150
    started_wall = time.time()
    data, expected, tokens = b"", base_dialogue(B), []
    clocks = {"uptime": [], "sleep_wall_s": None}
    captures: dict = {}
    pattern, sent_at = None, None
    # (command, exact reply | None, regex | None)：正则步的回复在到达时匹配并钉进期望。
    plan = [(b"uname", b"uname\n" + uname_line(identity) + PROMPT, None),
            (b"echo $?", b"echo $?\n0\n" + PROMPT, None),
            (b"sysinfo", b"sysinfo\n" + sysinfo_body(identity) + PROMPT, None),
            (b"echo $?", b"echo $?\n0\n" + PROMPT, None),
            (b"true", b"true\n" + PROMPT, None),
            (b"echo $?", b"echo $?\n0\n" + PROMPT, None),
            (b"false", b"false\n" + PROMPT, None),
            (b"echo $?", b"echo $?\n1\n" + PROMPT, None),
            (b"seq 2 4", b"seq 2 4\n2\n3\n4\n" + PROMPT, None),
            (b"echo $?", b"echo $?\n0\n" + PROMPT, None),
            (b"seq 9 x", b"seq 9 x\n" + SEQ_USAGE + PROMPT, None),
            (b"echo $?", b"echo $?\n1\n" + PROMPT, None),
            (b"run nosuch", b"run nosuch\n" + NOT_FOUND + PROMPT, None),
            (b"echo $?", b"echo $?\n127\n" + PROMPT, None),
            (b"type true", b"type true\ntrue is /bin/true\n" + PROMPT, None),
            (b"type seq", b"type seq\nseq is /bin/seq\n" + PROMPT, None),
            (b"type nosuch", b"type nosuch\nnosuch not found\n" + PROMPT, None),
            (b"tr\t", TAB_TRUE + PROMPT, None),
            (b"sy\t", TAB_SYSINFO + sysinfo_body(identity) + PROMPT, None),
            (b"uptime", None, (UPTIME_RE, "uptime1")),
            (b"sleep 1", b"sleep 1\n" + PROMPT, None),
            (b"uptime", None, (UPTIME_RE, "uptime2")),
            (b"date -I", None, (DATE_ISO_RE, "date_iso")),
            (b"date +%s", None, (DATE_EPOCH_RE, "date_epoch")),
            (b"date", None, (DATE_GNU_RE, "date_gnu")),
            (b"ls /", b"ls /\n.berryver\nbin\netc\n" + PROMPT, None),
            (b"ls bin", b"ls bin\nbsh\nfalse\nprintenv\nseq\nsysinfo\ntrue\nwc\n" + PROMPT, None),
            (b"cat .berryver", None, (BERRYVER_RE, "berryver")),
            (b"cat etc/x\t", None, (MANIFEST_RE, "manifest")),
            (b"cat nosuch", b"cat nosuch\n" + CAT_NOT_FOUND + PROMPT, None),
            (b"echo $?", b"echo $?\n1\n" + PROMPT, None),
            (b"pwd", b"pwd\n/\n" + PROMPT, None),
            (b"cd /", b"cd /\n" + PROMPT, None),
            (b"cd /tmp", b"cd /tmp\n" + CD_TMP_NOT_FOUND + PROMPT, None),
            (b"ls nosuch", b"ls nosuch\n" + LS_NOT_FOUND + PROMPT, None),
            (b"seq 2 4 | wc -l", b"seq 2 4 | wc -l\n3\n" + PROMPT, None),
            (b"sysinfo | wc -l", b"sysinfo | wc -l\n4\n" + PROMPT, None),
            (b"seq 9 | wc -l", b"seq 9 | wc -l\n9\n" + PROMPT, None),
            (b"seq 1 3 > /n", b"seq 1 3 > /n\n" + PROMPT, None),
            (b"cat /n", b"cat /n\n1\n2\n3\n" + PROMPT, None),
            (b"seq 9 >> /n", b"seq 9 >> /n\n" + PROMPT, None),
            (b"cat /n", b"cat /n\n" + RAM_APPEND + PROMPT, None),
            (b"ls /", b"ls /\n.berryver\nbin\netc\nn\n" + PROMPT, None),
            (b"rm /n", b"rm /n\n" + PROMPT, None),
            (b"cat /n", b"cat /n\nbsh: cat: /n: not found\n" + PROMPT, None),
            (b"echo $SHELL", b"echo $SHELL\n/bin/bsh\n" + PROMPT, None),
            (b"echo $FORM", b"echo $FORM\nserver-headless\n" + PROMPT, None),
            (b"ls etc", b"ls etc\nmotd\nprofile.bsh\nx86-exec.manifest\n" + PROMPT, None),
            (b"echo 'seq 2 4 | wc -l' > /s", b"echo 'seq 2 4 | wc -l' > /s\n" + PROMPT, None),
            (b"source /s", b"source /s\n3\n" + PROMPT, None),
            (b"echo 'echo E2E-OK' >> /s", b"echo 'echo E2E-OK' >> /s\n" + PROMPT, None),
            (b"source /s", b"source /s\n3\nE2E-OK\n" + PROMPT, None),
            (b"printenv", b"printenv\n" + ENV_BARE + PROMPT, None),
            (b"FOO=bar printenv", b"FOO=bar printenv\n" + ENV_BARE + b"FOO=bar\n" + PROMPT, None),
            (b"printenv | wc -l", b"printenv | wc -l\n2\n" + PROMPT, None),
            (b"mkdir /d", b"mkdir /d\n" + PROMPT, None),
            (b"ls /d", b"ls /d\n" + PROMPT, None),
            (b"seq 1 2 > /d/f", b"seq 1 2 > /d/f\n" + PROMPT, None),
            (b"ls /d", b"ls /d\nf\n" + PROMPT, None),
            (b"cd /d", b"cd /d\n" + PROMPT, None),
            (b"pwd", b"pwd\n/d\n" + PROMPT, None),
            (b"ls", b"ls\nf\n" + PROMPT, None),
            (b"cat f", b"cat f\n1\n2\n" + PROMPT, None),
            (b"echo hi > g", b"echo hi > g\n" + PROMPT, None),
            (b"ls", b"ls\nf\ng\n" + PROMPT, None),
            (b"cd /", b"cd /\n" + PROMPT, None),
            (b"rm /d", b"rm /d\nbsh: rm: /d: directory not empty\n" + PROMPT, None),
            (b"rm /d/g", b"rm /d/g\n" + PROMPT, None),
            (b"rm /d/f", b"rm /d/f\n" + PROMPT, None),
            (b"rm /d", b"rm /d\n" + PROMPT, None),
            (b"ls /", b"ls /\n.berryver\nbin\netc\ns\n" + PROMPT, None),
            (b"mkdir bin", b"mkdir bin\nbsh: mkdir: bin: read-only archive\n" + PROMPT, None),
            (b"mkdir /a/b", b"mkdir /a/b\nbsh: mkdir: /a/b: not found\n" + PROMPT, None),
            (b"blkinfo", f"blkinfo\nvda: {DATA_SECTORS} sectors x 512 B\n".encode() + PROMPT, None),
            (b"blkrd 0", b"blkrd 0\n" + hexdump_c((DATA_PATTERN + bytes(512))[:32]) + PROMPT, None),
            (b"blkwr 7 " + DATA_TEXT, b"blkwr 7 " + DATA_TEXT + b"\n" + PROMPT, None),
            (b"blkrd 7", b"blkrd 7\n" + hexdump_c((DATA_TEXT + bytes(512))[:32]) + PROMPT, None),
            (f"blkrd {DATA_SECTORS}".encode(), f"blkrd {DATA_SECTORS}\nbsh: blkrd: {DATA_SECTORS}: out of range\n".encode() + PROMPT, None),
            (f"blkwr {DATA_SECTORS} x".encode(), f"blkwr {DATA_SECTORS} x\nbsh: blkwr: {DATA_SECTORS}: out of range\n".encode() + PROMPT, None),
            (b"blkwr 5 a b", b"blkwr 5 a b\n" + USAGE_BLK + PROMPT, None),
            (b"blkinfo x", b"blkinfo x\n" + USAGE_BLK + PROMPT, None),
            # FAT16 file legs over the same single-sector BLK_RW (user-side driver).
            (b"fatls", b"fatls\nHOSTPAT.TXT\n" + PROMPT, None),
            (b"fatread HOSTPAT.TXT", b"fatread HOSTPAT.TXT\n" + FAT_SEED_TEXT + PROMPT, None),
            (b"fatwrite GUEST.TXT BERRYFAT16", b"fatwrite GUEST.TXT BERRYFAT16\n" + PROMPT, None),
            (b"fatread GUEST.TXT", b"fatread GUEST.TXT\n" + FAT_WRITE_TEXT + PROMPT, None)]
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
        # 正则步期间 seen 可领先于 expected（回复尚待匹配）；其余时刻 must be a prefix.
        norm = seen.removesuffix(b"\r")
        ahead = pattern is not None and norm.startswith(expected)
        if not ahead and not expected.startswith(norm):
            at = next((i for i, (a, b) in enumerate(zip(norm, expected)) if a != b), min(len(norm), len(expected)))
            raise RuntimeError(f"unexpected COM1 output at {at}: seen={norm[max(0, at - 30):at + 40]!r} "
                               f"want={expected[max(0, at - 30):at + 40]!r}")
        if pattern is not None:
            # 正则步：回显后的回复以提示符收尾才匹配；匹配即钉为逐字节期望。
            if not seen.endswith(PROMPT) or len(seen) <= len(expected):
                continue
            reply = seen[len(expected):-len(PROMPT)]
            found = re.fullmatch(pattern[0], reply)
            if not found:
                raise RuntimeError(f"captured reply drift: {reply!r}")
            captures[pattern[1]] = found.group(1).decode("ascii")
            expected, pattern = seen, None
        elif seen != expected:
            continue
        if expected.endswith(SESSION_TAIL + MOTD + PROMPT):
            if select.select([vm.stdout], [], [], 0.25)[0] or vm.poll() is not None:
                raise RuntimeError("unstable terminal receipt")
            clocks["uptime"] = [captures["uptime1"], captures["uptime2"]]
            clocks["date_iso"] = captures["date_iso"]
            clocks["date_epoch"] = captures["date_epoch"]
            clocks["date_gnu"] = captures["date_gnu"]
            clocks["host_utc_window"] = [started_wall, time.time()]
            archive = {"berryver": captures["berryver"], "manifest": captures["manifest"]}
            check_clocks(clocks)
            check_archive(archive, identity)
            return tokens, {"clock": clocks, "archive": archive}
        B["require_halt"](qmp)
        if sent_at is not None:
            clocks["sleep_wall_s"] = round(time.monotonic() - sent_at, 2)
            sent_at = None
        if plan:
            command, reply, pattern = plan.pop(0)
        elif len(tokens) < CHALLENGES:
            token = secrets.token_hex(4)
            if token in tokens:
                raise RuntimeError("duplicate challenge")
            tokens.append(token)
            value = token.encode("ascii")
            command, reply, pattern = b"echo " + value, b"echo " + value + b"\n" + value + b"\n" + PROMPT, None
        else:
            command, reply, pattern = b"exit 7", b"exit 7\n" + SESSION_TAIL + MOTD + PROMPT, None
        if len(command) >= LINE_CAP:
            raise RuntimeError("command exceeds the serial ring line cap")
        if pattern is None:
            expected += reply
        else:
            # Tab 补全步的回显是补全后的整行，由正则整体覆盖；其余正则步回显 = 键入。
            expected = seen if command.endswith(b"\t") else seen + command + b"\n"
        if command == b"sleep 1":
            sent_at = time.monotonic()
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
    """bsh 书挡 + 两枚 spawn 桩 + 每个命令各自的四桩（前缀 = 命令名），地址互异。"""
    symbols = load_symbols(bsh_map, B["SYMBOLS"])
    # The product shell spawns only through the capturing stub (its stdout
    # lands in the kernel buffer; the parent prints, pipes or redirects it).
    symbols["spawn_capture"] = load_symbols(
        bsh_map, ["__berry_x86_guest_spawn_capture"])["__berry_x86_guest_spawn_capture"]
    transfer = load_symbols(bsh_map, ["__berry_x86_capture_read", "__berry_x86_stdin_load",
                                      "__berry_x86_ramfs_list", "__berry_x86_ramfs_read",
                                      "__berry_x86_ramfs_write", "__berry_x86_ramfs_remove"])
    symbols["capture_read"] = transfer["__berry_x86_capture_read"]
    symbols["stdin_load"] = transfer["__berry_x86_stdin_load"]
    for key in ("ramfs_list", "ramfs_read", "ramfs_write", "ramfs_remove"):
        symbols[key] = transfer[f"__berry_x86_{key}"]
    for name in CHILDREN:
        symbols.update(load_symbols(child_maps[name], CHILD_SYMBOLS, f"{name}_"))
    if len(set(symbols.values())) != len(symbols):
        raise ValueError("aliased exec evidence")
    return symbols


def program_stubs(symbols, name):
    return {symbols[f"{name}_{n}"] for n in CHILD_SYMBOLS}


def check_exec_session_path(B, symbols, pcs):
    """执行轨迹：首会话 = 父书挡 + 启动档首行 + 76 条命令 + 3 条 source 内脚本行 + 25 个 spawn 窗（按运行序 sysinfo/true/false/
    seq/seq/true/sysinfo/seq/wc/sysinfo/wc/seq/wc/seq/seq 十五活窗 + 一拒绝窗）。产品 shell 只经
    捕获桩 spawn：每次 spawn 紧跟 line 或上一捕获窗（中间只允许 capture_read/stdin_load/
    ramfs_* 传输桩）；每活窗单一程序归属且本程序 `_start` 为首个子桩、四桩齐备、活窗后被
    capture_read 排空、拒绝窗零子桩且不排空、子桩不逸出；exit 后新会话进入 interactive
    并停在等待点。"""
    if not isinstance(pcs, list) or any(type(i) is not int for i in pcs):
        raise ValueError("invalid execution trace")
    entry, interactive, _, line, wait, leave = (symbols[k] for k in B["SYMBOLS"])
    spawns = {symbols["spawn_capture"]}
    transfer = {symbols["capture_read"], symbols["stdin_load"], symbols["ramfs_list"],
                symbols["ramfs_read"], symbols["ramfs_write"], symbols["ramfs_remove"]}
    every = set().union(*(program_stubs(symbols, n) for n in CHILDREN))
    first = pcs[:pcs.index(leave) + 1]
    parent = [pc for pc in first if pc not in spawns and pc not in every and pc != wait and pc not in transfer]
    if (first[:2] != [entry, interactive] or first[-2:] != [line, leave]
            or [pc for pc in parent if pc != line] != [entry, interactive, leave]
            or parent.count(line) != 92):  # +4: the FAT16 file commands after the 8 raw blk legs
        odd = [pc for pc in parent if pc != line]
        raise ValueError(f"parent bookends or command count drift: lines={parent.count(line)} odd={[hex(pc) for pc in odd[:12]]}")
    # The startup profile (etc/profile.bsh) runs through run_line once before
    # the first prompt: its first line is the only `line` pc without a keyboard wait.
    # A `line` pc is either typed (the previous landmark is wait), the startup
    # profile's first line (right after interactive) or a sourced script line
    # (the previous landmark is the `source` command line itself, with only
    # its own transfers/windows in between — the dialogue pins what ran).
    def typed_or_sourced(i: int) -> bool:
        j = i - 1
        while j >= 0 and first[j] not in (wait, line):
            j -= 1
        return j >= 0 and first[j] in (wait, line)
    lines_at = [i for i, pc in enumerate(first) if pc == line]
    if first[:3] != [entry, interactive, line] or not all(typed_or_sourced(i) for i in lines_at[1:]):
        raise ValueError("command without a keyboard wait")
    starts = [i for i, pc in enumerate(first) if pc in spawns]
    if len(starts) != len(RUN_ORDER) + 1:
        raise ValueError(f"spawn attempts {len(starts)} != {len(RUN_ORDER) + 1}")
    windows = []
    for n, begin in enumerate(starts):
        end = begin + 1
        while end < len(first) and first[end] not in spawns and first[end] not in (line, wait, leave) \
                and first[end] not in transfer:
            end += 1
        windows.append((begin, end))
    for n, begin in enumerate(starts):
        # Capturing spawn: skip the transfer stubs and the previous
        # window's child pcs; what remains is either the typed command line
        # (first pipe stage) or the previous window's own spawn (next stage).
        j = begin - 1
        while j >= 0 and (first[j] in transfer or first[j] in every):
            j -= 1
        # The command line may be typed or a sourced script line (both are
        # checked by typed_or_sourced above); the previous window's spawn is
        # the other legal predecessor (next pipe stage).
        if not ((j >= 0 and first[j] == line) or first[j] in spawns):
            raise ValueError("pipe stage outside a pipe command")
        if n and first[j] in spawns:
            stage_gap = first[windows[n - 1][1]:begin]
            if first[windows[n - 1][0]] != symbols["spawn_capture"] \
                    or not any(pc == symbols["capture_read"] for pc in stage_gap) \
                    or sum(pc == symbols["stdin_load"] for pc in stage_gap) != 1:
                raise ValueError("pipe stage without a drained predecessor")
    # Every live window is followed by capture_read before the next spawn or
    # command (the parent drains the output); a rejected spawn has no window
    # and no drain.
    for n, (b, e) in enumerate(windows):
        if any(pc in every for pc in first[b:e]):
            stop = starts[n + 1] if n + 1 < len(starts) else len(first)
            if not any(pc == symbols["capture_read"] for pc in first[e:stop]):
                raise ValueError("spawned program drained without capture_read")
    live, rejected = [], []
    for b, e in windows:
        window = first[b:e]
        owners = {name for name in CHILDREN if any(pc in program_stubs(symbols, name) for pc in window)}
        (live if owners else rejected).append((owners, window))
    if len(live) != len(RUN_ORDER) or len(rejected) != 1 or len(rejected[0][1]) != 1:
        raise ValueError(f"live windows {len(live)} / rejected {len(rejected)} drift")
    counts: list = []
    for (owners, window), name in zip(live, RUN_ORDER):
        stubs = program_stubs(symbols, name)
        if (owners != {name} or window[1] != symbols[f"{name}__start"]
                or any(pc not in spawns and pc not in stubs for pc in window)):
            raise ValueError(f"{name}: window ownership drift ({sorted(owners)})")
        seen = {n for n in CHILD_SYMBOLS if symbols[f"{name}_{n}"] in window}
        if set(CHILD_SYMBOLS) - seen:
            raise ValueError(f"{name}: stubs missing {sorted(set(CHILD_SYMBOLS) - seen)}")
        counts.append([name, len(window)])
    if any(pc in every for pc in rejected[0][1]):
        raise ValueError("child symbols in a rejected window")
    inside = [pc for w in (window for _, window in live) for pc in w]
    if any(pc in every and pc not in inside for pc in first):
        raise ValueError("child symbols outside their windows")
    rest = pcs[len(first):]
    allowed = set(symbols.values())
    if (not rest or rest[:2] != [entry, interactive] or rest[-1] != wait
            or any(pc not in allowed for pc in rest)):
        raise ValueError(f"new session did not reach its wait point: {len(rest)} pcs")
    return {"pcs": len(pcs), "run_line": parent.count(line), "spawn_windows": len(windows),
            "windows": counts, "new_session_pcs": len(rest)}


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


def archive_children(image: Path, maps: dict[str, Path] | None) -> tuple[dict, str]:
    """盘内 ROOTFS.CPI：条目闭集、.berryver semver、清单 ↔ 盘内字节 ↔（给映射时）lld 映射
    逐行对账、各件摘要（窗序 = 清单序 = 映射基址序；单源 = 盘本身）。"""
    archive = fat_files(image, ("/ROOTFS.CPI",))["/ROOTFS.CPI"]
    entries = {name.decode("ascii"): data for name, _, data in _cpio_entries_typed(archive)}
    want = {".berryver", "bin/bsh", *(f"bin/{n}" for n in CHILDREN), "etc/x86-exec.manifest",
            "etc/motd", "etc/profile.bsh"}
    if set(entries) != want:
        raise ValueError(f"ROOTFS.CPI 条目集 {sorted(entries)} ≠ {sorted(want)}")
    profile_lines = [line.strip() for line in entries["etc/profile.bsh"].splitlines() if line.strip()]
    if entries["etc/motd"] != MOTD or not profile_lines or any(
            line.startswith(b"exit") or line.startswith(b"#") is False and not line.startswith(b"export ")
            for line in profile_lines):
        raise ValueError("startup banner/profile drift")
    stamp = entries[".berryver"].decode("ascii").strip()
    parts = stamp.split("|")
    if len(parts) != 3 or not parts[2].startswith("v") or not parts[2][1:]:
        raise ValueError(f".berryver 形不符：{stamp!r}")
    rows = [line.split(" ") for line in entries["etc/x86-exec.manifest"].decode("ascii").splitlines()]
    if [r[0] for r in rows] != list(CHILDREN):
        raise ValueError(f"清单窗序 {[r[0] for r in rows]} ≠ {list(CHILDREN)}")
    for name, hexes in ((r[0], r[1:]) for r in rows):
        data = entries[f"bin/{name}"]
        if int(hexes[0]) != len(data):
            raise ValueError(f"清单行 {name} 长度 ≠ 盘内字节")
        if maps is not None:
            symbols = MANIFEST["symbol"]
            map_rows = maps[name].read_text(encoding="utf-8").splitlines()
            want_row = [str(len(data)), f"{symbols(map_rows, '_start'):x}",
                        *(f"{symbols(map_rows, n):x}" for n, _ in MANIFEST["STUBS"])]
            if hexes != want_row:
                raise ValueError(f"清单行 {name} 与盘内字节/映射不符：{hexes} ≠ {want_row}")
    digests = {"bsh": hashlib.sha256(entries["bin/bsh"]).hexdigest(),
               **{n: hashlib.sha256(entries[f"bin/{n}"]).hexdigest() for n in CHILDREN}}
    return digests, parts[2][1:]


def main(code: Path, variables: Path, image: Path, manifest: Path, plan: Path, out: Path,
         bsh: Path, kernel: Path, efi: Path, bsh_map: Path, *child_maps: Path,
         data_disk: Path | None = None):
    if len(child_maps) != len(CHILDREN) or out.exists() or out.is_symlink():
        raise ValueError(f"须给 {len(CHILDREN)} 份命令映射且 OUT_DIR 须为新目录")
    seed_path = data_disk or image.parents[2] / f"{image.parent.name}-data.img"
    if (seed_path.is_symlink() or not seed_path.is_file()
            or seed_path.stat().st_size != DATA_SECTORS * mkfat.SECTOR):
        raise ValueError(f"missing or invalid FAT16 data disk: {seed_path}")
    seed = seed_path.read_bytes()
    if seed != data_image_seed():
        raise ValueError(f"FAT16 geometry or seed mismatch: {seed_path}")
    doc = static_checks(image, manifest, plan)
    V = runpy.run_path(str(TOOLS / "verify-product-image.py"))
    ledger = V["parse_manifest"](manifest.read_text(encoding="utf-8"))
    for entry, path in ((V["X86_SOURCES"]["efi"], efi), (V["X86_SOURCES"]["kernel"], kernel)):
        if ledger.get(entry) != sha256_file(path):
            raise ValueError(f"{entry}: 账本 ≠ 源件 {path}")
    B = runpy.run_path(str(TOOLS / "smoke-bsh-input.py"))
    maps = dict(zip(CHILDREN, child_maps))
    symbols = merged_symbols(B, bsh_map, maps)
    children, semver = archive_children(image, maps)
    if children["bsh"] != sha256_file(bsh):
        raise ValueError("bin/bsh in ROOTFS.CPI ≠ bsh source ELF")
    identity = identity_of(semver, doc["product"]["board"], doc["product"]["form"])
    commit = subprocess.run(["git", "rev-parse", "HEAD"], check=True, capture_output=True,
                            text=True).stdout.strip()
    before = sha256_file(image)
    out.mkdir(parents=True)
    holder: list = []

    def drive(vm, out_, qmp, screen=None):
        tokens, captured = interact_exec_session(B, vm, out_, qmp, identity)
        holder.append(captured)
        return tokens

    with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
        data = Path(tmp) / "data.img"
        data.write_bytes(seed)
        tokens, pcs = B["boot"](Path(tmp), code, variables, image, out / LOG, symbols, False,
                                drive_guest=drive, data_disk=data,
                                validate=lambda sym, trace: check_exec_session_path(B, sym, trace))
        written = data.read_bytes()
    if sha256_file(image) != before or seed_path.read_bytes() != seed:
        raise ValueError("source disk changed")
    # Host-side proof of the guest's single-sector write: the whole data disk must
    # equal the seeded image with exactly the one text sector written by blkwr.
    if written != data_image_final():
        raise ValueError("data disk after session != seeded image with the blkwr sector")
    counts = check_exec_session_path(B, symbols, pcs)
    clocks, archive = holder[0]["clock"], holder[0]["archive"]
    if B["body"](B["read_record"](out / LOG)) != expected_dialogue(B, tokens, identity, clocks, archive):
        raise ValueError("clock/archive transcript drift")
    record = {
        "schema": SCHEMA, "commit": commit,
        "clock": clocks, "archive": archive,
        "product": doc["product"]["name"], "form": doc["product"]["form"], "arch": "x86_64",
        "board": doc["product"]["board"], "identity": identity,
        "image_size_mib": doc["storage"]["image_size_mib"],
        "image": before, "manifest": sha256_file(manifest),
        "efi": sha256_file(efi), "kernel": sha256_file(kernel), "bsh": children["bsh"],
        "children": {n: children[n] for n in CHILDREN},
        "ovmf_code": sha256_file(code), "ovmf_vars": sha256_file(variables),
        "topology": TOPOLOGY, "tokens": tokens, "executed": counts,
        "disk": {"sectors": DATA_SECTORS, "write_lba": DATA_WRITE_LBA, "text": DATA_TEXT.decode("ascii"),
                 "sha256_after": hashlib.sha256(written).hexdigest()},
        "fat": {"volume_lba": FAT_VOLUME_LBA, "seed_file": FAT_SEED_NAME,
                "seed_text": FAT_SEED_TEXT.decode("ascii"), "write_file": FAT_WRITE_NAME,
                "write_text": FAT_WRITE_TEXT.decode("ascii"),
                "sha256_after": hashlib.sha256(written).hexdigest()},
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
    identity = r.get("identity")
    if (r.get("schema") != SCHEMA or r.get("commit") != commit
            or r.get("evidence") != "boot-smoke" or r.get("formal_support_level") != "L1_ASSEMBLABLE"
            or r.get("arch") != "x86_64" or r.get("topology") != TOPOLOGY
            or r.get("not_proven") != list(NOT_PROVEN)
            or not isinstance(identity, dict) or set(identity) != {"semver", "machine", "board", "form"}
            or identity["machine"] != "x86_64" or identity["board"] != r.get("board")
            or not re.fullmatch(r"[0-9A-Za-z.+-]+", identity["semver"] or "")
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
    clocks, archive, disk = r.get("clock"), r.get("archive"), r.get("disk")
    check_clocks(clocks)
    check_archive(archive, identity)
    if (not isinstance(disk, dict) or set(disk) != {"sectors", "write_lba", "text", "sha256_after"}
            or disk["sectors"] != DATA_SECTORS or disk["write_lba"] != DATA_WRITE_LBA
            or disk["text"] != DATA_TEXT.decode("ascii")
            or disk["sha256_after"] != hashlib.sha256(data_image_final()).hexdigest()):
        raise ValueError("data disk receipt drift")
    fat = r.get("fat")
    if (not isinstance(fat, dict) or set(fat) != {"volume_lba", "seed_file", "seed_text", "write_file", "write_text", "sha256_after"}
            or fat["volume_lba"] != FAT_VOLUME_LBA or fat["seed_file"] != FAT_SEED_NAME
            or fat["seed_text"] != FAT_SEED_TEXT.decode("ascii") or fat["write_file"] != FAT_WRITE_NAME
            or fat["write_text"] != FAT_WRITE_TEXT.decode("ascii")
            or fat["sha256_after"] != hashlib.sha256(data_image_final()).hexdigest()):
        raise ValueError("FAT16 receipt drift")
    if B["body"](log) != expected_dialogue(B, tokens, identity, clocks, archive):
        raise ValueError("serial dialogue drift")
    if image is not None:
        if sha256_file(image) != r["image"]:
            raise ValueError("image digest drift")
        # Offline image binding: the archive's own bytes and stamp. Map-derived
        # addresses were checked during image-product; no build tree is needed.
        children, semver = archive_children(image, None)
        if children != {"bsh": r["bsh"], **r["children"]} or semver != identity["semver"]:
            raise ValueError("archive children or .berryver drift")
    return dict(schema=SCHEMA, commit=commit, image=r["image"][:12], tokens=tokens,
                identity=identity, clock=clocks, archive=archive, disk=disk, image_bound=image is not None)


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
        else:
            argv = sys.argv[1:]
            disk = None
            if argv[-2:-1] == ["--data-disk"]:
                disk, argv = Path(argv[-1]), argv[:-2]
            if len(argv) != 10 + len(CHILDREN):
                raise Usage("用法：smoke-x86-headless-product.py OVMF_CODE OVMF_VARS IMG MANIFEST PLAN OUT_DIR "
                            "BSH_ELF KERNEL_ELF EFI BSH_MAP TRUE_MAP FALSE_MAP SYSINFO_MAP SEQ_MAP "
                            "WC_MAP PRINTENV_MAP [--data-disk DATA_IMG]")
            result = main(*map(Path, argv), data_disk=disk)
    except Usage as exc:
        print(f"smoke-x86-headless-product: {exc}", file=sys.stderr)
        sys.exit(2)
    except (OSError, ValueError, RuntimeError, KeyError, LedgerError) as exc:
        print(f"smoke-x86-headless-product: FAIL: {exc}", file=sys.stderr)
        sys.exit(1)
    print(json.dumps(result, sort_keys=True))
