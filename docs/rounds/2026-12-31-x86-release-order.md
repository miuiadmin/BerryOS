### 方向 4.17c 与 12.9p 撤销次序复验（2026-12-31）

实际停机时 launcher 租约先撤，launcher 退出后 WM DETACH，依次回收 wmd、inputd，最后停 guifbd 才释放帧。旧 `_stop_receipt` 只查释放晚于 launcher，保留 17/17 与四次有序 reap、把帧释放移到 DETACH 之前也能过。现在两代热停、常驻和指针共用严格次序；重复 DETACH 或夹带失败行均不成立。离线指针复核另拒 JSON 重键、布尔与整数互换；带 `--image` 时复用真实磁盘检查，不把自填匹配摘要当成常驻产品盘。未改变来宾、协议和生产授权。

复现：`python3 -B tools/smoke-x86-desktop.py --self-test` 和 `python3 -B tools/smoke-x86-pointer.py --self-test`。负例包含早释后重算串口摘要仍报错的完整回执，不能只靠摘要拦下变异。

#### `55aa15256` 五次独立冷靴与原盘复核

两种既有受控变体各造一张 `x86-desktop` 原盘，先执行 `just verify-product-image x86-desktop`，再依次 `--output OUT` 和 `--verify OUT`，两次命令都显式传入 `--image IMG`。表中为盘和串口的 SHA-256 前 16 位。各次复核均通过，截图和原盘随即清除。

| 盘 | 命令（省略目录与镜像） | 串口 | 本腿已证 |
|---|---|---|---|
| `be06326c8b944cbf` | `smoke-x86-pointer.py --persistent` | `724724fa5612e221` | 分步按放、控制页、逆序撤销、控制台 |
| 同上 | `smoke-x86-desktop.py --persistent` | `8dd22ecfdc43c201` | 键入、显式停、读锁存、擦除、回显 |
| 同上 | `smoke-x86-desktop.py --persistent-negative` | `66c07fe6aa632424` | 未授页、停令无效、有界退出 |
| `ac2b18cf83a0df82` | `smoke-x86-desktop.py --hotplug-debug` | `dce4aae141596bcd` | 两代均按序停止、重启 |
| 同上 | `smoke-x86-desktop.py --hotplug-negative` | `c3fe9e5af7dc4774` | 关闭 UserDebug 时热插拔不生效 |

按放帧不等于打开应用。负例与热插拔腿只验证上述字段，不改变全桌面 `NOT_PROVEN`、生产控制权或外部虚拟机结论。
