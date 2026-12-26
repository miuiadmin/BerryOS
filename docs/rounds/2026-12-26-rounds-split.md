### 方向 13.1 轮次实施记录拆分为 docs/rounds 单 PR 条目（2026-12-26）
`docs/轮次实施记录.md` 冻结为历史台账（sha256 由 `tools/docs-audit.py` 钉死），新落地记录改为 `docs/rounds/<YYYY-MM-DD>-<slug>.md` 单 PR 新建文件；`docs-audit.py` 新增面 4 契约（冻结哈希、文件名/日期头/正文/标题唯一）并豁免 `docs/rounds/` 的索引登记对账，自检矩阵补 5 腿。目标：消除「每合入一支 PR 就有 6–10 支其他 PR 因 `docs/轮次实施记录.md` 末尾追加位冲突变 dirty」的反复重跑与等待（近 8 个合入 PR 实测 20 次重复 CI、6.59h CI wall / 571min 冲突+同步等待）。
