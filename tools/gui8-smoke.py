#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""gui8-smoke —— GUI-8 段④「EFI GUI 交互相」双 boot 冒烟 rig。

为什么单独立脚本（不并回 smoke-image.sh）
----------------------------------------
冻结相 smoke-image 的断言面是「EFI 十段恰一次 + 裸相 32 + 生态 52（历史注释值曾 36/39 随刀漂移；CLI/TERM 链位 fat park 前照打，不属缺席族）+ 字节
对拍 + 金丝雀」，其 QEMU 拓扑**结构性无 virtio**（不挂 blk/tablet/QMP）。
交互相需要另一套拓扑（FAT12 数据盘 + virtio-tablet + QMP unix sock）和
另一套标记族（fs 端点让给 launcher 后 bsh 在 fs_selftest park，ECO 缺席族里
FS/U1/U2/U3/B1/U4/TAB/INT/POLL/MMP/CLK/SIG/PS/BC/THR/EXIT 均结构性缺席）。
因此本脚本 = 独立关卡，**零改 smoke-image.sh 行为**；`just gui8-smoke`
单口调用。

验收面（V2/V3/V4）
------------------
- 数据盘哨兵：根目录 `GUI8.SMK` 的 payload 必须**逐字节恰等于**
  `BERRYOS-GUI8-SMOKE-V1\\n`（文件名本身用户可创建，故只认 payload；
  缺席/错 payload 一律 fail closed）。launcher 侧同一串才进冒烟支路。
- Boot A：AAVMF + out/berryos.img + 独立 FAT12 数据盘（LBA0 印章
  `BERRYOSVBLK!` + 精确 magic 的 `GUI8.SMK`），display fw_cfg 800x600@60，
  virtio-blk + virtio-tablet + QMP。
  - 等基础 5 + boot 批 `app APPDEMO gui deferred`（裁决 B：boot 批对
    [ui] app 入册不拉起——桌面就绪锚 = LAUNCH/PAGE 基础 5 本体）；
  - guifbd 标记三枚恰一：`BANDC ok` / `BANDR ok n=`（批B 带合成——首
    带缓存 seed 同拍落印，BANDC 打印后随批执行幂等自验证重放触发
    BANDR，远早于点击）+ `WMSUB ok`（wm 订阅私有通道刀——guifbd 首次
    快照真值接入 one-shot latch）；门在停机后全量日志上计数，非 boot
    期等待，均零序锚（WMSUB 跨通道无协议序，纯恰一计数）；
  - `launcher: click ready` **强制在席恰一次**（缺席即 FAIL，不 sleep
    回退——这是注入前的状态谓词门）；`--semantic-frames` 在此刻及停机后
    各验一次：就绪前恰四条 SEMFRAME，就绪后零条（含残片）；
  - 语义点击臂 `--semantic-tap-cli <binary>`（可选，须与 `--only-a
    --semantic-frames --input-path vnc` 联用，其他组合显式拒绝）：客机在
    同一哨兵门内、点击前末帧（与第 4 条 SEMFRAME 同拍、同一次 a11y dump）
    对 APPDEMO 所在 page0 输入格发一条独立命名 `launcher: SEMTARGET <帧号>
    <104 hex>`。宿主核对恰一条且在 click ready 前（晚到/残片一律 FAIL，
    终态重验）、帧号 == 末条 SEMFRAME（点击前末帧）、UI cell0 独立几何/
    角色（P0 中心 == cell0_center、ROLE_BUTTON、Activate+Visible+非禁用、
    界内、标签 UTF-8）；随后建临时显式 run 目录（meta.json 的
    display_mode + QMP query-vnc 查得的本机 vnc.port，不猜端口）、有界
    52B P0 与经独立检查构造的完整期望（berry.semantic-snapshot.v1 全对象
    ），真实 subprocess 调用 CLI（无 --dry-run = 真连 RFB 真发指针事件）
    并验证结构化响应；`sent` 只证宿主已写出两条指针事件——**客机执行仍由
    CLICK/APPDEMO up/出窗/返回键标记面断，不拿发送当执行**。任何失败立即
    FAIL，**不回退坐标或 QMP 注入**。常态隔离要求全日志零 SEMTARGET；带
    哨兵但未选语义检查的 Boot A 与 Boot B 不限制回执条数（老
    --semantic-frames 日志兼容）；
  - 单击注入通路 --input-path：qmp（默认——QMP 三批 abs → btn down →
    btn up）或 vnc（RFB PointerEvent 直通——QEMU 另挂 -vnc 127.0.0.1:0
    自动分配口，内建最小 RFB 客户端带 SetEncodings；gui8 点击历来走
    QMP、用户手走的 VNC 人面路从未被测，正是「QEMU 11 VNC 丢绝对坐标」
    旧判例能长期立足的制度性原因，本臂给人面路立法测试面）；vnc 形
    断言面不变——点击同一格中心、VNC 表面域坐标直给勿缩放（ServerInit
    实拍表面几何必须与串口几何全等，不等即 fail closed）；
    `--aged-minutes` 与两通路正交组合可用；
  - 精确计数：`CLICK ok n=1` == 1、`LAYOUTW ok` == 1、`LAYOUT ok n=`
    == 0（重复/顺序假绿一律 FAIL，不 warn）；
  - 点击后 `app APPDEMO up` 恰 1 行（boot 批 0 行 = 裁决 B 面，
    点击真 spawn 且全日志唯一），
    `app APPQUIET up` 零新增（未误点/误 spawn）；
  - 看屏幕（GUI 根修第二轮，2026-11-27）：点开前拍一张基线，等到
    `appdemo: first frame` 拍一张，内容带（状态栏之下、导航带之上）对基线
    变化占比 ≥ 0.3 才算窗上了屏；再等 10 秒拍一张，仍 ≥ 0.3 才算窗留在
    屏上——标记齐了画面被桌面盖回、「点开就闪退」，只有屏幕看得见；
  - 返回键：点导航带的 back，等 `appdemo: back, closing`（裁决 S1：应用
    收到返回键自己销窗、以 0 退出），再拍一张把内容带对基线的占比记进
    日志（只记不断——桌面回不回得来由生产形的门 gui-prod-smoke 的 A6 断）；
  - 标记表另有 `appdemo: window wid=` 至少 1 行、`appdemo: back, closing`
    至少 1 行（建了窗才验得到「窗留在屏上」）；
  - 文字与符号样张（字体图标线）：画廊首屏的汉字一行、中西文混排一行、小字一行与一行
    六枚符号。appdemo 首帧之后打一行探针 `appdemo: text probe …`（样张各节点的屏上
    位置与字形自检读数）；门是两头——读数字形够多、缺字符零、空白字零（中文能画）；
    留屏之后拍一张，照位置在真屏上逐块量着墨画像：有墨、着墨里过渡色占够比例、颜色数
    够、文字行成段（文字与图标有过渡色）。样张不在内容带里、底色占比不足（量到了渐变
    的壁纸上）一并 fail closed；
  - 宿主侧再经 FAT12 读回 `LAYOUT.JSN`：必须恰 **109 canonical bytes**
    且 cells 逐项 == `APPDEMO(0,0,0)` + `APPQUIET(page=3,row=0,col=1)`。
- Boot B：同一镜像、同一数据盘（不重造），fresh vars/QMP。
  - 精确计数：`LAYOUT ok n=2` == 1、`LAYOUTW ok` == 0、
    `CLICK ok n=` == 0（写路径一次性状态门）；
  - 宿主侧 sha256 前后相等 = 数据盘零重写；LAYOUT.JSN 仍为 canonical。
- `--normal-boot`（常态隔离，可选）：同一镜像/tablet/数据盘拓扑但
  **不造 `GUI8.SMK`**；boot 一次，点击 APPDEMO，断言 spawn 仍发生
  （新增 `app APPDEMO up` == 1）、而 `CLICK`/`LAYOUTW`/`LAYOUT`、
  `launcher: click ready`、`SEMFRAME` 和 `SEMTARGET` 零打印——证明标记
  只在哨兵支路出现，常态点击行为不变且不新增任何标记。

plumbing 自检（零 QEMU；含错 payload / 无哨兵 / 错 canonical / 重复计数
/ 顺序倒置负样本）：

    python3 tools/gui8-smoke.py --self-test
    python3 tools/gui8-smoke.py --dry-run [--image out/berryos.img]
    python3 tools/gui8-smoke.py --dry-run --normal-boot

标记 canon：CLICK/LAYOUTW/LAYOUT 在本相按**精确次数**断言（Boot A
1/1/0，Boot B 0/0/1）；`CLICK ok n=1` 用负向前瞻防 `n=10` 子串假阳性。
批B guifbd 两标记 Boot A 全日志恰一次（one-shot latch 对拍）。QMP 点击前
只认 click ready 状态谓词，不用固定 sleep 兜底。

macOS 纪律：serial 落文件（不依赖 terminal）、QMP 只用 unix socket
（默认零 ambient TCP 端口；--input-path vnc 例外——QEMU 另开 127.0.0.1
VNC 口自动避让分配，走 TCP 形态是判例驳斥快照实验陷阱段结论：unix
vnc.sock 异常关闭而 TCP 口正常）、每 boot fresh blank vars.fd、
SIGTERM/QMP quit 双路收尾、无 Docker/UTM 依赖。SIGTERM/SIGINT/SIGHUP
处理器先停 QEMU 再展开栈（QEMU 以 start_new_session 起，终端的 SIGHUP
够不着它——不接管即留孤儿）；被信号中断的退出码 = 128 + 信号号。
"""
from __future__ import annotations

import argparse
import contextlib
import hashlib
import inspect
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
import threading
import time
import traceback
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# —— 被断言的 launcher 标记（段④ 合并后由 launcher println 单行打出）——
MARK_BERRYBOOT = "BERRYBOOT ok"
MARK_ROOTFS = "ROOTFS ok src=handoff"
# TERMINAL 刀滚新：槽 9→10（n=10 两位形——svcmgr 写面宽度参数化随动）。
MARK_APP_N10 = "APP ok n=10"
MARK_APP_DEMO_UP = "app APPDEMO up"
MARK_APP_DEMO_DEFERRED = "app APPDEMO gui deferred"
MARK_APP_QUIET_UP = "app APPQUIET up"
MARK_LAUNCH = "LAUNCH ok"
MARK_PAGE = "PAGE ok n=2"
MARK_CLICK = "CLICK ok n=1"
MARK_CLICK_ANY = "CLICK ok n="
MARK_LAYOUTW = "LAYOUTW ok"
MARK_LAYOUT = "LAYOUT ok n="
MARK_CLICK_READY = "launcher: click ready"
SEMFRAME_TOKEN = "SEMFRAME"
MARK_SEMFRAME = f"launcher: {SEMFRAME_TOKEN}"
# 串口矩阵可粘在 launcher 前；记录本身须完整，以 LF 或 CRLF 结束。
RE_SEMFRAME = re.compile(re.escape(MARK_SEMFRAME) + r" ([1-9][0-9]{0,19}) ([0-9a-f]{104})\r?\n")
# —— 语义点击目标（GUI 冒烟 P0 元素 → berry semantic-tap 宿主 CLI）——
# 客机在哨兵门内、Done 态样本（点击前末帧，与第 4 条 SEMFRAME 同拍同源）对
# APPDEMO 所在 page0 输入格发的**单条**独立命名回执；宿主解码、独立核对后经
# 真实 subprocess 调用 CLI 注入。与 SEMFRAME 同形（帧号 + 104 hex = 52B P0）
# 而名异、互非子串——#98 的四条回执规则不受扰；常态（无哨兵）零打印。
SEMTARGET_TOKEN = "SEMTARGET"
MARK_SEMTARGET = f"launcher: {SEMTARGET_TOKEN}"
RE_SEMTARGET = re.compile(re.escape(MARK_SEMTARGET) + r" ([1-9][0-9]{0,19}) ([0-9a-f]{104})\r?\n")
# —— 语义全树回执（轮 12「客机全树在线 API」读树首片）——
# 客机在哨兵门内、Done 态样本（点击前末帧，与末条 SEMFRAME/SEMTARGET 同拍
# 同一次 a11y dump）对快照**全部**有效条目逐条打 `launcher: SEMTREE <i>
# <hex104>`，末行 `launcher: SEMTREE end n=<entries> p=<帧号>` 作帧界。宿主
# 验：end 恰一、n 与条目行数一致、n 在 [30,40] 地板/帽内（桌面实需 34）、
# 每条 hex 解码为合法 P0（node 全树唯一、几何在屏内、label ≤32 且 UTF-8）、
# 至少一条含 Activate 且可见（「选节点」面的存在性）、SEMTARGET 的记录必
# 须恰为集合中某一条（同帧同树一致性）。与 SEMFRAME/SEMTARGET 互非子串。
SEMTREE_TOKEN = "SEMTREE"
MARK_SEMTREE = f"launcher: {SEMTREE_TOKEN}"
RE_SEMTREE = re.compile(re.escape(MARK_SEMTREE) + r" ([0-9]+) ([0-9a-f]{104})\r?\n")
RE_SEMTREE_END = re.compile(
    re.escape(MARK_SEMTREE) + r" end n=([0-9]+) p=([1-9][0-9]{0,19})\r?\n"
)
# 全树条目数地板/帽：正常桌面 a11y 实需 34（berry-ui A11Y_MAX=40 注记）。
# 地板 30 容形差、帽 40 = A11Y_MAX；超出即快照或断言面漂移。
SEMTREE_MIN, SEMTREE_MAX = 30, 40
# P0 记录 52B 布局（berry-ui sem::A11yRegion：node/parent u32 + x/y/w/h u16 +
# role/actions/state/label_len u8 + label[32]；RE_SEMFRAME 的验码同式）。
P0_FMT = "<IIHHHHBBBB32s"
# berry-ui a11y 角色/动作/状态位（tools/berry 消费面同源值）：目标格须为按钮、
# 可激活、可见且未禁用（与 CLI plan 门同判据，宿主独立再核一遍）。
A11Y_ROLE_BUTTON = 1
A11Y_ACTION_ACTIVATE = 2
A11Y_STATE_VISIBLE = 1
A11Y_STATE_DISABLED = 4
# semantic-tap CLI 子进程帽（秒）：真连 RFB 真发指针事件；超时即 FAIL，不回退。
SEM_TAP_TIMEOUT_S = 60.0
# 矢量文字的两道门（字体图标线）：系统字库装上了——启动器打出这一行；没有文字退回
# 点阵——图形进程递了字形存储区之后「文字引擎在位却退回点阵」的段数恒为零，一见非零
# 宿主就打 `<进程>: text bitmap fallback n=…`。
MARK_FONT_OK = "launcher: vector font ok"
MARK_TEXT_FALLBACK = "text bitmap fallback"
# 画廊里文字与符号样张的探针行（字体图标线）：appdemo 首帧之后打一次，给样张各节点的屏上位置
# 与字形自检读数（`user/bins/appdemo/src/gallery.rs` 的 `text_probe_line`）。门是两头——读数
# 不缺字、不空白；真屏上样张处有墨、有过渡色（`text_on_screen`）。
MARK_TEXT_PROBE = "appdemo: text probe "
RE_TEXT_PROBE = re.compile(r"^appdemo: text probe (.+)$", re.M)
# 探针读数的下限：三行样张（汉字、中西文混排、小字）合计的字形数；缺字符与空白字都必须是零。
TEXT_GLYPHS_MIN = 60
# 样张处着墨画像的下限，按块：着墨像素、过渡色占着墨的比例、着墨像素里不同颜色的个数、有墨的列段数
# （None = 不要求）。下限取读数的三分之一上下——宿主上同一屏的读数（`user/berry-ui/tests/gallery_text.rs`
# 的画廊首屏两块，下限与这里同值）：汉字一行着墨 5761 像素、过渡色占 46%、211 种颜色、14 段；中西文混排
# 一行 4897、61%、215 种、25 段；小字一行 1467、91%、195 种、28 段。符号单枚只要求「有墨、不止一种颜色、
# 有几处过渡色」——横平竖直的符号（加号）本来就没几处过渡色；一行符号合起来另求和（ICON_ROW_MIN）。
TEXT_INK_MIN: dict[str, tuple[int, float, int, int | None]] = {
    "zh": (1500, 0.15, 40, 9),
    "mixed": (1500, 0.15, 40, 14),
    "small": (400, 0.15, 40, 14),
    "icon": (100, 0.0, 2, None),
}
# 一枚符号至少几处过渡色；一行符号合起来着墨颜色种数之和、过渡色像素数之和的下限。
ICON_MID_MIN = 4
ICON_ROW_MIN = (12, 40)
# 底色至少占样张矩形的多大比例：样张都在画廊的平底上；占得太少说明量到了别处——渐变的壁纸上
# 「过渡色」没有定义，占比一高就假绿，所以 fail closed。
TEXT_BG_SHARE_MIN = 0.45
# 单击三批之间的间隔（秒；QMP 与 RFB 两条注入通路共用）。批间隔进的是客机量到的「按住
# 时长」：gui-inputd 给事件打的时戳取在出队时刻，UI 把 DOWN 到 UP 的时戳差超过 450ms
# （berry-ui 的 LONG_PRESS_NS）判成长按、不再产 Click——按下到抬起的间隔加输入守护两拍
# 收割迟滞之差就是那个差。间隔 0.25s 时 TCG 客机量到 175 到 343ms，离长按阈只剩约
# 100ms，迟滞一抖点击相就红在等 CLICK 上（2026-11-26 实抓：量到 533ms 的一靴打了
# LongPress、没有 CLICK；不含当批内核改动的基线镜像同样复现）。50ms 让名义值落在一两
# 百毫秒以内，给迟滞留出三百毫秒以上。批与批靠 SYN_REPORT 分界，与间隔无关：守护把两批
# 合着收割也照产 DOWN 与 UP（时戳几乎相同，按住时长近零）。
CLICK_BATCH_GAP_S = 0.05
MARK_INPUT_ARMED = "launcher: input poll armed"
# 负向前瞻：`n=10` 不得命中 `n=1`（CLICK 恰一发的期望形态）。
RE_CLICK_N1 = r"CLICK ok n=1(?![0-9])"
# Boot B 读回标记：n 固定 2（canonical 双 cell）。
RE_LAYOUT_N2 = r"LAYOUT ok n=2(?![0-9])"

# —— guifbd one-shot latch 标记（guest.rs 首现打印恰一次）——
# BANDC/BANDR 是批B 带合成打印（带缓存首 seed / 首重放 ≥1 像素）。只进
# Boot A 腿，Boot B / 常态隔离腿不设门（SPEC 裁决：对照腿不要求）。
# WMSUB 在册（wm 订阅私有通道刀复活——批B 曾因共享 wm 队列双消费者应答
# 互截摘牌，私有通道正拓扑落成后回归）：guifbd 经 svcmgr 静默窗代发订阅
# 的私有通道收到首个快照真值即打恰一次（count=0 空表也算面活）。门 = 纯
# 恰一计数零序锚（S4 证 FBSERVE 序锚从未存在且跨通道无协议序）。
MARK_BANDC = "BANDC ok"
# BANDR 打印形带写数后缀（`BANDR ok n=<writes>`），断言取 n= 前缀形。
MARK_BANDR = "BANDR ok n="
MARK_WMSUB = "WMSUB ok"
# appdemo 的建窗、首帧与返回键三行（GUI 根修：建了窗才验得到「窗留在屏上」；返回键 =
# 应用自关，裁决 S1）。
MARK_APP_WINDOW = "appdemo: window wid="
MARK_APP_FIRST_FRAME = "appdemo: first frame"
MARK_APP_BACK = "appdemo: back, closing"
# 启动器离开前台时打的一行（重画桌面之后）：返回键后的拍屏等它，等到与不到都只记。
MARK_FG_LEAVE = "launcher: fg leave"
# 看屏幕：点开后内容带对点开前基线的最小变化占比；出窗后再等多少秒拍第二张；拍屏前等多久；
# 返回键后等启动器离开前台的帽。
SCREEN_OPEN_MIN = 0.30
SCREEN_HOLD_S = 10.0
SCREEN_SETTLE_S = 1.0
BACK_SETTLE_CAP_S = 30.0

# —— 数据盘约定（与 tools/smoke.sh / just desktop 同源）——
DISK_SEAL = b"BERRYOSVBLK!"
SMK_NAME11 = b"GUI8    SMK"
# 哨兵只认 payload magic（文件名可被用户随手创建）；launcher 侧必须比对
# 同一串，harness 建盘也只写这一串。末尾换行是 magic 的一部分。
SMK_MAGIC = b"BERRYOS-GUI8-SMOKE-V1\n"
LAYOUT_NAME11 = b"LAYOUT  JSN"
RESERVED_ZONE = 16

# LAYOUT.JSN 只接受这一份 canonical 字节（109B = berry-layout emit 对
# 默认 APPDEMO+APPQUIET 双 app 注册表的确定性产物）。长度/字节/cells
# 三面任一不符即 FAIL——不再只看「格数」。
LAYOUT_CANONICAL = (
    b'{"schema":1,"cells":[{"app":"APPDEMO","page":0,"row":0,"col":0},'
    b'{"app":"APPQUIET","page":3,"row":0,"col":1}]}'
)
LAYOUT_CELLS_EXPECTED = (
    ("APPDEMO", 0, 0, 0),
    ("APPQUIET", 3, 0, 1),
)
if len(LAYOUT_CANONICAL) != 109:
    raise RuntimeError("LAYOUT canonical 字节数漂移（期望 109）")

if len(LAYOUT_CELLS_EXPECTED) != 2:
    raise RuntimeError("LAYOUT canonical cell 数漂移（期望 2）")

# —— 桌面几何（镜像 berry_guiproto::display_spec 与 appshell::scene::desktop_geometry
#    统一有理数密度公式；屏幕宽高从串口 LAUNCH/FB 行动态解析——800×600 下密度 5/3，
#    状态栏 40、导航带 67、5×2 网格 + dock）——
def _display_geom(w: int, h: int) -> dict:
    from math import gcd
    short = min(w, h)
    twelfths = max(6, min(72, (short * 12 + 180) // 360))
    g = gcd(twelfths, 12)
    num, den = twelfths // g, 12 // g
    vp = lambda v: (v * num + den // 2) // den
    scale3 = lambda v: (v * num + (den * 3) // 2) // (den * 3)
    land = w > h
    status_h = vp(24 if land else 39)
    nav_h = vp(40 if land else 45)
    nav_key = vp(32)
    pitch = scale3(272)
    nav_gap = max(0, pitch - nav_key)
    item = vp(80)
    grid_gap = max(4, scale3(16))
    if land:
        margin = vp(12) * 2
        cols = max(4, min(6, (max(0, w - margin) + grid_gap) // max(1, item + grid_gap)))
        grid_top = vp(24)
        grid_w = cols * item + grid_gap * (cols - 1)
    else:
        cols = 4
        grid_top = max(0, vp(54) - status_h)
        grid_w = max(0, w - vp(12) * 2)
    return {
        "status_h": status_h, "nav_h": nav_h, "nav_key": nav_key, "nav_gap": nav_gap,
        "grid_top": grid_top, "grid_w": grid_w, "item": item, "cols": cols, "grid_gap": grid_gap,
    }


STATUS_H = _display_geom(800, 600)["status_h"]
NAV_KEY_PX = _display_geom(800, 600)["nav_key"]

DEFAULT_CODE = "/opt/homebrew/share/qemu/edk2-aarch64-code.fd"
DEFAULT_VARS = "/opt/homebrew/share/qemu/edk2-arm-vars.fd"


def log(msg: str) -> None:
    print(f"gui8-smoke: {msg}", flush=True)


def warn(msg: str) -> None:
    print(f"gui8-smoke: WARN: {msg}", file=sys.stderr, flush=True)


class SmokeError(RuntimeError):
    """可预期失败（带可选日志路径，main 统一打印尾部）。"""

    def __init__(self, msg: str, log_path: Path | None = None):
        super().__init__(msg)
        self.log_path = Path(log_path) if log_path else None


class MissingMarkers(SmokeError):
    def __init__(self, phase: str, what: str, timeout: float, log_path: Path):
        super().__init__(
            f"{phase}: {timeout:.0f}s 内未等到 {what}", log_path
        )
        self.phase = phase
        self.what = what
        self.timeout = timeout


class SmokeInterrupted(SmokeError):
    """被信号中断——处理器先停 QEMU 再抛，令 finally 得以跑收尾。"""

    def __init__(self, signum: int):
        super().__init__(f"被信号 {signum} 中断")
        self.signum = signum


def tail_text(path: Path, n: int = 60) -> str:
    try:
        data = path.read_bytes()
    except OSError:
        return ""
    # 只取尾部 ~64KiB，避免大日志全量解码。
    chunk = data[-65536:]
    lines = chunk.decode("utf-8", "replace").splitlines()
    out = []
    for line in lines[-n:]:
        # 稳态矩阵是无换行长行——截断免得 fail 输出淹没诊断。
        out.append(line if len(line) <= 400 else line[:400] + " …<truncated>")
    return "\n".join(out)


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for blk in iter(lambda: f.read(1 << 20), b""):
            h.update(blk)
    return h.hexdigest()


# =====================================================================
# 串口日志观察器
# =====================================================================


class LogWatcher:
    """增量读串口文件（QEMU stdout 重定向）——状态谓词轮询，非竞速。"""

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

    def count_re(self, pattern: str) -> int:
        self.poll()
        return len(re.findall(pattern, self.text))

    def has(self, marker: str) -> bool:
        return self.count(marker) > 0

    def wait_until(
        self,
        proc: "subprocess.Popen[bytes]",
        predicate,
        description: str,
        timeout: float,
        phase: str,
    ) -> None:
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
                raise SmokeError(
                    f"{phase}: QEMU 提前退出 rc={rc}（等待 {description}）",
                    self.path,
                )
            now = time.monotonic()
            if now >= deadline:
                raise MissingMarkers(phase, description, timeout, self.path)
            if now - last_report >= 15.0:
                log(
                    f"{phase}: {int(now - started)}s/{timeout:.0f}s 等待 {description}"
                )
                last_report = now
            time.sleep(0.25)

    def wait_markers(
        self,
        proc: "subprocess.Popen[bytes]",
        markers,
        timeout: float,
        phase: str,
    ) -> None:
        markers = list(markers)
        self.wait_until(
            proc,
            lambda t: all(m in t for m in markers),
            ", ".join(markers),
            timeout,
            phase,
        )

    def wait_regex(
        self,
        proc: "subprocess.Popen[bytes]",
        pattern: str,
        timeout: float,
        phase: str,
    ) -> None:
        self.wait_until(
            proc,
            lambda t: re.search(pattern, t) is not None,
            f"正则 /{pattern}/",
            timeout,
            phase,
        )

    def wait_any(
        self,
        proc: "subprocess.Popen[bytes]",
        markers,
        timeout: float,
        phase: str,
    ) -> bool:
        """任一标记出现即 True；超时 False（调用方决定是否回退）。"""
        markers = list(markers)
        deadline = time.monotonic() + timeout
        while True:
            self.poll()
            if any(m in self.text for m in markers):
                return True
            rc = proc.poll()
            if rc is not None:
                raise SmokeError(
                    f"{phase}: QEMU 提前退出 rc={rc}（等待任一 {markers}）",
                    self.path,
                )
            if time.monotonic() >= deadline:
                return False
            time.sleep(0.25)


# =====================================================================
# QMP 客户端（unix socket；不占任何 ambient TCP 端口）
# =====================================================================


class QmpError(SmokeError):
    pass


class QmpClient:
    def __init__(self, path: Path, timeout: float = 15.0):
        self.path = str(path)
        self.sock: socket.socket | None = None
        self.f = None
        # 不传 device：QMP 的 device= 是 QemuConsole 查找键（不是输入设备
        # 选择器）；本拓扑只有 unbound 的 virtio-tablet，广播即它。
        self.device = None
        last: Exception | None = None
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
            raise QmpError(f"QMP 连接失败（{self.path}）：{last}")
        self.f = self.sock.makefile("rw", encoding="utf-8", newline="\n")
        greeting = self._read_json()
        if "QMP" not in greeting:
            raise QmpError(f"QMP greeting 缺失：{greeting!r}")
        self.execute("qmp_capabilities")

    def _read_json(self) -> dict:
        assert self.f is not None
        try:
            line = self.f.readline()
        except (OSError, TimeoutError) as e:
            # 读超时与断流一律走 QmpError（SmokeError 族）：main 的 SmokeError
            # 分支会打串口尾部与现场提示；裸 TimeoutError 只会走通用兜底
            # （traceback、无串口尾部）。屏帧探针把单连接往返放大到数百次，
            # 宿主争用下这一臂可达。
            raise QmpError(f"QMP 读失败（对端无应答或连接已断）：{e!r}") from e
        if not line:
            raise QmpError("QMP EOF（QEMU 已退出？）")
        try:
            return json.loads(line)
        except json.JSONDecodeError as e:
            raise QmpError(f"QMP 非 JSON 行：{line!r}（{e}）") from e

    def execute(self, cmd: str, arguments: dict | None = None):
        assert self.f is not None
        req: dict = {"execute": cmd}
        if arguments is not None:
            req["arguments"] = arguments
        self.f.write(json.dumps(req) + "\n")
        self.f.flush()
        while True:
            msg = self._read_json()
            if "event" in msg:
                continue  # 异步事件静默跳过
            if "error" in msg:
                err = msg["error"] or {}
                desc = err.get("desc", json.dumps(err))
                raise QmpError(f"QMP {cmd} 被拒：{desc}")
            return msg.get("return")

    def input_send(self, events):
        # 省 device 键 = 广播到 unbound handler 链（QEMU ui/input.c:
        # qemu_input_find_handler 第二圈）。device=tab0 会走
        # qemu_console_lookup_by_device_name（console 查找），在 -display none
        # 的 qemu-fixed-text-console 上触发 QEMU 11.0.3 的 QOM 崩溃——勿用。
        return self.execute("input-send-event", {"events": events})

    def click(self, x: float, y: float, w: int, h: int) -> None:
        """三批单击：①abs 定位 ②btn down（带坐标）③btn up。"""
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
        for batch in batches:
            self.input_send(batch)
            time.sleep(CLICK_BATCH_GAP_S)  # 批间隔的上限由来见常量注（非时序断言）

    def screendump(self, path: Path) -> None:
        # 不带 device：取 0 号控制台（本拓扑是 ramfb），就是串口几何那一面。
        self.execute("screendump", {"filename": str(path)})

    def quit(self) -> None:
        try:
            self.execute("quit")
        except (QmpError, OSError):
            pass
        self.close()

    def close(self) -> None:
        try:
            if self.f is not None:
                self.f.close()
        except OSError:
            pass
        try:
            if self.sock is not None:
                self.sock.close()
        except OSError:
            pass
        self.f = None
        self.sock = None


# =====================================================================
# 最小 RFB 客户端（--input-path vnc：VNC 直通注入臂）
# =====================================================================
# 判例驳斥锚（归档考古入口）：
# .agents/research/证据快照/2026-11-20-VNC直通绝对坐标判例驳斥.md
# （提交 9be8d6158）。定谳：well-formed RFB 客户端（发 SetEncodings——
# 浏览器 noVNC 恒发）经 QEMU VNC 直通的 PointerEvent 绝对坐标直达客机；
# QEMU vs->absolute 由 set_encodings 触发 check_pointer_type_change 依
# 设备侧 handler 图置位（virtio-tablet 在席即真）——不发 SetEncodings 的
# 裸客户端走 REL 分支被静默丢弃，正是旧判例观测形态的根源。


class RfbError(SmokeError):
    pass


class RfbClient:
    """input-only 最小 RFB 3.8 客户端——只服务单击注入，不收帧。

    三铁律照抄判例驳斥快照实验陷阱段：①PointerEvent 恰 6B（type+mask+
    u16 x+u16 y）无 pad，多写一字节推歪协议流即被踢；②读侧 leftover 粘包
    缓冲（TCP 合流与分段都不许读歪）；③input-only 不发
    FramebufferUpdateRequest——零推送零排水（快照实验里帧更新不排水即
    输出缓冲超帽被踢；不发请求即结构性免排水）。
    """

    def __init__(self, host: str, port: int, timeout: float = 15.0):
        self.host = host
        self.port = int(port)
        self.sock = socket.create_connection((host, self.port), timeout=timeout)
        self.sock.settimeout(timeout)
        # leftover 粘包缓冲（铁律二）：_read_exact 只从这里割字节。
        self.buf = b""
        self.fb_w = 0
        self.fb_h = 0
        self._handshake()

    def _read_exact(self, n: int) -> bytes:
        while len(self.buf) < n:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise RfbError(
                    f"RFB EOF（还差 {n - len(self.buf)}B——QEMU 已退出或被踢）"
                )
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def _send(self, data: bytes) -> None:
        self.sock.sendall(data)

    def _handshake(self) -> None:
        ver = self._read_exact(12)
        if not ver.startswith(b"RFB 003."):
            raise RfbError(f"RFB 版本行异常：{ver!r}")
        # 客户端回 3.8（QEMU 恒发 003.008；3.3 服务器不在本 rig 面内）。
        self._send(b"RFB 003.008\n")
        n_types = self._read_exact(1)[0]
        if n_types == 0:
            rlen = struct.unpack(">I", self._read_exact(4))[0]
            reason = self._read_exact(min(rlen, 512))
            raise RfbError(f"RFB 服务器拒绝（无安全类型）：{reason!r}")
        types = self._read_exact(n_types)
        if 1 not in types:
            raise RfbError(
                f"RFB 安全类型不含 None(1)（得 {list(types)}）——"
                "只支持无鉴权 VNC（-vnc 勿带 password）"
            )
        self._send(b"\x01")
        result = struct.unpack(">I", self._read_exact(4))[0]
        if result != 0:
            # 3.8 失败面还带 u32 长度 + reason——尽力读出再抛。
            try:
                rlen = struct.unpack(">I", self._read_exact(4))[0]
                reason = self._read_exact(min(rlen, 512))
            except RfbError:
                reason = b""
            raise RfbError(f"RFB 安全握手失败 result={result}：{reason!r}")
        # ClientInit shared=1（不独占——与生产 berry 客户端同形）。
        self._send(b"\x01")
        # ServerInit：u16 宽高 + 16B 像素格式（input-only 不消费）+ 名字。
        self.fb_w, self.fb_h = struct.unpack(">HH", self._read_exact(4))
        self._read_exact(16)
        name_len = struct.unpack(">I", self._read_exact(4))[0]
        if name_len > 4096:
            raise RfbError(f"RFB ServerInit 名字超长 {name_len}")
        self._read_exact(name_len)
        # SetEncodings ×1（RAW）——判例驳斥的实验本体：这一发触发 QEMU
        # check_pointer_type_change 把 vs->absolute 置真，后续 PointerEvent
        # 才走绝对坐标直通 virtio-tablet。注意本消息头自带 1B pad（type+
        # pad+u16 数量+i32 编码），与 PointerEvent 的「恰 6B 无 pad」恰成
        # 对照——两处头格式别写串。
        self._send(b"\x02\x00" + struct.pack(">Hi", 1, 0))

    def pointer(self, mask: int, x: int, y: int) -> None:
        # 铁律一：PointerEvent 恰 6B（type=5+mask+u16 x+u16 y 大端）无 pad
        # ；坐标 = VNC 表面域 u16 直给勿缩放（宿主不做任何客机几何换算）。
        if not (0 <= x <= 65535 and 0 <= y <= 65535):
            raise RfbError(f"RFB PointerEvent 坐标越界：({x},{y})")
        self._send(struct.pack("!BBHH", 5, mask & 0xFF, x, y))

    def click(self, x: int, y: int) -> None:
        # 三发单击：①move 定位 ②左键 down ③up——与 QMP 三批单击同拍
        # （间隔取 CLICK_BATCH_GAP_S，由来见常量注）。QEMU 对每个 PointerEvent 发
        # 绝对 move + 按键差分 + sync，与 QMP 三批等效。
        self.pointer(0, x, y)
        time.sleep(CLICK_BATCH_GAP_S)
        self.pointer(1, x, y)
        time.sleep(CLICK_BATCH_GAP_S)
        self.pointer(0, x, y)

    def close(self) -> None:
        try:
            self.sock.close()
        except OSError:
            pass


def vnc_port_from_qmp(qmp: QmpClient) -> int:
    """query-vnc 探 -vnc 127.0.0.1:N 自动避让后的实口（端口发现不走猜）。"""
    info = qmp.execute("query-vnc") or {}
    if not info.get("enabled"):
        raise RfbError(
            f"query-vnc：VNC 未启用（{info!r}）——vnc 注入路需要 QEMU 挂 -vnc"
        )
    # QEMU 11 端口在 service 键（str 形）；老树 port int 键一并兼容。
    raw = info.get("service") or info.get("port")
    if raw is None:
        raise RfbError(f"query-vnc：缺 service/port 键（{info!r}）")
    try:
        port = int(raw)
    except (TypeError, ValueError) as e:
        raise RfbError(f"query-vnc 端口非法：{raw!r}（{info!r}）") from e
    if not (1 <= port <= 65535):
        raise RfbError(f"query-vnc 端口越界：{port}")
    return port


# =====================================================================
# FAT12 数据盘（mkfat 产物 + 根目录注入 GUI8.SMK / 读回 LAYOUT.JSN）
# =====================================================================


class Fat12Volume:
    """最小 FAT12 读写器——只服务本 rig 的根目录单层文件。

    几何从 BPB 动态解析（bps/spc/rsvd/nfats/root_entries/fat_sz），不硬编
    mkfat 的 4 扇区簇。卷起点 = 保留区 RESERVED_ZONE 扇区（mkfat 默认盘
    布局；BPB hidden 同时记录 16，这里以印章布局为准）。
    """

    def __init__(self, path: Path, reserved_zone: int = RESERVED_ZONE):
        self.path = Path(path)
        self.data = bytearray(self.path.read_bytes())
        self.rz = reserved_zone
        self.vol_off = self.rz * 512
        if len(self.data) < self.vol_off + 512:
            raise SmokeError(f"数据盘过短：{self.path}")
        v = self.data[self.vol_off :]
        if v[510:512] != b"\x55\xaa":
            raise SmokeError(f"卷 boot 签名缺失（{self.path}）")
        self.bps = struct.unpack_from("<H", v, 11)[0]
        self.spc = v[13]
        self.reserved = struct.unpack_from("<H", v, 14)[0]
        self.nfats = v[16]
        self.root_entries = struct.unpack_from("<H", v, 17)[0]
        self.total16 = struct.unpack_from("<H", v, 19)[0]
        self.fat_sz = struct.unpack_from("<H", v, 22)[0]
        self.total32 = struct.unpack_from("<I", v, 32)[0]
        self.total = self.total16 or self.total32
        if not (self.bps and self.spc and self.reserved and self.nfats and self.fat_sz):
            raise SmokeError(f"BPB 几何非法（{self.path}）")
        self.root_secs = (self.root_entries * 32 + self.bps - 1) // self.bps
        self.fat1_off = self.vol_off + self.reserved * self.bps
        self.root_off = self.vol_off + (
            self.reserved + self.nfats * self.fat_sz
        ) * self.bps
        self.data_start = self.reserved + self.nfats * self.fat_sz + self.root_secs
        self.clusters = (self.total - self.data_start) // self.spc
        if self.clusters <= 0:
            raise SmokeError(f"卷簇数为 0（{self.path}）")
        self.cluster_bytes = self.spc * self.bps
        fat_len = self.fat_sz * self.bps
        self.fat = bytearray(self.data[self.fat1_off : self.fat1_off + fat_len])

    # —— FAT12 12 位紧包（与 tools/mkfat.py fat12_set 同编码）——
    def _fat_get(self, n: int) -> int:
        off = n * 3 // 2
        if n % 2 == 0:
            return self.fat[off] | ((self.fat[off + 1] & 0x0F) << 8)
        return (self.fat[off] >> 4) | (self.fat[off + 1] << 4)

    def _fat_set(self, n: int, val: int) -> None:
        off = n * 3 // 2
        if n % 2 == 0:
            self.fat[off] = val & 0xFF
            self.fat[off + 1] = (self.fat[off + 1] & 0xF0) | ((val >> 8) & 0x0F)
        else:
            self.fat[off] = (self.fat[off] & 0x0F) | ((val & 0x0F) << 4)
            self.fat[off + 1] = (val >> 4) & 0xFF

    def _cluster_off(self, clus: int) -> int:
        return self.vol_off + (self.data_start + (clus - 2) * self.spc) * self.bps

    def _commit_fats(self) -> None:
        fat_len = len(self.fat)
        for i in range(self.nfats):
            off = self.fat1_off + i * self.fat_sz * self.bps
            self.data[off : off + fat_len] = self.fat

    def _write(self) -> None:
        self._commit_fats()
        self.path.write_bytes(self.data)

    def _iter_root(self):
        for i in range(self.root_entries):
            off = self.root_off + i * 32
            entry = self.data[off : off + 32]
            if entry[0] == 0x00:
                break
            yield off, entry

    def _find_root(self, name11: bytes):
        for off, entry in self._iter_root():
            if entry[0] == 0xE5:
                continue
            if entry[11] == 0x08:  # 卷标
                continue
            if bytes(entry[0:11]) == name11:
                first = struct.unpack_from("<H", entry, 26)[0]
                size = struct.unpack_from("<I", entry, 28)[0]
                return off, entry, first, size
        return None

    def list_root(self):
        out = []
        for _, entry in self._iter_root():
            if entry[0] == 0xE5 or entry[11] == 0x08:
                continue
            out.append(bytes(entry[0:11]).decode("ascii", "replace"))
        return out

    def read_file(self, name11: bytes) -> bytes | None:
        found = self._find_root(name11)
        if found is None:
            return None
        _, _, first, size = found
        if size == 0:
            return b""
        chunks = []
        clus = first
        guard = 0
        while 2 <= clus < 0xFF8 and guard < 100000:
            off = self._cluster_off(clus)
            chunks.append(bytes(self.data[off : off + self.cluster_bytes]))
            nxt = self._fat_get(clus)
            if nxt == 0 or nxt >= 0xFF8:
                break
            if nxt == clus:
                raise SmokeError(f"FAT12 自环 clus={clus}（{self.path}）")
            clus = nxt
            guard += 1
        blob = b"".join(chunks)
        if len(blob) < size:
            raise SmokeError(
                f"FAT12 文件链过短 {name11!r}: {len(blob)}<{size}（{self.path}）"
            )
        return blob[:size]

    def _alloc_chain(self, nbytes: int):
        nclus = max(1, (nbytes + self.cluster_bytes - 1) // self.cluster_bytes)
        free = [
            n for n in range(2, self.clusters + 2) if self._fat_get(n) == 0
        ]
        if len(free) < nclus:
            raise SmokeError(
                f"FAT12 空闲簇不足：需 {nclus}，余 {len(free)}（{self.path}）"
            )
        chain = free[:nclus]
        for i, c in enumerate(chain[:-1]):
            self._fat_set(c, chain[i + 1])
        self._fat_set(chain[-1], 0xFFF)
        return chain

    def add_file(self, name11: bytes, content: bytes) -> None:
        if len(name11) != 11:
            raise SmokeError(f"8.3 名长度非 11：{name11!r}")
        if self._find_root(name11) is not None:
            raise SmokeError(f"FAT12 文件已存在：{name11!r}")
        slot = None
        for i in range(self.root_entries):
            off = self.root_off + i * 32
            if self.data[off] in (0x00, 0xE5):
                slot = off
                break
        if slot is None:
            raise SmokeError(f"FAT12 根目录已满（{self.path}）")
        chain = self._alloc_chain(len(content))
        padded = content + b"\x00" * (len(chain) * self.cluster_bytes - len(content))
        for i, clus in enumerate(chain):
            off = self._cluster_off(clus)
            self.data[off : off + self.cluster_bytes] = padded[
                i * self.cluster_bytes : (i + 1) * self.cluster_bytes
            ]
        entry = bytearray(32)
        entry[0:11] = name11
        entry[11] = 0x20  # archive
        struct.pack_into("<H", entry, 22, 0x0000)  # time
        struct.pack_into("<H", entry, 24, 0x5021)  # date 2020-01-01
        struct.pack_into("<H", entry, 26, chain[0])
        struct.pack_into("<I", entry, 28, len(content))
        self.data[slot : slot + 32] = entry
        self._write()


def create_data_disk(path: Path, *, with_smoke: bool = True) -> None:
    """mkfat 默认 FAT12 盘 + LBA0 印章；with_smoke 时根目录写精确哨兵。"""
    path = Path(path)
    if path.exists():
        raise SmokeError(f"数据盘已存在（拒绝覆盖）：{path}")
    mkfat = ROOT / "tools" / "mkfat.py"
    if not mkfat.is_file():
        raise SmokeError(f"缺 mkfat：{mkfat}")
    p = subprocess.run(
        [sys.executable, str(mkfat), str(path)],
        cwd=str(ROOT),
        capture_output=True,
        text=True,
    )
    if p.returncode != 0:
        raise SmokeError(
            f"mkfat 失败 rc={p.returncode}：{p.stderr.strip() or p.stdout.strip()}"
        )
    with path.open("r+b") as f:
        f.seek(0)
        f.write(DISK_SEAL)
    if with_smoke:
        Fat12Volume(path).add_file(SMK_NAME11, SMK_MAGIC)
    verify_data_disk(path, expect_smoke=with_smoke)


def verify_data_disk(path: Path, *, expect_smoke: bool = True) -> None:
    """校验印章 + 哨兵 payload；expect_smoke=False 用于常态隔离 boot。

    文件名存在不算数：payload 必须逐字节等于 ``SMK_MAGIC``。缺席/错
    payload 一律 fail closed（用户自造 GUI8.SMK 不得打开冒烟支路）。
    """
    path = Path(path)
    if not path.is_file():
        raise SmokeError(f"数据盘缺席：{path}")
    with path.open("rb") as f:
        seal = f.read(len(DISK_SEAL))
    if seal != DISK_SEAL:
        raise SmokeError(f"数据盘 LBA0 印章缺失/不符：{seal!r}（{path}）")
    vol = Fat12Volume(path)
    got = vol.read_file(SMK_NAME11)
    if expect_smoke:
        if got is None:
            raise SmokeError(
                f"GUI8.SMK 缺席（哨兵不存在，拒绝进冒烟支路）：{path}"
            )
        if got != SMK_MAGIC:
            raise SmokeError(
                f"GUI8.SMK payload 非精确 magic：{got!r} != {SMK_MAGIC!r}"
                f"（{path}）"
            )
    elif got is not None:
        raise SmokeError(
            f"常态隔离盘不应有 GUI8.SMK：{got!r}（{path}）"
        )


def read_layout_canonical(path: Path) -> list:
    """读回 LAYOUT.JSN：恰 109 canonical bytes + 精确双 cell。

    不再是「只数 cells」：长度/逐字节/语义三面全等才返回，任何偏差
    抛 SmokeError（fail closed）。
    """
    return _read_layout_exact(
        path, LAYOUT_CANONICAL, LAYOUT_CELLS_EXPECTED, "canonical"
    )


def _read_layout_exact(
    path: Path, payload: bytes, cells_expected: tuple, label: str
) -> list:
    vol = Fat12Volume(path)
    blob = vol.read_file(LAYOUT_NAME11)
    if blob is None:
        raise SmokeError(f"LAYOUT.JSN 缺席（{path}）")
    if len(blob) != len(payload):
        raise SmokeError(
            f"LAYOUT.JSN[{label}] 长度 {len(blob)} != 期望 {len(payload)}"
        )
    if blob != payload:
        raise SmokeError(
            f"LAYOUT.JSN[{label}] 非精确字节：{blob!r} != {payload!r}"
        )
    try:
        obj = json.loads(blob.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as e:
        raise SmokeError(f"LAYOUT.JSN 非法 JSON：{e}（{path}）") from e
    cells = obj.get("cells") if isinstance(obj, dict) else None
    if not isinstance(cells, list):
        raise SmokeError(f"LAYOUT.JSN 缺 cells 数组（{path}）")
    got = []
    for c in cells:
        if not isinstance(c, dict) or set(c) != {"app", "page", "row", "col"}:
            raise SmokeError(f"LAYOUT.JSN cell 形态非法：{c!r}（{path}）")
        got.append((c["app"], c["page"], c["row"], c["col"]))
    if tuple(got) != cells_expected:
        raise SmokeError(
            f"LAYOUT.JSN[{label}] cells {got!r} != {cells_expected!r}"
        )
    return cells


def write_layout_for_selftest(
    path: Path, payload: bytes = LAYOUT_CANONICAL
) -> list:
    """自检用：向无 LAYOUT 的盘注入指定 payload 并走 canonical 读回。"""
    Fat12Volume(path).add_file(LAYOUT_NAME11, payload)
    return read_layout_canonical(path)


# =====================================================================
# 几何 / QEMU 命令 / Boot 生命周期
# =====================================================================


def cell0_center(w: int, h: int) -> tuple[int, int]:
    """cell(0,0) 中心（按统一显示模型从屏幕宽高动态推算，800×600 下为 (115, 146)）。"""
    g = _display_geom(w, h)
    x0 = (w - g["grid_w"]) // 2
    cell_w = max(1, (g["grid_w"] - (g["cols"] - 1) * g["grid_gap"]) // g["cols"])
    return x0 + cell_w // 2, g["status_h"] + g["grid_top"] + g["item"] // 2


def back_center(w: int, h: int) -> tuple[int, int]:
    """back 键（nav.back）中心——按统一显示模型动态推算（800×600 下为 (248, 566)）。"""
    g = _display_geom(w, h)
    bar_w = g["nav_key"] * 3 + g["nav_gap"] * 2
    x0 = (w - bar_w) // 2
    return x0 + g["nav_key"] // 2, h - g["nav_h"] // 2


RE_LAUNCH_GEOM = re.compile(r"LAUNCH v=\d+ wmax=\d+ (\d+)x(\d+)")
RE_FB_GEOM = re.compile(r"FB ok (\d+)x(\d+)")


def geometry_from_log(watcher: LogWatcher) -> tuple[int, int, str]:
    watcher.poll()
    for rx, name in ((RE_LAUNCH_GEOM, "LAUNCH"), (RE_FB_GEOM, "FB")):
        m = rx.search(watcher.text)
        if m:
            return int(m.group(1)), int(m.group(2)), m.group(0)
    return 800, 600, "fallback 800x600"


# —— 看屏幕（GUI 根修第二轮）：变化占比与 PPM 读写借 gui-prod-smoke 的同一份定义 ——
_PROD = None


def prod_smoke():
    """按路径装入 tools/gui-prod-smoke.py（文件名带连字符，不能 import）：read_ppm、changed_ratio、
    ppm_to_png 三件单源于它——「变化像素 = 矩形内任一通道差大于 16」在两道门里是同一个定义。"""
    global _PROD
    if _PROD is None:
        import importlib.util

        spec = importlib.util.spec_from_file_location("gui_prod_smoke", ROOT / "tools" / "gui-prod-smoke.py")
        assert spec is not None and spec.loader is not None
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        _PROD = mod
    return _PROD


def content_rect(w: int, h: int) -> tuple[int, int, int, int]:
    """内容带：状态栏之下、导航带之上（应用窗的有效矩形，appdemo: window wid= 的 eff）。"""
    g = _display_geom(w, h)
    return (0, g["status_h"], w, max(1, h - g["status_h"] - g["nav_h"]))


def screen_shot(boot: "Boot", tag: str) -> tuple[int, int, bytes]:
    """QMP screendump 一张到 run 目录的 shot-<tag>.ppm，读回（宽、高、像素）。"""
    assert boot.qmp is not None
    ppm = boot.run_dir / f"shot-{tag}.ppm"
    boot.qmp.screendump(ppm)
    return prod_smoke().read_ppm(ppm)


def baseline_shot(boot: "Boot", w: int, h: int) -> tuple[int, int, bytes]:
    """点开前的基线帧（看屏幕的参照）；尺寸要对上串口几何，对不上就是截屏面不对，fail closed。"""
    base = screen_shot(boot, "base")
    if base[:2] != (w, h):
        raise SmokeError(
            f"boot {boot.phase}: 基线截屏 {base[0]}x{base[1]} != 串口几何 {w}x{h}",
            boot.log_path,
        )
    log(f"boot {boot.phase}: 基线 {w}x{h}，内容带 {content_rect(w, h)}")
    return base


def open_and_hold(
    boot: "Boot", base_shot, rect, click_timeout: float
) -> tuple[float, float]:
    """看屏幕（GUI 根修第二轮）：等到 appdemo: first frame，等一拍（SCREEN_SETTLE_S，让首帧落到屏上）拍一张，
    内容带对基线变化占比 ≥ SCREEN_OPEN_MIN 才算窗上了屏；再等 SCREEN_HOLD_S 秒拍一张，仍 ≥ SCREEN_OPEN_MIN 才算
    窗留在屏上。返回 (出窗占比, 留屏占比)；任一张不够就红（标记齐了画面被桌面盖回、「点开就闪退」，只有屏幕看得见）。"""
    boot.log.wait_until(
        boot.proc,
        lambda t: MARK_APP_FIRST_FRAME in t,
        MARK_APP_FIRST_FRAME,
        click_timeout,
        f"boot {boot.phase} screen",
    )
    time.sleep(SCREEN_SETTLE_S)
    r_open = verify_screen_open(base_shot, screen_shot(boot, "app"), rect, boot.log_path)
    log(f"boot {boot.phase}: 出窗——内容带对基线变化占比 {r_open:.4f} ≥ {SCREEN_OPEN_MIN}")
    time.sleep(SCREEN_HOLD_S)
    r_hold = verify_screen_open(base_shot, screen_shot(boot, "hold"), rect, boot.log_path)
    log(f"boot {boot.phase}: 留屏——{SCREEN_HOLD_S:.0f} 秒后内容带对基线变化占比 {r_hold:.4f} ≥ {SCREEN_OPEN_MIN}")
    return r_open, r_hold


def verify_screen_open(base, shot, rect, log_path: Path | None = None) -> float:
    """点开后的内容带对点开前的基线变化占比 ≥ SCREEN_OPEN_MIN（窗上了屏）；返回占比。"""
    r = prod_smoke().changed_ratio(base, shot, rect)
    if not (r >= SCREEN_OPEN_MIN):
        raise SmokeError(
            f"boot A screen: 内容带 {rect} 对点开前的基线变化占比 {r:.4f} < {SCREEN_OPEN_MIN}"
            "——窗没上屏（标记齐了、画面还是桌面）",
            log_path,
        )
    return r


def _shots_to_png(run_dir: Path) -> None:
    """run 目录里拍到的截屏 PPM 全部转 PNG（证据件），草稿 PPM 删掉。"""
    for p in sorted(run_dir.glob("shot-*.ppm")):
        if prod_smoke().ppm_to_png(p, p.with_suffix(".png")):
            p.unlink()


def verify_app_markers(text: str, log_path: Path | None = None) -> None:
    """appdemo 两行至少各 1：建窗（appdemo: window wid=）与返回键自关（appdemo: back, closing）。"""
    for needle in (MARK_APP_WINDOW, MARK_APP_BACK):
        n = text.count(needle)
        if n < 1:
            raise SmokeError(f"boot A click: {needle!r} 出现 {n} 次 < 1（没建窗 / 没收到返回键）", log_path)


# =====================================================================
# 标记精确计数 / 顺序断言（纯函数；--self-test 直接覆盖负样本）
# =====================================================================


def _require_exact_count(
    text: str,
    needle: str,
    expected: int,
    phase: str,
    log_path: Path | None = None,
) -> None:
    got = text.count(needle)
    if got != expected:
        raise SmokeError(
            f"{phase}: {needle!r} 出现 {got} 次 != 期望 {expected}",
            log_path,
        )


def _require_pos_after(
    text: str,
    needle: str,
    anchor: int,
    phase: str,
    log_path: Path | None = None,
) -> None:
    pos = text.find(needle)
    if pos < 0:
        raise SmokeError(f"{phase}: 缺 {needle!r}", log_path)
    if pos <= anchor:
        raise SmokeError(
            f"{phase}: {needle!r} 早于 click ready（pos={pos} <= {anchor}）",
            log_path,
        )


def verify_semdispatch_form_gate():
    """轮12三片加固：SMK 不足以开启 SEMDISPATCH，生产形优先拒绝。

    这是输入门的离线 oracle，和 launcher 的 `smoke && !prod_form` 同构：
    prod_form 下哨兵逐字节走普通输入，不输出 SEMDISPATCH；普通键也不丢。
    """
    def feed(smoke, prod_form, data):
        enabled = smoke and not prod_form
        if enabled and data == b"SEMDISPATCH 2\\n":
            return ["SEMDISPATCH"], b"", 1
        return [], data, 0

    sentinel = b"SEMDISPATCH 2\\n"
    out, normal, consumed = feed(True, False, sentinel)
    if out != ["SEMDISPATCH"] or normal or consumed != 1:
        raise SmokeError("semdispatch gate: smoke positive oracle failed")
    out, normal, consumed = feed(True, True, sentinel)
    if out or normal != sentinel or consumed:
        raise SmokeError("semdispatch gate: production form swallowed sentinel")
    ordinary = b"a\\n"
    out, normal, consumed = feed(True, True, ordinary)
    if out or normal != ordinary or consumed:
        raise SmokeError("semdispatch gate: production form swallowed ordinary input")
    out, normal, consumed = feed(False, False, sentinel)
    if out or normal != sentinel or consumed:
        raise SmokeError("semdispatch gate: normal form swallowed sentinel")


def verify_presented_semantics(text: str) -> list[int]:
    """就绪时和停机后共用：只许 click ready 前有四条完整的 P0 页锚回执。"""
    ready = text.find(MARK_CLICK_READY)
    if ready < 0:
        raise SmokeError("semantic frames: missing click-ready boundary")
    # 先查裸名再解码，避免正则跳过坏前缀、缺空格或同一行粘连的残片。
    if text.find(SEMFRAME_TOKEN, ready) >= 0:
        raise SmokeError("semantic frames: SEMFRAME receipt emitted after click ready")
    count = text.count(SEMFRAME_TOKEN, 0, ready)
    if count != 4:
        raise SmokeError(f"semantic frames: expected four receipts, got {count}")
    marks = RE_SEMFRAME.findall(text, 0, ready)
    if len(marks) != count:
        raise SmokeError("semantic frames: malformed receipt")
    seqs, ids = [], []
    for (seq, payload), page in zip(marks, (0, 1, 2, 0)):
        sequence = int(seq)
        if sequence >= (1 << 64):
            raise SmokeError("semantic frames: frame sequence exceeds u64")
        record = bytes.fromhex(payload)
        node, parent, _, _, width, height, _, _, _, length, label = struct.unpack("<IIHHHHBBBB32s", record)
        if node == 0 or node == parent or not width or not height or length != 6 or label != f"page {page}".encode() + bytes(26):
            raise SmokeError(f"semantic frames: invalid page {page} anchor")
        seqs.append(sequence)
        ids.append(node)
    if seqs[0] != 1 or any(a >= b for a, b in zip(seqs, seqs[1:])):
        raise SmokeError("semantic frames: frame receipts not increasing from first present")
    if ids[0] != ids[-1] or len(set(ids[:3])) != 3:
        raise SmokeError("semantic frames: unexpected reused or unstable page anchor")
    return seqs


def verify_semantic_target(
    text: str,
    w: int,
    h: int,
    sem_seqs: list[int],
    log_path: Path | None = None,
) -> dict:
    """语义点击目标（SEMTARGET）验收：与 #98 SEMFRAME 同形的两头门（独立命名
    独立计数，四条页锚规则不动）——click ready 前恰一条完整回执（目标唯一），
    就绪后任何 `SEMTARGET`（含残片/坏 hex/无行尾）即 FAIL（最终拒绝晚到数据
    ）；帧号 == 末条 SEMFRAME（客机同拍同源，即点击前末帧）；解码后独立核对
    （不拿记录自述当真）：节点非零且不与父重合、52B 形态合法、标签 UTF-8、
    role == ROLE_BUTTON、含 Activate 且可见未禁用、矩形界内非零、**UI cell0
    独立几何**——中心 == cell0_center(w, h)。返回构造 CLI 输入所需的字段字典。
    """
    ready = text.find(MARK_CLICK_READY)
    if ready < 0:
        raise SmokeError("semantic target: missing click-ready boundary", log_path)
    # 先查裸名再解码，避免正则跳过坏前缀、缺空格或同一行粘连的残片。
    if text.find(SEMTARGET_TOKEN, ready) >= 0:
        raise SmokeError("semantic target: SEMTARGET receipt emitted after click ready", log_path)
    count = text.count(SEMTARGET_TOKEN, 0, ready)
    if count != 1:
        raise SmokeError(
            f"semantic target: expected exactly one receipt, got {count}", log_path
        )
    marks = RE_SEMTARGET.findall(text, 0, ready)
    if len(marks) != 1:
        raise SmokeError("semantic target: malformed receipt", log_path)
    frame = int(marks[0][0])
    if frame >= (1 << 64):
        raise SmokeError("semantic target: frame sequence exceeds u64", log_path)
    if not sem_seqs or frame != sem_seqs[-1]:
        last = sem_seqs[-1] if sem_seqs else None
        raise SmokeError(
            f"semantic target: frame {frame} != 点击前末帧（末条 SEMFRAME 的帧号 {last}）",
            log_path,
        )
    record = bytes.fromhex(marks[0][1])
    node, parent, x, y, rw, rh, role, actions, state, label_len, label32 = struct.unpack(P0_FMT, record)
    if node == 0 or node == parent:
        raise SmokeError("semantic target: invalid node anchor", log_path)
    if label_len > 32 or any(label32[label_len:]):
        raise SmokeError("semantic target: malformed P0 label", log_path)
    try:
        label = label32[:label_len].decode("utf-8")
    except UnicodeDecodeError as e:
        raise SmokeError(f"semantic target: P0 label is not UTF-8: {e}", log_path) from e
    if role != A11Y_ROLE_BUTTON:
        raise SmokeError(
            f"semantic target: role {role} != ROLE_BUTTON({A11Y_ROLE_BUTTON})",
            log_path,
        )
    if not actions & A11Y_ACTION_ACTIVATE:
        raise SmokeError("semantic target: target does not declare Activate", log_path)
    if not state & A11Y_STATE_VISIBLE:
        raise SmokeError("semantic target: target is not visible", log_path)
    if state & A11Y_STATE_DISABLED:
        raise SmokeError("semantic target: target is disabled", log_path)
    if not rw or not rh:
        raise SmokeError("semantic target: zero extents", log_path)
    if x + rw > w or y + rh > h:
        raise SmokeError(
            f"semantic target: rect ({x},{y},{rw}x{rh}) outside screen {w}x{h}",
            log_path,
        )
    cx, cy = cell0_center(w, h)
    if (x + rw // 2, y + rh // 2) != (cx, cy):
        raise SmokeError(
            f"semantic target: cell0 独立几何不符——P0 中心 "
            f"({x + rw // 2},{y + rh // 2}) != 统一显示模型 cell(0,0) 中心 ({cx},{cy})",
            log_path,
        )
    return {
        "frame": frame,
        "record": record,
        "node_id": node,
        "parent_id": parent,
        "x": x,
        "y": y,
        "w": rw,
        "h": rh,
        "role": role,
        "actions": actions,
        "state": state,
        "label": label,
    }


def verify_semantic_tree(text: str, w: int, h: int, sem_seqs: list[int],
                         target_record: bytes | None = None,
                         log_path: Path | None = None) -> int:
    """语义全树回执（SEMTREE）验收：轮 12 读树首片。

    click ready 前恰一组条目行 + 恰一行 end 帧界；就绪后任何 `SEMTREE`
    （含残片/坏 hex/无行尾）即 FAIL。每条 hex 解码为 52B P0 记录并独立
    核对：node_id 全树唯一且非零不与父重合、几何 (x+w, y+h) 在靴形屏内、
    label_len ≤ 32 且尾部零、label 为 UTF-8；至少一条 actions 含 Activate
    且 state 可见（「选节点」面存在性）；end 帧号 == 末条 SEMFRAME 的帧
    号（客机同拍同源，即点击前末帧）；n 与条目行数一致且在 [30,40] 地
    板/帽内。若给出 target_record（SEMTARGET 解码后的 52B），须恰为集合
    中某一条——同帧同树一致性。返回 n（条目数）。
    """
    ready = text.find(MARK_CLICK_READY)
    if ready < 0:
        raise SmokeError("semantic tree: missing click-ready boundary", log_path)
    if text.find(SEMTREE_TOKEN, ready) >= 0:
        raise SmokeError("semantic tree: SEMTREE receipt emitted after click ready", log_path)
    # 条目行与 end 行共用裸名计数（先查裸名再解码，防残片逃逸）。
    count = text.count(SEMTREE_TOKEN, 0, ready)
    marks = RE_SEMTREE.findall(text, 0, ready)
    ends = RE_SEMTREE_END.findall(text, 0, ready)
    if len(ends) != 1:
        raise SmokeError(
            f"semantic tree: expected exactly one end boundary, got {len(ends)}", log_path
        )
    n, frame = int(ends[0][0]), int(ends[0][1])
    # end 行本身带序号槽「end」不是十进制数——RE_SEMTREE 不匹配 end 行。
    if len(marks) != n:
        raise SmokeError(
            f"semantic tree: end n={n} != 实际条目行数 {len(marks)}", log_path
        )
    if count != n + 1:
        raise SmokeError(
            f"semantic tree: 裸名计数 {count} != 条目+end {n + 1}（残片/坏行）",
            log_path,
        )
    if not (SEMTREE_MIN <= n <= SEMTREE_MAX):
        raise SmokeError(
            f"semantic tree: n={n} 不在 [{SEMTREE_MIN},{SEMTREE_MAX}] 地板/帽内（实际行数 {len(marks)}）",
            log_path,
        )
    if not sem_seqs or frame != sem_seqs[-1]:
        last = sem_seqs[-1] if sem_seqs else None
        raise SmokeError(
            f"semantic tree: end 帧号 {frame} != 点击前末帧（末条 SEMFRAME 的帧号 {last}）",
            log_path,
        )
    nodes, records = set(), []
    activate_visible = False
    for i, (idx, payload) in enumerate(marks):
        if int(idx) != i:
            raise SmokeError(
                f"semantic tree: 条目序号 {idx} != 期望 {i}（缺行/乱序）", log_path
            )
        record = bytes.fromhex(payload)
        node, parent, x, y, rw, rh, role, actions, state, label_len, label32 = struct.unpack(
            P0_FMT, record
        )
        if node == 0 or node == parent:
            raise SmokeError(f"semantic tree: 条目 {i} 节点锚非法", log_path)
        if node in nodes:
            raise SmokeError(f"semantic tree: node {node} 在条目 {i} 重复", log_path)
        nodes.add(node)
        if not rw or not rh:
            raise SmokeError(f"semantic tree: 条目 {i} 零尺寸", log_path)
        if x + rw > w or y + rh > h:
            raise SmokeError(
                f"semantic tree: 条目 {i} 矩形 ({x},{y},{rw}x{rh}) 出屏 {w}x{h}",
                log_path,
            )
        if label_len > 32 or any(label32[label_len:]):
            raise SmokeError(f"semantic tree: 条目 {i} 标签形态坏", log_path)
        try:
            label32[:label_len].decode("utf-8")
        except UnicodeDecodeError as e:
            raise SmokeError(f"semantic tree: 条目 {i} 标签非 UTF-8: {e}", log_path) from e
        if actions & A11Y_ACTION_ACTIVATE and state & A11Y_STATE_VISIBLE:
            activate_visible = True
        records.append(record)
    if not activate_visible:
        raise SmokeError("semantic tree: 无任何含 Activate 且可见的条目（选节点面缺席）", log_path)
    if target_record is not None and target_record not in records:
        raise SmokeError("semantic tree: SEMTARGET 记录不在全树集合中（同帧同树不一致）", log_path)
    return n


def _semantic_tap_files(run_dir: Path, target: dict, w: int, h: int, port: int) -> tuple[Path, Path]:
    """临时显式 run 目录四件套（meta.json / vnc.port / 有界 P0 / 完整期望）。

    P0 = 真实客机回传的一条 52B 记录（不重新编码）；期望 = 经校验的字段
    独立构造的完整 `berry.semantic-snapshot.v1` 对象——两份都由本 rig 写、
    CLI 只读。display_mode 用 fw_cfg 同源串形（`WxH@60`——CLI 侧解析 @ 后缀
    不消费）；vnc.port = QMP query-vnc 查得的本机实口。
    """
    run_dir.mkdir(parents=True, exist_ok=True)
    (run_dir / "meta.json").write_text(
        json.dumps({"display_mode": f"{w}x{h}@60"}), encoding="utf-8"
    )
    (run_dir / "vnc.port").write_text(str(port), encoding="utf-8")
    record = target["record"]
    if len(record) != 52:
        raise SmokeError(f"semantic tap: P0 记录 {len(record)}B != 52B（有界破缺）")
    p0 = run_dir / "ui.p0"
    p0.write_bytes(record)
    expect = {
        "v": 1, "t": "semantic_snapshot", "schema": "berry.semantic-snapshot.v1",
        "source": "offline-file",
        "regions": [{
            "node_id": target["node_id"], "parent_id": target["parent_id"],
            "x": target["x"], "y": target["y"], "w": target["w"], "h": target["h"],
            "role": target["role"], "actions": target["actions"],
            "state": target["state"], "label": target["label"],
        }],
    }
    expect_path = run_dir / "expect.json"
    expect_path.write_text(json.dumps(expect), encoding="utf-8")
    return p0, expect_path


def _semantic_tap_click(boot: "Boot", target: dict, w: int, h: int, cli: str) -> None:
    """语义点击注入（--semantic-tap-cli）：真实 subprocess 调用 berry semantic-tap。

    - 端口发现不走猜：query-vnc 探 QEMU `-vnc 127.0.0.1:0` 自动避让后的本机
      实口写进临时 run 目录的 vnc.port（须 --input-path vnc 联用的原因——
      QEMU 得挂着 VNC，CLI 才有 RFB 可连）。
    - 真实调用（无 --dry-run = 真连 RFB 真发指针事件）：CLI 自带 RFB 握手尺寸
      门与目标资格门；宿主对**结构化响应**验收（schema/status=sent/x,y ==
      独立几何中心/screen == 串口几何/node_id/guest_confirmed 与
      frame_confirmed 恒 false）。`sent` 只证宿主已写出两条指针事件——**客机
      执行仍由 CLICK/APPDEMO up/出窗/返回键标记面断，不拿发送当执行**。
    - 任何失败（起不来/非零退出/坏 JSON/响应漂移/超时）立即 FAIL——
      **不回退坐标或 QMP 注入**。
    """
    assert boot.qmp is not None
    port = vnc_port_from_qmp(boot.qmp)
    run_dir = boot.run_dir / "sem-tap"
    p0, expect_path = _semantic_tap_files(run_dir, target, w, h, port)
    cmd = [
        cli, "semantic-tap",
        "--run", str(run_dir),
        "--input", str(p0),
        "--expect", str(expect_path),
        "--node-id", str(target["node_id"]),
        "--json",
    ]
    log(
        f"boot {boot.phase}: 语义点击注入——真实调用 subprocess：{shlex.join(cmd)}"
        f"（vnc.port={port}，display_mode={w}x{h}@60）"
    )
    try:
        proc = subprocess.run(
            cmd, capture_output=True, text=True, timeout=SEM_TAP_TIMEOUT_S
        )
    except subprocess.TimeoutExpired as e:
        raise SmokeError(
            f"boot {boot.phase}: semantic-tap CLI {SEM_TAP_TIMEOUT_S:.0f}s 未归"
            "（不回退坐标或 QMP 注入）",
            boot.log_path,
        ) from e
    except OSError as e:
        raise SmokeError(
            f"boot {boot.phase}: semantic-tap CLI 起不来：{e}", boot.log_path
        ) from e
    out = (proc.stdout or "").strip()
    if proc.returncode != 0:
        raise SmokeError(
            f"boot {boot.phase}: semantic-tap CLI 退出码 {proc.returncode}"
            f"（不回退坐标或 QMP 注入）：{(proc.stderr or out)[:400]}",
            boot.log_path,
        )
    lines = [ln for ln in out.splitlines() if ln.strip()]
    if len(lines) != 1:
        raise SmokeError(
            f"boot {boot.phase}: semantic-tap CLI 输出须恰一行 JSON，实得 {len(lines)} 行",
            boot.log_path,
        )
    try:
        resp = json.loads(lines[0])
    except json.JSONDecodeError as e:
        raise SmokeError(
            f"boot {boot.phase}: semantic-tap CLI 输出非 JSON：{lines[0][:200]}",
            boot.log_path,
        ) from e
    if not isinstance(resp, dict):
        raise SmokeError(
            f"boot {boot.phase}: semantic-tap CLI 响应非 JSON 对象：{resp!r}",
            boot.log_path,
        )
    cx, cy = cell0_center(w, h)
    # 逐域结构化验收（sent 只证宿主写出指针事件；客机确认恒 false——
    # 发送≠执行，客机执行由标记面断）。
    want = {
        "schema": "berry.semantic-tap.v1",
        "status": "sent",
        "node_id": target["node_id"],
        "guest_confirmed": False,
        "frame_confirmed": False,
    }
    problems = [f"{k}={resp.get(k)!r}" for k, v in want.items() if resp.get(k) != v]
    if (resp.get("x"), resp.get("y")) != (cx, cy):
        problems.append(f"x,y=({resp.get('x')!r},{resp.get('y')!r}) != ({cx},{cy})")
    if list(resp.get("screen") or ()) != [w, h]:
        problems.append(f"screen={resp.get('screen')!r} != [{w},{h}]")
    if problems:
        raise SmokeError(
            f"boot {boot.phase}: semantic-tap CLI 结构化响应不符（不回退坐标或 QMP 注入）："
            + "；".join(problems),
            boot.log_path,
        )
    log(
        f"boot {boot.phase}: semantic-tap CLI 响应 ok（status=sent，"
        f"({cx},{cy})，node={target['node_id']}，screen {w}x{h}；"
        f"发送≠执行——客机执行由 {MARK_CLICK}/{MARK_APP_DEMO_UP} 标记面断）"
    )


def verify_boot_a_click(
    text: str,
    ready_pos: int,
    demo_before: int,
    quiet_before: int,
    log_path: Path | None = None,
    *,
    semantic_frames: bool = False,
) -> None:
    """Boot A 点击后精确验收：1/1/0 + 新 APPDEMO 恰一 + 零 APPQUIET。

    计数与顺序任一不符都 FAIL（重复点击/双 spawn/顺序倒置不得假绿）。
    guifbd 面：三标记（BANDC/BANDR/WMSUB）全日志恰一。
    """
    if semantic_frames:
        # 就绪时的快照不含点击、返回和停机期间才到达的串口输出。
        verify_presented_semantics(text)
    n_click = len(re.findall(RE_CLICK_N1, text))
    if n_click != 1:
        raise SmokeError(
            f"boot A click: `CLICK ok n=1` 出现 {n_click} 次 != 1",
            log_path,
        )
    _require_exact_count(text, MARK_CLICK_ANY, 1, "boot A click", log_path)
    _require_exact_count(text, MARK_LAYOUTW, 1, "boot A click", log_path)
    _require_exact_count(text, MARK_LAYOUT, 0, "boot A click", log_path)
    _require_exact_count(text, MARK_CLICK_READY, 1, "boot A click", log_path)
    # 裁决 B 面：deferral 行恰一（boot 批入册不拉起的记账——多次/零次
    # 都 FAIL）。
    _require_exact_count(text, MARK_APP_DEMO_DEFERRED, 1, "boot A click", log_path)
    demo_after = text.count(MARK_APP_DEMO_UP)
    if demo_after != demo_before + 1:
        raise SmokeError(
            f"boot A click: 新增 {MARK_APP_DEMO_UP!r} "
            f"{demo_after - demo_before} 行 != 1（点击未 spawn APPDEMO？）",
            log_path,
        )
    if demo_after != 1:
        raise SmokeError(
            f"boot A click: {MARK_APP_DEMO_UP!r} 全日志 {demo_after} 行"
            " != 1（裁决 B「恰 1 行」——boot 批/点击外多 spawn）",
            log_path,
        )
    quiet_after = text.count(MARK_APP_QUIET_UP)
    if quiet_after != quiet_before:
        raise SmokeError(
            f"boot A click: 新增 {MARK_APP_QUIET_UP!r} "
            f"{quiet_after - quiet_before} 行——点击误 spawn APPQUIET",
            log_path,
        )
    _require_pos_after(text, MARK_CLICK_ANY, ready_pos, "boot A click", log_path)
    # LAYOUTW 由 layout 装载面在启动期落盘后打印（可早于 click ready），
    # 只做精确计数，不参与点击顺序断言。
    if text.rfind(MARK_APP_DEMO_UP) <= ready_pos:
        raise SmokeError(
            f"boot A click: 新增 {MARK_APP_DEMO_UP!r} 不在 click ready 之后",
            log_path,
        )
    # guifbd 三标记（guest.rs one-shot latch 对拍）：全日志各恰一次。
    # BANDC/BANDR boot 期 seed 自验证拍同批落印（见 :25 注）；WMSUB = wm
    # 私有通道首快照接入拍——纯恰一计数零序锚（跨通道无协议序，不设顺
    # 序断言）。门在停机后全量日志上计数（非 boot 期等待）。
    _require_exact_count(text, MARK_BANDC, 1, "boot A click", log_path)
    _require_exact_count(text, MARK_BANDR, 1, "boot A click", log_path)
    _require_exact_count(text, MARK_WMSUB, 1, "boot A click", log_path)
    # appdemo 的建窗与返回键自关两行至少各一（GUI 根修：建了窗才验得到「窗留在屏上」）。
    verify_app_markers(text, log_path)


def verify_vector_text(phase: str, text: str, log_path: Path | None = None) -> None:
    """矢量文字的两道门（字体图标线，双靴都验）。

    1. 字库标记在席：`launcher: vector font ok`——系统字库没装上时桌面文字全走点阵。
    2. 零退回点阵：串口里不许有 `text bitmap fallback`——图形进程递了字形存储区之后
       文字再多也不该退点阵，有就是有文字没走矢量（混排）。
    """
    if MARK_FONT_OK not in text:
        raise SmokeError(
            f"boot {phase}: 串口里没有 {MARK_FONT_OK!r}——系统字库没装上，文字全走点阵",
            log_path,
        )
    bad = [ln for ln in text.splitlines() if MARK_TEXT_FALLBACK in ln]
    if bad:
        raise SmokeError(
            f"boot {phase}: 有文字退回点阵（{len(bad)} 行）——首行：{bad[0][:160]}",
            log_path,
        )


# =====================================================================
# 画廊里文字与符号样张的看屏幕（字体图标线：中文能画、文字与图标有过渡色）
# =====================================================================


def parse_text_probe(text: str) -> dict | None:
    """串口全文里的探针行 → 字典；没有这一行、行畸形（键缺、键多、键重、数不是非负十进制整数、
    矩形宽高为零、符号行的间距为零或枚数离谱）返 None——读不出就当没有，不拿半行数去量屏。"""
    m = RE_TEXT_PROBE.search(text)
    if not m:
        return None
    fields: dict[str, str] = {}
    for tok in m.group(1).split():
        if tok.count("=") != 1:
            return None
        k, v = tok.split("=")
        if not v or k in fields:
            return None
        fields[k] = v
    if set(fields) != {"zh", "mixed", "small", "icons", "glyphs", "missing", "blank"}:
        return None

    def nums(v: str, n: int) -> tuple[int, ...] | None:
        parts = v.split(",")
        if len(parts) != n or not all(re.fullmatch(r"[0-9]+", p) for p in parts):
            return None
        return tuple(int(p) for p in parts)

    rects = {}
    for k in ("zh", "mixed", "small"):
        r = nums(fields[k], 4)
        if r is None or r[2] <= 0 or r[3] <= 0:
            return None
        rects[k] = r
    ic = nums(fields["icons"], 6)
    if ic is None or ic[2] <= 0 or ic[3] <= 0 or ic[4] <= 0 or not 2 <= ic[5] <= 16:
        return None
    counts = {}
    for k in ("glyphs", "missing", "blank"):
        if not re.fullmatch(r"[0-9]+", fields[k]):
            return None
        counts[k] = int(fields[k])
    icons = tuple((ic[0] + i * ic[4], ic[1], ic[2], ic[3]) for i in range(ic[5]))
    return {**rects, "icons": icons, **counts}


def ink_profile(shot, rect) -> dict:
    """矩形里的着墨画像（`shot` = (宽, 高, RGB 字节)，矩形夹进画面）。

    - `bg`、`bg_share`：矩形里最多的那种颜色与它占的比例——样张的底色；
    - `ink`：着墨像素——与底色任一通道差大于 PIX_THR（与「变化像素」同一个定义；更小的差当舍入噪声）；
    - `mid`：着墨像素里的过渡色——离底色的通道差不到最深那个的九成（纯色像素的差才够得到前景色）；
    - `kinds`：着墨像素里不同颜色的个数；阈值化的画面里只有前景色一种；
    - `runs`：有墨的列段数——被至少一整列无墨隔开的连续有墨列（一个字或一个连写的词）。
    """
    w, h, px = shot
    thr = prod_smoke().PIX_THR
    x, y, rw, rh = prod_smoke().clip_rect(rect, w, h)
    out = {"rect": (x, y, rw, rh), "px": rw * rh, "bg": None, "bg_share": 0.0, "ink": 0, "solid": 0, "mid": 0, "kinds": 0, "runs": 0}
    if rw <= 0 or rh <= 0:
        return out
    counts: dict[bytes, int] = {}
    for yy in range(y, y + rh):
        row = px[(yy * w + x) * 3:(yy * w + x + rw) * 3]
        for i in range(rw):
            c = row[3 * i:3 * i + 3]
            counts[c] = counts.get(c, 0) + 1
    bg, bg_n = max(counts.items(), key=lambda kv: kv[1])

    def depth(c) -> int:
        return max(abs(c[0] - bg[0]), abs(c[1] - bg[1]), abs(c[2] - bg[2]))

    top = max((depth(c) for c in counts if c != bg), default=0)
    cls: dict[bytes, int] = {bg: 0}  # 0 = 底（或噪声），1 = 过渡色，2 = 纯色
    for c in counts:
        d = depth(c)
        cls[c] = 0 if c == bg or d <= thr else (2 if 10 * d >= 9 * top else 1)
    col_ink = bytearray(rw)
    for yy in range(y, y + rh):
        row = px[(yy * w + x) * 3:(yy * w + x + rw) * 3]
        for i in range(rw):
            k = cls[row[3 * i:3 * i + 3]]
            if k:
                col_ink[i] = 1
                out["ink"] += 1
                out["solid" if k == 2 else "mid"] += 1
    out["kinds"] = sum(1 for k in cls.values() if k)
    out["bg"] = tuple(bg)
    out["bg_share"] = bg_n / (rw * rh)
    out["runs"] = sum(1 for i in range(rw) if col_ink[i] and (i == 0 or not col_ink[i - 1]))
    return out


def verify_text_readings(probe: dict, log_path: Path | None = None) -> None:
    """探针行的读数：字形够多、缺字符零、空白字零。"""
    if probe["missing"]:
        raise SmokeError(
            f"文字样张：{probe['missing']} 个字形落到零号（缺字符）——字库里没有这些字，画出来是空的",
            log_path,
        )
    if probe["blank"]:
        raise SmokeError(
            f"文字样张：{probe['blank']} 个字形光栅出来没有墨——中文画不出来",
            log_path,
        )
    if probe["glyphs"] < TEXT_GLYPHS_MIN:
        raise SmokeError(
            f"文字样张：字形数 {probe['glyphs']} < {TEXT_GLYPHS_MIN}——文字引擎不在位，或这段字排不出来",
            log_path,
        )


def verify_ink(kind: str, where: str, prof: dict, log_path: Path | None = None) -> None:
    """一块样张的着墨画像过下限（`kind` 取 TEXT_INK_MIN 的一行）：底色占比、着墨像素、
    过渡色比例、颜色数、列段数。返回过渡色比例（记日志用）。"""
    min_ink, min_mid, min_kinds, min_runs = TEXT_INK_MIN[kind]
    if prof["px"] <= 0:
        raise SmokeError(f"{where}：矩形不在画面里", log_path)
    if prof["bg_share"] < TEXT_BG_SHARE_MIN:
        raise SmokeError(
            f"{where}：底色只占 {prof['bg_share']:.0%} < {TEXT_BG_SHARE_MIN:.0%}"
            "——样张不在平底上（位置量到了别处，或窗被别的东西盖了）",
            log_path,
        )
    ink = prof["ink"]
    if ink < min_ink:
        raise SmokeError(f"{where}：着墨像素 {ink} < {min_ink}——没有墨", log_path)
    mid_px_min = ICON_MID_MIN if kind == "icon" else 0
    if prof["mid"] < mid_px_min:
        raise SmokeError(
            f"{where}：过渡色像素只有 {prof['mid']} 个——被阈值化了",
            log_path,
        )
    mid = prof["mid"] / ink
    if mid < min_mid:
        raise SmokeError(
            f"{where}：过渡色只占着墨的 {mid:.1%} < {min_mid:.0%}——被阈值化了，只有纯色",
            log_path,
        )
    if prof["kinds"] < min_kinds:
        raise SmokeError(
            f"{where}：着墨像素里只有 {prof['kinds']} 种颜色 < {min_kinds}——被阈值化了",
            log_path,
        )
    if min_runs is not None and prof["runs"] < min_runs:
        raise SmokeError(
            f"{where}：有墨的列段只有 {prof['runs']} 段 < {min_runs}——不成字（或只画出了一两个）",
            log_path,
        )
    return mid


def _rect_inside(rect, box) -> bool:
    x, y, w, h = rect
    bx, by, bw, bh = box
    return x >= bx and y >= by and x + w <= bx + bw and y + h <= by + bh


def text_on_screen(boot: "Boot", w: int, h: int, timeout: float) -> dict:
    """画廊首屏的文字与符号样张（字体图标线）：等串口里的探针行，读数不缺字、不空白；拍一张
    `shot-text`，照探针给的位置在真屏上量汉字一行、中西文混排一行、小字一行与符号行的每一枚——
    有墨、有过渡色。样张不在内容带里、底色占得太少一并 fail closed。返回各块的着墨画像。"""
    phase = f"boot {boot.phase} text"
    boot.log.wait_until(boot.proc, lambda t: MARK_TEXT_PROBE in t, MARK_TEXT_PROBE.rstrip(), timeout, phase)
    probe = parse_text_probe(boot.log.text)
    if probe is None:
        line = next((ln for ln in boot.log.text.splitlines() if MARK_TEXT_PROBE in ln), "")
        raise SmokeError(f"{phase}: 探针行读不出（缺键或数畸形）：{line[:200]!r}", boot.log_path)
    verify_text_readings(probe, boot.log_path)
    shot = screen_shot(boot, "text")
    if shot[:2] != (w, h):
        raise SmokeError(
            f"{phase}: 样张截屏 {shot[0]}x{shot[1]} != 串口几何 {w}x{h}",
            boot.log_path,
        )
    band = content_rect(w, h)
    blocks = [
        ("zh", probe["zh"], "汉字一行"),
        ("mixed", probe["mixed"], "中西文混排一行"),
        ("small", probe["small"], "小字一行"),
    ]
    blocks += [("icon", r, f"符号第 {i + 1} 枚") for i, r in enumerate(probe["icons"])]
    profs: dict[str, dict] = {}
    notes = []
    for kind, rect, label in blocks:
        if not _rect_inside(rect, band):
            raise SmokeError(
                f"{phase}: {label} 的位置 {rect} 不在内容带 {band} 里——探针给的位置不对，或窗不是应用的有效矩形",
                boot.log_path,
            )
        prof = ink_profile(shot, rect)
        profs[label] = prof
        mid = verify_ink(kind, f"{label} {rect}", prof, boot.log_path)
        notes.append(
            f"{label} 墨 {prof['ink']} 过渡色 {mid:.0%} 色 {prof['kinds']}"
            + (f" 段 {prof['runs']}" if kind != "icon" else "")
        )
    # 一行符号合起来：横平竖直的符号单枚没几处过渡色，一排合起来才看得出符号包是不是被阈值化了。
    icons = [p for k, p in profs.items() if k.startswith("符号第")]
    kinds, mid = sum(p["kinds"] for p in icons), sum(p["mid"] for p in icons)
    if kinds < ICON_ROW_MIN[0] or mid < ICON_ROW_MIN[1]:
        raise SmokeError(
            f"{phase}: {len(icons)} 枚符号合起来着墨颜色只有 {kinds} 种、过渡色只有 {mid} 个像素——被阈值化了",
            boot.log_path,
        )
    log(
        f"{phase}: 字形 {probe['glyphs']}（缺字 {probe['missing']}、空白 {probe['blank']}）；"
        + "；".join(notes)
        + f"；符号合计 色 {kinds} 过渡色 {mid}"
    )
    return profs


def verify_boot_b(text: str, log_path: Path | None = None) -> None:
    """Boot B 精确验收：LAYOUT==1、LAYOUTW==0、CLICK==0。"""
    n_layout = len(re.findall(RE_LAYOUT_N2, text))
    if n_layout != 1:
        raise SmokeError(
            f"boot B: `LAYOUT ok n=2` 出现 {n_layout} 次 != 1", log_path
        )
    _require_exact_count(text, MARK_LAYOUT, 1, "boot B", log_path)
    _require_exact_count(text, MARK_LAYOUTW, 0, "boot B", log_path)
    _require_exact_count(text, MARK_CLICK_ANY, 0, "boot B", log_path)
    # 裁决 B 面：无点击 boot 的 deferral 记账恰一；APPDEMO up 零行
    #（Boot B 不点击 = 不 spawn）。
    _require_exact_count(text, MARK_APP_DEMO_DEFERRED, 1, "boot B", log_path)
    _require_exact_count(text, MARK_APP_DEMO_UP, 0, "boot B", log_path)


def verify_normal_boot(
    text: str,
    snapshot_pos: int,
    demo_before: int,
    quiet_before: int,
    log_path: Path | None = None,
) -> None:
    """常态隔离验收：spawn 仍发生，但零 CLICK/LAYOUTW/LAYOUT/click ready/SEMFRAME/SEMTARGET。"""
    _require_exact_count(text, SEMFRAME_TOKEN, 0, "normal boot", log_path)
    _require_exact_count(text, SEMTARGET_TOKEN, 0, "normal boot", log_path)
    _require_exact_count(text, MARK_CLICK_ANY, 0, "normal boot", log_path)
    _require_exact_count(text, MARK_LAYOUTW, 0, "normal boot", log_path)
    _require_exact_count(text, MARK_LAYOUT, 0, "normal boot", log_path)
    _require_exact_count(text, MARK_CLICK_READY, 0, "normal boot", log_path)
    # 裁决 B 面：常态 boot 同走 deferral 记账（非哨兵门控行）。
    _require_exact_count(text, MARK_APP_DEMO_DEFERRED, 1, "normal boot", log_path)
    demo_after = text.count(MARK_APP_DEMO_UP)
    if demo_after != demo_before + 1:
        raise SmokeError(
            f"normal boot: 新增 {MARK_APP_DEMO_UP!r} "
            f"{demo_after - demo_before} 行 != 1（常态点击未 spawn APPDEMO）",
            log_path,
        )
    quiet_after = text.count(MARK_APP_QUIET_UP)
    if quiet_after != quiet_before:
        raise SmokeError(
            f"normal boot: 新增 {MARK_APP_QUIET_UP!r} "
            f"{quiet_after - quiet_before} 行——常态点击误 spawn APPQUIET",
            log_path,
        )
    if text.rfind(MARK_APP_DEMO_UP) < snapshot_pos:
        raise SmokeError(
            f"normal boot: 新增 {MARK_APP_DEMO_UP!r} 不在注入前快照之后",
            log_path,
        )


def qemu_command(
    args, disk: Path, vars_path: Path, sock_path: Path, serial_path: Path
) -> list[str]:
    cmd = [
        args.qemu,
        "-machine",
        "virt",
        "-cpu",
        "cortex-a72",
        "-m",
        "256M",
        # 与生产 berry 宿主同形（qemu.rs machine_args）：-display none +
        # -monitor none + -serial file。**QMP input-send-event 必须省 device
        # 键**：device= 走 QemuConsole 查找（不是输入设备选择器），在
        # -display none 的 qemu-fixed-text-console 上触发 QEMU 11.0.3 QOM
        # 崩溃（2026-11-05 实抓）；省键 = 广播到 unbound handler 链。
        "-display",
        "none",
        "-monitor",
        "none",
        "-serial",
        f"file:{serial_path}",
        "-no-reboot",
        # code 只读（`-pflash` 会以读写打开；sandbox/只读介质下用
        # if=pflash,readonly=on 同款语义且免 "format not specified" 警告）。
        "-drive",
        f"if=pflash,format=raw,readonly=on,file={args.code}",
        "-drive",
        f"if=pflash,format=raw,file={vars_path}",
        # 系统盘只读快照：绝不让 smoke 改 out/berryos.img。
        "-drive",
        f"if=none,file={args.image},format=raw,id=bb,snapshot=on",
        "-device",
        "qemu-xhci",
        "-device",
        "usb-storage,drive=bb",
        # inputd 只认 VERSION_1（GUI-4 判例：virtio-mmio 默认 legacy）。
        "-global",
        "virtio-mmio.force-legacy=false",
        "-drive",
        f"if=none,id=drv0,format=raw,file={disk},cache.writeback=off",
        "-device",
        "virtio-blk-device,drive=drv0",
        "-device",
        "virtio-tablet-device,id=tab0",
        "-device",
        "ramfb",
        "-fw_cfg",
        f"name=opt/berry/display,string={getattr(args, 'display_mode', '800x600@60')}",
        "-qmp",
        f"unix:{sock_path},server=on,wait=off",
    ]
    if getattr(args, "keyboard", False):
        cmd += ["-device", "virtio-keyboard-device,id=kbd0"]
    if getattr(args, "demo_off", False):
        cmd += ["-fw_cfg", "name=opt/berry/demo-face,string=off"]
    # VNC 直通注入臂（--input-path vnc）：QEMU 另挂 -vnc 127.0.0.1:0——
    # 从 5900 起自动避让在用口，实口经 QMP query-vnc 探明（不猜）。TCP
    # 形态是判例驳斥快照实验陷阱段结论（unix vnc.sock 异常关闭，TCP 口
    # 正常）。默认 qmp 路不加此旗（CI 零扰动）。判例锚：
    # .agents/research/证据快照/2026-11-20-VNC直通绝对坐标判例驳斥.md
    if getattr(args, "input_path", "qmp") == "vnc":
        cmd += ["-vnc", "127.0.0.1:0"]
    # 调试开关（GUI8_QEMU_TRACE=1）：QEMU 输入子系统 trace 落 run 目录。
    if os.environ.get("GUI8_QEMU_TRACE"):
        cmd += [
            "-trace",
            "enable=qmp_enter_input_send_event",
            "-trace",
            "enable=input_event_abs",
            "-trace",
            "enable=input_event_btn",
            "-trace",
            "enable=input_event_sync",
            "-trace",
            "enable=virtio_input_queue_full",
            "-D",
            # trace 落 run 目录（sock 在临时短目录里，收靴时就删了）。
            str(vars_path.parent / f"trace-{sock_path.stem}.log"),
        ]
    return cmd


# =====================================================================
# 信号处理（gate20-run.py 同法）：QEMU 以 start_new_session 起——脱离本进程
# 组，终端的 SIGHUP 够不着它；不接管信号，本进程被杀即留孤儿 QEMU。
# =====================================================================

# 活 QEMU 登记面：信号处理器据此先停 QEMU 再展开栈。spawning = 起机窗
# 标记（Popen 在途）；pending = 起机窗内到达、待登记后补抛的信号号。
_LIVE: dict = {"proc": None, "spawning": False, "pending": None}


def _stop_live_qemu() -> None:
    proc = _LIVE.get("proc")
    if proc is not None and proc.poll() is None:
        try:
            proc.terminate()
        except OSError:
            pass  # 收尾路径尽力而为——QEMU 已退或已被人收走


def _on_signal(signum, _frame) -> None:
    """先停 QEMU，再以 SmokeInterrupted 展开栈——finally 得以跑收尾。"""
    if _LIVE.get("spawning"):
        _LIVE["pending"] = signum  # 起机窗内只记账：此刻 QEMU 尚未登记
        return
    warn(f"收到信号 {signum}——先停 QEMU 再退出")
    _stop_live_qemu()
    raise SmokeInterrupted(signum)


def install_signal_handlers() -> None:
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        try:
            signal.signal(sig, _on_signal)
        except (ValueError, OSError, AttributeError):
            pass  # 非主线程 / 平台无此信号——装不上不拦流程


def _spawn_registered(spawn):
    """起机窗：窗内到达的终止信号只记账不展开——处理器此刻无从知道这个
    QEMU（Popen 未返回），展开即孤儿。Popen 返回并登记后补抛（先停
    QEMU）；无信号即返回 proc。"""
    _LIVE["spawning"] = True
    try:
        proc = spawn()
    except BaseException:
        _LIVE["spawning"] = False
        _LIVE["pending"] = None  # 没起成就没有可停的 QEMU——窗内信号随之作废
        raise
    _LIVE["proc"] = proc
    # 自此信号走处理器正路：QEMU 已在册，处理器自己能停它。
    _LIVE["spawning"] = False
    pending = _LIVE["pending"]
    _LIVE["pending"] = None
    if pending is not None:
        warn(f"收到信号 {pending}——先停 QEMU 再退出")
        _stop_live_qemu()
        raise SmokeInterrupted(pending)
    return proc


class Boot:
    """一次 QEMU boot 的 serial/QMP/生命周期封装。"""

    def __init__(self, phase: str, args, run_dir: Path, disk: Path, suffix: str):
        self.phase = phase
        self.args = args
        self.run_dir = run_dir
        self.disk = disk
        self.suffix = suffix
        self.vars_path = run_dir / f"vars-{suffix}.fd"
        # QMP 的 unix socket 路径有帽（macOS 104 字节）：放短临时目录，不放可能很长的 run 目录
        # （--work-dir 一长 QEMU 起机即退，原因只在 qemu.log 尾部——与 gui-prod-smoke 同一做法）。
        self.sock_dir = Path(tempfile.mkdtemp(prefix="gui8-smoke-sock.", dir=args.tmp_dir))
        self.sock_path = self.sock_dir / f"qmp-{suffix}.sock"
        self.log_path = run_dir / f"boot-{suffix}.log"
        self.cmd_path = run_dir / f"boot-{suffix}.cmd.txt"
        self.log = LogWatcher(self.log_path)
        self.proc: subprocess.Popen[bytes] | None = None
        self.fh = None
        self.qmp: QmpClient | None = None

    def start(self) -> None:
        assert_image_unchanged(self.args)
        # fresh blank vars.fd（64MiB 全 0xFF）——不继承上一轮 BootOrder。
        self.vars_path.write_bytes(b"\xff" * (64 << 20))
        if len(str(self.sock_path).encode()) >= 104:
            raise SmokeError(
                f"boot {self.phase}: QMP socket 路径过长（{len(str(self.sock_path).encode())} 字节 ≥ 104）："
                f"{self.sock_path}——把 --tmp-dir 指到短路径",
                self.log_path,
            )
        if self.sock_path.exists():
            self.sock_path.unlink()
        cmd = qemu_command(
            self.args, self.disk, self.vars_path, self.sock_path, self.log_path
        )
        self.cmd_path.write_text(shlex.join(cmd) + "\n", encoding="utf-8")
        # 串口走 -serial file；QEMU 自身诊断另落 .qemu.log（不污染 guest 流）。
        self.qemu_log_path = self.run_dir / f"boot-{self.suffix}.qemu.log"
        self.fh = self.qemu_log_path.open("wb")
        vnc_note = (
            "，VNC 127.0.0.1 自动口" if self.args.input_path == "vnc" else ""
        )
        log(
            f"boot {self.phase}: QEMU 启动（serial→{self.log_path.name}，"
            f"QMP→{self.sock_path.name}，m=256M，display none{vnc_note}）"
        )
        holder: dict = {}

        def spawn():
            holder["proc"] = subprocess.Popen(
                cmd,
                stdin=subprocess.DEVNULL,
                stdout=self.fh,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
            return holder["proc"]

        try:
            self.proc = _spawn_registered(spawn)
        except SmokeInterrupted:
            # 起机窗内到达的信号在此补抛：QEMU 已在册，交回本 boot——
            # 调用方 finally 的 stop() 收尾。
            self.proc = holder.get("proc")
            raise

    def wait_markers(self, markers, timeout: float) -> None:
        assert self.proc is not None
        self.log.wait_markers(self.proc, markers, timeout, f"boot {self.phase}")

    def wait_regex(self, pattern: str, timeout: float) -> None:
        assert self.proc is not None
        self.log.wait_regex(self.proc, pattern, timeout, f"boot {self.phase}")

    def wait_any(self, markers, timeout: float) -> bool:
        assert self.proc is not None
        return self.log.wait_any(
            self.proc, markers, timeout, f"boot {self.phase}"
        )

    def count(self, marker: str) -> int:
        return self.log.count(marker)

    def count_re(self, pattern: str) -> int:
        return self.log.count_re(pattern)

    def qmp_connect(self) -> None:
        self.qmp = QmpClient(self.sock_path)

    def stop(self) -> None:
        proc = self.proc
        quit_sent = False
        if self.qmp is not None:
            self.qmp.quit()
            self.qmp = None
            quit_sent = True
        if proc is not None:
            # 早失败（从未连上 QMP）不必干等 15s——直接 SIGTERM。
            if not quit_sent and proc.poll() is None:
                proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                warn(f"boot {self.phase}: QMP quit 后 15s 未退 → SIGTERM")
                try:
                    proc.terminate()
                    proc.wait(timeout=10)
                except (ProcessLookupError, subprocess.TimeoutExpired):
                    warn(f"boot {self.phase}: SIGTERM 未退 → SIGKILL")
                    try:
                        proc.kill()
                        proc.wait(timeout=10)
                    except (ProcessLookupError, subprocess.TimeoutExpired):
                        pass
            self.proc = None
        # 收尾已成——信号处理器不再对这个 QEMU 补 SIGTERM（中途抛出时登记
        # 面保留，后到的信号仍能停它）。
        if proc is not None and _LIVE.get("proc") is proc:
            _LIVE["proc"] = None
        if self.fh is not None:
            try:
                self.fh.close()
            except OSError:
                pass
            self.fh = None
        shutil.rmtree(self.sock_dir, ignore_errors=True)


# =====================================================================
# 预检 / 依赖探测
# =====================================================================


def launcher_marker_status() -> dict[str, bool | None]:
    """读 launcher 源码探测段④ 标记是否已合并（None = 源不在工作区）。"""
    src = ROOT / "user" / "bins" / "berry-launcher" / "src"
    checks = {
        "CLICK": (src / "frameloop.rs", "CLICK ok n="),
        "LAYOUTW": (src / "layout_io.rs", "LAYOUTW ok"),
        "LAYOUT": (src / "layout_io.rs", "LAYOUT ok n="),
    }
    out: dict[str, bool | None] = {}
    for key, (path, needle) in checks.items():
        try:
            out[key] = needle in path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            out[key] = None
    return out


def print_marker_status() -> bool:
    status = launcher_marker_status()
    text = " ".join(
        f"{k}={'yes' if v else ('missing' if v is False else 'n/a')}"
        for k, v in status.items()
    )
    log(f"launcher 段④ 标记依赖：{text}")
    complete = all(v is True for v in status.values())
    if not complete:
        warn(
            "launcher 段④ 标记（CLICK/LAYOUTW/LAYOUT）尚未合并——"
            "全跑会在等待阶段以显式缺标记 FAIL；plumbing 自检用 "
            "--self-test / --dry-run"
        )
    return complete


def require_file(path: Path, what: str) -> None:
    if not Path(path).is_file():
        raise SmokeError(f"{what} 不存在：{path}")


# just image 的产物镜像——账本 out/manifest.txt 只描述它，新鲜度门只认它。
IMAGE_PRODUCT = "out/berryos.img"


def image_freshness_gate(args, run=subprocess.run, root: Path = ROOT) -> None:
    """镜像新鲜度门（规则/16 §2）：靴 just image 的产物镜像之前经
    tools/image-fresh.sh 的 check 模式溯源——账本对现场引导链四件、镜像内容
    对账本，任一面不符即陈旧，陈旧镜像得出的结论作废，故不起靴。just 配方
    （gui8-smoke / gui8-smoke-normal）已带 --ensure 门，
    本门盖的是不经配方的直调入口。只对产物镜像生效：别的镜像名没有账本
    可对。check 模式对缺件放行附注，缺件行转告警。run 与 root 是自检注入点
    （真跑取默认）。"""
    if args.skip_freshness_check:
        warn("--skip-freshness-check：跳过镜像新鲜度门——镜像若是旧的，本跑结论按规则/16 §2 作废")
        return
    image = Path(args.image)
    if image.resolve() != (root / IMAGE_PRODUCT).resolve():
        return
    r = run(["bash", "tools/image-fresh.sh"], cwd=str(root), capture_output=True, text=True)
    note = (r.stdout + r.stderr).strip().splitlines()
    if r.returncode == 0:
        for line in note:
            if "缺件" in line:
                warn(f"镜像新鲜度门：{line}")
        log(f"镜像新鲜度门通过：{image}")
        args.image_sha = image_digest(image)  # 起机前复核用（assert_image_unchanged）
        return
    raise SmokeError(
        "镜像新鲜度门未过：" + (note[-1] if note else f"image-fresh.sh 退出码 {r.returncode}")
        + "——先 just image；确要靴旧镜像加 --skip-freshness-check（结论作废）"
    )


def image_digest(path: Path) -> str:
    """镜像身份 = sha256 加字节数。"""
    data = Path(path).read_bytes()
    return f"{hashlib.sha256(data).hexdigest()}:{len(data)}"


def assert_image_unchanged(args) -> None:
    """起 QEMU 前复核镜像身份（规则/16 §2 的延伸）。新鲜度门只在 preflight
    跑一次：过门到起机之间（双靴的 Boot B 距过门数分钟）同检出的并发
    `just image` 会换掉 out/berryos.img，A、B 两靴就成了两份不同镜像而日志
    无痕。过门时记下的身份（args.image_sha）与现在不一致即拒起。只在过过
    门时复核：别的镜像名与 --skip-freshness-check 不记身份，也就不钉。"""
    sha = getattr(args, "image_sha", None)
    if sha is None:
        return
    now = image_digest(Path(args.image))
    if now != sha:
        raise SmokeError(
            f"镜像在过门后被换掉：{args.image}（过门时 {sha[:12]}…，现在 {now[:12]}…）"
            "——同检出的另一次 just image 抢在起机之前；重跑"
        )


def preflight(args) -> None:
    if not shutil.which(args.qemu):
        raise SmokeError(f"找不到 QEMU：{args.qemu}（PATH 或 --qemu）")
    require_file(args.image, "镜像（先 just image）")
    image_freshness_gate(args)
    require_file(args.code, "AAVMF CODE 固件")
    # vars 模板仅接口占位（每 boot 自产 fresh blank），缺席只警告不拦。
    if args.vars and not Path(args.vars).is_file():
        warn(f"AAVMF VARS 模板不存在（{args.vars}）——不消费，忽略")
    require_file(ROOT / "tools" / "mkfat.py", "mkfat.py")


# =====================================================================
# Boot A / Boot B 主流程
# =====================================================================


def _boot_base_markers() -> list[str]:
    return [MARK_BERRYBOOT, MARK_ROOTFS, MARK_APP_N10, MARK_LAUNCH, MARK_PAGE]


def _wait_boot_batch(boot: Boot, timeout: float) -> None:
    """基础 5 + 裁决 B deferral 面：[ui] app 入册不拉起的 boot 批记账。

    波 4 裁决 B（W4-RECON §1.7）后 boot 批不再拉起 [ui] app——原
    「boot 批 APPDEMO up」锚退役，桌面就绪锚 = 基础 5 本体（LAUNCH/PAGE）
    ；boot 批证据改验 deferral 行恰在席（点击 spawn 前置面）。
    """
    boot.wait_markers(_boot_base_markers(), timeout)
    boot.wait_markers([MARK_APP_DEMO_DEFERRED], timeout)


def _warn_input_armed(boot: Boot) -> None:
    # launcher 已挂 INPUT_POLL（请求已入 inputd 队列）。这是状态谓词，
    # 不保证 inputd 已 harvest——点击后的 CLICK 等待窗兜住后者。
    if not boot.wait_any([MARK_INPUT_ARMED], 60.0):
        warn(
            f"未等到「{MARK_INPUT_ARMED}」——QMP 事件可能早于 guest "
            "挂缓冲而被设备丢弃；仍继续"
        )


def _aged_wait(label: str, minutes: float) -> None:
    # aged 注入用例（rejected 判例盲区补口）：armed 即测即退永远测不到
    # 「放久楔死」（输入链新靴活/放久死的时变面）——click ready 门通过
    # 后、注入前静置 N 分钟再点。默认 0 = 关闭，行为与现状等价（CI 零
    # 扰动）。只给注入腿用；纯隔离验证腿（boot B）不加。
    if minutes <= 0:
        return
    start = time.strftime("%H:%M:%S")
    log(f"{label}: aged 等待起——静置 {minutes:g} 分钟（{start}）")
    time.sleep(minutes * 60.0)
    end = time.strftime("%H:%M:%S")
    log(f"{label}: aged 等待止（{start} → {end}），续注入")


def _inject_click(boot: "Boot", cx: int, cy: int, w: int, h: int) -> None:
    """boot A 单击注入分派：--input-path qmp=QMP 三批；vnc=RFB PointerEvent 直通。"""
    if boot.args.input_path == "vnc":
        assert boot.qmp is not None
        port = vnc_port_from_qmp(boot.qmp)
        rfb = RfbClient("127.0.0.1", port)
        try:
            # 坐标域门：VNC 表面几何（ServerInit 实拍）必须与串口解析几何
            # 全等——本 rig fw_cfg 800x600 宽度已 32 对齐，两域 1:1；不等
            # 即几何单源链（QEMU 表面几何→设备 ABS_INFO→inputd 归一）漂移
            # ，fail closed 勿缩放硬点（宿主做缩放=私藏客机几何，正是判例
            # 驳斥后要退役的形态）。
            if (rfb.fb_w, rfb.fb_h) != (w, h):
                raise SmokeError(
                    f"boot {boot.phase}: VNC 表面 {rfb.fb_w}x{rfb.fb_h} != "
                    f"串口几何 {w}x{h}——两域不一致，fail closed（勿缩放）",
                    boot.log_path,
                )
            log(
                f"boot {boot.phase}: VNC 直通注入单击（127.0.0.1:{port}，"
                "RFB PointerEvent move → left down → up，带 SetEncodings）"
            )
            rfb.click(cx, cy)
        finally:
            rfb.close()
    else:
        log(f"boot {boot.phase}: QMP 注入单击（abs → btn down → btn up）")
        boot.qmp.click(cx, cy, w, h)


def back_and_shoot(
    boot: "Boot", w: int, h: int, base_shot, rect, click_timeout: float
) -> tuple[float, float | None]:
    """返回键（裁决 S1）：点导航带的 back，等应用自己关的那一行（appdemo: back, closing），再等启动器
    离开前台（它重画桌面之后才打 launcher: fg leave；等到与不到都只记一行），再拍一张记下桌面回来
    没有。返回（返回键后内容带对基线的变化占比、返回键到 fg leave 的秒数或 None）。只记不断——桌面回不回
    得来、多快回来由生产形的门 gui-prod-smoke 的 A6 断。"""
    bx, by = back_center(w, h)
    t_back = time.monotonic()
    log(f"boot {boot.phase}: QMP 注入返回键（({bx},{by})）")
    boot.qmp.click(bx, by, w, h)
    boot.log.wait_until(
        boot.proc,
        lambda t: MARK_APP_BACK in t,
        MARK_APP_BACK,
        click_timeout,
        f"boot {boot.phase} back",
    )
    dt_fg: float | None = None
    if boot.wait_any([MARK_FG_LEAVE], BACK_SETTLE_CAP_S):
        dt_fg = time.monotonic() - t_back
        log(f"boot {boot.phase}: 返回键到 {MARK_FG_LEAVE} 用了 {dt_fg:.1f}s")
    else:
        warn(f"boot {boot.phase}: 返回键后 {BACK_SETTLE_CAP_S:.0f} 秒没等到 {MARK_FG_LEAVE}（启动器没离开前台）——照拍，只记不断")
    time.sleep(SCREEN_SETTLE_S)
    r_back = prod_smoke().changed_ratio(base_shot, screen_shot(boot, "desk"), rect)
    log(f"boot {boot.phase}: 返回键后内容带对基线变化占比 {r_back:.4f}（0 上下 = 桌面回来了；只记不断）")
    return r_back, dt_fg


def run_dual_boot(args) -> int:
    preflight(args)
    print_marker_status()
    # 语义点击臂的依赖前置（起 QEMU 前先红）：CLI 得是可执行文件。
    if args.semantic_tap_cli:
        cli = Path(args.semantic_tap_cli)
        if not cli.is_file() or not os.access(cli, os.X_OK):
            raise SmokeError(
                f"--semantic-tap-cli 不可执行：{cli}（先构建 berry CLI）"
            )
    if args.require_markers:
        status = launcher_marker_status()
        missing = [k for k, v in status.items() if v is not True]
        if missing:
            raise SmokeError(
                f"--require-markers：launcher 段④ 标记缺席 {missing}"
                "（合并前请用 --self-test/--dry-run 验 plumbing）"
            )

    run_dir = Path(args.work_dir) if args.work_dir else Path(
        tempfile.mkdtemp(prefix="gui8-smoke.", dir=args.tmp_dir)
    )
    run_dir.mkdir(parents=True, exist_ok=True)
    log(f"run dir：{run_dir}")

    disk = Path(args.data_disk) if args.data_disk else run_dir / "layout.img"
    if disk.exists():
        if not args.reuse_data_disk:
            raise SmokeError(f"数据盘已存在：{disk}（覆盖请删或 --reuse-data-disk）")
        verify_data_disk(disk)
        log(f"复用数据盘：{disk}（sha256={sha256_file(disk)[:16]}…）")
    else:
        disk.parent.mkdir(parents=True, exist_ok=True)
        create_data_disk(disk)
        log(
            f"新数据盘：{disk}（{disk.stat().st_size}B，"
            f"sha256={sha256_file(disk)[:16]}…，LBA0 印章 + 精确 GUI8.SMK）"
        )

    boot_a: Boot | None = None
    boot_b: Boot | None = None
    success = False
    try:
        # ---------------- Boot A ----------------
        boot_a = Boot("A", args, run_dir, disk, "a")
        boot_a.start()
        _wait_boot_batch(boot_a, args.boot_a_timeout)
        _warn_input_armed(boot_a)

        # click ready = snap-to-0 已收敛的状态谓词，**强制在席恰一次**；
        # 缺席即 FAIL，不再 sleep-and-click 回退。
        boot_a.wait_markers([MARK_CLICK_READY], args.click_ready_timeout)
        ready_pos = boot_a.log.text.find(MARK_CLICK_READY)
        if args.semantic_frames:
            seqs = verify_presented_semantics(boot_a.log.text)
            log(f"boot A: semantic page anchors 0→1→2→0 at click ready on frames {seqs}")
        demo_before = boot_a.log.text.count(MARK_APP_DEMO_UP)
        quiet_before = boot_a.log.text.count(MARK_APP_QUIET_UP)
        # 裁决 B 面（波 4 两处重裁之二）：boot 批 0 拉起——点击前
        # APPDEMO up 必须零行，点击后的全日志恰 1 行才成立。
        if demo_before != 0:
            raise SmokeError(
                f"boot A: 点击前 {MARK_APP_DEMO_UP!r} 已有 {demo_before} 行"
                "——boot 批仍拉起 [ui] app（裁决 B 未生效？）",
                boot_a.log_path,
            )
        log(
            f"boot A: click ready 在席（pos={ready_pos}，"
            f"boot 批 APPDEMO up×{demo_before}，deferral 生效）"
        )

        w, h, src = geometry_from_log(boot_a.log)
        cx, cy = cell0_center(w, h)
        log(f"boot A: display {w}x{h}（{src}）→ cell(0,0) 中心 ({cx},{cy})")

        # 语义点击臂：点击前末帧的目标记录核对（恰一条、帧号 == 末条
        # SEMFRAME、UI cell0 独立几何/角色）——失败即红，不回退坐标或 QMP。
        # （--semantic-tap-cli 须与 --semantic-frames 联用——seqs 已在席。）
        sem_target: dict | None = None
        if args.semantic_tap_cli:
            sem_target = verify_semantic_target(
                boot_a.log.text, w, h, seqs, boot_a.log_path
            )
            log(
                f"boot A: SEMTARGET 就绪（帧 {sem_target['frame']}（点击前末帧），"
                f"node {sem_target['node_id']}，格中心 "
                f"({sem_target['x'] + sem_target['w'] // 2},"
                f"{sem_target['y'] + sem_target['h'] // 2})，"
                f"label {sem_target['label']!r}）"
            )
        if args.semantic_frames:
            # 轮 12 读树首片：全树回执（就绪窗口 + 同帧同树一致性）。
            tree_n = verify_semantic_tree(
                boot_a.log.text, w, h, seqs,
                sem_target["record"] if sem_target else None,
                boot_a.log_path,
            )
            log(f"boot A: SEMTREE 全树就绪 n={tree_n}（含 SEMTARGET 同帧一致性）")

        boot_a.qmp_connect()
        # 点开前的基线帧（看屏幕的参照）；尺寸要对上串口几何，对不上就是截屏面不对，fail closed。
        rect = content_rect(w, h)
        base_shot = baseline_shot(boot_a, w, h)
        # aged 用例锚点：click ready 门已过、demo_before/quiet_before 快照
        # 已取——静置窗后原快照续用（aged 期冒出的 up 行会被精确计数
        # 验证面 FAIL 兜住，不静默吞）。qmp 连接在 vnc 形下同样在席
        # （quit 收尾 + query-vnc 端口发现都走它）。
        _aged_wait("boot A", args.aged_minutes)
        if sem_target is not None:
            # 真实 subprocess 调 CLI 注入（真连 RFB 真发指针事件）；客机执行
            # 仍由下面的 CLICK/APPDEMO 等待窗断——不拿发送当执行。
            _semantic_tap_click(boot_a, sem_target, w, h, args.semantic_tap_cli)
        else:
            _inject_click(boot_a, cx, cy, w, h)

        # 点击后等待三项同时成立：CLICK 恰一、LAYOUTW、新增 APPDEMO up。
        # （批B BANDR 不入等待集——首触发 = guifbd seed 自验证拍，boot 期
        # BANDC 同拍已落，远早于点击。）
        try:
            boot_a.log.wait_until(
                boot_a.proc,
                lambda t: re.search(RE_CLICK_N1, t) is not None
                and MARK_LAYOUTW in t
                and t.count(MARK_APP_DEMO_UP) > demo_before,
                f"{MARK_CLICK} + {MARK_LAYOUTW} + 新 {MARK_APP_DEMO_UP}",
                args.click_timeout,
                "boot A click",
            )
        except MissingMarkers:
            text = boot_a.log.text
            miss = []
            if re.search(RE_CLICK_N1, text) is None:
                miss.append(MARK_CLICK)
            if MARK_LAYOUTW not in text:
                miss.append(MARK_LAYOUTW)
            if text.count(MARK_APP_DEMO_UP) <= demo_before:
                miss.append(f"新 {MARK_APP_DEMO_UP}")
            raise MissingMarkers(
                "boot A click",
                ", ".join(miss) or f"{MARK_CLICK} + {MARK_LAYOUTW}",
                args.click_timeout,
                boot_a.log_path,
            ) from None

        # 看屏幕：首帧到了拍一张，内容带对基线要变够；再等 SCREEN_HOLD_S 秒拍一张，窗还得在。
        r_open, r_hold = open_and_hold(boot_a, base_shot, rect, args.click_timeout)
        # 画廊首屏的文字与符号样张：读数不缺字、不空白；真屏上汉字、中西文混排、小字与符号
        # 每一枚都有墨、有过渡色（窗留在屏上之后量——拍的是稳定帧）。
        text_profs = text_on_screen(boot_a, w, h, args.click_timeout)
        r_back, _dt_fg = back_and_shoot(boot_a, w, h, base_shot, rect, args.click_timeout)
        _shots_to_png(boot_a.run_dir)
        # 先停 QEMU 再对最终串口日志做精确计数（重复/顺序假绿 fail loud）。
        watcher_a = boot_a.log
        log_path_a = boot_a.log_path
        boot_a.stop()
        boot_a = None
        watcher_a.poll()
        verify_boot_a_click(
            watcher_a.text, ready_pos, demo_before, quiet_before, log_path_a,
            semantic_frames=args.semantic_frames,
        )
        if args.semantic_frames:
            log(f"boot A: semantic page anchors 0→1→2→0 verified on frames {seqs}")
        if args.semantic_tap_cli:
            # 终态重验（停机后读完全量串口）：恰一条、点击前末帧、晚到零
            # ——点击/返回/停机期间才到的任何 SEMTARGET 数据一律拒绝。
            full_seqs = verify_presented_semantics(watcher_a.text)
            full_target = verify_semantic_target(watcher_a.text, w, h, full_seqs, log_path_a)
            full_n = verify_semantic_tree(
                watcher_a.text, w, h, full_seqs, full_target["record"], log_path_a
            )
            if full_n != tree_n:
                raise SmokeError(
                    f"boot A: SEMTREE 终态 n={full_n} != 就绪 n={tree_n}", log_path_a
                )
            log("boot A: SEMTARGET 终态 ok（恰一条、点击前末帧、晚到零）")
            log(f"boot A: SEMTREE 终态 ok（n={full_n}，晚到零，同帧同树一致）")
        verify_vector_text("A", watcher_a.text, log_path_a)
        log(
            "boot A: 精确计数 CLICK×1 LAYOUTW×1 LAYOUT×0；"
            f"新增 {MARK_APP_DEMO_UP}×1、APPQUIET×0；"
            "guifbd BANDC/BANDR/WMSUB×1；appdemo 建窗与返回键自关各 ≥ 1"
        )

        verify_data_disk(disk)
        cells_a = read_layout_canonical(disk)
        log(
            f"boot A: LAYOUT.JSN 宿主读回 canonical "
            f"{len(LAYOUT_CANONICAL)}B / {len(cells_a)} cells "
            f"（{LAYOUT_CELLS_EXPECTED!r}）"
        )

        if args.only_a:
            success = True
            log(
                "PASS（--only-a）：Boot A 单击 + LAYOUTW + canonical 落盘读回；"
                "Boot B 未跑"
                + (
                    "；语义点击臂：SEMTARGET → berry semantic-tap 真实链路"
                    if args.semantic_tap_cli
                    else ""
                )
            )
            return 0

        # ---------------- Boot B ----------------
        hash_before_b = sha256_file(disk)
        boot_b = Boot("B", args, run_dir, disk, "b")
        boot_b.start()
        boot_b.wait_markers(_boot_base_markers(), args.boot_b_timeout)
        boot_b.wait_regex(RE_LAYOUT_N2, args.boot_b_timeout)

        watcher_b = boot_b.log
        log_path_b = boot_b.log_path
        boot_b.stop()
        boot_b = None
        watcher_b.poll()
        verify_boot_b(watcher_b.text, log_path_b)
        log("boot B: 精确计数 LAYOUT×1 LAYOUTW×0 CLICK×0")
        verify_vector_text("B", watcher_b.text, log_path_b)
        log(f"boot B: {MARK_FONT_OK}；零 {MARK_TEXT_FALLBACK}")

        hash_after_b = sha256_file(disk)
        if hash_before_b != hash_after_b:
            raise SmokeError(
                "boot B: 数据盘字节发生变化——跨 boot 读路径不应重写 "
                f"(before={hash_before_b[:16]}… after={hash_after_b[:16]}…)"
            )
        verify_data_disk(disk)
        cells_b = read_layout_canonical(disk)
        log(
            f"boot B: 数据盘 sha256 前后一致（{hash_after_b[:16]}…），"
            f"LAYOUT.JSN canonical {len(LAYOUT_CANONICAL)}B / "
            f"{len(cells_b)} cells 跨 boot 存活"
        )

        success = True
        log(
            "PASS：EFI GUI 交互相双 boot（A: CLICK ok n=1 + LAYOUTW ok + "
            f"APPDEMO up + 出窗 {r_open:.4f} 留屏 {r_hold:.4f} + 返回键自关 + "
            f"文字样张有墨有过渡色（{len(text_profs)} 块）；"
            "B: LAYOUT ok n=2 + 零重写 + canonical 109B）"
        )
        return 0
    finally:
        if boot_a is not None:
            # 红在中途时（例如等不到 appdemo: back, closing）也要有像素证据：拍到的截屏一律转 PNG 再收靴。
            _shots_to_png(boot_a.run_dir)
            boot_a.stop()
        if boot_b is not None:
            boot_b.stop()
        if success and not args.keep:
            shutil.rmtree(run_dir, ignore_errors=True)
        else:
            log(f"artifacts 保留：{run_dir}")
            log(f"  串口：{run_dir}/boot-a.log{'' if args.only_a else f' / {run_dir}/boot-b.log'}")
            log(f"  数据盘：{disk}")
            log(f"  命令：{run_dir}/boot-a.cmd.txt{'' if args.only_a else f' / {run_dir}/boot-b.cmd.txt'}")


# =====================================================================
# --normal-boot：哨兵缺席的常态隔离（spawn 仍发生，标记零打印）
# =====================================================================


def run_normal_boot(args) -> int:
    preflight(args)
    print_marker_status()
    if args.only_a:
        raise SmokeError("--normal-boot 与 --only-a 互斥")

    run_dir = Path(args.work_dir) if args.work_dir else Path(
        tempfile.mkdtemp(prefix="gui8-normal.", dir=args.tmp_dir)
    )
    run_dir.mkdir(parents=True, exist_ok=True)
    log(f"normal-boot run dir：{run_dir}")

    disk = Path(args.data_disk) if args.data_disk else run_dir / "normal.img"
    if disk.exists():
        if not args.reuse_data_disk:
            raise SmokeError(f"数据盘已存在：{disk}（覆盖请删或 --reuse-data-disk）")
        verify_data_disk(disk, expect_smoke=False)
        log(f"复用常态盘：{disk}（无 GUI8.SMK，sha256={sha256_file(disk)[:16]}…）")
    else:
        disk.parent.mkdir(parents=True, exist_ok=True)
        create_data_disk(disk, with_smoke=False)
        # 常态桌面默认隐藏 APPDEMO/APPQUIET（官方系统 app 在席时）；
        # 注入 canonical 双 app 布局保持常态隔离点击面，不造 GUI8.SMK。
        write_layout_for_selftest(disk)
        log(
            f"新常态盘：{disk}（{disk.stat().st_size}B，"
            f"sha256={sha256_file(disk)[:16]}…，LBA0 印章，零 GUI8.SMK）"
        )

    boot: Boot | None = None
    success = False
    try:
        boot = Boot("normal", args, run_dir, disk, "normal")
        boot.start()
        _wait_boot_batch(boot, args.boot_a_timeout)
        _warn_input_armed(boot)

        # 快照点 = 注入前（哨兵缺席时 click ready 结构性不打印，不能拿它
        # 当门）。boot 批 deferral 行已吃完（裁决 B：up 行零基线），此后
        # 的新增只能来自本次点击。
        boot.log.poll()
        snapshot_pos = len(boot.log.text)
        demo_before = boot.log.text.count(MARK_APP_DEMO_UP)
        quiet_before = boot.log.text.count(MARK_APP_QUIET_UP)
        if MARK_CLICK_READY in boot.log.text:
            raise SmokeError(
                f"normal boot: 哨兵缺席却打印 {MARK_CLICK_READY!r}——"
                "click ready 未按 GUI8.SMK 门控",
                boot.log_path,
            )

        w, h, src = geometry_from_log(boot.log)
        cx, cy = cell0_center(w, h)
        log(f"normal-boot: display {w}x{h}（{src}）→ cell(0,0) 中心 ({cx},{cy})")

        boot.qmp_connect()
        log("normal-boot: QMP 注入单击（abs → btn down → btn up）")
        boot.qmp.click(cx, cy, w, h)

        try:
            boot.log.wait_until(
                boot.proc,
                lambda t: t.count(MARK_APP_DEMO_UP) > demo_before,
                f"新 {MARK_APP_DEMO_UP}（常态 spawn 活证）",
                args.click_timeout,
                "normal boot click",
            )
        except MissingMarkers:
            raise MissingMarkers(
                "normal boot click",
                f"新 {MARK_APP_DEMO_UP}（常态 spawn 活证）",
                args.click_timeout,
                boot.log_path,
            ) from None

        watcher = boot.log
        log_path = boot.log_path
        boot.stop()
        boot = None
        watcher.poll()
        verify_normal_boot(
            watcher.text, snapshot_pos, demo_before, quiet_before, log_path
        )
        verify_data_disk(disk, expect_smoke=False)
        log(
            "normal-boot: spawn 仍发生（新增 APPDEMO up×1），"
            "且 CLICK/LAYOUTW/LAYOUT/click ready/SEMFRAME/SEMTARGET 全零"
        )

        success = True
        log("PASS（--normal-boot）：哨兵缺席的常态点击隔离成立")
        return 0
    finally:
        if boot is not None:
            boot.stop()
        if success and not args.keep:
            shutil.rmtree(run_dir, ignore_errors=True)
        else:
            log(f"artifacts 保留：{run_dir}")
            log(f"  串口：{run_dir}/boot-normal.log")
            log(f"  数据盘：{disk}")
            log(f"  命令：{run_dir}/boot-normal.cmd.txt")

# =====================================================================
# dry-run
# =====================================================================


def dry_run(args) -> int:
    preflight(args)
    print_marker_status()
    run_dir = Path(args.work_dir) if args.work_dir else Path(
        tempfile.mkdtemp(prefix="gui8-smoke-dry.", dir=args.tmp_dir)
    )
    run_dir.mkdir(parents=True, exist_ok=True)
    normal = bool(args.normal_boot)
    try:
        disk = Path(args.data_disk) if args.data_disk else (
            run_dir / ("normal.img" if normal else "layout.img")
        )
        if disk.exists():
            verify_data_disk(disk, expect_smoke=not normal)
        else:
            create_data_disk(disk, with_smoke=not normal)
        log(f"dry-run: mode  = {'normal-boot（无 GUI8.SMK）' if normal else 'dual-boot（精确 GUI8.SMK）'}")
        log(f"dry-run: input-path = {args.input_path}（boot A 单击注入通路）")
        log(f"dry-run: image = {args.image}")
        log(f"dry-run: code  = {args.code}")
        log(f"dry-run: vars  = {args.vars or '(未给；每 boot 仍产 fresh blank)'}")
        log(f"dry-run: disk  = {disk}（sha256={sha256_file(disk)}）")
        log(f"dry-run: disk 根目录 = {Fat12Volume(disk).list_root()}")
        if normal:
            markers = [
                MARK_BERRYBOOT,
                MARK_ROOTFS,
                MARK_APP_N10,
                MARK_LAUNCH,
                MARK_PAGE,
                MARK_APP_DEMO_UP,
                f"ZERO {MARK_CLICK_ANY} / {MARK_LAYOUTW} / {MARK_LAYOUT} / "
                f"{MARK_CLICK_READY} / {SEMFRAME_TOKEN} / {SEMTARGET_TOKEN}",
            ]
            cmd = qemu_command(
                args,
                disk,
                run_dir / "vars-normal.fd",
                Path(args.tmp_dir) / "gui8-smoke-sock.XXXXXXXX" / "qmp-normal.sock",
                run_dir / "boot-normal.log",
            )
            log(f"dry-run: boot NORMAL QEMU = {shlex.join(cmd)}")
            log(f"dry-run: boot NORMAL 期望标记 = {markers}")
        else:
            if args.semantic_frames:
                log("dry-run: boot A 就绪时与停机后各验 SEMFRAME：click ready 前恰四条、之后零条")
            if args.semantic_tap_cli:
                log(
                    "dry-run: 语义点击臂 = --semantic-tap-cli（点击前末帧的 "
                    "SEMTARGET 记录 → 独立核对 → 真实 subprocess 调 "
                    f"{args.semantic_tap_cli} 注入；客机执行由 CLICK/APPDEMO "
                    "标记面断，失败不回退坐标或 QMP）"
                )
            for suffix, markers, zero in (
                (
                    "a",
                    [
                        MARK_BERRYBOOT,
                        MARK_ROOTFS,
                        MARK_APP_N10,
                        MARK_LAUNCH,
                        MARK_PAGE,
                        MARK_APP_DEMO_UP,
                        MARK_CLICK_READY,
                        MARK_CLICK,
                        MARK_LAYOUTW,
                    ],
                    [MARK_LAYOUT],
                ),
                (
                    "b",
                    [
                        MARK_BERRYBOOT,
                        MARK_ROOTFS,
                        MARK_APP_N10,
                        MARK_LAUNCH,
                        MARK_PAGE,
                        "LAYOUT ok n=2",
                    ],
                    [MARK_LAYOUTW, MARK_CLICK_ANY],
                ),
            ):
                cmd = qemu_command(
                    args,
                    disk,
                    run_dir / f"vars-{suffix}.fd",
                    Path(args.tmp_dir) / "gui8-smoke-sock.XXXXXXXX" / f"qmp-{suffix}.sock",
                    run_dir / f"boot-{suffix}.log",
                )
                log(f"dry-run: boot {suffix.upper()} QEMU = {shlex.join(cmd)}")
                log(
                    f"dry-run: boot {suffix.upper()} 期望标记 = {markers}；"
                    f"零标记 = {zero}"
                )
            log(
                f"dry-run: LAYOUT.JSN 验收 = 恰 {len(LAYOUT_CANONICAL)} canonical "
                f"bytes + {LAYOUT_CELLS_EXPECTED!r}"
            )
            log(
                "dry-run: boot A 看屏幕 = 点开前拍基线 → 等 "
                f"{MARK_APP_FIRST_FRAME} 后内容带（状态栏之下、导航带之上，800x600 为 "
                f"{content_rect(800, 600)}）对基线变化 ≥ {SCREEN_OPEN_MIN} → 再等 {SCREEN_HOLD_S:.0f} 秒仍 "
                f"≥ {SCREEN_OPEN_MIN}；返回键 {back_center(800, 600)} 后等 {MARK_APP_BACK}；"
                f"标记表另要求 {MARK_APP_WINDOW} 与 {MARK_APP_BACK} 各至少 1 行"
            )
        w, h = 800, 600
        cx, cy = cell0_center(w, h)
        log(f"dry-run: 800x600 cell(0,0) 中心 = ({cx},{cy})")
        log("DRY-RUN PASS（未启动 QEMU）")
        return 0
    finally:
        if not args.keep:
            shutil.rmtree(run_dir, ignore_errors=True)
        else:
            log(f"dry-run artifacts 保留：{run_dir}")


# =====================================================================
# --self-test（无 QEMU：FAT12 / 几何 / 日志谓词 / QMP 协议）
# =====================================================================


class DummyProc:
    def poll(self):
        return None


class MockQmp:
    """最小 QMP server：greeting/握手 + input-send-event（首轮拒 device）
    + screendump（按 frames 脚本逐次落盘 P6，末帧保持）。"""

    def __init__(self, path: Path):
        self.path = str(path)
        self.srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.srv.bind(self.path)
        self.srv.listen(1)
        self.srv.settimeout(10.0)
        self.batches: list[list] = []
        # screendump 脚本：整份 P6 字节；每次请求弹出首帧，只剩一帧时保持。
        self.frames: list[bytes] = []
        self.dumps: list[str] = []
        # btn-up 批到达时的回调 (abs_x, abs_y)——流程回放夹具据此回放客机。
        self.on_up = None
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
                if cmd == "qmp_capabilities":
                    self._send(conn, {"return": {}})
                elif cmd == "input-send-event":
                    if "device" in args:
                        self.error = AssertionError(
                            "input-send-event 不应带 device 键"
                        )
                        self._send(conn, {"return": {}})
                    else:
                        self.batches.append(args.get("events") or [])
                        self._fire_on_up()
                        self._send(conn, {"return": {}})
                elif cmd == "screendump":
                    fn = args.get("filename") or ""
                    self.dumps.append(fn)
                    if self.frames:
                        frame = self.frames.pop(0) if len(self.frames) > 1 else self.frames[0]
                        Path(fn).write_bytes(frame)
                    else:
                        # 没排帧脚本时写一张 4x2 的 PPM（QMP 直通臂的自检读回它）。
                        with open(fn, "wb") as fh:
                            fh.write(b"P6\n4 2\n255\n" + bytes((1, 2, 3)) * 8)
                    self._send(conn, {"return": {}})
                elif cmd == "quit":
                    self._send(conn, {"return": {}})
                    break
                else:
                    self._send(conn, {"return": {}})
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

    def _fire_on_up(self) -> None:
        """btn-up 批已入 batches：回调落点（取上一批 btn-down 随行的 abs）。"""
        ups = [
            e
            for e in self.batches[-1]
            if e.get("type") == "btn" and not e["data"].get("down", True)
        ]
        if not ups or self.on_up is None:
            return
        prev = self.batches[-2] if len(self.batches) > 1 else []
        xy = {e["data"]["axis"]: e["data"]["value"] for e in prev if e.get("type") == "abs"}
        self.on_up(xy.get("x", -1), xy.get("y", -1))


class MockRfb:
    """最小 RFB server（自检）：无鉴权 3.8 握手 + 分段发送夹逼读侧
    leftover 缓冲 + 全量记录客户端字节流（三铁律字节级对拍）。"""

    # ServerInit 像素格式 16B（bpp32/depth24/LE/truecolor + rgb max +
    # shift + pad）——input-only 客户端不消费，只占位。
    PIXFMT = bytes(
        [32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 0, 16, 8, 0, 0, 0]
    )

    def __init__(self):
        self.srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.srv.bind(("127.0.0.1", 0))
        self.srv.listen(1)
        self.srv.settimeout(10.0)
        self.port = self.srv.getsockname()[1]
        self.client_stream = b""
        self.error: Exception | None = None
        self.thread = threading.Thread(target=self._serve, daemon=True)

    def start(self):
        self.thread.start()
        return self

    def _serve(self):
        name = b"QEMU (gui8-mock)"
        try:
            conn, _ = self.srv.accept()
            conn.settimeout(10.0)
            # 分段计划：version 与安全类型清单挤一坨（12B 版本读须留 2B
            # leftover）；安全 result 拆 1B+3B（后半与 ServerInit 宽高同
            # 坨）；像素格式拆 7B+9B（后半与名长同坨）——粘包/半包双向
            # 夹逼 _read_exact 的 leftover 路径（铁律二）。
            conn.sendall(b"RFB 003.008\n" + b"\x01\x01")
            time.sleep(0.05)
            conn.sendall(b"\x00")
            time.sleep(0.05)
            conn.sendall(b"\x00\x00\x00" + struct.pack(">HH", 800, 600))
            time.sleep(0.05)
            conn.sendall(self.PIXFMT[:7])
            time.sleep(0.05)
            conn.sendall(
                self.PIXFMT[7:] + struct.pack(">I", len(name)) + name
            )
            # 客户端应发恰 40B：版本 12 + 安全选择 1 + ClientInit 1 +
            # SetEncodings 8 + PointerEvent×3 各 6（多一字节即 pad 违律）。
            buf = bytearray()
            while len(buf) < 40:
                chunk = conn.recv(40 - len(buf))
                if not chunk:
                    break
                buf += chunk
            self.client_stream = bytes(buf)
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


# —— 自检夹具：极小假 berry CLI（--semantic-tap-cli 臂）。真子进程、罐头
#    响应——不重做 CLI 的 P0 规划/期望比对/RFB 门（那些归 tools/berry 自测
#    与实靴），只命中 rig 侧验收：调用形（真 flags 落档）、结构化响应验收
#    与失败不回退。MODE 逐档篡改一域供负样本。——
_TAP_STUB_SRC = '''#!/usr/bin/env python3
import json
import sys

MODE = __MODE__
argv = sys.argv[1:]
assert argv and argv[0] == "semantic-tap", argv
flags = {}
i = 1
while i < len(argv):
    if argv[i] in ("--run", "--input", "--expect", "--node-id"):
        flags[argv[i]] = argv[i + 1]
        i += 2
    else:
        i += 1
for k in ("--run", "--input", "--expect", "--node-id"):
    assert k in flags, k
with open(flags["--run"] + "/stub.flags.json", "w") as fh:
    fh.write(json.dumps(flags))
if MODE == "fail":
    print(json.dumps({"v": 1, "t": "error", "code": 3, "message": "stub"}))
    sys.exit(3)
resp = {
    "v": 1, "t": "semantic_tap", "schema": "berry.semantic-tap.v1",
    "source": "offline-file", "run": flags["--run"],
    "node_id": int(flags["--node-id"]), "x": 115, "y": 146,
    "screen": [800, 600], "status": "sent",
    "guest_confirmed": False, "frame_confirmed": False,
}
if MODE == "planned":
    resp["status"] = "planned"
elif MODE == "x-off":
    resp["x"] = 116
elif MODE == "guest-confirmed":
    resp["guest_confirmed"] = True
elif MODE == "bad-json":
    print("{oops")
    sys.exit(0)
print(json.dumps(resp))
'''


def _tap_stub_cli(tmp: Path, mode: str) -> Path:
    """极小假 berry CLI：罐头 sent 响应 + MODE 篡改一档（真子进程入口）。"""
    path = tmp / f"berry-tap-stub-{mode}.py"
    path.write_text(_TAP_STUB_SRC.replace("__MODE__", repr(mode)), encoding="utf-8")
    path.chmod(0o755)
    return path


class WarnCapture:
    """自检夹具：临时接管模块级 warn（收集告警行），退出时还原。"""

    def __init__(self):
        self.lines: list = []
        self.saved = None

    def __enter__(self):
        global warn
        self.saved = warn
        warn = self.lines.append
        return self.lines

    def __exit__(self, *_exc):
        global warn
        warn = self.saved
        return False


class PatchGlobal:
    """自检夹具：临时替换模块级名字（名 → 值），退出时还原。"""

    def __init__(self, **names):
        self.names = names
        self.saved: dict = {}

    def __enter__(self):
        mod = globals()
        for key, val in self.names.items():
            self.saved[key] = mod[key]
            mod[key] = val
        return self

    def __exit__(self, *_exc):
        globals().update(self.saved)
        return False


def self_test(args) -> int:
    tmp = Path(tempfile.mkdtemp(prefix="gui8-smoke-selftest.", dir=args.tmp_dir))
    # 自检里的假靴会构造 Boot（每个在 args.tmp_dir 下 mkdtemp 一只 QMP sock 目录）：把 tmp_dir 指进自检自己的
    # 临时目录，收尾一并删——不然每跑一次自检就在 /tmp 漏几只 gui8-smoke-sock.*。
    args = argparse.Namespace(**{**vars(args), "tmp_dir": str(tmp)})

    def expect_error(label: str, fn) -> None:
        try:
            fn()
        except SmokeError:
            return
        raise SmokeError(f"自检负样本未失败：{label}")

    def _red(label: str, fn, needle: str) -> None:
        """负样本不仅要红，还要红在点上：报错里必须带着点名原因的那几个字。"""
        try:
            fn()
        except SmokeError as e:
            if needle not in str(e):
                raise SmokeError(f"自检负样本红得不对：{label}——报错里没有 {needle!r}：{e}") from e
            return
        raise SmokeError(f"自检负样本未失败：{label}")

    verify_semdispatch_form_gate()

    def semantic_line(seq: int, node: int, page: int) -> str:
        record = struct.pack(
            "<IIHHHHBBBB32s", node, 40, 0, 0, 32, 20, 6, 2, 1, 6, f"page {page}".encode()
        )
        return f"launcher: SEMFRAME {seq} {record.hex()}"

    def semantic_sample(lines):
        return "\n".join([*lines, MARK_CLICK_READY, ""])

    try:
        semantic_lines = [semantic_line(seq, node, page) for seq, node, page in (
            (1, 9, 0), (3, 5, 1), (6, 2, 2), (8, 9, 0)
        )]
        if verify_presented_semantics(semantic_sample(semantic_lines)) != [1, 3, 6, 8]:
            raise SmokeError("semantic frames: wrong oracle output")
        u64_max = (1 << 64) - 1
        noisy = "AAAA" + semantic_sample([*semantic_lines[:3], semantic_line(u64_max, 9, 0)])
        if verify_presented_semantics(noisy.replace("\n", "\r\n")) != [1, 3, 6, u64_max]:
            raise SmokeError("semantic frames: noisy serial / CRLF / u64 max")
        for name, lines, reason in (
            ("missing", semantic_lines[:3], "expected four"),
            ("extra", [*semantic_lines, semantic_line(9, 9, 0)], "expected four"),
            ("stray name", ["SEMFRAME:" + semantic_lines[0], *semantic_lines[1:]], "expected four"),
            ("truncated", [semantic_lines[0][:-2], *semantic_lines[1:]], "malformed receipt"),
            ("swapped page", [semantic_lines[0], semantic_lines[2], semantic_lines[1], semantic_lines[3]], "invalid page"),
            ("duplicate frame", [*semantic_lines[:3], semantic_lines[0]], "not increasing"),
            ("zero", [semantic_line(0, 9, 0), *semantic_lines[1:]], "malformed receipt"),
            ("overflow", [*semantic_lines[:3], semantic_line(u64_max + 1, 9, 0)], "exceeds u64"),
        ):
            _red(
                f"semantic frames {name}",
                lambda lines=lines: verify_presented_semantics(semantic_sample(lines)),
                reason,
            )
        _red(
            "semantic frames missing line ending",
            lambda: verify_presented_semantics("\n".join(semantic_lines) + MARK_CLICK_READY),
            "malformed receipt",
        )

        # 0b) 语义点击目标（SEMTARGET）：正例 + 独立核对负样本 + #98 兼容。
        #     记录取 cell(0,0) 的真实形（800x600 → 格 133x133 @ (49,80)，中心
        #     (115,146) == cell0_center）；帧号 = 末条 SEMFRAME 的 8（点击前末帧）。
        def target_line(
            seq: int, node: int, label: bytes, *, x: int = 49, y: int = 80,
            w: int = 133, h: int = 133, role: int = 1, actions: int = 2,
            state: int = 1, parent: int = 40, label_len: int | None = None,
        ) -> str:
            n = len(label) if label_len is None else label_len
            record = struct.pack(
                P0_FMT, node, parent, x, y, w, h, role, actions, state, n,
                label + b"\x00" * (32 - len(label)),
            )
            return f"launcher: SEMTARGET {seq} {record.hex()}"

        def target_sample(target_lines):
            # 客机同拍序：四条页锚回执 → 目标记录 → click ready。
            return "\n".join([*semantic_lines, *target_lines, MARK_CLICK_READY, ""])

        demo_label = "演示".encode()
        good_target = target_line(8, 7, demo_label)
        got = verify_semantic_target(
            target_sample([good_target]), 800, 600, [1, 3, 6, 8]
        )
        if got != {
            "record": bytes.fromhex(good_target.split()[-1]),
            "frame": 8, "node_id": 7, "parent_id": 40, "x": 49, "y": 80,
            "w": 133, "h": 133, "role": 1, "actions": 2, "state": 1,
            "label": "演示",
        }:
            raise SmokeError(f"semantic target: 正例解码异常：{got}")
        noisy_target = "AAAA" + target_sample([good_target])
        if verify_semantic_target(
            noisy_target.replace("\n", "\r\n"), 800, 600, [1, 3, 6, 8]
        ) != got:
            raise SmokeError("semantic target: noisy serial / CRLF 解码漂移")
        for name, lines, reason in (
            ("缺席", [], "exactly one"),
            ("重复", [good_target, target_line(9, 7, demo_label)], "exactly one"),
            ("截断", [good_target[:-2]], "malformed receipt"),
            ("帧号非末帧", [target_line(7, 7, demo_label)], "点击前末帧"),
            ("角色漂移", [target_line(8, 7, demo_label, role=2)], "role 2"),
            ("无 Activate", [target_line(8, 7, demo_label, actions=0)], "Activate"),
            ("不可见", [target_line(8, 7, demo_label, state=0)], "not visible"),
            ("禁用", [target_line(8, 7, demo_label, state=5)], "disabled"),
            ("中心偏移", [target_line(8, 7, demo_label, x=50)], "独立几何"),
            ("出屏", [target_line(8, 7, demo_label, y=500)], "outside screen"),
            ("零宽", [target_line(8, 7, demo_label, w=0)], "zero extents"),
            ("节点为零", [target_line(8, 0, demo_label)], "node"),
            ("节点=父", [target_line(8, 40, demo_label)], "node"),
            ("非 UTF-8 标签", [target_line(8, 7, b"\xff\xfe")], "UTF-8"),
            ("标签尾随非零", [target_line(8, 7, b"AB", label_len=1)], "malformed P0 label"),
        ):
            _red(
                f"semantic target {name}",
                lambda lines=lines: verify_semantic_target(
                    target_sample(lines), 800, 600, [1, 3, 6, 8]
                ),
                reason,
            )
        for name, late, reason in (
            ("晚到完整", target_line(9, 7, demo_label) + "\n", "after click ready"),
            ("晚到残片", MARK_SEMTARGET, "after click ready"),
            ("晚到裸名", "SEMTARGET", "after click ready"),
        ):
            _red(
                f"semantic target {name}",
                lambda late=late: verify_semantic_target(
                    target_sample([good_target]) + late, 800, 600, [1, 3, 6, 8]
                ),
                reason,
            )
        _red(
            "semantic target 就绪前坏前缀",
            lambda: verify_semantic_target(
                target_sample(["SEMTARGET:" + good_target, good_target]),
                800, 600, [1, 3, 6, 8],
            ),
            "exactly one",
        )
        _red(
            "semantic target 缺 click ready 边界",
            lambda: verify_semantic_target(
                "\n".join([*semantic_lines, good_target]) + "\n", 800, 600, [1, 3, 6, 8]
            ),
            "missing click-ready boundary",
        )
        _red(
            "semantic target 缺 SEMFRAME 末帧",
            lambda: verify_semantic_target(
                target_sample([good_target]), 800, 600, []
            ),
            "点击前末帧",
        )
        log(
            "self-test: SEMTARGET ok（正例/CRLF；缺席、重复、截断、帧号、角色、"
            "Activate/可见/禁用、几何、出屏、零宽、节点、UTF-8、标签形态、晚到、"
            "缺边界各红在点上）"
        )

        # 0b2) 语义全树（SEMTREE，轮 12 读树首片）：正例 + 独立核对负样本。
        #      构造 34 条合法 P0（帧号 8 = 末条 SEMFRAME）：1 条可激活按钮
        #      （含 SEMTARGET 记录本体）、33 条静默格。
        def tree_entry(i: int, node: int, label: bytes, *, x: int = 0, y: int = 0,
                       w: int = 100, h: int = 20, role: int = 2, actions: int = 0,
                       state: int = 1, parent: int = 40) -> str:
            record = struct.pack(
                P0_FMT, node, parent, x, y, w, h, role, actions, state,
                len(label), label + b"\x00" * (32 - len(label)),
            )
            return f"launcher: SEMTREE {i} {record.hex()}"

        def tree_sample(tree_lines, end_n=34, end_p=8):
            return "\n".join([
                *semantic_lines, *tree_lines,
                f"launcher: SEMTREE end n={end_n} p={end_p}",
                MARK_CLICK_READY, "",
            ])

        tree_lines = [tree_entry(i, 100 + i, f"格{i}".encode()) for i in range(33)]
        # 末条 = 目标本体（node 7 与 good_target 同记录——含 Activate+可见）。
        tree_lines.append(
            f"launcher: SEMTREE 33 {good_target.split()[-1]}"
        )
        # 出帽负例：40 条静默 + 目标 = 41 行真超 A11Y_MAX。
        over_lines = [tree_entry(i, 200 + i, f"帽{i}".encode()) for i in range(40)]
        over_lines.append(f"launcher: SEMTREE 40 {good_target.split()[-1]}")
        tree_full = tree_sample(tree_lines)
        n = verify_semantic_tree(tree_full, 800, 600, [1, 3, 6, 8])
        if n != 34:
            raise SmokeError(f"semantic tree: 正例 n={n} != 34")
        rec = verify_semantic_tree(
            tree_full, 800, 600, [1, 3, 6, 8], bytes.fromhex(good_target.split()[-1])
        )
        if rec != 34:
            raise SmokeError("semantic tree: 同帧同树一致性正例异常")
        if verify_semantic_tree(
            "AAAA" + tree_full.replace("\n", "\r\n"), 800, 600, [1, 3, 6, 8]
        ) != 34:
            raise SmokeError("semantic tree: noisy serial / CRLF 解码漂移")
        # 负样本（仿 SEMTARGET 自检手法——删行/n 漂移/重复节点/目标不在集合/晚到）。
        for name, text, reason in (
            ("缺席", tree_sample(tree_lines[:33]), "实际条目行数 33"),
            ("n 与行数不符", tree_sample(tree_lines, end_n=33), "实际条目行数 34"),
            ("end 重复", tree_full.replace(MARK_CLICK_READY, f"launcher: SEMTREE end n=34 p=8\n{MARK_CLICK_READY}"), "exactly one end"),
            ("帧号非末帧", tree_sample(tree_lines, end_p=7), "点击前末帧"),
            ("出帽", tree_sample(over_lines, end_n=41), "地板/帽"),
            ("无 Activate", tree_sample(
                [tree_entry(i, 100 + i, f"格{i}".encode(), actions=0, state=1)
                 for i in range(33)] + [tree_entry(33, 7, demo_label, actions=0)]), "Activate"),
        ):
            _red(
                f"semantic tree {name}",
                lambda text=text: verify_semantic_tree(text, 800, 600, [1, 3, 6, 8]),
                reason,
            )
        dup = tree_lines[:]
        dup[5] = tree_entry(5, 100, "格0".encode())  # node 100 与条目 0 重复
        _red(
            "semantic tree 重复 node",
            lambda: verify_semantic_tree(tree_sample(dup), 800, 600, [1, 3, 6, 8]),
            "重复",
        )
        out = tree_lines[:]
        out[33] = tree_entry(33, 777, "格33".encode(), role=1, actions=2)  # 目标不在集合（仍含 Activate+可见）
        _red(
            "semantic tree 目标不在集合",
            lambda: verify_semantic_tree(
                tree_sample(out), 800, 600, [1, 3, 6, 8],
                bytes.fromhex(good_target.split()[-1]),
            ),
            "不在全树集合",
        )
        for name, late in (
            ("晚到完整", tree_entry(0, 999, "晚".encode()) + "\n"),
            ("晚到残片", MARK_SEMTREE),
            ("晚到裸名", "SEMTREE"),
        ):
            _red(
                f"semantic tree {name}",
                lambda late=late: verify_semantic_tree(
                    tree_full + late, 800, 600, [1, 3, 6, 8]
                ),
                "after click ready",
            )
        _red(
            "semantic tree 截断行",
            lambda: verify_semantic_tree(
                tree_sample([*tree_lines[:-1], tree_lines[-1][:-2]]),
                800, 600, [1, 3, 6, 8],
            ),
            "实际条目行数 33",
        )
        log(
            "self-test: SEMTREE ok（正例/CRLF/n=34；缺席、n 漂移、end 重复、帧号、"
            "出帽、无 Activate、重复 node、目标不在集合、晚到、截断各红在点上）"
        )
        # 0c) 语义点击注入（--semantic-tap-cli）：极小假 CLI（真子进程、罐头
        #     响应）+ 假 QMP（query-vnc 端口发现）——调用形、临时四件套、结构
        #     化响应验收与失败不回退。CLI 自身的 P0 规划/期望比对/RFB 门归
        #     tools/berry 自测与实靴。
        def _drop_sock_dir(boot: Boot) -> None:
            shutil.rmtree(boot.sock_dir, ignore_errors=True)

        class _TapQmp:
            """query-vnc 桩：只答端口发现；别的命令报错（点击必须走 CLI 的
            RFB，不走 QMP——失败不回退）。"""

            def __init__(self, port: int):
                self.port = port
                self.calls: list[str] = []

            def execute(self, cmd, arguments=None):
                self.calls.append(cmd)
                if cmd == "query-vnc":
                    return {"enabled": True, "service": str(self.port)}
                raise AssertionError(f"tap 桩外的 QMP 命令：{cmd}")

        def _tap_boot(name: str) -> Boot:
            d = tmp / f"tap-{name}"
            d.mkdir()
            fb = Boot("A", args, d, d / "disk.img", "a")
            fb.qmp = _TapQmp(5999)  # type: ignore[assignment]
            return fb

        tap_target = verify_semantic_target(target_sample([good_target]), 800, 600, [1, 3, 6, 8])
        stub_good = _tap_stub_cli(tmp, "good")
        fb = _tap_boot("ok")
        with contextlib.redirect_stdout(io.StringIO()):
            _semantic_tap_click(fb, dict(tap_target), 800, 600, str(stub_good))
        # 临时显式四件套 + 真实 subprocess 调用形（CLI 实拍到的 flags）：
        # display_mode / QMP 查得端口 / 原始 P0 字节 / 完整期望 / 旗标对上。
        tap_dir = fb.run_dir / "sem-tap"
        expect_want = {
            "v": 1, "t": "semantic_snapshot",
            "schema": "berry.semantic-snapshot.v1", "source": "offline-file",
            "regions": [{
                "node_id": 7, "parent_id": 40, "x": 49, "y": 80, "w": 133,
                "h": 133, "role": 1, "actions": 2, "state": 1, "label": "演示",
            }],
        }
        for got_f, want_f, what in (
            (json.loads((tap_dir / "meta.json").read_text(encoding="utf-8")),
             {"display_mode": "800x600@60"}, "meta.json display_mode"),
            ((tap_dir / "vnc.port").read_text(encoding="utf-8").strip(),
             "5999", "vnc.port != query-vnc 查得端口"),
            ((tap_dir / "ui.p0").read_bytes(),
             struct.pack(P0_FMT, 7, 40, 49, 80, 133, 133, 1, 2, 1, 6,
                         demo_label + b"\x00" * (32 - len(demo_label))),
             "有界 P0 != 重打包 52B 记录"),
            (json.loads((tap_dir / "expect.json").read_text(encoding="utf-8")),
             expect_want, "完整期望构造"),
            (json.loads((tap_dir / "stub.flags.json").read_text(encoding="utf-8")),
             {"--run": str(tap_dir), "--input": str(tap_dir / "ui.p0"),
              "--expect": str(tap_dir / "expect.json"), "--node-id": "7"},
             "CLI 调用形漂移"),
        ):
            if got_f != want_f:
                raise SmokeError(f"语义点击臂 {what}：{got_f!r}")
        if fb.qmp.calls != ["query-vnc"]:
            raise SmokeError(
                f"语义点击臂对 QMP 只该问 query-vnc（端口发现），实得 {fb.qmp.calls}"
            )
        _drop_sock_dir(fb)
        # 负样本：响应逐域漂移/坏 JSON/非零退出各红，且不回退坐标或 QMP。
        for mode, needle in (
            ("planned", "status"),
            ("x-off", "x,y"),
            ("guest-confirmed", "guest_confirmed"),
            ("bad-json", "非 JSON"),
            ("fail", "退出码 3"),
        ):
            fb = _tap_boot(f"bad-{mode}")
            stub = _tap_stub_cli(tmp, mode)
            _red(
                f"semantic-tap CLI {mode}",
                lambda fb=fb, stub=stub: _semantic_tap_click(
                    fb, dict(tap_target), 800, 600, str(stub)
                ),
                needle,
            )
            _drop_sock_dir(fb)
        if SEM_TAP_TIMEOUT_S != 60.0:
            raise SmokeError(
                f"SEM_TAP_TIMEOUT_S 现值 {SEM_TAP_TIMEOUT_S!r} ≠ 登记值 60.0："
                "改值要同步改自检"
            )
        # 限定门：--semantic-tap-cli 缺任一联用旗（含 qmp 通路）显式拒（rc=2）。
        for argv, label in (
            (["--semantic-tap-cli", "x"], "缺全部联用旗"),
            (["--semantic-tap-cli", "x", "--only-a"], "缺 --semantic-frames"),
            (["--semantic-tap-cli", "x", "--only-a", "--semantic-frames"], "缺 --input-path vnc"),
            (
                ["--semantic-tap-cli", "x", "--only-a", "--semantic-frames", "--input-path", "qmp"],
                "qmp 通路",
            ),
        ):
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                rc = main(argv)
            if rc != 2:
                raise SmokeError(f"{label}：--semantic-tap-cli 限定未拒（rc={rc}）")
        seen_tap: dict = {}

        def _tap_runner(a):
            seen_tap["cli"] = a.semantic_tap_cli
            return 0

        saved_runner = MODE_RUNNERS["dual-boot"]
        MODE_RUNNERS["dual-boot"] = _tap_runner
        try:
            with contextlib.redirect_stdout(io.StringIO()):
                rc = main(
                    [
                        "--semantic-tap-cli", str(stub_good),
                        "--only-a", "--semantic-frames",
                        "--input-path", "vnc",
                    ]
                )
        finally:
            MODE_RUNNERS["dual-boot"] = saved_runner
        if rc != 0 or seen_tap.get("cli") != str(stub_good):
            raise SmokeError(
                f"--semantic-tap-cli 正例派发异常：rc={rc} seen={seen_tap}"
            )
        log(
            "self-test: 语义点击注入 ok（真子进程假 CLI：临时 meta.json/"
            "vnc.port/有界 P0/完整期望四件套与调用形对上、QMP 只答 query-vnc；"
            "status/坐标/客机确认漂移、坏 JSON、退出码 3 各红且不回退；限定门 "
            "rc=2、正例派发到位）"
        )

        # 1) FAT12 + 印章 + 精确 GUI8.SMK payload
        disk = tmp / "layout.img"
        create_data_disk(disk)
        verify_data_disk(disk)
        if Fat12Volume(disk).read_file(SMK_NAME11) != SMK_MAGIC:
            raise SmokeError("GUI8.SMK 读回 != 精确 magic")
        roots = Fat12Volume(disk).list_root()
        if "GUI8    SMK" not in roots:
            raise SmokeError(f"自检 FAT12 根目录异常：{roots}")
        log(f"self-test: FAT12 ok（GUI8.SMK 精确 magic，根目录 {roots}）")

        # 1b) 无哨兵盘：常态校验通过，冒烟校验 fail closed
        no_smk = tmp / "no-smk.img"
        create_data_disk(no_smk, with_smoke=False)
        verify_data_disk(no_smk, expect_smoke=False)
        expect_error(
            "缺 GUI8.SMK 仍进冒烟支路", lambda: verify_data_disk(no_smk)
        )
        expect_error(
            "哨兵盘冒充常态盘",
            lambda: verify_data_disk(disk, expect_smoke=False),
        )
        log("self-test: 无哨兵盘 ok（常态接受 / 冒烟 fail closed）")

        # 1c) 用户自造同名文件但 payload 错：必须 fail closed
        bad_smk = tmp / "bad-smk.img"
        create_data_disk(bad_smk, with_smoke=False)
        Fat12Volume(bad_smk).add_file(SMK_NAME11, SMK_MAGIC.rstrip(b"\n"))
        expect_error(
            "同名 GUI8.SMK 错 payload", lambda: verify_data_disk(bad_smk)
        )
        bad_smk2 = tmp / "bad-smk2.img"
        create_data_disk(bad_smk2, with_smoke=False)
        Fat12Volume(bad_smk2).add_file(SMK_NAME11, SMK_MAGIC + b"x")
        expect_error(
            "GUI8.SMK magic 带尾随字节", lambda: verify_data_disk(bad_smk2)
        )
        log("self-test: 错 payload ok（缺 LF / 尾随字节均 fail closed）")

        # 1d) LAYOUT.JSN 恰 109 canonical bytes + 精确双 cell
        write_layout_for_selftest(disk)
        blob = Fat12Volume(disk).read_file(LAYOUT_NAME11)
        if blob != LAYOUT_CANONICAL or len(blob) != 109:
            raise SmokeError(
                f"canonical LAYOUT 读回漂移：len={len(blob or b'')}"
            )
        bad_len = tmp / "bad-len.img"
        create_data_disk(bad_len)
        Fat12Volume(bad_len).add_file(LAYOUT_NAME11, LAYOUT_CANONICAL + b"\n")
        expect_error("LAYOUT 多一字节", lambda: read_layout_canonical(bad_len))
        bad_cell = tmp / "bad-cell.img"
        create_data_disk(bad_cell)
        bad_payload = LAYOUT_CANONICAL.replace(b"APPDEMO", b"APPDEMX")
        if len(bad_payload) != 109:
            raise SmokeError("自检坏 cell payload 长度漂移")
        Fat12Volume(bad_cell).add_file(LAYOUT_NAME11, bad_payload)
        expect_error("LAYOUT 错 app id", lambda: read_layout_canonical(bad_cell))
        bad_page = tmp / "bad-page.img"
        create_data_disk(bad_page)
        Fat12Volume(bad_page).add_file(
            LAYOUT_NAME11, LAYOUT_CANONICAL.replace(b'"page":3', b'"page":2')
        )
        expect_error("LAYOUT 错 page", lambda: read_layout_canonical(bad_page))
        log(
            "self-test: LAYOUT canonical ok（109B 精确双 cell；超长/错 id/错 page 均 FAIL）"
        )

        # 2) 几何（统一显示模型：800×600 密度 5/3、5×2 网格；1080×1920 密度 3、4×5 网格）
        if cell0_center(800, 600) != (115, 146):
            raise SmokeError(f"cell0_center 异常：{cell0_center(800, 600)}")
        if cell0_center(1080, 1920) != (156, 282):
            raise SmokeError(f"cell0_center 1080x1920 异常：{cell0_center(1080, 1920)}")
        log("self-test: geometry ok（800x600→(115,146)，1080x1920→(156,282)）")

        # 3) 日志谓词 + 缺标记显式失败
        lp = tmp / "fake.log"
        lp.write_text("A\nLAUNCH ok\nPAGE ok n=2\n", encoding="utf-8")
        lw = LogWatcher(lp)
        dp = DummyProc()
        lw.wait_markers(dp, [MARK_LAUNCH, MARK_PAGE], 1.0, "self-test log")
        try:
            lw.wait_markers(dp, [MARK_LAUNCH, MARK_LAYOUTW], 0.4, "self-test log")
        except MissingMarkers as e:
            if MARK_LAYOUTW not in str(e):
                raise SmokeError(f"缺标记报错未含 {MARK_LAYOUTW}：{e}") from e
        else:
            raise SmokeError("缺标记未抛 MissingMarkers")
        log("self-test: log predicate ok（缺标记显式 MissingMarkers）")

        # 3b) 精确计数 / 顺序：正向通过 + 每个重复/顺序假绿负样本
        if re.search(RE_LAYOUT_N2, "LAYOUT ok n=2"):
            pass
        else:
            raise SmokeError("LAYOUT n=2 正则未命中正常形态")
        if re.search(RE_LAYOUT_N2, "LAYOUT ok n=20"):
            raise SmokeError("LAYOUT 正则误吞 n=20")
        if re.search(RE_CLICK_N1, "CLICK ok n=10"):
            raise SmokeError("CLICK 正则误吞 n=10")

        # 裁决 B 形：boot 批 deferral 行（非 up 行）+ 点击后恰 1 up 行；
        # guifbd 形：三标记 boot 侧落印（样本按现网时序拟真排布：WMSUB
        # 随首快照先落，BANDC/BANDR seed 对随后——门只计恰一数不锚序）。
        fake_a = (
            f"{MARK_APP_DEMO_DEFERRED}\n"
            f"{MARK_LAYOUTW}\n"
            f"{MARK_WMSUB}\n"
            f"{MARK_BANDC}\n"
            f"{MARK_CLICK_READY}\n"
            f"{MARK_CLICK}\n"
            f"{MARK_APP_DEMO_UP}\n"
            f"{MARK_APP_WINDOW}5 eff=800x512+0+44\n"
            f"{MARK_APP_FIRST_FRAME}\n"
            f"{MARK_BANDR}64\n"
            f"{MARK_APP_BACK}\n"
        )
        pos_a = fake_a.index(MARK_CLICK_READY)
        verify_boot_a_click(fake_a, pos_a, 0, 0)
        # 同一份已通过就绪检查的回执，追加点击、返回以及只在停机时读到的尾部。
        semantic_a = fake_a.replace(MARK_CLICK_READY + "\n", semantic_sample(semantic_lines))
        sem_pos = semantic_a.index(MARK_CLICK_READY)
        verify_boot_a_click(semantic_a, sem_pos, 0, 0)  # 哨兵有回执，未选语义检查
        verify_boot_a_click(semantic_a, sem_pos, 0, 0, semantic_frames=True)
        _red(
            "Boot A 终态缺回执",
            lambda: verify_boot_a_click(fake_a, pos_a, 0, 0, semantic_frames=True),
            "expected four",
        )
        for name, late in (
            ("complete", semantic_line(9, 9, 0) + "\n"),
            ("malformed", MARK_SEMFRAME + ":bad\n"),
            ("fragment", MARK_SEMFRAME),
            ("bare name", "SEMFRAME"),
        ):
            _red(
                f"Boot A late SEMFRAME {name}",
                lambda text=semantic_a + late: verify_boot_a_click(text, sem_pos, 0, 0, semantic_frames=True),
                "after click ready",
            )
        # #98 兼容：SEMTARGET 在场（就绪前插入或就绪后晚到）都不扰四条页锚
        # 回执规则——未选语义点击臂的 --semantic-frames 照旧绿（老日志兼容）；
        # 晚到的 SEMTARGET 只有语义点击臂自己的终态门会红。
        sem_and_target = semantic_a.replace(
            MARK_CLICK_READY + "\n", good_target + "\n" + MARK_CLICK_READY + "\n"
        )
        verify_boot_a_click(
            sem_and_target, sem_and_target.index(MARK_CLICK_READY), 0, 0,
            semantic_frames=True,
        )
        verify_boot_a_click(
            sem_and_target + target_line(9, 7, demo_label) + "\n",
            sem_and_target.index(MARK_CLICK_READY), 0, 0,
            semantic_frames=True,
        )
        log("self-test: Boot A SEMFRAME 就绪与终态 ok（多余、残片、序号越界、晚到均 FAIL；SEMTARGET 在场不扰 #98 四条回执规则）")
        expect_error(
            "Boot A 重复 CLICK",
            lambda: verify_boot_a_click(
                fake_a + MARK_CLICK + "\n", pos_a, 0, 0
            ),
        )
        expect_error(
            "Boot A 重复 LAYOUTW",
            lambda: verify_boot_a_click(
                fake_a + MARK_LAYOUTW + "\n", pos_a, 0, 0
            ),
        )
        expect_error(
            "Boot A 出现 LAYOUT",
            lambda: verify_boot_a_click(
                fake_a + "LAYOUT ok n=2\n", pos_a, 0, 0
            ),
        )
        expect_error(
            "Boot A 缺新 APPDEMO",
            lambda: verify_boot_a_click(
                f"{MARK_APP_DEMO_DEFERRED}\n{MARK_CLICK_READY}\n"
                f"{MARK_CLICK}\n{MARK_LAYOUTW}\n",
                fake_a.index(MARK_CLICK_READY),
                0,
                0,
            ),
        )
        expect_error(
            "Boot A 缺 deferral 记账",
            lambda: verify_boot_a_click(
                fake_a.replace(MARK_APP_DEMO_DEFERRED + "\n", ""),
                pos_a,
                0,
                0,
            ),
        )
        expect_error(
            "Boot A boot 批仍拉起 APPDEMO（裁决 B 破）",
            lambda: verify_boot_a_click(
                MARK_APP_DEMO_UP + "\n" + fake_a, pos_a, 1, 0
            ),
        )
        expect_error(
            "Boot A 误 spawn APPQUIET",
            lambda: verify_boot_a_click(
                fake_a + MARK_APP_QUIET_UP + "\n", pos_a, 0, 0
            ),
        )
        order_bad = fake_a.replace(MARK_CLICK_READY + "\n", "").replace(
            MARK_CLICK + "\n", MARK_CLICK + "\n" + MARK_CLICK_READY + "\n"
        )
        expect_error(
            "Boot A CLICK 早于 click ready",
            lambda: verify_boot_a_click(
                order_bad, order_bad.index(MARK_CLICK_READY), 0, 0
            ),
        )
        expect_error(
            "Boot A 缺 click ready",
            lambda: verify_boot_a_click(
                fake_a.replace(MARK_CLICK_READY + "\n", ""),
                fake_a.index(MARK_CLICK_READY),
                0,
                0,
            ),
        )
        # 负样本：标记计数面（BANDC/WMSUB 各缺与重复两枚）。
        expect_error(
            "Boot A 缺 BANDC",
            lambda: verify_boot_a_click(
                fake_a.replace(MARK_BANDC + "\n", ""), pos_a, 0, 0
            ),
        )
        expect_error(
            "Boot A 重复 BANDC",
            lambda: verify_boot_a_click(
                fake_a + MARK_BANDC + "\n", pos_a, 0, 0
            ),
        )
        expect_error(
            "Boot A 缺 WMSUB",
            lambda: verify_boot_a_click(
                fake_a.replace(MARK_WMSUB + "\n", ""), pos_a, 0, 0
            ),
        )
        expect_error(
            "Boot A 重复 WMSUB",
            lambda: verify_boot_a_click(
                fake_a + MARK_WMSUB + "\n", pos_a, 0, 0
            ),
        )
        expect_error(
            "Boot A 缺 appdemo 建窗行",
            lambda: verify_boot_a_click(
                fake_a.replace(MARK_APP_WINDOW + "5 eff=800x512+0+44\n", ""), pos_a, 0, 0
            ),
        )
        expect_error(
            "Boot A 缺 appdemo 返回键自关行",
            lambda: verify_boot_a_click(
                fake_a.replace(MARK_APP_BACK + "\n", ""), pos_a, 0, 0
            ),
        )
        log(
            "self-test: Boot A 精确断言 ok（1/1/0 + deferral×1 + "
            "APPDEMO up 恰 1；重复/错序/缺 ready/boot 批拉起/APPQUIET "
            "均 FAIL；guifbd 三标记 BANDC/BANDR/WMSUB 各恰 1；appdemo "
            "建窗与返回键自关各 ≥ 1，缺一 FAIL）"
        )

        fake_b = (
            f"LAUNCH ok\n{MARK_APP_DEMO_DEFERRED}\nLAYOUT ok n=2\n"
        )
        verify_boot_b(fake_b)
        verify_boot_b(fake_b + semantic_lines[0] + "\n")  # Boot B 不等 click ready 或四条回执
        # Boot B 带哨兵也发单条 SEMTARGET——隔离腿不限制回执条数（#98 同政策）。
        verify_boot_b(fake_b + good_target + "\n")
        expect_error(
            "Boot B 重复 LAYOUT",
            lambda: verify_boot_b(fake_b + "LAYOUT ok n=2\n"),
        )
        expect_error(
            "Boot B 出现 LAYOUTW",
            lambda: verify_boot_b(fake_b + MARK_LAYOUTW + "\n"),
        )
        expect_error(
            "Boot B 出现 CLICK",
            lambda: verify_boot_b(fake_b + MARK_CLICK_ANY + "1\n"),
        )
        expect_error(
            "Boot B LAYOUT n 漂移",
            lambda: verify_boot_b(
                f"LAUNCH ok\n{MARK_APP_DEMO_DEFERRED}\nLAYOUT ok n=3\n"
            ),
        )
        expect_error(
            "Boot B 缺 deferral 记账",
            lambda: verify_boot_b("LAUNCH ok\nLAYOUT ok n=2\n"),
        )
        log(
            "self-test: Boot B 精确断言 ok（LAYOUT×1 / LAYOUTW×0 / "
            "CLICK×0 / deferral×1）"
        )

        # 矢量文字两道门：字库标记在席 + 零退回点阵；缺标记、有退回各 FAIL。
        verify_vector_text("B", fake_b + MARK_FONT_OK + "\n")
        expect_error("矢量字库标记缺席", lambda: verify_vector_text("B", fake_b))
        expect_error(
            "文字退回点阵",
            lambda: verify_vector_text(
                "B", fake_b + MARK_FONT_OK + "\ncontacts: text bitmap fallback n=3\n"
            ),
        )
        log("self-test: 矢量文字两道门 ok（字库标记在席、零退回点阵）")

        # 文字与符号样张（画廊首屏的探针）：探针行的读法与读数判语。合成的探针行位置与下面
        # 合成画面里画的位置一致。
        def _sample_line(**over) -> str:
            f = {
                "zh": "24,152,462,48",
                "mixed": "24,208,580,32",
                "small": "24,248,340,16",
                "icons": "24,272,48,48,72,6",
                "glyphs": "68",
                "missing": "0",
                "blank": "0",
            }
            f.update(over)
            return MARK_TEXT_PROBE + " ".join(f"{k}={v}" for k, v in f.items())

        probe_ok = parse_text_probe("appdemo: first frame\n" + _sample_line() + "\nappdemo: back, closing\n")
        if probe_ok != {
            "zh": (24, 152, 462, 48),
            "mixed": (24, 208, 580, 32),
            "small": (24, 248, 340, 16),
            "icons": tuple((24 + i * 72, 272, 48, 48) for i in range(6)),
            "glyphs": 68,
            "missing": 0,
            "blank": 0,
        }:
            raise SmokeError(f"探针行读数异常：{probe_ok}")
        for label, bad in (
            ("没有探针行", "appdemo: first frame\n"),
            ("缺一个键", _sample_line()[: -len(" blank=0")]),
            ("键重", _sample_line() + " glyphs=70"),
            ("多一个键", _sample_line() + " extra=1"),
            ("负数", _sample_line(missing="-1")),
            ("小数", _sample_line(glyphs="68.0")),
            ("矩形宽为零", _sample_line(zh="24,152,0,48")),
            ("符号行间距为零", _sample_line(icons="24,272,48,48,0,6")),
            ("符号行只有一枚", _sample_line(icons="24,272,48,48,72,1")),
            ("没有等号", MARK_TEXT_PROBE + "zh 24,152,462,48"),
        ):
            if parse_text_probe(bad + "\n") is not None:
                raise SmokeError(f"探针行负样本读出来了：{label}")
        verify_text_readings(probe_ok)
        for label, over, needle in (
            ("缺字符", {"missing": "1"}, "缺字符"),
            ("空白字", {"blank": "2"}, "没有墨"),
            ("字形太少", {"glyphs": "59"}, "字形数 59"),
        ):
            q = parse_text_probe(_sample_line(**over) + "\n")
            if q is None:
                raise SmokeError(f"探针行负样本该读得出来：{label}")
            _red(f"探针读数{label}", lambda q=q: verify_text_readings(q), needle)
        log("self-test: 文字样张探针行 ok（读法十种畸形一律读不出；缺字符 / 空白字 / 字形太少各 FAIL）")

        fake_n = f"{MARK_APP_DEMO_DEFERRED}\n"
        snap_n = len(fake_n)
        fake_n += f"{MARK_APP_DEMO_UP}\n"
        verify_normal_boot(fake_n, snap_n, 0, 0)
        early_leak = semantic_lines[0] + "\n"
        for sample, pos in (
            (early_leak + fake_n, len(early_leak) + snap_n),
            (fake_n + MARK_SEMFRAME, snap_n),
            (fake_n + "SEMFRAME?", snap_n),
        ):
            _red(
                "常态隔离泄漏 SEMFRAME",
                lambda sample=sample, pos=pos: verify_normal_boot(sample, pos, 0, 0),
                "SEMFRAME",
            )
        for leak, label in (
            (good_target, "完整回执"),
            (MARK_SEMTARGET, "残片"),
            ("SEMTARGET?", "裸名"),
        ):
            _red(
                f"常态隔离泄漏 SEMTARGET（{label}）",
                lambda leak=leak: verify_normal_boot(fake_n + leak + "\n", snap_n, 0, 0),
                "SEMTARGET",
            )
        for needle, label in (
            (MARK_CLICK_ANY + "1\n", "CLICK"),
            (MARK_LAYOUTW + "\n", "LAYOUTW"),
            ("LAYOUT ok n=2\n", "LAYOUT"),
            (MARK_CLICK_READY + "\n", "click ready"),
            (MARK_APP_QUIET_UP + "\n", "APPQUIET"),
        ):
            expect_error(
                f"常态隔离出现 {label}",
                lambda n=needle: verify_normal_boot(
                    fake_n + n, snap_n, 0, 0
                ),
            )
        expect_error(
            "常态隔离无新 APPDEMO",
            lambda: verify_normal_boot(
                f"{MARK_APP_DEMO_DEFERRED}\n", snap_n, 0, 0
            ),
        )
        log(
            "self-test: 常态隔离断言 ok（新 APPDEMO×1；CLICK/LAYOUTW/"
            "LAYOUT/click ready/SEMFRAME/SEMTARGET/APPQUIET 全零）"
        )

        # 3c) 看屏幕的纯函数：返回键中心（紧凑档 800x600 → (280,570)）、内容带 (0,44,800,512)；
        #     变化占比与 PPM 读写借 gui-prod-smoke 的同一份定义——合成图对拍占比的正负样本。
        if back_center(800, 600) != (248, 567):
            raise SmokeError(f"back_center 800x600 异常：{back_center(800, 600)}（期望 (248,567)）")
        if content_rect(800, 600) != (0, 40, 800, 493):
            raise SmokeError(f"content_rect 800x600 异常：{content_rect(800, 600)}（期望 (0,40,800,493)）")
        ps = prod_smoke()

        def _img(path, fill):
            ps.write_ppm(path, 40, 30, bytes(fill) * (40 * 30))
            return ps.read_ppm(path)

        desk = _img(tmp / "scr-desk.ppm", (30, 40, 50))
        app = _img(tmp / "scr-app.ppm", (200, 100, 50))
        # 头四分之一与头一半的像素换成应用色：占比 0.25 < 0.3 应红、0.5 应过。
        quarter = bytearray(desk[2])
        half = bytearray(desk[2])
        for k in range(40 * 30 // 4):
            quarter[k * 3:k * 3 + 3] = bytes((200, 100, 50))
        for k in range(40 * 30 // 2):
            half[k * 3:k * 3 + 3] = bytes((200, 100, 50))
        quarter = (40, 30, bytes(quarter))
        half = (40, 30, bytes(half))
        whole = (0, 0, 40, 30)
        r_all, r_same = ps.changed_ratio(desk, app, whole), ps.changed_ratio(desk, desk, whole)
        if abs(r_all - 1.0) > 1e-9 or r_same != 0.0:
            raise SmokeError(f"变化占比的定义漂移（整面变 = 1.0、同一张 = 0.0）：{r_all} {r_same}")
        r_q, r_h = ps.changed_ratio(desk, quarter, whole), ps.changed_ratio(desk, half, whole)
        if abs(r_q - 0.25) > 0.01 or abs(r_h - 0.5) > 0.01:
            raise SmokeError(f"变化占比与合成图不符：quarter {r_q:.4f} half {r_h:.4f}")
        if verify_screen_open(desk, app, whole) != 1.0 or not (verify_screen_open(desk, half, whole) >= SCREEN_OPEN_MIN):
            raise SmokeError("出窗判语：整面变与一半变都该过")
        expect_error("出窗判语：画面没变（占比 0）应红", lambda: verify_screen_open(desk, desk, whole))
        expect_error("出窗判语：占比 0.25 < 0.3 应红", lambda: verify_screen_open(desk, quarter, whole))
        if not ps.ppm_to_png(tmp / "scr-app.ppm", tmp / "scr-app.png") or not (tmp / "scr-app.png").read_bytes().startswith(b"\x89PNG"):
            raise SmokeError("截屏 PPM 转 PNG 失败")
        expect_error("appdemo 两行缺建窗", lambda: verify_app_markers(MARK_APP_BACK + "\n"))
        expect_error("appdemo 两行缺返回键", lambda: verify_app_markers(MARK_APP_WINDOW + "1\n"))
        verify_app_markers(MARK_APP_WINDOW + "1\n" + MARK_APP_BACK + "\n")
        log(
            "self-test: 看屏幕纯函数 ok（back(248,567)；内容带 (0,40,800,493)；占比 1.0/0.5/0.25/0 正负样本；"
            "PPM→PNG；appdemo 建窗与返回键两行缺一 FAIL）"
        )

        # 3d) 返回键观察步（back_and_shoot）拿假靴走一遍：假 QMP 记点击、screendump 写 PPM，串口文件由
        #     一个线程按序追加 appdemo: back, closing 与 launcher: fg leave——真的 LogWatcher 等待面照跑。
        class _FakeQmp:
            def __init__(self):
                self.clicks = []

            def click(self, x, y, w, h):
                self.clicks.append((x, y))

            def screendump(self, path):
                prod_smoke().write_ppm(path, 40, 30, bytes((30, 40, 50)) * (40 * 30))

        def _fake_boot(name, lines, delay):
            d = tmp / f"back-{name}"
            d.mkdir()
            lp = d / "boot-a.log"
            fb = Boot("A", args, d, d / "disk.img", "a")
            fb.proc = DummyProc()  # type: ignore[assignment]
            fb.qmp = _FakeQmp()  # type: ignore[assignment]
            lp.write_text("", encoding="utf-8")

            def _feed():
                time.sleep(delay)
                with lp.open("a", encoding="utf-8") as fh:
                    fh.write("\n".join(lines) + "\n")

            threading.Thread(target=_feed, daemon=True).start()
            return fb

        desk40 = prod_smoke().read_ppm(tmp / "scr-desk.ppm")
        fb = _fake_boot("ok", [MARK_APP_BACK, MARK_FG_LEAVE], 0.2)
        r_back, dt_fg = back_and_shoot(fb, 800, 600, desk40, (0, 0, 40, 30), 5.0)
        if fb.qmp.clicks != [(248, 567)] or r_back != 0.0 or dt_fg is None or dt_fg < 0.2:
            raise SmokeError(f"返回键观察步读数异常：clicks {fb.qmp.clicks} r_back {r_back} dt_fg {dt_fg}")
        if not (d := fb.run_dir / "shot-desk.ppm").is_file():
            raise SmokeError("返回键观察步没拍 shot-desk")
        fb2 = _fake_boot("nofg", [MARK_APP_BACK], 0.2)
        saved_cap = BACK_SETTLE_CAP_S
        globals()["BACK_SETTLE_CAP_S"] = 0.5
        try:
            r_back2, dt_fg2 = back_and_shoot(fb2, 800, 600, desk40, (0, 0, 40, 30), 5.0)
        finally:
            globals()["BACK_SETTLE_CAP_S"] = saved_cap
        if r_back2 != 0.0 or dt_fg2 is not None:
            raise SmokeError(f"等不到 fg leave 该只记不断：r_back {r_back2} dt_fg {dt_fg2}")
        expect_error("等不到 appdemo: back, closing 该红", lambda: back_and_shoot(_fake_boot("noback", [], 99.0), 800, 600, desk40, (0, 0, 40, 30), 0.5))
        log("self-test: 返回键观察步 ok（点 (248,567)、等 back, closing 与 fg leave、拍屏占比 0；等不到 fg leave 只记不断；等不到 back, closing FAIL）")
        # 3e) 看屏幕主流程（baseline_shot、open_and_hold）拿假靴走一遍：假 QMP 的 screendump 按标签与时刻写 PPM，串口文件由
        #     一个线程按序追加 appdemo: first frame——真的 LogWatcher 等待面、拍屏、出窗与留屏判语照跑。CI 对 gui8 只跑自检，
        #     这一段没有假靴腿的话被改坏没人知道（复核者的 14 条单点突变里 9 条存活，全在这里）。
        class _ScreenQmp:
            def __init__(self, frames):
                self.frames = frames  # 标签 -> (宽, 高, 像素)；或 callable(标签) -> (宽, 高, 像素)（按时序变）
                self.clicks = []

            def click(self, x, y, w, h):
                self.clicks.append((x, y))

            def screendump(self, path):
                tag = Path(path).stem[len("shot-"):]
                img = self.frames(tag) if callable(self.frames) else self.frames[tag]
                prod_smoke().write_ppm(path, img[0], img[1], img[2])

        def _feed(lp, lines, delay):
            def run():
                time.sleep(delay)
                with lp.open("a", encoding="utf-8") as fh:
                    fh.write("\n".join(lines) + "\n")

            threading.Thread(target=run, daemon=True).start()

        def _screen_boot(name, frames, lines, delay):
            d = tmp / f"screen-{name}"
            d.mkdir()
            lp = d / "boot-a.log"
            fb = Boot("A", args, d, d / "disk.img", "a")
            fb.proc = DummyProc()  # type: ignore[assignment]
            fb.qmp = _ScreenQmp(frames)  # type: ignore[assignment]
            lp.write_text("", encoding="utf-8")
            if lines:
                _feed(lp, lines, delay)
            return fb

        def _drop(fb):
            shutil.rmtree(fb.sock_dir, ignore_errors=True)

        whole40 = (0, 0, 40, 30)
        app40 = prod_smoke().read_ppm(tmp / "scr-app.ppm")
        always_app = lambda tag: app40  # noqa: E731
        # 占比恰 0.30 的样本（40×30 的 360 个像素换色）：判语是 ≥，恰等于阈值要过（> 就假红）。
        exact = bytearray(desk40[2])
        for k in range(360):
            exact[k * 3:k * 3 + 3] = bytes((200, 100, 50))
        if verify_screen_open(desk40, (40, 30, bytes(exact)), whole40) != 0.3:
            raise SmokeError("占比恰 0.30 该过（判语是 ≥）")
        saved_screen = {k: globals()[k] for k in ("SCREEN_SETTLE_S", "SCREEN_HOLD_S")}
        globals().update(SCREEN_SETTLE_S=0.1, SCREEN_HOLD_S=0.1)
        try:
            # 绿：首帧行 0.2 秒后到、出窗那张整面是应用（1.0）、留屏那张六成变了（0.6）——两个占比各是各的，
            # 返回值不许拿一个顶另一个；基线帧是桌面。
            sixty40 = bytearray(desk40[2])
            for k in range(720):
                sixty40[k * 3:k * 3 + 3] = bytes((200, 100, 50))
            sixty40 = (40, 30, bytes(sixty40))
            fb = _screen_boot("green", lambda tag: desk40 if tag == "base" else (sixty40 if tag == "hold" else app40), [MARK_APP_FIRST_FRAME], 0.2)
            base = baseline_shot(fb, 40, 30)
            if base != desk40:
                raise SmokeError("基线帧读回异常")
            r_open, r_hold = open_and_hold(fb, desk40, whole40, 5.0)
            if (r_open, r_hold) != (1.0, 0.6):
                raise SmokeError(f"看屏幕绿流程读数异常（出窗 1.0、留屏 0.6）：{r_open} {r_hold}")
            if not (fb.run_dir / "shot-app.ppm").is_file() or not (fb.run_dir / "shot-hold.ppm").is_file():
                raise SmokeError("看屏幕该拍 shot-app 与 shot-hold")
            _drop(fb)
            # 留屏那张是桌面（窗 0.1 秒后就被盖回）：红在留屏。
            fb = _screen_boot("covered", lambda tag: desk40 if tag in ("base", "hold") else app40, [MARK_APP_FIRST_FRAME], 0.2)
            expect_error("留屏那张是桌面该红", lambda: open_and_hold(fb, desk40, whole40, 5.0))
            _shots_to_png(fb.run_dir)
            pngs = sorted(p.name for p in fb.run_dir.glob("shot-*.png"))
            if pngs != ["shot-app.png", "shot-hold.png"] or list(fb.run_dir.glob("*.ppm")):
                raise SmokeError(f"红在中途也要把拍到的截屏转 PNG、草稿 PPM 删掉：{pngs}")
            _drop(fb)
            # 首帧行到了、屏上还是桌面（标记齐了画面被盖回）：红在出窗。
            fb = _screen_boot("never-on-screen", lambda tag: desk40, [MARK_APP_FIRST_FRAME], 0.2)
            expect_error("首帧到了屏上没变该红", lambda: open_and_hold(fb, desk40, whole40, 5.0))
            _drop(fb)
            # 首帧行永远不来：红（不能拿屏上碰巧有的画面当出窗）。
            fb = _screen_boot("no-first-frame", always_app, [], 99.0)
            expect_error("等不到 appdemo: first frame 该红", lambda: open_and_hold(fb, desk40, whole40, 0.6))
            _drop(fb)
            # 基线帧尺寸不对（截屏面不对）：fail closed。
            fb = _screen_boot("bad-base", lambda tag: (50, 31, bytes((9, 9, 9)) * (50 * 31)) if tag == "base" else app40, [], 99.0)
            expect_error("基线帧尺寸不对该红", lambda: baseline_shot(fb, 40, 30))
            _drop(fb)
            # 窗出来 0.3 秒后又没了（「点开就闪退」）：出窗那张（0.1 秒）还是应用、留屏那张（0.6 秒）已是桌面——红在留屏。
            # 留屏那一等被改掉（不等直接拍）就绿了，所以这条咬得住「留屏不等」与「留屏判语关」的突变。
            globals().update(SCREEN_SETTLE_S=0.1, SCREEN_HOLD_S=0.6)
            clock = {"visible_at": None}

            def frames_flash(tag):
                now = time.monotonic()
                if clock["visible_at"] is None or now < clock["visible_at"]:
                    return desk40
                if now >= clock["visible_at"] + 0.3:
                    return desk40
                return app40

            d = tmp / "screen-flash"
            lp = d / "boot-a.log"
            fb = _screen_boot("flash", frames_flash, [], 99.0)

            def _feed_flash():
                time.sleep(0.2)
                clock["visible_at"] = time.monotonic()
                with lp.open("a", encoding="utf-8") as fh:
                    fh.write(MARK_APP_FIRST_FRAME + "\n")

            threading.Thread(target=_feed_flash, daemon=True).start()
            expect_error("窗出来 0.3 秒又没了该红在留屏", lambda: open_and_hold(fb, desk40, whole40, 5.0))
            _drop(fb)
            # 首帧行先到、画面 0.4 秒后才落屏：出窗前那一拍（这里 0.7 秒）必须等——不等就拍到桌面假红。
            globals().update(SCREEN_SETTLE_S=0.7, SCREEN_HOLD_S=0.1)
            clock2 = {"line_at": None}

            def frames_late(tag):
                now = time.monotonic()
                return desk40 if clock2["line_at"] is None or now < clock2["line_at"] + 0.4 else app40

            d = tmp / "screen-late"
            lp = d / "boot-a.log"
            fb = _screen_boot("late", frames_late, [], 99.0)

            def _feed_late():
                time.sleep(0.2)
                clock2["line_at"] = time.monotonic()
                with lp.open("a", encoding="utf-8") as fh:
                    fh.write(MARK_APP_FIRST_FRAME + "\n")

            threading.Thread(target=_feed_late, daemon=True).start()
            r_open, r_hold = open_and_hold(fb, desk40, whole40, 5.0)
            if r_open != 1.0 or r_hold != 1.0:
                raise SmokeError(f"首帧后等一拍再拍屏的绿流程读数异常：{r_open} {r_hold}")
            _drop(fb)
        finally:
            globals().update(saved_screen)
        # 判据常量登记表（tripwire）：改值必改这里——留屏秒数、出窗阈值、拍屏前的等待都是契约。
        for k, v in (("SCREEN_OPEN_MIN", 0.30), ("SCREEN_HOLD_S", 10.0), ("SCREEN_SETTLE_S", 1.0), ("BACK_SETTLE_CAP_S", 30.0)):
            if globals()[k] != v:
                raise SmokeError(f"看屏幕的判据常量 {k} 现值 {globals()[k]!r} ≠ 登记值 {v!r}：改值要同步改自检")
        log(
            "self-test: 看屏幕主流程 ok（基线帧绿与尺寸不对红；出窗留屏绿；留屏被盖回红；首帧到了屏没变红；"
            "等不到首帧红；窗出来又没了红在留屏；首帧后等一拍才拍屏；红在中途也转 PNG；判据常量在位）"
        )
        # 3f) 画廊里文字与符号样张的看屏幕（text_on_screen）拿假靴走一遍：合成一张 800x600 的「画廊首屏」——
        #     平底，三行「字」与一行六枚「符号」，每段是一条窄条，颜色按列取四十档覆盖率（段与段错开，一行凑得齐
        #     四十种颜色）。位置与自检里的探针行一致。绿：探针行在、画面原样。红：样张被阈值化、没有墨、底不是
        #     平的、符号少一枚、汉字一行只画出一整条、颜色多却没有过渡色、有过渡色却只有两种颜色、六枚符号合起来
        #     过渡色不够、样张在内容带外、截屏尺寸不对、探针行畸形、读数缺字符、串口里没有探针行——每条都红在
        #     点名的原因上。CI 对 gui8 只跑自检：这一段没有假靴腿的话，判语被改坏没人知道。
        _TBG, _TFG = (243, 243, 246), (28, 28, 30)

        def _mix(c: float) -> bytes:
            return bytes(round(b + (f - b) * c) for b, f in zip(_TBG, _TFG))

        def _sample_frame(kind: str) -> tuple[int, int, bytes]:
            """合成的画廊首屏。`kind`：aa 原样 / binary 阈值化（每列归到底色或前景）/ blank 没有墨 /
            gradient 底不是平的 / noise-thin 每三列一列差一个色阶、真墨只有一小条 / one-icon-blank 符号少一枚 /
            icon-row-thin 六枚符号各有四处过渡色、合起来不够 /
            one-icon-thin 第六枚只有一处过渡色 / one-glyph 汉字一行只有一整条（不成行）/
            flat-many-kinds 混排一行是四十段深浅不同的纯色（颜色多、一处过渡色也没有）/
            two-tone 汉字一行每段左四成浅、右六成深（有过渡色、只有两种颜色）。"""
            if kind in ("gradient", "noise-thin"):
                # 底不是平的：gradient 每列一种颜色；noise-thin 每三列一列差一个色阶（舍入噪声）。
                step = 3 if kind == "noise-thin" else 1
                img = bytearray(b"".join(bytes((243 + (i // step) % 3 if kind == "gradient" else 243 + (i % step == 0), 243, 246)) for i in range(800)) * 600)
            else:
                img = bytearray(_mix(0.0) * (800 * 600))

            def ramp(k: int):
                # 第 k 段窄条的覆盖率：按列取四十档（一成到九成），段与段错开；每一列都与底色差得出（都算着墨）。
                return lambda i: 0.1 + 0.8 * ((i * 3 + k * 7) % 40) / 40

            def put(x: int, y: int, c: float) -> None:
                o = (y * 800 + x) * 3
                img[o:o + 3] = _mix(c)

            def bar(x: int, y: int, w: int, h: int, cov) -> None:
                for j in range(h):
                    for i in range(w):
                        c = cov(i)
                        if kind == "binary":
                            c = 1.0 if c >= 0.5 else 0.0
                        put(x + i, y + j, c)

            def zh_line(cov=None, n: int = 11) -> None:
                for k in range(n):
                    bar(30 + k * 40, 160, 24, 32, cov(k) if cov else ramp(k))

            def mixed_line(cov=None) -> None:
                for k in range(20):
                    bar(30 + k * 28, 212, 12, 24, cov(k) if cov else ramp(k))

            if kind == "one-glyph":
                bar(30, 150, 100, 48, ramp(0))
            elif kind == "flat-many-kinds":
                zh_line()
                # 四十种纯色（最浅的也在前景色深度的九成以上，都算纯色）。
                mixed_line(lambda k: (lambda i, k=k: 0.92 + 0.08 * ((k * 3 + i) % 40) / 39))
            elif kind == "two-tone":
                zh_line(lambda k: (lambda i: 0.5 if i < 10 else 1.0))
            elif kind not in ("blank", "noise-thin"):
                zh_line()
                mixed_line()
            if kind not in ("blank", "noise-thin"):
                for k in range(24):
                    bar(30 + k * 13, 250, 6, 12, ramp(k))
                for k in range(6):
                    if kind == "one-icon-blank" and k == 3:
                        continue
                    bar(36 + k * 72, 284, 24, 24, ramp(k))
                    if kind == "icon-row-thin":
                        # 纯色面里点四处半透明的像素：单枚过得了「有几处过渡色」，一排合起来不够。
                        bar(36 + k * 72, 284, 24, 24, lambda i: 1.0)
                        for i in range(4):
                            put(40 + k * 72 + i, 290, 0.5)
                    if kind == "one-icon-thin" and k == 5:
                        # 第六枚是纯色面里只点一处半透明：一排合起来够，单枚不够。
                        bar(36 + k * 72, 284, 24, 24, lambda i: 1.0)
                        put(40 + k * 72, 290, 0.5)
            if kind == "noise-thin":
                bar(30, 160, 24, 4, ramp(24))  # 汉字一行处只有一小条：真墨不到一百个像素
            return (800, 600, bytes(img))

        frames_ok = {"text": _sample_frame("aa")}
        fb = _screen_boot("text-ok", frames_ok, [_sample_line()], 0.2)
        profs = text_on_screen(fb, 800, 600, 5.0)
        want_keys = {"汉字一行", "中西文混排一行", "小字一行"} | {f"符号第 {i} 枚" for i in range(1, 7)}
        if set(profs) != want_keys:
            raise SmokeError(f"文字样张的绿流程没把每一块都量到：{sorted(profs)}")
        zh_prof = profs["汉字一行"]
        if zh_prof["ink"] != 11 * 24 * 32 or zh_prof["runs"] != 11 or zh_prof["mid"] == 0 or zh_prof["kinds"] != 40:
            raise SmokeError(f"着墨画像与合成画面不符（十一段窄条、四十种颜色）：{zh_prof}")
        if profs["符号第 4 枚"]["ink"] != 24 * 24 or not (fb.run_dir / "shot-text.ppm").is_file():
            raise SmokeError("文字样张的绿流程读数异常，或没拍 shot-text")
        _drop(fb)
        for n, (label, frame, line, timeout, needle) in enumerate(
            (
                ("样张被阈值化", _sample_frame("binary"), _sample_line(), 5.0, "被阈值化"),
                ("样张没有墨", _sample_frame("blank"), _sample_line(), 5.0, "没有墨"),
                ("底上的舍入噪声不算墨", _sample_frame("noise-thin"), _sample_line(), 5.0, "着墨像素 96 < 1500"),
                ("样张的底不是平的", _sample_frame("gradient"), _sample_line(), 5.0, "不在平底上"),
                ("符号少画一枚", _sample_frame("one-icon-blank"), _sample_line(), 5.0, "符号第 4 枚"),
                ("六枚符号合起来过渡色不够", _sample_frame("icon-row-thin"), _sample_line(), 5.0, "枚符号合起来"),
                ("单枚符号只有一处过渡色", _sample_frame("one-icon-thin"), _sample_line(), 5.0, "符号第 6 枚"),
                ("汉字一行只有一整条", _sample_frame("one-glyph"), _sample_line(), 5.0, "列段只有 1 段"),
                ("颜色多却没有过渡色", _sample_frame("flat-many-kinds"), _sample_line(), 5.0, "过渡色只占着墨的 0.0%"),
                ("有过渡色却只有两种颜色", _sample_frame("two-tone"), _sample_line(), 5.0, "只有 2 种颜色"),
                ("样张跑到内容带外", frames_ok["text"], _sample_line(zh="24,6,462,48"), 5.0, "不在内容带"),
                ("样张截屏尺寸不对", (640, 480, bytes(_mix(0.0) * (640 * 480))), _sample_line(), 5.0, "!= 串口几何"),
                ("探针行畸形", frames_ok["text"], _sample_line(missing="-1"), 5.0, "探针行读不出"),
                ("探针读数缺字符", frames_ok["text"], _sample_line(missing="1"), 5.0, "缺字符"),
                ("串口里没有探针行", frames_ok["text"], None, 0.6, "未等到 appdemo: text probe"),
            )
        ):
            fb = _screen_boot(f"text-bad-{n}", {"text": frame}, [line] if line else [MARK_APP_FIRST_FRAME], 0.2)
            _red(f"文字样张：{label}该红", lambda fb=fb, t=timeout: text_on_screen(fb, 800, 600, t), needle)
            _drop(fb)
        if dict(TEXT_INK_MIN) != {"zh": (1500, 0.15, 40, 9), "mixed": (1500, 0.15, 40, 14), "small": (400, 0.15, 40, 14), "icon": (100, 0.0, 2, None)}:
            raise SmokeError(f"文字样张的下限表 TEXT_INK_MIN 现值 {dict(TEXT_INK_MIN)!r} ≠ 自检登记值：改值要同步改自检")
        for k, v in (("TEXT_BG_SHARE_MIN", 0.45), ("TEXT_GLYPHS_MIN", 60), ("ICON_MID_MIN", 4), ("ICON_ROW_MIN", (12, 40))):
            if globals()[k] != v:
                raise SmokeError(f"文字样张的判据常量 {k} 现值 {globals()[k]!r} ≠ 登记值 {v!r}：改值要同步改自检")
        log(
            "self-test: 文字样张看屏幕 ok（探针行在、每一块量到、拍 shot-text 绿；阈值化红；没有墨红；舍入噪声不算墨红；"
            "底不是平的红；符号少一枚红；符号合起来过渡色不够红；单枚符号过渡色不够红；只有一整条红；颜色多没过渡色红；有过渡色颜色少红；"
            "在内容带外红；截屏尺寸不对红；探针行畸形红；读数缺字符红；没有探针行红；判据常量在位）"
        )

        # 3d) 模式派发纯函数（dispatch_mode）：main 的唯一派发点——自检断言各旗标组合
        #     选对腿、表键皆有腿（表里四个模式）。

        # 3d-1) 被信号中断的退出码映射：main 的 except 序把 SmokeInterrupted
        # 排在其余 SmokeError 之前，退出码 = 128 + 信号号。坏样本 = 次序被换
        # （退出码落成通用的 1）。桩 runner 只抛，不起 QEMU。
        for signum in (1, 2, 15):
            def _stub(_args, _signum=signum):
                raise SmokeInterrupted(_signum)
            saved_runner = MODE_RUNNERS["normal-boot"]
            MODE_RUNNERS["normal-boot"] = _stub
            try:
                rc_sig = main(["--normal-boot"])
            finally:
                MODE_RUNNERS["normal-boot"] = saved_runner
        log("self-test: 信号中断退出码映射 ok（SIGHUP 129 / SIGINT 130 / SIGTERM 143）")
        for argv, want, label in (
            (["--normal-boot"], "normal-boot", "带 --normal-boot 须选常态隔离"),
            (["--self-test"], "self-test", "带 --self-test 须先选自检"),
            (["--dry-run"], "dry-run", "带 --dry-run 须选干跑"),
            ([], "dual-boot", "都不带须选双 boot"),
        ):
            got = dispatch_mode(parse_args(argv))
            if got != want:
                raise SmokeError(f"{label}：实得 {got}")
        legless = [k for k in MODE_RUNNERS if not callable(MODE_RUNNERS[k])]
        if legless:
            raise SmokeError(f"模式表有无腿的键：{legless}")
        log(
            "self-test: 模式派发自洽（常态 / 双 boot 各就位；"
            "self-test 与 dry-run 先行；表键皆有腿）"
        )


        # 4) QMP 协议 + no-device 广播 + 三批单击
        sock = tmp / "qmp.sock"
        mock = MockQmp(sock).start()
        cli = QmpClient(sock, timeout=5.0)
        cli.click(95, 130, 800, 600)
        cli.screendump(tmp / "s.ppm")
        cli.quit()
        mock.join()
        if len(mock.batches) != 3:
            raise SmokeError(f"QMP 批数 {len(mock.batches)} != 3")
        if mock.dumps != [str(tmp / "s.ppm")] or prod_smoke().read_ppm(tmp / "s.ppm") != (4, 2, bytes((1, 2, 3)) * 8):
            raise SmokeError(f"QMP screendump 没按文件名落 PPM：{mock.dumps}")
        abs_events = [e for e in mock.batches[0] if e["type"] == "abs"]
        got = {e["data"]["axis"]: e["data"]["value"] for e in abs_events}
        if got.get("x") != 3891 or got.get("y") != 7100:
            raise SmokeError(f"QMP 坐标异常：{got}（期望 x=3891 y=7100）")
        if mock.batches[2][0]["data"]["down"] is not False:
            raise SmokeError("QMP 第三批非 btn up")
        log("self-test: QMP ok（no-device 广播 3 批，坐标 3891/7100；screendump 按文件名落 PPM）")

        # 4b) VNC 直通注入臂：RFB 握手 + 字节级三铁律对拍（判例驳斥快照
        #     实验陷阱段：PointerEvent 恰 6B 无 pad / leftover 粘包读 /
        #     SetEncodings 在席 + 零 FramebufferUpdateRequest）。
        mock_rfb = MockRfb().start()
        rfb = RfbClient("127.0.0.1", mock_rfb.port, timeout=5.0)
        if (rfb.fb_w, rfb.fb_h) != (800, 600):
            raise SmokeError(
                f"RFB ServerInit 几何异常：{rfb.fb_w}x{rfb.fb_h} != 800x600"
            )
        rfb.click(95, 95)
        expect_error("RFB 坐标越界", lambda: rfb.pointer(0, 70000, 0))
        rfb.close()
        mock_rfb.join()
        stream = mock_rfb.client_stream
        expect_stream = (
            b"RFB 003.008\n"
            + b"\x01"
            + b"\x01"
            + b"\x02\x00\x00\x01\x00\x00\x00\x00"
            + b"\x05\x00\x00\x5f\x00\x5f"
            + b"\x05\x01\x00\x5f\x00\x5f"
            + b"\x05\x00\x00\x5f\x00\x5f"
        )
        if stream != expect_stream:
            raise SmokeError(
                f"RFB 客户端字节流漂移（{len(stream)}B != "
                f"{len(expect_stream)}B）：{stream!r} != {expect_stream!r}"
            )
        log(
            "self-test: RFB ok（分段粘包握手 800x600；SetEncodings RAW "
            "在席；PointerEvent 恰 6B×3 无 pad；零 FramebufferUpdateRequest）"
        )

        # 3f) 信号处理器：SIGTERM/SIGINT/SIGHUP 接管在位；处理器先停在册
        #     QEMU 再抛 SmokeInterrupted；起机窗内到达的信号只记账，登记后
        #     补抛并先停 QEMU（此刻 QEMU 尚未登记，展开即孤儿）。
        install_signal_handlers()
        for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
            if signal.getsignal(sig) is not _on_signal:
                raise SmokeError(f"信号 {sig} 未被处理器接管")

        class FakeProc:
            def __init__(self):
                self.terminated = 0

            def poll(self):
                return None  # 活 QEMU

            def terminate(self):
                self.terminated += 1

        saved_live = dict(_LIVE)
        try:
            live = FakeProc()
            _LIVE.update(proc=live, spawning=False, pending=None)
            with WarnCapture() as lines:
                try:
                    _on_signal(signal.SIGTERM, None)
                except SmokeInterrupted as e:
                    signum = e.signum
                else:
                    raise SmokeError("信号处理器未抛 SmokeInterrupted")
            if signum != signal.SIGTERM or live.terminated != 1 or not lines:
                raise SmokeError(
                    f"信号处理器未先停 QEMU 再抛：signum={signum} "
                    f"terminated={live.terminated} 告警行={len(lines)}"
                )
            spawned = FakeProc()

            def spawn_in_window():
                _on_signal(signal.SIGHUP, None)  # 起机窗内到达——走处理器路径
                return spawned

            signum = None
            with WarnCapture():
                try:
                    _spawn_registered(spawn_in_window)
                except SmokeInterrupted as e:
                    signum = e.signum
            if (
                signum != signal.SIGHUP
                or spawned.terminated != 1
                or _LIVE["proc"] is not spawned
                or _LIVE["spawning"]
                or _LIVE["pending"] is not None
            ):
                raise SmokeError(
                    "起机窗内信号未补抛/补抛时未先停已登记的 QEMU/窗标记未清："
                    f"signum={signum} terminated={spawned.terminated} live={_LIVE}"
                )
            with WarnCapture():
                fresh = FakeProc()
                if _spawn_registered(lambda: fresh) is not fresh or _LIVE["spawning"]:
                    raise SmokeError("无信号的起机窗未原样返回 proc")

            def spawn_fail():
                _on_signal(signal.SIGTERM, None)  # 窗内到达：只记账
                raise OSError("自检：起机失败")

            try:
                _spawn_registered(spawn_fail)
            except OSError:
                pass
            else:
                raise SmokeError("起机失败未透传")
            if _LIVE["spawning"] or _LIVE["pending"] is not None:
                raise SmokeError("起机失败后窗标记未清 / 窗内已记信号未作废")
        finally:
            _LIVE.clear()
            _LIVE.update(saved_live)
        log(
            "self-test: 信号处理器通过（三信号接管；先停 QEMU 再抛 "
            "SmokeInterrupted；起机窗内记账、登记后补抛；无信号原样返回）"
        )

        # 3k) 镜像新鲜度门：直调入口也要过门（规则/16 §2）。门只认 just image 的
        #     产物镜像；过 / 陈旧 / 缺件放行附注 / 别的镜像名不门 / 显式跳过五态
        #     各钉一面，再钉 preflight 确实调到门。
        class _Run:
            """subprocess.run 替身：回固定退出码与输出，记下调用。"""

            def __init__(self, rc: int, out: str = ""):
                self.rc, self.out, self.calls = rc, out, []

            def __call__(self, cmd, **kw):
                self.calls.append((cmd, kw.get("cwd")))
                return subprocess.CompletedProcess(cmd, self.rc, stdout=self.out, stderr="")

        def gate_args_of(image: Path, skip: bool = False) -> argparse.Namespace:
            return argparse.Namespace(image=str(image), skip_freshness_check=skip)

        fake_root = tmp / "fresh-root"
        (fake_root / "out").mkdir(parents=True)
        product = fake_root / IMAGE_PRODUCT
        product.write_bytes(b"img")
        other = tmp / "other.img"
        other.write_bytes(b"img")
        run = _Run(0, "image-fresh: PASS\n")
        with contextlib.redirect_stdout(io.StringIO()), WarnCapture() as lines:
            image_freshness_gate(gate_args_of(product), run=run, root=fake_root)
        if run.calls != [(["bash", "tools/image-fresh.sh"], str(fake_root))] or list(lines):
            raise SmokeError(
                f"新鲜度门正例未恰好调一次 image-fresh.sh 或多出告警：calls={run.calls} warns={list(lines)}"
            )
        run = _Run(1, "image-fresh: FAIL——镜像陈旧，先 just image\n")
        caught = None
        try:
            with contextlib.redirect_stdout(io.StringIO()), WarnCapture():
                image_freshness_gate(gate_args_of(product), run=run, root=fake_root)
        except SmokeError as e:
            caught = e
        if caught is None or "镜像陈旧" not in str(caught):
            raise SmokeError(f"新鲜度门对陈旧镜像未拒：caught={caught!r}")
        run = _Run(0, "image-fresh: 缺件（镜像或输入未烘全）——check 模式放行\n")
        with contextlib.redirect_stdout(io.StringIO()), WarnCapture() as lines:
            image_freshness_gate(gate_args_of(product), run=run, root=fake_root)
        if len(lines) != 1 or "缺件" not in lines[0]:
            raise SmokeError(f"新鲜度门缺件放行未转告警：warns={list(lines)}")
        run = _Run(1, "x\n")
        with contextlib.redirect_stdout(io.StringIO()), WarnCapture():
            image_freshness_gate(gate_args_of(other), run=run, root=fake_root)
        if run.calls:
            raise SmokeError(f"别的镜像名仍调了 image-fresh.sh：{run.calls}")
        with contextlib.redirect_stdout(io.StringIO()), WarnCapture() as lines:
            image_freshness_gate(gate_args_of(product, skip=True), run=run, root=fake_root)
        if run.calls or len(lines) != 1 or "--skip-freshness-check" not in lines[0]:
            raise SmokeError(f"--skip-freshness-check 未免门或未告警后果：calls={run.calls} warns={list(lines)}")
        # 镜像身份钉三态 + 起机接线：过门即记；起机前复核——换过即拒、没换放行、没过门不钉。
        pin_args = gate_args_of(product)
        run = _Run(0, "image-fresh: PASS\n")
        with contextlib.redirect_stdout(io.StringIO()), WarnCapture():
            image_freshness_gate(pin_args, run=run, root=fake_root)
        if getattr(pin_args, "image_sha", None) != image_digest(product):
            raise SmokeError("新鲜度门过门后未记镜像身份")
        assert_image_unchanged(pin_args)
        product.write_bytes(b"img2")
        caught = None
        try:
            assert_image_unchanged(pin_args)
        except SmokeError as e:
            caught = e
        product.write_bytes(b"img")
        if caught is None or "被换掉" not in str(caught):
            raise SmokeError(f"镜像在过门后被换掉未拒起：caught={caught!r}")
        assert_image_unchanged(argparse.Namespace(image=str(product)))  # 没过门不钉
        if "assert_image_unchanged(self.args)" not in inspect.getsource(Boot.start):
            raise SmokeError("Boot.start 未在起机前复核镜像身份（接线被拿掉即过门后换镜像无痕）")
        # preflight 接线：门是 preflight 的一步——调用点被拿掉即直调入口回到「在场即靴」。
        pre_args = parse_args(
            ["--image", str(other), "--code", str(other), "--vars", str(other), "--qemu", sys.executable]
        )
        seen: list = []
        with PatchGlobal(image_freshness_gate=lambda a: seen.append(a)):
            preflight(pre_args)
        if seen != [pre_args]:
            raise SmokeError(f"preflight 未调镜像新鲜度门：seen={seen!r}")
        log("self-test: 镜像新鲜度门通过（产物镜像过门 / 陈旧拒 / 缺件转告警 / 别的镜像名不门 / "
            "--skip-freshness-check 免门并告警 / preflight 接线）")

        # 3g') argparse 文案可格式化：help 串里的 % 须成对——散落的 % 只在
        #     --help/用法报错时才炸，自检先行兜住；几个在册旗标点名在席。
        try:
            help_text = build_parser().format_help()
        except ValueError as e:
            raise SmokeError(f"argparse help 文案格式化失败：{e}") from e
        for needle in (
            "--normal-boot", "--self-test", "--skip-freshness-check",
            "--semantic-tap-cli", "--semantic-frames",
        ):
            if needle not in help_text:
                raise SmokeError(f"help 文案缺 {needle!r}")
        log("self-test: argparse 文案通过（help 可格式化；在册旗标点名在席）")

        # 3i) Boot 生命周期真子进程（假起机件 = exec sleep，零 QEMU——名字
        #     不带 qemu 字样，免被兄弟会话按名点算/击杀）：起即在册；信号
        #     处理器对在册子进程先 SIGTERM 再抛；stop() 收尾后在册面清空、
        #     日志句柄关闭——不留孤儿。
        # 假起机件的命令行实参占位：镜像、固件、变量盘用同一个 512 字节的哑文件（内容不读）。
        boot_blob = tmp / "dummy.bin"
        boot_blob.write_bytes(b"\x00" * 512)
        fake_boot_bin = tmp / "fake-boot-binary"
        fake_boot_bin.write_text("#!/bin/sh\nexec sleep 60\n", encoding="ascii")
        fake_boot_bin.chmod(0o755)
        boot_dir = tmp / "boot-lifecycle"
        boot_dir.mkdir()
        boot_t = None
        with contextlib.redirect_stdout(io.StringIO()):
            try:
                boot_t = Boot(
                    "selftest",
                    parse_args(
                        [
                            "--qemu", str(fake_boot_bin),
                            "--image", str(boot_blob),
                            "--code", str(boot_blob),
                            "--vars", str(boot_blob),
                        ]
                    ),
                    boot_dir,
                    boot_blob,
                    "t",
                )
                with WarnCapture() as lines:
                    boot_t.start()
                if _LIVE["proc"] is not boot_t.proc or boot_t.proc.poll() is not None:
                    raise SmokeError("Boot.start 未登记活子进程 / 子进程未起")
                with WarnCapture():
                    try:
                        _on_signal(signal.SIGTERM, None)
                    except SmokeInterrupted:
                        pass
                    else:
                        raise SmokeError("信号处理器面对在册 QEMU 未抛 SmokeInterrupted")
                if boot_t.proc.wait(timeout=10) != -signal.SIGTERM:
                    raise SmokeError("信号处理器未以 SIGTERM 先停在册子进程")
                if lines:
                    raise SmokeError(f"正常起机不该有告警：{lines}")
                with WarnCapture() as lines:
                    boot_t.stop()
                if (
                    boot_t.proc is not None
                    or _LIVE["proc"] is not None
                    or boot_t.fh is not None
                    or lines
                ):
                    raise SmokeError("Boot.stop 后在册面/日志句柄未清或留告警")
            finally:
                if boot_t is not None and boot_t.proc is not None:
                    boot_t.stop()
        log(
            "self-test: Boot 生命周期通过（真子进程：起即在册；信号先 SIGTERM "
            "再抛；stop 后在册面清、句柄关）"
        )

        # 3j) 起机窗内信号（真子进程）：Popen 返回之前信号到达——处理器只
        #     记账；登记后补抛，且 Boot.start 须把已登记的子进程交回本 boot，
        #     调用方 finally 的 stop() 才收得到尾（子进程被收割、日志句柄
        #     关闭）。坏样本 = 不交回：stop() 对着空的 proc 空转，子进程与
        #     句柄留给进程退出去收（真跑里即孤儿 QEMU）。
        boot_j = None
        child: dict = {}
        real_popen = subprocess.Popen

        def popen_then_signal(*a, **kw):
            proc = real_popen(*a, **kw)
            child["proc"] = proc
            os.kill(os.getpid(), signal.SIGTERM)  # 仍处起机窗：尚未登记
            return proc

        subprocess.Popen = popen_then_signal
        try:
            boot_j = Boot(
                "selftest-window",
                parse_args(
                    [
                        "--qemu", str(fake_boot_bin),
                        "--image", str(boot_blob),
                        "--code", str(boot_blob),
                        "--vars", str(boot_blob),
                    ]
                ),
                boot_dir,
                boot_blob,
                "j",
            )
            with contextlib.redirect_stdout(io.StringIO()), WarnCapture():
                try:
                    boot_j.start()
                except SmokeInterrupted as e:
                    if e.signum != signal.SIGTERM:
                        raise SmokeError(f"起机窗内 SIGTERM 补抛的信号号不符：{e.signum}")
                else:
                    raise SmokeError("起机窗内信号未补抛 SmokeInterrupted")
        finally:
            subprocess.Popen = real_popen
        proc_j = child.get("proc")
        try:
            if proc_j is None:
                raise SmokeError("起机窗夹具：Popen 未发生")
            if boot_j.proc is not proc_j:
                raise SmokeError(
                    "Boot.start 补抛时未把已登记的子进程交回本 boot——调用方 "
                    "stop() 收不到尾（孤儿）"
                )
            with contextlib.redirect_stdout(io.StringIO()), WarnCapture():
                boot_j.stop()
            if boot_j.proc is not None or _LIVE["proc"] is not None or boot_j.fh is not None:
                raise SmokeError("起机窗信号后 stop 未清在册面 / 日志句柄")
            if proc_j.poll() is None:
                raise SmokeError("起机窗信号后子进程未停")
        finally:
            # 夹具自身出错也别留孤儿。
            if proc_j is not None and proc_j.poll() is None:
                proc_j.kill()
                proc_j.wait(timeout=10)
            if boot_j is not None and boot_j.proc is not None:
                with contextlib.redirect_stdout(io.StringIO()), WarnCapture():
                    boot_j.stop()
        log(
            "self-test: 起机窗内信号通过（真子进程：记账 → 登记后补抛 → "
            "子进程交回本 boot → stop 收尾清面）"
        )

        log(
            "SELFTEST PASS（精确哨兵/canonical 109B/精确计数与顺序/"
            "常态隔离/geometry/看屏幕纯函数/返回键观察步/看屏幕主流程/信号处理器/"
            "Boot 生命周期/起机窗内信号/镜像新鲜度门/argparse 文案/模式派发/"
            "log/QMP/RFB 直通臂/"
            "SEMTARGET 独立核对+语义点击臂真子进程假 CLI；零 QEMU）"
        )
        return 0
    finally:
        if not args.keep:
            shutil.rmtree(tmp, ignore_errors=True)
        else:
            log(f"self-test artifacts 保留：{tmp}")


# =====================================================================
# 模式派发（纯函数——main 的唯一派发点；--self-test 断言其正反例）
# =====================================================================


def dispatch_mode(args) -> str:
    """按命令行旗标选模式，返回 MODE_RUNNERS 的键。

    优先级沿历史派发序：self-test → dry-run → normal-boot → dual-boot。
    """
    if args.self_test:
        return "self-test"
    if args.dry_run:
        return "dry-run"
    if args.normal_boot:
        return "normal-boot"
    return "dual-boot"


# 模式 → 执行腿。dispatch_mode 返回值的唯一消费面；新增模式须两处同改，
# --self-test 逐键断言「表键皆有腿」。
MODE_RUNNERS = {
    "self-test": self_test,
    "dry-run": dry_run,
    "normal-boot": run_normal_boot,
    "dual-boot": run_dual_boot,
}


# =====================================================================
# CLI
# =====================================================================


def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(
        prog="gui8-smoke.py",
        description="GUI-8 段④ EFI GUI 交互相双 boot 冒烟 rig（QMP unix + "
        "virtio-blk 数据盘 + virtio-tablet；无 Docker/UTM）",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "示例（靴 out/berryos.img 的各模式都先过镜像新鲜度门：陈旧即拒，"
            "先 just image；--skip-freshness-check 可跳过，结论按规则/16 §2 作废）：\n"
            "  python3 tools/gui8-smoke.py --self-test\n"
            "  python3 tools/gui8-smoke.py --dry-run\n"
            "  python3 tools/gui8-smoke.py --dry-run --normal-boot\n"
            "  python3 tools/gui8-smoke.py --dry-run --input-path vnc\n"
            "  python3 tools/gui8-smoke.py --image out/berryos.img\n"
            "  python3 tools/gui8-smoke.py --image out/berryos.img --input-path vnc\n"
            "  python3 tools/gui8-smoke.py --image out/berryos.img --only-a "
            "--semantic-frames --input-path vnc \\\n"
            "      --semantic-tap-cli <berry 可执行>\n"
            "  python3 tools/gui8-smoke.py --normal-boot\n"
            "  GUI8_KEEP=1 just gui8-smoke\n"
        ),
    )
    ap.add_argument("--image", default="out/berryos.img", help="EFI 系统盘（默认 %(default)s）")
    ap.add_argument(
        "--code",
        default=os.environ.get("AAVMF_CODE", DEFAULT_CODE),
        help="AAVMF CODE 固件（默认 env AAVMF_CODE 或 brew 路径）",
    )
    ap.add_argument(
        "--vars",
        default=os.environ.get("AAVMF_VARS", DEFAULT_VARS),
        help="AAVMF VARS 模板（接口占位；每 boot 仍产 fresh blank，不消费模板）",
    )
    ap.add_argument("--qemu", default=os.environ.get("QEMU", "qemu-system-aarch64"))
    ap.add_argument("--data-disk", help="数据盘路径（默认 <run-dir>/layout.img）")
    ap.add_argument(
        "--reuse-data-disk",
        action="store_true",
        help="允许复用已存在数据盘（dual 必须精确 GUI8.SMK；normal 必须无哨兵）",
    )
    ap.add_argument("--work-dir", help="指定 run 目录（默认 mktemp）")
    ap.add_argument(
        "--tmp-dir",
        default="/tmp" if Path("/tmp").is_dir() else tempfile.gettempdir(),
        help="临时目录（默认 /tmp；QMP sock 路径帽）",
    )
    ap.add_argument("--boot-a-timeout", type=float, default=420.0)
    ap.add_argument("--boot-b-timeout", type=float, default=300.0)
    ap.add_argument("--click-timeout", type=float, default=120.0)
    ap.add_argument(
        "--click-ready-timeout",
        type=float,
        default=60.0,
        help="dual Boot A 等 click ready 的秒数（缺席即 FAIL，无 sleep 回退）",
    )
    ap.add_argument(
        "--input-path",
        choices=("qmp", "vnc"),
        default="qmp",
        help="boot A 单击注入通路：qmp=QMP input-send-event 三批（默认，"
        "CI 零扰动）；vnc=RFB PointerEvent 直通（QEMU 加 -vnc 127.0.0.1:0，"
        "内建最小 RFB 客户端带 SetEncodings——给用户手走的 VNC 人面路立法"
        "测试面，断言面不变；--aged-minutes 与通路正交）",
    )
    ap.add_argument(
        "--aged-minutes",
        type=float,
        default=0.0,
        metavar="N",
        help="aged 注入用例：boot A click ready 门通过后、注入单击前静置 "
        "N 分钟再点（默认 0 关闭——CI 零扰动；boot B 只验隔离态不加；"
        "--normal-boot 配 N>0 显式拒绝）",
    )
    ap.add_argument(
        "--normal-boot",
        action="store_true",
        help="常态隔离：不造 GUI8.SMK，点击后断言 spawn 仍发生且零标记",
    )
    ap.add_argument(
        "--skip-freshness-check",
        action="store_true",
        help="跳过镜像新鲜度门（只对 just image 的产物 out/berryos.img 生效的门）。"
        "后果：改了内核、svcmgr 或引导件而未重烘时靴的是旧镜像，本跑结论按"
        "规则/16 §2 作废",
    )
    ap.add_argument("--only-a", action="store_true", help="只跑 Boot A（plumbing）")
    ap.add_argument("--semantic-frames", action="store_true",
                    help="verify P0 page anchors tied to Boot A presented-frame receipts")
    ap.add_argument(
        "--semantic-tap-cli",
        metavar="BINARY",
        default=None,
        help="语义点击臂：真实 subprocess 调用 berry semantic-tap（BINARY = "
        "berry CLI 可执行）注入 Boot A 单击——客机先在点击前末帧对 APPDEMO "
        "所在 page0 输入格发一条 SEMTARGET P0 记录，宿主独立核对几何/角色后 "
        "建临时 run 目录（meta.json + QMP 查得的 vnc.port）、有界 P0 与完整期"
        "望再真调 CLI；status=sent 只证宿主写出指针事件，客机执行仍由 "
        "CLICK/APPDEMO 标记面断；失败不回退坐标或 QMP 注入。须与 --only-a "
        "--semantic-frames --input-path vnc 联用，其他组合显式拒绝",
    )
    ap.add_argument("--dry-run", action="store_true", help="只建盘并打印 QEMU 命令")
    ap.add_argument("--self-test", action="store_true", help="无 QEMU 自检")
    ap.add_argument("--require-markers", action="store_true", help="launcher 标记未合并即提前 FAIL")
    ap.add_argument("--keep", action="store_true", help="保留 run 目录/日志/数据盘")
    return ap


def parse_args(argv=None):
    return build_parser().parse_args(argv)


def main(argv=None) -> int:
    args = parse_args(argv)
    # 信号处理器只在入口装（本文件被兄弟脚本当模块加载——加载期零副作用）。
    install_signal_handlers()
    # aged 旗域校验（对抗审查 P2/P3）：非有限值（NaN 参与 >= 比较为
    # False 可穿过 _aged_wait 的 <=0 守卫、sleep(NaN) 直接 traceback）
    # 与负值一并显式拒绝；--normal-boot 腿不读
    # aged_minutes——组合显式拒绝防「静默忽略被误读为已 aged」。
    if not (args.aged_minutes >= 0) or args.aged_minutes == float("inf"):
        print(
            "gui8-smoke: FAIL: --aged-minutes 须为非负有限分钟数",
            file=sys.stderr, flush=True)
        return 2
    if args.semantic_frames and args.normal_boot:
        raise SmokeError("--semantic-frames requires Boot A")
    if args.aged_minutes > 0 and args.normal_boot:
        print(
            "gui8-smoke: FAIL: --aged-minutes 暂不支持 --normal-boot 组合"
            "（该腿无 click ready 门锚点，不加 aged 面）",
            file=sys.stderr, flush=True)
        return 2
    # vnc 直通臂本刀只立 dual boot A 面（任务域）；normal-boot 腿注入保
    # 持 QMP——显式拒绝防「静默忽略被误读为已走 VNC 直通」。
    if args.input_path == "vnc" and args.normal_boot:
        print(
            "gui8-smoke: FAIL: --input-path vnc 暂不支持 --normal-boot 组合"
            "（vnc 臂只立 dual boot A 注入面，该腿注入保持 QMP）",
            file=sys.stderr, flush=True)
        return 2
    # 语义点击臂限定：只立 dual Boot A + SEMFRAME 面 + VNC 直通注入（CLI 连
    # 的是 QEMU 的 VNC 口——不挂 -vnc 无 RFB 可连）；其他组合显式拒绝，防
    # 「静默忽略被误读为已走语义点击」。
    if args.semantic_tap_cli:
        missing = []
        if not args.only_a:
            missing.append("--only-a")
        if not args.semantic_frames:
            missing.append("--semantic-frames")
        if args.input_path != "vnc":
            missing.append("--input-path vnc")
        if missing:
            print(
                "gui8-smoke: FAIL: --semantic-tap-cli 须与 --only-a "
                "--semantic-frames --input-path vnc 联用（语义点击臂只立 "
                "dual Boot A 的 VNC 直通注入面），缺：" + " ".join(missing),
                file=sys.stderr, flush=True)
            return 2
    try:
        return MODE_RUNNERS[dispatch_mode(args)](args)
    except SmokeInterrupted as e:
        # 处理器已先停 QEMU、各腿 finally 已收尾；退出码 = 128 + 信号号
        # （SIGHUP 129 / SIGINT 130 / SIGTERM 143）。
        print(f"gui8-smoke: FAIL: {e}", file=sys.stderr, flush=True)
        return 128 + e.signum
    except MissingMarkers as e:
        print(f"gui8-smoke: FAIL: {e}", file=sys.stderr, flush=True)
        print(
            "  hint: dual 相要求 launcher 段④ 标记在哨兵支路出现"
            "（click ready / CLICK / LAYOUTW / LAYOUT）；先跑 "
            "--self-test/--dry-run 验 plumbing。",
            file=sys.stderr,
            flush=True,
        )
        if e.log_path:
            print(f"---- {e.log_path} 尾部 ----", file=sys.stderr)
            print(tail_text(e.log_path), file=sys.stderr)
            print("----", file=sys.stderr)
            qlog = e.log_path.with_name(e.log_path.stem + ".qemu.log")
            if qlog.is_file() and qlog.stat().st_size:
                print(f"---- {qlog} 尾部 ----", file=sys.stderr)
                print(tail_text(qlog), file=sys.stderr)
                print("----", file=sys.stderr)
        return 1
    except SmokeError as e:
        print(f"gui8-smoke: FAIL: {e}", file=sys.stderr, flush=True)
        if e.log_path:
            print(f"---- {e.log_path} 尾部 ----", file=sys.stderr)
            print(tail_text(e.log_path), file=sys.stderr)
            print("----", file=sys.stderr)
            qlog = e.log_path.with_name(e.log_path.stem + ".qemu.log")
            if qlog.is_file() and qlog.stat().st_size:
                print(f"---- {qlog} 尾部 ----", file=sys.stderr)
                print(tail_text(qlog), file=sys.stderr)
                print("----", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("gui8-smoke: FAIL: interrupted", file=sys.stderr, flush=True)
        return 130
    except Exception:  # noqa: BLE001 —— 未预期异常也要可见失败
        print("gui8-smoke: FAIL: 未预期异常", file=sys.stderr, flush=True)
        traceback.print_exc()
        return 1


if __name__ == "__main__":
    sys.exit(main())
