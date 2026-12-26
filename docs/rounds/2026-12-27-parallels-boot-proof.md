### 方向 12.6 第二家管理程序实证（2026-12-27）

新增 `tools/parallels-boot.py`：发现 `prlctl`/`prlsrvctl` 与 `prl_disk_tool`（或 `qemu-img` 回退），从同一 x86_64 raw 产品盘创建临时 Parallels HDD/VM，关闭网络，将串口导向文件并复用 `smoke-x86-headless-product.py` 与 `smoke-bsh-input.py:body` 的 v16 标记源。回执 schema=`berry.parallels-boot.v1`，顶层 `hypervisor=parallels`，记录镜像摘要、Parallels 版本、标记、可选的 `uname`/`sysinfo`/`exit` 观察和清理结果；创建的 VM、转换盘在 `finally` 停止删除并以 `prlctl list -a` 复核零残留。`--reuse` 和 `--recreate` 是显式 VM 已存在策略，默认同名 VM 报红；串口超时、标记缺失、清理失败均报红。宿主若启动报 GUI/login session 限制，写 `status=NOT_RUN(reason=...)`，不把该结果计为通过。

镜像验收矩阵 x86 行与总纲方向 12 已补 Parallels 实证路径；VMware/VirtualBox 仍明确 `NOT_PROVEN`，不改变 raw 单盘发行或 QEMU/OVMF 既有 v16 证据。工具 `--self-test` 覆盖镜像缺失、标记缺失、同名 VM 的拒绝/复用/重建、串口超时和清理失败突变。

本机 `prlctl`/`prlsrvctl`/`prl_disk_tool` 均在场，`just image-product x86-headless` 产盘成功；Parallels Desktop 27 在 Apple Silicon 上创建的 VM 回报 `BIOS type: efi-arm64`，回执明确 `status=NOT_RUN`、`reason=Parallels VM is ARM64, x86_64 image cannot boot (BIOS type: efi-arm64)`、`zero_residue=true`；工具在启动前记录该原因，并验证 `prlctl list -a` 无残留、转换盘已删除。