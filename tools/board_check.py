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
ZERO_SHA256 = "0" * 64


def _is_int(v: Any) -> bool:
    return isinstance(v, int) and not isinstance(v, bool)


def _is_nonempty_str(v: Any) -> bool:
    return isinstance(v, str) and len(v.strip()) > 0


def _is_x86(board: Any) -> bool:
    """[board].arch == "x86_64" → BSP §2.1/§2.3 UEFI/ACPI 条件分支（其余按 aarch64）。"""
    return isinstance(board, dict) and board.get("arch") == "x86_64"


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


def _check_frozen_cases(slot: str, contract: dict[str, Any], where: str, errors: list[str]) -> None:
    """只认核心仓当前平台代次的同槽 Tier 2 wire 及正、负例，不接受板包自报的用例。"""
    try:
        tools = REPO_ROOT / "tools"
        level = tomllib.loads((tools / "abi.toml").read_text(encoding="utf-8"))["platform"]["level"]
        if not _is_int(level) or level < 0:
            raise ValueError("平台代次无效")
        path = tools / "bcts" / "frozen" / f"bcts-t2@{level}.toml"
        frozen = tomllib.loads(path.read_text(encoding="utf-8"))
        if (frozen["suite"], frozen["tier"], frozen["platform_revision"]) != ("bcts", 2, level):
            raise ValueError("冻结件代次或层级不符")
        (entry,) = (c for c in frozen["contract"] if c["id"] == slot)
        interface = entry["interface"]
        kinds = {case["id"]: case["kind"] for case in entry["case"]}
        if (not _is_nonempty_str(interface) or len(kinds) != len(entry["case"])
                or any(k not in ("pos", "neg") for k in kinds.values())):
            raise ValueError("槽位协议或冻结用例身份无效")
    except (OSError, KeyError, TypeError, ValueError) as exc:
        errors.append(f"{where}: BCTS 冻结件缺失、无同槽唯一合同或内容无效（{slot}）：{exc}")
        return
    if contract["l1_wire"] != interface:
        errors.append(f"{where}.l1_wire 与 BCTS 槽位 {slot} 的标准接口不符")
    ids = contract["bcts_case_ids"]
    if (not isinstance(ids, list) or not all(_is_nonempty_str(k) for k in ids)
            or len(set(ids)) != len(ids) or {kinds.get(k) for k in ids} != {"pos", "neg"}):
        errors.append(f"{where}.bcts_case_ids 只接受同槽已冻结、无重复且含正负例的 case ID")


def _vendor_blob_sources(data: dict[str, Any], dev: dict[str, Any]) -> list[dict[str, Any]]:
    """只收本外设内嵌披露或显式标注同槽的顶层披露。固件、邻槽都不是本槽的供应者。"""
    sources = []
    if isinstance(dev.get("blob"), dict):
        sources.append(dev["blob"])
    for name in ("blob", "blobs"):
        rows = data.get(name, [])
        if isinstance(rows, dict):
            rows = [rows]
        if isinstance(rows, list):
            sources.extend(row for row in rows if isinstance(row, dict) and row.get("slot") == dev["slot"])
    return sources


def _check_vendor_slot(data: dict[str, Any], dev: dict[str, Any], idx: int,
                       seen: set[tuple[str, str]], errors: list[str]) -> None:
    where = f"peripherals[{idx}].vendor_contract"
    contract = dev.get("vendor_contract")
    if not isinstance(contract, dict):
        errors.append(f"{where}: vendor_bridge=true 缺少槽位合同")
        return
    if set(contract) != VENDOR_CONTRACT_ALLOWED:
        errors.append(f"{where} 字段不符：缺少 {sorted(VENDOR_CONTRACT_ALLOWED - contract.keys())}，"
                      f"多出 {sorted(contract.keys() - VENDOR_CONTRACT_ALLOWED)}")
        return
    slot = dev.get("slot")
    if not isinstance(slot, str) or not re.fullmatch(r"drv-[a-z0-9]+(?:-[a-z0-9]+)*", slot):
        errors.append(f"{where}: 须有明确的 drv-* 驱动槽位")
        return
    if slot != contract["blob_slot"]:
        errors.append(f"{where}.blob_slot 须与 peripheral.slot 一致")
    if dev.get("required") is not False or dev.get("absent_policy") != "disable-feature":
        errors.append(f"{where}: 厂商桥不得阻塞基础启动")
    if contract["missing_policy"] not in ("disable-feature", "degrade", "skip"):
        errors.append(f"{where}.missing_policy 须降级或跳过")
    if contract["dead_policy"] not in ("disable-feature", "degrade", "restart-on-dead"):
        errors.append(f"{where}.dead_policy 须降级或按 DEAD 重启")
    if contract["el0_cage"] != "required":
        errors.append(f"{where}.el0_cage 须为 required")
    path, digest = contract["blob_path"], contract["blob_sha256"]
    if (not _is_nonempty_str(path) or "\\" in path or ":" in path or "\x00" in path
            or any(part in ("", ".", "..") for part in path.split("/"))):
        errors.append(f"{where}.blob_path 须为规范的包内相对路径")
    if not _is_nonempty_str(contract["blob_usage"]):
        errors.append(f"{where}.blob_usage 须声明用途")
    if not isinstance(digest, str) or not HEX64_RE.fullmatch(digest):
        errors.append(f"{where}.blob_sha256 须为 64 位小写十六进制串")
    board = data.get("board")
    if not isinstance(board, dict):
        return  # 必填节校验已报错。
    domain, disclosure = contract["smmu_domain"], contract["d7_disclosure"]
    if board.get("smmu_enforced") is True:
        if (not isinstance(domain, str) or not re.fullmatch(r"[a-z][a-z0-9._-]*", domain)
                or domain in ("none", "shared", "disabled", "off") or disclosure != ""):
            errors.append(f"{where}.smmu_domain 须独立命名，启用时 d7_disclosure 留空")
    elif (domain != "none" or not isinstance(disclosure, str)
          or not re.fullmatch(r"ADR-82-D7:\s*\S.*", disclosure)):
        errors.append(f"{where}: 无 SMMU 时须声明 none 和逐槽 d7_disclosure（ADR-82-D7: 原因）")
    for key, value in (("slot", slot), ("blob_path", path), ("smmu_domain", domain)):
        if not isinstance(value, str) or (key == "smmu_domain" and value == "none"):
            continue
        if (key, value) in seen:
            errors.append(f"{where}: 不同桥不得复用 {key}={value!r}")
        seen.add((key, value))

    if digest == ZERO_SHA256:
        errors.append(f"{where}.blob_sha256 不接受全零占位；只预留硬件时勿启用 vendor_bridge")
    sources = _vendor_blob_sources(data, dev)
    _check_frozen_cases(slot, contract, where, errors)
    if len(sources) != 1:
        errors.append(f"{where}: vendor_bridge 须有且仅有一份本槽 blob 五字段披露")
        return
    blob = sources[0]
    if blob.get("slot", slot) != slot:
        errors.append(f"{where}.blob_slot 与内嵌 blob.slot 错绑")
    if not _is_int(blob.get("size")) or blob["size"] <= 0:
        errors.append(f"{where}: blob.size 须为正整数字节数")
    for key in ("path", "sha256", "usage"):
        if contract[f"blob_{key}"] != blob.get(key):
            errors.append(f"{where}.blob_{key} 与本槽 blob 披露不符")


def _vendor_summary(data: dict[str, Any]) -> str:
    """板表通过后才出回执；静态绑定不等价于厂商件实跑。"""
    count = sum(p.get("vendor_bridge") is True for p in data.get("peripherals", []))
    status = "PASS" if count else "NOT_RUN"
    return f"vendor_contract={status} declared={count} hardware=NOT_PROVEN"


def _check_vendor_lock(data: dict[str, Any], lock: dict[str, Any]) -> list[str]:
    """仅在板表和锁各自合法后调用；同槽名不代表同一份制品。"""
    bridges = {dev["slot"]: dev for dev in data.get("peripherals", []) if dev.get("vendor_bridge") is True}
    errors = []
    for slot, dev in bridges.items():
        (disclosed,) = _vendor_blob_sources(data, dev)
        matches = [b for b in lock.get("blobs", []) if b["slot"] == slot]
        if len(matches) != 1 or any(matches[0][k] != disclosed[k] for k in ("path", *BLOB_REQUIRED_FIELDS)):
            errors.append(f"厂商槽 {slot} 与发行锁 blob 路径或五字段不一致，或存在缺件、重复")
    # L1 Stage 0 仍允许 BSP §5.2 的纯装配示例；取证阶段不接受锁携带未声明的驱动桥。
    if lock["verification"].get("bringup_stage", 0) > 0:
        for blob in lock.get("blobs", []):
            if blob["slot"].startswith("drv-") and blob["slot"] not in bridges:
                errors.append(f"发行锁驱动槽 {blob['slot']} 未声明 vendor_bridge=true")
    return errors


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
        # BSP §2.1/§2.3 架构条件化：x86_64 UEFI 入口无 AArch64 特权级概念；
        # aarch64 板必填 entry_el。
        if _is_x86(board):
            if "entry_el" in board:
                errors.append("[board].entry_el：x86_64 无 AArch64 特权级概念，须省略（BSP §2.1 UEFI 入口）")
        else:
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
        if _is_x86(board):
            # BSP §2.1/§2.3：x86_64 以 ACPI 为枚举源，无 GIC / PSCI，二者须省略而非伪填。
            for arm_only in ("gic_version", "psci_conduit"):
                if arm_only in soc:
                    errors.append(f"[soc].{arm_only}：x86_64 无 GIC/PSCI，须省略（BSP §2.3 ACPI 为主枚举源）")
        else:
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
        if _is_x86(board):
            # BSP §2.3：x86_64 UEFI 平台固定以 ACPI 为主硬件枚举源——不得声明 dtb_source，
            # 且 acpi_allowed 必须为 true。
            if "dtb_source" in bp:
                errors.append("[boot_protocol].dtb_source：x86_64 以 ACPI 为主枚举源，须省略（BSP §2.3）")
            if bp.get("acpi_allowed") is not True:
                errors.append("[boot_protocol].acpi_allowed：x86_64 须为 true（BSP §2.3 ACPI 为主枚举源）")
        else:
            _check_enum(bp, "dtb_source", DTB_SOURCE_VALUES, "boot_protocol", errors)
            if not isinstance(bp.get("acpi_allowed"), bool):
                errors.append("[boot_protocol].acpi_allowed 须为布尔值")
        for req_str in ("entry_abi", "image_format"):
            if not _is_nonempty_str(bp.get(req_str)):
                errors.append(f"[boot_protocol].{req_str} 须为非空字符串")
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

    # 10. 披露字段独立校验；厂商合同比对另按外设和槽位解析，不从固件计数推断。
    #    零摘要只是 L1 占位：板表自报 L2 及以上时，任何披露件都须给实测 sha256 与 size。
    for name in ("blob", "blobs", "firmware_refs"):
        rows = data.get(name, [])
        if name == "blob" and isinstance(rows, dict):
            rows = [rows]
        if not isinstance(rows, list):
            errors.append(f"[[{name}]] 须为表数组")
            continue
        for idx, item in enumerate(rows):
            _validate_blob_fields(item, f"[[{name}]][{idx}]", errors)
            if (isinstance(item, dict) and isinstance(board, dict)
                    and board.get("support_level") != "L1_ASSEMBLABLE"
                    and (item.get("sha256") == ZERO_SHA256 or item.get("size") == 0)):
                errors.append(f"[[{name}]][{idx}] 仅 L1 允许零摘要占位（须给实测 sha256 与 size）")

    # 11. [[peripherals]]
    seen: set[tuple[str, str]] = set()
    periphs = data.get("peripherals", [])
    if not isinstance(periphs, list):
        errors.append("[[peripherals]] 须为表数组")
        return errors
    for idx, p in enumerate(periphs):
        if not isinstance(p, dict):
            errors.append(f"[[peripherals]][{idx}] 须为表")
            continue
        if not _is_nonempty_str(p.get("id")):
            errors.append(f"[[peripherals]][{idx}].id 须为非空字符串")
        _check_enum(p, "absent_policy", ABSENT_POLICY_VALUES, f"peripherals[{idx}]", errors)
        if "blob" in p:
            _validate_blob_fields(p["blob"], f"[[peripherals]][{idx}].blob", errors)
            if (p.get("vendor_bridge") is not True and isinstance(p["blob"], dict)
                    and isinstance(board, dict) and board.get("support_level") != "L1_ASSEMBLABLE"
                    and (p["blob"].get("sha256") == ZERO_SHA256 or p["blob"].get("size") == 0)):
                errors.append(f"[[peripherals]][{idx}].blob 仅 L1 允许零摘要占位（须给实测 sha256 与 size）")
        if not isinstance(p.get("vendor_bridge", False), bool):
            errors.append(f"peripherals[{idx}].vendor_bridge 须为布尔值")
        elif p.get("vendor_bridge") is True:
            _check_vendor_slot(data, p, idx, seen, errors)
        elif "vendor_contract" in p:
            errors.append(f"peripherals[{idx}].vendor_contract 须显式声明 vendor_bridge=true")

    return errors


def _check_lock_binding(board: dict[str, Any], lock: dict[str, Any], root: Path) -> list[str]:
    """Compare a validated declaration to a structurally checked release lock."""
    from release_lock import check_platform_level_req, needs_bundle, verify_lock

    errors = verify_lock(lock, root if needs_bundle(lock) else None)
    if errors:
        return errors
    locked = lock["inputs"]["board"]
    pairs = [
        (f"inputs.board.{key}", locked[key], board[key])
        for key in ("id", "board_rev", "entry_el", "smmu_enforced")
        if key in board  # entry_el 为 aarch64 专有（BSP §2.1），x86_64 板表省略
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


def _zero_anchor_error(board: dict[str, Any], kernel_sha: Any, claim: Any) -> str | None:
    """零摘要只是 L1 占位：真机板（tier ≠ sim）的零 kernel 锚不得支撑 L1 之上的声明。

    仿真参考板的占位锚由打包清单定稿（berry_assemble --finalize-packed-plan），
    不在此列。"""
    if board.get("tier") != "sim" and kernel_sha == ZERO_SHA256 and claim != "L1_ASSEMBLABLE":
        return (f"platform.boot.kernel: 全零摘要只是 L1 占位，不得支撑 {claim} 声明"
                "（零摘要仅 L1；真机装配须以经验证的 release.lock.toml 锁定实测摘要）")
    return None


def _d7_l4_error(data: dict[str, Any], claim: Any) -> str | None:
    """D7 只可在 L1/L2 记录无 SMMU；带 DMA Vendor HAL 桥的板升 L4 必须 smmu_enforced = true。"""
    board = data.get("board")
    if (claim == "L4_SUPPORTED" and isinstance(board, dict) and board.get("smmu_enforced") is not True
            and any(isinstance(p, dict) and p.get("vendor_bridge") is True for p in data.get("peripherals", []))):
        return ("claim_level = L4_SUPPORTED: 以 ADR-82-D7 披露无 SMMU 的板不得带 DMA Vendor HAL 桥升 L4"
                "——须 [board].smmu_enforced = true（D7 只可在 L1/L2 记录缺席）")
    return None


def check_assembly_admission(data: dict[str, Any], product=None, lock=None) -> list[str]:
    """板 × 产品 ×（可选）发行锁的装配准入（BSP §3.3、§5.1 闸门 3）。

    只在板表与产品各自通过 schema 校验、锁通过 release_lock.verify_lock 之后
    调用；不代替三者的结构校验。
    - EL1 × S4：entry_el = "el1" 的板拒勾选依赖 S4（EL2 虚机化）的能力/服务；
    - 零摘要仅 L1 占位：真机板的零 kernel 锚只许 L1 声明（有锁取锁的
      claim_level，无锁取板表 support_level）；
    - D7 × L4：无 SMMU 且已声明 vendor_bridge 槽的板不得被 L4 锁绑定。
    静态准入不证明 EL2、SMMU 或设备在实机可用。
    """
    from release_lock import check_entry_el_admission

    board = data.get("board")
    if not isinstance(board, dict):
        return ["[board] 须为表（装配准入的前置）"]
    errors: list[str] = []
    claim = None
    if isinstance(lock, dict) and isinstance(lock.get("verification"), dict):
        claim = lock["verification"].get("claim_level")
    if product is not None:
        caps = product.capabilities or {}
        svcs = product.services or {}
        errors.extend(check_entry_el_admission(
            board.get("entry_el"),
            (*caps.get("required", ()), *caps.get("optional", ())),
            (*svcs.get("required", ()), *svcs.get("optional", ())),
        ))
        zero = _zero_anchor_error(board, product.kernel_sha, claim or board.get("support_level"))
        if zero:
            errors.append(zero)
    if lock is not None:
        d7 = _d7_l4_error(data, claim)
        if d7:
            errors.append(d7)
    return errors


def _check_product_binding(path: Path, board: dict[str, Any], lock: dict[str, Any],
                           data: dict[str, Any]) -> list[str]:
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
    errors.extend(check_assembly_admission(data, product, lock))
    return errors


def check_file(path: Path, lock_file: Path | None = None,
               product_file: Path | None = None, *, summaries: list[str] | None = None) -> list[str]:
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
        if not errs:
            errs.extend(check_assembly_admission(data, None, lock))
        if not errs and lock["verification"].get("bringup_stage", 0) > 0:
            for ref in data.get("firmware_refs", []):
                if not any(all(fw.get(k) == ref.get(k) for k in ("subsystem", "size", "sha256"))
                           for fw in lock.get("firmware", [])):
                    errs.append("firmware_refs 与发行锁固件不一致或仍为占位")
        if not errs:
            errs.extend(_check_vendor_lock(data, lock))
        if not errs and product_file is not None:
            errs.extend(_check_product_binding(product_file, data["board"], lock, data))
    if not errs and summaries is not None:
        summaries.append(_vendor_summary(data))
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
    errors = check_assembly_admission(data, product)
    if errors:
        return errors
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

    # ④b 架构条件化（BSP §2.1/§2.3）：aarch64 必填 ARM 专有字段；x86_64 须省略且 ACPI 为主
    for sec, key in (("board", "entry_el"), ("soc", "gic_version"), ("soc", "psci_conduit"),
                     ("boot_protocol", "dtb_source")):
        mut = copy.deepcopy(base_data)
        del mut[sec][key]
        errs = validate_board_data(mut)
        leg(f"aarch64 缺 [{sec}].{key} 拒",
            any(f"[{sec}]" in e and key in e for e in errs), str(errs))
    x86_data = tomllib.loads((DEFAULT_BOARDS_DIR / "x86-uefi-virt.toml").read_text(encoding="utf-8"))
    leg("x86_64 真表正例（ACPI 为主、省略 ARM 专有字段）", validate_board_data(x86_data) == [])
    x86_vectors = [
        ("board", "entry_el", "el2", "entry_el"),
        ("soc", "gic_version", "v2", "gic_version"),
        ("soc", "psci_conduit", "hvc", "psci_conduit"),
        ("boot_protocol", "dtb_source", "handoff", "dtb_source"),
        ("boot_protocol", "acpi_allowed", False, "acpi_allowed"),
    ]
    for sec, key, bad_val, needle in x86_vectors:
        mut = copy.deepcopy(x86_data)
        mut[sec][key] = bad_val
        errs = validate_board_data(mut)
        leg(f"x86_64 [{sec}].{key}={bad_val!r} 拒", any(needle in e and "x86_64" in e for e in errs), str(errs))
    mut = copy.deepcopy(x86_data)
    mut["board"]["arch"] = "aarch64"  # 冒充 aarch64 的 x86 板表：ARM 专有字段必填即刻红
    errs = validate_board_data(mut)
    leg("x86 板表改 arch=aarch64 后缺 ARM 字段拒",
        any("entry_el" in e for e in errs) and any("gic_version" in e for e in errs), str(errs))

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

    # ⑥b 同一 TOML 夹具同时用于字段变异和下方发行锁联合测试。
    fragment = (REPO_ROOT / "tools/fixtures/vendor-display.toml").read_text(encoding="utf-8")
    vendor_fixture = copy.deepcopy(base_data)
    vendor_fixture["peripherals"] = tomllib.loads(fragment)["peripherals"]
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

    # ⑥c 不查关键字，逐项扰动并核对命中的校验理由；基础板已含一个无关 firmware_ref。
    leg("零桥仅 NOT_RUN", _vendor_summary(base_data) == "vendor_contract=NOT_RUN declared=0 hardware=NOT_PROVEN")
    leg("合成桥仅静态 PASS", _vendor_summary(vendor_fixture) == "vendor_contract=PASS declared=1 hardware=NOT_PROVEN")
    for key, value in (
        ("el0_cage", "no"), ("l1_wire", "binder"), ("l1_wire", "berry-fsproto"),
        ("blob_path", "blobs/other.so"), ("blob_usage", "other"),
        ("blob_sha256", "a" * 64 + "\n"), ("missing_policy", "fail-not-ready"),
        ("dead_policy", "fail-not-ready"), ("dead_policy", []), ("d7_disclosure", "none"),
        ("bcts_case_ids", ["hdi-commit-pos"]), ("bcts_case_ids", ["fs-put-pos", "fs-put-neg-full"]),
        ("bcts_case_ids", ["hdi-commit-pos", "hdi-commit-neg", "ghost"]),
        ("bcts_case_ids", ["hdi-commit-pos", "hdi-commit-neg", "hdi-commit-pos"]),
        ("bcts_case_ids", [[]]), ("unknown", True),
    ):
        mut = copy.deepcopy(vendor_fixture)
        mut["peripherals"][0]["vendor_contract"][key] = value
        errs = validate_board_data(mut)
        leg(f"逐槽拒 {key}={value!r}", any(key in e for e in errs), str(errs))
    for key, val, diagnostic in (("required", True, "阻塞"), ("absent_policy", "fail-not-ready", "阻塞"),
                                 ("vendor_bridge", "true", "布尔"), ("vendor_bridge", False, "显式"),
                                 ("slot", "svc-fs", "驱动槽位")):
        mut = copy.deepcopy(vendor_fixture)
        mut["peripherals"][0][key] = val
        errs = validate_board_data(mut)
        leg(f"逐槽拒外设 {key}={val!r}", any(diagnostic in e for e in errs), str(errs))
    for path in ("../vendor.so", "/absolute.so", "a//b.so", "a\\b.so", "a/./b.so"):
        mut = copy.deepcopy(vendor_fixture)
        dev = mut["peripherals"][0]
        dev["vendor_contract"]["blob_path"] = dev["blob"]["path"] = path
        leg("合同与披露同改仍拒越界路径", any("包内" in e for e in validate_board_data(mut)))
    mut = copy.deepcopy(vendor_fixture)
    mut["board"]["support_level"] = "L1_ASSEMBLABLE"
    dev = mut["peripherals"][0]
    dev["vendor_contract"]["blob_sha256"] = dev["blob"]["sha256"] = ZERO_SHA256
    leg("L1 启用桥也拒零摘要", any("全零" in e for e in validate_board_data(mut)))
    mut = copy.deepcopy(vendor_fixture)
    dev = mut["peripherals"][0]
    dev["blob"]["size"] = 0
    leg("拒零字节桥", any("正整数" in e for e in validate_board_data(mut)))
    dev["blob"]["size"] = 1
    dev["blob"]["slot"] = "drv-test"
    leg("内嵌披露拒跨槽", any("内嵌" in e for e in validate_board_data(mut)))
    blob = dev.pop("blob")
    leg("独立固件不得顶替本槽 blob", any("一份本槽" in e for e in validate_board_data(mut)))
    mut["blobs"] = [blob]
    leg("同摘要异槽披露不补缺", any("一份本槽" in e for e in validate_board_data(mut)))
    blob["slot"] = dev["slot"]
    leg("同槽顶层披露通过", not validate_board_data(mut))
    dev["blob"] = blob
    leg("双来源冲突即拒", any("一份本槽" in e for e in validate_board_data(mut)))

    isolated = copy.deepcopy(vendor_fixture)
    isolated["board"]["smmu_enforced"] = True
    dev = isolated["peripherals"][0]
    leg("板级已隔离时拒槽位走 D7", any("smmu_domain" in e for e in validate_board_data(isolated)))
    dev["vendor_contract"].update(smmu_domain="display-1", d7_disclosure="")
    leg("显式 SMMU 私域通过", not validate_board_data(isolated))
    other = copy.deepcopy(dev)
    isolated["peripherals"].append(other)
    other["id"] = "second-bridge"
    errs = validate_board_data(isolated)
    for key in ("slot", "blob_path", "smmu_domain"):
        leg(f"拒双槽复用 {key}", any(f"复用 {key}=" in e for e in errs), str(errs))
    other["slot"] = other["vendor_contract"]["blob_slot"] = "drv-other"
    other.pop("blob")
    errs = validate_board_data(isolated)
    leg("邻槽已有披露仍拒缺件", any("一份本槽" in e for e in errs), str(errs))
    leg("同一 wire 不能冒用其他槽的冻结件", any("BCTS" in e and "drv-other" in e for e in errs))

    # 扰动独立锁，而非同改两边；细分同槽同名但制品身份已变的情形。
    locked_blob = dict(dev["blob"], slot=dev["slot"])
    vendor_lock = {"blobs": [locked_blob], "verification": {"bringup_stage": 5}}
    leg("按槽精确绑定发行锁", not _check_vendor_lock(vendor_fixture, vendor_lock))
    for key in ("slot", "path", *BLOB_REQUIRED_FIELDS):
        corrupt = copy.deepcopy(vendor_lock)
        corrupt["blobs"][0][key] = {"sha256": "b" * 64, "size": 2}.get(key, "other")
        leg(f"锁中 {key} 漂移拒", bool(_check_vendor_lock(vendor_fixture, corrupt)))
    leg("拒锁中额外未声明桥", bool(_check_vendor_lock(base_data, vendor_lock)))
    vendor_lock["blobs"].append(locked_blob)
    leg("拒锁中重复桥", bool(_check_vendor_lock(vendor_fixture, vendor_lock)))

    # ⑦ 无 SMMU 缺少 D7 披露拒
    mut = copy.deepcopy(base_data)
    mut["board"]["smmu_enforced"] = False
    mut["board"]["smmu_disclosure"] = ""
    leg("smmu_enforced=false 缺披露拒", any("smmu_disclosure" in e for e in validate_board_data(mut)))

    # ⑦b 装配准入（BSP §3.3 / §5.1 闸门 3）：合成变异，不是实机证据。
    from berry_assemble import validate_product_document as product_view_of

    r11s_bp = DEFAULT_BOARDS_DIR / "qcom-sdm660-r11s.toml"
    r11s_data = tomllib.loads(r11s_bp.read_text(encoding="utf-8"))
    r11s_raw = (REPO_ROOT / "products/qcom-sdm660-r11s-phone/product.toml").read_bytes()

    def r11s_product(raw: bytes):
        return product_view_of(tomllib.loads(raw.decode("utf-8")), "<r11s-product>", lite=True)

    s4_cap = r11s_raw.replace(b'optional = ["input:keyboard", "input:pointer"]',
                              b'optional = ["input:keyboard", "input:pointer", "compat:t3-microvm"]', 1)
    s4_svc = r11s_raw.replace(b"optional = []\nforbidden = []",
                              b'optional = ["berry-vmm"]\nforbidden = []', 1)
    assert s4_cap != r11s_raw and s4_svc != r11s_raw  # 腿锚串在席（模板漂移护栏）
    leg("R11s 现行声明过装配准入", check_assembly_admission(r11s_data, r11s_product(r11s_raw)) == [])
    for label, raw, needle in (("EL1 板拒 S4 能力", s4_cap, "S4"),
                               ("EL1 板拒 S4 服务", s4_svc, "berry-vmm")):
        errs = check_assembly_admission(r11s_data, r11s_product(raw))
        leg(label, any("entry_el" in e and needle in e for e in errs), str(errs))
    with tempfile.TemporaryDirectory() as td:
        edited = Path(td) / "s4.toml"
        pins = REPO_ROOT / "products/qcom-sdm660-r11s-phone/local-inputs.toml"
        for raw, needle in ((s4_cap, "S4"), (s4_svc, "berry-vmm")):
            edited.write_bytes(raw)
            problems = check_local_inputs(r11s_bp, edited, pins)
            leg(f"L1 本地声明拒 {needle}", any(needle in p for p in problems), str(problems))
    upgraded = copy.deepcopy(r11s_data)
    upgraded["board"]["support_level"] = "L3_HW_INSTALLED"
    errs = check_assembly_admission(upgraded, r11s_product(r11s_raw))
    leg("真机板零锚只许 L1 声明", any("L1 占位" in e and "L3_HW_INSTALLED" in e for e in errs), str(errs))
    qemu_data = tomllib.loads((DEFAULT_BOARDS_DIR / "qemu-virt.toml").read_text(encoding="utf-8"))
    qemu_raw = (REPO_ROOT / "products/qemu-virt-rich/product.toml").read_bytes()
    leg("仿真板占位锚不受零摘要门限", check_assembly_admission(qemu_data, r11s_product(qemu_raw)) == [])
    placeholder = {"path": "blobs/placeholder.so", "license": "test", "origin": "fixture",
                   "usage": "placeholder", "sha256": ZERO_SHA256, "size": 0}
    mut = copy.deepcopy(base_data)
    mut["blobs"] = [dict(placeholder)]
    leg("L2 板表拒零摘要 blob 占位", any("仅 L1" in e for e in validate_board_data(mut)))
    mut = copy.deepcopy(r11s_data)
    mut["blobs"] = [dict(placeholder)]
    leg("L1 板表允许零摘要 blob 占位", not any("仅 L1" in e for e in validate_board_data(mut)))
    l4_claim = {"verification": {"claim_level": "L4_SUPPORTED"}}
    d7_board = copy.deepcopy(vendor_fixture)
    leg("D7 桥板拒 L4", any("D7" in e and "L4" in e for e in check_assembly_admission(d7_board, None, l4_claim)))
    leg("D7 桥板可记 L2",
        check_assembly_admission(d7_board, None, {"verification": {"claim_level": "L2_SIM_BOOTED"}}) == [])
    guarded = copy.deepcopy(vendor_fixture)
    guarded["board"]["smmu_enforced"] = True
    leg("已启用 SMMU 的桥板不受 D7 门限", check_assembly_admission(guarded, None, l4_claim) == [])
    leg("无桥板不借 D7 门限", check_assembly_admission(copy.deepcopy(base_data), None, l4_claim) == [])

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

        # D7 × L4 端到端：合成桥板（无 SMMU、逐槽 D7 披露）自报 L4，配一份不带
        # blobs 的 L4 合成锁与齐全证据包——带 blobs 的由 release_lock 的 SMMU 门
        # 先拒。静态对拍齐全也不等于硬件隔离。
        l4 = _sample_spec("L4_SUPPORTED")
        l4.pop("blobs")  # 带 blobs 的由 release_lock 的 SMMU 门先拒；这里只验板 × 锁的门
        vendor_text = (DEFAULT_BOARDS_DIR / "qemu-virt.toml").read_text(encoding="utf-8") + "\n" + fragment
        assert 'support_level = "L2_SIM_BOOTED"' in vendor_text
        qemu_board = tomllib.loads(vendor_text)["board"]
        for key in ("id", "board_rev", "entry_el", "smmu_enforced", "smmu_disclosure"):
            l4["inputs"]["board"][key] = qemu_board[key]
        l4["inputs"]["soc"]["id"] = qemu_board["soc"]
        d7_dir = Path(td) / "d7-l4"
        d7_dir.mkdir()
        l4_view = {**l4, "blobs": []}  # 夹具只读 blobs 算槽位；verification 与 l4 同一对象
        write_assets(d7_dir, l4_view)
        fixture(d7_dir, l4_view)
        d7_lock = d7_dir / "release.lock.toml"
        d7_lock.write_text(generate_lock(l4, root_dir=d7_dir)[1], encoding="utf-8")
        d7_board = d7_dir / "d7-board.toml"
        l4_board_text = re.sub(r'(?m)^support_level = "L2_SIM_BOOTED"',
                               'support_level = "L4_SUPPORTED"', vendor_text, count=1)
        assert l4_board_text != vendor_text
        d7_board.write_text(l4_board_text, encoding="utf-8")
        errs = check_file(d7_board, d7_lock)
        leg("D7 桥板拒 L4 锁（无 SMMU 不得带 Vendor HAL 升 L4）",
            len(errs) == 1 and "D7" in errs[0] and "L4" in errs[0], str(errs))
        smmu_board = re.sub(r"(?m)^smmu_enforced = false", "smmu_enforced = true",
                            re.sub(r'(?m)^smmu_domain = "none"', 'smmu_domain = "display-1"',
                                   re.sub(r'(?m)^d7_disclosure = "ADR-82-D7: synthetic fixture without SMMU"',
                                          'd7_disclosure = ""', l4_board_text, count=1), count=1), count=1)
        assert smmu_board != l4_board_text and 'smmu_domain = "display-1"' in smmu_board
        l4["inputs"]["board"].update(smmu_enforced=True, smmu_disclosure="Stage 5 SMMU domain enforcement enabled")
        write_assets(d7_dir, l4_view)
        fixture(d7_dir, l4_view)
        d7_lock.write_text(generate_lock(l4, root_dir=d7_dir)[1], encoding="utf-8")
        d7_board.write_text(smmu_board, encoding="utf-8")
        errs = check_file(d7_board, d7_lock)
        leg("启用 SMMU 后不再以 D7 拒（余下缺件另报）",
            errs and all("D7" not in e for e in errs), str(errs))

        # 让文件、锁与证据包各自合法；仅板表保持原披露，换件重封锁仍须拒绝。
        board_file = Path(td) / "synthetic.toml"
        qemu = (DEFAULT_BOARDS_DIR / "qemu-virt.toml").read_text(encoding="utf-8")
        board_file.write_text(qemu + "\n" + fragment, encoding="utf-8")
        board = base_data["board"]
        for key in ("id", "board_rev", "entry_el", "smmu_enforced", "smmu_disclosure"):
            sim["inputs"]["board"][key] = board[key]
        sim["inputs"]["soc"]["id"] = board["soc"]
        sim["blobs"] = [locked_blob]
        write_assets(Path(td), sim)
        fixture(Path(td), sim)
        lock_file.write_text(generate_lock(sim, root_dir=Path(td))[1], encoding="utf-8")
        reports: list[str] = []
        errs = check_file(board_file, lock_file, summaries=reports)
        leg("同一槽位文件、披露、锁和模拟证据联合通过",
            not errs and reports == [_vendor_summary(vendor_fixture)], str(errs))
        (Path(td) / locked_blob["path"]).write_bytes(b"synthetic drift")
        lock_file.write_text(generate_lock(sim, root_dir=Path(td))[1], encoding="utf-8")
        errs = check_file(board_file, lock_file)
        leg("同长度换件重封锁仍拒绝与板表不一致", len(errs) == 1 and "厂商槽" in errs[0], str(errs))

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
        summaries: list[str] = []
        errs = check_file(path, args.release_lock, args.product_manifest, summaries=summaries)
        if errs:
            any_err = True
            for e in errs:
                print(f"board_check: FAIL: {path.name}: {e}", file=sys.stderr)
        else:
            suffix = "（发行锁与选定板表声明一致）" if args.release_lock is not None else ""
            print(f"board_check: ok {path.name}{suffix} {summaries[0]}")

    if any_err:
        return 1
    print(f"board_check: PASS（{len(targets)} 份板表全过）")
    return 0


if __name__ == "__main__":
    sys.exit(main())
