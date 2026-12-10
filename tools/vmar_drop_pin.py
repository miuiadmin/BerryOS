#!/usr/bin/env python3
"""vmar_drop_pin —— `Vmar` 的析构函数里跨核 TLB 广播恰一次的文本钉。

`kernel/src/vmar.rs` 的 `impl Drop for Vmar`：树已死的子 Vmar 只解账，不写页表项、不失效、
不广播（号可能已随归还易主）；活树的收尾在清账循环之后、死亡门 `if !was_dead` 之内做一次
按号失效加跨核广播。单核开机自测里广播短路（零发送），行为面对「每个区间一次、树已死也
照发」的残片是哑的——两条线并线的首稿实出过一次，靠读码才抓到（2026-11-29）。

判据（任一不成立退出 1，逐项点名）：
  - 找得到行首的 `impl Drop for Vmar {`，且起到括号配平为止的函数体配平；
  - 体内对 `broadcast(` 的调用恰一次——按调用记号计数，任意路径前缀、直导与
    `broadcast( )` 空白变体都算，`broadcast_all(` 一类近名与 `fn broadcast(` 定义不算；
  - 清账循环 `for r in self.regions.iter() {` 的闭括号在广播之前（广播不在循环里）；
  - 树死亡门写入 `self.tree.dead.store(true` 在循环之后、广播之前，且广播落在其后第一个
    `if !was_dead {` 块内（树已死不发）。

用法：`python3 tools/vmar_drop_pin.py`（零参数即判，读工作树里的 vmar.rs；两道 CI 各有一步）；
`--selftest` 用合成夹具钉判据本身——好样例三腿、坏样例六腿，坏样例每腿钉红在哪条说明上
（判据退化为别的原因红时自检照红），挂 test-host。
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "kernel/src/vmar.rs"
IMPL_HEAD = "impl Drop for Vmar {"
BCAST = "hal::tlbshoot::broadcast();"
BCAST_CALL = re.compile(r"(?<![A-Za-z0-9_])broadcast\s*\(")
LOOP = "for r in self.regions.iter() {"
DEAD_STORE = "self.tree.dead.store(true"
GATE = "if !was_dead {"


def _strip(text):
    """去行注释、块注释与字符串字面量（括号配平与锚点查找都只在代码上做）。只认
    双引号字符串与字符字面量两种带引号的形——生命周期写法不在此列。"""
    out, i, n = [], 0, len(text)
    while i < n:
        if text.startswith("//", i):
            j = text.find("\n", i)
            i = n if j < 0 else j
            continue
        if text.startswith("/*", i):
            j = text.find("*/", i + 2)
            i = n if j < 0 else j + 2
            continue
        if text[i] == "'" and i + 2 < n and text[i + 2] == "'" and text[i + 1] != "\\":
            out.append("' '")
            i += 3
            continue
        if text.startswith("'\\'", i) or text.startswith("'\\''", i):
            out.append("' '")
            i += text.index("'", i + 1) - i + 1
            continue
        c = text[i]
        if c == '"':
            i += 1
            while i < n and text[i] != '"':
                i += 2 if text[i] == "\\" else 1
            i += 1
            out.append('""')
            continue
        out.append(c)
        i += 1
    return "".join(out)


def _block_end(code, open_pos):
    """从 open_pos 处的 `{` 起做括号配平，返回闭括号的下标；找不到返回 -1。"""
    depth = 0
    for k in range(open_pos, len(code)):
        if code[k] == "{":
            depth += 1
        elif code[k] == "}":
            depth -= 1
            if depth == 0:
                return k
    return -1


def _broadcast_calls(body):
    """函数体里对 `broadcast(` 的调用位置（剔除 `fn broadcast(` 定义）。"""
    calls = []
    for m in BCAST_CALL.finditer(body):
        if body[max(0, m.start() - 3):m.start()].strip().endswith("fn"):
            continue
        calls.append(m.start())
    return calls


def judge(text):
    """返回 (是否通过, 逐项说明列表)。text = vmar.rs 全文。"""
    # 析构实现的头行按行首锚在原文里找（它自身不会落在注释或字符串里），剥离只做
    # 其后的文本——全文件剥离会被别处的字面量写法带偏。
    m = re.search(r"^impl Drop for Vmar \{$", text, re.M)
    notes = []
    if m is None:
        return False, ["找不到行首的 `%s`" % IMPL_HEAD]
    code = _strip(text[m.start():])
    head = code.find(IMPL_HEAD)
    if head < 0:
        return False, ["找不到 `%s`" % IMPL_HEAD]
    open_pos = head + len(IMPL_HEAD) - 1
    end = _block_end(code, open_pos)
    if end < 0:
        return False, ["`%s` 的括号没有配平" % IMPL_HEAD]
    body = code[open_pos + 1:end]
    calls = _broadcast_calls(body)
    notes.append("广播 %d 处（须恰 1 处）" % len(calls))
    if len(calls) != 1:
        return False, notes
    bc = calls[0]
    lp = body.find(LOOP)
    if lp < 0:
        return False, notes + ["析构函数体里找不到清账循环 `%s`" % LOOP]
    loop_open = body.find("{", lp)
    loop_end = _block_end(body, loop_open)
    in_loop = loop_open < bc < loop_end
    notes.append("广播%s清账循环内" % ("在" if in_loop else "不在"))
    ok = not in_loop
    ds = body.find(DEAD_STORE)
    if ds < 0:
        return False, notes + ["析构函数体里找不到树死亡门写入 `%s`" % DEAD_STORE]
    order_ok = loop_end < ds < bc
    notes.append("次序（循环末 → 死亡门写入 → 广播）%s" % ("成立" if order_ok else "不成立"))
    ok = ok and order_ok
    gate = body.find(GATE, loop_end if loop_end >= 0 else 0)
    inside = False
    if gate >= 0:
        gate_open = body.find("{", gate)
        gate_end = _block_end(body, gate_open)
        inside = gate_open < bc < gate_end
    notes.append("广播%s循环后的 `%s` 块内" % ("在" if inside else "不在", GATE))
    ok = ok and inside
    return ok, notes


def _fixture(broadcast_lines):
    """合成一份只保留判据所需骨架的 vmar.rs 文本。"""
    return """
struct Vmar;
impl Drop for Vmar {
    fn drop(&mut self) {
        let was_dead = true;
        {
            let _pt = 1;
            for r in self.regions.iter() {
                if !was_dead {
                    self.clear_leaves(r.start, 1);
                }
                unsafe { (*r.vmo).untrack_map(1, 2); }
%s
            }
            if !was_dead {
                if self.is_root {
                    self.tree.dead.store(true, Ordering::Release);
                    self.tree.zero_all();
                }
                // 注里出现 hal::tlbshoot::broadcast(); 不算数（已去注释）。
%s
            }
        }
    }
}
""" % (broadcast_lines[0], broadcast_lines[1])


GOOD = _fixture(["", "                " + BCAST])
IN_LOOP_TWICE = _fixture(["                " + BCAST, "                " + BCAST])
ALIAS_IN_LOOP = _fixture(["                tlbshoot::broadcast();", "                " + BCAST])
BARE_IN_LOOP = _fixture(["                broadcast();", "                " + BCAST])
IN_LOOP_ONLY = _fixture(["                " + BCAST, ""])
TWO_IN_GATE = _fixture(["", "                " + BCAST + "\n                " + BCAST])
AFTER_GATE = _fixture(["", ""]).replace(
    "            }\n        }\n    }\n}",
    "            }\n                " + BCAST + "\n        }\n    }\n}",
)
SPACE_VARIANT = GOOD.replace(BCAST, "hal::tlbshoot::broadcast( );")
NEAR_NAME = GOOD.replace(
    "                unsafe { (*r.vmo).untrack_map(1, 2); }",
    "                unsafe { (*r.vmo).untrack_map(1, 2); }\n                crate::tlbshoot::broadcast_all();",
)
GOOD_NOTES = [
    "广播 1 处（须恰 1 处）",
    "广播不在清账循环内",
    "次序（循环末 → 死亡门写入 → 广播）成立",
    "广播在循环后的 `if !was_dead {` 块内",
]


def selftest():
    legs, fails = 0, 0
    cases = [
        ("好样例过（循环后、死亡门内恰一次）", GOOD, True, GOOD_NOTES),
        ("空白变体 broadcast( ) 照计", SPACE_VARIANT, True, GOOD_NOTES),
        ("近名 broadcast_all( 不算广播", NEAR_NAME, True, GOOD_NOTES),
        ("循环里多一次即红", IN_LOOP_TWICE, False, ["广播 2 处（须恰 1 处）"]),
        ("别名路径在循环里再发一次即红", ALIAS_IN_LOOP, False, ["广播 2 处（须恰 1 处）"]),
        ("直导的裸调用在循环里再发一次即红", BARE_IN_LOOP, False, ["广播 2 处（须恰 1 处）"]),
        ("两次都在循环后的门内也红（计数否决向）", TWO_IN_GATE, False, ["广播 2 处（须恰 1 处）"]),
        ("只在循环里即红", IN_LOOP_ONLY, False, ["广播在清账循环内"]),
        ("落在死亡门之外即红", AFTER_GATE, False, ["广播不在循环后的 `if !was_dead {` 块内"]),
        ("没有析构实现即红", "struct Vmar;\n", False, ["找不到行首的 `impl Drop for Vmar {`"]),
    ]
    for name, text, want, expect in cases:
        legs += 1
        got, notes = judge(text)
        missing = [e for e in expect if e not in notes]
        if got is want and not missing:
            print("vmar_drop_pin selftest 腿绿：%s" % name)
        else:
            fails += 1
            print(
                "vmar_drop_pin selftest 腿红：%s（期望%s且说明含 %s；实得%s，说明 %s）"
                % (name, "过" if want else "红", expect, "过" if got else "红", notes)
            )
    if fails:
        print("vmar_drop_pin selftest: FAIL（%d 腿，红 %d）" % (legs, fails))
        return 1
    print("vmar_drop_pin selftest: PASS（%d 腿）" % legs)
    return 0


def main():
    if "--selftest" in sys.argv[1:]:
        return selftest()
    try:
        text = SRC.read_text(encoding="utf-8")
    except OSError as e:
        print("vmar_drop_pin: FAIL: 读不到 %s（%s）" % (SRC, e))
        return 1
    ok, notes = judge(text)
    if not ok:
        print("vmar_drop_pin: FAIL（Vmar 的析构函数里跨核广播须恰一次、在清账循环之后且在死亡门之内）：%s" % "；".join(notes))
        return 1
    print("vmar_drop_pin: ok（%s）" % "；".join(notes))
    return 0


if __name__ == "__main__":
    sys.exit(main())
