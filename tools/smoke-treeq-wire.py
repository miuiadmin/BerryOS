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
# 刻意与时钟格式不同，避免同文更新碰巧命中。输出只记长度及逐字节比对结论。
CLOCK_TEXT = b"TE-42!"
RE_TE_GUEST = re.compile(rb"launcher: tte mode=([12]) node=([1-9][0-9]*) (Ok|SignatureRequired)$")
RE_TE_REPLY = re.compile(rb"eco: tte node=([1-9][0-9]*) status=(ok|signature-required)$")
RE_TE_READ = re.compile(rb"eco: tte clock=([1-9][0-9]*) p0=(changed-exact|unchanged) bytes=([1-9][0-9]*)->([1-9][0-9]*)$")
RE_TE_INPUT = re.compile(rb"eco: tte input=([1-9][0-9]*) p0=(changed-exact|unchanged) bytes=(0)->(0|[1-9][0-9]*)$")
RE_INPUT_VERIFIED = re.compile(rb"launcher: input verified node=([1-9][0-9]*) bytes=(0|[1-9][0-9]*) focused=1$")


def _markers(data: bytes):
    clean = data.replace(b"\r", b"")
    # 调度器单字符与提示符可能无换行。只去除首个完整 tq 前缀之前的噪声，
    # 尾随内容保留给 fullmatch 拒收，同一行两个回执也不能合为一个。
    return [line[line.index(b"eco: tq "):] if b"eco: tq " in line else line
            for line in clean.splitlines()]


def verify(data: bytes, log: Path | str = Path("treeq-wire.log"), *, activate=False,
           adjust=False, signed_node=None, text_case=None, search_node=None, swipe_proof=None) -> dict:
    """Verify the ordered production wire receipts and capacity contract."""
    search = search_node is not None
    if search:
        require(text_case in ("tampered", "signed") and 0 <= search_node <= 0xffffffff,
                f"{log}: invalid search case or node")
    else:
        require(b"launcher: input verified" not in data, f"{log}: unexpected input verification")
    require(text_case in (None, "mode1", "tampered", "signed"), f"{log}: unknown text case")
    swipe = swipe_proof is not None
    require(sum((activate, adjust, text_case is not None, swipe)) <= 1, f"{log}: conflicting action modes")
    require(swipe or b": ts " not in data, f"{log}: unexpected Swipe output")
    require(adjust or b"tadj" not in data, f"{log}: unexpected Adjust output")
    require(text_case or b": tte " not in data, f"{log}: unexpected TextEdit output")
    require(b"tf node=" not in data, f"{log}: unexpected focus dispatch")
    has_action = activate or adjust or text_case is not None or swipe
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
    if search:
        require(2 <= t1[4] <= 40 and t3[4] == t1[4], f"{log}: invalid search snapshot size")
    else:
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

    focus_skip = [i for i, line in enumerate(lines) if b"berryctl: focus skipped" in line]
    require(len(focus_skip) == int(activate), f"{log}: wrong focus skip count")
    actions = [line for line in lines if b"ta node=" in line]
    if swipe:
        after = trees[2]
        require(not actions and swipe_proof["schema"] == "berry.semantic-swipe-proof.v1"
                and swipe_proof["log_sha256"] == hashlib.sha256(data).hexdigest()
                and (t3[3], after[3]) == (swipe_proof["before"]["frame_id"], swipe_proof["after"]["frame_id"])
                and after[1:3] == (5, 3) and after[3] > t3[3] and 0 < after[4] <= 40,
                f"{log}: missing or stale signed Swipe readback")
        result.update(schema="berry.treeq-swipe-arm.v1", swipe=swipe_proof,
                      status=swipe_proof["status"], roundtrips=5, seq_roundtrips=5)
        result["frames"].append(after[3])
        result["entries"]["tree3"] = after[4]
        return result
    if text_case:
        require(not actions and b"eco: app CONTACTS it " not in data and CLOCK_TEXT not in data,
                f"{log}: foreign action or plaintext in text-edit trace")
        require(data.count(b": tte ") == 3, f"{log}: TextEdit marker count")
        hits = []
        for regex in (RE_TE_GUEST, RE_TE_REPLY, RE_TE_INPUT if search else RE_TE_READ):
            matches = [(i, m) for i, line in enumerate(lines) if (m := regex.search(line))]
            require(len(matches) == 1, f"{log}: missing or repeated TextEdit receipt")
            hits.append(matches[0])
        (gi, guest), (ci, action), (ri, read) = hits
        node = int(action[1])
        mode = 1 if text_case == "mode1" else 2
        ok = text_case == "signed"
        require(0 < node <= 0xffffffff and guest[2] == action[1] == read[1], f"{log}: wrong TextEdit identity")
        if search:
            require(search_node in (0, node), f"{log}: expected search node {search_node}, observed {node}")
        require(int(guest[1]) == mode and signed_node == (0 if text_case == "tampered" else node),
                f"{log}: wrong TextEdit mode or signature binding")
        require(guest[3] == (b"Ok" if ok else b"SignatureRequired") and
                action[2] == (b"ok" if ok else b"signature-required"), f"{log}: wrong TextEdit status")
        before, after = int(read[3]), int(read[4])
        require((search or (0 < before <= 32 and 0 < after <= 32)) and
                read[2] == (b"changed-exact" if ok else b"unchanged") and
                after == (len(CLOCK_TEXT) if ok else before), f"{log}: bad TextEdit readback")
        if search:
            # 首帧可能重复，最后一次呈现回读必须发生在派发之后并与客户端复查一致。
            verified = [(i, m) for i, line in enumerate(lines) if (m := RE_INPUT_VERIFIED.search(line))]
            require(verified and len(verified) == data.count(b"launcher: input verified") and
                    all(m[1] == action[1] for _, m in verified), f"{log}: invalid input verification")
            vi, last = verified[-1]
            require(gi < vi < trees[2][0] and last[2] == read[4]
                    and any(i < gi and m[2] == b"0" for i, m in verified), f"{log}: stale or mismatched input verification")
        t5 = trees[2]
        require(t5[1:3] == (5, 3) and t5[3] > t3[3] and t5[4] == t3[4],
                f"{log}: missing post-TextEdit presentation")
        # 同端严格有序；launcher 的日志与经 svcmgr 中转的客户端 stdout 可交错。
        require(launch[0] < gi < t5[0] and t3[0] < ci < t5[0] < ri < client[0],
                f"{log}: wrong TextEdit order")
        result.update(schema="berry.sema2-te.v2", textedit=True, text_case=text_case,
                      node_id=node, signed_node=signed_node, mode=mode, status=action[2].decode(),
                      roundtrips=5, seq_roundtrips=5, guest_dispatch=ok,
                      execution_evidence={"target": "status-clock", "readback": read[2].decode(),
                                          "before_bytes": before, "after_bytes": after,
                                          "before_frame": t3[3], "after_frame": t5[3]})
        if search:
            result["execution_evidence"].update(target="search-input", focused=True, verified_bytes=after)
        result["frames"].append(t5[3])
        result["entries"]["tree3"] = t5[4]
        return result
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
    require(after[0] < focus_skip[0] < client[0] and
            lines[focus_skip[0]].endswith(b"berryctl: focus skipped: activation changed foreground"),
            f"{log}: missing foreground change focus guard")
    result.update(schema="berry.sema2.v1", activate=True, node_id=ids[2], status="ok",
                  execution_evidence={"app": "CONTACTS", "before_frame": t3[3], "after_frame": after[3]},
                  roundtrips=7, seq_roundtrips=7, frames=[t1[3], t3[3], after[3]],
                  rejected=["no-such-node", "not-activate"])
    result["entries"]["tree3"] = after[4]
    return result


def sign_adjust(tmp: Path, key: bytes, node: int) -> tuple[bytes, bytes]:
    return sign_message(tmp / "adjust.msg", key, b"BerryAdjust-v1:\x00TA2\x01" + struct.pack("<III", 4, node, 1))


def sign_text(tmp: Path, key: bytes, node: int, *, search=False) -> tuple[bytes, bytes]:
    frame = b"TE\x01\x00" + struct.pack("<IIH", 4, node, len(CLOCK_TEXT)) + CLOCK_TEXT
    message = b"BerryTextEdit-v1:\x00" + frame
    if search:
        return sign_message(tmp / "search.msg", key, b"berry.search.v1\x00" + message)
    return sign_message(tmp / "clock.msg", key, message)


def sign_message(msg: Path, key: bytes, body: bytes) -> tuple[bytes, bytes]:
    # OpenSSL's one-shot Ed25519 signer needs a seekable message, not a key file.
    msg.write_bytes(body)
    der = subprocess.check_output(["openssl", "pkey", "-pubout", "-outform", "DER"], input=key)
    prefix = bytes.fromhex("302a300506032b6570032100")  # Ed25519 SubjectPublicKeyInfo
    require(der.startswith(prefix) and len(der) == len(prefix) + 32, "invalid Ed25519 public key")
    sig = subprocess.check_output(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", "/dev/stdin",
                                   "-in", str(msg)], input=key)
    require(len(sig) == 64, "invalid Ed25519 signature length")
    return der[len(prefix):], sig


def fixture_files(args, signed):
    files = {"tree-query": b"1"}
    if getattr(args, "swipe", False):
        pk, wire = signed
        require(len(pk) == 32 and len(wire) == 124, "invalid TS key or signed envelope length")
        files.update({"tree-activate": b"2", "trust-pk": pk, "tree-swipe": wire, "product-form": b"desktop"})
    elif getattr(args, "text_case", None):
        pk, sig = signed
        mode = b"1" if args.text_case == "mode1" else b"2"
        files.update({"tree-activate": mode, "trust-pk": pk,
                      "tree-text-edit.sig": sig, "tree-text-edit.txt": CLOCK_TEXT})
        if getattr(args, "search_node", None) is not None:
            files["tree-search"] = b"1"
    elif args.activate:
        files["tree-activate"] = b"1"
    elif args.adjust:
        pk, sig = signed
        files.update({"tree-activate": b"2", "trust-pk": pk, "tree-adjust.sig": sig})
    return files


def boot(args, tmp: Path, log: Path, *, signed=None) -> list[str]:
    gui = runpy.run_path(str(TOOLS / "gui8-smoke.py"))
    files = fixture_files(args, signed)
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
    swipe = getattr(args, "swipe", False)
    if swipe:
        # The complete signed P0 includes the visible clock. Use the same RTC
        # on every leg; do not redact records or accept approximate hashes.
        cmd += ["-rtc", "base=2026-12-27T12:00:00,clock=vm"]
        args.image_sha256 = gui["sha256_file"](image)
    log.write_bytes(b"")
    vm = subprocess.Popen(cmd, cwd=ROOT, stdin=subprocess.DEVNULL)
    qmp = None
    try:
        if swipe:
            qmp = gui["QmpClient"](tmp / "qmp")
            args.pixels = {}

            def capture(name):
                ppm = log.with_suffix(f".{name}.ppm")
                ppm.unlink(missing_ok=True)
                qmp.screendump(ppm)
                w, h, rgb = gui["prod_smoke"]().read_ppm(ppm)
                require((w, h) == (800, 600) and len(rgb) == w * h * 3 and len(set(rgb)) > 8,
                        f"{log}: invalid RAMFB sample")
                args.pixels[name] = hashlib.sha256(rgb).hexdigest()

        deadline = time.monotonic() + args.timeout
        while time.monotonic() < deadline:
            data = log.read_bytes()
            if swipe and b"LAUNCH ok" in data and "before" not in args.pixels:
                capture("before")
                require(b"launcher: ts " not in log.read_bytes(), f"{log}: missed pre-action frame")
            if b"eco: tq done\n" in data or b"KERNEL PANIC" in data or b"eco: tq error" in data:
                if swipe and b"eco: tq done\n" in data:
                    capture("after")
                break
            require(vm.poll() is None, f"QEMU exited early: {log}")
            time.sleep(0.005 if swipe else 0.25)
        else:
            raise TimeoutError(f"tree-query done not seen: {log}")
    finally:
        if qmp is not None:
            qmp.close()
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
    proof = None
    if getattr(args, "swipe", False):
        require(b"KERNEL PANIC" not in data and b"eco: tq error" not in data,
                f"{log}: guest failed before producing a complete TS receipt")
        require(data.count(b"eco: VER ok ") == 1 and b"eco: VER mix" not in data,
                f"{log}: kernel and rootfs must have matching build identifiers")
        pk, wire = signed
        key_path, wire_path = log.with_suffix(".pk"), log.with_suffix(".ts")
        key_path.write_bytes(pk)
        wire_path.write_bytes(wire)
        proof = json.loads(subprocess.check_output([
            args.cli, "semantic-swipe-proof", "--log", log, "--signed", wire_path, "--key", key_path, "--json",
        ], cwd=ROOT))
        require(proof["status"] == args.expected and proof["guest_dispatch"] == (args.expected == "Ok"),
                f"{log}: wrong signed Swipe outcome: {proof}")
        require(set(args.pixels) == {"before", "after"} and
                (args.pixels["before"] != args.pixels["after"]) == proof["guest_dispatch"],
                f"{log}: unexpected RAMFB difference {args.pixels}")
        proof["ramfb_rgb_sha256"] = args.pixels
        proof["image_sha256"] = args.image_sha256
    result = verify(data, log, activate=args.activate, adjust=args.adjust, signed_node=signed_node,
                    text_case=getattr(args, "text_case", None), search_node=getattr(args, "search_node", None),
                    swipe_proof=proof)
    result["sha256"] = hashlib.sha256(data).hexdigest()
    return result


def signed_swipe(tmp, key, node, frame, digest, *, distance=600, tamper=False):
    raw = struct.pack("<4sIIQ32sBBHH2x", b"TS\1\0", 4, node, frame, digest, 7, 1, distance, 120)
    pk, sig = sign_message(tmp / "swipe.msg", key, b"BerrySwipe-v1:\0" + raw)
    if tamper:
        sig = bytes([sig[0] ^ 1]) + sig[1:]
    return pk, raw + sig


def run_swipe(args, tmp: Path, log: Path):
    args.cli = runpy.run_path(str(TOOLS / "smoke-test-plan.py"))["build_cli"]()
    args.demo_off = True  # production launch, no scheduler/demo serial noise
    key = subprocess.check_output(["openssl", "genpkey", "-algorithm", "ED25519"])

    def run(name, expected, node, frame, digest, **kw):
        target = log if name == "signed" else log.with_name(f"treeq-wire-{name}.log")
        with tempfile.TemporaryDirectory(dir=tmp) as td:
            opts = argparse.Namespace(**vars(args), expected=expected)
            signed = signed_swipe(Path(td), key, node, frame, digest, **kw)
            result = run_case(opts, Path(td), target, signed=signed)
        # Persist a complete per-leg receipt only after QEMU has stopped and
        # both the signed transcript and independent display have been checked.
        target.with_suffix(".receipt.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
        print(f"{name}: {result['status']} {result['sha256']}", flush=True)
        return result

    try:
        # Discovery is a signed stale request. Every subsequent leg changes
        # just one field relative to the exact observed page/frame binding.
        discovery = run("discovery", "StaleFrame", 1, 1, bytes(32))
        current = discovery["swipe"]["before"]
        node, frame, digest = current["node_id"], current["frame_id"], bytes.fromhex(current["frame_sha256"])
        result = run("signed", "Ok", node, frame, digest)
        probes = {
            "discovery": discovery,
            "tampered": run("tampered", "SignatureRequired", node, frame, digest, tamper=True),
            "stale": run("stale", "StaleFrame", node, frame - 1, digest),
            "digest": run("digest", "StaleFrame", node, frame, bytes([digest[0] ^ 1]) + digest[1:]),
            "oversize": run("oversize", "MotionOutOfRange", node, frame, digest, distance=751),
            "node": run("node", "NoSuchNode", node + 1, frame, digest),
        }
        require(all(r["swipe"]["before"] == current for r in [*probes.values(), result]),
                "swipe legs did not start with identical presented semantics")
        result["probes"] = probes
        return result
    finally:
        del key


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


def run_text_edit(args, tmp: Path, log: Path):
    # 错签靴先发现真实节点；仅时钟场景在模式 1/2 复用同一份伴签。
    # 每场各自释放 GPT、变量盘和临时 rootfs，输出仅保留串口与回执。
    def run(case, signed=None, node=None):
        target = log if case == "signed" else log.with_name(f"treeq-wire-{case or 'readonly'}.log")
        with tempfile.TemporaryDirectory(dir=tmp) as td:
            opts = argparse.Namespace(**vars(args), text_case=case)
            return run_case(opts, Path(td), target, signed=signed, signed_node=node)

    search = getattr(args, "search_node", None) is not None
    probes = {} if search else {"readonly": run(None)}
    key = subprocess.check_output(["openssl", "genpkey", "-algorithm", "ED25519"])
    try:
        probes["tampered"] = run("tampered", sign_text(tmp, key, 0, search=search), 0)
        node = probes["tampered"]["node_id"]
        signed = sign_text(tmp, key, node, search=search)
    finally:
        del key
    gate = {"algorithm": "Ed25519", "wrong_node_rejected": True}
    if not search:
        probes["mode1"] = run("mode1", signed, node)
        gate.update(mode1_rejected=True, same_signed_frame=True)
    result = run("signed", signed, node)
    result["signature_gate"] = gate
    result["probes"] = probes
    return result


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--activate", action="store_true", help="仅在临时 EFI 盘显式授权 SEM-A2 点击")
    mode.add_argument("--adjust", action="store_true", help="两次启动，验证错节点签名被拒及正确签名翻页")
    mode.add_argument("--swipe", action="store_true", help="签名 TS 手势及负例，核对完整 P0 与独立 RAMFB")
    mode.add_argument("--text-edit", action="store_true", help="四次启动，复查签名时钟编辑与模式隔离")
    ap.add_argument("--search-node", type=int, help="配合 --text-edit 用两靴复查搜索输入；0 自动探号，正数指定节点")
    ap.add_argument("--output", type=Path, required=True)
    ap.add_argument("--timeout", type=float, default=300)
    ap.add_argument("--accel", choices=("tcg", "hvf"), default="tcg")
    ap.add_argument("--qemu", default="qemu-system-aarch64")
    ap.add_argument("--code", default=os.environ.get("AAVMF_CODE", "/opt/homebrew/share/qemu/edk2-aarch64-code.fd"))
    ap.add_argument("--vars", default=os.environ.get("AAVMF_VARS", "/opt/homebrew/share/qemu/edk2-arm-vars.fd"))
    args = ap.parse_args()
    if args.search_node is not None and (not args.text_edit or not 0 <= args.search_node <= 0xffffffff):
        ap.error("--search-node requires --text-edit and a uint32 node (0 for discovery)")
    out = args.output.resolve(); out.mkdir(parents=True, exist_ok=True)
    log = out / "treeq-wire.log"; report = out / "treeq-wire.json"
    report.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(prefix="tqw-", dir="/tmp") as td:
        runner = run_swipe if args.swipe else run_text_edit if args.text_edit else run_adjust if args.adjust else run_case
        result = runner(args, Path(td), log)
    report.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print("PASS treeq-wire", result)


if __name__ == "__main__":
    main()
