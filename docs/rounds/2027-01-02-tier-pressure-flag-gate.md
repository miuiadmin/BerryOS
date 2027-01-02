### 方向 2 能力分级宿主测试：test-tier-pressure --self-test 旗标门控（2027-01-02）

**缺陷**：`tools/test-tier-pressure.py` 的 `main` 为 `return self_test() if args.self_test else self_test()`——三目两分支完全相同，`--self-test` 是空操作旗标，不门控任何行为；docstring 宣称「须带 --self-test 运行」，实际带不带都跑同一套宿主变异自测。纯宿主复现：不带旗标仍执行全套自测并打印 PASS，与带旗标一致。

**裁决与实现**：该工具是纯宿主变异测试（无其它运行模式），旗标必须真实门控。`main` 改为无 `--self-test` 时 `parser.error`（用法错误，退出 2），带旗标才跑 `self_test()`。justfile:974 本就带旗标调用，接线不变。

**机验**：`python3 -B tools/test-tier-pressure.py --self-test` → PASS（host model: missing/rejected/outstanding/reconciled/superseded）；不带旗标 → 退出 2 用法错误。自测接 `just test-host`（justfile:974）。

**边界**：本批只修旗标门控，不改 tier-pressure 模型/变异集；纯宿主，无 QEMU/真机声明。