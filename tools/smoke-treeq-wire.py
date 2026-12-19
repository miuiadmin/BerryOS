#!/usr/bin/env python3
"""Tree-query wire production-form EFI smoke.

The guest is booted with ``etc/tree-query`` containing ``b'1'`` and the
production ``noktest=1`` fw_cfg key.  The data disk is deliberately created
without ``GUI8.SMK``.  No GUI8 semantic-test path is enabled.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import runpy
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
_desktop = runpy.run_path(str(TOOLS / "smoke-desktop-rt.py"))
require = _desktop["require"]
command = _desktop["command"]

RE_LAUNCH = re.compile(rb"LAUNCH ok(?:\r?\n|$)")
RE_ADJUST = re.compile(rb"eco: tadj node=([1-9][0-9]*) delta=1 status=(ok|signature-required)")
RE_TREE = re.compile(rb"eco: tq seq=([1357]) tree=([123]) frame=([0-9]+) entries=([0-9]+)")
RE_SMALL = re.compile(rb"eco: tq seq=2 small required=([0-9]+) unchanged")


def _markers(data: bytes):
    clean = data.replace(b"\r", b"")
    # 调度器单字符与提示符可能无换行。只去除首个完整 tq 前缀之前的噪声，
    # 尾随内容保留给 fullmatch 拒收，同一行两个回执也不能合为一个。
    return [line[line.index(b"eco: tq "):] if b"eco: tq " in line else line
            for line in clean.splitlines()]


def verify(data: bytes, log: Path | str = Path("treeq-wire.log"), *, activate=False,
           adjust=False, signed_node=None) -> dict:
    """Verify the ordered production wire receipts and capacity contract."""
    require(not (activate and adjust), f"{log}: conflicting action modes")
    require(adjust or b"tadj" not in data, f"{log}: unexpected Adjust output")
    has_action = activate or adjust
    # Inspect the original lines before _markers strips scheduler noise.
    # An action and a query receipt on one line are not a valid prefix.
    for line in data.replace(b"\r", b"").splitlines():
        if b"ta node=" in line:
            require(line.count(b"ta node=") == 1 and b"eco: tq " not in line,
                    f"{log}: merged action receipt")
    lines = _markers(data)
    bad = (b"SEMTREE", b"SEMDISPATCH", b"eco: tq error", b"PANIC", b"panic")
    require(not any(token in data for token in bad), f"{log}: forbidden marker")
    launch = [i for i, line in enumerate(lines) if RE_LAUNCH.search(line)]
    require(len(launch) == 1, f"{log}: LAUNCH ok count {len(launch)}")
    prod = [i for i, line in enumerate(lines) if line.endswith(b"eco: tq prod armed")]
    require(len(prod) == 1 and prod[0] <= launch[0], f"{log}: prod armed ordering")
    # 仅允许进入查询前内核既有的 user_rogue_ptr 故意故障，其他异常一律拒收。
    faults = [i for i, line in enumerate(lines) if b"EXCEPTION" in line]
    if faults:
        require(len(faults) == 1 and faults[0] < prod[0] and
                b"G1.5: kill user task 'user_rogue_ptr'" in lines[faults[0]:prod[0]],
                f"{log}: unexpected guest fault")
    seq_lines = [i for i, line in enumerate(lines) if line.startswith(b"eco: tq seq=")]
    require(len(seq_lines) == (4 if has_action else 3), f"{log}: seq receipt count {len(seq_lines)}")
    trees = []
    small = []
    done = []
    for i, line in enumerate(lines):
        if line.startswith(b"eco: tq seq="):
            require(RE_TREE.fullmatch(line) or RE_SMALL.fullmatch(line),
                    f"{log}: malformed/unknown seq receipt {line!r}")
        m = RE_TREE.fullmatch(line)
        if m:
            trees.append((i, int(m.group(1)), int(m.group(2)), int(m.group(3)), int(m.group(4))))
        m = RE_SMALL.fullmatch(line)
        if m:
            small.append((i, int(m.group(1))))
        if line.endswith(b"eco: tq done"):
            done.append(i)
    require(len(trees) == (3 if has_action else 2), f"{log}: tree receipt count {len(trees)}")
    require(len(small) == 1 and len(done) == 1, f"{log}: small/done count")
    t1, t3 = trees[:2]
    require((t1[1], t1[2]) == (1, 1) and (t3[1], t3[2]) == (3, 2), f"{log}: sequence ids")
    require(launch[0] < t1[0] < small[0][0] < t3[0] < done[0], f"{log}: receipt order")
    require(1 < t1[3] < t3[3], f"{log}: frames must be positive/increasing")
    # 默认 EFI 夹具的桌面固定为 14 条；客户端退出成功并回收后才允许 done。
    require(t1[4] == t3[4] == 14, f"{log}: expected 14 entries per snapshot")
    client = [i for i, line in enumerate(lines) if b"berryctl: tree-query done" in line]
    require(len(client) == 1 and lines[client[0]].endswith(b"berryctl: tree-query done rounds=3 probe=103"),
            f"{log}: wrong client or probe capacity")
    require(t3[0] < client[0] < done[0], f"{log}: berryctl completion order")
    required = small[0][1]
    require(required == t1[4] * 52, f"{log}: required={required} expected={t1[4] * 52}")
    result = {
        "schema": "berry.treeq-arm.v1",
        "client": "berryctl",
        "roundtrips": 3,
        "route": "dedicated-stdin-slot+channel+vmo",
        "seq_roundtrips": 3,
        "frames": [t1[3], t3[3]],
        "entries": {"tree1": t1[4], "tree2": t3[4]},
        "capacity_check": {"capacity": 103, "unchanged": True, "required": required, "formula": "N*52", "ok": True},
        "production_form": True,
        "launch": "LAUNCH ok",
    }

    actions = [line for line in lines if b"ta node=" in line]
    if adjust:
        require(not actions and signed_node is not None, f"{log}: unexpected Activate or missing signed node")
        # Probe signs node zero, which is never a valid desktop target.
        probe = signed_node == 0
        receipts = [(i, line) for i, line in enumerate(lines) if b"eco: tadj" in line]
        require(len(receipts) == data.count(b"eco: tadj") == 2, f"{log}: Adjust receipt count")
        (action_i, action), (page_i, page) = receipts
        match = RE_ADJUST.search(action)
        require(match and match.end() == len(action), f"{log}: malformed Adjust action")
        node = int(match[1])
        require(node <= 0xffffffff and (probe or node == signed_node), f"{log}: Adjust target mismatch")
        require(match[2] == (b"signature-required" if probe else b"ok"), f"{log}: Adjust status")
        require(page.endswith(b"eco: tadj page=0->0" if probe else b"eco: tadj page=0->1"),
                f"{log}: Adjust page transition")
        after = trees[2]
        require(after[1:3] == (5, 3) and after[3] > t3[3] and 0 < after[4] <= 40,
                f"{log}: missing post-Adjust frame")
        guest = [(i, line) for i, line in enumerate(lines) if b"launcher: tadj" in line]
        code = b"SignatureRequired" if probe else b"Ok"
        require(len(guest) == 1 and data.count(b"tadj") == 3 and
                guest[0][1].endswith(b"launcher: tadj node=" + match[1] + b" " + code),
                f"{log}: launcher Adjust identity/status")
        require(launch[0] < guest[0][0] < after[0] and t3[0] < action_i < after[0] < page_i < client[0],
                f"{log}: Adjust sequence")
        result.update(schema="berry.sema2.v3", adjust=True, node_id=node, signed_node=signed_node,
                      delta=1, status=match[2].decode(), roundtrips=5, seq_roundtrips=5,
                      execution_evidence={"before_page": 0, "after_page": 0 if probe else 1,
                                          "before_frame": t3[3], "after_frame": after[3]})
        result["frames"].append(after[3])
        result["entries"]["tree3"] = after[4]
        return result
    if not activate:
        require(not actions, f"{log}: unexpected action in read-only session")
        return result
    # 客户端 stdout 经监督进程转发，跨进程行序可能交错；分别核验每端顺序及身份。
    guest = [line.split(b"launcher: ta node=")[-1] for line in actions if b"launcher: ta node=" in line]
    cli = [line.split(b"eco: ta node=")[-1] for line in actions if b"eco: ta node=" in line]
    require(len(actions) == 6 and len(guest) == len(cli) == 3, f"{log}: action count")
    ids = []
    for i, (code, name) in enumerate([(b"NoSuchNode", b"no-such-node"), (b"NotActivate", b"not-activate"), (b"ok", b"ok")]):
        node, _, status = guest[i].partition(b" ")
        require(node.isdigit() and 0 < int(node) <= 0xffffffff and status == code and
                cli[i] == node + b" status=" + name, f"{log}: action identity/status {i}")
        ids.append(int(node))
    require(ids[0] == 0xffffffff and len(set(ids)) == 3, f"{log}: invalid targets")
    after = trees[2]
    require(after[1:3] == (7, 3) and after[3] > t3[3] and 0 < after[4] <= 40,
            f"{log}: missing new presented frame")
    ci = [i for i, line in enumerate(lines) if b"eco: ta node=" in line]
    gi = [i for i, line in enumerate(lines) if b"launcher: ta node=" in line]
    require(t3[0] < ci[0] < ci[2] < after[0] < client[0] and launch[0] < gi[0] < gi[2] < after[0],
            f"{log}: action sequence")
    # 复查查询本身也会 invalidate；另验真实应用装配，不能用查询重绘冒充点击。
    require(any(re.search(rb"eco: app CONTACTS it (?:[0-9a-fA-F]{2}|--)\Z", line)
                for line in lines[gi[2]+1:done[0]]),
            f"{log}: missing post-action CONTACTS launch")
    result.update(schema="berry.sema2.v1", activate=True, node_id=ids[2], status="ok",
                  execution_evidence={"app": "CONTACTS", "before_frame": t3[3], "after_frame": after[3]},
                  roundtrips=7, seq_roundtrips=7, frames=[t1[3], t3[3], after[3]],
                  rejected=["no-such-node", "not-activate"])
    result["entries"]["tree3"] = after[4]
    return result


def sign_adjust(tmp: Path, key: bytes, node: int) -> tuple[bytes, bytes]:
    # OpenSSL's one-shot Ed25519 signer needs a seekable message, not a key file.
    msg = tmp / "adjust.msg"
    msg.write_bytes(b"BerryAdjust-v1:\x00TA2\x01" + struct.pack("<III", 4, node, 1))
    der = subprocess.check_output(["openssl", "pkey", "-pubout", "-outform", "DER"], input=key)
    prefix = bytes.fromhex("302a300506032b6570032100")  # Ed25519 SubjectPublicKeyInfo
    require(der.startswith(prefix) and len(der) == len(prefix) + 32, "invalid Ed25519 public key")
    sig = subprocess.check_output(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", "/dev/stdin",
                                   "-in", str(msg)], input=key)
    require(len(sig) == 64, "invalid Ed25519 signature length")
    return der[len(prefix):], sig


def boot(args, tmp: Path, log: Path, *, signed=None) -> list[str]:
    gui = runpy.run_path(str(TOOLS / "gui8-smoke.py"))
    files = {"tree-query": b"1"}
    if args.activate:
        files["tree-activate"] = b"1"
    elif args.adjust:
        pk, sig = signed
        files.update({"tree-activate": b"2", "trust-pk": pk, "tree-adjust.sig": sig})
    additions = []
    for name, contents in files.items():
        path = tmp / name
        path.write_bytes(contents)
        additions.extend(["--add", f"etc/{name}={path}"])
    cpio = tmp / "rootfs-treeq.cpio"
    subprocess.run(
        [sys.executable, "-B", str(TOOLS / "cpio_filter.py"), "rootfs.cpio", str(cpio),
         *additions], cwd=ROOT, check=True)
    host = command("just", "--evaluate", "host")
    mkimage = TOOLS / "mkimage/cargo-target" / host / "release/mkimage"
    image = tmp / "treeq-wire.img"
    args.image = image
    subprocess.run(
        [str(mkimage), str(image), "--gpt", "--efi", "bootloader/berryboot/out/BERRYBOOT.EFI",
         "--hello", "bootloader/berryboot/hello.txt", "--kernel", command("bash", "tools/paths.sh", "kernel"),
         "--initrd", str(cpio), "--size-mib", "96"], cwd=ROOT, check=True)
    disk = tmp / "data.img"
    gui["create_data_disk"](disk, with_smoke=False)
    nvram = tmp / "vars.fd"
    shutil.copyfile(args.vars, nvram)
    cmd = gui["qemu_command"](args, disk, nvram, tmp / "qmp", log)
    noktest = tmp / "noktest"
    noktest.write_bytes(b"1")
    cmd += ["-fw_cfg", "name=opt/berry/noktest,file=" + str(noktest).replace(",", ",,")]
    if args.accel == "hvf":
        cmd[cmd.index("cortex-a72")] = "host"
    cmd += ["-accel", args.accel]
    log.write_bytes(b"")
    vm = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + args.timeout
        while time.monotonic() < deadline:
            data = log.read_bytes()
            if b"eco: tq done\n" in data or b"KERNEL PANIC" in data or b"eco: tq error" in data:
                break
            require(vm.poll() is None, f"QEMU exited early: {log}")
            time.sleep(0.25)
        else:
            raise TimeoutError(f"tree-query done not seen: {log}")
    finally:
        if vm.poll() is None:
            vm.terminate()
            try:
                vm.wait(timeout=10)
            except subprocess.TimeoutExpired:
                vm.kill(); vm.wait()
    return cmd


def run_case(args, tmp, log, *, signed=None, signed_node=None):
    cmd = boot(args, tmp, log, signed=signed)
    log.with_suffix(".cmd.txt").write_text(" ".join(cmd) + "\n", encoding="utf-8")
    data = log.read_bytes()
    result = verify(data, log, activate=args.activate, adjust=args.adjust, signed_node=signed_node)
    result["sha256"] = hashlib.sha256(data).hexdigest()
    return result


def run_adjust(args, tmp, log):
    probe_dir = tmp / "probe"
    probe_dir.mkdir()
    key = subprocess.check_output(["openssl", "genpkey", "-algorithm", "ED25519"])
    try:
        probe = run_case(args, probe_dir, log.with_name("treeq-wire-rejected.log"),
                         signed=sign_adjust(probe_dir, key, 0), signed_node=0)
        node = probe["node_id"]
        signed = sign_adjust(tmp, key, node)
    finally:
        del key
    result = run_case(args, tmp, log, signed=signed, signed_node=node)
    result["rejected"] = [probe["status"]]
    result["signature_gate"] = {"mode": 2, "wrong_node_rejected": True, "algorithm": "Ed25519"}
    result["probe"] = probe
    return result


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--activate", action="store_true", help="仅在临时 EFI 盘显式授权 SEM-A2 点击")
    mode.add_argument("--adjust", action="store_true", help="两次启动，验证错节点签名被拒及正确签名翻页")
    ap.add_argument("--output", type=Path, required=True)
    ap.add_argument("--timeout", type=float, default=300)
    ap.add_argument("--accel", choices=("tcg", "hvf"), default="tcg")
    ap.add_argument("--qemu", default="qemu-system-aarch64")
    ap.add_argument("--code", default=os.environ.get("AAVMF_CODE", "/opt/homebrew/share/qemu/edk2-aarch64-code.fd"))
    ap.add_argument("--vars", default=os.environ.get("AAVMF_VARS", "/opt/homebrew/share/qemu/edk2-arm-vars.fd"))
    args = ap.parse_args()
    out = args.output.resolve(); out.mkdir(parents=True, exist_ok=True)
    log = out / "treeq-wire.log"; report = out / "treeq-wire.json"
    report.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(prefix="tqw-", dir="/tmp") as td:
        result = (run_adjust if args.adjust else run_case)(args, Path(td), log)
    report.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print("PASS treeq-wire", result)


if __name__ == "__main__":
    main()
