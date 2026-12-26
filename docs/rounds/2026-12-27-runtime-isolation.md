### 方向 10.4 运行期隔离收口（2026-12-27）

最终 QEMU/TCG 回执已把证据边界拆开：`runtime_isolation=PROVEN(sim)` 仅覆盖 forged VMO `BAD_HANDLE`、跨域 RPC `ST_BAD` 与 A owner write `persisted`；B 的句柄表零泄漏/metadata gift 枚举因 TCG 未观察到第二条 metadata receipt，单列 `handle_table_enum=NOT_PROVEN(sim)`。`boot=qemu-virt-tcg`，真实硬件、侧信道、推测执行仍 `NOT_PROVEN`。最终 JSON 位于 `out/logs/runtime-isolation/runtime-isolation.json`，包含 schema `berry.runtime-isolation.v1`、receipt hash 与上述字段。

svcmgr 原有命令输出 scratch 窗保持既有预算（HEXYL、版本回执与 ps 输出不收窄）；新增 UserDebug gift 仅使用调用栈上的小型请求/句柄数组，不引入常驻 dump 表。`python3 -B tools/check-svcmgr-budget.py --elf user/cargo-target/aarch64-unknown-none/release/svcmgr --flat kernel/src/userbins/svcmgr.bin` 报告 `.bss_headroom=2048B`（硬门槛 ≥2048B），flat 镜像仍为 `212992B` 上限；`handle_table_enum=NOT_PROVEN(sim)` 已折入既有 NOT_PROVEN scope 行，避免新增输出缓冲。svcmgr host lib `93/93` 通过；runtime-isolation self-test 与 ARM64/QEMU leg 通过。

本轮无新增 syscall，UserDebug gift 仍只在非生产且 `etc/runtime-isolation` 哨兵存在时建立；desktop/reload/warm 路径未接线。 
