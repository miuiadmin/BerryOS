### 方向 5/7 语义动作证据联验（2026-12-31）

本轮只收宿主语义证据链的明确误判：`SEMDISPATCH` 回执现在必须与请求的
`node_id` 相等，且严格是单一十进制节点加单一 verdict 的换行完整新行；另一个
节点的 `ok`、尾随字段、重复回执、半行或旧行都不会确认当前动作。派发回执自身
不会再冒充独立的自定义 marker 面。`semdispatch` 去掉自证的默认 marker，必须显式传入 `--marker`。匹配沿用单行子串语义，只采发送后完整新行，拒空白和控制字符。前帧采集期间的事件仍属历史记录。

三条在线命令以新文件取帧，对照 VNC 来源、返回路径和会话几何，检查 PNG 三块、CRC 与有限解压后的滤波行。比较解码内容而非压缩文件。进程级夹具使用仓内真实 PNG 写入器，覆盖 ACK 无写入、旧图、坏图、错分辨率、截断、错误节点与重复回执；同一像素不同压缩级别不算画面变化。

交叉审查追加：第一条 ACK 只允许继续取帧，裁决前重读本次串口区间，在后帧采集时才出现的同节点拒绝也要判重复。语义取帧先记录 `screenshot_pending`，只在解码校验和原子发布成功后将最终路径与解码摘要写入 `screenshot` 事件。每种操作只保留最新前后帧，历史摘要不等于长期保存图像。

宿主 BerryUI consumer 增加真实后验读回：文本整值提交若文本与光标均未改变
直接拒绝，提交后再次读取并逐字节核对；SwipePager 落页后核对目标页与 settled
状态。没有坐标后备、没有用户态服务改动，guest 仍按既有
`NOT_RUN`/`NOT_PROVEN` 边界记录。

定向验证：`cargo test --locked --offline --manifest-path tools/berry/Cargo.toml
--target $(rustc --print host-tuple) --lib semantic`（语义库 10 项全绿）；
`cargo test --locked --offline --manifest-path tools/berry/Cargo.toml
--target $(rustc --print host-tuple) --test semantic_dispatch`（含错节点与
marker 独立性回归）。工作树产物仅位于私有 `cargo-target`，结束时清理。

双门复查：`sdk_facade_ledger.py --promotion-check` 与 `api1_manifest.py --promotion-check` 实际列出同一组 9 个稳定 L4 源码项（`AppContext`、`CRT0_ANCHOR`、`FsErr`、`Instant`、`Storage`、`StorageErr`、`elapsed_ns`、`monotonic`、`uptime_ns`），另有 45 个实验项。七个语义协议面仍为实验状态。现行总纲、切片池不再沿用旧的“五项”或重复维护一份稳定性清单；本轮未修改 SDK 晋级条件。
