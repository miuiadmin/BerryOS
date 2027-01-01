# berry-sdk (API Level 1)

BerryOS 官方应用开发套件（L4 门面层）：将 `crt0` 锚点、安全区与多形态窗口、`berry-fsclient` 文件存储、以及 `berry-ui` 组件引擎收口在统一安全抽象之后，消除应用代码中的 `unsafe`、裸 `berry_sys`、硬编码 `FRAME_VA` 与裸 `gp::encode_*`。

## 核心能力

- `app_entry!`: 自动注入 `crt0` 链接锚点、调用 `lock_svc_trampoline()` 锁定 EL0 `svc #0` 跳板窗口并校验 `argv[0] == manifest.entry`；
- 双特性形态：默认启用 `ui` 特性（含 `AppWindow`、`WindowMetrics`、`SizeClass` 与 `ui`）；无界面/后台应用可使用 `default-features = false` 零图形开销接入 `app_entry!`、`Storage` 与 `lifecycle`；
- `WindowMetrics` & `SizeClass`：仅 `Watch` 外壳使用穿戴布局；手机（`Mobile`）、平板和桌面按窗口逻辑宽度以 600/840vp 分档，低于 320vp 仍为 `Compact`。`ServerHeadless` 仅参与形态策略，无图形外壳和窗口断点；
- `Storage`：`read_all` 在字节预算内读到协议终态（`more=false`）。后续分片失败时丢弃已读前缀；即使字节数恰好达到预算，仍须核对终态。并发更新下没有一致性快照保证。`$appdata` 由文件服务按端点绑定到应用私有 RAM 子树，不跨开机持久化；SDK 预检路径不授予访问权；
  - `Storage::available()` 检查应用的 `[VMO, fs, …]` 交付布局。首槽必须是非空、可读的 VMO，次槽非零。`$appdata` 首槽为每次启动新建的 4096 B 全零 VMO（仅 `READ | TRANSFER`），不是启动镜像；仅获准使用主端点的应用收到只读 rootfs VMO。无文件授权的 GUI 即使交付了 WM 占位别名也返回 `false`，有效路径的读写及查询返回 `NotGranted`，不发送文件 RPC。每笔操作重新判别，分片读只判一次。它不认证对端身份、不发授权，也不适用于启动器的专用 `[wm, fs, …]` 布局。
- `AppWindow`: 托管 `berry-appwin` 建窗、安全区（`safe_insets`）、系统栏墨色与 `UiMain` 接入；
- `gui::session::UiSession` + `AppConfig`: 开箱即用的 GUI 会话——`UiSession::open(AppConfig::new("app").with_font_family(FontFamily::Mono))` 一行完成铺到边建窗、系统共享矢量字库（Sans / Mono / Serif + 缺字自动回落）与符号包装配、安全区 / 样式 / 密度同步、字形存储区、整帧/行带清底渲染与提交投票；`poll_window` 自动跟安全区 / 样式 / 收起露出，`pump_input` 自动喂指针并把事件交回应用，`render_and_present` 一步闭环（或 `begin_present` + `poll_frame_done` + `wait_with` 自交错）；`FramePass::{Auto, Full, ClearBand}` 与 `frame_view`/`present_direct` 保留完全接管路径；`wait_with(&[WaitArm])` 把子进程通道等外部句柄并入主循环同一轮等待；
- `process`: 子进程与通道原语收口（`channel_pair` / `spawn_rootfs_elf` / `ChildHandles` / `SpawnSpec` / `probe_send` / `recv_once` / `poll_signal` / `terminate` / `dup_child_fs_gifts`），应用无需直接依赖 `berry-exec`/`berry-sys`；
- `fsdir`: 目录与元数据只读门面（`readdir_each` / `stat` / `statfs` / `fs_handle`，文件读写走 `storage`）；`park()`：设备侧常驻不退出收口。
- `ui`：再导出 `berry_ui::sdk` 冻结公开 API。`tools/mkbui.py` 离线校验 BUI1 视图数据，`berryctl caps/forms` 查询能力与形态。离线校验与调试路由不表示应用已在线重载视图。

## Tablet window migration contract

`WindowStateMigration` consumes a strict, paired `WM_EVT_CONFIGURE` (logical `vp`) and `WM_EVT_DISPLAY_METRICS` frame. The host contract test `window_metrics_migration` performs encode→parse before applying each pair, enforces monotonically increasing serials and matching window IDs, and preserves selected/focus/filter/pager identity while clamping only the scroll projection. It covers 599→600→840 and portrait→landscape→portrait, duplicate/out-of-order frames, malformed frames, and rejected density. This is an SDK/host projection contract only: it does not drive launcher runtime re-layout, reuse old NodeIds, or claim a physical tablet product.
