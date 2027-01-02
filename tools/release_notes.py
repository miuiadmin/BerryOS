#!/usr/bin/env python3
"""release_notes.py —— 发布说明（GitHub Release 正文 + 官网版本特性）的写法门、模板与网页渲染。

标准：docs/版本管理标准v1.0.md §3.2「发布说明」；写法见 .agents/skills/release-notes/SKILL.md。
文件：releases/notes/v<版本>.md，英文在前、中文在后（`---` 分隔）。

英文必含五节（按序，每节至少一条 `- ` 条目）：
  ## Highlights
  ## New features
  ## Fixes
  ## Performance and stability
  ## Compatibility and known limitations
中文必含五节（按序，每节至少一条 `- ` 条目）：
  ## 版本亮点
  ## 新功能
  ## 修复
  ## 性能与稳定性
  ## 兼容性与已知限制
其后可接共享的 `## Downloads / 下载`。
内部工程内容放进 <details><summary>Internal engineering changes / 内部工程变更</summary>…</details>，
不计入人话检查，也不进官网渲染。

用法：
  python3 -B tools/release_notes.py --check releases/notes/v0.2.1-beta.17.md
  python3 -B tools/release_notes.py --check-all
  python3 -B tools/release_notes.py --template 0.2.1-beta.18
  python3 -B tools/release_notes.py --self-test
"""
from __future__ import annotations

import argparse
from html import escape
from pathlib import Path
import re
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
NOTES_DIR = ROOT / "releases" / "notes"

EN_SECTIONS = (
    "## Highlights",
    "## New features",
    "## Fixes",
    "## Performance and stability",
    "## Compatibility and known limitations",
)
CN_SECTIONS = (
    "## 版本亮点",
    "## 新功能",
    "## 修复",
    "## 性能与稳定性",
    "## 兼容性与已知限制",
)
DOWNLOADS_HEADING = "## Downloads / 下载"

EN_TITLE_RE = re.compile(r"^# BerryOS\s+([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)\s+release notes$")
CN_TITLE_RE = re.compile(r"^# BerryOS\s+([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)\s+发布说明$")
FILENAME_RE = re.compile(r"^v([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)\.md$")
DETAILS_RE = re.compile(r"<details>(.*?)</details>", re.DOTALL)
INTERNAL_MARKERS = ("内部工程变更", "internal engineering")

# 面向用户正文（中英）禁用的内部过程语；内部工程折叠块内不受限。
BANNED = (
    ("方向编号", re.compile(r"方向\s*[0-9０-９]|\bDirection\s*[0-9]", re.IGNORECASE)),
    ("train", re.compile(r"\btrain\b", re.IGNORECASE)),
    ("门禁/gate", re.compile(r"门禁|\bgate[s]?\b", re.IGNORECASE)),
    ("台账/ledger", re.compile(r"台账|\bledger[s]?\b", re.IGNORECASE)),
    ("切片/slice", re.compile(r"切片|\bslice[s]?\b", re.IGNORECASE)),
    ("轮次/round", re.compile(r"轮次|\bround[s]?\b", re.IGNORECASE)),
    ("PR 号", re.compile(r"\bPR\b", re.IGNORECASE)),
    ("#编号", re.compile(r"#[0-9]+")),
    ("提交哈希", re.compile(r"\b[0-9a-f]{12,40}\b")),
)


def _is_internal(block: str) -> bool:
    lower = block.lower()
    return any(marker in lower for marker in INTERNAL_MARKERS)


def strip_internal(text: str) -> tuple[str, int]:
    """把内部工程折叠块替换为空行；返回 (面向用户文本, 内部块数)。"""
    if len(re.findall(r"<details>", text)) != len(re.findall(r"</details>", text)):
        raise ValueError("details 标签不配对")
    kept: list[str] = []
    pos = 0
    internal = 0
    for match in DETAILS_RE.finditer(text):
        kept.append(text[pos:match.start()])
        if _is_internal(match.group(1)):
            internal += 1
            kept.append("\n")
        else:
            kept.append(match.group(0))
        pos = match.end()
    kept.append(text[pos:])
    return "".join(kept), internal


def _check_region(name: str, lines: list[str], required: tuple[str, ...]) -> list[str]:
    issues: list[str] = []
    headings = [(line.strip(), idx) for idx, line in enumerate(lines) if line.startswith("## ")]
    found = [heading for heading, _ in headings]
    if found[:len(required)] != list(required):
        issues.append(f"{name}前五节须依次为：" + " / ".join(required)
                      + f"（实得 {found[:len(required)]}）")
    for heading in required:
        if found.count(heading) != 1:
            issues.append(f"{name}小节「{heading}」应恰出现一次（实得 {found.count(heading)} 次）")
    for pos, (heading, line_idx) in enumerate(headings):
        if heading not in required:
            continue
        end = headings[pos + 1][1] if pos + 1 < len(headings) else len(lines)
        body = lines[line_idx + 1:end]
        if not any(re.match(r"^\s*- \S", line) for line in body):
            issues.append(f"{name}小节「{heading}」至少要有一条 '- ' 条目")
    return issues


def check_text(text: str, version: str | None = None) -> list[str]:
    issues: list[str] = []
    try:
        user_text, _ = strip_internal(text)
    except ValueError as exc:
        issues.append(str(exc))
        user_text = text
    lines = user_text.splitlines()
    first_idx = next((idx for idx, line in enumerate(lines) if line.strip()), None)
    first = lines[first_idx].strip() if first_idx is not None else ""
    en_title = EN_TITLE_RE.match(first)
    if en_title is None:
        issues.append("首行须为 '# BerryOS <版本> release notes'（英文在前）")
    elif version is not None and en_title.group(1) != version:
        issues.append(f"英文首行版本 {en_title.group(1)!r} 与期望 {version!r} 不符")
    cn_idx = next((idx for idx, line in enumerate(lines) if CN_TITLE_RE.match(line.strip())), None)
    if cn_idx is None:
        issues.append("缺少中文标题行 '# BerryOS <版本> 发布说明'")
        return issues + _banned_issues(user_text)
    cn_title = CN_TITLE_RE.match(lines[cn_idx].strip())
    if version is not None and cn_title.group(1) != version:
        issues.append(f"中文标题版本 {cn_title.group(1)!r} 与期望 {version!r} 不符")
    if first_idx is not None and cn_idx <= first_idx:
        issues.append("中文标题必须在英文标题之后（英文在前）")
    en_lines = lines[(first_idx + 1 if first_idx is not None else 0):cn_idx]
    cn_all = lines[cn_idx + 1:]
    downloads_idx = next((idx for idx, line in enumerate(cn_all)
                          if line.strip() == DOWNLOADS_HEADING), None)
    if downloads_idx is None:
        cn_lines, download_lines = cn_all, None
    else:
        cn_lines, download_lines = cn_all[:downloads_idx], cn_all[downloads_idx + 1:]
    issues += _check_region("英文", en_lines, EN_SECTIONS)
    issues += _check_region("中文", cn_lines, CN_SECTIONS)
    if download_lines is not None and not any(re.match(r"^\s*- \S", line) for line in download_lines):
        issues.append("「## Downloads / 下载」至少要有一条 '- ' 条目")
    issues += _banned_issues(user_text)
    return issues


def _banned_issues(user_text: str) -> list[str]:
    issues: list[str] = []
    for name, pattern in BANNED:
        match = pattern.search(user_text)
        if match:
            issues.append(f"面向用户正文出现内部用语（{name}）：{match.group(0)!r}")
    return issues


def check_file(path: Path) -> list[str]:
    issues: list[str] = []
    match = FILENAME_RE.fullmatch(path.name)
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


def _inline(text: str) -> str:
    """Markdown 子集 → HTML（先整体转义，只放行 https/http 链接）。"""
    # quote=True is load-bearing: link URLs are interpolated into href="...",
    # so a raw double/single quote in the URL would break out of the attribute
    # and inject an event handler on the public site. Escape quotes too.
    out = escape(text, quote=True)
    out = re.sub(r"`([^`]+)`", r"<code>\1</code>", out)

    def link(match: re.Match[str]) -> str:
        label, url = match.group(1), match.group(2)
        if not re.match(r"^https?://", url):
            return match.group(0)
        return f'<a href="{url}" target="_blank" rel="noopener">{label}</a>'

    out = re.sub(r"\[([^\]]+)\]\(([^)\s]+)\)", link, out)
    out = re.sub(r"\*\*([^*]+)\*\*", r"<strong>\1</strong>", out)
    return out


def _render_block(lines: list[str]) -> str:
    parts: list[str] = []
    idx = 0
    while idx < len(lines):
        line = lines[idx]
        if not line.strip() or line.strip() == "---":
            idx += 1
            continue
        heading = re.match(r"^(#{1,4})\s+(.*)$", line)
        if heading:
            level = len(heading.group(1))
            tag = {1: "h2", 2: "h3", 3: "h4"}.get(level, "h4")
            cls = ' class="notes-title"' if level == 1 else ""
            parts.append(f"<{tag}{cls}>{_inline(heading.group(2))}</{tag}>")
            idx += 1
            continue
        if re.match(r"^\s*- \S", line):
            bullets: list[tuple[int, str]] = []
            while idx < len(lines):
                item = re.match(r"^(\s*)- (.*)$", lines[idx])
                if not item:
                    break
                bullets.append((len(item.group(1)), _inline(item.group(2))))
                idx += 1
            parts.append("<ul>")
            depth = 0
            for indent, body in bullets:
                want = 1 if indent > 0 else 0
                while depth < want:
                    parts.append('<ul class="sub">')
                    depth += 1
                while depth > want:
                    parts.append("</ul>")
                    depth -= 1
                parts.append(f"<li>{body}</li>")
            while depth > 0:
                parts.append("</ul>")
                depth -= 1
            parts.append("</ul>")
            continue
        para = [line.strip()]
        idx += 1
        while idx < len(lines) and lines[idx].strip() and not lines[idx].startswith("#") \
                and not re.match(r"^\s*- \S", lines[idx]) and lines[idx].strip() != "---":
            para.append(lines[idx].strip())
            idx += 1
        parts.append(f"<p>{_inline(' '.join(para))}</p>")
    return "\n".join(parts)


def render_site_html(text: str) -> str:
    """把发布说明渲染为官网「版本特性」区 HTML：英文在前、中文在后，去掉内部折叠与下载区。"""
    user_text, _ = strip_internal(text)
    lines = user_text.splitlines()
    cn_idx = next((idx for idx, line in enumerate(lines) if CN_TITLE_RE.match(line.strip())), None)
    if cn_idx is None:
        raise ValueError("发布说明缺少中文标题行，不能渲染官网版本特性")
    en_lines = lines[:cn_idx]
    cn_lines = lines[cn_idx:]
    cut = next((idx for idx, line in enumerate(cn_lines)
                if line.strip() == DOWNLOADS_HEADING), None)
    if cut is not None:
        cn_lines = cn_lines[:cut]
    return (f'<div class="notes notes-en" lang="en">\n{_render_block(en_lines)}\n</div>\n'
            f'<div class="notes notes-zh" lang="zh-CN">\n{_render_block(cn_lines)}\n</div>')


def template(version: str) -> str:
    return f"""# BerryOS {version} release notes

One or two plain-language sentences covering what changed for users in this release.

## Highlights

- **…** — …

## New features

- **…** — …

## Fixes

- **…** — Before: … Now: …

## Performance and stability

- No user-visible performance optimizations or stability-specific changes are included in this release.

## Compatibility and known limitations

- …

---

# BerryOS {version} 发布说明

用一两句人话说清本版给用户带来了什么变化。

## 版本亮点

- **…** — ……

## 新功能

- **…** — ……

## 修复

- **…** — 以前：…… 现在：……

## 性能与稳定性

- 本版无面向用户的性能优化或稳定性专项。

## 兼容性与已知限制

- ……

## Downloads / 下载

- [ARM64 Desktop · 桌面](https://github.com/miuiadmin/BerryOS/releases/download/v{version}/berryos-{version}-desktop-arm64.img) · [SHA256](https://github.com/miuiadmin/BerryOS/releases/download/v{version}/berryos-{version}-desktop-arm64.sha256)

<details>
<summary>Internal engineering changes / 内部工程变更</summary>

- 内部工程项（门禁、台账、切片、方向编号、PR 号、提交哈希）只写在这里，不进面向用户正文。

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

    leg("英文缺节即红",
        any("英文前五节" in issue for issue in check_text(
            mutate("## Performance and stability\n\n- No user-visible performance optimizations or stability-specific changes are included in this release.\n\n", ""))),
        "缺英文性能节应报")
    leg("中文缺节即红",
        any("中文前五节" in issue for issue in check_text(
            mutate("## 性能与稳定性\n\n- 本版无面向用户的性能优化或稳定性专项。\n\n", ""))),
        "缺中文性能节应报")
    swapped = mutate("## Highlights", "## TMP")
    swapped = swapped.replace("## New features", "## Highlights", 1).replace("## TMP", "## New features", 1)
    leg("英文换序即红", any("英文前五节" in issue for issue in check_text(swapped)), "换序应报")
    leg("空节即红",
        any("至少要有一条" in issue for issue in check_text(mutate("- **…** — …\n", ""))),
        "无条目应报")
    for phrase, label in (("Direction 8.2", "方向编号"), ("方向 8.2", "方向编号"),
                          ("train(b)", "train"), ("gate check", "门禁/gate"),
                          ("ledger sync", "台账/ledger"), ("slice landed", "切片/slice"),
                          ("round notes", "轮次/round"), ("门禁补齐", "门禁/gate"),
                          ("台账同步", "台账/ledger"), ("切片落地", "切片/slice"),
                          ("轮次记录", "轮次/round"), ("PR #123", "PR 号"),
                          ("#456", "#编号"), ("commit 0123456789ab", "提交哈希")):
        bad = mutate("## Highlights\n\n- **…** — …\n", f"## Highlights\n\n- {phrase}\n")
        leg(f"面向用户正文禁「{label}」", any(label in issue for issue in check_text(bad)), phrase)
    internal_ok = mutate(
        "- 内部工程项（门禁、台账、切片、方向编号、PR 号、提交哈希）只写在这里，不进面向用户正文。",
        "- 方向 8.2 / train(b) / gate / ledger / slice / round / PR #123 / 门禁 / 台账 / 切片 / 轮次 / deadbeef0123 都在这里。")
    leg("内部折叠块容忍行话",
        check_text(internal_ok, "0.2.1-beta.99") == [], "; ".join(check_text(internal_ok, "0.2.1-beta.99")))
    swapped_titles = good.replace("# BerryOS 0.2.1-beta.99 release notes\n",
                                  "# BerryOS 0.2.1-beta.99 发布说明\n", 1)
    leg("中文标题不能在前",
        any("英文在前" in issue for issue in check_text(swapped_titles)), "中文在前应报")
    leg("缺中文标题即红",
        any("缺少中文标题" in issue for issue in check_text(
            good.replace("# BerryOS 0.2.1-beta.99 发布说明", "# 发布说明"))), "缺中文标题")
    leg("版本不符即红",
        any("与期望" in issue for issue in check_text(good, "0.2.1-beta.98")), "版本比对")
    leg("首行形态错即红",
        any("首行须为" in issue for issue in check_text("notes\n" + good)), "首行")
    leg("details 不配对即红",
        any("details 标签" in issue for issue in check_text(good.replace("</details>", ""))), "未闭合")
    rendered = render_site_html(good)
    en_pos, cn_pos = rendered.find('lang="en"'), rendered.find('lang="zh-CN"')
    leg("官网渲染英文在前中文在后", 0 <= en_pos < cn_pos, f"en={en_pos} cn={cn_pos}")
    leg("官网渲染不含内部折叠与行话", "内部工程" not in rendered and "门禁" not in rendered, "泄漏")
    leg("官网渲染去掉下载区", "Downloads" not in rendered and "releases/download" not in rendered, "下载区残留")
    leg("官网渲染转义裸 HTML",
        "<script>" not in render_site_html(good.replace("One or two plain-language sentences",
                                                        "One <script>alert(1)</script> sentence")),
        "未转义")
    decorated = good.replace("- **…** — …\n",
                             "- **`command`** — see [docs](https://example.org/docs)\n", 1)
    rendered = render_site_html(decorated)
    leg("官网渲染保留粗体/代码/链接",
        "<strong>" in rendered and "<code>" in rendered
        and '<a href="https://example.org/docs"' in rendered
        and 'notes-zh' in rendered, "标签缺失")
    xss = '[x](https://a/"onmouseover="document.title=1)'
    leg("官网渲染链接 URL 引号转义防属性注入",
        '"onmouseover=' not in _inline(xss) and '&quot;' in _inline(xss),
        "URL 引号未转义")
    xss_single = "[x](https://a/'onmouseover='document.title=1)"
    leg("官网渲染链接 URL 单引号同样转义",
        "'onmouseover=" not in _inline(xss_single), "单引号未转义")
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
        bad_path.write_text(good.replace("- **…** — …\n", "- Direction 7.3 slice\n", 1), encoding="utf-8")
        leg("文件名版本与正文一致仍按内容拒",
            any("方向编号" in issue for issue in check_file(bad_path)), "Direction 7.3")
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
    for path in paths:
        issues.extend(f"{path.name}: {issue}" for issue in check_file(path))
    if not paths:
        issues.append("没有找到发布说明文件")
    if issues:
        for issue in issues:
            print(f"release_notes FAIL: {issue}", file=sys.stderr)
        return 1
    for path in paths:
        print(f"release_notes ok: {path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
