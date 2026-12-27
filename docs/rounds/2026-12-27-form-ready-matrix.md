### 方向 1.4 五形态 READY 矩阵（2026-12-27）

新增 `tools/smoke-form-ready-matrix.py`，按产品合同读取 required/optional 服务，复用现有 `image-product`、AAVMF/pflash 与 OVMF 形状，解析 `READY_DIAG` 和 `sysinfo` 身份，并生成 `berry.form-ready-matrix.v1` JSON 回执。矩阵覆盖 ARM64 五形态计划及 `x86-headless`/`x86-desktop` 两条 x86 OVMF 腿；`--self-test` 覆盖 READY_DIAG 字段/重复行/形态与架构身份突变、服务观察投影、回执 schema 与文档 marker；`test-host` 已接入该 self-test。

最终仿真回执中，server-headless/watch 取得完整 `READY_DIAG` + `sysinfo`（均按合同为 `UNREADY`），x86-headless/x86-desktop 完成 OVMF/TCG 形态靴并将无 svcmgr `READY_DIAG` 记为 `NOT_PROVEN`；R11s phone 与 qemu-virt tablet 仍是 plan-only `NOT_RUN`。rich desktop 在既有 TCG `fa_ping/fa_pong` pre-svcmgr 时序断言处复现 `KERNEL PANIC`，矩阵记 `NOT_RUN(boot panic...)`，不伪造 READY；真实硬件、Vendor HAL、桌面输入与整机 READY 认证均不作声明。svcmgr/ABI 均未修改。
