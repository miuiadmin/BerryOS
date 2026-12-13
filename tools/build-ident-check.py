#!/usr/bin/env python3
"""build-ident-check.py —— 构建标识一致性回归（版本管理标准 §1 构建标识轨）。

    python3 tools/build-ident-check.py             # 实树对拍：三方 ident == 当前树 HEAD 前 12 位
    python3 tools/build-ident-check.py --selftest  # 隔离临时仓回归（挂 just test-host）

构建标识合同（标准 §1，v1.4.0 2026-12-14）：磁盘内标识 = `git rev-parse
HEAD` 完整哈希的**固定前 12 位** [+ `-dirty`]（`git status --porcelain`
非空，含未跟踪），无 git → `nogit`。三个生产者必须逐字节同判定：

  ① kernel/build.rs `git_ident()`      —— BERRY_GIT_IDENT 注入内核 banner/页像
  ② tools/mkcpio.py `_git_ident()`     —— .berryver 烙印（Python 产链）
  ③ tools/mkcpio（Rust）`git_ident()`  —— .berryver 烙印（Rust 产链）

不取 `git describe`（tag 可见性不同即撞形：Beta 5 同提交的 main/tag 两盘
.berryver 分别 v0.2.1-beta.4-10-g… / v0.2.1-beta.5-0-g…，EFI 同、内核不同、
CPIO 仅 .berryver 互斥——同提交必同标识是本回归的钉板对象）也不取
`rev-parse --short`（自动缩写位数随对象库大小增长，跨盘不可对拍）；
tag/branch/run 留在外部记录（标准 §3.1 公开 Beta 镜像节）。

--selftest 沙箱纪律（ver-check.sh --selftest 同款）：临时目录内 git init
本地仓（**零远端、零真仓写、零真仓打标**——临时测试标签只打在沙箱内并随
目录销毁）；三方生产者全部跑真实产链代码——kernel/build.rs 以 rustc 单独
编译真件执行（零内核构建、秒级）、Rust 件走 cargo build 真产链后**拷出
仓树**再跑（find_repo_root 的 exe 上溯不锚真仓、锚 CWD 落沙箱）、Python
件拷入沙箱跑 CLI（`__file__` 上溯锚沙箱根）。腿序：净树零 tag → 祖先
tag → HEAD tag → 删 tag → tracked dirty → 恢复净树 → nogit；另钉夹具
有效性（describe 确随 tag 可见性变——历史撞形条件被真实复现，ident 不变
才有意义）。改任一 git_ident 实现或 mkcpio 烙印面必跑。
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# 沙箱烙印面单源四件（.berryver 双单源 + uname 对拍——拷真件，勿手造）。
_FIXTURE_FILES = (
    "Cargo.toml",
    "tools/abi.toml",
    "tools/mkcpio.py",
    "user/berry-libc/uname-release.txt",
)


def _run(cmd: list, cwd: Path, env: dict | None = None) -> subprocess.CompletedProcess:
    child = {k: v for k, v in (os.environ if env is None else env).items()
             if not k.startswith("GIT_")}
    child.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    return subprocess.run(cmd, cwd=cwd, env=child, capture_output=True, text=True)


def _git(repo: Path, *args: str, check: bool = True) -> str:
    r = _run(["git", *args], repo)
    if check and r.returncode != 0:
        raise AssertionError(f"git {args} 失败（{repo}）：{r.stderr.strip()}")
    return r.stdout.strip()


def _mkfixture(base: Path, with_git: bool) -> Path:
    """沙箱仓（真烙印面四件 + kernel/ CWD 锚 + tracked 脏树腿件）。

    with_git=True：本地 git init 仓、两提交（c1/c2，HEAD=c2——祖先 tag 腿
    需要 HEAD~1 在席）；零远端（不添加任何 remote）。with_git=False：同
    布局裸目录（nogit 腿——git 自 CWD 上溯全程无 .git 才算真 nogit，沙箱
    母目录链已核无 .git）。
    """
    repo = base
    for rel in _FIXTURE_FILES:
        dst = repo / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / rel, dst)
    (repo / "kernel").mkdir(parents=True, exist_ok=True)
    (repo / "tracked.txt").write_text("c1\n", encoding="utf-8")
    if not with_git:
        return repo
    _git(repo, "init", "-q")
    _git(repo, "config", "user.email", "t@t")
    _git(repo, "config", "user.name", "t")
    _git(repo, "add", "-A")
    _git(repo, "-c", "commit.gpgsign=false", "commit", "-qm", "c1")
    (repo / "tracked.txt").write_text("c2\n", encoding="utf-8")
    _git(repo, "add", "-A")
    _git(repo, "-c", "commit.gpgsign=false", "commit", "-qm", "c2")
    return repo


def _py_berryver(repo: Path, work: Path) -> str:
    """② Python 产链：沙仓 CLI 真跑 → `mkcpio: .berryver <三段>` 全串。"""
    r = _run([sys.executable, str(repo / "tools" / "mkcpio.py"),
              str(work / "py.cpio"), f"bin/zz={work / 'x.bin'}"], repo)
    if r.returncode != 0:
        raise AssertionError(f"Python mkcpio CLI 跑挂（{repo}）：{r.stderr.strip()}")
    m = re.search(r"^mkcpio: \.berryver (.+)$", r.stdout, re.M)
    if not m:
        raise AssertionError(f"Python mkcpio CLI 无 .berryver 行：{r.stdout!r}")
    return m.group(1)


def _rs_berryver(bin_path: Path, repo: Path, work: Path) -> str:
    """③ Rust 产链：真产链 bin（已拷出仓树）CWD 落沙仓跑 → 全串。"""
    r = _run([str(bin_path), str(work / "rs.cpio"),
              f"bin/zz={work / 'x.bin'}"], repo)
    if r.returncode != 0:
        raise AssertionError(f"Rust mkcpio CLI 跑挂（{repo}）：{r.stderr.strip()}")
    m = re.search(r"^mkcpio: \.berryver (.+)$", r.stdout, re.M)
    if not m:
        raise AssertionError(f"Rust mkcpio CLI 无 .berryver 行：{r.stdout!r}")
    return m.group(1)


def _brs_ident(exe: Path, cwd: Path) -> str:
    """① 内核路：真 kernel/build.rs（rustc 单独编译，零内核构建）在 cwd
    执行，取 `cargo:rustc-env=BERRY_GIT_IDENT=<ident>` 注入行——build.rs
    的 git 取数随进程 CWD 落仓，与 cargo 产链同锚（kernel/ 目录）。"""
    r = _run([str(exe)], cwd)
    if r.returncode != 0:
        raise AssertionError(f"kernel/build.rs 独立执行失败（{cwd}）：{r.stderr.strip()}")
    m = re.search(r"^cargo:rustc-env=BERRY_GIT_IDENT=(.*)$", r.stdout, re.M)
    if not m:
        raise AssertionError(f"kernel/build.rs 输出无 BERRY_GIT_IDENT 行：{r.stdout!r}")
    return m.group(1)


def _host_triple() -> str:
    r = _run(["rustc", "-vV"], ROOT)
    for line in r.stdout.splitlines():
        if line.startswith("host: "):
            return line[len("host: "):].strip()
    raise AssertionError(f"rustc -vV 无 host 行：{r.stdout!r}")


def _build_rs(td: Path) -> Path:
    """③ 的真产链 bin：cargo build（零依赖小工作区，秒级）后**拷出仓树**
    ——find_repo_root 先走 exe 上溯，bin 留在仓内（tools/mkcpio/cargo-target
    或 CARGO_TARGET_DIR）会把真仓当根，拷到沙箱外才锚 CWD。"""
    target_dir = os.environ.get("CARGO_TARGET_DIR") or str(ROOT / "tools" / "mkcpio" / "cargo-target")
    r = _run(["cargo", "build", "--release",
              "--manifest-path", "tools/mkcpio/Cargo.toml",
              "--target", _host_triple(),
              "--target-dir", target_dir,
              "--locked", "--offline"], ROOT)
    if r.returncode != 0:
        raise AssertionError(f"mkcpio Rust 件构建失败：{r.stderr.strip()[-400:]}")
    src = Path(target_dir) / _host_triple() / "release" / "mkcpio"
    if not src.exists():
        raise AssertionError(f"mkcpio Rust 产物缺席：{src}")
    dst = td / "bin" / "mkcpio"
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, dst)
    return dst


def _build_brs(td: Path) -> Path:
    """① 的真件：rustc 单独编译 kernel/build.rs（CARGO_MANIFEST_DIR 编译期
    env! 照给——只影响链接脚本 print 行，git 取数走运行期 CWD）。"""
    exe = td / "buildrs"
    env = dict(os.environ, CARGO_MANIFEST_DIR=str(ROOT / "kernel"))
    r = _run(["rustc", "--edition", "2021", str(ROOT / "kernel" / "build.rs"),
              "-o", str(exe)], ROOT, env=env)
    if r.returncode != 0:
        raise AssertionError(f"kernel/build.rs 独立编译失败：{r.stderr.strip()[-400:]}")
    return exe


def _real_tree_expected() -> str:
    """实树期望值（live 模式）：HEAD 前 12 位 [+ -dirty]（porcelain 非空）。"""
    head = _git(ROOT, "rev-parse", "HEAD", check=False)
    if not head:
        return "nogit"
    base = head[:12]
    return f"{base}-dirty" if _git(ROOT, "status", "--porcelain", check=False) else base


def check() -> int:
    """live 模式：三方 ident 对当前树同值（改 git_ident 任一实现后立跑）。"""
    want = _real_tree_expected()
    td = Path(tempfile.mkdtemp(prefix="berryos-build-ident-live."))
    try:
        work = td / "work"
        work.mkdir()
        (work / "x.bin").write_bytes(b"\x01" * 10)
        got = {
            "kernel/build.rs": _brs_ident(_build_brs(td), ROOT / "kernel"),
            "mkcpio.py": _py_berryver(ROOT, work).split("|")[0],
            "mkcpio(Rust)": _rs_berryver(_build_rs(td), ROOT, work).split("|")[0],
        }
    finally:
        shutil.rmtree(td, ignore_errors=True)
    bad = {k: v for k, v in got.items() if v != want}
    for k, v in got.items():
        print(f"build-ident-check: {k} → {v}")
    if bad:
        print(f"build-ident-check: FAIL——{bad} ≠ 期望 {want}"
              f"（三方必须同判定：HEAD 固定前 12 位 + dirty/nogit，标准 §1）", file=sys.stderr)
        return 1
    print(f"build-ident-check: PASS（三方同值 {want}）")
    return 0


def selftest() -> int:
    """--selftest：隔离临时仓回归（零远端零真仓写零真仓打标）。"""
    legs = fails = 0

    def leg(name: str, ok: bool, why: str = "") -> None:
        nonlocal legs, fails
        legs += 1
        if ok:
            print(f"build-ident-check selftest 腿绿：{name}")
        else:
            fails += 1
            print(f"build-ident-check selftest 腿红：{name}（{why}）", file=sys.stderr)

    td = Path(tempfile.mkdtemp(prefix="berryos-build-ident."))
    try:
        repo = _mkfixture(td / "repo", with_git=True)
        work = td / "work"
        work.mkdir()
        (work / "x.bin").write_bytes(b"\x01" * 10)
        head = _git(repo, "rev-parse", "HEAD")
        head12 = head[:12]
        rs_bin = _build_rs(td)
        brs_exe = _build_brs(td)

        def triple() -> tuple[str, str, str]:
            """三方现值：(py 全串, rs 全串, build.rs ident)。"""
            return _py_berryver(repo, work), _rs_berryver(rs_bin, repo, work), \
                _brs_ident(brs_exe, repo / "kernel")

        def leg_clean(name: str, want: str) -> None:
            p, r, b = triple()
            pi, ri = p.split("|")[0], r.split("|")[0]
            leg(f"{name}：三方 ident 同值 {want}",
                {pi, ri, b} == {want}, f"py={pi} rs={ri} brs={b}")
            leg(f"{name}：py/rs .berryver 全串恒等", p == r, f"py={p} rs={r}")

        # 腿 1：净树零 tag。
        leg_clean("净树零 tag", head12)
        p1 = _py_berryver(repo, work)
        leg("净树新形（固定 12 位 hex，无 describe 残段）",
            re.fullmatch(r"[0-9a-f]{12}", p1.split("|")[0]) is not None,
            f"实得 {p1.split('|')[0]!r}")

        # 腿 2：临时测试标签打在祖先提交（Beta 5 撞形面：tag 在席与否
        # describe 变形、ident 不得随动）。标签只打在沙箱内。
        _git(repo, "-c", "tag.gpgsign=false", "tag", "v9.9.8-anc", "HEAD~1")
        d_anc = _git(repo, "describe", "--tags", "--long")
        leg_clean("祖先 tag", head12)

        # 腿 3：临时测试标签打在 HEAD。
        _git(repo, "-c", "tag.gpgsign=false", "tag", "v9.9.9-head")
        d_head = _git(repo, "describe", "--tags", "--long")
        leg_clean("HEAD tag", head12)
        leg("夹具有效性：describe 确随 tag 可见性变（历史撞形条件复现）",
            d_anc != d_head, f"祖先 tag 形 {d_anc!r} vs HEAD tag 形 {d_head!r}")

        # 腿 4：删净临时标签。
        _git(repo, "tag", "-d", "v9.9.8-anc")
        _git(repo, "tag", "-d", "v9.9.9-head")
        leg_clean("删净 tag", head12)

        # 腿 5：tracked 文件改写 → dirty 位三方同现。
        (repo / "tracked.txt").write_text("dirty\n", encoding="utf-8")
        leg_clean("tracked dirty", f"{head12}-dirty")

        # 腿 6：恢复净树（checkout 还原 tracked 件）→ dirty 位退场。
        _git(repo, "checkout", "--", "tracked.txt")
        leg_clean("恢复净树", head12)

        # 腿 7：nogit——同烙印面裸目录（无 .git）。Python/内核两路合同为
        # 诚实降级 nogit；Rust CLI 的合同是 loud 拒（find_repo_root 无锚
        # 即 FAIL 退场——不产烙印不产镜像）。
        nogit = _mkfixture(td / "nogit", with_git=False)
        p7 = _py_berryver(nogit, work)
        b7 = _brs_ident(brs_exe, nogit / "kernel")
        leg("nogit：Python 产链诚实降级 nogit",
            p7.split("|")[0] == "nogit", f"实得 {p7!r}")
        leg("nogit：kernel/build.rs 诚实降级 nogit", b7 == "nogit", f"实得 {b7!r}")
        r7 = _run([str(rs_bin), str(work / "rs-nogit.cpio"),
                   f"bin/zz={work / 'x.bin'}"], nogit)
        leg("nogit：Rust 产链 loud 拒（不产烙印不产镜像）",
            r7.returncode != 0 and "仓库根" in r7.stderr,
            f"rc={r7.returncode} stderr={r7.stderr.strip()!r}")
    finally:
        shutil.rmtree(td, ignore_errors=True)

    print(f"build-ident-check --selftest: {legs} 腿，{fails} 红")
    return 1 if fails else 0


def main() -> int:
    if sys.argv[1:] == ["--selftest"]:
        return selftest()
    if sys.argv[1:] in (["-h"], ["--help"]):
        print("用法：tools/build-ident-check.py [--selftest]")
        return 0
    if sys.argv[1:]:
        print("用法：tools/build-ident-check.py [--selftest]", file=sys.stderr)
        return 2
    return check()


if __name__ == "__main__":
    sys.exit(main())
