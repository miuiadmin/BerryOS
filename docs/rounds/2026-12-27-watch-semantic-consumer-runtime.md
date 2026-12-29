### 方向 2.10 Watch 原生有界语义快照消费者真靴（2026-12-27）

#### 结论

本轮把 Watch 原生消费者接入 `watch-shell`：复用 TREE_QUERY v1，不增加 wire 类型、syscall 或 processargs ABI；`Ui<5>` 保持栈内、无 collector/alloc/polling，使用专用 query channel pair 与现有第 3 个 extra gift 槽。桌面/phone/tablet 的 svcmgr 默认构建不启用 `watch-semantic-consumer`，桌面字节保持不变。

#### 关键实现

- `watch-shell` 通过 `dump_watch_a11y_snapshot` 生成最多 4×52 B P0 记录；wire 上限 208 B，caller scratch+wire 512 B。
- query channel 与 input channel 由同一个 `wait_many` 事件驱动；`screen_off` 在 query handler 入口拒绝，不进入输入轮询。
- `svcmgr` 的 `watch-semantic-consumer` feature 只由 `build-user-watch` 启用；Watch flat 先于 kernel `cargo build` 生成，避免 kernel 嵌入桌面 svcmgr。
- `verify-product-image` 的 `watch_svcmgr_mismatches` 要求 Watch-only marker 存在于 flat，且 flat bytes 逐字嵌入 KERNEL.ELF；receipt 记录 `svcmgr_flat` SHA 与 `recipe=build-user-watch`。

#### 最终提交与构建

- branch: `next/watch-semantic-consumer-runtime`
- final commit: see the final structured receipt for the full SHA (the image and EFI log hashes are reported there to avoid circularly changing the `.berryver` stamp).
- commit: `feat(watch): native bounded semantic snapshot consumer in watch-shell`
- 构建顺序：`df -h .`（构建前可用 69 GiB）→ `just build-user-watch` → `just image-product qemu-virt-watch` → `just verify-product-image qemu-virt-watch`。
- product image: 117,440,512 B（96 MiB + 16 MiB keymeta）；exact image/kernel/flat SHA-256 values are in the final receipt。
- `verify-product-image` 实收 `recipe=build-user-watch`，并逐字确认 Watch svcmgr flat 已嵌入 KERNEL.ELF；其 exact flat SHA 见最终回执。

#### svcmgr 形态与预算

- default desktop ELF：189,584 B，SHA-256 `5d689ccf797f6112a52b61114da034e5c4593247422a41f6e532678d495f4876`；flat SHA-256 `cdf5c7d95765c8c96eb081f572bf55ea5938d22b85d825fe284600d67442eb07`。
- Watch feature：`bss_end=210760`、`bss_headroom=2232 B`、`flat_size=flat_max=212992 B`、margin 2048 B。
- 同树两次 default `build-user` 对比确认桌面 ELF/flat 与 baseline 完全一致（desktop headroom 2840 B，零增长）。

#### 最终 EFI/pflash 真实产品腿

使用最终 image、AAVMF/pflash、TCG、192 MiB、`-net none`、无 `GUI8.SMK`；`READY_DIAG=DEGRADED`（optional crown degraded）且没有异常。

- final EFI serial receipt SHA-256 is in the final receipt。
- `WATCHENTER peak=48 dyn=0`，`WATCHEXIT peak=12032 dyn=0`。
- `berryctl tree-query 3 208`：seq1/2/3 均 `cap=208 status=0`；三帧均 `entries=4`；`tree-query done rounds=3 probe=208`。
- `berryctl tree-query 3 103`：seq1 `cap=208 status=0`；seq2 `cap=103 status=5`，`eco: tq seq=2 small required=208 unchanged`；seq3 `cap=208 status=0`；`tree-query done rounds=3 probe=103`。输出保持 unchanged。
- 无 `EXCEPTION`、`PANIC` 或输入轮询异常；同一 final image 的 watch-small direct-kernel heap leg 记录 `WATCHHEAP peak=48 dyn=0`，exact log SHA 见最终回执。

#### screen_off fixture 负例

这是 product-shaped fixture（在最终 Watch initrd 上额外注入 `etc/watch-screen-off`），不是生产镜像；使用同一最终 kernel/EFI 形状，仅用于 screen_off 拒绝腿。

- fixture serial exact SHA 见最终回执。
- `watch-shell: tq seq=1 cap=208 status=1`，随后 `berryctl: tree-query failed` 回到 `bsh>`。
- 没有 `gui-inputd` tally、input poll 或 semantic output；证明 screen_off 在 query 入口拒绝且不进入输入轮询。

#### 门禁

- `python3 -B tools/test-watch-semantic-budget.py --self-test`：PASS，23 mutation/boundary checks。
- host `berry-ui::watch_semantic_budget`：4/4 PASS。
- `test-watch-cpio-package.py --self-test`：14 mutation PASS；Watch package `forbidden_absent=true`。
- `test-watch-shell.py --self-test`：14 装配/入口/标记/电源 + 12 堆档 mutation PASS；strict `dynamic_heap_cap_bytes=0`。
- `check-svcmgr-budget.py`：PASS，Watch headroom 2232 B。
- `test-product-image-dispatch.py`：13/13 PASS。
- `python3 -B -m py_compile tools/verify-product-image.py tools/test-product-image-dispatch.py`：PASS。
- `git diff --check`：PASS。

#### 边界

- `hardware=NOT_PROVEN`：仅 QEMU/TCG EFI/pflash，未测真实手表/crown/battery/wakeup。
- `GUI readiness=NOT_PROVEN`、`off wakeups=NOT_MEASURED`。
- screen_off 负例明确为 fixture，不冒充生产镜像。
- final EFI query/TooSmall/screen_off/heap receipts 均来自最终提交构建；无旧 WIP receipt 沿用。
