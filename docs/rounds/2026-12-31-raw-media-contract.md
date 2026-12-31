### 方向 11/12（2026-12-31）

发布闭环现在把五个内部 raw IMG 的验收元数据绑定到盘内结构：ARM64 desktop/Core 通过 EFI、内核、Shell 架构与形态检查，x86 Shell preview 与 pure-Shell 通过版别静态检查，x86 desktop 通过 GPT/FAT 引导链和 `etc/x86-exec.manifest` 的固定 GUI 组件集合检查；因此把另一架构或另一产品的完整镜像换入既有路径会在 `beta_release.py` 失败。`release_assets.py`、`verify-release-set.py` 与 beta 闭环共用拒绝重复 JSON 键、严格 `schema=1` 类型和 64 KiB 记录上限的解析合同，宿主自检覆盖重复键、布尔 schema、架构交换、x86 产品交换及 mainline 布尔 run ID。

本轮只改发布相关 Python 与既有宿主测试，并保留现有发布资产名称、版别门槛和 raw-only 边界；未下载镜像、联网、构建、运行 QEMU 或创建标签。公开 diagnostics raw IMG 仍按既有 opaque 校验合同处理，其独立结构门不由发布集合摘要替代。
