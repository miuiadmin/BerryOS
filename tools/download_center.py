#!/usr/bin/env python3
"""Generate a self-contained edition picker from a verified public release set."""
import argparse
import base64
from html import escape
import json
from pathlib import Path
import runpy

from release_assets import DATA_DISK, EDITIONS, REPOSITORY, editions_for, public_names
from local_editions import inspect

TOOLS = Path(__file__).resolve().parent
VERIFY = runpy.run_path(str(TOOLS / 'verify-release-set.py'))['verify']

# Presentation only. Keys are the inventory's variants, not public edition
# names: two different guests share the edition "core". Never infer disks
# from this table or from the files that happened to survive a download.
CARDS = {
    'full': ('Desktop', '图形桌面', '直接进入桌面，使用文件、设置和应用启动器。', ''),
    'shell': ('Core', '纯命令行', '启动后直接进入 bsh，不加载图形服务。', 'bsh> run echo BerryOS'),
    'x86-headless': ('Core · 纯 Shell', '纯命令行',
                     'UEFI 直接进入 bsh，支持清单命令、管道、内存文件和独立数据盘。', 'bsh> blkinfo'),
    'preview': ('Core Preview', '实验性预览', '进入 mini>，运行预置工具。不是完整 bsh。', 'mini> storage'),
    'diagnostic': ('Diagnostics', '仅诊断', '检查 EFI 硬件环境，不含日常系统或交互式命令行。', 'BerryDump · EFI'),
}


def disk_plan(tag):
    """One row per public variant, keyed by variant: two editions share the
    `core` name across architectures (ARM64 shell, x86_64 pure Shell), so an
    edition-only key would silently drop one of them."""
    plan = {}
    for variant, (_, edition, arch, _) in editions_for(tag).items():
        files, sums = public_names(variant, tag[1:] if tag.startswith('v') else tag)
        systems = [n for source, n in files.items() if source != DATA_DISK and n.endswith('.img')]
        if len(systems) != 1:
            raise ValueError(f'{variant}: expected exactly one system IMG')
        plan[variant] = dict(edition=edition, arch=arch, file=systems[0], sums=sums)
        if DATA_DISK in files:
            plan[variant]['data_file'] = files[DATA_DISK]
    return plan


def render_cards(tag, data, preview):
    """The static page contains every link even without JavaScript."""
    if CARDS.keys() != EDITIONS.keys() or data.keys() != editions_for(tag).keys():
        raise ValueError('download card inventory mismatch')
    href = f'https://github.com/{REPOSITORY}/releases/download/{tag}/'
    cards = []
    for variant, labels in CARDS.items():
        if variant not in data:  # e.g. four-disk releases before beta.16
            continue
        row = data[variant]
        if row['arch'] not in ('arm64', 'x86_64'):
            raise ValueError('unmapped guest architecture')
        title, badge, description, command = map(escape, labels)
        arch = row['arch']
        if variant == 'full':
            art = (f'<img alt="BerryOS Desktop 实测截图" src="{preview}">' if preview else
                   '<svg width="192" height="125" viewBox="0 0 192 125" aria-label="桌面示意图">'
                   '<rect x="6" y="5" width="180" height="105" rx="9" fill="#153263"/>'
                   '<rect x="12" y="11" width="168" height="92" rx="5" fill="#148bb5"/>'
                   '<path d="M12 80 Q60 15 120 56 T180 46 V103 H12Z" fill="#1bd9bd"/>'
                   '<circle cx="130" cy="38" r="13" fill="#fff4be"/></svg>')
            visual = f'<div class="art">{art}</div>'
        else:
            visual = (f'<div class="art term"><small>BerryOS · {arch}</small><span>{command}</span>'
                      f'<small>{"bsh&gt; ▌" if row["edition"] == "core" else badge}</small></div>')
        extra = ''
        if 'data_file' in row:
            extra = (f'<a class="data-disk" href="{href}{row["data_file"]}">配套数据盘 · 非启动盘 ↓</a>'
                     '<small>独立挂载。已有数据请继续使用原盘，避免覆盖。</small>')
        cards.append(f'''<article class="card" data-variant="{variant}" data-arch="{arch}">
{visual}<div class="row"><h2>{title}</h2><span class="pill">{badge} · {arch}</span></div>
<div class="body"><p>{description}</p></div><code class="name">{row['file']}</code>
<a class="cta" href="{href}{row['file']}">下载 {title} · {row['bytes'] / 1048576:g} MiB ↓</a>
<div class="row links"><a href="{href}{row['sums']}">查看校验清单 ↗</a><button hidden>复制 SHA-256</button></div>
{extra}</article>''')
    return '\n'.join(cards)


def build(folder, tag, commit, run_id, screenshot=None, notes_html=''):
    receipt = VERIFY(folder, tag, commit, run_id)
    data = {}
    for variant, row in disk_plan(tag).items():
        image = row['file']
        inspect(folder / image, variant, tag[1:], commit)
        data[variant] = dict(row, bytes=(folder / image).stat().st_size, sha=receipt['images'][image])
    logo = (TOOLS / 'berry/web/berry-logo.svg').read_bytes()
    preview = ''
    if screenshot is None:
        reference = TOOLS / 'download-preview/desktop.png'
        proof = json.loads(reference.with_name('receipt.json').read_text())
        if proof['raw_sha256'] == data['full']['sha']:
            screenshot = reference
    if screenshot:
        png = screenshot.read_bytes()
        proof = json.loads(screenshot.with_name('receipt.json').read_text())
        import hashlib
        if (not png.startswith(b'\x89PNG\r\n\x1a\n') or len(png) > 2_000_000
                or proof['raw_sha256'] != data['full']['sha']
                or proof['screenshots'][screenshot.name] != hashlib.sha256(png).hexdigest()):
            raise ValueError('screenshot does not match the tested Desktop disk')
        preview = 'data:image/png;base64,' + base64.b64encode(png).decode()
    template = (TOOLS / 'download-center.html').read_text(encoding='utf-8')
    writer = (TOOLS / 'browser-disk.js').read_text(encoding='utf-8')
    template = template.replace('@@DISK_WRITER@@', writer)
    config = dict(tag=tag, commit=commit, run=run_id, disks=data)
    if template.count('@@CARDS@@') != 1:
        raise ValueError('expected exactly one download card outlet')
    return (template.replace('@@CARDS@@', render_cards(tag, data, preview))
            .replace('@@CONFIG@@', json.dumps(config, sort_keys=True))
            .replace('@@TAG@@', tag)
            .replace('@@NOTES@@', notes_html)
            .replace('@@NOTES_ATTR@@', '' if notes_html else ' hidden')
            .replace('@@LOGO@@', base64.b64encode(logo).decode()))


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('folder', type=Path)
    for arg in ('tag', 'commit', 'run-id'):
        cli.add_argument('--' + arg, required=True)
    cli.add_argument('--screenshot', type=Path)
    cli.add_argument('--output', type=Path, required=True)
    args = cli.parse_args()
    html = build(args.folder, args.tag, args.commit, args.run_id, args.screenshot)
    with args.output.open('x', encoding='utf-8') as stream:
        stream.write(html)
    print(args.output)
