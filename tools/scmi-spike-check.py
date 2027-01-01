#!/usr/bin/env python3
"""真板 SCMI spike 日志对拍器（runbook ②/③ 的机器化）。

用法：python3 tools/scmi-spike-check.py <serial.log>
退出码：0 = 全序对上；2 = 闸门关（没有 boot probe 行，只有 DT 行——真板先查 cmdline）；3 = 失败行（打印原因）；
       1 = 用法/文件错。只读、零产物。
"""
import re
import sys

DT_LINE = re.compile(r"^SCMI dt protocols=(\d+) perf=(\d) smc-id=([0-9a-f]{16}|none)$")
OK_LINE = re.compile(r"^SCMI perf domains=(\d+)/(\d+) sys_max_khz=([0-9a-f]+)$")
FAIL_LINE = re.compile(r"^SCMI boot probe failed: (.+)$")
PSCI_LINE = re.compile(r"^PSCI dt method=(hvc|smc|none) conduit=(hvc|smc)$")
EAS_LINE = re.compile(r"^EASDT ok ")


def main(path: str) -> int:
    try:
        with open(path, "rb") as f:
            text = f.read().decode("utf-8", "replace")
    except OSError as e:
        print(f"cannot read {path}: {e}")
        return 1
    lines = text.replace("\r", "").split("\n")
    dt = next((DT_LINE.match(l) for l in lines if DT_LINE.match(l)), None)
    if dt is None:
        print("no 'SCMI dt …' line: platform not installed from DT (or log truncated)")
        return 1
    n, perf, smc = int(dt.group(1)), int(dt.group(2)), dt.group(3)
    psci = next((PSCI_LINE.match(l) for l in lines if PSCI_LINE.match(l)), None)
    if psci is None:
        print("WARN: no 'PSCI dt method=… conduit=…' line")
    else:
        print(f"psci: method={psci.group(1)} conduit={psci.group(2)}")
    if perf != 1:
        print(f"dt: {n} protocol(s), no PERF → SCMI perf chain cannot run")
        return 3
    if smc == "none":
        print("dt: no arm,smc-id → no SMC transport")
        return 3
    fnid = int(smc, 16)
    print(f"dt: protocols={n} perf=1 smc-id={smc} ({'64-bit form' if fnid >> 30 & 1 else '32-bit form: shmem must sit < 2^44'})")
    fail = next((FAIL_LINE.match(l) for l in lines if FAIL_LINE.match(l)), None)
    if fail:
        print(f"boot probe FAILED: {fail.group(1)}")
        return 3
    ok = next((OK_LINE.match(l) for l in lines if OK_LINE.match(l)), None)
    if ok is None:
        print("gate closed (no boot probe line): add 'berry,scmi-probe' to /chosen/bootargs (or fw_cfg opt/berry/scmi=1)")
        return 2
    reg, tot, sysmax = int(ok.group(1)), int(ok.group(2)), ok.group(3)
    print(f"probe: domains registered {reg}/{tot}, sys_max_khz=0x{sysmax}")
    eas = any(EAS_LINE.match(l) for l in lines)
    print(f"eas: {'EASDT line present (EM consumed)' if eas else 'no EASDT line (EM/拓扑链未走到)'}")
    if reg == 0 or reg < tot:
        print("partial registration: some domains skipped (see 'not in firmware list' / discovery errors above)")
        return 3
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        print(__doc__)
        sys.exit(1)
    sys.exit(main(sys.argv[1]))
