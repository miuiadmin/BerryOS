#!/usr/bin/env python3
"""WindowStateMigration 不变量字段的宿主源码合同。"""
from pathlib import Path
import argparse, json

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / 'user/berry-sdk/src/window_migration.rs'
FIELDS = ('window_id', 'last_serial', 'state', 'content_rows')
ACCESSORS = tuple(f'pub const fn {x}(&self)' for x in FIELDS)

def check(text: str):
    struct = text[text.index('pub struct WindowStateMigration'):text.index('impl WindowStateMigration')]
    for f in FIELDS:
        assert f'pub {f}' not in struct, f'public invariant field: {f}'
        assert f'    {f}:' in struct, f'missing private field: {f}'
    for a in ACCESSORS:
        assert a in text, f'missing accessor: {a}'
    assert 'pub fn apply(' in text
    assert 'if configure.window_id != self.window_id' in text
    assert 'if let Some(last) = self.last_serial' in text
    assert 'self.last_serial = Some(serial);' in text
    assert 'pub fn set_last_serial' not in text
    assert 'pub fn set_window_id' not in text
    return {'schema':'berry.sdk-window-invariants.v1','scope':'host-static-contract',
            'fields_private':True,'accessors':True,'apply_contract':'monotonic'}

def self_test(base):
    muts=[]
    for f in FIELDS:
        muts.append((f'public-{f}', base.replace(f'    {f}:', f'    pub {f}:', 1)))
    muts += [
      ('drop-window-check', base.replace('if configure.window_id != self.window_id','if false',1)),
      ('drop-serial-check', base.replace('if let Some(last) = self.last_serial','if false',1)),
      ('add-setter', base+'\nimpl WindowStateMigration { pub fn set_last_serial(&mut self, v: u32) { self.last_serial=Some(v); } }'),
      ('drop-commit', base.replace('self.last_serial = Some(serial);','// removed',1)),
    ]
    for name, text in muts:
        try: check(text)
        except AssertionError: continue
        raise SystemExit(f'mutation not rejected: {name}')
    return len(muts)

def main():
    p=argparse.ArgumentParser(); p.add_argument('--self-test',action='store_true'); a=p.parse_args()
    text=SRC.read_text(encoding='utf-8'); result=check(text)
    if a.self_test: result['mutations_rejected']=self_test(text)
    else: result['mutations_rejected']=0
    print(json.dumps(result, sort_keys=True))
if __name__=='__main__': main()
