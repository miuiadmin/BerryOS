#!/usr/bin/env python3
"""svc_registry_check —— SVC 落类注册表三方对拍（W3-Q67 执法件）。

单源纪律：号→锁类的唯一事实源是 `berry-svcface` 的 `REGISTRY`（固定项数见 EXPECT_ENTRIES，
`(nr, class)` 对）。`kernel/src/syscall.rs install()` 的 `reg()`
字面量与 `arch/aarch64/src/kern_lock.rs` 的六类常量 re-export 都是消费面
——漂移（改一处忘另一处）在编译期无咬合：reg() 吃的是 NR_* 常量与
SVC_CLASS_* 常量，值相同名字对不上也照编。本脚本按文本解析三方对拍：

  1. `kernel/src/abi_gen.rs` 的 `pub const NR_*: usize = <val>`（含
     syscall.rs 内联 `const NR_*`）——号值域；
  2. `kernel/src/syscall.rs install()` 的 `reg(NR_X | 0xNN, fn, SVC_CLASS_Y)`
     ——逐号检查安装表；
  3. `svcface/src/lib.rs` 的 `REGISTRY: &[(u8, u8)]`——实存表。

判据（任一失配退出 1）：
  - install() 行数 == REGISTRY 项数 == EXPECT_ENTRIES；
  - 逐号 (nr 值, 类常量名) 全等（序不敏感；install 侧 NR_* 先经 1 解析成值）；
  - REGISTRY 无重复号；
  - install()/REGISTRY 引用的 SVC_CLASS_* 常量名都在 svcface lib.rs 定义。

用法：`python3 tools/svc_registry_check.py [--check]`（无参数重产模式
保留给未来扩展——当前只有判序面，行为与 --check 一致）；`--selftest` =
解析器与判序面的合成夹具钉板（11 腿，零读真 kernel/svcface，挂 test-host）。
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXPECT_ENTRIES = 59  # 55（0x44 process_pledge 在内）+ Wave 2CJ 0x63 timer_set + CP-14 0x64 process_stats + CP-10 0x65/0x66 power_cap_commit / power_uclamp_commit


def parse_nr_consts(texts: dict | None = None) -> dict:
    """NR_* 号常量值域：abi_gen.rs 全量 + syscall.rs 内联 const。

    `texts` = {相对路径: 文本} 合成注入面（自检用）；缺省读 ROOT 真树。
    """
    nrs: dict[str, int] = {}
    for rel in ("kernel/src/abi_gen.rs", "kernel/src/syscall.rs"):
        text = texts[rel] if texts is not None else (ROOT / rel).read_text(encoding="utf-8")
        for m in re.finditer(
            r"^\s*(?:pub )?const (NR_\w+):\s*usize\s*=\s*(0x[0-9A-Fa-f]+|\d+)\s*;",
            text,
            re.M,
        ):
            nrs[m.group(1)] = int(m.group(2), 0)
    return nrs


def parse_install(text: str | None = None) -> list:
    """install() 的 reg() 行 → [(nr_value, SVC_CLASS_*, 原始号token)]。"""
    if text is None:
        text = (ROOT / "kernel/src/syscall.rs").read_text(encoding="utf-8")
    out = []
    for m in re.finditer(
        r"reg\(\s*(NR_\w+|0x[0-9A-Fa-f]+)\s*,\s*\w+\s*,\s*(SVC_CLASS_\w+)\s*\)",
        text,
    ):
        tok = m.group(1)
        out.append((tok, m.group(2)))
    return out


def parse_registry(text: str | None = None) -> list:
    """svcface REGISTRY 字面量表 → [(nr_value, SVC_CLASS_*)]。"""
    if text is None:
        text = (ROOT / "svcface/src/lib.rs").read_text(encoding="utf-8")
    m = re.search(r"pub const REGISTRY[^=]*=\s*&\[(.*?)\]\s*;", text, re.S)
    if not m:
        raise SystemExit("svc_registry_check: REGISTRY 块未找到（svcface/src/lib.rs）")
    return [
        (int(a, 16), b)
        for a, b in re.findall(r"\(\s*(0x[0-9A-Fa-f]+)\s*,\s*(SVC_CLASS_\w+)\s*\)", m.group(1))
    ]


def defined_class_consts(text: str | None = None) -> set:
    if text is None:
        text = (ROOT / "svcface/src/lib.rs").read_text(encoding="utf-8")
    return set(re.findall(r"pub const (SVC_CLASS_\w+):\s*u8", text))


def _check(nrs: dict, install_tok: list, registry: list, defined: set) -> list:
    """纯判序面：四输入 → 失败清单（空 = 过）。main / selftest 共用单源。"""
    fails: list[str] = []

    def want(n: int, got: int, msg: str):
        if got != n:
            fails.append(f"{msg}: 期望 {n} 实得 {got}")

    want(EXPECT_ENTRIES, len(install_tok), "install() reg() 行数")
    want(EXPECT_ENTRIES, len(registry), "REGISTRY 项数")

    install = []
    for tok, cls in install_tok:
        if tok.startswith("0x"):
            val = int(tok, 0)
        elif tok in nrs:
            val = nrs[tok]
        else:
            fails.append(f"install() 号 token {tok} 未在 NR 常量域解析到")
            continue
        install.append((val, cls))

    inst_map = dict(install)
    if len(inst_map) != len(install):
        fails.append("install() 存在重复号")
    reg_map = dict(registry)
    if len(reg_map) != len(registry):
        fails.append("REGISTRY 存在重复号")

    for val in sorted(set(inst_map) | set(reg_map)):
        a, b = inst_map.get(val), reg_map.get(val)
        if a != b:
            fails.append(f"nr={val:#04x} 失配: install={a} REGISTRY={b}")

    for name in sorted({c for _, c in install} | {c for _, c in registry}):
        if name not in defined:
            fails.append(f"类常量 {name} 未在 svcface lib.rs 定义")
    return fails


def main() -> int:
    fails = _check(parse_nr_consts(), parse_install(), parse_registry(), defined_class_consts())
    if fails:
        print("svc_registry_check: FAIL")
        for f in fails:
            print("  -", f)
        return 1
    print(f"svc_registry_check: PASS（{EXPECT_ENTRIES} 号三方对拍零失配——"
          f"install() ↔ REGISTRY ↔ NR 常量域）")
    return 0


# ---------------------------------------------------------------------------
# --selftest：解析器与判序面的合成夹具钉板（2026-11-25 W1）。门禁件自身
# 零自检 = 解析器坏则门禁静默假绿/假红（判例族「有执法无自检」）。夹具
# 全合成，零读真 kernel/svcface 文件；REGISTRY 项数按 EXPECT_ENTRIES 机械
# 生成，改号不破自检。腿：绿面 / 单项类替换 / install 行数漂移 / 重复号 /
# 未定义类常量 / NR token 未解析 / 十六进制 token 直取 / REGISTRY 块缺席。
# ---------------------------------------------------------------------------
def _selftest() -> int:
    n = EXPECT_ENTRIES
    # 类名带下划线段（真树形如 SVC_CLASS_RW_LOCK）：钉 install/REGISTRY 类名
    # 捕获臂 \w+ 不被收窄成 [A-Z]+。
    classes = ["SVC_CLASS_A_LOCK", "SVC_CLASS_B_SEM", "SVC_CLASS_C_RAW"]
    cls_defs = "\n".join(f"pub const {c}: u8 = {i};" for i, c in enumerate(classes))
    svc_ok = (
        "pub const X: u8 = 1;\n"
        + cls_defs
        + "\npub const REGISTRY: &[(u8, u8)] = &[\n"
        + "".join(f"    (0x{i + 1:02x}, {classes[i % 3]}),\n" for i in range(n))
        + "];\n"
    )
    abi_ok = "\n".join(f"pub const NR_{i + 1}: usize = 0x{i + 1:02x};" for i in range(n)) + "\n"
    syscall_ok = (
        "fn install() {\n"
        + "".join(f"    reg(NR_{i + 1}, sys_{i + 1}, {classes[i % 3]});\n" for i in range(n))
        + "}\n"
    )

    def run(abi=abi_ok, syscall=syscall_ok, svc=svc_ok):
        return _check(
            parse_nr_consts({"kernel/src/abi_gen.rs": abi, "kernel/src/syscall.rs": syscall}),
            parse_install(syscall),
            parse_registry(svc),
            defined_class_consts(svc),
        )

    legs: list[tuple[str, bool, str]] = []
    fails = run()
    legs.append(("green_scene_passes", not fails, f"期望零失败实得 {fails[:2]}"))

    # 单项类替换：install 第 3 行 B→C，REGISTRY 不动 → nr=3 失配恰 1 条。
    bad_sys = syscall_ok.replace(f"reg(NR_3, sys_3, {classes[2 % 3]})",
                                 f"reg(NR_3, sys_3, {classes[0]})", 1)
    fails = run(syscall=bad_sys)
    hit = [f for f in fails if f.startswith("nr=0x03 失配")]
    legs.append(("single_class_swap_bites", len(hit) == 1 and len(fails) == 1, f"实得 {fails}"))

    # install 行数漂移：删末行 → 两处计数告警。
    fails = run(syscall=syscall_ok.replace(f"    reg(NR_{n}, sys_{n}, {classes[(n - 1) % 3]});\n", "", 1))
    legs.append(("install_count_drift_bites",
                 any("install() reg() 行数: 期望" in f for f in fails) and len(fails) > 0, f"实得 {fails}"))

    # REGISTRY 重复号：末项号改成首项号 → 重复号 + 计数不变但 map 缩。
    dup = svc_ok.replace(f"(0x{n:02x},", "(0x01,", 1)
    fails = run(svc=dup)
    legs.append(("registry_dup_nr_bites", any("REGISTRY 存在重复号" in f for f in fails), f"实得 {fails}"))

    # install 侧重复号：第 2 行号改成 NR_1 → install() 存在重复号 + nr=2 缺席。
    dupi = syscall_ok.replace("    reg(NR_2, sys_2,", "    reg(NR_1, sys_2,", 1)
    fails = run(syscall=dupi)
    legs.append(("install_dup_nr_bites", any("install() 存在重复号" in f for f in fails), f"实得 {fails}"))

    # install 侧未定义类常量：第 4 行类名换 SVC_CLASS_Z（svcface 未定义）。
    unde = syscall_ok.replace(f"reg(NR_4, sys_4, {classes[3 % 3]})", "reg(NR_4, sys_4, SVC_CLASS_Z)", 1)
    fails = run(syscall=unde)
    legs.append(("install_undefined_class_bites",
                 any(f.startswith("类常量 SVC_CLASS_Z 未在") for f in fails), f"实得 {fails}"))

    # 未定义类常量：REGISTRY 末项引用 SVC_CLASS_Z（断言钉告警文案前缀，不被
    # 失配行里的类名回显冒充）。
    undef = svc_ok.replace(f"(0x{n:02x}, {classes[(n - 1) % 3]})", f"(0x{n:02x}, SVC_CLASS_Z)", 1)
    fails = run(svc=undef)
    legs.append(("undefined_class_const_bites",
                 any(f.startswith("类常量 SVC_CLASS_Z 未在") for f in fails), f"实得 {fails}"))

    # NR token 未解析：install 引用 NR_999（NR 域无）。
    fails = run(syscall=syscall_ok.replace("reg(NR_1,", "reg(NR_999,", 1))
    legs.append(("unresolved_nr_token_bites",
                 any("NR_999" in f for f in fails), f"实得 {fails}"))

    # 十六进制 token 直取：install 用 0x01 字面量替换 NR_1 → 仍绿。
    fails = run(syscall=syscall_ok.replace("reg(NR_1,", "reg(0x01,", 1))
    legs.append(("hex_token_resolves_without_nr", not fails, f"期望零失败实得 {fails[:2]}"))

    # 解析器形状钉板：NR 常量十进制形与 0x 形同值；内联 const（非 pub）同收。
    nr = parse_nr_consts({"kernel/src/abi_gen.rs": "pub const NR_X: usize = 7;\n",
                          "kernel/src/syscall.rs": "    const NR_Y: usize = 0x10;\n"})
    legs.append(("nr_consts_decimal_hex_inline", nr == {"NR_X": 7, "NR_Y": 16}, f"实得 {nr}"))

    # REGISTRY 块缺席 → SystemExit（非静默空表）。
    try:
        parse_registry("pub const OTHER: u8 = 0;\n")
        raised = False
    except SystemExit:
        raised = True
    legs.append(("registry_block_missing_raises", raised, "期望 SystemExit 未抛"))

    bad = [name for name, ok, _ in legs if not ok]
    for name, ok, detail in legs:
        print(f"svc_registry_check selftest {'ok ' if ok else 'FAIL'} {name}" + ("" if ok else f"  {detail}"))
    if bad:
        print(f"svc_registry_check selftest: FAIL（{len(bad)} 腿红）")
        return 1
    print(f"svc_registry_check selftest: PASS（{len(legs)} 腿）")
    return 0


if __name__ == "__main__":
    sys.exit(_selftest() if "--selftest" in sys.argv[1:] else main())
