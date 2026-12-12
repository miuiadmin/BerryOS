# berry-sdk (API Level 1)

BerryOS 官方应用开发套件（L4 门面层）：将 `crt0` 锚点、安全区与多形态窗口、`berry-fsclient` 文件存储、以及 `berry-ui` 组件引擎收口在统一安全抽象之后，消除应用代码中的 `unsafe`、裸 `berry_sys`、硬编码 `FRAME_VA` 与裸 `gp::encode_*`。

## 核心能力

- `app_entry!`: 自动注入 `crt0` 链接锚点、调用 `lock_svc_trampoline()` 锁定 EL0 `svc #0` 跳板窗口并校验 `argv[0] == manifest.entry`；
- 双特性形态：默认启用 `ui` 特性（含 `AppWindow`、`WindowMetrics`、`SizeClass` 与 `ui`）；无界面/后台应用可使用 `default-features = false` 零图形开销接入 `app_entry!`、`Storage` 与 `lifecycle`；
- `WindowMetrics` & `SizeClass`: 按运行时窗口逻辑宽度与五形态（`ServerHeadless` / `Watch` / `Phone` / `Tablet` / `Desktop`）计算响应式断点与预算策略；
- `Storage`：基于 `berry-fsclient` 的文件读写门面；`read_all` 在字节预算内读到协议终态，分片失败时返回错误而非部分内容。在并发更新下不提供一致性快照。`$appdata` 的范围由文件服务绑定的端点执行，SDK 路径检查不授予访问权；
- `AppWindow`: 托管 `berry-appwin` 建窗、安全区（`safe_insets`）、系统栏墨色与 `UiMain` 接入；
- `ui`: 再导出 `berry_ui::sdk` 冻结公开 API；配套开发者工具见 `tools/mkbui.py`（`.bui` 纯数据热重载）与 `berryctl caps/forms`。
