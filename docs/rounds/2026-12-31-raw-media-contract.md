### 方向 11/12 发布记录与 raw IMG 实物身份（2026-12-31）

发布闭环现在把五个内部 raw IMG 的验收元数据绑定到盘内结构：ARM64 desktop/Core 通过 EFI、内核、Shell 架构与形态检查，x86 Shell preview 与 pure-Shell 通过版别静态检查，x86 desktop 通过 GPT/FAT 引导链和 `etc/x86-exec.manifest` 的固定 GUI 组件集合检查；因此把另一架构或另一产品的完整镜像换入既有路径会在 `beta_release.py` 失败。`release_assets.py`、`verify-release-set.py` 与 beta 闭环共用拒绝重复 JSON 键、严格 `schema=1` 类型和 64 KiB 记录上限的解析合同，宿主自检覆盖重复键、布尔 schema、架构交换、x86 产品交换及 mainline 布尔 run ID。

内部五束与公开五版分开检查。ARM64 full/shell 和 x86 headless/desktop 四盘的 `.berryver` 必须唯一、常规、干净，并精确匹配构建记录 SHA12、当前 `tools/abi.toml` 的平台 level 与标签版本；x86 preview 使用自身 `etc/version`。x86 两个产品共用单次 FAT/CPIO 解析，核对 `bsh`、各子程序机器类型、执行位、顺序、长度、入口和清单列数：普通命令六列，GUI 服务因附加 IPC 桩为七列。纯 Shell 为 11 项正选，不含桌面层验证器。调试变体、桌面层验签通过与正式版别验收彼此独立。

保留现有公开资产名称、版别门槛和 raw-only 边界；未打标，未公开发行。公开 diagnostics raw IMG 按既有公开版验收合同另行核对，不由内部桌面盘成绩代替。`beta_release.py --self-test` 的合成原盘用于静态变异测试，不作任何实际启动声明。

追加验证：原 `stage` 仅对 x86 无头检查精确源目录，其他版别可夹带转换盘或链接到另一目录。修正前两条回归均红；现按标签适用的版别对每个独立 CI 包要求精确成员集合，源根及包目录均须为真实目录。构建记录在复制和碰撞比较前也检查 64 KiB 上限。历史平铺输入仍按各自摘要清单处理，不把同目录其他版别误报为多余成员。

真实盘对照：`7dacf6f426f8` 的 `0.2.1-beta.22` x86 无头默认原盘 SHA-256 `6cb2e9ea39ecfd831e1f1de2aac9fa23855c06f226ef195629a7ba91db721b7e`，11 项正选通过。将这张原盘按 `full`、`shell`、`preview`、`x86-desktop` 验收均失败；误用前缀版本 `0.2.1-beta.2`、另一提交也分别因盘内版本和 SHA12 不符失败。同头显式 `signed` 桌面层变体有第七个 `berry-verify` 程序、12 个归档成员，虽可启动和验签，仍不满足 11 项公发基座。`beta_release.py --self-test` 复核通过。
