#!/usr/bin/env python3
"""Host-only static contract gate for BSP §3.3 PIL firmware packages.

The checker deliberately does not implement a PIL loader.  It inventories firmware
packages, checks disclosure/lock metadata and rejects kernel-side firmware embeds
or carved-out address constants.  ``--self-test`` exercises the same checker on a
small synthetic package and on each listed negative mutation.
"""
from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile
import tomllib
from typing import Any

# Keep this import by module path: release_lock.py is already the single source for
# the per-file [[firmware]]/[[blobs]] lock schema used by the BSP tools.
TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parent
sys.path.insert(0, str(TOOLS))
import release_lock  # noqa: E402

FIXTURE = TOOLS / "fixtures" / "pil-firmware"
BLOB_FIELDS = ("license", "origin", "sha256", "size", "usage")
HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
SEGMENT_RE = re.compile(r"^(?P<stem>.+)\.b(?P<num>\d{2})$", re.IGNORECASE)
FIRMWARE_NAME_RE = re.compile(r"(?:\.mdt|\.mbn|\.b\d{2})$", re.IGNORECASE)
INCLUDE_FW_RE = re.compile(
    r"include_(?:bytes|str)!\s*\(\s*[\"'][^\"']*(?:^|/)(?:fw|firmware)/[^\"']*[\"']",
    re.IGNORECASE,
)
HEX8_RE = re.compile(r"0x8[0-9a-fA-F_]{6,}")
RESERVED_RE = re.compile(r"reserved[-_ ]memory|/reserved-memory|carved[-_ ]out", re.IGNORECASE)
RESERVED_IDENT_RE = re.compile(r"\bRESERVED[_A-Z0-9]*\b")

PACKAGE_BASES = (Path("soc"), Path("tools/boards"), Path("vendor-bridges"))
SKIP_DIRS = {".git", "cargo-target", "target", "out", "__pycache__"}


def _sha256_size(path: Path) -> tuple[str, int]:
    digest = hashlib.sha256()
    size = 0
    with path.open("rb") as fh:
        while True:
            chunk = fh.read(65536)
            if not chunk:
                break
            digest.update(chunk)
            size += len(chunk)
    return digest.hexdigest(), size


def _is_under(path: Path, parent: Path) -> bool:
    try:
        path.relative_to(parent)
    except ValueError:
        return False
    return True


def _uses_symlink(root: Path, path: Path) -> bool:
    """Reject a payload whose lexical path crosses any symlink component."""
    if root.is_symlink():
        return True
    try:
        relative = path.relative_to(root)
    except ValueError:
        return True
    current = root
    for part in relative.parts:
        current /= part
        if current.is_symlink():
            return True
    return False


def _safe_rel(value: Any) -> str | None:
    if not isinstance(value, str) or not value.strip():
        return None
    value = value.replace("\\", "/")
    rel = Path(value)
    if rel.is_absolute() or any(part in ("", ".", "..") for part in rel.parts):
        return None
    return rel.as_posix()


def _walk_files(root: Path):
    """Yield files without traversing build/output trees."""
    if not root.is_dir():
        return
    for current, dirs, files in os.walk(root):
        dirs[:] = sorted(
            d for d in dirs
            if d not in SKIP_DIRS
            and not d.startswith(".")
            and not (Path(current) / d).is_symlink()
        )
        for name in sorted(files):
            path = Path(current) / name
            if path.is_symlink():
                yield path
            elif path.is_file():
                yield path


def _firmware_name(path: Path) -> bool:
    return bool(FIRMWARE_NAME_RE.search(path.name))


def _is_fixture_path(root: Path, path: Path) -> bool:
    try:
        rel = path.relative_to(root).parts
    except ValueError:
        return False
    return len(rel) >= 2 and rel[0:2] == ("tools", "fixtures")


def _valid_fw_dir(root: Path, fw: Path) -> bool:
    rel = fw.relative_to(root).parts
    for base in PACKAGE_BASES:
        bp = base.parts
        if rel[: len(bp)] != bp:
            continue
        # soc/<soc>/fw, tools/boards/<board>/fw, vendor-bridges/<bridge>/fw
        return len(rel) == len(bp) + 2 and rel[-1] == "fw"
    return False


def _package_root(root: Path, fw: Path) -> Path:
    return fw.parent


def _reject_symlink_dirs(root: Path, errors: list[str]) -> None:
    """Report and prune symlink directories before file inventory follows them."""
    if root.is_symlink():
        errors.append(f"固件目录不得为符号链接：{root.relative_to(root.parent)}")
        return
    for current, dirs, _files in os.walk(root, followlinks=False):
        kept = []
        for name in sorted(dirs):
            path = Path(current) / name
            if path.is_symlink():
                errors.append(f"固件目录不得为符号链接：{path}")
            else:
                kept.append(name)
        dirs[:] = kept


def _find_fw_dirs(root: Path, errors: list[str]) -> list[Path]:
    all_fw: list[Path] = []
    for base_rel in PACKAGE_BASES:
        base = root / base_rel
        if _uses_symlink(root, base):
            errors.append(f"固件命名空间不得穿过符号链接：{base_rel}")
            continue
        if not base.is_dir():
            continue
        for package in sorted(base.iterdir()):
            if package.is_symlink():
                errors.append(f"固件包入口不得为符号链接：{package.relative_to(root)}")
        for path in sorted(p for p in base.rglob("fw") if p.is_symlink() or p.is_dir()):
            if not _valid_fw_dir(root, path):
                # A firmware-looking directory under a supported namespace is an
                # explicit layout error rather than an invisible empty inventory.
                errors.append(f"fw 目录必须位于 SoC/Board/Vendor package：{path.relative_to(root)}")
                continue
            if _uses_symlink(root, path):
                errors.append(f"fw 目录不得穿过符号链接：{path.relative_to(root)}")
                continue
            all_fw.append(path)
    # Also detect ``misc/fw`` rather than silently ignoring a wrongly placed
    # payload.  Empty unrelated directories are harmless; files are not.
    for path in sorted(p for p in root.rglob("fw") if p.is_dir()):
        if path in all_fw or path.name.startswith(".") or _is_fixture_path(root, path):
            continue
        if _uses_symlink(root, path):
            # A supported symlink was already reported in the first pass; do
            # not follow it again.  An unsupported symlink still needs a
            # direct placement error without reading outside the tree.
            if _valid_fw_dir(root, path):
                continue
            errors.append(f"fw 目录不得穿过符号链接：{path.relative_to(root)}")
            continue
        if any(_walk_files(path)):
            errors.append(f"fw 目录在 SoC/Board/Vendor package 外：{path.relative_to(root)}")
    return all_fw


def _inventory(root: Path, errors: list[str]) -> list[tuple[Path, Path, Path]]:
    """Return (payload, package_root, fw_root) tuples and enforce placement."""
    fw_dirs = _find_fw_dirs(root, errors)
    entries: list[tuple[Path, Path, Path]] = []
    for fw in fw_dirs:
        _reject_symlink_dirs(fw, errors)
        package = _package_root(root, fw)
        for path in _walk_files(fw):
            rel_fw = path.relative_to(fw)
            if path.is_symlink():
                errors.append(f"固件不得为符号链接：{path.relative_to(root)}")
                continue
            if _uses_symlink(root, path):
                errors.append(f"固件路径不得穿过符号链接：{path.relative_to(root)}")
                continue
            # The subsystem is the first directory below fw/; direct payloads
            # would make package provenance ambiguous.
            if len(rel_fw.parts) < 2:
                errors.append(f"固件必须位于 fw/<subsystem>/：{path.relative_to(root)}")
                continue
            entries.append((path, package, fw))
            try:
                with path.open('rb') as stream:
                    magic = stream.read(4)
            except OSError as exc:
                errors.append(f"固件读取失败 {path.relative_to(root)}：{exc}")
                continue
            if magic == b"\x7fELF":
                errors.append(f"固件禁止 ELF 伪装：{path.relative_to(root)}")

    allowed = [item[0] for item in entries]
    # Catch known PIL suffixes outside every accepted fw/ directory, including a
    # file moved to ``soc/foo/not-fw`` or to an unrelated top-level directory.
    for path in _walk_files(root):
        if path in allowed or _is_fixture_path(root, path) or not _firmware_name(path):
            continue
        rel = path.relative_to(root)
        if any(part in SKIP_DIRS for part in rel.parts):
            continue
        errors.append(f"固件必须位于 SoC/Board/Vendor package 的 fw/：{rel}")
    return entries


def _load_package_docs(package: Path, errors: list[str]) -> list[tuple[Path, dict[str, Any]]]:
    docs: list[tuple[Path, dict[str, Any]]] = []
    for path in sorted(package.rglob("*.toml")):
        if path.name == "release.lock.toml":
            continue
        try:
            doc = tomllib.loads(path.read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
            errors.append(f"固件包 TOML 解析失败 {path.relative_to(package)}：{exc}")
            continue
        if isinstance(doc, dict):
            docs.append((path, doc))
    return docs


def _disclosures(
    root: Path, package: Path, docs: list[tuple[Path, dict[str, Any]]], errors: list[str]
) -> list[tuple[str, dict[str, Any]]]:
    found: list[tuple[str, dict[str, Any]]] = []
    for source, doc in docs:
        raw = doc.get("blob")
        if raw is None:
            continue
        rows = raw if isinstance(raw, list) else [raw]
        if not all(isinstance(row, dict) for row in rows):
            errors.append(f"[blob] 必须是表或表数组：{source.relative_to(package)}")
            continue
        for idx, row in enumerate(rows):
            where = f"{source.relative_to(package)} [blob][{idx}]"
            missing = [field for field in BLOB_FIELDS if field not in row]
            if missing:
                errors.append(f"{where} 缺少五字段：{', '.join(missing)}")
                continue
            if any(not isinstance(row[field], str) or not row[field].strip() for field in ("license", "origin", "usage")):
                errors.append(f"{where} license/origin/usage 必须为非空字符串")
            if not isinstance(row["sha256"], str) or not HEX64_RE.fullmatch(row["sha256"]):
                errors.append(f"{where}.sha256 必须为 64 位小写十六进制")
            if not isinstance(row["size"], int) or isinstance(row["size"], bool) or row["size"] <= 0:
                errors.append(f"{where}.size 必须为正整数")
            rel = _safe_rel(row.get("path"))
            if rel is None:
                errors.append(f"{where}.path 必须为包内相对路径")
                continue
            found.append((rel, row))
    return found


def _check_package(
    root: Path,
    package: Path,
    payloads: list[Path],
    errors: list[str],
) -> None:
    docs = _load_package_docs(package, errors)
    disclosures = _disclosures(root, package, docs, errors)
    by_path: dict[str, list[dict[str, Any]]] = {}
    for rel, row in disclosures:
        by_path.setdefault(rel, []).append(row)

    for path in payloads:
        rel_pkg = path.relative_to(package).as_posix()
        rel_repo = path.relative_to(root).as_posix()
        matches = by_path.get(rel_pkg, []) + by_path.get(rel_repo, [])
        if not matches:
            errors.append(f"固件缺少 [blob] 五字段披露：{rel_repo}")
            continue
        if len(matches) != 1:
            errors.append(f"固件存在重复 [blob] 披露：{rel_repo}")
            continue
        row = matches[0]
        actual_sha, actual_size = _sha256_size(path)
        if row.get("sha256") != actual_sha:
            errors.append(f"[blob] sha256 不匹配：{rel_repo}")
        if row.get("size") != actual_size:
            errors.append(f"[blob] size 不匹配：{rel_repo}")

    named: list[Path] = []
    for source, doc in docs:
        value = doc.get("release_lock")
        if value is None:
            continue
        rel = _safe_rel(value)
        if rel is None:
            errors.append(f"release_lock 必须为包内相对路径：{source.relative_to(package)}")
            continue
        named.append(package / rel)
    direct = package / "release.lock.toml"
    if direct.is_file():
        named.append(direct)
    locks = sorted({path.resolve() for path in named})
    if len(locks) > 1:
        errors.append(f"固件包声明了多个 release.lock.toml：{package.relative_to(root)}")
        return
    if not locks:
        return
    lock_path = locks[0]
    if not lock_path.is_file() or not _is_under(lock_path, root):
        errors.append(f"release.lock.toml 不存在或越界：{lock_path}")
        return
    try:
        lock_doc = tomllib.loads(lock_path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
        errors.append(f"release.lock.toml 解析失败 {lock_path.relative_to(root)}：{exc}")
        return
    # Reuse release_lock's full schema and on-disk hash/size checks.  PIL paths
    # are package-relative, so the package is the --root for this lock.
    lock_errors = release_lock.verify_lock(lock_doc, root_dir=package)
    errors.extend(f"{lock_path.relative_to(root)}：{msg}" for msg in lock_errors)

    lock_rows: list[dict[str, Any]] = []
    for key in ("firmware", "blobs"):
        raw = lock_doc.get(key, [])
        if isinstance(raw, list):
            lock_rows.extend(row for row in raw if isinstance(row, dict))
    locked_paths: dict[str, int] = {}
    for row in lock_rows:
        rel = _safe_rel(row.get("path"))
        if rel is not None:
            locked_paths[rel] = locked_paths.get(rel, 0) + 1
    for path in payloads:
        rel = path.relative_to(package).as_posix()
        if locked_paths.get(rel, 0) != 1:
            errors.append(f"固件未逐文件锁定（release.lock.toml）：{path.relative_to(root)}")
    payload_set = {path.relative_to(package).as_posix() for path in payloads}
    for rel, count in locked_paths.items():
        if rel.startswith("fw/") and (count != 1 or rel not in payload_set):
            errors.append(f"release.lock.toml 含未在场或重复固件：{rel}")


def _scan_pairing(payloads: list[Path], errors: list[str], root: Path) -> None:
    by_dir: dict[Path, list[Path]] = {}
    for path in payloads:
        by_dir.setdefault(path.parent, []).append(path)
    for directory, files in by_dir.items():
        names = {path.name for path in files}
        mdts = [path for path in files if path.suffix.lower() == ".mdt"]
        segments: dict[str, list[int]] = {}
        for path in files:
            match = SEGMENT_RE.fullmatch(path.name)
            if match:
                segments.setdefault(match.group("stem"), []).append(int(match.group("num")))
            elif re.search(r"\.b\d+$", path.name, re.IGNORECASE):
                errors.append(f"分段文件必须使用 .bNN：{path.relative_to(root)}")
        for mdt in mdts:
            stem = mdt.stem
            nums = sorted(segments.get(stem, []))
            if not nums:
                errors.append(f".mdt 缺少配对分段：{mdt.relative_to(root)}")
            elif nums != list(range(nums[-1] + 1)):
                errors.append(f".mdt 分段编号不连续：{mdt.relative_to(root)}")
            elif any(f"{stem}.b{num:02d}" not in names for num in nums):
                errors.append(f".mdt 分段大小写/名称不匹配：{mdt.relative_to(root)}")
        for stem, nums in segments.items():
            if not any(mdt.stem == stem for mdt in mdts):
                for num in sorted(nums):
                    errors.append(f"孤儿 .bNN 分段：{(directory / f'{stem}.b{num:02d}').relative_to(root)}")
        # A package must not ship both a segmented and a complete image with the
        # same stem; that ambiguity would make the PIL source non-deterministic.
        mbns = {path.stem for path in files if path.suffix.lower() == ".mbn"}
        both = sorted(mbns & {mdt.stem for mdt in mdts})
        for stem in both:
            errors.append(f"同一子系统同时存在 .mdt 分段与 .mbn：{directory.relative_to(root)}/{stem}")


def _scan_kernel(root: Path, errors: list[str]) -> None:
    for top in ("kernel", "sched", "mm", "arch"):
        directory = root / top
        if not directory.is_dir():
            continue
        for path in _walk_files(directory):
            try:
                text = path.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError):
                continue
            if INCLUDE_FW_RE.search(text):
                errors.append(f"kernel-side include_bytes!/include_str! 引入 fw：{path.relative_to(root)}")
            lines = text.splitlines()
            for index, line in enumerate(lines):
                window = "\n".join(lines[max(0, index - 2) : index + 3])
                labelled = RESERVED_RE.search(window) or (
                    HEX8_RE.search(line) and RESERVED_IDENT_RE.search(line)
                )
                if HEX8_RE.search(window) and labelled:
                    errors.append(f"kernel-side 硬编码 reserved-memory 范围：{path.relative_to(root)}:{index + 1}")
                    break


def audit(root: Path = ROOT) -> tuple[list[str], int]:
    errors: list[str] = []
    entries = _inventory(root, errors)
    by_package: dict[Path, list[Path]] = {}
    for path, package, _fw in entries:
        by_package.setdefault(package, []).append(path)
    for package, payloads in sorted(by_package.items()):
        _check_package(root, package, sorted(payloads), errors)
    _scan_pairing([item[0] for item in entries], errors, root)
    _scan_kernel(root, errors)
    return errors, len(entries)


def _copy_fixture(destination: Path) -> None:
    shutil.copytree(FIXTURE, destination, dirs_exist_ok=True)


def _selftest() -> int:
    if not FIXTURE.is_dir():
        print(f"pil-firmware: self-test fixture missing: {FIXTURE}", file=sys.stderr)
        return 1
    failures: list[str] = []
    passed = 0

    def leg(label: str, condition: bool, detail: str = "") -> None:
        nonlocal passed
        if condition:
            passed += 1
        else:
            failures.append(f"{label}{'：' + detail if detail else ''}")

    with tempfile.TemporaryDirectory(dir=ROOT, prefix=".pil-firmware-") as td:
        base = Path(td)
        positive = base / "positive"
        _copy_fixture(positive)
        errors, count = audit(positive)
        leg("正例 package inventory", not errors and count >= 4, "; ".join(errors))

        def mutation(label: str, mutate, needle: str) -> None:
            case = base / re.sub(r"[^a-z0-9]+", "-", label.lower()).strip("-")
            _copy_fixture(case)
            mutate(case)
            errs, _ = audit(case)
            leg(label, bool(errs) and any(needle in err for err in errs), "; ".join(errs))

        def missing_lock(case: Path) -> None:
            lock = case / "soc/fixture-soc/release.lock.toml"
            doc = tomllib.loads(lock.read_text(encoding="utf-8"))
            doc["firmware"] = doc["firmware"][:-1]
            # The old canonical hash remains intentionally stale; the explicit
            # per-file check must still identify the missing payload.
            lock.write_text(_render_minimal_lock(doc), encoding="utf-8")

        def hash_mismatch(case: Path) -> None:
            lock = case / "soc/fixture-soc/release.lock.toml"
            doc = tomllib.loads(lock.read_text(encoding="utf-8"))
            doc["firmware"][0]["sha256"] = "a" * 64
            doc["firmware"][0]["size"] += 1
            lock.write_text(_render_minimal_lock(doc), encoding="utf-8")

        def blob_missing(case: Path) -> None:
            manifest = case / "soc/fixture-soc/package.toml"
            manifest.write_text(manifest.read_text(encoding="utf-8").replace('usage = "synthetic-adsp"\n', ""), encoding="utf-8")

        def kernel_include(case: Path) -> None:
            source = case / "kernel/src/pil.rs"
            source.parent.mkdir(parents=True)
            source.write_text('static FW: &[u8] = include_bytes!("soc/fixture-soc/fw/adsp/adsp.mdt");\n', encoding="utf-8")

        def no_segments(case: Path) -> None:
            for path in (case / "soc/fixture-soc/fw/adsp").glob("adsp.b??"):
                path.unlink()

        def orphan_segment(case: Path) -> None:
            (case / "soc/fixture-soc/fw/adsp/orphan.b00").write_bytes(b"ORPHAN")

        def outside_fw(case: Path) -> None:
            source = case / "soc/fixture-soc/fw/adsp/adsp.mdt"
            target = case / "soc/fixture-soc/not-fw/adsp.mdt"
            target.parent.mkdir(parents=True)
            source.rename(target)

        def elf_payload(case: Path) -> None:
            (case / "soc/fixture-soc/fw/adsp/adsp.mdt").write_bytes(b"\x7fELF" + b"PIL")

        def symlinked_fw_directory(case: Path) -> None:
            lock_path = case / "soc/fixture-soc/release.lock.toml"
            lock = tomllib.loads(lock_path.read_text(encoding="utf-8"))
            lock["firmware"] = [row for row in lock["firmware"] if row["subsystem"] != "adsp"]
            lock["supply_chain"]["canonical_sha256"] = release_lock.compute_canonical_sha256(lock)
            lock_path.write_text(release_lock.render_lock(lock), encoding="utf-8")
            source = case / "soc/fixture-soc/fw/adsp"
            external = case.parent / "external-adsp-fw"
            external.mkdir()
            for path in source.iterdir():
                shutil.copy2(path, external / path.name)
            shutil.rmtree(source)
            source.symlink_to(external, target_is_directory=True)

        def linked_entry(case: Path, name: str) -> None:
            original = case / name
            saved = case.parent / ('external-' + original.name)
            original.rename(saved)
            original.symlink_to(saved, target_is_directory=True)

        def reserved_range(case: Path) -> None:
            source = case / "kernel/src/reserved.rs"
            source.parent.mkdir(parents=True)
            source.write_text('// reserved-memory carved-out: 0x80000000..0x81000000\n', encoding="utf-8")

        # The mutation labels mirror the acceptance contract one-for-one.
        mutation("fw missing from release.lock.toml", missing_lock, "未逐文件锁定")
        mutation("sha256 or size mismatch vs release.lock.toml", hash_mismatch, "文件哈希篡改/不匹配")
        mutation("[blob] missing one of five fields", blob_missing, "缺少五字段")
        mutation("raw firmware include_bytes! from kernel", kernel_include, "include_bytes!")
        mutation(".mdt without segments", no_segments, ".mdt 缺少配对分段")
        mutation("orphan segment", orphan_segment, "孤儿 .bNN")
        mutation("firmware outside fw package directory", outside_fw, "必须位于 SoC/Board/Vendor package")
        mutation("ELF masquerading as firmware", elf_payload, "ELF 伪装")
        mutation("symlinked fw directory escapes package", symlinked_fw_directory, "符号链接")
        for name in ('soc/fixture-soc/fw', 'soc/fixture-soc', 'soc'):
            mutation("symlink at " + name, lambda case: linked_entry(case, name), "符号链接")
        mutation("reserved-memory hard-coded kernel range", reserved_range, "硬编码 reserved-memory")

    if failures:
        for failure in failures:
            print(f"pil-firmware: self-test FAIL: {failure}", file=sys.stderr)
        return 1
    print(f"pil-firmware: self-test PASS（{passed} legs; synthetic positive + mutations）")
    return 0


def _render_minimal_lock(doc: dict[str, Any]) -> str:
    """Render only the fields needed by the self-test mutation.

    The fixture lock is generated by release_lock.py.  For a mutation we only
    need to remove one row while retaining valid TOML; leaving canonical stale is
    intentional and the explicit inventory/lock comparison catches the missing
    row before that secondary error.
    """
    # Keep comments and unrelated sections out of the mutation helper by using
    # the existing deterministic renderer, which is also the release_lock source.
    return release_lock.render_lock(doc)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true", help="run synthetic positive and negative cases")
    args = parser.parse_args(argv)
    if args.self_test:
        return _selftest()
    errors, count = audit(ROOT)
    if errors:
        for error in errors:
            print(f"pil-firmware: FAIL: {error}", file=sys.stderr)
        return 1
    print(
        "pil-firmware: PASS "
        f"static=host-only inventory={count} "
        "runtime_pil=NOT_PROVEN reserved_memory_runtime=NOT_PROVEN"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
