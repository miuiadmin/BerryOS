### 方向 5/7 语义动作证据联验（2026-12-31）

本轮只收宿主语义证据链的明确误判：`SEMDISPATCH` 回执现在必须与请求的
`node_id` 相等，且严格是单一十进制节点加单一 verdict 的换行完整新行；另一个
节点的 `ok`、尾随字段、重复回执、半行或旧行都不会确认当前动作。派发回执自身
不会再冒充独立的自定义 marker 面，默认 `SEMDISPATCH` marker 也须有另一条新鲜事件。
tap/semloop/play 共用的新鲜
marker 判定改为单行、非空、不可跨行，动作发送前拒绝空值和跨行 marker，避免
子串、半行和跨记录拼接伪造成功。

宿主 BerryUI consumer 增加真实后验读回：文本整值提交若文本与光标均未改变
直接拒绝，提交后再次读取并逐字节核对；SwipePager 落页后核对目标页与 settled
状态。没有坐标后备、没有 CLI 参数或用户态服务改动，guest 仍按既有
`NOT_RUN`/`NOT_PROVEN` 边界记录。

定向验证：`cargo test --locked --offline --manifest-path tools/berry/Cargo.toml
--target $(rustc --print host-tuple) --lib semantic`（语义库 10 项全绿）；
`cargo test --locked --offline --manifest-path tools/berry/Cargo.toml
--target $(rustc --print host-tuple) --test semantic_dispatch`（含错节点与
marker 独立性回归）。工作树产物仅位于私有 `cargo-target`，结束时清理。
