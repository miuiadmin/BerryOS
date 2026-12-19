#!/usr/bin/env python3
"""Host contract for signed search input -> visible app filtering."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PAGE = ROOT / 'user/bins/berry-launcher/src/syspages.rs'
FRAME = ROOT / 'user/bins/berry-launcher/src/frameloop.rs'

def check(page=None, frame=None):
    page = PAGE.read_text() if page is None else page
    frame = FRAME.read_text() if frame is None else frame
    assert 'pub fn apply_search(' in page
    assert 'ascii_contains_ci' in page
    assert 'return apply_filter(ui, page, filter);' in page
    assert 'ui.set_text(r.text, label)?;' in page
    assert 'syspages::apply_search' in frame
    assert 'desktop::rehang_view' in frame
    return {'schema':'berry.sema2-srch.v1','route':'signed-text-input',
            'filter':'ascii-id-or-label-substring','empty':'restore-fixed-filter',
            'render':'rehang-existing-rows'}

def self_test():
    page = PAGE.read_text(); frame = FRAME.read_text()
    muts = [
        ('remove-search', page.replace('pub fn apply_search(', 'fn removed_apply_search(', 1), frame),
        ('remove-empty-restore', page.replace('return apply_filter(ui, page, filter);', 'return Ok(());', 1), frame),
        ('remove-rehang', page, frame.replace('desktop::rehang_view', 'desktop::no_rehang_view'),),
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
