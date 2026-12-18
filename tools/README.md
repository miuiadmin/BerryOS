# BerryOS 工具说明

### watch 壳静态契约

`just build-watch-bsh` 只构建手表版 `bsh`，`just build-user-watch` 打包时只把 `bin/bsh` 换成 `user/cargo-target/watch/aarch64-unknown-linux-musl/release/bsh`。普通版默认转发 `berry-libc/heap-4m`（4 MiB）；手表版须同时传 `--no-default-features --features watch-small`（1 MiB）。空 feature 本身不抵消默认特性。

`python3 -B tools/test-watch-shell.py --strict`（默认同样严格）从 TOML、分配器、构建参数与派生清单核对两档，回执 `berry.watch-shell-contract.v2` 要求 `heap_budget_gap=false`。`--self-test` 覆盖装配、壳入口、电源及堆档漂移。`smoke-forms.py` 另对拍两份 cpio 内壳与对应 ELF 摘要。穿戴档通过 `dynamic-heap-off` 关闭动态扩堆；`berry.forms.v1` 记录 watch bsh 自验探测 hexyl 后、停驻前的 `heap_peak_bytes`、`dynamic_heap_bytes` 和 `runtime_cap`。普通档不输出 WATCHHEAP；生产交互路径跳过自验，未测其峰值。OFF 0 Hz 只描述软件 vblank，不证明整机停轮询或续航。

### 桌面装卸证据边界（#202）

`python3 -B tools/test-desktop-boundary.py` 用合成日志调用冒烟判据，并对照 watch、服务器派生清单与总纲。无需镜像或 QEMU。`smoke-desktop-plug.py` 的 `berry.desktop-plug.v1` 仅验证 `gui=false` 下的客机协议模型：`assets=3` 表示三项模型资产，`mask=0x00`；`st=6` 是持引用拒收，不是失败回退。回执固定 `runtime_chain=false`、`assets_semantics=protocol-model-only`、`rollback=deferred`。清单往返与模型插拔均不证明 rootfs 在线变更、四个服务启停或资源回收。

### 文档审计三面（docs-audit）

`python3 -B tools/docs-audit.py --check` 对 `docs/索引.md`、总纲 §4.1/§4.2 与全部文档头块做三面对账：定稿基准指纹（可机械推导 62 件钉板，其余 11 件摘要粒度不可推导如实记覆盖）、索引覆盖对账（漏录/幽灵登记双拒）、取代链三方一致（头块归族⇒索引归族；索引归族但头块 plain 仅 §4.2 淘汰账 56 件放行）。`--self-test` 为临时目录变异矩阵（删行/翻标签/摘头块标记/未登记/幽灵登记 5 腿全红）。纯只读 <1s，不构建。本轮落仓修复：BerryDesign-F3 与 BerrySession-P1 索引行由「现行」改「已被取代」，MIRROR.md 与 轮次实施记录.md 补录。
