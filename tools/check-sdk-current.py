#!/usr/bin/env python3
"""Berry SDK component version parity gate (berry.sdk-current.v1)."""
from __future__ import annotations
import argparse, json, re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = ROOT / "user/berry-manifest/src/lib.rs"
PY_MKAPP = ROOT / "tools/mkapp.py"
RS_MKAPP = ROOT / "tools/mkapp/src/lib.rs"
SEMVER = re.compile(r"^(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,2})\.(0|[1-9][0-9]{0,2})$")

class VersionGateError(ValueError):
    pass

def _one(pattern: str, text: str, label: str) -> str:
    hits = re.findall(pattern, text, re.MULTILINE)
    if len(hits) != 1:
        raise VersionGateError(f"{label}: expected one declaration, got {len(hits)}")
    return hits[0]

def parse_manifest(text: str) -> tuple[tuple[int,int,int], int]:
    s = _one(r'^pub const SDK_CURRENT_STR: &str = "([^"]+)";', text, "manifest SDK_CURRENT_STR")
    t = _one(r'^pub const SDK_CURRENT: SdkVer = SdkVer \{ major: (\d+), minor: (\d+), patch: (\d+) \};', text, "manifest SDK_CURRENT")
    a = _one(r'^pub const ABI_REVISION_V1: u16 = (\d+);', text, "manifest ABI_REVISION_V1")
    if not SEMVER.fullmatch(s):
        raise VersionGateError(f"manifest SDK_CURRENT_STR is not canonical SemVer: {s!r}")
    st = tuple(map(int, s.split('.')))
    tv = tuple(map(int, t))
    if st != tv:
        raise VersionGateError(f"manifest string/tuple mismatch: {s} != {tv}")
    return tv, int(a)

def parse_python(text: str) -> tuple[tuple[int,int,int], int]:
    t = _one(r'^SDK_CURRENT\s*=\s*\((\d+)\s*,\s*(\d+)\s*,\s*(\d+)\)\s*$', text, "Python SDK_CURRENT")
    s = _one(r'^SDK_CURRENT_STR\s*=\s*"([^"]+)"\s*$', text, "Python SDK_CURRENT_STR")
    a = _one(r'^ABI_REVISION_V1\s*=\s*(\d+)\s*(?:#.*)?$', text, "Python ABI_REVISION_V1")
    if not SEMVER.fullmatch(s):
        raise VersionGateError(f"Python SDK_CURRENT_STR is not canonical SemVer: {s!r}")
    tv = tuple(map(int, t)); st = tuple(map(int, s.split('.')))
    if tv != st:
        raise VersionGateError(f"Python string/tuple mismatch: {s} != {tv}")
    return tv, int(a)

def parse_rust(text: str) -> tuple[tuple[int,int,int], int]:
    t = _one(r'^pub const SDK_CURRENT:\s*\(u32, u32, u32\)\s*=\s*\((\d+)\s*,\s*(\d+)\s*,\s*(\d+)\);', text, "Rust SDK_CURRENT")
    a = _one(r'^pub const ABI_REVISION_V1:\s*u32\s*=\s*(\d+);', text, "Rust ABI_REVISION_V1")
    return tuple(map(int, t)), int(a)

def check_texts(manifest: str, py: str, rust: str) -> dict:
    source, abi = parse_manifest(manifest)
    pver, pabi = parse_python(py)
    rver, rabi = parse_rust(rust)
    mirrors = {"tools/mkapp.py": {"sdk_current": pver, "abi_revision": pabi},
               "tools/mkapp/src/lib.rs": {"sdk_current": rver, "abi_revision": rabi}}
    for name, (ver, rev) in (("tools/mkapp.py", (pver,pabi)), ("tools/mkapp/src/lib.rs", (rver,rabi))):
        if ver != source or rev != abi:
            raise VersionGateError(f"{name} drift: source={source}/{abi}, mirror={ver}/{rev}")
    return {"schema":"berry.sdk-current.v1", "source":"berry-manifest",
            "sdk_current":"%d.%d.%d" % source, "abi_revision":abi,
            "mirrors":mirrors, "match":True}

def check() -> dict:
    return check_texts(MANIFEST.read_text(), PY_MKAPP.read_text(), RS_MKAPP.read_text())

def self_test() -> int:
    m, p, r = MANIFEST.read_text(), PY_MKAPP.read_text(), RS_MKAPP.read_text()
    muts = [
      # Each mutation records the slot it edits (0=manifest, 1=python, 2=rust) so it
      # is fed back into that same slot. Previously every mutated text was passed as
      # the python argument, so the manifest/rust legs were "rejected" only because
      # parse_python cannot parse them — the manifest/rust drift gates were never
      # actually exercised.
      ("manifest-sdk", 0, m.replace("major: 0, minor: 1, patch: 0", "major: 0, minor: 2, patch: 0", 1)),
      ("python-sdk", 1, p.replace("SDK_CURRENT = (0, 1, 0)", "SDK_CURRENT = (0, 2, 0)", 1)),
      ("rust-sdk", 2, r.replace("SDK_CURRENT: (u32, u32, u32) = (0, 1, 0)", "SDK_CURRENT: (u32, u32, u32) = (0, 2, 0)", 1)),
      ("manifest-abi", 0, m.replace("ABI_REVISION_V1: u16 = 1", "ABI_REVISION_V1: u16 = 2", 1)),
      ("python-abi", 1, p.replace("ABI_REVISION_V1 = 1", "ABI_REVISION_V1 = 2", 1)),
      ("rust-abi", 2, r.replace("ABI_REVISION_V1: u32 = 1", "ABI_REVISION_V1: u32 = 2", 1)),
      ("missing", 0, m.replace("pub const SDK_CURRENT: SdkVer", "pub const SDK_CURRENT_REMOVED: SdkVer", 1)),
      ("bad-format", 1, p.replace('SDK_CURRENT_STR = "0.1.0"', 'SDK_CURRENT_STR = "01.1.0"', 1)),
      ("comment-forgery", 1, p.replace('SDK_CURRENT = (0, 1, 0)', '# SDK_CURRENT = (0, 1, 0) forged', 1)),
    ]
    for name, slot, changed in muts:
        base = (m, p, r)
        if changed == base[slot]:
            raise SystemExit(f"mutation {name} is a no-op (anchor absent in slot {slot})")
        args = list(base)
        args[slot] = changed
        try: check_texts(*args)
        except VersionGateError: continue
        raise SystemExit(f"mutation {name} was accepted")
    print(f"check-sdk-current self-test: {len(muts)} mutations rejected")
    return len(muts)

def main() -> int:
    ap = argparse.ArgumentParser(); ap.add_argument('--self-test', action='store_true'); args=ap.parse_args()
    if args.self_test: self_test()
    else: print(json.dumps(check(), ensure_ascii=False, sort_keys=True))
    return 0
if __name__ == '__main__': raise SystemExit(main())
