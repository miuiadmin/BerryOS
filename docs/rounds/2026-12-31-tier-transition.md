### 方向 2 / tier-transition（2026-12-31）

`gui-wmd` 原来只在启动读取一次 `TierReceipt`，且排队的 `SUBMIT` 在真正转发前不再核焦点。现用 `TierProjection::accept_newer_for_gfx` 与 `guifbd` 共用严格升代、G1 Raster2d 交集和无头拒绝。新到及让位队首的请求均经过 `present_gate`；仅已知后台应用面采样，前台、空闲、队列 Hold 均不增加 syscall、句柄或唤醒。冻结时关收随行句柄并回复 ST_BUSY；入队本身不再提前复制窗口快照。

宿主回归覆盖前台不读、等待期间换焦、切入冻结、旧代/同代/读失败保持、下一代解除冻结与刷新帽恢复。回执由内核现有 Process MANAGE 路径读取，无新增权限。此处不将启动时消费当作真机动态调档或功耗实测。

`berry-policy` 13/13、`gui-wmd` 84/84、`guifbd` 111/111；`smoke-tier-consume.py --self-test` 及图形能力 25 个变异通过。`1a2d4823f` 下 `python3 -B tools/smoke-tier-loop.py --output <新目录>` 实跑 ARM64 TCG 内核，`base_gen=54`，drop/recover/stable/mm 与应用批次完成，串口 SHA-256 `3b8407874945092096401ed1b410cdf1ce21dc5032866f37e7eb129d81f3740c`。该靴证明内核压力循环，不替代两个窗口在线争用下的 GPU 计量。
