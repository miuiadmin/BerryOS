### 方向 1/2/5 Watch 显示电源与采样静默（2027-01-01）

此前 `POWER_OFF=0 Hz` 只证明软件停帧，`--screen-off` 只改语义拒绝位；采样服务仍使用市电退避和常量 `false`，会在一秒内再次醒来。现在 Watch 在首帧后真正提交 OFF，`svcmgr` 只给 Watch 启用私有屏态报告，`guifbd` 与 PM 复用现有单向反馈端点。不增加进程礼物、内核调用或应用权限。帧提升是短租约，屏态是有序持续值；恢复时清旧帧、重采样，不能沿用前一代提升。

宿主先验：`berry-pwproto` 22 项、`berry-power` 默认 76 项与 `frame-probe` 79 项、Watch `svcmgr` 104 项、`guifbd` 111 项全部通过。真实硬件和整机周期唤醒仍独立计证。操作步骤见 [工具说明](../../tools/README.md)。
