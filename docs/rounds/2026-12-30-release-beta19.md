### 方向 发版 0.2.1-beta.19 准备（2026-12-30）

本轮按现行 release-notes 规范准备 `0.2.1-beta.19`：根工作区、独立 user 工作区、uname 快照、固定 path 依赖和在册 `Cargo.lock` 的系统版本从 beta.18 同步到 beta.19；新增 `releases/notes/v0.2.1-beta.19.md`，英文完整块在前、中文完整块在后，覆盖 host semantic-action consumer、x86 launcher 帧租约与崩溃回滚、ARM64 GUI 自愈耗尽、Watch no-consumer 边界与原生消费者、签名节点 Swipe、x86 SEMTREE 阻断和 bsh 产品身份门控转发。

发布正文只把本次仓内已有回执能够支持的仿真结果写成 `PROVEN(sim)`，并把 GUI8 客机消费者、x86 SEMTREE、稳态桌面、真机、VMware、VirtualBox、功耗与硬件支持保留为 `NOT_PROVEN`/`NOT_RUN`。发行格式保持平台通用 raw `.img` 原盘，不增加按虚拟机品牌区分的容器或其它发行变体；本轮只准备升版 PR，不合并、不打标签、不触发发布。

本树已观察到版本源自检、双语发布说明自检与全量检查、下载中心渲染自检、发行资产规则测试均通过；其它门禁与 PR 检查以最终报告中的本次运行回执为准。
