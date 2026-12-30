### 方向 发版 0.2.1-beta.22 准备（2026-12-31）

按 `.agents/skills/release-notes/SKILL.md`、版本管理标准和 beta.21 提交 `4aba981d4` 的模式准备 `0.2.1-beta.22`。本片承接批 #19：4.16 客机侧桌面层安装/卸载与逐字节还原、12.9l UHCI USB HID 启动键盘、6.10 ARM64 HVF GICv3 探测修复，以及 x86 冒烟输入刷新修复。发布说明保持英文完整块在前、中文完整块在后，正文使用 `PROVEN(sim)` / `NOT_PROVEN` / `NOT_RUN`，发行介质保持五版别 raw `.img`。

版本源已同步到 `0.2.1-beta.22`：根 `Cargo.toml`、独立 `user/Cargo.toml`、`user/berry-libc/uname-release.txt`、在册 Cargo.lock 与路径依赖，共 76 个版本源/锁文件；新增 `releases/notes/v0.2.1-beta.22.md`，包含客机装卸、UHCI、HVF、冒烟修复及兼容性边界。

本次执行的门禁与回执：

1. `python3 -B tools/check-version-sources.py --self-test`：6 个突变拒绝；正式检查 `match=true`，三源均为 `0.2.1-beta.22`。
2. `python3 -B tools/release_notes.py --check-all`：beta.15–beta.22 全部通过；`--self-test`：33 腿通过。
3. `python3 -B tools/test-download-center.py`：9 tests 全通过；`python3 -B tools/test-release-assets.py`：24 tests 全通过。
4. `docs-audit.py --check`：定稿 73/73，索引 210，轮次文件 84；`--self-test`：19 个突变全红；x86 文档引用 check/self-test 均通过。
5. `selftest_guard`：294 件、0 豁免、0 漏接线；`gui_guard` self-test/edge 通过；`testhost_wiring_guard --check/--selftest`：138 接线 + 2 豁免，6 腿通过。
6. 命名 live/self-test：247 packages、21 bins、56 mutations；public-names live/self-test：237 active docs、8 canonical names、11 aliases。
7. `writable_globals.py --check`：167 entries；product dispatch：13/13；`libc_surface --check`：869 rows。
8. `gen_abi.py --selftest/--check`：69 passed、ABI 49 号五面一致；`wire_ledger --selftest/--check`：13 腿、87 ops/7 protos、zero collisions。
9. `check-workspace-locks.py` 普通与 `--offline`：95 workspaces verified；`test-x86-static-gate.py --self-test`：35 mutations rejected。
10. `CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER= just --dry-run test-host` 与 `git diff --check`：均通过；本片未运行重型构建或 QEMU。

`just ver-check` 观察到历史 G-ver-3 预存失败：`v0.2.1-beta.1` 指向提交的版本为 `0.3.0`，与 tag 名不一致；该 mismatch 在本片之前，记为 pre-existing，不归因于 beta.22。本片不打 tag、不发布、不合并。

本文件是本片唯一新增的 `docs/rounds/` 条目；冻结的 `docs/轮次实施记录.md` 保持原样。
