#!/usr/bin/env python3
"""BSP §3.1–3.2: host-only Vendor HAL declarations and offline Cargo isolation."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib

import board_check
from board_evidence import fields, read_file, require, text
import release_lock

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tools/fixtures/vendor-bridge/display.toml"
CORE = {"kernel", "sched", "mm", "arch", "user"}


def vendor(path):
    parts = path.parts
    return parts[:1] == ("vendor-bridges",) or (parts[:1] == ("soc",) and parts[2:3] == ("vendor",))


def inventory(root):
    # Include new files before git add, without counting target trees or other checkouts.
    names = subprocess.check_output([
        "git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--",
        "Cargo.toml", "*/Cargo.toml", "bridge.toml", "*/bridge.toml",
    ], cwd=root)
    paths = {Path(os.fsdecode(name)) for name in names.split(b"\0") if name}
    declarations = {p.parent for p in paths if p.name == "bridge.toml"}
    workspaces, protected, bridges = set(), set(), {}
    for path in sorted(paths):
        if path.name != "Cargo.toml":
            continue
        cargo = tomllib.loads(read_file(root, path.as_posix()).decode())
        folder, top = path.parent, path.parts[0]
        if "workspace" in cargo and (path == Path("Cargo.toml") or top in CORE | {"soc", "vendor-bridges"}):
            workspaces.add(path)
        if "package" not in cargo:
            continue
        package = cargo["package"]
        require(isinstance(package, dict) and isinstance(package.get("metadata", {}), dict),
                f"{path}: invalid package or package.metadata")
        marker = package.get("metadata", {}).get("vendor_bridge")
        if top in CORE:
            protected.add(folder)
        if vendor(folder) or marker is True or folder in declarations:
            require(vendor(folder), f"{path}: bridge outside vendor path")
            require(folder in declarations, f"{path}: missing bridge.toml")
            require(marker is True, f"{path}: package.metadata.vendor_bridge must be true")
            bridges[folder] = package["name"]
    require(declarations == bridges.keys(), f"bridge.toml without crate: {declarations - bridges.keys()}")
    require(Path("Cargo.toml") in workspaces, "missing root workspace")
    return workspaces, protected, bridges


def cargo(root, *args):
    result = subprocess.run(["cargo", *args], cwd=root, capture_output=True, text=True,
                            env={**os.environ, "CARGO_TARGET_DIR": "cargo-target"})
    require(result.returncode == 0, f"cargo {' '.join(args)}: {result.stderr.strip()}")
    return result.stdout


def check_graph(root, workspaces, protected, bridges):
    # Resolve all target kinds, including renamed, optional and indirect dependencies.
    # Each standalone user workspace has its own lock and feature unification.
    covered = set()
    for manifest in sorted(workspaces):
        data = json.loads(cargo(root, "metadata", "--offline", "--locked", "--all-features",
                                "--format-version", "1", "--manifest-path", str(manifest)))
        edges = {node["id"]: node["dependencies"] for node in data["resolve"]["nodes"]}
        packages = {p["id"]: p for p in data["packages"]}
        targets, stack = set(), []
        for key, package in packages.items():
            path = Path(package["manifest_path"]).resolve().parent
            rel = path.relative_to(root) if path.is_relative_to(root) else path
            if vendor(rel) or (package["metadata"] or {}).get("vendor_bridge"):
                require(rel in bridges, f"{path}: unregistered bridge outside inventory")
                targets.add(key)
            if rel.parts and rel.parts[0] in CORE:
                stack.append((key, str(rel)))
            if key in edges:
                covered.add(rel)
        visited = set()
        while stack:
            key, chain = stack.pop()
            require(key not in targets, f"{manifest}: forbidden dependency: {chain}")
            if key not in visited:
                visited.add(key)
                stack.extend((dep, f"{chain} -> {packages[dep]['name']}") for dep in edges[key])
    missing = (protected | bridges.keys()) - covered
    require(not missing, f"missing from offline Cargo graph: {sorted(missing)}")


def strings(values, where, allow_empty=False):
    require(isinstance(values, list) and (values or allow_empty)
            and all(text(s) and s.strip() == s for s in values)
            and len(set(values)) == len(values), f"{where}: expected distinct strings")


def relative(path):
    require(text(path) and not any(c in path for c in "\\:\0")
            and all(part not in ("", ".", "..") for part in path.split("/")),
            f"invalid relative path: {path!r}")
    return path


def check_blobs(doc):
    entries = doc["blob"]
    if isinstance(entries, dict):
        entries = [entries]
    require(isinstance(entries, list) and entries, "missing [blob] disclosures")
    blobs = {}
    for n, blob in enumerate(entries):
        where = f"blob[{n}]"
        errors = []
        board_check._validate_blob_fields(blob, where, errors)
        require(not errors, "; ".join(errors))
        fields(blob, ("path", *board_check.BLOB_REQUIRED_FIELDS), where)
        require(board_check.HEX64_RE.fullmatch(blob["sha256"]) and blob["sha256"] != board_check.ZERO_SHA256,
                f"{where}.sha256: expected nonzero SHA-256")
        require(blob["size"] > 0, f"{where}.size: expected positive byte count")
        path = relative(blob["path"])
        require(path not in blobs, f"duplicate blob: {path}")
        blobs[path] = blob
    firmware = set(doc["hw"]["firmware"])
    require(firmware <= blobs.keys(), "firmware missing [blob] disclosure")
    require(relative(doc["vendor_component"]) in blobs.keys() - firmware,
            "vendor_component missing non-firmware [blob] disclosure")
    return blobs


def bind_lock(doc, blobs, path):
    lock = tomllib.loads(read_file(path.parent, path.name).decode())
    errors = release_lock.verify_lock(lock, path.parent if release_lock.needs_bundle(lock) else None)
    require(not errors, f"{path}: {'; '.join(errors)}")
    board = lock["inputs"]["board"]
    require(lock["inputs"]["soc"]["id"] == doc["hw"]["soc"], "lock: SoC mismatch")
    require(board["smmu_enforced"] == doc["smmu_enforced"], "lock: smmu_enforced mismatch")
    if "d7_disclosure" in doc:
        require(board["smmu_disclosure"] == doc["d7_disclosure"], "lock: D7 mismatch")
    slot, firmware = doc["slot"]["id"], doc["hw"]["firmware"]
    expected = [dict(blobs[p], slot=slot) for p in sorted(blobs.keys() - set(firmware))]
    actual = [b for b in lock.get("blobs", []) if b["slot"] == slot]
    require(sorted(actual, key=lambda b: b["path"]) == expected, f"lock: {slot} blob mismatch")
    for name in firmware:
        matches = [f for f in lock.get("firmware", []) if f["path"] == name]
        require(len(matches) == 1 and all(matches[0][k] == v for k, v in blobs[name].items()),
                f"lock: firmware mismatch: {name}")


def check_manifest(root, folder, name, doc, lock, seen):
    optional = {"release_lock", "d7_disclosure"} & doc.keys()
    fields(doc, ("schema", "id", "vendor_component", "boot_required", "smmu_enforced",
                 "hw", "slot", "cage", "blob", *optional), "bridge.toml")
    require(type(doc["schema"]) is int and doc["schema"] == 1, "expected schema = 1")
    require(text(name) and doc["id"] == name, "id must match package.name")
    require(doc["boot_required"] is False, "boot_required must be false")
    hw, slot, cage = doc["hw"], doc["slot"], doc["cage"]
    fields(hw, ("soc", "match", "firmware", "capabilities", "dma_capable"), "hw")
    require(text(hw["soc"]) and (folder.parts[0] != "soc" or hw["soc"] == folder.parts[1]), "hw.soc mismatch")
    strings(hw["match"], "hw.match")
    require(all(re.fullmatch(r"(?:dt|pci|acpi):\S+", key) for key in hw["match"]), "invalid hw.match")
    strings(hw["firmware"], "hw.firmware", allow_empty=True)
    strings(hw["capabilities"], "hw.capabilities")
    require(all(re.fullmatch(r"[a-z][a-z0-9._-]*", cap) for cap in hw["capabilities"]),
            "invalid hw.capabilities")
    require(hw["dma_capable"] is ("dma" in hw["capabilities"]), "hw.dma_capable contradicts capabilities")

    fields(slot, ("id", "l1_wire", "bcts_case_ids", "requires", "on_missing_req", "dead_policy"), "slot")
    require(text(slot["id"]) and slot["id"].startswith("drv-"), "slot.id must be a driver slot")
    errors = []
    board_check._check_frozen_cases(slot["id"], slot, "slot", errors)
    require(not errors, "; ".join(errors))
    strings(slot["requires"], "slot.requires", allow_empty=True)
    require(slot["on_missing_req"] in ("degrade", "skip"), "slot.on_missing_req must degrade or skip")
    require(slot["dead_policy"] in ("degrade", "restart-on-dead"), "unsafe slot.dead_policy")

    fields(cage, ("process", "el", "restricted", "smmu_domain"), "cage")
    require(cage["el"] == "EL0" and cage["restricted"] is True, "expected restricted EL0 cage")
    require(isinstance(doc["smmu_enforced"], bool), "smmu_enforced must be boolean")
    domain, disclosure = cage["smmu_domain"], doc.get("d7_disclosure")
    if doc["smmu_enforced"]:
        require(domain not in ("none", "shared", "disabled", "off") and disclosure is None,
                "expected independent smmu_domain without D7")
    else:
        require(domain == "none", "disabled SMMU requires smmu_domain = none")
        if hw["dma_capable"] or disclosure is not None:
            require(text(disclosure) and re.fullmatch(r"ADR-82-D7:\s*\S.*", disclosure),
                    "DMA without SMMU requires explicit D7 disclosure")
    for field, value in (("id", name), ("process", cage["process"]), ("smmu_domain", domain)):
        if field == "smmu_domain" and domain == "none":
            continue
        require(text(value) and re.fullmatch(r"[a-z][a-z0-9._-]*", value), f"invalid {field}")
        require((field, value) not in seen, f"shared {field}: {value}")
        seen.add((field, value))

    blobs = check_blobs(doc)
    if "release_lock" in doc:
        named = root / relative(doc["release_lock"])
        require(named.resolve() == named and (lock is None or lock.resolve() == named),
                "release_lock path mismatch or symlink")
        lock = named
    require(disclosure is None or lock is not None, "D7 requires release.lock.toml")
    if lock is not None:
        bind_lock(doc, blobs, lock)
    return lock is not None


def audit(root, lock=None):
    workspaces, protected, bridges = inventory(root)
    require(lock is None or bridges, "release lock supplied with no bridge to bind")
    seen, bound = set(), 0
    for folder, name in bridges.items():
        path = folder / "bridge.toml"
        try:
            doc = tomllib.loads(read_file(root, path.as_posix()).decode())
            bound += check_manifest(root, folder, name, doc, lock, seen)
        except ValueError as exc:
            raise ValueError(f"{path}: {exc}") from exc
    check_graph(root, workspaces, protected, bridges)
    return len(bridges), len(workspaces), bound


def fixture(root, mutations):
    """Use real TOML, lock verification and offline Cargo graphs, never a mocked edge list."""
    subprocess.run(["git", "init", "-q"], cwd=root, check=True)
    raw = FIXTURE.read_text(encoding="utf-8")
    doc = tomllib.loads(raw)
    marker = "\n[package.metadata]\nvendor_bridge = true\n"

    def crate(folder, name, extra=""):
        path = root / folder / "Cargo.toml"
        (path.parent / "src").mkdir(parents=True)
        (path.parent / "src/lib.rs").touch()
        path.write_text(f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n{extra}')
        return path

    (root / "Cargo.toml").write_text('[workspace]\nresolver = "2"\nmembers = ["kernel", "vendor-bridges/display"]\n')
    kernel = crate("kernel", "berry-kernel")
    path = crate("vendor-bridges/display", doc["id"], marker).with_name("bridge.toml")
    path.write_text(raw)
    cargo(root, "generate-lockfile", "--offline")
    require(audit(root) == (1, 1, 0), "synthetic inventory/graph drift")
    if not mutations:
        return

    single = raw.rsplit("[[blob]]", 1)[0].replace("[[blob]]", "[blob]")
    path.write_text(single.replace('firmware = ["fw/fixture-display.bin"]', 'firmware = []'))
    require(audit(root) == (1, 1, 0), "single [blob] drift")
    rejected = []

    def reject(reason):
        try:
            audit(root)
        except ValueError as exc:
            require(reason in str(exc), f"expected {reason}, got: {exc}")
            rejected.append(reason)
        else:
            raise AssertionError(f"unexpected PASS: {reason}")

    path.unlink()
    reject("missing bridge.toml")
    for key in board_check.BLOB_REQUIRED_FIELDS:
        line = next(s for s in raw.splitlines() if s.startswith(key + " ="))
        path.write_text(raw.replace(line, "", 1))
        reject(f"必填字段 '{key}'")
    for before, after, reason in (
        ("boot_required = false", "boot_required = true", "boot_required"),
        ('"EL0"', '"EL1"', "restricted EL0"),
        ("restricted = true", "restricted = false", "restricted EL0"),
        ("berry-guiproto/hdi", "android/binder", "l1_wire"),
        ("[slot]", '[slot]\nprivate_wire = "binder"', "slot: 字段"),
        ('"degrade"', '"fail"', "on_missing_req"),
        ('"restart-on-dead"', '"block-boot"', "dead_policy"),
        ("dma_capable = true", "dma_capable = false", "dma_capable"),
        ("smmu_enforced = true", "smmu_enforced = 1", "smmu_enforced"),
        ("3d700980", "not-hex", "sha256"),
        (doc["blob"][1]["sha256"], "0" * 64, "sha256"),
        ("size = 15", "size = true", "size"),
        ("size = 15", "size = -1", "size"),
        ("size = 32", "size = 0", "size"),
        ("blobs/fixture-display.so", "blobs/other.so", "vendor_component"),
        ("fw/fixture-display.bin", "fw/other.bin", "firmware missing"),
    ):
        path.write_text(raw.replace(before, after, 1))
        reject(reason)

    unisolated = raw.replace("smmu_enforced = true", "smmu_enforced = false").replace(
        '"fixture-display-domain"', '"none"')
    path.write_text(unisolated)
    reject("explicit D7")
    disclosure = "ADR-82-D7: synthetic fixture without SMMU"
    d7 = f'd7_disclosure = "{disclosure}"\n' + unisolated
    path.write_text(d7)
    reject("D7 requires release.lock.toml")
    lock = root / "release.lock.toml"
    spec = release_lock._sample_spec("L1_ASSEMBLABLE")
    spec["inputs"]["soc"]["id"] = doc["hw"]["soc"]
    spec["inputs"]["board"].update(id="fixture-board", smmu_disclosure=disclosure)
    spec["blobs"] = [dict(doc["blob"][0], slot=doc["slot"]["id"])]
    spec["firmware"] = [dict(doc["blob"][1], subsystem="display")]
    valid = release_lock.generate_lock(spec)[1]
    lock.write_text(valid)
    require(audit(root, lock) == (1, 1, 1), "locked D7 fixture drift")
    path.write_text('release_lock = "release.lock.toml"\n' + d7)
    require(audit(root) == (1, 1, 1), "named release_lock drift")
    for row, key, value, reason in (
        (spec["inputs"]["board"], "smmu_disclosure", "ADR-82-D7: another board", "D7 mismatch"),
        (spec["inputs"]["board"], "smmu_enforced", True, "smmu_enforced mismatch"),
        (spec["blobs"][0], "sha256", "a" * 64, "blob mismatch"),
        (spec["blobs"][0], "slot", "drv-elsewhere", "blob mismatch"),
        (spec["firmware"][0], "size", 99, "firmware mismatch"),
    ):
        old, row[key] = row[key], value
        lock.write_text(release_lock.generate_lock(spec)[1])  # valid seal, wrong binding
        reject(reason)
        row[key] = old
    lock.write_text(valid.replace("fixture-board", "tampered-board"))
    reject("canonical_sha256")

    path.write_text(raw)
    other = crate("soc/fixture-soc/vendor/second", "berry-other", marker + "[workspace]\n")
    cargo(root, "generate-lockfile", "--offline", "--manifest-path", str(other))
    other = other.with_name("bridge.toml")
    shared = raw.replace(doc["id"], "berry-other").replace("fixture-display-domain", "second-domain")
    other.write_text(shared.replace('process = "fixture-display"', 'process = "second"'))
    require(audit(root) == (2, 2, 0), "independent cages/SoC vendor inventory drift")
    other.write_text(shared)
    reject("shared process")
    other.parent.rename(root / "misplaced")
    reject("outside vendor path")
    (root / "misplaced/bridge.toml").unlink()
    reject("outside vendor path")  # the Cargo marker alone still identifies a moved bridge
    (root / "misplaced/Cargo.toml").unlink()

    dep = f'\n[dependencies]\naliased = {{ package = "{doc["id"]}", path = "../vendor-bridges/display", optional = true }}\n'
    original = kernel.read_text()
    kernel.write_text(original + dep)
    cargo(root, "generate-lockfile", "--offline")
    reject("forbidden dependency: kernel -> " + doc["id"])
    kernel.write_text(original)
    cargo(root, "generate-lockfile", "--offline")
    crate("adapter", "adapter", "[workspace]\n" + dep.replace(", optional = true", ""))
    crate("user", "app", '[workspace]\n[dependencies]\nadapter = { path = "../adapter" }\n')
    cargo(root, "generate-lockfile", "--offline", "--manifest-path", "user/Cargo.toml")
    reject("forbidden dependency: user -> adapter -> " + doc["id"])
    print(f"synthetic: SMMU + locked D7 PASS; mutations rejected={len(rejected)}: {', '.join(rejected)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--self-test", action="store_true", help="run synthetic positive and negative cases")
    mode.add_argument("--release-lock", type=Path, help="bind inventory to this release.lock.toml")
    args = parser.parse_args()
    try:
        with tempfile.TemporaryDirectory(dir=ROOT, prefix=".vendor-bridge-") as tmp:
            fixture(Path(tmp), args.self_test)
        if not args.self_test:
            count, graphs, bound = audit(ROOT, args.release_lock)
            print(f"inventory={count} offline_graphs={graphs} locked_bridges={bound} synthetic=PASS")
    except (OSError, ValueError, TypeError, KeyError, AssertionError, subprocess.CalledProcessError) as exc:
        print(f"vendor-bridge: FAIL: {exc}", file=sys.stderr)
        return 1
    print("vendor-bridge: PASS static=host-only runtime_cage=NOT_PROVEN hardware=NOT_PROVEN")
    return 0


if __name__ == "__main__":
    sys.exit(main())
