# berry-sdk (API Level 1)

BerryOS 官方应用开发套件（L4 门面层）：将 `crt0` 锚点、安全区与多形态窗口、`berry-fsclient` 文件存储、以及 `berry-ui` 组件引擎收口在统一安全抽象之后，消除应用代码中的 `unsafe`、裸 `berry_sys`、硬编码 `FRAME_VA` 与裸 `gp::encode_*`。

## 稳定性（API Level 1）

机器账本 = `tools/sdk_api.toml`（晋级门 `python3 tools/sdk_facade_ledger.py --promotion-check`；契约导出 [API v1 清单](../../docs/api1-manifest.json)）。`stable` 只指**源码 API 级**承诺：不声称 L0 syscall / L1 wire ABI 冻结，不等同 crates.io 发布（`berry-sdk` 未发布），也不是应用能力授权。

| 面 | 账本条目 | 稳定性 | 含义 |
|---|---|---|---|
| 无头 core · `app` | `AppContext`、`CRT0_ANCHOR`（`app_entry!` 宏另归 `tools/sdk_modules.toml`） | `stable`（首批，切片 7.3） | 关闭默认特性即可用；演进只按下述 breaking 规则 |
| 无头 core · `storage` | `Storage`、`StorageErr`、`FsErr` | `stable`（首批，切片 7.3） | 同上；`FsErr` 是 `berry_fsclient::FsErr` 的再导出——名与再导出关系稳定，变体集由 berry-fsclient 定义 |
| 无头 core · `time` | `Instant`、`elapsed_ns`、`uptime_ns`、`monotonic` | `stable`（第二批，切片 7.4） | 只读单调纳秒门面；host 走 `std::time::Instant`，musl 走既有 `berry-libc` clock 族，不增加 syscall/wire |
| GUI runtime · `gui` / `metrics` / `window` | 其余 25 个根级名（`ui` 再导出的 `berry_ui::sdk::*` 属 berry-ui 面，另册记账） | `experimental` | 账本 `[retention]` 显式保留；可能改名、改签名或拆分 |
| `lifecycle`（仅 musl） | 五口、`Lc*`、事件与容量常量共 14 项 | `experimental` | 同上（#389） |

- 升 `stable` 须四件证据齐全，缺一则留在 `experimental`：规格链接（本 README）、宿主测试（`cargo nextest run --manifest-path user/berry-sdk/Cargo.toml --no-default-features --target <host>`，接 `just test-host`）、`aarch64-unknown-linux-musl --no-default-features` 目标编译、最小 QEMU 回执引用。逐项证据登记在账本条目的 `[item.evidence]`，随清单导出。
- `stable` 条目的破坏性变更必须提供 successor、附迁移说明（账本 `breaking` 项的 `migration`），并保留 [API 治理章程](../../docs/API治理章程-v1.0.md) §三 的 N=3 废弃窗口；缺一升档门即红。`sdk_frozen` 仍为 0——两批 stable 均没有冻结面。
- `python3 tools/sdk_ledger.py --sync` 只对齐 `berry_ui::sdk::*` 门面，从不改任何条目的稳定性档位、证据或 `[retention]`；升档与降档只许显式手改账本并过升档门。

## 核心能力

- `app_entry!`: 自动注入 `crt0` 链接锚点、调用 `lock_svc_trampoline()` 锁定 EL0 `svc #0` 跳板窗口并校验 `argv[0] == manifest.entry`；
- 双特性形态：默认启用 `ui` 特性（含 `AppWindow`、`WindowMetrics`、`SizeClass` 与 `ui`）；无界面/后台应用可使用 `default-features = false` 零图形开销接入 `app_entry!`、`Storage` 与 `lifecycle`；
- `WindowMetrics` & `SizeClass`：仅 `Watch` 外壳使用穿戴布局；手机（`Mobile`）、平板和桌面按窗口逻辑宽度以 600/840vp 分档，低于 320vp 仍为 `Compact`。`ServerHeadless` 仅参与形态策略，无图形外壳和窗口断点；
- `Storage`：`read_all` 在字节预算内读到协议终态（`more=false`）。后续分片失败时丢弃已读前缀；即使字节数恰好达到预算，仍须核对终态。并发更新下没有一致性快照保证。`$appdata` 由文件服务按端点绑定到应用私有 RAM 子树，并把合格大写 8.3 写入可逆映射到 FAT `SBX/<APP_ID>` 以跨开机持久化；SDK 预检仍不授予访问权，直走 fsproto 的跨域写由 fsmgr 以回显 txid 的 `ST_BAD` 拒绝；
  - `list_records` / `add_record` 是 LF 分隔文本记录的窄腰辅助，继续复用同一相对路径校验、gift 判别与 `write_all` 原子提交；记录内容拒绝 NUL/换行，不暴露 raw fs RPC。CONTACTS/MMS 的 JSON 记录应用面仍以 `read_all`/`write_all` 维护 schema=1 文件，缺席或坏格式回退内置种子；
  - `Storage::available()` 检查应用的 `[VMO, fs, …]` 交付布局。首槽必须是非空、可读的 VMO，次槽非零。`$appdata` 首槽为每次启动新建的 4096 B 全零 VMO（仅 `READ | TRANSFER`），不是启动镜像；仅获准使用主端点的应用收到只读 rootfs VMO。无文件授权的 GUI 即使交付了 WM 占位别名也返回 `false`，有效路径的读写及查询返回 `NotGranted`，不发送文件 RPC。每笔操作重新判别，分片读只判一次。它不认证对端身份、不发授权，也不适用于启动器的专用 `[wm, fs, …]` 布局。
- `lifecycle`（仅 `target_env = "musl"`）：显式 `lifecycle_register`、`state_save`、`state_restore`、`lifecycle_poll`、`lifecycle_beat` 五口，以及 `LcCallback`、`LcReg`、`LcSave`、`LcRestore` 返回域、`LC_EV_PAUSE`/`LC_EV_RESUME` 事件常量和 `HEAD_V1`/`PAYLOAD_CAP`/`STATE_VMO_SZ` 容量常量。所有条目保持 `experimental`；API 账本中的 `cfg` 只描述编译目标，不改变生命周期线协议或能力授予。
- `time`：`Instant::now()` 捕获单调时钟，`elapsed_ns(&instant)` 返回经过的纳秒；`uptime_ns()` 与 `monotonic()` 返回当前单调纳秒。host 目标使用 `std::time::Instant`，`target_env = "musl"` 复用 `berry_libc::sys::clock_gettime` 与既有 `CLOCK_MONOTONIC_LINUX` 定义。所有入口只读、无句柄、无新 syscall 或 wire；时钟异常返回 `0`，不伪造墙上时间。
- `AppWindow`: 托管 `berry-appwin` 建窗、安全区（`safe_insets`）、系统栏墨色与 `UiMain` 接入；
- `ui`：再导出 `berry_ui::sdk` 冻结公开 API。`tools/mkbui.py` 离线校验 BUI1 视图数据，`berryctl caps/forms` 查询能力与形态。离线校验与调试路由不表示应用已在线重载视图。

`lifecycle` 模块在主机目标上由 `target_env = "musl"` 排除，因此主机测试不会伪造
生命周期句柄或系统调用。目标为 musl 但未由生命周期 spawn 面交付 gift/state VMO
时，五口遵循库层的零义务语义：`register`/`state_save` 返回 `Absent`，
`state_restore` 返回 `Fresh`，`poll`/`beat` 返回 `0` 且不发帧；这表示目标面缺席，
不是主机可用性的承诺。

## SharedPixels 帧租约

`SharedPixels::new` 接管唯一的进程期像素板，owner 刻意不实现跨线程共享。`get(&self)` 返回绑定到 owner 共享借用的只读切片；`regen(&mut self, ..)` 需要独占可变借用，因此 Rust 类型直接阻止重入、在读租约存活时改写，以及把读切片带过 owner 的可变阶段。相机等动态供件每帧构造借用 `CamSource`，经 `Ui::render_text_frame_with_icons` 传给布局、录制和软件回放；命令表与 `CommandEncoder` 同寿命，`Queue::submit` 返回并丢弃列表后才结束该帧租约。

旧的静态 `set_icon_source` 继续服务终身不变资源；动态资源不得注册为静态全局供件。该改造移除了 SharedPixels 的原子裸指针、手写 `Send/Sync` 和 unsafe 读写。仍不声称异步后端竞争、客机异常或硬件测量已覆盖；`runtime_race=NOT_MEASURED`、`guest_confirmed=false`。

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
