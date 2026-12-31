### 方向 11.5/12.10 区分主线构建与公开预发布（2026-12-31）

按版本管理标准 §3.1，运行 `python3 -B tools/beta_status.py --revision <合入提交>` 只读查公仓。`--require-public` 只对 `PUBLIC_METADATA` 返回 0；`UNTAGGED`、`TAG_ONLY`、`DRAFT`（当前凭证可见的草稿）、`OTHER_COMMIT` 返回 1，查询错误、缺件或身份错配返回 2。没有推标、创建草稿、上传或公开操作。

- 复用官网下载目录与元数据检查；解析标签实际提交而非 `target_commitish` 或附注对象 SHA。只下载并按摘要核对 `build-record.json`，核对相同标签、提交及成功的 Release 标签推送运行。不同提交即使版本号相同也不复用。`verified_payloads=false`：整套字节仍以 `verify-release-set.py` 为准，官网部署另查 Pages 回读。
- 只读实测：`dc7448d52` 的 beta.22 主线四作业通过，[主线镜像构建](https://github.com/miuiadmin/BerryOS/actions/runs/52875400946) 两作业成功、Attach 跳过；检查结果 `UNTAGGED`。`a7033bc82` 的 [beta.19](https://github.com/miuiadmin/BerryOS/releases/tag/v0.2.1-beta.19) 为 `PUBLIC_METADATA`，23 件、[标签运行 52626582716](https://github.com/miuiadmin/BerryOS/actions/runs/52626582716)。这是本轮快照，不把最新版本写死在脚本中。
- 本机另有 beta.1 指向 0.3.0，原树 G-ver-3 仍红；独立公仓完整标签检出仅含 beta.15–19，五项 `ver-check.sh` 全过，未动历史标签或削弱门禁。
- `beta_status.py --self-test`（五状态、九项变异）接入 `just test-host`；`test-download-center.py` 9 项、`test-release-assets.py` 24 项通过。贡献指南与发布说明模板按 beta.16–17 的 21 件、beta.18 起的 23 件分档；公开五版含诊断盘，不等于含 x86 桌面的五束构建闭环。
