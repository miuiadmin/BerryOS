"""Package corpus generator for BerryOS .bap E2E testing (Phase 2).

Provides three real package corpora:
1. Fault / malicious package matrix (7 distinct failure classes):
   - truncated_bap          : archive truncated mid-stream
   - corrupt_digest         : 1-byte ELF flip breaking SHA256SUMS
   - bad_manifest           : non-canonical / malformed manifest.toml inside valid cpio
   - bad_elf_magic          : non-ELF payload inside bin/*
   - missing_manifest       : valid cpio missing manifest.toml
   - escalated_fs_grant     : valid repacked MMS requesting unauthorized fs = ["rootfs"]
   - swapped_privileged_elf : valid repacked TERMINAL with swapped binary under original ID
   (Plus tampered_sig envelope generated during signed admission test.)
2. Fresh SDK third-party app builder (`build_fresh_sdk_bap`):
   Scaffolds, compiles (aarch64-unknown-linux-musl), packs, and verifies a brand-new .bap.
3. Historical frozen .bap compatibility ledger (`freeze_bap`, `load_frozen_corpus`):
   Captures real built .bap binaries + SHA256 + abi_revision + git revision into a
   frozen directory so future OS changes always test backward compatibility against
   yesterday's compiled packages.
"""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import time
import tomllib

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "tools"
USER = ROOT / "user"
TARGET_MUSL = "aarch64-unknown-linux-musl"
CORPUS_SCHEMA = "berry.bap-frozen-corpus.v1"

if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def find_host_binary(tool_subdir: str, bin_name: str) -> Path | None:
    try:
        host = subprocess.check_output(
            ["rustc", "--print", "host-tuple"], cwd=ROOT, text=True, stderr=subprocess.DEVNULL
        ).strip()
        cand = TOOLS / tool_subdir / "cargo-target" / host / "release" / bin_name
        if cand.is_file():
            return cand
    except (OSError, subprocess.CalledProcessError):
        pass
    return None


def make_minimal_valid_elf64() -> bytes:
    """Create a minimal valid AArch64 ET_EXEC ELF64 stub accepted by mkapp header checks."""
    ehdr = bytearray(64)
    ehdr[0:4] = b"\x7fELF"
    ehdr[4] = 2  # ELFCLASS64
    ehdr[5] = 1  # ELFDATA2LSB
    ehdr[6] = 1  # EV_CURRENT
    struct.pack_into("<HHIQQQIHHHHHH", ehdr, 16, 2, 183, 1, 0x400000, 64, 0, 0, 64, 56, 1, 64, 0, 0)
    phdr = struct.pack("<IIQQQQQQ", 1, 5, 0, 0x400000, 0x400000, 128, 128, 0x1000)
    return bytes(ehdr) + phdr + b"\x00" * 8


def build_synthetic_valid_bap(out_path: Path, app_id: str = "FAULTBASE") -> Path:
    """Pack a minimal valid .bap into out_path for zero-build fault mutation."""
    stage = out_path.parent / f"_stage_{app_id.lower()}"
    if stage.exists():
        shutil.rmtree(stage)
    (stage / "bin").mkdir(parents=True)
    slug = app_id.lower()
    (stage / "manifest.toml").write_text(
        "[app]\n"
        f'id = "{app_id}"\n'
        'version = "0.1.0"\n'
        f'entry = "bin/{slug}"\n'
        'type = "app"\n'
        'intent = "utility"\n'
        "\n"
        "[capabilities]\n"
        "console = true\n",
        encoding="utf-8",
    )
    (stage / "bin" / slug).write_bytes(make_minimal_valid_elf64())
    subprocess.run(
        [sys.executable, "-B", str(TOOLS / "mkapp.py"), str(out_path), str(stage)],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    )
    return out_path


def _pack_raw_cpio(out_path: Path, entries: list[tuple[str, bytes]]) -> Path:
    """Write a raw cpio(newc) archive bypassing mkapp safety gates (to test bad-container resilience)."""
    from mkcpio import build_archive

    archive = build_archive([(k.encode("utf-8"), v) for k, v in sorted(entries, key=lambda kv: kv[0])])
    out_path.write_bytes(archive)
    return out_path


def generate_static_fault_matrix(work_dir: Path, base_bap: Path | None = None) -> dict[str, Path]:
    """Generate 5 static-detectable corrupt/malformed .bap packages."""
    fault_dir = work_dir / "faults-static"
    fault_dir.mkdir(parents=True, exist_ok=True)
    if base_bap is None or not base_bap.is_file():
        base_bap = build_synthetic_valid_bap(fault_dir / "FAULTBASE.bap", "FAULTBASE")
    raw = base_bap.read_bytes()
    app_id = base_bap.stem
    slug = app_id.lower()

    faults: dict[str, Path] = {}

    # 1. Truncated archive mid-stream.
    p_trunc = fault_dir / f"{app_id}.truncated.bap"
    p_trunc.write_bytes(raw[: max(32, len(raw) // 2)])
    faults["truncated_bap"] = p_trunc

    # 2. 1-byte ELF payload flip breaking SHA256SUMS digest.
    tam = bytearray(raw)
    elf_idx = tam.find(b"\x7fELF")
    if elf_idx < 0:
        raise RuntimeError(f"base_bap missing ELF header: {base_bap}")
    tam[elf_idx + 60] ^= 0xFF
    p_digest = fault_dir / f"{app_id}.corrupt_digest.bap"
    p_digest.write_bytes(bytes(tam))
    faults["corrupt_digest"] = p_digest

    # 3. Malformed / non-canonical manifest.toml inside valid cpio.
    p_manifest = _pack_raw_cpio(
        fault_dir / f"{app_id}.bad_manifest.bap",
        [
            ("manifest.toml", b"[app]\nid = 'NOT_CANONICAL' # comment forbidden in subset\n"),
            (f"bin/{slug}", make_minimal_valid_elf64()),
        ],
    )
    faults["bad_manifest"] = p_manifest

    # 4. Non-ELF payload under bin/*.
    valid_manifest = (
        f'[app]\nid = "{app_id}"\nversion = "0.1.0"\nentry = "bin/{slug}"\n'
        'type = "app"\nintent = "utility"\n\n[capabilities]\nconsole = true\n'
    ).encode("utf-8")
    p_badelf = _pack_raw_cpio(
        fault_dir / f"{app_id}.bad_elf_magic.bap",
        [
            ("manifest.toml", valid_manifest),
            (f"bin/{slug}", b"NOT_AN_ELF_BINARY_AT_ALL" * 8),
        ],
    )
    faults["bad_elf_magic"] = p_badelf

    # 5. Valid cpio completely missing manifest.toml.
    p_noman = _pack_raw_cpio(
        fault_dir / f"{app_id}.missing_manifest.bap",
        [(f"bin/{slug}", make_minimal_valid_elf64())],
    )
    faults["missing_manifest"] = p_noman

    return faults


def generate_runtime_admission_faults(work_dir: Path) -> dict[str, tuple[str, Path, bytes]]:
    """Generate real runtime admission fault packages against built user/userbins/app-stage.

    Returns {fault_name: (slot_app_id, bap_path, expected_denial_reason_bytes)}.
    """
    stage_root = USER / "userbins" / "app-stage"
    mkapp = find_host_binary("mkapp", "mkapp")
    mkapp_cmd = [str(mkapp)] if mkapp else [sys.executable, "-B", str(TOOLS / "mkapp.py")]
    out_dir = work_dir / "faults-runtime"
    out_dir.mkdir(parents=True, exist_ok=True)
    result: dict[str, tuple[str, Path, bytes]] = {}

    # 6. Escalated fs grant: repack MMS with unauthorized fs = ["rootfs"].
    mms_stage = stage_root / "MMS"
    if mms_stage.is_dir():
        dst = out_dir / "stage-MMS"
        shutil.copytree(mms_stage, dst)
        man = dst / "manifest.toml"
        txt = man.read_text(encoding="utf-8")
        anchor = "[capabilities]\nconsole = false\n"
        if txt.count(anchor) == 1 and "fs =" not in txt:
            man.write_text(txt.replace(anchor, anchor + 'fs = ["rootfs"]\n'), encoding="utf-8")
            out_bap = out_dir / "MMS.bap"
            subprocess.run([*mkapp_cmd, str(out_bap), str(dst)], cwd=USER, check=True, capture_output=True)
            result["escalated_fs_grant"] = ("MMS", out_bap, b"fs")

    # 7. Swapped privileged ELF: keep TERMINAL manifest/ID intact, swap ELF with messages.
    term_stage = stage_root / "TERMINAL"
    if term_stage.is_dir() and (mms_stage / "bin" / "messages").is_file():
        dst = out_dir / "stage-TERMINAL"
        shutil.copytree(term_stage, dst)
        shutil.copyfile(mms_stage / "bin" / "messages", dst / "bin" / "berry-term")
        out_bap = out_dir / "TERMINAL.bap"
        subprocess.run([*mkapp_cmd, str(out_bap), str(dst)], cwd=USER, check=True, capture_output=True)
        result["swapped_privileged_elf"] = ("TERMINAL", out_bap, b"content")

    return result


def build_fresh_sdk_bap(work_dir: Path, slug: str = "e2esdkapp") -> tuple[str, Path, dict]:
    """Scaffold, compile (aarch64-unknown-linux-musl), pack, and verify a fresh SDK third-party .bap."""
    mkapp = find_host_binary("mkapp", "mkapp")
    mkapp_cmd = [str(mkapp)] if mkapp else [sys.executable, "-B", str(TOOLS / "mkapp.py")]

    # Place app dir two levels below user/ (matching BerryOS SDK workspace relative path expectations).
    app_dir = Path(work_dir)
    identity = slug.upper()

    def invoke(op: str, *args: str | Path) -> dict:
        cmd = [*mkapp_cmd, "--json"] + ([] if op == "build" else [f"--{op}"])
        raw = subprocess.check_output([*cmd, *(str(a) for a in args)], cwd=ROOT, text=True)
        data = json.loads(raw.strip().splitlines()[-1])
        if not (data.get("tool") == "mkapp" and data.get("op") == op and data.get("ok") is True):
            raise RuntimeError(f"mkapp {op} failed: {data}")
        return data["result"]

    new_res = invoke("new", app_dir, "--id", identity)
    env = dict(
        os.environ,
        CARGO_TARGET_DIR=str(app_dir / "target"),
        RUSTFLAGS="",
        CARGO_ENCODED_RUSTFLAGS="\x1f".join(
            [
                "-C",
                f"linker={TOOLS / 'berry-ld'}",
                "-C",
                "linker-flavor=ld.lld",
                "-C",
                "link-arg=-zmax-page-size=4096",
            ]
        ),
    )
    subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=app_dir, env=env, check=True)
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--offline", "--target", TARGET_MUSL],
        cwd=app_dir,
        env=env,
        check=True,
    )
    stage = app_dir / "stage"
    (stage / "bin").mkdir(parents=True)
    shutil.copyfile(app_dir / "manifest.toml", stage / "manifest.toml")
    elf_bin = stage / "bin" / slug
    shutil.copyfile(app_dir / "target" / TARGET_MUSL / "release" / slug, elf_bin)
    bap_path = app_dir / f"{identity}.bap"
    built = invoke("build", bap_path, stage)
    checked = invoke("check", bap_path)
    meta = {
        "id": identity,
        "slug": slug,
        "files": sorted(new_res.get("files", [])),
        "bytes": built["bytes"],
        "sha256": sha256_file(bap_path),
        "elf_sha256": sha256_file(elf_bin),
        "digests": checked["digests"],
    }
    return identity, bap_path, meta


def freeze_bap(src_bap: Path, frozen_dir: Path, *, label: str | None = None) -> dict:
    """Freeze a real compiled .bap into frozen_dir with a verifiable corpus.json ledger."""
    from mkapp import _cpio_entries_typed

    if not src_bap.is_file():
        raise FileNotFoundError(f"source .bap missing: {src_bap}")
    frozen_dir.mkdir(parents=True, exist_ok=True)
    manifest = None
    for name, _mode, data in _cpio_entries_typed(src_bap.read_bytes()):
        if name == b"manifest.toml":
            manifest = tomllib.loads(data.decode("utf-8"))
            break
    if not isinstance(manifest, dict) or "app" not in manifest:
        raise ValueError(f"cannot read manifest.toml inside {src_bap}")

    try:
        git_rev = subprocess.check_output(
            ["git", "rev-parse", "--short=12", "HEAD"], cwd=ROOT, text=True, stderr=subprocess.DEVNULL
        ).strip()
    except (OSError, subprocess.CalledProcessError):
        git_rev = "unknown"

    tag = label or git_rev
    dst_name = f"{src_bap.stem}@{tag}.bap"
    dst_path = frozen_dir / dst_name
    shutil.copy2(src_bap, dst_path)

    ledger_path = frozen_dir / "corpus.json"
    if ledger_path.is_file():
        ledger = json.loads(ledger_path.read_text(encoding="utf-8"))
    else:
        ledger = {"schema": CORPUS_SCHEMA, "entries": []}

    entry = {
        "filename": dst_name,
        "id": manifest["app"]["id"],
        "version": manifest["app"].get("version", "0.0.0"),
        "abi_revision": (manifest.get("compat") or {}).get("abi_revision", 0),
        "sha256": sha256_file(dst_path),
        "bytes": dst_path.stat().st_size,
        "frozen_from_git": git_rev,
        "frozen_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    }
    ledger["entries"] = [e for e in ledger["entries"] if e.get("filename") != dst_name]
    ledger["entries"].append(entry)
    ledger_path.write_text(json.dumps(ledger, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    return entry


def load_frozen_corpus(frozen_dir: Path) -> list[dict]:
    """Load and SHA256-verify all frozen historical .bap packages from frozen_dir."""
    ledger_path = frozen_dir / "corpus.json"
    if not ledger_path.is_file():
        return []
    ledger = json.loads(ledger_path.read_text(encoding="utf-8"))
    if ledger.get("schema") != CORPUS_SCHEMA:
        raise ValueError(f"unsupported frozen corpus schema: {ledger.get('schema')!r}")
    out: list[dict] = []
    for entry in ledger.get("entries", []):
        p = frozen_dir / entry["filename"]
        if not p.is_file():
            raise FileNotFoundError(f"frozen .bap missing: {p}")
        got = sha256_file(p)
        if got != entry["sha256"]:
            raise ValueError(f"frozen .bap digest drift for {p}: {got} != {entry['sha256']}")
        item = dict(entry)
        item["path"] = p
        out.append(item)
    return out
