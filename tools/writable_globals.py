#!/usr/bin/env python3
"""可写全局清单（借 Ginux `writable-globals.tsv` 门禁，2026-11）。

扫描 kernel/ mm/ sched/ ipc/ arch/ 的 `static mut`、类型文本含 UnsafeCell 的 `static`，以及类型为「同 crate 内含 UnsafeCell 的具名类型」的 `static`（UnsafeCell 藏在类型定义体里、声明行上不可见：数组槽体 `static S: [Slot; N]`、newtype 包裹 `static C: Wrap`），维护 `tools/writable_globals.txt` 的精确清单：

  path::symbol<TAB>group

键不含行号（行长漂移不破门）；新增/删除可写全局必须同刀改清单，否则
`--check` 红。`--update` 只补缺失/删陈旧，保留人工 group；新条目默认给
auto group，需要 owner 语义时手工改 group。

用法:
  python3 tools/writable_globals.py --list     # 当前清单（含 auto group）
  python3 tools/writable_globals.py --check    # 与清单精确对拍（CI/just check）
  python3 tools/writable_globals.py --update   # 生成/同步清单（保留已有 group）
  python3 tools/writable_globals.py --selftest # 门禁自检（a-3 U4 纪律，独占旗标）

口径:
  - 扫描面 = kernel/ mm/ sched/ ipc/ arch/ 的 `.rs`；
  - 排除 kernel/src/ktest.rs / kernel/src/bench.rs（测试/基准面另账）；
  - 只登记声明点，不把 `&'static mut` 局部/函数参数误算为全局；
  - 具名含 UnsafeCell 的类型按 crate 域收集（crate = 最近的含 Cargo.toml 的祖先目录，没有则取扫描面顶层目录）：struct/union/enum 定义体、type 别名右值里出现 UnsafeCell 的类型名，连同体内提到已收编类型名的类型（字段类型嵌套），并集到不动点；static 的类型文本（取到深度 0 的 `=` 或 `;` 为止）里出现其中任一名字即登记——漏报可写全局比误报危险，宁可保守收编；
  - 定义头的 where 子句整段跳过再取体：界（bounds）里的 `Fn(..)`、元组 `(A, B)`、数组 `[T; N]` 的括号与分号都不是体的边界——把界里的括号当体、把界里的分号当单元结构体，含 UnsafeCell 的类型就静默不进集合；
  - `use … UnsafeCell as 别名` 的别名在扫描前还原成 UnsafeCell（按文件）：直写 `static S: UC<u32>` 与定义体里的 `UC` 都走同一条判定——只认字面量则改名导入让直写规则与具名规则同时失明；
  - 注释/字符串先经 unsafe_audit.mask_rust 掩码，asm 字符串不误报。
"""
from __future__ import annotations

import re
import sys
from pathlib import Path, PurePosixPath

sys.path.insert(0, str(Path(__file__).resolve().parent))
from unsafe_audit import mask_rust  # noqa: E402（复用注释/字符串掩码）

REPO = Path(__file__).resolve().parent.parent
MANIFEST = REPO / "tools" / "writable_globals.txt"
SCAN_DIRS = ("kernel", "mm", "sched", "ipc", "arch")
TEST_FILES = {"kernel/src/ktest.rs", "kernel/src/bench.rs"}
GROUPS = ("boot", "arch", "page-table", "scheduler", "ipc", "telemetry", "other")

# 声明点：static mut NAME；static NAME: ...UnsafeCell...；static NAME: TYPE 而 TYPE 里出现同 crate 含 UnsafeCell 的具名类型名（_named_cell_statics）
RE_STATIC_MUT = re.compile(
    r"^[ \t]*(?:pub(?:\([^)]*\))?\s+)?static\s+mut\s+([A-Za-z_][A-Za-z0-9_]*)",
    re.MULTILINE,
)
RE_STATIC_CELL = re.compile(
    r"^[ \t]*(?:pub(?:\([^)]*\))?\s+)?static\s+([A-Za-z_][A-Za-z0-9_]*)"
    r"\s*:\s*[^;=]*UnsafeCell",
    re.MULTILINE,
)
# 带显式类型的非 mut static：类型文本自冒号后取（见 _until）
RE_STATIC_TYPED = re.compile(
    r"^[ \t]*(?:pub(?:\([^)]*\))?\s+)?static\s+([A-Za-z_][A-Za-z0-9_]*)\s*:",
    re.MULTILINE,
)
# 类型定义头（不锚行首：属性可同行）：体在随后的 { } 或 ( ) 内
RE_TYPE_HEAD = re.compile(r"\b(?:struct|union|enum)\s+([A-Za-z_][A-Za-z0-9_]*)")
# 类型别名：type NAME = 右值；右值里出现 UnsafeCell 同样是具名含 UnsafeCell 类型
RE_TYPE_ALIAS = re.compile(
    r"\btype\s+([A-Za-z_][A-Za-z0-9_]*)(?:\s*<[^;=]*>)?\s*=",
)
RE_IDENT = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
# 改名导入：`use … UnsafeCell as UC`（花括号分组内的同一形也命中——只认
# `UnsafeCell as 名字` 这一段，不解析 use 树）
RE_USE_CELL_ALIAS = re.compile(r"\bUnsafeCell\s+as\s+([A-Za-z_][A-Za-z0-9_]*)")


def _expand_cell_aliases(text: str) -> str:
    """掩码文本里 UnsafeCell 的改名导入别名还原成 UnsafeCell（整词替换）。

    只做文件内还原：别名的作用域本来就是文件内各模块，跨文件的 `pub use`
    再导出形不在对号面内（那种形下 static 的类型文本里出现的是再导出名，
    与字面量不同——由具名规则那一路兜不住时宁可保守：再导出方的 `pub use
    … as 名字` 同样被本正则命中并还原）。
    """
    for alias in sorted(set(RE_USE_CELL_ALIAS.findall(text))):
        text = re.sub(rf"(?<![A-Za-z0-9_]){re.escape(alias)}(?![A-Za-z0-9_])",
                      "UnsafeCell", text)
    return text


def _balanced(text: str, open_pos: int) -> int:
    """open_pos 处为开括号，返回配对闭括号的下标（掩码文本上配平；角括号跳过 `->`），不配平返回 -1。"""
    o = text[open_pos]
    c = {"{": "}", "(": ")", "[": "]", "<": ">"}[o]
    depth, i = 0, open_pos
    while i < len(text):
        if o == "<" and text.startswith("->", i):
            i += 2
            continue
        if text[i] == o:
            depth += 1
        elif text[i] == c:
            depth -= 1
            if depth == 0:
                return i
        i += 1
    return -1


def _until(text: str, start: int, stops: str) -> str:
    """text 自 start 起到深度 0 的首个 stops 字符为止的片段——方/圆/花括号内的字符不算（`[Slot; N]` 的分号、`[const { … }]` 的等号）。"""
    depth = 0
    for i in range(start, len(text)):
        ch = text[i]
        if ch in "[({":
            depth += 1
        elif ch in "])}":
            depth = max(0, depth - 1)
        elif depth == 0 and ch in stops:
            return text[start:i]
    return text[start:]


def auto_group(rel: str) -> str:
    """粗分 owner 组（首版自动分类；人工可改 group）。"""
    if rel.endswith(("mmu.rs", "mm.rs", "aspace.rs")):
        return "page-table"
    if rel.startswith("sched/") or rel.endswith(("smp.rs", "kern_lock.rs", "timer.rs")):
        return "scheduler"
    if rel.endswith("telemetry.rs"):
        return "telemetry"
    if rel.startswith("ipc/") or "/ipc/" in rel:
        return "ipc"
    if rel.endswith("main.rs") or rel.endswith("syscall.rs"):
        return "boot"
    if rel.startswith("arch/"):
        return "arch"
    return "other"


def crate_of(rel: str, repo: Path = REPO) -> str:
    """crate 域 = 最近的含 Cargo.toml 的祖先目录（没有则落到扫描面顶层目录）——具名类型只在同 crate 内对号。"""
    d = PurePosixPath(rel).parent
    while str(d) != ".":
        if (repo / d / "Cargo.toml").exists():
            return d.as_posix()
        d = d.parent
    return rel.split("/", 1)[0]


def _type_defs(text: str) -> dict[str, str]:
    """掩码文本里的具名类型定义 → 体文本：struct/union/enum 取 { } 或 ( ) 体，type 别名取右值；同名多处定义拼接（任一处含 UnsafeCell 即收编）。"""
    defs: dict[str, str] = {}
    for m in RE_TYPE_HEAD.finditer(text):
        name = m.group(1)
        i, n = m.end(), len(text)
        while i < n and text[i].isspace():
            i += 1
        if i < n and text[i] == "<":
            j = _balanced(text, i)  # 泛参数表跳过；不配平则原位续扫（多数形态仍能落到体开括号）
            i = j + 1 if j >= 0 else i
        # where 子句整段跳过：界里的 Fn(..)、(A, B)、[T; N] 的括号与分号都不是
        # 体的边界——括号按深度跳过，深度 0 上遇到 `{`（结构体/枚举体）、`(`
        # （元组体）或 `;`（单元结构体）才是体开括号。
        w = re.match(r"\s*where\b", text[i:])
        if w:
            i += w.end()
            depth = 0
            while i < n and not (depth == 0 and text[i] in "{;"):
                if text.startswith("->", i):
                    i += 2  # 返回箭头的 > 不是闭合角括号
                    continue
                ch = text[i]
                if ch == "(" and depth == 0:
                    # 深度 0 上的圆括号二选一：配平后紧跟 `;` 的是元组体的开括号
                    # （留给下方统一取体）；否则是界里的 Fn(..) / (A, B): Bound。
                    # 界内（`[(); N]`、`[(A, B); N]`）的圆括号在深度大于 0 处，
                    # 配平后的分号是数组的长度分隔，不是体的边界。
                    j = _balanced(text, i)
                    k = j + 1 if j >= 0 else i
                    while k < n and text[k].isspace():
                        k += 1
                    if j >= 0 and k < n and text[k] == ";":
                        break
                if ch in "[(<":
                    depth += 1
                elif ch in "])>":
                    depth = max(0, depth - 1)
                i += 1
        while i < n and text[i] not in "{;(":
            i += 1
        if i >= n or text[i] == ";":
            continue  # 单元结构体：无体
        close = _balanced(text, i)
        if close < 0:
            continue
        defs[name] = defs.get(name, "") + "\n" + text[i + 1:close]
    for m in RE_TYPE_ALIAS.finditer(text):
        defs[m.group(1)] = defs.get(m.group(1), "") + "\n" + _until(text, m.end(), ";")
    return defs


def _cell_types(defs: dict[str, str]) -> set[str]:
    """crate 域内含 UnsafeCell 的具名类型名：体文本直接出现 UnsafeCell 的，加上体内提到已收编类型名的（字段类型嵌套）——并集到不动点。"""
    hit = {name for name, body in defs.items() if "UnsafeCell" in body}
    while True:
        more = {name for name, body in defs.items()
                if name not in hit and hit.intersection(RE_IDENT.findall(body))}
        if not more:
            return hit
        hit |= more


def _named_cell_statics(text: str, cell_types: set[str]) -> set[str]:
    """static NAME: TYPE 而 TYPE 文本里出现已知含 UnsafeCell 的类型名——数组槽体（`[Slot; N]`）与 newtype 包裹（`Wrap(UnsafeCell<…>)`）都是这一形。"""
    names: set[str] = set()
    if not cell_types:
        return names
    for m in RE_STATIC_TYPED.finditer(text):
        if cell_types.intersection(RE_IDENT.findall(_until(text, m.end(), "=;"))):
            names.add(m.group(1))
    return names


def scan(repo: Path = REPO, roots: tuple[str, ...] = SCAN_DIRS,
         exclude: set[str] = TEST_FILES) -> dict[str, str]:
    """返回 {path::symbol: auto_group}，按 key 排序。

    repo / roots / exclude 是自检注入点（真跑取默认：本树、五个扫描面目录、
    测试与基准两件）。"""
    texts: dict[str, str] = {}
    for root in roots:
        for p in sorted((repo / root).rglob("*.rs")):
            rel = p.relative_to(repo).as_posix()
            if rel in exclude:
                continue
            texts[rel] = _expand_cell_aliases(mask_rust(p.read_text(encoding="utf-8")))
    # 具名含 UnsafeCell 的类型先按 crate 域集齐再匹配 static——定义可与 static 不同文件。
    defs_by_crate: dict[str, dict[str, str]] = {}
    for rel, text in texts.items():
        defs = defs_by_crate.setdefault(crate_of(rel, repo), {})
        for name, body in _type_defs(text).items():
            defs[name] = defs.get(name, "") + "\n" + body
    cell_by_crate = {c: _cell_types(d) for c, d in defs_by_crate.items()}
    found: dict[str, str] = {}
    for rel, text in texts.items():
        names = set(m.group(1) for m in RE_STATIC_MUT.finditer(text))
        names.update(m.group(1) for m in RE_STATIC_CELL.finditer(text))
        # 两轮同源取 crate 域（都带注入的 repo）：异号即串域或 KeyError。
        names.update(_named_cell_statics(text, cell_by_crate[crate_of(rel, repo)]))
        for name in names:
            found[f"{rel}::{name}"] = auto_group(rel)
    return dict(sorted(found.items()))


def parse_manifest() -> dict[str, str]:
    if not MANIFEST.exists():
        return {}
    out: dict[str, str] = {}
    for lineno, line in enumerate(MANIFEST.read_text(encoding="utf-8").splitlines(), 1):
        raw = line.strip()
        if not raw or raw.startswith("#"):
            continue
        key, sep, group = raw.partition("\t")
        key, group = key.strip(), group.strip()
        if not sep or not key or "::" not in key:
            raise SystemExit(f"{MANIFEST}:{lineno}: 期望 path::symbol<TAB>group，got {line!r}")
        if key in out:
            raise SystemExit(f"{MANIFEST}:{lineno}: 重复键 {key}")
        if group not in GROUPS:
            raise SystemExit(f"{MANIFEST}:{lineno}: group {group!r} 不在 {GROUPS}")
        out[key] = group
    return out


def write_manifest(current: dict[str, str], old: dict[str, str]) -> None:
    lines = [
        "# 可写全局清单（Ginux writable-globals 借法；路径::符号<TAB>owner-group）",
        "# 新 static mut 与含 UnsafeCell 的 static 必须入册；--update 只补缺失/删陈旧，保留人工 group。",
        "# 排除测试/基准：kernel/src/ktest.rs、kernel/src/bench.rs。",
        f"# groups: {', '.join(GROUPS)}",
        "",
    ]
    for key in sorted(current):
        lines.append(f"{key}\t{old.get(key, current[key])}")
    MANIFEST.write_text("\n".join(lines) + "\n", encoding="utf-8")


def selftest() -> int:
    """门禁自检（a-3 U4 纪律同款）——可写全局清单门禁自身的钉板。

    本工具是 just check / CI 的 static mut 入册执法面：扫描器坏 = 新增可写
    全局静默漏报或 --check 静默劣化。
    覆盖：
    - auto_group：粗分链七组（mmu/mm/aspace→页表、sched/锁计时→调度、
      telemetry、ipc 双形、main/syscall→boot、arch/ 前缀、兜底 other）
    - 声明点正则：static mut（含 pub/pub(crate) 可见性前缀）/ static:
      UnsafeCell 收、&'static mut 局部引用与普通 static 不误算、
      注释经 mask_rust 掩后不登记
    - 具名含 UnsafeCell 类型的 static：数组槽体 [Slot; N] / newtype 包裹 / 枚举 / 同行属性 / 字段类型嵌套 / type 别名 收，同 crate 跨文件收，普通 static、异 crate 同名类型、&'static mut 局部、注释与字符串 不误算；旧 UnsafeCell 正则对具名形零命中
    - parse_manifest：注释/空行滤过 + path::symbol<TAB>group 契约 +
      四种坏行 SystemExit（无 tab/无 ::/重复键/非法 group）
    - write_manifest：--update 只补缺删陈旧、人工 group 保留、
      新条目落 auto group、头四行结构钉板
    - 三态 main：子进程真跑合成树——--check 红分支（MISSING/STALE
      各自红字 + rc=1，含具名含 UnsafeCell 类型的 static）/ --update 收敛（更新后 --check 转绿 rc=0）/
      --list 键全集 + stderr 计数
    - live 树对拍：scan() 非空 + 键全 path::symbol 形 + group 全在册 +
      与 tools/writable_globals.txt 键集对拍（--check 语义不变量：
      人工 group 覆盖合法，不参与对拍红绿）+ manifest group 全在册
    - 确定性：scan() 两次全等（--check 对拍前提）
    - exit-code 契约：--selftest 独占守卫（组合旗标/未知旗标 rc=2）
    - scan() 注入面（合成树真跑 scan）：crate 域隔离（异 crate 同名类型不对号，
      含嵌套 crate a/inner 对 a）、不动点第二圈（两层字段嵌套）、where 子句带
      Fn/数组界的定义体、界内 `();` 与 `(A, B);` 的数组界（结构体体与元组体）、
      界内括号不当体的负例（同形界而体不含 UnsafeCell、界内括号里的 UnsafeCell
      不外溢成体）、带 where 子句的元组体、改名导入别名（直写 static 与定义体
      两路；Cell 的别名不收）、同 crate 跨文件——各带只差这一面的样本
    """
    import shutil
    import subprocess
    import tempfile

    failures: list[str] = []

    def check(name: str, cond, detail: str = "") -> None:
        print(f"  {'ok' if cond else 'FAIL'} {name}"
              + (f": {detail}" if not cond else ""))
        if not cond:
            failures.append(name)

    # --- 1. auto_group：分类链 ---
    for rel, want in [
        ("mm/mmu.rs", "page-table"), ("kernel/src/mm.rs", "page-table"),
        ("arch/aarch64/src/aspace.rs", "page-table"),
        ("sched/src/x.rs", "scheduler"),
        ("arch/aarch64/src/smp.rs", "scheduler"),
        ("kernel/src/kern_lock.rs", "scheduler"),
        ("arch/aarch64/src/timer.rs", "scheduler"),
        ("kernel/src/telemetry.rs", "telemetry"),
        ("ipc/src/x.rs", "ipc"), ("kernel/src/ipc/y.rs", "ipc"),
        ("kernel/src/main.rs", "boot"), ("kernel/src/syscall.rs", "boot"),
        ("arch/aarch64/src/x.rs", "arch"),
        ("kernel/src/foo.rs", "other"),
    ]:
        check(f"grp: {rel} → {want}", auto_group(rel) == want,
              auto_group(rel))

    # --- 2. 声明点正则（mask 后） ---
    for src, want_mut, want_cell in [
        ("static mut A: u32 = 0;", {"A"}, set()),
        ("pub static mut B: u8 = 1;", {"B"}, set()),
        ("pub(crate) static mut C: u8 = 1;", {"C"}, set()),
        ("static mut E;", {"E"}, set()),
        ("static mut NAME_2: usize = 0;", {"NAME_2"}, set()),
        ("static D: UnsafeCell<u32> = UnsafeCell::new(0);", set(), {"D"}),
        ("let x: &'static mut F = y;", set(), set()),
        ("static H: u32 = 0;", set(), set()),
        ("// static mut G: u32 = 0;", set(), set()),
        ("/* static mut GG: u32 = 0; */", set(), set()),
        ('let s = r#"static mut R: u32 = 0;"#;', set(), set()),
        ("static CELL: SyncUnsafeCell<u8> = SyncUnsafeCell::new(0);",
         set(), {"CELL"}),  # 变体形保守收编（漏报可写全局比误报危险）
    ]:
        m = mask_rust(src)
        mut_n = set(g.group(1) for g in RE_STATIC_MUT.finditer(m))
        cell_n = set(g.group(1) for g in RE_STATIC_CELL.finditer(m))
        check(f"re mut: {src[:34]!r}", mut_n == want_mut, f"{mut_n}")
        check(f"re cell: {src[:34]!r}", cell_n == want_cell, f"{cell_n}")

    # --- 2b. 具名含 UnsafeCell 类型的 static（数组槽体 / newtype 包裹） ---
    named_src = (
        "#[repr(C)]\npub struct Slot<T>\nwhere\n    T: Copy,\n{\n"
        "    used: AtomicBool,\n    obj: UnsafeCell<Option<T>>,\n}\n"
        "unsafe impl Sync for Slot<u8> {}\n"
        "static SLOTS: [Slot<u8>; SLOT_CAP] =\n"
        "    [const { Slot { used: AtomicBool::new(false), obj: UnsafeCell::new(None) } }; SLOT_CAP];\n"
        "struct Chain(UnsafeCell<Option<Box<u8>>>);\n"
        "static CHAIN: Chain = Chain(UnsafeCell::new(None));\n"
        "enum Holder { One(UnsafeCell<u16>), Two }\n"
        "static H: Holder = Holder::Two;\n"
        "#[repr(C)] pub struct Cfg { c: UnsafeCell<u8> }\n"
        "static CFG: Cfg = Cfg { c: UnsafeCell::new(0) };\n"
        "struct Heap { fl: UnsafeCell<[*mut u8; 4]> }\n"
        "struct Alt(Heap);\n"
        "static A: Alt = f();\n"
        "type Cell8 = UnsafeCell<u8>;\n"
        "static C8: Cell8 = UnsafeCell::new(0);\n"
        "static PLAIN: u32 = 0;\n"
        "struct NoCell { x: AtomicBool }\n"
        "static P: NoCell = NoCell { x: AtomicBool::new(false) };\n"
        "static Q: [NoCell; 4] = [NoCell { x: AtomicBool::new(false) }; 4];\n"
        "struct Unit;\nstruct Tup(u8);\nstatic T: Tup = Tup(0);\n"
        "type Plain = u8;\nstatic PP: Plain = 0;\n"
        "static mut M: [Slot<u8>; 2] = "
        "[const { Slot { used: AtomicBool::new(false), obj: UnsafeCell::new(None) } }; 2];\n"
        "let r: &'static mut Slot<u8> = y;\n"
        "// static Z: [Slot<u8>; 2] = "
        "[const { Slot { used: AtomicBool::new(false), obj: UnsafeCell::new(None) } }; 2];\n"
        'let s = r#"static W: Chain = Chain(UnsafeCell::new(None));"#;\n'
    )
    masked = mask_rust(named_src)
    ct = _cell_types(_type_defs(masked))
    named = _named_cell_statics(masked, ct)
    check("named: crate 域含 UnsafeCell 类型名全集（直接形 + 字段类型嵌套 + type 别名）",
          ct == {"Slot", "Chain", "Holder", "Cfg", "Heap", "Alt", "Cell8"},
          str(sorted(ct)))
    check("named: 数组槽体 / newtype 包裹 / 枚举 / 同行属性 / 嵌套 / 别名的 static 收",
          named == {"SLOTS", "CHAIN", "H", "CFG", "A", "C8"}, str(sorted(named)))
    check("named: 普通 static / 单元与元组结构体 / 无 UnsafeCell 的别名 / "
          "&'static mut 局部 / static mut / 注释与字符串 不收",
          not {"PLAIN", "P", "Q", "T", "PP", "r", "M", "Z", "W"} & named,
          str(sorted(named)))
    check("named: 旧 UnsafeCell 正则对具名形零命中（失明面由具名规则补）",
          set(g.group(1) for g in RE_STATIC_CELL.finditer(masked)) == set())
    check("named: 同 crate 跨文件（定义在甲文件、static 在乙文件）收",
          _named_cell_statics(mask_rust("static ALLOC2: Heap = Heap::new();\n"),
                              ct) == {"ALLOC2"})
    check("named: 空 crate 域不收（异 crate 同名类型不在对号面内）",
          _named_cell_statics(mask_rust("static X: Heap = f();\n"), set()) == set())
    for rel, want in [("kernel/src/main.rs", "kernel"),
                      ("arch/aarch64/src/mmu.rs", "arch/aarch64"),
                      ("sched/src/sched.rs", "sched")]:
        check(f"crate: {rel} → {want}", crate_of(rel) == want, crate_of(rel))

    # --- 2c. scan() 注入面：合成树 crate a（含嵌套 crate a/inner）与 b、无
    #     Cargo.toml 的 c/，四文件，键集逐条对账 ---

    def _synth(td: str) -> dict[str, str]:
        """合成树：crate a（lib.rs + other.rs）与其嵌套 crate a/inner（lib.rs）、crate b（lib.rs）、无 Cargo.toml 的 c/。"""
        t = Path(td)
        for d in ("a/src", "a/inner/src", "b/src", "c"):
            (t / d).mkdir(parents=True)
        for d in ("a", "a/inner", "b"):
            (t / d / "Cargo.toml").write_text("", encoding="utf-8")
        (t / "a" / "src" / "lib.rs").write_text(
            "use core::cell::{Cell as C, UnsafeCell as UC};\n"
            "struct Leaf { v: UC<u8> }\n"
            "struct Mid { l: Leaf }\n"
            "struct Top { m: Mid }\n"
            "struct WhereBox<T>\nwhere\n    T: Fn(u8) -> bool,\n    [T; 4]: Sized,\n"
            "{ c: UnsafeCell<T> }\n"
            "static TOP: Top = Top { m: Mid { l: Leaf { v: UC::new(0) } } };\n"
            "static WB: WhereBox<fn(u8) -> bool> = f();\n"
            "static ALIASED: UC<u32> = UC::new(0);\n"
            "struct TwBody<T> where T: Copy (UnsafeCell<T>);\n"
            "static TWB: TwBody<u8> = TwBody(UnsafeCell::new(0));\n"
            "static PLAIN: C<u8> = C::new(0);\n"
            # 界内 `();` 与 `(A, B);`：数组界的圆括号配平后随分号，不是体的边界
            "struct Ring<const N: usize> where [(); N]: Sized { buf: UnsafeCell<[u8; N]> }\n"
            "static RING: Ring<16> = Ring { buf: UnsafeCell::new([0; 16]) };\n"
            "struct Tbl<const N: usize> where [(u8, u16); N]: Copy { cells: UnsafeCell<[(u8, u16); N]> }\n"
            "static TBL: Tbl<4> = Tbl { cells: UnsafeCell::new([(0, 1); 4]) };\n"
            "struct TupB<const N: usize> where [u8; N]: Sized, [(u8, u16); N]: Copy "
            "(UnsafeCell<[u8; N]>);\n"
            "static TUPB: TupB<4> = TupB(UnsafeCell::new([0; 4]));\n"
            # 负例：体不含 UnsafeCell 的同形界不收；界内括号里的 UnsafeCell 不外溢成体
            "struct Probe<const N: usize> where [(); N]: Sized { raw: [u8; N] }\n"
            "static PROBE: Probe<8> = Probe { raw: [0; 8] };\n"
            "struct Bound<const N: usize> where [(UnsafeCell<u8>, u8); N]: Copy { marker: PhantomData<u8> }\n"
            "static BOUND: Bound<4> = Bound { marker: PhantomData };\n"
            # 与嵌套 crate a/inner 同名异体：a 的 Guard 不含 UnsafeCell
            "struct Guard { flag: AtomicBool }\n"
            "static GA: Guard = Guard { flag: AtomicBool::new(false) };\n",
            encoding="utf-8")
        (t / "a" / "src" / "other.rs").write_text(
            "static LEAFS: [Leaf; 2] = [const { Leaf { v: UnsafeCell::new(0) } }; 2];\n",
            encoding="utf-8")
        # 嵌套 crate：Cargo.toml 不在扫描根顶层——crate 域 = a/inner，不借 a 的类型域
        (t / "a" / "inner" / "src" / "lib.rs").write_text(
            "struct Guard { c: UnsafeCell<u8> }\n"
            "static GB: Guard = Guard { c: UnsafeCell::new(0) };\n",
            encoding="utf-8")
        (t / "b" / "src" / "lib.rs").write_text(
            # 异 crate 同名：b 的 Mid/Leaf 不含 UnsafeCell——不得借用 a 的类型域
            "struct Mid { x: u8 }\nstruct Leaf { y: u8 }\n"
            "static B: Mid = Mid { x: 0 };\n"
            "static BL: [Leaf; 1] = [Leaf { y: 0 }];\n"
            "static mut BM: u8 = 0;\n",
            encoding="utf-8")
        (t / "c" / "free.rs").write_text("static mut FREE: u16 = 0;\n", encoding="utf-8")
        return scan(repo=t, roots=("a", "b", "c"), exclude=set())

    with tempfile.TemporaryDirectory() as td:
        got = _synth(td)
        want = {"a/src/lib.rs::TOP", "a/src/lib.rs::WB", "a/src/lib.rs::ALIASED",
                "a/src/lib.rs::TWB", "a/src/lib.rs::RING", "a/src/lib.rs::TBL",
                "a/src/lib.rs::TUPB", "a/src/other.rs::LEAFS", "a/inner/src/lib.rs::GB",
                "b/src/lib.rs::BM", "c/free.rs::FREE"}
        check("scan: 合成树键集逐条对账（crate 域隔离 / 不动点第二圈 / where 子句体 / "
              "数组界内圆括号 / 嵌套 crate / 界内括号不当体的负例 / 改名导入别名 / "
              "同 crate 跨文件 / 无 Cargo.toml 目录）",
              set(got) == want, f"多={sorted(set(got) - want)} 少={sorted(want - set(got))}")
        check("scan: 异 crate 同名类型不收（b 的 Mid/Leaf 不含 UnsafeCell）",
              not {"b/src/lib.rs::B", "b/src/lib.rs::BL"} & set(got), str(sorted(got)))
        check("scan: where 界内 `();` 与 `(A, B);` 不当体——含 UnsafeCell 的结构体体"
              "（RING/TBL）与元组体（TUPB）三件收",
              {"a/src/lib.rs::RING", "a/src/lib.rs::TBL", "a/src/lib.rs::TUPB"} <= set(got),
              str(sorted(set(got))))
        check("scan: 界内括号不当体的负例——同形界而体不含 UnsafeCell 的 PROBE 不收、"
              "界内括号里的 UnsafeCell 不外溢成体（BOUND 不收）",
              not {"a/src/lib.rs::PROBE", "a/src/lib.rs::BOUND"} & set(got), str(sorted(got)))
        check("scan: 嵌套 crate（a/inner）按自身 crate 域对号——GB 收、a 域同名的 GA 不收",
              "a/inner/src/lib.rs::GB" in got and "a/src/lib.rs::GA" not in got, str(sorted(got)))
        check("scan: Cell 的改名导入不被当成 UnsafeCell 别名",
              "a/src/lib.rs::PLAIN" not in got)
        # 排除的文件其内的类型定义也一并不进 crate 域——other.rs 的 LEAFS 随之不收；
        # 嵌套 crate a/inner 自带类型定义，GB 不受牵连。
        check("scan: exclude 生效（排除 a/src/lib.rs 即少八件：七件 static + 丢了类型"
              "定义的 LEAFS；a/inner 的 GB 不受牵连）",
              set(scan(repo=Path(td), roots=("a", "b", "c"), exclude={"a/src/lib.rs"}))
              == {"a/inner/src/lib.rs::GB", "b/src/lib.rs::BM", "c/free.rs::FREE"})

    # --- 3. parse_manifest：契约 + 四坏行 ---
    with tempfile.TemporaryDirectory() as td:
        man = Path(td) / "wg.txt"
        man.write_text("a.rs::X\tother\n# 注释\n\nb.rs::Y\tboot\n",
                       encoding="utf-8")
        try:
            got = _parse_at(man)
            check("parse: 注释/空行滤过 + 键值对",
                  got == {"a.rs::X": "other", "b.rs::Y": "boot"}, str(got))
        except SystemExit as e:
            check("parse: 注释/空行滤过 + 键值对", False, str(e))
        for content, label in [
            ("a.rs::X other\n", "无 tab 拒"),
            ("aX other\n", "无 :: 拒"),
            ("a.rs::X\tother\na.rs::X\tboot\n", "重复键拒"),
            ("a.rs::X\tnogroup\n", "非法 group 拒"),
        ]:
            man.write_text(content, encoding="utf-8")
            try:
                _parse_at(man)
                check(f"parse: {label}", False, "未 SystemExit")
            except SystemExit:
                check(f"parse: {label}", True)

    # --- 4/5. 三态 main：子进程真跑合成树 ---
    with tempfile.TemporaryDirectory() as td:
        tdp = Path(td)
        (tdp / "tools").mkdir()
        shutil.copy(Path(__file__).resolve().parent / "unsafe_audit.py",
                    tdp / "tools" / "unsafe_audit.py")
        shim = tdp / "tools" / "writable_globals.py"
        shutil.copy(Path(__file__).resolve(), shim)
        src_dir = tdp / "kernel" / "src"
        src_dir.mkdir(parents=True)
        (src_dir / "x.rs").write_text(
            "pub static mut FOO: u32 = 0;\nstatic mut BAR: u8 = 1;\n"
            "struct Slot { c: UnsafeCell<u8> }\n"
            "static CELLS: [Slot; 2] = [const { Slot { c: UnsafeCell::new(0) } }; 2];\n",
            encoding="utf-8")
        (tdp / "tools" / "writable_globals.txt").write_text(
            "kernel/src/x.rs::FOO\tother\n", encoding="utf-8")

        def run(*args: str) -> subprocess.CompletedProcess:
            return subprocess.run(
                [sys.executable, str(shim), *args],
                capture_output=True, text=True, cwd=tdp)

        r = run("--check")
        check("main: --check 缺 BAR → MISSING 红 rc=1",
              r.returncode == 1 and "MISSING" in r.stderr
              and "kernel/src/x.rs::BAR" in r.stderr,
              f"rc={r.returncode}")
        check("main: --check 缺具名含 UnsafeCell 类型的 CELLS → MISSING 红",
              r.returncode == 1 and "MISSING kernel/src/x.rs::CELLS" in r.stderr,
              r.stderr.strip())
        (tdp / "tools" / "writable_globals.txt").write_text(
            "kernel/src/x.rs::FOO\tother\nkernel/src/x.rs::GONE\tother\n",
            encoding="utf-8")
        r = run("--check")
        check("main: --check 多 GONE → STALE 红 rc=1",
              r.returncode == 1 and "STALE" in r.stderr
              and "::GONE" in r.stderr, f"rc={r.returncode}")
        r = run("--update")
        man_txt = (tdp / "tools" / "writable_globals.txt").read_text(
            encoding="utf-8")
        lines = [ln for ln in man_txt.splitlines() if ln and not ln.startswith("#")]
        check("main: --update 收敛全集（FOO/BAR/CELLS 在、GONE 删）",
              r.returncode == 0
              and sorted(lines) == ["kernel/src/x.rs::BAR\tother",
                                    "kernel/src/x.rs::CELLS\tother",
                                    "kernel/src/x.rs::FOO\tother"],
              str(lines))
        check("main: --update 人工 group 保留",
              "kernel/src/x.rs::FOO\tother" in man_txt)
        r = run("--check")
        check("main: update 后 --check 转绿 rc=0",
              r.returncode == 0 and "ok (3 entries)" in r.stdout,
              f"rc={r.returncode} {r.stdout.strip()}")
        r = run("--list")
        check("main: --list 键全集 + stderr 计数",
              r.returncode == 0 and "::FOO" in r.stdout
              and "::BAR" in r.stdout and "::CELLS" in r.stdout
              and "3 writable globals" in r.stderr,
              r.stderr.strip())

    # --- 6. live 树对拍 + 确定性 ---
    live = scan()
    check("live: scan 非空", len(live) > 30, str(len(live)))
    check("live: 键全 path::symbol 形",
          all("::" in k and "\t" not in k for k in live))
    check("live: group 全在册", set(live.values()) <= set(GROUPS),
          str(set(live.values()) - set(GROUPS)))
    orig = parse_manifest()
    check("live: 与在册清单逐条对拍（--check 语义，键集）",
          set(orig) == set(live), f"only-scan={sorted(set(live) - set(orig))[:3]} "
                        f"only-man={sorted(set(orig) - set(live))[:3]}")
    check("live: 人工 group 覆盖合法（manifest group 全在册）",
          set(orig.values()) <= set(GROUPS),
          str(set(orig.values()) - set(GROUPS)))
    check("determ: scan 两次全等", scan() == live)

    print(f"\nwritable_globals selftest: "
          f"{'PASS' if not failures else 'FAIL'}（{len(failures)} 面红）"
          + ("" if failures else
             "—— 分类链/正则/具名含 UnsafeCell 类型/manifest 契约/三态 main 红绿分支/"
             "scan 注入面/live 对拍/确定性/exit-code"))
    return 1 if failures else 0


def _parse_at(path: Path) -> dict[str, str]:
    """selftest 辅助：在指定路径上跑 parse_manifest（不动全局 MANIFEST）。"""
    global MANIFEST
    saved = MANIFEST
    MANIFEST = path
    try:
        return parse_manifest()
    finally:
        MANIFEST = saved


def main() -> int:
    args = set(sys.argv[1:])
    if "--selftest" in args:
        if len(args) != 1:
            print("writable_globals: --selftest 须独占使用（无组合旗标）",
                  file=sys.stderr)
            return 2
        return selftest()
    if len(args) != 1 or not args & {"--list", "--check", "--update"}:
        print(__doc__, file=sys.stderr)
        return 2
    current = scan()
    if "--list" in args:
        for key, group in current.items():
            print(f"{key}\t{group}")
        print(f"# {len(current)} writable globals", file=sys.stderr)
        return 0
    old = parse_manifest()
    if "--update" in args:
        write_manifest(current, old)
        print(f"writable_globals: updated {MANIFEST.relative_to(REPO)} ({len(current)} entries)")
        return 0
    missing = sorted(set(current) - set(old))
    stale = sorted(set(old) - set(current))
    if missing or stale:
        for k in missing:
            print(f"MISSING {k}\t{current[k]}", file=sys.stderr)
        for k in stale:
            print(f"STALE   {k}\t{old[k]}", file=sys.stderr)
        print(
            "writable_globals: FAIL（新增/删除可写全局未入册；"
            "确认 owner 后跑 python3 tools/writable_globals.py --update）",
            file=sys.stderr,
        )
        return 1
    print(f"writable_globals: ok ({len(current)} entries)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
