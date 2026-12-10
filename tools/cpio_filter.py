#!/usr/bin/env python3
"""cpio_filter——mkcpio newc 归档的确定性 marker 移除/追加。

用法：
cpio_filter.py <in.cpio> <out.cpio> --remove <name> [--add <name>=<file>]...
cpio_filter.py --selftest

产品桌面镜像与 GUI8 验证镜像共享同一套 rootfs 条目；验证镜像携带
`probe.on`，svcmgr 只在该条目在场时执行串行 app boot-probe 批。GPU2 诊断
镜像在同一产物上追加 `gpuhdi.on`。CLI/GUI 分离冒烟（tools/smoke-cli.sh 腿
guioff）经 `--add etc/boot-params.toml=<file>` 往完整 rootfs 投放启动参数件
（2026-12-03 起追加名可带目录段）。本工具按 mkcpio X-3c 的 4096B 条目垫料解析，并只经 `mkcpio.build_archive`
单编码器重发射，不做第二套 newc 编码逻辑。重复 remove marker 全移除；
追加名如已存在则 loud 拒绝，防静默改写。
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

from mkcpio import (
    CPIO_PAD,
    MODE_REG,
    MODE_SYMLINK,
    build_archive,
    build_archive_with_modes,
)


HEADER_SIZE = 110
MAGIC = b"070701"
TRAILER = b"TRAILER!!!"


class FilterError(RuntimeError):
    """输入不是本工具支持的 mkcpio newc 形态。"""


def _hex_field(header: bytes, index: int) -> int:
    start = 6 + index * 8
    raw = header[start : start + 8]
    if len(raw) != 8:
        raise FilterError("truncated cpio header")
    try:
        return int(raw, 16)
    except ValueError as error:
        raise FilterError("bad cpio hex field") from error


def parse_entries_typed(blob: bytes) -> list[tuple[bytes, bytes, int]]:
    """解析 mkcpio 生成的定值 newc 流（保留每条 POSIX mode，含符号链接条目）。"""
    items: list[tuple[bytes, bytes, int]] = []
    pos = 0
    trailer_seen = False
    while pos < len(blob):
        if trailer_seen:
            raise FilterError("bytes after cpio trailer")
        header = blob[pos : pos + HEADER_SIZE]
        if len(header) != HEADER_SIZE or header[:6] != MAGIC:
            raise FilterError("bad cpio header")
        mode = _hex_field(header, 1)
        size = _hex_field(header, 6)
        namesize = _hex_field(header, 11)
        name_start = pos + HEADER_SIZE
        name_end = name_start + namesize
        if namesize == 0 or name_end > len(blob) or blob[name_end - 1] != 0:
            raise FilterError("bad cpio name")
        name = bytes(blob[name_start : name_end - 1])
        header_end = name_end - pos
        data_start = pos + (header_end + CPIO_PAD - 1) // CPIO_PAD * CPIO_PAD
        data_end = data_start + size
        if data_end > len(blob):
            raise FilterError("truncated cpio data")
        if name == TRAILER:
            if size != 0:
                raise FilterError("nonempty cpio trailer")
            trailer_seen = True
            break
        items.append((name, bytes(blob[data_start:data_end]), mode))
        pos = (data_end + CPIO_PAD - 1) // CPIO_PAD * CPIO_PAD
    if not trailer_seen:
        raise FilterError("missing cpio trailer")
    return items


def parse_entries(blob: bytes) -> list[tuple[bytes, bytes]]:
    """`parse_entries_typed` 的 `(name, data)` 投影（既有消费面零改动）。"""
    return [(name, data) for name, data, _mode in parse_entries_typed(blob)]


# 十维整顿方向 4：纯无头命令行基座零 GUI 正向闭包剔除清单（与 tools/rootfs-manifest.toml 对齐）。
GUI_CLOSURE_ENTRIES: frozenset[bytes] = frozenset({
    b"bin/guifbd",
    b"bin/gui-wmd",
    b"bin/gui-inputd",
    b"bin/berry-launcher",
    b"bin/gfxdemo",
    b"font/BerrySansSC-Regular.otf",
    b"font/NotoSans-Fallback-Regular.ttf",
    b"font/NotoSansArabic-Regular.ttf",
    b"font/NotoSansHebrew-Regular.ttf",
    b"symbols/BerrySymbols-Regular.bin",
    b"app/APPDEMO.bap",
    b"app/BROWSER.bap",
    b"app/CAMERA.bap",
    b"app/CONTACTS.bap",
    b"app/FILES.bap",
    b"app/MMS.bap",
    b"app/PHOTOS.bap",
    b"app/SETTINGS.bap",
    b"app/TERMINAL.bap",
})


def filter_entries(blob: bytes, removes: set[bytes] | frozenset[bytes]) -> tuple[bytes, int]:
    """批量移除全部 `removes` 条目；保留其余条目顺序、mode（含符号链接）与 payload。"""
    items = parse_entries_typed(blob)
    kept = [(name, data, mode) for name, data, mode in items if name not in removes]
    return build_archive_with_modes(kept), len(items) - len(kept)


def filter_archive(blob: bytes, remove: bytes) -> tuple[bytes, int]:
    """移除全部 `remove` 条目；重编码保持其余条目顺序、mode（含符号链接）与 payload 不变。"""
    return filter_entries(blob, {remove})


def strip_gui_archive(blob: bytes) -> tuple[bytes, int]:
    """剔除全部 GUI 守护进程、字库、符号包与图形 `.bap`，输出纯无头命令行 rootfs。"""
    return filter_entries(blob, GUI_CLOSURE_ENTRIES)


def check_add_name(name: bytes) -> None:
    """追加名规则：非空、无 NUL；可带目录段（`etc/boot-params.toml` 形），但须是
    规范相对名——禁绝对路径、禁空段、禁 `.`/`..` 段（客机侧 cpio 定址查找只认
    规范名，带遍历段的名字永远查不到 = 静默丢件，不如 loud 拒）。"""
    if not name or b"\0" in name:
        raise FilterError(f"bad add name: {name!r}")
    if name.startswith(b"/"):
        raise FilterError(f"bad add name (absolute): {name!r}")
    for seg in name.split(b"/"):
        if seg in (b"", b".", b".."):
            raise FilterError(f"bad add name (non-canonical): {name!r}")


def add_entries(
    blob: bytes, additions: list[tuple[bytes, Path]]
) -> tuple[bytes, int]:
    """按声明顺序追加普通文件条目（保留既有条目的 mode）；同名已存在 / 文件缺失 loud 拒绝。"""
    items = parse_entries_typed(blob)
    names = {name for name, _, _ in items}
    appended: list[tuple[bytes, bytes, int]] = []
    for name, path in additions:
        check_add_name(name)
        if name in names:
            raise FilterError(f"duplicate add name: {name!r}")
        data = path.read_bytes()
        appended.append((name, data, MODE_REG))
        names.add(name)
    return build_archive_with_modes(items + appended), len(appended)


def selftest() -> int:
    original = build_archive_with_modes(
        [
            (b"probe.on", b"verify\n", MODE_REG),
            (b"bin/uubox", b"abc", MODE_REG),
            (b"bin/ls", b"uubox", MODE_SYMLINK),
            (b"z", b"", MODE_REG),
        ]
    )
    filtered, removed = filter_archive(original, b"probe.on")
    if removed != 1:
        raise FilterError("selftest remove count")
    typed = {n: (d, m) for n, d, m in parse_entries_typed(filtered)}
    if typed != {
        b"bin/uubox": (b"abc", MODE_REG),
        b"bin/ls": (b"uubox", MODE_SYMLINK),
        b"z": (b"", MODE_REG),
    }:
        raise FilterError("selftest entries/modes")
    unchanged, removed = filter_archive(filtered, b"probe.on")
    if removed != 0 or unchanged != filtered:
        raise FilterError("selftest absent marker")
    # selftest 内建临时文件，避免依赖仓外路径；CLI 真实文件面由 GPU2 镜像门覆盖。
    import tempfile
    with tempfile.TemporaryDirectory() as tmp:
        marker = Path(tmp) / "gpuhdi.on"
        marker.write_bytes(b"gpu2\n")
        added, n = add_entries(filtered, [(b"gpuhdi.on", marker)])
        added_typed = {nm: (dt, md) for nm, dt, md in parse_entries_typed(added)}
        if (
            n != 1
            or added_typed.get(b"gpuhdi.on") != (b"gpu2\n", MODE_REG)
            or added_typed.get(b"bin/ls") != (b"uubox", MODE_SYMLINK)
        ):
            raise FilterError("selftest add entry / symlink preservation")
        try:
            add_entries(added, [(b"gpuhdi.on", marker)])
        except FilterError:
            pass
        else:
            raise FilterError("selftest duplicate add must fail")
        # 目录限定名（smoke-cli 腿 guioff 投放面）：正例一条 + 非规范形拒面
        # （绝对 / 空段 / `.` 段 / `..` 段 / NUL / 空）。
        params = Path(tmp) / "boot-params.toml"
        params.write_bytes(b"schema = 1\ngui = false\n")
        nested, n = add_entries(filtered, [(b"etc/boot-params.toml", params)])
        if n != 1 or dict(parse_entries(nested)).get(b"etc/boot-params.toml") != b"schema = 1\ngui = false\n":
            raise FilterError("selftest nested add entry")
        # 追加后原条目原序、原字节、原 mode（只追加不改写）——与追加前的
        # `filtered` 逐条对拍，不写死夹具里的名字。
        if parse_entries_typed(nested)[: len(parse_entries_typed(filtered))] != parse_entries_typed(filtered):
            raise FilterError("selftest nested add keeps order")
        for bad in (b"/abs", b"a//b", b"a/./b", b"a/../b", b"..", b"a\x00b", b""):
            try:
                add_entries(filtered, [(bad, params)])
            except FilterError:
                pass
            else:
                raise FilterError(f"selftest bad add name must fail: {bad!r}")

    # 十维整顿方向 4：--strip-gui 纯无头零 GUI 正向闭包剔除自检
    gui_mix = build_archive_with_modes(
        [
            (b"bin/bsh", b"sh", MODE_REG),
            (b"bin/berryctl", b"ctl", MODE_REG),
            (b"bin/uubox", b"uu", MODE_REG),
            (b"bin/ls", b"uubox", MODE_SYMLINK),
            (b"app/APPQUIET.bap", b"quiet", MODE_REG),
            (b"bin/guifbd", b"fb", MODE_REG),
            (b"bin/gui-wmd", b"wm", MODE_REG),
            (b"bin/berry-launcher", b"lnch", MODE_REG),
            (b"font/BerrySansSC-Regular.otf", b"ttf", MODE_REG),
            (b"symbols/BerrySymbols-Regular.bin", b"sym", MODE_REG),
            (b"app/SETTINGS.bap", b"set", MODE_REG),
        ]
    )
    headless_blob, stripped = strip_gui_archive(gui_mix)
    headless_names = {nm for nm, _, _ in parse_entries_typed(headless_blob)}
    if stripped != 6 or headless_names != {
        b"bin/bsh",
        b"bin/berryctl",
        b"bin/uubox",
        b"bin/ls",
        b"app/APPQUIET.bap",
    }:
        raise FilterError(f"selftest strip_gui mismatch: stripped={stripped} names={headless_names!r}")
    print("cpio-filter: selftest ok")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("input", nargs="?", type=Path)
    ap.add_argument("output", nargs="?", type=Path)
    ap.add_argument("--remove", action="append", default=[], metavar="NAME")
    ap.add_argument("--strip-gui", action="store_true", help="剔除全套 GUI 服务/字库/符号/图形应用，产纯无头基座")
    ap.add_argument("--add", action="append", default=[], metavar="NAME=FILE")
    ap.add_argument("--selftest", action="store_true")
    args = ap.parse_args(argv)

    if args.selftest:
        return selftest()
    if args.input is None or args.output is None:
        ap.error("input and output are required without --selftest")
    if not args.remove and not args.strip_gui and not args.add:
        ap.error("at least one --remove, --strip-gui, or --add is required")
    blob = args.input.read_bytes()
    removed = 0
    remove_set: set[bytes] = {r.encode() for r in args.remove}
    if args.strip_gui:
        remove_set.update(GUI_CLOSURE_ENTRIES)
    if remove_set:
        blob, removed = filter_entries(blob, remove_set)
    additions: list[tuple[bytes, Path]] = []
    for spec in args.add:
        try:
            name, path = spec.split("=", 1)
        except ValueError as error:
            raise FilterError(f"bad --add spec: {spec!r}") from error
        additions.append((name.encode(), Path(path)))
    added = 0
    if additions:
        blob, added = add_entries(blob, additions)
    args.output.write_bytes(blob)
    print(
        f"cpio-filter: {args.input} -> {args.output} "
        f"removed={removed} added={added} bytes={len(blob)}"
    )
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except FilterError as error:
        print(f"cpio-filter: FAIL: {error}", file=sys.stderr)
        raise SystemExit(1)
