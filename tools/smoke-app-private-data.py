#!/usr/bin/env python3
"""Exercise CONTACTS/MMS appdata on a disposable FAT volume.

The host leg generates the same ``berry.fixture.v1`` bundle used by the ARM64
leg, verifies the private physical paths and records the cross-owner negative
case.  When an ARM64 kernel, EDK2 code flash and a built ``rootfs.cpio`` are
available, the runtime leg boots the real EFI/pflash image twice, opens
CONTACTS and MMS through the launcher semantic tree, and captures the records
reported by the applications.  Every receipt keeps static and guest evidence
separate; missing firmware is ``NOT_RUN`` rather than a fabricated pass.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
sys.path.insert(0, str(TOOLS))

FIXTURE = runpy.run_path(str(TOOLS / "smoke-fixture-gen.py"))
GUI = FIXTURE["PLAN"]["GUI"]
FORM = FIXTURE["PLAN"]["FORM"]
require = FIXTURE["PLAN"]["require"]

SCHEMA = "berry.app-private-data.v1"
SEAL = b"BERRYOSVBLK!"
SECTOR = 512
RESERVED = 16
KINDS = ("contacts", "sms")
LABELS = {"contacts": "Contacts", "sms": "Messages"}
APPS = {"contacts": "CONTACTS", "sms": "MMS"}
DISPLAY = (720, 1280)  # fit every seeded row above the navigation band
MARKERS = {"contacts": "contacts: records n=", "sms": "mms: conversations n="}
OUTSIDER = {"contacts": "contacts: outsider MMS not found", "sms": "mms: outsider CONTACTS not found"}


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def cli_path() -> Path:
    host = subprocess.check_output(["rustc", "--print", "host-tuple"], text=True).strip()
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "cargo-target")).resolve()
    path = target / host / "debug" / "berry"
    if not path.is_file():
        subprocess.run(
            ["cargo", "build", "--locked", "--offline", "--manifest-path", TOOLS / "berry/Cargo.toml", "--target", host],
            cwd=ROOT,
            check=True,
            env=dict(os.environ, CARGO_TARGET_DIR=str(target)),
        )
    return path


def generate_bundle(work: Path, seed: int = 17) -> tuple[Path, dict]:
    cli = cli_path()
    out = work / "fixtures"
    subprocess.run(
        [cli, "fixture", "gen", "--json", "--seed", str(seed), "--kind", ",".join(KINDS), "--out", out],
        cwd=ROOT,
        check=True,
        stdout=subprocess.PIPE,
        text=True,
    )
    manifest = json.loads((out / "manifest.json").read_text())
    require(manifest["schema"] == "berry.fixture.v1", "wrong fixture schema")
    require([f["kind"] for f in manifest["files"]] == list(KINDS), "fixture order drift")
    for row in manifest["files"]:
        require(row["fs"] == "$appdata" and row["admission"] == "allowed", "private fixture not admitted")
        require(row["path"] == f"DATA/{row['app_id']}/{row['app_id']}.JSN", "private path drift")
        blob = (out / row["path"]).read_bytes()
        require(sha(blob) == row["sha256"], f"fixture digest mismatch: {row['path']}")
        require(len(json.loads(blob)["records"]) == row["count"], "fixture count mismatch")
    return out, manifest


def build_private_disk(path: Path, bundle: Path) -> dict[str, bytes]:
    """Create GUI8's known-good FAT12 disk, then add nested SBX owner trees."""
    mkfat = runpy.run_path(str(TOOLS / "mkfat.py"))
    GUI["create_data_disk"](path, with_smoke=True)
    disk = bytearray(path.read_bytes())
    volume = disk[RESERVED * SECTOR:]
    expected = {"/GUI8.SMK": GUI["SMK_MAGIC"]}
    payloads = []
    for app, leaf in (("CONTACTS", "CONTACTS.JSN"), ("MMS", "MMS.JSN")):
        data = (bundle / "DATA" / app / leaf).read_bytes()
        payloads.append((app.encode(), leaf.encode(), data))
        expected[f"/SBX/{app}/{leaf}"] = data

    # The established GUI8 volume is FAT12, 4 sectors/cluster, FAT at sector
    # 1, root at sector 5, data at sector 6.  Reserve clusters 7..11 for
    # SBX/{CONTACTS,MMS}/{leaf}; preserve every standard GUI8 byte before it.
    def set_fat(clus: int, value: int) -> None:
        fat_sz = struct.unpack_from("<H", volume, 22)[0]
        for copy in range(2):
            off = (1 + copy * fat_sz) * SECTOR
            fat = bytearray(volume[off:off + fat_sz * SECTOR])
            mkfat["fat12_set"](fat, clus, value)
            volume[off:off + fat_sz * SECTOR] = fat

    def entry(name: bytes, attr: int, clus: int, size: int = 0) -> bytes:
        return mkfat["dir_entry"](name, attr, clus, size)

    def put_cluster(clus: int, data: bytes) -> None:
        off = (6 + (clus - 2) * 4) * SECTOR
        padded = data + b"\0" * (4 * SECTOR - len(data))
        volume[off:off + len(padded)] = padded

    def directory(clus: int, parent: int, children: list[bytes]) -> bytes:
        return b"".join([entry(b".          ", 0x10, clus), entry(b"..         ", 0x10, parent), *children])

    # Directory clusters and file clusters: SBX=7, CONTACTS dir/file=8/9,
    # MMS dir/file=10/11.
    for clus in range(7, 12):
        set_fat(clus, 0xFFF)
    put_cluster(8, directory(8, 7, [entry(b"CONTACTSJSN", 0x20, 9, len(payloads[0][2]))]))
    put_cluster(10, directory(10, 7, [entry(b"MMS     JSN", 0x20, 11, len(payloads[1][2]))]))
    put_cluster(7, directory(7, 0, [entry(b"CONTACTS   ", 0x10, 8), entry(b"MMS        ", 0x10, 10)]))
    put_cluster(9, payloads[0][2])
    put_cluster(11, payloads[1][2])
    root_off = 5 * SECTOR
    # Root slot 4 follows BERRYBOOT, HELLO, PATTERN and GUI8 in create_data_disk.
    volume[root_off + 4 * 32:root_off + 5 * 32] = entry(b"SBX        ", 0x10, 7)
    disk[RESERVED * SECTOR:] = volume
    path.write_bytes(disk)
    # Select English via the real public settings path; grid labels are localized.
    expected["/SETTINGS.CFG"] = (b'{"wifi":1,"bt":0,"bright":800,"sync":0,"dark":0,"lang":"en",'
                                  b'"region":"US","hour":0,"zone":"","recents":0,"dscale":100,"fscale":100,"radius":100}')
    GUI["Fat12Volume"](path).add_file(b"SETTINGSCFG", expected["/SETTINGS.CFG"])
    disk = path.read_bytes()
    require(struct.unpack_from("<I", volume, 28)[0] == RESERVED, "private disk hidden-sector drift")
    require(path.stat().st_size == (RESERVED + 2032) * SECTOR, "private disk geometry drift")
    ledger = runpy.run_path(str(TOOLS / "imgledger.py"))
    got = ledger["_volume_files"](path, disk, tuple(expected), RESERVED * SECTOR, 2032, False)
    require(got == expected, "private FAT readback mismatch")
    outsider = "/SBX/APPQUIET/CONTACTS.JSN"
    try:
        ledger["_volume_files"](path, disk, (outsider,), RESERVED * SECTOR, 2032, False)
    except ledger["LedgerError"] as exc:
        require(f"镜像内无目录 {outsider}：" in str(exc), f"unexpected outsider failure: {exc}")
    else:
        raise ValueError("outsider private path unexpectedly present")
    return expected


def static_probe(work: Path) -> dict:
    bundle, manifest = generate_bundle(work)
    disk = work / "private.img"
    expected = build_private_disk(disk, bundle)
    return {
        "fixture": {"seed": manifest["seed"], "files": manifest["files"]},
        "disk": {"sha256": sha(disk.read_bytes()), "bytes": disk.stat().st_size,
                 "owners": sorted(expected), "outsider": "NOT_FOUND(SBX/APPQUIET)"},
        "host": "PROVEN",
    }


def launcher_targets(cli: Path, text: str, work: Path) -> dict[str, int]:
    before, _, _ = text.partition("launcher: click ready")
    records = GUI["RE_SEMTREE"].findall(before)
    ids = [int(i) for i, _ in records]
    require(records, "launcher semantic tree absent")
    ends = GUI["RE_SEMTREE_END"].findall(before)
    require(len(ends) == 1 and int(ends[0][0]) == len(ids) and ids == list(range(len(ids))),
            "launcher semantic frame drift")
    p0 = work / "launcher.p0"
    p0.write_bytes(b"".join(bytes.fromhex(record) for _, record in records))
    tree = json.loads(subprocess.check_output([cli, "semantic-tree", "--input", p0, "--json"], cwd=ROOT))
    targets = {}
    for label in LABELS.values():
        matches = [node for node in tree["nodes"] if node.get("label") == label]
        require(len(matches) == 1, f"missing or duplicate {label}")
        node = matches[0]
        require(node["w"] > 0 and node["h"] > 0, f"{label} button has no bounds")
        require(node.get("role") == GUI["A11Y_ROLE_BUTTON"], f"{label} semantic role drift")
        require(node.get("actions", 0) & GUI["A11Y_ACTION_ACTIVATE"], f"{label} semantic action drift")
        require(node.get("state", 0) & GUI["A11Y_STATE_VISIBLE"], f"{label} semantic visibility drift")
        require(not node.get("state", 0) & GUI["A11Y_STATE_DISABLED"], f"{label} semantic disabled")
        targets[label] = node["node_id"]
    return targets


def semantic_dispatch(vm, node_id: int) -> None:
    """Type the berry semdispatch sentinel via virtio-keyboard, never a pointer."""
    require(vm.qmp is not None, "QMP must be connected for semantic key dispatch")

    def key(code: str, down: bool) -> dict:
        return {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": code}}}

    gap = GUI["prod_smoke"]().KEY_GAP_S
    for c in f"SEMDISPATCH {node_id}\n":
        code = {" ": "spc", "\n": "ret"}.get(c, c.lower())
        events = [key(code, True), key(code, False)]
        if c.isupper():
            events = [key("shift", True), *events, key("shift", False)]
        for event in events:
            vm.qmp.input_send([event])
            time.sleep(gap)


def visible_rows(width: int, height: int, pixels: bytes) -> list[list[int]]:
    """Count the apps' 48px initial tiles, not the wide blue tab or trailing stars."""
    bands = []
    for y in range(height):
        row = pixels[y * width * 3:(y * width + 120) * 3]
        blue = sum(row[x:x + 3] == b"\x00\x7d\xff" for x in range(0, len(row), 3))
        if 5 <= blue <= 50:
            if not bands or y - bands[-1][1] > 8:  # bridge the white initial
                bands.append([y, y])
            else:
                bands[-1][1] = y
    return [[a, b] for a, b in bands if 40 <= b - a + 1 <= 48]


def runtime_leg(args, work: Path, kind: str, count: int) -> dict:
    """EFI/pflash GUI leg.  The app itself prints the records after Storage load."""
    cli = cli_path()
    image = work / "system.img"
    FORM["_mkimage"](image, FORM["_kernel_path"](), ROOT / "rootfs.cpio")
    disk = work / "private.img"
    run_dir = work / f"run-{kind}"
    run_dir.mkdir()
    cfg = SimpleNamespace(image=image, code=args.code, qemu=args.qemu, input_path="qmp", tmp_dir="/tmp",
                          keyboard=True, demo_off=True, display_mode=f"{DISPLAY[0]}x{DISPLAY[1]}@60")
    vm = GUI["Boot"](kind, cfg, run_dir, disk, kind)
    GUI["install_signal_handlers"]()
    try:
        vm.start()
        vm.wait_markers(["BERRYBOOT ok", "ROOTFS ok src=handoff", "DEMO gate off", "kb=slot ", "launcher: display"], args.timeout)
        vm.wait_regex(r"LAUNCH v=\d+ wmax=\d+ \d+x\d+", args.timeout)
        vm.wait_regex(r"APPUI ok n=\d+", args.timeout)
        vm.qmp_connect()
        vm.wait_markers(["launcher: input poll armed", "launcher: click ready"], min(args.timeout, 60.0))
        text = vm.log.text
        layout = "LAYOUTW ok" if kind == "contacts" else "LAYOUT ok n=2"
        require(layout in text, "FAT layout write/readback missing")
        targets = launcher_targets(cli, text, run_dir)
        node_id = targets[LABELS[kind]]
        # ramfb aligns the scanout stride; trust the launcher's observed extent.
        w, h, _ = GUI["geometry_from_log"](vm.log)
        base = GUI["baseline_shot"](vm, w, h)
        semantic_dispatch(vm, node_id)
        app = APPS[kind]
        dispatch = f"launcher: SEMDISPATCH {node_id} ok"
        eco = f"eco: app {app} it 03"
        marker = f"app {app}: {MARKERS[kind]}{count} [appdata]"
        outsider = f"app {app}: {OUTSIDER[kind]} [appdata]"
        first = f"app {app}: {app.lower()}: first frame [appdata]"
        expected = [dispatch, eco, marker, outsider, first]
        vm.wait_markers(expected, args.timeout)
        fresh = vm.log.text[len(text):].splitlines()
        require(all(fresh.count(line) == 1 for line in expected), f"missing or duplicate {app} receipts")
        require([line for line in fresh if line in expected] == expected, f"{app} receipt order drift")
        text = vm.log.text
        require(text.index(layout) < text.index("DPGN ok n=4"), "APP_LIST still blocked by post-boot checks")
        width, height, pixels = GUI["screen_shot"](vm, kind)
        changed = GUI["verify_screen_open"](base, (width, height, pixels), GUI["content_rect"](width, height))
        bands = visible_rows(width, height, pixels)
        require(len(bands) == count, f"{app} screen rows {bands} != {count} fixture records")
        return {"status": "PROVEN(sim)", "targets": targets, "marker": marker, "count": count,
                "markers": [layout, *[line for line in text.splitlines() if line.startswith(
                    ("launcher: input poll armed", "launcher: SEMTREE end", "launcher: click ready"))], *expected],
                "records": [marker], "record_lines": [marker], "outsider": [outsider],
                "screenshot": {"width": width, "height": height, "rows": len(bands), "bands": bands,
                               "changed": changed, "sha256": sha(pixels)}, "serial_sha256": sha(text.encode())}
    except Exception:
        if vm.qmp is not None:
            GUI["screen_shot"](vm, "failure")
        raise
    finally:
        vm.stop()


def self_test() -> None:
    with tempfile.TemporaryDirectory(prefix="berry-app-private-") as temp:
        result = static_probe(Path(temp))
        require(result["host"] == "PROVEN", "static leg did not prove")
    print("PASS app-private-data: fixture grants, nested SBX paths and outsider negative")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--timeout", type=float, default=240)
    parser.add_argument("--qemu", default=os.environ.get("QEMU", "qemu-system-aarch64"))
    parser.add_argument("--code", type=Path, default=Path(os.environ.get("AAVMF_CODE", GUI["DEFAULT_CODE"])))
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return 0
    if args.output is None:
        parser.error("--output is required unless --self-test")
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=True)
    guest = {"status": "NOT_RUN", "CONTACTS": "NOT_RUN", "MMS": "NOT_RUN"}
    receipt = {"schema": SCHEMA, "host": {}, "guest": guest}
    (args.output / "evidence.json").unlink(missing_ok=True)
    work = Path(tempfile.mkdtemp(prefix="berry-app-private-", dir=args.output))
    try:
        receipt["host"] = static_probe(work)
        if not (shutil.which(args.qemu) and args.code.is_file() and (ROOT / "rootfs.cpio").is_file()):
            guest["reason"] = "missing QEMU/EFI/rootfs"
        else:
            for row in receipt["host"]["fixture"]["files"]:
                kind = row["kind"]
                guest[APPS[kind]] = "NOT_PROVEN"
                guest[kind] = runtime_leg(args, work, kind, row["count"])
                guest[APPS[kind]] = guest[kind]["status"]
            guest["status"] = "PROVEN(sim)"
    except Exception as exc:
        guest.update(status="NOT_PROVEN", reason=str(exc))
    (args.output / "evidence.json").write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n")
    if not os.environ.get("BERRY_KEEP_PRIVATE_SMOKE"):
        shutil.rmtree(work, ignore_errors=True)
    else:
        print(f"private smoke work retained: {work}")
    print(json.dumps(receipt, sort_keys=True))
    return 0 if guest["status"] == "PROVEN(sim)" else 1


if __name__ == "__main__":
    raise SystemExit(main())
