### 方向 4.4 steady endpoint desktop layer online install/uninstall（2026-12-27）

- **实现面**：在 steady endpoint 接入 signed/verified `desktop-env` layer proof、bounded install/uninstall transaction、reverse-order child teardown、active-reference `ST_IN_USE` 拒卸，以及 `DESKTOP-UNINSTALL residue=0` 零残留回执。
- **句柄与收口**：增加 desktop handle ownership ledger 的宿主回归；launcher service/WM client 的 reap/DETACH 后重复 close 走幂等收口；长于 `eco_line` 24B 帧的 `DESKTOP-UNINSTALL` 与 `steady: online-stop` 改用直接 `send_retry`，避免监督者自陷。
- **哨兵与冒烟工具**：4.3 `etc/desktop-fault` 选择器保持逐字合同不变；在线 fixture 独立使用 `etc/desktop-online=1`、`etc/desktop-package`（signed proof）和可选 `etc/desktop-online-fault=in-use`。online smoke 使用 worktree `cargo-target` 解析 fresh kernel；串口判据按 token 解析，容忍 UEFI、调度器和 GUI 帧交错；`--fault in-use` 验证 refs=1 + `ST_IN_USE`，`--fault mid-install` 验证 unsigned package 拒收和 pre-transaction DOWN 状态；host self-test 锁定 `eco_line` payload ≤18B（含 `eco: ` 与换行后不超过 24B）。
- **QEMU（TCG + AAVMF）**：
  - `online-install`：PASS，2 轮 install/uninstall、same-boot reinstall、2 个 zero-residue receipts。
  - `online-uninstall`：PASS，同上完整回执序列。
  - `in-use`：PASS，`desktop: uninstall refused st=6`，层保持 UP（refs=1）。
  - `mid-install`：PASS，`desktop: install refused st=4`，保持 DOWN/pre-transaction 状态。
- **宿主测试**：`berry-pkgtx` 16、`berry-svcctl` 19、`svcmgr` 86 全绿；`tools/check-desktop-residue.py --self-test` 与 `tools/smoke-desktop-online.py --self-test` 全绿；`git diff --check` 全绿。
- **边界**：本轮只证明 steady endpoint fixture 的事务、回执和零残留；不宣称 production online、GUI 像素验收、活应用迁移或产品 READY。
