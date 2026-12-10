#!/usr/bin/env python3
"""qemu-field-sentry.py —— QEMU 场情报告（pid/父链/sock 归属对账，只读；punch P1·qemu-field-sentry）。

本机常有多会话多车道同时在跑 QEMU（各 lane 克隆、berry-live 长跑、smoke）。动手前
先看场：谁在跑、是谁拉起的、socket 与 hostfwd 端口归谁——免得误杀别人的 VM，或把
别人的端口占用当成自己的红。本件只读：只用 ps 与 lsof，不发信号、不删文件、不连
socket。报告是 advisory：对账不平只列出来，不下判决。

  python3 tools/qemu-field-sentry.py                 # 表格出全场
  python3 tools/qemu-field-sentry.py --json          # 同一份报告的 JSON 形
  python3 tools/qemu-field-sentry.py --dir <目录>    # 加扫该目录的 *.sock（查前任遗留）
  python3 tools/qemu-field-sentry.py --selftest

对账四态（sock 与端口各一套）：
  ok        声明它的 QEMU 正持有它
  dead      在跑的 QEMU 命令行声明了它，却没人持有（还没起到、或已断）
  orphan    盘上有这个 sock 文件，没有任何进程持有（前任留下的）
  foreign   有人持有，但持有者不是声明它的那个 QEMU（别的进程占着同一文件/端口）
退出：0 = 报告已出（含对账不平时）；1 = 用法错或现场读不出；--selftest 0/1。"""
from __future__ import annotations

import json
import shlex
import subprocess
import sys
from pathlib import Path

USAGE = "用法：qemu-field-sentry.py [--json] [--dir <目录>]… | --selftest"
MAX_CHAIN = 8
VALUE_OPTS = {"-m": "mem", "-smp": "smp", "-kernel": "kernel"}
SOCK_OPTS = ("-chardev", "-serial", "-qmp", "-monitor", "-netdev", "-device")


def sh(cmd: list[str]) -> str:
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=60)
    # lsof 对个别 pid 读不到 fd 时回 1 但 stdout 仍有全场——有产出即采信。
    if r.returncode != 0 and not r.stdout.strip():
        raise RuntimeError(f"{' '.join(cmd)} rc={r.returncode}: {r.stderr.strip()[:160]}")
    return r.stdout


def parse_qemu_argv(args: str) -> dict:
    """从一条 qemu-system 命令行抽出归属面字段。引号解析不了就按空白切——不猜。"""
    try:
        tok = shlex.split(args)
    except ValueError:
        tok = args.split()
    vm = {"mem": "", "smp": "", "kernel": "", "socks": [], "ports": [], "serial_files": []}
    ports: set[int] = set()
    i = 0
    while i < len(tok):
        t = tok[i]
        nxt = tok[i + 1] if i + 1 < len(tok) else ""
        if t in VALUE_OPTS and nxt:
            vm[VALUE_OPTS[t]] = nxt
        elif t in SOCK_OPTS and nxt:
            for part in nxt.split(","):
                if part.startswith("path="):
                    vm["socks"].append(part[5:])
                elif part.startswith("unix:"):
                    vm["socks"].append(part[5:])
                elif part.startswith("hostfwd="):
                    host_side = part[len("hostfwd="):].split("-")[0]  # tcp::18081
                    port = host_side.rsplit(":", 1)[-1]
                    if port.isdigit():
                        ports.add(int(port))
            if t == "-serial" and nxt.startswith("file:"):
                vm["serial_files"].append(nxt[5:])
        i += 1
    vm["ports"] = sorted(ports)
    vm["socks"] = sorted(set(vm["socks"]))
    return vm


def scan_ps(text: str) -> dict:
    """`ps -axo pid=,ppid=,args=` 输出 → {pid: {"ppid": int, "args": str}}。"""
    procs = {}
    for line in text.splitlines():
        parts = line.strip().split(None, 2)
        if len(parts) == 3 and parts[0].isdigit() and parts[1].isdigit():
            procs[int(parts[0])] = {"ppid": int(parts[1]), "args": parts[2]}
    return procs


def chain(pid: int, procs: dict) -> list:
    """父链（不含自身，自父向上），到根或走满 MAX_CHAIN 为止；环与断链都停——不转圈。"""
    out, seen, cur = [], {pid}, pid
    while len(out) < MAX_CHAIN:
        p = procs.get(cur, {}).get("ppid")
        if p is None or p <= 1 or p in seen or p not in procs:
            break
        seen.add(p)
        head = procs[p]["args"].split()[0] if procs[p]["args"] else "?"
        out.append(f"{p}:{Path(head).name}")
        cur = p
    return out


def parse_fds(text: str) -> list[tuple[int, list[str]]]:
    """lsof -F pn 输出 → [(pid, [name, …])]。"""
    out: list[tuple[int, list[str]]] = []
    pid, names = None, []
    for line in text.splitlines():
        if line.startswith("p"):
            if pid is not None:
                out.append((pid, names))
            try:
                pid = int(line[1:])
            except ValueError:
                pid = None
            names = []
        elif line.startswith("n") and pid is not None:
            names.append(line[1:])
    if pid is not None:
        out.append((pid, names))
    return out


def reconcile(declared: dict, holders: dict, on_disk: set = set()) -> list:
    """对账：declared = {键: [声明它的 pid]}，holders = {键: [持有它的 pid]}，on_disk = 盘上 sock。

    只看声明的与盘上的键——全场别的进程手里的 socket 和端口不是 QEMU 场情，不入表。"""
    rows = []
    for key in sorted(set(declared) | on_disk, key=str):
        decl, hold = sorted(declared.get(key, [])), sorted(set(holders.get(key, [])))
        if decl and not hold:
            state = "dead"
        elif not decl and not hold:
            state = "orphan"
        elif [h for h in hold if h not in decl]:
            state = "foreign"
        else:
            state = "ok"
        rows.append({"key": key, "declared_by": decl, "held_by": hold, "state": state})
    return rows


def collect(procs: dict, unix_fds: str, tcp_fds: str, cwd_of, on_disk: set = set()) -> dict:
    """procs、两份 lsof -F pn 输出、cwd 探针（pid → 路径）、盘上 sock 集合 → 场情。"""
    vms = {}
    for pid, p in procs.items():
        head = p["args"].split()[0] if p["args"] else ""
        if Path(head).name.startswith("qemu-system"):
            vms[pid] = {**parse_qemu_argv(p["args"]), "ppid": p["ppid"], "chain": chain(pid, procs)}
    sock_holders: dict = {}
    for pid, names in parse_fds(unix_fds):
        for n in names:
            if n.startswith("/") and n.endswith(".sock"):
                sock_holders.setdefault(n, []).append(pid)
    port_holders: dict = {}
    for pid, names in parse_fds(tcp_fds):
        for n in names:
            port = n.rsplit(":", 1)[-1]
            if port.isdigit():
                port_holders.setdefault(int(port), []).append(pid)
    declared_socks: dict = {}
    declared_ports: dict = {}
    for pid, vm in vms.items():
        vm["cwd"] = cwd_of(pid)
        for s in vm["socks"]:
            declared_socks.setdefault(s, []).append(pid)
        for port in vm["ports"]:
            declared_ports.setdefault(port, []).append(pid)
    return {
        "vms": {pid: vm for pid, vm in sorted(vms.items())},
        "socks": reconcile(declared_socks, sock_holders, on_disk),
        "ports": reconcile(declared_ports, port_holders),
    }


def render(field: dict) -> str:
    sock_state = {x["key"]: x["state"] for x in field["socks"]}
    port_state = {x["key"]: x["state"] for x in field["ports"]}
    lines = []
    for pid, vm in field["vms"].items():
        lines.append(f"QEMU pid={pid} ppid={vm['ppid']} mem={vm['mem'] or '-'} smp={vm['smp'] or '-'} "
                     f"cwd={vm['cwd'] or '-'}")
        lines.append(f"  链: {' ← '.join(vm['chain']) or '(无父链可溯)'}")
        for s in vm["socks"]:
            lines.append(f"  sock: {s} [{sock_state[s]}]")
        for port in vm["ports"]:
            lines.append(f"  hostfwd: {port} [{port_state[port]}]")
    if not field["vms"]:
        lines.append("场内无 QEMU。")
    bad = [x for x in field["socks"] + field["ports"] if x["state"] != "ok"]
    lines.append(f"对账: sock {len(field['socks'])} 项 / 端口 {len(field['ports'])} 项 / 不平 {len(bad)} 项")
    for x in bad:
        lines.append(f"  [{x['state']}] {x['key']} 声明={x['declared_by']} 持有={x['held_by']}")
    lines.append("（只读报告：未发信号、未删文件、未连 socket）")
    return "\n".join(lines)


def selftest() -> int:
    ok = True

    def check(name: str, cond: bool) -> None:
        nonlocal ok
        ok = ok and cond
        print(f"qemu-field-sentry 自检: {'腿绿' if cond else 'FAIL'} {name}")

    vm1 = ("/opt/homebrew/bin/qemu-system-aarch64 -machine virt -m 256M -smp 2 -kernel /tmp/k/kernel.elf "
           "-chardev socket,id=ser0,path=/tmp/berry-live/run/a/ser.sock,server=on,wait=off "
           "-serial chardev:ser0 -qmp unix:/tmp/berry-live/run/a/qmp.sock,server=on,wait=off "
           "-netdev user,id=n0,hostfwd=tcp::18081-:18081,hostfwd=tcp:127.0.0.1:18082-:18082 "
           "-device virtio-net-pci,netdev=n0")
    p = parse_qemu_argv(vm1)
    check("命令行解析（mem/smp/kernel/两 sock/两 hostfwd 端口）",
          p["mem"] == "256M" and p["smp"] == "2" and p["kernel"].endswith("kernel.elf")
          and p["socks"] == ["/tmp/berry-live/run/a/qmp.sock", "/tmp/berry-live/run/a/ser.sock"]
          and p["ports"] == [18081, 18082])
    ps_text = (f"  37115 37114 {vm1}\n"
               "  37114 37000 bash -c RUN=a; qemu-system-aarch64 …\n"
               "  37000 36900 python3 /x/tools/run.py\n"
               "  36900     1 /opt/homebrew/bin/tmux -L x\n"
               "  73061 73060 /opt/homebrew/bin/qemu-system-aarch64 -m 128M\n"
               "  90583 73061 bash -c RUN=cat; sleep 5\n"
               "    501     1 loginwindow\n")
    procs = scan_ps(ps_text)
    check("父链（自父向上到根；父不在表、pid 1、环与断链都停）",
          chain(37115, procs) == ["37114:bash", "37000:python3", "36900:tmux"]
          and chain(73061, procs) == [] and chain(1, procs) == [] and chain(999, procs) == [])
    loop = {1: {"ppid": 1, "args": "a"}, 2: {"ppid": 3, "args": "b"}, 3: {"ppid": 2, "args": "c"}}
    check("父链遇环不转圈", chain(2, loop) == ["3:c"])
    unix_fds = ("p37115\nn/tmp/berry-live/run/a/ser.sock\nn/tmp/berry-live/run/a/qmp.sock\n"
                "p555\nn/tmp/berry-live/run/a/ser.sock\nn/tmp/other/x.sock\nn->0x1234\n")
    tcp_fds = "p37115\nn*:18081\nn127.0.0.1:18082\np666\nn*:18082\np666\nn*:18099\n"
    on_disk = {"/tmp/berry-live/run/a/ser.sock", "/tmp/berry-live/run/a/old.sock"}
    field = collect(procs, unix_fds, tcp_fds, lambda pid: "/Users/x/berry-live", on_disk)
    st = {(k, x["key"]): x["state"] for k in ("socks", "ports") for x in field[k]}
    check("对账四态齐（ok / dead / orphan / foreign）",
          st[("socks", "/tmp/berry-live/run/a/qmp.sock")] == "ok"
          and st[("socks", "/tmp/berry-live/run/a/old.sock")] == "orphan"
          and st[("socks", "/tmp/berry-live/run/a/ser.sock")] == "foreign"
          and st[("ports", 18081)] == "ok" and st[("ports", 18082)] == "foreign")
    check("非声明件不入对账（别人的 sock 与 18099 不是任何 QEMU 声明的）",
          ("/socks", "/tmp/other/x.sock") not in st and ("ports", 18099) not in st
          and len(field["vms"]) == 2 and "90583" not in field["vms"])
    nofd = collect(procs, "", "", lambda pid: "")
    check("lsof 无产出时声明件判 dead（读不出 ≠ 没有）",
          {x["state"] for x in nofd["socks"]} == {"dead"} and {x["state"] for x in nofd["ports"]} == {"dead"})
    text = render(field)
    check("表格出行（pid 行、链、四态标记、不平清单）",
          "QEMU pid=37115" in text and "37114:bash" in text and "[foreign] 18082" in text
          and "[orphan] /tmp/berry-live/run/a/old.sock" in text)
    print(f"qemu-field-sentry 自检：{'PASS' if ok else 'FAIL'}（解析/父链/对账四态/非声明件/读不出判 dead/出行）")
    return 0 if ok else 1


def main(argv: list[str]) -> int:
    if argv == ["--selftest"]:
        return selftest()
    dirs = []
    rest = list(argv)
    while "--dir" in rest:
        i = rest.index("--dir")
        if i + 1 >= len(rest):
            print(USAGE, file=sys.stderr)
            return 1
        dirs.append(rest[i + 1])
        del rest[i:i + 2]
    if rest not in ([], ["--json"]):
        print(USAGE, file=sys.stderr)
        return 1
    try:
        procs = scan_ps(sh(["ps", "-axo", "pid=,ppid=,args="]))
        unix_fds = sh(["lsof", "-U", "-F", "pn"])
        tcp_fds = sh(["lsof", "-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pn"])

        def cwd_of(pid: int) -> str:
            out = sh(["lsof", "-a", "-p", str(pid), "-d", "cwd", "-Fn"])
            return next((ln[1:] for ln in out.splitlines() if ln.startswith("n/")), "")

        def socks_under(paths) -> set:
            found = set()
            for d in paths:
                try:
                    found |= {str(x) for x in Path(d).glob("*.sock") if x.is_socket()}
                except OSError:
                    continue
            return found

        peek = collect(procs, unix_fds, tcp_fds, lambda pid: "")
        scan_dirs = list(dirs)
        for s in {x["key"] for x in peek["socks"] if x["state"] == "dead"}:
            parent = str(Path(s).parent)
            if parent not in scan_dirs:
                scan_dirs.append(parent)
        field = collect(procs, unix_fds, tcp_fds, cwd_of, socks_under(scan_dirs))
    except (RuntimeError, OSError, subprocess.TimeoutExpired) as exc:
        print(f"qemu-field-sentry: 现场读不出——{exc}", file=sys.stderr)
        return 1
    print(json.dumps(field, ensure_ascii=False, indent=1) if rest else render(field))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
