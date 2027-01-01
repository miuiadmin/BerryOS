#!/usr/bin/env python3
"""Static & packaging gate for all shipped BerryOS .bap application packages.

Validates every shipped .bap package in the workspace:
1. Cross-checks tools/rootfs-manifest.toml app/*.bap declarations against disk.
2. Runs `mkapp --json --check` (Rust release binary if present, else tools/mkapp.py)
   on every .bap (manifest canonical form, SHA256SUMS digests, ELF64 header/security
   scan, BYI1 icon cross-check, abi_revision >= 1).
3. Verifies userbins/app/*.bap parity with user/userbins/app/*.bap when both exist.

Examples:
    python3 -B tools/check-bap-all.py --self-test
    python3 -B tools/check-bap-all.py
    python3 -B tools/check-bap-all.py --json
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "tools"
SCHEMA = "berry.bap-check.v1"

RE_MANIFEST_BAP = re.compile(r'"app/([A-Z0-9]+)\.bap"\s*=\s*"([^"]+)"')


def inspect_bap_manifest(bap_path: Path) -> dict | None:
    """Read manifest.toml directly from the .bap cpio archive for independent metadata checks."""
    if str(TOOLS) not in sys.path:
        sys.path.insert(0, str(TOOLS))
    from mkapp import _cpio_entries_typed

    try:
        entries = _cpio_entries_typed(bap_path.read_bytes())
    except Exception:
        return None
    for name, _mode, data in entries:
        if name == b"manifest.toml":
            try:
                return tomllib.loads(data.decode("utf-8"))
            except Exception:
                return None
    return None


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def find_mkapp_cmd() -> tuple[list[str], str]:
    """Locate Rust release mkapp binary if built, else fall back to tools/mkapp.py."""
    try:
        host = subprocess.check_output(
            ["rustc", "--print", "host-tuple"], cwd=ROOT, text=True, stderr=subprocess.DEVNULL
        ).strip()
        cand = TOOLS / "mkapp" / "cargo-target" / host / "release" / "mkapp"
        if cand.is_file():
            return [str(cand)], f"rust-mkapp ({host})"
    except (OSError, subprocess.CalledProcessError):
        pass
    return [sys.executable, "-B", str(TOOLS / "mkapp.py")], "python-mkapp"


def check_one_bap(mkapp_cmd: list[str], bap_path: Path) -> dict:
    """Run `mkapp --json --check <bap>` and return structured result."""
    proc = subprocess.run(
        [*mkapp_cmd, "--json", "--check", str(bap_path)],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    raw = (proc.stdout or "").strip()
    envelope = None
    if raw:
        try:
            envelope = json.loads(raw.splitlines()[-1])
        except json.JSONDecodeError:
            envelope = None

    ok = proc.returncode == 0 and isinstance(envelope, dict) and envelope.get("ok") is True
    result = envelope.get("result") if isinstance(envelope, dict) else None
    error = envelope.get("error") if isinstance(envelope, dict) else None
    manifest_meta: dict | None = None

    if ok and isinstance(result, dict):
        if result.get("digests") not in ("ok", "legacy"):
            ok = False
            error = {
                "code": "bap.digests.bad",
                "message": f"unexpected digests status: {result.get('digests')!r}",
            }
        else:
            parsed = inspect_bap_manifest(bap_path)
            if not isinstance(parsed, dict) or not isinstance(parsed.get("app"), dict):
                ok = False
                error = {
                    "code": "bap.manifest.unreadable",
                    "message": "failed to parse manifest.toml from .bap container",
                }
            else:
                app_sec = parsed["app"]
                compat_sec = parsed.get("compat") if isinstance(parsed.get("compat"), dict) else {}
                app_id = app_sec.get("id")
                abi_rev = compat_sec.get("abi_revision", 0)
                manifest_meta = {
                    "id": app_id,
                    "version": app_sec.get("version"),
                    "entry": app_sec.get("entry"),
                    "abi_revision": abi_rev,
                    "capabilities": parsed.get("capabilities", {}),
                }
                if app_id != bap_path.stem:
                    ok = False
                    error = {
                        "code": "bap.id.mismatch",
                        "message": f"filename stem {bap_path.stem!r} != manifest id {app_id!r}",
                    }
                elif not isinstance(abi_rev, int) or abi_rev < 1:
                    ok = False
                    error = {
                        "code": "bap.abi_revision.missing",
                        "message": f"abi_revision must be >= 1, got {abi_rev!r}",
                    }

    return {
        "file": str(bap_path),
        "name": bap_path.name,
        "bytes": bap_path.stat().st_size if bap_path.is_file() else 0,
        "sha256": sha256_file(bap_path) if bap_path.is_file() else None,
        "ok": ok,
        "returncode": proc.returncode,
        "result": result,
        "manifest": manifest_meta,
        "error": error or ({"message": (proc.stderr or raw).strip()[:300]} if not ok else None),
    }


def parse_rootfs_manifest_baps(manifest_path: Path) -> dict[str, Path]:
    """Extract all app/<ID>.bap entries declared in tools/rootfs-manifest.toml."""
    out: dict[str, Path] = {}
    text = manifest_path.read_text(encoding="utf-8")
    for app_id, rel in RE_MANIFEST_BAP.findall(text):
        out[app_id] = (ROOT / "user" / rel).resolve()
    return out


def inspect_rootfs_baps(rootfs_path: Path) -> dict[str, str]:
    """Return {filename: sha256} for every app/*.bap member inside rootfs.cpio."""
    if str(TOOLS) not in sys.path:
        sys.path.insert(0, str(TOOLS))
    from mkapp import _cpio_entries_typed

    out: dict[str, str] = {}
    for name, _mode, data in _cpio_entries_typed(rootfs_path.read_bytes()):
        if name.startswith(b"app/") and name.endswith(b".bap"):
            fname = name.decode("utf-8", "replace").split("/", 1)[1]
            out[fname] = hashlib.sha256(data).hexdigest()
    return out


def run_gate(
    *,
    bap_dir: Path,
    rootfs_path: Path | None = None,
    mirror_dir: Path | None = None,
    manifest_path: Path | None = None,
) -> dict:
    mkapp_cmd, mkapp_kind = find_mkapp_cmd()
    errors: list[str] = []
    entries: list[dict] = []

    if not bap_dir.is_dir():
        return {
            "schema": SCHEMA,
            "ok": False,
            "mkapp": mkapp_kind,
            "checked": 0,
            "failed": 0,
            "errors": [f"bap directory absent: {bap_dir} (run `just build-user` first)"],
            "packages": [],
        }

    # 1. Manifest completeness check.
    expected_from_manifest: dict[str, Path] = {}
    if manifest_path is not None and manifest_path.is_file():
        expected_from_manifest = parse_rootfs_manifest_baps(manifest_path)
        for app_id, expected_path in sorted(expected_from_manifest.items()):
            if not expected_path.is_file():
                errors.append(f"manifest requires app/{app_id}.bap at {expected_path}, but file is missing")

    # 2. Check every .bap file in bap_dir.
    baps = sorted(bap_dir.glob("*.bap"))
    if not baps:
        errors.append(f"no .bap packages found in {bap_dir}")

    for bap in baps:
        rec = check_one_bap(mkapp_cmd, bap)
        entries.append(rec)
        if not rec["ok"]:
            err_msg = (rec.get("error") or {}).get("message") or f"rc={rec['returncode']}"
            errors.append(f"{bap.name}: {err_msg}")

    primary_map = {e["name"]: e["sha256"] for e in entries if e["sha256"]}

    # 3. Rootfs cpio parity check: ensure rootfs.cpio ships the exact built .bap bytes.
    rootfs_mismatches: list[dict] = []
    if rootfs_path is not None and rootfs_path.is_file():
        in_rootfs = inspect_rootfs_baps(rootfs_path)
        for fname, r_sha in sorted(in_rootfs.items()):
            if fname in primary_map and r_sha != primary_map[fname]:
                rootfs_mismatches.append(
                    {"name": fname, "disk_sha256": primary_map[fname], "rootfs_sha256": r_sha}
                )
                errors.append(
                    f"rootfs drift: {rootfs_path.name} app/{fname} differs from {bap_dir / fname}"
                )

    # 4. Optional mirror parity check.
    parity_mismatches: list[dict] = []
    if mirror_dir is not None and mirror_dir.is_dir():
        for mirror_bap in sorted(mirror_dir.glob("*.bap")):
            if mirror_bap.name in primary_map:
                m_sha = sha256_file(mirror_bap)
                if m_sha != primary_map[mirror_bap.name]:
                    parity_mismatches.append(
                        {
                            "name": mirror_bap.name,
                            "primary_sha256": primary_map[mirror_bap.name],
                            "mirror_sha256": m_sha,
                        }
                    )
                    errors.append(
                        f"parity drift: {mirror_dir / mirror_bap.name} differs from {bap_dir / mirror_bap.name}"
                    )

    failed = sum(1 for e in entries if not e["ok"])
    return {
        "schema": SCHEMA,
        "ok": len(errors) == 0 and failed == 0,
        "mkapp": mkapp_kind,
        "bap_dir": str(bap_dir),
        "manifest_baps": sorted(expected_from_manifest.keys()),
        "checked": len(entries),
        "failed": failed,
        "rootfs_mismatches": rootfs_mismatches,
        "parity_mismatches": parity_mismatches,
        "errors": errors,
        "packages": entries,
    }


def run_self_test() -> int:
    """Self-test: verifies valid package passes, and truncated/tampered/parity-drifted packages fail."""
    mkapp_cmd, _ = find_mkapp_cmd()
    with tempfile.TemporaryDirectory(prefix="berry-bap-check-selftest.") as td:
        tmp = Path(td)
        # Build a tiny valid synthetic .bap using mkapp.py helpers (minimal ELF header).
        stage = tmp / "stage"
        (stage / "bin").mkdir(parents=True)
        (stage / "manifest.toml").write_text(
            '[app]\n'
            'id = "SELFTEST"\n'
            'version = "0.1.0"\n'
            'entry = "bin/selftest"\n'
            'type = "app"\n'
            'intent = "utility"\n'
            '\n'
            '[capabilities]\n'
            'console = true\n',
            encoding="utf-8",
        )
        # Minimal 64-byte AArch64 ET_EXEC ELF64 stub accepted by mkapp header check.
        # Use Python mkapp.py --selftest style ELF or build a minimal valid ELF64 if needed.
        if str(TOOLS) not in sys.path:
            sys.path.insert(0, str(TOOLS))
        import struct

        # Valid AArch64 little-endian ELF64 with one PT_LOAD segment (non-WX, RO/RX).
        ehdr = bytearray(64)
        ehdr[0:4] = b"\x7fELF"
        ehdr[4] = 2  # ELFCLASS64
        ehdr[5] = 1  # ELFDATA2LSB
        ehdr[6] = 1  # EV_CURRENT
        struct.pack_into("<HHIQQQIHHHHHH", ehdr, 16, 2, 183, 1, 0x400000, 64, 0, 0, 64, 56, 1, 64, 0, 0)
        phdr = struct.pack("<IIQQQQQQ", 1, 5, 0, 0x400000, 0x400000, 128, 128, 0x1000)
        elf = bytes(ehdr) + phdr + b"\x00" * 8
        (stage / "bin" / "selftest").write_bytes(elf)

        good_dir = tmp / "good"
        good_dir.mkdir()
        good_bap = good_dir / "SELFTEST.bap"
        pack = subprocess.run(
            [sys.executable, "-B", str(TOOLS / "mkapp.py"), str(good_bap), str(stage)],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        assert pack.returncode == 0, f"failed to build selftest .bap: {pack.stderr or pack.stdout}"

        # 1. Good package must pass.
        res_ok = run_gate(bap_dir=good_dir, mirror_dir=None, manifest_path=None)
        assert res_ok["ok"] is True and res_ok["checked"] == 1, f"good bap failed: {res_ok}"

        # 2. Truncated package must fail.
        bad_dir = tmp / "bad_trunc"
        bad_dir.mkdir()
        raw = good_bap.read_bytes()
        (bad_dir / "SELFTEST.bap").write_bytes(raw[: len(raw) // 2])
        res_trunc = run_gate(bap_dir=bad_dir, mirror_dir=None, manifest_path=None)
        assert res_trunc["ok"] is False and res_trunc["failed"] == 1, f"truncated bap missed: {res_trunc}"

        # 3. 1-byte payload tamper must fail SHA256SUMS check.
        tamper_dir = tmp / "bad_tamper"
        tamper_dir.mkdir()
        tam = bytearray(raw)
        idx = tam.find(b"\x7fELF")
        assert idx > 0
        tam[idx + 60] ^= 0xFF
        (tamper_dir / "SELFTEST.bap").write_bytes(bytes(tam))
        res_tamper = run_gate(bap_dir=tamper_dir, mirror_dir=None, manifest_path=None)
        assert res_tamper["ok"] is False and res_tamper["failed"] == 1, f"tampered bap missed: {res_tamper}"

        # 4. Mirror parity drift must fail.
        mirror_dir = tmp / "mirror"
        mirror_dir.mkdir()
        (mirror_dir / "SELFTEST.bap").write_bytes(raw + b"\x00")
        res_parity = run_gate(bap_dir=good_dir, mirror_dir=mirror_dir, manifest_path=None)
        assert res_parity["ok"] is False and len(res_parity["parity_mismatches"]) == 1

        # 5. Filename/ID mismatch must fail.
        wrong_name_dir = tmp / "wrong_name"
        wrong_name_dir.mkdir()
        (wrong_name_dir / "OTHER.bap").write_bytes(raw)
        res_name = run_gate(bap_dir=wrong_name_dir, mirror_dir=None, manifest_path=None)
        assert res_name["ok"] is False and res_name["failed"] == 1

        # Verify direct check_one_bap works with whatever mkapp_cmd resolved.
        direct = check_one_bap(mkapp_cmd, good_bap)
        assert direct["ok"] is True

    print("check-bap-all self-test: PASS (5/5 checks)")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Validate all shipped BerryOS .bap packages")
    ap.add_argument("--self-test", action="store_true", help="Run zero-QEMU self-test and exit")
    ap.add_argument("--bap-dir", type=Path, default=ROOT / "user/userbins/app", help="Primary .bap directory")
    ap.add_argument("--rootfs", type=Path, default=ROOT / "rootfs.cpio", help="rootfs.cpio to cross-check app/*.bap parity")
    ap.add_argument("--no-rootfs", action="store_true", help="Skip rootfs.cpio parity check")
    ap.add_argument("--mirror-dir", type=Path, default=None, help="Optional mirror .bap directory for parity check")
    ap.add_argument("--manifest", type=Path, default=TOOLS / "rootfs-manifest.toml", help="Rootfs manifest to cross-check")
    ap.add_argument("--no-manifest", action="store_true", help="Skip rootfs-manifest.toml cross-check")
    ap.add_argument("--json", action="store_true", help="Emit JSON receipt")
    args = ap.parse_args(argv)

    if args.self_test:
        return run_self_test()

    report = run_gate(
        bap_dir=args.bap_dir.resolve(),
        rootfs_path=None if args.no_rootfs else args.rootfs.resolve(),
        mirror_dir=args.mirror_dir.resolve() if args.mirror_dir else None,
        manifest_path=None if args.no_manifest else args.manifest.resolve(),
    )

    if args.json:
        print(json.dumps(report, indent=2, ensure_ascii=False))
    else:
        print(f"==> check-bap-all ({report['mkapp']}): checked={report['checked']} failed={report['failed']}")
        for pkg in report["packages"]:
            mark = "OK  " if pkg["ok"] else "FAIL"
            abi = (pkg.get("manifest") or {}).get("abi_revision", "?")
            ver = (pkg.get("manifest") or {}).get("version", "?")
            print(f"  {mark} {pkg['name']:<16} {pkg['bytes']:>8}B  v={ver:<6} abi={abi}  sha256={str(pkg['sha256'])[:12]}")
        for err in report["errors"]:
            print(f"  ERR  {err}", file=sys.stderr)

    return 0 if report["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
