### 方向 7/8/9/10（2027-01-01）

本轮只修 SDK 应用入口的正式 host 判据。`tools/gui_guard.py` 的退役依赖检查原先对 `alias`/`package` 只做精确连字符比较；Cargo 的包名还接受连字符与下划线等价拼写，因此 `old = { package = "berry_room" }`、`old = { package = "berry_nshfont" }` 会漏过退役依赖门。相同的精确比较也会让 `berry_sdk`、`berry_appwin`、`berry_ui` 变体无法进入实际 surface 判定。

修正：增加 Cargo 包身份归一函数，仅在退役依赖、退役 `guest-font-vmo` 特性与 SDK/legacy surface 识别时把 `_` 归一为 `-`；依赖键必须使用规范包名的原有精确检查、直接依赖 allowlist 与其余应用门保持不变。守卫 self-test 增加显式 `package="berry_room"`、`berry_room = "0.1"` 和 `berry_ui = { features = ["guest-font-vmo"] }` 下划线突变，缺陷回归会判红。

证据：

- 红（修正前的最小宿主反例）：`gui_guard.retired_errors("ALIAS", {"dependencies": {"legacy": {"package": "berry_room"}}})` 与 `berry_nshfont` 均返回 `[]`。
- 绿：`PYTHONDONTWRITEBYTECODE=1 python3 -B tools/gui_guard.py --self-test`；正样本、依赖身份对拍、下划线退役依赖突变、运行环 fs、fs 应答通道及系统栏安全区契约全绿。
- 绿：`PYTHONDONTWRITEBYTECODE=1 python3 -B tools/gui_guard.py`；现役 9 个 GUI app 全检通过。
- 绿：最小 host 对拍确认 `berry_room`/`berry_nshfont` 各返回退役依赖错误，`berry_sdk`/`berry_appwin`/`berry_ui` 下划线形分别进入 SDK/legacy surface 判定。

边界：证据仅覆盖 Python 静态 host 检查与临时内存夹具；未运行 Cargo、下载、QEMU、产品构建或真机，未改产品、ABI、锁、Rust、公共门禁配置，也未恢复 `berry-room`。
