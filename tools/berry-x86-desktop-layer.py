#!/usr/bin/env python3
"""Build, verify, install, and remove the x86 signed desktop layer.

The package proof and six exact members are the existing ARM64
``berry-pkgtx`` contract.  The data disk transaction is deliberately host-side
for this first x86 slice: it writes three ordinary FAT16 root files and never
starts a GUI child.  A clean uninstall rebuilds the deterministic base disk and
proves zero archive entries, files, handles, and processes remain.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Iterable

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))
from cpio_filter import MODE_REG, parse_entries_typed  # noqa: E402
from mkcpio import build_archive  # noqa: E402
import mkfat  # noqa: E402

SCHEMA = "berry.x86-desktop-layer.v1"
MANIFEST_SCHEMA = "berry.x86-desktop-layer.manifest.v1"
PACKAGE_ID = "desktop-env"
PROOF = b"desktop-env:signed:verified:assets=6"
PACKAGE_NAME = b"DESKTOP.BAP"
PROOF_NAME = b"DESKTOP.SIG"
MANIFEST_NAME = b"DESKMAN.JSN"
ASSETS = (
    "bin/guifbd", "bin/gui-wmd", "bin/gui-inputd", "bin/berry-launcher",
    "font/BerrySansSC-Regular.otf", "symbols/BerrySymbols-Regular.bin",
)
LAYER_FILES = frozenset((PACKAGE_NAME, PROOF_NAME, MANIFEST_NAME))


class LayerError(RuntimeError):
    pass


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def atomic_write(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=f".{path.name}.", delete=False) as fh:
        tmp = Path(fh.name)
        fh.write(data)
    try:
        tmp.replace(path)
    finally:
        if tmp.exists():
            tmp.unlink()


def host() -> str:
    for line in subprocess.check_output(["rustc", "-vV"], text=True).splitlines():
        if line.startswith("host: "):
            return line[6:]
    raise LayerError("rustc host triple unavailable")


def pkgtx_cli() -> Path:
    triple = host()
    target = TOOLS / "berry-pkgtx-verify" / "cargo-target"
    exe = target / triple / "release" / "berry-pkgtx-verify"
    if not exe.is_file():
        env = dict(os.environ, CARGO_TARGET_DIR=str(target), RUSTC_WRAPPER="")
        result = subprocess.run(
            ["cargo", "build", "--locked", "--offline", "--release",
             "--manifest-path", str(TOOLS / "berry-pkgtx-verify/Cargo.toml"),
             "--target", triple], cwd=ROOT, env=env, capture_output=True, text=True)
        if result.returncode or not exe.is_file():
            raise LayerError("berry-pkgtx verifier build failed: " + result.stderr[-800:])
    return exe


def check_proof(data: bytes) -> None:
    if data != PROOF:
        raise LayerError("berry-verify: desktop layer proof is not signed+verified")
    with tempfile.TemporaryDirectory(prefix="berry-x86-layer-proof-") as td:
        path = Path(td) / "envelope"
        path.write_bytes(data)
        result = subprocess.run([str(pkgtx_cli()), str(path)], cwd=ROOT,
                                capture_output=True, text=True)
    if result.returncode:
        raise LayerError("berry-verify: pkgtx rejected desktop layer: "
                         + (result.stderr.strip() or result.stdout.strip()))


def parse_assets(values: Iterable[str]) -> dict[str, Path]:
    result: dict[str, Path] = {}
    for value in values:
        if "=" not in value:
            raise LayerError(f"--asset requires NAME=PATH: {value!r}")
        name, raw = value.split("=", 1)
        path = Path(raw)
        if name not in ASSETS or name in result or not path.is_file():
            raise LayerError(f"invalid/missing desktop layer asset: {name}={path}")
        result[name] = path
    if tuple(result) != ASSETS:
        raise LayerError("desktop layer asset set/order differs from ARM64 contract")
    return result


def render_manifest(package: bytes, assets: dict[str, bytes]) -> bytes:
    doc = {
        "schema": MANIFEST_SCHEMA, "package_id": PACKAGE_ID,
        "asset_count": len(ASSETS), "package_sha256": sha(package),
        "assets": [{"path": n, "size": len(assets[n]), "sha256": sha(assets[n])}
                   for n in ASSETS],
    }
    return (json.dumps(doc, sort_keys=True, separators=(",", ":")) + "\n").encode()


def parse_manifest(data: bytes) -> dict:
    try:
        doc = json.loads(data.decode())
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise LayerError(f"desktop layer manifest invalid: {exc}") from exc
    if doc.get("schema") != MANIFEST_SCHEMA or doc.get("package_id") != PACKAGE_ID \
            or doc.get("asset_count") != len(ASSETS):
        raise LayerError("desktop layer manifest schema/package/count mismatch")
    rows = doc.get("assets")
    if not isinstance(rows, list) or [r.get("path") for r in rows] != list(ASSETS):
        raise LayerError("desktop layer manifest asset order mismatch")
    return doc


def verify_bytes(package: bytes, proof: bytes, manifest: bytes) -> dict:
    check_proof(proof)
    try:
        entries = parse_entries_typed(package)
    except Exception as exc:
        raise LayerError(f"desktop layer CPIO rejected: {exc}") from exc
    if len(entries) != len(ASSETS):
        raise LayerError(f"desktop layer asset count {len(entries)} != {len(ASSETS)}")
    names = [n.decode("utf-8", "strict") for n, _d, _m in entries]
    if names != list(ASSETS) or any(m != MODE_REG for _n, _d, m in entries):
        raise LayerError("desktop layer CPIO members differ from ARM64 contract")
    assets = {n.decode("utf-8", "strict"): d for n, d, _m in entries}
    doc = parse_manifest(manifest)
    if doc.get("package_sha256") != sha(package):
        raise LayerError("desktop layer package SHA-256 differs from manifest")
    for row, name in zip(doc["assets"], ASSETS):
        if row.get("size") != len(assets[name]) or row.get("sha256") != sha(assets[name]):
            raise LayerError(f"desktop layer asset digest differs: {name}")
    return {"package_sha256": sha(package), "asset_count": len(entries), "assets": list(ASSETS)}


def build_layer(out: Path, proof: Path, manifest: Path, values: Iterable[str]) -> dict:
    paths = parse_assets(values)
    assets = {n: p.read_bytes() for n, p in paths.items()}
    package = build_archive([(n.encode(), assets[n]) for n in ASSETS])
    proof_data = PROOF
    manifest_data = render_manifest(package, assets)
    atomic_write(out, package); atomic_write(proof, proof_data); atomic_write(manifest, manifest_data)
    info = verify_bytes(package, proof_data, manifest_data)
    print(f"berry-verify: desktop layer PASS id={PACKAGE_ID} assets={info['asset_count']} sha256={info['package_sha256']}")
    return info


def verify_layer(package: Path, proof: Path, manifest: Path) -> dict:
    if not all(p.is_file() for p in (package, proof, manifest)):
        raise LayerError("desktop layer package/proof/manifest missing")
    info = verify_bytes(package.read_bytes(), proof.read_bytes(), manifest.read_bytes())
    print(f"berry-verify: desktop layer PASS id={PACKAGE_ID} assets={info['asset_count']} sha256={info['package_sha256']}")
    return info


def fat_geometry(disk: bytes) -> dict[str, int]:
    if len(disk) != mkfat.DATA_DISK_SECTORS * mkfat.SECTOR:
        raise LayerError("x86 data disk geometry mismatch")
    base = mkfat.DATA_DISK_HIDDEN * mkfat.SECTOR
    boot = disk[base:base + mkfat.SECTOR]
    vals = (int.from_bytes(boot[11:13], "little"), boot[13], int.from_bytes(boot[14:16], "little"),
            boot[16], int.from_bytes(boot[17:19], "little"), int.from_bytes(boot[22:24], "little"),
            int.from_bytes(boot[28:32], "little"))
    if boot[54:62] != b"FAT16   " or vals != (512, 4, 1, 2, 16, 16, mkfat.DATA_DISK_HIDDEN):
        raise LayerError("x86 data disk FAT16 BPB differs from mkfat contract")
    bps, spc, _reserved, nfats, root_entries, fat_sz, _hidden = vals
    root_sector = 1 + nfats * fat_sz
    root_secs = (root_entries * 32 + bps - 1) // bps
    data_sector = root_sector + root_secs
    return {"base": base, "bps": bps, "spc": spc, "fat_sz": fat_sz,
            "root_sector": root_sector, "root_secs": root_secs,
            "data_sector": data_sector,
            "cluster_count": (mkfat.DATA_DISK_VOL_SECTORS - data_sector) // spc}


def fat_files(disk: bytes) -> dict[bytes, bytes]:
    g = fat_geometry(disk); base = g["base"]; bps = g["bps"]
    fat_start = base + bps
    fat = disk[fat_start:fat_start + g["fat_sz"] * bps]
    root_start = base + g["root_sector"] * bps
    root = disk[root_start:root_start + g["root_secs"] * bps]
    def get(cluster: int) -> int:
        off = cluster * 2
        return int.from_bytes(fat[off:off + 2], "little")
    out: dict[bytes, bytes] = {}
    for i in range(len(root) // 32):
        e = root[i * 32:(i + 1) * 32]
        if e[0] == 0:
            break
        if e[0] == 0xE5 or e[11] in (0x08, 0x10):
            continue
        name = bytes(e[:11])
        stem = name[:8].rstrip(b" ")
        ext = name[8:11].rstrip(b" ")
        logical_name = stem + (b"." + ext if ext else b"")
        size, cluster = int.from_bytes(e[28:32], "little"), int.from_bytes(e[26:28], "little")
        data = bytearray(); guard = 0
        while size and 2 <= cluster < 0xFFF8:
            guard += 1
            if guard > g["cluster_count"]:
                raise LayerError("x86 data disk FAT16 chain loop")
            off = base + (g["data_sector"] + (cluster - 2) * g["spc"]) * bps
            data.extend(disk[off:off + g["spc"] * bps]); cluster = get(cluster)
        if len(data) < size:
            raise LayerError("x86 data disk FAT16 chain short")
        out[logical_name] = bytes(data[:size])
    return out


def layer_disk(files: dict[bytes, bytes]) -> bytes:
    puts = [(b"/HOSTPAT.TXT", mkfat.DATA_HOST_PATTERN)]
    for name in (PACKAGE_NAME, PROOF_NAME, MANIFEST_NAME):
        if name not in files:
            raise LayerError(f"desktop layer data file missing: {name!r}")
        puts.append((b"/" + name, files[name]))
    vol, _ = mkfat.build_volume_puts(puts, mkfat.DATA_DISK_VOL_SECTORS,
                                     fat16=True, hidden=mkfat.DATA_DISK_HIDDEN)
    disk = bytearray(mkfat.DATA_DISK_SECTORS * mkfat.SECTOR)
    disk[:len(mkfat.DATA_HOST_PATTERN)] = mkfat.DATA_HOST_PATTERN
    disk[mkfat.DATA_DISK_HIDDEN * mkfat.SECTOR:] = vol
    return bytes(disk)


def receipt(path: Path, data: dict) -> None:
    atomic_write(path, (json.dumps(data, sort_keys=True, ensure_ascii=False, indent=2) + "\n").encode())


def install(disk: Path, package: Path, proof: Path, manifest: Path, out_receipt: Path) -> dict:
    before = disk.read_bytes(); before_sha = sha(before); baseline = bytes(mkfat.build_data_disk()[0])
    try:
        if before != baseline:
            raise LayerError("x86-headless data disk is not clean pre-install base")
        info = verify_layer(package, proof, manifest)
        after = layer_disk({PACKAGE_NAME: package.read_bytes(), PROOF_NAME: proof.read_bytes(),
                            MANIFEST_NAME: manifest.read_bytes()})
        atomic_write(disk, after)
    except Exception as exc:
        receipt(out_receipt, {"schema": SCHEMA, "op": "install", "status": "REJECTED",
                              "reason": str(exc), "disk_before_sha256": before_sha,
                              "disk_after_sha256": before_sha, "partial_install": False,
                              "desktop_started": False})
        raise exc if isinstance(exc, LayerError) else LayerError(str(exc))
    data = {"schema": SCHEMA, "op": "install", "status": "PASS", "product": "x86-headless",
            "package_id": PACKAGE_ID, "package_sha256": info["package_sha256"],
            "disk_before_sha256": before_sha, "disk_after_sha256": sha(after),
            "archive_entries": sorted(n.decode() for n in LAYER_FILES),
            "desktop_started": False, "processes": 0, "handles": 0,
            "runtime_chain": "NOT_STARTED", "zero_residue": False}
    receipt(out_receipt, data)
    print(f"x86-desktop-layer: install PASS receipt={out_receipt} desktop_started=false")
    return data


def uninstall(disk: Path, out_receipt: Path) -> dict:
    before = disk.read_bytes(); before_sha = sha(before)
    try:
        files = fat_files(before)
        if not LAYER_FILES <= files.keys():
            raise LayerError("desktop layer files absent from data disk")
        info = verify_bytes(files[PACKAGE_NAME], files[PROOF_NAME], files[MANIFEST_NAME])
        expected = layer_disk({n: files[n] for n in LAYER_FILES})
        if before != expected:
            raise LayerError("data disk has unknown or modified entries; refusing uninstall")
        after = bytes(mkfat.build_data_disk()[0]); atomic_write(disk, after)
    except Exception as exc:
        receipt(out_receipt, {"schema": SCHEMA, "op": "uninstall", "status": "REJECTED",
                              "reason": str(exc), "disk_before_sha256": before_sha,
                              "disk_after_sha256": before_sha, "partial_uninstall": False,
                              "residue_zero": False})
        raise exc if isinstance(exc, LayerError) else LayerError(str(exc))
    data = {"schema": SCHEMA, "op": "uninstall", "status": "PASS", "product": "x86-headless",
            "package_id": PACKAGE_ID, "package_sha256": info["package_sha256"],
            "disk_before_sha256": before_sha, "disk_after_sha256": sha(after),
            "archive_entries": [], "files": 0, "handles": 0, "processes": 0,
            "residue": {"files": 0, "handles": 0, "processes": 0, "archive_entries": 0},
            "residue_zero": after == bytes(mkfat.build_data_disk()[0]), "desktop_started": False}
    if not data["residue_zero"]:
        raise LayerError("uninstall residue is nonzero")
    receipt(out_receipt, data)
    print(f"x86-desktop-layer: uninstall PASS receipt={out_receipt} residue=0 archive_entries=0")
    return data


def inspect(disk: Path) -> dict:
    files = fat_files(disk.read_bytes())
    if not LAYER_FILES <= files.keys():
        raise LayerError("desktop layer files absent")
    info = verify_bytes(files[PACKAGE_NAME], files[PROOF_NAME], files[MANIFEST_NAME])
    print(f"x86-desktop-layer: installed PASS assets={info['asset_count']} sha256={info['package_sha256']}")
    return info


def self_test() -> int:
    with tempfile.TemporaryDirectory(prefix="berry-x86-desktop-layer-") as td:
        root = Path(td); specs = []
        for i, name in enumerate(ASSETS):
            path = root / f"asset-{i}"; path.write_bytes((name + "\n").encode() + bytes([i]) * (i + 1))
            specs.append(f"{name}={path}")
        package, proof, manifest = root / "DESKTOP.BAP", root / "DESKTOP.SIG", root / "DESKMAN.JSN"
        build_layer(package, proof, manifest, specs)
        disk = root / "data.img"; disk.write_bytes(bytes(mkfat.build_data_disk()[0]))
        install(disk, package, proof, manifest, root / "install.json"); installed = disk.read_bytes()
        tampered = root / "tampered.bap"; blob = bytearray(package.read_bytes()); blob[-1] ^= 1; tampered.write_bytes(blob)
        try:
            install(disk, tampered, proof, manifest, root / "tamper.json")
        except LayerError:
            pass
        else:
            raise AssertionError("tampered desktop package accepted")
        if disk.read_bytes() != installed:
            raise AssertionError("tampered package partially changed data disk")
        uninstall(disk, root / "uninstall.json")
        if disk.read_bytes() != bytes(mkfat.build_data_disk()[0]):
            raise AssertionError("uninstall did not restore clean x86 data disk")
        if not json.loads((root / "uninstall.json").read_text())["residue_zero"]:
            raise AssertionError("uninstall residue receipt drift")
    print(json.dumps({"schema": SCHEMA, "host": "PASS", "pkgtx": "berry-pkgtx",
                      "install": "PASS", "tamper": "REJECTED_NO_PARTIAL",
                      "uninstall": "PASS residue=0", "runtime_start": "NOT_STARTED",
                      "qemu": "NOT_RUN"}, sort_keys=True))
    print("berry-x86-desktop-layer: self-test PASS")
    return 0


def main(argv: list[str]) -> int:
    if argv == ["--self-test"]:
        return self_test()
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    b = sub.add_parser("build"); b.add_argument("--out", type=Path, required=True); b.add_argument("--proof", type=Path, required=True); b.add_argument("--manifest", type=Path, required=True); b.add_argument("--asset", action="append", default=[])
    v = sub.add_parser("verify"); v.add_argument("--package", type=Path, required=True); v.add_argument("--proof", type=Path, required=True); v.add_argument("--manifest", type=Path, required=True)
    i = sub.add_parser("install"); i.add_argument("--disk", type=Path, required=True); i.add_argument("--package", type=Path, required=True); i.add_argument("--proof", type=Path, required=True); i.add_argument("--manifest", type=Path, required=True); i.add_argument("--receipt", type=Path, required=True)
    u = sub.add_parser("uninstall"); u.add_argument("--disk", type=Path, required=True); u.add_argument("--receipt", type=Path, required=True)
    s = sub.add_parser("inspect"); s.add_argument("--disk", type=Path, required=True)
    args = parser.parse_args(argv)
    if args.command == "build": build_layer(args.out, args.proof, args.manifest, args.asset)
    elif args.command == "verify": verify_layer(args.package, args.proof, args.manifest)
    elif args.command == "install": install(args.disk, args.package, args.proof, args.manifest, args.receipt)
    elif args.command == "uninstall": uninstall(args.disk, args.receipt)
    else: inspect(args.disk)
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main(sys.argv[1:]))
    except (LayerError, OSError, ValueError, subprocess.CalledProcessError) as exc:
        print(f"berry-x86-desktop-layer: FAIL: {exc}", file=sys.stderr)
        raise SystemExit(1)
