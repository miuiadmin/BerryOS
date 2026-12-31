### 方向 4/12 x86 原盘与启动腿回执绑定（2026-12-31）

本片把 `tools/smoke-x86-desktop.py --verify` 的验收对象收成「给定
`x86-desktop` 原盘 + 同目录回执」：离线复核重新读取原盘 GPT/FAT 几何和
`BOOTX64.EFI`、`KERNEL.ELF`、`ROOTFS.CPI` 三件引导链，回执中保留三件的
摘要/尺寸和原盘尺寸；不再只依赖回执自填的 rootfs 摘要。回执 JSON 现在拒绝
重复键、关键布尔字段的整数/字符串替换、证据目录/日志/回执软链接，并以盘上
marker、运行拓扑和显式 `--verify` 选项对拍 `production`、`usb-keyboard`、
`negative-debug`、`crash-debug`、`hotplug-debug`/`hotplug-negative`、
`persistent`/`persistent-negative` 启动腿。热插拔负例要求关门回执为 PASS；正例
要求有序 `hot_stop`、`hot_restart`、`bounded_teardown`，重复
`process-names-dead` 关键行也判红。

与 #24 的差别：#24 已有原盘 SHA-256、rootfs 成员核对和停止事务顺序；本片把
原盘身份扩成实际三件引导链/几何，并把回执的腿身份和离线门判据重新从原盘、
串口、截图计算，专门覆盖 JSON 重键、类型漂移、跨腿回执和重复残留行的可复现
假阳性。没有修改 guest/kernel、svcmgr 停止事务、生产控制口、marker 或 debug
授权，也没有改 `smoke-x86-pointer.py`。

宿主复验：

```sh
python3 -B tools/smoke-x86-desktop.py --self-test
python3 -B tools/smoke-x86-pointer.py --self-test
```

本片未运行构建/QEMU；真实正负镜像仍以各自 `--output` 后的 `--verify` 回执为准。
