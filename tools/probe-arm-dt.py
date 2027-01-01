#!/usr/bin/env python3
"""Boot real virt DTs and synthetic sparse/OPP descriptions via opt/berry/dtb.
The DT tests the control plane only. QEMU's physical CPUs remain Cortex-A72.
"""
import argparse
import os
from pathlib import Path
import re
import runpy
import signal
import subprocess as sp
import tempfile

probe = runpy.run_path(str(Path(__file__).with_name('probe-arm-topology.py')))
# emface::tier_from_max_cap boundaries (K2 刀 g: Little <= 460): count how many a capacity exceeds → tier.
TIERS = (460, 700, 920)
qemu = os.environ.get('QEMU_ARM', 'qemu-system-aarch64')


def synthetic(ids, broken, battery_mwh=None):
    # Place cpu@0 last, scramble physical affinities, and disable CPU1.
    # Logical slots 0,1 are modelled as SMT siblings, not a measured SMT CPU.
    clauses = []
    for j in [*range(1, len(ids)), 0]:
        reg = ids[j]
        group = min(j // 2, 3)
        # per-cluster idle tables: the top-capacity domain's cores list only cluster-sleep (big cores
        # skip core retention), everyone else lists both — real big.LITTLE DTs often differ per cluster.
        top_group = min((len(ids) - 1) // 2, 3)
        idle_list = '&cluster_sleep' if group == top_group else '&core_sleep &cluster_sleep'
        clauses.append(f'''c{j}: cpu@{reg:x} {{ device_type = "cpu"; reg = <{reg}>;
                capacity-dmips-mhz = <1024>; operating-points-v2 = <&d{group}>;
            cpu-idle-states = <{idle_list}>; }};''')
    tables = []
    for j, mhz in enumerate([1000, 1500, 2000, 3000]):
        hz = mhz * 1_000_000
        if broken and j == 1:
            hz = 250_000_000  # duplicates the other OPP; entire model must be discarded
        # Power scales with the domain so the energy model can tell clusters apart (a big.LITTLE
        # truth: the big cluster's floor costs more than the little cluster's peak-tier OPP).
        # Quadratic with the domain index: big clusters burn disproportionately more per unit work at
        # high util (a linear model ties every domain at the top OPP — EAS then keeps prev, which is
        # correct for that EM but tells us nothing about placement; the mid-util probe caught this).
        hi_uw, lo_uw = 150_000 * (j + 1) ** 2, 4_500 * (j + 1) ** 2
        tables.append(f'''d{j}: opp-table-{j} {{ compatible = "operating-points-v2"; opp-shared;
            opp-high {{ opp-hz = /bits/ 64 <{hz}>; opp-microwatt = <{hi_uw}>; }};
            opp-low {{ opp-hz = /bits/ 64 <250000000>; opp-microwatt = <{lo_uw}>; }};
        }};''')
    # K3 刀 2a: a simple-battery root child (3.5 Wh phone) — the DT-only power path, no fw_cfg form.
    battery = '' if battery_mwh is None else (f'battery {{ compatible = "simple-battery"; '
                                              f'energy-full-design-microwatt-hours = <{battery_mwh * 1000}>; }};')
    # cpu-map: thread1 only when a second cpu exists (solo case = 1 online CPU, no SMT sibling).
    cmap = 'cpu-map { cluster0 { core0 { thread0 { cpu = <&c0>; };' + (' thread1 { cpu = <&c1>; };' if len(ids) > 1 else '') + ' }; }; };'
    # K3 刀 2b: arm,idle-state nodes (shallow core retention, deep cluster sleep) under /cpus.
    idle = '''idle-states {
        core_sleep: core-sleep { compatible = "arm,idle-state"; arm,psci-suspend-param = <0x00100000>;
            entry-latency-us = <50>; exit-latency-us = <100>; min-residency-us = <300>; local-timer-stop; };
        cluster_sleep: cluster-sleep { compatible = "arm,idle-state"; arm,psci-suspend-param = <0x40000001>;
            entry-latency-us = <300>; exit-latency-us = <400>; min-residency-us = <1500>; local-timer-stop; };
    };'''
    return '''/dts-v1/;
/ { psci { compatible = "arm,psci-1.0"; method = "hvc"; };
    firmware { scmi { compatible = "arm,scmi", "arm,scmi-smc-param"; arm,smc-id = <0xc2000010>; shmem = <0x01>; protocol@13 { compatible = "arm,scmi-perf"; }; }; };
    cpus { #address-cells = <1>; #size-cells = <0>;
    ''' + cmap + '''
    cpu@1 { device_type = "cpu"; reg = <1>; status = "disabled"; };
    ''' + '\n'.join(clauses) + idle + ' };\n' + '\n'.join(tables) + battery + ' };\n'


def run(kernel, root, gic, count, case, lockdep):
    base = ['-cpu', 'cortex-a72', '-smp', str(count), '-m', '128M', '-display', 'none', '-monitor', 'none']
    # QEMU_ACCEL=hvf|tcg pins the accelerator (same knob as justfile's ACCEL); unset = QEMU default.
    base += ['-accel', os.environ['QEMU_ACCEL']] if os.environ.get('QEMU_ACCEL') else []
    machine = f'virt,gic-version={gic}'
    tree = root / 'tree.dtb'
    if case == 'native':
        raw = root / 'virt.dtb'
        sp.run([qemu, *base, '-machine', f'{machine},dumpdtb={raw}'], check=True, timeout=10)
        sp.run(['dtc', '-qq', '-I', 'dtb', '-O', 'dtb', '-o', str(tree), str(raw)], check=True)
        raw.unlink()
        ids = [int(sp.check_output(['fdtget', '-tx', str(tree), f'/cpus/cpu@{i}', 'reg']).split()[-1], 16) for i in range(count)]
        # Native virt has no capacity-dmips-mhz: cores fall back to the MIDR table (K2 刀 d).
        # The probe pins -cpu cortex-a72 and both TCG and hvf present that model's MIDR
        # (0x410fd083) to the guest → 750 for every core.
        caps = [750] * count
        domains = 0
        # The placeholder EM (cap 1024) tiers by min(EM cap, first-core capacity) (K2 刀 e):
        # the A72 model's 750 → Big(2), not Prime.
        pm = f'{(1<<count)-1}:{sum(caps[0] > v for v in TIERS)}:1024:250000:1000000:;'
        peers = 0
    else:
        ids = [0] if case == 'solo' else ([0, 7, 2, 4] if gic == 2 else [0, 0x10f, 2, 0x100, 4, 0x103, 0x105, 3])
        broken = case == 'bad-opp'
        battery = 3500 if case == 'battery' else None
        sp.run(['dtc', '-qq', '-I', 'dts', '-O', 'dtb', '-o', str(tree)], input=synthetic(ids, broken, battery).encode(), check=True)
        domains = 0 if broken else (1 if case == 'solo' else len(ids)//2)
        caps = [1024] * len(ids) if broken else ([1024] if case == 'solo' else ([682,682,1024,1024] if gic == 2 else [341,341,512,512,682,682,1024,1024]))
        # domain mask: solo = the lone CPU; otherwise SMT pairs (2 CPUs per domain)
        pm = 'none' if broken else ''.join(f'{(1 if case == "solo" else 3<<(2*i))}:{sum(caps[2*i]>v for v in TIERS)}:{caps[2*i]}:250000:{khz}:'+';' for i,khz in enumerate([1000000,1500000,2000000,3000000][:domains]))
        peers = 0 if case == 'solo' else 2
    n = len(ids)
    assert tree.stat().st_size <= 65536
    args = [qemu, *base, '-machine', machine, '-serial', 'stdio', '-kernel', str(kernel), '-fw_cfg', f'name=opt/berry/dtb,file={tree}']
    # Synthetic hetero trees also ask the kernel for the EAS placement probe (EASDT line below).
    if case != 'native':
        args += ['-fw_cfg', 'name=opt/berry/easdt,string=1']
    # Use the same bounded boot verifier, tee just the bytes that passed through it.
    log = bytearray()
    verify = probe['verify']
    with sp.Popen(args, stdin=sp.DEVNULL, stdout=sp.PIPE, stderr=sp.STDOUT) as vm:
        try:
            # 40 s fits hvf; TCG boots (ktest included) need more — QEMU_PROBE_TIMEOUT overrides.
            verify(vm.stdout, n, int(os.environ.get('QEMU_PROBE_TIMEOUT', '40')), lockdep, capture=log)
        finally:
            vm.terminate()
            try:
                vm.wait(timeout=3)
            except sp.TimeoutExpired:
                vm.kill()
                vm.wait()
            text = log.decode(errors='replace')
            print('GIC', gic, case, [line for line in text.splitlines() if 'CPU-DT' in line or line.startswith('caps battery') or line.startswith('EASDT') or line.startswith('IDLEDT')], flush=True)
            dump = os.environ.get('PROBE_DUMP')
            if dump:
                Path(dump).write_text(text)
    targets = [(int(i), int(aff, 16) & 0xff00ffffff) for i,aff in re.findall(r'SMP: sec up cpu=(\d+) el=\S+ mpidr=(\S+)', text)]
    assert targets == list(enumerate(ids))[1:], targets
    assert f'CPU-DT slots={n} opp_domains={domains} smt_threads={peers}' in text
    expected = f'CPU-DT live={(1<<n)-1} caps=' + ','.join(map(str,caps)) + f' peers0={peers} pm={pm}'
    assert expected in text.splitlines(), expected
    # K3 刀 2a: the DT battery reaches the power classifier only when the node is in the tree.
    bat_lines = [line for line in text.splitlines() if line.startswith('caps battery_mwh=')]
    assert bat_lines == (['caps battery_mwh=3500'] if case == 'battery' else []), bat_lines
    # EAS on the real topology: heavy work must land in the top-capacity domain, light work (with its
    # previous CPU pinned in the top domain) must migrate down to the lowest-capacity domain.
    if case == 'native':
        assert 'EASDT' not in text and 'IDLEDT' not in text and 'CPU-DT idle_states=' not in text
    else:
        # K3 刀 2b: the boot CPU's cpu-idle-states reach the C-state registry (2 DT states + implicit WFI).
        assert 'PSCI dt method=hvc conduit=hvc' in text.splitlines(), 'psci method line'
        assert 'SCMI dt protocols=1 perf=1 smc-id=00000000c2000010' in text.splitlines(), 'scmi line'
        # 闸门关（无 fw_cfg opt/berry/scmi）：真板 glue 必须静默，不得打失败行、不得碰 EM。
        assert 'SCMI boot probe failed' not in text and 'SCMI perf domains=' not in text, 'scmi gate must stay silent'
        idle_lines = [line for line in text.splitlines() if line.startswith('CPU-DT idle_states=')]
        # Boot cluster (full 2-state table) is the global table; the top domain's cores form a second
        # cluster table (cluster-sleep only) registered under their CPU mask (kernel numbering: boot=0,
        # then document order). Expect 'groups=2 mask=<m>' except solo (one cluster).
        top_j = [j for j in range(len(ids)) if min(j // 2, 3) == min((len(ids) - 1) // 2, 3)]
        top_mask = 0
        for j in top_j:
            cpu_no = 0 if j == 0 else (j if j < len(ids) else 0)  # boot is c0; others keep their j
            top_mask |= 1 << cpu_no
        # solo: the lone CPU is the top cluster → its list is cluster-sleep only (1 state, one group).
        want = 'CPU-DT idle_states=1 groups=1' if n == 1 else f'CPU-DT idle_states=2 groups=2 mask={top_mask}'
        assert idle_lines == [want], (idle_lines, want)
        # The registered DT ladder drives the governor after boot: 3 ms timer → cluster-sleep (depth 2),
        # where the default ARM ladder (C3 residency 2.5 ms) would pick depth 3.
        idledt = [line for line in text.splitlines() if line.startswith('IDLEDT ok')]
        # solo's global table is WFI + cluster-sleep (1.5 ms residency) → 3 ms timer picks depth 1.
        # depth-1 power_state is the DT's arm,psci-suspend-param passed through verbatim:
        # solo's global table = WFI + cluster-sleep (0x40000001), others = WFI + core-sleep (0x00100000) first.
        want_idle = f'IDLEDT ok n=2 d3ms=1 ps1={0x40000001}' if n == 1 else f'IDLEDT ok n=3 d3ms=2 ps1={0x00100000}'
        assert idledt == [want_idle], (idledt, want_idle)
        # The top-capacity CPU reads its cluster table (WFI + cluster-sleep only: n=2, 3 ms → depth 1)
        # through the same consumer face the idle loop uses.
        clus = [line for line in text.splitlines() if line.startswith('IDLEDT cluster ')]
        # bad-opp has no EM → the probe returns at 'EASDT skip' before the cluster line.
        # the big cluster's depth-1 is cluster-sleep (0x40000001).
        want_clus = [] if case == 'bad-opp' else [f'IDLEDT cluster cpu={n - 1} n=2 d3ms=1 ps1={0x40000001}']
        assert clus == want_clus, (clus, want_clus)
        easdt = [line for line in text.splitlines() if line.startswith('EASDT')]
        if case == 'bad-opp':
            assert easdt == ['EASDT skip'], easdt   # model discarded → no EM → EAS has no basis
        else:
            # The no-work fixture is installed after ktest, before the parallel gate. An
            # old synthetic EWMA on CPU0 can otherwise change the first domain's OPP.
            samples = [line for line in text.splitlines() if line.startswith('CPU-DT inputs ')]
            assert len(samples) == 1, samples
            fields = re.fullmatch(r'CPU-DT inputs reserved=0 duty/heat/freq=([0-9/,]+)', samples[0])
            assert fields, samples
            inputs = [tuple(map(int, item.split('/'))) for item in fields[1].split(',')]
            # TCG fixture has no external DVFS driver. Ktest's synthetic /4 scale
            # must not leak into a sparse CPU's first real frequency sample.
            assert inputs == [(0, 0, 1024)] * n, inputs
            assert len(easdt) == 1 and easdt[0].startswith('EASDT ok big='), easdt
            m = re.fullmatch(r'EASDT ok big=(\d+)/(\d+) mid=(\d+)/(\d+) little=(\d+)/(\d+) burst=(\d+)/(\d+)', easdt[0])
            assert m, easdt
            b, bcap, md, mcap, l, lcap, bu, bucap = map(int, m.groups())
            assert bucap == max(caps), easdt   # same 400 with latency_sensitive + epp_perf → top domain
            assert bcap == max(caps) and lcap == min(caps), easdt
            assert (caps[b], caps[l]) == (bcap, lcap), (easdt, caps)
            # mid (util 400) lands in the smallest domain that fits: demand*1024 <= cap*819 (EAS fits law).
            fit = min(c for c in sorted(set(caps)) if c * 819 >= 400 * 1024)
            assert (mcap, caps[md]) == (fit, fit), (easdt, fit)
            assert b != l or n == 1, easdt   # solo: only one CPU to pick
    print('PASS',case,'vcpus=',count,'online=',n,'affinities=',ids, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('kernel', type=Path)
    parser.add_argument('--lockdep', action='store_true')
    args = parser.parse_args()
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, signal.default_int_handler)
    with tempfile.TemporaryDirectory(prefix='berry-dt-') as temp:
        cases = [(2,2,'solo'), (2,8,'sparse'), (2,8,'battery'), (3,32,'sparse'), (3,32,'native'), (3,17,'native'), (2,8,'bad-opp')]
        # PROBE_CASES=sparse,battery trims the matrix (slow TCG boots).
        only = set(os.environ.get('PROBE_CASES', '').split(',')) - {''}
        for gic,count,case in cases:
            if not only or case in only:
                run(args.kernel, Path(temp), gic, count, case, args.lockdep)
