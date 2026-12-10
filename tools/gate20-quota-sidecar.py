#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""gate20-quota-sidecar —— PROCESS_LIVE 逐轮侧车终审（件 D，零改被测面）。

通道令牌永生根治刀（环破与队列排空，2026-11-23）的配额侧车：**不修改**
`tools/gate20-run.py`（已固化验收仪器——只读 import + 运行期链接其
`FrameGauge.sample`），gate20 每拍水位采样时同步经同一 RSP 客户端读内核
静态 `process::PROCESS_LIVE`（`AtomicUsize`，u64 LE；符号地址 `nm` 从实跑
内核 ELF 解析——read_mem 客户端形复用 gate20-run.py:400-417）逐轮记录。

判读口径（任务件 D 原文）：
- 读数随轮**单调涨至 64** → 坐实全局帽（Process 对象不死——immortal），
  配额面为第二刀另开（本刀不动 process.rs）；
- **恒 ≈16-17** → 全局帽出罪，转 per-parent 面怀疑；
- 其余形态 → 如实报。

用法
----
    python3 tools/gate20-quota-sidecar.py            # 全跑（20 轮门 + 侧车）
    python3 tools/gate20-quota-sidecar.py --rounds 3 # 快验
    # 其余参数原样透传 gate20-run.py（--help 可见）。
"""
from __future__ import annotations

import importlib.util
import re
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# 进程配额全局帽（process.rs MAX_PROC_GLOBAL 同源值——判读用，非执法面）。
PROC_GLOBAL_CAP = 64
# 侧车疑似稳定带（16-17 ± 2——判读参考带宽，非硬阈）。
STABLE_BAND = (14, 19)

# nm 符号尾（mangle：berry_kernel::process::PROCESS_LIVE——crate hash 可变，
# 尾段匹配；静态 BSS/DATA 大小写不限）。
PLIVE_SYM_SUFFIX = "7process12PROCESS_LIVE"


def load_gate20():
    spec = importlib.util.spec_from_file_location(
        "gate20_run_mod", ROOT / "tools" / "gate20-run.py"
    )
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod


def process_live_addr(kernel: Path) -> int:
    r = subprocess.run(["nm", str(kernel)], capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"nm 失败：{r.stderr.strip()}")
    for line in r.stdout.splitlines():
        parts = line.split()
        # contains 而非 endswith：rustc 会给静态加 `.llvm.<hash>` 后缀
        # （实抓：PROCESS_LIVE.llvm.1093…——任务口径符号尾的「…」即此）。
        if len(parts) >= 3 and PLIVE_SYM_SUFFIX in parts[2]:
            return int(parts[0], 16)
    raise RuntimeError(f"未在 {kernel} 找到 {PLIVE_SYM_SUFFIX} 符号")


def main(argv=None) -> int:
    gate = load_gate20()
    kernel = gate.kernel_path()
    if not kernel.exists():
        print(f"gate20-quota-sidecar: FAIL: 内核缺席：{kernel}", file=sys.stderr)
        return 2
    plive = process_live_addr(kernel)
    gate.log(f"侧车在线：PROCESS_LIVE@{plive:#x}（{kernel.name}）——逐轮记录")

    records: list[dict] = []
    orig_sample = gate.FrameGauge.sample

    def chained_sample(self):
        s = orig_sample(self)
        try:
            raw = self.gdb.read_mem(plive, 8)
            v = struct.unpack("<Q", raw)[0]
        except Exception as e:  # 侧车失败不拖垮主门（水位仍真）
            gate.warn(f"侧车 PROCESS_LIVE 读失败：{e}")
            v = None
        records.append({"i": len(records), "free": s["free"], "process_live": v})
        if v is not None:
            gate.log(f"侧车拍 {len(records) - 1}: PROCESS_LIVE={v} free={s['free']}")
        return s

    gate.FrameGauge.sample = chained_sample
    rc = gate.main(argv)

    # —— 侧车终审判读（只报不判 PASS/FAIL——主门 rc 归 gate20）——
    print("—— 侧车终审（件 D）——", flush=True)
    series = [r["process_live"] for r in records if r["process_live"] is not None]
    print(f"PROCESS_LIVE 逐轮：{series}", flush=True)
    if not series:
        print("quota_verdict: NO-DATA（侧车零有效读——见 WARN 行）", flush=True)
        return rc
    monotonic_up = all(b >= a for a, b in zip(series, series[1:]))
    top = max(series)
    if monotonic_up and top >= PROC_GLOBAL_CAP:
        verdict = (
            f"GLOBAL-CAP-CONFIRMED：单调升至 {top}（帽 {PROC_GLOBAL_CAP}）——"
            "Process 对象不死，全局帽坐实；配额面为第二刀另开（本刀不动 process.rs）"
        )
    elif all(STABLE_BAND[0] <= v <= STABLE_BAND[1] for v in series):
        verdict = (
            f"GLOBAL-CAP-EXONERATED：恒 ∈ [{STABLE_BAND[0]},{STABLE_BAND[1]}]——"
            "Process 对象有生有灭，全局帽出罪；配额残余转 per-parent 面怀疑"
        )
    elif monotonic_up:
        verdict = (
            f"MONOTONIC-UNDER-CAP：单调升但峰 {top} < {PROC_GLOBAL_CAP}——"
            "爬坡未顶帽（轮数不足或半泄漏），如实报"
        )
    else:
        verdict = (
            f"MIXED：非单调、峰 {top}、谷 {min(series)}——非两极形态，如实报"
        )
    print(f"quota_verdict: {verdict}", flush=True)
    return rc


if __name__ == "__main__":
    sys.exit(main())
