#!/usr/bin/env python3
"""Probe a prebuilt BerryOS `--features pvh-smp` ELF on QEMU/TCG.

    python3 tools/probe-x86-smp.py SMP_ELF [--default DEFAULT_ELF]

No images, build directories, or log files. Require both guest IRQ receipts
and independent QEMU `-d int` hardware interrupts, not scheduler counters.
"""
import argparse
from collections import deque
from functools import lru_cache
import os
from pathlib import Path
import re
import selectors
import signal
import subprocess
import time


# A three-core socket uses two APIC core bits. Slot 3 on the second socket
# has physical ID 4, and two other MADT slots exist but are disabled.
CASES = [("1", [0]), ("2", [0, 1]), ("4", [0, 1, 2, 3]),
         ("4,maxcpus=6,sockets=2,cores=3,threads=1", [0, 1, 2, 4]),
         ("8", list(range(8)))]
EXTENDED = [(str(n), list(range(n))) for n in (16, 32)]
SMT = [("2,sockets=1,cores=1,threads=2", [0, 1]),
       ("8,sockets=2,cores=2,threads=2", list(range(8))),
       ("7,maxcpus=8,sockets=1,cores=4,threads=2", list(range(7))),
       ("32,sockets=2,cores=8,threads=2", list(range(32))),
       ("10,maxcpus=12,sockets=2,cores=3,threads=2", [0,1,2,3,4,5,8,9,10,11])]
ROWS = 257
MARKERS = ("BerryOS boot (x86_64)", "PVH ok", "SCHEDSGI ok gate=0 sent=0",
           "SCHEDKT ok", "TIMER ok", "SCHEDHAL ok mask=1 ", "EXC ok vec=6",
           "CTX ok n=128", "SYS ok n=128", "X86 ok")
AP = re.compile(r"SMP ap cpu=(\d+) apic=(\d+) rsp=0x([0-9a-f]{16}) ping=(\d+) pong=(\d+)"
                r" tr=0x([0-9a-f]+) gdt=0x([0-9a-f]{16}) rsp0=0x([0-9a-f]{16})")


@lru_cache(maxsize=5)
def prefixes(epoch):
    def i8(value):
        return (value + 128) % 256 - 128

    x = [i8(c * 13 + 19 + 23 * (epoch - 1)) for c in range(ROWS)]
    hashes = [0]
    for r in range(ROWS):
        value = sum(i8(17 * r + 31 * c + 7 * (r ^ c) + r // 16) * v
                    for c, v in enumerate(x))
        h = hashes[-1]
        hashes.append(((((h << 5) | (h >> 27)) ^ value) + r) & 0xffffffff)
    return hashes


def ranges(cpus, leaders):
    if all(cpu in leaders for cpu in cpus) or len(cpus) == 1:
        return [(i * ROWS // len(cpus), (i+1) * ROWS // len(cpus)) for i in range(len(cpus))]
    # Independent oracle: sort all possible completion instants, one time
    # unit per leader row and two per secondary row. Tie by logical CPU.
    finishes = sorted((k * (1 if cpu in leaders else 2), cpu)
                      for cpu in cpus for k in range(1, ROWS + 1))
    ends = [0]
    for cpu in cpus:
        ends.append(ends[-1] + sum(owner == cpu for _, owner in finishes[:ROWS]))
    return list(zip(ends, ends[1:]))


def expected_work(ids, bells, leaders):
    # Preserve the original first-generation PAR receipt and all its checks.
    n = len(ids)
    for cpu, (first, end) in enumerate(ranges(list(range(n)), leaders)):
        apic = ids[cpu]
        yield (f"PAR cpu={cpu} apic={apic} first={first} end={end} "
               f"rows={end - first} prefix={prefixes(1)[end]:#x}")
    yield (f"PAR ok workers={n} mask={(1 << n) - 1:#x} bells={bells} "
           f"checked={ROWS} digest={prefixes(1)[-1]:#x}")


def batches(n, leaders):
    all_cpus = list(range(n))
    if len(leaders) < n or n >= 17:
        # Enumerate every legal prefix and minimize (tail length, worker count).
        _, keep = min(((ROWS + k - 1) // k, k) for k in range(1, len(leaders) + 1))
        balanced = leaders[:keep]
    else:
        balanced = sorted({0, n - 1})
    return (all_cpus, [n - 1], balanced, [0], all_cpus)


def simulate_fifo(epoch, rows):
    # Independently derive weighted row ownership, then replay cooperative
    # dispatches. A terminal dispatch is retired, never put back on the FIFO.
    quota = (2, 1) if epoch % 2 else (1, 2)
    groups, tail = divmod(rows, sum(quota))
    a = groups * quota[0] + min(quota[0], tail)
    remaining = [a, rows - a]
    queue = deque([0, 1])
    trace = turns = 0
    while queue:
        lane = queue.popleft()
        count = min(quota[lane], remaining[lane])
        remaining[lane] -= count
        event = (lane + 1) * 256 + count
        if remaining[lane]:
            queue.append(lane)
        else:
            event |= 1 << 16
        trace = (((trace << 5) | (trace >> 27)) ^ event) & 0xffffffff
        turns += 1
    return a, rows - a, turns, trace


def check_batches(lines, ids, idle_stacks, leaders):
    seen, pos = 0, 0
    contexts = {}
    occupied = {sp >> 12 for sp in idle_stacks}
    for epoch, cpus in enumerate(batches(len(ids), leaders), 1):
        mask = sum(1 << cpu for cpu in cpus)
        total = 0
        for cpu, (start, end) in zip(cpus, ranges(cpus, leaders)):
            a, b, turns, trace = simulate_fifo(epoch, end - start)
            total += turns
            expected = (f"RUNQ gen={epoch} cpu={cpu} apic={ids[cpu]} a={a} b={b} "
                        f"turns={turns} resumed={turns - 2} trace={trace:#x} "
                        f"prefix={prefixes(epoch)[end]:#x}")
            match = re.fullmatch(r"(.*) sp0=0x([0-9a-f]{16}) sp1=0x([0-9a-f]{16})",
                                 lines[pos] if pos < len(lines) else "")
            if not match or match[1] != expected:
                raise ValueError(f"wrong queue receipt: expected {expected!r}, got {lines[pos:pos+1]}")
            for lane, raw in enumerate(match.groups()[1:]):
                sp = int(raw, 16)
                key = cpu, lane
                if key not in contexts:
                    if not 0x02000000 <= sp < 0x04000000 or any(
                            abs((sp >> 12) - page) < 4 for page in occupied):
                        raise ValueError(f"task stack shared or outside kernel: {raw}")
                    occupied.add(sp >> 12)
                    contexts[key] = sp >> 12
                elif sp >> 12 != contexts[key]:
                    raise ValueError(f"stack not reused for {key}")
            pos += 1
        retired = 2 * len(cpus)
        summary = (f"RUNQ ok gen={epoch} freed={mask:#x} reused={seen & mask:#x} "
                   f"bells={mask & ~1:#x} turns={total} resumed={total - retired} "
                   f"retired={retired} checked={ROWS} digest={prefixes(epoch)[-1]:#x}")
        if pos >= len(lines) or lines[pos] != summary:
            raise ValueError(f"bad batch summary: expected {summary!r}, got {lines[pos:pos+1]}")
        pos += 1
        seen |= mask
    if pos != len(lines):
        raise ValueError("unexpected extra queue receipts")


def validate(serial, trace, ids, enabled, threads):
    shared_required = enabled and len(ids) > 1
    leaders = [i for i, apic in enumerate(ids) if apic % threads == 0]
    text = serial.decode("ascii", errors="replace").replace("\r", "")
    if "FAIL" in text or "EXC panic" in text:
        diag = [l for l in text.splitlines() if "cal-diag" in l or l.startswith("X86 FAIL")]
        raise ValueError("guest reported failure: " + " | ".join(diag[:4]))
    for marker in MARKERS:
        if text.count(marker) != 1:
            raise ValueError(f"missing or repeated marker: {marker}")
    if shared_required and text.count("X86 SHARED-SMP ok ") != 1:
        raise ValueError("missing or repeated marker: X86 SHARED-SMP ok")
    if b"Servicing hardware INT=0x20" not in trace:
        raise ValueError("no QEMU hardware IRQ trace (expected PIT)")
    vectors = re.findall(rb"Servicing hardware INT=0x(e[123456])\b", trace)
    aps = len(ids) - 1 if enabled else 0
    pairs = 2 * aps
    expected_bells = (sum(cpu != 0 for cpus in batches(len(ids), leaders) for cpu in cpus)
                      + aps) if enabled else 0
    # QEMU's `-d int` log is written concurrently by every vCPU: cross-vCPU
    # ordering is approximate and interleaves badly at 32 threads. Only the
    # BSP-issued ping/pong pairs (single-vCPU, strictly ordered) are pinned as a
    # prefix; bells and AP timers are asserted by count over the whole trace.
    expected_prefix = [b"e3", b"e4"] * pairs
    if vectors[:len(expected_prefix)] != expected_prefix:
        raise ValueError(f"unexpected hardware IPI prefix: {vectors[:len(expected_prefix) + 8]!r}")
    if shared_required and vectors[len(expected_prefix):].count(b"e6") == 0:
        raise ValueError(f"shared APIC timer never fired: {vectors!r}")
    # Every bell the private probe posts must have been serviced exactly once.
    receipts = vectors.count(b"e4"), vectors.count(b"e5")
    if enabled and receipts[1] != expected_bells:
        raise ValueError(f"bell receipts {receipts[1]} != posted {expected_bells}")
    lines = [line for line in text.splitlines() if line.startswith("SMP ")]
    work = [line for line in text.splitlines() if line.startswith("PAR ")]
    queues = [line for line in text.splitlines() if line.startswith("RUNQ ")]
    if not enabled:
        if lines or work or queues:
            raise ValueError("default kernel entered the SMP path")
        return receipts
    if len(lines) != len(ids) + 1 or lines[0] != f"SMP madt bsp={ids[0]} cpus={len(ids)}":
        raise ValueError("MADT/BSP mismatch or missing AP receipts")
    topo = [line for line in text.splitlines() if line.startswith("TOPO ")]
    if topo != [f"TOPO leaders={sum(1 << cpu for cpu in leaders):#x} cores={len(leaders)}"]:
        raise ValueError(f"incorrect physical core projection: {topo}")
    stacks = []
    for cpu, line in enumerate(lines[1:-1], 1):
        match = AP.fullmatch(line)
        if not match:
            raise ValueError(f"malformed AP receipt: {line}")
        slot, apic, rsp, ping, pong, tr, gdt, rsp0 = match.groups()
        if (int(slot), int(apic), ping, pong) != (cpu, ids[cpu], "2", "2"):
            raise ValueError(f"wrong logical/physical route or count: {line}")
        # The TSS rsp0 is the 16 KiB AP park stack top; the published entry rsp
        # is a few frames below it on that same stack.
        if int(tr, 16) != 0x30 + 16 * cpu or not int(rsp, 16) <= int(rsp0, 16) < int(rsp, 16) + 16384:
            raise ValueError(f"per-CPU TSS evidence mismatch: {line}")
        gdt_value = int(gdt, 16)
        if gdt_value & 0xffff != 559:
            raise ValueError(f"unexpected GDT limit: {line}")
        sp = int(rsp, 16)
        if not 0x02000000 <= sp < 0x04000000 or any(abs(sp - old) < 16384 for old in stacks):
            raise ValueError(f"invalid or shared AP stack: {line}")
        stacks.append(sp)
    if lines[-1] != f"SMP ok aps={len(stacks)} ping={pairs} pong={pairs} sched=0x1":
        raise ValueError("incorrect IPI totals or AP entered scheduler topology")
    shared = [line for line in text.splitlines() if line.startswith("X86 SHARED-SMP ok ")]
    if shared_required and (len(shared) != 1 or not re.fullmatch(r"X86 SHARED-SMP ok mask=0x[0-9a-f]+ ready=0x[0-9a-f]+ ticks=[1-9][0-9]* task_cpu=[1-9][0-9]* task_steps=64", shared[0])):
        raise ValueError(f"shared scheduler gate/timer evidence missing: {shared}")
    shoot = [line for line in text.splitlines() if line.startswith("X86 TLBSHOOT ok ")]
    if shared_required and (len(shoot) != 1
            or not re.fullmatch(rf"X86 TLBSHOOT ok aps={len(ids) - 1} tx=[1-9][0-9]*", shoot[0])):
        raise ValueError(f"TLB shootdown ack evidence missing: {shoot}")
    if not shared_required and shoot:
        raise ValueError("single-core kernel issued a cross-core TLB shootdown")
    user = [line for line in text.splitlines() if line.startswith("X86 AP-USER ok ")]
    if shared_required and (len(user) != 1
            or not re.fullmatch(rf"X86 AP-USER ok cpu={len(ids) - 1} rounds=64 bsp=0 exit=64", user[0])):
        raise ValueError(f"AP user-mode evidence missing: {user}")
    if not shared_required and user:
        raise ValueError("single-core kernel ran the AP user probe")
    route = [line for line in text.splitlines() if line.startswith("X86 AP-ROUTE ok ")]
    if shared_required and (len(route) != 1
            or not re.fullmatch(rf"X86 AP-ROUTE ok tasks={min(3 * (len(ids) - 1), 24)} left_bsp=[1-9][0-9]* aps_covered=[1-9][0-9]* bsp_rounds=[0-9]+", route[0])):
        raise ValueError(f"AP place() routing evidence missing: {route}")
    if not shared_required and route:
        raise ValueError("single-core kernel ran the AP route probe")
    capmodel = [line for line in text.splitlines() if line.startswith("X86 CAP-MODEL ")]
    # Synthetic tiers are assigned per physical core (SMT siblings share a tier), so the tier count
    # follows cores = cpus / threads, not the cpu count.
    # Distinct cores = leaders (apic % threads == 0); a partial core (7 of 8 threads online) must
    # still count as a core, so don't floor-divide the cpu count.
    ncores = max(1, len(leaders))
    smt = [line for line in text.splitlines() if line.startswith("X86 SMT peers registered ")]
    if shared_required and threads > 1 and len(smt) != 1:
        raise ValueError(f"SMT peers must be registered on a threads={threads} config: {smt}")
    if shared_required and threads == 1 and smt:
        raise ValueError(f"SMT peers registered on a threads=1 config: {smt}")
    # SMT exclusion A/B (needs an all-AP sibling pair → n≥4 with threads>1): the sibling of a busy
    # cpu must drop out of the timeout-scan idle candidates while SMT is registered, and return
    # when SMT is unregistered for a moment (control).
    # 唤醒 boost 挂点（切片 14）在真实唤醒路径上的证据：交互意图任务的超时唤醒抬目标核地板、
    # UTILITY 意图不抬（对照）——每个共享 SMP 配置恰一行。
    boost = [line for line in text.splitlines() if line == "X86 WAKE-BOOST ok int=1 utility=0 launch=1/0 lc=1/1"]
    if shared_required and len(boost) != 1:
        raise ValueError(f"wake boost evidence missing: {boost}")
    # 启动 boost 的生产用户线程路径（try_prepare_user → enqueue_prepared_user）：入队时刻
    # 交互线程窗口内、UTILITY 对照无 boost。syscall 侧读面在 TCG 下可能已过期（证据行保留）。
    ulaunch = [line for line in text.splitlines() if line == "X86 USER-LAUNCH-BOOST ok ia=1x utility=2x"]
    if shared_required and len(ulaunch) != 1:
        raise ValueError(f"user launch boost evidence missing: {ulaunch}")
    # boost 窗口按帧率自适配：display 无 @Hz + form 120 → 融合 120 Hz → 33333 µs（×4 夹 [16,120] ms）。
    # 合并口 selector 用两次 outb 会静默失效（data 恒 0 → present() false → 无此行）——本门钉住。
    boostwin = [line for line in text.splitlines() if line == "X86 FWCFG display hz=120 boost_window_us=33333"]
    if len(boostwin) != 1:
        raise ValueError(f"boost window evidence missing: {boostwin}")
    # x86 caps 覆盖：ram_mib 随 -m 变（128M → 112 MiB 可用），形态字段钉死；gpu/power 不在
    # 证据行（caps 打印只带 4 字段），由 ktest 的 parse_form_str 钉板覆盖。
    capsln = [line for line in text.splitlines() if line.startswith("X86 CAPS ram_mib=")
              and line.endswith(" shell=2 vp_w=1088 hz=120")]
    if len(capsln) != 1:
        raise ValueError(f"x86 caps evidence missing: {capsln}")
    # caps 的**效果**（提交了 ≠ 生效了）：tier 回执随形态变——phone/120 Hz/gpu3/power2 →
    # screen S4、gpu 3、power 2、刷新帽 120。absent 形态下四者全 0（见 docs 对照）。
    tierln = [line for line in text.splitlines()
              if line == "X86 TIER screen=4 gpu=3 power=2 cpu=0 mem=0 max_hz=120"]
    if len(tierln) != 1:
        raise ValueError(f"x86 tier effect evidence missing: {tierln}")
    # EM 注册不是 SMP 专属：单核也要有（`dvfs_evaluate_cpu` 在 `em_domain_summary` None 时
    # return → 零 EM = 永不调频）。smp1 钉 `src=single`；多核钉 `src=synthetic`（hw_src 路径 QEMU 不可验）。
    capmodel = [l for l in text.splitlines() if l.startswith("X86 CAP-MODEL src=")]
    want_src = "single" if len(ids) == 1 else "synthetic"
    if len(capmodel) != 1 or not capmodel[0].startswith(f"X86 CAP-MODEL src={want_src}"):
        raise ValueError(f"capacity model source: want src={want_src}, got {capmodel}")
    # AP 上线后 tier 重投影（`shared_smp_enable → tier_init`）：`nr_cpus` 是 runtime 量，
    # 不随 AP 上线重算的话 cpu_tier 会卡在 sched::init 时刻（AP 未起 = C0 单核）。
    # 钉 online == nr_cpus == 在线核数；cpu_tier 按合成异构模型 + 本探针注入的 phone 形态
    # （`classify_cpu`：n≤1 且非穿戴 → C0=0；单核 watch 形态是 C1=1〔实证过，但本探针不注
    # 入 watch〕；2≤n≤16 且非对称 → C2=2；n>16 → C4=4）。
    n = len(ids)
    want_cpu = 0 if n <= 1 else (4 if n > 16 else 2)
    want_tier = f"X86 TIER-AFTER-AP online={n} cpu={want_cpu} nr_cpus={n}"
    if text.count(want_tier) != 1:
        got = [l for l in text.splitlines() if l.startswith("X86 TIER-AFTER-AP")]
        raise ValueError(f"tier reprojection after AP bring-up: want {want_tier!r} got {got}")
    # 偷取 = 最终落位核 boost 登记：交互 EL0 victim 被 AP 偷到后立刻读本核窗口为 1。
    # 摘掉 try_steal_one_from 里那行登记 → stolen_boost=2 + FAIL（负向验证过）。
    stealb = [line for line in text.splitlines() if line == "X86 STEAL-BOOST ok"]
    if shared_required and len(stealb) != 1:
        raise ValueError(f"steal boost evidence missing: {stealb}")
    # 唤醒选核的亲和（eas_wake_pick）：smp≥4 合成异构走 EAS v2 路径。钉 little 的伪用户任务必落
    # little（EAS 偏好被覆盖）；home 不在 mask 内时被 normalize 进 mask。只对 n≥4 配置要求。
    wakeaff = [line for line in text.splitlines() if line == "X86 WAKE-AFFINITY ok"]
    if shared_required and len(ids) >= 4 and len(wakeaff) != 1:
        raise ValueError(f"wake affinity evidence missing on a hetero config: {wakeaff}")
    # CPU 亲和在 place() 终检：victim affinity=0b10（钉 cpu1）→ home_cpu=1（入 cpu1 环，cpu1 偷者从
    # cpu0 偷不到——cpu0 环空）。证据行形：`X86 STEAL-AFFINITY home=1 thief_cpu=1 affinity=0x2 stolen=0 ...`
    # + `X86 STEAL-AFFINITY ok`。
    steala = [line for line in text.splitlines() if line == "X86 STEAL-AFFINITY ok"]
    if shared_required and len(steala) != 1:
        raise ValueError(f"steal affinity evidence missing: {steala}")
    if shared_required and not any(
            line.startswith("X86 STEAL-AFFINITY home=1 thief_cpu=1 affinity=0x") for line in text.splitlines()):
        raise ValueError("steal affinity: pinned victim not enqueued on its pinned CPU")
    contention = [line for line in text.splitlines() if line.startswith("X86 SMT-CONTENTION ok ")]
    if shared_required and threads > 1 and len(ids) >= 4 and len(contention) != 1:
        raise ValueError(f"SMT exclusion evidence missing on a threads={threads} config: {contention}")
    if shared_required and (len(capmodel) != 1
            # n==3 → three tiers (`tiers=3 lt=0 mt=1 bt=2 mid=.. mid_util->cpu=N`); n≥4 → four tiers
            # (`tiers=4 ... pt=3 ... prime=.. prime_util->cpu=N`); n<3 keeps the two-tier form.
            or not re.fullmatch(r"X86 CAP-MODEL src=synthetic( tiers=3 lt=[0-3] mt=[0-3] bt=[0-3] mid=0x[0-9a-f]+ mid_util->cpu=[0-9]+| tiers=4 lt=[0-3] mt=[0-3] bt=[0-3] pt=[0-3] mid=0x[0-9a-f]+ mid_util->cpu=[0-9]+ prime=0x[0-9a-f]+ prime_util->cpu=[0-9]+)? big=0x[0-9a-f]+ little=0x[0-9a-f]+ small_util->cpu=[0-9]+ large_util->cpu=[0-9]+", capmodel[0])
            or (ncores == 3 and " tiers=3 lt=0 mt=1 bt=2 " not in capmodel[0])
            or (ncores >= 4 and " tiers=4 lt=0 mt=1 bt=2 pt=3 " not in capmodel[0])
            or (ncores >= 4 and " prime_util->cpu=" not in capmodel[0])
            or (ncores < 4 and " tiers=4 " in capmodel[0])
            or (ncores != 3 and " tiers=3 " in capmodel[0])):
        raise ValueError(f"capacity/EAS model evidence missing: {capmodel}")
    survey = [line for line in text.splitlines() if line.startswith("X86 CPUID-SURVEY ")]
    if enabled and len(survey) != 1:
        raise ValueError(f"CPUID survey marker missing: {survey}")
    # Slice 15: BSP tickless — with the HPET takeover (tickless-bsp=1) the steady-state
    # IRQ0/s and the idle-window wakes must be ~1 (periodic PIT model: ~100 / ~20).
    tb2 = re.findall(r"X86 TIMEBASE2 src=hpet hz=[0-9]+ tickless-bsp=([01])", text)
    if tb2 and tb2[0] == "1":
        steady = re.findall(r"X86 BSP-TICKLESS ticks_per_s=([0-9]+) timebase=hpet", text)
        if len(steady) != 1 or not (0 <= int(steady[0]) <= 3):
            raise ValueError(f"BSP tickless steady-state ticks/s not ~1: {steady}")
        if shared_required:
            wakes = re.search(r"X86 IDLE-BACKOFF ok cpu=[0-9]+ window_ticks=[0-9]+ max_ap_ticks=[0-9]+ wake_us=[0-9]+ cstate=[0-9,]+ bsp_wakes=([0-9]+)", text)
            if not wakes or int(wakes.group(1)) > 2:
                raise ValueError(f"BSP tickless idle-window wakes not ~1: {wakes.group(0) if wakes else None}")
    # Time base: exactly one decision line; under QEMU TCG (no INVTSC) it must
    # be the PIT — a TSC time base here would mean the stability gate leaked.
    timebase = [line for line in text.splitlines() if line.startswith("X86 TIMEBASE ")]
    if len(timebase) != 1 or not re.fullmatch(
            r"X86 TIMEBASE src=pit hz=100 max_dev_ppm=[0-9]+", timebase[0]):
        raise ValueError(f"time base evidence wrong (expected src=pit under TCG): {timebase}")
    tsc_survey = [line for line in text.splitlines() if line.startswith("X86 TSC hz=")]
    if len(tsc_survey) != 1 or " invtsc=0 " not in tsc_survey[0]:
        raise ValueError(f"TSC survey must show invtsc=0 under TCG: {tsc_survey}")
    # Boot-stack watermark: the BSP runs every selfcheck on a 16 KiB boot stack;
    # canary smashed or ≥90% used is a latent #DF (slice 9 measured 88% peak).
    stack = [line for line in text.splitlines() if line.startswith("X86 STACK ok ")]
    m = re.fullmatch(r"X86 STACK ok used=([0-9]+) limit=([0-9]+) canary=(\w+) base=0x[0-9a-f]{16} min=0x[0-9a-f]{16}", stack[0]) if len(stack) == 1 else None
    if not m or m.group(3) != "intact" or int(m.group(1)) * 10 >= int(m.group(2)) * 9:
        raise ValueError(f"boot stack watermark bad: {stack}")
    preempt = [line for line in text.splitlines() if line.startswith("X86 AP-PREEMPT ok ")]
    if shared_required and (len(preempt) != 1
            or not re.fullmatch(rf"X86 AP-PREEMPT ok cpu={len(ids) - 1} tasks=4 ticks=[1-9][0-9]* el0=[1-9][0-9]* switches=[1-9][0-9]* dispatches=[1-9][0-9]* tlb_tx=1 tlb_ack=1 el0_after_tlb=[1-9][0-9]*", preempt[0])):
        raise ValueError(f"AP user-mode preemption evidence missing: {preempt}")
    if not shared_required and preempt:
        raise ValueError("single-core kernel ran the AP preemption probe")
    diag = [line for line in text.splitlines() if line.startswith("X86 AP-PREEMPT diag")]
    if diag:
        raise ValueError(f"preemption probe diagnostics leaked: {diag}")
    # The AP's `G1.5: kill` line (sched user_fault_exit, no PRINT_LOCK) can
    # interleave with the BSP's evidence line — a visible symptom of x86's
    # non-mutual kern_lock. Match the evidence anywhere in the text, not at
    # line start; the interleave itself is recorded as a known defect.
    unmap = re.findall(r"X86 UNMAP ok cpu=[0-9]+ vec=14 cr2=0x00000000003b0000 ack=[1-9][0-9]*", text)
    if shared_required and (len(unmap) != 1
            or not unmap[0].startswith(rf"X86 UNMAP ok cpu={len(ids) - 1} ")):
        raise ValueError(f"concurrent-unmap delivery evidence missing: {unmap}")
    if not shared_required and unmap:
        raise ValueError("single-core kernel ran the unmap probe")
    interleaved = [l for l in text.splitlines() if "G1.5: kill user task 'x86user-ap-unmap" in l and "X86 UNMAP" in l]
    # Slice 10: AP LAPIC oneshot honors arm_slice_cap — capped/full TSC ratio must be
    # < 3/4 (cap = slice/4 ⇒ ≈0.2 ideal; observed 0.20–0.34 under TCG because fixed
    # arm/handler/dispatch overhead grows when a low per_pit shortens the slice;
    # a periodic fallback or ignored cap reads ≈0.9–1.3; host load on the HPET tickless
    # path inflated a honored cap to 0.53–0.63, so the threshold moved 1/2 → 3/4).
    oneshot = re.findall(r"X86 AP-ONESHOT ok cpu=([0-9]+) per_pit=[0-9]+ capped_tsc=([0-9]+) full_tsc=([0-9]+) ratio_permille=([0-9]+) pit_capped=[0-9]+ pit_full=[0-9]+", text)
    if shared_required and (len(oneshot) != 1 or int(oneshot[0][0]) != len(ids) - 1
                            or not (0 < int(oneshot[0][3]) < 750) or int(oneshot[0][1]) == 0 or int(oneshot[0][2]) == 0):
        diag = [l for l in text.splitlines() if "cal-diag" in l or l.startswith("X86 FAIL")]
        raise ValueError(f"AP oneshot evidence missing or cap not honored: {oneshot}" + (f" diag: {diag[:2]}" if diag else ""))
    if not shared_required and oneshot:
        raise ValueError("single-core kernel ran the oneshot probe")
    # Slice 11: secondary-core idle backoff — in a 2 s (20 PIT-tick) window with every
    # AP idle, each AP must wake <=6 times (was ~20 at one wake per 100 ms slice), and
    # an IPI-woken task must land in <50 ms (observed 150-330 us under TCG).
    backoff = re.findall(r"X86 IDLE-BACKOFF ok cpu=([0-9]+) window_ticks=([0-9]+) max_ap_ticks=([0-9]+) wake_us=([0-9]+)", text)
    if shared_required and (len(backoff) != 1 or int(backoff[0][0]) != len(ids) - 1
                            or int(backoff[0][1]) < 18 or int(backoff[0][2]) > 6
                            or not (0 < int(backoff[0][3]) < 50_000)):
        raise ValueError(f"idle backoff evidence missing or APs still waking per slice: {backoff}")
    if not shared_required and backoff:
        raise ValueError("single-core kernel ran the idle backoff probe")
    # The user-mode #PF must be the *only* user kill, and the kernel must survive it.
    if shared_required and text.count("G1.5: kill user task 'x86user-ap-unmap") != 1:
        raise ValueError("expected exactly one user-mode fault kill (x86user-ap-unmap)")
    if text.count("EXC panic") != 0:
        raise ValueError("kernel panicked on a user-mode fault")
    for bad in ("X86 UNMAP diag", "X86 WAIT-TIMEOUT"):
        if bad in text:
            raise ValueError(f"diagnostics leaked: {bad}")
    if len(work) != len(ids) + 1:
        raise ValueError(f"missing or duplicate parallel work receipts: {work}")
    for actual, expected in zip(work, expected_work(ids, aps, leaders)):
        if actual != expected:
            raise ValueError(f"bad shard or dot product: got {actual!r}, expected {expected!r}")
    check_batches(queues, ids, stacks, leaders)
    summaries = [line for line in queues if line.startswith("RUNQ ok ")]
    note = [f"X86 NOTE serial interleave x{len(interleaved)} (kern_lock non-mutual: known)"] if interleaved else []
    oneshot_lines = [l for l in text.splitlines() if l.startswith("X86 AP-ONESHOT ok ")]
    backoff_lines = [l for l in text.splitlines() if l.startswith("X86 IDLE-BACKOFF ok ")]
    print("\n".join(survey[:1] + timebase[:1] + lines[:-1] + topo + work + summaries + shared[:1] + shoot[:1] + user[:1] + route[:1] + capmodel[:1] + preempt[:1] + unmap[:1] + oneshot_lines[:1] + backoff_lines[:1] + note + stack[:1] + lines[-1:]))
    return receipts


def boot(args, elf, smp, ids, enabled):
    threads = 2 if "threads=2" in smp else 1
    model = "max,vendor=GenuineIntel" if threads == 2 else "qemu64"
    # fw_cfg 显示帧率注入（切片 14 续）：x86 唯一帧率来源是 `opt/berry/display` 的 `@Hz`
    # ——90 Hz × 4 帧 = 44.4 ms 窗口，钉住 fw_cfg 合并口 selector（一次 outw）→ 解析 →
    # boost 窗口旋钮整链。缺席（无 -fw_cfg）时内核静默零漂，本探针恒注入。
    cmd = [args.qemu, "-machine", "pc,accel=tcg", "-cpu", model, "-smp", smp,
           "-m", "128M", "-display", "none", "-monitor", "none", "-serial", "stdio",
           "-nic", "none", "-no-reboot", "-d", "int", "-kernel", str(elf),
           # display 不带 @Hz（回落 60 非真值）+ form 120 → 融合取 120（33.3 ms）：钉两源融合律
           # （display @90 真值优先的形态见 docs 实证；本探针选融合形态——它是更容易回退的分支）。
           "-fw_cfg", "name=opt/berry/display,string=800x600",
           # 平台形态（x86 caps 覆盖首次接线）：phone/短边 1088/120 Hz/gpu3/power2——钉住
           # `parse_form_str`（tierface 单源）→ `commit_caps_override` 链；此前 x86 从不提交覆盖。
           "-fw_cfg", "name=opt/berry/form,string=phone:1088x1920:120:3:2"]
    serial, trace = bytearray(), bytearray()
    with subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE) as vm, selectors.DefaultSelector() as sel:
        try:
            sel.register(vm.stdout, selectors.EVENT_READ, serial)
            sel.register(vm.stderr, selectors.EVENT_READ, trace)
            def pump_until(done, what, budget_s=None):
                deadline = time.monotonic() + (budget_s if budget_s is not None else args.timeout)
                while not done():
                    events = sel.select(max(0, deadline - time.monotonic()))
                    if not events or time.monotonic() >= deadline:
                        raise ValueError(f"QEMU timeout ({what})")
                    for key, _ in events:
                        data = os.read(key.fd, 65536)
                        if not data:
                            raise ValueError(f"QEMU exited early ({vm.poll()})")
                        key.data.extend(data)
                    if b"FAIL" in serial or b"EXC panic" in serial:
                        tail = serial[-600:].decode(errors="replace")
                        raise ValueError(f"guest reported failure; serial tail: {tail!r}")
                    if len(serial) + len(trace) > 64 << 20:
                        raise ValueError("unexpectedly large QEMU trace")
            # TCG 墙钟随 vCPU 数增长（32 vCPU 的 SCHEDKT 单核窗在宿主负载 ~10 下贴 20s 线）。
            pump_until(lambda: b"X86 ok\n" in serial, "boot", args.timeout + len(ids) // 2)
            # 刀 15：BSP tickless 稳态遥测在 X86 ok 后 ~4 s 才打出；只在 tickless-bsp=1 的构建上等
            #（legacy-bsp-park 回退构建不等），然后 validate 里断言 ≈1/s。
            if enabled and b"tickless-bsp=1" in serial:
                # 遥测相位 = 3×1s 睡 + 1s 采样：smp8 在 TCG + 宿主负载下墙钟拉长到贴 20s 线
                #（实测出字途中被截断），按 vCPU 数放宽。
                pump_until(lambda: b"X86 BSP-TICKLESS ticks_per_s=" in serial and serial.rstrip().endswith(b"hpet"),
                           "bsp-tickless telemetry", args.timeout + 2 * len(ids))
        except ValueError as e:
            # A timeout with an empty serial means QEMU never got to the guest
            # (host-side startup stall), not a kernel hang — say which.
            if "QEMU timeout" in str(e):
                have = len(serial)
                last = serial[-300:].decode(errors="replace") if have else ""
                raise ValueError(f"{e}; serial bytes={have}; tail: {last!r}") from None
            # PROBE_X86_FAIL_LOG=1：失败时把完整串口落盘（默认关——不占盘；排障时开）。
            if os.environ.get("PROBE_X86_FAIL_LOG"):
                path = f"/private/tmp/probe-x86-fail-{smp.replace(',', '_')}-{int(time.time())}.log"
                with open(path, "wb") as fh:
                    fh.write(serial)
                raise ValueError(f"{e}; serial dumped to {path}") from None
            raise
        finally:
            # Drain outstanding stderr before checking the last PONG. Terminate
            # only our own Popen child, never other QEMU sessions on the host.
            if vm.poll() is None:
                vm.terminate()
            try:
                out, err = vm.communicate(timeout=3)
            except subprocess.TimeoutExpired:
                vm.kill()
                out, err = vm.communicate()
            serial.extend(out)
            trace.extend(err)
            if b"X86 ok\n" not in serial:
                print((serial[-2048:] or trace[-1024:]).decode(errors="replace"))
    if vm.returncode not in (0, -signal.SIGTERM):
        raise ValueError(f"unexpected QEMU exit: {vm.returncode}")
    try:
        pairs, bells = validate(serial, trace, ids, enabled, threads)
    except ValueError as e:
        if os.environ.get("PROBE_X86_FAIL_LOG"):
            path = f"/private/tmp/probe-x86-fail-{smp.replace(',', '_')}-{int(time.time())}.log"
            with open(path, "wb") as fh:
                fh.write(serial)
            raise ValueError(f"{e}; serial dumped to {path}") from None
        raise
    print(f"PASS {'pvh-smp' if enabled else 'default'} -smp {smp} "
          f"QEMU e3/e4={pairs} pairs e5={bells}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kernel", type=Path)
    parser.add_argument("--default", type=Path, help="also check a feature-off kernel at 1/4 vCPUs")
    parser.add_argument("--qemu", default=os.environ.get("QEMU", "qemu-system-x86_64"))
    parser.add_argument("--extended", action="store_true", help="also boot 16 and 32 vCPUs")
    parser.add_argument("--only", default="", help="run just the -smp string(s) matching this (comma-separated; implies --extended case list)")
    # 20 s：smp8 在 TCG + 宿主负载下贴着旧线（2026-11 两次墙钟超时都停在 SCHEDKT 单核窗），
    # 且刀 15 后每个 tickless 构建多等 ~4 s 稳态遥测（BSP-TICKLESS）。
    parser.add_argument("--timeout", type=int, default=20, help="seconds per boot phase (boot, then telemetry)")
    args = parser.parse_args()
    if args.timeout <= 0:
        parser.error("timeout must be positive")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    signal.signal(signal.SIGHUP, signal.default_int_handler)
    try:
        if args.default:
            for smp, ids in (CASES[0], CASES[2]):
                boot(args, args.default, smp, ids, False)
        cases = CASES + (SMT + EXTENDED if args.extended else [])
        if args.only:
            want = {x.strip() for x in args.only.split(",") if x.strip()}
            cases = [c for c in CASES + SMT + EXTENDED if c[0] in want]
            if not cases:
                parser.exit(2, f"probe-x86-smp: --only matched no case ({sorted(want)})\n")
        for smp, ids in cases:
            boot(args, args.kernel, smp, ids, True)
    except (OSError, ValueError) as exc:
        parser.exit(1, f"probe-x86-smp: FAIL -smp {smp}: {exc}\n")


if __name__ == "__main__":
    main()
