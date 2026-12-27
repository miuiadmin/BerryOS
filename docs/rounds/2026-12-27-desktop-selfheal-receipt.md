### 方向 4.8 桌面自愈 runtime receipt（2026-12-27）

4.7 的 `StartTxn`/`undo` 监督合同与四 GUI child 故障选择器在本轮完成了
host contract 扩展：`kill-guifbd`、`kill-gui-inputd`、`kill-gui-wmd`、
`kill-launcher`、`kill-guifbd-exhaust` 的解析、stage 映射和耗尽矩阵均由
`tools/smoke-desktop-selfheal.py --self-test` 覆盖。host synthetic replay 保留
`berry.desktop-selfheal.v1` 字段分层：`detected`、`reaped`、`rolled_back`、
`restarted`、`process_recovered` 与独立的 `tree_ready=NOT_PROVEN` /
`tree_ok=NOT_PROVEN` / `reason=semantic-tree-not-observed-by-runtime-supervisor`。

正式 svcmgr pager 预算是本轮硬门：origin/main 同布局 `.bss` 末端
`0x2d5a0`；runtime receipt 实现将 `.text/.rodata` 推高约 2.4KiB，实测
`rw_end=0x33b60`，只剩 1184B，低于冻结的 2048B margin。为保持预算绿，
本轮不提交运行期 receipt emitter、真实 selector injection 或 retry-exhaustion
监督代码；生产 svcmgr 继续使用 4.7 原路径，不新增 ABI、pager/window 或句柄。
当前提交形 budget-safe fallback 的正式检查为 `rw_end=0x33478`、
`bss_headroom=2952B`、`flat_size=212992B/flat_max=212992B`。

因此 EFI/pflash 四 child 与 exhaustion 在本轮明确记为：
`NOT_PROVEN(reason=runtime emitter omitted for formal svcmgr budget)`；host
synthetic replay 不冒充客机 receipt。GUI 语义树同样固定 `NOT_PROVEN`，不能由
进程存活推断。后续片需先把 runtime receipt 压入 2048B margin，再重新生成
svcmgr flat、运行 EFI/pflash bounded legs，并以客机串口 receipt 作为证据。

验收入口：

```sh
python3 -B tools/smoke-desktop-selfheal.py --self-test
python3 -B tools/test-desktop-rollback.py --self-test
python3 -B tools/check-svcmgr-budget.py --self-test
```

本轮正式预算应使用 `user/cargo-target/aarch64-unknown-none/release/svcmgr`
与 `kernel/src/userbins/svcmgr.bin` 检查；代码、host contract 与本 round 文档
是唯一追踪变更，构建产物均在收口前清理。
