### 方向 12.5 x86_64 Core 发行束携带 FAT16 数据盘（2026-12-27）

`stage-x86-headless-bundle.sh` 离线暂存系统盘和 `out/x86-headless-data.img`，把待发数据盘显式交给 v16 冒烟，验证成功才发布目录。`release_assets.py --seal/--verify` 对两盘、系统盘账本、串口回执、日志、构建记录逐项核对路径、大小和 SHA-256；标准两列校验表再覆盖 `.bundle.json`。改成公开名时重建束清单，整套及单版复验均与 `mkfat.build_data_disk()` 的确定性原盘对拍。沿用根版本与 #382 版别目录：beta.16 前 16 件，beta.16/17 为 21 件，自 `v0.2.1-beta.18` 起增加 `.data.img`、`.bundle.json` 至 23 件；ARM64 不要求此盘。

本地 `just image-product x86-headless` → 发行脚本 → `release_assets.py --verify`、`mkfat.py --check-data-disk`、`--verify --image` 通过。QEMU/OVMF 冷启动挂可写副本，`fatls` 列 `HOSTPAT.TXT`，`fatread HOSTPAT.TXT` 回 `HOSTPATTERN0001`，写读 `GUEST.TXT` 得 `BERRYFAT16`（92 条 run_line、25 窗、389 pcs）；原件 8,396,800 B、SHA-256 前缀 `d3d9e90dbbfd`，会话后副本 `dc0dbe97b7ab`，与离线模型一致。`test-release-data-disk.py --self-test` 覆盖缺件、额外件、链接、路径、大小、摘要、错版、截断及重算清单仍损坏的 BPB；公开标签仅宿主夹具验证，实际发布 `NOT_RUN`。VMware/VirtualBox 前台挂盘与跨冷启动持久化 `NOT_PROVEN`。
