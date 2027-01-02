### 方向 3/11 发行锁 Stage-0/低阶段 BCTS 诚实门补齐（2027-01-02）

**缺陷**：`tools/release_lock.py` 的 Stage-0 诚实门只拦 `boot_fw`/`evidence_path`/`recovery_drill_verified`/`*_evidence_sha256`，后缀漏掉 `bcts_report_sha256`/`power_budget_report_sha256`（`_report_sha256`）；且 `bcts_result` 仅枚举校验、无阶段联动。结果 L1/stage<5 锁可虚报 `bcts_result=pass` 并携带未验证报告摘要仍过 `verify_lock`；而 `vendor_bringup.py:102` 对同一情形按「stage<5 不得 bcts_result=pass / 携带 bcts_report_sha256」拒绝——两门口径不一致。宿主复现：L1 样本加 `bcts_result=pass`+`bcts_report_sha256` 后 `verify_lock` 返回 `[]`。

**裁决与实现**：BCTS 通过声明与报告摘要须 Stage 5 绑定，与 vendor_bringup 同律。Stage-0 诚实门后缀扩为 `_evidence_sha256` 或 `_report_sha256`；另加 `stage<5` 联动：拒 `bcts_result='pass'` 与携带 `bcts_report_sha256`。`not-run`/`fail` 且无报告摘要的合法装配锁不误伤。

**机验**：`python3 -B tools/release_lock.py --selftest` 85 腿全绿，新增 L1 虚报 pass/携带 bcts 报告/携带能耗报告/pass+报告 四拒面 + `not-run` 正例；原复现样本现返回 3 条拒因。四级 claim 正例/形态正例/越级虚报拒面不变。因 release_lock 诚实门如今经 `board_check→verify_lock` 更早拒低阶段虚报，`vendor_bringup_fixture` 的对应拒面期望拒因同步为 `bcts_result`（拒绝语义不变）；`vendor_bringup.py --self-test`（49 变异拒）、`board_check.py --selftest`（156 腿）均绿。自测接 `just test-host`。

**边界**：本批只修发行锁诚实门阶段联动，不改 claim 分级/BCTS 冻结快照语义；整机 `just check` 针对性宿主门已覆盖并由精确头 CI 复跑。