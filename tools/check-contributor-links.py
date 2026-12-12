#!/usr/bin/env python3
"""Check links in the contributor entry pages, offline and without third-party packages."""
import re
import sys
from pathlib import Path
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
PAGES = ("README.md", "README.zh-CN.md", "CONTRIBUTING.md", "docs/MIRROR.md", "SECURITY.md")
OPEN_PR = "https://github.com/miuiadmin/BerryOS/compare"
# These pages use inline Markdown links. Ignore examples inside fenced code blocks.
LINK = re.compile(r"\]\(([^\s)]+)\)")


def links(source):
    fence = None
    for line in source.splitlines():
        marker = re.match(r"^\s*(`{3,}|~{3,})", line)
        if marker:
            token = marker[1]
            if fence is None:
                fence = token
            elif token[0] == fence[0] and len(token) >= len(fence):
                fence = None
            continue
        if fence is None:
            yield from LINK.findall(line)


def check(root):
    errors = []
    for page in PAGES:
        doc = root / page
        if not doc.is_file():
            errors.append(f"missing contributor page: {page}")
            continue
        urls = set(links(doc.read_text(encoding="utf-8")))
        if page == "CONTRIBUTING.md" and OPEN_PR not in urls:
            errors.append(f"{page}: link contributors to the public pull request form: {OPEN_PR}")
        for url in sorted(urls):
            target = urlsplit(url)
            if target.scheme or target.netloc or not target.path:
                continue  # No network requests; fragment-only links stay on the page.
            dest = (doc.parent / unquote(target.path)).resolve()
            if not dest.is_relative_to(root) or not dest.exists():
                errors.append(f"{page}: missing or out-of-tree link: {url}")
    return errors


if __name__ == "__main__":
    problems = check(ROOT)
    if problems:
        print("\n".join(problems), file=sys.stderr)
    else:
        print("Contributor pages: public PR entry and local link targets are present.")
    sys.exit(bool(problems))
