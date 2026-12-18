#!/usr/bin/env python3
"""Host contract for the smoke-gated runtime BUI clock swap."""
from pathlib import Path
import json

ROOT = Path(__file__).resolve().parents[1]
FRAME = ROOT / 'user/bins/berry-launcher/src/frameloop.rs'
LAYOUT = ROOT / 'user/bins/berry-launcher/src/layout_io.rs'

def check(frame=None, layout=None):
    frame = FRAME.read_text() if frame is None else frame
    layout = LAYOUT.read_text() if layout is None else layout
    assert 'BUIRELOAD\\n' in frame
    assert frame.count('bui_reload_scan(') >= 2
    assert 'bui_reload_gate(self.smoke, self.prod_form)' in frame
    assert 'load_bui_clock_runtime' in frame
    assert 'ui.set_text(self.desktop.clock, &buf[..len])' in frame
    assert 'read_key(&BUI_HOT2_KEY)' in layout
    assert 'parse_bui_clock_override' in layout
    assert 'println!("launcher: BUISWAP gen={} ok", self.bui_generation)' in frame
    return {'schema':'berry.bui-runtime-swap.v1','route':'input-sentinel','atomic_clock_node':True,
            'runtime_file':'BUI.HOT2','prod_gate':'smoke&&!prod_form','render_evidence':'set_text'}

def self_test():
    frame = FRAME.read_text(); layout = LAYOUT.read_text()
    muts = [
      ('remove-gate', frame.replace('bui_reload_gate(self.smoke, self.prod_form)', 'true', 1), layout),
      ('remove-scan', frame.replace('bui_reload_scan(&mut self.bui_reload_buf, &mut self.bui_reload_len, code)', 'bui_reload_scan_untrusted(&mut self.bui_reload_buf, &mut self.bui_reload_len, code)', 1), layout),
      ('remove-atomic-set', frame.replace('ui.set_text(self.desktop.clock, &buf[..len])', 'ui.set_text(0, &buf[..len])', 1), layout),
      ('remove-parser', frame, layout.replace('parse_bui_clock_override','parse_bui_clock_unsafe',1)),
      ('remove-mark', frame.replace('BUISWAP gen=', 'BUI_OTHER gen=', 1), layout),
    ]
    for name, f, l in muts:
        try: check(f,l)
        except AssertionError: continue
        raise SystemExit(f'mutation {name} was not rejected')
    check()
    print(f'bui-runtime-swap self-test: {len(muts)} mutations rejected, baseline green')

if __name__ == '__main__':
    import sys
    if '--self-test' in sys.argv: self_test()
    else: print(json.dumps(check(), sort_keys=True))
