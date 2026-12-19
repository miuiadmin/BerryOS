"""Generate the Chinese start guide and an offline, script-free evidence index."""
from html import escape
from pathlib import Path
from string import Template

import fixture
import hardware

HERE = Path(__file__).resolve().parent
ENGINES = {'hwvirt': 'VT-x / AMD-V 硬件引擎', 'interpreter': 'IEM 软件解释执行',
           'native-api': 'Windows Hypervisor API'}
STEPS = ('启动', '行编辑', '滚屏', '上翻', '恢复', '继续输入', '取消', '取消后执行')


def documents(root, summary):
    url = 'https://github.com/miuiadmin/BerryOS/actions/runs/'+summary['run']
    rows, cards, notes = [], [], []
    for group in summary['groups']:
        gui = group['frontend'] == 'gui'
        title = ' · '.join((group['label'], ENGINES[group['engine']], '图形窗口' if gui else '无界面'))
        frames = group['frames']
        rows.append(f'{title}：{frames} / {frames}')
        cards.append(f'<article><header><b>{escape(title)}</b><strong>{frames} / {frames}</strong></header>')
        for mode, label in zip(hardware.MODES, ('大字', '标准')):
            base = group['path'] + ('/'+mode if gui else '')
            links = [f'<a href="{base}/{mode}/{step}.png">{name}</a>'
                     for step, name in zip(fixture.STAGES, STEPS)]
            cards.append(f'<nav><b>{label}</b>'+''.join(links)+f'<a href="{base}/report.json">报告</a></nav>')
        cards.append('</article>')
    for failure in summary['unavailable']:
        notes.append(f"{failure['host']} · {ENGINES[failure['engine']]}：{failure['reason']}")
    missing = '\n'.join(notes) if notes else '无'
    values = dict(version=summary['version'], short=fixture.SOURCE[:9], run=summary['run'],
                  source=fixture.SOURCE, revision=summary['revision'], url=url,
                  frames=str(summary['frames']), guests=str(summary['guests']))
    guide = Template((HERE/'guide.txt.in').read_text(encoding='utf-8')).substitute(
        values, rows='\n'.join(rows), unavailable=missing)
    (root/'README.txt').write_bytes(guide.replace('\n', '\r\n').encode('utf-8-sig'))
    template = Template((HERE/'results.html.in').read_text(encoding='utf-8'))
    page = template.substitute({k: escape(v) for k, v in values.items()},
                               cards='\n'.join(cards), unavailable=escape(missing))
    (root/'Results.html').write_text(page, encoding='utf-8')
