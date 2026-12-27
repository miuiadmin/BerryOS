#!/usr/bin/env python3
"""Host contract for the smoke-gated runtime BUI clock swap."""
from pathlib import Path
import json

ROOT = Path(__file__).resolve().parents[1]
FRAME = ROOT / 'user/bins/berry-launcher/src/frameloop.rs'
LAYOUT = ROOT / 'user/bins/berry-launcher/src/layout_io.rs'
MAIN = ROOT / 'user/bins/berry-launcher/src/main.rs'

def check(frame=None, layout=None, main=None):
    frame = FRAME.read_text() if frame is None else frame
    layout = LAYOUT.read_text() if layout is None else layout
    main = MAIN.read_text() if main is None else main
    assert 'BUIRELOAD\\n' in frame
    assert frame.count('bui_reload_scan(') >= 2
    assert 'stash_bui_hot2' in layout and 'stash_bui_hot2()' in main
    assert 'read_key(&BUI_HOT2_KEY)' in layout
    assert 'parse_bui_clock_override' in layout
    # 守卫同构自锁：on_key 体内零 layout_io:: 记号（帧环零 fs）。
    # 方向 10.7：on_key 只做键路分发，桌面键处理（含 BUI 热更扫描）搬入 desktop_key。
    handler = 'fn desktop_key(' if 'fn desktop_key(' in frame else 'fn on_key('
    key = frame[frame.index(handler):frame.index('\n    fn ', frame.index(handler) + 10)]
    assert 'layout_io::' not in key, 'fs entry leaked into the frame loop'
    # A read alone does not prove success. Check the comparison and the
    # origin of the printed value in the successful readback arm of on_key.
    key = '\n'.join(line for line in key.splitlines() if not line.lstrip().startswith('//'))
    assert 'bui_reload_gate(self.smoke, self.prod_form)' in key
    assert 'take_bui_hot2_runtime()' in key
    write = key.partition('if ui.set_text(self.desktop.clock, &buf[..len]).is_ok() {')[2]
    read = write.partition('if let Some(actual) = ui.text_content(self.desktop.clock) {')[2]
    success, _, failures = read.partition('} else {')
    assert 'readback-mismatch' in failures and 'readback-missing' in failures
    checked = success.partition('if actual == &buf[..len] {')[2]
    printed = checked.partition('let text = core::str::from_utf8(actual)')[2]
    assert 'println!("launcher: BUISWAP gen={} text={} ok", self.bui_generation, text)' in printed
    assert 'println!("launcher: BUISWAP gen={} ok", self.bui_generation)' not in frame
    return {'schema':'berry.bui-runtime-swap.v2','route':'input-sentinel','atomic_clock_node':True,
            'runtime_file':'BUI.HOT2','prod_gate':'smoke&&!prod_form','render_evidence':'readback-text'}

def self_test():
    frame = FRAME.read_text(); layout = LAYOUT.read_text(); main = MAIN.read_text()
    muts = [
      ('remove-gate', frame.replace('bui_reload_gate(self.smoke, self.prod_form)', 'true', 1), layout),
      ('remove-scan', frame.replace('bui_reload_scan(&mut self.bui_reload_buf, &mut self.bui_reload_len, code)', 'bui_reload_scan_untrusted(&mut self.bui_reload_buf, &mut self.bui_reload_len, code)', 1), layout),
      ('fs-in-frame-loop', frame.replace('take_bui_hot2_runtime()', 'layout_io::take_bui_hot2_runtime()', 1), layout),
      ('remove-atomic-set', frame.replace('ui.set_text(self.desktop.clock, &buf[..len])', 'ui.set_text(0, &buf[..len])', 1), layout),
      ('remove-parser', frame, layout.replace('parse_bui_clock_override','parse_bui_clock_unsafe')),
      ('remove-mark', frame.replace('BUISWAP gen=', 'BUI_OTHER gen=', 1), layout),
      ('remove-readback', frame.replace('text={} ok", self.bui_generation, text', 'ok", self.bui_generation', 1), layout),
      ('request-echo', frame.replace('ui.text_content(self.desktop.clock)', 'Some(&buf[..len])', 1), layout),
      ('comment-success', frame.replace('println!("launcher: BUISWAP gen={} text=', '// println!("launcher: BUISWAP gen={} text=', 1), layout),
      ('inverted-readback', frame.replace('if actual == &buf[..len]', 'if actual != &buf[..len]', 1), layout),
      ('print-request', frame.replace('core::str::from_utf8(actual)', 'core::str::from_utf8(&buf[..len])', 1), layout),
    ]
    for name, f, l in muts:
        try: check(f, l, main)
        except AssertionError: continue
        raise SystemExit(f'mutation {name} was not rejected')
    check()
    print(f'bui-runtime-swap self-test: {len(muts)} mutations rejected, baseline green')

if __name__ == '__main__':
    import sys
    if '--self-test' in sys.argv: self_test()
    else: print(json.dumps(check(), sort_keys=True))
