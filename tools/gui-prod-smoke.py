#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""gui-prod-smoke —— 生产启动形的 GUI 回归门。

为什么单独立一道门
------------------
树里唯一的 GUI 门是 tools/gui8-smoke.py：冒烟启动形（tcg、ktest 在、演示舰队在、
哨兵盘），在 `CLICK ok n=1` 就收靴，从没等过应用出画面，也从不看屏幕。用户点的
那个桌面是生产启动形（`noktest=1`、`demo-face=off`、hvf、virtio-gpu、真实桌面）。
2026-11-27 云桌面「应用很难打开、点开又退出去了、乱点」的三层毛病（应用画面被
桌面整帧盖掉、再点被杀掉重拉、启动停在 `EXIT ok` 之后）gui8 一样都看不见。本门
把用户的三句话变成断言：生产形下靴必须到桌面，点应用必须出窗、留得住、返回键
回得了桌面——不到就是红。

启动形 = `berry device start` 的形（tools/berry/src/qemu.rs 的 spawn_image 与
fwcfg_plan 同款）：virt 加 memory-backend-file、`-accel hvf|tcg`、256M、双 pflash、
系统盘 usb-storage 只读快照、数据盘 virtio-blk、virtio-tablet 加 virtio-keyboard、
virtio-gpu 先于 ramfb、生产键 `opt/berry/display`、`accel`（hvf 才注，TCG 不注）、
`noktest=1`、`demo-face=off`、`rtc`。数据盘每靴新造：tools/mkfat.py 的 FAT12 盘加
LBA0 印章，不带哨兵 `GUI8.SMK`（带了启动器就进冒烟布局，不是用户的桌面）。

每靴的断言（全部读原始信号：串口原件与 QMP screendump 的截屏；「应用」缺省浏览器）
--------------------------------------------------------------
- A1 boot：帽内等到 `LAUNCH ok`（hvf 120 秒、tcg 300 秒）；超时即红并打串口尾部。
- A2 fatal：全靴 `KERNEL PANIC`、`=== EXCEPTION`、`G1.5: kill`、`launcher died`、
  `guifbd: sample mismatch`、`launcher: … busy（…）: 帽到点`（启动器自己的 busy 等待到了帽，形是
  `launcher: <小写词> busy（…）: 帽到点`：第二轮后半之前的启动器是让位重试到帽后「诊断加 park」——进程活着但三键与图标
  全无反应；之后的是帧回调等到帽后 fail 非零退出，紧随 `launcher died`。只认启动器自己的行——gui-wmd 与应用壳也打
  `… 帽到点` 行，粘在启动器普通行后面的不算启动器停摆）零行
  （等标记、等 65 秒、每张截屏前都看串口，致命行落地即红）。合并树新增的常态行不当致命行：`launcher: submit busy
  （present 单飞让位重试）`、`launcher: submit busy: frame dropped`（让位到帽改丢帧）、`launcher: feeders full, oldest
  evicted`、`gui-wmd: 让位放行 ch=… wait_ms=…`、`gui-wmd: 让位弃置 ch=…（通道已摘）`、`eco: launcher restart`。
- A3 open：到桌面后睡几秒拍基线，经 QMP 点应用图标，10 秒内内容带（显示中央那块：
  横向 10% 到 90%、纵向 15% 到 90%，按截屏实际宽高算）对基线的变化占比 ≥ 0.3；过了再
  等一拍拍一张稳定帧当 A4 的参照（先出底色再出内容的应用，首张越过阈值的可能是半成品）。
- A4 hold：再等 65 秒（跨分钟沿）拍屏，对基线变化 ≥ 0.3（窗还在）；浏览器再加一条对
  参照变化 ≤ 0.02（画面不变）。
- A5 taps：再点一次应用图标（用户原话「又点了一下又退出去了」就是这一下），再在内容带
  中央点两下。判法分两种镜像：串口里有 `launcher: route on`（启动器把输入投给前台应用，
  简报 S5）时两步都判「窗还在」（对桌面变化 ≥ 0.3，图标在内容带里，那一下也投给应用）；
  没有这一行（输入不归应用）时浏览器对上一张 ≤ 0.02、其余应用窗还在。
- A6 back：按返回键回到桌面——每按一下之后 3 秒内拍屏，对基线变化 ≤ 0.02；没回来就再按，至多 3 下（2026-12-05 起
  返回键先退应用内的一级、到了根页才退出；A5 那两下是投给前台应用的，图标位置与内容带中央在应用里可能是列表行、
  缩略图，会把应用点进二级页）。第几下回的桌面记进读数（n_back）。
- A7 reopen：再点应用图标，10 秒内拍屏，对桌面那张变化 ≥ 0.3（新实例出窗）。
- A8 serial：`eco: app [A-Z]+ (recycle|evict|killed|no EOF|exit code)` 零行（生产形下
  应用没有合法的非零退出）、`app [A-Z]+: no win 10s` 零行、`eco: app <ID> it` 恰 2 行
  （一轮一点两开：A3 与 A7 各一）。
- A9 input（只在 `--input` 档）：输入归应用的镜像上另起三靴——BROWSER 与 SETTINGS 各在
  内容带里点一下、断言窗还在（对桌面 ≥ 0.3；这一半只证「窗不丢」，不证输入到达）；TERMINAL
  敲三段、每段判看得见的结果（输入到达并且被终端执行了只由这一靴证）：敲完之后从参考帧的
  提示行起屏上正好三行文字——提示行成了命令行、下面多出输出行与新提示行（应用有效区上半、
  按亮度分行计数）；输出行的起头不许与提示符同（`bsh: …: not found` 的报错行与命令行同以
  bsh 起头——空格或 echo 的字母丢了就打成这样）。三段是 `echo hi` 加回车（缺省节奏；只证回车
  到达、空格与 echo 前缀没丢、输出行出来了，参数里丢字母看不见）、`echo ` 加三十个字母加回车
  （缺省节奏，它的输出行墨迹宽度当期望，自己也有显示无关的下限——`bsh> echo ` 十格的墨迹宽是
  显示无关的量）、同一串再敲一遍（最快节奏，键与键之间不睡，与真实 VNC 键盘只隔几毫秒同一种
  压力）——最快节奏那段命令行的墨迹宽度要与缺省节奏那段相等（同一串，零容忍），输出行的墨迹
  宽度不许短于期望减 TYPE_DROP_CELLS 格。旧判据「应用有效区变化像素 ≥ 150」两颗会丢键的镜像
  照样过（集成头 ba41e41a5 的镜像最快节奏 282 键丢 213，屏上是报错行或没有输出行，实读
  1000），旧读数 input_px 仍记进 result.json、不再当判据。前提：参考帧的最后一行文字是提示行
  （终端在应用有效区上半只画文字行，没有状态行一类的装饰）。
  镜像没有 `launcher: route on` 时整档跳过、打印原因并打一行 WARN（跳过的靴不算过）。
- A10 text（2026-11-30 字体图标线）：整靴串口里不许有 `text bitmap fallback` 或 `vector font bad`
  （文字退回点阵、字库装不上）；这一靴点开的每个矢量应用（BROWSER、CAMERA、FILES、MMS、CONTACTS、
  PHOTOS、SETTINGS）都要有一行经 svcmgr 稳态转发来的 `app <ID>: <名>: vector font ok`——正向标记：
  console=false 的应用标准错误不落串口，只有这一条路看得见它们装没装字库；转发坏了也在这里红。
- A11 bands（2026-12-03 系统栏与安全区契约）：应用铺到边，出窗后两条带归应用——顶带里时钟与
  右侧图标之间那一块、底带里三枚导航键之间的两块，应用画面对桌面基线的变化占比各 ≥ BANDS_MIN。
  还按避让模型建窗的应用两条带留的是启动器的壁纸，这里是 0（阶段二镜像上实读：迁了的两个应用
  三块都是 1.0，没迁的六个都是 0.0）。
- 启动链楔死（只记不断）：LAUNCH ok 之前出现 `STUCK-W 'user_…' age ≥ 60s` 或 `wm WAIT 安静段
  （≥60s`，就是 svcmgr 启动链卡过（tcg 生产形上见过 115 到 275 秒后自愈的靴，与停摆靴同病）；
  WARN 一行、记进 result.json 的 boot_chain_wedge、PASS 行里带上——到了桌面不等于干净到达。
- 启动器重启帽用尽（只记不断）：svcmgr 对启动器的致命退出有一次重启帽，第二次退出后打 `eco: launcher restart cap
  exhausted`、不再重拉——桌面停在最后一帧。第一次退出由 A2 的 launcher died 判红；这一行让 WARN、result.json 的
  launcher_restart_cap 与 FAIL 行点名「重启帽已用尽」（它是用户看得见的停摆在串口上唯一的「不再试」证据）。它只在
  launcher died 之后出现，所以只落得上红靴：绿靴的串口里没有它，PASS 行不带；门一读到 launcher died 就红、红完就停虚机，
  第二次退出还没发生的靴带不上。

「窗还在」与「画面不变」是两回事：浏览器起始页是静态的，「对上一张 ≤ 0.02」成立；相机
取景器这类动画画面 65 秒漂 6%，套「不变」就假红。所以严格的「不变」只给浏览器，
`--app` 点到的其余应用（与 `--app all` 扫掠）A4、A5 判「窗还在」（对桌面变化 ≥ 0.3）。

轮询里截到与基线异尺寸的帧（QMP screendump 在显示模式切换那一瞬的残帧）当作「还没到」
继续等、记进 result.json 的 off_size_shots；帽到了一张同尺寸的都没有才红成「截屏尺寸一直
不是基线的」，有过同尺寸帧则按最后一张同尺寸帧的占比交判语——负的占比不进判语。

「变化像素」= 矩形内任一通道差大于 16 的像素；占比的分母是矩形内的像素数。
真实桌面没有 `launcher: click ready`（它只在冒烟布局才有），所以到桌面后靠睡
几秒再点，不等标记。生产镜像里应用自己的打印走私有通道不上串口，本门不拿它们
当标记。带 virtio-gpu 时 QMP `screendump` 不带 device 取的是 0 号控制台，就是
用户看到的那一面。

用法
----
    python3 tools/gui-prod-smoke.py --self-test          # 零 QEMU 自检（纯函数正负样本 + 流程腿）
    python3 tools/gui-prod-smoke.py --dry-run            # 造盘、打印 QEMU 命令与判据，不起虚机
    python3 tools/gui-prod-smoke.py --image out/berryos.img
    python3 tools/gui-prod-smoke.py --display 800x600@60 --boots 3
    python3 tools/gui-prod-smoke.py --app all            # 坐标表里有入口的应用逐个各靴一次
    python3 tools/gui-prod-smoke.py --accel tcg --boots 1
    python3 tools/gui-prod-smoke.py --input              # 加输入档（A9；镜像没有 route on 就跳过）
    python3 tools/gui-prod-smoke.py --aged-minutes 30    # 到桌面后静置 30 分钟再点第一个应用

QEMU 可执行件缺省 `qemu-system-aarch64`，可用环境变量 `QEMU` 或 `--qemu` 覆盖
（别的会话按进程名认场地时，把 QEMU 指到改名件）。镜像缺省 `out/berryos.img`：
不在、或比工作树里的内核与用户态旧（out/manifest.txt 的 /KERNEL.ELF 对现场内核
ELF、/INITRD.BIN 对现场 rootfs.cpio，哈希对不上 = 陈旧，与 tools/image-fresh.sh 同
判据；manifest 没条目才比 mtime）就拒跑并说明——陈旧镜像得出的结论作废；判不了
（没有 manifest 条目也找不到内核 ELF）同样拒跑，不拿判不了当新鲜。给别的路径的
镜像时不比对工作树，只要求它在。退出码：0 全靴 PASS；1 有靴红；2 用法或预检不过
（镜像陈旧、QEMU 找不到、显示尺寸查不到、run 目录已有上一轮的产物）；130 中断。

本门不占 /tmp/berryos-smoke.lock、不用 18080 到 18083 端口（只有 QMP unix
sock）；并发跑多份时各自的 run 目录分开（缺省 mktemp；--work-dir 指定）。--work-dir
里已有上一轮的 summary.json 或某靴的 result.json、serial.log 就拒跑：一次红的证据
不会被下一次的失败件盖掉。SIGTERM、SIGHUP、SIGINT 都走同一条收尾——QMP quit 收
靴、删 sock 临时目录、退出码 130；QEMU 的 pid 打在启动行里，被 SIGKILL 这种接不住
的方式打断时按 pid 收。

证据落在哪：红靴不论带不带 --keep-log 都把定名的那几张截屏（base、app、hold、retap、
taps、desk、app2、input、input1、input2、input3）转成 PNG 留在靴目录里，并连同 serial.log、
result.json、cmd.txt 另存一份到 --image 所在目录旁的 gui-prod-smoke-red/<时间戳>/boot-<n>/
（--red-dir 可改；缺省 run 目录在 /tmp 下会被清盘，红靴的像素证据不能只留在那儿）；
--keep-log 另留轮询帧。
"""
from __future__ import annotations

import argparse
import contextlib
import hashlib
import io
import json
import os
import platform
import random
import re
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import traceback
import zlib
from itertools import repeat
from operator import add, sub
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parent.parent


def write_vars_store(path) -> None:
    """每靴一份的固件变量存储：零状态加一条 Timeout = 0 的种子（tools/mkvars.py）。"""
    subprocess.run([sys.executable, str(ROOT / "tools/mkvars.py"), str(path)], check=True)

PROG = "gui-prod-smoke"

# —— 串口标记（判语的单源；自检喂合成串口文本时也用这几条）——
RE_LAUNCH = re.compile(r"^LAUNCH ok(?![A-Za-z])", re.M)
# 启动器具备并启用输入路由时每进程打一行（建完窗、进帧循环之前）：有它 = 内容带里的指针与
# 键盘事件投给前台应用（简报 S5），门据此选 A5 的判法与要不要跑 --input 档。
# 串口不是按行原子的——别的进程的半行会粘在启动器这一行的前面（gui8 的串口里就有
# `launcher: fg enter … src=appdemo: window wid=` 这种两个进程写串一行的实例），所以启动器的
# 行不锚行首，只要求前面不是字母（防 `xlauncher: route on` 这种更长的词）；粘了前缀也认得。
RE_ROUTE = re.compile(r"(?<![A-Za-z_])launcher: route on(?![A-Za-z])")
# `eco: app <ID> it NN`：门点的那个应用的拉起行（两位十六进制实例号，后面不接十六进制位）。
RE_ECO_BAD = re.compile(r"^eco: app [A-Z]+ (recycle|evict|killed|no EOF|exit code)(?![A-Za-z])", re.M)
RE_NOWIN = re.compile(r"^app [A-Z]+: no win 10s", re.M)
# 文字引擎的观测面（2026-11-30 字体图标线，A10）：console=false 的图形应用把带下面标记的行经 svcmgr
# 当场转给串口（`app <ID>: <名>: …`）。「字库装上了」每个应用启动时一行——正向标记：门据此断言每个点开的
# 矢量应用都装了字库，svcmgr 的转发本身坏了也在这里红；「文字退回点阵」「字库装不上」出现即红（启动器
# 自己的 `launcher: text bitmap fallback` 行直写串口，同一把尺）。终端经 berry-sdk UiSession 走系统
# 等宽矢量字库（Mono 缺字自动回落主字库），也在这把尺里（diag 前缀 `terminal`）。
MARK_TEXT_OK = "vector font ok"
RE_TEXT_BAD = re.compile(r"text bitmap fallback|vector font bad")
VECTOR_APPS = ("BROWSER", "CAMERA", "FILES", "MMS", "CONTACTS", "PHOTOS", "SETTINGS", "TERMINAL")


def re_app_it(app: str) -> "re.Pattern[str]":
    """应用 app 的拉起行正则（ID 只许大写字母，防注入到正则里）。"""
    if not re.fullmatch(r"[A-Z]+", app):
        raise SmokeError(f"应用 ID 只许大写字母：{app!r}")
    return re.compile(rf"^eco: app {app} it [0-9A-Fa-f]{{2}}(?![0-9A-Fa-f])", re.M)


# 致命行：名 + 正则；名进 FAIL 文案与 result.json。
FATAL = (
    ("KERNEL PANIC", re.compile(r"KERNEL PANIC")),
    ("=== EXCEPTION", re.compile(r"^=== EXCEPTION", re.M)),
    ("G1.5: kill", re.compile(r"^G1\.5: kill", re.M)),
    ("launcher died", re.compile(r"launcher died")),
    ("guifbd: sample mismatch", re.compile(r"guifbd: sample mismatch")),
    # 启动器的 SUBMIT 连续抢不到仲裁、让位重试到帽之后走「诊断加 park」：进程不死、帧循环不再跑，
    # 三键与图标全无反应（相机这类连续出帧的应用在前台一两分钟后撞得到）——`launcher: submit busy … 帽到点` 就是它的串口特征
    # （GUI 根修第二轮后半之前的启动器）。之后的启动器把让位到帽改成丢帧（`submit busy: frame dropped`，不是致命行）、
    # 把 fail 改成非零退出交 svcmgr 监督重启，到帽的只剩帧回调等待那一处（`launcher: frame callback busy … 帽到点`）——
    # 所以这一条认的是「启动器自己的 busy 等待到了帽」：旧形与新形都咬得住，不限定是哪一处 busy。
    # 形 = `launcher: <小写词> busy（…）: 帽到点`（应用壳 busy_step 的 fail 文案 `{what}: 帽到点`，what 以 busy 结尾再接括注）：
    # `launcher: ` 与 `busy` 之间只许小写字母与空格、`busy` 与 `: 帽到点` 之间不许再有冒号——别的进程的到帽行
    # （gui-wmd 与应用壳自己的 `…: 帽到点`）粘在启动器普通行后面时，行里多出 `<tag>:` 这一截，就不算启动器的行
    # （宽形 `launcher: .*帽到点` 会把它误判成启动器停摆）。不锚行首（粘了别的进程的半行也要认得，见 RE_ROUTE）。
    ("launcher 停摆", re.compile(r"(?<![A-Za-z_])launcher: [a-z ]+busy[^:：]*[:：] ?帽到点")),
)

# 启动链楔死签名（只记不断）：LAUNCH ok 之前，用户态任务被内核报 STUCK-W 且 age ≥ WEDGE_MIN_S，
# 或 gui-inputd 等 wm 应答的安静段 ≥ WEDGE_MIN_S。tcg 生产形上 115 到 275 秒后自愈的靴与停在
# APPUI ok 之后 300 秒的停摆靴是同一种病（svcmgr 拉 APPTOMB 那一步卡住，svcmgr_pager 与
# user_child 同时卡）；干净靴的 STUCK-W 点名的是内核线程（dpg_pager、dpg_flt、it_mid）、安静段十几秒。
WEDGE_MIN_S = 60
RE_STUCK_USER = re.compile(r"STUCK-W '(user_[A-Za-z0-9_]+)'.*?\bage=(\d+)s")
RE_QUIET = re.compile(r"wm WAIT 安静段（(\d+)s 无应答）")
# 启动器重启帽用尽（只记不断）：svcmgr 对启动器的致命退出有一次重启帽，第二次退出不再重拉、打一行
# `eco: launcher restart cap exhausted`——桌面从此停在最后一帧、三键与图标全无反应，这一行是用户看得见的停摆在串口上
# 唯一的「不再试」证据（简报 S6）。第一次退出由 A2 的 launcher died 判红（重启是最后的恢复路，不是常态）；这一行只让
# WARN、result.json 与 FAIL 行点名「重启帽已用尽」。非标记行、每靴至多一次；不锚行首（同 RE_ROUTE）。
RE_RESTART_CAP = re.compile(r"(?<![A-Za-z_])eco: launcher restart cap exhausted(?![A-Za-z])")
# 合并树（GUI 根修第二轮后半之后）串口里新增的常态行：门认得它们、不当致命行也不当 eco 坏行——
# `launcher: submit busy（present 单飞让位重试）`（首忙一行）与 `launcher: submit busy: frame dropped`（让位到帽改丢帧，帽 12 行）、
# `launcher: feeders full, oldest evicted`（轮换开着超过四个不同应用时让位，设计内）、
# `gui-wmd: 让位放行 ch=… wait_ms=…` 与 `gui-wmd: 让位弃置 ch=…（通道已摘）`（相机前台每靴几百行）、
# `eco: launcher restart`（启动器死过一次之后的重启装配失败，只在 launcher died 之后出现——那一条已经红）。
KNOWN_LINES = (
    "launcher: submit busy（present 单飞让位重试）",
    "launcher: submit busy: frame dropped",
    "launcher: feeders full, oldest evicted",
    "gui-wmd: 让位放行 ch=524304 wait_ms=0",
    "gui-wmd: 让位弃置 ch=196619（通道已摘）",
    "eco: launcher restart",
    # 图形应用装上字库的那一行，经 svcmgr 稳态转发带 `app <ID>: ` 前缀到串口（每个应用启动时一行，A10 的正向标记）。
    "app SETTINGS: settings: vector font ok bytes=1668756",
    "app MMS: mms: vector font ok bytes=1668756",
)

# —— 判据阈值与帽（秒）——
PIX_THR = 16            # 任一通道差大于此值的像素算「变化」
OPEN_MIN = 0.30         # A3 / A7 / 「窗还在」：内容带对桌面变化占比下限
HOLD_MAX = 0.02         # A4 / A5（浏览器）/ A6：变化占比上限
BANDS_MIN = 0.50        # A11：出窗后两条带归应用——三块采样对桌面基线的变化占比下限
BOOT_CAP = {"hvf": 120.0, "tcg": 300.0}
SETTLE_S = 5.0          # 到桌面后、拍基线前睡的秒数（真实桌面没有 click ready 行）
OPEN_CAP_S = 10.0       # 点图标后等出窗的帽
APP_SETTLE_S = 1.5      # A3 过后、拍 A4 参照前再等的秒数
HOLD_S = 65.0           # 跨分钟沿再等
BACK_CAP_S = 3.0        # 每按一下返回键后等桌面回来的帽
BACK_MAX_TAPS = 3       # A6：返回键至多按几下——返回键先退应用内的一级，A5 那两下投给前台应用、可能把应用点进二级页
TAP_GAP_S = 1.0         # 连点两下之间
TAP_SETTLE_S = 2.0      # 连点后、拍屏前
RETAP_SETTLE_S = 1.0    # 再点图标后、拍屏前
REOPEN_SETTLE_S = 1.0   # 重开拍屏后、收靴前
CLICK_GAP_S = 0.05      # 单击三批之间的间隔（进的是客机量到的按住时长，见 QmpClient.click）
POLL_S = 0.25           # 等串口标记的轮询间隔
GUARD_STEP_S = 1.0      # 长等待（65 秒）期间看串口的间隔
BASE_RETRY_S = 3.0      # 基线帧等到「是这块显示的帧」为止的帽
# —— 输入档（A9，只在 --input）与静置档 ——
# 键盘档判的是看得见的结果，不是像素数：敲完一段之后，从参考帧的提示行起屏上正好三行文字——提示行成了命令行、下面
# 多出输出行与新提示行。旧判据「应用有效区变化像素 ≥ 150」没有牙：集成头 ba41e41a5 的镜像（img-int-03、img-int-04）
# 在最快节奏下 282 键丢 213（终端车道 2026-11-28 的读数），空格、回车与字母一起丢——`echo hi` 打成 `echohi`、长串
# 打成 `ecpqrsxyz`，屏上是 `bsh: ecpqrsxyz: not found` 的报错行或根本没有输出行，这一档照样 PASS（实读 1000 像素；
# 好终端 1248）。所以判据换成三样：三行都在、输出行不是报错行、最快节奏那段输出行的墨迹宽度不短。旧读数 input_px
# 仍记进 result.json。
# 敲三段：第一段 `echo hi` 加回车（缺省节奏）只证回车到达、空格与 echo 前缀没丢、输出行出来了——参数里丢字母看不见
# （h 丢了打成 echo i 照样三行齐），参数丢键由长串的两段负责。第二段 `echo ` 加三十个小写字母加回车（缺省节奏）定期望：
# 它输出行的墨迹宽度就是期望，自己也有显示无关的下限——`bsh> echo ` 十格的墨迹宽（命令行墨迹宽减输出行墨迹宽：竖屏
# 160、横屏 80）是显示无关的量，输出行墨迹宽不许少于它的 TYPE_CAL_RATIO 倍（27 格：丢三个以上字母就红，期望才可信）。
# 第三段同一串再敲一遍（最快节奏：键与键之间不睡，按下、抬起、下一键只隔 QMP 往返的几毫秒，与真实 VNC 键盘同一种
# 压力），两样判：命令行墨迹宽度与第二段相等（同一串——丢一个或重一个字母都红，零容忍）、输出行墨迹宽度不许短于
# 期望减 TYPE_DROP_CELLS 格（格宽 = 前缀墨迹宽 / PREFIX_CELLS；竖屏 474 − 40 = 434、横屏 237 − 20 = 217——丢两个过、
# 三个红；下限从格宽推不从比例推，换字换字体不会翻）。回车丢了就只有命令行（一行），空格或 echo 的字母丢了输出行
# 就是报错行——这两样由三行计数与起头对拍咬住。前提：参考帧的最后一行文字是提示行——终端在应用有效区上半只画文字行，
# 没有状态行一类的装饰（集成头 ba41e41a5 与终端车道的修复镜像上核过）。现在最快节奏那段在修复镜像（wip/g4-typing，
# 282 键丢 2 到 7，归启动器 feeder）上会偶红的是回车、空格或 echo 前缀的丢键，或命令行里任何一个参数字母的丢键或
# 重复（零容忍）；缺省节奏长串段参数字母一次丢三个以上也红，丢一两个看不见。启动器修好后把输出行下限收到等式、
# 连重复一起判（独立复核的裁决）。
INPUT_KEYS = {"TERMINAL": "echo hi\n"}                  # 键盘档第一段（缺省节奏）；在 INPUT_KEYS 里的应用走敲字档
INPUT_FAST = "echo abcdefghijklmnopqrstuvwxyzabcd\n"    # 长串：echo 加三十个小写字母加回车（36 键；参数不以 b、s 起头）
FAST_GAP_S = 0.0          # 最快节奏：键与键之间不睡（缺省节奏是 KEY_GAP_S）
PREFIX_CELLS = 10         # `bsh> echo ` 的格数：缺省节奏那段命令行墨迹宽减输出行墨迹宽就是它的墨迹宽（竖屏 160、横屏 80）——显示无关的量
TYPE_CAL_RATIO = 2.7      # 缺省节奏长串段的输出行墨迹宽 ≥ 此值 × 前缀墨迹宽（27 格：三十个字母容两个丢键、丢三个红——期望本身先要可信）
TYPE_DROP_CELLS = 2.5     # 最快节奏段的输出行墨迹宽 ≥ 期望 − 此值 × 格宽（期望减 2.5 格：丢两个过、三个红；竖屏 474 − 40 = 434、横屏 237 − 20 = 217）
INK_THR = 40              # 像素亮度 (299R+587G+114B)/1000 大于此算墨：终端黑底、字亮度 178（提示符）与 224（命令与输出）；起头比较另按行峰值归一化（见 row_head）
ROW_HEAD_COV_PCT = 20     # 起头比较的覆盖阈值（峰值墨亮的百分之几）：矢量抗锯齿下按行归一化，白字/绿字同形同判
ROW_MERGE_GAP = 4         # 行带之间空行数不超过此就并成一行：光标下划线落在提示行字底之下 2 行（竖屏行距 32、字高 20 到 22、行间空 10）
ROW_THIN_H = 4            # 这么薄（不超过 4 行）的带紧跟一条文字带、空隙不超过两倍 ROW_MERGE_GAP 时当光标或下伸部的碎片并进去
HEAD_W = 24               # 「起头」窗口的宽（像素）：竖屏 1.5 格、横屏约 3 格——盖住提示符前两三个字，盖不到第四格（bsh> 与 bsh: 只差第四格）
HEAD_H = 24               # 「起头」窗口的高（像素）上限；实取两行里较矮那一行的高与它的较小者
INPUT_STABLE_PX = 150     # 敲字之前等画面稳的阈值：连续两张同尺寸帧在应用有效区的变化像素少于它才算稳（不是判据）
INPUT_STABLE_CAP_S = 5.0  # 等稳的帽
SETTLE_POLL_S = 0.25      # 等稳时两张截屏之间的间隔
SHOT_POLL_S = 0.2         # poll_ratio（等出窗、等回桌面、等重开）与 base_shot 两张截屏之间的间隔
INPUT_SETTLE_S = 3.0      # 点一下或敲完一段之后、拍屏前再等的秒数
KEY_GAP_S = 0.06          # 缺省节奏：键按下之后与抬起之后各睡这么久（约每键 130 毫秒）
INPUT_APPS = ("BROWSER", "SETTINGS", "TERMINAL")   # 输入档各起一靴；键在 INPUT_KEYS 里的走键盘
# 敲字档的三段（按序）：(敲的字, 键间隔秒, 节奏名, 角色)。角色 first = 只判三行与起头；calibrate = 缺省节奏的长串，
# 输出行墨迹宽度当期望；fast = 最快节奏的长串，输出行墨迹宽度对期望的下限判。
INPUT_SEGS = (
    (INPUT_KEYS["TERMINAL"], KEY_GAP_S, "缺省节奏", "first"),
    (INPUT_FAST, KEY_GAP_S, "缺省节奏", "calibrate"),
    (INPUT_FAST, FAST_GAP_S, "最快节奏", "fast"),
)
RED_DIRNAME = "gui-prod-smoke-red"
NAMED_SHOTS = ("base", "app", "hold", "retap", "taps", "desk", "app2", "input", "input1", "input2", "input3")  # 红靴必留的定名截屏

# —— 内容带：显示中央那块，横向 10% 到 90%、纵向 15% 到 90%（按截屏的实际宽高算：
#    竖屏 1080 的帧缓存宽是 1088，截屏比显示宽多 8 列）——
BAND_X0, BAND_X1, BAND_Y0, BAND_Y1 = 0.10, 0.90, 0.15, 0.90

# —— 显示表：坐标是显示坐标（QMP input-send-event 的绝对坐标按显示宽高归一）——
# 竖屏 1080×1920 真实桌面：网格第一行 Browser (157,253)、Camera (415,253)、
# Files (672,253)、Messages (930,253)；dock Contacts (157,1678)、Photos (415,1678)、
# Settings (672,1678)、Terminal (930,1678)；三键 back (270,1852)、home (540,1852)、
# recents (815,1852)。横屏 800×600 两行网格（第二轮前半起 dock 应用进了网格）：第 0 行
# Browser (93,81)、Camera (297,81)、Contacts (501,81)、Files (703,81)；第 1 行 Messages
# (93,170)、Photos (297,170)、Settings (501,170)、Terminal (703,170)；返回键按导航带高 44
# 推算约 (280,570)。查不到的尺寸拒跑；应用在该尺寸下没有坐标也拒跑。sb_h、nav_h 是状态栏与
# 导航带的高（应用窗有效矩形 = 夹在两者之间的整幅宽；键盘档的量测矩形，见 app_area_rect）：
# 竖屏 117/135 取自串口 `gui-wmd: win +` 的几何与 guifbd 的 o0=0,117+1088+1668，横屏 44/44 量自
# 集成镜像的截屏（状态栏底边 y=44、导航带顶边 y=556）。
# 「不变」只对浏览器成立（起始页静态），其余应用判「窗还在」——见头注。
STRICT_APP = "BROWSER"
APP_ORDER = ("BROWSER", "CAMERA", "FILES", "MMS", "CONTACTS", "PHOTOS", "SETTINGS", "TERMINAL")
DISPLAYS = {
    "1920x1080@60": {
        # 横屏 16:9（桌面档翻转）：真机档横屏——状态栏 24vp×3 = 72、导航带 40vp×3 = 120（显示模型单源
        # `berry_guiproto::display_spec`）；网格 6×2，首行 Browser (320,264)、Camera (576,264)、
        # Files (832,264)、Messages (1088,264)；dock Contacts (584,843)、Photos (835,843)、Settings
        # (1085,843)、Terminal (1336,843)；三键 back (688,1020)、home (960,1020)、recents (1232,1020)。
        # 坐标先按布局公式算、再在新镜像的截屏上核（2026-12-03 横屏适配）。
        "w": 1920, "h": 1080, "back": (688, 1020), "sb_h": 72, "nav_h": 120,
        "apps": {
            "BROWSER": (320, 264), "CAMERA": (576, 264), "FILES": (832, 264), "MMS": (1088, 264),
            "CONTACTS": (584, 843), "PHOTOS": (835, 843), "SETTINGS": (1085, 843), "TERMINAL": (1336, 843),
        },
    },
    "1080x1920@60": {
        "w": 1080, "h": 1920, "back": (270, 1852), "sb_h": 117, "nav_h": 135,
        "apps": {
            "BROWSER": (157, 253), "CAMERA": (415, 253), "FILES": (672, 253), "MMS": (930, 253),
            "CONTACTS": (157, 1678), "PHOTOS": (415, 1678), "SETTINGS": (672, 1678), "TERMINAL": (930, 1678),
        },
    },
    "800x600@60": {
        "w": 800, "h": 600, "back": (249, 566), "sb_h": 40, "nav_h": 67,
        "apps": {
            "BROWSER": (115, 146), "CAMERA": (257, 146), "FILES": (399, 146), "MMS": (541, 146),
            "CONTACTS": (191, 468), "PHOTOS": (330, 468), "SETTINGS": (469, 468), "TERMINAL": (608, 468),
        },
    },
}

# —— 数据盘约定（与 tools/gui8-smoke.py、tools/smoke.sh 同源）——
DISK_SEAL = b"BERRYOSVBLK!"
SMK_NAME11 = b"GUI8    SMK"

DEFAULT_IMAGE = "out/berryos.img"
DEFAULT_CODE = "/opt/homebrew/share/qemu/edk2-aarch64-code.fd"
DEFAULT_KERNEL_REL = "aarch64-unknown-none/debug/berry-kernel"
ENV_QEMU = "QEMU"


def log(msg: str) -> None:
    print(f"{PROG}: {msg}", flush=True)


def warn(msg: str) -> None:
    print(f"{PROG}: WARN: {msg}", file=sys.stderr, flush=True)


class SmokeError(RuntimeError):
    """可预期失败（带可选日志路径与断言号，main 统一打印尾部）。"""

    def __init__(self, msg: str, log_path: Path | None = None, tag: str | None = None):
        super().__init__(msg)
        self.log_path = Path(log_path) if log_path else None
        self.tag = tag


def tail_text(path: Path, n: int = 20) -> str:
    try:
        data = path.read_bytes()
    except OSError:
        return ""
    chunk = data[-65536:]
    lines = chunk.decode("utf-8", "replace").splitlines()
    out = []
    for line in lines[-n:]:
        out.append(line if len(line) <= 300 else line[:300] + " …<truncated>")
    return "\n".join(out)


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for blk in iter(lambda: f.read(1 << 20), b""):
            h.update(blk)
    return h.hexdigest()


# =====================================================================
# 截屏：PPM 读写与变化占比（纯函数，自检喂合成 PPM）
# =====================================================================


def read_ppm(path: Path) -> tuple[int, int, bytes]:
    """读 QEMU screendump 的 P6 PPM：返回 (宽, 高, RGB 字节)。"""
    try:
        data = Path(path).read_bytes()
    except OSError as e:
        raise SmokeError(f"截屏读不出：{path}（{e}）") from e
    m = re.match(rb"P6\s+(\d+)\s+(\d+)\s+(\d+)\s", data)
    if not m:
        raise SmokeError(f"截屏不是 P6 PPM：{path}（头 {data[:16]!r}）")
    w, h = int(m.group(1)), int(m.group(2))
    px = data[m.end():m.end() + w * h * 3]
    if len(px) < w * h * 3:
        raise SmokeError(f"截屏像素不足：{path}（{len(px)} < {w * h * 3}）")
    return w, h, px


def write_ppm(path: Path, w: int, h: int, px: bytes) -> None:
    Path(path).write_bytes(("P6\n%d %d\n255\n" % (w, h)).encode() + bytes(px))


def clip_rect(rect, w: int, h: int) -> tuple[int, int, int, int]:
    """矩形夹进画面；全在画面外返回零面积。"""
    x, y, rw, rh = (int(v) for v in rect)
    if rw <= 0 or rh <= 0:
        return (0, 0, 0, 0)
    x0, y0 = max(0, x), max(0, y)
    x1, y1 = min(w, x + rw), min(h, y + rh)
    if x1 <= x0 or y1 <= y0:
        return (0, 0, 0, 0)
    return (x0, y0, x1 - x0, y1 - y0)


def band_rect(w: int, h: int) -> tuple[int, int, int, int]:
    """内容带矩形（x, y, 宽, 高）：显示中央那块。"""
    x0, x1 = int(round(w * BAND_X0)), int(round(w * BAND_X1))
    y0, y1 = int(round(h * BAND_Y0)), int(round(h * BAND_Y1))
    return (x0, y0, x1 - x0, y1 - y0)


def app_area_rect(w: int, h: int, sb_h: int, nav_h: int) -> tuple[int, int, int, int]:
    """应用有效区矩形（x, y, 宽, 高）：状态栏之下、导航带之上、整幅宽（简报 S4 的应用窗有效矩形）。

    键盘档的量测矩形：终端的字贴着左边缘、落在顶部，内容带裁得掉；状态栏的时钟每分钟换字，
    所以状态栏必须排除在外（截屏宽可能比显示宽多几列，宽按截屏实际宽算）。
    """
    return (0, sb_h, w, max(1, h - sb_h - nav_h))


def band_probe_rects(w: int, h: int, prof: dict) -> tuple[tuple[int, int, int, int], ...]:
    """A11 的三块采样矩形（顶带一块、底带两块；x, y, 宽, 高），都避开系统栏自己的符号。

    顶带那一块在时钟与右侧图标之间（宽的四分之一到一半）；底带两块在返回键与主页键之间、主页键与
    多任务键之间——三键以主页键为心对称（主页键在宽的中点，键距 = 中点减返回键横坐标，每块取
    键距的三成到七成）。两档真显示的键面宽度（竖屏 96、横屏 44）都不到键距的四成，两块不碰键。
    显示表里的返回键落在中点上（键距为零——自检的小假屏就是这样）时，底带两块退到中点两侧各
    六分之一宽处。"""
    top = (w // 4, 0, w // 4, prof["sb_h"])
    span = w // 2 - prof["back"][0]
    if span >= 8:
        xs = (prof["back"][0] + (span * 3) // 10, w // 2 + (span * 3) // 10)
        rw = max(1, (span * 4) // 10)
    else:
        xs = (w // 2 - w // 6, w // 2 + w // 6)
        rw = max(1, w // 12)
    nav = prof["nav_h"]
    return (top, (xs[0], h - nav, rw, nav), (xs[1], h - nav, rw, nav))


def bands_owned(base, app, prof: dict) -> dict:
    """A11 的读数：三块采样矩形里应用画面对桌面基线的变化占比（键：top、gap_l、gap_r）。"""
    names = ("top", "gap_l", "gap_r")
    return {n: changed_ratio(base, app, r) for n, r in zip(names, band_probe_rects(base[0], base[1], prof))}


def _rect_bytes(px: bytes, w: int, rect) -> bytes:
    x, y, rw, rh = rect
    rows = []
    for yy in range(y, y + rh):
        o = (yy * w + x) * 3
        rows.append(px[o:o + rw * 3])
    return b"".join(rows)


def _diff_table(thr: int) -> bytes:
    """查表：下标 = a − b + 255；值 1 = |a − b| > thr。"""
    return bytes(1 if abs(i - 255) > thr else 0 for i in range(511))


def _changed_in_rect(ra: bytes, rb: bytes, thr: int) -> int:
    """两段等长 RGB 字节里，任一通道差大于 thr 的像素个数（逐通道查表，C 层迭代）。"""
    get = _diff_table(thr).__getitem__
    masks = (
        bytes(map(get, map(add, map(sub, ra[0::3], rb[0::3]), repeat(255)))),
        bytes(map(get, map(add, map(sub, ra[1::3], rb[1::3]), repeat(255)))),
        bytes(map(get, map(add, map(sub, ra[2::3], rb[2::3]), repeat(255)))),
    )
    return sum(map(max, *masks))


def changed_ratio(a, b, rect, thr: int = PIX_THR) -> float:
    """两张同尺寸截屏在矩形内的变化像素占比（任一通道差 > thr）。

    a、b 各是 (宽, 高, RGB 字节)。矩形夹进画面；分母是夹后的像素数；分母为零返 0.0。
    """
    wa, ha, pa = a
    wb, hb, pb = b
    if (wa, ha) != (wb, hb):
        raise SmokeError(f"两张截屏尺寸不同：{wa}x{ha} 与 {wb}x{hb}")
    r = clip_rect(rect, wa, ha)
    if r[2] <= 0 or r[3] <= 0:
        return 0.0
    sa, sb = _rect_bytes(pa, wa, r), _rect_bytes(pb, wb, r)
    if sa == sb:
        return 0.0
    return _changed_in_rect(sa, sb, thr) / (r[2] * r[3])


def changed_pixels(a, b, rect, thr: int = PIX_THR) -> int:
    """两张同尺寸截屏在矩形内的变化像素个数（与 changed_ratio 同一个「变化」定义，只差不除分母）。"""
    wa, ha, pa = a
    wb, hb, pb = b
    if (wa, ha) != (wb, hb):
        raise SmokeError(f"两张截屏尺寸不同：{wa}x{ha} 与 {wb}x{hb}")
    r = clip_rect(rect, wa, ha)
    if r[2] <= 0 or r[3] <= 0:
        return 0
    sa, sb = _rect_bytes(pa, wa, r), _rect_bytes(pb, wb, r)
    if sa == sb:
        return 0
    return _changed_in_rect(sa, sb, thr)


def text_zone_rect(w: int, h: int, sb_h: int, nav_h: int) -> tuple[int, int, int, int]:
    """敲字档数文字行的矩形（x, y, 宽, 高）：应用有效区的上半。门在一靴里最多往屏上留 7 行文字（起始提示行加三段各两行），
    竖屏上半容 26 行、横屏约 16 行；下半留给滚动条一类的装饰，不进计数。"""
    area_h = max(1, h - sb_h - nav_h)
    return (0, sb_h, w, max(1, area_h // 2))


def _ink_flags(row: bytes, thr: int = INK_THR) -> bytes:
    """一行 RGB 字节 → 每像素一个 0 或 1：亮度 (299R+587G+114B)/1000 大于 thr 记 1（C 层迭代）。"""
    r, g, b = row[0::3], row[1::3], row[2::3]
    lum = map(add, map((299).__mul__, r), map(add, map((587).__mul__, g), map((114).__mul__, b)))
    return bytes(map((thr * 1000).__lt__, lum))


def text_rows(shot, rect) -> list[tuple[int, int, int, int]]:
    """矩形里按亮度分出来的文字行：返回 [(y0, y1, x0, x1)]（含端点；x0、x1 是这一行的首墨列与末墨列）。

    有墨的扫描行连成带；带间空行数不超过 ROW_MERGE_GAP 的并成一行，薄带（高不超过 ROW_THIN_H）紧跟一条文字带、空隙
    不超过两倍 ROW_MERGE_GAP 的也并进去（提示行字底之下 2 行的光标下划线、字的下伸部掉的碎片）。
    紧凑字格 16px 的两行各可占 12px，间隙恰 4px；两条完整字带须分开。矩形夹进画面；零面积返回空表。
    """
    w, _h, px = shot
    x, y, rw, rh = clip_rect(rect, w, _h)
    if rw <= 0 or rh <= 0:
        return []
    bands: list[list[int]] = []
    cur: list[int] | None = None
    for yy in range(y, y + rh):
        o = (yy * w + x) * 3
        flags = _ink_flags(px[o:o + rw * 3])
        xa = flags.find(1)
        if xa < 0:
            if cur is not None:
                bands.append(cur)
                cur = None
            continue
        xb = x + flags.rfind(1)
        if cur is None:
            cur = [yy, yy, x + xa, xb]
        else:
            cur[1] = yy
            cur[2] = min(cur[2], x + xa)
            cur[3] = max(cur[3], xb)
    if cur is not None:
        bands.append(cur)
    merged: list[list[int]] = []
    for b in bands:
        if merged:
            gap = b[0] - merged[-1][1] - 1
            thin = (b[1] - b[0] + 1) <= ROW_THIN_H
            # S8x16 descenders leave only four blank scanlines between
            # full rows. Preserve the old cursor / broken-glyph merge rule.
            full_rows = (merged[-1][1] - merged[-1][0] + 1 >= 8 and b[1] - b[0] + 1 >= 8)
            if (gap <= ROW_MERGE_GAP and not full_rows) or (thin and gap <= 2 * ROW_MERGE_GAP):
                merged[-1][1] = b[1]
                merged[-1][2] = min(merged[-1][2], b[2])
                merged[-1][3] = max(merged[-1][3], b[3])
                continue
        merged.append(list(b))
    return [(m[0], m[1], m[2], m[3]) for m in merged]


def row_head(shot, band, h: int) -> bytes:
    """一行「起头」的点阵：从首墨列起 HEAD_W 列、从行顶起 h 行，有墨记 1（每行折成一个整数，小端 4 字节）。

    比较两行的起头就是比这个：提示行与它变成的命令行同以 bsh 起头、报错行 `bsh: …: not found` 也以 bsh 起头、回显行以
    参数的第一个字母起头。h 由调用方取两行里较矮那一行的高与 HEAD_H 的较小者——行高随字有下伸部、提示行还带着光标，
    窗口必须一样大才比得准。

    墨判按本行峰值墨亮归一化（覆盖 ≥ ROW_HEAD_COV_PCT%）：矢量抗锯齿的像素亮度随字色成正比，同一个字形在
    白字（亮度 224）与绿字（亮度 178）下固定阈值会切出不同的边缘点阵；归一化后同形同判，点阵实心像素
    （墨像素=峰值、底=0）仍与旧固定阈值同形。
    """
    w, hh, px = shot
    y0, y1, x0, x1 = band
    y1 = min(y1, hh - 1)
    x1 = min(x1, w - 1)
    pk = 0
    for yy in range(y0, y1 + 1):
        base = (yy * w + x0) * 3
        for i in range(x1 - x0 + 1):
            o = base + i * 3
            v = px[o] * 299 + px[o + 1] * 587 + px[o + 2] * 114
            if v > pk:
                pk = v
    out = bytearray()
    for yy in range(y0, min(y0 + h, hh)):
        v = 0
        for i, xx in enumerate(range(x0, min(x0 + HEAD_W, w))):
            o = (yy * w + xx) * 3
            if pk and (px[o] * 299 + px[o + 1] * 587 + px[o + 2] * 114) * 100 >= pk * ROW_HEAD_COV_PCT:
                v |= 1 << i
        out += v.to_bytes(4, "little")
    return bytes(out)


def tail_shape_note(n_tail: int) -> str:
    """提示行起文字行数不是 3 时，按行数说形状（不说成因——成因要看屏）：只有一行是回车没到只剩命令行、一个键都没到，或参考帧
    末行本就不是提示行；两行是输出行没出或新提示行没出；零行是参考帧末行没了（滚屏或重画）；四行以上是输出不止一行。"""
    if n_tail == 1:
        return "——只有它自己这一行：回车没到只剩命令行、一个键都没到，或参考帧末行不是提示行"
    if n_tail == 2:
        return "——输出行没出或新提示行没出"
    if n_tail == 0:
        return "——参考帧末行没了（滚屏或重画）"
    return f"——多出 {n_tail - 3} 行，输出不止一行"


def width_floors(cal: dict) -> dict:
    """由缺省节奏长串段（定期望）的读数推显示无关的量（纯函数）：前缀墨迹宽 = 命令行墨迹宽 − 输出行墨迹宽（`bsh> echo `
    PREFIX_CELLS 格），格宽 = 前缀 / PREFIX_CELLS；缺省段自己的下限 = TYPE_CAL_RATIO × 前缀；最快节奏段的下限 = 期望（缺省段
    输出行墨迹宽）− TYPE_DROP_CELLS × 格宽。竖屏真读数（输出 474、命令行 634）→ 前缀 160、格宽 16、下限 432 / 434；横屏
    （237、317）→ 80、8、216 / 217。"""
    prefix = cal["cmd_extent"] - cal["out_extent"]
    cell = prefix / PREFIX_CELLS
    return {"prefix": prefix, "cell_w": cell, "cal_floor": TYPE_CAL_RATIO * prefix,
            "fast_floor": cal["out_extent"] - TYPE_DROP_CELLS * cell}


def require_cal_width(cal: dict, what: str) -> dict:
    """缺省节奏长串段（定期望）的输出行墨迹宽不许少于 TYPE_CAL_RATIO × 前缀墨迹宽（显示无关）：它丢了字母，期望跟着缩、
    最快节奏段的门槛跟着放宽——期望本身先要可信。过了返回 width_floors 的读数。"""
    f = width_floors(cal)
    if not (cal["out_extent"] >= f["cal_floor"]):
        raise SmokeError(
            f"{what}：输出行墨迹宽 {cal['out_extent']} < {f['cal_floor']:g}（前缀 `bsh> echo ` 墨迹宽 {f['prefix']} × {TYPE_CAL_RATIO:g}）"
            "——缺省节奏就丢了三个以上字母，期望不可信", None, tag_of(what),
        )
    return f


def require_fast_width(fast: dict, cal: dict, f: dict, what: str) -> None:
    """最快节奏段对期望的两样判（纯函数）：命令行墨迹宽与缺省节奏段相等（同一串，零容忍——丢一个或重一个字母都红）；
    输出行墨迹宽不短于期望减 TYPE_DROP_CELLS 格。"""
    if fast["cmd_extent"] != cal["cmd_extent"]:
        raise SmokeError(
            f"{what}：命令行墨迹宽 {fast['cmd_extent']} ≠ 缺省节奏同串的 {cal['cmd_extent']}——最快节奏下命令行丢了或重了字母（零容忍）",
            None, tag_of(what),
        )
    if not (fast["out_extent"] >= f["fast_floor"]):
        raise SmokeError(
            f"{what}：输出行墨迹宽 {fast['out_extent']} < {f['fast_floor']:g}（期望 {cal['out_extent']} − {TYPE_DROP_CELLS:g} × 格宽 {f['cell_w']:g}）——丢了键",
            None, tag_of(what),
        )


def typing_verdict(ref, after, rect, what: str, min_extent: float | None = None, expect_extent: int | None = None) -> dict:
    """敲完一段之后对参考帧与敲后帧下判（A9 敲字档的判据，纯函数）：读数进返回的字典，不过抛 SmokeError（断言号是
    what 的，出错前已量到的读数挂在异常的 read 上）。

    ① 参考帧的最后一行文字是提示行（前提：终端在应用有效区上半只画文字行）；敲后从这一行起（含）正好三行文字——提示行
       成了命令行，下面多出输出行与新提示行（回车没到就只有命令行；输出不止一行也就不是 echo；文案按形状分开，
       见 tail_shape_note）；
    ② 命令行的起头与提示符同（提示行原地变成的）；输出行的起头与提示符不同——报错行 `bsh: …: not found` 与命令行同以
       bsh 起头，回显行以参数的第一个字母起头（参数不以 b、s 起头，见 INPUT_FAST）；
    ③ 给了 min_extent 时输出行的墨迹宽度（末墨列 − 首墨列 + 1）不小于它。
    """
    (wr, hr, _pr), (wa, ha, _pa) = ref, after
    if (wr, hr) != (wa, ha):
        raise SmokeError(f"{what}：截屏尺寸变了：敲后 {wa}x{ha}、参考 {wr}x{hr}", None, tag_of(what))
    read: dict = {}
    before = text_rows(ref, rect)
    read["rows_before"] = len(before)
    if not before:
        raise SmokeError(f"{what}：参考帧 {rect} 里没有文字行（终端没画出提示行就开敲了）", None, tag_of(what))
    y_prompt = before[-1][0]
    rows = text_rows(after, rect)
    tail = [b for b in rows if b[0] >= y_prompt]
    read.update(rows_after=len(rows), prompt_y=y_prompt, tail_rows=[list(b) for b in tail])
    if len(tail) != 3:
        e = SmokeError(f"{what}：从提示行（y {y_prompt}）起文字行 {len(tail)} 行，应恰 3 行（命令行、输出行、新提示行）{tail_shape_note(len(tail))}",
                       None, tag_of(what))
        e.read = read  # type: ignore[attr-defined]
        raise e
    cmd, out, prm = tail
    h_cp = min(HEAD_H, cmd[1] - cmd[0] + 1, prm[1] - prm[0] + 1)
    h_op = min(HEAD_H, out[1] - out[0] + 1, prm[1] - prm[0] + 1)
    read["cmd_head_eq_prompt"] = row_head(after, cmd, h_cp) == row_head(after, prm, h_cp)
    read["out_head_eq_prompt"] = row_head(after, out, h_op) == row_head(after, prm, h_op)
    read["out_extent"] = out[3] - out[2] + 1
    read["cmd_extent"] = cmd[3] - cmd[2] + 1
    read["prompt_extent"] = prm[3] - prm[2] + 1
    msg = None
    if not read["cmd_head_eq_prompt"]:
        msg = f"{what}：命令行（y {cmd[0]}）的起头与新提示行（y {prm[0]}）的提示符不同——不是提示行原地变成的命令行"
    elif read["out_head_eq_prompt"]:
        msg = (
            f"{what}：输出行（y {out[0]}，墨迹宽 {read['out_extent']}）以提示符 bsh 起头——是 `bsh: …: not found` 的报错行，"
            "命令没被认出来（空格或 echo 的字母丢了）"
        )
    elif min_extent is not None and not (read["out_extent"] >= min_extent):
        msg = f"{what}：输出行墨迹宽 {read['out_extent']} < {min_extent:g}" + (f"（期望 {expect_extent}）" if expect_extent is not None else "") + "——丢了键"
    if msg:
        e = SmokeError(msg, None, tag_of(what))
        e.read = read  # type: ignore[attr-defined]
        raise e
    return read


def changed_ratio_naive(a, b, rect, thr: int = PIX_THR) -> float:
    """逐像素直算的对照实现（只给自检对拍用，慢）。"""
    (wa, ha, pa), (wb, hb, pb) = a, b
    if (wa, ha) != (wb, hb):
        raise SmokeError(f"两张截屏尺寸不同：{wa}x{ha} 与 {wb}x{hb}")
    x, y, rw, rh = clip_rect(rect, wa, ha)
    n = changed = 0
    for yy in range(y, y + rh):
        row = yy * wa * 3
        for xx in range(x, x + rw):
            o = row + xx * 3
            n += 1
            if any(abs(pa[o + c] - pb[o + c]) > thr for c in range(3)):
                changed += 1
    return (changed / n) if n else 0.0


def require_at_most(r: float, cap: float, what: str, log_path: Path | None = None) -> None:
    if not (r <= cap):
        raise SmokeError(f"{what}：变化占比 {r:.4f} > {cap}", log_path, tag_of(what))


def require_at_least(r: float, floor: float, what: str, log_path: Path | None = None) -> None:
    if not (r >= floor):
        raise SmokeError(f"{what}：变化占比 {r:.4f} < {floor}", log_path, tag_of(what))


def tag_of(what: str) -> str:
    """断言号：文案形如 'A4 hold：…'，取冒号前的 'A4 hold'。"""
    return what.split("：", 1)[0] if "：" in what else what


# =====================================================================
# 串口判语（纯函数：文本进、结论出）
# =====================================================================


def serial_counts(text: str, app: str = STRICT_APP) -> dict:
    """一靴串口文本里各判语行的计数（自检与 result.json 共用）；「app it」数的是 app 的拉起行。"""
    c = {name: len(rx.findall(text)) for name, rx in FATAL}
    c["eco bad"] = len(RE_ECO_BAD.findall(text))
    c["no win"] = len(RE_NOWIN.findall(text))
    c["app it"] = len(re_app_it(app).findall(text))
    return c


def first_line(text: str, rx: "re.Pattern[str]") -> str:
    m = rx.search(text)
    return m.group(0) if m else ""


def boot_chain_wedge(text: str, min_s: int = WEDGE_MIN_S) -> dict | None:
    """启动链楔死签名（只记不断）：LAUNCH ok 之前，STUCK-W 点名 user_* 且 age ≥ min_s 的行、wm WAIT
    安静段 ≥ min_s 的行。返回 {"stuck": [[名字, 秒], …], "quiet_s": 秒或 None, "max_s": 最大的秒}；
    干净靴（没有一条过线）返回 None。LAUNCH ok 之后的不算（那之后卡住是别的事，归 A2 到 A8）。"""
    head = text.split("LAUNCH ok", 1)[0]
    stuck = [[m.group(1), int(m.group(2))] for m in RE_STUCK_USER.finditer(head) if int(m.group(2)) >= min_s]
    quiet = [int(m.group(1)) for m in RE_QUIET.finditer(head) if int(m.group(1)) >= min_s]
    if not stuck and not quiet:
        return None
    secs = [s for _n, s in stuck] + quiet
    return {"stuck": stuck, "quiet_s": max(quiet) if quiet else None, "max_s": max(secs)}


def wedge_note(w: dict | None) -> str:
    """楔死签名的一行文案（PASS 行与 WARN 行共用）。"""
    if not w:
        return ""
    who = "、".join(f"{n} {s}s" for n, s in w["stuck"])
    q = f"、wm 安静段 {w['quiet_s']}s" if w["quiet_s"] is not None else ""
    return f"启动链楔死 {w['max_s']}s（{who}{q}）后到了桌面"


def launcher_cap_exhausted(text: str) -> int:
    """`eco: launcher restart cap exhausted` 的行数（0 = 没出现）。只记不断。"""
    return len(RE_RESTART_CAP.findall(text))


def cap_note(n: int) -> str:
    """启动器重启帽用尽的一行文案（WARN 行与 FAIL 行共用）。"""
    if not n:
        return ""
    return f"启动器重启帽用尽（eco: launcher restart cap exhausted {n} 行——桌面停在最后一帧，归 input 与 svc）"


def known_lines_clean(text: str, app: str = STRICT_APP) -> bool:
    """合并树新增的常态行（KNOWN_LINES）逐条都不被当成致命行、eco 坏行或 no win（自检用）。"""
    return not any(serial_counts(text + line + "\n", app)[k] for line in KNOWN_LINES for k in (*[n for n, _ in FATAL], "eco bad", "no win"))


def verify_serial(text: str, log_path: Path | None = None, app: str = STRICT_APP, it_exact: int = 2) -> dict:
    """A2 与 A8：致命行零、eco 坏行零（含非零退出的 exit code）、no win 零、app 的 it 恰 it_exact 行。

    it_exact 缺省 2：一轮一点两开（A3 与 A7 各一行），再点图标与连点都不许多拉一个实例、
    返回键后也不许悄悄重拉；输入档的靴只点一次，传 1。返回计数。
    """
    c = serial_counts(text, app)
    for name, rx in FATAL:
        if c[name]:
            raise SmokeError(
                f"A2 fatal：串口出现 {name} {c[name]} 行：{first_line(text, rx)[:160]}",
                log_path, "A2 fatal",
            )
    if c["eco bad"]:
        raise SmokeError(
            f"A8 serial：串口出现 eco 坏行 {c['eco bad']} 行：{first_line(text, RE_ECO_BAD)[:160]}",
            log_path, "A8 serial",
        )
    if c["no win"]:
        raise SmokeError(
            f"A8 serial：串口出现 app <ID>: no win 10s {c['no win']} 行：{first_line(text, RE_NOWIN)[:160]}",
            log_path, "A8 serial",
        )
    if c["app it"] != it_exact:
        if c["app it"] == 0:
            raise SmokeError(
                f"A8 serial：整靴没有 eco: app {app} it 行（点击没有拉起 {app}）",
                log_path, "A8 serial",
            )
        raise SmokeError(
            f"A8 serial：整靴 eco: app {app} it 行 {c['app it']} 条，应恰 {it_exact}"
            f"（{'一点一开' if it_exact == 1 else '一轮一点两开'}；多了 = 多拉了实例，少了 = 没重开）",
            log_path, "A8 serial",
        )
    return c


def text_ok_rx(app: str) -> "re.Pattern[str]":
    """应用 app 经 svcmgr 转来的「字库装上了」那一行的正则（ID 只许大写字母）。不锚行首：串口不是
    按行原子的，别的进程的半行会粘在前面——只要求 `app ` 前面不是字母。"""
    re_app_it(app)  # ID 合法性同一把尺（只许大写字母）
    return re.compile(rf"(?<![A-Za-z_])app {app}: [a-z]+: {MARK_TEXT_OK}(?![A-Za-z])")


def verify_text_engine(text: str, apps: list[str], log_path: Path | None = None) -> dict:
    """A10 文字引擎：整靴串口里不许有 `text bitmap fallback` 或 `vector font bad`（文字退回点阵、字库
    装不上）；这一靴点开的每个矢量应用（[`VECTOR_APPS`]）都要有一行经 svcmgr 转来的
    `app <ID>: <名>: vector font ok`。后者是正向标记：转发坏了、应用没装字库，都在这里红，而不是
    「没人出事」就算过。返回 {"ok": 有标记行的矢量应用, "bad": 0}。"""
    bad = RE_TEXT_BAD.findall(text)
    if bad:
        first = next((ln for ln in text.splitlines() if RE_TEXT_BAD.search(ln)), "")
        raise SmokeError(
            f"A10 text：串口出现文字退回点阵或字库装不上 {len(bad)} 行：{first[:160]}",
            log_path, "A10 text",
        )
    missing = [a for a in apps if a in VECTOR_APPS and not text_ok_rx(a).search(text)]
    if missing:
        raise SmokeError(
            f"A10 text：整靴没有这几个应用经 svcmgr 转来的「{MARK_TEXT_OK}」行（字库没装上，或 svcmgr 的"
            f"稳态转发没有把它转出来）：{'、'.join(missing)}",
            log_path, "A10 text",
        )
    return {"ok": [a for a in apps if a in VECTOR_APPS], "bad": 0}


# =====================================================================
# 显示表 / 启动键 / QEMU 命令（纯函数）
# =====================================================================


def display_profile(display: str) -> dict:
    if display not in DISPLAYS:
        raise SmokeError(
            f"显示尺寸 {display!r} 不在坐标表里（现有：{', '.join(DISPLAYS)}）；"
            "坐标随 --display 查表，查不到就拒跑——新尺寸先量图标与三键的位置再加表"
        )
    return DISPLAYS[display]


def apps_for(display: str, app: str) -> list[str]:
    """这一趟要点的应用：`--app all` = 坐标表里该显示下有入口的全部应用（按 APP_ORDER），否则就那一个。"""
    prof = display_profile(display)
    if app == "all":
        return [a for a in APP_ORDER if a in prof["apps"]]
    if app not in prof["apps"]:
        have = ", ".join(a for a in APP_ORDER if a in prof["apps"])
        raise SmokeError(
            f"应用 {app!r} 在 {display} 的坐标表里没有入口（有入口的：{have}）——"
            "新应用先量图标位置再加表"
        )
    return [app]


def fw_cfg_keys(display: str, accel: str, rtc: int, boot_mode: str | None = None) -> list[tuple[str, str]]:
    """生产键（tools/berry/src/qemu.rs fwcfg_plan_with_boot_mode 同款）：accel 只在 hvf 时注入，TCG 不注；
    开机模式键只在给了 --boot-mode 时注入（不给 = 固件与装载器的缺省 splash）。"""
    if accel not in ("hvf", "tcg"):
        raise SmokeError(f"加速器只能是 hvf 或 tcg：{accel!r}")
    if boot_mode is not None and boot_mode not in ("splash", "verbose"):
        raise SmokeError(f"开机模式只能是 splash 或 verbose：{boot_mode!r}")
    keys = [("display", display)]
    if accel == "hvf":
        keys.append(("accel", "hvf"))
    keys += [("noktest", "1"), ("demo-face", "off"), ("rtc", str(rtc))]
    if boot_mode is not None:
        keys.append(("bootmode", boot_mode))
    return keys


def choose_accel(pref: str) -> tuple[str, str]:
    """auto 的裁决（有意与 tools/berry/src/qemu.rs auto_accel 不完全同款）：macOS arm64 用
    hvf，其余一律 tcg——生产门不收 kvm（--accel 词表只有 auto/hvf/tcg；Linux aarch64
    KVM 宿主在本脚本走 TCG，要覆盖 kvm 形得扩词表并另排验收）。"""
    if pref != "auto":
        if pref not in ("hvf", "tcg"):
            raise SmokeError(f"--accel 只能是 auto、hvf 或 tcg：{pref!r}")
        return pref, ""
    if sys.platform == "darwin" and platform.machine() == "arm64":
        return "hvf", "auto：macOS arm64 用 hvf（与 berry device start 同款裁决）"
    return "tcg", "auto：非 macOS arm64 用 tcg（到桌面帽 300 秒）"


def qemu_command(
    qemu: str, image: Path, code: str, vars_path: Path, disk: Path, ram: Path,
    serial: Path, sock: Path, display: str, accel: str, rtc: int, boot_mode: str | None = None,
) -> list[str]:
    """生产启动形的 QEMU 命令行（设备集与键同 berry device start）。"""
    fmt = "qcow2" if image.suffix == ".qcow2" else "raw"
    cmd = [
        qemu,
        "-machine", "virt,memory-backend=mem",
        "-accel", accel,
        "-cpu", "host" if accel == "hvf" else "cortex-a72",
        "-m", "256M",
        "-display", "none",
        "-monitor", "none",
        # 客机崩了不许自动重启把红靴洗成第二次启动。
        "-no-reboot",
        "-object", f"memory-backend-file,id=mem,size=256M,mem-path={ram},share=on",
        "-serial", f"file:{serial}",
        "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
        "-drive", f"if=pflash,format=raw,file={vars_path}",
        # 系统盘只读快照：绝不让门改镜像。
        "-drive", f"if=none,file={image},format={fmt},id=bb,snapshot=on",
        "-device", "qemu-xhci",
        "-device", "usb-storage,drive=bb",
        # inputd 与 guifbd 只认 virtio 1.0（mmio 传输层缺省 legacy）。
        "-global", "virtio-mmio.force-legacy=false",
        "-drive", f"if=none,id=dd,format=raw,file={disk},cache.writeback=off",
        "-device", "virtio-blk-device,drive=dd",
        "-device", "virtio-tablet-device",
        "-device", "virtio-keyboard-device",
        # 声明序 = 控制台序：virtio-gpu 先于 ramfb，screendump 的 0 号控制台才是 vgpu。
        "-device", "virtio-gpu-device",
        "-device", "ramfb",
    ]
    for k, v in fw_cfg_keys(display, accel, rtc, boot_mode):
        cmd += ["-fw_cfg", f"name=opt/berry/{k},string={v}"]
    cmd += ["-qmp", f"unix:{sock},server=on,wait=off"]
    return cmd


# =====================================================================
# 数据盘 / 镜像新鲜度
# =====================================================================


def create_data_disk(path: Path) -> None:
    """mkfat 默认 FAT12 盘 + LBA0 印章；不带哨兵（带了启动器进冒烟布局）。"""
    path = Path(path)
    if path.exists():
        raise SmokeError(f"数据盘已存在（拒绝覆盖）：{path}")
    mkfat = ROOT / "tools" / "mkfat.py"
    if not mkfat.is_file():
        raise SmokeError(f"缺 mkfat：{mkfat}")
    p = subprocess.run(
        [sys.executable, str(mkfat), str(path)], cwd=str(ROOT),
        capture_output=True, text=True,
    )
    if p.returncode != 0:
        raise SmokeError(f"mkfat 失败 rc={p.returncode}：{(p.stderr or p.stdout).strip()[:300]}")
    with path.open("r+b") as f:
        f.seek(0)
        f.write(DISK_SEAL)
    verify_data_disk(path)


def verify_data_disk(path: Path) -> None:
    """印章在席、哨兵不在（根目录落在盘头 64KiB 内：16 扇区保留区加卷头）。"""
    path = Path(path)
    if not path.is_file():
        raise SmokeError(f"数据盘缺席：{path}")
    head = path.read_bytes()[:65536]
    if head[:len(DISK_SEAL)] != DISK_SEAL:
        raise SmokeError(f"数据盘 LBA0 印章缺失/不符：{head[:len(DISK_SEAL)]!r}（{path}）")
    if SMK_NAME11 in head:
        raise SmokeError(f"生产门的数据盘带了哨兵 {SMK_NAME11!r}（那是冒烟布局）：{path}")


def manifest_sha(manifest: Path, entry: str = "/KERNEL.ELF") -> str | None:
    """out/manifest.txt 里某条目（如 /KERNEL.ELF、/INITRD.BIN）的 sha256（没有条目返回 None）。"""
    try:
        for line in manifest.read_text(encoding="utf-8", errors="replace").splitlines():
            parts = line.split()
            if len(parts) >= 3 and parts[0] == "item" and parts[1] == f"path={entry}":
                for p in parts[2:]:
                    if p.startswith("sha256="):
                        return p[len("sha256="):]
    except OSError:
        return None
    return None


def kernel_elf_path() -> Path | None:
    """工作树当前的 debug 内核 ELF（tools/paths.sh kernel；尊重 CARGO_TARGET_DIR）。"""
    sh = ROOT / "tools" / "paths.sh"
    if not sh.is_file():
        return None
    try:
        p = subprocess.run(
            ["bash", str(sh), "kernel"], cwd=str(ROOT), capture_output=True, text=True, timeout=60,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if p.returncode != 0:
        return None
    out = p.stdout.strip().splitlines()
    return Path(out[-1].strip()) if out else None


def check_image_freshness(
    image: Path, kernel: Path | None, rootfs: Path | None, manifest: Path | None,
) -> tuple[bool, str]:
    """镜像在不在、是不是比工作树里的内核与用户态旧。

    判据次序：镜像不在 = 不新鲜；manifest 在 = 逐条目对拍（/KERNEL.ELF 对现场内核 ELF、
    /INITRD.BIN 对现场 rootfs.cpio，任一条目对不上 = 陈旧，与 tools/image-fresh.sh 同判据
    ——launcher、guifbd 与八个应用都在 rootfs.cpio 里，只核内核会放过陈旧的用户态；manifest
    记了条目而现场找不到对应的源 = 陈旧）；manifest 没条目才比 mtime（镜像早于内核 ELF 或
    rootfs.cpio = 陈旧）；条目与源都没有 = 判不了，也拒跑（不拿判不了当新鲜）。
    """
    image = Path(image)
    if not image.is_file():
        return False, f"镜像不在：{image}"
    pairs = (("/KERNEL.ELF", kernel, "内核 ELF"), ("/INITRD.BIN", rootfs, "rootfs.cpio"))
    if manifest is not None and manifest.is_file():
        judged, goods = False, []
        for entry, src, label in pairs:
            want = manifest_sha(Path(manifest), entry)
            if want is None:
                continue
            judged = True
            if src is None or not Path(src).is_file():
                return False, (
                    f"镜像陈旧：{manifest} 记了 {entry} 的哈希，但现场找不到{label}"
                    f"（{src}）——先 just image 重烘，或把 CARGO_TARGET_DIR 指对"
                )
            have = sha256_file(Path(src))
            if want != have:
                return False, (
                    f"镜像陈旧：{manifest} 的 {entry} 哈希 {want[:16]}… 与现场{label} "
                    f"{have[:16]}…（{src}）对不上——改了内核或用户态还在跑旧镜像，先 just image"
                )
            goods.append(f"{entry} 对{label}")
        if judged:
            return True, f"新鲜：manifest {'、'.join(goods)} 哈希一致"
    if kernel is not None and Path(kernel).is_file():
        for src, label in ((kernel, "内核 ELF"), (rootfs, "rootfs.cpio")):
            if src is not None and Path(src).is_file() and image.stat().st_mtime < Path(src).stat().st_mtime:
                return False, (
                    f"镜像陈旧：{image} 比工作树里的{label}（{src}）旧——先 just image 重烘"
                )
        return True, f"新鲜：镜像不早于内核 ELF（{kernel}）与 rootfs.cpio"
    return False, (
        f"判不了新鲜度（无 manifest 条目、无内核 ELF）：{image}——拒绝跑：先 just image 重烘，"
        "或把 CARGO_TARGET_DIR 指到本树编内核的目录"
    )


def ppm_to_png(src: Path, dst: Path) -> bool:
    """screendump 的 PPM 转_png（纯标准库，留存证据用；转不了返回 False）。"""
    try:
        w, h, px = read_ppm(src)
    except SmokeError:
        return False
    rows = b"".join(b"\x00" + px[y * w * 3:(y + 1) * w * 3] for y in range(h))

    def chunk(t: bytes, d: bytes) -> bytes:
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(rows, 6))
        + chunk(b"IEND", b"")
    )
    Path(dst).write_bytes(png)
    return True


# =====================================================================
# QMP 客户端（unix socket；不占任何 TCP 端口）
# =====================================================================


class QmpError(SmokeError):
    pass


class QmpClient:
    def __init__(self, path: Path, timeout: float = 15.0):
        self.path = str(path)
        self.sock: socket.socket | None = None
        self.f = None
        self.n = 0
        last: Exception | None = None
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s.settimeout(15.0)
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
            raise QmpError(f"QMP 连接失败（{self.path}）：{last}")
        self.f = self.sock.makefile("rw", encoding="utf-8", newline="\n")
        greeting = self._read_json()
        if "QMP" not in greeting:
            raise QmpError(f"QMP greeting 缺失：{greeting!r}")
        self.execute("qmp_capabilities")

    def _read_json(self) -> dict:
        assert self.f is not None
        line = self.f.readline()
        if not line:
            raise QmpError("QMP EOF（QEMU 已退出？）")
        try:
            return json.loads(line)
        except json.JSONDecodeError as e:
            raise QmpError(f"QMP 非 JSON 行：{line!r}（{e}）") from e

    def execute(self, cmd: str, arguments: dict | None = None):
        assert self.f is not None
        self.n += 1
        req: dict = {"execute": cmd, "id": self.n}
        if arguments is not None:
            req["arguments"] = arguments
        self.f.write(json.dumps(req) + "\n")
        self.f.flush()
        while True:
            msg = self._read_json()
            if msg.get("id") == self.n:
                if "error" in msg:
                    err = msg["error"] or {}
                    raise QmpError(f"QMP {cmd} 被拒：{err.get('desc', json.dumps(err))}")
                return msg.get("return")
            # 异步事件与别人的应答静默跳过。

    def input_send(self, events) -> None:
        # 不传 device：本拓扑只有 unbound 的 virtio-tablet，广播即它；device= 是
        # QemuConsole 查找键，在 -display none 下会触发 QEMU 11 的 QOM 崩溃（gui8 判例）。
        return self.execute("input-send-event", {"events": events})

    def click(self, x: int, y: int, w: int, h: int) -> None:
        """三批单击：①abs 定位 ②btn down（带坐标）③btn up。批间隔 50 毫秒——批间隔
        进的是客机量到的按住时长，超过 450 毫秒被 berry-ui 判成长按不出 Click。"""
        ax = max(0, min(32767, int(round(x * 32768.0 / max(1, w)))))
        ay = max(0, min(32767, int(round(y * 32768.0 / max(1, h)))))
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
        for b in batches:
            self.input_send(b)
            time.sleep(CLICK_GAP_S)

    # 键名用 QEMU 的 qcode：字母数字原样，其余映射（与场景台 gui-scenario.py 同一张表）。
    QKEY = {
        " ": "spc", "\n": "ret", "-": "minus", "=": "equal", ",": "comma", ".": "dot", "/": "slash",
        ";": "semicolon", "'": "apostrophe", "[": "bracket_left", "]": "bracket_right",
        "\\": "backslash", "`": "grave_accent", "enter": "ret", "return": "ret", "backspace": "bksp",
        "escape": "esc",
    }

    def key_event(self, key: str, down: bool) -> None:
        """一个按键事件进 virtio-keyboard（qcode）。"""
        self.execute("input-send-event", {
            "events": [{"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": self.QKEY.get(key, key)}}}],
        })

    def tap_key(self, key: str, gap: float = KEY_GAP_S) -> None:
        """敲一键：按下、抬起，之后各睡 gap 秒。gap 为 0 就不睡——最快节奏（FAST_GAP_S），按下、抬起、下一键只隔 QMP 往返的
        几毫秒，与场景台 `"gap": 0` 同一种压力。"""
        self.key_event(key, True)
        if gap > 0:
            time.sleep(gap)
        self.key_event(key, False)
        if gap > 0:
            time.sleep(gap)

    def type_text(self, text: str, gap: float = KEY_GAP_S) -> None:
        """逐个敲一串可打印字符（换行当回车）；gap 透传给每一键。"""
        for ch in text:
            self.tap_key(ch, gap)

    def screendump(self, path: Path) -> None:
        # 不带 device：取 0 号控制台（virtio-gpu），就是用户看到的那一面。
        self.execute("screendump", {"filename": str(path)})

    def quit(self) -> None:
        try:
            self.execute("quit")
        except (QmpError, OSError):
            pass
        self.close()

    def close(self) -> None:
        for obj in (self.f, self.sock):
            try:
                if obj is not None:
                    obj.close()
            except OSError:
                pass
        self.f = None
        self.sock = None


# =====================================================================
# 串口日志观察器（增量读文件；只认写完的行）
# =====================================================================


class LogWatcher:
    """按字节增量读串口文件；只认以换行收尾的整行（末尾半行下一拍再看）。"""

    def __init__(self, path: Path):
        self.path = Path(path)
        self.pos = 0
        self.buf = b""
        self.lines: list[str] = []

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
        if not chunk:
            return
        parts = (self.buf + chunk).split(b"\n")
        self.buf = parts.pop()
        self.lines.extend(p.decode("utf-8", "replace") for p in parts)

    @property
    def text(self) -> str:
        return "\n".join(self.lines) + "\n"


# =====================================================================
# 一次 QEMU 启动：串口、QMP、截屏、生命周期
# =====================================================================


class Boot:
    def __init__(self, idx: int, args, run_dir: Path):
        self.idx = idx
        self.args = args
        self.dir = run_dir / f"boot-{idx}"
        self.dir.mkdir(parents=True, exist_ok=True)
        self.disk = self.dir / "data.img"
        self.ram = self.dir / "ram.bin"
        self.vars_path = self.dir / "vars.fd"
        # QMP 的 unix socket 路径有帽（macOS 104 字节）：放短临时目录，不放可能很长的 run 目录。
        self.sock_dir = Path(tempfile.mkdtemp(prefix="gui-prod-smoke-sock.", dir=args.tmp_dir))
        self.sock_path = self.sock_dir / "q.sock"
        self.log_path = self.dir / "serial.log"
        self.qemu_log_path = self.dir / "qemu.log"
        self.cmd_path = self.dir / "cmd.txt"
        self.log = LogWatcher(self.log_path)
        self.proc: subprocess.Popen[bytes] | None = None
        self.fh = None
        self.qmp: QmpClient | None = None
        self.t0 = time.monotonic()
        self.shots: dict[str, tuple[int, int, bytes]] = {}
        self.base_size: tuple[int, int] | None = None
        self.off_size: list[str] = []  # 与基线异尺寸的截屏（显示模式切换的残帧），只记账
        self.keys: list[str] = []      # 发过的键（输入档的证据）
        self.prof = display_profile(args.display)
        self.band: tuple[int, int, int, int] | None = None
        self.area: tuple[int, int, int, int] | None = None  # 应用有效区（输入档键盘档的量测矩形）

    def now(self) -> float:
        return time.monotonic() - self.t0

    def start(self) -> None:
        # 每靴新盘：空白 FAT12（mkfat 默认件）加印章，不带哨兵。上一趟若在起虚机前就断了，
        # 这里会剩一只草稿盘——它是本靴的临时件，先删再造（create_data_disk 自己拒绝覆盖）。
        if self.disk.exists():
            self.disk.unlink()
        create_data_disk(self.disk)
        # 每靴一份零状态 vars.fd（不继承上一靴的 BootOrder），头一页带 Timeout = 0 的种子
        # （tools/mkvars.py：固件不再每靴干等 5 秒）。
        write_vars_store(self.vars_path)
        if len(str(self.sock_path).encode()) >= 104:
            raise SmokeError(
                f"QMP socket 路径过长（{len(str(self.sock_path).encode())} 字节 ≥ 104）：{self.sock_path}"
                "——把 --tmp-dir 指到短路径", self.log_path, "A1 boot",
            )
        if self.sock_path.exists():
            self.sock_path.unlink()
        cmd = qemu_command(
            self.args.qemu, self.args.image, self.args.code, self.vars_path, self.disk,
            self.ram, self.log_path, self.sock_path, self.args.display, self.args.accel,
            int(time.time()), getattr(self.args, "boot_mode", None),
        )
        self.cmd_path.write_text(shlex.join(cmd) + "\n", encoding="utf-8")
        self.fh = self.qemu_log_path.open("wb")
        log(
            f"boot {self.idx}: QEMU 启动（{self.args.accel} {self.args.display}，serial→"
            f"{self.log_path.name}，QMP→{self.sock_path.name}，m=256M，display none）"
        )
        self.t0 = time.monotonic()
        self.proc = subprocess.Popen(
            cmd, stdin=subprocess.DEVNULL, stdout=self.fh, stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        # pid 打出来：被 SIGKILL 这种接不住的方式打断时，按这个 pid 收靴。
        log(f"boot {self.idx}: QEMU pid {self.proc.pid}")

    # —— 串口 ——
    def fatal_lines(self) -> list[str]:
        out = []
        for line in self.log.lines:
            for name, rx in FATAL:
                if rx.search(line):
                    out.append(f"[{name}] {line[:160]}")
        return out

    def check_fatal(self) -> None:
        """读一把串口，致命行落地即红，不等帽（每张截屏前、长等待的每一拍都调）。"""
        self.log.poll()
        self.guard()

    def guard(self) -> None:
        """致命行落地即红，不等帽。"""
        bad = self.fatal_lines()
        if bad:
            raise SmokeError(f"A2 fatal：串口出现致命行：{bad[0]}", self.log_path, "A2 fatal")

    def wait_launch(self, timeout: float) -> float:
        deadline = time.monotonic() + timeout
        started = time.monotonic()
        last_report = 0.0
        while True:
            self.log.poll()
            if RE_LAUNCH.search(self.log.text):
                t = self.now()
                log(f"boot {self.idx}: A1 boot: LAUNCH ok（{t:.1f}s）")
                return t
            self.guard()
            rc = self.proc.poll()
            if rc is not None:
                raise SmokeError(
                    f"A1 boot：QEMU 提前退出 rc={rc}（没等到 LAUNCH ok；看 {self.qemu_log_path}）",
                    self.log_path, "A1 boot",
                )
            now = time.monotonic()
            if now >= deadline:
                raise SmokeError(
                    f"A1 boot：{timeout:.0f}s 内没等到 LAUNCH ok（串口 {len(self.log.lines)} 行）",
                    self.log_path, "A1 boot",
                )
            if now - last_report >= 15.0:
                log(f"boot {self.idx}: A1 boot: {int(now - started)}s/{timeout:.0f}s 等 LAUNCH ok")
                last_report = now
            time.sleep(POLL_S)

    # —— QMP ——
    def qmp_connect(self) -> None:
        deadline = time.monotonic() + 20.0
        while True:
            if self.sock_path.exists():
                try:
                    self.qmp = QmpClient(self.sock_path)
                    return
                except QmpError:
                    pass
            if time.monotonic() >= deadline:
                raise SmokeError(f"QMP 口 20s 内没连上（{self.sock_path}）", self.log_path)
            time.sleep(0.2)

    def tap(self, pt: tuple[int, int]) -> None:
        assert self.qmp is not None
        self.qmp.click(pt[0], pt[1], self.prof["w"], self.prof["h"])

    def tap_key(self, key: str, gap: float = KEY_GAP_S) -> None:
        assert self.qmp is not None
        self.keys.append(key)
        self.qmp.tap_key(key, gap)

    def type_text(self, text: str, gap: float = KEY_GAP_S) -> None:
        # 逐键走 tap_key：每发一键都记进 self.keys（输入档的证据 keys_sent），不绕过。gap 透传给每一键。
        for ch in text:
            self.tap_key(ch, gap)

    def shot(self, tag: str) -> tuple[int, int, bytes]:
        # 每张截屏前先看串口：A3 到 A7 期间落地的致命行也红在 A2，不用等整靴末尾。
        self.check_fatal()
        return self._grab(tag)

    def _grab(self, tag: str) -> tuple[int, int, bytes]:
        assert self.qmp is not None
        ppm = self.dir / f"shot-{tag}.ppm"
        if ppm.exists():
            ppm.unlink()
        self.qmp.screendump(ppm)
        # screendump 返回后文件可能还在落盘：读到完整 PPM 为止，至多 2 秒。
        deadline = time.monotonic() + 2.0
        while True:
            try:
                s = read_ppm(ppm)
                break
            except SmokeError:
                if time.monotonic() >= deadline:
                    raise
                time.sleep(0.1)
        return self._keep(tag, s)

    def _keep(self, tag: str, s: tuple[int, int, bytes]) -> tuple[int, int, bytes]:
        if self.base_size is not None and s[:2] != self.base_size:
            # 与基线异尺寸的帧（QMP screendump 在显示模式切换那一瞬的残帧）：记一笔；轮询里当
            # 「还没到」跳过，稳定帧异尺寸才红（见 ratio 与 poll_ratio）。
            self.off_size.append(f"{tag}:{s[0]}x{s[1]}")
        self.shots[tag] = s
        return s

    def base_shot(self, retry_s: float | None = None) -> tuple[int, int, bytes]:
        retry_s = BASE_RETRY_S if retry_s is None else retry_s
        """基线帧：等到截屏是这块显示的帧（高 = 显示高、宽 ≥ 显示宽）为止，至多 retry_s 秒。"""
        deadline = time.monotonic() + retry_s
        n = 0
        while True:
            n += 1
            s = self.shot("base" if n == 1 else f"base-{n}")
            if s[1] == self.prof["h"] and s[0] >= self.prof["w"]:
                self.base_size = s[:2]
                self.shots["base"] = s
                return s
            if time.monotonic() >= deadline:
                self.base_size = s[:2]
                raise SmokeError(
                    f"A1 boot：基线截屏 {s[0]}x{s[1]} 不是显示 {self.prof['w']}x{self.prof['h']} 的帧"
                    f"（到桌面 {retry_s:.0f} 秒内扫描输出都没切到桌面模式；看 {self.log_path} 的 DISP ok / FB ok 行）",
                    self.log_path, "A1 boot",
                )
            time.sleep(SHOT_POLL_S)

    def wait_guarded(self, seconds: float) -> None:
        """长等待（65 秒跨分钟沿）：每一拍都看串口，致命行落地即红。"""
        deadline = time.monotonic() + seconds
        while True:
            self.check_fatal()
            rest = deadline - time.monotonic()
            if rest <= 0:
                return
            time.sleep(min(GUARD_STEP_S, rest))

    def ratio(self, a: str, b: str, what: str = "") -> float:
        """两张已存截屏在内容带里的变化占比；尺寸不同 = 显示模式被切了，红成 what 的断言号。"""
        assert self.band is not None
        sa, sb = self.shots[a], self.shots[b]
        if sa[:2] != sb[:2]:
            raise SmokeError(
                f"{what or 'A2 fatal'}：截屏尺寸变了：{b} 是 {sb[0]}x{sb[1]}、{a} 是 {sa[0]}x{sa[1]}"
                f"（显示模式被切了——应用或合成器改了扫描输出）",
                self.log_path, tag_of(what) if what else "A2 fatal",
            )
        return changed_ratio(sa, sb, self.band)

    def poll_ratio(self, ref: str, tag: str, cap_s: float, pred, what: str) -> tuple[str, float, float]:
        """拍屏直到对 ref 的变化占比满足 pred 为止（帽 cap_s 秒）；返回 (截屏标签, 占比, 用时)。

        中途每张都存成 shot-<tag>-<n>；最后一张记为 <tag>。与 ref 异尺寸的帧（显示模式切换
        那一瞬的残帧）当作「还没到」继续等并记账，它的占比不进判语：只有同尺寸的帧算出
        r ≥ 0 且满足判语才返回。帽到了：一张同尺寸的都没有就红成「截屏尺寸一直不是基线的」
        （断言号是 what 的）；有过同尺寸帧，就把最后一张同尺寸帧记为 <tag>、把它的占比交给
        调用方的判语去红（不拿 -1 当满足——A6 的判语是 ≤ 0.02，-1 会直接假过）。
        """
        assert self.band is not None
        t_start = time.monotonic()
        n = 0
        r = -1.0
        last_valid: tuple[str, float, float] | None = None
        while True:
            n += 1
            s = self.shot(f"{tag}-{n}")
            elapsed = time.monotonic() - t_start
            if s[:2] == self.shots[ref][:2]:
                r = changed_ratio(self.shots[ref], s, self.band)
                self.shots[tag] = s
                last_valid = (tag, r, elapsed)
                if pred(r):
                    return tag, r, elapsed
            if elapsed >= cap_s:
                if last_valid is None:
                    raise SmokeError(
                        f"{what}：{cap_s:.0f} 秒内截屏尺寸一直不是基线的（最后一张 {s[0]}x{s[1]}、"
                        f"基线 {self.shots[ref][0]}x{self.shots[ref][1]}）——显示模式被切了没切回来",
                        self.log_path, tag_of(what),
                    )
                return last_valid
            time.sleep(SHOT_POLL_S)

    def pixels(self, a: str, b: str, rect, what: str = "") -> int:
        """两张已存截屏在矩形 rect 内的变化像素数；尺寸不同 = 显示模式被切了，红成 what 的断言号。"""
        sa, sb = self.shots[a], self.shots[b]
        if sa[:2] != sb[:2]:
            raise SmokeError(
                f"{what or 'A2 fatal'}：截屏尺寸变了：{b} 是 {sb[0]}x{sb[1]}、{a} 是 {sa[0]}x{sa[1]}"
                f"（显示模式被切了——应用或合成器改了扫描输出）",
                self.log_path, tag_of(what) if what else "A2 fatal",
            )
        return changed_pixels(sa, sb, rect)

    def wait_stable(self, rect, cap_s: float, what: str, max_px: int) -> tuple[str, int]:
        """等到画面稳：连续两张同尺寸帧在 rect 内的变化像素 < max_px 为止（帽 cap_s 秒）。

        敲字（点一下）之前的参考帧要这样取：应用迟到的首画（bsh 的横幅、提示行）落进参考帧之后，
        就不会再被当成「敲出来的字」。每张存成 shot-<what 的标签>-<n>，最后一张同尺寸帧记为 tag。
        返回 (最后一张的标签, 最后一对的变化像素数)。帽到了还没稳也交最后一张（判语照旧）。
        """
        tag = "settle"
        t_start = time.monotonic()
        prev: tuple[int, int, bytes] | None = None
        n = 0
        while True:
            n += 1
            s = self.shot(f"{tag}-{n}")
            if prev is not None and s[:2] == prev[:2]:
                px = changed_pixels(prev, s, rect)
                if px < max_px:
                    self.shots[tag] = s
                    return f"{tag}-{n}", px
            if time.monotonic() - t_start >= cap_s:
                self.shots[tag] = s
                return f"{tag}-{n}", (changed_pixels(prev, s, rect) if prev is not None and prev[:2] == s[:2] else -1)
            prev = s
            time.sleep(SETTLE_POLL_S)

    def wait_text(self, rect, cap_s: float) -> tuple[str, int]:
        """等到矩形里至少有一行文字（终端把提示行画出来了）为止，帽 cap_s 秒；返回 (最后一张的标签, 行数)。

        等稳只证画面不动，不证提示行画出来了——黑屏也稳。敲字档的参考帧必须带提示行，所以等稳之后再看一眼：没有文字行
        就等（每张存成 shot-prompt-<n>）。帽到了还没有也交最后一张，判语照旧红成「参考帧里没有文字行」。
        """
        n = 0
        t_start = time.monotonic()
        while True:
            n += 1
            s = self.shot(f"prompt-{n}")
            rows = text_rows(s, rect)
            if rows or time.monotonic() - t_start >= cap_s:
                return f"prompt-{n}", len(rows)
            time.sleep(SETTLE_POLL_S)

    def stop(self) -> None:
        quit_sent = False
        if self.qmp is not None:
            self.qmp.quit()
            self.qmp = None
            quit_sent = True
        if self.proc is not None:
            # 从未连上 QMP 的早失败不必干等——直接 SIGTERM（只按自己手里的进程句柄）。
            if not quit_sent and self.proc.poll() is None:
                self.proc.terminate()
            try:
                self.proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                warn(f"boot {self.idx}: QMP quit 后 15s 未退 → SIGTERM")
                try:
                    self.proc.terminate()
                    self.proc.wait(timeout=10)
                except (ProcessLookupError, subprocess.TimeoutExpired):
                    warn(f"boot {self.idx}: SIGTERM 未退 → SIGKILL")
                    try:
                        self.proc.kill()
                        self.proc.wait(timeout=10)
                    except (ProcessLookupError, subprocess.TimeoutExpired):
                        pass
            self.proc = None
        if self.fh is not None:
            try:
                self.fh.close()
            except OSError:
                pass
            self.fh = None
        shutil.rmtree(self.sock_dir, ignore_errors=True)


# =====================================================================
# 一靴的断言流程
# =====================================================================


def _route_state(boot) -> bool:
    """这一靴的输入归不归应用：串口里有 `launcher: route on` 就归应用（启动器具备并启用输入路由，简报 S5）。"""
    boot.log.poll()
    return RE_ROUTE.search(boot.log.text) is not None


def _aged_wait(boot, idx: int, minutes: float) -> float:
    """--aged-minutes：到桌面后静置 N 分钟再点第一个应用（「新靴活、放久死」那一面）；每一拍都看串口。返回实际秒数。"""
    if minutes <= 0:
        return 0.0
    t0 = time.monotonic()
    log(f"boot {idx}: 静置 {minutes:g} 分钟（{time.strftime('%H:%M:%S')} 起）再点第一个应用")
    boot.wait_guarded(minutes * 60.0)
    dt = time.monotonic() - t0
    log(f"boot {idx}: 静置止（{time.strftime('%H:%M:%S')}，实际 {dt:.0f}s）")
    return dt


def red_dir_for(args) -> Path:
    """红靴证据的另存根目录：--red-dir，缺省 --image 所在目录旁的 gui-prod-smoke-red/。"""
    if getattr(args, "red_dir", None):
        return Path(args.red_dir)
    return Path(args.image).resolve().parent / RED_DIRNAME


def archive_red_boot(boot_dir: Path, res: dict, red_root: Path, stamp: str, poll_frames: bool = False) -> Path | None:
    """红靴证据另存到 <red_root>/<时间戳>/boot-<n>/：定名截屏 PNG、serial.log、result.json、cmd.txt；
    poll_frames 时连轮询帧（shot-<标签>-<序号>.png）一起——不带 --keep-log 的红靴只留了每个标签族最后一张。
    只给起过虚机的靴调（虚机没起过的靴目录里什么都没有，不另存）。

    缺省 run 目录在 /tmp 下会被清盘，一道靠像素断言的门不能把红靴的像素证据只留在那儿。
    另存失败不改变判定（只打一行、原件仍在靴目录）。
    """
    dst = Path(red_root) / stamp / Path(boot_dir).name
    try:
        dst.mkdir(parents=True, exist_ok=True)
        copied = []
        for name in ("serial.log", "cmd.txt"):
            src = Path(boot_dir) / name
            if src.is_file():
                shutil.copy2(src, dst / name)
                copied.append(name)
        for tag in NAMED_SHOTS:
            src = Path(boot_dir) / f"shot-{tag}.png"
            if src.is_file():
                shutil.copy2(src, dst / src.name)
                copied.append(src.name)
        if poll_frames:
            for src in sorted(Path(boot_dir).glob("shot-*.png")):
                if re.fullmatch(r"shot-[a-z0-9]+-\d+\.png", src.name):
                    shutil.copy2(src, dst / src.name)
                    copied.append(src.name)
        res["red_copy"] = str(dst)
        res["red_copy_files"] = copied + ["result.json"]
        write_json_atomic(dst / "result.json", res)
        return dst
    except OSError as e:
        warn(f"红靴证据另存失败（{e}）：原件在 {boot_dir}")
        res["red_copy"] = None
        return None


def fail_cap_note(boot, res: dict) -> str:
    """FAIL 行的尾注（run_one_boot 与 run_input_boot 共用）：红的那一刻串口里已经有 `eco: launcher restart cap exhausted`
    就点名「重启帽已用尽」，并记进 res（finish_boot 收尾时再读一遍，以多者为准）。这一行只在启动器第二次退出之后出现，
    而第一次退出的 `launcher died` 一落地门就红、红完就停虚机——所以它只落得上红靴；第二次退出还没发生就收靴的那种时序
    带不上，这是「致命行落地即红」的代价，不为等它拖靴。读串口失败只是少一句尾注，不改变判定。"""
    try:
        boot.log.poll()
        cap_n = launcher_cap_exhausted(boot.log.text)
    except Exception:  # noqa: BLE001
        return ""
    if not cap_n:
        return ""
    res["launcher_restart_cap"] = cap_n
    return f"；{cap_note(cap_n)}——只记不断"


def finish_boot(boot, res: dict, started: bool, args, app: str) -> None:
    """一靴的收尾（绿红同一套）：读尽串口、停虚机、截屏转 PNG、草稿件删掉、红靴落 result.json 并另存证据。"""
    try:
        boot.log.poll()
        res.setdefault("serial_lines", len(boot.log.lines))
        res.setdefault("serial_counts", serial_counts(boot.log.text, app))
        if boot.off_size:
            res["off_size_shots"] = boot.off_size
        res.setdefault("boot_ident", next((l for l in boot.log.lines if "BerryOS boot" in l), ""))[:90]
        # 启动器重启帽用尽（只记不断）：绿红同一套、只在这里记 WARN 与 result.json（FAIL 行的尾注在红分支的判定点打，PASS 行不带）——它只在
        # launcher died 之后出现，而 launcher died 是致命行，所以实际上只落在红靴里：绿靴的串口里没有它，红靴的那一行是用户
        # 看得见的停摆在串口上唯一的「不再试」证据（简报 S6）。
        cap_n = launcher_cap_exhausted(boot.log.text)
        if cap_n:
            res["launcher_restart_cap"] = cap_n
            warn(f"boot {res.get('boot')}: {cap_note(cap_n)}——只记不断")
    except Exception:  # noqa: BLE001
        pass
    boot.stop()
    # 截屏转 PNG 留存（PPM、vars.fd 与 256M 的 ram.bin 是草稿件，不留）：--keep-log 全转；
    # 红靴不论带不带 --keep-log 都转定名的那几张（NAMED_SHOTS，不含轮询帧）。
    for p in sorted(boot.dir.glob("shot-*.ppm")):
        stem = p.stem[len("shot-"):]
        if args.keep_log or (not res["ok"] and stem in NAMED_SHOTS):
            ppm_to_png(p, p.with_suffix(".png"))
    if not args.keep_log and not res["ok"]:
        # 轮询里就红的靴（A3、A6、A7）：定名截屏还没拍到，最后一张轮询帧就是像素证据——每个标签族留序号最大的那张。
        last_of: dict[str, tuple[int, Path]] = {}
        for p in boot.dir.glob("shot-*.ppm"):
            m = re.fullmatch(r"shot-(.+)-(\d+)\.ppm", p.name)
            if m and (m.group(1) not in last_of or int(m.group(2)) > last_of[m.group(1)][0]):
                last_of[m.group(1)] = (int(m.group(2)), p)
        for _n, p in last_of.values():
            ppm_to_png(p, p.with_suffix(".png"))
    for p in list(boot.dir.glob("*.ppm")) + [boot.vars_path, boot.ram]:
        try:
            p.unlink()
        except OSError:
            pass
    if not args.keep_log and res["ok"]:
        shutil.rmtree(boot.dir, ignore_errors=True)
        return
    res["boot_dir"] = str(boot.dir)
    if not res["ok"] and started:
        # 虚机没起过（造盘、建 sock 目录之前就红）不另存：靴目录里只有失败文案在门的输出里，另存
        # 出一只空气戳目录、清单里写着并不存在的 result.json 是假证据。
        archive_red_boot(boot.dir, res, red_dir_for(args), args.red_stamp, poll_frames=not args.keep_log)
    if started:
        # 虚机没起过（造盘、建 sock 目录之前就红）不落 result.json：失败文案在门的输出里，
        # 不往一只可能是上一趟留下的目录里写失败件。
        write_json_atomic(boot.dir / "result.json", res)


def run_one_boot(
    idx: int, app: str, args, run_dir: Path, total: int, boot_cls=None, round_no: int = 1,
) -> dict:
    """跑一靴（点应用 app），返回 result 字典；断言不过时字典里带 ok=False 与 fail/fail_tag，不抛。

    boot_cls 只给自检换成不起 QEMU 的假靴；真跑就是 Boot。
    """
    prof = display_profile(args.display)
    cap = BOOT_CAP[args.accel]
    icon = prof["apps"][app]
    res: dict = {
        "boot": idx, "boots": total, "round": round_no, "app": app, "accel": args.accel, "display": args.display,
        "image": str(args.image), "ok": False,
    }
    boot = (boot_cls or Boot)(idx, args, run_dir)
    started = False
    try:
        boot.start()
        started = True
        res["t_launch_s"] = round(boot.wait_launch(cap), 1)
        boot.qmp_connect()
        # 启动链楔死签名（只记不断）：到了桌面不等于干净到达。
        wedge = boot_chain_wedge(boot.log.text)
        if wedge:
            res["boot_chain_wedge"] = wedge
            warn(f"boot {idx}: {wedge_note(wedge)}——与停在 APPUI ok 之后的停摆靴同病，只记不断（归 kernel 与 svc）")
        aged = _aged_wait(boot, idx, args.aged_minutes)
        if aged:
            res["aged_s"] = round(aged)
        time.sleep(SETTLE_S)
        base = boot.base_shot()
        boot.band = band_rect(base[0], base[1])
        res["shot_size"] = [base[0], base[1]]
        res["band_rect"] = list(boot.band)
        # 输入归不归应用：有 `launcher: route on` 这一行就是归应用（S5）。A5 两步的判法跟着它走：
        # 归应用时再点图标那一下会投给前台应用（图标在内容带里），所有应用连浏览器一起判「窗还在」。
        route = _route_state(boot)
        res["route"] = route
        strict_hold = app == STRICT_APP
        strict_taps = app == STRICT_APP and not route
        log(
            f"boot {idx}: 基线 {base[0]}x{base[1]}，内容带 {boot.band}，{app} 图标 {icon}，"
            f"输入{'归应用（launcher: route on）' if route else '归启动器（串口无 launcher: route on）'}"
        )

        # A3 open：点应用图标，10 秒内内容带对基线变化 ≥ 0.3。
        boot.tap(icon)
        _, r, dt = boot.poll_ratio("base", "app", OPEN_CAP_S, lambda r: r >= OPEN_MIN, "A3 open")
        res["t_open_s"] = round(dt, 1)
        res["r_open"] = round(r, 4)
        require_at_least(r, OPEN_MIN, f"A3 open：点 {app} 后 {OPEN_CAP_S:.0f} 秒内内容带对基线", boot.log_path)
        # 过了再等一拍取稳定帧当 A4 的参照（首张越过阈值的可能是先出的底色）。
        time.sleep(APP_SETTLE_S)
        app_ref = boot.shot("app")
        res["r_app_ref"] = round(boot.ratio("base", "app", "A3 open"), 4)
        require_at_least(res["r_app_ref"], OPEN_MIN, f"A3 open：出窗 {APP_SETTLE_S:.1f} 秒后内容带对基线", boot.log_path)
        # A11 bands：应用铺到边，两条带归应用——还按避让模型建窗的应用两条带留的是启动器的壁纸。
        bands = bands_owned(boot.shots["base"], boot.shots["app"], prof)
        res["bands"] = {k: round(v, 4) for k, v in bands.items()}
        require_at_least(min(bands.values()), BANDS_MIN, "A11 bands：出窗后两条带（避开时钟、状态图标与三枚导航键）对桌面", boot.log_path)

        # A4 hold：再等 65 秒（跨分钟沿）拍屏。窗还在（对桌面 ≥ 0.3）；浏览器再要求画面不变（≤ 0.02）。
        boot.wait_guarded(HOLD_S)
        boot.shot("hold")
        r_there = boot.ratio("base", "hold", "A4 hold")
        res["r_hold_vs_base"] = round(r_there, 4)
        require_at_least(r_there, OPEN_MIN, f"A4 hold：{HOLD_S:.0f} 秒后内容带对桌面（窗还在）", boot.log_path)
        if strict_hold:
            r = boot.ratio("app", "hold", "A4 hold")
            res["r_hold"] = round(r, 4)
            require_at_most(r, HOLD_MAX, f"A4 hold：{HOLD_S:.0f} 秒后内容带对应用画面", boot.log_path)

        # A5 taps：再点一次应用图标（用户原话「又点了一下又退出去了」就是这一下），再在内容带中央
        # 点两下。输入归应用（route on）：所有应用判「窗还在」（对桌面 ≥ 0.3）；否则浏览器对上一张
        # ≤ 0.02、其余应用窗还在。
        bx, by, bw, bh = boot.band
        cx, cy = bx + bw // 2, by + bh // 2
        res["tap_center"] = [cx, cy]
        steps = (
            ("再点图标后", icon, "retap", "hold"),
            ("内容带中央连点两下后", (cx, cy), "taps", "retap"),
        )
        for n_taps, (step, pt, tag, prev) in enumerate(steps):
            boot.tap(pt)
            if n_taps == 1:  # 内容带那一步是连点两下
                time.sleep(TAP_GAP_S)
                boot.tap(pt)
            time.sleep(RETAP_SETTLE_S if n_taps == 0 else TAP_SETTLE_S)
            boot.shot(tag)
            if strict_taps:
                r = boot.ratio(prev, tag, "A5 taps")
                res[f"r_{tag}_vs_{prev}"] = round(r, 4)
                require_at_most(r, HOLD_MAX, f"A5 taps：{step}", boot.log_path)
            else:
                r = boot.ratio("base", tag, "A5 taps")
                res[f"r_{tag}_vs_base"] = round(r, 4)
                require_at_least(r, OPEN_MIN, f"A5 taps：{step}（窗还在）", boot.log_path)

        # A6 back：按返回键回到桌面——每按一下之后 BACK_CAP_S 秒内对基线变化 ≤ 0.02；没回来就再按，至多 BACK_MAX_TAPS 下。
        # 返回键自 2026-12-05 起是「先退应用内的一级、到了根页才退出」，而上面 A5 那两下是投给前台应用的：图标位置与
        # 内容带中央在应用里可能是列表行、缩略图，会把应用点进二级页（通讯录、相册上机实抓）——那一下返回退的是二级页。
        # 第一下的截屏标签仍是 desk，之后各下是 desk2、desk3；定名截屏 desk 指向最后那一下的帧。
        n_back = 0
        r = -1.0
        dt = 0.0
        while True:
            n_back += 1
            boot.tap(prof["back"])
            tag = "desk" if n_back == 1 else f"desk{n_back}"
            _, r, dt = boot.poll_ratio("base", tag, BACK_CAP_S, lambda r: r <= HOLD_MAX, "A6 back")
            if r <= HOLD_MAX or n_back >= BACK_MAX_TAPS:
                break
        if n_back > 1:
            boot.shots["desk"] = boot.shots[f"desk{n_back}"]
        res["n_back"] = n_back
        res["t_back_s"] = round(dt, 1)
        res["r_back"] = round(r, 4)
        require_at_most(r, HOLD_MAX, f"A6 back：按 {n_back} 下返回键后每下 {BACK_CAP_S:.0f} 秒内内容带对基线", boot.log_path)

        # A7 reopen：再点应用图标，10 秒内对桌面那张变化 ≥ 0.3。
        boot.tap(icon)
        _, r, dt = boot.poll_ratio("desk", "app2", OPEN_CAP_S, lambda r: r >= OPEN_MIN, "A7 reopen")
        res["t_reopen_s"] = round(dt, 1)
        res["r_reopen"] = round(r, 4)
        require_at_least(r, OPEN_MIN, f"A7 reopen：再点 {app} 后 {OPEN_CAP_S:.0f} 秒内内容带对桌面", boot.log_path)
        time.sleep(REOPEN_SETTLE_S)

        # A2 + A8：整靴串口。
        boot.log.poll()
        res["serial_counts"] = verify_serial(boot.log.text, boot.log_path, app)
        res["text_engine"] = verify_text_engine(boot.log.text, [app], boot.log_path)
        res["serial_lines"] = len(boot.log.lines)
        res["boot_ident"] = next((l for l in boot.log.lines if "BerryOS boot" in l), "")[:90]
        # 启动器重启帽用尽（只记不断）不在绿路径上记：它只在 launcher died 之后出现，而上面 verify_serial 已判明 launcher died
        # 零行——绿靴的串口里没有它。WARN 与 result.json 的记录绿红同一套落在 finish_boot；FAIL 行的尾注在下面的红分支打。
        res["ok"] = True
        log(
            f"boot {idx}/{total} [{app}]: PASS（{args.accel} {args.display}{'; 输入归应用' if route else ''}；"
            f"LAUNCH ok {res['t_launch_s']}s；"
            f"出窗 {res['t_open_s']}s 占比 {res['r_open']:.4f}；两条带归应用 {min(res['bands'].values()):.2f}"
            f"；{HOLD_S:.0f} 秒后窗在 {res['r_hold_vs_base']:.4f}"
            + (f" 画面 {res['r_hold']:.4f}" if strict_hold else "")
            + f"；再点图标后 {res.get('r_retap_vs_hold', res.get('r_retap_vs_base')):.4f}；"
            f"连点后 {res.get('r_taps_vs_retap', res.get('r_taps_vs_base')):.4f}；"
            f"返回回桌面第 {res['n_back']} 下 {res['t_back_s']}s 占比 {res['r_back']:.4f}；"
            f"重开 {res['t_reopen_s']}s 占比 {res['r_reopen']:.4f}；串口 {res['serial_lines']} 行"
            + (f"；{wedge_note(wedge)}" if wedge else "") + "）"
        )
    except SmokeError as e:
        res["fail"] = str(e)
        res["fail_tag"] = e.tag
        log(f"boot {idx}/{total} [{app}]: FAIL{' [' + e.tag + ']' if e.tag else ''}：{e}{fail_cap_note(boot, res)}")
    except Exception as e:  # noqa: BLE001 —— 未预期异常也要可见失败
        res["fail"] = f"未预期异常：{e!r}"
        res["fail_tag"] = None
        res["traceback"] = traceback.format_exc()
        log(f"boot {idx}/{total} [{app}]: FAIL 未预期异常：{e!r}{fail_cap_note(boot, res)}")
    finally:
        finish_boot(boot, res, started, args, app)
    return res


def _record_old_readings(boot, res: dict, tag: str) -> None:
    """旧判据的三样读数只留档（绿靴在末尾记、红靴在红的那一刻记）：应用有效区与内容带对参考帧的变化像素、占比。
    截屏尺寸变了（显示模式被切）时 pixels 自己抛，这里只记不抛——红靴的证据不缺这一样。"""
    try:
        res["input_px"] = boot.pixels("app", tag, boot.area, "A9 input")
        res["band_px"] = boot.pixels("app", tag, boot.band, "A9 input")
        res["r_input_vs_app"] = round(changed_ratio(boot.shots["app"], boot.shots[tag], boot.area), 6)
    except SmokeError:
        pass


def run_input_boot(
    idx: int, app: str, args, run_dir: Path, total: int, boot_cls=None, round_no: int = 1,
) -> dict:
    """--input 档的一靴（A9）：输入归应用的镜像上另起一靴——

    - BROWSER 与 SETTINGS：在内容带里点一下，断言窗还在（对桌面 ≥ 0.3）。这一半只证「窗不丢」
      （输入归应用之后内容带里的那一下不会把窗点没、不会回桌面），不证输入到达：点在空白处画面
      本来就不变，指针路由整条坏掉也照绿——输入到达只由键盘档证。
    - TERMINAL：敲三段（INPUT_SEGS），每段敲完判看得见的结果（typing_verdict）：从参考帧的提示行起正好三行
      文字、输出行不是报错行；缺省节奏长串段另判输出行墨迹宽度不少于前缀的 TYPE_CAL_RATIO 倍（期望才可信），最快节奏
      那段另判命令行墨迹宽度与缺省段相等、输出行墨迹宽度不短于期望减 TYPE_DROP_CELLS 格。参考帧
      先等画面稳（连续两张变化像素 < INPUT_STABLE_PX），应用迟到的首画不会被当成敲出来的字。旧读数
      input_px（三段敲完后应用有效区对参考帧的变化像素）仍记进 result.json，不是判据。

    串口里没有 `launcher: route on`（输入不归应用）就跳过：ok=True、skipped 写原因，不算红——
    这种镜像上这一档无从测起。路由在静置之前判（无路由的靴不白坐 --aged-minutes）。只点一次
    图标，所以 A8 的 it 恰 1。
    """
    prof = display_profile(args.display)
    cap = BOOT_CAP[args.accel]
    icon = prof["apps"][app]
    typed = INPUT_KEYS.get(app)
    res: dict = {
        "boot": idx, "boots": total, "round": round_no, "app": app, "tier": "input",
        "accel": args.accel, "display": args.display, "image": str(args.image), "ok": False,
    }
    boot = (boot_cls or Boot)(idx, args, run_dir)
    started = False
    try:
        boot.start()
        started = True
        res["t_launch_s"] = round(boot.wait_launch(cap), 1)
        boot.qmp_connect()
        # 启动链楔死签名（只记不断）：到了桌面不等于干净到达。
        wedge = boot_chain_wedge(boot.log.text)
        if wedge:
            res["boot_chain_wedge"] = wedge
            warn(f"boot {idx}: {wedge_note(wedge)}——与停在 APPUI ok 之后的停摆靴同病，只记不断（归 kernel 与 svc）")
        route = _route_state(boot)
        res["route"] = route
        if not route:
            res["ok"] = True
            res["skipped"] = "镜像没有 launcher: route on（输入不归应用）——输入档无从测起"
            log(f"boot {idx}/{total} [{app}] 输入档：跳过——{res['skipped']}")
            return res
        aged = _aged_wait(boot, idx, args.aged_minutes)
        if aged:
            res["aged_s"] = round(aged)
        time.sleep(SETTLE_S)
        base = boot.base_shot()
        boot.band = band_rect(base[0], base[1])
        # 键盘档的量测矩形：应用有效区（终端的字贴左边缘、落顶部，内容带裁得掉）。
        boot.area = app_area_rect(base[0], base[1], prof["sb_h"], prof["nav_h"])
        res["shot_size"] = [base[0], base[1]]
        res["band_rect"] = list(boot.band)
        res["app_area_rect"] = list(boot.area)
        log(f"boot {idx}: 基线 {base[0]}x{base[1]}，内容带 {boot.band}，应用有效区 {boot.area}，{app} 图标 {icon}，输入归应用（launcher: route on）")
        boot.tap(icon)
        _, r, dt = boot.poll_ratio("base", "app", OPEN_CAP_S, lambda r: r >= OPEN_MIN, "A3 open")
        res["t_open_s"] = round(dt, 1)
        res["r_open"] = round(r, 4)
        require_at_least(r, OPEN_MIN, f"A3 open：点 {app} 后 {OPEN_CAP_S:.0f} 秒内内容带对基线", boot.log_path)
        time.sleep(APP_SETTLE_S)
        boot.shot("app")
        res["r_app_ref"] = round(boot.ratio("base", "app", "A3 open"), 4)
        require_at_least(res["r_app_ref"], OPEN_MIN, f"A3 open：出窗 {APP_SETTLE_S:.1f} 秒后内容带对基线", boot.log_path)
        # A11 bands（同主档）：应用铺到边，两条带归应用。
        bands = bands_owned(boot.shots["base"], boot.shots["app"], prof)
        res["bands"] = {k: round(v, 4) for k, v in bands.items()}
        require_at_least(min(bands.values()), BANDS_MIN, "A11 bands：出窗后两条带（避开时钟、状态图标与三枚导航键）对桌面", boot.log_path)
        # 参考帧等稳：连续两张应用有效区的变化像素 < INPUT_STABLE_PX（帽 INPUT_STABLE_CAP_S），稳了的那张当敲字档第一段的参考。
        ref_tag, ref_px = boot.wait_stable(boot.area, INPUT_STABLE_CAP_S, "A9 input", INPUT_STABLE_PX)
        boot.shots["app"] = boot.shots[ref_tag]
        res["input_ref_px"] = ref_px
        log(f"boot {idx}: A9 input：参考帧 {ref_tag}（与前一张变化像素 {ref_px}）")
        zone = text_zone_rect(base[0], base[1], prof["sb_h"], prof["nav_h"])
        if typed is not None and not text_rows(boot.shots[ref_tag], zone):
            # 等稳只证画面不动：黑屏也稳。敲字档的参考帧必须带提示行——没有就等到它画出来（帽 INPUT_STABLE_CAP_S）。
            t_wait = time.monotonic()
            ref_tag, n_rows = boot.wait_text(zone, INPUT_STABLE_CAP_S)
            res["prompt_wait"] = {"tag": ref_tag, "rows": n_rows, "s": round(time.monotonic() - t_wait, 1)}
            boot.shots["app"] = boot.shots[ref_tag]
            log(f"boot {idx}: A9 input：等稳的那张没有文字行，等提示行到 {ref_tag}（{n_rows} 行，{res['prompt_wait']['s']}s）")

        # A9 input：键盘应用敲三段，其余在内容带中央点一下；每段之后等一拍拍屏。
        bx, by, bw, bh = boot.band
        cx, cy = bx + bw // 2, by + bh // 2
        if typed is None:
            res["input_probe"] = "tap"
            res["tap_point"] = [cx, cy]
            boot.tap((cx, cy))
            log(f"boot {idx}: A9 input：内容带中央 ({cx},{cy}) 点一下（只验窗不丢，不验输入到达——输入到达由敲字档证）")
            time.sleep(INPUT_SETTLE_S)
            boot.shot("input")
            r = boot.ratio("base", "input", "A9 input")
            res["r_input_vs_base"] = round(r, 4)
            require_at_least(r, OPEN_MIN, "A9 input：内容带里点一下后窗还在（对桌面）", boot.log_path)
        else:
            res["input_probe"] = "type"
            res["typed"] = [seg[0] for seg in INPUT_SEGS]
            res["text_zone_rect"] = list(zone)
            log(f"boot {idx}: A9 input：敲字档数文字行的矩形 {zone}（应用有效区上半），{len(INPUT_SEGS)} 段")
            segs_out: list[dict] = []
            res["segments"] = segs_out
            floors: dict | None = None
            cal_seg: dict | None = None
            ref_tag_seg = "app"
            for n, (text, gap, pace, role) in enumerate(INPUT_SEGS, 1):
                k0 = len(boot.keys)
                boot.type_text(text, gap)
                time.sleep(INPUT_SETTLE_S)
                tag = f"input{n}"
                boot.shot(tag)
                # 截屏尺寸变了（显示模式被切）红成 A9 input，同点一下那一路的 ratio。
                boot.ratio(ref_tag_seg, tag, "A9 input")
                seg: dict = {"i": n, "text": text, "pace": pace, "role": role, "keys": len(boot.keys) - k0,
                            "px_vs_ref": boot.pixels(ref_tag_seg, tag, boot.area, "A9 input")}
                what = f"A9 input：第 {n} 段（{pace}）敲 {text!r} 后"
                try:
                    seg.update(typing_verdict(boot.shots[ref_tag_seg], boot.shots[tag], zone, what))
                    if role == "calibrate":
                        # 期望本身先要可信：缺省节奏长串段的输出行不许比前缀的 TYPE_CAL_RATIO 倍还短（显示无关的下限）。
                        # 读数先记再判——红靴的 result.json 里也要有前缀、格宽与下限。
                        floors = width_floors(seg)
                        seg.update(floors)
                        require_cal_width(seg, what)
                        cal_seg = seg
                    elif role == "fast":
                        assert cal_seg is not None and floors is not None
                        seg["fast_floor"] = floors["fast_floor"]
                        seg["cmd_eq_cal"] = seg.get("cmd_extent") == cal_seg["cmd_extent"]
                        require_fast_width(seg, cal_seg, floors, what)
                except SmokeError as e:
                    seg.update(getattr(e, "read", {}))  # type: ignore[attr-defined]
                    if role == "fast" and cal_seg is not None:
                        seg["cmd_eq_cal"] = seg.get("cmd_extent") == cal_seg["cmd_extent"]
                    segs_out.append(seg)
                    # 红靴也要留下「键都发出去了」与旧读数的证据（三段敲完后那两行走不到）。
                    res["keys_sent"] = list(boot.keys)
                    _record_old_readings(boot, res, tag)
                    raise
                segs_out.append(seg)
                log(
                    f"boot {idx}: A9 input：第 {n} 段（{pace}）敲 {text!r}（{seg['keys']} 键）→ 提示行 y {seg['prompt_y']} 起 "
                    f"{len(seg['tail_rows'])} 行，输出行墨迹宽 {seg['out_extent']}，命令行墨迹宽 {seg['cmd_extent']}"
                    + (f"；前缀 {floors['prefix']:g} 格宽 {floors['cell_w']:g}，本段下限 {floors['cal_floor']:g}" if role == "calibrate" else "")
                    + (f"；命令行与缺省段等宽，本段下限 {floors['fast_floor']:g}" if role == "fast" else "")
                    + f"；对参考帧变化像素 {seg['px_vs_ref']}"
                )
                ref_tag_seg = tag
            res["keys_sent"] = list(boot.keys)
            # 旧判据的读数只留档：三段敲完后应用有效区对参考帧的变化像素（不进判语）。
            _record_old_readings(boot, res, ref_tag_seg)
        boot.log.poll()
        res["serial_counts"] = verify_serial(boot.log.text, boot.log_path, app, it_exact=1)
        res["text_engine"] = verify_text_engine(boot.log.text, [app], boot.log_path)
        res["serial_lines"] = len(boot.log.lines)
        res["boot_ident"] = next((l for l in boot.log.lines if "BerryOS boot" in l), "")[:90]
        # 启动器重启帽用尽（只记不断）同 run_one_boot：不在绿路径上记，WARN 与 result.json 落在 finish_boot，FAIL 行的尾注在红分支打。
        res["ok"] = True
        if typed is None:
            log(
                f"boot {idx}/{total} [{app}] 输入档: PASS（{args.accel} {args.display}；输入归应用；"
                f"出窗 {res['t_open_s']}s 占比 {res['r_open']:.4f}；内容带点一下后窗在 {res['r_input_vs_base']:.4f}（只验窗不丢）；"
                f"串口 {res['serial_lines']} 行" + (f"；{wedge_note(wedge)}" if wedge else "") + "）"
            )
        else:
            segs = res["segments"]
            log(
                f"boot {idx}/{total} [{app}] 输入档: PASS（{args.accel} {args.display}；输入归应用；"
                f"出窗 {res['t_open_s']}s 占比 {res['r_open']:.4f}；敲字档 {len(segs)} 段各三行齐、输出行非报错行："
                + "、".join(f"第 {s['i']} 段 {s['pace']} 输出宽 {s['out_extent']}" for s in segs)
                + f"（缺省长串段下限 {segs[1]['cal_floor']:g}；最快节奏段命令行等宽、输出下限 {segs[2]['fast_floor']:g}）；"
                f"旧读数变化像素 {res['input_px']}（内容带内 {res['band_px']}）；串口 {res['serial_lines']} 行"
                + (f"；{wedge_note(wedge)}" if wedge else "") + "）"
            )
    except SmokeError as e:
        res["fail"] = str(e)
        res["fail_tag"] = e.tag
        log(f"boot {idx}/{total} [{app}] 输入档: FAIL{' [' + e.tag + ']' if e.tag else ''}：{e}{fail_cap_note(boot, res)}")
    except Exception as e:  # noqa: BLE001 —— 未预期异常也要可见失败
        res["fail"] = f"未预期异常：{e!r}"
        res["fail_tag"] = None
        res["traceback"] = traceback.format_exc()
        log(f"boot {idx}/{total} [{app}] 输入档: FAIL 未预期异常：{e!r}{fail_cap_note(boot, res)}")
    finally:
        finish_boot(boot, res, started, args, app)
    return res


def write_json_atomic(path: Path, obj) -> None:
    """先写临时文件再 rename：半路被打断也不留半只 JSON。"""
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(obj, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    os.replace(tmp, path)


def prior_artifacts(run_dir: Path) -> list[Path]:
    """run 目录里上一趟留下的证据件（总表、某靴的判定或串口原件）；有就不许往里再跑。"""
    run_dir = Path(run_dir)
    if not run_dir.is_dir():
        return []
    out = []
    if (run_dir / "summary.json").is_file():
        out.append(run_dir / "summary.json")
    for d in sorted(run_dir.glob("boot-*")):
        if d.is_dir():
            for name in ("result.json", "serial.log"):
                if (d / name).is_file():
                    out.append(d / name)
    return out


def input_plan(args) -> list[str]:
    """--input 档要起的应用（INPUT_APPS 里在坐标表有入口的，按 INPUT_APPS 序）；没给 --input 就是空。"""
    if not getattr(args, "input", False):
        return []
    prof = display_profile(args.display)
    return [a for a in INPUT_APPS if a in prof["apps"]]


def run_gate(args) -> int:
    run_dir = Path(args.work_dir)
    args.red_stamp = time.strftime("%Y%m%d-%H%M%S")
    plan = [(k, app) for k in range(1, args.boots + 1) for app in args.apps]
    inputs = input_plan(args)
    total = len(plan) + len(inputs)
    # 靴号按序编（第 k 轮 × 第几个应用），每靴一个自己的 boot-<n>/ 目录。
    results = [
        run_one_boot(n, app, args, run_dir, total, round_no=k) for n, (k, app) in enumerate(plan, 1)
    ]
    # 输入档接在主计划之后。主计划的靴已经判明镜像有没有 route on：没有就一靴输入档都不起（直接记跳过，
    # 不白坐静置）；有的话逐靴起，输入档自己判明没有的，其余不再起虚机。
    route_absent = None
    for r in results:
        if r.get("route") is False:
            route_absent = r["boot"]
            break
    for n, app in enumerate(inputs, len(plan) + 1):
        if route_absent:
            results.append({
                "boot": n, "boots": total, "round": 1, "app": app, "tier": "input", "ok": True, "route": False,
                "skipped": f"第 {route_absent} 靴已判明镜像没有 launcher: route on，不再起虚机",
            })
            continue
        r = run_input_boot(n, app, args, run_dir, total)
        results.append(r)
        if r.get("skipped"):
            route_absent = n
    ok_all = all(r["ok"] for r in results)
    skipped_n = sum(1 for r in results if r.get("skipped"))
    summary = {
        "ok": ok_all, "boots": args.boots, "apps": args.apps, "total": total,
        # 跳过的靴不算过：passed 只数真过了的，skipped 单列。
        "passed": sum(1 for r in results if r["ok"] and not r.get("skipped")),
        "skipped": skipped_n,
        "input_tier": inputs, "aged_minutes": args.aged_minutes,
        "accel": args.accel, "display": args.display, "image": str(args.image),
        "image_sha256": args.image_sha, "results": results,
    }
    print(summarize(summary), flush=True)
    if skipped_n:
        # --input 是操作者明确要的档：整档没测要出声，不能只在括号里提一句。
        warn(f"--input 给了，输入档 {skipped_n} 靴全部跳过（镜像没有 launcher: route on）——这一档没测，不算过")
    if not ok_all:
        for r in results:
            if not r["ok"]:
                print_failure_detail(r)
    reds = [r for r in results if not r["ok"]]
    started_reds = [r for r in reds if r.get("boot_dir")]
    if not ok_all or args.keep_log:
        summary["red_dir"] = str(red_dir_for(args) / args.red_stamp) if started_reds else None
        write_json_atomic(run_dir / "summary.json", summary)
    if args.keep_log:
        log(f"artifacts 保留：{run_dir}（每靴 boot-<n>/serial.log、result.json、截屏 PNG；总表 summary.json）")
    for d in sorted({r["red_copy"] for r in started_reds if r.get("red_copy")}):
        files = sorted({f for r in started_reds if r.get("red_copy") == d for f in r.get("red_copy_files", [])})
        log(f"红靴证据另存：{d}（{'、'.join(files)}）")
    if started_reds and not any(r.get("red_copy") for r in started_reds):
        log(f"红靴证据另存没有成（见上）；原件只在 run 目录 {run_dir}")
    if not ok_all and not args.keep_log:
        log(f"run 目录 {run_dir} 另留红靴的 qemu.log 与数据盘，可删；绿靴目录已清")
    if ok_all and not args.keep_log:
        shutil.rmtree(run_dir, ignore_errors=True)
    return 0 if ok_all else 1


def summarize(summary: dict) -> str:
    n, p = summary["total"], summary["passed"]
    k = summary.get("skipped", 0)
    apps = summary.get("apps") or []
    what = f"{summary['accel']} {summary['display']}" + (f"，应用 {'/'.join(apps)}" if len(apps) > 1 else "")
    tier = summary.get("input_tier") or []
    if tier:
        skipped = [r for r in summary["results"] if r.get("tier") == "input" and r.get("skipped")]
        what += (
            f"；输入档跳过 {len(skipped)} 靴（镜像没有 launcher: route on，没测）" if skipped
            else "；输入档 " + "、".join(
                ("敲字" if a in INPUT_KEYS else "点一下（只验窗不丢）") + f" {a}" for a in tier
            )
        )
    head = f"{PROG}: {'PASS' if summary['ok'] else 'FAIL'}：{p}/{n} 靴过" + (f"、{k} 靴跳过" if k else "")
    head += f"（{what}，镜像 {summary['image']}）"
    if summary["ok"]:
        return head

    def label(r: dict) -> str:
        who = f"第 {r['boot']} 靴" + (f" [{r['app']}]" if r.get("app") else "")
        if r.get("tier") == "input":
            who += " 输入档"
        return f"{who} {r.get('fail_tag') or '未预期'}：{r.get('fail', '')}"

    return head + "\n" + "\n".join(f"{PROG}:   {label(r)}" for r in summary["results"] if not r["ok"])


def print_failure_detail(r: dict) -> None:
    print(f"{PROG}: ---- 第 {r['boot']} 靴串口尾部 ----", file=sys.stderr, flush=True)
    d = r.get("boot_dir")
    if d and (Path(d) / "serial.log").is_file():
        print(tail_text(Path(d) / "serial.log"), file=sys.stderr, flush=True)
    else:
        print("（串口原件没留下）", file=sys.stderr, flush=True)
    print(f"{PROG}: ----", file=sys.stderr, flush=True)
    if d:
        qp = Path(d) / "qemu.log"
        if qp.is_file() and qp.stat().st_size:
            print(f"{PROG}: ---- {qp} 尾部 ----", file=sys.stderr, flush=True)
            print(tail_text(qp), file=sys.stderr, flush=True)
            print(f"{PROG}: ----", file=sys.stderr, flush=True)
    if r.get("traceback"):
        print(r["traceback"], file=sys.stderr, flush=True)


# =====================================================================
# dry-run / 预检
# =====================================================================


def resolve_image(args) -> None:
    """镜像路径：相对路径按仓库根解析（配方从仓库根给 out/berryos.img）。"""
    p = Path(args.image)
    if not p.is_absolute():
        p = ROOT / p
    args.image = p


def preflight(args) -> None:
    if not shutil.which(args.qemu) and not Path(args.qemu).is_file():
        raise SmokeError(f"找不到 QEMU：{args.qemu}（PATH、环境变量 {ENV_QEMU} 或 --qemu）")
    if not Path(args.code).is_file():
        raise SmokeError(f"AAVMF CODE 固件不存在：{args.code}（--code 或环境变量 AAVMF_CODE）")
    if not (ROOT / "tools" / "mkfat.py").is_file():
        raise SmokeError(f"缺 mkfat：{ROOT / 'tools' / 'mkfat.py'}")
    # 镜像新鲜度：只对工作树自己烘的那一颗（out/berryos.img）比对工作树的内核 ELF 与
    # rootfs.cpio；别的路径只要求在（那是别的树或别人的镜像，工作树的源跟它没关系），文案里写明没比。
    own = args.image == ROOT / DEFAULT_IMAGE
    if not own:
        if not args.image.is_file():
            raise SmokeError(f"镜像不在：{args.image}")
        log(f"镜像 {args.image}：外部路径，不是本工作树烘的 {DEFAULT_IMAGE}——不比对工作树的内核与用户态，只要求它在")
    else:
        fresh, why = check_image_freshness(
            args.image, kernel_elf_path(), ROOT / "rootfs.cpio", ROOT / "out" / "manifest.txt",
        )
        if not fresh:
            raise SmokeError(f"{why}（--image {args.image}）")
        log(f"镜像 {args.image}：{why}")
    args.image_sha = sha256_file(args.image)


def dry_run(args) -> int:
    preflight(args)
    prof = display_profile(args.display)
    run_dir = Path(args.work_dir) if args.work_dir else Path(tempfile.mkdtemp(prefix="gui-prod-smoke-dry.", dir=args.tmp_dir))
    run_dir.mkdir(parents=True, exist_ok=True)
    try:
        disk = run_dir / "data.img"
        create_data_disk(disk)
        inputs = input_plan(args)
        log(f"dry-run: mode = 生产启动形（{args.accel} {args.display}，{args.boots} 轮 × 应用 {'/'.join(args.apps)} = {args.boots * len(args.apps)} 靴）")
        if inputs:
            log(
                f"dry-run: 输入档 = 另起 {len(inputs)} 靴（"
                + "、".join((f"敲字档 {len(INPUT_SEGS)} 段（" + "、".join(f"{t!r} {p}" for t, _g, p, _r in INPUT_SEGS) + "）" if a in INPUT_KEYS
                            else "内容带点一下（只验窗不丢）") + f" {a}" for a in inputs)
                + "）；镜像串口没有 launcher: route on 就整档跳过（WARN 一行）"
            )
        else:
            log("dry-run: 输入档 = 不跑（没给 --input）")
        log(f"dry-run: 静置 = 到桌面后静置 {args.aged_minutes:g} 分钟再点第一个应用（--aged-minutes；0 = 不静置）")
        log(f"dry-run: 红靴证据另存到 {red_dir_for(args)}/<时间戳>/（--red-dir 可改）")
        log(f"dry-run: image = {args.image}（sha256={args.image_sha[:16]}…）")
        log(f"dry-run: code  = {args.code}")
        log(f"dry-run: qemu  = {args.qemu}（环境变量 {ENV_QEMU} 或 --qemu 可覆盖）")
        log(f"dry-run: disk  = {disk}（{disk.stat().st_size}B，mkfat FAT12 + LBA0 印章，零 {SMK_NAME11.decode()}）")
        cmd = qemu_command(
            args.qemu, args.image, args.code, run_dir / "vars.fd", disk, run_dir / "ram.bin",
            run_dir / "serial.log", Path(args.tmp_dir) / "gui-prod-smoke-sock.XXXXXXXX" / "q.sock",
            args.display, args.accel, 0, args.boot_mode,
        )
        log(f"dry-run: QEMU = {shlex.join(cmd)}")
        keys = fw_cfg_keys(args.display, args.accel, 0, args.boot_mode)
        log(f"dry-run: fw_cfg 键 = {keys}")
        w, h = prof["w"], prof["h"]
        bx, by, bw, bh = band_rect(w, h)
        area = app_area_rect(w, h, prof["sb_h"], prof["nav_h"])
        icons = "、".join(f"{a} {prof['apps'][a]}" for a in args.apps)
        log(
            f"dry-run: 坐标（显示 {w}x{h}）= 图标 {icons}、返回键 {prof['back']}；"
            f"内容带（按 {w}x{h} 估）({bx},{by},{bw},{bh})，中央 ({bx + bw // 2},{by + bh // 2})；应用有效区 {area}"
        )
        log(
            f"dry-run: 判据 = A1 LAUNCH ok 帽 {BOOT_CAP[args.accel]:.0f}s；A2 六样致命行零（启动器的行不锚行首；到帽行只认启动器自己的 launcher: … busy（…）: 帽到点，别的进程的到帽行粘在后面不算）；"
            f"A3 点开后 {OPEN_CAP_S:.0f}s 内变化 ≥ {OPEN_MIN}；A4 {HOLD_S:.0f}s 后窗在 ≥ {OPEN_MIN}"
            f"（{STRICT_APP} 另加画面 ≤ {HOLD_MAX}）；A5 再点图标与连点后：串口有 launcher: route on 时"
            f"所有应用窗在 ≥ {OPEN_MIN}，没有时 {STRICT_APP} 对上一张 ≤ {HOLD_MAX}、其余窗在；"
            f"A6 每按一下返回键后 {BACK_CAP_S:.0f}s 内对基线 ≤ {HOLD_MAX}、至多 {BACK_MAX_TAPS} 下；"
            f"A7 重开 {OPEN_CAP_S:.0f}s 内 ≥ {OPEN_MIN}；A8 eco 坏行（含 exit code）零、no win 零、应用 it 恰 2；"
            f"启动链楔死签名（LAUNCH ok 前 STUCK-W user_* age ≥ {WEDGE_MIN_S}s 或 wm 安静段 ≥ {WEDGE_MIN_S}s）与"
            f"启动器重启帽用尽（eco: launcher restart cap exhausted）只记不断"
            + (f"；A9 输入档 点一下后窗在 ≥ {OPEN_MIN}（只验窗不丢）、敲字档每段从提示行起恰 3 行文字且输出行非报错行、"
               f"缺省长串段输出行墨迹宽 ≥ 前缀 `bsh> echo ` 的 {TYPE_CAL_RATIO:g} 倍、最快节奏段命令行与缺省段等宽且输出行墨迹宽 ≥ 期望减 {TYPE_DROP_CELLS:g} 格"
               f"（参考帧先等稳，帽 {INPUT_STABLE_CAP_S:.0f}s；旧读数变化像素只记不判）" if inputs else "")
        )
        log("DRY-RUN PASS（未启动 QEMU）")
        return 0
    finally:
        if not args.keep_log:
            shutil.rmtree(run_dir, ignore_errors=True)
        else:
            log(f"dry-run artifacts 保留：{run_dir}")


# =====================================================================
# --self-test（零 QEMU）
# =====================================================================


def _mk_img(w: int, h: int, fill=(0, 0, 0)) -> tuple[int, int, bytearray]:
    px = bytearray(bytes(fill) * (w * h))
    return (w, h, px)


def _paint(img, rect, rgb) -> None:
    w, h, px = img
    x, y, rw, rh = rect
    for yy in range(y, min(h, y + rh)):
        for xx in range(x, min(w, x + rw)):
            o = (yy * w + xx) * 3
            px[o:o + 3] = bytes(rgb)


class DummyProc:
    def poll(self):
        return None


class MockQmp:
    """最小 QMP server（自检用）：greeting/握手、input-send-event 记批、screendump 写
    一张可指定的 P6 PPM。"""

    def __init__(self, path: Path, shot: tuple[int, int, bytes] | None = None):
        self.path = str(path)
        self.srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.srv.bind(self.path)
        self.srv.listen(1)
        self.srv.settimeout(10.0)
        self.shot = shot
        self.batches: list[list] = []
        self.dumps: list[str] = []
        self.error: Exception | None = None
        self.thread = threading.Thread(target=self._serve, daemon=True)

    def start(self):
        self.thread.start()
        return self

    def _send(self, conn, obj):
        conn.sendall((json.dumps(obj) + "\n").encode("utf-8"))

    def _serve(self):
        try:
            conn, _ = self.srv.accept()
            conn.settimeout(10.0)
            f = conn.makefile("rw", encoding="utf-8", newline="\n")
            self._send(conn, {"QMP": {"version": {"qemu": {"major": 0}}}})
            while True:
                line = f.readline()
                if not line:
                    break
                msg = json.loads(line)
                cmd = msg.get("execute")
                args = msg.get("arguments") or {}
                if cmd == "input-send-event":
                    if "device" in args:
                        self.error = AssertionError("input-send-event 不应带 device 键")
                    self.batches.append(args.get("events") or [])
                elif cmd == "screendump":
                    self.dumps.append(args.get("filename", ""))
                    if self.shot is not None and "device" in args:
                        self.error = AssertionError("screendump 不应带 device 键")
                    if self.shot is not None:
                        write_ppm(Path(args["filename"]), self.shot[0], self.shot[1], self.shot[2])
                self._send(conn, {"id": msg.get("id"), "return": {}})
                if cmd == "quit":
                    break
            conn.close()
        except Exception as e:  # noqa: BLE001 —— 自检要把异常带回主线程
            self.error = e
        finally:
            try:
                self.srv.close()
            except OSError:
                pass

    def join(self):
        self.thread.join(timeout=10)
        if self.error:
            raise self.error


class FakeBoot(Boot):
    """自检用的假靴（零 QEMU）：串口按剧本写进 serial.log——真的 LogWatcher、wait_launch、guard 都
    照跑；截屏按剧本给内存里的图——真的 poll_ratio 与判语照跑；tap 只记不点。

    剧本 = {"start": 起机时的串口文本, "before": {截屏标签: 这张落地前串口新到的文本},
            "shots": {标签（去掉 -序号）: (宽, 高, 像素)}}。
    """

    def __init__(self, idx: int, args, run_dir: Path, script: dict):
        self.script = script
        super().__init__(idx, args, run_dir)
        self.taps: list[tuple[int, int]] = []
        self.gaps: list[float] = []  # 每一键的间隔（核对最快节奏那段真是零间隔）

    def start(self) -> None:
        self.log_path.write_text(self.script.get("start", ""), encoding="utf-8")
        self.proc = DummyProc()  # type: ignore[assignment]

    def qmp_connect(self) -> None:
        self.qmp = object()  # type: ignore[assignment]

    def tap(self, pt: tuple[int, int]) -> None:
        self.taps.append(pt)

    def tap_key(self, key: str, gap: float = KEY_GAP_S) -> None:
        self.keys.append(key)
        self.gaps.append(gap)

    def type_text(self, text: str, gap: float = KEY_GAP_S) -> None:
        # 与真 Boot.type_text 同形：逐键走 tap_key（gap 记下，供核对最快节奏那段真是零间隔）。
        for ch in text:
            self.tap_key(ch, gap)

    def _grab(self, tag: str) -> tuple[int, int, bytes]:
        extra = self.script.get("before", {}).get(tag)
        if extra:
            with self.log_path.open("a", encoding="utf-8") as f:
                f.write(extra)
            self.check_fatal()
        shots = self.script["shots"]
        img = shots[tag] if tag in shots else shots[re.sub(r"-\d+$", "", tag)]  # 先认带序号的，再认去序号的
        s = (img[0], img[1], bytes(img[2]))
        # 与真 screendump 同形落一只 PPM：收尾里的转 PNG、删草稿件那段流程才走得通。
        write_ppm(self.dir / f"shot-{tag}.ppm", s[0], s[1], s[2])
        return self._keep(tag, s)

    def stop(self) -> None:
        self.proc = None
        shutil.rmtree(self.sock_dir, ignore_errors=True)


class RealBaseBoot(FakeBoot):
    """基线帧尺寸不对的剧本：所有截屏给 50x31（高不等于显示高 30），让真的 base_shot 等到帽、红在 A1。"""

    def _grab(self, tag: str) -> tuple[int, int, bytes]:
        img = _mk_img(50, 31, (9, 9, 9))
        return self._keep(tag, (img[0], img[1], bytes(img[2])))


def self_test(args) -> int:
    tmp = Path(tempfile.mkdtemp(prefix="gui-prod-smoke-selftest.", dir=args.tmp_dir))
    legs = [0]

    def ok(label: str) -> None:
        legs[0] += 1
        log(f"self-test: {label} ok")

    def expect_error(label: str, fn, needle: str = "") -> None:
        try:
            fn()
        except SmokeError as e:
            if needle and needle not in str(e):
                raise SmokeError(f"自检负样本报错未含 {needle!r}：{label}：{e}") from e
            return
        raise SmokeError(f"自检负样本未失败：{label}")

    try:
        # 1) PPM 读写与截断拒
        img = _mk_img(40, 30, (10, 20, 30))
        p = tmp / "a.ppm"
        write_ppm(p, 40, 30, img[2])
        back = read_ppm(p)
        if back != (40, 30, bytes(img[2])):
            raise SmokeError("PPM 读回与写入不同")
        (tmp / "bad.ppm").write_bytes(b"P5\n1 1\n255\n\x00")
        expect_error("非 P6 截屏", lambda: read_ppm(tmp / "bad.ppm"), "不是 P6")
        (tmp / "short.ppm").write_bytes(b"P6\n4 4\n255\n\x00\x00")
        expect_error("像素不足的截屏", lambda: read_ppm(tmp / "short.ppm"), "像素不足")
        expect_error("截屏不在", lambda: read_ppm(tmp / "nope.ppm"), "读不出")
        ok("PPM 读写（截断/非 P6/缺席均拒）")

        # 2) 变化占比：与逐像素直算对照（确定性随机），边界 16 不算、17 算。
        rng = random.Random(20261127)
        for trial in range(12):
            w, h = rng.randint(5, 60), rng.randint(5, 40)
            a = _mk_img(w, h)
            b = _mk_img(w, h)
            for i in range(w * h * 3):
                a[2][i] = rng.randint(0, 255)
                b[2][i] = max(0, min(255, a[2][i] + rng.choice((-40, -17, -16, -1, 0, 0, 1, 16, 17, 40))))
            rect = (rng.randint(-5, w), rng.randint(-5, h), rng.randint(0, w + 5), rng.randint(0, h + 5))
            r1 = changed_ratio(a, (w, h, bytes(b[2])), rect)
            r2 = changed_ratio_naive(a, (w, h, bytes(b[2])), rect)
            if abs(r1 - r2) > 1e-12:
                raise SmokeError(f"变化占比与直算不一致：trial {trial} {rect} {r1} vs {r2}")
        big_a = _mk_img(200, 150, (0, 0, 0))
        big_b = _mk_img(200, 150, (0, 0, 0))
        if changed_ratio(big_a, big_b, band_rect(200, 150)) != 0.0:
            raise SmokeError("同图变化占比不为 0")
        _paint(big_b, (0, 0, 200, 150), (17, 0, 0))
        r_all = changed_ratio(big_a, big_b, (0, 0, 200, 150))
        if r_all != 1.0:
            raise SmokeError(f"全图差 17 的变化占比应为 1.0：{r_all}")
        _paint(big_b, (0, 0, 200, 150), (16, 0, 0))
        if changed_ratio(big_a, big_b, (0, 0, 200, 150)) != 0.0:
            raise SmokeError("差 16 不该算变化（阈值是大于 16）")
        _paint(big_b, (0, 0, 200, 150), (0, 0, 0))
        _paint(big_b, (0, 0, 60, 150), (0, 0, 200))
        r = changed_ratio(big_a, big_b, (0, 0, 200, 150))
        if abs(r - 0.3) > 1e-9:
            raise SmokeError(f"三成面积变化的占比应为 0.3：{r}")
        if changed_ratio(big_a, big_b, (500, 500, 10, 10)) != 0.0:
            raise SmokeError("画面外的矩形占比应为 0")
        if changed_ratio(big_a, big_b, (0, 0, 0, 0)) != 0.0:
            raise SmokeError("零面积矩形占比应为 0")
        expect_error("尺寸不同的截屏", lambda: changed_ratio(big_a, _mk_img(3, 3), (0, 0, 3, 3)), "尺寸不同")
        # 变化像素数：与占比同一个「变化」定义，分子相同—— painted 60×150 一块蓝 = 9000 个像素。
        big_c = _mk_img(200, 150, (0, 0, 0))
        _paint(big_c, (0, 0, 60, 150), (0, 0, 200))
        if changed_pixels(big_a, big_c, (0, 0, 200, 150)) != 9000 or changed_pixels(big_a, big_a, (0, 0, 200, 150)) != 0:
            raise SmokeError("变化像素数异常（应为 9000 与 0）")
        if changed_pixels(big_a, big_c, (500, 500, 10, 10)) != 0:
            raise SmokeError("画面外的矩形变化像素应为 0")
        expect_error("像素数的尺寸不同", lambda: changed_pixels(big_a, _mk_img(3, 3), (0, 0, 3, 3)), "尺寸不同")
        ok("变化占比（12 组随机对拍直算；差 16 不算、17 算；三成面积 0.3；越界与零面积；变化像素数与占比同一定义）")

        # 3) 阈值判语：边界值过、越界拒，文案带断言号（敲字档的判语见 13 之前的纯函数面）。
        require_at_most(0.02, 0.02, "A4 hold：x")
        require_at_least(0.3, 0.3, "A3 open：x")
        expect_error("占比 0.0201 超上限", lambda: require_at_most(0.0201, 0.02, "A4 hold：x"), "A4 hold")
        expect_error("占比 0.2999 不足下限", lambda: require_at_least(0.2999, 0.3, "A3 open：x"), "A3 open")
        try:
            require_at_most(0.5, 0.02, "A4 hold：x")
        except SmokeError as e:
            if e.tag != "A4 hold":
                raise SmokeError(f"断言号提取异常：{e.tag!r}") from e
        else:
            raise SmokeError("阈值判语未抛")
        ok("阈值判语（边界过、越界拒、断言号）")

        # 4) 串口判语：绿样本过；每一种红各一条被拒。
        good = (
            "BerryOS boot 0.2.0 (v0.2.0-2319-g181513380 rustc1.97.0 dbg)\n"
            "APP ok n=10\nAPPUI ok n=9\nU1 ok\nEXIT ok\n"
            "launcher: clock 05:35 utc (realtime)\n"
            "gui-inputd: wm WAIT 在途悬挂（19s）——强制清位重发探测\n"
            "LAUNCH ok\n"
            "eco: app BROWSER it 03\n"
            "eco: pressure p1\n"
            "launcher: fg enter v=637534215 src=poll\n"
            "guifbd: F sid=4 cls=WinApp full=0 k=1 r0=0,0+1088+1920 own=1 occ=2\n"
            "launcher: back sent\n"
            "launcher: fg leave src=poll\n"
            "eco: app BROWSER alive\n"
            "eco: app BROWSER it 04\n"
            "G1.5 ok\n"
        )
        c = verify_serial(good)
        if c["app it"] != 2 or any(c[k] for k, _ in FATAL) or c["eco bad"] or c["no win"]:
            raise SmokeError(f"绿样本计数异常：{c}")
        # 一轮一点两开：恰 2。少一行（没重开）、多一行（再点图标多拉了实例）都红；输入档的靴恰 1。
        one_it = good.replace("eco: app BROWSER it 04\n", "")
        expect_error("it 行只有 1 条", lambda: verify_serial(one_it), "it 行 1 条，应恰 2")
        three_it = good + "eco: app BROWSER it 05\n"
        expect_error("it 行有 3 条", lambda: verify_serial(three_it), "it 行 3 条，应恰 2")
        if verify_serial(one_it, it_exact=1)["app it"] != 1:
            raise SmokeError("输入档口径（恰 1）异常")
        expect_error("输入档口径下 2 条也红", lambda: verify_serial(good, it_exact=1), "应恰 1")
        for name, line in (
            ("KERNEL PANIC", "KERNEL PANIC at kernel/src/syscall.rs:2405:22:\n"),
            ("=== EXCEPTION", "=== EXCEPTION: sync (from EL0, user)\n"),
            ("G1.5: kill", "G1.5: kill user task 'user_child'\n"),
            ("launcher died", "launcher died: exit code 70\n"),
            ("launcher 停摆", "launcher: submit busy（present 单飞让位重试）: 帽到点\n"),
            ("guifbd: sample mismatch", "guifbd: sample mismatch @100,108 got=f1f3f5 want=ff2055bf\n"),
        ):
            expect_error(f"致命行 {name}", lambda n=name, l=line: verify_serial(good + l), f"A2 fatal：串口出现 {name}")
            got = serial_counts(good + line)
            if got[name] != 1:
                raise SmokeError(f"致命行 {name} 计数应为 1：{got[name]}")
        for word in ("recycle", "evict", "killed", "no EOF", "exit code"):
            line = f"eco: app BROWSER {word}\n"
            expect_error(f"eco 坏行 {word}", lambda l=line: verify_serial(good + l), "A8 serial：串口出现 eco 坏行")
            if serial_counts(good + line)["eco bad"] != 1:
                raise SmokeError(f"eco 坏行 {word} 计数应为 1")
        expect_error("no win 10s", lambda: verify_serial(good + "app BROWSER: no win 10s\n"), "no win 10s")
        # A10 文字引擎：这一靴点开的矢量应用要有一行经 svcmgr 转来的「字库装上了」，整靴不许有退回点阵与装不上。
        ok_line = "app BROWSER: browser: vector font ok bytes=1668756\n"
        if verify_text_engine(good + ok_line, ["BROWSER"]) != {"ok": ["BROWSER"], "bad": 0}:
            raise SmokeError("A10 绿样本异常")
        glued_ok = "launcher: fg enter v=637534215 " + ok_line
        if verify_text_engine(good + glued_ok, ["BROWSER"])["ok"] != ["BROWSER"]:
            raise SmokeError("A10：别的进程的半行粘在前面时也要认得「字库装上了」")
        expect_error("没有「字库装上了」行", lambda: verify_text_engine(good, ["BROWSER"]), "整靴没有这几个应用经 svcmgr 转来的")
        expect_error("别的应用的「字库装上了」不算", lambda: verify_text_engine(good + "app SETTINGS: settings: vector font ok bytes=1668756\n", ["BROWSER"]), "BROWSER")
        expect_error("应用退回点阵", lambda: verify_text_engine(good + ok_line + "app MMS: mms: text bitmap fallback n=3\n", ["BROWSER"]), "文字退回点阵")
        expect_error("启动器退回点阵", lambda: verify_text_engine(good + ok_line + "launcher: text bitmap fallback n=1\n", ["BROWSER"]), "文字退回点阵")
        expect_error("字库装不上", lambda: verify_text_engine(good + ok_line + "app FILES: files: vector font bad\n", ["BROWSER"]), "文字退回点阵")
        expect_error("应用 ID 非法", lambda: text_ok_rx("FILE S"), "只许大写字母")
        # 终端也是矢量应用（berry-sdk UiSession 装系统等宽字库）：只点终端的靴同样要求「字库装上了」。
        term_ok = "app TERMINAL: terminal: vector font ok bytes=51132\n"
        if verify_text_engine(good + term_ok, ["TERMINAL"]) != {"ok": ["TERMINAL"], "bad": 0}:
            raise SmokeError("A10：终端靴字库标记异常")
        expect_error("终端靴缺字库装上了行", lambda: verify_text_engine(good, ["TERMINAL"]), "整靴没有这几个应用")
        expect_error("终端靴里的退回点阵照样红", lambda: verify_text_engine(good + term_ok + "photos: text bitmap fallback n=2\n", ["TERMINAL"]), "文字退回点阵")
        # 同形但不是标记的不算：`vector font okx`、`vector font okay`。
        for decoy in ("app BROWSER: browser: vector font okay\n", "app BROWSER: browser: vector font okx\n", "xapp BROWSER: browser: vector font ok\n"):
            expect_error(f"形似而不是：{decoy.strip()}", lambda d=decoy: verify_text_engine(good + d, ["BROWSER"]), "整靴没有这几个应用")
        expect_error("没有 it 行", lambda: verify_serial(good.replace("eco: app BROWSER it 03\n", "").replace("eco: app BROWSER it 04\n", "")), "没有 eco: app BROWSER it")
        expect_error("别的应用的 it 不算", lambda: verify_serial(good, app="FILES"), "没有 eco: app FILES it")
        expect_error("应用 ID 非法", lambda: re_app_it("files"), "只许大写字母")
        expect_error("应用 ID 带正则元字符", lambda: re_app_it("FILE S"), "只许大写字母")
        # 不该误伤的行：alive、unsigned、别的应用的正常拉起、不带 eco 前缀的退出码行、两位十六进制形。
        noisy = good + "eco: app BROWSER alive\neco: app FILES unsigned\neco: app FILES it 02\napp TERMINAL: exit code\neco: app BROWSER it 0a\n"
        if serial_counts(noisy)["app it"] != 3 or verify_serial(noisy, it_exact=3)["app it"] != 3:
            raise SmokeError("两位十六进制 it 行没被计入")
        if serial_counts(noisy, "FILES")["app it"] != 1:
            raise SmokeError("按应用计数：FILES 的 it 行应为 1")
        if serial_counts("eco: app BROWSER killedx\n")["eco bad"] != 0:
            raise SmokeError("killed 后接字母不该匹配（词界）")
        if serial_counts("TERM: killed 'user_child'\n")["eco bad"] != 0:
            raise SmokeError("TERM: killed 不是 eco 坏行")
        # 启动器的行不锚行首：串口不是按行原子的，别的进程的半行会粘在前面（gui8 的串口里就有
        # `launcher: fg enter … src=appdemo: window wid=` 两个进程写串一行的实例）——粘了前缀也要认得；
        # 更长的词（xlauncher:）不算。
        glued = "gui-inputd: tally h=0 p=0 e=0 launcher: submit busy（present 单飞让位重试）: 帽到点\n"
        if serial_counts(glued)["launcher 停摆"] != 1:
            raise SmokeError("粘了前缀的启动器停摆行没被认出")
        if serial_counts("xlauncher: submit busy（present 单飞让位重试）: 帽到点\n")["launcher 停摆"] != 0:
            raise SmokeError("xlauncher: 这种更长的词不该算启动器的行")
        if serial_counts("photos: submit busy（present 单飞让位重试）: 帽到点\n")["launcher 停摆"] != 0:
            raise SmokeError("应用自己的 submit busy 到帽行不该算启动器停摆")
        # 合并树（第二轮后半之后）的启动器：让位到帽改丢帧、fail 改非零退出，到帽的只剩帧回调等待那一处——致命行照样咬得住
        # （旧形 submit busy … 帽到点 与新形 frame callback busy … 帽到点 都认）；合并树新增的常态行（KNOWN_LINES）逐条都不当致命行。
        for cap_line in ("launcher: frame callback busy（present 单飞让位重试）: 帽到点\n",
                         "gui-inputd: tally h=0 p=0 e=0 launcher: frame callback busy（present 单飞让位重试）: 帽到点\n"):
            if serial_counts(cap_line)["launcher 停摆"] != 1:
                raise SmokeError(f"帧回调等到帽的启动器行该算启动器停摆：{cap_line!r}")
        # 启动器里每一处 busy 等待的到帽行都算（应用壳 busy_step 的五个调用点：帧回调、帧时序、释放、投票、开机释放——
        # 正则认的是 `<小写词> busy（…）: 帽到点` 这一个形，不是逐处点名）；到帽行后面粘了别的进程的字也认得。
        for cap_line in ("launcher: frame timing busy（present 单飞让位重试）: 帽到点\n",
                         "launcher: release busy（present 单飞让位重试）: 帽到点\n",
                         "launcher: vote busy（present 单飞让位重试）: 帽到点\n",
                         "launcher: boot release busy（present 单飞让位重试）: 帽到点\n",
                         "launcher: frame callback busy（present 单飞让位重试）: 帽到点gui-wmd: send busy 帽到点（丢帧继续）\n"):
            if serial_counts(cap_line)["launcher 停摆"] != 1:
                raise SmokeError(f"启动器自己的到帽行该算启动器停摆：{cap_line!r}")
        # 只认启动器自己的行：gui-wmd 与应用壳也打 `… 帽到点` 行（gui8 与集成镜像的串口里两个进程写串一行是常事），
        # 粘在启动器普通行后面时行里多出 `<tag>:` 这一截——不算启动器停摆（宽形 `launcher: .*帽到点` 会把它们数成 1）。
        # 样本取自合并树的真行形：启动器的 fg enter、feed N removed、route on、submit busy 首忙行、frame dropped 行、
        # busy face set 行，各粘一句 gui-wmd 的 send busy / relay recv 到帽行与应用壳的 frame callback 到帽行。
        # 末两条钉的是「busy 与冒号之间不许再有冒号」这一道：启动器的首忙行或 frame dropped 行后面粘上应用壳的到帽行，
        # 行里从启动器的 busy 到 `: 帽到点` 之间隔着 `<tag>:`——把 `[^:：]*` 放宽成 `.*` 就会把它们数成启动器停摆。
        for glued_other in (
            "launcher: fg enter v=637534215 src=pollgui-wmd: send busy 帽到点（丢帧继续）\n",
            "launcher: feed 3 removed ch=196619 photos: frame callback busy（present 单飞让位重试）: 帽到点\n",
            "launcher: route ongui-wmd: send busy 帽到点\n",
            "launcher: submit busy（present 单飞让位重试）gui-wmd: send busy 帽到点（丢帧继续）\n",
            "launcher: submit busy: frame droppedgui-wmd: send busy 帽到点\n",
            "launcher: busy face set err=EPIPEgui-wmd: relay recv 帽到点（快答 ST_BUSY+毒化 present）\n",
            "launcher: submit busy（present 单飞让位重试）photos: frame callback busy（present 单飞让位重试）: 帽到点\n",
            "launcher: submit busy: frame droppedphotos: frame callback busy（present 单飞让位重试）: 帽到点\n",
        ):
            if serial_counts(glued_other)["launcher 停摆"] != 0:
                raise SmokeError(f"启动器普通行后面粘了别的进程的到帽行，不该算启动器停摆：{glued_other!r}")
        if not known_lines_clean(good):
            raise SmokeError("合并树新增的常态行不该被当成致命行、eco 坏行或 no win")
        expect_error("启动器到帽的新形整靴红 A2", lambda: verify_serial(good + "launcher: frame callback busy（present 单飞让位重试）: 帽到点\n"), "A2 fatal：串口出现 launcher 停摆")
        # 启动器重启帽用尽（只记不断）：第二次退出后 svcmgr 打的那一行；第一次退出（launcher died）由 A2 判红。
        cap_text = good + "eco: launcher died\neco: launcher restart\neco: launcher died\neco: launcher restart cap exhausted\n"
        if launcher_cap_exhausted(cap_text) != 1 or launcher_cap_exhausted(good) != 0:
            raise SmokeError("启动器重启帽用尽行的计数异常")
        if launcher_cap_exhausted("some=thing eco: launcher restart cap exhausted\n") != 1 or launcher_cap_exhausted("eco: launcher restart cap exhaustedx\n") != 0:
            raise SmokeError("重启帽用尽行的词界或粘前缀处理异常")
        expect_error("launcher died 整靴红 A2", lambda: verify_serial(cap_text), "A2 fatal：串口出现 launcher died")
        if "重启帽用尽" not in cap_note(1) or cap_note(0) != "":
            raise SmokeError("重启帽用尽的文案异常")
        for glued_route in ("launcher: fg enter v=1 src=poll\nappdemo: window wid=5 eff=1088x1668+0+117launcher: route on\n",
                            "some=thing launcher: route on\n"):
            if RE_ROUTE.search(glued_route) is None:
                raise SmokeError(f"粘了前缀的 route on 行没被认出：{glued_route!r}")
        if RE_ROUTE.search("launcher: route onx\n") is not None or RE_ROUTE.search("xlauncher: route on\n") is not None:
            raise SmokeError("route on 的词界失效")
        # 启动链楔死签名（只记不断）：真串口的形——楔死靴在 LAUNCH ok 之前有 STUCK-W user_* age ≥ 60 与 wm 安静段 ≥ 60；
        # 干净靴的 STUCK-W 点名内核线程、安静段十几秒；停摆靴一行 STUCK 都没出（它的红在 A1）。LAUNCH ok 之后的不算。
        wedged = (
            "APP ok n=10\nAPPUI ok n=9\n"
            "STUCK aged=19 sleepers=19 quiet=0 tt=13709 rq=1\n"
            "STUCK-W 'user_svcmgr_pager' as=1 obj=sleep sig=0x0000000000000000 age=114s dl=-114s\n"
            "STUCK-W 'user_child' as=1 obj=key=0xffffffffffffffff sig=0x0000000000000001 age=114s dl=-114s\n"
            "STUCK-W 'user_child' as=1 obj=Channel:0xffffff8048f86900 sig=0x0000000000000001 age=124s dl=-114s\n"
            "SCHED picks i:UNSPEC=11720 LATCRIT=0 INTERACTIVE=2 UTILITY=3 BACKGROUND=3 MAINT=0 | band2 picks=2 rt=0cy band3 picks=3 band4 picks=3 rt=0cy\n"
            "gui-inputd: wm WAIT 安静段（115s 无应答）——重发一次探测（桌面静止时属常态）\n"
            "app apptomb up c=0\nLAUNCH ok\n"
        )
        w = boot_chain_wedge(wedged)
        if not w or w["max_s"] != 124 or w["quiet_s"] != 115 or [n for n, _s in w["stuck"]] != ["user_svcmgr_pager", "user_child", "user_child"]:
            raise SmokeError(f"楔死靴的签名读数异常：{w}")
        if "启动链楔死 124s" not in wedge_note(w) or "user_svcmgr_pager 114s" not in wedge_note(w) or "wm 安静段 115s" not in wedge_note(w):
            raise SmokeError(f"楔死文案异常：{wedge_note(w)}")
        clean = (
            "STUCK aged=6 sleepers=19 quiet=0 tt=13759 rq=1\n"
            "STUCK-W 'dpg_pager' as=0 obj=key=0xffffff804011681e sig=0x0008000000000000 age=37s dl=inf\n"
            "STUCK-W 'it_mid' as=0 obj=sleep sig=0x0000000000000000 age=37s dl=inf\n"
            "gui-inputd: wm WAIT 安静段（18s 无应答）——重发一次探测（桌面静止时属常态）\nLAUNCH ok\n"
        )
        if boot_chain_wedge(clean) is not None:
            raise SmokeError("干净靴（内核线程 37s、安静段 18s）不该有楔死签名")
        after = "LAUNCH ok\nSTUCK-W 'user_child' as=1 obj=sleep sig=0x0 age=99s dl=-99s\ngui-inputd: wm WAIT 安静段（99s 无应答）\n"
        if boot_chain_wedge(after) is not None:
            raise SmokeError("LAUNCH ok 之后的 STUCK-W 不算启动链楔死")
        if boot_chain_wedge("APPUI ok n=9\n") is not None:
            raise SmokeError("停摆靴（零 STUCK 行）没有签名——它的红在 A1")
        # 内核线程的 STUCK-W 再老也不算（tcg 冒烟格里 ktest 之后多份 STUCK-W 点名内核线程，是 tcg 慢的假阳性）。
        kthread = "STUCK-W 'dpg_pager' as=0 obj=key=0xffffff804011681e sig=0x0008000000000000 age=99s dl=inf\nSTUCK-W 'it_mid' as=0 obj=sleep sig=0x0 age=120s dl=inf\nLAUNCH ok\n"
        if boot_chain_wedge(kthread) is not None:
            raise SmokeError("内核线程卡了 99 秒不该算启动链楔死")
        if wedge_note(None) != "":
            raise SmokeError("没有签名时不该有文案")
        ok("串口判语（六样致命行含启动器停摆行——只认启动器自己的 `<小写词> busy（…）: 帽到点`：旧形 submit busy 到帽与新形 frame callback busy 到帽都认、应用壳五处 busy 的到帽行都认、到帽行后面粘了别的进程的字也认；启动器普通行后面粘 gui-wmd 或应用壳的到帽行不算（六种真行形各一条负样本）；五种 eco 坏行含 exit code、no win、缺 it 各拒；it 恰 2——1 条与 3 条都红、输入档口径恰 1；alive/unsigned/非 eco 退出码行不误伤；合并树新增的六条常态行不当致命行；按应用计 it；启动器的行粘了前缀也认得；启动链楔死签名三档各读得对；启动器重启帽用尽行计数与文案）")

        # 5) 坐标表、内容带、启动键。
        for name, prof in DISPLAYS.items():
            w, h = prof["w"], prof["h"]
            for app_name, pt in prof["apps"].items():
                if not (0 <= pt[0] < w and 0 <= pt[1] < h):
                    raise SmokeError(f"{name} 坐标越界：{app_name} {pt}")
            bx, by, bw, bh = band_rect(w, h)
            if not (bx == round(w * 0.1) and bw == round(w * 0.9) - bx and by == round(h * 0.15) and bh == round(h * 0.9) - by):
                raise SmokeError(f"{name} 内容带算错：{(bx, by, bw, bh)}")
            # 返回键不该落在内容带里（带是应用的画面区，键在导航带里）；图标在不在内容带里无所谓
            # （点它的时候应用窗还没出来，不碍事；输入归应用的镜像上再点它会投给应用——A5 按窗还在判）。
            for pt in (prof["back"],):
                if bx <= pt[0] < bx + bw and by <= pt[1] < by + bh:
                    raise SmokeError(f"{name} 点 {pt} 落进了内容带 {(bx, by, bw, bh)}")
                # 返回键落在导航带里（导航带高 nav_h 是键盘档量测矩形的下界，表错了字就被裁掉）。
                if not (h - prof["nav_h"] <= pt[1] < h) or prof["sb_h"] + prof["nav_h"] >= h:
                    raise SmokeError(f"{name} 返回键 {pt} 不在导航带（高 {prof['nav_h']}）里，或状态栏加导航带占了整屏")
            area = app_area_rect(w, h, prof["sb_h"], prof["nav_h"])
            if area[0] != 0 or area[1] != prof["sb_h"] or area[2] != w or area[1] + area[3] != h - prof["nav_h"]:
                raise SmokeError(f"{name} 应用有效区算错：{area}")
        if band_rect(1088, 1920) != (109, 288, 870, 1440):
            raise SmokeError(f"竖屏 1088 宽内容带异常：{band_rect(1088, 1920)}")
        if band_rect(800, 600) != (80, 90, 640, 450):
            raise SmokeError(f"横屏 800 宽内容带异常：{band_rect(800, 600)}")
        # 应用有效区：竖屏 (0,117,1088,1668)；800×600 统一模型 40/67 → (0,40,800,493)。
        if app_area_rect(1088, 1920, 117, 135) != (0, 117, 1088, 1668) or app_area_rect(800, 600, 40, 67) != (0, 40, 800, 493):
            raise SmokeError("应用有效区算错")
        if DISPLAYS["1080x1920@60"]["sb_h"] != 117 or DISPLAYS["1080x1920@60"]["nav_h"] != 135 or DISPLAYS["800x600@60"]["sb_h"] != 40 or DISPLAYS["800x600@60"]["nav_h"] != 67:
            raise SmokeError("显示表的状态栏/导航带高漂了")
        expect_error("显示尺寸查不到", lambda: display_profile("640x480@60"), "不在坐标表里")
        # 应用表：两种显示八个应用都有入口（横屏两行网格）；--app all 按 APP_ORDER 展开。
        if apps_for("1080x1920@60", "all") != list(APP_ORDER):
            raise SmokeError(f"竖屏 --app all 展开异常：{apps_for('1080x1920@60', 'all')}")
        if apps_for("800x600@60", "all") != list(APP_ORDER):
            raise SmokeError(f"横屏 --app all 展开异常：{apps_for('800x600@60', 'all')}")
        # 同一显示下各应用的坐标两两不同（两个应用共用一格 = 表抄错了行，扫掠会点开别的应用）。
        for name, prof in DISPLAYS.items():
            pts = [prof["apps"][a] for a in APP_ORDER if a in prof["apps"]]
            if len(set(pts)) != len(pts):
                raise SmokeError(f"{name} 坐标表里有应用共用一格：{pts}")
        if apps_for("1080x1920@60", "TERMINAL") != ["TERMINAL"]:
            raise SmokeError("--app 单个展开异常")
        expect_error("不在表里的应用", lambda: apps_for("800x600@60", "APPDEMO"), "没有入口")
        expect_error("不认识的应用", lambda: apps_for("1080x1920@60", "NOPE"), "没有入口")
        if fw_cfg_keys("800x600@60", "hvf", 7) != [("display", "800x600@60"), ("accel", "hvf"), ("noktest", "1"), ("demo-face", "off"), ("rtc", "7")]:
            raise SmokeError("hvf 启动键异常")
        if [k for k, _ in fw_cfg_keys("800x600@60", "tcg", 7)] != ["display", "noktest", "demo-face", "rtc"]:
            raise SmokeError("tcg 不该注 accel 键（berry fwcfg_plan 同款）")
        expect_error("加速器非法", lambda: fw_cfg_keys("800x600@60", "kvm", 7), "只能是 hvf 或 tcg")
        # 开机模式键：给了才是第六条，不给不注；取值只认两个。
        if fw_cfg_keys("800x600@60", "hvf", 7, "verbose") != [("display", "800x600@60"), ("accel", "hvf"), ("noktest", "1"), ("demo-face", "off"), ("rtc", "7"), ("bootmode", "verbose")]:
            raise SmokeError("bootmode 键没按预期注入")
        if any(k == "bootmode" for k, _ in fw_cfg_keys("800x600@60", "hvf", 7)):
            raise SmokeError("没给 --boot-mode 却注了 bootmode 键")
        expect_error("开机模式非法", lambda: fw_cfg_keys("800x600@60", "hvf", 7, "loud"), "只能是 splash 或 verbose")
        if "opt/berry/bootmode" not in " ".join(qemu_command("Q", Path("/i"), "/fw", Path("/v"), Path("/d"), Path("/r"), Path("/s"), Path("/q"), "800x600@60", "hvf", 0, "splash")):
            raise SmokeError("给了 --boot-mode 却没进 QEMU 命令行")
        expect_error("--accel 非法", lambda: choose_accel("whpx"), "auto、hvf 或 tcg")
        if choose_accel("hvf") != ("hvf", "") or choose_accel("tcg") != ("tcg", ""):
            raise SmokeError("--accel hvf/tcg 原样返回异常")
        # auto 的裁决照 berry 的 auto_accel：macOS arm64 → hvf，其余 tcg（临时换平台判）。
        real_platform, real_machine = sys.platform, platform.machine
        try:
            for plat, mach, want in (("darwin", "arm64", "hvf"), ("darwin", "x86_64", "tcg"), ("linux", "aarch64", "tcg")):
                sys.platform, platform.machine = plat, (lambda m=mach: m)  # type: ignore[assignment]
                got = choose_accel("auto")
                if got[0] != want or "auto：" not in got[1]:
                    raise SmokeError(f"auto 在 {plat}/{mach} 应判 {want}：{got}")
        finally:
            sys.platform, platform.machine = real_platform, real_machine  # type: ignore[assignment]
        r_ = Path("/r")
        cmd = qemu_command(
            "QEMU", Path("/i/berryos.img"), "/fw/code.fd", r_ / "vars.fd", r_ / "data.img",
            r_ / "ram.bin", r_ / "serial.log", r_ / "qmp.sock", "1080x1920@60", "hvf", 5,
        )
        joined = " ".join(cmd)
        for need in (
            "-machine virt,memory-backend=mem", "-accel hvf", "-cpu host", "-m 256M",
            "-display none", "-monitor none",
            "memory-backend-file,id=mem,size=256M,mem-path=/r/ram.bin,share=on",
            "-serial file:/r/serial.log",
            "if=pflash,format=raw,readonly=on,file=/fw/code.fd",
            "if=pflash,format=raw,file=/r/vars.fd",
            "if=none,file=/i/berryos.img,format=raw,id=bb,snapshot=on",
            "qemu-xhci", "usb-storage,drive=bb",
            "virtio-mmio.force-legacy=false",
            "if=none,id=dd,format=raw,file=/r/data.img,cache.writeback=off",
            "virtio-blk-device,drive=dd", "virtio-tablet-device", "virtio-keyboard-device",
            "virtio-gpu-device", "ramfb",
            "name=opt/berry/display,string=1080x1920@60", "name=opt/berry/accel,string=hvf",
            "name=opt/berry/noktest,string=1", "name=opt/berry/demo-face,string=off",
            "name=opt/berry/rtc,string=5",
            "-qmp unix:/r/qmp.sock,server=on,wait=off",
        ):
            if need not in joined:
                raise SmokeError(f"QEMU 命令缺 {need!r}")
        if cmd.index("virtio-gpu-device") > cmd.index("ramfb"):
            raise SmokeError("virtio-gpu 必须先于 ramfb 声明")
        if "-no-reboot" not in cmd:
            raise SmokeError("缺 -no-reboot")
        cmd_tcg = " ".join(qemu_command("QEMU", Path("/i.img"), "/fw", Path("/v"), Path("/d"), Path("/r"), Path("/s"), Path("/q"), "800x600@60", "tcg", 0))
        if "opt/berry/accel" in cmd_tcg or "-cpu cortex-a72" not in cmd_tcg or "-accel tcg" not in cmd_tcg:
            raise SmokeError("tcg 命令异常")
        if "format=qcow2" not in " ".join(qemu_command("Q", Path("/i.qcow2"), "/fw", Path("/v"), Path("/d"), Path("/r"), Path("/s"), Path("/q"), "800x600@60", "hvf", 0)):
            raise SmokeError("qcow2 镜像格式没跟着后缀")
        ok(f"坐标表（{', '.join(DISPLAYS)}）、内容带、启动键、QEMU 命令")

        # 6) 数据盘：mkfat + 印章，不带哨兵；印章坏、带哨兵都拒。
        disk = tmp / "data.img"
        create_data_disk(disk)
        verify_data_disk(disk)
        expect_error("数据盘已存在", lambda: create_data_disk(disk), "拒绝覆盖")
        bad = tmp / "bad.img"
        shutil.copyfile(disk, bad)
        with bad.open("r+b") as f:
            f.seek(0)
            f.write(b"XXXXXXXXXXXX")
        expect_error("印章不符", lambda: verify_data_disk(bad), "印章缺失")
        smk = tmp / "smk.img"
        shutil.copyfile(disk, smk)
        with smk.open("r+b") as f:
            f.seek(8192 + 512 + 4 * 512)  # mkfat 默认盘的根目录首项
            f.write(SMK_NAME11)
        expect_error("带哨兵的盘", lambda: verify_data_disk(smk), "带了哨兵")
        ok("数据盘（mkfat FAT12 + 印章；印章坏、带哨兵、拒绝覆盖）")

        # 7) 镜像新鲜度：manifest 两条目（/KERNEL.ELF、/INITRD.BIN）逐条对拍优先，没条目才比 mtime；
        #    不在即拒；判不了也拒（不拿判不了当新鲜）。
        kd = tmp / "fresh"
        kd.mkdir()
        kelf = kd / "berry-kernel"
        kelf.write_bytes(b"KERNEL-NEW")
        cpio = kd / "rootfs.cpio"
        cpio.write_bytes(b"ROOTFS-NEW")
        img = kd / "berryos.img"
        img.write_bytes(b"IMAGE-OLD")
        man = kd / "manifest.txt"
        man.write_text(
            "item path=/KERNEL.ELF sha256=%s\nitem path=/INITRD.BIN sha256=%s\n"
            % (sha256_file(kelf), sha256_file(cpio))
        )
        fresh, why = check_image_freshness(img, kelf, cpio, man)
        if not fresh or "/INITRD.BIN" not in why or "/KERNEL.ELF" not in why:
            raise SmokeError(f"两条目哈希一致应判新鲜并点名两条：{fresh} {why}")
        os.utime(img, (1, 1))
        if not check_image_freshness(img, kelf, cpio, man)[0]:
            raise SmokeError("哈希一致时不该看 mtime")
        kelf.write_bytes(b"KERNEL-CHANGED")
        fresh, why = check_image_freshness(img, kelf, cpio, man)
        if fresh or "陈旧" not in why or "/KERNEL.ELF" not in why:
            raise SmokeError(f"内核哈希不符应判陈旧：{fresh} {why}")
        kelf.write_bytes(b"KERNEL-NEW")
        cpio.write_bytes(b"ROOTFS-CHANGED")  # 只改用户态（launcher、guifbd、应用都在 rootfs.cpio 里）
        fresh, why = check_image_freshness(img, kelf, cpio, man)
        if fresh or "陈旧" not in why or "/INITRD.BIN" not in why:
            raise SmokeError(f"只改 rootfs.cpio 也该判陈旧：{fresh} {why}")
        cpio.unlink()
        fresh, why = check_image_freshness(img, kelf, cpio, man)
        if fresh or "找不到rootfs.cpio" not in why:
            raise SmokeError(f"manifest 记了 INITRD 而现场无 rootfs.cpio 应判陈旧：{fresh} {why}")
        cpio.write_bytes(b"ROOTFS-NEW")
        fresh, why = check_image_freshness(img, None, cpio, man)
        if fresh or "找不到内核 ELF" not in why:
            raise SmokeError(f"manifest 记了哈希而现场无内核应判陈旧：{fresh} {why}")
        # manifest 只有内核条目：rootfs 不在比对里，内核一致就新鲜（与 image-fresh.sh 的逐条目同款）。
        man_k = kd / "manifest-k.txt"
        man_k.write_text("item path=/KERNEL.ELF sha256=%s\n" % sha256_file(kelf))
        if not check_image_freshness(img, kelf, None, man_k)[0]:
            raise SmokeError("manifest 只有内核条目、内核一致应判新鲜")
        img.write_bytes(b"IMAGE-NEWER")
        fresh, why = check_image_freshness(img, kelf, cpio, None)
        if not fresh or "不早于" not in why:
            raise SmokeError(f"无 manifest 时 mtime 新应判新鲜：{fresh} {why}")
        os.utime(img, (1, 1))
        for src, label in ((kelf, "内核 ELF"), (cpio, "rootfs.cpio")):
            other = cpio if src is kelf else kelf
            fresh, why = check_image_freshness(img, src, other, None)
            if fresh or "陈旧" not in why or label not in why:
                raise SmokeError(f"无 manifest 时镜像早于{label}应判陈旧：{fresh} {why}")
        fresh, why = check_image_freshness(img, None, None, None)
        if fresh or "判不了" not in why or "拒绝跑" not in why:
            raise SmokeError(f"无 manifest 无内核应判不了并拒跑：{fresh} {why}")
        fresh, why = check_image_freshness(kd / "nope.img", kelf, cpio, man)
        if fresh or "不在" not in why:
            raise SmokeError("镜像不在应判不新鲜")
        if manifest_sha(kd / "nope.txt") is not None or manifest_sha(man, "/NOPE.BIN") is not None:
            raise SmokeError("manifest 不在或无条目应返回 None")
        if manifest_sha(man, "/INITRD.BIN") != hashlib.sha256(b"ROOTFS-NEW").hexdigest():
            raise SmokeError("manifest_sha 取条目异常（INITRD 条目记的是 ROOTFS-NEW 的哈希）")
        ok("镜像新鲜度（/KERNEL.ELF 与 /INITRD.BIN 两条目对拍、只改用户态也陈旧、mtime 兜底、不在与判不了都拒）")

        # 8) QMP 协议：三批单击与坐标、键事件（敲一串字逐键 down/up 成对、qcode 映射）、screendump 不带 device 且能读回。
        sock = tmp / "qmp.sock"
        mock = MockQmp(sock, shot=(40, 30, bytes(_mk_img(40, 30, (1, 2, 3))[2]))).start()
        cli = QmpClient(sock, timeout=5.0)

        def timed_click():
            """单击一次，返回 (墙钟耗时, 这次单击里 time.sleep 的实参表, 单击前 MockQmp 已记的批数)。
            实参表是批间隔的绝对量：click 里每个 input-send-event 之后睡的该是 CLICK_GAP_S 本身，不是字面值——
            这一条不随常量的现值缩放（常量的值由登记表守）；墙钟耗时只是它的影子，宿主重载会把它撑开。"""
            slept: list = []
            n_before = len(mock.batches)
            inner_sleep = time.sleep

            def _rec(s):
                slept.append(s)
                inner_sleep(s)

            time.sleep = _rec  # type: ignore[assignment]
            try:
                t0 = time.monotonic()
                cli.click(157, 253, 1080, 1920)
                dt = time.monotonic() - t0
            finally:
                time.sleep = inner_sleep  # type: ignore[assignment]
            return dt, slept, n_before

        def host_load() -> float:
            """宿主一分钟载荷；没有 os.getloadavg 的平台记 0（= 不算重载）。time 模块没有 getloadavg——
            macOS 上调它是 AttributeError，「宿主重载重量一次」那条分支曾经从没被走到过，走到就崩。"""
            f = getattr(os, "getloadavg", None)
            return float(f()[0]) if f else 0.0

        LOAD_HEAVY = 4.0

        def measure_click():
            """单击并计时；墙钟超了名义十倍且宿主重载（载荷 > LOAD_HEAVY）就重量一次，以重量后那一次为准——
            批数起点跟着它走（重量前那 3 批不计进这一次）。两次都超才算批间隔被改。"""
            dt, slept, n_before = timed_click()
            if dt > 2 * CLICK_GAP_S * 10 and host_load() > LOAD_HEAVY:
                dt, slept, n_before = timed_click()
            return dt, slept, n_before

        dt_click, slept, n_click = measure_click()
        click_batches = mock.batches[n_click:]
        if len(click_batches) != 3:
            raise SmokeError(f"单击该发 3 批，得了 {len(click_batches)}（MockQmp 共记 {len(mock.batches)} 批）")
        # 批间隔的三道对拍：① sleep 实参恰是 CLICK_GAP_S × 3（绝对量：click 用的是这个常量，不是字面值——批间隔
        # 进的是客机量到的按住时长，超过 450 毫秒被 berry-ui 判成长按不出 Click）；② 墙钟耗时在名义的 0.8 到 10 倍之间
        # （只是影子：重载下重量一次后仍超才算）。常量的值另由登记表钉在 0.05、语义上限 0.2（不到长按阈的一半）——
        # 登记表守值、① 守用的是这个常量、② 只是影子，别把 ② 记成时序断言的功劳。
        if slept != [CLICK_GAP_S] * 3:
            raise SmokeError(f"单击三批之后的 sleep 实参 {slept} ≠ {[CLICK_GAP_S] * 3}：批间隔没用 CLICK_GAP_S")
        if not (2 * CLICK_GAP_S * 0.8 <= dt_click <= 2 * CLICK_GAP_S * 10):
            raise SmokeError(f"单击三批的耗时 {dt_click:.3f}s 不在 [{2 * CLICK_GAP_S * 0.8:.3f}, {2 * CLICK_GAP_S * 10:.3f}]：批间隔被改了")
        # 「宿主重载重量一次」那条分支强制走一遍，期望过：载荷撑高、第一次单击的三次 sleep 撑慢到墙钟超帽，重量后的
        # 那一次不被撑慢——批数起点必须跟着重量后那一次走（不跟着走就把重量前那 3 批算进去，批数断言假红）。
        # 慢睡量按常量缩放：三次慢睡的墙钟和（3 × 这个量）要稳超 measure_click 的重量门槛（2 × CLICK_GAP_S × 10），常量取到
        # 语义上限 0.2 也进得了重量分支。原先硬编码 0.45 秒——常量 ≥ 0.0675（3 × 0.45 ÷ 20）就进不了分支，这条腿于是成了
        # CLICK_GAP_S 的第二道隐含上限，与登记表的语义上限 0.2 互相矛盾（常量改成上限之内的 0.2 自检就红）。这条腿只验
        # 「分支走到、批数起点跟着走」；守 0.2 的只许是登记表后面那一条语义上限检查。
        forced = {"slow": 3}
        orig_load, orig_sleep = os.getloadavg, time.sleep

        def _slow_first3(s):
            if forced["slow"] > 0:
                forced["slow"] -= 1
                s = max(s, 2 * CLICK_GAP_S * 10 / 2)
            orig_sleep(s)

        os.getloadavg = lambda: (LOAD_HEAVY + 1.0, 0.0, 0.0)  # type: ignore[assignment]
        time.sleep = _slow_first3  # type: ignore[assignment]
        try:
            n_forced = len(mock.batches)
            _dt2, slept2, n2 = measure_click()
        finally:
            os.getloadavg = orig_load  # type: ignore[assignment]
            time.sleep = orig_sleep  # type: ignore[assignment]
        if forced["slow"] != 0 or len(mock.batches) - n_forced != 6 or n2 != n_forced + 3 or slept2 != [CLICK_GAP_S] * 3:
            raise SmokeError(
                f"强制走重量分支该重量一次并以重量后那一次为准：慢睡剩 {forced['slow']}、新增批 {len(mock.batches) - n_forced}、"
                f"起点偏移 {n2 - n_forced}、实参 {slept2}"
            )
        n_before = len(mock.batches)
        real_key_gap = KEY_GAP_S
        globals()["KEY_GAP_S"] = 0.001  # 对拍的是事件形不是时序：键间隔临时缩到 1 毫秒
        try:
            cli.type_text("echo hi\n")
        finally:
            globals()["KEY_GAP_S"] = real_key_gap
        n_keys = len(mock.batches) - n_before
        # 最快节奏（gap 0）：一次 sleep 都不许睡，down/up 照样成对、照样只隔 QMP 往返——与场景台 `"gap": 0` 同一种压力。
        n_fast0 = len(mock.batches)
        slept_fast: list = []
        inner_sleep2 = time.sleep
        time.sleep = lambda s: slept_fast.append(s)  # type: ignore[assignment]
        try:
            cli.type_text(INPUT_FAST, FAST_GAP_S)
        finally:
            time.sleep = inner_sleep2  # type: ignore[assignment]
        fast_batches = mock.batches[n_fast0:]
        n_fast = len(fast_batches)
        cli.screendump(tmp / "s.ppm")
        cli.quit()
        mock.join()
        if len(mock.batches) != n_fast0 + n_fast:
            raise SmokeError(f"QMP 批数 {len(mock.batches)} != {n_fast0} + {n_fast}")
        if slept_fast or n_fast != 2 * len(INPUT_FAST):
            raise SmokeError(f"最快节奏该零间隔、{2 * len(INPUT_FAST)} 批 down/up：睡了 {slept_fast[:3]}、批 {n_fast}")
        fast_downs = [b for b in fast_batches if b[0]["data"].get("down") is True]
        fast_ups = [b for b in fast_batches if b[0]["data"].get("down") is False]
        if len(fast_downs) != len(INPUT_FAST) or len(fast_ups) != len(INPUT_FAST) \
                or any(b[0]["data"]["key"]["data"] != fast_downs[i][0]["data"]["key"]["data"] for i, b in enumerate(fast_ups)):
            raise SmokeError("最快节奏的键事件 down/up 不成对或 qcode 不一致")
        # Boot.type_text 走 tap_key：每键记进 keys（输入档的证据 keys_sent）——拿只换了 qmp 的真 Boot 核一遍不走旁路
        # （FakeBoot 把 tap_key 也换了，遮得住这条路，所以这里不用它）。
        probe_args = SimpleNamespace(display="1080x1920@60", accel="hvf", image=Path("/i.img"), keep_log=False,
                                     tmp_dir=str(tmp), qemu="q", code="c", aged_minutes=0.0,
                                     red_dir=str(tmp / "red"), red_stamp="T")
        kb = Boot(1, probe_args, tmp / "keys-probe")
        sent: list = []
        kb.qmp = SimpleNamespace(tap_key=lambda k, g=None: sent.append((k, g)))  # type: ignore[assignment]
        kb.type_text("echo hi\n")
        if kb.keys != list("echo hi\n") or [k for k, _g in sent] != list("echo hi\n") or any(g != KEY_GAP_S for _k, g in sent):
            raise SmokeError(f"Boot.type_text 该逐键走 tap_key、缺省节奏每键 KEY_GAP_S、记进 keys：{kb.keys} {sent[:3]}")
        sent.clear()
        kb.type_text("ab\n", FAST_GAP_S)
        if sent != [(c, FAST_GAP_S) for c in "ab\n"]:
            raise SmokeError(f"Boot.type_text 的 gap 该原样透传给每一键（最快节奏是 0）：{sent}")
        shutil.rmtree(tmp / "keys-probe", ignore_errors=True)
        shutil.rmtree(kb.sock_dir, ignore_errors=True)
        # 157×32768/1080 = 4763.50 → 4763；253×32768/1920 = 4317.87 → 4318。
        got = {e["data"]["axis"]: e["data"]["value"] for e in click_batches[0] if e["type"] == "abs"}
        if got.get("x") != 4763 or got.get("y") != 4318:
            raise SmokeError(f"QMP 坐标异常：{got}（期望 x=4763 y=4318）")
        if click_batches[1][0]["data"]["down"] is not True or click_batches[2][0]["data"]["down"] is not False:
            raise SmokeError("QMP 第二批非 btn down 或第三批非 btn up")
        if mock.dumps != [str(tmp / "s.ppm")]:
            raise SmokeError(f"screendump 文件名异常：{mock.dumps}")
        if read_ppm(tmp / "s.ppm") != (40, 30, bytes(_mk_img(40, 30, (1, 2, 3))[2])):
            raise SmokeError("screendump 写出的 PPM 读回不一致")
        ok("QMP（三批单击坐标 4763/4318、批间隔 sleep 实参 × 3 恰是 CLICK_GAP_S 且墙钟在名义十倍内；宿主重载重量一次的分支强制走到、批数起点跟着重量后走；敲字 32 批 down/up 成对、qcode 序列 e c h o spc h i ret；最快节奏 72 批零 sleep；Boot.type_text 逐键记 keys、gap 透传每一键；screendump 不带 device）")

        # 9) 汇总文案：全过 PASS；有红列出第几靴（哪个应用）哪一条。
        good_boots = [{"ok": True, "boot": k, "app": "BROWSER"} for k in (1, 2, 3)]
        s_ok = {"ok": True, "boots": 3, "apps": ["BROWSER"], "total": 3, "passed": 3, "accel": "hvf",
                "display": "800x600@60", "image": "/i.img", "results": good_boots}
        if "PASS：3/3" not in summarize(s_ok):
            raise SmokeError("全过汇总文案异常")
        red = {"ok": False, "boot": 2, "app": "CAMERA", "fail_tag": "A4 hold", "fail": "A4 hold：变化占比 0.4123 > 0.02"}
        s_bad = dict(s_ok, ok=False, passed=3, apps=["BROWSER", "CAMERA"], total=6,
                     results=[good_boots[0], good_boots[1], red, good_boots[2]])
        txt = summarize(s_bad)
        if "FAIL：3/6" not in txt or "第 2 靴 [CAMERA] A4 hold" not in txt or "0.4123" not in txt or "应用 BROWSER/CAMERA" not in txt:
            raise SmokeError(f"有红汇总文案异常：{txt}")
        # 输入档：跑了写明各靴动作；镜像没有 route on 而整档跳过也要写明——跳过的靴不算过（分子只数真过了的）；输入档的红带「输入档」字样。
        inp = [{"ok": True, "boot": k, "app": a, "tier": "input"} for k, a in zip((2, 3, 4), INPUT_APPS)]
        s_in = dict(s_ok, total=4, passed=4, skipped=0, input_tier=list(INPUT_APPS), results=[good_boots[0]] + inp)
        t_in = summarize(s_in)
        if "PASS：4/4 靴过（" not in t_in or "点一下（只验窗不丢） BROWSER、点一下（只验窗不丢） SETTINGS、敲字 TERMINAL" not in t_in or "靴跳过" in t_in:
            raise SmokeError(f"输入档汇总文案异常：{t_in}")
        inp_skip = [dict(r, skipped="镜像没有 launcher: route on（输入不归应用）——输入档无从测起") for r in inp]
        s_skip = dict(s_in, passed=1, skipped=3, results=[good_boots[0]] + inp_skip)
        t_skip = summarize(s_skip)
        if "输入档跳过 3 靴（镜像没有 launcher: route on，没测）" not in t_skip or "PASS：1/4 靴过、3 靴跳过（" not in t_skip:
            raise SmokeError(f"输入档跳过汇总文案异常（跳过的不算过）：{t_skip}")
        if "PASS：4/4" in t_skip:
            raise SmokeError("整档跳过不许写成 4/4 过")
        red_in = dict(inp[2], ok=False, fail_tag="A9 input", fail="A9 input：第 3 段（最快节奏）敲 'echo abcdefghijklmnopqrstuvwxyzabcd\\n' 后：输出行墨迹宽 110 < 425（期望 472 × 0.9）——丢了键")
        s_red = dict(s_in, ok=False, passed=3, results=[good_boots[0]] + inp[:2] + [red_in])
        t_red = summarize(s_red)
        if "第 4 靴 [TERMINAL] 输入档 A9 input" not in t_red or "FAIL：3/4" not in t_red:
            raise SmokeError(f"输入档有红汇总文案异常：{t_red}")
        if input_plan(SimpleNamespace(input=False)) != [] or input_plan(SimpleNamespace(input=True, display="800x600@60")) != list(INPUT_APPS):
            raise SmokeError("--input 档的靴数展开异常")
        ok("汇总文案（全过 PASS、有红列出第几靴哪个应用哪一条；输入档各靴动作、整档跳过写成「x 靴过、y 靴跳过」、输入档的红都写明）")

        # 10) PNG 转换（留存证据用）。
        if not ppm_to_png(p, tmp / "a.png") or not (tmp / "a.png").read_bytes().startswith(b"\x89PNG"):
            raise SmokeError("PPM 转 PNG 失败")
        if ppm_to_png(tmp / "bad.ppm", tmp / "bad.png"):
            raise SmokeError("非 PPM 也转出了 PNG")
        ok("PPM 转 PNG")

        # 11) run 目录复用：上一趟的 summary.json、某靴的 result.json 或 serial.log 在就点名拒；只有草稿件不算。
        pa = tmp / "prior"
        (pa / "boot-3").mkdir(parents=True)
        (pa / "boot-3" / "data.img").write_bytes(b"scratch")
        if prior_artifacts(pa) != []:
            raise SmokeError("只有草稿 data.img 不该算上一趟的产物")
        (pa / "boot-3" / "serial.log").write_text("LAUNCH ok\n")
        if prior_artifacts(pa) != [pa / "boot-3" / "serial.log"]:
            raise SmokeError(f"serial.log 在就该点名：{prior_artifacts(pa)}")
        (pa / "boot-1").mkdir()
        (pa / "boot-1" / "result.json").write_text("{}")
        if prior_artifacts(pa) != [pa / "boot-1" / "result.json", pa / "boot-3" / "serial.log"]:
            raise SmokeError(f"result.json 也该点名、按靴序：{prior_artifacts(pa)}")
        (pa / "summary.json").write_text("{}")
        if prior_artifacts(pa)[0] != pa / "summary.json" or len(prior_artifacts(pa)) != 3:
            raise SmokeError("summary.json 该排第一")
        if prior_artifacts(tmp / "no-such-dir") != []:
            raise SmokeError("不存在的目录没有产物")
        # 原子写：写完没有 .tmp 残留、内容读回一致；rename 被打断时旧件原样。
        write_json_atomic(pa / "summary.json", {"ok": True, "x": 1})
        if (pa / "summary.json.tmp").exists() or json.loads((pa / "summary.json").read_text()) != {"ok": True, "x": 1}:
            raise SmokeError("原子写 JSON 异常")
        real_replace = os.replace
        os.replace = lambda a, b: (_ for _ in ()).throw(OSError("剧本：rename 被打断"))  # type: ignore[assignment]
        try:
            try:
                write_json_atomic(pa / "summary.json", {"ok": False, "x": 2})
                raise SmokeError("rename 被打断却没抛")
            except OSError:
                pass
        finally:
            os.replace = real_replace  # type: ignore[assignment]
        if json.loads((pa / "summary.json").read_text()) != {"ok": True, "x": 1}:
            raise SmokeError("rename 被打断后旧 summary.json 该原样")
        (pa / "summary.json.tmp").unlink(missing_ok=True)
        ok("run 目录复用（summary、result、serial 点名；草稿盘不算；JSON 原子写、打断不毁旧件）")

        # 12) 判据常量登记表：阈值与帽是任务书定的契约值，改值必改这里与规则 07—— tripwire。
        want_const = {
            "PIX_THR": 16, "OPEN_MIN": 0.30, "HOLD_MAX": 0.02, "BOOT_CAP": {"hvf": 120.0, "tcg": 300.0},
            "SETTLE_S": 5.0, "OPEN_CAP_S": 10.0, "APP_SETTLE_S": 1.5, "HOLD_S": 65.0, "BACK_CAP_S": 3.0, "BACK_MAX_TAPS": 3,
            "TAP_GAP_S": 1.0, "TAP_SETTLE_S": 2.0, "RETAP_SETTLE_S": 1.0, "REOPEN_SETTLE_S": 1.0,
            "GUARD_STEP_S": 1.0, "BASE_RETRY_S": 3.0, "STRICT_APP": "BROWSER", "APP_ORDER": APP_ORDER,
            "CLICK_GAP_S": 0.05, "INPUT_STABLE_PX": 150, "INPUT_STABLE_CAP_S": 5.0, "SETTLE_POLL_S": 0.25, "SHOT_POLL_S": 0.2, "INPUT_SETTLE_S": 3.0, "KEY_GAP_S": 0.06,
            "INPUT_APPS": ("BROWSER", "SETTINGS", "TERMINAL"), "INPUT_KEYS": {"TERMINAL": "echo hi\n"},
            # 敲字档：三段的字与节奏、最快节奏的键间隔、宽度下限的三个量（前缀格数、缺省段的比例、最快段容许的格数）、分行与起头对拍的四个量
            # （改值要同步头注与规则 07）。
            "INPUT_FAST": "echo abcdefghijklmnopqrstuvwxyzabcd\n", "FAST_GAP_S": 0.0,
            "PREFIX_CELLS": 10, "TYPE_CAL_RATIO": 2.7, "TYPE_DROP_CELLS": 2.5,
            "INPUT_SEGS": (
                ("echo hi\n", 0.06, "缺省节奏", "first"),
                ("echo abcdefghijklmnopqrstuvwxyzabcd\n", 0.06, "缺省节奏", "calibrate"),
                ("echo abcdefghijklmnopqrstuvwxyzabcd\n", 0.0, "最快节奏", "fast"),
            ),
            "INK_THR": 40, "ROW_MERGE_GAP": 4, "ROW_THIN_H": 4, "HEAD_W": 24, "HEAD_H": 24,
            "WEDGE_MIN_S": 60, "RED_DIRNAME": "gui-prod-smoke-red",
            "RE_ROUTE": re.compile(r"(?<![A-Za-z_])launcher: route on(?![A-Za-z])"),
            "NAMED_SHOTS": ("base", "app", "hold", "retap", "taps", "desk", "app2", "input", "input1", "input2", "input3"),
            # 合并树的常态行是门与启动器、wmd、svcmgr、图形应用之间的约定：增删改都要同步这里与规则 07。
            "KNOWN_LINES": (
                "launcher: submit busy（present 单飞让位重试）",
                "launcher: submit busy: frame dropped",
                "launcher: feeders full, oldest evicted",
                "gui-wmd: 让位放行 ch=524304 wait_ms=0",
                "gui-wmd: 让位弃置 ch=196619（通道已摘）",
                "eco: launcher restart",
                "app SETTINGS: settings: vector font ok bytes=1668756",
                "app MMS: mms: vector font ok bytes=1668756",
            ),
            "RE_RESTART_CAP": re.compile(r"(?<![A-Za-z_])eco: launcher restart cap exhausted(?![A-Za-z])"),
        }
        for k, v in want_const.items():
            if globals()[k] != v:
                raise SmokeError(f"判据常量 {k} 现值 {globals()[k]!r} ≠ 登记值 {v!r}：改阈值要同步改自检与规则 07")
        # 批间隔的语义上限（绝对量，不随常量缩放）：客机量到的按住时长 ≈ 一个批间隔加往返，berry-ui 把超过 450 毫秒的
        # 按住判成长按不出 Click。登记表钉得住值，钉不住「改值并同步登记表」的改动（突变 M70b 的形：常量 0.3 加登记表 0.3）——
        # 那种改动只由这一条咬住：不到长按阈的一半。QMP 腿强制走重量分支的慢睡量按常量缩放，不再是第二道隐含上限
        # （原先硬编码 0.45 秒时常量 ≥ 0.0675 就在那一条上先红，上限之内的 0.2 也红——两条互相矛盾）。
        if not (0 < CLICK_GAP_S <= 0.2):
            raise SmokeError(f"CLICK_GAP_S 现值 {CLICK_GAP_S} 逼近 berry-ui 的 450 毫秒长按阈（按住时长 ≈ 一个批间隔）：须 ≤ 0.2")
        # 起头窗口宽的语义边界（绝对量，不随常量缩放）：竖屏格宽 16、横屏约 8——窗口要盖住提示符的前两三个字、盖不到第四格
        # （bsh> 与 bsh: 只差第四格，盖到第四格报错行就认不出来）。登记表钉得住值、钉不住「改值并同步登记表」的改动，
        # 所以另钉一道：不到竖屏两格（32 像素），也不短于横屏两个字（16 像素）。最快节奏的键间隔必须是零——它是这一段的定义。
        if not (16 <= HEAD_W < 32):
            raise SmokeError(f"HEAD_W 现值 {HEAD_W} 越界（须 16 ≤ HEAD_W < 32：盖住 bsh 的前两三个字、盖不到第四格）")
        if FAST_GAP_S != 0.0:
            raise SmokeError(f"最快节奏的键间隔 FAST_GAP_S 现值 {FAST_GAP_S!r}：这一段的定义就是键与键之间不睡，须为 0")
        ok("判据常量登记表（阈值、帽、严格应用、输入档与红靴证据的约定、敲字档的三段与四个量、合并树的六条常态行与重启帽用尽行、批间隔的语义上限 0.2、起头窗口宽的语义边界；改值必改自检）")

        # 13) 敲字档判语（纯函数，零虚机）：合成终端帧上的正负样本。合成点阵与真终端的行带几何同形（P/lanes4/typing/ev2 的真截屏上
        #     量得：字带 20 到 22 行高、行距 32、光标是字底之下 2 行的一条 2 行带、行间空 10 行；横屏字号约为竖屏一半）：这里格 8 宽
        #     （竖屏真格 16 的一半，正好是横屏的格宽——起头窗口 24 像素要盖住三个字）、行距 32、字高 20 行，格内墨点按字符码
        #     确定性铺（同一字符同一点阵，首墨列固定在格内第 1 列、末墨列在第 6 列），空格不画。
        TW, TH = 544, 960
        TZ = text_zone_rect(TW, TH, 59, 68)
        if TZ != (0, 59, 544, 416) or text_zone_rect(1088, 1920, 117, 135) != (0, 117, 1088, 834) or text_zone_rect(800, 600, 44, 44) != (0, 44, 800, 256):
            raise SmokeError(f"数文字行的矩形（应用有效区上半）算错：{TZ} {text_zone_rect(1088, 1920, 117, 135)} {text_zone_rect(800, 600, 44, 44)}")
        TCW, TPITCH, TGLYPH, TROW0 = 8, 32, 20, 59 + 32   # 格宽、行距、字高、第一行字顶（应用有效区顶之下一格，真终端 149 = 117 + 32）
        P_ = "bsh> "
        FAST_ARG = INPUT_FAST[len("echo "):-1]
        if len(FAST_ARG) != 30 or not FAST_ARG.isalpha() or not FAST_ARG.islower() or FAST_ARG[0] in "bs":
            raise SmokeError(f"长串的参数该是三十个不以 b、s 起头的小写字母：{FAST_ARG!r}")
        TWHITE, TGREEN = (216, 230, 218), (94, 232, 122)   # 真终端的字色：命令与输出 224 亮度、提示符与光标 178

        def _tchar(img, x0, y0, ch, rgb):
            """画一个合成字：格内第 1 列一根竖干（行 2 到 19），第 2 到 6 列按字符码确定性铺点。"""
            k = ord(ch)
            for r in range(2, TGLYPH):
                _paint(img, (x0 + 1, y0 + r, 1, 1), rgb)
            for r in range(TGLYPH):
                for col in range(2, TCW - 1):
                    if ((k * 2654435761 + r * 7919 + col * 104729) >> ((r + col) % 11)) & 1:
                        _paint(img, (x0 + col, y0 + r, 1, 1), rgb)

        def term(*rows):
            """合成一帧终端：rows 是自上而下的 (文字, 角色)；角色 cmd 与 out 白字、prm 绿字带光标（提示行，光标在文字之后的
            那一格）、edit 绿字带光标跟在文字后面（回车没到时的命令行）。字自 x 32 起一格一格排。"""
            img = _mk_img(TW, TH, (0, 0, 0))
            for i, (text, role) in enumerate(rows):
                y0 = TROW0 + i * TPITCH
                rgb = TGREEN if role in ("prm", "edit") else TWHITE
                for c, ch in enumerate(text):
                    _tchar(img, 32 + c * TCW, y0, ch, rgb)
                if role in ("prm", "edit"):
                    _paint(img, (32 + len(text) * TCW + 1, y0 + TGLYPH + 2, TCW - 2, 2), TGREEN)
            return img

        def term_hist(*pairs, last=None):
            """按 (命令, 输出) 对画一屏：每对两行白字，末尾一个带光标的提示行；last 给了就换成那一行。"""
            rows = []
            for cmd, out in pairs:
                rows += [(cmd, "cmd"), (out, "out")]
            rows.append(last or (P_, "prm"))
            return term(*rows)

        def extent(n_cells: int) -> int:
            """合成字 n 格的墨迹宽度（首墨列在格内第 1 列、末墨列在第 6 列）：(n − 1) × 8 + 6。"""
            return (n_cells - 1) * TCW + (TCW - 2)

        # Compact terminal: a long command and its echo both have descenders.
        # Exercise the actual three-row verdict, including a detached cursor.
        compact = _mk_img(800, 600)
        zone = (0, 40, 800, 246)
        _paint(compact, (16, 91, 30, 10), TGREEN)
        _paint(compact, (56, 102, 7, 1), TGREEN)
        after = _mk_img(800, 600)
        _paint(after, (16, 91, 318, 10), TWHITE)
        _paint(after, (90, 101, 2, 2), TWHITE)
        _paint(after, (18, 107, 238, 12), TWHITE)
        _paint(after, (19, 107, 1, 8), (0, 0, 0))
        _paint(after, (16, 123, 30, 10), TGREEN)
        _paint(after, (56, 134, 7, 1), TGREEN)
        got = typing_verdict(compact, after, zone, "A9 input：compact")
        if got["rows_after"] != 3 or got["out_extent"] != 238:
            raise SmokeError(f"compact terminal rows: {got}")

        idle = term((P_, "prm"))
        s_hi = term_hist(("bsh> echo hi", "hi"))
        v = typing_verdict(idle, s_hi, TZ, "A9 input：x")
        if (v["rows_before"], v["rows_after"], len(v["tail_rows"]), v["out_extent"], v["prompt_extent"]) != (1, 3, 3, extent(2), extent(6)) \
                or not v["cmd_head_eq_prompt"] or v["out_head_eq_prompt"] or v["prompt_y"] != TROW0:
            raise SmokeError(f"敲 echo hi 的三行判语读数异常：{v}")
        # 光标并进提示行：不并的话参考帧数出两行、敲后提示行起四行；光标带 2 行高、离字底 2 行。
        r_idle = text_rows(idle, TZ)
        if r_idle != [(TROW0, TROW0 + TGLYPH + 3, 33, 32 + 5 * TCW + TCW - 2)]:
            raise SmokeError(f"带光标的提示行该并成一行：{r_idle}")
        if text_rows(term(("bsh> echo hi", "cmd")), TZ) != [(TROW0, TROW0 + TGLYPH - 1, 33, 32 + len("bsh> echo hi") * TCW - 2)]:
            raise SmokeError(f"不带光标的命令行的行带不对：{text_rows(term(('bsh> echo hi', 'cmd')), TZ)}")
        expect_error("回车没到只有命令行", lambda: typing_verdict(idle, term(("bsh> echo hi", "edit")), TZ, "A9 input：x"), "文字行 1 行，应恰 3 行")
        expect_error("输出行是报错行", lambda: typing_verdict(idle, term(("bsh> echohi", "cmd"), ("bsh: echohi: not found", "out"), (P_, "prm")), TZ, "A9 input：x"),
                     "以提示符 bsh 起头——是 `bsh: …: not found` 的报错行")
        expect_error("参考帧没有文字行", lambda: typing_verdict(_mk_img(TW, TH), s_hi, TZ, "A9 input：x"), "没有文字行")
        expect_error("输出两行多出一行", lambda: typing_verdict(idle, term(("bsh> echo a b", "cmd"), ("a", "out"), ("b", "out"), (P_, "prm")), TZ, "A9 input：x"),
                     "文字行 4 行，应恰 3 行")
        far = (TW, TH, bytearray(s_hi[2]))
        _paint(far, (33, TROW0 + 2 * TPITCH + TGLYPH + 3 + 10, 40, 2), TWHITE)   # 提示行的光标带底下再空 10 行的一条 2 行带
        expect_error("提示行底下离得远的薄带是第四行", lambda: typing_verdict(idle, far, TZ, "A9 input：x"), "文字行 4 行，应恰 3 行")
        # 离得近的薄带（光标再画一笔、下伸部的碎片）并进上一行，还是三行。
        near = (TW, TH, bytearray(s_hi[2]))
        _paint(near, (33, TROW0 + 2 * TPITCH + TGLYPH + 3 + 1 + 5, 40, 2), TWHITE)
        if len(typing_verdict(idle, near, TZ, "A9 input：x")["tail_rows"]) != 3:
            raise SmokeError("离提示行近的薄带该并进去、还是三行")
        # 命令行起头与提示符不同（提示行没原地变、别处的行凑数）：上面的行原地变了不算，提示行起的第一行不以 bsh 起头才算。
        expect_error("命令行不以提示符起头", lambda: typing_verdict(idle, term(("hi", "out"), ("hi", "out"), (P_, "prm")), TZ, "A9 input：x"), "起头与新提示行")
        # 抗锯齿 + 字色不同时的起头比较（矢量终端）：同一字形在白字（亮度 224）与绿字（亮度 178）下带 22% 覆盖的
        # 边缘像素——固定阈值（40）会把白字边缘算墨、绿字边缘不算墨而误判；按行峰值归一化后同形同判。22% 覆盖
        # 恰落在两色的固定阈值两侧：白 224×0.22≈49 > 40 ≥ 178×0.22≈39。
        aa = _mk_img(TW, TH, (0, 0, 0))
        _paint(aa, (34, 160, 10, 14), TWHITE)
        _paint(aa, (45, 160, 1, 14), (48, 51, 48))    # 白字 22% 覆盖的抗锯齿边
        _paint(aa, (34, 192, 10, 14), TGREEN)
        _paint(aa, (45, 192, 1, 14), (21, 51, 27))    # 绿字 22% 覆盖的抗锯齿边
        hd_w = row_head(aa, (160, 173, 34, 55), 14)
        hd_g = row_head(aa, (192, 205, 34, 55), 14)
        if hd_w != hd_g:
            raise SmokeError("抗锯齿下同形不同字色的行起头该一致（按行峰值归一化）")
        if hd_w == bytes(14 * 4):
            raise SmokeError("抗锯齿自检的起头不该是全空")
        ref2 = term_hist(("bsh> echo a", "a"))
        v = typing_verdict(ref2, term_hist(("bsh> echo X", "a"), ("bsh> echo hi", "hi")), TZ, "A9 input：x")
        if len(v["tail_rows"]) != 3 or v["prompt_y"] != TROW0 + 2 * TPITCH or v["rows_before"] != 3 or v["rows_after"] != 5:
            raise SmokeError(f"第二段：提示行起三行、上面的行变了不影响：{v}")
        expect_error("截屏尺寸变了", lambda: typing_verdict(idle, _mk_img(50, 31), TZ, "A9 input：x"), "尺寸变了")
        # 墨迹宽度的下限从格宽推、不从比例推（纯函数 width_floors / require_cal_width / require_fast_width）：格宽 = `bsh> echo `
        # 十格的前缀墨迹宽 / PREFIX_CELLS，前缀 = 命令行墨迹宽 − 输出行墨迹宽（显示无关的量）。合成点阵格 8 宽（同横屏真格）：
        # 三十格输出宽 238、命令行宽 318 → 前缀 80、格宽 8、缺省段下限 216、最快段下限 218；丢两个字母过、丢三个红。
        # 真几何钉一道（实机靴读数：竖屏输出 474 / 命令行 634，横屏 237 / 317）：前缀 160 / 80、格宽 16 / 8、下限 432 / 434 与
        # 216 / 217；竖屏丢两个 442 过、丢三个 426 红（末尾丢 424、中间丢 426 都红），横屏 221 过、213 红——换字换字体时这一道先红。
        exp = extent(30)
        s_cal = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG, FAST_ARG))
        s_fast = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG, FAST_ARG), ("bsh> echo " + FAST_ARG, FAST_ARG))
        v = typing_verdict(s_hi, s_cal, TZ, "A9 input：x")
        if v["out_extent"] != exp or v["cmd_extent"] != extent(5 + 5 + 30):
            raise SmokeError(f"缺省节奏长串的输出行宽该是 {exp}：{v}")
        f = width_floors(v)
        if (f["prefix"], f["cell_w"], f["cal_floor"], f["fast_floor"]) != (80, 8.0, 216.0, 218.0):
            raise SmokeError(f"合成几何的宽度下限算错：{f}")
        if width_floors(v) != require_cal_width(v, "A9 input：x"):
            raise SmokeError("require_cal_width 该返回 width_floors 的读数")
        for real, want in (((474, 634), (160, 16.0, 432.0, 434.0)), ((237, 317), (80, 8.0, 216.0, 217.0)), ((20, 180), (160, 16.0, 432.0, -20.0))):
            fr = width_floors({"out_extent": real[0], "cmd_extent": real[1]})
            if (fr["prefix"], fr["cell_w"], fr["cal_floor"], fr["fast_floor"]) != want:
                raise SmokeError(f"真几何 {real} 的宽度下限该是 {want}：{fr}")
        # 真几何的丢键算术：竖屏 442 过、426 与 424 红；横屏 221 过、213 红（两头都钉）。
        for cell, full, two_d, three_d, cal_floor, fast_floor in ((16, 474, 442, 426, 432.0, 434.0), (8, 237, 221, 213, 216.0, 217.0)):
            for got in (full, two_d):
                if not (got >= cal_floor and got >= fast_floor):
                    raise SmokeError(f"格宽 {cell}：输出宽 {got} 该过（下限 {cal_floor} / {fast_floor}）")
            for got in (three_d, three_d - 2):
                if got >= cal_floor or got >= fast_floor:
                    raise SmokeError(f"格宽 {cell}：输出宽 {got} 该红（下限 {cal_floor} / {fast_floor}）")
        # 缺省节奏长串段（定期望）自己也有下限：满宽过、丢两个过、丢三个红（期望不可信）；复核者的形——两段各丢十个字母——段 2 就红。
        two = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG[:-2], FAST_ARG[:-2]))
        v_two = typing_verdict(s_hi, two, TZ, "A9 input：x")
        require_cal_width(v_two, "A9 input：x")
        three = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG[:-3], FAST_ARG[:-3]))
        v_three = typing_verdict(s_hi, three, TZ, "A9 input：x")
        expect_error("缺省段丢三个字母期望不可信", lambda: require_cal_width(v_three, "A9 input：x"),
                     f"输出行墨迹宽 {extent(27)} < 216（前缀 `bsh> echo ` 墨迹宽 80 × 2.7）——缺省节奏就丢了三个以上字母，期望不可信")
        ten = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG[:-10], FAST_ARG[:-10]))
        expect_error("缺省段丢十个字母（复核者的形）", lambda: require_cal_width(typing_verdict(s_hi, ten, TZ, "A9 input：x"), "A9 input：x"), "期望不可信")
        # 最快节奏段对期望：命令行与缺省段等宽（零容忍——丢一个字母、重一个字母都红）且输出行不短于期望减 2.5 格。
        v_fast = typing_verdict(s_cal, s_fast, TZ, "A9 input：x")
        require_fast_width(v_fast, v, f, "A9 input：x")
        two_fast = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG, FAST_ARG), ("bsh> echo " + FAST_ARG[:-2], FAST_ARG[:-2]))
        expect_error("最快段丢两个字母也红（命令行等宽零容忍）", lambda: require_fast_width(typing_verdict(s_cal, two_fast, TZ, "A9 input：x"), v, f, "A9 input：x"),
                     f"命令行墨迹宽 {extent(38)} ≠ 缺省节奏同串的 {extent(40)}")
        one_fast = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG, FAST_ARG), ("bsh> echo " + FAST_ARG[1:], FAST_ARG[1:]))
        expect_error("最快段命令行丢一个字母", lambda: require_fast_width(typing_verdict(s_cal, one_fast, TZ, "A9 input：x"), v, f, "A9 input：x"),
                     f"命令行墨迹宽 {extent(39)} ≠ 缺省节奏同串的 {extent(40)}——最快节奏下命令行丢了或重了字母（零容忍）")
        dup_fast = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG, FAST_ARG), ("bsh> echo " + FAST_ARG + "a", FAST_ARG + "a"))
        expect_error("最快段命令行重一个字母", lambda: require_fast_width(typing_verdict(s_cal, dup_fast, TZ, "A9 input：x"), v, f, "A9 input：x"), "零容忍")
        short_out = (TW, TH, bytearray(s_fast[2]))
        _paint(short_out, (32 + 22 * TCW, TROW0 + 5 * TPITCH, 8 * TCW, TGLYPH), (0, 0, 0))   # 第三段输出行末尾 8 格抹掉、命令行不动
        v_short = typing_verdict(s_cal, short_out, TZ, "A9 input：x")
        if v_short["cmd_extent"] != extent(40) or v_short["out_extent"] != extent(22):
            raise SmokeError(f"输出行单独抹短的样本没造对：{v_short}")
        expect_error("最快段输出行比期望短两个半格以上", lambda: require_fast_width(v_short, v, f, "A9 input：x"),
                     f"输出行墨迹宽 {extent(22)} < 218（期望 238 − 2.5 × 格宽 8）——丢了键")
        # 行数不对的文案按形状分开，不说成因。
        for n_tail, needle in ((1, "参考帧末行不是提示行"), (2, "输出行没出或新提示行没出"), (0, "参考帧末行没了"), (5, "多出 2 行")):
            if needle not in tail_shape_note(n_tail):
                raise SmokeError(f"行数 {n_tail} 的文案该含 {needle!r}：{tail_shape_note(n_tail)}")
        # 集成头那一种：空格与 echo 的字母丢光、只剩几个字母——输出行是报错行，宽还可能不短，由起头对拍咬住。
        int04 = term_hist(("bsh> echo hi", "hi"), ("bsh> ecqrsxyz", "bsh: ecqrsxyz: not found"))
        expect_error("报错行（集成头的形）", lambda: typing_verdict(s_hi, int04, TZ, "A9 input：x"), "报错行")
        # typing_verdict 的 min_extent 只是通用的输出行下限（文案不带比例）；不带就不判宽。
        expect_error("通用下限", lambda: typing_verdict(s_hi, s_cal, TZ, "A9 input：x", exp + 1, exp), f"输出行墨迹宽 {exp} < {exp + 1}（期望 {exp}）——丢了键")
        typing_verdict(s_hi, s_cal, TZ, "A9 input：x", exp, exp)
        # 断言号：what 的冒号前（带段号的 what 也一样）；出错前量到的读数挂在异常上。
        try:
            typing_verdict(idle, term(("bsh> echo hi", "edit")), TZ, "A9 input：第 1 段（缺省节奏）敲 'echo hi\\n' 后")
        except SmokeError as e:
            if e.tag != "A9 input" or "第 1 段（缺省节奏）" not in str(e) or "回车没到" not in str(e) or e.read["tail_rows"] != [[TROW0, TROW0 + TGLYPH + 3, 33, 32 + len("bsh> echo hi") * TCW + TCW - 2]]:  # type: ignore[attr-defined]
                raise SmokeError(f"敲字档判语的断言号、文案或挂在异常上的读数异常：{e.tag!r} {e}") from e
        else:
            raise SmokeError("回车没到的样本没抛")
        try:
            require_cal_width(v_three, "A9 input：第 2 段（缺省节奏）敲 'x' 后")
        except SmokeError as e:
            if e.tag != "A9 input":
                raise SmokeError(f"宽度判语的断言号异常：{e.tag!r}")
        else:
            raise SmokeError("缺省段丢三个字母没抛")
        ok("敲字档判语（分行：带光标的提示行并成一行、命令行带对、离得近的薄带并进去、离得远的薄带算第四行；三行：echo hi 三行齐、回车没到只有一行红、输出两行红、命令行不以提示符起头红、上面的行变了不影响、第二段从新提示行起、参考帧没有文字行红、尺寸变了红、文案按形状；起头：报错行以 bsh 起头红（集成头的形也红）；墨迹宽从格宽推：合成 80/8/216/218 与真几何 160/16/432/434、80/8/216/217 钉住，竖屏 442 过 426 红、横屏 221 过 213 红；缺省段丢两个过、丢三个与丢十个红（期望不可信）；最快段命令行丢一个、丢两个或重一个红、输出行单独抹短路）")

        # 14) 流程腿：真 run_one_boot / run_input_boot / run_gate（A1 到 A9 的判语、poll_ratio、LogWatcher、
        #     guard）对假靴，串口与截屏按剧本喂。红样本见下面各条（每条红在该红的断言号）。
        FW, FH = 40, 30
        fb = band_rect(FW, FH)
        desk = _mk_img(FW, FH, (30, 40, 50))
        for ix in range(2, FW - 2, 6):
            _paint(desk, (ix, 2, 3, 3), (200, 60, 60))
        app = _mk_img(FW, FH, (200, 200, 200))
        half = (FW, FH, bytearray(desk[2]))
        _paint(half, (fb[0], fb[1], (fb[2] * 1) // 5, fb[3]), (200, 200, 200))  # 两成面积：越过不了 0.3
        anim = (FW, FH, bytearray(app[2]))
        _paint(anim, (fb[0] + 2, fb[1] + 2, 8, 4), (10, 10, 10))                   # 画面在动：对上一张 > 0.02
        anim2 = (FW, FH, bytearray(app[2]))
        _paint(anim2, (fb[0] + 4, fb[1] + 4, 8, 4), (10, 10, 10))
        covered = (FW, FH, bytearray(desk[2]))
        _paint(covered, (0, 0, 2, 2), (31, 41, 51))                                # 桌面回来了，只有时钟变了
        blip = _mk_img(64, 48, (0, 0, 0))                                           # 与基线异尺寸的残帧
        if changed_ratio(desk, half, fb) >= 0.3 or changed_ratio(desk, app, fb) < 0.3:
            raise SmokeError("剧本图对不上：half 应 < 0.3、app 应 ≥ 0.3")
        if changed_ratio(app, anim, fb) <= 0.02 or changed_ratio(desk, anim, fb) < 0.3:
            raise SmokeError("剧本图对不上：anim 对 app 应 > 0.02、对 desk 应 ≥ 0.3")
        if changed_ratio(desk, covered, fb) > 0.02:
            raise SmokeError("剧本图对不上：covered 对 desk 应 ≤ 0.02")
        # 敲字档的流程腿用半尺寸的假显示（544×960，状态栏 59、导航带 68，每张帧小四倍），省得自检被 6 MB 一张的假帧拖到半分钟；
        # 终端帧由 13) 的合成点阵画：idle 只有一个带光标的提示行（出窗后的参考帧），s_hi、s_cal、s_fast 是三段各自敲完的屏。
        BW, BH = TW, TH
        BIG_DISPLAY = "544x960@60"
        big_desk = _mk_img(BW, BH, (30, 40, 50))
        big_app = idle
        s_cal = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG, FAST_ARG))
        s_fast = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG, FAST_ARG), ("bsh> echo " + FAST_ARG, FAST_ARG))
        s_fast_5dropped = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG, FAST_ARG), ("bsh> echo " + FAST_ARG[:-5], FAST_ARG[:-5]))
        s_fast_enter_dropped = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG, FAST_ARG), last=("bsh> echo " + FAST_ARG, "edit"))
        s_hi_error = term(("bsh> echohi", "cmd"), ("bsh: echohi: not found", "out"), (P_, "prm"))

        def script(app_id, before=None, route=False, **shots):
            base_shots = {"base": desk, "app-1": half, "app-2": app, "app": app, "hold": app,
                          "retap": app, "taps": app, "desk": desk, "app2": app, "input": app, "settle": app}
            base_shots.update(shots)
            if "desk" in shots:
                # 第一下返回之后还在应用里的剧本：之后各下（desk2、desk3）缺省跟着 desk，除非剧本另给。
                base_shots.setdefault("desk2", shots["desk"])
                base_shots.setdefault("desk3", shots["desk"])
            return {
                "start": ("launcher: route on\n" if route else "") + f"BerryOS boot 0.2.0 (v0 test)\nAPP ok n=10\nLAUNCH ok\n"
                         + (f"app {app_id}: {app_id.lower()}: vector font ok bytes=1668756\n" if app_id in VECTOR_APPS else "")
                         + f"eco: app {app_id} it 0",
                "before": dict({"app-1": "3\n", "desk-1": f"eco: app {app_id} it 03\n"}, **(before or {})),
                "shots": base_shots,
            }

        def script_big(app_id, **shots):
            """敲字档的剧本：基线桌面、出窗是只有一个提示行的黑底终端，三段各自敲完的屏按 shots 覆盖（input1、input2、input3）。"""
            base_shots = {"base": big_desk, "app-1": big_desk, "app-2": big_app, "app": big_app, "settle": big_app,
                          "input1": s_hi, "input2": s_cal, "input3": s_fast,
                          "input": big_app, "hold": big_app, "retap": big_app, "taps": big_app, "desk": big_desk, "app2": big_app,
                          "prompt": _mk_img(BW, BH)}  # 等提示行的那串帧缺省是黑屏（绿剧本里等稳那帧已带提示行，不会来问）
            base_shots.update(shots)
            return script(app_id, route=True, **base_shots)

        TEST_DISPLAY = "40x30@60"

        def fargs_of(keep_log, aged=0.0, extra=None):
            ns = SimpleNamespace(display=TEST_DISPLAY, accel="hvf", image=Path("/i.img"), keep_log=keep_log,
                                 tmp_dir=str(tmp), qemu="q", code="c", aged_minutes=aged,
                                 red_dir=str(tmp / "red"), red_stamp="T")
            for k, v in (extra or {}).items():
                setattr(ns, k, v)
            return ns

        def flow(label, app_id, sc, want_ok, want_tag=None, needle="", real_base=False, keep_log=True,
                 aged=0.0, tier="main", boot=None, display=None):
            fargs = fargs_of(keep_log, aged, {"display": display} if display else None)
            fargs.red_stamp = f"T{label}"
            fargs.red_dir = str(tmp / f"red-{label}")
            cls = boot or (FakeBoot if not real_base else RealBaseBoot)
            rd = tmp / f"flow-{label}"
            rd.mkdir()
            made: list = []

            def mk(i, a, r):
                b = cls(i, a, r, sc)
                made.append(b)
                return b

            fn = run_input_boot if tier == "input" else run_one_boot
            res = fn(1, app_id, fargs, rd, 1, boot_cls=mk)
            flow.last_boot = made[0] if made else None  # 假靴实例：核对它真点了哪里
            if res["ok"] != want_ok:
                raise SmokeError(f"流程腿 {label}：应 {'过' if want_ok else '红'}，得了 ok={res['ok']} {res.get('fail')}")
            if not want_ok and (res.get("fail_tag") != want_tag or (needle and needle not in res.get("fail", ""))):
                raise SmokeError(f"流程腿 {label}：红在 {res.get('fail_tag')}（要 {want_tag}）：{res.get('fail')}")
            if keep_log or not res["ok"]:
                if not (rd / "boot-1" / "result.json").is_file():
                    raise SmokeError(f"流程腿 {label}：起过虚机的靴该落 result.json")
            return res

        saved_const = {k: globals()[k] for k in (
            "SETTLE_S", "OPEN_CAP_S", "APP_SETTLE_S", "HOLD_S", "BACK_CAP_S", "TAP_GAP_S", "TAP_SETTLE_S",
            "RETAP_SETTLE_S", "REOPEN_SETTLE_S", "GUARD_STEP_S", "BOOT_CAP", "POLL_S", "BASE_RETRY_S",
            "INPUT_SETTLE_S", "KEY_GAP_S", "SETTLE_POLL_S", "SHOT_POLL_S", "INPUT_STABLE_CAP_S",
        )}
        real_log, real_boot, real_warn, real_input_apps = log, Boot, warn, INPUT_APPS
        DISPLAYS[TEST_DISPLAY] = {"w": FW, "h": FH, "back": (FW // 2, FH - 2), "sb_h": 3, "nav_h": 2,
                                 "apps": {"BROWSER": (2, 2), "CAMERA": (4, 2), "FILES": (6, 2),
                                          "SETTINGS": (8, 2), "TERMINAL": (10, 2)}}
        DISPLAYS[BIG_DISPLAY] = {"w": BW, "h": BH, "back": (BW // 2, BH - 12), "sb_h": 59, "nav_h": 68,
                                 "apps": {"TERMINAL": (465, 839)}}
        globals().update(SETTLE_S=0.01, OPEN_CAP_S=0.5, APP_SETTLE_S=0.01, HOLD_S=0.05, BACK_CAP_S=0.5,
                         TAP_GAP_S=0.01, TAP_SETTLE_S=0.01, RETAP_SETTLE_S=0.01, REOPEN_SETTLE_S=0.01,
                         GUARD_STEP_S=0.02, BOOT_CAP={"hvf": 0.3, "tcg": 0.3}, POLL_S=0.02, BASE_RETRY_S=0.1,
                         INPUT_SETTLE_S=0.01, KEY_GAP_S=0.001, SETTLE_POLL_S=0.01, SHOT_POLL_S=0.01, INPUT_STABLE_CAP_S=1.0,
                         log=lambda m: None, warn=lambda m: None)
        reds = []  # (腿名, 断言号)——最后核对每条红各红在各的断言号
        try:
            # —— 输入不归应用的镜像（串口无 route on）：浏览器套「画面不变」 ——
            r = flow("green", "BROWSER", script("BROWSER"), True)
            if r["serial_counts"]["app it"] != 2 or r["route"] is not False:
                raise SmokeError(f"半行 it 0|3 该被 LogWatcher 接住并计 2：{r['serial_counts']}")
            if r["r_hold"] != 0.0 or r["r_retap_vs_hold"] != 0.0 or r["r_taps_vs_retap"] != 0.0 or r["r_back"] != 0.0:
                raise SmokeError(f"绿流程读数异常：{r}")
            # A11 bands：绿流程的三块读数都是 1（应用画面铺满两条带）；还按避让模型建窗的应用画面（只有内容带
            # 变了、两条带还是桌面的）红在 A11 bands，输入档那一路同样红；采样矩形在两档真显示上顶块落在状态栏
            # 带内、两底块落在导航带内且夹在相邻两枚导航键之间（键面与键距取自启动器 desktop.rs：竖屏 96、176，
            # 自左沿 224 起；横屏 44、76，自左沿 258 起——导航键的几何动了要同步这里）；返回键落在中点上的显示表
            # （自检的小假屏）两底块退到中点两侧、不重叠。
            if r["bands"] != {"top": 1.0, "gap_l": 1.0, "gap_r": 1.0}:
                raise SmokeError(f"A11 绿流程读数异常：{r['bands']}")
            for name, keys in (("1080x1920@60", ((224, 320), (496, 592), (768, 864))),
                               ("1920x1080@60", ((640, 736), (912, 1008), (1184, 1280))),
                               ("800x600@60", ((222, 275), (373, 426), (524, 577)))):
                prof = DISPLAYS[name]
                top, g1, g2 = band_probe_rects(prof["w"], prof["h"], prof)
                if not (top[1] == 0 and top[1] + top[3] == prof["sb_h"]):
                    raise SmokeError(f"A11 顶块不在状态栏带内：{name} {top}")
                for g, (right_of, left_of) in ((g1, (keys[0][1], keys[1][0])), (g2, (keys[1][1], keys[2][0]))):
                    if not (right_of < g[0] and g[0] + g[2] < left_of and g[1] == prof["h"] - prof["nav_h"]):
                        raise SmokeError(f"A11 底块碰键或不在导航带内：{name} {g}，键间 {right_of}..{left_of}")
            _t, _a, _b = band_probe_rects(FW, FH, DISPLAYS[TEST_DISPLAY])
            if not (_a[0] + _a[2] <= _b[0] and min(_a[2], _b[2]) >= 1):
                raise SmokeError(f"A11 返回键落在中点上的显示表，底带两块该退到中点两侧：{_a} {_b}")
            legacy = (FW, FH, bytearray(desk[2]))
            _paint(legacy, fb, (200, 200, 200))  # 避让模型的应用画面：只有内容带变了
            if bands_owned(desk, legacy, DISPLAYS[TEST_DISPLAY]) != {"top": 0.0, "gap_l": 0.0, "gap_r": 0.0}:
                raise SmokeError("A11 避让模型的画面三块读数该都是 0")
            flow("legacy-bands", "CAMERA", script("CAMERA", app=legacy, hold=legacy, retap=legacy, taps=legacy, app2=legacy),
                 False, "A11 bands", "两条带")
            flow("input-legacy-bands", "SETTINGS", script("SETTINGS", route=True, app=legacy, input=legacy),
                 False, "A11 bands", "两条带", tier="input")
            ok("A11 bands（绿流程三块读数 1；避让模型的画面主档与输入档各红在 A11 bands；两档真显示的采样矩形避开时钟、状态图标与三枚导航键）")
            r = flow("camera-anim", "CAMERA", script("CAMERA", hold=anim, retap=anim2, taps=anim), True)
            if "r_hold" in r or r["r_hold_vs_base"] < 0.3 or r["r_taps_vs_base"] < 0.3:
                raise SmokeError(f"非浏览器该走「窗还在」且不落画面不变判语：{r}")
            flow("camera-covered-at-hold", "CAMERA", script("CAMERA", hold=covered, retap=covered, taps=covered), False, "A4 hold", "窗还在")
            flow("camera-retap-kills-window", "CAMERA", script("CAMERA", retap=covered, taps=covered), False, "A5 taps", "窗还在")
            flow("no-launch-ok", "BROWSER", {**script("BROWSER"), "start": "BerryOS boot 0.2.0 (v0 test)\nLAUNCH pending\n"}, False, "A1 boot", "没等到 LAUNCH ok")
            # 致命行在 65 秒等待里落地：必须红在 A2（而不是等到整靴末尾、也不是先被 A4 的「窗还在」接走）。
            flow("panic-mid-hold", "BROWSER", script("BROWSER", hold=covered, retap=covered, taps=covered,
                                                     before={"hold": "KERNEL PANIC at kernel/x.rs:1:1:\n"}), False, "A2 fatal", "KERNEL PANIC")
            # 出窗一闪就没（A3 轮询里越过了阈值，稳定帧已是桌面）：红在 A3 的参照判语。
            flow("flash-then-gone", "BROWSER", script("BROWSER", **{"app": desk, "hold": desk, "retap": desk, "taps": desk}), False, "A3 open", "出窗")
            flow("covered-at-hold", "BROWSER", script("BROWSER", hold=covered, retap=covered, taps=covered), False, "A4 hold", "窗还在")
            flow("never-opens", "BROWSER", script("BROWSER", **{"app-1": desk, "app-2": desk, "app": desk}), False, "A3 open", "< 0.3")
            flow("app-crash-after-back", "BROWSER", script("BROWSER", before={"desk-1": "eco: app BROWSER exit code\n"}), False, "A8 serial", "eco 坏行")
            # A10 文字引擎：没有经 svcmgr 转来的「字库装上了」行（转发坏了或没装上）红；别的应用退回点阵、经转发到了串口也红。
            flow("text-no-font-ok", "BROWSER", {**script("BROWSER"), "start": "BerryOS boot 0.2.0 (v0 test)\nAPP ok n=10\nLAUNCH ok\neco: app BROWSER it 0"}, False, "A10 text", "整靴没有这几个应用")
            flow("text-bitmap-fallback", "BROWSER", script("BROWSER", before={"hold": "app MMS: mms: text bitmap fallback n=4\n"}), False, "A10 text", "文字退回点阵")
            flow("retap-kills-window", "BROWSER", script("BROWSER", retap=covered, taps=covered), False, "A5 taps", "再点图标后")
            # 没有路由时点内容带改了浏览器的画面 = 套「不变」红（那是「输入不该到应用」的镜像上的判语）。
            flow("no-route-tap-changes-content", "BROWSER", script("BROWSER", retap=anim, taps=anim2), False, "A5 taps", "再点图标后")
            flow("strict-vs-animation", "BROWSER", script("BROWSER", hold=anim, retap=anim, taps=anim), False, "A4 hold", "对应用画面")
            flow("no-it-line", "FILES", {**script("FILES"), "before": {}}, False, "A8 serial", "没有 eco: app FILES it")
            # 一轮一点两开：再点图标多拉了一个实例（it 第 3 行）红在 A8。
            flow("retap-respawns", "BROWSER", script("BROWSER", before={"retap": "eco: app BROWSER it 04\n"}), False, "A8 serial", "it 行 3 条，应恰 2")
            # —— 输入归应用的镜像（串口有 route on）：浏览器再点图标与连点也判「窗还在」 ——
            r = flow("busy-retry-not-cap", "BROWSER", script("BROWSER", before={"hold": "launcher: submit busy（present 单飞让位重试）\n"}), True)
            flow("launcher-stall", "BROWSER", script("BROWSER", before={"hold": "launcher: submit busy（present 单飞让位重试）: 帽到点\n"}), False, "A2 fatal", "launcher 停摆")
            r = flow("route-green", "BROWSER", script("BROWSER", route=True, retap=anim, taps=anim2), True)
            if r["route"] is not True or "r_retap_vs_hold" in r or r["r_retap_vs_base"] < 0.3 or r["r_taps_vs_base"] < 0.3:
                raise SmokeError(f"有路由时浏览器 A5 该走「窗还在」：{r}")
            if r["r_hold"] != 0.0:
                raise SmokeError(f"A4 的画面不变不随路由变：{r}")
            flow("route-retap-covers", "BROWSER", script("BROWSER", route=True, retap=covered, taps=covered), False, "A5 taps", "再点图标后（窗还在）")
            flow("route-taps-cover", "BROWSER", script("BROWSER", route=True, taps=covered), False, "A5 taps", "连点两下后（窗还在）")
            flow("route-still-strict-at-hold", "BROWSER", script("BROWSER", route=True, hold=anim), False, "A4 hold", "对应用画面")
            # —— 扫描输出残帧：轮询里一张 64x48 跳过继续等、记账；稳定帧异尺寸红在 A4；基线一直不对红在 A1 ——
            r = flow("scanout-blip", "BROWSER", script("BROWSER", **{"app-1": blip}), True)
            if not r.get("off_size_shots") or "app-1:64x48" not in r["off_size_shots"][0]:
                raise SmokeError(f"异尺寸的轮询帧该记账：{r.get('off_size_shots')}")
            flow("scanout-stuck-at-hold", "BROWSER", script("BROWSER", hold=blip), False, "A4 hold", "截屏尺寸变了")
            flow("base-off-size", "BROWSER", script("BROWSER"), False, "A1 boot", "不是显示 40x30 的帧", real_base=True)
            # 返回键后第一张是残帧：跳过它、轮询到真桌面帧才过；占比不许是 -1。
            r = flow("scanout-blip-at-back", "BROWSER", script("BROWSER", **{"desk-1": blip}), True)
            if r["r_back"] != 0.0 or "desk-1:64x48" not in r.get("off_size_shots", []):
                raise SmokeError(f"返回键后的残帧该跳过并记账、r_back 该是真占比：{r}")
            # 返回键后一直是残帧：红在 A6（不是 A7 的文不对题、更不是 -1 假过）。
            flow("scanout-stuck-at-back", "BROWSER", script("BROWSER", desk=blip), False, "A6 back", "截屏尺寸一直不是基线的")
            # 返回键后残帧一张、之后一直是应用画面：红在 A6 的判语，占比是真数不是 -1。
            flow("scanout-blip-then-stays-app", "BROWSER", script("BROWSER", **{"desk-1": blip, "desk": app}), False, "A6 back", "变化占比 1.0000 > 0.02")
            # 重开时同理。
            flow("scanout-stuck-at-reopen", "BROWSER", script("BROWSER", app2=blip), False, "A7 reopen", "截屏尺寸一直不是基线的")
            # 返回键先退应用内的一级（2026-12-05）：第一下之后画面还是应用（二级页退回了根页），第二下才回桌面——过，记两下。
            r = flow("back-pops-then-exits", "BROWSER", script("BROWSER", desk=app, desk2=desk), True)
            if r.get("n_back") != 2 or r["r_back"] != 0.0:
                raise SmokeError(f"返回键第二下才回桌面该过并记 n_back=2：{r}")
            if [t for t in flow.last_boot.taps].count(DISPLAYS[TEST_DISPLAY]["back"]) != 2:
                raise SmokeError(f"返回键该按了两下：{flow.last_boot.taps}")
            # 至多三下：三下都还在应用里就红在 A6 的判语（真占比，不是 -1）。
            flow("back-never-returns", "BROWSER", script("BROWSER", desk=app), False, "A6 back", "变化占比 1.0000 > 0.02")
            if [t for t in flow.last_boot.taps].count(DISPLAYS[TEST_DISPLAY]["back"]) != 3:
                raise SmokeError(f"返回键至多按三下：{flow.last_boot.taps}")
            # 返回键后先是一张没回到桌面的同尺寸帧、之后一直是残帧：帽到时交判语的是最后一张同尺寸帧的真占比
            # （红 A6 的判语，1.0000），不是最后那张残帧、更不是 -1。第二、三下给同尺寸的应用帧（之后各下若只有残帧，
            # 红的是「截屏尺寸一直不是基线的」，那是下面另一条腿的事）。
            flow("scanout-app-then-blip-at-back", "BROWSER", script("BROWSER", **{"desk-1": app, "desk": blip, "desk2": app, "desk3": app}), False, "A6 back", "变化占比 1.0000 > 0.02")
            # 之后某一下起只剩残帧：红在 A6 的「截屏尺寸一直不是基线的」。
            flow("scanout-blip-from-second-tap", "BROWSER", script("BROWSER", **{"desk-1": app, "desk": app, "desk2": blip}), False, "A6 back", "截屏尺寸一直不是基线的")
            # —— --aged-minutes：静置之后流程照走，读数里记静置秒数 ——
            r = flow("aged", "BROWSER", script("BROWSER"), True, aged=0.001)
            if "aged_s" not in r:
                raise SmokeError(f"静置档该记 aged_s：{r}")
            # —— 红靴证据：不带 --keep-log 的红靴也留定名截屏 PNG、另存一份；绿靴目录清掉 ——
            flow("green-no-keep", "BROWSER", script("BROWSER"), True, keep_log=False)
            if (tmp / "flow-green-no-keep" / "boot-1").exists():
                raise SmokeError("绿靴不带 --keep-log 该清掉靴目录")
            r = flow("red-no-keep", "BROWSER", script("BROWSER", hold=covered, retap=covered, taps=covered), False, "A4 hold", "窗还在", keep_log=False)
            bd = tmp / "flow-red-no-keep" / "boot-1"
            pngs = sorted(p.name for p in bd.glob("shot-*.png"))
            if pngs != ["shot-app-2.png", "shot-app.png", "shot-base.png", "shot-hold.png"]:
                raise SmokeError(f"红靴不带 --keep-log 该留拍到的定名截屏（base、app、hold）加轮询里最后一张，得了 {pngs}")
            if list(bd.glob("*.ppm")) or (bd / "vars.fd").exists() or (bd / "ram.bin").exists():
                raise SmokeError("草稿件（PPM、vars.fd、ram.bin）没删")
            cp = tmp / "red-red-no-keep" / "Tred-no-keep" / "boot-1"
            got = sorted(p.name for p in cp.iterdir()) if cp.is_dir() else []
            if got != ["result.json", "serial.log", "shot-app-2.png", "shot-app.png", "shot-base.png", "shot-hold.png"]:
                raise SmokeError(f"红靴证据另存件不对：{cp} {got}")
            if json.loads((cp / "result.json").read_text())["fail_tag"] != "A4 hold" or not r.get("red_copy"):
                raise SmokeError("另存的 result.json 不是这一靴的失败件")
            # A3 轮询里就红的靴（designfix 镜像「窗根本不上屏」那一面）：定名截屏只拍到了 base，另存里必须有轮询帧。
            r = flow("never-opens-no-keep", "BROWSER", script("BROWSER", **{"app-1": desk, "app-2": desk, "app": desk}), False, "A3 open", "< 0.3", keep_log=False)
            cp = tmp / "red-never-opens-no-keep" / "Tnever-opens-no-keep" / "boot-1"
            got = sorted(p.name for p in cp.iterdir()) if cp.is_dir() else []
            if "shot-base.png" not in got or not any(re.fullmatch(r"shot-app-\d+\.png", g) for g in got) or "shot-app.png" in got:
                raise SmokeError(f"A3 就红的红靴另存里该有基线与最后一张轮询帧、没有定名 app：{cp} {got}")
            bd = tmp / "flow-never-opens-no-keep" / "boot-1"
            if list(bd.glob("*.ppm")):
                raise SmokeError("A3 就红的红靴草稿件（PPM）没删")
            r = flow("red-keep-all", "BROWSER", script("BROWSER", hold=covered), False, "A4 hold", "窗还在")
            bd = tmp / "flow-red-keep-all" / "boot-1"
            if not (bd / "shot-app-1.png").is_file() or not (bd / "shot-app-2.png").is_file():
                raise SmokeError("--keep-log 的红靴该连轮询帧一起转 PNG")
            # —— --input 档（A9）：输入归应用的镜像上真测输入；没有路由就跳过 ——
            r = flow("input-tap-green", "BROWSER", script("BROWSER", route=True, input=anim2), True, tier="input")
            if r.get("input_probe") != "tap" or r["r_input_vs_base"] < 0.3 or r["serial_counts"]["app it"] != 1:
                raise SmokeError(f"输入档点一下的绿流程读数异常：{r}")
            # 真点了：先图标一下，再内容带中央那一下（坐标记在 tap_point）；少一下都不算测了输入。
            if flow.last_boot.taps != [(2, 2), tuple(r["tap_point"])]:
                raise SmokeError(f"输入档点一下该点图标与内容带中央：{flow.last_boot.taps}")
            flow("input-tap-covers", "BROWSER", script("BROWSER", route=True, input=covered), False, "A9 input", "窗还在", tier="input")
            # 敲字档：三段各三行齐、输出行非报错行、最快节奏那段输出宽 238 ≥ 214.2 过；旧读数 input_px 只记。
            r = flow("input-type-green", "TERMINAL", script_big("TERMINAL"), True, tier="input", display=BIG_DISPLAY)
            segs = r.get("segments") or []
            all_keys = [c for s in INPUT_SEGS for c in s[0]]
            if r.get("input_probe") != "type" or r.get("typed") != [s[0] for s in INPUT_SEGS] or len(segs) != 3:
                raise SmokeError(f"敲字档的绿流程读数异常：{r}")
            if [s["out_extent"] for s in segs] != [extent(2), extent(30), extent(30)] or [len(s["tail_rows"]) for s in segs] != [3, 3, 3] \
                    or any(s["out_head_eq_prompt"] or not s["cmd_head_eq_prompt"] for s in segs) or [s["keys"] for s in segs] != [8, 36, 36] \
                    or (segs[1].get("prefix"), segs[1].get("cell_w"), segs[1].get("cal_floor"), segs[1].get("fast_floor")) != (80, 8.0, 216.0, 218.0) \
                    or segs[2].get("cmd_eq_cal") is not True or segs[2].get("fast_floor") != 218.0 \
                    or [s["pace"] for s in segs] != ["缺省节奏", "缺省节奏", "最快节奏"] \
                    or [s["prompt_y"] for s in segs] != [TROW0, TROW0 + 2 * TPITCH, TROW0 + 4 * TPITCH]:
                raise SmokeError(f"三段的读数该是：输出宽 {[extent(2), extent(30), extent(30)]}、各三行、键数 8/36/36、提示行逐段下移：{segs}")
            if r.get("app_area_rect") != [0, 59, 544, 833] or "input_ref_px" not in r or r.get("text_zone_rect") != list(TZ):
                raise SmokeError(f"键盘档该量应用有效区、数文字行的矩形该是上半：{r}")
            if r.get("keys_sent") != all_keys or flow.last_boot.keys != all_keys:
                raise SmokeError(f"三段该逐键发出（换行当回车）：{r.get('keys_sent')}")
            if flow.last_boot.taps != [(465, 839)]:
                raise SmokeError(f"键盘档该点终端图标 (465,839)：{flow.last_boot.taps}")
            # 节奏：每键的间隔就是 INPUT_SEGS 里那一段的——前两段 KEY_GAP_S、最快节奏那段 36 键全是 FAST_GAP_S（0）。
            if flow.last_boot.gaps != [g for _t, g, _p, _r in INPUT_SEGS for _c in _t] or flow.last_boot.gaps[44:] != [FAST_GAP_S] * 36:
                raise SmokeError(f"前两段该按 KEY_GAP_S、第三段该零间隔：{flow.last_boot.gaps[:3]}…{flow.last_boot.gaps[43:47]}")
            if "input_px" not in r or "band_px" not in r:
                raise SmokeError(f"旧读数 input_px 与 band_px 该留档：{r}")
            # 回车没到（第三段）：只有命令行——提示行起一行红；读数挂在段上（第三段 tail_rows 一行），前两段照过。
            r = flow("input-type-enter-dropped", "TERMINAL", script_big("TERMINAL", input3=s_fast_enter_dropped), False, "A9 input",
                     "第 3 段（最快节奏）", tier="input", display=BIG_DISPLAY)
            if "文字行 1 行，应恰 3 行" not in r.get("fail", "") or [len(s["tail_rows"]) for s in r["segments"]] != [3, 3, 1]:
                raise SmokeError(f"回车没到该红在第三段、只有命令行：{r.get('fail')} {r.get('segments')}")
            if r.get("keys_sent") != all_keys:
                raise SmokeError(f"红靴也该记下三段发出的全部键（keys_sent）：{len(r.get('keys_sent') or [])}")
            # 空格丢了（第一段）：echohi 成了命令，输出行是报错行——三行齐也红。
            flow("input-type-error-line", "TERMINAL", script_big("TERMINAL", input1=s_hi_error), False, "A9 input", "报错行", tier="input", display=BIG_DISPLAY)
            # 最快节奏丢了五个字母：命令行比缺省段短（零容忍）红；重了一个字母也红。
            r = flow("input-type-fast-short", "TERMINAL", script_big("TERMINAL", input3=s_fast_5dropped), False, "A9 input",
                     f"命令行墨迹宽 {extent(35)} ≠ 缺省节奏同串的 {extent(40)}——最快节奏下命令行丢了或重了字母（零容忍）", tier="input", display=BIG_DISPLAY)
            if r["segments"][2].get("cmd_eq_cal") is not False or r["segments"][1].get("cal_floor") != 216 or r["segments"][2].get("fast_floor") != 218.0:
                raise SmokeError(f"最快段的读数该带等宽结果与缺省段的下限：{r['segments'][1:]}")
            # 红靴也记旧读数：input_px 是对参考帧（app）量的，与段内对上一段的 px_vs_ref 不是一回事。
            if not isinstance(r.get("input_px"), int) or not isinstance(r.get("band_px"), int) or "r_input_vs_app" not in r or r.get("keys_sent") != all_keys \
                    or r["input_px"] <= r["segments"][2]["px_vs_ref"]:
                raise SmokeError(f"红靴也该记旧读数 input_px / band_px / r_input_vs_app 与 keys_sent：{r.get('input_px')} {r.get('band_px')} {len(r.get('keys_sent') or [])}")
            s_fast_dup = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG, FAST_ARG), ("bsh> echo " + FAST_ARG + "a", FAST_ARG + "a"))
            flow("input-type-fast-dup", "TERMINAL", script_big("TERMINAL", input3=s_fast_dup), False, "A9 input", "零容忍", tier="input", display=BIG_DISPLAY)
            # 缺省节奏长串段丢了三个字母：期望不可信，红在第二段（第三段不起）。
            s_cal_3dropped = term_hist(("bsh> echo hi", "hi"), ("bsh> echo " + FAST_ARG[:-3], FAST_ARG[:-3]))
            r = flow("input-type-cal-short", "TERMINAL", script_big("TERMINAL", input2=s_cal_3dropped), False, "A9 input",
                     f"输出行墨迹宽 {extent(27)} < 216（前缀 `bsh> echo ` 墨迹宽 80 × 2.7）——缺省节奏就丢了三个以上字母，期望不可信",
                     tier="input", display=BIG_DISPLAY)
            s2 = r["segments"][1] if len(r["segments"]) == 2 else {}
            # 下限按缩短了的期望算（fast_floor = 214 − 20 = 194）：这正是「期望跟着缩」的形，由缺省段自己的下限 216 咬住。
            if len(r["segments"]) != 2 or (s2.get("prefix"), s2.get("cell_w"), s2.get("cal_floor"), s2.get("fast_floor"), s2.get("out_extent")) != (80, 8.0, 216.0, 194.0, extent(27)):
                raise SmokeError(f"缺省段丢三个字母该红在第二段、读数带前缀与格宽：{s2}")
            # 没变化（一个键都没到）与只动了光标：提示行起一行红——「三行都在」放宽成「至少一行」的话这两条就绿了。
            flow("input-type-none", "TERMINAL", script_big("TERMINAL", input1=idle), False, "A9 input", "文字行 1 行，应恰 3 行", tier="input", display=BIG_DISPLAY)
            flow("input-type-cursor-only", "TERMINAL", script_big("TERMINAL", input1=term((P_, "edit"))), False, "A9 input", "文字行 1 行，应恰 3 行",
                 tier="input", display=BIG_DISPLAY)
            # 迟到的提示行：出窗 1.5 秒后的两张参考帧都还是黑屏（等稳判它稳了——黑屏也稳），提示行在之后才落地——门先等到提示行
            # 再开敲：等到（prompt-1 带提示行）之后敲字照过、记下等了几张；等到帽还没有就红成「参考帧里没有文字行」，不拿黑屏当参考。
            r = flow("input-type-late-prompt", "TERMINAL", script_big("TERMINAL", **{"settle-1": _mk_img(BW, BH), "settle-2": _mk_img(BW, BH), "prompt-1": idle}),
                     True, tier="input", display=BIG_DISPLAY)
            pw = r.get("prompt_wait") or {}
            if len(r.get("segments") or []) != 3 or pw.get("tag") != "prompt-1" or pw.get("rows") != 1 or "s" not in pw:
                raise SmokeError(f"迟到的提示行等到之后敲字该照过、记下等到的那张：{r.get('prompt_wait')} {r.get('segments')}")
            flow("input-type-no-prompt", "TERMINAL", script_big("TERMINAL", **{"settle-1": _mk_img(BW, BH), "settle": _mk_img(BW, BH), "prompt-1": _mk_img(BW, BH)}),
                 False, "A9 input", "没有文字行", tier="input", display=BIG_DISPLAY)
            flow("input-never-opens", "SETTINGS", script("SETTINGS", route=True, **{"app-1": desk, "app-2": desk, "app": desk}), False, "A3 open", "< 0.3", tier="input")
            flow("input-crash", "BROWSER", script("BROWSER", route=True, before={"input": "eco: app BROWSER exit code\n"}), False, "A8 serial", "eco 坏行", tier="input")
            flow("input-extra-it", "BROWSER", script("BROWSER", route=True, before={"input": "eco: app BROWSER it 04\n"}), False, "A8 serial", "应恰 1", tier="input")
            # 敲键档里那一次 A10 也要有负样本盖着（它在另一个函数里核）：没有经 svcmgr 转来的「字库装上了」行红；敲键时别的应用退回点阵也红。
            sc_input_no_ok = script("BROWSER", route=True)
            sc_input_no_ok["start"] = sc_input_no_ok["start"].replace("app BROWSER: browser: vector font ok bytes=1668756\n", "")
            flow("input-text-no-font-ok", "BROWSER", sc_input_no_ok, False, "A10 text", "整靴没有这几个应用", tier="input")
            flow("input-text-bitmap-fallback", "BROWSER", script("BROWSER", route=True, before={"input": "app MMS: mms: text bitmap fallback n=4\n"}), False, "A10 text", "文字退回点阵", tier="input")
            r = flow("input-no-route", "BROWSER", script("BROWSER"), True, tier="input", keep_log=False)
            if not r.get("skipped") or "route on" not in r["skipped"] or "input_probe" in r:
                raise SmokeError(f"没有路由该跳过输入档并写明原因：{r}")
            if flow.last_boot.taps != [] or flow.last_boot.keys != []:
                raise SmokeError(f"没有路由的输入档靴不该点图标（路由判在点开之前）：{flow.last_boot.taps}")
            if (tmp / "flow-input-no-route" / "boot-1").exists():
                raise SmokeError("跳过的输入档靴（绿、不带 --keep-log）该清掉靴目录")
            # —— 启动链楔死签名（只记不断）：LAUNCH ok 之前有 STUCK-W user_* age ≥ 60 的靴照样过、读数与 PASS 行里带上 ——
            WEDGE_TEXT = (
                "APP ok n=10\nAPPUI ok n=9\nSTUCK aged=19 sleepers=19 quiet=0 tt=13709 rq=1\n"
                "STUCK-W 'user_svcmgr_pager' as=1 obj=sleep sig=0x0000000000000000 age=114s dl=-114s\n"
                "STUCK-W 'user_child' as=1 obj=Channel:0xffffff8048f86900 sig=0x0000000000000001 age=124s dl=-114s\n"
                "gui-inputd: wm WAIT 安静段（115s 无应答）——重发一次探测（桌面静止时属常态）\n"
            )
            wedge_lines: list = []
            saved_log = globals()["log"]
            globals()["log"] = lambda m: wedge_lines.append(m)
            try:
                r = flow("wedge-warn", "BROWSER", {**script("BROWSER"), "start": WEDGE_TEXT + "BerryOS boot 0.2.0 (v0 test)\nLAUNCH ok\napp BROWSER: browser: vector font ok bytes=1668756\neco: app BROWSER it 0"}, True)
            finally:
                globals()["log"] = saved_log
            if r.get("boot_chain_wedge", {}).get("max_s") != 124 or r.get("boot_chain_wedge", {}).get("quiet_s") != 115:
                raise SmokeError(f"楔死靴该记签名：{r.get('boot_chain_wedge')}")
            if not any("PASS" in l and "启动链楔死 124s" in l for l in wedge_lines):
                raise SmokeError(f"楔死靴的 PASS 行该带上签名：{wedge_lines[-3:]}")
            if "boot_chain_wedge" in flow("green2", "BROWSER", script("BROWSER"), True):
                raise SmokeError("干净靴不该有楔死签名")
            # —— 启动器重启帽用尽（只记不断）：启动器致命退出两次、svcmgr 不再重拉——第一次退出红在 A2（launcher died），
            #     第二次退出后的那一行记进 result.json（绿红同一套、落在 finish_boot）、打一行 WARN，FAIL 行带上同一句签名
            #     （主计划与输入档各一腿）；没有这一行的红靴 FAIL 行不带；干净靴不记、PASS 行不带 ——
            CAP_TEXT = "eco: launcher died\neco: launcher restart\neco: launcher died\neco: launcher restart cap exhausted\n"
            cap_warns: list = []
            cap_logs: list = []
            saved_warn, saved_log = globals()["warn"], globals()["log"]
            globals()["warn"] = lambda m: cap_warns.append(m)
            globals()["log"] = lambda m: cap_logs.append(m)
            try:
                r = flow("launcher-cap-exhausted", "BROWSER", script("BROWSER", before={"hold": CAP_TEXT}), False, "A2 fatal", "launcher died")
                r_in = flow("input-cap-exhausted", "BROWSER", script("BROWSER", route=True, before={"input": CAP_TEXT}), False, "A2 fatal", "launcher died", tier="input")
                flow("red-without-cap", "BROWSER", script("BROWSER", hold=covered, retap=covered, taps=covered), False, "A4 hold", "窗还在")
                r_green = flow("green3", "BROWSER", script("BROWSER"), True)
            finally:
                globals()["warn"], globals()["log"] = saved_warn, saved_log
            fail_lines = [l for l in cap_logs if "FAIL" in l]
            pass_lines = [l for l in cap_logs if "PASS" in l]
            if len(fail_lines) != 3 or not all("重启帽用尽" in l for l in fail_lines[:2]) or "重启帽用尽" in fail_lines[2]:
                raise SmokeError(f"重启帽用尽的靴 FAIL 行该带上签名（主计划与输入档各一）、没有这一行的红靴不带：{fail_lines}")
            if len(pass_lines) != 1 or "重启帽用尽" in pass_lines[0]:
                raise SmokeError(f"干净靴的 PASS 行不该带重启帽用尽：{pass_lines}")
            if r.get("launcher_restart_cap") != 1 or r_in.get("launcher_restart_cap") != 1 or len(cap_warns) != 2 or not all("重启帽用尽" in w for w in cap_warns):
                raise SmokeError(f"重启帽用尽该记进读数并打 WARN（两靴各一行）：{r.get('launcher_restart_cap')} {r_in.get('launcher_restart_cap')} {cap_warns}")
            if json.loads((tmp / "flow-launcher-cap-exhausted" / "boot-1" / "result.json").read_text()).get("launcher_restart_cap") != 1:
                raise SmokeError("红靴的 result.json 里该有 launcher_restart_cap")
            if json.loads((tmp / "flow-input-cap-exhausted" / "boot-1" / "result.json").read_text()).get("launcher_restart_cap") != 1:
                raise SmokeError("输入档红靴的 result.json 里该有 launcher_restart_cap")
            if "launcher_restart_cap" in r_green:
                raise SmokeError("干净靴不该有重启帽用尽的记录")
            # —— run_gate 一层：主计划加输入档；主计划判明没有路由时输入档一靴都不起 ——
            # 键盘档要带合成终端帧的半尺寸假显示（上面的流程腿盖）；这一层的输入档只留两个点一下的应用（40x30 的假靴）。
            globals()["INPUT_APPS"] = ("BROWSER", "SETTINGS")

            def gate_run(label, sc_of, with_input, boots=1, apps=("BROWSER",)):
                gargs = fargs_of(True)  # 带 --keep-log：绿靴也留目录，summary.json 才读得到
                gargs.work_dir = str(tmp / f"gate-{label}")
                gargs.boots, gargs.apps, gargs.input = boots, list(apps), with_input
                gargs.image_sha = "sha"
                gargs.red_dir = str(tmp / f"gate-red-{label}")
                Path(gargs.work_dir).mkdir()
                started_n = [0]

                class CountingBoot(FakeBoot):
                    def start(self) -> None:
                        started_n[0] += 1
                        super().start()

                # 靴号 → 应用：主计划按轮与 apps 展开，输入档接在后面（与 run_gate 同序）。
                plan = [ap for _k in range(boots) for ap in apps] + (list(INPUT_APPS) if with_input else [])
                globals()["Boot"] = lambda i, a, r: CountingBoot(i, a, r, sc_of(plan[i - 1]))
                silenced = globals()["log"]
                silenced_warn = globals()["warn"]
                globals()["log"] = lambda m: print(m)  # 门的输出行也收进 buf
                # WARN 走真 warn（写 stderr）并收进 errbuf：整档跳过要打的那一行 WARN 在调用点断言——否则它零覆盖，
                # 换成语法合法的 pass 自检照绿（rc 0 跳过路径唯一的出声机制）。
                globals()["warn"] = real_warn
                buf, errbuf = io.StringIO(), io.StringIO()
                try:
                    with contextlib.redirect_stdout(buf), contextlib.redirect_stderr(errbuf):
                        rc = run_gate(gargs)
                finally:
                    globals()["log"] = silenced
                    globals()["warn"] = silenced_warn
                    globals()["Boot"] = real_boot
                sj = tmp / f"gate-{label}" / "summary.json"
                summ = json.loads(sj.read_text()) if sj.is_file() else None
                return rc, started_n[0], summ, buf.getvalue(), errbuf.getvalue()

            WARN_SKIP_HEAD, WARN_SKIP_TAIL = "--input 给了，输入档 2 靴全部跳过", "不算过"
            rc, n_started, summ, out, err = gate_run("route", lambda a: script(a, route=True, input=anim2), True)
            if rc != 0 or n_started != 3 or summ["total"] != 3 or summ["passed"] != 3 or summ["skipped"] != 0 or summ["input_tier"] != ["BROWSER", "SETTINGS"]:
                raise SmokeError(f"run_gate 带输入档（有路由）异常：rc={rc} 起了 {n_started} {summ}")
            if "PASS：3/3 靴过（" not in out:
                raise SmokeError(f"有路由的汇总行异常：{out}")
            if "WARN" in err:
                raise SmokeError(f"输入档都跑了就不该打 WARN：{err!r}")
            # 无路由：主计划那一靴就判明了，输入档一靴都不起（不白坐静置）；跳过的 2 靴不算过，汇总行写「1 靴过、2 靴跳过」，
            # stderr 另打一行 WARN 点名「--input 给了、输入档 2 靴全部跳过、不算过」（rc 0 跳过路径唯一的出声机制，不能被无声删掉）。
            rc, n_started, summ, out, err = gate_run("no-route", lambda a: script(a), True)
            if rc != 0 or n_started != 1 or summ["total"] != 3 or summ["passed"] != 1 or summ["skipped"] != 2:
                raise SmokeError(f"run_gate 带输入档（无路由）该只起主计划、输入档全跳过：rc={rc} 起了 {n_started} {summ}")
            if "PASS：1/3 靴过、2 靴跳过（" not in out or "输入档跳过 2 靴" not in out or "3/3 靴过、2" in out:
                raise SmokeError(f"整档跳过要写进汇总行且不算过：{out}")
            warn_lines = [l for l in err.splitlines() if "WARN" in l]
            if len(warn_lines) != 1 or WARN_SKIP_HEAD not in warn_lines[0] or WARN_SKIP_TAIL not in warn_lines[0] or "launcher: route on" not in warn_lines[0]:
                raise SmokeError(f"整档跳过要打一行 WARN 点名跳过数与「不算过」，得了：{warn_lines}")
            if any(r.get("skipped") is None for r in summ["results"][1:]) or any("boot_dir" in r for r in summ["results"][1:]):
                raise SmokeError(f"跳过的输入档靴该带原因、不该有靴目录：{summ['results'][1:]}")
            # 路由翻转发：主计划的靴有 route on、输入档第一靴却没有——其余输入靴不再起、记跳过（主计划说的不算数，以输入档自己判的为准）。
            flip = {"n": 0}

            def sc_flip(a):
                flip["n"] += 1
                return script(a, route=(flip["n"] == 1), input=anim2)

            rc, n_started, summ, out, err = gate_run("route-flip", sc_flip, True)
            if rc != 0 or n_started != 2 or summ["passed"] != 1 or summ["skipped"] != 2:
                raise SmokeError(f"run_gate 输入档第一靴判明无路由后该只起它一靴：rc={rc} 起了 {n_started} {summ}")
            warn_lines = [l for l in err.splitlines() if "WARN" in l]
            if len(warn_lines) != 1 or WARN_SKIP_HEAD not in warn_lines[0] or WARN_SKIP_TAIL not in warn_lines[0]:
                raise SmokeError(f"路由翻转的整档跳过同样要打那一行 WARN：{warn_lines}")
            rc, n_started, summ, out, err = gate_run("no-input", lambda a: script(a), False)
            if rc != 0 or n_started != 1 or summ["total"] != 1 or summ["input_tier"] != []:
                raise SmokeError("不带 --input 不该起输入档")
            if WARN_SKIP_HEAD in err:
                raise SmokeError(f"没给 --input 就不该打输入档跳过的 WARN：{err!r}")
            rc, n_started, summ, out, err = gate_run("red", lambda a: script(a, hold=covered, retap=covered, taps=covered), False, boots=2, apps=("BROWSER", "CAMERA"))
            if rc != 1 or summ["passed"] != 0 or "红靴证据另存" not in out or not summ["red_dir"]:
                raise SmokeError(f"run_gate 的红靴该另存证据并打行：rc={rc} {out}")
            if [r["boot"] for r in summ["results"]] != [1, 2, 3, 4] or len({r.get("boot_dir") for r in summ["results"]}) != 4:
                raise SmokeError(f"靴号该按序编、每靴自己的目录：{[(r['boot'], r.get('boot_dir')) for r in summ['results']]}")
            if sorted(p.name for p in Path(summ["results"][0]["red_copy"]).iterdir())[:2] != ["result.json", "serial.log"]:
                raise SmokeError(f"另存目录里该有 serial.log 与 result.json：{summ['results'][0].get('red_copy')}")
            # 虚机没起过（造盘之前就红）：失败可见、不往 boot 目录写 result.json。
            class DeadBoot(FakeBoot):
                def start(self) -> None:
                    raise SmokeError("造盘失败（剧本）")

            fargs = fargs_of(True)
            rd = tmp / "flow-dead"
            rd.mkdir()
            res = run_one_boot(1, "BROWSER", fargs, rd, 1, boot_cls=lambda i, a, r: DeadBoot(i, a, r, script("BROWSER")))
            if res["ok"] or "造盘失败" not in res.get("fail", "") or (rd / "boot-1" / "result.json").exists():
                raise SmokeError(f"虚机没起过的红靴：失败要可见且不落 result.json：{res}")
            # 也不另存：靴目录里什么都没有，另存一只空气戳目录、清单里写 result.json 是假证据。
            if res.get("red_copy") or res.get("red_copy_files") or (tmp / "red").exists():
                raise SmokeError(f"虚机没起过的红靴不该另存证据：{res.get('red_copy')} {res.get('red_copy_files')}")
        finally:
            globals().update(saved_const)
            globals()["log"] = real_log
            globals()["Boot"] = real_boot
            globals()["warn"] = real_warn
            globals()["INPUT_APPS"] = real_input_apps
            DISPLAYS.pop(TEST_DISPLAY, None)
            DISPLAYS.pop(BIG_DISPLAY, None)
        ok(
            "流程腿（输入不归应用的镜像：绿流程、半行串口、非浏览器窗还在与窗被盖回红 A4/A5、没等到 LAUNCH ok 红 A1、"
            "致命行靴中途落地红 A2、窗被盖回红 A4、点不开红 A3、出窗一闪就没红 A3、自家应用崩红 A8、再点丢窗红 A5、"
            "无路由而内容变了红 A5、动画套不变红 A4、缺 it 红 A8、多拉实例红 A8；让位重试普通行不误伤、到帽停摆红 A2；"
            "输入归应用的镜像：浏览器 A5 走窗还在绿、"
            "窗被盖回红 A5、A4 仍判不变；残帧：轮询帧跳过记账、稳定帧异尺寸红 A4、基线不对红 A1、返回键后残帧跳过绿、"
            "一直残帧红 A6、残帧后停在应用画面红 A6、同尺寸未回桌面后残帧红 A6、重开残帧红 A7；"
            "返回键先退一级第二下回桌面绿、三下都不回红 A6；静置档；"
            "红靴证据（定名 PNG 加最后一张轮询帧、A3 就红的靴也另存轮询帧、另存、草稿件删）；"
            "启动链楔死签名只记不断（楔死靴记签名、干净靴不记）；启动器重启帽用尽只记不断（启动器死两次的靴红 A2 launcher died、"
            "读数与 result.json 记签名、打 WARN、FAIL 行带同一句签名——主计划与输入档各一；没有这一行的红靴 FAIL 行不带；干净靴不记、PASS 行不带）；"
            "输入档：点一下绿与窗被盖回红 A9、敲字档三段绿（各三行齐、输出行非报错行、缺省段下限 216、最快段命令行等宽且输出宽 238 ≥ 218、键数 8/36/36、"
            "第三段零间隔、旧读数留档）、回车没到红 A9（第三段只有命令行、读数挂在段上）、空格丢了报错行红 A9、最快节奏丢五个字母红 A9（等宽零容忍）、"
            "最快节奏重一个字母红 A9、缺省段丢三个字母红 A9（期望不可信）、红靴记旧读数、"
            "没变化与只动光标红 A9、迟到的提示行等到之后绿（记 prompt_wait）与等不到红 A9、点不开红 A3、崩红 A8、多拉红 A8、"
            "无路由跳过且不点图标；run_gate：输入档起靴数、无路由只起主计划一靴且汇总行写 1 过 2 跳过、整档跳过打一行 WARN（点名跳过数与「不算过」；都跑了与没给 --input 不打、路由翻转也打）、红靴另存；"
            "虚机没起过不落 result.json 也不另存）"
        )


        # 15) CLI 拒面：--boots 0、--aged-minutes 的负值、NaN、inf 都在起虚机之前以 rc 2 拒。
        for argv, needle in (
            (["--boots", "0"], "--boots 须"),
            (["--aged-minutes", "-1"], "非负有限"),
            (["--aged-minutes", "nan"], "非负有限"),
            (["--aged-minutes", "inf"], "非负有限"),
            (["--display", "640x480@60"], "invalid choice"),
        ):
            buf = io.StringIO()
            with contextlib.redirect_stderr(buf), contextlib.redirect_stdout(buf):
                try:
                    rc = main(argv)
                except SystemExit as e:  # argparse 的拒面走 sys.exit(2)
                    rc = e.code
            if rc != 2 or needle not in buf.getvalue():
                raise SmokeError(f"CLI 拒面异常：{argv} rc={rc} 输出 {buf.getvalue()[:160]!r}")
        ok("CLI 拒面（--boots 0、--aged-minutes 负值/NaN/inf、查不到的显示都 rc 2）")

        log(f"SELFTEST PASS（{legs[0]} 组；零 QEMU）")
        return 0
    except SmokeError as e:
        print(f"{PROG}: SELFTEST FAIL: {e}", file=sys.stderr, flush=True)
        return 1
    finally:
        if not args.keep_log:
            shutil.rmtree(tmp, ignore_errors=True)
        else:
            log(f"self-test artifacts 保留：{tmp}")


# =====================================================================
# CLI
# =====================================================================


def parse_args(argv=None):
    ap = argparse.ArgumentParser(
        prog="gui-prod-smoke.py",
        description="生产启动形的 GUI 回归门：靴必须到桌面，点应用必须出窗、留得住、"
        "返回键回得了桌面——不到就是红（QMP unix sock；无 Docker/UTM）",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "示例：\n"
            "  python3 tools/gui-prod-smoke.py --self-test\n"
            "  python3 tools/gui-prod-smoke.py --dry-run\n"
            "  python3 tools/gui-prod-smoke.py --image out/berryos.img\n"
            "  python3 tools/gui-prod-smoke.py --display 800x600@60 --boots 3\n"
            "  python3 tools/gui-prod-smoke.py --app all            # 有入口的应用逐个各靴一次\n"
            "  python3 tools/gui-prod-smoke.py --input              # 加输入档（镜像没有 route on 就跳过）\n"
            "  python3 tools/gui-prod-smoke.py --aged-minutes 30    # 到桌面后静置 30 分钟再点\n"
            f"  QEMU=/path/to/renamed-qemu python3 tools/gui-prod-smoke.py   # 环境变量 {ENV_QEMU} 覆盖 QEMU\n"
            "  GUI_PROD_KEEP=1 just gui-prod-smoke -- --display 800x600@60\n"
        ),
    )
    ap.add_argument("--image", default=DEFAULT_IMAGE,
                    help=f"EFI 系统盘（默认 %(default)s；不在或比工作树里的内核 ELF、rootfs.cpio 旧就拒跑）")
    ap.add_argument("--code", default=os.environ.get("AAVMF_CODE", DEFAULT_CODE),
                    help="AAVMF CODE 固件（默认 env AAVMF_CODE 或 brew 路径）")
    ap.add_argument("--qemu", default=os.environ.get(ENV_QEMU, "qemu-system-aarch64"),
                    help=f"QEMU 可执行件（默认环境变量 {ENV_QEMU}，没有则 qemu-system-aarch64；"
                    "别的会话按进程名认场地时把它指到改名件）")
    ap.add_argument("--boots", type=int, default=3, metavar="N",
                    help="轮数（默认 %(default)s；每轮把 --app 点到的应用各靴一次，全部靴都过才 PASS，"
                         "任一靴红即 FAIL 并列出第几靴哪个应用哪一条）")
    ap.add_argument("--app", default=STRICT_APP, metavar="ID|all",
                    help="点的应用（默认 %(default)s；all = 坐标表里该显示下有入口的全部应用逐个各靴一次）。"
                         f"输入不归应用的镜像上只有 {STRICT_APP} 判「画面不变」，其余判「窗还在」（对桌面变化 ≥ 0.3）；"
                         "输入归应用的镜像（串口有 launcher: route on）上 A5 一律判「窗还在」")
    ap.add_argument("--accel", default="auto", choices=("auto", "hvf", "tcg"),
                    help="加速器（默认 %(default)s：macOS arm64 用 hvf，其余 tcg，打一行说明）")
    ap.add_argument("--display", default="1080x1920@60", choices=sorted(DISPLAYS),
                    help="显示几何（默认 %(default)s；图标与三键坐标随它查表，查不到就拒跑）")
    ap.add_argument("--boot-mode", choices=("splash", "verbose"),
                    help="开机模式（不给 = 缺省 splash：徽标加进度条；verbose = 滚日志）")
    ap.add_argument("--work-dir", help="run 目录（默认 mktemp；每靴一个 boot-<n>/ 子目录；已有上一轮的产物就拒跑）")
    ap.add_argument("--tmp-dir", default="/tmp" if Path("/tmp").is_dir() else tempfile.gettempdir(),
                    help="临时目录（默认 /tmp；QMP sock 路径帽）")
    ap.add_argument("--keep-log", action="store_true",
                    help="PASS 也保留 run 目录（串口原件、全部截屏 PNG、result.json；缺省只留红靴的定名截屏）")
    ap.add_argument("--input", action="store_true",
                    help="加输入档（A9）：输入归应用的镜像（串口有 launcher: route on）上另起 "
                         + "、".join(("敲字 " if a in INPUT_KEYS else "点一下 ") + a for a in INPUT_APPS)
                         + " 各一靴；镜像没有 route on 就整档跳过并打印原因")
    ap.add_argument("--aged-minutes", type=float, default=0.0, metavar="N",
                    help="到桌面后静置 N 分钟再点第一个应用（默认 %(default)s = 不静置；断言照旧）")
    ap.add_argument("--red-dir", metavar="DIR",
                    help=f"红靴证据的另存根目录（默认 --image 所在目录旁的 {RED_DIRNAME}/；每次一趟 <时间戳>/）")
    ap.add_argument("--dry-run", action="store_true", help="只造盘并打印 QEMU 命令与判据，不起虚机")
    ap.add_argument("--self-test", action="store_true", help="零 QEMU 自检（纯函数正负样本与流程腿）")
    return ap.parse_args(argv)


def install_signal_handlers() -> None:
    """SIGTERM、SIGHUP、SIGINT 都走 KeyboardInterrupt：run_one_boot 的 finally 会 QMP quit 收靴、
    删 sock 目录，main 以 130 退出——CI 超时、timeout 命令、按 pid 停会话都不留孤儿 QEMU。
    收尾中再来的信号只打一行，不把收尾打断。"""
    seen = [0]

    def handler(signum, _frame):
        seen[0] += 1
        if seen[0] == 1:
            warn(f"收到信号 {signum}：收靴（QMP quit、删 sock 目录）后以 130 退出")
            raise KeyboardInterrupt()
        warn(f"收尾中再收到信号 {signum}：忽略（已在收靴）")

    for name in ("SIGTERM", "SIGHUP", "SIGINT"):
        sig = getattr(signal, name, None)
        if sig is not None:
            signal.signal(sig, handler)


def main(argv=None) -> int:
    args = parse_args(argv)
    if args.boots < 1:
        print(f"{PROG}: FAIL: --boots 须 ≥ 1", file=sys.stderr, flush=True)
        return 2
    # --aged-minutes：NaN 过得了 >= 比较却让 sleep 炸、inf 永不返回——非负有限之外一律拒。
    if not (args.aged_minutes >= 0) or args.aged_minutes == float("inf"):
        print(f"{PROG}: FAIL: --aged-minutes 须为非负有限分钟数", file=sys.stderr, flush=True)
        return 2
    try:
        if args.self_test:
            return self_test(args)
        args.accel, note = choose_accel(args.accel)
        if note:
            log(note)
        resolve_image(args)
        args.apps = apps_for(args.display, args.app)
        if args.dry_run:
            return dry_run(args)
        preflight(args)
        run_dir = Path(args.work_dir) if args.work_dir else Path(
            tempfile.mkdtemp(prefix="gui-prod-smoke.", dir=args.tmp_dir)
        )
        # 一次红的证据不许被下一次的失败件盖掉：run 目录里已有上一趟的产物就拒。
        prior = prior_artifacts(run_dir)
        if prior:
            raise SmokeError(
                "run 目录里已有上一趟的产物，拒绝覆盖（证据不毁）："
                + "、".join(str(p) for p in prior[:4]) + ("…" if len(prior) > 4 else "")
                + f"——换个 --work-dir，或先把 {run_dir} 挪走"
            )
        run_dir.mkdir(parents=True, exist_ok=True)
        args.work_dir = str(run_dir)
        n_inputs = len(input_plan(args))
        log(
            f"run dir：{run_dir}（{args.boots} 轮 × {len(args.apps)} 应用 = {args.boots * len(args.apps)} 靴"
            + (f" + 输入档 {n_inputs} 靴" if n_inputs else "")
            + (f"；到桌面后静置 {args.aged_minutes:g} 分钟" if args.aged_minutes > 0 else "") + "）"
        )
        install_signal_handlers()
        return run_gate(args)
    except SmokeError as e:
        print(f"{PROG}: FAIL: {e}", file=sys.stderr, flush=True)
        if e.log_path:
            print(f"---- {e.log_path} 尾部 ----", file=sys.stderr)
            print(tail_text(e.log_path), file=sys.stderr)
            print("----", file=sys.stderr)
        return 2 if e.tag is None else 1
    except KeyboardInterrupt:
        print(f"{PROG}: FAIL: interrupted", file=sys.stderr, flush=True)
        return 130
    except Exception:  # noqa: BLE001 —— 未预期异常也要可见失败
        print(f"{PROG}: FAIL: 未预期异常", file=sys.stderr, flush=True)
        traceback.print_exc()
        return 1


if __name__ == "__main__":
    sys.exit(main())
