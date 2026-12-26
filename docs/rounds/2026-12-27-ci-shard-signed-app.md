### 方向 5.4 CI signed-app 全矩阵三片并行（2026-12-27）
`tools/smoke-signed-app.py` 新增 `--shard I/N`，`tools/test-locked-policy.py` 的 `verify` 支持按片校验 receipt；ARM64 并行批把全矩阵腿拆成 3 片（每片约 7 靴、~5min），保持 2 路并行 + `CARGO_BUILD_JOBS=2`。目标：把 PR418 实测 19.4min 的并行批（尾部 15.1min 单腿）压到 ~13min，ARM64 job 27.6min→~22min，消除长腿尾（PR419 首跑试 3 路时 9 线程争用令 tree-layout 靴超时，改回 2 路）。
