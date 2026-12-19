#!/usr/bin/env python3
"""Host contract for signed search input -> visible app filtering."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PAGE = ROOT / 'user/bins/berry-launcher/src/syspages.rs'
FRAME = ROOT / 'user/bins/berry-launcher/src/frameloop.rs'

def check(page=None, frame=None):
    page = PAGE.read_text() if page is None else page
    frame = FRAME.read_text() if frame is None else frame
    # The fixed filter updates the same row fields, and many unrelated routes
    # rehang the desktop. Only accept evidence in the search path itself.
    page = '\n'.join(line for line in page.splitlines() if not line.lstrip().startswith('//'))
    frame = '\n'.join(line for line in frame.splitlines() if not line.lstrip().startswith('//'))
    body = page.partition('pub fn apply_search(')[2].partition('\n}')[0]
    assert 'return apply_filter(ui, page, filter);' in body
    assert 'ascii_contains_ci(id, term) || ascii_contains_ci(label, term)' in body
    assert 'r.app = app;' in body and 'ui.set_text(r.text, label)?;' in body
    edit = frame.partition('fn text_edit_live(')[2].partition('\n    }')[0]
    route = edit.partition('if let Some(pk) = self.search_key.as_ref() {')[2].partition('\n        }')[0]
    for step in ('ui.set_input_text(page.search, text)', 'syspages::apply_search(',
                 'desktop::rehang_view(ui, &mut self.desktop)', 'self.wake_unless_fg(ui, now)', 'return S::Ok;'):
        _, found, route = route.partition(step)
        assert found, f"missing or out-of-order search step: {step}"
    return {'schema':'berry.sema2-srch.v1','route':'signed-text-input',
            'filter':'ascii-id-or-label-substring','empty':'restore-fixed-filter',
            'render':'rehang-existing-rows'}

def self_test():
    page = PAGE.read_text(); frame = FRAME.read_text()
    prefix, marker, body = page.partition('pub fn apply_search(')
    before, call, after = frame.partition('syspages::apply_search(')
    assert marker and call
    muts = [
        ('remove-search', page.replace('pub fn apply_search(', 'fn removed_apply_search(', 1), frame),
        ('remove-empty-restore', page.replace('return apply_filter(ui, page, filter);', 'return Ok(());', 1), frame),
        ('remove-rehang', page, frame.replace('desktop::rehang_view', 'desktop::no_rehang_view')),
        ('comment-row-label', prefix + marker + body.replace('ui.set_text(r.text, label)?;', '// ui.set_text(r.text, label)?;', 1), frame),
        ('remove-search-rehang', page, before + call + after.replace('desktop::rehang_view', 'desktop::no_rehang_view', 1)),
        ('remove-search-wake', page, before + call + after.replace('self.wake_unless_fg(ui, now)', '', 1)),
        ('remove-row-target', prefix + marker + body.replace('r.app = app;', '', 1), frame),
        ('remove-row-label', prefix + marker + body.replace('ui.set_text(r.text, label)?;', '', 1), frame),
        ('ignore-label', prefix + marker + body.replace(' || ascii_contains_ci(label, term)', '', 1), frame),
        ('remove-input-link', page, frame.replace('syspages::apply_search', 'syspages::removed_search', 1)),
    ]
    for name, p, f in muts:
        try: check(p, f)
        except AssertionError: continue
        raise SystemExit(f'mutation {name} was not rejected')
    check()
    print(f'search-filter self-test: {len(muts)} mutations rejected, baseline green')

if __name__ == '__main__':
    import sys
    if '--self-test' in sys.argv: self_test()
    else: print(check())
