#!/usr/bin/env python3
"""SDM660/R11s: join reviewed declarations or a four-source lock to BSP §6 records, offline."""
from __future__ import annotations

import argparse
from importlib import import_module
import json
from pathlib import Path
import sys
import tomllib

import board_check
from board_evidence import REQUIRED, fields, read_file, require, text
import release_lock
from source_topology import INPUT_SECTIONS, platform_interval

# Reuse the crate gate's exact bridge.toml parser and lock binding (not its Cargo CLI).
vendor = import_module("check-vendor-bridge")
ROOT = Path(__file__).resolve().parents[1]
BOARD = "qcom-sdm660-r11s"
DESCRIPTOR = f"tools/boards/{BOARD}.toml"
PRODUCT = f"products/{BOARD}-phone/product.toml"
PINS = f"products/{BOARD}-phone/local-inputs.toml"
PROFILE = f"boards/{BOARD}/bringup.lock.toml"
PIL = ("modem", "adsp", "cdsp", "venus", "wlan")
ABSENT = "NOT_PROVEN"


def load(root, name, digest=None):
    return tomllib.loads(read_file(root, name, digest).decode())


def exact(table, expected, where):
    fields(table, expected.keys(), where)
    for key, value in expected.items():
        require(type(table[key]) is type(value) and table[key] == value, f"{where}.{key}: mismatch")


def check_layout(root, soc):
    for path in (root / "tools/boards").glob("*.toml"):
        if path != root / DESCRIPTOR:
            require(load(path.parent, path.name)["board"]["id"] != BOARD, f"duplicate board: {path.name}")
    # The shared driver HAL and capability API are core crates, not board-owned implementations.
    shared = ("berry-hal", "berry-driver")
    for name in shared:
        require(load(root, f"user/{name}/Cargo.toml")["package"]["name"] == name, f"missing core {name}")
    for base in (f"soc/{soc}", f"boards/{BOARD}", f"tools/boards/{BOARD}", Path(PRODUCT).parent, "vendor-bridges"):
        for path in (root / base).rglob("Cargo.toml"):
            cargo = load(root, path.relative_to(root).as_posix())
            require(cargo.get("package", {}).get("name") not in shared, f"shared HAL shadow: {path}")


def check_inputs(root, doc, release, inputs):
    """No implicit external artifacts. Source topology and stage records are verified by verify_lock."""
    pins = doc["bindings"]
    common = ("soc_sha256", "hal_sha256", "hal_cap_sha256", "bcts_sha256")
    board = load(root, DESCRIPTOR)
    b = board["board"]
    require(b["id"] == BOARD and b["soc"] == board["soc"]["family"] == "qcom-sdm660"
            and b["arch"] == "aarch64" and b["entry_el"] == "el1" and b["tier"] != "sim"
            and board["boot_protocol"]["dtb_source"] == "x0" and board["dram_policy"]["no_map_strict"] is True,
            "expected R11s EL1 runtime FDT and no-map policy")
    check_layout(root, b["soc"])
    product = load(root, PRODUCT)["product"]
    require(product["form"] == "phone", "expected phone product")
    version = load(root, "Cargo.toml")["workspace"]["package"]["version"]
    level = load(root, "tools/abi.toml")["platform"]["level"]
    lo, hi = platform_interval(b["platform_level_req"])
    require(type(level) is int and lo <= level <= hi, "platform_level outside board range")
    exact(doc["target"], dict(board_id=BOARD, board_rev=b["board_rev"], soc=b["soc"], arch=b["arch"],
                              product=product["name"], platform_level=level), "target")

    if release is None:
        require(doc["scope"] == "local-declarations" and not inputs, "expected local declarations without inputs")
        fields(pins, (*common, "local_inputs_sha256"), "bindings")
        read_file(root, PINS, pins["local_inputs_sha256"])
        errors = board_check.check_local_inputs(root / DESCRIPTOR, root / PRODUCT, root / PINS)
        require(not errors, "; ".join(errors))
        lock = None
    else:
        require(doc["scope"] == "release-bundle", "release requires release-bundle scope")
        fields(pins, (*common, "board_sha256", "release_lock_sha256", "source_manifest_sha256"), "bindings")
        read_file(root, DESCRIPTOR, pins["board_sha256"])
        lock = load(release.parent, release.name, pins["release_lock_sha256"])
        # Mandatory source pin makes board_check verify the actual topology, assets and
        # evidence under the lock directory even for Stage 0 (not the old bare L1 path).
        chain = lock["supply_chain"]
        require(isinstance(chain, dict) and text(chain.get("source_manifest_path")) and
                chain.get("source_manifest_sha256") == pins["source_manifest_sha256"], "source manifest binding")
    errors = board_check.check_file(root / DESCRIPTOR, release, root / PRODUCT if release else None)
    require(not errors, "; ".join(errors))
    read_file(root, board["recovery"]["restore_runbook"])
    if lock is not None:
        errors = release_lock.verify_l1_machine_inputs(lock, inputs)
        require(not errors, "; ".join(errors))
        require(lock["inputs"]["core"]["version"] == version and lock["platform_level"] == level,
                "release core version/platform_level mismatch")
        require(platform_interval(lock["inputs"]["board"]["platform_level_req"]) == (lo, hi), "board range mismatch")
        ver = lock["verification"]
        require(ver.get("form_factor") == product["form"] and ver["claim_level"] != "L2_SIM_BOOTED"
                and not any(k.startswith("sim_") for k in ver), "expected phone lock without simulated evidence")
        if ver.get("bringup_stage", 0) < 5:
            require(ver.get("bcts_result") != "pass" and "bcts_report_sha256" not in ver,
                    "unbound BCTS claim before Stage 5")

    # These paths are fixed in core, never redirected by an external board package.
    read_file(root, "user/berry-hal/src/lib.rs", pins["hal_sha256"])
    read_file(root, "user/berry-driver/src/hal_cap.rs", pins["hal_cap_sha256"])
    read_file(root, f"soc/{b['soc']}/src/lib.rs", pins["soc_sha256"])
    frozen = load(root, f"tools/bcts/frozen/bcts-t2@{level}.toml", pins["bcts_sha256"])
    require((frozen["suite"], frozen["tier"], frozen["platform_revision"]) == ("bcts", 2, level), "wrong BCTS tier")
    return board, lock, version, frozen


def check_api(root, api, board, frozen, lock, release):
    devices = [p for p in board["peripherals"] if "slot" in p]
    slots = [p["slot"] for p in devices]
    require(all(text(s) for s in slots) and len(set(slots)) == len(slots), "duplicate or invalid slot")
    fields(api, slots, "bridge_api")
    active, seen = set(), set()
    for dev in devices:
        slot = dev["slot"]
        row = api[slot]
        fields(row, ("l1_wire", "ops", "bridge"), slot)
        matches = [c for c in frozen["contract"] if c["id"] == slot]
        require(len(matches) <= 1, f"{slot}: ambiguous frozen contract")
        wire, ops = ABSENT, {}
        if matches:
            wire = matches[0]["interface"]
            for op in matches[0]["op"]:
                require(op["name"] not in ops and op["num"] not in ops.values(), f"{slot}: duplicate op")
                ops[op["name"]] = op["num"]
        require(row["l1_wire"] == wire, f"{slot}: l1_wire mismatch")
        exact(row["ops"], ops, f"{slot}.ops")
        ref = row["bridge"]
        if not dev.get("vendor_bridge"):
            require(ref == ABSENT, f"{slot}: no declared vendor bridge")
            continue
        require(release is not None, f"{slot}: active bridge requires release lock")
        fields(ref, ("path", "sha256"), f"{slot}.bridge")
        bridge = load(root, ref["path"], ref["sha256"])
        path = Path(ref["path"])
        require(path.name == "bridge.toml" and vendor.vendor(path.parent), f"{slot}: bridge location")
        pkg = load(root, (path.parent / "Cargo.toml").as_posix())["package"]
        require(pkg["metadata"]["vendor_bridge"] is True, f"{slot}: missing crate declaration")
        vendor.check_manifest(root, path.parent, pkg["name"], bridge, release, seen)
        contract, exported = dev["vendor_contract"], bridge["slot"]
        vendor.strings(dev["match"], f"{slot}.match")
        require(exported["id"] == slot and exported["l1_wire"] == wire
                and set(exported["bcts_case_ids"]) == set(contract["bcts_case_ids"])
                and set(bridge["hw"]["match"]).intersection(dev["match"])
                and bridge["vendor_component"] == contract["blob_path"]
                and bridge["cage"]["smmu_domain"] == contract["smmu_domain"]
                and bridge.get("d7_disclosure", "") == contract["d7_disclosure"]
                and exported["on_missing_req"] == contract["missing_policy"]
                and exported["dead_policy"] == contract["dead_policy"], f"{slot}: board/bridge contract mismatch")
        active.add(slot)
    if lock is not None:
        require({b["slot"] for b in lock.get("blobs", [])} == active, "unbound release blob slot")
    return active


def check_firmware(pins, board, lock):
    fields(pins, PIL, "firmware")
    disclosed, paths = {}, set()
    for ref in board.get("firmware_refs", []):
        name, path = ref["subsystem"], vendor.relative(ref["path"])
        require(name in PIL and path not in paths, "unexpected or duplicate firmware reference")
        paths.add(path)
        if ref["sha256"] == board_check.ZERO_SHA256 or ref["size"] == 0:
            require(ref["sha256"] == board_check.ZERO_SHA256 and ref["size"] == 0 and ref["required"] is False,
                    f"{name}: incomplete or required placeholder")
            continue
        disclosed[path] = {k: ref[k] for k in release_lock.FIRMWARE_KEYS}
    rows = lock.get("firmware", []) if lock else []
    require(len(rows) == len(disclosed) and {f["path"]: f for f in rows} == disclosed,
            "board/lock firmware paths, digests or disclosure mismatch")
    digests = {}
    for fw in rows:
        digests.setdefault(fw["subsystem"], {})[fw["path"]] = fw["sha256"]
    exact(pins, {name: digests.get(name, ABSENT) for name in PIL}, "firmware")
    return set(digests)


def check_stages(rows, lock, release, bridges, firmware):
    require(isinstance(rows, list) and len(rows) == len(REQUIRED), "expected stages 0..5")
    records = []
    if lock is not None and lock["verification"].get("bringup_stage", 0) > 0:
        ver = lock["verification"]
        # board_check has verified berry.bringup.v1, each JSON, its markers and inputs.
        evidence = load(release.parent, ver["evidence_path"], ver["device_evidence_sha256"])
        require(evidence["source"] == "hw", "simulated records cannot bind device probes")
        require(set(evidence["slots"]) == bridges | firmware, "evidence slot inventory mismatch")
        records = evidence["stages"]
        if ver["bringup_stage"] == 5:
            require(bridges and firmware, "Stage 5 needs actual bridge and PIL slots")
    states = []
    for i, row in enumerate(rows):
        fields(row, ("stage", "probes"), f"Stage {i}")
        require(type(row["stage"]) is int and row["stage"] == i, f"Stage {i}: skipped or duplicate")
        kinds = set(REQUIRED[i])
        if i == 5:
            kinds.update(f"slot:{s}" for s in bridges | firmware)
        if i < len(records):
            expected = {a["kind"]: a["sha256"] for a in records[i]["artifacts"]}
            fields(expected, kinds, f"Stage {i} records")
            states.append("RECORDS_BOUND")
        else:
            expected = dict.fromkeys(kinds, ABSENT)
            states.append(ABSENT)
        exact(row["probes"], expected, f"Stage {i} probes")
    return states


def audit(root, profile, release=None, inputs=None):
    doc = load(profile.parent, profile.name)
    fields(doc, ("schema", "scope", "target", "bindings", "bridge_api", "firmware", "stages"), "bringup")
    require(doc["schema"] == "berry.vendor-bringup.v1", "unsupported bringup schema")
    board, lock, version, frozen = check_inputs(root, doc, release, inputs or {})
    bridges = check_api(root, doc["bridge_api"], board, frozen, lock, release)
    firmware = check_firmware(doc["firmware"], board, lock)
    stages = check_stages(doc["stages"], lock, release, bridges, firmware)
    return {"schema": "berry.vendor-bringup-result.v1", "scope": doc["scope"], "static": "PASS",
            **doc["target"], "core_version": version, "board_support_level": board["board"]["support_level"],
            "release_lock": "BOUND" if lock else "NOT_RUN", "sources": "BOUND" if lock else "in-tree",
            "input_bindings": "BOUND" if lock else "NOT_RUN", "input_layers": list(INPUT_SECTIONS) if lock else [],
            "source_independence": ABSENT, "inventory": len(bridges), "vendor_bridges": sorted(bridges),
            "firmware": doc["firmware"], "stages": stages, "runtime_cage": ABSENT, "runtime_pil": ABSENT,
            "hardware": ABSENT,
            "limits": "Offline only: no Git mirrors, device probes, or runtime isolation checks."
                      + ("" if lock else " Local declarations; no release or evidence bundle.")}


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", type=Path, nargs="?", const=ROOT / PROFILE, metavar="MANIFEST")
    mode.add_argument("--self-test", action="store_true")
    parser.add_argument("--release-lock", type=Path)
    parser.add_argument("--input-file", action="append", default=[], metavar="LAYER=PATH")
    args = parser.parse_args()
    if args.self_test:
        if args.release_lock or args.input_file:
            parser.error("self-test is synthetic only")
        from vendor_bringup_fixture import self_test
        self_test(audit, ROOT)
        return 0
    inputs = {}
    for item in args.input_file:
        layer, _, path = item.partition("=")
        if layer not in INPUT_SECTIONS or layer in inputs or not path:
            parser.error("expected unique --input-file core|soc|board|product=PATH")
        inputs[layer] = Path(path)
    try:
        result = audit(ROOT, args.check or ROOT / PROFILE, args.release_lock, inputs)
        print(json.dumps(result, sort_keys=True))
    except (OSError, ValueError, TypeError, KeyError, AttributeError, RecursionError) as exc:
        print(f"vendor-bringup: FAIL: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
