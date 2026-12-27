#!/usr/bin/env python3
"""Create and verify the machine-readable BerryOS beta release closure.

The release closure binds one exact merged commit, tag version, Actions run and
artifact set.  Raw IMG files are the only platform variants; VMDK/VDI/QCOW2
conversions are deliberately outside this receipt.  The tool is host-only and
does not create tags, publish releases, or contact GitHub.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import tempfile
from pathlib import Path
from typing import Any


SCHEMA = "berry.beta-release.v1"
REPOSITORY = "miuiadmin/BerryOS"
BETA_RE = re.compile(r"0\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)-beta\.[1-9][0-9]*")
CONVERSION_SUFFIXES = {".vmdk", ".vdi", ".qcow2", ".ova", ".ovf"}

# These are the workflow artifact names and their stable internal paths.  The
# first two are the AArch64 desktop/shell pair; the next three are the x86
# shell-preview, headless and desktop raw products.
ARTIFACTS = (
    {
        "key": "arm64-desktop",
        "artifact": "berryos-image",
        "bundle": "bundle-image",
        "image": "berryos.img",
        "arch": "aarch64",
        "form": "desktop",
        "edition": "desktop-arm64",
    },
    {
        "key": "arm64-shell",
        "artifact": "berryos-shell-vm",
        "bundle": "bundle-shell",
        "image": "berryos-shell.img",
        "arch": "aarch64",
        "form": "shell",
        "edition": "core-arm64",
    },
    {
        "key": "x86-shell",
        "artifact": "berryos-x86-shell-preview",
        "bundle": "bundle-x86-shell",
        "image": "berryos-x86_64-shell-preview.img",
        "arch": "x86_64",
        "form": "shell-preview",
        "edition": "core-preview-x86_64",
    },
    {
        "key": "x86-headless",
        "artifact": "berryos-x86-headless",
        "bundle": "bundle-x86-headless",
        "image": "berryos-x86-headless.img",
        "arch": "x86_64",
        "form": "headless",
        "edition": "core-x86_64",
    },
    {
        "key": "x86-desktop",
        "artifact": "berryos-x86-desktop",
        "bundle": "bundle-x86-desktop",
        "image": "berryos-x86-desktop.img",
        "arch": "x86_64",
        "form": "desktop",
        "edition": "desktop-x86_64",
    },
)


def _regular(path: Path) -> Path:
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"not a regular file: {path}")
    return path


def _digest(path: Path) -> str:
    with _regular(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def _version(tag: str) -> str:
    if not isinstance(tag, str) or not re.fullmatch(r"v" + BETA_RE.pattern, tag):
        raise ValueError("expected a v0.x.y-beta.N tag")
    return tag[1:]


def _full_sha(value: Any, field: str) -> str:
    if not isinstance(value, str) or not re.fullmatch(r"[0-9a-f]{40}", value):
        raise ValueError(f"{field} must be a full lowercase commit SHA")
    return value


def _record(path: Path, *, commit: str, tag: str, run_id: str) -> dict[str, Any]:
    record_path = _regular(path)
    try:
        record = json.loads(record_path.read_bytes())
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ValueError(f"invalid build record: {record_path}") from exc
    if not isinstance(record, dict):
        raise ValueError("build record must be an object")
    expected = {
        "schema": 1,
        "commit": commit,
        "version": _version(tag),
        "ref": f"refs/tags/{tag}",
        "event": "push",
        "repository": REPOSITORY,
        "run_id": str(run_id),
    }
    if record != expected:
        raise ValueError(f"build record mismatch: {record_path.name}")
    return record


def _reject_conversions(root: Path) -> None:
    for path in root.rglob("*"):
        if path.is_file() and path.suffix.lower() in CONVERSION_SUFFIXES:
            raise ValueError(f"hypervisor conversion is not a release variant: {path}")


def _mainline(evidence_path: Path, commit: str) -> dict[str, Any]:
    try:
        evidence = json.loads(_regular(evidence_path).read_bytes())
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ValueError(f"invalid mainline evidence: {evidence_path}") from exc
    if not isinstance(evidence, dict) or evidence.get("schema") != "berry.mainline-gate.v1":
        raise ValueError("mainline evidence schema mismatch")
    if evidence.get("commit") != commit:
        raise ValueError("mainline evidence commit mismatch")
    jobs = evidence.get("jobs")
    if not isinstance(jobs, list) or len(jobs) != 4:
        raise ValueError("mainline evidence must contain four successful jobs")
    required = {
        (".github/workflows/public-ci.yml", "ARM64 · build + boot smoke"),
        (".github/workflows/public-ci.yml", "x86_64 · build + boot smoke"),
        (".github/workflows/public-ci.yml", "Dependency policy"),
        (".github/workflows/host-tests.yml", "just test-host (ubuntu-24.04)"),
    }
    observed = set()
    for job in jobs:
        if not isinstance(job, dict):
            raise ValueError("mainline evidence job must be an object")
        pair = (job.get("workflow"), job.get("job"))
        if pair in observed or pair not in required:
            raise ValueError("mainline evidence job set mismatch")
        if not isinstance(job.get("run_id"), int) or job["run_id"] <= 0:
            raise ValueError("mainline evidence run id must be positive")
        if not isinstance(job.get("job_url"), str) or not job["job_url"]:
            raise ValueError("mainline evidence must retain job URLs")
        observed.add(pair)
    if observed != required:
        raise ValueError("mainline evidence is missing a required job")
    return evidence


def build_manifest(
    root: Path,
    *,
    tag: str,
    commit: str,
    run_id: str,
    mainline_evidence: Path | None = None,
    publishable: bool = False,
) -> dict[str, Any]:
    """Verify downloaded workflow artifacts and return a deterministic receipt."""
    version = _version(tag)
    commit = _full_sha(commit, "commit")
    if not isinstance(run_id, str) or not run_id.isdigit() or int(run_id) <= 0:
        raise ValueError("run-id must be a positive decimal string")
    if root.is_symlink() or not root.is_dir():
        raise ValueError(f"artifact root is not a directory: {root}")
    _reject_conversions(root)

    ci = None
    if publishable:
        if mainline_evidence is None:
            raise ValueError("publishable closure requires successful public CI evidence")
        ci = _mainline(mainline_evidence, commit)
    elif mainline_evidence is not None:
        ci = _mainline(mainline_evidence, commit)

    records: list[dict[str, Any]] = []
    images: list[dict[str, Any]] = []
    for spec in ARTIFACTS:
        bundle = root / spec["bundle"]
        if bundle.is_symlink() or not bundle.is_dir():
            raise ValueError(f"missing artifact bundle: {spec['artifact']}")
        image = bundle / spec["image"]
        record = _record(bundle / "build-record.json", commit=commit, tag=tag, run_id=run_id)
        digest = _digest(image)
        records.append({"artifact": spec["artifact"], "record": record})
        images.append(
            {
                "artifact": spec["artifact"],
                "artifact_key": spec["key"],
                "arch": spec["arch"],
                "form": spec["form"],
                "edition": spec["edition"],
                "image": f"{spec['bundle']}/{spec['image']}",
                "size": image.stat().st_size,
                "sha256": digest,
            }
        )

    receipt: dict[str, Any] = {
        "schema": SCHEMA,
        "release": {
            "repository": REPOSITORY,
            "tag": tag,
            "version": version,
            "commit": commit,
            "run_id": run_id,
            "event": "push",
            "ref": f"refs/tags/{tag}",
        },
        "artifact_names": [spec["artifact"] for spec in ARTIFACTS],
        "raw_images": images,
        "build_records": records,
        "public_ci": ci if ci is not None else {"status": "NOT_RUN", "reason": "offline rehearsal"},
        "canonical": {
            "raw_img": True,
            "hypervisor_conversions": "NOT_VARIANT",
            "vmware": "NOT_PROVEN",
            "virtualbox": "NOT_PROVEN",
        },
    }
    return receipt


def write_manifest(path: Path, receipt: dict[str, Any]) -> None:
    if path.exists() or path.is_symlink():
        raise ValueError(f"output already exists: {path}")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(receipt, ensure_ascii=False, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def _fixture(root: Path, *, commit: str, tag: str, run_id: str) -> Path:
    root.mkdir(parents=True, exist_ok=True)
    version = _version(tag)
    record = {
        "schema": 1,
        "commit": commit,
        "version": version,
        "ref": f"refs/tags/{tag}",
        "event": "push",
        "repository": REPOSITORY,
        "run_id": run_id,
    }
    for index, spec in enumerate(ARTIFACTS, start=1):
        bundle = root / spec["bundle"]
        bundle.mkdir()
        (bundle / spec["image"]).write_bytes((f"raw-img-fixture-{index}\n").encode())
        (bundle / "build-record.json").write_text(json.dumps(record, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return root


def _self_test() -> int:
    commit = "a" * 40
    tag = "v0.2.1-beta.17"
    run_id = "42"
    with tempfile.TemporaryDirectory(prefix="berry-beta-release-") as temp:
        root = Path(temp) / "fixture"
        _fixture(root, commit=commit, tag=tag, run_id=run_id)
        receipt = build_manifest(root, tag=tag, commit=commit, run_id=run_id)
        assert receipt["schema"] == SCHEMA
        assert len(receipt["raw_images"]) == 5
        assert receipt["public_ci"]["status"] == "NOT_RUN"
        evidence = {
            "schema": "berry.mainline-gate.v1",
            "commit": commit,
            "jobs": [
                {
                    "workflow": workflow,
                    "job": job,
                    "run_id": index,
                    "job_url": f"https://example.invalid/jobs/{index}",
                }
                for index, (workflow, job) in enumerate(
                    (
                        (".github/workflows/public-ci.yml", "ARM64 · build + boot smoke"),
                        (".github/workflows/public-ci.yml", "x86_64 · build + boot smoke"),
                        (".github/workflows/public-ci.yml", "Dependency policy"),
                        (".github/workflows/host-tests.yml", "just test-host (ubuntu-24.04)"),
                    ),
                    start=1,
                )
            ],
        }
        evidence_path = Path(temp) / "mainline.json"
        evidence_path.write_text(json.dumps(evidence), encoding="utf-8")
        publishable = build_manifest(
            root,
            tag=tag,
            commit=commit,
            run_id=run_id,
            mainline_evidence=evidence_path,
            publishable=True,
        )
        assert publishable["public_ci"]["schema"] == "berry.mainline-gate.v1"

        def fails(label: str, mutate, *, tag_value=tag) -> None:
            mutate()
            try:
                build_manifest(root, tag=tag_value, commit=commit, run_id=run_id)
            except ValueError:
                return
            raise AssertionError(f"negative fixture did not fail: {label}")

        record = root / "bundle-image" / "build-record.json"
        original = record.read_bytes()
        fails("tampered build record", lambda: record.write_text(record.read_text().replace(commit, "b" * 40), encoding="utf-8"))
        record.write_bytes(original)
        fails("wrong tag", lambda: None, tag_value="v0.2.1-beta.18")
        image = root / "bundle-x86-desktop" / "berryos-x86-desktop.img"
        image.rename(root / "bundle-x86-desktop" / "wrong-arch.img")
        try:
            fails("wrong arch artifact", lambda: None)
        finally:
            (root / "bundle-x86-desktop" / "wrong-arch.img").rename(image)
        missing = root / "bundle-x86-shell" / "berryos-x86_64-shell-preview.img"
        saved = missing.read_bytes()
        missing.unlink()
        fails("missing artifact", lambda: None)
        missing.write_bytes(saved)
        conversion = root / "bundle-image" / "unexpected.vmdk"
        conversion.write_bytes(b"conversion")
        fails("hypervisor conversion variant", lambda: None)
        conversion.unlink()

    print("beta_release: self-test ok (tamper/wrong-tag/wrong-arch/missing-artifact/conversion)")
    return 0


def _rehearsal(output: Path | None) -> int:
    commit = "c" * 40
    tag = "v0.2.1-beta.17"
    run_id = "9001"
    with tempfile.TemporaryDirectory(prefix="berry-beta-release-rehearsal-") as temp:
        root = Path(temp) / "fixture"
        _fixture(root, commit=commit, tag=tag, run_id=run_id)
        receipt = build_manifest(root, tag=tag, commit=commit, run_id=run_id)
        if output is None:
            print(json.dumps(receipt, ensure_ascii=False, indent=2, sort_keys=True))
        else:
            write_manifest(output, receipt)
            print(f"beta_release: rehearsal wrote {output}")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--self-test", action="store_true")
    mode.add_argument("--rehearsal", action="store_true")
    mode.add_argument("--verify", action="store_true", help="verify the five workflow artifact bundles")
    parser.add_argument("--root", type=Path, help="directory containing bundle-* artifact directories")
    parser.add_argument("--tag", help="v0.x.y-beta.N release tag")
    parser.add_argument("--commit", help="exact 40-hex merged main commit")
    parser.add_argument("--run-id", help="successful public Actions run id")
    parser.add_argument("--mainline-evidence", type=Path)
    parser.add_argument("--publishable", action="store_true", help="require four successful public mainline jobs")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args(argv)
    try:
        if args.self_test:
            return _self_test()
        if args.rehearsal:
            return _rehearsal(args.output)
        if not all((args.root, args.tag, args.commit, args.run_id)):
            parser.error("--verify requires --root, --tag, --commit and --run-id")
        receipt = build_manifest(
            args.root,
            tag=args.tag,
            commit=args.commit,
            run_id=args.run_id,
            mainline_evidence=args.mainline_evidence,
            publishable=args.publishable,
        )
        if args.output:
            write_manifest(args.output, receipt)
        else:
            print(json.dumps(receipt, ensure_ascii=False, indent=2, sort_keys=True))
        return 0
    except (OSError, ValueError, KeyError, AssertionError) as exc:
        parser.exit(1, f"beta release: {exc}\n")


if __name__ == "__main__":
    raise SystemExit(main())
