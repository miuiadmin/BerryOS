#!/usr/bin/env python3
"""release_lock.py —— release.lock.toml（schema = 1）确定性生成器与校验器。

契约来源：
  - .agents/plans/bsp/design.md §3（schema = 1、未知键硬拒、零非确定性字段）
  - docs/BSP与板级平台契约标准-v1.0.md §5.2（四元组锁定、固件与 [blob] SHA-256、SBOM 摘要）
  - docs/多形态产品与板级组合规范-v1.0.md（L1_ASSEMBLABLE..L4_SUPPORTED 诚实分级门）

用法：
  python3 tools/release_lock.py --verify <release.lock.toml> [--root <dir>]
  python3 tools/release_lock.py --emit <release.lock.toml> --spec <spec.json> [--root <dir>]
  python3 tools/release_lock.py --selftest

装配准入（供 tools/berry_assemble.py 的 --release-lock 路径调用）：
   admit_lock_file(path, input_files)  # 等价 --verify --l1-machine-check + 四份 --input-file
   check_entry_el_admission(...)       # BSP §5.1 闸门 3：entry_el = "el1" 的板拒 S4/T3 能力
"""
from __future__ import annotations

import argparse
import copy
import hashlib
import json
import re
import sys
import tempfile
import tomllib
from pathlib import Path
from typing import Any

from board_evidence import STAGES, check_manifest, read_file
from source_topology import ARCH_VALUES, INPUT_SECTIONS, check_sources, platform_interval, repo_identity

SCHEMA_VERSION = 1
DEFAULT_GENERATOR = "release_lock 1.0.0"

ALLOWED_TOP_KEYS: frozenset[str] = frozenset({
    "schema",
    "generated_by",
    "target_arch",
    "platform_level",
    "build_type",
    "inputs",
    "firmware",
    "blobs",
    "supply_chain",
    "artifacts",
    "verification",
})

BUILD_TYPE_VALUES: frozenset[str] = frozenset({"eng", "userdebug", "user"})
ENTRY_EL_VALUES: frozenset[str] = frozenset({"el1", "el2"})
CLAIM_LEVELS: tuple[str, ...] = (
    "L1_ASSEMBLABLE",
    "L2_SIM_BOOTED",
    "L3_HW_INSTALLED",
    "L4_SUPPORTED",
)
CLAIM_LEVEL_SET: frozenset[str] = frozenset(CLAIM_LEVELS)
FORM_FACTOR_VALUES = ("server-headless", "watch", "phone", "tablet", "desktop")
BCTS_RESULT_VALUES: frozenset[str] = frozenset({"pass", "fail", "not-run"})

CORE_KEYS: tuple[str, ...] = ("repo", "version", "git_commit", "artifact_sha256")
SOC_KEYS: tuple[str, ...] = (
    "id", "repo", "version", "platform_level_req", "git_commit", "artifact_sha256",
)
BOARD_KEYS: tuple[str, ...] = (
    "id", "board_rev", "entry_el", "smmu_enforced", "smmu_disclosure",
    "repo", "version", "platform_level_req", "git_commit", "artifact_sha256",
)
PRODUCT_KEYS: tuple[str, ...] = (
    "id", "vendor", "repo", "version", "platform_level_req", "git_commit", "manifest_sha256",
)
FIRMWARE_KEYS: tuple[str, ...] = (
    "subsystem", "path", "license", "origin", "sha256", "size", "usage",
)
BLOB_KEYS: tuple[str, ...] = (
    "slot", "path", "license", "origin", "sha256", "size", "usage",
)
SUPPLY_CHAIN_REQUIRED: tuple[str, ...] = (
    "sbom_format", "sbom_path", "sbom_sha256", "sbom_covers_non_cargo_blobs", "canonical_sha256",
)
SUPPLY_CHAIN_ALLOWED: frozenset[str] = frozenset(SUPPLY_CHAIN_REQUIRED) | frozenset({
    "attestation_format", "attestation_path", "attestation_sha256",
    "source_manifest_path", "source_manifest_sha256",
})
PARTITION_REQUIRED: tuple[str, ...] = ("name", "format", "size_bytes", "sha256")
PARTITION_ALLOWED: frozenset[str] = frozenset(PARTITION_REQUIRED) | frozenset({"path"})
VERIFICATION_ALLOWED: frozenset[str] = frozenset({
    "claim_level",
    "bringup_stage",
    "evidence_path",
    "boot_fw",
    "form_factor",
    "sim_topology",
    "sim_evidence_sha256",
    "recovery_drill_verified",
    "recovery_evidence_sha256",
    "device_evidence_sha256",
    "bcts_frozen_version",
    "bcts_result",
    "bcts_report_sha256",
    "power_budget_report_sha256",
})

HEX40_RE = re.compile(r"^[0-9a-f]{40}$")
HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
ZERO_SHA256 = "0" * 64


def _is_int(v: Any) -> bool:
    return isinstance(v, int) and not isinstance(v, bool)


def _is_nonempty_str(v: Any) -> bool:
    return isinstance(v, str) and len(v.strip()) > 0


def _is_hex64(v: Any) -> bool:
    return isinstance(v, str) and bool(HEX64_RE.match(v))


def _is_nonzero_hex64(v: Any) -> bool:
    return _is_hex64(v) and v != ZERO_SHA256


def _is_hex40(v: Any) -> bool:
    return isinstance(v, str) and bool(HEX40_RE.match(v))


def sha256_file(path: Path) -> tuple[str, int]:
    """计算单个文件的 SHA-256 与字节长度。"""
    h = hashlib.sha256()
    size = 0
    with path.open("rb") as fh:
        while True:
            chunk = fh.read(65536)
            if not chunk:
                break
            h.update(chunk)
            size += len(chunk)
    return h.hexdigest(), size


def _asset_path(root: Path, value: str) -> Path:
    """Resolve a lock-owned path in a static bundle, not a caller-selected --input-file."""
    if not _is_nonempty_str(value):
        raise ValueError("制品路径须为非空字符串")
    relative = Path(value)
    if relative.anchor or ".." in relative.parts:
        raise ValueError(f"制品路径须相对于 --root 且不含 '..'：{value!r}")
    try:
        base = root.resolve(strict=True)
        target = (base / relative).resolve()
    except (OSError, RuntimeError, ValueError) as exc:
        raise ValueError(f"无法解析 --root 下的制品路径：{value!r}") from exc
    if not target.is_relative_to(base):
        raise ValueError(f"制品路径指向 --root 之外：{value!r}")
    return target


def check_platform_level_req(level: int, req: str) -> bool:
    """校验 platform_level 是否满足类似 '>=1, <2' 的兼容区间约束。"""
    try:
        low, high = platform_interval(req)
    except ValueError:
        return False
    return _is_int(level) and low <= level <= high


def _canonical_payload(doc: dict[str, Any]) -> dict[str, Any]:
    """抽取规范化负载（剔除 supply_chain.canonical_sha256 自身，并固定数组排序）。"""
    clean = copy.deepcopy(doc)
    sc = clean.get("supply_chain")
    if isinstance(sc, dict):
        sc.pop("canonical_sha256", None)
    if isinstance(clean.get("firmware"), list):
        clean["firmware"] = sorted(
            clean["firmware"], key=lambda x: (str(x.get("subsystem", "")), str(x.get("path", "")))
        )
    if isinstance(clean.get("blobs"), list):
        clean["blobs"] = sorted(
            clean["blobs"], key=lambda x: (str(x.get("slot", "")), str(x.get("path", "")))
        )
    art = clean.get("artifacts")
    if isinstance(art, dict) and isinstance(art.get("partitions"), list):
        art["partitions"] = sorted(
            art["partitions"], key=lambda x: str(x.get("name", ""))
        )
    return clean


def compute_canonical_sha256(doc: dict[str, Any]) -> str:
    """使用确定性 JSON 序列化计算 release.lock 全账本摘要（防任意字段静默篡改）。"""
    payload = _canonical_payload(doc)
    encoded = json.dumps(payload, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def _toml_val(v: Any) -> str:
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, str):
        return json.dumps(v, ensure_ascii=False)
    raise ValueError(f"release_lock: 不支持的 TOML 值类型：{type(v).__name__}")


def _emit_table(lines: list[str], header: str, table: dict[str, Any], key_order: tuple[str, ...]) -> None:
    lines.append(f"[{header}]")
    seen: set[str] = set()
    for k in key_order:
        if k in table:
            lines.append(f"{k} = {_toml_val(table[k])}")
            seen.add(k)
    for k in sorted(table.keys()):
        if k not in seen:
            lines.append(f"{k} = {_toml_val(table[k])}")
    lines.append("")


def render_lock(doc: dict[str, Any]) -> str:
    """确定性渲染 release.lock.toml（固定节序与键序，零非确定性字段）。"""
    lines: list[str] = [
        "# 由 tools/release_lock.py 确定性生成（schema = 1）——勿手改。",
        f"schema = {_toml_val(doc['schema'])}",
        f"generated_by = {_toml_val(doc['generated_by'])}",
        f"target_arch = {_toml_val(doc['target_arch'])}",
        f"platform_level = {_toml_val(doc['platform_level'])}",
        f"build_type = {_toml_val(doc['build_type'])}",
        "",
    ]
    inputs = doc["inputs"]
    _emit_table(lines, "inputs.core", inputs["core"], CORE_KEYS)
    _emit_table(lines, "inputs.soc", inputs["soc"], SOC_KEYS)
    _emit_table(lines, "inputs.board", inputs["board"], BOARD_KEYS)
    _emit_table(lines, "inputs.product", inputs["product"], PRODUCT_KEYS)

    for fw in sorted(doc.get("firmware", []), key=lambda x: (x["subsystem"], x["path"])):
        lines.append("[[firmware]]")
        for k in FIRMWARE_KEYS:
            lines.append(f"{k} = {_toml_val(fw[k])}")
        lines.append("")

    for bl in sorted(doc.get("blobs", []), key=lambda x: (x["slot"], x["path"])):
        lines.append("[[blobs]]")
        for k in BLOB_KEYS:
            lines.append(f"{k} = {_toml_val(bl[k])}")
        lines.append("")

    sc_order = (
        "sbom_format", "sbom_path", "sbom_sha256", "sbom_covers_non_cargo_blobs",
        "attestation_format", "attestation_path", "attestation_sha256",
        "source_manifest_path", "source_manifest_sha256", "canonical_sha256",
    )
    _emit_table(lines, "supply_chain", doc["supply_chain"], sc_order)

    artifacts = doc.get("artifacts")
    if isinstance(artifacts, dict) and artifacts.get("partitions"):
        for part in sorted(artifacts["partitions"], key=lambda x: x["name"]):
            lines.append("[[artifacts.partitions]]")
            for k in ("name", "format", "path", "size_bytes", "sha256"):
                if k in part:
                    lines.append(f"{k} = {_toml_val(part[k])}")
            lines.append("")

    ver_order = (
        "claim_level", "bringup_stage", "form_factor", "boot_fw", "evidence_path",
        "sim_topology", "sim_evidence_sha256",
        "recovery_drill_verified", "recovery_evidence_sha256", "device_evidence_sha256",
        "bcts_frozen_version", "bcts_result", "bcts_report_sha256",
        "power_budget_report_sha256",
    )
    _emit_table(lines, "verification", doc["verification"], ver_order)

    return "\n".join(lines).rstrip() + "\n"


def generate_lock(spec: dict[str, Any], root_dir: Path | None = None) -> tuple[dict[str, Any], str]:
    """由规格字典确定性生成已封缄的 release.lock 字典与 TOML 文本。

    若提供 root_dir，会对 firmware / blobs / supply_chain.sbom_path / artifacts.partitions
    中存在的相对路径现算 SHA-256 与字节长度，锁定真实文件摘要。
    """
    doc = copy.deepcopy(spec)
    doc.setdefault("schema", SCHEMA_VERSION)
    doc.setdefault("generated_by", DEFAULT_GENERATOR)

    if root_dir is not None:
        for entry in (*doc.get("firmware", []), *doc.get("blobs", [])):
            fp = _asset_path(root_dir, entry["path"])
            if fp.is_file():
                entry["sha256"], entry["size"] = sha256_file(fp)
        sc = doc.get("supply_chain", {})
        if isinstance(sc, dict) and "sbom_path" in sc:
            sp = _asset_path(root_dir, sc["sbom_path"])
            if sp.is_file():
                sc["sbom_sha256"], _ = sha256_file(sp)
        # A declared attestation is a supplied assertion. Verify its digest below,
        # never replace a mismatched one with whatever file happens to be present.
        art = doc.get("artifacts", {})
        if isinstance(art, dict):
            for part in art.get("partitions", []):
                if "path" in part:
                    pp = _asset_path(root_dir, part["path"])
                    if pp.is_file():
                        part["sha256"], part["size_bytes"] = sha256_file(pp)

    if isinstance(doc.get("firmware"), list):
        doc["firmware"] = sorted(
            doc["firmware"], key=lambda x: (str(x.get("subsystem", "")), str(x.get("path", "")))
        )
    if isinstance(doc.get("blobs"), list):
        doc["blobs"] = sorted(
            doc["blobs"], key=lambda x: (str(x.get("slot", "")), str(x.get("path", "")))
        )
    if isinstance(doc.get("artifacts"), dict) and isinstance(doc["artifacts"].get("partitions"), list):
        doc["artifacts"]["partitions"] = sorted(
            doc["artifacts"]["partitions"], key=lambda x: str(x.get("name", ""))
        )

    doc.setdefault("supply_chain", {})
    doc["supply_chain"]["canonical_sha256"] = compute_canonical_sha256(doc)

    errs = verify_lock(doc, root_dir=root_dir)
    if errs:
        raise ValueError("生成前自检未通过：\n  - " + "\n  - ".join(errs))

    return doc, render_lock(doc)


def _check_exact_keys(
    table: Any,
    where: str,
    required: tuple[str, ...],
    allowed: frozenset[str],
    errors: list[str],
) -> bool:
    if not isinstance(table, dict):
        errors.append(f"{where} 须为表（dict）")
        return False
    unknown = sorted(set(table.keys()) - allowed)
    if unknown:
        errors.append(f"{where} 含禁止的未知键：{unknown}")
    missing = [k for k in required if k not in table]
    if missing:
        errors.append(f"{where} 缺少必填键：{missing}")
    return True


def verify_lock(doc: dict[str, Any], root_dir: Path | None = None) -> list[str]:
    """执行确定性完整性校验，返回全部错误列表（空列表 = 通过）。"""
    errors: list[str] = []
    if not isinstance(doc, dict):
        return ["顶层须为 TOML 表"]

    # 1. 顶层 schema 与未知键硬拒
    unknown_top = sorted(set(doc.keys()) - ALLOWED_TOP_KEYS)
    if unknown_top:
        errors.append(f"禁止未知顶层键：{unknown_top}")

    if not _is_int(doc.get("schema")) or doc["schema"] != SCHEMA_VERSION:
        errors.append(f"schema 须为整数 {SCHEMA_VERSION}（实际：{doc.get('schema')!r}）")
    if not _is_nonempty_str(doc.get("generated_by")):
        errors.append("generated_by 须为非空字符串")
    if doc.get("target_arch") not in ARCH_VALUES:
        errors.append(f"target_arch 须属于 {sorted(ARCH_VALUES)}（实际：{doc.get('target_arch')!r}）")
    platform_level = doc.get("platform_level")
    if not _is_int(platform_level) or platform_level < 1:
        errors.append(f"platform_level 须为正整数（实际：{platform_level!r}）")
    if doc.get("build_type") not in BUILD_TYPE_VALUES:
        errors.append(f"build_type 须属于 {sorted(BUILD_TYPE_VALUES)}（实际：{doc.get('build_type')!r}）")

    # 2. [inputs] 四元组锁定
    inputs = doc.get("inputs")
    if not isinstance(inputs, dict):
        errors.append("缺少必填节 [inputs]")
    else:
        unknown_in = sorted(set(inputs.keys()) - set(INPUT_SECTIONS))
        if unknown_in:
            errors.append(f"[inputs] 含未知子节：{unknown_in}")
        for sec in INPUT_SECTIONS:
            if sec not in inputs:
                errors.append(f"缺少必填四元组节 [inputs.{sec}]")

        core = inputs.get("core")
        if _check_exact_keys(core, "[inputs.core]", CORE_KEYS, frozenset(CORE_KEYS), errors):
            for k in ("repo", "version"):
                if k in core and not _is_nonempty_str(core[k]):
                    errors.append(f"[inputs.core].{k} 须为非空字符串")
            if "git_commit" in core and not _is_hex40(core["git_commit"]):
                errors.append("[inputs.core].git_commit 须为 40 位小写十六进制串")
            if "artifact_sha256" in core and not _is_hex64(core["artifact_sha256"]):
                errors.append("[inputs.core].artifact_sha256 须为 64 位小写十六进制串")

        soc = inputs.get("soc")
        if _check_exact_keys(soc, "[inputs.soc]", SOC_KEYS, frozenset(SOC_KEYS), errors):
            for k in ("id", "repo", "version", "platform_level_req"):
                if k in soc and not _is_nonempty_str(soc[k]):
                    errors.append(f"[inputs.soc].{k} 须为非空字符串")
            if "git_commit" in soc and not _is_hex40(soc["git_commit"]):
                errors.append("[inputs.soc].git_commit 须为 40 位小写十六进制串")
            if "artifact_sha256" in soc and not _is_hex64(soc["artifact_sha256"]):
                errors.append("[inputs.soc].artifact_sha256 须为 64 位小写十六进制串")
            if _is_int(platform_level) and isinstance(soc.get("platform_level_req"), str):
                if not check_platform_level_req(platform_level, soc["platform_level_req"]):
                    errors.append(
                        f"platform_level={platform_level} 不满足 [inputs.soc].platform_level_req={soc['platform_level_req']!r}"
                    )

        board = inputs.get("board")
        if _check_exact_keys(board, "[inputs.board]", BOARD_KEYS, frozenset(BOARD_KEYS), errors):
            for k in ("id", "board_rev", "repo", "version", "platform_level_req"):
                if k in board and not _is_nonempty_str(board[k]):
                    errors.append(f"[inputs.board].{k} 须为非空字符串")
            if board.get("entry_el") not in ENTRY_EL_VALUES:
                errors.append(f"[inputs.board].entry_el 须属于 {sorted(ENTRY_EL_VALUES)}")
            if not isinstance(board.get("smmu_enforced"), bool):
                errors.append("[inputs.board].smmu_enforced 须为布尔值")
            elif not board["smmu_enforced"] and not _is_nonempty_str(board.get("smmu_disclosure")):
                errors.append("[inputs.board].smmu_enforced = false 时须填非空 smmu_disclosure（ADR-82-D7）")
            if "git_commit" in board and not _is_hex40(board["git_commit"]):
                errors.append("[inputs.board].git_commit 须为 40 位小写十六进制串")
            if "artifact_sha256" in board and not _is_hex64(board["artifact_sha256"]):
                errors.append("[inputs.board].artifact_sha256 须为 64 位小写十六进制串")
            if _is_int(platform_level) and isinstance(board.get("platform_level_req"), str):
                if not check_platform_level_req(platform_level, board["platform_level_req"]):
                    errors.append(
                        f"platform_level={platform_level} 不满足 [inputs.board].platform_level_req={board['platform_level_req']!r}"
                    )

        prod = inputs.get("product")
        if _check_exact_keys(prod, "[inputs.product]", PRODUCT_KEYS, frozenset(PRODUCT_KEYS), errors):
            for k in ("id", "vendor", "repo", "version", "platform_level_req"):
                if k in prod and not _is_nonempty_str(prod[k]):
                    errors.append(f"[inputs.product].{k} 须为非空字符串")
            if "git_commit" in prod and not _is_hex40(prod["git_commit"]):
                errors.append("[inputs.product].git_commit 须为 40 位小写十六进制串")
            if "manifest_sha256" in prod and not _is_hex64(prod["manifest_sha256"]):
                errors.append("[inputs.product].manifest_sha256 须为 64 位小写十六进制串")
            if _is_int(platform_level) and isinstance(prod.get("platform_level_req"), str):
                if not check_platform_level_req(platform_level, prod["platform_level_req"]):
                    errors.append(
                        f"platform_level={platform_level} 不满足 [inputs.product].platform_level_req={prod['platform_level_req']!r}"
                    )

    # 3. 固件与 [blob] 锁定校验（含可选落盘 SHA-256 对账）
    non_cargo_entries: list[tuple[str, dict[str, Any]]] = []
    firmware_paths: set[str] = set()
    blob_paths: set[str] = set()
    blob_slots: set[str] = set()
    if "firmware" in doc:
        if not isinstance(doc["firmware"], list):
            errors.append("[[firmware]] 须为表数组")
        else:
            for idx, fw in enumerate(doc["firmware"]):
                where = f"[[firmware]][{idx}]"
                if _check_exact_keys(fw, where, FIRMWARE_KEYS, frozenset(FIRMWARE_KEYS), errors):
                    for k in ("subsystem", "path", "license", "origin", "usage"):
                        if k in fw and not _is_nonempty_str(fw[k]):
                            errors.append(f"{where}.{k} 须为非空字符串")
                    if _is_nonempty_str(fw.get("path")):
                        if fw["path"] in firmware_paths:
                            errors.append(f"{where}.path 重复：{fw['path']}")
                        firmware_paths.add(fw["path"])
                    if "sha256" in fw and not _is_hex64(fw["sha256"]):
                        errors.append(f"{where}.sha256 须为 64 位小写十六进制串")
                    if "size" in fw and (not _is_int(fw["size"]) or fw["size"] < 0):
                        errors.append(f"{where}.size 须为非负整数")
                    non_cargo_entries.append((where, fw))

    if "blobs" in doc:
        if not isinstance(doc["blobs"], list):
            errors.append("[[blobs]] 须为表数组")
        else:
            for idx, bl in enumerate(doc["blobs"]):
                where = f"[[blobs]][{idx}]"
                if _check_exact_keys(bl, where, BLOB_KEYS, frozenset(BLOB_KEYS), errors):
                    for k in ("slot", "path", "license", "origin", "usage"):
                        if k in bl and not _is_nonempty_str(bl[k]):
                            errors.append(f"{where}.{k} 须为非空字符串")
                    if _is_nonempty_str(bl.get("slot")):
                        if bl["slot"] in blob_slots:
                            errors.append(f"{where}.slot 重复：{bl['slot']}")
                        blob_slots.add(bl["slot"])
                    if _is_nonempty_str(bl.get("path")):
                        if bl["path"] in blob_paths:
                            errors.append(f"{where}.path 重复：{bl['path']}")
                        blob_paths.add(bl["path"])
                    if "sha256" in bl and not _is_hex64(bl["sha256"]):
                        errors.append(f"{where}.sha256 须为 64 位小写十六进制串")
                    if "size" in bl and (not _is_int(bl["size"]) or bl["size"] < 0):
                        errors.append(f"{where}.size 须为非负整数")
                    non_cargo_entries.append((where, bl))

    def measure(path: str, label: str) -> tuple[str, int] | None:
        assert root_dir is not None
        try:
            target = _asset_path(root_dir, path)
            if not target.is_file():
                errors.append(f"{label} 文件缺失：{target}")
                return None
            return sha256_file(target)
        except (OSError, ValueError) as exc:
            errors.append(f"{label} 文件读取失败：{exc}")
            return None

    if root_dir is not None:
        for where, entry in non_cargo_entries:
            if not _is_nonempty_str(entry.get("path")):
                continue
            measured = measure(entry["path"], f"{where}: 锁定")
            if measured is None:
                continue
            actual_sha, actual_size = measured
            if actual_sha != entry.get("sha256"):
                errors.append(
                    f"{where}: 文件哈希篡改/不匹配（期望 {entry.get('sha256')}，实测 {actual_sha}）"
                )
            if actual_size != entry.get("size"):
                errors.append(
                    f"{where}: 文件大小不匹配（期望 {entry.get('size')}，实测 {actual_size}）"
                )

    # 4. [supply_chain] SBOM、可选 attestation 与全账本规范化摘要校验
    sc = doc.get("supply_chain")
    if not isinstance(sc, dict):
        errors.append("缺少必填节 [supply_chain]")
    else:
        _check_exact_keys(sc, "[supply_chain]", SUPPLY_CHAIN_REQUIRED, SUPPLY_CHAIN_ALLOWED, errors)
        for k in ("sbom_format", "sbom_path", "attestation_format", "attestation_path"):
            if k in sc and not _is_nonempty_str(sc[k]):
                errors.append(f"[supply_chain].{k} 须为非空字符串")
        if "sbom_sha256" in sc and not _is_nonzero_hex64(sc["sbom_sha256"]):
            errors.append("[supply_chain].sbom_sha256 须为非全零 64 位小写十六进制串")
        covers = sc.get("sbom_covers_non_cargo_blobs")
        if not isinstance(covers, bool):
            errors.append("[supply_chain].sbom_covers_non_cargo_blobs 须为布尔值")
        elif non_cargo_entries and not covers:
            errors.append(
                "[supply_chain].sbom_covers_non_cargo_blobs 须为 true（存在 firmware/blobs 非 Cargo 资产）"
            )
        att_present = [k for k in ("attestation_format", "attestation_path", "attestation_sha256") if k in sc]
        if att_present and len(att_present) != 3:
            errors.append("[supply_chain] attestation_format/path/sha256 须同时在席或同时缺席")
        if "attestation_sha256" in sc and not _is_nonzero_hex64(sc["attestation_sha256"]):
            errors.append("[supply_chain].attestation_sha256 须为非全零 64 位小写十六进制串")

        if "source_manifest_path" in sc or "source_manifest_sha256" in sc:
            if not (_is_nonempty_str(sc.get("source_manifest_path")) and
                    _is_nonzero_hex64(sc.get("source_manifest_sha256"))):
                errors.append("[supply_chain] source_manifest_path/source_manifest_sha256 须成对填写且摘要非零")
            elif root_dir is None:
                errors.append("来源清单须指定 --root 以实算摘要并核对四层来源")

        if root_dir is not None:
            for kind, label in (("sbom", "SBOM"), ("attestation", "attestation")):
                path = sc.get(f"{kind}_path")
                if not _is_nonempty_str(path):
                    continue
                measured = measure(path, f"[supply_chain]: {label}")
                if measured is None:
                    continue
                actual, _ = measured
                expected = sc.get(f"{kind}_sha256")
                if actual != expected:
                    errors.append(
                        f"[supply_chain]: {label} 哈希篡改/不匹配（期望 {expected}，实测 {actual}）"
                    )

        # 全账本规范化摘要校验（捕获 TOML 任意字段或哈希篡改）
        recorded_canon = sc.get("canonical_sha256")
        if not _is_nonzero_hex64(recorded_canon):
            errors.append("[supply_chain].canonical_sha256 须为非全零 64 位小写十六进制串")
        else:
            expected_canon = compute_canonical_sha256(doc)
            if recorded_canon != expected_canon:
                errors.append(
                    f"[supply_chain].canonical_sha256 校验失败（疑似哈希或字段篡改：记录 {recorded_canon}，重算 {expected_canon}）"
                )

    # 5. [artifacts] 可选分区镜像摘要
    if "artifacts" in doc:
        art = doc["artifacts"]
        if not isinstance(art, dict):
            errors.append("[artifacts] 须为表")
        else:
            unknown_art = sorted(set(art.keys()) - {"partitions"})
            if unknown_art:
                errors.append(f"[artifacts] 含未知键：{unknown_art}")
            parts = art.get("partitions", [])
            if not isinstance(parts, list):
                errors.append("[[artifacts.partitions]] 须为表数组")
            else:
                for idx, part in enumerate(parts):
                    where = f"[[artifacts.partitions]][{idx}]"
                    if _check_exact_keys(part, where, PARTITION_REQUIRED, PARTITION_ALLOWED, errors):
                        if "size_bytes" in part and (not _is_int(part["size_bytes"]) or part["size_bytes"] < 0):
                            errors.append(f"{where}.size_bytes 须为非负整数")
                        if "sha256" in part and not _is_hex64(part["sha256"]):
                            errors.append(f"{where}.sha256 须为 64 位小写十六进制串")
                        if root_dir is not None and _is_nonempty_str(part.get("path")):
                            measured = measure(part["path"], f"{where}: 分区镜像")
                            if measured is not None and measured != (part.get("sha256"), part.get("size_bytes")):
                                errors.append(f"{where}: 分区镜像哈希或大小不匹配")

    # 6. [verification] 与 claim_level 诚实门（L1_ASSEMBLABLE..L4_SUPPORTED，严禁越级虚报）
    ver = doc.get("verification")
    if not isinstance(ver, dict):
        errors.append("缺少必填节 [verification]")
    else:
        _check_exact_keys(ver, "[verification]", ("claim_level",), VERIFICATION_ALLOWED, errors)
        claim = ver.get("claim_level")
        if not isinstance(claim, str) or claim not in CLAIM_LEVEL_SET:
            errors.append(
                f"[verification].claim_level 值 {claim!r} 不在白名单 {list(CLAIM_LEVELS)} 内"
            )
        # §5.2 的 L1 示例未声明阶段：视为尚未提供运行证据，绝非通过 Stage 0。
        stage = ver.get("bringup_stage", 0)
        if not _is_int(stage) or not isinstance(claim, str) or stage not in STAGES.get(claim, ()):
            errors.append(f"[verification].bringup_stage={stage!r} 与 {claim} 不符")
        elif stage == 0:
            if ("boot_fw" in ver or "evidence_path" in ver or ver.get("recovery_drill_verified")
                    or any(k.endswith("_evidence_sha256") or k.endswith("_report_sha256") for k in ver)):
                errors.append("L1 阶段 0 仅声明装配，不接受未验证的证据路径")
        else:
            for key in ("boot_fw", "evidence_path"):
                if not _is_nonempty_str(ver.get(key)):
                    errors.append(f"[verification].{key} 须为非空字符串")
            for where, entry in non_cargo_entries:
                if entry.get("sha256") == ZERO_SHA256 or entry.get("size") == 0:
                    errors.append(f"{where} 禁止全零占位 sha256 或零长度")
            if isinstance(inputs, dict):
                for section, key in INPUT_FILE_DIGESTS.items():
                    item = inputs.get(section)
                    if isinstance(item, dict) and (item.get(key) == ZERO_SHA256 or item.get("git_commit") == "0" * 40):
                        errors.append(f"inputs.{section} 禁止全零摘要或提交")
            if root_dir is None:
                errors.append("阶段证据须指定 --root 以实算证据、固件与制品摘要")
            if stage == 1 and not _is_nonzero_hex64(ver.get("device_evidence_sha256")):
                errors.append("Stage 1 须提供 device_evidence_sha256")
        if "form_factor" in ver:
            form = ver["form_factor"]
            if not isinstance(form, str) or form not in FORM_FACTOR_VALUES:
                errors.append(f"[verification].form_factor 须属于 {list(FORM_FACTOR_VALUES)}")
        if "bcts_result" in ver and ver["bcts_result"] not in BCTS_RESULT_VALUES:
            errors.append(f"[verification].bcts_result 须属于 {sorted(BCTS_RESULT_VALUES)}")
        # BCTS 通过声明与报告摘要须 Stage 5 绑定（与 vendor_bringup 同律）：
        # 低阶段锁不得虚报 bcts_result='pass' 或携带未绑定的 BCTS 报告摘要。
        if _is_int(stage) and stage < 5:
            if ver.get("bcts_result") == "pass":
                errors.append("[verification].bcts_result='pass' 须 bringup_stage>=5（低阶段不得虚报 BCTS 通过）")
            if "bcts_report_sha256" in ver:
                errors.append("bringup_stage<5 不得携带 bcts_report_sha256（未绑定 BCTS 报告）")
        if "recovery_drill_verified" in ver and not isinstance(ver["recovery_drill_verified"], bool):
            errors.append("[verification].recovery_drill_verified 须为布尔值")

        if claim == "L2_SIM_BOOTED":
            if not _is_nonempty_str(ver.get("sim_topology")):
                errors.append("claim_level = L2_SIM_BOOTED 须声明非空 [verification].sim_topology")
            if not _is_nonzero_hex64(ver.get("sim_evidence_sha256")):
                errors.append("claim_level = L2_SIM_BOOTED 须提供非全零 [verification].sim_evidence_sha256")

        if claim in ("L3_HW_INSTALLED", "L4_SUPPORTED"):
            if ver.get("recovery_drill_verified") is not True:
                errors.append(
                    f"claim_level = {claim} 须具备实机恢复演练记录（recovery_drill_verified = true）"
                )
            if not _is_nonzero_hex64(ver.get("device_evidence_sha256")):
                errors.append(
                    f"claim_level = {claim} 须提供非全零实机证据摘要 device_evidence_sha256"
                )
            if not _is_nonzero_hex64(ver.get("recovery_evidence_sha256")):
                errors.append("[verification].recovery_evidence_sha256 须为非全零 64 位小写十六进制串")

        if claim == "L4_SUPPORTED":
            if ver.get("bcts_result") != "pass":
                errors.append("claim_level = L4_SUPPORTED 须具备 bcts_result = 'pass'")
            if not _is_nonempty_str(ver.get("bcts_frozen_version")):
                errors.append("claim_level = L4_SUPPORTED 须声明非空 bcts_frozen_version")
            if not _is_nonzero_hex64(ver.get("bcts_report_sha256")):
                errors.append("claim_level = L4_SUPPORTED 须提供非全零 BCTS 报告摘要 bcts_report_sha256")
            if ver.get("form_factor") == "watch" and not _is_nonzero_hex64(ver.get("power_budget_report_sha256")):
                errors.append(
                    "手表形态 claim_level = L4_SUPPORTED 须提供非全零真机能耗报告摘要 power_budget_report_sha256"
                )
            # 硬裁决 #1：Stage 5 接入外置 DMA Vendor HAL ([[blobs]]) 升级 L4_SUPPORTED 前
            # 必须启用硬件 SMMU domain 强制隔离，严禁仅靠 ADR-82-D7 披露宣称 L4_SUPPORTED。
            if doc.get("blobs") and isinstance(inputs, dict):
                brd = inputs.get("board")
                if isinstance(brd, dict) and brd.get("smmu_enforced") is not True:
                    errors.append(
                        "Stage 5 接入外置 DMA Vendor HAL ([[blobs]]) 升级 claim_level = L4_SUPPORTED 前"
                        "须开启 [inputs.board].smmu_enforced = true"
                    )

        if not errors and stage > 0:
            key = "sim_evidence_sha256" if claim == "L2_SIM_BOOTED" else "device_evidence_sha256"
            try:
                path = ver["evidence_path"]
                raw = read_file(root_dir, path, ver[key])
                check_manifest(raw, (root_dir / path).parent, doc)
            except (ValueError, OSError, RecursionError) as exc:
                errors.append(f"[verification].evidence_path: {exc}")

    # 仅已通过结构门的锁才能和外置清单对拍；不自动发现镜像、不联网。
    if not errors and "source_manifest_path" in sc:
        try:
            path = sc["source_manifest_path"]
            raw = read_file(root_dir, path, sc["source_manifest_sha256"])
            check_sources(raw, (root_dir / path).parent, doc)
        except (ValueError, OSError, RecursionError) as exc:
            errors.append(f"[supply_chain].source_manifest_path: {exc}")
    return errors


INPUT_FILE_DIGESTS = {
    "core": "artifact_sha256",
    "soc": "artifact_sha256",
    "board": "artifact_sha256",
    "product": "manifest_sha256",
}


def verify_input_files(doc: dict[str, Any], paths: dict[str, Path]) -> list[str]:
    """Compare selected files with an already structurally verified lock."""
    if paths.keys() != INPUT_FILE_DIGESTS.keys():
        return ["--input-file 须各提供一份 core、soc、board、product 文件"]
    errors: list[str] = []
    for component, digest_field in INPUT_FILE_DIGESTS.items():
        path = paths[component]
        field = f"[inputs.{component}].{digest_field}"
        try:
            if path.is_symlink() or not path.is_file():
                errors.append(f"{field} 对账输入须为普通文件：{path}")
                continue
            actual, _ = sha256_file(path)
        except OSError as exc:
            errors.append(f"{field} 读取失败：{exc}")
            continue
        if actual != doc["inputs"][component][digest_field]:
            errors.append(f"{field} 与提供的文件 SHA-256 不符：{path}")
    return errors


def verify_l1_machine_inputs(doc: dict[str, Any], paths: dict[str, Path]) -> list[str]:
    """Offline evidence only: match all four bytes and distinct declared origins.

    This does not contact the remotes, authenticate them or certify a device.
    """
    errors = verify_input_files(doc, paths)
    if paths.keys() != INPUT_FILE_DIGESTS.keys():
        return errors
    identities = set()
    origins = set()
    for kind, path in paths.items():
        try:
            st = path.stat()
        except OSError:
            continue  # verify_input_files already reported the missing input
        identity = (st.st_dev, st.st_ino)
        if identity in identities:
            errors.append(f"[inputs.{kind}] 不同层引用同一文件")
        identities.add(identity)
        section = doc["inputs"][kind]
        if section[INPUT_FILE_DIGESTS[kind]] == "0" * 64 or section["git_commit"] == "0" * 40:
            errors.append(f"[inputs.{kind}] 禁止全零摘要或提交")
        try:
            origin = repo_identity(section["repo"])
        except ValueError:
            errors.append(f"[inputs.{kind}].repo 合成占位来源或非规范仓路径")
            continue
        if origin in origins:
            errors.append(f"[inputs.{kind}].repo 重复来源仓")
        origins.add(origin)
    return errors


# BSP §3.3 / 兼容执行环境实施设计 §1.7：依赖 S4（EL2 虚机化面）的产品面。
# entry_el = "el1" 的板（QHEE / Hyp 独占 EL2 的零售机）禁止勾选；这里只是机器
# 可读的闭集，产品清单的 schema 与 provider 词表仍归 berry_assemble。
S4_CAPABILITIES: frozenset[str] = frozenset({"compat:t3-microvm"})
S4_SERVICES: frozenset[str] = frozenset({"berry-vmm"})


def check_entry_el_admission(
    entry_el: Any, capabilities: Any = (), services: Any = (),
) -> list[str]:
    """BSP §5.1 闸门 3 的 EL1 臂：entry_el = "el1" 的板不得勾选依赖 S4 的产品面。

    capabilities / services 为产品勾选的能力键与服务名（required ∪ optional；
    forbidden 是禁带，不算勾选）。el2 与无 AArch64 特权级概念的板（entry_el
    为 None，x86_64 省略该键）不受限。静态声明检查不证明 EL2 在实机可用；
    运行期由 berry-keystore admit_compat_tier 同判拒收。
    """
    if entry_el != "el1":
        return []
    errors: list[str] = []
    caps = sorted(set(capabilities) & S4_CAPABILITIES)
    svcs = sorted(set(services) & S4_SERVICES)
    if caps:
        errors.append(
            f'entry_el = "el1" 的板不得勾选依赖 S4（EL2 虚机化）的产品能力 {caps}'
            "（BSP §3.3：无 EL2 / 不支持 T3——T3 microVM 产品由本门与 "
            "berry-keystore admit_compat_tier 同判拒收）"
        )
    if svcs:
        errors.append(
            f'entry_el = "el1" 的板不得勾选依赖 S4（EL2 虚机化）的服务 {svcs}'
            "（BSP §3.3：无 EL2 / 不支持 T3）"
        )
    return errors


def admit_lock_file(path: Path, input_files: dict[str, Path] | None) -> list[str]:
    """真机装配准入口：四份显式输入字节各对一层，结构与诚实门同源 verify_lock_file。

    等价于 ``--verify PATH --l1-machine-check --input-file core=… soc=… board=…
    product=…``：逐层比对摘要，拒文件别名（同一文件冒充多层）、占位来源、
    全零摘要或提交与重复来源仓。缺任一层即拒，不从仓库字节顶替调用方的显式
    选择。离线对账不证明远端提交存在、仓库控制权独立或实机通过。
    """
    if not isinstance(input_files, dict) or input_files.keys() != INPUT_FILE_DIGESTS.keys():
        return ["装配准入须各提供一份显式输入文件：core、soc、board、product"]
    return verify_lock_file(path, input_files=input_files, l1_machine_check=True)


def needs_bundle(doc: dict[str, Any]) -> bool:
    """只对阶段证据或显式绑定来源清单的锁默认按锁旁包实算；旧 L1 声明不变。"""
    ver, sc = doc.get("verification"), doc.get("supply_chain")
    return ((isinstance(ver, dict) and bool(ver.get("bringup_stage"))) or
            (isinstance(sc, dict) and "source_manifest_path" in sc))


def verify_lock_file(
    path: Path, root_dir: Path | None = None, input_files: dict[str, Path] | None = None,
    *, l1_machine_check: bool = False,
) -> list[str]:
    try:
        raw = path.read_bytes()
    except OSError as exc:
        return [f"{path}: 读取失败：{exc}"]
    try:
        doc = tomllib.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
        return [f"{path}: TOML 解析失败：{exc}"]
    if root_dir is None and needs_bundle(doc):
        root_dir = path.parent
    errors = verify_lock(doc, root_dir=root_dir)
    if not errors and input_files is not None:
        errors.extend(verify_l1_machine_inputs(doc, input_files) if l1_machine_check else verify_input_files(doc, input_files))
    elif l1_machine_check and input_files is None:
        errors.append("L1 机检须同时提供四份 --input-file（core、soc、board、product）")
    return errors


def _sample_spec(claim_level: str = "L4_SUPPORTED") -> dict[str, Any]:
    ver: dict[str, Any] = {"claim_level": claim_level, "bringup_stage": 5}
    if claim_level == "L2_SIM_BOOTED":
        ver["bringup_stage"] = 2
        ver["sim_topology"] = "qemu-virt-gicv2-headless"
        ver["sim_evidence_sha256"] = "2" * 64
    elif claim_level == "L3_HW_INSTALLED":
        ver["bringup_stage"] = 3
        ver["recovery_drill_verified"] = True
        ver["recovery_evidence_sha256"] = "3" * 64
        ver["device_evidence_sha256"] = "4" * 64
    elif claim_level == "L4_SUPPORTED":
        ver["recovery_drill_verified"] = True
        ver["recovery_evidence_sha256"] = "3" * 64
        ver["device_evidence_sha256"] = "4" * 64
        ver["bcts_frozen_version"] = "bcts-1.1.0"
        ver["bcts_result"] = "pass"
        ver["bcts_report_sha256"] = "5" * 64
    else:
        ver["bringup_stage"] = 0

    return {
        "schema": 1,
        "generated_by": DEFAULT_GENERATOR,
        "target_arch": "aarch64",
        "platform_level": 1,
        "build_type": "user",
        "inputs": {
            "core": {
                "repo": "https://example.invalid/berryos/core",
                "version": "0.1.0",
                "git_commit": "a" * 40,
                "artifact_sha256": "1" * 64,
            },
            "soc": {
                "id": "qcom-sdm660",
                "repo": "https://example.invalid/berryos/soc-qcom",
                "version": "0.1.0",
                "platform_level_req": ">=1, <2",
                "git_commit": "b" * 40,
                "artifact_sha256": "6" * 64,
            },
            "board": {
                "id": "qcom-sdm660-r11s",
                "board_rev": "r11s-pvt",
                "entry_el": "el1",
                "smmu_enforced": claim_level == "L4_SUPPORTED",
                "smmu_disclosure": (
                    "Stage 5 SMMU domain enforcement enabled"
                    if claim_level == "L4_SUPPORTED"
                    else "ADR-82-D7: Stage 0-3 bringup without SMMU domain enforcement"
                ),
                "repo": "https://example.invalid/berryos/board-r11s",
                "version": "0.1.0",
                "platform_level_req": ">=1, <2",
                "git_commit": "c" * 40,
                "artifact_sha256": "7" * 64,
            },
            "product": {
                "id": "berry-phone-r11s",
                "vendor": "BerryOS",
                "repo": "https://example.invalid/berryos/product-phone",
                "version": "0.1.0",
                "platform_level_req": ">=1, <2",
                "git_commit": "d" * 40,
                "manifest_sha256": "8" * 64,
            },
        },
        "firmware": [
            {
                "subsystem": "adsp",
                "path": "fw/adsp.mdt",
                "license": "Proprietary-Qualcomm",
                "origin": "stock-r11s-firmware-partition",
                "sha256": "9" * 64,
                "size": 128,
                "usage": "sdm660-adsp-pil-firmware",
            }
        ],
        "blobs": [
            {
                "slot": "drv-gpu-adreno",
                "path": "blobs/libadreno.so",
                "license": "Proprietary-Qualcomm",
                "origin": "stock-r11s-vendor-partition",
                "sha256": "e" * 64,
                "size": 256,
                "usage": "adreno-512-userland-bridge",
            }
        ],
        "supply_chain": {
            "sbom_format": "CycloneDX-1.5",
            "sbom_path": "sbom/release.cdx.json",
            "sbom_sha256": "f" * 64,
            "sbom_covers_non_cargo_blobs": True,
        },
        "artifacts": {
            "partitions": [
                {
                    "name": "rootfs",
                    "format": "cpio-newc",
                    "path": "out/rootfs.cpio",
                    "size_bytes": 512,
                    "sha256": "a" * 64,
                }
            ]
        },
        "verification": ver,
    }


def _check_bsp_example() -> list[str]:
    """直接验证标准原文，禁止通过 generate_lock 补字段或重算后回填摘要。"""
    standard = Path(__file__).resolve().parents[1] / "docs/BSP与板级平台契约标准-v1.0.md"
    try:
        text = standard.read_text(encoding="utf-8")
        section = text.partition("### 5.2 `release.lock.toml`")[2].partition("\n### ")[0]
        blocks = re.findall(r"^```toml\n(.*?)^```$", section, re.MULTILINE | re.DOTALL)
        if len(blocks) != 1:
            return [f"{standard.name} §5.2 应有一个 TOML 示例，实际 {len(blocks)} 个"]
        doc = tomllib.loads(blocks[0])
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
        return [f"{standard.name} §5.2 示例读取失败：{exc}"]
    errors = verify_lock(doc)
    if not errors:
        ver = doc["verification"]
        if (ver["claim_level"] != "L1_ASSEMBLABLE" or ver.get("recovery_drill_verified")
                or ver.get("bcts_result", "not-run") != "not-run"):
            errors.append("示例须为 L1_ASSEMBLABLE，不得声称已做恢复演练或 BCTS")
    return errors


def _selftest() -> int:
    legs = 0
    fails = 0

    def leg(name: str, cond: bool, detail: str = "") -> None:
        nonlocal legs, fails
        legs += 1
        if not cond:
            fails += 1
            suffix = f"（{detail}）" if detail else ""
            print(f"release_lock: selftest FAIL: {name}{suffix}", file=sys.stderr)

    from board_evidence_fixture import fixture

    # ① 正例：四级 claim_level 确定性生成 + 字节恒等 + 回读校验全过
    errors = _check_bsp_example()
    leg("BSP 标准 §5.2 release.lock.toml 原例", not errors, "; ".join(errors))

    # ② 落盘实算哈希 + 磁盘篡改 + TOML 篡改拒面
    with tempfile.TemporaryDirectory() as td:
        root = Path(td) / "bundle"
        for rel, content in (
            ("fw/adsp.mdt", b"ADSP-FIRMWARE-V1"),
            ("blobs/libadreno.so", b"ADRENO-BRIDGE-BLOB"),
            ("sbom/release.cdx.json", b'{"bomFormat":"CycloneDX","specVersion":"1.5"}'),
            ("out/rootfs.cpio", b"070701TRAILER!!!"),
        ):
            p = root / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(content)

        for lvl in CLAIM_LEVELS:
            spec = _sample_spec(lvl)
            fixture(root, spec)
            _, text_a = generate_lock(spec, root_dir=root)
            _, text_b = generate_lock(spec, root_dir=root)
            leg(f"正例 {lvl}：两次生成字节完全一致", text_a == text_b)
            errs = verify_lock(tomllib.loads(text_a), root_dir=root)
            leg(f"正例 {lvl}：回读校验通过", errs == [], "; ".join(errs))

        for form in FORM_FACTOR_VALUES:
            spec = _sample_spec("L4_SUPPORTED")
            spec["verification"]["form_factor"] = form
            fixture(root, spec)
            _, text = generate_lock(spec, root_dir=root)
            errors = verify_lock(tomllib.loads(text), root_dir=root)
            leg(f"形态正例：{form} 回读", not errors, "; ".join(errors))

        spec = _sample_spec("L4_SUPPORTED")
        fixture(root, spec)
        valid_lock, rendered = generate_lock(spec, root_dir=root)
        lock_path = root / "release.lock.toml"
        lock_path.write_text(rendered, encoding="utf-8")

        errs = verify_lock_file(lock_path, root_dir=root)
        leg("落盘正例：--verify 对账实算哈希全过", errs == [], "; ".join(errs))

        # 保持锁文件不变，单独检验可选 attestation 的本地字节，而非锁内规范化摘要。
        att_path = root / "out/release.intoto.jsonl"
        att_bytes = b'{"fixture":1}\n'
        att_path.write_bytes(att_bytes)
        att_spec = _sample_spec("L1_ASSEMBLABLE")
        att_spec["supply_chain"].update(
            attestation_format="in-toto-v1",
            attestation_path="out/release.intoto.jsonl",
            attestation_sha256=hashlib.sha256(att_bytes).hexdigest(),
        )
        _, att_text = generate_lock(att_spec, root_dir=root)
        att_lock = root / "attested.lock.toml"
        att_lock.write_text(att_text, encoding="utf-8")
        errs = verify_lock_file(att_lock, root_dir=root)
        leg("--root：attestation 文件摘要匹配", not errs, "; ".join(errs))
        att_path.write_bytes(b'{"fixture":2}\n')
        errs = verify_lock_file(att_lock, root_dir=root)
        leg("--root：attestation 等长单字节篡改",
            len(errs) == 1 and "attestation 哈希" in errs[0], "; ".join(errs))
        att_path.unlink()
        errs = verify_lock_file(att_lock, root_dir=root)
        leg("--root：attestation 文件缺失",
            len(errs) == 1 and "attestation 文件缺失" in errs[0], "; ".join(errs))
        errs = verify_lock_file(att_lock)
        leg("无 --root：声明 attestation 不读取本地文件", not errs, "; ".join(errs))
        # 根外的副本与声明逐字节相等。重算规范化摘要，确保只因路径归属失败。
        outside = Path(td) / "external.jsonl"
        outside.write_bytes(att_bytes)
        bad_paths = [str(outside.resolve()), "../external.jsonl"]
        try:
            (root / "out/linked.jsonl").symlink_to(outside.resolve())
        except (OSError, NotImplementedError) as exc:
            print(f"release_lock: skip symlink fixture: {exc}", file=sys.stderr)
        else:
            bad_paths.append("out/linked.jsonl")
        for path in bad_paths:
            candidate = tomllib.loads(att_text)
            candidate["supply_chain"]["attestation_path"] = path
            candidate["supply_chain"]["canonical_sha256"] = compute_canonical_sha256(candidate)
            errs = verify_lock(candidate, root_dir=root)
            leg(f"拒面：根外证明 {path}", len(errs) == 1 and "--root" in errs[0], "; ".join(errs))
        drift = copy.deepcopy(att_spec)
        drift["firmware"][0]["path"] = "../external.jsonl"
        try:
            generate_lock(drift, root_dir=root)
        except ValueError as exc:
            leg("拒面：生成时固件越根", "--root" in str(exc), str(exc))
        else:
            leg("拒面：生成时固件越根", False)
        for field, bad in (("attestation_path", " "), ("attestation_format", 1),
                           ("attestation_sha256", ZERO_SHA256)):
            malformed = tomllib.loads(att_text)
            malformed["supply_chain"][field] = bad
            malformed["supply_chain"]["canonical_sha256"] = compute_canonical_sha256(malformed)
            errs = verify_lock(malformed)
            leg(f"拒面：{field} 无效", any(field in e for e in errs), "; ".join(errs))

        # 篡改 TOML 中的核心工件哈希（改 1 个合法 hex 字符，不重算 canonical_sha256）
        tampered_toml = rendered.replace('artifact_sha256 = "' + "1" * 64 + '"', 'artifact_sha256 = "' + "2" * 64 + '"')
        tampered_path = root / "tampered.lock.toml"
        tampered_path.write_text(tampered_toml, encoding="utf-8")
        errs = verify_lock_file(tampered_path)
        leg("拒面：篡改 TOML 内哈希被 canonical_sha256 拦下",
            any("canonical_sha256" in e for e in errs), "; ".join(errs))

        # 篡改磁盘上固件文件字节，重新验原 lock_path
        (root / "fw/adsp.mdt").write_bytes(b"ADSP-FIRMWARE-TAMPERED")
        errs = verify_lock_file(lock_path, root_dir=root)
        leg("拒面：磁盘固件文件篡改被 SHA-256 拦下",
            any("篡改" in e or "不匹配" in e for e in errs), "; ".join(errs))

    # ③ 越级虚报 L4_SUPPORTED 拒面（缺恢复记录 / 缺 BCTS 摘要 / BCTS 未过 / 全零占位 / 手表缺能耗报告）
    def expect_invalid(name: str, mutate_fn, expect_substr: str) -> None:
        base_doc = copy.deepcopy(valid_lock)
        mutate_fn(base_doc)
        # 重封 canonical_sha256，专注检验语义诚实门而非签名门
        if isinstance(base_doc.get("supply_chain"), dict):
            base_doc["supply_chain"]["canonical_sha256"] = compute_canonical_sha256(base_doc)
        errs = verify_lock(base_doc)
        leg(name, any(expect_substr in e for e in errs), "; ".join(errs))

    for bad_form in ("Watch", "wacth", "server", 123, ["watch"], {"name": "watch"}):
        expect_invalid(
            f"形态拒面：{bad_form!r}",
            lambda d: d["verification"].__setitem__("form_factor", bad_form),
            "[verification].form_factor",
        )
        spec = _sample_spec("L1_ASSEMBLABLE")
        spec["verification"]["form_factor"] = bad_form
        try:
            generate_lock(spec)
        except ValueError as exc:
            leg(f"生成拒面：{bad_form!r}", "[verification].form_factor" in str(exc), str(exc))
        else:
            leg(f"生成拒面：{bad_form!r}", False)

    expect_invalid(
        "拒面：L4_SUPPORTED 缺实机恢复记录",
        lambda d: d["verification"].__setitem__("recovery_drill_verified", False),
        "recovery_drill_verified",
    )
    expect_invalid(
        "拒面：L4_SUPPORTED 缺 BCTS 摘要",
        lambda d: d["verification"].pop("bcts_report_sha256", None),
        "bcts_report_sha256",
    )
    expect_invalid(
        "拒面：L4_SUPPORTED 且 bcts_result = fail",
        lambda d: d["verification"].__setitem__("bcts_result", "fail"),
        "bcts_result",
    )
    expect_invalid(
        "拒面：L4_SUPPORTED 用全零占位 BCTS 摘要",
        lambda d: d["verification"].__setitem__("bcts_report_sha256", ZERO_SHA256),
        "bcts_report_sha256",
    )
    expect_invalid(
        "拒面：手表形态 L4_SUPPORTED 缺真机能耗报告摘要",
        lambda d: d["verification"].__setitem__("form_factor", "watch"),
        "power_budget_report_sha256",
    )
    # ③½ Stage-0/低阶段 BCTS 诚实门（与 vendor_bringup 同律）：装配锁不得虚报
    #    bcts_result=pass 或携带未绑定报告摘要（回归 _report_sha256 后缀漏项）。
    for label, extra in (
        ("L1 虚报 bcts_result=pass", {"bcts_result": "pass"}),
        ("L1 携带 bcts_report_sha256", {"bcts_report_sha256": "5" * 64}),
        ("L1 携带 power_budget_report_sha256", {"power_budget_report_sha256": "6" * 64}),
        ("L1 虚报 pass+报告摘要", {"bcts_result": "pass", "bcts_report_sha256": "5" * 64}),
    ):
        l1 = _sample_spec("L1_ASSEMBLABLE")
        l1["verification"].update(extra)
        l1["supply_chain"]["canonical_sha256"] = compute_canonical_sha256(l1)
        errs = verify_lock(l1)
        leg(f"拒面：{label}", errs != [], "; ".join(errs))
    l1_ok = _sample_spec("L1_ASSEMBLABLE")
    l1_ok["verification"]["bcts_result"] = "not-run"
    l1_ok["supply_chain"]["canonical_sha256"] = compute_canonical_sha256(l1_ok)
    leg("正例：L1 bcts_result=not-run 放行", verify_lock(l1_ok) == [],
        "; ".join(verify_lock(l1_ok)))
    expect_invalid(
        "拒面：L3_HW_INSTALLED 缺实机证据摘要",
        lambda d: (
            d["verification"].__setitem__("claim_level", "L3_HW_INSTALLED"),
            d["verification"].pop("device_evidence_sha256", None),
        ),
        "device_evidence_sha256",
    )
    expect_invalid(
        "拒面：L2_SIM_BOOTED 缺仿真证据摘要",
        lambda d: (
            d["verification"].__setitem__("claim_level", "L2_SIM_BOOTED"),
            d["verification"].__setitem__("sim_topology", "qemu-virt"),
        ),
        "sim_evidence_sha256",
    )

    # ④ 未知键、坏 schema、缺 [blob] 字段、SBOM 未覆盖非 Cargo 资产、platform_level 越界拒面
    expect_invalid(
        "拒面：未知顶层键",
        lambda d: d.__setitem__("rogue_top", 1),
        "未知顶层键",
    )
    expect_invalid(
        "拒面：[verification] 未知子键",
        lambda d: d["verification"].__setitem__("fake_badge", True),
        "未知键",
    )
    expect_invalid(
        "拒面：schema = 2",
        lambda d: d.__setitem__("schema", 2),
        "schema",
    )
    expect_invalid(
        "拒面：[[blobs]] 缺 usage 字段",
        lambda d: d["blobs"][0].pop("usage", None),
        "usage",
    )
    expect_invalid(
        "拒面：SBOM 未覆盖非 Cargo 资产",
        lambda d: d["supply_chain"].__setitem__("sbom_covers_non_cargo_blobs", False),
        "sbom_covers_non_cargo_blobs",
    )
    expect_invalid(
        "拒面：attestation 三字段缺项",
        lambda d: d["supply_chain"].update(attestation_format="in-toto-v1"),
        "attestation_format/path/sha256",
    )
    expect_invalid(
        "拒面：platform_level 超出 board.platform_level_req",
        lambda d: d.__setitem__("platform_level", 2),
        "platform_level_req",
    )
    expect_invalid(
        "拒面：Stage 5 外置 DMA Vendor HAL 未开 smmu_enforced 禁报 L4_SUPPORTED",
        lambda d: d["inputs"]["board"].update({"smmu_enforced": False, "smmu_disclosure": "ADR-82-D7"}),
        "smmu_enforced",
    )
    expect_invalid(
        "拒面：重复 Vendor HAL 槽位",
        lambda d: d["blobs"].append(copy.deepcopy(d["blobs"][0])),
        ".slot 重复",
    )
    expect_invalid(
        "拒面：重复固件路径",
        lambda d: d["firmware"].append(copy.deepcopy(d["firmware"][0])),
        ".path 重复",
    )

    # ④b EL1 × S4 诚实门（BSP §3.3 / §5.1 闸门 3）：只咬 el1 板上的 S4 产品面。
    for label, entry_el, caps, svcs, hit in (
        ("el1 板拒 S4 能力", "el1", ["display:primary", "compat:t3-microvm"], [], "S4"),
        ("el1 板拒 berry-vmm 服务", "el1", [], ["phone-shell", "berry-vmm"], "berry-vmm"),
        ("el1 板原生能力放行", "el1", ["display:primary", "input:touch"], ["guifbd", "phone-shell"], None),
        ("el2 板不受 EL1 门限", "el2", ["compat:t3-microvm"], ["berry-vmm"], None),
        ("无特权级概念的板不受 EL1 门限", None, ["compat:t3-microvm"], ["berry-vmm"], None),
    ):
        errs = check_entry_el_admission(entry_el, caps, svcs)
        leg(f"EL1 × S4：{label}", (hit is None and errs == []) or (hit is not None and any(hit in e for e in errs)),
            "; ".join(errs))

    with tempfile.TemporaryDirectory() as td:
        root = Path(td)
        spec = _sample_spec("L1_ASSEMBLABLE")
        files = {component: root / component for component in INPUT_FILE_DIGESTS}
        for component, path in files.items():
            path.write_bytes(f"fixture:{component}".encode("ascii"))
            spec["inputs"][component][INPUT_FILE_DIGESTS[component]], _ = sha256_file(path)
        _, text = generate_lock(spec)
        lock = root / "release.lock.toml"
        lock.write_text(text, encoding="utf-8")

        errors = verify_lock_file(lock, input_files=files)
        leg("四输入文件摘要对拍", errors == [], str(errors))
        strict_errors = verify_lock_file(lock, input_files=files, l1_machine_check=True)
        leg("L1 机检拒绝合成来源声明", any("合成占位来源" in e for e in strict_errors), str(strict_errors))
        # Use a local-only URL fixture to exercise the declaration rules, never as a board claim.
        strict = copy.deepcopy(spec)
        for kind in INPUT_SECTIONS:
            strict["inputs"][kind]["repo"] = f"https://git.example.org/berry/{kind}.git"
        lock.write_text(generate_lock(strict)[1], encoding="utf-8")
        def strict_check():
            return verify_lock_file(lock, input_files=files, l1_machine_check=True)
        leg("四层输入正例", strict_check() == [])
        leg("缺实物输入", bool(verify_lock_file(lock, l1_machine_check=True)))
        old = strict["inputs"]["product"].copy()
        strict["inputs"]["product"]["repo"] = "ssh://git@GIT.example.org/berry/core/"
        lock.write_text(generate_lock(strict)[1], encoding="utf-8")
        leg("换协议仍拒同一仓", any("重复来源仓" in e for e in strict_check()))
        strict["inputs"]["product"] = old.copy()
        lock.write_text(generate_lock(strict)[1], encoding="utf-8")
        leg("装配准入四层实物正例", admit_lock_file(lock, files) == [])
        strict["inputs"]["product"]["manifest_sha256"] = strict["inputs"]["board"]["artifact_sha256"]
        lock.write_text(generate_lock(strict)[1], encoding="utf-8")
        shared = dict(files, product=files["board"])
        errors = verify_lock_file(lock, input_files=shared, l1_machine_check=True)
        leg("同摘要同文件冒充两层", len(errors) == 1 and "同一文件" in errors[0], str(errors))
        # 装配准入口与四输入严格面同源：缺层拒、占位来源拒、同一文件冒充四层拒。
        leg("装配准入缺层即拒",
            any("显式输入" in e for e in admit_lock_file(lock, {"core": files["core"]}))
            and bool(admit_lock_file(lock, None)))
        errors = admit_lock_file(lock, shared)
        leg("装配准入拒同文件冒充两层", any("同一文件" in e for e in errors), str(errors))
        alias = root / "alias.bin"
        alias.write_bytes(b"synthetic: one file standing in for all four layers")
        same = copy.deepcopy(strict)
        for component, field in INPUT_FILE_DIGESTS.items():
            same["inputs"][component][field] = sha256_file(alias)[0]
        lock.write_text(generate_lock(same)[1], encoding="utf-8")
        errors = admit_lock_file(lock, dict.fromkeys(INPUT_FILE_DIGESTS, alias))
        leg("装配准入拒四层同一文件",
            len(errors) == 3 and all("同一文件" in e for e in errors), str(errors))
        lock.write_text(text, encoding="utf-8")
        leg("四输入文件不能只验部分", bool(verify_lock_file(lock, input_files={"core": files["core"]})))
        errors = admit_lock_file(lock, files)
        leg("装配准入拒合成占位来源", any("合成占位来源" in e for e in errors), str(errors))
        for component, path in files.items():
            original = path.read_bytes()
            path.write_bytes(original + b"!")
            errors = verify_lock_file(lock, input_files=files)
            prefix = f"[inputs.{component}].{INPUT_FILE_DIGESTS[component]}"
            leg(f"{component} 文件独立漂移被发现", len(errors) == 1 and errors[0].startswith(prefix), str(errors))
            path.write_bytes(original)
        files["board"].unlink()
        errors = verify_lock_file(lock, input_files=files)
        leg("四输入文件缺失被发现", len(errors) == 1 and errors[0].startswith("[inputs.board]"), str(errors))
        leg("结构校验兼容不提供输入文件", verify_lock_file(lock) == [])

    if fails:
        print(f"release_lock: FAIL: selftest {fails}/{legs} 腿红", file=sys.stderr)
        return 1
    print(f"release_lock: selftest ok（{legs} 腿）")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="BerryOS release.lock.toml（schema = 1）生成器与校验器")
    ap.add_argument("--verify", metavar="FILE", help="校验 release.lock.toml 完整性与诚实门")
    ap.add_argument("--emit", metavar="OUT", help="由 --spec JSON 确定性生成 release.lock.toml")
    ap.add_argument("--spec", metavar="JSON", help="配合 --emit 使用的输入规格 JSON 文件")
    ap.add_argument("--root", metavar="DIR", help="可选：待对账/实算 SHA-256 的工件根目录")
    ap.add_argument("--input-file", metavar="KIND=FILE", action="append", default=[],
                    help="--verify 的四输入字节对账：分别指定 core、soc、board、product")
    ap.add_argument("--l1-machine-check", action="store_true",
                    help="严格 L1 板级/产品机检：四份真实输入、独立来源仓、非占位摘要")
    ap.add_argument("--selftest", action="store_true", help="运行生成器与校验器自检")
    args = ap.parse_args(argv)

    input_files: dict[str, Path] | None = None
    if args.input_file:
        if not args.verify or args.emit or args.selftest:
            ap.error("--input-file 仅可与 --verify 使用")
        input_files = {}
        for entry in args.input_file:
            component, sep, path = entry.partition("=")
            if not sep or not path or component not in INPUT_FILE_DIGESTS or component in input_files:
                ap.error(f"--input-file 须指定唯一的 core、soc、board、product=FILE：{entry!r}")
            input_files[component] = Path(path)
        if input_files.keys() != INPUT_FILE_DIGESTS.keys():
            ap.error("--input-file 须各提供一份 core、soc、board、product 文件")

    if args.l1_machine_check and (not args.verify or args.emit or args.selftest):
        ap.error("--l1-machine-check 仅可与 --verify 使用")

    if args.selftest:
        return _selftest()

    root_dir = Path(args.root) if args.root else None

    if args.verify:
        errs = verify_lock_file(
            Path(args.verify), root_dir=root_dir, input_files=input_files,
            l1_machine_check=args.l1_machine_check,
        )
        if errs:
            for e in errs:
                print(f"release_lock: FAIL: {e}", file=sys.stderr)
            return 1
        if input_files is not None:
            print(f"release_lock: PASS ({args.verify}; 4 input files match SHA-256)")
        else:
            print(f"release_lock: PASS ({args.verify})")
        return 0

    if args.emit:
        if not args.spec:
            ap.error("--emit 须同时提供 --spec <json>")
        try:
            spec = json.loads(Path(args.spec).read_text(encoding="utf-8"))
            _, rendered = generate_lock(spec, root_dir=root_dir)
        except (OSError, ValueError, KeyError, TypeError) as exc:
            print(f"release_lock: FAIL: {exc}", file=sys.stderr)
            return 1
        out = Path(args.emit)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(rendered, encoding="utf-8")
        print(f"release_lock: emitted {out}")
        return 0

    ap.error("须指定 --verify <file>、--emit <out> --spec <json> 或 --selftest")
    return 2


if __name__ == "__main__":
    sys.exit(main())
