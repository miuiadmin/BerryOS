#!/usr/bin/env python3
"""GUI F9 普通 app 边界静态守卫。

Berry Room 是每应用运行时的概念名，不是应用依赖。此工具检查普通图形应用
的构建声明与源码约束；它不授予窗口、文件或系统调用权限：

- 现役路径经 `berry-appwin` 或 `berry-sdk` 使用公开 GUI 门面；
  已退役的 `capabilities.wm=true`、`berry-room` 与 `guest-font-vmo` 均被检查；
- 数据 RPC 只能经 `berry-fsclient`，且仅限 manifest 授予 fs 能力的 app；
- app 源码不得直接调用 channel/vmar/vmo/process/handle 等 syscall 面，
  不得解析/编码 WM RPC，不得持 frame/字体固定映射、stride 或像素基元；
- `user/` 下不得恢复已退役的运行时原型和临时字体 crate，即使没有应用依赖它们；
- 启动器的运行环（`user/bins/berry-launcher/src/frameloop.rs`）不许碰 fs：fs 服务的
  通道全系统共用、同一时刻只许一个读者（两个读者 = 应答互劫），只有桌面态系统页的
  设置落盘（`on_sys_click`、`on_widget_event`）是既有例外（`check_launcher_loop_fs`）；
- 现役八个图形应用一律铺到边建窗、把系统下发的安全区交给界面库、经单源报系统栏墨色；
  不得带避让旗建窗、手写墨色位、引用启动器壳（`check_edge_to_edge`）。

P0 CanvasSurface / immersive surface 未开放；未来授权 renderer 落地时，
必须先扩展本工具的授权面（manifest surface role/mode + 独立 allowlist），
不得删除守卫绕行。
"""

from __future__ import annotations

import argparse
import re
import sys
import tempfile
try:
    import tomllib
except ImportError:
    print("gui-guard: FAIL: 需要 Python ≥3.11（标准库 tomllib）——macOS 自带的 /usr/bin/python3 是 3.9.6，"
          "用 brew python3 或别的 3.11 以上版本（仓的 Python 地板见 tools/floor-check.sh）", file=sys.stderr)
    sys.exit(1)
from pathlib import Path

KNOWN_GUI_APPS = {
    "APPDEMO",
    "SETTINGS",
    "FILES",
    "CONTACTS",
    "BROWSER",
    "PHOTOS",
    "CAMERA",
    "MMS",
    "TERMINAL",
}
RETIRED_APP_DIRS = {"berrydemo", "uitest"}
RETIRED_DEPENDENCIES = {"berry-room", "berry-nshfont"}
# 退役词零残留扫描（tools 在役面）：这三个词在 berrydemo/uitest 物理删除
# （67b9eca58）后不得再出现在任何驱动构建/冒烟/分析的现役工具里——
# product-e2e/desktop-calib/make_desktop_disk 曾整族漏改（等待已删除件的
# 标记，工具永不绿），此腿钉死防复发。豁免：本守卫自身（词表所在）与
# docs-audit.py（淘汰账文件名模式所在）与 check-public-names.py（命名体系
# §1 退役名 → 现行落点映射所在，方向 8.2）——治理件合法引用退役名。
RETIRED_TOKENS = ("berrydemo", "uitest", "berry-room", "berry-nshfont")
RETIRED_SCAN_EXEMPT = {"gui_guard.py", "docs-audit.py", "check-public-names.py"}
LEGACY_ALLOWED_DEPENDENCIES = {
    "berry-appwin", "berry-ui", "berry-gfx", "berry-fsclient",
    "berry-libc", "berry-sys", "berry-guiproto",
    "berry-locale", "berry-prefs", "berry-exec", "berry-termio",
}
SDK_ALLOWED_DEPENDENCIES = {
    "berry-sdk", "berry-ui", "berry-gfx", "berry-locale", "berry-prefs", "berry-termio",
}
COMMON_FORBIDDEN_PATTERNS: tuple[tuple[str, str], ...] = (
    ("已退役 berry-room 引用", r"\bberry_room\b"),
    ("已退役 berry-nshfont 引用", r"\bberry_nshfont\b"),
    ("像素基元 put_px", r"\bput_px\s*\("),
    ("像素基元 blend_px", r"\bblend_px\s*\("),
    ("像素基元 round_rect", r"\b(?:round_rect|fill_round_rect)\s*\("),
    ("像素基元 circle", r"\b(?:circle|fill_circle)\s*\("),
    ("像素基元 shadow", r"\b(?:shadow|draw_shadow)\s*\("),
    ("直接光栅 surface 面", r"berry_gfx::surface\b"),
    ("直接 DisplayList Clip 命令", r"\.(?:push_clip|pop_clip)\s*\("),
    ("未授权 frame buffer", r"\.(?:frame_mut)\s*\("),
)
SDK_STRICT_FORBIDDEN_PATTERNS: tuple[tuple[str, str], ...] = (
    (
        "直接 syscall 调用",
        r"\bberry_(?:channel|vmar|vmo|handle|process|object_wait|clock)"
        r"(?:_[A-Za-z0-9_]+)?\b",
    ),
    ("直接 syscall crate", r"\buse\s+berry_(?:sys|guiproto|nshfont)\b"),
    ("WM/input/present RPC 编解码", r"\b(?:encode|parse)_(?:wm|input|present)_"),
    ("GUI RPC 命名空间", r"\bgp::"),
    ("frame/字体固定映射", r"\b(?:FRAME_VA|FONT_VA)\b"),
    ("frame stride 计算", r"\bstride\b"),
    ("unsafe", r"\bunsafe\b"),
    ("动态分配", r"\balloc::"),
)


def strip_rust_comments(source: str) -> str:
    """去掉 Rust 注释，避免文档里的历史词被当代码误报。

    - 行注释整行去掉；
    - 块注释按 Rust 规则嵌套计数；
    - 字符串/char 字面量保留给禁词扫描，注释标记在字符串内不生效；
    - lifetime（`'a`）不是 char，按普通 token 处理。
    """
    out = list(source)
    i = 0
    state = "code"
    block_depth = 0
    raw_hashes = 0
    while i < len(source):
        char = source[i]
        nxt = source[i + 1] if i + 1 < len(source) else ""
        if state == "code":
            if char == "/" and nxt == "/":
                state = "line"
                out[i] = out[i + 1] = " "
                i += 2
                continue
            if char == "/" and nxt == "*":
                state = "block"
                block_depth = 1
                out[i] = out[i + 1] = " "
                i += 2
                continue
            if char == '"':
                # Rust raw/byte raw string：r" / br" / r#" / r##"…。
                # 先向前数 `"` 前的 #，再确认 r/br 前缀；终止必须是
                # `"` 后跟同数 #。内容保留给禁词扫描。
                back = i - 1
                while back >= 0 and source[back] == "#":
                    back -= 1
                has_r = back >= 0 and source[back] == "r"
                has_br = back >= 1 and source[back - 1 : back + 1] == "br"
                if has_r or has_br:
                    raw_hashes = i - 1 - back
                    state = "raw-string"
                    i += 1
                    continue
                state = "string"
                i += 1
                continue
            # 只把真实 char 字面量（'x' / '\\x'）切进 char 态；lifetime
            # `'a` 没有近距闭合单引号，仍当代码。
            if char == "'" and re.match(r"'(\\.|[^\\'])'", source[i : i + 4]):
                state = "char"
                i += 1
                continue
            i += 1
            continue
        if state == "line":
            if char == "\n":
                state = "code"
            else:
                out[i] = " "
            i += 1
            continue
        if state == "block":
            if char == "/" and nxt == "*":
                block_depth += 1
                out[i] = out[i + 1] = " "
                i += 2
                continue
            if char == "*" and nxt == "/":
                block_depth -= 1
                out[i] = out[i + 1] = " "
                i += 2
                if block_depth == 0:
                    state = "code"
                continue
            if char != "\n":
                out[i] = " "
            i += 1
            continue
        if state == "raw-string":
            if char == '"':
                end = i + 1 + raw_hashes
                if (
                    source[i + 1 : end] == "#" * raw_hashes
                    and (end >= len(source) or source[end] != "#")
                ):
                    state = "code"
                    i = end
                    continue
            i += 1
            continue
        if state == "string":
            if char == "\\" and nxt:
                i += 2
                continue
            if char == '"':
                state = "code"
            i += 1
            continue
        if state == "char":
            if char == "\\" and nxt:
                i += 2
                continue
            if char == "'":
                state = "code"
            i += 1
            continue
    if state == "block" or block_depth != 0:
        raise ValueError("未闭合块注释")
    if state not in {"code", "string", "char", "raw-string"}:
        raise ValueError("注释/字面量状态机异常")
    return "".join(out)


def read_toml(path: Path) -> dict:
    with path.open("rb") as file:
        return tomllib.load(file)


def cargo_package_name(value: object) -> str:
    """Return Cargo's canonical package spelling for identity comparisons.

    Cargo accepts hyphen and underscore spellings interchangeably when naming a
    package.  The guard must apply the retired/allowlisted package rules to
    both spellings; otherwise ``berry_room`` (or ``berry_sdk``) can hide behind
    an otherwise ordinary dependency key.
    """
    return value.replace("_", "-") if isinstance(value, str) else ""


AUTHORIZED_SURFACE_ESCAPE: set[str] = set()


def dependency_rows(cargo: dict, *, runtime_only: bool = False):
    """Read actual dependency tables, including target-specific and legacy spellings."""
    tables = [cargo] if runtime_only else [cargo, cargo.get("workspace", {})]
    targets = cargo.get("target", {})
    if isinstance(targets, dict):
        tables.extend(targets.values())
    for table in tables:
        if not isinstance(table, dict):
            continue
        for kind in ("dependencies", "build-dependencies", "dev-dependencies",
                     "build_dependencies", "dev_dependencies"):
            if runtime_only and kind != "dependencies":
                continue
            deps = table.get(kind, {})
            if not isinstance(deps, dict):
                continue
            for alias, value in deps.items():
                cfg = value if isinstance(value, dict) else {}
                actual = cfg.get("package", alias)
                yield alias, actual if isinstance(actual, str) else "<invalid package>", cfg


def retired_errors(app_id: str, cargo: dict) -> list[str]:
    errors = []
    for alias, actual, cfg in dependency_rows(cargo):
        package_names = {cargo_package_name(alias), cargo_package_name(actual)}
        retired = sorted(package_names & RETIRED_DEPENDENCIES)
        if retired:
            errors.append(f"{app_id}: 出现已退役依赖 {retired}（键 {alias}）")
        if "berry-ui" in package_names and "guest-font-vmo" in cfg.get("features", []):
            errors.append(f"{app_id}: 禁止使用已退役特性 guest-font-vmo")
    return errors


def gui_manifest_surface(manifest: dict, cargo: dict | None = None) -> str | None:
    """返回 GUI app surface 形态；None = 非 GUI app。"""
    app = manifest.get("app", {})
    capabilities = manifest.get("capabilities", {})
    if app.get("type") != "app":
        return None
    if capabilities.get("surface_escape") is True:
        return "surface-escape"
    if capabilities.get("wm") is True:
        return "retired-wm"
    legacy = False
    for alias, actual, cfg in dependency_rows(cargo or {}, runtime_only=True):
        package_names = {cargo_package_name(alias), cargo_package_name(actual)}
        if "berry-sdk" in package_names:
            defaults = cfg.get("default-features", cfg.get("default_features", True))
            if defaults is not False or "ui" in cfg.get("features", []):
                return "sdk"
        if package_names & {"berry-ui", "berry-appwin"}:
            legacy = True
    if legacy:
        return "legacy-appwin"
    return None


def check_app(app_dir: Path) -> list[str]:
    errors: list[str] = []
    manifest_path = app_dir / "manifest.toml"
    cargo_path = app_dir / "Cargo.toml"
    if not manifest_path.is_file() or not cargo_path.is_file():
        return [f"{app_dir.name}: 缺 manifest.toml 或 Cargo.toml"]

    try:
        manifest = read_toml(manifest_path)
    except (OSError, tomllib.TOMLDecodeError) as error:
        return [f"{manifest_path}: manifest 解析失败：{error}"]
    try:
        cargo = read_toml(cargo_path)
    except (OSError, tomllib.TOMLDecodeError) as error:
        return [f"{cargo_path}: Cargo.toml 解析失败：{error}"]

    app_id = str(manifest.get("app", {}).get("id", app_dir.name.upper()))
    dependencies = cargo.get("dependencies", {})
    surface = gui_manifest_surface(manifest, cargo)

    # A local alias cannot grant a package allowlist membership. Runtime
    # requirements must be satisfied by real direct packages, not build tools.
    runtime_dependency_names = {name for name, cfg in dependencies.items()
                                if not isinstance(cfg, dict) or cfg.get("package", name) == name}
    dependency_names = set()
    for alias, actual, _ in dependency_rows(cargo):
        dependency_names.update((alias, actual))
        if alias != actual:
            errors.append(f"{app_id}: GUI 直接依赖必须使用规范包名 {actual}，不能改名为 {alias}")
    uses_fs = bool(manifest.get("capabilities", {}).get("fs"))
    errors.extend(retired_errors(app_id, cargo))

    if surface == "sdk":
        unexpected = dependency_names - SDK_ALLOWED_DEPENDENCIES
        if unexpected:
            errors.append(f"{app_id}: berry-sdk 应用出现越界直接依赖 {sorted(unexpected)}")
    else:
        if "berry-appwin" not in runtime_dependency_names or "berry-ui" not in runtime_dependency_names:
            errors.append(f"{app_id}: 现役非 SDK 图形应用必须依赖 berry-appwin 与 berry-ui")
        unexpected = dependency_names - LEGACY_ALLOWED_DEPENDENCIES
        if unexpected:
            errors.append(f"{app_id}: 普通 GUI app 出现非授权直接依赖 {sorted(unexpected)}")
        if "berry-fsclient" in dependency_names and not uses_fs:
            errors.append(f"{app_id}: 未授 fs 能力却直接依赖 berry-fsclient")
        if uses_fs and not ({"berry-fsclient", "berry-libc"} & runtime_dependency_names):
            errors.append(f"{app_id}: 已授 fs 能力但缺运行时 berry-fsclient/berry-libc 数据门面")

    patterns = COMMON_FORBIDDEN_PATTERNS + (
        SDK_STRICT_FORBIDDEN_PATTERNS if surface == "sdk" else ()
    )
    source_files = sorted((app_dir / "src").rglob("*.rs")) + [app_dir / "build.rs"]
    for source in source_files:
        if not source.is_file():
            continue
        try:
            code = strip_rust_comments(source.read_text(encoding="utf-8"))
        except (OSError, UnicodeError, ValueError) as error:
            errors.append(f"{app_id}/{source.name}: 源码读取/注释解析失败：{error}")
            continue
        for label, pattern in patterns:
            if re.search(pattern, code):
                errors.append(f"{app_id}/{source.name}: 出现禁令「{label}」")

    return errors


def check_density_threshold(root: Path) -> list[str]:
    """LAYOUT-L5 §7：档位判据的字面量只能住在 berry-guiproto（`big_tier` 单源）。

    比较变量名不穷举（w/vp_w/display_w 等历史形态会漂移），直接禁
    `600/1000` 宽阈值与 `1800` 高阈值同文件共现；user/berry-guiproto/src/lib.rs
    是唯一白名单（2026-11-29 起——此前白名单写的 berry-ui/src/theme.rs 与报错
    文案里的 `Density::for_viewport` 都已随旧主题体系退役）。
    注释先经 strip_rust_comments 去除，历史说明不会误报。
    """
    errors: list[str] = []
    for source in sorted((root / "user").rglob("*.rs")):
        rel = source.relative_to(root)
        if str(rel) == "user/berry-guiproto/src/lib.rs" or "/tests/" in str(rel):
            continue
        try:
            code = strip_rust_comments(source.read_text(encoding="utf-8"))
        except (OSError, UnicodeError, ValueError) as error:
            errors.append(f"{rel}: 源码读取/注释解析失败：{error}")
            continue
        has_width = re.search(r">=\s*(?:600|1000)\b", code) is not None
        has_height = re.search(r">=\s*1800\b", code) is not None
        if has_width and has_height:
            errors.append(f"{rel}: 私有视口密度阈值必须走 berry_guiproto::big_tier")
    return errors


# 系统栏与安全区契约（2026-12-03）——现役八个图形应用的应用侧条款（docs/应用规范-v1.0.md §3.6）。
# 只扫各应用建窗的那个文件；注释先经 strip_rust_comments 去除，注释里提到旧名字不算。
EDGE_MAINS: tuple[str, ...] = tuple(
    f"user/bins/{app}/src/main.rs"
    for app in ("contacts", "files", "browser", "photos", "camera", "messages", "settings", "berry-term")
)
EDGE_APPWIN = "user/berry-appwin/src/lib.rs"
EDGE_MUSTS: tuple[tuple[str, str], ...] = (
    ("铺到边建窗", r"\b(?:AppWin::create_edge_to_edge|Gui::open_edge_to_edge)\s*\("),
    ("把安全区交给界面库", r"\.set_insets\s*\("),
    ("运行期重读安全区", r"\.take_insets\s*\("),
    ("经单源报系统栏墨色", r"\bbar_ink_bits\s*\("),
)
EDGE_BANS: tuple[tuple[str, str], ...] = (
    ("带避让旗建窗", r"\bAppWin::create\s*\("),
    ("手写系统栏墨色位", r"\bWM_(?:BAR|CREATE)_F_(?:STATUS|NAV)_DARK_INK\b"),
    ("引用启动器壳", r"\bberry_appshell\s*::"),
)


def check_edge_to_edge(root: Path) -> list[str]:
    """系统栏与安全区契约的应用侧条款（见 [`EDGE_MAINS`] 上方的注释）。

    夹具根里没有 berry-appwin（[`EDGE_APPWIN`] 不在）时只核「经 AppWin 建窗的文件」那几条，
    文件不在、不建窗都不红——别的门的夹具根里这些应用是空壳；真树上八个文件一个都不许缺、
    一个都不许不经 AppWin 建窗（不然把建窗那一句删掉就绕过了）。"""
    errors: list[str] = []
    real = (root / EDGE_APPWIN).is_file()
    for rel in EDGE_MAINS:
        target = root / rel
        if not target.is_file():
            if real:
                errors.append(f"{rel}: 系统栏与安全区契约——现役图形应用的建窗文件不在")
            continue
        try:
            code = strip_rust_comments(target.read_text(encoding="utf-8"))
        except (OSError, UnicodeError, ValueError) as error:
            errors.append(f"{rel}: 源码读取/注释解析失败：{error}")
            continue
        # 建窗两条合规路径：legacy 面经 AppWin；sdk 面经 berry-sdk::gui 的 Gui（十维 S1，
        # 建窗收编进 SDK，应用源码只出现会话类型）。
        if re.search(r"\b(?:AppWin|Gui::open_edge_to_edge)\b", code) is None:
            if real:
                errors.append(f"{rel}: 系统栏与安全区契约——现役图形应用必须经 berry-appwin 建窗或经 berry-sdk::gui 的 Gui::open_edge_to_edge 建窗")
            continue
        for label, pattern in EDGE_MUSTS:
            if re.search(pattern, code) is None:
                errors.append(f"{rel}: 系统栏与安全区契约——缺「{label}」")
        for label, pattern in EDGE_BANS:
            if re.search(pattern, code) is not None:
                errors.append(f"{rel}: 系统栏与安全区契约——出现禁令「{label}」")
    return errors


# 启动器运行环里的 fs 入口（按调用面点名，注释先剥）：appshell::conf 的读写、启动器自己的
# 三个数据面模块、fsclient 的 RPC 面、libc 的 fs 句柄与文件入口。
LAUNCHER_FS_PATTERNS: tuple[tuple[str, str], ...] = (
    ("conf 读写入口", r"\b(?:read_key|write_key)\s*\("),
    ("设置数据面", r"\bsettings_io::[A-Za-z_0-9]+\s*\("),
    ("布局数据面", r"\blayout_io::[A-Za-z_0-9]+\s*\("),
    ("黑匣子账本面", r"\bcbox_io::[A-Za-z_0-9]+\s*\("),
    ("fsclient RPC 面", r"\bberry_fsclient::"),
    ("裸 fs 句柄", r"\bfs_h\s*\(\s*\)"),
    (
        "libc 文件入口",
        r"\bberry_libc::(?:io|fs)::(?:open|openat|read|write|close|opendir|readdir|"
        r"closedir|unlink|stat|mkdir|rename)\b",
    ),
)
# 运行环里许碰 fs 的函数只有两个：桌面态系统页的设置落盘（音量滑杆的点击面 `on_sys_click` 与
# 开关类控件的组件事件面 `on_widget_event`——都是用户在启动器自己的设置页点控件才走到，既有面）。
# 别的函数——尤其应用进前台、离前台那些事件路——出现 fs 入口即红。
LAUNCHER_FS_ALLOWED_FNS = frozenset({"on_sys_click", "on_widget_event"})
LAUNCHER_LOOP = "user/bins/berry-launcher/src/frameloop.rs"


def check_launcher_loop_fs(root: Path) -> list[str]:
    """启动器的运行环（frameloop.rs）不许碰 fs。

    立门的来由（2026-11-29）：fs 服务的通道当时全系统共用一条应答队列，同一时刻只许一个读者；
    时区刀第一版让启动器在设置应用回到桌面之后读一次 SETTINGS.CFG，云桌面数据盘的拷贝上
    每次关设置卡满 90 秒（应答被 svcmgr 死亡面的排空读走）。fs 应答通道私有化之后应答各走
    各的通道，这条门不再是防互劫的唯一防线，照旧保留：帧环里的一次 fs 请求要按帽等
    （STAT、PUT、TRUNC 的帽是 90 秒），服务一慢桌面就卡住——运行环里不做文件读写。

    只扫实现（`#[cfg(test)]` 之前）；每处命中归到所在函数，函数名不在白名单即红。
    白名单是「想清楚了才扩」的面：要加函数先回答「这一处卡在 fs 的帽上时桌面会怎样」。
    """
    errors: list[str] = []
    target = root / LAUNCHER_LOOP
    if not target.is_file():
        return errors
    try:
        code = strip_rust_comments(target.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, ValueError) as error:
        return [f"{LAUNCHER_LOOP}: 源码读取/注释解析失败：{error}"]
    code = code.split("#[cfg(test)]", 1)[0]
    fns = [(m.start(), m.group(1)) for m in re.finditer(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)", code)]
    for label, pattern in LAUNCHER_FS_PATTERNS:
        for m in re.finditer(pattern, code):
            owner = next((name for pos, name in reversed(fns) if pos < m.start()), "<模块层>")
            if owner not in LAUNCHER_FS_ALLOWED_FNS:
                line = code.count("\n", 0, m.start()) + 1
                errors.append(
                    f"{LAUNCHER_LOOP}:{line}: 运行环的 {owner} 出现 fs 入口「{label}」——"
                    "运行环里的一次 fs 请求会按帽卡住桌面，启动器在应用相位不碰 fs"
                )
    return errors


# fs 应答通道私有化（2026-11-30）的形状钉：四处不许退回「共用应答队列」。
#   客户端（berry-fsclient rpc）：只在本次请求的私有应答端上收（cli），不在共用的请求端上收；
#     请求必须随行带应答端（不传空句柄数组）。
#   服务端（fsmgr）：收请求带满额的句柄缓冲；不带应答通道的请求丢弃不应答。
#   svcmgr：没有共用应答队列上的裸收（当年的 cbox_drain_stale 就是 90 秒卡死的真凶）。
#   暂存槽（fsmgr fat）：写请求一律先过判法（decide）——一次只许一个写事务，外人回忙。
#     「外人回忙」只管归 FAT 层的目标：目标不归 FAT 层的写交回 RAM 通道（回 None——槽空时
#     同一条调用本来也回 None）。两种形状都认（2026-12-10 storage-fs 改形，旧钉只认「忙即
#     回忙」把整班连坐了两趟）：旧形忙即回忙；新形先看目标归不归 FAT 层，不归回 None、
#     归则回忙。新形里回忙那一臂丢了照样红；PUT 与 TRUNC 两臂各一钉。
FS_REPLY_PINS: tuple[tuple[str, str, str, str], ...] = (
    (
        "客户端在共用的请求端上收应答",
        "user/berry-fsclient/src/rpc.rs",
        r"berry_channel_recv\(\s*h\s*,",
        "应答只在本次请求新建的私有应答端上收（rpc 里的 cli）",
    ),
    (
        "客户端的请求没带应答端",
        "user/berry-fsclient/src/rpc.rs",
        r"berry_channel_send\(\s*h\s*,\s*buf\.as_ptr\(\)\s*,\s*reqlen\s*,\s*core::ptr::null",
        "请求必须随行带本次新建的应答端（hs）",
    ),
    (
        "服务端收请求不带句柄缓冲",
        "user/bins/fsmgr/src/main.rs",
        r"berry_channel_recv\(\s*h\s*,\s*msg\.as_mut_ptr\(\)\s*,\s*&mut\s+nb\s*,\s*core::ptr::null_mut\(\)",
        "要收满额的句柄缓冲（hs），不带应答通道的请求丢弃不应答",
    ),
    (
        "svcmgr 在共用的 fs 端上裸收",
        "user/bins/svcmgr/src/main.rs",
        r"berry_channel_recv\(\s*(?:fsa|fs_a_h|fs_client)\s*,",
        "共用的 fs 端只剩请求方向，谁也不在上面收",
    ),
)
FS_REPLY_MUSTS: tuple[tuple[str, str, str], ...] = (
    ("客户端只在私有应答端上收", "user/berry-fsclient/src/rpc.rs", r"berry_channel_recv\(\s*cli\s*,"),
    ("服务端按请求形卡随行句柄的数", "user/bins/fsmgr/src/main.rs", r"if nh == 0 \|\| nh > if is_wr \{ 2 \} else \{ 1 \}"),
    ("暂存槽的写请求过判法", "user/bins/fsmgr/src/fat.rs", r"decide\(\s*self\.slot_view\(\)\s*,\s*self\.owner_alive\(\)"),
    (
        "暂存槽对活着的外人回忙",
        "user/bins/fsmgr/src/fat.rs",
        r"WAct::Busy => (?:\{\s*self\.note_busy\(&(?:n11|key)\);\s*\(StageRes::Deny\(ST_BUSY\), 0\)"
        r"|match self\.target_dir\(&key\) \{\s*Ok\(None\) => return None,\s*_ => \{"
        r"\s*self\.note_busy\(&key\);\s*\(StageRes::Deny\(ST_BUSY\), 0\)\s*\})",
    ),
    (
        "暂存槽截断对活着的外人回忙",
        "user/bins/fsmgr/src/fat.rs",
        r"WAct::Busy => (?:\{\s*self\.note_busy\(&key\);\s*\(ST_BUSY, 0\)"
        r"|match self\.target_dir\(&key\) \{\s*Ok\(None\) => return None,\s*_ => \{"
        r"\s*self\.note_busy\(&key\);\s*\(ST_BUSY, 0\)\s*\})",
    ),
)
FS_REPLY_GONE: tuple[tuple[str, str, str, str], ...] = (
    (
        "svcmgr 的陈旧应答排空回来了",
        "user/bins/svcmgr/src/main.rs",
        r"\bcbox_drain_stale\b",
        "死者的迟到应答落不进别人的队列，没有东西可排；这一把裸收会吃掉活客户端的在途应答",
    ),
)


def check_fs_reply_private(root: Path) -> list[str]:
    """fs 应答通道私有化的形状钉（见 [`FS_REPLY_PINS`] 的注释）。文件不在就跳过那一行
    （夹具根里没有这些文件）；注释先剥，注释里提到旧名字不算。"""
    errors: list[str] = []
    codes: dict[str, str] = {}

    def code_of(rel: str) -> str | None:
        if rel not in codes:
            target = root / rel
            if not target.is_file():
                codes[rel] = ""
            else:
                try:
                    codes[rel] = strip_rust_comments(target.read_text(encoding="utf-8"))
                except (OSError, UnicodeError, ValueError) as error:
                    errors.append(f"{rel}: 源码读取/注释解析失败：{error}")
                    codes[rel] = ""
        return codes[rel]

    for label, rel, pattern, why in FS_REPLY_PINS + FS_REPLY_GONE:
        code = code_of(rel)
        m = re.search(pattern, code)
        if m:
            line = code.count("\n", 0, m.start()) + 1
            errors.append(f"{rel}:{line}: fs 应答通道私有化钉——{label}；{why}")
    for label, rel, pattern in FS_REPLY_MUSTS:
        code = code_of(rel)
        if code and not re.search(pattern, code):
            errors.append(f"{rel}: fs 应答通道私有化钉——丢了「{label}」")
    return errors


def scan_root(root: Path) -> tuple[list[str], list[str]]:
    apps: list[Path] = []
    errors: list[str] = []
    seen_app_ids: set[str] = set()
    for manifest_path in sorted((root / "user" / "bins").glob("*/manifest.toml")):
        app_dir = manifest_path.parent
        if app_dir.name in RETIRED_APP_DIRS:
            continue
        cargo_path = app_dir / "Cargo.toml"
        try:
            manifest = read_toml(manifest_path)
        except (OSError, tomllib.TOMLDecodeError) as error:
            errors.append(f"{manifest_path}: manifest 解析失败：{error}")
            continue
        cargo: dict = {}
        if cargo_path.is_file():
            try:
                cargo = read_toml(cargo_path)
            except (OSError, tomllib.TOMLDecodeError) as error:
                errors.append(f"{cargo_path}: Cargo.toml 解析失败：{error}")
                continue
        surface = gui_manifest_surface(manifest, cargo)
        app_id = str(manifest.get("app", {}).get("id", app_dir.name.upper()))
        if app_id in seen_app_ids:
            errors.append(f"{manifest_path}: app id 重复/冒用 {app_id}")
            continue
        seen_app_ids.add(app_id)
        # A retired-only manifest must not disappear during GUI discovery.
        if surface is None and manifest.get("app", {}).get("type") == "app":
            errors.extend(retired_errors(app_id, cargo))
        if surface == "retired-wm":
            errors.append(f"{manifest_path}: capabilities.wm=true 已退役，改用 [ui] + berry-sdk/berry-ui")
            continue
        if surface in ("sdk", "legacy-appwin"):
            apps.append(app_dir)
        elif surface == "surface-escape":
            if app_id not in AUTHORIZED_SURFACE_ESCAPE:
                errors.append(
                    f"{manifest_path}: surface_escape 无 P1 授权 allowlist"
                )
            else:
                apps.append(app_dir)
        elif surface is not None:
            errors.append(f"{manifest_path}: 未知 surface 形态 {surface}")

    app_ids = {
        read_toml(app / "manifest.toml").get("app", {}).get("id", app.name.upper())
        for app in apps
    }
    missing_known = KNOWN_GUI_APPS - app_ids
    if missing_known:
        errors.append(f"GUI app 扫描漏掉已知普通 app：{sorted(missing_known)}")
    if len(apps) < len(KNOWN_GUI_APPS):
        errors.append(f"普通 GUI app 数量 {len(apps)} < {len(KNOWN_GUI_APPS)}")

    for app in apps:
        errors.extend(check_app(app))

    for retired in sorted(RETIRED_DEPENDENCIES):
        path = root / "user" / retired
        if path.is_symlink() or path.exists():
            errors.append(f"user/{retired} 仍存在：已退役 crate 不得恢复")
    errors.extend(check_density_threshold(root))
    errors.extend(check_launcher_loop_fs(root))
    errors.extend(check_fs_reply_private(root))
    errors.extend(check_edge_to_edge(root))
    errors.extend(check_tools_retired_words(root))

    return [str(app) for app in apps], errors


def check_tools_retired_words(root: Path) -> list[str]:
    """tools/ 在役面退役词零残留（豁免三个治理件自身）。"""
    errors: list[str] = []
    tools_dir = root / "tools"
    if not tools_dir.is_dir():
        return errors
    for path in sorted(tools_dir.iterdir()):
        if not path.is_file() or path.name in RETIRED_SCAN_EXEMPT:
            continue
        if path.suffix not in {".py", ".sh", ".toml"}:
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as error:
            errors.append(f"{path}: 读取失败：{error}")
            continue
        lowered = text.lower()
        for token in RETIRED_TOKENS:
            if token in lowered:
                errors.append(
                    f"{path}: 退役词 {token!r} 残留——退役件已于 67b9eca58 "
                    "物理删除，工具不得再等待/引用其标记或名字")
    return errors


def make_fixture(root: Path, *, valid: bool = True) -> None:
    for name, app_id in (
        ("appdemo", "APPDEMO"), ("settings", "SETTINGS"), ("files", "FILES"),
        ("contacts", "CONTACTS"), ("browser", "BROWSER"), ("photos", "PHOTOS"),
        ("camera", "CAMERA"), ("messages", "MMS"), ("berry-term", "TERMINAL"),
    ):
        app = root / "user" / "bins" / name
        (app / "src").mkdir(parents=True)
        (app / "manifest.toml").write_text(
            f'[app]\nid = "{app_id}"\ntype = "app"\n\n'
            "[capabilities]\nconsole = true\n"
            "\n[ui]\nlabel = \"X\"\n",
            encoding="utf-8",
        )
        if name == "settings":
            deps = [
                'berry-sdk = { path = "../../berry-sdk" }',
                'berry-ui = { path = "../../berry-ui", features = ["vector"] }',
            ]
        else:
            deps = [
                'berry-appwin = { path = "../../berry-appwin" }',
                'berry-gfx = { path = "../../berry-gfx" }',
                'berry-ui = { path = "../../berry-ui", features = ["vector"] }',
            ]
        if not valid:
            deps[1] = 'berry-nshfont = { path = "../../berry-nshfont" }'
        (app / "Cargo.toml").write_text(
            "[workspace]\n[dependencies]\n" + "\n".join(deps) + "\n",
            encoding="utf-8",
        )
        source = "// 历史注释允许出现 berry_channel_send / stride / put_px.\nfn main() {}\n"
        (app / "src" / "main.rs").write_text(source, encoding="utf-8")


def self_test() -> int:
    failures = 0

    def expect_error(label: str, errors: list[str]) -> None:
        nonlocal failures
        if not errors:
            print(f"gui-guard self-test FAIL: {label} 未失败")
            failures += 1

    with tempfile.TemporaryDirectory(prefix="berry-gui-guard.") as name:
        root = Path(name)
        make_fixture(root, valid=True)
        # 覆盖嵌套块注释、字符串里的 //、char 引号与历史词：
        # 这些都必须被注释/字面量状态机正确忽略，不能误报。
        (root / "user" / "bins" / "settings" / "src" / "main.rs").write_text(
            """fn x() {
                let quote = '"';
                let url = b\"berry://x//y\";
                /* 历史 berry_vmar_map /* put_px */ stride 仍在注释 */
            }
            """,
            encoding="utf-8",
        )
        _, errors = scan_root(root)
        if errors:
            print(f"gui-guard self-test FAIL: 正样本误报 {errors}")
        # 退役词扫描：正（干净过）+ 负（注入 berrydemo 必须红）。
        bad_tool = root / "tools" / "stale_wait.py"
        bad_tool.parent.mkdir(parents=True, exist_ok=True)
        bad_tool.write_text('WAIT = "BERRYDEMO up"\n', encoding="utf-8")
        _, errors = scan_root(root)
        expect_error("tools 退役词残留", errors)
        assert any("berrydemo" in error for error in errors), errors
        bad_tool.unlink()
        _, errors = scan_root(root)
        if any("退役词" in error for error in errors):
            print(f"gui-guard self-test FAIL: 清理后仍报 {errors}")
            failures += 1

    negative_cases = {
        "直接 syscall": "fn x() { let _ = berry_channel_send(1, core::ptr::null(), 0, core::ptr::null(), 0); }",
        "VMO 映射": "fn x() { let _ = berry_vmar_map(1, 0, 2, 0, &mut 0, 0, 0); }",
        "块注释绕行": "/* \" // */ fn x() { let _ = berry_vmar_map; }",
        "syscall 函数指针": "fn x() { let _f = berry_vmar_map; }",
        "stride": "fn x(stride: usize) { let _ = stride; }",
        "像素基元": "fn x() { put_px(core::ptr::null_mut(), 0, 0, 0, [0; 4]); }",
        "unsafe": "fn x() { unsafe { core::ptr::read_volatile(&0); } }",
        "直接 Clip 命令": "fn x(enc: &mut core::fmt::Formatter) { let _ = enc.push_clip(Default::default()); }",
        "已退役 frame buffer": "fn x(r: &mut x) { let _ = r.frame_mut(); }",
        "raw string # 绕行": 'const S: &str = r#"a "// b"#; fn x() { let _ = berry_vmo_create(1, 0, 0, core::ptr::null_mut()); }',
        "raw string ## 绕行": 'const S: &str = r##"x "# y // z"##; fn x() { let _ = berry_clock_read(0, core::ptr::null_mut()); }',
    }
    for label, source in negative_cases.items():
        with tempfile.TemporaryDirectory(prefix="berry-gui-guard-bad.") as name:
            root = Path(name)
            make_fixture(root, valid=True)
            (root / "user" / "bins" / "settings" / "src" / "main.rs").write_text(
                source, encoding="utf-8"
            )
            _, errors = scan_root(root)
            expect_error(label, errors)

    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-dep.") as name:
        root = Path(name)
        make_fixture(root, valid=False)
        _, errors = scan_root(root)
        expect_error("nshfont 依赖", errors)

    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-crate.") as name:
        root = Path(name)
        make_fixture(root, valid=True)
        for retired in ("berry-room", "berry-nshfont"):
            path = root / "user" / retired
            path.mkdir()
            _, errors = scan_root(root)
            expect_error(f"{retired} 无依赖目录残留", [e for e in errors if f"user/{retired} " in e])
            path.rmdir()

    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-target.") as name:
        root = Path(name)
        make_fixture(root, valid=True)
        cargo = root / "user" / "bins" / "settings" / "Cargo.toml"
        cargo.write_text(
            cargo.read_text(encoding="utf-8")
            + "\n[target.'cfg(target_os = \"none\")'.dependencies]\n"
            + 'berry-sys = { path = "../../berry-sys" }\n',
            encoding="utf-8",
        )
        _, errors = scan_root(root)
        expect_error("target-specific berry-sys 依赖", errors)

    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-nested.") as name:
        root = Path(name)
        make_fixture(root, valid=True)
        nested = root / "user" / "bins" / "settings" / "src" / "widgets"
        nested.mkdir(parents=True)
        (nested / "evil.rs").write_text("fn x() { put_px(core::ptr::null_mut(), 0, 0, 0, [0; 4]); }", encoding="utf-8")
        _, errors = scan_root(root)
        expect_error("嵌套源码像素基元", errors)

    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-surface.") as name:
        root = Path(name)
        make_fixture(root, valid=True)
        renderer = root / "user" / "bins" / "renderer"
        renderer.mkdir(parents=True)
        (renderer / "manifest.toml").write_text(
            '[app]\nid = "RENDERER"\ntype = "app"\n\n'
            "[capabilities]\nsurface_escape = true\n",
            encoding="utf-8",
        )
        _, errors = scan_root(root)
        expect_error("未授权 immersive renderer", errors)

    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-surface-id.") as name:
        root = Path(name)
        make_fixture(root, valid=True)
        spoof = root / "user/bins/spoof"
        spoof.mkdir()
        (spoof / "manifest.toml").write_text(
            '[app]\nid = "APPDEMO"\ntype = "app"\n\n'
            "[capabilities]\nconsole = true\n",
            encoding="utf-8",
        )
        _, errors = scan_root(root)
        expect_error("重复 app id 冒用 APPDEMO", errors)

    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-wm.") as name:
        root = Path(name)
        make_fixture(root, valid=True)
        manifest = root / "user/bins/settings/manifest.toml"
        manifest.write_text(
            manifest.read_text(encoding="utf-8").replace(
                "console = true",
                "console = true\nwm = true",
            ),
            encoding="utf-8",
        )
        _, errors = scan_root(root)
        expect_error("已退役 capabilities.wm=true", errors)

    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-font.") as name:
        root = Path(name)
        make_fixture(root, valid=True)
        cargo = root / "user" / "bins" / "files" / "Cargo.toml"
        cargo.write_text(
            cargo.read_text(encoding="utf-8").replace(
                'features = ["vector"]', 'features = ["guest-font-vmo"]'
            ),
            encoding="utf-8",
        )
        _, errors = scan_root(root)
        expect_error("已退役 guest-font-vmo", errors)

    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-fs.") as name:
        root = Path(name)
        make_fixture(root, valid=True)
        manifest = root / "user" / "bins" / "files" / "manifest.toml"
        manifest.write_text(
            manifest.read_text(encoding="utf-8").replace(
                "console = true", 'console = true\nfs = ["rootfs"]'
            ),
            encoding="utf-8",
        )
        _, errors = scan_root(root)
        expect_error("授 fs 但缺 fsclient", errors)

    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-buildroom.") as name:
        root = Path(name)
        make_fixture(root, valid=True)
        cargo = root / "user" / "bins" / "files" / "Cargo.toml"
        cargo.write_text(
            cargo.read_text(encoding="utf-8")
            + '[build-dependencies]\n'
            + 'berry-room = { path = "../../berry-room" }\n',
            encoding="utf-8",
        )
        _, errors = scan_root(root)
        expect_error("build 依赖冒充 berry-room", errors)

    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-identities.") as name:
        root = Path(name)
        make_fixture(root)
        extra = root / "user" / "bins" / "alias-fixture"
        extra.mkdir()
        (extra / "manifest.toml").write_text('[app]\nid="IDENTITY"\ntype="app"\n', encoding="utf-8")
        cargo = extra / "Cargo.toml"
        for table, dep, message in [
            ("dependencies", 'old = {package="berry-room",version="0.1"}', "已退役依赖"),
            # Cargo treats '-' and '_' as equivalent package spellings; the
            # retired-name gate must not let the underscore form through.
            ("dependencies", 'old = {package="berry_room",version="0.1"}', "已退役依赖"),
            ("dependencies", 'berry_room = "0.1"', "已退役依赖"),
            ("target.'cfg(unix)'.build-dependencies", 'berry-ui = {package="berry-room",version="0.1"}', "已退役依赖"),
            ("dev-dependencies", 'berry-gfx = {package="berry-nshfont",version="0.1"}', "已退役依赖"),
            ("target.'cfg(unix)'.dependencies", 'alias = {package="berry-ui",features=["guest-font-vmo"]}', "已退役特性"),
            ("dependencies", 'berry_ui = {features=["guest-font-vmo"]}', "已退役特性"),
            ("dependencies", 'alias = {package="berry-sdk",version="0.2"}', "规范包名"),
            ("dependencies", 'berry-sdk = {package="berry-sys",version="0.2"}', "越界直接依赖"),
        ]:
            cargo.write_text(f"[workspace]\n[{table}]\n{dep}\n", encoding="utf-8")
            _, errors = scan_root(root)
            expect_error(table + dep, [e for e in errors if "IDENTITY" in e and message in e])
        cargo.write_text('[dependencies]\nberry-sdk = {version="0.2",default-features=false}\n[dev-dependencies]\nberry-ui="0.2"\n', encoding="utf-8")
        _, errors = scan_root(root)
        if errors:
            failures += 1
            print("无头 SDK 被误判为 GUI", errors)
        if gui_manifest_surface(
            {"app": {"type": "app"}, "capabilities": {}},
            {"dependencies": {"berry_sdk": {}}},
        ) != "sdk":
            failures += 1
            print("Cargo 下划线 SDK 包名未进入 sdk surface")

    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-density.") as name:
        root = Path(name)
        make_fixture(root, valid=True)
        theme = root / "user" / "bins" / "berry-launcher" / "src" / "desktop.rs"
        theme.parent.mkdir(parents=True, exist_ok=True)
        theme.write_text("fn x(w: u32, h: u32) { w >= 600 && h >= 1800 }", encoding="utf-8")
        _, errors = scan_root(root)
        expect_error("私有密度阈值", errors)

    # 启动器运行环的 fs 入口门：白名单函数里的落盘过、注释里提到的不红、测试模块里的不红；
    # 别的函数里四处入口各出一条（另一函数里一处），行号指到实现里的那一行（第 9、10、11、16 行）。
    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-launcher-fs.") as name:
        root = Path(name)
        make_fixture(root, valid=True)
        loop = root / LAUNCHER_LOOP
        loop.parent.mkdir(parents=True, exist_ok=True)
        loop.write_text(
            "// settings_io::load_tz() 只许在 init 调；fs_h() 在注释里不算。\n"
            "struct H;\n"
            "impl H {\n"
            "    fn on_sys_click(&mut self) -> bool {\n"
            "        settings_io::save_settings(&x);\n"
            "        true\n"
            "    }\n"
            "    fn on_leave(&mut self) {\n"
            "        let tz = settings_io::load_tz();\n"
            "        let _ = read_key(&k);\n"
            "        let h = fs_h();\n"
            "    }\n"
            "}\n"
            "fn on_widget_event(x: &mut u8) { settings_io::save_boot(y); }\n"
            "// 名字只差后缀的不算白名单：on_widget_event_x 里的入口要红。\n"
            "fn on_widget_event_x(x: &mut u8) { let _ = read_key(&z); }\n"
            "#[cfg(test)]\n"
            "mod t { fn probe() { let _ = write_key(&k, b\"\"); } }\n",
            encoding="utf-8",
        )
        errors = check_launcher_loop_fs(root)
        labels = [e for e in errors if "运行环的 on_leave" in e]
        if len(errors) != 4 or len(labels) != 3:
            failures += 1
            print(f"launcher-fs 负样本漏判：{errors}")
        lines = sorted(int(e.split(":")[1]) for e in errors)
        if lines != [9, 10, 11, 16]:
            failures += 1
            print(f"launcher-fs 行号不对：{errors}")

    # fs 应答通道私有化钉：正样本（四个文件的现行形状）过；五类负样本各出一条——客户端在共用端上收、
    # 客户端请求不带应答端、服务端收请求不带句柄缓冲、svcmgr 在共用 fs 端上裸收、陈旧应答排空回来；
    # 再删掉一处「必须在」的形状（判法）也要红；注释里提到旧名字不红；文件不在不红。
    # 暂存槽回忙两种形状都认（2026-12-10）：旧形（忙即回忙）在上面的正样本里；新形（目标不归
    # FAT 层回 None、归则回忙）单独一个正样本，新形里回忙那一臂换成回 None 要红。
    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-fs-reply.") as name:
        root = Path(name)
        files = {
            "user/berry-fsclient/src/rpc.rs": (
                "fn rpc() {\n"
                "    let s = berry_channel_send(h, buf.as_ptr(), reqlen, hs.as_ptr(), nh);\n"
                "    let s = berry_channel_recv(cli, buf.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh_rep);\n"
                "}\n"
            ),
            "user/bins/fsmgr/src/main.rs": (
                "fn loop_() {\n"
                "    let s = berry_channel_recv(h, msg.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh);\n"
                "    if nh == 0 || nh > if is_wr { 2 } else { 1 } { continue; }\n"
                "}\n"
            ),
            "user/bins/fsmgr/src/fat.rs": (
                "fn stage_put(&mut self) {\n"
                "    let act = decide(self.slot_view(), self.owner_alive(), held, &n11[..]);\n"
                "    WAct::Busy => { self.note_busy(&n11); (StageRes::Deny(ST_BUSY), 0) }\n"
                "}\n"
                "fn stage_trunc(&mut self) {\n"
                "    WAct::Busy => { self.note_busy(&key); (ST_BUSY, 0) }\n"
                "}\n"
            ),
            "user/bins/svcmgr/src/main.rs": "fn cbox_flush(h: Handle) { let _ = fsc::get_chunk(h, p, 0, &mut b); }\n",
        }
        for rel, text in files.items():
            target = root / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(text, encoding="utf-8")
        errors = check_fs_reply_private(root)
        if errors:
            failures += 1
            print(f"fs-reply 正样本误红：{errors}")
        bad = 0
        # (文件, 原文, 改成, 应出几条)：第一个样本同时踩「禁形」与「丢了必须在」两条；第四个同时踩裸收与排空回来。
        samples = (
            ("user/berry-fsclient/src/rpc.rs", "berry_channel_recv(cli,", "berry_channel_recv(h,", 2),
            ("user/berry-fsclient/src/rpc.rs", "hs.as_ptr(), nh", "core::ptr::null(), 0", 1),
            ("user/bins/fsmgr/src/main.rs", "hs.as_mut_ptr(), &mut nh", "core::ptr::null_mut(), &mut nh", 1),
            (
                "user/bins/svcmgr/src/main.rs",
                "fn cbox_flush(h: Handle) {",
                "fn cbox_drain_stale(h: Handle) { berry_channel_recv(fsa, p, &mut n, x, &mut k); }\nfn cbox_flush(h: Handle) {",
                2,
            ),
            ("user/bins/fsmgr/src/fat.rs", "decide(self.slot_view(), self.owner_alive(),", "decide(None, true,", 1),
        )
        for rel, old, new, want in samples:
            target = root / rel
            keep = target.read_text(encoding="utf-8")
            assert old in keep, (rel, old)
            target.write_text(keep.replace(old, new), encoding="utf-8")
            errors = check_fs_reply_private(root)
            if len(errors) != want:
                failures += 1
                print(f"fs-reply 负样本漏判（{rel}，应 {want} 条）：{errors}")
            bad += len(errors)
            target.write_text(keep, encoding="utf-8")
        if bad != 7:
            failures += 1
            print(f"fs-reply 负样本合计不对：{bad}（应 7）")
        # 新形正样本：目标不归 FAT 层回 None、归则回忙——PUT 与 TRUNC 两臂都过（中间夹注释）。
        fat = root / "user/bins/fsmgr/src/fat.rs"
        new_form = (
            "fn stage_put(&mut self) {\n"
            "    let act = decide(self.slot_view(), self.owner_alive(), held, &n11[..]);\n"
            "    WAct::Busy => match self.target_dir(&key) {\n"
            "        // 不归 FAT 层：交回 RAM 通道，不看槽的脸色。\n"
            "        Ok(None) => return None,\n"
            "        // 归 FAT 层，或走查读不出来：回忙。\n"
            "        _ => {\n"
            "            self.note_busy(&key);\n"
            "            (StageRes::Deny(ST_BUSY), 0)\n"
            "        }\n"
            "    },\n"
            "}\n"
            "fn stage_trunc(&mut self) {\n"
            "    WAct::Busy => match self.target_dir(&key) {\n"
            "        Ok(None) => return None,\n"
            "        _ => {\n"
            "            self.note_busy(&key);\n"
            "            (ST_BUSY, 0)\n"
            "        }\n"
            "    },\n"
            "}\n"
        )
        fat.write_text(new_form, encoding="utf-8")
        errors = check_fs_reply_private(root)
        if errors:
            failures += 1
            print(f"fs-reply 新形正样本误红：{errors}")
        # 新形里回忙那一臂丢了（归 FAT 层的也回 None）：PUT 一条；TRUNC 那一臂同样要红。
        for old, want in (
            ("self.note_busy(&key);\n            (StageRes::Deny(ST_BUSY), 0)", "暂存槽对活着的外人回忙"),
            ("self.note_busy(&key);\n            (ST_BUSY, 0)", "暂存槽截断对活着的外人回忙"),
        ):
            assert old in new_form, old
            fat.write_text(new_form.replace(old, "return None;"), encoding="utf-8")
            errors = check_fs_reply_private(root)
            if len(errors) != 1 or want not in errors[0]:
                failures += 1
                print(f"fs-reply 新形负样本漏判（应 1 条「{want}」）：{errors}")
        fat.write_text(files["user/bins/fsmgr/src/fat.rs"], encoding="utf-8")
        # 注释里提到旧名字不红；文件不在不红（夹具根里可以没有这些文件）。
        (root / "user/bins/svcmgr/src/main.rs").write_text(
            "// 当年的 cbox_drain_stale 已删\nfn cbox_flush(h: Handle) {}\n", encoding="utf-8"
        )
        (root / "user/berry-fsclient/src/rpc.rs").unlink()
        errors = check_fs_reply_private(root)
        if errors:
            failures += 1
            print(f"fs-reply 注释与缺文件的面不对：{errors}")

    # 系统栏与安全区契约的应用侧条款：八个文件的真树形状全过（注释里提到避让旗建窗与手写墨色位不红）；
    # 七类负样本各出应有的条数（带避让旗建窗那一条同时缺了铺到边建窗，出两条）；真树上文件不在、
    # 不经 AppWin 建窗各红一条；夹具根（没有 berry-appwin）里文件不在、空壳都不红。
    with tempfile.TemporaryDirectory(prefix="berry-gui-guard-edge.") as name:
        root = Path(name)
        appwin = root / EDGE_APPWIN

        def edge_src(create="create_edge_to_edge", insets="ui.set_insets(ins);",
                     take="if let Some(i) = win.take_insets() { ui.set_insets(i); }",
                     ink="let ink = AppWin::bar_ink_bits(true);", extra=""):
            return (
                "fn main() {\n"
                f"    let win = AppWin::{create}(hw, w, h, now(), rpc, ink).unwrap();\n"
                f"    {ink}\n    {insets}\n    {take}\n{extra}}}\n"
            )

        for rel in EDGE_MAINS:
            target = root / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(
                "// 当年带避让旗建窗：AppWin::create(hw, w, h, now(), rpc)，还手写 gp::WM_BAR_F_STATUS_DARK_INK。\n"
                + edge_src(),
                encoding="utf-8",
            )
        errors = check_edge_to_edge(root)
        if errors:
            failures += 1
            print(f"edge 正样本误红：{errors}")
        main = root / "user/bins/settings/src/main.rs"
        samples = (
            ("带避让旗建窗", edge_src(create="create"), 2),
            ("缺交安全区", edge_src(insets="", take="if let Some(i) = win.take_insets() {}"), 1),
            ("缺运行期重读", edge_src(take=""), 1),
            ("缺经单源报墨色", edge_src(ink="let ink = 0;"), 1),
            ("手写墨色位", edge_src(extra="    let k = gp::WM_BAR_F_STATUS_DARK_INK | gp::WM_BAR_F_NAV_DARK_INK;\n"), 1),
            ("引用启动器壳", edge_src(extra="    let h = berry_appshell::scene::STATUS_H;\n"), 1),
        )
        total = 0
        for label, text, want in samples:
            main.write_text(text, encoding="utf-8")
            errors = check_edge_to_edge(root)
            if len(errors) != want:
                failures += 1
                print(f"edge 负样本漏判（{label}，应 {want} 条）：{errors}")
            total += len(errors)
        if total != 7:
            failures += 1
            print(f"edge 负样本合计不对：{total}（应 7）")
        # SDK 面合规形态（十维 S1：建窗与墨色经 berry-sdk::gui 收编，应用源码只出现会话类型）：必须不红。
        main.write_text(
            "let mut gui = Gui::open_edge_to_edge(session::bar_ink_bits(light)).unwrap();\n"
            "ui.set_insets(ins);\nif let Some(i) = gui.take_insets() { ui.set_insets(i); }\n",
            encoding="utf-8",
        )
        errors = check_edge_to_edge(root)
        if errors:
            failures += 1
            print(f"edge SDK 面正样本误红：{errors}")
        main.write_text(edge_src(), encoding="utf-8")
        # 夹具根：文件不在、空壳都不红。
        (root / "user/bins/camera/src/main.rs").unlink()
        (root / "user/bins/files/src/main.rs").write_text("fn main() {}\n", encoding="utf-8")
        errors = check_edge_to_edge(root)
        if errors:
            failures += 1
            print(f"edge 夹具根误红：{errors}")
        # 真树：同样的两处各红一条，补回去全绿。
        appwin.parent.mkdir(parents=True, exist_ok=True)
        appwin.write_text("", encoding="utf-8")
        errors = check_edge_to_edge(root)
        if len(errors) != 2 or not all("建窗文件不在" in e or "必须经 berry-appwin 建窗" in e for e in errors):
            failures += 1
            print(f"edge 真树缺文件与空壳的面不对：{errors}")
        (root / "user/bins/camera/src/main.rs").write_text(edge_src(), encoding="utf-8")
        (root / "user/bins/files/src/main.rs").write_text(edge_src(), encoding="utf-8")
        errors = check_edge_to_edge(root)
        if errors:
            failures += 1
            print(f"edge 真树正样本误红：{errors}")

    if failures:
        return 1
    print("gui-guard self-test: 正样本 + 依赖身份对拍 + 22 类负样本 fail closed 全绿；启动器运行环 fs 入口门 4 类负样本；fs 应答通道私有化钉 5 类负样本 + 暂存槽回忙新形 2 类；系统栏与安全区契约 7 类负样本")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--surface", type=Path, metavar="APP_DIR",
                        help="只读查询 mkapp 打包面（SDK 图形应用 sdk，其余现役应用 legacy）")
    parser.add_argument(
        "--edge", action="store_true",
        help="只扫真树上的系统栏与安全区契约（现役八个图形应用的建窗文件），不跑上面那套普通 app 边界",
    )
    args = parser.parse_args()
    if args.surface is not None:
        try:
            manifest = read_toml(args.surface / "manifest.toml")
            cargo = read_toml(args.surface / "Cargo.toml")
            surface = gui_manifest_surface(manifest, cargo)
        except (OSError, ValueError, TypeError, AttributeError) as error:
            parser.error(f"{args.surface}: 分面读取失败：{error}")
        if manifest.get("app", {}).get("type") != "app" or surface not in ("sdk", "legacy-appwin", None):
            parser.error(f"{args.surface}: 非现役应用面 {surface}")
        print("sdk" if surface == "sdk" else "legacy")
        return 0
    if args.self_test:
        return self_test()
    if args.edge:
        errors = check_edge_to_edge(args.root)
        if errors:
            print("gui-guard edge: FAIL")
            for error in errors:
                print(f"  {error}")
            return 1
        print(f"gui-guard edge: PASS（{len(EDGE_MAINS)} 个现役图形应用全部铺到边建窗、交安全区、运行期重读、经单源报系统栏墨色）")
        return 0

    apps, errors = scan_root(args.root)
    if errors:
        print("gui-guard: FAIL")
        for error in errors:
            print(f"  {error}")
        return 1
    print(f"gui-guard: PASS（{len(apps)} 个现役 GUI app 全检通过；berry-room/nshfont/wm=true 已退役拦截）")
    for app in apps:
        print(f"  {app}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
