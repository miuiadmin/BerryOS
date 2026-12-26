#!/usr/bin/env python3
"""release_notes.py —— 发布说明（GitHub Release 正文）人话门与模板。

标准：docs/版本管理标准v1.0.md §3.2「发布说明」。
面向用户正文必须依次含四节，每节至少一条 `- ` 条目：
  ## 新功能
  ## 修复
  ## 性能与稳定性
  ## 兼容性与已知限制
其后可接「## 下载」「## 启动配置与验证环境」等面向用户小节。
内部工程内容放进 <details><summary>内部工程变更</summary>…</details>，不计入人话检查。

用法：
  python3 -B tools/release_notes.py --check releases/notes/v0.2.1-beta.17.md
  python3 -B tools/release_notes.py --check-all
  python3 -B tools/release_notes.py --template 0.2.1-beta.18
  python3 -B tools/release_notes.py --self-test
"""
from __future__ import annotations

import argparse
from pathlib import Path
import re
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
NOTES_DIR = ROOT / "releases" / "notes"

SECTIONS = ("## 新功能", "## 修复", "## 性能与稳定性", "## 兼容性与已知限制")

# 面向用户正文禁用的内部过程语（内部工程折叠块内不受限）。
BANNED = (
    ("方向编号", re.compile(r"方向\s*[0-9０-９]")),
    ("train", re.compile(r"\btrain\b", re.IGNORECASE)),
    ("门禁", re.compile(r"门禁")),
    ("台账", re.compile(r"台账")),
    ("切片", re.compile(r"切片")),
    ("轮次", re.compile(r"轮次")),
    ("PR 号", re.compile(r"\bPR\b", re.IGNORECASE)),
    ("#编号", re.compile(r"#[0-9]+")),
    ("提交哈希", re.compile(r"\b[0-9a-f]{12,40}\b")),
)

TITLE_RE = re.compile(r"^BerryOS\s+([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)\s+发布说明$")
DETAILS_RE = re.compile(r"<details>(.*?)</details>", re.DOTALL)
INTERNAL_SUMMARY = "<summary>内部工程变更</summary>"
FILENAME_RE = re.compile(r"^v([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)\.md$")


def strip_internal(text: str) -> tuple[str, int]:
    """把「内部工程变更」折叠块替换为空行；返回 (面向用户文本, 内部块数)。"""
    if len(re.findall(r"<details>", text)) != len(re.findall(r"</details>", text)):
        raise ValueError("details 标签不配对")
    kept: list[str] = []
    pos = 0
    internal = 0
    for match in DETAILS_RE.finditer(text):
        kept.append(text[pos:match.start()])
        if INTERNAL_SUMMARY in match.group(1):
            internal += 1
            kept.append("\n")
        else:
            kept.append(match.group(0))
        pos = match.end()
    kept.append(text[pos:])
    return "".join(kept), internal


def check_text(text: str, version: str | None = None) -> list[str]:
    issues: list[str] = []
    first = next((line.strip() for line in text.splitlines() if line.strip()), "")
    title = TITLE_RE.match(first)
    if title is None:
        issues.append("首行须为 'BerryOS <版本> 发布说明'")
    elif version is not None and title.group(1) != version:
        issues.append(f"首行版本 {title.group(1)!r} 与期望 {version!r} 不符")
    try:
        user_text, _ = strip_internal(text)
    except ValueError as exc:
        issues.append(str(exc))
        user_text = text
    user_lines = user_text.splitlines()
    headings: list[tuple[str, int]] = [
        (line.strip(), idx) for idx, line in enumerate(user_lines) if line.startswith("## ")
    ]
    found = [heading for heading, _ in headings]
    if found[:len(SECTIONS)] != list(SECTIONS):
        issues.append("面向用户正文前四节须依次为：" + " / ".join(SECTIONS)
                      + f"（实得 {found[:len(SECTIONS)]}）")
    for required in SECTIONS:
        if found.count(required) != 1:
            issues.append(f"小节「{required}」应恰出现一次（实得 {found.count(required)} 次）")
    for pos, (heading, line_idx) in enumerate(headings):
        if heading not in SECTIONS:
            continue
        end = headings[pos + 1][1] if pos + 1 < len(headings) else len(user_lines)
        body = user_lines[line_idx + 1:end]
        if not any(re.match(r"^\s*- \S", line) for line in body):
            issues.append(f"小节「{heading}」至少要有一条 '- ' 条目")
    for name, pattern in BANNED:
        match = pattern.search(user_text)
        if match:
            issues.append(f"面向用户正文出现内部用语（{name}）：{match.group(0)!r}")
    return issues


def check_file(path: Path) -> list[str]:
    issues: list[str] = []
    name = path.name
    match = FILENAME_RE.fullmatch(name)
    if match is None:
        issues.append("文件名须为 v<版本>.md")
        version = None
    else:
        version = match.group(1)
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as exc:
        return issues + [f"读不出：{exc}"]
    return issues + check_text(text, version)


def check_all(notes_dir: Path = NOTES_DIR) -> list[str]:
    if not notes_dir.is_dir():
        return [f"缺少目录：{notes_dir}"]
    paths = sorted(notes_dir.glob("v*.md"))
    if not paths:
        return [f"{notes_dir} 下没有发布说明"]
    issues: list[str] = []
    for path in paths:
        issues.extend(f"{path.name}: {issue}" for issue in check_file(path))
    return issues


def template(version: str) -> str:
    return f"""BerryOS {version} 发布说明

本版……（一句话说清用户能感知的变化）。

## 新功能

- ……

## 修复

- ……

## 性能与稳定性

- 本版无面向用户的性能优化或稳定性专项。

## 兼容性与已知限制

- ……

## 下载

- [ARM64 Desktop · 桌面](https://github.com/miuiadmin/BerryOS/releases/download/v{version}/berryos-{version}-desktop-arm64.img) · [SHA256](https://github.com/miuiadmin/BerryOS/releases/download/v{version}/berryos-{version}-desktop-arm64.sha256)

<details>
<summary>内部工程变更</summary>

- 内部门禁、台账、切片、方向编号与提交在此登记，不进面向用户正文。

</details>
"""


def self_test() -> int:
    good = template("0.2.1-beta.99")
    legs: list[tuple[str, bool, str]] = []

    def leg(name: str, ok: bool, detail: str = "") -> None:
        legs.append((name, ok, detail))

    issues = check_text(good, "0.2.1-beta.99")
    leg("模板本身过检", issues == [], "; ".join(issues))

    def mutate(old: str, new: str) -> str:
        assert old in good, old
        return good.replace(old, new, 1)

    leg("缺一节即红",
        bool(check_text(mutate("## 性能与稳定性\n\n- 本版无面向用户的性能优化或稳定性专项。\n\n", ""))),
        "缺性能节应报")
    swapped = good.replace("## 新功能", "## TMP", 1).replace("## 修复", "## 新功能", 1) \
                  .replace("## TMP", "## 修复", 1)
    leg("顺序错即红",
        any("前四节须依次" in issue for issue in check_text(swapped)), "换序应报")
    leg("空节即红",
        any("至少要有一条" in issue for issue in check_text(mutate("- ……\n", ""))),
        "修复节无条目应报")
    for phrase, label in (("方向 8.2", "方向编号"), ("train(b)", "train"),
                          ("门禁补齐", "门禁"), ("台账同步", "台账"),
                          ("切片落地", "切片"), ("轮次记录", "轮次"),
                          ("PR #123", "PR"), ("#456", "#编号"),
                          ("提交 0123456789ab", "提交哈希")):
        bad = mutate("- ……\n", f"- {phrase}\n")
        leg(f"面向用户正文禁「{label}」",
            any(label in issue for issue in check_text(bad)), phrase)
    internal_ok = mutate("- 内部门禁、台账、切片、方向编号与提交在此登记，不进面向用户正文。",
                         "- 方向 8.2 / train(b) / 门禁 / 台账 / 切片 / PR #123 / deadbeef0123 都在这里。")
    leg("内部工程折叠块容忍行话", check_text(internal_ok, "0.2.1-beta.99") == [],
        "; ".join(check_text(internal_ok, "0.2.1-beta.99")))
    leg("版本不符即红",
        any("与期望" in issue for issue in check_text(good, "0.2.1-beta.98")), "版本比对")
    leg("首行形态错即红",
        any("首行须为" in issue for issue in check_text("发布说明\n" + good)), "首行")
    leg("details 不配对即红",
        any("details 标签" in issue for issue in check_text(good.replace("</details>", ""))),
        "未闭合")
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        good_path = root / "v0.2.1-beta.99.md"
        good_path.write_text(good, encoding="utf-8")
        leg("合法文件过检", check_file(good_path) == [], "; ".join(check_file(good_path)))
        bad_name = root / "latest.md"
        bad_name.write_text(good, encoding="utf-8")
        leg("文件名不合形态即红",
            any("文件名须为" in issue for issue in check_file(bad_name)), "latest.md")
        bad_path = root / "v0.2.1-beta.99.md"
        bad_path.write_text(good.replace("- ……\n", "- 方向 7.3 切片\n", 1), encoding="utf-8")
        leg("文件名版本与正文一致仍按内容拒",
            any("方向编号" in issue for issue in check_file(bad_path)), "方向 7.3")
    failed = [name for name, ok, _ in legs if not ok]
    for name, ok, detail in legs:
        print(f"release_notes selftest {'ok' if ok else 'FAIL'}: {name}"
              + (f"（{detail}）" if not ok and detail else ""))
    if failed:
        print(f"release_notes selftest: {len(failed)}/{len(legs)} legs failed", file=sys.stderr)
        return 1
    print(f"release_notes selftest: {len(legs)} legs ok")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--check", nargs="+", type=Path, help="检查指定发布说明文件")
    group.add_argument("--check-all", action="store_true", help="检查 releases/notes/ 全部说明")
    group.add_argument("--template", metavar="VERSION", help="打印新版本发布说明骨架")
    group.add_argument("--self-test", action="store_true", help="运行内置自检")
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if args.template:
        print(template(args.template))
        return 0
    paths = args.check if args.check else sorted(NOTES_DIR.glob("v*.md"))
    issues: list[str] = []
    if args.check_all:
        for path in paths:
            issues.extend(f"{path.name}: {issue}" for issue in check_file(path))
        if not paths:
            issues.append("没有找到发布说明文件")
    else:
        for path in paths:
            issues.extend(f"{path.name}: {issue}" for issue in check_file(path))
    if issues:
        for issue in issues:
            print(f"release_notes FAIL: {issue}", file=sys.stderr)
        return 1
    for path in paths:
        print(f"release_notes ok: {path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
