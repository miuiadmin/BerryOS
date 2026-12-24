#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""gate20-run —— 内核帧归还刀（4b3a6afc）「20 轮连点门」实跑 rig（自持版）。

出身与差异（对 `tools/frame-gate20.py`，兄弟在途件——只读使用、不改原件）
--------------------------------------------------------------------
兄弟脚本的轮语义/拓扑/QMP 点击/几何全部保留（gui8-smoke 同源镜像），但它的
水位仪依赖「MEMPROBE 常驻采样 app」——当前树与 rootfs.cpio（2026-11-23
01:17 重编版，10 app 无 MEMPROBE）都不存在该 app，`app MEMPROBE up` 自证
必然失败；其 LAYOUT.JSN 双格钉版里 MEMPROBE 格也是死占位。本版按任务口径
「bsh free 第 24 内建逐轮采水位」的精神换水位仪：

**gdbstub 只读采样**——QEMU `-gdb unix:` + 极小 RSP 客户端，读内核静态
`mm::FRAMES`（符号地址与 st_size 经 `nm -S` 从实跑内核 ELF 解析）内
FrameAllocator 的 buddy 计数器 `npages/reserved/allocated`，
free = total − reserved − allocated——与 bsh `free` 内建（0x84 op=1
memstat，`mm::memstat_frame_counts` 同源派生）同口径。GUI 形 bsh 结构性
park 于 fs_selftest（fs 让位 launcher，实测「bsh: fs selftest: rw64 not
found」后 park——兄弟手跑日志 401 行在案），到不了 prompt，故采样走 gdb
而非喂命令。`--calibrate` 模式在 CLI `-kernel` 形（bsh 可达）对拍两者：
同刻 bsh free 输出 vs gdbstub 读数，六拍全等才 CALIB-PASS；失配即
CALIB-FAIL，偏移搜索（discover_offsets）只报不回写。

采样器契约（2026-11-24 仪器审计后重写）
----------------------------------------
每拍一连接：connect → `m`（读内存）→ `c`（恢复运行）→ close，与 calibrate
的一次性探针同形。收包走持久缓冲解析（rsp_take）：异步停包
（`$T…/$S…/$W…/$X…/$O…`）丢弃后**保留其后的字节续解**。旧版持久连接上
每拍 100% 先超时 10 秒再重连（丢停包时把同批到达的 m 应答一并清空），
实际采样点落在 up 后约 13 秒而不是代码写的 3 秒。单次应答窗 GDB_TIMEOUT
（秒级）；超时只重连重试一次并打 WARN。**修后判据：真跑日志零条
`WARN: gdb` 行（超时重连 / `c` 应答缺席两类都算）；轮周期由约 21 秒回落
到约 11 秒。**

采样锚
------
每轮等到该轮新实例的串口行 `appdemo: first frame` 出现后，再固定沉淀
（--settle-seconds，默认 3 秒）才采样。表面 VMO 是 app 自建的，首帧之后
才确定已分配；旧锚「up 后固定延时」会采到「新实例表面尚未分配」的相位，
于是出现 +463 紧跟 −479 的采样相位对（曾被误读为旧表面令牌滞留）。

热身（2026-12-06 加）
--------------------
量基线之前先不计账地开一次、关一次应用。这件活里「第一次做才发生」的一次性
分配要落在基线之前：应用第一次被关掉时，启动器为收起动效抓它的最后一帧，
缩略图槽第一次提交（至少 1 MiB 加一张页表页——六十七级镜像上实测 257 页），
之后整靴在位。它不是逐轮的帧归还，不热身就落在第 2 轮的账上、终态对账里
永不归还，门以「未解释 -257」红。热身前后各量一拍水位，差值记进 result.json
（`warmup.d_alloc`）——正数就是这件活的一次性占用，读数时心里有数。
热身没走通（应用没起、或关不掉）即停门：带着一个没关掉的应用往下量，
下一轮首击等不到新实例的 it 行，红得更晚、更难读。

布局钉靶（兄弟脚本的另一坑）：裸 GUI 形官方桌面隐藏验收双 app（desktop.rs
TEST_IDS 过滤），点 (0,0) 打不到 APPDEMO。本版走 gui8 `--recycle-gate` 先例
的 LAYOUT.JSN 路线：数据盘写单格 `{"app":"APPDEMO","page":0,"row":0,"col":0}`
——无 GUI8.SMK 哨兵（零冒烟支路副作用），APPDEMO 钉死 cell(0,0)。

其余差异：
- 门靴默认 `noktest=1`（本门测回收帧面非 ktest；该内核 ktest 已由帧刀
  boot 32/32 三连绿覆盖；TCG + 宿主高载下少一分时序断言假红面）。
- 镜像一律自烤私有件 `out/berryos-gate20b.img`，manifest 走私有名
  `berryos-gate20b.manifest.txt`（mkimage `--manifest-name`），绝不写
  `out/manifest.txt`（它是 tools/image-fresh.sh 判 out/berryos.img 新鲜度的
  账本）。新鲜度只认 manifest：EFI/HELLO/KERNEL/INITRD 四件的 sha256 与
  现场重算值逐项对拍，不符、缺 manifest 或缺条目即重烤——mtime 不参与
  新鲜度。`--image` 只收有候选账本的镜像名（`berryos.img` 配同目录
  `manifest.txt`、私有名配同目录私有账本，见 IMAGE_LEDGERS），账本四件
  一致才靴；其余镜像名、镜像缺席、不符或缺账本即改烤并改靴私有件。
  账本只说「现场四件新鲜」，不说「这份镜像新鲜」——账本不带镜像自身
  的哈希，同目录别的烤盘（不带 --manifest-name 的 mkimage）会重写它。
  所以背书另有一面内容对账：读镜像里四件的实际字节（只读 FAT12/16，
  `fat_files`），sha256 须与账本条目逐项一致（`image_mismatches`）——旧
  镜像配新账本的半截状态、被别人重写的账本，都在这一面被拦；mtime 不
  参与任何一面。
- 轮内等待保留 it/up 双锚 + 失败重试梯（首击窗 --first-strike-timeout
  默认 30 秒：四跑实证轮 2 首击必走重试梯，180 秒是白等；再点一次
  back→再点图标，重试窗 60 秒）。重试梯动手前先判 QEMU 是否已退——已退
  则原样抛出带串口尾的原因，不被下一记点击的 QMP EOF 盖掉。重试梯不再
  用主页键兜底：主页键的语义是收起应用不销窗（2026-12-03 起），收起后
  再点图标是暖启动，永不出新的 it 行。

导航键几何（2026-12-05 改取启动器自报）
----------------------------------------
导航键与图标格的坐标不写死，取启动器的串口行：返回键取
`launcher: navgeom w= h= back=x,y …`（与 LAUNCH ok 同一拍打出；门只点
返回键，匹配到 back= 为止，行尾的 home=、recents=、end 不纳入——串口
多进程并发打印，行首行中会粘别进程的字符，能少依赖一段就少一段），
首击之后图标格取 `launcher: open zoom app=APPDEMO … from=X,Y WXH`。
navgeom 缺席、残缺或视口与 LAUNCH/FB 行不一致即停门，不猜坐标。此前
写死的 800×600 紧凑档常量自导航键位变更后打不中返回键（280,570 对
248,566，横向差 32 像素、键宽 44）：漏击 → 重试梯的主页键把应用收起
→ 再点图标是暖启动 → 门在第二回合以「it 行缺席」红掉（六十三、六十四
级两趟同形）。

判读（纯函数 judge；.agents/plans/mm/2026-11-22-内核帧归还刀实施设计.md 实证节）
--------------------------------------------------------------------------------
序列 = 计账轮（--rounds 轮）+ 排空轮（--drain-rounds 轮，同一机制追加）。
轮 1 是冷拉起（表面 469 + 其余约 455），只报不判（round1_cold）。判读对象
= 轮 2 起的计账轮续接排空轮，**同一次分解**出全部桶：
  · 干净轮：−(政策页数 + CLEAN_TOL) ≤ Δ ≤ 政策页数 + CLEAN_TOL。政策页数
    = 每次进程退出按政策不回收的页（--policy-pages，默认 0 = 页表帧回收
    落地后的预期；评估旧内核传 8）。
  · 时移对：大额欠账与大额归还跨轮配对，欠先（欠账→还款）与贷先（归还
    紧跟其后的欠账）两种次序都认；一对净额中至多 2×政策页数计为政策可
    解释，超出部分计未解释。
  · 未解释 = 没配到还款的大额欠账 + 时移对超出政策部分 + 被新欠顶替的
    欠账——真泄漏守卫。
  · 在途（in_flight）：跑完仍挂起、且其后位置数不足结算窗的欠账——采样
    边界，由终态对账裁定。
  · 无配对归还（unpaired_repayment）：其后没有紧跟欠账的大额归还——来历
    不明，只报，不对冲未解释。
PASS = rounds_all ∧ nomem=0 ∧ slope_ok ∧ unexplained_ok ∧ final_ok：
  · slope_ok（总量预算，不再对均值设硬界）：干净轮之和落在
    [−(政策页数×干净轮数 + 抖动总额), +抖动总额]——稳态里单个 −9 或归零后
    的单个 +1 不再判红。
  · unexplained_ok：未解释净额全程总量 ≥ −抖动总额（不按轮均摊——一次性
    几十页的真漏不再被均摊放行）。
  · final_ok（终态对账）：门末停在同一机制上多采几次，要求水位稳定（间隔
    不少于 5 秒连续 3 次 allocated 不变）且 PROCESS_LIVE 回到拉起前的值；
    再断言「末水位 − 第 1 轮采样后水位」落在
    [−政策页数×退出次数 − 抖动总额, +抖动总额]。第 1 轮是冷拉起，末尾恰有
    一个活实例；两点都经同一稳定程序（轮 1 在首帧后多沉淀约 10 秒），
    所以同构。收尾不杀末实例（回收路恒「回收再开」，没有不重拉的停止路）。
  抖动总额 JITTER_TOTAL_PAGES = 4 页。
排空窗默认等于结算窗 SETTLE_WINDOW = 13（「欠账之后的位置数」口径：欠账
后不足 13 个位置即没机会被还 ⇒ 在途）。排空轮数小于结算窗时判读打印
「末若干轮不可判定」并落 crit.undecidable——该段若有挂起欠账则 VERDICT 为
UNDECIDABLE，不得静默 PASS。
三条恒等式落机判（judge 头注），任一不过 ⇒ VERDICT 为 ERROR、退出码 3，
不写 PASS 也不写 FAIL。

溯源
----
result.json 记内核 ELF（路径/sha256/git_ident）、镜像与其 manifest 对拍
结果、本脚本自身 sha256 与版本常量 TOOL_VERSION（跨版本比较时能看出判读
出自哪一版）。开机后从串口 banner 的构建身份戳与内核 ELF 里的身份戳交叉
核对，不符即 GateError。

生命周期
--------
SIGTERM/SIGINT/SIGHUP：先停 QEMU 再展开栈（QEMU 以 start_new_session 起，
终端的 SIGHUP 够不着它——不处理即成孤儿）；QEMU 的 PID 写进 run 目录
qemu.pid。verdict 非 PASS 或异常时默认保留 run 目录并打印路径（串口日志
是判读证据），--keep 可强制保留。
客机串口里见了 KERNEL PANIC 即停门（退出码 1，run 目录保留）：panic 之后 QEMU
进程还活着，只判进程存活会对着死客机继续点（2026-12-05 第 18 轮实抓）。

自检
----
--self-test：零 QEMU 零 cargo——判读矩阵（审计夹具 F1…F9 与新口径补充）、
判据咬合（五项 PASS 判据各有一条只差这一面的坏样本）、采样器协议夹具
（假 socket）、水位仪结构不变量、终态对账正负例、恒等式破坏判 ERROR、
溯源纯函数（manifest 对拍四条腿各有坏样本 / 镜像内容对账四件各有坏
样本）、镜像内容对账的盘形面（生产盘形 96MiB 走 total32 路径加多簇簇链、
FAT12 盘形，截尾、簇链成环与越界、total16 与 total32 互换、分区类型错、
卷签名缺各有只差一面的坏样本）、镜像溯源路由（假烤炉产真 FAT16 盘形：
账本归属 / 账本背书 / 私有件复用 / 半截状态 / 账本被别的烤盘重写）、
--verify-image 的命令行接线（空串用法错 / 与 --image 同给 / 内核路径解析
失败按不背书退出）。每个夹具都有「坏样本必触发」的一面（规则 16 §3 检测
器自检律：检测器变哑即红）。

用法
----
    python3 tools/gate20-run.py --self-test        # 自检（零 QEMU 零 cargo）
    python3 tools/gate20-run.py --calibrate        # 水位仪对拍（CLI 靴+bsh free）
    python3 tools/gate20-run.py                    # 全跑（20 轮 + 排空窗 13 轮）
    python3 tools/gate20-run.py --rounds 3         # 快验
    python3 tools/gate20-run.py --policy-pages 8   # 评估页表帧未回收的旧内核
    python3 tools/gate20-run.py --keep             # 保留 run 目录
    python3 tools/gate20-run.py --verify-image out/berryos.img   # 只对账不起门

退出码：0 PASS（--verify-image：账本背书）；1 FAIL；2 用法错/固件缺件
（--verify-image 给空串同此码）；3 ERROR（恒等式不过；--verify-image 的
不背书——账本缺席、对现场不符、镜像内容不符、镜像名无候选账本、对账没能
完成——同此码）；4 UNDECIDABLE（排空不足结算窗且末段有挂起欠账）；
129/130/143 = 被 SIGHUP/SIGINT/SIGTERM 中断（128 + 信号号）。
"""
from __future__ import annotations

import argparse
import contextlib
import hashlib
import importlib.util
import io
import json
import os
import re
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time
from collections.abc import Callable
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def write_vars_store(path) -> None:
    """每靴一份的固件变量存储：零状态加一条 Timeout = 0 的种子（tools/mkvars.py）。"""
    subprocess.run([sys.executable, str(ROOT / "tools/mkvars.py"), str(path)], check=True)


# —— 复用 gui8-smoke.py 的 FAT12 读写器与数据盘约定（一事实一归属）——
def _load_gui8():
    spec = importlib.util.spec_from_file_location(
        "gui8_smoke_mod", ROOT / "tools" / "gui8-smoke.py"
    )
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod


GUI8 = _load_gui8()


# —— 镜像账本对账面单源（tools/imgledger.py——tools/image-fresh.sh 的同一判定）——
def _load_imgledger():
    spec = importlib.util.spec_from_file_location(
        "imgledger_mod", ROOT / "tools" / "imgledger.py")
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod


IMGLEDGER = _load_imgledger()

# —— 镜像烘焙面（justfile image 目标镜像，输出路径私有化）——
MKIMAGE = (
    ROOT
    / "tools/mkimage/cargo-target/aarch64-apple-darwin/release/mkimage"
)
BOOT_EFI = ROOT / "bootloader/berryboot/out/BERRYBOOT.EFI"
BOOT_HELLO = ROOT / "bootloader/berryboot/hello.txt"
ROOTFS = ROOT / "rootfs.cpio"
OWN_IMAGE = ROOT / "out/berryos-gate20b.img"       # 自己的（可写）
# 私有 manifest 名：mkimage `--manifest-name` 只收纯文件名，写在镜像同目录。
# 默认名 manifest.txt 是 out/berryos.img（just image）的新鲜度账本
# （tools/image-fresh.sh 读它）——本门写它即污染账本。
OWN_MANIFEST_NAME = "berryos-gate20b.manifest.txt"
# 镜像名 → 可能是它的账本的账本名（--image 溯源的归属表）。账本是 mkimage
# 造盘的侧产物：写在镜像同目录，内容只有四件的 sha256——没有镜像名。这
# 张表只回答「哪个账本名**可能**描述这份镜像」：默认名 manifest.txt 按
# 造盘约定是 `just image` 的 berryos.img 的账本，私有名是本门私有件与
# tools/frame-gate20.py 私有件（berryos-gate20.img）各自的账本；其余镜像
# 名没有候选账本，同目录的 manifest.txt 是别人的。账本
# 是否**确实**描述这份镜像，由 ledger_backs 的内容对账面裁（账本不带
# 镜像自身的哈希，名字约定挡不住同目录别的烤盘重写账本）。
IMAGE_LEDGERS = {
    "berryos.img": "manifest.txt",
    OWN_IMAGE.name: OWN_MANIFEST_NAME,
    # frame-gate20 的私有件配它自己的私有账本（同一约定：`--verify-image` 是
    # 镜像溯源对账单口，不认这一对即对它的产物恒报「没有候选账本」）。
    "berryos-gate20.img": "berryos-gate20.manifest.txt",
}
# 本脚本版本常量——落进 result.json 的 tool.version，跨版本比较时能看出
# 判读出自哪一版（三跑判读出自三个脚本版本、结论互斥的教训）。
TOOL_VERSION = "2026-12-06.2"
DEFAULT_CODE = "/opt/homebrew/share/qemu/edk2-aarch64-code.fd"

# —— boot 锚 ——
# 桌面就绪锚 = LAUNCH ok + launcher: route on + launcher: table subscribed（三行在
# 自检形与生产形都打）。原「基础 5」里的 APP ok n= / app APPDEMO gui deferred /
# PAGE ok n= 是自检走查与启动器翻页自测的标记，生产形（noktest 在席，本门缺省）
# 自 2026-11-30 开机双模式起结构性缺席，不能再当就绪锚。
MARK_ROOTFS = "ROOTFS ok src=handoff"
MARK_LAUNCH = "LAUNCH ok"
MARK_ROUTE = "launcher: route on"
MARK_TABLE = "launcher: table subscribed"
MARK_INPUT_ARMED = "launcher: input poll armed"

# —— 轮语义标记（APPDEMO 载荷）——
# 串口是多进程并发打印，行首常粘别进程的字符（实抓「dWMDEAD ok detach」）
# ——标记一律子串匹配，不用行锚。
RE_IT = re.compile(r"eco: app APPDEMO it [0-9A-Fa-f]{2,}")
MARK_UP = "app APPDEMO up"
# 采样锚：appdemo 首帧自证行（user/bins/appdemo/src/main.rs）——首帧之后
# 表面 VMO 才确定已分配。
MARK_FIRST_FRAME = "appdemo: first frame"
MARK_KILLED = "eco: app APPDEMO killed"
MARK_RECYCLE = "eco: app APPDEMO recycle"
MARK_NOMEM = "eco: app APPDEMO nomem"
MARK_PANIC = "KERNEL PANIC"
# 热身那一下「关」的活证：应用收到返回键自己收摊（user/bins/appdemo）。
MARK_BACK_CLOSING = "appdemo: back, closing"

# —— 布局钉（gui8 recycle-gate 先例：LAYOUT.JSN 单格，无哨兵）——
LAYOUT_NAME11 = b"LAYOUT  JSN"
LAYOUT_PIN = (
    b'{"schema":1,"cells":[{"app":"APPDEMO","page":0,"row":0,"col":0}]}'
)

# —— 紧凑档图标格几何（desktop.rs 镜像，gui8-smoke 同源常量）——只用于首击找图标；
# 首击之后改取启动器自报的图标格（RE_OPEN_ZOOM）。导航键位不在这里：取 RE_NAVGEOM。
STATUS_H = 44
DOT_H = 16
GRID_TOP = 8
BOTTOM_PAD = 52
GRID_COLS = 4
GRID_ROWS = 5
GRID_GAP = 12
# 导航键位自报（frameloop.rs「导航键位自报」，与 LAUNCH ok 同一拍）：三枚键命中区的中心，
# 客机像素坐标，随显示比例与朝向变。只匹配到 back= 为止：门只点返回键；串口多进程并发
# 打印，行首行中会粘别进程的字符，能少依赖一段就少一段。
RE_NAVGEOM = re.compile(r"launcher: navgeom w=(\d+) h=(\d+) back=(-?\d+),(-?\d+)")
# 开应用放大动画的起点格 = 该应用图标的命中格。
RE_OPEN_ZOOM = re.compile(
    r"launcher: open (?:zoom|cut) app=APPDEMO \S+ from=(\d+),(\d+) (\d+)x(\d+)"
)
RE_LAUNCH_GEOM = re.compile(r"LAUNCH v=\d+ wmax=\d+ (\d+)x(\d+)")
RE_FB_GEOM = re.compile(r"FB ok (\d+)x(\d+)")

# —— 判读阈（设计实证节；修前对照 ~469 页/轮）——
DEFAULT_POLICY_PAGES = 0  # 每次进程退出按政策不回收的页数——页表帧回收落地后的预期；
                          # 评估页表帧未回收的旧内核传 8（--policy-pages）
CLEAN_TOL = 2             # 干净轮带 = 政策页数 ± CLEAN_TOL（表树帧页数浮动容差，页）
JITTER_TOTAL_PAGES = 4    # 抖动总额（页）：干净轮之和的上浮预算、未解释净额与终态
                          # 对账共用的全程容差——按总量不按轮均摊
SETTLE_WINDOW = 13        # 结算窗：欠账之后的「位置数」不足此数 ⇒ 没机会被还 ⇒ 在途
                          # （gate20-crit 实跑 r2 欠、r15 还，后随 13 个位置；旧注的
                          # 「≤12」数的是中间隔轮，口径偏小一格）
PREFIX_LEAK_PAGES = 469   # 修前主罪量级（诊断值，仅报告用）
# 五项 PASS 判据（judge 的 criteria 键，裁决序）——裁决与「判据未过」清单
# 同出一源，自检拿它对「恰只因某一项判红」。
PASS_CRITERIA = ("rounds_all", "nomem_zero", "slope_ok", "unexplained_ok", "final_ok")
# —— 轮内时序（秒）——
SETTLE_SECONDS = 3.0         # first frame 之后到采样的固定沉淀
WARMUP_SETTLE_SECONDS = 8.0  # 热身那一下「关」之后到基线样的沉淀：等应用退出、帧归还干净
FIRST_STRIKE_TIMEOUT = 30.0  # 首击等 eco it 行的窗——四跑实证轮 2 首击必走重试梯
RETRY_TIMEOUT = 60.0         # 重试梯（back→icon）之后再等 it 行的窗
GDB_TIMEOUT = 3.0            # 单次 RSP 应答窗——应答毫秒级到达；超时即重连重试一次并告警
RESUME_ACK_WAIT = 1.0        # 发 `c` 后等其 ack 的窗（等不到只告警，不算失败）
FINAL_SETTLE_GAP = 5.0       # 终态对账采样的最小间隔
FINAL_SETTLE_NEED = 3        # 连续同值拍数（含首拍）⇒ 水位稳定
FINAL_SETTLE_MAX_SAMPLES = 12  # 终态对账最多采几拍（约 55 秒）——仍不稳即判不稳

# —— 退出码 ——
EXIT_PASS, EXIT_FAIL, EXIT_USAGE = 0, 1, 2
EXIT_ERROR = 3           # 恒等式不过——判读自身不可信，结论一概不作数
EXIT_UNDECIDABLE = 4     # 排空不足结算窗且末段有挂起欠账——既非 PASS 也非 FAIL

# —— 水位仪：FRAMES 静态布局（DWARF 权威：llvm-dwarfdump --debug-info，
#    rustc 字段重排后 buddy 前置——2026-11-23 实测钉板 + --calibrate 对拍）——
# 布局来自 rustc 重排而非声明序，任一字段增删即漂；漂移后的读数仍落在
# 「合理范围」内（见 check_gauge_structure 头注），故基线样上强判结构不变量。
FRAMES_SYM_SUFFIX = "2mm6FRAMES"
# process::PROCESS_LIVE（AtomicUsize）——rustc 会给静态加 `.llvm.<hash>` 后缀，
# 用子串匹配。
PLIVE_SYM_NEEDLE = "7process12PROCESS_LIVE"
# FrameAllocator（st_size 0x78）：buddy@0x00 / base_pfn@0x68 / npages@0x70
# BuddyAllocator（104 字节）：free@0x00 order@0x10 bmaps@0x20 sums@0x30 num_pages@0x40
#   bmap_words@0x48 sum_words@0x50 allocated@0x58 reserved@0x60
OFF_BUDDY_NUM_PAGES = 0x40
OFF_BMAP_WORDS = 0x48
OFF_SUM_WORDS = 0x50
OFF_ALLOC = 0x58       # buddy.allocated（AtomicUsize）
OFF_RESERVED = 0x60    # buddy.reserved（AtomicUsize）
OFF_BASE_PFN = 0x68
OFF_NPAGES = 0x70      # FrameAllocator.npages（= buddy.num_pages 同值域）
BUDDY_BYTES = 0x68     # buddy 段字节数——npages 搜索须避开这段（同值，升序先撞 0x40）
FRAMES_READ_LEN = 0x78
FRAMES_SYM_SIZE_EXPECT = 0x78   # FRAMES 符号 st_size（nm -S）——结构漂移的首道哨
FRAMES_TOTAL_EXPECT = 65536     # total 定标值（-m 256M：65536；2026-12-03 重钉，见下）
# 2026-12-03 重钉（65535 → 65536）：内核的帧窗顶改按物理内存真上限定（mm::ramtop::efi_ram_top 取
# 「任何内存类描述符的末尾」，装载器按真内存填 dram_top）。此前 BerryBoot 把 dram_top 写成 128 MiB 模板，
# 顶取 max(模板, Conventional 段末尾 0x4FFF_F000)——最顶上一页是非 Conventional 的固件 RAM，被偶然裁出
# 窗外，所以少一页。现在那一页在窗里、由 init 的第二遍走图标成 RESERVED，buddy 永不分配：reserved 多一页、
# free 不变。-m 128M/512M/1024M 同理都是整 MiB 的页数。


WARN_TOTAL = 0   # WARN 行累计——self-test 据此断言「重连重试路径确实告警」


def log(msg: str) -> None:
    print(f"[gate20-run {time.strftime('%H:%M:%S')}] {msg}", flush=True)


def warn(msg: str) -> None:
    global WARN_TOTAL
    WARN_TOTAL += 1
    print(f"[gate20-run {time.strftime('%H:%M:%S')}] WARN: {msg}", flush=True)


class GateError(Exception):
    pass


class GdbTransportError(GateError):
    """RSP 传输面失败（超时/EOF/连不上）——重连重试一次的唯一触发面。"""


class RspProtocolError(GateError):
    """RSP 流解析失败（校验和不符/应答非 hex）——不重试：重试只会再错一次。"""


class GateInterrupted(GateError):
    """被信号中断——处理器已先停 QEMU 再抛，令 finally 得以跑收尾。"""

    def __init__(self, signum: int):
        super().__init__(f"被信号 {signum} 中断")
        self.signum = signum


# =====================================================================
# 几何（图标格 gui8 同款；导航键位取启动器自报的串口行）
# =====================================================================

def cell_center(w: int, h: int, row: int = 0, col: int = 0) -> tuple[int, int]:
    grid_h = max(0, h - (STATUS_H + GRID_TOP + DOT_H + BOTTOM_PAD))
    cw = max(1, (w - (GRID_COLS - 1) * GRID_GAP) // GRID_COLS)
    ch = max(1, (grid_h - (GRID_ROWS - 1) * GRID_GAP) // GRID_ROWS)
    x = col * (cw + GRID_GAP) + cw // 2
    y = STATUS_H + GRID_TOP + row * (ch + GRID_GAP) + ch // 2
    return x, y


def parse_navgeom(text: str) -> tuple[int, int, int, int] | None:
    """串口全文 → 最后一行 navgeom 的 (视口宽, 视口高, 返回键 x, 返回键 y)。

    缺席、残缺、视口非正、返回键坐标为负（启动器取不到界时自报 -1）一律
    返回 None——不猜坐标。"""
    ms = RE_NAVGEOM.findall(text)
    if not ms:
        return None
    w, h, bx, by = (int(v) for v in ms[-1])
    if w <= 0 or h <= 0 or bx < 0 or by < 0:
        return None
    return w, h, bx, by


def resolve_geometry(text: str) -> tuple[int, int, int, int]:
    """串口全文 → (视口宽, 视口高, 返回键 x, 返回键 y)；navgeom 缺席或与
    LAUNCH/FB 行的几何不一致即 GateError。

    视口宽高是 QMP 绝对坐标的换算底（QmpClient.click）：navgeom 的视口与
    帧缓冲几何必须是同一对数，否则点击落点整体缩放、看似打中实则偏。"""
    nav = parse_navgeom(text)
    if nav is None:
        raise GateError(
            "导航键几何行缺席或残缺（launcher: navgeom w= h= back=x,y …）"
            "——不猜坐标"
        )
    g = RE_LAUNCH_GEOM.search(text) or RE_FB_GEOM.search(text)
    if g is None or (int(g.group(1)), int(g.group(2))) != nav[:2]:
        raise GateError(
            f"几何行不一致：navgeom 视口 {nav[0]}x{nav[1]} ≠ LAUNCH/FB 行的 "
            f"{g.group(1) if g else '缺席'}x{g.group(2) if g else '缺席'}"
        )
    return nav


def parse_icon_center(text: str) -> tuple[int, int] | None:
    """串口全文 → 最后一条 open cut 或 open zoom 行给出的 APPDEMO 图标格中心；没有则 None。"""
    ms = RE_OPEN_ZOOM.findall(text)
    if not ms:
        return None
    x, y, rw, rh = (int(v) for v in ms[-1])
    if rw <= 0 or rh <= 0:
        return None
    return x + rw // 2, y + rh // 2


def qmp_abs(v: float, n: int) -> int:
    """客机像素 → QMP input-send-event 绝对坐标轴值（0..32767 定标，四舍五入，夹到界内）。"""
    return max(0, min(32767, int(round(v * 32768.0 / max(1, n)))))


def warmup_closed(text: str) -> bool:
    """热身走通的判据：起过一次实例（串口里有 eco it 行）、且应用自己关掉（back, closing
    行在）。缺一样都不算——带着没关掉的应用往下量，下一轮首击等不到新实例。"""
    return RE_IT.search(text) is not None and MARK_BACK_CLOSING in text


# =====================================================================
# 日志观察 + QMP（gui8/兄弟脚本同款）
# =====================================================================

class LogWatcher:
    def __init__(self, path: Path):
        self.path = Path(path)
        self.text = ""
        self.pos = 0

    def poll(self) -> None:
        if not self.path.exists():
            return
        try:
            with self.path.open("rb") as f:
                f.seek(self.pos)
                chunk = f.read()
                self.pos = f.tell()
        except OSError:
            return
        if chunk:
            self.text += chunk.decode("utf-8", "replace")

    def count(self, marker: str) -> int:
        self.poll()
        return self.text.count(marker)

    def count_re(self, pattern) -> int:
        self.poll()
        if isinstance(pattern, str):
            pattern = re.compile(pattern)
        return len(pattern.findall(self.text))

    def wait_until(self, proc, predicate, description: str, timeout: float,
                   phase: str) -> None:
        deadline = time.monotonic() + timeout
        started = time.monotonic()
        last_report = 0.0
        while True:
            self.poll()
            if predicate(self.text):
                log(f"{phase}: 已就位（{description}）")
                return
            rc = proc.poll()
            if rc is not None:
                raise GateError(
                    f"{phase}: QEMU 提前退出 rc={rc}（等待 {description}）"
                    f"；串口尾：{self.text[-2000:]!r}"
                )
            now = time.monotonic()
            if now >= deadline:
                raise GateError(
                    f"{phase}: {timeout:.0f}s 未等到 {description}；"
                    f"串口尾：{self.text[-2000:]!r}"
                )
            if now - last_report >= 15.0:
                log(f"{phase}: {int(now - started)}s/{timeout:.0f}s 等待 {description}")
                last_report = now
            time.sleep(0.25)


class QmpClient:
    def __init__(self, path: Path, timeout: float = 15.0):
        self.path = str(path)
        self.sock = None
        self.f = None
        last = None
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s.settimeout(10.0)
            try:
                s.connect(self.path)
                self.sock = s
                break
            except (FileNotFoundError, ConnectionRefusedError, OSError) as e:
                last = e
                try:
                    s.close()
                except OSError:
                    pass
                time.sleep(0.1)
        if self.sock is None:
            raise GateError(f"QMP 连接失败（{self.path}）：{last}")
        self.f = self.sock.makefile("rw", encoding="utf-8", newline="\n")
        greeting = self._read_json()
        if "QMP" not in greeting:
            raise GateError(f"QMP greeting 缺失：{greeting!r}")
        self.execute("qmp_capabilities")

    def _read_json(self) -> dict:
        line = self.f.readline()
        if not line:
            raise GateError("QMP EOF（QEMU 已退出？）")
        return json.loads(line)

    def execute(self, cmd: str, arguments: dict | None = None):
        req: dict = {"execute": cmd}
        if arguments is not None:
            req["arguments"] = arguments
        self.f.write(json.dumps(req) + "\n")
        self.f.flush()
        while True:
            msg = self._read_json()
            if "event" in msg:
                continue
            if "error" in msg:
                raise GateError(f"QMP {cmd} 被拒：{msg['error']}")
            return msg.get("return")

    def click(self, x: float, y: float, w: int, h: int) -> None:
        ax = qmp_abs(x, w)
        ay = qmp_abs(y, h)
        batches = [
            [
                {"type": "abs", "data": {"axis": "x", "value": ax}},
                {"type": "abs", "data": {"axis": "y", "value": ay}},
            ],
            [
                {"type": "btn", "data": {"down": True, "button": "left"}},
                {"type": "abs", "data": {"axis": "x", "value": ax}},
                {"type": "abs", "data": {"axis": "y", "value": ay}},
            ],
            [{"type": "btn", "data": {"down": False, "button": "left"}}],
        ]
        for batch in batches:
            self.execute("input-send-event", {"events": batch})
            time.sleep(0.25)

    def quit(self) -> None:
        try:
            self.execute("quit")
        except (GateError, OSError, json.JSONDecodeError):
            pass
        self.close()

    def close(self) -> None:
        for f in (self.f, self.sock):
            try:
                if f is not None:
                    f.close()
            except OSError:
                pass
        self.f = None
        self.sock = None


# =====================================================================
# 水位仪：gdbstub RSP 只读采样（mm::FRAMES buddy 三计数器）
# =====================================================================

def parse_nm_symbols(text: str, needle: str, *, suffix: bool) -> tuple[int, int | None]:
    """纯函数：在 `nm -S` 输出里找符号，返回二元组（地址，st_size）。

    suffix=True 要求符号名以 needle 结尾（FRAMES：mangle 尾 2mm6FRAMES）；
    否则子串匹配（PROCESS_LIVE：带 `.llvm.<hash>` 后缀）。`nm -S` 线形
    `<addr> <size> <type> <name>`；没有 size 列时 st_size 记 None——结构
    不变量自检据此响（拿不到大小就不许放行）。
    """
    for line in text.splitlines():
        parts = line.split()
        if len(parts) < 3:
            continue
        name = parts[-1]
        if not (name.endswith(needle) if suffix else needle in name):
            continue
        try:
            addr = int(parts[0], 16)
        except ValueError:
            continue
        size = None
        if len(parts) >= 4:
            try:
                size = int(parts[1], 16)
            except ValueError:
                size = None
        return addr, size
    raise GateError(f"未在 nm 输出里找到 {needle} 符号")


def symbol_info(kernel: Path, needle: str, *, suffix: bool) -> tuple[int, int | None]:
    """`nm -S` 解析内核 ELF 里的符号地址与 st_size（见 parse_nm_symbols）。"""
    r = subprocess.run(
        ["nm", "-S", str(kernel)], capture_output=True, text=True
    )
    if r.returncode != 0:
        raise GateError(f"nm 失败：{r.stderr.strip()}")
    try:
        return parse_nm_symbols(r.stdout, needle, suffix=suffix)
    except GateError as e:
        raise GateError(f"{e}（{kernel}）") from None


def frames_symbol_addr(kernel: Path) -> int:
    """`…::mm::FRAMES` 静态地址（符号 mangle 尾 2mm6FRAMES）。"""
    return symbol_info(kernel, FRAMES_SYM_SUFFIX, suffix=True)[0]


RSP_STOP_PREFIXES = (b"T", b"S", b"W", b"X", b"O")


def rsp_packet(payload: bytes) -> bytes:
    """纯函数：payload → `$<data>#<cksum>` 线形（cksum = 字节和低 8 位）。"""
    ck = sum(payload) & 0xFF
    return b"$" + payload + b"#" + f"{ck:02x}".encode("ascii")


def rsp_take(buf: bytes) -> tuple[bytes | None, bytes]:
    """纯函数：从接收缓冲取第一个应交付的 RSP 包。

    返回 (payload, 剩余缓冲)；缓冲里没有完整包时 payload 为 None，剩余缓冲
    = 去掉已消费前缀后的残片（调用方续收后拼在其后）。停包（`$T/$S/$W/$X/
    $O` 开头的异步 stop-reply 与输出包）连同其后的 ack 一并消费后**继续
    向后取**——丢弃停包不得清空其后字节：旧解析在丢停包时把同批到达的 m
    应答一并清空，于是每拍先超时再重连。前导 `+`/`-` ack 与杂字节跳过；
    校验和不符抛 RspProtocolError——宁可响，也不把错字节当水位。
    """
    i = 0
    n = len(buf)
    while i < n:
        c = buf[i]
        if c in (0x2B, 0x2D):          # '+' ack / '-' nak
            i += 1
            continue
        if c != 0x24:                  # '$'——包首
            i += 1
            continue
        j = buf.find(b"#", i + 1)
        if j < 0 or j + 2 >= n:
            return None, buf[i:]       # 半包——留待续收
        data = buf[i + 1:j]
        try:
            ck = int(buf[j + 1:j + 3], 16)
        except ValueError:
            raise RspProtocolError(f"RSP 校验和字段非 hex：{buf[i:j + 3]!r}") from None
        if (sum(data) & 0xFF) != ck:
            raise RspProtocolError(f"RSP 包校验和不符：{data[:32]!r}")
        i = j + 3
        if data[:1] in RSP_STOP_PREFIXES:
            continue                   # 停包：丢弃续解
        return data, buf[i:]
    return None, b""


def rsp_exchange(sock, cmd: str, deadline: float) -> bytes:
    """发一个包并收它的应答（协议步：只经 sock.sendall/recv/settimeout）。"""
    sock.sendall(rsp_packet(cmd.encode("ascii")))
    buf = b""
    while True:
        pkt, buf = rsp_take(buf)
        if pkt is not None:
            sock.sendall(b"+")         # ack 对方这个包
            return pkt
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise GdbTransportError(f"gdb `{cmd}` 应答超时")
        sock.settimeout(remaining)
        try:
            chunk = sock.recv(4096)
        except socket.timeout:
            raise GdbTransportError(f"gdb `{cmd}` 应答超时（timed out）") from None
        if not chunk:
            raise GdbTransportError(f"gdb RSP EOF（QEMU 已退出？）——`{cmd}` 无应答")
        buf += chunk


class GdbRsp:
    """极小 GDB 远端串口协议客户端——只发 m（读内存）包，每拍一连接。

    QEMU 11 实测（2026-11-23 钉板）：客户端 attach 后每处理一个 m 包即停住
    VM，须随发 `c`（continue）恢复——「读即停、读后 c」为本客户端契约；
    单次冻结窗 ≈ RTT + 应答到达时延。
    形态 = connect → m → c → close，与 calibrate 的一次性探针同形：旧版的
    持久连接上每拍 100% 先超时 10 秒再重连（停包与应答合批被丢，见
    rsp_take），而「新连接首拍」是三跑 56 次重连全部成功的路。
    sock_factory 仅供 --self-test 注入假 socket；缺省真 unix socket。
    """

    def __init__(self, path: Path, timeout: float = GDB_TIMEOUT,
                 sock_factory=None):
        self.path = str(path)
        self.timeout = timeout
        self._sock_factory = sock_factory
        self.sock = None
        self.stats = {"reads": 0, "retries": 0, "resume_ack_missed": 0}

    def _open(self) -> None:
        """建一条到 gdbstub 的新连接（sock 未就绪时按 timeout 窗重试）。"""
        deadline = time.monotonic() + self.timeout
        last = None
        while True:
            if self._sock_factory is not None:
                self.sock = self._sock_factory()
                self.sock.settimeout(self.timeout)
                return
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                s.connect(self.path)
            except OSError as e:
                last = e
                try:
                    s.close()
                except OSError:
                    pass
                if time.monotonic() >= deadline:
                    raise GdbTransportError(
                        f"gdb unix sock 连接失败（{self.path}）：{last}"
                    ) from None
                time.sleep(0.2)
                continue
            s.settimeout(self.timeout)
            self.sock = s
            return

    def _close(self) -> None:
        if self.sock is not None:
            try:
                self.sock.close()
            except OSError:
                pass
            self.sock = None

    def _read_once(self, cmd: str, addr: int, length: int) -> bytes:
        head = rsp_exchange(self.sock, cmd, time.monotonic() + self.timeout)
        if head[:1] == b"E":
            raise GateError(f"gdb 读 {addr:#x} 被拒：{head!r}")
        try:
            data = bytes.fromhex(head.decode("ascii"))
        except (ValueError, UnicodeDecodeError):
            raise RspProtocolError(
                f"gdb 读 {addr:#x} 应答非 hex：{head[:32]!r}"
            ) from None
        if len(data) != length:
            raise RspProtocolError(
                f"gdb 读 {addr:#x} 应答长度 {len(data)} != {length}"
            )
        self._resume()
        self.stats["reads"] += 1
        return data

    def read_mem(self, addr: int, length: int) -> bytes:
        """读 [addr, addr+length) 并恢复 VM 运行；传输面失败重连重试一次。"""
        cmd = f"m{addr:x},{length:x}"
        for attempt in range(2):
            if attempt:
                # 修后判据是「日志零条本告警」——出现即采样器回归。
                warn(f"gdb 读 {addr:#x} 传输失败——重连重试一次")
                self.stats["retries"] += 1
            self._open()
            try:
                data = self._read_once(cmd, addr, length)
            except (GdbTransportError, OSError) as e:
                if attempt:
                    raise GateError(f"gdb 读 {addr:#x} 两次传输失败：{e}") from None
                continue
            finally:
                self._close()
            return data
        raise GateError("unreachable")

    def _resume(self) -> None:
        """读后恢复运行：发 `c` 包并等它的 ack（至多 RESUME_ACK_WAIT 秒）。"""
        acked = False
        try:
            self.sock.sendall(b"$c#63")
            self.sock.settimeout(RESUME_ACK_WAIT)
            while True:
                c = self.sock.recv(4096)
                if not c:
                    break
                if b"+" in c:
                    acked = True
                    break
        except OSError:
            pass
        if not acked:
            self.stats["resume_ack_missed"] += 1
            warn("gdb `c` 应答缺席（恢复包已发送；后续采样若超时即此因）")

    def close(self) -> None:
        self._close()


def parse_gauge_raw(raw: bytes, off_npages: int = OFF_NPAGES,
                    off_alloc: int = OFF_ALLOC,
                    off_reserved: int = OFF_RESERVED) -> dict:
    """纯函数：FRAMES 原始窗口 → 四计数（范围合理性不符即 GateError）。"""
    total = struct.unpack_from("<Q", raw, off_npages)[0]
    alloc = struct.unpack_from("<Q", raw, off_alloc)[0]
    reserved = struct.unpack_from("<Q", raw, off_reserved)[0]
    if not (0 < total <= 1 << 22):
        raise GateError(
            f"FRAMES 读数不合理 total={total}（偏移失效？raw={raw.hex()}）"
        )
    if not (0 <= alloc <= total and 0 <= reserved <= total):
        raise GateError(
            f"FRAMES 读数不合理 alloc={alloc} reserved={reserved} "
            f"total={total}（偏移失效？raw={raw.hex()}）"
        )
    return {
        "total": total, "reserved": reserved, "alloc": alloc,
        "free": total - reserved - alloc,
    }


def check_gauge_structure(raw: bytes, sym_size: int | None) -> dict:
    """纯函数：水位仪结构不变量——任一不符即 GateError（变哑即红）。

    偏移钉的是 rustc 重排后的布局（DWARF 实测）。漂了之后读到的数仍在
    「合理范围」内：BuddyAllocator 多一个 16 字节字段 ⇒ 三个偏移各读到
    前一个字段（total=12400/alloc=1024/reserved=16），范围检查全过、free
    恒定 ⇒ 每轮 Δ=0 ⇒ 假 PASS。故在基线样上强判：
      ① 符号 st_size == 0x78；② 窗口长度 == 0x78；
      ③ buddy.num_pages@0x40 与 FrameAllocator.npages@0x70 同值；
      ④ bmap_words == ceil(npages/64)；⑤ sum_words == ceil(bmap_words/64)
         （mm/src/buddy.rs 构造式）；⑥ npages == 定标值 65536（-m 256M，见 FRAMES_TOTAL_EXPECT 注）。
    """
    def fail(msg: str) -> None:
        raise GateError(f"{msg}（raw={raw.hex()}）")

    if sym_size is None or sym_size != FRAMES_SYM_SIZE_EXPECT:
        fail(
            f"FRAMES 符号 st_size={sym_size}（期望 {FRAMES_SYM_SIZE_EXPECT:#x}）"
            "——结构漂移或 nm -S 无 size 列，水位仪偏移不可信"
        )
    if len(raw) != FRAMES_READ_LEN:
        fail(f"FRAMES 窗口长度 {len(raw)} != {FRAMES_READ_LEN}（偏移失效）")
    npages = struct.unpack_from("<Q", raw, OFF_NPAGES)[0]
    buddy_np = struct.unpack_from("<Q", raw, OFF_BUDDY_NUM_PAGES)[0]
    bmap_words = struct.unpack_from("<Q", raw, OFF_BMAP_WORDS)[0]
    sum_words = struct.unpack_from("<Q", raw, OFF_SUM_WORDS)[0]
    if buddy_np != npages:
        fail(
            f"buddy.num_pages@{OFF_BUDDY_NUM_PAGES:#x}={buddy_np} 与 "
            f"npages@{OFF_NPAGES:#x}={npages} 不同值——结构漂移"
        )
    if bmap_words != (npages + 63) // 64:
        fail(
            f"bmap_words={bmap_words} != ceil(npages/64)={(npages + 63) // 64}"
            "——结构漂移"
        )
    if sum_words != (bmap_words + 63) // 64:
        fail(
            f"sum_words={sum_words} != ceil(bmap_words/64)={(bmap_words + 63) // 64}"
            "——结构漂移"
        )
    if npages != FRAMES_TOTAL_EXPECT:
        fail(
            f"npages={npages} != 定标值 {FRAMES_TOTAL_EXPECT}——机型（-m）变了"
            "或结构漂移；定标值须重钉"
        )
    return {"npages": npages, "bmap_words": bmap_words, "sum_words": sum_words,
            "base_pfn": struct.unpack_from("<Q", raw, OFF_BASE_PFN)[0]}


def search_offsets(raw: bytes, total: int, alloc: int, reserved: int) -> dict:
    """纯函数：在原始窗口里搜与真值匹配的偏移（calibrate 失配时的诊断）。

    npages 只在 FrameAllocator 段（≥ BUDDY_BYTES）里找——buddy.num_pages
    与它同值，升序全窗搜会先撞 0x40 回错偏移；buddy 段内的命中单列
    buddy_num_pages。alloc/reserved 落在 buddy 段内，全窗搜。
    """
    found = {}
    for off in range(0, len(raw) - 7, 8):
        v = struct.unpack_from("<Q", raw, off)[0]
        if v == total:
            if off >= BUDDY_BYTES:
                found.setdefault("npages", off)
            else:
                found.setdefault("buddy_num_pages", off)
        if v == alloc and alloc not in (total, reserved):
            found.setdefault("alloc", off)
        if v == reserved and reserved not in (total, alloc):
            found.setdefault("reserved", off)
    return found


class FrameGauge:
    """mm::FRAMES 三计数器采样器（free = total − reserved − allocated，
    与 bsh free / 0x84 op=1 memstat 同源派生）。"""

    def __init__(self, gdb: GdbRsp, frames_addr: int,
                 off_npages: int = OFF_NPAGES, off_alloc: int = OFF_ALLOC,
                 off_reserved: int = OFF_RESERVED):
        self.gdb = gdb
        self.addr = frames_addr
        self.off_npages = off_npages
        self.off_alloc = off_alloc
        self.off_reserved = off_reserved

    def raw_window(self) -> bytes:
        return self.gdb.read_mem(self.addr, FRAMES_READ_LEN)

    def sample(self) -> dict:
        raw = self.gdb.read_mem(self.addr, FRAMES_READ_LEN)
        return parse_gauge_raw(raw, self.off_npages, self.off_alloc,
                               self.off_reserved)

    def discover_offsets(self, total: int, alloc: int, reserved: int) -> dict:
        """校准失配诊断：在原始窗口里搜与真值匹配的偏移（只报不回写）。"""
        return search_offsets(self.raw_window(), total, alloc, reserved)


# =====================================================================
# 数据盘（gui8 create_data_disk 同源 + LAYOUT.JSN 单格钉）
# =====================================================================

def create_gate_disk(path: Path) -> None:
    path = Path(path)
    if path.exists():
        raise GateError(f"数据盘已存在（拒绝覆盖）：{path}")
    mkfat = ROOT / "tools/mkfat.py"
    p = subprocess.run(
        [sys.executable, str(mkfat), str(path)],
        cwd=str(ROOT), capture_output=True, text=True,
    )
    if p.returncode != 0:
        raise GateError(f"mkfat 失败：{p.stderr.strip() or p.stdout.strip()}")
    with path.open("r+b") as f:
        f.seek(0)
        f.write(GUI8.DISK_SEAL)
    vol = GUI8.Fat12Volume(path)
    vol.add_file(LAYOUT_NAME11, LAYOUT_PIN)
    got = vol.read_file(LAYOUT_NAME11)
    if got != LAYOUT_PIN:
        raise GateError(f"LAYOUT.JSN 注入对拍失败：{got!r}")
    log(f"数据盘已造：{path}（LAYOUT.JSN 钉死 APPDEMO(0,0,0) 单格）")


# =====================================================================
# 镜像新鲜度
# =====================================================================

def kernel_path() -> Path:
    # 溯源修正（2026-11-24 遗漏审计 V7 清偿）：原硬编码 target-campaign——
    # 「谁最后在此目录构建就用谁的件」，且与本脚本的构建目录约定隐式耦合
    # （曾把改动前烘的旧内核放进终验收镜像）。现行与 `just image`、
    # tools/image-fresh.sh 同一解析：tools/paths.sh kernel 在调用者环境里取
    # （尊重调用者给的 CARGO_TARGET_DIR，未给时走 cargo metadata 的 target
    # 目录）。本件不另设缺省——缺省 target-campaign 曾让 `just verify-image`
    # 在默认现场假红、在用过该目录的现场下假绿。
    out = subprocess.run(
        ["bash", "tools/paths.sh", "kernel"],
        cwd=ROOT, capture_output=True, text=True,
    )
    if out.returncode != 0 or not out.stdout.strip():
        raise GateError(f"paths.sh kernel 解析失败：{out.stderr.strip()}")
    return ROOT / out.stdout.strip()


def decompose(deltas, policy_pages: int, settle_window: int) -> dict:
    """纯函数：把逐轮 Δfree 序列分解为桶（judge 调用；self-test 直测）。

    入参序列 = 轮 2 起的计账轮续接排空轮（轮 1 冷拉起不入）。带宽
    lim = 政策页数 + CLEAN_TOL：
    - 干净轮：−lim ≤ Δ ≤ lim，进 clean（和与条数即斜率判据的输入）。
    - 大额欠账（Δ < −lim）：有贷先归还挂着即与之配对；否则顶替上一笔
      未还欠账（被顶替者计未解释）后挂起为 pending。
    - 大额归还（Δ > lim）：有挂起欠账即配对（欠先）；否则挂起为 credit，
      只认**紧跟其后**的那一笔欠账（贷先）——中间隔着干净轮即不算一对
      （时移对实测恒为相邻两轮；放宽即给「拿无关欠账对冲」开口子）。
    - 配对净额中至多 2×政策页数计 pair_policy（被杀前代与本轮各自的
      政策遗留），超出部分计未解释——堵「欠 480 只还 240」。
    - 无配对归还（unpaired_repayment）来历不明，只报：既不当泄漏，也
      不当有利项去对冲未解释。
    - 跑完仍挂起的欠账：其后位置数 < settle_window ⇒ in_flight（没机会
      被还，采样边界）；否则 ⇒ unexplained（有足够机会却没还）。
    不变量：pending 与 credit 至多一个非空（欠账清 credit 或置 pending；
    归还清 pending 或置 credit；干净轮清 credit）——每个 Δ 恰进一类。
    返回字段满足 judge 头注的桶恒等式与条目恒等式。
    """
    lim = policy_pages + CLEAN_TOL
    allowed = 2 * policy_pages
    clean: list[int] = []
    pending = None          # (Δ, 下标) 待配对欠账
    credit = None           # (Δ, 下标) 待配对归还（贷先形）
    pairs = displaced = terminal = unpaired_n = 0
    pair_policy = unexplained = in_flight = unpaired = 0
    in_flight_at = None

    def settle_pair(debt: int, repay: int) -> None:
        nonlocal pair_policy, unexplained
        net = debt + repay
        if net >= -allowed:
            pair_policy += net
        else:
            pair_policy -= allowed
            unexplained += net + allowed

    n = len(deltas)
    for i, d in enumerate(deltas):
        if d < -lim:
            if credit is not None:           # 贷先：归还紧跟其后的欠账
                pairs += 1
                settle_pair(d, credit[0])
                credit = None
            else:
                if pending is not None:      # 前一欠账未还即被新欠顶替
                    unexplained += pending[0]
                    displaced += 1
                pending = (d, i)
            continue
        if d > lim:
            if pending is not None:          # 欠先：欠账等到了还款
                pairs += 1
                settle_pair(pending[0], d)
                pending = None
            else:
                if credit is not None:       # 连续两笔归还：前一笔无债可配
                    unpaired += credit[0]
                    unpaired_n += 1
                credit = (d, i)
            continue
        if credit is not None:               # 归还后紧跟的是干净轮——无配对
            unpaired += credit[0]
            unpaired_n += 1
            credit = None
        clean.append(d)
    if credit is not None:
        unpaired += credit[0]
        unpaired_n += 1
    if pending is not None:
        terminal = 1
        in_flight_at = pending[1]
        if n - 1 - pending[1] >= settle_window:
            unexplained += pending[0]
        else:
            in_flight = pending[0]
    return {
        "n": n,
        "total": sum(deltas),
        "clean_n": len(clean),
        "clean_sum": sum(clean),
        "clean_slope": (sum(clean) / len(clean)) if clean else None,
        "shift_pairs": pairs,
        "pair_policy": pair_policy,
        "displaced": displaced,
        "unexplained": unexplained,
        "in_flight": in_flight,
        "in_flight_at": in_flight_at,
        "unpaired_repayment": unpaired,
        "unpaired_n": unpaired_n,
        "terminal_pending": terminal,
    }


def judge_final(fin, policy_pages: int) -> dict:
    """纯函数：终态对账（模块 docstring「final_ok」）。

    fin 键：stable（水位稳定）、exits（串口 killed 行计数 = 退出次数）、
    free_end / free_round1（末拍 / 第 1 轮采样后的 free）、plive_end /
    plive_pre_last / plive_round1（PROCESS_LIVE：末拍 / 末轮拉起前 / 轮 1 后）。
    fin=None 或缺水位 ⇒ ok=False（没采到即不可判，不得当通过）。
    """
    out = {
        "ok": False, "stable": None, "plive_ok": None, "delta": None,
        "lower": None, "upper": None, "exits": None, "reason": "终态对账未采样",
    }
    if not fin:
        return out
    exits = fin.get("exits")
    free_end = fin.get("free_end")
    free_round1 = fin.get("free_round1")
    if exits is None or free_end is None or free_round1 is None:
        out["reason"] = "终态对账缺水位或退出次数（轮 1 或末拍无采样）"
        return out
    lower = -(policy_pages * exits) - JITTER_TOTAL_PAGES
    upper = JITTER_TOTAL_PAGES
    delta = free_end - free_round1
    stable = bool(fin.get("stable"))
    pe = fin.get("plive_end")
    pp = fin.get("plive_pre_last")
    p1 = fin.get("plive_round1")
    # 「回到拉起前的值」= 末拍等于末轮拉起前；两点「同构」的前提再由
    # 「等于轮 1 后」机检——死 Process 对象跨轮累积时两者都会破。
    plive_ok = pe is not None and pe == pp and pe == p1
    reasons = []
    if not stable:
        reasons.append("水位未稳定（末拍序列见 final.samples）")
    if not plive_ok:
        reasons.append(
            f"PROCESS_LIVE 未回到拉起前的值（末 {pe} / 末轮拉起前 {pp} / 轮 1 后 {p1}）"
        )
    if not (lower <= delta <= upper):
        reasons.append(f"末水位 − 第 1 轮后水位 = {delta:+d} 不在 [{lower:+d}, {upper:+d}]")
    out.update(ok=not reasons, stable=stable, plive_ok=plive_ok, delta=delta,
               lower=lower, upper=upper, exits=exits,
               reason="；".join(reasons) if reasons else "通过")
    return out


def judge(series, drain, params) -> dict:
    """纯函数判读：逐轮 Δfree 序列 → 桶 + 判据 + 裁决（self-test 与真跑共用）。

    入参：series = 计账轮 Δfree（下标 0 = 轮 1，冷拉起——只报不判）；drain =
    排空轮 Δfree；params 键：policy_pages（每次退出按政策不回收的页数）、
    settle_window（结算窗）、rounds（请求的计账轮数）、nomem_total、free_base
    （基线 free）、free_last（末轮采样 free）、final（终态对账字典，见
    judge_final；None = 没采到）、decompose_fn（缺省 decompose；self-test
    注入破坏版以证明恒等式会咬）。

    三条恒等式落机判——任一不过 ⇒ verdict=ERROR、exit_code=3，不写 PASS 也
    不写 FAIL（判读自身不可信时其结论一概不作数）。轮 1 不进分解，但作为
    独立桶 round1_cold / 独立条目入账，三条都覆盖全序列：
      ① 水位恒等式：free_last − free_base == Σ(全部轮的 Δ)
         （逐轮 Δ 是链式差分，恒等于两端水位差；被破坏 = 序列与水位出自
         不同的采样链，或轮次被静默丢弃/重复）。
      ② 桶恒等式：round1_cold + clean_sum + pair_policy + unexplained +
         in_flight + unpaired_repayment == Σ(全部轮的 Δ)
         （每个 Δ 恰进一个桶，且判读桶全部取自「计账轮续接排空轮」的同一
         次分解；被破坏 = 桶的来源混装——旧版一半桶取自仅计账段的分解、
         一半取自合并分解）。
      ③ 条目恒等式：轮1条目(0/1) + clean_n + 2×shift_pairs + displaced +
         unpaired_n + terminal_pending == 全部轮数
         （轮 1 一条、干净轮一条、时移对两条、顶替/无配对/终态挂起各一条）。
    """
    policy = params["policy_pages"]
    window = params["settle_window"]
    drain = list(drain)
    steady = list(series[1:])
    merged = steady + drain
    dec_fn = params.get("decompose_fn") or decompose
    dec = dec_fn(merged, policy, window)
    errors = []
    total = sum(series) + sum(drain)
    water = params["free_last"] - params["free_base"]
    if water != total:
        errors.append(
            f"水位恒等式不过：free_last − free_base = {water:+d} ≠ ΣΔ = {total:+d}"
        )
    round1 = series[0] if series else 0
    buckets = (round1 + dec["clean_sum"] + dec["pair_policy"] + dec["unexplained"]
               + dec["in_flight"] + dec["unpaired_repayment"])
    if buckets != total:
        errors.append(
            f"桶恒等式不过：Σ桶（含轮 1）= {buckets:+d} ≠ ΣΔ = {total:+d}"
        )
    entries = ((1 if series else 0) + dec["clean_n"] + 2 * dec["shift_pairs"]
               + dec["displaced"] + dec["unpaired_n"] + dec["terminal_pending"])
    if entries != len(series) + len(drain):
        errors.append(
            f"条目恒等式不过：Σ条目（含轮 1）= {entries} ≠ 轮数 {len(series) + len(drain)}"
        )
    fin = judge_final(params.get("final"), policy)
    slope_lo = -(policy * dec["clean_n"] + JITTER_TOTAL_PAGES)
    crit = {
        "rounds_all": len(series) == params["rounds"],
        "nomem_zero": params["nomem_total"] == 0,
        # 斜率 = 干净轮之和的总量预算（日志「干净轮均值」即 clean_sum/clean_n，
        # 与此同口径）。
        "slope_ok": (
            dec["clean_n"] > 0
            and slope_lo <= dec["clean_sum"] <= JITTER_TOTAL_PAGES
        ),
        # 真泄漏守卫：未解释净额按全程总量，不按轮均摊。
        "unexplained_ok": dec["unexplained"] >= -JITTER_TOTAL_PAGES,
        "final_ok": fin["ok"],
        # 排空轮数 < 结算窗 ⇒ 末 (window − len(drain)) 轮的欠账没机会被还。
        "undecidable": len(drain) < window,
        "undecidable_rounds": max(0, window - len(drain)),
        "policy_pages": policy,
        "settle_window": window,
        "clean_tol": CLEAN_TOL,
        "jitter_total_pages": JITTER_TOTAL_PAGES,
        "clean_n": dec["clean_n"],
        "clean_sum": dec["clean_sum"],
        "clean_slope": dec["clean_slope"],
        "slope_budget": [slope_lo, JITTER_TOTAL_PAGES],
        "shift_pairs": dec["shift_pairs"],
        "pair_policy": dec["pair_policy"],
        "displaced": dec["displaced"],
        "unpaired_n": dec["unpaired_n"],
        "terminal_pending": dec["terminal_pending"],
        "unexplained": dec["unexplained"],
        "in_flight": dec["in_flight"],
        "in_flight_at": dec["in_flight_at"],
        "unpaired_repayment": dec["unpaired_repayment"],
        "round1_cold": series[0] if series else None,   # 只报不判：轮 1 冷拉占用
        "final": fin,
    }
    notices = []
    if crit["undecidable"]:
        tail = crit["undecidable_rounds"]
        notices.append(
            f"排空 {len(drain)} 轮 < 结算窗 {window}：末 {tail} 轮不可判定"
            f"（该段挂起欠账 {dec['in_flight']:+d}"
            + ("——verdict 不得为 PASS）" if dec["in_flight"] != 0 else "，本次无挂起欠账）")
        )
    elif dec["in_flight"] != 0:
        notices.append(
            f"在途欠账 {dec['in_flight']:+d}（结算窗内，采样边界）——由终态对账裁定"
        )
    if dec["unpaired_repayment"] != 0:
        notices.append(f"无配对大额归还 {dec['unpaired_repayment']:+d}（来历不明，只报）")
    if errors:
        verdict, code = "ERROR", EXIT_ERROR
    elif not all(crit[k] for k in PASS_CRITERIA):
        verdict, code = "FAIL", EXIT_FAIL
    elif crit["undecidable"] and dec["in_flight"] != 0:
        verdict, code = "UNDECIDABLE", EXIT_UNDECIDABLE
    else:
        verdict, code = "PASS", EXIT_PASS
    return {"verdict": verdict, "exit_code": code, "criteria": crit,
            "decompose": dec, "errors": errors, "notices": notices}


def failed_criteria(crit: dict) -> list[str]:
    """没过的 PASS 判据键（按 PASS_CRITERIA 次序）——「判据未过」清单与自检共用。"""
    return [k for k in PASS_CRITERIA if not crit.get(k, False)]


def _sha256(path: Path) -> str:
    import hashlib
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


# 构建身份戳（kernel/build.rs git_ident：HEAD 固定前 12 位 [-dirty]——
# 2026-12-14 起；历史内核为 describe 形 v<ver>[-beta.N]-<n>-g<hash>[-dirty]，
# 双形兼容读）与 banner 线形（kernel/src/main.rs：`BerryOS boot <ver>
# (<ident> rustc<ver> dbg|rel)`）。banner 正则须钉住身份戳后的 ` rustc`
# 分隔：串口逐段落地，只认到前 N 位 hex 就交付会把半截哈希当整枚身份戳
# （交叉核对假红）。
# 旧内核可从全文查找带版本前缀的 describe 串；新短哈希只认结构化字段。
_LEGACY_IDENT = r"v[0-9]+\.[0-9]+\.[0-9]+(?:-beta\.[1-9][0-9]*)?-[0-9]+-g[0-9a-f]{7,}"
_IDENT_CORE = rf"(?:{_LEGACY_IDENT}|[0-9a-f]{{12}})(?:-dirty)?"
RE_KERNEL_IDENT = re.compile(_IDENT_CORE)
RE_BANNER_IDENT = re.compile(
    rf"BerryOS boot [0-9]+\.[0-9]+\.[0-9]+(?:-beta\.[1-9][0-9]*)? \(({_IDENT_CORE}) rustc"
)
# 版本页像（kernel/src/sysver.rs `SYSVER_IMAGE`）的头：魔数 REVB（u32 LE）加头版本 1；
# 头 20 字节，第 20 字节起是 NUL 结尾的 git 标识。2026-12-01 起标识在内核里定宽
# 存放，banner 线形不再成串落在 ELF 里（` (` 与 ` rustc` 之间没有标识字节），
# 这一处是结构化来源里最不歧义的。
RE_SYSVER_HEAD = re.compile(rb"REVB\x01\x00")
SYSVER_IDENT_OFF = 20


def _kernel_git_ident(path: Path) -> str:
    """内核 ELF 里的构建身份戳（新形 = HEAD 固定前 12 位 hex，形如
    7cd366b65983[-dirty]；历史形 = v0.2.0-1854-gc6ecd952[-dirty]，含 beta
    预发布 describe 形——双形兼容读）。

    次序：banner 线形里那枚（2026-12-01 前的内核成串落着它，就是开机要打出来的
    那一枚）→ 版本页像里那枚（魔数加头版本在席、第 20 字节起整枚匹配；开机横幅
    与它同源，内核自检 `test_sysver` 钉）→ 全文末枚；都没有记 <not-found>
    （交叉核对据此响）。
    """
    # 正则是文本态（与串口侧 `banner_ident` 共用一份）——ELF 字节先按 ASCII
    # 解码，非 ASCII 字节替换掉：身份戳与 banner 线形本身是纯 ASCII，替换
    # 不伤匹配。
    raw = path.read_bytes()
    data = raw.decode("ascii", "replace")
    m = RE_BANNER_IDENT.search(data)
    if m is not None:
        return m.group(1)
    for m in RE_SYSVER_HEAD.finditer(raw):
        s = raw[m.start() + SYSVER_IDENT_OFF:m.start() + SYSVER_IDENT_OFF + 128]
        s = s.split(b"\x00", 1)[0].decode("ascii", "replace")
        if RE_KERNEL_IDENT.fullmatch(s):
            return s
    ms = re.findall(rf"{_LEGACY_IDENT}(?:-dirty)?", data)
    return ms[-1] if ms else "<not-found>"


def banner_ident(text: str) -> str | None:
    """纯函数：串口文本里内核 banner 的构建身份戳（缺席 None）。

    子串匹配不用行锚——banner 行首常被并发打印粘上别进程的字符（实抓
    「1BerryOS boot …」）；只认 banner 线形，`eco: VER ok` 行不算。
    """
    m = RE_BANNER_IDENT.search(text)
    return m.group(1) if m else None


# mkimage v1 manifest 的 FAT 路径 → 本地源文件（新鲜度对拍四件）。
def _image_inputs(kernel: Path) -> dict[str, Path]:
    return {
        "/EFI/BOOT/BOOTAA64.EFI": BOOT_EFI,
        "/HELLO.TXT": BOOT_HELLO,
        "/KERNEL.ELF": kernel,
        "/INITRD.BIN": ROOTFS,
    }


def manifest_sha256(text: str, entry: str) -> str | None:
    """纯函数：manifest 文本里某条目的 sha256（缺条目 None）——实现见
    `tools/imgledger.py`（账本线形解析的单源）。"""
    return IMGLEDGER.manifest_sha256(text, entry)


def manifest_mismatches(text: str, inputs: dict[str, Path]) -> list[str]:
    """manifest 逐条目对拍现场文件 sha256 → 不符/缺条目清单（空 = 新鲜）。

    只读文件算哈希，不写 manifest；manifest 缺条目即不符——对不上、缺
    件、缺席一律当陈旧（fail closed），没有「略过」。
    """
    bad = []
    for entry, path in inputs.items():
        want = manifest_sha256(text, entry)
        if want is None:
            bad.append(f"{entry}: manifest 无条目")
            continue
        if not path.exists():
            bad.append(f"{entry}: 源文件缺席 {path}")
            continue
        have = _sha256(path)
        if want != have:
            bad.append(f"{entry}: manifest {want[:12]}… != 现场 {have[:12]}…")
    return bad


def image_mismatches(image: Path, text: str, entries) -> list[str]:
    """镜像内容对账：镜像内各件的实际字节 sha256 对账本条目 → 不符清单
    （空 = 账本确实描述这份镜像）。读不出内容也算不符（fail closed）。
    实现见 `tools/imgledger.py`——tools/image-fresh.sh 走同一判定。"""
    return IMGLEDGER.image_mismatches(image, text, tuple(entries))


def _bake_image(kernel: Path, inputs: dict[str, Path]) -> dict:
    """烤私有镜像（manifest 走私有名）——返回溯源信息；烘焙缺件即 GateError。"""
    for p in (kernel, ROOTFS, BOOT_EFI, BOOT_HELLO, MKIMAGE):
        if not p.exists():
            raise GateError(f"烘焙缺件：{p}")
    OWN_IMAGE.parent.mkdir(parents=True, exist_ok=True)
    tmp = OWN_IMAGE.with_suffix(".img.tmp")
    cmd = [
        str(MKIMAGE), str(tmp),
        "--efi", str(BOOT_EFI),
        "--hello", str(BOOT_HELLO),
        "--kernel", str(kernel),
        "--initrd", str(ROOTFS),
        "--size-mib", "96",
        "--manifest-name", OWN_MANIFEST_NAME,
    ]
    log(f"烤私有镜像：{shlex.join(cmd)}")
    r = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True)
    if r.returncode != 0:
        hint = ""
        if "manifest-name" in (r.stdout + r.stderr):
            hint = (
                "——mkimage 二进制疑陈旧（不认 --manifest-name）：先重编 "
                "tools/mkimage（just image 会重编）"
            )
        raise GateError(f"mkimage 失败{hint}：{r.stdout}\n{r.stderr}")
    return _land_image(tmp, inputs)


def _land_image(tmp: Path, inputs: dict[str, Path], image: Path = OWN_IMAGE) -> dict:
    """烤件落地：tmp 换名到最终名、烤后对拍——返回溯源信息。

    烤后对拍有两面：账本对现场源文件（产链与源不一致即红），镜像内容对
    账本（mkimage 先写镜像 tmp 后写账本——烤制被杀在「账本已写、换名未
    落」之间时盘上是旧镜像配新账本，复用前的 ledger_backs 在内容面认得
    出；落地这一刻同样核一遍，产链自己写坏的件不当场放行）。
    """
    mf = image.parent / OWN_MANIFEST_NAME
    os.replace(tmp, image)
    if not mf.exists():
        raise GateError(
            f"烤后未见私有 manifest：{mf}（mkimage 未按 --manifest-name 落盘）"
        )
    text = mf.read_text(encoding="utf-8")
    bad = manifest_mismatches(text, inputs)
    if bad:
        raise GateError(f"烤后 manifest 对拍不符（产链与源不一致）：{bad}")
    bad = image_mismatches(image, text, inputs)
    if bad:
        raise GateError(f"烤后镜像内容对账不符（镜像内的件不是账本记的件）：{bad}")
    log(f"私有镜像已烤：{image}（manifest {mf.name} 四件 sha256 对拍通过）")
    return {
        "path": image, "source": "现烤私有件（manifest 对拍通过）",
        "manifest": mf,
        "kernel_sha256": manifest_sha256(text, "/KERNEL.ELF"),
    }


def ledger_for(image: Path) -> Path | None:
    """纯函数：该镜像的候选账本路径（镜像名不在 IMAGE_LEDGERS 里即 None）——
    只按镜像名查表；候选账本是否确实描述这份镜像由 ledger_backs 裁。"""
    name = IMAGE_LEDGERS.get(image.name)
    return None if name is None else image.parent / name


def ledger_backs(
    image: Path, ledger: Path, inputs: dict[str, Path]
) -> tuple[str, dict | None]:
    """账本能否为这份镜像背书 → (不背书的原因, 背书时的溯源信息)。

    三面全过才背书，任一不过即不背书（fail closed）：镜像在场且账本可读；
    账本逐条目对拍现场四件（账本新鲜）；镜像内四件的实际字节逐条目对账
    本（账本确实描述这份镜像）。第三面对所有账本名一视同仁——账本不带
    镜像自身的哈希，旧镜像配新账本的半截状态、同目录别的烤盘重写了账本，
    在前一面看都是「四件全符」；mtime 不参与任何一面。
    """
    if not image.is_file():
        return f"镜像缺席 {image}", None
    try:
        text = ledger.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as e:
        return f"账本缺席或不可读（{ledger}）：{e}", None
    bad = manifest_mismatches(text, inputs)
    if bad:
        return f"账本 {ledger.name} 对拍不符：{bad}", None
    bad = image_mismatches(image, text, inputs)
    if bad:
        return f"账本 {ledger.name} 不是这份镜像的账本（镜像内容与账本不符）：{bad}", None
    return "", {"path": image, "manifest": ledger,
                "kernel_sha256": manifest_sha256(text, "/KERNEL.ELF")}


def ensure_image(
    force: bool, kernel: Path, image: Path | None = None, *,
    own: Path = OWN_IMAGE, bake: Callable[[Path, dict[str, Path]], dict] | None = None,
    inputs: dict[str, Path] | None = None,
) -> dict:
    """定下将靴的镜像并核溯源；返回 {path, source, manifest, kernel_sha256}。

    新鲜度只认 manifest——mtime 不代表内容（曾放行身份戳落后两提交的内核
    进终验收）。四件（EFI/HELLO/KERNEL/INITRD）sha256 逐项对拍现场重算值。
    - 私有件：账本不背书（账本不符 / 缺席 / 镜像内容与账本不符）即重烤；
    - --image：只认有候选账本的镜像名（ledger_for），且账本为它背书
      （ledger_backs）才靴；镜像名没有候选账本、镜像缺席、账本不符或缺
      账本一律改烤并改靴私有件——溯源无从对拍的镜像不靴。
    own / inputs / bake 是自检注入点（真跑取默认：私有件路径、四件源文件、
    _bake_image）。
    """
    bake = bake or _bake_image
    if inputs is None:
        inputs = _image_inputs(kernel)
    if image is not None and not force:
        ledger = ledger_for(image)
        if ledger is None:
            owners = "、".join(f"{k}（配 {v}）" for k, v in IMAGE_LEDGERS.items())
            warn(f"--image 镜像名没有候选账本：{image}——有候选账本的镜像名只有 "
                 f"{owners}；同目录别的 manifest 是别人的账本，对拍通过也不说明"
                 "这份镜像新鲜——改烤并改靴私有件")
        else:
            why, info = ledger_backs(image, ledger, inputs)
            if info is not None:
                log(f"镜像溯源对拍通过（--image）：{image}"
                    f"（manifest {ledger.name} 四件一致，镜像内容对账通过）")
                return {**info, "source": f"--image（manifest {ledger.name} 对拍通过）"}
            warn(f"--image 镜像溯源不成立，改烤并改靴私有件：{image}；{why}")
    if not force and own.exists():
        why, info = ledger_backs(own, own.parent / OWN_MANIFEST_NAME, inputs)
        if info is not None:
            log(f"镜像新鲜（私有件，manifest 对拍）：{own}")
            return {**info, "source": "私有件复用（manifest 对拍通过）"}
        log(f"私有镜像不可复用（{why}）——重烤")
    elif not force:
        log(f"私有镜像缺席（{own}）——现烤")
    return bake(kernel, inputs)


# =====================================================================
# QEMU 生命周期
# =====================================================================

def stop_qemu(proc, fh, qmp) -> None:
    quit_sent = False
    if qmp is not None:
        try:
            qmp.quit()
            quit_sent = True
        except Exception:
            pass
    if proc is not None:
        if not quit_sent and proc.poll() is None:
            proc.terminate()
        try:
            proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            warn("QMP quit 后 15s 未退 → SIGTERM")
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                warn("SIGTERM 后 10s 仍未退 → SIGKILL（只杀自己钉的 PID）")
                proc.kill()
                proc.wait(timeout=10)
    if fh is not None:
        fh.close()
    _LIVE["proc"] = None
    time.sleep(3)  # 盘刷尾纪律


# —— 信号与起机 ——
# 活 QEMU 登记面：信号处理器据此先停 QEMU。QEMU 以 start_new_session=True 起
# （脱离本进程组，终端的 SIGHUP 够不着它）——不处理信号，本进程被 SIGTERM
# 即留孤儿。
_LIVE: dict = {"proc": None}


def _stop_live_qemu() -> None:
    proc = _LIVE.get("proc")
    if proc is not None and proc.poll() is None:
        try:
            proc.terminate()
        except Exception:  # noqa: BLE001 —— 收尾路径尽力而为
            pass


def _on_signal(signum, _frame) -> None:
    """先停 QEMU，再以 GateInterrupted 展开栈——finally 得以跑收尾。"""
    warn(f"收到信号 {signum}——先停 QEMU 再退出")
    _stop_live_qemu()
    raise GateInterrupted(signum)


def install_signal_handlers() -> None:
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        try:
            signal.signal(sig, _on_signal)
        except (ValueError, OSError, AttributeError):
            pass   # 非主线程 / 平台无此信号——装不上不拦流程


def _spawn_qemu(cmd: list[str], fh, pid_file: Path):
    """起 QEMU 并登记；PID 落 pid_file。

    起机窗内屏蔽终止信号：信号若落在 Popen 返回与登记之间，处理器无从
    知道这个 QEMU，它就成了孤儿。屏蔽后信号挂起到登记完再送达。
    """
    blocked = {signal.SIGINT, signal.SIGTERM, signal.SIGHUP}
    masked = False
    try:
        old = signal.pthread_sigmask(signal.SIG_BLOCK, blocked)
        masked = True
    except (ValueError, OSError, AttributeError):
        pass   # 非主线程 / 平台不支持：不屏蔽，照常起机
    try:
        proc = subprocess.Popen(
            cmd, stdin=subprocess.DEVNULL, stdout=fh,
            stderr=subprocess.STDOUT, start_new_session=True,
        )
        _LIVE["proc"] = proc
        pid_file.write_text(f"{proc.pid}\n", encoding="ascii")
    finally:
        if masked:
            signal.pthread_sigmask(signal.SIG_SETMASK, old)
    log(f"QEMU 已起：PID {proc.pid}（{pid_file.name}）")
    return proc


def _require_qemu_alive(proc, logw, phase: str) -> None:
    """QEMU 已退即带串口尾抛出——根因停在第一现场，不被后续 QMP EOF 或
    gdb 连接失败盖掉。"""
    rc = proc.poll()
    if rc is not None:
        logw.poll()
        raise GateError(f"{phase}: QEMU 已退出 rc={rc}；串口尾：{logw.text[-2000:]!r}")


def _require_guest_alive(logw, phase: str) -> None:
    """客机串口里见了 KERNEL PANIC 即带 panic 段抛出。内核 panic 之后 QEMU 进程还活着
    （-no-reboot，客机停在停机循环），只判进程存活会对着一台死客机继续点：2026-12-05
    实抓第 18 轮 panic，up 行缺席、首帧行缺席、下一轮 it 行缺席三段告警报的是同一具尸体，
    白等五分钟才判红。"""
    logw.poll()
    if MARK_PANIC in logw.text:
        i = logw.text.index(MARK_PANIC)
        raise GateError(f"{phase}: 客机 KERNEL PANIC；panic 段：{logw.text[i:i + 600]!r}")


def read_plive(gdb: GdbRsp, addr: int) -> int:
    """process::PROCESS_LIVE（AtomicUsize，u64 LE）——活 Process 对象计数。"""
    return struct.unpack("<Q", gdb.read_mem(addr, 8))[0]


def settle_sample(gauge: FrameGauge, gdb: GdbRsp, plive_addr: int, proc, logw,
                  phase: str) -> tuple[dict, int, list, bool]:
    """连采到水位稳定：间隔不少于 FINAL_SETTLE_GAP 秒、连续 FINAL_SETTLE_NEED
    次 allocated 不变；至多 FINAL_SETTLE_MAX_SAMPLES 拍。

    返回 (末拍水位, 末拍 PROCESS_LIVE, 逐拍记录, 是否稳定)。轮 1 与终态
    对账共用本程序——终态对账比较「末水位 − 第 1 轮后水位」，两点同构的
    前提是两个实例同龄同沉淀；实例首帧后头十几秒还会长（堆/缓存），只等
    固定 3 秒的采样点与沉淀 10 秒的末拍不同构。
    """
    samples: list[dict] = []
    stable = False
    t_base = time.monotonic()
    t_prev = None
    fs: dict = {}
    fp = None
    for _ in range(FINAL_SETTLE_MAX_SAMPLES):
        if t_prev is not None:
            while time.monotonic() - t_prev < FINAL_SETTLE_GAP:
                _require_qemu_alive(proc, logw, phase)
                time.sleep(0.2)
        t0 = time.monotonic()
        fs = gauge.sample()
        fp = read_plive(gdb, plive_addr)
        # 间隔判据用未取整的原始时钟（取整后的差可能比 5 秒少 1 毫秒）。
        samples.append({"t": round(t0 - t_base, 3),
                        "gap_ok": t_prev is None or (t0 - t_prev) >= FINAL_SETTLE_GAP,
                        "alloc": fs["alloc"], "free": fs["free"], "plive": fp})
        log(f"{phase} 拍 {len(samples)}: alloc={fs['alloc']} "
            f"free={fs['free']} PROCESS_LIVE={fp}")
        t_prev = t0
        if len(samples) >= FINAL_SETTLE_NEED:
            last = samples[-FINAL_SETTLE_NEED:]
            if (all(x["gap_ok"] for x in last[1:])
                    and len({x["alloc"] for x in last}) == 1):
                stable = True
                break
    if not stable:
        warn(f"{phase} 水位 {FINAL_SETTLE_MAX_SAMPLES} 拍内未稳定——allocated 序列 "
             f"{[x['alloc'] for x in samples]}")
    return fs, fp, samples, stable


# =====================================================================
# —— 模式一：水位仪对拍（CLI -kernel 形，bsh free 真值 vs gdbstub）——
# =====================================================================

RE_FREE = re.compile(
    r"mem: total=(\d+)K reserved=(\d+)K alloc=(\d+)K free=(\d+)K committed=(\d+)K"
)


def gauge_probe(sock_path: Path, frames_addr: int) -> dict:
    """一次性独立探针（等待期观察面——不复用主连接）。"""
    g = GdbRsp(sock_path)
    try:
        return FrameGauge(g, frames_addr).sample()
    finally:
        g.close()


def run_calibrate(args) -> int:
    kernel = kernel_path()
    if not kernel.exists():
        raise GateError(f"内核缺席：{kernel}")
    frames_addr = frames_symbol_addr(kernel)
    log(f"FRAMES 符号地址：{frames_addr:#x}（{kernel.name}）")

    run_dir = Path(tempfile.mkdtemp(prefix="gate20-calib."))
    log(f"calib run 目录：{run_dir}")
    disk = run_dir / "calib.img"
    GUI8.create_data_disk(disk, with_smoke=False)   # 无哨兵无布局：CLI 形用
    serial_sock = run_dir / "ser.sock"
    gdb_sock = run_dir / "gdb.sock"
    log_path = run_dir / "serial.log"

    cmd = [
        args.qemu,
        "-machine", "virt",
        "-cpu", "cortex-a72",
        "-m", "256M",
        "-display", "none",
        "-monitor", "none",
        "-no-reboot",
        "-kernel", str(kernel),
        "-fw_cfg", f"name=opt/berry/rootfs0,file={ROOT / 'rootfs0.cpio'}",
        "-fw_cfg", f"name=opt/berry/rootfs1,file={ROOT / 'rootfs1.cpio'}",
        "-fw_cfg", "name=opt/berry/noktest,string=1",
        "-global", "virtio-mmio.force-legacy=false",
        "-drive", f"if=none,id=drv0,format=raw,file={disk},cache.writeback=off",
        "-device", "virtio-blk-device,drive=drv0",
        "-device", "virtio-tablet-device,id=tab0",
        "-chardev",
        f"socket,id=ser0,path={serial_sock},server=on,wait=off,"
        f"logfile={run_dir / 'serial.log'}",
        "-serial", "chardev:ser0",
        "-gdb", f"unix:{gdb_sock},server=on,wait=off",
    ]
    (run_dir / "cmd.txt").write_text(shlex.join(cmd) + "\n")
    fh = (run_dir / "qemu.log").open("wb")
    proc = _spawn_qemu(cmd, fh, run_dir / "qemu.pid")
    # 串口客户端（读流 + 喂命令）
    ser = None
    gdb = None
    samples = []
    calib_pass = False
    try:
        deadline = time.monotonic() + 10.0
        while time.monotonic() < deadline:
            try:
                ser = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                ser.connect(str(serial_sock))
                break
            except OSError:
                if ser:
                    ser.close()
                ser = None
                time.sleep(0.2)
        if ser is None:
            raise GateError("串口 unix sock 连接失败")
        ser.settimeout(1.0)
        stream = b""

        def ser_poll() -> str:
            nonlocal stream
            # 有界排水（≤8×64KB/次）：稳态矩阵洪流常不断流，无界 drain 会
            # 把等待环卡死在 recv 里（2026-11-23 calib3 实抓）。
            for _ in range(8):
                try:
                    c = ser.recv(65536)
                except socket.timeout:
                    break
                if not c:
                    break
                stream += c
            return stream.decode("utf-8", "replace")

        # 等 bsh> 首现（喂命令窗——按 bsh> 首现行号，非竞速）
        t0 = time.monotonic()
        last_probe = 0.0
        while time.monotonic() - t0 < args.boot_timeout:
            if proc.poll() is not None:
                raise GateError(f"calib: QEMU 提前退出 rc={proc.poll()}")
            txt = ser_poll()
            if "bsh>" in txt:
                log("calib: bsh> 首现——开始对拍采样")
                break
            now = time.monotonic()
            if now - last_probe >= 30.0:
                last_probe = now
                try:
                    g = gauge_probe(gdb_sock, frames_addr)
                    log(
                        f"calib: {int(now-t0)}s 等 bsh> …"
                        f"（gdb 活探针 total={g['total']} alloc={g['alloc']}"
                        f" free={g['free']}；串口尾：{txt[-160:]!r}）"
                    )
                except Exception as e:
                    log(f"calib: {int(now-t0)}s 等 bsh> …（gdb 探针失败 {e}；串口尾：{txt[-160:]!r}）")
            time.sleep(1.0)
        else:
            raise GateError("calib: boot 超时未见 bsh> 提示符")

        gdb = GdbRsp(gdb_sock)
        gauge = FrameGauge(gdb, frames_addr)
        mismatches = 0
        for i in range(args.calib_samples):
            ser.sendall(b"free\n")
            time.sleep(2.0)
            txt = ser_poll()
            # 取最后一条 mem: 行（洪流可能打散回显——rg 特征串口径）
            hits = RE_FREE.findall(txt)
            if not hits:
                warn(f"calib 拍 {i}: 未见 mem: 行（bsh 忙？）——续拍")
                time.sleep(3.0)
                continue
            tK, rK, aK, fK, cK = (int(x) for x in hits[-1])
            s = gauge.sample()
            exp = {
                "total": tK // 4, "reserved": rK // 4,
                "alloc": aK // 4, "free": fK // 4,
            }
            ok = all(s[k] == exp[k] for k in exp)
            samples.append({"i": i, "bsh": exp, "gdb": s, "match": ok})
            log(
                f"calib 拍 {i}: bsh(pages)={exp} gdb={s}"
                f" → {'MATCH' if ok else 'MISMATCH'}"
            )
            if not ok:
                mismatches += 1
                d = gauge.discover_offsets(exp["total"], exp["alloc"],
                                           exp["reserved"])
                warn(f"calib: 偏移自证搜索：{d}（现用 "
                     f"npages={OFF_NPAGES} alloc={OFF_ALLOC} "
                     f"reserved={OFF_RESERVED}）")
            time.sleep(6.0)

        ser_poll()
        (run_dir / "calib.json").write_text(
            json.dumps(
                {"frames_addr": hex(frames_addr), "samples": samples},
                ensure_ascii=False, indent=2,
            ),
            encoding="utf-8",
        )
        matched = sum(1 for s in samples if s["match"])
        verdict = "CALIB-PASS" if samples and matched == len(samples) else "CALIB-FAIL"
        calib_pass = verdict == "CALIB-PASS"
        log(f"{verdict}: {matched}/{len(samples)} 拍全等"
            f"（FRAMES@{frames_addr:#x}，偏移 npages/alloc/reserved="
            f"{OFF_NPAGES}/{OFF_ALLOC}/{OFF_RESERVED}）")
        return 0 if calib_pass else 1
    finally:
        if gdb is not None:
            gdb.close()
        if ser is not None:
            ser.close()
        stop_qemu(proc, fh, None)
        # 与 run_gate 同律：非 PASS 或异常默认保留（对拍失配的证据面）。
        keep = args.keep or os.environ.get("GATE20_KEEP") or not calib_pass
        if keep:
            log(f"artifacts 保留：{run_dir}（{'CALIB-PASS' if calib_pass else '未过或异常'}）")
        else:
            shutil.rmtree(run_dir, ignore_errors=True)


# =====================================================================
# —— 模式二：20 轮连点门（GUI EFI 形）——
# =====================================================================

def gate_qemu_argv(args, image: Path, disk: Path, run_dir: Path) -> list[str]:
    cmd = [
        args.qemu,
        "-machine", "virt",
        "-cpu", "cortex-a72",
        "-m", "256M",
        "-display", "none",
        "-monitor", "none",
        "-serial", f"file:{run_dir / 'boot-gate.log'}",
        "-no-reboot",
        "-drive", f"if=pflash,format=raw,readonly=on,file={args.code}",
        "-drive", f"if=pflash,format=raw,file={run_dir / 'vars-gate.fd'}",
        "-drive", f"if=none,file={image},format=raw,id=bb,snapshot=on",
        "-device", "qemu-xhci",
        "-device", "usb-storage,drive=bb",
        "-global", "virtio-mmio.force-legacy=false",
        "-drive", f"if=none,id=drv0,format=raw,file={disk},cache.writeback=off",
        "-device", "virtio-blk-device,drive=drv0",
        "-device", "virtio-tablet-device,id=tab0",
        "-device", "ramfb",
        "-fw_cfg", "name=opt/berry/display,string=800x600@60",
    ]
    if args.noktest:
        cmd += ["-fw_cfg", "name=opt/berry/noktest,string=1"]
    cmd += [
        "-qmp", f"unix:{run_dir / 'qmp-gate.sock'},server=on,wait=off",
        "-gdb", f"unix:{run_dir / 'gdb-gate.sock'},server=on,wait=off",
    ]
    return cmd


def _tool_identity() -> dict:
    """本脚本自身身份（result.json 的 tool 键）——跨版本比较时的判读出处。"""
    me = Path(__file__).resolve()
    return {"path": str(me), "sha256": _sha256(me), "version": TOOL_VERSION}


def _kernel_identity(kernel: Path, ident: str) -> dict:
    return {
        "path": str(kernel),
        "sha256": _sha256(kernel),
        # 内核内烘入的构建身份戳（BERRY_GIT_IDENT）——「跑在哪棵树上」的一手凭据
        "git_ident": ident,
        "mtime": time.ctime(kernel.stat().st_mtime),
    }


def _image_identity(info: dict) -> dict:
    return {
        "path": str(info["path"]), "source": info["source"],
        "manifest": str(info["manifest"]),
        "kernel_sha256": info["kernel_sha256"],
    }


def run_gate(args) -> int:
    kernel = kernel_path()
    frames_addr, frames_size = symbol_info(kernel, FRAMES_SYM_SUFFIX, suffix=True)
    plive_addr = symbol_info(kernel, PLIVE_SYM_NEEDLE, suffix=False)[0]
    elf_ident = _kernel_git_ident(kernel)
    log(
        f"FRAMES 符号地址：{frames_addr:#x}（st_size "
        f"{frames_size if frames_size is not None else '不可得'}）；"
        f"PROCESS_LIVE：{plive_addr:#x}；内核身份戳：{elf_ident}"
    )
    image_info = ensure_image(
        args.force_image, kernel, Path(args.image) if args.image else None
    )
    image = image_info["path"]

    run_dir = Path(args.work_dir) if args.work_dir else Path(
        tempfile.mkdtemp(prefix="gate20-run.")
    )
    run_dir.mkdir(parents=True, exist_ok=True)
    log(f"run 目录：{run_dir}")
    disk = run_dir / "layout.img"
    create_gate_disk(disk)

    cmd = gate_qemu_argv(args, image, disk, run_dir)
    (run_dir / "boot-gate.cmd.txt").write_text(shlex.join(cmd) + "\n")
    write_vars_store(run_dir / "vars-gate.fd")
    fh = (run_dir / "boot-gate.qemu.log").open("wb")
    log("QEMU 启动（TCG，serial→boot-gate.log）")
    proc = qmp = gdb = None
    result: dict = {
        "rounds_requested": args.rounds, "rounds": [], "verdict": "ERROR",
        "tool": _tool_identity(),
        "kernel": _kernel_identity(kernel, elf_ident),
        "kernel_path": str(kernel),
        "image": _image_identity(image_info),
    }
    try:
        proc = _spawn_qemu(cmd, fh, run_dir / "qemu.pid")
        logw = LogWatcher(run_dir / "boot-gate.log")

        # ---- boot 锚（桌面就绪：LAUNCH ok + route on + table subscribed）----
        logw.wait_until(proc, lambda t: MARK_ROOTFS in t, "ROOTFS handoff",
                        args.boot_timeout, "boot")
        # 溯源交叉核对：串口 banner 的构建身份戳须等于内核 ELF 里的那一枚
        # ——不等即被靴的不是 kernel_path() 那颗，后面的数一概不量。
        got_ident = banner_ident(logw.text)
        if got_ident is None:
            logw.wait_until(proc, lambda t: banner_ident(t) is not None,
                            "内核 banner 身份戳", args.boot_timeout, "boot")
            got_ident = banner_ident(logw.text)
        if got_ident != elf_ident:
            raise GateError(
                f"内核身份戳不符：串口 banner={got_ident} ≠ ELF={elf_ident}"
                f"（{kernel}）——被靴内核不是 kernel_path() 那颗"
            )
        log(f"内核身份戳交叉核对通过：{got_ident}")
        result["kernel"]["banner_ident"] = got_ident
        logw.wait_until(
            proc,
            lambda t: MARK_LAUNCH in t and MARK_ROUTE in t and MARK_TABLE in t,
            "LAUNCH ok + launcher: route on + table subscribed（桌面就绪锚）",
            args.boot_timeout, "boot",
        )
        # 输入武装（软门）
        deadline = time.monotonic() + 60.0
        while time.monotonic() < deadline:
            if logw.count(MARK_INPUT_ARMED) > 0:
                log("boot: launcher 输入已武装")
                break
            if proc.poll() is not None:
                raise GateError("boot: 等输入武装时 QEMU 退出")
            time.sleep(0.5)
        else:
            warn(f"60s 未见「{MARK_INPUT_ARMED}」——仍继续（点击等待窗兜底）")

        # 导航键位取启动器自报的 navgeom 行（与 LAUNCH ok 同一拍打出）。等不到、
        # 残缺或与 LAUNCH/FB 行的几何不一致即停门——猜坐标的代价是返回键漏击、
        # 门在第二回合以「it 行缺席」红掉，根因还埋着。
        logw.wait_until(
            proc, lambda t: parse_navgeom(t) is not None,
            "launcher: navgeom（导航键位自报）", args.boot_timeout, "boot",
        )
        w, h, bx, by = resolve_geometry(logw.text)
        cx, cy = cell_center(w, h, 0, 0)
        log(f"几何 {w}x{h} → APPDEMO 图标首击格 ({cx},{cy})；back ({bx},{by}) 取自 navgeom")

        qmp = QmpClient(run_dir / "qmp-gate.sock")
        gdb = GdbRsp(run_dir / "gdb-gate.sock")
        gauge = FrameGauge(gdb, frames_addr)

        # ---- 热身（不计账）：开一次、关一次，把这件活里「第一次做才发生」的一次性分配
        # 走在基线之前（见头注「热身」）。热身前后各量一拍水位，差值进 result。----
        warm_pre = gauge.sample()
        # 三样等待都按「比点之前多出一条」判，与轮循环同法——开机段若自带这类行，不算热身的。
        w_it0 = logw.count_re(RE_IT)
        w_ff0 = logw.count(MARK_FIRST_FRAME)
        w_bc0 = logw.count(MARK_BACK_CLOSING)
        qmp.click(cx, cy, w, h)
        logw.wait_until(proc, lambda t: len(RE_IT.findall(t)) > w_it0,
                        "热身：eco it 行", args.first_strike_timeout, "warmup")
        logw.wait_until(proc, lambda t: t.count(MARK_FIRST_FRAME) > w_ff0,
                        "热身：appdemo: first frame", args.click_timeout, "warmup")
        time.sleep(args.settle_seconds)
        qmp.click(bx, by, w, h)
        logw.wait_until(proc, lambda t: t.count(MARK_BACK_CLOSING) > w_bc0,
                        "热身：appdemo: back, closing", args.click_timeout, "warmup")
        if not warmup_closed(logw.text):
            raise GateError("热身没走通：应用起过、却没见到它自己关掉——停门；串口尾：{!r}".format(logw.text[-600:]))
        time.sleep(WARMUP_SETTLE_SECONDS)
        warm_post = gauge.sample()
        result["warmup"] = {"d_alloc": warm_post["alloc"] - warm_pre["alloc"]}
        log("热身完：一次性占用 {:+d} 页（热身前后水位差；正数 = 这件活首用才提交的内存，不计账）".format(
            result["warmup"]["d_alloc"]))

        # 基线样：先过结构不变量（符号 st_size / 同值域 / 字数式 / 定标值）
        # 再读数——漂移后的读数仍在「合理范围」内，范围检查拦不住。原始窗口
        # 先入 result：结构哨响时它就是现场证据。
        raw0 = gauge.raw_window()
        result["frames_raw_window_hex"] = raw0.hex()
        struct_info = check_gauge_structure(raw0, frames_size)
        base = parse_gauge_raw(raw0)
        plive_base = read_plive(gdb, plive_addr)
        log(
            f"水位仪在线（gdbstub@FRAMES {frames_addr:#x}）："
            f"total={base['total']} reserved={base['reserved']} "
            f"alloc={base['alloc']} free={base['free']}"
            f"；PROCESS_LIVE={plive_base}；结构不变量 {struct_info}"
        )
        result["baseline"] = base
        result["plive_base"] = plive_base
        result["gauge_structure"] = struct_info

        # ---- 轮循环 ----
        prev = base
        # 排空窗：计账 N 轮之后再用**同一机制**（回收再拉起）多跑
        # args.drain_rounds 轮。跨轮成对的欠账/还款可能悬在计账段尾——
        # 成因是采样相位（旧锚下某轮采样点落在新实例表面分配之前：该轮
        # 显 +463，下一轮显 −479；首帧锚之后应不再出现），不是旧表面滞留；
        # 窗过后仍未还的欠账才算未解释。没有它，门是否过红取决于末轮落在
        # 时移对的前半还是后半——那是采样相位不是被测物性质；而把「跑完
        # 没还」一律放行又会掩盖一次性真漏。排空窗把不可判定变可判定。
        total_rounds = args.rounds + max(0, args.drain_rounds)
        for i in range(1, total_rounds + 1):
            _require_qemu_alive(proc, logw, f"round {i}")
            _require_guest_alive(logw, f"round {i}")
            r: dict = {"round": i}
            if i > args.rounds:
                r["drain"] = True
            it0 = logw.count_re(RE_IT)
            up0 = logw.count(MARK_UP)
            ff0 = logw.count(MARK_FIRST_FRAME)
            nomem0 = logw.count(MARK_NOMEM)

            if i > 1:
                # 拉起前的 PROCESS_LIVE：终态对账要求末拍回到这个值。
                r["plive_pre"] = read_plive(gdb, plive_addr)
                qmp.click(bx, by, w, h)   # back：销窗不杀进程
                time.sleep(2.0)           # 销窗 RPC 往返 + 表广播沉淀
            else:
                r["plive_pre"] = plive_base

            qmp.click(cx, cy, w, h)       # 图标：首击 spawn / 再击回收再开
            try:
                logw.wait_until(
                    proc,
                    lambda t: len(RE_IT.findall(t)) > it0,
                    f"round {i}: eco it 行（spawn 活证）",
                    args.first_strike_timeout,
                    f"round {i}",
                )
            except GateError as e:
                # 重试梯动手前先判 QEMU：已退则原样抛出（带串口尾的根因），
                # 否则根因会被下一记 QMP 点击的「QMP EOF」盖掉。
                _require_qemu_alive(proc, logw, f"round {i}")
                _require_guest_alive(logw, f"round {i}")
                # 重试梯：返回键漏击、或开应用动画的覆盖态点击门把首击消费成收盖——
                # 再点一次返回键、再点一次图标。走梯即告警并落 result。不用主页键
                # 兜底：主页键是收起不销窗，收起后再点图标是暖启动、永不出新的 it 行。
                warn(
                    f"round {i}: 首击 {args.first_strike_timeout:.0f}s 未出 it"
                    f"——重试梯（back→icon）；首因：{str(e)[-200:]}"
                )
                qmp.click(bx, by, w, h)
                time.sleep(2.0)
                qmp.click(cx, cy, w, h)
                try:
                    logw.wait_until(
                        proc,
                        lambda t: len(RE_IT.findall(t)) > it0,
                        f"round {i}: 重试后 eco it 行",
                        RETRY_TIMEOUT,
                        f"round {i}",
                    )
                    r["retried"] = True
                except GateError as e2:
                    logw.poll()
                    r.update(status="FAIL-it",
                             detail=f"{str(e)[-300:]} | {str(e2)[-300:]}",
                             nomem_total=logw.count(MARK_NOMEM))
                    result["rounds"].append(r)
                    if r.get("drain"):
                        # 排空窗轮点击失败不算计账失败（输入投递死亡面）——
                        # 窗提前结束：排空轮数 < 结算窗即末段不可判定。
                        warn(f"排空轮 {i}: 点击未达——排空窗提前结束（末段不可判定）")
                    else:
                        log(f"round {i}: FAIL（it 行缺席）——停轮记录判读")
                    break
            r["it_lines"] = logw.count_re(RE_IT) - it0
            if r["it_lines"] >= 2:
                # 首击的 it 迟到 + 重试梯又拉了一次：本轮 Δ 含两次退出。
                warn(f"round {i}: 本轮出现 {r['it_lines']} 条 it 行——Δ 含多次退出，读判据时须打折")
            if i == 1:
                # 首击之后图标格改取启动器自报的 open zoom 起点格：图标格随用户比例与
                # 朝向变，常量算的只是 800×600 缺省排布。自报行缺席（旧镜像）保持首击格。
                icon = parse_icon_center(logw.text)
                if icon is not None and icon != (cx, cy):
                    log(f"图标格改取启动器自报 {icon}（首击用的常量格 ({cx},{cy})）")
                    cx, cy = icon

            try:
                logw.wait_until(
                    proc,
                    lambda t: t.count(MARK_UP) > up0,
                    f"round {i}: app APPDEMO up 自证",
                    args.click_timeout,
                    f"round {i}",
                )
                r["up"] = True
            except GateError as e:
                _require_qemu_alive(proc, logw, f"round {i}")
                _require_guest_alive(logw, f"round {i}")
                r["up"] = False
                warn(f"round {i}: up 行缺席（it 在而 up 缺——记录续跑）：{str(e)[-200:]}")

            # 采样锚：等该轮新实例的 first frame——表面 VMO 是 app 自建的，
            # 首帧之后才确定已分配。锚缺席仍采样但如实标记（本轮 Δ 的相位
            # 不可靠）。
            try:
                logw.wait_until(
                    proc,
                    lambda t: t.count(MARK_FIRST_FRAME) > ff0,
                    f"round {i}: appdemo: first frame（采样锚）",
                    args.click_timeout,
                    f"round {i}",
                )
                r["first_frame"] = True
            except GateError as e:
                _require_qemu_alive(proc, logw, f"round {i}")
                _require_guest_alive(logw, f"round {i}")
                r["first_frame"] = False
                warn(f"round {i}: 首帧行缺席——采样锚未立，本轮 Δ 相位不可靠：{str(e)[-200:]}")

            time.sleep(args.settle_seconds)   # 首帧后的固定沉淀：排水尾账落定
            if i == 1:
                # 轮 1 多走一遍与终态相同的稳定程序（多约 10 秒）：终态对账
                # 比较「末水位 − 第 1 轮后水位」，两点同构要靠同一沉淀程序。
                s, plive_now, settle1, stable1 = settle_sample(
                    gauge, gdb, plive_addr, proc, logw, "round 1 沉淀")
                r["settle_samples"] = len(settle1)
                r["settle_stable"] = stable1
            else:
                s = gauge.sample()
                plive_now = read_plive(gdb, plive_addr)
            r.update(
                status="OK",
                total=s["total"], reserved=s["reserved"],
                alloc=s["alloc"], free=s["free"],
                d_free=s["free"] - prev["free"],
                d_alloc=s["alloc"] - prev["alloc"],
                d_reserved=s["reserved"] - prev["reserved"],
                plive=plive_now,
                killed=logw.count(MARK_KILLED),
                recycle=logw.count(MARK_RECYCLE),
                nomem=logw.count(MARK_NOMEM) - nomem0,
            )
            prev = s
            result["rounds"].append(r)
            log(
                f"round {i:2d}{'/排空' if r.get('drain') else f'/{args.rounds}'}: OK free={s['free']} "
                f"Δfree={r['d_free']:+d} Δalloc={r['d_alloc']:+d}"
                f"（killed累计+{r['killed']} recycle累计+{r['recycle']} "
                f"nomem+{r['nomem']}；首帧={'有' if r.get('first_frame') else '缺'} "
                f"PROCESS_LIVE={r['plive']}）"
            )

        # ---- 终态对账采样：门末停在同一机制上多采几次 ----
        # 末轮实例不杀（回收路恒「回收再开」，没有不重拉的停止路）：末态与
        # 第 1 轮采样后同构——都恰有一个活实例、都经同一稳定程序。水位稳定
        # = 间隔不少于 FINAL_SETTLE_GAP 秒连续 FINAL_SETTLE_NEED 次
        # allocated 不变；killed/WMDEAD 行都先于内核排水，不能当排水完成
        # 信号，只认水位本身。
        _require_qemu_alive(proc, logw, "final")
        _require_guest_alive(logw, "final")
        logw.poll()
        exits = logw.count(MARK_KILLED)
        nomem_total = logw.count(MARK_NOMEM)
        fs, plive_end, final_samples, stable = settle_sample(
            gauge, gdb, plive_addr, proc, logw, "终态对账")
        final = {
            "stable": stable,
            "samples": final_samples,
            # 退出次数取串口 killed 行计数（观测值），不取轮数推算——首击迟到
            # 加重试梯的轮会含两次退出。
            "exits": exits,
            "exits_expected": max(
                0, sum(1 for r in result["rounds"] if r.get("status") == "OK") - 1
            ),
            "free_end": fs.get("free"),
            "alloc_end": fs.get("alloc"),
            "free_round1": result["rounds"][0].get("free") if result["rounds"] else None,
            "plive_end": plive_end,
            "plive_round1": result["rounds"][0].get("plive") if result["rounds"] else None,
            "plive_pre_last": result["rounds"][-1].get("plive_pre") if result["rounds"] else None,
            "plive_base": plive_base,
        }

        # ---- 判读（纯函数 judge；排空轮不进 rounds_all/nomem）----
        ok_rounds = [r for r in result["rounds"] if r.get("status") == "OK"]
        qemu_alive = proc.poll() is None
        series = [r["d_free"] for r in ok_rounds if "d_free" in r and not r.get("drain")]
        drain_series = [r["d_free"] for r in ok_rounds if "d_free" in r and r.get("drain")]
        params = {
            "policy_pages": args.policy_pages,
            "settle_window": SETTLE_WINDOW,
            "rounds": args.rounds,
            "nomem_total": nomem_total,
            "free_base": base["free"],
            "free_last": prev["free"],
            "final": final,
        }
        verdict_info = judge(series, drain_series, params)
        crit = verdict_info["criteria"]
        dec = verdict_info["decompose"]
        verdict = verdict_info["verdict"]
        for line in verdict_info["notices"] + verdict_info["errors"]:
            warn(line)
        retried = [r["round"] for r in result["rounds"] if r.get("retried")]
        if retried:
            warn(f"重试梯轮次：{retried}（首击未出 it——软失败告警，计入报告）")
        anchor_miss = [r["round"] for r in ok_rounds if not r.get("first_frame")]
        if anchor_miss:
            warn(f"采样锚缺席轮次：{anchor_miss}（首帧行未出——这些轮的 Δ 相位不可靠）")
        crit["retried_rounds"] = retried
        crit["anchor_miss_rounds"] = anchor_miss
        # 参考值（非判据）：轮 2 起逐轮均值含时移对，只为与旧读数对照。
        merged = series[1:] + drain_series
        ref_mean = (sum(merged) / len(merged)) if merged else None
        ref_max = max(merged) if merged else None
        ref_min = min(merged) if merged else None
        passed = len(series)
        # —— 判读要点（2026-11-24 仪器审计后）：轮 1 冷拉起只报不判；逐轮
        # Δ 的来龙去脉见 decompose 头注（时移对两种次序、政策可解释、
        # 未解释、在途、无配对归还），裁决见 judge 头注三条恒等式。
        summary = {
            "verdict": verdict,
            "tool": result["tool"],
            "kernel": result["kernel"],
            "kernel_path": str(kernel),
            "image": dict(result["image"], sha256=_sha256(image)),
            "params": {
                "rounds": args.rounds, "drain_rounds": args.drain_rounds,
                "policy_pages": args.policy_pages, "settle_window": SETTLE_WINDOW,
                "clean_tol": CLEAN_TOL,
                "jitter_total_pages": JITTER_TOTAL_PAGES,
                "settle_seconds": args.settle_seconds,
                "first_strike_timeout": args.first_strike_timeout,
                "click_timeout": args.click_timeout,
                "final_settle_gap": FINAL_SETTLE_GAP,
            },
            "criteria": crit,
            "decompose": dec,
            "final": final,
            "rounds_passed": passed,
            "rounds_requested": args.rounds,
            "drain_rounds_done": len(drain_series),
            "drain_rounds_requested": args.drain_rounds,
            "nomem_total": nomem_total,
            "qemu_alive_at_end": qemu_alive,
            "qemu_pid": proc.pid,
            "frames_addr": hex(frames_addr),
            "frames_sym_size": frames_size,
            "plive_addr": hex(plive_addr),
            "frames_raw_window_hex": raw0.hex(),
            "gauge_structure": struct_info,
            "warmup": result.get("warmup"),   # 热身前后水位差（d_alloc）；只打在日志里的话，事后对账读不到
            "gdb_stats": gdb.stats,
            "pages_series": [
                {"round": r["round"], "drain": bool(r.get("drain")),
                 "status": r.get("status"),
                 "free": r.get("free"),
                 "d_free": r.get("d_free"), "d_alloc": r.get("d_alloc"),
                 "d_reserved": r.get("d_reserved"),
                 "up": r.get("up"), "first_frame": r.get("first_frame"),
                 "retried": r.get("retried", False), "it_lines": r.get("it_lines"),
                 "settle_samples": r.get("settle_samples"),
                 "settle_stable": r.get("settle_stable"),
                 "plive_pre": r.get("plive_pre"), "plive": r.get("plive"),
                 "killed_cum": r.get("killed"), "recycle_cum": r.get("recycle"),
                 "nomem": r.get("nomem"), "detail": r.get("detail")}
                for r in result["rounds"]
            ],
            "ref_mean_delta_rounds2_plus": ref_mean,
            "ref_d_free_max": ref_max,
            "ref_d_free_min": ref_min,
            "prefix_leak_reference_pages": PREFIX_LEAK_PAGES,
            "log": str(run_dir / "boot-gate.log"),
            "run_dir": str(run_dir),
        }
        (run_dir / "result.json").write_text(
            json.dumps(summary, ensure_ascii=False, indent=2), encoding="utf-8"
        )
        result.update(summary)
        log("—— 判读 ——")
        log(f"过轮数：{passed}/{args.rounds}（期望 {args.rounds}/{args.rounds}）；"
            f"排空轮 {len(drain_series)}/{args.drain_rounds}")
        log(f"eco nomem 行：{nomem_total}（期望 0；非零 = 池仍枯——帧刀未根治面）")
        log(f"QEMU 终态存活：{qemu_alive}")
        if series:
            log(f"逐轮 Δfree（buddy 页）：{series}"
                + (f"；排空：{drain_series}" if drain_series else ""))
        if dec["clean_n"]:
            log(
                f"干净轮（判据口径）：{dec['clean_n']} 轮，和 {dec['clean_sum']:+d} 页，"
                f"均值 {dec['clean_slope']:+.2f} 页/轮；总量预算 "
                f"[{crit['slope_budget'][0]:+d}, {crit['slope_budget'][1]:+d}]"
                f"（政策 {args.policy_pages} 页/轮 × {dec['clean_n']} 轮"
                f" ± 抖动 {JITTER_TOTAL_PAGES}）"
            )
        log(
            f"判据各桶：时移对 {dec['shift_pairs']}（政策可解释 {dec['pair_policy']:+d}）"
            f" / 未解释 {dec['unexplained']:+d}（须 ≥ −{JITTER_TOTAL_PAGES}）"
            f" / 在途 {dec['in_flight']:+d} / 无配对归还 {dec['unpaired_repayment']:+d}"
            f" / 顶替 {dec['displaced']} 笔"
        )
        if crit["round1_cold"] is not None:
            log(f"轮 1 冷拉占用：{crit['round1_cold']:+d} 页（只报不判）")
        fin = crit["final"]
        if fin["delta"] is None:
            log(f"终态对账：{fin['reason']}")
        else:
            log(
                f"终态对账：末水位 − 第 1 轮后水位 = {fin['delta']:+d}"
                f"（期望 [{fin['lower']:+d}, {fin['upper']:+d}] = −政策 "
                f"{args.policy_pages} 页 × 退出 {fin['exits']} 次"
                f" ∓ 抖动 {JITTER_TOTAL_PAGES}）；水位稳定={fin['stable']}；"
                f"PROCESS_LIVE 末 {final['plive_end']} / 末轮拉起前 "
                f"{final['plive_pre_last']} / 轮 1 后 {final['plive_round1']}"
                f" / 基线 {plive_base}"
            )
            if not fin["ok"]:
                warn(f"终态对账未过：{fin['reason']}")
        if ref_mean is not None:
            log(f"参考（非判据）：轮 2 起逐轮均值 {ref_mean:+.2f} 页/轮"
                f"（含时移对）；极值 [{ref_min:+d}, {ref_max:+d}]")
        if verdict != "PASS":
            failed = failed_criteria(crit)
            warn(f"判据未过：{failed or '无（UNDECIDABLE 或 ERROR）'}")
        log(f"VERDICT: {verdict}  criteria={crit}")
        return verdict_info["exit_code"]
    finally:
        if gdb is not None:
            gdb.close()
        stop_qemu(proc, fh, qmp)
        verdict = result.get("verdict", "ERROR")
        rj = run_dir / "result.json"
        if not rj.exists():
            # 失败路径也落 result.json（已有的轮次 + 溯源）——判读证据。
            try:
                rj.write_text(
                    json.dumps(result, ensure_ascii=False, indent=2, default=str),
                    encoding="utf-8",
                )
            except OSError:
                pass
        # verdict 非 PASS 或异常：默认保留 run 目录（串口日志是判读证据）。
        keep = args.keep or os.environ.get("GATE20_KEEP") or verdict != "PASS"
        if keep:
            log(f"artifacts 保留：{run_dir}（verdict={verdict}）")
        else:
            shutil.rmtree(run_dir, ignore_errors=True)


# =====================================================================
# --self-test（零 QEMU 零 cargo：规则 16 §3 检测器自检律）
# =====================================================================

class _FakeSock:
    """假 socket：按序吐预置分片，吐尽后 recv 抛 socket.timeout。"""

    def __init__(self, chunks=()):
        self.chunks = list(chunks)
        self.sent: list[bytes] = []
        self.recv_calls = 0
        self.closed = False

    def recv(self, _n: int) -> bytes:
        self.recv_calls += 1
        if self.chunks:
            return self.chunks.pop(0)
        raise socket.timeout("timed out")

    def sendall(self, data: bytes) -> None:
        self.sent.append(bytes(data))

    def settimeout(self, _t: float) -> None:
        pass

    def close(self) -> None:
        self.closed = True


def _expect(cond: bool, label: str) -> None:
    """断言。label 写清「守住的性质被怎样破坏时它会红」——没写等于没防线。"""
    if not cond:
        raise GateError(f"自检 FAIL：{label}")


def _expect_error(label: str, fn, exc: type = GateError, needle: str = "") -> None:
    """负例：fn 必须抛 exc（消息含 needle）——不抛即检测器变哑。"""
    try:
        fn()
    except exc as e:
        if needle and needle not in str(e):
            raise GateError(f"自检 FAIL：{label}——报错不含「{needle}」：{e}") from None
        return
    except Exception as e:  # noqa: BLE001 —— 抛错类型不对也是坏样本未触发
        raise GateError(
            f"自检 FAIL：{label}——抛了 {type(e).__name__} 而非 {exc.__name__}：{e}"
        ) from None
    raise GateError(f"自检 FAIL：{label}——坏样本未触发")


def _mk_params(series, drain, policy=DEFAULT_POLICY_PAGES, exits=None, **over) -> dict:
    """矩阵夹具的判读参数：水位与序列自洽，末态取理想值（只差政策页）。"""
    free_base = 100000
    n_exits = len(series) + len(drain) - 1 if exits is None else exits
    free_round1 = free_base + series[0]
    params = {
        "policy_pages": policy, "settle_window": SETTLE_WINDOW,
        "rounds": len(series), "nomem_total": 0, "free_base": free_base,
        "free_last": free_base + sum(series) + sum(drain),
        "final": {
            "stable": True, "exits": n_exits,
            "free_end": free_round1 - policy * n_exits,
            "free_round1": free_round1,
            "plive_end": 16, "plive_pre_last": 16, "plive_round1": 16,
        },
    }
    params.update(over)
    return params


def _mk_frames_raw(npages=FRAMES_TOTAL_EXPECT, allocated=16804, reserved=12400,
                   bmap_words=None, sum_words=None, buddy_num_pages=None) -> bytes:
    """合成 FRAMES 窗口（按钉板布局逐字段填数；缺省取自洽值）。"""
    raw = bytearray(FRAMES_READ_LEN)
    bw = (npages + 63) // 64 if bmap_words is None else bmap_words
    sw = (bw + 63) // 64 if sum_words is None else sum_words
    struct.pack_into("<Q", raw, OFF_BUDDY_NUM_PAGES,
                     npages if buddy_num_pages is None else buddy_num_pages)
    struct.pack_into("<Q", raw, OFF_BMAP_WORDS, bw)
    struct.pack_into("<Q", raw, OFF_SUM_WORDS, sw)
    struct.pack_into("<Q", raw, OFF_ALLOC, allocated)
    struct.pack_into("<Q", raw, OFF_RESERVED, reserved)
    struct.pack_into("<Q", raw, OFF_BASE_PFN, 0x1000)
    struct.pack_into("<Q", raw, OFF_NPAGES, npages)
    return bytes(raw)


def run_self_test() -> int:
    """--self-test 入口：每组夹具正反两面；返回 0，任一失败抛 GateError。"""
    import tempfile

    def run(series, drain, policy=DEFAULT_POLICY_PAGES, **over):
        return judge(series, drain, _mk_params(series, drain, policy, **over))

    def crit_of(v, *keys):
        return tuple(v["criteria"][k] for k in keys)

    # 审计夹具的输入是「轮 2 起的 Δ 序列」；judge 的 series[0] 是轮 1（冷拉
    # 起只报不判）——各夹具统一前置一枚 R1 把审计序列原样送到判读段。
    R1 = [-924]

    # —— 1）判读矩阵：审计夹具 F1–F9（政策 8 = 页表帧未回收的旧内核）——
    v = run(R1 + [-200] + [-8] * 18, [], 8)
    _expect(crit_of(v, "unexplained", "in_flight", "shift_pairs", "clean_n") == (-200, 0, 0, 18),
            "F1：首笔 200 页欠账后有 18 个位置可还却没还——被归入在途或政策即真漏放行")
    _expect(v["verdict"] == "FAIL" and crit_of(v, "slope_ok", "unexplained_ok") == (True, False)
            and v["exit_code"] == EXIT_FAIL and failed_criteria(v["criteria"]) == ["unexplained_ok"],
            "F1：须只因未解释判红——slope_ok 同红即干净轮预算算错，verdict 非 FAIL 即判据没咬；"
            "失败清单恰为 unexplained_ok——清单另起一套漏了这一项即只看清单的读者见不到它")

    v = run(R1 + [-8] * 18 + [-200], [-8, -8], 8)
    _expect(crit_of(v, "in_flight", "unexplained", "undecidable") == (-200, 0, True)
            and v["verdict"] == "UNDECIDABLE" and v["exit_code"] == 4
            and any("不可判定" in n for n in v["notices"]),
            "F1b：排空 2 轮 < 结算窗 13，末段挂起 200 页欠账——判 PASS 即静默放行真漏，判 FAIL 即把没机会还的账冤判")
    v = run(R1 + [-8] * 18 + [-200], [-8] * 13, 8)
    _expect(crit_of(v, "unexplained", "in_flight") == (-200, 0) and v["verdict"] == "FAIL",
            "F1b（排空 13）：欠账后恰有 13 个位置仍没还——结算窗口径差一格（数中间隔轮）即又变在途")

    v = run(R1 + [-480, 240] + [-8] * 18, [], 8)
    _expect(crit_of(v, "pair_policy", "unexplained", "shift_pairs") == (-16, -224, 1)
            and v["verdict"] == "FAIL",
            "F2：欠 480 只还 240——整对放行即「拿对冲掩盖真漏」")
    v = run(R1 + [-8] * 18 + [-479], [463], 8)
    _expect(crit_of(v, "shift_pairs", "pair_policy", "unexplained", "in_flight") == (1, -16, 0, 0)
            and v["verdict"] == "PASS",
            "F3：排空第 1 轮还回的欠账须配上对——仍计未解释或在途即排空窗没起作用")

    v = run(R1 + [-8] * 18 + [-479], [-8, -8], 8)
    _expect(crit_of(v, "in_flight", "clean_n") == (-479, 20)
            and v["verdict"] == "UNDECIDABLE",
            "F4：排空 2 轮时末笔欠账不可判定——旧版在这里给 PASS（不可判定却判过）")
    v = run(R1 + [-8] * 18 + [-479], [-8] * 12, 8)
    _expect(crit_of(v, "in_flight", "unexplained") == (-479, 0) and v["verdict"] == "UNDECIDABLE",
            "F4b（排空 12）：欠账后 12 个位置 < 结算窗 13——须在途且不可判定")
    v = run(R1 + [-8] * 18 + [-479], [-8] * 13, 8)
    _expect(crit_of(v, "unexplained", "in_flight") == (-479, 0) and v["verdict"] == "FAIL",
            "F4b（排空 13）：欠账后有 13 个位置仍没还——须判未解释，仍给 UNDECIDABLE 即窗口口径偏大")

    v = run(R1 + [-8] * 9 + [463] + [-8] * 9, [], 8)
    _expect(crit_of(v, "unpaired_repayment", "unexplained", "shift_pairs", "clean_n") == (463, 0, 0, 18)
            and v["verdict"] == "PASS",
            "F5：其后没有紧跟欠账的大额归还 = 无配对归还，只报——当泄漏即误红，拿去对冲未解释即误绿")

    v = run(R1 + [-8] * 18 + [-9], [], 8)
    _expect(crit_of(v, "clean_n", "clean_sum", "slope_ok") == (19, -153, True)
            and v["verdict"] == "PASS",
            "F6：稳态里单个 -9 须过——均值硬界 [-8, 0] 会把它判红（-8.05）")
    v = run(R1 + [0] * 18 + [1], [], 8)
    _expect(crit_of(v, "clean_n", "clean_sum", "slope_ok") == (19, 1, True) and v["verdict"] == "PASS",
            "F6b（政策 8）：归零后的单个 +1 须过")
    v = run(R1 + [0] * 18 + [1], [], 0)
    _expect(crit_of(v, "clean_n", "clean_sum", "slope_ok") == (19, 1, True) and v["verdict"] == "PASS",
            "F6b（政策 0）：干净轮带须对称（±CLEAN_TOL）——+1 被当大额归还即带宽不对称")

    v = run([-924] + [-8] * 18, [], 8)
    _expect(crit_of(v, "round1_cold", "clean_n", "clean_sum") == (-924, 18, -144)
            and v["verdict"] == "PASS" and "boot_batch_unreturned" not in v["criteria"],
            "F7：轮 1 冷拉占用只报不判——进了桶即干净轮和被冷拉足迹吞掉（-1068）")

    v = run(R1 + [-480, -479, 463] + [-8] * 15, [], 8)
    _expect(crit_of(v, "displaced", "unexplained", "shift_pairs") == (1, -480, 1)
            and v["verdict"] == "FAIL",
            "F8：被新欠顶替的旧欠账须计未解释——丢了即桶恒等式破（会转 ERROR），算成在途即放行")
    v = run(R1 + [-480, 240, 223] + [-8] * 15, [], 8)
    _expect(crit_of(v, "unexplained", "unpaired_repayment", "shift_pairs") == (-224, 223, 1)
            and v["verdict"] == "FAIL",
            "F9：一欠分两还——第二笔还无人可配即无配对归还（模型限制如实报），净欠 224 仍须判红")

    v = run(R1 + [-8] * 8 + [463, -479] + [-8] * 8, [], 8)
    _expect(crit_of(v, "shift_pairs", "pair_policy", "unpaired_repayment", "unexplained") == (1, -16, 0, 0)
            and v["verdict"] == "PASS",
            "F10（贷先）：先出现的大额归还紧跟其后的欠账须视为同一对——不认贷先即拆成无配对归还 + 在途欠账")
    v = run(R1 + [-8] * 8 + [463, -8, -479] + [-8] * 7, [-8] * 13, 8)
    _expect(crit_of(v, "shift_pairs", "unpaired_repayment", "unexplained") == (0, 463, -479)
            and v["verdict"] == "FAIL",
            "F10b：归还与欠账中间隔着干净轮不算一对——放宽即给「拿无关欠账对冲」开口子")

    v = run(R1 + [-37] + [-8] * 18, [], 8)
    _expect(crit_of(v, "unexplained") == (-37,) and v["verdict"] == "FAIL",
            "F11：一次性 37 页真漏——按轮均摊（-1.95/轮 ≥ -2）会放行，按全程总量须红")
    v = run(R1 + [-13] + [-8] * 18, [], 8)
    _expect(crit_of(v, "unexplained") == (-13,) and v["verdict"] == "FAIL",
            "F11b：一次性 13 页真漏须红")
    v = run(R1 + [-10] + [-8] * 18, [], 8)
    _expect(crit_of(v, "unexplained", "clean_n") == (0, 19) and v["verdict"] == "PASS",
            "F11c：单轮 -10 恰在干净轮带下界（政策 8 + 容差 2）须算干净轮——带边差一格即把正常轮误判成欠账")
    v = run(R1 + [-11] + [-8] * 18, [], 8)
    _expect(crit_of(v, "unexplained") == (-11,) and v["verdict"] == "FAIL",
            "F11d：单轮 -11 出带且无人还须判未解释并红——出带欠账被并进干净轮即真漏放行")

    v = run(R1 + [0] * 9 + [-5] + [0] * 9, [0] * 13, 0)
    _expect(crit_of(v, "unexplained") == (-5,) and v["verdict"] == "FAIL",
            "F12（政策 0）：5 页欠账没还须红")
    v = run(R1 + [0] * 9 + [-3] + [0] * 9, [0] * 13, 0)
    _expect(crit_of(v, "unexplained") == (-3,) and v["verdict"] == "PASS",
            "F12b（政策 0）：3 页欠账在容差内须过")
    v = run(R1 + [0] * 9 + [-4] + [0] * 9, [0] * 13, 0)
    _expect(crit_of(v, "unexplained") == (-4,) and v["verdict"] == "PASS",
            "F12c（政策 0）：未解释总量恰 4 页（容差下界）须过——越界一侧吞了边界即容差口径错")
    v = run(R1 + [-1] * 19, [], 0)
    _expect(crit_of(v, "clean_sum", "slope_ok") == (-19, False) and v["verdict"] == "FAIL"
            and v["exit_code"] == EXIT_FAIL and failed_criteria(v["criteria"]) == ["slope_ok"],
            "F13（政策 0）：每轮净失 1 页的总和须红——逐轮都在干净轮带内，只看单轮即漏；"
            "失败清单恰为 slope_ok——清单漏了这一项即斜率判红只在 criteria 字典里可见")
    v = run(R1 + [-9] * 20, [], 8)
    _expect(crit_of(v, "clean_sum", "slope_ok") == (-180, False) and v["verdict"] == "FAIL",
            "F14：-9×20（和 -180 < 预算下界 -164）须红")
    v = run(R1 + [-8, -9] * 10, [], 8)
    _expect(crit_of(v, "clean_sum", "slope_ok") == (-170, False) and v["verdict"] == "FAIL",
            "F14b：隔轮 -9（和 -170 < 预算下界 -164）须红")
    v = run(R1 + [-8] * 18, [-8] * 12 + [-479] + [-8] * 7, 8)
    _expect(crit_of(v, "in_flight", "undecidable") == (-479, False) and v["verdict"] == "PASS"
            and any("在途欠账" in n for n in v["notices"]),
            "F15：排空窗尾部新欠（其后不足 13 个位置）= 在途、不算不可判定——判 UNDECIDABLE 即排空窗白跑；"
            "此处放行靠终态对账兜底")
    v = judge([], [], {"policy_pages": 0, "settle_window": SETTLE_WINDOW, "rounds": 3,
                       "nomem_total": 0, "free_base": 100, "free_last": 100, "final": None})
    _expect(v["verdict"] == "FAIL" and v["criteria"]["round1_cold"] is None
            and v["criteria"]["clean_n"] == 0 and v["errors"] == [],
            "空序列：一轮都没采到须判 FAIL 而非崩溃或 PASS——轮 1 冷拉占用为 None、恒等式在空序列上自然成立")

    # 判据咬合：rounds_all 与 nomem_zero 在上面各夹具里恒真（_mk_params 写死
    # rounds=len(series)、nomem_total=0）——各补一条只差这一面的坏样本，
    # 失败清单须恰为该项（其余四项为真、恒等式不破）。
    ok_s, ok_d = R1 + [0] * 19, [0] * 13
    _expect(run(ok_s, ok_d, 0)["verdict"] == "PASS",
            "判据咬合对照：基线序列不动 rounds / nomem 须 PASS——下面两条若红在别处即夹具自身不干净")
    v = run(ok_s, ok_d, 0, nomem_total=1)
    _expect(v["verdict"] == "FAIL" and v["exit_code"] == EXIT_FAIL and v["errors"] == []
            and failed_criteria(v["criteria"]) == ["nomem_zero"],
            "判据咬合（nomem_zero）：串口出现 1 条 nomem 行须恰只因 nomem_zero 判红"
            "——判据写成恒真（如 >= 0）即池仍枯照过")
    for want in (len(ok_s) + 1, len(ok_s) - 1):
        v = run(ok_s, ok_d, 0, rounds=want)
        _expect(v["verdict"] == "FAIL" and v["exit_code"] == EXIT_FAIL and v["errors"] == []
                and failed_criteria(v["criteria"]) == ["rounds_all"],
                f"判据咬合（rounds_all）：实采 {len(ok_s)} 轮而请求 {want} 轮须恰只因 rounds_all 判红"
                "——判据改哑即漏一轮照过，放宽成不等式即「恰满请求轮数」的口径失守")
    log("self-test: 判读矩阵 通过（审计夹具 F1–F9 + 贷先/均摊/总量预算补充，各带坏样本；"
        "五项 PASS 判据的失败清单咬合）")

    # —— 2）终态对账正负例 ——
    s20 = R1 + [-8] * 20
    base = _mk_params(s20, [], 8)
    v = judge(s20, [], base)
    fin = v["criteria"]["final"]
    _expect(v["verdict"] == "PASS" and fin["delta"] == -160 and fin["lower"] == -164
            and fin["upper"] == 4 and v["errors"] == [],
            "终态正例：末态比第 1 轮后恰差政策页 8×20=160——预算算错（多乘少乘退出次数）即正例误红")

    def with_final(**over):
        p = {**base, "final": {**base["final"], **over}}
        return judge(s20, [], p)["criteria"]["final"]

    f = with_final(free_end=base["final"]["free_end"] - 4)
    _expect(f["ok"] and f["delta"] == -164, "终态下界：差 -164（= 下界）须仍过——越界一侧吞了边界即口径错")
    f = with_final(free_end=base["final"]["free_end"] - 5)
    _expect(not f["ok"] and "不在" in f["reason"],
            "终态负例：比第 1 轮后多漏 5 页（差 -165）——仍过即终态对账变哑")
    f = with_final(free_end=base["final"]["free_round1"] + 4)
    _expect(f["ok"] and f["delta"] == 4, "终态上界：差 +4（= 上界）须仍过")
    f = with_final(free_end=base["final"]["free_round1"] + 5)
    _expect(not f["ok"] and "不在" in f["reason"],
            "终态负例：末水位比第 1 轮后高出 5 页——两点不同构（末实例没在或大额旧账被还）须红")
    f = with_final(stable=False)
    _expect(not f["ok"] and "未稳定" in f["reason"],
            "终态负例：水位未稳定即排水未完——当稳定即采到了半截尾账")
    f = with_final(plive_end=17)
    _expect(not f["ok"] and "PROCESS_LIVE" in f["reason"],
            "终态负例：末拍 PROCESS_LIVE 高于末轮拉起前——末次回收的死 Process 没排掉")
    f = with_final(plive_end=17, plive_pre_last=17)
    _expect(not f["ok"],
            "终态负例：死 Process 跨轮累积（末与末轮拉起前同涨到 17、轮 1 后是 16）——只比末轮拉起前会放行")
    f = judge_final(None, 8)
    _expect(not f["ok"], "终态负例：没采到末态——当通过即静默 PASS")
    p0 = _mk_params([0] * 20, [], 0)
    v = judge([0] * 20, [], {**p0, "final": {**p0["final"], "free_end": p0["final"]["free_round1"] - 1}})
    _expect(v["verdict"] == "PASS", "终态正例（政策 0）：轮 2 的一次性 1 页（来源未定）须落在 ±4 容差内")
    v = judge([0] * 20, [], {**p0, "final": {**p0["final"], "free_end": p0["final"]["free_round1"] - 5}})
    _expect(v["verdict"] == "FAIL" and v["exit_code"] == EXIT_FAIL and v["errors"] == []
            and failed_criteria(v["criteria"]) == ["final_ok"],
            "终态负例（政策 0）：末态多漏 5 页须红——失败清单恰为 final_ok（判据咬合）："
            "清单漏了这一项即终态对账判红只在 criteria 字典里可见")
    log("self-test: 终态对账 通过（正例 / 下上界 / 多漏 / 高出 / 未稳定 / PROCESS_LIVE 两面 / 未采样）")

    # —— 3）三条恒等式被故意破坏 ⇒ ERROR ——
    v = judge(s20, [], {**base, "free_last": base["free_last"] + 1})
    _expect(v["verdict"] == "ERROR" and v["exit_code"] == 3
            and any("水位恒等式" in e for e in v["errors"]),
            "恒等式①负例：末轮水位与逐轮 Δ 之和多 1（序列与水位出自不同采样链 / 轮次被静默丢重）——仍给 PASS 或 FAIL 即恒等式没落机判")

    def drop_in_flight(d, pol, win):
        return {**decompose(d, pol, win), "in_flight": 0}

    v = judge(R1 + [-8] * 18 + [-200], [-8, -8],
              {**_mk_params(R1 + [-8] * 18 + [-200], [-8, -8], 8), "decompose_fn": drop_in_flight})
    _expect(v["verdict"] == "ERROR" and any("桶恒等式" in e for e in v["errors"]),
            "恒等式②负例：分解把在途桶清零（模拟桶来源混装/漏桶）——Σ桶 ≠ ΣΔ 须判 ERROR")

    def miscount(d, pol, win):
        return {**decompose(d, pol, win), "clean_n": decompose(d, pol, win)["clean_n"] + 1}

    v = judge(s20, [], {**base, "decompose_fn": miscount})
    _expect(v["verdict"] == "ERROR" and any("条目恒等式" in e for e in v["errors"]),
            "恒等式③负例：干净轮多数一轮——条目数 ≠ 轮数须判 ERROR")
    log("self-test: 三恒等式 通过（水位/桶/条目各被故意破坏一次，均判 ERROR 退出码 3）")

    # —— 4）采样器协议（假 socket；零真连接）——
    data = bytes(range(8))
    hexdata = data.hex().encode("ascii")
    batch = b"+" + rsp_packet(b"T05thread:01;") + b"+" + rsp_packet(hexdata)

    def exchange_on(sock, wait):
        """跑一次协议步；传输面异常转成带哨位的自检失败（不让它裸抛）。"""
        try:
            return rsp_exchange(sock, "m1000,8", time.monotonic() + wait)
        except GdbTransportError as e:
            raise GateError(f"采样器回归哨：首拍没拿到应答（{e}）") from None

    sock = _FakeSock([batch])
    got = exchange_on(sock, 0.05)
    _expect(got == hexdata and sock.recv_calls == 1 and sock.sent[-1] == b"+",
            "采样器回归哨：停包与应答同批到达须第一拍即得应答（recv 恰一次）——"
            "旧解析丢停包时清空其后字节，会再 recv 直到超时")
    sock = _FakeSock([batch[:5], batch[5:17], batch[17:]])
    got = exchange_on(sock, 0.5)
    _expect(got == hexdata and sock.recv_calls == 3,
            "采样器分片：停包与应答跨三片到达仍须拼出完整应答——半包被当整包或被丢即错")
    sock = _FakeSock([b"+" + rsp_packet(b"T05thread:01;")])
    _expect_error("只有停包没有应答", lambda: rsp_exchange(sock, "m1000,8", time.monotonic() + 0.05),
                  GdbTransportError, "超时")
    sock = _FakeSock([b"$abcd#00"])
    _expect_error("校验和错", lambda: rsp_exchange(sock, "m1000,8", time.monotonic() + 0.5),
                  RspProtocolError, "校验和")
    sock = _FakeSock([b""])
    _expect_error("对端 EOF", lambda: rsp_exchange(sock, "m1000,8", time.monotonic() + 0.5),
                  GdbTransportError, "EOF")

    made: list = []

    def good_sock():
        s = _FakeSock([batch, b"+"])
        made.append(s)
        return s

    def bad_sock():
        s = _FakeSock([])            # recv 恒超时
        made.append(s)
        return s

    g = GdbRsp("/nonexistent", timeout=0.05, sock_factory=good_sock)
    got = g.read_mem(0x1000, 8)
    s0 = made[0]
    _expect(got == data and s0.sent[0] == rsp_packet(b"m1000,8")
            and s0.sent[1:] == [b"+", b"$c#63"] and s0.closed and g.sock is None
            and g.stats["reads"] == 1 and g.stats["retries"] == 0,
            "read_mem 协议步：m 包 → ack → c 包 → 关连接，一拍一连接——少发 c 即 VM 停住，"
            "不关即退回持久连接老路")
    made.clear()
    seq = [bad_sock, good_sock]
    g = GdbRsp("/nonexistent", timeout=0.05,
               sock_factory=lambda: seq[len(made)]())
    w0 = WARN_TOTAL
    got = g.read_mem(0x1000, 8)
    _expect(got == data and len(made) == 2 and g.stats["retries"] == 1 and WARN_TOTAL == w0 + 1,
            "重连重试：首连超时须告警一次并重连成功——不告警即「零 gdb 告警」判据失去回归面")
    made.clear()
    g = GdbRsp("/nonexistent", timeout=0.05, sock_factory=bad_sock)
    w0 = WARN_TOTAL
    _expect_error("两连皆超时", lambda: g.read_mem(0x1000, 8), GateError, "两次")
    _expect(len(made) == 2 and WARN_TOTAL == w0 + 1,
            "两连皆超时：恰告警一次、恰连两次——无限重连即把超时路径请回来")
    e_sock = _FakeSock([b"+" + rsp_packet(b"E14")])
    made.clear()

    def e_factory():
        made.append(e_sock)
        return e_sock

    g = GdbRsp("/nonexistent", timeout=0.05, sock_factory=e_factory)
    _expect_error("gdb 拒读（E 应答）", lambda: g.read_mem(0x1000, 8), GateError, "被拒")
    _expect(len(made) == 1, "E 应答是确定性拒绝：不得重连重试（重试只会再拒一次并白等）")
    log("self-test: 采样器协议 通过（回归哨 / 分片 / 仅停包 / 校验和 / EOF / 一拍一连接 / "
        "重连告警 / 拒读不重试；上方两条「WARN: gdb 读」来自重连夹具，属预期）")

    # —— 5）水位仪结构不变量与偏移搜索 ——
    raw = _mk_frames_raw()
    info = check_gauge_structure(raw, 0x78)
    # 正负例里的 65536 / 65535 写字面值、不引用 FRAMES_TOTAL_EXPECT：与常量互为复式记账——改了一处没改另一处，这里红。
    _expect(info["npages"] == 65536 and info["bmap_words"] == 1024 and info["sum_words"] == 16,
            "结构正例：自洽窗口须过并把字数式报出——正例都过不了即钉板值写错")
    _expect(parse_gauge_raw(raw)["free"] == 65536 - 12400 - 16804,
            "结构正例：free = total − reserved − allocated")
    _expect_error("st_size 漂移", lambda: check_gauge_structure(raw, 0x88), GateError, "st_size")
    _expect_error("st_size 不可得", lambda: check_gauge_structure(raw, None), GateError, "st_size")
    _expect_error("buddy.num_pages 与 npages 不同值",
                  lambda: check_gauge_structure(_mk_frames_raw(buddy_num_pages=65534), 0x78),
                  GateError, "num_pages")
    _expect_error("total 非定标值",
                  lambda: check_gauge_structure(_mk_frames_raw(npages=65535), 0x78),
                  GateError, "定标值")
    _expect_error("bmap_words 漂移",
                  lambda: check_gauge_structure(_mk_frames_raw(bmap_words=512), 0x78),
                  GateError, "bmap_words")
    _expect_error("sum_words 漂移",
                  lambda: check_gauge_structure(_mk_frames_raw(sum_words=32), 0x78),
                  GateError, "sum_words")
    _expect_error("窗口长度漂移", lambda: check_gauge_structure(raw + bytes(8), 0x78),
                  GateError, "窗口")
    shifted = bytes(16) + raw[:FRAMES_READ_LEN - 16]
    _expect_error("布局整体后移 16 字节（审计漂移场景）",
                  lambda: check_gauge_structure(shifted, 0x78), GateError, "num_pages")
    drifted = parse_gauge_raw(shifted)
    _expect((drifted["total"], drifted["alloc"], drifted["reserved"]) == (12400, 1024, 16),
            "漂移场景复现：后移后的读数仍过范围检查（12400/1024/16）——不复现即上面那条坏样本失效")
    found = search_offsets(raw, 65536, 16804, 12400)
    _expect(found.get("npages") == OFF_NPAGES and found.get("buddy_num_pages") == OFF_BUDDY_NUM_PAGES
            and found.get("alloc") == OFF_ALLOC and found.get("reserved") == OFF_RESERVED,
            "偏移搜索：npages 须落在 FrameAllocator 段——升序先撞 buddy.num_pages@0x40 即回错偏移")
    found = search_offsets(_mk_frames_raw(npages=65535), 65536, 16804, 12400)
    _expect("npages" not in found,
            "偏移搜索：FrameAllocator.npages 与真值不符时不得回落到 buddy.num_pages 冒充")
    log("self-test: 水位仪结构不变量 通过（st_size / 同值域 / 字数式 / 定标值 / 窗长 / 漂移场景 / 偏移搜索）")

    # —— 6）溯源纯函数：nm 线形 / manifest / banner ——
    nm_text = (
        "ffffff804017c988 0000000000000078 b _RNvNtCs6yOzuFKRd4k_12berry_kernel2mm6FRAMES\n"
        "ffffff804017ca18 0000000000000008 b "
        "_RNvNtCs6yOzuFKRd4k_12berry_kernel7process12PROCESS_LIVE.llvm.12615970236897202935\n"
    )
    _expect(parse_nm_symbols(nm_text, FRAMES_SYM_SUFFIX, suffix=True) == (0xffffff804017c988, 0x78),
            "nm -S 线形：地址与 st_size 须成对取出——size 列读错即结构哨失效")
    _expect(parse_nm_symbols(nm_text, PLIVE_SYM_NEEDLE, suffix=False) == (0xffffff804017ca18, 8),
            "nm -S 线形：带 .llvm.<hash> 后缀的符号须按子串命中——行尾匹配即找不到 PROCESS_LIVE")
    _expect_error("nm 无此符号",
                  lambda: parse_nm_symbols(nm_text, "2mm6NOPE", suffix=True), GateError, "NOPE")
    _expect(parse_nm_symbols(
        "ffffff804017c988 b _RNvNtCs6yOzuFKRd4k_12berry_kernel2mm6FRAMES\n",
        FRAMES_SYM_SUFFIX, suffix=True) == (0xffffff804017c988, None),
        "nm 无 size 列时 st_size 记 None——填 0 或假值会让结构哨被假尺寸骗过")

    tmp = Path(tempfile.mkdtemp(prefix="gate20-selftest."))
    try:
        k = tmp / "k.elf"
        k.write_bytes(b"kernel-bytes")
        rd = tmp / "initrd.bin"
        rd.write_bytes(b"initrd-bytes")
        inputs = {"/KERNEL.ELF": k, "/INITRD.BIN": rd}

        def mf_line(entry: str, path: Path) -> str:
            return (f"item path={entry:<24} sha256={_sha256(path)} "
                    f"size={path.stat().st_size:012} rollback_index={0:020} "
                    f"platform_revision={1:010}\n")

        good = ("berryos-manifest v1 format_frozen=2026-11-10 entries=02\n"
                + mf_line("/KERNEL.ELF", k) + mf_line("/INITRD.BIN", rd)
                + "key_hash=none\n")
        _expect(manifest_sha256(good, "/KERNEL.ELF") == _sha256(k),
                "manifest 解析：path 列右补空格到 24 列——整词切分读不到 sha256 即解析失效")
        _expect(manifest_sha256(good, "/KERNELA.ELF") is None,
                "manifest 解析：缺条目须回 None——回空串会在比较后误判「有值」")
        _expect(manifest_mismatches(good, inputs) == [], "manifest 对拍正例：全符须回空清单")
        bad = manifest_mismatches(good, {**inputs, "/KERNELA.ELF": k})
        _expect(len(bad) == 1 and "无条目" in bad[0],
                "manifest 对拍负例：缺条目须判不符——略过缺条目即陈旧镜像放行")
        rd.write_bytes(b"initrd-bytes-changed")
        bad = manifest_mismatches(good, inputs)
        _expect(len(bad) == 1 and "/INITRD.BIN" in bad[0],
                "manifest 对拍负例：源文件变更须判不符——mtime 判据退役后这是唯一的新鲜度面")
        rd.write_bytes(b"initrd-bytes")
        k.write_bytes(b"kernel-bytes-changed")
        bad = manifest_mismatches(good, inputs)
        _expect(len(bad) == 1 and "/KERNEL.ELF" in bad[0],
                "manifest 对拍负例：内核源文件变更须判不符——内核腿被略过即同一身份戳的"
                "旧内核照靴、结果记到新内核名下")
        k.write_bytes(b"kernel-bytes")
        rd.unlink()
        bad = manifest_mismatches(good, inputs)
        _expect(len(bad) == 1 and "/INITRD.BIN" in bad[0] and "源文件缺席" in bad[0],
                "manifest 对拍负例：源文件缺席须判不符——缺席当略过即现场件丢了照靴旧镜像")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    ident = "v0.2.0-1854-gc6ecd952-dirty"
    _expect(banner_ident(f"BERRYBOOT ok\n1BerryOS boot 0.2.0 ({ident} rustc1.97.0 dbg)\nKVA ok\n") == ident,
            "banner 身份戳：行首被并发打印粘了字符仍须取到——用行锚即漏")
    _expect(banner_ident(f"eco: VER ok {ident} lvl 1\n") is None,
            "banner 身份戳：只有 eco VER 行不算 banner——冒领即交叉核对形同虚设")
    _expect(banner_ident(f"BerryOS boot 0.2.0 ({ident[:-3]}") is None,
            "banner 身份戳：哈希只落地一半不得交付——半截哈希当整枚身份戳即交叉核对假红")
    _expect(banner_ident(f"BerryOS boot 0.2.0 ({ident}") is None,
            "banner 身份戳：身份戳后还没见到 ` rustc` 分隔不得交付——串口逐段落地时的竞态窗")
    # ELF 字节路径（真机面入口 `_kernel_git_ident`）：此前自检只盖了文本态的
    # `banner_ident`，字节态入口首跑真机即 TypeError（文本正则喂了 bytes）。
    tmp = Path(tempfile.mkdtemp(prefix="gate20-selftest-ident-"))
    try:
        elf = tmp / "KERNEL.ELF"
        elf.write_bytes(b"\x7fELF\x02\x01\x01\x00" + b"\x00" * 64
                        + f"BerryOS boot 0.2.0 ({ident} rustc1.97.0 dbg)\n".encode()
                        + b"\xff\xfe\x00v0.2.0-1800-g0000000\x00")
        _expect(_kernel_git_ident(elf) == ident,
                "ELF 身份戳：banner 线形在场须取 banner 那枚——开机打出来的才是被靴身份")
        elf.write_bytes(b"\x00\xff\xfe" + b"v0.2.0-1700-g1111111\x00v0.2.0-1800-g2222222-dirty\x00")
        _expect(_kernel_git_ident(elf) == "v0.2.0-1800-g2222222-dirty",
                "ELF 身份戳：banner 线形缺席取全文末枚——取首枚即陈旧串当身份")
        # 标识定宽存放（2026-12-01）后的内核：banner 线形不成串，版本页像在席——须取页像那枚，
        # 不能落到全文末枚（这里故意在页像后面放一枚不同的身份戳当诱饵）。
        page = b"REVB\x01\x00" + b"\x00" * 14 + ident.encode() + b"\x00" + b"1.97.0\x00" + b"\x00" * 32
        elf.write_bytes(b"\x7fELF\x02\x01\x01\x00" + b"\x00" * 64 + page
                        + b"v0.2.0-1700-g3333333-dirty\x00")
        _expect(_kernel_git_ident(elf) == ident,
                "ELF 身份戳：banner 线形缺席、版本页像在席须取页像那枚——标识定宽后只剩它是结构化来源")
        # 页像在席但标识残缺（页像之后另有诱饵）：不认残缺的，退到全文末枚。
        page_bad = b"REVB\x01\x00" + b"\x00" * 14 + b"v0.2.0-1854-gc6e\x00" + b"\x00" * 32
        elf.write_bytes(b"\x7fELF\x02\x01\x01\x00" + page_bad + b"v0.2.0-1800-g4444444\x00")
        _expect(_kernel_git_ident(elf) == "v0.2.0-1800-g4444444",
                "ELF 身份戳：页像里的残缺标识不认——退到全文末枚")
        # tag 升版之后 git describe 的形（版本段不钉死）：页像与 banner 两条路都取得到。
        ident3 = "v0.3.0-12-g1a2b3c4d"
        page3 = b"REVB\x01\x00" + b"\x00" * 14 + ident3.encode() + b"\x00" + b"1.99.0\x00" + b"\x00" * 32
        elf.write_bytes(b"\x7fELF\x02\x01\x01\x00" + page3)
        _expect(_kernel_git_ident(elf) == ident3,
                "ELF 身份戳：版本段不钉死——升版后的 v0.3.0 形在页像里照取")
        elf.write_bytes(b"\x7fELF\x02\x01\x01\x00" + b"\x00" * 64
                        + f"BerryOS boot 0.3.0 ({ident3} rustc1.99.0 dbg)\n".encode())
        _expect(_kernel_git_ident(elf) == ident3,
                "ELF 身份戳：版本段不钉死——升版后的形在老内核的 banner 线形里照取")
        elf.write_bytes(b"\x7fELF no ident here \xff\xfe")
        _expect(_kernel_git_ident(elf) == "<not-found>",
                "ELF 身份戳：都没有须记 <not-found>——交叉核对据此响")
        # 2026-12-14 新形（构建标识只锚 HEAD 固定前 12 位）：banner/页像两路
        # 都须取到；11 位半截哈希不得交付；beta 预发布 banner 版本段照取
        # （0.2.1-beta.5 起）；历史 beta describe 形页像兼容读（Beta 5 期
        # 真盘内核的实形——tag 在席与缺席两盘曾因此互斥，新形消解）。
        ident12 = "7cd366b65983"
        elf.write_bytes(b"\x7fELF unrelated 000000000000 hash=" + b"abcdef01" * 5)
        _expect(_kernel_git_ident(elf) == "<not-found>",
                "ELF 身份戳：裸十六进制串须有版本页像或 banner 上下文")
        _expect(banner_ident(f"BerryOS boot 0.2.1-beta.5 ({ident12} rustc1.97.0 dbg)\n") == ident12,
                "banner 身份戳新形：beta 预发布版本段 + 裸 12 位 hex 须取到")
        _expect(banner_ident(f"BerryOS boot 0.2.1 ({ident12}-dirty rustc1.97.0 rel)\n") == f"{ident12}-dirty",
                "banner 身份戳新形：-dirty 尾须整取")
        _expect(banner_ident(f"BerryOS boot 0.2.1 ({ident12[:-1]} rustc1.97.0 dbg)\n") is None,
                "banner 身份戳新形：11 位半截哈希不得交付——半截当整枚即交叉核对假红")
        page12 = b"REVB\x01\x00" + b"\x00" * 14 + ident12.encode() + b"\x00" + b"1.97.0\x00" + b"\x00" * 32
        elf.write_bytes(b"\x7fELF\x02\x01\x01\x00" + page12 + b"v0.2.0-1700-g5555555\x00")
        _expect(_kernel_git_ident(elf) == ident12,
                "ELF 身份戳新形：页像在席须取页像那枚——后置 describe 诱饵不认")
        elf.write_bytes(b"\x7fELF\x02\x01\x01\x00" + b"\x00" * 64
                        + f"BerryOS boot 0.2.1-beta.5 ({ident12}-dirty rustc1.97.0 dbg)\n".encode())
        _expect(_kernel_git_ident(elf) == f"{ident12}-dirty",
                "ELF 身份戳新形：banner 线形成串落 ELF 的形态照取（含 -dirty 整枚）")
        ident_beta = "v0.2.1-beta.5-0-g7cd366b6"
        page_beta = b"REVB\x01\x00" + b"\x00" * 14 + ident_beta.encode() + b"\x00" + b"1.97.0\x00" + b"\x00" * 32
        elf.write_bytes(b"\x7fELF\x02\x01\x01\x00" + page_beta)
        _expect(_kernel_git_ident(elf) == ident_beta,
                "ELF 身份戳历史形：beta 预发布 describe 形页像照取——Beta 5 期内核兼容")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    log("self-test: 溯源纯函数 通过（nm 线形正反 / manifest 解析与对拍正反 / banner 身份戳正反 / ELF 字节入口各态）")

    # —— 7）镜像溯源路由（假烤炉：零 mkimage 零 QEMU）——
    _expect(ledger_for(Path("x/berryos.img")) == Path("x/manifest.txt")
            and ledger_for(Path("x") / OWN_IMAGE.name) == Path("x") / OWN_MANIFEST_NAME
            and ledger_for(Path("x/berryos-gate20.img")) == Path("x/berryos-gate20.manifest.txt")
            and ledger_for(Path("x/berryos-other.img")) is None,
            "账本归属：berryos.img 配 manifest.txt、两个私有名各配自己的私有账本、其余镜像名无账本"
            "——第三名回落到同目录 manifest.txt 即借别人的账本")
    tmp = Path(tempfile.mkdtemp(prefix="gate20-selftest-image."))
    try:
        # 假烤炉产真盘形：Python 版 mkimage 的模块面（tools/mkimage.py——与 Rust
        # 件互为对拍 oracle 的出口，零 cargo）装配 MBR + FAT16——内容对账面读的
        # 是镜像里的实际字节，夹具再写假字节就测不到它。
        spec = importlib.util.spec_from_file_location(
            "mkimage_py_mod", ROOT / "tools" / "mkimage.py")
        mkimg = importlib.util.module_from_spec(spec)
        sys.modules[spec.name] = mkimg
        spec.loader.exec_module(mkimg)
        out = tmp / "out"
        out.mkdir()
        own = out / OWN_IMAGE.name
        src = {e: tmp / "src" / e.rsplit("/", 1)[-1] for e in _image_inputs(Path("k.elf"))}
        for p in src.values():
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(b"v1 " + p.name.encode())
        baked: list = []

        def mf_text(files: dict) -> str:
            return ("berryos-manifest v1 format_frozen=2026-11-10 entries=04\n"
                    + "".join(mf_line(e, p) for e, p in files.items())
                    + "key_hash=none\n")

        def build(files: dict, path: Path) -> None:
            """按 mkfat 写法装配一份含 files 的 FAT16 盘（10MiB 卷 = FAT16 最小盘容）。"""
            img, _ = mkimg.build_image([(e, p.read_bytes()) for e, p in files.items()], 10)
            path.write_bytes(img)

        def fake_bake(_kernel, files):
            """假烤炉：mkimage 次序——先写镜像（tmp 名）后写账本（最终名），
            落地走真 _land_image（换名 + 烤后两面对拍）。"""
            baked.append(1)
            tmp_img = own.with_suffix(".img.tmp")
            build(files, tmp_img)
            (out / OWN_MANIFEST_NAME).write_text(mf_text(files), encoding="utf-8")
            return _land_image(tmp_img, files, own)

        def route(image=None, force=False):
            return ensure_image(force, Path("k.elf"), image, own=own,
                                bake=fake_bake, inputs=src)

        # —— 内容对账纯函数：四件各一条「只差这一件」的坏样本 ——
        probe = tmp / "probe.img"
        build(src, probe)
        _expect(image_mismatches(probe, mf_text(src), src) == [],
                "镜像内容对账正例：镜像内四件与账本全符须回空清单——内容面误拒即 --image 与私有件复用形同虚设")
        for entry in src:
            other = tmp / "other" / entry.rsplit("/", 1)[-1]
            other.parent.mkdir(parents=True, exist_ok=True)
            other.write_bytes(b"other-bytes " + other.name.encode())
            build({**src, entry: other}, probe)
            bad = image_mismatches(probe, mf_text(src), src)
            _expect(len(bad) == 1 and bad[0].startswith(entry + ":") and "镜像内" in bad[0],
                    f"镜像内容对账负例：{entry} 在镜像里是别的字节须恰判这一件不符——"
                    "略过即镜像里的旧件记到账本的新件名下")
            other.unlink()
        build(src, probe)
        # 缺条目样本须保持文法合法（计数同步 03），才落到「无条目」判据；
        # 文法坏（计数不符）的账本由 imgledger 严格解析先拒，见下一腿。
        no_hello = "".join(l for l in mf_text(src).splitlines(keepends=True)
                           if "path=/HELLO.TXT" not in l).replace("entries=04", "entries=03")
        bad = image_mismatches(probe, no_hello, src)
        _expect(len(bad) == 1 and bad[0].startswith("/HELLO.TXT:") and "无条目" in bad[0],
                "镜像内容对账负例：账本缺条目须判不符——缺条目当略过即账本没记的件照样背书")
        kern = src["/KERNEL.ELF"]
        for label, broken in (("计数不符", mf_text(src).replace("entries=04", "entries=05")),
                              ("重复 path", mf_text(src) + mf_line("/KERNEL.ELF", kern)),
                              ("sha 非 64hex", mf_text(src).replace(_sha256(kern)[:60], _sha256(kern)[:59], 1))):
            bad = image_mismatches(probe, broken, src)
            _expect(len(bad) == 1 and bad[0].startswith("账本读不出"),
                    f"镜像内容对账负例：账本文法坏（{label}）须整份先拒——"
                    "按行扫首个 sha256 会让重复/计数错位的账本照样背书")
        probe.write_bytes(b"not-a-fat-image " * 512)
        bad = image_mismatches(probe, mf_text(src), src)
        _expect(len(bad) == 1 and bad[0].startswith("镜像内容读不出"),
                "镜像内容对账负例：镜像不是可读的 FAT 盘须判不符——读不出内容即不得当作新鲜")
        # 盘形损坏：该是目录的位置（根目录的 EFI 项）被改成普通文件属性——不核属性
        # 即把目录簇链当文件字节盲读。
        build(src, probe)
        raw = bytearray(probe.read_bytes())
        vol = int.from_bytes(raw[454:458], "little") * 512
        resvd, nfats = int.from_bytes(raw[vol + 14:vol + 16], "little"), raw[vol + 16]
        fat_sectors = int.from_bytes(raw[vol + 22:vol + 24], "little")
        root = vol + (resvd + nfats * fat_sectors) * 512
        efi = next(i for i in range(16)
                   if raw[root + 32 * i:root + 32 * i + 11] == b"EFI".ljust(11))
        raw[root + 32 * efi + 11] = 0x20
        probe.write_bytes(raw)
        bad = image_mismatches(probe, mf_text(src), src)
        _expect(len(bad) == 1 and bad[0].startswith("镜像内容读不出"),
                "镜像内容对账负例：该是目录的位置是文件（盘形损坏）须判不符——不核属性即按目录簇链盲读")

        # —— 盘形面：上面的夹具是 10MiB 盘加单簇小文件——BPB total16=0 加 total32
        # 的合成路径与簇链续接（第二簇起）在它上面从不执行。生产盘形按 justfile
        # `image` 配方的 96MiB 造，INITRD.BIN 5120 字节跨三个 2048 字节簇（奇偶
        # 簇号都占）；下面每条坏样本只差一面。 ——
        big = tmp / "src" / "BIG.BIN"
        big.write_bytes(bytes(range(256)) * 20)
        shape = {**src, "/INITRD.BIN": big}
        shape_files = {e: p.read_bytes() for e, p in shape.items()}
        text96 = mf_text(shape)

        def geo(raw: bytes, vol: int = 0) -> dict:
            """BPB 几何（夹具定位簇与表项用）：卷起点 vol 缺省 = MBR 分区表项 0。"""
            if not vol:
                vol = int.from_bytes(raw[454:458], "little") * 512

            def u16(off: int) -> int:
                return int.from_bytes(raw[vol + off:vol + off + 2], "little")

            bps, spc, resvd, nfats = u16(11), raw[vol + 13], u16(14), raw[vol + 16]
            fat_sectors = u16(22)
            total = u16(19) or int.from_bytes(raw[vol + 32:vol + 36], "little")
            data_start = resvd + nfats * fat_sectors + (u16(17) * 32 + bps - 1) // bps
            return {"vol": vol, "bps": bps, "spc": spc, "fat_off": vol + resvd * bps,
                    "fat_sectors": fat_sectors,
                    "root_off": vol + (resvd + nfats * fat_sectors) * bps,
                    "data_off": vol + data_start * bps, "total": total,
                    "clusters": (total - data_start) // spc,
                    "fat16": (total - data_start) // spc >= 4085}

        def first_cluster(raw: bytes, g: dict, name11: bytes) -> int:
            """根目录项的首簇（11 字节填空名）。"""
            for i in range(16):
                ent = raw[g["root_off"] + 32 * i:g["root_off"] + 32 * i + 32]
                if ent[0:11] == name11:
                    return int.from_bytes(ent[26:28], "little")
            raise AssertionError(f"夹具根目录无 {name11!r}")

        def content_unreadable(label: str, raw, files: dict, needle: str, why: str) -> None:
            """坏样本须恰判一条「镜像内容读不出」且点名 needle。"""
            disk = tmp / "probe.img"
            disk.write_bytes(raw)
            bad = image_mismatches(disk, text96, files)
            _expect(len(bad) == 1 and bad[0].startswith("镜像内容读不出") and needle in bad[0],
                    f"镜像内容对账负例：{label}须判读不出（{needle}）——{why}；实得 {bad}")

        img96, _ = mkimg.build_image(list(shape_files.items()), 96)
        g = geo(img96)
        c0 = first_cluster(img96, g, b"INITRD  BIN")
        ent16 = lambda n: img96[g["fat_off"] + 2 * n:g["fat_off"] + 2 * n + 2]
        _expect(g["fat16"] and g["total"] >= 0x10000
                and int.from_bytes(img96[g["vol"] + 19:g["vol"] + 21], "little") == 0
                and ent16(c0) == (c0 + 1).to_bytes(2, "little")
                and ent16(c0 + 1) == (c0 + 2).to_bytes(2, "little"),
                "生产盘形夹具自证：96MiB 须是 total16=0 加 total32 的 FAT16 盘，且 INITRD.BIN "
                "跨至少三个簇——夹具退回 total16 或单簇即下面各腿测不到合成路径与簇链续接")
        disk = tmp / "probe.img"
        disk.write_bytes(img96)
        _expect(image_mismatches(disk, text96, shape) == [],
                "生产盘形对账正例：total32 路径加跨三簇簇链须读对——total32 回退或簇链续接"
                "坏了即每份真镜像都判不符，而自检形夹具看不出来")
        vol_end = g["vol"] + g["total"] * g["bps"]
        content_unreadable("截尾镜像（卷尾缺 4KiB）", img96[:vol_end - 4096], shape, "超出镜像长度",
                           "四件的目录项与簇链都在盘内前段，不核分区长度即残盘当完整盘背书")
        content_unreadable("截尾镜像（密钥材料区缺尾 4KiB）", img96[:-4096], shape, "分区表项 1",
                           "预留槽 extent 也要落在文件内——只核表项 0 即缺尾盘照过")
        raw = bytearray(img96)
        raw[g["vol"] + 32:g["vol"] + 36] = (g["total"] * 2).to_bytes(4, "little")
        content_unreadable("BPB 卷扇区数虚增", raw, shape, "超出镜像长度",
                           "FAT 卷几何须落在文件内——卷长越界即把盘外的簇当盘内读")
        content_unreadable("截在簇边界（多簇文件第二簇之后）",
                           img96[:g["data_off"] + (c0 - 1) * g["spc"] * g["bps"]], shape,
                           "超出镜像长度", "簇链在盘外续接须判读不出")
        raw = bytearray(img96)
        raw[g["fat_off"] + 2 * (c0 + 1):g["fat_off"] + 2 * (c0 + 1) + 2] = c0.to_bytes(2, "little")
        content_unreadable("FAT 表项改坏（簇链成环）", raw, shape, "成环",
                           "不检出环即沿环无界读盘，对账永不返回")
        raw = bytearray(img96)
        raw[g["fat_off"] + 2 * (c0 + 1):g["fat_off"] + 2 * (c0 + 1) + 2] = (g["clusters"] + 7).to_bytes(2, "little")
        content_unreadable("FAT 表项改坏（簇号越界）", raw, shape, "成环",
                           "越界簇号读的是数据区之外的字节——不拒即拿盘尾零字节拼出别的文件")
        raw = bytearray(img96)
        raw[g["vol"] + 19:g["vol"] + 21] = (g["total"] & 0xFFFF).to_bytes(2, "little")
        raw[g["vol"] + 32:g["vol"] + 36] = bytes(4)
        content_unreadable("total16 与 total32 互换", raw, shape, "不符",
                           "BPB 卷扇区数须与分区表项 0 一致——按截短的 total16 解即卷几何错而四件照读")
        raw = bytearray(img96)
        raw[450] = 0x07
        content_unreadable("分区类型错", raw, shape, "不是 FAT12/16",
                           "非 FAT 分区类型不得按 FAT 读——略过即类型字节写错的盘被背书")
        raw = bytearray(img96)
        raw[g["vol"] + 510:g["vol"] + 512] = b"\x00\x00"
        content_unreadable("卷签名缺", raw, shape, "引导签章",
                           "分区首扇区无 55AA 即不是 FAT 卷——略过即任意字节当 BPB 解")
        raw = bytearray(img96)
        raw[510:512] = b"\x00\x00"
        content_unreadable("MBR 签章缺", raw, shape, "MBR 签章",
                           "无 MBR 签章即不是 mkimage 盘形")
        del raw, img96

        # FAT12 盘形（MBR 分区类型 0x01，分区起始 LBA 63）：生产盘是 FAT16，
        # 但读盘面声明只读 FAT12/16——FAT12 的 12 位表项奇偶拼半与 EOC 域须有牙。
        vol12, _ = mkimg.mkfat.build_volume_puts(list(shape_files.items()), vol_sectors=8192,
                                                 fat16=False, hidden=63)
        mbr12 = bytearray(512)
        mbr12[450] = 0x01
        mbr12[454:458] = (63).to_bytes(4, "little")
        mbr12[458:462] = (8192).to_bytes(4, "little")
        mbr12[510:512] = b"\x55\xaa"
        img12 = bytes(mbr12) + bytes(62 * 512) + bytes(vol12)
        g12 = geo(img12, vol=63 * 512)
        c12 = first_cluster(img12, g12, b"INITRD  BIN")
        _expect(not g12["fat16"] and img12[450] == 0x01,
                "FAT12 盘形夹具自证：簇数须在 FAT12 域——夹具落回 FAT16 即 FAT12 读臂零覆盖")
        disk.write_bytes(img12)
        _expect(image_mismatches(disk, text96, shape) == [],
                "FAT12 盘形对账正例：MBR 分区类型 0x01 的 FAT12 盘须读对——恒按 FAT16 解或"
                "FAT12 奇偶半字节取错即合法盘判不符")
        raw = bytearray(img12)
        fat12 = raw[g12["fat_off"]:g12["fat_off"] + g12["fat_sectors"] * 512]
        mkimg.mkfat.fat12_set(fat12, c12 + 1, 0xFFF)
        raw[g12["fat_off"]:g12["fat_off"] + g12["fat_sectors"] * 512] = fat12
        content_unreadable("FAT12 簇链被截（第二簇起改 EOC）", raw, shape, "短于目录项尺寸",
                           "FAT12 表项读到即 EOC 即恒按单簇取文件——短文件须在读盘面拒")
        raw = bytearray(img12[:g12["data_off"]])
        raw[g12["root_off"]:g12["root_off"] + 512] = img12[g12["root_off"]:g12["root_off"] + 512]
        for i in range(16):
            at = g12["root_off"] + 32 * i
            if raw[at:at + 11] == b"INITRD  BIN":
                raw[at + 28:at + 32] = bytes(4)
        content_unreadable("整簇在盘外（数据区整段缺席、目录项尺寸为零）", raw, shape, "超出镜像长度",
                           "数据区整段缺席即分区超出镜像长度——长度面先拒；簇读取面另核对切片长度"
                           "等于簇长（整簇切片为空时累计长度的整除关系是空转）")
        del raw, img12, fat12

        # 非 ASCII 的 --entry：8.3 短名只有 ASCII——须折成「读不出」，不得裸抛逃出网。
        # 盘先换回完好的：否则读盘面先于路径面拒，这一腿对路径面就是空转。
        build(src, disk)
        try:
            bad = image_mismatches(disk, text96, ["/HÉLLO.TXT"])
        except Exception as e:  # 裸抛即逃网——按失败带回断言面
            bad = [f"裸抛 {type(e).__name__}：{e}"]
        _expect(len(bad) == 1 and bad[0].startswith("镜像内容读不出"),
                "镜像内容对账负例：非 ASCII 路径须判读不出——裸抛 UnicodeEncodeError 即逃出 fail closed 的网")
        mf_path = tmp / "mf.txt"
        mf_path.write_text(text96, encoding="utf-8")
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            rc = IMGLEDGER.main(["verify", str(disk), str(mf_path), "--entry", "/HÉLLO.TXT"])
        _expect(rc == 2 and "8.3" in err.getvalue(),
                "imgledger 命令行：非 ASCII 的 --entry 须回用法错 2——回 1 即与「不符」混码")

        # 私有件：缺席现烤；镜像内容与账本、账本与现场全符即复用
        info = route()
        _expect(baked == [1] and info["path"] == own
                and info["source"] == "现烤私有件（manifest 对拍通过）",
                "私有件首跑：镜像缺席须现烤——不烤即靴不存在的镜像")
        info = route()
        _expect(baked == [1] and info["path"] == own
                and info["source"] == "私有件复用（manifest 对拍通过）",
                "私有件复用：镜像内容对账通过的件须复用——内容面误拒即每跑都重烤")
        # 「账本已写、镜像未落」：源变了、新账本已写、盘上仍是旧镜像——账本对
        # 现场四件全符也不得复用
        src["/INITRD.BIN"].write_bytes(b"v2 INITRD.BIN")
        (out / OWN_MANIFEST_NAME).write_text(mf_text(src), encoding="utf-8")
        info = route()
        _expect(baked == [1, 1] and info["path"] == own
                and info["source"] == "现烤私有件（manifest 对拍通过）",
                "私有件半截状态：旧镜像配新账本（账本对现场四件全符）须重烤"
                "——只对拍账本即把旧镜像当新鲜复用")
        # 账本半截（写了一半被杀）：不可解码须当不背书
        (out / OWN_MANIFEST_NAME).write_bytes(b"\xff\xfe\x00half-written")
        info = route()
        _expect(baked == [1, 1, 1] and info["path"] == own,
                "私有件复用：账本不可解码须重烤——解码异常裸抛即崩在烤之前、留不下溯源日志")
        # 产链与源不一致：烤出来的镜像内容不是账本记的件——落地这一刻即红
        tmp_img = own.with_suffix(".img.tmp")
        build({**src, "/KERNEL.ELF": src["/HELLO.TXT"]}, tmp_img)
        (out / OWN_MANIFEST_NAME).write_text(mf_text(src), encoding="utf-8")
        _expect_error("烤后镜像内容对账", lambda: _land_image(tmp_img, src, own),
                      GateError, "镜像内容对账不符")
        # --image：镜像名没有候选账本——同目录 manifest.txt 四件全符、内容也相符也不靴
        sib = out / "berryos-gate20.img"
        build(src, sib)
        (out / "manifest.txt").write_text(mf_text(src), encoding="utf-8")
        own.unlink()
        n = len(baked)
        info = route(sib)
        _expect(len(baked) == n + 1 and info["path"] == own,
                "--image 溯源：berryos-gate20.img 配 out/manifest.txt（berryos.img 的账本，"
                "四件全符、内容也相符）不得对拍通过——借别人的账本放行即靴账本并不描述的镜像")
        # --verify-image：frame-gate20 的私有件配它自己的私有账本——正例，零烤制。
        (out / "berryos-gate20.manifest.txt").write_text(mf_text(src), encoding="utf-8")
        n = len(baked)
        _expect(run_verify_image(sib, None, src) == 0 and len(baked) == n,
                "--verify-image：berryos-gate20.img 配 berryos-gate20.manifest.txt（frame-gate20 的"
                "私有件与私有账本）须背书——单口不认这一对即对它的产物恒报没有候选账本")
        (out / "berryos-gate20.manifest.txt").unlink()
        # --image：berryos.img 配 manifest.txt——正例靴它
        main_img = out / "berryos.img"
        build(src, main_img)
        n = len(baked)
        info = route(main_img)
        _expect(len(baked) == n and info["path"] == main_img
                and info["manifest"] == out / "manifest.txt"
                and info["source"] == "--image（manifest manifest.txt 对拍通过）",
                "--image 溯源正例：berryos.img 配 manifest.txt 四件一致、内容相符须靴它"
                "——一律改烤即 --image 形同虚设")
        # 账本被同目录别的烤盘重写、berryos.img 没动（tools/frame-gate20.py 旧写法：
        # 烤自己的盘、写默认账本名）：账本对现场四件全符，镜像内容仍是旧件
        src["/KERNEL.ELF"].write_bytes(b"v2 KERNEL.ELF")
        (out / "manifest.txt").write_text(mf_text(src), encoding="utf-8")
        info = route(main_img)
        _expect(len(baked) == n + 1 and info["path"] == own,
                "--image 溯源：账本被同目录别的烤盘重写、镜像内容仍是旧件（账本对现场四件"
                "全符）不得靴——账本只说现场新鲜，不说这份镜像新鲜")
        # 账本与现场不符须改烤私有件——不符即靴陈旧镜像
        src["/HELLO.TXT"].write_bytes(b"v2 HELLO.TXT")
        n = len(baked)
        info = route(main_img)
        _expect(len(baked) == n + 1 and info["path"] == own,
                "--image 溯源负例：账本与现场不符须改烤私有件——不符即靴陈旧镜像")
        (out / "manifest.txt").write_text(mf_text(src), encoding="utf-8")
        main_img.unlink()
        n = len(baked)
        info = route(main_img)
        _expect(len(baked) == n and info["path"] == own,
                "--image 溯源负例：镜像缺席而账本四件一致须改靴私有件——不核镜像在场即靴不存在的文件")
        # --image：私有名在别的目录——只认私有账本，不借同目录 manifest.txt
        alt = tmp / "alt"
        alt.mkdir()
        alt_img = alt / OWN_IMAGE.name
        build(src, alt_img)
        (alt / "manifest.txt").write_text(mf_text(src), encoding="utf-8")
        n = len(baked)
        info = route(alt_img)
        _expect(len(baked) == n and info["path"] == own,
                "--image 溯源：私有名在别的目录只配到别人的 manifest.txt 须改靴私有件"
                "——私有名只认私有账本")
        (alt / OWN_MANIFEST_NAME).write_text(mf_text(src), encoding="utf-8")
        info = route(alt_img)
        _expect(len(baked) == n and info["path"] == alt_img
                and info["manifest"] == alt / OWN_MANIFEST_NAME
                and info["source"]
                == f"--image（manifest {OWN_MANIFEST_NAME} 对拍通过）",
                "--image 溯源正例：私有名配同目录私有账本（内容相符）须靴它")
        # 私有名镜像内容与账本不符（账本对现场全符的半截状态）：改烤
        src["/EFI/BOOT/BOOTAA64.EFI"].write_bytes(b"v2 BERRYBOOT.EFI")
        (alt / OWN_MANIFEST_NAME).write_text(mf_text(src), encoding="utf-8")
        info = route(alt_img)
        _expect(len(baked) == n + 1 and info["path"] == own,
                "--image 溯源：私有名镜像内容与其账本不符（账本对现场四件全符）须改烤"
                "——对拍全符不等于这份镜像新鲜")
        # --force-image：私有件新鲜也重烤
        n = len(baked)
        info = route(force=True)
        _expect(len(baked) == n + 1
                and info["source"] == "现烤私有件（manifest 对拍通过）",
                "--force-image：私有件新鲜也须重烤——force 被复用路吞掉即强制重烤无效")
        # --verify-image：只对账不起门——背书 0、不背书 EXIT_ERROR
        n = len(baked)
        _expect(run_verify_image(own, None, src) == 0 and len(baked) == n,
                "--verify-image：账本背书的镜像须退出 0 且不触发烤制")
        (out / OWN_MANIFEST_NAME).write_text(
            mf_text({**src, "/HELLO.TXT": src["/INITRD.BIN"]}), encoding="utf-8")
        _expect(run_verify_image(own, None, src) == EXIT_ERROR and len(baked) == n,
                "--verify-image：账本不背书（与现场不符）须退出 EXIT_ERROR 且不触发烤制")
        _expect(run_verify_image(out / "berryos-other.img", None, src) == EXIT_ERROR,
                "--verify-image：没有候选账本的镜像名须退出 EXIT_ERROR")
        # --verify-image 的命令行接线：上面直调函数，测不到 main 把哪条路漏出网外。
        _expect_error("--verify-image 空串", lambda: verify_target("", None), ValueError, "须带镜像路径")
        _expect(verify_target("x/berryos.img", "y/berryos.img") == (Path("x/berryos.img"), Path("y/berryos.img")),
                "--verify-image 目标：与 --image 同给时覆盖须是 Path——str 走到取镜像名才崩（AttributeError 逃网）")
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            rc = main(["--verify-image", "", "--rounds", "1"])
        _expect(rc == EXIT_USAGE and "须带镜像路径" in err.getvalue(),
                "--verify-image 空串经 main：须按用法错退出并点名——静默落回真跑门即拉起 20 轮门")
        orig_kernel_path = globals()["kernel_path"]
        try:
            def no_kernel_path() -> Path:
                raise GateError("paths.sh kernel 解析失败：夹具")

            globals()["kernel_path"] = no_kernel_path
            err = io.StringIO()
            with contextlib.redirect_stderr(err):
                rc = main(["--verify-image", str(own), "--image", str(own)])
            _expect(rc == EXIT_ERROR and "账本不背书" in err.getvalue(),
                    "--verify-image 内核路径解析失败：须打一行不背书并退出 EXIT_ERROR"
                    "——在 try 网外调用即带 traceback 退出 1，调用方按帮助文本的 3 判不到")
        finally:
            globals()["kernel_path"] = orig_kernel_path
        # kernel_path 的真解析：不得给 paths.sh 注入缺省 CARGO_TARGET_DIR——与 just image、
        # tools/image-fresh.sh 同一解析（调用者环境）。注入缺省即 `just verify-image` 在
        # 默认现场假红、在用过缺省目录的现场下假绿。
        seen_env: list = []
        orig_run = subprocess.run

        def spy_run(cmd, **kw):
            seen_env.append(kw.get("env", "<继承调用者环境>"))
            return subprocess.CompletedProcess(cmd, 0, stdout=str(ROOT / "k") + "\n", stderr="")

        subprocess.run = spy_run
        try:
            got = kernel_path()
        finally:
            subprocess.run = orig_run
        _expect(seen_env == ["<继承调用者环境>"] and got == ROOT / "k",
                "kernel_path：不得给 paths.sh 注入缺省 CARGO_TARGET_DIR（与 image-fresh.sh 同源）")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    log("self-test: 镜像溯源路由 通过（账本归属 / --image 第三名不借账本 / berryos.img 与私有名"
        "正例 / 不符·缺席·半截状态·账本被别的烤盘重写改烤 / 私有件复用 / force / "
        "--verify-image / --verify-image 命令行接线；上方「镜像溯源」「镜像新鲜」「私有镜像」"
        "各行来自路由夹具，属预期）")

    # —— 8）导航键几何：取启动器自报的 navgeom 行，不写死 ——
    # 夹具取 2026-12-05 六十四级留档串口的两行实形（800×600 与 1088×1920，都是整行）；另备
    # 一条人工截短的行（back= 段之后断掉）：门的点击只依赖 back= 段，行尾断了不该把返回键
    # 坐标一并判没。
    short = ("LAUNCH v=1 wmax=15 800x600 input=65545\r\n"
             "launcher: navgeom w=800 h=600 back=248,566 home=399,566 \n")
    real = ("LAUNCH v=1 wmax=15 800x600 input=65545\r\n"
            "launcher: navgeom w=800 h=600 back=248,566 home=399,566 recents=550,566 end\n")
    portrait = ("LAUNCH v=1 wmax=15 1088x1920\r\n"
                "launcher: navgeom w=1088 h=1920 back=272,1852 home=544,1852 recents=816,1852 end\n")
    _expect(parse_navgeom(short) == (800, 600, 248, 566),
            "navgeom：back= 之后断掉的行须解析——要求行尾（home=、recents=、end）即把返回键坐标一并判没，门在开机段就停")
    _expect(parse_navgeom(real) == (800, 600, 248, 566) and parse_navgeom(portrait) == (1088, 1920, 272, 1852),
            "navgeom：留档串口的两行实形须各自解析出自报的返回键——800×600 不是 248,566 即夹具或正则失真")
    _expect(parse_navgeom("") is None
            and parse_navgeom("launcher: navgeom w=800 h=600 back=248,") is None
            and parse_navgeom("launcher: navgeom") is None,
            "navgeom：缺席与残缺须给 None——给个缺省坐标即返回键漏击、门在第二回合红（六十三、六十四级同形）")
    _expect(parse_navgeom("launcher: navgeom w=800 h=600 back=-1,-1 home=-1,-1") is None,
            "navgeom：启动器取不到界时自报 -1——负坐标须给 None，点 (-1,-1) 即打在视口角上")
    _expect(parse_navgeom("launcher: navgeom w=0 h=600 back=10,10") is None,
            "navgeom：视口非正须给 None——它是 QMP 绝对坐标的换算底")
    _expect(parse_navgeom("AAAAAAAAAAlauncher: navgeom w=800 h=600 back=248,566 home=399,566 recents=550,566 end")
            == (800, 600, 248, 566),
            "navgeom：行首粘着别进程字符的行须解析（串口多进程并发打印的实形）——用行锚即把真行判成缺席")
    _expect(parse_navgeom(real + portrait) == (1088, 1920, 272, 1852),
            "navgeom：串口里有几行须取最后一行——取首行即拿旧布局的点去点新布局")
    _expect(resolve_geometry(real) == (800, 600, 248, 566)
            and resolve_geometry(portrait) == (1088, 1920, 272, 1852),
            "resolve_geometry：navgeom 与 LAUNCH 行同一几何须放行")
    _expect_error("navgeom 缺席", lambda: resolve_geometry("LAUNCH v=1 wmax=15 800x600\n"),
                  GateError, "不猜坐标")
    _expect_error(
        "navgeom 视口与 LAUNCH 行不一致",
        lambda: resolve_geometry("LAUNCH v=1 wmax=15 800x600\n"
                                 "launcher: navgeom w=1088 h=1920 back=272,1852\n"),
        GateError, "几何行不一致",
    )
    _expect_error("navgeom 在而 LAUNCH/FB 行缺席",
                  lambda: resolve_geometry("launcher: navgeom w=800 h=600 back=248,566\n"),
                  GateError, "几何行不一致")
    _expect(resolve_geometry("FB ok 800x600 fmt=1\nlauncher: navgeom w=800 h=600 back=248,566\n")
            == (800, 600, 248, 566),
            "resolve_geometry：LAUNCH 行缺席时须认 FB ok 行的几何")
    # 回归钉：旧版写死的返回键中心 (280,570) 与启动器自报的不是同一点（键宽 44 像素，
    # 横向差 32 已在命中区外）。写死常量若回潮，这一条先红。
    _expect(resolve_geometry(real)[2:] != (280, 570),
            "回归钉：旧版写死的返回键 (280,570) 不等于启动器自报的——两者相等即夹具失真，上面的腿都没在测真事")
    # 图标格：首击之后取 open cut 或 open zoom 行的起点格中心。
    _expect(parse_icon_center("launcher: open cut app=APPDEMO instant=1 from=70,85 90x90\n") == (115, 130),
            "图标格：瞬切路径也应上报真实命中中心")
    _expect(parse_icon_center("xlauncher: open zoom app=APPDEMO warm=1 from=70,85 90x90\n") == (115, 130),
            "图标格：open zoom 起点格 (70,85) 90x90 的中心须是 (115,130)")
    _expect(parse_icon_center("launcher: open zoom app=BROWSER warm=0 from=76,171 162x162\n") is None
            and parse_icon_center("") is None,
            "图标格：别的应用的 open zoom 行与缺席须给 None——拿别的应用的格子点即点错图标")
    _expect(parse_icon_center("launcher: open zoom app=APPDEMO warm=0 from=10,10 0x0\n") is None,
            "图标格：宽高非正须给 None")
    _expect(parse_icon_center("launcher: open zoom app=APPDEMO warm=0 from=70,85 90x90\n"
                              "launcher: open zoom app=APPDEMO warm=1 from=100,120 120x120\n") == (160, 180),
            "图标格：有几行须取最后一行（最近一次布局）")
    # QMP 绝对坐标换算：自报的键心与图标格中心经换算须落回同一客机像素。
    for vw, vh, px, py in [(800, 600, 248, 566), (1088, 1920, 272, 1852), (800, 600, 115, 130)]:
        gx, gy = int(qmp_abs(px, vw) * vw / 32768), int(qmp_abs(py, vh) * vh / 32768)
        _expect(abs(gx - px) <= 1 and abs(gy - py) <= 1,
                f"QMP 换算：({px},{py})@{vw}x{vh} 往返偏差须 ≤1 像素——偏出键的命中区即漏击")
    _expect(qmp_abs(-5, 800) == 0 and qmp_abs(900, 800) == 32767,
            "QMP 换算：越界须夹到 0..32767——负值或超界值被 QMP 拒即整记点击丢失")
    # 客机存活：串口里见了 KERNEL PANIC 即抛，没见即静默返回。
    class _FakeLog:
        def __init__(self, text: str):
            self.text, self.polled = text, 0

        def poll(self) -> None:
            self.polled += 1

    _require_guest_alive(_FakeLog("eco: app APPDEMO it 03\napp APPDEMO up\n"), "round 7")
    _expect_error(
        "客机 panic",
        lambda: _require_guest_alive(
            _FakeLog("eco: app APPDEMO it 03\nKERNEL PANIC\n  at sched/src/sched.rs:574:9\n  assertion failed\n"),
            "round 18"),
        GateError, "round 18: 客机 KERNEL PANIC",
    )
    try:
        _require_guest_alive(
            _FakeLog("KERNEL PANIC\n  at sched/src/sched.rs:574:9\n  assertion failed: svc_window\n"),
            "round 18")
    except GateError as e:
        _expect("svc_window" in str(e) and "at sched/src/sched.rs:574:9" in str(e),
                "客机 panic：报错须带 panic 段的正文——只说「客机 panic」而不带断言原文，读的人还得去翻串口")
    fl = _FakeLog("")
    _require_guest_alive(fl, "round 3")
    _expect(fl.polled == 1, "客机 panic：判之前须先 poll 一次串口——只看缓存里的旧文，panic 后还要再点几下才发现")
    # 热身走通的判据：起过一次实例（it 行）且应用自己关掉（back, closing 行）；缺一样都不算。
    _expect(not warmup_closed("") and not warmup_closed("eco: app APPDEMO it 03\napp APPDEMO up\n")
            and not warmup_closed("appdemo: back, closing\n"),
            "热身判据：没起过、或没关掉，都不得判走通——判走通即带着没关掉的应用往下量，下一轮首击等不到新实例")
    _expect(warmup_closed("eco: app APPDEMO it 03\nappdemo: first frame\nappdemo: back, closing\n"),
            "热身判据：起过且关掉须判走通")
    _expect(WARMUP_SETTLE_SECONDS >= 2 * SETTLE_SECONDS and WARMUP_SETTLE_SECONDS >= 5.0,
            "热身沉淀须不短于两倍的轮内沉淀且不少于 5 秒——关掉的应用还没退干净就量基线，热身的帧归还会记到轮 1 头上")
    # 热身读数要落进 result.json（文本钉：最终那份是按键挑着写的，不是整个 result 原样落盘——
    # 2026-12-06 第一版只记在内存里，门靴的 result.json 里没有这一键，日志里才有）。
    # 针分两段拼：整段写在这条断言里，钉子会对上它自己的字面量、恒真。
    needle = '"warmup": result.get("warm' + 'up"),'
    _expect(needle in Path(__file__).read_text(encoding="utf-8"),
            "热身读数须落进 result.json 的 warmup 键——只打在日志里，事后对账读不到")
    log("self-test: 导航键几何、客机存活与热身判据 通过（navgeom 留档两行·行首粘字·back= 之后断行·缺席·残缺·负坐标·取末行 / "
        "与 LAUNCH·FB 行对拍 / 回归钉 / 图标格 / QMP 换算 / 客机 panic 即抛·带 panic 段·先 poll / 热身走通三形·沉淀下限·读数落盘")

    log("SELFTEST PASS（判读矩阵 / 终态对账正负例 / 三恒等式判 ERROR / 采样器协议 / "
        "水位仪结构不变量 / nm·manifest·banner 溯源 / 镜像内容对账盘形面（生产盘形·FAT12·"
        "截尾·簇链坏·total 域·分区类型·卷签名·非 ASCII 路径）/ 镜像溯源路由 / "
        "--verify-image 接线 / 导航键几何与客机存活；零 QEMU 零 cargo）")
    return 0


# =====================================================================
# main
# =====================================================================

def main(argv=None) -> int:
    ap = argparse.ArgumentParser(
        description="内核帧归还刀 20 轮连点门（gdbstub 水位仪 + LAYOUT.JSN 钉靶）",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    ap.add_argument("--self-test", action="store_true",
                    help="自检（零 QEMU 零 cargo）：判读矩阵 / 判据咬合 / 采样器协议 / "
                         "水位仪结构不变量 / 终态对账 / 恒等式破坏判 ERROR / 溯源纯函数 / "
                         "镜像溯源路由 / 导航键几何与客机存活")
    ap.add_argument("--calibrate", action="store_true",
                    help="水位仪对拍模式（CLI -kernel 靴，bsh free 真值 vs gdbstub）")
    ap.add_argument("--rounds", type=int, default=20,
                    help="计账轮数（默认 20，须 ≥ 2——轮 1 是冷拉起，只报不判）")
    ap.add_argument("--calib-samples", type=int, default=6,
                    help="对拍采样拍数（默认 6）")
    ap.add_argument("--qemu", default=os.environ.get("QEMU", "qemu-system-aarch64"))
    ap.add_argument("--code", default=os.environ.get("AAVMF_CODE", DEFAULT_CODE))
    ap.add_argument("--boot-timeout", type=float, default=900.0)
    ap.add_argument("--click-timeout", type=float, default=180.0,
                    help="轮内等 up / first frame 行的窗（秒，默认 180）")
    ap.add_argument("--first-strike-timeout", type=float, default=FIRST_STRIKE_TIMEOUT,
                    help="首击等 eco it 行的窗（秒，默认 30）——到窗即走重试梯"
                         "（四跑实证轮 2 首击必走重试梯，180 秒是白等）")
    ap.add_argument("--settle-seconds", type=float, default=SETTLE_SECONDS,
                    help="first frame 之后到采样的固定沉淀（秒，默认 3）")
    ap.add_argument("--force-image", action="store_true",
                    help="强制重烤私有镜像（无视 manifest 新鲜度；与 --image 同给即无视 --image）")
    ap.add_argument("--image",
                    help="指定镜像：只收有候选账本的镜像名（berryos.img 配同目录 "
                         "manifest.txt；berryos-gate20b.img 配同目录私有账本），账本四件 "
                         "sha256 与现场一致、且镜像内四件的实际字节与账本一致才靴；"
                         "其余镜像名、不符或缺账本即改烤并改靴私有件")
    ap.add_argument("--verify-image", metavar="IMG",
                    help="只做镜像溯源对账后退出（零 QEMU）：账本对现场四件 + 镜像内容"
                         "对账本；背书退出 0，不背书退出 3，不起门（空串判用法错；"
                         "与 --image 同给以 --image 为准，--force-image 不参与）")
    ap.add_argument("--no-noktest", dest="noktest", action="store_false",
                    help="门靴不挂 noktest 键（默认挂——本门不测 ktest）")
    ap.add_argument("--drain-rounds", type=int, default=SETTLE_WINDOW,
                    help="计账轮之后的排空窗轮数（默认 = 结算窗 13）；小于结算窗则"
                         "末段不可判定（有挂起欠账即 UNDECIDABLE）")
    ap.add_argument("--policy-pages", type=int, default=DEFAULT_POLICY_PAGES,
                    help="每次进程退出按政策不回收的页数（默认 0 = 页表帧回收落地后；"
                         "评估页表帧未回收的旧内核传 8）")
    ap.add_argument("--keep", action="store_true",
                    help="保留 run 目录（verdict 非 PASS 时默认已保留）")
    ap.add_argument("--work-dir", help="指定 run 目录（默认 mktemp）")
    args = ap.parse_args(argv)

    verify = None
    if args.verify_image is not None:
        try:
            verify = verify_target(args.verify_image, args.image)
        except ValueError as e:
            print(f"gate20-run: FAIL: {e}", file=sys.stderr)
            return EXIT_USAGE

    install_signal_handlers()
    if not args.self_test and verify is None:
        bad = []
        if args.rounds < 2:
            bad.append("--rounds 须 ≥ 2（轮 1 只报不判，至少要一轮进判读）")
        if args.drain_rounds < 0:
            bad.append("--drain-rounds 须 ≥ 0")
        if args.policy_pages < 0:
            bad.append("--policy-pages 须 ≥ 0")
        if args.settle_seconds < 0 or args.first_strike_timeout <= 0 or args.click_timeout <= 0:
            bad.append("--settle-seconds 须 ≥ 0，--first-strike-timeout / --click-timeout 须 > 0")
        if bad:
            print(f"gate20-run: FAIL: {'；'.join(bad)}", file=sys.stderr)
            return EXIT_USAGE

        if args.calibrate and (args.rounds != 20 or args.image):
            warn("--calibrate 忽略 --rounds/--image（对拍模式不用）")
        if not Path(args.code).exists() and not args.calibrate:
            print(f"gate20-run: FAIL: AAVMF CODE 固件缺席：{args.code}", file=sys.stderr)
            return EXIT_USAGE
    try:
        if verify is not None:
            return run_verify_image(*verify)
        if args.self_test:
            return run_self_test()
        if args.calibrate:
            return run_calibrate(args)
        return run_gate(args)
    except GateInterrupted as e:
        print(f"gate20-run: FAIL: {e}", file=sys.stderr)
        return 128 + e.signum
    except (GateError, GUI8.SmokeError) as e:
        if verify is not None:
            # 对账没能完成（内核路径解析失败等）等于不背书——退出码与不背书
            # 同为 EXIT_ERROR，调用方按帮助文本的 3 判，不得落成 FAIL 的 1。
            print(f"gate20-run: 账本不背书——对账没能完成：{e}", file=sys.stderr)
            return EXIT_ERROR
        print(f"gate20-run: FAIL: {e}", file=sys.stderr)
        return EXIT_FAIL


def verify_target(verify_image: str | None, image: str | None) -> tuple[Path, Path | None]:
    """纯函数：--verify-image 的对账目标 → (对账镜像, --image 覆盖或 None)。

    空串（`--verify-image=`）是用法错——空值不得静默落回真跑门。覆盖一律
    转成 Path：run_verify_image 与真跑路由同走 Path 面（str 走到取镜像名
    那一步才崩）。"""
    if not verify_image:
        raise ValueError("--verify-image 须带镜像路径（空串不是镜像）")
    return Path(verify_image), (Path(image) if image else None)


def run_verify_image(
    image: Path, override: Path | None, inputs: dict[str, Path] | None = None,
) -> int:
    """--verify-image：只做镜像溯源对账（零 QEMU）。镜像 = --verify-image
    所指，--image 另给则以 --image 为准（与真跑同一路由入口；--force-image
    不参与）。背书打「镜像溯源对账通过」退出 0；不背书打原因退出 EXIT_ERROR
    ——账本读不出、账本对现场不符、镜像内容与账本不符、镜像名没有候选账本
    都在内。inputs 是自检注入点（真跑取默认：现场四件源文件，内核路径解析
    失败抛 GateError，由 main 的网接住按不背书退出）。"""
    target = override or image
    if inputs is None:
        inputs = _image_inputs(kernel_path())
    ledger = ledger_for(target)
    if ledger is None:
        print(f"gate20-run: 镜像名没有候选账本：{target}——有候选账本的镜像名只有 "
              f"{'、'.join(IMAGE_LEDGERS)}", file=sys.stderr)
        return EXIT_ERROR
    why, info = ledger_backs(target, ledger, inputs)
    if info is None:
        print(f"gate20-run: 账本不背书这份镜像：{why}", file=sys.stderr)
        return EXIT_ERROR
    log(f"镜像溯源对账通过：{target}（manifest {ledger.name} 四件一致，"
        f"镜像内容对账通过；kernel sha256 {info['kernel_sha256'][:12]}…）")
    return 0


if __name__ == "__main__":
    sys.exit(main())
