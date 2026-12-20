"""BSP §4/§5 四层来源声明。只核本地事实，不从清单取镜像路径或访问远端。"""
from __future__ import annotations

import hashlib
import os
from pathlib import Path
import re
import subprocess
import tomllib
from urllib.parse import urlsplit

from board_evidence import fields, require, text

INPUT_SECTIONS = ("core", "soc", "board", "product")
ARCH_VALUES = frozenset({"aarch64", "x86_64"})
MAX_LEVEL = 2**32 - 1  # gen_abi.py 发射的 BERRY_PLATFORM_LEVEL 是 u32。
NUMBER = r"(?:0|[1-9][0-9]*)"
VERSION = re.compile(rf"{NUMBER}\.{NUMBER}\.{NUMBER}(?:-beta\.[1-9][0-9]*)?")
SEGMENT = re.compile(r"[a-zA-Z0-9_][a-zA-Z0-9_.-]*")
HOST_LABEL = re.compile(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?")


def platform_interval(req: str) -> tuple[int, int]:
    """锁与拓扑共用的平台区间语法；离散整数开边界统一折成闭区间。"""
    require(isinstance(req, str), "platform_level 区间须为字符串")
    low, high = 1, MAX_LEVEL
    for clause in req.split(","):
        match = re.fullmatch(r"(>=|<=|==|>|<)\s*([0-9]{1,10})", clause.strip())
        require(match, "platform_level 区间格式无效")
        op, number = match.groups()
        n = int(number)
        require(n <= MAX_LEVEL + 1, "platform_level 边界越界")
        if op in (">=", ">", "=="):
            low = max(low, n + (op == ">"))
        if op in ("<=", "<", "=="):
            high = min(high, n - (op == "<"))
    require(low <= high, "platform_level 区间为空")
    return low, high


def _parts(value: str) -> tuple[str, ...]:
    require(text(value), "路径为空")
    parts = tuple(value.split("/"))
    require(all(SEGMENT.fullmatch(part) and not part.endswith(".") for part in parts),
            "路径须为无空段、无点段的规范相对路径")
    return parts


def repo_identity(value: str) -> str:
    """BSP §5.2：同主机与仓路径视为同仓，协议、端口、大小写、.git 不区分。"""
    require(text(value) and value.isascii() and all(32 < ord(c) < 127 for c in value)
            and not any(c in value for c in "?#%\\"), "仓 URL 含非法字符")
    url = urlsplit(value)
    host = url.hostname or ""
    # urlsplit 只拆分，端口非法要读取 .port 才会报错。HTTPS 禁用户，SSH 不收口令。
    require(value.startswith(("https://", "ssh://")) and not url.netloc.endswith(":")
            and url.port != 0 and url.password is None and (url.username is None or
            (url.scheme == "ssh" and SEGMENT.fullmatch(url.username))), "仓 URL 协议、用户或端口无效")
    require(len(host) <= 253 and all(HOST_LABEL.fullmatch(p) for p in host.split("."))
            and host.split(".")[-1] != "invalid", "仓 URL 主机或占位来源无效")
    path = url.path.removeprefix("/").removesuffix("/").lower().removesuffix(".git")
    require(not path.endswith(".git"), "仓 URL 重复 .git 后缀")
    return host + "/" + "/".join(_parts(path))


def _in_tree(root: Path, parts: tuple[str, ...]) -> None:
    path = root
    for part in parts:
        path /= part
        require(not path.is_symlink() and path.is_dir(), "in-tree 来源目录缺失或含符号链接")
        require(not (path / ".git").exists(), "in-tree 来源跨越嵌套 Git 仓")


def _git(mirror: Path, *args: str, data: bytes = b"") -> str:
    """只访问调用方指定的本地对象库，禁父目录发现、替换对象、隐式下载及环境串仓。"""
    directory = mirror / ".git" if (mirror / ".git").exists() else mirror
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_NO_LAZY_FETCH="1",
               GIT_ALLOW_PROTOCOL="", GIT_TERMINAL_PROMPT="0", GIT_NO_REPLACE_OBJECTS="1")
    try:
        result = subprocess.run(["git", f"--git-dir={directory}", *args], env=env,
                                input=data, capture_output=True, timeout=15)
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise ValueError("本地 Git 镜像检查未完成") from exc
    require(result.returncode == 0, f"本地镜像 {args[0]} 检查失败")
    return result.stdout.decode("utf-8").removesuffix("\n")


def _check_mirror(mirror: Path, identity: str, commit: str, dirs: list[tuple[str, ...]]) -> None:
    require(mirror.is_dir(), "指定的本地镜像缺失")
    if identity != "in-tree":
        origin = _git(mirror, "config", "--local", "--no-includes", "--get-all", "remote.origin.url")
        require(repo_identity(origin) == identity, "本地镜像 origin 与来源不符")
    require(_git(mirror, "cat-file", "-t", commit) == "commit", "git_commit 指向非提交对象")
    # 仅散落在对象库中的孤儿提交不算来源；不接受仅由 reflog、stash 等本地引用保活。
    refs = _git(mirror, "for-each-ref", "--count=1", "--format=%(refname)", f"--contains={commit}",
                "refs/heads", "refs/tags", "refs/remotes/origin")
    require(refs, "提交在镜像的分支或标签上不可达")
    for directory in dirs:
        if directory:
            require(_git(mirror, "cat-file", "-t", commit + ":" + "/".join(directory)) == "tree",
                    "提交中的来源路径不是 Git 子树")


def check_sources(raw: bytes, root: Path, lock: dict | None = None,
                  mirrors: dict[str, Path] | None = None) -> dict:
    """核对清单、可选的已验证锁和可信本地镜像。root 为清单所在目录。"""
    doc = tomllib.loads(raw.decode("utf-8"))
    fields(doc, ("schema", "sources", "exceptions"), "manifest")
    require(doc["schema"] == "berry.source-topology.v1", "来源清单版本无效")
    rows = doc["sources"]
    fields(rows, INPUT_SECTIONS, "sources")
    mirrors = mirrors or {}
    require(mirrors.keys() <= rows.keys(), "镜像对应的层未知")
    pin = None
    if lock is not None:
        pin = lock["supply_chain"].get("source_manifest_sha256")
        require(pin is None or pin == hashlib.sha256(raw).hexdigest(), "来源清单与锁摘要不符")
    groups: dict[str, list[str]] = {}
    directories = {}
    ranges = {}
    for kind in INPUT_SECTIONS:
        row = rows[kind]
        require(isinstance(row, dict), f"{kind} 须为表")
        keys = {"repo", "arch", "git_commit", "version", "platform_level"}
        fields(row, keys | ({"subdir"} if "subdir" in row else set()), kind)
        arch, version, commit = row["arch"], row["version"], row["git_commit"]
        require(text(arch) and arch in ARCH_VALUES and arch == rows["core"]["arch"], f"{kind}: arch 不匹配")
        require(text(version) and VERSION.fullmatch(version) and ("-" not in version or version.startswith("0.")),
                f"{kind}: version 无效")
        require(text(commit) and re.fullmatch("[0-9a-f]{40}", commit) and commit != "0" * 40,
                f"{kind}: git_commit 无效")
        level = row["platform_level"]
        if kind == "core":
            require(type(level) is int and 1 <= level <= MAX_LEVEL, "core.platform_level 必须是正 u32")
            core = level
        else:
            lo, hi = ranges[kind] = platform_interval(level)
            require(lo <= core <= hi, f"{kind}: platform_level 不含 Core")
        if lock is not None:
            locked = lock["inputs"][kind]
            for key in ("repo", "git_commit", "version"):
                require(row[key] == locked[key], f"{kind}.{key} 与锁不符")
            expected = lock["platform_level"] if kind == "core" else locked["platform_level_req"]
            require(level == expected and arch == lock["target_arch"], f"{kind}: 平台与锁不符")
        repo = row["repo"]
        require(text(repo), f"{kind}: repo 无效")
        if ":" in repo:
            try:
                identity = repo_identity(repo)
            except ValueError as exc:
                raise ValueError(f"{kind}: repo 不是规范 HTTPS/SSH 仓 URL") from exc
            directories[kind] = _parts(row["subdir"]) if "subdir" in row else ()
        else:
            require("subdir" not in row, "in-tree 来源直接用 repo 指定目录")
            identity = "in-tree"
            directories[kind] = _parts(repo)
            _in_tree(root, directories[kind])
        groups.setdefault(identity, []).append(kind)

    # §5.1 要求包含 Core；本拓扑门另要求板级声明覆盖 SoC 的承诺范围。
    soc, board = ranges["soc"], ranges["board"]
    require(board[0] <= soc[0] and soc[1] <= board[1], "SoC 区间不包含于 Board")
    require(isinstance(doc["exceptions"], list), "exceptions 须为数组")
    shared = {frozenset(group) for group in groups.values() if len(group) > 1}
    for exception in doc["exceptions"]:
        fields(exception, ("layers", "reason"), "exception")
        layers = exception["layers"]
        require(text(exception["reason"]) and isinstance(layers, list) and all(text(x) for x in layers)
                and len(set(layers)) == len(layers) and frozenset(layers) in shared, "例外须逐仓列全同仓层及理由")
        shared.remove(frozenset(layers))
    require(not shared, "同仓缺显式 exception")

    checks = dict.fromkeys(INPUT_SECTIONS, "NOT_RUN")
    mirror_roots = set()
    for identity, layers in groups.items():
        commit = rows[layers[0]]["git_commit"]
        dirs = [directories[k] for k in layers]
        # 例外只放行同一版本快照内的独立子树，不豁免整仓、同路径或父子路径复用。
        seen = []
        for kind, parts in zip(layers, dirs):
            require(rows[kind]["git_commit"] == commit, "同仓须锁同一提交")
            key = tuple(part.lower() for part in parts)
            for other in seen:
                n = min(len(key), len(other))
                require(key[:n] != other[:n], "同仓来源目录重复或重叠")
            seen.append(key)
        selected = {mirrors[k].resolve() for k in layers if k in mirrors}
        require(len(selected) <= 1, "同仓只可指定同一镜像")
        if selected:
            path = selected.pop()
            require(identity != "in-tree" or path == root.resolve(), "in-tree 镜像须为清单根目录")
            require(path not in mirror_roots, "异仓复用同一镜像")
            mirror_roots.add(path)
            _check_mirror(path, identity, commit, dirs)
            checks.update(dict.fromkeys(layers, "PASS"))
    return {"schema": doc["schema"], "topology": "PASS", "platform_level": core,
            "repositories": len(groups), "exceptions": len(doc["exceptions"]), "commits": checks,
            "release_lock": "PASS" if lock is not None else "NOT_RUN",
            "manifest_digest": "PASS" if pin is not None else "NOT_RUN", "source_independence": "NOT_PROVEN"}
