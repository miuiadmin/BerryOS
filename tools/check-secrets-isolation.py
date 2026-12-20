#!/usr/bin/env python3
"""静态核验仓内密钥与敏感签名材料隔离。

本工具只检查可提交/可见的仓内文件，不把它变成运行期内存、寄存器或
HSM 证明。私钥材料不进仓；``etc/trust-pk`` 只接受 32B raw Ed25519
公钥锚；``.sig`` 只允许出现在明确的 fixture/evidence 目录。
"""
from __future__ import annotations

import argparse
import re
import subprocess
import tempfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]

GOVERNANCE_SELF = "tools/check-secrets-isolation.py"

# 公开 RFC 8032 §7.1 向量。它们是标准公开测试数据，不是 BerryOS
# 夹具签名钥；除此之外，带 sk/seed/private/secret 语义的固定 hex 一律拒绝。
PUBLIC_RFC_SEEDS = {
    "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
    "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
    "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
    "f5e5767cf153319517630f226876b86c8160cc583bc013744c6bf255f5cc0ee5",
    "833fe62409237b9d62ec77587520911e9a759cec1d19755b7da901b96dca3d42",
}

PRIVATE_HEADER_RE = re.compile(
    rb"-----BEGIN(?: [A-Z0-9]+)* PRIVATE KEY-----"
    rb"|openssh-key-v1"
    rb"|PuTTY-User-Key-File[-:]",
    re.I,
)
SECRET_WORD_RE = re.compile(
    r"(?i)(?:private[_ -]?key|secret[_ -]?key|signing[_ -]?(?:key|seed)|"
    r"ed25519[_ -]?(?:private|seed)|(?:^|[^a-z])(?:sk|seed)(?:[^a-z]|$))"
)
# 字节数组/跨行判定只用强语义词：普通 RNG 的 seed/sk 变量不进窗口。
STRICT_SECRET_RE = re.compile(
    r"(?i)(?:private[_ -]?key|secret[_ -]?key|signing[_ -]?(?:key|seed)|ed25519[_ -]?(?:private|seed))"
)
# 32B seed = 32 个 0x?? 字节；跨行拼接后计数。
HEX_BYTE_RE = re.compile(r"(?i)0x[0-9a-f]{2}")
WINDOW_LINES = 6
HEX_RE = re.compile(r"(?i)([0-9a-f]{64}|[0-9a-f]{128})")
# RFC 8032 公共向量只能出现在这些明确的标准向量文件中；其它文件
# 即使复用了相同的 32B 值也按敏感字面量处理。
PUBLIC_VECTOR_FILES = {
    "user/berry-crypto/src/ed25519.rs",
    "user/berry-crypto/src/vectors.rs",
    "user/bins/berry-verify/src/main.rs",
}

# 只有测试夹具/证据可以携带 .sig；生产 rootfs、source、docs 之外的路径不放宽。
SIG_DIR_MARKERS = ("/fixtures/", "/fixture/", "/evidence/", "/evidences/")
SIG_ROOTS = ("tools/fixtures/", "tools/testkeys/fixtures/", "tests/fixtures/")


def fail(msg: str) -> None:
    raise ValueError(msg)


def _rel(path: Path, root: Path) -> str:
    return path.relative_to(root).as_posix()


def _is_sig_allowed(rel: str) -> bool:
    norm = "/" + rel.lstrip("./")
    return rel.startswith(SIG_ROOTS) or any(marker in norm for marker in SIG_DIR_MARKERS)


def _sensitive_candidate(rel: str) -> bool:
    lower = rel.lower()
    name = lower.rsplit("/", 1)[-1]
    return (
        name in {"trust-pk", "trustpk"}
        or name.endswith((".sig", ".sk", ".pem", ".key", ".p8", ".p12", ".pfx", ".ppk", ".priv"))
        or any(word in name for word in ("private", "secret", "signing_seed", "id_ed25519", "id_rsa"))
    )


def _files(root: Path) -> list[Path]:
    """返回跟踪/未忽略文件，并额外纳入被忽略的敏感候选文件。

    ``tools/testkeys/dev`` 和构建树里的 ``.sig`` 不能因为 gitignore 而
    从安全扫描中消失；普通忽略构建产物仍不需要逐字节读入。
    """
    paths: set[Path] = set()
    git = root / ".git"
    if git.exists():
        out = subprocess.check_output(
            ["git", "-C", str(root), "ls-files", "-co", "--exclude-standard", "-z"],
            text=False,
        )
        paths.update(root / p.decode("utf-8") for p in out.split(b"\0") if p)
    else:
        paths.update(p for p in root.rglob("*") if p.is_file() and ".git" not in p.parts)
    # 只扩展安全相关候选，避免把 target/和字体等大型忽略树纳入普通文本扫描。
    for path in root.rglob("*"):
        if not path.is_file() or ".git" in path.parts:
            continue
        rel = path.relative_to(root).as_posix().lower()
        if _sensitive_candidate(rel):
            paths.add(path)
    return sorted(paths)


def _check_text(rel: str, data: bytes) -> None:
    if PRIVATE_HEADER_RE.search(data):
        fail(f"私钥头或 OpenSSH 私钥材料：{rel}")
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        return
    lines = text.splitlines()
    # 强语义词后的 WINDOW_LINES 行窗口：同值可跨行拆分、0x 字节数组可换行。
    windows: list[tuple[int, list[str]]] = []
    for i, line in enumerate(lines):
        if STRICT_SECRET_RE.search(line):
            windows.append((i + 1, lines[i : i + 1 + WINDOW_LINES]))
    for line_no, line in enumerate(lines, 1):
        # 只在密钥语义上下文中判断固定 hex，避免把普通摘要误当钥。
        if not SECRET_WORD_RE.search(line):
            continue
        for match in HEX_RE.finditer(line):
            value = match.group(1).lower()
            if rel in PUBLIC_VECTOR_FILES and value in PUBLIC_RFC_SEEDS:
                continue
            fail(f"疑似固定私钥/seed 字面量：{rel}:{line_no}")
    for start, window in windows:
        joined = "\n".join(window)
        for match in HEX_RE.finditer(joined):
            value = match.group(1).lower()
            if rel in PUBLIC_VECTOR_FILES and value in PUBLIC_RFC_SEEDS:
                continue
            fail(f"疑似固定私钥/seed 字面量（跨行）：{rel}:{start}")
        if rel not in PUBLIC_VECTOR_FILES and len(HEX_BYTE_RE.findall(joined)) >= 32:
            fail(f"疑似字节数组私钥/seed：{rel}:{start}")


def audit(root: Path = ROOT) -> dict[str, object]:
    files = _files(root)
    checked = 0
    sigs = 0
    anchors = 0
    for path in files:
        if not path.is_file():
            continue
        rel = _rel(path, root)
        if rel == GOVERNANCE_SELF:
            continue
        if _sensitive_candidate(rel) and path.is_symlink():
            fail(f"敏感材料不得通过符号链接出现：{rel}")
        data = path.read_bytes()
        checked += 1
        lower = rel.lower()
        if lower.endswith((".sk", ".pem", ".key", ".p8", ".p12", ".pfx", ".ppk", ".priv")):
            fail(f"仓内私钥文件扩展名：{rel}")
        if lower.endswith(".sig"):
            sigs += 1
            if not _is_sig_allowed(rel):
                fail(f"生产路径出现 .sig 伴生件：{rel}")
        if path.name.lower() in {"trust-pk", "trustpk"}:
            anchors += 1
            if len(data) != 32:
                fail(f"信任锚必须是 32B raw 公钥：{rel}")
            if PRIVATE_HEADER_RE.search(data):
                fail(f"信任锚含私钥材料：{rel}")
        _check_text(rel, data)
    return {
        "schema": "berry.secrets-isolation.v1",
        "files_checked": checked,
        "sig_files": sigs,
        "trust_anchors": anchors,
        "private_material": "absent",
        "runtime_memory": "NOT_PROVEN",
    }


def self_test() -> None:
    rejected: list[str] = []
    with tempfile.TemporaryDirectory(prefix="berry-secrets-isolation-") as td:
        root = Path(td)
        (root / "tools/fixtures").mkdir(parents=True)
        (root / "etc").mkdir()
        (root / "safe.txt").write_text("public documentation\n", encoding="utf-8")
        (root / "tools/fixtures/good.sig").write_bytes(b"fixture-signature")
        (root / "etc/trust-pk").write_bytes(bytes(range(32)))
        # 白名单夹具 + raw 32B 公钥是唯一正面敏感形。
        result = audit(root)
        assert result["sig_files"] == 1 and result["trust_anchors"] == 1

        mutations = {
            "PEM 私钥头": ("leak.pem", b"-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n"),
            "OpenSSH 私钥": ("leak.txt", b"openssh-key-v1\x00fake"),
            "固定 32B seed": ("seed.txt", b"signing_seed = \"" + b"ab" * 32 + b"\"\n"),
            "固定 64B 私钥": ("seed64.txt", b"private_key = \"" + b"cd" * 64 + b"\"\n"),
            "跨行 32B seed": ("seed_split.txt", b"signing_seed =\n    \"" + b"ab" * 32 + b"\"\n"),
            "字节数组 32B seed": ("seed_bytes.rs", b"static SIGNING_SEED: [u8; 32] = [\n    " + b", ".join(b"0x%02x" % i for i in range(32)) + b"\n];\n"),
            "私钥扩展名": ("secret.sk", b"x" * 32),
            "key 扩展名": ("secret.key", b"x" * 32),
            "生产 .sig 伴生": ("app/APPDEMO.bap.sig", b"fixture-signature"),
            "错误信任锚长度": ("etc/trust-pk", b"short"),
        }
        for label, (name, data) in mutations.items():
            target = root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
            try:
                audit(root)
            except ValueError:
                rejected.append(label)
            else:
                raise AssertionError(f"应拒未拒：{label}")
            target.unlink()
        link = root / "tools/fixtures/link.sig"
        link.symlink_to(root / "safe.txt")
        try:
            audit(root)
        except ValueError:
            rejected.append("敏感符号链接")
        else:
            raise AssertionError("应拒未拒：敏感符号链接")
        link.unlink()
        assert len(rejected) == 11
    print(f"secrets-isolation self-test: {len(rejected)} mutations rejected, baseline green")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    try:
        if args.self_test:
            self_test()
        else:
            import json
            print(json.dumps(audit(), ensure_ascii=False, sort_keys=True))
    except (AssertionError, OSError, ValueError, subprocess.CalledProcessError) as exc:
        print(f"secrets-isolation: FAIL: {exc}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
