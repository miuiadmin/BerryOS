### 方向 5.4 CI signed-app 全矩阵三片并行（2026-12-27）
`tools/smoke-signed-app.py` 新增 `--shard I/N`，`tools/test-locked-policy.py` 的 `verify` 支持按片校验 receipt；ARM64 并行批把全矩阵腿拆成 3 片（每片约 7 靴、~5min），并行度回到 3 路并保持 `CARGO_BUILD_JOBS=2` 控争用。目标：把 PR418 实测 19.4min 的并行批（尾部 15.1min 单腿）压到 ~9min，ARM64 job 27.6min→~17min，回到与 test-host 16.3min 平衡。
