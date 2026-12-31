### 方向 7/8/9/10（2027-01-01）

`tools/gui_guard.py` 的退役依赖检查原先对 `alias`/`package` 只做精确连字符比较，`old = { package = "berry_room" }`、`old = { package = "berry_nshfont" }` 会漏过退役依赖门。`berry_sdk`、`berry_appwin`、`berry_ui` 变体也会漏过界面识别。Rust 导入名可能相同，不代表 Cargo 包身份相同；因此只在发现违规或决定是否纳入检查时折叠拼写，不据此授予白名单资格。

修正：增加 Cargo 包身份归一函数，仅在退役依赖、退役 `guest-font-vmo` 特性与 SDK/legacy surface 识别时把 `_` 归一为 `-`；依赖键必须使用规范包名的原有精确检查、直接依赖 allowlist 与其余应用门保持不变。守卫 self-test 增加显式 `package="berry_room"`、`berry_room = "0.1"` 和 `berry_ui = { features = ["guest-font-vmo"] }` 下划线突变，缺陷回归会判红。

证据：

- 红（修正前的最小宿主反例）：`gui_guard.retired_errors("ALIAS", {"dependencies": {"legacy": {"package": "berry_room"}}})` 与 `berry_nshfont` 均返回 `[]`。
- 绿：`PYTHONDONTWRITEBYTECODE=1 python3 -B tools/gui_guard.py --self-test`；正样本、依赖身份对拍、下划线退役依赖突变、运行环 fs、fs 应答通道及系统栏安全区契约全绿。
- 绿：`PYTHONDONTWRITEBYTECODE=1 python3 -B tools/gui_guard.py`；现役 9 个 GUI app 全检通过。
- 绿：最小 host 对拍确认 `berry_room`/`berry_nshfont` 各返回退役依赖错误，`berry_sdk`/`berry_appwin`/`berry_ui` 下划线形分别进入 SDK/legacy surface 判定。

边界：证据仅覆盖 Python 静态 host 检查与临时内存夹具；未运行 Cargo、下载、QEMU、产品构建或真机，未改产品、ABI、锁、Rust、公共门禁配置，也未恢复 `berry-room`。
