# berry-sdk (API Level 1)

BerryOS 官方应用开发套件（L4 门面层）：将 `crt0` 锚点、安全区与多形态窗口、`berry-fsclient` 文件存储、以及 `berry-ui` 组件引擎收口在统一安全抽象之后，消除应用代码中的 `unsafe`、裸 `berry_sys`、硬编码 `FRAME_VA` 与裸 `gp::encode_*`。

## 核心能力

- `app_entry!`: 自动注入 `crt0` 链接锚点、调用 `lock_svc_trampoline()` 锁定 EL0 `svc #0` 跳板窗口并校验 `argv[0] == manifest.entry`；
- 双特性形态：默认启用 `ui` 特性（含 `AppWindow`、`WindowMetrics`、`SizeClass` 与 `ui`）；无界面/后台应用可使用 `default-features = false` 零图形开销接入 `app_entry!`、`Storage` 与 `lifecycle`；
- `WindowMetrics` & `SizeClass`：仅 `Watch` 外壳使用穿戴布局；手机（`Mobile`）、平板和桌面按窗口逻辑宽度以 600/840vp 分档，低于 320vp 仍为 `Compact`。`ServerHeadless` 仅参与形态策略，无图形外壳和窗口断点；
- `Storage`：`read_all` 在字节预算内读到协议终态（`more=false`）。后续分片失败时丢弃已读前缀；即使字节数恰好达到预算，仍须核对终态。并发更新下没有一致性快照保证。`$appdata` 由文件服务按端点绑定到应用私有 RAM 子树，不跨开机持久化；SDK 预检路径不授予访问权；
  - `Storage::available()` 检查应用的 `[VMO, fs, …]` 交付布局。首槽必须是非空、可读的 VMO，次槽非零。`$appdata` 首槽为每次启动新建的 4096 B 全零 VMO（仅 `READ | TRANSFER`），不是启动镜像；仅获准使用主端点的应用收到只读 rootfs VMO。无文件授权的 GUI 即使交付了 WM 占位别名也返回 `false`，有效路径的读写及查询返回 `NotGranted`，不发送文件 RPC。每笔操作重新判别，分片读只判一次。它不认证对端身份、不发授权，也不适用于启动器的专用 `[wm, fs, …]` 布局。
- `AppWindow`: 托管 `berry-appwin` 建窗、安全区（`safe_insets`）、系统栏墨色与 `UiMain` 接入；
- `ui`：再导出 `berry_ui::sdk` 冻结公开 API。`tools/mkbui.py` 离线校验 BUI1 视图数据，`berryctl caps/forms` 查询能力与形态。离线校验与调试路由不表示应用已在线重载视图。

## SharedPixels 帧租约

`SharedPixels::new` 接管唯一的进程期像素板。读、写、录制与软件回放由同一帧线程（`single-frame-thread`）串行执行。`SharedPixels::regen` 只在帧间独占写入；闭包内禁止重入 `get`、`pixels` 或 `regen`。

读租约覆盖整帧：`render/record` 时，`IconSource::pixels` 经 `SharedPixels::get` 取得的切片由 `ImageSrc` 传给 `CommandEncoder`。`finish` 只转移借用；必须等 `Queue::submit` 同步返回且 `DisplayList` 离开作用域（`drop`），才能再调 `SharedPixels::regen`。无绘制且没有取得读租约时可跳帧。相机在 `out.drew` 分支内还要按 `gui.submit` → `frame_callback` → `release` 完成窗口送帧，退出该分支后下一轮才可改写。

`IconSource` 没有 `Send` 或 `Sync` 超 trait；原子加载指针不保护像素内容。`gui.rs` 中关于调用内消费和跨线程约束的旧注释与实际借用链不符，使用方以本节为准。该约定不是 Rust 类型层的排他保证，不证明别名问题已修复，也不覆盖异步后端或跨线程使用。

## 送帧与归还

1. `Idle` 才可借出可写帧纹理或 `submit`。编码、复制失败或发送未成功且别名已关收、对端明确拒收时，回到 `Idle`，重试沿用 buffer 代际。`ST_BUSY` 在同一提交内退避，重发使用新别名。
2. 发送成功即移交别名。若收答超时、应答畸形或 token 为 0，保留未确认的 `Submitted`，不要重发、覆盖纹理或由调用者关闭已发送的别名；终止本次会话，交由窗口服务回收。只有确认过的非零 token 可传给 `frame_callback`，错 token 在发出请求前返回错误。实验性 `PhaseError` 增加 `ZeroToken`，穷举匹配需同步处理。
3. `FrameDone` 才可 `release`。`NotPresented` 表示收到丢弃终态，并非呈现成功；此时仍需归还。启动清账与运行期共用 `RETURN-ALL`：0..=2 个别名，声明数量与实际随行数恰等，所有非零句柄逐一尝试关闭。错误不推进代际。空表可能是另一会话已清账；列表中的 buffer 编号不是客户端身份。完整归还后代际加一，回绕跳过 0。

## 窗口迁移：协议声明与 SDK 投影

`WindowStateMigration::apply` 接收配对的 `WM_EVT_CONFIGURE`（逻辑 vp）与 `WM_EVT_DISPLAY_METRICS`。窗口 ID 必须匹配，成功的序号严格递增；重放、乱序、异常视口或密度均不提交状态。`shell_kind` 取协议值，不使用 SDK 枚举的排列顺序：

| `shell_kind` | 窗口投影 |
|---|---|
| 0（无头） | 合法显示帧，但没有图形窗口。即便宽度为 840 vp 也返回 `MigrationError::InvalidDisplayMetrics`，保留原状态和序号，允许同序号重试。 |
| 1（Watch） | 宽度 599、840 vp 均为 `SizeClass::Watch`，两列。 |
| 2/3/4（手机/平板/桌面） | 仍按 600、840 vp 断点分为 `Compact` / `Medium` / `Expanded`，分别为 2/4/6 列。 |
| 5 及以上 | 编解码拒绝；直接传结构体也返回 `InvalidDisplayMetrics`。 |

投影可按可见行数钳制滚动位置，但不回写业务滚动锚；选中项、焦点、过滤键和分页身份都随状态保留，不复用旧节点 ID。

从仓根运行 `python3 -B tools/test-sdk-projection.py --self-test`，在临时 SDK 副本中执行 `window_metrics_migration` 编码→解析→投影测试及源码变异。只验证宿主投影，不证明图形壳启动、运行期重排、熄屏唤醒、功耗或真机支持。

`WindowStateMigration` 的 `window_id`、`last_serial`、`state`、`content_rows` 是迁移不变量字段，保持私有；调用方只能通过同名只读 accessor 观察，不能重置序号、改换窗口或修改行数来绕过 `apply` 的窗口/重放/顺序校验。宿主源码合同由 `tools/test-window-migration-invariants.py --self-test` 检查，回执 `berry.sdk-window-invariants.v1`；该合同不证明客机运行时隔离。
