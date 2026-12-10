#!/usr/bin/env python3
"""selftest-group.py —— test-host 纯 Python 自检腿的有界并行编组器（吞吐二期）。

为什么有这件：独立的自检各用自己的临时夹具，串行会叠加耗时。
编组器限制并发数，并在所有任务退出后集中输出各项结果。

契约：
- selftest_guard 接线：命令文本保留 `tools/<名> --self*`，编组后仍可识别各项自检；
  编组器自己的自检单列为 `python3 tools/selftest-group.py --selftest`，无参数也等价。
- 各项命令按原样交给 shell；需要复现失败时，可重跑整组或单独重跑失败项。
- 差分二分回放：just 失败行报的是组那一行，回放整组（组内命令原样再跑）；红
  签名靠输出尾——**失败腿的输出最后打**（过腿在前），保证 8KiB 尾窗里是红。

输出纪律：每腿先打头行 `── [selftest-group] rc=N Xs cmd ──`，再打该腿捕获的
原文；全过按提交序输出；有红时过腿先出、红腿殿后，末行汇总。任一腿非零即
exit 1；用法错 exit 2。腿输出上限 2 MiB（超限截断并在头行标注）——诊断数据
替换不丢命，但组输出不许无限膨胀。
"""
from __future__ import annotations

import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MAX_CAPTURE = 2 * 1024 * 1024
DEFAULT_JOBS = 3
USAGE = "用法——python3 tools/selftest-group.py [-j N] -- <cmd1> <cmd2> …（腿是 shell 原样命令）"


def _run_one(cmd: str) -> dict:
    """跑一条腿（shell 原样），捕获合并输出到内存（截断帽）。"""
    t0 = time.monotonic()
    p = subprocess.run(cmd, shell=True, cwd=str(ROOT),
                       stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    dt = time.monotonic() - t0
    out = p.stdout
    truncated = len(out) > MAX_CAPTURE
    if truncated:
        out = out[:MAX_CAPTURE]
    return {"cmd": cmd, "rc": p.returncode, "secs": dt,
            "out": out.decode("utf-8", errors="replace"), "truncated": truncated}


def run_group(cmds: list[str], jobs: int) -> int:
    """有界并行跑全部腿；过腿先打、红腿殿后；任一红 exit 1。"""
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        results = [f.result() for f in [pool.submit(_run_one, c) for c in cmds]]
    ok = [r for r in results if r["rc"] == 0]
    bad = [r for r in results if r["rc"] != 0]
    for r in ok + bad:  # 红殿后：8KiB 尾窗留给红签名
        note = "（输出超 2MiB 截断）" if r["truncated"] else ""
        print(f"── [selftest-group] rc={r['rc']} {r['secs']:.1f}s{note}  {r['cmd']} ──")
        if r["out"]:
            print(r["out"], end="" if r["out"].endswith("\n") else "\n")
    print(f"selftest-group: {'PASS' if not bad else 'FAIL'}"
          f"（{len(ok)} 过 / {len(bad)} 红，jobs={jobs}，{len(cmds)} 腿）")
    return 1 if bad else 0


def selftest() -> int:
    """钉板面：合成命令验输出契约——过/红顺序、汇总行、用法错、并发真跑。"""
    import contextlib
    import io

    fails = 0

    def check(name: str, cond: bool, detail: str = "") -> None:
        nonlocal fails
        print(f"selftest-group 自检: {'腿绿' if cond else 'FAIL'} {name}"
              + ("" if cond or not detail else f"——{detail[:200]}"))
        fails += 0 if cond else 1

    # ① 全过：保序、头行带 rc=0、汇总 PASS
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = run_group(["echo ok-one", "echo ok-two"], jobs=2)
    s = buf.getvalue()
    check("全过：rc 0、按提交序、每腿头行与原文、汇总 PASS",
          rc == 0 and 0 <= s.index("ok-one") < s.index("ok-two")
          and "rc=0" in s and "selftest-group: PASS（2 过 / 0 红" in s, s[-200:])

    # ② 有红：红腿输出殿后（尾窗是红签名）、头行报 rc=3、FAIL 汇总、exit 1
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = run_group(["echo ok-first", "sh -c 'echo boom-sig; exit 3'"], jobs=2)
    s = buf.getvalue()
    tail_ok = s.rstrip().splitlines()[-1].startswith("selftest-group: FAIL")
    check("有红：exit 1、过在前红殿后、头行 rc=3、末行汇总 FAIL",
          rc == 1 and 0 <= s.index("ok-first") < s.index("boom-sig")
          and "rc=3" in s and tail_ok, s[-200:])

    # ③ 并发真跑（确定性面）：两腿各落标记件
    with tempfile.TemporaryDirectory(prefix="selftest-group-") as td:
        mk = [f"touch '{td}/m{i}'" for i in (1, 2)]
        rc = run_group(mk, jobs=2)
        both = all((Path(td) / f"m{i}").is_file() for i in (1, 2))
        check("并发：两腿都被真跑（jobs=2，标记件齐）", rc == 0 and both)

    # ④ 用法面（经真子进程）：旗标形腿拒收 / jobs 帽外 / 单腿不成组
    me = str(Path(__file__).resolve())
    r_flagleg = subprocess.run([sys.executable, me, "--", "--jobs", "2"], capture_output=True, text=True)
    r_jobs = subprocess.run([sys.executable, me, "-j", "9", "--", "echo a", "echo b"], capture_output=True, text=True)
    r_single = subprocess.run([sys.executable, me, "--", "echo solo"], capture_output=True, text=True)
    check("用法错三形 exit 2（旗标形腿 / jobs>8 / 单腿）",
          r_flagleg.returncode == 2 and r_jobs.returncode == 2 and r_single.returncode == 2,
          (r_flagleg.stderr + r_jobs.stderr + r_single.stderr)[-200:])
    return 1 if fails else 0


def main(argv: list[str]) -> int:
    # `--` 手工分界：argparse 不接受名为 "--" 的选项注册；腿里可以有任意引号/旗标。
    if "--" in argv:
        cut = argv.index("--")
        head, cmds = argv[:cut], argv[cut + 1:]
    else:
        head, cmds = argv, []
    jobs = DEFAULT_JOBS
    self_flag = False
    i = 0
    while i < len(head):
        a = head[i]
        if a in ("--selftest",):
            self_flag = True
        elif a in ("-j", "--jobs"):
            i += 1
            if i >= len(head) or not head[i].isdigit():
                print(f"selftest-group: {a} 须跟 1..8 的整数\n{USAGE}", file=sys.stderr)
                return 2
            jobs = int(head[i])
        elif a in ("-h", "--help"):
            print(USAGE)
            return 0
        else:
            print(f"selftest-group: 无法识别的旗标 {a}\n{USAGE}", file=sys.stderr)
            return 2
        i += 1
    if self_flag or not argv:
        return selftest()
    if not 1 <= jobs <= 8:
        print("selftest-group: --jobs 须在 1..8（重门槽位契约 M=2 的邻位，不许更大）", file=sys.stderr)
        return 2
    if not cmds:
        print(f"selftest-group: 零腿\n{USAGE}", file=sys.stderr)
        return 2
    if any(c.lstrip().startswith("-") for c in cmds):
        print("selftest-group: 腿命令不许以 - 开头（旗标应放在 `--` 之前）", file=sys.stderr)
        return 2
    if len(cmds) == 1:
        print("selftest-group: 单腿不成组——直接写裸行（组是为独立多腿省墙钟）", file=sys.stderr)
        return 2
    return run_group(cmds, jobs)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
