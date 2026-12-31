### 方向 11/12 组件版本源与宿主工具约束（2026-12-31）

**设计**：现行系统版本轨仍只要求根 `Cargo.toml`、独立 `user/Cargo.toml` 和 `user/berry-libc/uname-release.txt` 三源同值；`tools/berry` 是独立宿主工具，沿生态包轨保持自己的 SemVer（当前 `0.1.0`），不能因为系统版本是 `0.2.1-beta.22` 就被强制刷成同号。本片补上此前未覆盖的一处真实漂移缝：版本源门原先既不检查该独立工具的 SemVer 有效性，也不核对源码清单与它的必要 `tools/berry/Cargo.lock` 身份，更不确认 `berry doctor` 的版本回显仍来自 Cargo 包版本。

**实现**：`tools/check-version-sources.py` 继续保留原有 CLI、三系统源输出和 `berry.version-sources.v1` schema，并新增 `independent_tool` 对象。实扫严格读取 `tools/berry/Cargo.toml` 的 package name/version，要求版本为严格 SemVer；在 `tools/berry/Cargo.lock` 中要求恰有一个同名 `berry` package 且版本逐字相等；再检查 `tools/berry/src/doctor.rs` 的回显赋值仍含 `env!("CARGO_PKG_VERSION")`。独立工具只与自己的锁和回显对拍，不与系统版本比较。

**门**：

1. `python3 -B tools/check-version-sources.py --self-test`：19 个突变拒绝，覆盖三系统源一致但偏离公开开发期 `0.MINOR.PATCH-beta.N`、纯数值预发布字段前导零、过期锁和仅注释/测试函数出现回显等。系统轨复用 `beta_release.BETA_RE`，组件轨允许普通 SemVer 和 build metadata。工具 `0.1.0` 不跟随系统刷号。
2. `python3 -B tools/check-version-sources.py`：当前三系统源均为 `0.2.1-beta.22`；`independent_tool.name=berry`、`version=0.1.0`、`lock_match=true`、`host_version_echo=CARGO_PKG_VERSION`。
3. `git diff --check`：通过。

**集成复核**：`ad1869200` 的 `just check`、`check-workspace-locks.py --offline`（95 个工作区）通过；另对 `tools/berry/Cargo.toml` 以宿主目标 `cargo build --locked --offline --bin berry` 构建，在独立 `BERRY_HOME` 实跑 `berry --json doctor`，`version=0.1.0` 与包清单、锁文件一致。系统仍为 `0.2.1-beta.22`。静态门自身不替代实际运行，回显只证明该宿主工具。不改版本号、锁、标签或发行介质；独立生态包不随系统刷号。
