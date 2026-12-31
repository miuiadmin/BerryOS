### 方向 4/10/12 x86 停止确认与二代重启（2027-01-01）

原 `undo` 遇到 WM DETACH 超时只记录日志，仍可进入下一代。用双代完整回执将第一次分离替换为 `WM detach failed rc=-110`，原版仍会在 `hot_stop=NOT_PROVEN` 时给出 `hot_restart=PASS`。

`StartTxn::rollback_managed` 在 launcher 回收后、wmd 回收前发一次分离请求；失败仍逆序回收其余服务并关闭控制和输入端，但保留错误、不重放已完成的回收、不准启动二代。失败的进程回收步骤留在待处理集合，由 init 退出统一撤权。原盘验证器同步要求第一代停止成功、二代握手与首帧、旧进程名失效以及最终回收。宿主分别覆盖超时、缺失、重复分离及回收失败。实际客户端分离超时属于宿主注入故障，不能拿正常 OVMF 正例替代负向注入。

验证入口：`X86_DESKTOP_HOTPLUG_DEBUG=1 just image-product x86-desktop` 后对同盘跑 `tools/smoke-x86-desktop.py --hotplug-debug` 和 `--hotplug-negative`。另用 `X86_DESKTOP_SESSION=persistent` 独立构建后跑 `--persistent` 和 `--persistent-negative`。每次以独立输出路径、同一条腿和同一原盘 `--verify`。两类变体仍只用于测试，不构成生产许可。
