# BerryOS 工具说明

### watch 壳静态契约

`python3 -B tools/test-watch-shell.py` 不构建镜像，核对 watch 变体的正选锚点与 `bsh` 生产入口：watch 保留 `bin/bsh` 和轻图形链，排除 `bin/berry-launcher`、`app/*.bap` 与回落大字库；`bsh` 必须支持 `--no-selftest`、`BERRY_PROD_FORM` 和 stdin 句柄守卫。脚本同时输出 `berry.watch-shell-contract.v1` 的静态预算/电源约束：shell=bsh、heap≤1MiB、NORMAL/DIM/AOD/OFF、AOD≤1Hz、OFF=0Hz、off_polling=false。该契约证明装配与入口设计，不证明 cpio、真实手表硬件、功耗或运行期唤醒。
