### 方向 发版 0.2.1-beta.21 准备（2026-12-31）

按 `.agents/skills/release-notes/SKILL.md` 与 beta.20 提交 `6243143a8` 的升版模式准备 `0.2.1-beta.21`。先核对既有 worktree、版本管理标准和 x86 桌面统一标准，再把根工作区、独立 `user/` 工作区、uname 快照、在册 Cargo.lock 与路径依赖统一到 `0.2.1-beta.21`，新增英文在前、中文在后的发布说明，并保留 raw `.img` 为唯一发行变体。

本版说明覆盖批 #17（12.9j redo：键盘单一所有权 + launcher 专用输入中继；QEMU i8042 的 `input_bridge` 为 `NOT_PROVEN`）和批 #18（6.x-b run 目录生产者及 reload-assert 正负闭环、4.15 客机侧层验签、12.9j-b i8042 机型矩阵、x86 桌面运行链统一标准与 citation checker、HVF/TGC 边界）。正文只写用户可见现象；证据按 `PROVEN(sim)`、`NOT_PROVEN`、`NOT_RUN` 诚实分层。

执行命令顺序：

1. `pwd && git status --short && git log -1 --oneline`（worktree=`/Users/murongcheng/code/berryos-relbeta21`，基线 `2a8d09e50`）。
2. `python3 -B tools/check-version-sources.py --self-test && python3 -B tools/check-version-sources.py`。
3. `python3 -B tools/release_notes.py --check-all && python3 -B tools/release_notes.py --self-test`。
4. `python3 -B tools/test-download-center.py && python3 -B tools/test-release-assets.py`。
5. `python3 -B tools/docs-audit.py --check`、`python3 -B tools/docs-audit.py --self-test`、`python3 -B tools/check-x86-desktop-doc-citations.py --check`、`python3 -B tools/check-x86-desktop-doc-citations.py --self-test`。
6. `python3 -B tools/check-berry-naming.py --self-test && python3 -B tools/check-berry-naming.py`、`python3 -B tools/check-public-names.py --self-test && python3 -B tools/check-public-names.py`、`python3 -B tools/writable_globals.py --check`、`python3 -B tools/test-product-image-dispatch.py`、`python3 -B tools/gen_abi.py --check`、`python3 -B tools/wire_ledger.py --selftest && python3 -B tools/wire_ledger.py --check`、`python3 -B tools/check-workspace-locks.py`、`python3 -B tools/check-workspace-locks.py --offline`、`python3 -B tools/test-x86-static-gate.py --self-test`。
7. `just --dry-run test-host`、`git diff --check`；按本片“不构建重型镜像”的边界，不声称未执行的 QEMU/产品构建门为 PASS。
8. `git add` 版本源、锁、发布说明和本 round 文件后提交；提交前再次核对 `git diff --cached --check`。随后推送 `release/v0.2.1-beta.21` 并打开 PR，标题固定为 `chore(release): bump system version to 0.2.1-beta.21（含双语发布说明）`，不合并、不打标签、不发布。
9. PR 完成后移除 `cargo-target`、`out/`、`rootfs*.cpio`、`tmp` 与其它忽略产物，运行 `git clean -fdXq`，确认 `git status --porcelain --ignored` 为空。

本文件是本片唯一新增的 `docs/rounds/` 条目；冻结的 `docs/轮次实施记录.md` 保持原样。
