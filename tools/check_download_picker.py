#!/usr/bin/env python3
"""Exercise the rendered Pages artifact without fetching disks or editing the site."""
import argparse
import base64
import json
from pathlib import Path
import re
import subprocess
import tempfile

from download_center import disk_plan
from download_edition import DOWNLOAD


# Run on a locally built site only. Inspect the user-visible controls, not
# implementation globals. The probe is in the disposable copy, not the upload.
PROBE = '''<script>
(() => {
 const visible = node => !!node && node.getClientRects().length > 0;
 const capture = () => Array.from(document.querySelectorAll('#cards article')).filter(visible).map(card => [
   card.dataset.variant, card.dataset.arch, card.querySelector('h2').textContent,
   visible(card.querySelector('button')), Array.from(card.querySelectorAll('a')).filter(visible).map(a=>a.href)
 ]);
 const reports = [];
 const take = () => reports.push([document.querySelector('[data-cpu][aria-pressed=true]').dataset.cpu,
    visible(document.querySelector('#verifier')), !visible(document.querySelector('#exporter')), capture()]);
 take();
 for(const arch of ['x86_64', 'arm64', 'x86_64']) {
   const button = document.querySelector(`[data-cpu="${arch}"]`);
   if(!visible(button)) throw Error('hidden selector');
   button.click();
   take();
 }
 const bytes = new TextEncoder().encode(JSON.stringify(reports));
 document.body.dataset.pickerProof = btoa(String.fromCharCode(...bytes));
})();
</script>'''


def check(browser, folder):
    source = (folder / 'index.html').read_text(encoding='utf-8')
    record = json.loads((folder / 'release.json').read_bytes())
    tag = 'v' + record['version']
    plan = disk_plan(tag)
    if source.count('</body>') != 1 or record['ref'] != 'refs/tags/' + tag:
        raise ValueError('invalid page or release record')
    with tempfile.TemporaryDirectory(prefix='berry-picker-') as tmp:
        work = Path(tmp)
        page = work / 'index.html'
        page.write_text(source.replace('</body>', PROBE + '</body>'), encoding='utf-8')
        flags = ['--headless', '--disable-extensions', '--disable-background-networking', '--disable-gpu',
                 '--no-first-run', '--no-default-browser-check', '--user-data-dir=' + str(work / 'profile'),
                 '--disk-cache-dir=' + str(work / 'cache'), '--dump-dom']
        dom = subprocess.check_output([browser, *flags, page.as_uri()], timeout=60)
    proof = re.findall(rb'data-picker-proof="([A-Za-z0-9+/=]+)"', dom)
    if len(proof) != 1:
        raise ValueError('picker failed to render or switch architectures')
    actual = json.loads(base64.b64decode(proof[0], validate=True))
    order = {'arm64': ['full', 'shell'], 'x86_64': ['x86-headless', 'preview', 'diagnostic']}
    titles = {'full': 'Desktop', 'shell': 'Core', 'x86-headless': 'Core · 纯 Shell',
              'preview': 'Core Preview', 'diagnostic': 'Diagnostics'}
    expected = []
    for arch in ('arm64', 'x86_64', 'arm64', 'x86_64'):
        rows = []
        for key in order[arch]:
            if key not in plan:
                continue
            disk = plan[key]
            links = [DOWNLOAD + tag + '/' + disk[k] for k in ('file', 'sums', 'data_file') if k in disk]
            rows.append([key, arch, titles[key], True, links])
        expected.append([arch, True, True, rows])
    if actual != expected:
        raise ValueError(f'wrong visible cards or links: {actual!r}')
    print(f'Picker {tag}: verified {len(plan)} system links, checksums and sidecars, ARM → x86 → ARM → x86')


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('folder', type=Path)
    cli.add_argument('--browser', default='google-chrome')
    args = cli.parse_args()
    check(args.browser, args.folder)
