### 方向 3.6 四元来源路径绑定（2026-12-31）

设计：层级只由 `core|soc|board|product=PATH` 显式键决定，不从文件名或父目录猜层。`check-source-topology.py` 新增四次 `--input-file`：先以 `check_sources` 按已锁清单核对 repo、版本、提交、架构与平台等级，再以 `verify_input_files` 核对四份实物摘要。`vendor_bringup.py` 在其原有更严格的 L1 门后出同口径 `input_bindings`，不重复哈希大文件。自检含非默认路径、缺层、错层与跨提交案例。门：两工具 `--self-test` 与仓内 `vendor_bringup.py --check`；无发行输入时仍 `NOT_RUN`。R11s 保持 `L1_ASSEMBLABLE`，来源独立性、PIL 装载、Stage 0–5 与真机仍 `NOT_PROVEN`。
