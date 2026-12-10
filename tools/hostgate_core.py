"""hostgate_core——hostgate 的纯逻辑与落盘读写（没有量的动作，不发信号）。

四家共用，改它之前先跑 `hostgate.py selftest`。件头的策略与口径写在 hostgate.py。"""
from __future__ import annotations

import datetime as dt
import errno
import fcntl
import json
import os
import re
import subprocess
import time
from pathlib import Path

HERE = os.path.dirname(os.path.realpath(__file__))
LOG_MAX_BYTES = 8 * 2**20
COLUMNS = ["epoch", "iso", "src", "ok", "anomalous", "nproc", "load1", "load5", "load15", "r", "procs",
           "swap_total_gib", "swap_used_gib", "disk_free_gib", "mem_free_pct", "vms", "smokes", "edge_r", "edge_cpu", "tier",
           "top1", "top1_n", "top1_cpu", "top1_r", "top2", "top2_n", "top2_cpu", "top2_r",
           "top3", "top3_n", "top3_cpu", "top3_r", "chain"]
HEADER = "\t".join(COLUMNS)
TIERS = ("normal", "yield", "alert", "dispose")

GATE_DEFAULTS = {"load1_max": 15.0, "r_max": None, "swap_used_max_gib": 16.0, "mem_free_min_pct": 20.0, "disk_min_gib": 8.0}
ANOM_DEFAULTS = {"anom_load1": 24.0, "anom_r": 24.0, "anom_swap_gib": 24.0, "anom_disk_gib": 8.0, "anom_mem_free_pct": 10.0}

# owner 2026-12-05 的三档策略；每一条的来由写在 hostgate.py 的件头。
POLICY_DEFAULTS = {
    "yield_load1": 100.0,
    "alert_load1": 200.0,
    "dispose_load1": 400.0,
    "alert_swap_gib": 24.0,
    "dispose_swap_ratio": 0.90,
    "dispose_swap_total_gib": 24.0,
    "alert_edge_renderers": 120.0,
    "dispose_edge_renderers": 150.0,
    "stop_edge_renderers": 100.0,
    "dispose_edge_cpu": 400.0,
    "dispose_batch": 20,
    "dispose_batch_interval": 5.0,
    "dispose_max_batches": 10,
    "dispose_min_gap": 600.0,
    "dispose_confirm": 2,
    "edge_idle_grace": 60.0,
    "alert_min_gap": 600.0,
}
INT_KEYS = {"dispose_batch", "dispose_max_batches", "dispose_confirm"}

EDGE_BUNDLE = "/Applications/Microsoft Edge.app"
EDGE_BUNDLE_ID = "com.microsoft.edgemac"
RENDERER = "Microsoft Edge Helper (Renderer)"
YIELD_RC = 75  # 专属退出码：这一步让场（EX_TEMPFAIL）；这一步本身不停，停不停由驱动定

PS_RE = re.compile(
    r"^\s*(?P<pid>\d+)\s+(?P<ppid>\d+)\s+(?P<pgid>\d+)\s+(?P<time>[\d:.\-]+)\s+(?P<state>\S+)\s+(?P<etime>\S+)\s+(?P<rss>\d+)\s+(?P<comm>\S.*)$"
)
SWAP_RE = re.compile(r"total\s*=\s*([\d.]+)M\s+used\s*=\s*([\d.]+)M\s+free\s*=\s*([\d.]+)M")
MEM_RE = re.compile(r"System-wide memory free percentage:\s*(\d+)%")
ARGS_RE = re.compile(r"^\s*(\d+)\s+(\d+)\s+(\S+)\s+(.*)$")
# 场上件：冒烟与门脚本按命令头三段里的脚本名认（解释器加脚本路径；`git log -- tools/smoke.sh` 这种不算）。
SMOKE_NAME_RE = re.compile(r"(?:smoke\.sh|smoke-smp\.sh|smoke-image\.sh|smoke-cli\.sh|boot-probes\.sh|gui-prod-smoke\.py|gui8-smoke\.py|gate20-run\.py)")
FIELD_FILES = ["/tmp/dfx-gui-tcg.lock", "/tmp/berryos-smoke.lock", "/tmp/dfx-gui-yield"]
HVF_SLOTS = "/tmp/dfx-gui-hvf.slots"
# 浏览器类的进程才记旗标，而且只记「安全的」：名在白名单里的连值一起记（自动化与无头的迹象），其余只留名。
BROWSER_HINTS = ("Edge", "Chrome", "Chromium", "Brave", "Firefox", "Arc", "Headless")
SAFE_FLAG_KEYS = {"type", "utility-sub-type", "extension-process", "headless", "remote-debugging-port", "enable-automation",
                  "user-data-dir", "profile-directory", "disable-gpu"}


# ———— 解析与聚合 ————
def parse_cpu_time(s: str) -> float:
    """ps 的 time 列：[dd-]hh:mm:ss.ss 或 mm:ss.ss，返回秒。"""
    days = 0
    if "-" in s:
        d, s = s.split("-", 1)
        days = int(d)
    secs = 0.0
    for part in s.split(":"):
        secs = secs * 60 + float(part)
    return days * 86400.0 + secs


def parse_age(s: str) -> float:
    """ps 的 etime 列（已经跑了多久）：[[dd-]hh:]mm[:ss]，返回秒。"""
    days = 0
    if "-" in s:
        d, s = s.split("-", 1)
        days = int(d)
    parts = [float(x) for x in s.split(":")]
    if len(parts) == 2:
        parts.insert(0, 0.0)
    return days * 86400.0 + parts[0] * 3600.0 + parts[1] * 60.0 + parts[2]


def parse_ps(text: str) -> dict:
    out = {}
    for ln in text.splitlines():
        m = PS_RE.match(ln)
        if not m:
            continue
        try:
            pid, ppid, pgid = int(m["pid"]), int(m["ppid"]), int(m["pgid"])
            cpu = parse_cpu_time(m["time"])
        except ValueError:
            continue
        out[pid] = {"ppid": ppid, "pgid": pgid, "cpu": cpu, "state": m["state"], "rss": int(m["rss"]), "comm": m["comm"].strip()}
    return out


def parse_swap(text: str):
    m = SWAP_RE.search(text)
    if not m:
        return None
    return {"total_gib": float(m.group(1)) / 1024, "used_gib": float(m.group(2)) / 1024, "free_gib": float(m.group(3)) / 1024}


def basename(comm: str) -> str:
    return comm.rsplit("/", 1)[-1]


def group_cpu(first: dict, second: dict, window_s: float) -> dict:
    """两次进程表之间的增量按命令名聚合：{名: {n, r, cpu, rss_mib, top_pid}}。"""
    groups: dict = {}
    for pid, p in second.items():
        base = first.get(pid)
        d = p["cpu"] - base["cpu"] if base else min(p["cpu"], window_s)
        cpu = max(0.0, d) / window_s * 100.0 if window_s > 0 else 0.0
        name = basename(p["comm"])
        g = groups.setdefault(name, {"n": 0, "r": 0, "cpu": 0.0, "rss_mib": 0.0, "top_pid": None, "top_cpu": -1.0})
        g["n"] += 1
        if p["state"][:1] == "R":
            g["r"] += 1
        g["cpu"] += cpu
        g["rss_mib"] += p["rss"] / 1024.0
        if cpu > g["top_cpu"]:
            g["top_cpu"], g["top_pid"] = cpu, pid
    return groups


def top_groups(groups: dict, k: int = 3) -> list:
    rows = sorted(groups.items(), key=lambda kv: (-kv[1]["cpu"], -kv[1]["r"], kv[0]))[:k]
    return [{"name": n, "n": g["n"], "r": g["r"], "cpu": round(g["cpu"], 1), "rss_mib": round(g["rss_mib"]),
             "top_pid": g["top_pid"]} for n, g in rows]


def ancestor_chain(procs: dict, pid, depth: int = 7) -> str:
    names = []
    p = pid
    seen = set()
    while p in procs and p not in seen and len(names) < depth:
        seen.add(p)
        names.append(f"{basename(procs[p]['comm'])}[{p}]")
        p = procs[p]["ppid"]
    if p not in procs and len(names) < depth:
        names.append(f"[{p}]")
    return " ← ".join(names)


def count_r(procs: dict, mine=None) -> tuple:
    """运行态线程数：(总数, 其中进程组 mine 里的)。mine 为空时第二项是 0。"""
    total = own = 0
    for p in procs.values():
        if p["state"][:1] != "R":
            continue
        total += 1
        if mine is not None and p.get("pgid") == mine:
            own += 1
    return total, own


def safe_flags(tokens: list, limit: int = 14) -> list:
    out = []
    for tok in tokens[1:]:
        if not tok.startswith("--"):
            continue
        key, _, val = tok[2:].partition("=")
        if key in SAFE_FLAG_KEYS:
            v = val
            if key == "user-data-dir" and v:
                v = basename(v)
            out.append("--" + key + (f"={v}" if v else ""))
        else:
            out.append("--" + key)
        if len(out) >= limit:
            break
    return out


def browser_flags(pid, procs: dict, depth: int = 4) -> list:
    """从 pid 沿父链往上，浏览器类进程各记一条 {pid, comm, flags}（只在异常进沿时调，一次三四条 ps）。"""
    out = []
    p = pid
    for _ in range(depth):
        if not p or p not in procs or p <= 1:
            break
        comm = basename(procs[p]["comm"])
        if any(h in comm for h in BROWSER_HINTS):
            try:
                args = subprocess.run(["ps", "-o", "args=", "-p", str(p)], capture_output=True, text=True, timeout=20, check=False).stdout.strip()
            except (OSError, subprocess.SubprocessError):
                args = ""
            out.append({"pid": p, "comm": comm, "flags": safe_flags(args.split()) if args else []})
        p = procs[p]["ppid"]
    return out


def flags_text(flags: list) -> str:
    """把 browser_flags 的结果压成一句：谁带哪些安全旗标；没有自动化旗标也写明。"""
    if not flags:
        return ""
    parts = []
    for f in flags:
        fl = f.get("flags") or []
        parts.append(f"{f['comm']}：" + ("、".join(fl) if fl else "（无旗标）"))
    return "；".join(parts)


def field_from_ps(text: str, self_pid: int) -> dict:
    """按整条命令行认场上的 BerryOS 件：{vms, smokes, samples}。安卓模拟器不算。"""
    vms = smokes = 0
    samples = []
    for ln in text.splitlines():
        m = ARGS_RE.match(ln)
        if not m or int(m.group(1)) == self_pid:
            continue
        head = [basename(t) for t in m.group(4).split()[:3]]
        argv0 = head[0]
        if argv0.startswith("qemu-system-") and "android-sdk/emulator" not in ln:
            vms += 1
            samples.append(argv0 + "（" + ("hvf" if "-accel hvf" in ln else "tcg") + "）")
        elif argv0.startswith("bq-") or argv0 == "qemu-9k":
            vms += 1
            samples.append(argv0)
        else:
            hit = next((h for h in head if SMOKE_NAME_RE.fullmatch(h)), None)
            if hit:
                smokes += 1
                samples.append(hit)
    return {"vms": vms, "smokes": smokes, "samples": samples}


def field_files() -> dict:
    out = {}
    for path in FIELD_FILES:
        if os.path.exists(path):
            owner = ""
            if os.path.isdir(path) and os.path.exists(os.path.join(path, "owner")):
                try:
                    owner = open(os.path.join(path, "owner"), errors="replace").read().strip().splitlines()[0][:60]
                except OSError:
                    owner = ""
            names = {"dfx-gui-tcg.lock": "软件模拟锁", "berryos-smoke.lock": "冒烟锁", "dfx-gui-yield": "让场门"}
            out[path] = names.get(os.path.basename(path), os.path.basename(path)) + (f"（{owner}）" if owner else "")
    if os.path.isdir(HVF_SLOTS):
        for n in sorted(os.listdir(HVF_SLOTS)):
            out[os.path.join(HVF_SLOTS, n)] = f"硬件加速槽 {n}"
    return out


def field_notes(field: dict, files: dict) -> list:
    """场情短句：只报不拦。"""
    out = []
    if field["vms"] or field["smokes"]:
        out.append(f"BerryOS 虚机 {field['vms']}、冒烟或门脚本 {field['smokes']}"
                   + (f"（{'、'.join(field['samples'][:6])}）" if field["samples"] else ""))
    for note in files.values():
        out.append(f"{note} 在")
    return out


# ———— 裁决与三档策略 ————
def shown_r(m: dict) -> str:
    """裁决与打印用的运行态线程数：给了「本步」的进程组时只数本步之外的，并注明。"""
    if m.get("mine") is not None:
        return f"{m['r_ext']}（本步之外；本步自身 {m['r_own']}）"
    return str(m["r"])


def verdict(m: dict, lim: dict) -> tuple:
    reasons = []
    if m.get("load1") is not None and m["load1"] > lim["load1_max"]:
        reasons.append(f"载荷 {m['load1']:.1f}（上限 {lim['load1_max']:g}）")
    r_val = m.get("r_ext", m.get("r"))
    if r_val is not None and r_val > lim["r_max"]:
        reasons.append(f"运行态线程 {shown_r(m)}（上限 {lim['r_max']:g}）")
    if m.get("swap_used_gib") is not None and m["swap_used_gib"] > lim["swap_used_max_gib"]:
        reasons.append(f"交换区已用 {m['swap_used_gib']:.1f} GiB（上限 {lim['swap_used_max_gib']:g}）")
    if m.get("mem_free_pct") is not None and m["mem_free_pct"] < lim["mem_free_min_pct"]:
        reasons.append(f"空闲内存 {m['mem_free_pct']:.0f}%（下限 {lim['mem_free_min_pct']:g}）")
    if m.get("disk_free_gib") is not None and m["disk_free_gib"] < lim["disk_min_gib"]:
        reasons.append(f"盘余 {m['disk_free_gib']:.1f} GiB（下限 {lim['disk_min_gib']:g}）")
    return (not reasons), reasons


def anomaly_verdict(m: dict, alim: dict) -> tuple:
    reasons = []
    if m.get("load1") is not None and m["load1"] >= alim["anom_load1"]:
        reasons.append(f"载荷 {m['load1']:.0f}")
    if m.get("r") is not None and m["r"] >= alim["anom_r"]:
        reasons.append(f"运行态 {m['r']}")
    if m.get("swap_used_gib") is not None and m["swap_used_gib"] >= alim["anom_swap_gib"]:
        reasons.append(f"交换区 {m['swap_used_gib']:.1f} GiB")
    if m.get("disk_free_gib") is not None and m["disk_free_gib"] < alim["anom_disk_gib"]:
        reasons.append(f"盘余 {m['disk_free_gib']:.1f} GiB")
    if m.get("mem_free_pct") is not None and m["mem_free_pct"] < alim["anom_mem_free_pct"]:
        reasons.append(f"空闲内存 {m['mem_free_pct']:.0f}%")
    return (bool(reasons)), reasons


def pick_limit(args, cli: str, key: str, default):
    """门限的取法：命令行 > 环境变量 HOSTGATE_<名> > 缺省。"""
    v = getattr(args, cli, None) if cli else None
    if v is None:
        raw = os.environ.get("HOSTGATE_" + key.upper())
        v = float(raw) if raw not in (None, "") else default
    return float(v)


def limits(args) -> dict:
    """预检门限；再把载荷上限压到策略的让场线之下——所有重活的硬线，调用方调宽也越不过。"""
    n = os.cpu_count() or 1
    lim = {
        "load1_max": pick_limit(args, "load1_max", "load1_max", GATE_DEFAULTS["load1_max"]),
        "r_max": pick_limit(args, "r_max", "r_max", n),
        "swap_used_max_gib": pick_limit(args, "swap_used_max_gib", "swap_used_max_gib", GATE_DEFAULTS["swap_used_max_gib"]),
        "mem_free_min_pct": pick_limit(args, "mem_free_min_pct", "mem_free_min_pct", GATE_DEFAULTS["mem_free_min_pct"]),
        "disk_min_gib": pick_limit(args, "disk_min_gib", "disk_min_gib", GATE_DEFAULTS["disk_min_gib"]),
    }
    if not getattr(args, "no_floor", False):
        lim["load1_max"] = min(lim["load1_max"], policy()["yield_load1"])
    return lim


def anomaly_limits(args) -> dict:
    return {k: pick_limit(args, k, k, d) for k, d in ANOM_DEFAULTS.items()}


def policy(overrides: dict = None) -> dict:
    """三档门限：缺省值 ← 环境变量 HOSTGATE_POLICY_<名> ← 调用方给的覆盖。"""
    out = dict(POLICY_DEFAULTS)
    for k in list(out):
        raw = os.environ.get("HOSTGATE_POLICY_" + k.upper())
        if raw not in (None, ""):
            out[k] = int(float(raw)) if k in INT_KEYS else float(raw)
    for k, v in (overrides or {}).items():
        if k not in POLICY_DEFAULTS:
            raise SystemExit(f"hostgate: 不认识的策略名 {k!r}（有：{'、'.join(sorted(POLICY_DEFAULTS))}）")
        out[k] = int(float(v)) if k in INT_KEYS else float(v)
    return out


def parse_policy_args(items: list) -> dict:
    out = {}
    for it in items or []:
        k, sep, v = it.partition("=")
        if not sep or not v:
            raise SystemExit(f"hostgate: --policy 要写成 名=值（收到 {it!r}）")
        out[k.strip()] = v.strip()
    return out


def swap_dispose_hit(used, total, pol: dict) -> bool:
    """交换区的处置线：占比到九成，而且总量已经涨到 24 GiB 以上（常态就是八到十成，单看占比会常态触发）。"""
    if used is None or total is None or total <= 0:
        return False
    return total >= pol["dispose_swap_total_gib"] and used / total >= pol["dispose_swap_ratio"]


def tier_of(m: dict, pol: dict) -> tuple:
    """这一采落在哪一档：normal / yield（让场）/ alert（告警）/ dispose（处置）。"""
    lr = []
    if m.get("load1") is not None and m["load1"] > pol["dispose_load1"]:
        lr.append(f"载荷 {m['load1']:.0f}（处置线 {pol['dispose_load1']:g}）")
    if m.get("edge_r", 0) > pol["dispose_edge_renderers"]:
        lr.append(f"Edge 渲染进程 {m['edge_r']}（处置线 {pol['dispose_edge_renderers']:g}）")
    if swap_dispose_hit(m.get("swap_used_gib"), m.get("swap_total_gib"), pol):
        lr.append(f"交换区 {m['swap_used_gib']:.1f}/{m['swap_total_gib']:.1f} GiB（占比 {m['swap_used_gib'] / m['swap_total_gib']:.0%}）")
    if lr:
        return "dispose", lr
    ar = []
    if m.get("load1") is not None and m["load1"] > pol["alert_load1"]:
        ar.append(f"载荷 {m['load1']:.0f}（告警线 {pol['alert_load1']:g}）")
    if m.get("edge_r", 0) > pol["alert_edge_renderers"]:
        ar.append(f"Edge 渲染进程 {m['edge_r']}（告警线 {pol['alert_edge_renderers']:g}）")
    if m.get("swap_used_gib") is not None and m["swap_used_gib"] >= pol["alert_swap_gib"]:
        ar.append(f"交换区已用 {m['swap_used_gib']:.1f} GiB（告警线 {pol['alert_swap_gib']:g}）")
    if ar:
        return "alert", ar
    if m.get("load1") is not None and m["load1"] > pol["yield_load1"]:
        return "yield", [f"载荷 {m['load1']:.0f}（让场线 {pol['yield_load1']:g}）"]
    return "normal", []


def should_act(m: dict, pol: dict) -> tuple:
    """处置档里要不要真动手：Edge 渲染进程超线，或合计吃到四个核以上；否则只告警——真凶另有其人。"""
    if m.get("edge_r", 0) > pol["dispose_edge_renderers"]:
        return True, f"Edge 渲染进程 {m['edge_r']} 个超线"
    if (m.get("edge_cpu") or 0.0) >= pol["dispose_edge_cpu"]:
        return True, f"Edge 渲染进程合计处理器 {m['edge_cpu']:.0f}%（≥ {pol['dispose_edge_cpu']:g}）"
    return False, (f"Edge 渲染进程只有 {m.get('edge_r', 0)} 个、合计处理器 {(m.get('edge_cpu') or 0.0):.0f}%——不是它在占，只告警")


def plan_count(n_target: int, n_cands: int, pol: dict, force: bool = False, max_batches: int = None) -> int:
    """这一轮至多该发几批：把目标实例的渲染进程降到停线上（或候选发完），每批至多 dispose_batch 个，至多 max_batches 批。"""
    limit = pol["dispose_max_batches"] if max_batches is None else max_batches
    size = max(1, int(pol["dispose_batch"]))
    if n_cands <= 0 or limit <= 0:
        return 0
    if not force and n_target <= pol["stop_edge_renderers"]:
        return 0
    excess = n_cands if force else max(0, n_target - int(pol["stop_edge_renderers"]))
    return int(min(limit, -(-excess // size)))


def offender_line(m: dict) -> str:
    top = m.get("top") or []
    if not top:
        return "占场：进程表为空"
    t = top[0]
    names = "、".join(f"{x['name']} {x['n']} 个" for x in top[1:3])
    s = f"占场：{t['name']} {t['n']} 个（处理器 {float(t['cpu']):.0f}%、运行态 {t['r']}）"
    if m.get("chain"):
        s += f"；{m['chain']}"
    if names:
        s += f"；其后：{names}"
    return s


def fmt_ok(m: dict, label: str = "") -> str:
    tag = f"[{label}] " if label else ""
    mem = "未知" if m.get("mem_free_pct") is None else f"{m['mem_free_pct']:.0f}%"
    swap = "未知" if m.get("swap_used_gib") is None else f"{m['swap_used_gib']:.1f} GiB"
    return (f"hostgate: {tag}OK 载荷 {m['load1']:.1f} 运行态 {shown_r(m)} 交换区已用 {swap} "
            f"空闲内存 {mem} 盘余 {m['disk_free_gib']:.1f} GiB")


def fmt_wait(m: dict, reasons: list, label: str = "") -> str:
    tag = f"[{label}] " if label else ""
    return f"hostgate: {tag}WAIT " + "、".join(reasons) + "；" + offender_line(m)


def transitions(seq: list) -> list:
    """异常序列 → 沿口事件 [(下标, 'enter'|'exit')]；第一采若异常也算 enter。"""
    events = []
    prev = False
    for i, an in enumerate(seq):
        if an and not prev:
            events.append((i, "enter"))
        elif prev and not an:
            events.append((i, "exit"))
        prev = an
    return events


# ———— 落盘 ————
class MeasureError(Exception):
    """量不到宿主（进程表、空闲内存）——调用方按「不放行、接着等」处置。"""


# 常驻件部署在仓外这个目录（仓里 tools/hostgate*.py 是源，`hostgate.py deploy` 逐件换入）；状态目录跟着它——
# 仓里跑的那一份与部署的那一份共用同一份状态，仓的工作树里不落任何运行时文件。
DEFAULT_HOME = os.path.expanduser("~/.berryos-audit-keep/20261205-hostgate")
DEFAULT_STATE = os.path.join(DEFAULT_HOME, "state")


def state_dir() -> str:
    return os.environ.get("HOSTGATE_STATE") or DEFAULT_STATE


def ensure_state() -> None:
    os.makedirs(state_dir(), exist_ok=True)


def log_path() -> str:
    return os.path.join(state_dir(), "hostgate.log")


def anomalies_path() -> str:
    return os.path.join(state_dir(), "anomalies.log")


def actions_path() -> str:
    return os.path.join(state_dir(), "actions.log")


def yield_path() -> str:
    return os.path.join(state_dir(), "yield.log")


# ———— 「未上报」的记号：监控没能把告警或处置送到会话时留下，下一个调 hostgate 的会话会在输出里看到 ————
def wake_missed_path() -> str:
    return os.path.join(state_dir(), "wake-missed")


def mark_wake_missed(epoch: float, text: str) -> None:
    ensure_state()
    with open(wake_missed_path(), "w", encoding="utf-8") as f:
        f.write(f"{epoch:.0f}\t{fmt_when(epoch)}\t{text.replace(chr(9), ' ').replace(chr(10), ' ')}\n")


def wake_missed() -> tuple:
    """(时刻, 文字)；没有记号返回 (None, "")。"""
    try:
        with open(wake_missed_path(), encoding="utf-8") as f:
            epoch, _, rest = f.read().strip().partition("\t")
            return float(epoch), rest.partition("\t")[2]
    except (OSError, ValueError):
        return None, ""


def clear_wake_missed() -> None:
    try:
        os.remove(wake_missed_path())
    except OSError:
        pass


# ———— 「已叫醒」的戳：几份传令兵（各会话自己一份）之间的让行——同一笔记号，冷却期内谁先叫醒过自己的会话，其余的不重复叫 ————
WAKE_COOL = 600.0


def notified_path() -> str:
    return os.path.join(state_dir(), "wake-notified")


def read_notified() -> tuple:
    """(那一笔记号的时刻, 叫醒的会话, 叫醒的时刻)；没有戳返回 (None, "", 0.0)。"""
    try:
        with open(notified_path(), encoding="utf-8") as f:
            a, _, rest = f.read().strip().partition("\t")
            sess, _, t = rest.partition("\t")
            return float(a), sess, float(t)
    except (OSError, ValueError):
        return None, "", 0.0


def write_notified(marker_epoch: float, session: str, t: float) -> None:
    ensure_state()
    with open(notified_path(), "w", encoding="utf-8") as f:
        f.write(f"{marker_epoch:.0f}\t{session.replace(chr(9), ' ').replace(chr(10), ' ')}\t{t:.0f}\n")


def should_wake(marker_epoch: float, notified: tuple, now: float, cool: float = WAKE_COOL) -> bool:
    """这份传令兵要不要为这一笔叫醒自己的会话：没有别的传令兵在冷却期内为同一笔叫醒过（那一会的会话若没处理，
    过了冷却期下一份会接手）。"""
    stamp_epoch, _, stamp_t = notified
    if stamp_epoch is None:
        return True
    return not (abs(stamp_epoch - marker_epoch) < 0.5 and now - stamp_t < cool)


def _num(v, nd=2):
    return "" if v is None else f"{v:.{nd}f}"


def append_sample(m: dict, src: str, ok: bool, anomalous: bool) -> None:
    ensure_state()
    path = log_path()
    got = m.get("top") or []
    top = got[:3] + [{}] * (3 - len(got[:3]))
    row = [f"{m['epoch']:.0f}", m["iso"], src, int(ok), int(anomalous), m["nproc"],
           f"{m['load1']:.2f}", f"{m['load5']:.2f}", f"{m['load15']:.2f}", m["r"], m["procs"],
           _num(m.get("swap_total_gib")), _num(m.get("swap_used_gib")), _num(m.get("disk_free_gib")), _num(m.get("mem_free_pct"), 0),
           m.get("vms", 0), m.get("smokes", 0), m.get("edge_r", 0), _num(m.get("edge_cpu"), 1), m.get("tier", "normal"),
           top[0].get("name", ""), top[0].get("n", ""), top[0].get("cpu", ""), top[0].get("r", ""),
           top[1].get("name", ""), top[1].get("n", ""), top[1].get("cpu", ""), top[1].get("r", ""),
           top[2].get("name", ""), top[2].get("n", ""), top[2].get("cpu", ""), top[2].get("r", ""),
           (m.get("chain") or "").replace("\t", " ")]
    line = "\t".join(str(x) for x in row) + "\n"
    with open(path + ".lock", "a+", encoding="utf-8") as lf:
        fcntl.flock(lf.fileno(), fcntl.LOCK_EX)
        try:
            if os.path.exists(path) and os.path.getsize(path) > 0:
                with open(path, encoding="utf-8", errors="replace") as f:
                    first = f.readline().rstrip("\n")
                if first != HEADER or os.path.getsize(path) > LOG_MAX_BYTES:
                    os.replace(path, path + ".1")  # 表头变了（加过列）或写满了：整份转存，另起新的
            with open(path, "a", encoding="utf-8") as f:
                if os.path.getsize(path) == 0:
                    f.write(HEADER + "\n")
                f.write(line)
        finally:
            fcntl.flock(lf.fileno(), fcntl.LOCK_UN)


class HeavySlotLock:
    """跨进程有界重活槽位信号量（fcntl.flock LOCK_EX | LOCK_NB 轮询 slot-{0..max_slots-1}.lock）。

    允许 K=3..4 条并发 Claude Code lane 并行思考/编辑，同时将重型 Rust 构建/门控的并发度
    限制在 max_slots（默认 2）以内；进程异常退出时内核自动释放 flock，零死锁残留。
    """

    def __init__(
        self,
        slot_dir: Path,
        max_slots: int = 2,
        timeout_s: float = 900.0,
        poll_s: float = 0.25,
    ) -> None:
        if max_slots < 1:
            raise ValueError(f"max_slots must be >= 1, got {max_slots}")
        if timeout_s < 0:
            raise ValueError(f"timeout_s must be >= 0, got {timeout_s}")
        self.slot_dir = Path(slot_dir)
        self.max_slots = int(max_slots)
        self.timeout_s = float(timeout_s)
        self.poll_s = max(0.01, float(poll_s))
        self._fh = None
        self.slot_index: int | None = None
        self.slot_path: Path | None = None

    def acquire(self) -> "HeavySlotLock":
        if self._fh is not None:
            return self
        self.slot_dir.mkdir(parents=True, exist_ok=True)
        deadline = time.monotonic() + self.timeout_s
        while True:
            for idx in range(self.max_slots):
                p = self.slot_dir / f"slot-{idx}.lock"
                fh = open(p, "a+", encoding="utf-8")
                try:
                    fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
                except OSError as e:
                    fh.close()
                    if e.errno in (errno.EACCES, errno.EAGAIN, errno.EWOULDBLOCK):
                        continue
                    raise
                try:
                    fh.seek(0)
                    fh.truncate()
                    fh.write(f"pid={os.getpid()}\tacquired={time.time():.3f}\n")
                    fh.flush()
                except OSError:
                    pass
                self._fh = fh
                self.slot_index = idx
                self.slot_path = p
                return self
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(
                    f"HeavySlotLock: timed out after {self.timeout_s:.1f}s waiting for "
                    f"{self.max_slots} slot(s) in {self.slot_dir}"
                )
            time.sleep(min(self.poll_s, remaining))

    def release(self) -> None:
        fh = self._fh
        self._fh = None
        self.slot_index = None
        self.slot_path = None
        if fh is not None:
            try:
                fcntl.flock(fh.fileno(), fcntl.LOCK_UN)
            finally:
                fh.close()

    def __enter__(self) -> "HeavySlotLock":
        return self.acquire()

    def __exit__(self, exc_type, exc, tb) -> None:
        self.release()


def _brief(m: dict) -> dict:
    return {"epoch": round(m["epoch"], 1), "iso": m["iso"], "load1": round(m.get("load1") or 0.0, 1), "r": m.get("r"),
            "swap_used_gib": m.get("swap_used_gib"), "swap_total_gib": m.get("swap_total_gib"),
            "disk_free_gib": round(m.get("disk_free_gib") or 0.0, 2), "mem_free_pct": m.get("mem_free_pct"),
            "vms": m.get("vms", 0), "smokes": m.get("smokes", 0), "edge_r": m.get("edge_r", 0),
            "edge_cpu": round(m.get("edge_cpu") or 0.0, 1), "tier": m.get("tier", "normal"),
            "top": m.get("top"), "chain": m.get("chain")}


def record_anomaly(kind: str, m: dict, reasons: list, extra: dict = None) -> None:
    ensure_state()
    rec = dict(_brief(m), kind=kind, reasons=reasons)
    if kind == "enter" and m.get("top") and m.get("_procs"):
        rec["browser_flags"] = browser_flags(m["top"][0].get("top_pid"), m["_procs"])
    rec.update(extra or {})
    with open(anomalies_path(), "a", encoding="utf-8") as f:
        f.write(json.dumps(rec, ensure_ascii=False) + "\n")


def record_action(rec: dict) -> None:
    ensure_state()
    with open(actions_path(), "a", encoding="utf-8") as f:
        f.write(json.dumps(rec, ensure_ascii=False) + "\n")


def read_rows(path: str = None) -> list:
    path = path or log_path()
    if not os.path.exists(path):
        return []
    rows = []
    with open(path, encoding="utf-8", errors="replace") as f:
        for ln in f.read().splitlines():
            if not ln or ln.startswith("epoch\t"):
                continue
            parts = ln.split("\t")
            if len(parts) != len(COLUMNS):
                continue
            rows.append(dict(zip(COLUMNS, parts)))
    return rows


def _read_jsonl(path: str) -> list:
    if not os.path.exists(path):
        return []
    out = []
    with open(path, encoding="utf-8", errors="replace") as f:
        for ln in f.read().splitlines():
            ln = ln.strip()
            if not ln:
                continue
            try:
                out.append(json.loads(ln))
            except json.JSONDecodeError:
                continue
    return out


def read_anomalies(path: str = None) -> list:
    return _read_jsonl(path or anomalies_path())


def read_actions(path: str = None) -> list:
    return _read_jsonl(path or actions_path())


def parse_when(s: str, now: dt.datetime = None):
    """'HH:MM'（还没到就取昨天）、'MM-DD HH:MM'、'YYYY-MM-DD HH:MM[:SS]'、'YYYY-MM-DDTHH:MM'、unix 秒，
    或相对时长 '90s' / '60m' / '2h' / '1d'（距今这么久——`--since 60m` 就是它）。
    不走 strptime：不带年的格式在 3.15 起行为要变。"""
    now = now or dt.datetime.now()
    s = s.strip()
    if re.fullmatch(r"\d+(\.\d+)?", s):
        return dt.datetime.fromtimestamp(float(s))
    m = re.fullmatch(r"(\d+(?:\.\d+)?)\s*(s|m|h|d)", s)
    if m:
        return now - dt.timedelta(seconds=float(m.group(1)) * {"s": 1, "m": 60, "h": 3600, "d": 86400}[m.group(2)])
    m = re.fullmatch(r"(\d{4})-(\d{1,2})-(\d{1,2})[ T](\d{1,2}):(\d\d)(?::(\d\d(?:\.\d+)?))?", s)
    if m:
        y, mo, d, h, mi = (int(m.group(i)) for i in range(1, 6))
        sec = float(m.group(6) or 0)
        try:
            return dt.datetime(y, mo, d, h, mi, int(sec), int(round((sec - int(sec)) * 1e6)))
        except ValueError:
            raise SystemExit(f"hostgate: 不成时刻的输入 {s!r}") from None
    m = re.fullmatch(r"(\d{1,2})-(\d{1,2}) (\d{1,2}):(\d\d)", s)
    if m:
        mo, d, h, mi = (int(m.group(i)) for i in range(1, 5))
        try:
            cand = dt.datetime(now.year, mo, d, h, mi)
        except ValueError:
            raise SystemExit(f"hostgate: 不成时刻的输入 {s!r}") from None
        if cand > now:
            cand = cand.replace(year=now.year - 1)
        return cand
    m = re.fullmatch(r"(\d{1,2}):(\d\d)(?::(\d\d))?", s)
    if m:
        h, mi, sec = int(m.group(1)), int(m.group(2)), int(m.group(3) or 0)
        try:
            cand = now.replace(hour=h, minute=mi, second=sec, microsecond=0)
        except ValueError:
            raise SystemExit(f"hostgate: 不成时刻的输入 {s!r}") from None
        if cand > now:
            cand -= dt.timedelta(days=1)
        return cand
    raise SystemExit(f"hostgate: 看不懂的时刻 {s!r}（要 HH:MM、MM-DD HH:MM 或 ISO 形）")


# ———— 读回与报告 ————
def _seg_from_row(r: dict) -> dict:
    top = [{"name": r["top1"], "n": r["top1_n"], "cpu": r["top1_cpu"], "r": r["top1_r"]}]
    return {"enter": {"kind": "enter", "iso": r["iso"], "epoch": float(r["epoch"]), "reasons": ["（进沿记在窗前）"],
                      "r": int(r["r"]), "top": top, "chain": r["chain"], "vms": int(r.get("vms", 0) or 0),
                      "smokes": int(r.get("smokes", 0) or 0)}, "exit": None}


def actions_summary(actions: list, t0: float, t1: float) -> dict:
    out = {"alert": 0, "dry": 0, "batches": 0, "signaled": 0, "skipped": 0, "last": None}
    for a in actions:
        if not (t0 <= a.get("epoch", 0) <= t1):
            continue
        k = a.get("kind", "")
        if k == "alert":
            out["alert"] += 1
        elif k == "dry-run":
            out["dry"] += 1
        elif k == "dispose-batch":
            out["batches"] += 1
            out["signaled"] += len(a.get("signaled") or [])
        elif k == "dispose-skipped":
            out["skipped"] += 1
        out["last"] = a
    return out


def actions_line(sm: dict) -> str:
    if not (sm["alert"] or sm["dry"] or sm["batches"] or sm["skipped"]):
        return ""
    parts = []
    if sm["batches"]:
        parts.append(f"自动处置 {sm['batches']} 批、对 {sm['signaled']} 个 Edge 渲染进程发了终止信号")
    if sm["dry"]:
        parts.append(f"处置干跑 {sm['dry']} 次（没发信号）")
    if sm["alert"]:
        parts.append(f"告警 {sm['alert']} 次")
    if sm["skipped"]:
        parts.append(f"处置档里没动手 {sm['skipped']} 次")
    return "；".join(parts)


def fmt_when(epoch: float) -> str:
    return dt.datetime.fromtimestamp(epoch).strftime("%Y-%m-%d %H:%M:%S")


def build_report(rows: list, anomalies: list, t0: float, t1: float, actions: list = None) -> dict:
    rows = [r for r in rows if t0 <= float(r["epoch"]) <= t1]
    if not rows:
        return {"n": 0}
    peak_load = max(rows, key=lambda r: float(r["load1"]))
    peak_r = max(rows, key=lambda r: int(r["r"]))
    sw = [float(r["swap_used_gib"]) for r in rows if r["swap_used_gib"] != ""]
    mem = [float(r["mem_free_pct"]) for r in rows if r["mem_free_pct"] != ""]
    disk = [float(r["disk_free_gib"]) for r in rows if r["disk_free_gib"] != ""]
    edge = [int(r.get("edge_r", 0) or 0) for r in rows]
    segs, open_seg = [], None
    for a in anomalies:
        if not (t0 <= a["epoch"] <= t1):
            continue
        if a["kind"] == "enter":
            open_seg = {"enter": a, "exit": None}
            segs.append(open_seg)
        elif a["kind"] == "exit" and open_seg is not None:
            open_seg["exit"] = a
            open_seg = None
    if not segs and any(r["anomalous"] == "1" for r in rows):
        # 进沿记在窗前、窗里只有异常的采：拿运行态最高的那一采顶上
        segs = [_seg_from_row(peak_r)]
    worst = max(segs, key=lambda s: (s["enter"].get("r") or 0), default=None) if segs else None
    return {
        "n": len(rows), "first": rows[0]["iso"], "last": rows[-1]["iso"],
        "peak_load": float(peak_load["load1"]), "peak_load_at": peak_load["iso"],
        "peak_r": int(peak_r["r"]), "peak_r_at": peak_r["iso"],
        "swap_first": sw[0] if sw else None, "swap_max": max(sw) if sw else None, "swap_last": sw[-1] if sw else None,
        "mem_min": min(mem) if mem else None, "disk_min": min(disk) if disk else None,
        "edge_max": max(edge) if edge else 0,
        "segments": segs, "worst": worst,
        "actions": actions_summary(actions or [], t0, t1),
    }


def fmt_report(rep: dict, line_only: bool = False) -> str:
    if not rep.get("n"):
        return "宿主报告：窗内没有采样（监控没起过，或时间窗取错了）"
    segs = rep["segments"]
    sw = "未知" if rep["swap_first"] is None else f"{rep['swap_first']:.1f} → {rep['swap_max']:.1f} → {rep['swap_last']:.1f} GiB"
    mem = "未知" if rep["mem_min"] is None else f"{rep['mem_min']:.0f}%"
    act = actions_line(rep.get("actions") or {})
    act_s = f"；{act}" if act else ""
    if segs and rep["worst"]:
        w = rep["worst"]["enter"]
        t = (w.get("top") or [{}])[0]
        dur = ""
        if rep["worst"]["exit"]:
            dur = f"（{w['iso'][5:16]} → {rep['worst']['exit']['iso'][5:16]}）"
        named = f"{t.get('name', '？')} {t.get('n', '?')} 个（处理器 {float(t.get('cpu', 0)):.0f}%、运行态 {t.get('r', '?')}）"
        if w.get("chain"):
            named += f"；祖先链 {w['chain']}"
        ft = flags_text(w.get("browser_flags") or [])
        if ft:
            named += f"；旗标 {ft}"
        conclusion = (f"宿主异常 {len(segs)} 段，最长一段{dur or '（仍在进行）'}；点名：{named}；窗内峰值 载荷 {rep['peak_load']:.0f}"
                      f"（{rep['peak_load_at'][11:16]}）、运行态 {rep['peak_r']}（{rep['peak_r_at'][11:16]}）、交换区已用 {sw}{act_s}")
    else:
        conclusion = (f"宿主正常：窗 {rep['first'][5:16]} → {rep['last'][5:16]} 共 {rep['n']} 采，载荷峰值 {rep['peak_load']:.1f}、"
                      f"运行态峰值 {rep['peak_r']}、交换区已用 {sw}、空闲内存最低 {mem}、盘余最低 {rep['disk_min']:.1f} GiB{act_s}")
    if line_only:
        return conclusion
    out = [f"宿主报告 窗 {rep['first']} → {rep['last']}（{rep['n']} 采）",
           f"  载荷峰值 {rep['peak_load']:.1f}（{rep['peak_load_at']}）  运行态峰值 {rep['peak_r']}（{rep['peak_r_at']}）",
           f"  交换区已用 {sw}  空闲内存最低 {mem}  盘余最低 {rep['disk_min']:.1f} GiB  Edge 渲染进程最多 {rep['edge_max']} 个"]
    for s in segs:
        w = s["enter"]
        t = (w.get("top") or [{}])[0]
        end = s["exit"]["iso"] if s["exit"] else "仍在进行"
        out.append(f"  异常段 {w['iso']} → {end}：{'、'.join(w.get('reasons') or [])}；占场 {t.get('name', '？')} {t.get('n', '?')} 个"
                   f"（处理器 {float(t.get('cpu', 0)):.0f}%、运行态 {t.get('r', '?')}）；场上 BerryOS 虚机 {w.get('vms', 0)}、冒烟或门脚本 {w.get('smokes', 0)}")
        ft = flags_text(w.get("browser_flags") or [])
        if ft:
            out.append(f"    旗标 {ft}")
    if act:
        out.append("  处置：" + act)
    out.append("结论：" + conclusion)
    return "\n".join(out)
