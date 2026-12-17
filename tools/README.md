# BerryOS 工具说明

### watch 壳静态契约

`python3 -B tools/test-watch-shell.py` 不构建镜像，核对 watch 变体的正选锚点与 `bsh` 生产入口：watch 保留 `bin/bsh` 和轻图形链，排除 `bin/berry-launcher`、`app/*.bap` 与回落大字库；`bsh` 必须支持 `--no-selftest`、`BERRY_PROD_FORM` 和 stdin 句柄守卫。脚本同时输出 `berry.watch-shell-contract.v1` 的静态预算/电源约束：shell=bsh、heap≤1MiB、NORMAL/DIM/AOD/OFF、AOD≤1Hz、OFF=0Hz、off_polling=false。该契约证明装配与入口设计，不证明 cpio、真实手表硬件、功耗或运行期唤醒。

### 桌面装卸证据边界（#202）

`python3 -B tools/test-desktop-boundary.py` 用合成日志调用冒烟判据，并对照 watch、服务器派生清单与总纲。无需镜像或 QEMU。`smoke-desktop-plug.py` 的 `berry.desktop-plug.v1` 仅验证 `gui=false` 下的客机协议模型：`assets=3` 表示三项模型资产，`mask=0x00`；`st=6` 是持引用拒收，不是失败回退。回执固定 `runtime_chain=false`、`assets_semantics=protocol-model-only`、`rollback=deferred`。清单往返与模型插拔均不证明 rootfs 在线变更、四个服务启停或资源回收。
