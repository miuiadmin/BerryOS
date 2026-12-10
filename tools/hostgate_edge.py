"""hostgate_edge——认 Edge 稳定版的进程、处置（干跑或实发）、审计与上报。

全件里只有这里会对不是自己的进程发信号，而且只对「稳定版 Edge 包里的渲染进程」发 SIGTERM：
父进程得是 Edge 主进程、不是扩展也不是内嵌、起跑满一分钟；发之前逐个再核一遍身份；干跑模式一个信号也不发。
整条命令行只在内存里看，审计里只落 pid、父 pid、已跑秒数与包号。"""
from __future__ import annotations

import datetime as dt
import errno
import json
import os
import re
import signal
import subprocess
import time

import hostgate_core as C

# 稳定版包里的辅助进程，可执行文件有两种落法：直接一个二进制，或打成 .app（macOS 上真机就是这一种——
# 「Helpers/Microsoft Edge Helper (Renderer).app/Contents/MacOS/Microsoft Edge Helper (Renderer)」，12-05 干跑时抓出来的）。
# 第一组是包名里的类别，第二组是里面可执行文件的类别；两处都写着 (Renderer) 才算渲染进程。
HELPER_RE = re.compile(
    r"Frameworks/Microsoft Edge Framework\.framework/Versions/[^/]+/Helpers/"
    r"Microsoft Edge Helper( \([^)]*\))?"
    r"(?:\.app/Contents/MacOS/Microsoft Edge Helper( \([^)]*\))?)?"
    r"(?=\s|$)"
)
ME = os.path.join(os.path.dirname(os.path.realpath(__file__)), "hostgate.py")


def parse_edge_ps(text: str, bundle_real: str) -> dict:
    """从 `ps -Axo pid=,ppid=,etime=,command=` 的输出里认 Edge 稳定版的进程。
    只认可执行文件路径落在给定包里的：主进程（Contents/MacOS/Microsoft Edge）、渲染进程（…/Helpers/Microsoft Edge Helper (Renderer)）、
    其他辅助进程；别的应用（哪怕也叫 Edge Helper）一概不进。"""
    prefix = bundle_real.rstrip("/") + "/Contents/"
    main_exe = prefix + "MacOS/Microsoft Edge"
    out = {"mains": [], "renderers": [], "others": 0}
    for ln in text.splitlines():
        m = C.ARGS_RE.match(ln)
        if not m:
            continue
        pid, ppid = int(m.group(1)), int(m.group(2))
        rest = m.group(4)
        if not rest.startswith(prefix):
            continue
        age = C.parse_age(m.group(3))
        if rest == main_exe or rest.startswith(main_exe + " "):
            out["mains"].append({"pid": pid, "headless": "--headless" in rest, "private_profile": "--user-data-dir" in rest})
            continue
        hm = HELPER_RE.match(rest[len(prefix):])
        if not hm:
            continue
        pad = " " + rest[len(prefix) + hm.end():]
        if helper_kind(hm) == "renderer":
            out["renderers"].append({"pid": pid, "ppid": ppid, "age_s": age, "extension": " --extension-process" in pad,
                                     "embedded": (" --embedded" in pad or " --webview" in pad)})
        else:
            out["others"] += 1
    return out


def helper_kind(hm) -> str:
    """这条辅助进程算什么：打成 .app 的要包名与里面可执行文件两处都写着 (Renderer)，裸二进制的要它自己写着；其余一律「其他」，
    而其他辅助进程永不在处置对象里。"""
    outer, inner = (hm.group(1) or "").strip(), (hm.group(2) or "").strip()
    if ".app/Contents/MacOS/" in hm.group(0):
        return "renderer" if (outer, inner) == ("(Renderer)", "(Renderer)") else "other"
    return "renderer" if outer == "(Renderer)" else "other"


def edge_candidates(st: dict, only_main=None, min_age: float = 60.0) -> list:
    """可以对其发信号的那一些：渲染进程、父进程是 Edge 主进程、不是扩展也不是内嵌、起跑满 min_age 秒；最老的在前。"""
    mains = {x["pid"] for x in st["mains"]}
    c = [r for r in st["renderers"] if r["ppid"] in mains and not r["extension"] and not r["embedded"]
         and r["age_s"] >= min_age and (only_main is None or r["ppid"] == only_main)]
    c.sort(key=lambda r: (-r["age_s"], r["pid"]))
    return c


def edge_identity_ok(bundle_real: str) -> bool:
    """身份钉：包真实路径在、Info.plist 里的 CFBundleIdentifier 恰是 com.microsoft.edgemac。"""
    if not os.path.isdir(bundle_real):
        return False
    try:
        r = subprocess.run(["plutil", "-extract", "CFBundleIdentifier", "raw", os.path.join(bundle_real, "Contents", "Info.plist")],
                           capture_output=True, text=True, timeout=20, check=False)
    except (OSError, subprocess.SubprocessError):
        return False
    return r.returncode == 0 and r.stdout.strip() == C.EDGE_BUNDLE_ID


def frontmost_bundle(timeout: float = 30.0) -> str:
    """最前应用的包号（lsappinfo）；量不到返回空串。"""
    try:
        asn = subprocess.run(["lsappinfo", "front"], capture_output=True, text=True, timeout=timeout, check=False).stdout.strip()
        if not asn:
            return ""
        info = subprocess.run(["lsappinfo", "info", "-only", "bundleid", asn], capture_output=True, text=True, timeout=timeout,
                              check=False).stdout
    except (OSError, subprocess.SubprocessError):
        return ""
    mm = re.search(r'bundleID="([^"]*)"', info)
    return mm.group(1) if mm else ""


def take_ps_args() -> str:
    try:
        return subprocess.run(["ps", "-Axo", "pid=,ppid=,etime=,command="], capture_output=True, text=True, timeout=90, check=False).stdout
    except (OSError, subprocess.SubprocessError) as e:
        raise C.MeasureError(f"进程命令行量不到（{type(e).__name__}）") from e


def renderer_line_ok(ppid: int, rest: str, mains: set, bundle_real: str) -> bool:
    """发信号之前的最后一核（纯判定）：父进程仍是 Edge 主进程，命令行的可执行文件仍是那个包里的渲染进程，不是扩展也不是内嵌。"""
    if ppid not in mains:
        return False
    prefix = bundle_real.rstrip("/") + "/Contents/"
    if not rest.startswith(prefix):
        return False
    hm = HELPER_RE.match(rest[len(prefix):])
    if not hm or helper_kind(hm) != "renderer":
        return False
    pad = " " + rest[len(prefix) + hm.end():]
    return " --extension-process" not in pad and " --embedded" not in pad and " --webview" not in pad


def verify_renderer(pid: int, mains: set, bundle_real: str) -> bool:
    """发信号之前的最后一核：只看这一个 pid 现在的命令行——仍是那个包里的渲染进程、父进程仍是 Edge 主进程、不是扩展或内嵌。"""
    if pid <= 1:
        return False
    try:
        line = subprocess.run(["ps", "-o", "ppid=,args=", "-p", str(pid)], capture_output=True, text=True, timeout=20, check=False).stdout.strip()
    except (OSError, subprocess.SubprocessError):
        return False
    parts = line.split(None, 1)
    if len(parts) < 2:
        return False
    try:
        ppid = int(parts[0])
    except ValueError:
        return False
    return renderer_line_ok(ppid, parts[1], mains, bundle_real)


def alive(pid: int) -> bool:
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    except OSError:
        return True


def _age_h(age_s: float) -> str:
    return f"{age_s / 3600:.1f} 时"


def edge_view(st: dict, front: str) -> list:
    """`hostgate.py edge` 印的几行（只读）。"""
    rs = sorted(st["renderers"], key=lambda r: (-r["age_s"], r["pid"]))
    ext = sum(1 for r in rs if r["extension"])
    emb = sum(1 for r in rs if r["embedded"])
    out = [f"最前应用：{front or '量不到'}",
           f"Edge 主进程 {len(st['mains'])} 个（pid {'、'.join(str(x['pid']) + ('（无头、私有配置）' if x['headless'] else '') for x in st['mains']) or '无'}）",
           f"渲染进程 {len(rs)} 个（其中扩展 {ext}、内嵌 {emb}——都不动），其他辅助进程 {st['others']} 个（不动）"]
    cands = edge_candidates(st)
    out.append(f"可以对其动手的（稳定版、父进程是主进程、不是扩展或内嵌、起跑满一分钟）：{len(cands)} 个；最老的前五个："
               + ("、".join(f"pid {r['pid']}（{_age_h(r['age_s'])}）" for r in cands[:5]) or "无"))
    return out


# ———— 上报 ————
def notify_user(text: str) -> bool:
    """系统通知（通知中心），尽力而为；文字里只有数字与固定词。"""
    try:
        r = subprocess.run(["osascript", "-e", f'display notification "{text}" with title "hostgate"'],
                           capture_output=True, text=True, timeout=15, check=False)
        return r.returncode == 0
    except (OSError, subprocess.SubprocessError):
        return False


def wake_session(text: str, session: str) -> bool:
    """向宿主会话排一条一分钟后的到点提示（hub 到点恢复会话）；会话据此读审计、向主人报一句。"""
    if not session:
        return False
    try:
        r = subprocess.run(["hapi", "task", "add", "--session", session, "--at", "in 1m", "--text", text],
                           capture_output=True, text=True, timeout=60, check=False)
        return r.returncode == 0
    except (OSError, subprocess.SubprocessError):
        return False


WAKE_HOWTO = (f"做法：跑 python3 {ME} actions --since 30m 与 report --line，向主人报一句（时刻、载荷、交换区、Edge 渲染进程数、"
              "对哪些 pid 发了终止信号、宿主现状与点名）；不要起 cargo、不要碰任何进程、不要改 hostgate。")


def alert_text(m: dict, why: list) -> str:
    s = m.get("swap_used_gib")
    return (f"hostgate 告警：载荷 {m.get('load1') or 0.0:.0f}、交换区已用 {s if s is not None else 0.0:.1f} GiB、"
            f"Edge 渲染进程 {m.get('edge_r', 0)}；{'；'.join(why)}")


def summary_nums(m: dict) -> str:
    s = m.get("swap_used_gib")
    return f"载荷 {m.get('load1') or 0.0:.0f}、交换区已用 {s if s is not None else 0.0:.1f} GiB、Edge 渲染进程 {m.get('edge_r', 0)}"


# ———— 处置 ————
def dispose(m: dict, pol: dict, mode: str, *, force: bool = False, only_main=None, max_batches: int = None,
            last_front_edge: float = 0.0, reasons: list = None) -> dict:
    """跑一轮处置。mode = dry-run（只算该对谁动手、写审计，不发信号）| live（真发 SIGTERM）。
    返回 {kind, note, batches, signaled, survivors, records}；每一批（或干跑的计划、没动手的原因）都已写进审计。"""
    if mode not in ("dry-run", "live"):
        raise SystemExit("hostgate: dispose 的 --mode 只认 dry-run 或 live")
    now = time.time()
    base = {"epoch": round(now, 1), "iso": dt.datetime.fromtimestamp(now).strftime("%Y-%m-%d %H:%M:%S"), "mode": mode, "force": force,
            "only_main": only_main, "reasons": reasons or [],
            "trigger": {"load1": round(m.get("load1") or 0.0, 1), "swap_used_gib": m.get("swap_used_gib"),
                        "swap_total_gib": m.get("swap_total_gib"), "edge_r": m.get("edge_r", 0),
                        "edge_cpu": round(m.get("edge_cpu") or 0.0, 1)}}
    summary = {"kind": "dispose-skipped", "note": "", "batches": 0, "signaled": 0, "survivors": 0, "records": []}

    def skip(note: str) -> dict:
        rec = dict(base, kind="dispose-skipped", note=note)
        C.record_action(rec)
        summary.update(kind="dispose-skipped", note=note, records=[rec])
        return summary

    bundle_real = os.path.realpath(C.EDGE_BUNDLE)
    if not edge_identity_ok(bundle_real):
        return skip("Edge 稳定版的包身份对不上（路径不在，或 CFBundleIdentifier 不是 com.microsoft.edgemac）")
    fm = frontmost_bundle()
    base["frontmost"] = fm or "量不到"
    if fm == C.EDGE_BUNDLE_ID:
        return skip("Edge 在最前，不动手")
    if not fm:
        return skip("最前应用量不到，不动手")
    if now - last_front_edge < pol["edge_idle_grace"]:
        return skip(f"Edge 最近 {pol['edge_idle_grace']:g} 秒里到过最前，不动手")

    limit = pol["dispose_max_batches"] if max_batches is None else max_batches
    size = max(1, int(pol["dispose_batch"]))

    def stop(note: str) -> dict:
        """一轮在这里收：还没发过批就记一条「没动手」；发过就带着已有的批次收。"""
        if summary["records"]:
            summary["note"] = note
            return summary
        return skip(note)

    for k in range(1, max(1, limit) + 1):
        st = parse_edge_ps(take_ps_args(), bundle_real)
        mains = {x["pid"] for x in st["mains"]}
        cands = edge_candidates(st, only_main)
        n_target = sum(1 for r in st["renderers"] if only_main is None or r["ppid"] == only_main)
        if not cands:
            return stop("没有可对其动手的渲染进程")
        if not force and n_target <= pol["stop_edge_renderers"]:
            return stop(f"渲染进程已到停线（{n_target} ≤ {pol['stop_edge_renderers']:g}）")
        fm = frontmost_bundle()
        if fm == C.EDGE_BUNDLE_ID or not fm:
            return stop("Edge 到了最前（或最前应用量不到），这一轮停在这里")
        batch = cands[:size if force else max(1, min(size, n_target - int(pol["stop_edge_renderers"])))]  # 不越过停线
        planned = [{"pid": r["pid"], "ppid": r["ppid"], "age_s": round(r["age_s"])} for r in batch]
        if mode == "dry-run":
            rec = dict(base, kind="dry-run", n_target=n_target, candidates_total=len(cands), planned=planned,
                       plan_batches=C.plan_count(n_target, len(cands), pol, force, max_batches), frontmost=fm)
            C.record_action(rec)
            summary.update(kind="dry-run", note="干跑：只算不发", records=[rec])
            return summary
        signaled, refused = [], []
        for r in batch:
            if verify_renderer(r["pid"], mains, bundle_real):
                try:
                    os.kill(r["pid"], signal.SIGTERM)
                    signaled.append({"pid": r["pid"], "age_s": round(r["age_s"])})
                except OSError as e:
                    refused.append({"pid": r["pid"], "err": errno.errorcode.get(e.errno, str(e.errno))})
            else:
                refused.append({"pid": r["pid"], "err": "身份复核没过"})
        time.sleep(min(5.0, float(pol["dispose_batch_interval"])))
        survivors = [x["pid"] for x in signaled if alive(x["pid"])]
        rec = dict(base, kind="dispose-batch", batch=k, n_before=n_target, candidates_total=len(cands), planned=planned,
                   signaled=signaled, refused=refused, survivors=survivors, frontmost=fm)
        C.record_action(rec)
        summary.update(kind="dispose-batch", records=summary["records"] + [rec])
        summary["batches"] += 1
        summary["signaled"] += len(signaled)
        summary["survivors"] += len(survivors)
        summary["note"] = f"第 {k} 批发完，剩 {max(0, n_target - len(signaled) + len(survivors))} 个左右"
        time.sleep(max(0.0, float(pol["dispose_batch_interval"]) - 5.0))
    summary["note"] = summary["note"] or "这一轮的批次上限到了"
    return summary


def fmt_action(a: dict) -> str:
    """审计的一行（人读）。"""
    # 样本字段两处住：处置（`dispose`）写的记录放在 `trigger` 里；监控环自己写的两种
    # （告警、处置档里没动手）是 `C._brief(m)` 摊在顶层。只认 `trigger` 时后两种印成
    # 「载荷 0 交换区 0.0 GiB 渲染进程 0（处理器 0%）」——12-05 晚实抓，方括号里的
    # 原因带着真数、前面的样本却全是零。顶层兜底。
    t = a.get("trigger") or a
    head = f"{a.get('iso', '?')} "
    sw = t.get("swap_used_gib")
    state = f"载荷 {t.get('load1', 0):.0f} 交换区 {sw if sw is not None else 0.0:.1f} GiB 渲染进程 {t.get('edge_r', 0)}（处理器 {t.get('edge_cpu', 0):.0f}%）"
    k = a.get("kind")
    if k == "alert":
        return head + f"告警 [{'；'.join(a.get('reasons') or [])}] {state}"
    if k == "dry-run":
        return head + f"处置干跑（没发信号） [{state}] 目标实例渲染进程 {a.get('n_target')} 个，本该 {a.get('plan_batches')} 批；第一批本该对 " \
            + "、".join(f"pid {x['pid']}（{_age_h(x['age_s'])}）" for x in (a.get("planned") or [])) + f"；最前应用 {a.get('frontmost')}"
    if k == "dispose-batch":
        return head + f"自动处置 第 {a.get('batch')} 批（{a.get('mode')}） [{state}] 发前 {a.get('n_before')} 个；发了终止信号 " \
            + "、".join(f"pid {x['pid']}（{_age_h(x['age_s'])}）" for x in (a.get("signaled") or [])) \
            + f"；没退 {[x for x in (a.get('survivors') or [])]}" + (f"；没发成 {a.get('refused')}" if a.get("refused") else "") \
            + f"；最前应用 {a.get('frontmost')}"
    if k == "dispose-skipped":
        return head + f"处置档但没动手 [{state}] {a.get('note')}；最前应用 {a.get('frontmost', '—')}"
    return head + json.dumps(a, ensure_ascii=False)[:300]


def fmt_actions(actions: list) -> str:
    if not actions:
        return "审计：这段时间里没有告警、没有处置。"
    return "\n".join(fmt_action(a) for a in actions)
