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

#### 集成实测

`ad1869200` 使用 `berry.x86-desktop.v9`，复用 `imgledger` 核 GPT 与分区、`image_arch` 核 PE32+ EFI 及 ELF64 的目标机器，禁止将普通 FAT/MBR 或异构 ELF 当作桌面原盘。`--verify` 再核 PPM 普通文件身份与重算字段的 JSON 类型。旧 v8 是历史记录，不自动升格。

两种门控盘都经 `just image-product x86-desktop` 和 `just verify-product-image x86-desktop`，原盘各 118489088 B。每次用相同 `--image`、相同腿选项分别跑 `--output` 和 `--verify`。常驻盘 `426904876ee66514…` 的 `--persistent` 与 `--persistent-negative` 串口前缀为 `79f1441ba72711db` 和 `52d0be1f11b7e73d`；热插拔盘 `d13d8a3ca82139dd…` 的 `--hotplug-debug` 与 `--hotplug-negative` 分别为 `ae1e28b54a321b7f` 和 `04f461238ec24a42`。四次 OVMF/TCG 实靴与原盘复核通过，原盘摘要均不变。

四次互换正负腿，以及两份正例各自注入 `leg` 重键、整数替换布尔值、内核尺寸加一、镜像用软链代替，共 12 项分别返回 1。只证各自的门控场景，非生产控制权、VMware 或 VirtualBox 启动凭证。
