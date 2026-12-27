#!/usr/bin/env python3
"""rootfs_variant——平台基座 rootfs 清单的变体派生器。

用法：
  rootfs_variant.py <variant> --out <manifest.toml> [--base <manifest.toml>]
  rootfs_variant.py <variant> --list
  rootfs_variant.py --selftest

单一事实源 = tools/rootfs-manifest.toml（平台基座自描述——加 bin 只改该表）。
本件不持第二份条目表：加载走 mkcpio.load_manifest_full（禁第二份加载器——
berry_assemble 同纪律），按变体表投影（watch 使用独立轻壳，phone/tablet 各自编译外壳），写出 schema v1
清单（mkcpio --manifest 直收）。cli 按排除集继承新增组件；server-headless 与
watch 按必需组件正选，仅表示装配清单，不表示服务器/手表已启动或续航验收。

符号链接（基座可选 [symlinks] 节——uubox 多入口刀起，`bin/ls -> uubox` 一类）：
与常规条目走同一剔除律、原样随变体（名与目标逐字同基座）；派生后过
mkcpio.validate_symlinks——变体剔了链接的目标而没剔链接 = 悬空，loud。

变体表（VARIANTS）：
  cli  命令行专用 = 基座减 GUI 专属条目：GUI 服务与演示程序 5 件（launcher /
       guifbd / gui-wmd / gui-inputd / gfxdemo）+ 应用包 app/ + 自检应用包
       selftest/ + 系统字库 font/ + 符号包 symbols/。其余全留——测试件与
       演示件（bench1/dpgx/simbattery/vprobe…）不是 GUI 件，bsh 启动自验链
       与 ktest 相点名用到它们。

为什么派生而不是第二份手写清单：漏登记的后果两可之间取轻——变体表漏标一个
新 GUI 件 = 命令行版多带一个死二进制（svcmgr 对缺帧缓冲/缺条目本就静默跳过，
零行为差）；手写清单漏加一个新工具 = 命令行版结构性缺命令（静默坏）。

客机侧合同（读码结论，smoke-cli 实靴背书）：svcmgr 对每个服务按名 cpio_find，
缺条目 = 该臂整段不试（smoke-initfail 头注同口径）；拉起 shell 的唯一前置 =
rootfs 里有 bin/bsh。
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from mkcpio import load_manifest_full, validate_symlinks  # noqa: E402  单一加载器（禁第二份）


DEFAULT_BASE = Path(__file__).resolve().parent / "rootfs-manifest.toml"


@dataclass(frozen=True)
class Variant:
    """精确名剔除 + 前缀剔除 + 必留锚点（selftest 断言面）。

    allow_gui：GUI 家族负依赖门豁免位（v4 刀3 无头闭包门——默认 False =
    派生表撞 GUI 家族模式即 loud）。豁免者 = 有意带图形链的形态（watch
    轻图形链）。"""

    exact: tuple[str, ...]
    prefix: tuple[str, ...]
    anchors: tuple[str, ...]
    # 正选模式：仅交付锚点；未经点名的新组件不自动进入产品。
    anchors_only: bool = False
    # GUI 家族负依赖门（v4 蓝图 §4「无头卷混入 GUI 件即红」——非豁免变体
    # 的派生表命中家族模式即 loud）。
    allow_gui: bool = False


SERVER_HEADLESS_ANCHORS: tuple[str, ...] = (
    "bin/bsh", "bin/devmgr", "bin/fsmgr", "bin/vblk", "bin/vnet", "bin/berryctl",
    "bin/ps", "bin/uubox", "bin/ls", "bin/echo", "bin/cat",
)

# Shared touch services, not a projection of either desktop or phone apps.
TOUCH_SERVICES = (
    "bin/bsh", "bin/berryctl", "bin/devmgr", "bin/fsmgr", "bin/vblk", "bin/vnet",
    "bin/berry-power", "bin/berry-thermal", "bin/berry-verify", "bin/guifbd",
    "bin/gui-wmd", "bin/gui-inputd", "bin/berry-launcher",
    "font/BerrySansSC-Regular.otf", "symbols/BerrySymbols-Regular.bin",
)

# 独立可安装桌面环境层（按需叠加到无头服务器基座，不混入手机重型 app/*.bap
# 与多语种回落大字库）。
DESKTOP_ENV_LAYER: tuple[str, ...] = (
    "bin/guifbd",
    "bin/gui-wmd",
    "bin/gui-inputd",
    "bin/berry-launcher",
    "font/BerrySansSC-Regular.otf",
    "symbols/BerrySymbols-Regular.bin",
)


VARIANTS: dict[str, Variant] = {
    "phone": Variant(
        exact=(), prefix=(), anchors_only=True, allow_gui=True,
        anchors=TOUCH_SERVICES + ("app/CONTACTS.bap", "app/FILES.bap", "app/PHOTOS.bap",
                                  "app/SETTINGS.bap", "app/TERMINAL.bap"),
    ),
    "tablet": Variant(
        exact=(), prefix=(), anchors_only=True, allow_gui=True,
        anchors=TOUCH_SERVICES + ("app/FILES.bap", "app/SETTINGS.bap", "app/TERMINAL.bap"),
    ),
    "server-headless": Variant(
        exact=(), prefix=(), anchors_only=True,
        anchors=SERVER_HEADLESS_ANCHORS,
    ),
    "server-with-desktop": Variant(
        exact=(), prefix=(), anchors_only=True,
        allow_gui=True,  # 只纳入下方锚点声明的叠加组件。
        anchors=SERVER_HEADLESS_ANCHORS + DESKTOP_ENV_LAYER,
    ),
    "watch": Variant(
        exact=(),
        prefix=(),
        anchors_only=True,
        allow_gui=True,  # 穿戴轻图形链（guifbd/gui-wmd/gui-inputd 有意入包）
        # 穿戴手表显式正选锚点（逐条核实自 tools/rootfs-manifest.toml）：
        # 核心服务/存储/验签/电源热控 + 轻图形显示与输入链 + 单份核心主字库与符号包
        # + 最小运维/时间命令；严禁滑入 bin/berry-launcher、手机重型 app/*.bap
        # 及 3 份多语种回落大字库。
        anchors=(
            "bin/devmgr",
            "bin/fsmgr",
            "bin/vblk",
            "bin/berry-verify",
            "bin/berry-power",
            "bin/berry-thermal",
            "bin/berry-watch-shell",
            "bin/guifbd",
            "bin/gui-wmd",
            "bin/gui-inputd",
            "font/BerrySansSC-Regular.otf",
            "symbols/BerrySymbols-Regular.bin",
            "bin/bsh",
            "bin/berryctl",
            "bin/ps",
            "bin/uubox",
            "bin/ls",
            "bin/cat",
            "bin/echo",
            "bin/date",
        ),
    ),
    "cli": Variant(
        exact=(
            "bin/berry-launcher",
            "bin/guifbd",
            "bin/gui-wmd",
            "bin/gui-inputd",
            "bin/gfxdemo",
        ),
        prefix=("app/", "selftest/", "font/", "symbols/"),
        # 锚点 = shell 本体 + 到提示符的常驻链 + 冒烟要点名的件（smoke-cli
        # `type bsh` / `run echo` / `free`）+ 命令行工具代表（条目或符号链接
        # 均算在席——uubox 多入口刀后 ls/cat/echo 是链接）。
        anchors=(
            "bin/bsh", "bin/fsmgr", "bin/vblk", "bin/vnet", "bin/berryctl",
            "bin/hello", "bin/ls", "bin/cat", "bin/echo",
        ),
    ),
}


def excluded(name: str, v: Variant) -> bool:
    if v.anchors_only:
        return name not in v.anchors
    return name in v.exact or any(name.startswith(p) for p in v.prefix)


STANDARD_BSH = "cargo-target/aarch64-unknown-linux-musl/release/bsh"
WATCH_BSH = "cargo-target/watch/aarch64-unknown-linux-musl/release/bsh"
WATCH_SHELL = "cargo-target/watch/aarch64-unknown-linux-musl/release/berry-watch-shell"
LAUNCHER = "aarch64-unknown-linux-musl/release/berry-launcher"


def derive(entries: dict, symlinks: dict, v: Variant) -> tuple[dict, dict]:
    """Select isolated shell builds without replacing the shared launcher."""
    out = {n: p for n, p in entries.items() if not excluded(n, v)}
    for form in ("phone", "tablet"):
        if v == VARIANTS[form]:
            if out.get("bin/berry-launcher") != f"cargo-target/{LAUNCHER}" or "bin/berry-launcher" in symlinks:
                raise SystemExit(f"rootfs_variant: FAIL: {form} needs the standard launcher slot")
            out["bin/berry-launcher"] = f"cargo-target/{form}/{LAUNCHER}"
    if v == VARIANTS["watch"]:
        if out.get("bin/bsh") != STANDARD_BSH or "bin/bsh" in symlinks:
            raise SystemExit("rootfs_variant: FAIL: watch requires the standard bin/bsh source")
        out["bin/bsh"] = WATCH_BSH
        out["bin/berry-watch-shell"] = WATCH_SHELL
    return out, {n: t for n, t in symlinks.items() if not excluded(n, v)}


def _desktop_pair(entries: dict, links: dict):
    """Project both complete manifests from one checked platform catalog."""
    if entries.keys() & links.keys():
        raise SystemExit("rootfs_variant: FAIL: 基座条目和符号链接重名")
    stages = []
    for name in ("server-headless", "server-with-desktop"):
        v = VARIANTS[name]
        check_table(entries, links, name, v)
        current = derive(entries, links, v)
        check_derived(*current)
        if not v.allow_gui:
            check_no_gui_family({**current[0], **current[1]}, name)
        stages.append(current)
    return stages


def install_desktop_env(base_entries: dict, base_symlinks: dict,
                        variant_entries: dict, variant_symlinks: dict) -> tuple[dict, dict]:
    """Only the exact headless or already-installed set can accept this layer."""
    bare, desktop = _desktop_pair(base_entries, base_symlinks)
    if (variant_entries, variant_symlinks) not in (bare, desktop):
        raise SystemExit("rootfs_variant: FAIL: 桌面安装要求完整的服务器基座或已安装清单")
    return desktop


def uninstall_desktop_env(base_entries: dict, base_symlinks: dict,
                          installed_entries: dict, installed_symlinks: dict) -> tuple[dict, dict]:
    """Never drop native changes or unknown entries by projecting a dirty input."""
    bare, desktop = _desktop_pair(base_entries, base_symlinks)
    if (installed_entries, installed_symlinks) != desktop:
        raise SystemExit("rootfs_variant: FAIL: 卸载要求完整且未漂移的桌面清单")
    return bare


def check_derived(entries: dict, symlinks: dict) -> None:
    """派生后整表校验（mkcpio.validate_symlinks 同律）：每条链接追随到底须落在
    派生表的常规条目上——剔除只砍到目标没砍到链接 = 归档里一条拉不起来的
    命令名，loud 优于运行期才现形。"""
    validate_symlinks([f"{n}={p}" for n, p in entries.items()], symlinks)


def _toml_str(s: str) -> str:
    # 基座表 reachable 名/路径/目标集 = 无引号无反斜杠（mkcpio load_manifest_full
    # 拒含 `=`/绝对路径名与含 NUL 目标；路径只要求非空）——本件产出面收紧一步，
    # 撞上即 loud。
    if '"' in s or "\\" in s or "\n" in s:
        raise SystemExit(f"rootfs_variant: FAIL: 条目含引号/反斜杠/换行，无法直映 TOML：{s!r}")
    return f'"{s}"'


def render(variant: str, entries: dict, symlinks: dict = {}) -> bytes:
    lines = [
        f"# 由 tools/rootfs_variant.py 生成（变体 = {variant}）——勿手改。",
        *( ["# 真源 = tools/rootfs-manifest.toml 减 tools/rootfs_variant.py VARIANTS 的剔除集。",
            "# 重新生成：just build-user-cli。"] if variant == "cli" else
           [f"# 重新生成：python3 tools/rootfs_variant.py {variant} --out manifest.toml"] ),
        "version = 1",
        "",
        "[entries]",
    ]
    lines += [f"{_toml_str(n)} = {_toml_str(p)}" for n, p in sorted(entries.items())]
    if symlinks:
        lines += ["", "[symlinks]"]
        lines += [f"{_toml_str(n)} = {_toml_str(t)}" for n, t in sorted(symlinks.items())]
    return ("\n".join(lines) + "\n").encode()


def check_table(entries: dict, symlinks: dict, name: str, v: Variant) -> None:
    """保质期哨兵：变体表登记的精确名/前缀/锚点在基座里须仍各命中 ≥1——基座删了
    GUI 件而变体表没跟 = 陈条目，loud 优于静默膨胀成第二份真源。精确名须是
    常规条目（GUI 服务件本体）；锚点条目或符号链接皆可。"""
    names = set(entries) | set(symlinks)
    if name == "watch":
        # Only the watch-small target builds the separate shell. Do not
        # accept a look-alike from the shared (desktop) manifest.
        if "bin/berry-watch-shell" in names:
            raise SystemExit("rootfs_variant: watch shell must come from build-watch-bsh")
        names.add("bin/berry-watch-shell")
    for n in v.exact:
        if n not in entries:
            raise SystemExit(
                f"rootfs_variant: FAIL: 变体 {name} 的精确名 {n} 已不在基座条目表——更新 VARIANTS")
    for p in v.prefix:
        if not any(k.startswith(p) for k in names):
            raise SystemExit(
                f"rootfs_variant: FAIL: 变体 {name} 的前缀 {p} 在基座表零命中——更新 VARIANTS")
    for a in v.anchors:
        if a not in names:
            raise SystemExit(
                f"rootfs_variant: FAIL: 变体 {name} 的锚点 {a} 已不在基座表——更新 VARIANTS")


# v4 刀3：GUI 家族负依赖模式（新 GUI 件未登记进变体剔除集 = 漏进无头卷的
# 静默死二进制——家族命名约定兜底 loud。登记新 GUI 件时同步扩本表或变体
# 剔除集，两处都是显式动作）。
GUI_FAMILY_EXACT = frozenset({
    "bin/berry-launcher",
    "bin/berry-watch-shell",
    "bin/gfxdemo",
})
GUI_FAMILY_PREFIX = ("bin/gui-",)


def check_no_gui_family(entries: dict, name: str) -> None:
    """无头闭包负依赖门：非豁免变体的派生表命中 GUI 家族模式即 loud。"""
    hits = sorted(
        n for n in entries
        if n in GUI_FAMILY_EXACT or n.startswith(GUI_FAMILY_PREFIX)
    )
    if hits:
        raise SystemExit(
            f"rootfs_variant: FAIL: 变体 {name} 的派生表混入 GUI 家族件 {hits}"
            f"（v4 无头闭包负依赖门——新 GUI 件须同步登记 VARIANTS 剔除集"
            f"或扩 GUI_FAMILY_* 家族表，两处都是显式动作）")


def plan(variant: str, base_path: Path) -> tuple[dict, dict, int]:
    """加载 → 保质期哨兵 → 派生 → 整表校验；返回（条目, 符号链接, 基座条数）。
    未知变体 loud。唯一派生路径（--list 与写盘同出此处）。"""
    v = VARIANTS.get(variant)
    if v is None:
        raise SystemExit(
            f"rootfs_variant: FAIL: 未知变体 {variant!r}（收 {sorted(VARIANTS)}）")
    base_entries, base_symlinks = load_manifest_full(str(base_path))
    check_table(base_entries, base_symlinks, variant, v)
    entries, symlinks = derive(base_entries, base_symlinks, v)
    check_derived(entries, symlinks)
    if not v.allow_gui:
        check_no_gui_family(entries, variant)
    return entries, symlinks, len(base_entries) + len(base_symlinks)


def _sha256(blob: bytes) -> str:
    return hashlib.sha256(blob).hexdigest()


def _write_receipt(path: Path, receipt: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent, prefix=".berry-receipt-") as temp:
        staged = Path(temp) / "receipt.json"
        staged.write_text(json.dumps(receipt, sort_keys=True, ensure_ascii=False) + "\n", encoding="utf-8")
        staged.replace(path)


def emit(variant: str, out: Path, base_path: Path, current: Path | None = None,
         receipt: Path | None = None) -> tuple[int, int]:
    """产件 = plan + render + 落盘；可选生成 host-only 事务回执。"""
    if receipt is not None and (current is None or variant not in ("server-headless", "server-with-desktop")):
        raise SystemExit("rootfs_variant: FAIL: --receipt 只用于 server-headless/server-with-desktop install/uninstall")
    base_entries, base_symlinks = load_manifest_full(str(base_path))
    base_blob = base_path.read_bytes()
    op_name = "derive"
    before_blob = base_blob
    before_entries, before_symlinks = base_entries, base_symlinks
    if current is None:
        entries, symlinks, n_base = plan(variant, base_path)
    else:
        if variant not in ("server-headless", "server-with-desktop"):
            raise SystemExit("rootfs_variant: FAIL: 桌面转换只接受服务器变体")
        if out.resolve() in (base_path.resolve(), current.resolve()):
            raise SystemExit("rootfs_variant: FAIL: 输出不得覆盖基座或当前清单")
        op = install_desktop_env if variant == "server-with-desktop" else uninstall_desktop_env
        op_name = "install" if variant == "server-with-desktop" else "uninstall"
        before_entries, before_symlinks = load_manifest_full(str(current))
        before_blob = current.read_bytes()
        n_base = len(before_entries) + len(before_symlinks)
        entries, symlinks = op(base_entries, base_symlinks, before_entries, before_symlinks)
    blob = render(variant, entries, symlinks)
    before_names = set(before_entries) | set(before_symlinks)
    after_names = set(entries) | set(symlinks)
    added = sorted(after_names - before_names)
    removed = sorted(before_names - after_names)
    if current is not None:
        expected_delta = set(DESKTOP_ENV_LAYER)
        if op_name == "install" and expected_delta <= before_names:
            if set(added) or set(removed):
                raise SystemExit("rootfs_variant: FAIL: desktop-env 重复安装必须保持空 delta")
        elif op_name == "install" and (set(added) != expected_delta or removed):
            raise SystemExit("rootfs_variant: FAIL: desktop-env 安装 delta 非精确层集合")
        elif op_name == "uninstall" and (set(removed) != expected_delta or added):
            raise SystemExit("rootfs_variant: FAIL: desktop-env 卸载 delta 非精确层集合")
    receipt_data = None
    if receipt is not None:
        receipt_data = {
            "schema": "berry.desktop-env.tx.v1",
            "op": op_name,
            "base_manifest_sha256": _sha256(base_blob),
            "before_manifest_sha256": _sha256(before_blob),
            "after_manifest_sha256": _sha256(blob),
            "before_entry_count": len(before_names),
            "after_entry_count": len(after_names),
            "added": added,
            "removed": removed,
            "headless_before": not (set(DESKTOP_ENV_LAYER) <= before_names),
            "headless_after": variant == "server-headless",
            "runtime_chain": False,
            "assets_semantics": "manifest-only",
            "rollback": "not-runtime",
        }
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent, prefix=".berry-manifest-") as temp:
        staged = Path(temp) / "manifest.toml"
        staged.write_bytes(blob)
        if load_manifest_full(str(staged)) != (entries, symlinks):
            raise SystemExit("rootfs_variant: FAIL: 清单回读不一致")
        staged.replace(out)
    if receipt_data is not None:
        _write_receipt(receipt, receipt_data)
    return n_base, len(after_names)


def _selftest() -> int:
    legs = 0
    fails = 0

    def leg(name: str, cond: bool) -> None:
        nonlocal legs, fails
        legs += 1
        if not cond:
            fails += 1
            print(f"rootfs_variant: selftest FAIL: {name}")

    def expect_exit(name: str, fn) -> None:
        try:
            fn()
        except SystemExit:
            leg(name, True)
        else:
            leg(name, False)

    # ① 合成基座（不依赖真表）：精确名 + 四类前缀剔除，其余逐字保留（含符号
    # 链接表）；剔除砍到目标没砍到链接 = 悬空 loud。
    v = VARIANTS["cli"]
    synth_entries = {
        "bin/bsh": "u/bsh", "bin/uubox": "u/uubox", "bin/guifbd": "u/guifbd",
        "bin/gfxdemo": "u/gfxdemo", "app/X.bap": "u/x.bap", "selftest/T.bap": "u/t.bap",
        "font/a.otf": "f/a.otf", "symbols/s.bin": "s/s.bin", "bin/zz": "u/zz",
    }
    synth_links = {"bin/ls": "uubox", "bin/echo": "uubox"}
    got_entries, got_links = derive(synth_entries, synth_links, v)
    leg("合成：GUI 精确名剔除", "bin/guifbd" not in got_entries and "bin/gfxdemo" not in got_entries)
    leg("合成：四类前缀剔除",
        not any(k.startswith(("app/", "selftest/", "font/", "symbols/")) for k in got_entries))
    leg("合成：非 GUI 逐字保留（条目与符号链接两表）",
        got_entries == {"bin/bsh": "u/bsh", "bin/uubox": "u/uubox", "bin/zz": "u/zz"}
        and got_links == synth_links)
    check_derived(got_entries, got_links)  # 不炸即过；悬空面下一腿
    expect_exit("合成：剔了链接的目标留链接 = 悬空 loud",
                lambda: check_derived({"bin/bsh": "u/bsh"}, {"bin/ls": "uubox"}))

    # ② 真表：子集不变量 + 零残留 + 锚点在席 + 变体表保质期哨兵 + 整表校验。
    base_entries, base_links = load_manifest_full(str(DEFAULT_BASE))
    server = VARIANTS["server-headless"]
    product_entries, product_links = derive(
        {**base_entries, "bin/future-display": "new"},
        {**base_links, "bin/future-alias": "bsh"}, server)
    server_all = set(product_entries) | set(product_links)
    leg("无头：仅显式组件入包，新增 ELF 与链接均不跟入",
        server_all == set(server.anchors))
    gui_and_asset_items = set(DESKTOP_ENV_LAYER) | {"bin/gfxdemo"}
    leg("无头：出厂仅含 Shell/管理核心，零 GUI/字体/输入/符号件",
        not (server_all & gui_and_asset_items)
        and not any(k.startswith(("font/", "symbols/", "app/", "selftest/")) for k in server_all))

    # 无头服务器叠加独立桌面环境层（install_desktop_env 纯函数 与 server-with-desktop 变体双路径等价）。
    fallback_fonts = (
        "font/NotoSans-Fallback-Regular.ttf",
        "font/NotoSansArabic-Regular.ttf",
        "font/NotoSansHebrew-Regular.ttf",
    )
    sh_entries, sh_links = derive(base_entries, base_links, server)
    sh_entries_before, sh_links_before = dict(sh_entries), dict(sh_links)
    ov_entries, ov_links = install_desktop_env(base_entries, base_links, sh_entries, sh_links)
    leg("叠装桌面层：纯函数不改写无头输入表",
        sh_entries == sh_entries_before and sh_links == sh_links_before)
    swd_var = VARIANTS["server-with-desktop"]
    swd_entries, swd_links = derive(
        {**base_entries, "bin/future-phone-svc": "new", "app/FUTURE.bap": "new"},
        {**base_links, "bin/future-swd-alias": "bsh"}, swd_var)
    leg("叠装桌面层：install_desktop_env 与 server-with-desktop 变体完全等价",
        (ov_entries, ov_links) == (swd_entries, swd_links))
    ov_all = set(ov_entries) | set(ov_links)
    sh_all = set(sh_entries) | set(sh_links)
    leg("叠装桌面层：精确补齐 DESKTOP_ENV_LAYER 且零多余条目",
        ov_all - sh_all == set(DESKTOP_ENV_LAYER) and sh_all < ov_all)
    leg("叠装桌面层：不混入手机重型 app/*.bap 与 selftest/*",
        not any(k.startswith(("app/", "selftest/")) for k in ov_all)
        and "bin/gfxdemo" not in ov_all)
    leg("叠装桌面层：不混入 3 份多语种回落大字库",
        all(f in base_entries and f not in ov_all for f in fallback_fonts))
    expect_exit("叠装桌面层：基座缺层内条目即 loud",
                lambda: install_desktop_env(
                    {k: v for k, v in base_entries.items() if k != "bin/guifbd"},
                    base_links, sh_entries, sh_links))
    # 真实 rootfs roundtrip：重复安装幂等；完整卸载回到同一无头基座；半安装与错源拒绝。
    ov_again = install_desktop_env(base_entries, base_links, ov_entries, ov_links)
    leg("叠装桌面层：重复安装字典幂等", ov_again == (ov_entries, ov_links))
    un_entries, un_links = uninstall_desktop_env(base_entries, base_links, ov_entries, ov_links)
    leg("叠装桌面层：卸载 roundtrip 精确回到无头基座",
        (un_entries, un_links) == (sh_entries, sh_links))
    half_entries = dict(ov_entries)
    del half_entries[DESKTOP_ENV_LAYER[0]]
    expect_exit("叠装桌面层：半安装清单拒绝卸载",
                lambda: uninstall_desktop_env(base_entries, base_links, half_entries, ov_links))
    polluted_entries = dict(sh_entries)
    polluted_entries[DESKTOP_ENV_LAYER[0]] = "wrong/source"
    expect_exit("叠装桌面层：污染原生槽位拒绝叠装",
                lambda: install_desktop_env(base_entries, base_links, polluted_entries, sh_links))
    expect_exit("叠装桌面层：半安装拒绝补齐", lambda: install_desktop_env(
        base_entries, base_links, half_entries, ov_links))
    with tempfile.TemporaryDirectory() as tmp:
        bare, installed, restored = (Path(tmp) / n for n in ("base", "desktop", "restored"))
        install_receipt, uninstall_receipt = (Path(tmp) / n for n in ("install.json", "uninstall.json"))
        emit("server-headless", bare, DEFAULT_BASE)
        emit("server-with-desktop", installed, DEFAULT_BASE, bare, install_receipt)
        emit("server-headless", restored, DEFAULT_BASE, installed, uninstall_receipt)
        for path, op, added, removed in (
            (install_receipt, "install", set(DESKTOP_ENV_LAYER), set()),
            (uninstall_receipt, "uninstall", set(), set(DESKTOP_ENV_LAYER)),
        ):
            data = json.loads(path.read_text(encoding="utf-8"))
            leg(f"回执：{op} schema", data["schema"] == "berry.desktop-env.tx.v1" and data["op"] == op)
            leg(f"回执：{op} delta", set(data["added"]) == added and set(data["removed"]) == removed)
            leg(f"回执：{op} host-only", data["runtime_chain"] is False and data["assets_semantics"] == "manifest-only")
            leg(f"回执：{op} 文件摘要", data["after_manifest_sha256"] == _sha256((installed if op == "install" else restored).read_bytes())
                  and data["before_manifest_sha256"] == _sha256((bare if op == "install" else installed).read_bytes()))
        duplicate, duplicate_receipt = Path(tmp) / "duplicate", Path(tmp) / "duplicate.json"
        emit("server-with-desktop", duplicate, DEFAULT_BASE, installed, duplicate_receipt)
        duplicate_data = json.loads(duplicate_receipt.read_text(encoding="utf-8"))
        leg("回执：重复安装空 delta", duplicate_data["added"] == [] and duplicate_data["removed"] == [])
        expect_exit("回执：禁止 cli derive", lambda: emit("cli", Path(tmp) / "cli.toml", DEFAULT_BASE, None, Path(tmp) / "bad.json"))
        leg("叠装桌面层：写盘卸载逐字回归", bare.read_bytes() == restored.read_bytes())
        expect_exit("叠装桌面层：不覆盖输入", lambda: emit("server-headless", installed, DEFAULT_BASE, installed))
        installed.write_bytes(render("server-with-desktop", half_entries, ov_links))
        expect_exit("叠装桌面层：拒绝半装且保留上一件", lambda: emit("server-headless", restored, DEFAULT_BASE, installed))
        leg("叠装桌面层：失败后输出未变", bare.read_bytes() == restored.read_bytes())
    wrong_removed = dict(ov_entries)
    wrong_removed["bin/bsh"] = "wrong/native"
    expect_exit("叠装桌面层：原生组件误改拒绝卸载",
                lambda: uninstall_desktop_env(base_entries, base_links, wrong_removed, ov_links))

    watch = VARIANTS["watch"]
    watch_entries, watch_links = derive(
        {**base_entries, "bin/future-phone-svc": "new", "app/FUTURE.bap": "new"},
        {**base_links, "bin/future-watch-alias": "bsh"}, watch)
    leg("watch：仅 bsh 切到专用堆档且基座不变",
        watch_entries["bin/bsh"] == WATCH_BSH and base_entries["bin/bsh"] == STANDARD_BSH)
    try:
        derive({**base_entries, "bin/bsh": "wrong/source"}, base_links, watch)
    except SystemExit:
        leg("watch：拒绝未知 bsh 来源", True)
    else:
        leg("watch：拒绝未知 bsh 来源", False)
    watch_all = set(watch_entries) | set(watch_links)
    leg("手表：仅显式组件入包，未点名新增 ELF 与链接零滑入",
        watch_all == set(watch.anchors))
    leg("手表：bin/berry-launcher 零残留",
        "bin/berry-launcher" in base_entries and "bin/berry-launcher" not in watch_all)
    leg("手表：3 份多语种回落大字库零残留",
        all(f in base_entries and f not in watch_all for f in fallback_fonts))
    leg("手表：app/*.bap 零残留",
        any(k.startswith("app/") and k.endswith(".bap") for k in base_entries)
        and not any(k.startswith("app/") and k.endswith(".bap") for k in watch_all))
    n_base = len(base_entries) + len(base_links)
    for name, var in VARIANTS.items():
        out_entries, out_links, planned_base = plan(name, DEFAULT_BASE)
        leg(f"{name}：计划基座计数正确", planned_base == n_base)
        n_out = len(out_entries) + len(out_links)
        leg(f"{name}：非空且真减了东西", 0 < n_out < n_base)
        sources = dict(base_entries)
        if name == "watch":
            sources.update({"bin/bsh": WATCH_BSH, "bin/berry-watch-shell": WATCH_SHELL})
        if name in ("phone", "tablet"):
            sources["bin/berry-launcher"] = f"cargo-target/{name}/{LAUNCHER}"
            expect_exit(f"{name}: wrong launcher source", lambda: derive(
                {**base_entries, "bin/berry-launcher": "wrong/source"}, base_links, var))
            leg(f"{name}: explicit positive selection", set(out_entries) | set(out_links) == set(var.anchors))
        leg(f"{name}：子集不变量（形态专用壳除外）",
            all(sources.get(k) == p
                for k, p in out_entries.items())
            and all(base_links.get(k) == t for k, t in out_links.items()))
        leg(f"{name}：剔除集零残留",
            not any(excluded(k, var) for k in out_entries)
            and not any(excluded(k, var) for k in out_links))
        leg(f"{name}：锚点全在席", all(a in set(out_entries) | set(out_links) for a in var.anchors))
        # ③ 回读合法（经单一加载器）+ 确定性。
        blob_a = render(name, out_entries, out_links)
        again = derive(base_entries, base_links, var)
        leg(f"{name}：两次生成字节相同",
            blob_a == render(name, again[0], again[1]))
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "m.toml"
            p.write_bytes(blob_a)
            leg(f"{name}：回读 == 派生表（两表）", load_manifest_full(str(p)) == (out_entries, out_links))
        print(f"rootfs_variant: selftest: {name} 基座 {n_base} → {n_out} 条（含符号链接 "
              f"{len(out_links)}）")

    # ③b v4 刀3：GUI 家族负依赖门四腿。
    cli_entries, _, _ = plan("cli", DEFAULT_BASE)
    leg("家族门：真实 cli 派生零家族命中",
        not any(n in GUI_FAMILY_EXACT or n.startswith(GUI_FAMILY_PREFIX) for n in cli_entries))
    leaky = {**synth_entries, "bin/gui-leaky": "u/leaky"}
    leaky_entries, _ = derive(leaky, synth_links, v)
    try:
        check_no_gui_family(leaky_entries, "cli")
        leg("家族门：未登记 gui- 家族件漏网 loud", False)
    except SystemExit:
        leg("家族门：未登记 gui- 家族件漏网 loud", True)
    try:
        check_no_gui_family(
            {"bin/berry-launcher": "u/l"}, "cli")
        leg("家族门：家族精确名（launcher）漏网 loud", False)
    except SystemExit:
        leg("家族门：家族精确名（launcher）漏网 loud", True)
    # 豁免位：watch 的派生表带 guifbd 不炸（allow_gui=True 跳门）
    try:
        w_entries, _ = derive(base_entries, base_links, VARIANTS["watch"])
        leg("家族门：watch 豁免位生效（轻图形链不炸门）",
            "bin/guifbd" in w_entries)
    except SystemExit:
        leg("家族门：watch 豁免位生效（轻图形链不炸门）", False)
    # 正选型防误配：server-headless 锚点若撞家族模式仍 loud（门在 plan()
    # 挂于豁免位后——server-headless 未豁免故锚点误配会被门咬）
    try:
        check_no_gui_family({"bin/gui-oops": "u"}, "server-headless")
        leg("家族门：正选型锚点撞家族 loud", False)
    except SystemExit:
        leg("家族门：正选型锚点撞家族 loud", True)

    # ④ 拒面：未知变体 / 变体表陈条目 / 产出面撞引号。
    expect_exit("未知变体拒", lambda: emit("nope", Path("/tmp/_rv.toml"), DEFAULT_BASE))
    expect_exit("变体表陈精确名 loud",
                lambda: check_table({"bin/bsh": "x"}, {}, "cli",
                                    Variant(("bin/ghost",), (), ("bin/bsh",))))
    expect_exit("变体表陈前缀 loud",
                lambda: check_table({"bin/bsh": "x"}, {}, "cli",
                                    Variant((), ("nowhere/"), ("bin/bsh",))))
    expect_exit("锚点缺失 loud",
                lambda: check_table({"bin/ls": "x"}, {}, "cli",
                                    Variant((), (), ("bin/bsh",))))
    expect_exit("产出面撞引号拒", lambda: render("cli", {"bad\"name": "p"}))

    if fails:
        print(f"rootfs_variant: FAIL: selftest {fails}/{legs} 腿红")
        return 1
    print(f"rootfs_variant: selftest ok（{legs} 腿）")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="rootfs 清单变体派生器")
    ap.add_argument("variant", nargs="?", choices=sorted(VARIANTS))
    ap.add_argument("--out", help="输出清单路径（schema v1）")
    ap.add_argument("--base", default=str(DEFAULT_BASE), help="基座清单（缺省平台基座表）")
    ap.add_argument("--from-manifest", type=Path, help="核验现有服务器清单后再安装或卸载桌面层")
    ap.add_argument("--receipt", type=Path, help="写入 host-only desktop-env 事务 JSON 回执")
    ap.add_argument("--list", action="store_true", help="只列变体条目，不写文件")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()

    if a.from_manifest and (a.list or a.selftest):
        ap.error("--from-manifest 只用于写出新清单")
    if a.selftest:
        return _selftest()
    if not a.variant:
        ap.error("须给变体名（或 --selftest）")
    if a.list:
        # 只列不写：与写盘路径同一 plan（单一派生路径——两条路径不各算各的）。
        entries, symlinks, _ = plan(a.variant, Path(a.base))
        for n in sorted(set(entries) | set(symlinks)):
            print(n + ("" if n in entries else f"\t-> {symlinks[n]}"))
        return 0
    if not a.out:
        ap.error("须给 --out（或 --list）")
    n_base, n_out = emit(a.variant, Path(a.out), Path(a.base), a.from_manifest, a.receipt)
    print(f"rootfs_variant: {a.variant} ← {Path(a.base).name}：{n_base} → {n_out} 条 → {a.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
