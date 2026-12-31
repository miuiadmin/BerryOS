### 方向 2 / tier-transition（2026-12-31）

发现 `gui-wmd` 只在启动读取一次 `TierReceipt`，运行中压力世代变化时仍用旧的 `freeze_bg_strict` 放行后台 `SUBMIT`；`guifbd` 已消费同一世代的刷新率/FPS 帽。新增 `TierProjection::accept_newer_for_gfx` 统一处理世代门、G1 Raster2d 交集与无头拒绝；`gui-wmd` 仅在新 `SUBMIT` 收到且进入闸门前采样可读回执，不给空闲轮增加 syscall/句柄/唤醒，使热更新后的冻结位与 `guifbd` 的降档消费同步，且保留重复/旧世代幂等。宿主回归覆盖旧代/同代忽略、G4→G1 降档与恢复、来源错的无头拒绝及冻结位传递；客机实际热更新与低端设备帧率仍未在本轮证明。
