#!/usr/bin/env python3
"""smoke-stability.py —— 同码自一致门：同一份源码跑两遍 smoke，标记必须自一致（punch P1·smoke-stability）。

一次绿只说明「这一遍能过」，说明不了「同一份码每遍都一样过」。本件把后者做成门：

  源树 digest 门   两跑之间源树必须不变——跟踪文件的内容指纹（git ls-files -s +
                   git diff HEAD）；变了即硬错，两份日志的比较没有意义
  标记双向差       两份串口日志各出一列「出了哪些标记」，两个方向求差。一方少的
                   恰是另一方时间线的前缀（对方日志里它已有的最后标记之后的全
                   没有）= 截断（判硬错并点名是哪一腿）；缺在中间也硬错。首现
                   次序只提示不判——并行初始化下两个标记的先后会漂（真实串口
                   日志两跑实证），拿次序当门会在真机上假红
  --mem 两腿       128M 与 256M 各跑一遍（smoke.sh 的 SMOKE_MEM 旋钮，缺省值不变）
  只跑 boot 相     SMOKE_PHASES=boot（CI 轻面同款），词表即 tools/markers.sh 的
                   MARKERS——本件不持第二份词表

  python3 tools/smoke-stability.py --run [--mem 128M,256M]
  python3 tools/smoke-stability.py --compare <日志A> <日志B>   # 只比两份现成日志，不跑 QEMU（校准用）
  python3 tools/smoke-stability.py --selftest                    # 合成日志与合成仓，零 QEMU

退出：0 自一致 / 1 不一致、腿红或源树变了 / 2 用法错或读不出。
只认标记的在与不在：不比标记行里的数值，也不比首现次序——真实串口日志里 BENCHWAKE、
BENCH 一类行带易变测量值，逐字比会把「数值抖动」误判成不自一致。"""
from __future__ import annotations

import contextlib
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_MEMS = ("128M", "256M")
KEPT_RE = re.compile(r"串口日志保留：(\S+)")
USAGE = ("用法：smoke-stability.py --run [--mem 128M,256M] | --compare <日志A> <日志B> | --selftest\n"
         "退出：0 自一致 / 1 不一致、腿红或源树变了 / 2 用法错或读不出。")


def markers(root: Path) -> list[str]:
    """boot 相标记词表：source 单源 tools/markers.sh 取 MARKERS，不持副本。"""
    r = subprocess.run(
        ["bash", "-c", 'source tools/markers.sh >/dev/null 2>&1; printf "%s\\n" "${MARKERS[@]}"'],
        cwd=str(root), capture_output=True, text=True, timeout=60)
    vocab = [ln for ln in r.stdout.splitlines() if ln]
    if r.returncode != 0 or not vocab:
        raise RuntimeError("读不到 tools/markers.sh 的 MARKERS——词表读不出即拒判，不当空集")
    return vocab


def sequence(text: str, vocab: list[str]) -> list[int]:
    """按单源词表的下标，给出各标记在日志里首次出现的次序；没出现的略。"""
    seen: set[int] = set()
    out: list[int] = []
    for line in text.splitlines():
        for i, m in enumerate(vocab):
            if i not in seen and m in line:
                seen.add(i)
                out.append(i)
    return out


def compare(a: list[int], b: list[int]) -> dict:
    """两列标记集合双向求差。truncated：像被截断的是哪一腿（None = 不像截断）。

    只比集合，不比次序——真实串口日志实证（2026-11-24，berry-live 两跑）：并行初始化
    下两个标记的先后会漂，集合相同而次序不同是常态，拿次序当门会在真机上假红。
    截断 = 少的那一腿的标记恰是另一腿时间线的前缀（对方日志里它已有的最后标记之后
    的全没有）——这才是「日志中途断了」的形状；缺在中间不是截断，是别的不一致。"""
    sa, sb = set(a), set(b)
    a_only, b_only = sorted(sa - sb), sorted(sb - sa)
    truncated = None
    if a_only and not b_only and set(a[:len(b)]) == sb:
        truncated = "B"
    elif b_only and not a_only and set(b[:len(a)]) == sa:
        truncated = "A"
    return {"a_only": a_only, "b_only": b_only, "order_equal": a == b, "truncated": truncated,
            "consistent": not a_only and not b_only}


def describe(result: dict, vocab: list[str]) -> list[str]:
    """→ 不一致的各条（空 = 自一致）。次序不同不算问题，由调用方另行提示。"""
    lines = []
    for side, key in (("A", "a_only"), ("B", "b_only")):
        if result[key]:
            names = "、".join(vocab[i] for i in result[key][:6])
            lines.append(f"{side} 有而对方没有（{len(result[key])} 个）：{names}")
    if result["truncated"]:
        lines.append(f"{result['truncated']} 腿像被截断：它有的恰是对方时间线的前缀，其后的全没有")
    return lines


def source_digest(root: Path) -> str:
    """源树指纹：被跟踪文件的内容与对 HEAD 的已跟踪改动；未跟踪的构建产物不计。"""
    h = hashlib.sha256()
    for args in (("ls-files", "-s"), ("diff", "HEAD")):
        r = subprocess.run(["git", "-C", str(root), *args], capture_output=True, timeout=120)
        if r.returncode != 0:
            raise RuntimeError(f"git {' '.join(args)} 失败——源树指纹读不出即拒判")
        h.update(r.stdout)
    return h.hexdigest()[:16]


def run_leg(root: Path, mem: str, base_env: dict | None = None) -> tuple[int, list[str], list[str]]:
    """跑一遍 boot 相 smoke。→ (smoke 的 rc, 保留下来的串口日志路径, 输出尾)。"""
    env = dict(os.environ if base_env is None else base_env)
    env.update(SMOKE_PHASES="boot", SMOKE_KEEP_LOG="1", SMOKE_MEM=mem)
    p = subprocess.run(["bash", "tools/smoke.sh"], cwd=str(root), env=env, capture_output=True, text=True)
    out = (p.stderr or "") + "\n" + (p.stdout or "")
    return p.returncode, KEPT_RE.findall(out), out.splitlines()[-12:]


def run(mems: tuple[str, ...], root: Path = ROOT, leg=run_leg, digest=source_digest, vocab_fn=markers) -> int:
    try:
        vocab = vocab_fn(root)
        d1 = digest(root)
        rc_a, logs_a, tail_a = leg(root, mems[0])
        d2 = digest(root)
        rc_b, logs_b, tail_b = leg(root, mems[1])
    except (RuntimeError, OSError, subprocess.SubprocessError) as exc:
        print(f"smoke-stability: 读不出——{exc}", file=sys.stderr)
        return 2
    problems: list[str] = []
    if d1 != d2:
        problems.append(f"源树在两跑之间变了（{d1} → {d2}）——两份日志的比较没有意义")
    for side, rc, logs, tail in (("A", rc_a, logs_a, tail_a), ("B", rc_b, logs_b, tail_b)):
        if rc != 0:
            problems.append(f"{side} 腿（SMOKE_MEM={mems[0 if side == 'A' else 1]}）smoke 红，rc={rc}")
            problems += [f"    | {t}" for t in tail[-6:]]
        elif len(logs) != 1:
            problems.append(f"{side} 腿读到 {len(logs)} 份串口日志（期望恰 1）——读不出不比")
    if not problems:
        seq_a = sequence(Path(logs_a[0]).read_text(encoding="utf-8", errors="replace"), vocab)
        seq_b = sequence(Path(logs_b[0]).read_text(encoding="utf-8", errors="replace"), vocab)
        result = compare(seq_a, seq_b)
        print(f"smoke-stability: 源树 {d1} / A 腿 {len(seq_a)} 标记 / B 腿 {len(seq_b)} 标记（词表 {len(vocab)}）")
        problems = describe(result, vocab)
        if not result["order_equal"]:
            print("smoke-stability: 两腿首现次序不同（只提示不判——并行初始化下属常态）", file=sys.stderr)
        if not problems and len(seq_a) != len(vocab):
            print(f"smoke-stability: 注意——两腿一致，但都只出了 {len(seq_a)}/{len(vocab)} 个标记", file=sys.stderr)
    for line in problems:
        print(f"smoke-stability: {line}", file=sys.stderr)
    print("smoke-stability: 自一致" if not problems else "smoke-stability: 不自一致（见上）", file=sys.stderr)
    return 0 if not problems else 1


def selftest() -> int:
    ok = True

    def check(name: str, cond: bool) -> None:
        nonlocal ok
        ok = ok and cond
        print(f"smoke-stability 自检: {'腿绿' if cond else 'FAIL'} {name}")

    vocab = ["boot", "KVA", "GIC", "HEAP", "TASK", "ktest", "BENCH"]
    boot_log = "\n".join(f"[0x{x:08x}] {m} ok n={x}" for x, m in enumerate(vocab)) + "\n"
    check("首现次序：按单源词表下标成序，一行多标记也算，没出现的略",
          sequence(boot_log, vocab) == [0, 1, 2, 3, 4, 5, 6] and sequence("ktest done\nGIC ok\n", vocab) == [5, 2]  # 按首现，不按词表序
          and sequence("nothing here\n", vocab) == [] and sequence("HEAP ok TASK ok\n", vocab) == [3, 4])
    check("自一致：同集合同次序 → 一致、无差、非截断",
          compare([0, 1, 2, 3], [0, 1, 2, 3]) == {"a_only": [], "b_only": [], "order_equal": True,
                                                  "truncated": None, "consistent": True})
    check("截断：一腿有的恰是对方时间线的前缀——点名是哪一腿（词表序外的真实次序也算）",
          compare([0, 1, 2, 3, 4, 5], [0, 1, 2])["truncated"] == "B"
          and compare([0, 1, 2], [0, 1, 2, 3, 4, 5])["truncated"] == "A"
          and compare([0, 1, 30, 24, 28, 18], [0, 1, 30, 24])["truncated"] == "B")
    mid = compare([0, 1, 2, 3, 4, 5], [0, 1, 3, 4, 5])
    check("缺在中间不算截断，但判不自一致",
          mid["truncated"] is None and not mid["consistent"] and mid["a_only"] == [2]
          and describe(mid, vocab) == ["A 有而对方没有（1 个）：GIC"])
    drift = compare([0, 1, 30, 24, 28, 18, 27, 19, 22], [0, 1, 30, 24, 28, 18, 27, 22, 19])
    check("集合相同次序漂移（真日志实证的形状）：判自一致，order_equal 留给调用方提示",
          drift["consistent"] and drift["order_equal"] is False and describe(drift, vocab) == [])

    with tempfile.TemporaryDirectory() as td:
        t = Path(td)
        g = ["git", "-C", str(t)]
        subprocess.run(g + ["init", "-q"], check=True)
        (t / "a.rs").write_text("pub fn a() {}\n", encoding="utf-8")
        subprocess.run(g + ["add", "a.rs"], check=True)
        subprocess.run(g + ["-c", "user.name=sst", "-c", "user.email=sst@nowhere.invalid", "commit", "-q", "-m", "c1"],
                       check=True)
        d1 = source_digest(t)
        (t / "untracked.bin").write_bytes(b"build output" * 100)
        (t / ".target-x").mkdir()
        d2 = source_digest(t)
        (t / "a.rs").write_text("pub fn a() -> u8 { 1 }\n", encoding="utf-8")
        d3 = source_digest(t)
        check("源树指纹：同态相等；未跟踪的构建产物不扰动；改了被跟踪文件即变",
              d1 == d2 and d1 != d3 and len(d1) == 16)
        check("串口日志保留行解析：只认 smoke 的保留行，路径带空格外的任意字符",
              KEPT_RE.findall("smoke: 串口日志保留：/tmp/berryos-smoke.abc12\nsmoke: echod 日志保留：/tmp/e\n")
              == ["/tmp/berryos-smoke.abc12"])

        logs = {"A": t / "a.log", "B": t / "b.log"}
        calls: list[str] = []

        def fake_leg(root: Path, mem: str, base_env=None):
            calls.append(mem)
            if not logs[mem].exists():  # 已有的不动——让「截断」腿能把 B 换成残日志
                logs[mem].write_text(boot_log, encoding="utf-8")
            return 0, [str(logs[mem])], []
        mems = ("A", "B")
        saved = dict(os.environ)
        try:
            with open(os.devnull, "w") as hole, contextlib.redirect_stderr(hole), contextlib.redirect_stdout(hole):
                same = dict(leg=fake_leg, digest=lambda r: "feedfacefeedface", vocab_fn=lambda r: vocab)
                rc_same = run(mems, t, **same)
                logs["B"].write_text("\n".join(boot_log.splitlines()[:3]) + "\n", encoding="utf-8")
                rc_trunc = run(mems, t, **same)
                d_flip = iter(["1111111111111111", "2222222222222222"])
                rc_drift = run(mems, t, leg=fake_leg, digest=lambda r: next(d_flip), vocab_fn=lambda r: vocab)
                def red_leg(root: Path, mem: str, base_env=None):
                    return 1, [], ["smoke: boot 标记 20/32 未到齐"]
                rc_red = run(mems, t, leg=red_leg, digest=lambda r: "feedfacefeedface", vocab_fn=lambda r: vocab)
            check("run：两腿同序 → 回 0；两腿各跑一遍且按给定的内存顺序",
                  rc_same == 0 and calls == ["A", "B", "A", "B", "A", "B"])
            check("run：一腿像被截断 → 回 1（不比数值，只比标记）", rc_trunc == 1)
            check("run：源树在两跑之间变了 → 回 1", rc_drift == 1)
            check("run：腿红 → 回 1，不去比日志", rc_red == 1)
        finally:
            os.environ.clear()
            os.environ.update(saved)
    print(f"smoke-stability 自检：{'PASS' if ok else 'FAIL'}（首现次序/自一致/截断/缺在中间/次序漂移/指纹/保留行/run 四腿）")
    return 0 if ok else 1


def main(argv: list[str]) -> int:
    if argv == ["--selftest"]:
        return selftest()
    if argv and argv[0] == "--compare" and len(argv) == 3:
        try:
            vocab = markers(ROOT)
            seq_a = sequence(Path(argv[1]).read_text(encoding="utf-8", errors="replace"), vocab)
            seq_b = sequence(Path(argv[2]).read_text(encoding="utf-8", errors="replace"), vocab)
        except (RuntimeError, OSError) as exc:
            print(f"smoke-stability: 读不出——{exc}", file=sys.stderr)
            return 2
        result = compare(seq_a, seq_b)
        print(json.dumps({"a": seq_a, "b": seq_b, **result}, ensure_ascii=False))
        for line in describe(result, vocab):
            print(f"smoke-stability: {line}", file=sys.stderr)
        return 0 if result["consistent"] else 1
    mems = DEFAULT_MEMS
    rest = list(argv)
    if "--mem" in rest:
        i = rest.index("--mem")
        if i + 1 >= len(rest):
            print(USAGE, file=sys.stderr)
            return 2
        mems = tuple(x.strip() for x in rest[i + 1].split(",") if x.strip())
        del rest[i:i + 2]
    if rest != ["--run"] or len(mems) != 2:
        print(USAGE, file=sys.stderr)
        return 2
    return run(mems)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
