### 方向 2.4 持续刷新率仲裁：guifbd PANELARB 跨代 cap（2026-12-27）

`guifbd` 的 `PANELARB` 现在只接受 `berry-policy::TierProjection` 的 `TierReceipt` 投影结果：同代回执按 generation 去重，`max_refresh_hz` 与 `target_fps_cap` 的非零最小值形成唯一 refresh/FPS ceiling；vote、content/LFC、touch boost 与平台源均经该 ceiling 选择，源率超过 ceiling 时输出 `eco: panelarb cap=<hz> src=<hz>`。新的压力代在既有 serve-loop 帧预算内重读，收紧在当前帧强制切档并重臂现有 vsync 调度，恢复只回到新 ceiling 以内；a11y/effects 和协议 ABI 不变，svcmgr 不改。

宿主 `guifbd --lib` 增加跨代 cap、boost 不越帽、当前帧下调与恢复上限测试。`tools/smoke-tier-consume.py --diagnostics` 现在在同一 EFI/pflash 流程中编译 disposable `gfxdemo --features panelarb-soak`，连续运行至少 60 秒并按完成时间戳验证 60Hz receipt cap 下无超帽 cadence；真实面板/GPU 仍不由 QEMU 数字外推。
