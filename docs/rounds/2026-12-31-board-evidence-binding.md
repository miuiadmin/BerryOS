### 方向 3.7 Stage 5 工件槽位清单绑定（2026-12-31）

复现：Stage 5 的证据校验把发行锁中的 `blobs.slot` 与 `firmware.subsystem` 合并成集合；同一 `blobs.slot` 的两份工件因此被折叠，只提交一条 `slot:<name>` 记录也会通过。该形态既绕过逐槽证据数量，也让重复槽位的工件清单失去可追溯性。

实现：`board_evidence.check_manifest` 对 Vendor HAL 按完整清单保留槽位数量，对同一 PIL 子系统的 `.mdt/.bNN` 多段文件按一个业务槽位绑定；`release_lock.verify_lock` 同时拒绝重复 Vendor HAL 槽位、重复 blob 路径和重复固件路径。新增自测覆盖重复槽位、重复路径拒例及同一子系统多段固件正例；现有 `check-board-evidence.py`、`vendor_bringup.py`、`check-source-topology.py` 机检仍离线运行，R11s 继续 `L1_ASSEMBLABLE`，不生成或宣称真板/固件成绩。
