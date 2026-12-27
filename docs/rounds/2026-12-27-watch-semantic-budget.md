### 方向 2.7 Watch 语义树低预算合同（2026-12-27）

在现有 `berry.semantic-tree.v1` / TREE_QUERY v1 记录面上补齐手表按需语义投影合同：`berry-ui` 新增 `dump_watch_a11y_snapshot`，仅接受调用方提供的 scratch 与 wire 缓冲，并要求显式能力准入；`screen_off` 请求在投影前拒绝，4 条 P0 记录（每条 52B）是单次上限，caller 双缓冲预算为 512B。第 5 条、短缓冲或手机/桌面级 40 条大缓冲均整次失败，输出保持原值；实现不引入 collector、堆分配、轮询、syscall 或 wire ABI。

新增 `user/berry-ui/tests/watch_semantic_budget.rs` 覆盖 under/at/over-boundary、能力拒绝、熄屏拒绝、输出不变和跨形态大缓冲拒绝；新增 `tools/test-watch-semantic-budget.py` 绑定 watch-shell、tierface、berry-power、TREE_QUERY 现行 ABI 与 1MiB/dynamic-heap-off 事实，并以 20 项 host mutation/boundary 检查发出 `berry.watch-semantic-budget.v1` 回执。宿主合同为 `PROVEN`；watch guest、GUI ready、熄屏唤醒计数、电池侧功耗与真机硬件均保持 `NOT_PROVEN`。

验收命令：`python3 -B tools/test-watch-semantic-budget.py --self-test`、`python3 -B tools/test-watch-semantic-budget.py`、`CARGO_TARGET_DIR=cargo-target cargo nextest run --manifest-path user/berry-ui/Cargo.toml --target "$(rustc --print host-tuple)"`。
