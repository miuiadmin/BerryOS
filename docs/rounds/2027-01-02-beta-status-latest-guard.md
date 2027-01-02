### 方向 11 版本/公发元数据：beta_status 最新公发判定单源化（2027-01-02）

**缺陷**：`tools/beta_status.py` 的 `inspect` 用弱守卫 `any(draft is False and tag_name.startswith('v0.'))` 决定是否调用 `build_download_site.latest()`，但 `latest()` 只接受 `v0.X.Y-beta.N` 且 `(X,Y,N) >= (2,1,10)`。当公开目录里只有更旧的 beta（如 beta.9）或非 beta 的 v0 标签时，弱守卫放行、`latest()` 抛 `ValueError('no supported public release')`，`beta_status` 未捕获而崩溃。宿主复现：`latest([{'tag_name':'v0.2.1-beta.9','draft':False}])` 抛错，而弱守卫为 True。

**裁决与实现**：受支持公发判定必须单源。`build_download_site` 抽出 `_eligible_releases`，新增 `latest_opt(releases)`（无合格返回 `None`），`latest()` 改为 `latest_opt` 为 `None` 时抛原错（语义不变）。`beta_status.inspect` 改用 `latest_opt`，旧版公发在场时 `latest_public=None` 而非崩溃。其他 `latest()` 调用方（download-center/release-assets 测试）行为不变。

**机验**：`python3 -B tools/beta_status.py --self-test` 在既有五态 + 14  publication 变异之外新增：`latest_opt` 对空目录/beta.9/非 beta v0/draft 返回 None、beta.10 起可选、多版本取最新；`latest()` 对不合格仍抛错；仅旧版公发目录时 `inspect` 返回 `UNTAGGED` 且 `latest_public=None`（回归原崩溃）。`test-download-center.py`、`test-release-assets.py`、`release_assets.py --self-test`、`docs-audit --check` 均绿。自测接 `just test-host`（justfile:927）。

**边界**：本批只修工具健壮性，不改公发流程/版本下限 `(2,1,10)`；不写标签、不发 Release。整机 `just check` 因磁盘被其他任务占满待回升补记，针对性宿主门已覆盖本改动并由精确头 CI 复跑。