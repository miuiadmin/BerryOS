"""hostgate 的自检：纯逻辑夹具加几条轻量的实机腿。全件不发任何信号——处置的实发腿另由 hostgate_edge_live_test.sh
在自己的 Edge 实例上跑。用法：hostgate.py selftest [--skip-live]。"""
from __future__ import annotations

import datetime as dt
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import types

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import hostgate  # noqa: E402
import hostgate_core as C  # noqa: E402
import hostgate_edge as E  # noqa: E402


# 假采样壳的源码（自检写进自己的临时状态目录，用完随目录删——不进 tools/、不进部署件）。
# 第一个命令行实参 = hostgate 所在目录；之后就是 hostgate 自己的实参。量宿主的 sample() 换成读
# 环境变量 HOSTGATE_SELFTEST_FAKE 指的那份 JSON：缺省值是一台静机，JSON 里的键覆盖缺省值。
FAKE_SHIM = """import datetime, json, os, sys, time
sys.path.insert(0, sys.argv.pop(1))
import hostgate


def _fake(window_s=1.0, mine=None):
    with open(os.environ["HOSTGATE_SELFTEST_FAKE"], encoding="utf-8") as f:
        over = json.load(f)
    m = {"epoch": time.time(), "iso": datetime.datetime.now().strftime("%Y-%m-%d %H:%M:%S"),
         "nproc": 4, "load1": 0.5, "load5": 0.5, "load15": 0.5, "r": 1, "r_ext": 1, "r_own": 0,
         "procs": 100, "swap_total_gib": 8.0, "swap_used_gib": 0.0, "disk_free_gib": 100.0,
         "mem_free_pct": 80.0, "top": [{"name": "fakeproc", "n": 1, "cpu": 1.0, "r": 0, "top_pid": 1}],
         "chain": "", "vms": 0, "smokes": 0, "edge_r": 0, "edge_cpu": 0.0, "field": []}
    m.update(over)
    m["mine"] = mine
    m["tier"], m["tier_reasons"] = hostgate.C.tier_of(m, hostgate.C.policy())
    return m


hostgate.sample = _fake
sys.exit(hostgate.main())
"""

# 预检类腿用的静机样本（空覆盖 = 壳的缺省值）。
GOOD = {}


def run(skip_live: bool = False) -> int:
    fails = []
    passed = [0]

    def ok(cond, what):
        if cond:
            passed[0] += 1
        else:
            fails.append(what)

    def raises_exit(fn, *a, **k):
        try:
            fn(*a, **k)
        except SystemExit:
            return True
        except Exception:  # noqa: BLE001
            return False
        return False

    # ———— 解析：进程表 ————
    ps_text = "\n".join([
        "    1     0     1 123:45.67 R    7-00:00:01    100 launchd",
        "  67294     1 67294 999999:01.02 S 20:03:04 160448 /Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "  20301 67294 67294 0:41.19 R       10:24:22  204800 /Applications/Microsoft Edge.app/Contents/Frameworks/Microsoft Edge Framework.framework/Versions/156.0.4314.58/Helpers/Microsoft Edge Helper (Renderer)",
        "  20302 67294 67294 0:00.03 S        02:54:47  4096 /x/Microsoft Edge Helper (Renderer)",
        "  77490     1 77490 0:00.01 Z+         08:30       0 (zombie)",
        "  坏行",
    ])
    procs = C.parse_ps(ps_text)
    ok(len(procs) == 5, "进程表五行都要解析出来、坏行跳过")
    ok(procs[20301]["comm"].endswith("Microsoft Edge Helper (Renderer)"), "带空格与括号的命令名要整段取到")
    ok(procs[20301]["pgid"] == 67294 and procs[1]["pgid"] == 1, "进程组列")
    ok(procs[1]["cpu"] == 123 * 60 + 45.67 and abs(procs[67294]["cpu"] - (999999 * 60 + 1.02)) < 1e-6, "time 列（分钟过百不进位）")
    ok(C.parse_cpu_time("1-02:03:04.5") == 86400 + 2 * 3600 + 3 * 60 + 4.5, "time 列带天")
    ok(C.parse_age("03:14:15") == 3 * 3600 + 14 * 60 + 15 and C.parse_age("08:30") == 510 and C.parse_age("2-01:02:03") == 2 * 86400 + 3723, "etime 列三种形")
    ok(C.count_r(procs) == (2, 0) and C.count_r(procs, 67294) == (2, 1), "运行态线程：总数与本步进程组里的那份")
    ok(C.basename(procs[20301]["comm"]) == "Microsoft Edge Helper (Renderer)", "按命令名聚合取最后一段")
    ok(C.ancestor_chain(procs, 20302) == "Microsoft Edge Helper (Renderer)[20302] ← Microsoft Edge[67294] ← launchd[1] ← [0]", "祖先链")
    ok(C.ancestor_chain(procs, 1) == "launchd[1] ← [0]", "祖先是 launchd 时链到根")

    # ———— 解析：交换区与聚合 ————
    sw = C.parse_swap("total = 50176.00M  used = 49066.12M  free = 1109.88M  (encrypted)")
    ok(sw and abs(sw["used_gib"] - 47.92) < 0.01, "交换区已用换 GiB")
    ok(C.parse_swap("乱码") is None, "交换区读不懂返 None")
    first = {10: {"cpu": 5.0, "state": "R", "comm": "/a/cargo", "rss": 1, "ppid": 1},
             11: {"cpu": 2.0, "state": "S", "comm": "/a/rustc", "rss": 1, "ppid": 10}}
    second = {10: {"cpu": 6.0, "state": "R", "comm": "/a/cargo", "rss": 1, "ppid": 1},
              11: {"cpu": 2.0, "state": "R", "comm": "/a/rustc", "rss": 1, "ppid": 10},
              12: {"cpu": 0.5, "state": "S", "comm": "/b/new", "rss": 1, "ppid": 1}}
    g = C.group_cpu(first, second, 2.0)
    ok(abs(g["cargo"]["cpu"] - 50.0) < 1e-6 and g["rustc"]["r"] == 1 and abs(g["new"]["cpu"] - 25.0) < 1e-6, "两次进程表之间的处理器增量")
    ok([t["name"] for t in C.top_groups(g, 2)] == ["cargo", "new"], "前三名按处理器占用排")

    # ———— 场情 ————
    cmd_text = "\n".join([
        f"  {os.getpid()} 1 00:01 python3 /x/hostgate.py selftest",
        " 100 1 00:01 /opt/homebrew/bin/qemu-system-aarch64 -machine virt -accel tcg -kernel z.elf",
        " 101 1 00:01 /Users/u/android-sdk/emulator/qemu/blabla/qemu-system-aarch64-headless -avd legacy27",
        " 102 1 00:01 /Users/u/.berry-cloud/bin/bq-cloud up",
        " 103 1 00:01 /bin/bash tools/smoke.sh",
        " 104 1 00:01 python3 -I tools/gui8-smoke.py --image",
        " 105 1 00:01 /bin/bash tools/bcts-run.sh --dry-run",
        " 106 1 00:01 /bin/zsh -lc python3 /x/hostgate.py check",
        " 107 1 00:01 git log --oneline -- tools/smoke.sh",
        " 108 1 00:01 tail -n 5 /tmp/m64/berryos-smoke.ab12Cd",
    ])
    fd = C.field_from_ps(cmd_text, os.getpid())
    ok(fd["vms"] == 2 and fd["smokes"] == 2, "场情：虚机两只（安卓模拟器与自己的检查命令不算）、冒烟脚本两份（看日志与查历史的命令不算）")

    # ———— 裁决 ————
    lim = {"load1_max": 15.0, "r_max": 12, "swap_used_max_gib": 16.0, "mem_free_min_pct": 20.0, "disk_min_gib": 8.0}
    calm = {"load1": 6.4, "r": 9, "swap_used_gib": 7.2, "mem_free_pct": 34.0, "disk_free_gib": 59.0}
    ok(C.verdict(calm, lim) == (True, []), "静场过线")
    storm = dict(calm, load1=131.0, r=369, swap_used_gib=49.1, mem_free_pct=4.0, disk_free_gib=6.8)
    okbool, why = C.verdict(storm, lim)
    ok(not okbool and len(why) == 5, "出事那次的五项全不过线")
    ok(C.verdict(dict(calm, load1=131.0), lim)[1] == ["载荷 131.0（上限 15）"], "载荷平均数没回落时只报载荷一项")
    ok(C.verdict(dict(calm, swap_used_gib=None, mem_free_pct=None), lim) == (True, []), "量不到的项不拦")
    busy = dict(calm, r=13)
    ok(C.verdict(busy, lim)[1] == ["运行态线程 13（上限 12）"], "运行态线程过核数就拦")
    ok(C.verdict(dict(busy, r_ext=9, r_own=4, mine=123), lim)[0] is True, "给了本步的进程组：本步自己的不算")
    ok(C.verdict(dict(busy, r_ext=13, r_own=0, mine=123), lim)[1] == ["运行态线程 13（本步之外；本步自身 0）（上限 12）"], "本步之外的仍过线就拦并注明")
    ok("运行态 9（本步之外；本步自身 4）" in C.fmt_ok(dict(calm, r_ext=9, r_own=4, mine=123)), "OK 行写明本步之外多少")
    ok(C.fmt_ok(dict(calm, mem_free_pct=None)).count("未知") == 1, "量不到的空闲内存写未知")
    alim = dict(C.ANOM_DEFAULTS)
    ok(C.anomaly_verdict(calm, alim)[0] is False and C.anomaly_verdict(storm, alim) == (True, ["载荷 131", "运行态 369", "交换区 49.1 GiB", "盘余 6.8 GiB", "空闲内存 4%"]),
       "异常裁决与理由")
    ok(C.anomaly_verdict(dict(calm, load1=20.0), alim)[0] is False and C.verdict(dict(calm, load1=20.0), lim)[0] is False, "载荷二十：预检拦、监控不算异常")
    ok(C.transitions([False, True, True, False, False, True]) == [(1, "enter"), (3, "exit"), (5, "enter")] and C.transitions([True, False]) == [(0, "enter"), (1, "exit")], "沿口序列")
    fl = C.safe_flags(["/Applications/X", "--type=renderer", "--lang=zh-CN", "--user-data-dir=/tmp/p", "--headless",
                       "--remote-debugging-port=9222", "--field-trial-handle=12", "位置参数"])
    ok(fl == ["--type=renderer", "--lang", "--user-data-dir=p", "--headless", "--remote-debugging-port=9222", "--field-trial-handle"], "安全旗标：白名单连值、其余只留名")
    ok(C.flags_text([]) == "" and C.flags_text([{"pid": 1, "comm": "Microsoft Edge", "flags": []}]) == "Microsoft Edge：（无旗标）", "旗标压成一句")

    # ———— 三档策略 ————
    pol = dict(C.POLICY_DEFAULTS)
    ok((pol["yield_load1"], pol["alert_load1"], pol["dispose_load1"]) == (100.0, 200.0, 400.0), "让场 100、告警 200、处置 400")
    ok(C.swap_dispose_hit(9.0, 10.0, pol) is False and C.swap_dispose_hit(7171 / 1024, 8192 / 1024, pol) is False, "交换区占比常态（八到十成的小交换区）不触发")
    ok(C.swap_dispose_hit(49066 / 1024, 50176 / 1024, pol) is True and C.swap_dispose_hit(46.0, 48.0, pol) is True, "交换区涨到 24 GiB 以上、占比九成才触发")
    ok(C.swap_dispose_hit(20.0, 10.0, pol) is False and C.swap_dispose_hit(None, 48.0, pol) is False, "总量没到 24 GiB 或量不到都不触发")
    base = dict(calm, edge_r=30, edge_cpu=50.0, swap_total_gib=8.0)
    ok(C.tier_of(base, pol) == ("normal", []), "常态：正常档")
    ok(C.tier_of(dict(base, load1=120.0), pol)[0] == "yield", "载荷 120：让场档")
    ok(C.tier_of(dict(base, load1=250.0), pol)[0] == "alert" and C.tier_of(dict(base, edge_r=130), pol)[0] == "alert"
       and C.tier_of(dict(base, swap_used_gib=30.0), pol)[0] == "alert", "载荷 250、渲染进程 130、交换区 30 GiB：告警档")
    ok(C.tier_of(dict(base, load1=450.0), pol)[0] == "dispose" and C.tier_of(dict(base, edge_r=160), pol)[0] == "dispose"
       and C.tier_of(dict(base, swap_used_gib=46.0, swap_total_gib=48.0), pol)[0] == "dispose", "载荷 450、渲染进程 160、交换区 46/48 GiB：处置档")
    ok(C.tier_of(dict(base, load1=100.0), pol)[0] == "normal" and C.tier_of(dict(base, load1=100.5), pol)[0] == "yield", "让场线是「大于」")
    ok(C.should_act(dict(base, edge_r=160), pol)[0] is True and C.should_act(dict(base, edge_cpu=500.0), pol)[0] is True, "处置档里动手的条件：渲染进程超线，或合计吃到四个核")
    ok(C.should_act(base, pol)[0] is False and "不是它在占" in C.should_act(base, pol)[1], "处置档里 Edge 不是真凶：只告警")
    ok(C.plan_count(160, 160, pol) == 3 and C.plan_count(100, 100, pol) == 0 and C.plan_count(120, 30, pol) == 1, "批数：降到停线、每批二十")
    ok(C.plan_count(25, 25, pol, force=True) == 2 and C.plan_count(500, 500, pol) == 10 and C.plan_count(500, 500, pol, max_batches=2) == 2 and C.plan_count(160, 0, pol) == 0,
       "批数：演练模式按候选、一轮有上限、没候选是零")
    old_env = {k: os.environ.get(k) for k in ("HOSTGATE_POLICY_YIELD_LOAD1", "HOSTGATE_POLICY_DISPOSE_BATCH")}
    try:
        os.environ["HOSTGATE_POLICY_YIELD_LOAD1"] = "50"
        os.environ["HOSTGATE_POLICY_DISPOSE_BATCH"] = "5"
        p2 = C.policy()
        ok(p2["yield_load1"] == 50.0 and p2["dispose_batch"] == 5, "策略门限跟环境变量走（整数键转整数）")
        ok(C.limits(types.SimpleNamespace(load1_max=500.0, no_floor=False))["load1_max"] == 50.0, "重活入口：调用方把载荷门限调到 500 也被压到让场线之下")
        ok(C.limits(types.SimpleNamespace(load1_max=15.0, no_floor=False))["load1_max"] == 15.0, "重活入口：调用方更严的照它的")
        ok(C.limits(types.SimpleNamespace(load1_max=500.0, no_floor=True))["load1_max"] == 500.0, "对照用：--no-floor 才不压")
        ok(C.parse_policy_args(["dispose_batch=7", "alert_load1=150"]) == {"dispose_batch": "7", "alert_load1": "150"} and C.policy({"dispose_batch": "7"})["dispose_batch"] == 7,
           "--policy 名=值")
        ok(raises_exit(C.parse_policy_args, ["坏的"]) and raises_exit(C.policy, {"没有这个名": "1"}), "--policy 写坏或名字不认识一律拒")
    finally:
        for k, v in old_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v

    # ———— 认 Edge 稳定版的进程 ————
    B = "/Applications/Microsoft Edge.app"
    MAINX = B + "/Contents/MacOS/Microsoft Edge"
    H = B + "/Contents/Frameworks/Microsoft Edge Framework.framework/Versions/156.0.4314.58/Helpers/"
    RX = H + "Microsoft Edge Helper (Renderer).app/Contents/MacOS/Microsoft Edge Helper (Renderer)"  # 真机上的落法：打成 .app
    UX = H + "Microsoft Edge Helper.app/Contents/MacOS/Microsoft Edge Helper"
    edge_text = "\n".join([
        f"  77490      1    08:30 {MAINX}",
        f"  80001  77490 1-02:03:04 {RX} --type=renderer --lang=zh-CN",
        f"  80002  77490    10:24 {RX} --type=renderer --extension-process --lang=zh-CN",
        f"  80003  77490    00:30 {RX} --type=renderer --lang=zh-CN",
        f"  80004  77490    05:00 {UX} --type=gpu-process",
        f"  80005  77490    05:00 {UX} --type=utility --utility-sub-type=network.mojom.NetworkService",
        f"  80006  77490    05:00 {H}msedge_crashpad_handler --monitor-self",
        f"  81000  77490    20:00 {RX} --type=renderer --embedded=1",
        f"  82000      1    09:00 {MAINX} --headless=new --user-data-dir=/tmp/hg-edge-prof",
        f"  82001  82000    09:00 {H}Microsoft Edge Helper (Renderer) --type=renderer --lang=en-US",
        f"  82002  82000    09:00 {H}Microsoft Edge Helper (Renderer).app/Contents/MacOS/Microsoft Edge Helper --type=renderer",
        f"  90001  90000    11:00 /Applications/Microsoft Edge Canary.app/Contents/Frameworks/Microsoft Edge Framework.framework/Versions/156.0.0.0/Helpers/Microsoft Edge Helper (Renderer).app/Contents/MacOS/Microsoft Edge Helper (Renderer) --type=renderer",
        "  90002  90000    11:00 /Users/u/Library/Application Support/Microsoft Edge WebView/156.0.0.0/Helpers/Microsoft Edge Helper (Renderer) --type=renderer --webview",
        "  90003  90000    11:00 /opt/x/Microsoft Edge Helper (Renderer) --type=renderer",
        f"  90004  12345    11:00 {RX} --type=renderer",
        " 坏行 111",
    ])
    st = E.parse_edge_ps(edge_text, B)
    ok([x["pid"] for x in st["mains"]] == [77490, 82000] and st["mains"][1]["headless"] is True and st["mains"][1]["private_profile"] is True, "认主进程（含无头私有配置的那个）")
    ok(st["others"] == 3, "图形、工具与「类别写得不一致」的三种辅助进程只计数（崩溃处理件不进任何名单）")
    rids = sorted(r["pid"] for r in st["renderers"])
    ok(rids == [80001, 80002, 80003, 81000, 82001, 90004], "渲染进程：打成 .app 的与裸二进制的都认；金丝雀版、网页视图、别处的同名件都不进")
    r02 = next(r for r in st["renderers"] if r["pid"] == 80002)
    ok(r02["extension"] is True and next(r for r in st["renderers"] if r["pid"] == 81000)["embedded"] is True, "扩展与内嵌各有标记")
    ok(next(r for r in st["renderers"] if r["pid"] == 80001)["age_s"] == 86400 + 7384, "已跑时长带天")
    c_all = E.edge_candidates(st)
    ok([r["pid"] for r in c_all] == [80001, 82001], "候选：最老的先；扩展、内嵌、没满一分钟、父进程不是 Edge 主进程的都不算")
    ok([r["pid"] for r in E.edge_candidates(st, only_main=82000)] == [82001], "候选：只动指定实例名下的")
    mains = {x["pid"] for x in st["mains"]}
    ok(E.renderer_line_ok(77490, RX + " --type=renderer --lang=zh-CN", mains, B) is True, "发信号前的最后一核：正常的渲染进程放行")
    ok(E.renderer_line_ok(77490, RX + " --type=renderer --extension-process", mains, B) is False
       and E.renderer_line_ok(77490, RX + " --type=renderer --webview", mains, B) is False, "最后一核：扩展与内嵌不放行")
    ok(E.renderer_line_ok(12345, RX + " --type=renderer", mains, B) is False, "最后一核：父进程不是 Edge 主进程不放行")
    ok(E.renderer_line_ok(77490, MAINX, mains, B) is False and E.renderer_line_ok(77490, UX + " --type=gpu-process", mains, B) is False,
       "最后一核：主进程与图形进程不放行")
    ok(E.renderer_line_ok(77490, H + "Microsoft Edge Helper (Renderer).app/Contents/MacOS/Microsoft Edge Helper --type=renderer", mains, B) is False,
       "最后一核：包名与里面可执行文件的类别写得不一致不放行")
    ok(E.renderer_line_ok(77490, "/Applications/Microsoft Edge Canary.app/Contents/Frameworks/Microsoft Edge Framework.framework/Versions/1/Helpers/Microsoft Edge Helper (Renderer).app/Contents/MacOS/Microsoft Edge Helper (Renderer) --type=renderer",
                          mains, B) is False, "最后一核：别的包里的同名件不放行")

    # ———— 落盘、读回、报告、审计（临时状态目录）———
    old_state = os.environ.get("HOSTGATE_STATE")
    tmp = tempfile.mkdtemp(prefix="hostgate-selftest-")
    os.environ["HOSTGATE_STATE"] = tmp
    try:
        with open(C.log_path(), "w", encoding="utf-8") as f:
            f.write("epoch\tiso\t旧表头\n1\t2026-12-05 09:00:00\tx\n")
        base_t = 1_700_000_000.0
        seq = [(0, False, 5, 8, 7.0), (300, False, 6, 9, 7.1), (600, True, 40, 60, 9.0), (900, True, 535, 369, 49.1),
               (1200, True, 530, 360, 49.0), (1500, False, 31, 3, 8.0), (1800, False, 6, 9, 7.2)]
        prev = False
        for off, an, load1, r, swu in seq:
            mm = {"epoch": base_t + off, "iso": dt.datetime.fromtimestamp(base_t + off).strftime("%Y-%m-%d %H:%M:%S"), "nproc": 12,
                  "load1": load1, "load5": load1, "load15": load1, "r": r, "procs": 700, "swap_total_gib": 50.0, "swap_used_gib": swu,
                  "disk_free_gib": 17.0 if an else 59.0, "mem_free_pct": 4.0 if an else 34.0, "vms": 1 if an else 0, "smokes": 1 if an else 0,
                  "edge_r": 203 if an else 30, "edge_cpu": 1033.7 if an else 20.0, "tier": "dispose" if an else "normal",
                  "top": [{"name": "Microsoft Edge Helper (Renderer)" if an else "cargo", "n": 203 if an else 8, "r": 179 if an else 8,
                           "cpu": 1033.7 if an else 400.0, "top_pid": 1}],
                  "chain": "Microsoft Edge[67294] ← launchd[1]" if an else "cargo[5] ← bash[4]"}
            C.append_sample(mm, "selftest", True, an)
            if an and not prev:
                C.record_anomaly("enter", mm, ["重"])
            elif prev and not an:
                C.record_anomaly("exit", mm, [])
            prev = an
        ok(os.path.exists(C.log_path() + ".1") and open(C.log_path(), encoding="utf-8").readline().rstrip("\n") == C.HEADER, "表头变了（加过列）：旧日志整份转存，另起新表")
        rows = C.read_rows()
        ok(len(rows) == 7 and rows[0]["top1"] == "cargo" and rows[3]["swap_used_gib"] == "49.10" and rows[3]["edge_r"] == "203" and rows[3]["tier"] == "dispose", "日志写读回七采、新列在")
        ans = C.read_anomalies()
        ok([a["kind"] for a in ans] == ["enter", "exit"], "异常沿口两条")
        acts = [
            {"kind": "alert", "epoch": base_t + 1000, "iso": "x", "reasons": ["载荷 535"], "trigger": {"load1": 535, "swap_used_gib": 49.1, "edge_r": 203, "edge_cpu": 1033.7}},
            {"kind": "dispose-batch", "epoch": base_t + 1010, "iso": "12-05 03:15:00", "mode": "live", "batch": 1, "n_before": 203, "frontmost": "com.apple.loginwindow",
             "trigger": {"load1": 535, "swap_used_gib": 49.1, "edge_r": 203, "edge_cpu": 1033.7}, "signaled": [{"pid": 20301, "age_s": 40000}], "survivors": [], "refused": []},
            {"kind": "dry-run", "epoch": base_t + 1020, "iso": "12-05 03:20:00", "n_target": 180, "plan_batches": 4, "frontmost": "com.apple.loginwindow",
             "trigger": {"load1": 535, "swap_used_gib": 49.1, "edge_r": 180, "edge_cpu": 1033.7}, "planned": [{"pid": 1, "age_s": 10}]},
            {"kind": "dispose-skipped", "epoch": base_t + 1030, "iso": "12-05 03:25:00", "note": "Edge 在最前，不动手", "trigger": {"load1": 535, "swap_used_gib": 49.1, "edge_r": 203, "edge_cpu": 1033.7}},
            {"kind": "dispose-batch", "epoch": base_t + 99999, "iso": "窗外", "trigger": {}, "signaled": [{"pid": 1}, {"pid": 2}], "survivors": []},
        ]
        for a in acts:
            C.record_action(a)
        got = C.read_actions()
        ok(len(got) == 5 and got[1]["signaled"][0]["pid"] == 20301, "审计写读回")
        sm = C.actions_summary(got, base_t - 1, base_t + 1801)
        ok(sm == {"alert": 1, "dry": 1, "batches": 1, "signaled": 1, "skipped": 1, "last": got[3]}, "审计汇总：窗外的不算")
        ok(C.actions_line(sm) == "自动处置 1 批、对 1 个 Edge 渲染进程发了终止信号；处置干跑 1 次（没发信号）；告警 1 次；处置档里没动手 1 次", "审计一行")
        rep = C.build_report(rows, ans, base_t - 1, base_t + 1801, got)
        ok(rep["n"] == 7 and rep["peak_load"] == 535 and rep["peak_r"] == 369 and len(rep["segments"]) == 1 and rep["edge_max"] == 203, "报告：峰值、异常段数、Edge 渲染进程峰值")
        txt = C.fmt_report(rep)
        ok("结论：宿主异常 1 段" in txt and "点名：Microsoft Edge Helper (Renderer) 203 个" in txt and "7.0 → 49.1 → 7.2 GiB" in txt
           and "自动处置 1 批" in txt and "Edge 渲染进程最多 203 个" in txt, "报告：点名、交换区趋势、处置一行")
        rep2 = dict(rep, segments=[dict(rep["segments"][0], enter=dict(rep["segments"][0]["enter"], browser_flags=[
            {"pid": 67294, "comm": "Microsoft Edge", "flags": ["--remote-debugging-port=9222"]}]))])
        rep2["worst"] = rep2["segments"][0]
        ok("旗标 Microsoft Edge：--remote-debugging-port=9222" in C.fmt_report(rep2), "报告：点名带浏览器安全旗标")
        ok(C.fmt_report(rep, line_only=True).count("\n") == 0, "--line 只出一行")
        mid = C.build_report(rows, [], base_t + 700, base_t + 1300)
        ok(len(mid["segments"]) == 1 and mid["segments"][0]["exit"] is None and "仍在进行" in C.fmt_report(mid), "进沿记在窗前：窗里只有异常采时也点名")
        calm_rep = C.build_report(rows[:2], [], base_t - 1, base_t + 301)
        ok("宿主正常" in C.fmt_report(calm_rep) and not calm_rep["segments"] and "自动处置" not in C.fmt_report(calm_rep), "没有异常段与处置时结论是正常")
        ok(C.fmt_report({"n": 0}).startswith("宿主报告：窗内没有采样") and E.fmt_actions([]) == "审计：这段时间里没有告警、没有处置。", "空窗、空审计")
        lines = E.fmt_actions(acts[:4])
        ok("自动处置 第 1 批（live）" in lines and "pid 20301（11.1 时）" in lines and "处置干跑（没发信号）" in lines and "处置档但没动手" in lines and "告警 [载荷 535]" in lines,
           "审计的人读行")
        # 监控环写的两种记录（告警、处置档里没动手）样本字段摊在顶层（`C._brief(m)`）、不带 trigger：
        # 读的人读行时样本要取得到（12-05 晚实抓：印成「载荷 0 交换区 0.0 GiB 渲染进程 0（处理器 0%）」）。
        hot = dict(storm, epoch=base_t + 60.0, iso="2026-12-05 20:07:40", load1=23.5, swap_used_gib=23.5, swap_total_gib=25.0, edge_r=91, edge_cpu=28.0)
        warm = dict(storm, epoch=base_t + 82.0, iso="2026-12-05 20:08:02", load1=5.6, swap_used_gib=22.4, swap_total_gib=24.0, edge_r=91, edge_cpu=12.0)
        mon = [dict(C._brief(hot), kind="alert", reasons=["交换区 23.5/25.0 GiB（占 94%）"], frontmost="登录窗口"),
               dict(C._brief(warm), kind="dispose-skipped", note="Edge 渲染进程只有 91 个、合计处理器 12%",
                    reasons=["交换区 22.4/24.0 GiB（占 93%）"], frontmost="登录窗口")]
        ml = E.fmt_actions(mon)
        ok("告警 [交换区 23.5/25.0 GiB（占 94%）] 载荷 24 交换区 23.5 GiB 渲染进程 91（处理器 28%）" in ml
           and "处置档但没动手 [载荷 6 交换区 22.4 GiB 渲染进程 91（处理器 12%）]" in ml, "审计行：监控环写的记录样本取顶层（告警、处置档里没动手）")
        ok("载荷 0 交换区 0.0 GiB" not in ml and "渲染进程 0（处理器 0%）" not in ml, "审计行：样本不再印成 0")
        ok("Microsoft Edge" not in E.alert_text(dict(storm, edge_r=203), ["载荷 535（处置线 400）"]) and "Edge 渲染进程 203" in E.alert_text(dict(storm, edge_r=203), []),
           "告警文字里只有数字与固定词，不带进程名")
        ok(C.parse_when("08:48", dt.datetime(2026, 12, 5, 9, 0)) == dt.datetime(2026, 12, 5, 8, 48)
           and C.parse_when("12-04 23:10", dt.datetime(2026, 12, 5, 9, 0)) == dt.datetime(2026, 12, 4, 23, 10)
           and C.parse_when("23:50", dt.datetime(2026, 12, 5, 0, 10)) == dt.datetime(2026, 12, 4, 23, 50), "时刻三种写法")
        ok(C.parse_when("2026-12-04T23:10:30", now=dt.datetime(2026, 12, 5, 9, 0)) == dt.datetime(2026, 12, 4, 23, 10, 30)
           and C.parse_when("1700000000") == dt.datetime.fromtimestamp(1700000000), "时刻 ISO 带秒与 unix 秒")
        now0 = dt.datetime(2026, 12, 5, 9, 0)
        ok(C.parse_when("60m", now0) == now0 - dt.timedelta(minutes=60) and C.parse_when("2h", now0) == now0 - dt.timedelta(hours=2)
           and C.parse_when("90s", now0) == now0 - dt.timedelta(seconds=90) and C.parse_when("1d", now0) == now0 - dt.timedelta(days=1),
           "时刻的相对时长写法（60m、2h、90s、1d＝距今；--since 60m 就是它）")
        bad = 0
        for junk in ("前天", "25:00", "13-01 00:00", "2026-13-01 00:00", "60x", "m"):
            bad += 1 if raises_exit(C.parse_when, junk, dt.datetime(2026, 12, 5, 9, 0)) else 0
        ok(bad == 6 and C.state_dir() == tmp, "看不懂或不成时刻的输入一律拒；状态目录跟着环境变量走")
    finally:
        if old_state is None:
            os.environ.pop("HOSTGATE_STATE", None)
        else:
            os.environ["HOSTGATE_STATE"] = old_state
        shutil.rmtree(tmp, ignore_errors=True)

    # ———— launchd 用户件的内容（纯函数；自检不真装）————
    doc = hostgate.launchd_doc([sys.executable, hostgate.ME, "watch", "--dispose", "live"], "/tmp/hg-state", "/tmp/hg-state/watch.out")
    ok(doc["Label"] == hostgate._label() and hostgate.DEFAULT_LABEL == "com.berryos.hostgate" and doc["RunAtLoad"] is True
       and doc["KeepAlive"] == {"SuccessfulExit": False},
       "launchd 件：登录即起；只在异常退出（非零）时重起——stop 的正常退出不会被拉起来")
    ok(doc["ProgramArguments"][1:] == [hostgate.ME, "watch", "--dispose", "live"], "launchd 件：跑的就是本件的 watch")
    ok(doc["EnvironmentVariables"]["PATH"].split(":")[:4] == ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]
       and os.path.dirname(shutil.which("hapi") or "/opt/homebrew/bin/hapi") in doc["EnvironmentVariables"]["PATH"].split(":")
       and doc["EnvironmentVariables"]["HOSTGATE_STATE"] == "/tmp/hg-state", "launchd 件：PATH 带 /usr/bin 与 hapi 所在目录、状态目录钉死")
    ok(doc["ThrottleInterval"] == 30 and doc["StandardOutPath"] == doc["StandardErrorPath"] == "/tmp/hg-state/watch.out", "launchd 件：重起节流 30 秒、输出落 state/watch.out")

    # ———— 「未上报」的记号（launchd 起的那份没有 hub 令牌，送不到会话时留下）————
    tmp2 = tempfile.mkdtemp(prefix="hostgate-selftest-wake-")
    old2 = os.environ.get("HOSTGATE_STATE")
    os.environ["HOSTGATE_STATE"] = tmp2
    try:
        ok(C.wake_missed() == (None, "") and hostgate._pending_note() == "", "未上报：没有记号时是空")
        C.mark_wake_missed(1_700_000_000.0, "hostgate 告警：载荷\t300")
        ok(C.wake_missed() == (1_700_000_000.0, "hostgate 告警：载荷 300") and "未上报" in hostgate._pending_note()
           and "向主人报一句后 hostgate.py ack" in hostgate._pending_note(), "未上报：记了就有，wait 等入口的输出末尾会带它（制表换成空格）")
        C.mark_wake_missed(1_700_000_000.0, "x")
        C.clear_wake_missed()
        ok(C.wake_missed() == (None, "") and hostgate._pending_note() == "", "未上报：销掉就没有")
        base_t = 1_700_000_000.0
        ok(C.read_notified() == (None, "", 0.0) and C.should_wake(base_t, C.read_notified(), base_t + 5), "已叫醒的戳：没有戳时该自己叫")
        C.write_notified(base_t, "session-a", base_t + 10)
        ok(C.read_notified() == (base_t, "session-a", base_t + 10), "已叫醒的戳：写读回")
        ok(C.should_wake(base_t, C.read_notified(), base_t + 20) is False, "已叫醒的戳：同一笔记号在冷却期内，别的传令兵叫醒过，自己不重复叫")
        ok(C.should_wake(base_t, C.read_notified(), base_t + 10 + C.WAKE_COOL + 1) is True, "已叫醒的戳：过了冷却期还没人销记号，自己接手")
        ok(C.should_wake(base_t + 30, C.read_notified(), base_t + 20) is True, "已叫醒的戳：新的一笔记号不受旧戳影响")
    finally:
        if old2 is None:
            os.environ.pop("HOSTGATE_STATE", None)
        else:
            os.environ["HOSTGATE_STATE"] = old2
        shutil.rmtree(tmp2, ignore_errors=True)

    # ———— 实机腿（不发任何信号）————
    if not skip_live:
        me = [sys.executable, hostgate.ME]
        # 自检用另一个 launchd 标签：start 在装了 launchd 件的机器上会走 launchd，不能让它碰真的那一件
        env = dict(os.environ, HOSTGATE_STATE=os.path.join(tempfile.gettempdir(), f"hostgate-selftest-{os.getpid()}"),
                   HOSTGATE_LABEL="com.berryos.hostgate.selftest")
        # 预检类腿（wait、guard）一律走假采样壳：这两条命令的门限分两层——环境门限（载荷、运行态、
        # 交换区、空闲内存、盘余五项预检）与测试门限（调用方给的）。原先它们吃真宿主：宿主一忙
        # （2026-12-05 轻道第 18 步实抓：交换区已用 16.8 GiB 过了 16 的线）预检就先把命令挡了，
        # 「跑着时连着两采不过线让场」的负腿实得起跑前不过线的退出码 1，连带下一条也红；正腿则
        # 只好放宽成「0、1、7 都算过」，忙时等于空测。走壳之后预检只见假样本，判的全是测试门限。
        # 重活槽位目录同样私有（2026-12-10）：wait / guard 带命令时要过**真**的重活槽位信号量
        # （BERRYOS_E_RUN / BERRYOS_HEAVY_SLOTS 在席时）；调用方环境带着它、而两个槽都被占时，
        # 「wait 带命令（假采样）」这一腿让场退出 75——12-08 21:47、22:17 两班 test-host 就红在这一条。
        # 假采样壳既然不量真宿主，也不该抢真槽位。
        env["BERRYOS_HEAVY_SLOT_DIR"] = os.path.join(env["HOSTGATE_STATE"], "heavy-slots")
        os.makedirs(env["HOSTGATE_STATE"], exist_ok=True)  # 状态目录要到第一采才由 ensure_state 建；壳要先落在这里
        fake_py = os.path.join(env["HOSTGATE_STATE"], "fake_hostgate.py")
        fake_json = os.path.join(env["HOSTGATE_STATE"], "fake.json")
        with open(fake_py, "w", encoding="utf-8") as f:
            f.write(FAKE_SHIM)
        fenv = dict(env, HOSTGATE_SELFTEST_FAKE=fake_json)
        me_fake = [sys.executable, fake_py, os.path.dirname(hostgate.ME)]

        def put(over: dict) -> None:
            with open(fake_json, "w", encoding="utf-8") as f:
                json.dump(over, f)

        try:
            r = subprocess.run(me + ["check", "--load1-max", "0.0001"], capture_output=True, text=True, timeout=300, env=env)
            ok(r.returncode == 1 and r.stdout.startswith("hostgate: WAIT 载荷"), "负腿：载荷门限收到零，check 退出码 1 并报载荷")
            t0 = time.monotonic()
            r = subprocess.run(me + ["wait", "--max", "3", "--interval", "1", "--r-max", "0", "--confirm", "0"], capture_output=True, text=True, timeout=360, env=env)
            ok(r.returncode == 75 and "让场不硬跑" in r.stdout and time.monotonic() - t0 < 240, "负腿：wait 到帽退出码 75（TEMPFAIL/让场，火车判 DEFER 不归咎票）")
            env2 = dict(env, HOSTGATE_POLICY_YIELD_LOAD1="0.000001")
            r = subprocess.run(me + ["check", "--load1-max", "500"], capture_output=True, text=True, timeout=300, env=env2)
            ok(r.returncode == 1 and "（上限 1e-06）" in r.stdout and "档位：yield" in r.stdout, "重活入口：调用方给 500，实际被压到策略让场线之下")
            put(GOOD)
            # 载荷容错重试（2026-12-09 两咬复盘：12:09/20:55 班红均此腿——
            # 重载荷下子进程调度抖动首试翻；假采样语义稳定，两试同败才计败
            # ——不掩盖真红）。
            _fl_r = None
            for _attempt in range(2):
                _fl_r = subprocess.run(me_fake + ["wait", "--max", "30", "--interval", "1", "--confirm", "0", "--", "/bin/sh", "-c", "exit 7"],
                               capture_output=True, text=True, timeout=120, env=fenv)
                if _fl_r.returncode == 7 and _fl_r.stdout.startswith("hostgate: OK"):
                    break
            r = _fl_r
            ok(r.returncode == 7 and r.stdout.startswith("hostgate: OK"), "wait 带命令：过线才执行并透传退出码（假采样）")
            r = subprocess.run(me + ["check"], capture_output=True, text=True, timeout=300, env=env)
            ok(r.returncode in (0, 1) and r.stdout.startswith(("hostgate: OK", "hostgate: WAIT")) and os.path.exists(os.path.join(env["HOSTGATE_STATE"], "hostgate.log")),
               "实机 check 出一行 OK 或 WAIT，那一采进了日志")
            r = subprocess.run(me + ["guard", "--max", "2", "--interval", "1", "--load1-max", "0.000001", "--", "/bin/sh", "-c",
                                     f"echo x > '{env['HOSTGATE_STATE']}/started'"], capture_output=True, text=True, timeout=360, env=env)
            ok(r.returncode == 1 and "这一步没起" in r.stdout and not os.path.exists(os.path.join(env["HOSTGATE_STATE"], "started")), "守一步负腿：起跑前不过线，命令没起、退出码 1")
            put(dict(GOOD, swap_used_gib=30.0))
            r = subprocess.run(me_fake + ["guard", "--max", "5", "--interval", "1", "--confirm", "0", "--swap-used-max-gib", "16",
                                         "--label", "试", "--", "/bin/sh", "-c", f"echo x > '{env['HOSTGATE_STATE']}/started-swap'"],
                               capture_output=True, text=True, timeout=120, env=fenv)
            ok(r.returncode == 1 and "交换区已用 30.0 GiB（上限 16）" in r.stdout and "这一步没起" in r.stdout
               and not os.path.exists(os.path.join(env["HOSTGATE_STATE"], "started-swap")),
               "守一步负腿：交换区过了预检线，命令没起、退出码 1（假采样——真宿主忙不忙都判得准）")
            step_pid = None
            try:
                # 预检见静机；这一步一起来就把假样本换成「载荷 50」——过了调用方给的中途上限 5、没过
                # 策略让场线 100，所以要连着两采才让（让场线一采就让的那一支另有纯逻辑面钉）。
                # 这一步 20 秒后自己退：让场逻辑坏了的时候守卫等到这一步收尾才回，自检这一腿到帽
                # （60 秒）记一条红——不让整趟炸在超时异常上，守卫被杀时这一步也不留尾巴。
                put(GOOD)
                busy = json.dumps(dict(GOOD, load1=50.0))
                leg = "守一步负腿：跑着时连着两采不过线，退出码 75 让场"
                try:
                    r = subprocess.run(me_fake + ["guard", "--max", "30", "--confirm", "0", "--strikes", "2", "--interval", "1",
                                                 "--guard-load1-max", "5", "--label", "试", "--", "/bin/sh", "-c",
                                                 f"printf '%s' '{busy}' > '{fake_json}'; exec >/dev/null 2>&1; sleep 20"],
                                       capture_output=True, text=True, timeout=60, env=fenv)
                except subprocess.TimeoutExpired:
                    ok(False, leg + "（到帽守卫还没让场）")
                    r = None
                if r is not None:
                    ok(r.returncode == 75 and "让场（退出码 75）" in r.stdout and "连着 2 采不过线" in r.stdout and "这一步还在跑" in r.stdout,
                       leg + ("" if r.returncode == 75 else f"（实得 {r.returncode}：{r.stdout[-160:]}）"))
                try:
                    with open(os.path.join(env["HOSTGATE_STATE"], "yield.log")) as f:
                        step_pid = json.loads(f.read().splitlines()[-1])["pid"]
                except (OSError, ValueError, IndexError, KeyError):
                    step_pid = None
                alive = False
                if step_pid:
                    try:
                        os.kill(step_pid, 0)
                        alive = True
                    except OSError:
                        alive = False
                ok(alive, "守一步负腿：让场后这一步还在跑（守卫没停它）")
            finally:
                if step_pid:
                    try:
                        os.killpg(step_pid, 15)  # 自检自己起的那一步，收摊
                    except OSError:
                        pass
                    for _ in range(40):
                        try:
                            os.kill(step_pid, 0)
                            time.sleep(0.25)
                        except OSError:
                            break
            put(GOOD)
            r = subprocess.run(me_fake + ["guard", "--max", "30", "--interval", "1", "--confirm", "0", "--", "/bin/sh", "-c", "exit 7"],
                               capture_output=True, text=True, timeout=120, env=fenv)
            ok(r.returncode == 7 and "这一步收 rc=7" in r.stderr, "守一步正腿：过线时命令的退出码透传（假采样）")
            r = subprocess.run(me + ["watch", "--once"], capture_output=True, text=True, timeout=300, env=env)
            ok(r.returncode == 0 and ("normal" in r.stdout or "yield" in r.stdout or "alert" in r.stdout or "dispose" in r.stdout), "watch --once 采一次就退")
            r = subprocess.run(me + ["report", "--line"], capture_output=True, text=True, timeout=120, env=env)
            ok(r.returncode in (0, 1) and (r.stdout.startswith("宿主正常") or r.stdout.startswith("宿主异常")), "report --line 出结论一行")
            r = subprocess.run(me + ["policy"], capture_output=True, text=True, timeout=120, env=env)
            ok(r.returncode == 0 and "让场：一分钟载荷 > 100" in r.stdout and "处置：载荷 > 400" in r.stdout and "监控：不在跑" in r.stdout, "policy 印三档门限")
            r = subprocess.run(me + ["edge"], capture_output=True, text=True, timeout=240, env=env)
            ok(r.returncode in (0, 1) and "Edge 稳定版包身份" in r.stdout and "最前应用" in r.stdout, "edge 只读一眼")
            r = subprocess.run(me + ["install", "--help"], capture_output=True, text=True, timeout=60, env=env)
            ok(r.returncode == 0 and "--dispose" in r.stdout and "--session" in r.stdout, "install 的帮助在（自检不真装）")
            r = subprocess.run(me + ["uninstall", "--help"], capture_output=True, text=True, timeout=60, env=env)
            ok(r.returncode == 0, "uninstall 的帮助在（自检不真卸）")
            r = subprocess.run(me + ["ack"], capture_output=True, text=True, timeout=60, env=env)
            ok(r.returncode == 0 and "记号已销" in r.stdout, "ack 销记号")
            r = subprocess.run(me + ["actions", "--since", "60m"], capture_output=True, text=True, timeout=120, env=env)
            ok(r.returncode == 0 and "审计 窗" in r.stdout, "actions --since 60m 认相对时长（82 与 ee 实抓：说明里写的 60m 原先不认）")
            r = subprocess.run(me + ["report", "--since", "30m", "--line"], capture_output=True, text=True, timeout=120, env=env)
            ok(r.returncode in (0, 1) and ("宿主正常" in r.stdout or "宿主异常" in r.stdout or "没有采样" in r.stdout), "report --since 30m 认相对时长")
            env_nt = {k: v for k, v in env.items() if k not in hostgate.HUB_TOKEN_KEYS}
            r = subprocess.run(me + ["arm", "--session", "x"], capture_output=True, text=True, timeout=60, env=env_nt)
            ok(r.returncode == 1 and "没有 hub 令牌" in r.stdout, "传令兵：没有令牌的环境里起不来（launchd 起的那种）")
            if hostgate._hub_tokens_present():
                env_s = dict(env, HAPI_SESSION_ID="selftest-nobody")
                try:
                    env_no_id = {k: v for k, v in env.items() if k != "HAPI_SESSION_ID"}
                    r = subprocess.run(me + ["arm"], capture_output=True, text=True, timeout=60, env=env_no_id)
                    ok(r.returncode == 1 and "没有会话号" in r.stdout + r.stderr, "传令兵：环境里没有会话号、也没给 --session，不起（不知道该叫醒谁）")
                    r = subprocess.run(me + ["arm", "--session", "somebody-else"], capture_output=True, text=True, timeout=60, env=env_s)
                    ok(r.returncode == 1 and "令牌是哪个会话的就叫醒哪个会话" in r.stdout + r.stderr, "传令兵：令牌属于本会话，不给别的会话叫（--session 对不上就拒）")
                    r = subprocess.run(me + ["arm"], capture_output=True, text=True, timeout=120, env=env_s)
                    ok(r.returncode == 0 and "传令兵已起" in r.stdout and "selftest-nobody" in r.stdout, "传令兵：带令牌的会话里起得来，叫醒的是本会话")
                    r = subprocess.run(me + ["status"], capture_output=True, text=True, timeout=60, env=env_s)
                    ok("传令兵：在跑（pid " in r.stdout and "叫醒 selftest-nobody" in r.stdout, "status：看得到本会话的传令兵在跑")
                    r = subprocess.run(me + ["disarm"], capture_output=True, text=True, timeout=60, env=dict(env, HAPI_SESSION_ID="another-session"))
                    ok(r.returncode == 0 and "不在跑" in r.stdout, "disarm：别的会话停不到这一份")
                    r = subprocess.run(me + ["disarm"], capture_output=True, text=True, timeout=60, env=env_s)
                    ok(r.returncode == 0 and "传令兵已停（会话 selftest-nobody" in r.stdout, "disarm：本会话停得掉自己那一份")
                finally:
                    subprocess.run(me + ["disarm", "--all"], capture_output=True, text=True, timeout=60, env=env)
            else:
                print("（这个环境里没有 hub 令牌，传令兵的起停腿跳过）")
            if hostgate._inside_git_worktree():
                r = subprocess.run(me + ["install", "--dispose", "off", "--session", ""], capture_output=True, text=True, timeout=60, env=env)
                ok(r.returncode == 2 and "仓里的件是源" in r.stdout, "install：从仓里跑的被拒——仓里的是源，先 deploy 再从部署目录装")
            dep = tempfile.mkdtemp(prefix="hostgate-selftest-deploy-")
            try:
                r = subprocess.run(me + ["deploy", "--to", dep], capture_output=True, text=True, timeout=60, env=env)
                same = all(open(os.path.join(os.path.dirname(hostgate.ME), n), "rb").read() == open(os.path.join(dep, n), "rb").read() for n in hostgate.SOURCE_FILES)
                ok(r.returncode == 0 and same and os.path.isfile(os.path.join(dep, "README.md")), "deploy：逐件换入部署目录、与仓里逐字节一致、说明件换名 README")
            finally:
                shutil.rmtree(dep, ignore_errors=True)
            flag = "--self" + "test"  # 仓里的自检守卫按这个字面量认「声明了自检的件」；本件不单独接线（入口在 hostgate.py），字面量不整份出现在这里
            r = subprocess.run(me + [flag, "--skip-live"], capture_output=True, text=True, timeout=300, env=env)
            ok(r.returncode == 0 and "hostgate 自检：" in r.stdout, "接线形（仓里的自检守卫认的那个旗标）跑得通")
            r = subprocess.run(me + ["dispose", "--mode", "dry-run", "--force", "--only-edge-pid", "999999"], capture_output=True, text=True, timeout=300, env=env)
            ok(r.returncode == 0 and "没动手" in r.stdout, "处置演练：指定不存在的实例，没动手、退出码 0")
            r = subprocess.run(me + ["dispose", "--mode", "dry-run"], capture_output=True, text=True, timeout=300, env=env)
            ok(r.returncode == 0 and ("不在处置档" in r.stdout or "不动手" in r.stdout or "干跑" in r.stdout), "处置演练：不强制时照三档策略裁")
            r = subprocess.run(me + ["dispose", "--mode", "live", "--force"], capture_output=True, text=True, timeout=300, env=env)
            ok(r.returncode == 2 and "only-edge-pid" in r.stdout + r.stderr, "联锁：实发加强制必须点名实例，否则拒")
            env["HOSTGATE_SELFTEST_NO_LAUNCHD"] = "1"  # 守护腿与机器级 launchd 解耦（hermetic）
            env["HAPI_SESSION_ID"] = "hostgate-selftest-fake"  # 会话号自钉假值——不依赖调用方环境（同病根）
            r = subprocess.run(me + ["actions", "--line"], capture_output=True, text=True, timeout=120, env=env)
            ok(r.returncode == 0 and r.stdout.startswith(("审计", "告警", "处置", "自动处置")) and "没动手" in r.stdout, "actions --line 出一行（前面那条没动手的记录在窗里）")
            try:
                r = subprocess.run(me + ["start", "--dispose", "off", "--session", "", "--interval", "600"], capture_output=True, text=True, timeout=180, env=env)
                ok(r.returncode == 0 and "监控已起" in r.stdout, "start：监控放到后台起起来")
                r2 = subprocess.run(me + ["start", "--dispose", "off"], capture_output=True, text=True, timeout=180, env=env)
                ok(r2.returncode == 0 and "不重复起" in r2.stdout, "start：第二份不重复起")
                r = subprocess.run(me + ["status"], capture_output=True, text=True, timeout=60, env=env)
                ok("监控：在跑（pid " in r.stdout and "处置 off" in r.stdout, "status：看得到监控在跑与处置模式")
                r = subprocess.run(me + ["stop"], capture_output=True, text=True, timeout=120, env=env)
                ok(r.returncode == 0 and "监控已停" in r.stdout, "stop：只停自己的监控")
                r = subprocess.run(me + ["status"], capture_output=True, text=True, timeout=60, env=env)
                ok("监控：不在跑" in r.stdout, "status：停后不在跑")
            finally:
                subprocess.run(me + ["stop"], capture_output=True, text=True, timeout=120, env=env)
        finally:
            shutil.rmtree(env["HOSTGATE_STATE"], ignore_errors=True)

    print(f"hostgate 自检：{passed[0]} 过 {len(fails)} 败")
    for f in fails:
        print("  红：" + f)
    return 1 if fails else 0
