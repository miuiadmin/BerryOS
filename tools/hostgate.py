#!/usr/bin/env python3
"""hostgate——宿主预检、监控与 Edge 专属自动处置（BerryOS 多会话共用，仓外件）。

owner 2026-12-05 授权「预检 + 告警 + 自动杀，三管齐下」。三档策略（门限都能用环境变量 HOSTGATE_POLICY_<名> 或
`start --policy 名=值` 改；`hostgate.py policy` 印现值）：
  让场  一分钟载荷 > 100           所有重活的硬线：wait 与 guard 无论调用方把门限调多宽，过了这条线都不放行。
                                   （时序敏感的门另有更严的缺省 15——实测载荷十以上就偶红；100 是谁调宽也越不过的那条。）
  告警  载荷 > 200，或交换区已用 ≥ 24 GiB，或 Edge 渲染进程 > 120
                                   记审计、发系统通知、向宿主会话排一条到点提示（会话据此向主人报一句）。
  处置  载荷 > 400，或交换区已用占比 ≥ 90% 且总量 ≥ 24 GiB，或 Edge 渲染进程 > 150
                                   只对 **Edge 稳定版（com.microsoft.edgemac）的渲染进程** 动手：最老的先、每批至多 20 个、
                                   批间隔 5 秒、一轮至多 10 批、降到 100 个就停、两轮至少隔 10 分钟。主进程与其他辅助进程不碰，
                                   别的应用一概不碰。Edge 在最前（或最近一分钟里到过最前）不动手；最前应用量不到也不动手。
                                   只发终止信号（SIGTERM），不发 SIGKILL。载荷或交换区触发的处置还要 Edge 渲染进程合计吃到
                                   四个核才动手——否则只告警，让会话去点名真凶。
  「交换区占比 ≥ 90%」为什么不单独用：本机常态就是 8 到 10 GiB 的交换区用到八到十成（09:00 实测 7171/8192、
  09:16 实测 10.10/10.00 GiB），单看占比常态就触发；所以只有交换区总量涨到 24 GiB 以上、占比又到九成才算。

处置的每一批都写审计（state/actions.log：时刻、载荷、交换区、渲染进程数、对哪些 pid 发了信号、谁没退、最前应用是谁），
`hostgate.py actions` 读。监控默认**干跑**（只算该对谁动手、写审计、不发信号）；`start --dispose live` 才真发。

子命令
  check     量一次并裁决：过线退出码 0；不过线退出码 1，并在那一行里点名占场的进程组。
  wait      等到连续两次过线才放行；等到帽（缺省 900 秒）仍不过线就退出码 1——让场，不硬跑。
            可以带一条命令：hostgate.py wait --max 900 -- just build（过线之后才执行，退出码原样透传）。
  guard     守一步（时序敏感的门用）：起跑前同 wait；起跑后每隔 20 秒量一次，连着 3 采不过线（载荷过让场线则一采就让）
            就以退出码 75 让场，这一步还在跑、进程组号印在让场行里（记进 state/yield.log），停不停由驱动定。
  start     起监控。装着 launchd 件时走 launchd（重写件、再起，回来的一份仍归 launchd 管）；没装就放到后台
            （脱离终端会话；全机同时只跑一份）。--dispose dry-run（缺省）| live | off。
  stop      停 hostgate 自己的监控。launchd 那份停了不重起（正常退出），到下次登录或 launchctl kickstart 才再起。
  install   装成 launchd 用户件 com.berryos.hostgate（~/Library/LaunchAgents，可停可卸）：登录即起；异常退出（非零）
            由 launchd 重起；正常退出（stop）不重起。--session 记下到点提示发给哪个会话（state/wake-session）。
  uninstall 卸 launchd 用户件并停监控。
  ack       会话向主人报过之后，销掉「未上报」的记号。

上报的两条路：系统通知两条都发；到会话的到点提示要环境里有 hub 的令牌——从会话里起的监控有，launchd 登录起的
那份没有（令牌不落盘）。送不到会话时记一笔「未上报」，之后谁调 wait、check、guard、status 都会在输出末尾看到它，
由那个会话向主人报一句再 ack。补这条路的是传令兵：各会话在自己会话里 `hostgate.py arm` 起一份后台小进程（owner 2026-12-05 拍板），
令牌只在它的内存里，一看见「未上报」就排到点提示到自己的会话；几份之间靠「已叫醒」的戳让行。
重启机器后要各会话再 arm 一次；`disarm` 停本会话那一份。
  arm / disarm / reporter   传令兵的起、停与本体——各会话自己 arm 一份，令牌只在自己会话的内存里，叫醒的也是自己的会话。
  deploy    把仓里的这一份部署到常驻目录（仓里 tools/hostgate*.py 是源，常驻件在仓外）。
  --selftest 仓里的自检接线形（等于子命令 selftest；非 darwin 只跑纯逻辑面）。
  watch     监控本体（前台跑；一般用 start 起）。缺省 300 秒一采；进了让场档及以上改 20 秒一采。
  policy    印三档门限与监控现在的处置模式。
  edge      只读：Edge 稳定版现在有几个主进程、几个渲染进程、最老的几个是谁、最前应用是谁。
  dispose   手动跑一轮处置（验证用）：--mode dry-run|live、--force（不等触发）、--only-edge-pid N（只动这一个 Edge 实例）。
  actions   读审计（缺省最近一小时）。
  report    汇总一段时间窗的峰值与趋势；窗内有异常就点名（退出码 1）；--line 只出结论一行，贴汇报用。
  status    监控在不在跑、日志多大、最后一采是什么时候。
  selftest  纯逻辑自检加负腿（不发任何信号；另有几条轻量的实机腿）。

量的口径
  处理器占用是两次进程表之间一秒窗内的增量（生存期均值对跑了十几小时的进程没有意义）；按命令名聚合，
  取前三名；第一名的祖先链一并记下，用来回答「是谁起的」。异常进沿时只给浏览器类进程记「安全的旗标」。
  整条命令行绝不落盘——云桌面虚机的命令行带着口令。
  场情（BerryOS 虚机、冒烟脚本、软件模拟锁、让场门、硬件加速槽）只报不拦：预检多半在自己的链里调。

会发信号的只有三处，都只对着明确的对象：
  stop      停 hostgate 自己的监控（只对锁文件里记着、且核实过命令行是本件 watch 的那个 pid）。
  guard     把驱动发给它的终止信号原样转给它替驱动起的那一步（那是驱动在停自己的一步）。
  处置      只对「稳定版 Edge 包里的渲染进程、父进程是 Edge 主进程、不是扩展与内嵌、起跑满一分钟」的 pid 发 SIGTERM，
            发之前逐个再核一遍身份；干跑模式一个信号也不发。
"""
from __future__ import annotations

import argparse
import datetime as dt
import fcntl
import json
import os
import plistlib
import re
import shutil
import signal
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import hostgate_core as C  # noqa: E402
import hostgate_edge as E  # noqa: E402

ME = os.path.realpath(__file__)
EMPTY_EDGE = {"mains": [], "renderers": [], "others": 0}
DEFAULT_LABEL = "com.berryos.hostgate"  # launchd 用户件的标签（owner 2026-12-05 批准常驻：可停可卸）


def _label() -> str:
    """launchd 件的标签：环境变量 HOSTGATE_LABEL 能改——自检用另一个标签，免得碰真的那一件。"""
    return os.environ.get("HOSTGATE_LABEL") or DEFAULT_LABEL


# ———— 到点提示发给谁 ————
def wake_session_file() -> str:
    return os.path.join(C.state_dir(), "wake-session")


def _wake_session() -> str:
    try:
        with open(wake_session_file(), encoding="utf-8") as f:
            return f.read().strip()
    except OSError:
        return ""


def _save_wake_session(session: str) -> None:
    if session:
        C.ensure_state()
        with open(wake_session_file(), "w", encoding="utf-8") as f:
            f.write(session.strip() + "\n")


HUB_TOKEN_KEYS = ("CLI_API_TOKEN", "HAPI_TOKEN", "HAPI_CLI_TOKEN", "HAPI_RELAY_TOKEN")


def _hub_tokens_present() -> bool:
    """这个进程的环境里有没有 hub 的令牌——从会话里起的有，launchd 登录起的那份没有（令牌不落盘）。"""
    return any(os.environ.get(k) for k in HUB_TOKEN_KEYS)


def _pending_note() -> str:
    epoch, text = C.wake_missed()
    if epoch is None:
        return ""
    return (f"未上报：hostgate 在 {C.fmt_when(epoch)} 有告警或处置还没送到任何会话（{text[:120]}）——"
            "跑 hostgate.py actions --since 60m，向主人报一句后 hostgate.py ack")


# ———— launchd 用户件 ————
def launchd_doc(argv: list, state: str, out_path: str) -> dict:
    """launchd 用户件的 内容（纯函数，自检核它的关键字段）：登录即起；异常退出（非零）由 launchd 重起，正常退出（stop）不重起。"""
    path = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]
    for d in (os.path.dirname(shutil.which("hapi") or "/opt/homebrew/bin/hapi"), os.path.dirname(sys.executable)):
        if d and d not in path:
            path.append(d)
    return {
        "Label": _label(),
        "ProgramArguments": argv,
        "RunAtLoad": True,
        "KeepAlive": {"SuccessfulExit": False},
        "ThrottleInterval": 30,
        "StandardOutPath": out_path,
        "StandardErrorPath": out_path,
        "EnvironmentVariables": {"PATH": ":".join(path), "HOSTGATE_STATE": state, "PYTHONUNBUFFERED": "1"},
    }


def _launchctl(*a: str):
    try:
        return subprocess.run(["launchctl", *a], capture_output=True, text=True, timeout=30, check=False)
    except (OSError, subprocess.SubprocessError) as e:
        raise SystemExit(f"hostgate: launchctl 跑不了（{type(e).__name__}）") from e


def _launchd_loaded() -> bool:
    # 自检密闭口（2026-12-08 一班实抓）：守护腿不与机器级 launchd 状态耦合——
    # 真件加载时 start 会改走 install 路径并在仓内拒绝，自检红。env 旗标强制后台路由。
    if os.environ.get("HOSTGATE_SELFTEST_NO_LAUNCHD") == "1":
        return False
    return _launchctl("print", f"gui/{os.getuid()}/{_label()}").returncode == 0


def _launchd_pid():
    mm = re.search(r"^\s*pid = (\d+)", _launchctl("print", f"gui/{os.getuid()}/{_label()}").stdout, re.M)
    return int(mm.group(1)) if mm else None


# ———— 量 ————
def take_ps() -> str:
    try:
        return subprocess.run(["ps", "-Axo", "pid=,ppid=,pgid=,time=,state=,etime=,rss=,comm="],
                              capture_output=True, text=True, timeout=90, check=False).stdout
    except (OSError, subprocess.SubprocessError) as e:
        raise C.MeasureError(f"进程表量不到（{type(e).__name__}）") from e


def take_swap():
    try:
        out = subprocess.run(["sysctl", "-n", "vm.swapusage"], capture_output=True, text=True, timeout=20, check=False).stdout
    except (OSError, subprocess.SubprocessError):
        return None
    return C.parse_swap(out)


def take_mem_free_pct():
    try:
        out = subprocess.run(["memory_pressure"], capture_output=True, text=True, timeout=15, check=False).stdout
    except (OSError, subprocess.SubprocessError):
        return None
    mm = C.MEM_RE.search(out)
    return float(mm.group(1)) if mm else None


def sample(window_s: float = 1.0, mine=None) -> dict:
    """量一采。mine 给了进程组号时，运行态线程另报「本步之外」多少（守一步时把这一步自己的负载摘出去）。
    下划线开头的键只在内存里用（进沿取旗标、处置取名单），落盘的函数不碰。"""
    t0 = time.monotonic()
    first = C.parse_ps(take_ps())
    t1 = time.monotonic()
    time.sleep(window_s)
    second = C.parse_ps(take_ps())
    t2 = time.monotonic()
    span = ((t1 + window_s + t2) / 2.0) - ((t0 + t1) / 2.0)
    groups = C.group_cpu(first, second, max(span, 1e-6))
    top = C.top_groups(groups)
    chain = C.ancestor_chain(second, top[0]["top_pid"]) if top and top[0]["top_pid"] is not None else ""
    la = os.getloadavg()
    swap = take_swap()
    du = shutil.disk_usage("/")
    r_total, r_own = C.count_r(second, mine)
    try:
        text = E.take_ps_args()
        field = C.field_from_ps(text, os.getpid())
        st = E.parse_edge_ps(text, os.path.realpath(C.EDGE_BUNDLE))
        notes = C.field_notes(field, C.field_files())
    except (C.MeasureError, OSError, subprocess.SubprocessError):
        field, st, notes = {"vms": 0, "smokes": 0}, EMPTY_EDGE, []
    m = {
        "epoch": time.time(),
        "iso": dt.datetime.now().strftime("%Y-%m-%d %H:%M:%S"),
        "nproc": os.cpu_count() or 1,
        "load1": la[0], "load5": la[1], "load15": la[2],
        "r": r_total, "r_ext": r_total - r_own, "r_own": r_own, "mine": mine,
        "procs": len(second),
        "swap_total_gib": swap["total_gib"] if swap else None,
        "swap_used_gib": swap["used_gib"] if swap else None,
        "disk_free_gib": du.free / 2**30,
        "mem_free_pct": take_mem_free_pct(),
        "top": top,
        "chain": chain,
        "vms": field["vms"], "smokes": field["smokes"],
        "edge_r": len(st["renderers"]),
        "edge_cpu": round(groups.get(C.RENDERER, {}).get("cpu", 0.0), 1),
        "field": notes,
        "_procs": second,
        "_edge": st,
    }
    m["tier"], m["tier_reasons"] = C.tier_of(m, C.policy())
    return m


def _tail(m: dict) -> str:
    f = m.get("field") or []
    return ("场情：" + "；".join(f)) if f else ""


def _tier_note(m: dict) -> str:
    if m.get("tier", "normal") == "normal":
        return ""
    return f"档位：{m['tier']}（{'；'.join(m.get('tier_reasons') or [])}）"


# ———— 子命令：预检 ————
def cmd_check(args) -> int:
    try:
        m = sample(args.cpu_window, mine=args.mine)
    except C.MeasureError as e:
        print(f"hostgate: ERROR {e}——量不到就不放行")
        return 2
    ok, reasons = C.verdict(m, C.limits(args))
    an, _ = C.anomaly_verdict(m, C.anomaly_limits(args))
    C.append_sample(m, "check", ok, an)
    print(C.fmt_ok(m, args.label) if ok else C.fmt_wait(m, reasons, args.label))
    for extra in (_tier_note(m), _tail(m), _pending_note()):
        if extra:
            print(extra)
    if args.json:
        print(json.dumps({k: m[k] for k in m if k != "top" and not k.startswith("_")} | {"top": m["top"], "ok": ok, "reasons": reasons},
                         ensure_ascii=False))
    return 0 if ok else 1


def cmd_wait(args) -> int:
    lim = C.limits(args)
    alim = C.anomaly_limits(args)
    deadline = time.monotonic() + args.max
    confirm_pending = False
    while True:
        try:
            m = sample(args.cpu_window, mine=args.mine)
        except C.MeasureError as e:
            m = None
            print(f"hostgate: ERROR {e}——量不到就不放行，接着等", file=sys.stderr, flush=True)
        if m is not None:
            ok, reasons = C.verdict(m, lim)
            an, _ = C.anomaly_verdict(m, alim)
            C.append_sample(m, "wait", ok, an)
            if ok:
                if confirm_pending or args.confirm <= 0:
                    print(C.fmt_ok(m, args.label))
                    for extra in (_tier_note(m), _tail(m) if args.field else "", _pending_note()):
                        if extra:
                            print(extra)
                    break
                confirm_pending = True
                time.sleep(args.confirm)
                continue
            confirm_pending = False
        left = deadline - time.monotonic()
        if m is not None:
            print(C.fmt_wait(m, reasons, args.label) + (f"；等待中，还剩 {max(0.0, left):.0f} 秒" if left > 0 else "；等到帽了"),
                  file=sys.stderr, flush=True)
        if left <= 0:
            if m is None:
                print("hostgate: WAIT 一直量不到宿主；等到帽了，让场不硬跑")
            else:
                print(C.fmt_wait(m, reasons, args.label) + "；等到帽了，让场不硬跑")
                for extra in (_tier_note(m), _tail(m), _pending_note()):
                    if extra:
                        print(extra)
            # 让场 = TEMPFAIL（75）：合龙火车把 75 判 DEFER 不归咎票；命令自身的 rc 永不与让场混流。
            return 75
        time.sleep(min(args.interval, left))
    if args.rest:
        # 缓冲里的 OK 行要在换映像之前落出去，不然接管道的那一头收不到
        sys.stdout.flush()
        sys.stderr.flush()
        raw_slots = os.environ.get("BERRYOS_HEAVY_SLOTS", "").strip()
        max_slots = 0
        if raw_slots.isdigit():
            max_slots = int(raw_slots)
        elif os.environ.get("BERRYOS_E_RUN") == "1":
            max_slots = 2
        if max_slots > 0:
            slot_dir = os.environ.get("BERRYOS_HEAVY_SLOT_DIR", "/tmp/berryos-heavy-slots")
            try:
                with C.HeavySlotLock(slot_dir, max_slots=max_slots, timeout_s=max(60.0, args.max)):
                    return subprocess.run(args.rest, check=False).returncode
            except TimeoutError as e:
                print(f"hostgate: WAIT 重编译并发槽位全满（M={max_slots}），等到帽让场：{e}", file=sys.stderr, flush=True)
                return 75
        os.execvp(args.rest[0], args.rest)
    return 0


def cmd_guard(args) -> int:
    """守一步：起跑前先等宿主过线（同 wait）；起跑后每隔 interval 秒量一次，连着 strikes 采不过线就以退出码 75 让场。
    让场时这一步**还在跑**——守卫不发信号去停它，进程组号印在让场行里、记进 state/yield.log，停不停由驱动定。
    驱动发给守卫的终止信号原样转给这一步的进程组：那是驱动在停自己的一步，不是守卫自作主张。"""
    lim = C.limits(args)
    alim = C.anomaly_limits(args)
    pol = C.policy()
    tag = f"[{args.label}] " if args.label else ""
    deadline = time.monotonic() + args.max
    confirm_pending = False
    while True:
        try:
            m = sample(args.cpu_window)
        except C.MeasureError as e:
            m = None
            print(f"hostgate: ERROR {e}——量不到就不放行，接着等", file=sys.stderr, flush=True)
        if m is not None:
            ok, reasons = C.verdict(m, lim)
            an, _ = C.anomaly_verdict(m, alim)
            C.append_sample(m, "guard-pre", ok, an)
            if ok:
                if confirm_pending or args.confirm <= 0:
                    break
                confirm_pending = True
                time.sleep(args.confirm)
                continue
            confirm_pending = False
        left = deadline - time.monotonic()
        if left <= 0:
            if m is None:
                print(f"hostguard: {tag}WAIT 起跑前一直量不到宿主；这一步没起")
            else:
                print(f"hostguard: {tag}WAIT 起跑前宿主不过线，这一步没起：" + C.fmt_wait(m, reasons, args.label).split("WAIT ", 1)[1])
            return 1
        time.sleep(min(args.interval, left))
    if not args.rest:
        print("hostguard: 没给要守的命令（写法：hostgate.py guard --label 门名 -- <命令>）")
        return 2
    # 中途门限：交换区、空闲内存、盘余沿用预检；运行态只数这一步之外的；载荷上限取调用方给的与策略让场线里小的那个。
    elim = {"load1_max": min(args.guard_load1_max if args.guard_load1_max is not None else C.pick_limit(args, "guard_load1_max", "GUARD_LOAD1_MAX", 24.0), pol["yield_load1"]),
            "r_max": args.ext_r_max if args.ext_r_max is not None else lim["r_max"],
            "swap_used_max_gib": lim["swap_used_max_gib"], "mem_free_min_pct": lim["mem_free_min_pct"], "disk_min_gib": lim["disk_min_gib"]}
    note = _pending_note()
    if note:
        print(note, file=sys.stderr, flush=True)
    sys.stdout.flush()
    sys.stderr.flush()
    out = open(args.step_log, "a") if args.step_log else None
    try:
        child = subprocess.Popen(args.rest, start_new_session=True, stdin=subprocess.DEVNULL, stdout=out,
                                 stderr=subprocess.STDOUT if out else None)
    except OSError as e:
        print(f"hostguard: {tag}这一步起不来：{e}")
        return 127
    pgid = child.pid

    def forward(signum, frame):
        try:
            os.killpg(pgid, signum)
        except OSError:
            pass

    signal.signal(signal.SIGTERM, forward)
    signal.signal(signal.SIGINT, forward)
    strikes, worst = 0, 0
    while True:
        rc = child.poll()
        if rc is not None:
            if out:
                out.close()
            tail = "中途宿主一直过线" if worst == 0 else f"中途宿主曾连着 {worst} 采不过线（没到让场线）"
            print(f"hostguard: {tag}这一步收 rc={rc}；{tail}", file=sys.stderr, flush=True)
            return (128 - rc) if rc < 0 else rc
        time.sleep(args.interval)
        try:
            m = sample(args.cpu_window, mine=pgid)
        except C.MeasureError:
            continue
        ok, reasons = C.verdict(m, elim)
        an, _ = C.anomaly_verdict(m, alim)
        C.append_sample(m, "guard", ok, an)
        # 载荷过了策略的让场线：一采就让，不等连着几采
        over = m.get("load1") is not None and m["load1"] > pol["yield_load1"]
        strikes = args.strikes if over else (strikes + 1 if not ok else 0)
        worst = max(worst, strikes)
        if not ok and strikes >= args.strikes:
            rec = {"iso": m["iso"], "epoch": round(m["epoch"], 1), "label": args.label, "pid": pgid, "pgid": pgid,
                   "cmd": args.rest[0], "strikes": strikes, "reasons": reasons, "top": m.get("top"), "chain": m.get("chain")}
            C.ensure_state()
            with open(C.yield_path(), "a", encoding="utf-8") as f:
                f.write(json.dumps(rec, ensure_ascii=False) + "\n")
            print(f"hostguard: {tag}让场（退出码 {C.YIELD_RC}）——宿主连着 {strikes} 采不过线：" + "、".join(reasons)
                  + "；" + C.offender_line(m) + f"；这一步还在跑：pid {pgid}、进程组 {pgid}（{args.rest[0]}），停不停由驱动定", flush=True)
            return C.YIELD_RC


# ———— 子命令：监控 ————
def _lock_watch(args) -> object:
    C.ensure_state()
    fh = open(os.path.join(C.state_dir(), "watch.lock"), "a+")
    try:
        fcntl.flock(fh, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        fh.seek(0)
        old = fh.read().strip()
        print(f"hostgate: 已有监控在跑（{old or '另一份'}），这一份不重复起")
        return None
    fh.seek(0)
    fh.truncate()
    fh.write(f"pid {os.getpid()} 自 {dt.datetime.now():%Y-%m-%d %H:%M:%S}；处置 {args.dispose}；每 {args.interval:g} 秒一采\n")
    fh.flush()
    return fh


def _holder_pid(name: str):
    """锁文件 state/<name> 被占且里面记着 pid，就返回那个 pid；否则 None。"""
    lf = os.path.join(C.state_dir(), name)
    if not os.path.exists(lf):
        return None
    with open(lf, "a+") as fh:
        try:
            fcntl.flock(fh, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            pass
        else:
            fcntl.flock(fh, fcntl.LOCK_UN)
            return None
    with open(lf) as rd:
        mm = re.match(r"pid (\d+)", rd.read())
    return int(mm.group(1)) if mm else None


def _watch_pid():
    """监控在跑就返回它的 pid，否则 None。"""
    return _holder_pid("watch.lock")


def cmd_watch(args) -> int:
    """监控本体：量、记沿口、三档策略（让场只记；告警记审计加通知加上报；处置按 --dispose 的模式干跑或实发）。"""
    if not args.once:
        lock = _lock_watch(args)
        if lock is None:
            return 0
        if not args.session:
            args.session = _wake_session()  # launchd 起的那份不带 --session：到点提示发给谁，看 state/wake-session
    pol = C.policy(C.parse_policy_args(args.policy))
    alim = C.anomaly_limits(args)
    prev_tier = "normal"
    streak = 0
    last_episode = last_alert = last_front_edge = last_wake = 0.0
    stop = {"flag": False}

    def on_term(signum, frame):
        stop["flag"] = True

    def report(text: str, gap: float) -> None:
        """上报到会话：环境里有 hub 令牌就排到点提示；没有（launchd 登录起的那份）就记一笔「未上报」，
        下一个调 hostgate 的会话会在 wait、check、guard 的输出里看到它。系统通知两条路都发。"""
        nonlocal last_wake
        if time.time() - last_wake < gap:
            return
        last_wake = time.time()
        if args.session and _hub_tokens_present() and E.wake_session(f"hostgate 到点提示：{text}。" + E.WAKE_HOWTO, args.session):
            return
        C.mark_wake_missed(last_wake, text)

    signal.signal(signal.SIGTERM, on_term)
    signal.signal(signal.SIGINT, on_term)
    while True:
        try:
            m = sample(args.cpu_window)
        except C.MeasureError as e:
            print(f"{dt.datetime.now():%Y-%m-%d %H:%M:%S} 量不到（{e}），这一采跳过", flush=True)
            m = None
        if m is not None:
            tier, why = m["tier"], m["tier_reasons"]
            an = tier != "normal"
            C.append_sample(m, "watch" if not args.once else "once", True, an)
            print(f"{m['iso']} {tier} 载荷 {m['load1']:.1f} 运行态 {m['r']} 交换区 {(m.get('swap_used_gib') or 0):.1f} GiB "
                  f"Edge 渲染进程 {m['edge_r']}（处理器 {m['edge_cpu']:.0f}%）第一名 {(m['top'][0]['name'] if m['top'] else '—')}", flush=True)
            now = time.time()
            fm = E.frontmost_bundle()  # 每采都问一次最前应用：Edge 到过最前的时刻要记准（处置的前置条件之一）
            if fm == C.EDGE_BUNDLE_ID:
                last_front_edge = now
            if an:
                if prev_tier == "normal":
                    C.record_anomaly("enter", m, why, {"frontmost": fm or "没问到"})
                if tier in ("alert", "dispose") and now - last_alert >= pol["alert_min_gap"]:
                    last_alert = now
                    C.record_action(dict(C._brief(m), kind="alert", reasons=why, frontmost=fm or "量不到"))
                    text = E.alert_text(m, why)
                    print(text + f"；最前应用 {fm or '量不到'}", flush=True)
                    E.notify_user(text)
                    report(text, pol["alert_min_gap"])
            if (not an) and prev_tier != "normal":
                C.record_anomaly("exit", m, [])
                print(f"{m['iso']} 回到正常档", flush=True)
            streak = streak + 1 if tier == "dispose" else 0
            if tier == "dispose" and streak >= int(pol["dispose_confirm"]) and now - last_episode >= pol["dispose_min_gap"] and not args.once:
                last_episode = now
                act, act_why = C.should_act(m, pol)
                if args.dispose == "off":
                    text = f"hostgate 处置档，但监控的处置关着：{E.summary_nums(m)}"
                elif act:
                    s = E.dispose(m, pol, args.dispose, last_front_edge=last_front_edge, reasons=why)
                    for rec in s["records"]:
                        print(E.fmt_action(rec), flush=True)
                    if s["kind"] == "dispose-batch":
                        text = f"hostgate 自动处置：{s['batches']} 批、对 {s['signaled']} 个 Edge 渲染进程发了终止信号（没退 {s['survivors']} 个）；{E.summary_nums(m)}"
                    elif s["kind"] == "dry-run":
                        n = len(s["records"][0].get("planned") or []) if s["records"] else 0
                        text = f"hostgate 处置干跑：本该对 {n} 个 Edge 渲染进程发终止信号（没发）；{E.summary_nums(m)}"
                    else:
                        text = f"hostgate 处置档但没动手：{s['note']}；{E.summary_nums(m)}"
                else:
                    C.record_action(dict(C._brief(m), kind="dispose-skipped", note=act_why, reasons=why, frontmost=fm or "量不到"))
                    text = f"hostgate 处置档但没动手：{act_why}；{E.summary_nums(m)}"
                print(text, flush=True)
                E.notify_user(text)
                report(text, 300.0)
            prev_tier = tier
        if args.once or stop["flag"]:
            return 0
        wait_s = args.hot_interval if (m is not None and m["tier"] != "normal") else args.interval
        end = time.time() + wait_s
        while time.time() < end and not stop["flag"]:
            time.sleep(min(1.0, max(0.05, end - time.time())))


def cmd_start(args) -> int:
    """起监控。装着 launchd 件的机器上走 launchd（重写件、再起）——回来的一份仍归 launchd 管；
    没装就脱离当前终端会话放到后台（双叉、新会话）；已经在跑就不重复起。"""
    if _launchd_loaded():
        return cmd_install(args)
    C.ensure_state()
    lock = _lock_watch(args)
    if lock is None:
        return 0
    lock.close()  # 放锁，由脱离出去的那一份重新取
    out = open(os.path.join(C.state_dir(), "watch.out"), "a")
    session = _own_session(args)  # 令牌是哪个会话的就叫醒哪个会话
    _save_wake_session(session)
    argv = [sys.executable, ME, "watch", "--interval", str(args.interval), "--hot-interval", str(args.hot_interval),
            "--dispose", args.dispose, "--session", session, "--cpu-window", str(args.cpu_window)]
    for it in args.policy or []:
        argv += ["--policy", it]
    pid = os.fork()
    if pid == 0:
        os.setsid()
        if os.fork() != 0:
            os._exit(0)
        sys.stdout.flush()
        sys.stderr.flush()
        os.dup2(out.fileno(), 1)
        os.dup2(out.fileno(), 2)
        os.dup2(os.open(os.devnull, os.O_RDONLY), 0)
        os.execv(sys.executable, argv)
    os.waitpid(pid, 0)
    for _ in range(40):
        time.sleep(0.25)
        who = _watch_pid()
        if who:
            print(f"hostgate: 监控已起（pid {who}，每 {args.interval:g} 秒一采，处置 {args.dispose}；日志 {C.log_path()}）；"
                  f"停用 hostgate.py stop，看用 hostgate.py status")
            return 0
    print("hostgate: 监控没起来——看 " + os.path.join(C.state_dir(), "watch.out"))
    return 1


def _stop_daemon(wait_s: float = 120.0) -> int:
    """停监控本体：只对锁文件里记着、且核实过命令行是本件 watch 的那个 pid 发终止信号。
    返回 0 停了、1 没停、-1 本来就不在跑。"""
    pid = _watch_pid()
    if pid is None:
        return -1
    line = subprocess.run(["ps", "-o", "args=", "-p", str(pid)], capture_output=True, text=True, check=False).stdout
    if "hostgate" not in line or not re.search(r"\swatch(\s|$)", line):
        print(f"hostgate: 锁文件里的 pid {pid} 不是 hostgate 的监控（{line.strip()[:80]}），不动")
        return 1
    os.kill(pid, signal.SIGTERM)
    deadline = time.time() + wait_s
    while time.time() < deadline:
        time.sleep(0.25)
        if _watch_pid() is None:
            return 0
    print(f"hostgate: 已发终止信号给 pid {pid}，{wait_s:g} 秒内没退（它可能正在一轮处置里，最多再等一两分钟）")
    return 1


def cmd_stop(args) -> int:
    """停监控。launchd 那份：监控正常退出（退出码 0），launchd 不重起——要到下次登录或 launchctl kickstart 才会再起。"""
    C.ensure_state()
    managed = _launchd_loaded()
    r = _stop_daemon()
    if r == -1:
        print("hostgate: 监控不在跑" + ("（launchd 用户件还装着，下次登录会起）" if managed else ""))
        return 0
    if r == 0:
        print("hostgate: 监控已停" + ("；launchd 那份要到下次登录或 launchctl kickstart 才会再起（卸掉用 hostgate.py uninstall）" if managed else ""))
        return 0
    return 1


def _plist_path() -> str:
    return os.path.join(os.path.expanduser("~"), "Library", "LaunchAgents", _label() + ".plist")


def cmd_install(args) -> int:
    """装成 launchd 用户件（owner 2026-12-05 批准常驻，可停可卸）：登录即起；异常退出（非零）由 launchd 重起；
    正常退出（stop）不重起。装之前先停掉手动起的那一份（全机同时只跑一份）。"""
    if _inside_git_worktree():
        print("hostgate: 这是从仓里跑的——仓里的件是源，不当常驻件；先 hostgate.py deploy，再从部署目录 install")
        return 2
    plist = _plist_path()
    if args.session:
        _save_wake_session(args.session)
    argv = [sys.executable, ME, "watch", "--dispose", args.dispose, "--interval", str(args.interval),
            "--hot-interval", str(args.hot_interval)]
    for it in args.policy or []:
        argv += ["--policy", it]
    doc = launchd_doc(argv, C.state_dir(), os.path.join(C.state_dir(), "watch.out"))
    os.makedirs(os.path.dirname(plist), exist_ok=True)
    with open(plist, "wb") as f:
        plistlib.dump(doc, f)
    if _watch_pid() is not None and _stop_daemon() != 0:
        print("hostgate: 手动起的那份监控没停下来——不装，免得两份抢")
        return 1
    if _launchd_loaded():
        _launchctl("bootout", f"gui/{os.getuid()}/{_label()}")
        time.sleep(1)
    r = _launchctl("bootstrap", f"gui/{os.getuid()}", plist)
    if r.returncode != 0:
        print(f"hostgate: launchctl bootstrap 没成：{(r.stderr or r.stdout).strip()[:200]}（plist 留在 {plist}）")
        return 1
    for _ in range(80):
        time.sleep(0.25)
        who = _watch_pid()
        if who:
            print(f"hostgate: 已装成 launchd 用户件 {_label()}（{plist}），监控已起（pid {who}，处置 {args.dispose}）")
            print(f"  登录即起；异常退出（非零）三十秒内重起；正常退出（hostgate.py stop）不重起，到下次登录或 "
                  f"launchctl kickstart gui/{os.getuid()}/{_label()} 才再起；卸：hostgate.py uninstall")
            return 0
    print(f"hostgate: launchd 件装上了（{plist}）但二十秒内没见监控起来——看 {C.state_dir()}/watch.out")
    return 1


def cmd_uninstall(args) -> int:
    """卸 launchd 用户件（连它起的进程一起带走），再停掉可能手动起着的监控。"""
    plist = _plist_path()
    was_loaded = _launchd_loaded()
    had_plist = os.path.exists(plist)
    if was_loaded:
        _launchctl("bootout", f"gui/{os.getuid()}/{_label()}")
        time.sleep(1)
    if had_plist:
        os.remove(plist)
    _stop_daemon()
    if was_loaded or had_plist:
        print(f"hostgate: launchd 用户件已卸（{plist} 已删）；监控已停")
    else:
        print("hostgate: launchd 用户件本来就没装；监控已停")
    return 0


# ———— 传令兵：各会话自己 arm 一份（owner 2026-12-05 拍板），盯着「未上报」的记号，替监控把到点提示排进**自己的**会话 ————
def _own_session(args) -> str:
    """这份进程叫醒谁、用的是谁的令牌：起它的那个会话（环境里的 HAPI_SESSION_ID）。显式给的 --session 得与它一致——
    令牌是哪个会话的就只能叫醒哪个会话（hub 那头本来也只许会话给自己排）。"""
    env_session = os.environ.get("HAPI_SESSION_ID") or ""
    if args.session and env_session and args.session != env_session:
        raise SystemExit(f"hostgate: --session 给的是 {args.session}，可这个环境里的令牌属于会话 {env_session}——令牌是哪个会话的就叫醒哪个会话")
    session = args.session or env_session
    if not session:
        raise SystemExit("hostgate: 这个环境里没有会话号（HAPI_SESSION_ID），不知道该叫醒谁——给 --session <会话 id>")
    return session


def _safe(name: str) -> str:
    return re.sub(r"[^A-Za-z0-9_-]", "_", name)


def _reporter_lock(session: str) -> str:
    return os.path.join(C.state_dir(), "reporter-" + _safe(session) + ".lock")


def _reporters() -> list:
    """在跑的传令兵 [(会话, pid)]：按 state/reporter-<会话>.lock 逐个看锁占没占。"""
    out = []
    sd = C.state_dir()
    if not os.path.isdir(sd):
        return out
    for n in sorted(os.listdir(sd)):
        m = re.fullmatch(r"reporter-(.+)\.lock", n)
        if m:
            pid = _holder_pid(n)
            if pid is not None:
                out.append((m.group(1), pid))
    return out


def _spawn_detached(argv: list, out_path: str, lockname: str, what: str) -> int:
    """双叉脱离终端起一个后台进程，等它取到自己的锁；返回它的 pid 或 None。"""
    out = open(out_path, "a")
    pid = os.fork()
    if pid == 0:
        os.setsid()
        if os.fork() != 0:
            os._exit(0)
        sys.stdout.flush()
        sys.stderr.flush()
        os.dup2(out.fileno(), 1)
        os.dup2(out.fileno(), 2)
        os.dup2(os.open(os.devnull, os.O_RDONLY), 0)
        os.execv(sys.executable, argv)
    os.waitpid(pid, 0)
    for _ in range(40):
        time.sleep(0.25)
        who = _holder_pid(lockname)
        if who:
            return who
    print(f"hostgate: {what}没起来——看 {out_path}")
    return 0


def cmd_arm(args) -> int:
    """起本会话的传令兵（脱离终端的后台进程，一个会话至多一份）。launchd 登录起的监控环境里没有 hub 令牌，送不到会话，
    只能记「未上报」；传令兵拿着起它的那个会话的令牌（只在内存里，不落盘），一看见记号就向**自己的**会话排到点提示。
    几份传令兵之间靠「已叫醒」的戳让行：同一笔记号十分钟内只叫醒一次。重启机器后都没了——各会话自己再 arm。"""
    if not _hub_tokens_present():
        print("hostgate: 这个环境里没有 hub 令牌，传令兵起不来（要在会话里跑）")
        return 1
    session = _own_session(args)
    C.ensure_state()
    lf = _reporter_lock(session)
    fh = open(lf, "a+")
    try:
        fcntl.flock(fh, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        fh.seek(0)
        print(f"hostgate: 本会话的传令兵已经在跑（{fh.read().strip()}），不重复起")
        return 0
    fh.close()  # 放锁，由脱离出去的那一份重新取
    who = _spawn_detached([sys.executable, ME, "reporter", "--session", session],
                          os.path.join(C.state_dir(), "reporter-" + _safe(session) + ".out"), os.path.basename(lf), "传令兵")
    if not who:
        return 1
    print(f"hostgate: 传令兵已起（pid {who}，叫醒的是本会话 {session}）；停用 hostgate.py disarm")
    return 0


def cmd_disarm(args) -> int:
    """停传令兵：缺省只停本会话那一份（只对锁文件里记着、且核实过命令行是本件 reporter 的那个 pid 发终止信号）；
    --all 停全部（给主人清场用）。"""
    C.ensure_state()
    targets = _reporters()
    if not args.all:
        session = args.session or os.environ.get("HAPI_SESSION_ID") or ""
        if not session:
            print("hostgate: 没给 --session、环境里也没有会话号——不知道停哪一份（全停用 --all）")
            return 1
        targets = [x for x in targets if x[0] == session]
    if not targets:
        print("hostgate: 传令兵不在跑")
        return 0
    rc = 0
    for session, pid in targets:
        line = subprocess.run(["ps", "-o", "args=", "-p", str(pid)], capture_output=True, text=True, check=False).stdout
        if "hostgate" not in line or not re.search(r"\sreporter(\s|$)", line):
            print(f"hostgate: 锁文件里记的 pid {pid}（会话 {session}）不是 hostgate 的传令兵（{line.strip()[:80]}），不动")
            rc = 1
            continue
        os.kill(pid, signal.SIGTERM)
        lockname = os.path.basename(_reporter_lock(session))
        for _ in range(40):
            time.sleep(0.25)
            if _holder_pid(lockname) is None:
                break
        if _holder_pid(lockname) is None:
            print(f"hostgate: 传令兵已停（会话 {session}，原 pid {pid}）")
        else:
            print(f"hostgate: 已发终止信号给传令兵 pid {pid}（会话 {session}），十秒内没退")
            rc = 1
    return rc


def _set_flag(flag: dict):
    def handler(signum, frame):
        flag["flag"] = True
    return handler


def cmd_reporter(args) -> int:
    """传令兵本体（前台循环）：每 15 秒看一眼「未上报」的记号；该自己叫（「已叫醒」的戳不在冷却期内）就向**自己的**会话
    排到点提示，排上就盖戳；排不进去（令牌过期等）一分钟后再试，记号一直留着。"""
    C.ensure_state()
    session = _own_session(args)
    lockname = os.path.basename(_reporter_lock(session))
    fh = open(_reporter_lock(session), "a+")
    try:
        fcntl.flock(fh, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        return 0
    fh.seek(0)
    fh.truncate()
    fh.write(f"pid {os.getpid()} 自 {dt.datetime.now():%Y-%m-%d %H:%M:%S}；叫醒会话 {session}\n")
    fh.flush()
    stop = {"flag": False}
    signal.signal(signal.SIGTERM, _set_flag(stop))
    signal.signal(signal.SIGINT, _set_flag(stop))
    next_try = 0.0
    while not stop["flag"]:
        epoch, text = C.wake_missed()
        if epoch is None:
            next_try = 0.0
        elif time.time() >= next_try:
            now = time.time()
            if not C.should_wake(epoch, C.read_notified(), now):
                pass  # 别的传令兵刚为这一笔叫醒过它自己的会话；过了冷却期还没人销记号，这里会接手
            elif E.wake_session(f"hostgate 到点提示：{text}。" + E.WAKE_HOWTO, session):
                C.write_notified(epoch, session, now)
                next_try = now + 60.0
                print(f"{dt.datetime.now():%Y-%m-%d %H:%M:%S} 已向本会话排到点提示：{text[:100]}", flush=True)
            else:
                next_try = now + 60.0
                print(f"{dt.datetime.now():%Y-%m-%d %H:%M:%S} 排不进去（令牌可能过期或 hub 不通）；记号留着，一分钟后重试", flush=True)
        end = time.time() + 15.0
        while time.time() < end and not stop["flag"]:
            time.sleep(min(1.0, max(0.05, end - time.time())))
    return 0


# ———— 子命令：看 ————
def cmd_policy(args) -> int:
    pol = C.policy(C.parse_policy_args(args.policy))
    who = _watch_pid()
    running = "不在跑"
    if who is not None:
        with open(os.path.join(C.state_dir(), "watch.lock")) as rd:
            running = "在跑（" + rd.read().strip() + "）"
    print(f"监控：{running}")
    print(f"让场：一分钟载荷 > {pol['yield_load1']:g}（所有重活的硬线；wait 与 guard 的载荷上限取调用方给的与它里小的那个）")
    print(f"告警：载荷 > {pol['alert_load1']:g}，或交换区已用 ≥ {pol['alert_swap_gib']:g} GiB，或 Edge 渲染进程 > {pol['alert_edge_renderers']:g}；"
          f"两次告警至少隔 {pol['alert_min_gap']:g} 秒")
    print(f"处置：载荷 > {pol['dispose_load1']:g}，或交换区已用占比 ≥ {pol['dispose_swap_ratio']:.0%} 且总量 ≥ {pol['dispose_swap_total_gib']:g} GiB，"
          f"或 Edge 渲染进程 > {pol['dispose_edge_renderers']:g}；连着 {pol['dispose_confirm']} 采才动手；两轮至少隔 {pol['dispose_min_gap']:g} 秒")
    print(f"      只动 Edge 稳定版（{C.EDGE_BUNDLE_ID}）的渲染进程：每批至多 {pol['dispose_batch']} 个、批间隔 {pol['dispose_batch_interval']:g} 秒、"
          f"一轮至多 {pol['dispose_max_batches']} 批、降到 {pol['stop_edge_renderers']:g} 个就停")
    print(f"      载荷或交换区触发的处置还要 Edge 渲染进程合计处理器 ≥ {pol['dispose_edge_cpu']:g}% 才动手，否则只告警")
    print(f"      Edge 在最前、或最近 {pol['edge_idle_grace']:g} 秒里到过最前、或最前应用量不到：不动手")
    print("处置对象：稳定版 Edge 包里的渲染进程（父进程是 Edge 主进程、不是扩展与内嵌、起跑满一分钟），最老的先，只发 SIGTERM；"
          "主进程、其他辅助进程、别的应用一概不碰")
    return 0


def cmd_edge(args) -> int:
    bundle_real = os.path.realpath(C.EDGE_BUNDLE)
    ident = E.edge_identity_ok(bundle_real)
    st = E.parse_edge_ps(E.take_ps_args(), bundle_real)
    fm = E.frontmost_bundle()
    print(f"Edge 稳定版包身份：{'对得上（' + C.EDGE_BUNDLE_ID + '）' if ident else '对不上——处置不会动手'}")
    for ln in E.edge_view(st, fm):
        print(ln)
    return 0 if ident else 1


def cmd_dispose(args) -> int:
    """手动跑一轮处置（验证用）。不给 --force 时要先落在处置档、且 Edge 是该动手的对象。
    联锁：实发加强制必须点名一个 Edge 主进程（--only-edge-pid）——演练不许对着没点名的实例真发。"""
    pol = C.policy(C.parse_policy_args(args.policy))
    if args.mode == "live" and args.force and args.only_edge_pid is None:
        print("hostgate: 实发加强制必须带 --only-edge-pid 点名一个 Edge 主进程（不许对着没点名的实例真发）")
        return 2
    try:
        m = sample(args.cpu_window)
    except C.MeasureError as e:
        print(f"hostgate: ERROR {e}")
        return 2
    why = list(m["tier_reasons"])
    if not args.force and m["tier"] != "dispose":
        print(f"hostgate: 不在处置档（{E.summary_nums(m)}），不动手；要演练加 --force")
        return 0
    if not args.force:
        act, act_why = C.should_act(m, pol)
        if not act:
            print(f"hostgate: 处置档但不动手：{act_why}")
            return 0
    s = E.dispose(m, pol, args.mode, force=args.force, only_main=args.only_edge_pid, max_batches=args.max_batches, reasons=why)
    for rec in s["records"]:
        print(E.fmt_action(rec))
    print(f"hostgate: {'干跑' if args.mode == 'dry-run' else '实发'}收：{s['note']}；批次 {s['batches']}、发信号 {s['signaled']} 个、没退 {s['survivors']} 个")
    if args.mode == "live" and s["kind"] == "dispose-batch":
        E.notify_user(f"hostgate 手动处置：{s['signaled']} 个 Edge 渲染进程收到终止信号")
    return 0


def cmd_actions(args) -> int:
    now = dt.datetime.now()
    t1 = C.parse_when(args.until, now).timestamp() if args.until else now.timestamp()
    t0 = C.parse_when(args.since, now).timestamp() if args.since else t1 - args.window * 60
    acts = [a for a in C.read_actions() if t0 <= a.get("epoch", 0) <= t1]
    if args.line:
        sm = C.actions_summary(C.read_actions(), t0, t1)
        print(C.actions_line(sm) or f"审计：{C.fmt_when(t0)} → {C.fmt_when(t1)} 没有告警、没有处置")
        return 0
    print(f"审计 窗 {C.fmt_when(t0)} → {C.fmt_when(t1)}")
    print(E.fmt_actions(acts))
    return 0


def cmd_report(args) -> int:
    now = dt.datetime.now()
    t1 = C.parse_when(args.until, now).timestamp() if args.until else now.timestamp()
    t0 = C.parse_when(args.since, now).timestamp() if args.since else t1 - args.window * 60
    rep = C.build_report(C.read_rows(), C.read_anomalies(), t0, t1, C.read_actions())
    if args.json:
        print(json.dumps(rep, ensure_ascii=False))
        return 1 if rep.get("segments") else 0
    print(C.fmt_report(rep, line_only=args.line))
    return 1 if rep.get("segments") else 0


def cmd_status(args) -> int:
    C.ensure_state()
    path = C.log_path()
    rows = C.read_rows()
    who = _watch_pid()
    running = "不在跑"
    if who is not None:
        with open(os.path.join(C.state_dir(), "watch.lock")) as rd:
            running = "在跑（" + rd.read().strip() + "）"
    print(f"监控：{running}")
    print(f"日志：{path}（{os.path.getsize(path) if os.path.exists(path) else 0} 字节，{len(rows)} 采"
          + (f"，最后一采 {rows[-1]['iso']}）" if rows else "）"))
    an = C.read_anomalies()
    print(f"异常沿口：{len(an)} 条" + (f"（最后一条 {an[-1]['kind']} {an[-1]['iso']}）" if an else ""))
    acts = C.read_actions()
    sm = C.actions_summary(acts, 0, float("inf"))
    print("审计：" + (C.actions_line(sm) or "没有告警、没有处置"))
    reps = _reporters()
    print("传令兵：" + ("在跑（" + "；".join(f"pid {rp} 叫醒 {rs}" for rs, rp in reps) + "）" if reps
                    else "不在跑（launchd 起的监控送不到会话时靠它；各会话在自己会话里跑 hostgate.py arm）"))
    note = _pending_note()
    if note:
        print(note)
    return 0


def cmd_ack(args) -> int:
    """会话向主人报过之后，销掉「未上报」的记号。"""
    epoch, _ = C.wake_missed()
    C.clear_wake_missed()
    print("hostgate: 未上报的记号已销（" + (f"那是 {C.fmt_when(epoch)} 的告警或处置" if epoch is not None else "本来就没有") + "）")
    return 0


def cmd_selftest(args) -> int:
    import hostgate_selftest
    return hostgate_selftest.run(skip_live=args.skip_live or sys.platform != "darwin")


def _inside_git_worktree(path: str = ME) -> bool:
    """这份 hostgate 是不是仓里的那一份（往上找得到 .git）。仓里的是源，不当常驻件。"""
    d = os.path.dirname(os.path.realpath(path))
    while True:
        if os.path.exists(os.path.join(d, ".git")):
            return True
        nxt = os.path.dirname(d)
        if nxt == d:
            return False
        d = nxt


SOURCE_FILES = ("hostgate.py", "hostgate_core.py", "hostgate_edge.py", "hostgate_selftest.py")
SOURCE_DOCS = {"hostgate.md": "README.md"}


def cmd_deploy(args) -> int:
    """把仓里的这一份部署到常驻目录（逐件原子换入，说明件换名 README.md），换完逐件对拍。
    缺省不动在跑的监控；--restart 才让 launchd 重起它（装着 launchd 件的话）。"""
    to = os.path.realpath(args.to or C.DEFAULT_HOME)
    here = os.path.dirname(ME)
    if to == os.path.realpath(here):
        print("hostgate: 这里就是部署目录，不用部署")
        return 0
    os.makedirs(to, exist_ok=True)
    changed = []
    for name in SOURCE_FILES + tuple(SOURCE_DOCS):
        src = os.path.join(here, name)
        if not os.path.isfile(src):
            print(f"hostgate: 仓里缺 {name}——不部署")
            return 1
        data = open(src, "rb").read()
        dst = os.path.join(to, SOURCE_DOCS.get(name, name))
        if os.path.isfile(dst) and open(dst, "rb").read() == data:
            continue
        tmp = dst + ".new"
        with open(tmp, "wb") as f:
            f.write(data)
        os.replace(tmp, dst)
        changed.append(SOURCE_DOCS.get(name, name))
    bad = [n for n in SOURCE_FILES if open(os.path.join(here, n), "rb").read() != open(os.path.join(to, n), "rb").read()]
    if bad:
        print(f"hostgate: 部署后对拍不上：{'、'.join(bad)}")
        return 1
    print(f"hostgate: 已部署到 {to}（换入 {len(changed)} 件{'' if not changed else '：' + '、'.join(changed)}；{len(SOURCE_FILES)} 件逐字节一致）")
    if _launchd_loaded():
        if args.restart:
            r = _launchctl("kickstart", "-k", f"gui/{os.getuid()}/{_label()}")
            print("hostgate: 已让 launchd 重起监控" if r.returncode == 0 else f"hostgate: launchctl kickstart 没成：{(r.stderr or r.stdout).strip()[:160]}")
            return 0 if r.returncode == 0 else 1
        if changed:
            print("hostgate: 在跑的监控还是旧代码——要它换上新件跑 hostgate.py deploy --restart（或 launchctl kickstart -k）")
        else:
            print("hostgate: 在跑的监控跑的就是这一份，不用重起")
    return 0


# ———— 入口 ————
def add_gate_opts(p):
    p.add_argument("--load1-max", type=float, default=None, help="一分钟载荷上限（缺省 15 或环境变量；再与策略让场线取小）")
    p.add_argument("--r-max", type=float, default=None, help="运行态线程上限（缺省逻辑核数）")
    p.add_argument("--swap-used-max-gib", type=float, default=None, help="交换区已用上限 GiB（缺省 16）")
    p.add_argument("--mem-free-min-pct", type=float, default=None, help="空闲内存下限 %%（缺省 20）")
    p.add_argument("--disk-min-gib", type=float, default=None, help="盘余下限 GiB（缺省 8）")
    p.add_argument("--anom-load1", type=float, default=None)
    p.add_argument("--anom-r", type=float, default=None)
    p.add_argument("--anom-swap-gib", type=float, default=None)
    p.add_argument("--anom-disk-gib", type=float, default=None)
    p.add_argument("--anom-mem-free-pct", type=float, default=None)
    p.add_argument("--no-floor", action="store_true", help="不拿策略的让场线压载荷上限（只给自检与对照用）")
    p.add_argument("--cpu-window", type=float, default=1.0, help="两次进程表之间隔几秒量处理器增量（缺省 1）")


def add_policy_opt(p):
    p.add_argument("--policy", action="append", default=[], metavar="名=值", help="改一条策略门限，可重复")


def main(argv=None) -> int:
    argv = sys.argv[1:] if argv is None else list(argv)
    if "--selftest" in argv:  # 仓里的自检接线形（selftest_guard 认它）；非 darwin 只跑纯逻辑面
        import hostgate_selftest
        return hostgate_selftest.run(skip_live=("--skip-live" in argv) or sys.platform != "darwin")
    ap = argparse.ArgumentParser(prog="hostgate.py", description="宿主预检、监控与 Edge 专属自动处置")
    sub = ap.add_subparsers(dest="verb", required=True)
    p = sub.add_parser("check", help="量一次并裁决")
    add_gate_opts(p)
    p.add_argument("--label", default="")
    p.add_argument("--mine", type=int, default=None, help="本步的进程组号：运行态线程只数它之外的")
    p.add_argument("--json", action="store_true")
    p.set_defaults(fn=cmd_check)
    p = sub.add_parser("wait", help="等到过线再放行；到帽让场")
    add_gate_opts(p)
    p.add_argument("--max", type=float, default=900.0, help="至多等几秒（缺省 900）")
    p.add_argument("--interval", type=float, default=20.0, help="不过线时每隔几秒再量（缺省 20）")
    p.add_argument("--confirm", type=float, default=5.0, help="第一次过线后隔几秒再确认一次（缺省 5；0 = 不复核）")
    p.add_argument("--label", default="")
    p.add_argument("--mine", type=int, default=None, help="本步的进程组号：运行态线程只数它之外的")
    p.add_argument("--field", action="store_true", help="放行时也印一行场情（只报不拦）")
    p.add_argument("rest", nargs=argparse.REMAINDER, help="-- 之后是过线后才执行的命令")
    p.set_defaults(fn=cmd_wait)
    p = sub.add_parser("guard", help="守一步：起跑前等场静；跑着时宿主连着几采不过线就以退出码 75 让场（这一步不停，由驱动定）")
    add_gate_opts(p)
    p.add_argument("--max", type=float, default=900.0, help="起跑前至多等几秒（缺省 900）")
    p.add_argument("--interval", type=float, default=20.0, help="起跑后每隔几秒量一次（缺省 20）")
    p.add_argument("--confirm", type=float, default=5.0, help="起跑前第一次过线后隔几秒再确认（缺省 5；0 = 不复核）")
    p.add_argument("--strikes", type=int, default=3, help="连着几采不过线才让场（缺省 3；载荷过让场线则一采就让）")
    p.add_argument("--ext-r-max", type=float, default=None, help="中途：本步之外的运行态线程上限（缺省同 r_max）")
    p.add_argument("--guard-load1-max", type=float, default=None, help="中途：一分钟载荷上限（缺省 24；再与策略让场线取小）")
    p.add_argument("--label", default="")
    p.add_argument("--step-log", default=None, help="把这一步的输出写进这个文件（不给就继承守卫自己的输出）")
    p.add_argument("rest", nargs=argparse.REMAINDER, help="-- 之后是要守的命令")
    p.set_defaults(fn=cmd_guard)
    p = sub.add_parser("watch", help="监控本体（前台跑；一般用 start 起）")
    add_gate_opts(p)
    add_policy_opt(p)
    p.add_argument("--interval", type=float, default=300.0, help="正常档每隔几秒采一次（缺省 300）")
    p.add_argument("--hot-interval", type=float, default=20.0, help="让场档及以上每隔几秒采一次（缺省 20）")
    p.add_argument("--dispose", choices=["off", "dry-run", "live"], default="dry-run")
    p.add_argument("--session", default="", help="处置与告警时向这个会话排到点提示（start 会带上起它的会话）")
    p.add_argument("--once", action="store_true", help="只采一次就退，不取监控锁，也不处置")
    p.set_defaults(fn=cmd_watch)
    p = sub.add_parser("start", help="把监控放到后台起起来（已经在跑就不重复起）")
    add_policy_opt(p)
    p.add_argument("--interval", type=float, default=300.0)
    p.add_argument("--hot-interval", type=float, default=20.0)
    p.add_argument("--cpu-window", type=float, default=1.0)
    p.add_argument("--dispose", choices=["off", "dry-run", "live"], default="dry-run", help="dry-run 只算不发（缺省）；live 才真发")
    p.add_argument("--session", default="", help="向哪个会话排到点提示（缺省取起它的会话 HAPI_SESSION_ID）")
    p.set_defaults(fn=cmd_start)
    p = sub.add_parser("stop", help="停 hostgate 自己的监控（只停它；launchd 那份停了不重起，到下次登录才再起）")
    p.set_defaults(fn=cmd_stop)
    p = sub.add_parser("install", help="装成 launchd 用户件：登录即起、异常退出重起、stop 不重起（可卸）")
    add_policy_opt(p)
    p.add_argument("--interval", type=float, default=300.0)
    p.add_argument("--hot-interval", type=float, default=20.0)
    p.add_argument("--dispose", choices=["off", "dry-run", "live"], default="dry-run", help="dry-run 只算不发（缺省）；live 才真发")
    p.add_argument("--session", default="", help="到点提示发给哪个会话（记进 state/wake-session；不给就沿用原来的）")
    p.set_defaults(fn=cmd_install)
    p = sub.add_parser("uninstall", help="卸 launchd 用户件并停监控")
    p.set_defaults(fn=cmd_uninstall)
    p = sub.add_parser("ack", help="会话向主人报过之后，销掉「未上报」的记号")
    p.set_defaults(fn=cmd_ack)
    p = sub.add_parser("arm", help="起本会话的传令兵（在带 hub 令牌的会话里跑）：盯着「未上报」的记号，替 launchd 起的监控把到点提示排进自己的会话")
    p.add_argument("--session", default="", help="叫醒哪个会话（缺省本会话；给了就得与本会话一致——令牌是哪个会话的就叫醒哪个会话）")
    p.set_defaults(fn=cmd_arm)
    p = sub.add_parser("disarm", help="停传令兵（缺省只停本会话那一份）")
    p.add_argument("--session", default="")
    p.add_argument("--all", action="store_true", help="停全部传令兵（给主人清场用）")
    p.set_defaults(fn=cmd_disarm)
    p = sub.add_parser("deploy", help="把仓里的这一份部署到常驻目录（逐件原子换入并对拍）")
    p.add_argument("--to", default="", help=f"部署到哪（缺省 {C.DEFAULT_HOME}）")
    p.add_argument("--restart", action="store_true", help="部署后让 launchd 重起监控（装着 launchd 件的话）")
    p.set_defaults(fn=cmd_deploy)
    p = sub.add_parser("reporter", help="传令兵本体（前台循环；一般用 arm 起）")
    p.add_argument("--session", default="")
    p.set_defaults(fn=cmd_reporter)
    p = sub.add_parser("policy", help="印三档门限与监控的处置模式")
    add_policy_opt(p)
    p.set_defaults(fn=cmd_policy)
    p = sub.add_parser("edge", help="只读：Edge 稳定版现在的主进程、渲染进程与最前应用")
    p.set_defaults(fn=cmd_edge)
    p = sub.add_parser("dispose", help="手动跑一轮处置（验证用）")
    add_policy_opt(p)
    p.add_argument("--mode", choices=["dry-run", "live"], default="dry-run")
    p.add_argument("--force", action="store_true", help="不等触发（演练与验证用）")
    p.add_argument("--only-edge-pid", type=int, default=None, help="只动这一个 Edge 主进程名下的渲染进程")
    p.add_argument("--max-batches", type=int, default=None)
    p.add_argument("--cpu-window", type=float, default=1.0)
    p.set_defaults(fn=cmd_dispose)
    for name in ("actions", "report"):
        p = sub.add_parser(name, help="读审计" if name == "actions" else "汇总一段时间窗；窗内有异常退出码 1")
        p.add_argument("--since", default=None, help="HH:MM、MM-DD HH:MM 或 ISO 形；缺省取最近 --window 分钟")
        p.add_argument("--until", default=None)
        p.add_argument("--window", type=float, default=60.0 if name == "actions" else 360.0)
        p.add_argument("--line", action="store_true", help="只出结论一行")
        if name == "report":
            p.add_argument("--json", action="store_true")
        p.set_defaults(fn=cmd_actions if name == "actions" else cmd_report)
    p = sub.add_parser("status", help="监控在不在跑")
    p.set_defaults(fn=cmd_status)
    p = sub.add_parser("selftest", help="自检")
    p.add_argument("--skip-live", action="store_true")
    p.set_defaults(fn=cmd_selftest)
    args = ap.parse_args(argv)
    rest = getattr(args, "rest", None)
    if rest and rest[0] == "--":
        args.rest = rest[1:]
    return args.fn(args)


if __name__ == "__main__":
    sys.exit(main())
