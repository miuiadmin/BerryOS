# BerryOS 工具说明

### watch 壳静态契约

`python3 -B tools/test-watch-shell.py` 不构建镜像，核对 watch 变体的正选锚点与 `bsh` 生产入口：watch 保留 `bin/bsh` 和轻图形链，排除 `bin/berry-launcher`、`app/*.bap` 与回落大字库；`bsh` 必须支持 `--no-selftest`、`BERRY_PROD_FORM` 和 stdin 句柄守卫。回执 `berry.watch-shell-contract.v2`（2026-12-18 v2 审计修复：v1 的 heap/power 断言曾以脚本常量自证——漂移永不检出）——电源契约改绑真实源（guiproto `POWER_*` 常量值序、ltpo `software_ltpo_hz` 的 AOD→1/OFF→0 分支、OFF=0Hz ⇒ off_polling=false）；堆档改绑 bsh `Cargo.toml` 的 berry-libc feature 真实观察：当前 watch 共享手机档 bsh（heap-4m=4MiB），回执如实记 `heap_budget_gap=true`（规范 1MiB 需独立壳分档，非隐藏项；`--self-test` 的 strict 腿验证超档必红）。`--self-test` 变异矩阵 14 腿（锚点/入口/电源变异全拒 + 堆档真实观察），证明断言非自证式。该契约证明装配与入口设计及真实源绑定，不证明 cpio、真实手表硬件、功耗或运行期唤醒。

### 桌面装卸证据边界（#202）

`python3 -B tools/test-desktop-boundary.py` 用合成日志调用冒烟判据，并对照 watch、服务器派生清单与总纲。无需镜像或 QEMU。`smoke-desktop-plug.py` 的 `berry.desktop-plug.v1` 仅验证 `gui=false` 下的客机协议模型：`assets=3` 表示三项模型资产，`mask=0x00`；`st=6` 是持引用拒收，不是失败回退。回执固定 `runtime_chain=false`、`assets_semantics=protocol-model-only`、`rollback=deferred`。清单往返与模型插拔均不证明 rootfs 在线变更、四个服务启停或资源回收。
