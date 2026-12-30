# 轮次实施记录分条台账（docs/rounds/）

`docs/轮次实施记录.md` 已冻结为历史台账（sha256 钉在 `tools/docs-audit.py`），不再追加。
每个新 PR 的落地记录写成一个独立文件，避免并发 PR 在同一文件末尾互相冲突。

涉及 x86 桌面运行链的历史轮次只保留证据；当前启动链、IPC/Links、键盘所有权、代际热启停、签名层事务和开放项统一见[《x86 桌面运行链与可插拔桌面》](../x86桌面运行链与可插拔桌面-v1.0.md)。旧轮次正文不重写，只允许在边界处追加一行指针。

## 新条目格式

- 文件名：`docs/rounds/<YYYY-MM-DD>-<slug>.md`，slug 用 ASCII `[A-Za-z0-9._-]`（例：`2026-12-26-rounds-split.md`）
- 首行：`### 方向 <编号/名称>（<YYYY-MM-DD>）`，日期须与文件名一致
- 正文：一段起说明改动与边界（可多段；不含自动索引登记，无需改 `docs/索引.md`）
- 标题不得与历史台账或既有条目重复

## 门禁

`tools/docs-audit.py`（`--check` 与 `--self-test`）执行契约：
1. `docs/轮次实施记录.md` 的 sha256 必须等于冻结值，改动即红并提示改写到 `docs/rounds/`；
2. `docs/rounds/*.md` 文件名/首行日期/正文非空/标题唯一；
3. `docs/rounds/` 不进入 `docs/索引.md` 登记覆盖率对账（README 除外）。

这样每个 PR 只新增自己的 round 文件，合入不再推进共享文件 → 后续 PR 不会因 `docs/轮次实施记录.md` 变 dirty。
