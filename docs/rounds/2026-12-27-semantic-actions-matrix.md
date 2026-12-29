### 方向 5.9 AI 语义动作矩阵：文本输入、滑动与真靴分层证据（2026-12-27）

后续：[5.12 签名会话节点 Swipe](2026-12-27-signed-session-node-swipe.md) 增加独立 TS 动作；Adjust 仍是调页，GUI8 仍只做 Activate。

`berry semantic-action` 在宿主按编号 P0 帧、摘要、唯一节点号及独立单节点能力生成 `berry.semantic-action-receipt.v1`。只接受亮屏、非生产的 GUI8 desktop 夹具；watch、无屏、熄屏或缺能力在取帧前失败。输入复用 TE v1，要求唯一聚焦的可编辑文本节点，1–32 B UTF-8 一次提交；水平滑动只接受显式 swipe 能力和 Document 页节点。坏帧、坏载荷或超限整次失败。无坐标兜底，无新哨兵、syscall、P0 位或客机改动。宿主 `planned` 不等于发送或执行。

- **宿主 PROVEN**：`python3 -B tools/test-semantic-actions.py --self-test` 验真实 CLI 的 6 个逐字节可重复计划、134 个拒绝样本及独立 TE 金样；`tools/berry` 离线 nextest 473/473，含真实 BerryUI Input / SwipePager 宿主接收测试和原 tap/tree/stable 回归。`gui8-smoke.py --self-test`、`test-test-plan.py --self-test`、`test-treeq-wire.py`、`test-watch-semantic-budget.py --self-test` 通过。
- **原 GUI8 对照 PROVEN(sim)**：ARM64 EFI/pflash `smoke-test-plan.py` 的 `desktop-smoke` 6/6 及预期负例、停机后重验通过。第 4 帧 `SEMTREE` 11 条均为 Activate，`SEMTARGET` 节点 31 经原 RFB 点击出现 `CLICK ok n=1`、APPDEMO 首帧与独立取屏变化；串口 SHA-256 前缀 `05baaf7fa8a2`。这不是新动作派发。
- **独立签名诊断 PROVEN(sim)**：`smoke-treeq-wire.py --text-edit --search-node 0` 双靴，节点 194 错签保持 0 B，正签聚焦输入格 P0 精确 0→6 B、帧 4→6。`--adjust` 双靴，节点 21 错签保持第 0 页，正签 0→1 页、帧 4→6。两组串口摘要前缀分别为 `a25d80f3ff0e` / `46fe471dafda`、`49a908ee89b6` / `1cf72aff0e05`。均为 `noktest`、无 GUI8.SMK 的专用会话，只验回读，不是手势或像素证据。
- **GUI8 node-id input / swipe 均 NOT_PROVEN**：`frameloop.rs` 的 `sem_dispatch_scan` 只取十进制 ID，`sem_dispatch` 仅做 Activate；输入格的签名 `2s` 投影要求 `prod_form && !smoke`。P0 无 Swipe 操作，签名 Adjust 与 5.5 物理指针手势都不授予它。故两项 GUI8 新动作 `NOT_RUN`；真机 `NOT_RUN`（仅 QEMU）。[复验命令](../../tools/README.md#节点动作矩阵59)。
