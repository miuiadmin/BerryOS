#!/usr/bin/env python3
"""board_check.py —— tools/boards/*.toml 板级描述 schema = 1 校验器。

契约来源：
  - .agents/plans/bsp/design.md §2（schema = 1，未知键硬拒）
  - docs/BSP与板级平台契约标准-v1.0.md（[blob] 五字段、ADR-82-D7 无 SMMU 披露）
  - docs/能力分级与弹性伸缩架构规范-v1.0.md（[hardware_caps] 枚举白名单）

用法：
  python3 tools/board_check.py <board.toml> [...]
  python3 tools/board_check.py --all
  python3 tools/board_check.py --selftest
"""
from __future__ import annotations

import argparse
import copy
import re
import sys
import tempfile
import tomllib
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_BOARDS_DIR = REPO_ROOT / "tools" / "boards"

REQUIRED_SECTIONS: tuple[str, ...] = (
    "board",
    "soc",
    "boot_protocol",
    "dram_policy",
    "hardware_caps",
    "recovery",
)

ALLOWED_TOP_KEYS: frozenset[str] = frozenset({
    "schema",
    "board",
    "soc",
    "boot_protocol",
    "dram_policy",
    "hardware_caps",
    "peripherals",
    "firmware_refs",
    "recovery",
    "power_budget",
    "blob",
    "blobs",
})

# 枚举白名单（单一事实源，与 .agents/plans/bsp/design.md §2 及能力分级规范对齐）。
ENTRY_EL_VALUES: frozenset[str] = frozenset({"el1", "el2"})
ARCH_VALUES: frozenset[str] = frozenset({"aarch64", "x86_64"})
TIER_VALUES: frozenset[str] = frozenset({"sim", "bringup", "supported"})
SUPPORT_LEVEL_VALUES: frozenset[str] = frozenset({
    "L1_ASSEMBLABLE",
    "L2_SIM_BOOTED",
    "L3_HW_INSTALLED",
    "L4_SUPPORTED",
})
GIC_VERSION_VALUES: frozenset[str] = frozenset({"v2", "v3", "v2-or-v3"})
PSCI_CONDUIT_VALUES: frozenset[str] = frozenset({"dt", "hvc", "smc"})
BOOT_KIND_VALUES: frozenset[str] = frozenset({
    "uefi-berryboot",
    "linux-arm64-fdt",
    "android-aboot-img",
    "qemu-direct",
})
DTB_SOURCE_VALUES: frozenset[str] = frozenset({"handoff", "x0", "appended", "fwcfg"})
DRAM_MODE_VALUES: frozenset[str] = frozenset({"dynamic-memmap", "dynamic-fdt"})
RECOVERY_METHOD_VALUES: frozenset[str] = frozenset({
    "qemu-reset",
    "uefi-ab",
    "fastboot",
    "edl-9008",
    "sd-reflash",
})
GPU_KIND_VALUES: frozenset[str] = frozenset({
    "G0_NONE",
    "G1_SW_RASTER",
    "G2_ENTRY_GPU",
    "G3_MID_GPU",
    "G4_FLAGSHIP_GPU",
})
POWER_TIER_VALUES: frozenset[str] = frozenset({
    "P0_MAINS_SERVER",
    "P1_MICRO_BATTERY",
    "P2_MOBILE_BATTERY",
    "P3_LARGE_BATTERY",
})
SCREEN_TIER_VALUES: frozenset[str] = frozenset({
    "S0_HEADLESS",
    "S1_MICRO_WEARABLE",
    "S2_COMPACT_HANDHELD",
    "S3_MEDIUM_TABLET",
    "S4_LARGE_DESKTOP",
})
SHELL_KIND_VALUES: frozenset[str] = frozenset({"none", "watch", "phone", "tablet", "desktop"})
# HardwareCaps (tierface/src/lib.rs) 字段域；板表中的 CPU 核数与 RAM 保持正值约束。
HARDWARE_CAPS_INT_RANGES = {
    "nr_cpus": (1, 0xFFFF),
    "max_cpu_capacity": (0, 1024),
    "ram_mib": (1, 0xFFFFFFFF),
    "primary_width_vp": (0, 0xFFFFFFFF),
    "battery_energy_mwh": (0, 0xFFFFFFFF),
    "panel_max_hz": (0, 0xFFFF),
}
HARDWARE_CAPS_BOOL_FIELDS = ("is_symmetric_domains", "has_display", "panel_free_range")
HARDWARE_CAPS_KEYS = frozenset({
    *HARDWARE_CAPS_INT_RANGES, *HARDWARE_CAPS_BOOL_FIELDS,
    "gpu_kind", "power_kind", "power_tier", "screen_tier", "shell_kind",
})
ABSENT_POLICY_VALUES: frozenset[str] = frozenset({"fail-not-ready", "disable-feature"})
VENDOR_CONTRACT_REQUIRED: tuple[str, ...] = (
    "blob_slot", "blob_path", "blob_sha256", "blob_usage",
    "el0_cage", "l1_wire", "smmu_domain", "d7_disclosure",
    "missing_policy", "dead_policy", "bcts_case_ids",
)
VENDOR_CONTRACT_ALLOWED = frozenset(VENDOR_CONTRACT_REQUIRED)

BLOB_REQUIRED_FIELDS: tuple[str, ...] = ("license", "origin", "sha256", "size", "usage")
HEX64_RE = re.compile(r"^[0-9a-f]{64}$")


def _is_int(v: Any) -> bool:
    return isinstance(v, int) and not isinstance(v, bool)


def _is_nonempty_str(v: Any) -> bool:
    return isinstance(v, str) and len(v.strip()) > 0


def _validate_blob_fields(obj: Any, where: str, errors: list[str]) -> None:
    if not isinstance(obj, dict):
        errors.append(f"{where} 须为表（dict）")
        return
    for field in BLOB_REQUIRED_FIELDS:
        if field not in obj:
            errors.append(f"{where} 缺少 [blob] 必填字段 {field!r}")
    for str_field in ("license", "origin", "usage"):
        if str_field in obj and not _is_nonempty_str(obj[str_field]):
            errors.append(f"{where}.{str_field} 须为非空字符串")
    if "sha256" in obj:
        sha = obj["sha256"]
        if not isinstance(sha, str) or not HEX64_RE.match(sha):
            errors.append(f"{where}.sha256 须为 64 位小写十六进制串（实际：{sha!r}）")
    if "size" in obj:
        sz = obj["size"]
        if not _is_int(sz) or sz < 0:
            errors.append(f"{where}.size 须为非负整数（实际：{sz!r}）")


def _check_enum(
    table: dict[str, Any],
    key: str,
    allowed: frozenset[str],
    section: str,
    errors: list[str],
    *,
    required: bool = True,
) -> None:
    if key not in table:
        if required:
            errors.append(f"[{section}] 缺少必填字段 {key!r}")
        return
    val = table[key]
    if not isinstance(val, str) or val not in allowed:
        errors.append(
            f"[{section}].{key} 值 {val!r} 不在白名单 {sorted(allowed)} 内"
        )


def validate_board_data(data: dict[str, Any], label: str = "<board>") -> list[str]:
    """校验已解析的板表字典；返回错误列表（空列表即通过）。"""
    errors: list[str] = []
    if not isinstance(data, dict):
        return [f"{label}: 顶层须为 TOML 表"]

    # 1. schema = 1
    schema = data.get("schema")
    if not _is_int(schema) or schema != 1:
        errors.append(f"{label}: 顶层 schema 须为整数 1（实际：{schema!r}）")

    # 2. 禁止未知顶层键
    unknown_top = sorted(set(data.keys()) - ALLOWED_TOP_KEYS)
    if unknown_top:
        errors.append(f"{label}: 禁止未知顶层键：{unknown_top}")

    # 3. 必填顶层节
    for sec in REQUIRED_SECTIONS:
        if sec not in data:
            errors.append(f"{label}: 缺少必填节 [{sec}]")
        elif not isinstance(data[sec], dict):
            errors.append(f"{label}: [{sec}] 须为表（dict）")

    # 4. [board]
    board = data.get("board")
    if isinstance(board, dict):
        for req_str in ("id", "name", "board_rev", "soc", "platform_level_req"):
            if not _is_nonempty_str(board.get(req_str)):
                errors.append(f"[board].{req_str} 须为非空字符串")
        _check_enum(board, "arch", ARCH_VALUES, "board", errors)
        _check_enum(board, "entry_el", ENTRY_EL_VALUES, "board", errors)
        _check_enum(board, "tier", TIER_VALUES, "board", errors)
        _check_enum(board, "support_level", SUPPORT_LEVEL_VALUES, "board", errors)
        smmu_enforced = board.get("smmu_enforced")
        if not isinstance(smmu_enforced, bool):
            errors.append("[board].smmu_enforced 须为布尔值")
        elif not smmu_enforced:
            if not _is_nonempty_str(board.get("smmu_disclosure")):
                errors.append(
                    "[board].smmu_enforced = false 时须提供非空 [board].smmu_disclosure（ADR-82-D7）"
                )

    # 5. [soc]
    soc = data.get("soc")
    if isinstance(soc, dict):
        if not _is_nonempty_str(soc.get("family")):
            errors.append("[soc].family 须为非空字符串")
        _check_enum(soc, "gic_version", GIC_VERSION_VALUES, "soc", errors)
        _check_enum(soc, "psci_conduit", PSCI_CONDUIT_VALUES, "soc", errors)
        if not isinstance(soc.get("dma_coherent"), bool):
            errors.append("[soc].dma_coherent 须为布尔值")
        if not _is_int(soc.get("cache_line_bytes")) or soc["cache_line_bytes"] <= 0:
            errors.append("[soc].cache_line_bytes 须为正整数")
        if not _is_int(soc.get("timer_freq_fallback_hz")) or soc["timer_freq_fallback_hz"] < 0:
            errors.append("[soc].timer_freq_fallback_hz 须为非负整数")

    # 6. [boot_protocol]
    bp = data.get("boot_protocol")
    if isinstance(bp, dict):
        _check_enum(bp, "kind", BOOT_KIND_VALUES, "boot_protocol", errors)
        _check_enum(bp, "fallback_kind", BOOT_KIND_VALUES, "boot_protocol", errors, required=False)
        _check_enum(bp, "dtb_source", DTB_SOURCE_VALUES, "boot_protocol", errors)
        for req_str in ("entry_abi", "image_format"):
            if not _is_nonempty_str(bp.get(req_str)):
                errors.append(f"[boot_protocol].{req_str} 须为非空字符串")
        if not isinstance(bp.get("acpi_allowed"), bool):
            errors.append("[boot_protocol].acpi_allowed 须为布尔值")
        ec = bp.get("early_console")
        if not isinstance(ec, dict):
            errors.append("[boot_protocol.early_console] 须为表")
        elif not _is_nonempty_str(ec.get("kind")):
            errors.append("[boot_protocol.early_console].kind 须为非空字符串")

    # 7. [dram_policy]
    dp = data.get("dram_policy")
    if isinstance(dp, dict):
        _check_enum(dp, "mode", DRAM_MODE_VALUES, "dram_policy", errors)
        if not _is_int(dp.get("min_ram_mib")) or dp["min_ram_mib"] <= 0:
            errors.append("[dram_policy].min_ram_mib 须为正整数")
        if not _is_int(dp.get("max_window_mib")) or dp["max_window_mib"] <= 0:
            errors.append("[dram_policy].max_window_mib 须为正整数")
        for req_str in ("ramoops_mode", "reserved_source"):
            if not _is_nonempty_str(dp.get(req_str)):
                errors.append(f"[dram_policy].{req_str} 须为非空字符串")
        if not isinstance(dp.get("no_map_strict"), bool):
            errors.append("[dram_policy].no_map_strict 须为布尔值")

    # 8. [hardware_caps]
    hc = data.get("hardware_caps")
    if isinstance(hc, dict):
        for key in sorted(hc.keys() - HARDWARE_CAPS_KEYS):
            errors.append(f"[hardware_caps].{key} 未知字段")
        _check_enum(hc, "gpu_kind", GPU_KIND_VALUES, "hardware_caps", errors)
        has_power_tier = "power_tier" in hc
        has_power_kind = "power_kind" in hc
        if not has_power_tier and not has_power_kind:
            errors.append("[hardware_caps] 缺少必填供电分级字段 'power_tier' 或 'power_kind'")
        if has_power_tier:
            _check_enum(hc, "power_tier", POWER_TIER_VALUES, "hardware_caps", errors)
        if has_power_kind:
            _check_enum(hc, "power_kind", POWER_TIER_VALUES, "hardware_caps", errors)
        if "screen_tier" in hc:
            _check_enum(hc, "screen_tier", SCREEN_TIER_VALUES, "hardware_caps", errors)
        if "shell_kind" in hc:
            _check_enum(hc, "shell_kind", SHELL_KIND_VALUES, "hardware_caps", errors)
        for field, (lower, upper) in HARDWARE_CAPS_INT_RANGES.items():
            if field in hc and (not _is_int(hc[field]) or not lower <= hc[field] <= upper):
                errors.append(f"[hardware_caps].{field} 须为 {lower}..={upper} 范围内的整数")
        for field in HARDWARE_CAPS_BOOL_FIELDS:
            if field in hc and not isinstance(hc[field], bool):
                errors.append(f"[hardware_caps].{field} 须为布尔值")

    # 9. [recovery]
    rec = data.get("recovery")
    if isinstance(rec, dict):
        _check_enum(rec, "method", RECOVERY_METHOD_VALUES, "recovery", errors)
        _check_enum(rec, "fallback_method", RECOVERY_METHOD_VALUES, "recovery", errors, required=False)
        for req_str in ("restore_runbook", "serial_access", "brick_risk"):
            if not _is_nonempty_str(rec.get(req_str)):
                errors.append(f"[recovery].{req_str} 须为非空字符串")
        if not isinstance(rec.get("stock_backup_partitions"), list):
            errors.append("[recovery].stock_backup_partitions 须为数组")

    # 10. [blob] / [[blobs]] / [[firmware_refs]] 五字段完整性校验
    blob_count = 0
    if "blob" in data:
        b = data["blob"]
        if isinstance(b, dict):
            _validate_blob_fields(b, "[blob]", errors)
            blob_count += 1
        elif isinstance(b, list):
            for idx, item in enumerate(b):
                _validate_blob_fields(item, f"[[blob]][{idx}]", errors)
                blob_count += 1
        else:
            errors.append("[blob] 须为表或表数组")

    if "blobs" in data:
        bs = data["blobs"]
        if not isinstance(bs, list):
            errors.append("[[blobs]] 须为表数组")
        else:
            for idx, item in enumerate(bs):
                _validate_blob_fields(item, f"[[blobs]][{idx}]", errors)
                blob_count += 1

    if "firmware_refs" in data:
        fws = data["firmware_refs"]
        if not isinstance(fws, list):
            errors.append("[[firmware_refs]] 须为表数组")
        else:
            for idx, item in enumerate(fws):
                _validate_blob_fields(item, f"[[firmware_refs]][{idx}]", errors)
                if (isinstance(item, dict) and isinstance(board, dict)
                        and board.get("support_level") != "L1_ASSEMBLABLE"
                        and (item.get("sha256") == "0" * 64 or item.get("size") == 0)):
                    errors.append(f"[[firmware_refs]][{idx}] 仅 L1 允许固件占位")
                blob_count += 1

    # 11. [[peripherals]]
    if "peripherals" in data:
        periphs = data["peripherals"]
        if not isinstance(periphs, list):
            errors.append("[[peripherals]] 须为表数组")
        else:
            for idx, p in enumerate(periphs):
                if not isinstance(p, dict):
                    errors.append(f"[[peripherals]][{idx}] 须为表")
                    continue
                if not _is_nonempty_str(p.get("id")):
                    errors.append(f"[[peripherals]][{idx}].id 须为非空字符串")
                _check_enum(
                    p, "absent_policy", ABSENT_POLICY_VALUES,
                    f"peripherals[{idx}]", errors,
                )
                if "blob" in p:
                    _validate_blob_fields(p["blob"], f"[[peripherals]][{idx}].blob", errors)
                    blob_count += 1
                if p.get("vendor_bridge") is True:
                    contract = p.get("vendor_contract")
                    if not isinstance(contract, dict):
                        errors.append(f"[[peripherals]][{idx}] vendor_bridge=true 缺少 vendor_contract 槽位合同")
                    else:
                        unknown = sorted(set(contract) - VENDOR_CONTRACT_ALLOWED)
                        if unknown:
                            errors.append(f"[[peripherals]][{idx}].vendor_contract 未知字段：{unknown}")
                        for key in VENDOR_CONTRACT_REQUIRED:
                            if key not in contract:
                                errors.append(f"[[peripherals]][{idx}].vendor_contract 缺少 {key!r}")
                        for key in ("blob_slot", "blob_path", "blob_usage", "el0_cage", "l1_wire", "smmu_domain", "d7_disclosure", "missing_policy", "dead_policy"):
                            if key in contract and not _is_nonempty_str(contract[key]):
                                errors.append(f"[[peripherals]][{idx}].vendor_contract.{key} 须为非空字符串")
                        if "blob_sha256" in contract and (not isinstance(contract["blob_sha256"], str) or not HEX64_RE.match(contract["blob_sha256"])):
                            errors.append(f"[[peripherals]][{idx}].vendor_contract.blob_sha256 须为 64 位小写十六进制串")
                        cases = contract.get("bcts_case_ids")
                        if not isinstance(cases, list) or not cases or not all(_is_nonempty_str(x) for x in cases):
                            errors.append(f"[[peripherals]][{idx}].vendor_contract.bcts_case_ids 须为非空字符串数组")
                        if p.get("slot") != contract.get("blob_slot"):
                            errors.append(f"[[peripherals]][{idx}] vendor_contract.blob_slot 须与 peripheral.slot 一致")
                        if isinstance(p.get("blob"), dict) and contract.get("blob_sha256") != p["blob"].get("sha256"):
                            errors.append(f"[[peripherals]][{idx}] vendor_contract.blob_sha256 须与 peripheral.blob.sha256 一致")
                        if contract.get("blob_path") and p.get("blob_path") and contract.get("blob_path") != p.get("blob_path"):
                            errors.append(f"[[peripherals]][{idx}] vendor_contract.blob_path 须与 peripheral blob 路径一致")
                        if contract.get("missing_policy") not in ABSENT_POLICY_VALUES or contract.get("dead_policy") not in ABSENT_POLICY_VALUES:
                            errors.append(f"[[peripherals]][{idx}] vendor_contract missing/dead policy 非法")
                        if contract.get("smmu_domain") == "none" and not _is_nonempty_str(contract.get("d7_disclosure")):
                            errors.append(f"[[peripherals]][{idx}] 无 SMMU 域时须提供 D7 披露")
                if p.get("vendor_bridge") is True and blob_count == 0 and "blob" not in p:
                    errors.append(
                        f"[[peripherals]][{idx}] 声明 vendor_bridge = true 但缺少 [blob] / [[firmware_refs]] 五字段披露"
                    )

    return errors


def _check_lock_binding(board: dict[str, Any], lock: dict[str, Any], root: Path) -> list[str]:
    """Compare a validated declaration to a structurally checked release lock."""
    from release_lock import check_platform_level_req, verify_lock

    ver = lock.get("verification")
    errors = verify_lock(lock, root if isinstance(ver, dict) and ver.get("bringup_stage") else None)
    if errors:
        return errors
    locked = lock["inputs"]["board"]
    pairs = [
        (f"inputs.board.{key}", locked[key], board[key])
        for key in ("id", "board_rev", "entry_el", "smmu_enforced")
    ]
    pairs.extend((
        ("inputs.soc.id", lock["inputs"]["soc"]["id"], board["soc"]),
        ("target_arch", lock["target_arch"], board["arch"]),
    ))
    for field, actual, expected in pairs:
        if actual != expected:
            errors.append(f"{field}={actual!r} 与板表声明 {expected!r} 不一致")
    if not check_platform_level_req(lock["platform_level"], board["platform_level_req"]):
        errors.append("platform_level 不满足板表 [board].platform_level_req")
    claim = lock["verification"]["claim_level"]
    # 已验证的枚举均以 L1…L4 开头；比较等级而非跨等级继承证据。
    if int(claim[1]) > int(board["support_level"][1]):
        errors.append(f"verification.claim_level={claim} 超过板表 support_level={board['support_level']}")
    return errors


def _check_product_binding(path: Path, board: dict[str, Any], lock: dict[str, Any]) -> list[str]:
    import hashlib
    from berry_assemble import Reject, validate_product_document

    try:
        if path.is_symlink() or not path.is_file():
            return [f"{path}: 产品清单须为普通文件"]
        raw = path.read_bytes()
        product = validate_product_document(tomllib.loads(raw.decode("utf-8")), str(path), lite=True)
    except (OSError, UnicodeError, ValueError, Reject) as exc:
        return [f"{path}: 产品清单校验失败：{exc}"]
    locked = lock["inputs"]["product"]
    comparisons = (
        ("product.board", product.board, board["id"]),
        ("platform.arch", product.arch, lock["target_arch"]),
        ("platform.build_type", product.build_type, lock["build_type"]),
        ("inputs.product.id", locked["id"], product.name),
        ("inputs.product.vendor", locked["vendor"], product.vendor),
        ("inputs.product.manifest_sha256", locked["manifest_sha256"], hashlib.sha256(raw).hexdigest()),
    )
    errors = [f"{field} 与选定产品绑定不一致" for field, left, right in comparisons if left != right]
    if not product.form:
        errors.append("product.form: 发行产品清单须声明形态")
    return errors


def check_file(path: Path, lock_file: Path | None = None,
               product_file: Path | None = None) -> list[str]:
    if product_file is not None and lock_file is None:
        return ["产品绑定须提供发行锁"]
    try:
        raw = path.read_bytes()
    except OSError as exc:
        return [f"{path}: 读取失败：{exc}"]
    try:
        data = tomllib.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
        return [f"{path}: TOML 解析失败：{exc}"]
    errs = validate_board_data(data, label=str(path))
    if path.resolve().is_relative_to(DEFAULT_BOARDS_DIR.resolve()):
        rec = data.get("recovery")
        if isinstance(rec, dict) and _is_nonempty_str(rec.get("restore_runbook")):
            rb = REPO_ROOT / str(rec["restore_runbook"])
            if not rb.is_file():
                errs.append(f"[recovery].restore_runbook 目标不存在：{rec['restore_runbook']}")
    if not errs and lock_file is not None:
        try:
            lock = tomllib.loads(lock_file.read_text(encoding="utf-8"))
        except (OSError, UnicodeError, tomllib.TOMLDecodeError) as exc:
            return [f"{lock_file}: release lock 读取失败：{exc}"]
        errs.extend(_check_lock_binding(data["board"], lock, lock_file.parent))
        if not errs and lock["verification"].get("bringup_stage", 0) > 0:
            for ref in data.get("firmware_refs", []):
                if not any(all(fw.get(k) == ref.get(k) for k in ("subsystem", "size", "sha256"))
                           for fw in lock.get("firmware", [])):
                    errs.append("firmware_refs 与发行锁固件不一致或仍为占位")
            if lock["verification"]["claim_level"] == "L4_SUPPORTED":
                slots = {blob["slot"] for blob in lock.get("blobs", [])}
                for dev in data.get("peripherals", []):
                    if dev.get("vendor_bridge") is True and (not _is_nonempty_str(dev.get("slot"))
                                                              or dev["slot"] not in slots):
                        errs.append(f"Stage 5 厂商槽 {dev.get('slot')} 缺独立 blob 与验收记录")
        if not errs and product_file is not None:
            errs.extend(_check_product_binding(product_file, data["board"], lock))
    return errs


def check_local_inputs(board_path: Path, product_path: Path, pins_path: Path) -> list[str]:
    """Check reviewed L1 declarations only. No remote identity or boot claim."""
    import hashlib
    from berry_assemble import Reject, validate_product_document

    try:
        for path in (board_path, product_path, pins_path):
            if path.is_symlink() or not path.is_file():
                return [f"{path}: local input must be a regular file"]
        board_raw, product_raw = board_path.read_bytes(), product_path.read_bytes()
        data = tomllib.loads(board_raw.decode())
        errors = validate_board_data(data, label=str(board_path))
        if errors:
            return errors
        product = validate_product_document(tomllib.loads(product_raw.decode()), str(product_path), lite=True)
        pins = tomllib.loads(pins_path.read_text(encoding="utf-8"))
    except (OSError, ValueError, Reject) as exc:
        return [f"local input: {exc}"]
    board = data["board"]
    if board["support_level"] != "L1_ASSEMBLABLE":
        return ["local inputs require L1_ASSEMBLABLE, not a release or device claim"]
    if product.board != board["id"] or product.arch != board["arch"] or not product.form:
        return ["product.board / platform.arch / product.form mismatch"]
    expected = {
        "schema": 1, "scope": "local-declarations", "claim_level": board["support_level"],
        "board": board["id"], "product": product.name, "arch": product.arch, "form": product.form,
        "board_sha256": hashlib.sha256(board_raw).hexdigest(),
        "product_sha256": hashlib.sha256(product_raw).hexdigest(),
    }
    return [f"local input mismatch: {key}" for key in sorted(expected.keys() | pins.keys())
            if key not in expected or type(pins.get(key)) is not type(expected[key])
            or pins[key] != expected[key]]


def _selftest() -> int:
    legs = 0
    fails = 0

    def leg(name: str, cond: bool, detail: str = "") -> None:
        nonlocal legs, fails
        legs += 1
        if not cond:
            fails += 1
            suffix = f"（{detail}）" if detail else ""
            print(f"board_check: selftest FAIL: {name}{suffix}", file=sys.stderr)

    # ① 真表全过
    real_boards = sorted(DEFAULT_BOARDS_DIR.glob("*.toml"))
    leg("真表目录非空（≥2 块参考板）", len(real_boards) >= 2, f"count={len(real_boards)}")
    for bp in real_boards:
        errs = check_file(bp)
        leg(f"真表通过：{bp.name}", errs == [], "; ".join(errs))

    # 基准合成板表（从真表拷贝，确保含完整节与合法值）
    base_data = tomllib.loads((DEFAULT_BOARDS_DIR / "qemu-virt.toml").read_text(encoding="utf-8"))
    base_data["firmware_refs"] = [dict(license="test", origin="fixture", usage="test", sha256="a" * 64, size=1)]
    for field, value in (("size", 0), ("sha256", "0" * 64)):
        bad = copy.deepcopy(base_data)
        bad["firmware_refs"][0][field] = value
        leg(f"L2 板表拒固件占位 {field}", any("仅 L1" in e for e in validate_board_data(bad)))
    base_data["hardware_caps"]["power_tier"] = "P0_MAINS_SERVER"
    base_data["hardware_caps"]["screen_tier"] = "S0_HEADLESS"
    leg("合成正例（含 power_tier + screen_tier）通过", validate_board_data(base_data) == [])

    # ② 缺失必填节逐一拒
    for sec in REQUIRED_SECTIONS:
        mut = copy.deepcopy(base_data)
        del mut[sec]
        errs = validate_board_data(mut)
        leg(f"缺必填节 [{sec}] 拒", len(errs) > 0, str(errs))

    # ③ 错误 schema 拒
    mut = copy.deepcopy(base_data)
    mut["schema"] = 2
    leg("schema = 2 拒", len(validate_board_data(mut)) > 0)

    # ④ 禁止未知顶层键
    mut = copy.deepcopy(base_data)
    mut["rogue_section"] = {"x": 1}
    leg("未知顶层键拒", any("未知顶层键" in e for e in validate_board_data(mut)))

    caps_vectors = [
        ("max_cpu_capcity", 1024),
        ("max_cpu_capacity", 1025),
        ("max_cpu_capacity", True),
        ("nr_cpus", 65536),
        ("ram_mib", 2**32),
        ("primary_width_vp", "360"),
        ("is_symmetric_domains", "yes"),
        ("battery_energy_mwh", -1),
        ("panel_max_hz", 65536),
        ("panel_free_range", 1),
    ]
    for key, value in caps_vectors:
        mut = copy.deepcopy(base_data)
        mut["hardware_caps"][key] = value
        errs = validate_board_data(mut)
        leg(f"[hardware_caps].{key}={value!r} 拒", any(
            f"[hardware_caps].{key} " in e for e in errs
        ), str(errs))

    mut = copy.deepcopy(base_data)
    caps = mut["hardware_caps"]
    del caps["power_kind"]  # 历史 power_tier 仍可单独出现。
    caps.update(max_cpu_capacity=0, has_display=False, primary_width_vp=0,
                battery_energy_mwh=0, panel_max_hz=0, panel_free_range=False)
    leg("合法零值及历史 power_tier 单独使用", validate_board_data(mut) == [])

    # ⑤ 枚举白名单拒面（7 枚全部覆盖）
    bad_enums = [
        ("board", "entry_el", "el3"),
        ("soc", "gic_version", "v4"),
        ("soc", "psci_conduit", "irq"),
        ("board", "support_level", "L9_FAKE"),
        ("hardware_caps", "gpu_kind", "G9_IMAGINARY"),
        ("hardware_caps", "power_tier", "P9_FUSION"),
        ("hardware_caps", "screen_tier", "S9_HOLOGRAM"),
    ]
    for sec, key, bad_val in bad_enums:
        mut = copy.deepcopy(base_data)
        mut[sec][key] = bad_val
        errs = validate_board_data(mut)
        leg(f"坏枚举 [{sec}].{key}={bad_val} 拒", len(errs) > 0, str(errs))

    # ⑥ [blob] 五字段拒面（顶层 [blob] 缺字段 / firmware_refs 缺字段 / 坏 sha256 / vendor_bridge 无 blob）
    mut = copy.deepcopy(base_data)
    mut["blob"] = {
        "license": "Proprietary",
        "origin": "vendor-drop",
        "sha256": "a" * 64,
        "size": 1024,
        # 故意缺 usage
    }
    leg("顶层 [blob] 缺 usage 拒", any("usage" in e for e in validate_board_data(mut)))

    mut = copy.deepcopy(base_data)
    del mut["firmware_refs"][0]["origin"]
    leg("[[firmware_refs]] 缺 origin 拒", any("origin" in e for e in validate_board_data(mut)))

    mut = copy.deepcopy(base_data)
    mut["firmware_refs"][0]["sha256"] = "not-a-sha256"
    leg("[[firmware_refs]] 坏 sha256 拒", any("sha256" in e for e in validate_board_data(mut)))

    mut = copy.deepcopy(base_data)
    del mut["firmware_refs"]
    mut["peripherals"] = [{
        "id": "gpu-bridge",
        "class": "gpu",
        "bus": "mmio",
        "match": ["dt:vendor,gpu"],
        "vendor_bridge": True,
        "required": False,
        "absent_policy": "disable-feature",
    }]
    leg("vendor_bridge 无 [blob] 披露拒", any("vendor_bridge" in e for e in validate_board_data(mut)))

    # ⑥b vendor bridge slot contract: all required fields and cross-slot binding.
    vendor_fixture = copy.deepcopy(base_data)
    vendor_fixture["peripherals"] = [{
        "id": "gpu-bridge", "class": "gpu", "bus": "mmio", "match": ["dt:test,gpu"],
        "slot": "drv-test", "vendor_bridge": True, "required": False,
        "absent_policy": "disable-feature", "blob": {
            "license": "test", "origin": "fixture", "usage": "bridge", "sha256": "a" * 64, "size": 1,
        },
        "vendor_contract": {
            "blob_slot": "drv-test", "blob_path": "blobs/test.so", "blob_sha256": "a" * 64,
            "blob_usage": "bridge", "el0_cage": "required", "l1_wire": "wire-v1",
            "smmu_domain": "none", "d7_disclosure": "ADR-82-D7 fixture",
            "missing_policy": "disable-feature", "dead_policy": "disable-feature",
            "bcts_case_ids": ["BCTS-TEST-POS", "BCTS-TEST-NEG"],
        },
    }]
    leg("vendor bridge 完整槽位合同通过", validate_board_data(vendor_fixture) == [])
    for key in VENDOR_CONTRACT_REQUIRED:
        mut = copy.deepcopy(vendor_fixture)
        del mut["peripherals"][0]["vendor_contract"][key]
        leg(f"vendor contract 缺 {key} 拒", any("vendor_contract" in e for e in validate_board_data(mut)))
    mut = copy.deepcopy(vendor_fixture)
    mut["peripherals"][0]["vendor_contract"]["blob_slot"] = "other-slot"
    leg("vendor contract 跨槽绑定拒", any("blob_slot" in e for e in validate_board_data(mut)))
    mut = copy.deepcopy(vendor_fixture)
    mut["peripherals"][0]["vendor_contract"]["blob_sha256"] = "b" * 64
    leg("vendor contract blob hash 漂移拒", any("blob_sha256" in e for e in validate_board_data(mut)))
    mut = copy.deepcopy(vendor_fixture)
    mut["peripherals"][0]["vendor_contract"]["bcts_case_ids"] = []
    leg("vendor contract BCTS 空引用拒", any("bcts_case_ids" in e for e in validate_board_data(mut)))

    mut = copy.deepcopy(base_data)
    mut["board"]["smmu_enforced"] = False
    mut["board"]["smmu_disclosure"] = ""
    leg("smmu_enforced=false 缺披露拒", any("smmu_disclosure" in e for e in validate_board_data(mut)))

    # ⑧ 文件路径端到端坏 TOML 拒
    with tempfile.TemporaryDirectory() as td:
        bad_file = Path(td) / "bad.toml"
        bad_file.write_text("schema = 1\nunknown_top = 123\n", encoding="utf-8")
        leg("文件面端到端拒未知顶层键与缺节", len(check_file(bad_file)) >= 2)

    # ⑨ 配对模式：用真实板表和合成锁对拍，不把这些夹具当作实机证据。
    from release_lock import _sample_spec, generate_lock

    with tempfile.TemporaryDirectory() as td:
        lock_file = Path(td) / "release.lock.toml"
        for board_id in ("qcom-sdm660-r11s", "qemu-virt"):
            bp = DEFAULT_BOARDS_DIR / f"{board_id}.toml"
            board = tomllib.loads(bp.read_text(encoding="utf-8"))["board"]
            base = _sample_spec("L1_ASSEMBLABLE")
            for key in ("id", "board_rev", "entry_el", "smmu_enforced", "smmu_disclosure"):
                base["inputs"]["board"][key] = board[key]
            base["inputs"]["soc"]["id"] = board["soc"]
            lock_file.write_text(generate_lock(base)[1], encoding="utf-8")
            errs = check_file(bp, lock_file)
            leg(f"{board_id} 合成 L1 锁配对", not errs, str(errs))

        bp = DEFAULT_BOARDS_DIR / "qcom-sdm660-r11s.toml"
        base = _sample_spec("L1_ASSEMBLABLE")
        for section, field, value, diagnostic in (
            ("board", "id", "qemu-virt", "inputs.board.id"),
            ("board", "board_rev", "other-rev", "inputs.board.board_rev"),
            ("soc", "id", "other-soc", "inputs.soc.id"),
            ("board", "entry_el", "el2", "inputs.board.entry_el"),
            ("board", "smmu_enforced", True, "inputs.board.smmu_enforced"),
        ):
            mut = copy.deepcopy(base)
            mut["inputs"][section][field] = value
            lock_file.write_text(generate_lock(mut)[1], encoding="utf-8")
            errs = check_file(bp, lock_file)
            leg(f"配对拒 {field} 漂移", len(errs) == 1 and diagnostic in errs[0], str(errs))
        mut = copy.deepcopy(base)
        mut["target_arch"] = "x86_64"
        lock_file.write_text(generate_lock(mut)[1], encoding="utf-8")
        errs = check_file(bp, lock_file)
        leg("配对拒 arch 漂移", len(errs) == 1 and "target_arch" in errs[0], str(errs))
        mut = copy.deepcopy(base)
        mut["platform_level"] = 2
        for component in ("soc", "board", "product"):
            mut["inputs"][component]["platform_level_req"] = ">=1, <3"
        lock_file.write_text(generate_lock(mut)[1], encoding="utf-8")
        errs = check_file(bp, lock_file)
        leg("配对拒板表范围外的实际 level", len(errs) == 1 and "[board].platform_level_req" in errs[0], str(errs))
        from board_evidence_fixture import fixture, write_assets
        sim = _sample_spec("L2_SIM_BOOTED")
        write_assets(lock_file.parent, sim)
        fixture(lock_file.parent, sim)
        lock_file.write_text(generate_lock(sim, root_dir=lock_file.parent)[1], encoding="utf-8")
        errs = check_file(bp, lock_file)
        leg("板表未升级时拒更高等级", len(errs) == 1 and "verification.claim_level" in errs[0], str(errs))

    # Real registry recipe, synthetic declarations only (no vendor artifacts).
    with tempfile.TemporaryDirectory() as td:
        import hashlib
        bp = DEFAULT_BOARDS_DIR / "qcom-sdm660-r11s.toml"
        recipe = REPO_ROOT / "products/qcom-sdm660-r11s-phone/product.toml"
        raw = recipe.read_bytes()
        lock_file = Path(td) / "release.lock.toml"
        base = _sample_spec("L1_ASSEMBLABLE")
        base["build_type"] = "userdebug"
        base["inputs"]["product"].update(
            id="berryos-r11s-phone", vendor="berryos", manifest_sha256=hashlib.sha256(raw).hexdigest())
        lock_file.write_text(generate_lock(base)[1], encoding="utf-8")
        problems = check_file(bp, lock_file, recipe)
        leg("R11s 真产品清单与合成 L1 锁配对", not problems, str(problems))
        edited = Path(td) / "product.toml"
        edited.write_bytes(raw + b"\n# byte drift\n")
        problems = check_file(bp, lock_file, edited)
        leg("产品语义不变时仍拒绝字节漂移",
            len(problems) == 1 and "manifest_sha256" in problems[0], str(problems))
        for old, new, field in (
            (b'board = "qcom-sdm660-r11s"', b'board = "qemu-virt"', "product.board"),
            (b'arch = "aarch64"', b'arch = "x86_64"', "platform.arch"),
            (b'build_type = "userdebug"', b'build_type = "user"', "platform.build_type"),
            (b'name = "berryos-r11s-phone"', b'name = "different-phone"', "inputs.product.id"),
            (b'vendor = "berryos"', b'vendor = "other-vendor"', "inputs.product.vendor"),
        ):
            changed = raw.replace(old, new, 1)
            edited.write_bytes(changed)
            spec = copy.deepcopy(base)
            spec["inputs"]["product"]["manifest_sha256"] = hashlib.sha256(changed).hexdigest()
            lock_file.write_text(generate_lock(spec)[1], encoding="utf-8")
            problems = check_file(bp, lock_file, edited)
            leg(f"产品重新散列后仍拒 {field} 漂移",
                len(problems) == 1 and field in problems[0], str(problems))

        pins = recipe.with_name("local-inputs.toml")
        problems = check_local_inputs(bp, recipe, pins)
        leg("在仓 L1 声明双摘要", not problems, str(problems))
        for where in ("board", "product"):
            changed = Path(td) / "local-edited.toml"
            changed.write_bytes((bp if where == "board" else recipe).read_bytes() + b"\n# drift\n")
            pair = (changed, recipe) if where == "board" else (bp, changed)
            problems = check_local_inputs(*pair, pins)
            leg(f"本地 {where} 字节漂移", problems == [f"local input mismatch: {where}_sha256"], str(problems))
        edited.write_bytes(raw.replace(b'board = "qcom-sdm660-r11s"', b'board = "qemu-virt"'))
        problems = check_local_inputs(bp, edited, pins)
        leg("本地板产品错配", any("product.board" in problem for problem in problems))
        changed.write_bytes(pins.read_bytes().replace(b"schema = 1", b"schema = true"))
        leg("本地 schema 拒布尔值", bool(check_local_inputs(bp, recipe, changed)))

    if fails:
        print(f"board_check: FAIL: selftest {fails}/{legs} 腿红", file=sys.stderr)
        return 1
    print(f"board_check: selftest ok（{legs} 腿）")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="BerryOS 板级描述 schema = 1 校验器")
    ap.add_argument("files", nargs="*", help="待校验的板级 .toml 路径")
    ap.add_argument("--all", action="store_true", help="校验 tools/boards/*.toml 全部板表")
    ap.add_argument("--selftest", action="store_true", help="运行校验器自检")
    ap.add_argument("--release-lock", type=Path, help="对指定的一份板表校验发行锁声明")
    ap.add_argument("--product-manifest", type=Path, help="同时核验产品清单的内容和语义绑定")
    ap.add_argument("--local-inputs", type=Path, help="只对账 L1 板表及产品声明，不验证四仓或实机")
    args = ap.parse_args(argv)
    if args.local_inputs is not None:
        if args.all or args.selftest or args.release_lock or len(args.files) != 1 or not args.product_manifest:
            ap.error("--local-inputs 须与一份板表和 --product-manifest 同用，不能混用发行锁")
        errors = check_local_inputs(Path(args.files[0]), args.product_manifest, args.local_inputs)
        for message in errors:
            print(f"board_check: FAIL: {message}", file=sys.stderr)
        if errors:
            return 1
        print("board_check: PASS L1 local declarations only; four-repository release and device NOT verified")
        return 0
    if args.product_manifest is not None and args.release_lock is None:
        ap.error("--product-manifest 须与 --release-lock 同用")

    if args.release_lock is not None and (args.all or args.selftest or len(args.files) != 1):
        ap.error("--release-lock 须与恰好一份板表路径同用")
    if args.selftest:
        return _selftest()

    targets: list[Path] = []
    if args.all:
        targets.extend(sorted(DEFAULT_BOARDS_DIR.glob("*.toml")))
        if not targets:
            print(f"board_check: FAIL: {DEFAULT_BOARDS_DIR} 下未找到 *.toml", file=sys.stderr)
            return 1
    for f in args.files:
        targets.append(Path(f))

    if not targets:
        ap.error("须传入板表路径、--all 或 --selftest")

    any_err = False
    for path in targets:
        errs = check_file(path, args.release_lock, args.product_manifest)
        if errs:
            any_err = True
            for e in errs:
                print(f"board_check: FAIL: {path.name}: {e}", file=sys.stderr)
        else:
            suffix = "（发行锁与选定板表声明一致）" if args.release_lock is not None else ""
            print(f"board_check: ok {path.name}{suffix}")

    if any_err:
        return 1
    print(f"board_check: PASS（{len(targets)} 份板表全过）")
    return 0


if __name__ == "__main__":
    sys.exit(main())
